//! Runtime introspection and struct-property helpers: `objc_copyStruct`,
//! `objc_copyCppObjectAtomic`, `objc_copyProtocolList`, `objc_copyClassNamesForImage`.

use std::collections::HashMap;
use std::ffi::{c_char, c_uint, c_void, CStr, CString};
use std::sync::{Mutex, OnceLock};

// --- Atomic struct properties ---

/// Striped locks keyed by address, like libobjc's `StripedMap<spinlock_t>`.
const STRIPES: usize = 64;

fn stripe(addr: *const c_void) -> usize {
    ((addr as usize) >> 4 ^ (addr as usize) >> 9) % STRIPES
}

fn locks() -> &'static [Mutex<()>; STRIPES] {
    static L: OnceLock<[Mutex<()>; STRIPES]> = OnceLock::new();
    L.get_or_init(|| std::array::from_fn(|_| Mutex::new(())))
}

/// Locks the stripes of both addresses in a fixed order (libobjc's `lockTwo`).
fn with_two_locks<R>(a: *const c_void, b: *const c_void, f: impl FnOnce() -> R) -> R {
    let (x, y) = (stripe(a), stripe(b));
    let (lo, hi) = (x.min(y), x.max(y));
    let _g1 = locks()[lo].lock().unwrap_or_else(|e| e.into_inner());
    let _g2 = (hi != lo).then(|| locks()[hi].lock().unwrap_or_else(|e| e.into_inner()));
    f()
}

/// `objc_copyStruct(dest, src, size, atomic, hasStrong)`: getter/setter of a struct property.
pub extern "C" fn objc_copy_struct(dest: *mut c_void, src: *const c_void, size: isize, atomic: bool, _has_strong: bool) {
    if dest.is_null() || src.is_null() || size <= 0 {
        return;
    }
    let copy = || unsafe { std::ptr::copy(src as *const u8, dest as *mut u8, size as usize) };
    if atomic { with_two_locks(src, dest, copy) } else { copy() }
}

/// `objc_copyCppObjectAtomic(dest, src, copyHelper)`: atomic property of C++ class type.
pub extern "C" fn objc_copy_cpp_object_atomic(dest: *mut c_void, src: *const c_void, helper: usize) {
    if dest.is_null() || src.is_null() || helper == 0 {
        return;
    }
    with_two_locks(src, dest, || {
        obuntu_abi_darwin::guest_call::call_c(helper, &[dest as u64, src as u64]);
    });
}

// --- Lists returned to callers (malloc'd, NULL-terminated, freed with free()) ---

pub(crate) fn malloc_list<T: Copy>(items: &[T], out_count: *mut c_uint) -> *mut T {
    extern "C" {
        fn calloc(n: usize, size: usize) -> *mut c_void;
    }
    if !out_count.is_null() {
        unsafe { *out_count = items.len() as c_uint };
    }
    if items.is_empty() {
        return std::ptr::null_mut();
    }
    let buf = unsafe { calloc(items.len() + 1, std::mem::size_of::<T>()) } as *mut T;
    if !buf.is_null() {
        unsafe { std::ptr::copy_nonoverlapping(items.as_ptr(), buf, items.len()) };
    }
    buf
}

/// `objc_copyProtocolList(outCount)`: every registered protocol.
pub extern "C" fn objc_copy_protocol_list(out_count: *mut c_uint) -> *mut *const c_void {
    let protos = crate::protocol::all_protocols();
    malloc_list(&protos, out_count)
}

// --- Classes per image ---

struct ImageClasses {
    lo: usize,
    path: Option<CString>,
    names: std::collections::HashSet<CString>,
    /// The same in the order of the image: what a string holds stays where it is.
    order: Vec<usize>,
}

fn images() -> &'static Mutex<Vec<ImageClasses>> {
    static I: OnceLock<Mutex<Vec<ImageClasses>>> = OnceLock::new();
    I.get_or_init(|| Mutex::new(Vec::new()))
}

fn image_entry(v: &mut Vec<ImageClasses>, lo: usize) -> &mut ImageClasses {
    let i = match v.iter().position(|e| e.lo == lo) {
        Some(i) => i,
        None => {
            v.push(ImageClasses { lo, path: None, names: Default::default(), order: Vec::new() });
            v.len() - 1
        }
    };
    &mut v[i]
}

/// Records a class defined by the image loaded at `lo` (its range is `[lo, _hi)`).
pub fn record_image_class(lo: usize, _hi: usize, name: &str) {
    let mut v = images().lock().unwrap();
    let e = image_entry(&mut v, lo);
    if let Ok(c) = CString::new(name) {
        let at = c.as_ptr() as usize;
        if e.names.insert(c) {
            e.order.push(at);
        }
    }
}

/// Associates an image's load address range with its file path.
pub fn register_image_path(lo: usize, _hi: usize, path: &str) {
    let mut v = images().lock().unwrap();
    image_entry(&mut v, lo).path = CString::new(path).ok();
}

/// The file of the image that defines a class.
pub(crate) fn image_of_class(name: &str) -> *const c_char {
    let v = images().lock().unwrap_or_else(|e| e.into_inner());
    let Ok(name) = CString::new(name) else { return std::ptr::null() };
    let has = |e: &&ImageClasses| e.names.contains(&name);
    // Paths live as long as the image record, for the life of the process.
    v.iter().find(has).and_then(|e| e.path.as_ref()).map_or(std::ptr::null(), |p| p.as_ptr())
}

/// Whether a class came with an app or one of its libraries.
pub(crate) fn is_of_an_image(name: &str) -> bool {
    let Ok(name) = CString::new(name) else { return false };
    images().lock().unwrap_or_else(|e| e.into_inner()).iter().any(|e| e.names.contains(&name))
}

/// `objc_copyClassNamesForImage(image, outCount)`: names of the classes an image defines.
pub extern "C" fn objc_copy_class_names_for_image(image: *const c_char, out_count: *mut c_uint) -> *mut *const c_char {
    if image.is_null() {
        return malloc_list::<*const c_char>(&[], out_count);
    }
    let want = unsafe { CStr::from_ptr(image) };
    let canon = |p: &CStr| std::fs::canonicalize(p.to_string_lossy().as_ref()).ok();
    let want_canon = canon(want);
    let v = images().lock().unwrap();
    let names: Vec<*const c_char> = v
        .iter()
        .find(|e| e.path.as_deref().is_some_and(|p| p == want || (want_canon.is_some() && canon(p) == want_canon)))
        .map(|e| e.order.iter().map(|&n| n as *const c_char).collect())
        .unwrap_or_default();
    // Names live as long as the image record, i.e. for the life of the process.
    malloc_list(&names, out_count)
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    syms.insert("_objc_copyStruct", objc_copy_struct as *const () as usize);
    syms.insert("_objc_copyCppObjectAtomic", objc_copy_cpp_object_atomic as *const () as usize);
    syms.insert("_objc_copyProtocolList", objc_copy_protocol_list as *const () as usize);
    syms.insert("_objc_copyClassNamesForImage", objc_copy_class_names_for_image as *const () as usize);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn struct_copy_lists_and_image_classes() {
        let src = [1.5f64, 2.5];
        let mut dst = [0.0f64; 2];
        objc_copy_struct(dst.as_mut_ptr().cast(), src.as_ptr().cast(), 16, true, false);
        assert_eq!(dst, src);
        objc_copy_struct(dst.as_mut_ptr().cast(), [9.0f64, 9.0].as_ptr().cast(), 16, false, false);
        assert_eq!(dst, [9.0, 9.0]);

        crate::protocol::register_named_protocol("IntrospectionTestProto");
        let mut n: c_uint = 0;
        let list = objc_copy_protocol_list(&mut n);
        assert!(n >= 1 && !list.is_null());
        assert!(unsafe { (*list.add(n as usize)).is_null() }, "NULL-terminated");

        register_image_path(0x1000, 0x2000, "/Apps/Example.app/Contents/MacOS/Example");
        record_image_class(0x1000, 0x2000, "ExampleAppDelegate");
        record_image_class(0x1000, 0x2000, "ExampleView");
        let names = objc_copy_class_names_for_image(c"/Apps/Example.app/Contents/MacOS/Example".as_ptr(), &mut n);
        assert_eq!(n, 2);
        assert_eq!(unsafe { CStr::from_ptr(*names) }.to_str().unwrap(), "ExampleAppDelegate");
        objc_copy_class_names_for_image(c"/nope".as_ptr(), &mut n);
        assert_eq!(n, 0);
        extern "C" {
            fn free(p: *mut c_void);
        }
        unsafe {
            free(list.cast());
            free(names.cast());
        }
    }
}
