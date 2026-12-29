//! `JSVirtualMachine` and `JSContext`.

use super::managed;
use super::value::{self, new_value, ref_of};
use crate::jsc::api::*;
use crate::jsc::engine::*;
use crate::objc::*;
use obuntu_abi_darwin::guest_call::call_c;
use obuntu_abi_foundation::collections::nsarray_from_vec;
use obuntu_abi_foundation::payload::{define_class, get_class, payload_mut, payload_ref, set_payload};
use obuntu_abi_objc::blocks::{block_copy, block_release, BlockLiteral};
use obuntu_abi_objc::runtime::{class_createInstance, objc_release, objc_retain};
use std::cell::RefCell;
use std::sync::atomic::Ordering;
use std::sync::Mutex;

// ----- JSVirtualMachine -----

struct Vm {
    group: *mut Group,
}
impl Drop for Vm {
    fn drop(&mut self) {
        VMS.lock().unwrap_or_else(|e| e.into_inner()).retain(|v| v.0 != self.group as usize);
        unsafe { release_group(self.group) };
    }
}

/// (group, its JSVirtualMachine object); the objects are not retained.
static VMS: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());

fn attach_vm(this: Id, group: *mut Group) {
    set_payload(this, Vm { group });
    VMS.lock().unwrap_or_else(|e| e.into_inner()).push((group as usize, this as usize));
}

extern "C-unwind" fn vm_init(this: Id, _: Sel) -> Id {
    attach_vm(this, JSContextGroupCreate());
    this
}

/// The virtual machine object for a group (retained for the caller).
fn vm_for_group(g: *mut Group) -> Id {
    if let Some(v) = VMS.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|v| v.0 == g as usize) {
        return objc_retain(v.1 as Id);
    }
    let vm = class_createInstance(get_class("JSVirtualMachine"), 0);
    unsafe { retain_group(g) };
    attach_vm(vm, g);
    vm
}

fn group_of_vm(vm: Id) -> *mut Group {
    unsafe { payload_ref::<Vm>(vm) }.map_or(std::ptr::null_mut(), |v| v.group)
}

extern "C-unwind" fn vm_add_reference(this: Id, _: Sel, object: Id, owner: Id) {
    let g = group_of_vm(this);
    if !g.is_null() {
        unsafe { managed::add_reference(g, object, owner) };
    }
}
extern "C-unwind" fn vm_remove_reference(this: Id, _: Sel, object: Id, owner: Id) {
    let g = group_of_vm(this);
    if !g.is_null() {
        unsafe { managed::remove_reference(g, object, owner) };
    }
}

// ----- JSContext -----

struct Context {
    ctx: *mut Ctx,
    vm: usize,
    handler: usize,
    exception: Ref,
}

impl Drop for Context {
    fn drop(&mut self) {
        unsafe {
            Group::unprotect_soon((*self.ctx).group, self.exception);
            (*self.ctx).objc.store(0, Ordering::Release);
            block_release(self.handler as Id);
            release_context(self.ctx);
        }
        objc_release(self.vm as Id);
    }
}

pub fn ctx_of(context: Id) -> *mut Ctx {
    unsafe { payload_ref::<Context>(context) }.map_or(std::ptr::null_mut(), |c| c.ctx)
}

/// The `JSContext` object for a context, made on first use; autoreleased.
pub unsafe fn context_object(c: *mut Ctx) -> Id {
    let known = unsafe { (*c).objc.load(Ordering::Acquire) } as Id;
    if !known.is_null() {
        return auto(objc_retain(known));
    }
    let o = class_createInstance(get_class("JSContext"), 0);
    unsafe {
        retain_context(c);
        attach_context(o, c, vm_for_group((*c).group));
    }
    auto(o)
}

/// Takes over the references to `c` and `vm`.
unsafe fn attach_context(this: Id, c: *mut Ctx, vm: Id) {
    set_payload(this, Context { ctx: c, vm: vm as usize, handler: 0, exception: 0 });
    unsafe { (*c).objc.store(this as usize, Ordering::Release) };
}

extern "C-unwind" fn ctx_init_with_vm(this: Id, _: Sel, vm: Id) -> Id {
    let vm = if vm.is_null() { send(send(cls("JSVirtualMachine"), "alloc", &[]), "init", &[]) } else { objc_retain(vm) };
    unsafe { attach_context(this, JSGlobalContextCreateInGroup(group_of_vm(vm), std::ptr::null_mut()), vm) };
    this
}
extern "C-unwind" fn ctx_init(this: Id, s: Sel) -> Id {
    ctx_init_with_vm(this, s, NIL)
}
extern "C-unwind" fn ctx_with_ref(_: Id, _: Sel, c: *mut Ctx) -> Id {
    if c.is_null() { NIL } else { unsafe { context_object(c) } }
}
extern "C-unwind" fn ctx_ref(this: Id, _: Sel) -> *mut Ctx {
    ctx_of(this)
}
extern "C-unwind" fn ctx_vm(this: Id, _: Sel) -> Id {
    unsafe { payload_ref::<Context>(this) }.map_or(NIL, |c| c.vm as Id)
}

/// Hands an exception to the context's handler, or stores it in `exception` without one.
pub fn report_exception(context: Id, exc: Ref) {
    let v = new_value(context, exc);
    let handler = unsafe { payload_ref::<Context>(context) }.map_or(0, |c| c.handler);
    if handler == 0 {
        send(context, "setException:", &[v as usize]);
        return;
    }
    let block = block_copy(handler as Id); // the handler may replace itself
    let invoke = unsafe { (*(block as *const BlockLiteral)).invoke } as usize;
    call_c(invoke, &[block as u64, context as u64, v as u64]);
    block_release(block);
}

extern "C-unwind" fn ctx_eval_url(this: Id, _: Sel, script: Id, url: Id) -> Id {
    let c = ctx_of(this);
    if c.is_null() {
        return NIL;
    }
    unsafe {
        let _l = enter(c);
        let src = JSStringCreateWithCFString(script);
        let name = if url.is_null() { NIL } else { send(url, "absoluteString", &[]) };
        let url = if name.is_null() { std::ptr::null_mut() } else { JSStringCreateWithCFString(name) };
        let mut exc: Ref = 0;
        let r = JSEvaluateScript(c, src, 0, url, 0, &mut exc);
        JSStringRelease(src);
        JSStringRelease(url);
        value::result(this, r, exc)
    }
}
extern "C-unwind" fn ctx_eval(this: Id, s: Sel, script: Id) -> Id {
    ctx_eval_url(this, s, script, NIL)
}
extern "C-unwind" fn ctx_global(this: Id, _: Sel) -> Id {
    let c = ctx_of(this);
    if c.is_null() { NIL } else { new_value(this, unsafe { JSContextGetGlobalObject(c) }) }
}
extern "C-unwind" fn ctx_get_subscript(this: Id, s: Sel, key: Id) -> Id {
    send(ctx_global(this, s), "valueForProperty:", &[key as usize])
}
extern "C-unwind" fn ctx_set_subscript(this: Id, s: Sel, object: Id, key: Id) {
    send(ctx_global(this, s), "setValue:forProperty:", &[object as usize, key as usize]);
}
extern "C-unwind" fn ctx_exception(this: Id, _: Sel) -> Id {
    match unsafe { payload_ref::<Context>(this) }.map_or(0, |c| c.exception) {
        0 => NIL,
        e => new_value(this, e),
    }
}
/// Stores the raw exception value; returns the previous one with its protection.
fn swap_exception(context: Id, exc: Ref) -> Ref {
    unsafe { payload_mut::<Context>(context) }.map_or(0, |c| std::mem::replace(&mut c.exception, exc))
}
extern "C-unwind" fn ctx_set_exception(this: Id, _: Sel, v: Id) {
    let c = ctx_of(this);
    if c.is_null() {
        return;
    }
    let r = ref_of(v).unwrap_or(0);
    unsafe {
        JSValueProtect(c, r);
        JSValueUnprotect(c, swap_exception(this, r));
    }
}
extern "C-unwind" fn ctx_handler(this: Id, _: Sel) -> Id {
    unsafe { payload_ref::<Context>(this) }.map_or(NIL, |c| c.handler as Id)
}
extern "C-unwind" fn ctx_set_handler(this: Id, _: Sel, block: Id) {
    if let Some(c) = unsafe { payload_mut::<Context>(this) } {
        let old = std::mem::replace(&mut c.handler, block_copy(block) as usize);
        block_release(old as Id);
    }
}
extern "C-unwind" fn ctx_name(this: Id, _: Sel) -> Id {
    let c = ctx_of(this);
    if c.is_null() || unsafe { (*c).name.is_null() } { NIL } else { ns(&unsafe { jstr_string((*c).name) }) }
}
extern "C-unwind" fn ctx_set_name(this: Id, _: Sel, name: Id) {
    let c = ctx_of(this);
    if !c.is_null() {
        unsafe {
            let s = if name.is_null() { std::ptr::null_mut() } else { JSStringCreateWithCFString(name) };
            JSGlobalContextSetName(c, s);
            JSStringRelease(s);
        }
    }
}
extern "C-unwind" fn ctx_inspectable(this: Id, _: Sel) -> Bool {
    unsafe { ctx_of(this).as_ref() }.is_some_and(|c| c.inspectable) as Bool
}
extern "C-unwind" fn ctx_set_inspectable(this: Id, _: Sel, on: Bool) {
    if let Some(c) = unsafe { ctx_of(this).as_mut() } {
        c.inspectable = on as u8 != 0;
    }
}

// ----- the native call in progress -----

struct Callback {
    context: usize,
    this: Ref,
    callee: Ref,
    args: Vec<Ref>,
}
thread_local!(static CALLBACKS: RefCell<Vec<Callback>> = const { RefCell::new(Vec::new()) });

/// Runs `f` as a native call from JavaScript: `+[JSContext currentContext]` and friends answer
/// for it, and an exception the native code stored in the context is thrown into JavaScript.
/// The refs stay rooted because the caller holds them as its own arguments.
pub unsafe fn in_callback(c: *mut Ctx, callee: Ref, this: Ref, args: &[Ref], exc: *mut Ref, f: impl FnOnce(Id) -> Ref) -> Ref {
    pooled(|| {
        let context = unsafe { context_object(c) };
        CALLBACKS.with_borrow_mut(|s| s.push(Callback { context: context as usize, this, callee, args: args.to_vec() }));
        let outer = swap_exception(context, 0);
        let r = f(context);
        let thrown = swap_exception(context, outer);
        CALLBACKS.with_borrow_mut(|s| s.pop());
        if thrown != 0 {
            unsafe {
                if !exc.is_null() && *exc == 0 {
                    *exc = thrown;
                }
                JSValueUnprotect(c, thrown);
            }
        }
        r
    })
}

fn current<R>(f: impl FnOnce(&Callback) -> R) -> Option<R> {
    CALLBACKS.with_borrow(|s| s.last().map(f))
}
extern "C-unwind" fn current_context(_: Id, _: Sel) -> Id {
    current(|c| c.context as Id).unwrap_or(NIL)
}
extern "C-unwind" fn current_this(_: Id, _: Sel) -> Id {
    current(|c| (c.context as Id, c.this)).map_or(NIL, |(c, v)| new_value(c, v))
}
extern "C-unwind" fn current_callee(_: Id, _: Sel) -> Id {
    current(|c| (c.context as Id, c.callee)).map_or(NIL, |(c, v)| new_value(c, v))
}
extern "C-unwind" fn current_arguments(_: Id, _: Sel) -> Id {
    current(|c| (c.context as Id, c.args.clone())).map_or(NIL, |(c, args)| {
        auto(nsarray_from_vec(args.into_iter().map(|a| new_value(c, a)).collect()))
    })
}

pub fn register() {
    let root = get_class("NSObject");
    let vm = define_class::<Vm>("JSVirtualMachine", root);
    methods(vm, &[
        ("init", vm_init as _),
        ("addManagedReference:withOwner:", vm_add_reference as _),
        ("removeManagedReference:withOwner:", vm_remove_reference as _),
    ]);
    let c = define_class::<Context>("JSContext", root);
    methods(c, &[
        ("init", ctx_init as _),
        ("initWithVirtualMachine:", ctx_init_with_vm as _),
        ("JSGlobalContextRef", ctx_ref as _),
        ("virtualMachine", ctx_vm as _),
        ("evaluateScript:", ctx_eval as _),
        ("evaluateScript:withSourceURL:", ctx_eval_url as _),
        ("globalObject", ctx_global as _),
        ("objectForKeyedSubscript:", ctx_get_subscript as _),
        ("setObject:forKeyedSubscript:", ctx_set_subscript as _),
        ("exception", ctx_exception as _),
        ("setException:", ctx_set_exception as _),
        ("exceptionHandler", ctx_handler as _),
        ("setExceptionHandler:", ctx_set_handler as _),
        ("name", ctx_name as _),
        ("setName:", ctx_set_name as _),
        ("isInspectable", ctx_inspectable as _),
        ("setInspectable:", ctx_set_inspectable as _),
    ]);
    class_methods(c, &[
        ("contextWithJSGlobalContextRef:", ctx_with_ref as _),
        ("currentContext", current_context as _),
        ("currentThis", current_this as _),
        ("currentCallee", current_callee as _),
        ("currentArguments", current_arguments as _),
    ]);
}
