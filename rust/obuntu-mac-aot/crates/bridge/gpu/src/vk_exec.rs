//! Vulkan 1.3 execution engine: Dynamic Rendering (`vkCmdBeginRendering`/`vkCmdEndRendering`),
//! shader modules, graphics/compute pipelines, descriptor sets, staging uploads/readbacks,
//! blit/copy/mipmap operations, and synchronized queue submissions.

use crate::fmt::{pixel_format_info, PixelKind};
use crate::spares::SpareImage;
use crate::vk_sys::*;
use crate::vulkan::{VulkanBufferAlloc, VulkanContext};
use std::ffi::{c_char, c_void};
use std::sync::{Arc, Mutex};

pub const MAX_STAGE_BUFFERS: usize = 32;
pub const MAX_STAGE_TEXTURES: usize = 16;
pub const MAX_STAGE_SAMPLERS: usize = 8;

/// Full Vulkan 1.3 texture allocation (`VkImage` + `VkDeviceMemory` + `VkImageView` + layout state).
pub struct VulkanImageFull {
    pub image: u64,
    pub memory: u64,
    pub view: u64,
    pub sample_view: u64,
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub mip_levels: u32,
    pub array_layers: u32,
    pub sample_count: u32,
    pub vk_format: u32,
    pub mtl_format: u32,
    pub bytes_per_pixel: u32,
    pub aspect: u32,
    pub is_bgra: bool,
    pub layout: Mutex<u32>,
    bytes: u64,
    /// It was another texture before; what that left is wiped before anything is done with it.
    used: bool,
    ctx: Arc<VulkanContext>,
}

unsafe impl Send for VulkanImageFull {}
unsafe impl Sync for VulkanImageFull {}

/// A shader's copy of part of an app's buffer.
struct Copied {
    from: *mut u8,
    before: Vec<u8>,
    at: *const u8,
}
/// Buffers for one piece of GPU work.
#[derive(Default)]
struct Temps {
    buffers: Vec<VulkanBufferAlloc>,
    copies: Vec<Copied>,
}
impl Temps {
    fn push(&mut self, b: VulkanBufferAlloc) {
        self.buffers.push(b);
    }
    /// Puts what the shaders changed in their copies where the app looks for it, and nothing
    /// else: the rest of a buffer may have been written to in the meantime.
    fn write_back(&self) {
        for c in &self.copies {
            let after = unsafe { std::slice::from_raw_parts(c.at, c.before.len()) };
            if after == &c.before[..] {
                continue;
            }
            for (i, (new, old)) in after.iter().zip(&c.before).enumerate() {
                if new != old {
                    unsafe { *c.from.add(i) = *new };
                }
            }
        }
    }
}

impl Drop for VulkanImageFull {
    fn drop(&mut self) {
        let shape = [self.width, self.height, self.mtl_format, self.mip_levels, self.array_layers, self.sample_count];
        let spare = SpareImage { image: self.image, memory: self.memory, view: self.view, sample_view: self.sample_view, bytes: self.bytes };
        for old in self.ctx.spares.keep_image(shape, spare) {
            self.ctx.free_spare_image(&old);
        }
    }
}

/// Vulkan `VkSampler` wrapper with RAII cleanup.
pub struct VulkanSampler {
    pub sampler: u64,
    ctx: Arc<VulkanContext>,
}

unsafe impl Send for VulkanSampler {}
unsafe impl Sync for VulkanSampler {}

impl Drop for VulkanSampler {
    fn drop(&mut self) {
        unsafe {
            (self.ctx.fns.destroy_sampler)(self.ctx.device, self.sampler, std::ptr::null());
        }
    }
}

#[derive(Clone, Debug)]
pub struct SamplerSpec {
    pub min_filter: u32,
    pub mag_filter: u32,
    pub mip_filter: u32,
    pub s_address: u32,
    pub t_address: u32,
    pub r_address: u32,
    pub border_color: u32,
    pub max_anisotropy: f32,
    pub lod_min: f32,
    pub lod_max: f32,
    pub compare_enable: bool,
    pub compare_op: u32,
    pub normalized_coords: bool,
}

impl Default for SamplerSpec {
    fn default() -> Self {
        Self {
            min_filter: 1,
            mag_filter: 1,
            mip_filter: 1,
            s_address: 2,
            t_address: 2,
            r_address: 2,
            border_color: 0,
            max_anisotropy: 1.0,
            lod_min: 0.0,
            lod_max: 1000.0,
            compare_enable: false,
            compare_op: 7,
            normalized_coords: true,
        }
    }
}

#[derive(Clone, Debug)]
pub struct VertexBindingSpec {
    pub binding: u32,
    pub stride: u32,
    pub input_rate: u32,
}

#[derive(Clone, Debug)]
pub struct VertexAttrSpec {
    pub location: u32,
    pub binding: u32,
    pub vk_format: u32,
    pub offset: u32,
}

#[derive(Clone, Debug)]
pub struct ColorAttachmentBlendSpec {
    pub vk_format: u32,
    pub blend_enable: bool,
    pub src_color: u32,
    pub dst_color: u32,
    pub color_op: u32,
    pub src_alpha: u32,
    pub dst_alpha: u32,
    pub alpha_op: u32,
    pub write_mask: u32,
}

impl Default for ColorAttachmentBlendSpec {
    fn default() -> Self {
        Self {
            vk_format: VK_FORMAT_B8G8R8A8_UNORM,
            blend_enable: false,
            src_color: 1,
            dst_color: 0,
            color_op: 0,
            src_alpha: 1,
            dst_alpha: 0,
            alpha_op: 0,
            write_mask: 0xF,
        }
    }
}

#[derive(Clone, Debug)]
pub struct GraphicsPipelineSpec {
    pub vs_spirv: Vec<u32>,
    pub fs_spirv: Option<Vec<u32>>,
    pub color_attachments: Vec<ColorAttachmentBlendSpec>,
    pub depth_vk_format: u32,
    pub stencil_vk_format: u32,
    pub sample_count: u32,
    pub rasterization_enabled: bool,
    pub alpha_to_coverage: bool,
    pub alpha_to_one: bool,
    pub vertex_bindings: Vec<VertexBindingSpec>,
    pub vertex_attrs: Vec<VertexAttrSpec>,
    pub topology: u32,
    /// Only the edges of triangles, and depths out of range kept at its ends.
    pub raster: Raster,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Raster {
    pub lines: bool,
    pub clamps: bool,
}

#[derive(Clone)]
pub enum BufferBind {
    Vk { buffer: u64, offset: u64, range: u64, mapped: usize },
    Inline(Vec<u8>),
}

#[derive(Clone)]
pub struct StageBindingsExec {
    pub buffers: [Option<BufferBind>; MAX_STAGE_BUFFERS],
    pub textures: [Option<Arc<VulkanImageFull>>; MAX_STAGE_TEXTURES],
    pub samplers: [Option<Arc<VulkanSampler>>; MAX_STAGE_SAMPLERS],
}

impl Default for StageBindingsExec {
    fn default() -> Self {
        Self {
            buffers: std::array::from_fn(|_| None),
            textures: std::array::from_fn(|_| None),
            samplers: std::array::from_fn(|_| None),
        }
    }
}

/// The stencil test of one face (Metal and Vulkan number the comparisons and operations
/// alike).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StencilFace {
    pub fail_op: u32,
    pub depth_fail_op: u32,
    pub pass_op: u32,
    pub compare_op: u32,
    pub read_mask: u32,
    pub write_mask: u32,
}

impl Default for StencilFace {
    fn default() -> Self {
        Self { fail_op: 0, depth_fail_op: 0, pass_op: 0, compare_op: 7, read_mask: !0, write_mask: !0 }
    }
}

#[derive(Clone, Debug)]
pub struct DepthStencilExec {
    pub depth_test_enable: bool,
    pub depth_write_enable: bool,
    pub depth_compare_op: u32,
    pub stencil_test_enable: bool,
    pub front: StencilFace,
    pub back: StencilFace,
}

impl Default for DepthStencilExec {
    fn default() -> Self {
        Self {
            depth_test_enable: false,
            depth_write_enable: false,
            depth_compare_op: 7,
            stencil_test_enable: false,
            front: StencilFace::default(),
            back: StencilFace::default(),
        }
    }
}

#[derive(Clone)]
pub enum DrawKind {
    Direct {
        vertex_start: u32,
        vertex_count: u32,
        instance_count: u32,
        base_instance: u32,
    },
    Indexed {
        index_buffer: u64,
        index_offset: u64,
        index_type: u32, // 0 = UINT16, 1 = UINT32
        index_count: u32,
        instance_count: u32,
        base_vertex: i32,
        base_instance: u32,
    },
    /// Counts read by the GPU from a buffer; Metal's and Vulkan's layouts are the same.
    Indirect { arguments: u64, offset: u64 },
    IndexedIndirect { index_buffer: u64, index_offset: u64, index_type: u32, arguments: u64, offset: u64 },
}

/// How many threadgroups a dispatch runs.
#[derive(Clone, Copy, Debug)]
pub enum Groups {
    Direct([u32; 3]),
    Indirect { arguments: u64, offset: u64 },
}

#[derive(Clone)]
pub struct DrawCallExec {
    pub pipeline: u64,
    pub topology: u32,
    pub vertex_bindings: Vec<u32>,
    pub viewport: [f32; 6], // x, y, w, h, znear, zfar
    pub scissor: [u32; 4],  // x, y, w, h
    pub cull_mode: u32,
    pub front_face: u32,
    pub blend_color: [f32; 4],
    pub depth_bias: [f32; 3],
    /// Reference values of the front and back faces.
    pub stencil_ref: [u32; 2],
    pub depth_stencil: DepthStencilExec,
    pub vs: StageBindingsExec,
    pub fs: StageBindingsExec,
    pub kind: DrawKind,
}

#[derive(Clone)]
pub struct ColorAttachmentExec {
    pub image: Arc<VulkanImageFull>,
    pub resolve_image: Option<Arc<VulkanImageFull>>,
    pub load_op: u32,
    pub store_op: u32,
    pub clear_color: [f32; 4],
}

#[derive(Clone)]
pub struct DepthAttachmentExec {
    pub image: Arc<VulkanImageFull>,
    pub load_op: u32,
    pub store_op: u32,
    pub clear_depth: f32,
    pub clear_stencil: u32,
    /// The pass uses the image's stencil, with these load and store operations.
    pub stencil: Option<(u32, u32)>,
}

pub struct RenderPassExec {
    pub width: u32,
    pub height: u32,
    pub color_attachments: Vec<ColorAttachmentExec>,
    pub depth_attachment: Option<DepthAttachmentExec>,
    pub draws: Vec<DrawCallExec>,
}

#[derive(Clone)]
pub struct ComputeDispatchExec {
    pub pipeline: u64,
    pub groups: Groups,
    pub bindings: StageBindingsExec,
}

impl VulkanContext {
    pub(crate) fn destroy_image_full_raw(&self, image: u64, view: u64, memory: u64) {
        unsafe {
            if view != 0 {
                (self.fns.destroy_image_view)(self.device, view, std::ptr::null());
            }
            if image != 0 {
                (self.fns.destroy_image)(self.device, image, std::ptr::null());
            }
            if memory != 0 {
                (self.fns.free_mem)(self.device, memory, std::ptr::null());
            }
        }
    }

    /// Create a full Vulkan 1.3 2D/array image with `VkImageView` ready for rendering, sampling, and blits.
    pub fn create_image_full(
        self: &Arc<Self>,
        width: u32,
        height: u32,
        depth: u32,
        mtl_format: u32,
        mip_levels: u32,
        array_layers: u32,
        sample_count: u32,
    ) -> Result<Arc<VulkanImageFull>, String> {
        let info = pixel_format_info(mtl_format);
        let w = width.max(1);
        let h = height.max(1);
        let d = depth.max(1);
        let mips = mip_levels.max(1);
        let layers = array_layers.max(1);
        let samples = sample_count.max(1);

        let of = |i: SpareImage, used| {
            Arc::new(VulkanImageFull {
                image: i.image,
                memory: i.memory,
                view: i.view,
                sample_view: i.sample_view,
                width: w,
                height: h,
                depth: d,
                mip_levels: mips,
                array_layers: layers,
                sample_count: samples,
                vk_format: info.vk,
                mtl_format: info.mtl,
                bytes_per_pixel: info.bytes_per_pixel,
                aspect: info.aspect(),
                is_bgra: info.is_bgra,
                layout: Mutex::new(VK_IMAGE_LAYOUT_UNDEFINED),
                bytes: i.bytes,
                used,
                ctx: self.clone(),
            })
        };
        if let Some(kept) = self.spares.image(&[w, h, info.mtl, mips, layers, samples]) {
            return Ok(of(kept, true));
        }

        let mut usage = VK_IMAGE_USAGE_TRANSFER_SRC_BIT
            | VK_IMAGE_USAGE_TRANSFER_DST_BIT
            | VK_IMAGE_USAGE_SAMPLED_BIT;
        if info.is_depth() || info.has_stencil() {
            usage |= VK_IMAGE_USAGE_DEPTH_STENCIL_ATTACHMENT_BIT;
        } else {
            usage |= VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT;
            if info.kind != PixelKind::Srgb && samples == 1 {
                usage |= VK_IMAGE_USAGE_STORAGE_BIT;
            }
        }

        unsafe {
            let ici = VkImageCreateInfo {
                s_type: VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
                p_next: std::ptr::null(),
                flags: 0,
                image_type: VK_IMAGE_TYPE_2D,
                format: info.vk,
                extent: [w, h, 1],
                mip_levels: mips,
                array_layers: layers,
                samples,
                tiling: 0,
                usage,
                sharing_mode: 0,
                queue_family_index_count: 0,
                p_queue_family_indices: std::ptr::null(),
                initial_layout: VK_IMAGE_LAYOUT_UNDEFINED,
            };
            let mut image = 0u64;
            let rc = (self.fns.create_image)(self.device, &ici, std::ptr::null(), &mut image);
            if rc != 0 {
                // Retry without STORAGE_BIT if the format doesn't support storage images on this GPU.
                let ici_fallback = VkImageCreateInfo {
                    usage: usage & !VK_IMAGE_USAGE_STORAGE_BIT,
                    ..ici
                };
                let rc2 = (self.fns.create_image)(self.device, &ici_fallback, std::ptr::null(), &mut image);
                if rc2 != 0 {
                    return Err(format!("vkCreateImage(fmt={}) failed: {rc}/{rc2}", info.vk));
                }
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
            let mut arc = (self.fns.alloc_mem)(self.device, &ai, std::ptr::null(), &mut memory);
            if arc != 0 && self.free_spares() {
                arc = (self.fns.alloc_mem)(self.device, &ai, std::ptr::null(), &mut memory);
            }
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

            let iv_ci = VkImageViewCreateInfo {
                s_type: VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
                p_next: std::ptr::null(),
                flags: 0,
                image,
                view_type: VK_IMAGE_VIEW_TYPE_2D,
                format: info.vk,
                components: if info.mtl == 1 {
                    // MTLPixelFormatA8Unorm -> sample returns (0, 0, 0, r)
                    VkComponentMapping { r: 1, g: 1, b: 1, a: 3 }
                } else {
                    VkComponentMapping { r: 0, g: 0, b: 0, a: 0 }
                },
                subresource_range: VkImageSubresourceRange {
                    aspect_mask: info.aspect(),
                    base_mip_level: 0,
                    level_count: mips,
                    base_array_layer: 0,
                    layer_count: layers,
                },
            };
            let mut view = 0u64;
            let vrc = (self.fns.create_image_view)(self.device, &iv_ci, std::ptr::null(), &mut view);
            if vrc != 0 {
                (self.fns.destroy_image)(self.device, image, std::ptr::null());
                (self.fns.free_mem)(self.device, memory, std::ptr::null());
                return Err(format!("vkCreateImageView failed: {vrc}"));
            }

            let mut sample_view = view;
            if info.aspect() == 6 {
                // Depth+Stencil combined image must use a Depth-only VkImageView when sampled in a shader.
                let mut sv_ci = iv_ci;
                sv_ci.subresource_range.aspect_mask = 2; // VK_IMAGE_ASPECT_DEPTH_BIT
                let mut sv = 0u64;
                if (self.fns.create_image_view)(self.device, &sv_ci, std::ptr::null(), &mut sv) == 0 && sv != 0 {
                    sample_view = sv;
                }
            }

            Ok(of(SpareImage { image, memory, view, sample_view, bytes: reqs.size }, false))
        }
    }

    pub fn create_sampler(self: &Arc<Self>, spec: &SamplerSpec) -> Result<Arc<VulkanSampler>, String> {
        let unnorm = !spec.normalized_coords;
        let min_lod = if unnorm {
            0.0
        } else if spec.lod_min.is_finite() {
            spec.lod_min.max(0.0)
        } else {
            0.0
        };
        let max_lod = if unnorm {
            0.0
        } else if spec.lod_max.is_finite() {
            spec.lod_max.max(min_lod)
        } else {
            1000.0f32.max(min_lod)
        };
        let clamp_unnorm_addr = |m: u32| if unnorm && m != 2 && m != 3 { 2 } else { m };
        let ci = VkSamplerCreateInfo {
            s_type: VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO,
            p_next: std::ptr::null(),
            flags: 0,
            mag_filter: spec.mag_filter,
            min_filter: if unnorm { spec.mag_filter } else { spec.min_filter },
            mipmap_mode: if unnorm { 0 } else { spec.mip_filter },
            address_mode_u: clamp_unnorm_addr(spec.s_address),
            address_mode_v: clamp_unnorm_addr(spec.t_address),
            address_mode_w: clamp_unnorm_addr(spec.r_address),
            mip_lod_bias: 0.0,
            anisotropy_enable: u32::from(self.sampler_anisotropy && !unnorm && spec.max_anisotropy > 1.0),
            max_anisotropy: spec.max_anisotropy.clamp(1.0, self.info.max_sampler_anisotropy.max(1.0)),
            compare_enable: u32::from(!unnorm && spec.compare_enable),
            compare_op: spec.compare_op,
            min_lod,
            max_lod,
            border_color: spec.border_color,
            unnormalized_coordinates: u32::from(unnorm),
        };
        let mut sampler = 0u64;
        let rc = unsafe { (self.fns.create_sampler)(self.device, &ci, std::ptr::null(), &mut sampler) };
        if rc != 0 {
            return Err(format!("vkCreateSampler failed: {rc}"));
        }
        Ok(Arc::new(VulkanSampler { sampler, ctx: self.clone() }))
    }

    pub fn create_shader_module(&self, spirv: &[u32]) -> Result<u64, String> {
        crate::spirv::validate_spirv(spirv)?;
        let ci = VkShaderModuleCreateInfo {
            s_type: VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
            p_next: std::ptr::null(),
            flags: 0,
            code_size: spirv.len() * 4,
            p_code: spirv.as_ptr(),
        };
        let mut module = 0u64;
        let rc = unsafe { (self.fns.create_shader_module)(self.device, &ci, std::ptr::null(), &mut module) };
        if rc != 0 {
            return Err(format!("vkCreateShaderModule failed: {rc}"));
        }
        Ok(module)
    }

    pub fn destroy_shader_module(&self, module: u64) {
        if module != 0 {
            unsafe { (self.fns.destroy_shader_module)(self.device, module, std::ptr::null()); }
        }
    }

    pub fn destroy_pipeline(&self, pipeline: u64) {
        if pipeline != 0 {
            unsafe { (self.fns.destroy_pipeline)(self.device, pipeline, std::ptr::null()); }
        }
    }

    /// Create a Vulkan 1.3 dynamic-rendering graphics pipeline.
    pub fn create_graphics_pipeline(&self, spec: &GraphicsPipelineSpec) -> Result<u64, String> {
        let vs_mod = self.create_shader_module(&spec.vs_spirv)?;
        let fs_mod = match &spec.fs_spirv {
            Some(spv) => match self.create_shader_module(spv) {
                Ok(m) => m,
                Err(e) => {
                    self.destroy_shader_module(vs_mod);
                    return Err(e);
                }
            },
            None => 0,
        };

        let entry = b"main\0";
        let mut stages = vec![VkPipelineShaderStageCreateInfo {
            s_type: VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
            p_next: std::ptr::null(),
            flags: 0,
            stage: VK_SHADER_STAGE_VERTEX_BIT,
            module: vs_mod,
            p_name: entry.as_ptr() as *const c_char,
            p_specialization_info: std::ptr::null(),
        }];
        if fs_mod != 0 && spec.rasterization_enabled {
            stages.push(VkPipelineShaderStageCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
                p_next: std::ptr::null(),
                flags: 0,
                stage: VK_SHADER_STAGE_FRAGMENT_BIT,
                module: fs_mod,
                p_name: entry.as_ptr() as *const c_char,
                p_specialization_info: std::ptr::null(),
            });
        }

        let vbinds: Vec<VkVertexInputBindingDescription> = spec
            .vertex_bindings
            .iter()
            .map(|b| VkVertexInputBindingDescription {
                binding: b.binding,
                stride: b.stride,
                input_rate: b.input_rate,
            })
            .collect();
        let vattrs: Vec<VkVertexInputAttributeDescription> = spec
            .vertex_attrs
            .iter()
            .map(|a| VkVertexInputAttributeDescription {
                location: a.location,
                binding: a.binding,
                format: a.vk_format,
                offset: a.offset,
            })
            .collect();

        let vi = VkPipelineVertexInputStateCreateInfo {
            s_type: VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO,
            p_next: std::ptr::null(),
            flags: 0,
            vertex_binding_description_count: vbinds.len() as u32,
            p_vertex_binding_descriptions: if vbinds.is_empty() { std::ptr::null() } else { vbinds.as_ptr() },
            vertex_attribute_description_count: vattrs.len() as u32,
            p_vertex_attribute_descriptions: if vattrs.is_empty() { std::ptr::null() } else { vattrs.as_ptr() },
        };
        let ia = VkPipelineInputAssemblyStateCreateInfo {
            s_type: VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO,
            p_next: std::ptr::null(),
            flags: 0,
            topology: spec.topology,
            primitive_restart_enable: 0,
        };
        let vp = VkPipelineViewportStateCreateInfo {
            s_type: VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO,
            p_next: std::ptr::null(),
            flags: 0,
            viewport_count: 1,
            p_viewports: std::ptr::null(),
            scissor_count: 1,
            p_scissors: std::ptr::null(),
        };
        let rs = VkPipelineRasterizationStateCreateInfo {
            s_type: VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO,
            p_next: std::ptr::null(),
            flags: 0,
            depth_clamp_enable: u32::from(spec.raster.clamps),
            rasterizer_discard_enable: u32::from(!spec.rasterization_enabled),
            polygon_mode: u32::from(spec.raster.lines),
            cull_mode: 0,
            front_face: 1,
            depth_bias_enable: 0,
            depth_bias_constant_factor: 0.0,
            depth_bias_clamp: 0.0,
            depth_bias_slope_factor: 0.0,
            line_width: 1.0,
        };
        let ms = VkPipelineMultisampleStateCreateInfo {
            s_type: VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO,
            p_next: std::ptr::null(),
            flags: 0,
            rasterization_samples: spec.sample_count.max(1),
            sample_shading_enable: 0,
            min_sample_shading: 1.0,
            p_sample_mask: std::ptr::null(),
            alpha_to_coverage_enable: u32::from(spec.alpha_to_coverage),
            alpha_to_one_enable: u32::from(spec.alpha_to_one),
        };
        let zero_stencil = VkStencilOpState {
            fail_op: 0,
            pass_op: 0,
            depth_fail_op: 0,
            compare_op: 7,
            compare_mask: 0xff,
            write_mask: 0xff,
            reference: 0,
        };
        let ds = VkPipelineDepthStencilStateCreateInfo {
            s_type: VK_STRUCTURE_TYPE_PIPELINE_DEPTH_STENCIL_STATE_CREATE_INFO,
            p_next: std::ptr::null(),
            flags: 0,
            depth_test_enable: 0,
            depth_write_enable: 0,
            depth_compare_op: 7,
            depth_bounds_test_enable: 0,
            stencil_test_enable: 0,
            front: zero_stencil,
            back: zero_stencil,
            min_depth_bounds: 0.0,
            max_depth_bounds: 1.0,
        };

        let blend_atts: Vec<VkPipelineColorBlendAttachmentState> = spec
            .color_attachments
            .iter()
            .map(|c| VkPipelineColorBlendAttachmentState {
                blend_enable: u32::from(c.blend_enable),
                src_color_blend_factor: c.src_color,
                dst_color_blend_factor: c.dst_color,
                color_blend_op: c.color_op,
                src_alpha_blend_factor: c.src_alpha,
                dst_alpha_blend_factor: c.dst_alpha,
                alpha_blend_op: c.alpha_op,
                color_write_mask: c.write_mask,
            })
            .collect();
        let cb = VkPipelineColorBlendStateCreateInfo {
            s_type: VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO,
            p_next: std::ptr::null(),
            flags: 0,
            logic_op_enable: 0,
            logic_op: 0,
            attachment_count: blend_atts.len() as u32,
            p_attachments: if blend_atts.is_empty() { std::ptr::null() } else { blend_atts.as_ptr() },
            blend_constants: [0.0; 4],
        };

        let dyn_states = [
            VK_DYNAMIC_STATE_VIEWPORT,
            VK_DYNAMIC_STATE_SCISSOR,
            VK_DYNAMIC_STATE_BLEND_CONSTANTS,
            VK_DYNAMIC_STATE_DEPTH_BIAS,
            VK_DYNAMIC_STATE_STENCIL_COMPARE_MASK,
            VK_DYNAMIC_STATE_STENCIL_WRITE_MASK,
            VK_DYNAMIC_STATE_STENCIL_REFERENCE,
            VK_DYNAMIC_STATE_CULL_MODE,
            VK_DYNAMIC_STATE_FRONT_FACE,
            VK_DYNAMIC_STATE_PRIMITIVE_TOPOLOGY,
            VK_DYNAMIC_STATE_DEPTH_TEST_ENABLE,
            VK_DYNAMIC_STATE_DEPTH_WRITE_ENABLE,
            VK_DYNAMIC_STATE_DEPTH_COMPARE_OP,
            VK_DYNAMIC_STATE_STENCIL_TEST_ENABLE,
            VK_DYNAMIC_STATE_STENCIL_OP,
        ];
        let dyn_ci = VkPipelineDynamicStateCreateInfo {
            s_type: VK_STRUCTURE_TYPE_PIPELINE_DYNAMIC_STATE_CREATE_INFO,
            p_next: std::ptr::null(),
            flags: 0,
            dynamic_state_count: dyn_states.len() as u32,
            p_dynamic_states: dyn_states.as_ptr(),
        };

        let color_fmts: Vec<u32> = spec.color_attachments.iter().map(|c| c.vk_format).collect();
        let rendering = VkPipelineRenderingCreateInfo {
            s_type: VK_STRUCTURE_TYPE_PIPELINE_RENDERING_CREATE_INFO,
            p_next: std::ptr::null(),
            view_mask: 0,
            color_attachment_count: color_fmts.len() as u32,
            p_color_attachment_formats: if color_fmts.is_empty() { std::ptr::null() } else { color_fmts.as_ptr() },
            depth_attachment_format: spec.depth_vk_format,
            stencil_attachment_format: spec.stencil_vk_format,
        };

        let gp = VkGraphicsPipelineCreateInfo {
            s_type: VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO,
            p_next: &rendering as *const VkPipelineRenderingCreateInfo as *const c_void,
            flags: 0,
            stage_count: stages.len() as u32,
            p_stages: stages.as_ptr(),
            p_vertex_input_state: &vi,
            p_input_assembly_state: &ia,
            p_tessellation_state: std::ptr::null(),
            p_viewport_state: &vp,
            p_rasterization_state: &rs,
            p_multisample_state: &ms,
            p_depth_stencil_state: &ds,
            p_color_blend_state: &cb,
            p_dynamic_state: &dyn_ci,
            layout: self.pipeline_layout,
            render_pass: 0,
            subpass: 0,
            base_pipeline_handle: 0,
            base_pipeline_index: -1,
        };

        if std::env::var_os("OBUNTU_MAC_TRACE_METAL").is_some() {
            eprintln!(
                "[metal-vk-pso] vs={}w fs={}w cfmts={:?} dfmt={} vattrs={} vbinds={}",
                spec.vs_spirv.len(),
                spec.fs_spirv.as_ref().map(|v| v.len()).unwrap_or(0),
                color_fmts,
                spec.depth_vk_format,
                vattrs.len(),
                vbinds.len()
            );
        }
        let mut pipeline = 0u64;
        let rc = {
            let _guard = self.exec_lock.lock().unwrap_or_else(|e| e.into_inner());
            let rc = unsafe {
                (self.fns.create_graphics_pipelines)(self.device, self.pipeline_cache, 1, &gp, std::ptr::null(), &mut pipeline)
            };
            self.destroy_shader_module(vs_mod);
            if fs_mod != 0 {
                self.destroy_shader_module(fs_mod);
            }
            rc
        };
        if rc != 0 {
            return Err(format!("vkCreateGraphicsPipelines failed: {rc}"));
        }
        self.note_pipeline_built();
        Ok(pipeline)
    }

    /// Create a Vulkan 1.3 compute pipeline using the shared descriptor pipeline layout.
    /// A kernel's pipeline for threadgroups of `group` threads. `grid` is the size of a grid
    /// that is not a whole number of them, or `WHOLE_GROUPS` in each dimension.
    pub fn create_compute_pipeline(&self, spirv: &[u32], group: [u32; 3], grid: [u32; 3]) -> Result<u64, String> {
        let cs_mod = self.create_shader_module(spirv)?;
        let values = [group[0], group[1], group[2], grid[0], grid[1], grid[2]];
        let entries: [VkSpecializationMapEntry; 6] = std::array::from_fn(|i| VkSpecializationMapEntry {
            constant_id: if i < 3 { crate::msl_spirv::SPEC_GROUP_SIZE + i as u32 } else { crate::msl_spirv::SPEC_GRID_SIZE + i as u32 - 3 },
            offset: i as u32 * 4,
            size: 4,
        });
        let specialization = VkSpecializationInfo {
            map_entry_count: entries.len() as u32,
            p_map_entries: entries.as_ptr(),
            data_size: std::mem::size_of_val(&values),
            p_data: values.as_ptr() as *const c_void,
        };
        let entry = b"main\0";
        let cp = VkComputePipelineCreateInfo {
            s_type: VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO,
            p_next: std::ptr::null(),
            flags: 0,
            stage: VkPipelineShaderStageCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
                p_next: std::ptr::null(),
                flags: 0,
                stage: VK_SHADER_STAGE_COMPUTE_BIT,
                module: cs_mod,
                p_name: entry.as_ptr() as *const c_char,
                p_specialization_info: &specialization as *const VkSpecializationInfo as *const _,
            },
            layout: self.pipeline_layout,
            base_pipeline_handle: 0,
            base_pipeline_index: -1,
        };
        let mut pipeline = 0u64;
        let rc = {
            let _guard = self.exec_lock.lock().unwrap_or_else(|e| e.into_inner());
            let rc = unsafe {
                (self.fns.create_compute_pipelines)(self.device, self.pipeline_cache, 1, &cp, std::ptr::null(), &mut pipeline)
            };
            self.destroy_shader_module(cs_mod);
            rc
        };
        if rc != 0 {
            return Err(format!("vkCreateComputePipelines failed: {rc}"));
        }
        self.note_pipeline_built();
        Ok(pipeline)
    }

    // ---- Internal one-shot command buffer recording & submission ----

    fn run_one_shot<F>(&self, record: F) -> Result<(), String>
    where
        F: FnOnce(*mut c_void) -> Result<(), String>,
    {
        let _guard = self.exec_lock.lock().unwrap_or_else(|e| e.into_inner());
        self.run_one_shot_locked(record)
    }

    fn run_one_shot_locked<F>(&self, record: F) -> Result<(), String>
    where
        F: FnOnce(*mut c_void) -> Result<(), String>,
    {
        unsafe {
            let alloc_info = VkCommandBufferAllocateInfo {
                s_type: VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
                p_next: std::ptr::null(),
                command_pool: self.cmd_pool,
                level: 0,
                command_buffer_count: 1,
            };
            let mut cmd: *mut c_void = std::ptr::null_mut();
            let rc = (self.fns.alloc_cmd_bufs)(self.device, &alloc_info, &mut cmd);
            if rc != 0 || cmd.is_null() {
                return Err(format!("vkAllocateCommandBuffers failed: {rc}"));
            }

            let begin_info = VkCommandBufferBeginInfo {
                s_type: VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
                p_next: std::ptr::null(),
                flags: 1, // ONE_TIME_SUBMIT_BIT
                p_inheritance_info: std::ptr::null(),
            };
            let brc = (self.fns.begin_cmd_buf)(cmd, &begin_info);
            if brc != 0 {
                (self.fns.free_cmd_bufs)(self.device, self.cmd_pool, 1, &cmd);
                return Err(format!("vkBeginCommandBuffer failed: {brc}"));
            }

            let rec_res = record(cmd);
            let erc = (self.fns.end_cmd_buf)(cmd);
            if let Err(e) = rec_res {
                (self.fns.free_cmd_bufs)(self.device, self.cmd_pool, 1, &cmd);
                return Err(e);
            }
            if erc != 0 {
                (self.fns.free_cmd_bufs)(self.device, self.cmd_pool, 1, &cmd);
                return Err(format!("vkEndCommandBuffer failed: {erc}"));
            }

            let fci = VkFenceCreateInfo {
                s_type: VK_STRUCTURE_TYPE_FENCE_CREATE_INFO,
                p_next: std::ptr::null(),
                flags: 0,
            };
            let mut fence = 0u64;
            let frc = (self.fns.create_fence)(self.device, &fci, std::ptr::null(), &mut fence);
            if frc != 0 {
                (self.fns.free_cmd_bufs)(self.device, self.cmd_pool, 1, &cmd);
                return Err(format!("vkCreateFence failed: {frc}"));
            }

            let submit = VkSubmitInfo {
                s_type: VK_STRUCTURE_TYPE_SUBMIT_INFO,
                p_next: std::ptr::null(),
                wait_semaphore_count: 0,
                p_wait_semaphores: std::ptr::null(),
                p_wait_dst_stage_mask: std::ptr::null(),
                command_buffer_count: 1,
                p_command_buffers: &cmd,
                signal_semaphore_count: 0,
                p_signal_semaphores: std::ptr::null(),
            };
            let src = (self.fns.queue_submit)(self.queue, 1, &submit, fence);
            if src == 0 {
                let _ = (self.fns.wait_for_fences)(self.device, 1, &fence, 1, u64::MAX);
            }
            (self.fns.destroy_fence)(self.device, fence, std::ptr::null());
            (self.fns.free_cmd_bufs)(self.device, self.cmd_pool, 1, &cmd);
            if src != 0 {
                return Err(format!("vkQueueSubmit failed: {src}"));
            }
            Ok(())
        }
    }

    fn cmd_transition_image(
        &self,
        cmd: *mut c_void,
        image: u64,
        aspect: u32,
        base_mip: u32,
        level_count: u32,
        base_layer: u32,
        layer_count: u32,
        old_layout: u32,
        new_layout: u32,
    ) {
        if old_layout == new_layout {
            return;
        }
        let barrier = VkImageMemoryBarrier {
            s_type: VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
            p_next: std::ptr::null(),
            src_access_mask: VK_ACCESS_MEMORY_READ_BIT | VK_ACCESS_MEMORY_WRITE_BIT,
            dst_access_mask: VK_ACCESS_MEMORY_READ_BIT | VK_ACCESS_MEMORY_WRITE_BIT,
            old_layout,
            new_layout,
            src_queue_family_index: VK_QUEUE_FAMILY_IGNORED,
            dst_queue_family_index: VK_QUEUE_FAMILY_IGNORED,
            image,
            subresource_range: VkImageSubresourceRange {
                aspect_mask: aspect,
                base_mip_level: base_mip,
                level_count,
                base_array_layer: base_layer,
                layer_count,
            },
        };
        unsafe {
            (self.fns.cmd_pipeline_barrier)(
                cmd,
                VK_PIPELINE_STAGE_ALL_COMMANDS_BIT,
                VK_PIPELINE_STAGE_ALL_COMMANDS_BIT,
                0,
                0,
                std::ptr::null(),
                0,
                std::ptr::null(),
                1,
                &barrier,
            );
        }
    }

    pub(crate) fn transition_image_once(
        &self,
        image: u64,
        aspect: u32,
        levels: u32,
        layers: u32,
        old_layout: u32,
        new_layout: u32,
    ) -> Result<(), String> {
        self.run_one_shot(|cmd| {
            self.cmd_transition_image(cmd, image, aspect, 0, levels, 0, layers, old_layout, new_layout);
            Ok(())
        })
    }

    fn transition_full(&self, cmd: *mut c_void, img: &VulkanImageFull, new_layout: u32) {
        let mut cur = img.layout.lock().unwrap_or_else(|e| e.into_inner());
        if *cur == VK_IMAGE_LAYOUT_UNDEFINED && img.used {
            let to = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
            self.cmd_transition_image(cmd, img.image, img.aspect, 0, img.mip_levels, 0, img.array_layers, *cur, to);
            self.cmd_wipe(cmd, img.image, img.aspect);
            // The layout may stay the same, and what follows still has to wait for the wipe.
            self.cmd_transition_image(cmd, img.image, img.aspect, 0, img.mip_levels, 0, img.array_layers, to, VK_IMAGE_LAYOUT_GENERAL);
            *cur = VK_IMAGE_LAYOUT_GENERAL;
        }
        if *cur != new_layout {
            self.cmd_transition_image(
                cmd,
                img.image,
                img.aspect,
                0,
                img.mip_levels,
                0,
                img.array_layers,
                *cur,
                new_layout,
            );
            *cur = new_layout;
        }
    }

    /// Upload CPU pixel data into a 2D image region (`replaceRegion:mipmapLevel:withBytes:bytesPerRow:`).
    pub fn upload_image_region(
        &self,
        img: &VulkanImageFull,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        mip_level: u32,
        slice: u32,
        src_bytes: &[u8],
        bytes_per_row: usize,
    ) -> Result<(), String> {
        let bpp = img.bytes_per_pixel.max(1) as usize;
        let mip = mip_level.min(img.mip_levels - 1);
        let mip_w = (img.width >> mip).max(1);
        let mip_h = (img.height >> mip).max(1);
        let x = x.min(mip_w.saturating_sub(1));
        let y = y.min(mip_h.saturating_sub(1));
        let w = w.max(1).min(mip_w.saturating_sub(x).max(1));
        let h = h.max(1).min(mip_h.saturating_sub(y).max(1));
        let tight_row = w as usize * bpp;
        let src_stride = if bytes_per_row >= tight_row { bytes_per_row } else { tight_row };
        let total = tight_row * h as usize;

        let staging = self.create_buffer(total as u64)?;
        unsafe {
            for row in 0..h as usize {
                let src_off = row * src_stride;
                let dst_off = row * tight_row;
                if src_off + tight_row <= src_bytes.len() {
                    std::ptr::copy_nonoverlapping(
                        src_bytes.as_ptr().add(src_off),
                        staging.mapped.add(dst_off),
                        tight_row,
                    );
                } else {
                    std::ptr::write_bytes(staging.mapped.add(dst_off), 0, tight_row);
                }
            }
        }

        let res = self.run_one_shot(|cmd| {
            self.transition_full(cmd, img, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL);
            let copy = VkBufferImageCopy {
                buffer_offset: 0,
                buffer_row_length: w,
                buffer_image_height: h,
                image_subresource: VkImageSubresourceLayers {
                    aspect_mask: if img.aspect == 6 { 2 } else { img.aspect },
                    mip_level: mip_level.min(img.mip_levels - 1),
                    base_array_layer: slice.min(img.array_layers - 1),
                    layer_count: 1,
                },
                image_offset: [x as i32, y as i32, 0],
                image_extent: [w, h, 1],
            };
            unsafe {
                (self.fns.cmd_copy_buffer_to_image)(
                    cmd,
                    staging.buffer,
                    img.image,
                    VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                    1,
                    &copy,
                );
            }
            self.transition_full(cmd, img, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL);
            Ok(())
        });

        self.destroy_buffer(staging);
        res
    }

    /// Download a 2D image region into a CPU byte buffer (`getBytes:bytesPerRow:fromRegion:mipmapLevel:`).
    pub fn download_image_region(
        &self,
        img: &VulkanImageFull,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        mip_level: u32,
        slice: u32,
    ) -> Result<Vec<u8>, String> {
        let bpp = img.bytes_per_pixel.max(1) as usize;
        let mip = mip_level.min(img.mip_levels - 1);
        let mip_w = (img.width >> mip).max(1);
        let mip_h = (img.height >> mip).max(1);
        let x = x.min(mip_w.saturating_sub(1));
        let y = y.min(mip_h.saturating_sub(1));
        let w = w.max(1).min(mip_w.saturating_sub(x).max(1));
        let h = h.max(1).min(mip_h.saturating_sub(y).max(1));
        let total = w as usize * h as usize * bpp;

        let staging = self.create_buffer(total as u64)?;
        let res = self.run_one_shot(|cmd| {
            self.transition_full(cmd, img, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL);
            let copy = VkBufferImageCopy {
                buffer_offset: 0,
                buffer_row_length: w,
                buffer_image_height: h,
                image_subresource: VkImageSubresourceLayers {
                    aspect_mask: if img.aspect == 6 { 2 } else { img.aspect },
                    mip_level: mip_level.min(img.mip_levels - 1),
                    base_array_layer: slice.min(img.array_layers - 1),
                    layer_count: 1,
                },
                image_offset: [x as i32, y as i32, 0],
                image_extent: [w, h, 1],
            };
            unsafe {
                (self.fns.cmd_copy_image_to_buffer)(
                    cmd,
                    img.image,
                    VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                    staging.buffer,
                    1,
                    &copy,
                );
            }
            Ok(())
        });

        let out = if res.is_ok() {
            unsafe { std::slice::from_raw_parts(staging.mapped, total).to_vec() }
        } else {
            Vec::new()
        };
        self.destroy_buffer(staging);
        res.map(|()| out)
    }

    /// Read back the entire 2D image and convert to canonical RGBA8888 for presentation.
    pub fn readback_image_rgba8(self: &Arc<Self>, img: &VulkanImageFull) -> Result<Vec<u8>, String> {
        // The GPU turns one kind of pixel into another far quicker than can be done here.
        if img.sample_count == 1 && matches!(img.bytes_per_pixel, 4 | 8 | 16) && matches!(pixel_format_info(img.mtl_format).kind, PixelKind::Float | PixelKind::Unorm | PixelKind::Srgb) {
            let srgb = pixel_format_info(img.mtl_format).kind == PixelKind::Srgb;
            let plain = if srgb { VK_FORMAT_R8G8B8A8_SRGB } else { VK_FORMAT_R8G8B8A8_UNORM };
            if img.vk_format == plain {
                return self.download_image_region(img, 0, 0, img.width, img.height, 0, 0);
            }
            let whole = |i: &VulkanImageFull| (VkImageSubresourceLayers { aspect_mask: 1, mip_level: 0, base_array_layer: 0, layer_count: 1 }, [[0, 0, 0], [i.width as i32, i.height as i32, 1]]);
            let as_rgba = self.create_image_full(img.width, img.height, 1, if srgb { 71 } else { 70 }, 1, 1, 1)?;
            self.run_one_shot(|cmd| {
                self.transition_full(cmd, img, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL);
                self.transition_full(cmd, &as_rgba, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL);
                let ((src_subresource, src_offsets), (dst_subresource, dst_offsets)) = (whole(img), whole(&as_rgba));
                let blit = VkImageBlit { src_subresource, src_offsets, dst_subresource, dst_offsets };
                let (from, to) = (VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL);
                unsafe { (self.fns.cmd_blit_image)(cmd, img.image, from, as_rgba.image, to, 1, &blit, 0) };
                Ok(())
            })?;
            return self.download_image_region(&as_rgba, 0, 0, img.width, img.height, 0, 0);
        }
        let mut raw = self.download_image_region(img, 0, 0, img.width, img.height, 0, 0)?;
        let npix = (img.width as usize) * (img.height as usize);
        if img.bytes_per_pixel == 4 {
            if img.vk_format == 64 || img.vk_format == 58 {
                // A2B10G10R10_UNORM_PACK32 (64) or A2R10G10B10_UNORM_PACK32 (58)
                let mut rgba = vec![0u8; npix * 4];
                for i in 0..npix {
                    let off = i * 4;
                    let w = u32::from_le_bytes([raw[off], raw[off + 1], raw[off + 2], raw[off + 3]]);
                    let c0 = ((w & 0x3ff) * 255 / 1023) as u8;
                    let c1 = (((w >> 10) & 0x3ff) * 255 / 1023) as u8;
                    let c2 = (((w >> 20) & 0x3ff) * 255 / 1023) as u8;
                    let a = (((w >> 30) & 0x3) * 255 / 3) as u8;
                    if img.vk_format == 58 {
                        rgba[off] = c2;
                        rgba[off + 1] = c1;
                        rgba[off + 2] = c0;
                    } else {
                        rgba[off] = c0;
                        rgba[off + 1] = c1;
                        rgba[off + 2] = c2;
                    }
                    rgba[off + 3] = a;
                }
                return Ok(rgba);
            }
            if img.is_bgra {
                for px in raw.chunks_exact_mut(4) {
                    px.swap(0, 2);
                }
            }
            return Ok(raw);
        }
        // Convert RGBA16F / RGBA16UNORM / RGBA32F / RG8 / R8 into RGBA8888 for presentation
        let mut rgba = vec![0u8; npix * 4];
        if img.bytes_per_pixel == 8 {
            // VK_FORMAT_R16G16B16A16_SFLOAT (97) or VK_FORMAT_R16G16B16A16_UNORM (91)
            let is_unorm = img.vk_format == 91;
            for i in 0..npix {
                for c in 0..4 {
                    let off = (i * 4 + c) * 2;
                    let u = u16::from_le_bytes([raw[off], raw[off + 1]]);
                    rgba[i * 4 + c] = if is_unorm {
                        (u >> 8) as u8
                    } else {
                        let f = f16_to_f32(u);
                        if f.is_nan() { 0 } else { (f.clamp(0.0, 1.0) * 255.0).round() as u8 }
                    };
                }
            }
        } else if img.bytes_per_pixel == 16 {
            for i in 0..npix {
                for c in 0..4 {
                    let off = (i * 4 + c) * 4;
                    let f = f32::from_le_bytes([raw[off], raw[off + 1], raw[off + 2], raw[off + 3]]);
                    rgba[i * 4 + c] = if f.is_nan() { 0 } else { (f.clamp(0.0, 1.0) * 255.0).round() as u8 };
                }
            }
        } else if img.bytes_per_pixel == 2 {
            for i in 0..npix {
                rgba[i * 4] = raw[i * 2];
                rgba[i * 4 + 1] = raw[i * 2 + 1];
                rgba[i * 4 + 2] = 0;
                rgba[i * 4 + 3] = 255;
            }
        } else if img.bytes_per_pixel == 1 {
            for i in 0..npix {
                let v = raw[i];
                rgba[i * 4] = v;
                rgba[i * 4 + 1] = v;
                rgba[i * 4 + 2] = v;
                rgba[i * 4 + 3] = 255;
            }
        }
        Ok(rgba)
    }

    pub fn copy_buffer_to_buffer(
        &self,
        src_buf: u64,
        src_offset: u64,
        dst_buf: u64,
        dst_offset: u64,
        size: u64,
    ) -> Result<(), String> {
        if size == 0 {
            return Ok(());
        }
        self.run_one_shot(|cmd| {
            let region = VkBufferCopy { src_offset, dst_offset, size };
            unsafe { (self.fns.cmd_copy_buffer)(cmd, src_buf, dst_buf, 1, &region); }
            Ok(())
        })
    }

    pub fn fill_buffer(&self, dst_buf: u64, offset: u64, size: u64, value: u8) -> Result<(), String> {
        if size < 4 {
            return Ok(());
        }
        let aligned_off = (offset + 3) & !3;
        let aligned_sz = size.saturating_sub(aligned_off - offset) & !3;
        if aligned_sz == 0 {
            return Ok(());
        }
        let word = u32::from_le_bytes([value, value, value, value]);
        self.run_one_shot(|cmd| {
            unsafe { (self.fns.cmd_fill_buffer)(cmd, dst_buf, aligned_off, aligned_sz, word); }
            Ok(())
        })
    }

    pub fn copy_buffer_to_image(
        &self,
        src_buf: u64,
        src_offset: u64,
        src_bytes_per_row: u32,
        src_bytes_per_image: u32,
        dst: &VulkanImageFull,
        dst_x: u32,
        dst_y: u32,
        w: u32,
        h: u32,
        dst_mip: u32,
        dst_slice: u32,
    ) -> Result<(), String> {
        let bpp = dst.bytes_per_pixel.max(1);
        let mip = dst_mip.min(dst.mip_levels - 1);
        let mip_w = (dst.width >> mip).max(1);
        let mip_h = (dst.height >> mip).max(1);
        let dst_x = dst_x.min(mip_w.saturating_sub(1));
        let dst_y = dst_y.min(mip_h.saturating_sub(1));
        let w = w.max(1).min(mip_w.saturating_sub(dst_x).max(1));
        let h = h.max(1).min(mip_h.saturating_sub(dst_y).max(1));
        let raw_row_len = if src_bytes_per_row >= bpp { src_bytes_per_row / bpp } else { 0 };
        let row_len = if raw_row_len >= w { raw_row_len } else { 0 };
        let raw_img_h = if src_bytes_per_row > 0 && src_bytes_per_image >= src_bytes_per_row {
            src_bytes_per_image / src_bytes_per_row
        } else {
            0
        };
        let img_h = if raw_img_h >= h { raw_img_h } else { 0 };
        self.run_one_shot(|cmd| {
            self.transition_full(cmd, dst, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL);
            let copy = VkBufferImageCopy {
                buffer_offset: src_offset,
                buffer_row_length: row_len,
                buffer_image_height: img_h,
                image_subresource: VkImageSubresourceLayers {
                    aspect_mask: if dst.aspect == 6 { 2 } else { dst.aspect },
                    mip_level: mip,
                    base_array_layer: dst_slice.min(dst.array_layers - 1),
                    layer_count: 1,
                },
                image_offset: [dst_x as i32, dst_y as i32, 0],
                image_extent: [w, h, 1],
            };
            unsafe {
                (self.fns.cmd_copy_buffer_to_image)(
                    cmd,
                    src_buf,
                    dst.image,
                    VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                    1,
                    &copy,
                );
            }
            self.transition_full(cmd, dst, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL);
            Ok(())
        })
    }

    pub fn copy_image_to_buffer(
        &self,
        src: &VulkanImageFull,
        src_x: u32,
        src_y: u32,
        w: u32,
        h: u32,
        src_mip: u32,
        src_slice: u32,
        dst_buf: u64,
        dst_offset: u64,
        dst_bytes_per_row: u32,
        dst_bytes_per_image: u32,
    ) -> Result<(), String> {
        let bpp = src.bytes_per_pixel.max(1);
        let row_len = if dst_bytes_per_row >= bpp { dst_bytes_per_row / bpp } else { 0 };
        let img_h = if dst_bytes_per_row > 0 && dst_bytes_per_image >= dst_bytes_per_row {
            dst_bytes_per_image / dst_bytes_per_row
        } else {
            0
        };
        self.run_one_shot(|cmd| {
            self.transition_full(cmd, src, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL);
            let copy = VkBufferImageCopy {
                buffer_offset: dst_offset,
                buffer_row_length: row_len,
                buffer_image_height: img_h,
                image_subresource: VkImageSubresourceLayers {
                    aspect_mask: if src.aspect == 6 { 2 } else { src.aspect },
                    mip_level: src_mip.min(src.mip_levels - 1),
                    base_array_layer: src_slice.min(src.array_layers - 1),
                    layer_count: 1,
                },
                image_offset: [src_x as i32, src_y as i32, 0],
                image_extent: [w.max(1), h.max(1), 1],
            };
            unsafe {
                (self.fns.cmd_copy_image_to_buffer)(
                    cmd,
                    src.image,
                    VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                    dst_buf,
                    1,
                    &copy,
                );
            }
            Ok(())
        })
    }

    pub fn copy_image_to_image(
        &self,
        src: &VulkanImageFull,
        src_x: u32,
        src_y: u32,
        src_mip: u32,
        src_slice: u32,
        dst: &VulkanImageFull,
        dst_x: u32,
        dst_y: u32,
        dst_mip: u32,
        dst_slice: u32,
        w: u32,
        h: u32,
    ) -> Result<(), String> {
        self.run_one_shot(|cmd| {
            self.transition_full(cmd, src, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL);
            self.transition_full(cmd, dst, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL);
            let cw = w.max(1).min(src.width.saturating_sub(src_x).max(1)).min(dst.width.saturating_sub(dst_x).max(1));
            let ch = h.max(1).min(src.height.saturating_sub(src_y).max(1)).min(dst.height.saturating_sub(dst_y).max(1));
            if src.aspect == 1 && dst.aspect == 1 && src.vk_format != dst.vk_format {
                let blit = VkImageBlit {
                    src_subresource: VkImageSubresourceLayers {
                        aspect_mask: 1,
                        mip_level: src_mip.min(src.mip_levels - 1),
                        base_array_layer: src_slice.min(src.array_layers - 1),
                        layer_count: 1,
                    },
                    src_offsets: [
                        [src_x as i32, src_y as i32, 0],
                        [(src_x + cw) as i32, (src_y + ch) as i32, 1],
                    ],
                    dst_subresource: VkImageSubresourceLayers {
                        aspect_mask: 1,
                        mip_level: dst_mip.min(dst.mip_levels - 1),
                        base_array_layer: dst_slice.min(dst.array_layers - 1),
                        layer_count: 1,
                    },
                    dst_offsets: [
                        [dst_x as i32, dst_y as i32, 0],
                        [(dst_x + cw) as i32, (dst_y + ch) as i32, 1],
                    ],
                };
                unsafe {
                    (self.fns.cmd_blit_image)(
                        cmd,
                        src.image,
                        VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                        dst.image,
                        VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                        1,
                        &blit,
                        0, // VK_FILTER_NEAREST
                    );
                }
            } else {
                let copy = VkImageCopy {
                    src_subresource: VkImageSubresourceLayers {
                        aspect_mask: src.aspect,
                        mip_level: src_mip.min(src.mip_levels - 1),
                        base_array_layer: src_slice.min(src.array_layers - 1),
                        layer_count: 1,
                    },
                    src_offset: [src_x as i32, src_y as i32, 0],
                    dst_subresource: VkImageSubresourceLayers {
                        aspect_mask: dst.aspect,
                        mip_level: dst_mip.min(dst.mip_levels - 1),
                        base_array_layer: dst_slice.min(dst.array_layers - 1),
                        layer_count: 1,
                    },
                    dst_offset: [dst_x as i32, dst_y as i32, 0],
                    extent: [cw, ch, 1],
                };
                unsafe {
                    (self.fns.cmd_copy_image)(
                        cmd,
                        src.image,
                        VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                        dst.image,
                        VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                        1,
                        &copy,
                    );
                }
            }
            Ok(())
        })
    }

    pub fn generate_mipmaps(&self, img: &VulkanImageFull) -> Result<(), String> {
        if img.mip_levels <= 1 {
            return Ok(());
        }
        self.run_one_shot(|cmd| {
            self.transition_full(cmd, img, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL);
            let cur_layout = {
                let g = img.layout.lock().unwrap_or_else(|e| e.into_inner());
                *g
            };
            self.cmd_transition_image(cmd, img.image, img.aspect, 0, 1, 0, img.array_layers, cur_layout, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL);
            self.cmd_transition_image(cmd, img.image, img.aspect, 1, img.mip_levels - 1, 0, img.array_layers, cur_layout, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL);

            let mut mip_w = img.width as i32;
            let mut mip_h = img.height as i32;
            for level in 1..img.mip_levels {
                let next_w = (mip_w / 2).max(1);
                let next_h = (mip_h / 2).max(1);
                let blit = VkImageBlit {
                    src_subresource: VkImageSubresourceLayers {
                        aspect_mask: img.aspect,
                        mip_level: level - 1,
                        base_array_layer: 0,
                        layer_count: img.array_layers,
                    },
                    src_offsets: [[0, 0, 0], [mip_w, mip_h, 1]],
                    dst_subresource: VkImageSubresourceLayers {
                        aspect_mask: img.aspect,
                        mip_level: level,
                        base_array_layer: 0,
                        layer_count: img.array_layers,
                    },
                    dst_offsets: [[0, 0, 0], [next_w, next_h, 1]],
                };
                unsafe {
                    (self.fns.cmd_blit_image)(
                        cmd,
                        img.image,
                        VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                        img.image,
                        VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                        1,
                        &blit,
                        1, // LINEAR
                    );
                }
                self.cmd_transition_image(
                    cmd,
                    img.image,
                    img.aspect,
                    level,
                    1,
                    0,
                    img.array_layers,
                    VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                    VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                );
                mip_w = next_w;
                mip_h = next_h;
            }
            self.cmd_transition_image(
                cmd,
                img.image,
                img.aspect,
                0,
                img.mip_levels,
                0,
                img.array_layers,
                VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
            );
            *img.layout.lock().unwrap_or_else(|e| e.into_inner()) = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
            Ok(())
        })
    }

    fn alloc_and_write_desc_set(
        &self,
        vs_or_cs: &StageBindingsExec,
        fs: Option<&StageBindingsExec>,
        is_compute: bool,
        temp_bufs: &mut Temps,
    ) -> Result<u64, String> {
        let alloc_info = VkDescriptorSetAllocateInfo {
            s_type: VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO,
            p_next: std::ptr::null(),
            descriptor_pool: self.desc_pool,
            descriptor_set_count: 1,
            p_set_layouts: &self.desc_set_layout,
        };
        let mut set = 0u64;
        let rc = unsafe { (self.fns.alloc_desc_sets)(self.device, &alloc_info, &mut set) };
        if rc != 0 {
            return Err(format!("vkAllocateDescriptorSets failed: {rc}"));
        }

        let mut buf_infos = Vec::with_capacity(64);
        let mut img_infos = Vec::with_capacity(56);

        // 0..32: VS/CS buffers
        for slot in &vs_or_cs.buffers {
            buf_infos.push(self.materialize_buf_info(slot, temp_bufs)?);
        }
        // 32..64: FS buffers
        for i in 0..MAX_STAGE_BUFFERS {
            let slot = fs.and_then(|f| f.buffers[i].as_ref());
            buf_infos.push(self.materialize_buf_info_opt(slot, temp_bufs)?);
        }
        // 64..80: VS/CS sampled images
        for slot in &vs_or_cs.textures {
            let view = slot.as_ref().map(|t| t.sample_view).unwrap_or(self.dummy_img_view);
            let layout = if slot.is_some() { VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL } else { VK_IMAGE_LAYOUT_GENERAL };
            img_infos.push(VkDescriptorImageInfo { sampler: 0, image_view: view, image_layout: layout });
        }
        // 80..96: FS sampled images
        for i in 0..MAX_STAGE_TEXTURES {
            let slot = fs.and_then(|f| f.textures[i].as_ref());
            let view = slot.map(|t| t.sample_view).unwrap_or(self.dummy_img_view);
            let layout = if slot.is_some() { VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL } else { VK_IMAGE_LAYOUT_GENERAL };
            img_infos.push(VkDescriptorImageInfo { sampler: 0, image_view: view, image_layout: layout });
        }
        // 96..104: VS/CS samplers
        for slot in &vs_or_cs.samplers {
            let samp = slot.as_ref().map(|s| s.sampler).unwrap_or(self.dummy_sampler);
            img_infos.push(VkDescriptorImageInfo { sampler: samp, image_view: 0, image_layout: 0 });
        }
        // 104..112: FS samplers
        for i in 0..MAX_STAGE_SAMPLERS {
            let samp = fs.and_then(|f| f.samplers[i].as_ref()).map(|s| s.sampler).unwrap_or(self.dummy_sampler);
            img_infos.push(VkDescriptorImageInfo { sampler: samp, image_view: 0, image_layout: 0 });
        }
        // 112..120: CS storage images
        for i in 0..8 {
            let view = if is_compute {
                vs_or_cs.textures[i].as_ref().map(|t| t.view).unwrap_or(self.dummy_img_view)
            } else {
                self.dummy_img_view
            };
            img_infos.push(VkDescriptorImageInfo {
                sampler: 0,
                image_view: view,
                image_layout: VK_IMAGE_LAYOUT_GENERAL,
            });
        }

        let mut writes = Vec::with_capacity(120);
        for b in 0..64u32 {
            writes.push(VkWriteDescriptorSet {
                s_type: VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
                p_next: std::ptr::null(),
                dst_set: set,
                dst_binding: b,
                dst_array_element: 0,
                descriptor_count: 1,
                descriptor_type: VK_DESCRIPTOR_TYPE_STORAGE_BUFFER,
                p_image_info: std::ptr::null(),
                p_buffer_info: &buf_infos[b as usize],
                p_texel_buffer_view: std::ptr::null(),
            });
        }
        for i in 0..32u32 {
            writes.push(VkWriteDescriptorSet {
                s_type: VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
                p_next: std::ptr::null(),
                dst_set: set,
                dst_binding: 64 + i,
                dst_array_element: 0,
                descriptor_count: 1,
                descriptor_type: VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE,
                p_image_info: &img_infos[i as usize],
                p_buffer_info: std::ptr::null(),
                p_texel_buffer_view: std::ptr::null(),
            });
        }
        for i in 0..16u32 {
            writes.push(VkWriteDescriptorSet {
                s_type: VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
                p_next: std::ptr::null(),
                dst_set: set,
                dst_binding: 96 + i,
                dst_array_element: 0,
                descriptor_count: 1,
                descriptor_type: VK_DESCRIPTOR_TYPE_SAMPLER,
                p_image_info: &img_infos[32 + i as usize],
                p_buffer_info: std::ptr::null(),
                p_texel_buffer_view: std::ptr::null(),
            });
        }
        for i in 0..8u32 {
            writes.push(VkWriteDescriptorSet {
                s_type: VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
                p_next: std::ptr::null(),
                dst_set: set,
                dst_binding: 112 + i,
                dst_array_element: 0,
                descriptor_count: 1,
                descriptor_type: VK_DESCRIPTOR_TYPE_STORAGE_IMAGE,
                p_image_info: &img_infos[48 + i as usize],
                p_buffer_info: std::ptr::null(),
                p_texel_buffer_view: std::ptr::null(),
            });
        }
        unsafe {
            (self.fns.update_desc_sets)(self.device, writes.len() as u32, writes.as_ptr(), 0, std::ptr::null());
        }
        Ok(set)
    }

    fn needs_copy(&self, offset: u64) -> bool {
        !offset.is_multiple_of(self.info.storage_buffer_alignment as u64)
    }

    fn materialize_buf_info(
        &self,
        slot: &Option<BufferBind>,
        temp_bufs: &mut Temps,
    ) -> Result<VkDescriptorBufferInfo, String> {
        self.materialize_buf_info_opt(slot.as_ref(), temp_bufs)
    }

    fn materialize_buf_info_opt(
        &self,
        slot: Option<&BufferBind>,
        temp_bufs: &mut Temps,
    ) -> Result<VkDescriptorBufferInfo, String> {
        match slot {
            Some(BufferBind::Vk { buffer, offset, range, mapped }) if *buffer != 0 => {
                // Metal lets a shader's part start where the GPU cannot, and then it is given a copy.
                if self.needs_copy(*offset) && *mapped >= 0x1000 && *range > 0 {
                    let length = *range as usize;
                    let tmp = self.create_buffer((length.max(16)) as u64)?;
                    let from = (*mapped + *offset as usize) as *mut u8;
                    let before = unsafe { std::slice::from_raw_parts(from, length) }.to_vec();
                    unsafe { std::ptr::copy_nonoverlapping(before.as_ptr(), tmp.mapped, length) };
                    let info = VkDescriptorBufferInfo { buffer: tmp.buffer, offset: 0, range: length.max(16) as u64 };
                    temp_bufs.copies.push(Copied { from, before, at: tmp.mapped });
                    temp_bufs.push(tmp);
                    return Ok(info);
                }
                Ok(VkDescriptorBufferInfo {
                    buffer: *buffer,
                    offset: *offset,
                    range: if *range == 0 { VK_WHOLE_SIZE } else { *range },
                })
            }
            Some(BufferBind::Inline(bytes)) => {
                let sz = bytes.len().max(16) as u64;
                let tmp = self.create_buffer(sz)?;
                unsafe {
                    if !bytes.is_empty() {
                        std::ptr::copy_nonoverlapping(bytes.as_ptr(), tmp.mapped, bytes.len());
                    }
                }
                let info = VkDescriptorBufferInfo {
                    buffer: tmp.buffer,
                    offset: 0,
                    range: sz,
                };
                temp_bufs.push(tmp);
                Ok(info)
            }
            _ => Ok(VkDescriptorBufferInfo {
                buffer: self.dummy_buf.buffer,
                offset: 0,
                range: self.dummy_buf.size,
            }),
        }
    }

    /// Execute a full Metal render pass on Vulkan 1.3 dynamic rendering.
    pub fn execute_render_pass(&self, pass: &RenderPassExec) -> Result<(), String> {
        let _guard = self.exec_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut temp_bufs = Temps::default();
        let mut allocated_sets: Vec<u64> = Vec::new();

        // Pre-allocate descriptor sets & inline vertex buffers for all draws before recording.
        let mut draw_resources: Vec<(u64, Vec<(u32, u64, u64)>)> = Vec::with_capacity(pass.draws.len());
        for draw in &pass.draws {
            if draw.pipeline == 0 {
                draw_resources.push((0, Vec::new()));
                continue;
            }
            let set = self.alloc_and_write_desc_set(&draw.vs, Some(&draw.fs), false, &mut temp_bufs)?;
            allocated_sets.push(set);
            let mut vbs = Vec::new();
            for &binding in &draw.vertex_bindings {
                if let Some(slot) = draw.vs.buffers.get(binding as usize).and_then(|s| s.as_ref()) {
                    match slot {
                        BufferBind::Vk { buffer, offset, .. } if *buffer != 0 => {
                            vbs.push((binding, *buffer, *offset));
                        }
                        BufferBind::Inline(bytes) => {
                            let tmp = self.create_buffer(bytes.len().max(16) as u64)?;
                            unsafe {
                                if !bytes.is_empty() {
                                    std::ptr::copy_nonoverlapping(bytes.as_ptr(), tmp.mapped, bytes.len());
                                }
                            }
                            vbs.push((binding, tmp.buffer, 0));
                            temp_bufs.push(tmp);
                        }
                        _ => vbs.push((binding, self.dummy_buf.buffer, 0)),
                    }
                } else {
                    vbs.push((binding, self.dummy_buf.buffer, 0));
                }
            }
            draw_resources.push((set, vbs));
        }

        let res = self.run_one_shot_locked(|cmd| {
            // Transition sampled textures before entering dynamic rendering.
            for draw in &pass.draws {
                for tex in draw.vs.textures.iter().chain(draw.fs.textures.iter()).flatten() {
                    let is_color_att = pass.color_attachments.iter().any(|c| c.image.image == tex.image);
                    let is_depth_att = pass.depth_attachment.as_ref().is_some_and(|d| d.image.image == tex.image);
                    if !is_color_att && !is_depth_att {
                        self.transition_full(cmd, tex, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL);
                    }
                }
            }
            for att in &pass.color_attachments {
                self.transition_full(cmd, &att.image, VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL);
                if let Some(ref rimg) = att.resolve_image {
                    self.transition_full(cmd, rimg, VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL);
                }
            }
            if let Some(ref d) = pass.depth_attachment {
                self.transition_full(cmd, &d.image, VK_IMAGE_LAYOUT_DEPTH_STENCIL_ATTACHMENT_OPTIMAL);
            }

            let color_infos: Vec<VkRenderingAttachmentInfo> = pass
                .color_attachments
                .iter()
                .map(|c| {
                    let (rmode, rview, rlayout) = match &c.resolve_image {
                        Some(rimg) if c.image.sample_count > 1 => (
                            1u32, // VK_RESOLVE_MODE_AVERAGE_BIT
                            rimg.view,
                            VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
                        ),
                        _ => (0u32, 0u64, VK_IMAGE_LAYOUT_UNDEFINED),
                    };
                    VkRenderingAttachmentInfo {
                        s_type: VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO,
                        p_next: std::ptr::null(),
                        image_view: c.image.view,
                        image_layout: VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
                        resolve_mode: rmode,
                        resolve_image_view: rview,
                        resolve_image_layout: rlayout,
                        load_op: c.load_op,
                        store_op: c.store_op,
                        clear_value: VkClearValue { color: c.clear_color },
                    }
                })
                .collect();

            let depth_info = pass.depth_attachment.as_ref().map(|d| VkRenderingAttachmentInfo {
                s_type: VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO,
                p_next: std::ptr::null(),
                image_view: d.image.view,
                image_layout: VK_IMAGE_LAYOUT_DEPTH_STENCIL_ATTACHMENT_OPTIMAL,
                resolve_mode: 0,
                resolve_image_view: 0,
                resolve_image_layout: VK_IMAGE_LAYOUT_UNDEFINED,
                load_op: d.load_op,
                store_op: d.store_op,
                clear_value: VkClearValue {
                    depth_stencil: VkClearDepthStencilValue {
                        depth: d.clear_depth,
                        stencil: d.clear_stencil,
                    },
                },
            });

            // Depth and stencil share one image and view; each has its own operations.
            let stencil_info = pass.depth_attachment.as_ref().and_then(|d| {
                let (load_op, store_op) = d.stencil?;
                (d.image.aspect & 4 != 0).then(|| VkRenderingAttachmentInfo { load_op, store_op, ..depth_info.unwrap() })
            });
            let depth_info = depth_info.filter(|_| pass.depth_attachment.as_ref().is_some_and(|d| d.image.aspect & 2 != 0));

            let rendering_info = VkRenderingInfo {
                s_type: VK_STRUCTURE_TYPE_RENDERING_INFO,
                p_next: std::ptr::null(),
                flags: 0,
                render_area: VkRect2D {
                    offset: [0, 0],
                    extent: [pass.width.max(1), pass.height.max(1)],
                },
                layer_count: 1,
                view_mask: 0,
                color_attachment_count: color_infos.len() as u32,
                p_color_attachments: if color_infos.is_empty() { std::ptr::null() } else { color_infos.as_ptr() },
                p_depth_attachment: depth_info.as_ref().map_or(std::ptr::null(), |d| d as *const _),
                p_stencil_attachment: stencil_info.as_ref().map_or(std::ptr::null(), |s| s as *const _),
            };

            unsafe {
                (self.fns.cmd_begin_rendering)(cmd, &rendering_info);
                for (draw, (set, vbs)) in pass.draws.iter().zip(draw_resources.iter()) {
                    if draw.pipeline == 0 || *set == 0 {
                        continue;
                    }
                    if std::env::var_os("OBUNTU_MAC_TRACE_METAL").is_some() {
                        static DRAW_LOG: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
                        let dn = DRAW_LOG.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        if dn < 15 {
                            let vs_b: Vec<usize> = draw.vs.buffers.iter().enumerate().filter_map(|(i, b)| b.as_ref().map(|_| i)).collect();
                            let fs_b: Vec<usize> = draw.fs.buffers.iter().enumerate().filter_map(|(i, b)| b.as_ref().map(|_| i)).collect();
                            let fs_t: Vec<usize> = draw.fs.textures.iter().enumerate().filter_map(|(i, t)| t.as_ref().map(|_| i)).collect();
                            eprintln!(
                                "[metal-draw] #{} pass={}x{} topo={} vp={:?} sc={:?} cull={} vbinds={:?} vs_b={:?} fs_b={:?} fs_t={:?}",
                                dn, pass.width, pass.height, draw.topology, draw.viewport, draw.scissor, draw.cull_mode, draw.vertex_bindings, vs_b, fs_b, fs_t
                            );
                        }
                    }
                    (self.fns.cmd_bind_pipeline)(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, draw.pipeline);
                    (self.fns.cmd_bind_desc_sets)(
                        cmd,
                        VK_PIPELINE_BIND_POINT_GRAPHICS,
                        self.pipeline_layout,
                        0,
                        1,
                        set,
                        0,
                        std::ptr::null(),
                    );

                    // Metal viewport has Y-up NDC, Vulkan has Y-down NDC: flip viewport Y cleanly.
                    let vp = VkViewport {
                        x: draw.viewport[0],
                        y: draw.viewport[1] + draw.viewport[3],
                        width: draw.viewport[2].max(1.0),
                        height: -draw.viewport[3].max(1.0),
                        min_depth: draw.viewport[4].clamp(0.0, 1.0),
                        max_depth: draw.viewport[5].clamp(0.0, 1.0),
                    };
                    (self.fns.cmd_set_viewport)(cmd, 0, 1, &vp);
                    let pw = pass.width.max(1);
                    let ph = pass.height.max(1);
                    let sx = draw.scissor[0].min(pw.saturating_sub(1));
                    let sy = draw.scissor[1].min(ph.saturating_sub(1));
                    let sw = draw.scissor[2].min(pw.saturating_sub(sx)).max(1);
                    let sh = draw.scissor[3].min(ph.saturating_sub(sy)).max(1);
                    let sc = VkRect2D {
                        offset: [sx as i32, sy as i32],
                        extent: [sw, sh],
                    };
                    (self.fns.cmd_set_scissor)(cmd, 0, 1, &sc);
                    (self.fns.cmd_set_cull_mode)(cmd, draw.cull_mode);
                    // Because viewport height is negated, invert front face winding to preserve Metal culling.
                    let flipped_front = if draw.front_face == 0 { 1 } else { 0 };
                    (self.fns.cmd_set_front_face)(cmd, flipped_front);
                    (self.fns.cmd_set_primitive_topology)(cmd, draw.topology);
                    (self.fns.cmd_set_blend_constants)(cmd, draw.blend_color.as_ptr());
                    (self.fns.cmd_set_depth_bias)(cmd, draw.depth_bias[0], draw.depth_bias[2], draw.depth_bias[1]);
                    for (face, f, reference) in [
                        (VK_STENCIL_FACE_FRONT_BIT, &draw.depth_stencil.front, draw.stencil_ref[0]),
                        (VK_STENCIL_FACE_BACK_BIT, &draw.depth_stencil.back, draw.stencil_ref[1]),
                    ] {
                        (self.fns.cmd_set_stencil_reference)(cmd, face, reference);
                        (self.fns.cmd_set_stencil_compare_mask)(cmd, face, f.read_mask);
                        (self.fns.cmd_set_stencil_write_mask)(cmd, face, f.write_mask);
                        (self.fns.cmd_set_stencil_op)(cmd, face, f.fail_op, f.pass_op, f.depth_fail_op, f.compare_op);
                    }
                    let has_depth = depth_info.is_some();
                    (self.fns.cmd_set_depth_test_enable)(cmd, u32::from(has_depth && draw.depth_stencil.depth_test_enable));
                    (self.fns.cmd_set_depth_write_enable)(cmd, u32::from(has_depth && draw.depth_stencil.depth_write_enable));
                    (self.fns.cmd_set_depth_compare_op)(cmd, draw.depth_stencil.depth_compare_op);
                    (self.fns.cmd_set_stencil_test_enable)(cmd, u32::from(stencil_info.is_some() && draw.depth_stencil.stencil_test_enable));

                    for &(binding, buf, off) in vbs {
                        (self.fns.cmd_bind_vertex_buffers)(cmd, binding, 1, &buf, &off);
                    }

                    match draw.kind {
                        DrawKind::Direct { vertex_start, vertex_count, instance_count, base_instance } => {
                            if vertex_count > 0 && instance_count > 0 {
                                (self.fns.cmd_draw)(cmd, vertex_count, instance_count, vertex_start, base_instance);
                            }
                        }
                        DrawKind::Indirect { arguments, offset } => (self.fns.cmd_draw_indirect)(cmd, arguments, offset, 1, 16),
                        DrawKind::IndexedIndirect { index_buffer, index_offset, index_type, arguments, offset } => {
                            (self.fns.cmd_bind_index_buffer)(cmd, index_buffer, index_offset, index_type);
                            (self.fns.cmd_draw_indexed_indirect)(cmd, arguments, offset, 1, 20);
                        }
                        DrawKind::Indexed {
                            index_buffer,
                            index_offset,
                            index_type,
                            index_count,
                            instance_count,
                            base_vertex,
                            base_instance,
                        } => {
                            if index_buffer != 0 && index_count > 0 && instance_count > 0 {
                                (self.fns.cmd_bind_index_buffer)(cmd, index_buffer, index_offset, index_type);
                                (self.fns.cmd_draw_indexed)(
                                    cmd,
                                    index_count,
                                    instance_count,
                                    0,
                                    base_vertex,
                                    base_instance,
                                );
                            }
                        }
                    }
                }
                (self.fns.cmd_end_rendering)(cmd);
            }
            // If a single-sampled attachment also had a resolve_image attached, copy into it cleanly.
            for att in &pass.color_attachments {
                if let Some(ref rimg) = att.resolve_image {
                    if att.image.sample_count <= 1 && rimg.image != att.image.image {
                        self.transition_full(cmd, &att.image, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL);
                        self.transition_full(cmd, rimg, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL);
                        let w = att.image.width.min(rimg.width).max(1);
                        let h = att.image.height.min(rimg.height).max(1);
                        let region = VkImageCopy {
                            src_subresource: VkImageSubresourceLayers {
                                aspect_mask: att.image.aspect,
                                mip_level: 0,
                                base_array_layer: 0,
                                layer_count: 1,
                            },
                            src_offset: [0, 0, 0],
                            dst_subresource: VkImageSubresourceLayers {
                                aspect_mask: rimg.aspect,
                                mip_level: 0,
                                base_array_layer: 0,
                                layer_count: 1,
                            },
                            dst_offset: [0, 0, 0],
                            extent: [w, h, 1],
                        };
                        unsafe {
                            (self.fns.cmd_copy_image)(
                                cmd,
                                att.image.image,
                                VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                                rimg.image,
                                VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                                1,
                                &region,
                            );
                        }
                    }
                }
            }
            Ok(())
        });

        if !allocated_sets.is_empty() {
            unsafe {
                let _ = (self.fns.free_desc_sets)(
                    self.device,
                    self.desc_pool,
                    allocated_sets.len() as u32,
                    allocated_sets.as_ptr(),
                );
            }
        }
        if res.is_ok() {
            temp_bufs.write_back();
        }
        for b in temp_bufs.buffers {
            self.destroy_buffer(b);
        }
        res
    }

    /// Execute a list of compute dispatches on Vulkan 1.3.
    pub fn execute_compute_pass(&self, dispatches: &[ComputeDispatchExec]) -> Result<(), String> {
        if dispatches.is_empty() {
            return Ok(());
        }
        // One that works on a copy only has its results in place once it is done, so that the
        // next has to wait for it.
        let copies = |d: &ComputeDispatchExec| d.bindings.buffers.iter().flatten().any(|b| matches!(b, BufferBind::Vk { offset, .. } if self.needs_copy(*offset)));
        if dispatches.len() > 1 && dispatches.iter().any(copies) {
            return dispatches.iter().try_for_each(|d| self.execute_compute_pass(std::slice::from_ref(d)));
        }
        let _guard = self.exec_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut temp_bufs = Temps::default();
        let mut allocated_sets: Vec<u64> = Vec::new();

        for d in dispatches {
            if d.pipeline == 0 {
                allocated_sets.push(0);
                continue;
            }
            let set = self.alloc_and_write_desc_set(&d.bindings, None, true, &mut temp_bufs)?;
            allocated_sets.push(set);
        }

        let res = self.run_one_shot_locked(|cmd| {
            for (d, &set) in dispatches.iter().zip(allocated_sets.iter()) {
                if d.pipeline == 0 || set == 0 {
                    continue;
                }
                for tex in d.bindings.textures.iter().flatten() {
                    self.transition_full(cmd, tex, VK_IMAGE_LAYOUT_GENERAL);
                }
                unsafe {
                    (self.fns.cmd_bind_pipeline)(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, d.pipeline);
                    (self.fns.cmd_bind_desc_sets)(
                        cmd,
                        VK_PIPELINE_BIND_POINT_COMPUTE,
                        self.pipeline_layout,
                        0,
                        1,
                        &set,
                        0,
                        std::ptr::null(),
                    );
                    match d.groups {
                        Groups::Direct([x, y, z]) => (self.fns.cmd_dispatch)(cmd, x, y, z),
                        Groups::Indirect { arguments, offset } => (self.fns.cmd_dispatch_indirect)(cmd, arguments, offset),
                    }
                    // Metal runs an encoder's dispatches in order, each seeing the last one's writes.
                    let barrier = VkMemoryBarrier {
                        s_type: VK_STRUCTURE_TYPE_MEMORY_BARRIER,
                        p_next: std::ptr::null(),
                        src_access_mask: VK_ACCESS_MEMORY_WRITE_BIT,
                        dst_access_mask: VK_ACCESS_MEMORY_READ_BIT | VK_ACCESS_MEMORY_WRITE_BIT,
                    };
                    (self.fns.cmd_pipeline_barrier)(
                        cmd,
                        VK_PIPELINE_STAGE_ALL_COMMANDS_BIT,
                        VK_PIPELINE_STAGE_ALL_COMMANDS_BIT,
                        0,
                        1,
                        &barrier as *const VkMemoryBarrier as *const c_void,
                        0,
                        std::ptr::null(),
                        0,
                        std::ptr::null(),
                    );
                }
            }
            Ok(())
        });

        let valid_sets: Vec<u64> = allocated_sets.into_iter().filter(|&s| s != 0).collect();
        if !valid_sets.is_empty() {
            unsafe {
                let _ = (self.fns.free_desc_sets)(
                    self.device,
                    self.desc_pool,
                    valid_sets.len() as u32,
                    valid_sets.as_ptr(),
                );
            }
        }
        if res.is_ok() {
            temp_bufs.write_back();
        }
        for b in temp_bufs.buffers {
            self.destroy_buffer(b);
        }
        res
    }
}

fn f16_to_f32(bits: u16) -> f32 {
    let sign = ((bits & 0x8000) as u32) << 16;
    let exp = ((bits >> 10) & 0x1f) as u32;
    let frac = (bits & 0x03ff) as u32;
    let f_bits = if exp == 0 {
        if frac == 0 {
            sign
        } else {
            let mut m = frac;
            let mut e = 127u32 - 14;
            while (m & 0x0400) == 0 {
                m <<= 1;
                e -= 1;
            }
            m &= 0x03ff;
            sign | (e << 23) | (m << 13)
        }
    } else if exp == 31 {
        sign | 0x7f80_0000 | (frac << 13)
    } else {
        sign | ((exp + (127 - 15)) << 23) | (frac << 13)
    };
    f32::from_bits(f_bits)
}
