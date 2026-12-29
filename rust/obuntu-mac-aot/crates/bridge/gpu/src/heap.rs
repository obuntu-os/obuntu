//! `MTLHeap`: a store that an app takes its buffers and textures from. Each has memory of its
//! own here, and the heap counts it: what fits is given and what does not is refused, as with a
//! real one. Parts that share the same place (`makeAliasable`) get a place each.

use obuntu_abi_foundation::props::{load, load_or, property, store, Kind};
use obuntu_abi_foundation::support::*;

const HEAP: &str = "ObuntuMTLHeap";
/// Where one part of a heap may begin.
const STEP: usize = 65_536;

fn up(n: usize, to: usize) -> usize {
    n.div_ceil(to.max(1)) * to.max(1)
}
fn device() -> Id {
    crate::objc_metal::objc_system_default_metal_device()
}
/// How large a texture is with all its levels.
fn texture_size(d: Id) -> usize {
    let n = |k: &str| (send(d, k, &[]) as usize).max(1);
    let format = send(d, "pixelFormat", &[]) as usize as u32;
    let bytes = crate::fmt::pixel_format_info(format).bytes_per_pixel.max(1) as usize;
    let (w, h, deep) = (n("width"), n("height"), n("depth"));
    let one: usize = (0..n("mipmapLevelCount")).map(|l| (w >> l).max(1) * (h >> l).max(1) * (deep >> l).max(1) * bytes).sum();
    const CUBE: usize = 5;
    const CUBES: usize = 6;
    let faces = if matches!(send(d, "textureType", &[]) as usize, CUBE | CUBES) { 6 } else { 1 };
    one * n("arrayLength") * n("sampleCount") * faces
}
extern "C-unwind" fn new_heap(_device: Id, _: Sel, d: Id) -> Id {
    let size = if d.is_null() { 0 } else { send(d, "size", &[]) as u64 };
    if size == 0 {
        return NIL;
    }
    let h = send(class(HEAP), "new", &[]);
    store(h, "size", Kind::Int, size);
    for k in ["storageMode", "cpuCacheMode", "hazardTrackingMode", "resourceOptions", "type"] {
        store(h, k, Kind::Int, send(d, k, &[]) as u64);
    }
    h
}
const PART: &str = "OBMetalHeapPart";
#[derive(Default)]
struct Part(Held, u64);
impl Drop for Part {
    fn drop(&mut self) {
        let h = self.0.get();
        if !h.is_null() {
            store(h, "usedSize", Kind::Int, load(h, "usedSize").saturating_sub(self.1));
        }
    }
}
fn make_part(h: Id, size: usize) -> Id {
    obuntu_abi_foundation::support::make(class(PART), Part(Held::new(h), size as u64))
}
/// The heap that a buffer or a texture is of.
extern "C-unwind" fn heap_of(o: Id, _: Sel) -> Id {
    let part = load(o, "heap") as Id;
    if part.is_null() { NIL } else { with::<Part, _>(part, |p| p.0.get()) }
}
/// Gives a part to an app, if there is room for it.
fn part(h: Id, size: usize, make: impl FnOnce() -> Id) -> Id {
    let (all, used) = (load(h, "size") as usize, load(h, "usedSize") as usize);
    let size = up(size, STEP);
    if used + size > all {
        return NIL;
    }
    let o = make();
    if !o.is_null() {
        store(h, "usedSize", Kind::Int, (used + size) as u64);
        // It keeps the heap, and gives its room back when it is gone.
        pooled(|| store(o, "heap", Kind::Strong, make_part(h, size) as u64));
    }
    o
}
extern "C-unwind" fn new_buffer(h: Id, _: Sel, length: usize, options: usize) -> Id {
    part(h, length, || send(device(), "newBufferWithLength:options:", &[length, options]))
}
extern "C-unwind" fn new_buffer_at(h: Id, s: Sel, length: usize, options: usize, _offset: usize) -> Id {
    new_buffer(h, s, length, options)
}
extern "C-unwind" fn new_texture(h: Id, _: Sel, d: Id) -> Id {
    part(h, texture_size(d), || send(device(), "newTextureWithDescriptor:", &[d as usize]))
}
extern "C-unwind" fn new_texture_at(h: Id, s: Sel, d: Id, _offset: usize) -> Id {
    new_texture(h, s, d)
}
extern "C-unwind" fn room(h: Id, _: Sel, step: usize) -> usize {
    let left = (load(h, "size") as usize).saturating_sub(load(h, "usedSize") as usize);
    left / step.max(STEP) * step.max(STEP)
}
extern "C-unwind" fn purgeable(h: Id, _: Sel, state: usize) -> usize {
    const KEEP_AS_IT_IS: usize = 1;
    const NOT_PURGEABLE: u64 = 2;
    let old = load_or(h, "purgeable", NOT_PURGEABLE);
    // Nothing of it is ever taken away, which an app may count on if it asks.
    if state != KEEP_AS_IT_IS {
        store(h, "purgeable", Kind::Int, state as u64);
    }
    old as usize
}
extern "C-unwind" fn its_device(_: Id, _: Sel) -> Id {
    device()
}
/// A size, and where such a thing may begin.
#[repr(C)]
pub struct SizeAndAlign([u64; 2]);
extern "C-unwind" fn buffer_needs(_: Id, _: Sel, length: usize, _options: usize) -> SizeAndAlign {
    SizeAndAlign([up(length, STEP) as u64, STEP as u64])
}
extern "C-unwind" fn texture_needs(_: Id, _: Sel, d: Id) -> SizeAndAlign {
    SizeAndAlign([up(texture_size(d), STEP) as u64, STEP as u64])
}

pub fn register() {
    define::<Part>(PART, "NSObject");
    methods(class("ObuntuMTLDevice"), &[
        ("newHeapWithDescriptor:", new_heap as P),
        ("heapBufferSizeAndAlignWithLength:options:", buffer_needs as P),
        ("heapTextureSizeAndAlignWithDescriptor:", texture_needs as P),
    ]);
    for c in ["ObuntuMTLBuffer", "ObuntuMTLTexture"] {
        methods(class(c), &[("heap", heap_of as P)]);
    }
    let h = class(HEAP) as *mut _;
    for k in ["size", "usedSize", "storageMode", "cpuCacheMode", "hazardTrackingMode", "resourceOptions", "type"] {
        property(h, k, Kind::Int, None, 0);
    }
    property(h, "currentAllocatedSize", Kind::Int, Some("size"), 0);
    property(h, "label", Kind::Copy, None, 0);
    methods(h as Id, &[
        ("newBufferWithLength:options:", new_buffer as P),
        ("newBufferWithLength:options:offset:", new_buffer_at as P),
        ("newTextureWithDescriptor:", new_texture as P),
        ("newTextureWithDescriptor:offset:", new_texture_at as P),
        ("maxAvailableSizeWithAlignment:", room as P),
        ("setPurgeableState:", purgeable as P),
        ("device", its_device as P),
    ]);
    if class("MTLHeapDescriptor").is_null() {
        obuntu_abi_foundation::payload::subclass("MTLHeapDescriptor", "NSObject");
    }
    let d = class("MTLHeapDescriptor") as *mut _;
    const PRIVATE: u64 = 2;
    const UNTRACKED: u64 = 1;
    for (k, usual) in [("size", 0), ("storageMode", PRIVATE), ("cpuCacheMode", 0), ("hazardTrackingMode", UNTRACKED), ("resourceOptions", PRIVATE << 4), ("type", 0)] {
        property(d, k, Kind::Int, None, usual);
    }
}
