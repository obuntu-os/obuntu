//! CFData. Bytes live in a single allocation so CFDataGetBytePtr stays valid until a mutation reallocates it.

use super::{alloc_obj, hash_bytes, header, is_mutable, libc_free, CFRange, CFTypeRef, TYPE_DATA};
use std::sync::Mutex;

struct Inner {
    ptr: *mut u8,
    len: usize,
    cap: usize,
    owned: bool,
}
unsafe impl Send for Inner {}

#[repr(C)]
struct Obj {
    _hdr: super::Header,
    inner: Mutex<Inner>,
}

fn lock(p: CFTypeRef) -> Option<std::sync::MutexGuard<'static, Inner>> {
    if super::type_id(p) != TYPE_DATA as usize {
        return None;
    }
    let o = unsafe { &*(p as *const Obj) };
    let g = o.inner.lock().unwrap_or_else(|e| e.into_inner());
    Some(unsafe { std::mem::transmute(g) })
}

fn make(bytes: &[u8], mutable: bool, external: Option<(*mut u8, usize, bool)>) -> CFTypeRef {
    let (ptr, len, cap, owned) = if let Some((p, n, owned)) = external {
        (p, n, n, owned)
    } else {
        let cap = bytes.len().max(if mutable { 16 } else { bytes.len() });
        let ptr = if cap == 0 {
            std::ptr::null_mut()
        } else {
            let p = super::libc_malloc(cap) as *mut u8;
            if p.is_null() {
                return std::ptr::null();
            }
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len()) };
            p
        };
        (ptr, bytes.len(), cap, true)
    };
    alloc_obj(Obj {
        _hdr: header(TYPE_DATA, false, mutable),
        inner: Mutex::new(Inner { ptr, len, cap, owned }),
    }) as CFTypeRef
}

fn ensure(g: &mut Inner, need: usize) -> bool {
    if need <= g.cap && !g.ptr.is_null() {
        return true;
    }
    if need == 0 {
        return true;
    }
    let cap = need.max(g.cap.saturating_mul(2)).max(16);
    let p = if g.ptr.is_null() || !g.owned {
        let p = super::libc_malloc(cap) as *mut u8;
        if p.is_null() {
            return false;
        }
        if !g.ptr.is_null() && g.len > 0 {
            unsafe { std::ptr::copy_nonoverlapping(g.ptr, p, g.len) };
        }
        if g.owned {
            libc_free(g.ptr as *mut std::ffi::c_void);
        }
        p
    } else {
        let p = super::libc_realloc(g.ptr as *mut std::ffi::c_void, cap) as *mut u8;
        if p.is_null() {
            return false;
        }
        p
    };
    g.ptr = p;
    g.cap = cap;
    g.owned = true;
    true
}

pub(crate) fn bytes(p: CFTypeRef) -> Option<Vec<u8>> {
    let g = lock(p)?;
    if g.len == 0 || g.ptr.is_null() {
        return Some(Vec::new());
    }
    Some(unsafe { std::slice::from_raw_parts(g.ptr, g.len).to_vec() })
}

pub(super) fn equal(a: CFTypeRef, b: CFTypeRef) -> bool {
    bytes(a) == bytes(b) && bytes(a).is_some()
}
pub(super) fn hash(p: CFTypeRef) -> u64 {
    bytes(p).map(|b| hash_bytes(&b)).unwrap_or(0)
}
pub(super) fn describe(p: CFTypeRef) -> String {
    let b = bytes(p).unwrap_or_default();
    let n = b.len().min(64);
    let mut s = String::new();
    for byte in &b[..n] {
        s.push_str(&format!("{byte:02x}"));
    }
    if b.len() > n {
        s.push_str("...");
    }
    format!("<{s}>")
}
pub(super) fn destroy(p: CFTypeRef) {
    unsafe {
        let o = Box::from_raw(p as *mut Obj);
        let g = o.inner.lock().unwrap_or_else(|e| e.into_inner());
        if g.owned {
            libc_free(g.ptr as *mut std::ffi::c_void);
        }
    }
}

pub(crate) fn create_bytes(bytes: &[u8]) -> CFTypeRef {
    unsafe { cf_data_create(std::ptr::null(), bytes.as_ptr(), bytes.len() as i64) }
}
pub(crate) fn mutable_empty() -> CFTypeRef {
    unsafe { cf_data_create_mutable(std::ptr::null(), 0) }
}
pub(crate) fn append_slice(p: CFTypeRef, extra: &[u8]) {
    if extra.is_empty() {
        return;
    }
    unsafe { cf_data_append_bytes(p, extra.as_ptr(), extra.len() as i64) }
}

pub(super) fn lookup(n: &str) -> Option<u64> {
    match n {
        "CFDataGetTypeID" => Some(cf_data_get_type_id as u64),
        "CFDataCreate" => Some(cf_data_create as u64),
        "CFDataCreateCopy" => Some(cf_data_create_copy as u64),
        "CFDataCreateMutable" => Some(cf_data_create_mutable as u64),
        "CFDataCreateMutableCopy" => Some(cf_data_create_mutable_copy as u64),
        "CFDataCreateWithBytesNoCopy" => Some(cf_data_create_no_copy as u64),
        "CFDataGetBytePtr" => Some(cf_data_get_byte_ptr as u64),
        "CFDataGetMutableBytePtr" => Some(cf_data_get_mutable_byte_ptr as u64),
        "CFDataGetLength" => Some(cf_data_get_length as u64),
        "CFDataGetBytes" => Some(cf_data_get_bytes as u64),
        "CFDataSetLength" => Some(cf_data_set_length as u64),
        "CFDataAppendBytes" => Some(cf_data_append_bytes as u64),
        "CFDataReplaceBytes" => Some(cf_data_replace_bytes as u64),
        _ => None,
    }
}

static EMPTY: u8 = 0;

pub(super) unsafe extern "C" fn cf_data_get_type_id() -> usize {
    TYPE_DATA as usize
}
pub(super) unsafe extern "C" fn cf_data_create(_a: CFTypeRef, bytes: *const u8, len: i64) -> CFTypeRef {
    if len < 0 || (len > 0 && bytes.is_null()) {
        return std::ptr::null();
    }
    let s = if len == 0 { &[] } else { std::slice::from_raw_parts(bytes, len as usize) };
    make(s, false, None)
}
pub(super) unsafe extern "C" fn cf_data_create_copy(a: CFTypeRef, src: CFTypeRef) -> CFTypeRef {
    match bytes(src) {
        Some(b) => cf_data_create(a, b.as_ptr(), b.len() as i64),
        None => std::ptr::null(),
    }
}
pub(super) unsafe extern "C" fn cf_data_create_mutable(_a: CFTypeRef, _cap: i64) -> CFTypeRef {
    make(&[], true, None)
}
pub(super) unsafe extern "C" fn cf_data_create_mutable_copy(a: CFTypeRef, _cap: i64, src: CFTypeRef) -> CFTypeRef {
    match bytes(src) {
        Some(b) => make(&b, true, None),
        None => cf_data_create_mutable(a, 0),
    }
}
pub(super) unsafe extern "C" fn cf_data_create_no_copy(_a: CFTypeRef, bytes: *const u8, len: i64, dealloc: CFTypeRef) -> CFTypeRef {
    if len < 0 || (len > 0 && bytes.is_null()) {
        return std::ptr::null();
    }
    let owned = !super::prim::is_null_allocator(dealloc);
    // NULL deallocator means the default allocator, which frees. kCFAllocatorNull does not.
    let owned = if dealloc.is_null() { true } else { owned };
    if len == 0 {
        return make(&[], false, None);
    }
    make(&[], false, Some((bytes as *mut u8, len as usize, owned)))
}
pub(super) unsafe extern "C" fn cf_data_get_byte_ptr(p: CFTypeRef) -> *const u8 {
    let Some(g) = lock(p) else { return std::ptr::null() };
    if g.len == 0 || g.ptr.is_null() {
        &EMPTY
    } else {
        g.ptr
    }
}
pub(super) unsafe extern "C" fn cf_data_get_mutable_byte_ptr(p: CFTypeRef) -> *mut u8 {
    if !is_mutable(p) {
        return std::ptr::null_mut();
    }
    cf_data_get_byte_ptr(p) as *mut u8
}
pub(super) unsafe extern "C" fn cf_data_get_length(p: CFTypeRef) -> i64 {
    lock(p).map(|g| g.len as i64).unwrap_or(0)
}
pub(super) unsafe extern "C" fn cf_data_get_bytes(p: CFTypeRef, range: CFRange, buf: *mut u8) {
    let Some(g) = lock(p) else { return };
    if buf.is_null() || range.location < 0 || range.length < 0 {
        return;
    }
    let start = range.location as usize;
    let n = range.length as usize;
    if start > g.len || n > g.len - start || g.ptr.is_null() {
        return;
    }
    std::ptr::copy_nonoverlapping(g.ptr.add(start), buf, n);
}
pub(super) unsafe extern "C" fn cf_data_set_length(p: CFTypeRef, len: i64) {
    if !is_mutable(p) || len < 0 {
        return;
    }
    let Some(mut g) = lock(p) else { return };
    let n = len as usize;
    if !ensure(&mut g, n.max(1)) && n > 0 {
        return;
    }
    if n > g.len && !g.ptr.is_null() {
        std::ptr::write_bytes(g.ptr.add(g.len), 0, n - g.len);
    }
    g.len = n;
}
pub(super) unsafe extern "C" fn cf_data_append_bytes(p: CFTypeRef, bytes: *const u8, len: i64) {
    if !is_mutable(p) || len <= 0 || bytes.is_null() {
        return;
    }
    let Some(mut g) = lock(p) else { return };
    let n = len as usize;
    let new_len = g.len + n;
    if !ensure(&mut g, new_len) {
        return;
    }
    std::ptr::copy_nonoverlapping(bytes, g.ptr.add(g.len), n);
    g.len = new_len;
}
pub(super) unsafe extern "C" fn cf_data_replace_bytes(p: CFTypeRef, range: CFRange, bytes: *const u8, new_len: i64) {
    if !is_mutable(p) || range.location < 0 || range.length < 0 || new_len < 0 {
        return;
    }
    let Some(mut g) = lock(p) else { return };
    let start = range.location as usize;
    let old = range.length as usize;
    if start > g.len || old > g.len - start {
        return;
    }
    let nl = new_len as usize;
    let end = start + old;
    let total = g.len - old + nl;
    if !ensure(&mut g, total.max(1)) && total > 0 {
        return;
    }
    if nl != old && end < g.len {
        std::ptr::copy(g.ptr.add(end), g.ptr.add(start + nl), g.len - end);
    }
    if nl > 0 && !bytes.is_null() {
        std::ptr::copy_nonoverlapping(bytes, g.ptr.add(start), nl);
    }
    g.len = total;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_append_and_equal() {
        let raw = b"abc";
        let d = unsafe { cf_data_create(std::ptr::null(), raw.as_ptr(), 3) };
        assert_eq!(unsafe { cf_data_get_length(d) }, 3);
        let p = unsafe { cf_data_get_byte_ptr(d) };
        assert_eq!(unsafe { std::slice::from_raw_parts(p, 3) }, b"abc");
        let m = unsafe { cf_data_create_mutable(std::ptr::null(), 0) };
        unsafe { cf_data_append_bytes(m, b"xy".as_ptr(), 2) };
        unsafe { cf_data_append_bytes(m, b"z".as_ptr(), 1) };
        assert_eq!(bytes(m).unwrap(), b"xyz");
        let c = unsafe { cf_data_create(std::ptr::null(), b"xyz".as_ptr(), 3) };
        assert!(super::super::equal(m, c));
        super::super::release(d);
        super::super::release(m);
        super::super::release(c);
    }
}
