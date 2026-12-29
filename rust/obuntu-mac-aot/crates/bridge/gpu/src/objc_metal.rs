//! Objective-C Metal (`MTL*`) & MetalKit (`MTKView`) class registration backed by Vulkan 1.3.

use crate::fmt::mtl_compare_func;
use crate::metal::{default_metal_device, MetalDeviceHandle};
use crate::metallib::{parse_metallib, ShaderStage};
use crate::msl_spirv::{compile_msl_entry_with_named_consts, compile_msl_library};
use crate::objc_encoders::{
    mtl_layer_next_drawable, mtl_layer_pixel_format, mtl_layer_set_drawable_size,
    mtl_layer_set_pixel_format, register_blit_encoder_methods, register_command_buffer_methods,
    register_compute_encoder_methods, register_drawable_methods, register_render_encoder_methods,
    register_texture_methods,
};
use crate::objc_state::*;
use crate::vk_exec::DepthStencilExec;
use obuntu_abi_darwin::sync::{dispatch_data_create_map, dispatch_data_get_size, dispatch_release};
use obuntu_abi_foundation::strings::nsstring_from_str;
use obuntu_abi_objc::blocks::block_copy;
use obuntu_abi_objc::runtime::{
    class_addMethod, class_replaceMethod, is_objc_instance, objc_alloc_init,
    objc_allocateClassPair, objc_getClass, objc_msgSend, objc_registerClassPair, object_getClass,
    ObjcClass,
};
use crate::objc_own::lent;
use obuntu_abi_objc::selector::intern_sel;
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CString};
use std::sync::OnceLock;

struct MtlStringGlobals {
    counter_set_timestamp: usize,
    counter_timestamp: usize,
    device_removal_requested: usize,
    device_was_removed: usize,
}

static MTL_STRING_GLOBALS: OnceLock<MtlStringGlobals> = OnceLock::new();

fn mtl_string_globals() -> &'static MtlStringGlobals {
    MTL_STRING_GLOBALS.get_or_init(|| {
        obuntu_abi_foundation::init_foundation_classes();
        MtlStringGlobals {
            counter_set_timestamp: nsstring_from_str("timestamp") as usize,
            counter_timestamp: nsstring_from_str("timestamp") as usize,
            device_removal_requested: nsstring_from_str("MTLDeviceRemovalRequestedNotification") as usize,
            device_was_removed: nsstring_from_str("MTLDeviceWasRemovedNotification") as usize,
        }
    })
}

const METAL_OBJC_CLASSES: &[&str] = &[
    "ObuntuMTLDevice",
    "ObuntuMTLDeviceObserver",
    "ObuntuMTLCommandQueue",
    "ObuntuMTLCommandBuffer",
    "ObuntuMTLRenderCommandEncoder",
    "ObuntuMTLBlitCommandEncoder",
    "ObuntuMTLComputeCommandEncoder",
    "ObuntuMTLBuffer",
    "ObuntuMTLTexture",
    "ObuntuMTLLibrary",
    "ObuntuMTLFunction",
    "ObuntuMTLRenderPipelineState",
    "ObuntuMTLComputePipelineState",
    "ObuntuMTLDepthStencilState",
    "ObuntuMTLSamplerState",
    "ObuntuMTLSharedEvent",
    "ObuntuMTLSharedEventHandle",
    "ObuntuMTLBinaryArchive",
    "ObuntuMTLHeap",
    "ObuntuCAMetalDrawable",
    "ObuntuMTLColorAttachmentArray",
    "ObuntuMTLPipelineColorAttachmentArray",
    "ObuntuMTLVertexAttributeArray",
    "ObuntuMTLVertexLayoutArray",
    "MTLRenderPassDescriptor",
    "MTLRenderPassColorAttachmentDescriptor",
    "MTLRenderPassDepthAttachmentDescriptor",
    "MTLRenderPassStencilAttachmentDescriptor",
    "MTLRenderPipelineDescriptor",
    "MTLRenderPipelineColorAttachmentDescriptor",
    "MTLComputePipelineDescriptor",
    "MTLComputePassDescriptor",
    "MTLBlitPassDescriptor",
    "MTLCommandQueueDescriptor",
    "MTLLogStateDescriptor",
    "MTLStageInputOutputDescriptor",
    "MTLDepthStencilDescriptor",
    "MTLStencilDescriptor",
    "MTLSharedEventListener",
    "MTLCompileOptions",
    "MTLCommandBufferDescriptor",
    "MTLTextureDescriptor",
    "MTLSamplerDescriptor",
    "MTLVertexDescriptor",
    "MTLVertexAttributeDescriptor",
    "MTLVertexBufferLayoutDescriptor",
    "MTLArgumentDescriptor",
    "MTLBinaryArchiveDescriptor",
    "MTLCaptureDescriptor",
    "MTLCaptureManager",
    "MTLCounterSampleBufferDescriptor",
    "MTLFunctionConstantValues",
    "MTLIndirectCommandBufferDescriptor",
    "MTLIntersectionFunctionDescriptor",
    "MTLIntersectionFunctionTableDescriptor",
    "MTLLinkedFunctions",
    "MTLMotionKeyframeData",
    "MTLAccelerationStructureBoundingBoxGeometryDescriptor",
    "MTLAccelerationStructureCurveGeometryDescriptor",
    "MTLAccelerationStructureMotionBoundingBoxGeometryDescriptor",
    "MTLAccelerationStructureMotionCurveGeometryDescriptor",
    "MTLAccelerationStructureMotionTriangleGeometryDescriptor",
    "MTLAccelerationStructureTriangleGeometryDescriptor",
    "MTLInstanceAccelerationStructureDescriptor",
    "MTLPrimitiveAccelerationStructureDescriptor",
    "MTKView",
];

static REGISTERED_METAL: OnceLock<Vec<(&'static str, usize, usize)>> = OnceLock::new();
static OBJC_MTL_DEVICE_SINGLETON: OnceLock<usize> = OnceLock::new();
static PREV_CAMETAL_SET_DRAWABLE_SIZE: OnceLock<usize> = OnceLock::new();
static PREV_CAMETAL_SET_PIXEL_FORMAT: OnceLock<usize> = OnceLock::new();

type ObjcImp = extern "C-unwind" fn(*mut c_void, *const c_char, usize, usize, usize, usize) -> *mut c_void;

fn add_m(c: *mut ObjcClass, sel: &str, f: ObjcImp) {
    class_addMethod(c, intern_sel(sel), f as *const c_void, std::ptr::null());
}

fn add_m_raw(c: *mut ObjcClass, sel: &str, imp: *const c_void) {
    class_addMethod(c, intern_sel(sel), imp, std::ptr::null());
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MtlSizeRet {
    pub width: usize,
    pub height: usize,
    pub depth: usize,
}

extern "C-unwind" fn mtl_desc_new(cls: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    lent(objc_alloc_init(cls as *const ObjcClass))
}

extern "C-unwind" fn mtl_noop(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    std::ptr::null_mut()
}

extern "C-unwind" fn mtl_label_get(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let s = metal_store().lock().unwrap().labels.get(&(obj as usize)).cloned().unwrap_or_default();
    if s.is_empty() { std::ptr::null_mut() } else { lent(nsstring_from_str(&s)) }
}

extern "C-unwind" fn mtl_label_set(obj: *mut c_void, _: *const c_char, lbl: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let s = read_nsstring(lbl);
    metal_store().lock().unwrap().labels.insert(obj as usize, s);
    std::ptr::null_mut()
}

// ---- MTLDevice ----

extern "C-unwind" fn mtl_dev_name(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let name = &default_metal_device().name;
    let display = if name.is_empty() { "Apple M2 Pro (Obuntu Vulkan)" } else { name.as_str() };
    lent(nsstring_from_str(display))
}
extern "C-unwind" fn mtl_dev_registry_id(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    0x1000_0001usize as *mut c_void
}
extern "C-unwind" fn mtl_dev_true(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    1usize as *mut c_void
}
extern "C-unwind" fn mtl_dev_false(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    std::ptr::null_mut()
}
/// `MTLArgumentBuffersTier2`, which is 1 (tier 1 is 0).
extern "C-unwind" fn mtl_dev_tier_2(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    1usize as *mut c_void
}
/// `MTLReadWriteTextureTier2`: every read-write format.
extern "C-unwind" fn mtl_dev_read_write_tier(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    2usize as *mut c_void
}
/// Whether the GPU shares the computer's memory rather than having its own.
extern "C-unwind" fn mtl_dev_unified(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    usize::from(default_metal_device().vulkan.as_ref().is_some_and(|v| v.info.device_type != "discrete")) as *mut c_void
}
/// A figure from the GPU's limits.
fn device_limit(read: impl Fn(&crate::vulkan::VulkanDeviceInfo) -> u32) -> usize {
    default_metal_device().vulkan.as_ref().map(|v| read(&v.info) as usize).unwrap_or(0)
}
/// `MTLDeviceLocationUnspecified`: Vulkan does not say how a GPU is fitted.
extern "C-unwind" fn mtl_dev_location(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    usize::MAX as *mut c_void
}
extern "C-unwind" fn mtl_dev_supports_family(_: *mut c_void, _: *const c_char, family: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let ok = matches!(
        family,
        1001..=1007 | // MTLGPUFamilyApple1..=7
        2001..=2002 | // MTLGPUFamilyMac1..=2
        3001..=3003 | // MTLGPUFamilyCommon1..=3
        5001          // MTLGPUFamilyMetal3
    );
    usize::from(ok) as *mut c_void
}
extern "C-unwind" fn mtl_dev_supports_feature_set(_: *mut c_void, _: *const c_char, fset: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    // Support macOS GPU family v1/v2 feature sets (10000..=10005) and base feature sets (0..=15).
    let ok = matches!(fset, 0..=15 | 10000..=10005);
    usize::from(ok) as *mut c_void
}
extern "C-unwind" fn mtl_dev_supports_sample_count(_: *mut c_void, _: *const c_char, count: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let ok = matches!(count, 1 | 2 | 4 | 8);
    usize::from(ok) as *mut c_void
}
/// The GPU's own memory (what `recommendedMaxWorkingSetSize` reports on a Mac's GPU).
extern "C-unwind" fn mtl_dev_vram_bytes(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    default_metal_device().vulkan.as_ref().map(|v| v.device_local_bytes()).unwrap_or(0) as usize as *mut c_void
}
extern "C-unwind" fn mtl_dev_barycentric(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    usize::from(default_metal_device().vulkan.as_ref().is_some_and(|v| v.fragment_barycentric)) as *mut c_void
}
extern "C-unwind" fn mtl_dev_max_buf(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    // Metal lengths are multiples of 16; Vulkan's limit is often 2^32 - 1.
    let vram = default_metal_device().vulkan.as_ref().map(|v| v.device_local_bytes()).unwrap_or(0) as usize;
    (device_limit(|i| i.max_storage_buffer).min(vram) & !15) as *mut c_void
}
extern "C-unwind" fn mtl_dev_max_tg_mem(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    device_limit(|i| i.max_shared_memory) as *mut c_void
}
extern "C-unwind" fn mtl_dev_max_threads_per_tg(_: *mut c_void, _: *const c_char) -> MtlSizeRet {
    let [width, height, depth] = std::array::from_fn(|n| device_limit(|i| i.max_group_size[n]));
    MtlSizeRet { width: width as _, height: height as _, depth: depth as _ }
}
extern "C-unwind" fn mtl_dev_cur_alloc_size(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let total: usize = metal_store()
        .lock()
        .unwrap()
        .buffers
        .values()
        .map(|b| b.length)
        .sum();
    total as *mut c_void
}
extern "C-unwind" fn mtl_dev_counter_sets(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let arr_cls = objc_getClass(b"NSArray\0".as_ptr() as *const c_char);
    if !arr_cls.is_null() {
        lent(objc_alloc_init(arr_cls))
    } else {
        std::ptr::null_mut()
    }
}
extern "C-unwind" fn mtl_dev_align(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    256usize as *mut c_void
}

extern "C-unwind" fn mtl_dev_new_queue(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let cls = objc_getClass(b"ObuntuMTLCommandQueue\0".as_ptr() as *const c_char);
    objc_alloc_init(cls)
}

extern "C-unwind" fn mtl_queue_cmd_buf(queue: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let cls = objc_getClass(b"ObuntuMTLCommandBuffer\0".as_ptr() as *const c_char);
    let obj = objc_alloc_init(cls);
    let mut st = metal_store().lock().unwrap();
    st.command_buffers.insert(obj as usize, CommandBufferObjState { queue_obj: queue as usize, ..CommandBufferObjState::default() });
    st.keep(obj as usize, "queue", queue as usize);
    drop(st);
    lent(obj)
}

extern "C-unwind" fn mtl_dev_new_buf(_: *mut c_void, _: *const c_char, length: usize, _opts: usize, _: usize, _: usize) -> *mut c_void {
    let cls = objc_getClass(b"ObuntuMTLBuffer\0".as_ptr() as *const c_char);
    let obj = objc_alloc_init(cls);
    let buf = default_metal_device().new_buffer(length);
    metal_store().lock().unwrap().buffers.insert(obj as usize, buf);
    obj
}

extern "C-unwind" fn mtl_dev_new_buf_bytes(_: *mut c_void, _: *const c_char, bytes: usize, length: usize, _opts: usize, _: usize) -> *mut c_void {
    let cls = objc_getClass(b"ObuntuMTLBuffer\0".as_ptr() as *const c_char);
    let obj = objc_alloc_init(cls);
    let mut buf = default_metal_device().new_buffer(length);
    if bytes != 0 && length > 0 {
        let dst = buf.contents();
        if !dst.is_null() {
            unsafe { std::ptr::copy_nonoverlapping(bytes as *const u8, dst, length); }
        }
    }
    metal_store().lock().unwrap().buffers.insert(obj as usize, buf);
    obj
}

extern "C-unwind" fn mtl_buf_contents(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = metal_store().lock().unwrap();
    if let Some(b) = st.buffers.get_mut(&(obj as usize)) {
        b.contents() as *mut c_void
    } else {
        std::ptr::null_mut()
    }
}

extern "C-unwind" fn mtl_buf_length(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().buffers.get(&(obj as usize)).map(|b| b.length).unwrap_or(0) as *mut c_void
}

extern "C-unwind" fn mtl_dev_new_tex(_: *mut c_void, _: *const c_char, desc_ptr: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let cls = objc_getClass(b"ObuntuMTLTexture\0".as_ptr() as *const c_char);
    let obj = objc_alloc_init(cls);
    let desc = metal_store()
        .lock()
        .unwrap()
        .texture_descs
        .get(&desc_ptr)
        .cloned()
        .unwrap_or_else(|| TextureDescState { width: 1280, height: 720, ..TextureDescState::default() });
    let state = TextureObjState::new(desc);
    metal_store().lock().unwrap().textures.insert(obj as usize, state);
    obj
}

extern "C-unwind" fn mtl_dev_new_tex_iosurface(
    _: *mut c_void,
    _: *const c_char,
    desc_ptr: usize,
    iosurface_ptr: usize,
    plane: usize,
    _: usize,
) -> *mut c_void {
    let cls = objc_getClass(b"ObuntuMTLTexture\0".as_ptr() as *const c_char);
    let obj = objc_alloc_init(cls);
    let surf_info = crate::video::iosurface_info(iosurface_ptr, plane);
    let mut desc = metal_store()
        .lock()
        .unwrap()
        .texture_descs
        .get(&desc_ptr)
        .cloned()
        .unwrap_or_else(|| {
            if let Some((sw, sh, _, _, sfmt)) = surf_info {
                TextureDescState {
                    width: sw,
                    height: sh,
                    pixel_format: crate::video::iosurface_fourcc_to_mtl_format(sfmt),
                    ..TextureDescState::default()
                }
            } else {
                TextureDescState { width: 1280, height: 720, ..TextureDescState::default() }
            }
        });
    if let Some((sw, sh, _, _, sfmt)) = surf_info {
        if desc.width == 0 {
            desc.width = sw;
        }
        if desc.height == 0 {
            desc.height = sh;
        }
        if desc.pixel_format == 0 {
            desc.pixel_format = crate::video::iosurface_fourcc_to_mtl_format(sfmt);
        }
    }
    let state = TextureObjState::new_with_iosurface(desc, iosurface_ptr, plane);
    let vk_handle = state.vk_image.as_ref().map(|i| i.image).unwrap_or(0);
    let synced_gen = crate::video::iosurface_cpu_gen(iosurface_ptr);
    let mut st = metal_store().lock().unwrap();
    if vk_handle != 0 && iosurface_ptr >= 0x1000 {
        st.vk_image_to_iosurface.insert(vk_handle, (iosurface_ptr, plane));
        st.vk_image_synced_gen.insert(vk_handle, synced_gen);
    }
    st.keep(obj as usize, "surface", iosurface_ptr);
    st.textures.insert(obj as usize, state);
    obj
}

/// Fails a Metal call that takes an `NSError **`: sets the error, logs it, and returns nil.
fn metal_error(err_out: usize, domain: &str, code: isize, message: &str) -> *mut c_void {
    eprintln!("[obuntu-mac-aot] Metal: {message}");
    if err_out >= 0x1000 {
        let e = obuntu_abi_foundation::extras::nserror_new(domain, code, message);
        unsafe { *(err_out as *mut *mut c_void) = obuntu_abi_objc::dispatch::objc_autorelease(e) };
    }
    std::ptr::null_mut()
}

fn library_error(err_out: usize, code: isize, message: &str) -> *mut c_void {
    metal_error(err_out, "MTLLibraryErrorDomain", code, message)
}

/// Pipelines that cannot be made: `AGXMetal` errors are domain-specific, so this uses the
/// code apps see for a shader the driver rejects.
fn pipeline_error(err_out: usize, message: &str) -> *mut c_void {
    metal_error(err_out, "CompilerError", 1, message)
}

/// The library an app's `default.metallib` holds, or nil if it has none.
extern "C-unwind" fn mtl_dev_new_default_lib(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let bundle = objc_msgSend(objc_getClass(c"NSBundle".as_ptr()) as *mut c_void, intern_sel("mainBundle"), 0, 0, 0, 0);
    default_library_of(bundle, 0)
}

fn default_library_of(bundle: *mut c_void, err_out: usize) -> *mut c_void {
    let (name, ext) = (nsstring_from_str("default"), nsstring_from_str("metallib"));
    let path = if bundle.is_null() {
        std::ptr::null_mut()
    } else {
        objc_msgSend(bundle, intern_sel("pathForResource:ofType:"), name as usize, ext as usize, 0, 0)
    };
    if path.is_null() {
        // MTLLibraryErrorFileNotFound
        return library_error(err_out, 6, "the bundle has no default.metallib");
    }
    mtl_dev_new_lib_file(std::ptr::null_mut(), std::ptr::null(), path as usize, err_out, 0, 0)
}

extern "C-unwind" fn mtl_dev_new_default_lib_bundle(_: *mut c_void, _: *const c_char, bundle: usize, err_out: usize, _: usize, _: usize) -> *mut c_void {
    if err_out >= 0x1000 {
        unsafe { *(err_out as *mut usize) = 0; }
    }
    default_library_of(bundle as *mut c_void, err_out)
}

extern "C-unwind" fn mtl_dev_new_lib_source(_: *mut c_void, _: *const c_char, src_ptr: usize, opts_ptr: usize, err_out: usize, _: usize) -> *mut c_void {
    if err_out != 0 {
        unsafe { *(err_out as *mut usize) = 0; }
    }
    let source = read_nsstring(src_ptr);
    let macros = metal_store()
        .lock()
        .unwrap()
        .compile_options
        .get(&opts_ptr)
        .map(|o| o.macros.clone())
        .unwrap_or_default();

    // Tracing: every library's source, to compare with what the GPU then does.
    if let Ok(dir) = std::env::var("OBUNTU_MAC_DUMP_ALL_MSL") {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(format!("{dir}/lib_{n:04}.metal"), format!("// macros: {macros:?}\n{source}"));
    }
    let mut compiled = HashMap::new();
    let cache = &default_metal_device().shader_cache;
    match compile_msl_library(&source, &macros) {
        Ok(shaders) => {
            if std::env::var_os("OBUNTU_MAC_TRACE_METAL").is_some() {
                eprintln!("[metal-msl] OK {} shaders (len={}B)", shaders.len(), source.len());
            }
            for mut sh in shaders {
                let key = format!("{}::{}::{:?}", sh.name, source, macros);
                if let Ok((cached_spv, _hit)) = cache.get_or_compile_entry(&key, || Ok(sh.spirv.clone())) {
                    sh.spirv = cached_spv;
                }
                compiled.insert(sh.name.clone(), sh);
            }
        }
        Err(e) => {
            if let Ok(dir) = std::env::var("OBUNTU_MAC_DUMP_MSL") {
                static DUMP_IDX: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
                let n = DUMP_IDX.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if n < 200 {
                    let _ = std::fs::create_dir_all(&dir);
                    let _ = std::fs::write(format!("{dir}/shader_{n}.metal"), &source);
                }
            }
            if std::env::var_os("OBUNTU_MAC_TRACE_METAL").is_some() {
                let preview: String = source.chars().take(120).collect();
                eprintln!("[metal-msl] ERR ({}B): {e} | src={:?}", source.len(), preview);
            }
            // MTLLibraryErrorCompileFailure
            return library_error(err_out, 3, &format!("program_source: error: {e}"));
        }
    }

    let cls = objc_getClass(b"ObuntuMTLLibrary\0".as_ptr() as *const c_char);
    let obj = objc_alloc_init(cls);
    metal_store().lock().unwrap().libraries.insert(
        obj as usize,
        LibraryObjState {
            source,
            macros,
            compiled,
            metallib_funcs: HashMap::new(),
            label: String::new(),
        },
    );
    obj
}

extern "C-unwind" fn mtl_dev_new_lib_data(_: *mut c_void, _: *const c_char, data_ptr: usize, err_out: usize, _: usize, _: usize) -> *mut c_void {
    if err_out >= 0x1000 {
        unsafe { *(err_out as *mut usize) = 0; }
    }
    let mut metallib_funcs = HashMap::new();
    let mut raw_len = 0usize;
    if data_ptr >= 0x1000 {
        // 1. Handle dispatch_data_t (ANGLE / Chromium / Dawn precompiled metallibs!)
        let d_size = dispatch_data_get_size(data_ptr as *const c_void);
        if d_size >= 4 {
            let mut buf_ptr: *const c_void = std::ptr::null();
            let mut map_size = 0usize;
            let mapped = dispatch_data_create_map(data_ptr as *mut c_void, &mut buf_ptr, &mut map_size);
            if !buf_ptr.is_null() && map_size >= 4 {
                raw_len = map_size;
                let raw = unsafe { std::slice::from_raw_parts(buf_ptr as *const u8, map_size) };
                for f in parse_metallib(raw) {
                    metallib_funcs.insert(f.name.clone(), f);
                }
            }
            if !mapped.is_null() {
                dispatch_release(mapped);
            }
        } else if is_objc_instance(data_ptr as *const c_void) {
            // 2. Fallback: NSData*
            let len = objc_msgSend(data_ptr as *mut c_void, intern_sel("length"), 0, 0, 0, 0) as usize;
            let bytes_ptr = objc_msgSend(data_ptr as *mut c_void, intern_sel("bytes"), 0, 0, 0, 0) as *const u8;
            if !bytes_ptr.is_null() && len >= 4 {
                raw_len = len;
                let raw = unsafe { std::slice::from_raw_parts(bytes_ptr, len) };
                for f in parse_metallib(raw) {
                    metallib_funcs.insert(f.name.clone(), f);
                }
            }
        }
    }
    if std::env::var_os("OBUNTU_MAC_TRACE_METAL").is_some() {
        eprintln!(
            "[metal-lib-data] data=0x{:x} len={}B parsed_funcs={}",
            data_ptr,
            raw_len,
            metallib_funcs.len()
        );
    }
    let cls = objc_getClass(b"ObuntuMTLLibrary\0".as_ptr() as *const c_char);
    let obj = objc_alloc_init(cls);
    metal_store().lock().unwrap().libraries.insert(
        obj as usize,
        LibraryObjState {
            source: String::new(),
            macros: Vec::new(),
            compiled: HashMap::new(),
            metallib_funcs,
            label: String::new(),
        },
    );
    obj
}

extern "C-unwind" fn mtl_dev_new_lib_file(_: *mut c_void, _: *const c_char, path_ptr: usize, err_out: usize, _: usize, _: usize) -> *mut c_void {
    if err_out >= 0x1000 {
        unsafe { *(err_out as *mut usize) = 0; }
    }
    let mut path = read_nsstring(path_ptr);
    if path.is_empty() && path_ptr >= 0x1000 && is_objc_instance(path_ptr as *const c_void) {
        let p_obj = objc_msgSend(path_ptr as *mut c_void, intern_sel("path"), 0, 0, 0, 0);
        if !p_obj.is_null() {
            path = read_nsstring(p_obj as usize);
        }
    }
    let mut metallib_funcs = HashMap::new();
    match std::fs::read(&path) {
        Ok(raw) => {
            for f in parse_metallib(&raw) {
                metallib_funcs.insert(f.name.clone(), f);
            }
        }
        // MTLLibraryErrorFileNotFound
        Err(e) => return library_error(err_out, 6, &format!("cannot read library {path}: {e}")),
    }
    let cls = objc_getClass(b"ObuntuMTLLibrary\0".as_ptr() as *const c_char);
    let obj = objc_alloc_init(cls);
    metal_store().lock().unwrap().libraries.insert(
        obj as usize,
        LibraryObjState {
            source: String::new(),
            macros: Vec::new(),
            compiled: HashMap::new(),
            metallib_funcs,
            label: path,
        },
    );
    obj
}

extern "C-unwind" fn mtl_lib_new_fn(lib: *mut c_void, _: *const c_char, name_ptr: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    mtl_lib_new_fn_inner(lib, name_ptr, 0, 0)
}

extern "C-unwind" fn mtl_lib_new_fn_err(lib: *mut c_void, _: *const c_char, name_ptr: usize, consts_ptr: usize, err_out: usize, _: usize) -> *mut c_void {
    if err_out >= 0x1000 {
        unsafe { *(err_out as *mut usize) = 0; }
    }
    mtl_lib_new_fn_inner(lib, name_ptr, consts_ptr, err_out)
}

fn mtl_lib_new_fn_inner(lib: *mut c_void, name_ptr: usize, consts_ptr: usize, err_out: usize) -> *mut c_void {
    let fn_name = read_nsstring(name_ptr);
    let (indexed, named, library) = {
        let st = metal_store().lock().unwrap();
        (
            st.func_const_values.get(&consts_ptr).cloned().unwrap_or_default(),
            st.func_const_named.get(&consts_ptr).cloned().unwrap_or_default(),
            st.libraries
                .get(&(lib as usize))
                .map(|l| (l.source.clone(), l.macros.clone(), l.compiled.get(&fn_name).cloned(), l.metallib_funcs.get(&fn_name).cloned())),
        )
    };
    let Some((source, macros, compiled, precompiled)) = library else {
        return library_error(err_out, 5, "not a Metal library");
    };
    let from_shader = |sh: crate::msl_spirv::CompiledShader| FunctionObjState {
        name: sh.name,
        stage: sh.stage,
        spirv: Some(sh.spirv),
        workgroup_size: sh.workgroup_size,
        label: String::new(),
    };
    let fn_state = if let Some(f) = precompiled {
        FunctionObjState { name: f.name, stage: f.stage, spirv: None, workgroup_size: [1, 1, 1], label: String::new() }
    } else if let (true, Some(sh)) = (indexed.is_empty() && named.is_empty(), compiled) {
        from_shader(sh)
    } else {
        // Specialized with constants, or a function that failed when the library was compiled
        // without them.
        let mut sorted: Vec<(u32, u64)> = indexed.iter().map(|(&k, &v)| (k, v)).collect();
        sorted.sort_unstable();
        let mut sorted_named: Vec<(&String, u64)> = named.iter().map(|(k, &v)| (k, v)).collect();
        sorted_named.sort_unstable();
        match compile_msl_entry_with_named_consts(&source, Some(&fn_name), &macros, &indexed, &named) {
            Ok(mut sh) => {
                let key = format!("fc::{fn_name}::{source}::{macros:?}::{sorted:?}::{sorted_named:?}");
                if let Ok((spirv, _)) = default_metal_device().shader_cache.get_or_compile_entry(&key, || Ok(sh.spirv.clone())) {
                    sh.spirv = spirv;
                }
                from_shader(sh)
            }
            // MTLLibraryErrorFunctionNotFound
            Err(e) => return library_error(err_out, 5, &format!("function {fn_name:?}: {e}")),
        }
    };

    let cls = objc_getClass(b"ObuntuMTLFunction\0".as_ptr() as *const c_char);
    let obj = objc_alloc_init(cls);
    metal_store().lock().unwrap().functions.insert(obj as usize, fn_state);
    obj
}

extern "C-unwind" fn mtl_lib_fn_names(lib: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let arr_cls = objc_getClass(b"NSMutableArray\0".as_ptr() as *const c_char);
    let arr = objc_alloc_init(arr_cls);
    let names: Vec<String> = {
        let st = metal_store().lock().unwrap();
        if let Some(l) = st.libraries.get(&(lib as usize)) {
            l.compiled.keys().chain(l.metallib_funcs.keys()).cloned().collect()
        } else {
            Vec::new()
        }
    };
    for n in names {
        let ns = nsstring_from_str(&n);
        objc_msgSend(arr, intern_sel("addObject:"), ns as usize, 0, 0, 0);
        obuntu_abi_objc::dispatch::objc_release(ns);
    }
    lent(arr)
}

extern "C-unwind" fn mtl_fn_name(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let n = metal_store().lock().unwrap().functions.get(&(obj as usize)).map(|f| f.name.clone()).unwrap_or_default();
    lent(nsstring_from_str(&n))
}

extern "C-unwind" fn mtl_fn_type(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let t = metal_store()
        .lock()
        .unwrap()
        .functions
        .get(&(obj as usize))
        .map(|f| match f.stage {
            ShaderStage::Vertex => 1usize,
            ShaderStage::Fragment => 2usize,
            ShaderStage::Compute => 3usize,
        })
        .unwrap_or(1);
    t as *mut c_void
}

/// Why a function has no code to run, for pipeline errors.
fn missing_code(st: &ObjcMetalStore, function: usize) -> Option<String> {
    match st.functions.get(&function) {
        None => Some("no function".into()),
        Some(f) if f.spirv.is_none() => Some(format!("function {:?} is precompiled AIR, which cannot be translated yet", f.name)),
        Some(_) => None,
    }
}

fn create_rps_from_desc(desc_ptr: usize, err_out: usize) -> *mut c_void {
    let problem = {
        let st = metal_store().lock().unwrap();
        match st.render_pipe_descs.get(&desc_ptr) {
            None => Some("no descriptor".to_string()),
            Some(d) => missing_code(&st, d.vertex_function)
                .map(|e| format!("vertex {e}"))
                .or_else(|| (d.fragment_function != 0).then(|| missing_code(&st, d.fragment_function)).flatten().map(|e| format!("fragment {e}"))),
        }
    };
    if let Some(e) = problem {
        return pipeline_error(err_out, &format!("render pipeline: {e}"));
    }
    let (label, spec_and_binds) = {
        let st = metal_store().lock().unwrap();
        if let Some(desc) = st.render_pipe_descs.get(&desc_ptr) {
            (desc.label.clone(), build_graphics_pipeline_spec(&st, desc))
        } else {
            (String::new(), None)
        }
    };

    let vk_ctx = default_metal_device().vulkan.clone();
    let mut pipelines = HashMap::new();
    let (spec_opt, vertex_bindings) = match spec_and_binds {
        Some((spec, vbinds)) => {
            if let Some(ref vk) = vk_ctx {
                match vk.create_graphics_pipeline(&spec) {
                    Ok(p) => {
                        let cfmts: Vec<u32> = spec.color_attachments.iter().map(|c| c.vk_format).collect();
                        pipelines.insert((spec.topology, cfmts, spec.depth_vk_format, spec.sample_count.max(1), spec.raster), p);
                    }
                    Err(e) => {
                        return pipeline_error(err_out, &format!("render pipeline {label:?}: {e}"));
                    }
                }
            }
            (Some(spec), vbinds)
        }
        None => (None, Vec::new()),
    };

    let cls = objc_getClass(b"ObuntuMTLRenderPipelineState\0".as_ptr() as *const c_char);
    let obj = objc_alloc_init(cls);
    metal_store().lock().unwrap().render_pipelines.insert(
        obj as usize,
        RenderPipelineObjState {
            label,
            spec: spec_opt,
            pipelines,
            vertex_bindings,
            vk_ctx,
        },
    );
    obj
}

extern "C-unwind" fn mtl_dev_new_rps(_: *mut c_void, _: *const c_char, desc: usize, err_out: usize, _: usize, _: usize) -> *mut c_void {
    if err_out >= 0x1000 {
        unsafe { *(err_out as *mut usize) = 0; }
    }
    let pso = create_rps_from_desc(desc, err_out);
    if std::env::var_os("OBUNTU_MAC_TRACE_METAL").is_some() {
        eprintln!("[metal-rps] desc=0x{:x} -> pso=0x{:x}", desc, pso as usize);
    }
    pso
}

extern "C-unwind" fn mtl_dev_new_rps_opts(_: *mut c_void, _: *const c_char, desc: usize, _opts: usize, refl: usize, err_out: usize) -> *mut c_void {
    if refl >= 0x1000 {
        unsafe { *(refl as *mut usize) = 0; }
    }
    if err_out >= 0x1000 {
        unsafe { *(err_out as *mut usize) = 0; }
    }
    let pso = create_rps_from_desc(desc, err_out);
    if std::env::var_os("OBUNTU_MAC_TRACE_METAL").is_some() {
        eprintln!("[metal-rps-opts] desc=0x{:x} -> pso=0x{:x}", desc, pso as usize);
    }
    pso
}

fn create_cps_from_fn(fn_ptr: usize, err_out: usize) -> *mut c_void {
    let problem = missing_code(&metal_store().lock().unwrap(), fn_ptr);
    if let Some(e) = problem {
        return pipeline_error(err_out, &format!("compute pipeline: {e}"));
    }
    let fn_state = metal_store().lock().unwrap().functions.get(&fn_ptr).cloned();
    let vk_ctx = default_metal_device().vulkan.clone();
    let (label, spirv) = fn_state.map(|f| (f.name, f.spirv.unwrap_or_default())).unwrap_or_default();
    let cls = objc_getClass(b"ObuntuMTLComputePipelineState\0".as_ptr() as *const c_char);
    let obj = objc_alloc_init(cls);
    metal_store().lock().unwrap().compute_pipelines.insert(
        obj as usize,
        ComputePipelineObjState { label, spirv, pipelines: Default::default(), vk_ctx },
    );
    obj
}

extern "C-unwind" fn mtl_dev_new_cps(_: *mut c_void, _: *const c_char, fn_ptr: usize, err_out: usize, _: usize, _: usize) -> *mut c_void {
    if err_out >= 0x1000 {
        unsafe { *(err_out as *mut usize) = 0; }
    }
    let pso = create_cps_from_fn(fn_ptr, err_out);
    if std::env::var_os("OBUNTU_MAC_TRACE_METAL").is_some() {
        eprintln!("[metal-cps] fn=0x{:x} -> pso=0x{:x}", fn_ptr, pso as usize);
    }
    pso
}

extern "C-unwind" fn mtl_dev_new_cps_opts(_: *mut c_void, _: *const c_char, fn_ptr: usize, _opts: usize, refl: usize, err_out: usize) -> *mut c_void {
    if refl >= 0x1000 {
        unsafe { *(refl as *mut usize) = 0; }
    }
    if err_out >= 0x1000 {
        unsafe { *(err_out as *mut usize) = 0; }
    }
    let pso = create_cps_from_fn(fn_ptr, err_out);
    if std::env::var_os("OBUNTU_MAC_TRACE_METAL").is_some() {
        eprintln!("[metal-cps-opts] fn=0x{:x} -> pso=0x{:x}", fn_ptr, pso as usize);
    }
    pso
}

extern "C-unwind" fn mtl_dev_new_cps_desc_opts(_: *mut c_void, _: *const c_char, desc_ptr: usize, _opts: usize, refl: usize, err_out: usize) -> *mut c_void {
    if refl >= 0x1000 {
        unsafe { *(refl as *mut usize) = 0; }
    }
    if err_out >= 0x1000 {
        unsafe { *(err_out as *mut usize) = 0; }
    }
    let fn_ptr = metal_store()
        .lock()
        .unwrap()
        .compute_pipe_descs
        .get(&desc_ptr)
        .copied()
        .unwrap_or(0);
    let pso = create_cps_from_fn(fn_ptr, err_out);
    if std::env::var_os("OBUNTU_MAC_TRACE_METAL").is_some() {
        eprintln!("[metal-cps-desc] desc=0x{:x} fn=0x{:x} -> pso=0x{:x}", desc_ptr, fn_ptr, pso as usize);
    }
    pso
}

extern "C-unwind" fn cpd_fn(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().compute_pipe_descs.get(&(o as usize)).copied().unwrap_or(0) as *mut c_void
}
extern "C-unwind" fn cpd_set_fn(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = metal_store().lock().unwrap();
    st.keep(o as usize, "function", v);
    st.compute_pipe_descs.insert(o as usize, v);
    std::ptr::null_mut()
}

/// The test an `MTLStencilDescriptor` describes; without one, the face always passes and
/// keeps the stencil.
fn stencil_face(desc: usize) -> crate::vk_exec::StencilFace {
    if desc < 0x1000 {
        return Default::default();
    }
    let get = |key: &str| objc_msgSend(desc as *mut c_void, intern_sel(key), 0, 0, 0, 0) as usize as u32;
    crate::vk_exec::StencilFace {
        fail_op: crate::fmt::mtl_stencil_op(get("stencilFailureOperation")),
        depth_fail_op: crate::fmt::mtl_stencil_op(get("depthFailureOperation")),
        pass_op: crate::fmt::mtl_stencil_op(get("depthStencilPassOperation")),
        compare_op: mtl_compare_func(get("stencilCompareFunction")),
        read_mask: get("readMask"),
        write_mask: get("writeMask"),
    }
}

extern "C-unwind" fn mtl_dev_new_dss(_: *mut c_void, _: *const c_char, desc_ptr: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let cls = objc_getClass(b"ObuntuMTLDepthStencilState\0".as_ptr() as *const c_char);
    let obj = objc_alloc_init(cls);
    let faces = metal_store().lock().unwrap().depth_stencil_descs.get(&desc_ptr).map(|d| (d.front_face_stencil, d.back_face_stencil));
    let (front, back) = faces.map(|(f, b)| (stencil_face(f), stencil_face(b))).unwrap_or_default();
    let mut st = metal_store().lock().unwrap();
    let ds = if let Some(d) = st.depth_stencil_descs.get(&desc_ptr) {
        DepthStencilExec {
            depth_test_enable: d.depth_compare_fn != 7 || d.depth_write_enabled,
            depth_write_enable: d.depth_write_enabled,
            depth_compare_op: mtl_compare_func(d.depth_compare_fn),
            stencil_test_enable: d.front_face_stencil != 0 || d.back_face_stencil != 0,
            front,
            back,
        }
    } else {
        DepthStencilExec::default()
    };
    st.depth_stencils.insert(obj as usize, ds);
    obj
}

extern "C-unwind" fn mtl_dev_new_sampler(_: *mut c_void, _: *const c_char, desc_ptr: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let cls = objc_getClass(b"ObuntuMTLSamplerState\0".as_ptr() as *const c_char);
    let obj = objc_alloc_init(cls);
    let spec = metal_store()
        .lock()
        .unwrap()
        .sampler_descs
        .get(&desc_ptr)
        .map(build_sampler_spec)
        .unwrap_or_default();
    if let Some(ref vk) = default_metal_device().vulkan {
        if let Ok(samp) = vk.create_sampler(&spec) {
            metal_store().lock().unwrap().samplers.insert(obj as usize, samp);
        }
    }
    obj
}

extern "C-unwind" fn mtl_dev_new_shared_event(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let cls = objc_getClass(b"ObuntuMTLSharedEvent\0".as_ptr() as *const c_char);
    let obj = objc_alloc_init(cls);
    metal_store().lock().unwrap().shared_events.insert(obj as usize, SharedEventState::default());
    obj
}

extern "C-unwind" fn mtl_dev_new_binary_archive(_: *mut c_void, _: *const c_char, _desc: usize, err_out: usize, _: usize, _: usize) -> *mut c_void {
    if err_out >= 0x1000 {
        unsafe { *(err_out as *mut usize) = 0; }
    }
    let cls = objc_getClass(b"ObuntuMTLBinaryArchive\0".as_ptr() as *const c_char);
    objc_alloc_init(cls)
}

extern "C-unwind" fn mtl_dev_new_counter_buf(_: *mut c_void, _: *const c_char, _desc: usize, err_out: usize, _: usize, _: usize) -> *mut c_void {
    if err_out >= 0x1000 {
        unsafe { *(err_out as *mut usize) = 0; }
    }
    std::ptr::null_mut()
}

extern "C-unwind" fn mtl_se_signaled_val(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store()
        .lock()
        .unwrap()
        .shared_events
        .get(&(o as usize))
        .map(|e| e.value as usize)
        .unwrap_or(0) as *mut c_void
}

extern "C-unwind" fn mtl_se_set_signaled_val(o: *mut c_void, _: *const c_char, val: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    signal_shared_event_value(o as usize, val as u64);
    std::ptr::null_mut()
}

extern "C-unwind" fn mtl_se_notify_listener(o: *mut c_void, _: *const c_char, _listener: usize, val: usize, blk: usize, _: usize) -> *mut c_void {
    if blk < 0x1000 {
        return std::ptr::null_mut();
    }
    let copied = block_copy(blk as *const c_void) as usize;
    let blk_ptr = if copied != 0 { copied } else { blk };
    let fire_now = {
        let mut st = metal_store().lock().unwrap();
        let ev = st.shared_events.entry(o as usize).or_default();
        if ev.value >= val as u64 {
            Some(ev.value)
        } else {
            ev.listeners.push((val as u64, blk_ptr));
            None
        }
    };
    if let Some(cur) = fire_now {
        invoke_event_block(blk_ptr, o as usize, cur);
        obuntu_abi_objc::blocks::block_release(blk_ptr as *mut c_void);
    }
    std::ptr::null_mut()
}

extern "C-unwind" fn mtl_se_new_handle(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let cls = objc_getClass(b"ObuntuMTLSharedEventHandle\0".as_ptr() as *const c_char);
    objc_alloc_init(cls)
}

extern "C-unwind" fn mtl_sel_init_with_queue(o: *mut c_void, _: *const c_char, q: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().event_listener_queues.insert(o as usize, q);
    o
}

extern "C-unwind" fn mtl_sel_dispatch_queue(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().event_listener_queues.get(&(o as usize)).copied().unwrap_or(0) as *mut c_void
}

extern "C-unwind" fn mtl_bin_arch_ok(_: *mut c_void, _: *const c_char, _desc: usize, err_out: usize, _: usize, _: usize) -> *mut c_void {
    if err_out >= 0x1000 {
        unsafe { *(err_out as *mut usize) = 0; }
    }
    1usize as *mut c_void
}

extern "C-unwind" fn mtl_cps_max_threads(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    device_limit(|i| i.max_group_threads) as *mut c_void
}
extern "C-unwind" fn mtl_cps_exec_width(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    32usize as *mut c_void
}
extern "C-unwind" fn mtk_view_device(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    objc_system_default_metal_device()
}

// ---- MTLCompileOptions ----

extern "C-unwind" fn co_lang_ver(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().compile_options.get(&(o as usize)).map(|c| c.language_version).unwrap_or(0x0003_0001) as *mut c_void
}
extern "C-unwind" fn co_set_lang_ver(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().compile_options.entry(o as usize).or_default().language_version = v;
    std::ptr::null_mut()
}
extern "C-unwind" fn co_fast_math(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    usize::from(metal_store().lock().unwrap().compile_options.get(&(o as usize)).map(|c| c.fast_math_enabled).unwrap_or(true)) as *mut c_void
}
extern "C-unwind" fn co_set_fast_math(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().compile_options.entry(o as usize).or_default().fast_math_enabled = (v & 0xff) != 0;
    std::ptr::null_mut()
}
extern "C-unwind" fn co_macros(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().compile_options.get(&(o as usize)).map(|c| c.preprocessor_macros_obj).unwrap_or(0) as *mut c_void
}
extern "C-unwind" fn co_set_macros(o: *mut c_void, _: *const c_char, dict: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut parsed = Vec::new();
    if dict >= 0x1000 {
        let keys = objc_msgSend(dict as *mut c_void, intern_sel("allKeys"), 0, 0, 0, 0);
        if !keys.is_null() {
            let count = objc_msgSend(keys, intern_sel("count"), 0, 0, 0, 0) as usize;
            for i in 0..count.min(256) {
                let k = objc_msgSend(keys, intern_sel("objectAtIndex:"), i, 0, 0, 0);
                let v = objc_msgSend(dict as *mut c_void, intern_sel("objectForKey:"), k as usize, 0, 0, 0);
                let ks = read_nsstring(k as usize);
                if !ks.is_empty() {
                    let vs = if v.is_null() {
                        "1".into()
                    } else if let Some(s) = obuntu_abi_foundation::strings::nsstring_to_string(v as *const c_void) {
                        s
                    } else {
                        let sv = objc_msgSend(v, intern_sel("stringValue"), 0, 0, 0, 0);
                        if let Some(s) = obuntu_abi_foundation::strings::nsstring_to_string(sv as *const c_void) {
                            s
                        } else {
                            let n = objc_msgSend(v, intern_sel("integerValue"), 0, 0, 0, 0) as isize;
                            n.to_string()
                        }
                    };
                    parsed.push((ks, vs));
                }
            }
        }
    }
    let mut st = metal_store().lock().unwrap();
    let co = st.compile_options.entry(o as usize).or_default();
    co.preprocessor_macros_obj = dict;
    co.macros = parsed;
    st.keep(o as usize, "macros", dict);
    std::ptr::null_mut()
}

// ---- MTLTextureDescriptor ----

extern "C-unwind" fn td_2d_class(cls: *mut c_void, _: *const c_char, fmt: usize, w: usize, h: usize, mip: usize) -> *mut c_void {
    let obj = objc_alloc_init(cls as *const ObjcClass);
    let w32 = (w as u32).max(1);
    let h32 = (h as u32).max(1);
    let mips = if (mip & 0xff) != 0 {
        32 - w32.max(h32).leading_zeros()
    } else {
        1
    };
    metal_store().lock().unwrap().texture_descs.insert(
        obj as usize,
        TextureDescState {
            pixel_format: fmt as u32,
            width: w32,
            height: h32,
            mipmap_level_count: mips.max(1),
            ..TextureDescState::default()
        },
    );
    lent(obj)
}

extern "C-unwind" fn td_cube_class(cls: *mut c_void, _: *const c_char, fmt: usize, sz: usize, mip: usize, _: usize) -> *mut c_void {
    let obj = objc_alloc_init(cls as *const ObjcClass);
    let s32 = (sz as u32).max(1);
    let mips = if (mip & 0xff) != 0 { 32 - s32.leading_zeros() } else { 1 };
    metal_store().lock().unwrap().texture_descs.insert(
        obj as usize,
        TextureDescState {
            pixel_format: fmt as u32,
            width: s32,
            height: s32,
            array_length: 6,
            texture_type: 5, // Cube
            mipmap_level_count: mips.max(1),
            ..TextureDescState::default()
        },
    );
    lent(obj)
}

macro_rules! td_prop {
    ($get:ident, $set:ident, $field:ident, $def:expr) => {
        extern "C-unwind" fn $get(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
            metal_store().lock().unwrap().texture_descs.get(&(o as usize)).map(|d| d.$field as usize).unwrap_or($def) as *mut c_void
        }
        extern "C-unwind" fn $set(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
            metal_store().lock().unwrap().texture_descs.entry(o as usize).or_default().$field = v as u32;
            std::ptr::null_mut()
        }
    };
}

td_prop!(td_fmt, td_set_fmt, pixel_format, 80);
td_prop!(td_w, td_set_w, width, 1);
td_prop!(td_h, td_set_h, height, 1);
td_prop!(td_d, td_set_d, depth, 1);
td_prop!(td_mip, td_set_mip, mipmap_level_count, 1);
td_prop!(td_samples, td_set_samples, sample_count, 1);
td_prop!(td_arr, td_set_arr, array_length, 1);
td_prop!(td_type, td_set_type, texture_type, 2);
td_prop!(td_usage, td_set_usage, usage, 5);
td_prop!(td_storage, td_set_storage, storage_mode, 0);
td_prop!(td_cpu, td_set_cpu, cpu_cache_mode, 0);
td_prop!(td_hazard, td_set_hazard, hazard_tracking_mode, 0);

extern "C-unwind" fn td_copy(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let cls = objc_getClass(b"MTLTextureDescriptor\0".as_ptr() as *const c_char);
    let obj = objc_alloc_init(cls);
    let cur = metal_store().lock().unwrap().texture_descs.get(&(o as usize)).cloned().unwrap_or_default();
    metal_store().lock().unwrap().texture_descs.insert(obj as usize, cur);
    obj
}

// ---- MTLVertexDescriptor ----

extern "C-unwind" fn vd_attributes(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = metal_store().lock().unwrap();
    let existing = st.vertex_descs.entry(o as usize).or_default().attributes_arr_obj;
    if existing != 0 {
        return existing as *mut c_void;
    }
    drop(st);
    let cls = objc_getClass(b"ObuntuMTLVertexAttributeArray\0".as_ptr() as *const c_char);
    let arr = objc_alloc_init(cls);
    let mut st = metal_store().lock().unwrap();
    st.vertex_descs.entry(o as usize).or_default().attributes_arr_obj = arr as usize;
    st.array_parents.insert(arr as usize, ArrayKind::VertexAttr(o as usize));
    st.own(o as usize, "attributes", 0, arr as usize);
    arr
}

extern "C-unwind" fn vd_layouts(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = metal_store().lock().unwrap();
    let existing = st.vertex_descs.entry(o as usize).or_default().layouts_arr_obj;
    if existing != 0 {
        return existing as *mut c_void;
    }
    drop(st);
    let cls = objc_getClass(b"ObuntuMTLVertexLayoutArray\0".as_ptr() as *const c_char);
    let arr = objc_alloc_init(cls);
    let mut st = metal_store().lock().unwrap();
    st.vertex_descs.entry(o as usize).or_default().layouts_arr_obj = arr as usize;
    st.array_parents.insert(arr as usize, ArrayKind::VertexLayout(o as usize));
    st.own(o as usize, "layouts", 0, arr as usize);
    arr
}

extern "C-unwind" fn vd_reset(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = metal_store().lock().unwrap();
    st.vertex_descs.remove(&(o as usize));
    st.kept.remove(&(o as usize));
    std::ptr::null_mut()
}

extern "C-unwind" fn vattr_fmt(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().vertex_attrs.get(&(o as usize)).map(|a| a.format as usize).unwrap_or(0) as *mut c_void
}
extern "C-unwind" fn vattr_set_fmt(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().vertex_attrs.entry(o as usize).or_default().format = v as u32;
    std::ptr::null_mut()
}
extern "C-unwind" fn vattr_off(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().vertex_attrs.get(&(o as usize)).map(|a| a.offset as usize).unwrap_or(0) as *mut c_void
}
extern "C-unwind" fn vattr_set_off(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().vertex_attrs.entry(o as usize).or_default().offset = v as u32;
    std::ptr::null_mut()
}
extern "C-unwind" fn vattr_bidx(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().vertex_attrs.get(&(o as usize)).map(|a| a.buffer_index as usize).unwrap_or(0) as *mut c_void
}
extern "C-unwind" fn vattr_set_bidx(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().vertex_attrs.entry(o as usize).or_default().buffer_index = v as u32;
    std::ptr::null_mut()
}

extern "C-unwind" fn vlay_stride(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().vertex_layouts.get(&(o as usize)).map(|l| l.stride as usize).unwrap_or(0) as *mut c_void
}
extern "C-unwind" fn vlay_set_stride(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().vertex_layouts.entry(o as usize).or_default().stride = v as u32;
    std::ptr::null_mut()
}
extern "C-unwind" fn vlay_step_fn(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().vertex_layouts.get(&(o as usize)).map(|l| l.step_function as usize).unwrap_or(1) as *mut c_void
}
extern "C-unwind" fn vlay_set_step_fn(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().vertex_layouts.entry(o as usize).or_default().step_function = v as u32;
    std::ptr::null_mut()
}
extern "C-unwind" fn vlay_step_rate(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().vertex_layouts.get(&(o as usize)).map(|l| l.step_rate as usize).unwrap_or(1) as *mut c_void
}
extern "C-unwind" fn vlay_set_step_rate(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().vertex_layouts.entry(o as usize).or_default().step_rate = v as u32;
    std::ptr::null_mut()
}

// ---- MTLRenderPipelineDescriptor & Color Attachment ----

extern "C-unwind" fn rpd_label(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let s = metal_store().lock().unwrap().render_pipe_descs.get(&(o as usize)).map(|d| d.label.clone()).unwrap_or_default();
    if s.is_empty() { std::ptr::null_mut() } else { lent(nsstring_from_str(&s)) }
}
extern "C-unwind" fn rpd_set_label(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().render_pipe_descs.entry(o as usize).or_default().label = read_nsstring(v);
    std::ptr::null_mut()
}
extern "C-unwind" fn rpd_vs(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().render_pipe_descs.get(&(o as usize)).map(|d| d.vertex_function).unwrap_or(0) as *mut c_void
}
extern "C-unwind" fn rpd_set_vs(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = metal_store().lock().unwrap();
    st.keep(o as usize, "vertex function", v);
    st.render_pipe_descs.entry(o as usize).or_default().vertex_function = v;
    std::ptr::null_mut()
}
extern "C-unwind" fn rpd_fs(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().render_pipe_descs.get(&(o as usize)).map(|d| d.fragment_function).unwrap_or(0) as *mut c_void
}
extern "C-unwind" fn rpd_set_fs(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = metal_store().lock().unwrap();
    st.keep(o as usize, "fragment function", v);
    st.render_pipe_descs.entry(o as usize).or_default().fragment_function = v;
    std::ptr::null_mut()
}
extern "C-unwind" fn rpd_vd(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let existing = metal_store()
        .lock()
        .unwrap()
        .render_pipe_descs
        .entry(o as usize)
        .or_default()
        .vertex_descriptor;
    if existing != 0 {
        return existing as *mut c_void;
    }
    let cls = objc_getClass(b"MTLVertexDescriptor\0".as_ptr() as *const c_char);
    let vd = objc_alloc_init(cls);
    metal_store()
        .lock()
        .unwrap()
        .render_pipe_descs
        .entry(o as usize)
        .or_default()
        .vertex_descriptor = vd as usize;
    metal_store().lock().unwrap().own(o as usize, "vertices", 0, vd as usize);
    vd
}
extern "C-unwind" fn rpd_set_vd(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = metal_store().lock().unwrap();
    st.keep(o as usize, "vertices", v);
    st.render_pipe_descs.entry(o as usize).or_default().vertex_descriptor = v;
    std::ptr::null_mut()
}
extern "C-unwind" fn rpd_depth_fmt(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().render_pipe_descs.get(&(o as usize)).map(|d| d.depth_format as usize).unwrap_or(0) as *mut c_void
}
extern "C-unwind" fn rpd_set_depth_fmt(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().render_pipe_descs.entry(o as usize).or_default().depth_format = v as u32;
    std::ptr::null_mut()
}
extern "C-unwind" fn rpd_stencil_fmt(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().render_pipe_descs.get(&(o as usize)).map(|d| d.stencil_format as usize).unwrap_or(0) as *mut c_void
}
extern "C-unwind" fn rpd_set_stencil_fmt(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().render_pipe_descs.entry(o as usize).or_default().stencil_format = v as u32;
    std::ptr::null_mut()
}
extern "C-unwind" fn rpd_samples(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().render_pipe_descs.get(&(o as usize)).map(|d| d.sample_count as usize).unwrap_or(1) as *mut c_void
}
extern "C-unwind" fn rpd_set_samples(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().render_pipe_descs.entry(o as usize).or_default().sample_count = (v as u32).max(1);
    std::ptr::null_mut()
}
extern "C-unwind" fn rpd_rast(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    usize::from(metal_store().lock().unwrap().render_pipe_descs.get(&(o as usize)).map(|d| d.rasterization_enabled).unwrap_or(true)) as *mut c_void
}
extern "C-unwind" fn rpd_set_rast(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().render_pipe_descs.entry(o as usize).or_default().rasterization_enabled = (v & 0xff) != 0;
    std::ptr::null_mut()
}
extern "C-unwind" fn rpd_a2c(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    usize::from(metal_store().lock().unwrap().render_pipe_descs.get(&(o as usize)).map(|d| d.alpha_to_coverage).unwrap_or(false)) as *mut c_void
}
extern "C-unwind" fn rpd_set_a2c(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().render_pipe_descs.entry(o as usize).or_default().alpha_to_coverage = (v & 0xff) != 0;
    std::ptr::null_mut()
}
extern "C-unwind" fn rpd_a2o(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    usize::from(metal_store().lock().unwrap().render_pipe_descs.get(&(o as usize)).map(|d| d.alpha_to_one).unwrap_or(false)) as *mut c_void
}
extern "C-unwind" fn rpd_set_a2o(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().render_pipe_descs.entry(o as usize).or_default().alpha_to_one = (v & 0xff) != 0;
    std::ptr::null_mut()
}
extern "C-unwind" fn rpd_color_attachments(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = metal_store().lock().unwrap();
    let existing = st.render_pipe_descs.entry(o as usize).or_default().color_attachments_arr_obj;
    if existing != 0 {
        return existing as *mut c_void;
    }
    drop(st);
    let cls = objc_getClass(b"ObuntuMTLPipelineColorAttachmentArray\0".as_ptr() as *const c_char);
    let arr = objc_alloc_init(cls);
    let mut st = metal_store().lock().unwrap();
    st.render_pipe_descs.entry(o as usize).or_default().color_attachments_arr_obj = arr as usize;
    st.array_parents.insert(arr as usize, ArrayKind::RenderPipelineColor(o as usize));
    st.own(o as usize, "colours", 0, arr as usize);
    arr
}
extern "C-unwind" fn rpd_reset(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = metal_store().lock().unwrap();
    st.render_pipe_descs.remove(&(o as usize));
    st.kept.remove(&(o as usize));
    std::ptr::null_mut()
}

macro_rules! rpca_prop {
    ($get:ident, $set:ident, $field:ident, $def:expr) => {
        extern "C-unwind" fn $get(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
            metal_store().lock().unwrap().render_pipe_color_atts.get(&(o as usize)).map(|a| a.$field as usize).unwrap_or($def) as *mut c_void
        }
        extern "C-unwind" fn $set(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
            metal_store().lock().unwrap().render_pipe_color_atts.entry(o as usize).or_default().$field = v as u32;
            std::ptr::null_mut()
        }
    };
}
rpca_prop!(rpca_fmt, rpca_set_fmt, pixel_format, 0);
rpca_prop!(rpca_rgb_op, rpca_set_rgb_op, rgb_blend_op, 0);
rpca_prop!(rpca_alpha_op, rpca_set_alpha_op, alpha_blend_op, 0);
rpca_prop!(rpca_src_rgb, rpca_set_src_rgb, src_rgb_factor, 1);
rpca_prop!(rpca_dst_rgb, rpca_set_dst_rgb, dst_rgb_factor, 0);
rpca_prop!(rpca_src_a, rpca_set_src_a, src_alpha_factor, 1);
rpca_prop!(rpca_dst_a, rpca_set_dst_a, dst_alpha_factor, 0);
rpca_prop!(rpca_mask, rpca_set_mask, write_mask, 15);

extern "C-unwind" fn rpca_blend(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    usize::from(metal_store().lock().unwrap().render_pipe_color_atts.get(&(o as usize)).map(|a| a.blending_enabled).unwrap_or(false)) as *mut c_void
}
extern "C-unwind" fn rpca_set_blend(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().render_pipe_color_atts.entry(o as usize).or_default().blending_enabled = (v & 0xff) != 0;
    std::ptr::null_mut()
}

// ---- MTLRenderPassDescriptor & Attachments ----

extern "C-unwind" fn rpass_color_attachments(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = metal_store().lock().unwrap();
    let existing = st.render_pass_descs.entry(o as usize).or_default().color_attachments_arr_obj;
    if existing != 0 {
        return existing as *mut c_void;
    }
    drop(st);
    let cls = objc_getClass(b"ObuntuMTLColorAttachmentArray\0".as_ptr() as *const c_char);
    let arr = objc_alloc_init(cls);
    let mut st = metal_store().lock().unwrap();
    st.render_pass_descs.entry(o as usize).or_default().color_attachments_arr_obj = arr as usize;
    st.array_parents.insert(arr as usize, ArrayKind::RenderPassColor(o as usize));
    st.own(o as usize, "colours", 0, arr as usize);
    arr
}

extern "C-unwind" fn rpass_depth_attachment(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = metal_store().lock().unwrap();
    let existing = st.render_pass_descs.entry(o as usize).or_default().depth_att_obj;
    if existing != 0 {
        return existing as *mut c_void;
    }
    drop(st);
    let cls = objc_getClass(b"MTLRenderPassDepthAttachmentDescriptor\0".as_ptr() as *const c_char);
    let att = objc_alloc_init(cls);
    let mut st = metal_store().lock().unwrap();
    st.render_pass_descs.entry(o as usize).or_default().depth_att_obj = att as usize;
    st.render_pass_depth_atts.entry(att as usize).or_default();
    st.own(o as usize, "depth", 0, att as usize);
    att
}

extern "C-unwind" fn rpass_stencil_attachment(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = metal_store().lock().unwrap();
    let existing = st.render_pass_descs.entry(o as usize).or_default().stencil_att_obj;
    if existing != 0 {
        return existing as *mut c_void;
    }
    drop(st);
    let cls = objc_getClass(b"MTLRenderPassStencilAttachmentDescriptor\0".as_ptr() as *const c_char);
    let att = objc_alloc_init(cls);
    let mut st = metal_store().lock().unwrap();
    st.render_pass_descs.entry(o as usize).or_default().stencil_att_obj = att as usize;
    st.render_pass_stencil_atts.entry(att as usize).or_default();
    st.own(o as usize, "stencil", 0, att as usize);
    att
}

extern "C-unwind" fn rpass_set_rt_w(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().render_pass_descs.entry(o as usize).or_default().render_target_width = v as u32;
    std::ptr::null_mut()
}
extern "C-unwind" fn rpass_set_rt_h(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().render_pass_descs.entry(o as usize).or_default().render_target_height = v as u32;
    std::ptr::null_mut()
}

// Persistent indexed subscript across all 4 Metal descriptor array types!
extern "C-unwind" fn mtl_array_subscript(arr: *mut c_void, _: *const c_char, idx: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let kind = metal_store().lock().unwrap().array_parents.get(&(arr as usize)).copied();
    match kind {
        Some(ArrayKind::RenderPassColor(parent)) => {
            let i = idx.min(7);
            let existing = metal_store().lock().unwrap().render_pass_descs.entry(parent).or_default().color_att_objs[i];
            if existing != 0 {
                return existing as *mut c_void;
            }
            let cls = objc_getClass(b"MTLRenderPassColorAttachmentDescriptor\0".as_ptr() as *const c_char);
            let obj = objc_alloc_init(cls);
            let mut st = metal_store().lock().unwrap();
            st.render_pass_descs.entry(parent).or_default().color_att_objs[i] = obj as usize;
            st.render_pass_color_atts.entry(obj as usize).or_default();
            st.own(parent, "colour", i, obj as usize);
            obj
        }
        Some(ArrayKind::RenderPipelineColor(parent)) => {
            let i = idx.min(7);
            let existing = metal_store().lock().unwrap().render_pipe_descs.entry(parent).or_default().color_att_objs[i];
            if existing != 0 {
                return existing as *mut c_void;
            }
            let cls = objc_getClass(b"MTLRenderPipelineColorAttachmentDescriptor\0".as_ptr() as *const c_char);
            let obj = objc_alloc_init(cls);
            let mut st = metal_store().lock().unwrap();
            st.render_pipe_descs.entry(parent).or_default().color_att_objs[i] = obj as usize;
            st.render_pipe_color_atts.entry(obj as usize).or_default();
            st.own(parent, "colour", i, obj as usize);
            obj
        }
        Some(ArrayKind::VertexAttr(parent)) => {
            let i = idx.min(31);
            let existing = metal_store().lock().unwrap().vertex_descs.entry(parent).or_default().attr_objs[i];
            if existing != 0 {
                return existing as *mut c_void;
            }
            let cls = objc_getClass(b"MTLVertexAttributeDescriptor\0".as_ptr() as *const c_char);
            let obj = objc_alloc_init(cls);
            let mut st = metal_store().lock().unwrap();
            st.vertex_descs.entry(parent).or_default().attr_objs[i] = obj as usize;
            st.vertex_attrs.entry(obj as usize).or_default();
            st.own(parent, "attribute", i, obj as usize);
            obj
        }
        Some(ArrayKind::VertexLayout(parent)) => {
            let i = idx.min(31);
            let existing = metal_store().lock().unwrap().vertex_descs.entry(parent).or_default().layout_objs[i];
            if existing != 0 {
                return existing as *mut c_void;
            }
            let cls = objc_getClass(b"MTLVertexBufferLayoutDescriptor\0".as_ptr() as *const c_char);
            let obj = objc_alloc_init(cls);
            let mut st = metal_store().lock().unwrap();
            st.vertex_descs.entry(parent).or_default().layout_objs[i] = obj as usize;
            st.vertex_layouts.entry(obj as usize).or_default();
            st.own(parent, "layout", i, obj as usize);
            obj
        }
        None => {
            let cls = objc_getClass(b"MTLRenderPassColorAttachmentDescriptor\0".as_ptr() as *const c_char);
            lent(objc_alloc_init(cls))
        }
    }
}

extern "C-unwind" fn mtl_array_set_subscript(arr: *mut c_void, _: *const c_char, obj: usize, idx: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = metal_store().lock().unwrap();
    let kind = st.array_parents.get(&(arr as usize)).copied();
    let part = match kind {
        Some(ArrayKind::RenderPassColor(p) | ArrayKind::RenderPipelineColor(p)) => Some((p, "colour", 7)),
        Some(ArrayKind::VertexAttr(p)) => Some((p, "attribute", 31)),
        Some(ArrayKind::VertexLayout(p)) => Some((p, "layout", 31)),
        None => None,
    };
    if let Some((parent, what, last)) = part {
        if obj >= 0x1000 {
            obuntu_abi_objc::dispatch::objc_retain(obj as *mut c_void);
        }
        st.own(parent, what, idx.min(last), obj);
    }
    match kind {
        Some(ArrayKind::RenderPassColor(parent)) => {
            st.render_pass_descs.entry(parent).or_default().color_att_objs[idx.min(7)] = obj;
        }
        Some(ArrayKind::RenderPipelineColor(parent)) => {
            st.render_pipe_descs.entry(parent).or_default().color_att_objs[idx.min(7)] = obj;
        }
        Some(ArrayKind::VertexAttr(parent)) => {
            st.vertex_descs.entry(parent).or_default().attr_objs[idx.min(31)] = obj;
        }
        Some(ArrayKind::VertexLayout(parent)) => {
            st.vertex_descs.entry(parent).or_default().layout_objs[idx.min(31)] = obj;
        }
        None => {}
    }
    std::ptr::null_mut()
}

// RenderPassColorAttachmentDescriptor methods
extern "C-unwind" fn ca_tex(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().render_pass_color_atts.get(&(o as usize)).map(|a| a.texture).unwrap_or(0) as *mut c_void
}
extern "C-unwind" fn ca_set_tex(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = metal_store().lock().unwrap();
    st.keep(o as usize, "texture", v);
    st.render_pass_color_atts.entry(o as usize).or_default().texture = v;
    std::ptr::null_mut()
}
extern "C-unwind" fn ca_load(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().render_pass_color_atts.get(&(o as usize)).map(|a| a.load_action as usize).unwrap_or(2) as *mut c_void
}
extern "C-unwind" fn ca_set_load(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().render_pass_color_atts.entry(o as usize).or_default().load_action = v as u32;
    std::ptr::null_mut()
}
extern "C-unwind" fn ca_store(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().render_pass_color_atts.get(&(o as usize)).map(|a| a.store_action as usize).unwrap_or(1) as *mut c_void
}
extern "C-unwind" fn ca_set_store(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().render_pass_color_atts.entry(o as usize).or_default().store_action = v as u32;
    std::ptr::null_mut()
}
extern "C-unwind" fn ca_set_clear(o: *mut c_void, _: *const c_char, a0: usize, a1: usize, a2: usize, a3: usize) -> *mut c_void {
    let col = read_clear_color(a0, a1, a2, a3);
    metal_store().lock().unwrap().render_pass_color_atts.entry(o as usize).or_default().clear_color = col;
    std::ptr::null_mut()
}
extern "C-unwind" fn ca_resolve(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().render_pass_color_atts.get(&(o as usize)).map(|a| a.resolve_texture).unwrap_or(0) as *mut c_void
}
extern "C-unwind" fn ca_set_resolve(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = metal_store().lock().unwrap();
    st.keep(o as usize, "resolved", v);
    st.render_pass_color_atts.entry(o as usize).or_default().resolve_texture = v;
    std::ptr::null_mut()
}
extern "C-unwind" fn ca_level(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().render_pass_color_atts.get(&(o as usize)).map(|a| a.level as usize).unwrap_or(0) as *mut c_void
}
extern "C-unwind" fn ca_set_level(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().render_pass_color_atts.entry(o as usize).or_default().level = v as u32;
    std::ptr::null_mut()
}
extern "C-unwind" fn ca_slice(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().render_pass_color_atts.get(&(o as usize)).map(|a| a.slice as usize).unwrap_or(0) as *mut c_void
}
extern "C-unwind" fn ca_set_slice(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().render_pass_color_atts.entry(o as usize).or_default().slice = v as u32;
    std::ptr::null_mut()
}

// RenderPassDepthAttachmentDescriptor methods
extern "C-unwind" fn da_tex(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().render_pass_depth_atts.get(&(o as usize)).map(|a| a.texture).unwrap_or(0) as *mut c_void
}
extern "C-unwind" fn da_set_tex(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = metal_store().lock().unwrap();
    st.keep(o as usize, "texture", v);
    st.render_pass_depth_atts.entry(o as usize).or_default().texture = v;
    std::ptr::null_mut()
}
extern "C-unwind" fn da_load(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().render_pass_depth_atts.get(&(o as usize)).map(|a| a.load_action as usize).unwrap_or(2) as *mut c_void
}
extern "C-unwind" fn da_set_load(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().render_pass_depth_atts.entry(o as usize).or_default().load_action = v as u32;
    std::ptr::null_mut()
}
extern "C-unwind" fn da_store(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().render_pass_depth_atts.get(&(o as usize)).map(|a| a.store_action as usize).unwrap_or(0) as *mut c_void
}
extern "C-unwind" fn da_set_store(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().render_pass_depth_atts.entry(o as usize).or_default().store_action = v as u32;
    std::ptr::null_mut()
}
extern "C-unwind" fn da_set_clear_depth(o: *mut c_void, _: *const c_char, a0: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let d = read_f64(0, a0);
    metal_store().lock().unwrap().render_pass_depth_atts.entry(o as usize).or_default().clear_depth = d;
    std::ptr::null_mut()
}
extern "C-unwind" fn da_set_resolve(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = metal_store().lock().unwrap();
    st.keep(o as usize, "resolved", v);
    st.render_pass_depth_atts.entry(o as usize).or_default().resolve_texture = v;
    std::ptr::null_mut()
}
extern "C-unwind" fn da_set_level(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().render_pass_depth_atts.entry(o as usize).or_default().level = v as u32;
    std::ptr::null_mut()
}
extern "C-unwind" fn da_set_slice(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().render_pass_depth_atts.entry(o as usize).or_default().slice = v as u32;
    std::ptr::null_mut()
}

// RenderPassStencilAttachmentDescriptor methods
extern "C-unwind" fn sa_tex(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().render_pass_stencil_atts.get(&(o as usize)).map(|a| a.texture).unwrap_or(0) as *mut c_void
}
extern "C-unwind" fn sa_set_tex(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = metal_store().lock().unwrap();
    st.keep(o as usize, "texture", v);
    st.render_pass_stencil_atts.entry(o as usize).or_default().texture = v;
    std::ptr::null_mut()
}
extern "C-unwind" fn sa_set_load(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().render_pass_stencil_atts.entry(o as usize).or_default().load_action = v as u32;
    std::ptr::null_mut()
}
extern "C-unwind" fn sa_set_store(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().render_pass_stencil_atts.entry(o as usize).or_default().store_action = v as u32;
    std::ptr::null_mut()
}
extern "C-unwind" fn sa_set_clear_stencil(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().render_pass_stencil_atts.entry(o as usize).or_default().clear_stencil = v as u32;
    std::ptr::null_mut()
}

// DepthStencilDescriptor & SamplerDescriptor
extern "C-unwind" fn dsd_set_cmp(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().depth_stencil_descs.entry(o as usize).or_default().depth_compare_fn = v as u32;
    std::ptr::null_mut()
}
extern "C-unwind" fn dsd_set_write(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().depth_stencil_descs.entry(o as usize).or_default().depth_write_enabled = (v & 0xff) != 0;
    std::ptr::null_mut()
}
/// The face's stencil descriptor, made on first use so it can be edited in place.
fn dsd_face(o: *mut c_void, face: usize) -> *mut c_void {
    let existing = *stencil_of(metal_store().lock().unwrap().depth_stencil_descs.entry(o as usize).or_default(), face);
    if existing != 0 {
        return existing as *mut c_void;
    }
    let made = objc_alloc_init(objc_getClass(c"MTLStencilDescriptor".as_ptr()));
    put_face(o, face, made as usize);
    made
}
fn stencil_of(d: &mut crate::objc_state::DepthStencilDescState, face: usize) -> &mut usize {
    if face == 0 { &mut d.front_face_stencil } else { &mut d.back_face_stencil }
}
/// Takes over the reference to `v`.
fn put_face(o: *mut c_void, face: usize, v: usize) {
    let mut st = metal_store().lock().unwrap();
    st.own(o as usize, "face", face, v);
    *stencil_of(st.depth_stencil_descs.entry(o as usize).or_default(), face) = v;
}
extern "C-unwind" fn dsd_front(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    dsd_face(o, 0)
}
extern "C-unwind" fn dsd_back(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    dsd_face(o, 1)
}
fn dsd_set_face(o: *mut c_void, face: usize, v: usize) -> *mut c_void {
    if v >= 0x1000 {
        obuntu_abi_objc::dispatch::objc_retain(v as *mut c_void);
    }
    put_face(o, face, v);
    crate::objc_own::let_go();
    std::ptr::null_mut()
}
extern "C-unwind" fn dsd_set_front(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    dsd_set_face(o, 0, v)
}
extern "C-unwind" fn dsd_set_back(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    dsd_set_face(o, 1, v)
}

extern "C-unwind" fn sd_min(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().sampler_descs.get(&(o as usize)).map(|d| d.min_filter as usize).unwrap_or(1) as *mut c_void
}
extern "C-unwind" fn sd_set_min(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().sampler_descs.entry(o as usize).or_default().min_filter = v as u32;
    std::ptr::null_mut()
}
extern "C-unwind" fn sd_mag(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().sampler_descs.get(&(o as usize)).map(|d| d.mag_filter as usize).unwrap_or(1) as *mut c_void
}
extern "C-unwind" fn sd_set_mag(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().sampler_descs.entry(o as usize).or_default().mag_filter = v as u32;
    std::ptr::null_mut()
}
extern "C-unwind" fn sd_mip(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().sampler_descs.get(&(o as usize)).map(|d| d.mip_filter as usize).unwrap_or(1) as *mut c_void
}
extern "C-unwind" fn sd_set_mip(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().sampler_descs.entry(o as usize).or_default().mip_filter = v as u32;
    std::ptr::null_mut()
}
extern "C-unwind" fn sd_s(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().sampler_descs.get(&(o as usize)).map(|d| d.s_address as usize).unwrap_or(0) as *mut c_void
}
extern "C-unwind" fn sd_set_s(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().sampler_descs.entry(o as usize).or_default().s_address = v as u32;
    std::ptr::null_mut()
}
extern "C-unwind" fn sd_t(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().sampler_descs.get(&(o as usize)).map(|d| d.t_address as usize).unwrap_or(0) as *mut c_void
}
extern "C-unwind" fn sd_set_t(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().sampler_descs.entry(o as usize).or_default().t_address = v as u32;
    std::ptr::null_mut()
}
extern "C-unwind" fn sd_r(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().sampler_descs.get(&(o as usize)).map(|d| d.r_address as usize).unwrap_or(0) as *mut c_void
}
extern "C-unwind" fn sd_set_r(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().sampler_descs.entry(o as usize).or_default().r_address = v as u32;
    std::ptr::null_mut()
}
extern "C-unwind" fn sd_border(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().sampler_descs.get(&(o as usize)).map(|d| d.border_color as usize).unwrap_or(0) as *mut c_void
}
extern "C-unwind" fn sd_set_border(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().sampler_descs.entry(o as usize).or_default().border_color = v as u32;
    std::ptr::null_mut()
}
extern "C-unwind" fn sd_aniso(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().sampler_descs.get(&(o as usize)).map(|d| d.max_anisotropy as usize).unwrap_or(1) as *mut c_void
}
extern "C-unwind" fn sd_set_aniso(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().sampler_descs.entry(o as usize).or_default().max_anisotropy = (v as u32).max(1);
    std::ptr::null_mut()
}
extern "C-unwind" fn sd_cmp(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().sampler_descs.get(&(o as usize)).map(|d| d.compare_fn as usize).unwrap_or(0) as *mut c_void
}
extern "C-unwind" fn sd_set_cmp(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().sampler_descs.entry(o as usize).or_default().compare_fn = v as u32;
    std::ptr::null_mut()
}
extern "C-unwind" fn sd_norm(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    usize::from(metal_store().lock().unwrap().sampler_descs.get(&(o as usize)).map(|d| d.normalized_coords).unwrap_or(true)) as *mut c_void
}
extern "C-unwind" fn sd_set_norm(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().sampler_descs.entry(o as usize).or_default().normalized_coords = (v & 0xff) != 0;
    std::ptr::null_mut()
}
extern "C-unwind" fn sd_lod_min(o: *mut c_void, _: *const c_char) -> f32 {
    metal_store().lock().unwrap().sampler_descs.get(&(o as usize)).map(|d| d.lod_min).unwrap_or(0.0)
}
extern "C-unwind" fn sd_set_lod_min(o: *mut c_void, _: *const c_char, v: f32) -> *mut c_void {
    metal_store().lock().unwrap().sampler_descs.entry(o as usize).or_default().lod_min = v;
    std::ptr::null_mut()
}
extern "C-unwind" fn sd_lod_max(o: *mut c_void, _: *const c_char) -> f32 {
    metal_store().lock().unwrap().sampler_descs.get(&(o as usize)).map(|d| d.lod_max).unwrap_or(1000.0)
}
extern "C-unwind" fn sd_set_lod_max(o: *mut c_void, _: *const c_char, v: f32) -> *mut c_void {
    metal_store().lock().unwrap().sampler_descs.entry(o as usize).or_default().lod_max = v;
    std::ptr::null_mut()
}
extern "C-unwind" fn sd_lod_avg(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    usize::from(metal_store().lock().unwrap().sampler_descs.get(&(o as usize)).map(|d| d.lod_average).unwrap_or(false)) as *mut c_void
}
extern "C-unwind" fn sd_set_lod_avg(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().sampler_descs.entry(o as usize).or_default().lod_average = (v & 0xff) != 0;
    std::ptr::null_mut()
}
extern "C-unwind" fn sd_arg_bufs(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    usize::from(metal_store().lock().unwrap().sampler_descs.get(&(o as usize)).map(|d| d.support_argument_buffers).unwrap_or(false)) as *mut c_void
}
extern "C-unwind" fn sd_set_arg_bufs(o: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().sampler_descs.entry(o as usize).or_default().support_argument_buffers = (v & 0xff) != 0;
    std::ptr::null_mut()
}
extern "C-unwind" fn sd_copy(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let cls = objc_getClass(b"MTLSamplerDescriptor\0".as_ptr() as *const c_char);
    let obj = objc_alloc_init(cls);
    let cur = metal_store().lock().unwrap().sampler_descs.get(&(o as usize)).cloned().unwrap_or_default();
    metal_store().lock().unwrap().sampler_descs.insert(obj as usize, cur);
    obj
}

// MTLFunctionConstantValues
fn read_fc_value(val_ptr: usize, data_type: usize) -> u64 {
    if val_ptr < 0x1000 {
        return 0;
    }
    unsafe {
        match data_type {
            53 | 45 | 49 => *(val_ptr as *const u8) as u64,
            37 | 41 => *(val_ptr as *const u16) as u64,
            _ => *(val_ptr as *const u32) as u64,
        }
    }
}

extern "C-unwind" fn fc_set_val_at_index(o: *mut c_void, _: *const c_char, val_ptr: usize, dtype: usize, idx: usize, _: usize) -> *mut c_void {
    let raw = read_fc_value(val_ptr, dtype);
    metal_store()
        .lock()
        .unwrap()
        .func_const_values
        .entry(o as usize)
        .or_default()
        .insert(idx as u32, raw);
    std::ptr::null_mut()
}

extern "C-unwind" fn fc_set_vals_range(o: *mut c_void, _: *const c_char, val_ptr: usize, dtype: usize, loc: usize, len: usize) -> *mut c_void {
    if val_ptr < 0x1000 {
        return std::ptr::null_mut();
    }
    let elem_sz = match dtype {
        53 | 45 | 49 => 1usize,
        37 | 41 => 2usize,
        _ => 4usize,
    };
    let mut st = metal_store().lock().unwrap();
    let map = st.func_const_values.entry(o as usize).or_default();
    for i in 0..len.min(64) {
        let raw = read_fc_value(val_ptr + i * elem_sz, dtype);
        map.insert((loc + i) as u32, raw);
    }
    std::ptr::null_mut()
}

extern "C-unwind" fn fc_set_val_with_name(o: *mut c_void, _: *const c_char, val_ptr: usize, dtype: usize, name_ptr: usize, _: usize) -> *mut c_void {
    let raw = read_fc_value(val_ptr, dtype);
    let name = read_nsstring(name_ptr);
    if !name.is_empty() {
        metal_store()
            .lock()
            .unwrap()
            .func_const_named
            .entry(o as usize)
            .or_default()
            .insert(name, raw);
    }
    std::ptr::null_mut()
}

extern "C-unwind" fn fc_reset(o: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = metal_store().lock().unwrap();
    st.func_const_values.remove(&(o as usize));
    st.func_const_named.remove(&(o as usize));
    std::ptr::null_mut()
}

// Wrapped CAMetalLayer setters (chains to CG's original implementation if present)
extern "C-unwind" fn cametal_wrap_set_drawable_size(obj: *mut c_void, sel: *const c_char, a0: usize, a1: usize, a2: usize, a3: usize) -> *mut c_void {
    mtl_layer_set_drawable_size(obj, sel, a0, a1, a2, a3);
    if let Some(&prev) = PREV_CAMETAL_SET_DRAWABLE_SIZE.get() {
        if prev != 0 {
            let f: ObjcImp = unsafe { std::mem::transmute(prev) };
            return f(obj, sel, a0, a1, a2, a3);
        }
    }
    std::ptr::null_mut()
}

extern "C-unwind" fn cametal_wrap_set_pixel_format(obj: *mut c_void, sel: *const c_char, a0: usize, a1: usize, a2: usize, a3: usize) -> *mut c_void {
    mtl_layer_set_pixel_format(obj, sel, a0, a1, a2, a3);
    if let Some(&prev) = PREV_CAMETAL_SET_PIXEL_FORMAT.get() {
        if prev != 0 {
            let f: ObjcImp = unsafe { std::mem::transmute(prev) };
            return f(obj, sel, a0, a1, a2, a3);
        }
    }
    std::ptr::null_mut()
}

pub extern "C" fn objc_system_default_metal_device() -> *mut c_void {
    let _ = init_metal_objc_classes();
    let _ = default_metal_device();
    let dev = *OBJC_MTL_DEVICE_SINGLETON.get_or_init(|| {
        let cls = objc_getClass(b"ObuntuMTLDevice\0".as_ptr() as *const c_char);
        let obj = objc_alloc_init(cls);
        if !obj.is_null() {
            obuntu_abi_objc::runtime::pin_objc_immortal(obj);
        }
        obj as usize
    }) as *mut c_void;
    if std::env::var_os("OBUNTU_MAC_TRACE_METAL").is_some() {
        eprintln!("[metal-dev] MTLCreateSystemDefaultDevice -> 0x{:x} ({})", dev as usize, default_metal_device().name);
    }
    dev
}

pub fn init_metal_objc_classes() -> &'static [(&'static str, usize, usize)] {
    REGISTERED_METAL.get_or_init(|| {
        obuntu_abi_foundation::init_foundation_classes();
        let ns_obj = objc_getClass(b"NSObject\0".as_ptr() as *const c_char);
        let mut out = Vec::with_capacity(METAL_OBJC_CLASSES.len());
        for &name in METAL_OBJC_CLASSES {
            let cname = CString::new(name).unwrap();
            let existing = objc_getClass(cname.as_ptr());
            let cls = if !existing.is_null() {
                existing as *mut ObjcClass
            } else {
                let c = objc_allocateClassPair(ns_obj, cname.as_ptr(), 0);
                let meta = object_getClass(c as *const c_void) as *mut ObjcClass;
                if !meta.is_null() {
                    add_m(meta, "renderPassDescriptor", mtl_desc_new);
                    add_m(meta, "computePassDescriptor", mtl_desc_new);
                    add_m(meta, "vertexDescriptor", mtl_desc_new);
                    add_m(meta, "argumentDescriptor", mtl_desc_new);
                    add_m(meta, "sharedCaptureManager", mtl_desc_new);
                    if name == "MTLTextureDescriptor" {
                        add_m(meta, "texture2DDescriptorWithPixelFormat:width:height:mipmapped:", td_2d_class);
                        add_m(meta, "textureCubeDescriptorWithPixelFormat:size:mipmapped:", td_cube_class);
                    }
                }
                match name {
                    "ObuntuMTLDevice" => {
                        add_m(c, "name", mtl_dev_name);
                        add_m(c, "registryID", mtl_dev_registry_id);
                        add_m(c, "location", mtl_dev_location);
                        add_m(c, "locationNumber", mtl_dev_false);
                        add_m(c, "supportsRasterizationRateMapWithLayerCount:", mtl_dev_false);
                        add_m(c, "supportsFamily:", mtl_dev_supports_family);
                        add_m(c, "supportsFeatureSet:", mtl_dev_supports_feature_set);
                        add_m(c, "supportsTextureSampleCount:", mtl_dev_supports_sample_count);
                        add_m(c, "isLowPower", mtl_dev_false);
                        add_m(c, "isHeadless", mtl_dev_false);
                        add_m(c, "isRemovable", mtl_dev_false);
                        add_m(c, "hasUnifiedMemory", mtl_dev_unified);
                        add_m(c, "isDepth24Stencil8PixelFormatSupported", mtl_dev_true);
                        add_m(c, "supports32BitFloatFiltering", mtl_dev_true);
                        add_m(c, "supports32BitMSAA", mtl_dev_true);
                        add_m(c, "supportsBCTextureCompression", mtl_dev_true);
                        add_m(c, "supportsQueryTextureLOD", mtl_dev_true);
                        add_m(c, "supportsPullModelInterpolation", mtl_dev_true);
                        add_m(c, "supportsShaderBarycentricCoordinates", mtl_dev_barycentric);
                        add_m(c, "areBarycentricCoordsSupported", mtl_dev_barycentric);
                        add_m(c, "supportsDynamicLibraries", mtl_dev_false);
                        add_m(c, "supportsRenderDynamicLibraries", mtl_dev_false);
                        add_m(c, "supportsFunctionPointers", mtl_dev_false);
                        add_m(c, "supportsRaytracing", mtl_dev_false);
                        add_m(c, "supportsCounterSampling:", mtl_dev_false);
                        add_m(c, "areProgrammableSamplePositionsSupported", mtl_dev_false);
                        add_m(c, "areRasterOrderGroupsSupported", mtl_dev_false);
                        add_m(c, "readWriteTextureSupport", mtl_dev_read_write_tier);
                        add_m(c, "argumentBuffersSupport", mtl_dev_tier_2);
                        add_m(c, "recommendedMaxWorkingSetSize", mtl_dev_vram_bytes);
                        add_m(c, "maxBufferLength", mtl_dev_max_buf);
                        add_m(c, "maxThreadgroupMemoryLength", mtl_dev_max_tg_mem);
                        add_m_raw(c, "maxThreadsPerThreadgroup", mtl_dev_max_threads_per_tg as *const c_void);
                        add_m(c, "currentAllocatedSize", mtl_dev_cur_alloc_size);
                        add_m(c, "counterSets", mtl_dev_counter_sets);
                        add_m(c, "minimumLinearTextureAlignmentForPixelFormat:", mtl_dev_align);
                        add_m(c, "minimumTextureBufferAlignmentForPixelFormat:", mtl_dev_align);
                        add_m(c, "newCommandQueue", mtl_dev_new_queue);
                        add_m(c, "newCommandQueueWithMaxCommandBufferCount:", mtl_dev_new_queue);
                        add_m(c, "newCommandQueueWithDescriptor:", mtl_dev_new_queue);
                        add_m(c, "newBufferWithLength:options:", mtl_dev_new_buf);
                        add_m(c, "newBufferWithBytes:length:options:", mtl_dev_new_buf_bytes);
                        add_m(c, "newBufferWithBytesNoCopy:length:options:deallocator:", crate::host_memory::new_buffer_no_copy);
                        add_m(c, "newTextureWithDescriptor:", mtl_dev_new_tex);
                        add_m(c, "newTextureWithDescriptor:iosurface:plane:", mtl_dev_new_tex_iosurface);
                        add_m(c, "newDefaultLibrary", mtl_dev_new_default_lib);
                        add_m(c, "newDefaultLibraryWithBundle:error:", mtl_dev_new_default_lib_bundle);
                        add_m(c, "newLibraryWithSource:options:error:", mtl_dev_new_lib_source);
                        add_m(c, "newLibraryWithData:error:", mtl_dev_new_lib_data);
                        add_m(c, "newLibraryWithFile:error:", mtl_dev_new_lib_file);
                        add_m(c, "newLibraryWithURL:error:", mtl_dev_new_lib_file);
                        add_m(c, "newRenderPipelineStateWithDescriptor:error:", mtl_dev_new_rps);
                        add_m(c, "newRenderPipelineStateWithDescriptor:options:reflection:error:", mtl_dev_new_rps_opts);
                        add_m(c, "newComputePipelineStateWithFunction:error:", mtl_dev_new_cps);
                        add_m(c, "newComputePipelineStateWithFunction:options:reflection:error:", mtl_dev_new_cps_opts);
                        add_m(c, "newComputePipelineStateWithDescriptor:options:reflection:error:", mtl_dev_new_cps_desc_opts);
                        add_m(c, "newDepthStencilStateWithDescriptor:", mtl_dev_new_dss);
                        add_m(c, "newSamplerStateWithDescriptor:", mtl_dev_new_sampler);
                        add_m(c, "newSharedEvent", mtl_dev_new_shared_event);
                        add_m(c, "newEvent", mtl_dev_new_shared_event);
                        add_m(c, "newFence", mtl_dev_new_shared_event);
                        add_m(c, "newBinaryArchiveWithDescriptor:error:", mtl_dev_new_binary_archive);
                        add_m(c, "newCounterSampleBufferWithDescriptor:error:", mtl_dev_new_counter_buf);
                    }
                    "ObuntuMTLSharedEvent" => {
                        add_m(c, "signaledValue", mtl_se_signaled_val);
                        add_m(c, "setSignaledValue:", mtl_se_set_signaled_val);
                        add_m(c, "notifyListener:atValue:block:", mtl_se_notify_listener);
                        add_m(c, "newSharedEventHandle", mtl_se_new_handle);
                        add_m(c, "device", mtk_view_device);
                        add_m(c, "label", mtl_label_get);
                        add_m(c, "setLabel:", mtl_label_set);
                    }
                    "MTLSharedEventListener" => {
                        add_m(c, "initWithDispatchQueue:", mtl_sel_init_with_queue);
                        add_m(c, "dispatchQueue", mtl_sel_dispatch_queue);
                    }
                    "ObuntuMTLBinaryArchive" => {
                        add_m(c, "addComputePipelineFunctionsWithDescriptor:error:", mtl_bin_arch_ok);
                        add_m(c, "addRenderPipelineFunctionsWithDescriptor:error:", mtl_bin_arch_ok);
                        add_m(c, "serializeToURL:error:", mtl_bin_arch_ok);
                        add_m(c, "device", mtk_view_device);
                        add_m(c, "label", mtl_label_get);
                        add_m(c, "setLabel:", mtl_label_set);
                    }
                    "MTLComputePipelineDescriptor" => {
                        add_m(c, "computeFunction", cpd_fn);
                        add_m(c, "setComputeFunction:", cpd_set_fn);
                        add_m(c, "label", mtl_label_get);
                        add_m(c, "setLabel:", mtl_label_set);
                    }
                    "ObuntuMTLBuffer" => {
                        add_m(c, "contents", mtl_buf_contents);
                        add_m(c, "length", mtl_buf_length);
                        add_m(c, "gpuAddress", mtl_buf_contents);
                        add_m(c, "didModifyRange:", mtl_noop);
                        add_m(c, "device", mtk_view_device);
                        add_m(c, "label", mtl_label_get);
                        add_m(c, "setLabel:", mtl_label_set);
                    }
                    "ObuntuMTLTexture" => register_texture_methods(c, mtk_view_device),
                    "ObuntuMTLCommandQueue" => {
                        add_m(c, "commandBuffer", mtl_queue_cmd_buf);
                        add_m(c, "commandBufferWithUnretainedReferences", mtl_queue_cmd_buf);
                        add_m(c, "commandBufferWithDescriptor:", mtl_queue_cmd_buf);
                        add_m(c, "device", mtk_view_device);
                        add_m(c, "label", mtl_label_get);
                        add_m(c, "setLabel:", mtl_label_set);
                    }
                    "ObuntuMTLCommandBuffer" => register_command_buffer_methods(c, mtk_view_device),
                    "ObuntuMTLRenderCommandEncoder" => register_render_encoder_methods(c),
                    "ObuntuMTLBlitCommandEncoder" => register_blit_encoder_methods(c),
                    "ObuntuMTLComputeCommandEncoder" => register_compute_encoder_methods(c),
                    "ObuntuMTLLibrary" => {
                        add_m(c, "newFunctionWithName:", mtl_lib_new_fn);
                        add_m(c, "newFunctionWithName:constantValues:error:", mtl_lib_new_fn_err);
                        add_m(c, "functionNames", mtl_lib_fn_names);
                        add_m(c, "device", mtk_view_device);
                        add_m(c, "label", mtl_label_get);
                        add_m(c, "setLabel:", mtl_label_set);
                    }
                    "ObuntuMTLFunction" => {
                        add_m(c, "name", mtl_fn_name);
                        add_m(c, "functionType", mtl_fn_type);
                        add_m(c, "device", mtk_view_device);
                        add_m(c, "label", mtl_label_get);
                        add_m(c, "setLabel:", mtl_label_set);
                    }
                    "ObuntuMTLComputePipelineState" | "ObuntuMTLRenderPipelineState" => {
                        add_m(c, "maxTotalThreadsPerThreadgroup", mtl_cps_max_threads);
                        add_m(c, "threadExecutionWidth", mtl_cps_exec_width);
                        add_m(c, "device", mtk_view_device);
                        add_m(c, "label", mtl_label_get);
                    }
                    "ObuntuCAMetalDrawable" => register_drawable_methods(c),
                    "ObuntuMTLColorAttachmentArray"
                    | "ObuntuMTLPipelineColorAttachmentArray"
                    | "ObuntuMTLVertexAttributeArray"
                    | "ObuntuMTLVertexLayoutArray" => {
                        add_m(c, "objectAtIndexedSubscript:", mtl_array_subscript);
                        add_m(c, "setObject:atIndexedSubscript:", mtl_array_set_subscript);
                    }
                    "MTLCompileOptions" => {
                        add_m(c, "languageVersion", co_lang_ver);
                        add_m(c, "setLanguageVersion:", co_set_lang_ver);
                        add_m(c, "fastMathEnabled", co_fast_math);
                        add_m(c, "setFastMathEnabled:", co_set_fast_math);
                        add_m(c, "preprocessorMacros", co_macros);
                        add_m(c, "setPreprocessorMacros:", co_set_macros);
                    }
                    "MTLTextureDescriptor" => {
                        add_m(c, "pixelFormat", td_fmt);
                        add_m(c, "setPixelFormat:", td_set_fmt);
                        add_m(c, "width", td_w);
                        add_m(c, "setWidth:", td_set_w);
                        add_m(c, "height", td_h);
                        add_m(c, "setHeight:", td_set_h);
                        add_m(c, "depth", td_d);
                        add_m(c, "setDepth:", td_set_d);
                        add_m(c, "mipmapLevelCount", td_mip);
                        add_m(c, "setMipmapLevelCount:", td_set_mip);
                        add_m(c, "sampleCount", td_samples);
                        add_m(c, "setSampleCount:", td_set_samples);
                        add_m(c, "arrayLength", td_arr);
                        add_m(c, "setArrayLength:", td_set_arr);
                        add_m(c, "textureType", td_type);
                        add_m(c, "setTextureType:", td_set_type);
                        add_m(c, "usage", td_usage);
                        add_m(c, "setUsage:", td_set_usage);
                        add_m(c, "storageMode", td_storage);
                        add_m(c, "setStorageMode:", td_set_storage);
                        add_m(c, "cpuCacheMode", td_cpu);
                        add_m(c, "setCpuCacheMode:", td_set_cpu);
                        add_m(c, "hazardTrackingMode", td_hazard);
                        add_m(c, "setHazardTrackingMode:", td_set_hazard);
                        add_m(c, "copyWithZone:", td_copy);
                    }
                    "MTLVertexDescriptor" => {
                        add_m(c, "attributes", vd_attributes);
                        add_m(c, "layouts", vd_layouts);
                        add_m(c, "reset", vd_reset);
                    }
                    "MTLVertexAttributeDescriptor" => {
                        add_m(c, "format", vattr_fmt);
                        add_m(c, "setFormat:", vattr_set_fmt);
                        add_m(c, "offset", vattr_off);
                        add_m(c, "setOffset:", vattr_set_off);
                        add_m(c, "bufferIndex", vattr_bidx);
                        add_m(c, "setBufferIndex:", vattr_set_bidx);
                    }
                    "MTLVertexBufferLayoutDescriptor" => {
                        add_m(c, "stride", vlay_stride);
                        add_m(c, "setStride:", vlay_set_stride);
                        add_m(c, "stepFunction", vlay_step_fn);
                        add_m(c, "setStepFunction:", vlay_set_step_fn);
                        add_m(c, "stepRate", vlay_step_rate);
                        add_m(c, "setStepRate:", vlay_set_step_rate);
                    }
                    "MTLRenderPipelineDescriptor" => {
                        add_m(c, "label", rpd_label);
                        add_m(c, "setLabel:", rpd_set_label);
                        add_m(c, "vertexFunction", rpd_vs);
                        add_m(c, "setVertexFunction:", rpd_set_vs);
                        add_m(c, "fragmentFunction", rpd_fs);
                        add_m(c, "setFragmentFunction:", rpd_set_fs);
                        add_m(c, "vertexDescriptor", rpd_vd);
                        add_m(c, "setVertexDescriptor:", rpd_set_vd);
                        add_m(c, "colorAttachments", rpd_color_attachments);
                        add_m(c, "depthAttachmentPixelFormat", rpd_depth_fmt);
                        add_m(c, "setDepthAttachmentPixelFormat:", rpd_set_depth_fmt);
                        add_m(c, "stencilAttachmentPixelFormat", rpd_stencil_fmt);
                        add_m(c, "setStencilAttachmentPixelFormat:", rpd_set_stencil_fmt);
                        add_m(c, "sampleCount", rpd_samples);
                        add_m(c, "setSampleCount:", rpd_set_samples);
                        add_m(c, "rasterSampleCount", rpd_samples);
                        add_m(c, "setRasterSampleCount:", rpd_set_samples);
                        add_m(c, "isRasterizationEnabled", rpd_rast);
                        add_m(c, "rasterizationEnabled", rpd_rast);
                        add_m(c, "setRasterizationEnabled:", rpd_set_rast);
                        add_m(c, "isAlphaToCoverageEnabled", rpd_a2c);
                        add_m(c, "setAlphaToCoverageEnabled:", rpd_set_a2c);
                        add_m(c, "isAlphaToOneEnabled", rpd_a2o);
                        add_m(c, "setAlphaToOneEnabled:", rpd_set_a2o);
                        add_m(c, "reset", rpd_reset);
                    }
                    "MTLRenderPipelineColorAttachmentDescriptor" => {
                        add_m(c, "pixelFormat", rpca_fmt);
                        add_m(c, "setPixelFormat:", rpca_set_fmt);
                        add_m(c, "isBlendingEnabled", rpca_blend);
                        add_m(c, "blendingEnabled", rpca_blend);
                        add_m(c, "setBlendingEnabled:", rpca_set_blend);
                        add_m(c, "rgbBlendOperation", rpca_rgb_op);
                        add_m(c, "setRgbBlendOperation:", rpca_set_rgb_op);
                        add_m(c, "alphaBlendOperation", rpca_alpha_op);
                        add_m(c, "setAlphaBlendOperation:", rpca_set_alpha_op);
                        add_m(c, "sourceRGBBlendFactor", rpca_src_rgb);
                        add_m(c, "setSourceRGBBlendFactor:", rpca_set_src_rgb);
                        add_m(c, "destinationRGBBlendFactor", rpca_dst_rgb);
                        add_m(c, "setDestinationRGBBlendFactor:", rpca_set_dst_rgb);
                        add_m(c, "sourceAlphaBlendFactor", rpca_src_a);
                        add_m(c, "setSourceAlphaBlendFactor:", rpca_set_src_a);
                        add_m(c, "destinationAlphaBlendFactor", rpca_dst_a);
                        add_m(c, "setDestinationAlphaBlendFactor:", rpca_set_dst_a);
                        add_m(c, "writeMask", rpca_mask);
                        add_m(c, "setWriteMask:", rpca_set_mask);
                    }
                    "MTLRenderPassDescriptor" => {
                        add_m(c, "colorAttachments", rpass_color_attachments);
                        add_m(c, "depthAttachment", rpass_depth_attachment);
                        add_m(c, "stencilAttachment", rpass_stencil_attachment);
                        add_m(c, "setRenderTargetWidth:", rpass_set_rt_w);
                        add_m(c, "setRenderTargetHeight:", rpass_set_rt_h);
                    }
                    "MTLRenderPassColorAttachmentDescriptor" => {
                        add_m(c, "texture", ca_tex);
                        add_m(c, "setTexture:", ca_set_tex);
                        add_m(c, "loadAction", ca_load);
                        add_m(c, "setLoadAction:", ca_set_load);
                        add_m(c, "storeAction", ca_store);
                        add_m(c, "setStoreAction:", ca_set_store);
                        add_m(c, "setClearColor:", ca_set_clear);
                        add_m(c, "resolveTexture", ca_resolve);
                        add_m(c, "setResolveTexture:", ca_set_resolve);
                        add_m(c, "level", ca_level);
                        add_m(c, "setLevel:", ca_set_level);
                        add_m(c, "slice", ca_slice);
                        add_m(c, "setSlice:", ca_set_slice);
                    }
                    "MTLRenderPassDepthAttachmentDescriptor" => {
                        add_m(c, "texture", da_tex);
                        add_m(c, "setTexture:", da_set_tex);
                        add_m(c, "loadAction", da_load);
                        add_m(c, "setLoadAction:", da_set_load);
                        add_m(c, "storeAction", da_store);
                        add_m(c, "setStoreAction:", da_set_store);
                        add_m(c, "setClearDepth:", da_set_clear_depth);
                        add_m(c, "setResolveTexture:", da_set_resolve);
                        add_m(c, "setLevel:", da_set_level);
                        add_m(c, "setSlice:", da_set_slice);
                    }
                    "MTLRenderPassStencilAttachmentDescriptor" => {
                        add_m(c, "texture", sa_tex);
                        add_m(c, "setTexture:", sa_set_tex);
                        add_m(c, "setLoadAction:", sa_set_load);
                        add_m(c, "setStoreAction:", sa_set_store);
                        add_m(c, "setClearStencil:", sa_set_clear_stencil);
                    }
                    "MTLDepthStencilDescriptor" => {
                        add_m(c, "setDepthCompareFunction:", dsd_set_cmp);
                        add_m(c, "setDepthWriteEnabled:", dsd_set_write);
                        add_m(c, "frontFaceStencil", dsd_front);
                        add_m(c, "backFaceStencil", dsd_back);
                        add_m(c, "setFrontFaceStencil:", dsd_set_front);
                        add_m(c, "setBackFaceStencil:", dsd_set_back);
                        add_m(c, "label", mtl_label_get);
                        add_m(c, "setLabel:", mtl_label_set);
                    }
                    "MTLSamplerDescriptor" => {
                        add_m(c, "minFilter", sd_min);
                        add_m(c, "setMinFilter:", sd_set_min);
                        add_m(c, "magFilter", sd_mag);
                        add_m(c, "setMagFilter:", sd_set_mag);
                        add_m(c, "mipFilter", sd_mip);
                        add_m(c, "setMipFilter:", sd_set_mip);
                        add_m(c, "sAddressMode", sd_s);
                        add_m(c, "setSAddressMode:", sd_set_s);
                        add_m(c, "tAddressMode", sd_t);
                        add_m(c, "setTAddressMode:", sd_set_t);
                        add_m(c, "rAddressMode", sd_r);
                        add_m(c, "setRAddressMode:", sd_set_r);
                        add_m(c, "borderColor", sd_border);
                        add_m(c, "setBorderColor:", sd_set_border);
                        add_m(c, "maxAnisotropy", sd_aniso);
                        add_m(c, "setMaxAnisotropy:", sd_set_aniso);
                        add_m(c, "normalizedCoordinates", sd_norm);
                        add_m(c, "setNormalizedCoordinates:", sd_set_norm);
                        add_m(c, "compareFunction", sd_cmp);
                        add_m(c, "setCompareFunction:", sd_set_cmp);
                        add_m_raw(c, "lodMinClamp", sd_lod_min as *const c_void);
                        add_m_raw(c, "setLodMinClamp:", sd_set_lod_min as *const c_void);
                        add_m_raw(c, "lodMaxClamp", sd_lod_max as *const c_void);
                        add_m_raw(c, "setLodMaxClamp:", sd_set_lod_max as *const c_void);
                        add_m(c, "lodAverage", sd_lod_avg);
                        add_m(c, "setLodAverage:", sd_set_lod_avg);
                        add_m(c, "supportArgumentBuffers", sd_arg_bufs);
                        add_m(c, "setSupportArgumentBuffers:", sd_set_arg_bufs);
                        add_m(c, "copyWithZone:", sd_copy);
                        add_m(c, "label", mtl_label_get);
                        add_m(c, "setLabel:", mtl_label_set);
                    }
                    "MTLFunctionConstantValues" => {
                        add_m(c, "setConstantValue:type:atIndex:", fc_set_val_at_index);
                        add_m(c, "setConstantValues:type:withRange:", fc_set_vals_range);
                        add_m(c, "setConstantValue:type:withName:", fc_set_val_with_name);
                        add_m(c, "reset", fc_reset);
                    }
                    "MTKView" => {
                        add_m(c, "device", mtk_view_device);
                    }
                    _ => {}
                }
                if !matches!(name, "MTKView" | "ObuntuMTLDevice") {
                    add_m_raw(c, "dealloc", crate::objc_own::dealloc as *const c_void);
                }
                objc_registerClassPair(c);
                c
            };
            let meta = object_getClass(cls as *const c_void) as usize;
            out.push((name, cls as usize, meta));
        }

        // Attach / wrap CAMetalLayer methods (works whether obuntu-bridge-cg already registered it or not!).
        let ca_metal_existing = objc_getClass(b"CAMetalLayer\0".as_ptr() as *const c_char);
        let ca_metal = if !ca_metal_existing.is_null() {
            ca_metal_existing as *mut ObjcClass
        } else {
            let c = objc_allocateClassPair(ns_obj, b"CAMetalLayer\0".as_ptr() as *const c_char, 0);
            add_m(c, "pixelFormat", mtl_layer_pixel_format);
            add_m(c, "device", mtk_view_device);
            objc_registerClassPair(c);
            c
        };
        class_replaceMethod(ca_metal, intern_sel("nextDrawable"), mtl_layer_next_drawable as *const c_void, std::ptr::null());
        let prev_sz = class_replaceMethod(
            ca_metal,
            intern_sel("setDrawableSize:"),
            cametal_wrap_set_drawable_size as *const c_void,
            std::ptr::null(),
        ) as usize;
        let _ = PREV_CAMETAL_SET_DRAWABLE_SIZE.set(prev_sz);
        let prev_pf = class_replaceMethod(
            ca_metal,
            intern_sel("setPixelFormat:"),
            cametal_wrap_set_pixel_format as *const c_void,
            std::ptr::null(),
        ) as usize;
        let _ = PREV_CAMETAL_SET_PIXEL_FORMAT.set(prev_pf);
        class_addMethod(ca_metal, intern_sel("device"), mtk_view_device as *const c_void, std::ptr::null());
        class_addMethod(ca_metal, intern_sel("pixelFormat"), mtl_layer_pixel_format as *const c_void, std::ptr::null());
        crate::metal_props::register();
        crate::heap::register();

        out
    })
}

/// `MTLCopyAllDevices()` returns an ObjC `NSArray` containing the Vulkan-backed `MTLDevice` ObjC object.
pub extern "C" fn mtl_copy_all_devices() -> *mut c_void {
    let dev = objc_system_default_metal_device();
    let arr_cls = objc_getClass(b"NSMutableArray\0".as_ptr() as *const c_char);
    if !arr_cls.is_null() {
        let arr = objc_alloc_init(arr_cls);
        objc_msgSend(arr, intern_sel("addObject:"), dev as usize, 0, 0, 0);
        if std::env::var_os("OBUNTU_MAC_TRACE_METAL").is_some() {
            eprintln!("[metal-dev] MTLCopyAllDevices -> NSArray(count=1, dev=0x{:x})", dev as usize);
        }
        return arr;
    }
    let _ = std::mem::size_of::<MetalDeviceHandle>();
    dev
}

/// `MTLCopyAllDevicesWithObserver(id<NSObject> *observer, MTLDeviceNotificationHandler handler)`
pub extern "C" fn mtl_copy_all_devices_with_observer(
    out_observer: *mut *mut c_void,
    handler: *const c_void,
) -> *mut c_void {
    let _ = init_metal_objc_classes();
    let obs_cls = objc_getClass(b"ObuntuMTLDeviceObserver\0".as_ptr() as *const c_char);
    let observer = objc_alloc_init(obs_cls);
    if !observer.is_null() {
        metal_store().lock().unwrap().observers.insert(observer as usize, handler as usize);
    }
    if !out_observer.is_null() {
        unsafe { *out_observer = observer; }
    }
    mtl_copy_all_devices()
}

/// `MTLRemoveDeviceObserver(id<NSObject> observer)` removes a previously registered device observer.
pub extern "C" fn mtl_remove_device_observer(observer: *mut c_void) {
    if !observer.is_null() {
        metal_store().lock().unwrap().observers.remove(&(observer as usize));
    }
}

pub fn active_device_observer_count() -> usize {
    metal_store().lock().unwrap().observers.len()
}

pub fn register_metal_objc_symbols(syms: &mut HashMap<&'static str, usize>) {
    let globals = mtl_string_globals();
    syms.insert("_MTLCopyAllDevices", mtl_copy_all_devices as *const () as usize);
    syms.insert("_MTLCopyAllDevicesWithObserver", mtl_copy_all_devices_with_observer as *const () as usize);
    syms.insert("_MTLRemoveDeviceObserver", mtl_remove_device_observer as *const () as usize);
    syms.insert("_MTLCommonCounterSetTimestamp", (&globals.counter_set_timestamp as *const usize) as usize);
    syms.insert("_MTLCommonCounterTimestamp", (&globals.counter_timestamp as *const usize) as usize);
    syms.insert("_MTLDeviceRemovalRequestedNotification", (&globals.device_removal_requested as *const usize) as usize);
    syms.insert("_MTLDeviceWasRemovedNotification", (&globals.device_was_removed as *const usize) as usize);
    static MTK_SRGB: OnceLock<usize> = OnceLock::new();
    let mtk_srgb = MTK_SRGB.get_or_init(|| {
        obuntu_abi_foundation::strings::nsstring_from_str("MTKTextureLoaderOptionSRGB") as usize
    });
    syms.insert("_MTKTextureLoaderOptionSRGB", mtk_srgb as *const usize as usize);
    for &(name, cls, meta) in init_metal_objc_classes() {
        let c_key: &'static str = Box::leak(format!("_OBJC_CLASS_$_{name}").into_boxed_str());
        let m_key: &'static str = Box::leak(format!("_OBJC_METACLASS_$_{name}").into_boxed_str());
        syms.insert(c_key, cls);
        syms.insert(m_key, meta);
    }
}
