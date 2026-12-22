//! Task-local values: a chain of bindings each task has, shared with the tasks it creates.

use super::abi::*;
use super::executor::current_task;
use super::task;
use crate::combine::core::Val;
use crate::generic_class::{self, HEADER_BYTES};
use crate::metadata::MetadataResponse;
use crate::rt::*;
use crate::swiftcc::SwiftFrame;
use crate::{gtype, heap};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Arc, OnceLock};

/// One binding and the ones around it.
pub struct Local {
    key: u64,
    value: Val,
    outer: Option<Arc<Local>>,
}

impl Drop for Local {
    fn drop(&mut self) {
        // One after another: the chain can be long.
        let mut next = self.outer.take();
        while let Some(Ok(mut l)) = next.map(Arc::try_unwrap) {
            next = l.outer.take();
        }
    }
}

thread_local! {
    /// The bindings of code that runs outside any task.
    static OUTSIDE: RefCell<Option<Arc<Local>>> = const { RefCell::new(None) };
}

fn with_chain<R>(f: impl FnOnce(&mut Option<Arc<Local>>) -> R) -> R {
    match current_task() {
        0 => OUTSIDE.with(|o| f(&mut o.borrow_mut())),
        t => f(&mut task::state(t).locals.lock().unwrap()),
    }
}

/// The bindings in effect here.
pub fn current() -> Option<Arc<Local>> {
    with_chain(|c| c.clone())
}

fn push(key: u64, value: Val) {
    with_chain(|c| {
        let outer = c.take();
        *c = Some(Arc::new(Local { key, value, outer }));
    });
}
fn pop() {
    // The value is destroyed after the chain is free again: that can run app code.
    let gone = with_chain(|c| {
        let top = c.take().unwrap_or_else(|| fatal("a task-local value was unbound twice"));
        *c = top.outer.clone();
        top
    });
    drop(gone);
}
/// Address of the value bound to `key`, valid while the binding is.
fn find(key: u64) -> u64 {
    let mut at = current();
    while let Some(l) = at {
        if l.key == key {
            return l.value.p();
        }
        at = l.outer.clone();
    }
    0
}

/// `swift_task_localValuePush(key, &value (+1), type)`.
pub extern "C" fn local_push(key: u64, value: u64, ty: u64) {
    push(key, Val::take(ty, value));
}
pub extern "C" fn local_pop() {
    pop();
}
pub extern "C" fn local_get(key: u64) -> u64 {
    find(key)
}

// ---------------------------------------------------------------- TaskLocal<Value>

/// Where the default value is in an object of the class, kept after its generic argument.
const DEFAULT_OFFSET: u64 = HEADER_BYTES as u64 + 8;
/// Position of the class's own members in its metadata (`…Mo`).
static MEMBERS: [usize; 3] = [HEADER_BYTES, 2, 12];

fn descriptor() -> u64 {
    fn instantiate(desc: *const c_void, key: &[usize]) -> *const c_void {
        let args = [key[0] as *const c_void];
        let md = generic_class::allocate(desc as usize, args.as_ptr(), 1, 0, 1) as u64;
        let mask = align_mask_of(key[0] as u64) as u64;
        let offset = (16 + mask) & !mask;
        wr64(md + DEFAULT_OFFSET, offset);
        wr32(md + 0x30, offset as u32 + size_of(key[0] as u64) as u32);
        wr16(md + 0x34, mask.max(15) as u16);
        heap::register_heap_destroyer(md as *const c_void, |o| {
            let md = rd64(o as u64);
            destroy(generic_arg(md, 0), o as u64 + rd64(md + DEFAULT_OFFSET));
        });
        md as *const c_void
    }
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| {
        let d = gtype::class_descriptor(gtype::module_descriptor("Swift"), "TaskLocal", 1, &[], instantiate);
        crate::metadata::register_host_generic_name("s9TaskLocalC", d as *const c_void);
        d
    })
}
extern "C" fn accessor(_request: usize, a: usize, b: usize, c: usize) -> MetadataResponse {
    gtype::access(descriptor(), [a, b, c])
}
/// Type and address of the default value of `object`.
fn default_value(object: u64) -> (u64, u64) {
    let md = rd64(object);
    (generic_arg(md, 0), object + rd64(md + DEFAULT_OFFSET))
}

// init(wrappedValue:): self = the object, arg0 = &value (+1)
extern "C" fn body_init(f: &mut SwiftFrame) {
    let (ty, at) = default_value(f.self_);
    init_take(ty, at, f.arg(0));
    f.ret1(f.self_);
}
crate::swift_entry!(obuntu_aot_tasklocal_init, body_init);
// The allocating one: self = the class
extern "C" fn body_make(f: &mut SwiftFrame) {
    let md = f.self_;
    f.self_ = heap::swift_allocObject(md as *const c_void, rd32(md + 0x30) as usize, unsafe { *((md + 0x34) as *const u16) } as usize) as u64;
    body_init(f);
}
crate::swift_entry!(obuntu_aot_tasklocal_make, body_make);
// get(): self = the object, result = a copy of the value in effect
extern "C" fn body_get(f: &mut SwiftFrame) {
    let (ty, default) = default_value(f.self_);
    let bound = find(f.self_);
    init_copy(ty, f.indirect, if bound != 0 { bound } else { default });
}
crate::swift_entry!(obuntu_aot_tasklocal_get, body_get);
// withValue(_:operation:file:line:): arg0 = &value, arg1-2 = operation
extern "C" fn body_with_value(f: &mut SwiftFrame) {
    push(f.self_, Val::copy(default_value(f.self_).0, f.arg(0)));
    let r = call(f.arg(1), f.arg(2), f.indirect, &[]);
    pop();
    if r.error != 0 {
        f.error = r.error;
    }
}
crate::swift_entry!(obuntu_aot_tasklocal_with, body_with_value);
/// The async ones: arg0 = result, arg1 = &value, arg2-3 = operation.
fn with_value_async(f: &mut SwiftFrame, value: Val) {
    let (ctx, result) = (f.async_ctx, f.arg(0));
    push(f.self_, value);
    call_async(f.arg(2), ctx, f.arg(3), &[result], Box::new(move |r| {
        pop();
        finish(ctx, &[], r.error);
    }));
}
extern "C" fn body_with_value_async(f: &mut SwiftFrame) {
    with_value_async(f, Val::copy(default_value(f.self_).0, f.arg(1)));
}
crate::swift_entry!(obuntu_aot_tasklocal_with_async, body_with_value_async);
extern "C" fn body_with_value_impl(f: &mut SwiftFrame) {
    with_value_async(f, Val::take(default_value(f.self_).0, f.arg(1)));
}
crate::swift_entry!(obuntu_aot_tasklocal_with_impl, body_with_value_impl);

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let get = crate::swift_entry_addr!(obuntu_aot_tasklocal_get);
    syms.extend([
        ("_$ss9TaskLocalCMa", accessor as *const () as usize),
        ("_$ss9TaskLocalCMn", descriptor() as usize),
        ("_$ss9TaskLocalCMo", MEMBERS.as_ptr() as usize),
        ("_$ss9TaskLocalC12wrappedValueAByxGx_tcfc", crate::swift_entry_addr!(obuntu_aot_tasklocal_init)),
        ("_$ss9TaskLocalC12wrappedValueAByxGx_tcfC", crate::swift_entry_addr!(obuntu_aot_tasklocal_make)),
        ("_$ss9TaskLocalC3getxyF", get),
        ("_$ss9TaskLocalC12wrappedValuexvg", get),
        ("_$ss9TaskLocalC9withValue_9operation4file4lineqd__x_qd__yKXESSSutKlF", crate::swift_entry_addr!(obuntu_aot_tasklocal_with)),
        ("_swift_task_localValuePush", local_push as *const () as usize),
        ("_swift_task_localValuePop", local_pop as *const () as usize),
        ("_swift_task_localValueGet", local_get as *const () as usize),
    ]);
    super::async_symbol(syms, "_$ss9TaskLocalC9withValue_9operation9isolation4file4lineqd__x_qd__yYaKXEScA_pSgYiSSSutYaKlF", crate::swift_entry_addr!(obuntu_aot_tasklocal_with_async));
    super::async_symbol(syms, "_$ss9TaskLocalC13withValueImpl_9operation9isolation4file4lineqd__xn_qd__yYaKXEScA_pSgYiSSSutYaKlF", crate::swift_entry_addr!(obuntu_aot_tasklocal_with_impl));
}
