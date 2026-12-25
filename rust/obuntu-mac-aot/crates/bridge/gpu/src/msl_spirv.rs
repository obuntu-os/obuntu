//! Real Metal Shading Language (MSL / C++14) -> SPIR-V 1.3 compiler targeting Vulkan 1.3.

use crate::metallib::ShaderStage;
use crate::msl_parse::{
    parse_msl, MemScalar, MemTy, StructField, Attr, BinOp, Expr, FuncDef, MslType, ParsedUnit, ScalarKind, Stmt, UnOp,
};
use crate::spirv::*;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug)]
pub struct CompiledShader {
    pub name: String,
    pub stage: ShaderStage,
    pub spirv: Vec<u32>,
    pub workgroup_size: [u32; 3],
}

/// Compile every `vertex`, `fragment`, and `kernel` entry point in `source`.
pub fn compile_msl_library(
    source: &str,
    macros: &[(String, String)],
) -> Result<Vec<CompiledShader>, String> {
    compile_msl_library_with_consts(source, macros, &HashMap::new())
}

/// Compile every entry point in `source` with Metal function constant values (`index -> raw bits`).
pub fn compile_msl_library_with_consts(
    source: &str,
    macros: &[(String, String)],
    func_consts: &HashMap<u32, u64>,
) -> Result<Vec<CompiledShader>, String> {
    let unit = parse_msl(source, macros)?;
    let mut out = Vec::new();
    let mut last_err = String::new();
    let empty_named = HashMap::new();
    for func in &unit.functions {
        if let Some(stage) = func.stage {
            match compile_entry_func(&unit, func, stage, func_consts, &empty_named) {
                Ok(compiled) => out.push(compiled),
                Err(e) => {
                    if std::env::var_os("OBUNTU_MAC_TRACE_METAL").is_some() {
                        eprintln!("[metal-msl] entry ERR {} ({:?}): {}", func.name, stage, e);
                    }
                    last_err = format!("{}: {e}", func.name);
                }
            }
        }
    }
    if out.is_empty() {
        return Err(if last_err.is_empty() {
            "no compilable Metal entry points found in source".into()
        } else {
            last_err
        });
    }
    Ok(out)
}

/// Compile a single named entry point (or the first entry point if `entry_name` is None).
pub fn compile_msl_entry(
    source: &str,
    entry_name: Option<&str>,
    macros: &[(String, String)],
) -> Result<CompiledShader, String> {
    compile_msl_entry_with_consts(source, entry_name, macros, &HashMap::new())
}

/// Compile a single named entry point with Metal function constant values (`index -> raw bits`).
pub fn compile_msl_entry_with_consts(
    source: &str,
    entry_name: Option<&str>,
    macros: &[(String, String)],
    func_consts: &HashMap<u32, u64>,
) -> Result<CompiledShader, String> {
    compile_msl_entry_with_named_consts(source, entry_name, macros, func_consts, &HashMap::new())
}

/// Compile a single named entry point with both indexed and named Metal function constant values.
pub fn compile_msl_entry_with_named_consts(
    source: &str,
    entry_name: Option<&str>,
    macros: &[(String, String)],
    func_consts: &HashMap<u32, u64>,
    func_const_named: &HashMap<String, u64>,
) -> Result<CompiledShader, String> {
    let unit = parse_msl(source, macros)?;
    let func = match entry_name {
        Some(name) => unit
            .functions
            .iter()
            .find(|f| f.name == name && f.stage.is_some())
            .ok_or_else(|| format!("Metal entry point `{name}` not found"))?,
        None => unit
            .functions
            .iter()
            .find(|f| f.stage.is_some())
            .ok_or_else(|| "no Metal entry point found".to_string())?,
    };
    compile_entry_func(&unit, func, func.stage.unwrap(), func_consts, func_const_named)
}

#[derive(Clone, Debug)]
struct Val {
    id: u32,
    ty: MslType,
}

#[derive(Clone, Debug)]
enum VarBinding {
    Local { ptr: u32, ty: MslType, sc: u32 },
    Value(Val),
    SsboSingle { var_id: u32, ty: MslType, direct_block: bool },
    SsboArray { var_id: u32, elem_ty: MslType },
    Texture { var_id: u32, storage: bool },
    Sampler { var_id: u32 },
    SamplerWrapper { tex_var: Option<u32>, samp_var: Option<u32> },
    ClassInstance { class_name: String, fields: HashMap<String, VarBinding> },
    UnboundPtr,
}

#[derive(Clone, Debug)]
enum OutputTarget {
    Single { var_id: u32, ty: MslType },
    StructFields(Vec<(String, Option<u32>, MslType)>),
    None,
}

/// Where `break` and `continue` go.
#[derive(Clone, Copy, Debug)]
enum Breakable {
    Loop { merge: u32, cont: u32 },
    Switch { merge: u32 },
}

#[derive(Clone, Debug)]
struct InlineReturnCtx {
    ret_flag_ptr: u32,
    ret_val_ptr: u32,
    ret_ty: MslType,
}

struct Codegen<'a> {
    unit: &'a ParsedUnit,
    stage: ShaderStage,
    func_const_vals: &'a HashMap<u32, u64>,
    func_const_named: &'a HashMap<String, u64>,
    spv: SpirvBuilder,
    interface: Vec<u32>,
    vars: HashMap<String, VarBinding>,
    used_bindings: HashSet<u32>,
    constexpr_sampler_var: Option<u32>,
    first_sampler_var: Option<u32>,
    struct_spv_types: HashMap<String, u32>,
    ssbo_runtime_block_structs: HashMap<String, (u32, usize, u32)>,
    output: OutputTarget,
    inline_ret: Option<InlineReturnCtx>,
    inline_depth: u32,
    /// The loops and switches being lowered in the current function, innermost last.
    breakables: Vec<Breakable>,
    builtin_inputs: HashMap<u32, u32>,
    active_class: Option<String>,
    terminated: bool,
    /// Kernels: the threadgroup size and the grid size, as specialization constants.
    group_size: u32,
    grid_size: u32,
}

/// Specialization constants of every kernel: Metal gives the threadgroup size and the grid
/// when dispatching, not when compiling.
pub const SPEC_GROUP_SIZE: u32 = 9000;
pub const SPEC_GRID_SIZE: u32 = 9003;
/// The grid size of a dispatch made of whole threadgroups.
pub const WHOLE_GROUPS: u32 = u32::MAX;

fn compile_entry_func(
    unit: &ParsedUnit,
    func: &FuncDef,
    stage: ShaderStage,
    func_const_vals: &HashMap<u32, u64>,
    func_const_named: &HashMap<String, u64>,
) -> Result<CompiledShader, String> {
    let mut cg = Codegen {
        unit,
        stage,
        func_const_vals,
        func_const_named,
        spv: SpirvBuilder::new(),
        interface: Vec::new(),
        vars: HashMap::new(),
        used_bindings: HashSet::new(),
        constexpr_sampler_var: None,
        first_sampler_var: None,
        struct_spv_types: HashMap::new(),
        ssbo_runtime_block_structs: HashMap::new(),
        output: OutputTarget::None,
        inline_ret: None,
        inline_depth: 0,
        breakables: Vec::new(),
        builtin_inputs: HashMap::new(),
        active_class: None,
        terminated: false,
        group_size: 0,
        grid_size: 0,
    };

    let main_id = cg.spv.alloc_id();
    cg.spv.name(main_id, "main");
    if stage == ShaderStage::Compute {
        cg.start_kernel();
    }

    // 1. Setup outputs from return type
    cg.setup_outputs(&func.ret_ty)?;

    // 2. Setup entry-point parameters
    for param in &func.params {
        cg.setup_param(param)?;
    }

    // 3. Emit module-scope global constants into local function storage (and constexpr samplers as UniformConstant)
    for g in &unit.globals {
        if g.ty == MslType::Sampler {
            let var_id = cg.alloc_constexpr_sampler();
            cg.vars.insert(g.name.clone(), VarBinding::Sampler { var_id });
            continue;
        }
        if let Ok(spv_ty) = cg.lower_type(&g.ty, false) {
            let ptr = cg.spv.local_var(spv_ty);
            if let Some(ref init_expr) = g.init {
                if let Ok(v) = cg.eval_expr_typed(init_expr, Some(&g.ty)) {
                    if let Ok(coerced) = cg.coerce(v, &g.ty) {
                        cg.spv.emit(OP_STORE, &[ptr, coerced.id]);
                    }
                }
            }
            cg.vars.insert(
                g.name.clone(),
                VarBinding::Local { ptr, ty: g.ty.clone(), sc: SC_FUNCTION },
            );
        }
    }

    // 4. Lower function body
    cg.lower_stmts(&func.body)?;
    if !cg.terminated {
        cg.spv.emit(OP_RETURN, &[]);
    }

    // 5. Entry point & execution modes
    let (exec_model, wg_size) = match stage {
        ShaderStage::Vertex => (EXEC_MODEL_VERTEX, [1, 1, 1]),
        ShaderStage::Fragment => {
            cg.spv.execution_mode(main_id, EXEC_MODE_ORIGIN_UPPER_LEFT, &[]);
            (EXEC_MODEL_FRAGMENT, [1, 1, 1])
        }
        ShaderStage::Compute => {
            cg.spv.execution_mode(main_id, EXEC_MODE_LOCAL_SIZE, &[1, 1, 1]);
            (EXEC_MODEL_GLCOMPUTE, [1, 1, 1])
        }
    };
    let iface = cg.interface.clone();
    cg.spv.entry_point(exec_model, main_id, "main", &iface);

    let spirv = cg.spv.finish_single_entry(main_id);
    validate_spirv(&spirv)?;
    Ok(CompiledShader {
        name: func.name.clone(),
        stage,
        spirv,
        workgroup_size: wg_size,
    })
}

impl<'a> Codegen<'a> {
    fn lookup_fc_raw(&self, name: &str) -> Option<u64> {
        if let Some(&raw) = self.func_const_named.get(name) {
            return Some(raw);
        }
        if let Some(&(fc_idx, _)) = self.unit.func_consts.get(name) {
            if let Some(&raw) = self.func_const_vals.get(&fc_idx) {
                return Some(raw);
            }
        }
        None
    }

    fn resolve_buffer_index(&self, num: Option<u32>, expr_name: &str, offset: i32) -> u32 {
        let base = if let Some(n) = num {
            n
        } else if let Some(raw) = self.lookup_fc_raw(expr_name) {
            raw as u32
        } else if expr_name.contains("storage_buffer") {
            16
        } else {
            0
        };
        ((base as i32 + offset).max(0) as u32) % 32
    }

    fn claim_unique_binding(&mut self, preferred: u32, range_start: u32, range_len: u32) -> u32 {
        if self.used_bindings.insert(preferred) {
            return preferred;
        }
        for i in 0..range_len {
            let cand = range_start + ((preferred - range_start + i) % range_len);
            if self.used_bindings.insert(cand) {
                return cand;
            }
        }
        preferred
    }

    fn alloc_constexpr_sampler(&mut self) -> u32 {
        if let Some(v) = self.constexpr_sampler_var {
            return v;
        }
        let base = if self.stage == ShaderStage::Fragment { 104 } else { 96 };
        // Prefer the highest unused sampler slot so explicit [[sampler(0..)]] bindings stay undisturbed.
        let mut chosen = None;
        for slot in (0..8u32).rev() {
            let cand = base + slot;
            if self.used_bindings.insert(cand) {
                chosen = Some(cand);
                break;
            }
        }
        let var = if let Some(binding) = chosen {
            let samp_ty = self.spv.ty_sampler();
            let v = self.spv.global_var(samp_ty, SC_UNIFORM_CONSTANT, None);
            self.spv.decorate(v, DEC_DESCRIPTOR_SET, &[0]);
            self.spv.decorate(v, DEC_BINDING, &[binding]);
            self.first_sampler_var.get_or_insert(v);
            v
        } else {
            self.first_sampler_var.unwrap_or_else(|| {
                let samp_ty = self.spv.ty_sampler();
                let v = self.spv.global_var(samp_ty, SC_UNIFORM_CONSTANT, None);
                self.spv.decorate(v, DEC_DESCRIPTOR_SET, &[0]);
                self.spv.decorate(v, DEC_BINDING, &[base]);
                v
            })
        };
        self.constexpr_sampler_var = Some(var);
        var
    }

    fn to_float_like(&mut self, v: Val) -> Result<Val, String> {
        if is_float_type(&v.ty) {
            return Ok(v);
        }
        let target = match v.ty {
            MslType::Vec(_, n) => MslType::Vec(ScalarKind::Float, n),
            _ => MslType::Float,
        };
        self.coerce(v, &target)
    }

    fn is_fc_defined(&self, name: &str) -> bool {
        self.lookup_fc_raw(name).is_some()
    }

    fn eval_func_const(&mut self, name: &str) -> Option<Val> {
        let ty = self
            .unit
            .func_consts
            .get(name)
            .map(|(_, t)| t.clone())
            .or_else(|| self.func_const_named.contains_key(name).then_some(MslType::Int))?;
        let raw = self.lookup_fc_raw(name).unwrap_or(0);
        match ty {
            MslType::Float => Some(Val { id: self.spv.const_f32(f32::from_bits(raw as u32)), ty }),
            MslType::Bool => Some(Val { id: self.spv.const_bool(raw != 0), ty }),
            MslType::Uint => Some(Val { id: self.spv.const_u32(raw as u32), ty }),
            _ => Some(Val { id: self.spv.const_i32(raw as i32), ty: MslType::Int }),
        }
    }

    fn setup_outputs(&mut self, ret_ty: &MslType) -> Result<(), String> {
        match (self.stage, ret_ty) {
            (ShaderStage::Compute, _) | (_, MslType::Void) => {
                self.output = OutputTarget::None;
            }
            (ShaderStage::Vertex, MslType::Struct(sname)) => {
                let sdef = self
                    .unit
                    .structs
                    .get(sname)
                    .ok_or_else(|| format!("unknown vertex output struct `{sname}`"))?
                    .clone();
                let mut fields = Vec::new();
                let mut next_loc = 0u32;
                for f in &sdef.fields {
                    // Optional function_constant-gated outputs (e.g. point_size, clip_distance)
                    let fc_name = f.attrs.iter().find_map(|a| match a {
                        Attr::FunctionConstant(_, s) if !s.is_empty() => Some(s.as_str()),
                        _ => None,
                    });
                    if let Some(n) = fc_name {
                        if !self.is_fc_defined(n) {
                            fields.push((f.name.clone(), None, f.ty.clone()));
                            continue;
                        }
                    }
                    if f.attrs.iter().any(|a| matches!(a, Attr::PointSize)) {
                        let spv_ty = self.lower_type(&f.ty, false)?;
                        let var = self.spv.global_var(spv_ty, SC_OUTPUT, None);
                        self.spv.decorate(var, DEC_BUILTIN, &[BUILTIN_POINT_SIZE]);
                        self.interface.push(var);
                        fields.push((f.name.clone(), Some(var), f.ty.clone()));
                        continue;
                    }
                    let spv_ty = self.lower_type(&Self::io_type(&f.ty), false)?;
                    let var = self.spv.global_var(spv_ty, SC_OUTPUT, None);
                    self.interface.push(var);
                    if f.attrs.iter().any(|a| matches!(a, Attr::Position)) {
                        self.spv.decorate(var, DEC_BUILTIN, &[BUILTIN_POSITION]);
                    } else {
                        let loc = f
                            .attrs
                            .iter()
                            .find_map(|a| match a {
                                Attr::UserLoc(l) => Some(*l),
                                _ => None,
                            })
                            .unwrap_or(next_loc);
                        next_loc = next_loc.max(loc + 1);
                        self.spv.decorate(var, DEC_LOCATION, &[loc]);
                        if is_int_type(&Self::io_type(&f.ty)) || f.attrs.iter().any(|a| matches!(a, Attr::Flat)) {
                            self.spv.decorate(var, DEC_FLAT, &[]);
                        }
                    }
                    fields.push((f.name.clone(), Some(var), f.ty.clone()));
                }
                self.output = OutputTarget::StructFields(fields);
            }
            (ShaderStage::Vertex, ty) => {
                let spv_ty = self.lower_type(ty, false)?;
                let var = self.spv.global_var(spv_ty, SC_OUTPUT, None);
                self.spv.decorate(var, DEC_BUILTIN, &[BUILTIN_POSITION]);
                self.interface.push(var);
                self.output = OutputTarget::Single { var_id: var, ty: ty.clone() };
            }
            (ShaderStage::Fragment, MslType::Struct(sname)) => {
                let sdef = self
                    .unit
                    .structs
                    .get(sname)
                    .ok_or_else(|| format!("unknown fragment output struct `{sname}`"))?
                    .clone();
                let mut fields = Vec::new();
                let mut next_col = 0u32;
                for f in &sdef.fields {
                    let spv_ty = self.lower_type(&Self::io_type(&f.ty), false)?;
                    let var = self.spv.global_var(spv_ty, SC_OUTPUT, None);
                    let loc = f
                        .attrs
                        .iter()
                        .find_map(|a| match a {
                            Attr::Color(c) => Some(*c),
                            _ => None,
                        })
                        .unwrap_or(next_col);
                    next_col = next_col.max(loc + 1);
                    self.spv.decorate(var, DEC_LOCATION, &[loc]);
                    self.interface.push(var);
                    fields.push((f.name.clone(), Some(var), f.ty.clone()));
                }
                self.output = OutputTarget::StructFields(fields);
            }
            (ShaderStage::Fragment, ty) => {
                let spv_ty = self.lower_type(ty, false)?;
                let var = self.spv.global_var(spv_ty, SC_OUTPUT, None);
                self.spv.decorate(var, DEC_LOCATION, &[0]);
                self.interface.push(var);
                self.output = OutputTarget::Single { var_id: var, ty: ty.clone() };
            }
        }
        Ok(())
    }

    fn setup_param(&mut self, p: &crate::msl_parse::Param) -> Result<(), String> {
        let is_frag = self.stage == ShaderStage::Fragment;

        if p.attrs.iter().any(|a| matches!(a, Attr::VertexId)) {
            let i32_ty = self.spv.ty_int(32, true);
            let var = self.spv.global_var(i32_ty, SC_INPUT, None);
            self.spv.decorate(var, DEC_BUILTIN, &[BUILTIN_VERTEX_INDEX]);
            self.interface.push(var);
            let loaded = self.spv.emit_res(OP_LOAD, i32_ty, &[var]);
            let val = self.coerce(Val { id: loaded, ty: MslType::Int }, &p.ty)?;
            self.vars.insert(p.name.clone(), VarBinding::Value(val));
            return Ok(());
        }

        if p.attrs.iter().any(|a| matches!(a, Attr::InstanceId)) {
            let i32_ty = self.spv.ty_int(32, true);
            let var = self.spv.global_var(i32_ty, SC_INPUT, None);
            self.spv.decorate(var, DEC_BUILTIN, &[BUILTIN_INSTANCE_INDEX]);
            self.interface.push(var);
            let loaded = self.spv.emit_res(OP_LOAD, i32_ty, &[var]);
            let val = self.coerce(Val { id: loaded, ty: MslType::Int }, &p.ty)?;
            self.vars.insert(p.name.clone(), VarBinding::Value(val));
            return Ok(());
        }

        if p.attrs.iter().any(|a| matches!(a, Attr::BaseInstance)) {
            let zero = self.spv.const_u32(0);
            let val = self.coerce(Val { id: zero, ty: MslType::Uint }, &p.ty)?;
            self.vars.insert(p.name.clone(), VarBinding::Value(val));
            return Ok(());
        }

        if p.attrs.iter().any(|a| matches!(a, Attr::Position)) && is_frag {
            let v4 = self.lower_type(&MslType::Vec(ScalarKind::Float, 4), false)?;
            let var = self.spv.global_var(v4, SC_INPUT, None);
            self.spv.decorate(var, DEC_BUILTIN, &[BUILTIN_FRAG_COORD]);
            self.interface.push(var);
            let loaded = self.spv.emit_res(OP_LOAD, v4, &[var]);
            let val = self.coerce(Val { id: loaded, ty: MslType::Vec(ScalarKind::Float, 4) }, &p.ty)?;
            self.vars.insert(p.name.clone(), VarBinding::Value(val));
            return Ok(());
        }

        if p.attrs.iter().any(|a| matches!(a, Attr::PointCoord)) && is_frag {
            let v2 = self.lower_type(&MslType::Vec(ScalarKind::Float, 2), false)?;
            let var = self.spv.global_var(v2, SC_INPUT, None);
            self.spv.decorate(var, DEC_BUILTIN, &[BUILTIN_POINT_COORD]);
            self.interface.push(var);
            let loaded = self.spv.emit_res(OP_LOAD, v2, &[var]);
            let val = self.coerce(Val { id: loaded, ty: MslType::Vec(ScalarKind::Float, 2) }, &p.ty)?;
            self.vars.insert(p.name.clone(), VarBinding::Value(val));
            return Ok(());
        }

        // An interpolation qualifier alone (`Barycentric(true)`) is not a coordinate request.
        if p.attrs.iter().any(|a| matches!(a, Attr::Barycentric(false))) && is_frag {
            let flat = p.attrs.iter().any(|a| matches!(a, Attr::Barycentric(true)));
            self.spv.emit_cap(CAP_FRAGMENT_BARYCENTRIC);
            self.spv.extension("SPV_KHR_fragment_shader_barycentric");
            let v3 = self.lower_type(&MslType::Vec(ScalarKind::Float, 3), false)?;
            let var = self.spv.global_var(v3, SC_INPUT, None);
            self.spv.decorate(var, DEC_BUILTIN, &[if flat { BUILTIN_BARY_COORD_NO_PERSP } else { BUILTIN_BARY_COORD }]);
            self.interface.push(var);
            let loaded = self.spv.emit_res(OP_LOAD, v3, &[var]);
            let val = self.coerce(Val { id: loaded, ty: MslType::Vec(ScalarKind::Float, 3) }, &p.ty)?;
            self.vars.insert(p.name.clone(), VarBinding::Value(val));
            return Ok(());
        }

        if p.attrs.iter().any(|a| matches!(a, Attr::FrontFacing)) && is_frag {
            let bty = self.spv.ty_bool();
            let var = self.spv.global_var(bty, SC_INPUT, None);
            self.spv.decorate(var, DEC_BUILTIN, &[BUILTIN_FRONT_FACING]);
            self.interface.push(var);
            let loaded = self.spv.emit_res(OP_LOAD, bty, &[var]);
            let val = self.coerce(Val { id: loaded, ty: MslType::Bool }, &p.ty)?;
            self.vars.insert(p.name.clone(), VarBinding::Value(val));
            return Ok(());
        }

        if p.attrs.iter().any(|a| matches!(a, Attr::ThreadIndexInGroup)) {
            let u32_ty = self.spv.ty_int(32, false);
            let id = self.load_builtin(BUILTIN_LOCAL_INVOCATION_INDEX, u32_ty);
            let val = self.coerce(Val { id, ty: MslType::Uint }, &p.ty)?;
            self.vars.insert(p.name.clone(), VarBinding::Value(val));
            return Ok(());
        }
        if p.attrs.iter().any(|a| matches!(a, Attr::ThreadsPerGroup | Attr::GroupsPerGrid | Attr::ThreadsPerGrid)) {
            let u32_ty = self.spv.ty_int(32, false);
            let uvec3_ty = self.spv.ty_vec(u32_ty, 3);
            let id = if p.attrs.iter().any(|a| matches!(a, Attr::ThreadsPerGroup)) {
                self.group_size
            } else {
                let groups = self.load_builtin(BUILTIN_NUM_WORKGROUPS, uvec3_ty);
                if p.attrs.iter().any(|a| matches!(a, Attr::GroupsPerGrid)) {
                    groups
                } else {
                    // The grid given to the dispatch, or all of its whole threadgroups.
                    let threads = self.spv.emit_res(OP_IMUL, uvec3_ty, &[groups, self.group_size]);
                    let ext = self.spv.glsl_ext;
                    self.spv.emit_res(OP_EXT_INST, uvec3_ty, &[ext, GLSL_UMIN, threads, self.grid_size])
                }
            };
            let (id, ty) = match &p.ty {
                MslType::Uint | MslType::Int => (self.spv.emit_res(OP_COMPOSITE_EXTRACT, u32_ty, &[id, 0]), MslType::Uint),
                MslType::Vec(_, 2) => {
                    let uvec2_ty = self.spv.ty_vec(u32_ty, 2);
                    (self.spv.emit_res(OP_VECTOR_SHUFFLE, uvec2_ty, &[id, id, 0, 1]), MslType::Vec(ScalarKind::Uint, 2))
                }
                _ => (id, MslType::Vec(ScalarKind::Uint, 3)),
            };
            let val = self.coerce(Val { id, ty }, &p.ty)?;
            self.vars.insert(p.name.clone(), VarBinding::Value(val));
            return Ok(());
        }

        if p.attrs.iter().any(|a| matches!(a, Attr::ThreadPosInGrid | Attr::ThreadPosInGroup | Attr::GroupPosInGrid)) {
            let builtin = if p.attrs.iter().any(|a| matches!(a, Attr::ThreadPosInGrid)) {
                BUILTIN_GLOBAL_INVOCATION_ID
            } else if p.attrs.iter().any(|a| matches!(a, Attr::ThreadPosInGroup)) {
                BUILTIN_LOCAL_INVOCATION_ID
            } else {
                BUILTIN_WORKGROUP_ID
            };
            let u32_ty = self.spv.ty_int(32, false);
            let uvec3_ty = self.spv.ty_vec(u32_ty, 3);
            let loaded = self.load_builtin(builtin, uvec3_ty);
            let val = match &p.ty {
                MslType::Uint | MslType::Int => {
                    let x = self.spv.emit_res(OP_COMPOSITE_EXTRACT, u32_ty, &[loaded, 0]);
                    self.coerce(Val { id: x, ty: MslType::Uint }, &p.ty)?
                }
                MslType::Vec(_, 2) => {
                    let uvec2_ty = self.spv.ty_vec(u32_ty, 2);
                    let xy = self.spv.emit_res(OP_VECTOR_SHUFFLE, uvec2_ty, &[loaded, loaded, 0, 1]);
                    self.coerce(Val { id: xy, ty: MslType::Vec(ScalarKind::Uint, 2) }, &p.ty)?
                }
                _ => self.coerce(Val { id: loaded, ty: MslType::Vec(ScalarKind::Uint, 3) }, &p.ty)?,
            };
            self.vars.insert(p.name.clone(), VarBinding::Value(val));
            return Ok(());
        }

        if p.attrs.iter().any(|a| matches!(a, Attr::StageIn)) {
            if let MslType::Struct(sname) = &p.ty {
                let sdef = self
                    .unit
                    .structs
                    .get(sname)
                    .ok_or_else(|| format!("unknown stage_in struct `{sname}`"))?
                    .clone();
                let spv_struct_ty = self.lower_type(&p.ty, false)?;
                let local_ptr = self.spv.local_var(spv_struct_ty);
                let mut next_loc = 0u32;
                let mut field_vals = Vec::with_capacity(sdef.fields.len());
                for f in &sdef.fields {
                    if f.attrs.iter().any(|a| matches!(a, Attr::PointSize)) {
                        field_vals.push(self.zero_val(&f.ty)?.id);
                        continue;
                    }
                    let io_ty = Self::io_type(&f.ty);
                    let fspv_ty = self.lower_type(&io_ty, false)?;
                    let gvar = self.spv.global_var(fspv_ty, SC_INPUT, None);
                    self.interface.push(gvar);
                    if is_frag && f.attrs.iter().any(|a| matches!(a, Attr::Position)) {
                        self.spv.decorate(gvar, DEC_BUILTIN, &[BUILTIN_FRAG_COORD]);
                    } else {
                        let loc = f
                            .attrs
                            .iter()
                            .find_map(|a| match a {
                                Attr::Attribute(n) | Attr::UserLoc(n) => Some(*n),
                                _ => None,
                            })
                            .unwrap_or(next_loc);
                        next_loc = next_loc.max(loc + 1);
                        self.spv.decorate(gvar, DEC_LOCATION, &[loc]);
                        if is_frag && (is_int_type(&io_ty) || f.attrs.iter().any(|a| matches!(a, Attr::Flat))) {
                            self.spv.decorate(gvar, DEC_FLAT, &[]);
                        }
                    }
                    let id = self.spv.emit_res(OP_LOAD, fspv_ty, &[gvar]);
                    field_vals.push(self.coerce(Val { id, ty: io_ty }, &f.ty)?.id);
                }
                let constructed = self.spv.emit_res(OP_COMPOSITE_CONSTRUCT, spv_struct_ty, &field_vals);
                self.spv.emit(OP_STORE, &[local_ptr, constructed]);
                self.vars.insert(
                    p.name.clone(),
                    VarBinding::Local { ptr: local_ptr, ty: p.ty.clone(), sc: SC_FUNCTION },
                );
                return Ok(());
            }
        }

        if let Some((bnum, bexpr, boff)) = p.attrs.iter().find_map(|a| match a {
            Attr::Buffer(n, s, off) => Some((*n, s.as_str(), *off)),
            _ => None,
        }) {
            let buf_idx = self.resolve_buffer_index(bnum, bexpr, boff);
            let range_start = if is_frag { 32 } else { 0 };
            let binding = self.claim_unique_binding(range_start + (buf_idx % 32), range_start, 32);
            match &p.ty {
                MslType::Ptr(inner) => {
                    if let MslType::Array(elem, 1) = inner.as_ref() {
                        // Tint runtime-sized SSBO array: `const device array<uint, 1>*` -> `Block { OpTypeRuntimeArray(uint) }`
                        let elem_spv = self.lower_type(elem, true)?;
                        let stride = self.mem_size(elem);
                        let rarr = self.spv.ty_runtime_array(elem_spv, stride);
                        let blk = self.spv.ty_struct(&[rarr]);
                        self.spv.decorate(blk, DEC_BLOCK, &[]);
                        self.spv.member_decorate(blk, 0, DEC_OFFSET, &[0]);
                    self.decorate_matrix(blk, 0, elem);
                        let var = self.spv.global_var(blk, SC_STORAGE_BUFFER, None);
                        self.spv.decorate(var, DEC_DESCRIPTOR_SET, &[0]);
                        self.spv.decorate(var, DEC_BINDING, &[binding]);
                        self.vars.insert(
                            p.name.clone(),
                            VarBinding::SsboArray { var_id: var, elem_ty: (**elem).clone() },
                        );
                    } else if let MslType::Struct(sname) = inner.as_ref() {
                        if self.is_runtime_array_wrapper_struct(sname).is_some() {
                            // Tint SSBO wrapper struct whose last member is `array<T, 1>` -> top-level `Block` with `OpTypeRuntimeArray`
                            let blk = self.lower_ssbo_block_struct(sname)?;
                            let var = self.spv.global_var(blk, SC_STORAGE_BUFFER, None);
                            self.spv.decorate(var, DEC_DESCRIPTOR_SET, &[0]);
                            self.spv.decorate(var, DEC_BINDING, &[binding]);
                            self.vars.insert(
                                p.name.clone(),
                                VarBinding::SsboSingle {
                                    var_id: var,
                                    ty: MslType::Struct(sname.clone()),
                                    direct_block: true,
                                },
                            );
                        } else {
                            let elem_spv = self.lower_type(inner, true)?;
                            let stride = self.mem_size(inner);
                            let rarr = self.spv.ty_runtime_array(elem_spv, stride);
                            let blk = self.spv.ty_struct(&[rarr]);
                            self.spv.decorate(blk, DEC_BLOCK, &[]);
                            self.spv.member_decorate(blk, 0, DEC_OFFSET, &[0]);
                    self.decorate_matrix(blk, 0, inner);
                            let var = self.spv.global_var(blk, SC_STORAGE_BUFFER, None);
                            self.spv.decorate(var, DEC_DESCRIPTOR_SET, &[0]);
                            self.spv.decorate(var, DEC_BINDING, &[binding]);
                            self.vars.insert(
                                p.name.clone(),
                                VarBinding::SsboArray { var_id: var, elem_ty: (**inner).clone() },
                            );
                        }
                    } else {
                        let elem_spv = self.lower_type(inner, true)?;
                        let stride = self.mem_size(inner);
                        let rarr = self.spv.ty_runtime_array(elem_spv, stride);
                        let blk = self.spv.ty_struct(&[rarr]);
                        self.spv.decorate(blk, DEC_BLOCK, &[]);
                        self.spv.member_decorate(blk, 0, DEC_OFFSET, &[0]);
                    self.decorate_matrix(blk, 0, inner);
                        let var = self.spv.global_var(blk, SC_STORAGE_BUFFER, None);
                        self.spv.decorate(var, DEC_DESCRIPTOR_SET, &[0]);
                        self.spv.decorate(var, DEC_BINDING, &[binding]);
                        self.vars.insert(
                            p.name.clone(),
                            VarBinding::SsboArray { var_id: var, elem_ty: (**inner).clone() },
                        );
                    }
                }
                MslType::Ref(inner) => {
                    let inner_spv = self.lower_type(inner, true)?;
                    let blk = self.spv.ty_struct(&[inner_spv]);
                    self.spv.decorate(blk, DEC_BLOCK, &[]);
                    self.spv.member_decorate(blk, 0, DEC_OFFSET, &[0]);
                    self.decorate_matrix(blk, 0, inner);
                    let var = self.spv.global_var(blk, SC_STORAGE_BUFFER, None);
                    self.spv.decorate(var, DEC_DESCRIPTOR_SET, &[0]);
                    self.spv.decorate(var, DEC_BINDING, &[binding]);
                    self.vars.insert(
                        p.name.clone(),
                        VarBinding::SsboSingle { var_id: var, ty: (**inner).clone(), direct_block: false },
                    );
                }
                other => {
                    let inner_spv = self.lower_type(other, true)?;
                    let blk = self.spv.ty_struct(&[inner_spv]);
                    self.spv.decorate(blk, DEC_BLOCK, &[]);
                    self.spv.member_decorate(blk, 0, DEC_OFFSET, &[0]);
                    self.decorate_matrix(blk, 0, other);
                    let var = self.spv.global_var(blk, SC_STORAGE_BUFFER, None);
                    self.spv.decorate(var, DEC_DESCRIPTOR_SET, &[0]);
                    self.spv.decorate(var, DEC_BINDING, &[binding]);
                    self.vars.insert(
                        p.name.clone(),
                        VarBinding::SsboSingle { var_id: var, ty: other.clone(), direct_block: false },
                    );
                }
            }
            return Ok(());
        }

        if let Some(tex_idx) = p.attrs.iter().find_map(|a| match a { Attr::Texture(n) => Some(*n), _ => None }) {
            let is_storage = matches!(p.ty, MslType::Texture2D(true)) && self.stage == ShaderStage::Compute;
            let (range_start, range_len) = if is_storage {
                (112, 8)
            } else if is_frag {
                (80, 16)
            } else {
                (64, 16)
            };
            let binding = self.claim_unique_binding(range_start + (tex_idx % range_len), range_start, range_len);
            let f32_ty = self.spv.ty_float(32);
            let img_ty = self.spv.ty_image_2d(f32_ty, is_storage);
            let var = self.spv.global_var(img_ty, SC_UNIFORM_CONSTANT, None);
            self.spv.decorate(var, DEC_DESCRIPTOR_SET, &[0]);
            self.spv.decorate(var, DEC_BINDING, &[binding]);
            self.vars.insert(p.name.clone(), VarBinding::Texture { var_id: var, storage: is_storage });
            return Ok(());
        }

        if let Some(samp_idx) = p.attrs.iter().find_map(|a| match a { Attr::Sampler(n) => Some(*n), _ => None }) {
            let range_start = if is_frag { 104 } else { 96 };
            let preferred = range_start + (samp_idx % 8);
            let mut chosen = None;
            if self.used_bindings.insert(preferred) {
                chosen = Some(preferred);
            } else {
                for i in 0..8u32 {
                    let cand = range_start + ((samp_idx + i) % 8);
                    if self.used_bindings.insert(cand) {
                        chosen = Some(cand);
                        break;
                    }
                }
            }
            let var = if let Some(binding) = chosen {
                let samp_ty = self.spv.ty_sampler();
                let v = self.spv.global_var(samp_ty, SC_UNIFORM_CONSTANT, None);
                self.spv.decorate(v, DEC_DESCRIPTOR_SET, &[0]);
                self.spv.decorate(v, DEC_BINDING, &[binding]);
                self.first_sampler_var.get_or_insert(v);
                v
            } else {
                self.first_sampler_var.unwrap_or_else(|| {
                    let samp_ty = self.spv.ty_sampler();
                    let v = self.spv.global_var(samp_ty, SC_UNIFORM_CONSTANT, None);
                    self.spv.decorate(v, DEC_DESCRIPTOR_SET, &[0]);
                    self.spv.decorate(v, DEC_BINDING, &[preferred]);
                    v
                })
            };
            self.vars.insert(p.name.clone(), VarBinding::Sampler { var_id: var });
            return Ok(());
        }

        Ok(())
    }

    fn is_opaque_or_ptr_struct(&self, sname: &str) -> bool {
        let Some(sdef) = self.unit.structs.get(sname) else { return false };
        sdef.fields.iter().any(|f| match &f.ty {
            MslType::Ptr(_)
            | MslType::Ref(_)
            | MslType::Texture2D(_)
            | MslType::Sampler
            | MslType::SamplerWrapper => true,
            MslType::Struct(inner) if inner != sname => self.is_opaque_or_ptr_struct(inner),
            _ => false,
        })
    }

    fn is_runtime_array_wrapper_struct(&self, sname: &str) -> Option<(usize, MslType)> {
        let sdef = self.unit.structs.get(sname)?;
        let last_idx = sdef.fields.len().checked_sub(1)?;
        if let MslType::Array(inner, 1) = &sdef.fields[last_idx].ty {
            Some((last_idx, (**inner).clone()))
        } else {
            None
        }
    }

    fn lower_ssbo_block_struct(&mut self, sname: &str) -> Result<u32, String> {
        if let Some(&(blk, _, _)) = self.ssbo_runtime_block_structs.get(sname) {
            return Ok(blk);
        }
        let sdef = self
            .unit
            .structs
            .get(sname)
            .ok_or_else(|| format!("unknown SSBO struct `{sname}`"))?
            .clone();
        let last_idx = sdef.fields.len().saturating_sub(1);
        let mut m_ids = Vec::with_capacity(sdef.fields.len());
        let mut rarr_spv = 0u32;
        for (idx, f) in sdef.fields.iter().enumerate() {
            if idx == last_idx {
                if let MslType::Array(inner, 1) = &f.ty {
                    let elem_spv = self.lower_type(inner, true)?;
                    let stride = self.mem_size(inner);
                    rarr_spv = self.spv.ty_runtime_array(elem_spv, stride);
                    m_ids.push(rarr_spv);
                    continue;
                }
            }
            m_ids.push(self.lower_type(&f.ty, true)?);
        }
        let blk = self.spv.ty_struct(&m_ids);
        self.spv.decorate(blk, DEC_BLOCK, &[]);
        self.decorate_layout(blk, &sdef.fields);
        self.ssbo_runtime_block_structs.insert(sname.to_string(), (blk, last_idx, rarr_spv));
        Ok(blk)
    }

    fn resolve_expr_to_binding(
        &mut self,
        expr: &Expr,
        expected_ty: Option<&MslType>,
    ) -> Result<VarBinding, String> {
        match expr {
            Expr::Ident(n) => {
                if let Some(b) = self.vars.get(n).cloned() {
                    if matches!(
                        b,
                        VarBinding::SsboSingle { .. }
                            | VarBinding::SsboArray { .. }
                            | VarBinding::Texture { .. }
                            | VarBinding::Sampler { .. }
                            | VarBinding::SamplerWrapper { .. }
                            | VarBinding::ClassInstance { .. }
                            | VarBinding::UnboundPtr
                    ) {
                        return Ok(b);
                    }
                    if matches!(expected_ty, Some(MslType::Ptr(_) | MslType::Ref(_))) {
                        if matches!(b, VarBinding::Local { .. }) {
                            return Ok(b);
                        }
                    }
                }
            }
            Expr::AddrOf(inner) => {
                if let Expr::Ident(n) = inner.as_ref() {
                    if let Some(
                        b @ (VarBinding::SsboSingle { .. }
                        | VarBinding::SsboArray { .. }
                        | VarBinding::Texture { .. }
                        | VarBinding::Sampler { .. }
                        | VarBinding::SamplerWrapper { .. }
                        | VarBinding::ClassInstance { .. }),
                    ) = self.vars.get(n).cloned()
                    {
                        return Ok(b);
                    }
                }
                if let Ok((ptr, ty, sc, _)) = self.eval_lvalue(inner) {
                    return Ok(VarBinding::Local { ptr, ty, sc });
                }
            }
            Expr::Member(base, field) => {
                if let Expr::Ident(iname) = base.as_ref() {
                    if let Some(VarBinding::ClassInstance { fields, .. }) = self.vars.get(iname).cloned() {
                        if let Some(fb) = fields.get(field) {
                            return Ok(fb.clone());
                        }
                    }
                }
                if matches!(expected_ty, Some(MslType::Ptr(_) | MslType::Ref(_))) {
                    if let Ok((ptr, ty, sc, _)) = self.eval_lvalue(expr) {
                        return Ok(VarBinding::Local { ptr, ty, sc });
                    }
                }
            }
            Expr::StructInit(sname, entries) => {
                let resolved = if sname.is_empty() {
                    match expected_ty {
                        Some(MslType::Struct(n)) => n.clone(),
                        _ => String::new(),
                    }
                } else {
                    sname.clone()
                };
                if !resolved.is_empty() && self.is_opaque_or_ptr_struct(&resolved) {
                    return self.build_opaque_struct_instance(&resolved, entries);
                }
            }
            _ => {}
        }
        // Fallback: if expecting Ptr/Ref, try lvalue first, then materialize value in local temp
        if let Some(MslType::Ptr(inner) | MslType::Ref(inner)) = expected_ty {
            if let Ok((ptr, ty, sc, _)) = self.eval_lvalue(expr) {
                return Ok(VarBinding::Local { ptr, ty, sc });
            }
            let ev = self.eval_expr_typed(expr, Some(inner))?;
            let c = self.coerce(ev, inner)?;
            let pspv = self.lower_type(inner, false)?;
            let ptr = self.spv.local_var(pspv);
            self.spv.emit(OP_STORE, &[ptr, c.id]);
            return Ok(VarBinding::Local { ptr, ty: (**inner).clone(), sc: SC_FUNCTION });
        }
        let v = self.eval_expr_typed(expr, expected_ty)?;
        let c = if let Some(et) = expected_ty { self.coerce(v, et)? } else { v };
        let pspv = self.lower_type(&c.ty, false)?;
        let ptr = self.spv.local_var(pspv);
        self.spv.emit(OP_STORE, &[ptr, c.id]);
        Ok(VarBinding::Local { ptr, ty: c.ty, sc: SC_FUNCTION })
    }

    fn build_opaque_struct_instance(
        &mut self,
        sname: &str,
        entries: &[(Option<String>, Expr)],
    ) -> Result<VarBinding, String> {
        let sdef = self
            .unit
            .structs
            .get(sname)
            .ok_or_else(|| format!("unknown struct `{sname}`"))?
            .clone();
        let mut fields = HashMap::new();
        for (i, (opt_name, expr)) in entries.iter().enumerate() {
            let fdef = if let Some(fname) = opt_name {
                sdef.fields.iter().find(|f| &f.name == fname)
            } else {
                sdef.fields.get(i)
            };
            if let Some(f) = fdef {
                let binding = self.resolve_expr_to_binding(expr, Some(&f.ty))?;
                fields.insert(f.name.clone(), binding);
            }
        }
        for f in &sdef.fields {
            if !fields.contains_key(&f.name) {
                let b = match &f.ty {
                    MslType::Ptr(_)
                    | MslType::Ref(_)
                    | MslType::Texture2D(_)
                    | MslType::Sampler => VarBinding::UnboundPtr,
                    MslType::SamplerWrapper => VarBinding::SamplerWrapper { tex_var: None, samp_var: None },
                    fty => {
                        let spv_ty = self.lower_type(fty, false)?;
                        let ptr = self.spv.local_var(spv_ty);
                        let z = self.zero_val(fty)?;
                        self.spv.emit(OP_STORE, &[ptr, z.id]);
                        VarBinding::Local { ptr, ty: fty.clone(), sc: SC_FUNCTION }
                    }
                };
                fields.insert(f.name.clone(), b);
            }
        }
        Ok(VarBinding::ClassInstance { class_name: sname.to_string(), fields })
    }

    /// Metal's alignment of a type in memory.
    fn mem_align(&self, ty: &MslType) -> u32 {
        match ty {
            MslType::Bool | MslType::Vec(ScalarKind::Bool, _) => self.mem_size(ty),
            MslType::Int | MslType::Uint | MslType::Float => 4,
            MslType::Vec(_, 2) | MslType::Mat(_, 2) => 8,
            MslType::Vec(..) | MslType::Mat(..) => 16,
            MslType::Mem(m) if m.packed => m.scalar.bytes(),
            MslType::Mem(_) => self.mem_size(ty),
            MslType::Array(inner, _) => self.mem_align(inner),
            MslType::Struct(name) => self
                .unit
                .structs
                .get(name)
                .map(|s| s.fields.iter().map(|f| self.mem_align(&f.ty)).max().unwrap_or(1))
                .unwrap_or(4),
            MslType::Ptr(_) | MslType::Ref(_) => 8,
            _ => 4,
        }
    }

    /// Metal's `sizeof`: unpacked three-component vectors take the room of four.
    fn mem_size(&self, ty: &MslType) -> u32 {
        let padded = |n: u32| if n == 3 { 4 } else { n };
        match ty {
            MslType::Bool => 1,
            MslType::Int | MslType::Uint | MslType::Float => 4,
            MslType::Vec(ScalarKind::Bool, n) => padded(*n),
            MslType::Vec(_, n) => 4 * padded(*n),
            MslType::Mem(m) if m.packed => m.scalar.bytes() * m.n,
            MslType::Mem(m) => m.scalar.bytes() * padded(m.n),
            MslType::Mat(cols, rows) => cols * 4 * padded(*rows),
            MslType::Array(inner, len) => self.mem_size(inner) * (*len),
            MslType::Struct(name) => {
                let Some(s) = self.unit.structs.get(name) else { return 16 };
                let end = s.fields.iter().fold(0u32, |off, f| off.next_multiple_of(self.mem_align(&f.ty)) + self.mem_size(&f.ty));
                end.next_multiple_of(self.mem_align(ty)).max(1)
            }
            MslType::Ptr(_) | MslType::Ref(_) => 8,
            _ => 4,
        }
    }

    /// Lays out a structure's fields as Metal does.
    fn decorate_layout(&mut self, sid: u32, fields: &[StructField]) {
        let mut off = 0u32;
        for (idx, f) in fields.iter().enumerate() {
            off = off.next_multiple_of(self.mem_align(&f.ty));
            self.spv.member_decorate(sid, idx as u32, DEC_OFFSET, &[off]);
            self.decorate_matrix(sid, idx as u32, &f.ty);
            off += self.mem_size(&f.ty);
        }
    }

    /// Lays out the matrices a structure's member is made of, if any.
    fn decorate_matrix(&mut self, sid: u32, member: u32, mut ty: &MslType) {
        while let MslType::Array(inner, _) = ty {
            ty = inner;
        }
        if let MslType::Mat(_, rows) = ty {
            self.spv.member_decorate(sid, member, DEC_COL_MAJOR, &[]);
            self.spv.member_decorate(sid, member, DEC_MATRIX_STRIDE, &[if *rows == 2 { 8 } else { 16 }]);
        }
    }

    /// The SPIR-V type of a type in memory, and its scalar's.
    fn lower_mem(&mut self, m: MemTy) -> (u32, u32) {
        let bits = m.scalar.bytes() * 8;
        let scalar = match m.scalar.value_kind() {
            ScalarKind::Float => self.spv.ty_float(bits),
            kind => self.spv.ty_int(bits, kind == ScalarKind::Int),
        };
        (if m.n > 1 { self.spv.ty_vec(scalar, m.n) } else { scalar }, scalar)
    }

    fn mem_const(&mut self, m: MemTy, v: u32) -> u32 {
        let (ty, scalar) = self.lower_mem(m);
        let c = self.spv.const_width(scalar, m.scalar.bytes() * 8, v);
        if m.n > 1 { self.spv.const_composite(ty, &vec![c; m.n as usize]) } else { c }
    }

    /// The value of something loaded from memory in its stored form.
    fn from_mem(&mut self, id: u32, m: MemTy) -> Result<Val, String> {
        let ty = m.value();
        let spv_ty = self.lower_type(&ty, false)?;
        let id = match m.scalar {
            MemScalar::Bool => {
                let zero = self.mem_const(m, 0);
                self.spv.emit_res(OP_INOT_EQUAL, spv_ty, &[id, zero])
            }
            MemScalar::F16 => self.spv.emit_res(OP_F_CONVERT, spv_ty, &[id]),
            MemScalar::I8 | MemScalar::I16 | MemScalar::I64 => self.spv.emit_res(OP_S_CONVERT, spv_ty, &[id]),
            MemScalar::U8 | MemScalar::U16 | MemScalar::U64 => self.spv.emit_res(OP_U_CONVERT, spv_ty, &[id]),
            MemScalar::I32 | MemScalar::U32 | MemScalar::F32 => id,
        };
        Ok(Val { id, ty })
    }

    /// A value converted to the form it is stored in.
    fn to_mem(&mut self, val: Val, m: MemTy) -> Result<Val, String> {
        let v = self.coerce(val, &m.value())?;
        let (ty, _) = self.lower_mem(m);
        let id = match m.scalar {
            MemScalar::Bool => {
                let (one, zero) = (self.mem_const(m, 1), self.mem_const(m, 0));
                self.spv.emit_res(OP_SELECT, ty, &[v.id, one, zero])
            }
            MemScalar::F16 => self.spv.emit_res(OP_F_CONVERT, ty, &[v.id]),
            MemScalar::I8 | MemScalar::I16 | MemScalar::I64 => self.spv.emit_res(OP_S_CONVERT, ty, &[v.id]),
            MemScalar::U8 | MemScalar::U16 | MemScalar::U64 => self.spv.emit_res(OP_U_CONVERT, ty, &[v.id]),
            MemScalar::I32 | MemScalar::U32 | MemScalar::F32 => v.id,
        };
        Ok(Val { id, ty: MslType::Mem(m) })
    }

    /// The type a shader stage passes a structure field as.
    fn io_type(ty: &MslType) -> MslType {
        match ty.value() {
            MslType::Bool => MslType::Int,
            t => t,
        }
    }

    fn lower_type(&mut self, ty: &MslType, ssbo_layout: bool) -> Result<u32, String> {
        Ok(match ty {
            MslType::Void => self.spv.ty_void(),
            MslType::Bool => self.spv.ty_bool(),
            MslType::Int => self.spv.ty_int(32, true),
            MslType::Uint => self.spv.ty_int(32, false),
            MslType::Float => self.spv.ty_float(32),
            MslType::Vec(sk, n) => {
                let elem = match sk {
                    ScalarKind::Bool => self.spv.ty_bool(),
                    ScalarKind::Int => self.spv.ty_int(32, true),
                    ScalarKind::Uint => self.spv.ty_int(32, false),
                    ScalarKind::Float => self.spv.ty_float(32),
                };
                self.spv.ty_vec(elem, *n)
            }
            MslType::Mat(cols, rows) => {
                let f = self.spv.ty_float(32);
                let col = self.spv.ty_vec(f, *rows);
                self.spv.ty_mat(col, *cols)
            }
            MslType::Array(inner, len) => {
                let elem = self.lower_type(inner, ssbo_layout)?;
                // Arrays of the booleans shaders compute with have no memory form.
                let stride = if matches!(**inner, MslType::Bool | MslType::Vec(ScalarKind::Bool, _)) { 0 } else { self.mem_size(inner) };
                self.spv.ty_array(elem, (*len).max(1), stride)
            }
            MslType::Mem(m) => self.lower_mem(*m).0,
            MslType::Struct(name) => {
                if let Some(&id) = self.struct_spv_types.get(name) {
                    return Ok(id);
                }
                let sdef = self
                    .unit
                    .structs
                    .get(name)
                    .ok_or_else(|| format!("unknown struct `{name}`"))?
                    .clone();
                let mut m_ids = Vec::with_capacity(sdef.fields.len());
                for f in &sdef.fields {
                    m_ids.push(self.lower_type(&f.ty, true)?);
                }
                let sid = self.spv.ty_struct(&m_ids);
                self.decorate_layout(sid, &sdef.fields);
                self.struct_spv_types.insert(name.clone(), sid);
                sid
            }
            MslType::Ptr(inner) | MslType::Ref(inner) => self.lower_type(inner, ssbo_layout)?,
            MslType::Texture2D(storage) => {
                let f = self.spv.ty_float(32);
                self.spv.ty_image_2d(f, *storage)
            }
            MslType::Sampler => self.spv.ty_sampler(),
            MslType::SamplerWrapper => self.spv.ty_int(32, true),
        })
    }

    fn zero_val(&mut self, ty: &MslType) -> Result<Val, String> {
        let id = match ty {
            MslType::Bool => self.spv.const_bool(false),
            MslType::Int => self.spv.const_i32(0),
            MslType::Uint => self.spv.const_u32(0),
            MslType::Float => self.spv.const_f32(0.0),
            MslType::Vec(sk, n) => {
                let z = self.zero_val(&scalar_to_type(*sk))?.id;
                let vty = self.lower_type(ty, false)?;
                let elems = vec![z; *n as usize];
                self.spv.const_composite(vty, &elems)
            }
            MslType::Mat(c, r) => {
                let col_z = self.zero_val(&MslType::Vec(ScalarKind::Float, *r))?.id;
                let mty = self.lower_type(ty, false)?;
                let cols = vec![col_z; *c as usize];
                self.spv.const_composite(mty, &cols)
            }
            MslType::Array(inner, len) => {
                let ez = self.zero_val(inner)?.id;
                let aty = self.lower_type(ty, false)?;
                let elems = vec![ez; (*len).max(1) as usize];
                self.spv.const_composite(aty, &elems)
            }
            MslType::Struct(name) => {
                let sdef = self.unit.structs.get(name).cloned().ok_or_else(|| format!("unknown struct {name}"))?;
                let mut fz = Vec::with_capacity(sdef.fields.len());
                for f in &sdef.fields {
                    fz.push(self.zero_val(&f.ty)?.id);
                }
                let sty = self.lower_type(ty, false)?;
                self.spv.const_composite(sty, &fz)
            }
            MslType::Mem(m) => self.mem_const(*m, 0),
            _ => self.spv.const_f32(0.0),
        };
        Ok(Val { id, ty: ty.clone() })
    }

    fn coerce(&mut self, val: Val, target: &MslType) -> Result<Val, String> {
        if &val.ty == target {
            return Ok(val);
        }
        if let MslType::Mem(m) = val.ty {
            let v = self.from_mem(val.id, m)?;
            return self.coerce(v, target);
        }
        if let MslType::Mem(m) = target {
            return self.to_mem(val, *m);
        }
        match (&val.ty, target) {
            (MslType::Int, MslType::Uint) => {
                let ty = self.spv.ty_int(32, false);
                let id = self.spv.emit_res(OP_BITCAST, ty, &[val.id]);
                Ok(Val { id, ty: MslType::Uint })
            }
            (MslType::Uint, MslType::Int) => {
                let ty = self.spv.ty_int(32, true);
                let id = self.spv.emit_res(OP_BITCAST, ty, &[val.id]);
                Ok(Val { id, ty: MslType::Int })
            }
            (MslType::Int, MslType::Float) => {
                let ty = self.spv.ty_float(32);
                let id = self.spv.emit_res(OP_CONVERT_S_TO_F, ty, &[val.id]);
                Ok(Val { id, ty: MslType::Float })
            }
            (MslType::Uint, MslType::Float) => {
                let ty = self.spv.ty_float(32);
                let id = self.spv.emit_res(OP_CONVERT_U_TO_F, ty, &[val.id]);
                Ok(Val { id, ty: MslType::Float })
            }
            (MslType::Float, MslType::Int) => {
                let ty = self.spv.ty_int(32, true);
                let id = self.spv.emit_res(OP_CONVERT_F_TO_S, ty, &[val.id]);
                Ok(Val { id, ty: MslType::Int })
            }
            (MslType::Float, MslType::Uint) => {
                let ty = self.spv.ty_int(32, false);
                let id = self.spv.emit_res(OP_CONVERT_F_TO_U, ty, &[val.id]);
                Ok(Val { id, ty: MslType::Uint })
            }
            (MslType::Bool, MslType::Int) => {
                let ity = self.spv.ty_int(32, true);
                let one = self.spv.const_i32(1);
                let zero = self.spv.const_i32(0);
                let id = self.spv.emit_res(OP_SELECT, ity, &[val.id, one, zero]);
                Ok(Val { id, ty: MslType::Int })
            }
            (MslType::Bool, MslType::Uint) => {
                let uty = self.spv.ty_int(32, false);
                let one = self.spv.const_u32(1);
                let zero = self.spv.const_u32(0);
                let id = self.spv.emit_res(OP_SELECT, uty, &[val.id, one, zero]);
                Ok(Val { id, ty: MslType::Uint })
            }
            (MslType::Bool, MslType::Float) => {
                let fty = self.spv.ty_float(32);
                let one = self.spv.const_f32(1.0);
                let zero = self.spv.const_f32(0.0);
                let id = self.spv.emit_res(OP_SELECT, fty, &[val.id, one, zero]);
                Ok(Val { id, ty: MslType::Float })
            }
            (MslType::Float | MslType::Int | MslType::Uint | MslType::Bool, MslType::Vec(sk, n)) => {
                let s = self.coerce(val, &scalar_to_type(*sk))?;
                let vty = self.lower_type(target, false)?;
                let elems = vec![s.id; *n as usize];
                let id = self.spv.emit_res(OP_COMPOSITE_CONSTRUCT, vty, &elems);
                Ok(Val { id, ty: target.clone() })
            }
            (MslType::Vec(sk1, n1), MslType::Vec(sk2, n2)) => {
                let (sk1, n1, sk2, n2) = (*sk1, *n1, *sk2, *n2);
                let same_len = if n1 != n2 {
                    let s1_ty = scalar_to_type(sk1);
                    let s1_spv = self.lower_type(&s1_ty, false)?;
                    let z1 = self.zero_val(&s1_ty)?.id;
                    let mut comps = Vec::with_capacity(n2 as usize);
                    for i in 0..n2 {
                        if i < n1 {
                            comps.push(self.spv.emit_res(OP_COMPOSITE_EXTRACT, s1_spv, &[val.id, i]));
                        } else {
                            comps.push(z1);
                        }
                    }
                    let mid_ty = MslType::Vec(sk1, n2);
                    let mid_spv = self.lower_type(&mid_ty, false)?;
                    let mid_id = self.spv.emit_res(OP_COMPOSITE_CONSTRUCT, mid_spv, &comps);
                    Val { id: mid_id, ty: mid_ty }
                } else {
                    val
                };
                if sk1 == sk2 {
                    return Ok(same_len);
                }
                let vty = self.lower_type(target, false)?;
                match (sk1, sk2) {
                    (ScalarKind::Bool, ScalarKind::Int | ScalarKind::Uint | ScalarKind::Float) => {
                        let one_s = match sk2 {
                            ScalarKind::Float => self.spv.const_f32(1.0),
                            ScalarKind::Uint => self.spv.const_u32(1),
                            _ => self.spv.const_i32(1),
                        };
                        let zero_s = self.zero_val(&scalar_to_type(sk2))?.id;
                        let ones = self.spv.const_composite(vty, &vec![one_s; n2 as usize]);
                        let zeros = self.spv.const_composite(vty, &vec![zero_s; n2 as usize]);
                        let id = self.spv.emit_res(OP_SELECT, vty, &[same_len.id, ones, zeros]);
                        Ok(Val { id, ty: target.clone() })
                    }
                    (ScalarKind::Int | ScalarKind::Uint | ScalarKind::Float, ScalarKind::Bool) => {
                        let z = self.zero_val(&same_len.ty)?.id;
                        let opc = if sk1 == ScalarKind::Float { OP_FUNORD_NOT_EQUAL } else { OP_INOT_EQUAL };
                        let id = self.spv.emit_res(opc, vty, &[same_len.id, z]);
                        Ok(Val { id, ty: target.clone() })
                    }
                    _ => {
                        let op = match (sk1, sk2) {
                            (ScalarKind::Int, ScalarKind::Float) => OP_CONVERT_S_TO_F,
                            (ScalarKind::Uint, ScalarKind::Float) => OP_CONVERT_U_TO_F,
                            (ScalarKind::Float, ScalarKind::Int) => OP_CONVERT_F_TO_S,
                            (ScalarKind::Float, ScalarKind::Uint) => OP_CONVERT_F_TO_U,
                            _ => OP_BITCAST,
                        };
                        let id = self.spv.emit_res(op, vty, &[same_len.id]);
                        Ok(Val { id, ty: target.clone() })
                    }
                }
            }
            (MslType::Vec(sk, _), MslType::Bool | MslType::Int | MslType::Uint | MslType::Float) => {
                let s_ty = scalar_to_type(*sk);
                let s_spv = self.lower_type(&s_ty, false)?;
                let x = self.spv.emit_res(OP_COMPOSITE_EXTRACT, s_spv, &[val.id, 0]);
                self.coerce(Val { id: x, ty: s_ty }, target)
            }
            (MslType::Int, MslType::Bool) => {
                let z = self.spv.const_i32(0);
                let bty = self.spv.ty_bool();
                let id = self.spv.emit_res(OP_INOT_EQUAL, bty, &[val.id, z]);
                Ok(Val { id, ty: MslType::Bool })
            }
            (MslType::Uint, MslType::Bool) => {
                let z = self.spv.const_u32(0);
                let bty = self.spv.ty_bool();
                let id = self.spv.emit_res(OP_INOT_EQUAL, bty, &[val.id, z]);
                Ok(Val { id, ty: MslType::Bool })
            }
            (MslType::Float, MslType::Bool) => {
                let z = self.spv.const_f32(0.0);
                let bty = self.spv.ty_bool();
                let id = self.spv.emit_res(OP_FUNORD_NOT_EQUAL, bty, &[val.id, z]);
                Ok(Val { id, ty: MslType::Bool })
            }
            (MslType::Array(t1, n1), MslType::Array(t2, n2)) => {
                let t1 = (**t1).clone();
                let t2 = (**t2).clone();
                let t1_spv = self.lower_type(&t1, false)?;
                let mut elems = Vec::with_capacity(*n2 as usize);
                for i in 0..(*n2) {
                    if i < *n1 {
                        let ex = self.spv.emit_res(OP_COMPOSITE_EXTRACT, t1_spv, &[val.id, i]);
                        let c = self.coerce(Val { id: ex, ty: t1.clone() }, &t2)?;
                        elems.push(c.id);
                    } else {
                        elems.push(self.zero_val(&t2)?.id);
                    }
                }
                let aty = self.lower_type(target, false)?;
                let id = self.spv.emit_res(OP_COMPOSITE_CONSTRUCT, aty, &elems);
                Ok(Val { id, ty: target.clone() })
            }
            (MslType::Void, _) => self.zero_val(target),
            (_, MslType::Void) => Ok(val),
            _ => self.zero_val(target),
        }
    }

    fn stmt_contains_return(s: &Stmt) -> bool {
        match s {
            Stmt::Return(_) => true,
            Stmt::Block(v) | Stmt::Multi(v) => v.iter().any(Self::stmt_contains_return),
            Stmt::If { then_branch, else_branch, .. } => {
                then_branch.iter().any(Self::stmt_contains_return)
                    || else_branch.iter().any(Self::stmt_contains_return)
            }
            Stmt::While { body, .. } | Stmt::DoWhile { body, .. } | Stmt::For { body, .. } => {
                body.iter().any(Self::stmt_contains_return)
            }
            Stmt::Switch { cases, .. } => {
                cases.iter().any(|(_, b)| b.iter().any(Self::stmt_contains_return))
            }
            _ => false,
        }
    }

    /// Loads an input builtin; each builtin has one variable however often it is read.
    fn load_builtin(&mut self, builtin: u32, ty: u32) -> u32 {
        let var = match self.builtin_inputs.get(&builtin) {
            Some(&var) => var,
            None => {
                let var = self.spv.global_var(ty, SC_INPUT, None);
                self.spv.decorate(var, DEC_BUILTIN, &[builtin]);
                self.interface.push(var);
                self.builtin_inputs.insert(builtin, var);
                var
            }
        };
        self.spv.emit_res(OP_LOAD, ty, &[var])
    }

    /// A kernel's first instructions. A grid that is not a whole number of threadgroups is
    /// dispatched rounded up; the threads outside it, which Metal never starts, return.
    fn start_kernel(&mut self) {
        self.group_size = self.spv.spec_uvec3(SPEC_GROUP_SIZE, 1);
        self.spv.decorate(self.group_size, DEC_BUILTIN, &[BUILTIN_WORKGROUP_SIZE]);
        self.grid_size = self.spv.spec_uvec3(SPEC_GRID_SIZE, WHOLE_GROUPS);
        let u32_ty = self.spv.ty_int(32, false);
        let uvec3_ty = self.spv.ty_vec(u32_ty, 3);
        let bool_ty = self.spv.ty_bool();
        let bvec3_ty = self.spv.ty_vec(bool_ty, 3);
        let position = self.load_builtin(BUILTIN_GLOBAL_INVOCATION_ID, uvec3_ty);
        let beyond = self.spv.emit_res(OP_UGREATER_THAN_EQUAL, bvec3_ty, &[position, self.grid_size]);
        let outside = self.spv.emit_res(OP_ANY, bool_ty, &[beyond]);
        let (leave, inside) = (self.spv.alloc_id(), self.spv.alloc_id());
        self.spv.emit(OP_SELECTION_MERGE, &[inside, 0]);
        self.spv.emit(OP_BRANCH_CONDITIONAL, &[outside, leave, inside]);
        self.spv.emit(OP_LABEL, &[leave]);
        self.spv.emit(OP_RETURN, &[]);
        self.spv.emit(OP_LABEL, &[inside]);
    }

    fn lower_stmts(&mut self, stmts: &[Stmt]) -> Result<(), String> {
        let mut i = 0;
        while i < stmts.len() {
            if self.terminated {
                break;
            }
            let s = &stmts[i];
            let has_ret = self.inline_ret.is_some() && Self::stmt_contains_return(s);
            let is_direct_ret = matches!(s, Stmt::Return(_));
            self.lower_stmt(s)?;
            i += 1;
            if is_direct_ret && self.inline_ret.is_some() {
                // Skip dead statements immediately following `return;` in the same block
                break;
            }
            if has_ret && i < stmts.len() && !self.terminated {
                if let Some(ctx) = self.inline_ret.clone() {
                    let bty = self.spv.ty_bool();
                    let returned = self.spv.emit_res(OP_LOAD, bty, &[ctx.ret_flag_ptr]);
                    let cont = self.spv.emit_res(OP_LOGICAL_NOT, bty, &[returned]);
                    let then_lbl = self.spv.alloc_id();
                    let merge_lbl = self.spv.alloc_id();
                    self.spv.emit(OP_SELECTION_MERGE, &[merge_lbl, 0]);
                    self.spv.emit(OP_BRANCH_CONDITIONAL, &[cont, then_lbl, merge_lbl]);
                    self.spv.label(then_lbl);
                    self.terminated = false;
                    self.lower_stmts(&stmts[i..])?;
                    if !self.terminated {
                        self.spv.emit(OP_BRANCH, &[merge_lbl]);
                    }
                    self.spv.label(merge_lbl);
                    self.terminated = false;
                    break;
                }
            }
        }
        Ok(())
    }

    fn lower_stmt(&mut self, stmt: &Stmt) -> Result<(), String> {
        match stmt {
            Stmt::VarDecl { name, ty, init } => {
                if *ty == MslType::Sampler {
                    let var_id = self.alloc_constexpr_sampler();
                    self.vars.insert(name.clone(), VarBinding::Sampler { var_id });
                    return Ok(());
                }
                // Check if declaring a class instance or Tint module-vars pointer/resource struct
                if let MslType::Struct(cname) = ty {
                    if let Some(cdef) = self.unit.classes.get(cname).cloned() {
                        let mut fields = HashMap::new();
                        for f in &cdef.fields {
                            let binding = match &f.ty {
                                MslType::Ptr(_) | MslType::Texture2D(_) | MslType::Sampler => {
                                    VarBinding::UnboundPtr
                                }
                                MslType::SamplerWrapper => VarBinding::SamplerWrapper {
                                    tex_var: None,
                                    samp_var: None,
                                },
                                fty => {
                                    let spv_ty = self.lower_type(fty, false)?;
                                    let ptr = self.spv.local_var(spv_ty);
                                    let init_v = if let Some(ref ie) = f.init {
                                        if let Ok(v) = self.eval_expr_typed(ie, Some(fty)) {
                                            self.coerce(v, fty).unwrap_or_else(|_| self.zero_val(fty).unwrap())
                                        } else {
                                            self.zero_val(fty)?
                                        }
                                    } else {
                                        self.zero_val(fty)?
                                    };
                                    self.spv.emit(OP_STORE, &[ptr, init_v.id]);
                                    VarBinding::Local { ptr, ty: fty.clone(), sc: SC_FUNCTION }
                                }
                            };
                            fields.insert(f.name.clone(), binding);
                        }
                        self.vars.insert(
                            name.clone(),
                            VarBinding::ClassInstance { class_name: cname.clone(), fields },
                        );
                        return Ok(());
                    }
                    if self.is_opaque_or_ptr_struct(cname) {
                        let binding = match init {
                            Some(Expr::StructInit(_, entries)) => {
                                self.build_opaque_struct_instance(cname, entries)?
                            }
                            Some(ie) => self.resolve_expr_to_binding(ie, Some(ty))?,
                            None => self.build_opaque_struct_instance(cname, &[])?,
                        };
                        self.vars.insert(name.clone(), binding);
                        return Ok(());
                    }
                }
                if matches!(ty, MslType::Ptr(_) | MslType::Ref(_)) {
                    if let Some(ie) = init {
                        let binding = self.resolve_expr_to_binding(ie, Some(ty))?;
                        self.vars.insert(name.clone(), binding);
                        return Ok(());
                    }
                }
                let spv_ty = self.lower_type(ty, false)?;
                let ptr = self.spv.local_var(spv_ty);
                let init_val = if let Some(e) = init {
                    let v = self.eval_expr_typed(e, Some(ty))?;
                    self.coerce(v, ty)?
                } else {
                    self.zero_val(ty)?
                };
                self.spv.emit(OP_STORE, &[ptr, init_val.id]);
                self.vars.insert(
                    name.clone(),
                    VarBinding::Local { ptr, ty: ty.clone(), sc: SC_FUNCTION },
                );
            }
            Stmt::Expr(e) => {
                let _ = self.eval_expr_typed(e, None)?;
            }
            Stmt::Discard => {
                self.spv.emit(OP_KILL, &[]);
                self.terminated = true;
            }
            Stmt::Break => {
                if let Some(b) = self.breakables.last() {
                    let merge = match *b {
                        Breakable::Loop { merge, .. } | Breakable::Switch { merge } => merge,
                    };
                    self.spv.emit(OP_BRANCH, &[merge]);
                    self.terminated = true;
                }
            }
            Stmt::Continue => {
                let cont = self.breakables.iter().rev().find_map(|b| match *b {
                    Breakable::Loop { cont, .. } => Some(cont),
                    Breakable::Switch { .. } => None,
                });
                if let Some(cont) = cont {
                    self.spv.emit(OP_BRANCH, &[cont]);
                    self.terminated = true;
                }
            }
            Stmt::Return(expr) => {
                if let Some(ctx) = self.inline_ret.clone() {
                    if let Some(e) = expr {
                        if ctx.ret_ty != MslType::Void && ctx.ret_val_ptr != 0 {
                            let v = self.eval_expr_typed(e, Some(&ctx.ret_ty))?;
                            let c = self.coerce(v, &ctx.ret_ty)?;
                            self.spv.emit(OP_STORE, &[ctx.ret_val_ptr, c.id]);
                        }
                    }
                    let t = self.spv.const_bool(true);
                    self.spv.emit(OP_STORE, &[ctx.ret_flag_ptr, t]);
                    // Inside a loop or switch: leave it (see `lower_loop`).
                    if let Some(b) = self.breakables.last() {
                        let merge = match *b {
                            Breakable::Loop { merge, .. } | Breakable::Switch { merge } => merge,
                        };
                        self.spv.emit(OP_BRANCH, &[merge]);
                        self.terminated = true;
                    }
                    return Ok(());
                }
                if let Some(e) = expr {
                    let target_ty = match &self.output {
                        OutputTarget::Single { ty, .. } => Some(ty.clone()),
                        _ => None,
                    };
                    let val = self.eval_expr_typed(e, target_ty.as_ref())?;
                    match self.output.clone() {
                        OutputTarget::Single { var_id, ty } => {
                            let c = self.coerce(val, &ty)?;
                            self.spv.emit(OP_STORE, &[var_id, c.id]);
                        }
                        OutputTarget::StructFields(fields) => {
                            for (idx, (_fname, var_opt, fty)) in fields.iter().enumerate() {
                                if let Some(var_id) = var_opt {
                                    let fspv = self.lower_type(fty, true)?;
                                    let id = self.spv.emit_res(OP_COMPOSITE_EXTRACT, fspv, &[val.id, idx as u32]);
                                    let out = self.coerce(Val { id, ty: fty.clone() }, &Self::io_type(fty))?;
                                    self.spv.emit(OP_STORE, &[*var_id, out.id]);
                                }
                            }
                        }
                        OutputTarget::None => {}
                    }
                }
                self.spv.emit(OP_RETURN, &[]);
                self.terminated = true;
            }
            Stmt::Block(inner) => {
                let saved = self.vars.clone();
                self.lower_stmts(inner)?;
                self.restore_outer_vars(saved);
            }
            Stmt::Multi(inner) => {
                self.lower_stmts(inner)?;
            }
            Stmt::If { cond, then_branch, else_branch } => {
                // Compile-time fold `if (is_function_constant_defined(X))` and `if (ATTR == GPU_FETCH_INT_TO_FLOAT_UNIT)`!
                if let Some(static_b) = self.try_const_eval_bool(cond) {
                    let branch = if static_b { then_branch } else { else_branch };
                    if !branch.is_empty() {
                        let saved = self.vars.clone();
                        self.lower_stmts(branch)?;
                        self.restore_outer_vars(saved);
                    }
                    return Ok(());
                }
                let cv = self.eval_expr_typed(cond, Some(&MslType::Bool))?;
                let cb = self.coerce(cv, &MslType::Bool)?;
                let then_lbl = self.spv.alloc_id();
                let merge_lbl = self.spv.alloc_id();
                let else_lbl = if else_branch.is_empty() { merge_lbl } else { self.spv.alloc_id() };

                self.spv.emit(OP_SELECTION_MERGE, &[merge_lbl, 0]);
                self.spv.emit(OP_BRANCH_CONDITIONAL, &[cb.id, then_lbl, else_lbl]);

                self.spv.label(then_lbl);
                self.terminated = false;
                let saved = self.vars.clone();
                self.lower_stmts(then_branch)?;
                self.restore_outer_vars(saved);
                if !self.terminated {
                    self.spv.emit(OP_BRANCH, &[merge_lbl]);
                }

                if !else_branch.is_empty() {
                    self.spv.label(else_lbl);
                    self.terminated = false;
                    let saved2 = self.vars.clone();
                    self.lower_stmts(else_branch)?;
                    self.restore_outer_vars(saved2);
                    if !self.terminated {
                        self.spv.emit(OP_BRANCH, &[merge_lbl]);
                    }
                }

                self.spv.label(merge_lbl);
                self.terminated = false;
            }
            Stmt::Switch { expr, cases } => {
                let sv = self.eval_expr_typed(expr, Some(&MslType::Int))?;
                let selector = self.coerce(sv, &MslType::Int)?;
                let merge_lbl = self.spv.alloc_id();
                let labels: Vec<u32> = cases.iter().map(|_| self.spv.alloc_id()).collect();
                let default = cases.iter().position(|(l, _)| l.contains(&None)).map_or(merge_lbl, |i| labels[i]);
                let mut ops = vec![selector.id, default];
                for ((values, _), &lbl) in cases.iter().zip(&labels) {
                    for v in values.iter().flatten() {
                        ops.extend([*v as i32 as u32, lbl]);
                    }
                }
                self.spv.emit(OP_SELECTION_MERGE, &[merge_lbl, 0]);
                self.spv.emit(OP_SWITCH, &ops);
                self.breakables.push(Breakable::Switch { merge: merge_lbl });
                for (n, (_, body)) in cases.iter().enumerate() {
                    self.spv.label(labels[n]);
                    self.terminated = false;
                    let saved = self.vars.clone();
                    self.lower_stmts(body)?;
                    self.restore_outer_vars(saved);
                    if !self.terminated {
                        // Falls through into the next case.
                        self.spv.emit(OP_BRANCH, &[labels.get(n + 1).copied().unwrap_or(merge_lbl)]);
                    }
                }
                self.breakables.pop();
                self.spv.label(merge_lbl);
                self.terminated = false;
            }
            Stmt::While { cond, body } => {
                let saved = self.vars.clone();
                self.lower_loop(None, Some(cond), None, body, false)?;
                self.restore_outer_vars(saved);
            }
            Stmt::DoWhile { body, cond } => {
                let saved = self.vars.clone();
                self.lower_loop(None, Some(cond), None, body, true)?;
                self.restore_outer_vars(saved);
            }
            Stmt::For { init, cond, step, body } => {
                let saved = self.vars.clone();
                self.lower_loop(init.as_deref(), cond.as_ref(), step.as_ref(), body, false)?;
                self.restore_outer_vars(saved);
            }
        }
        Ok(())
    }

    /// A structured loop: header (merge declaration), condition block, body, continue block
    /// (the step, or a `do`/`while` condition), merge.
    fn lower_loop(&mut self, init: Option<&Stmt>, cond: Option<&Expr>, step: Option<&Expr>, body: &[Stmt], test_after: bool) -> Result<(), String> {
        if let Some(i) = init {
            self.lower_stmt(i)?;
        }
        let (hdr, cond_lbl, body_lbl, cont_lbl, merge_lbl) =
            (self.spv.alloc_id(), self.spv.alloc_id(), self.spv.alloc_id(), self.spv.alloc_id(), self.spv.alloc_id());
        // A `return` inside an inlined function's loop leaves through the loop's merge; every
        // enclosing loop of that function then stops at its next test.
        let returned = self
            .inline_ret
            .clone()
            .filter(|_| body.iter().any(Self::stmt_contains_return))
            .map(|ctx| ctx.ret_flag_ptr);
        let test = |cg: &mut Self| -> Result<Option<u32>, String> {
            let bty = cg.spv.ty_bool();
            let c = match cond {
                Some(c) => {
                    let v = cg.eval_expr_typed(c, Some(&MslType::Bool))?;
                    Some(cg.coerce(v, &MslType::Bool)?.id)
                }
                None => None,
            };
            let not_returned = returned.map(|flag| {
                let r = cg.spv.emit_res(OP_LOAD, bty, &[flag]);
                cg.spv.emit_res(OP_LOGICAL_NOT, bty, &[r])
            });
            Ok(match (c, not_returned) {
                (Some(c), Some(n)) => Some(cg.spv.emit_res(OP_LOGICAL_AND, bty, &[c, n])),
                (c, n) => c.or(n),
            })
        };
        self.spv.emit(OP_BRANCH, &[hdr]);
        self.spv.label(hdr);
        self.spv.emit(OP_LOOP_MERGE, &[merge_lbl, cont_lbl, 0]);
        if test_after {
            self.spv.emit(OP_BRANCH, &[body_lbl]);
        } else {
            self.spv.emit(OP_BRANCH, &[cond_lbl]);
            self.spv.label(cond_lbl);
            match test(self)? {
                Some(c) => self.spv.emit(OP_BRANCH_CONDITIONAL, &[c, body_lbl, merge_lbl]),
                None => self.spv.emit(OP_BRANCH, &[body_lbl]),
            }
        }
        self.spv.label(body_lbl);
        self.terminated = false;
        self.breakables.push(Breakable::Loop { merge: merge_lbl, cont: cont_lbl });
        let saved = self.vars.clone();
        self.lower_stmts(body)?;
        self.restore_outer_vars(saved);
        self.breakables.pop();
        if !self.terminated {
            self.spv.emit(OP_BRANCH, &[cont_lbl]);
        }
        self.spv.label(cont_lbl);
        self.terminated = false;
        if let Some(s) = step {
            self.eval_expr_typed(s, None)?;
        }
        if test_after {
            match test(self)? {
                Some(c) => self.spv.emit(OP_BRANCH_CONDITIONAL, &[c, hdr, merge_lbl]),
                None => self.spv.emit(OP_BRANCH, &[hdr]),
            }
        } else {
            self.spv.emit(OP_BRANCH, &[hdr]);
        }
        self.spv.label(merge_lbl);
        self.terminated = false;
        Ok(())
    }

    /// Restore outer scope variables while preserving any ClassInstance pointer/sampler updates made inside a block.
    fn restore_outer_vars(&mut self, mut saved: HashMap<String, VarBinding>) {
        for (k, v) in saved.iter_mut() {
            if matches!(v, VarBinding::ClassInstance { .. }) {
                if let Some(updated) = self.vars.get(k) {
                    *v = updated.clone();
                }
            }
        }
        self.vars = saved;
    }

    fn try_const_eval_int(&self, expr: &Expr) -> Option<i64> {
        match expr {
            Expr::IntLit(n, _) => Some(*n),
            Expr::Ident(name) => {
                if !self.vars.contains_key(name) {
                    if let Some(&v) = self.unit.enum_consts.get(name) {
                        return Some(v);
                    }
                }
                if let Some(&(fc_idx, _)) = self.unit.func_consts.get(name) {
                    return Some(self.func_const_vals.get(&fc_idx).copied().unwrap_or(0) as i64);
                }
                None
            }
            _ => None,
        }
    }

    fn try_const_eval_bool(&self, expr: &Expr) -> Option<bool> {
        match expr {
            Expr::BoolLit(b) => Some(*b),
            Expr::Call(name, args) if name == "is_function_constant_defined" => {
                if let Some(Expr::Ident(fc)) = args.first() {
                    return Some(self.is_fc_defined(fc));
                }
                Some(false)
            }
            Expr::Binary(BinOp::Eq, a, b) => {
                Some(self.try_const_eval_int(a)? == self.try_const_eval_int(b)?)
            }
            Expr::Binary(BinOp::Ne, a, b) => {
                Some(self.try_const_eval_int(a)? != self.try_const_eval_int(b)?)
            }
            _ => None,
        }
    }

    /// Resolve an lvalue expression into `(ptr_id, pointee_ty, storage_class, is_bool_stored_as_i32)`.
    fn eval_lvalue(&mut self, expr: &Expr) -> Result<(u32, MslType, u32, bool), String> {
        match expr {
            Expr::AddrOf(inner) => self.eval_lvalue(inner),
            Expr::Ident(name) => match self.vars.get(name).cloned() {
                Some(VarBinding::Local { ptr, ty, sc }) => Ok((ptr, ty, sc, false)),
                Some(VarBinding::SsboSingle { var_id, ty, direct_block }) => {
                    if direct_block {
                        return Ok((var_id, ty, SC_STORAGE_BUFFER, false));
                    }
                    let inner_spv = self.lower_type(&ty, true)?;
                    let ptr_ty = self.spv.ty_ptr(SC_STORAGE_BUFFER, inner_spv);
                    let zero = self.spv.const_i32(0);
                    let ptr = self.spv.emit_res(OP_ACCESS_CHAIN, ptr_ty, &[var_id, zero]);
                    Ok((ptr, ty, SC_STORAGE_BUFFER, false))
                }
                Some(VarBinding::SsboArray { var_id, elem_ty }) => {
                    // Dereferencing pointer directly (`ptr->field`) accesses element 0!
                    let elem_spv = self.lower_type(&elem_ty, true)?;
                    let ptr_ty = self.spv.ty_ptr(SC_STORAGE_BUFFER, elem_spv);
                    let zero = self.spv.const_i32(0);
                    let ptr = self.spv.emit_res(OP_ACCESS_CHAIN, ptr_ty, &[var_id, zero, zero]);
                    Ok((ptr, elem_ty, SC_STORAGE_BUFFER, false))
                }
                _ => Err(format!("`{name}` is not assignable")),
            },
            Expr::Index(base, idx_expr) => {
                let idx_v = self.eval_expr_typed(idx_expr, Some(&MslType::Int))?;
                let idx = if matches!(idx_v.ty, MslType::Int | MslType::Uint) {
                    idx_v.id
                } else {
                    self.coerce(idx_v, &MslType::Int)?.id
                };
                if let Expr::Ident(name) = base.as_ref() {
                    if let Some(VarBinding::SsboArray { var_id, elem_ty }) = self.vars.get(name).cloned() {
                        let elem_spv = self.lower_type(&elem_ty, true)?;
                        let ptr_ty = self.spv.ty_ptr(SC_STORAGE_BUFFER, elem_spv);
                        let zero = self.spv.const_i32(0);
                        let ptr = self.spv.emit_res(OP_ACCESS_CHAIN, ptr_ty, &[var_id, zero, idx]);
                        return Ok((ptr, elem_ty, SC_STORAGE_BUFFER, false));
                    }
                }
                if let Expr::Member(obj, field) = base.as_ref() {
                    if let Expr::Ident(iname) = obj.as_ref() {
                        if let Some(VarBinding::ClassInstance { fields, .. }) = self.vars.get(iname).cloned() {
                            if let Some(VarBinding::SsboArray { var_id, elem_ty }) = fields.get(field) {
                                let elem_spv = self.lower_type(elem_ty, true)?;
                                let ptr_ty = self.spv.ty_ptr(SC_STORAGE_BUFFER, elem_spv);
                                let zero = self.spv.const_i32(0);
                                let ptr = self.spv.emit_res(OP_ACCESS_CHAIN, ptr_ty, &[*var_id, zero, idx]);
                                return Ok((ptr, elem_ty.clone(), SC_STORAGE_BUFFER, false));
                            }
                        }
                    }
                }
                let (bptr, bty, sc, _) = self.eval_lvalue(base)?;
                let is_ssbo = sc == SC_STORAGE_BUFFER;
                let elem_ty = match bty {
                    MslType::Array(inner, _) => (*inner).clone(),
                    MslType::Vec(sk, _) => scalar_to_type(sk),
                    MslType::Mat(_, rows) => MslType::Vec(ScalarKind::Float, rows),
                    MslType::Mem(m) if m.n > 1 => MslType::Mem(m.component()),
                    other => return Err(format!("cannot index type {other:?}")),
                };
                let elem_spv = self.lower_type(&elem_ty, is_ssbo)?;
                let ptr_ty = self.spv.ty_ptr(sc, elem_spv);
                let ptr = self.spv.emit_res(OP_ACCESS_CHAIN, ptr_ty, &[bptr, idx]);
                Ok((ptr, elem_ty, sc, false))
            }
            Expr::Member(base, field) => {
                // ClassInstance member lookup (`vertex_shader_instance.pos` / Tint module-vars `v_53.tint_member_13`)
                if let Expr::Ident(iname) = base.as_ref() {
                    if let Some(VarBinding::ClassInstance { fields, .. }) = self.vars.get(iname).cloned() {
                        if let Some(fb) = fields.get(field) {
                            return match fb {
                                VarBinding::Local { ptr, ty, sc } => Ok((*ptr, ty.clone(), *sc, false)),
                                VarBinding::SsboSingle { var_id, ty, direct_block } => {
                                    if *direct_block {
                                        return Ok((*var_id, ty.clone(), SC_STORAGE_BUFFER, false));
                                    }
                                    let inner_spv = self.lower_type(ty, true)?;
                                    let ptr_ty = self.spv.ty_ptr(SC_STORAGE_BUFFER, inner_spv);
                                    let zero = self.spv.const_i32(0);
                                    let ptr = self.spv.emit_res(OP_ACCESS_CHAIN, ptr_ty, &[*var_id, zero]);
                                    Ok((ptr, ty.clone(), SC_STORAGE_BUFFER, false))
                                }
                                VarBinding::SsboArray { var_id, elem_ty } => {
                                    let elem_spv = self.lower_type(elem_ty, true)?;
                                    let ptr_ty = self.spv.ty_ptr(SC_STORAGE_BUFFER, elem_spv);
                                    let zero = self.spv.const_i32(0);
                                    let ptr = self.spv.emit_res(OP_ACCESS_CHAIN, ptr_ty, &[*var_id, zero, zero]);
                                    Ok((ptr, elem_ty.clone(), SC_STORAGE_BUFFER, false))
                                }
                                _ => Err(format!("class field `{iname}.{field}` is not an addressable lvalue")),
                            };
                        }
                    }
                }
                let (bptr, bty, sc, _) = self.eval_lvalue(base)?;
                let is_ssbo = sc == SC_STORAGE_BUFFER;
                match bty {
                    MslType::Struct(sname) => {
                        let sdef = self.unit.structs.get(&sname).cloned().ok_or_else(|| format!("unknown struct {sname}"))?;
                        let (fidx, fdef) = sdef
                            .fields
                            .iter()
                            .enumerate()
                            .find(|(_, f)| &f.name == field)
                            .ok_or_else(|| format!("struct `{sname}` has no field `{field}`"))?;
                        let fspv = if is_ssbo {
                            if let Some(&(_, r_idx, rarr_spv)) = self.ssbo_runtime_block_structs.get(&sname) {
                                if fidx == r_idx && rarr_spv != 0 {
                                    rarr_spv
                                } else {
                                    self.lower_type(&fdef.ty, true)?
                                }
                            } else {
                                self.lower_type(&fdef.ty, true)?
                            }
                        } else {
                            self.lower_type(&fdef.ty, true)?
                        };
                        let ptr_ty = self.spv.ty_ptr(sc, fspv);
                        let cidx = self.spv.const_i32(fidx as i32);
                        let ptr = self.spv.emit_res(OP_ACCESS_CHAIN, ptr_ty, &[bptr, cidx]);
                        Ok((ptr, fdef.ty.clone(), sc, false))
                    }
                    MslType::Vec(..) | MslType::Mem(MemTy { n: 2.., .. }) if field.len() == 1 => {
                        let c = swizzle_index(field.as_bytes()[0])
                            .ok_or_else(|| format!("invalid swizzle `{field}`"))?;
                        let sty = match bty {
                            MslType::Vec(sk, _) => scalar_to_type(sk),
                            MslType::Mem(m) => MslType::Mem(m.component()),
                            _ => unreachable!(),
                        };
                        let sspv = self.lower_type(&sty, is_ssbo)?;
                        let ptr_ty = self.spv.ty_ptr(sc, sspv);
                        let cidx = self.spv.const_i32(c as i32);
                        let ptr = self.spv.emit_res(OP_ACCESS_CHAIN, ptr_ty, &[bptr, cidx]);
                        Ok((ptr, sty, sc, false))
                    }
                    _ => Err(format!("cannot take lvalue member `.{field}` on {bty:?}")),
                }
            }
            _ => Err("expression is not an lvalue".into()),
        }
    }

    fn unwrap_rhs_ident(expr: &Expr) -> Option<&str> {
        match expr {
            Expr::Ident(s) => Some(s.as_str()),
            Expr::AddrOf(inner) | Expr::Cast(_, inner) | Expr::AsType(_, inner) => {
                Self::unwrap_rhs_ident(inner)
            }
            _ => None,
        }
    }

    fn try_special_class_assign(&mut self, lhs: &Expr, rhs: &Expr) -> Result<Option<Val>, String> {
        // 1. `inst.global_uniforms = uniforms;` or `inst.drw_matrix_buf = const_cast<...>(drw_matrix_buf);`
        if let Expr::Member(base, field) = lhs {
            if let Expr::Ident(iname) = base.as_ref() {
                let is_class = matches!(self.vars.get(iname), Some(VarBinding::ClassInstance { .. }));
                if is_class {
                    if let Some(rname) = Self::unwrap_rhs_ident(rhs) {
                        if let Some(
                            rb @ (VarBinding::SsboSingle { .. }
                            | VarBinding::SsboArray { .. }
                            | VarBinding::Texture { .. }
                            | VarBinding::Sampler { .. }),
                        ) = self.vars.get(rname).cloned()
                        {
                            if let Some(VarBinding::ClassInstance { fields, .. }) = self.vars.get_mut(iname) {
                                fields.insert(field.clone(), rb);
                                return Ok(Some(Val { id: self.spv.const_i32(0), ty: MslType::Int }));
                            }
                        }
                    }
                }
            }
            // 2. `inst.glyph.texture = &glyph;` or `inst.glyph.samp = &glyph_sampler;`
            if let Expr::Member(inst_expr, wrapper_field) = base.as_ref() {
                if let Expr::Ident(iname) = inst_expr.as_ref() {
                    if matches!(self.vars.get(iname), Some(VarBinding::ClassInstance { .. })) {
                        if let Some(rname) = Self::unwrap_rhs_ident(rhs) {
                            let rbind = self.vars.get(rname).cloned();
                            if let Some(VarBinding::ClassInstance { fields, .. }) = self.vars.get_mut(iname) {
                                if let Some(VarBinding::SamplerWrapper { tex_var, samp_var }) =
                                    fields.get_mut(wrapper_field)
                                {
                                    if field == "texture" {
                                        if let Some(VarBinding::Texture { var_id, .. }) = rbind {
                                            *tex_var = Some(var_id);
                                            return Ok(Some(Val { id: self.spv.const_i32(0), ty: MslType::Int }));
                                        }
                                    } else if field == "samp" || field == "sampler" {
                                        if let Some(VarBinding::Sampler { var_id }) = rbind {
                                            *samp_var = Some(var_id);
                                            return Ok(Some(Val { id: self.spv.const_i32(0), ty: MslType::Int }));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(None)
    }

    fn assign_lvalue(&mut self, lhs: &Expr, rhs: Val) -> Result<Val, String> {
        // Multi-component vector swizzle store (`fragColor.rgb = ...`, `masks.zx = ...`)
        if let Expr::Member(base, field) = lhs {
            if field.len() > 1 {
                let vector = self.eval_lvalue(base).ok().and_then(|(ptr, ty, sc, _)| match ty.value() {
                    MslType::Vec(sk, n) => Some((ptr, ty, sc, sk, n)),
                    _ => None,
                });
                if let Some((bptr, stored, sc, sk, n)) = vector {
                    let indices: Option<Vec<u32>> = field.bytes().map(swizzle_index).collect();
                    if let Some(idxs) = indices {
                        let target_vty = MslType::Vec(sk, idxs.len() as u32);
                        let r = self.coerce(rhs, &target_vty)?;
                        let vec_spv = self.lower_type(&MslType::Vec(sk, n), sc == SC_STORAGE_BUFFER)?;
                        let scalar_spv = self.lower_type(&scalar_to_type(sk), sc == SC_STORAGE_BUFFER)?;
                        let mut cur = self.load_lvalue(bptr, stored.clone(), sc)?.id;
                        for (i, &dst_comp) in idxs.iter().enumerate() {
                            let comp = self.spv.emit_res(OP_COMPOSITE_EXTRACT, scalar_spv, &[r.id, i as u32]);
                            cur = self.spv.emit_res(OP_COMPOSITE_INSERT, vec_spv, &[comp, cur, dst_comp]);
                        }
                        let new = self.coerce(Val { id: cur, ty: MslType::Vec(sk, n) }, &stored)?;
                        self.spv.emit(OP_STORE, &[bptr, new.id]);
                        return Ok(r);
                    }
                }
            }
        }
        let (ptr, l_ty, _sc, _) = self.eval_lvalue(lhs)?;
        let value = self.coerce(rhs, &l_ty.value())?;
        let stored = self.coerce(value.clone(), &l_ty)?;
        self.spv.emit(OP_STORE, &[ptr, stored.id]);
        Ok(value)
    }

    fn load_lvalue(&mut self, ptr: u32, ty: MslType, sc: u32) -> Result<Val, String> {
        let spv_ty = self.lower_type(&ty, sc == SC_STORAGE_BUFFER)?;
        let id = self.spv.emit_res(OP_LOAD, spv_ty, &[ptr]);
        let value = ty.value();
        self.coerce(Val { id, ty }, &value)
    }

    fn eval_expr_typed(&mut self, expr: &Expr, hint: Option<&MslType>) -> Result<Val, String> {
        let hint = hint.map(MslType::value);
        let hint = hint.as_ref();
        match expr {
            Expr::BoolLit(b) => Ok(Val { id: self.spv.const_bool(*b), ty: MslType::Bool }),
            Expr::IntLit(v, unsigned) => {
                if matches!(hint, Some(MslType::Float)) {
                    Ok(Val { id: self.spv.const_f32(*v as f32), ty: MslType::Float })
                } else if *unsigned || matches!(hint, Some(MslType::Uint)) {
                    Ok(Val { id: self.spv.const_u32(*v as u32), ty: MslType::Uint })
                } else {
                    Ok(Val { id: self.spv.const_i32(*v as i32), ty: MslType::Int })
                }
            }
            Expr::FloatLit(f) => Ok(Val { id: self.spv.const_f32(*f), ty: MslType::Float }),
            Expr::AddrOf(inner) => self.eval_expr_typed(inner, hint),
            Expr::AsType(target_ty, inner) => {
                let v = self.eval_expr_typed(inner, None)?;
                if &v.ty == target_ty {
                    return Ok(v);
                }
                let spv_ty = self.lower_type(target_ty, false)?;
                let id = self.spv.emit_res(OP_BITCAST, spv_ty, &[v.id]);
                Ok(Val { id, ty: target_ty.clone() })
            }
            Expr::Ident(name) => {
                if let Some(binding) = self.vars.get(name).cloned() {
                    return match binding {
                        VarBinding::Value(v) => Ok(v),
                        VarBinding::Local { ptr, ty, sc } => self.load_lvalue(ptr, ty, sc),
                        VarBinding::SsboSingle { var_id, ty, direct_block } => {
                            let spv_ty = self.lower_type(&ty, true)?;
                            let ptr = if direct_block {
                                var_id
                            } else {
                                let ptr_ty = self.spv.ty_ptr(SC_STORAGE_BUFFER, spv_ty);
                                let zero = self.spv.const_i32(0);
                                self.spv.emit_res(OP_ACCESS_CHAIN, ptr_ty, &[var_id, zero])
                            };
                            let id = self.spv.emit_res(OP_LOAD, spv_ty, &[ptr]);
                            Ok(Val { id, ty })
                        }
                        VarBinding::SsboArray { var_id, elem_ty } => {
                            let spv_ty = self.lower_type(&elem_ty, true)?;
                            let ptr_ty = self.spv.ty_ptr(SC_STORAGE_BUFFER, spv_ty);
                            let zero = self.spv.const_i32(0);
                            let ptr = self.spv.emit_res(OP_ACCESS_CHAIN, ptr_ty, &[var_id, zero, zero]);
                            let id = self.spv.emit_res(OP_LOAD, spv_ty, &[ptr]);
                            Ok(Val { id, ty: elem_ty })
                        }
                        _ => Err(format!("cannot evaluate identifier `{name}` as value")),
                    };
                }
                if let Some(&ev) = self.unit.enum_consts.get(name) {
                    return Ok(Val { id: self.spv.const_i32(ev as i32), ty: MslType::Int });
                }
                if let Some(fc) = self.eval_func_const(name) {
                    return Ok(fc);
                }
                Err(format!("undefined identifier `{name}`"))
            }
            Expr::StructInit(sname, entries) => {
                let resolved_name = if sname.is_empty() {
                    match hint {
                        Some(MslType::Struct(n)) => n.clone(),
                        _ => return Err("anonymous designated initializer without struct type".into()),
                    }
                } else {
                    sname.clone()
                };
                let sdef = self
                    .unit
                    .structs
                    .get(&resolved_name)
                    .cloned()
                    .ok_or_else(|| format!("unknown struct `{resolved_name}`"))?;
                let mut by_idx: Vec<Option<&Expr>> = vec![None; sdef.fields.len()];
                for (i, (opt_fname, e)) in entries.iter().enumerate() {
                    if let Some(fname) = opt_fname {
                        if let Some(pos) = sdef.fields.iter().position(|f| &f.name == fname) {
                            by_idx[pos] = Some(e);
                        }
                    } else if i < by_idx.len() {
                        by_idx[i] = Some(e);
                    }
                }
                let mut vals = Vec::with_capacity(sdef.fields.len());
                for (i, f) in sdef.fields.iter().enumerate() {
                    if let Some(e) = by_idx[i] {
                        let v = self.eval_expr_typed(e, Some(&f.ty))?;
                        vals.push(self.coerce(v, &f.ty)?.id);
                    } else {
                        vals.push(self.zero_val(&f.ty)?.id);
                    }
                }
                let target = MslType::Struct(resolved_name);
                let sty = self.lower_type(&target, false)?;
                let id = self.spv.emit_res(OP_COMPOSITE_CONSTRUCT, sty, &vals);
                Ok(Val { id, ty: target })
            }
            Expr::InitList(elems) => {
                let target = hint.cloned().ok_or("initializer list without known type")?;
                match &target {
                    MslType::Array(inner, len) => {
                        let mut vals = Vec::with_capacity(*len as usize);
                        for e in elems {
                            let v = self.eval_expr_typed(e, Some(inner))?;
                            vals.push(self.coerce(v, inner)?.id);
                        }
                        while vals.len() < (*len as usize) {
                            vals.push(self.zero_val(inner)?.id);
                        }
                        let aty = self.lower_type(&target, false)?;
                        let id = self.spv.emit_res(OP_COMPOSITE_CONSTRUCT, aty, &vals);
                        Ok(Val { id, ty: target })
                    }
                    MslType::Struct(sname) => {
                        let sdef = self.unit.structs.get(sname).cloned().ok_or_else(|| format!("unknown struct {sname}"))?;
                        let mut vals = Vec::with_capacity(sdef.fields.len());
                        for (i, f) in sdef.fields.iter().enumerate() {
                            if let Some(e) = elems.get(i) {
                                let v = self.eval_expr_typed(e, Some(&f.ty))?;
                                vals.push(self.coerce(v, &f.ty)?.id);
                            } else {
                                vals.push(self.zero_val(&f.ty)?.id);
                            }
                        }
                        let sty = self.lower_type(&target, false)?;
                        let id = self.spv.emit_res(OP_COMPOSITE_CONSTRUCT, sty, &vals);
                        Ok(Val { id, ty: target })
                    }
                    MslType::Vec(sk, n) => self.construct_vec(*sk, *n, elems),
                    _ => {
                        if let Some(first) = elems.first() {
                            let v = self.eval_expr_typed(first, Some(&target))?;
                            self.coerce(v, &target)
                        } else {
                            self.zero_val(&target)
                        }
                    }
                }
            }
            Expr::Cast(ty, inner) => {
                let v = self.eval_expr_typed(inner, Some(ty))?;
                self.coerce(v, ty)
            }
            Expr::Unary(op, inner) => {
                let v = self.eval_expr_typed(inner, hint)?;
                let spv_ty = self.lower_type(&v.ty, false)?;
                let id = match op {
                    UnOp::Neg => {
                        if let MslType::Mat(cols, rows) = v.ty {
                            let col_spv = self.lower_type(&MslType::Vec(ScalarKind::Float, rows), false)?;
                            let mut out_cols = Vec::with_capacity(cols as usize);
                            for i in 0..cols {
                                let c = self.spv.emit_res(OP_COMPOSITE_EXTRACT, col_spv, &[v.id, i]);
                                out_cols.push(self.spv.emit_res(OP_FNEGATE, col_spv, &[c]));
                            }
                            let mid = self.spv.emit_res(OP_COMPOSITE_CONSTRUCT, spv_ty, &out_cols);
                            return Ok(Val { id: mid, ty: v.ty });
                        }
                        if matches!(v.ty, MslType::Bool) {
                            let iv = self.coerce(v, &MslType::Int)?;
                            let ity = self.spv.ty_int(32, true);
                            let nid = self.spv.emit_res(OP_SNEGATE, ity, &[iv.id]);
                            return Ok(Val { id: nid, ty: MslType::Int });
                        }
                        let opcode = if is_float_type(&v.ty) { OP_FNEGATE } else { OP_SNEGATE };
                        self.spv.emit_res(opcode, spv_ty, &[v.id])
                    }
                    UnOp::Not => {
                        if let MslType::Vec(_, n) = v.ty {
                            let bvec_ty = MslType::Vec(ScalarKind::Bool, n);
                            let bv = self.coerce(v, &bvec_ty)?;
                            let spv_bv = self.lower_type(&bvec_ty, false)?;
                            let nid = self.spv.emit_res(OP_LOGICAL_NOT, spv_bv, &[bv.id]);
                            return Ok(Val { id: nid, ty: bvec_ty });
                        }
                        let b = self.coerce(v, &MslType::Bool)?;
                        let bty = self.spv.ty_bool();
                        let nid = self.spv.emit_res(OP_LOGICAL_NOT, bty, &[b.id]);
                        return Ok(Val { id: nid, ty: MslType::Bool });
                    }
                    UnOp::BitNot => {
                        let iv = if is_int_type(&v.ty) { v } else { self.coerce(v, &MslType::Uint)? };
                        let ispv = self.lower_type(&iv.ty, false)?;
                        let nid = self.spv.emit_res(OP_NOT, ispv, &[iv.id]);
                        return Ok(Val { id: nid, ty: iv.ty });
                    }
                };
                Ok(Val { id, ty: v.ty })
            }
            Expr::Binary(op, lhs, rhs) => self.eval_binary(op, lhs, rhs),
            Expr::Ternary(cond, t, f) => {
                let cv = self.eval_expr_typed(cond, Some(&MslType::Bool))?;
                let cb = self.coerce(cv, &MslType::Bool)?;
                let tv = self.eval_expr_typed(t, hint)?;
                let fv = self.eval_expr_typed(f, Some(&tv.ty))?;
                let (tv, fv) = self.unify_pair(tv, fv)?;
                self.emit_select_val(cb, tv, fv)
            }
            Expr::Index(base, idx_expr) => {
                if let Ok((ptr, ety, sc, _)) = self.eval_lvalue(expr) {
                    return self.load_lvalue(ptr, ety, sc);
                }
                let bv = self.eval_expr_typed(base, None)?;
                let idx_const = match idx_expr.as_ref() {
                    Expr::IntLit(n, _) => Some(*n as u32),
                    _ => None,
                };
                if let Some(c) = idx_const {
                    let ety = match &bv.ty {
                        MslType::Vec(sk, _) => scalar_to_type(*sk),
                        MslType::Mat(_, r) => MslType::Vec(ScalarKind::Float, *r),
                        MslType::Array(inner, _) => (**inner).clone(),
                        _ => return Err(format!("cannot index {:?}", bv.ty)),
                    };
                    let espv = self.lower_type(&ety, false)?;
                    let id = self.spv.emit_res(OP_COMPOSITE_EXTRACT, espv, &[bv.id, c]);
                    return Ok(Val { id, ty: ety });
                }
                let bspv = self.lower_type(&bv.ty, false)?;
                let tmp = self.spv.local_var(bspv);
                self.spv.emit(OP_STORE, &[tmp, bv.id]);
                let iv = self.eval_expr_typed(idx_expr, Some(&MslType::Int))?;
                let ety = match &bv.ty {
                    MslType::Vec(sk, _) => scalar_to_type(*sk),
                    MslType::Mat(_, r) => MslType::Vec(ScalarKind::Float, *r),
                    MslType::Array(inner, _) => (**inner).clone(),
                    _ => return Err(format!("cannot dynamically index {:?}", bv.ty)),
                };
                let espv = self.lower_type(&ety, false)?;
                let pty = self.spv.ty_ptr(SC_FUNCTION, espv);
                let ptr = self.spv.emit_res(OP_ACCESS_CHAIN, pty, &[tmp, iv.id]);
                self.load_lvalue(ptr, ety, SC_FUNCTION)
            }
            Expr::Member(base, field) => {
                if let Ok((ptr, fty, sc, _)) = self.eval_lvalue(expr) {
                    return self.load_lvalue(ptr, fty, sc);
                }
                let bv = self.eval_expr_typed(base, None)?;
                match &bv.ty {
                    MslType::Struct(sname) => {
                        let sdef = self.unit.structs.get(sname).cloned().ok_or_else(|| format!("unknown struct {sname}"))?;
                        let (fidx, fdef) = sdef
                            .fields
                            .iter()
                            .enumerate()
                            .find(|(_, f)| &f.name == field)
                            .ok_or_else(|| format!("struct `{sname}` has no field `{field}`"))?;
                        let fspv = self.lower_type(&fdef.ty, true)?;
                        let id = self.spv.emit_res(OP_COMPOSITE_EXTRACT, fspv, &[bv.id, fidx as u32]);
                        self.coerce(Val { id, ty: fdef.ty.clone() }, &fdef.ty.value())
                    }
                    MslType::Vec(sk, _) => {
                        let idxs: Vec<u32> = field
                            .bytes()
                            .map(|b| swizzle_index(b).ok_or_else(|| format!("invalid swizzle `{field}`")))
                            .collect::<Result<_, _>>()?;
                        if idxs.len() == 1 {
                            let sty = scalar_to_type(*sk);
                            let sspv = self.lower_type(&sty, false)?;
                            let id = self.spv.emit_res(OP_COMPOSITE_EXTRACT, sspv, &[bv.id, idxs[0]]);
                            Ok(Val { id, ty: sty })
                        } else {
                            let vty = MslType::Vec(*sk, idxs.len() as u32);
                            let vspv = self.lower_type(&vty, false)?;
                            let mut ops = vec![bv.id, bv.id];
                            ops.extend_from_slice(&idxs);
                            let id = self.spv.emit_res(OP_VECTOR_SHUFFLE, vspv, &ops);
                            Ok(Val { id, ty: vty })
                        }
                    }
                    other => Err(format!("cannot access `.{field}` on {other:?}")),
                }
            }
            Expr::Call(name, args) => self.eval_call(name, args),
            Expr::MethodCall(recv, method, args) => self.eval_method_call(recv, method, args),
            Expr::Comma(items) => {
                let mut last = Val { id: self.spv.const_i32(0), ty: MslType::Int };
                for (idx, it) in items.iter().enumerate() {
                    let h = if idx + 1 == items.len() { hint } else { None };
                    last = self.eval_expr_typed(it, h)?;
                }
                Ok(last)
            }
        }
    }

    fn eval_binary(&mut self, op: &BinOp, lhs: &Expr, rhs: &Expr) -> Result<Val, String> {
        match op {
            BinOp::Assign => {
                if let Some(v) = self.try_special_class_assign(lhs, rhs)? {
                    return Ok(v);
                }
                let l_ty = self.eval_lvalue(lhs).map(|t| t.1.value()).unwrap_or(MslType::Float);
                let rv = self.eval_expr_typed(rhs, Some(&l_ty))?;
                return self.assign_lvalue(lhs, rv);
            }
            BinOp::AddAssign
            | BinOp::SubAssign
            | BinOp::MulAssign
            | BinOp::DivAssign
            | BinOp::ModAssign
            | BinOp::BitOrAssign
            | BinOp::BitAndAssign
            | BinOp::BitXorAssign
            | BinOp::ShlAssign
            | BinOp::ShrAssign => {
                let inner_op = match op {
                    BinOp::AddAssign => BinOp::Add,
                    BinOp::SubAssign => BinOp::Sub,
                    BinOp::MulAssign => BinOp::Mul,
                    BinOp::DivAssign => BinOp::Div,
                    BinOp::ModAssign => BinOp::Mod,
                    BinOp::BitOrAssign => BinOp::BitOr,
                    BinOp::BitAndAssign => BinOp::BitAnd,
                    BinOp::BitXorAssign => BinOp::BitXor,
                    BinOp::ShlAssign => BinOp::Shl,
                    _ => BinOp::Shr,
                };
                let val = self.eval_binary(&inner_op, lhs, rhs)?;
                return self.assign_lvalue(lhs, val);
            }
            _ => {}
        }

        let lv = self.eval_expr_typed(lhs, None)?;
        let rv = self.eval_expr_typed(rhs, Some(&lv.ty))?;

        if matches!(op, BinOp::Mul) {
            match (&lv.ty, &rv.ty) {
                (MslType::Mat(c, r), MslType::Vec(ScalarKind::Float, n)) if c == n => {
                    let out_ty = MslType::Vec(ScalarKind::Float, *r);
                    let out_spv = self.lower_type(&out_ty, false)?;
                    let id = self.spv.emit_res(OP_MATRIX_TIMES_VECTOR, out_spv, &[lv.id, rv.id]);
                    return Ok(Val { id, ty: out_ty });
                }
                (MslType::Vec(ScalarKind::Float, n), MslType::Mat(c, r)) if r == n => {
                    let out_ty = MslType::Vec(ScalarKind::Float, *c);
                    let out_spv = self.lower_type(&out_ty, false)?;
                    let id = self.spv.emit_res(OP_VECTOR_TIMES_MATRIX, out_spv, &[lv.id, rv.id]);
                    return Ok(Val { id, ty: out_ty });
                }
                (MslType::Mat(c1, r1), MslType::Mat(c2, r2)) if c1 == r2 => {
                    let out_ty = MslType::Mat(*c2, *r1);
                    let out_spv = self.lower_type(&out_ty, false)?;
                    let id = self.spv.emit_res(OP_MATRIX_TIMES_MATRIX, out_spv, &[lv.id, rv.id]);
                    return Ok(Val { id, ty: out_ty });
                }
                (MslType::Mat(c, r), t) if is_scalar(t) => {
                    let out_ty = MslType::Mat(*c, *r);
                    let out_spv = self.lower_type(&out_ty, false)?;
                    let s = self.coerce(rv, &MslType::Float)?;
                    let id = self.spv.emit_res(OP_MATRIX_TIMES_SCALAR, out_spv, &[lv.id, s.id]);
                    return Ok(Val { id, ty: out_ty });
                }
                (t, MslType::Mat(c, r)) if is_scalar(t) => {
                    let out_ty = MslType::Mat(*c, *r);
                    let out_spv = self.lower_type(&out_ty, false)?;
                    let s = self.coerce(lv, &MslType::Float)?;
                    let id = self.spv.emit_res(OP_MATRIX_TIMES_SCALAR, out_spv, &[rv.id, s.id]);
                    return Ok(Val { id, ty: out_ty });
                }
                _ => {}
            }
        }

        if matches!(op, BinOp::And | BinOp::Or) {
            let lb = self.coerce(lv, &MslType::Bool)?;
            let rb = self.coerce(rv, &MslType::Bool)?;
            let bty = self.spv.ty_bool();
            let opcode = if matches!(op, BinOp::And) { OP_LOGICAL_AND } else { OP_LOGICAL_OR };
            let id = self.spv.emit_res(opcode, bty, &[lb.id, rb.id]);
            return Ok(Val { id, ty: MslType::Bool });
        }

        let (mut lv, mut rv) = self.unify_pair(lv, rv)?;

        // Matrix + Matrix / Matrix - Matrix must be emitted column-wise in SPIR-V!
        if let (MslType::Mat(c, r), BinOp::Add | BinOp::Sub) = (&lv.ty, op) {
            let (c, r) = (*c, *r);
            let col_spv = self.lower_type(&MslType::Vec(ScalarKind::Float, r), false)?;
            let opc = if matches!(op, BinOp::Add) { OP_FADD } else { OP_FSUB };
            let mut cols = Vec::with_capacity(c as usize);
            for i in 0..c {
                let lc = self.spv.emit_res(OP_COMPOSITE_EXTRACT, col_spv, &[lv.id, i]);
                let rc = self.spv.emit_res(OP_COMPOSITE_EXTRACT, col_spv, &[rv.id, i]);
                cols.push(self.spv.emit_res(opc, col_spv, &[lc, rc]));
            }
            let mspv = self.lower_type(&lv.ty, false)?;
            let id = self.spv.emit_res(OP_COMPOSITE_CONSTRUCT, mspv, &cols);
            return Ok(Val { id, ty: lv.ty });
        }

        // Promote Bool/Float operands to Int/Uint for integer/bitwise ops
        if matches!(op, BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr) {
            if !is_int_type(&lv.ty) {
                let target = match lv.ty {
                    MslType::Vec(_, n) => MslType::Vec(ScalarKind::Uint, n),
                    _ => MslType::Uint,
                };
                lv = self.coerce(lv, &target)?;
                rv = self.coerce(rv, &target)?;
            }
        } else if matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge) {
            if matches!(lv.ty, MslType::Bool | MslType::Vec(ScalarKind::Bool, _)) {
                let target = match lv.ty {
                    MslType::Vec(_, n) => MslType::Vec(ScalarKind::Int, n),
                    _ => MslType::Int,
                };
                lv = self.coerce(lv, &target)?;
                rv = self.coerce(rv, &target)?;
            }
        }

        let spv_ty = self.lower_type(&lv.ty, false)?;
        let is_flt = is_float_type(&lv.ty);
        let is_uint = is_uint_type(&lv.ty);

        let cmp_ty = match &lv.ty {
            MslType::Vec(_, n) => MslType::Vec(ScalarKind::Bool, *n),
            _ => MslType::Bool,
        };
        let cmp_spv = self.lower_type(&cmp_ty, false)?;

        let (res_ty, id) = match op {
            BinOp::Add => (lv.ty.clone(), self.spv.emit_res(if is_flt { OP_FADD } else { OP_IADD }, spv_ty, &[lv.id, rv.id])),
            BinOp::Sub => (lv.ty.clone(), self.spv.emit_res(if is_flt { OP_FSUB } else { OP_ISUB }, spv_ty, &[lv.id, rv.id])),
            BinOp::Mul => (lv.ty.clone(), self.spv.emit_res(if is_flt { OP_FMUL } else { OP_IMUL }, spv_ty, &[lv.id, rv.id])),
            BinOp::Div => {
                let opc = if is_flt { OP_FDIV } else if is_uint { OP_UDIV } else { OP_SDIV };
                (lv.ty.clone(), self.spv.emit_res(opc, spv_ty, &[lv.id, rv.id]))
            }
            BinOp::Mod => {
                let opc = if is_flt { OP_FREM } else if is_uint { OP_UMOD } else { OP_SREM };
                (lv.ty.clone(), self.spv.emit_res(opc, spv_ty, &[lv.id, rv.id]))
            }
            BinOp::BitAnd => (lv.ty.clone(), self.spv.emit_res(OP_BITWISE_AND, spv_ty, &[lv.id, rv.id])),
            BinOp::BitOr => (lv.ty.clone(), self.spv.emit_res(OP_BITWISE_OR, spv_ty, &[lv.id, rv.id])),
            BinOp::BitXor => (lv.ty.clone(), self.spv.emit_res(OP_BITWISE_XOR, spv_ty, &[lv.id, rv.id])),
            BinOp::Shl => (lv.ty.clone(), self.spv.emit_res(OP_SHIFT_LEFT_LOGICAL, spv_ty, &[lv.id, rv.id])),
            BinOp::Shr => {
                let opc = if is_uint { OP_SHIFT_RIGHT_LOGICAL } else { OP_SHIFT_RIGHT_ARITHMETIC };
                (lv.ty.clone(), self.spv.emit_res(opc, spv_ty, &[lv.id, rv.id]))
            }
            BinOp::Eq => {
                let is_bool = matches!(lv.ty, MslType::Bool | MslType::Vec(ScalarKind::Bool, _));
                let opc = if is_bool { OP_LOGICAL_EQUAL } else if is_flt { OP_FORD_EQUAL } else { OP_IEQUAL };
                (cmp_ty, self.spv.emit_res(opc, cmp_spv, &[lv.id, rv.id]))
            }
            BinOp::Ne => {
                let is_bool = matches!(lv.ty, MslType::Bool | MslType::Vec(ScalarKind::Bool, _));
                let opc = if is_bool { OP_LOGICAL_NOT_EQUAL } else if is_flt { OP_FUNORD_NOT_EQUAL } else { OP_INOT_EQUAL };
                (cmp_ty, self.spv.emit_res(opc, cmp_spv, &[lv.id, rv.id]))
            }
            BinOp::Lt => {
                let opc = if is_flt { OP_FORD_LESS_THAN } else if is_uint { OP_ULESS_THAN } else { OP_SLESS_THAN };
                (cmp_ty, self.spv.emit_res(opc, cmp_spv, &[lv.id, rv.id]))
            }
            BinOp::Le => {
                let opc = if is_flt { OP_FORD_LESS_THAN_EQUAL } else if is_uint { OP_ULESS_THAN_EQUAL } else { OP_SLESS_THAN_EQUAL };
                (cmp_ty, self.spv.emit_res(opc, cmp_spv, &[lv.id, rv.id]))
            }
            BinOp::Gt => {
                let opc = if is_flt { OP_FORD_GREATER_THAN } else if is_uint { OP_UGREATER_THAN } else { OP_SGREATER_THAN };
                (cmp_ty, self.spv.emit_res(opc, cmp_spv, &[lv.id, rv.id]))
            }
            BinOp::Ge => {
                let opc = if is_flt { OP_FORD_GREATER_THAN_EQUAL } else if is_uint { OP_UGREATER_THAN_EQUAL } else { OP_SGREATER_THAN_EQUAL };
                (cmp_ty, self.spv.emit_res(opc, cmp_spv, &[lv.id, rv.id]))
            }
            _ => unreachable!(),
        };
        Ok(Val { id, ty: res_ty })
    }

    fn unify_pair(&mut self, a: Val, b: Val) -> Result<(Val, Val), String> {
        if a.ty == b.ty {
            return Ok((a, b));
        }
        if let MslType::Vec(_, _) = &a.ty {
            if is_scalar(&b.ty) {
                let b2 = self.coerce(b, &a.ty)?;
                return Ok((a, b2));
            }
        }
        if let MslType::Vec(_, _) = &b.ty {
            if is_scalar(&a.ty) {
                let a2 = self.coerce(a, &b.ty)?;
                return Ok((a2, b));
            }
        }
        if is_float_type(&a.ty) {
            let b2 = self.coerce(b, &a.ty)?;
            return Ok((a, b2));
        }
        if is_float_type(&b.ty) {
            let a2 = self.coerce(a, &b.ty)?;
            return Ok((a2, b));
        }
        let b2 = self.coerce(b, &a.ty)?;
        Ok((a, b2))
    }

    fn construct_vec(&mut self, sk: ScalarKind, count: u32, args: &[Expr]) -> Result<Val, String> {
        let scalar_ty = scalar_to_type(sk);
        let scalar_spv = self.lower_type(&scalar_ty, false)?;
        let target_ty = MslType::Vec(sk, count);
        let target_spv = self.lower_type(&target_ty, false)?;

        if args.is_empty() {
            return self.zero_val(&target_ty);
        }
        let mut scalars = Vec::with_capacity(count as usize);
        for a in args {
            let v = self.eval_expr_typed(a, Some(&scalar_ty))?;
            if let MslType::Vec(vsk, vn) = v.ty {
                let converted = if vsk != sk {
                    self.coerce(v, &MslType::Vec(sk, vn))?
                } else {
                    v
                };
                for i in 0..vn {
                    scalars.push(self.spv.emit_res(OP_COMPOSITE_EXTRACT, scalar_spv, &[converted.id, i]));
                }
            } else {
                let s = self.coerce(v, &scalar_ty)?;
                scalars.push(s.id);
            }
        }
        if scalars.len() == 1 {
            let s = scalars[0];
            scalars = vec![s; count as usize];
        } else {
            let z = self.zero_val(&scalar_ty)?.id;
            while scalars.len() < count as usize {
                scalars.push(z);
            }
            scalars.truncate(count as usize);
        }
        let id = self.spv.emit_res(OP_COMPOSITE_CONSTRUCT, target_spv, &scalars);
        Ok(Val { id, ty: target_ty })
    }

    fn inline_func_def(&mut self, helper: &FuncDef, args: &[Expr], class_name: Option<String>) -> Result<Val, String> {
        if self.inline_depth >= 16 {
            return if helper.ret_ty == MslType::Void {
                Ok(Val { id: self.spv.const_i32(0), ty: MslType::Void })
            } else {
                self.zero_val(&helper.ret_ty)
            };
        }
        self.inline_depth += 1;
        let mut arg_binds: Vec<(String, VarBinding)> = Vec::with_capacity(helper.params.len());
        for (i, p) in helper.params.iter().enumerate() {
            // Pass opaque resources, Tint module-vars structs, pointers, and references by binding directly!
            let is_opaque_param = matches!(
                p.ty,
                MslType::Texture2D(_) | MslType::Sampler | MslType::SamplerWrapper | MslType::Ptr(_) | MslType::Ref(_)
            ) || matches!(&p.ty, MslType::Struct(sn) if self.is_opaque_or_ptr_struct(sn));
            if is_opaque_param {
                if let Some(a) = args.get(i) {
                    let b = self.resolve_expr_to_binding(a, Some(&p.ty))?;
                    arg_binds.push((p.name.clone(), b));
                } else if let MslType::Ref(inner) | MslType::Ptr(inner) = &p.ty {
                    let pspv = self.lower_type(inner, false)?;
                    let ptr = self.spv.local_var(pspv);
                    let z = self.zero_val(inner)?;
                    self.spv.emit(OP_STORE, &[ptr, z.id]);
                    arg_binds.push((p.name.clone(), VarBinding::Local { ptr, ty: (**inner).clone(), sc: SC_FUNCTION }));
                } else {
                    arg_binds.push((p.name.clone(), VarBinding::UnboundPtr));
                }
                continue;
            }
            if let Some(Expr::Ident(arg_name)) = args.get(i) {
                if let Some(
                    rb @ (VarBinding::SamplerWrapper { .. }
                    | VarBinding::Texture { .. }
                    | VarBinding::Sampler { .. }
                    | VarBinding::ClassInstance { .. }),
                ) = self.vars.get(arg_name).cloned()
                {
                    arg_binds.push((p.name.clone(), rb));
                    continue;
                }
            }
            let v = if let Some(a) = args.get(i) {
                let ev = self.eval_expr_typed(a, Some(&p.ty))?;
                self.coerce(ev, &p.ty)?
            } else {
                self.zero_val(&p.ty)?
            };
            let pspv = self.lower_type(&p.ty, false)?;
            let ptr = self.spv.local_var(pspv);
            self.spv.emit(OP_STORE, &[ptr, v.id]);
            arg_binds.push((p.name.clone(), VarBinding::Local { ptr, ty: p.ty.clone(), sc: SC_FUNCTION }));
        }

        let saved_vars = self.vars.clone();
        let saved_breakables = std::mem::take(&mut self.breakables);
        let saved_ret = self.inline_ret.clone();
        let saved_cls = self.active_class.clone();
        let saved_term = self.terminated;

        if let Some(cn) = class_name {
            self.active_class = Some(cn);
        }

        let bty = self.spv.ty_bool();
        let ret_flag_ptr = self.spv.local_var(bty);
        let f_const = self.spv.const_bool(false);
        self.spv.emit(OP_STORE, &[ret_flag_ptr, f_const]);

        let ret_spv = self.lower_type(&helper.ret_ty, false)?;
        let ret_val_ptr = if helper.ret_ty != MslType::Void {
            let p = self.spv.local_var(ret_spv);
            let z = self.zero_val(&helper.ret_ty)?;
            self.spv.emit(OP_STORE, &[p, z.id]);
            p
        } else {
            0
        };

        self.inline_ret = Some(InlineReturnCtx {
            ret_flag_ptr,
            ret_val_ptr,
            ret_ty: helper.ret_ty.clone(),
        });
        self.terminated = false;

        for (pname, binding) in arg_binds {
            self.vars.insert(pname, binding);
        }

        self.lower_stmts(&helper.body)?;

        self.vars = saved_vars;
        self.breakables = saved_breakables;
        self.inline_ret = saved_ret;
        self.active_class = saved_cls;
        self.terminated = saved_term;
        self.inline_depth = self.inline_depth.saturating_sub(1);

        if ret_val_ptr != 0 {
            let id = self.spv.emit_res(OP_LOAD, ret_spv, &[ret_val_ptr]);
            Ok(Val { id, ty: helper.ret_ty.clone() })
        } else {
            Ok(Val { id: self.spv.const_i32(0), ty: MslType::Void })
        }
    }

    fn resolve_sampler_wrapper(&self, expr: &Expr) -> Option<(Option<u32>, Option<u32>)> {
        let Expr::Ident(name) = expr else { return None };
        match self.vars.get(name)? {
            VarBinding::SamplerWrapper { tex_var, samp_var } => Some((*tex_var, *samp_var)),
            VarBinding::Texture { var_id, .. } => Some((Some(*var_id), None)),
            _ => None,
        }
    }

    fn eval_call(&mut self, name: &str, args: &[Expr]) -> Result<Val, String> {
        // `metal::fast` and `metal::precise` have the same functions at another speed.
        if let Some(name) = name.strip_prefix("fast::").or_else(|| name.strip_prefix("precise::")) {
            return self.eval_call(name, args);
        }
        if name == "is_function_constant_defined" {
            let defined = args.first().and_then(|e| match e {
                Expr::Ident(s) => Some(self.is_fc_defined(s)),
                _ => None,
            }).unwrap_or(false);
            return Ok(Val { id: self.spv.const_bool(defined), ty: MslType::Bool });
        }

        // GLSL texture builtins operating on Blender's `_mtl_sampler_2d` wrapper
        if matches!(
            name,
            "texelFetch" | "texelFetchOffset" | "texture" | "textureLod" | "textureLodOffset" | "textureGather" | "textureSize"
        ) {
            if let Some((Some(tex_var), samp_opt)) = args.first().and_then(|a| self.resolve_sampler_wrapper(a)) {
                let f32_ty = self.spv.ty_float(32);
                let vec4_ty = self.spv.ty_vec(f32_ty, 4);
                let img_ty = self.spv.ty_image_2d(f32_ty, false);
                let img_val = self.spv.emit_res(OP_LOAD, img_ty, &[tex_var]);
                match name {
                    "textureGather" => {
                        let samp_var = samp_opt.ok_or("textureGather() called without bound sampler")?;
                        let uv_v = self.eval_expr_typed(&args[1], Some(&MslType::Vec(ScalarKind::Float, 2)))?;
                        let uv = self.coerce(uv_v, &MslType::Vec(ScalarKind::Float, 2))?;
                        let comp = if let Some(ce) = args.get(2) {
                            let cv = self.eval_expr_typed(ce, Some(&MslType::Int))?;
                            self.coerce(cv, &MslType::Int)?.id
                        } else {
                            self.spv.const_i32(0)
                        };
                        let samp_ty = self.spv.ty_sampler();
                        let samp_val = self.spv.emit_res(OP_LOAD, samp_ty, &[samp_var]);
                        let simg_ty = self.spv.ty_sampled_image(img_ty);
                        let combined = self.spv.emit_res(OP_SAMPLED_IMAGE, simg_ty, &[img_val, samp_val]);
                        let id = self.spv.emit_res(OP_IMAGE_GATHER, vec4_ty, &[combined, uv.id, comp]);
                        return Ok(Val { id, ty: MslType::Vec(ScalarKind::Float, 4) });
                    }
                    "texelFetch" | "texelFetchOffset" => {
                        let mut coord = self.coerce_tex_coord_2d(&args[1..2])?;
                        if name == "texelFetchOffset" {
                            if let Some(off_e) = args.get(3) {
                                let off_v = self.eval_expr_typed(off_e, Some(&MslType::Vec(ScalarKind::Int, 2)))?;
                                let off = self.coerce(off_v, &MslType::Vec(ScalarKind::Int, 2))?;
                                let i32_ty = self.spv.ty_int(32, true);
                                let ivec2_ty = self.spv.ty_vec(i32_ty, 2);
                                coord = self.spv.emit_res(OP_IADD, ivec2_ty, &[coord, off.id]);
                            }
                        }
                        let lod = if let Some(le) = args.get(2) {
                            let lv = self.eval_expr_typed(le, Some(&MslType::Int))?;
                            self.coerce(lv, &MslType::Int)?.id
                        } else {
                            self.spv.const_i32(0)
                        };
                        let id = self.spv.emit_res(OP_IMAGE_FETCH, vec4_ty, &[img_val, coord, 0x2, lod]);
                        return Ok(Val { id, ty: MslType::Vec(ScalarKind::Float, 4) });
                    }
                    "texture" | "textureLod" | "textureLodOffset" => {
                        let samp_var = samp_opt.ok_or("texture() called without bound sampler")?;
                        let uv_v = self.eval_expr_typed(&args[1], Some(&MslType::Vec(ScalarKind::Float, 2)))?;
                        let mut uv_id = self.coerce(uv_v, &MslType::Vec(ScalarKind::Float, 2))?.id;
                        if name == "textureLodOffset" {
                            if let Some(off_e) = args.get(3) {
                                self.spv.require_image_query();
                                let i32_ty = self.spv.ty_int(32, true);
                                let ivec2_ty = self.spv.ty_vec(i32_ty, 2);
                                let vec2_ty = self.spv.ty_vec(f32_ty, 2);
                                let zero_i = self.spv.const_i32(0);
                                let sz_i = self.spv.emit_res(OP_IMAGE_QUERY_SIZE_LOD, ivec2_ty, &[img_val, zero_i]);
                                let sz_f = self.spv.emit_res(OP_CONVERT_S_TO_F, vec2_ty, &[sz_i]);
                                let one_f = self.spv.const_f32(1.0);
                                let ones = self.spv.const_composite(vec2_ty, &[one_f, one_f]);
                                let safe_sz = self.spv.emit_glsl(vec2_ty, GLSL_FMAX, &[sz_f, ones]);
                                let off_v = self.eval_expr_typed(off_e, Some(&MslType::Vec(ScalarKind::Float, 2)))?;
                                let off_f = self.coerce(off_v, &MslType::Vec(ScalarKind::Float, 2))?.id;
                                let duv = self.spv.emit_res(OP_FDIV, vec2_ty, &[off_f, safe_sz]);
                                uv_id = self.spv.emit_res(OP_FADD, vec2_ty, &[uv_id, duv]);
                            }
                        }
                        let samp_ty = self.spv.ty_sampler();
                        let samp_val = self.spv.emit_res(OP_LOAD, samp_ty, &[samp_var]);
                        let simg_ty = self.spv.ty_sampled_image(img_ty);
                        let combined = self.spv.emit_res(OP_SAMPLED_IMAGE, simg_ty, &[img_val, samp_val]);
                        let id = if name == "texture" && self.stage == ShaderStage::Fragment {
                            self.spv.emit_res(OP_IMAGE_SAMPLE_IMPLICIT_LOD, vec4_ty, &[combined, uv_id])
                        } else {
                            let lod = if let Some(le) = args.get(2) {
                                let lv = self.eval_expr_typed(le, Some(&MslType::Float))?;
                                self.coerce(lv, &MslType::Float)?.id
                            } else {
                                self.spv.const_f32(0.0)
                            };
                            self.spv.emit_res(OP_IMAGE_SAMPLE_EXPLICIT_LOD, vec4_ty, &[combined, uv_id, 0x2, lod])
                        };
                        return Ok(Val { id, ty: MslType::Vec(ScalarKind::Float, 4) });
                    }
                    "textureSize" => {
                        self.spv.require_image_query();
                        let i32_ty = self.spv.ty_int(32, true);
                        let ivec2_ty = self.spv.ty_vec(i32_ty, 2);
                        let lod = if let Some(le) = args.get(1) {
                            let lv = self.eval_expr_typed(le, Some(&MslType::Int))?;
                            self.coerce(lv, &MslType::Int)?.id
                        } else {
                            self.spv.const_i32(0)
                        };
                        let id = self.spv.emit_res(OP_IMAGE_QUERY_SIZE_LOD, ivec2_ty, &[img_val, lod]);
                        return Ok(Val { id, ty: MslType::Vec(ScalarKind::Int, 2) });
                    }
                    _ => {}
                }
            }
        }

        // GLSL image builtins (`imageLoad`, `imageStore`, `imageSize`)
        if matches!(name, "imageLoad" | "imageStore" | "imageSize") {
            if let Some((tex_var, storage)) = args.first().and_then(|a| self.resolve_texture_var(a)) {
                let f32_ty = self.spv.ty_float(32);
                let vec4_ty = self.spv.ty_vec(f32_ty, 4);
                let img_ty = self.spv.ty_image_2d(f32_ty, storage);
                let img_val = self.spv.emit_res(OP_LOAD, img_ty, &[tex_var]);
                match name {
                    "imageLoad" => {
                        let coord = self.coerce_tex_coord_2d(&args[1..])?;
                        let id = if storage {
                            self.spv.emit_res(OP_IMAGE_READ, vec4_ty, &[img_val, coord])
                        } else {
                            let lod0 = self.spv.const_i32(0);
                            self.spv.emit_res(OP_IMAGE_FETCH, vec4_ty, &[img_val, coord, 0x2, lod0])
                        };
                        return Ok(Val { id, ty: MslType::Vec(ScalarKind::Float, 4) });
                    }
                    "imageStore" => {
                        let coord = self.coerce_tex_coord_2d(&args[1..2])?;
                        let val_v = self.eval_expr_typed(&args[2], Some(&MslType::Vec(ScalarKind::Float, 4)))?;
                        let val = self.coerce(val_v, &MslType::Vec(ScalarKind::Float, 4))?;
                        self.spv.emit(OP_IMAGE_WRITE, &[img_val, coord, val.id]);
                        return Ok(Val { id: self.spv.const_u32(0), ty: MslType::Void });
                    }
                    "imageSize" => {
                        self.spv.require_image_query();
                        let i32_ty = self.spv.ty_int(32, true);
                        let ivec2_ty = self.spv.ty_vec(i32_ty, 2);
                        let id = if storage {
                            self.spv.emit_res(OP_IMAGE_QUERY_SIZE, ivec2_ty, &[img_val])
                        } else {
                            let lod0 = self.spv.const_i32(0);
                            self.spv.emit_res(OP_IMAGE_QUERY_SIZE_LOD, ivec2_ty, &[img_val, lod0])
                        };
                        return Ok(Val { id, ty: MslType::Vec(ScalarKind::Int, 2) });
                    }
                    _ => {}
                }
            }
        }

        // Vector & scalar constructors
        match name {
            "float" | "half" => {
                let v = if let Some(a) = args.first() { self.eval_expr_typed(a, Some(&MslType::Float))? } else { self.zero_val(&MslType::Float)? };
                return self.coerce(v, &MslType::Float);
            }
            "int" | "int32_t" | "short" | "int16_t" | "char" | "int8_t" => {
                let v = if let Some(a) = args.first() { self.eval_expr_typed(a, Some(&MslType::Int))? } else { self.zero_val(&MslType::Int)? };
                return self.coerce(v, &MslType::Int);
            }
            "uint" | "uint32_t" | "ushort" | "uint16_t" | "uchar" | "uint8_t" => {
                let v = if let Some(a) = args.first() { self.eval_expr_typed(a, Some(&MslType::Uint))? } else { self.zero_val(&MslType::Uint)? };
                return self.coerce(v, &MslType::Uint);
            }
            "bool" => {
                let v = if let Some(a) = args.first() { self.eval_expr_typed(a, Some(&MslType::Bool))? } else { self.zero_val(&MslType::Bool)? };
                return self.coerce(v, &MslType::Bool);
            }
            "float2" | "vec2" | "half2" | "packed_float2" => return self.construct_vec(ScalarKind::Float, 2, args),
            "float3" | "vec3" | "half3" | "packed_float3" => return self.construct_vec(ScalarKind::Float, 3, args),
            "float4" | "vec4" | "half4" | "packed_float4" => return self.construct_vec(ScalarKind::Float, 4, args),
            "int2" | "ivec2" => return self.construct_vec(ScalarKind::Int, 2, args),
            "int3" | "ivec3" => return self.construct_vec(ScalarKind::Int, 3, args),
            "int4" | "ivec4" => return self.construct_vec(ScalarKind::Int, 4, args),
            "uint2" | "uvec2" => return self.construct_vec(ScalarKind::Uint, 2, args),
            "uint3" | "uvec3" => return self.construct_vec(ScalarKind::Uint, 3, args),
            "uint4" | "uvec4" => return self.construct_vec(ScalarKind::Uint, 4, args),
            "bool2" | "bvec2" => return self.construct_vec(ScalarKind::Bool, 2, args),
            "bool3" | "bvec3" => return self.construct_vec(ScalarKind::Bool, 3, args),
            "bool4" | "bvec4" => return self.construct_vec(ScalarKind::Bool, 4, args),
            "to_float4x4" => {
                let m = self.eval_expr_typed(&args[0], None)?;
                if matches!(m.ty, MslType::Mat(4, 4)) {
                    return Ok(m);
                }
                let f32_ty = self.spv.ty_float(32);
                let v3_spv = self.lower_type(&MslType::Vec(ScalarKind::Float, 3), false)?;
                let v4_spv = self.lower_type(&MslType::Vec(ScalarKind::Float, 4), false)?;
                let m4_spv = self.lower_type(&MslType::Mat(4, 4), false)?;
                let z = self.spv.const_f32(0.0);
                let one = self.spv.const_f32(1.0);
                let mut cols = Vec::with_capacity(4);
                for c in 0..3u32 {
                    let c3 = self.spv.emit_res(OP_COMPOSITE_EXTRACT, v3_spv, &[m.id, c]);
                    let x = self.spv.emit_res(OP_COMPOSITE_EXTRACT, f32_ty, &[c3, 0]);
                    let y = self.spv.emit_res(OP_COMPOSITE_EXTRACT, f32_ty, &[c3, 1]);
                    let zv = self.spv.emit_res(OP_COMPOSITE_EXTRACT, f32_ty, &[c3, 2]);
                    cols.push(self.spv.emit_res(OP_COMPOSITE_CONSTRUCT, v4_spv, &[x, y, zv, z]));
                }
                cols.push(self.spv.emit_res(OP_COMPOSITE_CONSTRUCT, v4_spv, &[z, z, z, one]));
                let id = self.spv.emit_res(OP_COMPOSITE_CONSTRUCT, m4_spv, &cols);
                return Ok(Val { id, ty: MslType::Mat(4, 4) });
            }
            "to_float3x3" => {
                let m = self.eval_expr_typed(&args[0], None)?;
                let v4_spv = self.lower_type(&MslType::Vec(ScalarKind::Float, 4), false)?;
                let v3_spv = self.lower_type(&MslType::Vec(ScalarKind::Float, 3), false)?;
                let m3_spv = self.lower_type(&MslType::Mat(3, 3), false)?;
                if matches!(m.ty, MslType::Mat(3, 3)) {
                    return Ok(m);
                }
                let mut cols = Vec::with_capacity(3);
                for c in 0..3u32 {
                    let c4 = self.spv.emit_res(OP_COMPOSITE_EXTRACT, v4_spv, &[m.id, c]);
                    let c3 = self.spv.emit_res(OP_VECTOR_SHUFFLE, v3_spv, &[c4, c4, 0, 1, 2]);
                    cols.push(c3);
                }
                let id = self.spv.emit_res(OP_COMPOSITE_CONSTRUCT, m3_spv, &cols);
                return Ok(Val { id, ty: MslType::Mat(3, 3) });
            }
            "float3x3" | "mat3" | "half3x3" => {
                let mut cols = Vec::new();
                if args.len() == 1 {
                    let a0 = self.eval_expr_typed(&args[0], None)?;
                    if matches!(a0.ty, MslType::Mat(4, 4)) {
                        let v4_spv = self.lower_type(&MslType::Vec(ScalarKind::Float, 4), false)?;
                        let v3_spv = self.lower_type(&MslType::Vec(ScalarKind::Float, 3), false)?;
                        for c in 0..3u32 {
                            let c4 = self.spv.emit_res(OP_COMPOSITE_EXTRACT, v4_spv, &[a0.id, c]);
                            cols.push(self.spv.emit_res(OP_VECTOR_SHUFFLE, v3_spv, &[c4, c4, 0, 1, 2]));
                        }
                    } else if matches!(a0.ty, MslType::Mat(3, 3)) {
                        return Ok(a0);
                    } else {
                        let d = self.coerce(a0, &MslType::Float)?.id;
                        let z = self.spv.const_f32(0.0);
                        let v3_spv = self.lower_type(&MslType::Vec(ScalarKind::Float, 3), false)?;
                        cols.push(self.spv.emit_res(OP_COMPOSITE_CONSTRUCT, v3_spv, &[d, z, z]));
                        cols.push(self.spv.emit_res(OP_COMPOSITE_CONSTRUCT, v3_spv, &[z, d, z]));
                        cols.push(self.spv.emit_res(OP_COMPOSITE_CONSTRUCT, v3_spv, &[z, z, d]));
                    }
                } else {
                    for a in args.iter().take(3) {
                        let v = self.eval_expr_typed(a, Some(&MslType::Vec(ScalarKind::Float, 3)))?;
                        cols.push(self.coerce(v, &MslType::Vec(ScalarKind::Float, 3))?.id);
                    }
                    while cols.len() < 3 {
                        cols.push(self.zero_val(&MslType::Vec(ScalarKind::Float, 3))?.id);
                    }
                }
                let mty = self.lower_type(&MslType::Mat(3, 3), false)?;
                let id = self.spv.emit_res(OP_COMPOSITE_CONSTRUCT, mty, &cols);
                return Ok(Val { id, ty: MslType::Mat(3, 3) });
            }
            "float2x2" | "mat2" | "half2x2" => {
                let mut cols = Vec::new();
                for a in args.iter().take(2) {
                    let v = self.eval_expr_typed(a, Some(&MslType::Vec(ScalarKind::Float, 2)))?;
                    cols.push(self.coerce(v, &MslType::Vec(ScalarKind::Float, 2))?.id);
                }
                while cols.len() < 2 {
                    cols.push(self.zero_val(&MslType::Vec(ScalarKind::Float, 2))?.id);
                }
                let mty = self.lower_type(&MslType::Mat(2, 2), false)?;
                let id = self.spv.emit_res(OP_COMPOSITE_CONSTRUCT, mty, &cols);
                return Ok(Val { id, ty: MslType::Mat(2, 2) });
            }
            "float4x4" | "mat4" | "half4x4" => {
                let mut cols = Vec::new();
                if args.len() == 1 {
                    let a0 = self.eval_expr_typed(&args[0], None)?;
                    if matches!(a0.ty, MslType::Mat(4, 4)) {
                        return Ok(a0);
                    }
                    let d = self.coerce(a0, &MslType::Float)?.id;
                    let z = self.spv.const_f32(0.0);
                    let v4_spv = self.lower_type(&MslType::Vec(ScalarKind::Float, 4), false)?;
                    cols.push(self.spv.emit_res(OP_COMPOSITE_CONSTRUCT, v4_spv, &[d, z, z, z]));
                    cols.push(self.spv.emit_res(OP_COMPOSITE_CONSTRUCT, v4_spv, &[z, d, z, z]));
                    cols.push(self.spv.emit_res(OP_COMPOSITE_CONSTRUCT, v4_spv, &[z, z, d, z]));
                    cols.push(self.spv.emit_res(OP_COMPOSITE_CONSTRUCT, v4_spv, &[z, z, z, d]));
                } else {
                    for a in args.iter().take(4) {
                        let v = self.eval_expr_typed(a, Some(&MslType::Vec(ScalarKind::Float, 4)))?;
                        cols.push(self.coerce(v, &MslType::Vec(ScalarKind::Float, 4))?.id);
                    }
                    while cols.len() < 4 {
                        cols.push(self.zero_val(&MslType::Vec(ScalarKind::Float, 4))?.id);
                    }
                }
                let mty = self.lower_type(&MslType::Mat(4, 4), false)?;
                let id = self.spv.emit_res(OP_COMPOSITE_CONSTRUCT, mty, &cols);
                return Ok(Val { id, ty: MslType::Mat(4, 4) });
            }
            "transpose" => {
                let m = self.eval_expr_typed(&args[0], None)?;
                let out_ty = match m.ty {
                    MslType::Mat(c, r) => MslType::Mat(r, c),
                    other => other,
                };
                let out_spv = self.lower_type(&out_ty, false)?;
                let id = self.spv.emit_res(OP_TRANSPOSE, out_spv, &[m.id]);
                return Ok(Val { id, ty: out_ty });
            }
            "determinant" => {
                let m = self.eval_expr_typed(&args[0], None)?;
                let fty = self.spv.ty_float(32);
                let id = self.spv.emit_glsl(fty, GLSL_DETERMINANT, &[m.id]);
                return Ok(Val { id, ty: MslType::Float });
            }
            "floatBitsToInt" | "floatBitsToUint" | "intBitsToFloat" | "uintBitsToFloat" => {
                let a = self.eval_expr_typed(&args[0], None)?;
                let target_sk = match name {
                    "floatBitsToInt" => ScalarKind::Int,
                    "floatBitsToUint" => ScalarKind::Uint,
                    _ => ScalarKind::Float,
                };
                let target_ty = match a.ty {
                    MslType::Vec(_, n) => MslType::Vec(target_sk, n),
                    _ => scalar_to_type(target_sk),
                };
                let spv_ty = self.lower_type(&target_ty, false)?;
                let id = self.spv.emit_res(OP_BITCAST, spv_ty, &[a.id]);
                return Ok(Val { id, ty: target_ty });
            }
            "unpack_unorm4x8_to_float"
            | "unpackUnorm4x8"
            | "unpack_snorm4x8_to_float"
            | "unpackSnorm4x8" => {
                let a = self.eval_expr_typed(&args[0], Some(&MslType::Uint))?;
                let u = self.coerce(a, &MslType::Uint)?;
                let op = if name.contains("snorm") || name.contains("Snorm") {
                    GLSL_UNPACK_SNORM_4X8
                } else {
                    GLSL_UNPACK_UNORM_4X8
                };
                let out_ty = MslType::Vec(ScalarKind::Float, 4);
                let out_spv = self.lower_type(&out_ty, false)?;
                let id = self.spv.emit_glsl(out_spv, op, &[u.id]);
                return Ok(Val { id, ty: out_ty });
            }
            "unpack_unorm2x16_to_float"
            | "unpackUnorm2x16"
            | "unpack_snorm2x16_to_float"
            | "unpackSnorm2x16"
            | "unpack_half2x16_to_float"
            | "unpackHalf2x16" => {
                let a = self.eval_expr_typed(&args[0], Some(&MslType::Uint))?;
                let u = self.coerce(a, &MslType::Uint)?;
                let op = if name.contains("half") || name.contains("Half") {
                    GLSL_UNPACK_HALF_2X16
                } else if name.contains("snorm") || name.contains("Snorm") {
                    GLSL_UNPACK_SNORM_2X16
                } else {
                    GLSL_UNPACK_UNORM_2X16
                };
                let out_ty = MslType::Vec(ScalarKind::Float, 2);
                let out_spv = self.lower_type(&out_ty, false)?;
                let id = self.spv.emit_glsl(out_spv, op, &[u.id]);
                return Ok(Val { id, ty: out_ty });
            }
            "pack_float_to_unorm4x8"
            | "packUnorm4x8"
            | "pack_float_to_snorm4x8"
            | "packSnorm4x8" => {
                let a = self.eval_expr_typed(&args[0], Some(&MslType::Vec(ScalarKind::Float, 4)))?;
                let v = self.coerce(a, &MslType::Vec(ScalarKind::Float, 4))?;
                let op = if name.contains("snorm") || name.contains("Snorm") {
                    GLSL_PACK_SNORM_4X8
                } else {
                    GLSL_PACK_UNORM_4X8
                };
                let u_spv = self.spv.ty_int(32, false);
                let id = self.spv.emit_glsl(u_spv, op, &[v.id]);
                return Ok(Val { id, ty: MslType::Uint });
            }
            "pack_float_to_unorm2x16"
            | "packUnorm2x16"
            | "pack_float_to_snorm2x16"
            | "packSnorm2x16"
            | "pack_float_to_half2x16"
            | "packHalf2x16" => {
                let a = self.eval_expr_typed(&args[0], Some(&MslType::Vec(ScalarKind::Float, 2)))?;
                let v = self.coerce(a, &MslType::Vec(ScalarKind::Float, 2))?;
                let op = if name.contains("half") || name.contains("Half") {
                    GLSL_PACK_HALF_2X16
                } else if name.contains("snorm") || name.contains("Snorm") {
                    GLSL_PACK_SNORM_2X16
                } else {
                    GLSL_PACK_UNORM_2X16
                };
                let u_spv = self.spv.ty_int(32, false);
                let id = self.spv.emit_glsl(u_spv, op, &[v.id]);
                return Ok(Val { id, ty: MslType::Uint });
            }
            "bitCount" | "popcount" => {
                let a = self.eval_expr_typed(&args[0], Some(&MslType::Uint))?;
                let out_ty = match a.ty {
                    MslType::Vec(_, n) => MslType::Vec(ScalarKind::Int, n),
                    _ => MslType::Int,
                };
                let spv_ty = self.lower_type(&out_ty, false)?;
                let id = self.spv.emit_res(OP_BIT_COUNT, spv_ty, &[a.id]);
                return Ok(Val { id, ty: out_ty });
            }
            "bitfieldReverse" | "reverse_bits" => {
                let a = self.eval_expr_typed(&args[0], Some(&MslType::Uint))?;
                let spv_ty = self.lower_type(&a.ty, false)?;
                let id = self.spv.emit_res(OP_BIT_REVERSE, spv_ty, &[a.id]);
                return Ok(Val { id, ty: a.ty });
            }
            "findLSB" | "ctz" => {
                let a = self.eval_expr_typed(&args[0], Some(&MslType::Uint))?;
                let out_ty = match a.ty {
                    MslType::Vec(_, n) => MslType::Vec(ScalarKind::Int, n),
                    _ => MslType::Int,
                };
                let spv_ty = self.lower_type(&out_ty, false)?;
                let id = self.spv.emit_glsl(spv_ty, GLSL_FIND_I_LSB, &[a.id]);
                return Ok(Val { id, ty: out_ty });
            }
            "findMSB" | "clz" => {
                let a = self.eval_expr_typed(&args[0], Some(&MslType::Uint))?;
                let is_u = is_uint_type(&a.ty);
                let out_ty = match a.ty {
                    MslType::Vec(_, n) => MslType::Vec(ScalarKind::Int, n),
                    _ => MslType::Int,
                };
                let spv_ty = self.lower_type(&out_ty, false)?;
                let id = self.spv.emit_glsl(spv_ty, if is_u { GLSL_FIND_U_MSB } else { GLSL_FIND_S_MSB }, &[a.id]);
                return Ok(Val { id, ty: out_ty });
            }
            "atomicAnd" | "atomicOr" | "atomicXor" | "atomicAdd" | "atomicMin" | "atomicMax" | "atomicExchange" => {
                if args.len() >= 2 {
                    if let Ok((ptr, pty, _sc, _)) = self.eval_lvalue(&args[0]) {
                        let v_raw = self.eval_expr_typed(&args[1], Some(&pty))?;
                        let v = self.coerce(v_raw, &pty)?;
                        let spv_ty = self.lower_type(&pty, false)?;
                        let is_u = is_uint_type(&pty);
                        let opc = match name {
                            "atomicAnd" => OP_ATOMIC_AND,
                            "atomicOr" => OP_ATOMIC_OR,
                            "atomicXor" => OP_ATOMIC_XOR,
                            "atomicAdd" => OP_ATOMIC_IADD,
                            "atomicMin" => if is_u { OP_ATOMIC_UMIN } else { OP_ATOMIC_SMIN },
                            "atomicMax" => if is_u { OP_ATOMIC_UMAX } else { OP_ATOMIC_SMAX },
                            _ => OP_ATOMIC_EXCHANGE,
                        };
                        let scope = self.spv.const_u32(1); // Device
                        let sem = self.spv.const_u32(0);   // None
                        let id = self.spv.emit_res(opc, spv_ty, &[ptr, scope, sem, v.id]);
                        return Ok(Val { id, ty: pty });
                    }
                }
                return Ok(Val { id: self.spv.const_u32(0), ty: MslType::Uint });
            }
            "inverse" => {
                let m = self.eval_expr_typed(&args[0], None)?;
                let spv_ty = self.lower_type(&m.ty, false)?;
                let id = self.spv.emit_glsl(spv_ty, GLSL_MATRIX_INVERSE, &[m.id]);
                return Ok(Val { id, ty: m.ty });
            }
            _ => {}
        }

        // Builtin math / derivative / vector-bool functions
        if let Some(res) = self.try_builtin_math(name, args)? {
            return Ok(res);
        }

        // Method inside currently active class (with overload resolution by param count & arg type)
        if let Some(cname) = self.active_class.clone() {
            if let Some(cdef) = self.unit.classes.get(&cname) {
                let matches: Vec<FuncDef> = cdef.methods.iter().filter(|m| m.name == name).cloned().collect();
                if let Some(m) = self.pick_overload(&matches, args) {
                    return self.inline_func_def(&m, args, Some(cname));
                }
            }
        }

        // Free helper function from the same translation unit (with overload resolution)
        let free_matches: Vec<FuncDef> = self
            .unit
            .functions
            .iter()
            .filter(|f| f.name == name && f.stage.is_none())
            .cloned()
            .collect();
        if let Some(helper) = self.pick_overload(&free_matches, args) {
            return self.inline_func_def(&helper, args, None);
        }

        // Enum / typedef scalar or vector constructor (e.g. `_OVERLAY_BackgroundType(x)`)
        if let Some(td_ty) = self.unit.typedefs.get(name).cloned() {
            if let Some(a) = args.first() {
                let v = self.eval_expr_typed(a, Some(&td_ty))?;
                return self.coerce(v, &td_ty);
            }
            return self.zero_val(&td_ty);
        }

        // Constructors of the smaller types (`ushort2(...)`), which compute as 32-bit values.
        if let Some(ty) = crate::msl_parse::builtin_type_name(name) {
            if let MslType::Vec(kind, n) = ty {
                return self.construct_vec(kind, n, args);
            }
            if let (true, Some(a)) = (is_scalar(&ty), args.first()) {
                let v = self.eval_expr_typed(a, Some(&ty))?;
                return self.coerce(v, &ty);
            }
        }

        // Struct constructor fallback
        if self.unit.structs.contains_key(name) {
            return self.eval_expr_typed(&Expr::InitList(args.to_vec()), Some(&MslType::Struct(name.to_string())));
        }

        Err(format!("unsupported MSL function `{name}`"))
    }

    fn pick_overload(&self, candidates: &[FuncDef], args: &[Expr]) -> Option<FuncDef> {
        if candidates.is_empty() {
            return None;
        }
        if candidates.len() == 1 {
            return Some(candidates[0].clone());
        }
        let arity_matches: Vec<&FuncDef> = candidates.iter().filter(|f| f.params.len() == args.len()).collect();
        if arity_matches.len() == 1 {
            return Some(arity_matches[0].clone());
        }
        let pool = if arity_matches.is_empty() {
            candidates.iter().collect::<Vec<_>>()
        } else {
            arity_matches
        };
        let inferred: Vec<Option<MslType>> = args.iter().map(|a| self.infer_expr_type_hint(a)).collect();
        let mut best: Option<(&FuncDef, i32)> = None;
        for &cand in &pool {
            let mut score = 0i32;
            for (i, p) in cand.params.iter().enumerate() {
                let pty = match &p.ty {
                    MslType::Ref(inner) | MslType::Ptr(inner) => inner.as_ref(),
                    other => other,
                };
                if let Some(Some(ref aty)) = inferred.get(i) {
                    if pty == aty {
                        score += 4;
                    } else if is_scalar(pty) && is_scalar(aty) {
                        score += 1;
                    } else {
                        score -= 2;
                    }
                }
            }
            if best.is_none() || score > best.unwrap().1 {
                best = Some((cand, score));
            }
        }
        best.map(|(f, _)| f.clone())
    }

    /// The type of an expression's value, where that is plain from its form.
    fn infer_expr_type_hint(&self, expr: &Expr) -> Option<MslType> {
        self.infer_stored_type(expr).map(|t| t.value())
    }

    fn infer_stored_type(&self, expr: &Expr) -> Option<MslType> {
        match expr {
            Expr::FloatLit(_) => Some(MslType::Float),
            Expr::IntLit(_, u) => Some(if *u { MslType::Uint } else { MslType::Int }),
            Expr::BoolLit(_) => Some(MslType::Bool),
            Expr::Ident(name) => match self.vars.get(name)? {
                VarBinding::Local { ty, .. } | VarBinding::SsboSingle { ty, .. } => Some(ty.clone()),
                VarBinding::Value(v) => Some(v.ty.clone()),
                VarBinding::SsboArray { elem_ty, .. } => Some(elem_ty.clone()),
                _ => None,
            },
            Expr::Unary(_, inner) => self.infer_expr_type_hint(inner),
            Expr::Cast(ty, _) | Expr::AsType(ty, _) => Some(ty.clone()),
            Expr::Binary(_, lhs, rhs) => self.infer_expr_type_hint(lhs).or_else(|| self.infer_expr_type_hint(rhs)),
            Expr::Call(n, _) => match n.as_str() {
                "float" | "half" => Some(MslType::Float),
                "int" | "int32_t" => Some(MslType::Int),
                "uint" | "uint32_t" => Some(MslType::Uint),
                "bool" => Some(MslType::Bool),
                "float2" | "vec2" => Some(MslType::Vec(ScalarKind::Float, 2)),
                "float3" | "vec3" => Some(MslType::Vec(ScalarKind::Float, 3)),
                "float4" | "vec4" => Some(MslType::Vec(ScalarKind::Float, 4)),
                "int2" | "ivec2" => Some(MslType::Vec(ScalarKind::Int, 2)),
                "int3" | "ivec3" => Some(MslType::Vec(ScalarKind::Int, 3)),
                "int4" | "ivec4" => Some(MslType::Vec(ScalarKind::Int, 4)),
                "uint2" | "uvec2" => Some(MslType::Vec(ScalarKind::Uint, 2)),
                "uint3" | "uvec3" => Some(MslType::Vec(ScalarKind::Uint, 3)),
                "uint4" | "uvec4" => Some(MslType::Vec(ScalarKind::Uint, 4)),
                "float2x2" | "mat2" => Some(MslType::Mat(2, 2)),
                "float3x3" | "mat3" | "to_float3x3" => Some(MslType::Mat(3, 3)),
                "float4x4" | "mat4" | "to_float4x4" => Some(MslType::Mat(4, 4)),
                _ => {
                    if self.unit.structs.contains_key(n) {
                        return Some(MslType::Struct(n.clone()));
                    }
                    if let Some(cname) = &self.active_class {
                        if let Some(m) = self.unit.classes.get(cname).and_then(|c| c.methods.iter().find(|m| &m.name == n)) {
                            return Some(m.ret_ty.clone());
                        }
                    }
                    self.unit.functions.iter().find(|f| &f.name == n).map(|f| f.ret_ty.clone())
                }
            },
            Expr::StructInit(sn, _) if !sn.is_empty() => Some(MslType::Struct(sn.clone())),
            Expr::Member(base, field) => {
                let bt = self.infer_expr_type_hint(base)?;
                match bt {
                    MslType::Vec(sk, _) => {
                        if field.len() == 1 { Some(scalar_to_type(sk)) } else { Some(MslType::Vec(sk, field.len() as u32)) }
                    }
                    MslType::Struct(sn) => self.unit.structs.get(&sn)?.fields.iter().find(|f| &f.name == field).map(|f| f.ty.clone()),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn try_builtin_math(&mut self, name: &str, args: &[Expr]) -> Result<Option<Val>, String> {
        if name == "not" {
            let a = self.eval_expr_typed(&args[0], None)?;
            if let MslType::Vec(_, n) = a.ty {
                let bvec_ty = MslType::Vec(ScalarKind::Bool, n);
                let bv = self.coerce(a, &bvec_ty)?;
                let spv_bv = self.lower_type(&bvec_ty, false)?;
                let id = self.spv.emit_res(OP_LOGICAL_NOT, spv_bv, &[bv.id]);
                return Ok(Some(Val { id, ty: bvec_ty }));
            }
            let b = self.coerce(a, &MslType::Bool)?;
            let bty = self.spv.ty_bool();
            let id = self.spv.emit_res(OP_LOGICAL_NOT, bty, &[b.id]);
            return Ok(Some(Val { id, ty: MslType::Bool }));
        }

        if name == "all" || name == "any" {
            let a = self.eval_expr_typed(&args[0], None)?;
            if matches!(a.ty, MslType::Bool) {
                return Ok(Some(a));
            }
            let bty = self.spv.ty_bool();
            let opc = if name == "all" { OP_ALL } else { OP_ANY };
            let id = self.spv.emit_res(opc, bty, &[a.id]);
            return Ok(Some(Val { id, ty: MslType::Bool }));
        }

        if matches!(name, "dfdx" | "dFdx" | "dfdy" | "dFdy" | "fwidth") {
            let a_raw = self.eval_expr_typed(&args[0], Some(&MslType::Float))?;
            let a = self.to_float_like(a_raw)?;
            let spv_ty = self.lower_type(&a.ty, false)?;
            let opc = match name {
                "dfdx" | "dFdx" => OP_DPDX,
                "dfdy" | "dFdy" => OP_DPDY,
                _ => OP_FWIDTH,
            };
            let id = self.spv.emit_res(opc, spv_ty, &[a.id]);
            return Ok(Some(Val { id, ty: a.ty }));
        }

        if matches!(name, "isnan" | "isinf" | "isfinite") {
            let a_raw = self.eval_expr_typed(&args[0], Some(&MslType::Float))?;
            let a = self.to_float_like(a_raw)?;
            let out_ty = match a.ty {
                MslType::Vec(_, n) => MslType::Vec(ScalarKind::Bool, n),
                _ => MslType::Bool,
            };
            let out_spv = self.lower_type(&out_ty, false)?;
            let id = match name {
                "isnan" => self.spv.emit_res(OP_IS_NAN, out_spv, &[a.id]),
                "isinf" => self.spv.emit_res(OP_IS_INF, out_spv, &[a.id]),
                _ => {
                    let nan = self.spv.emit_res(OP_IS_NAN, out_spv, &[a.id]);
                    let inf = self.spv.emit_res(OP_IS_INF, out_spv, &[a.id]);
                    let bad = self.spv.emit_res(OP_LOGICAL_OR, out_spv, &[nan, inf]);
                    self.spv.emit_res(OP_LOGICAL_NOT, out_spv, &[bad])
                }
            };
            return Ok(Some(Val { id, ty: out_ty }));
        }

        if name == "ldexp" && args.len() >= 2 {
            let x_raw = self.eval_expr_typed(&args[0], Some(&MslType::Float))?;
            let mut x = self.to_float_like(x_raw)?;
            let exp_hint = match x.ty {
                MslType::Vec(_, n) => MslType::Vec(ScalarKind::Int, n),
                _ => MslType::Int,
            };
            let e_raw = self.eval_expr_typed(&args[1], Some(&exp_hint))?;
            if let MslType::Vec(_, n) = e_raw.ty {
                if matches!(x.ty, MslType::Float) {
                    x = self.coerce(x, &MslType::Vec(ScalarKind::Float, n))?;
                }
            }
            let exp_target = match x.ty {
                MslType::Vec(_, n) => MslType::Vec(ScalarKind::Int, n),
                _ => MslType::Int,
            };
            let e = self.coerce(e_raw, &exp_target)?;
            let spv_ty = self.lower_type(&x.ty, false)?;
            let id = self.spv.emit_glsl(spv_ty, GLSL_LDEXP, &[x.id, e.id]);
            return Ok(Some(Val { id, ty: x.ty }));
        }

        if name == "fmod" {
            let x = self.eval_expr_typed(&args[0], Some(&MslType::Float))?;
            let y = self.eval_expr_typed(&args[1], Some(&x.ty))?;
            let (x, y) = self.unify_pair(x, y)?;
            let x = self.to_float_like(x)?;
            let y = self.coerce(y, &x.ty)?;
            let spv_ty = self.lower_type(&x.ty, false)?;
            let id = self.spv.emit_res(OP_FREM, spv_ty, &[x.id, y.id]);
            return Ok(Some(Val { id, ty: x.ty }));
        }

        if name == "mod" || name == "_compatible_mod" {
            let x = self.eval_expr_typed(&args[0], Some(&MslType::Float))?;
            let y = self.eval_expr_typed(&args[1], Some(&x.ty))?;
            let (x, y) = self.unify_pair(x, y)?;
            let x = self.to_float_like(x)?;
            let y = self.coerce(y, &x.ty)?;
            let spv_ty = self.lower_type(&x.ty, false)?;
            let div = self.spv.emit_res(OP_FDIV, spv_ty, &[x.id, y.id]);
            let flr = self.spv.emit_glsl(spv_ty, GLSL_FLOOR, &[div]);
            let prod = self.spv.emit_res(OP_FMUL, spv_ty, &[y.id, flr]);
            let res = self.spv.emit_res(OP_FSUB, spv_ty, &[x.id, prod]);
            return Ok(Some(Val { id: res, ty: x.ty }));
        }

        if name == "radians" || name == "degrees" {
            let a_raw = self.eval_expr_typed(&args[0], Some(&MslType::Float))?;
            let a = self.to_float_like(a_raw)?;
            let factor = if name == "radians" { 0.01745329251f32 } else { 57.2957795131f32 };
            let c_id = self.spv.const_f32(factor);
            let c = self.coerce(Val { id: c_id, ty: MslType::Float }, &a.ty)?;
            let spv_ty = self.lower_type(&a.ty, false)?;
            let id = self.spv.emit_res(OP_FMUL, spv_ty, &[a.id, c.id]);
            return Ok(Some(Val { id, ty: a.ty }));
        }

        let unary_op = match name {
            "abs" | "fabs" => Some(GLSL_FABS),
            "sign" => Some(GLSL_FSIGN),
            "floor" => Some(GLSL_FLOOR),
            "ceil" => Some(GLSL_CEIL),
            "trunc" => Some(GLSL_TRUNC),
            "fract" => Some(GLSL_FRACT),
            "round" | "rint" => Some(GLSL_ROUND),
            "sin" => Some(GLSL_SIN),
            "cos" => Some(GLSL_COS),
            "tan" => Some(GLSL_TAN),
            "asin" => Some(GLSL_ASIN),
            "acos" => Some(GLSL_ACOS),
            "atan" => Some(GLSL_ATAN),
            "exp" => Some(GLSL_EXP),
            "exp2" => Some(GLSL_EXP2),
            "log" => Some(GLSL_LOG),
            "log2" => Some(GLSL_LOG2),
            "sqrt" => Some(GLSL_SQRT),
            "rsqrt" | "inversesqrt" => Some(GLSL_INVERSE_SQRT),
            "normalize" => Some(GLSL_NORMALIZE),
            _ => None,
        };
        if let Some(op) = unary_op {
            let a_raw = self.eval_expr_typed(&args[0], Some(&MslType::Float))?;
            if op == GLSL_FABS && is_int_type(&a_raw.ty) {
                let spv_ty = self.lower_type(&a_raw.ty, false)?;
                let id = self.spv.emit_glsl(spv_ty, GLSL_SABS, &[a_raw.id]);
                return Ok(Some(Val { id, ty: a_raw.ty }));
            }
            let a = self.to_float_like(a_raw)?;
            let spv_ty = self.lower_type(&a.ty, false)?;
            let id = self.spv.emit_glsl(spv_ty, op, &[a.id]);
            return Ok(Some(Val { id, ty: a.ty }));
        }

        if name == "saturate" {
            let a_raw = self.eval_expr_typed(&args[0], Some(&MslType::Float))?;
            let a = self.to_float_like(a_raw)?;
            let z_id = self.spv.const_f32(0.0);
            let o_id = self.spv.const_f32(1.0);
            let zero = self.coerce(Val { id: z_id, ty: MslType::Float }, &a.ty)?;
            let one = self.coerce(Val { id: o_id, ty: MslType::Float }, &a.ty)?;
            let spv_ty = self.lower_type(&a.ty, false)?;
            let id = self.spv.emit_glsl(spv_ty, GLSL_FCLAMP, &[a.id, zero.id, one.id]);
            return Ok(Some(Val { id, ty: a.ty }));
        }

        if name == "length" {
            let a_raw = self.eval_expr_typed(&args[0], Some(&MslType::Float))?;
            let a = self.to_float_like(a_raw)?;
            let fty = self.spv.ty_float(32);
            let id = self.spv.emit_glsl(fty, GLSL_LENGTH, &[a.id]);
            return Ok(Some(Val { id, ty: MslType::Float }));
        }

        if name == "dot" {
            let a = self.eval_expr_typed(&args[0], None)?;
            let b = self.eval_expr_typed(&args[1], Some(&a.ty))?;
            let (a, b) = self.unify_pair(a, b)?;
            let a = self.to_float_like(a)?;
            let b = self.coerce(b, &a.ty)?;
            let fty = self.spv.ty_float(32);
            let id = self.spv.emit_res(OP_DOT, fty, &[a.id, b.id]);
            return Ok(Some(Val { id, ty: MslType::Float }));
        }

        if name == "distance" {
            let a = self.eval_expr_typed(&args[0], None)?;
            let b = self.eval_expr_typed(&args[1], Some(&a.ty))?;
            let (a, b) = self.unify_pair(a, b)?;
            let a = self.to_float_like(a)?;
            let b = self.coerce(b, &a.ty)?;
            let fty = self.spv.ty_float(32);
            let id = self.spv.emit_glsl(fty, GLSL_DISTANCE, &[a.id, b.id]);
            return Ok(Some(Val { id, ty: MslType::Float }));
        }

        if name == "cross" {
            let a = self.eval_expr_typed(&args[0], Some(&MslType::Vec(ScalarKind::Float, 3)))?;
            let b = self.eval_expr_typed(&args[1], Some(&MslType::Vec(ScalarKind::Float, 3)))?;
            let a = self.coerce(a, &MslType::Vec(ScalarKind::Float, 3))?;
            let b = self.coerce(b, &MslType::Vec(ScalarKind::Float, 3))?;
            let v3 = self.lower_type(&MslType::Vec(ScalarKind::Float, 3), false)?;
            let id = self.spv.emit_glsl(v3, GLSL_CROSS, &[a.id, b.id]);
            return Ok(Some(Val { id, ty: MslType::Vec(ScalarKind::Float, 3) }));
        }

        let binary_op = match name {
            "pow" | "powr" => Some((GLSL_POW, GLSL_POW, GLSL_POW)),
            "atan2" => Some((GLSL_ATAN2, GLSL_ATAN2, GLSL_ATAN2)),
            "min" | "fmin" => Some((GLSL_FMIN, GLSL_SMIN, GLSL_UMIN)),
            "max" | "fmax" => Some((GLSL_FMAX, GLSL_SMAX, GLSL_UMAX)),
            "step" => Some((GLSL_STEP, GLSL_STEP, GLSL_STEP)),
            "reflect" => Some((GLSL_REFLECT, GLSL_REFLECT, GLSL_REFLECT)),
            _ => None,
        };
        if let Some((fop, sop, uop)) = binary_op {
            let a = self.eval_expr_typed(&args[0], None)?;
            let b = self.eval_expr_typed(&args[1], Some(&a.ty))?;
            let (mut a, mut b) = self.unify_pair(a, b)?;
            if fop == sop && fop == uop && !is_float_type(&a.ty) {
                a = self.to_float_like(a)?;
                b = self.coerce(b, &a.ty)?;
            }
            let spv_ty = self.lower_type(&a.ty, false)?;
            let op = if is_float_type(&a.ty) { fop } else if is_uint_type(&a.ty) { uop } else { sop };
            let id = self.spv.emit_glsl(spv_ty, op, &[a.id, b.id]);
            return Ok(Some(Val { id, ty: a.ty }));
        }

        let ternary_op = match name {
            "clamp" => Some((GLSL_FCLAMP, GLSL_SCLAMP, GLSL_UCLAMP)),
            "mix" => Some((GLSL_FMIX, GLSL_FMIX, GLSL_FMIX)),
            "smoothstep" => Some((GLSL_SMOOTHSTEP, GLSL_SMOOTHSTEP, GLSL_SMOOTHSTEP)),
            "fma" => Some((GLSL_FMA, GLSL_FMA, GLSL_FMA)),
            "refract" => Some((GLSL_REFRACT, GLSL_REFRACT, GLSL_REFRACT)),
            _ => None,
        };
        if let Some((fop, sop, uop)) = ternary_op {
            let a = self.eval_expr_typed(&args[0], None)?;
            let b = self.eval_expr_typed(&args[1], Some(&a.ty))?;
            let (mut a, mut b) = self.unify_pair(a, b)?;
            if fop == sop && fop == uop && !is_float_type(&a.ty) {
                a = self.to_float_like(a)?;
                b = self.coerce(b, &a.ty)?;
            }
            let c_raw = self.eval_expr_typed(&args[2], Some(&a.ty))?;
            let c = if name == "refract" {
                self.coerce(c_raw, &MslType::Float)?
            } else {
                self.coerce(c_raw, &a.ty)?
            };
            let spv_ty = self.lower_type(&a.ty, false)?;
            let op = if is_float_type(&a.ty) { fop } else if is_uint_type(&a.ty) { uop } else { sop };
            let id = self.spv.emit_glsl(spv_ty, op, &[a.id, b.id, c.id]);
            return Ok(Some(Val { id, ty: a.ty }));
        }

        if name == "select" && args.len() == 3 {
            let a = self.eval_expr_typed(&args[0], None)?;
            let b = self.eval_expr_typed(&args[1], Some(&a.ty))?;
            let (a, b) = self.unify_pair(a, b)?;
            let cond_hint = match a.ty {
                MslType::Vec(_, n) => MslType::Vec(ScalarKind::Bool, n),
                _ => MslType::Bool,
            };
            let c = self.eval_expr_typed(&args[2], Some(&cond_hint))?;
            return Ok(Some(self.emit_select_val(c, b, a)?));
        }

        Ok(None)
    }

    /// Emit SPIR-V 1.3-compliant `OpSelect` (splatting scalar bool for vectors, or column/branch for aggregates).
    fn emit_select_val(&mut self, cond: Val, true_v: Val, false_v: Val) -> Result<Val, String> {
        match &true_v.ty {
            MslType::Bool | MslType::Int | MslType::Uint | MslType::Float => {
                let cb = self.coerce(cond, &MslType::Bool)?;
                let spv_ty = self.lower_type(&true_v.ty, false)?;
                let id = self.spv.emit_res(OP_SELECT, spv_ty, &[cb.id, true_v.id, false_v.id]);
                Ok(Val { id, ty: true_v.ty })
            }
            MslType::Vec(_, n) => {
                let n = *n;
                let cond_v = self.coerce(cond, &MslType::Vec(ScalarKind::Bool, n))?;
                let spv_ty = self.lower_type(&true_v.ty, false)?;
                let id = self.spv.emit_res(OP_SELECT, spv_ty, &[cond_v.id, true_v.id, false_v.id]);
                Ok(Val { id, ty: true_v.ty })
            }
            MslType::Mat(cols, rows) => {
                let (c, r) = (*cols, *rows);
                let col_ty = MslType::Vec(ScalarKind::Float, r);
                let col_spv = self.lower_type(&col_ty, false)?;
                let cond_v = self.coerce(cond, &MslType::Vec(ScalarKind::Bool, r))?;
                let mut out_cols = Vec::with_capacity(c as usize);
                for i in 0..c {
                    let tc = self.spv.emit_res(OP_COMPOSITE_EXTRACT, col_spv, &[true_v.id, i]);
                    let fc = self.spv.emit_res(OP_COMPOSITE_EXTRACT, col_spv, &[false_v.id, i]);
                    out_cols.push(self.spv.emit_res(OP_SELECT, col_spv, &[cond_v.id, tc, fc]));
                }
                let mty = self.lower_type(&true_v.ty, false)?;
                let id = self.spv.emit_res(OP_COMPOSITE_CONSTRUCT, mty, &out_cols);
                Ok(Val { id, ty: true_v.ty })
            }
            _ => {
                let cb = self.coerce(cond, &MslType::Bool)?;
                let spv_ty = self.lower_type(&true_v.ty, false)?;
                let tmp = self.spv.local_var(spv_ty);
                let then_lbl = self.spv.alloc_id();
                let else_lbl = self.spv.alloc_id();
                let merge_lbl = self.spv.alloc_id();
                self.spv.emit(OP_SELECTION_MERGE, &[merge_lbl, 0]);
                self.spv.emit(OP_BRANCH_CONDITIONAL, &[cb.id, then_lbl, else_lbl]);
                self.spv.label(then_lbl);
                self.spv.emit(OP_STORE, &[tmp, true_v.id]);
                self.spv.emit(OP_BRANCH, &[merge_lbl]);
                self.spv.label(else_lbl);
                self.spv.emit(OP_STORE, &[tmp, false_v.id]);
                self.spv.emit(OP_BRANCH, &[merge_lbl]);
                self.spv.label(merge_lbl);
                let id = self.spv.emit_res(OP_LOAD, spv_ty, &[tmp]);
                Ok(Val { id, ty: true_v.ty })
            }
        }
    }

    fn resolve_texture_var(&self, expr: &Expr) -> Option<(u32, bool)> {
        match expr {
            Expr::Ident(name) => match self.vars.get(name)? {
                VarBinding::Texture { var_id, storage } => Some((*var_id, *storage)),
                VarBinding::SamplerWrapper { tex_var: Some(id), .. } => Some((*id, false)),
                _ => None,
            },
            Expr::Member(base, field) => {
                if let Expr::Ident(iname) = base.as_ref() {
                    if let Some(VarBinding::ClassInstance { fields, .. }) = self.vars.get(iname) {
                        return match fields.get(field)? {
                            VarBinding::Texture { var_id, storage } => Some((*var_id, *storage)),
                            VarBinding::SamplerWrapper { tex_var: Some(id), .. } => Some((*id, false)),
                            _ => None,
                        };
                    }
                }
                None
            }
            _ => None,
        }
    }

    /// Coerce 1D, 2D, 3D, or `(1D, layer)` texture coordinates into an `ivec2` SPIR-V value ID.
    fn coerce_tex_coord_2d(&mut self, coord_args: &[Expr]) -> Result<u32, String> {
        let i32_ty = self.spv.ty_int(32, true);
        let ivec2_ty = self.spv.ty_vec(i32_ty, 2);
        let Some(first) = coord_args.first() else {
            let z = self.spv.const_i32(0);
            return Ok(self.spv.const_composite(ivec2_ty, &[z, z]));
        };
        let cv = self.eval_expr_typed(first, None)?;
        match cv.ty {
            MslType::Int | MslType::Uint | MslType::Float | MslType::Bool => {
                let x = self.coerce(cv, &MslType::Int)?.id;
                let y = if let Some(second) = coord_args.get(1) {
                    let yv = self.eval_expr_typed(second, Some(&MslType::Int))?;
                    self.coerce(yv, &MslType::Int)?.id
                } else {
                    self.spv.const_i32(0)
                };
                Ok(self.spv.emit_res(OP_COMPOSITE_CONSTRUCT, ivec2_ty, &[x, y]))
            }
            MslType::Vec(_, 2) => Ok(self.coerce(cv, &MslType::Vec(ScalarKind::Int, 2))?.id),
            MslType::Vec(sk, n) if n >= 3 => {
                let v2_ty = self.lower_type(&MslType::Vec(sk, 2), false)?;
                let v2_raw = self.spv.emit_res(OP_VECTOR_SHUFFLE, v2_ty, &[cv.id, cv.id, 0, 1]);
                Ok(self
                    .coerce(Val { id: v2_raw, ty: MslType::Vec(sk, 2) }, &MslType::Vec(ScalarKind::Int, 2))?
                    .id)
            }
            _ => {
                let z = self.spv.const_i32(0);
                Ok(self.spv.const_composite(ivec2_ty, &[z, z]))
            }
        }
    }

    fn eval_method_call(&mut self, recv: &Expr, method: &str, args: &[Expr]) -> Result<Val, String> {
        // 1. Method call on a class instance (`vertex_shader_instance.main()`)
        if let Expr::Ident(recv_name) = recv {
            if let Some(VarBinding::ClassInstance { class_name, fields }) = self.vars.get(recv_name).cloned() {
                let mdef = self
                    .unit
                    .classes
                    .get(&class_name)
                    .and_then(|c| c.methods.iter().find(|m| m.name == method))
                    .cloned()
                    .ok_or_else(|| format!("class `{class_name}` has no method `{method}`"))?;
                let saved_vars = self.vars.clone();
                for (fname, fbind) in fields {
                    self.vars.insert(fname, fbind);
                }
                let res = self.inline_func_def(&mdef, args, Some(class_name));
                self.vars = saved_vars;
                return res;
            }
        }

        // 2. Texture method call (`tex.sample`, `tex.read`, `tex.write`, `tex.get_width`, `tex.get_height`)
        let Some((tex_var, storage)) = self.resolve_texture_var(recv) else {
            return Err(format!("receiver is not a texture or class instance for `.{method}()`"));
        };
        let f32_ty = self.spv.ty_float(32);
        let vec4_ty = self.spv.ty_vec(f32_ty, 4);
        let img_ty = self.spv.ty_image_2d(f32_ty, storage);
        let img_val = self.spv.emit_res(OP_LOAD, img_ty, &[tex_var]);

        match method {
            "sample" => {
                let samp_var = match args.first() {
                    Some(Expr::Ident(sname)) => match self.vars.get(sname) {
                        Some(VarBinding::Sampler { var_id }) => *var_id,
                        _ => return Err(format!("`{sname}` is not a sampler")),
                    },
                    Some(Expr::Member(obj, field)) => match obj.as_ref() {
                        Expr::Ident(iname) => match self.vars.get(iname) {
                            Some(VarBinding::ClassInstance { fields, .. }) => match fields.get(field) {
                                Some(VarBinding::Sampler { var_id }) => *var_id,
                                _ => return Err(format!("`{iname}.{field}` is not a sampler")),
                            },
                            _ => return Err("texture.sample() expects sampler as first argument".into()),
                        },
                        _ => return Err("texture.sample() expects sampler as first argument".into()),
                    },
                    Some(Expr::Call(sname, _)) if sname == "sampler" => {
                        self.alloc_constexpr_sampler()
                    }
                    _ => return Err("texture.sample() expects sampler as first argument".into()),
                };
                let uv_v = self.eval_expr_typed(&args[1], Some(&MslType::Vec(ScalarKind::Float, 2)))?;
                let uv = self.coerce(uv_v, &MslType::Vec(ScalarKind::Float, 2))?;
                let samp_ty = self.spv.ty_sampler();
                let samp_val = self.spv.emit_res(OP_LOAD, samp_ty, &[samp_var]);
                let simg_ty = self.spv.ty_sampled_image(img_ty);
                let combined = self.spv.emit_res(OP_SAMPLED_IMAGE, simg_ty, &[img_val, samp_val]);
                let explicit_lod = match args.get(2) {
                    Some(Expr::Call(lname, largs)) if lname == "level" && !largs.is_empty() => {
                        let lv = self.eval_expr_typed(&largs[0], Some(&MslType::Float))?;
                        Some(self.coerce(lv, &MslType::Float)?.id)
                    }
                    _ => None,
                };
                let lod_bias = match args.get(2) {
                    Some(Expr::Call(lname, largs)) if lname == "bias" && !largs.is_empty() => {
                        let bv = self.eval_expr_typed(&largs[0], Some(&MslType::Float))?;
                        Some(self.coerce(bv, &MslType::Float)?.id)
                    }
                    _ => None,
                };
                let id = if let Some(lod_id) = explicit_lod {
                    self.spv.emit_res(OP_IMAGE_SAMPLE_EXPLICIT_LOD, vec4_ty, &[combined, uv.id, 0x2, lod_id])
                } else if self.stage == ShaderStage::Fragment {
                    if let Some(bias_id) = lod_bias {
                        self.spv.emit_res(OP_IMAGE_SAMPLE_IMPLICIT_LOD, vec4_ty, &[combined, uv.id, 0x1, bias_id])
                    } else {
                        self.spv.emit_res(OP_IMAGE_SAMPLE_IMPLICIT_LOD, vec4_ty, &[combined, uv.id])
                    }
                } else {
                    let lod0 = self.spv.const_f32(0.0);
                    self.spv.emit_res(OP_IMAGE_SAMPLE_EXPLICIT_LOD, vec4_ty, &[combined, uv.id, 0x2, lod0])
                };
                Ok(Val { id, ty: MslType::Vec(ScalarKind::Float, 4) })
            }
            "read" => {
                let coord = self.coerce_tex_coord_2d(args)?;
                let id = if storage {
                    self.spv.emit_res(OP_IMAGE_READ, vec4_ty, &[img_val, coord])
                } else {
                    let lod0 = self.spv.const_i32(0);
                    self.spv.emit_res(OP_IMAGE_FETCH, vec4_ty, &[img_val, coord, 0x2, lod0])
                };
                Ok(Val { id, ty: MslType::Vec(ScalarKind::Float, 4) })
            }
            "write" => {
                let val_v = self.eval_expr_typed(&args[0], Some(&MslType::Vec(ScalarKind::Float, 4)))?;
                let val = self.coerce(val_v, &MslType::Vec(ScalarKind::Float, 4))?;
                let coord = self.coerce_tex_coord_2d(&args[1..])?;
                self.spv.emit(OP_IMAGE_WRITE, &[img_val, coord, val.id]);
                Ok(Val { id: self.spv.const_u32(0), ty: MslType::Void })
            }
            "get_width" | "get_height" => {
                self.spv.require_image_query();
                let u32_ty = self.spv.ty_int(32, false);
                let uvec2_ty = self.spv.ty_vec(u32_ty, 2);
                let sz = if storage {
                    self.spv.emit_res(OP_IMAGE_QUERY_SIZE, uvec2_ty, &[img_val])
                } else {
                    let lod0 = self.spv.const_i32(0);
                    self.spv.emit_res(OP_IMAGE_QUERY_SIZE_LOD, uvec2_ty, &[img_val, lod0])
                };
                let comp = if method == "get_width" { 0 } else { 1 };
                let id = self.spv.emit_res(OP_COMPOSITE_EXTRACT, u32_ty, &[sz, comp]);
                Ok(Val { id, ty: MslType::Uint })
            }
            _ => Err(format!("unsupported texture method `.{method}()`")),
        }
    }
}

fn scalar_to_type(sk: ScalarKind) -> MslType {
    match sk {
        ScalarKind::Bool => MslType::Bool,
        ScalarKind::Int => MslType::Int,
        ScalarKind::Uint => MslType::Uint,
        ScalarKind::Float => MslType::Float,
    }
}

fn is_scalar(ty: &MslType) -> bool {
    matches!(ty, MslType::Bool | MslType::Int | MslType::Uint | MslType::Float)
}

fn is_float_type(ty: &MslType) -> bool {
    matches!(ty, MslType::Float | MslType::Vec(ScalarKind::Float, _) | MslType::Mat(_, _))
}

fn is_uint_type(ty: &MslType) -> bool {
    matches!(ty, MslType::Uint | MslType::Vec(ScalarKind::Uint, _))
}

fn is_int_type(ty: &MslType) -> bool {
    matches!(ty, MslType::Int | MslType::Uint | MslType::Vec(ScalarKind::Int | ScalarKind::Uint, _))
}

fn swizzle_index(b: u8) -> Option<u32> {
    match b {
        b'x' | b'r' | b's' => Some(0),
        b'y' | b'g' | b't' => Some(1),
        b'z' | b'b' | b'p' => Some(2),
        b'w' | b'a' | b'q' => Some(3),
        _ => None,
    }
}
