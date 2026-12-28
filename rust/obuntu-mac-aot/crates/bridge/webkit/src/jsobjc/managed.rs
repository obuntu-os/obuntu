//! `JSManagedValue` and `-[JSVirtualMachine addManagedReference:withOwner:]`.
//!
//! A managed value refers to a JavaScript object weakly. When the virtual machine is told that a
//! native object owns it, the JavaScript object lives as long as the owner does *in
//! JavaScript*: the owner's wrapper holds a counted reference that it reports to QuickJS's
//! cycle collector. A JavaScript object that refers back to its native owner is then freed
//! together with the owner's wrapper instead of leaking.

use super::context::context_object;
use super::convert::unwrap;
use super::value::{new_value, ref_of as value_ref};
use crate::jsc::class::{obj_data, Kind};
use crate::jsc::engine::*;
use crate::jsc::object::Weak;
use crate::jsc::qjs::*;
use crate::objc::*;
use obuntu_abi_foundation::payload::{define_class, get_class, payload_ref, set_payload};
use obuntu_abi_objc::runtime::class_createInstance;
use obuntu_abi_objc::weak::{objc_destroyWeak, objc_initWeak};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;

/// An Objective-C object watched with a zeroing weak reference.
struct Watched(Box<Id>);

impl Watched {
    fn new(o: Id) -> Watched {
        let mut slot = Box::new(NIL);
        objc_initWeak(&mut *slot, o);
        Watched(slot)
    }
    fn alive(&self) -> bool {
        !unsafe { std::ptr::read_volatile(&*self.0) }.is_null()
    }
}
impl Drop for Watched {
    fn drop(&mut self) {
        objc_destroyWeak(&mut *self.0);
    }
}

struct Owner {
    watched: Watched,
    owned: HashMap<usize, (usize, Watched)>,
}

/// What a managed value refers to: objects weakly, primitives as they are.
enum Target {
    Object(Weak),
    Primitive(*mut Ctx, JSValue),
}

/// The managed values and declared ownerships of one virtual machine.
#[derive(Default)]
pub struct ManagedGraph {
    owners: HashMap<usize, Owner>,
    values: HashMap<usize, Target>,
}

impl ManagedGraph {
    pub unsafe fn clear(&mut self, rt: *mut JSRuntime) {
        self.owners.clear();
        for (_, t) in self.values.drain() {
            unsafe { free_target(rt, t) };
        }
    }

    /// Values of a closed context are gone, as in JavaScriptCore.
    pub unsafe fn context_closed(&mut self, c: *mut Ctx) {
        let gone: Vec<usize> = self.values.iter().filter(|(_, t)| t.context() == c).map(|(&k, _)| k).collect();
        for k in gone {
            if let Some(t) = self.values.remove(&k) {
                unsafe { free_target((*(*c).group).rt, t) };
            }
        }
    }

    /// The managed values reachable from a native object through declared ownership.
    fn owned_values(&self, owner: usize) -> Vec<&Weak> {
        let mut todo = vec![owner];
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        while let Some(o) = todo.pop() {
            if !seen.insert(o) {
                continue;
            }
            if let Some(Target::Object(w)) = self.values.get(&o) {
                out.push(w);
            }
            todo.extend(self.owners.get(&o).into_iter().flat_map(|e| e.owned.keys().copied()));
        }
        out
    }
}

impl Target {
    fn context(&self) -> *mut Ctx {
        match self {
            Target::Object(w) => w.context(),
            Target::Primitive(c, _) => *c,
        }
    }
}

unsafe fn free_target(rt: *mut JSRuntime, t: Target) {
    match t {
        Target::Object(mut w) => unsafe { w.free(rt) },
        Target::Primitive(_, v) => unsafe { free_rt(rt, v) },
    }
}

/// Makes every wrapper hold exactly the values its object owns. Called when ownership or the
/// set of wrappers changes.
pub unsafe fn refresh(g: &mut Group) {
    if g.managed.owners.is_empty() {
        return;
    }
    // An address may have been reused since its object was deallocated.
    g.managed.owners.retain(|_, o| {
        o.owned.retain(|_, (_, w)| w.alive());
        o.watched.alive()
    });
    let contexts: Vec<*mut Ctx> = g.contexts.iter().copied().filter(|&c| !unsafe { &*c }.closed.load(Ordering::Acquire)).collect();
    let mut dropped = Vec::new();
    for c in contexts {
        let wrappers: Vec<(usize, u64)> = unsafe { &*c }.wrappers.iter().map(|(&o, &u)| (o, u)).collect();
        for (obj, u) in wrappers {
            let new: Vec<JSValue> = g.managed.owned_values(obj).into_iter().map(|w| unsafe { w.get() }).filter(|&v| is_object(v)).collect();
            match unsafe { obj_data(JSValue { u, tag: TAG_OBJECT }) } {
                Some(d) => {
                    if let Kind::Wrapper(w) = &mut d.kind {
                        dropped.extend(std::mem::replace(&mut w.refs, new));
                    }
                }
                None => dropped.extend(new),
            }
        }
    }
    for v in dropped {
        unsafe { free_rt(g.rt, v) };
    }
}

/// The native object meant by an argument that may be a value wrapping one.
fn native_object(o: Id) -> Id {
    if let Some(r) = value_ref(o) {
        return unsafe { unwrap(decode(r)) }.unwrap_or(NIL);
    }
    if let Some(r) = ref_of(o) {
        return unsafe { unwrap(decode(r)) }.unwrap_or(o);
    }
    o
}

pub unsafe fn add_reference(g: *mut Group, object: Id, owner: Id) {
    let _l = unsafe { enter_group(g) };
    let (object, owner) = (native_object(object), native_object(owner));
    if object.is_null() || owner.is_null() {
        return;
    }
    let g = unsafe { &mut *g };
    let e = g.managed.owners.entry(owner as usize).or_insert_with(|| Owner { watched: Watched::new(owner), owned: HashMap::new() });
    if !e.watched.alive() {
        *e = Owner { watched: Watched::new(owner), owned: HashMap::new() };
    }
    let o = e.owned.entry(object as usize).or_insert_with(|| (0, Watched::new(object)));
    if !o.1.alive() {
        *o = (0, Watched::new(object));
    }
    o.0 += 1;
    unsafe { refresh(g) };
}

pub unsafe fn remove_reference(g: *mut Group, object: Id, owner: Id) {
    let _l = unsafe { enter_group(g) };
    let (object, owner) = (native_object(object) as usize, native_object(owner) as usize);
    let g = unsafe { &mut *g };
    let Some(e) = g.managed.owners.get_mut(&owner) else { return };
    let Some(o) = e.owned.get_mut(&object) else { return };
    o.0 -= 1;
    if o.0 > 0 {
        return;
    }
    e.owned.remove(&object);
    unsafe { refresh(g) }; // while the now empty owner is still listed
    if g.managed.owners.get(&owner).is_some_and(|e| e.owned.is_empty()) {
        g.managed.owners.remove(&owner);
    }
}

// ----- JSManagedValue -----

struct Managed {
    group: *mut Group,
    this: usize,
}

impl Drop for Managed {
    fn drop(&mut self) {
        unsafe {
            {
                let _l = enter_group(self.group);
                let g = &mut *self.group;
                if let Some(t) = g.managed.values.remove(&self.this) {
                    free_target(g.rt, t);
                }
                refresh(g);
            }
            release_group(self.group);
        }
    }
}

extern "C-unwind" fn init_with_value(this: Id, _: Sel, value: Id) -> Id {
    let c = super::context::ctx_of(if value.is_null() { NIL } else { send(value, "context", &[]) });
    let Some(r) = value_ref(value) else { return this };
    unsafe {
        let _l = enter(c);
        let g = (*c).group;
        let v = decode(r);
        let t = if is_object(v) { Target::Object(Weak::new(c, v)) } else { Target::Primitive(c, dup(v)) };
        (*g).managed.values.insert(this as usize, t);
        retain_group(g);
        set_payload(this, Managed { group: g, this: this as usize });
    }
    this
}
extern "C-unwind" fn with_value(class: Id, s: Sel, value: Id) -> Id {
    auto(init_with_value(class_createInstance(class as *const _, 0), s, value))
}
extern "C-unwind" fn with_value_and_owner(class: Id, s: Sel, value: Id, owner: Id) -> Id {
    let m = with_value(class, s, value);
    if let Some(p) = unsafe { payload_ref::<Managed>(m) } {
        unsafe { add_reference(p.group, m, owner) };
    }
    m
}

/// The value a managed value still has, with its context.
unsafe fn current(o: Id) -> Option<(*mut Ctx, Ref)> {
    unsafe {
        let g = payload_ref::<Managed>(o)?.group;
        let _l = enter_group(g);
        let g = &mut *g;
        let t = g.managed.values.get(&(o as usize))?;
        let c = t.context();
        let v = match t {
            Target::Object(w) => w.get(),
            Target::Primitive(_, v) => dup(*v),
        };
        if matches!(t, Target::Object(_)) && !is_object(v) {
            return None;
        }
        Some((c, g.wrap(v)))
    }
}

/// The ref behind a `JSManagedValue` object.
pub fn ref_of(o: Id) -> Option<Ref> {
    unsafe { current(o) }.map(|(_, r)| r)
}

extern "C-unwind" fn managed_value(this: Id, _: Sel) -> Id {
    match unsafe { current(this) } {
        Some((c, r)) => new_value(unsafe { context_object(c) }, r),
        None => NIL,
    }
}

pub fn register() {
    let m = define_class::<Managed>("JSManagedValue", get_class("NSObject"));
    class_methods(m, &[
        ("managedValueWithValue:", with_value as _),
        ("managedValueWithValue:andOwner:", with_value_and_owner as _),
    ]);
    methods(m, &[("initWithValue:", init_with_value as _), ("value", managed_value as _)]);
}
