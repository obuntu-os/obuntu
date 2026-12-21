//! Zero-copy Metal -> Vulkan 1.3 + real MSL->SPIR-V compiler & disk shader cache +
//! NVDEC/VA-API VideoToolbox bridge + live Wayland frame presentation hook.

#[cfg(test)]
mod render_tests;
pub mod fmt;
pub mod metal;
mod metal_props;
pub mod metallib;
pub mod msl_parse;
pub mod msl_spirv;
mod objc_encoders;
pub mod objc_metal;
mod objc_state;
pub mod spirv;
pub mod video;
pub mod vk_exec;
mod vk_sys;
pub mod vulkan;

use std::collections::HashMap;
use std::sync::atomic::Ordering;

pub use metal::{
    compile_msl_stub_to_spirv, default_metal_device, latest_presented_frame, mtl_buffer_contents,
    mtl_command_buffer_commit, mtl_command_queue_command_buffer, mtl_create_system_default_device,
    mtl_device_new_buffer, mtl_device_new_command_queue, mtl_device_new_pipeline,
    mtl_device_new_texture_2d, publish_presented_frame, register_present_callback, MTLBuffer,
    MTLCommandBuffer, MTLCommandQueue, MTLRenderPipelineState, MTLTexture, MetalDeviceHandle,
    PresentCallback, SpirvDiskCache,
};
pub use msl_spirv::{compile_msl_entry, compile_msl_library, CompiledShader};
pub use video::{
    iosurface_create, iosurface_create_mach_port, iosurface_get_alloc_size,
    iosurface_get_base_address, iosurface_get_base_address_of_plane,
    iosurface_get_bytes_per_element, iosurface_get_bytes_per_element_of_plane,
    iosurface_get_bytes_per_row, iosurface_get_bytes_per_row_of_plane, iosurface_get_height,
    iosurface_get_height_of_plane, iosurface_get_id, iosurface_get_pixel_format,
    iosurface_get_plane_count, iosurface_get_width, iosurface_get_width_of_plane, iosurface_lock,
    iosurface_lookup_from_mach_port, iosurface_unlock, probe_video_decoders,
    vt_decompression_session_create, vt_decompression_session_decode_frame,
    vt_decompression_session_invalidate, vt_is_hardware_decode_supported,
    vt_register_supplemental_video_decoder_if_available, HwDecoderBackend, IoSurfaceHandle, VTDecompressionSession,
    VideoDecoderCaps, IOSURFACE_HANDLE_MAGIC, IOSURFACE_SHM_HEADER_BYTES,
};
pub use vulkan::{
    probe_gpu_capabilities, GpuCapabilities, VulkanBufferAlloc, VulkanContext, VulkanDeviceInfo,
    VulkanImageAlloc,
};

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let entries: [(&'static str, usize); 32] = [
        ("_MTLCreateSystemDefaultDevice", objc_metal::objc_system_default_metal_device as *const () as usize),
        ("_MTLDeviceNewCommandQueue", mtl_device_new_command_queue as *const () as usize),
        ("_MTLCommandQueueCommandBuffer", mtl_command_queue_command_buffer as *const () as usize),
        ("_MTLCommandBufferCommit", mtl_command_buffer_commit as *const () as usize),
        ("_MTLDeviceNewBufferWithLength", mtl_device_new_buffer as *const () as usize),
        ("_MTLBufferContents", mtl_buffer_contents as *const () as usize),
        ("_MTLDeviceNewTexture", mtl_device_new_texture_2d as *const () as usize),
        ("_MTLDeviceNewRenderPipelineState", mtl_device_new_pipeline as *const () as usize),
        ("_VTDecompressionSessionCreate", vt_decompression_session_create as *const () as usize),
        ("_VTDecompressionSessionDecodeFrame", vt_decompression_session_decode_frame as *const () as usize),
        ("_VTDecompressionSessionInvalidate", vt_decompression_session_invalidate as *const () as usize),
        ("_VTIsHardwareDecodeSupported", vt_is_hardware_decode_supported as *const () as usize),
        (
            "_VTRegisterSupplementalVideoDecoderIfAvailable",
            vt_register_supplemental_video_decoder_if_available as *const () as usize,
        ),
        ("_IOSurfaceCreate", iosurface_create as *const () as usize),
        ("_IOSurfaceGetWidth", iosurface_get_width as *const () as usize),
        ("_IOSurfaceGetHeight", iosurface_get_height as *const () as usize),
        ("_IOSurfaceGetBytesPerRow", iosurface_get_bytes_per_row as *const () as usize),
        ("_IOSurfaceGetBaseAddress", iosurface_get_base_address as *const () as usize),
        ("_IOSurfaceLock", iosurface_lock as *const () as usize),
        ("_IOSurfaceUnlock", iosurface_unlock as *const () as usize),
        ("_IOSurfaceCreateMachPort", iosurface_create_mach_port as *const () as usize),
        ("_IOSurfaceLookupFromMachPort", iosurface_lookup_from_mach_port as *const () as usize),
        ("_IOSurfaceGetID", iosurface_get_id as *const () as usize),
        ("_IOSurfaceGetPixelFormat", iosurface_get_pixel_format as *const () as usize),
        ("_IOSurfaceGetAllocSize", iosurface_get_alloc_size as *const () as usize),
        ("_IOSurfaceGetBytesPerElement", iosurface_get_bytes_per_element as *const () as usize),
        ("_IOSurfaceGetPlaneCount", iosurface_get_plane_count as *const () as usize),
        ("_IOSurfaceGetWidthOfPlane", iosurface_get_width_of_plane as *const () as usize),
        ("_IOSurfaceGetHeightOfPlane", iosurface_get_height_of_plane as *const () as usize),
        ("_IOSurfaceGetBytesPerRowOfPlane", iosurface_get_bytes_per_row_of_plane as *const () as usize),
        ("_IOSurfaceGetBytesPerElementOfPlane", iosurface_get_bytes_per_element_of_plane as *const () as usize),
        ("_IOSurfaceGetBaseAddressOfPlane", iosurface_get_base_address_of_plane as *const () as usize),
    ];
    for (k, v) in entries {
        syms.insert(k, v);
    }
    syms.entry("_kIOSurfaceIsGlobal").or_insert_with(video::k_iosurface_is_global_slot);
    objc_metal::register_metal_objc_symbols(syms);
}

pub fn record_submission(dev: &MetalDeviceHandle) {
    dev.command_buffers_submitted.fetch_add(1, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;
    use obuntu_abi_foundation::strings::nsstring_from_str;
    use obuntu_abi_objc::dispatch::set_msg_fp_and_rect;
    use obuntu_abi_objc::runtime::{objc_alloc_init, objc_getClass, objc_msgSend};
    use obuntu_abi_objc::selector::intern_sel;
    use std::ffi::{c_char, c_void};
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn vulkan_logical_device_metal_objects_spirv_cache_and_video_decoders_work() {
        let caps = probe_gpu_capabilities();
        assert!(!caps.vulkan_devices.is_empty(), "Host must expose at least one Vulkan GPU");
        assert!(caps.has_nvdec || caps.has_vaapi, "Host must expose NVDEC or VA-API hardware decode");

        let dev_ptr = mtl_create_system_default_device();
        assert!(!dev_ptr.is_null());
        let dev = default_metal_device();
        assert!(dev.vulkan.is_some(), "Vulkan 1.3 logical device + queue must initialize on host GPU");

        // Real Vulkan-backed MTLBuffer + mapped contents write/read
        let mut buf = dev.new_buffer(4096);
        assert!(buf.is_vulkan_backed(), "MTLBuffer must allocate real VkBuffer + VkDeviceMemory");
        let ptr = buf.contents();
        assert!(!ptr.is_null());
        unsafe {
            std::ptr::write_bytes(ptr, 0xAB, 64);
            assert_eq!(*ptr.add(63), 0xAB);
        }

        // Real Vulkan-backed 2D MTLTexture
        let tex = dev.new_texture_2d(256, 256, 80);
        assert!(tex.is_vulkan_backed(), "MTLTexture must allocate real VkImage + VkDeviceMemory");

        // CommandQueue + CommandBuffer submission
        let q = dev.new_command_queue();
        let cb = q.command_buffer();
        cb.record_draw();
        cb.commit(Some(dev));
        assert!(dev.command_buffers_submitted.load(Ordering::Relaxed) >= 1);

        // SPIR-V disk cache miss -> hit
        let tmp_cache = std::env::temp_dir().join("obuntu_spirv_cache_test");
        let _ = std::fs::remove_dir_all(&tmp_cache);
        let cache = SpirvDiskCache::new(&tmp_cache);
        let msl = "vertex float4 vs_main(uint vid [[vertex_id]]) { return float4(0.0, 0.0, 0.0, 1.0); }";
        let (spv1, hit1) = cache.get_or_compile(msl);
        let (spv2, hit2) = cache.get_or_compile(msl);
        assert!(!hit1);
        assert!(hit2);
        assert_eq!(spv1, spv2);
        assert_eq!(spv1[0], 0x0723_0203);
        assert!(spv1.len() > 20, "real MSL compiler must emit full SPIR-V module, got {} words", spv1.len());
        let _ = std::fs::remove_dir_all(&tmp_cache);

        // VideoToolbox: no decoder yet, so sessions are refused (apps fall back to software).
        let mut session_ptr: *mut c_void = 1 as *mut c_void;
        assert_eq!(
            vt_decompression_session_create(
                std::ptr::null(), std::ptr::null(), std::ptr::null(),
                std::ptr::null(), std::ptr::null(), &mut session_ptr
            ),
            -12906
        );
        assert!(session_ptr.is_null());
        assert!(!vt_is_hardware_decode_supported(u32::from_be_bytes(*b"avc1")));

        let surf = iosurface_create(std::ptr::null());
        assert_eq!(iosurface_get_width(surf), 1920);
        assert_eq!(iosurface_get_height(surf), 1080);
        assert_eq!(iosurface_lock(surf, 0, std::ptr::null_mut()), 0);
        assert!(!iosurface_get_base_address(surf).is_null());
        assert_eq!(iosurface_unlock(surf, 0, std::ptr::null_mut()), 0);
        drop(unsafe { Box::from_raw(surf as *mut IoSurfaceHandle) });
    }

    #[test]
    fn metal_device_observer_and_nsstring_globals_work() {
        let mut syms = HashMap::new();
        register_symbols(&mut syms);

        for sym in [
            "_MTLCopyAllDevicesWithObserver",
            "_MTLRemoveDeviceObserver",
            "_MTLCommonCounterSetTimestamp",
            "_MTLCommonCounterTimestamp",
            "_MTLDeviceRemovalRequestedNotification",
            "_MTLDeviceWasRemovedNotification",
        ] {
            assert!(syms.contains_key(sym), "missing Metal symbol {sym}");
        }

        // Verify all 4 globals point to valid NSString* objects
        for (sym, expected) in [
            ("_MTLCommonCounterSetTimestamp", "timestamp"),
            ("_MTLCommonCounterTimestamp", "timestamp"),
            ("_MTLDeviceRemovalRequestedNotification", "MTLDeviceRemovalRequestedNotification"),
            ("_MTLDeviceWasRemovedNotification", "MTLDeviceWasRemovedNotification"),
        ] {
            let slot_addr = syms[sym];
            let nsstr = unsafe { *(slot_addr as *const *const c_void) };
            assert!(!nsstr.is_null(), "{sym} NSString* must be non-null");
            let val = obuntu_abi_foundation::strings::nsstring_to_string(nsstr);
            assert_eq!(val.as_deref(), Some(expected), "{sym} NSString value mismatch");
        }

        // Verify MTLCopyAllDevicesWithObserver + MTLRemoveDeviceObserver lifecycle
        let before = objc_metal::active_device_observer_count();
        let mut observer: *mut c_void = std::ptr::null_mut();
        let arr = objc_metal::mtl_copy_all_devices_with_observer(&mut observer, std::ptr::null());
        assert!(!arr.is_null());
        assert!(!observer.is_null());
        assert_eq!(objc_metal::active_device_observer_count(), before + 1);
        let count = objc_msgSend(arr, intern_sel("count"), 0, 0, 0, 0) as usize;
        assert_eq!(count, 1);
        objc_metal::mtl_remove_device_observer(observer);
        assert_eq!(objc_metal::active_device_observer_count(), before);
    }

    static PRESENT_CALLBACK_HITS: AtomicUsize = AtomicUsize::new(0);
    fn test_present_cb(_layer: usize, w: u32, h: u32, rgba: &[u8]) {
        if w == 64 && h == 64 && rgba.len() == 64 * 64 * 4 {
            PRESENT_CALLBACK_HITS.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[test]
    fn msl_compile_vulkan13_triangle_render_and_present_rgba_pixels() {
        let dev = objc_metal::objc_system_default_metal_device();
        assert!(!dev.is_null());
        register_present_callback(test_present_cb);

        // Compile real MSL vertex + fragment shader (triangle covering center, orange-red output)
        let msl_src = r#"
            #include <metal_stdlib>
            using namespace metal;
            struct VertexOut {
                float4 position [[position]];
                float4 color;
            };
            constant float2 positions[3] = {
                float2( 0.0,  0.8),
                float2(-0.8, -0.8),
                float2( 0.8, -0.8)
            };
            vertex VertexOut vs_tri(uint vid [[vertex_id]]) {
                VertexOut out;
                out.position = float4(positions[vid], 0.0, 1.0);
                out.color = float4(1.0, 0.25, 0.0, 1.0);
                return out;
            }
            fragment float4 fs_tri(VertexOut in [[stage_in]]) {
                return in.color;
            }
        "#;
        let compiled_check = compile_msl_library(msl_src, &[]).expect("msl_src must compile");
        assert_eq!(compiled_check.len(), 2, "must compile both vs_tri and fs_tri");
        let vk = default_metal_device().vulkan.as_ref().unwrap();
        let test_spec = vk_exec::GraphicsPipelineSpec {
            vs_spirv: compiled_check[0].spirv.clone(),
            fs_spirv: Some(compiled_check[1].spirv.clone()),
            color_attachments: vec![vk_exec::ColorAttachmentBlendSpec {
                vk_format: 44, blend_enable: false, src_color: 1, dst_color: 0, color_op: 0,
                src_alpha: 1, dst_alpha: 0, alpha_op: 0, write_mask: 15,
            }],
            depth_vk_format: 0, stencil_vk_format: 0, sample_count: 1, rasterization_enabled: true,
            alpha_to_coverage: false, alpha_to_one: false, vertex_bindings: vec![], vertex_attrs: vec![],
            topology: 3,
        };
        let test_pipe = vk.create_graphics_pipeline(&test_spec).expect("vkCreateGraphicsPipelines must succeed");
        vk.destroy_pipeline(test_pipe);
        let ns_src = nsstring_from_str(msl_src);
        let opts_cls = objc_getClass(b"MTLCompileOptions\0".as_ptr() as *const c_char);
        let opts = objc_alloc_init(opts_cls);
        let mut err_slot: usize = 0;
        let lib = objc_msgSend(
            dev,
            intern_sel("newLibraryWithSource:options:error:"),
            ns_src as usize,
            opts as usize,
            &mut err_slot as *mut usize as usize,
            0,
        );
        assert!(!lib.is_null());
        assert_eq!(err_slot, 0);

        let vs_fn = objc_msgSend(lib, intern_sel("newFunctionWithName:"), nsstring_from_str("vs_tri") as usize, 0, 0, 0);
        let fs_fn = objc_msgSend(lib, intern_sel("newFunctionWithName:"), nsstring_from_str("fs_tri") as usize, 0, 0, 0);
        assert!(!vs_fn.is_null());
        assert!(!fs_fn.is_null());

        // Build MTLRenderPipelineDescriptor + PSO (BGRA8Unorm = 80)
        let rpd_cls = objc_getClass(b"MTLRenderPipelineDescriptor\0".as_ptr() as *const c_char);
        let rpd = objc_alloc_init(rpd_cls);
        objc_msgSend(rpd, intern_sel("setVertexFunction:"), vs_fn as usize, 0, 0, 0);
        objc_msgSend(rpd, intern_sel("setFragmentFunction:"), fs_fn as usize, 0, 0, 0);
        let ca_arr = objc_msgSend(rpd, intern_sel("colorAttachments"), 0, 0, 0, 0);
        let ca0 = objc_msgSend(ca_arr, intern_sel("objectAtIndexedSubscript:"), 0, 0, 0, 0);
        objc_msgSend(ca0, intern_sel("setPixelFormat:"), 80, 0, 0, 0);

        let pso = objc_msgSend(
            dev,
            intern_sel("newRenderPipelineStateWithDescriptor:error:"),
            rpd as usize,
            &mut err_slot as *mut usize as usize,
            0,
            0,
        );
        assert!(!pso.is_null());

        // Create CAMetalLayer (64x64 BGRA8Unorm) and acquire nextDrawable
        let layer_cls = objc_getClass(b"CAMetalLayer\0".as_ptr() as *const c_char);
        let layer = objc_alloc_init(layer_cls);
        objc_msgSend(layer, intern_sel("setPixelFormat:"), 80, 0, 0, 0);
        set_msg_fp_and_rect([64.0, 64.0, 0.0, 0.0], [64.0, 64.0, 0.0, 0.0]);
        objc_msgSend(layer, intern_sel("setDrawableSize:"), 64.0f64.to_bits() as usize, 64.0f64.to_bits() as usize, 0, 0);
        set_msg_fp_and_rect([0.0; 4], [0.0; 4]);

        let drawable = objc_msgSend(layer, intern_sel("nextDrawable"), 0, 0, 0, 0);
        assert!(!drawable.is_null());
        let drawable_tex = objc_msgSend(drawable, intern_sel("texture"), 0, 0, 0, 0);
        assert!(!drawable_tex.is_null());
        assert_eq!(objc_msgSend(drawable_tex, intern_sel("width"), 0, 0, 0, 0) as usize, 64);
        assert_eq!(objc_msgSend(drawable_tex, intern_sel("height"), 0, 0, 0, 0) as usize, 64);

        // Configure MTLRenderPassDescriptor: clear to blue (0.0, 0.2, 0.8, 1.0), store
        let rpass_cls = objc_getClass(b"MTLRenderPassDescriptor\0".as_ptr() as *const c_char);
        let rpass = objc_msgSend(rpass_cls as *mut c_void, intern_sel("renderPassDescriptor"), 0, 0, 0, 0);
        let rp_atts = objc_msgSend(rpass, intern_sel("colorAttachments"), 0, 0, 0, 0);
        let rp0 = objc_msgSend(rp_atts, intern_sel("objectAtIndexedSubscript:"), 0, 0, 0, 0);
        objc_msgSend(rp0, intern_sel("setTexture:"), drawable_tex as usize, 0, 0, 0);
        objc_msgSend(rp0, intern_sel("setLoadAction:"), 2, 0, 0, 0);  // Clear
        objc_msgSend(rp0, intern_sel("setStoreAction:"), 1, 0, 0, 0); // Store
        set_msg_fp_and_rect([0.0, 0.2, 0.8, 1.0], [0.0, 0.2, 0.8, 1.0]);
        objc_msgSend(rp0, intern_sel("setClearColor:"), 0, 0, 0, 0);
        set_msg_fp_and_rect([0.0; 4], [0.0; 4]);

        // Encode triangle draw + presentDrawable: + commit!
        let queue = objc_msgSend(dev, intern_sel("newCommandQueue"), 0, 0, 0, 0);
        let cmd = objc_msgSend(queue, intern_sel("commandBuffer"), 0, 0, 0, 0);
        let enc = objc_msgSend(cmd, intern_sel("renderCommandEncoderWithDescriptor:"), rpass as usize, 0, 0, 0);
        objc_msgSend(enc, intern_sel("setRenderPipelineState:"), pso as usize, 0, 0, 0);
        objc_msgSend(enc, intern_sel("drawPrimitives:vertexStart:vertexCount:"), 3, 0, 3, 0); // Triangle, 3 verts
        objc_msgSend(enc, intern_sel("endEncoding"), 0, 0, 0, 0);
        objc_msgSend(cmd, intern_sel("presentDrawable:"), drawable as usize, 0, 0, 0);
        let hits_before = PRESENT_CALLBACK_HITS.load(Ordering::Relaxed);
        objc_msgSend(cmd, intern_sel("commit"), 0, 0, 0, 0);
        objc_msgSend(cmd, intern_sel("waitUntilCompleted"), 0, 0, 0, 0);

        assert_eq!(objc_msgSend(cmd, intern_sel("status"), 0, 0, 0, 0) as usize, 4, "commandBuffer status must be Completed (4)");
        assert!(PRESENT_CALLBACK_HITS.load(Ordering::Relaxed) > hits_before, "present callback must fire on commit");

        let (fw, fh, rgba) = latest_presented_frame(layer as usize).expect("presented frame must be cached for layer");
        assert_eq!((fw, fh), (64, 64));
        assert_eq!(rgba.len(), 64 * 64 * 4);

        // Corner pixel (2, 2) -> clear color (R=0, G~51, B~204, A=255)
        let corner = ((2 * 64 + 2) * 4) as usize;
        assert!(rgba[corner] < 8, "corner R expected ~0, got {}", rgba[corner]);
        assert!((rgba[corner + 1] as i32 - 51).abs() <= 4, "corner G expected ~51, got {}", rgba[corner + 1]);
        assert!((rgba[corner + 2] as i32 - 204).abs() <= 4, "corner B expected ~204, got {}", rgba[corner + 2]);
        assert_eq!(rgba[corner + 3], 255);

        // Center pixel (32, 32) -> triangle shader output (R=255, G~64, B=0, A=255)
        let center = ((32 * 64 + 32) * 4) as usize;
        assert!(rgba[center] >= 250, "center R expected ~255, got {}", rgba[center]);
        assert!((rgba[center + 1] as i32 - 64).abs() <= 4, "center G expected ~64, got {}", rgba[center + 1]);
        assert!(rgba[center + 2] < 8, "center B expected ~0, got {}", rgba[center + 2]);
        assert_eq!(rgba[center + 3], 255);
    }

    #[test]
    fn gpu_buffer_and_texture_replace_region_get_bytes_and_blit_copy_roundtrip() {
        let dev = objc_metal::objc_system_default_metal_device();
        assert!(!dev.is_null());

        // 1. MTLTextureDescriptor -> newTextureWithDescriptor: -> replaceRegion -> getBytes round-trip
        let td_cls = objc_getClass(b"MTLTextureDescriptor\0".as_ptr() as *const c_char);
        let td = objc_msgSend(
            td_cls as *mut c_void,
            intern_sel("texture2DDescriptorWithPixelFormat:width:height:mipmapped:"),
            70, // RGBA8Unorm
            16,
            16,
            0,
        );
        let tex_src = objc_msgSend(dev, intern_sel("newTextureWithDescriptor:"), td as usize, 0, 0, 0);
        let tex_dst = objc_msgSend(dev, intern_sel("newTextureWithDescriptor:"), td as usize, 0, 0, 0);
        assert_eq!(objc_msgSend(tex_src, intern_sel("width"), 0, 0, 0, 0) as usize, 16);
        assert_eq!(objc_msgSend(tex_src, intern_sel("height"), 0, 0, 0, 0) as usize, 16);
        assert_eq!(objc_msgSend(tex_src, intern_sel("pixelFormat"), 0, 0, 0, 0) as usize, 70);

        let mut src_pixels = vec![0u8; 16 * 16 * 4];
        for y in 0..16usize {
            for x in 0..16usize {
                let off = (y * 16 + x) * 4;
                src_pixels[off] = (x * 16) as u8;
                src_pixels[off + 1] = (y * 16) as u8;
                src_pixels[off + 2] = 0xCC;
                src_pixels[off + 3] = 0xFF;
            }
        }
        let region: [usize; 6] = [0, 0, 0, 16, 16, 1];
        objc_msgSend(
            tex_src,
            intern_sel("replaceRegion:mipmapLevel:withBytes:bytesPerRow:"),
            region.as_ptr() as usize,
            0,
            src_pixels.as_ptr() as usize,
            16 * 4,
        );

        let mut readback = vec![0u8; 16 * 16 * 4];
        objc_msgSend(
            tex_src,
            intern_sel("getBytes:bytesPerRow:fromRegion:mipmapLevel:"),
            readback.as_mut_ptr() as usize,
            16 * 4,
            region.as_ptr() as usize,
            0,
        );
        assert_eq!(readback, src_pixels, "texture replaceRegion -> getBytes must match byte-for-byte on real GPU");

        // 2. Blit copyFromTexture:toTexture: + copyFromBuffer:toBuffer: + fillBuffer:
        let queue = objc_msgSend(dev, intern_sel("newCommandQueue"), 0, 0, 0, 0);
        let cmd = objc_msgSend(queue, intern_sel("commandBuffer"), 0, 0, 0, 0);
        let blit = objc_msgSend(cmd, intern_sel("blitCommandEncoder"), 0, 0, 0, 0);

        objc_msgSend(blit, intern_sel("copyFromTexture:toTexture:"), tex_src as usize, tex_dst as usize, 0, 0);

        let seed: Vec<u8> = (0u8..=255).collect();
        let buf_a = objc_msgSend(
            dev,
            intern_sel("newBufferWithBytes:length:options:"),
            seed.as_ptr() as usize,
            seed.len(),
            0,
            0,
        );
        let buf_b = objc_msgSend(dev, intern_sel("newBufferWithLength:options:"), seed.len(), 0, 0, 0);
        let buf_c = objc_msgSend(dev, intern_sel("newBufferWithLength:options:"), 64, 0, 0, 0);
        objc_msgSend(
            blit,
            intern_sel("copyFromBuffer:sourceOffset:toBuffer:destinationOffset:size:"),
            buf_a as usize,
            0,
            buf_b as usize,
            0,
        );
        objc_msgSend(blit, intern_sel("fillBuffer:range:value:"), buf_c as usize, 0, 64, 0x5A);
        objc_msgSend(blit, intern_sel("endEncoding"), 0, 0, 0, 0);
        objc_msgSend(cmd, intern_sel("commit"), 0, 0, 0, 0);
        objc_msgSend(cmd, intern_sel("waitUntilCompleted"), 0, 0, 0, 0);

        let mut dst_readback = vec![0u8; 16 * 16 * 4];
        objc_msgSend(
            tex_dst,
            intern_sel("getBytes:bytesPerRow:fromRegion:mipmapLevel:"),
            dst_readback.as_mut_ptr() as usize,
            16 * 4,
            region.as_ptr() as usize,
            0,
        );
        assert_eq!(dst_readback, src_pixels, "GPU blit copyFromTexture:toTexture: must match byte-for-byte");

        let b_ptr = objc_msgSend(buf_b, intern_sel("contents"), 0, 0, 0, 0) as *const u8;
        let b_slice = unsafe { std::slice::from_raw_parts(b_ptr, seed.len()) };
        assert_eq!(b_slice, seed.as_slice(), "GPU blit copyFromBuffer:toBuffer: must match byte-for-byte");

        let c_ptr = objc_msgSend(buf_c, intern_sel("contents"), 0, 0, 0, 0) as *const u8;
        let c_slice = unsafe { std::slice::from_raw_parts(c_ptr, 64) };
        assert!(c_slice.iter().all(|&x| x == 0x5A), "GPU blit fillBuffer must fill with 0x5A");
    }

    #[test]
    fn gpu_compute_shader_and_metallib_parser_work() {
        let dev = objc_metal::objc_system_default_metal_device();
        let msl = r#"
            #include <metal_stdlib>
            using namespace metal;
            kernel void double_vals(device float* data [[buffer(0)]], uint gid [[thread_position_in_grid]]) {
                data[gid] = data[gid] * 2.0 + 1.0;
            }
        "#;
        let lib = objc_msgSend(
            dev,
            intern_sel("newLibraryWithSource:options:error:"),
            nsstring_from_str(msl) as usize,
            0,
            0,
            0,
        );
        let kfn = objc_msgSend(lib, intern_sel("newFunctionWithName:"), nsstring_from_str("double_vals") as usize, 0, 0, 0);
        let cps = objc_msgSend(dev, intern_sel("newComputePipelineStateWithFunction:error:"), kfn as usize, 0, 0, 0);
        assert!(!cps.is_null());

        let vals: [f32; 4] = [1.0, 2.0, 3.0, 4.0];
        let buf = objc_msgSend(
            dev,
            intern_sel("newBufferWithBytes:length:options:"),
            vals.as_ptr() as usize,
            std::mem::size_of_val(&vals),
            0,
            0,
        );
        let q = objc_msgSend(dev, intern_sel("newCommandQueue"), 0, 0, 0, 0);
        let cb = objc_msgSend(q, intern_sel("commandBuffer"), 0, 0, 0, 0);
        let enc = objc_msgSend(cb, intern_sel("computeCommandEncoder"), 0, 0, 0, 0);
        objc_msgSend(enc, intern_sel("setComputePipelineState:"), cps as usize, 0, 0, 0);
        objc_msgSend(enc, intern_sel("setBuffer:offset:atIndex:"), buf as usize, 0, 0, 0);
        let groups: [usize; 3] = [4, 1, 1];
        let threads: [usize; 3] = [1, 1, 1];
        objc_msgSend(
            enc,
            intern_sel("dispatchThreadgroups:threadsPerThreadgroup:"),
            groups.as_ptr() as usize,
            threads.as_ptr() as usize,
            0,
            0,
        );
        objc_msgSend(enc, intern_sel("endEncoding"), 0, 0, 0, 0);
        objc_msgSend(cb, intern_sel("commit"), 0, 0, 0, 0);

        let ptr = objc_msgSend(buf, intern_sel("contents"), 0, 0, 0, 0) as *const f32;
        let out = unsafe { std::slice::from_raw_parts(ptr, 4) };
        assert_eq!(out, &[3.0, 5.0, 7.0, 9.0], "Vulkan 1.3 compute shader must execute on real GPU");

        // Verify Apple 88-byte MTLB header parser
        let mut mtlb = vec![0u8; 160];
        mtlb[0..4].copy_from_slice(b"MTLB");
        mtlb[0x18..0x20].copy_from_slice(&(0x58u64).to_le_bytes()); // func list offset
        mtlb[0x20..0x28].copy_from_slice(&(32u64).to_le_bytes());   // func list size
        mtlb[0x48..0x50].copy_from_slice(&(0x80u64).to_le_bytes()); // bitcode offset
        mtlb[0x50..0x58].copy_from_slice(&(16u64).to_le_bytes());   // bitcode size
        mtlb[0x58..0x5c].copy_from_slice(&(1u32).to_le_bytes());    // count = 1
        let mut entry = Vec::new();
        entry.extend_from_slice(&0u32.to_le_bytes()); // placeholder size
        entry.extend_from_slice(b"NAME");
        entry.extend_from_slice(&(8u16).to_le_bytes());
        entry.extend_from_slice(b"vs_main\0");
        entry.extend_from_slice(b"TYPE");
        entry.extend_from_slice(&(1u16).to_le_bytes());
        entry.push(0); // Vertex
        entry.extend_from_slice(b"ENDT");
        let esz = entry.len() as u32;
        entry[0..4].copy_from_slice(&esz.to_le_bytes());
        mtlb[0x5c..0x5c + entry.len()].copy_from_slice(&entry);
        let parsed = metallib::parse_metallib(&mtlb);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].name, "vs_main");
        assert_eq!(parsed[0].stage, metallib::ShaderStage::Vertex);
    }

    #[test]
    fn indexed_vertex_buffer_textured_quad_uniform_bytes_and_fallback_clear_work() {
        let dev = objc_metal::objc_system_default_metal_device();

        // MSL shader using [[stage_in]] vertex attributes, texture2d.sample(), and fragment inline bytes!
        let msl = r#"
            #include <metal_stdlib>
            using namespace metal;
            struct VertexIn {
                float2 pos [[attribute(0)]];
                float2 uv  [[attribute(1)]];
            };
            struct VertexOut {
                float4 position [[position]];
                float2 uv;
            };
            struct Tint {
                float4 color;
            };
            vertex VertexOut vs_quad(VertexIn in [[stage_in]]) {
                VertexOut out;
                out.position = float4(in.pos, 0.0, 1.0);
                out.uv = in.uv;
                return out;
            }
            fragment float4 fs_quad(
                VertexOut in [[stage_in]],
                texture2d<float> tex [[texture(0)]],
                sampler samp [[sampler(0)]],
                constant Tint& tint [[buffer(0)]]
            ) {
                return tex.sample(samp, in.uv) * tint.color;
            }
        "#;

        let lib = objc_msgSend(
            dev,
            intern_sel("newLibraryWithSource:options:error:"),
            nsstring_from_str(msl) as usize,
            0,
            0,
            0,
        );
        let vs_fn = objc_msgSend(lib, intern_sel("newFunctionWithName:"), nsstring_from_str("vs_quad") as usize, 0, 0, 0);
        let fs_fn = objc_msgSend(lib, intern_sel("newFunctionWithName:"), nsstring_from_str("fs_quad") as usize, 0, 0, 0);

        // Configure MTLVertexDescriptor: attr 0 = float2 @ offset 0, attr 1 = float2 @ offset 8, stride = 16
        let vd_cls = objc_getClass(b"MTLVertexDescriptor\0".as_ptr() as *const c_char);
        let vd = objc_msgSend(vd_cls as *mut c_void, intern_sel("vertexDescriptor"), 0, 0, 0, 0);
        let attrs = objc_msgSend(vd, intern_sel("attributes"), 0, 0, 0, 0);
        let a0 = objc_msgSend(attrs, intern_sel("objectAtIndexedSubscript:"), 0, 0, 0, 0);
        objc_msgSend(a0, intern_sel("setFormat:"), 29, 0, 0, 0); // float2
        objc_msgSend(a0, intern_sel("setOffset:"), 0, 0, 0, 0);
        objc_msgSend(a0, intern_sel("setBufferIndex:"), 0, 0, 0, 0);
        let a1 = objc_msgSend(attrs, intern_sel("objectAtIndexedSubscript:"), 1, 0, 0, 0);
        objc_msgSend(a1, intern_sel("setFormat:"), 29, 0, 0, 0); // float2
        objc_msgSend(a1, intern_sel("setOffset:"), 8, 0, 0, 0);
        objc_msgSend(a1, intern_sel("setBufferIndex:"), 0, 0, 0, 0);
        let lays = objc_msgSend(vd, intern_sel("layouts"), 0, 0, 0, 0);
        let l0 = objc_msgSend(lays, intern_sel("objectAtIndexedSubscript:"), 0, 0, 0, 0);
        objc_msgSend(l0, intern_sel("setStride:"), 16, 0, 0, 0);

        let rpd_cls = objc_getClass(b"MTLRenderPipelineDescriptor\0".as_ptr() as *const c_char);
        let rpd = objc_alloc_init(rpd_cls);
        objc_msgSend(rpd, intern_sel("setVertexFunction:"), vs_fn as usize, 0, 0, 0);
        objc_msgSend(rpd, intern_sel("setFragmentFunction:"), fs_fn as usize, 0, 0, 0);
        objc_msgSend(rpd, intern_sel("setVertexDescriptor:"), vd as usize, 0, 0, 0);
        let ca0 = objc_msgSend(
            objc_msgSend(rpd, intern_sel("colorAttachments"), 0, 0, 0, 0),
            intern_sel("objectAtIndexedSubscript:"),
            0, 0, 0, 0,
        );
        objc_msgSend(ca0, intern_sel("setPixelFormat:"), 70, 0, 0, 0); // RGBA8Unorm
        let pso = objc_msgSend(dev, intern_sel("newRenderPipelineStateWithDescriptor:error:"), rpd as usize, 0, 0, 0);

        // Create 2x2 white-ish texture (200, 200, 200, 255) & sampler
        let td_cls = objc_getClass(b"MTLTextureDescriptor\0".as_ptr() as *const c_char);
        let td = objc_msgSend(td_cls as *mut c_void, intern_sel("texture2DDescriptorWithPixelFormat:width:height:mipmapped:"), 70, 2, 2, 0);
        let tex = objc_msgSend(dev, intern_sel("newTextureWithDescriptor:"), td as usize, 0, 0, 0);
        let tex_pixels: [u8; 16] = [200, 200, 200, 255, 200, 200, 200, 255, 200, 200, 200, 255, 200, 200, 200, 255];
        let reg2: [usize; 6] = [0, 0, 0, 2, 2, 1];
        objc_msgSend(tex, intern_sel("replaceRegion:mipmapLevel:withBytes:bytesPerRow:"), reg2.as_ptr() as usize, 0, tex_pixels.as_ptr() as usize, 8);
        let sd_cls = objc_getClass(b"MTLSamplerDescriptor\0".as_ptr() as *const c_char);
        let sd = objc_alloc_init(sd_cls);
        let samp = objc_msgSend(dev, intern_sel("newSamplerStateWithDescriptor:"), sd as usize, 0, 0, 0);

        // Fullscreen quad vertices + 16-bit indices
        let verts: [f32; 16] = [
            -1.0, -1.0, 0.0, 0.0,
             1.0, -1.0, 1.0, 0.0,
             1.0,  1.0, 1.0, 1.0,
            -1.0,  1.0, 0.0, 1.0,
        ];
        let indices: [u16; 6] = [0, 1, 2, 0, 2, 3];
        let vbuf = objc_msgSend(dev, intern_sel("newBufferWithBytes:length:options:"), verts.as_ptr() as usize, std::mem::size_of_val(&verts), 0, 0);
        let ibuf = objc_msgSend(dev, intern_sel("newBufferWithBytes:length:options:"), indices.as_ptr() as usize, std::mem::size_of_val(&indices), 0, 0);

        // Layer (32x32 RGBA8Unorm)
        let layer_cls = objc_getClass(b"CAMetalLayer\0".as_ptr() as *const c_char);
        let layer = objc_alloc_init(layer_cls);
        objc_msgSend(layer, intern_sel("setPixelFormat:"), 70, 0, 0, 0);
        set_msg_fp_and_rect([32.0, 32.0, 0.0, 0.0], [32.0, 32.0, 0.0, 0.0]);
        objc_msgSend(layer, intern_sel("setDrawableSize:"), 32.0f64.to_bits() as usize, 32.0f64.to_bits() as usize, 0, 0);
        set_msg_fp_and_rect([0.0; 4], [0.0; 4]);
        let drawable = objc_msgSend(layer, intern_sel("nextDrawable"), 0, 0, 0, 0);
        let dtex = objc_msgSend(drawable, intern_sel("texture"), 0, 0, 0, 0);

        let rpass_cls = objc_getClass(b"MTLRenderPassDescriptor\0".as_ptr() as *const c_char);
        let rpass = objc_msgSend(rpass_cls as *mut c_void, intern_sel("renderPassDescriptor"), 0, 0, 0, 0);
        let rp0 = objc_msgSend(
            objc_msgSend(rpass, intern_sel("colorAttachments"), 0, 0, 0, 0),
            intern_sel("objectAtIndexedSubscript:"),
            0, 0, 0, 0,
        );
        objc_msgSend(rp0, intern_sel("setTexture:"), dtex as usize, 0, 0, 0);
        objc_msgSend(rp0, intern_sel("setLoadAction:"), 2, 0, 0, 0);
        objc_msgSend(rp0, intern_sel("setStoreAction:"), 1, 0, 0, 0);

        // Tint = (0.0, 1.0, 0.5, 1.0) * tex (200/255) -> expected (~0, ~200, ~100, 255)
        let tint: [f32; 4] = [0.0, 1.0, 0.5, 1.0];
        let q = objc_msgSend(dev, intern_sel("newCommandQueue"), 0, 0, 0, 0);
        let cb = objc_msgSend(q, intern_sel("commandBuffer"), 0, 0, 0, 0);
        let enc = objc_msgSend(cb, intern_sel("renderCommandEncoderWithDescriptor:"), rpass as usize, 0, 0, 0);
        objc_msgSend(enc, intern_sel("setRenderPipelineState:"), pso as usize, 0, 0, 0);
        objc_msgSend(enc, intern_sel("setVertexBuffer:offset:atIndex:"), vbuf as usize, 0, 0, 0);
        objc_msgSend(enc, intern_sel("setFragmentTexture:atIndex:"), tex as usize, 0, 0, 0);
        objc_msgSend(enc, intern_sel("setFragmentSamplerState:atIndex:"), samp as usize, 0, 0, 0);
        objc_msgSend(enc, intern_sel("setFragmentBytes:length:atIndex:"), tint.as_ptr() as usize, 16, 0, 0);
        objc_msgSend(enc, intern_sel("drawIndexedPrimitives:indexCount:indexType:indexBuffer:indexBufferOffset:"), 3, 6, 0, ibuf as usize);
        objc_msgSend(enc, intern_sel("endEncoding"), 0, 0, 0, 0);
        objc_msgSend(cb, intern_sel("presentDrawable:"), drawable as usize, 0, 0, 0);
        objc_msgSend(cb, intern_sel("commit"), 0, 0, 0, 0);

        let (fw, fh, rgba) = latest_presented_frame(layer as usize).expect("textured quad frame must be presented");
        assert_eq!((fw, fh), (32, 32));
        let mid = ((16 * 32 + 16) * 4) as usize;
        assert!(rgba[mid] < 8, "R expected ~0, got {}", rgba[mid]);
        assert!((rgba[mid + 1] as i32 - 200).abs() <= 4, "G expected ~200, got {}", rgba[mid + 1]);
        assert!((rgba[mid + 2] as i32 - 100).abs() <= 4, "B expected ~100, got {}", rgba[mid + 2]);
        assert_eq!(rgba[mid + 3], 255);

        // Verify uncompilable shader fallback STILL clears and presents cleanly without breaking the surface!
        let bad_lib = objc_msgSend(dev, intern_sel("newLibraryWithSource:options:error:"), nsstring_from_str("not valid metal @@@") as usize, 0, 0, 0);
        let bad_fn = objc_msgSend(bad_lib, intern_sel("newFunctionWithName:"), nsstring_from_str("missing") as usize, 0, 0, 0);
        let bad_rpd = objc_alloc_init(rpd_cls);
        objc_msgSend(bad_rpd, intern_sel("setVertexFunction:"), bad_fn as usize, 0, 0, 0);
        let bad_pso = objc_msgSend(dev, intern_sel("newRenderPipelineStateWithDescriptor:error:"), bad_rpd as usize, 0, 0, 0);
        let drawable2 = objc_msgSend(layer, intern_sel("nextDrawable"), 0, 0, 0, 0);
        let dtex2 = objc_msgSend(drawable2, intern_sel("texture"), 0, 0, 0, 0);
        objc_msgSend(rp0, intern_sel("setTexture:"), dtex2 as usize, 0, 0, 0);
        set_msg_fp_and_rect([0.5, 0.25, 0.75, 1.0], [0.5, 0.25, 0.75, 1.0]);
        objc_msgSend(rp0, intern_sel("setClearColor:"), 0, 0, 0, 0);
        set_msg_fp_and_rect([0.0; 4], [0.0; 4]);
        let cb2 = objc_msgSend(q, intern_sel("commandBuffer"), 0, 0, 0, 0);
        let enc2 = objc_msgSend(cb2, intern_sel("renderCommandEncoderWithDescriptor:"), rpass as usize, 0, 0, 0);
        objc_msgSend(enc2, intern_sel("setRenderPipelineState:"), bad_pso as usize, 0, 0, 0);
        objc_msgSend(enc2, intern_sel("drawPrimitives:vertexStart:vertexCount:"), 3, 0, 3, 0);
        objc_msgSend(enc2, intern_sel("endEncoding"), 0, 0, 0, 0);
        objc_msgSend(cb2, intern_sel("presentDrawable:"), drawable2 as usize, 0, 0, 0);
        objc_msgSend(cb2, intern_sel("commit"), 0, 0, 0, 0);

        let (_, _, rgba2) = latest_presented_frame(layer as usize).expect("fallback frame must still be presented");
        assert!((rgba2[0] as i32 - 128).abs() <= 4, "fallback clear R expected ~128, got {}", rgba2[0]);
        assert!((rgba2[1] as i32 - 64).abs() <= 4, "fallback clear G expected ~64, got {}", rgba2[1]);
        assert!((rgba2[2] as i32 - 191).abs() <= 4, "fallback clear B expected ~191, got {}", rgba2[2]);
        assert_eq!(rgba2[3], 255);
    }

    #[test]
    fn blender_style_cpp14_msl_and_real_dumped_shaders_compile_to_valid_vk_pipelines() {
        let vk = default_metal_device().vulkan.as_ref().expect("Vulkan 1.3 device required");

        // 1. Self-contained representative Blender 4.5 C++14 MSL shader (vertex + fragment)
        let blender_vs = r#"
            using namespace metal;
            typedef enum { GPU_FETCH_FLOAT = 0, GPU_FETCH_INT, GPU_FETCH_INT_TO_FLOAT_UNIT } GPUVertFetchMode;
            constant int MTL_uniform_buffer_base_index [[function_constant(0)]];
            constant float MTL_global_pointsize [[function_constant(1)]];
            constant int MTL_AttributeConvert0 [[function_constant(2)]];
            using vec2 = float2;
            using vec3 = float3;
            using vec4 = float4;
            using mat4 = float4x4;
            template<typename T, int N> struct UnusedTemplate { T data[N]; };
            inline bool operator==(float2x2 a, float2x2 b) { return all(a[0] == b[0]); }
            #define float2_array(...) { __VA_ARGS__ }
            #define VERTEX_SHADER_CREATE_INFO(a)
            #define internal_vertex_attribute_convert_read_float3(ATTR, v_in, v_out) \
              if (ATTR == GPU_FETCH_INT_TO_FLOAT_UNIT) { v_out = float3(as_type<int3>(v_in)) / float3(__INT_MAX__); } \
              else { v_out = v_in; }

            class MTLShaderVertexImpl {
            public:
              vec4 outColor;
              vec2 uvInterp;
              typedef struct {
                vec3 pos [[attribute(0)]];
              } VertexIn;
              typedef struct {
                mat4 ModelViewProjectionMatrix;
                vec4 parameters[4];
                bool srgbTarget;
              } PushConstantBlock;
              const constant PushConstantBlock *global_uniforms;
              #define ModelViewProjectionMatrix global_uniforms->ModelViewProjectionMatrix
              #define parameters global_uniforms->parameters
              float4 gl_Position;
              int gl_VertexID;
              vec3 pos;
              VERTEX_SHADER_CREATE_INFO(test_blender_ui)
              float2 pick_corner() {
                constexpr float2 corners[4] = float2_array(float2(-1.0f, -1.0f), float2(1.0f, -1.0f), float2(1.0f, 1.0f), float2(-1.0f, 1.0f));
                float2 p = float2(0.0f);
                switch (gl_VertexID) {
                  default:
                  case 0: { p = corners[0]; break; }
                  case 1: { p = corners[1]; break; }
                  case 2: { p = corners[2]; break; }
                  case 3: { p = corners[3]; break; }
                }
                return p;
              }
              void main() {
                float2 c = pick_corner();
                uvInterp = c * 0.5f + 0.5f;
                outColor = parameters[0];
                gl_Position = ModelViewProjectionMatrix * float4(pos.xy + c, 0.0f, 1.0f);
              }
              typedef struct {
                float4 _default_position_ [[position]] [[invariant]];
                vec4 _outColor [[flat]];
                vec2 _uvInterp [[center_no_perspective]];
                float pointsize [[point_size, function_constant(MTL_global_pointsize)]];
              } VertexOut;
            };
            #undef ModelViewProjectionMatrix
            #undef parameters
            vertex MTLShaderVertexImpl::VertexOut vertex_function_entry(
              MTLShaderVertexImpl::VertexIn v_in [[stage_in]],
              constant MTLShaderVertexImpl::PushConstantBlock* uniforms [[buffer(MTL_uniform_buffer_base_index)]],
              const uint32_t gl_VertexID [[vertex_id]]) {
              MTLShaderVertexImpl::VertexOut output;
              MTLShaderVertexImpl vertex_shader_instance;
              vertex_shader_instance.gl_VertexID = gl_VertexID;
              internal_vertex_attribute_convert_read_float3(MTL_AttributeConvert0, v_in.pos, vertex_shader_instance.pos);
              vertex_shader_instance.global_uniforms = uniforms;
              vertex_shader_instance.main();
              output._default_position_ = vertex_shader_instance.gl_Position;
              output._outColor = vertex_shader_instance.outColor;
              output._uvInterp = vertex_shader_instance.uvInterp;
              if (is_function_constant_defined(MTL_global_pointsize)) { output.pointsize = MTL_global_pointsize; }
              return output;
            }
        "#;

        let blender_fs = r#"
            using namespace metal;
            constant int MTL_uniform_buffer_base_index [[function_constant(0)]];
            using vec2 = float2;
            using vec4 = float4;
            using mat4 = float4x4;
            #define gpu_discard_fragment() discard_fragment()
            #define gpu_dfdx(x) dfdx(x)
            #define gpu_dfdy(x) dfdy(x)
            #define gpu_fwidth(x) fwidth(x)
            #define greaterThanEqual(a, b) ((a) >= (b))
            class MTLShaderFragmentImpl {
            public:
              vec4 outColor;
              vec2 uvInterp;
              typedef struct {
                float4 _default_position_ [[position]] [[invariant]];
                vec4 _outColor [[flat]];
                vec2 _uvInterp [[center_no_perspective]];
              } VertexOut;
              typedef struct {
                vec4 fragColor [[color(0)]];
              } FragmentOut;
              typedef struct {
                mat4 ModelViewProjectionMatrix;
                vec4 parameters[4];
                bool srgbTarget;
              } PushConstantBlock;
              const constant PushConstantBlock *global_uniforms;
              #define srgbTarget global_uniforms->srgbTarget
              float4 gl_FragCoord;
              vec4 fragColor;
              void main() {
                if (!all(greaterThanEqual(uvInterp, float2(0.0f)))) {
                  fragColor = float4(0.0f);
                  return;
                }
                float fw = gpu_fwidth(uvInterp.x) + abs(gpu_dfdy(uvInterp.y) / max(gpu_dfdx(uvInterp.x), 0.001f));
                float2 phase = mod(gl_FragCoord.xy, 8.0f);
                fragColor = outColor * float4(phase.x * 0.1f, fw * 0.01f, 1.0f, 1.0f);
                if (srgbTarget) {
                  fragColor.rgb = pow(max(fragColor.rgb, float3(0.0f)), float3(2.2f));
                }
              }
            };
            #undef srgbTarget
            fragment MTLShaderFragmentImpl::FragmentOut fragment_function_entry(
              MTLShaderFragmentImpl::VertexOut v_in [[stage_in]],
              constant MTLShaderFragmentImpl::PushConstantBlock* uniforms [[buffer(MTL_uniform_buffer_base_index)]]) {
              MTLShaderFragmentImpl::FragmentOut output;
              MTLShaderFragmentImpl fragment_shader_instance;
              fragment_shader_instance.gl_FragCoord = v_in._default_position_;
              fragment_shader_instance.outColor = v_in._outColor;
              fragment_shader_instance.uvInterp = v_in._uvInterp;
              fragment_shader_instance.global_uniforms = uniforms;
              fragment_shader_instance.main();
              output.fragColor = fragment_shader_instance.fragColor;
              return output;
            }
        "#;

        let vs_c = compile_msl_entry(blender_vs, Some("vertex_function_entry"), &[])
            .expect("representative Blender vertex shader must compile");
        let fs_c = compile_msl_entry(blender_fs, Some("fragment_function_entry"), &[])
            .expect("representative Blender fragment shader must compile");
        let vs_mod = vk.create_shader_module(&vs_c.spirv).expect("Blender VS VkShaderModule must succeed");
        let fs_mod = vk.create_shader_module(&fs_c.spirv).expect("Blender FS VkShaderModule must succeed");
        vk.destroy_shader_module(vs_mod);
        vk.destroy_shader_module(fs_mod);

        let pipe = vk.create_graphics_pipeline(&vk_exec::GraphicsPipelineSpec {
            vs_spirv: vs_c.spirv,
            fs_spirv: Some(fs_c.spirv),
            color_attachments: vec![vk_exec::ColorAttachmentBlendSpec {
                vk_format: 44, blend_enable: false, src_color: 1, dst_color: 0, color_op: 0,
                src_alpha: 1, dst_alpha: 0, alpha_op: 0, write_mask: 15,
            }],
            depth_vk_format: 0, stencil_vk_format: 0, sample_count: 1, rasterization_enabled: true,
            alpha_to_coverage: false, alpha_to_one: false,
            vertex_bindings: vec![vk_exec::VertexBindingSpec { binding: 0, stride: 12, input_rate: 0 }],
            vertex_attrs: vec![vk_exec::VertexAttrSpec { location: 0, binding: 0, vk_format: 106, offset: 0 }],
            topology: 3,
        }).expect("representative Blender VkGraphicsPipeline must succeed on RTX 2000 Ada");
        vk.destroy_pipeline(pipe);

        // 2. Compile & validate all 5 real dumped Blender 4.5 shaders if present in /tmp/obuntu-aot-diag/msl/
        let mut compiled_real: Vec<CompiledShader> = Vec::new();
        for idx in 0..5 {
            let path = format!("/tmp/obuntu-aot-diag/msl/shader_{idx}.metal");
            if let Ok(src) = std::fs::read_to_string(&path) {
                let shaders = compile_msl_library(&src, &[])
                    .unwrap_or_else(|e| panic!("real Blender {path} failed to compile: {e}"));
                assert!(!shaders.is_empty(), "{path} must produce at least one compiled entry point");
                let sh = &shaders[0];
                let sm = vk.create_shader_module(&sh.spirv)
                    .unwrap_or_else(|e| panic!("vkCreateShaderModule failed for {path} ({}): {e}", sh.name));
                vk.destroy_shader_module(sm);
                compiled_real.push(sh.clone());
            }
        }
        // Build real Vulkan 1.3 graphics pipelines pairing shader_0+shader_1 (text) and shader_2+shader_3 (2D widget) and shader_4 (3D depth)!
        if compiled_real.len() == 5 {
            for (label, vs_idx, fs_idx) in [
                ("blender_text", 0usize, Some(1usize)),
                ("blender_2d_widget", 2usize, Some(3usize)),
                ("blender_3d_vert", 4usize, None),
            ] {
                let p = vk.create_graphics_pipeline(&vk_exec::GraphicsPipelineSpec {
                    vs_spirv: compiled_real[vs_idx].spirv.clone(),
                    fs_spirv: fs_idx.map(|i| compiled_real[i].spirv.clone()),
                    color_attachments: if fs_idx.is_some() {
                        vec![vk_exec::ColorAttachmentBlendSpec {
                            vk_format: 44, blend_enable: false, src_color: 1, dst_color: 0, color_op: 0,
                            src_alpha: 1, dst_alpha: 0, alpha_op: 0, write_mask: 15,
                        }]
                    } else {
                        vec![]
                    },
                    depth_vk_format: if fs_idx.is_none() { 126 } else { 0 },
                    stencil_vk_format: 0,
                    sample_count: 1,
                    rasterization_enabled: true,
                    alpha_to_coverage: false,
                    alpha_to_one: false,
                    vertex_bindings: vec![],
                    vertex_attrs: vec![],
                    topology: 3,
                }).unwrap_or_else(|e| panic!("vkCreateGraphicsPipelines failed for {label}: {e}"));
                vk.destroy_pipeline(p);
            }
        }
    }

    #[test]
    fn blender_msl2_patterns_and_real_dumped_shaders_compile_to_valid_vk_pipelines() {
        let vk = default_metal_device().vulkan.as_ref().expect("Vulkan 1.3 device required");

        // 1. Self-contained test covering all 7 Blender 4.5 msl2 failure patterns:
        //    comma-separated struct fields & local vars, comma for-step, enum : uint32_t with shifts,
        //    [[base_instance]], [[buffer(base+1)]], vec<T, N>, static_cast<T>, template calls,
        //    and class image_texture read/write + imageLoad/imageStore.
        let msl2_vs = r#"
            using namespace metal;
            constant int MTL_uniform_buffer_base_index [[function_constant(0)]];
            enum BgType : uint32_t {
                BG_NONE = (1u << 0u),
                BG_GRAD = (1u << 1u),
            };
            struct ThemeSizes {
                float size_a, size_b;
                float _pad1, _pad2;
            };
            template<typename T> T pick_max(T a, T b) { return a > b ? a : b; }
            class MTLShaderVertexImpl {
            public:
                typedef struct {
                    float4 tint;
                    ThemeSizes sizes;
                } UniformData;
                typedef struct {
                    float4 gl_Position [[position]];
                    float4 color;
                } VertexOut;
                const constant UniformData* ubo;
                float4 gl_Position;
                float4 color;
                uint gl_VertexID;
                uint gl_BaseInstanceARB;
                void main() {
                    float a = 0.25f, b = 0.75f;
                    int acc = 0;
                    for (int i = 0, j = 1; i < 2; i++, j++) {
                        acc = acc + j;
                    }
                    vec<float, 4> c = vec<float, 4>(a, b, static_cast<float>(BG_GRAD), 1.0f);
                    float m = metal::max<float>(ubo->sizes.size_a, ubo->sizes.size_b);
                    color = c * ubo->tint + float4(m, static_cast<float>(gl_BaseInstanceARB + uint(acc)), 0.0f, 0.0f);
                    gl_Position = float4(0.0f, 0.0f, 0.0f, 1.0f);
                }
            };
            vertex MTLShaderVertexImpl::VertexOut vertex_function_entry(
                constant MTLShaderVertexImpl::UniformData* uniform_buf [[buffer(MTL_uniform_buffer_base_index + 1)]],
                const uint32_t gl_VertexID [[vertex_id]],
                const uint32_t gl_BaseInstanceARB [[base_instance]]) {
                MTLShaderVertexImpl::VertexOut output;
                MTLShaderVertexImpl inst;
                inst.ubo = uniform_buf;
                inst.gl_VertexID = gl_VertexID;
                inst.gl_BaseInstanceARB = gl_BaseInstanceARB;
                inst.main();
                output.gl_Position = inst.gl_Position;
                output.color = inst.color;
                return output;
            }
        "#;

        let msl2_cs = r#"
            using namespace metal;
            class MTLShaderComputeImpl {
            public:
                texture2d<float, access::read_write> image_texture;
                uint2 gid;
                void main() {
                    float4 v = imageLoad(image_texture, int2(gid));
                    imageStore(image_texture, int2(gid), v + float4(0.1f, 0.2f, 0.3f, 1.0f));
                }
            };
            kernel void compute_image_entry(
                texture2d<float, access::read_write> image_texture [[texture(0)]],
                uint2 gid [[thread_position_in_grid]]) {
                MTLShaderComputeImpl inst;
                inst.image_texture = image_texture;
                inst.gid = gid;
                inst.main();
            }
        "#;

        let vs_c = compile_msl_entry(msl2_vs, Some("vertex_function_entry"), &[])
            .expect("msl2 patterns vertex shader must compile");
        let cs_c = compile_msl_entry(msl2_cs, Some("compute_image_entry"), &[])
            .expect("msl2 image_texture compute shader must compile");

        let gpipe = vk.create_graphics_pipeline(&vk_exec::GraphicsPipelineSpec {
            vs_spirv: vs_c.spirv,
            fs_spirv: None,
            color_attachments: vec![],
            depth_vk_format: 126,
            stencil_vk_format: 0,
            sample_count: 1,
            rasterization_enabled: true,
            alpha_to_coverage: false,
            alpha_to_one: false,
            vertex_bindings: vec![],
            vertex_attrs: vec![],
            topology: 3,
        }).expect("msl2 vertex VkGraphicsPipeline must succeed");
        vk.destroy_pipeline(gpipe);

        let cpipe = vk.create_compute_pipeline(&cs_c.spirv, [1; 3], [msl_spirv::WHOLE_GROUPS; 3])
            .expect("msl2 image_texture VkComputePipeline must succeed");
        vk.destroy_pipeline(cpipe);

        // 2. Compile & validate all 5 real dumped Blender 4.5 shaders in /tmp/obuntu-aot-diag/msl2/
        for idx in [0usize, 4usize] {
            let path = format!("/tmp/obuntu-aot-diag/msl2/shader_{idx}.metal");
            if let Ok(src) = std::fs::read_to_string(&path) {
                let shaders = compile_msl_library(&src, &[])
                    .unwrap_or_else(|e| panic!("real Blender {path} failed to compile: {e}"));
                assert!(!shaders.is_empty());
                let p = vk.create_graphics_pipeline(&vk_exec::GraphicsPipelineSpec {
                    vs_spirv: shaders[0].spirv.clone(),
                    fs_spirv: None,
                    color_attachments: vec![],
                    depth_vk_format: 126,
                    stencil_vk_format: 0,
                    sample_count: 1,
                    rasterization_enabled: true,
                    alpha_to_coverage: false,
                    alpha_to_one: false,
                    vertex_bindings: vec![],
                    vertex_attrs: vec![],
                    topology: 3,
                }).unwrap_or_else(|e| panic!("VkGraphicsPipeline failed for {path}: {e}"));
                vk.destroy_pipeline(p);
            }
        }

        // Real dumped compute_texture_update shaders (shader_1..3) across all 5 GPU_TEXTURE_* modes
        for idx in 1..=3usize {
            let path = format!("/tmp/obuntu-aot-diag/msl2/shader_{idx}.metal");
            if let Ok(src) = std::fs::read_to_string(&path) {
                for (tex_type, clear) in [("1", "0"), ("2", "0"), ("4", "0"), ("17", "0"), ("18", "1")] {
                    let macros = vec![
                        ("TEX_TYPE".into(), tex_type.into()),
                        ("INPUT_DATA_TYPE".into(), "float".into()),
                        ("OUTPUT_DATA_TYPE".into(), "float".into()),
                        ("COMPONENT_COUNT_INPUT".into(), "4".into()),
                        ("COMPONENT_COUNT_OUTPUT".into(), "4".into()),
                        ("IS_TEXTURE_CLEAR".into(), clear.into()),
                    ];
                    let shaders = compile_msl_library(&src, &macros)
                        .unwrap_or_else(|e| panic!("{path} (TEX_TYPE={tex_type}, CLEAR={clear}) failed: {e}"));
                    assert!(!shaders.is_empty());
                    let cp = vk.create_compute_pipeline(&shaders[0].spirv, [1; 3], [msl_spirv::WHOLE_GROUPS; 3])
                        .unwrap_or_else(|e| panic!("VkComputePipeline failed for {path} TEX_TYPE={tex_type}: {e}"));
                    vk.destroy_pipeline(cp);
                }

                // Also verify ObjC MTLCompileOptions with NSNumber macro values!
                if idx == 1 {
                    let dev = objc_metal::objc_system_default_metal_device();
                    let dict_cls = objc_getClass(b"NSMutableDictionary\0".as_ptr() as *const c_char);
                    let dict = objc_alloc_init(dict_cls);
                    let num_cls = objc_getClass(b"NSNumber\0".as_ptr() as *const c_char);
                    let n2 = objc_msgSend(num_cls as *mut c_void, intern_sel("numberWithInt:"), 2, 0, 0, 0);
                    let n4 = objc_msgSend(num_cls as *mut c_void, intern_sel("numberWithInt:"), 4, 0, 0, 0);
                    let n0 = objc_msgSend(num_cls as *mut c_void, intern_sel("numberWithInt:"), 0, 0, 0, 0);
                    let set_kv = |k: &str, v: *mut c_void| {
                        objc_msgSend(dict, intern_sel("setObject:forKey:"), v as usize, nsstring_from_str(k) as usize, 0, 0);
                    };
                    set_kv("TEX_TYPE", n2);
                    set_kv("INPUT_DATA_TYPE", nsstring_from_str("float"));
                    set_kv("OUTPUT_DATA_TYPE", nsstring_from_str("float"));
                    set_kv("COMPONENT_COUNT_INPUT", n4);
                    set_kv("COMPONENT_COUNT_OUTPUT", n4);
                    set_kv("IS_TEXTURE_CLEAR", n0);

                    let co_cls = objc_getClass(b"MTLCompileOptions\0".as_ptr() as *const c_char);
                    let co = objc_alloc_init(co_cls);
                    objc_msgSend(co, intern_sel("setPreprocessorMacros:"), dict as usize, 0, 0, 0);
                    let lib = objc_msgSend(
                        dev,
                        intern_sel("newLibraryWithSource:options:error:"),
                        nsstring_from_str(&src) as usize,
                        co as usize,
                        0,
                        0,
                    );
                    let fn_obj = objc_msgSend(lib, intern_sel("newFunctionWithName:"), nsstring_from_str("compute_texture_update") as usize, 0, 0, 0);
                    let cps = objc_msgSend(dev, intern_sel("newComputePipelineStateWithFunction:error:"), fn_obj as usize, 0, 0, 0);
                    assert!(!cps.is_null(), "compute_texture_update with NSNumber macros must create pipeline");
                    let pipe_handle = objc_state::metal_store()
                        .lock()
                        .unwrap()
                        .compute_pipelines
                        .get_mut(&(cps as usize))
                        .map(|p| p.pipeline_for([1; 3], [msl_spirv::WHOLE_GROUPS; 3]))
                        .unwrap_or(0);
                    assert_ne!(pipe_handle, 0, "compute_texture_update must produce a real non-zero VkPipeline");
                }
            }
        }
    }

    #[test]
    fn multi_color_geometry_renders_with_arm64_dirty_scissor_and_draw_registers() {
        let dev = objc_metal::objc_system_default_metal_device();
        let msl = r#"
            #include <metal_stdlib>
            using namespace metal;
            struct VertexIn {
                float2 pos [[attribute(0)]];
            };
            struct VertexOut {
                float4 position [[position]];
            };
            struct UniformColor {
                float4 rgba;
            };
            vertex VertexOut vs_geo(VertexIn in [[stage_in]]) {
                VertexOut out;
                out.position = float4(in.pos, 0.0, 1.0);
                return out;
            }
            fragment float4 fs_geo(
                VertexOut in [[stage_in]],
                constant UniformColor& u [[buffer(1)]]
            ) {
                return u.rgba;
            }
        "#;

        let lib = objc_msgSend(dev, intern_sel("newLibraryWithSource:options:error:"), nsstring_from_str(msl) as usize, 0, 0, 0);
        let vs_fn = objc_msgSend(lib, intern_sel("newFunctionWithName:"), nsstring_from_str("vs_geo") as usize, 0, 0, 0);
        let fs_fn = objc_msgSend(lib, intern_sel("newFunctionWithName:"), nsstring_from_str("fs_geo") as usize, 0, 0, 0);

        let vd_cls = objc_getClass(b"MTLVertexDescriptor\0".as_ptr() as *const c_char);
        let vd = objc_msgSend(vd_cls as *mut c_void, intern_sel("vertexDescriptor"), 0, 0, 0, 0);
        let a0 = objc_msgSend(objc_msgSend(vd, intern_sel("attributes"), 0, 0, 0, 0), intern_sel("objectAtIndexedSubscript:"), 0, 0, 0, 0);
        objc_msgSend(a0, intern_sel("setFormat:"), 29, 0, 0, 0); // float2
        objc_msgSend(a0, intern_sel("setOffset:"), 0, 0, 0, 0);
        objc_msgSend(a0, intern_sel("setBufferIndex:"), 0, 0, 0, 0);
        let l0 = objc_msgSend(objc_msgSend(vd, intern_sel("layouts"), 0, 0, 0, 0), intern_sel("objectAtIndexedSubscript:"), 0, 0, 0, 0);
        objc_msgSend(l0, intern_sel("setStride:"), 8, 0, 0, 0);

        let rpd_cls = objc_getClass(b"MTLRenderPipelineDescriptor\0".as_ptr() as *const c_char);
        let rpd = objc_alloc_init(rpd_cls);
        objc_msgSend(rpd, intern_sel("setVertexFunction:"), vs_fn as usize, 0, 0, 0);
        objc_msgSend(rpd, intern_sel("setFragmentFunction:"), fs_fn as usize, 0, 0, 0);
        objc_msgSend(rpd, intern_sel("setVertexDescriptor:"), vd as usize, 0, 0, 0);
        let ca0 = objc_msgSend(objc_msgSend(rpd, intern_sel("colorAttachments"), 0, 0, 0, 0), intern_sel("objectAtIndexedSubscript:"), 0, 0, 0, 0);
        objc_msgSend(ca0, intern_sel("setPixelFormat:"), 80, 0, 0, 0); // BGRA8Unorm
        let pso = objc_msgSend(dev, intern_sel("newRenderPipelineStateWithDescriptor:error:"), rpd as usize, 0, 0, 0);

        // Two triangles: left-bottom red, right-bottom green; top-center stays blue clear!
        let verts: [f32; 12] = [
            // Triangle 0 (left)
            -0.95, -0.95,
            -0.05, -0.95,
            -0.50,  0.20,
            // Triangle 1 (right)
             0.05, -0.95,
             0.95, -0.95,
             0.50,  0.20,
        ];
        let vbuf = objc_msgSend(dev, intern_sel("newBufferWithBytes:length:options:"), verts.as_ptr() as usize, std::mem::size_of_val(&verts), 0, 0);

        let layer_cls = objc_getClass(b"CAMetalLayer\0".as_ptr() as *const c_char);
        let layer = objc_alloc_init(layer_cls);
        objc_msgSend(layer, intern_sel("setPixelFormat:"), 80, 0, 0, 0);
        set_msg_fp_and_rect([64.0, 64.0, 0.0, 0.0], [64.0, 64.0, 0.0, 0.0]);
        objc_msgSend(layer, intern_sel("setDrawableSize:"), 64.0f64.to_bits() as usize, 64.0f64.to_bits() as usize, 0, 0);
        set_msg_fp_and_rect([0.0; 4], [0.0; 4]);
        let drawable = objc_msgSend(layer, intern_sel("nextDrawable"), 0, 0, 0, 0);
        let dtex = objc_msgSend(drawable, intern_sel("texture"), 0, 0, 0, 0);

        let rpass_cls = objc_getClass(b"MTLRenderPassDescriptor\0".as_ptr() as *const c_char);
        let rpass = objc_msgSend(rpass_cls as *mut c_void, intern_sel("renderPassDescriptor"), 0, 0, 0, 0);
        let rp0 = objc_msgSend(objc_msgSend(rpass, intern_sel("colorAttachments"), 0, 0, 0, 0), intern_sel("objectAtIndexedSubscript:"), 0, 0, 0, 0);
        objc_msgSend(rp0, intern_sel("setTexture:"), dtex as usize, 0, 0, 0);
        objc_msgSend(rp0, intern_sel("setLoadAction:"), 2, 0, 0, 0);
        objc_msgSend(rp0, intern_sel("setStoreAction:"), 1, 0, 0, 0);
        set_msg_fp_and_rect([0.0, 0.0, 1.0, 1.0], [0.0, 0.0, 1.0, 1.0]); // Blue clear
        objc_msgSend(rp0, intern_sel("setClearColor:"), 0, 0, 0, 0);
        set_msg_fp_and_rect([0.0; 4], [0.0; 4]);

        let q = objc_msgSend(dev, intern_sel("newCommandQueue"), 0, 0, 0, 0);
        let cb = objc_msgSend(q, intern_sel("commandBuffer"), 0, 0, 0, 0);
        let enc = objc_msgSend(cb, intern_sel("renderCommandEncoderWithDescriptor:"), rpass as usize, 0, 0, 0);
        objc_msgSend(enc, intern_sel("setRenderPipelineState:"), pso as usize, 0, 0, 0);
        // Simulate ARM64 dirty x3..x5 registers on setScissorRect: and 3-arg drawPrimitives:!
        let scissor: [usize; 4] = [0, 0, 64, 64];
        objc_msgSend(enc, intern_sel("setScissorRect:"), scissor.as_ptr() as usize, 0xdead_beef, 0x1234_5678, 0xfeed_face);
        objc_msgSend(enc, intern_sel("setVertexBuffer:offset:atIndex:"), vbuf as usize, 0, 0, 0);

        let red: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
        objc_msgSend(enc, intern_sel("setFragmentBytes:length:atIndex:"), red.as_ptr() as usize, 16, 1, 0);
        objc_msgSend(enc, intern_sel("drawPrimitives:vertexStart:vertexCount:"), 3, 0, 3, 0x7fff_dead_beef);

        let green: [f32; 4] = [0.0, 1.0, 0.0, 1.0];
        objc_msgSend(enc, intern_sel("setFragmentBytes:length:atIndex:"), green.as_ptr() as usize, 16, 1, 0);
        objc_msgSend(enc, intern_sel("drawPrimitives:vertexStart:vertexCount:"), 3, 3, 3, 0x7fff_cafe_babe);

        objc_msgSend(enc, intern_sel("endEncoding"), 0, 0, 0, 0);
        objc_msgSend(cb, intern_sel("presentDrawable:"), drawable as usize, 0, 0, 0);
        objc_msgSend(cb, intern_sel("commit"), 0, 0, 0, 0);

        let (fw, fh, rgba) = latest_presented_frame(layer as usize).expect("multi-color frame must be presented");
        assert_eq!((fw, fh), (64, 64));
        let px = |x: usize, y: usize| -> [u8; 4] {
            let i = (y * 64 + x) * 4;
            [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
        };
        // Top center (x=32, y=6) -> Blue clear
        let top = px(32, 6);
        assert!(top[0] < 10 && top[1] < 10 && top[2] > 245, "expected blue clear at top, got {top:?}");
        // Bottom-left triangle (x=16, y=50) -> Red
        let left = px(16, 50);
        assert!(left[0] > 245 && left[1] < 10 && left[2] < 10, "expected red triangle on left, got {left:?}");
        // Bottom-right triangle (x=48, y=50) -> Green
        let right = px(48, 50);
        assert!(right[0] < 10 && right[1] > 245 && right[2] < 10, "expected green triangle on right, got {right:?}");
    }

    #[test]
    fn blender_msl3_bitwise_assign_texel_fetch_offset_and_real_dumped_shaders_compile() {
        let vk = default_metal_device().vulkan.as_ref().expect("Vulkan 1.3 device required");

        // 1. Self-contained test covering every remaining msl3 failure pattern:
        //    |=, &=, ^=, <<=, >>=, %=, texelFetchOffset, enum type constructor _OVERLAY_BackgroundType(x),
        //    class field with array initializer before main()/VertexOut, SSBO pointer direct deref (*color_local),
        //    and to_float3x3 + transpose + function overloading.
        let msl3_vs = r#"
            using namespace metal;
            constant int MTL_uniform_buffer_base_index [[function_constant(0)]];
            #define ARR_LEN (2 * 2) - 1
            enum _OVERLAY_BackgroundType : uint32_t {
                BG_SOLID = 0u,
                BG_GRAD = (1u << 0u),
                BG_INV = ~BG_GRAD,
            };
            class MTLShaderVertexImpl {
            public:
                const float4 palette[ARR_LEN] = {
                    float4(1.0f, 0.0f, 0.0f, 1.0f),
                    float4(0.0f, 1.0f, 0.0f, 1.0f),
                    float4(0.0f, 0.0f, 1.0f, 1.0f),
                };
                constant float4 *color_local;
                #define color (*color_local)
                float4 gl_Position;
                float4 out_col;
                uint pack_bits(uint a, uint b) {
                    uint r = 0u;
                    r |= a << 0u;
                    r |= b << 8u;
                    r &= 0xFFFFu;
                    r ^= 0x10u;
                    r <<= 1u;
                    r >>= 1u;
                    return r;
                }
                float3 drw_screen_to_ndc(float3 p) { return p * 2.0f - 1.0f; }
                float2 drw_screen_to_ndc(float2 p) { return p * 2.0f - 1.0f; }
                void main() {
                    uint bg = _OVERLAY_BackgroundType(pack_bits(1u, 2u));
                    float3x3 m3 = transpose(to_float3x3(float4x4(1.0f)));
                    float3 p = m3 * drw_screen_to_ndc(float3(0.5f, 0.5f, 0.5f));
                    float2 q = drw_screen_to_ndc(float2(0.5f, 0.5f));
                    out_col = color + palette[bg % 3u] + float4(q, 0.0f, 0.0f);
                    gl_Position = float4(p, 1.0f);
                }
                typedef struct {
                    float4 gl_Position [[position]];
                    float4 out_col;
                } VertexOut;
            };
            #undef color
            vertex MTLShaderVertexImpl::VertexOut vertex_function_entry(
                const constant float4* color_buf [[buffer(MTL_uniform_buffer_base_index + 1)]]) {
                MTLShaderVertexImpl::VertexOut output;
                MTLShaderVertexImpl inst;
                inst.color_local = const_cast<constant float4*>(color_buf);
                inst.main();
                output.gl_Position = inst.gl_Position;
                output.out_col = inst.out_col;
                return output;
            }
        "#;

        let msl3_fs = r#"
            using namespace metal;
            enum _OVERLAY_BackgroundType : uint32_t { BG_SOLID = 0u, BG_GRAD = 1u };
            template<typename T> struct _mtl_sampler_2d { thread texture2d<T> *texture; thread sampler *samp; };
            class MTLShaderFragmentImpl {
            public:
                const float2 offsets[2] = { float2(0.0f, 0.0f), float2(1.0f, 1.0f) };
                _mtl_sampler_2d<float> img;
                float4 fragColor;
                void main() {
                    uint kind = _OVERLAY_BackgroundType(1u);
                    float4 a = texelFetchOffset(img, int2(0, 0), 0, int2(int(kind), 1));
                    fragColor = a + float4(offsets[0], offsets[1]);
                }
                typedef struct {
                    float4 fragColor [[color(0)]];
                } FragmentOut;
            };
            fragment MTLShaderFragmentImpl::FragmentOut fragment_function_entry(
                texture2d<float> img [[texture(0)]],
                sampler img_sampler [[sampler(0)]]) {
                MTLShaderFragmentImpl::FragmentOut output;
                MTLShaderFragmentImpl inst;
                inst.img.texture = &img;
                inst.img.samp = &img_sampler;
                inst.main();
                output.fragColor = inst.fragColor;
                return output;
            }
        "#;

        let vs_c = compile_msl_entry(msl3_vs, Some("vertex_function_entry"), &[])
            .expect("msl3 vertex shader must compile");
        let fs_c = compile_msl_entry(msl3_fs, Some("fragment_function_entry"), &[])
            .expect("msl3 fragment shader must compile");
        let pipe = vk.create_graphics_pipeline(&vk_exec::GraphicsPipelineSpec {
            vs_spirv: vs_c.spirv,
            fs_spirv: Some(fs_c.spirv),
            color_attachments: vec![vk_exec::ColorAttachmentBlendSpec::default()],
            depth_vk_format: 0,
            stencil_vk_format: 0,
            sample_count: 1,
            rasterization_enabled: true,
            alpha_to_coverage: false,
            alpha_to_one: false,
            vertex_bindings: vec![],
            vertex_attrs: vec![],
            topology: 3,
        }).expect("msl3 VkGraphicsPipeline must succeed");
        vk.destroy_pipeline(pipe);

        // 2. Compile & validate all 5 real dumped Blender 4.5 shaders in /tmp/obuntu-aot-diag/msl3/
        for idx in 0..5usize {
            let path = format!("/tmp/obuntu-aot-diag/msl3/shader_{idx}.metal");
            if let Ok(src) = std::fs::read_to_string(&path) {
                let shaders = compile_msl_library(&src, &[])
                    .unwrap_or_else(|e| panic!("real Blender {path} failed to compile: {e}"));
                assert!(!shaders.is_empty(), "{path} must produce a compiled entry point");
                let p = vk.create_graphics_pipeline(&vk_exec::GraphicsPipelineSpec {
                    vs_spirv: shaders[0].spirv.clone(),
                    fs_spirv: None,
                    color_attachments: vec![],
                    depth_vk_format: 126,
                    stencil_vk_format: 0,
                    sample_count: 1,
                    rasterization_enabled: true,
                    alpha_to_coverage: false,
                    alpha_to_one: false,
                    vertex_bindings: vec![],
                    vertex_attrs: vec![],
                    topology: 3,
                }).unwrap_or_else(|e| panic!("VkGraphicsPipeline failed for {path}: {e}"));
                vk.destroy_pipeline(p);
            }
        }
    }

    #[test]
    fn blender_msl4_point_coord_front_facing_gather_unpack_and_real_dumped_shaders_compile() {
        let vk = default_metal_device().vulkan.as_ref().expect("Vulkan 1.3 device required");

        // 1. Self-contained test covering all msl4 patterns:
        //    `(vec) == ...` non-cast disambiguation, gl_PointCoord, gl_FrontFacing,
        //    unpack_unorm4x8_to_float, textureGather, floatBitsToInt, to_float4x4,
        //    and passing `_mtl_sampler_buffer` to helper functions.
        let msl4_vs = r#"
            using namespace metal;
            template<typename T> struct _mtl_sampler_buffer { thread texture_buffer<T, access::read> *texture; thread sampler *samp; };
            bool is_zero(float2 vec) {
                return all(((vec) == (float2(0.0f))));
            }
            class MTLShaderVertexImpl {
            public:
                thread _mtl_sampler_buffer<float> attribute_tx;
                float4 gl_Position;
                float4 out_color;
                float4 fetch_attr(_mtl_sampler_buffer<float> buf) {
                    return texelFetch(buf, 0);
                }
                void main() {
                    float4 a = fetch_attr(attribute_tx);
                    int4 bits = floatBitsToInt(a);
                    float4 unpacked = unpack_unorm4x8_to_float(uint(bits.x));
                    float4x4 m4 = to_float4x4(float3x3(1.0f));
                    out_color = is_zero(a.xy) ? unpacked : a;
                    gl_Position = m4 * float4(0.0f, 0.0f, 0.0f, 1.0f);
                }
                typedef struct {
                    float4 gl_Position [[position]];
                    float4 out_color;
                } VertexOut;
            };
            vertex MTLShaderVertexImpl::VertexOut vertex_function_entry(
                texture_buffer<float, access::read> attribute_tx [[texture(0)]],
                sampler attribute_tx_sampler [[sampler(0)]]) {
                MTLShaderVertexImpl::VertexOut output;
                MTLShaderVertexImpl inst;
                inst.attribute_tx.texture = &attribute_tx;
                inst.attribute_tx.samp = &attribute_tx_sampler;
                inst.main();
                output.gl_Position = inst.gl_Position;
                output.out_color = inst.out_color;
                return output;
            }
        "#;

        let msl4_fs = r#"
            using namespace metal;
            template<typename T> struct _mtl_sampler_2d { thread texture2d<T> *texture; thread sampler *samp; };
            class MTLShaderFragmentImpl {
            public:
                _mtl_sampler_2d<float> img;
                float2 gl_PointCoord;
                bool gl_FrontFacing;
                float4 fragColor;
                void main() {
                    float4 g = textureGather(img, gl_PointCoord);
                    fragColor = gl_FrontFacing ? g : float4(1.0f) - g;
                }
                typedef struct {
                    float4 fragColor [[color(0)]];
                } FragmentOut;
            };
            fragment MTLShaderFragmentImpl::FragmentOut fragment_function_entry(
                texture2d<float> img [[texture(0)]],
                sampler img_sampler [[sampler(0)]],
                const float2 gl_PointCoord [[point_coord]],
                const bool gl_FrontFacing [[front_facing]]) {
                MTLShaderFragmentImpl::FragmentOut output;
                MTLShaderFragmentImpl inst;
                inst.img.texture = &img;
                inst.img.samp = &img_sampler;
                inst.gl_PointCoord = gl_PointCoord;
                inst.gl_FrontFacing = gl_FrontFacing;
                inst.main();
                output.fragColor = inst.fragColor;
                return output;
            }
        "#;

        let vs_c = compile_msl_entry(msl4_vs, Some("vertex_function_entry"), &[])
            .expect("msl4 vertex shader must compile");
        let fs_c = compile_msl_entry(msl4_fs, Some("fragment_function_entry"), &[])
            .expect("msl4 fragment shader must compile");
        let pipe = vk.create_graphics_pipeline(&vk_exec::GraphicsPipelineSpec {
            vs_spirv: vs_c.spirv,
            fs_spirv: Some(fs_c.spirv),
            color_attachments: vec![vk_exec::ColorAttachmentBlendSpec::default()],
            depth_vk_format: 0,
            stencil_vk_format: 0,
            sample_count: 1,
            rasterization_enabled: true,
            alpha_to_coverage: false,
            alpha_to_one: false,
            vertex_bindings: vec![],
            vertex_attrs: vec![],
            topology: 3,
        }).expect("msl4 VkGraphicsPipeline must succeed");
        vk.destroy_pipeline(pipe);

        // 2. Compile & validate all 5 real dumped Blender 4.5 shaders in /tmp/obuntu-aot-diag/msl4/
        let mut fs_spirvs = Vec::new();
        let mut vs_spirvs = Vec::new();
        for idx in 0..5usize {
            let path = format!("/tmp/obuntu-aot-diag/msl4/shader_{idx}.metal");
            if let Ok(src) = std::fs::read_to_string(&path) {
                let shaders = compile_msl_library(&src, &[])
                    .unwrap_or_else(|e| panic!("real Blender {path} failed to compile: {e}"));
                assert!(!shaders.is_empty(), "{path} must produce a compiled entry point");
                let sh = &shaders[0];
                let sm = vk.create_shader_module(&sh.spirv)
                    .unwrap_or_else(|e| panic!("vkCreateShaderModule failed for {path}: {e}"));
                vk.destroy_shader_module(sm);
                match sh.stage {
                    metallib::ShaderStage::Vertex => vs_spirvs.push((path, sh.spirv.clone())),
                    metallib::ShaderStage::Fragment => fs_spirvs.push((path, sh.spirv.clone())),
                    metallib::ShaderStage::Compute => {
                        let cp = vk.create_compute_pipeline(&sh.spirv, [1; 3], [msl_spirv::WHOLE_GROUPS; 3])
                            .unwrap_or_else(|e| panic!("VkComputePipeline failed for {path}: {e}"));
                        vk.destroy_pipeline(cp);
                    }
                }
            }
        }
        for (path, spv) in &vs_spirvs {
            let p = vk.create_graphics_pipeline(&vk_exec::GraphicsPipelineSpec {
                vs_spirv: spv.clone(),
                fs_spirv: None,
                color_attachments: vec![],
                depth_vk_format: 126,
                stencil_vk_format: 0,
                sample_count: 1,
                rasterization_enabled: true,
                alpha_to_coverage: false,
                alpha_to_one: false,
                vertex_bindings: vec![],
                vertex_attrs: vec![],
                topology: 3,
            }).unwrap_or_else(|e| panic!("VkGraphicsPipeline failed for {path}: {e}"));
            vk.destroy_pipeline(p);
        }
        for (path, spv) in &fs_spirvs {
            let p = vk.create_graphics_pipeline(&vk_exec::GraphicsPipelineSpec {
                vs_spirv: compile_msl_entry(msl4_vs, Some("vertex_function_entry"), &[]).unwrap().spirv,
                fs_spirv: Some(spv.clone()),
                color_attachments: vec![vk_exec::ColorAttachmentBlendSpec::default()],
                depth_vk_format: 0,
                stencil_vk_format: 0,
                sample_count: 1,
                rasterization_enabled: true,
                alpha_to_coverage: false,
                alpha_to_one: false,
                vertex_bindings: vec![],
                vertex_attrs: vec![],
                topology: 3,
            }).unwrap_or_else(|e| panic!("VkGraphicsPipeline failed for {path}: {e}"));
            vk.destroy_pipeline(p);
        }
    }

    #[test]
    fn final_4_msl_builtins_cross_format_blit9_and_unaligned_ubo_offset_work() {
        let vk = default_metal_device().vulkan.as_ref().expect("Vulkan 1.3 device required");

        // 1. textureLodOffset + sizeof(float4*) + empty ()
        let fs_src = r#"
            using namespace metal;
            template<typename T> struct _mtl_sampler_2d { thread texture2d<T> *texture; thread sampler *samp; };
            class MTLShaderFragmentImpl {
            public:
                _mtl_sampler_2d<float> img;
                float4 fragColor;
                void main() {
                    int sz = int(sizeof(float4*)) + ();
                    fragColor = textureLodOffset(img, float2(0.5f, 0.5f), 0.0f, int2(sz, 0));
                }
                typedef struct { float4 fragColor [[color(0)]]; } FragmentOut;
            };
            fragment MTLShaderFragmentImpl::FragmentOut fragment_function_entry(
                texture2d<float> img [[texture(0)]],
                sampler img_sampler [[sampler(0)]]) {
                MTLShaderFragmentImpl::FragmentOut output;
                MTLShaderFragmentImpl inst;
                inst.img.texture = &img;
                inst.img.samp = &img_sampler;
                inst.main();
                output.fragColor = inst.fragColor;
                return output;
            }
        "#;
        let fs_c = compile_msl_entry(fs_src, Some("fragment_function_entry"), &[])
            .expect("textureLodOffset + sizeof(T*) + empty () must compile");
        let sm = vk.create_shader_module(&fs_c.spirv).expect("FS VkShaderModule must succeed");
        vk.destroy_shader_module(sm);

        // 2. atomicAnd + bitCount + findLSB/findMSB in compute kernel
        let cs_src = r#"
            using namespace metal;
            kernel void compute_function_entry(
                device uint *buf [[buffer(0)]],
                uint tid [[thread_position_in_grid]]) {
                uint prev = atomicAnd(buf[tid], 0xFF00FF00u);
                int bits = bitCount(prev) + findLSB(prev | 1u);
                buf[tid] = uint(bits);
            }
        "#;
        let cs_c = compile_msl_entry(cs_src, Some("compute_function_entry"), &[])
            .expect("atomicAnd + bitCount compute shader must compile");
        let cp = vk.create_compute_pipeline(&cs_c.spirv, [1; 3], [msl_spirv::WHOLE_GROUPS; 3]).expect("compute VkPipeline must succeed");
        vk.destroy_pipeline(cp);

        // 3. Cross-format 9-arg copyFromTexture (RGBA8Unorm -> BGRA8Unorm) via x86_64 SysV ABI regs (src, 0, 0, dst)
        let dev = objc_metal::objc_system_default_metal_device();
        let td_cls = objc_getClass(b"MTLTextureDescriptor\0".as_ptr() as *const c_char);
        let td_src = objc_msgSend(td_cls as *mut c_void, intern_sel("texture2DDescriptorWithPixelFormat:width:height:mipmapped:"), 70, 4, 4, 0);
        let td_dst = objc_msgSend(td_cls as *mut c_void, intern_sel("texture2DDescriptorWithPixelFormat:width:height:mipmapped:"), 80, 4, 4, 0);
        let tex_src = objc_msgSend(dev, intern_sel("newTextureWithDescriptor:"), td_src as usize, 0, 0, 0);
        let tex_dst = objc_msgSend(dev, intern_sel("newTextureWithDescriptor:"), td_dst as usize, 0, 0, 0);

        // Fill RGBA8 source with pure orange (R=250, G=120, B=10, A=255)
        let mut pixels = vec![0u8; 4 * 4 * 4];
        for px in pixels.chunks_exact_mut(4) {
            px.copy_from_slice(&[250, 120, 10, 255]);
        }
        let reg: [usize; 6] = [0, 0, 0, 4, 4, 1];
        objc_msgSend(tex_src, intern_sel("replaceRegion:mipmapLevel:withBytes:bytesPerRow:"), reg.as_ptr() as usize, 0, pixels.as_ptr() as usize, 16);

        let q = objc_msgSend(dev, intern_sel("newCommandQueue"), 0, 0, 0, 0);
        let cb = objc_msgSend(q, intern_sel("commandBuffer"), 0, 0, 0, 0);
        let benc = objc_msgSend(cb, intern_sel("blitCommandEncoder"), 0, 0, 0, 0);
        objc_msgSend(
            benc,
            intern_sel("copyFromTexture:sourceSlice:sourceLevel:sourceOrigin:sourceSize:toTexture:destinationSlice:destinationLevel:destinationOrigin:"),
            tex_src as usize,
            0,
            0,
            tex_dst as usize,
        );
        objc_msgSend(benc, intern_sel("endEncoding"), 0, 0, 0, 0);
        objc_msgSend(cb, intern_sel("commit"), 0, 0, 0, 0);

        // Read back BGRA8 destination as RGBA8 via Vulkan readback_image_rgba8 and verify R/G/B/A preserved!
        let dst_img = objc_state::metal_store()
            .lock()
            .unwrap()
            .textures
            .get(&(tex_dst as usize))
            .and_then(|t| t.vk_image.clone())
            .expect("dst vk_image");
        let rgba = vk.readback_image_rgba8(&dst_img).expect("readback must succeed");
        assert_eq!(&rgba[0..4], &[250, 120, 10, 255], "cross-format RGBA8->BGRA8 blit9 must preserve channels");
    }

    #[test]
    fn msl5_shader_and_spirv_validator_prevent_driver_crashes() {
        let vk = default_metal_device().vulkan.as_ref().expect("Vulkan 1.3 device required");

        // 1. Test bool output field, bool->float/uint, bvec4->vec4, select(vec2, vec2, bool),
        //    not(bvec4), !bvec4, bvec4==bvec4, and switch with complex macro case expressions!
        let msl5_vs = r#"
            using namespace metal;
            struct VertexOut {
                float4 pos [[position]];
                bool flag [[flat]];
                float4 col;
            };
            vertex VertexOut vs_entry(uint vid [[vertex_id]]) {
                VertexOut o;
                bool b = (vid == 0u);
                bool4 bv = bool4(b, !b, b, !b);
                bool4 nbv = not(bv);
                bool eq = all(bv == nbv);
                float2 s = select(float2(0.0f), float2(1.0f), eq);
                float4 fv = float4(nbv);
                int k = 0;
                switch (int(vid)) {
                    case (1 << 0): k = 1; break;
                    case ((1 << 0) | (1 << 1)): k = 2; break;
                    default: k = 3; break;
                }
                o.flag = b;
                o.col = fv + float4(s, float(b), float(uint(b) + uint(k)));
                o.pos = float4(0.0f, 0.0f, 0.0f, 1.0f);
                return o;
            }
        "#;
        let vs_c = compile_msl_entry(msl5_vs, Some("vs_entry"), &[])
            .expect("msl5 bool/select/switch vertex shader must compile and pass validate_spirv");
        let pipe = vk.create_graphics_pipeline(&vk_exec::GraphicsPipelineSpec {
            vs_spirv: vs_c.spirv.clone(),
            fs_spirv: None,
            color_attachments: vec![],
            depth_vk_format: 126,
            stencil_vk_format: 0,
            sample_count: 1,
            rasterization_enabled: true,
            alpha_to_coverage: false,
            alpha_to_one: false,
            vertex_bindings: vec![],
            vertex_attrs: vec![],
            topology: 3,
        }).expect("msl5 VkGraphicsPipeline must succeed on RTX 2000 Ada");
        vk.destroy_pipeline(pipe);

        // 2. Compile & validate the 1 last failing Blender shader /tmp/obuntu-aot-diag/msl5/shader_0.metal!
        let path = "/tmp/obuntu-aot-diag/msl5/shader_0.metal";
        if let Ok(src) = std::fs::read_to_string(path) {
            let shaders = compile_msl_library(&src, &[])
                .unwrap_or_else(|e| panic!("real Blender {path} failed to compile: {e}"));
            assert!(!shaders.is_empty());
            let sh = &shaders[0];
            spirv::validate_spirv(&sh.spirv).expect("msl5 shader_0 must pass validate_spirv");
            let p = vk.create_graphics_pipeline(&vk_exec::GraphicsPipelineSpec {
                vs_spirv: vs_c.spirv,
                fs_spirv: Some(sh.spirv.clone()),
                color_attachments: vec![
                    vk_exec::ColorAttachmentBlendSpec::default(),
                    vk_exec::ColorAttachmentBlendSpec::default(),
                ],
                depth_vk_format: 0,
                stencil_vk_format: 0,
                sample_count: 1,
                rasterization_enabled: true,
                alpha_to_coverage: false,
                alpha_to_one: false,
                vertex_bindings: vec![],
                vertex_attrs: vec![],
                topology: 3,
            }).unwrap_or_else(|e| panic!("VkGraphicsPipeline failed for {path}: {e}"));
            vk.destroy_pipeline(p);
        }

        // 3. Verify validate_spirv rejects a deliberately malformed OpStore type mismatch before Vulkan sees it!
        let mut bad = spirv::SpirvBuilder::new();
        let f32_ty = bad.ty_float(32);
        let ptr = bad.local_var(f32_ty);
        let wrong_val = bad.const_bool(true);
        bad.emit(spirv::OP_STORE, &[ptr, wrong_val]);
        bad.emit(spirv::OP_RETURN, &[]);
        let mid = bad.alloc_id();
        bad.entry_point(spirv::EXEC_MODEL_VERTEX, mid, "main", &[]);
        let bad_words = bad.finish_single_entry(mid);
        let err = spirv::validate_spirv(&bad_words).expect_err("validator must catch Bool stored into Float*");
        assert!(err.contains("OpStore type mismatch"), "unexpected err: {err}");
        assert!(vk.create_shader_module(&bad_words).is_err(), "create_shader_module must reject invalid SPIR-V safely");
    }

    #[test]
    fn blender_two_pass_offscreen_to_rgba16f_present_constexpr_sampler_and_int_mod_work() {
        let dev = objc_metal::objc_system_default_metal_device();
        let queue = objc_msgSend(dev, intern_sel("newCommandQueue"), 0, 0, 0, 0);
        assert!(!queue.is_null());

        // 1. Verify mod(int, int) and float-only math builtins with integer args pass validate_spirv & vkCreateShaderModule
        let int_mod_msl = r#"
            #include <metal_stdlib>
            using namespace metal;
            fragment float4 fs_int_mod(float4 pos [[position]]) {
                int a = int(pos.x);
                int b = 7;
                float m1 = mod(a, b);
                int2 v = int2(a, 11);
                float2 m2 = mod(v, int2(5, 3));
                float p = pow(a, 2) + saturate(a) + mix(0, 1, 0.5f) + smoothstep(0, 10, a);
                return float4(m1, m2.x, m2.y, p);
            }
        "#;
        let mod_sh = compile_msl_entry(int_mod_msl, Some("fs_int_mod"), &[])
            .expect("mod(int, int) + int float-math must compile and pass validate_spirv");
        let vk = default_metal_device().vulkan.as_ref().expect("RTX 2000 Ada Vulkan context");
        let sm = vk.create_shader_module(&mod_sh.spirv).expect("vkCreateShaderModule for int mod");
        vk.destroy_shader_module(sm);

        // 2. Verify function-scope and inline constexpr sampler variants compile cleanly
        let inline_samp_msl = r#"
            #include <metal_stdlib>
            using namespace metal;
            struct VOut { float4 pos [[position]]; float2 uv; };
            vertex VOut vs_s(uint vid [[vertex_id]]) {
                VOut o;
                o.uv = float2((vid << 1) & 2, vid & 2);
                o.pos = float4(o.uv * float2(2.0f, -2.0f) + float2(-1.0f, 1.0f), 0.0f, 1.0f);
                return o;
            }
            fragment float4 fs_s(VOut v [[stage_in]], texture2d<float> t [[texture(0)]]) {
                constexpr sampler local_s(coord::normalized, address::clamp_to_edge, filter::linear);
                float4 a = t.sample(local_s, v.uv);
                float4 b = t.sample(sampler(filter::linear), v.uv, level(0.0f));
                return a * 0.5f + b * 0.5f;
            }
        "#;
        let shs = compile_msl_library(inline_samp_msl, &[]).expect("inline/local constexpr sampler must compile");
        assert_eq!(shs.len(), 2, "both vs_s and fs_s must compile cleanly");

        // 3. Pass 1: Offscreen 64x64 R8G8B8A8_UNORM (MTLPixelFormatRGBA8Unorm = 70)
        //    Draw A: Blender-style vertex pulling via vs_b=[0,1,2] & fs_b=[1,2] (vattrs=0)
        //    Draw B: Stage-in vertex buffer configured via LAZY rpd.vertexDescriptor (NO setVertexDescriptor:)
        let td_cls = objc_getClass(b"MTLTextureDescriptor\0".as_ptr() as *const c_char);
        let off_td = objc_msgSend(
            td_cls as *mut c_void,
            intern_sel("texture2DDescriptorWithPixelFormat:width:height:mipmapped:"),
            70, // RGBA8Unorm -> VkFormat 37
            64,
            64,
            0,
        );
        objc_msgSend(off_td, intern_sel("setUsage:"), 0x05, 0, 0, 0); // ShaderRead | RenderTarget
        let off_tex = objc_msgSend(dev, intern_sel("newTextureWithDescriptor:"), off_td as usize, 0, 0, 0);
        assert!(!off_tex.is_null());

        let pull_msl = r#"
            #include <metal_stdlib>
            using namespace metal;
            constant int MTL_uniform_buffer_base_index [[function_constant(0)]];
            struct VOut {
                float4 pos [[position]];
                float4 col;
            };
            vertex VOut vs_pull(
                uint vid [[vertex_id]],
                constant float4* verts [[buffer(MTL_uniform_buffer_base_index)]],
                constant float4* tint [[buffer(MTL_uniform_buffer_base_index+1)]],
                constant float4* bias [[buffer(MTL_uniform_buffer_base_index+2)]]
            ) {
                VOut o;
                o.pos = verts[vid];
                o.col = tint[0] + bias[0];
                return o;
            }
            fragment float4 fs_pull(
                VOut in [[stage_in]],
                constant float4* scale [[buffer(MTL_uniform_buffer_base_index+1)]],
                constant float4* addv [[buffer(MTL_uniform_buffer_base_index+2)]]
            ) {
                return in.col * scale[0] + addv[0];
            }
        "#;
        let pull_lib = objc_msgSend(
            dev,
            intern_sel("newLibraryWithSource:options:error:"),
            nsstring_from_str(pull_msl) as usize,
            0,
            0,
            0,
        );
        let fcv_cls = objc_getClass(b"MTLFunctionConstantValues\0".as_ptr() as *const c_char);
        let fcv = objc_alloc_init(fcv_cls);
        let base_idx: i32 = 0;
        objc_msgSend(
            fcv,
            intern_sel("setConstantValue:type:atIndex:"),
            (&base_idx as *const i32) as usize,
            29, // MTLDataTypeInt
            0,
            0,
        );
        let pull_vs = objc_msgSend(
            pull_lib,
            intern_sel("newFunctionWithName:constantValues:error:"),
            nsstring_from_str("vs_pull") as usize,
            fcv as usize,
            0,
            0,
        );
        let pull_fs = objc_msgSend(
            pull_lib,
            intern_sel("newFunctionWithName:constantValues:error:"),
            nsstring_from_str("fs_pull") as usize,
            fcv as usize,
            0,
            0,
        );
        let rpd_cls = objc_getClass(b"MTLRenderPipelineDescriptor\0".as_ptr() as *const c_char);
        let rpd_pull = objc_alloc_init(rpd_cls);
        objc_msgSend(rpd_pull, intern_sel("setVertexFunction:"), pull_vs as usize, 0, 0, 0);
        objc_msgSend(rpd_pull, intern_sel("setFragmentFunction:"), pull_fs as usize, 0, 0, 0);
        let p_cas = objc_msgSend(rpd_pull, intern_sel("colorAttachments"), 0, 0, 0, 0);
        let p_ca0 = objc_msgSend(p_cas, intern_sel("objectAtIndexedSubscript:"), 0, 0, 0, 0);
        objc_msgSend(p_ca0, intern_sel("setPixelFormat:"), 70, 0, 0, 0);
        let pso_pull = objc_msgSend(
            dev,
            intern_sel("newRenderPipelineStateWithDescriptor:error:"),
            rpd_pull as usize,
            0,
            0,
            0,
        );
        assert!(!pso_pull.is_null());

        // Draw B: Stage-in shader using LAZY rpd.vertexDescriptor (NEVER calling setVertexDescriptor:)
        let lazy_vd_msl = r#"
            #include <metal_stdlib>
            using namespace metal;
            struct VIn {
                float2 pos [[attribute(0)]];
                float4 col [[attribute(1)]];
            };
            struct VOut {
                float4 pos [[position]];
                float4 col;
            };
            vertex VOut vs_stage(VIn in [[stage_in]]) {
                VOut o;
                o.pos = float4(in.pos, 0.0f, 1.0f);
                o.col = in.col;
                return o;
            }
            fragment float4 fs_stage(VOut in [[stage_in]]) {
                return in.col;
            }
        "#;
        let lazy_lib = objc_msgSend(
            dev,
            intern_sel("newLibraryWithSource:options:error:"),
            nsstring_from_str(lazy_vd_msl) as usize,
            0,
            0,
            0,
        );
        let lazy_vs = objc_msgSend(lazy_lib, intern_sel("newFunctionWithName:"), nsstring_from_str("vs_stage") as usize, 0, 0, 0);
        let lazy_fs = objc_msgSend(lazy_lib, intern_sel("newFunctionWithName:"), nsstring_from_str("fs_stage") as usize, 0, 0, 0);
        let rpd_lazy = objc_alloc_init(rpd_cls);
        objc_msgSend(rpd_lazy, intern_sel("setVertexFunction:"), lazy_vs as usize, 0, 0, 0);
        objc_msgSend(rpd_lazy, intern_sel("setFragmentFunction:"), lazy_fs as usize, 0, 0, 0);
        let l_cas = objc_msgSend(rpd_lazy, intern_sel("colorAttachments"), 0, 0, 0, 0);
        let l_ca0 = objc_msgSend(l_cas, intern_sel("objectAtIndexedSubscript:"), 0, 0, 0, 0);
        objc_msgSend(l_ca0, intern_sel("setPixelFormat:"), 70, 0, 0, 0);
        // Access vertexDescriptor lazily without ever calling setVertexDescriptor:!
        let lazy_vd = objc_msgSend(rpd_lazy, intern_sel("vertexDescriptor"), 0, 0, 0, 0);
        assert!(!lazy_vd.is_null(), "MTLRenderPipelineDescriptor.vertexDescriptor must lazily allocate");
        let attrs = objc_msgSend(lazy_vd, intern_sel("attributes"), 0, 0, 0, 0);
        let a0 = objc_msgSend(attrs, intern_sel("objectAtIndexedSubscript:"), 0, 0, 0, 0);
        objc_msgSend(a0, intern_sel("setFormat:"), 29, 0, 0, 0); // MTLVertexFormatFloat2
        objc_msgSend(a0, intern_sel("setOffset:"), 0, 0, 0, 0);
        objc_msgSend(a0, intern_sel("setBufferIndex:"), 0, 0, 0, 0);
        let a1 = objc_msgSend(attrs, intern_sel("objectAtIndexedSubscript:"), 1, 0, 0, 0);
        objc_msgSend(a1, intern_sel("setFormat:"), 31, 0, 0, 0); // MTLVertexFormatFloat4
        objc_msgSend(a1, intern_sel("setOffset:"), 8, 0, 0, 0);
        objc_msgSend(a1, intern_sel("setBufferIndex:"), 0, 0, 0, 0);
        let layouts = objc_msgSend(lazy_vd, intern_sel("layouts"), 0, 0, 0, 0);
        let l0 = objc_msgSend(layouts, intern_sel("objectAtIndexedSubscript:"), 0, 0, 0, 0);
        objc_msgSend(l0, intern_sel("setStride:"), 24, 0, 0, 0);
        let pso_lazy = objc_msgSend(
            dev,
            intern_sel("newRenderPipelineStateWithDescriptor:error:"),
            rpd_lazy as usize,
            0,
            0,
            0,
        );
        assert!(!pso_lazy.is_null());

        // Left-half red-orange quad (2 triangles = 6 verts) for Draw A
        let left_verts: [f32; 24] = [
            -1.0, -1.0, 0.0, 1.0,
             0.0, -1.0, 0.0, 1.0,
             0.0,  1.0, 0.0, 1.0,
            -1.0, -1.0, 0.0, 1.0,
             0.0,  1.0, 0.0, 1.0,
            -1.0,  1.0, 0.0, 1.0,
        ];
        let tint: [f32; 4] = [0.8, 0.2, 0.0, 1.0];
        let bias: [f32; 4] = [0.2, 0.1, 0.0, 0.0];
        let scale: [f32; 4] = [1.0, 1.0, 1.0, 1.0];
        let addv: [f32; 4] = [0.0, 0.0, 0.0, 0.0];
        let b_verts = objc_msgSend(dev, intern_sel("newBufferWithBytes:length:options:"), left_verts.as_ptr() as usize, std::mem::size_of_val(&left_verts), 0, 0);
        let b_tint = objc_msgSend(dev, intern_sel("newBufferWithBytes:length:options:"), tint.as_ptr() as usize, 16, 0, 0);
        let b_bias = objc_msgSend(dev, intern_sel("newBufferWithBytes:length:options:"), bias.as_ptr() as usize, 16, 0, 0);
        let b_scale = objc_msgSend(dev, intern_sel("newBufferWithBytes:length:options:"), scale.as_ptr() as usize, 16, 0, 0);
        let b_add = objc_msgSend(dev, intern_sel("newBufferWithBytes:length:options:"), addv.as_ptr() as usize, 16, 0, 0);

        // Right-half bright blue quad (2 triangles = 6 verts, 24 bytes each: float2 pos + float4 col) for Draw B
        let right_verts: [f32; 36] = [
            0.0, -1.0,  0.0, 0.4, 1.0, 1.0,
            1.0, -1.0,  0.0, 0.4, 1.0, 1.0,
            1.0,  1.0,  0.0, 0.4, 1.0, 1.0,
            0.0, -1.0,  0.0, 0.4, 1.0, 1.0,
            1.0,  1.0,  0.0, 0.4, 1.0, 1.0,
            0.0,  1.0,  0.0, 0.4, 1.0, 1.0,
        ];
        let b_right = objc_msgSend(dev, intern_sel("newBufferWithBytes:length:options:"), right_verts.as_ptr() as usize, std::mem::size_of_val(&right_verts), 0, 0);

        // Execute Pass 1 into offscreen R8G8B8A8_UNORM texture
        let cb1 = objc_msgSend(queue, intern_sel("commandBuffer"), 0, 0, 0, 0);
        let rp_cls = objc_getClass(b"MTLRenderPassDescriptor\0".as_ptr() as *const c_char);
        let rp1 = objc_msgSend(rp_cls as *mut c_void, intern_sel("renderPassDescriptor"), 0, 0, 0, 0);
        let rp1_cas = objc_msgSend(rp1, intern_sel("colorAttachments"), 0, 0, 0, 0);
        let rp1_ca0 = objc_msgSend(rp1_cas, intern_sel("objectAtIndexedSubscript:"), 0, 0, 0, 0);
        objc_msgSend(rp1_ca0, intern_sel("setTexture:"), off_tex as usize, 0, 0, 0);
        objc_msgSend(rp1_ca0, intern_sel("setLoadAction:"), 2, 0, 0, 0); // Clear
        objc_msgSend(rp1_ca0, intern_sel("setStoreAction:"), 1, 0, 0, 0); // Store
        set_msg_fp_and_rect([0.094, 0.094, 0.094, 1.0], [0.094, 0.094, 0.094, 1.0]);
        objc_msgSend(rp1_ca0, intern_sel("setClearColor:"), 0, 0, 0, 0);
        set_msg_fp_and_rect([0.0; 4], [0.0; 4]);

        let enc1 = objc_msgSend(cb1, intern_sel("renderCommandEncoderWithDescriptor:"), rp1 as usize, 0, 0, 0);
        // Draw A (vertex pulling, vs_b=[0,1,2], fs_b=[1,2])
        objc_msgSend(enc1, intern_sel("setRenderPipelineState:"), pso_pull as usize, 0, 0, 0);
        objc_msgSend(enc1, intern_sel("setVertexBuffer:offset:atIndex:"), b_verts as usize, 0, 0, 0);
        objc_msgSend(enc1, intern_sel("setVertexBuffer:offset:atIndex:"), b_tint as usize, 0, 1, 0);
        objc_msgSend(enc1, intern_sel("setVertexBuffer:offset:atIndex:"), b_bias as usize, 0, 2, 0);
        objc_msgSend(enc1, intern_sel("setFragmentBuffer:offset:atIndex:"), b_scale as usize, 0, 1, 0);
        objc_msgSend(enc1, intern_sel("setFragmentBuffer:offset:atIndex:"), b_add as usize, 0, 2, 0);
        objc_msgSend(enc1, intern_sel("drawPrimitives:vertexStart:vertexCount:"), 3, 0, 6, 0);
        // Draw B (lazy vertexDescriptor stage_in)
        objc_msgSend(enc1, intern_sel("setRenderPipelineState:"), pso_lazy as usize, 0, 0, 0);
        objc_msgSend(enc1, intern_sel("setVertexBuffer:offset:atIndex:"), b_right as usize, 0, 0, 0);
        objc_msgSend(enc1, intern_sel("drawPrimitives:vertexStart:vertexCount:"), 3, 0, 6, 0);
        objc_msgSend(enc1, intern_sel("endEncoding"), 0, 0, 0, 0);
        objc_msgSend(cb1, intern_sel("commit"), 0, 0, 0, 0);
        objc_msgSend(cb1, intern_sel("waitUntilCompleted"), 0, 0, 0, 0);

        // 4. Pass 2: Blender GHOST_ContextMTL.mm fullscreen present shader -> RGBA16Float (115 -> VkFormat 97) CAMetalLayer!
        let ghost_present_msl = r#"
            #include <metal_stdlib>
            using namespace metal;
            struct Vertex {
                float4 pos [[position]];
                float2 texCoord;
            };
            vertex Vertex vertex_shader(uint v_id [[vertex_id]]) {
                Vertex vtx;
                vtx.texCoord = float2((v_id << 1) & 2, v_id & 2);
                vtx.pos = float4(vtx.texCoord * float2(2.0f, -2.0f) + float2(-1.0f, 1.0f), 0.0f, 1.0f);
                return vtx;
            }
            constexpr sampler s {};
            fragment float4 fragment_shader(Vertex v [[stage_in]],
                                            texture2d<float> texture [[texture(0)]]) {
                return texture.sample(s, v.texCoord);
            }
        "#;
        let ghost_lib = objc_msgSend(
            dev,
            intern_sel("newLibraryWithSource:options:error:"),
            nsstring_from_str(ghost_present_msl) as usize,
            0,
            0,
            0,
        );
        let ghost_vs = objc_msgSend(ghost_lib, intern_sel("newFunctionWithName:"), nsstring_from_str("vertex_shader") as usize, 0, 0, 0);
        let ghost_fs = objc_msgSend(ghost_lib, intern_sel("newFunctionWithName:"), nsstring_from_str("fragment_shader") as usize, 0, 0, 0);
        let rpd_pres = objc_alloc_init(rpd_cls);
        objc_msgSend(rpd_pres, intern_sel("setVertexFunction:"), ghost_vs as usize, 0, 0, 0);
        objc_msgSend(rpd_pres, intern_sel("setFragmentFunction:"), ghost_fs as usize, 0, 0, 0);
        let pr_cas = objc_msgSend(rpd_pres, intern_sel("colorAttachments"), 0, 0, 0, 0);
        let pr_ca0 = objc_msgSend(pr_cas, intern_sel("objectAtIndexedSubscript:"), 0, 0, 0, 0);
        objc_msgSend(pr_ca0, intern_sel("setPixelFormat:"), 115, 0, 0, 0); // MTLPixelFormatRGBA16Float -> VkFormat 97!
        let pso_pres = objc_msgSend(
            dev,
            intern_sel("newRenderPipelineStateWithDescriptor:error:"),
            rpd_pres as usize,
            0,
            0,
            0,
        );
        assert!(!pso_pres.is_null());

        let layer_cls = objc_getClass(b"CAMetalLayer\0".as_ptr() as *const c_char);
        let layer = objc_alloc_init(layer_cls);
        objc_msgSend(layer, intern_sel("setPixelFormat:"), 115, 0, 0, 0); // RGBA16Float!
        set_msg_fp_and_rect([64.0, 64.0, 0.0, 0.0], [64.0, 64.0, 0.0, 0.0]);
        objc_msgSend(layer, intern_sel("setDrawableSize:"), 64.0f64.to_bits() as usize, 64.0f64.to_bits() as usize, 0, 0);
        set_msg_fp_and_rect([0.0; 4], [0.0; 4]);
        let drawable = objc_msgSend(layer, intern_sel("nextDrawable"), 0, 0, 0, 0);
        let draw_tex = objc_msgSend(drawable, intern_sel("texture"), 0, 0, 0, 0);

        let cb2 = objc_msgSend(queue, intern_sel("commandBuffer"), 0, 0, 0, 0);
        let rp2 = objc_msgSend(rp_cls as *mut c_void, intern_sel("renderPassDescriptor"), 0, 0, 0, 0);
        let rp2_cas = objc_msgSend(rp2, intern_sel("colorAttachments"), 0, 0, 0, 0);
        let rp2_ca0 = objc_msgSend(rp2_cas, intern_sel("objectAtIndexedSubscript:"), 0, 0, 0, 0);
        objc_msgSend(rp2_ca0, intern_sel("setTexture:"), draw_tex as usize, 0, 0, 0);
        objc_msgSend(rp2_ca0, intern_sel("setLoadAction:"), 2, 0, 0, 0); // Clear
        objc_msgSend(rp2_ca0, intern_sel("setStoreAction:"), 1, 0, 0, 0); // Store
        set_msg_fp_and_rect([0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 0.0, 1.0]);
        objc_msgSend(rp2_ca0, intern_sel("setClearColor:"), 0, 0, 0, 0);
        set_msg_fp_and_rect([0.0; 4], [0.0; 4]);

        let enc2 = objc_msgSend(cb2, intern_sel("renderCommandEncoderWithDescriptor:"), rp2 as usize, 0, 0, 0);
        objc_msgSend(enc2, intern_sel("setRenderPipelineState:"), pso_pres as usize, 0, 0, 0);
        // Bind ONLY fs_t[0] (NO explicit sampler state — uses constexpr sampler s!)
        objc_msgSend(enc2, intern_sel("setFragmentTexture:atIndex:"), off_tex as usize, 0, 0, 0);
        objc_msgSend(enc2, intern_sel("drawPrimitives:vertexStart:vertexCount:"), 3, 0, 3, 0);
        objc_msgSend(enc2, intern_sel("endEncoding"), 0, 0, 0, 0);
        objc_msgSend(cb2, intern_sel("presentDrawable:"), drawable as usize, 0, 0, 0);
        objc_msgSend(cb2, intern_sel("commit"), 0, 0, 0, 0);
        objc_msgSend(cb2, intern_sel("waitUntilCompleted"), 0, 0, 0, 0);

        let (pw, ph, rgba) = latest_presented_frame(layer as usize)
            .expect("RGBA16Float CAMetalLayer must present decoded RGBA8888 frame");
        assert_eq!((pw, ph), (64, 64));
        assert_eq!(rgba.len(), 64 * 64 * 4);

        // Left half center (16, 32) -> Draw A vertex-pulled color ~(255, 77, 0, 255)
        let left_px = &rgba[(32 * 64 + 16) * 4..(32 * 64 + 16) * 4 + 4];
        assert!(
            left_px[0] > 230 && left_px[1] > 50 && left_px[1] < 110 && left_px[2] < 20 && left_px[3] > 240,
            "left half must show Draw A vertex-pulled orange-red, got {left_px:?}"
        );

        // Right half center (48, 32) -> Draw B lazy vertexDescriptor blue-cyan ~(0, 102, 255, 255)
        let right_px = &rgba[(32 * 64 + 48) * 4..(32 * 64 + 48) * 4 + 4];
        assert!(
            right_px[0] < 20 && right_px[1] > 80 && right_px[1] < 130 && right_px[2] > 230 && right_px[3] > 240,
            "right half must show Draw B lazy-vertexDescriptor bright blue, got {right_px:?}"
        );
    }

    #[test]
    fn x86_64_sysv_abi_buf_to_tex_replace_region_and_depth_stencil_sample_view_work() {
        use obuntu_abi_objc::runtime::{class_getMethodImplementation, object_getClass};

        #[repr(C)]
        #[derive(Clone, Copy)]
        struct MtlOrigin { x: usize, y: usize, z: usize }
        #[repr(C)]
        #[derive(Clone, Copy)]
        struct MtlSize { width: usize, height: usize, depth: usize }
        #[repr(C)]
        #[derive(Clone, Copy)]
        struct MtlRegion { origin: MtlOrigin, size: MtlSize }

        let dev = objc_metal::objc_system_default_metal_device();
        let queue = objc_msgSend(dev, intern_sel("newCommandQueue"), 0, 0, 0, 0);

        // 1. Test true x86_64 SysV ABI 9-arg copyFromBuffer:...toTexture:... (R8Unorm font atlas sub-rect)
        let td_cls = objc_getClass(b"MTLTextureDescriptor\0".as_ptr() as *const c_char);
        let r8_td = objc_msgSend(
            td_cls as *mut c_void,
            intern_sel("texture2DDescriptorWithPixelFormat:width:height:mipmapped:"),
            10, // MTLPixelFormatR8Unorm
            16,
            8,
            0,
        );
        let r8_tex = objc_msgSend(dev, intern_sel("newTextureWithDescriptor:"), r8_td as usize, 0, 0, 0);
        assert!(!r8_tex.is_null());

        let glyph_bytes: [u8; 8] = [10, 20, 30, 40, 50, 60, 70, 80]; // 4x2 sub-rect
        let staging = objc_msgSend(
            dev,
            intern_sel("newBufferWithBytes:length:options:"),
            glyph_bytes.as_ptr() as usize,
            glyph_bytes.len(),
            0,
            0,
        );
        let cb = objc_msgSend(queue, intern_sel("commandBuffer"), 0, 0, 0, 0);
        let benc = objc_msgSend(cb, intern_sel("blitCommandEncoder"), 0, 0, 0, 0);
        let sel_b2t = intern_sel("copyFromBuffer:sourceOffset:sourceBytesPerRow:sourceBytesPerImage:sourceSize:toTexture:destinationSlice:destinationLevel:destinationOrigin:");
        let imp_b2t = class_getMethodImplementation(object_getClass(benc), sel_b2t);
        assert!(!imp_b2t.is_null());
        let fn_b2t: extern "C" fn(
            *mut c_void, *const c_char,
            usize, usize, usize, usize,
            MtlSize, usize, usize, usize, MtlOrigin,
        ) -> *mut c_void = unsafe { std::mem::transmute(imp_b2t) };
        fn_b2t(
            benc, sel_b2t,
            staging as usize, 0, 4, 8,
            MtlSize { width: 4, height: 2, depth: 1 },
            r8_tex as usize, 0, 0,
            MtlOrigin { x: 4, y: 2, z: 0 },
        );
        objc_msgSend(benc, intern_sel("endEncoding"), 0, 0, 0, 0);
        objc_msgSend(cb, intern_sel("commit"), 0, 0, 0, 0);
        objc_msgSend(cb, intern_sel("waitUntilCompleted"), 0, 0, 0, 0);

        // Read back the uploaded 4x2 sub-region using true x86_64 SysV ABI getBytes:bytesPerRow:fromRegion:mipmapLevel:
        let sel_gb = intern_sel("getBytes:bytesPerRow:fromRegion:mipmapLevel:");
        let imp_gb = class_getMethodImplementation(object_getClass(r8_tex), sel_gb);
        let fn_gb: extern "C" fn(
            *mut c_void, *const c_char,
            *mut u8, usize, MtlRegion, usize,
        ) -> *mut c_void = unsafe { std::mem::transmute(imp_gb) };
        let mut out_sub = [0u8; 8];
        fn_gb(
            r8_tex, sel_gb,
            out_sub.as_mut_ptr(), 4,
            MtlRegion { origin: MtlOrigin { x: 4, y: 2, z: 0 }, size: MtlSize { width: 4, height: 2, depth: 1 } },
            0,
        );
        assert_eq!(out_sub, glyph_bytes, "x86_64 SysV ABI copyFromBuffer:toTexture: + getBytes: sub-rect mismatch");

        // 2. Test true x86_64 SysV ABI replaceRegion:mipmapLevel:withBytes:bytesPerRow:
        let sel_rr = intern_sel("replaceRegion:mipmapLevel:withBytes:bytesPerRow:");
        let imp_rr = class_getMethodImplementation(object_getClass(r8_tex), sel_rr);
        let fn_rr: extern "C" fn(
            *mut c_void, *const c_char,
            MtlRegion, usize, *const u8, usize,
        ) -> *mut c_void = unsafe { std::mem::transmute(imp_rr) };
        let patch: [u8; 4] = [201, 202, 203, 204]; // 2x2 at (0, 0)
        fn_rr(
            r8_tex, sel_rr,
            MtlRegion { origin: MtlOrigin { x: 0, y: 0, z: 0 }, size: MtlSize { width: 2, height: 2, depth: 1 } },
            0, patch.as_ptr(), 2,
        );
        let mut out_patch = [0u8; 4];
        fn_gb(
            r8_tex, sel_gb,
            out_patch.as_mut_ptr(), 2,
            MtlRegion { origin: MtlOrigin { x: 0, y: 0, z: 0 }, size: MtlSize { width: 2, height: 2, depth: 1 } },
            0,
        );
        assert_eq!(out_patch, patch, "x86_64 SysV ABI replaceRegion: sub-rect mismatch");

        // 3. Verify Depth32Float_Stencil8 creates a separate depth-only sample_view for shader sampling
        let vk = default_metal_device().vulkan.as_ref().expect("Vulkan context");
        let ds_img = vk
            .create_image_full(16, 16, 1, 260, 1, 1, 1) // Depth32Float_Stencil8
            .expect("Depth32Float_Stencil8 creation must succeed");
        assert_ne!(ds_img.view, 0);
        assert_ne!(ds_img.sample_view, 0);
        assert_ne!(ds_img.sample_view, ds_img.view, "Depth+Stencil image must have a dedicated depth-only sample_view");
    }

    #[test]
    fn iosurface_create_properties_metal_texture_render_readback_and_cpu_sync_work() {
        use obuntu_abi_darwin::cf::{cf_dict_create_mutable, cf_dict_set_value, cf_number_create};
        use obuntu_abi_darwin::cf_extra::K_CF_TYPE_DICT_KEY_CALLBACKS;
        use obuntu_abi_darwin::sysctl::cf_string_create_with_cstr;
        use obuntu_abi_foundation::collections::nsdict_from_pairs;
        use obuntu_abi_foundation::values::nsnumber_int;

        let dev = objc_metal::objc_system_default_metal_device();
        let queue = objc_msgSend(dev, intern_sel("newCommandQueue"), 0, 0, 0, 0);

        // 1. Verify IOSurfaceCreate(NULL) preserves 1920x1080 fallback
        let null_surf = iosurface_create(std::ptr::null());
        assert_eq!(iosurface_get_width(null_surf), 1920);
        assert_eq!(iosurface_get_height(null_surf), 1080);
        assert_eq!(iosurface_get_bytes_per_row(null_surf), 1920 * 4);
        unsafe { drop(Box::from_raw(null_surf as *mut IoSurfaceHandle)); }

        // 2. Verify IOSurfaceCreate(CFDictionaryRef) parses width/height/bpe/bpr/pixelFormat (padded 256B row stride, BGRA)
        let cf_str = |s: &[u8]| cf_string_create_with_cstr(std::ptr::null(), s.as_ptr() as *const c_char, 0x0800_0100);
        let cf_i32 = |v: i32| cf_number_create(std::ptr::null(), 3, &v as *const i32 as *const c_void);
        let props = cf_dict_create_mutable(
            std::ptr::null(),
            0,
            &K_CF_TYPE_DICT_KEY_CALLBACKS as *const _ as *const c_void,
            std::ptr::null(),
        );
        cf_dict_set_value(props, cf_str(b"IOSurfaceWidth\0") as *const c_void, cf_i32(48) as *const c_void);
        cf_dict_set_value(props, cf_str(b"IOSurfaceHeight\0") as *const c_void, cf_i32(32) as *const c_void);
        cf_dict_set_value(props, cf_str(b"IOSurfaceBytesPerElement\0") as *const c_void, cf_i32(4) as *const c_void);
        cf_dict_set_value(props, cf_str(b"IOSurfaceBytesPerRow\0") as *const c_void, cf_i32(256) as *const c_void);
        cf_dict_set_value(props, cf_str(b"IOSurfacePixelFormat\0") as *const c_void, cf_i32(0x4247_5241) as *const c_void); // 'BGRA'

        let bgra_surf = iosurface_create(props as *const c_void);
        assert!(!bgra_surf.is_null());
        assert_eq!(iosurface_get_width(bgra_surf), 48);
        assert_eq!(iosurface_get_height(bgra_surf), 32);
        assert_eq!(iosurface_get_bytes_per_row(bgra_surf), 256);

        // 3. Create MTLTexture backed by bgra_surf via [MTLDevice newTextureWithDescriptor:iosurface:plane:]
        let td_cls = objc_getClass(b"MTLTextureDescriptor\0".as_ptr() as *const c_char);
        let td = objc_msgSend(
            td_cls as *mut c_void,
            intern_sel("texture2DDescriptorWithPixelFormat:width:height:mipmapped:"),
            80, // BGRA8Unorm
            48,
            32,
            0,
        );
        let bgra_tex = objc_msgSend(
            dev,
            intern_sel("newTextureWithDescriptor:iosurface:plane:"),
            td as usize,
            bgra_surf as usize,
            0,
            0,
        );
        assert!(!bgra_tex.is_null());
        assert_eq!(objc_msgSend(bgra_tex, intern_sel("iosurface"), 0, 0, 0, 0), bgra_surf);
        assert_eq!(objc_msgSend(bgra_tex, intern_sel("iosurfacePlane"), 0, 0, 0, 0) as usize, 0);
        assert_eq!(objc_msgSend(bgra_tex, intern_sel("width"), 0, 0, 0, 0) as usize, 48);
        assert_eq!(objc_msgSend(bgra_tex, intern_sel("height"), 0, 0, 0, 0) as usize, 32);

        // 4. Render pass: clear bgra_tex to R=0.2, G=0.6, B=1.0, A=1.0 -> commit -> verify BGRA bytes in IOSurfaceGetBaseAddress!
        let cb1 = objc_msgSend(queue, intern_sel("commandBuffer"), 0, 0, 0, 0);
        let rp_cls = objc_getClass(b"MTLRenderPassDescriptor\0".as_ptr() as *const c_char);
        let rp1 = objc_msgSend(rp_cls as *mut c_void, intern_sel("renderPassDescriptor"), 0, 0, 0, 0);
        let rp1_cas = objc_msgSend(rp1, intern_sel("colorAttachments"), 0, 0, 0, 0);
        let rp1_ca0 = objc_msgSend(rp1_cas, intern_sel("objectAtIndexedSubscript:"), 0, 0, 0, 0);
        objc_msgSend(rp1_ca0, intern_sel("setTexture:"), bgra_tex as usize, 0, 0, 0);
        objc_msgSend(rp1_ca0, intern_sel("setLoadAction:"), 2, 0, 0, 0); // Clear
        objc_msgSend(rp1_ca0, intern_sel("setStoreAction:"), 1, 0, 0, 0); // Store
        set_msg_fp_and_rect([0.2, 0.6, 1.0, 1.0], [0.2, 0.6, 1.0, 1.0]);
        objc_msgSend(rp1_ca0, intern_sel("setClearColor:"), 0, 0, 0, 0);
        set_msg_fp_and_rect([0.0; 4], [0.0; 4]);
        let enc1 = objc_msgSend(cb1, intern_sel("renderCommandEncoderWithDescriptor:"), rp1 as usize, 0, 0, 0);
        objc_msgSend(enc1, intern_sel("endEncoding"), 0, 0, 0, 0);
        objc_msgSend(cb1, intern_sel("commit"), 0, 0, 0, 0);
        objc_msgSend(cb1, intern_sel("waitUntilCompleted"), 0, 0, 0, 0);

        let base = iosurface_get_base_address(bgra_surf) as *const u8;
        assert!(!base.is_null());
        // Row 10, col 20 at padded stride 256 -> BGRA(255, 153, 51, 255)
        let px = unsafe { std::slice::from_raw_parts(base.add(10 * 256 + 20 * 4), 4) };
        assert!(
            px[0] > 245 && px[1] > 140 && px[1] < 166 && px[2] > 40 && px[2] < 65 && px[3] > 245,
            "BGRA IOSurface pixel at padded stride 256 must match clear color (B=255,G=153,R=51,A=255), got {px:?}"
        );

        // 5. Verify CPU-written IOSurface -> sampled by GPU -> rendered into an NSDictionary-created 'RGBA' IOSurface!
        assert_eq!(iosurface_lock(bgra_surf, 0, std::ptr::null_mut()), 0);
        let base_mut = iosurface_get_base_address(bgra_surf) as *mut u8;
        for y in 0..32usize {
            for x in 0..48usize {
                let off = y * 256 + x * 4;
                // Write bright green BGRA = (B=10, G=240, R=30, A=255)
                unsafe {
                    *base_mut.add(off) = 10;
                    *base_mut.add(off + 1) = 240;
                    *base_mut.add(off + 2) = 30;
                    *base_mut.add(off + 3) = 255;
                }
            }
        }
        assert_eq!(iosurface_unlock(bgra_surf, 0, std::ptr::null_mut()), 0);

        let ns_props = nsdict_from_pairs(vec![
            (nsstring_from_str("IOSurfaceWidth"), nsnumber_int(48)),
            (nsstring_from_str("IOSurfaceHeight"), nsnumber_int(32)),
            (nsstring_from_str("IOSurfaceBytesPerElement"), nsnumber_int(4)),
            (nsstring_from_str("IOSurfacePixelFormat"), nsnumber_int(0x5247_4241)), // 'RGBA'
        ]);
        let rgba_surf = iosurface_create(ns_props as *const c_void);
        assert_eq!(iosurface_get_width(rgba_surf), 48);
        assert_eq!(iosurface_get_height(rgba_surf), 32);
        // Pass nil descriptor to verify fallback sizing from IOSurface!
        let rgba_tex = objc_msgSend(
            dev,
            intern_sel("newTextureWithDescriptor:iosurface:plane:"),
            0,
            rgba_surf as usize,
            0,
            0,
        );
        assert_eq!(objc_msgSend(rgba_tex, intern_sel("width"), 0, 0, 0, 0) as usize, 48);
        assert_eq!(objc_msgSend(rgba_tex, intern_sel("height"), 0, 0, 0, 0) as usize, 32);

        let blit_msl = r#"
            #include <metal_stdlib>
            using namespace metal;
            struct VOut { float4 pos [[position]]; float2 uv; };
            vertex VOut vs_copy(uint vid [[vertex_id]]) {
                VOut o;
                o.uv = float2((vid << 1) & 2, vid & 2);
                o.pos = float4(o.uv * float2(2.0f, -2.0f) + float2(-1.0f, 1.0f), 0.0f, 1.0f);
                return o;
            }
            constexpr sampler s {};
            fragment float4 fs_copy(VOut v [[stage_in]], texture2d<float> t [[texture(0)]]) {
                return t.sample(s, v.uv);
            }
        "#;
        let lib = objc_msgSend(
            dev,
            intern_sel("newLibraryWithSource:options:error:"),
            nsstring_from_str(blit_msl) as usize,
            0,
            0,
            0,
        );
        let vs = objc_msgSend(lib, intern_sel("newFunctionWithName:"), nsstring_from_str("vs_copy") as usize, 0, 0, 0);
        let fs = objc_msgSend(lib, intern_sel("newFunctionWithName:"), nsstring_from_str("fs_copy") as usize, 0, 0, 0);
        let rpd_cls = objc_getClass(b"MTLRenderPipelineDescriptor\0".as_ptr() as *const c_char);
        let rpd = objc_alloc_init(rpd_cls);
        objc_msgSend(rpd, intern_sel("setVertexFunction:"), vs as usize, 0, 0, 0);
        objc_msgSend(rpd, intern_sel("setFragmentFunction:"), fs as usize, 0, 0, 0);
        let cas = objc_msgSend(rpd, intern_sel("colorAttachments"), 0, 0, 0, 0);
        let ca0 = objc_msgSend(cas, intern_sel("objectAtIndexedSubscript:"), 0, 0, 0, 0);
        objc_msgSend(ca0, intern_sel("setPixelFormat:"), 70, 0, 0, 0); // RGBA8Unorm
        let pso = objc_msgSend(dev, intern_sel("newRenderPipelineStateWithDescriptor:error:"), rpd as usize, 0, 0, 0);
        assert!(!pso.is_null());

        let cb2 = objc_msgSend(queue, intern_sel("commandBuffer"), 0, 0, 0, 0);
        let rp2 = objc_msgSend(rp_cls as *mut c_void, intern_sel("renderPassDescriptor"), 0, 0, 0, 0);
        let rp2_cas = objc_msgSend(rp2, intern_sel("colorAttachments"), 0, 0, 0, 0);
        let rp2_ca0 = objc_msgSend(rp2_cas, intern_sel("objectAtIndexedSubscript:"), 0, 0, 0, 0);
        objc_msgSend(rp2_ca0, intern_sel("setTexture:"), rgba_tex as usize, 0, 0, 0);
        objc_msgSend(rp2_ca0, intern_sel("setLoadAction:"), 2, 0, 0, 0);
        objc_msgSend(rp2_ca0, intern_sel("setStoreAction:"), 1, 0, 0, 0);
        let enc2 = objc_msgSend(cb2, intern_sel("renderCommandEncoderWithDescriptor:"), rp2 as usize, 0, 0, 0);
        objc_msgSend(enc2, intern_sel("setRenderPipelineState:"), pso as usize, 0, 0, 0);
        objc_msgSend(enc2, intern_sel("setFragmentTexture:atIndex:"), bgra_tex as usize, 0, 0, 0);
        objc_msgSend(enc2, intern_sel("drawPrimitives:vertexStart:vertexCount:"), 3, 0, 3, 0);
        objc_msgSend(enc2, intern_sel("endEncoding"), 0, 0, 0, 0);
        objc_msgSend(cb2, intern_sel("commit"), 0, 0, 0, 0);
        objc_msgSend(cb2, intern_sel("waitUntilCompleted"), 0, 0, 0, 0);

        let rgba_base = iosurface_get_base_address(rgba_surf) as *const u8;
        let out_px = unsafe { std::slice::from_raw_parts(rgba_base.add(16 * 48 * 4 + 24 * 4), 4) };
        assert!(
            out_px[0] > 20 && out_px[0] < 45 && out_px[1] > 230 && out_px[2] < 20 && out_px[3] > 245,
            "RGBA IOSurface must contain sampled CPU-written green (R=30,G=240,B=10,A=255), got {out_px:?}"
        );

        // 6. Verify _kIOSurfaceIsGlobal symbol is registered cleanly
        let mut syms = HashMap::new();
        register_symbols(&mut syms);
        assert!(syms.contains_key("_kIOSurfaceIsGlobal"), "missing _kIOSurfaceIsGlobal symbol");

        unsafe {
            drop(Box::from_raw(bgra_surf as *mut IoSurfaceHandle));
            drop(Box::from_raw(rgba_surf as *mut IoSurfaceHandle));
        }
    }

    #[test]
    fn angle_display_mtl_initialize_device_caps_sret_dispatch_data_and_shared_event_work() {
        use obuntu_abi_darwin::sync::{dispatch_data_create, dispatch_release};
        use obuntu_abi_objc::dispatch::objc_msgSend_stret;

        // 1. Device discovery: MTLCopyAllDevices + MTLCreateSystemDefaultDevice
        let devices = objc_metal::mtl_copy_all_devices();
        assert!(!devices.is_null());
        assert_eq!(objc_msgSend(devices, intern_sel("count"), 0, 0, 0, 0) as usize, 1);
        let dev = objc_msgSend(devices, intern_sel("objectAtIndex:"), 0, 0, 0, 0);
        assert_eq!(dev, objc_metal::objc_system_default_metal_device());
        assert_eq!(objc_msgSend(dev, intern_sel("registryID"), 0, 0, 0, 0) as u64, 0x1000_0001);
        let name_obj = objc_msgSend(dev, intern_sel("name"), 0, 0, 0, 0);
        let name_str = obuntu_abi_foundation::strings::nsstring_to_string(name_obj).unwrap_or_default();
        assert!(!name_str.is_empty(), "MTLDevice.name must be non-empty");

        // 2. ANGLE DisplayMtl::initializeFeatures / initializeLimits capability queries
        assert_eq!(objc_msgSend(dev, intern_sel("isLowPower"), 0, 0, 0, 0) as usize, 0);
        assert_eq!(objc_msgSend(dev, intern_sel("isHeadless"), 0, 0, 0, 0) as usize, 0);
        assert_eq!(objc_msgSend(dev, intern_sel("isRemovable"), 0, 0, 0, 0) as usize, 0);
        let vulkan = default_metal_device().vulkan.as_ref().unwrap();
        let (info, vram) = (&vulkan.info, vulkan.device_local_bytes() as usize);
        assert_eq!(objc_msgSend(dev, intern_sel("hasUnifiedMemory"), 0, 0, 0, 0) as usize, usize::from(info.device_type != "discrete"));
        assert_eq!(objc_msgSend(dev, intern_sel("isDepth24Stencil8PixelFormatSupported"), 0, 0, 0, 0) as usize, 1);
        assert_eq!(objc_msgSend(dev, intern_sel("supports32BitFloatFiltering"), 0, 0, 0, 0) as usize, 1);
        assert_eq!(objc_msgSend(dev, intern_sel("supports32BitMSAA"), 0, 0, 0, 0) as usize, 1);
        assert_eq!(objc_msgSend(dev, intern_sel("supportsBCTextureCompression"), 0, 0, 0, 0) as usize, 1);
        assert_eq!(objc_msgSend(dev, intern_sel("supportsQueryTextureLOD"), 0, 0, 0, 0) as usize, 1);
        assert_eq!(objc_msgSend(dev, intern_sel("supportsPullModelInterpolation"), 0, 0, 0, 0) as usize, 1);
        assert_eq!(objc_msgSend(dev, intern_sel("supportsShaderBarycentricCoordinates"), 0, 0, 0, 0) as usize, usize::from(default_metal_device().vulkan.as_ref().unwrap().fragment_barycentric));
        assert_eq!(objc_msgSend(dev, intern_sel("supportsDynamicLibraries"), 0, 0, 0, 0) as usize, 0);
        assert_eq!(objc_msgSend(dev, intern_sel("supportsRenderDynamicLibraries"), 0, 0, 0, 0) as usize, 0);
        assert_eq!(objc_msgSend(dev, intern_sel("supportsFunctionPointers"), 0, 0, 0, 0) as usize, 0);
        assert_eq!(objc_msgSend(dev, intern_sel("supportsRaytracing"), 0, 0, 0, 0) as usize, 0);
        assert_eq!(objc_msgSend(dev, intern_sel("areProgrammableSamplePositionsSupported"), 0, 0, 0, 0) as usize, 0);
        assert_eq!(objc_msgSend(dev, intern_sel("areRasterOrderGroupsSupported"), 0, 0, 0, 0) as usize, 0);
        assert_eq!(objc_msgSend(dev, intern_sel("readWriteTextureSupport"), 0, 0, 0, 0) as usize, 2);
        assert_eq!(objc_msgSend(dev, intern_sel("argumentBuffersSupport"), 0, 0, 0, 0) as usize, 1);
        assert_eq!(objc_msgSend(dev, intern_sel("maxBufferLength"), 0, 0, 0, 0) as usize, (info.max_storage_buffer as usize).min(vram) & !15);
        assert_eq!(objc_msgSend(dev, intern_sel("recommendedMaxWorkingSetSize"), 0, 0, 0, 0) as usize, vram);
        assert_eq!(objc_msgSend(dev, intern_sel("maxThreadgroupMemoryLength"), 0, 0, 0, 0) as usize, info.max_shared_memory as usize);

        for fam in [1001usize, 1007, 2001, 2002, 3001, 3002, 3003, 5001] {
            assert_eq!(objc_msgSend(dev, intern_sel("supportsFamily:"), fam, 0, 0, 0) as usize, 1, "family {fam}");
        }
        assert_eq!(objc_msgSend(dev, intern_sel("supportsFamily:"), 9999, 0, 0, 0) as usize, 0);
        for sc in [1usize, 2, 4, 8] {
            assert_eq!(objc_msgSend(dev, intern_sel("supportsTextureSampleCount:"), sc, 0, 0, 0) as usize, 1);
        }
        assert_eq!(objc_msgSend(dev, intern_sel("supportsTextureSampleCount:"), 16, 0, 0, 0) as usize, 0);

        // 3. Verify maxThreadsPerThreadgroup returns the 24-byte MTLSize via sret!
        let mut tg_size = objc_metal::MtlSizeRet { width: 0, height: 0, depth: 0 };
        objc_msgSend_stret(
            &mut tg_size as *mut _ as *mut c_void,
            dev,
            intern_sel("maxThreadsPerThreadgroup"),
            0,
            0,
            0,
        );
        assert_eq!([tg_size.width, tg_size.height, tg_size.depth].map(|v| v as u32), info.max_group_size);

        // 4. Verify newLibraryWithData:error: works safely on dispatch_data_t (NOT NSData!) and clears *error = nil
        let fake_mtlb = b"MTLB\x00\x00\x02\x00\x00\x00\x00\x00\x00\x00\x00\x00";
        let ddata = dispatch_data_create(
            fake_mtlb.as_ptr() as *const c_void,
            fake_mtlb.len(),
            std::ptr::null_mut(),
            std::ptr::null(),
        );
        let mut err_slot: usize = 0xdead_beef;
        let lib = objc_msgSend(
            dev,
            intern_sel("newLibraryWithData:error:"),
            ddata as usize,
            &mut err_slot as *mut usize as usize,
            0,
            0,
        );
        assert!(!lib.is_null());
        assert_eq!(err_slot, 0, "newLibraryWithData:error: must clear *error = nil");
        dispatch_release(ddata);

        let fcv_cls = objc_getClass(b"MTLFunctionConstantValues\0".as_ptr() as *const c_char);
        let fcv = objc_alloc_init(fcv_cls);
        let mut fn_err: usize = 0xdead_beef;
        let func = objc_msgSend(
            lib,
            intern_sel("newFunctionWithName:constantValues:error:"),
            nsstring_from_str("angle_internal_blit") as usize,
            fcv as usize,
            &mut fn_err as *mut usize as usize,
            0,
        );
        assert!(!func.is_null());
        assert_eq!(fn_err, 0);

        // 5. Verify newComputePipelineStateWithFunction:options:reflection:error: clears *refl and *err with options=1
        let mut refl_slot: usize = 0x1234;
        let mut cps_err: usize = 0x5678;
        let cps = objc_msgSend(
            dev,
            intern_sel("newComputePipelineStateWithFunction:options:reflection:error:"),
            func as usize,
            1, // MTLPipelineOptionArgumentInfo (non-zero!)
            &mut refl_slot as *mut usize as usize,
            &mut cps_err as *mut usize as usize,
        );
        assert!(!cps.is_null());
        assert_eq!(refl_slot, 0);
        assert_eq!(cps_err, 0);

        // 6. Verify MTLSharedEvent + encodeSignalEvent:value: + commit advances signaledValue
        let ev = objc_msgSend(dev, intern_sel("newSharedEvent"), 0, 0, 0, 0);
        assert!(!ev.is_null());
        assert_eq!(objc_msgSend(ev, intern_sel("signaledValue"), 0, 0, 0, 0) as u64, 0);
        let q = objc_msgSend(dev, intern_sel("newCommandQueueWithDescriptor:"), 0, 0, 0, 0);
        let cb = objc_msgSend(q, intern_sel("commandBuffer"), 0, 0, 0, 0);
        objc_msgSend(cb, intern_sel("encodeSignalEvent:value:"), ev as usize, 7, 0, 0);
        objc_msgSend(cb, intern_sel("commit"), 0, 0, 0, 0);
        assert_eq!(objc_msgSend(ev, intern_sel("signaledValue"), 0, 0, 0, 0) as u64, 7);
    }

    #[test]
    fn mtl_sampler_descriptor_full_metal3_properties_and_vk_sampler_creation_work() {
        use obuntu_abi_objc::runtime::{class_getMethodImplementation, object_getClass};

        let dev = objc_metal::objc_system_default_metal_device();
        let sd_cls = objc_getClass(b"MTLSamplerDescriptor\0".as_ptr() as *const c_char);
        let sd = objc_alloc_init(sd_cls);
        assert!(!sd.is_null());

        // Integer / bool properties round-trip
        objc_msgSend(sd, intern_sel("setMinFilter:"), 1, 0, 0, 0);
        objc_msgSend(sd, intern_sel("setMagFilter:"), 0, 0, 0, 0);
        objc_msgSend(sd, intern_sel("setMipFilter:"), 2, 0, 0, 0);
        objc_msgSend(sd, intern_sel("setMaxAnisotropy:"), 8, 0, 0, 0);
        objc_msgSend(sd, intern_sel("setSAddressMode:"), 2, 0, 0, 0);
        objc_msgSend(sd, intern_sel("setTAddressMode:"), 3, 0, 0, 0);
        objc_msgSend(sd, intern_sel("setRAddressMode:"), 4, 0, 0, 0);
        objc_msgSend(sd, intern_sel("setBorderColor:"), 2, 0, 0, 0);
        objc_msgSend(sd, intern_sel("setNormalizedCoordinates:"), 1, 0, 0, 0);
        objc_msgSend(sd, intern_sel("setCompareFunction:"), 3, 0, 0, 0);
        objc_msgSend(sd, intern_sel("setLodAverage:"), 1, 0, 0, 0);
        objc_msgSend(sd, intern_sel("setSupportArgumentBuffers:"), 1, 0, 0, 0);
        objc_msgSend(sd, intern_sel("setLabel:"), nsstring_from_str("angle-sampler") as usize, 0, 0, 0);

        assert_eq!(objc_msgSend(sd, intern_sel("minFilter"), 0, 0, 0, 0) as usize, 1);
        assert_eq!(objc_msgSend(sd, intern_sel("magFilter"), 0, 0, 0, 0) as usize, 0);
        assert_eq!(objc_msgSend(sd, intern_sel("mipFilter"), 0, 0, 0, 0) as usize, 2);
        assert_eq!(objc_msgSend(sd, intern_sel("maxAnisotropy"), 0, 0, 0, 0) as usize, 8);
        assert_eq!(objc_msgSend(sd, intern_sel("sAddressMode"), 0, 0, 0, 0) as usize, 2);
        assert_eq!(objc_msgSend(sd, intern_sel("tAddressMode"), 0, 0, 0, 0) as usize, 3);
        assert_eq!(objc_msgSend(sd, intern_sel("rAddressMode"), 0, 0, 0, 0) as usize, 4);
        assert_eq!(objc_msgSend(sd, intern_sel("borderColor"), 0, 0, 0, 0) as usize, 2);
        assert_eq!(objc_msgSend(sd, intern_sel("normalizedCoordinates"), 0, 0, 0, 0) as usize, 1);
        assert_eq!(objc_msgSend(sd, intern_sel("compareFunction"), 0, 0, 0, 0) as usize, 3);
        assert_eq!(objc_msgSend(sd, intern_sel("lodAverage"), 0, 0, 0, 0) as usize, 1);
        assert_eq!(objc_msgSend(sd, intern_sel("supportArgumentBuffers"), 0, 0, 0, 0) as usize, 1);
        let lbl = obuntu_abi_foundation::strings::nsstring_to_string(
            objc_msgSend(sd, intern_sel("label"), 0, 0, 0, 0),
        );
        assert_eq!(lbl.as_deref(), Some("angle-sampler"));

        // f32 lodMinClamp / lodMaxClamp round-trip via real x86_64 SysV ABI (xmm0)
        let cls = object_getClass(sd);
        let set_min_fn: extern "C" fn(*mut c_void, *const c_char, f32) -> *mut c_void =
            unsafe { std::mem::transmute(class_getMethodImplementation(cls, intern_sel("setLodMinClamp:"))) };
        let get_min_fn: extern "C" fn(*mut c_void, *const c_char) -> f32 =
            unsafe { std::mem::transmute(class_getMethodImplementation(cls, intern_sel("lodMinClamp"))) };
        let set_max_fn: extern "C" fn(*mut c_void, *const c_char, f32) -> *mut c_void =
            unsafe { std::mem::transmute(class_getMethodImplementation(cls, intern_sel("setLodMaxClamp:"))) };
        let get_max_fn: extern "C" fn(*mut c_void, *const c_char) -> f32 =
            unsafe { std::mem::transmute(class_getMethodImplementation(cls, intern_sel("lodMaxClamp"))) };

        set_min_fn(sd, intern_sel("setLodMinClamp:"), 1.25f32);
        set_max_fn(sd, intern_sel("setLodMaxClamp:"), 7.5f32);
        assert!((get_min_fn(sd, intern_sel("lodMinClamp")) - 1.25).abs() < 1e-6);
        assert!((get_max_fn(sd, intern_sel("lodMaxClamp")) - 7.5).abs() < 1e-6);

        // Copy & create live Vulkan sampler on RTX 2000 Ada (normalized + unnormalized)
        let sd_copy = objc_msgSend(sd, intern_sel("copyWithZone:"), 0, 0, 0, 0);
        assert!(!sd_copy.is_null());
        assert!((get_max_fn(sd_copy, intern_sel("lodMaxClamp")) - 7.5).abs() < 1e-6);

        let samp1 = objc_msgSend(dev, intern_sel("newSamplerStateWithDescriptor:"), sd as usize, 0, 0, 0);
        assert!(!samp1.is_null());

        objc_msgSend(sd_copy, intern_sel("setNormalizedCoordinates:"), 0, 0, 0, 0);
        let samp2 = objc_msgSend(dev, intern_sel("newSamplerStateWithDescriptor:"), sd_copy as usize, 0, 0, 0);
        assert!(!samp2.is_null());
    }

    #[test]
    fn tint_dawn_spotify_msl_shaders_compile_to_valid_vk_pipelines() {
        let vk = default_metal_device().vulkan.as_ref().expect("RTX 2000 Ada Vulkan context");

        // 1. Representative Tint/Dawn MSL vertex + fragment shader covering designated struct initializers,
        //    empty `{}`, `array<int8_t, 8>` std430 padding, runtime-sized `array<T, 1>` SSBOs,
        //    module-vars pointer/resource structs, `(*ptr).field`, `float4x4`, `volatile constexpr constant`,
        //    `switch` with `return`, `bias(-0.475f)` sampling, and `[[user(locn0)]] [[center_no_perspective]]`.
        let tint_vs = r#"
            #pragma METAL fp math_mode(relaxed)
            #include <metal_stdlib>
            using namespace metal;
            struct tint_item {
              /* 0x0000 */ float4 tint_color;
              /* 0x0010 */ float4x4 tint_mat;
              /* 0x0050 */ float2 tint_scale;
              /* 0x0058 */ array<int8_t, 8> tint_pad;
            };
            struct tint_ssbo {
              /* 0x0000 */ array<tint_item, 1> items;
            };
            struct tint_sizes {
              /* 0x0000 */ array<uint, 1> sizes;
            };
            struct tint_mod_vars {
              const device tint_ssbo* ssbo;
              thread uint* cur_idx;
              const device array<uint, 1>* raw_u32;
              const constant tint_sizes* sizes;
            };
            struct tint_vout {
              float4 pos [[position]];
              float4 col [[user(locn0)]] [[center_no_perspective]];
              float2 uv [[user(locn1)]];
            };
            struct tint_work {
              float2 p;
              float4 c;
            };
            void fill_work(thread tint_work* const out_w, uint vid, tint_mod_vars vars) {
              uint idx = (*vars.raw_u32)[(*vars.cur_idx)];
              float4x4 m = (*vars.ssbo).items[idx].tint_mat * (1.0f / 1.0f);
              float2 pts[3] = { float2(-1.0f, -1.0f), float2(3.0f, -1.0f), float2(-1.0f, 3.0f) };
              float4 t = m * float4(pts[vid % 3u], 0.0f, 1.0f);
              (*out_w).p = t.xy * (*vars.ssbo).items[idx].tint_scale;
              (*out_w).c = (*vars.ssbo).items[idx].tint_color;
            }
            vertex tint_vout dawn_entry_point(
              uint vid [[vertex_id]],
              uint iid [[instance_id]],
              const device tint_ssbo* v_80 [[buffer(1)]],
              const device array<uint, 1>* v_81 [[buffer(2)]],
              const constant tint_sizes* v_82 [[buffer(30)]]
            ) {
              uint v_83 = 0u;
              tint_mod_vars const v_84 = tint_mod_vars{.ssbo=v_80, .cur_idx=(&v_83), .raw_u32=v_81, .sizes=v_82};
              (*v_84.cur_idx) = iid;
              tint_work w = {};
              fill_work((&w), vid, v_84);
              return tint_vout{.pos=float4(w.p, 0.0f, 1.0f), .col=w.c, .uv=float2(0.5f, 0.5f)};
            }
        "#;

        let tint_fs = r#"
            #pragma METAL fp math_mode(relaxed)
            #include <metal_stdlib>
            using namespace metal;
            volatile constexpr constant uint tint_volatile_zero = 0u;
            struct tint_fs_vars {
              sampler s0;
              texture2d<float, access::sample> t0;
            };
            struct tint_fin {
              float4 col [[user(locn0)]] [[center_no_perspective]];
              float2 uv [[user(locn1)]];
            };
            struct tint_fout {
              float4 color [[color(0)]];
            };
            float4 sample_helper(float2 uv, int mode, texture2d<float, access::sample> tex, sampler samp) {
              switch (mode) {
                case 1: {
                  float4 s = tex.sample(samp, uv, bias(-0.475f));
                  if ((tint_volatile_zero == 0u)) {
                    return s;
                  }
                  break;
                }
                default: {
                  break;
                }
              }
              return 0.0f;
            }
            fragment tint_fout dawn_entry_point(
              tint_fin in [[stage_in]],
              sampler v_30 [[sampler(0)]],
              texture2d<float, access::sample> v_31 [[texture(0)]]
            ) {
              tint_fs_vars const vars = tint_fs_vars{.s0=v_30, .t0=v_31};
              float4 t = sample_helper(in.uv, 1, vars.t0, vars.s0);
              return tint_fout{.color=select(in.col, t, bool4(false))};
            }
        "#;

        let vs_c = compile_msl_entry(tint_vs, Some("dawn_entry_point"), &[])
            .expect("Tint VS dawn_entry_point must compile");
        let fs_c = compile_msl_entry(tint_fs, Some("dawn_entry_point"), &[])
            .expect("Tint FS dawn_entry_point must compile");

        let spec = vk_exec::GraphicsPipelineSpec {
            vs_spirv: vs_c.spirv.clone(),
            fs_spirv: Some(fs_c.spirv.clone()),
            color_attachments: vec![vk_exec::ColorAttachmentBlendSpec::default()],
            depth_vk_format: 0,
            stencil_vk_format: 0,
            sample_count: 1,
            rasterization_enabled: true,
            alpha_to_coverage: false,
            alpha_to_one: false,
            vertex_bindings: Vec::new(),
            vertex_attrs: Vec::new(),
            topology: 3,
        };
        let pso = vk.create_graphics_pipeline(&spec).expect("Tint VkGraphicsPipeline creation");
        vk.destroy_pipeline(pso);

        // 2. Live end-to-end execution through Metal ObjC API -> 4x MSAA -> resolveTexture (IOSurface)
        //    verifying exact std430 stride (array<int8_t, 8> = 8B -> item stride = 96B) and setVertexBufferOffset!
        let dev = objc_metal::objc_system_default_metal_device();
        let queue = objc_msgSend(dev, intern_sel("newCommandQueue"), 0, 0, 0, 0);

        let vs_lib = objc_msgSend(
            dev,
            intern_sel("newLibraryWithSource:options:error:"),
            nsstring_from_str(tint_vs) as usize,
            0,
            0,
            0,
        );
        let fs_lib = objc_msgSend(
            dev,
            intern_sel("newLibraryWithSource:options:error:"),
            nsstring_from_str(tint_fs) as usize,
            0,
            0,
            0,
        );
        let vs_fn = objc_msgSend(
            vs_lib,
            intern_sel("newFunctionWithName:"),
            nsstring_from_str("dawn_entry_point") as usize,
            0,
            0,
            0,
        );
        let fs_fn = objc_msgSend(
            fs_lib,
            intern_sel("newFunctionWithName:"),
            nsstring_from_str("dawn_entry_point") as usize,
            0,
            0,
            0,
        );
        let rpd_cls = objc_getClass(b"MTLRenderPipelineDescriptor\0".as_ptr() as *const c_char);
        let rpd = objc_alloc_init(rpd_cls);
        objc_msgSend(rpd, intern_sel("setVertexFunction:"), vs_fn as usize, 0, 0, 0);
        objc_msgSend(rpd, intern_sel("setFragmentFunction:"), fs_fn as usize, 0, 0, 0);
        objc_msgSend(rpd, intern_sel("setRasterSampleCount:"), 4, 0, 0, 0);
        let pcas = objc_msgSend(rpd, intern_sel("colorAttachments"), 0, 0, 0, 0);
        let pca0 = objc_msgSend(pcas, intern_sel("objectAtIndexedSubscript:"), 0, 0, 0, 0);
        objc_msgSend(pca0, intern_sel("setPixelFormat:"), 80, 0, 0, 0); // BGRA8Unorm
        let pso_obj = objc_msgSend(
            dev,
            intern_sel("newRenderPipelineStateWithDescriptor:error:"),
            rpd as usize,
            0,
            0,
            0,
        );
        assert!(!pso_obj.is_null());

        // Populate buffer(1) with 2 tint_item structs (stride = 96B each): item[0] black, item[1] bright teal!
        #[repr(C)]
        #[derive(Clone, Copy)]
        struct TintItem {
            color: [f32; 4],
            mat: [f32; 16],
            scale: [f32; 2],
            pad: [u8; 8],
        }
        assert_eq!(std::mem::size_of::<TintItem>(), 96);
        let items = [
            TintItem {
                color: [0.0, 0.0, 0.0, 1.0],
                mat: [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0],
                scale: [1.0, 1.0],
                pad: [0; 8],
            },
            TintItem {
                color: [0.125, 0.875, 0.5, 1.0],
                mat: [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0],
                scale: [1.0, 1.0],
                pad: [0; 8],
            },
        ];
        let buf1 = objc_msgSend(
            dev,
            intern_sel("newBufferWithBytes:length:options:"),
            items.as_ptr() as usize,
            std::mem::size_of_val(&items),
            0,
            0,
        );
        // buffer(2): 64-byte aligned dynamic offset test -> offset 64 holds u32 index = 1!
        let mut raw_u32 = [0u32; 32];
        raw_u32[16] = 1u32; // byte offset 64 -> selects items[1]!
        let buf2 = objc_msgSend(
            dev,
            intern_sel("newBufferWithBytes:length:options:"),
            raw_u32.as_ptr() as usize,
            std::mem::size_of_val(&raw_u32),
            0,
            0,
        );
        let sizes = [192u32, 128u32, 0u32, 0u32];
        let buf30 = objc_msgSend(
            dev,
            intern_sel("newBufferWithBytes:length:options:"),
            sizes.as_ptr() as usize,
            std::mem::size_of_val(&sizes),
            0,
            0,
        );

        // Create 4x MSAA render target + IOSurface-backed resolveTexture (32x32 BGRA)
        let td_cls = objc_getClass(b"MTLTextureDescriptor\0".as_ptr() as *const c_char);
        let msaa_td = objc_msgSend(
            td_cls as *mut c_void,
            intern_sel("texture2DDescriptorWithPixelFormat:width:height:mipmapped:"),
            80,
            32,
            32,
            0,
        );
        objc_msgSend(msaa_td, intern_sel("setTextureType:"), 4, 0, 0, 0); // TextureType2DMultisample
        objc_msgSend(msaa_td, intern_sel("setSampleCount:"), 4, 0, 0, 0);
        objc_msgSend(msaa_td, intern_sel("setUsage:"), 0x04, 0, 0, 0);
        let msaa_tex = objc_msgSend(dev, intern_sel("newTextureWithDescriptor:"), msaa_td as usize, 0, 0, 0);

        let props_keys: [*const c_void; 4] = [
            nsstring_from_str("IOSurfaceWidth") as *const c_void,
            nsstring_from_str("IOSurfaceHeight") as *const c_void,
            nsstring_from_str("IOSurfaceBytesPerElement") as *const c_void,
            nsstring_from_str("IOSurfacePixelFormat") as *const c_void,
        ];
        let w_val: i32 = 32;
        let h_val: i32 = 32;
        let bpe_val: i32 = 4;
        let fmt_val: i32 = 0x4247_5241; // 'BGRA'
        let w_num = obuntu_abi_darwin::cf::cf_number_create(std::ptr::null(), 3, (&w_val as *const i32).cast());
        let h_num = obuntu_abi_darwin::cf::cf_number_create(std::ptr::null(), 3, (&h_val as *const i32).cast());
        let bpe_num = obuntu_abi_darwin::cf::cf_number_create(std::ptr::null(), 3, (&bpe_val as *const i32).cast());
        let fmt_num = obuntu_abi_darwin::cf::cf_number_create(std::ptr::null(), 3, (&fmt_val as *const i32).cast());
        let props_vals: [*const c_void; 4] = [w_num, h_num, bpe_num, fmt_num];
        let props = obuntu_abi_darwin::cf::cf_dict_create(
            std::ptr::null(),
            props_keys.as_ptr(),
            props_vals.as_ptr(),
            4,
            std::ptr::null(),
            std::ptr::null(),
        );
        let surf = video::iosurface_create(props);
        assert!(!surf.is_null());

        let res_td = objc_msgSend(
            td_cls as *mut c_void,
            intern_sel("texture2DDescriptorWithPixelFormat:width:height:mipmapped:"),
            80,
            32,
            32,
            0,
        );
        objc_msgSend(res_td, intern_sel("setUsage:"), 0x05, 0, 0, 0);
        let res_tex = objc_msgSend(
            dev,
            intern_sel("newTextureWithDescriptor:iosurface:plane:"),
            res_td as usize,
            surf as usize,
            0,
            0,
        );
        assert!(!res_tex.is_null());

        let pass_cls = objc_getClass(b"MTLRenderPassDescriptor\0".as_ptr() as *const c_char);
        let pass_desc = objc_alloc_init(pass_cls);
        let cas = objc_msgSend(pass_desc, intern_sel("colorAttachments"), 0, 0, 0, 0);
        let ca0 = objc_msgSend(cas, intern_sel("objectAtIndexedSubscript:"), 0, 0, 0, 0);
        objc_msgSend(ca0, intern_sel("setTexture:"), msaa_tex as usize, 0, 0, 0);
        objc_msgSend(ca0, intern_sel("setResolveTexture:"), res_tex as usize, 0, 0, 0);
        objc_msgSend(ca0, intern_sel("setLoadAction:"), 2, 0, 0, 0); // Clear
        objc_msgSend(ca0, intern_sel("setStoreAction:"), 2, 0, 0, 0); // MultisampleResolve

        let cb = objc_msgSend(queue, intern_sel("commandBuffer"), 0, 0, 0, 0);
        let enc = objc_msgSend(cb, intern_sel("renderCommandEncoderWithDescriptor:"), pass_desc as usize, 0, 0, 0);
        objc_msgSend(enc, intern_sel("setRenderPipelineState:"), pso_obj as usize, 0, 0, 0);
        objc_msgSend(enc, intern_sel("setVertexBuffer:offset:atIndex:"), buf1 as usize, 0, 1, 0);
        objc_msgSend(enc, intern_sel("setVertexBuffer:offset:atIndex:"), buf2 as usize, 0, 2, 0);
        objc_msgSend(enc, intern_sel("setVertexBufferOffset:atIndex:"), 64, 2, 0, 0);
        objc_msgSend(enc, intern_sel("setVertexBuffer:offset:atIndex:"), buf30 as usize, 0, 30, 0);
        objc_msgSend(enc, intern_sel("drawPrimitives:vertexStart:vertexCount:"), 3, 0, 3, 0);
        objc_msgSend(enc, intern_sel("endEncoding"), 0, 0, 0, 0);
        objc_msgSend(cb, intern_sel("commit"), 0, 0, 0, 0);

        // Read back IOSurface BGRA pixels at center (16, 16) -> expected (R≈32, G≈223, B≈128, A=255) in BGRA order!
        video::iosurface_lock(surf, 1, std::ptr::null_mut());
        let base = video::iosurface_get_base_address(surf) as *const u8;
        let bpr = video::iosurface_get_bytes_per_row(surf);
        let px = unsafe { std::slice::from_raw_parts(base.add(16 * bpr + 16 * 4), 4) };
        assert!(
            (px[0] as i32 - 128).abs() <= 4
                && (px[1] as i32 - 223).abs() <= 4
                && (px[2] as i32 - 32).abs() <= 4
                && px[3] >= 250,
            "expected BGRA≈(128, 223, 32, 255) resolved from 4x MSAA Tint shader into IOSurface, got {:?}",
            px
        );
        video::iosurface_unlock(surf, 1, std::ptr::null_mut());

        // 3. Compile ALL 5 real dumped Spotify Tint/Dawn shaders from /tmp/obuntu-aot-diag/spot_msl/ if present,
        //    and build real VkGraphicsPipelines for VS+FS pairs on RTX 2000 Ada!
        let mut compiled_spot: Vec<Option<msl_spirv::CompiledShader>> = Vec::new();
        for i in 0..5 {
            let p = format!("/tmp/obuntu-aot-diag/spot_msl/shader_{i}.metal");
            if let Ok(src) = std::fs::read_to_string(&p) {
                let shs = compile_msl_library(&src, &[])
                    .unwrap_or_else(|e| panic!("real Spotify Tint shader {p} failed to compile: {e}"));
                assert!(!shs.is_empty(), "{p} must yield at least 1 shader");
                for s in &shs {
                    let sm = vk
                        .create_shader_module(&s.spirv)
                        .unwrap_or_else(|e| panic!("vkCreateShaderModule failed for {p} ({}): {e}", s.name));
                    vk.destroy_shader_module(sm);
                }
                compiled_spot.push(Some(shs[0].clone()));
            } else {
                compiled_spot.push(None);
            }
        }
        for (vs_idx, fs_idx) in [(0usize, 1usize), (2, 3), (4, 3)] {
            if let (Some(vs_s), Some(fs_s)) = (
                compiled_spot.get(vs_idx).and_then(|o| o.as_ref()),
                compiled_spot.get(fs_idx).and_then(|o| o.as_ref()),
            ) {
                let pspec = vk_exec::GraphicsPipelineSpec {
                    vs_spirv: vs_s.spirv.clone(),
                    fs_spirv: Some(fs_s.spirv.clone()),
                    color_attachments: vec![vk_exec::ColorAttachmentBlendSpec::default()],
                    depth_vk_format: 0,
                    stencil_vk_format: 0,
                    sample_count: 1,
                    rasterization_enabled: true,
                    alpha_to_coverage: false,
                    alpha_to_one: false,
                    vertex_bindings: Vec::new(),
                    vertex_attrs: Vec::new(),
                    topology: 3,
                };
                let pipe = vk
                    .create_graphics_pipeline(&pspec)
                    .unwrap_or_else(|e| panic!("Spotify Tint VkGraphicsPipeline ({vs_idx}+{fs_idx}) failed: {e}"));
                vk.destroy_pipeline(pipe);
            }
        }
    }

    #[test]
    fn msl_ldexp_scalar_and_vector_compile_to_valid_vk_shader_module() {
        let vk = default_metal_device().vulkan.as_ref().expect("RTX 2000 Ada Vulkan context");
        let msl = r#"
            #include <metal_stdlib>
            using namespace metal;
            struct VOut {
                float4 pos [[position]];
                float4 col [[user(locn0)]];
            };
            vertex VOut dawn_entry_point(uint vid [[vertex_id]]) {
                float s = ldexp(0.5f, 3);
                float su = ldexp(0.25f, 2u);
                float2 v2 = ldexp(float2(0.5f, 0.25f), int2(1, 2));
                float4 v4 = ldexp(float4(0.125f, 0.25f, 0.5f, 1.0f), uint4(1u, 2u, 1u, 0u));
                float4 v4s = ldexp(float4(0.5f), -1);
                return VOut{
                    .pos = float4(v2, s * 0.0f, 1.0f),
                    .col = v4 + v4s + float4(su)
                };
            }
            fragment float4 fs_ldexp(VOut in [[stage_in]]) {
                return ldexp(in.col, int4(0, 0, 0, 0));
            }
        "#;
        let compiled = compile_msl_library(msl, &[]).expect("MSL ldexp scalar/vector must compile");
        assert_eq!(compiled.len(), 2);
        let spec = vk_exec::GraphicsPipelineSpec {
            vs_spirv: compiled[0].spirv.clone(),
            fs_spirv: Some(compiled[1].spirv.clone()),
            color_attachments: vec![vk_exec::ColorAttachmentBlendSpec::default()],
            depth_vk_format: 0,
            stencil_vk_format: 0,
            sample_count: 1,
            rasterization_enabled: true,
            alpha_to_coverage: false,
            alpha_to_one: false,
            vertex_bindings: Vec::new(),
            vertex_attrs: Vec::new(),
            topology: 3,
        };
        let pso = vk.create_graphics_pipeline(&spec).expect("ldexp VkGraphicsPipeline creation");
        vk.destroy_pipeline(pso);
    }

    #[test]
    fn iosurface_memfd_mach_port_zero_copy_shared_memory_works() {
        obuntu_abi_foundation::init_foundation_classes();
        let props_keys: [*const c_void; 4] = [
            nsstring_from_str("IOSurfaceWidth") as *const c_void,
            nsstring_from_str("IOSurfaceHeight") as *const c_void,
            nsstring_from_str("IOSurfaceBytesPerElement") as *const c_void,
            nsstring_from_str("IOSurfacePixelFormat") as *const c_void,
        ];
        let w_val: i32 = 64;
        let h_val: i32 = 32;
        let bpe_val: i32 = 4;
        let fmt_val: i32 = 0x4247_5241; // 'BGRA'
        let w_num = obuntu_abi_darwin::cf::cf_number_create(std::ptr::null(), 3, (&w_val as *const i32).cast());
        let h_num = obuntu_abi_darwin::cf::cf_number_create(std::ptr::null(), 3, (&h_val as *const i32).cast());
        let bpe_num = obuntu_abi_darwin::cf::cf_number_create(std::ptr::null(), 3, (&bpe_val as *const i32).cast());
        let fmt_num = obuntu_abi_darwin::cf::cf_number_create(std::ptr::null(), 3, (&fmt_val as *const i32).cast());
        let props_vals: [*const c_void; 4] = [w_num, h_num, bpe_num, fmt_num];
        let props = obuntu_abi_darwin::cf::cf_dict_create(
            std::ptr::null(),
            props_keys.as_ptr(),
            props_vals.as_ptr(),
            4,
            std::ptr::null(),
            std::ptr::null(),
        );

        let surf1 = iosurface_create(props);
        assert!(!surf1.is_null());
        let h1 = unsafe { &*(surf1 as *const IoSurfaceHandle) };
        assert_eq!(h1.magic, IOSURFACE_HANDLE_MAGIC);
        assert!(h1.fd >= 0, "IOSurface must be backed by a real Linux memfd");
        assert_eq!(iosurface_get_width(surf1), 64);
        assert_eq!(iosurface_get_height(surf1), 32);
        assert_eq!(iosurface_get_bytes_per_element(surf1), 4);
        assert_eq!(iosurface_get_bytes_per_row(surf1), 256);
        assert_eq!(iosurface_get_pixel_format(surf1), 0x4247_5241);
        assert_eq!(iosurface_get_alloc_size(surf1), 64 * 32 * 4);
        assert_eq!(iosurface_get_plane_count(surf1), 0);
        assert_eq!(iosurface_get_width_of_plane(surf1, 0), 64);
        assert_eq!(iosurface_get_height_of_plane(surf1, 0), 32);
        assert_eq!(iosurface_get_bytes_per_row_of_plane(surf1, 0), 256);
        assert_eq!(iosurface_get_bytes_per_element_of_plane(surf1, 0), 4);
        assert_eq!(iosurface_get_base_address_of_plane(surf1, 0), iosurface_get_base_address(surf1));
        assert_ne!(iosurface_get_id(surf1), 0);

        // Write initial pattern into surf1
        let base1 = iosurface_get_base_address(surf1) as *mut u8;
        assert!(!base1.is_null());
        unsafe {
            std::slice::from_raw_parts_mut(base1, 8).copy_from_slice(&[0x11, 0x22, 0x33, 0xFF, 0x44, 0x55, 0x66, 0xFF]);
        }

        // Export via Mach port & look up in a separate shared mapping
        let port = iosurface_create_mach_port(surf1);
        assert_ne!(port, 0, "IOSurfaceCreateMachPort must return a valid Mach port");
        let surf2 = iosurface_lookup_from_mach_port(port);
        assert!(!surf2.is_null(), "IOSurfaceLookupFromMachPort must map the shared memfd");
        assert_ne!(surf1, surf2);
        assert_eq!(iosurface_get_id(surf2), iosurface_get_id(surf1));
        assert_eq!(iosurface_get_width(surf2), 64);
        assert_eq!(iosurface_get_height(surf2), 32);
        assert_eq!(iosurface_get_bytes_per_row(surf2), 256);
        assert_eq!(iosurface_get_pixel_format(surf2), 0x4247_5241);

        // Verify initial pixels are visible in surf2
        let base2 = iosurface_get_base_address(surf2) as *const u8;
        assert!(!base2.is_null());
        assert_ne!(base1 as usize, base2 as usize, "each handle gets its own MAP_SHARED virtual mapping");
        let got1 = unsafe { std::slice::from_raw_parts(base2, 8) };
        assert_eq!(got1, &[0x11, 0x22, 0x33, 0xFF, 0x44, 0x55, 0x66, 0xFF]);

        // Verify live zero-copy shared memory: writing to surf1 is immediately visible in surf2!
        unsafe {
            std::slice::from_raw_parts_mut(base1.add(256), 4).copy_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF]);
            assert_eq!(std::slice::from_raw_parts(base2.add(256), 4), &[0xDE, 0xAD, 0xBE, 0xEF]);
        }

        // Drop surf1 first and confirm surf2 remains valid & readable on its own fd/mapping!
        drop(unsafe { Box::from_raw(surf1 as *mut IoSurfaceHandle) });
        unsafe {
            assert_eq!(std::slice::from_raw_parts(base2.add(256), 4), &[0xDE, 0xAD, 0xBE, 0xEF]);
        }
        drop(unsafe { Box::from_raw(surf2 as *mut IoSurfaceHandle) });
    }
}
