//! Vulkan resources behind Metal objects: memory sub-allocation, buffers with
//! device addresses, images and views, samplers, the bindless descriptor heap
//! every shader indexes, the shared pipeline layout, the queue timeline and
//! one-shot submissions.
#![allow(dead_code, clippy::too_many_arguments)]

use super::rt::lock;
use super::vk::{self, Gpu};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

pub const PUSH_SIZE: u32 = 64;
pub const STAGE_ALL: u32 = 0x7fff_ffff;

pub const B_SAMPLED: u32 = 0;
pub const B_STORAGE: u32 = 1;
pub const B_SAMPLER: u32 = 2;
pub const B_UTEXEL: u32 = 3;
pub const B_STEXEL: u32 = 4;

pub const MEM_DEVICE: u32 = 1;
pub const MEM_VISIBLE: u32 = 2;
pub const MEM_COHERENT: u32 = 4;
pub const MEM_CACHED: u32 = 8;

pub const BUF_ALL_USAGE: u32 = 0x1 | 0x2 | 0x4 | 0x8 | 0x10 | 0x20 | 0x40 | 0x80 | 0x100 | 0x20000;

pub fn g() -> &'static Gpu {
    vk::gpu().expect("obuntu-mac metal: no Vulkan device")
}

pub fn check(rc: i32, what: &str) -> Result<(), String> {
    if rc == 0 { Ok(()) } else { Err(format!("{what}: VkResult {rc}")) }
}

// ---------------------------------------------------------------- memory

/// Where a resource's memory should live.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Place {
    /// Device-local (MTLStorageModePrivate / Memoryless).
    Device,
    /// Host-visible, cached when possible (MTLStorageModeShared).
    Shared,
    /// Host-visible write-combined, device-local when the BAR allows (Managed / WriteCombined).
    Upload,
}

pub struct Alloc {
    pub memory: u64,
    pub offset: u64,
    pub size: u64,
    pub ptr: *mut u8,
    pub type_index: u32,
    block: Option<usize>,
    pub dedicated: bool,
}
unsafe impl Send for Alloc {}
unsafe impl Sync for Alloc {}

struct Block {
    memory: u64,
    size: u64,
    ptr: *mut u8,
    type_index: u32,
    image: bool,
    /// Sorted free ranges (offset, size).
    free: Vec<(u64, u64)>,
    used: u64,
}
unsafe impl Send for Block {}

struct Mem {
    blocks: Vec<Option<Block>>,
    total: u64,
}

fn mem() -> &'static Mutex<Mem> {
    static M: OnceLock<Mutex<Mem>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(Mem { blocks: Vec::new(), total: 0 }))
}

static ALLOCATED: AtomicU64 = AtomicU64::new(0);

/// Bytes of Vulkan memory Metal objects hold (MTLDevice.currentAllocatedSize).
pub fn allocated_bytes() -> u64 {
    ALLOCATED.load(Ordering::Relaxed)
}

const BLOCK: u64 = 64 << 20;

pub fn type_for(bits: u32, place: Place) -> Option<u32> {
    let flags = g().memory_type_flags();
    let want: &[u32] = match place {
        Place::Device => &[MEM_DEVICE, 0],
        Place::Shared => &[MEM_VISIBLE | MEM_COHERENT | MEM_CACHED, MEM_VISIBLE | MEM_COHERENT],
        Place::Upload => &[MEM_VISIBLE | MEM_COHERENT, MEM_VISIBLE],
    };
    for w in want {
        // Prefer an exact non-device-local host type for Shared so reads are cached.
        for (i, f) in flags.iter().enumerate() {
            if bits & (1 << i) == 0 || f & w != *w {
                continue;
            }
            if place == Place::Shared && f & MEM_DEVICE != 0 && flags.iter().enumerate().any(|(j, ff)| bits & (1 << j) != 0 && ff & w == *w && ff & MEM_DEVICE == 0) {
                continue;
            }
            return Some(i as u32);
        }
    }
    None
}

fn raw_alloc(type_index: u32, size: u64, dedicated_image: u64, dedicated_buffer: u64) -> Result<(u64, *mut u8), String> {
    let gpu = g();
    #[repr(C)]
    struct Flags { st: u32, pad: u32, next: u64, flags: u32, mask: u32 }
    #[repr(C)]
    struct Ded { st: u32, pad: u32, next: u64, image: u64, buffer: u64 }
    #[repr(C)]
    struct A { st: u32, pad: u32, next: u64, size: u64, idx: u32, pad2: u32 }
    let ded = Ded { st: 1000127001, pad: 0, next: 0, image: dedicated_image, buffer: dedicated_buffer };
    let fl = Flags { st: 1000060000, pad: 0, next: if dedicated_image != 0 || dedicated_buffer != 0 { &ded as *const Ded as u64 } else { 0 }, flags: 2, mask: 0 };
    let a = A { st: 5, pad: 0, next: &fl as *const Flags as u64, size, idx: type_index, pad2: 0 };
    let f: unsafe extern "C" fn(u64, *const A, u64, *mut u64) -> i32 = gpu.f("vkAllocateMemory");
    let mut memory = 0u64;
    check(unsafe { f(gpu.device(), &a, 0, &mut memory) }, "vkAllocateMemory")?;
    let flags = gpu.memory_type_flags()[type_index as usize];
    let mut ptr = std::ptr::null_mut();
    if flags & MEM_VISIBLE != 0 {
        let map: unsafe extern "C" fn(u64, u64, u64, u64, u32, *mut *mut u8) -> i32 = gpu.f("vkMapMemory");
        check(unsafe { map(gpu.device(), memory, 0, u64::MAX, 0, &mut ptr) }, "vkMapMemory")?;
    }
    Ok((memory, ptr))
}

fn raw_free(memory: u64) {
    let gpu = g();
    let f: unsafe extern "C" fn(u64, u64, u64) = gpu.f("vkFreeMemory");
    unsafe { f(gpu.device(), memory, 0) };
}

/// Sub-allocate `size` bytes with `align` from memory type `type_index`.
pub fn alloc(type_index: u32, size: u64, align: u64, image: bool, ded_image: u64, ded_buffer: u64) -> Result<Alloc, String> {
    let size = size.max(1);
    let align = align.max(1);
    if size >= BLOCK / 2 || ded_image != 0 || ded_buffer != 0 {
        let (memory, ptr) = raw_alloc(type_index, size, ded_image, ded_buffer)?;
        ALLOCATED.fetch_add(size, Ordering::Relaxed);
        return Ok(Alloc { memory, offset: 0, size, ptr, type_index, block: None, dedicated: true });
    }
    let mut m = lock(mem());
    for (bi, b) in m.blocks.iter_mut().enumerate() {
        let Some(b) = b else { continue };
        if b.type_index != type_index || b.image != image {
            continue;
        }
        if let Some(off) = take_range(&mut b.free, size, align) {
            b.used += size;
            ALLOCATED.fetch_add(size, Ordering::Relaxed);
            let ptr = if b.ptr.is_null() { std::ptr::null_mut() } else { unsafe { b.ptr.add(off as usize) } };
            return Ok(Alloc { memory: b.memory, offset: off, size, ptr, type_index, block: Some(bi), dedicated: false });
        }
    }
    let (memory, ptr) = match raw_alloc(type_index, BLOCK, 0, 0) {
        Ok(got) => got,
        Err(_) => {
            // No room for a whole block: this allocation alone may still fit.
            let (memory, ptr) = raw_alloc(type_index, size, 0, 0)?;
            ALLOCATED.fetch_add(size, Ordering::Relaxed);
            return Ok(Alloc { memory, offset: 0, size, ptr, type_index, block: None, dedicated: true });
        }
    };
    let mut blk = Block { memory, size: BLOCK, ptr, type_index, image, free: vec![(0, BLOCK)], used: 0 };
    let off = take_range(&mut blk.free, size, align).ok_or("block too small")?;
    blk.used += size;
    m.total += BLOCK;
    let slot = m.blocks.iter().position(|b| b.is_none());
    let bi = match slot {
        Some(i) => {
            m.blocks[i] = Some(blk);
            i
        }
        None => {
            m.blocks.push(Some(blk));
            m.blocks.len() - 1
        }
    };
    ALLOCATED.fetch_add(size, Ordering::Relaxed);
    let p = if ptr.is_null() { std::ptr::null_mut() } else { unsafe { ptr.add(off as usize) } };
    Ok(Alloc { memory, offset: off, size, ptr: p, type_index, block: Some(bi), dedicated: false })
}

/// Memory types an image may use, graphics memory first.
fn image_types(bits: u32) -> Vec<u32> {
    let flags = g().memory_type_flags();
    let mut t: Vec<u32> = (0..flags.len() as u32).filter(|i| bits & (1 << i) != 0).collect();
    t.sort_by_key(|i| flags[*i as usize] & MEM_DEVICE == 0);
    t
}

/// Memory for an image. When the graphics card is full it goes to system memory, which is
/// slower but works, as on a Mac where both are the same.
pub fn alloc_image(bits: u32, size: u64, align: u64) -> Result<Alloc, String> {
    let mut last = "no usable memory type".to_string();
    for t in image_types(bits) {
        match alloc(t, size, align, true, 0, 0) {
            Ok(a) => return Ok(a),
            Err(e) => last = e,
        }
    }
    Err(format!("no memory for a {size}-byte image ({last})"))
}

fn take_range(free: &mut Vec<(u64, u64)>, size: u64, align: u64) -> Option<u64> {
    for i in 0..free.len() {
        let (o, s) = free[i];
        let start = (o + align - 1) / align * align;
        if start + size > o + s {
            continue;
        }
        let end = start + size;
        let mut repl = Vec::new();
        if start > o {
            repl.push((o, start - o));
        }
        if o + s > end {
            repl.push((end, o + s - end));
        }
        free.splice(i..i + 1, repl);
        return Some(start);
    }
    None
}

pub fn free(a: &Alloc) {
    ALLOCATED.fetch_sub(a.size, Ordering::Relaxed);
    match a.block {
        None => raw_free(a.memory),
        Some(bi) => {
            let mut m = lock(mem());
            let mut release = false;
            if let Some(Some(b)) = m.blocks.get_mut(bi) {
                b.used -= a.size;
                let pos = b.free.iter().position(|(o, _)| *o > a.offset).unwrap_or(b.free.len());
                b.free.insert(pos, (a.offset, a.size));
                // Coalesce neighbours.
                let mut i = 0;
                while i + 1 < b.free.len() {
                    if b.free[i].0 + b.free[i].1 == b.free[i + 1].0 {
                        b.free[i].1 += b.free[i + 1].1;
                        b.free.remove(i + 1);
                    } else {
                        i += 1;
                    }
                }
                // Keep one empty block per type around; drop the rest.
                if b.used == 0 {
                    let (t, img) = (b.type_index, b.image);
                    let others = m.blocks.iter().enumerate().filter(|(j, x)| *j != bi && x.as_ref().map(|x| x.type_index == t && x.image == img && x.used == 0).unwrap_or(false)).count();
                    release = others > 0;
                }
            }
            if release {
                if let Some(b) = m.blocks[bi].take() {
                    m.total -= b.size;
                    raw_free(b.memory);
                }
            }
        }
    }
}

// ---------------------------------------------------------------- buffers

pub struct VBuf {
    pub buffer: u64,
    pub size: u64,
    pub addr: u64,
    pub alloc: Option<Alloc>,
    pub place: Place,
}

impl VBuf {
    pub fn ptr(&self) -> *mut u8 {
        self.alloc.as_ref().map(|a| a.ptr).unwrap_or(std::ptr::null_mut())
    }
}

impl Drop for VBuf {
    fn drop(&mut self) {
        let gpu = g();
        let f: unsafe extern "C" fn(u64, u64, u64) = gpu.f("vkDestroyBuffer");
        unsafe { f(gpu.device(), self.buffer, 0) };
        if let Some(a) = self.alloc.take() {
            free(&a);
        }
    }
}

pub fn create_buffer_handle(size: u64) -> Result<u64, String> {
    let gpu = g();
    #[repr(C)]
    struct B { st: u32, pad: u32, next: u64, flags: u32, pad2: u32, size: u64, usage: u32, share: u32, qc: u32, pad3: u32, q: u64 }
    let b = B { st: 12, pad: 0, next: 0, flags: 0, pad2: 0, size: size.max(4), usage: BUF_ALL_USAGE, share: 0, qc: 0, pad3: 0, q: 0 };
    let f: unsafe extern "C" fn(u64, *const B, u64, *mut u64) -> i32 = gpu.f("vkCreateBuffer");
    let mut buffer = 0u64;
    check(unsafe { f(gpu.device(), &b, 0, &mut buffer) }, "vkCreateBuffer")?;
    Ok(buffer)
}

pub fn buffer_reqs(buffer: u64) -> (u64, u64, u32) {
    let gpu = g();
    let f: unsafe extern "C" fn(u64, u64, *mut [u64; 3]) = gpu.f("vkGetBufferMemoryRequirements");
    let mut r = [0u64; 3];
    unsafe { f(gpu.device(), buffer, &mut r) };
    (r[0], r[1], r[2] as u32)
}

pub fn bind_buffer(buffer: u64, memory: u64, offset: u64) -> Result<u64, String> {
    let gpu = g();
    let f: unsafe extern "C" fn(u64, u64, u64, u64) -> i32 = gpu.f("vkBindBufferMemory");
    check(unsafe { f(gpu.device(), buffer, memory, offset) }, "vkBindBufferMemory")?;
    #[repr(C)]
    struct I { st: u32, pad: u32, next: u64, buffer: u64 }
    let i = I { st: 1000244001, pad: 0, next: 0, buffer };
    let ga: unsafe extern "C" fn(u64, *const I) -> u64 = gpu.f("vkGetBufferDeviceAddress");
    Ok(unsafe { ga(gpu.device(), &i) })
}

/// New buffer with its own (sub-allocated) memory.
pub fn buffer(size: u64, place: Place) -> Result<VBuf, String> {
    let size = size.max(4);
    let buffer = create_buffer_handle(size)?;
    let (rs, ra, bits) = buffer_reqs(buffer);
    let place_try = [place, Place::Shared, Place::Device];
    let mut last = String::new();
    for p in place_try {
        let Some(t) = type_for(bits, p) else { continue };
        match alloc(t, rs, ra.max(256), false, 0, 0) {
            Ok(a) => {
                let addr = bind_buffer(buffer, a.memory, a.offset)?;
                if !a.ptr.is_null() {
                    unsafe { std::ptr::write_bytes(a.ptr, 0, size as usize) };
                }
                return Ok(VBuf { buffer, size, addr, alloc: Some(a), place: p });
            }
            Err(e) => last = e,
        }
    }
    let gpu = g();
    let f: unsafe extern "C" fn(u64, u64, u64) = gpu.f("vkDestroyBuffer");
    unsafe { f(gpu.device(), buffer, 0) };
    Err(format!("no memory for {size}-byte buffer ({last})"))
}

// ---------------------------------------------------------------- images

pub struct ImageDesc {
    pub ty: u32,
    pub format: u32,
    pub w: u32,
    pub h: u32,
    pub d: u32,
    pub mips: u32,
    pub layers: u32,
    pub samples: u32,
    pub usage: u32,
    pub flags: u32,
}

pub fn format_features(format: u32) -> u32 {
    static CACHE: OnceLock<Mutex<HashMap<u32, u32>>> = OnceLock::new();
    let c = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(v) = lock(c).get(&format) {
        return *v;
    }
    let gpu = g();
    let mut props = [0u32; 3];
    if let Some(f) = gpu.instance_fn::<unsafe extern "C" fn(u64, u32, *mut [u32; 3])>("vkGetPhysicalDeviceFormatProperties") {
        unsafe { f(gpu.phys, format, &mut props) };
    }
    lock(c).insert(format, props[1]);
    props[1]
}

pub fn buffer_format_features(format: u32) -> u32 {
    let gpu = g();
    let mut props = [0u32; 3];
    if let Some(f) = gpu.instance_fn::<unsafe extern "C" fn(u64, u32, *mut [u32; 3])>("vkGetPhysicalDeviceFormatProperties") {
        unsafe { f(gpu.phys, format, &mut props) };
    }
    props[2]
}

pub fn create_image(d: &ImageDesc) -> Result<(u64, u64, u64, u32), String> {
    let gpu = g();
    #[repr(C)]
    struct Img {
        st: u32, pad: u32, next: u64, flags: u32, ty: u32, fmt: u32, w: u32, h: u32, d: u32, mips: u32, layers: u32, samples: u32, tiling: u32, usage: u32, share: u32, qc: u32, pad2: u32, q: u64, initial: u32, pad3: u32,
    }
    let img = Img {
        st: 14, pad: 0, next: 0, flags: d.flags, ty: d.ty, fmt: d.format, w: d.w.max(1), h: d.h.max(1), d: d.d.max(1), mips: d.mips.max(1), layers: d.layers.max(1), samples: d.samples.max(1), tiling: 0, usage: d.usage, share: 0, qc: 0, pad2: 0, q: 0, initial: 0, pad3: 0,
    };
    let f: unsafe extern "C" fn(u64, *const Img, u64, *mut u64) -> i32 = gpu.f("vkCreateImage");
    let mut image = 0u64;
    check(unsafe { f(gpu.device(), &img, 0, &mut image) }, "vkCreateImage")?;
    let rq: unsafe extern "C" fn(u64, u64, *mut [u64; 3]) = gpu.f("vkGetImageMemoryRequirements");
    let mut r = [0u64; 3];
    unsafe { rq(gpu.device(), image, &mut r) };
    Ok((image, r[0], r[1], r[2] as u32))
}

pub fn bind_image(image: u64, memory: u64, offset: u64) -> Result<(), String> {
    let gpu = g();
    let f: unsafe extern "C" fn(u64, u64, u64, u64) -> i32 = gpu.f("vkBindImageMemory");
    check(unsafe { f(gpu.device(), image, memory, offset) }, "vkBindImageMemory")
}

pub fn destroy_image(image: u64) {
    let gpu = g();
    let f: unsafe extern "C" fn(u64, u64, u64) = gpu.f("vkDestroyImage");
    unsafe { f(gpu.device(), image, 0) };
}

pub fn create_view(image: u64, view_type: u32, format: u32, swizzle: [u32; 4], aspect: u32, mip: u32, levels: u32, layer: u32, layers: u32, usage: u32, min_lod: f32) -> Result<u64, String> {
    let gpu = g();
    #[repr(C)]
    struct Usage { st: u32, pad: u32, next: u64, usage: u32, pad2: u32 }
    #[repr(C)]
    struct MinLod { st: u32, pad: u32, next: u64, lod: f32, pad2: u32 }
    #[repr(C)]
    struct V { st: u32, pad: u32, next: u64, flags: u32, pad2: u32, image: u64, ty: u32, fmt: u32, comp: [u32; 4], aspect: u32, mip: u32, levels: u32, layer: u32, layers: u32, pad3: u32 }
    let ml = MinLod { st: 1000391001, pad: 0, next: 0, lod: min_lod, pad2: 0 };
    let us = Usage { st: 1000117002, pad: 0, next: if min_lod > 0.0 && gpu.caps.has_ext("VK_EXT_image_view_min_lod") { &ml as *const MinLod as u64 } else { 0 }, usage, pad2: 0 };
    let v = V { st: 15, pad: 0, next: if usage != 0 { &us as *const Usage as u64 } else { 0 }, flags: 0, pad2: 0, image, ty: view_type, fmt: format, comp: swizzle, aspect, mip, levels, layer, layers, pad3: 0 };
    let f: unsafe extern "C" fn(u64, *const V, u64, *mut u64) -> i32 = gpu.f("vkCreateImageView");
    let mut view = 0u64;
    check(unsafe { f(gpu.device(), &v, 0, &mut view) }, "vkCreateImageView")?;
    Ok(view)
}

pub fn destroy_view(view: u64) {
    let gpu = g();
    let f: unsafe extern "C" fn(u64, u64, u64) = gpu.f("vkDestroyImageView");
    unsafe { f(gpu.device(), view, 0) };
}

pub fn create_buffer_view(buffer: u64, format: u32, offset: u64, range: u64) -> Result<u64, String> {
    let gpu = g();
    #[repr(C)]
    struct V { st: u32, pad: u32, next: u64, flags: u32, pad2: u32, buffer: u64, fmt: u32, pad3: u32, off: u64, range: u64 }
    let v = V { st: 13, pad: 0, next: 0, flags: 0, pad2: 0, buffer, fmt: format, pad3: 0, off: offset, range };
    let f: unsafe extern "C" fn(u64, *const V, u64, *mut u64) -> i32 = gpu.f("vkCreateBufferView");
    let mut view = 0u64;
    check(unsafe { f(gpu.device(), &v, 0, &mut view) }, "vkCreateBufferView")?;
    Ok(view)
}

pub fn destroy_buffer_view(view: u64) {
    let gpu = g();
    let f: unsafe extern "C" fn(u64, u64, u64) = gpu.f("vkDestroyBufferView");
    unsafe { f(gpu.device(), view, 0) };
}

// ---------------------------------------------------------------- samplers

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct SamplerKey {
    pub mag: u32,
    pub min: u32,
    pub mip: u32,
    pub addr: [u32; 3],
    pub aniso: f32,
    pub compare: Option<u32>,
    pub min_lod: f32,
    pub max_lod: f32,
    pub border: u32,
    pub unnormalized: bool,
    pub lod_bias: f32,
}

impl SamplerKey {
    fn bits(&self) -> [u32; 14] {
        [self.mag, self.min, self.mip, self.addr[0], self.addr[1], self.addr[2], self.aniso.to_bits(), self.compare.map(|c| c + 1).unwrap_or(0), self.min_lod.to_bits(), self.max_lod.to_bits(), self.border, self.unnormalized as u32, self.lod_bias.to_bits(), 0]
    }
}

struct SamplerEntry {
    sampler: u64,
    slot: u32,
    refs: u32,
}

fn samplers() -> &'static Mutex<HashMap<[u32; 14], SamplerEntry>> {
    static S: OnceLock<Mutex<HashMap<[u32; 14], SamplerEntry>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Heap slot of a sampler with these parameters; identical samplers are shared.
pub fn sampler_slot(k: &SamplerKey) -> Result<u32, String> {
    let key = k.bits();
    let mut s = lock(samplers());
    if let Some(e) = s.get_mut(&key) {
        e.refs += 1;
        return Ok(e.slot);
    }
    let gpu = g();
    #[repr(C)]
    struct S {
        st: u32, pad: u32, next: u64, flags: u32, mag: u32, min: u32, mip: u32, u: u32, v: u32, w: u32, bias: f32, aniso_en: u32, aniso: f32, cmp_en: u32, cmp: u32, min_lod: f32, max_lod: f32, border: u32, unnorm: u32,
    }
    let aniso = k.aniso.max(1.0).min(gpu.caps.limf(vk::lim::ANISOTROPY).max(1.0));
    let si = S {
        st: 31, pad: 0, next: 0, flags: 0, mag: k.mag, min: k.min, mip: k.mip, u: k.addr[0], v: k.addr[1], w: k.addr[2], bias: k.lod_bias,
        aniso_en: (aniso > 1.0 && !k.unnormalized) as u32, aniso, cmp_en: k.compare.is_some() as u32, cmp: k.compare.unwrap_or(0),
        min_lod: k.min_lod, max_lod: k.max_lod, border: k.border, unnorm: k.unnormalized as u32,
    };
    let f: unsafe extern "C" fn(u64, *const S, u64, *mut u64) -> i32 = gpu.f("vkCreateSampler");
    let mut sampler = 0u64;
    check(unsafe { f(gpu.device(), &si, 0, &mut sampler) }, "vkCreateSampler")?;
    let slot = heap().alloc_sampler()?;
    heap().write_sampler(slot, sampler);
    s.insert(key, SamplerEntry { sampler, slot, refs: 1 });
    Ok(slot)
}

pub fn sampler_release(k: &SamplerKey) {
    let key = k.bits();
    let mut s = lock(samplers());
    let drop_it = if let Some(e) = s.get_mut(&key) {
        e.refs -= 1;
        e.refs == 0
    } else {
        false
    };
    if drop_it {
        // Samplers stay alive until the device goes away: command buffers in flight
        // may still index the slot. Counting only keeps the cache honest.
    }
}

// ---------------------------------------------------------------- bindless heap

pub struct Heap {
    pub set_layout: u64,
    pub pool: u64,
    pub set: u64,
    pub layout: u64,
    pub images: u32,
    pub samplers: u32,
    pub texels: u32,
    free_tex: Mutex<SlotPool>,
    free_samp: Mutex<SlotPool>,
}

struct SlotPool {
    next: u32,
    max: u32,
    free: Vec<u32>,
}
impl SlotPool {
    fn take(&mut self) -> Option<u32> {
        if let Some(s) = self.free.pop() {
            return Some(s);
        }
        if self.next < self.max {
            self.next += 1;
            return Some(self.next - 1);
        }
        None
    }
}

static HEAP: OnceLock<Heap> = OnceLock::new();

pub fn heap() -> &'static Heap {
    HEAP.get_or_init(|| Heap::create().expect("obuntu-mac metal: descriptor heap"))
}

impl Heap {
    fn create() -> Result<Heap, String> {
        let gpu = g();
        let c = &gpu.caps;
        let images = c.uab_sampled_images.min(c.uab_storage_images).min(1 << 17).max(1024);
        let samplers = c.uab_samplers.min(4000).max(64);
        let texels = 1 << 15;
        #[repr(C)]
        struct Bind { binding: u32, ty: u32, count: u32, stages: u32, imm: u64 }
        let binds = [
            Bind { binding: B_SAMPLED, ty: 2, count: images, stages: STAGE_ALL, imm: 0 },
            Bind { binding: B_STORAGE, ty: 3, count: images, stages: STAGE_ALL, imm: 0 },
            Bind { binding: B_SAMPLER, ty: 0, count: samplers, stages: STAGE_ALL, imm: 0 },
            Bind { binding: B_UTEXEL, ty: 4, count: texels, stages: STAGE_ALL, imm: 0 },
            Bind { binding: B_STEXEL, ty: 5, count: texels, stages: STAGE_ALL, imm: 0 },
        ];
        let flags = [0x1u32 | 0x2 | 0x4; 5];
        #[repr(C)]
        struct BF { st: u32, pad: u32, next: u64, n: u32, pad2: u32, flags: u64 }
        let bf = BF { st: 1000161000, pad: 0, next: 0, n: 5, pad2: 0, flags: flags.as_ptr() as u64 };
        #[repr(C)]
        struct SL { st: u32, pad: u32, next: u64, flags: u32, n: u32, binds: u64 }
        let sl = SL { st: 32, pad: 0, next: &bf as *const BF as u64, flags: 2, n: 5, binds: binds.as_ptr() as u64 };
        let f: unsafe extern "C" fn(u64, *const SL, u64, *mut u64) -> i32 = gpu.f("vkCreateDescriptorSetLayout");
        let mut set_layout = 0u64;
        check(unsafe { f(gpu.device(), &sl, 0, &mut set_layout) }, "heap set layout")?;
        #[repr(C)]
        struct PS { ty: u32, n: u32 }
        let sizes = [PS { ty: 2, n: images }, PS { ty: 3, n: images }, PS { ty: 0, n: samplers }, PS { ty: 4, n: texels }, PS { ty: 5, n: texels }];
        #[repr(C)]
        struct DP { st: u32, pad: u32, next: u64, flags: u32, max: u32, n: u32, pad2: u32, sizes: u64 }
        let dp = DP { st: 33, pad: 0, next: 0, flags: 2, max: 1, n: 5, pad2: 0, sizes: sizes.as_ptr() as u64 };
        let f: unsafe extern "C" fn(u64, *const DP, u64, *mut u64) -> i32 = gpu.f("vkCreateDescriptorPool");
        let mut pool = 0u64;
        check(unsafe { f(gpu.device(), &dp, 0, &mut pool) }, "heap pool")?;
        #[repr(C)]
        struct SA { st: u32, pad: u32, next: u64, pool: u64, n: u32, pad2: u32, layouts: u64 }
        let sa = SA { st: 34, pad: 0, next: 0, pool, n: 1, pad2: 0, layouts: &set_layout as *const u64 as u64 };
        let f: unsafe extern "C" fn(u64, *const SA, *mut u64) -> i32 = gpu.f("vkAllocateDescriptorSets");
        let mut set = 0u64;
        check(unsafe { f(gpu.device(), &sa, &mut set) }, "heap set")?;
        #[repr(C)]
        struct Range { stages: u32, off: u32, size: u32 }
        let range = Range { stages: STAGE_ALL, off: 0, size: PUSH_SIZE };
        #[repr(C)]
        struct PL { st: u32, pad: u32, next: u64, flags: u32, nset: u32, sets: u64, np: u32, pad2: u32, ranges: u64 }
        let pl = PL { st: 30, pad: 0, next: 0, flags: 0, nset: 1, sets: &set_layout as *const u64 as u64, np: 1, pad2: 0, ranges: &range as *const Range as u64 };
        let f: unsafe extern "C" fn(u64, *const PL, u64, *mut u64) -> i32 = gpu.f("vkCreatePipelineLayout");
        let mut layout = 0u64;
        check(unsafe { f(gpu.device(), &pl, 0, &mut layout) }, "pipeline layout")?;
        Ok(Heap {
            set_layout,
            pool,
            set,
            layout,
            images,
            samplers,
            texels,
            // Slot 0 of every array stays a null descriptor (nil texture / sampler).
            free_tex: Mutex::new(SlotPool { next: 1, max: images, free: Vec::new() }),
            free_samp: Mutex::new(SlotPool { next: 1, max: samplers, free: Vec::new() }),
        })
    }

    pub fn alloc_texture(&self) -> Result<u32, String> {
        lock(&self.free_tex).take().ok_or_else(|| "texture descriptor heap is full".into())
    }
    pub fn free_texture(&self, slot: u32) {
        if slot != 0 {
            lock(&self.free_tex).free.push(slot);
        }
    }
    pub fn alloc_sampler(&self) -> Result<u32, String> {
        lock(&self.free_samp).take().ok_or_else(|| "sampler descriptor heap is full".into())
    }

    fn write(&self, binding: u32, slot: u32, ty: u32, image: u64, layout: u32, sampler: u64, texel: u64) {
        let gpu = g();
        #[repr(C)]
        struct II { sampler: u64, view: u64, layout: u32, pad: u32 }
        #[repr(C)]
        struct W { st: u32, pad: u32, next: u64, set: u64, binding: u32, elem: u32, count: u32, ty: u32, img: u64, buf: u64, texel: u64 }
        let ii = II { sampler, view: image, layout, pad: 0 };
        let tv = texel;
        let w = W {
            st: 35, pad: 0, next: 0, set: self.set, binding, elem: slot, count: 1, ty,
            img: if ty <= 3 { &ii as *const II as u64 } else { 0 },
            buf: 0,
            texel: if ty == 4 || ty == 5 { &tv as *const u64 as u64 } else { 0 },
        };
        let f: unsafe extern "C" fn(u64, u32, *const W, u32, u64) = gpu.f("vkUpdateDescriptorSets");
        unsafe { f(gpu.device(), 1, &w, 0, 0) };
    }
    pub fn write_sampled(&self, slot: u32, view: u64) {
        self.write(B_SAMPLED, slot, 2, view, 1, 0, 0);
    }
    pub fn write_storage(&self, slot: u32, view: u64) {
        self.write(B_STORAGE, slot, 3, view, 1, 0, 0);
    }
    pub fn write_sampler(&self, slot: u32, sampler: u64) {
        self.write(B_SAMPLER, slot, 0, 0, 0, sampler, 0);
    }
    pub fn write_utexel(&self, slot: u32, view: u64) {
        self.write(B_UTEXEL, slot, 4, 0, 0, 0, view);
    }
    pub fn write_stexel(&self, slot: u32, view: u64) {
        self.write(B_STEXEL, slot, 5, 0, 0, 0, view);
    }
    /// Point a slot back at nothing (robustness2 null descriptor).
    pub fn clear(&self, slot: u32) {
        if !g().caps.null_descriptor {
            return;
        }
        self.write(B_SAMPLED, slot, 2, 0, 1, 0, 0);
        self.write(B_STORAGE, slot, 3, 0, 1, 0, 0);
    }
}

// ---------------------------------------------------------------- queue timeline

pub struct Timeline {
    pub sem: u64,
    pub next: Mutex<u64>,
    done: Mutex<u64>,
    cv: Condvar,
    pending: Mutex<Vec<(u64, Box<dyn FnOnce() + Send>)>>,
    waker: Mutex<bool>,
}

pub fn create_timeline(initial: u64) -> Result<u64, String> {
    let gpu = g();
    #[repr(C)]
    struct T { st: u32, pad: u32, next: u64, ty: u32, pad2: u32, init: u64 }
    #[repr(C)]
    struct S { st: u32, pad: u32, next: u64, flags: u32, pad2: u32 }
    let t = T { st: 1000207002, pad: 0, next: 0, ty: 1, pad2: 0, init: initial };
    let s = S { st: 9, pad: 0, next: &t as *const T as u64, flags: 0, pad2: 0 };
    let f: unsafe extern "C" fn(u64, *const S, u64, *mut u64) -> i32 = gpu.f("vkCreateSemaphore");
    let mut sem = 0u64;
    check(unsafe { f(gpu.device(), &s, 0, &mut sem) }, "timeline semaphore")?;
    Ok(sem)
}

pub fn semaphore_value(sem: u64) -> u64 {
    let gpu = g();
    let f: unsafe extern "C" fn(u64, u64, *mut u64) -> i32 = gpu.f("vkGetSemaphoreCounterValue");
    let mut v = 0u64;
    unsafe { f(gpu.device(), sem, &mut v) };
    v
}

pub fn semaphore_signal(sem: u64, value: u64) {
    let gpu = g();
    #[repr(C)]
    struct I { st: u32, pad: u32, next: u64, sem: u64, value: u64 }
    let i = I { st: 1000207005, pad: 0, next: 0, sem, value };
    let f: unsafe extern "C" fn(u64, *const I) -> i32 = gpu.f("vkSignalSemaphore");
    unsafe { f(gpu.device(), &i) };
}

/// Wait until `sem` reaches `value`; false on timeout.
pub fn semaphore_wait(sem: u64, value: u64, timeout_ns: u64) -> bool {
    let gpu = g();
    #[repr(C)]
    struct I { st: u32, pad: u32, next: u64, flags: u32, n: u32, sems: u64, values: u64 }
    let i = I { st: 1000207004, pad: 0, next: 0, flags: 0, n: 1, sems: &sem as *const u64 as u64, values: &value as *const u64 as u64 };
    let f: unsafe extern "C" fn(u64, *const I, u64) -> i32 = gpu.f("vkWaitSemaphores");
    let rc = unsafe { f(gpu.device(), &i, timeout_ns) };
    if rc < 0 {
        eprintln!("obuntu-mac vulkan: vkWaitSemaphores error {rc}");
        return true;
    }
    rc == 0
}

pub fn timeline() -> &'static Timeline {
    static T: OnceLock<Timeline> = OnceLock::new();
    T.get_or_init(|| Timeline {
        sem: create_timeline(0).expect("obuntu-mac metal: queue timeline"),
        next: Mutex::new(0),
        done: Mutex::new(0),
        cv: Condvar::new(),
        pending: Mutex::new(Vec::new()),
        waker: Mutex::new(false),
    })
}

impl Timeline {
    /// Run `f` on the completion thread once the queue passes `value`.
    pub fn on_complete(&'static self, value: u64, f: Box<dyn FnOnce() + Send>) {
        lock(&self.pending).push((value, f));
        let mut w = lock(&self.waker);
        if !*w {
            *w = true;
            std::thread::Builder::new().name("metal-completion".into()).spawn(move || {
                crate::frameworks::tsd::ensure();
                self.completion_loop();
            }).ok();
        }
        self.cv.notify_all();
    }

    fn completion_loop(&'static self) {
        loop {
            let target = {
                let p = lock(&self.pending);
                p.iter().map(|(v, _)| *v).min()
            };
            let Some(target) = target else {
                let g = lock(&self.done);
                let _ = self.cv.wait_timeout(g, std::time::Duration::from_millis(50));
                continue;
            };
            if !semaphore_wait(self.sem, target, 100_000_000) {
                continue;
            }
            let now = semaphore_value(self.sem);
            *lock(&self.done) = now;
            let ready: Vec<(u64, Box<dyn FnOnce() + Send>)> = {
                let mut p = lock(&self.pending);
                let mut ready = Vec::new();
                let mut i = 0;
                while i < p.len() {
                    if p[i].0 <= now {
                        ready.push(p.remove(i));
                    } else {
                        i += 1;
                    }
                }
                ready
            };
            let mut ready = ready;
            ready.sort_by_key(|(v, _)| *v);
            for (_, f) in ready {
                f();
            }
        }
    }

    pub fn reserve(&self) -> u64 {
        let mut n = lock(&self.next);
        *n += 1;
        *n
    }

    pub fn completed(&self) -> u64 {
        semaphore_value(self.sem)
    }
}

// ---------------------------------------------------------------- command buffers

pub struct CmdPool {
    pub pool: u64,
}

fn pools() -> &'static Mutex<Vec<u64>> {
    static P: OnceLock<Mutex<Vec<u64>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(Vec::new()))
}

/// A command pool for one MTLCommandBuffer (recycled after completion).
pub fn take_pool() -> Result<u64, String> {
    if let Some(p) = lock(pools()).pop() {
        return Ok(p);
    }
    let gpu = g();
    #[repr(C)]
    struct PI { st: u32, pad: u32, next: u64, flags: u32, fam: u32 }
    let pi = PI { st: 39, pad: 0, next: 0, flags: 1, fam: gpu.queue_family() };
    let f: unsafe extern "C" fn(u64, *const PI, u64, *mut u64) -> i32 = gpu.f("vkCreateCommandPool");
    let mut pool = 0u64;
    check(unsafe { f(gpu.device(), &pi, 0, &mut pool) }, "vkCreateCommandPool")?;
    Ok(pool)
}

pub fn give_pool(pool: u64) {
    let gpu = g();
    let f: unsafe extern "C" fn(u64, u64, u32) -> i32 = gpu.f("vkResetCommandPool");
    unsafe { f(gpu.device(), pool, 0) };
    lock(pools()).push(pool);
}

pub fn begin_cmd(pool: u64) -> Result<u64, String> {
    let gpu = g();
    #[repr(C)]
    struct CA { st: u32, pad: u32, next: u64, pool: u64, level: u32, n: u32 }
    let ca = CA { st: 40, pad: 0, next: 0, pool, level: 0, n: 1 };
    let f: unsafe extern "C" fn(u64, *const CA, *mut u64) -> i32 = gpu.f("vkAllocateCommandBuffers");
    let mut cmd = 0u64;
    check(unsafe { f(gpu.device(), &ca, &mut cmd) }, "vkAllocateCommandBuffers")?;
    #[repr(C)]
    struct B { st: u32, pad: u32, next: u64, flags: u32, pad2: u32, inh: u64 }
    let b = B { st: 42, pad: 0, next: 0, flags: 1, pad2: 0, inh: 0 };
    let f: unsafe extern "C" fn(u64, *const B) -> i32 = gpu.f("vkBeginCommandBuffer");
    check(unsafe { f(cmd, &b) }, "vkBeginCommandBuffer")?;
    Ok(cmd)
}

pub fn end_cmd(cmd: u64) -> Result<(), String> {
    let f: unsafe extern "C" fn(u64) -> i32 = g().f("vkEndCommandBuffer");
    check(unsafe { f(cmd) }, "vkEndCommandBuffer")
}

pub const ST_ALL: u64 = 0x10000;
pub const AC_READ: u64 = 0x8000;
pub const AC_WRITE: u64 = 0x10000;
pub const ST_HOST: u64 = 0x4000;

/// Full memory barrier: everything before is visible to everything after.
pub fn barrier_all(cmd: u64) {
    memory_barrier(cmd, ST_ALL, AC_READ | AC_WRITE, ST_ALL, AC_READ | AC_WRITE);
}

pub fn memory_barrier(cmd: u64, src_stage: u64, src_access: u64, dst_stage: u64, dst_access: u64) {
    #[repr(C)]
    struct MB { st: u32, pad: u32, next: u64, ss: u64, sa: u64, ds: u64, da: u64 }
    #[repr(C)]
    struct DI { st: u32, pad: u32, next: u64, flags: u32, nm: u32, m: u64, nb: u32, pad2: u32, b: u64, ni: u32, pad3: u32, i: u64 }
    let mb = MB { st: 1000314000, pad: 0, next: 0, ss: src_stage, sa: src_access, ds: dst_stage, da: dst_access };
    let di = DI { st: 1000314003, pad: 0, next: 0, flags: 0, nm: 1, m: &mb as *const MB as u64, nb: 0, pad2: 0, b: 0, ni: 0, pad3: 0, i: 0 };
    let f: unsafe extern "C" fn(u64, *const DI) = g().f("vkCmdPipelineBarrier2");
    unsafe { f(cmd, &di) };
}

/// Layout transition for a whole image.
pub fn image_layout(cmd: u64, image: u64, aspect: u32, old: u32, new: u32) {
    #[repr(C)]
    struct IB { st: u32, pad: u32, next: u64, ss: u64, sa: u64, ds: u64, da: u64, old: u32, new: u32, sq: u32, dq: u32, image: u64, aspect: u32, mip: u32, levels: u32, layer: u32, layers: u32, pad2: u32 }
    #[repr(C)]
    struct DI { st: u32, pad: u32, next: u64, flags: u32, nm: u32, m: u64, nb: u32, pad2: u32, b: u64, ni: u32, pad3: u32, i: u64 }
    let ib = IB { st: 1000314002, pad: 0, next: 0, ss: ST_ALL, sa: AC_READ | AC_WRITE, ds: ST_ALL, da: AC_READ | AC_WRITE, old, new, sq: u32::MAX, dq: u32::MAX, image, aspect, mip: 0, levels: u32::MAX, layer: 0, layers: u32::MAX, pad2: 0 };
    let di = DI { st: 1000314003, pad: 0, next: 0, flags: 0, nm: 0, m: 0, nb: 0, pad2: 0, b: 0, ni: 1, pad3: 0, i: &ib as *const IB as u64 };
    let f: unsafe extern "C" fn(u64, *const DI) = g().f("vkCmdPipelineBarrier2");
    unsafe { f(cmd, &di) };
}

pub struct SemOp {
    pub sem: u64,
    pub value: u64,
}

/// Submit command buffers in order; waits/signals per batch.
pub fn submit(batches: &[(Vec<u64>, Vec<SemOp>, Vec<SemOp>)]) -> Result<(), String> {
    let gpu = g();
    #[repr(C)]
    struct SSI { st: u32, pad: u32, next: u64, sem: u64, value: u64, stage: u64, dev: u32, pad2: u32 }
    #[repr(C)]
    struct CSI { st: u32, pad: u32, next: u64, cmd: u64, mask: u32, pad2: u32 }
    #[repr(C)]
    struct SI { st: u32, pad: u32, next: u64, flags: u32, nw: u32, w: u64, nc: u32, pad2: u32, c: u64, ns: u32, pad3: u32, s: u64 }
    let mut keep_w: Vec<Vec<SSI>> = Vec::new();
    let mut keep_c: Vec<Vec<CSI>> = Vec::new();
    let mut keep_s: Vec<Vec<SSI>> = Vec::new();
    for (cmds, waits, sigs) in batches {
        keep_w.push(waits.iter().map(|w| SSI { st: 1000314005, pad: 0, next: 0, sem: w.sem, value: w.value, stage: ST_ALL, dev: 0, pad2: 0 }).collect());
        keep_c.push(cmds.iter().map(|c| CSI { st: 1000314006, pad: 0, next: 0, cmd: *c, mask: 0, pad2: 0 }).collect());
        keep_s.push(sigs.iter().map(|s| SSI { st: 1000314005, pad: 0, next: 0, sem: s.sem, value: s.value, stage: ST_ALL, dev: 0, pad2: 0 }).collect());
    }
    let infos: Vec<SI> = (0..batches.len()).map(|i| SI {
        st: 1000314004, pad: 0, next: 0, flags: 0,
        nw: keep_w[i].len() as u32, w: keep_w[i].as_ptr() as u64,
        nc: keep_c[i].len() as u32, pad2: 0, c: keep_c[i].as_ptr() as u64,
        ns: keep_s[i].len() as u32, pad3: 0, s: keep_s[i].as_ptr() as u64,
    }).collect();
    let f: unsafe extern "C" fn(u64, u32, *const SI, u64) -> i32 = gpu.f("vkQueueSubmit2");
    let _q = gpu.submit_lock();
    check(unsafe { f(gpu.queue(), infos.len() as u32, infos.as_ptr(), 0) }, "vkQueueSubmit2")
}

/// Record and run one command buffer now, waiting for it (texture uploads/readbacks).
pub fn immediate(body: impl FnOnce(u64) -> Result<(), String>) -> Result<(), String> {
    let pool = take_pool()?;
    let cmd = begin_cmd(pool)?;
    barrier_all(cmd);
    let r = body(cmd);
    memory_barrier(cmd, ST_ALL, AC_WRITE, ST_HOST | ST_ALL, AC_READ | AC_WRITE | 0x2000);
    end_cmd(cmd)?;
    r?;
    let tl = timeline();
    let v = submit_timeline(vec![(vec![cmd], Vec::new(), Vec::new())])?;
    semaphore_wait(tl.sem, v, u64::MAX);
    give_pool(pool);
    Ok(())
}

static ORDER: Mutex<()> = Mutex::new(());

/// Submit batches and signal the queue timeline after the last one. Returns the
/// timeline value that marks their completion.
pub fn submit_timeline(mut batches: Vec<(Vec<u64>, Vec<SemOp>, Vec<SemOp>)>) -> Result<u64, String> {
    let tl = timeline();
    let _o = lock(&ORDER);
    let v = tl.reserve();
    if batches.is_empty() {
        batches.push((Vec::new(), Vec::new(), Vec::new()));
    }
    batches.last_mut().unwrap().2.push(SemOp { sem: tl.sem, value: v });
    if let Err(e) = submit(&batches) {
        // Keep the timeline monotonic even when the driver refused the work.
        semaphore_signal(tl.sem, v);
        return Err(e);
    }
    Ok(v)
}

// ---------------------------------------------------------------- upload ring

pub const CHUNK: u64 = 1 << 20;

pub struct Chunk {
    pub buf: VBuf,
    pub used: u64,
}

fn chunk_pool() -> &'static Mutex<Vec<VBuf>> {
    static P: OnceLock<Mutex<Vec<VBuf>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(Vec::new()))
}

pub fn take_chunk(min: u64) -> Result<Chunk, String> {
    if min <= CHUNK {
        if let Some(b) = lock(chunk_pool()).pop() {
            return Ok(Chunk { buf: b, used: 0 });
        }
        return Ok(Chunk { buf: buffer(CHUNK, Place::Upload)?, used: 0 });
    }
    Ok(Chunk { buf: buffer(min, Place::Upload)?, used: 0 })
}

pub fn give_chunk(c: Chunk) {
    if c.buf.size == CHUNK {
        lock(chunk_pool()).push(c.buf);
    }
}

/// Transient host-visible memory owned by one command buffer.
pub struct Ring {
    pub chunks: Vec<Chunk>,
}

impl Ring {
    pub fn new() -> Ring {
        Ring { chunks: Vec::new() }
    }
    /// (cpu pointer, gpu address, VkBuffer, offset) of `size` bytes aligned to `align`.
    pub fn alloc(&mut self, size: u64, align: u64) -> Result<(*mut u8, u64, u64, u64), String> {
        let align = align.max(16);
        if let Some(c) = self.chunks.last_mut() {
            let off = (c.used + align - 1) / align * align;
            if off + size <= c.buf.size {
                c.used = off + size;
                return Ok((unsafe { c.buf.ptr().add(off as usize) }, c.buf.addr + off, c.buf.buffer, off));
            }
        }
        let mut c = take_chunk(size)?;
        c.used = size;
        let r = (c.buf.ptr(), c.buf.addr, c.buf.buffer, 0);
        self.chunks.push(c);
        Ok(r)
    }
    pub fn upload(&mut self, data: &[u8], align: u64) -> Result<(u64, u64, u64), String> {
        let (p, addr, buf, off) = self.alloc(data.len() as u64, align)?;
        unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len()) };
        Ok((addr, buf, off))
    }
    pub fn recycle(self) {
        for c in self.chunks {
            give_chunk(c);
        }
    }
}

// ---------------------------------------------------------------- shader modules & pipeline cache

pub fn shader_module(spirv: &[u32]) -> Result<u64, String> {
    let gpu = g();
    #[repr(C)]
    struct Sh { st: u32, pad: u32, next: u64, flags: u32, pad2: u32, size: u64, code: u64 }
    let sh = Sh { st: 16, pad: 0, next: 0, flags: 0, pad2: 0, size: (spirv.len() * 4) as u64, code: spirv.as_ptr() as u64 };
    let f: unsafe extern "C" fn(u64, *const Sh, u64, *mut u64) -> i32 = gpu.f("vkCreateShaderModule");
    let mut m = 0u64;
    check(unsafe { f(gpu.device(), &sh, 0, &mut m) }, "vkCreateShaderModule")?;
    Ok(m)
}

pub fn destroy_module(m: u64) {
    let gpu = g();
    let f: unsafe extern "C" fn(u64, u64, u64) = gpu.f("vkDestroyShaderModule");
    unsafe { f(gpu.device(), m, 0) };
}

/// VkPipelineCache persisted in ~/.cache/obuntu-mac/shaders.
pub fn pipeline_cache() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| {
        let gpu = g();
        let path = cache_dir().join(format!("pipelines-{:08x}-{:08x}.bin", gpu.info.device_id, gpu.caps.driver_version));
        let data = std::fs::read(&path).unwrap_or_default();
        #[repr(C)]
        struct PC { st: u32, pad: u32, next: u64, flags: u32, pad2: u32, size: u64, data: u64 }
        let pc = PC { st: 17, pad: 0, next: 0, flags: 0, pad2: 0, size: data.len() as u64, data: data.as_ptr() as u64 };
        let f: unsafe extern "C" fn(u64, *const PC, u64, *mut u64) -> i32 = gpu.f("vkCreatePipelineCache");
        let mut c = 0u64;
        if unsafe { f(gpu.device(), &pc, 0, &mut c) } != 0 {
            let pc = PC { st: 17, pad: 0, next: 0, flags: 0, pad2: 0, size: 0, data: 0 };
            unsafe { f(gpu.device(), &pc, 0, &mut c) };
        }
        c
    })
}

/// A pipeline was built. The cache goes to disk from its own thread, once building has
/// paused for a second (or has gone on for ten), so creating pipelines never waits for the disk.
pub fn pipeline_cache_changed() {
    use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
    use std::time::{Duration, Instant};
    static TX: OnceLock<Mutex<Sender<()>>> = OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = channel::<()>();
        std::thread::spawn(move || {
            while rx.recv().is_ok() {
                let started = Instant::now();
                while started.elapsed() < Duration::from_secs(10) {
                    match rx.recv_timeout(Duration::from_secs(1)) {
                        Ok(()) => {}
                        Err(RecvTimeoutError::Timeout) => break,
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                }
                save_pipeline_cache();
            }
        });
        Mutex::new(tx)
    });
    let _ = tx.lock().unwrap_or_else(|e| e.into_inner()).send(());
}

/// Write the pipeline cache back to disk.
fn save_pipeline_cache() {
    let gpu = g();
    let c = pipeline_cache();
    let f: unsafe extern "C" fn(u64, u64, *mut usize, *mut u8) -> i32 = gpu.f("vkGetPipelineCacheData");
    let mut n = 0usize;
    if unsafe { f(gpu.device(), c, &mut n, std::ptr::null_mut()) } != 0 || n == 0 {
        return;
    }
    let mut data = vec![0u8; n];
    if unsafe { f(gpu.device(), c, &mut n, data.as_mut_ptr()) } != 0 {
        return;
    }
    data.truncate(n);
    let path = cache_dir().join(format!("pipelines-{:08x}-{:08x}.bin", gpu.info.device_id, gpu.caps.driver_version));
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    if std::fs::write(&tmp, &data).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

pub fn cache_dir() -> std::path::PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME").map(std::path::PathBuf::from).unwrap_or_else(|| {
        std::path::PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/tmp".into())).join(".cache")
    });
    let d = base.join("obuntu-mac").join("shaders");
    let _ = std::fs::create_dir_all(&d);
    d
}

pub fn now_ns() -> u64 {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_nanos() as u64
}

pub type Shared<T> = Arc<Mutex<T>>;

#[cfg(test)]
mod tests {
    use super::*;

    /// The memory a full graphics card falls back to really can hold a render target.
    #[test]
    fn images_can_live_in_system_memory() {
        if super::super::vk::gpu().is_none() {
            eprintln!("no Vulkan device; skipping");
            return;
        }
        let d = ImageDesc { ty: 1, format: 44, w: 64, h: 64, d: 1, mips: 1, layers: 1, samples: 1, usage: 0x17, flags: 0 };
        let (image, size, align, bits) = create_image(&d).unwrap();
        let types = image_types(bits);
        let flags = g().memory_type_flags();
        assert!(flags[types[0] as usize] & MEM_DEVICE != 0, "graphics memory is tried first");
        let Some(system) = types.iter().copied().find(|t| flags[*t as usize] & MEM_DEVICE == 0) else {
            destroy_image(image); // one memory for everything
            return;
        };
        let a = alloc(system, size, align, true, 0, 0).unwrap();
        bind_image(image, a.memory, a.offset).unwrap();
        let view = create_view(image, 1, 44, [0; 4], 1, 0, 1, 0, 1, 0, 0.0).unwrap();
        assert_ne!(view, 0);
        destroy_view(view);
        destroy_image(image);
        free(&a);
    }
}
