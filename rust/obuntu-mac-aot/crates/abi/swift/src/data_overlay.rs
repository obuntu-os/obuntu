//! Apple Darwin `Foundation.Data` and `Foundation.__DataStorage` Swift 5/6 overlay.
//!
//! Matches the exact 16-byte Darwin `Foundation.Data._Representation` tagged layout:
//! - Tag `0` (`DATA_TAG_INLINE`): `len <= 14`, bytes in `raw[0..len]`, `len` in byte 15 (`(w1 >> 56) & 0x0f`).
//! - Tag `1` (`DATA_TAG_SLICE` / `InlineSlice`): `w0 = ((end as u64) << 32) | (start as u64)`,
//!   `w1 = (1 << 62) | (__DataStorage* & 0x3fff_ffff_ffff_ffff)`.
//! - Tag `2` (`DATA_TAG_LARGE_SLICE` / `LargeSlice`): `w0 = RangeReference*`,
//!   `w1 = (2 << 62) | (__DataStorage* & 0x3fff_ffff_ffff_ffff)`.
//! - Tag `3` (`DATA_TAG_EMPTY`): `w0 = 0`, `w1 = 3 << 62`.

use crate::heap::{swift_allocObject, swift_release, swift_retain, SwiftHeapObject};
use crate::metadata::{
    alloc_nominal_descriptor, intern_mangled_type, MetadataResponse,
    NominalTypeDescriptor, KIND_CLASS, KIND_ENUM, KIND_STRUCT,
};
use crate::stdlib::{SwiftHasher, SwiftString};
use crate::swiftcc::SwiftFrame;
use obuntu_abi_foundation::init_foundation_classes;
use obuntu_abi_foundation::values::{nsdata_from_bytes, nsdata_to_vec};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::OnceLock;

const DATA_TAG_INLINE: u64 = 0;
const DATA_TAG_SLICE: u64 = 1;
const DATA_TAG_LARGE_SLICE: u64 = 2;
const DATA_TAG_EMPTY: u64 = 3;
const DATA_PTR_MASK: u64 = 0x3fff_ffff_ffff_ffff;

extern "C" {
    fn malloc(size: usize) -> *mut c_void;
    fn calloc(nmemb: usize, size: usize) -> *mut c_void;
    fn realloc(ptr: *mut c_void, size: usize) -> *mut c_void;
}

#[inline]
fn valid_ptr(addr: u64) -> bool {
    let a = addr as usize;
    a >= 0x1000 && a < 0x0000_8000_0000_0000 && (a & 7) == 0
}

#[inline]
fn valid_byte_ptr(addr: u64) -> bool {
    let a = addr as usize;
    a >= 0x1000 && a < 0x0000_8000_0000_0000
}

/// Exact Darwin Swift heap object layout for `Foundation.__DataStorage`.
#[repr(C)]
pub struct SwiftDataStorage {
    pub isa: *const c_void,
    pub refcounts: usize,
    pub bytes: *mut u8,
    pub length: usize,
    pub capacity: usize,
    pub offset: usize,
    pub need_to_zero: u8,
    pub _pad: [u8; 7],
    pub dealloc_flag: usize,
}

/// Exact Darwin Swift heap object layout for `Foundation.Data.RangeReference` (32 bytes).
#[repr(C)]
pub struct SwiftDataRangeRef {
    pub isa: *const c_void,
    pub refcounts: usize,
    pub lower: usize,
    pub upper: usize,
}

struct DataOverlayTypes {
    storage_meta: *const c_void,
    storage_desc: *const NominalTypeDescriptor,
    range_ref_meta: *const c_void,
    range_ref_desc: *const NominalTypeDescriptor,
    repr_meta: *const c_void,
    repr_desc: *const NominalTypeDescriptor,
    dealloc_meta: *const c_void,
    dealloc_desc: *const NominalTypeDescriptor,
    iter_meta: *const c_void,
    iter_desc: *const NominalTypeDescriptor,
    conf_seq: usize,
    conf_bidir: usize,
    conf_hash: usize,
    conf_enc: usize,
    conf_dec: usize,
    conf_data_proto: usize,
    conf_transferable: usize,
    conf_iter_seq: usize,
    wt_contiguous_bytes: usize,
}

unsafe impl Sync for DataOverlayTypes {}
unsafe impl Send for DataOverlayTypes {}

static DATA_OVERLAY_TYPES: OnceLock<DataOverlayTypes> = OnceLock::new();

fn alloc_swift_class_metadata(
    desc: *const NominalTypeDescriptor,
    instance_size: usize,
    instance_align: usize,
) -> *const c_void {
    let words = 1 + (0x80 / std::mem::size_of::<usize>());
    let mut buf = vec![0usize; words].into_boxed_slice();
    buf[0] = crate::metadata::make_class_existential_vwt(8) as usize;
    let raw = Box::into_raw(buf) as *mut usize;
    let meta = unsafe { raw.add(1) as *mut u8 };
    unsafe {
        *(meta.add(0x00) as *mut usize) = KIND_CLASS;
        *(meta.add(0x08) as *mut usize) = 0;
        *(meta.add(0x20) as *mut usize) = 0x2; // Swift class bit
        *(meta.add(0x30) as *mut u32) = instance_size as u32;
        *(meta.add(0x34) as *mut u16) = instance_align.saturating_sub(1) as u16;
        *(meta.add(0x38) as *mut u32) = 0x80;
        *(meta.add(0x40) as *mut usize) = desc as usize;
    }
    meta as *const c_void
}

fn data_overlay_types() -> &'static DataOverlayTypes {
    DATA_OVERLAY_TYPES.get_or_init(|| {
        let storage_desc = alloc_nominal_descriptor(0x0000_0050, "__DataStorage");
        let storage_meta = alloc_swift_class_metadata(
            storage_desc,
            std::mem::size_of::<SwiftDataStorage>(),
            std::mem::align_of::<SwiftDataStorage>(),
        );
        crate::metadata::register_mangled_type("10Foundation13__DataStorageC", storage_meta);

        let range_ref_desc = alloc_nominal_descriptor(0x0000_0050, "RangeReference");
        let range_ref_meta = alloc_swift_class_metadata(
            range_ref_desc,
            std::mem::size_of::<SwiftDataRangeRef>(),
            std::mem::align_of::<SwiftDataRangeRef>(),
        );
        crate::metadata::register_mangled_type("10Foundation4DataV14RangeReferenceC", range_ref_meta);

        let repr_desc = alloc_nominal_descriptor(0x0000_0052, "_Representation");
        let (repr_meta, _) = intern_mangled_type(
            "10Foundation4DataV15_RepresentationO",
            KIND_ENUM,
            16,
            8,
            repr_desc as *const c_void,
        );
        unsafe { *(repr_meta as *mut usize).sub(1) = crate::value_witness::data_vwt() as usize };

        let dealloc_desc = alloc_nominal_descriptor(0x0000_0052, "Deallocator");
        let (dealloc_meta, _) = intern_mangled_type(
            "10Foundation4DataV11DeallocatorO",
            KIND_ENUM,
            24,
            8,
            dealloc_desc as *const c_void,
        );

        let iter_desc = alloc_nominal_descriptor(0x0000_0051, "Iterator");
        let (iter_meta, _) = intern_mangled_type(
            "10Foundation4DataV8IteratorV",
            KIND_STRUCT,
            24,
            8,
            iter_desc as *const c_void,
        );

        let alloc_conf = || Box::into_raw(Box::new([0u32; 4])) as usize;
        let wt = Box::into_raw(Box::new([0usize; 8])) as usize;
        DataOverlayTypes {
            storage_meta,
            storage_desc,
            range_ref_meta,
            range_ref_desc,
            repr_meta,
            repr_desc,
            dealloc_meta,
            dealloc_desc,
            iter_meta,
            iter_desc,
            conf_seq: alloc_conf(),
            conf_bidir: alloc_conf(),
            conf_hash: alloc_conf(),
            conf_enc: alloc_conf(),
            conf_dec: alloc_conf(),
            conf_data_proto: alloc_conf(),
            conf_transferable: alloc_conf(),
            conf_iter_seq: alloc_conf(),
            wt_contiguous_bytes: wt,
        }
    })
}

pub fn data_storage_class_meta() -> *const c_void {
    data_overlay_types().storage_meta
}

/// Allocate and initialize a `SwiftDataStorage` heap object holding a copy of `bytes`.
pub fn alloc_data_storage_copy(src: *const u8, len: usize) -> *mut SwiftDataStorage {
    let dt = data_overlay_types();
    let raw = swift_allocObject(
        dt.storage_meta,
        std::mem::size_of::<SwiftDataStorage>(),
        std::mem::align_of::<SwiftDataStorage>() - 1,
    ) as *mut SwiftDataStorage;
    init_data_storage_copy(raw, src, len)
}

fn init_data_storage_copy(
    storage: *mut SwiftDataStorage,
    src: *const u8,
    len: usize,
) -> *mut SwiftDataStorage {
    if storage.is_null() {
        return std::ptr::null_mut();
    }
    let cap = len.max(1);
    let buf = unsafe {
        if !src.is_null() && len > 0 {
            let p = malloc(cap) as *mut u8;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(src, p, len);
            }
            p
        } else {
            calloc(cap, 1) as *mut u8
        }
    };
    unsafe {
        (*storage).bytes = buf;
        (*storage).length = len;
        (*storage).capacity = if buf.is_null() { 0 } else { cap };
        (*storage).offset = 0;
        (*storage).need_to_zero = 0;
        (*storage).dealloc_flag = 0;
    }
    storage
}

fn clone_data_storage(orig: *const SwiftDataStorage) -> *mut SwiftDataStorage {
    if orig.is_null() {
        return alloc_data_storage_copy(std::ptr::null(), 0);
    }
    let (src, len, off) = unsafe { ((*orig).bytes as *const u8, (*orig).length, (*orig).offset) };
    let cloned = alloc_data_storage_copy(src, len);
    if !cloned.is_null() {
        unsafe {
            (*cloned).offset = off;
        }
    }
    cloned
}

/// 16-byte Darwin `Foundation.Data` value matching `Data._Representation`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct SwiftData {
    pub w0: u64,
    pub w1: u64,
}

impl SwiftData {
    pub fn empty() -> Self {
        Self {
            w0: 0,
            w1: DATA_TAG_EMPTY << 62,
        }
    }

    pub fn from_bytes(bytes: &[u8]) -> Self {
        if bytes.is_empty() {
            return Self::empty();
        }
        if bytes.len() <= 14 {
            let mut raw = [0u8; 16];
            raw[..bytes.len()].copy_from_slice(bytes);
            let w0 = u64::from_le_bytes(raw[0..8].try_into().unwrap());
            let mut w1 = u64::from_le_bytes(raw[8..16].try_into().unwrap());
            w1 &= 0x00ff_ffff_ffff_ffff;
            w1 |= (bytes.len() as u64) << 56;
            Self { w0, w1 }
        } else {
            let storage = alloc_data_storage_copy(bytes.as_ptr(), bytes.len());
            if bytes.len() <= 0x7fff_fffe {
                Self {
                    w0: (bytes.len() as u64) << 32,
                    w1: (DATA_TAG_SLICE << 62) | ((storage as u64) & DATA_PTR_MASK),
                }
            } else {
                let dt = data_overlay_types();
                let rr = swift_allocObject(
                    dt.range_ref_meta,
                    std::mem::size_of::<SwiftDataRangeRef>(),
                    7,
                ) as *mut SwiftDataRangeRef;
                unsafe {
                    (*rr).lower = 0;
                    (*rr).upper = bytes.len();
                }
                Self {
                    w0: rr as u64,
                    w1: (DATA_TAG_LARGE_SLICE << 62) | ((storage as u64) & DATA_PTR_MASK),
                }
            }
        }
    }

    pub fn len(self) -> usize {
        match self.w1 >> 62 {
            DATA_TAG_EMPTY => 0,
            DATA_TAG_INLINE => ((self.w1 >> 56) & 0x0f) as usize,
            DATA_TAG_SLICE => {
                let start = (self.w0 & 0xffff_ffff) as usize;
                let end = (self.w0 >> 32) as usize;
                end.saturating_sub(start)
            }
            DATA_TAG_LARGE_SLICE => {
                if valid_ptr(self.w0) {
                    let rr = unsafe { &*(self.w0 as *const SwiftDataRangeRef) };
                    rr.upper.saturating_sub(rr.lower)
                } else {
                    0
                }
            }
            _ => 0,
        }
    }

    pub fn is_empty(self) -> bool {
        self.len() == 0
    }

    pub fn to_vec(self) -> Vec<u8> {
        match self.w1 >> 62 {
            DATA_TAG_EMPTY => Vec::new(),
            DATA_TAG_INLINE => {
                let len = ((self.w1 >> 56) & 0x0f) as usize;
                let mut raw = [0u8; 16];
                raw[0..8].copy_from_slice(&self.w0.to_le_bytes());
                raw[8..16].copy_from_slice(&self.w1.to_le_bytes());
                raw[..len.min(14)].to_vec()
            }
            DATA_TAG_SLICE => {
                let ptr = self.w1 & DATA_PTR_MASK;
                if !valid_ptr(ptr) {
                    return Vec::new();
                }
                let st = unsafe { &*(ptr as *const SwiftDataStorage) };
                if st.bytes.is_null() || st.length == 0 {
                    return Vec::new();
                }
                let start = ((self.w0 & 0xffff_ffff) as usize).saturating_sub(st.offset);
                let end = ((self.w0 >> 32) as usize).saturating_sub(st.offset);
                let lo = start.min(st.length);
                let hi = end.min(st.length);
                if hi <= lo {
                    return Vec::new();
                }
                unsafe { std::slice::from_raw_parts(st.bytes.add(lo), hi - lo).to_vec() }
            }
            DATA_TAG_LARGE_SLICE => {
                let ptr = self.w1 & DATA_PTR_MASK;
                if !valid_ptr(ptr) || !valid_ptr(self.w0) {
                    return Vec::new();
                }
                let st = unsafe { &*(ptr as *const SwiftDataStorage) };
                let rr = unsafe { &*(self.w0 as *const SwiftDataRangeRef) };
                if st.bytes.is_null() || st.length == 0 {
                    return Vec::new();
                }
                let lo = rr.lower.saturating_sub(st.offset).min(st.length);
                let hi = rr.upper.saturating_sub(st.offset).min(st.length);
                if hi <= lo {
                    return Vec::new();
                }
                unsafe { std::slice::from_raw_parts(st.bytes.add(lo), hi - lo).to_vec() }
            }
            _ => Vec::new(),
        }
    }
}

pub extern "C" fn swift_data_init_empty() -> SwiftData {
    SwiftData::empty()
}

pub extern "C" fn swift_data_count(d: SwiftData) -> usize {
    d.len()
}

pub extern "C" fn swift_data_bridge_to_objc(d: SwiftData) -> *mut c_void {
    init_foundation_classes();
    nsdata_from_bytes(&d.to_vec())
}

pub extern "C" fn swift_data_bridge_from_objc(nsdata: *const c_void) -> SwiftData {
    init_foundation_classes();
    if nsdata.is_null() {
        return SwiftData::empty();
    }
    let bytes = nsdata_to_vec(nsdata).unwrap_or_default();
    SwiftData::from_bytes(&bytes)
}

// --- Metadata accessors ---

extern "C" fn ma_data_storage(_req: usize) -> MetadataResponse {
    MetadataResponse {
        value: data_overlay_types().storage_meta,
        state: 0,
    }
}

extern "C" fn ma_data_range_ref(_req: usize) -> MetadataResponse {
    MetadataResponse {
        value: data_overlay_types().range_ref_meta,
        state: 0,
    }
}

extern "C" fn ma_data_repr(_req: usize) -> MetadataResponse {
    MetadataResponse {
        value: data_overlay_types().repr_meta,
        state: 0,
    }
}

extern "C" fn ma_data_deallocator(_req: usize) -> MetadataResponse {
    MetadataResponse {
        value: data_overlay_types().dealloc_meta,
        state: 0,
    }
}

extern "C" fn ma_data_iterator(_req: usize) -> MetadataResponse {
    MetadataResponse {
        value: data_overlay_types().iter_meta,
        state: 0,
    }
}

// --- Base64 helpers (zero external deps) ---

const B64_ENC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_ENC[((n >> 18) & 0x3f) as usize] as char);
        out.push(B64_ENC[((n >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            B64_ENC[((n >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            B64_ENC[(n & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let mut vals = Vec::with_capacity(s.len());
    for b in s.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\n' | b'\r' | b' ' | b'\t' => continue,
            _ => return None,
        };
        vals.push(v);
    }
    let mut out = Vec::with_capacity(vals.len() * 3 / 4);
    let mut i = 0;
    while i + 1 < vals.len() {
        let a = vals[i] as u32;
        let b = vals[i + 1] as u32;
        out.push(((a << 2) | (b >> 4)) as u8);
        if i + 2 < vals.len() {
            let c = vals[i + 2] as u32;
            out.push((((b & 0xf) << 4) | (c >> 2)) as u8);
            if i + 3 < vals.len() {
                let d = vals[i + 3] as u32;
                out.push((((c & 0x3) << 6) | d) as u8);
            }
        }
        i += 4;
    }
    Some(out)
}

// --- `swiftcc` bodies for `__DataStorage` and `Data` ---

#[cfg(target_arch = "x86_64")]
extern "C" fn body_ds_init_bytes_len(f: &mut SwiftFrame) {
    let storage = f.self_ as *mut SwiftDataStorage;
    let src = f.arg(0) as *const u8;
    let len = f.arg(1) as usize;
    let res = init_data_storage_copy(storage, src, len);
    f.ret1(res as u64);
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_ds_init_full(f: &mut SwiftFrame) {
    // init(bytes: UnsafeMutableRawPointer?, length: Int, copy: Bool, deallocator: ((UnsafeMutableRawPointer, Int) -> Void)?, offset: Int)
    let storage = f.self_ as *mut SwiftDataStorage;
    let src = f.arg(0) as *mut u8;
    let len = f.arg(1) as usize;
    let copy = (f.arg(2) & 1) != 0;
    let offset = f.arg(5) as usize;
    if storage.is_null() {
        f.ret1(0);
        return;
    }
    if copy || src.is_null() {
        init_data_storage_copy(storage, src as *const u8, len);
    } else {
        unsafe {
            (*storage).bytes = src;
            (*storage).length = len;
            (*storage).capacity = len;
            (*storage).need_to_zero = 0;
            (*storage).dealloc_flag = 1;
        }
    }
    unsafe {
        (*storage).offset = if offset < 0x1_0000_0000 { offset } else { 0 };
    }
    f.ret1(storage as u64);
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_ds_init_length(f: &mut SwiftFrame) {
    let storage = f.self_ as *mut SwiftDataStorage;
    let len = f.arg(0) as usize;
    let res = init_data_storage_copy(storage, std::ptr::null(), len);
    f.ret1(res as u64);
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_ds_init_capacity(f: &mut SwiftFrame) {
    let storage = f.self_ as *mut SwiftDataStorage;
    let cap = (f.arg(0) as usize).max(1);
    if !storage.is_null() {
        let buf = unsafe { calloc(cap, 1) as *mut u8 };
        unsafe {
            (*storage).bytes = buf;
            (*storage).length = 0;
            (*storage).capacity = if buf.is_null() { 0 } else { cap };
            (*storage).offset = 0;
            (*storage).need_to_zero = 0;
            (*storage).dealloc_flag = 0;
        }
    }
    f.ret1(storage as u64);
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_ds_get_bytes(f: &mut SwiftFrame) {
    let bytes = if valid_ptr(f.self_) {
        unsafe { (*(f.self_ as *const SwiftDataStorage)).bytes as u64 }
    } else {
        0
    };
    f.ret1(bytes);
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_ds_get_length(f: &mut SwiftFrame) {
    let len = if valid_ptr(f.self_) {
        unsafe { (*(f.self_ as *const SwiftDataStorage)).length as u64 }
    } else {
        0
    };
    f.ret1(len);
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_ds_get_offset(f: &mut SwiftFrame) {
    let off = if valid_ptr(f.self_) {
        unsafe { (*(f.self_ as *const SwiftDataStorage)).offset as u64 }
    } else {
        0
    };
    f.ret1(off);
}

#[cfg(target_arch = "x86_64")]
extern "C" fn data_coro_resume_noop(_buf: *mut c_void, _abort: bool) {}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_ds_modify_capacity(f: &mut SwiftFrame) {
    let cap_ptr = if valid_ptr(f.self_) {
        unsafe { std::ptr::addr_of_mut!((*(f.self_ as *mut SwiftDataStorage)).capacity) as u64 }
    } else {
        0
    };
    f.ret2(data_coro_resume_noop as *const () as u64, cap_ptr);
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_data_slice_ensure_unique(f: &mut SwiftFrame) {
    // Mutating InlineSlice / LargeSlice: self_ points to (w0, w1) or (range, storage)
    if !valid_ptr(f.self_) {
        return;
    }
    let slot = f.self_ as *mut SwiftData;
    let d = unsafe { *slot };
    let tag = d.w1 >> 62;
    if tag == DATA_TAG_SLICE || tag == DATA_TAG_LARGE_SLICE {
        let ptr = d.w1 & DATA_PTR_MASK;
        if valid_ptr(ptr) {
            let st = ptr as *const SwiftDataStorage;
            let rc = unsafe { (*st).refcounts };
            if rc > 2 {
                let cloned = clone_data_storage(st);
                swift_release(ptr as *mut SwiftHeapObject);
                unsafe {
                    (*slot).w1 = (tag << 62) | ((cloned as u64) & DATA_PTR_MASK);
                }
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_data_repr_init_buf(f: &mut SwiftFrame) {
    // Data._Representation.init(_ buffer: UnsafeRawBufferPointer) -> (base: arg0, count: arg1)
    let base = f.arg(0);
    let count = f.arg(1) as usize;
    let d = if valid_byte_ptr(base) && count > 0 {
        SwiftData::from_bytes(unsafe { std::slice::from_raw_parts(base as *const u8, count) })
    } else {
        SwiftData::empty()
    };
    f.ret2(d.w0, d.w1);
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_data_repr_append_buf(f: &mut SwiftFrame) {
    if !valid_ptr(f.self_) {
        return;
    }
    let base = f.arg(0);
    let count = f.arg(1) as usize;
    if !valid_byte_ptr(base) || count == 0 {
        return;
    }
    let slot = f.self_ as *mut SwiftData;
    let old = unsafe { *slot };
    let mut bytes = old.to_vec();
    bytes.extend_from_slice(unsafe { std::slice::from_raw_parts(base as *const u8, count) });
    let new_d = SwiftData::from_bytes(&bytes);
    if (old.w1 >> 62) == DATA_TAG_SLICE || (old.w1 >> 62) == DATA_TAG_LARGE_SLICE {
        swift_release((old.w1 & DATA_PTR_MASK) as *mut SwiftHeapObject);
    }
    unsafe {
        *slot = new_d;
    }
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_data_append_data(f: &mut SwiftFrame) {
    if !valid_ptr(f.self_) {
        return;
    }
    let other = SwiftData {
        w0: f.arg(0),
        w1: f.arg(1),
    };
    let other_bytes = other.to_vec();
    if other_bytes.is_empty() {
        return;
    }
    let slot = f.self_ as *mut SwiftData;
    let old = unsafe { *slot };
    let mut bytes = old.to_vec();
    bytes.extend_from_slice(&other_bytes);
    let new_d = SwiftData::from_bytes(&bytes);
    if (old.w1 >> 62) == DATA_TAG_SLICE || (old.w1 >> 62) == DATA_TAG_LARGE_SLICE {
        swift_release((old.w1 & DATA_PTR_MASK) as *mut SwiftHeapObject);
    }
    unsafe {
        *slot = new_d;
    }
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_data_repr_subscript_byte(f: &mut SwiftFrame) {
    // arg0 = index, arg1 = w0, arg2 = w1
    let idx = f.arg(0) as usize;
    let d = SwiftData {
        w0: f.arg(1),
        w1: f.arg(2),
    };
    let bytes = d.to_vec();
    f.ret1(bytes.get(idx).copied().unwrap_or(0) as u64);
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_data_subdata(f: &mut SwiftFrame) {
    // arg0 = lower, arg1 = upper, arg2 = w0, arg3 = w1
    let lo = f.arg(0) as usize;
    let hi = f.arg(1) as usize;
    let d = SwiftData {
        w0: f.arg(2),
        w1: f.arg(3),
    };
    let bytes = d.to_vec();
    let s = lo.min(bytes.len());
    let e = hi.min(bytes.len()).max(s);
    let sub = SwiftData::from_bytes(&bytes[s..e]);
    f.ret2(sub.w0, sub.w1);
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_data_repr_set_count(f: &mut SwiftFrame) {
    if !valid_ptr(f.self_) {
        return;
    }
    let new_len = f.arg(0) as usize;
    let slot = f.self_ as *mut SwiftData;
    let old = unsafe { *slot };
    let mut bytes = old.to_vec();
    bytes.resize(new_len, 0);
    let new_d = SwiftData::from_bytes(&bytes);
    if (old.w1 >> 62) == DATA_TAG_SLICE || (old.w1 >> 62) == DATA_TAG_LARGE_SLICE {
        swift_release((old.w1 & DATA_PTR_MASK) as *mut SwiftHeapObject);
    }
    unsafe {
        *slot = new_d;
    }
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_data_repr_reserve(f: &mut SwiftFrame) {
    if !valid_ptr(f.self_) {
        return;
    }
    let min_cap = f.arg(0) as usize;
    let slot = f.self_ as *mut SwiftData;
    let d = unsafe { *slot };
    if (d.w1 >> 62) == DATA_TAG_SLICE {
        let ptr = d.w1 & DATA_PTR_MASK;
        if valid_ptr(ptr) {
            let st = ptr as *mut SwiftDataStorage;
            unsafe {
                if (*st).capacity < min_cap && (*st).dealloc_flag == 0 {
                    let nb = realloc((*st).bytes as *mut c_void, min_cap) as *mut u8;
                    if !nb.is_null() {
                        (*st).bytes = nb;
                        (*st).capacity = min_cap;
                    }
                }
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_data_repr_reset_bytes(f: &mut SwiftFrame) {
    if !valid_ptr(f.self_) {
        return;
    }
    let lo = f.arg(0) as usize;
    let hi = f.arg(1) as usize;
    let slot = f.self_ as *mut SwiftData;
    let old = unsafe { *slot };
    let mut bytes = old.to_vec();
    if hi > bytes.len() {
        bytes.resize(hi, 0);
    }
    let s = lo.min(bytes.len());
    let e = hi.min(bytes.len());
    for b in &mut bytes[s..e] {
        *b = 0;
    }
    let new_d = SwiftData::from_bytes(&bytes);
    if (old.w1 >> 62) == DATA_TAG_SLICE || (old.w1 >> 62) == DATA_TAG_LARGE_SLICE {
        swift_release((old.w1 & DATA_PTR_MASK) as *mut SwiftHeapObject);
    }
    unsafe {
        *slot = new_d;
    }
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_data_repr_replace_subrange(f: &mut SwiftFrame) {
    if !valid_ptr(f.self_) {
        return;
    }
    let lo = f.arg(0) as usize;
    let hi = f.arg(1) as usize;
    let src = f.arg(2);
    let cnt = f.arg(3) as usize;
    let slot = f.self_ as *mut SwiftData;
    let old = unsafe { *slot };
    let bytes = old.to_vec();
    let s = lo.min(bytes.len());
    let e = hi.min(bytes.len()).max(s);
    let mut out = Vec::with_capacity(bytes.len() - (e - s) + cnt);
    out.extend_from_slice(&bytes[..s]);
    if valid_byte_ptr(src) && cnt > 0 {
        out.extend_from_slice(unsafe { std::slice::from_raw_parts(src as *const u8, cnt) });
    }
    out.extend_from_slice(&bytes[e..]);
    let new_d = SwiftData::from_bytes(&out);
    if (old.w1 >> 62) == DATA_TAG_SLICE || (old.w1 >> 62) == DATA_TAG_LARGE_SLICE {
        swift_release((old.w1 & DATA_PTR_MASK) as *mut SwiftHeapObject);
    }
    unsafe {
        *slot = new_d;
    }
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_data_copy_bytes(f: &mut SwiftFrame) {
    // copyBytes(to pointer: UnsafeMutablePointer<UInt8>, count: Int)
    // arg0 = dst, arg1 = count, arg2 = w0, arg3 = w1
    let dst = f.arg(0);
    let count = f.arg(1) as usize;
    let d = SwiftData {
        w0: f.arg(2),
        w1: f.arg(3),
    };
    if valid_byte_ptr(dst) && count > 0 {
        let bytes = d.to_vec();
        let n = count.min(bytes.len());
        if n > 0 {
            unsafe {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst as *mut u8, n);
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_data_base64_encode(f: &mut SwiftFrame) {
    // base64EncodedString(options: arg0) with self = (arg1, arg2)
    let d = SwiftData {
        w0: f.arg(1),
        w1: f.arg(2),
    };
    let enc = base64_encode(&d.to_vec());
    let sw = SwiftString::from_bytes(enc.as_bytes());
    f.ret2(sw.count_and_flags, sw.object);
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_data_base64_decode(f: &mut SwiftFrame) {
    // init?(base64Encoded: String (arg0, arg1), options: arg2) -> Data?
    let s = SwiftString {
        count_and_flags: f.arg(0),
        object: f.arg(1),
    }
    .to_utf8_string();
    match base64_decode(&s) {
        Some(bytes) => {
            let d = SwiftData::from_bytes(&bytes);
            f.ret2(d.w0, d.w1);
        }
        None => f.ret2(0, 0xff00_0000_0000_0000),
    }
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_data_contents_of_url(f: &mut SwiftFrame) {
    // init(contentsOf url: URL, options:) throws -> Data
    let url_raw = f.arg(0);
    let nsurl = if obuntu_abi_objc::runtime::is_objc_instance(url_raw as *const c_void) {
        url_raw as *mut c_void
    } else if valid_ptr(url_raw) {
        unsafe { *(url_raw as *const *mut c_void) }
    } else {
        std::ptr::null_mut()
    };
    let path = crate::foundation_overlay::swift_url_path(crate::foundation_overlay::SwiftURL { nsurl })
        .to_utf8_string();
    match std::fs::read(&path) {
        Ok(bytes) => {
            let d = SwiftData::from_bytes(&bytes);
            f.ret2(d.w0, d.w1);
        }
        Err(_) => {
            let empty = SwiftData::empty();
            f.ret2(empty.w0, empty.w1);
        }
    }
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_data_write_to_url(f: &mut SwiftFrame) {
    // write(to url: URL (arg0), options: arg1), self = (arg2, arg3)
    let url_raw = f.arg(0);
    let nsurl = if obuntu_abi_objc::runtime::is_objc_instance(url_raw as *const c_void) {
        url_raw as *mut c_void
    } else if valid_ptr(url_raw) {
        unsafe { *(url_raw as *const *mut c_void) }
    } else {
        std::ptr::null_mut()
    };
    let path = crate::foundation_overlay::swift_url_path(crate::foundation_overlay::SwiftURL { nsurl })
        .to_utf8_string();
    let d = SwiftData {
        w0: f.arg(2),
        w1: f.arg(3),
    };
    if !path.is_empty() {
        let _ = std::fs::write(&path, d.to_vec());
    }
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_data_hash_into(f: &mut SwiftFrame) {
    // hash(into hasher: inout Hasher (arg0)), self = (arg1, arg2)
    let hasher = f.arg(0) as *mut SwiftHasher;
    let d = SwiftData {
        w0: f.arg(1),
        w1: f.arg(2),
    };
    if valid_ptr(hasher as u64) {
        let bytes = d.to_vec();
        let mut h = unsafe { (*hasher).state[0] };
        for b in bytes {
            h ^= b as u64;
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        unsafe {
            (*hasher).state[0] = h;
        }
    }
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_data_hash_value(f: &mut SwiftFrame) {
    let d = SwiftData {
        w0: f.arg(0),
        w1: f.arg(1),
    };
    let bytes = d.to_vec();
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    f.ret1(h);
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_data_iter_init(f: &mut SwiftFrame) {
    // Iterator.init(_ data: Data (arg0, arg1), at index: Int (arg2)) -> (w0, w1, idx)
    let d = SwiftData {
        w0: f.arg(0),
        w1: f.arg(1),
    };
    if (d.w1 >> 62) == DATA_TAG_SLICE || (d.w1 >> 62) == DATA_TAG_LARGE_SLICE {
        swift_retain((d.w1 & DATA_PTR_MASK) as *mut SwiftHeapObject);
    }
    let idx = f.arg(2);
    if valid_ptr(f.indirect) {
        unsafe {
            let p = f.indirect as *mut u64;
            *p = d.w0;
            *p.add(1) = d.w1;
            *p.add(2) = idx;
        }
    }
    f.ret4(d.w0, d.w1, idx, 0);
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_data_iter_next(f: &mut SwiftFrame) {
    if !valid_ptr(f.self_) {
        f.ret1(0x100); // Optional<UInt8>.none
        return;
    }
    let p = f.self_ as *mut u64;
    let d = unsafe { SwiftData { w0: *p, w1: *p.add(1) } };
    let idx = unsafe { *p.add(2) as usize };
    let bytes = d.to_vec();
    if idx < bytes.len() {
        unsafe {
            *p.add(2) = (idx + 1) as u64;
        }
        f.ret1(bytes[idx] as u64);
    } else {
        f.ret1(0x100);
    }
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_data_copy_contents(f: &mut SwiftFrame) {
    // _copyContents(initializing ptr: UnsafeMutableBufferPointer<UInt8> (arg0=base, arg1=count)) -> (Iterator, Int)
    let dst = f.arg(0);
    let cap = f.arg(1) as usize;
    let d = SwiftData {
        w0: f.arg(2),
        w1: f.arg(3),
    };
    let bytes = d.to_vec();
    let n = cap.min(bytes.len());
    if valid_byte_ptr(dst) && n > 0 {
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst as *mut u8, n);
        }
    }
    if (d.w1 >> 62) == DATA_TAG_SLICE || (d.w1 >> 62) == DATA_TAG_LARGE_SLICE {
        swift_retain((d.w1 & DATA_PTR_MASK) as *mut SwiftHeapObject);
    }
    if valid_ptr(f.indirect) {
        unsafe {
            let p = f.indirect as *mut u64;
            *p = d.w0;
            *p.add(1) = d.w1;
            *p.add(2) = n as u64;
            *p.add(3) = n as u64;
        }
    }
    f.ret4(d.w0, d.w1, n as u64, n as u64);
}

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ds_init_bytes_len, body_ds_init_bytes_len);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ds_init_full, body_ds_init_full);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ds_init_length, body_ds_init_length);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ds_init_capacity, body_ds_init_capacity);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ds_get_bytes, body_ds_get_bytes);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ds_get_length, body_ds_get_length);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ds_get_offset, body_ds_get_offset);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ds_modify_cap, body_ds_modify_capacity);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_data_ensure_unique, body_data_slice_ensure_unique);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_data_repr_init_buf, body_data_repr_init_buf);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_data_repr_append_buf, body_data_repr_append_buf);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_data_append_data, body_data_append_data);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_data_repr_sub_byte, body_data_repr_subscript_byte);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_data_subdata, body_data_subdata);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_data_repr_set_count, body_data_repr_set_count);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_data_repr_reserve, body_data_repr_reserve);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_data_repr_reset, body_data_repr_reset_bytes);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_data_repr_replace, body_data_repr_replace_subrange);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_data_copy_bytes, body_data_copy_bytes);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_data_b64_enc, body_data_base64_encode);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_data_b64_dec, body_data_base64_decode);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_data_contents_url, body_data_contents_of_url);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_data_write_url, body_data_write_to_url);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_data_hash_into, body_data_hash_into);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_data_hash_value, body_data_hash_value);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_data_iter_init, body_data_iter_init);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_data_iter_next, body_data_iter_next);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_data_copy_contents, body_data_copy_contents);

static DEALLOC_TAG_FREE: u32 = 2;
static DEALLOC_TAG_NONE: u32 = 3;

pub fn register_data_overlay_symbols(syms: &mut HashMap<&'static str, usize>) {
    let dt = data_overlay_types();

    syms.insert("_$s10Foundation13__DataStorageCMa", ma_data_storage as *const () as usize);
    syms.insert("_$s10Foundation13__DataStorageCMn", dt.storage_desc as usize);
    syms.insert("_$s10Foundation13__DataStorageCN", dt.storage_meta as usize);
    syms.insert("_$s10Foundation4DataV14RangeReferenceCMa", ma_data_range_ref as *const () as usize);
    syms.insert("_$s10Foundation4DataV14RangeReferenceCMn", dt.range_ref_desc as usize);
    syms.insert("_$s10Foundation4DataV14RangeReferenceCN", dt.range_ref_meta as usize);
    syms.insert("_$s10Foundation4DataV15_RepresentationOMa", ma_data_repr as *const () as usize);
    syms.insert("_$s10Foundation4DataV15_RepresentationOMn", dt.repr_desc as usize);
    syms.insert("_$s10Foundation4DataV15_RepresentationON", dt.repr_meta as usize);
    syms.insert("_$s10Foundation4DataV11DeallocatorOMa", ma_data_deallocator as *const () as usize);
    syms.insert("_$s10Foundation4DataV11DeallocatorOMn", dt.dealloc_desc as usize);
    syms.insert("_$s10Foundation4DataV11DeallocatorO4freeyA2EmFWC", &DEALLOC_TAG_FREE as *const u32 as usize);
    syms.insert("_$s10Foundation4DataV11DeallocatorO4noneyA2EmFWC", &DEALLOC_TAG_NONE as *const u32 as usize);
    syms.insert("_$s10Foundation4DataV8IteratorVMa", ma_data_iterator as *const () as usize);
    syms.insert("_$s10Foundation4DataV8IteratorVMn", dt.iter_desc as usize);
    syms.insert("_$s10Foundation4DataV8IteratorVStAAMc", dt.conf_iter_seq);

    // Conformance descriptors & witness tables
    syms.insert("_$s10Foundation4DataVSTAAMc", dt.conf_seq);
    syms.insert("_$s10Foundation4DataVSKAAMc", dt.conf_bidir);
    syms.insert("_$s10Foundation4DataVSHAAMc", dt.conf_hash);
    syms.insert("_$s10Foundation4DataVSEAAMc", dt.conf_enc);
    syms.insert("_$s10Foundation4DataVSeAAMc", dt.conf_dec);
    syms.insert("_$s10Foundation4DataVAA0B8ProtocolAAMc", dt.conf_data_proto);
    syms.insert("_$s10Foundation4DataV16CoreTransferable0D0ADMc", dt.conf_transferable);
    syms.insert("_$s10Foundation4DataVAA15ContiguousBytesAAWP", dt.wt_contiguous_bytes);

    #[cfg(target_arch = "x86_64")]
    {
        let entries: &[(&'static str, usize)] = &[
            ("_$s10Foundation13__DataStorageC5bytes6lengthACSVSg_Sitcfc", crate::swift_entry_addr!(obuntu_aot_ds_init_bytes_len)),
            ("_$s10Foundation13__DataStorageC5bytes6length4copy11deallocator6offsetACSvSg_SiSbySv_SitcSgSitcfc", crate::swift_entry_addr!(obuntu_aot_ds_init_full)),
            ("_$s10Foundation13__DataStorageC6lengthACSi_tcfc", crate::swift_entry_addr!(obuntu_aot_ds_init_length)),
            ("_$s10Foundation13__DataStorageC8capacityACSi_tcfc", crate::swift_entry_addr!(obuntu_aot_ds_init_capacity)),
            ("_$s10Foundation13__DataStorageC6_bytesSvSgvg", crate::swift_entry_addr!(obuntu_aot_ds_get_bytes)),
            ("_$s10Foundation13__DataStorageC7_lengthSivg", crate::swift_entry_addr!(obuntu_aot_ds_get_length)),
            ("_$s10Foundation13__DataStorageC7_offsetSivg", crate::swift_entry_addr!(obuntu_aot_ds_get_offset)),
            ("_$s10Foundation13__DataStorageC9_capacitySivM", crate::swift_entry_addr!(obuntu_aot_ds_modify_cap)),
            ("_$s10Foundation4DataV11InlineSliceV21ensureUniqueReferenceyyF", crate::swift_entry_addr!(obuntu_aot_data_ensure_unique)),
            ("_$s10Foundation4DataV10LargeSliceV21ensureUniqueReferenceyyF", crate::swift_entry_addr!(obuntu_aot_data_ensure_unique)),
            ("_$s10Foundation4DataV15_RepresentationOyAESWcfC", crate::swift_entry_addr!(obuntu_aot_data_repr_init_buf)),
            ("_$s10Foundation4DataV15_RepresentationO6append10contentsOfySW_tF", crate::swift_entry_addr!(obuntu_aot_data_repr_append_buf)),
            ("_$s10Foundation4DataV6appendyyACF", crate::swift_entry_addr!(obuntu_aot_data_append_data)),
            ("_$s10Foundation4DataV15_RepresentationOys5UInt8VSicig", crate::swift_entry_addr!(obuntu_aot_data_repr_sub_byte)),
            ("_$s10Foundation4DataV15_RepresentationOyACSnySiGcig", crate::swift_entry_addr!(obuntu_aot_data_subdata)),
            ("_$s10Foundation4DataV7subdata2inACSnySiG_tF", crate::swift_entry_addr!(obuntu_aot_data_subdata)),
            ("_$s10Foundation4DataV15_RepresentationO5countSivs", crate::swift_entry_addr!(obuntu_aot_data_repr_set_count)),
            ("_$s10Foundation4DataV15_RepresentationO15reserveCapacityyySiF", crate::swift_entry_addr!(obuntu_aot_data_repr_reserve)),
            ("_$s10Foundation4DataV15_RepresentationO10resetBytes2inySnySiG_tF", crate::swift_entry_addr!(obuntu_aot_data_repr_reset)),
            ("_$s10Foundation4DataV15_RepresentationO15replaceSubrange_4with5countySnySiG_SVSgSitF", crate::swift_entry_addr!(obuntu_aot_data_repr_replace)),
            ("_$s10Foundation4DataV9copyBytes2to5countySpys5UInt8VG_SitF", crate::swift_entry_addr!(obuntu_aot_data_copy_bytes)),
            ("_$s10Foundation4DataV19base64EncodedString7optionsSSSo27NSDataBase64EncodingOptionsV_tF", crate::swift_entry_addr!(obuntu_aot_data_b64_enc)),
            ("_$s10Foundation4DataV13base64Encoded7optionsACSgSSh_So27NSDataBase64DecodingOptionsVtcfC", crate::swift_entry_addr!(obuntu_aot_data_b64_dec)),
            ("_$s10Foundation4DataV10contentsOf7optionsAcA3URLVh_So20NSDataReadingOptionsVtKcfC", crate::swift_entry_addr!(obuntu_aot_data_contents_url)),
            ("_$s10Foundation4DataV5write2to7optionsyAA3URLV_So20NSDataWritingOptionsVtKF", crate::swift_entry_addr!(obuntu_aot_data_write_url)),
            ("_$s10Foundation4DataV4hash4intoys6HasherVz_tF", crate::swift_entry_addr!(obuntu_aot_data_hash_into)),
            ("_$s10Foundation4DataV9hashValueSivg", crate::swift_entry_addr!(obuntu_aot_data_hash_value)),
            ("_$s10Foundation4DataV8IteratorV_2atAeC_SitcfC", crate::swift_entry_addr!(obuntu_aot_data_iter_init)),
            ("_$s10Foundation4DataV8IteratorV4nexts5UInt8VSgyF", crate::swift_entry_addr!(obuntu_aot_data_iter_next)),
            ("_$s10Foundation4DataV13_copyContents12initializingAC8IteratorV_SitSrys5UInt8VG_tF", crate::swift_entry_addr!(obuntu_aot_data_copy_contents)),
        ];
        for &(k, v) in entries {
            syms.insert(k, v);
        }
    }
}
