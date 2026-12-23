//! Complete Objective-C Metal object model backed by Vulkan (`vk`, `gpu`,
//! `pipeline`, `cmd`, `msl`, `air`).

#![allow(non_snake_case, dead_code, unused_variables)]

use super::abi::{CompiledFunc, ConstMap, ConstVal, Stage};
use super::air;
use super::cmd;
use super::fmt;
use super::gpu::{self, Place};
use super::msl;
use super::pipeline::{self, ColorBlendDesc, ComputePipeline, RenderPipeDesc, RenderPipeline};
use super::rt::{self, lock, Block, K};
use super::vk;
use crate::frameworks::corefoundation::cf::{self, bridge, CFTypeRef};
use crate::frameworks::iokit;
use crate::frameworks::objc;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

// ---- ABI structs ----

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct MtlOrigin {
    pub x: u64,
    pub y: u64,
    pub z: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct MtlSize {
    pub w: u64,
    pub h: u64,
    pub d: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct MtlRegion {
    pub origin: MtlOrigin,
    pub size: MtlSize,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct MtlSizeAndAlign {
    pub size: u64,
    pub align: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct MtlClearColor {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}

impl Default for MtlClearColor {
    fn default() -> Self {
        Self { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct MtlSamplePosition {
    pub x: f32,
    pub y: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct MtlResourceId {
    pub id: u64,
}

// ---- Rust state structs attached to ObjC instances via `rt::put` ----

pub struct BufferState {
    pub vbuf: Option<gpu::VBuf>,
    pub heap_buf: Option<HeapOwnedBuf>,
    pub buffer: u64,
    pub addr: u64,
    pub ptr: *mut u8,
    pub len: usize,
    pub cpu_fallback: Option<Vec<u8>>,
    pub storage_mode: u64,
    pub cpu_cache_mode: u64,
    pub hazard_mode: u64,
    pub heap: u64,
    pub heap_offset: u64,
    pub dealloc_block: Option<Block>,
    pub ext_ptr: *mut u8,
    pub label: Mutex<u64>,
}
unsafe impl Send for BufferState {}
unsafe impl Sync for BufferState {}

pub struct HeapOwnedBuf {
    pub buffer: u64,
    pub heap: Arc<HeapState>,
    pub offset: u64,
    pub size: u64,
}

impl Drop for HeapOwnedBuf {
    fn drop(&mut self) {
        if let Some(g) = vk::gpu() {
            let f: unsafe extern "C" fn(u64, u64, u64) = g.f("vkDestroyBuffer");
            unsafe { f(g.device(), self.buffer, 0) };
        }
        self.heap.release_range(self.offset, self.size);
    }
}

impl Drop for BufferState {
    fn drop(&mut self) {
        let l = *lock(&self.label);
        if l != 0 {
            rt::release(l);
        }
        if let Some(b) = self.dealloc_block.take() {
            b.call(&[self.ext_ptr as u64, self.len as u64]);
        }
    }
}

pub struct TextureState {
    pub image: u64,
    pub owns_image: bool,
    pub alloc: Option<gpu::Alloc>,
    pub heap_alloc: Option<(Arc<HeapState>, u64, u64)>,
    pub parent: u64,
    pub view_sampled: u64,
    pub view_storage: u64,
    pub sampled_slot: u32,
    pub storage_slot: u32,
    pub tex_type: u64,
    pub pixel_format: u64,
    pub pf: &'static fmt::Pf,
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub mip_levels: u32,
    pub array_length: u32,
    pub sample_count: u32,
    pub base_mip: u32,
    pub base_layer: u32,
    pub usage: u64,
    pub storage_mode: u64,
    pub layout: Mutex<u32>,
    pub extra_views: Mutex<HashMap<(u32, u32), u64>>,
    pub iosurface: u64,
    pub iosurface_plane: usize,
    /// The surface's seed when this texture last had the same pixels.
    pub seen_seed: std::sync::atomic::AtomicU32,
    pub self_id: u64,
    pub cpu_mirror: Mutex<Option<Vec<u8>>>,
    pub label: Mutex<u64>,
}

impl Drop for TextureState {
    fn drop(&mut self) {
        if self.iosurface != 0 && self.self_id != 0 {
            let mut g = lock(iosurface_textures());
            if let Some(v) = g.get_mut(&self.iosurface) {
                v.retain(|id| *id != self.self_id);
                if v.is_empty() {
                    g.remove(&self.iosurface);
                }
            }
        }
        let l = *lock(&self.label);
        if l != 0 {
            rt::release(l);
        }
        if vk::gpu().is_some() {
            let h = gpu::heap();
            if self.sampled_slot != 0 {
                h.clear(self.sampled_slot);
                h.free_texture(self.sampled_slot);
            }
            if self.storage_slot != 0 && self.storage_slot != self.sampled_slot {
                h.clear(self.storage_slot);
                h.free_texture(self.storage_slot);
            }
            for (_, v) in lock(&self.extra_views).drain() {
                gpu::destroy_view(v);
            }
            if self.view_sampled != 0 {
                gpu::destroy_view(self.view_sampled);
            }
            if self.view_storage != 0 && self.view_storage != self.view_sampled {
                gpu::destroy_view(self.view_storage);
            }
            if self.owns_image && self.image != 0 {
                gpu::destroy_image(self.image);
            }
            if let Some(a) = self.alloc.take() {
                gpu::free(&a);
            }
        }
        if let Some((heap, off, sz)) = self.heap_alloc.take() {
            heap.release_range(off, sz);
        }
        if self.parent != 0 {
            rt::release(self.parent);
        }
        if self.iosurface != 0 {
            cf::release(self.iosurface as CFTypeRef);
        }
    }
}

impl TextureState {
    /// Transition the VkImage from UNDEFINED (0) to GENERAL (1) on first use.
    pub fn ensure_general(&self, cmd: u64) {
        if self.image == 0 {
            return;
        }
        let mut lay = lock(&self.layout);
        if *lay == 0 {
            gpu::image_layout(cmd, self.image, self.pf.aspect(), 0, 1);
            *lay = 1;
        }
    }

    /// Single-mip, single-layer 2D VkImageView for dynamic rendering attachments.
    pub fn attachment_view(&self, mip: u32, slice: u32) -> u64 {
        let combined_ds = self.pf.is_depth() && self.pf.has_stencil();
        if mip == 0 && slice == 0 && self.mip_levels == 1 && self.array_length == 1 && self.tex_type == 2 && !combined_ds {
            return self.view_sampled;
        }
        let mut map = lock(&self.extra_views);
        if let Some(&v) = map.get(&(mip, slice)) {
            return v;
        }
        let v = gpu::create_view(
            self.image, 1, self.pf.vk, [0, 0, 0, 0], self.pf.aspect(),
            self.base_mip + mip, 1, self.base_layer + slice, 1, 0, 0.0,
        ).unwrap_or(self.view_sampled);
        map.insert((mip, slice), v);
        v
    }

    pub fn upload_region(&self, r: MtlRegion, mip: u32, slice: u32, bytes: *const u8, bpr: u64, bpi: u64) {
        self.upload_region_bounded(r, mip, slice, bytes, bpr, bpi, None);
    }

    pub fn upload_region_bounded(&self, r: MtlRegion, mip: u32, slice: u32, bytes: *const u8, bpr: u64, bpi: u64, max_src: Option<usize>) {
        if bytes.is_null() {
            return;
        }
        let mw = (self.width >> mip).max(1);
        let mh = (self.height >> mip).max(1);
        let md = (self.depth >> mip).max(1);
        let ox = (r.origin.x as u32).min(mw.saturating_sub(1));
        let oy = (r.origin.y as u32).min(mh.saturating_sub(1));
        let oz = (r.origin.z as u32).min(md.saturating_sub(1));
        let w = (r.size.w.max(1) as u32).min(mw.saturating_sub(ox)).max(1);
        let h = (r.size.h.max(1) as u32).min(mh.saturating_sub(oy)).max(1);
        let d = (r.size.d.max(1) as u32).min(md.saturating_sub(oz)).max(1);
        let row_bytes = self.pf.row_bytes(w) as usize;
        let rows = self.pf.rows(h) as usize;
        let src_bpr = if bpr == 0 { row_bytes } else { bpr as usize };
        let src_bpi = if bpi == 0 { src_bpr * rows } else { bpi as usize };
        let copy_bytes = row_bytes.min(src_bpr);
        let total = row_bytes * rows * (d as usize);

        if self.image == 0 || vk::gpu().is_none() {
            let mut cm = lock(&self.cpu_mirror);
            let buf = cm.get_or_insert_with(|| vec![0u8; (self.width as usize) * (self.height as usize) * (self.pf.bytes as usize).max(4)]);
            for y in 0..rows {
                let src_off = y * src_bpr;
                let avail = max_src.map(|m| m.saturating_sub(src_off)).unwrap_or(copy_bytes);
                let n = copy_bytes.min(avail);
                let dst_off = ((oy as usize + y) * self.width as usize + ox as usize) * (self.pf.bytes as usize);
                if n > 0 && dst_off + n <= buf.len() {
                    unsafe { std::ptr::copy_nonoverlapping(bytes.add(src_off), buf.as_mut_ptr().add(dst_off), n) };
                }
            }
            return;
        }

        static UPLOAD_STAGE: OnceLock<Mutex<Option<gpu::VBuf>>> = OnceLock::new();
        let mut sg = lock(UPLOAD_STAGE.get_or_init(|| Mutex::new(None)));
        let need = total.max(16) as u64;
        let need_grow = sg.as_ref().map(|b| b.size < need).unwrap_or(true);
        if need_grow {
            let cap = need.next_power_of_two().max(65536);
            match gpu::buffer(cap, Place::Upload) {
                Ok(b) => *sg = Some(b),
                Err(_) => return,
            }
        }
        let stage = sg.as_ref().unwrap();
        let dst = stage.ptr();
        if dst.is_null() {
            return;
        }
        if copy_bytes < row_bytes || max_src.is_some() {
            unsafe { std::ptr::write_bytes(dst, 0, total) };
        }
        for z in 0..d as usize {
            for y in 0..rows {
                let src_off = z * src_bpi + y * src_bpr;
                let avail = max_src.map(|m| m.saturating_sub(src_off)).unwrap_or(copy_bytes);
                let n = copy_bytes.min(avail);
                let dst_off = (z * rows + y) * row_bytes;
                if n > 0 {
                    unsafe { std::ptr::copy_nonoverlapping(bytes.add(src_off), dst.add(dst_off), n) };
                }
            }
        }
        let _ = gpu::immediate(|cmd| {
            self.ensure_general(cmd);
            #[repr(C)]
            struct BIC {
                off: u64, row: u32, img_h: u32,
                aspect: u32, mip: u32, layer: u32, layers: u32,
                ox: i32, oy: i32, oz: i32, w: u32, h: u32, d: u32,
            }
            let reg = BIC {
                off: 0, row: 0, img_h: 0,
                aspect: self.pf.aspect(), mip: self.base_mip + mip, layer: self.base_layer + slice, layers: 1,
                ox: ox as i32, oy: oy as i32, oz: oz as i32,
                w, h, d,
            };
            let f: unsafe extern "C" fn(u64, u64, u64, u32, u32, *const BIC) = gpu::g().f("vkCmdCopyBufferToImage");
            unsafe { f(cmd, stage.buffer, self.image, 1, 1, &reg) };
            Ok(())
        });
    }

    pub fn readback_region(&self, r: MtlRegion, mip: u32, slice: u32, dst_bytes: *mut u8, bpr: u64, bpi: u64) {
        if dst_bytes.is_null() {
            return;
        }
        let mw = (self.width >> mip).max(1);
        let mh = (self.height >> mip).max(1);
        let md = (self.depth >> mip).max(1);
        let ox = (r.origin.x as u32).min(mw.saturating_sub(1));
        let oy = (r.origin.y as u32).min(mh.saturating_sub(1));
        let oz = (r.origin.z as u32).min(md.saturating_sub(1));
        let w = (r.size.w.max(1) as u32).min(mw.saturating_sub(ox)).max(1);
        let h = (r.size.h.max(1) as u32).min(mh.saturating_sub(oy)).max(1);
        let d = (r.size.d.max(1) as u32).min(md.saturating_sub(oz)).max(1);
        let row_bytes = self.pf.row_bytes(w) as usize;
        let rows = self.pf.rows(h) as usize;
        let dst_bpr = if bpr == 0 { row_bytes } else { bpr as usize };
        let dst_bpi = if bpi == 0 { dst_bpr * rows } else { bpi as usize };
        let copy_bytes = row_bytes.min(dst_bpr);
        let total = row_bytes * rows * (d as usize);

        if self.image == 0 || vk::gpu().is_none() {
            if let Some(buf) = lock(&self.cpu_mirror).as_ref() {
                for y in 0..rows {
                    let src_off = ((oy as usize + y) * self.width as usize + ox as usize) * (self.pf.bytes as usize);
                    if src_off + copy_bytes <= buf.len() {
                        unsafe { std::ptr::copy_nonoverlapping(buf.as_ptr().add(src_off), dst_bytes.add(y * dst_bpr), copy_bytes) };
                    }
                }
            }
            return;
        }

        static READBACK_STAGE: OnceLock<Mutex<Option<gpu::VBuf>>> = OnceLock::new();
        let mut sg = lock(READBACK_STAGE.get_or_init(|| Mutex::new(None)));
        let need = total.max(16) as u64;
        let need_grow = sg.as_ref().map(|b| b.size < need).unwrap_or(true);
        if need_grow {
            let cap = need.next_power_of_two().max(65536);
            match gpu::buffer(cap, Place::Shared) {
                Ok(b) => *sg = Some(b),
                Err(_) => return,
            }
        }
        let stage = sg.as_ref().unwrap();
        let _ = gpu::immediate(|cmd| {
            self.ensure_general(cmd);
            #[repr(C)]
            struct BIC {
                off: u64, row: u32, img_h: u32,
                aspect: u32, mip: u32, layer: u32, layers: u32,
                ox: i32, oy: i32, oz: i32, w: u32, h: u32, d: u32,
            }
            let reg = BIC {
                off: 0, row: 0, img_h: 0,
                aspect: self.pf.aspect(), mip: self.base_mip + mip, layer: self.base_layer + slice, layers: 1,
                ox: ox as i32, oy: oy as i32, oz: oz as i32,
                w, h, d,
            };
            let f: unsafe extern "C" fn(u64, u64, u32, u64, u32, *const BIC) = gpu::g().f("vkCmdCopyImageToBuffer");
            unsafe { f(cmd, self.image, 1, stage.buffer, 1, &reg) };
            Ok(())
        });
        let src = stage.ptr();
        if src.is_null() {
            return;
        }
        for z in 0..d as usize {
            for y in 0..rows {
                let src_off = (z * rows + y) * row_bytes;
                let dst_off = z * dst_bpi + y * dst_bpr;
                unsafe { std::ptr::copy_nonoverlapping(src.add(src_off), dst_bytes.add(dst_off), copy_bytes) };
            }
        }
    }

    /// Readback mip 0 slice 0 as tightly packed RGBA8 pixels (converting BGRA8, RGBA16Float,
    /// RGBA16Unorm, RGB10A2/BGR10A2, and RGBA32Float accurately to full-color RGBA8).
    pub fn read_rgba8(&self) -> Vec<u8> {
        #[inline]
        fn f16_to_f32(bits: u16) -> f32 {
            let s = ((bits >> 15) as u32) << 31;
            let e = ((bits >> 10) & 0x1f) as u32;
            let m = (bits & 0x3ff) as u32;
            if e == 0 {
                if m == 0 {
                    f32::from_bits(s)
                } else {
                    // Subnormal
                    let v = (m as f32) * (1.0 / (1u32 << 24) as f32);
                    if s != 0 { -v } else { v }
                }
            } else if e == 31 {
                f32::from_bits(s | 0x7f80_0000 | (m << 13))
            } else {
                f32::from_bits(s | ((e + 112) << 23) | (m << 13))
            }
        }
        #[inline]
        fn f32_to_u8(v: f32) -> u8 {
            if !v.is_finite() || v <= 0.0 {
                0
            } else if v >= 1.0 {
                255
            } else {
                (v * 255.0 + 0.5) as u8
            }
        }
        let w = self.width.max(1) as usize;
        let h = self.height.max(1) as usize;
        let bpp = (self.pf.bytes as usize).max(1);
        let mut raw = vec![0u8; w * h * bpp.max(4)];
        let r = MtlRegion {
            origin: MtlOrigin { x: 0, y: 0, z: 0 },
            size: MtlSize { w: w as u64, h: h as u64, d: 1 },
        };
        let bpr = (w * bpp) as u64;
        self.readback_region(r, 0, 0, raw.as_mut_ptr(), bpr, bpr * h as u64);
        match self.pixel_format {
            80 | 81 => {
                // BGRA8Unorm / BGRA8Unorm_sRGB -> RGBA8
                for px in raw[..w * h * 4].chunks_exact_mut(4) {
                    px.swap(0, 2);
                }
                raw.truncate(w * h * 4);
                raw
            }
            70 | 71 => {
                // RGBA8Unorm / RGBA8Unorm_sRGB
                raw.truncate(w * h * 4);
                raw
            }
            90 => {
                // RGB10A2Unorm
                let mut out = vec![0u8; w * h * 4];
                for i in 0..(w * h) {
                    let word = u32::from_le_bytes(raw[i * 4..i * 4 + 4].try_into().unwrap());
                    let r10 = (word & 0x3ff) as u32;
                    let g10 = ((word >> 10) & 0x3ff) as u32;
                    let b10 = ((word >> 20) & 0x3ff) as u32;
                    let a2 = ((word >> 30) & 0x3) as u32;
                    out[i * 4] = ((r10 * 255 + 511) / 1023) as u8;
                    out[i * 4 + 1] = ((g10 * 255 + 511) / 1023) as u8;
                    out[i * 4 + 2] = ((b10 * 255 + 511) / 1023) as u8;
                    out[i * 4 + 3] = (a2 * 85) as u8;
                }
                out
            }
            94 => {
                // BGR10A2Unorm
                let mut out = vec![0u8; w * h * 4];
                for i in 0..(w * h) {
                    let word = u32::from_le_bytes(raw[i * 4..i * 4 + 4].try_into().unwrap());
                    let b10 = (word & 0x3ff) as u32;
                    let g10 = ((word >> 10) & 0x3ff) as u32;
                    let r10 = ((word >> 20) & 0x3ff) as u32;
                    let a2 = ((word >> 30) & 0x3) as u32;
                    out[i * 4] = ((r10 * 255 + 511) / 1023) as u8;
                    out[i * 4 + 1] = ((g10 * 255 + 511) / 1023) as u8;
                    out[i * 4 + 2] = ((b10 * 255 + 511) / 1023) as u8;
                    out[i * 4 + 3] = (a2 * 85) as u8;
                }
                out
            }
            110 => {
                // RGBA16Unorm (8 bytes/pixel)
                let mut out = vec![0u8; w * h * 4];
                for i in 0..(w * h) {
                    let base = i * 8;
                    out[i * 4] = raw[base + 1];
                    out[i * 4 + 1] = raw[base + 3];
                    out[i * 4 + 2] = raw[base + 5];
                    out[i * 4 + 3] = raw[base + 7];
                }
                out
            }
            115 => {
                // RGBA16Float (8 bytes/pixel, IEEE-754 half floats)
                let mut out = vec![0u8; w * h * 4];
                for i in 0..(w * h) {
                    let base = i * 8;
                    let r = f16_to_f32(u16::from_le_bytes([raw[base], raw[base + 1]]));
                    let g = f16_to_f32(u16::from_le_bytes([raw[base + 2], raw[base + 3]]));
                    let b = f16_to_f32(u16::from_le_bytes([raw[base + 4], raw[base + 5]]));
                    let a = f16_to_f32(u16::from_le_bytes([raw[base + 6], raw[base + 7]]));
                    out[i * 4] = f32_to_u8(r);
                    out[i * 4 + 1] = f32_to_u8(g);
                    out[i * 4 + 2] = f32_to_u8(b);
                    out[i * 4 + 3] = f32_to_u8(a);
                }
                out
            }
            125 => {
                // RGBA32Float (16 bytes/pixel)
                let mut out = vec![0u8; w * h * 4];
                for i in 0..(w * h) {
                    let base = i * 16;
                    let r = f32::from_le_bytes(raw[base..base + 4].try_into().unwrap());
                    let g = f32::from_le_bytes(raw[base + 4..base + 8].try_into().unwrap());
                    let b = f32::from_le_bytes(raw[base + 8..base + 12].try_into().unwrap());
                    let a = f32::from_le_bytes(raw[base + 12..base + 16].try_into().unwrap());
                    out[i * 4] = f32_to_u8(r);
                    out[i * 4 + 1] = f32_to_u8(g);
                    out[i * 4 + 2] = f32_to_u8(b);
                    out[i * 4 + 3] = f32_to_u8(a);
                }
                out
            }
            _ if bpp == 4 => {
                raw.truncate(w * h * 4);
                raw
            }
            _ => {
                let mut out = vec![0u8; w * h * 4];
                for i in 0..(w * h) {
                    let v = raw.get(i * bpp).copied().unwrap_or(0);
                    out[i * 4..i * 4 + 4].copy_from_slice(&[v, v, v, 255]);
                }
                out
            }
        }
    }
}

pub struct SamplerState {
    pub key: gpu::SamplerKey,
    pub slot: u32,
    pub label: Mutex<u64>,
}

impl Drop for SamplerState {
    fn drop(&mut self) {
        let l = *lock(&self.label);
        if l != 0 {
            rt::release(l);
        }
        if vk::gpu().is_some() {
            gpu::sampler_release(&self.key);
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct StencilFace {
    pub fail: u32,
    pub depth_fail: u32,
    pub pass: u32,
    pub compare: u32,
    pub read_mask: u32,
    pub write_mask: u32,
}

impl Default for StencilFace {
    fn default() -> Self {
        Self { fail: 0, depth_fail: 0, pass: 0, compare: 7, read_mask: 0xff, write_mask: 0xff }
    }
}

pub struct DepthStencilState {
    pub depth_compare: u32,
    pub depth_write: bool,
    pub depth_test: bool,
    pub stencil_test: bool,
    pub front: StencilFace,
    pub back: StencilFace,
    pub label: Mutex<u64>,
}

impl Drop for DepthStencilState {
    fn drop(&mut self) {
        let l = *lock(&self.label);
        if l != 0 {
            rt::release(l);
        }
    }
}

pub struct HeapState {
    pub alloc: Option<gpu::Alloc>,
    pub size: u64,
    pub storage_mode: u64,
    pub cpu_cache_mode: u64,
    pub hazard_mode: u64,
    pub heap_type: u64,
    pub free: Mutex<Vec<(u64, u64)>>,
    pub used: Mutex<u64>,
    pub label: Mutex<u64>,
}

impl HeapState {
    pub fn take_range(&self, size: u64, align: u64) -> Option<u64> {
        let size = size.max(1);
        let align = align.max(1);
        let mut free = lock(&self.free);
        for i in 0..free.len() {
            let (o, s) = free[i];
            let start = (o + align - 1) / align * align;
            if start + size > o + s {
                continue;
            }
            let end = start + size;
            let mut repl = Vec::new();
            if start > o { repl.push((o, start - o)); }
            if o + s > end { repl.push((end, o + s - end)); }
            free.splice(i..i + 1, repl);
            *lock(&self.used) += size;
            return Some(start);
        }
        None
    }

    pub fn release_range(&self, off: u64, size: u64) {
        let mut free = lock(&self.free);
        let mut used = lock(&self.used);
        *used = used.saturating_sub(size);
        let pos = free.iter().position(|(o, _)| *o > off).unwrap_or(free.len());
        free.insert(pos, (off, size));
        let mut i = 0;
        while i + 1 < free.len() {
            if free[i].0 + free[i].1 == free[i + 1].0 {
                free[i].1 += free[i + 1].1;
                free.remove(i + 1);
            } else {
                i += 1;
            }
        }
    }
}

impl Drop for HeapState {
    fn drop(&mut self) {
        let l = *lock(&self.label);
        if l != 0 {
            rt::release(l);
        }
        if let Some(a) = self.alloc.take() {
            if vk::gpu().is_some() {
                gpu::free(&a);
            }
        }
    }
}

pub struct FenceState {
    pub label: Mutex<u64>,
}

pub struct EventState {
    pub sem: u64,
    pub sw_val: Mutex<u64>,
    pub label: Mutex<u64>,
}

impl Drop for EventState {
    fn drop(&mut self) {
        let l = *lock(&self.label);
        if l != 0 {
            rt::release(l);
        }
        if self.sem != 0 {
            if let Some(g) = vk::gpu() {
                let f: unsafe extern "C" fn(u64, u64, u64) = g.f("vkDestroySemaphore");
                unsafe { f(g.device(), self.sem, 0) };
            }
        }
    }
}

pub enum LibKind {
    Source {
        src: String,
        defines: Vec<(String, String)>,
        funcs: Mutex<HashMap<String, CompiledFunc>>,
    },
    Metallib {
        funcs: Vec<air::MetalFunc>,
        compiled: Mutex<HashMap<String, CompiledFunc>>,
    },
}

pub struct LibraryState {
    pub kind: LibKind,
    pub label: Mutex<u64>,
}

pub struct FunctionState {
    pub func: CompiledFunc,
    pub label: Mutex<u64>,
}

pub struct FuncConstState {
    pub map: Mutex<ConstMap>,
}

pub struct ArgEncoderState {
    pub max_slot: usize,
    pub target_buf: Mutex<Option<(Arc<BufferState>, u64)>>,
    pub label: Mutex<u64>,
}

pub struct ResidencySetState {
    pub allocations: Mutex<Vec<u64>>,
    pub label: Mutex<u64>,
}

// ---- Global singletons ----

static SYSTEM_DEV: OnceLock<u64> = OnceLock::new();

/// Look up clear color for a render-pass color attachment descriptor.
/// Stored in the descriptor's `Bag` so `copyWithZone:` / `copy` preserves it
/// and `dealloc` frees it automatically.
pub fn get_clear_color(att_id: u64, _tex_id: u64) -> MtlClearColor {
    if att_id == 0 || rt::raw(att_id, "clearColor_set") == 0 {
        return MtlClearColor::default();
    }
    MtlClearColor {
        r: rt::f64v(att_id, "clearColor_r"),
        g: rt::f64v(att_id, "clearColor_g"),
        b: rt::f64v(att_id, "clearColor_b"),
        a: rt::f64v(att_id, "clearColor_a"),
    }
}

// ---- Registration ----

pub fn register() {
    reg_descriptors();
    reg_device();
    reg_buffer();
    reg_texture();
    reg_heap();
    reg_sampler();
    reg_depth_stencil();
    reg_library();
    reg_pipelines();
    reg_sync();
    reg_arg_encoder();
    reg_residency();
    cmd::register();
}

fn reg_descriptors() {
    // MTLTextureDescriptor
    let td = rt::bag_class("MTLTextureDescriptor", &[
        ("textureType", K::U, 2),       // 2D
        ("pixelFormat", K::U, 70),      // RGBA8Unorm
        ("width", K::U, 1),
        ("height", K::U, 1),
        ("depth", K::U, 1),
        ("mipmapLevelCount", K::U, 1),
        ("sampleCount", K::U, 1),
        ("arrayLength", K::U, 1),
        ("resourceOptions", K::U, 0),
        ("cpuCacheMode", K::U, 0),
        ("storageMode", K::U, 0),
        ("hazardTrackingMode", K::U, 0),
        ("usage", K::U, 1),             // ShaderRead
        ("allowGPUOptimizedContents", K::B, 1),
        ("compressionType", K::U, 0),
    ]);
    rt::cm(td, "texture2DDescriptorWithPixelFormat:width:height:mipmapped:", td_2d as *const (), "@@:QQQB");
    rt::cm(td, "textureCubeDescriptorWithPixelFormat:size:mipmapped:", td_cube as *const (), "@@:QQB");
    rt::cm(td, "textureBufferDescriptorWithPixelFormat:width:resourceOptions:usage:", td_buf as *const (), "@@:QQQQ");

    // MTLSamplerDescriptor
    rt::bag_class("MTLSamplerDescriptor", &[
        ("minFilter", K::U, 0),
        ("magFilter", K::U, 0),
        ("mipFilter", K::U, 0),
        ("maxAnisotropy", K::U, 1),
        ("sAddressMode", K::U, 0),
        ("tAddressMode", K::U, 0),
        ("rAddressMode", K::U, 0),
        ("borderColor", K::U, 0),
        ("normalizedCoordinates", K::B, 1),
        ("lodMinClamp", K::F32, 0.0f32.to_bits() as u64),
        ("lodMaxClamp", K::F32, f32::MAX.to_bits() as u64),
        ("lodAverage", K::B, 0),
        ("compareFunction", K::U, 0),
        ("supportArgumentBuffers", K::B, 1),
        ("label", K::C, 0),
    ]);

    // MTLStencilDescriptor & MTLDepthStencilDescriptor
    rt::bag_class("MTLStencilDescriptor", &[
        ("stencilCompareFunction", K::U, 7), // Always
        ("stencilFailureOperation", K::U, 0),
        ("depthFailureOperation", K::U, 0),
        ("depthStencilPassOperation", K::U, 0),
        ("readMask", K::U, 0xffffffff),
        ("writeMask", K::U, 0xffffffff),
    ]);
    rt::bag_class("MTLDepthStencilDescriptor", &[
        ("depthCompareFunction", K::U, 7), // Always
        ("depthWriteEnabled", K::B, 0),
        ("frontFaceStencil", K::Child("MTLStencilDescriptor"), 0),
        ("backFaceStencil", K::Child("MTLStencilDescriptor"), 0),
        ("label", K::C, 0),
    ]);

    // MTLVertexDescriptor & children
    rt::bag_class("MTLVertexAttributeDescriptor", &[
        ("format", K::U, 0),
        ("offset", K::U, 0),
        ("bufferIndex", K::U, 0),
    ]);
    rt::array_class("MTLVertexAttributeDescriptorArray", "MTLVertexAttributeDescriptor");
    rt::bag_class("MTLVertexBufferLayoutDescriptor", &[
        ("stride", K::U, 0),
        ("stepFunction", K::U, 1), // PerVertex
        ("stepRate", K::U, 1),
    ]);
    rt::array_class("MTLVertexBufferLayoutDescriptorArray", "MTLVertexBufferLayoutDescriptor");
    let vd = rt::bag_class("MTLVertexDescriptor", &[
        ("attributes", K::Child("MTLVertexAttributeDescriptorArray"), 0),
        ("layouts", K::Child("MTLVertexBufferLayoutDescriptorArray"), 0),
    ]);
    rt::cm(vd, "vertexDescriptor", vd_new as *const (), "@@:");
    rt::m(vd, "reset", vd_reset as *const (), "v@:");

    // MTLRenderPipelineColorAttachmentDescriptor & array
    rt::bag_class("MTLRenderPipelineColorAttachmentDescriptor", &[
        ("pixelFormat", K::U, 0),
        ("blendingEnabled", K::B, 0),
        ("sourceRGBBlendFactor", K::U, 1),
        ("destinationRGBBlendFactor", K::U, 0),
        ("rgbBlendOperation", K::U, 0),
        ("sourceAlphaBlendFactor", K::U, 1),
        ("destinationAlphaBlendFactor", K::U, 0),
        ("alphaBlendOperation", K::U, 0),
        ("writeMask", K::U, 15),
    ]);
    rt::array_class("MTLRenderPipelineColorAttachmentDescriptorArray", "MTLRenderPipelineColorAttachmentDescriptor");

    rt::bag_class("MTLPipelineBufferDescriptor", &[("mutability", K::U, 0)]);
    rt::array_class("MTLPipelineBufferDescriptorArray", "MTLPipelineBufferDescriptor");

    // MTLRenderPipelineDescriptor
    let rpd = rt::bag_class("MTLRenderPipelineDescriptor", &[
        ("label", K::C, 0),
        ("vertexFunction", K::O, 0),
        ("fragmentFunction", K::O, 0),
        ("vertexDescriptor", K::Child("MTLVertexDescriptor"), 0),
        ("rasterSampleCount", K::U, 1),
        ("sampleCount", K::U, 1),
        ("alphaToCoverageEnabled", K::B, 0),
        ("alphaToOneEnabled", K::B, 0),
        ("rasterizationEnabled", K::B, 1),
        ("maxVertexAmplificationCount", K::U, 1),
        ("colorAttachments", K::Child("MTLRenderPipelineColorAttachmentDescriptorArray"), 0),
        ("depthAttachmentPixelFormat", K::U, 0),
        ("stencilAttachmentPixelFormat", K::U, 0),
        ("inputPrimitiveTopology", K::U, 0),
        ("tessellationPartitionMode", K::U, 0),
        ("maxTessellationFactor", K::U, 16),
        ("tessellationFactorScaleEnabled", K::B, 0),
        ("tessellationFactorFormat", K::U, 0),
        ("tessellationControlPointIndexType", K::U, 0),
        ("tessellationFactorStepFunction", K::U, 0),
        ("tessellationOutputWindingOrder", K::U, 0),
        ("vertexBuffers", K::Child("MTLPipelineBufferDescriptorArray"), 0),
        ("fragmentBuffers", K::Child("MTLPipelineBufferDescriptorArray"), 0),
        ("supportIndirectCommandBuffers", K::B, 0),
    ]);
    rt::m(rpd, "reset", vd_reset as *const (), "v@:");

    // MTLComputePipelineDescriptor
    rt::bag_class("MTLComputePipelineDescriptor", &[
        ("label", K::C, 0),
        ("computeFunction", K::O, 0),
        ("threadGroupSizeIsMultipleOfThreadExecutionWidth", K::B, 0),
        ("maxTotalThreadsPerThreadgroup", K::U, 0),
        ("buffers", K::Child("MTLPipelineBufferDescriptorArray"), 0),
        ("supportIndirectCommandBuffers", K::B, 0),
        ("maxCallStackDepth", K::U, 1),
    ]);

    // MTLRenderPassAttachmentDescriptor & Color/Depth/Stencil
    let rpa = rt::bag_class("MTLRenderPassColorAttachmentDescriptor", &[
        ("texture", K::O, 0),
        ("level", K::U, 0),
        ("slice", K::U, 0),
        ("depthPlane", K::U, 0),
        ("resolveTexture", K::O, 0),
        ("resolveLevel", K::U, 0),
        ("resolveSlice", K::U, 0),
        ("resolveDepthPlane", K::U, 0),
        ("loadAction", K::U, 0),
        ("storeAction", K::U, 1),
        ("storeActionOptions", K::U, 0),
    ]);
    rt::m(rpa, "clearColor", rpa_get_clear as *const (), "{MTLClearColor=dddd}@:");
    rt::m(rpa, "setClearColor:", rpa_set_clear as *const (), "v@:{MTLClearColor=dddd}");
    rt::array_class("MTLRenderPassColorAttachmentDescriptorArray", "MTLRenderPassColorAttachmentDescriptor");

    rt::bag_class("MTLRenderPassDepthAttachmentDescriptor", &[
        ("texture", K::O, 0),
        ("level", K::U, 0),
        ("slice", K::U, 0),
        ("depthPlane", K::U, 0),
        ("resolveTexture", K::O, 0),
        ("resolveLevel", K::U, 0),
        ("resolveSlice", K::U, 0),
        ("resolveDepthPlane", K::U, 0),
        ("loadAction", K::U, 2),
        ("storeAction", K::U, 0),
        ("storeActionOptions", K::U, 0),
        ("clearDepth", K::F64, 1.0f64.to_bits()),
        ("depthResolveFilter", K::U, 0),
    ]);
    rt::bag_class("MTLRenderPassStencilAttachmentDescriptor", &[
        ("texture", K::O, 0),
        ("level", K::U, 0),
        ("slice", K::U, 0),
        ("depthPlane", K::U, 0),
        ("resolveTexture", K::O, 0),
        ("resolveLevel", K::U, 0),
        ("resolveSlice", K::U, 0),
        ("resolveDepthPlane", K::U, 0),
        ("loadAction", K::U, 2),
        ("storeAction", K::U, 0),
        ("storeActionOptions", K::U, 0),
        ("clearStencil", K::U, 0),
        ("stencilResolveFilter", K::U, 0),
    ]);
    let rp = rt::bag_class("MTLRenderPassDescriptor", &[
        ("colorAttachments", K::Child("MTLRenderPassColorAttachmentDescriptorArray"), 0),
        ("depthAttachment", K::Child("MTLRenderPassDepthAttachmentDescriptor"), 0),
        ("stencilAttachment", K::Child("MTLRenderPassStencilAttachmentDescriptor"), 0),
        ("visibilityResultBuffer", K::O, 0),
        ("renderTargetArrayLength", K::U, 0),
        ("renderTargetWidth", K::U, 0),
        ("renderTargetHeight", K::U, 0),
        ("defaultRasterSampleCount", K::U, 1),
        ("imageblockSampleLength", K::U, 0),
        ("threadgroupMemoryLength", K::U, 0),
        ("tileWidth", K::U, 0),
        ("tileHeight", K::U, 0),
    ]);
    rt::cm(rp, "renderPassDescriptor", rp_new as *const (), "@@:");

    // MTLCompileOptions
    rt::bag_class("MTLCompileOptions", &[
        ("preprocessorMacros", K::C, 0),
        ("fastMathEnabled", K::B, 1),
        ("mathMode", K::U, 1),
        ("mathFloatingPointFunctions", K::U, 0),
        ("languageVersion", K::U, 0x30000),
        ("libraryType", K::U, 0),
        ("installName", K::C, 0),
        ("libraries", K::C, 0),
        ("preserveInvariance", K::B, 0),
        ("optimizationLevel", K::U, 0),
        ("allowReferencingUndefinedSymbols", K::B, 0),
        ("maxTotalThreadsPerThreadgroup", K::U, 0),
    ]);

    // MTLHeapDescriptor
    rt::bag_class("MTLHeapDescriptor", &[
        ("size", K::U, 0),
        ("storageMode", K::U, 2), // Private
        ("cpuCacheMode", K::U, 0),
        ("hazardTrackingMode", K::U, 0),
        ("resourceOptions", K::U, 0),
        ("type", K::U, 0),
        ("sparsePageSize", K::U, 0),
    ]);

    // MTLArgumentDescriptor
    let ad = rt::bag_class("MTLArgumentDescriptor", &[
        ("dataType", K::U, 0),
        ("index", K::U, 0),
        ("arrayLength", K::U, 0),
        ("access", K::U, 0),
        ("textureType", K::U, 2),
        ("constantBlockAlignment", K::U, 0),
    ]);
    rt::cm(ad, "argumentDescriptor", ad_new as *const (), "@@:");

    // Other descriptors
    rt::bag_class("MTLCommandQueueDescriptor", &[("maxCommandBufferCount", K::U, 64), ("logState", K::O, 0)]);
    rt::bag_class("MTLCommandBufferDescriptor", &[("retainedReferences", K::B, 1), ("errorOptions", K::U, 0)]);
    rt::bag_class("MTLComputePassDescriptor", &[("dispatchType", K::U, 0)]);
    rt::bag_class("MTLBlitPassDescriptor", &[]);
    rt::bag_class("MTLResidencySetDescriptor", &[("label", K::C, 0), ("initialCapacity", K::U, 0)]);
    rt::bag_class("MTLCaptureDescriptor", &[("captureObject", K::O, 0), ("destination", K::U, 0), ("outputURL", K::C, 0)]);
    let cm = rt::bag_class("MTLCaptureManager", &[("isCapturing", K::B, 0), ("defaultCaptureScope", K::O, 0)]);
    rt::cm(cm, "sharedCaptureManager", cm_shared as *const (), "@@:");
    rt::m(cm, "supportsDestination:", ret_no as *const (), "B@:q");
    rt::bag_class("MTLCounterSampleBufferDescriptor", &[("counterSet", K::O, 0), ("label", K::C, 0), ("storageMode", K::U, 0), ("sampleCount", K::U, 0)]);
    rt::bag_class("MTLIndirectCommandBufferDescriptor", &[("commandTypes", K::U, 0), ("inheritBuffers", K::B, 1), ("inheritPipelineState", K::B, 0), ("maxVertexBufferBindCount", K::U, 0), ("maxFragmentBufferBindCount", K::U, 0), ("maxKernelBufferBindCount", K::U, 0)]);
    rt::bag_class("MTLLogStateDescriptor", &[("level", K::U, 0), ("bufferSize", K::U, 1024)]);
    let arch = rt::class("MTLArchitecture");
    rt::m(arch, "name", arch_name as *const (), "@@:");
}

unsafe extern "C" fn td_2d(_: u64, _: u64, fmt: u64, w: u64, h: u64, mip: u8) -> u64 {
    let id = rt::fresh("MTLTextureDescriptor");
    rt::set_raw(id, "textureType", 2);
    rt::set_raw(id, "pixelFormat", fmt);
    rt::set_raw(id, "width", w.max(1));
    rt::set_raw(id, "height", h.max(1));
    rt::set_raw(id, "depth", 1);
    let mips = if mip != 0 { (w.max(h).max(1) as f64).log2().floor() as u64 + 1 } else { 1 };
    rt::set_raw(id, "mipmapLevelCount", mips);
    rt::autorelease(id)
}
unsafe extern "C" fn td_cube(_: u64, _: u64, fmt: u64, sz: u64, mip: u8) -> u64 {
    let id = rt::fresh("MTLTextureDescriptor");
    rt::set_raw(id, "textureType", 5);
    rt::set_raw(id, "pixelFormat", fmt);
    rt::set_raw(id, "width", sz.max(1));
    rt::set_raw(id, "height", sz.max(1));
    rt::set_raw(id, "depth", 1);
    let mips = if mip != 0 { (sz.max(1) as f64).log2().floor() as u64 + 1 } else { 1 };
    rt::set_raw(id, "mipmapLevelCount", mips);
    rt::autorelease(id)
}
unsafe extern "C" fn td_buf(_: u64, _: u64, fmt: u64, w: u64, opts: u64, usage: u64) -> u64 {
    let id = rt::fresh("MTLTextureDescriptor");
    rt::set_raw(id, "textureType", 9);
    rt::set_raw(id, "pixelFormat", fmt);
    rt::set_raw(id, "width", w.max(1));
    rt::set_raw(id, "resourceOptions", opts);
    rt::set_raw(id, "usage", usage);
    rt::autorelease(id)
}
unsafe extern "C" fn vd_new(_: u64, _: u64) -> u64 { rt::autorelease(rt::fresh("MTLVertexDescriptor")) }
unsafe extern "C" fn vd_reset(_: u64, _: u64) {}
unsafe extern "C" fn rp_new(_: u64, _: u64) -> u64 { rt::autorelease(rt::fresh("MTLRenderPassDescriptor")) }
unsafe extern "C" fn ad_new(_: u64, _: u64) -> u64 { rt::autorelease(rt::fresh("MTLArgumentDescriptor")) }
unsafe extern "C" fn rpa_get_clear(this: u64, _: u64) -> MtlClearColor { get_clear_color(this, 0) }
unsafe extern "C" fn rpa_set_clear(this: u64, _: u64, c: MtlClearColor) {
    rt::set_raw(this, "clearColor_set", 1);
    rt::set_raw(this, "clearColor_r", c.r.to_bits());
    rt::set_raw(this, "clearColor_g", c.g.to_bits());
    rt::set_raw(this, "clearColor_b", c.b.to_bits());
    rt::set_raw(this, "clearColor_a", c.a.to_bits());
}
unsafe extern "C" fn cm_shared(_: u64, _: u64) -> u64 {
    static S: OnceLock<u64> = OnceLock::new();
    *S.get_or_init(|| rt::fresh("MTLCaptureManager"))
}
unsafe extern "C" fn ret_no(_: u64, _: u64, _: i64) -> u8 { 0 }
unsafe extern "C" fn arch_name(_: u64, _: u64) -> u64 {
    let n = vk::gpu().map(|g| format!("vulkan_{}", g.caps.driver_name)).unwrap_or_else(|| "vulkan".into());
    rt::nsstr(&n)
}

// ---- MTLDevice ----

fn reg_device() {
    let c = rt::class("MTLDevice");
    // Identity & properties
    rt::m(c, "name", dev_name as *const (), "@@:");
    rt::m(c, "registryID", dev_registry as *const (), "Q@:");
    rt::m(c, "architecture", dev_arch as *const (), "@@:");
    rt::m(c, "hasUnifiedMemory", dev_unified as *const (), "B@:");
    rt::m(c, "isLowPower", dev_low_power as *const (), "B@:");
    rt::m(c, "isHeadless", dev_headless as *const (), "B@:");
    rt::m(c, "isRemovable", dev_false as *const (), "B@:");
    rt::m(c, "location", dev_location as *const (), "Q@:");
    rt::m(c, "locationNumber", dev_zero as *const (), "Q@:");
    rt::m(c, "peerGroupID", dev_zero as *const (), "Q@:");
    rt::m(c, "peerIndex", dev_zero32 as *const (), "I@:");
    rt::m(c, "peerCount", dev_zero32 as *const (), "I@:");
    rt::m(c, "maxTransferRate", dev_transfer_rate as *const (), "Q@:");

    // Memory & limits
    rt::m(c, "recommendedMaxWorkingSetSize", dev_working_set as *const (), "Q@:");
    rt::m(c, "currentAllocatedSize", dev_cur_alloc as *const (), "Q@:");
    rt::m(c, "maxBufferLength", dev_max_buf as *const (), "Q@:");
    rt::m(c, "maxThreadgroupMemoryLength", dev_max_tg_mem as *const (), "Q@:");
    rt::m(c, "maxThreadsPerThreadgroup", dev_max_threads_tg as *const (), "{MTLSize=QQQ}@:");
    rt::m(c, "maxArgumentBufferSamplerCount", dev_max_arg_samplers as *const (), "Q@:");
    rt::m(c, "sparseTileSizeInBytes", dev_sparse_tile as *const (), "Q@:");
    rt::m(c, "sparseTileSizeWithTextureType:pixelFormat:sampleCount:", dev_sparse_tile_size as *const (), "{MTLSize=QQQ}@:QQQ");

    // Feature support & queries
    rt::m(c, "supportsFamily:", dev_supports_family as *const (), "B@:q");
    rt::m(c, "supportsFeatureSet:", dev_supports_feature_set as *const (), "B@:Q");
    rt::m(c, "supportsTextureSampleCount:", dev_supports_samples as *const (), "B@:Q");
    rt::m(c, "minimumLinearTextureAlignmentForPixelFormat:", dev_min_lin_align as *const (), "Q@:Q");
    rt::m(c, "minimumTextureBufferAlignmentForPixelFormat:", dev_min_tbuf_align as *const (), "Q@:Q");
    rt::m(c, "supports32BitFloatFiltering", dev_true as *const (), "B@:");
    rt::m(c, "supports32BitMSAA", dev_true as *const (), "B@:");
    rt::m(c, "supportsQueryTextureLOD", dev_true as *const (), "B@:");
    rt::m(c, "supportsBCTextureCompression", dev_supports_bc as *const (), "B@:");
    rt::m(c, "supportsPullModelInterpolation", dev_true as *const (), "B@:");
    rt::m(c, "supportsShaderBarycentricCoordinates", dev_supports_bary as *const (), "B@:");
    rt::m(c, "areBarycentricCoordsSupported", dev_supports_bary as *const (), "B@:");
    rt::m(c, "areRasterOrderGroupsSupported", dev_supports_rog as *const (), "B@:");
    rt::m(c, "areProgrammableSamplePositionsSupported", dev_false as *const (), "B@:");
    rt::m(c, "supportsFunctionPointers", dev_false as *const (), "B@:");
    rt::m(c, "supportsFunctionPointersFromRender", dev_false as *const (), "B@:");
    rt::m(c, "supportsDynamicLibraries", dev_false as *const (), "B@:");
    rt::m(c, "supportsRenderDynamicLibraries", dev_false as *const (), "B@:");
    rt::m(c, "supportsRaytracing", dev_supports_rt as *const (), "B@:");
    rt::m(c, "supportsRaytracingFromRender", dev_supports_rt as *const (), "B@:");
    rt::m(c, "supportsPrimitiveMotionBlur", dev_false as *const (), "B@:");
    rt::m(c, "supportsCounterSampling:", dev_false1 as *const (), "B@:Q");
    rt::m(c, "counterSets", dev_empty_arr as *const (), "@@:");
    rt::m(c, "argumentBuffersSupport", dev_arg_buf_tier as *const (), "Q@:");
    rt::m(c, "readWriteTextureSupport", dev_rw_tex_tier as *const (), "Q@:");
    rt::m(c, "isDepth24Stencil8PixelFormatSupported", dev_d24s8 as *const (), "B@:");
    rt::m(c, "supportsVertexAmplificationCount:", dev_vamp as *const (), "B@:Q");
    rt::m(c, "getDefaultSamplePositions:count:", dev_default_samples as *const (), "v@:^{MTLSamplePosition=ff}Q");
    rt::m(c, "sampleTimestamps:gpuTimestamp:", dev_sample_ts as *const (), "v@:^Q^Q");

    // Heaps & residency
    rt::m(c, "heapBufferSizeAndAlignWithLength:options:", dev_heap_buf_sa as *const (), "{MTLSizeAndAlign=QQ}@:QQ");
    rt::m(c, "heapTextureSizeAndAlignWithDescriptor:", dev_heap_tex_sa as *const (), "{MTLSizeAndAlign=QQ}@:@");
    rt::m(c, "newHeapWithDescriptor:", dev_new_heap as *const (), "@@:@");
    rt::m(c, "newResidencySetWithDescriptor:error:", dev_new_residency as *const (), "@@:@@");

    // Queues & resources
    rt::m(c, "newCommandQueue", dev_new_queue as *const (), "@@:");
    rt::m(c, "newCommandQueueWithMaxCommandBufferCount:", dev_new_queue1 as *const (), "@@:Q");
    rt::m(c, "newCommandQueueWithDescriptor:", dev_new_queue1 as *const (), "@@:@");
    rt::m(c, "newBufferWithLength:options:", dev_new_buf_len as *const (), "@@:QQ");
    rt::m(c, "newBufferWithBytes:length:options:", dev_new_buf_bytes as *const (), "@@:^vQQ");
    rt::m(c, "newBufferWithBytesNoCopy:length:options:deallocator:", dev_new_buf_nocopy as *const (), "@@:^vQQ@?");
    rt::m(c, "newTextureWithDescriptor:", dev_new_tex as *const (), "@@:@");
    rt::m(c, "newTextureWithDescriptor:iosurface:plane:", dev_new_tex_iosurface as *const (), "@@:@^{__IOSurface=}Q");
    rt::m(c, "newSharedTextureWithDescriptor:", dev_new_tex as *const (), "@@:@");
    rt::m(c, "newSamplerStateWithDescriptor:", dev_new_sampler as *const (), "@@:@");
    rt::m(c, "newDepthStencilStateWithDescriptor:", dev_new_ds as *const (), "@@:@");
    rt::m(c, "newArgumentEncoderWithArguments:", dev_new_arg_enc as *const (), "@@:@");

    // Libraries & shaders
    rt::m(c, "shouldMaximizeConcurrentCompilation", dev_max_conc_comp as *const (), "B@:");
    rt::m(c, "setShouldMaximizeConcurrentCompilation:", dev_set_max_conc_comp as *const (), "v@:B");
    rt::m(c, "maximumConcurrentCompilationTaskCount", dev_max_conc_tasks as *const (), "Q@:");
    rt::m(c, "newDefaultLibrary", dev_default_lib as *const (), "@@:");
    rt::m(c, "newDefaultLibraryWithBundle:error:", dev_default_lib_bundle as *const (), "@@:@@");
    rt::m(c, "newLibraryWithFile:error:", dev_lib_file as *const (), "@@:@@");
    rt::m(c, "newLibraryWithURL:error:", dev_lib_url as *const (), "@@:@@");
    rt::m(c, "newLibraryWithData:error:", dev_lib_data as *const (), "@@:@@");
    rt::m(c, "newLibraryWithSource:options:error:", dev_lib_source as *const (), "@@:@@@");
    rt::m(c, "newLibraryWithSource:options:completionHandler:", dev_lib_source_async as *const (), "v@:@@@?");

    // Pipelines (sync & async)
    rt::m(c, "newComputePipelineStateWithFunction:error:", dev_cps_fn as *const (), "@@:@@");
    rt::m(c, "newComputePipelineStateWithFunction:options:reflection:error:", dev_cps_fn_refl as *const (), "@@:@Q^@^@");
    rt::m(c, "newComputePipelineStateWithDescriptor:options:reflection:error:", dev_cps_desc as *const (), "@@:@Q^@^@");
    rt::m(c, "newComputePipelineStateWithFunction:completionHandler:", dev_cps_fn_async as *const (), "v@:@@?");
    rt::m(c, "newComputePipelineStateWithFunction:options:completionHandler:", dev_cps_fn_opt_async as *const (), "v@:@Q@?");
    rt::m(c, "newComputePipelineStateWithDescriptor:options:completionHandler:", dev_cps_desc_async as *const (), "v@:@Q@?");
    rt::m(c, "newRenderPipelineStateWithDescriptor:error:", dev_rps_desc as *const (), "@@:@@");
    rt::m(c, "newRenderPipelineStateWithDescriptor:options:reflection:error:", dev_rps_desc_refl as *const (), "@@:@Q^@^@");
    rt::m(c, "newRenderPipelineStateWithDescriptor:completionHandler:", dev_rps_desc_async as *const (), "v@:@@?");
    rt::m(c, "newRenderPipelineStateWithDescriptor:options:completionHandler:", dev_rps_desc_opt_async as *const (), "v@:@Q@?");

    // Sync
    rt::m(c, "newFence", dev_new_fence as *const (), "@@:");
    rt::m(c, "newEvent", dev_new_event as *const (), "@@:");
    rt::m(c, "newSharedEvent", dev_new_shared_event as *const (), "@@:");
    rt::m(c, "newSharedEventWithHandle:", dev_new_shared_event_h as *const (), "@@:@");
}

pub fn system_device() -> u64 {
    super::ensure();
    *SYSTEM_DEV.get_or_init(|| rt::fresh("MTLDevice"))
}

pub unsafe extern "C" fn ret_dev(_: u64, _: u64) -> u64 {
    system_device()
}

unsafe extern "C" fn dev_max_conc_comp(_: u64, _: u64) -> u8 {
    DEV_MAX_CONC_COMP.load(std::sync::atomic::Ordering::Relaxed) as u8
}
extern "C" fn dev_set_max_conc_comp(_: u64, _: u64, v: u8) {
    DEV_MAX_CONC_COMP.store(v != 0, std::sync::atomic::Ordering::Relaxed);
}
extern "C" fn dev_max_conc_tasks(_: u64, _: u64) -> u64 {
    std::thread::available_parallelism().map(|n| n.get() as u64).unwrap_or(4)
}
static DEV_MAX_CONC_COMP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

extern "C" fn dev_name(_: u64, _: u64) -> u64 {
    let n = vk::info().map(|i| i.name.clone()).unwrap_or_else(|| "Obuntu Vulkan".into());
    rt::nsstr(&n)
}
/// Stable IOKit registry entry ID matching `iokit` `IOAccelerator`.
pub const GPU_REGISTRY_ID: u64 = 6;

unsafe extern "C" fn dev_registry(_: u64, _: u64) -> u64 {
    GPU_REGISTRY_ID
}
unsafe extern "C" fn dev_arch(_: u64, _: u64) -> u64 {
    rt::autorelease(rt::fresh("MTLArchitecture"))
}
unsafe extern "C" fn dev_unified(_: u64, _: u64) -> u8 {
    u8::from(!vk::info().map(|i| i.discrete).unwrap_or(true))
}
unsafe extern "C" fn dev_low_power(_: u64, _: u64) -> u8 {
    u8::from(!vk::info().map(|i| i.discrete).unwrap_or(true))
}
unsafe extern "C" fn dev_headless(_: u64, _: u64) -> u8 { 0 }
unsafe extern "C" fn dev_true(_: u64, _: u64) -> u8 { 1 }
unsafe extern "C" fn dev_false(_: u64, _: u64) -> u8 { 0 }
unsafe extern "C" fn dev_false1(_: u64, _: u64, _: u64) -> u8 { 0 }
unsafe extern "C" fn dev_zero(_: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn dev_zero32(_: u64, _: u64) -> u32 { 0 }
unsafe extern "C" fn dev_location(_: u64, _: u64) -> u64 {
    // MTLDeviceLocationBuiltIn=0, Slot=1
    if vk::info().map(|i| i.discrete).unwrap_or(false) { 1 } else { 0 }
}
unsafe extern "C" fn dev_transfer_rate(_: u64, _: u64) -> u64 {
    if vk::info().map(|i| i.discrete).unwrap_or(false) { 16_000_000_000 } else { 0 }
}
unsafe extern "C" fn dev_working_set(_: u64, _: u64) -> u64 {
    let Some(g) = vk::gpu() else { return 2u64 << 30 };
    let heaps = g.heaps_now();
    let vram: u64 = heaps.iter().filter(|h| h.device_local).map(|h| h.budget.min(h.size)).sum();
    if vram > 0 { vram } else { heaps.iter().map(|h| h.size).max().unwrap_or(2u64 << 30) }
}
unsafe extern "C" fn dev_cur_alloc(_: u64, _: u64) -> u64 {
    gpu::allocated_bytes()
}
unsafe extern "C" fn dev_max_buf(_: u64, _: u64) -> u64 {
    let Some(g) = vk::gpu() else { return 1u64 << 30 };
    let vram: u64 = g.caps.heaps.iter().filter(|h| h.device_local).map(|h| h.size).sum();
    let cap = g.caps.max_buffer_size.min(g.caps.max_alloc);
    if vram > 0 { cap.min(vram) } else { cap.min(4u64 << 30) }.max(256 << 20)
}
unsafe extern "C" fn dev_max_tg_mem(_: u64, _: u64) -> u64 {
    vk::gpu().map(|g| g.caps.lim32(vk::lim::SHARED_MEMORY) as u64).unwrap_or(32768)
}
unsafe extern "C" fn dev_max_threads_tg(_: u64, _: u64) -> MtlSize {
    let Some(g) = vk::gpu() else { return MtlSize { w: 1024, h: 1024, d: 64 } };
    let x = g.caps.lim32(vk::lim::WORKGROUP_SIZE) as u64;
    let y = g.caps.lim32(vk::lim::WORKGROUP_SIZE + 4) as u64;
    let z = g.caps.lim32(vk::lim::WORKGROUP_SIZE + 8) as u64;
    MtlSize { w: x.max(256), h: y.max(256), d: z.max(64) }
}
unsafe extern "C" fn dev_max_arg_samplers(_: u64, _: u64) -> u64 {
    vk::gpu().map(|g| g.caps.uab_samplers.min(4000).max(16) as u64).unwrap_or(16)
}
unsafe extern "C" fn dev_sparse_tile(_: u64, _: u64) -> u64 { 65536 }
unsafe extern "C" fn dev_sparse_tile_size(_: u64, _: u64, _: u64, _: u64, _: u64) -> MtlSize {
    MtlSize { w: 128, h: 128, d: 1 }
}
unsafe extern "C" fn dev_supports_family(_: u64, _: u64, fam: i64) -> u8 {
    let Some(g) = vk::gpu() else { return u8::from(matches!(fam, 2001 | 2002 | 3001 | 3002)) };
    let ok = match fam {
        // MTLGPUFamilyMac1 (2001), Mac2 (2002)
        2001 | 2002 => true,
        // MTLGPUFamilyCommon1..3 (3001..3003)
        3001 | 3002 | 3003 => true,
        // MTLGPUFamilyMetal3 (5001)
        5001 => g.caps.bda && g.caps.desc_indexing && g.caps.dynamic_rendering,
        // Apple-silicon TBDR families (1001..1009): not Apple silicon GPU
        1001..=1009 => false,
        _ => false,
    };
    u8::from(ok)
}
unsafe extern "C" fn dev_supports_feature_set(_: u64, _: u64, fs: u64) -> u8 {
    // macOS GPUFamily1 v1..v4 (10000..10004), GPUFamily2 v1 (10005)
    u8::from((10000..=10005).contains(&fs))
}
unsafe extern "C" fn dev_supports_samples(_: u64, _: u64, count: u64) -> u8 {
    if count == 0 || !count.is_power_of_two() || count > 64 {
        return 0;
    }
    let Some(g) = vk::gpu() else { return u8::from(count <= 4) };
    let mask = g.caps.lim32(vk::lim::COLOR_SAMPLES) & g.caps.lim32(vk::lim::DEPTH_SAMPLES);
    u8::from((mask & (count as u32)) != 0)
}
unsafe extern "C" fn dev_min_lin_align(_: u64, _: u64, mtl_fmt: u64) -> u64 {
    let base = vk::gpu().map(|g| g.caps.lim64(vk::lim::COPY_ROW_PITCH_ALIGN)).unwrap_or(16).max(16);
    let bpp = fmt::by_mtl(mtl_fmt).map(|p| p.bytes as u64).unwrap_or(4);
    base.max(bpp)
}
unsafe extern "C" fn dev_min_tbuf_align(_: u64, _: u64, mtl_fmt: u64) -> u64 {
    let base = vk::gpu().map(|g| g.caps.lim64(vk::lim::MIN_TEXEL_BUFFER_ALIGN)).unwrap_or(16).max(16);
    let bpp = fmt::by_mtl(mtl_fmt).map(|p| p.bytes as u64).unwrap_or(4);
    base.max(bpp)
}
unsafe extern "C" fn dev_supports_bc(_: u64, _: u64) -> u8 {
    u8::from(vk::gpu().map(|g| g.caps.bc).unwrap_or(false))
}
unsafe extern "C" fn dev_supports_bary(_: u64, _: u64) -> u8 {
    u8::from(vk::gpu().map(|g| g.caps.barycentric).unwrap_or(false))
}
unsafe extern "C" fn dev_supports_rog(_: u64, _: u64) -> u8 {
    u8::from(vk::gpu().map(|g| g.caps.interlock).unwrap_or(false))
}
unsafe extern "C" fn dev_supports_rt(_: u64, _: u64) -> u8 {
    u8::from(vk::gpu().map(|g| g.caps.ray_tracing).unwrap_or(false))
}
unsafe extern "C" fn dev_empty_arr(_: u64, _: u64) -> u64 {
    rt::ns_array(&[])
}
unsafe extern "C" fn dev_arg_buf_tier(_: u64, _: u64) -> u64 {
    // MTLArgumentBuffersTier2 = 1 when BDA + descriptor indexing are supported.
    if vk::gpu().map(|g| g.caps.bda && g.caps.desc_indexing).unwrap_or(false) { 1 } else { 0 }
}
unsafe extern "C" fn dev_rw_tex_tier(_: u64, _: u64) -> u64 {
    // MTLReadWriteTextureTier2 = 2 when read/write without format is supported.
    if vk::gpu().map(|g| g.caps.read_without_format && g.caps.write_without_format).unwrap_or(false) { 2 } else { 1 }
}
unsafe extern "C" fn dev_d24s8(_: u64, _: u64) -> u8 {
    if vk::gpu().is_none() { return 1; }
    // VkFormat::D24_UNORM_S8_UINT = 129; DEPTH_STENCIL_ATTACHMENT_BIT = 0x200
    u8::from((gpu::format_features(129) & 0x200) != 0)
}
unsafe extern "C" fn dev_vamp(_: u64, _: u64, count: u64) -> u8 {
    u8::from(count <= 1)
}
unsafe extern "C" fn dev_default_samples(_: u64, _: u64, out: *mut MtlSamplePosition, count: u64) {
    if out.is_null() { return; }
    let pts: &[(f32, f32)] = match count {
        1 => &[(0.5, 0.5)],
        2 => &[(0.25, 0.25), (0.75, 0.75)],
        4 => &[(0.375, 0.125), (0.875, 0.375), (0.125, 0.625), (0.625, 0.875)],
        _ => &[(0.5, 0.5)],
    };
    for i in 0..(count as usize) {
        let (x, y) = pts[i % pts.len()];
        unsafe { *out.add(i) = MtlSamplePosition { x, y } };
    }
}
unsafe extern "C" fn dev_sample_ts(_: u64, _: u64, cpu: *mut u64, gpu_ts: *mut u64) {
    let t = gpu::now_ns();
    if !cpu.is_null() { unsafe { *cpu = t } };
    if !gpu_ts.is_null() { unsafe { *gpu_ts = t } };
}

unsafe extern "C" fn dev_heap_buf_sa(_: u64, _: u64, len: u64, _opts: u64) -> MtlSizeAndAlign {
    let align = 256u64;
    let size = ((len.max(1) + align - 1) / align) * align;
    MtlSizeAndAlign { size, align }
}
unsafe extern "C" fn dev_heap_tex_sa(_: u64, _: u64, desc: u64) -> MtlSizeAndAlign {
    let w = rt::u(desc, "width").max(1);
    let h = rt::u(desc, "height").max(1);
    let d = rt::u(desc, "depth").max(1);
    let layers = rt::u(desc, "arrayLength").max(1);
    let pf = fmt::by_mtl(rt::u(desc, "pixelFormat")).unwrap_or(&fmt::TABLE[0]);
    let raw = pf.row_bytes(w as u32) * pf.rows(h as u32) as u64 * d * layers;
    let align = 4096u64;
    let size = ((raw.max(align) + align - 1) / align) * align;
    MtlSizeAndAlign { size, align }
}

unsafe extern "C" fn dev_new_queue(_: u64, _: u64) -> u64 { cmd::make_queue() }
unsafe extern "C" fn dev_new_queue1(_: u64, _: u64, _: u64) -> u64 { cmd::make_queue() }

// ---- Buffers ----

fn place_from_options(opts: u64) -> (Place, u64, u64, u64) {
    let cpu_cache = opts & 0xf;
    let storage = (opts >> 4) & 0xf;
    let hazard = (opts >> 8) & 0x3;
    let place = match storage {
        2 | 3 => Place::Device, // Private / Memoryless
        1 => Place::Upload,     // Managed
        _ => if cpu_cache == 1 { Place::Upload } else { Place::Shared },
    };
    (place, storage, cpu_cache, hazard)
}

fn create_buffer_obj(len: usize, src: *const u8, opts: u64, ext_ptr: *mut u8, dealloc: Option<Block>) -> u64 {
    let len = len.max(1);
    let (place, storage_mode, cpu_cache_mode, hazard_mode) = place_from_options(opts);
    // Keep Shared/Managed buffers host-visible; even Private buffers fall back to GPU Device memory.
    let alloc_place = if !src.is_null() && place == Place::Device { Place::Upload } else { place };
    let (vbuf, buffer, addr, ptr, cpu_fallback) = if vk::gpu().is_some() {
        match gpu::buffer(len as u64, alloc_place) {
            Ok(b) => {
                let bh = b.buffer;
                let ba = b.addr;
                let bp = b.ptr();
                if !src.is_null() && !bp.is_null() {
                    unsafe { std::ptr::copy_nonoverlapping(src, bp, len) };
                }
                (Some(b), bh, ba, bp, None)
            }
            Err(_) => {
                let mut v = vec![0u8; len];
                if !src.is_null() { unsafe { std::ptr::copy_nonoverlapping(src, v.as_mut_ptr(), len) }; }
                let p = v.as_mut_ptr();
                (None, 0, p as u64, p, Some(v))
            }
        }
    } else {
        let mut v = vec![0u8; len];
        if !src.is_null() { unsafe { std::ptr::copy_nonoverlapping(src, v.as_mut_ptr(), len) }; }
        let p = v.as_mut_ptr();
        (None, 0, p as u64, p, Some(v))
    };
    let id = rt::fresh("MTLBuffer");
    rt::put(id, BufferState {
        vbuf,
        heap_buf: None,
        buffer,
        addr,
        ptr: if !ext_ptr.is_null() && ptr.is_null() { ext_ptr } else { ptr },
        len,
        cpu_fallback,
        storage_mode,
        cpu_cache_mode,
        hazard_mode,
        heap: 0,
        heap_offset: 0,
        dealloc_block: dealloc,
        ext_ptr,
        label: Mutex::new(0),
    });
    id
}

unsafe extern "C" fn dev_new_buf_len(_: u64, _: u64, len: u64, opts: u64) -> u64 {
    create_buffer_obj(len as usize, std::ptr::null(), opts, std::ptr::null_mut(), None)
}
unsafe extern "C" fn dev_new_buf_bytes(_: u64, _: u64, bytes: *const u8, len: u64, opts: u64) -> u64 {
    create_buffer_obj(len as usize, bytes, opts, std::ptr::null_mut(), None)
}
unsafe extern "C" fn dev_new_buf_nocopy(_: u64, _: u64, ptr: *mut u8, len: u64, opts: u64, dealloc: u64) -> u64 {
    create_buffer_obj(len as usize, ptr as *const u8, opts, ptr, Block::new(dealloc))
}

fn reg_buffer() {
    let c = rt::class("MTLBuffer");
    rt::m(c, "device", ret_dev as *const (), "@@:");
    rt::m(c, "label", buf_label as *const (), "@@:");
    rt::m(c, "setLabel:", buf_set_label as *const (), "v@:@");
    rt::m(c, "length", buf_len as *const (), "Q@:");
    rt::m(c, "contents", buf_contents as *const (), "^v@:");
    rt::m(c, "gpuAddress", buf_addr as *const (), "Q@:");
    rt::m(c, "storageMode", buf_storage as *const (), "Q@:");
    rt::m(c, "cpuCacheMode", buf_cache as *const (), "Q@:");
    rt::m(c, "hazardTrackingMode", buf_hazard as *const (), "Q@:");
    rt::m(c, "resourceOptions", buf_res_opts as *const (), "Q@:");
    rt::m(c, "allocatedSize", buf_len as *const (), "Q@:");
    rt::m(c, "heap", buf_heap as *const (), "@@:");
    rt::m(c, "heapOffset", buf_heap_off as *const (), "Q@:");
    rt::m(c, "didModifyRange:", buf_did_modify as *const (), "v@:{_NSRange=QQ}");
    rt::m(c, "setPurgeableState:", buf_purge as *const (), "Q@:Q");
    rt::m(c, "addDebugMarker:range:", buf_noop2 as *const (), "v@:@{_NSRange=QQ}");
    rt::m(c, "removeAllDebugMarkers", buf_noop0 as *const (), "v@:");
    rt::m(c, "newTextureWithDescriptor:offset:bytesPerRow:", buf_new_tex as *const (), "@@:@QQ");
}

unsafe extern "C" fn buf_label(this: u64, _: u64) -> u64 { rt::get::<BufferState>(this).map(|b| *lock(&b.label)).unwrap_or(0) }
unsafe extern "C" fn buf_set_label(this: u64, _: u64, l: u64) {
    if let Some(b) = rt::get::<BufferState>(this) {
        let mut g = lock(&b.label);
        let old = *g;
        *g = rt::copy_obj(l);
        rt::release(old);
    }
}
unsafe extern "C" fn buf_len(this: u64, _: u64) -> u64 { rt::get::<BufferState>(this).map(|b| b.len as u64).unwrap_or(0) }
unsafe extern "C" fn buf_contents(this: u64, _: u64) -> u64 { rt::get::<BufferState>(this).map(|b| b.ptr as u64).unwrap_or(0) }
unsafe extern "C" fn buf_addr(this: u64, _: u64) -> u64 { rt::get::<BufferState>(this).map(|b| b.addr).unwrap_or(0) }
unsafe extern "C" fn buf_storage(this: u64, _: u64) -> u64 { rt::get::<BufferState>(this).map(|b| b.storage_mode).unwrap_or(0) }
unsafe extern "C" fn buf_cache(this: u64, _: u64) -> u64 { rt::get::<BufferState>(this).map(|b| b.cpu_cache_mode).unwrap_or(0) }
unsafe extern "C" fn buf_hazard(this: u64, _: u64) -> u64 { rt::get::<BufferState>(this).map(|b| b.hazard_mode).unwrap_or(0) }
unsafe extern "C" fn buf_res_opts(this: u64, _: u64) -> u64 {
    rt::get::<BufferState>(this).map(|b| b.cpu_cache_mode | (b.storage_mode << 4) | (b.hazard_mode << 8)).unwrap_or(0)
}
unsafe extern "C" fn buf_heap(this: u64, _: u64) -> u64 { rt::get::<BufferState>(this).map(|b| b.heap).unwrap_or(0) }
unsafe extern "C" fn buf_heap_off(this: u64, _: u64) -> u64 { rt::get::<BufferState>(this).map(|b| b.heap_offset).unwrap_or(0) }
unsafe extern "C" fn buf_did_modify(_: u64, _: u64, _rng: cmd::NsRange) {}
unsafe extern "C" fn buf_purge(_: u64, _: u64, state: u64) -> u64 { if state <= 1 { 2 } else { state } }
unsafe extern "C" fn buf_noop0(_: u64, _: u64) {}
unsafe extern "C" fn buf_noop2(_: u64, _: u64, _: u64, _: cmd::NsRange) {}
unsafe extern "C" fn buf_new_tex(this: u64, _: u64, desc: u64, off: u64, bpr: u64) -> u64 {
    let id = create_texture_from_desc(desc, 0, 0, None);
    if let (Some(bs), Some(ts)) = (rt::get::<BufferState>(this), rt::get::<TextureState>(id)) {
        if !bs.ptr.is_null() && (off as usize) < bs.len {
            let r = MtlRegion { origin: MtlOrigin::default(), size: MtlSize { w: ts.width as u64, h: ts.height as u64, d: ts.depth as u64 } };
            let avail = bs.len.saturating_sub(off as usize);
            ts.upload_region_bounded(r, 0, 0, unsafe { bs.ptr.add(off as usize) }, bpr, 0, Some(avail));
        }
    }
    id
}

// ---- Textures ----

fn vk_image_and_view_type(tex_type: u64) -> (u32, u32, u32, u32) {
    // returns (VkImageType, VkImageViewType, flags, layer_mult)
    match tex_type {
        0 => (0, 0, 0, 1), // 1D
        1 => (0, 4, 0, 1), // 1DArray
        2 | 4 => (1, 1, 0, 1), // 2D / 2DMS
        3 | 8 => (1, 5, 0, 1), // 2DArray / 2DMSArray
        5 => (1, 3, 0x10, 6),  // Cube (VK_IMAGE_CREATE_CUBE_COMPATIBLE_BIT = 0x10)
        6 => (1, 6, 0x10, 6),  // CubeArray
        7 => (2, 2, 0, 1),     // 3D
        _ => (1, 1, 0, 1),
    }
}

fn create_texture_from_desc(desc: u64, iosurface: u64, plane: usize, heap: Option<Arc<HeapState>>) -> u64 {
    let tex_type = rt::u(desc, "textureType");
    let mtl_fmt = rt::u(desc, "pixelFormat");
    let pf = fmt::by_mtl(mtl_fmt).unwrap_or_else(|| fmt::by_mtl(70).unwrap());
    let w = (rt::u(desc, "width") as u32).max(1);
    let h = (rt::u(desc, "height") as u32).max(1);
    let d = (rt::u(desc, "depth") as u32).max(1);
    let mips = (rt::u(desc, "mipmapLevelCount") as u32).max(1);
    let samples = (rt::u(desc, "sampleCount") as u32).max(1);
    let (img_ty, view_ty, mut flags, layer_mult) = vk_image_and_view_type(tex_type);
    let layers = (rt::u(desc, "arrayLength") as u32).max(1) * layer_mult;
    let usage = rt::u(desc, "usage");
    let storage_mode = rt::u(desc, "storageMode");
    flags |= 0x8; // VK_IMAGE_CREATE_MUTABLE_FORMAT_BIT for texture views

    let (image, alloc, heap_alloc, view_sampled, view_storage, sampled_slot, storage_slot) = if vk::gpu().is_some() {
        let feats = gpu::format_features(pf.vk);
        // Transfer src/dst (0x3) + sampled (0x4)
        let mut vk_usage = 0x1 | 0x2 | 0x4;
        let can_storage = (feats & 0x2) != 0 && !pf.is_depth() && !pf.compressed() && samples == 1;
        if can_storage {
            vk_usage |= 0x8; // STORAGE_BIT
        }
        if pf.is_depth() || pf.has_stencil() {
            if (feats & 0x200) != 0 {
                vk_usage |= 0x20; // DEPTH_STENCIL_ATTACHMENT_BIT
            }
        } else if (feats & 0x80) != 0 && !pf.compressed() {
            vk_usage |= 0x10; // COLOR_ATTACHMENT_BIT
        }
        let idesc = gpu::ImageDesc {
            ty: img_ty, format: pf.vk, w, h, d, mips, layers, samples, usage: vk_usage, flags,
        };
        if let Ok((img, req_sz, req_al, bits)) = gpu::create_image(&idesc) {
            let mut bound = false;
            let mut own_alloc = None;
            let mut h_alloc = None;
            if let Some(hp) = heap {
                if let (Some(ha), Some(off)) = (&hp.alloc, hp.take_range(req_sz, req_al.max(4096))) {
                    if gpu::bind_image(img, ha.memory, ha.offset + off).is_ok() {
                        bound = true;
                        h_alloc = Some((hp, off, req_sz));
                    } else {
                        hp.release_range(off, req_sz);
                    }
                }
            }
            if !bound {
                match gpu::alloc_image(bits, req_sz, req_al) {
                    Ok(a) if gpu::bind_image(img, a.memory, a.offset).is_ok() => {
                        bound = true;
                        own_alloc = Some(a);
                    }
                    Ok(a) => gpu::free(&a),
                    Err(e) => eprintln!("obuntu-mac: Metal: {w}x{h} texture: {e}"),
                }
            }
            if bound {
                let swiz = if pf.alpha_only { [1, 1, 1, 3] } else { [0, 0, 0, 0] };
                // Sampled view: for depth/stencil, sample the depth aspect (2)
                let view_aspect = if pf.is_depth() { 2 } else { pf.aspect() };
                let vs = gpu::create_view(img, view_ty, pf.vk, swiz, view_aspect, 0, mips, 0, layers, 0, 0.0).unwrap_or(0);
                let h_desc = gpu::heap();
                let s_slot = if vs != 0 {
                    if let Ok(slot) = h_desc.alloc_texture() {
                        h_desc.write_sampled(slot, vs);
                        if can_storage {
                            h_desc.write_storage(slot, vs);
                        }
                        slot
                    } else { 0 }
                } else { 0 };
                let st_slot = if can_storage { s_slot } else { 0 };
                (img, own_alloc, h_alloc, vs, if can_storage { vs } else { 0 }, s_slot, st_slot)
            } else {
                gpu::destroy_image(img);
                (0, None, None, 0, 0, 0, 0)
            }
        } else {
            (0, None, None, 0, 0, 0, 0)
        }
    } else {
        (0, None, None, 0, 0, 0, 0)
    };

    if vk::gpu().is_some() && image == 0 {
        return 0; // as Metal: no texture rather than one that can't be drawn to
    }
    if iosurface != 0 {
        cf::retain(iosurface as CFTypeRef);
    }

    let id = rt::fresh("MTLTexture");
    let ts = rt::put(id, TextureState {
        image,
        owns_image: image != 0,
        alloc,
        heap_alloc,
        parent: 0,
        view_sampled,
        view_storage,
        sampled_slot,
        storage_slot,
        tex_type,
        pixel_format: pf.mtl,
        pf,
        width: w,
        height: h,
        depth: d,
        mip_levels: mips,
        array_length: layers,
        sample_count: samples,
        base_mip: 0,
        base_layer: 0,
        usage,
        storage_mode,
        layout: Mutex::new(0),
        extra_views: Mutex::new(HashMap::new()),
        iosurface,
        iosurface_plane: plane,
        seen_seed: std::sync::atomic::AtomicU32::new(0),
        self_id: id,
        cpu_mirror: Mutex::new(None),
        label: Mutex::new(0),
    });

    if iosurface != 0 {
        let mut g = lock(iosurface_textures());
        g.entry(iosurface).or_default().push(id);
    }

    // If backed by an IOSurface with existing pixels, upload initial contents to GPU
    // (respecting `plane` offset/stride for bi-planar NV12/P010 and tri-planar YUV420 surfaces).
    if iosurface != 0 {
        if let Some(s) = iokit::bytes_of(iosurface as CFTypeRef) {
            if !s.ptr.is_null() {
                let (src_ptr, src_bpr, avail) = if s.plane_count >= 2 && plane < s.plane_count && s.plane_bprs[plane] > 0 {
                    let off = s.plane_offsets[plane].min(s.len);
                    (unsafe { s.ptr.add(off) }, s.plane_bprs[plane], s.len.saturating_sub(off))
                } else {
                    (s.ptr, s.bpr, s.len.min((s.bpr as usize).saturating_mul(s.height as usize)))
                };
                let r = MtlRegion { origin: MtlOrigin::default(), size: MtlSize { w: w as u64, h: h as u64, d: 1 } };
                ts.upload_region_bounded(r, 0, 0, src_ptr, src_bpr as u64, 0, Some(avail));
            }
        }
    }
    id
}

pub fn make_tex(w: u32, h: u32, fmt: u64) -> u64 {
    make_tex_iosurface(w, h, fmt, 0)
}

pub fn make_tex_iosurface(w: u32, h: u32, fmt: u64, iosurface: u64) -> u64 {
    make_tex_iosurface_plane(w, h, fmt, iosurface, 0)
}

pub fn make_tex_iosurface_plane(w: u32, h: u32, fmt: u64, iosurface: u64, plane: usize) -> u64 {
    super::ensure();
    let desc = rt::fresh("MTLTextureDescriptor");
    rt::set_raw(desc, "textureType", 2);
    rt::set_raw(desc, "pixelFormat", fmt);
    rt::set_raw(desc, "width", w.max(1) as u64);
    rt::set_raw(desc, "height", h.max(1) as u64);
    rt::set_raw(desc, "depth", 1);
    rt::set_raw(desc, "mipmapLevelCount", 1);
    rt::set_raw(desc, "usage", 0x7); // ShaderRead | ShaderWrite | RenderTarget
    let id = create_texture_from_desc(desc, iosurface, plane, None);
    rt::release(desc);
    id
}

static IOSURFACE_TEXTURES: OnceLock<Mutex<HashMap<u64, Vec<u64>>>> = OnceLock::new();

fn iosurface_textures() -> &'static Mutex<HashMap<u64, Vec<u64>>> {
    IOSURFACE_TEXTURES.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Re-upload CPU-modified IOSurface pixels into any live MTLTextures bound to `surf`.
pub fn reupload_iosurface_textures(surf: u64) {
    if surf == 0 {
        return;
    }
    let tids: Vec<u64> = {
        let g = lock(iosurface_textures());
        match g.get(&surf) {
            Some(v) if !v.is_empty() => v.clone(),
            _ => return,
        }
    };
    let Some(s) = iokit::bytes_of(surf as CFTypeRef) else { return };
    if s.ptr.is_null() {
        return;
    }
    for tid in tids {
        let Some(ts) = rt::get::<TextureState>(tid) else { continue };
        let plane = ts.iosurface_plane;
        let (src_ptr, src_bpr, avail) = if s.plane_count >= 2 && plane < s.plane_count && s.plane_bprs[plane] > 0 {
            let off = s.plane_offsets[plane].min(s.len);
            (unsafe { s.ptr.add(off) }, s.plane_bprs[plane], s.len.saturating_sub(off))
        } else {
            (s.ptr, s.bpr, s.len.min((s.bpr as usize).saturating_mul(s.height as usize)))
        };
        let r = MtlRegion { origin: MtlOrigin::default(), size: MtlSize { w: ts.width as u64, h: ts.height as u64, d: 1 } };
        ts.upload_region_bounded(r, 0, 0, src_ptr, src_bpr as u64, 0, Some(avail));
        ts.seen_seed.store(s.seed, std::sync::atomic::Ordering::Release);
    }
}

/// Copy a GPU-rendered texture back into its backing IOSurface (used on `presentDrawable:`).
/// Tracks up to 4 planes per IOSurface so multi-plane NV12/I420 GPU writes (Y + UV) never clobber each other.
static DIRTY_IOSURFACES: OnceLock<Mutex<HashMap<u64, [u64; 4]>>> = OnceLock::new();

fn dirty_iosurfaces() -> &'static Mutex<HashMap<u64, [u64; 4]>> {
    DIRTY_IOSURFACES.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The textures of `surf` and its memory hold the same pixels now.
fn mark_current(surf: u64) {
    let seed = iokit::surface_seed(surf as CFTypeRef);
    let ids = lock(iosurface_textures()).get(&surf).cloned().unwrap_or_default();
    for ts in ids.into_iter().filter_map(rt::get::<TextureState>) {
        ts.seen_seed.store(seed, std::sync::atomic::Ordering::Release);
    }
}

/// The GPU is about to read texture `id`. On a Mac it would see at once what another process
/// has written to the texture's surface (a decoded frame of a call); here that is copied in.
pub fn refresh_from_other_processes(id: u64) {
    let Some(ts) = rt::get::<TextureState>(root_texture(id)) else { return };
    let surf = ts.iosurface;
    if surf == 0 || !iokit::is_shared_surface(surf as CFTypeRef) {
        return;
    }
    let seen = ts.seen_seed.load(std::sync::atomic::Ordering::Acquire);
    if iokit::surface_seed(surf as CFTypeRef) != seen && !lock(dirty_iosurfaces()).contains_key(&surf) {
        reupload_iosurface_textures(surf);
    }
}

/// The texture whose memory `id` shows: itself, or what a view was made from.
pub fn root_texture(mut id: u64) -> u64 {
    while let Some(ts) = rt::get::<TextureState>(id) {
        if ts.parent == 0 {
            break;
        }
        id = ts.parent;
    }
    id
}

/// The CPU put pixels into texture `id`, which may belong to an IOSurface.
fn uploaded(id: u64) {
    let root = root_texture(id);
    if let Some(ts) = rt::get::<TextureState>(root) {
        mark_iosurface_dirty(ts.iosurface, root);
    }
}

/// Mark an `IOSurface` plane as having fresher GPU contents in `tex_id` without
/// stalling the GPU pipeline. Actual Vulkan->CPU readback happens lazily on
/// demand when CoreAnimation composites a visible layer or guest code calls
/// `IOSurfaceLock`.
pub fn mark_iosurface_dirty(surf: u64, tex_id: u64) {
    if surf == 0 || tex_id == 0 {
        return;
    }
    let plane = rt::get::<TextureState>(tex_id).map(|ts| ts.iosurface_plane.min(3)).unwrap_or(0);
    let retained = rt::retain(tex_id);
    let old = {
        let mut map = lock(dirty_iosurfaces());
        let slots = map.entry(surf).or_insert([0; 4]);
        let prev = slots[plane];
        slots[plane] = retained;
        prev
    };
    if old != 0 {
        rt::release(old);
    }
}

/// Drop any pending GPU->CPU sync for `surf` (e.g. after a CPU write via `IOSurfaceUnlock`).
pub fn clear_iosurface_dirty(surf: u64) {
    if surf == 0 {
        return;
    }
    if let Some(slots) = lock(dirty_iosurfaces()).remove(&surf) {
        for prev in slots {
            if prev != 0 {
                rt::release(prev);
            }
        }
    }
}

/// `tex_id` will never be shown again: drop its pending GPU->CPU copy, if any.
pub fn forget_pending_copy(tex_id: u64) {
    let Some(ts) = rt::get::<TextureState>(tex_id) else { return };
    if ts.iosurface != 0 {
        clear_iosurface_dirty(ts.iosurface);
    }
}

/// Flush a batch of dirty `IOSurface` GPU textures in ONE Vulkan command buffer
/// and ONE fence wait, eliminating per-tile `vkQueueWaitIdle` stalls during
/// CoreAnimation compositing.
pub fn flush_dirty_iosurfaces_batch(surfs: &[u64]) {
    if surfs.is_empty() {
        return;
    }
    let mut pending: Vec<(u64, u64)> = Vec::new();
    {
        let mut map = lock(dirty_iosurfaces());
        if map.is_empty() {
            return;
        }
        for &surf in surfs {
            if let Some(slots) = map.remove(&surf) {
                for tid in slots {
                    if tid != 0 {
                        pending.push((surf, tid));
                    }
                }
            }
        }
    }
    if pending.is_empty() {
        return;
    }
    if vk::gpu().is_none() || pending.len() == 1 {
        for (_, tid) in pending {
            sync_texture_to_iosurface(tid);
            crate::telemetry::inc_iosurface_sync();
            rt::release(tid);
        }
        return;
    }

    struct CopyItem {
        ts: Arc<TextureState>,
        dst_ptr: *mut u8,
        dst_bpr: usize,
        w: u32,
        h: u32,
        row_bytes: usize,
        rows: usize,
        stage_off: usize,
        _cf_obj: CFTypeRef,
    }
    let mut batch: Vec<CopyItem> = Vec::with_capacity(pending.len());
    let mut fallback: Vec<u64> = Vec::new();
    let mut total_bytes: usize = 0;

    for (surf, tid) in &pending {
        let Some(ts) = rt::get::<TextureState>(*tid) else {
            continue;
        };
        if ts.iosurface == 0 || ts.image == 0 {
            fallback.push(*tid);
            continue;
        }
        let Some(s) = iokit::bytes_of(ts.iosurface as CFTypeRef) else {
            continue;
        };
        if s.ptr.is_null() || s.width == 0 || s.height == 0 {
            continue;
        }
        let (dst_ptr, dst_bpr, surf_w, surf_h) = if s.plane_count >= 2 && ts.iosurface_plane < s.plane_count && s.plane_bprs[ts.iosurface_plane] > 0 {
            let p = ts.iosurface_plane;
            let off = s.plane_offsets[p].min(s.len);
            let pw = if p == 0 { s.width } else { s.width.saturating_add(1) / 2 };
            let ph = if p == 0 { s.height } else { s.height.saturating_add(1) / 2 };
            (unsafe { s.ptr.add(off) }, s.plane_bprs[p], pw, ph)
        } else {
            (s.ptr, s.bpr, s.width, s.height)
        };
        let w = (ts.width as usize).min(surf_w);
        let h = (ts.height as usize).min(surf_h);
        let row_bytes = ts.pf.row_bytes(w as u32) as usize;
        let rows = ts.pf.rows(h as u32) as usize;
        if row_bytes == 0 || rows == 0 || row_bytes > dst_bpr {
            fallback.push(*tid);
            continue;
        }
        let stage_off = (total_bytes + 15) & !15;
        let bytes = row_bytes * rows;
        total_bytes = stage_off + bytes;
        let cf_obj = *surf as CFTypeRef;
        crate::frameworks::corefoundation::cf::retain(cf_obj);
        batch.push(CopyItem {
            ts,
            dst_ptr,
            dst_bpr,
            w: w as u32,
            h: h as u32,
            row_bytes,
            rows,
            stage_off,
            _cf_obj: cf_obj,
        });
    }

    if !batch.is_empty() && total_bytes > 0 {
        static BATCH_STAGE: OnceLock<Mutex<Option<gpu::VBuf>>> = OnceLock::new();
        let mut sg = lock(BATCH_STAGE.get_or_init(|| Mutex::new(None)));
        let need = (total_bytes as u64).max(16);
        let need_grow = sg.as_ref().map(|b| b.size < need).unwrap_or(true);
        if need_grow {
            let cap = need.next_power_of_two().max(65536);
            if let Ok(b) = gpu::buffer(cap, Place::Shared) {
                *sg = Some(b);
            }
        }
        if let Some(stage) = sg.as_ref() {
            if stage.size >= need {
                let stage_buf = stage.buffer;
                let ok = gpu::immediate(|cmd| {
                    #[repr(C)]
                    struct BIC {
                        off: u64, row: u32, img_h: u32,
                        aspect: u32, mip: u32, layer: u32, layers: u32,
                        ox: i32, oy: i32, oz: i32, w: u32, h: u32, d: u32,
                    }
                    let f: unsafe extern "C" fn(u64, u64, u32, u64, u32, *const BIC) = gpu::g().f("vkCmdCopyImageToBuffer");
                    for item in &batch {
                        item.ts.ensure_general(cmd);
                        let reg = BIC {
                            off: item.stage_off as u64,
                            row: 0,
                            img_h: 0,
                            aspect: item.ts.pf.aspect(),
                            mip: item.ts.base_mip,
                            layer: item.ts.base_layer,
                            layers: 1,
                            ox: 0,
                            oy: 0,
                            oz: 0,
                            w: item.w,
                            h: item.h,
                            d: 1,
                        };
                        unsafe { f(cmd, item.ts.image, 1, stage_buf, 1, &reg) };
                    }
                    Ok(())
                }).is_ok();
                if ok {
                    let src = stage.ptr();
                    if !src.is_null() {
                        for item in &batch {
                            for y in 0..item.rows {
                                let src_off = item.stage_off + y * item.row_bytes;
                                let dst_off = y * item.dst_bpr;
                                unsafe {
                                    std::ptr::copy_nonoverlapping(src.add(src_off), item.dst_ptr.add(dst_off), item.row_bytes);
                                }
                            }
                            iokit::bump_surface_seed(item._cf_obj);
                            mark_current(item._cf_obj as u64);
                            crate::telemetry::inc_iosurface_sync();
                        }
                    }
                }
            }
        }
        for item in batch {
            crate::frameworks::corefoundation::cf::release(item._cf_obj);
        }
    }

    for tid in fallback {
        sync_texture_to_iosurface(tid);
        crate::telemetry::inc_iosurface_sync();
    }
    for (_, tid) in pending {
        rt::release(tid);
    }
}

/// Flush any pending GPU write for `surf` into its CPU-visible `IOSurface` bytes.
pub fn ensure_iosurface_synced(surf: u64) {
    if surf == 0 {
        return;
    }
    if let Some(slots) = lock(dirty_iosurfaces()).remove(&surf) {
        for tid in slots {
            if tid != 0 {
                sync_texture_to_iosurface(tid);
                crate::telemetry::inc_iosurface_sync();
                rt::release(tid);
            }
        }
    }
}

pub fn sync_texture_to_iosurface(tex_id: u64) {
    let Some(ts) = rt::get::<TextureState>(tex_id) else { return };
    if ts.iosurface == 0 {
        return;
    }
    if let Some(s) = iokit::bytes_of(ts.iosurface as CFTypeRef) {
        if !s.ptr.is_null() {
            let (dst_ptr, dst_bpr, surf_w, surf_h) = if s.plane_count >= 2 && ts.iosurface_plane < s.plane_count && s.plane_bprs[ts.iosurface_plane] > 0 {
                let p = ts.iosurface_plane;
                let off = s.plane_offsets[p].min(s.len);
                let pw = if p == 0 { s.width } else { s.width.saturating_add(1) / 2 };
                let ph = if p == 0 { s.height } else { s.height.saturating_add(1) / 2 };
                (unsafe { s.ptr.add(off) }, s.plane_bprs[p], pw, ph)
            } else {
                (s.ptr, s.bpr, s.width, s.height)
            };
            let w = (ts.width as usize).min(surf_w);
            let h = (ts.height as usize).min(surf_h);
            let tex_row = w * (ts.pf.bytes as usize).max(1);
            if tex_row <= dst_bpr {
                let r = MtlRegion { origin: MtlOrigin::default(), size: MtlSize { w: w as u64, h: h as u64, d: 1 } };
                ts.readback_region(r, 0, 0, dst_ptr, dst_bpr as u64, (dst_bpr * h) as u64);
            } else if dst_bpr >= w * 4 {
                // Backing IOSurface is 4-byte RGBA8/BGRA8 while Metal texture is wider (e.g. RGBA16Float):
                // convert via read_rgba8 and swap R/B into BGRA8 for IOSurface.
                let rgba = ts.read_rgba8();
                let full_w = ts.width.max(1) as usize;
                for y in 0..h {
                    let dst = unsafe { std::slice::from_raw_parts_mut(dst_ptr.add(y * dst_bpr), w * 4) };
                    let src = &rgba[(y * full_w * 4)..(y * full_w * 4 + w * 4)];
                    for x in 0..w {
                        dst[x * 4] = src[x * 4 + 2];
                        dst[x * 4 + 1] = src[x * 4 + 1];
                        dst[x * 4 + 2] = src[x * 4];
                        dst[x * 4 + 3] = src[x * 4 + 3];
                    }
                }
            }
            iokit::bump_surface_seed(ts.iosurface as CFTypeRef);
            mark_current(ts.iosurface);
            if std::env::var_os("OBUNTU_MAC_CA").is_some() {
                let slice = unsafe { std::slice::from_raw_parts(s.ptr, (s.bpr * h).min(s.len)) };
                let nz = slice.iter().filter(|&&b| b != 0).count();
                eprintln!("sync_texture_to_iosurface pid={} {}x{} bpr={} nz={}/{}", std::process::id(), w, h, s.bpr, nz, slice.len());
            }
        }
    }
}

unsafe extern "C" fn dev_new_tex(_: u64, _: u64, desc: u64) -> u64 {
    create_texture_from_desc(desc, 0, 0, None)
}
unsafe extern "C" fn dev_new_tex_iosurface(_: u64, _: u64, desc: u64, surf: u64, plane: u64) -> u64 {
    create_texture_from_desc(desc, surf, plane as usize, None)
}

fn reg_texture() {
    let c = rt::class("MTLTexture");
    rt::m(c, "device", ret_dev as *const (), "@@:");
    rt::m(c, "label", tex_label as *const (), "@@:");
    rt::m(c, "setLabel:", tex_set_label as *const (), "v@:@");
    rt::m(c, "textureType", tex_type as *const (), "Q@:");
    rt::m(c, "pixelFormat", tex_fmt as *const (), "Q@:");
    rt::m(c, "width", tex_w as *const (), "Q@:");
    rt::m(c, "height", tex_h as *const (), "Q@:");
    rt::m(c, "depth", tex_d as *const (), "Q@:");
    rt::m(c, "mipmapLevelCount", tex_mips as *const (), "Q@:");
    rt::m(c, "sampleCount", tex_samples as *const (), "Q@:");
    rt::m(c, "arrayLength", tex_layers as *const (), "Q@:");
    rt::m(c, "usage", tex_usage as *const (), "Q@:");
    rt::m(c, "storageMode", tex_storage as *const (), "Q@:");
    rt::m(c, "gpuResourceID", tex_res_id as *const (), "{MTLResourceID=Q}@:");
    rt::m(c, "iosurface", tex_iosurface as *const (), "^{__IOSurface=}@:");
    rt::m(c, "iosurfacePlane", tex_iosurface_plane as *const (), "Q@:");
    rt::m(c, "parentTexture", tex_parent as *const (), "@@:");
    rt::m(c, "parentRelativeLevel", tex_base_mip as *const (), "Q@:");
    rt::m(c, "parentRelativeSlice", tex_base_layer as *const (), "Q@:");
    rt::m(c, "isFramebufferOnly", tex_fb_only as *const (), "B@:");
    rt::m(c, "allowGPUOptimizedContents", dev_true as *const (), "B@:");
    rt::m(c, "setPurgeableState:", buf_purge as *const (), "Q@:Q");
    rt::m(c, "replaceRegion:mipmapLevel:withBytes:bytesPerRow:", tex_replace4 as *const (), "v@:{MTLRegion={MTLOrigin=QQQ}{MTLSize=QQQ}}Q^vQ");
    rt::m(c, "replaceRegion:mipmapLevel:slice:withBytes:bytesPerRow:bytesPerImage:", tex_replace6 as *const (), "v@:{MTLRegion={MTLOrigin=QQQ}{MTLSize=QQQ}}QQ^vQQ");
    rt::m(c, "getBytes:bytesPerRow:fromRegion:mipmapLevel:", tex_get4 as *const (), "v@:^vQ{MTLRegion={MTLOrigin=QQQ}{MTLSize=QQQ}}Q");
    rt::m(c, "getBytes:bytesPerRow:bytesPerImage:fromRegion:mipmapLevel:slice:", tex_get6 as *const (), "v@:^vQQ{MTLRegion={MTLOrigin=QQQ}{MTLSize=QQQ}}QQ");
    rt::m(c, "newTextureViewWithPixelFormat:", tex_view1 as *const (), "@@:Q");
    rt::m(c, "newTextureViewWithPixelFormat:textureType:levels:slices:", tex_view4 as *const (), "@@:QQ{_NSRange=QQ}{_NSRange=QQ}");
    rt::m(c, "newTextureViewWithPixelFormat:textureType:levels:slices:swizzle:", tex_view5 as *const (), "@@:QQ{_NSRange=QQ}{_NSRange=QQ}I");
}

unsafe extern "C" fn tex_label(this: u64, _: u64) -> u64 { rt::get::<TextureState>(this).map(|t| *lock(&t.label)).unwrap_or(0) }
unsafe extern "C" fn tex_set_label(this: u64, _: u64, l: u64) {
    if let Some(t) = rt::get::<TextureState>(this) {
        let mut g = lock(&t.label);
        let old = *g;
        *g = rt::copy_obj(l);
        rt::release(old);
    }
}
unsafe extern "C" fn tex_type(this: u64, _: u64) -> u64 { rt::get::<TextureState>(this).map(|t| t.tex_type).unwrap_or(2) }
unsafe extern "C" fn tex_fmt(this: u64, _: u64) -> u64 { rt::get::<TextureState>(this).map(|t| t.pixel_format).unwrap_or(0) }
unsafe extern "C" fn tex_w(this: u64, _: u64) -> u64 { rt::get::<TextureState>(this).map(|t| t.width as u64).unwrap_or(0) }
unsafe extern "C" fn tex_h(this: u64, _: u64) -> u64 { rt::get::<TextureState>(this).map(|t| t.height as u64).unwrap_or(0) }
unsafe extern "C" fn tex_d(this: u64, _: u64) -> u64 { rt::get::<TextureState>(this).map(|t| t.depth as u64).unwrap_or(1) }
unsafe extern "C" fn tex_mips(this: u64, _: u64) -> u64 { rt::get::<TextureState>(this).map(|t| t.mip_levels as u64).unwrap_or(1) }
unsafe extern "C" fn tex_samples(this: u64, _: u64) -> u64 { rt::get::<TextureState>(this).map(|t| t.sample_count as u64).unwrap_or(1) }
unsafe extern "C" fn tex_layers(this: u64, _: u64) -> u64 { rt::get::<TextureState>(this).map(|t| t.array_length as u64).unwrap_or(1) }
unsafe extern "C" fn tex_usage(this: u64, _: u64) -> u64 { rt::get::<TextureState>(this).map(|t| t.usage).unwrap_or(0) }
unsafe extern "C" fn tex_storage(this: u64, _: u64) -> u64 { rt::get::<TextureState>(this).map(|t| t.storage_mode).unwrap_or(0) }
unsafe extern "C" fn tex_res_id(this: u64, _: u64) -> MtlResourceId {
    MtlResourceId { id: rt::get::<TextureState>(this).map(|t| t.sampled_slot as u64).unwrap_or(0) }
}
unsafe extern "C" fn tex_iosurface(this: u64, _: u64) -> u64 { rt::get::<TextureState>(this).map(|t| t.iosurface).unwrap_or(0) }
unsafe extern "C" fn tex_iosurface_plane(this: u64, _: u64) -> u64 { rt::get::<TextureState>(this).map(|t| t.iosurface_plane as u64).unwrap_or(0) }
unsafe extern "C" fn tex_parent(this: u64, _: u64) -> u64 { rt::get::<TextureState>(this).map(|t| t.parent).unwrap_or(0) }
unsafe extern "C" fn tex_base_mip(this: u64, _: u64) -> u64 { rt::get::<TextureState>(this).map(|t| t.base_mip as u64).unwrap_or(0) }
unsafe extern "C" fn tex_base_layer(this: u64, _: u64) -> u64 { rt::get::<TextureState>(this).map(|t| t.base_layer as u64).unwrap_or(0) }
unsafe extern "C" fn tex_fb_only(_: u64, _: u64) -> u8 { 0 }

unsafe extern "C" fn tex_replace4(this: u64, _: u64, r: MtlRegion, level: u64, bytes: *const u8, bpr: u64) {
    if let Some(t) = rt::get::<TextureState>(this) {
        t.upload_region(r, level as u32, 0, bytes, bpr, 0);
        uploaded(this);
    }
}
unsafe extern "C" fn tex_replace6(this: u64, _: u64, r: MtlRegion, level: u64, slice: u64, bytes: *const u8, bpr: u64, bpi: u64) {
    if let Some(t) = rt::get::<TextureState>(this) {
        t.upload_region(r, level as u32, slice as u32, bytes, bpr, bpi);
        uploaded(this);
    }
}
unsafe extern "C" fn tex_get4(this: u64, _: u64, bytes: *mut u8, bpr: u64, r: MtlRegion, level: u64) {
    if let Some(t) = rt::get::<TextureState>(this) {
        t.readback_region(r, level as u32, 0, bytes, bpr, 0);
    }
}
unsafe extern "C" fn tex_get6(this: u64, _: u64, bytes: *mut u8, bpr: u64, bpi: u64, r: MtlRegion, level: u64, slice: u64) {
    if let Some(t) = rt::get::<TextureState>(this) {
        t.readback_region(r, level as u32, slice as u32, bytes, bpr, bpi);
    }
}

fn make_tex_view(this: u64, new_fmt: u64, new_type: u64, levels: cmd::NsRange, slices: cmd::NsRange, swizzle: [u32; 4]) -> u64 {
    let Some(p) = rt::get::<TextureState>(this) else { return 0 };
    let pf = fmt::by_mtl(new_fmt).unwrap_or(p.pf);
    let (_, view_ty, _, _) = vk_image_and_view_type(new_type);
    let base_mip = p.base_mip + levels.location as u32;
    let mips = (levels.length as u32).max(1);
    let base_layer = p.base_layer + slices.location as u32;
    let layers = (slices.length as u32).max(1);
    let (vs, s_slot) = if p.image != 0 && vk::gpu().is_some() {
        let aspect = if fmt::is_stencil_view(new_fmt) { 4 } else if pf.is_depth() { 2 } else { pf.aspect() };
        let v = gpu::create_view(p.image, view_ty, pf.vk, swizzle, aspect, base_mip, mips, base_layer, layers, 0, 0.0).unwrap_or(0);
        let h = gpu::heap();
        let slot = if v != 0 {
            if let Ok(s) = h.alloc_texture() {
                h.write_sampled(s, v);
                if p.storage_slot != 0 { h.write_storage(s, v); }
                s
            } else { 0 }
        } else { 0 };
        (v, slot)
    } else {
        (0, 0)
    };
    let id = rt::fresh("MTLTexture");
    rt::put(id, TextureState {
        image: p.image,
        owns_image: false,
        alloc: None,
        heap_alloc: None,
        parent: rt::retain(this),
        view_sampled: vs,
        view_storage: if p.storage_slot != 0 { vs } else { 0 },
        sampled_slot: s_slot,
        storage_slot: if p.storage_slot != 0 { s_slot } else { 0 },
        tex_type: new_type,
        pixel_format: pf.mtl,
        pf,
        width: (p.width >> levels.location).max(1),
        height: (p.height >> levels.location).max(1),
        depth: (p.depth >> levels.location).max(1),
        mip_levels: mips,
        array_length: layers,
        sample_count: p.sample_count,
        base_mip,
        base_layer,
        usage: p.usage,
        storage_mode: p.storage_mode,
        layout: Mutex::new(*lock(&p.layout)),
        extra_views: Mutex::new(HashMap::new()),
        iosurface: 0,
        iosurface_plane: 0,
        seen_seed: std::sync::atomic::AtomicU32::new(0),
        self_id: 0,
        cpu_mirror: Mutex::new(None),
        label: Mutex::new(0),
    });
    id
}

unsafe extern "C" fn tex_view1(this: u64, _: u64, new_fmt: u64) -> u64 {
    let Some(p) = rt::get::<TextureState>(this) else { return 0 };
    make_tex_view(
        this, new_fmt, p.tex_type,
        cmd::NsRange { location: 0, length: p.mip_levels as u64 },
        cmd::NsRange { location: 0, length: p.array_length as u64 },
        [0, 0, 0, 0],
    )
}
unsafe extern "C" fn tex_view4(this: u64, _: u64, new_fmt: u64, new_type: u64, levels: cmd::NsRange, slices: cmd::NsRange) -> u64 {
    make_tex_view(this, new_fmt, new_type, levels, slices, [0, 0, 0, 0])
}
unsafe extern "C" fn tex_view5(this: u64, _: u64, new_fmt: u64, new_type: u64, levels: cmd::NsRange, slices: cmd::NsRange, swiz_packed: u32) -> u64 {
    let ch = |v: u32| match v & 0xff { 0 => 1, 1 => 2, 2 => 3, 3 => 4, 4 => 5, 5 => 6, _ => 0 };
    let sw = [ch(swiz_packed), ch(swiz_packed >> 8), ch(swiz_packed >> 16), ch(swiz_packed >> 24)];
    make_tex_view(this, new_fmt, new_type, levels, slices, sw)
}

// ---- Heaps ----

unsafe extern "C" fn dev_new_heap(_: u64, _: u64, desc: u64) -> u64 {
    let size = rt::u(desc, "size").max(4096);
    let storage = rt::u(desc, "storageMode");
    let cache = rt::u(desc, "cpuCacheMode");
    let hazard = rt::u(desc, "hazardTrackingMode");
    let htype = rt::u(desc, "type");
    let place = if storage == 2 { Place::Device } else { Place::Shared };
    let alloc = if vk::gpu().is_some() {
        let got = [place, Place::Shared].into_iter().find_map(|p| gpu::type_for(u32::MAX, p).and_then(|t| gpu::alloc(t, size, 4096, false, 0, 0).ok()));
        if got.is_none() {
            eprintln!("obuntu-mac: Metal: no memory for a {size}-byte heap");
            return 0;
        }
        got
    } else {
        None
    };
    let id = rt::fresh("MTLHeap");
    rt::put(id, HeapState {
        alloc,
        size,
        storage_mode: storage,
        cpu_cache_mode: cache,
        hazard_mode: hazard,
        heap_type: htype,
        free: Mutex::new(vec![(0, size)]),
        used: Mutex::new(0),
        label: Mutex::new(0),
    });
    id
}

fn reg_heap() {
    let c = rt::class("MTLHeap");
    rt::m(c, "device", ret_dev as *const (), "@@:");
    rt::m(c, "label", heap_label as *const (), "@@:");
    rt::m(c, "setLabel:", heap_set_label as *const (), "v@:@");
    rt::m(c, "size", heap_size as *const (), "Q@:");
    rt::m(c, "usedSize", heap_used as *const (), "Q@:");
    rt::m(c, "currentAllocatedSize", heap_size as *const (), "Q@:");
    rt::m(c, "storageMode", heap_storage as *const (), "Q@:");
    rt::m(c, "cpuCacheMode", heap_cache as *const (), "Q@:");
    rt::m(c, "hazardTrackingMode", heap_hazard as *const (), "Q@:");
    rt::m(c, "type", heap_type as *const (), "Q@:");
    rt::m(c, "maxAvailableSizeWithAlignment:", heap_max_avail as *const (), "Q@:Q");
    rt::m(c, "setPurgeableState:", buf_purge as *const (), "Q@:Q");
    rt::m(c, "newBufferWithLength:options:", heap_new_buf as *const (), "@@:QQ");
    rt::m(c, "newBufferWithLength:options:offset:", heap_new_buf_off as *const (), "@@:QQQ");
    rt::m(c, "newTextureWithDescriptor:", heap_new_tex as *const (), "@@:@");
    rt::m(c, "newTextureWithDescriptor:offset:", heap_new_tex_off as *const (), "@@:@Q");
}

unsafe extern "C" fn heap_label(this: u64, _: u64) -> u64 { rt::get::<HeapState>(this).map(|h| *lock(&h.label)).unwrap_or(0) }
unsafe extern "C" fn heap_set_label(this: u64, _: u64, l: u64) {
    if let Some(h) = rt::get::<HeapState>(this) {
        let mut g = lock(&h.label);
        let old = *g;
        *g = rt::copy_obj(l);
        rt::release(old);
    }
}
unsafe extern "C" fn heap_size(this: u64, _: u64) -> u64 { rt::get::<HeapState>(this).map(|h| h.size).unwrap_or(0) }
unsafe extern "C" fn heap_used(this: u64, _: u64) -> u64 { rt::get::<HeapState>(this).map(|h| *lock(&h.used)).unwrap_or(0) }
unsafe extern "C" fn heap_storage(this: u64, _: u64) -> u64 { rt::get::<HeapState>(this).map(|h| h.storage_mode).unwrap_or(0) }
unsafe extern "C" fn heap_cache(this: u64, _: u64) -> u64 { rt::get::<HeapState>(this).map(|h| h.cpu_cache_mode).unwrap_or(0) }
unsafe extern "C" fn heap_hazard(this: u64, _: u64) -> u64 { rt::get::<HeapState>(this).map(|h| h.hazard_mode).unwrap_or(0) }
unsafe extern "C" fn heap_type(this: u64, _: u64) -> u64 { rt::get::<HeapState>(this).map(|h| h.heap_type).unwrap_or(0) }
unsafe extern "C" fn heap_max_avail(this: u64, _: u64, align: u64) -> u64 {
    let Some(h) = rt::get::<HeapState>(this) else { return 0 };
    let align = align.max(1);
    let g = lock(&h.free);
    g.iter().map(|&(o, s)| {
        let start = (o + align - 1) / align * align;
        (o + s).saturating_sub(start)
    }).max().unwrap_or(0)
}
unsafe extern "C" fn heap_new_buf(this: u64, _: u64, len: u64, opts: u64) -> u64 {
    let Some(h) = rt::get::<HeapState>(this) else { return 0 };
    if let Some(ha) = &h.alloc {
        if let Ok(buf) = gpu::create_buffer_handle(len.max(4)) {
            let (rs, ra, _) = gpu::buffer_reqs(buf);
            if let Some(off) = h.take_range(rs, ra.max(256)) {
                if let Ok(addr) = gpu::bind_buffer(buf, ha.memory, ha.offset + off) {
                    let ptr = if ha.ptr.is_null() { std::ptr::null_mut() } else { unsafe { ha.ptr.add(off as usize) } };
                    let id = rt::fresh("MTLBuffer");
                    let (_, sm, cm, hm) = place_from_options(opts);
                    rt::put(id, BufferState {
                        vbuf: None,
                        heap_buf: Some(HeapOwnedBuf { buffer: buf, heap: h.clone(), offset: off, size: rs }),
                        buffer: buf,
                        addr,
                        ptr,
                        len: len.max(1) as usize,
                        cpu_fallback: None,
                        storage_mode: sm,
                        cpu_cache_mode: cm,
                        hazard_mode: hm,
                        heap: this,
                        heap_offset: off,
                        dealloc_block: None,
                        ext_ptr: std::ptr::null_mut(),
                        label: Mutex::new(0),
                    });
                    return id;
                }
                h.release_range(off, rs);
            }
            let f: unsafe extern "C" fn(u64, u64, u64) = gpu::g().f("vkDestroyBuffer");
            unsafe { f(gpu::g().device(), buf, 0) };
        }
    }
    create_buffer_obj(len as usize, std::ptr::null(), opts, std::ptr::null_mut(), None)
}
unsafe extern "C" fn heap_new_buf_off(this: u64, sel: u64, len: u64, opts: u64, _off: u64) -> u64 {
    heap_new_buf(this, sel, len, opts)
}
unsafe extern "C" fn heap_new_tex(this: u64, _: u64, desc: u64) -> u64 {
    let h = rt::get::<HeapState>(this);
    create_texture_from_desc(desc, 0, 0, h)
}
unsafe extern "C" fn heap_new_tex_off(this: u64, sel: u64, desc: u64, _off: u64) -> u64 {
    heap_new_tex(this, sel, desc)
}

// ---- Samplers ----

fn mtl_addr_mode(m: u64) -> u32 {
    match m {
        0 => 2, // ClampToEdge
        1 => 3, // MirrorClampToEdge
        2 => 0, // Repeat
        3 => 1, // MirrorRepeat
        4 => 3, // ClampToZero -> ClampToBorder
        5 => 3, // ClampToBorderColor
        _ => 2,
    }
}

unsafe extern "C" fn dev_new_sampler(_: u64, _: u64, desc: u64) -> u64 {
    let mip_raw = rt::u(desc, "mipFilter");
    let cmp_raw = rt::u(desc, "compareFunction");
    let border_raw = rt::u(desc, "borderColor");
    let key = gpu::SamplerKey {
        mag: (rt::u(desc, "magFilter") != 0) as u32,
        min: (rt::u(desc, "minFilter") != 0) as u32,
        mip: (mip_raw == 2) as u32,
        addr: [
            mtl_addr_mode(rt::u(desc, "sAddressMode")),
            mtl_addr_mode(rt::u(desc, "tAddressMode")),
            mtl_addr_mode(rt::u(desc, "rAddressMode")),
        ],
        aniso: (rt::u(desc, "maxAnisotropy").max(1) as f32),
        // Metal only applies `compareFunction` to `sample_compare`; Vulkan samplers with
        // compareEnable return 0 (NVIDIA) for ordinary colour `sample()` calls. Blender's Metal
        // backend sets `Always` on its default sampler, so Never/Always carry no information and
        // must not enable depth comparison on the Vulkan sampler.
        compare: if (1..=6).contains(&cmp_raw) { Some(pipeline::mtl_compare_func(cmp_raw)) } else { None },
        min_lod: rt::f32v(desc, "lodMinClamp"),
        max_lod: if mip_raw == 0 { 0.0 } else { rt::f32v(desc, "lodMaxClamp") },
        border: match border_raw { 0 => 0, 1 => 2, 2 => 4, _ => 0 },
        unnormalized: !rt::bv(desc, "normalizedCoordinates"),
        lod_bias: 0.0,
    };
    let slot = if vk::gpu().is_some() { gpu::sampler_slot(&key).unwrap_or(0) } else { 0 };
    let id = rt::fresh("MTLSamplerState");
    rt::put(id, SamplerState { key, slot, label: Mutex::new(rt::copy_obj(rt::obj(desc, "label"))) });
    id
}

fn reg_sampler() {
    let c = rt::class("MTLSamplerState");
    rt::m(c, "device", ret_dev as *const (), "@@:");
    rt::m(c, "label", samp_label as *const (), "@@:");
    rt::m(c, "gpuResourceID", samp_res_id as *const (), "{MTLResourceID=Q}@:");
}
unsafe extern "C" fn samp_label(this: u64, _: u64) -> u64 { rt::get::<SamplerState>(this).map(|s| *lock(&s.label)).unwrap_or(0) }
unsafe extern "C" fn samp_res_id(this: u64, _: u64) -> MtlResourceId {
    MtlResourceId { id: rt::get::<SamplerState>(this).map(|s| s.slot as u64).unwrap_or(0) }
}

// ---- DepthStencilState ----

fn parse_stencil_face(d: u64) -> (StencilFace, bool) {
    if d == 0 {
        return (StencilFace::default(), false);
    }
    let cmp = rt::u(d, "stencilCompareFunction");
    let fail = rt::u(d, "stencilFailureOperation");
    let dfail = rt::u(d, "depthFailureOperation");
    let pass = rt::u(d, "depthStencilPassOperation");
    let active = cmp != 7 || fail != 0 || dfail != 0 || pass != 0;
    (StencilFace {
        fail: pipeline::mtl_stencil_op(fail),
        depth_fail: pipeline::mtl_stencil_op(dfail),
        pass: pipeline::mtl_stencil_op(pass),
        compare: pipeline::mtl_compare_func(cmp),
        read_mask: rt::u(d, "readMask") as u32,
        write_mask: rt::u(d, "writeMask") as u32,
    }, active)
}

unsafe extern "C" fn dev_new_ds(_: u64, _: u64, desc: u64) -> u64 {
    let dcmp = rt::u(desc, "depthCompareFunction");
    let dw = rt::bv(desc, "depthWriteEnabled");
    let dtest = dw || dcmp != 7;
    let (front, fa) = parse_stencil_face(rt::obj(desc, "frontFaceStencil"));
    let (back, ba) = parse_stencil_face(rt::obj(desc, "backFaceStencil"));
    let id = rt::fresh("MTLDepthStencilState");
    rt::put(id, DepthStencilState {
        depth_compare: pipeline::mtl_compare_func(dcmp),
        depth_write: dw,
        depth_test: dtest,
        stencil_test: fa || ba,
        front,
        back,
        label: Mutex::new(rt::copy_obj(rt::obj(desc, "label"))),
    });
    id
}

fn reg_depth_stencil() {
    let c = rt::class("MTLDepthStencilState");
    rt::m(c, "device", ret_dev as *const (), "@@:");
    rt::m(c, "label", ds_label as *const (), "@@:");
}
unsafe extern "C" fn ds_label(this: u64, _: u64) -> u64 { rt::get::<DepthStencilState>(this).map(|d| *lock(&d.label)).unwrap_or(0) }

// ---- Libraries, Functions, Function Constants ----

fn reg_library() {
    let fc = rt::class("MTLFunctionConstantValues");
    rt::m(fc, "setConstantValue:type:atIndex:", fc_set_idx as *const (), "v@:^vQQ");
    rt::m(fc, "setConstantValues:type:withRange:", fc_set_range as *const (), "v@:^vQ{_NSRange=QQ}");
    rt::m(fc, "setConstantValue:type:withName:", fc_set_name as *const (), "v@:^vQ@");
    rt::m(fc, "reset", fc_reset as *const (), "v@:");
    rt::m(fc, "copyWithZone:", fc_copy as *const (), "@@:^v");
    rt::m(fc, "copy", fc_copy0 as *const (), "@@:");

    let lib = rt::class("MTLLibrary");
    rt::m(lib, "device", ret_dev as *const (), "@@:");
    rt::m(lib, "label", lib_label as *const (), "@@:");
    rt::m(lib, "setLabel:", lib_set_label as *const (), "v@:@");
    rt::m(lib, "functionNames", lib_fn_names as *const (), "@@:");
    rt::m(lib, "newFunctionWithName:", lib_fn as *const (), "@@:@");
    rt::m(lib, "newFunctionWithName:constantValues:error:", lib_fn_const as *const (), "@@:@@@");
    rt::m(lib, "newFunctionWithName:constantValues:completionHandler:", lib_fn_const_async as *const (), "v@:@@@?");

    let f = rt::class("MTLFunction");
    rt::m(f, "device", ret_dev as *const (), "@@:");
    rt::m(f, "label", fn_label as *const (), "@@:");
    rt::m(f, "setLabel:", fn_set_label as *const (), "v@:@");
    rt::m(f, "name", fn_name as *const (), "@@:");
    rt::m(f, "functionType", fn_type as *const (), "Q@:");
    rt::m(f, "vertexAttributes", fn_vattrs as *const (), "@@:");
    rt::m(f, "functionConstantsDictionary", fn_const_dict as *const (), "@@:");
    rt::m(f, "newArgumentEncoderWithBufferIndex:", fn_arg_enc as *const (), "@@:Q");
}

fn read_const_val(ptr: *const u8, mtl_ty: u64) -> ConstVal {
    if ptr.is_null() {
        return ConstVal::U32(0);
    }
    unsafe {
        match mtl_ty {
            53 => ConstVal::Bool(*ptr != 0),
            29 | 37 | 41 => ConstVal::I32(*(ptr as *const i32)),
            33 | 45 | 49 => ConstVal::U32(*(ptr as *const u32)),
            3 => ConstVal::F32(*(ptr as *const f32)),
            4 => ConstVal::VecF32(std::slice::from_raw_parts(ptr as *const f32, 2).to_vec()),
            5 => ConstVal::VecF32(std::slice::from_raw_parts(ptr as *const f32, 3).to_vec()),
            6 => ConstVal::VecF32(std::slice::from_raw_parts(ptr as *const f32, 4).to_vec()),
            103 => ConstVal::I64(*(ptr as *const i64)),
            104 => ConstVal::U64(*(ptr as *const u64)),
            _ => ConstVal::U32(*(ptr as *const u32)),
        }
    }
}

fn fc_state(id: u64) -> Arc<FuncConstState> {
    rt::get_or(id, || FuncConstState { map: Mutex::new(ConstMap::default()) })
}
unsafe extern "C" fn fc_set_idx(this: u64, _: u64, ptr: *const u8, ty: u64, idx: u64) {
    let v = read_const_val(ptr, ty);
    lock(&fc_state(this).map).by_index.insert(idx as u32, v);
}
unsafe extern "C" fn fc_set_range(this: u64, _: u64, ptr: *const u8, ty: u64, rng: cmd::NsRange) {
    let stride = match ty { 53 => 1, 103 | 104 => 8, 4 => 8, 5 => 12, 6 => 16, _ => 4 };
    let st = fc_state(this);
    let mut m = lock(&st.map);
    for k in 0..rng.length {
        let p = unsafe { ptr.add((k as usize) * stride) };
        m.by_index.insert((rng.location + k) as u32, read_const_val(p, ty));
    }
}
unsafe extern "C" fn fc_set_name(this: u64, _: u64, ptr: *const u8, ty: u64, name: u64) {
    let v = read_const_val(ptr, ty);
    let st = fc_state(this);
    lock(&st.map).by_name.insert(rt::text(name), v);
}
unsafe extern "C" fn fc_reset(this: u64, _: u64) {
    let st = fc_state(this);
    let mut m = lock(&st.map);
    m.by_index.clear();
    m.by_name.clear();
}
unsafe extern "C" fn fc_copy(this: u64, _: u64, _: u64) -> u64 {
    let nu = rt::fresh("MTLFunctionConstantValues");
    let cloned = lock(&fc_state(this).map).clone();
    rt::put(nu, FuncConstState { map: Mutex::new(cloned) });
    nu
}
unsafe extern "C" fn fc_copy0(this: u64, sel: u64) -> u64 { fc_copy(this, sel, 0) }

fn extract_macros(opts: u64) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if opts == 0 {
        return out;
    }
    let dict = rt::obj(opts, "preprocessorMacros");
    if dict == 0 {
        return out;
    }
    let keys = unsafe { objc::msg_send(dict, "allKeys", &[]) };
    for k in rt::ns_array_items(keys) {
        let kn = rt::text(k);
        let val = unsafe { objc::msg_send(dict, "objectForKey:", &[k]) };
        let vn = if val == 0 {
            "1".into()
        } else {
            let s = rt::text(val);
            if !s.is_empty() {
                s
            } else {
                // NSNumber -> stringValue
                let sv = unsafe { objc::msg_send(val, "stringValue", &[]) };
                rt::text(sv)
            }
        };
        if !kn.is_empty() {
            out.push((kn, vn));
        }
    }
    out
}

fn load_metallib_bytes(bytes: &[u8], err: *mut u64) -> u64 {
    let funcs = air::read_metallib(bytes);
    if funcs.is_empty() {
        rt::set_error(err, "MTLLibraryErrorDomain", 1, "metallib contains no functions");
        return 0;
    }
    let id = rt::fresh("MTLLibrary");
    rt::put(id, LibraryState {
        kind: LibKind::Metallib { funcs, compiled: Mutex::new(HashMap::new()) },
        label: Mutex::new(0),
    });
    id
}

unsafe extern "C" fn dev_default_lib(_: u64, _: u64) -> u64 {
    let bundle = unsafe { objc::msg_send(objc::class_by_name("NSBundle"), "mainBundle", &[]) };
    dev_default_lib_bundle(0, 0, bundle, std::ptr::null_mut())
}
unsafe extern "C" fn dev_default_lib_bundle(_: u64, _: u64, bundle: u64, err: *mut u64) -> u64 {
    if bundle != 0 {
        let name = rt::nsstr("default");
        let ext = rt::nsstr("metallib");
        let path = unsafe { objc::msg_send(bundle, "pathForResource:ofType:", &[name, ext]) };
        if path != 0 {
            return dev_lib_file(0, 0, path, err);
        }
    }
    rt::set_error(err, "MTLLibraryErrorDomain", 1, "default.metallib not found in bundle");
    0
}
unsafe extern "C" fn dev_lib_file(_: u64, _: u64, path: u64, err: *mut u64) -> u64 {
    let p = rt::text(path);
    match std::fs::read(&p) {
        Ok(b) => load_metallib_bytes(&b, err),
        Err(e) => {
            rt::set_error(err, "MTLLibraryErrorDomain", 1, &format!("failed to read {p}: {e}"));
            0
        }
    }
}
unsafe extern "C" fn dev_lib_url(_: u64, _: u64, url: u64, err: *mut u64) -> u64 {
    let p = unsafe { objc::msg_send(url, "path", &[]) };
    dev_lib_file(0, 0, p, err)
}
unsafe extern "C" fn dev_lib_data(_: u64, _: u64, data: u64, err: *mut u64) -> u64 {
    // Supports dispatch_data_t, CFData, and NSData.
    let bytes = crate::frameworks::dispatch::data_bytes(data as *const std::ffi::c_void)
        .or_else(|| bridge::data_bytes(data as CFTypeRef))
        .unwrap_or_else(|| {
            if data == 0 {
                return Vec::new();
            }
            let ptr = unsafe { objc::msg_send(data, "bytes", &[]) } as *const u8;
            let len = unsafe { objc::msg_send(data, "length", &[]) } as usize;
            if ptr.is_null() || len == 0 { Vec::new() } else { unsafe { std::slice::from_raw_parts(ptr, len).to_vec() } }
        });
    load_metallib_bytes(&bytes, err)
}
fn maybe_dump_msl(src: &str) {
    if let Some(dir) = std::env::var_os("OBUNTU_MAC_MSL_DUMP_DIR") {
        static IDX: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let i = IDX.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let p = std::path::PathBuf::from(dir);
        let _ = std::fs::create_dir_all(&p);
        let _ = std::fs::write(p.join(format!("{}-{i:04}.metal", std::process::id())), src);
    }
}
unsafe extern "C" fn dev_lib_source(_: u64, _: u64, src_ns: u64, opts: u64, err: *mut u64) -> u64 {
    let src = rt::text(src_ns);
    maybe_dump_msl(&src);
    let defines = extract_macros(opts);
    match msl::compile_library(&src, &defines, &ConstMap::default()) {
        Ok(funcs) => {
            let mut map = HashMap::new();
            for f in funcs {
                map.insert(f.name.clone(), f);
            }
            let id = rt::fresh("MTLLibrary");
            rt::put(id, LibraryState {
                kind: LibKind::Source { src, defines, funcs: Mutex::new(map) },
                label: Mutex::new(0),
            });
            id
        }
        Err(e) => {
            if std::env::var_os("OBUNTU_MAC_MSL_DEBUG").is_some() {
                eprintln!("[msl-err] {e}");
                let _ = std::fs::write("/tmp/obuntu_msl_fail.metal", &src);
            }
            rt::set_error(err, "MTLLibraryErrorDomain", 3, &e);
            0
        }
    }
}
unsafe extern "C" fn dev_lib_source_async(this: u64, _: u64, src_ns: u64, opts: u64, handler: u64) {
    let src = rt::text(src_ns);
    maybe_dump_msl(&src);
    let defines = extract_macros(opts);
    let Some(blk) = Block::new(handler) else { return };
    std::thread::Builder::new().name("metal-msl-compile".into()).spawn(move || {
        crate::frameworks::tsd::ensure();
            match msl::compile_library(&src, &defines, &ConstMap::default()) {
            Ok(funcs) => {
                let mut map = HashMap::new();
                for f in funcs { map.insert(f.name.clone(), f); }
                let id = rt::fresh("MTLLibrary");
                rt::put(id, LibraryState {
                    kind: LibKind::Source { src, defines, funcs: Mutex::new(map) },
                    label: Mutex::new(0),
                });
                blk.call(&[id, 0]);
                rt::release(id);
            }
            Err(e) => {
                if std::env::var_os("OBUNTU_MAC_MSL_DEBUG").is_some() {
                    eprintln!("[msl-err-async] {e}");
                }
                let err = rt::make_error("MTLLibraryErrorDomain", 3, &e);
                blk.call(&[0, err]);
            }
        }
    }).ok();
}

unsafe extern "C" fn lib_label(this: u64, _: u64) -> u64 { rt::get::<LibraryState>(this).map(|l| *lock(&l.label)).unwrap_or(0) }
unsafe extern "C" fn lib_set_label(this: u64, _: u64, l: u64) {
    if let Some(lib) = rt::get::<LibraryState>(this) {
        let mut g = lock(&lib.label);
        let old = *g;
        *g = rt::copy_obj(l);
        rt::release(old);
    }
}
unsafe extern "C" fn lib_fn_names(this: u64, _: u64) -> u64 {
    let Some(lib) = rt::get::<LibraryState>(this) else { return rt::ns_array(&[]) };
    let names: Vec<u64> = match &lib.kind {
        LibKind::Source { funcs, .. } => lock(funcs).keys().map(|k| rt::nsstr(k)).collect(),
        LibKind::Metallib { funcs, .. } => funcs.iter().map(|f| rt::nsstr(&f.name)).collect(),
    };
    rt::ns_array(&names)
}
unsafe extern "C" fn lib_fn(this: u64, _: u64, name: u64) -> u64 {
    lib_fn_const(this, 0, name, 0, std::ptr::null_mut())
}
unsafe extern "C" fn lib_fn_const(this: u64, _: u64, name: u64, cv: u64, err: *mut u64) -> u64 {
    let Some(lib) = rt::get::<LibraryState>(this) else { return 0 };
    let want = rt::text(name);
    let consts = if cv != 0 {
        lock(&fc_state(cv).map).clone()
    } else {
        ConstMap::default()
    };
    let compiled = match &lib.kind {
        LibKind::Source { src, defines, funcs } => {
            let has_consts = !consts.by_index.is_empty() || !consts.by_name.is_empty();
            if !has_consts {
                if let Some(f) = lock(funcs).get(&want).cloned() {
                    Ok(f)
                } else {
                    Err(format!("function '{want}' not found in MSL library"))
                }
            } else {
                msl::compile_entry(src, defines, &want, &consts)
            }
        }
        LibKind::Metallib { funcs, compiled } => {
            if let Some(c) = lock(compiled).get(&want).cloned() {
                Ok(c)
            } else if let Some(mf) = funcs.iter().find(|f| f.name == want) {
                match air::translate_to_compiled(mf) {
                    Ok(c) => {
                        lock(compiled).insert(want.clone(), c.clone());
                        Ok(c)
                    }
                    Err(e) => Err(e),
                }
            } else {
                Err(format!("function '{want}' not found in metallib"))
            }
        }
    };
    match compiled {
        Ok(func) => {
            let id = rt::fresh("MTLFunction");
            rt::put(id, FunctionState { func, label: Mutex::new(0) });
            id
        }
        Err(e) => {
            rt::set_error(err, "MTLLibraryErrorDomain", 5, &e);
            0
        }
    }
}
unsafe extern "C" fn lib_fn_const_async(this: u64, _: u64, name: u64, cv: u64, handler: u64) {
    let Some(blk) = Block::new(handler) else { return };
    let mut err = 0u64;
    let f = lib_fn_const(this, 0, name, cv, &mut err);
    blk.call(&[f, err]);
    if f != 0 { rt::release(f); }
}

unsafe extern "C" fn fn_label(this: u64, _: u64) -> u64 { rt::get::<FunctionState>(this).map(|f| *lock(&f.label)).unwrap_or(0) }
unsafe extern "C" fn fn_set_label(this: u64, _: u64, l: u64) {
    if let Some(f) = rt::get::<FunctionState>(this) {
        let mut g = lock(&f.label);
        let old = *g;
        *g = rt::copy_obj(l);
        rt::release(old);
    }
}
unsafe extern "C" fn fn_name(this: u64, _: u64) -> u64 {
    rt::get::<FunctionState>(this).map(|f| rt::nsstr(&f.func.name)).unwrap_or(0)
}
unsafe extern "C" fn fn_type(this: u64, _: u64) -> u64 {
    rt::get::<FunctionState>(this).map(|f| f.func.stage.mtl_function_type()).unwrap_or(3)
}
unsafe extern "C" fn fn_vattrs(this: u64, _: u64) -> u64 {
    let _ = this;
    rt::ns_array(&[])
}
unsafe extern "C" fn fn_const_dict(_: u64, _: u64) -> u64 {
    let d = bridge::dict_from(&[], &[], false);
    rt::autorelease(d as u64)
}
unsafe extern "C" fn fn_arg_enc(_: u64, _: u64, _idx: u64) -> u64 {
    make_arg_encoder(32)
}

// ---- Pipelines ----

fn reg_pipelines() {
    let cp = rt::class("MTLComputePipelineState");
    rt::m(cp, "device", ret_dev as *const (), "@@:");
    rt::m(cp, "label", cp_label as *const (), "@@:");
    rt::m(cp, "maxTotalThreadsPerThreadgroup", cp_max as *const (), "Q@:");
    rt::m(cp, "threadExecutionWidth", cp_width as *const (), "Q@:");
    rt::m(cp, "staticThreadgroupMemoryLength", cp_tg as *const (), "Q@:");
    rt::m(cp, "supportIndirectCommandBuffers", dev_false as *const (), "B@:");

    let rp = rt::class("MTLRenderPipelineState");
    rt::m(rp, "device", ret_dev as *const (), "@@:");
    rt::m(rp, "label", rp_label as *const (), "@@:");
    rt::m(rp, "maxTotalThreadsPerThreadgroup", dev_max_tg_threads_u64 as *const (), "Q@:");
    rt::m(rp, "supportIndirectCommandBuffers", dev_false as *const (), "B@:");

    rt::bag_class("MTLComputePipelineReflection", &[("arguments", K::C, 0), ("bindings", K::C, 0)]);
    rt::bag_class("MTLRenderPipelineReflection", &[("vertexArguments", K::C, 0), ("fragmentArguments", K::C, 0), ("vertexBindings", K::C, 0), ("fragmentBindings", K::C, 0)]);
}

unsafe extern "C" fn dev_max_tg_threads_u64(_: u64, _: u64) -> u64 {
    vk::gpu().map(|g| g.caps.lim32(vk::lim::WORKGROUP_INVOCATIONS) as u64).unwrap_or(1024)
}
unsafe extern "C" fn cp_label(this: u64, _: u64) -> u64 {
    rt::get::<ComputePipeline>(this).map(|p| rt::nsstr(&p.func.name)).unwrap_or(0)
}
unsafe extern "C" fn cp_max(this: u64, _: u64) -> u64 {
    rt::get::<ComputePipeline>(this).map(|p| p.max_threads).unwrap_or(1024)
}
unsafe extern "C" fn cp_width(this: u64, _: u64) -> u64 {
    rt::get::<ComputePipeline>(this).map(|p| p.exec_width).unwrap_or(32)
}
unsafe extern "C" fn cp_tg(this: u64, _: u64) -> u64 {
    rt::get::<ComputePipeline>(this).map(|p| p.static_tg_mem).unwrap_or(0)
}
unsafe extern "C" fn rp_label(this: u64, _: u64) -> u64 {
    rt::get::<RenderPipeline>(this).map(|p| rt::nsstr(&p.desc.label)).unwrap_or(0)
}

fn build_cps(func_id: u64, refl_out: *mut u64, err: *mut u64) -> u64 {
    let Some(fs) = rt::get::<FunctionState>(func_id) else {
        rt::set_error(err, "MTLLibraryErrorDomain", 5, "nil compute function");
        return 0;
    };
    if fs.func.spirv.is_empty() {
        rt::set_error(err, "MTLLibraryErrorDomain", 3, "compute function has no SPIR-V");
        return 0;
    }
    if vk::gpu().is_none() {
        rt::set_error(err, "MTLLibraryErrorDomain", 1, "no Vulkan device");
        return 0;
    }
    match pipeline::create_compute_pipeline(fs.func.clone()) {
        Ok(cp) => {
            if !refl_out.is_null() {
                let r = rt::autorelease(rt::fresh("MTLComputePipelineReflection"));
                rt::set_raw(r, "arguments", rt::retain(rt::ns_array(&[])));
                rt::set_raw(r, "bindings", rt::retain(rt::ns_array(&[])));
                unsafe { *refl_out = r };
            }
            let id = rt::fresh("MTLComputePipelineState");
            rt::put(id, cp);
            id
        }
        Err(e) => {
            if std::env::var_os("OBUNTU_MAC_MSL_DEBUG").is_some() {
                eprintln!("[msl-err] {e}");
            }
            rt::set_error(err, "MTLLibraryErrorDomain", 3, &e);
            0
        }
    }
}

fn build_rps(desc: u64, refl_out: *mut u64, err: *mut u64) -> u64 {
    let vs_id = rt::obj(desc, "vertexFunction");
    let fs_id = rt::obj(desc, "fragmentFunction");
    let Some(vs_st) = rt::get::<FunctionState>(vs_id) else {
        rt::set_error(err, "MTLLibraryErrorDomain", 5, "render pipeline requires a vertexFunction");
        return 0;
    };
    let fs_fn = rt::get::<FunctionState>(fs_id).map(|f| f.func.clone());

    let colors_arr = rt::obj(desc, "colorAttachments");
    let nc = rt::elem_count(colors_arr).min(8);
    let mut color_attachments = Vec::new();
    for i in 0..nc {
        let a = rt::elem_if(colors_arr, i);
        if a == 0 {
            continue;
        }
        let mtl_fmt = rt::u(a, "pixelFormat");
        if mtl_fmt == 0 {
            continue;
        }
        let vk_format = fmt::by_mtl(mtl_fmt).map(|p| p.vk).unwrap_or(37);
        color_attachments.push(ColorBlendDesc {
            vk_format,
            blend_enable: rt::bv(a, "blendingEnabled"),
            src_color: pipeline::mtl_blend_factor(rt::u(a, "sourceRGBBlendFactor")),
            dst_color: pipeline::mtl_blend_factor(rt::u(a, "destinationRGBBlendFactor")),
            color_op: pipeline::mtl_blend_op(rt::u(a, "rgbBlendOperation")),
            src_alpha: pipeline::mtl_blend_factor(rt::u(a, "sourceAlphaBlendFactor")),
            dst_alpha: pipeline::mtl_blend_factor(rt::u(a, "destinationAlphaBlendFactor")),
            alpha_op: pipeline::mtl_blend_op(rt::u(a, "alphaBlendOperation")),
            write_mask: pipeline::mtl_write_mask(rt::u(a, "writeMask")),
        });
    }
    let dfmt = rt::u(desc, "depthAttachmentPixelFormat");
    let sfmt = rt::u(desc, "stencilAttachmentPixelFormat");
    let depth_vk_format = if dfmt != 0 { fmt::by_mtl(dfmt).map(|p| p.vk).unwrap_or(0) } else { 0 };
    let stencil_vk_format = if sfmt != 0 { fmt::by_mtl(sfmt).map(|p| p.vk).unwrap_or(0) } else { 0 };
    let (vertex_bindings, vertex_attrs) = pipeline::parse_vertex_descriptor(rt::obj(desc, "vertexDescriptor"));
    let sample_count = (rt::u(desc, "rasterSampleCount").max(rt::u(desc, "sampleCount")) as u32).max(1);

    let rdesc = RenderPipeDesc {
        vs: vs_st.func.clone(),
        fs: fs_fn,
        color_attachments,
        depth_vk_format,
        stencil_vk_format,
        sample_count,
        rasterization_enabled: rt::bv(desc, "rasterizationEnabled"),
        alpha_to_coverage: rt::bv(desc, "alphaToCoverageEnabled"),
        alpha_to_one: rt::bv(desc, "alphaToOneEnabled"),
        vertex_attrs,
        vertex_bindings,
        label: rt::text(rt::obj(desc, "label")),
    };

    if vk::gpu().is_none() {
        rt::set_error(err, "MTLLibraryErrorDomain", 1, "no Vulkan device");
        return 0;
    }

    let dbg_label = rdesc.label.clone();
    match RenderPipeline::create(rdesc) {
        Ok(rp) => {
            if !refl_out.is_null() {
                let r = rt::autorelease(rt::fresh("MTLRenderPipelineReflection"));
                unsafe { *refl_out = r };
            }
            let id = rt::fresh("MTLRenderPipelineState");
            rt::put(id, rp);
            id
        }
        Err(e) => {
            if std::env::var_os("OBUNTU_MAC_MSL_DEBUG").is_some() {
                eprintln!("[msl-err] PSO {dbg_label:?} failed: {e}");
            }
            rt::set_error(err, "MTLLibraryErrorDomain", 3, &e);
            0
        }
    }
}

unsafe extern "C" fn dev_cps_fn(_: u64, _: u64, func: u64, err: *mut u64) -> u64 {
    build_cps(func, std::ptr::null_mut(), err)
}
unsafe extern "C" fn dev_cps_fn_refl(_: u64, _: u64, func: u64, _opts: u64, refl: *mut u64, err: *mut u64) -> u64 {
    build_cps(func, refl, err)
}
unsafe extern "C" fn dev_cps_desc(_: u64, _: u64, desc: u64, _opts: u64, refl: *mut u64, err: *mut u64) -> u64 {
    build_cps(rt::obj(desc, "computeFunction"), refl, err)
}
unsafe extern "C" fn dev_cps_fn_async(_: u64, _: u64, func: u64, handler: u64) {
    let Some(blk) = Block::new(handler) else { return };
    let mut err = 0u64;
    let p = build_cps(func, std::ptr::null_mut(), &mut err);
    blk.call(&[p, err]);
    if p != 0 { rt::release(p); }
}
unsafe extern "C" fn dev_cps_fn_opt_async(_: u64, _: u64, func: u64, _opts: u64, handler: u64) {
    let Some(blk) = Block::new(handler) else { return };
    let mut err = 0u64;
    let mut refl = 0u64;
    let p = build_cps(func, &mut refl, &mut err);
    blk.call(&[p, refl, err]);
    if p != 0 { rt::release(p); }
}
unsafe extern "C" fn dev_cps_desc_async(_: u64, _: u64, desc: u64, _opts: u64, handler: u64) {
    let Some(blk) = Block::new(handler) else { return };
    let mut err = 0u64;
    let mut refl = 0u64;
    let p = build_cps(rt::obj(desc, "computeFunction"), &mut refl, &mut err);
    blk.call(&[p, refl, err]);
    if p != 0 { rt::release(p); }
}
unsafe extern "C" fn dev_rps_desc(_: u64, _: u64, desc: u64, err: *mut u64) -> u64 {
    build_rps(desc, std::ptr::null_mut(), err)
}
unsafe extern "C" fn dev_rps_desc_refl(_: u64, _: u64, desc: u64, _opts: u64, refl: *mut u64, err: *mut u64) -> u64 {
    build_rps(desc, refl, err)
}
unsafe extern "C" fn dev_rps_desc_async(_: u64, _: u64, desc: u64, handler: u64) {
    let Some(blk) = Block::new(handler) else { return };
    let mut err = 0u64;
    let p = build_rps(desc, std::ptr::null_mut(), &mut err);
    blk.call(&[p, err]);
    if p != 0 { rt::release(p); }
}
unsafe extern "C" fn dev_rps_desc_opt_async(_: u64, _: u64, desc: u64, _opts: u64, handler: u64) {
    let Some(blk) = Block::new(handler) else { return };
    let mut err = 0u64;
    let mut refl = 0u64;
    let p = build_rps(desc, &mut refl, &mut err);
    blk.call(&[p, refl, err]);
    if p != 0 { rt::release(p); }
}

// ---- Fences & Timeline Semaphore Events ----

unsafe extern "C" fn dev_new_fence(_: u64, _: u64) -> u64 {
    let id = rt::fresh("MTLFence");
    rt::put(id, FenceState { label: Mutex::new(0) });
    id
}
unsafe extern "C" fn dev_new_event(_: u64, _: u64) -> u64 {
    let sem = if vk::gpu().is_some() { gpu::create_timeline(0).unwrap_or(0) } else { 0 };
    let id = rt::fresh("MTLEvent");
    rt::put(id, EventState { sem, sw_val: Mutex::new(0), label: Mutex::new(0) });
    id
}
unsafe extern "C" fn dev_new_shared_event(_: u64, _: u64) -> u64 {
    let sem = if vk::gpu().is_some() { gpu::create_timeline(0).unwrap_or(0) } else { 0 };
    let id = rt::fresh("MTLSharedEvent");
    rt::put(id, EventState { sem, sw_val: Mutex::new(0), label: Mutex::new(0) });
    id
}
unsafe extern "C" fn dev_new_shared_event_h(this: u64, sel: u64, _h: u64) -> u64 {
    dev_new_shared_event(this, sel)
}

fn reg_sync() {
    let f = rt::class("MTLFence");
    rt::m(f, "device", ret_dev as *const (), "@@:");
    rt::m(f, "label", fence_label as *const (), "@@:");
    rt::m(f, "setLabel:", fence_set_label as *const (), "v@:@");

    let e = rt::class("MTLEvent");
    rt::m(e, "device", ret_dev as *const (), "@@:");
    rt::m(e, "label", ev_label as *const (), "@@:");
    rt::m(e, "setLabel:", ev_set_label as *const (), "v@:@");

    let se = rt::class_sub("MTLSharedEvent", e);
    rt::m(se, "signaledValue", ev_get as *const (), "Q@:");
    rt::m(se, "setSignaledValue:", ev_set as *const (), "v@:Q");
    rt::m(se, "notifyListener:atValue:block:", ev_notify as *const (), "v@:@Q@?");
    rt::m(se, "waitUntilSignaledValue:timeoutMS:", ev_wait_ms as *const (), "B@:QQ");
    rt::m(se, "newSharedEventHandle", ev_handle as *const (), "@@:");

    let l = rt::class("MTLSharedEventListener");
    rt::m(l, "initWithDispatchQueue:", ret_self_1 as *const (), "@@:@");
    rt::class("MTLSharedEventHandle");
}

unsafe extern "C" fn ret_self_1(this: u64, _: u64, _: u64) -> u64 { this }
unsafe extern "C" fn fence_label(this: u64, _: u64) -> u64 { rt::get::<FenceState>(this).map(|f| *lock(&f.label)).unwrap_or(0) }
unsafe extern "C" fn fence_set_label(this: u64, _: u64, l: u64) {
    if let Some(f) = rt::get::<FenceState>(this) {
        let mut g = lock(&f.label);
        let old = *g;
        *g = rt::copy_obj(l);
        rt::release(old);
    }
}
unsafe extern "C" fn ev_label(this: u64, _: u64) -> u64 { rt::get::<EventState>(this).map(|e| *lock(&e.label)).unwrap_or(0) }
unsafe extern "C" fn ev_set_label(this: u64, _: u64, l: u64) {
    if let Some(e) = rt::get::<EventState>(this) {
        let mut g = lock(&e.label);
        let old = *g;
        *g = rt::copy_obj(l);
        rt::release(old);
    }
}
unsafe extern "C" fn ev_get(this: u64, _: u64) -> u64 {
    let Some(e) = rt::get::<EventState>(this) else { return 0 };
    if e.sem != 0 && vk::gpu().is_some() {
        gpu::semaphore_value(e.sem)
    } else {
        *lock(&e.sw_val)
    }
}
unsafe extern "C" fn ev_set(this: u64, _: u64, v: u64) {
    let Some(e) = rt::get::<EventState>(this) else { return };
    *lock(&e.sw_val) = v;
    if e.sem != 0 && vk::gpu().is_some() {
        gpu::semaphore_signal(e.sem, v);
    }
}
unsafe extern "C" fn ev_wait_ms(this: u64, _: u64, v: u64, ms: u64) -> u8 {
    let Some(e) = rt::get::<EventState>(this) else { return 0 };
    if e.sem != 0 && vk::gpu().is_some() {
        let ns = ms.saturating_mul(1_000_000);
        u8::from(gpu::semaphore_wait(e.sem, v, ns))
    } else {
        u8::from(*lock(&e.sw_val) >= v)
    }
}
unsafe extern "C" fn ev_notify(this: u64, _: u64, _listener: u64, v: u64, block: u64) {
    let Some(e) = rt::get::<EventState>(this) else { return };
    let Some(blk) = Block::new(block) else { return };
    let this_ret = rt::retain(this);
    let sem = e.sem;
    std::thread::Builder::new().name("metal-event-notify".into()).spawn(move || {
        crate::frameworks::tsd::ensure();
        if sem != 0 && vk::gpu().is_some() {
            gpu::semaphore_wait(sem, v, u64::MAX);
        }
        blk.call(&[this_ret, v]);
        rt::release(this_ret);
    }).ok();
}
unsafe extern "C" fn ev_handle(_: u64, _: u64) -> u64 { rt::fresh("MTLSharedEventHandle") }

// ---- Argument Encoder ----

fn make_arg_encoder(slots: usize) -> u64 {
    let id = rt::fresh("MTLArgumentEncoder");
    rt::put(id, ArgEncoderState {
        max_slot: slots.max(1),
        target_buf: Mutex::new(None),
        label: Mutex::new(0),
    });
    id
}

unsafe extern "C" fn dev_new_arg_enc(_: u64, _: u64, args: u64) -> u64 {
    let items = rt::ns_array_items(args);
    let mut max_slot = 0usize;
    for a in items {
        let idx = rt::u(a, "index") as usize;
        let len = (rt::u(a, "arrayLength") as usize).max(1);
        max_slot = max_slot.max(idx + len);
    }
    make_arg_encoder(max_slot.max(1))
}

fn reg_arg_encoder() {
    let c = rt::class("MTLArgumentEncoder");
    rt::m(c, "device", ret_dev as *const (), "@@:");
    rt::m(c, "label", ae_label as *const (), "@@:");
    rt::m(c, "setLabel:", ae_set_label as *const (), "v@:@");
    rt::m(c, "encodedLength", ae_len as *const (), "Q@:");
    rt::m(c, "alignment", ae_align as *const (), "Q@:");
    rt::m(c, "setArgumentBuffer:offset:", ae_set_ab as *const (), "v@:@Q");
    rt::m(c, "setArgumentBuffer:startOffset:arrayElement:", ae_set_ab_elem as *const (), "v@:@QQ");
    rt::m(c, "setBuffer:offset:atIndex:", ae_set_buf as *const (), "v@:@QQ");
    rt::m(c, "setBuffers:offsets:withRange:", ae_set_bufs as *const (), "v@:^@^Q{_NSRange=QQ}");
    rt::m(c, "setTexture:atIndex:", ae_set_tex as *const (), "v@:@Q");
    rt::m(c, "setTextures:withRange:", ae_set_texs as *const (), "v@:^@{_NSRange=QQ}");
    rt::m(c, "setSamplerState:atIndex:", ae_set_samp as *const (), "v@:@Q");
    rt::m(c, "setSamplerStates:withRange:", ae_set_samps as *const (), "v@:^@{_NSRange=QQ}");
    rt::m(c, "constantDataAtIndex:", ae_const_ptr as *const (), "^v@:Q");
}

unsafe extern "C" fn ae_label(this: u64, _: u64) -> u64 {
    rt::get::<ArgEncoderState>(this).map(|a| *lock(&a.label)).unwrap_or(0)
}
unsafe extern "C" fn ae_set_label(this: u64, _: u64, l: u64) {
    if let Some(a) = rt::get::<ArgEncoderState>(this) {
        let mut g = lock(&a.label);
        let old = *g;
        *g = rt::copy_obj(l);
        rt::release(old);
    }
}
unsafe extern "C" fn ae_len(this: u64, _: u64) -> u64 {
    rt::get::<ArgEncoderState>(this).map(|a| (a.max_slot * 8) as u64).unwrap_or(8)
}
unsafe extern "C" fn ae_align(_: u64, _: u64) -> u64 { 8 }
unsafe extern "C" fn ae_set_ab(this: u64, _: u64, buf: u64, off: u64) {
    if let Some(a) = rt::get::<ArgEncoderState>(this) {
        *lock(&a.target_buf) = rt::get::<BufferState>(buf).map(|b| (b, off));
    }
}
unsafe extern "C" fn ae_set_ab_elem(this: u64, _: u64, buf: u64, off: u64, elem: u64) {
    if let Some(a) = rt::get::<ArgEncoderState>(this) {
        let stride = (a.max_slot * 8) as u64;
        *lock(&a.target_buf) = rt::get::<BufferState>(buf).map(|b| (b, off + elem * stride));
    }
}
fn ae_write_u64(this: u64, idx: u64, val: u64) {
    let Some(a) = rt::get::<ArgEncoderState>(this) else { return };
    let g = lock(&a.target_buf);
    if let Some((b, off)) = g.as_ref() {
        let pos = (*off as usize) + (idx as usize) * 8;
        if !b.ptr.is_null() && pos + 8 <= b.len {
            unsafe { *(b.ptr.add(pos) as *mut u64) = val };
        }
    }
}
unsafe extern "C" fn ae_set_buf(this: u64, _: u64, buf: u64, off: u64, idx: u64) {
    let addr = rt::get::<BufferState>(buf).map(|b| b.addr.wrapping_add(off)).unwrap_or(0);
    ae_write_u64(this, idx, addr);
}
unsafe extern "C" fn ae_set_bufs(this: u64, _: u64, bufs: *const u64, offs: *const u64, rng: cmd::NsRange) {
    if bufs.is_null() {
        return;
    }
    for k in 0..rng.length {
        let b = unsafe { *bufs.add(k as usize) };
        let o = if offs.is_null() { 0 } else { unsafe { *offs.add(k as usize) } };
        let addr = rt::get::<BufferState>(b).map(|bs| bs.addr.wrapping_add(o)).unwrap_or(0);
        ae_write_u64(this, rng.location + k, addr);
    }
}
unsafe extern "C" fn ae_set_tex(this: u64, _: u64, tex: u64, idx: u64) {
    let slot = rt::get::<TextureState>(tex).map(|t| t.sampled_slot as u64).unwrap_or(0);
    ae_write_u64(this, idx, slot);
}
unsafe extern "C" fn ae_set_texs(this: u64, _: u64, texs: *const u64, rng: cmd::NsRange) {
    if texs.is_null() {
        return;
    }
    for k in 0..rng.length {
        let t = unsafe { *texs.add(k as usize) };
        let slot = rt::get::<TextureState>(t).map(|ts| ts.sampled_slot as u64).unwrap_or(0);
        ae_write_u64(this, rng.location + k, slot);
    }
}
unsafe extern "C" fn ae_set_samp(this: u64, _: u64, samp: u64, idx: u64) {
    let slot = rt::get::<SamplerState>(samp).map(|s| s.slot as u64).unwrap_or(0);
    ae_write_u64(this, idx, slot);
}
unsafe extern "C" fn ae_set_samps(this: u64, _: u64, samps: *const u64, rng: cmd::NsRange) {
    if samps.is_null() {
        return;
    }
    for k in 0..rng.length {
        let s = unsafe { *samps.add(k as usize) };
        let slot = rt::get::<SamplerState>(s).map(|ss| ss.slot as u64).unwrap_or(0);
        ae_write_u64(this, rng.location + k, slot);
    }
}
unsafe extern "C" fn ae_const_ptr(this: u64, _: u64, idx: u64) -> u64 {
    let Some(a) = rt::get::<ArgEncoderState>(this) else { return 0 };
    let g = lock(&a.target_buf);
    if let Some((b, off)) = g.as_ref() {
        let pos = (*off as usize) + (idx as usize) * 8;
        if !b.ptr.is_null() && pos < b.len {
            return unsafe { b.ptr.add(pos) as u64 };
        }
    }
    0
}

// ---- Residency Set ----

unsafe extern "C" fn dev_new_residency(_: u64, _: u64, desc: u64, _err: *mut u64) -> u64 {
    let id = rt::fresh("MTLResidencySet");
    rt::put(id, ResidencySetState {
        allocations: Mutex::new(Vec::new()),
        label: Mutex::new(rt::copy_obj(rt::obj(desc, "label"))),
    });
    id
}

fn reg_residency() {
    let c = rt::class("MTLResidencySet");
    rt::m(c, "device", ret_dev as *const (), "@@:");
    rt::m(c, "addAllocation:", res_add as *const (), "v@:@");
    rt::m(c, "removeAllocation:", res_rem as *const (), "v@:@");
    rt::m(c, "removeAllAllocations", res_clear as *const (), "v@:");
    rt::m(c, "commit", buf_noop0 as *const (), "v@:");
    rt::m(c, "requestResidency", buf_noop0 as *const (), "v@:");
    rt::m(c, "endResidency", buf_noop0 as *const (), "v@:");
    rt::m(c, "allocationCount", res_count as *const (), "Q@:");
}
unsafe extern "C" fn res_add(this: u64, _: u64, a: u64) {
    if let Some(r) = rt::get::<ResidencySetState>(this) {
        let mut g = lock(&r.allocations);
        if a != 0 && !g.contains(&a) { g.push(rt::retain(a)); }
    }
}
unsafe extern "C" fn res_rem(this: u64, _: u64, a: u64) {
    if let Some(r) = rt::get::<ResidencySetState>(this) {
        let mut g = lock(&r.allocations);
        if let Some(p) = g.iter().position(|x| *x == a) {
            let old = g.remove(p);
            rt::release(old);
        }
    }
}
unsafe extern "C" fn res_clear(this: u64, _: u64) {
    if let Some(r) = rt::get::<ResidencySetState>(this) {
        for old in lock(&r.allocations).drain(..) { rt::release(old); }
    }
}
unsafe extern "C" fn res_count(this: u64, _: u64) -> u64 {
    rt::get::<ResidencySetState>(this).map(|r| lock(&r.allocations).len() as u64).unwrap_or(0)
}

// ---- C entry points & constants ----

pub fn lookup(n: &str) -> Option<u64> {
    Some(match n {
        "MTLCreateSystemDefaultDevice" => MTLCreateSystemDefaultDevice as *const () as u64,
        "MTLCopyAllDevices" => MTLCopyAllDevices as *const () as u64,
        "MTLCopyAllDevicesWithObserver" => MTLCopyAllDevicesWithObserver as *const () as u64,
        "MTLRemoveDeviceObserver" => MTLRemoveDeviceObserver as *const () as u64,
        _ => return const_sym(n),
    })
}

fn const_sym(n: &str) -> Option<u64> {
    let text = match n {
        "MTLDeviceWasRemovedNotification" => "MTLDeviceWasRemovedNotification",
        "MTLDeviceRemovalRequestedNotification" => "MTLDeviceRemovalRequestedNotification",
        "MTLLibraryErrorDomain" => "MTLLibraryErrorDomain",
        "MTLCommandBufferErrorDomain" => "MTLCommandBufferErrorDomain",
        "MTLCommandBufferEncoderInfoErrorKey" => "MTLCommandBufferEncoderInfoErrorKey",
        "MTLCaptureErrorDomain" => "MTLCaptureErrorDomain",
        "MTLCommonCounterTimestamp" => "timestamp",
        "MTLCommonCounterSetTimestamp" => "timestamp",
        "MTLCommonCounterTessellationInputPatches" => "tessellationInputPatches",
        "MTLCommonCounterVertexInvocations" => "vertexInvocations",
        "MTLCommonCounterPostTessellationVertexInvocations" => "postTessellationVertexInvocations",
        "MTLCommonCounterClipperInvocations" => "clipperInvocations",
        "MTLCommonCounterClipperPrimitivesOut" => "clipperPrimitivesOut",
        "MTLCommonCounterFragmentInvocations" => "fragmentInvocations",
        "MTLCommonCounterFragmentsPassed" => "fragmentsPassed",
        "MTLCommonCounterComputeKernelInvocations" => "computeKernelInvocations",
        "MTLCommonCounterTotalCycles" => "totalCycles",
        "MTLCommonCounterVertexCycles" => "vertexCycles",
        "MTLCommonCounterTessellationCycles" => "tessellationCycles",
        "MTLCommonCounterPostTessellationVertexCycles" => "postTessellationVertexCycles",
        "MTLCommonCounterFragmentCycles" => "fragmentCycles",
        "MTLCommonCounterRenderTargetWriteCycles" => "renderTargetWriteCycles",
        "MTLCommonCounterSetStageUtilization" => "stageUtilization",
        "MTLCommonCounterSetStatistic" => "statistic",
        _ => return None,
    };
    Some(string_cell(text))
}

fn string_cell(text: &str) -> u64 {
    use std::sync::atomic::AtomicU64;
    static CELLS: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
    let mut g = lock(CELLS.get_or_init(|| Mutex::new(HashMap::new())));
    if let Some(a) = g.get(text) {
        return *a;
    }
    let cell: &'static AtomicU64 = Box::leak(Box::new(AtomicU64::new(bridge::str_immortal(text) as u64)));
    let addr = cell as *const AtomicU64 as u64;
    g.insert(text.to_string(), addr);
    addr
}

unsafe extern "C" fn MTLCreateSystemDefaultDevice() -> u64 {
    let dev = system_device();
    rt::retain(dev)
}
unsafe extern "C" fn MTLCopyAllDevices() -> u64 {
    let dev = system_device();
    // Copy-rule: caller owns the returned NSArray (+1), and arr_new retains `dev`.
    bridge::arr_new(&[dev as CFTypeRef], false) as u64
}
unsafe extern "C" fn MTLCopyAllDevicesWithObserver(observer: *mut u64, _h: u64) -> u64 {
    if !observer.is_null() {
        unsafe { *observer = rt::fresh("NSObject") };
    }
    MTLCopyAllDevices()
}
unsafe extern "C" fn MTLRemoveDeviceObserver(_observer: u64) {}

// ---- Public helpers for QuartzCore, CoreVideo & tests ----

/// RGBA8 readback of a texture (directly from the Vulkan image when present).
pub fn texture_rgba(id: u64) -> Option<(u32, u32, Vec<u8>)> {
    let t = rt::get::<TextureState>(id)?;
    Some((t.width, t.height, t.read_rgba8()))
}

pub fn buffer_slice(id: u64) -> Option<(*mut u8, usize)> {
    let b = rt::get::<BufferState>(id)?;
    Some((b.ptr, b.len))
}

pub fn texture_write(id: u64, src: *const u8, bpr: usize, w: u32, h: u32) {
    if src.is_null() {
        return;
    }
    let Some(t) = rt::get::<TextureState>(id) else { return };
    let r = MtlRegion {
        origin: MtlOrigin::default(),
        size: MtlSize { w: w.min(t.width) as u64, h: h.min(t.height) as u64, d: 1 },
    };
    t.upload_region(r, 0, 0, src, bpr as u64, 0);
}
