//! Direct `libvulkan.so.1` Vulkan 1.3 physical device enumeration, logical device & queue
//! creation (with Dynamic Rendering + Synchronization2), real `VkBuffer`/`VkImage` memory
//! allocation, shared descriptor/pipeline layouts, and NVDEC/VA-API probing.

use crate::vk_sys::*;
use std::ffi::{c_char, c_void, CStr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;

#[derive(Debug, Clone)]
pub struct VulkanDeviceInfo {
    pub name: String,
    pub vendor_id: u32,
    pub device_id: u32,
    pub device_type: &'static str,
    pub api_major: u32,
    pub api_minor: u32,
    pub pipeline_cache_uuid: [u8; 16],
    pub max_sampler_anisotropy: f32,
    pub max_storage_buffer: u32,
    /// Where in a buffer a shader's part of it may start.
    pub storage_buffer_alignment: u32,
    pub max_shared_memory: u32,
    pub max_group_threads: u32,
    pub max_group_size: [u32; 3],
}

#[derive(Debug, Clone)]
pub struct GpuCapabilities {
    pub vulkan_devices: Vec<VulkanDeviceInfo>,
    pub has_nvdec: bool,
    pub has_vaapi: bool,
}

pub struct VulkanBufferAlloc {
    pub buffer: u64,
    pub memory: u64,
    pub size: u64,
    pub mapped: *mut u8,
    /// The memory is an app's own and was never mapped here.
    pub lent: bool,
    /// It had another use before and still holds what that left.
    pub used: bool,
}

unsafe impl Send for VulkanBufferAlloc {}
unsafe impl Sync for VulkanBufferAlloc {}

pub struct VulkanImageAlloc {
    pub image: u64,
    pub memory: u64,
    pub width: u32,
    pub height: u32,
    pub format: u32,
}

/// Loaded Vulkan 1.3 device function pointers for fast, zero-overhead command recording.
#[allow(dead_code)]
pub(crate) struct VkFns {
    pub create_buffer: unsafe extern "C" fn(*mut c_void, *const VkBufferCreateInfo, *const c_void, *mut u64) -> i32,
    pub destroy_buffer: unsafe extern "C" fn(*mut c_void, u64, *const c_void),
    pub get_buffer_mem_reqs: unsafe extern "C" fn(*mut c_void, u64, *mut VkMemoryRequirements),
    pub bind_buffer_mem: unsafe extern "C" fn(*mut c_void, u64, u64, u64) -> i32,
    pub create_image: unsafe extern "C" fn(*mut c_void, *const VkImageCreateInfo, *const c_void, *mut u64) -> i32,
    pub destroy_image: unsafe extern "C" fn(*mut c_void, u64, *const c_void),
    pub get_image_mem_reqs: unsafe extern "C" fn(*mut c_void, u64, *mut VkMemoryRequirements),
    pub bind_image_mem: unsafe extern "C" fn(*mut c_void, u64, u64, u64) -> i32,
    pub create_image_view: unsafe extern "C" fn(*mut c_void, *const VkImageViewCreateInfo, *const c_void, *mut u64) -> i32,
    pub destroy_image_view: unsafe extern "C" fn(*mut c_void, u64, *const c_void),
    pub create_sampler: unsafe extern "C" fn(*mut c_void, *const VkSamplerCreateInfo, *const c_void, *mut u64) -> i32,
    pub destroy_sampler: unsafe extern "C" fn(*mut c_void, u64, *const c_void),
    pub alloc_mem: unsafe extern "C" fn(*mut c_void, *const VkMemoryAllocateInfo, *const c_void, *mut u64) -> i32,
    pub free_mem: unsafe extern "C" fn(*mut c_void, u64, *const c_void),
    pub map_mem: unsafe extern "C" fn(*mut c_void, u64, u64, u64, u32, *mut *mut c_void) -> i32,
    pub unmap_mem: unsafe extern "C" fn(*mut c_void, u64),
    pub create_shader_module: unsafe extern "C" fn(*mut c_void, *const VkShaderModuleCreateInfo, *const c_void, *mut u64) -> i32,
    pub destroy_shader_module: unsafe extern "C" fn(*mut c_void, u64, *const c_void),
    pub create_desc_set_layout: unsafe extern "C" fn(*mut c_void, *const VkDescriptorSetLayoutCreateInfo, *const c_void, *mut u64) -> i32,
    pub destroy_desc_set_layout: unsafe extern "C" fn(*mut c_void, u64, *const c_void),
    pub create_pipeline_layout: unsafe extern "C" fn(*mut c_void, *const VkPipelineLayoutCreateInfo, *const c_void, *mut u64) -> i32,
    pub destroy_pipeline_layout: unsafe extern "C" fn(*mut c_void, u64, *const c_void),
    pub create_desc_pool: unsafe extern "C" fn(*mut c_void, *const VkDescriptorPoolCreateInfo, *const c_void, *mut u64) -> i32,
    pub destroy_desc_pool: unsafe extern "C" fn(*mut c_void, u64, *const c_void),
    pub alloc_desc_sets: unsafe extern "C" fn(*mut c_void, *const VkDescriptorSetAllocateInfo, *mut u64) -> i32,
    pub free_desc_sets: unsafe extern "C" fn(*mut c_void, u64, u32, *const u64) -> i32,
    pub update_desc_sets: unsafe extern "C" fn(*mut c_void, u32, *const VkWriteDescriptorSet, u32, *const c_void),
    pub create_graphics_pipelines: unsafe extern "C" fn(*mut c_void, u64, u32, *const VkGraphicsPipelineCreateInfo, *const c_void, *mut u64) -> i32,
    pub create_compute_pipelines: unsafe extern "C" fn(*mut c_void, u64, u32, *const VkComputePipelineCreateInfo, *const c_void, *mut u64) -> i32,
    pub destroy_pipeline: unsafe extern "C" fn(*mut c_void, u64, *const c_void),
    pub create_pipeline_cache: unsafe extern "C" fn(*mut c_void, *const VkPipelineCacheCreateInfo, *const c_void, *mut u64) -> i32,
    pub destroy_pipeline_cache: unsafe extern "C" fn(*mut c_void, u64, *const c_void),
    pub get_pipeline_cache_data: unsafe extern "C" fn(*mut c_void, u64, *mut usize, *mut c_void) -> i32,
    pub create_cmd_pool: unsafe extern "C" fn(*mut c_void, *const VkCommandPoolCreateInfo, *const c_void, *mut u64) -> i32,
    pub destroy_cmd_pool: unsafe extern "C" fn(*mut c_void, u64, *const c_void),
    pub alloc_cmd_bufs: unsafe extern "C" fn(*mut c_void, *const VkCommandBufferAllocateInfo, *mut *mut c_void) -> i32,
    pub free_cmd_bufs: unsafe extern "C" fn(*mut c_void, u64, u32, *const *mut c_void),
    pub begin_cmd_buf: unsafe extern "C" fn(*mut c_void, *const VkCommandBufferBeginInfo) -> i32,
    pub end_cmd_buf: unsafe extern "C" fn(*mut c_void) -> i32,
    pub create_fence: unsafe extern "C" fn(*mut c_void, *const VkFenceCreateInfo, *const c_void, *mut u64) -> i32,
    pub destroy_fence: unsafe extern "C" fn(*mut c_void, u64, *const c_void),
    pub wait_for_fences: unsafe extern "C" fn(*mut c_void, u32, *const u64, u32, u64) -> i32,
    pub queue_submit: unsafe extern "C" fn(*mut c_void, u32, *const VkSubmitInfo, u64) -> i32,
    pub device_wait_idle: unsafe extern "C" fn(*mut c_void) -> i32,
    pub cmd_pipeline_barrier: unsafe extern "C" fn(*mut c_void, u32, u32, u32, u32, *const c_void, u32, *const c_void, u32, *const VkImageMemoryBarrier),
    pub cmd_copy_buffer: unsafe extern "C" fn(*mut c_void, u64, u64, u32, *const VkBufferCopy),
    pub cmd_copy_buffer_to_image: unsafe extern "C" fn(*mut c_void, u64, u64, u32, u32, *const VkBufferImageCopy),
    pub cmd_copy_image_to_buffer: unsafe extern "C" fn(*mut c_void, u64, u32, u64, u32, *const VkBufferImageCopy),
    pub cmd_clear_color_image: unsafe extern "C" fn(*mut c_void, u64, u32, *const [f32; 4], u32, *const VkImageSubresourceRange),
    pub cmd_clear_depth_stencil_image: unsafe extern "C" fn(*mut c_void, u64, u32, *const VkClearDepthStencilValue, u32, *const VkImageSubresourceRange),
    pub cmd_copy_image: unsafe extern "C" fn(*mut c_void, u64, u32, u64, u32, u32, *const VkImageCopy),
    pub cmd_blit_image: unsafe extern "C" fn(*mut c_void, u64, u32, u64, u32, u32, *const VkImageBlit, u32),
    pub cmd_fill_buffer: unsafe extern "C" fn(*mut c_void, u64, u64, u64, u32),
    pub cmd_begin_rendering: unsafe extern "C" fn(*mut c_void, *const VkRenderingInfo),
    pub cmd_end_rendering: unsafe extern "C" fn(*mut c_void),
    pub cmd_bind_pipeline: unsafe extern "C" fn(*mut c_void, u32, u64),
    pub cmd_bind_desc_sets: unsafe extern "C" fn(*mut c_void, u32, u64, u32, u32, *const u64, u32, *const u32),
    pub cmd_bind_vertex_buffers: unsafe extern "C" fn(*mut c_void, u32, u32, *const u64, *const u64),
    pub cmd_bind_index_buffer: unsafe extern "C" fn(*mut c_void, u64, u64, u32),
    pub cmd_set_viewport: unsafe extern "C" fn(*mut c_void, u32, u32, *const VkViewport),
    pub cmd_set_scissor: unsafe extern "C" fn(*mut c_void, u32, u32, *const VkRect2D),
    pub cmd_set_blend_constants: unsafe extern "C" fn(*mut c_void, *const f32),
    pub cmd_set_depth_bias: unsafe extern "C" fn(*mut c_void, f32, f32, f32),
    pub cmd_set_stencil_reference: unsafe extern "C" fn(*mut c_void, u32, u32),
    pub cmd_set_stencil_compare_mask: unsafe extern "C" fn(*mut c_void, u32, u32),
    pub cmd_set_stencil_write_mask: unsafe extern "C" fn(*mut c_void, u32, u32),
    /// Faces, then the stencil-fail, pass and depth-fail operations, then the comparison.
    pub cmd_set_stencil_op: unsafe extern "C" fn(*mut c_void, u32, u32, u32, u32, u32),
    pub cmd_set_cull_mode: unsafe extern "C" fn(*mut c_void, u32),
    pub cmd_set_front_face: unsafe extern "C" fn(*mut c_void, u32),
    pub cmd_set_primitive_topology: unsafe extern "C" fn(*mut c_void, u32),
    pub cmd_set_depth_test_enable: unsafe extern "C" fn(*mut c_void, u32),
    pub cmd_set_depth_write_enable: unsafe extern "C" fn(*mut c_void, u32),
    pub cmd_set_depth_compare_op: unsafe extern "C" fn(*mut c_void, u32),
    pub cmd_set_stencil_test_enable: unsafe extern "C" fn(*mut c_void, u32),
    pub cmd_draw: unsafe extern "C" fn(*mut c_void, u32, u32, u32, u32),
    pub cmd_draw_indexed: unsafe extern "C" fn(*mut c_void, u32, u32, u32, i32, u32),
    pub cmd_dispatch: unsafe extern "C" fn(*mut c_void, u32, u32, u32),
    /// Argument buffer and offset; the draws also take a count and stride.
    pub cmd_dispatch_indirect: unsafe extern "C" fn(*mut c_void, u64, u64),
    pub cmd_draw_indirect: unsafe extern "C" fn(*mut c_void, u64, u64, u32, u32),
    pub cmd_draw_indexed_indirect: unsafe extern "C" fn(*mut c_void, u64, u64, u32, u32),
}

/// Live Vulkan 1.3 logical device, graphics/compute queue, dynamic rendering, and allocator.
pub struct VulkanContext {
    lib: *mut c_void,
    instance: *mut c_void,
    pub(crate) device: *mut c_void,
    pub queue: *mut c_void,
    pub queue_family_index: u32,
    pub info: VulkanDeviceInfo,
    pub(crate) mem_props: VkPhysicalDeviceMemoryProperties,
    /// Fragment shaders can read barycentric coordinates.
    pub fragment_barycentric: bool,
    /// Hardware anisotropic texture filtering enabled on this device.
    pub sampler_anisotropy: bool,
    /// Asks what an app's memory can be used as, if the driver can use it at all.
    pub(crate) host_pointer_properties: Option<crate::host_memory::HostPointerPropertiesFn>,
    pub(crate) host_memory: std::sync::OnceLock<bool>,
    pub(crate) fns: VkFns,
    pub(crate) cmd_pool: u64,
    pub(crate) desc_set_layout: u64,
    pub(crate) pipeline_layout: u64,
    pub(crate) pipeline_cache: u64,
    pipeline_cache_path: Option<PathBuf>,
    pub(crate) pipeline_cache_dirty: AtomicBool,
    pipeline_cache_builds: AtomicU32,
    pub(crate) desc_pool: u64,
    pub(crate) dummy_buf: VulkanBufferAlloc,
    pub(crate) dummy_img: u64,
    pub(crate) dummy_img_mem: u64,
    pub(crate) dummy_img_view: u64,
    pub(crate) dummy_sampler: u64,
    pub(crate) exec_lock: Mutex<()>,
    pub(crate) spares: crate::spares::Spares,
}

impl VulkanContext {
    /// Bytes of the GPU's own memory.
    pub fn device_local_bytes(&self) -> u64 {
        let heaps = &self.mem_props.memory_heaps[..self.mem_props.memory_heap_count.min(16) as usize];
        heaps.iter().filter(|h| h.flags & 1 != 0).map(|h| h.size).max().unwrap_or(0)
    }
}

unsafe impl Send for VulkanContext {}
unsafe impl Sync for VulkanContext {}

macro_rules! vk_fn {
    ($lib:expr, $name:literal, $ty:ty) => {{
        let sym = dlsym($lib, concat!($name, "\0").as_ptr() as *const c_char);
        if sym.is_null() {
            return Err(format!("missing Vulkan symbol {}", $name));
        }
        std::mem::transmute::<*mut c_void, $ty>(sym)
    }};
}

macro_rules! vk_dev_fn {
    ($get_dev:expr, $dev:expr, $lib:expr, $name:literal, $ty:ty) => {{
        let cname = concat!($name, "\0").as_ptr() as *const c_char;
        let mut sym = $get_dev($dev, cname);
        if sym.is_null() {
            sym = dlsym($lib, cname);
        }
        if sym.is_null() {
            return Err(format!("missing Vulkan device symbol {}", $name));
        }
        std::mem::transmute::<*mut c_void, $ty>(sym)
    }};
}

impl VulkanContext {
    pub fn create() -> Result<Self, String> {
        let lib = unsafe { dlopen(b"libvulkan.so.1\0".as_ptr() as *const c_char, RTLD_LAZY) };
        if lib.is_null() {
            return Err("libvulkan.so.1 not found".into());
        }
        match Self::create_inner(lib) {
            Ok(ctx) => Ok(ctx),
            Err(e) => {
                unsafe { dlclose(lib); }
                Err(e)
            }
        }
    }

    fn create_inner(lib: *mut c_void) -> Result<Self, String> {
        unsafe {
            let vk_create_inst = vk_fn!(lib, "vkCreateInstance", extern "C" fn(*const VkInstanceCreateInfo, *const c_void, *mut *mut c_void) -> i32);
            let vk_destroy_inst = vk_fn!(lib, "vkDestroyInstance", extern "C" fn(*mut c_void, *const c_void));
            let vk_enum_devs = vk_fn!(lib, "vkEnumeratePhysicalDevices", extern "C" fn(*mut c_void, *mut u32, *mut *mut c_void) -> i32);
            let vk_get_props = vk_fn!(lib, "vkGetPhysicalDeviceProperties", extern "C" fn(*mut c_void, *mut VkPhysicalDeviceProperties));
            let vk_get_qf = vk_fn!(lib, "vkGetPhysicalDeviceQueueFamilyProperties", extern "C" fn(*mut c_void, *mut u32, *mut VkQueueFamilyProperties));
            let vk_get_mem = vk_fn!(lib, "vkGetPhysicalDeviceMemoryProperties", extern "C" fn(*mut c_void, *mut VkPhysicalDeviceMemoryProperties));
            let vk_create_dev = vk_fn!(lib, "vkCreateDevice", extern "C" fn(*mut c_void, *const VkDeviceCreateInfo, *const c_void, *mut *mut c_void) -> i32);
            let vk_get_queue = vk_fn!(lib, "vkGetDeviceQueue", extern "C" fn(*mut c_void, u32, u32, *mut *mut c_void));
            let vk_get_dev_proc = vk_fn!(lib, "vkGetDeviceProcAddr", extern "C-unwind" fn(*mut c_void, *const c_char) -> *mut c_void);

            let app = VkApplicationInfo {
                s_type: VK_STRUCTURE_TYPE_APPLICATION_INFO,
                p_next: std::ptr::null(),
                p_application_name: b"obuntu-mac-aot\0".as_ptr() as *const c_char,
                application_version: 1,
                p_engine_name: b"obuntu-bridge-gpu\0".as_ptr() as *const c_char,
                engine_version: 1,
                api_version: VK_MAKE_API_VERSION_1_3,
            };
            let ci = VkInstanceCreateInfo {
                s_type: VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
                p_next: std::ptr::null(),
                flags: 0,
                p_application_info: &app,
                enabled_layer_count: 0,
                pp_enabled_layer_names: std::ptr::null(),
                enabled_extension_count: 0,
                pp_enabled_extension_names: std::ptr::null(),
            };
            let mut instance: *mut c_void = std::ptr::null_mut();
            let rc = vk_create_inst(&ci, std::ptr::null(), &mut instance);
            if rc != 0 || instance.is_null() {
                return Err(format!("vkCreateInstance failed: {rc}"));
            }

            let mut count = 0u32;
            vk_enum_devs(instance, &mut count, std::ptr::null_mut());
            if count == 0 {
                vk_destroy_inst(instance, std::ptr::null());
                return Err("no Vulkan physical devices found".into());
            }
            let mut phys = vec![std::ptr::null_mut(); count as usize];
            vk_enum_devs(instance, &mut count, phys.as_mut_ptr());

            let mut chosen = phys[0];
            let mut chosen_info = read_device_info(vk_get_props, chosen);
            for &dev in &phys {
                let info = read_device_info(vk_get_props, dev);
                if info.device_type == "discrete" {
                    chosen = dev;
                    chosen_info = info;
                    break;
                }
            }

            let mut qf_count = 0u32;
            vk_get_qf(chosen, &mut qf_count, std::ptr::null_mut());
            let mut qfs = vec![std::mem::zeroed::<VkQueueFamilyProperties>(); qf_count as usize];
            vk_get_qf(chosen, &mut qf_count, qfs.as_mut_ptr());
            let qf_idx = qfs
                .iter()
                .position(|q| (q.queue_flags & (VK_QUEUE_GRAPHICS_BIT | VK_QUEUE_COMPUTE_BIT)) == (VK_QUEUE_GRAPHICS_BIT | VK_QUEUE_COMPUTE_BIT) && q.queue_count > 0)
                .or_else(|| qfs.iter().position(|q| (q.queue_flags & VK_QUEUE_GRAPHICS_BIT) != 0 && q.queue_count > 0))
                .unwrap_or(0) as u32;

            let prio = 1.0f32;
            let qci = VkDeviceQueueCreateInfo {
                s_type: VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO,
                p_next: std::ptr::null(),
                flags: 0,
                queue_family_index: qf_idx,
                queue_count: 1,
                p_queue_priorities: &prio,
            };
            // The device is created with every core, 1.1, 1.2 and 1.3 feature it reports, plus the
            // extensions Metal features map to.
            const BARYCENTRIC: &std::ffi::CStr = c"VK_KHR_fragment_shader_barycentric";
            const HOST_MEMORY: &CStr = c"VK_EXT_external_memory_host";
            let vk_enum_ext = vk_fn!(lib, "vkEnumerateDeviceExtensionProperties", extern "C-unwind" fn(*mut c_void, *const c_char, *mut u32, *mut VkExtensionProperties) -> i32);
            let vk_get_features = vk_fn!(lib, "vkGetPhysicalDeviceFeatures2", extern "C" fn(*mut c_void, *mut VkPhysicalDeviceFeatures2));
            let mut ext_count = 0u32;
            vk_enum_ext(chosen, std::ptr::null(), &mut ext_count, std::ptr::null_mut());
            let mut exts: Vec<VkExtensionProperties> = Vec::with_capacity(ext_count as usize);
            if vk_enum_ext(chosen, std::ptr::null(), &mut ext_count, exts.as_mut_ptr()) >= 0 {
                exts.set_len((ext_count as usize).min(exts.capacity()));
            }
            let has_ext = |name: &CStr| exts.iter().any(|e| CStr::from_ptr(e.extension_name.as_ptr()) == name);
            let has_barycentric_ext = has_ext(BARYCENTRIC);
            let has_host_memory = has_ext(HOST_MEMORY);

            let mut bary_feats: VkPhysicalDeviceFragmentShaderBarycentricFeaturesKHR = std::mem::zeroed();
            bary_feats.s_type = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FRAGMENT_SHADER_BARYCENTRIC_FEATURES_KHR;
            let mut v13_feats: VkPhysicalDeviceVulkan13Features = std::mem::zeroed();
            v13_feats.s_type = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES;
            if has_barycentric_ext {
                v13_feats.p_next = &mut bary_feats as *mut _ as *mut c_void;
            }
            let mut feats: VkPhysicalDeviceFeatures2 = std::mem::zeroed();
            feats.s_type = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2;
            let mut v11_feats: VkPhysicalDeviceVulkanFeatures<12> = std::mem::zeroed();
            v11_feats.s_type = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_1_FEATURES;
            v11_feats.p_next = &mut v13_feats as *mut _ as *mut c_void;
            let mut v12_feats: VkPhysicalDeviceVulkanFeatures<47> = std::mem::zeroed();
            v12_feats.s_type = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES;
            v12_feats.p_next = &mut v11_feats as *mut _ as *mut c_void;
            feats.p_next = &mut v12_feats as *mut _ as *mut c_void;
            vk_get_features(chosen, &mut feats);
            if v13_feats.dynamic_rendering == 0 || v13_feats.synchronization2 == 0 {
                vk_destroy_inst(instance, std::ptr::null());
                return Err("the GPU driver lacks Vulkan 1.3 dynamic rendering or synchronization2".into());
            }
            // Bounds-checked buffer access costs speed and Metal does not promise it.
            feats.features[0] = 0;
            let sampler_anisotropy = feats.features[19] != 0;
            let fragment_barycentric = has_barycentric_ext && bary_feats.fragment_shader_barycentric != 0;
            let ext_names: Vec<*const c_char> = fragment_barycentric.then_some(BARYCENTRIC.as_ptr()).into_iter().chain(has_host_memory.then_some(HOST_MEMORY.as_ptr())).collect();

            let dci = VkDeviceCreateInfo {
                s_type: VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,
                p_next: &feats as *const VkPhysicalDeviceFeatures2 as *const c_void,
                flags: 0,
                queue_create_info_count: 1,
                p_queue_create_infos: &qci,
                enabled_layer_count: 0,
                pp_enabled_layer_names: std::ptr::null(),
                enabled_extension_count: ext_names.len() as u32,
                pp_enabled_extension_names: ext_names.as_ptr(),
                p_enabled_features: std::ptr::null(),
            };
            let mut device: *mut c_void = std::ptr::null_mut();
            let drc = vk_create_dev(chosen, &dci, std::ptr::null(), &mut device);
            if drc != 0 || device.is_null() {
                vk_destroy_inst(instance, std::ptr::null());
                return Err(format!("vkCreateDevice failed: {drc}"));
            }
            let mut queue: *mut c_void = std::ptr::null_mut();
            vk_get_queue(device, qf_idx, 0, &mut queue);

            let mut mem_props: VkPhysicalDeviceMemoryProperties = std::mem::zeroed();
            vk_get_mem(chosen, &mut mem_props);

            let ask = has_host_memory.then(|| vk_get_dev_proc(device, c"vkGetMemoryHostPointerPropertiesEXT".as_ptr())).filter(|f| !f.is_null());
            let host_pointer_properties = ask.map(|f| std::mem::transmute::<*mut c_void, crate::host_memory::HostPointerPropertiesFn>(f));
            let fns = VkFns {
                create_buffer: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCreateBuffer", _),
                destroy_buffer: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkDestroyBuffer", _),
                get_buffer_mem_reqs: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkGetBufferMemoryRequirements", _),
                bind_buffer_mem: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkBindBufferMemory", _),
                create_image: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCreateImage", _),
                destroy_image: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkDestroyImage", _),
                get_image_mem_reqs: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkGetImageMemoryRequirements", _),
                bind_image_mem: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkBindImageMemory", _),
                create_image_view: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCreateImageView", _),
                destroy_image_view: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkDestroyImageView", _),
                create_sampler: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCreateSampler", _),
                destroy_sampler: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkDestroySampler", _),
                alloc_mem: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkAllocateMemory", _),
                free_mem: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkFreeMemory", _),
                map_mem: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkMapMemory", _),
                unmap_mem: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkUnmapMemory", _),
                create_shader_module: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCreateShaderModule", _),
                destroy_shader_module: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkDestroyShaderModule", _),
                create_desc_set_layout: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCreateDescriptorSetLayout", _),
                destroy_desc_set_layout: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkDestroyDescriptorSetLayout", _),
                create_pipeline_layout: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCreatePipelineLayout", _),
                destroy_pipeline_layout: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkDestroyPipelineLayout", _),
                create_desc_pool: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCreateDescriptorPool", _),
                destroy_desc_pool: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkDestroyDescriptorPool", _),
                alloc_desc_sets: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkAllocateDescriptorSets", _),
                free_desc_sets: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkFreeDescriptorSets", _),
                update_desc_sets: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkUpdateDescriptorSets", _),
                create_graphics_pipelines: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCreateGraphicsPipelines", _),
                create_compute_pipelines: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCreateComputePipelines", _),
                destroy_pipeline: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkDestroyPipeline", _),
                create_pipeline_cache: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCreatePipelineCache", _),
                destroy_pipeline_cache: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkDestroyPipelineCache", _),
                get_pipeline_cache_data: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkGetPipelineCacheData", _),
                create_cmd_pool: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCreateCommandPool", _),
                destroy_cmd_pool: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkDestroyCommandPool", _),
                alloc_cmd_bufs: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkAllocateCommandBuffers", _),
                free_cmd_bufs: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkFreeCommandBuffers", _),
                begin_cmd_buf: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkBeginCommandBuffer", _),
                end_cmd_buf: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkEndCommandBuffer", _),
                create_fence: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCreateFence", _),
                destroy_fence: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkDestroyFence", _),
                wait_for_fences: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkWaitForFences", _),
                queue_submit: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkQueueSubmit", _),
                device_wait_idle: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkDeviceWaitIdle", _),
                cmd_pipeline_barrier: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCmdPipelineBarrier", _),
                cmd_copy_buffer: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCmdCopyBuffer", _),
                cmd_copy_buffer_to_image: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCmdCopyBufferToImage", _),
                cmd_copy_image_to_buffer: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCmdCopyImageToBuffer", _),
                cmd_clear_color_image: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCmdClearColorImage", _),
                cmd_clear_depth_stencil_image: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCmdClearDepthStencilImage", _),
                cmd_copy_image: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCmdCopyImage", _),
                cmd_blit_image: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCmdBlitImage", _),
                cmd_fill_buffer: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCmdFillBuffer", _),
                cmd_begin_rendering: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCmdBeginRendering", _),
                cmd_end_rendering: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCmdEndRendering", _),
                cmd_bind_pipeline: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCmdBindPipeline", _),
                cmd_bind_desc_sets: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCmdBindDescriptorSets", _),
                cmd_bind_vertex_buffers: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCmdBindVertexBuffers", _),
                cmd_bind_index_buffer: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCmdBindIndexBuffer", _),
                cmd_set_viewport: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCmdSetViewport", _),
                cmd_set_scissor: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCmdSetScissor", _),
                cmd_set_blend_constants: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCmdSetBlendConstants", _),
                cmd_set_depth_bias: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCmdSetDepthBias", _),
                cmd_set_stencil_reference: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCmdSetStencilReference", _),
                cmd_set_stencil_compare_mask: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCmdSetStencilCompareMask", _),
                cmd_set_stencil_write_mask: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCmdSetStencilWriteMask", _),
                cmd_set_stencil_op: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCmdSetStencilOp", _),
                cmd_set_cull_mode: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCmdSetCullMode", _),
                cmd_set_front_face: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCmdSetFrontFace", _),
                cmd_set_primitive_topology: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCmdSetPrimitiveTopology", _),
                cmd_set_depth_test_enable: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCmdSetDepthTestEnable", _),
                cmd_set_depth_write_enable: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCmdSetDepthWriteEnable", _),
                cmd_set_depth_compare_op: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCmdSetDepthCompareOp", _),
                cmd_set_stencil_test_enable: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCmdSetStencilTestEnable", _),
                cmd_draw: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCmdDraw", _),
                cmd_draw_indexed: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCmdDrawIndexed", _),
                cmd_dispatch: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCmdDispatch", _),
                cmd_dispatch_indirect: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCmdDispatchIndirect", _),
                cmd_draw_indirect: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCmdDrawIndirect", _),
                cmd_draw_indexed_indirect: vk_dev_fn!(vk_get_dev_proc, device, lib, "vkCmdDrawIndexedIndirect", _),
            };

            // Command pool
            let cp_ci = VkCommandPoolCreateInfo {
                s_type: VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
                p_next: std::ptr::null(),
                flags: 0x2, // RESET_COMMAND_BUFFER_BIT
                queue_family_index: qf_idx,
            };
            let mut cmd_pool = 0u64;
            let rc = (fns.create_cmd_pool)(device, &cp_ci, std::ptr::null(), &mut cmd_pool);
            if rc != 0 {
                return Err(format!("vkCreateCommandPool failed: {rc}"));
            }

            // Unified descriptor set layout (120 bindings):
            //   0..32   : VS/CS storage buffers (Metal [[buffer(0..31)]])
            //   32..64  : FS storage buffers    (Metal [[buffer(0..31)]])
            //   64..80  : VS/CS sampled images  (Metal [[texture(0..15)]])
            //   80..96  : FS sampled images     (Metal [[texture(0..15)]])
            //   96..104 : VS/CS samplers        (Metal [[sampler(0..7)]])
            //   104..112: FS samplers           (Metal [[sampler(0..7)]])
            //   112..120: CS storage images     (Metal [[texture(0..7)]] write)
            let mut bindings = Vec::with_capacity(120);
            for b in 0..64u32 {
                bindings.push(VkDescriptorSetLayoutBinding {
                    binding: b,
                    descriptor_type: VK_DESCRIPTOR_TYPE_STORAGE_BUFFER,
                    descriptor_count: 1,
                    stage_flags: VK_SHADER_STAGE_ALL,
                    p_immutable_samplers: std::ptr::null(),
                });
            }
            for b in 64..96u32 {
                bindings.push(VkDescriptorSetLayoutBinding {
                    binding: b,
                    descriptor_type: VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE,
                    descriptor_count: 1,
                    stage_flags: VK_SHADER_STAGE_ALL,
                    p_immutable_samplers: std::ptr::null(),
                });
            }
            for b in 96..112u32 {
                bindings.push(VkDescriptorSetLayoutBinding {
                    binding: b,
                    descriptor_type: VK_DESCRIPTOR_TYPE_SAMPLER,
                    descriptor_count: 1,
                    stage_flags: VK_SHADER_STAGE_ALL,
                    p_immutable_samplers: std::ptr::null(),
                });
            }
            for b in 112..120u32 {
                bindings.push(VkDescriptorSetLayoutBinding {
                    binding: b,
                    descriptor_type: VK_DESCRIPTOR_TYPE_STORAGE_IMAGE,
                    descriptor_count: 1,
                    stage_flags: VK_SHADER_STAGE_ALL,
                    p_immutable_samplers: std::ptr::null(),
                });
            }
            let dsl_ci = VkDescriptorSetLayoutCreateInfo {
                s_type: VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
                p_next: std::ptr::null(),
                flags: 0,
                binding_count: bindings.len() as u32,
                p_bindings: bindings.as_ptr(),
            };
            let mut desc_set_layout = 0u64;
            let rc = (fns.create_desc_set_layout)(device, &dsl_ci, std::ptr::null(), &mut desc_set_layout);
            if rc != 0 {
                return Err(format!("vkCreateDescriptorSetLayout failed: {rc}"));
            }

            let pl_ci = VkPipelineLayoutCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
                p_next: std::ptr::null(),
                flags: 0,
                set_layout_count: 1,
                p_set_layouts: &desc_set_layout,
                push_constant_range_count: 0,
                p_push_constant_ranges: std::ptr::null(),
            };
            let mut pipeline_layout = 0u64;
            let rc = (fns.create_pipeline_layout)(device, &pl_ci, std::ptr::null(), &mut pipeline_layout);
            if rc != 0 {
                return Err(format!("vkCreatePipelineLayout failed: {rc}"));
            }

            let pool_sizes = [
                VkDescriptorPoolSize { descriptor_type: VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, descriptor_count: 64 * 256 },
                VkDescriptorPoolSize { descriptor_type: VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE, descriptor_count: 32 * 256 },
                VkDescriptorPoolSize { descriptor_type: VK_DESCRIPTOR_TYPE_SAMPLER, descriptor_count: 16 * 256 },
                VkDescriptorPoolSize { descriptor_type: VK_DESCRIPTOR_TYPE_STORAGE_IMAGE, descriptor_count: 8 * 256 },
            ];
            let dp_ci = VkDescriptorPoolCreateInfo {
                s_type: VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO,
                p_next: std::ptr::null(),
                flags: 0x1, // FREE_DESCRIPTOR_SET_BIT
                max_sets: 256,
                pool_size_count: pool_sizes.len() as u32,
                p_pool_sizes: pool_sizes.as_ptr(),
            };
            let mut desc_pool = 0u64;
            let rc = (fns.create_desc_pool)(device, &dp_ci, std::ptr::null(), &mut desc_pool);
            if rc != 0 {
                return Err(format!("vkCreateDescriptorPool failed: {rc}"));
            }

            // Create dummy buffer, 1x1 image + view, and default sampler so every descriptor slot is valid.
            let dummy_buf = alloc_buffer_raw(&fns, device, &mem_props, 256)?;
            std::ptr::write_bytes(dummy_buf.mapped, 0, 256);

            let dummy_ici = VkImageCreateInfo {
                s_type: VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
                p_next: std::ptr::null(),
                flags: 0,
                image_type: VK_IMAGE_TYPE_2D,
                format: VK_FORMAT_R8G8B8A8_UNORM,
                extent: [1, 1, 1],
                mip_levels: 1,
                array_layers: 1,
                samples: 1,
                tiling: 0,
                usage: VK_IMAGE_USAGE_TRANSFER_DST_BIT | VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_STORAGE_BIT,
                sharing_mode: 0,
                queue_family_index_count: 0,
                p_queue_family_indices: std::ptr::null(),
                initial_layout: VK_IMAGE_LAYOUT_UNDEFINED,
            };
            let mut dummy_img = 0u64;
            let rc = (fns.create_image)(device, &dummy_ici, std::ptr::null(), &mut dummy_img);
            if rc != 0 {
                return Err(format!("dummy vkCreateImage failed: {rc}"));
            }
            let mut ireqs: VkMemoryRequirements = std::mem::zeroed();
            (fns.get_image_mem_reqs)(device, dummy_img, &mut ireqs);
            let imem_idx = find_mem_type(&mem_props, ireqs.memory_type_bits, VK_MEMORY_DEVICE_LOCAL)
                .or_else(|| find_mem_type(&mem_props, ireqs.memory_type_bits, 0))
                .ok_or("no memory type for dummy image")?;
            let iai = VkMemoryAllocateInfo {
                s_type: VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
                p_next: std::ptr::null(),
                allocation_size: ireqs.size,
                memory_type_index: imem_idx,
            };
            let mut dummy_img_mem = 0u64;
            let rc = (fns.alloc_mem)(device, &iai, std::ptr::null(), &mut dummy_img_mem);
            if rc != 0 {
                return Err(format!("dummy image alloc failed: {rc}"));
            }
            let rc = (fns.bind_image_mem)(device, dummy_img, dummy_img_mem, 0);
            if rc != 0 {
                return Err(format!("dummy image bind failed: {rc}"));
            }
            let iv_ci = VkImageViewCreateInfo {
                s_type: VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
                p_next: std::ptr::null(),
                flags: 0,
                image: dummy_img,
                view_type: VK_IMAGE_VIEW_TYPE_2D,
                format: VK_FORMAT_R8G8B8A8_UNORM,
                components: VkComponentMapping { r: 0, g: 0, b: 0, a: 0 },
                subresource_range: VkImageSubresourceRange {
                    aspect_mask: 1,
                    base_mip_level: 0,
                    level_count: 1,
                    base_array_layer: 0,
                    layer_count: 1,
                },
            };
            let mut dummy_img_view = 0u64;
            let rc = (fns.create_image_view)(device, &iv_ci, std::ptr::null(), &mut dummy_img_view);
            if rc != 0 {
                return Err(format!("dummy image view failed: {rc}"));
            }

            let samp_ci = VkSamplerCreateInfo {
                s_type: VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO,
                p_next: std::ptr::null(),
                flags: 0,
                mag_filter: 1,
                min_filter: 1,
                mipmap_mode: 1,
                address_mode_u: 2,
                address_mode_v: 2,
                address_mode_w: 2,
                mip_lod_bias: 0.0,
                anisotropy_enable: 0,
                max_anisotropy: 1.0,
                compare_enable: 0,
                compare_op: 7,
                min_lod: 0.0,
                max_lod: 1000.0,
                border_color: 0,
                unnormalized_coordinates: 0,
            };
            let mut dummy_sampler = 0u64;
            let rc = (fns.create_sampler)(device, &samp_ci, std::ptr::null(), &mut dummy_sampler);
            if rc != 0 {
                return Err(format!("dummy sampler failed: {rc}"));
            }

            // Disk-backed VkPipelineCache keyed by vendor, device, and driver pipelineCacheUUID.
            let pipeline_cache_path = vk_pipeline_cache_path(&chosen_info);
            let initial_cache_blob = pipeline_cache_path
                .as_ref()
                .and_then(|p| std::fs::read(p).ok())
                .unwrap_or_default();
            let mut pipeline_cache = 0u64;
            let pc_ci = VkPipelineCacheCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_CACHE_CREATE_INFO,
                p_next: std::ptr::null(),
                flags: 0,
                initial_data_size: initial_cache_blob.len(),
                p_initial_data: if initial_cache_blob.is_empty() {
                    std::ptr::null()
                } else {
                    initial_cache_blob.as_ptr() as *const c_void
                },
            };
            let _ = (fns.create_pipeline_cache)(device, &pc_ci, std::ptr::null(), &mut pipeline_cache);

            let device_local_bytes = {
                let heaps = &mem_props.memory_heaps[..mem_props.memory_heap_count.min(16) as usize];
                heaps.iter().filter(|h| h.flags & 1 != 0).map(|h| h.size).max().unwrap_or(0)
            };

            let ctx = Self {
                lib,
                instance,
                device,
                queue,
                queue_family_index: qf_idx,
                info: chosen_info,
                mem_props,
                fragment_barycentric,
                sampler_anisotropy,
                host_pointer_properties,
                host_memory: Default::default(),
                fns,
                cmd_pool,
                desc_set_layout,
                pipeline_layout,
                pipeline_cache,
                pipeline_cache_path,
                pipeline_cache_dirty: AtomicBool::new(false),
                pipeline_cache_builds: AtomicU32::new(0),
                desc_pool,
                dummy_buf,
                dummy_img,
                dummy_img_mem,
                dummy_img_view,
                dummy_sampler,
                exec_lock: Mutex::new(()),
                spares: crate::spares::Spares::for_hardware(device_local_bytes),
            };
            // Transition dummy image once to GENERAL so it is always valid for sampling or storage.
            let _ = ctx.transition_image_once(dummy_img, 1, 1, 1, VK_IMAGE_LAYOUT_UNDEFINED, VK_IMAGE_LAYOUT_GENERAL);
            Ok(ctx)
        }
    }

    /// Record that a new Vulkan pipeline was compiled into the cache and periodically flush
    /// to disk (so even apps exiting via `_exit` persist their compiled pipeline cache).
    pub(crate) fn note_pipeline_built(&self) {
        if self.pipeline_cache == 0 || self.pipeline_cache_path.is_none() {
            return;
        }
        self.pipeline_cache_dirty.store(true, Ordering::Release);
        let n = self.pipeline_cache_builds.fetch_add(1, Ordering::Relaxed) + 1;
        if n == 1 || n == 4 || n == 16 || n % 32 == 0 {
            self.flush_pipeline_cache();
        }
    }

    /// Persist the Vulkan pipeline cache to disk atomically when new pipelines were compiled.
    pub fn flush_pipeline_cache(&self) {
        if self.pipeline_cache == 0 || !self.pipeline_cache_dirty.swap(false, Ordering::AcqRel) {
            return;
        }
        let Some(path) = self.pipeline_cache_path.as_ref() else { return };
        let mut size = 0usize;
        let rc = unsafe { (self.fns.get_pipeline_cache_data)(self.device, self.pipeline_cache, &mut size, std::ptr::null_mut()) };
        if rc != 0 || size == 0 || size > (128 << 20) {
            return;
        }
        let mut data = vec![0u8; size];
        let rc = unsafe { (self.fns.get_pipeline_cache_data)(self.device, self.pipeline_cache, &mut size, data.as_mut_ptr() as *mut c_void) };
        if rc != 0 || size == 0 {
            return;
        }
        data.truncate(size);
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let tmp = path.with_extension(format!("bin.tmp.{}", std::process::id()));
        if std::fs::write(&tmp, &data).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
    }

    pub(crate) fn find_memory_type(&self, type_bits: u32, required: u32) -> Option<u32> {
        find_mem_type(&self.mem_props, type_bits, required)
    }

    /// Allocate a real host-visible coherent `VkBuffer` and map its memory.
    pub fn create_buffer(&self, size: u64) -> Result<VulkanBufferAlloc, String> {
        let room = crate::spares::room(size);
        if let Some(kept) = self.spares.buffer(room) {
            return Ok(kept);
        }
        let made = || unsafe { alloc_buffer_raw(&self.fns, self.device, &self.mem_props, room) };
        made().or_else(|e| if self.free_spares() { made() } else { Err(e) })
    }

    /// Done with a buffer no GPU work uses any more: kept for the next one its size, or freed.
    pub fn destroy_buffer(&self, alloc: VulkanBufferAlloc) {
        if let Err(alloc) = self.spares.keep_buffer(VulkanBufferAlloc { used: true, ..alloc }) {
            self.free_buffer(&alloc);
        }
    }

    pub(crate) fn free_buffer(&self, alloc: &VulkanBufferAlloc) {
        unsafe {
            if !alloc.lent {
                (self.fns.unmap_mem)(self.device, alloc.memory);
            }
            (self.fns.destroy_buffer)(self.device, alloc.buffer, std::ptr::null());
            (self.fns.free_mem)(self.device, alloc.memory, std::ptr::null());
        }
    }

    /// Allocate a real 2D device-local `VkImage` texture.
    pub fn create_image_2d(&self, width: u32, height: u32) -> Result<VulkanImageAlloc, String> {
        let (w, h) = (width.max(1), height.max(1));
        unsafe {
            let ici = VkImageCreateInfo {
                s_type: VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
                p_next: std::ptr::null(),
                flags: 0,
                image_type: VK_IMAGE_TYPE_2D,
                format: VK_FORMAT_R8G8B8A8_UNORM,
                extent: [w, h, 1],
                mip_levels: 1,
                array_layers: 1,
                samples: 1,
                tiling: 0,
                usage: VK_IMAGE_USAGE_TRANSFER_SRC_BIT
                    | VK_IMAGE_USAGE_TRANSFER_DST_BIT
                    | VK_IMAGE_USAGE_SAMPLED_BIT
                    | VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT,
                sharing_mode: 0,
                queue_family_index_count: 0,
                p_queue_family_indices: std::ptr::null(),
                initial_layout: VK_IMAGE_LAYOUT_UNDEFINED,
            };
            let mut image = 0u64;
            let rc = (self.fns.create_image)(self.device, &ici, std::ptr::null(), &mut image);
            if rc != 0 {
                return Err(format!("vkCreateImage failed: {rc}"));
            }
            let mut reqs: VkMemoryRequirements = std::mem::zeroed();
            (self.fns.get_image_mem_reqs)(self.device, image, &mut reqs);
            let mem_idx = self
                .find_memory_type(reqs.memory_type_bits, VK_MEMORY_DEVICE_LOCAL)
                .or_else(|| self.find_memory_type(reqs.memory_type_bits, 0))
                .ok_or("no Vulkan memory type for image")?;
            let ai = VkMemoryAllocateInfo {
                s_type: VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
                p_next: std::ptr::null(),
                allocation_size: reqs.size,
                memory_type_index: mem_idx,
            };
            let mut memory = 0u64;
            let arc = (self.fns.alloc_mem)(self.device, &ai, std::ptr::null(), &mut memory);
            if arc != 0 {
                (self.fns.destroy_image)(self.device, image, std::ptr::null());
                return Err(format!("vkAllocateMemory image failed: {arc}"));
            }
            let brc = (self.fns.bind_image_mem)(self.device, image, memory, 0);
            if brc != 0 {
                (self.fns.destroy_image)(self.device, image, std::ptr::null());
                (self.fns.free_mem)(self.device, memory, std::ptr::null());
                return Err(format!("vkBindImageMemory failed: {brc}"));
            }
            Ok(VulkanImageAlloc {
                image,
                memory,
                width: w,
                height: h,
                format: VK_FORMAT_R8G8B8A8_UNORM,
            })
        }
    }

    pub fn destroy_image(&self, alloc: &VulkanImageAlloc) {
        unsafe {
            (self.fns.destroy_image)(self.device, alloc.image, std::ptr::null());
            (self.fns.free_mem)(self.device, alloc.memory, std::ptr::null());
        }
    }
}

pub(crate) fn find_mem_type(mem_props: &VkPhysicalDeviceMemoryProperties, type_bits: u32, required: u32) -> Option<u32> {
    for i in 0..mem_props.memory_type_count.min(32) {
        if (type_bits & (1 << i)) != 0 && (mem_props.memory_types[i as usize].property_flags & required) == required {
            return Some(i);
        }
    }
    None
}

impl VkBufferCreateInfo {
    /// For anything Metal does with buffers.
    pub(crate) fn of(size: u64) -> VkBufferCreateInfo {
        VkBufferCreateInfo {
            s_type: VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO,
            p_next: std::ptr::null(),
            flags: 0,
            size,
            usage: VK_BUFFER_USAGE_TRANSFER_SRC_BIT
                | VK_BUFFER_USAGE_TRANSFER_DST_BIT
                | VK_BUFFER_USAGE_UNIFORM_BUFFER_BIT
                | VK_BUFFER_USAGE_STORAGE_BUFFER_BIT
                | VK_BUFFER_USAGE_INDEX_BUFFER_BIT
                | VK_BUFFER_USAGE_VERTEX_BUFFER_BIT
                | VK_BUFFER_USAGE_INDIRECT_BUFFER_BIT,
            sharing_mode: 0,
            queue_family_index_count: 0,
            p_queue_family_indices: std::ptr::null(),
        }
    }
}

unsafe fn alloc_buffer_raw(
    fns: &VkFns,
    device: *mut c_void,
    mem_props: &VkPhysicalDeviceMemoryProperties,
    size: u64,
) -> Result<VulkanBufferAlloc, String> {
    let size = size.max(16);
    let bci = VkBufferCreateInfo::of(size);
    unsafe {
        let mut buffer = 0u64;
        let rc = (fns.create_buffer)(device, &bci, std::ptr::null(), &mut buffer);
        if rc != 0 {
            return Err(format!("vkCreateBuffer failed: {rc}"));
        }

        let mut reqs: VkMemoryRequirements = std::mem::zeroed();
        (fns.get_buffer_mem_reqs)(device, buffer, &mut reqs);
        // An app's side of a buffer is ordinary memory on a Mac, as quick to read as to write.
        // Without a CPU cache in front of it, reading takes tens of times as long.
        let mem_idx = find_mem_type(mem_props, reqs.memory_type_bits, VK_MEMORY_HOST_VISIBLE_COHERENT | VK_MEMORY_HOST_CACHED)
            .or_else(|| find_mem_type(mem_props, reqs.memory_type_bits, VK_MEMORY_HOST_VISIBLE_COHERENT))
            .ok_or("no host-visible Vulkan memory type")?;
        let ai = VkMemoryAllocateInfo {
            s_type: VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
            p_next: std::ptr::null(),
            allocation_size: reqs.size,
            memory_type_index: mem_idx,
        };
        let mut memory = 0u64;
        let arc = (fns.alloc_mem)(device, &ai, std::ptr::null(), &mut memory);
        if arc != 0 {
            (fns.destroy_buffer)(device, buffer, std::ptr::null());
            return Err(format!("vkAllocateMemory failed: {arc}"));
        }
        let brc = (fns.bind_buffer_mem)(device, buffer, memory, 0);
        if brc != 0 {
            (fns.destroy_buffer)(device, buffer, std::ptr::null());
            (fns.free_mem)(device, memory, std::ptr::null());
            return Err(format!("vkBindBufferMemory failed: {brc}"));
        }
        let mut mapped: *mut c_void = std::ptr::null_mut();
        let mrc = (fns.map_mem)(device, memory, 0, size, 0, &mut mapped);
        if mrc != 0 {
            (fns.destroy_buffer)(device, buffer, std::ptr::null());
            (fns.free_mem)(device, memory, std::ptr::null());
            return Err(format!("vkMapMemory failed: {mrc}"));
        }
        Ok(VulkanBufferAlloc {
            buffer,
            memory,
            size,
            mapped: mapped as *mut u8,
            lent: false,
            used: false,
        })
    }
}

impl Drop for VulkanContext {
    fn drop(&mut self) {
        unsafe {
            let _ = (self.fns.device_wait_idle)(self.device);
            self.flush_pipeline_cache();
            if self.pipeline_cache != 0 {
                (self.fns.destroy_pipeline_cache)(self.device, self.pipeline_cache, std::ptr::null());
            }
            (self.fns.destroy_sampler)(self.device, self.dummy_sampler, std::ptr::null());
            (self.fns.destroy_image_view)(self.device, self.dummy_img_view, std::ptr::null());
            (self.fns.destroy_image)(self.device, self.dummy_img, std::ptr::null());
            (self.fns.free_mem)(self.device, self.dummy_img_mem, std::ptr::null());
            self.free_spares();
            self.free_buffer(&self.dummy_buf);
            (self.fns.destroy_desc_pool)(self.device, self.desc_pool, std::ptr::null());
            (self.fns.destroy_pipeline_layout)(self.device, self.pipeline_layout, std::ptr::null());
            (self.fns.destroy_desc_set_layout)(self.device, self.desc_set_layout, std::ptr::null());
            (self.fns.destroy_cmd_pool)(self.device, self.cmd_pool, std::ptr::null());

            let ddev = dlsym(self.lib, b"vkDestroyDevice\0".as_ptr() as *const c_char);
            if !ddev.is_null() && !self.device.is_null() {
                let f: extern "C" fn(*mut c_void, *const c_void) = std::mem::transmute(ddev);
                f(self.device, std::ptr::null());
            }
            let dinst = dlsym(self.lib, b"vkDestroyInstance\0".as_ptr() as *const c_char);
            if !dinst.is_null() && !self.instance.is_null() {
                let f: extern "C" fn(*mut c_void, *const c_void) = std::mem::transmute(dinst);
                f(self.instance, std::ptr::null());
            }
            if !self.lib.is_null() {
                dlclose(self.lib);
            }
        }
    }
}

unsafe fn read_device_info(
    vk_get_props: extern "C" fn(*mut c_void, *mut VkPhysicalDeviceProperties),
    dev: *mut c_void,
) -> VulkanDeviceInfo {
    let mut props: VkPhysicalDeviceProperties = unsafe { std::mem::zeroed() };
    vk_get_props(dev, &mut props);
    let name = unsafe { CStr::from_ptr(props.device_name.as_ptr() as *const c_char) }
        .to_string_lossy()
        .into_owned();
    let device_type = match props.device_type {
        1 => "integrated",
        2 => "discrete",
        3 => "virtual",
        4 => "cpu",
        _ => "other",
    };
    // A `u32` of `VkPhysicalDeviceLimits`, which is 8-aligned and so starts 4 bytes in.
    let limit = |offset: usize| {
        let at = 4 + offset;
        u32::from_ne_bytes(props._limits_and_sparse[at..at + 4].try_into().unwrap())
    };
    let limit_f32 = |offset: usize| {
        let at = 4 + offset;
        f32::from_ne_bytes(props._limits_and_sparse[at..at + 4].try_into().unwrap())
    };
    VulkanDeviceInfo {
        max_storage_buffer: limit(28),
        storage_buffer_alignment: limit(328).max(1),
        max_shared_memory: limit(216),
        max_group_threads: limit(232),
        max_group_size: [limit(236), limit(240), limit(244)],
        pipeline_cache_uuid: props.pipeline_cache_uuid,
        max_sampler_anisotropy: limit_f32(272).clamp(1.0, 16.0),
        name,
        vendor_id: props.vendor_id,
        device_id: props.device_id,
        device_type,
        api_major: (props.api_version >> 22) & 0x7f,
        api_minor: (props.api_version >> 12) & 0x3ff,
    }
}

fn vk_pipeline_cache_path(info: &VulkanDeviceInfo) -> Option<PathBuf> {
    if matches!(std::env::var("OBUNTU_MAC_VK_CACHE").as_deref(), Ok("0" | "false" | "off")) {
        return None;
    }
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    let mut uuid_hex = String::with_capacity(32);
    for b in info.pipeline_cache_uuid {
        use std::fmt::Write;
        let _ = write!(&mut uuid_hex, "{b:02x}");
    }
    Some(base.join("obuntu-mac-aot").join("vk-pipeline-cache").join(format!(
        "{:04x}-{:04x}-{uuid_hex}.bin",
        info.vendor_id, info.device_id
    )))
}

pub fn probe_gpu_capabilities() -> GpuCapabilities {
    GpuCapabilities {
        vulkan_devices: enumerate_vulkan_devices().unwrap_or_default(),
        has_nvdec: probe_lib(b"libnvcuvid.so.1\0"),
        has_vaapi: probe_lib(b"libva.so.2\0"),
    }
}

fn probe_lib(name: &[u8]) -> bool {
    let h = unsafe { dlopen(name.as_ptr() as *const c_char, RTLD_LAZY) };
    if h.is_null() {
        false
    } else {
        unsafe { dlclose(h); }
        true
    }
}

fn enumerate_vulkan_devices() -> Result<Vec<VulkanDeviceInfo>, String> {
    let lib = unsafe { dlopen(b"libvulkan.so.1\0".as_ptr() as *const c_char, RTLD_LAZY) };
    if lib.is_null() {
        return Err("libvulkan.so.1 not found".into());
    }
    unsafe {
        let vk_create_inst = vk_fn!(lib, "vkCreateInstance", extern "C" fn(*const VkInstanceCreateInfo, *const c_void, *mut *mut c_void) -> i32);
        let vk_destroy_inst = vk_fn!(lib, "vkDestroyInstance", extern "C" fn(*mut c_void, *const c_void));
        let vk_enum_devs = vk_fn!(lib, "vkEnumeratePhysicalDevices", extern "C" fn(*mut c_void, *mut u32, *mut *mut c_void) -> i32);
        let vk_get_props = vk_fn!(lib, "vkGetPhysicalDeviceProperties", extern "C" fn(*mut c_void, *mut VkPhysicalDeviceProperties));
        let app = VkApplicationInfo {
            s_type: VK_STRUCTURE_TYPE_APPLICATION_INFO,
            p_next: std::ptr::null(),
            p_application_name: b"obuntu-mac-aot\0".as_ptr() as *const c_char,
            application_version: 1,
            p_engine_name: b"obuntu-bridge-gpu\0".as_ptr() as *const c_char,
            engine_version: 1,
            api_version: VK_MAKE_API_VERSION_1_3,
        };
        let ci = VkInstanceCreateInfo {
            s_type: VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
            p_next: std::ptr::null(),
            flags: 0,
            p_application_info: &app,
            enabled_layer_count: 0,
            pp_enabled_layer_names: std::ptr::null(),
            enabled_extension_count: 0,
            pp_enabled_extension_names: std::ptr::null(),
        };
        let mut instance: *mut c_void = std::ptr::null_mut();
        let rc = vk_create_inst(&ci, std::ptr::null(), &mut instance);
        if rc != 0 || instance.is_null() {
            dlclose(lib);
            return Err(format!("vkCreateInstance: {rc}"));
        }
        let mut count = 0u32;
        vk_enum_devs(instance, &mut count, std::ptr::null_mut());
        let mut phys = vec![std::ptr::null_mut(); count as usize];
        if count > 0 {
            vk_enum_devs(instance, &mut count, phys.as_mut_ptr());
        }
        let out = phys
            .into_iter()
            .take(count as usize)
            .map(|d| read_device_info(vk_get_props, d))
            .collect();
        vk_destroy_inst(instance, std::ptr::null());
        dlclose(lib);
        Ok(out)
    }
}

#[cfg(test)]
mod pipeline_cache_tests {
    use super::*;
    use crate::vk_exec::SamplerSpec;
    use std::sync::Arc;

    #[test]
    fn vulkan_pipeline_cache_and_anisotropic_sampler_work() {
        let Ok(ctx) = VulkanContext::create() else { return };
        let ctx = Arc::new(ctx);
        assert!(ctx.info.max_sampler_anisotropy >= 1.0 && ctx.info.max_sampler_anisotropy <= 16.0);
        // Pipeline cache handle is created on any compliant Vulkan 1.3 driver.
        assert_ne!(ctx.pipeline_cache, 0, "VkPipelineCache must be initialized");
        let spec = SamplerSpec {
            max_anisotropy: 8.0,
            ..Default::default()
        };
        let samp = ctx.create_sampler(&spec).expect("anisotropic sampler creation failed");
        assert_ne!(samp.sampler, 0);
    }
}
