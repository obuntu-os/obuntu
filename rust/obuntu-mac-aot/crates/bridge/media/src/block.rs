//! CMBlockBuffer: a byte range made of memory segments, possibly referencing other block buffers.


use super::obj::{self, lock, Kind};
use obuntu_bridge_audio::guest;
use std::collections::HashMap;
use obuntu_bridge_audio::cf::{self, CFTypeRef};
use std::ffi::c_void;
use std::sync::Mutex;

pub const ERR_STRUCTURE_ALLOC: i32 = -12700;
pub const ERR_BLOCK_ALLOC: i32 = -12701;
pub const ERR_BAD_CUSTOM_SOURCE: i32 = -12702;
pub const ERR_BAD_OFFSET: i32 = -12703;
pub const ERR_BAD_LENGTH: i32 = -12704;
pub const ERR_BAD_POINTER: i32 = -12705;
pub const ERR_EMPTY: i32 = -12706;
pub const ERR_UNALLOCATED: i32 = -12707;
pub const ERR_INSUFFICIENT_SPACE: i32 = -12708;

pub const FLAG_ASSURE_MEMORY_NOW: u32 = 1;
pub const FLAG_ALWAYS_COPY: u32 = 2;
pub const FLAG_DONT_OPTIMIZE_DEPTH: u32 = 4;

extern "C" {
    fn free(p: *mut c_void);
}

enum Free {
    None,
    Libc(*mut u8),
    Custom { func: u64, refcon: u64, ptr: *mut u8, size: usize },
    Owned { _memory: Vec<u8> },
}

struct Seg {
    ptr: *mut u8,
    len: usize,
    free: Free,
    /// Keeps a referenced block buffer alive while this segment points into it.
    parent: CFTypeRef,
}

impl Drop for Seg {
    fn drop(&mut self) {
        match std::mem::replace(&mut self.free, Free::None) {
            Free::Libc(p) => unsafe { free(p.cast()) },
            Free::Custom { func, refcon, ptr, size } => {
                if func != 0 {
                    guest::attach_thread();
                    guest::call(func, &[refcon, ptr as u64, size as u64]);
                }
            }
            _ => {}
        }
        if !self.parent.is_null() {
            cf::release(self.parent);
        }
    }
}

pub struct Block {
    segs: Mutex<Vec<Seg>>,
}
unsafe impl Send for Block {}
unsafe impl Sync for Block {}

pub fn type_id() -> usize {
    Kind::BlockBuffer.type_id()
}

fn with<R>(p: CFTypeRef, f: impl FnOnce(&Block) -> R) -> Option<R> {
    obj::get::<Block>(p).map(f)
}

impl Block {
    fn total(&self) -> usize {
        lock(&self.segs).iter().map(|s| s.len).sum()
    }
}

fn make(segs: Vec<Seg>) -> CFTypeRef {
    obj::new(Kind::BlockBuffer, Block { segs: Mutex::new(segs) })
}

/// `CMBlockBufferCustomBlockSource`, which the SDK packs to 4 bytes.
#[repr(C, packed(4))]
#[derive(Clone, Copy)]
pub struct CustomSource {
    pub version: u32,
    pub allocate: u64,
    pub free: u64,
    pub refcon: u64,
}

fn mem_seg(ptr: *mut u8, len: usize, alloc: CFTypeRef, src: *const CustomSource, owned_ptr: *mut u8, block_len: usize) -> Seg {
    let free = if owned_ptr.is_null() || (src.is_null() && obj::is_null_allocator(alloc)) {
        Free::None
    } else if !src.is_null() {
        let s = unsafe { *src };
        Free::Custom { func: s.free, refcon: s.refcon, ptr: owned_ptr, size: block_len }
    } else {
        Free::Libc(owned_ptr)
    };
    Seg { ptr, len, free, parent: std::ptr::null() }
}

/// Memory for a block, from the app's custom source when it supplies one.
unsafe fn allocate(size: usize, src: *const CustomSource) -> Option<(*mut u8, Free)> {
    if !src.is_null() {
        let s = *src;
        let func = s.allocate;
        if func != 0 {
            let ptr = guest::call(func, &[s.refcon, size as u64]) as *mut u8;
            return (!ptr.is_null()).then_some((ptr, Free::Custom { func: s.free, refcon: s.refcon, ptr, size }));
        }
    }
    let mut owner = vec![0u8; size.max(1)];
    Some((owner.as_mut_ptr(), Free::Owned { _memory: owner }))
}

/// Block buffer over a fresh zeroed allocation of `n` bytes.
pub fn new_owned(n: usize) -> CFTypeRef {
    let mut v = vec![0u8; n.max(1)];
    let ptr = v.as_mut_ptr();
    make(vec![Seg { ptr, len: n, free: Free::Owned { _memory: v }, parent: std::ptr::null() }])
}
/// Block buffer owning a copy of `data`.
pub fn from_bytes(data: &[u8]) -> CFTypeRef {
    let mut v = data.to_vec();
    if v.is_empty() {
        v.push(0);
    }
    let ptr = v.as_mut_ptr();
    make(vec![Seg { ptr, len: data.len(), free: Free::Owned { _memory: v }, parent: std::ptr::null() }])
}
/// Whole contents (copied).
pub fn bytes(p: CFTypeRef) -> Option<Vec<u8>> {
    with(p, |b| {
        let g = lock(&b.segs);
        let mut out = Vec::with_capacity(g.iter().map(|s| s.len).sum());
        for s in g.iter() {
            out.extend_from_slice(unsafe { std::slice::from_raw_parts(s.ptr, s.len) });
        }
        out
    })
}
pub fn len(p: CFTypeRef) -> usize {
    with(p, |b| b.total()).unwrap_or(0)
}
/// Pointer to a contiguous run at `off` and how many bytes follow it inside the segment.
pub fn pointer_at(p: CFTypeRef, off: usize) -> Option<(*mut u8, usize)> {
    with(p, |b| {
        let g = lock(&b.segs);
        let mut at = 0;
        for s in g.iter() {
            if off < at + s.len {
                return Some((unsafe { s.ptr.add(off - at) }, s.len - (off - at)));
            }
            at += s.len;
        }
        None
    })?
}

pub unsafe extern "C" fn CMBlockBufferGetTypeID() -> usize {
    type_id()
}

pub unsafe extern "C" fn CMBlockBufferCreateEmpty(_a: CFTypeRef, _cap: u32, _flags: u32, out: *mut CFTypeRef) -> i32 {
    if out.is_null() {
        return ERR_BAD_POINTER;
    }
    *out = make(Vec::new());
    0
}

pub unsafe extern "C" fn CMBlockBufferCreateWithMemoryBlock(_a: CFTypeRef, mem: *mut u8, block_len: usize, block_alloc: CFTypeRef, src: *const CustomSource, offset: usize, data_len: usize, _flags: u32, out: *mut CFTypeRef) -> i32 {
    if out.is_null() {
        return ERR_BAD_POINTER;
    }
    if offset > block_len || data_len > block_len - offset {
        return ERR_BAD_LENGTH;
    }
    let data_len = if data_len == 0 && offset < block_len { block_len - offset } else { data_len };
    let seg = if mem.is_null() {
        match allocate(block_len, src) {
            Some((ptr, free)) => Seg { ptr: ptr.add(offset), len: data_len, free, parent: std::ptr::null() },
            None => return ERR_BLOCK_ALLOC,
        }
    } else {
        mem_seg(mem.add(offset), data_len, block_alloc, src, mem, block_len)
    };
    *out = make(vec![seg]);
    0
}

pub unsafe extern "C" fn CMBlockBufferAppendMemoryBlock(buf: CFTypeRef, mem: *mut u8, block_len: usize, block_alloc: CFTypeRef, src: *const CustomSource, offset: usize, data_len: usize, _flags: u32) -> i32 {
    if with(buf, |_| ()).is_none() {
        return ERR_BAD_POINTER;
    }
    if offset > block_len || data_len > block_len - offset {
        return ERR_BAD_LENGTH;
    }
    let seg = if mem.is_null() {
        match allocate(block_len, src) {
            Some((ptr, free)) => Seg { ptr: ptr.add(offset), len: data_len, free, parent: std::ptr::null() },
            None => return ERR_BLOCK_ALLOC,
        }
    } else {
        mem_seg(mem.add(offset), data_len, block_alloc, src, mem, block_len)
    };
    with(buf, |b| lock(&b.segs).push(seg));
    0
}

fn ref_segs(target: CFTypeRef, offset: usize, length: usize) -> Result<Vec<Seg>, i32> {
    let total = len(target);
    if offset > total {
        return Err(ERR_BAD_OFFSET);
    }
    let length = if length == 0 { total - offset } else { length };
    if length > total - offset {
        return Err(ERR_BAD_LENGTH);
    }
    let mut out = Vec::new();
    let mut at = 0usize;
    let mut remaining = length;
    let mut start = offset;
    with(target, |b| {
        let g = lock(&b.segs);
        for s in g.iter() {
            if remaining == 0 {
                break;
            }
            if start >= at + s.len {
                at += s.len;
                continue;
            }
            let o = start - at;
            let n = (s.len - o).min(remaining);
            cf::retain(target);
            out.push(Seg { ptr: unsafe { s.ptr.add(o) }, len: n, free: Free::None, parent: target });
            remaining -= n;
            start += n;
            at += s.len;
        }
    });
    Ok(out)
}

pub unsafe extern "C" fn CMBlockBufferAppendBufferReference(buf: CFTypeRef, target: CFTypeRef, offset: usize, length: usize, _flags: u32) -> i32 {
    if with(buf, |_| ()).is_none() || with(target, |_| ()).is_none() {
        return ERR_BAD_POINTER;
    }
    match ref_segs(target, offset, length) {
        Ok(segs) => {
            with(buf, |b| lock(&b.segs).extend(segs));
            0
        }
        Err(e) => e,
    }
}
pub unsafe extern "C" fn CMBlockBufferCreateWithBufferReference(_a: CFTypeRef, target: CFTypeRef, offset: usize, length: usize, _flags: u32, out: *mut CFTypeRef) -> i32 {
    if out.is_null() || with(target, |_| ()).is_none() {
        return ERR_BAD_POINTER;
    }
    match ref_segs(target, offset, length) {
        Ok(segs) => {
            *out = make(segs);
            0
        }
        Err(e) => e,
    }
}
pub unsafe extern "C" fn CMBlockBufferCreateContiguous(_a: CFTypeRef, src: CFTypeRef, _ba: CFTypeRef, _custom: *const CustomSource, offset: usize, length: usize, flags: u32, out: *mut CFTypeRef) -> i32 {
    if out.is_null() || with(src, |_| ()).is_none() {
        return ERR_BAD_POINTER;
    }
    let total = len(src);
    if offset > total {
        return ERR_BAD_OFFSET;
    }
    let length = if length == 0 { total - offset } else { length };
    if length > total - offset {
        return ERR_BAD_LENGTH;
    }
    match ref_segs(src, offset, length) {
        Ok(segs) if segs.len() <= 1 && flags & FLAG_ALWAYS_COPY == 0 => {
            *out = make(segs);
            0
        }
        _ => {
            let all = bytes(src).unwrap_or_default();
            *out = from_bytes(&all[offset..offset + length]);
            0
        }
    }
}

pub unsafe extern "C" fn CMBlockBufferGetDataLength(buf: CFTypeRef) -> usize {
    len(buf)
}
pub unsafe extern "C" fn CMBlockBufferIsEmpty(buf: CFTypeRef) -> u8 {
    u8::from(len(buf) == 0)
}
pub unsafe extern "C" fn CMBlockBufferIsRangeContiguous(buf: CFTypeRef, offset: usize, length: usize) -> u8 {
    let total = len(buf);
    if offset > total {
        return 0;
    }
    let length = if length == 0 { total - offset } else { length };
    match pointer_at(buf, offset) {
        Some((_, avail)) => u8::from(avail >= length),
        None => u8::from(length == 0),
    }
}
pub unsafe extern "C" fn CMBlockBufferAssureBlockMemory(buf: CFTypeRef) -> i32 {
    if with(buf, |_| ()).is_some() { 0 } else { ERR_BAD_POINTER }
}
pub unsafe extern "C" fn CMBlockBufferGetDataPointer(buf: CFTypeRef, offset: usize, len_at: *mut usize, total: *mut usize, data: *mut *mut u8) -> i32 {
    if with(buf, |_| ()).is_none() {
        return ERR_BAD_POINTER;
    }
    let t = len(buf);
    if !total.is_null() {
        *total = t;
    }
    if offset > t || (offset == t && t > 0) {
        return ERR_BAD_OFFSET;
    }
    match pointer_at(buf, offset) {
        Some((p, avail)) => {
            if !len_at.is_null() {
                *len_at = avail;
            }
            if !data.is_null() {
                *data = p;
            }
            0
        }
        None => {
            if !len_at.is_null() {
                *len_at = 0;
            }
            if !data.is_null() {
                *data = std::ptr::null_mut();
            }
            if t == 0 { ERR_EMPTY } else { ERR_BAD_OFFSET }
        }
    }
}
pub unsafe extern "C" fn CMBlockBufferAccessDataBytes(buf: CFTypeRef, offset: usize, length: usize, temp: *mut u8, out: *mut *mut u8) -> i32 {
    if out.is_null() {
        return ERR_BAD_POINTER;
    }
    if let Some((p, avail)) = pointer_at(buf, offset) {
        if avail >= length {
            *out = p;
            return 0;
        }
    }
    if temp.is_null() {
        return ERR_BAD_POINTER;
    }
    let r = CMBlockBufferCopyDataBytes(buf, offset, length, temp);
    if r == 0 {
        *out = temp;
    }
    r
}
pub unsafe extern "C" fn CMBlockBufferCopyDataBytes(buf: CFTypeRef, offset: usize, length: usize, dest: *mut u8) -> i32 {
    let Some(all) = bytes(buf) else { return ERR_BAD_POINTER };
    if offset > all.len() {
        return ERR_BAD_OFFSET;
    }
    if length > all.len() - offset {
        return ERR_BAD_LENGTH;
    }
    if dest.is_null() {
        return ERR_BAD_POINTER;
    }
    std::ptr::copy_nonoverlapping(all.as_ptr().add(offset), dest, length);
    0
}
pub unsafe extern "C" fn CMBlockBufferReplaceDataBytes(src: *const u8, buf: CFTypeRef, offset: usize, length: usize) -> i32 {
    let total = len(buf);
    if offset > total {
        return ERR_BAD_OFFSET;
    }
    if length > total - offset {
        return ERR_BAD_LENGTH;
    }
    if src.is_null() {
        return ERR_BAD_POINTER;
    }
    let mut done = 0;
    while done < length {
        let Some((p, avail)) = pointer_at(buf, offset + done) else { return ERR_BAD_OFFSET };
        let n = avail.min(length - done);
        std::ptr::copy_nonoverlapping(src.add(done), p, n);
        done += n;
    }
    0
}
pub unsafe extern "C" fn CMBlockBufferFillDataBytes(fill: u8, buf: CFTypeRef, offset: usize, length: usize) -> i32 {
    let total = len(buf);
    if offset > total {
        return ERR_BAD_OFFSET;
    }
    let length = if length == 0 { total - offset } else { length };
    if length > total - offset {
        return ERR_BAD_LENGTH;
    }
    let mut done = 0;
    while done < length {
        let Some((p, avail)) = pointer_at(buf, offset + done) else { return ERR_BAD_OFFSET };
        let n = avail.min(length - done);
        std::ptr::write_bytes(p, fill, n);
        done += n;
    }
    0
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let entries: &[(&'static str, *const ())] = &[
        ("_CMBlockBufferGetTypeID", CMBlockBufferGetTypeID as *const ()),
        ("_CMBlockBufferCreateEmpty", CMBlockBufferCreateEmpty as *const ()),
        ("_CMBlockBufferCreateWithMemoryBlock", CMBlockBufferCreateWithMemoryBlock as *const ()),
        ("_CMBlockBufferAppendMemoryBlock", CMBlockBufferAppendMemoryBlock as *const ()),
        ("_CMBlockBufferAppendBufferReference", CMBlockBufferAppendBufferReference as *const ()),
        ("_CMBlockBufferCreateWithBufferReference", CMBlockBufferCreateWithBufferReference as *const ()),
        ("_CMBlockBufferCreateContiguous", CMBlockBufferCreateContiguous as *const ()),
        ("_CMBlockBufferGetDataLength", CMBlockBufferGetDataLength as *const ()),
        ("_CMBlockBufferIsEmpty", CMBlockBufferIsEmpty as *const ()),
        ("_CMBlockBufferIsRangeContiguous", CMBlockBufferIsRangeContiguous as *const ()),
        ("_CMBlockBufferAssureBlockMemory", CMBlockBufferAssureBlockMemory as *const ()),
        ("_CMBlockBufferGetDataPointer", CMBlockBufferGetDataPointer as *const ()),
        ("_CMBlockBufferAccessDataBytes", CMBlockBufferAccessDataBytes as *const ()),
        ("_CMBlockBufferCopyDataBytes", CMBlockBufferCopyDataBytes as *const ()),
        ("_CMBlockBufferReplaceDataBytes", CMBlockBufferReplaceDataBytes as *const ()),
        ("_CMBlockBufferFillDataBytes", CMBlockBufferFillDataBytes as *const ()),
    ];
    syms.extend(entries.iter().map(|&(name, f)| (name, f as usize)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_append_reference_contiguous() {
        let mut data = *b"hello world";
        unsafe {
            let mut b = std::ptr::null();
            // memory the caller keeps (kCFAllocatorNull)
            let null_alloc = obuntu_abi_darwin::cf_extra::K_CF_ALLOCATOR_NULL.0;
            assert_eq!(CMBlockBufferCreateWithMemoryBlock(std::ptr::null(), data.as_mut_ptr(), 11, null_alloc, std::ptr::null(), 0, 11, 0, &mut b), 0);
            assert_eq!(CMBlockBufferGetDataLength(b), 11);
            let (mut at, mut total, mut p) = (0usize, 0usize, std::ptr::null_mut());
            assert_eq!(CMBlockBufferGetDataPointer(b, 6, &mut at, &mut total, &mut p), 0);
            assert_eq!((at, total), (5, 11));
            assert_eq!(std::slice::from_raw_parts(p, 5), b"world");
            // an empty buffer + two appended pieces
            let mut e = std::ptr::null();
            assert_eq!(CMBlockBufferCreateEmpty(std::ptr::null(), 0, 0, &mut e), 0);
            assert_eq!(CMBlockBufferAppendBufferReference(e, b, 0, 5, 0), 0);
            assert_eq!(CMBlockBufferAppendBufferReference(e, b, 6, 5, 0), 0);
            assert_eq!(CMBlockBufferGetDataLength(e), 10);
            assert_eq!(CMBlockBufferIsRangeContiguous(e, 0, 10), 0);
            assert_eq!(bytes(e).unwrap(), b"helloworld");
            let mut c = std::ptr::null();
            assert_eq!(CMBlockBufferCreateContiguous(std::ptr::null(), e, std::ptr::null(), std::ptr::null(), 0, 0, 0, &mut c), 0);
            assert_eq!(CMBlockBufferIsRangeContiguous(c, 0, 10), 1);
            let mut out = [0u8; 4];
            assert_eq!(CMBlockBufferCopyDataBytes(c, 3, 4, out.as_mut_ptr()), 0);
            assert_eq!(&out, b"lowo");
            assert_eq!(CMBlockBufferReplaceDataBytes(b"XY".as_ptr(), c, 0, 2), 0);
            assert_eq!(&bytes(c).unwrap()[..4], b"XYll");
            assert_eq!(CMBlockBufferCopyDataBytes(c, 8, 4, out.as_mut_ptr()), ERR_BAD_LENGTH);
            for o in [c, e, b] {
                cf::release(o);
            }
        }
    }
}
