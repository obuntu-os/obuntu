//! Blocks and Objective-C methods as JavaScript functions.

use super::context::in_callback;
use super::convert;
use super::signature::{invoke, type_error, Signature};
use crate::jsc::class::{native_function, HostFn, Kind};
use crate::jsc::engine::*;
use crate::objc::*;
use obuntu_abi_objc::blocks::{block_copy, BlockLiteral};
use obuntu_abi_objc::runtime::{class_getMethodImplementation, objc_opt_isKindOfClass, objc_release, object_getClass, ObjcClass};

struct BlockFunction {
    block: usize,
    signature: Signature,
}

impl HostFn for BlockFunction {
    unsafe fn call(&self, c: *mut Ctx, callee: Ref, this: Ref, args: &[Ref], exc: *mut Ref, _is_new: bool) -> Ref {
        unsafe {
            in_callback(c, callee, this, args, exc, |context| {
                let f = (*(self.block as *const BlockLiteral)).invoke;
                invoke(context, c, f, &[self.block as u64], &self.signature, args, exc)
            })
        }
    }
    fn finalize(&self, g: &mut Group) {
        g.defer(Deferred::ReleaseBlock(self.block));
    }
}

/// A function calling `block`; `None` if the block carries no usable signature (it is then
/// passed around as an opaque object).
pub unsafe fn function_for_block(c: *mut Ctx, block: Id) -> Option<Ref> {
    let signature = Signature::of_block(block)?;
    unsafe {
        let f = BlockFunction { block: block_copy(block) as usize, signature };
        let v = native_function(c, Kind::Host(Box::new(f)), std::ptr::null_mut(), "", false);
        Some(give(c, v, std::ptr::null_mut())).filter(|&r| r != 0)
    }
}

/// An exported instance or class method.
pub struct Method {
    pub class: *const ObjcClass,
    pub sel: Sel,
    pub signature: Signature,
    pub is_class_method: bool,
}

impl HostFn for Method {
    unsafe fn call(&self, c: *mut Ctx, callee: Ref, this: Ref, args: &[Ref], exc: *mut Ref, _is_new: bool) -> Ref {
        unsafe {
            let target = convert::unwrap(decode(this)).filter(|&o| {
                if self.is_class_method {
                    return is_subclass(o as *const ObjcClass, self.class);
                }
                objc_opt_isKindOfClass(o, self.class)
            });
            let Some(target) = target else {
                *exc = type_error(c, "self type check failed for Objective-C method");
                return 0;
            };
            in_callback(c, callee, this, args, exc, |context| {
                let f = class_getMethodImplementation(object_getClass(target), self.sel);
                invoke(context, c, f, &[target as u64, self.sel as u64], &self.signature, args, exc)
            })
        }
    }
    fn finalize(&self, _: &mut Group) {}
}

fn is_subclass(mut k: *const ObjcClass, of: *const ObjcClass) -> bool {
    use obuntu_abi_objc::runtime::{canonicalize_class_ptr, class_getSuperclass};
    k = canonicalize_class_ptr(k);
    while !k.is_null() {
        if k == of {
            return true;
        }
        k = class_getSuperclass(k);
    }
    false
}

/// The constructor object of an exported class. It creates instances when the class exports an
/// initializer; otherwise it only stands for the class (`instanceof`, class methods).
pub struct Constructor {
    pub class: *const ObjcClass,
    pub init: Option<(Sel, Signature)>,
}

impl HostFn for Constructor {
    unsafe fn call(&self, c: *mut Ctx, callee: Ref, this: Ref, args: &[Ref], exc: *mut Ref, _is_new: bool) -> Ref {
        unsafe {
            let Some((sel, signature)) = &self.init else {
                *exc = type_error(c, "Objective-C class exports no initializer");
                return 0;
            };
            in_callback(c, callee, this, args, exc, |context| {
                let o = send(self.class as Id, "alloc", &[]);
                let f = class_getMethodImplementation(object_getClass(o), *sel);
                let r = invoke(context, c, f, &[o as u64, *sel as u64], signature, args, exc);
                // The wrapper has its own reference; drop the one `alloc`/`init` gave us. When
                // `init` was never reached or gave no wrapper back, that is still `alloc`'s.
                objc_release(convert::unwrap(decode(r)).unwrap_or(o));
                r
            })
        }
    }
    fn finalize(&self, _: &mut Group) {}
    fn objc_class(&self) -> usize {
        self.class as usize
    }
}
