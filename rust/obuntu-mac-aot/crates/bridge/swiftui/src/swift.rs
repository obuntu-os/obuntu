//! Swift values the engine holds on to: owned copies of arbitrary values, strings and
//! closures.

use obuntu_abi_swift::heap::{swift_release, swift_retain, SwiftHeapObject};
use obuntu_abi_swift::metadata::{metadata_align, metadata_size, value_copy, value_destroy, value_take};
use obuntu_abi_swift::stdlib::SwiftString;
use obuntu_abi_swift::swiftcc::{swift_call, SwiftCall, SwiftReturn};
use std::ffi::c_void;

/// An owned copy of a Swift value of type `meta`, destroyed on drop.
pub struct Value {
    pub meta: usize,
    buf: Vec<u128>,
}

impl Value {
    fn alloc(meta: usize) -> Value {
        let size = metadata_size(meta as *const c_void).max(1);
        debug_assert!(metadata_align(meta as *const c_void) <= 16);
        Value { meta, buf: vec![0u128; size.div_ceil(16)] }
    }

    /// Copies the value at `src`.
    pub fn copy_from(meta: usize, src: usize) -> Value {
        let mut v = Value::alloc(meta);
        value_copy(meta as *const c_void, v.ptr() as *mut u8, src as *const u8);
        v
    }

    /// Takes ownership of the value at `src` (which is left uninitialized).
    pub fn take_from(meta: usize, src: usize) -> Value {
        let mut v = Value::alloc(meta);
        value_take(meta as *const c_void, v.ptr() as *mut u8, src as *mut u8);
        v
    }

    /// Fills a new value by calling `init` with an uninitialized buffer.
    pub fn init_with(meta: usize, init: impl FnOnce(usize)) -> Value {
        let mut v = Value::alloc(meta);
        init(v.ptr());
        v
    }

    /// Frees the buffer of a value whose contents were moved out (or never initialized),
    /// without destroying them.
    pub fn discard(mut self) {
        drop(std::mem::take(&mut self.buf));
        std::mem::forget(self);
    }

    pub fn ptr(&mut self) -> usize {
        self.buf.as_mut_ptr() as usize
    }

    pub fn addr(&self) -> usize {
        self.buf.as_ptr() as usize
    }

    /// Copies this value into uninitialized `dst`.
    pub fn copy_to(&self, dst: usize) {
        value_copy(self.meta as *const c_void, dst as *mut u8, self.addr() as *const u8);
    }
}

impl Clone for Value {
    fn clone(&self) -> Value {
        Value::copy_from(self.meta, self.addr())
    }
}

impl Drop for Value {
    fn drop(&mut self) {
        let meta = self.meta;
        value_destroy(meta as *const c_void, self.ptr() as *mut u8);
    }
}

/// Reads a Swift `String` stored at `ptr`.
pub fn read_string(ptr: usize) -> String {
    if ptr < 0x1000 {
        return String::new();
    }
    let w = unsafe { *(ptr as *const [u64; 2]) };
    SwiftString { count_and_flags: w[0], object: w[1] }.to_utf8_string()
}

/// A Swift `String` from its two words.
pub fn string_from_words(w0: u64, w1: u64) -> String {
    SwiftString { count_and_flags: w0, object: w1 }.to_utf8_string()
}

/// A new Swift `String` (two words, +1).
pub fn make_string(s: &str) -> [u64; 2] {
    let ss = SwiftString::from_bytes(s.as_bytes());
    [ss.count_and_flags, ss.object]
}

pub fn retain_object(obj: usize) {
    if obj >= 0x10000 {
        swift_retain(obj as *mut SwiftHeapObject);
    }
}

pub fn release_object(obj: usize) {
    if obj >= 0x10000 {
        swift_release(obj as *mut SwiftHeapObject);
    }
}

/// A retained Swift closure: function and context.
pub struct Closure {
    pub func: usize,
    pub ctx: usize,
}

impl Closure {
    /// Retains the closure's context; `func`/`ctx` as stored in a thick function value.
    pub fn new(func: usize, ctx: usize) -> Closure {
        retain_object(ctx);
        Closure { func, ctx }
    }

    /// Reads a thick function value stored at `ptr`.
    pub fn read(ptr: usize) -> Option<Closure> {
        if ptr < 0x1000 {
            return None;
        }
        let w = unsafe { *(ptr as *const [usize; 2]) };
        (w[0] != 0).then(|| Closure::new(w[0], w[1]))
    }

    /// Calls the closure with integer arguments, an indirect result buffer and FP args.
    pub fn call(&self, indirect: usize, ints: &[u64], fps: &[f64]) -> SwiftReturn {
        let mut c = SwiftCall { func: self.func as u64, self_: self.ctx as u64, indirect: indirect as u64, ..Default::default() };
        for (i, &a) in ints.iter().take(6).enumerate() {
            c.ints[i] = a;
        }
        for (i, &f) in fps.iter().take(4).enumerate() {
            c.fps[i] = f;
        }
        swift_call(&c)
    }

    /// Calls a `() -> Void` closure.
    pub fn call0(&self) {
        self.call(0, &[], &[]);
    }
}

impl Clone for Closure {
    fn clone(&self) -> Closure {
        Closure::new(self.func, self.ctx)
    }
}

impl Drop for Closure {
    fn drop(&mut self) {
        release_object(self.ctx);
    }
}

/// Calls a compiled Swift function (`self` in the context register).
/// `lhs == rhs` for values of type `meta` through its `Equatable` witness table.
pub fn values_equal(lhs: usize, rhs: usize, meta: usize, equatable: usize) -> bool {
    if equatable < 0x1000 {
        let size = obuntu_abi_swift::metadata::metadata_size(meta as *const c_void);
        return unsafe { std::slice::from_raw_parts(lhs as *const u8, size) == std::slice::from_raw_parts(rhs as *const u8, size) };
    }
    // `static func ==(lhs: Self, rhs: Self) -> Bool` is the protocol's only requirement.
    let eq = unsafe { *((equatable as *const usize).add(1)) };
    call(eq, meta, 0, &[lhs as u64, rhs as u64, meta as u64, equatable as u64]).ints[0] & 1 != 0
}

pub fn call(func: usize, self_: usize, indirect: usize, ints: &[u64]) -> SwiftReturn {
    let mut c = SwiftCall { func: func as u64, self_: self_ as u64, indirect: indirect as u64, ..Default::default() };
    for (i, &a) in ints.iter().take(6).enumerate() {
        c.ints[i] = a;
    }
    swift_call(&c)
}
