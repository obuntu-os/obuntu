//! `async let`: a child task whose handle and result the parent's own frame has room for.

use super::abi::*;
use super::task;
use crate::rt::*;
use crate::swiftcc::SwiftFrame;

// The handle is the runtime's to lay out.
const TASK: u64 = 0;
const HAS_RESULT: u64 = 8;
const RESULT_TYPE: u64 = 16;

/// `swift_asyncLet_begin(handle, options, result type, function, closure, result buffer)`.
pub extern "C" fn begin(handle: u64, options: u64, result_type: u64, function: u64, closure: u64, _buffer: u64) {
    wr64(handle + HAS_RESULT, 0);
    wr64(handle + RESULT_TYPE, result_type);
    wr64(handle + TASK, task::create_async_let(options, result_type, function, closure));
}

/// `swift_asyncLet_get[_throwing](handle, buffer, resume, context)`: the result is in the
/// buffer when the parent goes on.
extern "C" fn body_get(f: &mut SwiftFrame) {
    let (handle, buffer, resume, ctx) = (f.arg(0), f.arg(1), f.arg(2), f.async_ctx);
    if rd64(handle + HAS_RESULT) != 0 {
        return resume_with(resume, ctx, 0);
    }
    let child = rd64(handle + TASK);
    task::wait_for(child, move |r| {
        let error = task::copy_result(child, r, buffer);
        wr64(handle + HAS_RESULT, (error == 0) as u64);
        resume_with(resume, ctx, error);
    });
}
crate::swift_entry!(obuntu_aot_asynclet_get, body_get);

/// `swift_asyncLet_finish(handle, buffer, resume, context)`: the end of the variable's scope.
/// A child nobody has asked for is cancelled, and waited for all the same.
extern "C" fn body_finish(f: &mut SwiftFrame) {
    let (handle, buffer, resume, ctx) = (f.arg(0), f.arg(1), f.arg(2), f.async_ctx);
    let child = rd64(handle + TASK);
    if rd64(handle + HAS_RESULT) != 0 {
        destroy(rd64(handle + RESULT_TYPE), buffer);
    } else {
        task::cancel(child);
    }
    task::wait_for(child, move |_| {
        end(child);
        resume_with(resume, ctx, 0);
    });
}
crate::swift_entry!(obuntu_aot_asynclet_finish, body_finish);

/// Lets a finished child go.
fn end(child: u64) {
    task::detach_from_parent(child);
    release(child);
}

pub fn register_symbols(syms: &mut std::collections::HashMap<&'static str, usize>) {
    let get = crate::swift_entry_addr!(obuntu_aot_asynclet_get);
    syms.extend([
        ("_swift_asyncLet_begin", begin as *const () as usize),
        ("_swift_asyncLet_get", get),
        ("_swift_asyncLet_get_throwing", get),
        ("_swift_asyncLet_finish", crate::swift_entry_addr!(obuntu_aot_asynclet_finish)),
    ]);
}
