//! Vulkan compute and dynamic-rendering graphics pipelines for Metal.
//!
//! Uses Vulkan 1.3 dynamic rendering (`VkPipelineRenderingCreateInfo`) and
//! core 1.3 dynamic states (viewport, scissor, cull mode, front face, depth
//! bias, blend constants, stencil ref, depth/stencil test & compare op,
//! primitive topology) so Metal's decoupled encoder state maps directly to
//! Vulkan without pipeline thrashing.

#![allow(dead_code)]

use super::abi::{CompiledFunc, Stage};
use super::fmt;
use super::gpu;
use super::rt::{self, lock};
use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Clone, Debug)]
pub struct VertexAttrDesc {
    pub location: u32,
    pub binding: u32,
    pub vk_format: u32,
    pub offset: u32,
}

#[derive(Clone, Debug)]
pub struct VertexBindingDesc {
    pub binding: u32,
    pub stride: u32,
    /// 0 = per-vertex, 1 = per-instance.
    pub input_rate: u32,
}

#[derive(Clone, Debug)]
pub struct ColorBlendDesc {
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

#[derive(Clone, Debug)]
pub struct RenderPipeDesc {
    pub vs: CompiledFunc,
    pub fs: Option<CompiledFunc>,
    pub color_attachments: Vec<ColorBlendDesc>,
    pub depth_vk_format: u32,
    pub stencil_vk_format: u32,
    pub sample_count: u32,
    pub rasterization_enabled: bool,
    pub alpha_to_coverage: bool,
    pub alpha_to_one: bool,
    pub vertex_attrs: Vec<VertexAttrDesc>,
    pub vertex_bindings: Vec<VertexBindingDesc>,
    pub label: String,
}

pub struct ComputePipeline {
    pub func: CompiledFunc,
    pub module: u64,
    pub pipeline: u64,
    pub variants: Mutex<HashMap<[u32; 3], u64>>,
    pub layout: u64,
    pub set_layout: Option<u64>,
    pub own_layout: bool,
    pub max_threads: u64,
    pub exec_width: u64,
    pub static_tg_mem: u64,
}

impl Drop for ComputePipeline {
    fn drop(&mut self) {
        let Some(g) = super::vk::gpu() else { return };
        let dp: unsafe extern "C" fn(u64, u64, u64) = g.f("vkDestroyPipeline");
        for (_, p) in lock(&self.variants).drain() {
            if p != 0 && p != self.pipeline {
                unsafe { dp(g.device(), p, 0) };
            }
        }
        if self.pipeline != 0 {
            unsafe { dp(g.device(), self.pipeline, 0) };
        }
        if self.module != 0 {
            gpu::destroy_module(self.module);
        }
        if self.own_layout && self.layout != 0 {
            let dl: unsafe extern "C" fn(u64, u64, u64) = g.f("vkDestroyPipelineLayout");
            unsafe { dl(g.device(), self.layout, 0) };
        }
        if let Some(sl) = self.set_layout {
            let ds: unsafe extern "C" fn(u64, u64, u64) = g.f("vkDestroyDescriptorSetLayout");
            unsafe { ds(g.device(), sl, 0) };
        }
    }
}

/// Shared mutex serializing Vulkan pipeline creation (graphics and compute)
/// against the shared `VkPipelineCache` and NVIDIA's `libnvidia-glvkspirv`.
static PIPE_CREATE_LOCK: Mutex<()> = Mutex::new(());

impl ComputePipeline {
    /// Return (or lazily compile) a VkPipeline specialized with workgroup size `local`.
    pub fn pipeline_for_local(&self, local: [u32; 3]) -> Result<u64, String> {
        let key = [local[0].max(1), local[1].max(1), local[2].max(1)];
        if key == [1, 1, 1] || !self.func.bindless {
            return Ok(self.pipeline);
        }
        if let Some(&p) = lock(&self.variants).get(&key) {
            return Ok(p);
        }
        let p = build_vk_compute_pipeline(&self.func.name, self.func.spirv.len(), self.module, self.layout, Some(key))?;
        lock(&self.variants).insert(key, p);
        Ok(p)
    }
}

fn build_vk_compute_pipeline(name: &str, words: usize, module: u64, layout: u64, local: Option<[u32; 3]>) -> Result<u64, String> {
    let g = gpu::g();
    let entry = b"main\0";
    #[repr(C)]
    struct SpecEntry { id: u32, off: u32, size: usize }
    #[repr(C)]
    struct SpecInfo { n: u32, pad: u32, entries: u64, data_size: usize, data: u64 }
    let entries = [
        SpecEntry { id: 0, off: 0, size: 4 },
        SpecEntry { id: 1, off: 4, size: 4 },
        SpecEntry { id: 2, off: 8, size: 4 },
    ];
    let data = local.unwrap_or([1, 1, 1]);
    let spec_info = SpecInfo {
        n: 3, pad: 0, entries: entries.as_ptr() as u64, data_size: 12, data: data.as_ptr() as u64,
    };
    #[repr(C)]
    struct StageInfo { st: u32, pad: u32, next: u64, flags: u32, stage: u32, module: u64, name: u64, spec: u64 }
    #[repr(C)]
    struct CP { st: u32, pad: u32, next: u64, flags: u32, pad2: u32, stage: StageInfo, layout: u64, base: u64, index: i32, pad3: u32 }
    let cp = CP {
        st: 29, pad: 0, next: 0, flags: 0, pad2: 0,
        stage: StageInfo {
            st: 18, pad: 0, next: 0, flags: 0, stage: 0x20, module, name: entry.as_ptr() as u64,
            spec: if local.is_some() { &spec_info as *const SpecInfo as u64 } else { 0 },
        },
        layout, base: 0, index: -1, pad3: 0,
    };
    let _pipe_guard = PIPE_CREATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let trace_mtl = std::env::var_os("OBUNTU_MAC_MTL").is_some();
    if trace_mtl {
        eprintln!("obuntu-mac mtl: vkCreateComputePipelines START fn={name}({words}w) local={local:?}");
    }
    let f_cp: unsafe extern "C" fn(u64, u64, u32, *const CP, u64, *mut u64) -> i32 = g.f("vkCreateComputePipelines");
    let mut pipeline = 0u64;
    let rc = unsafe { f_cp(g.device(), gpu::pipeline_cache(), 1, &cp, 0, &mut pipeline) };
    if trace_mtl {
        eprintln!("obuntu-mac mtl: vkCreateComputePipelines DONE rc={rc}");
    }
    gpu::check(rc, "vkCreateComputePipelines")?;
    if words >= 20_000 {
        gpu::save_pipeline_cache();
    }
    Ok(pipeline)
}

pub fn create_compute_pipeline(func: CompiledFunc) -> Result<ComputePipeline, String> {
    let g = gpu::g();
    let module = gpu::shader_module(&func.spirv)?;
    let (layout, set_layout, own_layout) = if func.bindless {
        (gpu::heap().layout, None, false)
    } else {
        let nbuf = func.buffers_used.iter().copied().max().map(|m| m + 1).unwrap_or(3).max(3);
        #[repr(C)]
        struct Bind { binding: u32, ty: u32, count: u32, stages: u32, imm: u64 }
        let binds: Vec<Bind> = (0..nbuf).map(|i| Bind { binding: i, ty: 7, count: 1, stages: 0x20, imm: 0 }).collect();
        #[repr(C)]
        struct SL { st: u32, pad: u32, next: u64, flags: u32, n: u32, binds: u64 }
        let sl_info = SL { st: 32, pad: 0, next: 0, flags: 0, n: nbuf, binds: binds.as_ptr() as u64 };
        let f_sl: unsafe extern "C" fn(u64, *const SL, u64, *mut u64) -> i32 = g.f("vkCreateDescriptorSetLayout");
        let mut sl = 0u64;
        gpu::check(unsafe { f_sl(g.device(), &sl_info, 0, &mut sl) }, "compute set layout")?;
        #[repr(C)]
        struct PL { st: u32, pad: u32, next: u64, flags: u32, nset: u32, sets: u64, np: u32, pad2: u32, ranges: u64 }
        let pl_info = PL { st: 30, pad: 0, next: 0, flags: 0, nset: 1, sets: &sl as *const u64 as u64, np: 0, pad2: 0, ranges: 0 };
        let f_pl: unsafe extern "C" fn(u64, *const PL, u64, *mut u64) -> i32 = g.f("vkCreatePipelineLayout");
        let mut pl = 0u64;
        gpu::check(unsafe { f_pl(g.device(), &pl_info, 0, &mut pl) }, "compute pipe layout")?;
        (pl, Some(sl), true)
    };
    let pipeline = match build_vk_compute_pipeline(&func.name, func.spirv.len(), module, layout, None) {
        Ok(p) => p,
        Err(e) => {
            gpu::destroy_module(module);
            return Err(e);
        }
    };
    let max_wg = g.caps.lim32(super::vk::lim::WORKGROUP_INVOCATIONS) as u64;
    let exec_w = g.caps.subgroup_size.max(32) as u64;
    let mut variants = HashMap::new();
    variants.insert([1, 1, 1], pipeline);
    Ok(ComputePipeline {
        func,
        module,
        pipeline,
        variants: Mutex::new(variants),
        layout,
        set_layout,
        own_layout,
        max_threads: max_wg.max(256),
        exec_width: exec_w,
        static_tg_mem: 0,
    })
}

pub struct RenderPipeline {
    pub desc: RenderPipeDesc,
    pub vs_mod: u64,
    pub fs_mod: u64,
    pub layout: u64,
    /// Pipelines keyed by Vulkan topology class: 0 = Point, 1 = Line, 3 = Triangle.
    variants: Mutex<HashMap<u32, u64>>,
}

impl Drop for RenderPipeline {
    fn drop(&mut self) {
        let Some(g) = super::vk::gpu() else { return };
        let dp: unsafe extern "C" fn(u64, u64, u64) = g.f("vkDestroyPipeline");
        for (_, p) in lock(&self.variants).drain() {
            unsafe { dp(g.device(), p, 0) };
        }
        if self.vs_mod != 0 {
            gpu::destroy_module(self.vs_mod);
        }
        if self.fs_mod != 0 {
            gpu::destroy_module(self.fs_mod);
        }
    }
}

impl RenderPipeline {
    pub fn create(desc: RenderPipeDesc) -> Result<Self, String> {
        let vs_mod = gpu::shader_module(&desc.vs.spirv)?;
        let fs_mod = match &desc.fs {
            Some(f) => match gpu::shader_module(&f.spirv) {
                Ok(m) => m,
                Err(e) => {
                    gpu::destroy_module(vs_mod);
                    return Err(e);
                }
            },
            None => 0,
        };
        let layout = gpu::heap().layout;
        let rp = RenderPipeline {
            desc,
            vs_mod,
            fs_mod,
            layout,
            variants: Mutex::new(HashMap::new()),
        };
        // Pre-compile the triangle variant so pipeline creation validates the shaders up front.
        rp.pipeline_for_topology(3)?;
        Ok(rp)
    }

    /// Return (or build) the VkPipeline compatible with `vk_topology`.
    pub fn pipeline_for_topology(&self, vk_topology: u32) -> Result<u64, String> {
        let class = match vk_topology {
            0 => 0,     // POINT_LIST
            1 | 2 => 1, // LINE_LIST / LINE_STRIP
            _ => 3,     // TRIANGLE_LIST / TRIANGLE_STRIP
        };
        if let Some(&p) = lock(&self.variants).get(&class) {
            return Ok(p);
        }
        let p = self.build_variant(class)?;
        lock(&self.variants).insert(class, p);
        Ok(p)
    }

    fn build_variant(&self, topo_class: u32) -> Result<u64, String> {
        let g = gpu::g();
        let entry = b"main\0";
        #[repr(C)]
        struct StageInfo { st: u32, pad: u32, next: u64, flags: u32, stage: u32, module: u64, name: u64, spec: u64 }
        let mut stages = vec![StageInfo {
            st: 18, pad: 0, next: 0, flags: 0, stage: Stage::Vertex.vk_stage_bit(), module: self.vs_mod, name: entry.as_ptr() as u64, spec: 0,
        }];
        if self.fs_mod != 0 && self.desc.rasterization_enabled {
            stages.push(StageInfo {
                st: 18, pad: 0, next: 0, flags: 0, stage: Stage::Fragment.vk_stage_bit(), module: self.fs_mod, name: entry.as_ptr() as u64, spec: 0,
            });
        }

        #[repr(C)]
        struct VBind { binding: u32, stride: u32, rate: u32 }
        #[repr(C)]
        struct VAttr { location: u32, binding: u32, format: u32, offset: u32 }
        let vbinds: Vec<VBind> = self.desc.vertex_bindings.iter().map(|b| VBind { binding: b.binding, stride: b.stride, rate: b.input_rate }).collect();
        let vattrs: Vec<VAttr> = self.desc.vertex_attrs.iter().map(|a| VAttr { location: a.location, binding: a.binding, format: a.vk_format, offset: a.offset }).collect();
        #[repr(C)]
        struct VI { st: u32, pad: u32, next: u64, flags: u32, nb: u32, b: u64, na: u32, pad2: u32, a: u64 }
        let vi = VI {
            st: 19, pad: 0, next: 0, flags: 0,
            nb: vbinds.len() as u32, b: if vbinds.is_empty() { 0 } else { vbinds.as_ptr() as u64 },
            na: vattrs.len() as u32, pad2: 0, a: if vattrs.is_empty() { 0 } else { vattrs.as_ptr() as u64 },
        };

        #[repr(C)]
        struct IA { st: u32, pad: u32, next: u64, flags: u32, topo: u32, restart: u32, pad2: u32 }
        let ia = IA { st: 20, pad: 0, next: 0, flags: 0, topo: topo_class, restart: 0, pad2: 0 };

        #[repr(C)]
        struct VP { st: u32, pad: u32, next: u64, flags: u32, nv: u32, v: u64, ns: u32, pad2: u32, s: u64 }
        let vp = VP { st: 22, pad: 0, next: 0, flags: 0, nv: 1, v: 0, ns: 1, pad2: 0, s: 0 };

        #[repr(C)]
        struct RS {
            st: u32, pad: u32, next: u64, flags: u32, depth_clamp: u32, discard: u32, poly: u32, cull: u32, front: u32,
            bias_en: u32, bias_const: f32, bias_clamp: f32, bias_slope: f32, line_w: f32,
        }
        let rs = RS {
            st: 23, pad: 0, next: 0, flags: 0,
            depth_clamp: 0,
            discard: (!self.desc.rasterization_enabled) as u32,
            poly: 0, // FILL
            cull: 0, // dynamic
            front: 1, // dynamic
            bias_en: 1, bias_const: 0.0, bias_clamp: 0.0, bias_slope: 0.0,
            line_w: 1.0,
        };

        #[repr(C)]
        struct MS { st: u32, pad: u32, next: u64, flags: u32, samples: u32, shade_en: u32, min_shade: f32, mask: u64, a2c: u32, a2o: u32 }
        let ms = MS {
            st: 24, pad: 0, next: 0, flags: 0,
            samples: self.desc.sample_count.max(1),
            shade_en: 0, min_shade: 1.0, mask: 0,
            a2c: self.desc.alpha_to_coverage as u32,
            a2o: self.desc.alpha_to_one as u32,
        };

        #[repr(C)]
        struct StencilOpState { fail: u32, pass: u32, depth_fail: u32, compare: u32, cmp_mask: u32, write_mask: u32, reference: u32 }
        let zero_st = StencilOpState { fail: 0, pass: 0, depth_fail: 0, compare: 7, cmp_mask: 0xff, write_mask: 0xff, reference: 0 };
        #[repr(C)]
        struct DS {
            st: u32, pad: u32, next: u64, flags: u32, dtest: u32, dwrite: u32, dop: u32, dbounds: u32, stest: u32,
            front: StencilOpState, back: StencilOpState, min_b: f32, max_b: f32,
        }
        let ds = DS {
            st: 25, pad: 0, next: 0, flags: 0,
            dtest: 0, dwrite: 0, dop: 7, dbounds: 0, stest: 0,
            front: zero_st,
            back: StencilOpState { fail: 0, pass: 0, depth_fail: 0, compare: 7, cmp_mask: 0xff, write_mask: 0xff, reference: 0 },
            min_b: 0.0, max_b: 1.0,
        };

        #[repr(C)]
        struct BlendAtt {
            en: u32, sc: u32, dc: u32, cop: u32, sa: u32, da: u32, aop: u32, mask: u32,
        }
        let blends: Vec<BlendAtt> = self.desc.color_attachments.iter().map(|c| BlendAtt {
            en: c.blend_enable as u32,
            sc: c.src_color, dc: c.dst_color, cop: c.color_op,
            sa: c.src_alpha, da: c.dst_alpha, aop: c.alpha_op,
            mask: c.write_mask,
        }).collect();
        #[repr(C)]
        struct CB { st: u32, pad: u32, next: u64, flags: u32, logic_en: u32, logic_op: u32, n: u32, atts: u64, consts: [f32; 4] }
        let cb = CB {
            st: 26, pad: 0, next: 0, flags: 0, logic_en: 0, logic_op: 0,
            n: blends.len() as u32,
            atts: if blends.is_empty() { 0 } else { blends.as_ptr() as u64 },
            consts: [0.0; 4],
        };

        let dyn_states: &[u32] = &[
            0,          // VIEWPORT
            1,          // SCISSOR
            4,          // BLEND_CONSTANTS
            5,          // DEPTH_BIAS
            6,          // STENCIL_COMPARE_MASK
            7,          // STENCIL_WRITE_MASK
            8,          // STENCIL_REFERENCE
            1000267000, // CULL_MODE
            1000267001, // FRONT_FACE
            1000267002, // PRIMITIVE_TOPOLOGY
            1000267006, // DEPTH_TEST_ENABLE
            1000267007, // DEPTH_WRITE_ENABLE
            1000267008, // DEPTH_COMPARE_OP
            1000267010, // STENCIL_TEST_ENABLE
            1000267011, // STENCIL_OP
        ];
        #[repr(C)]
        struct DYN { st: u32, pad: u32, next: u64, flags: u32, n: u32, states: u64 }
        let dyn_s = DYN { st: 27, pad: 0, next: 0, flags: 0, n: dyn_states.len() as u32, states: dyn_states.as_ptr() as u64 };

        let color_fmts: Vec<u32> = self.desc.color_attachments.iter().map(|c| c.vk_format).collect();
        #[repr(C)]
        struct Rendering { st: u32, pad: u32, next: u64, view_mask: u32, nc: u32, cfmts: u64, dfmt: u32, sfmt: u32 }
        let rendering = Rendering {
            st: 1000044002, pad: 0, next: 0, view_mask: 0,
            nc: color_fmts.len() as u32,
            cfmts: if color_fmts.is_empty() { 0 } else { color_fmts.as_ptr() as u64 },
            dfmt: self.desc.depth_vk_format,
            sfmt: self.desc.stencil_vk_format,
        };

        #[repr(C)]
        struct GP {
            st: u32, pad: u32, next: u64, flags: u32, ns: u32, stages: u64,
            vi: u64, ia: u64, tess: u64, vp: u64, rs: u64, ms: u64, ds: u64, cb: u64, dyn_s: u64,
            layout: u64, rp: u64, subpass: u32, pad2: u32, base: u64, base_idx: i32, pad3: u32,
        }
        let gp = GP {
            st: 28, pad: 0, next: &rendering as *const Rendering as u64, flags: 0,
            ns: stages.len() as u32, stages: stages.as_ptr() as u64,
            vi: &vi as *const VI as u64,
            ia: &ia as *const IA as u64,
            tess: 0,
            vp: &vp as *const VP as u64,
            rs: &rs as *const RS as u64,
            ms: &ms as *const MS as u64,
            ds: &ds as *const DS as u64,
            cb: &cb as *const CB as u64,
            dyn_s: &dyn_s as *const DYN as u64,
            layout: self.layout,
            rp: 0, subpass: 0, pad2: 0, base: 0, base_idx: -1, pad3: 0,
        };
        let _pipe_guard = PIPE_CREATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let trace_mtl = std::env::var_os("OBUNTU_MAC_MTL").is_some();
        if trace_mtl {
            eprintln!(
                "obuntu-mac mtl: vkCreateGraphicsPipelines START label={:?} vs={}({}w) fs={}({}w) colors={:?} depth={} stencil={} samples={} vbinds={} vattrs={}",
                self.desc.label,
                self.desc.vs.name, self.desc.vs.spirv.len(),
                self.desc.fs.as_ref().map(|f| f.name.as_str()).unwrap_or("<none>"),
                self.desc.fs.as_ref().map(|f| f.spirv.len()).unwrap_or(0),
                color_fmts, self.desc.depth_vk_format, self.desc.stencil_vk_format,
                ms.samples, vbinds.len(), vattrs.len()
            );
        }
        let f_gp: unsafe extern "C" fn(u64, u64, u32, *const GP, u64, *mut u64) -> i32 = g.f("vkCreateGraphicsPipelines");
        let mut pipe = 0u64;
        let rc = unsafe { f_gp(g.device(), gpu::pipeline_cache(), 1, &gp, 0, &mut pipe) };
        if trace_mtl {
            eprintln!("obuntu-mac mtl: vkCreateGraphicsPipelines DONE rc={rc}");
        }
        gpu::check(rc, "vkCreateGraphicsPipelines")?;
        let total_words = self.desc.vs.spirv.len()
            + self.desc.fs.as_ref().map(|f| f.spirv.len()).unwrap_or(0);
        if total_words >= 20_000 {
            gpu::save_pipeline_cache();
        }
        Ok(pipe)
    }
}

// ---- Metal enum -> Vulkan enum converters ----

pub fn mtl_blend_factor(f: u64) -> u32 {
    match f {
        0 => 0,  // Zero
        1 => 1,  // One
        2 => 2,  // SourceColor
        3 => 3,  // OneMinusSourceColor
        4 => 6,  // SourceAlpha
        5 => 7,  // OneMinusSourceAlpha
        6 => 4,  // DestinationColor
        7 => 5,  // OneMinusDestinationColor
        8 => 8,  // DestinationAlpha
        9 => 9,  // OneMinusDestinationAlpha
        10 => 14, // SourceAlphaSaturated
        11 => 10, // BlendColor -> CONSTANT_COLOR
        12 => 11, // OneMinusBlendColor
        13 => 12, // BlendAlpha -> CONSTANT_ALPHA
        14 => 13, // OneMinusBlendAlpha
        15 => 15, // Source1Color
        16 => 16, // OneMinusSource1Color
        17 => 17, // Source1Alpha
        18 => 18, // OneMinusSource1Alpha
        _ => 1,
    }
}

pub fn mtl_blend_op(o: u64) -> u32 {
    match o {
        0 => 0, // Add
        1 => 1, // Subtract
        2 => 2, // ReverseSubtract
        3 => 3, // Min
        4 => 4, // Max
        _ => 0,
    }
}

pub fn mtl_write_mask(m: u64) -> u32 {
    // Metal: None=0, Alpha=1, Blue=2, Green=4, Red=8, All=15
    // Vulkan: R=1, G=2, B=4, A=8
    let mut out = 0u32;
    if m & 8 != 0 { out |= 1; }
    if m & 4 != 0 { out |= 2; }
    if m & 2 != 0 { out |= 4; }
    if m & 1 != 0 { out |= 8; }
    out
}

pub fn mtl_compare_func(f: u64) -> u32 {
    match f {
        0 => 0, // Never
        1 => 1, // Less
        2 => 2, // Equal
        3 => 3, // LessEqual
        4 => 4, // Greater
        5 => 5, // NotEqual
        6 => 6, // GreaterEqual
        7 => 7, // Always
        _ => 7,
    }
}

pub fn mtl_stencil_op(o: u64) -> u32 {
    match o {
        0 => 0, // Keep
        1 => 1, // Zero
        2 => 2, // Replace
        3 => 3, // IncrementClamp
        4 => 4, // DecrementClamp
        5 => 5, // Invert
        6 => 6, // IncrementWrap
        7 => 7, // DecrementWrap
        _ => 0,
    }
}

pub fn mtl_primitive_type(p: u64) -> u32 {
    match p {
        0 => 0, // Point -> POINT_LIST
        1 => 1, // Line -> LINE_LIST
        2 => 2, // LineStrip -> LINE_STRIP
        3 => 3, // Triangle -> TRIANGLE_LIST
        4 => 4, // TriangleStrip -> TRIANGLE_STRIP
        _ => 3,
    }
}

/// Extract vertex descriptor bindings & attributes from an `MTLVertexDescriptor` bag.
pub fn parse_vertex_descriptor(vd: u64) -> (Vec<VertexBindingDesc>, Vec<VertexAttrDesc>) {
    if vd == 0 {
        return (Vec::new(), Vec::new());
    }
    let attrs_arr = rt::obj(vd, "attributes");
    let layouts_arr = rt::obj(vd, "layouts");
    let mut attrs = Vec::new();
    let mut used_bindings = std::collections::BTreeSet::new();
    let na = rt::elem_count(attrs_arr).min(32);
    for loc in 0..na {
        let a = rt::elem_if(attrs_arr, loc);
        if a == 0 {
            continue;
        }
        let mtl_fmt = rt::u(a, "format");
        if mtl_fmt == 0 {
            continue;
        }
        let Some((vk_format, _)) = fmt::vertex_format(mtl_fmt) else { continue };
        let binding = rt::u(a, "bufferIndex") as u32;
        let offset = rt::u(a, "offset") as u32;
        used_bindings.insert(binding);
        attrs.push(VertexAttrDesc { location: loc as u32, binding, vk_format, offset });
    }
    let mut bindings = Vec::new();
    let nl = rt::elem_count(layouts_arr).min(32);
    for idx in 0..nl.max(used_bindings.iter().copied().max().map(|m| m as u64 + 1).unwrap_or(0)) {
        let l = rt::elem_if(layouts_arr, idx);
        let stride = if l != 0 { rt::u(l, "stride") as u32 } else { 0 };
        if stride == 0 && !used_bindings.contains(&(idx as u32)) {
            continue;
        }
        let step_fn = if l != 0 { rt::u(l, "stepFunction") } else { 1 };
        let input_rate = if step_fn == 2 { 1 } else { 0 }; // PerInstance=2 -> 1, PerVertex=1 -> 0
        bindings.push(VertexBindingDesc { binding: idx as u32, stride, input_rate });
    }
    (bindings, attrs)
}
