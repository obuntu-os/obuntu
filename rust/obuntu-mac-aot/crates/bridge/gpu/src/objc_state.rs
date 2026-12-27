//! Stateful Objective-C Metal object store, ABI argument readers, and Vulkan 1.3 command execution.

#![allow(dead_code)]

use crate::fmt::{
    mtl_blend_factor, mtl_blend_op, mtl_compare_func, mtl_cull_mode, mtl_primitive_type,
    mtl_sampler_address_mode, mtl_sampler_filter, mtl_winding, mtl_write_mask, pixel_format_info,
    vertex_format,
};
use crate::metal::{default_metal_device, publish_presented_frame, MTLBuffer};
use crate::metallib::{MetallibFunctionInfo, ShaderStage};
use crate::msl_spirv::CompiledShader;
use crate::video::{
    iosurface_cpu_gen, iosurface_read_for_vk, iosurface_write_raw_region,
};
use crate::vk_exec::{
    BufferBind, ColorAttachmentBlendSpec, ColorAttachmentExec, ComputeDispatchExec,
    DepthAttachmentExec, DepthStencilExec, DrawCallExec, GraphicsPipelineSpec,
    Raster, RenderPassExec, SamplerSpec, StageBindingsExec, VertexAttrSpec, VertexBindingSpec,
    VulkanImageFull, VulkanSampler,
};
use crate::vk_sys::{
    VK_ATTACHMENT_LOAD_OP_CLEAR, VK_ATTACHMENT_LOAD_OP_DONT_CARE, VK_ATTACHMENT_LOAD_OP_LOAD,
    VK_ATTACHMENT_STORE_OP_DONT_CARE, VK_ATTACHMENT_STORE_OP_STORE,
};
use crate::vulkan::VulkanContext;
use obuntu_abi_foundation::strings::nsstring_to_string;
use obuntu_abi_objc::blocks::BlockLiteral;
use obuntu_abi_objc::dispatch::msg_rect_arg;
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Clone, Debug)]
pub struct CompileOptionsState {
    pub language_version: usize,
    pub fast_math_enabled: bool,
    pub preprocessor_macros_obj: usize,
    pub macros: Vec<(String, String)>,
}

impl Default for CompileOptionsState {
    fn default() -> Self {
        Self {
            language_version: 0x0003_0001,
            fast_math_enabled: true,
            preprocessor_macros_obj: 0,
            macros: Vec::new(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct TextureDescState {
    pub pixel_format: u32,
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub mipmap_level_count: u32,
    pub sample_count: u32,
    pub array_length: u32,
    pub texture_type: u32, // 2 = Type2D
    pub usage: u32,
    pub storage_mode: u32,
    pub cpu_cache_mode: u32,
    pub hazard_tracking_mode: u32,
    pub allow_gpu_optimized: bool,
}

impl Default for TextureDescState {
    fn default() -> Self {
        Self {
            pixel_format: 80, // BGRA8Unorm
            width: 1,
            height: 1,
            depth: 1,
            mipmap_level_count: 1,
            sample_count: 1,
            array_length: 1,
            texture_type: 2,
            usage: 0x05, // ShaderRead | RenderTarget
            storage_mode: 0,
            cpu_cache_mode: 0,
            hazard_tracking_mode: 0,
            allow_gpu_optimized: true,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct VertexAttrDescState {
    pub format: u32,
    pub offset: u32,
    pub buffer_index: u32,
}

#[derive(Clone, Debug)]
pub struct VertexLayoutDescState {
    pub stride: u32,
    pub step_function: u32, // 1 = PerVertex, 2 = PerInstance
    pub step_rate: u32,
}

impl Default for VertexLayoutDescState {
    fn default() -> Self {
        Self { stride: 0, step_function: 1, step_rate: 1 }
    }
}

#[derive(Clone, Debug, Default)]
pub struct VertexDescState {
    pub attributes_arr_obj: usize,
    pub layouts_arr_obj: usize,
    pub attr_objs: [usize; 32],
    pub layout_objs: [usize; 32],
}

#[derive(Clone, Debug)]
pub struct RenderPipeColorAttState {
    pub pixel_format: u32,
    pub blending_enabled: bool,
    pub rgb_blend_op: u32,
    pub alpha_blend_op: u32,
    pub src_rgb_factor: u32,
    pub dst_rgb_factor: u32,
    pub src_alpha_factor: u32,
    pub dst_alpha_factor: u32,
    pub write_mask: u32,
}

impl Default for RenderPipeColorAttState {
    fn default() -> Self {
        Self {
            pixel_format: 0,
            blending_enabled: false,
            rgb_blend_op: 0,
            alpha_blend_op: 0,
            src_rgb_factor: 1,
            dst_rgb_factor: 0,
            src_alpha_factor: 1,
            dst_alpha_factor: 0,
            write_mask: 15, // MTLColorWriteMaskAll
        }
    }
}

#[derive(Clone, Debug)]
pub struct RenderPipeDescState {
    pub label: String,
    pub vertex_function: usize,
    pub fragment_function: usize,
    pub vertex_descriptor: usize,
    pub color_attachments_arr_obj: usize,
    pub color_att_objs: [usize; 8],
    pub depth_format: u32,
    pub stencil_format: u32,
    pub sample_count: u32,
    pub rasterization_enabled: bool,
    pub alpha_to_coverage: bool,
    pub alpha_to_one: bool,
}

impl Default for RenderPipeDescState {
    fn default() -> Self {
        Self {
            label: String::new(),
            vertex_function: 0,
            fragment_function: 0,
            vertex_descriptor: 0,
            color_attachments_arr_obj: 0,
            color_att_objs: [0; 8],
            depth_format: 0,
            stencil_format: 0,
            sample_count: 1,
            rasterization_enabled: true,
            alpha_to_coverage: false,
            alpha_to_one: false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct RenderPassColorAttState {
    pub texture: usize,
    pub load_action: u32,  // 0=DontCare, 1=Load, 2=Clear
    pub store_action: u32, // 0=DontCare, 1=Store
    pub clear_color: [f64; 4],
    pub resolve_texture: usize,
    pub level: u32,
    pub slice: u32,
    pub depth_plane: u32,
}

impl Default for RenderPassColorAttState {
    fn default() -> Self {
        Self {
            texture: 0,
            load_action: 2, // Clear
            store_action: 1, // Store
            clear_color: [0.0, 0.0, 0.0, 1.0],
            resolve_texture: 0,
            level: 0,
            slice: 0,
            depth_plane: 0,
        }
    }
}

#[derive(Clone, Debug)]
pub struct RenderPassDepthAttState {
    pub texture: usize,
    pub load_action: u32,
    pub store_action: u32,
    pub clear_depth: f64,
    pub resolve_texture: usize,
    pub level: u32,
    pub slice: u32,
}

impl Default for RenderPassDepthAttState {
    fn default() -> Self {
        Self {
            texture: 0,
            load_action: 2,
            store_action: 0,
            clear_depth: 1.0,
            resolve_texture: 0,
            level: 0,
            slice: 0,
        }
    }
}

#[derive(Clone, Debug)]
pub struct RenderPassStencilAttState {
    pub texture: usize,
    pub load_action: u32,
    pub store_action: u32,
    pub clear_stencil: u32,
    pub resolve_texture: usize,
    pub level: u32,
    pub slice: u32,
}

impl Default for RenderPassStencilAttState {
    fn default() -> Self {
        Self {
            texture: 0,
            load_action: 2,
            store_action: 0,
            clear_stencil: 0,
            resolve_texture: 0,
            level: 0,
            slice: 0,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct RenderPassDescState {
    pub color_attachments_arr_obj: usize,
    pub color_att_objs: [usize; 8],
    pub depth_att_obj: usize,
    pub stencil_att_obj: usize,
    pub render_target_width: u32,
    pub render_target_height: u32,
}

#[derive(Clone, Debug)]
pub struct StencilDescState {
    pub compare_fn: u32,
    pub stencil_fail_op: u32,
    pub depth_fail_op: u32,
    pub depth_stencil_pass_op: u32,
    pub read_mask: u32,
    pub write_mask: u32,
}

impl Default for StencilDescState {
    fn default() -> Self {
        Self {
            compare_fn: 7,
            stencil_fail_op: 0,
            depth_fail_op: 0,
            depth_stencil_pass_op: 0,
            read_mask: 0xff,
            write_mask: 0xff,
        }
    }
}

#[derive(Clone, Debug)]
pub struct DepthStencilDescState {
    pub depth_compare_fn: u32,
    pub depth_write_enabled: bool,
    pub front_face_stencil: usize,
    pub back_face_stencil: usize,
    pub label: String,
}

impl Default for DepthStencilDescState {
    fn default() -> Self {
        Self {
            depth_compare_fn: 7, // Always
            depth_write_enabled: false,
            front_face_stencil: 0,
            back_face_stencil: 0,
            label: String::new(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct SamplerDescState {
    pub min_filter: u32,
    pub mag_filter: u32,
    pub mip_filter: u32,
    pub s_address: u32,
    pub t_address: u32,
    pub r_address: u32,
    pub border_color: u32,
    pub max_anisotropy: u32,
    pub lod_min: f32,
    pub lod_max: f32,
    pub lod_average: bool,
    pub compare_fn: u32,
    pub normalized_coords: bool,
    pub support_argument_buffers: bool,
    pub label: String,
}

impl Default for SamplerDescState {
    fn default() -> Self {
        Self {
            min_filter: 1,
            mag_filter: 1,
            mip_filter: 1,
            s_address: 0,
            t_address: 0,
            r_address: 0,
            border_color: 0,
            max_anisotropy: 1,
            lod_min: 0.0,
            lod_max: 1000.0,
            lod_average: false,
            compare_fn: 0,
            normalized_coords: true,
            support_argument_buffers: false,
            label: String::new(),
        }
    }
}

pub struct TextureObjState {
    pub desc: TextureDescState,
    pub vk_image: Option<Arc<VulkanImageFull>>,
    pub cpu_fallback: Vec<u8>,
    pub label: String,
    pub parent_texture: usize,
    pub parent_level: u32,
    pub parent_slice: u32,
    pub iosurface_ptr: usize,
    pub iosurface_plane: usize,
}

impl TextureObjState {
    pub fn new(desc: TextureDescState) -> Self {
        Self::new_with_iosurface(desc, 0, 0)
    }

    pub fn new_with_iosurface(desc: TextureDescState, iosurface_ptr: usize, iosurface_plane: usize) -> Self {
        let vk_image = default_metal_device().vulkan.as_ref().and_then(|vk| {
            vk.create_image_full(
                desc.width,
                desc.height,
                desc.depth,
                desc.pixel_format,
                desc.mipmap_level_count,
                desc.array_length,
                desc.sample_count,
            )
            .ok()
        });
        let bpp = pixel_format_info(desc.pixel_format).bytes_per_pixel as usize;
        let cpu_fallback = if vk_image.is_none() {
            vec![0u8; desc.width.max(1) as usize * desc.height.max(1) as usize * bpp]
        } else {
            Vec::new()
        };
        if iosurface_ptr >= 0x1000 {
            if let (Some(vk), Some(img)) = (default_metal_device().vulkan.as_ref(), vk_image.as_ref()) {
                if let Some((w, h, bytes)) = iosurface_read_for_vk(iosurface_ptr, iosurface_plane, img.bytes_per_pixel, img.is_bgra) {
                    let stride = (w as usize) * (img.bytes_per_pixel as usize);
                    let _ = vk.upload_image_region(img, 0, 0, w, h, 0, 0, &bytes, stride);
                }
            }
        }
        Self {
            desc,
            vk_image,
            cpu_fallback,
            label: String::new(),
            parent_texture: 0,
            parent_level: 0,
            parent_slice: 0,
            iosurface_ptr,
            iosurface_plane,
        }
    }
}

pub struct LibraryObjState {
    pub source: String,
    pub macros: Vec<(String, String)>,
    pub compiled: HashMap<String, CompiledShader>,
    pub metallib_funcs: HashMap<String, MetallibFunctionInfo>,
    pub label: String,
}

#[derive(Clone)]
pub struct FunctionObjState {
    pub name: String,
    pub stage: ShaderStage,
    pub spirv: Option<Vec<u32>>,
    pub workgroup_size: [u32; 3],
    pub label: String,
}

pub struct RenderPipelineObjState {
    pub label: String,
    pub spec: Option<GraphicsPipelineSpec>,
    /// By topology, the formats of the colours and of the depth, samples and how it is filled.
    pub pipelines: HashMap<(u32, Vec<u32>, u32, u32, Raster), u64>,
    pub vertex_bindings: Vec<u32>,
    pub vk_ctx: Option<Arc<VulkanContext>>,
}

impl RenderPipelineObjState {
    pub fn pipeline_for_pass(&mut self, vk_topo: u32, color_fmts: &[u32], depth_fmt: u32, samples: u32, raster: Raster) -> u64 {
        let pass_samples = samples.max(1);
        let key = (vk_topo, color_fmts.to_vec(), depth_fmt, pass_samples, raster);
        if let Some(&p) = self.pipelines.get(&key) {
            return p;
        }
        let (Some(ref vk), Some(ref base_spec)) = (&self.vk_ctx, &self.spec) else {
            return 0;
        };
        let mut s = base_spec.clone();
        (s.topology, s.raster) = (vk_topo, raster);
        s.sample_count = pass_samples;
        if !color_fmts.is_empty() {
            if s.color_attachments.len() != color_fmts.len() {
                let template = s.color_attachments.first().cloned().unwrap_or_default();
                s.color_attachments = color_fmts
                    .iter()
                    .enumerate()
                    .map(|(i, &fmt)| {
                        let mut c = s.color_attachments.get(i).cloned().unwrap_or_else(|| template.clone());
                        c.vk_format = fmt;
                        c
                    })
                    .collect();
            } else {
                for (c, &fmt) in s.color_attachments.iter_mut().zip(color_fmts.iter()) {
                    c.vk_format = fmt;
                }
            }
        }
        // One format serves both: a pass with a combined image attaches its stencil too.
        let info = crate::fmt::PixelAspects::of_vk(depth_fmt);
        s.depth_vk_format = if info.depth { depth_fmt } else { 0 };
        s.stencil_vk_format = if info.stencil { depth_fmt } else { 0 };
        match vk.create_graphics_pipeline(&s) {
            Ok(p) => {
                self.pipelines.insert(key, p);
                return p;
            }
            Err(e) => {
                if std::env::var_os("OBUNTU_MAC_TRACE_METAL").is_some() {
                    eprintln!("[metal-pso-variant-err] label={:?} topo={} cfmts={:?} dfmt={} err={}", self.label, vk_topo, color_fmts, depth_fmt, e);
                }
            }
        }
        0
    }
}

impl Drop for RenderPipelineObjState {
    fn drop(&mut self) {
        if let Some(ref vk) = self.vk_ctx {
            for (_, p) in self.pipelines.drain() {
                vk.destroy_pipeline(p);
            }
        }
    }
}

pub struct ComputePipelineObjState {
    pub label: String,
    /// The kernel; its pipelines are made for each threadgroup (and partial grid) size used.
    pub spirv: Vec<u32>,
    pub pipelines: HashMap<([u32; 3], [u32; 3]), u64>,
    pub vk_ctx: Option<Arc<VulkanContext>>,
}

impl ComputePipelineObjState {
    /// The pipeline for a dispatch, or 0 if the kernel cannot run.
    pub fn pipeline_for(&mut self, group: [u32; 3], grid: [u32; 3]) -> u64 {
        if let Some(&p) = self.pipelines.get(&(group, grid)) {
            return p;
        }
        let Some(vk) = &self.vk_ctx else { return 0 };
        if self.spirv.is_empty() {
            return 0;
        }
        match vk.create_compute_pipeline(&self.spirv, group, grid) {
            Ok(p) => {
                self.pipelines.insert((group, grid), p);
                p
            }
            Err(e) => {
                eprintln!("[obuntu-mac-aot] compute pipeline {:?} for {group:?} threads: {e}", self.label);
                0
            }
        }
    }
}

impl Drop for ComputePipelineObjState {
    fn drop(&mut self) {
        if let Some(ref vk) = self.vk_ctx {
            for &p in self.pipelines.values() {
                vk.destroy_pipeline(p);
            }
        }
    }
}

pub struct DrawableObjState {
    pub layer_ptr: usize,
    pub texture_obj: usize,
    pub drawable_id: u64,
    pub presented: bool,
}

#[derive(Clone)]
pub enum BlitOp {
    CopyBufToBuf {
        src_buf_obj: usize,
        src_off: u64,
        dst_buf_obj: usize,
        dst_off: u64,
        size: u64,
    },
    CopyBufToTex {
        src_buf_obj: usize,
        src_off: u64,
        src_bpr: u32,
        src_bpi: u32,
        dst_tex_obj: usize,
        dst_x: u32,
        dst_y: u32,
        w: u32,
        h: u32,
        dst_mip: u32,
        dst_slice: u32,
    },
    CopyTexToBuf {
        src_tex_obj: usize,
        src_x: u32,
        src_y: u32,
        w: u32,
        h: u32,
        src_mip: u32,
        src_slice: u32,
        dst_buf_obj: usize,
        dst_off: u64,
        dst_bpr: u32,
        dst_bpi: u32,
    },
    CopyTexToTex {
        src_tex_obj: usize,
        src_x: u32,
        src_y: u32,
        src_mip: u32,
        src_slice: u32,
        dst_tex_obj: usize,
        dst_x: u32,
        dst_y: u32,
        dst_mip: u32,
        dst_slice: u32,
        w: u32,
        h: u32,
    },
    FillBuf {
        dst_buf_obj: usize,
        offset: u64,
        length: u64,
        value: u8,
    },
    GenMipmaps {
        tex_obj: usize,
    },
}

pub enum RecordedPass {
    Render(RenderPassExec),
    Blit(Vec<BlitOp>),
    Compute(Vec<ComputeDispatchExec>),
}

#[derive(Default)]
pub struct SharedEventState {
    pub value: u64,
    pub listeners: Vec<(u64, usize)>, // (target_value, copied_block_ptr)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EventStep {
    Signal(usize, u64),
    Wait(usize, u64),
}
pub struct CommandBufferObjState {
    pub queue_obj: usize,
    pub passes: Vec<RecordedPass>,
    pub present_drawables: Vec<usize>,
    pub scheduled_handlers: Vec<usize>,
    pub completed_handlers: Vec<usize>,
    /// What it says or waits for of events, each after that many of its passes.
    pub steps: std::collections::VecDeque<(usize, EventStep)>,
    pub status: usize, // 0=NotEnqueued, 1=Enqueued, 2=Committed, 3=Scheduled, 4=Completed, 5=Error
    pub label: String,
    /// When the GPU began and ended it, in seconds since the start of the computer.
    pub ran: (f64, f64),
}

/// The clock Metal gives times by.
fn now_seconds() -> f64 {
    obuntu_abi_darwin::mach_ipc::mach_absolute_time() as f64 * 1e-9
}

impl Default for CommandBufferObjState {
    fn default() -> Self {
        Self {
            queue_obj: 0,
            passes: Vec::new(),
            present_drawables: Vec::new(),
            scheduled_handlers: Vec::new(),
            completed_handlers: Vec::new(),
            steps: Default::default(),
            status: 0,
            label: String::new(),
            ran: (0.0, 0.0),
        }
    }
}

pub struct RenderEncoderObjState {
    pub cmd_buf_obj: usize,
    pub ended: bool,
    pub width: u32,
    pub height: u32,
    pub color_attachments: Vec<ColorAttachmentExec>,
    pub depth_attachment: Option<DepthAttachmentExec>,
    pub draws: Vec<DrawCallExec>,
    pub pipeline_obj: usize,
    pub depth_stencil: DepthStencilExec,
    pub viewport: [f32; 6],
    pub scissor: [u32; 4],
    pub cull_mode: u32,
    pub front_face: u32,
    pub raster: Raster,
    pub blend_color: [f32; 4],
    pub depth_bias: [f32; 3],
    pub stencil_ref: [u32; 2],
    pub vs: StageBindingsExec,
    pub fs: StageBindingsExec,
    pub label: String,
}

pub struct BlitEncoderObjState {
    pub cmd_buf_obj: usize,
    pub ended: bool,
    pub ops: Vec<BlitOp>,
    pub label: String,
}

pub struct ComputeEncoderObjState {
    pub cmd_buf_obj: usize,
    pub ended: bool,
    pub pipeline_obj: usize,
    pub bindings: StageBindingsExec,
    pub dispatches: Vec<ComputeDispatchExec>,
    pub label: String,
}

#[derive(Clone, Copy, Debug)]
pub enum ArrayKind {
    RenderPassColor(usize),     // parent MTLRenderPassDescriptor obj
    RenderPipelineColor(usize), // parent MTLRenderPipelineDescriptor obj
    VertexAttr(usize),          // parent MTLVertexDescriptor obj
    VertexLayout(usize),        // parent MTLVertexDescriptor obj
}

pub struct ObjcMetalStore {
    pub buffers: HashMap<usize, MTLBuffer>,
    pub textures: HashMap<usize, TextureObjState>,
    pub samplers: HashMap<usize, Arc<VulkanSampler>>,
    pub depth_stencils: HashMap<usize, DepthStencilExec>,
    pub libraries: HashMap<usize, LibraryObjState>,
    pub functions: HashMap<usize, FunctionObjState>,
    pub render_pipelines: HashMap<usize, RenderPipelineObjState>,
    pub compute_pipelines: HashMap<usize, ComputePipelineObjState>,
    pub drawables: HashMap<usize, DrawableObjState>,
    pub command_buffers: HashMap<usize, CommandBufferObjState>,
    /// Buffers that wait: which, for what event and for which value.
    pub waiting: Vec<(usize, usize, u64)>,
    /// By queue, the buffers behind one that waits.
    pub lines: HashMap<usize, std::collections::VecDeque<usize>>,
    pub render_encoders: HashMap<usize, RenderEncoderObjState>,
    pub blit_encoders: HashMap<usize, BlitEncoderObjState>,
    pub compute_encoders: HashMap<usize, ComputeEncoderObjState>,
    pub compile_options: HashMap<usize, CompileOptionsState>,
    pub texture_descs: HashMap<usize, TextureDescState>,
    pub vertex_descs: HashMap<usize, VertexDescState>,
    pub vertex_attrs: HashMap<usize, VertexAttrDescState>,
    pub vertex_layouts: HashMap<usize, VertexLayoutDescState>,
    pub render_pipe_descs: HashMap<usize, RenderPipeDescState>,
    pub render_pipe_color_atts: HashMap<usize, RenderPipeColorAttState>,
    pub render_pass_descs: HashMap<usize, RenderPassDescState>,
    pub render_pass_color_atts: HashMap<usize, RenderPassColorAttState>,
    pub render_pass_depth_atts: HashMap<usize, RenderPassDepthAttState>,
    pub render_pass_stencil_atts: HashMap<usize, RenderPassStencilAttState>,
    pub depth_stencil_descs: HashMap<usize, DepthStencilDescState>,
    pub stencil_descs: HashMap<usize, StencilDescState>,
    pub sampler_descs: HashMap<usize, SamplerDescState>,
    pub func_const_values: HashMap<usize, HashMap<u32, u64>>,
    pub func_const_named: HashMap<usize, HashMap<String, u64>>,
    pub array_parents: HashMap<usize, ArrayKind>,
    pub layer_sizes: HashMap<usize, (u32, u32)>,
    pub layer_formats: HashMap<usize, u32>,
    pub observers: HashMap<usize, usize>,
    pub labels: HashMap<usize, String>,
    /// The surface and the plane that an image is of.
    pub vk_image_to_iosurface: HashMap<u64, (usize, usize)>,
    pub vk_image_synced_gen: HashMap<u64, u64>,
    pub shared_events: HashMap<usize, SharedEventState>,
    pub event_listener_queues: HashMap<usize, usize>,
    pub compute_pipe_descs: HashMap<usize, usize>,
    /// What each object keeps alive, by what it is to it.
    pub kept: HashMap<usize, HashMap<(&'static str, usize), crate::objc_own::Kept>>,
}

static METAL_STORE: OnceLock<Mutex<ObjcMetalStore>> = OnceLock::new();
static NEXT_DRAWABLE_ID: AtomicU64 = AtomicU64::new(1);

pub fn next_drawable_id() -> u64 {
    NEXT_DRAWABLE_ID.fetch_add(1, Ordering::Relaxed)
}

pub fn metal_store() -> &'static Mutex<ObjcMetalStore> {
    METAL_STORE.get_or_init(|| {
        Mutex::new(ObjcMetalStore {
            buffers: HashMap::new(),
            textures: HashMap::new(),
            samplers: HashMap::new(),
            depth_stencils: HashMap::new(),
            libraries: HashMap::new(),
            functions: HashMap::new(),
            render_pipelines: HashMap::new(),
            compute_pipelines: HashMap::new(),
            drawables: HashMap::new(),
            command_buffers: HashMap::new(),
            waiting: Vec::new(),
            lines: HashMap::new(),
            render_encoders: HashMap::new(),
            blit_encoders: HashMap::new(),
            compute_encoders: HashMap::new(),
            compile_options: HashMap::new(),
            texture_descs: HashMap::new(),
            vertex_descs: HashMap::new(),
            vertex_attrs: HashMap::new(),
            vertex_layouts: HashMap::new(),
            render_pipe_descs: HashMap::new(),
            render_pipe_color_atts: HashMap::new(),
            render_pass_descs: HashMap::new(),
            render_pass_color_atts: HashMap::new(),
            render_pass_depth_atts: HashMap::new(),
            render_pass_stencil_atts: HashMap::new(),
            depth_stencil_descs: HashMap::new(),
            stencil_descs: HashMap::new(),
            sampler_descs: HashMap::new(),
            func_const_values: HashMap::new(),
            func_const_named: HashMap::new(),
            array_parents: HashMap::new(),
            layer_sizes: HashMap::new(),
            layer_formats: HashMap::new(),
            observers: HashMap::new(),
            labels: HashMap::new(),
            vk_image_to_iosurface: HashMap::new(),
            vk_image_synced_gen: HashMap::new(),
            shared_events: HashMap::new(),
            event_listener_queues: HashMap::new(),
            compute_pipe_descs: HashMap::new(),
            kept: HashMap::new(),
        })
    })
}

// ---- ABI helpers ----

pub fn read_nsstring(ptr: usize) -> String {
    if ptr < 0x1000 {
        return String::new();
    }
    if let Some(s) = nsstring_to_string(ptr as *const c_void) {
        return s;
    }
    unsafe { CStr::from_ptr(ptr as *const c_char).to_string_lossy().into_owned() }
}

pub fn read_f64(fp_idx: usize, reg_bits: usize) -> f64 {
    obuntu_abi_objc::dispatch::msg_f64(fp_idx, reg_bits)
}

pub fn read_f32(fp_idx: usize, reg_bits: usize) -> f32 {
    obuntu_abi_objc::dispatch::msg_f32(fp_idx, reg_bits)
}

pub fn read_clear_color(a0: usize, a1: usize, a2: usize, a3: usize) -> [f64; 4] {
    // Four doubles by value: on the stack from x86_64 code, in registers from arm64 code.
    if obuntu_abi_objc::dispatch::msg_has_stack_args() {
        return msg_rect_arg();
    }
    let arg = obuntu_abi_objc::dispatch::msg_f64;
    [arg(0, a0), arg(1, a1), arg(2, a2), arg(3, a3)]
}

/// Read `MTLRegion` (`{ origin: [usize; 3], size: [usize; 3] }`) passed by pointer in `a0`.
pub fn read_mtl_region(ptr: usize, default_w: u32, default_h: u32) -> (u32, u32, u32, u32) {
    if ptr >= 0x10000 {
        let raw = unsafe { *(ptr as *const [usize; 6]) };
        let x = raw[0] as u32;
        let y = raw[1] as u32;
        let w = (raw[3] as u32).max(1);
        let h = (raw[4] as u32).max(1);
        if w <= 32768 && h <= 32768 {
            return (x, y, w, h);
        }
    }
    (0, 0, default_w.max(1), default_h.max(1))
}

/// Read `MTLSize` (`[usize; 3]`) passed either by pointer (`>= 0x10000`) or by scalar registers.
pub fn mtl_load_action_to_vk(action: u32) -> u32 {
    match action {
        0 => VK_ATTACHMENT_LOAD_OP_DONT_CARE,
        1 => VK_ATTACHMENT_LOAD_OP_LOAD,
        _ => VK_ATTACHMENT_LOAD_OP_CLEAR,
    }
}

pub fn mtl_store_action_to_vk(action: u32) -> u32 {
    match action {
        0 => VK_ATTACHMENT_STORE_OP_DONT_CARE,
        _ => VK_ATTACHMENT_STORE_OP_STORE,
    }
}

pub fn build_sampler_spec(d: &SamplerDescState) -> SamplerSpec {
    let vk_border = match d.border_color {
        1 => 2, // VK_BORDER_COLOR_FLOAT_OPAQUE_BLACK
        2 => 4, // VK_BORDER_COLOR_FLOAT_OPAQUE_WHITE
        _ => 0, // VK_BORDER_COLOR_FLOAT_TRANSPARENT_BLACK
    };
    SamplerSpec {
        min_filter: mtl_sampler_filter(d.min_filter),
        mag_filter: mtl_sampler_filter(d.mag_filter),
        mip_filter: if d.mip_filter == 2 { 1 } else { 0 },
        s_address: mtl_sampler_address_mode(d.s_address),
        t_address: mtl_sampler_address_mode(d.t_address),
        r_address: mtl_sampler_address_mode(d.r_address),
        border_color: vk_border,
        max_anisotropy: (d.max_anisotropy.max(1)) as f32,
        lod_min: d.lod_min,
        lod_max: d.lod_max,
        compare_enable: d.compare_fn != 0,
        compare_op: mtl_compare_func(d.compare_fn),
        normalized_coords: d.normalized_coords,
    }
}

pub fn build_graphics_pipeline_spec(
    st: &ObjcMetalStore,
    desc: &RenderPipeDescState,
) -> Option<(GraphicsPipelineSpec, Vec<u32>)> {
    let vs = st.functions.get(&desc.vertex_function)?;
    let vs_spirv = vs.spirv.clone()?;
    let fs_spirv = match desc.fragment_function {
        0 => None,
        f => Some(st.functions.get(&f)?.spirv.clone()?),
    };

    let mut color_attachments = Vec::new();
    for &att_obj in &desc.color_att_objs {
        if att_obj == 0 {
            continue;
        }
        if let Some(att) = st.render_pipe_color_atts.get(&att_obj) {
            if att.pixel_format == 0 {
                continue;
            }
            let pfi = pixel_format_info(att.pixel_format);
            color_attachments.push(ColorAttachmentBlendSpec {
                vk_format: pfi.vk,
                blend_enable: att.blending_enabled,
                src_color: mtl_blend_factor(att.src_rgb_factor),
                dst_color: mtl_blend_factor(att.dst_rgb_factor),
                color_op: mtl_blend_op(att.rgb_blend_op),
                src_alpha: mtl_blend_factor(att.src_alpha_factor),
                dst_alpha: mtl_blend_factor(att.dst_alpha_factor),
                alpha_op: mtl_blend_op(att.alpha_blend_op),
                write_mask: mtl_write_mask(att.write_mask),
            });
        }
    }
    // Default single BGRA8 color attachment if none configured yet
    if color_attachments.is_empty() && desc.depth_format == 0 {
        color_attachments.push(ColorAttachmentBlendSpec {
            vk_format: 44, // BGRA8Unorm
            blend_enable: false,
            src_color: 1,
            dst_color: 0,
            color_op: 0,
            src_alpha: 1,
            dst_alpha: 0,
            alpha_op: 0,
            write_mask: 0x0f,
        });
    }

    let mut vertex_attrs = Vec::new();
    let mut vertex_bindings = Vec::new();
    let mut binding_ids = Vec::new();
    if let Some(vd) = st.vertex_descs.get(&desc.vertex_descriptor) {
        let mut used_bindings = std::collections::BTreeSet::new();
        for (loc, &aobj) in vd.attr_objs.iter().enumerate() {
            if aobj == 0 {
                continue;
            }
            if let Some(a) = st.vertex_attrs.get(&aobj) {
                if a.format == 0 {
                    continue;
                }
                if let Some((vk_fmt, _)) = vertex_format(a.format) {
                    used_bindings.insert(a.buffer_index);
                    vertex_attrs.push(VertexAttrSpec {
                        location: loc as u32,
                        binding: a.buffer_index,
                        vk_format: vk_fmt,
                        offset: a.offset,
                    });
                }
            }
        }
        for (bidx, &lobj) in vd.layout_objs.iter().enumerate() {
            let bidx_u32 = bidx as u32;
            let stride = if lobj != 0 {
                st.vertex_layouts.get(&lobj).map(|l| l.stride).unwrap_or(0)
            } else {
                0
            };
            if stride == 0 && !used_bindings.contains(&bidx_u32) {
                continue;
            }
            let step_fn = if lobj != 0 {
                st.vertex_layouts.get(&lobj).map(|l| l.step_function).unwrap_or(1)
            } else {
                1
            };
            let input_rate = if step_fn == 2 { 1 } else { 0 };
            vertex_bindings.push(VertexBindingSpec { binding: bidx_u32, stride, input_rate });
            binding_ids.push(bidx_u32);
        }
    }

    let depth_vk_format = if desc.depth_format != 0 {
        pixel_format_info(desc.depth_format).vk
    } else {
        0
    };
    let stencil_vk_format = if desc.stencil_format != 0 {
        pixel_format_info(desc.stencil_format).vk
    } else {
        0
    };

    let spec = GraphicsPipelineSpec {
        vs_spirv,
        fs_spirv,
        color_attachments,
        depth_vk_format,
        stencil_vk_format,
        sample_count: desc.sample_count.max(1),
        rasterization_enabled: desc.rasterization_enabled,
        alpha_to_coverage: desc.alpha_to_coverage,
        alpha_to_one: desc.alpha_to_one,
        vertex_bindings,
        vertex_attrs,
        topology: 3, // TRIANGLE_LIST
        raster: Default::default(),
    };
    Some((spec, binding_ids))
}

pub fn mtl_cull_and_front(cull: u32, winding: u32) -> (u32, u32) {
    (mtl_cull_mode(cull), mtl_winding(winding))
}

pub fn mtl_prim_to_vk(prim: u32) -> u32 {
    mtl_primitive_type(prim)
}

pub fn sync_iosurface_to_vk_if_dirty(vk: &Arc<VulkanContext>, img: &VulkanImageFull) {
    let (surf_ptr, plane, cur_gen) = {
        let st = metal_store().lock().unwrap_or_else(|e| e.into_inner());
        let Some(&(surf_ptr, plane)) = st.vk_image_to_iosurface.get(&img.image) else {
            return;
        };
        let last_gen = st.vk_image_synced_gen.get(&img.image).copied().unwrap_or(0);
        let cur_gen = iosurface_cpu_gen(surf_ptr);
        if cur_gen <= last_gen {
            return;
        }
        (surf_ptr, plane, cur_gen)
    };
    if let Some((w, h, bytes)) = iosurface_read_for_vk(surf_ptr, plane, img.bytes_per_pixel, img.is_bgra) {
        let stride = (w as usize) * (img.bytes_per_pixel as usize);
        if vk.upload_image_region(img, 0, 0, w, h, 0, 0, &bytes, stride).is_ok() {
            let mut st = metal_store().lock().unwrap_or_else(|e| e.into_inner());
            st.vk_image_synced_gen.insert(img.image, cur_gen);
        }
    }
}

pub fn sync_vk_to_iosurface_if_backed(vk: &Arc<VulkanContext>, img: &VulkanImageFull) {
    let backed = metal_store().lock().unwrap_or_else(|e| e.into_inner()).vk_image_to_iosurface.get(&img.image).copied();
    let Some((surface, plane)) = backed else { return };
    let Ok(bytes) = vk.download_image_region(img, 0, 0, img.width, img.height, 0, 0) else { return };
    let n = img.bytes_per_pixel as usize;
    iosurface_write_raw_region(surface, plane, 0, 0, img.width, img.height, &bytes, img.width as usize * n, n, img.is_bgra);
    let gen = iosurface_cpu_gen(surface);
    metal_store().lock().unwrap_or_else(|e| e.into_inner()).vk_image_synced_gen.insert(img.image, gen);
}

pub fn signal_shared_event_value(event_obj: usize, value: u64) {
    if event_obj < 0x1000 {
        return;
    }
    let ready: Vec<(u64, usize)> = {
        let mut st = metal_store().lock().unwrap_or_else(|e| e.into_inner());
        let ev = st.shared_events.entry(event_obj).or_default();
        if value > ev.value {
            ev.value = value;
        }
        let cur = ev.value;
        let mut fired = Vec::new();
        ev.listeners.retain(|&(target, blk)| {
            if cur >= target {
                fired.push((cur, blk));
                false
            } else {
                true
            }
        });
        fired
    };
    for (cur_val, blk) in ready {
        invoke_event_block(blk, event_obj, cur_val);
        obuntu_abi_objc::blocks::block_release(blk as *mut c_void);
    }
    wake(event_obj, value);
}

pub fn invoke_event_block(block_ptr: usize, event_obj: usize, value: u64) {
    if block_ptr < 0x1000 {
        return;
    }
    let invoke_ptr = unsafe { (*(block_ptr as *const BlockLiteral)).invoke };
    if invoke_ptr.is_null() {
        return;
    }
    let f: extern "C" fn(*mut c_void, *mut c_void, u64) = unsafe { std::mem::transmute(invoke_ptr) };
    f(block_ptr as *mut c_void, event_obj as *mut c_void, value);
}

/// Runs what was recorded in a command buffer, in the order the buffers of its queue were
/// given. One that waits for an event that has not happened goes on when it does, and those
/// after it in the queue with it.
pub fn commit_command_buffer(cmd_obj: usize) {
    // Its handlers may let go of it.
    obuntu_abi_objc::dispatch::objc_retain(cmd_obj as *mut c_void);
    default_metal_device().command_buffers_submitted.fetch_add(1, Ordering::Relaxed);
    let stands = {
        let mut st = metal_store().lock().unwrap_or_else(|e| e.into_inner());
        let queue = match st.command_buffers.get_mut(&cmd_obj) {
            Some(cb) => {
                cb.status = COMMITTED;
                cb.queue_obj
            }
            None => 0,
        };
        let line = st.lines.get_mut(&queue).filter(|_| queue != 0);
        line.map(|l| l.push_back(cmd_obj)).is_some()
    };
    if !stands {
        go_on(cmd_obj);
    }
}
const COMMITTED: usize = 2;
const COMPLETED: usize = 4;
/// Told each time a command buffer is done.
static DONE: std::sync::Condvar = std::sync::Condvar::new();
/// Waits until a command buffer is done, wherever it is run.
pub fn wait_for_command_buffer(cmd_obj: usize) {
    let mut st = metal_store().lock().unwrap_or_else(|e| e.into_inner());
    while st.command_buffers.get(&cmd_obj).is_some_and(|c| (COMMITTED..COMPLETED).contains(&c.status)) {
        st = DONE.wait(st).unwrap_or_else(|e| e.into_inner());
    }
}
/// Runs a buffer, and those of its queue that waited behind it.
fn go_on(first: usize) {
    let mut next = Some(first);
    while let Some(cmd_obj) = next.take() {
        if !run_command_buffer(cmd_obj) {
            return;
        }
        let mut st = metal_store().lock().unwrap_or_else(|e| e.into_inner());
        let queue = st.command_buffers.get(&cmd_obj).map_or(0, |c| c.queue_obj);
        // The GPU is done, and with it what was kept for it.
        st.end_uses(cmd_obj);
        if let Some(line) = st.lines.get_mut(&queue) {
            next = line.pop_front();
            if next.is_none() {
                st.lines.remove(&queue);
            }
        }
        drop(st);
        obuntu_abi_objc::dispatch::objc_release(cmd_obj as *mut c_void);
        crate::objc_own::let_go();
    }
}
/// Goes on with those that waited for an event.
fn wake(event_obj: usize, value: u64) {
    loop {
        let ready = {
            let mut st = metal_store().lock().unwrap_or_else(|e| e.into_inner());
            let i = st.waiting.iter().position(|w| w.1 == event_obj && w.2 <= value);
            i.map(|i| st.waiting.remove(i).0)
        };
        match ready {
            Some(c) => go_on(c),
            None => return,
        }
    }
}
/// Runs what is left of a buffer; false if it has to wait for an event.
fn run_command_buffer(cmd_obj: usize) -> bool {
    let mut stats = Stats::default();
    let began = now_seconds();
    if let Some(cb) = metal_store().lock().unwrap_or_else(|e| e.into_inner()).command_buffers.get_mut(&cmd_obj).filter(|c| c.ran.0 == 0.0) {
        cb.ran.0 = began;
    }
    loop {
        let (passes, step) = {
            let mut st = metal_store().lock().unwrap_or_else(|e| e.into_inner());
            let Some(cb) = st.command_buffers.get_mut(&cmd_obj) else { return true };
            match cb.steps.pop_front() {
                Some((at, step)) => {
                    let now: Vec<RecordedPass> = cb.passes.drain(..at.min(cb.passes.len())).collect();
                    // The places of the rest are counted from here.
                    cb.steps.iter_mut().for_each(|s| s.0 = s.0.saturating_sub(at));
                    (now, Some(step))
                }
                None => (std::mem::take(&mut cb.passes), None),
            }
        };
        run_passes(passes, &mut stats);
        match step {
            Some(EventStep::Signal(event, value)) => signal_shared_event_value(event, value),
            Some(EventStep::Wait(event, value)) => {
                let mut st = metal_store().lock().unwrap_or_else(|e| e.into_inner());
                if st.shared_events.entry(event).or_default().value < value {
                    let queue = st.command_buffers.get(&cmd_obj).map_or(0, |c| c.queue_obj);
                    // Others of its queue stand behind it now.
                    if queue != 0 {
                        st.lines.entry(queue).or_default();
                    }
                    st.waiting.push((cmd_obj, event, value));
                    return false;
                }
            }
            None => break,
        }
    }
    finish(cmd_obj, stats);
    true
}
#[derive(Default)]
struct Stats {
    pass_count: usize,
    exec_draws: usize,
    skipped_draws: usize,
    blit_ops: usize,
    compute_dispatches: usize,
}
fn run_passes(passes: Vec<RecordedPass>, stats: &mut Stats) {
    let Stats { pass_count, exec_draws, skipped_draws, blit_ops, compute_dispatches } = stats;
    let dev = default_metal_device();
    let trace = std::env::var_os("OBUNTU_MAC_TRACE_METAL").is_some();


    if let Some(ref vk) = dev.vulkan {
        for pass in passes {
            *pass_count += 1;
            match pass {
                RecordedPass::Render(rpass) => {
                    // Sync any CPU-modified IOSurface textures before reading/loading them on GPU.
                    for att in &rpass.color_attachments {
                        if att.load_op == VK_ATTACHMENT_LOAD_OP_LOAD {
                            sync_iosurface_to_vk_if_dirty(vk, &att.image);
                        }
                    }
                    for d in &rpass.draws {
                        if d.pipeline != 0 { *exec_draws += 1; } else { *skipped_draws += 1; }
                        for tex in d.vs.textures.iter().chain(d.fs.textures.iter()).flatten() {
                            sync_iosurface_to_vk_if_dirty(vk, tex);
                        }
                    }
                    if let Err(e) = vk.execute_render_pass(&rpass) {
                        if trace {
                            eprintln!("[metal-vk-err] render pass ({}x{}, draws={}): {e}", rpass.width, rpass.height, rpass.draws.len());
                        }
                    }
                    // Tracing: one pixel of every attachment after each pass, at `x,y` in 1/1000ths.
                    if let Some((x, y)) = std::env::var("OBUNTU_MAC_TRACE_PIXEL").ok().and_then(|v| {
                        let (x, y) = v.split_once(',')?;
                        Some((x.parse::<u32>().ok()?, y.parse::<u32>().ok()?))
                    }) {
                        for (n, att) in rpass.color_attachments.iter().enumerate() {
                            let img = &att.image;
                            let px = vk.download_image_region(img, img.width * x / 1000, img.height * y / 1000, 1, 1, 0, 0);
                            eprintln!(
                                "[metal-pixel] pass={pass_count} att={n} image={:#x} {}x{} format={} load={} draws={} px={:?} textures={:x?}",
                                img.image,
                                img.width,
                                img.height,
                                img.vk_format,
                                att.load_op,
                                rpass.draws.len(),
                                px,
                                rpass.draws.iter().flat_map(|d| d.fs.textures.iter().flatten().map(|t| t.image)).collect::<std::collections::BTreeSet<_>>()
                            );
                        }
                    }
                    // Read back any IOSurface-backed color or MSAA-resolve attachments into IoSurfaceHandle.data.
                    for att in &rpass.color_attachments {
                        if let Some(ref rimg) = att.resolve_image {
                            sync_vk_to_iosurface_if_backed(vk, rimg);
                        }
                        if att.image.sample_count <= 1 {
                            sync_vk_to_iosurface_if_backed(vk, &att.image);
                        }
                    }
                }
                RecordedPass::Compute(dispatches) => {
                    *compute_dispatches += dispatches.len();
                    for d in &dispatches {
                        for tex in d.bindings.textures.iter().flatten() {
                            sync_iosurface_to_vk_if_dirty(vk, tex);
                        }
                    }
                    if let Err(e) = vk.execute_compute_pass(&dispatches) {
                        if trace {
                            eprintln!("[metal-vk-err] compute pass ({}): {e}", dispatches.len());
                        }
                    }
                    for d in &dispatches {
                        for tex in d.bindings.textures.iter().flatten() {
                            sync_vk_to_iosurface_if_backed(vk, tex);
                        }
                    }
                }
                RecordedPass::Blit(ops) => {
                    *blit_ops += ops.len();
                    execute_blit_ops(vk, &ops);
                }
            }
        }
    }
}
fn finish(cmd_obj: usize, stats: Stats) {
    let ended = now_seconds();
    let Stats { pass_count, exec_draws, skipped_draws, blit_ops, compute_dispatches } = stats;
    let trace = std::env::var_os("OBUNTU_MAC_TRACE_METAL").is_some();
    let (drawables, handlers) = {
        let mut st = metal_store().lock().unwrap_or_else(|e| e.into_inner());
        let Some(cb) = st.command_buffers.get_mut(&cmd_obj) else { return };
        let handlers: Vec<usize> = std::mem::take(&mut cb.scheduled_handlers).into_iter().chain(std::mem::take(&mut cb.completed_handlers)).collect();
        (std::mem::take(&mut cb.present_drawables), handlers)
    };
    if trace {
        for (ptr, words) in std::mem::take(&mut *TRACED_INDIRECT.lock().unwrap()) {
            let args = unsafe { std::slice::from_raw_parts(ptr as *const u32, words) };
            eprintln!("[metal-indirect] args={args:?}");
        }
    }
    if trace && drawables.is_empty() && (exec_draws > 0 || skipped_draws > 0 || blit_ops > 0 || compute_dispatches > 0) {
        static OFF_CB: AtomicU64 = AtomicU64::new(0);
        let n = OFF_CB.fetch_add(1, Ordering::Relaxed);
        if n < 400 {
            eprintln!("[metal-commit] cb={} passes={} draws={} skipped_draws={} blits={} computes={}", n, pass_count, exec_draws, skipped_draws, blit_ops, compute_dispatches);
        }
    }

    for d_obj in drawables {
        present_drawable_with_stats(d_obj, pass_count, exec_draws, skipped_draws, blit_ops, compute_dispatches);
    }

    {
        let mut st = metal_store().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(cb) = st.command_buffers.get_mut(&cmd_obj) {
            cb.status = COMPLETED;
            cb.ran.1 = ended;
        }
    }
    DONE.notify_all();
    for blk in handlers {
        invoke_cmd_block(blk, cmd_obj);
        obuntu_abi_objc::blocks::block_release(blk as *mut c_void);
    }
}

fn execute_blit_ops(vk: &Arc<VulkanContext>, ops: &[BlitOp]) {
    let mut dirty_dst_imgs: Vec<Arc<VulkanImageFull>> = Vec::new();
    for op in ops {
        match *op {
            BlitOp::CopyBufToBuf { src_buf_obj, src_off, dst_buf_obj, dst_off, size } => {
                let (s_vk, d_vk) = {
                    let st = metal_store().lock().unwrap_or_else(|e| e.into_inner());
                    (
                        st.buffers.get(&src_buf_obj).map(|b| (b.vk_buffer(), b.length as u64)),
                        st.buffers.get(&dst_buf_obj).map(|b| (b.vk_buffer(), b.length as u64)),
                    )
                };
                if let (Some((sb, slen)), Some((db, dlen))) = (s_vk, d_vk) {
                    let copy_sz = if size > 0 {
                        size
                    } else {
                        slen.saturating_sub(src_off).min(dlen.saturating_sub(dst_off))
                    };
                    if sb != 0 && db != 0 && copy_sz > 0 {
                        let _ = vk.copy_buffer_to_buffer(sb, src_off, db, dst_off, copy_sz);
                    }
                }
            }
            BlitOp::CopyBufToTex {
                src_buf_obj,
                src_off,
                src_bpr,
                src_bpi,
                dst_tex_obj,
                dst_x,
                dst_y,
                w,
                h,
                dst_mip,
                dst_slice,
            } => {
                let (sb, dst_img) = {
                    let st = metal_store().lock().unwrap_or_else(|e| e.into_inner());
                    (
                        st.buffers.get(&src_buf_obj).map(|b| b.vk_buffer()).unwrap_or(0),
                        st.textures.get(&dst_tex_obj).and_then(|t| t.vk_image.clone()),
                    )
                };
                if sb != 0 {
                    if let Some(img) = dst_img {
                        let cw = if w > 0 { w } else { img.width };
                        let ch = if h > 0 { h } else { img.height };
                        let _ = vk.copy_buffer_to_image(
                            sb, src_off, src_bpr, src_bpi, &img, dst_x, dst_y, cw, ch, dst_mip, dst_slice,
                        );
                        dirty_dst_imgs.push(img);
                    }
                }
            }
            BlitOp::CopyTexToBuf {
                src_tex_obj,
                src_x,
                src_y,
                w,
                h,
                src_mip,
                src_slice,
                dst_buf_obj,
                dst_off,
                dst_bpr,
                dst_bpi,
            } => {
                let (db, src_img) = {
                    let st = metal_store().lock().unwrap_or_else(|e| e.into_inner());
                    (
                        st.buffers.get(&dst_buf_obj).map(|b| b.vk_buffer()).unwrap_or(0),
                        st.textures.get(&src_tex_obj).and_then(|t| t.vk_image.clone()),
                    )
                };
                if db != 0 {
                    if let Some(img) = src_img {
                        sync_iosurface_to_vk_if_dirty(vk, &img);
                        let cw = if w > 0 { w } else { img.width };
                        let ch = if h > 0 { h } else { img.height };
                        let _ = vk.copy_image_to_buffer(
                            &img, src_x, src_y, cw, ch, src_mip, src_slice, db, dst_off, dst_bpr, dst_bpi,
                        );
                    }
                }
            }
            BlitOp::CopyTexToTex {
                src_tex_obj,
                src_x,
                src_y,
                src_mip,
                src_slice,
                dst_tex_obj,
                dst_x,
                dst_y,
                dst_mip,
                dst_slice,
                w,
                h,
            } => {
                let (src_img, dst_img) = {
                    let st = metal_store().lock().unwrap_or_else(|e| e.into_inner());
                    (
                        st.textures.get(&src_tex_obj).and_then(|t| t.vk_image.clone()),
                        st.textures.get(&dst_tex_obj).and_then(|t| t.vk_image.clone()),
                    )
                };
                if let (Some(si), Some(di)) = (src_img, dst_img) {
                    sync_iosurface_to_vk_if_dirty(vk, &si);
                    let cw = if w > 0 { w } else { si.width.min(di.width) };
                    let ch = if h > 0 { h } else { si.height.min(di.height) };
                    let _ = vk.copy_image_to_image(
                        &si, src_x, src_y, src_mip, src_slice, &di, dst_x, dst_y, dst_mip, dst_slice, cw, ch,
                    );
                    dirty_dst_imgs.push(di);
                }
            }
            BlitOp::FillBuf { dst_buf_obj, offset, length, value } => {
                let mut st = metal_store().lock().unwrap_or_else(|e| e.into_inner());
                if let Some(buf) = st.buffers.get_mut(&dst_buf_obj) {
                    let end = ((offset as usize) + (length as usize)).min(buf.length);
                    let start = (offset as usize).min(end);
                    let ptr = buf.contents();
                    if !ptr.is_null() && end > start {
                        unsafe {
                            std::ptr::write_bytes(ptr.add(start), value, end - start);
                        }
                    } else if buf.vk_buffer() != 0 && end > start {
                        let vkb = buf.vk_buffer();
                        drop(st);
                        let _ = vk.fill_buffer(vkb, offset, (end - start) as u64, value);
                    }
                }
            }
            BlitOp::GenMipmaps { tex_obj } => {
                let img = {
                    let st = metal_store().lock().unwrap_or_else(|e| e.into_inner());
                    st.textures.get(&tex_obj).and_then(|t| t.vk_image.clone())
                };
                if let Some(img) = img {
                    let _ = vk.generate_mipmaps(&img);
                    dirty_dst_imgs.push(img);
                }
            }
        }
    }
    for img in dirty_dst_imgs {
        sync_vk_to_iosurface_if_backed(vk, &img);
    }
}

/// Read back the drawable's texture as RGBA8888 and publish it to the layer presentation store & callbacks.
pub fn present_drawable_obj(drawable_obj: usize) {
    present_drawable_with_stats(drawable_obj, 0, 0, 0, 0, 0);
}

fn present_drawable_with_stats(
    drawable_obj: usize,
    passes: usize,
    draws: usize,
    skipped_draws: usize,
    blits: usize,
    computes: usize,
) {
    let (layer_ptr, tex_img, w, h, fallback) = {
        let mut st = metal_store().lock().unwrap_or_else(|e| e.into_inner());
        let Some(d) = st.drawables.get_mut(&drawable_obj) else {
            return;
        };
        d.presented = true;
        let layer_ptr = d.layer_ptr;
        let tex_obj = d.texture_obj;
        if let Some(tex) = st.textures.get(&tex_obj) {
            (
                layer_ptr,
                tex.vk_image.clone(),
                tex.desc.width.max(1),
                tex.desc.height.max(1),
                tex.cpu_fallback.clone(),
            )
        } else {
            return;
        }
    };

    let rgba = if let (Some(vk), Some(img)) = (default_metal_device().vulkan.as_ref(), tex_img.as_ref()) {
        vk.readback_image_rgba8(img)
            .unwrap_or_else(|_| vec![0u8; w as usize * h as usize * 4])
    } else if !fallback.is_empty() {
        fallback
    } else {
        vec![0u8; w as usize * h as usize * 4]
    };

    if std::env::var_os("OBUNTU_MAC_TRACE_METAL").is_some() {
        static PRESENT_FRAME: AtomicU64 = AtomicU64::new(0);
        let frame = PRESENT_FRAME.fetch_add(1, Ordering::Relaxed);
        let bg = if rgba.len() >= 4 { [rgba[0], rgba[1], rgba[2], rgba[3]] } else { [0; 4] };
        let non_bg = rgba.chunks_exact(4).filter(|p| *p != bg).count();
        eprintln!(
            "[metal-present] frame={} size={}x{} passes={} draws={} skipped_draws={} blits={} computes={} non_bg_pixels={}/{} bg={:?}",
            frame,
            w,
            h,
            passes,
            draws,
            skipped_draws,
            blits,
            computes,
            non_bg,
            (w as usize) * (h as usize),
            bg
        );
    }

    publish_presented_frame(layer_ptr, w, h, rgba);
}

fn invoke_cmd_block(block_ptr: usize, cmd_obj: usize) {
    if block_ptr < 0x1000 {
        return;
    }
    let invoke_ptr = unsafe { (*(block_ptr as *const BlockLiteral)).invoke };
    if invoke_ptr.is_null() {
        return;
    }
    let f: extern "C" fn(*mut c_void, *mut c_void) = unsafe { std::mem::transmute(invoke_ptr) };
    f(block_ptr as *mut c_void, cmd_obj as *mut c_void);
}

pub fn make_buffer_bind(st: &ObjcMetalStore, buf_obj: usize, offset: usize) -> Option<BufferBind> {
    let b = st.buffers.get(&buf_obj)?;
    let vk_buf = b.vk_buffer();
    if vk_buf == 0 {
        return None;
    }
    let off = (offset as u64).min(b.length as u64);
    let range = (b.length as u64).saturating_sub(off);
    Some(BufferBind::Vk { buffer: vk_buf, offset: off, range, mapped: b.mapped_ptr() })
}

/// Tracing: the indirect arguments of draws recorded since the last commit, printed after it.
pub static TRACED_INDIRECT: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());
