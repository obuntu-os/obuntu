//! Metal, implemented on Vulkan 1.3.
//!
//! `MTLCreateSystemDefaultDevice` selects the strongest Vulkan GPU (discrete
//! NVIDIA RTX / AMD first, Intel iGPU second). Shaders compile from MSL source
//! (`msl`) or Apple AIR metallib bitcode (`air`) into SPIR-V 1.5 with on-disk
//! caching in `~/.cache/obuntu-mac/shaders/`. Render passes use Vulkan 1.3
//! dynamic rendering and timeline semaphores; `CAMetalLayer` drawables are
//! backed by IOSurface + Vulkan images readable by AppKit.

#![allow(non_snake_case, dead_code, unused_imports)]

pub mod abi;
pub mod air;
pub mod cmd;
pub mod fmt;
pub mod gpu;
pub mod msl;
pub mod obj;
pub mod pipeline;
pub mod rt;
pub mod shader_cache;
pub mod spirv;
pub mod spirv_builder;
pub mod vk;

pub use air::AIR_COVERAGE;
pub use obj::system_device;

use crate::frameworks::objc;
use std::sync::Once;

pub fn ensure() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        crate::frameworks::foundation::ensure();
        obj::register();
    });
}

pub fn resolve(name: &str) -> Option<u64> {
    ensure();
    if let Some(n) = name.strip_prefix("_OBJC_CLASS_$_") {
        let c = objc::class_by_name(n);
        return (c != 0).then_some(c);
    }
    if let Some(n) = name.strip_prefix("_OBJC_METACLASS_$_") {
        let c = objc::class_by_name(n);
        return (c != 0).then_some(objc::class_metaclass(c));
    }
    obj::lookup(name.strip_prefix('_').unwrap_or(name))
}

pub fn gpu_name() -> Option<String> {
    vk::info().map(|i| i.name.clone())
}

#[cfg(test)]
mod gpu_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frameworks::corefoundation::cf::bridge;
    use crate::frameworks::objc;

    fn send_replace_region(tex: u64, r: obj::MtlRegion, level: u64, bytes: *const u8, bpr: u64) {
        let sel = objc::selector("replaceRegion:mipmapLevel:withBytes:bytesPerRow:");
        let f: unsafe extern "C" fn(u64, u64, obj::MtlRegion, u64, *const u8, u64) =
            unsafe { std::mem::transmute(objc::resolve("_objc_msgSend").unwrap()) };
        unsafe { f(tex, sel, r, level, bytes, bpr) };
    }

    fn send_get_bytes(tex: u64, dst: *mut u8, bpr: u64, r: obj::MtlRegion, level: u64) {
        let sel = objc::selector("getBytes:bytesPerRow:fromRegion:mipmapLevel:");
        let f: unsafe extern "C" fn(u64, u64, *mut u8, u64, obj::MtlRegion, u64) =
            unsafe { std::mem::transmute(objc::resolve("_objc_msgSend").unwrap()) };
        unsafe { f(tex, sel, dst, bpr, r, level) };
    }

    #[test]
    fn vulkan_caps_are_sane() {
        let Some(g) = vk::gpu() else { return };
        let c = &g.caps;
        eprintln!(
            "caps: {} api {:#x} drv {} sub {} 2d {} wg {} shared {} push {} uab_img {} uab_samp {} maxbuf {} heaps {:?} pci {:?} f16 {} i8 {} bda {} dr {} tl {} nulld {} rt {}",
            g.info.name, c.api, c.driver_name, c.subgroup_size,
            c.lim32(vk::lim::IMAGE_2D), c.lim32(vk::lim::WORKGROUP_INVOCATIONS),
            c.lim32(vk::lim::SHARED_MEMORY), c.lim32(vk::lim::PUSH_CONSTANTS),
            c.uab_sampled_images, c.uab_samplers, c.max_buffer_size, c.heaps, c.pci,
            c.float16, c.int8, c.bda, c.dynamic_rendering, c.timeline, c.null_descriptor, c.ray_tracing
        );
        assert!(c.lim32(vk::lim::IMAGE_2D) >= 4096);
        assert!(c.lim32(vk::lim::WORKGROUP_INVOCATIONS) >= 128);
        assert!(c.limf(vk::lim::POINT_SIZE_RANGE) >= 0.0);
    }

    #[test]
    fn metallib_add_translates_and_runs_on_gpu() {
        ensure();
        let bc = air::encode_add_kernel();
        let func = air::MetalFunc { name: "add_i32".into(), kind: 3, local: [1, 1, 1], bitcode: bc.clone() };
        let lib_bytes = air::write_metallib(&[func]);
        let again = air::read_metallib(&lib_bytes);
        assert_eq!(again[0].name, "add_i32");
        let spirv = air::translate_cached(&again[0]).expect("translate");
        assert_eq!(spirv[0], 0x07230203);
        let cached = air::translate_cached(&again[0]).expect("cache hit");
        assert_eq!(spirv, cached);
        let Some(gpu) = vk::gpu() else {
            eprintln!("no vulkan device; skipped GPU dispatch");
            return;
        };
        eprintln!("metal gpu: {}", gpu.info.name);
        let n = 64usize;
        let a = gpu.buffer(n * 4, 0x20).unwrap();
        let b = gpu.buffer(n * 4, 0x20).unwrap();
        let o = gpu.buffer(n * 4, 0x20).unwrap();
        for i in 0..n {
            unsafe {
                *(a.ptr.add(i * 4) as *mut u32) = i as u32;
                *(b.ptr.add(i * 4) as *mut u32) = 10;
            }
        }
        gpu.dispatch(&spirv, &[a.buffer, b.buffer, o.buffer], &[], [n as u32, 1, 1]).expect("dispatch");
        for i in 0..n {
            let v = unsafe { *(o.ptr.add(i * 4) as *const u32) };
            assert_eq!(v, i as u32 + 10, "element {i}");
        }
    }

    #[test]
    fn buffer_and_texture_round_trip() {
        ensure();
        let dev = obj::system_device();
        assert_ne!(dev, 0);
        let buf = unsafe { objc::msg_send(dev, "newBufferWithLength:options:", &[256u64, 0]) };
        assert_ne!(buf, 0);
        let ptr = unsafe { objc::msg_send(buf, "contents", &[]) } as *mut u8;
        assert!(!ptr.is_null());
        unsafe { ptr.write(0x5a) };
        assert_eq!(unsafe { *ptr }, 0x5a);
        let desc = unsafe {
            objc::msg_send(
                objc::class_by_name("MTLTextureDescriptor"),
                "texture2DDescriptorWithPixelFormat:width:height:mipmapped:",
                &[70u64, 4, 4, 0],
            )
        };
        let tex = unsafe { objc::msg_send(dev, "newTextureWithDescriptor:", &[desc]) };
        let mut src = [0u8; 64];
        for (i, p) in src.chunks_exact_mut(4).enumerate() {
            p.copy_from_slice(&[i as u8, 0, 0, 255]);
        }
        let region = obj::MtlRegion {
            origin: obj::MtlOrigin { x: 0, y: 0, z: 0 },
            size: obj::MtlSize { w: 4, h: 4, d: 1 },
        };
        send_replace_region(tex, region, 0, src.as_ptr(), 16);
        let mut dst = [0u8; 64];
        send_get_bytes(tex, dst.as_mut_ptr(), 16, region, 0);
        assert_eq!(dst[0], 0);
        assert_eq!(dst[3], 255);
        assert_eq!(dst[4], 1);
        if vk::gpu().is_some() {
            let a = unsafe { objc::msg_send(dev, "newBufferWithLength:options:", &[16u64, 0]) };
            let b = unsafe { objc::msg_send(dev, "newBufferWithLength:options:", &[16u64, 0]) };
            let ap = unsafe { objc::msg_send(a, "contents", &[]) } as *mut u8;
            unsafe { std::ptr::write_bytes(ap, 0x11, 16) };
            let q = unsafe { objc::msg_send(dev, "newCommandQueue", &[]) };
            let cmd = unsafe { objc::msg_send(q, "commandBuffer", &[]) };
            let blit = unsafe { objc::msg_send(cmd, "blitCommandEncoder", &[]) };
            unsafe { objc::msg_send(blit, "copyFromBuffer:sourceOffset:toBuffer:destinationOffset:size:", &[a, 0, b, 0, 16]) };
            unsafe { objc::msg_send(blit, "endEncoding", &[]) };
            unsafe { objc::msg_send(cmd, "commit", &[]) };
            unsafe { objc::msg_send(cmd, "waitUntilCompleted", &[]) };
            let bp = unsafe { objc::msg_send(b, "contents", &[]) } as *mut u8;
            assert_eq!(unsafe { *bp }, 0x11, "GPU blit");
        }
        let _ = bridge::str_new;
    }
}
