//! MSL semantic analysis, template instantiation, Metal stdlib lowering, and
//! SPIR-V 1.5 code generation.

#![allow(dead_code, unused_variables)]

use super::ast::*;
use super::types::*;
use crate::frameworks::metal::abi::{CompiledFunc, ConstVal, FuncConstDecl, Stage, VertexAttr};
use crate::frameworks::metal::gpu::{B_SAMPLED, B_SAMPLER, B_STORAGE};
use crate::frameworks::metal::spirv_builder::*;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

const OP_SPEC_CONSTANT: u32 = 50;
const OP_EXECUTION_MODE_ID: u32 = 331;
const EM_LOCAL_SIZE_ID: u32 = 38;
const DEC_SPEC_ID: u32 = 1;

#[derive(Clone, Debug)]
struct Val {
    id: u32,
    ty: Ty,
}

#[derive(Clone, Debug)]
enum LVal {
    /// Function/Private/Workgroup SPIR-V pointer (`ptr_id` points to `ty`).
    Local(u32, Ty),
    /// 64-bit BDA byte address (`addr_id: u64`) pointing to `ty` in PhysicalStorageBuffer.
    Bda(u32, Ty),
    /// Vector swizzle write target (e.g. `v.xy = ...`).
    Swizzle(Box<LVal>, Vec<u8>),
    /// Dynamic vector component write target (`v[i] = ...`).
    VecElem(Box<LVal>, u32, Scalar),
    /// Matrix column write target (`m[col] = ...`).
    MatCol(Box<LVal>, u32, Scalar, u8),
    /// Out-of-band `thread`/`threadgroup` pointer field inside a struct (e.g. `_mtl_sampler.texture`).
    StructPtr(u32, String, usize, Ty),
}

#[derive(Clone, Debug)]
enum Binding {
    /// Mutable local variable (`OpVariable Function`) holding `ty`.
    Local(u32, Ty),
    /// Direct BDA reference (`constant T&` or `device T&` parameter).
    BdaRef(u32, Ty),
    /// Immutable SSA value (builtins, texture/sampler handles, constants).
    Value(Val),
    /// Workgroup pointer (`threadgroup T*`).
    Workgroup(u32, Ty),
}

struct LoopCtx {
    cont_lbl: u32,
    break_lbl: u32,
}

struct InlineRetCtx {
    ret_var: Option<u32>,
    ret_ty: Ty,
    merge_lbl: u32,
}

struct StageOutVar {
    var_id: u32,
    ty: Ty,
    src_ty: Ty,
}

struct Emitter<'a> {
    unit: &'a mut Unit,
    b: SpvBuilder,
    stage: Stage,
    stage_slot: u32,
    scopes: Vec<HashMap<String, Binding>>,
    tsubs: HashMap<String, Ty>,
    tvals: HashMap<String, i64>,
    loops: Vec<LoopCtx>,
    inline_ret: Vec<InlineRetCtx>,
    /// Output global variables for entry-point return (either single var or struct field vars).
    entry_ret_ty: Ty,
    entry_out_single: Option<StageOutVar>,
    entry_out_fields: Vec<(usize, StageOutVar)>,
    /// Reflected metadata
    vertex_attrs: Vec<VertexAttr>,
    func_consts: Vec<FuncConstDecl>,
    buffers_used: Vec<u32>,
    textures_used: Vec<u32>,
    samplers_used: Vec<u32>,
    /// Cached SPIR-V builtin input globals.
    builtins: HashMap<u32, (u32, Ty)>,
    /// Cached module-scope `threadgroup` variables.
    tg_globals: HashMap<String, (u32, Ty)>,
    /// Recursion depth guard for inlining.
    inline_depth: u32,
    /// Out-of-band tracking for `thread`/`threadgroup` pointers stored inside MSL structs (e.g. Tint's `tint_module_vars_struct`).
    val_struct_ptrs: HashMap<u32, HashMap<usize, Val>>,
    struct_ptrs: HashMap<(String, usize), Val>,
    /// SPIR-V pointer SSA IDs whose storage class is `SC_WORKGROUP` (rather than `SC_FUNCTION`).
    workgroup_ptrs: std::collections::HashSet<u32>,
    /// Undo log per lexical scope for local `constexpr`/`const` integer values inserted into `tvals`.
    tval_undo: Vec<Vec<(String, Option<i64>)>>,
}

impl Unit {
    pub fn compile_entry(&mut self, entry_name: &str) -> Result<CompiledFunc, String> {
        let fd = self
            .funcs
            .get(entry_name)
            .and_then(|list| list.iter().find(|f| f.stage.is_some() && f.body.is_some()))
            .cloned()
            .ok_or_else(|| format!("MSL entry point '{entry_name}' not found"))?;

        let stage = match fd.stage.as_deref() {
            Some("vertex") => Stage::Vertex,
            Some("fragment") => Stage::Fragment,
            Some("kernel") => Stage::Compute,
            other => return Err(format!("unknown stage '{other:?}' on '{entry_name}'")),
        };
        let stage_slot = if stage == Stage::Fragment { 1 } else { 0 };
        let entry_ret_ty = self.resolve_type(&fd.ret, &HashMap::new())?;
        if let Ty::Struct(ref sn) = entry_ret_ty {
            let _ = self.resolve_struct(sn, &HashMap::new());
        }

        let mut em = Emitter {
            unit: self,
            b: SpvBuilder::new(true),
            stage,
            stage_slot,
            scopes: vec![HashMap::new()],
            tsubs: HashMap::new(),
            tvals: HashMap::new(),
            loops: Vec::new(),
            inline_ret: Vec::new(),
            entry_ret_ty: entry_ret_ty.clone(),
            entry_out_single: None,
            entry_out_fields: Vec::new(),
            vertex_attrs: Vec::new(),
            func_consts: Vec::new(),
            buffers_used: Vec::new(),
            textures_used: Vec::new(),
            samplers_used: Vec::new(),
            builtins: HashMap::new(),
            tg_globals: HashMap::new(),
            inline_depth: 0,
            val_struct_ptrs: HashMap::new(),
            struct_ptrs: HashMap::new(),
            workgroup_ptrs: std::collections::HashSet::new(),
            tval_undo: vec![Vec::new()],
        };

        // Collect function constants metadata.
        let fcs: Vec<(String, u32)> = em.unit.defined_func_consts.iter().map(|(k, (idx, _))| (k.clone(), *idx)).collect();
        for (name, idx) in fcs {
            em.func_consts.push(FuncConstDecl { name, index: idx, data_type: 0, required: false });
        }

        // Declare stage output globals before beginning the entry function.
        em.setup_entry_outputs()?;

        let void_t = em.b.ty_void();
        let fn_t = em.b.ty_fn(void_t, &[]);
        let main_id = em.b.id();

        em.b.begin_fn(main_id, void_t, fn_t, &[]);
        let entry_lbl = em.b.id();
        em.b.label(entry_lbl);

        // Bind entry point parameters.
        em.bind_entry_params(&fd)?;

        // Emit entry body.
        if let Some(body) = &fd.body {
            em.emit_stmt(body)?;
        }
        if !em.b.block_terminated {
            em.b.inst_void(OP_RETURN, &[]);
        }
        em.b.end_fn();

        // Emit EntryPoint & ExecutionMode.
        em.b.entry_point(stage.spirv_exec_model(), main_id, "main");
        match stage {
            Stage::Fragment => em.b.exec_mode(main_id, EM_ORIGIN_UPPER_LEFT, &[]),
            Stage::Compute => em.b.local_size_spec(main_id, [1, 1, 1]),
            Stage::Vertex => {}
        }

        Ok(CompiledFunc {
            name: entry_name.to_string(),
            stage,
            spirv: em.b.finish(),
            local_size: [0, 0, 0],
            bindless: true,
            vertex_attrs: em.vertex_attrs,
            func_consts: em.func_consts,
            buffers_used: em.buffers_used,
            textures_used: em.textures_used,
            samplers_used: em.samplers_used,
        })
    }
}

impl<'a> Emitter<'a> {
    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
        self.tval_undo.push(Vec::new());
    }
    fn pop_scope(&mut self) {
        self.scopes.pop();
        if let Some(undo) = self.tval_undo.pop() {
            for (k, prev) in undo.into_iter().rev() {
                if let Some(v) = prev {
                    self.tvals.insert(k, v);
                } else {
                    self.tvals.remove(&k);
                }
            }
        }
    }
    fn bind_const_local(&mut self, name: String, val: i64) {
        let prev = self.tvals.insert(name.clone(), val);
        if let Some(u) = self.tval_undo.last_mut() {
            u.push((name, prev));
        }
    }
    fn bind(&mut self, name: String, b: Binding) {
        if let Some(s) = self.scopes.last_mut() {
            s.insert(name, b);
        }
    }
    fn lookup(&self, name: &str) -> Option<Binding> {
        for s in self.scopes.iter().rev() {
            if let Some(b) = s.get(name) {
                return Some(b.clone());
            }
        }
        None
    }

    fn resolve_ty(&mut self, te: &TypeExpr) -> Result<Ty, String> {
        let t = self.unit.resolve_type_with_vals(te, &self.tsubs, &self.tvals)?;
        if let Ty::Struct(ref sn) = t {
            let _ = self.unit.resolve_struct(sn, &self.tsubs);
        }
        Ok(t)
    }

    fn ptr_sc(&self, ptr: u32) -> u32 {
        if self.workgroup_ptrs.contains(&ptr) { SC_WORKGROUP } else { SC_FUNCTION }
    }

    fn access_chain(&mut self, base: u32, elem_spv: u32, indices: &[u32]) -> u32 {
        let sc = self.ptr_sc(base);
        let pt = self.b.ty_ptr(sc, elem_spv);
        let mut ops = Vec::with_capacity(1 + indices.len());
        ops.push(base);
        ops.extend_from_slice(indices);
        let p = self.b.inst(OP_ACCESS_CHAIN, pt, &ops);
        if sc == SC_WORKGROUP {
            self.workgroup_ptrs.insert(p);
        }
        p
    }

    fn attr_int(&self, attrs: &[Attr], name: &str) -> Option<u32> {
        let a = attrs.iter().find(|a| a.name == name)?;
        let e = a.args.first()?;
        if let Some(v) = self.unit.eval_const_i64(e, &HashMap::new()) {
            return Some(v as u32);
        }
        let mut fc_defaults = HashMap::new();
        for (k, (_, cv)) in &self.unit.defined_func_consts {
            if cv.is_none() {
                fc_defaults.insert(k.clone(), 0i64);
            }
        }
        self.unit.eval_const_i64(e, &fc_defaults).map(|v| v as u32)
    }

    fn has_attr(attrs: &[Attr], name: &str) -> bool {
        attrs.iter().any(|a| a.name == name)
    }

    fn apply_interp_decorations(&mut self, var: u32, attrs: &[Attr], ty: &Ty) {
        if Self::has_attr(attrs, "flat") || ty.scalar().map(|s| s.is_int()).unwrap_or(false) {
            self.b.decorate(var, DEC_FLAT, &[]);
        } else if Self::has_attr(attrs, "center_no_perspective") || Self::has_attr(attrs, "centroid_no_perspective") || Self::has_attr(attrs, "sample_no_perspective") {
            self.b.decorate(var, DEC_NO_PERSPECTIVE, &[]);
        }
        if Self::has_attr(attrs, "centroid_perspective") || Self::has_attr(attrs, "centroid_no_perspective") {
            self.b.decorate(var, DEC_CENTROID, &[]);
        }
        if Self::has_attr(attrs, "sample_perspective") || Self::has_attr(attrs, "sample_no_perspective") {
            self.b.decorate(var, DEC_SAMPLE, &[]);
        }
    }

    fn setup_entry_outputs(&mut self) -> Result<(), String> {
        let ret_ty = self.entry_ret_ty.clone();
        if ret_ty == Ty::Void || self.stage == Stage::Compute {
            return Ok(());
        }
        match self.stage {
            Stage::Vertex => match &ret_ty {
                Ty::Struct(sname) => {
                    let si = self.unit.resolve_struct(sname, &HashMap::new())?;
                    let mut loc = 0u32;
                    for (fi, f) in si.fields.iter().enumerate() {
                        let out_ty = if Self::has_attr(&f.attrs, "render_target_array_index")
                            || Self::has_attr(&f.attrs, "viewport_array_index")
                        {
                            Ty::Scalar(Scalar::I32)
                        } else {
                            f.ty.clone()
                        };
                        let spv_t = self.unit.spv_ty(&mut self.b, &out_ty);
                        let pty = self.b.ty_ptr(SC_OUTPUT, spv_t);
                        let var = self.b.global(pty, SC_OUTPUT);
                        if Self::has_attr(&f.attrs, "position") {
                            self.b.decorate(var, DEC_BUILTIN, &[BI_POSITION]);
                        } else if Self::has_attr(&f.attrs, "point_size") {
                            self.b.decorate(var, DEC_BUILTIN, &[BI_POINT_SIZE]);
                        } else if Self::has_attr(&f.attrs, "clip_distance") {
                            self.b.cap(CAP_CLIP_DISTANCE);
                            self.b.decorate(var, DEC_BUILTIN, &[BI_CLIP_DISTANCE]);
                        } else if Self::has_attr(&f.attrs, "render_target_array_index") {
                            self.b.cap(CAP_SHADER_LAYER);
                            self.b.decorate(var, DEC_BUILTIN, &[BI_LAYER]);
                        } else if Self::has_attr(&f.attrs, "viewport_array_index") {
                            self.b.cap(CAP_MULTI_VIEWPORT);
                            self.b.cap(CAP_SHADER_VIEWPORT_INDEX);
                            self.b.decorate(var, DEC_BUILTIN, &[BI_VIEWPORT_INDEX]);
                        } else {
                            let l = self.attr_int(&f.attrs, "user").unwrap_or_else(|| {
                                let cur = loc;
                                loc += 1;
                                cur
                            });
                            self.b.decorate(var, DEC_LOCATION, &[l]);
                            self.apply_interp_decorations(var, &f.attrs, &out_ty);
                        }
                        self.entry_out_fields.push((fi, StageOutVar { var_id: var, ty: out_ty, src_ty: f.ty.clone() }));
                    }
                }
                _ => {
                    let spv_t = self.unit.spv_ty(&mut self.b, &ret_ty);
                    let pty = self.b.ty_ptr(SC_OUTPUT, spv_t);
                    let var = self.b.global(pty, SC_OUTPUT);
                    self.b.decorate(var, DEC_BUILTIN, &[BI_POSITION]);
                    self.entry_out_single = Some(StageOutVar { var_id: var, ty: ret_ty.clone(), src_ty: ret_ty });
                }
            },
            Stage::Fragment => match &ret_ty {
                Ty::Struct(sname) => {
                    let si = self.unit.resolve_struct(sname, &HashMap::new())?;
                    let mut color_loc = 0u32;
                    for (fi, f) in si.fields.iter().enumerate() {
                        let spv_t = self.unit.spv_ty(&mut self.b, &f.ty);
                        let pty = self.b.ty_ptr(SC_OUTPUT, spv_t);
                        let var = self.b.global(pty, SC_OUTPUT);
                        if Self::has_attr(&f.attrs, "depth") {
                            self.b.decorate(var, DEC_BUILTIN, &[BI_FRAG_DEPTH]);
                        } else {
                            let l = self.attr_int(&f.attrs, "color").unwrap_or_else(|| {
                                let cur = color_loc;
                                color_loc += 1;
                                cur
                            });
                            self.b.decorate(var, DEC_LOCATION, &[l]);
                        }
                        self.entry_out_fields.push((fi, StageOutVar { var_id: var, ty: f.ty.clone(), src_ty: f.ty.clone() }));
                    }
                }
                _ => {
                    let spv_t = self.unit.spv_ty(&mut self.b, &ret_ty);
                    let pty = self.b.ty_ptr(SC_OUTPUT, spv_t);
                    let var = self.b.global(pty, SC_OUTPUT);
                    self.b.decorate(var, DEC_LOCATION, &[0]);
                    self.entry_out_single = Some(StageOutVar { var_id: var, ty: ret_ty.clone(), src_ty: ret_ty });
                }
            },
            Stage::Compute => {}
        }
        Ok(())
    }

    fn load_builtin(&mut self, bi: u32, raw_ty: Ty) -> Val {
        if matches!(bi, BI_SUBGROUP_SIZE | BI_SUBGROUP_LOCAL_INVOCATION_ID | BI_SUBGROUP_ID) {
            self.b.cap(CAP_GROUP_NON_UNIFORM);
        }
        if matches!(bi, BI_BASE_VERTEX | BI_BASE_INSTANCE) {
            self.b.cap(CAP_DRAW_PARAMETERS);
        }
        if bi == BI_LAYER {
            self.b.cap(CAP_SHADER_LAYER);
        }
        if bi == BI_VIEWPORT_INDEX {
            self.b.cap(CAP_MULTI_VIEWPORT);
        }
        let (var_id, ty) = if let Some(v) = self.builtins.get(&bi) {
            v.clone()
        } else {
            let st = self.unit.spv_ty(&mut self.b, &raw_ty);
            let pt = self.b.ty_ptr(SC_INPUT, st);
            let var = self.b.global(pt, SC_INPUT);
            self.b.decorate(var, DEC_BUILTIN, &[bi]);
            if self.stage == Stage::Fragment && raw_ty.scalar().map(|s| s.is_int()).unwrap_or(false) {
                self.b.decorate(var, DEC_FLAT, &[]);
            }
            self.builtins.insert(bi, (var, raw_ty.clone()));
            (var, raw_ty)
        };
        let st = self.unit.spv_ty(&mut self.b, &ty);
        let id = self.b.inst(OP_LOAD, st, &[var_id]);
        Val { id, ty }
    }

    fn bind_entry_params(&mut self, fd: &FuncDecl) -> Result<(), String> {
        let mut next_loc = 0u32;
        for p in &fd.params {
            let pname = p.name.clone().unwrap_or_default();
            let pty = self.resolve_ty(&p.ty)?;

            // [[buffer(n)]]
            if let Some(n) = self.attr_int(&p.attrs, "buffer") {
                if !self.buffers_used.contains(&n) {
                    self.buffers_used.push(n);
                }
                let bda = self.b.load_stage_buffer_bda(self.stage_slot, n);
                match &pty {
                    Ty::Ptr(Space::Device | Space::Constant, inner) => {
                        let u64t = self.b.ty_int(64, 0);
                        let lv = self.b.fn_var(u64t);
                        self.b.inst_void(OP_STORE, &[lv, bda]);
                        self.bind(pname, Binding::Local(lv, pty));
                    }
                    Ty::Ref(Space::Device | Space::Constant, inner) => {
                        self.bind(pname, Binding::BdaRef(bda, (**inner).clone()));
                    }
                    _ => {
                        let val = self.load_from_bda(bda, &pty)?;
                        let st = self.unit.spv_ty(&mut self.b, &pty);
                        let lv = self.b.fn_var(st);
                        self.b.inst_void(OP_STORE, &[lv, val.id]);
                        self.bind(pname, Binding::Local(lv, pty));
                    }
                }
                continue;
            }
            // [[texture(n)]]
            if let Some(n) = self.attr_int(&p.attrs, "texture") {
                if !self.textures_used.contains(&n) {
                    self.textures_used.push(n);
                }
                let slot = self.b.load_stage_texture_slot(self.stage_slot, n);
                self.bind(pname, Binding::Value(Val { id: slot, ty: pty }));
                continue;
            }
            // [[sampler(n)]]
            if let Some(n) = self.attr_int(&p.attrs, "sampler") {
                if !self.samplers_used.contains(&n) {
                    self.samplers_used.push(n);
                }
                let slot = self.b.load_stage_sampler_slot(self.stage_slot, n);
                self.bind(pname, Binding::Value(Val { id: slot, ty: pty }));
                continue;
            }
            // [[threadgroup(n)]]
            if let Some(_n) = self.attr_int(&p.attrs, "threadgroup") {
                let inner = match &pty {
                    Ty::Ptr(_, i) | Ty::Ref(_, i) => (**i).clone(),
                    other => other.clone(),
                };
                let elem_spv = self.unit.spv_ty(&mut self.b, &inner);
                let arr_ty = self.b.ty_array(elem_spv, 1024, None);
                let p_arr = self.b.ty_ptr(SC_WORKGROUP, arr_ty);
                let wg_var = self.b.global(p_arr, SC_WORKGROUP);
                self.workgroup_ptrs.insert(wg_var);
                self.bind(pname, Binding::Workgroup(wg_var, inner));
                continue;
            }
            // [[stage_in]]
            if Self::has_attr(&p.attrs, "stage_in") {
                if let Ty::Struct(sname) = &pty {
                    let si = self.unit.resolve_struct(sname, &HashMap::new())?;
                    let mut field_vals = Vec::with_capacity(si.fields.len());
                    for f in &si.fields {
                        let v = if self.stage == Stage::Vertex {
                            let loc = self.attr_int(&f.attrs, "attribute").unwrap_or_else(|| {
                                let cur = next_loc;
                                next_loc += 1;
                                cur
                            });
                            self.vertex_attrs.push(VertexAttr { name: f.name.clone(), index: loc, data_type: 0 });
                            let st = self.unit.spv_ty(&mut self.b, &f.ty);
                            let pt = self.b.ty_ptr(SC_INPUT, st);
                            let var = self.b.global(pt, SC_INPUT);
                            self.b.decorate(var, DEC_LOCATION, &[loc]);
                            self.b.inst(OP_LOAD, st, &[var])
                        } else if Self::has_attr(&f.attrs, "position") {
                            let fc = self.load_builtin(BI_FRAG_COORD, Ty::vec(Scalar::F32, 4));
                            self.coerce_val(fc, &f.ty)?.id
                        } else if Self::has_attr(&f.attrs, "point_coord") {
                            let pc = self.load_builtin(BI_POINT_COORD, Ty::vec(Scalar::F32, 2));
                            self.coerce_val(pc, &f.ty)?.id
                        } else if Self::has_attr(&f.attrs, "front_facing") {
                            let ff = self.load_builtin(BI_FRONT_FACING, Ty::Scalar(Scalar::Bool));
                            self.coerce_val(ff, &f.ty)?.id
                        } else if Self::has_attr(&f.attrs, "render_target_array_index") {
                            let ly = self.load_builtin(BI_LAYER, Ty::Scalar(Scalar::I32));
                            self.coerce_val(ly, &f.ty)?.id
                        } else if Self::has_attr(&f.attrs, "viewport_array_index") {
                            let vp = self.load_builtin(BI_VIEWPORT_INDEX, Ty::Scalar(Scalar::I32));
                            self.coerce_val(vp, &f.ty)?.id
                        } else {
                            let loc = self.attr_int(&f.attrs, "user").unwrap_or_else(|| {
                                let cur = next_loc;
                                next_loc += 1;
                                cur
                            });
                            let st = self.unit.spv_ty(&mut self.b, &f.ty);
                            let pt = self.b.ty_ptr(SC_INPUT, st);
                            let var = self.b.global(pt, SC_INPUT);
                            self.b.decorate(var, DEC_LOCATION, &[loc]);
                            self.apply_interp_decorations(var, &f.attrs, &f.ty);
                            self.b.inst(OP_LOAD, st, &[var])
                        };
                        field_vals.push(v);
                    }
                    let st = self.unit.spv_ty(&mut self.b, &pty);
                    let comp = if field_vals.is_empty() {
                        self.b.const_null(st)
                    } else {
                        self.b.inst(OP_COMPOSITE_CONSTRUCT, st, &field_vals)
                    };
                    let lv = self.b.fn_var(st);
                    self.b.inst_void(OP_STORE, &[lv, comp]);
                    self.bind(pname, Binding::Local(lv, pty));
                    continue;
                } else {
                    let st = self.unit.spv_ty(&mut self.b, &pty);
                    let pt = self.b.ty_ptr(SC_INPUT, st);
                    let var = self.b.global(pt, SC_INPUT);
                    self.b.decorate(var, DEC_LOCATION, &[next_loc]);
                    next_loc += 1;
                    let v = self.b.inst(OP_LOAD, st, &[var]);
                    self.bind(pname, Binding::Value(Val { id: v, ty: pty }));
                    continue;
                }
            }
            // Builtin attributes
            let bi_val: Option<Val> = if Self::has_attr(&p.attrs, "vertex_id") {
                Some(self.load_builtin(BI_VERTEX_INDEX, Ty::Scalar(Scalar::U32)))
            } else if Self::has_attr(&p.attrs, "instance_id") {
                Some(self.load_builtin(BI_INSTANCE_INDEX, Ty::Scalar(Scalar::U32)))
            } else if Self::has_attr(&p.attrs, "base_vertex") {
                Some(self.load_builtin(BI_BASE_VERTEX, Ty::Scalar(Scalar::U32)))
            } else if Self::has_attr(&p.attrs, "base_instance") {
                Some(self.load_builtin(BI_BASE_INSTANCE, Ty::Scalar(Scalar::U32)))
            } else if Self::has_attr(&p.attrs, "position") {
                Some(self.load_builtin(BI_FRAG_COORD, Ty::vec(Scalar::F32, 4)))
            } else if Self::has_attr(&p.attrs, "front_facing") {
                Some(self.load_builtin(BI_FRONT_FACING, Ty::Scalar(Scalar::Bool)))
            } else if Self::has_attr(&p.attrs, "point_coord") {
                Some(self.load_builtin(BI_POINT_COORD, Ty::vec(Scalar::F32, 2)))
            } else if Self::has_attr(&p.attrs, "sample_id") {
                Some(self.load_builtin(BI_SAMPLE_ID, Ty::Scalar(Scalar::U32)))
            } else if Self::has_attr(&p.attrs, "primitive_id") {
                Some(self.load_builtin(BI_PRIMITIVE_ID, Ty::Scalar(Scalar::U32)))
            } else if Self::has_attr(&p.attrs, "render_target_array_index") {
                Some(self.load_builtin(BI_LAYER, Ty::Scalar(Scalar::I32)))
            } else if Self::has_attr(&p.attrs, "viewport_array_index") {
                Some(self.load_builtin(BI_VIEWPORT_INDEX, Ty::Scalar(Scalar::I32)))
            } else if Self::has_attr(&p.attrs, "thread_position_in_grid") {
                Some(self.load_builtin(BI_GLOBAL_INVOCATION_ID, Ty::vec(Scalar::U32, 3)))
            } else if Self::has_attr(&p.attrs, "thread_position_in_threadgroup") {
                Some(self.load_builtin(BI_LOCAL_INVOCATION_ID, Ty::vec(Scalar::U32, 3)))
            } else if Self::has_attr(&p.attrs, "threadgroup_position_in_grid") {
                Some(self.load_builtin(BI_WORKGROUP_ID, Ty::vec(Scalar::U32, 3)))
            } else if Self::has_attr(&p.attrs, "threadgroups_per_grid") {
                Some(self.load_builtin(BI_NUM_WORKGROUPS, Ty::vec(Scalar::U32, 3)))
            } else if Self::has_attr(&p.attrs, "threads_per_threadgroup") {
                Some(self.load_builtin(BI_WORKGROUP_SIZE, Ty::vec(Scalar::U32, 3)))
            } else if Self::has_attr(&p.attrs, "threads_per_grid") {
                let gx = self.b.load_push_u32(2);
                let gy = self.b.load_push_u32(3);
                let gz = self.b.load_push_u32(4);
                let u32t = self.b.ty_int(32, 0);
                let v3t = self.b.ty_vec(u32t, 3);
                let id = self.b.inst(OP_COMPOSITE_CONSTRUCT, v3t, &[gx, gy, gz]);
                Some(Val { id, ty: Ty::vec(Scalar::U32, 3) })
            } else if Self::has_attr(&p.attrs, "thread_index_in_threadgroup") {
                Some(self.load_builtin(BI_LOCAL_INVOCATION_INDEX, Ty::Scalar(Scalar::U32)))
            } else if Self::has_attr(&p.attrs, "thread_index_in_simdgroup") {
                Some(self.load_builtin(BI_SUBGROUP_LOCAL_INVOCATION_ID, Ty::Scalar(Scalar::U32)))
            } else if Self::has_attr(&p.attrs, "simdgroup_index_in_threadgroup") {
                Some(self.load_builtin(BI_SUBGROUP_ID, Ty::Scalar(Scalar::U32)))
            } else if Self::has_attr(&p.attrs, "threads_per_simdgroup") {
                Some(self.load_builtin(BI_SUBGROUP_SIZE, Ty::Scalar(Scalar::U32)))
            } else {
                None
            };
            if let Some(raw) = bi_val {
                let v = self.fit_vec_dims(raw, &pty)?;
                self.bind(pname, Binding::Value(v));
                continue;
            }
            // Fallback: zero-initialized local (preserve lvalue semantics for references)
            match &pty {
                Ty::Ref(Space::Device | Space::Constant, inner) => {
                    let z = self.b.const_u64(0);
                    self.bind(pname, Binding::BdaRef(z, (**inner).clone()));
                }
                Ty::Ref(_, inner) => {
                    let st = self.unit.spv_ty(&mut self.b, inner);
                    let lv = self.b.fn_var(st);
                    let z = self.b.const_null(st);
                    self.b.inst_void(OP_STORE, &[lv, z]);
                    self.bind(pname, Binding::Local(lv, (**inner).clone()));
                }
                _ => {
                    let st = self.unit.spv_ty(&mut self.b, &pty);
                    let z = self.b.const_null(st);
                    self.bind(pname, Binding::Value(Val { id: z, ty: pty }));
                }
            }
        }
        Ok(())
    }

    fn fit_vec_dims(&mut self, v: Val, target: &Ty) -> Result<Val, String> {
        let src_n = v.ty.vec_len();
        let dst_n = target.vec_len();
        if src_n == dst_n {
            return self.coerce_val(v, target);
        }
        if src_n > dst_n && dst_n >= 1 {
            let sc = v.ty.scalar().unwrap_or(Scalar::U32);
            let extracted = if dst_n == 1 {
                let st = sc.spv(&mut self.b);
                let id = self.b.inst(OP_COMPOSITE_EXTRACT, st, &[v.id, 0]);
                Val { id, ty: Ty::Scalar(sc) }
            } else {
                let st = sc.spv(&mut self.b);
                let vt = self.b.ty_vec(st, dst_n as u32);
                let mut ops = vec![v.id, v.id];
                for i in 0..dst_n as u32 { ops.push(i); }
                let id = self.b.inst(OP_VECTOR_SHUFFLE, vt, &ops);
                Val { id, ty: Ty::vec(sc, dst_n) }
            };
            return self.coerce_val(extracted, target);
        }
        self.coerce_val(v, target)
    }

    // ---- PhysicalStorageBuffer (BDA) recursive load / store ----

    fn load_from_bda(&mut self, addr_u64: u32, ty: &Ty) -> Result<Val, String> {
        let u64t = self.b.ty_int(64, 0);
        match ty {
            Ty::Scalar(sc) | Ty::Atomic(sc) => {
                if *sc == Scalar::Bool {
                    let u8t = self.b.ty_int(8, 0);
                    let pt = self.b.ty_ptr(SC_PHYSICAL_STORAGE_BUFFER, u8t);
                    let ptr = self.b.inst(OP_CONVERT_U_TO_PTR, pt, &[addr_u64]);
                    let raw = self.b.inst(OP_LOAD, u8t, &[ptr, 0x2, 1]);
                    let z = self.b.const_scalar(u8t, &[0]);
                    let bt = self.b.ty_bool();
                    let id = self.b.inst(OP_INOT_EQUAL, bt, &[raw, z]);
                    return Ok(Val { id, ty: Ty::Scalar(Scalar::Bool) });
                }
                let st = sc.spv(&mut self.b);
                let pt = self.b.ty_ptr(SC_PHYSICAL_STORAGE_BUFFER, st);
                let ptr = self.b.inst(OP_CONVERT_U_TO_PTR, pt, &[addr_u64]);
                let id = self.b.inst(OP_LOAD, st, &[ptr, 0x2, sc.bytes()]);
                Ok(Val { id, ty: Ty::Scalar(*sc) })
            }
            Ty::Vec(sc, n, packed) => {
                if *packed || *n == 3 {
                    // Load element-by-element to respect exact 12-byte packed_float3 / float3 layout.
                    let st = sc.spv(&mut self.b);
                    let pt = self.b.ty_ptr(SC_PHYSICAL_STORAGE_BUFFER, st);
                    let mut elems = Vec::with_capacity(*n as usize);
                    for i in 0..(*n as u32) {
                        let ea = if i == 0 {
                            addr_u64
                        } else {
                            let off = self.b.const_u64((i * sc.bytes()) as u64);
                            self.b.inst(OP_IADD, u64t, &[addr_u64, off])
                        };
                        let p = self.b.inst(OP_CONVERT_U_TO_PTR, pt, &[ea]);
                        elems.push(self.b.inst(OP_LOAD, st, &[p, 0x2, sc.bytes()]));
                    }
                    let vt = self.b.ty_vec(st, *n as u32);
                    let id = self.b.inst(OP_COMPOSITE_CONSTRUCT, vt, &elems);
                    Ok(Val { id, ty: ty.clone() })
                } else {
                    let st = sc.spv(&mut self.b);
                    let vt = self.b.ty_vec(st, *n as u32);
                    let pt = self.b.ty_ptr(SC_PHYSICAL_STORAGE_BUFFER, vt);
                    let ptr = self.b.inst(OP_CONVERT_U_TO_PTR, pt, &[addr_u64]);
                    let id = self.b.inst(OP_LOAD, vt, &[ptr, 0x2, sc.bytes()]);
                    Ok(Val { id, ty: ty.clone() })
                }
            }
            Ty::Mat(sc, cols, rows) => {
                let col_ty = Ty::vec(*sc, *rows);
                let col_stride = if *rows == 3 { sc.bytes() * 4 } else { sc.bytes() * (*rows as u32) };
                let mut cv = Vec::with_capacity(*cols as usize);
                for c in 0..(*cols as u32) {
                    let ca = if c == 0 {
                        addr_u64
                    } else {
                        let off = self.b.const_u64((c * col_stride) as u64);
                        self.b.inst(OP_IADD, u64t, &[addr_u64, off])
                    };
                    cv.push(self.load_from_bda(ca, &col_ty)?.id);
                }
                let mt = self.unit.spv_ty(&mut self.b, ty);
                let id = self.b.inst(OP_COMPOSITE_CONSTRUCT, mt, &cv);
                Ok(Val { id, ty: ty.clone() })
            }
            Ty::Array(el, n) => {
                let stride = align_up(self.unit.size_of(el), self.unit.align_of(el));
                let mut ev = Vec::with_capacity(*n as usize);
                for i in 0..*n {
                    let ea = if i == 0 {
                        addr_u64
                    } else {
                        let off = self.b.const_u64((i * stride) as u64);
                        self.b.inst(OP_IADD, u64t, &[addr_u64, off])
                    };
                    ev.push(self.load_from_bda(ea, el)?.id);
                }
                let at = self.unit.spv_ty(&mut self.b, ty);
                let id = self.b.inst(OP_COMPOSITE_CONSTRUCT, at, &ev);
                Ok(Val { id, ty: ty.clone() })
            }
            Ty::Struct(sname) => {
                let si = self.unit.resolve_struct(sname, &HashMap::new())?;
                let mut fvs = Vec::with_capacity(si.fields.len());
                for f in &si.fields {
                    let fa = if f.offset == 0 {
                        addr_u64
                    } else {
                        let off = self.b.const_u64(f.offset as u64);
                        self.b.inst(OP_IADD, u64t, &[addr_u64, off])
                    };
                    fvs.push(self.load_from_bda(fa, &f.ty)?.id);
                }
                let st = self.unit.spv_ty(&mut self.b, ty);
                let id = if fvs.is_empty() {
                    self.b.const_null(st)
                } else {
                    self.b.inst(OP_COMPOSITE_CONSTRUCT, st, &fvs)
                };
                Ok(Val { id, ty: ty.clone() })
            }
            Ty::Ptr(Space::Device | Space::Constant, _) | Ty::Ref(Space::Device | Space::Constant, _) => {
                let id = self.b.load_bda_u64(addr_u64);
                Ok(Val { id, ty: ty.clone() })
            }
            Ty::Texture { .. } | Ty::Sampler => {
                // Argument buffer encodes texture/sampler handle as u64 heap slot.
                let slot64 = self.b.load_bda_u64(addr_u64);
                let u32t = self.b.ty_int(32, 0);
                let id = self.b.inst(OP_U_CONVERT, u32t, &[slot64]);
                Ok(Val { id, ty: ty.clone() })
            }
            _ => {
                let st = self.unit.spv_ty(&mut self.b, ty);
                Ok(Val { id: self.b.const_null(st), ty: ty.clone() })
            }
        }
    }

    fn store_to_bda(&mut self, addr_u64: u32, val: Val, dst_ty: &Ty) -> Result<(), String> {
        let val = self.coerce_val(val, dst_ty)?;
        let u64t = self.b.ty_int(64, 0);
        match dst_ty {
            Ty::Scalar(sc) | Ty::Atomic(sc) => {
                if *sc == Scalar::Bool {
                    let u8t = self.b.ty_int(8, 0);
                    let one = self.b.const_scalar(u8t, &[1]);
                    let zero = self.b.const_scalar(u8t, &[0]);
                    let byte = self.b.inst(OP_SELECT, u8t, &[val.id, one, zero]);
                    let pt = self.b.ty_ptr(SC_PHYSICAL_STORAGE_BUFFER, u8t);
                    let ptr = self.b.inst(OP_CONVERT_U_TO_PTR, pt, &[addr_u64]);
                    self.b.inst_void(OP_STORE, &[ptr, byte, 0x2, 1]);
                    return Ok(());
                }
                let st = sc.spv(&mut self.b);
                let pt = self.b.ty_ptr(SC_PHYSICAL_STORAGE_BUFFER, st);
                let ptr = self.b.inst(OP_CONVERT_U_TO_PTR, pt, &[addr_u64]);
                self.b.inst_void(OP_STORE, &[ptr, val.id, 0x2, sc.bytes()]);
            }
            Ty::Vec(sc, n, packed) => {
                if *packed || *n == 3 {
                    let st = sc.spv(&mut self.b);
                    let pt = self.b.ty_ptr(SC_PHYSICAL_STORAGE_BUFFER, st);
                    for i in 0..(*n as u32) {
                        let comp = self.b.inst(OP_COMPOSITE_EXTRACT, st, &[val.id, i]);
                        let ea = if i == 0 {
                            addr_u64
                        } else {
                            let off = self.b.const_u64((i * sc.bytes()) as u64);
                            self.b.inst(OP_IADD, u64t, &[addr_u64, off])
                        };
                        let p = self.b.inst(OP_CONVERT_U_TO_PTR, pt, &[ea]);
                        self.b.inst_void(OP_STORE, &[p, comp, 0x2, sc.bytes()]);
                    }
                } else {
                    let st = sc.spv(&mut self.b);
                    let vt = self.b.ty_vec(st, *n as u32);
                    let pt = self.b.ty_ptr(SC_PHYSICAL_STORAGE_BUFFER, vt);
                    let ptr = self.b.inst(OP_CONVERT_U_TO_PTR, pt, &[addr_u64]);
                    self.b.inst_void(OP_STORE, &[ptr, val.id, 0x2, sc.bytes()]);
                }
            }
            Ty::Mat(sc, cols, rows) => {
                let col_ty = Ty::vec(*sc, *rows);
                let col_spv = self.unit.spv_ty(&mut self.b, &col_ty);
                let col_stride = if *rows == 3 { sc.bytes() * 4 } else { sc.bytes() * (*rows as u32) };
                for c in 0..(*cols as u32) {
                    let cv = self.b.inst(OP_COMPOSITE_EXTRACT, col_spv, &[val.id, c]);
                    let ca = if c == 0 {
                        addr_u64
                    } else {
                        let off = self.b.const_u64((c * col_stride) as u64);
                        self.b.inst(OP_IADD, u64t, &[addr_u64, off])
                    };
                    self.store_to_bda(ca, Val { id: cv, ty: col_ty.clone() }, &col_ty)?;
                }
            }
            Ty::Array(el, n) => {
                let el_spv = self.unit.spv_ty(&mut self.b, el);
                let stride = align_up(self.unit.size_of(el), self.unit.align_of(el));
                for i in 0..*n {
                    let ev = self.b.inst(OP_COMPOSITE_EXTRACT, el_spv, &[val.id, i]);
                    let ea = if i == 0 {
                        addr_u64
                    } else {
                        let off = self.b.const_u64((i * stride) as u64);
                        self.b.inst(OP_IADD, u64t, &[addr_u64, off])
                    };
                    self.store_to_bda(ea, Val { id: ev, ty: (**el).clone() }, el)?;
                }
            }
            Ty::Struct(sname) => {
                let si = self.unit.resolve_struct(sname, &HashMap::new())?;
                for (fi, f) in si.fields.iter().enumerate() {
                    let fspv = self.unit.spv_ty(&mut self.b, &f.ty);
                    let fv = self.b.inst(OP_COMPOSITE_EXTRACT, fspv, &[val.id, fi as u32]);
                    let fa = if f.offset == 0 {
                        addr_u64
                    } else {
                        let off = self.b.const_u64(f.offset as u64);
                        self.b.inst(OP_IADD, u64t, &[addr_u64, off])
                    };
                    self.store_to_bda(fa, Val { id: fv, ty: f.ty.clone() }, &f.ty)?;
                }
            }
            Ty::Ptr(Space::Device | Space::Constant, _) => {
                let pt = self.b.ty_ptr(SC_PHYSICAL_STORAGE_BUFFER, u64t);
                let ptr = self.b.inst(OP_CONVERT_U_TO_PTR, pt, &[addr_u64]);
                self.b.inst_void(OP_STORE, &[ptr, val.id, 0x2, 8]);
            }
            _ => {}
        }
        Ok(())
    }

    // ---- Statements ----

    fn emit_stmt(&mut self, stmt: &Stmt) -> Result<(), String> {
        if self.b.block_terminated {
            return Ok(());
        }
        match stmt {
            Stmt::Empty | Stmt::Line(_) => {}
            Stmt::Local(item) => {
                self.unit.from_local_item(item);
            }
            Stmt::Block(stmts) => {
                // Parser wraps single statements in `Block([Line(n), stmt])` for diagnostics;
                // do not create a lexical scope for those synthetic wrappers so `Stmt::Var`
                // declarations stay visible in the enclosing block.
                let synthetic = stmts.len() == 2 && matches!(stmts[0], Stmt::Line(_));
                if !synthetic {
                    self.push_scope();
                }
                for s in stmts {
                    if self.b.block_terminated {
                        break;
                    }
                    self.emit_stmt(s)?;
                }
                if !synthetic {
                    self.pop_scope();
                }
            }
            Stmt::Var(decls) => {
                for vd in decls {
                    self.emit_var_decl(vd)?;
                }
            }
            Stmt::Expr(e) => {
                let _ = self.emit_expr(e)?;
            }
            Stmt::If(init_s, cond_opt, then_s, else_opt, _constexpr) => {
                self.push_scope();
                if !matches!(init_s.as_ref(), Stmt::Empty) {
                    self.emit_stmt(init_s)?;
                }
                let cond_val = if let Some(ce) = cond_opt {
                    let v = self.emit_expr(ce)?;
                    self.to_bool(v)?
                } else {
                    self.b.const_bool(true)
                };
                let then_lbl = self.b.id();
                let merge_lbl = self.b.id();
                if let Some(es) = else_opt {
                    let else_lbl = self.b.id();
                    self.b.inst_void(OP_SELECTION_MERGE, &[merge_lbl, 0]);
                    self.b.inst_void(OP_BRANCH_CONDITIONAL, &[cond_val, then_lbl, else_lbl]);
                    self.b.label(then_lbl);
                    self.emit_stmt(then_s)?;
                    if !self.b.block_terminated {
                        self.b.inst_void(OP_BRANCH, &[merge_lbl]);
                    }
                    self.b.label(else_lbl);
                    self.emit_stmt(es)?;
                    if !self.b.block_terminated {
                        self.b.inst_void(OP_BRANCH, &[merge_lbl]);
                    }
                } else {
                    self.b.inst_void(OP_SELECTION_MERGE, &[merge_lbl, 0]);
                    self.b.inst_void(OP_BRANCH_CONDITIONAL, &[cond_val, then_lbl, merge_lbl]);
                    self.b.label(then_lbl);
                    self.emit_stmt(then_s)?;
                    if !self.b.block_terminated {
                        self.b.inst_void(OP_BRANCH, &[merge_lbl]);
                    }
                }
                self.b.label(merge_lbl);
                self.pop_scope();
            }
            Stmt::While(cond, body) => {
                let hdr = self.b.id();
                let cond_lbl = self.b.id();
                let body_lbl = self.b.id();
                let cont_lbl = self.b.id();
                let merge_lbl = self.b.id();
                self.b.inst_void(OP_BRANCH, &[hdr]);
                self.b.label(hdr);
                self.b.inst_void(OP_LOOP_MERGE, &[merge_lbl, cont_lbl, 0]);
                self.b.inst_void(OP_BRANCH, &[cond_lbl]);
                self.b.label(cond_lbl);
                let cv = self.emit_expr(cond)?;
                let cb = self.to_bool(cv)?;
                self.b.inst_void(OP_BRANCH_CONDITIONAL, &[cb, body_lbl, merge_lbl]);
                self.b.label(body_lbl);
                self.loops.push(LoopCtx { cont_lbl, break_lbl: merge_lbl });
                self.emit_stmt(body)?;
                self.loops.pop();
                if !self.b.block_terminated {
                    self.b.inst_void(OP_BRANCH, &[cont_lbl]);
                }
                self.b.label(cont_lbl);
                self.b.inst_void(OP_BRANCH, &[hdr]);
                self.b.label(merge_lbl);
            }
            Stmt::DoWhile(body, cond) => {
                let hdr = self.b.id();
                let body_lbl = self.b.id();
                let cont_lbl = self.b.id();
                let merge_lbl = self.b.id();
                self.b.inst_void(OP_BRANCH, &[hdr]);
                self.b.label(hdr);
                self.b.inst_void(OP_LOOP_MERGE, &[merge_lbl, cont_lbl, 0]);
                self.b.inst_void(OP_BRANCH, &[body_lbl]);
                self.b.label(body_lbl);
                self.loops.push(LoopCtx { cont_lbl, break_lbl: merge_lbl });
                self.emit_stmt(body)?;
                self.loops.pop();
                if !self.b.block_terminated {
                    self.b.inst_void(OP_BRANCH, &[cont_lbl]);
                }
                self.b.label(cont_lbl);
                let cv = self.emit_expr(cond)?;
                let cb = self.to_bool(cv)?;
                self.b.inst_void(OP_BRANCH_CONDITIONAL, &[cb, hdr, merge_lbl]);
                self.b.label(merge_lbl);
            }
            Stmt::For(init_opt, cond_opt, step_opt, body) => {
                self.push_scope();
                if let Some(init) = init_opt {
                    self.emit_stmt(init)?;
                }
                let hdr = self.b.id();
                let cond_lbl = self.b.id();
                let body_lbl = self.b.id();
                let cont_lbl = self.b.id();
                let merge_lbl = self.b.id();
                self.b.inst_void(OP_BRANCH, &[hdr]);
                self.b.label(hdr);
                self.b.inst_void(OP_LOOP_MERGE, &[merge_lbl, cont_lbl, 0]);
                if let Some(ce) = cond_opt {
                    self.b.inst_void(OP_BRANCH, &[cond_lbl]);
                    self.b.label(cond_lbl);
                    let cv = self.emit_expr(ce)?;
                    let cb = self.to_bool(cv)?;
                    self.b.inst_void(OP_BRANCH_CONDITIONAL, &[cb, body_lbl, merge_lbl]);
                } else {
                    self.b.inst_void(OP_BRANCH, &[body_lbl]);
                }
                self.b.label(body_lbl);
                self.loops.push(LoopCtx { cont_lbl, break_lbl: merge_lbl });
                self.emit_stmt(body)?;
                self.loops.pop();
                if !self.b.block_terminated {
                    self.b.inst_void(OP_BRANCH, &[cont_lbl]);
                }
                self.b.label(cont_lbl);
                if let Some(st) = step_opt {
                    let _ = self.emit_expr(st)?;
                }
                self.b.inst_void(OP_BRANCH, &[hdr]);
                self.b.label(merge_lbl);
                self.pop_scope();
            }
            Stmt::Switch(sel_expr, body) => {
                self.emit_switch(sel_expr, body)?;
            }
            Stmt::Case(_) | Stmt::Default => {}
            Stmt::Break => {
                if let Some(l) = self.loops.last() {
                    let target = l.break_lbl;
                    self.b.inst_void(OP_BRANCH, &[target]);
                }
            }
            Stmt::Continue => {
                if let Some(l) = self.loops.last() {
                    let target = l.cont_lbl;
                    self.b.inst_void(OP_BRANCH, &[target]);
                }
            }
            Stmt::Return(expr_opt) => {
                if let Some(ctx) = self.inline_ret.last() {
                    let (rv, rt, ml) = (ctx.ret_var, ctx.ret_ty.clone(), ctx.merge_lbl);
                    if let (Some(e), Some(var)) = (expr_opt, rv) {
                        let v = self.emit_expr(e)?;
                        let v = self.coerce_val(v, &rt)?;
                        self.b.inst_void(OP_STORE, &[var, v.id]);
                    }
                    self.b.inst_void(OP_BRANCH, &[ml]);
                } else {
                    if let Some(e) = expr_opt {
                        let v = self.emit_expr(e)?;
                        self.store_entry_return(v)?;
                    }
                    self.b.inst_void(OP_RETURN, &[]);
                }
            }
        }
        Ok(())
    }

    fn emit_switch(&mut self, sel_expr: &Expr, body: &Stmt) -> Result<(), String> {
        let sv = self.emit_expr(sel_expr)?;
        let sv = self.coerce_val(sv, &Ty::Scalar(Scalar::I32))?;
        let stmts = match body {
            Stmt::Block(v) => v.as_slice(),
            other => std::slice::from_ref(other),
        };
        // Group statements into arms: (Option<Vec<i64>>, Vec<&Stmt>)
        let mut arms: Vec<(Option<Vec<i64>>, Vec<&Stmt>)> = Vec::new();
        for s in stmts {
            match s {
                Stmt::Case(e) => {
                    let cv = self.unit.eval_const_i64(e, &HashMap::new()).unwrap_or(0);
                    if let Some((Some(vals), body_s)) = arms.last_mut() {
                        if body_s.is_empty() {
                            vals.push(cv);
                            continue;
                        }
                    }
                    arms.push((Some(vec![cv]), Vec::new()));
                }
                Stmt::Default => {
                    arms.push((None, Vec::new()));
                }
                other => {
                    if let Some((_, body_s)) = arms.last_mut() {
                        body_s.push(other);
                    }
                }
            }
        }
        let merge_lbl = self.b.id();
        let mut default_lbl = merge_lbl;
        let mut switch_ops = vec![sv.id, merge_lbl];
        let mut arm_lbls = Vec::with_capacity(arms.len());
        for (keys, _) in &arms {
            let lbl = self.b.id();
            arm_lbls.push(lbl);
            match keys {
                Some(vs) => {
                    for &k in vs {
                        switch_ops.push(k as u32);
                        switch_ops.push(lbl);
                    }
                }
                None => default_lbl = lbl,
            }
        }
        switch_ops[1] = default_lbl;
        self.b.inst_void(OP_SELECTION_MERGE, &[merge_lbl, 0]);
        self.b.inst_void(OP_SWITCH, &switch_ops);
        // Push a break-only loop ctx so `break;` jumps to `merge_lbl`.
        let cont_dummy = self.loops.last().map(|l| l.cont_lbl).unwrap_or(merge_lbl);
        self.loops.push(LoopCtx { cont_lbl: cont_dummy, break_lbl: merge_lbl });
        for (i, (_, arm_stmts)) in arms.iter().enumerate() {
            self.b.label(arm_lbls[i]);
            for s in arm_stmts {
                if self.b.block_terminated { break; }
                self.emit_stmt(s)?;
            }
            if !self.b.block_terminated {
                let next = arm_lbls.get(i + 1).copied().unwrap_or(merge_lbl);
                self.b.inst_void(OP_BRANCH, &[next]);
            }
        }
        self.loops.pop();
        self.b.label(merge_lbl);
        Ok(())
    }

    fn store_entry_return(&mut self, v: Val) -> Result<(), String> {
        let ret_ty = self.entry_ret_ty.clone();
        if ret_ty == Ty::Void || self.stage == Stage::Compute {
            return Ok(());
        }
        let v = self.coerce_val(v, &ret_ty)?;
        if let Some(single) = self.entry_out_single.as_ref().map(|s| (s.var_id, s.ty.clone())) {
            let cv = self.coerce_val(v, &single.1)?;
            self.b.inst_void(OP_STORE, &[single.0, cv.id]);
            return Ok(());
        }
        let fields: Vec<(usize, u32, Ty, Ty)> = self
            .entry_out_fields
            .iter()
            .map(|(i, s)| (*i, s.var_id, s.ty.clone(), s.src_ty.clone()))
            .collect();
        for (fi, var_id, out_ty, src_ty) in fields {
            let fspv = self.unit.spv_ty(&mut self.b, &src_ty);
            let elem = self.b.inst(OP_COMPOSITE_EXTRACT, fspv, &[v.id, fi as u32]);
            let coerced = self.coerce_val(Val { id: elem, ty: src_ty }, &out_ty)?;
            self.b.inst_void(OP_STORE, &[var_id, coerced.id]);
        }
        Ok(())
    }

    fn emit_var_decl(&mut self, vd: &VarDecl) -> Result<(), String> {
        // Local `threadgroup` variable -> SC_WORKGROUP global!
        if vd.ty.space == Some(Space::Threadgroup) {
            let ty = self.resolve_ty(&vd.ty)?;
            let spv_t = self.unit.spv_ty(&mut self.b, &ty);
            let p_wg = self.b.ty_ptr(SC_WORKGROUP, spv_t);
            let var = self.b.global(p_wg, SC_WORKGROUP);
            self.workgroup_ptrs.insert(var);
            self.bind(vd.name.clone(), Binding::Local(var, ty));
            return Ok(());
        }
        // `auto` type inference
        let ty = if vd.ty.base == BaseType::Auto {
            if let Some(init) = &vd.init {
                let v = self.emit_expr(init)?;
                if matches!(v.ty, Ty::Ptr(Space::Thread | Space::Threadgroup, _)) {
                    self.bind(vd.name.clone(), Binding::Value(v));
                    return Ok(());
                }
                let st = self.unit.spv_ty(&mut self.b, &v.ty);
                let lv = self.b.fn_var(st);
                self.b.inst_void(OP_STORE, &[lv, v.id]);
                if let Some(m) = self.val_struct_ptrs.get(&v.id).cloned() {
                    self.val_struct_ptrs.insert(lv, m);
                }
                self.bind(vd.name.clone(), Binding::Local(lv, v.ty));
                return Ok(());
            } else {
                Ty::Scalar(Scalar::F32)
            }
        } else {
            self.resolve_ty(&vd.ty)?
        };
        // Pointer to thread/threadgroup variable: bind directly by value (SPIR-V forbids pointer-to-Function-pointer OpVariable).
        if matches!(ty, Ty::Ptr(Space::Thread | Space::Threadgroup, _)) {
            if let Some(init) = &vd.init {
                let v = self.emit_expr(init)?;
                self.bind(vd.name.clone(), Binding::Value(v));
                return Ok(());
            }
        }
        // Reference variable (`thread T& r = x;` or `device T& r = buf[i];`)
        if let Ty::Ref(_, inner) = &ty {
            if let Some(init) = &vd.init {
                if let Ok(lval) = self.emit_lval(init) {
                    match lval {
                        LVal::Local(ptr, t) => {
                            self.bind(vd.name.clone(), Binding::Local(ptr, t));
                            return Ok(());
                        }
                        LVal::Bda(addr, t) => {
                            self.bind(vd.name.clone(), Binding::BdaRef(addr, t));
                            return Ok(());
                        }
                        _ => {}
                    }
                }
            }
            let inner_ty = (**inner).clone();
            let st = self.unit.spv_ty(&mut self.b, &inner_ty);
            let lv = self.b.fn_var(st);
            if let Some(init) = &vd.init {
                let v = self.emit_expr(init)?;
                let v = self.coerce_val(v, &inner_ty)?;
                self.b.inst_void(OP_STORE, &[lv, v.id]);
            }
            self.bind(vd.name.clone(), Binding::Local(lv, inner_ty));
            return Ok(());
        }

        let spv_t = self.unit.spv_ty(&mut self.b, &ty);
        let lv = self.b.fn_var(spv_t);
        if let Some(init) = &vd.init {
            let v = self.emit_init(init, &ty)?;
            self.b.inst_void(OP_STORE, &[lv, v.id]);
            if let Some(m) = self.val_struct_ptrs.get(&v.id).cloned() {
                self.val_struct_ptrs.insert(lv, m);
            }
        } else {
            let z = self.b.const_null(spv_t);
            self.b.inst_void(OP_STORE, &[lv, z]);
        }
        self.bind(vd.name.clone(), Binding::Local(lv, ty));
        if vd.constexpr || vd.ty.konst {
            if let Some(init) = &vd.init {
                if let Some(cv) = self.unit.eval_const_i64_with_subs(init, &self.tsubs, &self.tvals) {
                    self.bind_const_local(vd.name.clone(), cv);
                }
            }
        }
        Ok(())
    }

    fn emit_init(&mut self, init: &Expr, target: &Ty) -> Result<Val, String> {
        if let Expr::Brace(te_opt, items) = init {
            let ty = if let Some(te) = te_opt { self.resolve_ty(te)? } else { target.clone() };
            let v = self.emit_construct(&ty, items)?;
            return self.coerce_val(v, target);
        }
        let v = self.emit_expr(init)?;
        self.coerce_val(v, target)
    }

    // ---- LValues & Expressions ----

    fn load_lval(&mut self, lv: &LVal) -> Result<Val, String> {
        match lv {
            LVal::Local(ptr, ty) => {
                if ty.is_handle() {
                    return Ok(Val { id: *ptr, ty: ty.clone() });
                }
                let st = self.unit.spv_ty(&mut self.b, ty);
                let id = self.b.inst(OP_LOAD, st, &[*ptr]);
                if let Some(m) = self.val_struct_ptrs.get(ptr).cloned() {
                    self.val_struct_ptrs.insert(id, m);
                }
                Ok(Val { id, ty: ty.clone() })
            }
            LVal::StructPtr(sptr, sname, fi, ty) => {
                if let Some(pv) = self.val_struct_ptrs.get(sptr).and_then(|m| m.get(fi))
                    .or_else(|| self.struct_ptrs.get(&(sname.clone(), *fi)))
                    .cloned()
                {
                    return Ok(pv);
                }
                let z = self.b.const_u32(0);
                Ok(Val { id: z, ty: ty.clone() })
            }
            LVal::Bda(addr, ty) => self.load_from_bda(*addr, ty),
            LVal::Swizzle(base, comps) => {
                let bv = self.load_lval(base)?;
                let sc = bv.ty.scalar().unwrap_or(Scalar::F32);
                self.extract_swizzle(bv, sc, comps)
            }
            LVal::VecElem(base, idx, sc) => {
                let bv = self.load_lval(base)?;
                let st = sc.spv(&mut self.b);
                let id = self.b.inst(OP_VECTOR_EXTRACT_DYNAMIC, st, &[bv.id, *idx]);
                Ok(Val { id, ty: Ty::Scalar(*sc) })
            }
            LVal::MatCol(base, idx, sc, rows) => {
                let bv = self.load_lval(base)?;
                let col_ty = Ty::vec(*sc, *rows);
                // Extract matrix column dynamically via access chain if local, else constant/select.
                if let LVal::Local(ptr, _) = base.as_ref() {
                    let col_spv = self.unit.spv_ty(&mut self.b, &col_ty);
                    let cp = self.access_chain(*ptr, col_spv, &[*idx]);
                    let id = self.b.inst(OP_LOAD, col_spv, &[cp]);
                    return Ok(Val { id, ty: col_ty });
                }
                let col_spv = self.unit.spv_ty(&mut self.b, &col_ty);
                let bv_spv = self.unit.spv_ty(&mut self.b, &bv.ty);
                let lv = self.b.fn_var(bv_spv);
                self.b.inst_void(OP_STORE, &[lv, bv.id]);
                let pcol = self.b.ty_ptr(SC_FUNCTION, col_spv);
                let cp = self.b.inst(OP_ACCESS_CHAIN, pcol, &[lv, *idx]);
                let id = self.b.inst(OP_LOAD, col_spv, &[cp]);
                Ok(Val { id, ty: col_ty })
            }
        }
    }

    fn store_lval(&mut self, lv: &LVal, val: Val) -> Result<(), String> {
        match lv {
            LVal::Local(ptr, ty) => {
                let v = self.coerce_val(val, ty)?;
                self.b.inst_void(OP_STORE, &[*ptr, v.id]);
                if let Some(m) = self.val_struct_ptrs.get(&v.id).cloned() {
                    self.val_struct_ptrs.insert(*ptr, m);
                }
                Ok(())
            }
            LVal::StructPtr(sptr, sname, fi, _) => {
                self.val_struct_ptrs.entry(*sptr).or_default().insert(*fi, val.clone());
                self.struct_ptrs.insert((sname.clone(), *fi), val);
                Ok(())
            }
            LVal::Bda(addr, ty) => self.store_to_bda(*addr, val, ty),
            LVal::Swizzle(base, comps) => {
                let mut cur = self.load_lval(base)?;
                let sc = cur.ty.scalar().unwrap_or(Scalar::F32);
                let vspv = self.unit.spv_ty(&mut self.b, &cur.ty);
                let sspv = sc.spv(&mut self.b);
                if comps.len() == 1 {
                    let v = self.coerce_val(val, &Ty::Scalar(sc))?;
                    cur.id = self.b.inst(OP_COMPOSITE_INSERT, vspv, &[v.id, cur.id, comps[0] as u32]);
                } else {
                    let v = self.coerce_val(val, &Ty::vec(sc, comps.len() as u8))?;
                    for (i, &c) in comps.iter().enumerate() {
                        let elem = self.b.inst(OP_COMPOSITE_EXTRACT, sspv, &[v.id, i as u32]);
                        cur.id = self.b.inst(OP_COMPOSITE_INSERT, vspv, &[elem, cur.id, c as u32]);
                    }
                }
                self.store_lval(base, cur)
            }
            LVal::VecElem(base, idx, sc) => {
                let cur = self.load_lval(base)?;
                let vspv = self.unit.spv_ty(&mut self.b, &cur.ty);
                let v = self.coerce_val(val, &Ty::Scalar(*sc))?;
                let next = self.b.inst(OP_VECTOR_INSERT_DYNAMIC, vspv, &[cur.id, v.id, *idx]);
                self.store_lval(base, Val { id: next, ty: cur.ty })
            }
            LVal::MatCol(base, idx, sc, rows) => {
                let col_ty = Ty::vec(*sc, *rows);
                let v = self.coerce_val(val, &col_ty)?;
                if let LVal::Local(ptr, _) = base.as_ref() {
                    let col_spv = self.unit.spv_ty(&mut self.b, &col_ty);
                    let cp = self.access_chain(*ptr, col_spv, &[*idx]);
                    self.b.inst_void(OP_STORE, &[cp, v.id]);
                    return Ok(());
                }
                let cur = self.load_lval(base)?;
                let mspv = self.unit.spv_ty(&mut self.b, &cur.ty);
                let lv = self.b.fn_var(mspv);
                self.b.inst_void(OP_STORE, &[lv, cur.id]);
                let col_spv = self.unit.spv_ty(&mut self.b, &col_ty);
                let pcol = self.b.ty_ptr(SC_FUNCTION, col_spv);
                let cp = self.b.inst(OP_ACCESS_CHAIN, pcol, &[lv, *idx]);
                self.b.inst_void(OP_STORE, &[cp, v.id]);
                let updated = self.b.inst(OP_LOAD, mspv, &[lv]);
                self.store_lval(base, Val { id: updated, ty: cur.ty })
            }
        }
    }

    fn emit_lval(&mut self, e: &Expr) -> Result<LVal, String> {
        match e {
            Expr::Name(q) => {
                let name = q.last();
                match self.lookup(name) {
                    Some(Binding::Local(ptr, ty)) => Ok(LVal::Local(ptr, ty)),
                    Some(Binding::BdaRef(addr, ty)) => Ok(LVal::Bda(addr, ty)),
                    Some(Binding::Workgroup(ptr, ty)) => Ok(LVal::Local(ptr, ty)),
                    _ => Err(format!("'{name}' is not an lvalue")),
                }
            }
            Expr::Unary("*", inner) => {
                let pv = self.emit_expr(inner)?;
                match pv.ty {
                    Ty::Ptr(Space::Device | Space::Constant, inner_ty) => Ok(LVal::Bda(pv.id, *inner_ty)),
                    Ty::Ptr(_, inner_ty) => Ok(LVal::Local(pv.id, *inner_ty)),
                    _ => Err("dereference of non-pointer".into()),
                }
            }
            Expr::Index(base_e, idx_e) => {
                let idx_v = self.emit_expr(idx_e)?;
                // Pointer indexing: `buf[i]`
                if let Ok(bv) = self.emit_expr(base_e) {
                    if let Ty::Ptr(Space::Device | Space::Constant, inner_ty) = &bv.ty {
                        let stride = self.unit.size_of(inner_ty).max(1) as u64;
                        let u64t = self.b.ty_int(64, 0);
                        let i64v = self.coerce_val(idx_v, &Ty::Scalar(Scalar::U64))?.id;
                        let sc = self.b.const_u64(stride);
                        let off = self.b.inst(OP_IMUL, u64t, &[i64v, sc]);
                        let addr = self.b.inst(OP_IADD, u64t, &[bv.id, off]);
                        return Ok(LVal::Bda(addr, (**inner_ty).clone()));
                    }
                    if let Ty::Ptr(Space::Threadgroup, inner_ty) = &bv.ty {
                        let i32v = self.coerce_val(idx_v, &Ty::Scalar(Scalar::U32))?.id;
                        let isp = self.unit.spv_ty(&mut self.b, inner_ty);
                        let ptr = self.access_chain(bv.id, isp, &[i32v]);
                        return Ok(LVal::Local(ptr, (**inner_ty).clone()));
                    }
                }
                let blv = self.emit_lval(base_e)?;
                let i32v = self.coerce_val(idx_v, &Ty::Scalar(Scalar::I32))?.id;
                match &blv {
                    LVal::Local(ptr, Ty::Array(el, _)) => {
                        let espv = self.unit.spv_ty(&mut self.b, el);
                        let p = self.access_chain(*ptr, espv, &[i32v]);
                        Ok(LVal::Local(p, (**el).clone()))
                    }
                    LVal::Bda(addr, Ty::Array(el, _)) => {
                        let stride = align_up(self.unit.size_of(el), self.unit.align_of(el)) as u64;
                        let u64t = self.b.ty_int(64, 0);
                        let i64v = self.b.inst(OP_S_CONVERT, u64t, &[i32v]);
                        let sc = self.b.const_u64(stride);
                        let off = self.b.inst(OP_IMUL, u64t, &[i64v, sc]);
                        let ea = self.b.inst(OP_IADD, u64t, &[*addr, off]);
                        Ok(LVal::Bda(ea, (**el).clone()))
                    }
                    LVal::Local(_, Ty::Vec(sc, _, _)) | LVal::Bda(_, Ty::Vec(sc, _, _)) | LVal::MatCol(_, _, sc, _) => {
                        let sc = *sc;
                        Ok(LVal::VecElem(Box::new(blv), i32v, sc))
                    }
                    LVal::Local(_, Ty::Mat(sc, _, rows)) | LVal::Bda(_, Ty::Mat(sc, _, rows)) => {
                        let (sc, rows) = (*sc, *rows);
                        Ok(LVal::MatCol(Box::new(blv), i32v, sc, rows))
                    }
                    _ => Err(format!("cannot index lvalue {blv:?}")),
                }
            }
            Expr::Member(base_e, field, arrow, _) => {
                let blv = if *arrow {
                    let pv = self.emit_expr(base_e)?;
                    match pv.ty {
                        Ty::Ptr(Space::Device | Space::Constant, inner) => LVal::Bda(pv.id, *inner),
                        Ty::Ptr(_, inner) => LVal::Local(pv.id, *inner),
                        _ => return Err("-> on non-pointer".into()),
                    }
                } else {
                    self.emit_lval(base_e)?
                };
                match &blv {
                    LVal::Local(ptr, Ty::Struct(sname)) => {
                        let si = self.unit.resolve_struct(sname, &HashMap::new())?;
                        let (fi, f) = si.fields.iter().enumerate().find(|(_, f)| f.name == *field)
                            .ok_or_else(|| format!("no field '{field}' on struct '{sname}'"))?;
                        match &f.ty {
                            Ty::Ref(Space::Thread | Space::Threadgroup, inner) if !inner.is_handle() => {
                                if let Some(pv) = self.val_struct_ptrs.get(ptr).and_then(|m| m.get(&fi))
                                    .or_else(|| self.struct_ptrs.get(&(sname.clone(), fi)))
                                    .cloned()
                                {
                                    return Ok(LVal::Local(pv.id, (**inner).clone()));
                                }
                                return Err(format!("unbound local reference field '{sname}.{field}'"));
                            }
                            Ty::Ref(Space::Device | Space::Constant, inner) => {
                                let u64t = self.b.ty_int(64, 0);
                                let ci = self.b.const_u32(fi as u32);
                                let fp = self.access_chain(*ptr, u64t, &[ci]);
                                let addr = self.b.inst(OP_LOAD, u64t, &[fp]);
                                return Ok(LVal::Bda(addr, (**inner).clone()));
                            }
                            _ => {}
                        }
                        if is_non_handle_local_ptr(&f.ty) {
                            return Ok(LVal::StructPtr(*ptr, sname.clone(), fi, f.ty.clone()));
                        }
                        let fspv = self.unit.spv_ty(&mut self.b, &f.ty);
                        let ci = self.b.const_u32(fi as u32);
                        let p = self.access_chain(*ptr, fspv, &[ci]);
                        Ok(LVal::Local(p, f.ty.clone()))
                    }
                    LVal::Bda(addr, Ty::Struct(sname)) => {
                        let si = self.unit.resolve_struct(sname, &HashMap::new())?;
                        let f = si.fields.iter().find(|f| f.name == *field)
                            .ok_or_else(|| format!("no field '{field}' on struct '{sname}'"))?;
                        let fa = if f.offset == 0 {
                            *addr
                        } else {
                            let u64t = self.b.ty_int(64, 0);
                            let off = self.b.const_u64(f.offset as u64);
                            self.b.inst(OP_IADD, u64t, &[*addr, off])
                        };
                        if let Ty::Ref(Space::Device | Space::Constant, inner) = &f.ty {
                            let ptr_v = self.load_from_bda(fa, &Ty::Scalar(Scalar::U64))?;
                            return Ok(LVal::Bda(ptr_v.id, (**inner).clone()));
                        }
                        Ok(LVal::Bda(fa, f.ty.clone()))
                    }
                    LVal::Local(_, Ty::Vec(_, n, _)) | LVal::Bda(_, Ty::Vec(_, n, _)) | LVal::MatCol(_, _, _, n) => {
                        let comps = parse_swizzle(field, *n).ok_or_else(|| format!("bad swizzle '.{field}'"))?;
                        Ok(LVal::Swizzle(Box::new(blv), comps))
                    }
                    _ => Err(format!("member '.{field}' on non-struct/vec lvalue ({blv:?})")),
                }
            }
            Expr::Cast(te, inner, kind) => {
                let target = self.resolve_ty(te)?;
                if *kind == "const" || matches!(target, Ty::Ref(_, _)) {
                    let lv = self.emit_lval(inner)?;
                    if let Ty::Ref(_, target_inner) = target {
                        return Ok(match lv {
                            LVal::Bda(addr, _) => LVal::Bda(addr, *target_inner),
                            LVal::Local(ptr, _) => LVal::Local(ptr, *target_inner),
                            other => other,
                        });
                    }
                    return Ok(lv);
                }
                Err("expression is not an lvalue".into())
            }
            _ => Err("expression is not an lvalue".into()),
        }
    }

    fn emit_expr(&mut self, e: &Expr) -> Result<Val, String> {
        match e {
            Expr::Int(v, suf) => {
                let s = suf.to_ascii_lowercase();
                let (sc, id) = if s.contains("ll") || s.contains('l') {
                    if s.contains('u') {
                        (Scalar::U64, self.b.const_u64(*v))
                    } else {
                        (Scalar::I64, self.b.const_i64(*v as i64))
                    }
                } else if s.contains('u') || *v > i32::MAX as u64 {
                    (Scalar::U32, self.b.const_u32(*v as u32))
                } else {
                    (Scalar::I32, self.b.const_i32(*v as i32))
                };
                Ok(Val { id, ty: Ty::Scalar(sc) })
            }
            Expr::Float(v, suf) => {
                let s = suf.to_ascii_lowercase();
                if s.contains('h') {
                    let bits = f32_to_f16_bits(*v as f32);
                    Ok(Val { id: self.b.const_f16(bits), ty: Ty::Scalar(Scalar::F16) })
                } else if s.contains('d') {
                    Ok(Val { id: self.b.const_f64(*v), ty: Ty::Scalar(Scalar::F64) })
                } else {
                    Ok(Val { id: self.b.const_f32(*v as f32), ty: Ty::Scalar(Scalar::F32) })
                }
            }
            Expr::Bool(v) => Ok(Val { id: self.b.const_bool(*v), ty: Ty::Scalar(Scalar::Bool) }),
            Expr::Char(v) => Ok(Val { id: self.b.const_i32(*v as i32), ty: Ty::Scalar(Scalar::I32) }),
            Expr::Nullptr => Ok(Val { id: self.b.const_u64(0), ty: Ty::Scalar(Scalar::U64) }),
            Expr::Str(_) => Ok(Val { id: self.b.const_u32(0), ty: Ty::Scalar(Scalar::U32) }),
            Expr::This => {
                if let Some(Binding::Local(p, t)) = self.lookup("this") {
                    Ok(Val { id: p, ty: Ty::Ptr(Space::Thread, Box::new(t)) })
                } else {
                    Err("'this' outside method".into())
                }
            }
            Expr::Name(q) => self.emit_name(q),
            Expr::Unary(op, inner) => self.emit_unary(op, inner),
            Expr::Post(op, inner) => self.emit_post(op, inner),
            Expr::Binary(op, l, r) => self.emit_binary(op, l, r),
            Expr::Assign(op, l, r) => self.emit_assign(op, l, r),
            Expr::Cond(c, t, f) => self.emit_cond(c, t, f),
            Expr::Comma(l, r) => {
                let _ = self.emit_expr(l)?;
                self.emit_expr(r)
            }
            Expr::Cast(te, inner, kind) => {
                let target = self.resolve_ty(te)?;
                if let Ty::Ref(_, target_inner) = &target {
                    if let Ok(lv) = self.emit_lval(inner) {
                        let lv = match lv {
                            LVal::Bda(addr, _) => LVal::Bda(addr, (**target_inner).clone()),
                            LVal::Local(ptr, _) => LVal::Local(ptr, (**target_inner).clone()),
                            other => other,
                        };
                        return self.load_lval(&lv);
                    }
                    let v = self.emit_expr(inner)?;
                    return self.coerce_val(v, target_inner);
                }
                let v = self.emit_expr(inner)?;
                if matches!(*kind, "reinterpret" | "reinterpret_cast") {
                    self.emit_bitcast(v, &target)
                } else {
                    self.coerce_val(v, &target)
                }
            }
            Expr::AsType(te, inner) => {
                let target = self.resolve_ty(te)?;
                let v = self.emit_expr(inner)?;
                self.emit_bitcast(v, &target)
            }
            Expr::Construct(te, args) => {
                let ty = self.resolve_ty(te)?;
                self.emit_construct(&ty, args)
            }
            Expr::Brace(te_opt, items) => {
                let ty = if let Some(te) = te_opt { self.resolve_ty(te)? } else { Ty::Scalar(Scalar::F32) };
                self.emit_construct(&ty, items)
            }
            Expr::Designated(_, inner) => self.emit_expr(inner),
            Expr::SizeofType(te) => {
                let ty = self.resolve_ty(te)?;
                Ok(Val { id: self.b.const_u32(self.unit.size_of(&ty)), ty: Ty::Scalar(Scalar::U32) })
            }
            Expr::SizeofExpr(inner) => {
                let v = self.emit_expr(inner)?;
                Ok(Val { id: self.b.const_u32(self.unit.size_of(&v.ty)), ty: Ty::Scalar(Scalar::U32) })
            }
            Expr::AlignofType(te) => {
                let ty = self.resolve_ty(te)?;
                Ok(Val { id: self.b.const_u32(self.unit.align_of(&ty)), ty: Ty::Scalar(Scalar::U32) })
            }
            Expr::Member(base, field, arrow, _) => self.emit_member(base, field, *arrow),
            Expr::Index(base, idx) => self.emit_index(base, idx),
            Expr::Call(callee, args) => self.emit_call(callee, args),
            Expr::Lambda(_) => Ok(Val { id: self.b.const_u32(0), ty: Ty::Scalar(Scalar::U32) }),
        }
    }

    fn emit_name(&mut self, q: &QName) -> Result<Val, String> {
        let full = q.text();
        let name = q.last();
        if let Some(b) = self.lookup(name) {
            return match b {
                Binding::Local(ptr, ty) => {
                    let st = self.unit.spv_ty(&mut self.b, &ty);
                    let id = self.b.inst(OP_LOAD, st, &[ptr]);
                    if let Some(m) = self.val_struct_ptrs.get(&ptr).cloned() {
                        self.val_struct_ptrs.insert(id, m);
                    }
                    Ok(Val { id, ty })
                }
                Binding::BdaRef(addr, ty) => self.load_from_bda(addr, &ty),
                Binding::Value(v) => Ok(v),
                Binding::Workgroup(ptr, ty) => Ok(Val { id: ptr, ty: Ty::Ptr(Space::Threadgroup, Box::new(ty)) }),
            };
        }
        // Template non-type value parameters & static constexpr struct members (`Dim`, `Cube`, `Array`, ...)
        if let Some(&tv) = self.tvals.get(name).or_else(|| self.tvals.get(&full)) {
            if tv >= i32::MIN as i64 && tv <= i32::MAX as i64 {
                return Ok(Val { id: self.b.const_i32(tv as i32), ty: Ty::Scalar(Scalar::I32) });
            }
            return Ok(Val { id: self.b.const_i64(tv), ty: Ty::Scalar(Scalar::I64) });
        }
        // C++17 variable template / C++11 class template type traits (`metal::is_integral_v<U>`, `is_same<A,B>::value`)
        if q.segs.iter().any(|(_, ta)| ta.is_some()) {
            if let Some(v) = self.unit.eval_const_i64_with_subs(&Expr::Name(q.clone()), &self.tsubs, &self.tvals) {
                return Ok(Val { id: self.b.const_bool(v != 0), ty: Ty::Scalar(Scalar::Bool) });
            }
        }
        // Function constants (`constant T name [[function_constant(idx)]];`)
        if let Some((_idx, cv_opt)) = self.unit.defined_func_consts.get(name).cloned() {
            let vd = self.unit.globals.get(name).cloned();
            let ty = vd.as_ref().and_then(|v| self.resolve_ty(&v.ty).ok()).unwrap_or(Ty::Scalar(Scalar::Bool));
            if let Some(cv) = cv_opt {
                return self.emit_const_val(&cv, &ty);
            }
            let st = self.unit.spv_ty(&mut self.b, &ty);
            return Ok(Val { id: self.b.const_null(st), ty });
        }
        // Global `constant` / `constexpr` variables (including `constexpr sampler _mtl_fetch_samp(...)`)
        if let Some(vd) = self.unit.globals.get(&full).or_else(|| self.unit.globals.get(name)).cloned() {
            let ty = self.resolve_ty(&vd.ty)?;
            if ty == Ty::Sampler {
                if !self.samplers_used.contains(&0) {
                    self.samplers_used.push(0);
                }
                return Ok(Val { id: self.b.const_u32(0), ty: Ty::Sampler });
            }
            if let Some(init) = &vd.init {
                return self.emit_init(init, &ty);
            }
            let st = self.unit.spv_ty(&mut self.b, &ty);
            return Ok(Val { id: self.b.const_null(st), ty });
        }
        // `constexpr sampler name(address::..., filter::...);` parsed as a body-less function declaration (C++ most vexing parse)
        if let Some(fds) = self.unit.funcs.get(&full).or_else(|| self.unit.funcs.get(name)).cloned() {
            if let Some(fd) = fds.iter().find(|f| f.body.is_none()) {
                if let Ok(Ty::Sampler) = self.resolve_ty(&fd.ret) {
                    if !self.samplers_used.contains(&0) {
                        self.samplers_used.push(0);
                    }
                    return Ok(Val { id: self.b.const_u32(0), ty: Ty::Sampler });
                }
            }
        }
        // Enum constants
        if let Some(&ev) = self.unit.enums.get(&full).or_else(|| self.unit.enums.get(name)) {
            return Ok(Val { id: self.b.const_i32(ev as i32), ty: Ty::Scalar(Scalar::I32) });
        }
        Err(format!("unknown identifier '{full}'"))
    }

    fn emit_const_val(&mut self, cv: &ConstVal, target: &Ty) -> Result<Val, String> {
        let raw = match cv {
            ConstVal::Bool(b) => Val { id: self.b.const_bool(*b), ty: Ty::Scalar(Scalar::Bool) },
            ConstVal::I32(x) => Val { id: self.b.const_i32(*x), ty: Ty::Scalar(Scalar::I32) },
            ConstVal::U32(x) => Val { id: self.b.const_u32(*x), ty: Ty::Scalar(Scalar::U32) },
            ConstVal::I64(x) => Val { id: self.b.const_i64(*x), ty: Ty::Scalar(Scalar::I64) },
            ConstVal::U64(x) => Val { id: self.b.const_u64(*x), ty: Ty::Scalar(Scalar::U64) },
            ConstVal::F32(x) => Val { id: self.b.const_f32(*x), ty: Ty::Scalar(Scalar::F32) },
            ConstVal::VecF32(xs) => {
                let ids: Vec<u32> = xs.iter().map(|&f| self.b.const_f32(f)).collect();
                let ty = Ty::vec(Scalar::F32, xs.len() as u8);
                let spv = self.unit.spv_ty(&mut self.b, &ty);
                Val { id: self.b.const_comp(spv, &ids), ty }
            }
            _ => Val { id: self.b.const_u32(0), ty: Ty::Scalar(Scalar::U32) },
        };
        self.coerce_val(raw, target)
    }

    fn emit_unary(&mut self, op: &str, inner: &Expr) -> Result<Val, String> {
        match op {
            "&" => {
                if let Expr::Name(q) = inner {
                    if let Some(Binding::Value(v)) = self.lookup(q.last()) {
                        if v.ty.is_handle() {
                            return Ok(Val { id: v.id, ty: Ty::Ptr(Space::Thread, Box::new(v.ty)) });
                        }
                    }
                }
                let lv = self.emit_lval(inner)?;
                match lv {
                    LVal::Local(ptr, ty) => {
                        let sp = if self.workgroup_ptrs.contains(&ptr) { Space::Threadgroup } else { Space::Thread };
                        Ok(Val { id: ptr, ty: Ty::Ptr(sp, Box::new(ty)) })
                    }
                    LVal::Bda(addr, ty) => Ok(Val { id: addr, ty: Ty::Ptr(Space::Device, Box::new(ty)) }),
                    _ => Err("cannot take address of swizzle/component".into()),
                }
            }
            "*" => {
                let lv = self.emit_lval(&Expr::Unary("*", Box::new(inner.clone())))?;
                self.load_lval(&lv)
            }
            "++" | "--" => {
                let lv = self.emit_lval(inner)?;
                let cur = self.load_lval(&lv)?;
                let one = self.const_one(&cur.ty);
                let next = self.emit_arith(if op == "++" { "+" } else { "-" }, cur, one)?;
                self.store_lval(&lv, next.clone())?;
                Ok(next)
            }
            "+" => self.emit_expr(inner),
            "-" => {
                let v = self.emit_expr(inner)?;
                let spv = self.unit.spv_ty(&mut self.b, &v.ty);
                let is_f = v.ty.scalar().map(|s| s.is_float()).unwrap_or(false);
                let id = self.b.inst(if is_f { OP_FNEGATE } else { OP_SNEGATE }, spv, &[v.id]);
                Ok(Val { id, ty: v.ty })
            }
            "~" => {
                let v = self.emit_expr(inner)?;
                let spv = self.unit.spv_ty(&mut self.b, &v.ty);
                let id = self.b.inst(OP_NOT, spv, &[v.id]);
                Ok(Val { id, ty: v.ty })
            }
            "!" => {
                let v = self.emit_expr(inner)?;
                let bv = self.to_bool(v)?;
                let bt = self.b.ty_bool();
                let id = self.b.inst(OP_LOGICAL_NOT, bt, &[bv]);
                Ok(Val { id, ty: Ty::Scalar(Scalar::Bool) })
            }
            _ => Err(format!("unsupported unary op '{op}'")),
        }
    }

    fn emit_post(&mut self, op: &str, inner: &Expr) -> Result<Val, String> {
        let lv = self.emit_lval(inner)?;
        let cur = self.load_lval(&lv)?;
        let one = self.const_one(&cur.ty);
        let next = self.emit_arith(if op == "++" { "+" } else { "-" }, cur.clone(), one)?;
        self.store_lval(&lv, next)?;
        Ok(cur)
    }

    fn emit_binary(&mut self, op: &str, l: &Expr, r: &Expr) -> Result<Val, String> {
        // Short-circuit logical && and ||
        if op == "&&" || op == "||" {
            let lv = self.emit_expr(l)?;
            let lb = self.to_bool(lv)?;
            let bt = self.b.ty_bool();
            let res_var = self.b.fn_var(bt);
            self.b.inst_void(OP_STORE, &[res_var, lb]);
            let rhs_lbl = self.b.id();
            let merge_lbl = self.b.id();
            self.b.inst_void(OP_SELECTION_MERGE, &[merge_lbl, 0]);
            if op == "&&" {
                self.b.inst_void(OP_BRANCH_CONDITIONAL, &[lb, rhs_lbl, merge_lbl]);
            } else {
                self.b.inst_void(OP_BRANCH_CONDITIONAL, &[lb, merge_lbl, rhs_lbl]);
            }
            self.b.label(rhs_lbl);
            let rv = self.emit_expr(r)?;
            let rb = self.to_bool(rv)?;
            self.b.inst_void(OP_STORE, &[res_var, rb]);
            self.b.inst_void(OP_BRANCH, &[merge_lbl]);
            self.b.label(merge_lbl);
            let id = self.b.inst(OP_LOAD, bt, &[res_var]);
            return Ok(Val { id, ty: Ty::Scalar(Scalar::Bool) });
        }

        let lv = self.emit_expr(l)?;
        let rv = self.emit_expr(r)?;

        // Pointer arithmetic (`ptr + int`, `ptr - int`)
        if let Ty::Ptr(Space::Device | Space::Constant, inner) = &lv.ty {
            if op == "+" || op == "-" {
                let stride = self.unit.size_of(inner).max(1) as u64;
                let u64t = self.b.ty_int(64, 0);
                let ri = self.coerce_val(rv, &Ty::Scalar(Scalar::U64))?.id;
                let sc = self.b.const_u64(stride);
                let off = self.b.inst(OP_IMUL, u64t, &[ri, sc]);
                let id = self.b.inst(if op == "+" { OP_IADD } else { OP_ISUB }, u64t, &[lv.id, off]);
                return Ok(Val { id, ty: lv.ty });
            }
        }

        // Matrix multiplication (`mat * vec`, `vec * mat`, `mat * mat`, `mat * scalar`)
        if op == "*" {
            match (&lv.ty, &rv.ty) {
                (Ty::Mat(sc, c, r_), Ty::Vec(_, vn, _)) if *c == *vn => {
                    let rvec = self.coerce_val(rv, &Ty::vec(*sc, *c))?;
                    let res_ty = Ty::vec(*sc, *r_);
                    let rspv = self.unit.spv_ty(&mut self.b, &res_ty);
                    let id = self.b.inst(OP_MATRIX_TIMES_VECTOR, rspv, &[lv.id, rvec.id]);
                    return Ok(Val { id, ty: res_ty });
                }
                (Ty::Vec(_, vn, _), Ty::Mat(sc, c, r_)) if *r_ == *vn => {
                    let lvec = self.coerce_val(lv, &Ty::vec(*sc, *r_))?;
                    let res_ty = Ty::vec(*sc, *c);
                    let rspv = self.unit.spv_ty(&mut self.b, &res_ty);
                    let id = self.b.inst(OP_VECTOR_TIMES_MATRIX, rspv, &[lvec.id, rv.id]);
                    return Ok(Val { id, ty: res_ty });
                }
                (Ty::Mat(sc, c1, r1), Ty::Mat(_, c2, r2)) if *c1 == *r2 => {
                    let res_ty = Ty::Mat(*sc, *c2, *r1);
                    let rspv = self.unit.spv_ty(&mut self.b, &res_ty);
                    let id = self.b.inst(OP_MATRIX_TIMES_MATRIX, rspv, &[lv.id, rv.id]);
                    return Ok(Val { id, ty: res_ty });
                }
                (Ty::Mat(sc, _, _), Ty::Scalar(_)) => {
                    let rs = self.coerce_val(rv, &Ty::Scalar(*sc))?;
                    let mspv = self.unit.spv_ty(&mut self.b, &lv.ty);
                    let id = self.b.inst(OP_MATRIX_TIMES_SCALAR, mspv, &[lv.id, rs.id]);
                    return Ok(Val { id, ty: lv.ty });
                }
                (Ty::Scalar(_), Ty::Mat(sc, _, _)) => {
                    let ls = self.coerce_val(lv, &Ty::Scalar(*sc))?;
                    let mspv = self.unit.spv_ty(&mut self.b, &rv.ty);
                    let id = self.b.inst(OP_MATRIX_TIMES_SCALAR, mspv, &[rv.id, ls.id]);
                    return Ok(Val { id, ty: rv.ty });
                }
                _ => {}
            }
        }

        // Comparisons
        if matches!(op, "==" | "!=" | "<" | "<=" | ">" | ">=") {
            return self.emit_cmp(op, lv, rv);
        }

        self.emit_arith(op, lv, rv)
    }

    fn emit_arith(&mut self, op: &str, lv: Val, rv: Val) -> Result<Val, String> {
        let lsc = lv.ty.scalar().unwrap_or(Scalar::F32);
        let rsc = rv.ty.scalar().unwrap_or(Scalar::F32);
        let sc = Scalar::promote(lsc, rsc);
        let n = lv.ty.vec_len().max(rv.ty.vec_len()).max(1);
        let common = Ty::vec(sc, n);
        let lv = self.coerce_val(lv, &common)?;
        let rv = self.coerce_val(rv, &common)?;
        let spv = self.unit.spv_ty(&mut self.b, &common);

        let spirv_op = match op {
            "+" => if sc.is_float() { OP_FADD } else { OP_IADD },
            "-" => if sc.is_float() { OP_FSUB } else { OP_ISUB },
            "*" => if sc.is_float() { OP_FMUL } else { OP_IMUL },
            "/" => if sc.is_float() { OP_FDIV } else if sc.is_signed_int() { OP_SDIV } else { OP_UDIV },
            "%" => if sc.is_float() { OP_FREM } else if sc.is_signed_int() { OP_SREM } else { OP_UMOD },
            "&" => OP_BITWISE_AND,
            "|" => OP_BITWISE_OR,
            "^" => OP_BITWISE_XOR,
            "<<" => OP_SHIFT_LEFT_LOGICAL,
            ">>" => if sc.is_signed_int() { OP_SHIFT_RIGHT_ARITHMETIC } else { OP_SHIFT_RIGHT_LOGICAL },
            _ => return Err(format!("unsupported binary op '{op}'")),
        };
        let id = self.b.inst(spirv_op, spv, &[lv.id, rv.id]);
        Ok(Val { id, ty: common })
    }

    fn emit_cmp(&mut self, op: &str, lv: Val, rv: Val) -> Result<Val, String> {
        let lsc = lv.ty.scalar().unwrap_or(Scalar::I32);
        let rsc = rv.ty.scalar().unwrap_or(Scalar::I32);
        let sc = if lsc == Scalar::Bool && rsc == Scalar::Bool { Scalar::Bool } else { Scalar::promote(lsc, rsc) };
        let n = lv.ty.vec_len().max(rv.ty.vec_len()).max(1);
        let common = Ty::vec(sc, n);
        let lv = self.coerce_val(lv, &common)?;
        let rv = self.coerce_val(rv, &common)?;
        let res_ty = Ty::vec(Scalar::Bool, n);
        let rspv = self.unit.spv_ty(&mut self.b, &res_ty);

        let spirv_op = if sc == Scalar::Bool {
            match op {
                "==" => OP_LOGICAL_EQUAL,
                _ => OP_LOGICAL_NOT_EQUAL,
            }
        } else if sc.is_float() {
            match op {
                "==" => OP_FORD_EQUAL,
                "!=" => OP_FUNORD_NOT_EQUAL,
                "<" => OP_FORD_LESS_THAN,
                "<=" => OP_FORD_LESS_THAN_EQUAL,
                ">" => OP_FORD_GREATER_THAN,
                ">=" => OP_FORD_GREATER_THAN_EQUAL,
                _ => unreachable!(),
            }
        } else if sc.is_signed_int() {
            match op {
                "==" => OP_IEQUAL,
                "!=" => OP_INOT_EQUAL,
                "<" => OP_SLESS_THAN,
                "<=" => OP_SLESS_THAN_EQUAL,
                ">" => OP_SGREATER_THAN,
                ">=" => OP_SGREATER_THAN_EQUAL,
                _ => unreachable!(),
            }
        } else {
            match op {
                "==" => OP_IEQUAL,
                "!=" => OP_INOT_EQUAL,
                "<" => OP_ULESS_THAN,
                "<=" => OP_ULESS_THAN_EQUAL,
                ">" => OP_UGREATER_THAN,
                ">=" => OP_UGREATER_THAN_EQUAL,
                _ => unreachable!(),
            }
        };
        let id = self.b.inst(spirv_op, rspv, &[lv.id, rv.id]);
        Ok(Val { id, ty: res_ty })
    }

    fn emit_assign(&mut self, op: &str, l: &Expr, r: &Expr) -> Result<Val, String> {
        let lv = self.emit_lval(l)?;
        let rv = self.emit_expr(r)?;
        let val = if op == "=" {
            rv
        } else {
            let cur = self.load_lval(&lv)?;
            let bin = op.trim_end_matches('=');
            self.emit_arith(bin, cur, rv)?
        };
        self.store_lval(&lv, val.clone())?;
        Ok(val)
    }

    fn emit_cond(&mut self, c: &Expr, t: &Expr, f: &Expr) -> Result<Val, String> {
        let cv = self.emit_expr(c)?;
        let cb = self.to_bool(cv)?;
        let tv = self.emit_expr(t)?;
        let fv = self.emit_expr(f)?;
        let res_ty = if tv.ty == fv.ty {
            tv.ty.clone()
        } else if let (Some(ts), Some(fs)) = (tv.ty.scalar(), fv.ty.scalar()) {
            let sc = Scalar::promote(ts, fs);
            Ty::vec(sc, tv.ty.vec_len().max(fv.ty.vec_len()).max(1))
        } else {
            tv.ty.clone()
        };
        let tv = self.coerce_val(tv, &res_ty)?;
        let fv = self.coerce_val(fv, &res_ty)?;
        let spv = self.unit.spv_ty(&mut self.b, &res_ty);
        let cond_id = if res_ty.vec_len() > 1 {
            let bt = self.b.ty_bool();
            let bvt = self.b.ty_vec(bt, res_ty.vec_len() as u32);
            let comps = vec![cb; res_ty.vec_len() as usize];
            self.b.inst(OP_COMPOSITE_CONSTRUCT, bvt, &comps)
        } else {
            cb
        };
        let id = self.b.inst(OP_SELECT, spv, &[cond_id, tv.id, fv.id]);
        Ok(Val { id, ty: res_ty })
    }

    fn emit_member(&mut self, base: &Expr, field: &str, arrow: bool) -> Result<Val, String> {
        let bv = if arrow {
            let pv = self.emit_expr(base)?;
            match pv.ty {
                Ty::Ptr(Space::Device | Space::Constant, inner) => self.load_from_bda(pv.id, &inner)?,
                Ty::Ptr(_, inner) => {
                    let st = self.unit.spv_ty(&mut self.b, &inner);
                    let id = self.b.inst(OP_LOAD, st, &[pv.id]);
                    Val { id, ty: *inner }
                }
                _ => return Err("-> on non-pointer".into()),
            }
        } else {
            // Fast path: if `base` is a BdaRef struct or local struct with reference field, access only the requested field!
            match self.emit_lval(base) {
                Ok(LVal::Bda(addr, Ty::Struct(sname))) => {
                    let si = self.unit.resolve_struct(&sname, &HashMap::new())?;
                    if let Some(f) = si.fields.iter().find(|f| f.name == field) {
                        let fa = if f.offset == 0 {
                            addr
                        } else {
                            let u64t = self.b.ty_int(64, 0);
                            let off = self.b.const_u64(f.offset as u64);
                            self.b.inst(OP_IADD, u64t, &[addr, off])
                        };
                        if let Ty::Ref(Space::Device | Space::Constant, inner) = &f.ty {
                            let ptr_v = self.load_from_bda(fa, &Ty::Scalar(Scalar::U64))?;
                            return self.load_from_bda(ptr_v.id, inner);
                        }
                        return self.load_from_bda(fa, &f.ty);
                    }
                }
                Ok(LVal::Local(ptr, Ty::Struct(sname))) => {
                    let si = self.unit.resolve_struct(&sname, &HashMap::new())?;
                    if let Some((fi, f)) = si.fields.iter().enumerate().find(|(_, f)| f.name == field) {
                        match &f.ty {
                            Ty::Ref(Space::Thread | Space::Threadgroup, inner) if !inner.is_handle() => {
                                if let Some(pv) = self.val_struct_ptrs.get(&ptr).and_then(|m| m.get(&fi))
                                    .or_else(|| self.struct_ptrs.get(&(sname.clone(), fi)))
                                    .cloned()
                                {
                                    let st = self.unit.spv_ty(&mut self.b, inner);
                                    let id = self.b.inst(OP_LOAD, st, &[pv.id]);
                                    return Ok(Val { id, ty: (**inner).clone() });
                                }
                            }
                            Ty::Ref(Space::Device | Space::Constant, inner) => {
                                let u64t = self.b.ty_int(64, 0);
                                let ci = self.b.const_u32(fi as u32);
                                let fp = self.access_chain(ptr, u64t, &[ci]);
                                let addr = self.b.inst(OP_LOAD, u64t, &[fp]);
                                return self.load_from_bda(addr, inner);
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
            self.emit_expr(base)?
        };
        let bv = match bv.ty {
            Ty::Ref(Space::Device | Space::Constant, inner) => self.load_from_bda(bv.id, &inner)?,
            Ty::Ref(Space::Thread | Space::Threadgroup, inner) if !inner.is_handle() => {
                let st = self.unit.spv_ty(&mut self.b, &inner);
                let id = self.b.inst(OP_LOAD, st, &[bv.id]);
                Val { id, ty: *inner }
            }
            Ty::Ref(_, inner) => Val { id: bv.id, ty: *inner },
            _ => bv,
        };
        match &bv.ty {
            Ty::Struct(sname) => {
                let si = self.unit.resolve_struct(sname, &HashMap::new())?;
                let (fi, f) = si.fields.iter().enumerate().find(|(_, f)| f.name == field)
                    .ok_or_else(|| format!("no field '{field}' on '{sname}'"))?;
                if let Ty::Ref(Space::Thread | Space::Threadgroup, inner) = &f.ty {
                    if !inner.is_handle() {
                        if let Some(pv) = self.val_struct_ptrs.get(&bv.id).and_then(|m| m.get(&fi))
                            .or_else(|| self.struct_ptrs.get(&(sname.clone(), fi)))
                            .cloned()
                        {
                            let st = self.unit.spv_ty(&mut self.b, inner);
                            let id = self.b.inst(OP_LOAD, st, &[pv.id]);
                            return Ok(Val { id, ty: (**inner).clone() });
                        }
                    }
                }
                if let Ty::Ref(Space::Device | Space::Constant, inner) = &f.ty {
                    let u64t = self.b.ty_int(64, 0);
                    let addr = self.b.inst(OP_COMPOSITE_EXTRACT, u64t, &[bv.id, fi as u32]);
                    return self.load_from_bda(addr, inner);
                }
                if is_non_handle_local_ptr(&f.ty) {
                    if let Some(pv) = self.val_struct_ptrs.get(&bv.id).and_then(|m| m.get(&fi))
                        .or_else(|| self.struct_ptrs.get(&(sname.clone(), fi)))
                        .cloned()
                    {
                        return Ok(pv);
                    }
                }
                let fspv = self.unit.spv_ty(&mut self.b, &f.ty);
                let id = self.b.inst(OP_COMPOSITE_EXTRACT, fspv, &[bv.id, fi as u32]);
                Ok(Val { id, ty: f.ty.clone() })
            }
            Ty::Vec(sc, n, _) => {
                let (sc, n) = (*sc, *n);
                let comps = parse_swizzle(field, n).ok_or_else(|| format!("invalid swizzle '.{field}'"))?;
                self.extract_swizzle(bv, sc, &comps)
            }
            _ => Err(format!("member '.{field}' on {:?}", bv.ty)),
        }
    }

    fn extract_swizzle(&mut self, bv: Val, sc: Scalar, comps: &[u8]) -> Result<Val, String> {
        let sspv = sc.spv(&mut self.b);
        if comps.len() == 1 {
            let id = self.b.inst(OP_COMPOSITE_EXTRACT, sspv, &[bv.id, comps[0] as u32]);
            Ok(Val { id, ty: Ty::Scalar(sc) })
        } else {
            let vt = self.b.ty_vec(sspv, comps.len() as u32);
            let mut ops = vec![bv.id, bv.id];
            for &c in comps {
                ops.push(c as u32);
            }
            let id = self.b.inst(OP_VECTOR_SHUFFLE, vt, &ops);
            Ok(Val { id, ty: Ty::vec(sc, comps.len() as u8) })
        }
    }

    fn emit_index(&mut self, base: &Expr, idx: &Expr) -> Result<Val, String> {
        if let Ok(lv) = self.emit_lval(&Expr::Index(Box::new(base.clone()), Box::new(idx.clone()))) {
            return self.load_lval(&lv);
        }
        let bv = self.emit_expr(base)?;
        let iv = self.emit_expr(idx)?;
        match &bv.ty {
            Ty::Vec(sc, _, _) => {
                let i32v = self.coerce_val(iv, &Ty::Scalar(Scalar::I32))?.id;
                let st = sc.spv(&mut self.b);
                let id = self.b.inst(OP_VECTOR_EXTRACT_DYNAMIC, st, &[bv.id, i32v]);
                Ok(Val { id, ty: Ty::Scalar(*sc) })
            }
            Ty::Mat(sc, _, rows) => {
                let i32v = self.coerce_val(iv, &Ty::Scalar(Scalar::I32))?.id;
                let col_ty = Ty::vec(*sc, *rows);
                let mspv = self.unit.spv_ty(&mut self.b, &bv.ty);
                let lv = self.b.fn_var(mspv);
                self.b.inst_void(OP_STORE, &[lv, bv.id]);
                let cspv = self.unit.spv_ty(&mut self.b, &col_ty);
                let pcol = self.b.ty_ptr(SC_FUNCTION, cspv);
                let cp = self.b.inst(OP_ACCESS_CHAIN, pcol, &[lv, i32v]);
                let id = self.b.inst(OP_LOAD, cspv, &[cp]);
                Ok(Val { id, ty: col_ty })
            }
            Ty::Array(el, _) => {
                let i32v = self.coerce_val(iv, &Ty::Scalar(Scalar::I32))?.id;
                let aspv = self.unit.spv_ty(&mut self.b, &bv.ty);
                let lv = self.b.fn_var(aspv);
                self.b.inst_void(OP_STORE, &[lv, bv.id]);
                let espv = self.unit.spv_ty(&mut self.b, el);
                let pel = self.b.ty_ptr(SC_FUNCTION, espv);
                let ep = self.b.inst(OP_ACCESS_CHAIN, pel, &[lv, i32v]);
                let id = self.b.inst(OP_LOAD, espv, &[ep]);
                Ok(Val { id, ty: (**el).clone() })
            }
            Ty::Ref(Space::Device | Space::Constant, inner) => {
                let i32v = self.coerce_val(iv, &Ty::Scalar(Scalar::I32))?.id;
                match inner.as_ref() {
                    Ty::Array(el, _) => {
                        let stride = align_up(self.unit.size_of(el), self.unit.align_of(el)) as u64;
                        let u64t = self.b.ty_int(64, 0);
                        let i64v = self.b.inst(OP_S_CONVERT, u64t, &[i32v]);
                        let sc = self.b.const_u64(stride);
                        let off = self.b.inst(OP_IMUL, u64t, &[i64v, sc]);
                        let ea = self.b.inst(OP_IADD, u64t, &[bv.id, off]);
                        self.load_from_bda(ea, el)
                    }
                    Ty::Vec(sc, _, _) => {
                        let v = self.load_from_bda(bv.id, inner)?;
                        let st = sc.spv(&mut self.b);
                        let id = self.b.inst(OP_VECTOR_EXTRACT_DYNAMIC, st, &[v.id, i32v]);
                        Ok(Val { id, ty: Ty::Scalar(*sc) })
                    }
                    Ty::Mat(sc, _, rows) => {
                        let col_ty = Ty::vec(*sc, *rows);
                        let stride = align_up(self.unit.size_of(&col_ty), self.unit.align_of(&col_ty)) as u64;
                        let u64t = self.b.ty_int(64, 0);
                        let i64v = self.b.inst(OP_S_CONVERT, u64t, &[i32v]);
                        let sc_id = self.b.const_u64(stride);
                        let off = self.b.inst(OP_IMUL, u64t, &[i64v, sc_id]);
                        let ea = self.b.inst(OP_IADD, u64t, &[bv.id, off]);
                        self.load_from_bda(ea, &col_ty)
                    }
                    _ => Err(format!("cannot index {:?}", bv.ty)),
                }
            }
            _ => Err(format!("cannot index {:?}", bv.ty)),
        }
    }

    // ---- Constructors & Coercions ----

    fn emit_construct(&mut self, ty: &Ty, args: &[Expr]) -> Result<Val, String> {
        let spv = self.unit.spv_ty(&mut self.b, ty);
        if args.is_empty() && !matches!(ty, Ty::Struct(_)) {
            return Ok(Val { id: self.b.const_null(spv), ty: ty.clone() });
        }
        match ty {
            Ty::Scalar(_) => {
                let v = self.emit_expr(&args[0])?;
                self.coerce_val(v, ty)
            }
            Ty::Vec(sc, n, _) => {
                // Single scalar splat: `float4(1.0)`
                if args.len() == 1 {
                    let v = self.emit_expr(&args[0])?;
                    return self.coerce_val(v, ty);
                }
                let mut comps = Vec::new();
                let sspv = sc.spv(&mut self.b);
                for a in args {
                    let av = self.emit_expr(a)?;
                    match av.ty {
                        Ty::Scalar(_) => comps.push(self.coerce_val(av, &Ty::Scalar(*sc))?.id),
                        Ty::Vec(_, m, _) => {
                            let cv = self.coerce_val(av, &Ty::vec(*sc, m))?;
                            for i in 0..m as u32 {
                                comps.push(self.b.inst(OP_COMPOSITE_EXTRACT, sspv, &[cv.id, i]));
                            }
                        }
                        _ => return Err("invalid vector constructor argument".into()),
                    }
                }
                while comps.len() < *n as usize {
                    comps.push(self.b.const_null(sspv));
                }
                comps.truncate(*n as usize);
                let id = self.b.inst(OP_COMPOSITE_CONSTRUCT, spv, &comps);
                Ok(Val { id, ty: ty.clone() })
            }
            Ty::Mat(sc, cols, rows) => {
                let col_ty = Ty::vec(*sc, *rows);
                let col_spv = self.unit.spv_ty(&mut self.b, &col_ty);
                let sspv = sc.spv(&mut self.b);
                // Diagonal matrix: `float4x4(1.0)`
                if args.len() == 1 {
                    let v = self.emit_expr(&args[0])?;
                    if matches!(v.ty, Ty::Scalar(_)) {
                        let d = self.coerce_val(v, &Ty::Scalar(*sc))?.id;
                        let z = self.b.const_null(sspv);
                        let mut cids = Vec::new();
                        for c in 0..*cols {
                            let mut elems = vec![z; *rows as usize];
                            if (c as usize) < elems.len() {
                                elems[c as usize] = d;
                            }
                            cids.push(self.b.inst(OP_COMPOSITE_CONSTRUCT, col_spv, &elems));
                        }
                        let id = self.b.inst(OP_COMPOSITE_CONSTRUCT, spv, &cids);
                        return Ok(Val { id, ty: ty.clone() });
                    }
                    if let Ty::Mat(_, sc2, sr2) = v.ty {
                        // Submatrix / supermatrix conversion (e.g. float3x3(float4x4))
                        let z = self.b.const_null(sspv);
                        let one = self.const_one(&Ty::Scalar(*sc)).id;
                        let s_col_spv = self.unit.spv_ty(&mut self.b, &Ty::vec(*sc, sr2));
                        let mut cids = Vec::new();
                        for c in 0..*cols {
                            let mut elems = Vec::new();
                            for r in 0..*rows {
                                if c < sc2 && r < sr2 {
                                    let scol = self.b.inst(OP_COMPOSITE_EXTRACT, s_col_spv, &[v.id, c as u32]);
                                    elems.push(self.b.inst(OP_COMPOSITE_EXTRACT, sspv, &[scol, r as u32]));
                                } else {
                                    elems.push(if c == r { one } else { z });
                                }
                            }
                            cids.push(self.b.inst(OP_COMPOSITE_CONSTRUCT, col_spv, &elems));
                        }
                        let id = self.b.inst(OP_COMPOSITE_CONSTRUCT, spv, &cids);
                        return Ok(Val { id, ty: ty.clone() });
                    }
                }
                // Column vector arguments or flat scalars
                let mut flat = Vec::new();
                for a in args {
                    let av = self.emit_expr(a)?;
                    match av.ty {
                        Ty::Scalar(_) => flat.push(self.coerce_val(av, &Ty::Scalar(*sc))?.id),
                        Ty::Vec(_, m, _) => {
                            let cv = self.coerce_val(av, &Ty::vec(*sc, m))?;
                            for i in 0..m as u32 {
                                flat.push(self.b.inst(OP_COMPOSITE_EXTRACT, sspv, &[cv.id, i]));
                            }
                        }
                        _ => {}
                    }
                }
                let z = self.b.const_null(sspv);
                let mut cids = Vec::new();
                let mut k = 0;
                for _ in 0..*cols {
                    let mut elems = Vec::new();
                    for _ in 0..*rows {
                        elems.push(flat.get(k).copied().unwrap_or(z));
                        k += 1;
                    }
                    cids.push(self.b.inst(OP_COMPOSITE_CONSTRUCT, col_spv, &elems));
                }
                let id = self.b.inst(OP_COMPOSITE_CONSTRUCT, spv, &cids);
                Ok(Val { id, ty: ty.clone() })
            }
            Ty::Struct(sname) => {
                let si = self.unit.resolve_struct(sname, &HashMap::new())?;
                if !args.iter().any(|a| matches!(a, Expr::Designated(..))) {
                    if let Some(ctor) = self.pick_struct_ctor(&si, args.len()) {
                        return self.emit_struct_ctor(sname, &si, &ctor, args);
                    }
                }
                if args.is_empty() && si.fields.iter().all(|f| f.default.is_none()) {
                    return Ok(Val { id: self.b.const_null(spv), ty: ty.clone() });
                }
                let mut fids: Vec<Option<u32>> = vec![None; si.fields.len()];
                let mut ptr_fields: HashMap<usize, Val> = HashMap::new();
                let mut pos = 0usize;
                for a in args {
                    if let Expr::Designated(fname, inner) = a {
                        if let Some((fi, f)) = si.fields.iter().enumerate().find(|(_, f)| f.name == *fname) {
                            if let Ty::Ref(Space::Device | Space::Constant, _) = &f.ty {
                                if let Ok(LVal::Bda(addr, _)) = self.emit_lval(inner) {
                                    fids[fi] = Some(addr);
                                    pos = fi + 1;
                                    continue;
                                }
                            }
                            if let Ty::Ref(Space::Thread | Space::Threadgroup, r_in) = &f.ty {
                                if !r_in.is_handle() {
                                    if let Ok(LVal::Local(p, t)) = self.emit_lval(inner) {
                                        let pv = Val { id: p, ty: Ty::Ptr(Space::Thread, Box::new(t)) };
                                        ptr_fields.insert(fi, pv.clone());
                                        self.struct_ptrs.insert((sname.clone(), fi), pv);
                                        fids[fi] = Some(self.b.const_u32(0));
                                        pos = fi + 1;
                                        continue;
                                    }
                                }
                            }
                            let v = self.emit_init(inner, &f.ty)?;
                            if is_non_handle_local_ptr(&f.ty) {
                                ptr_fields.insert(fi, v.clone());
                                self.struct_ptrs.insert((sname.clone(), fi), v);
                                fids[fi] = Some(self.b.const_u32(0));
                            } else {
                                fids[fi] = Some(v.id);
                            }
                            pos = fi + 1;
                        }
                    } else if pos < si.fields.len() {
                        let fty = si.fields[pos].ty.clone();
                        if let Ty::Ref(Space::Device | Space::Constant, _) = &fty {
                            if let Ok(LVal::Bda(addr, _)) = self.emit_lval(a) {
                                fids[pos] = Some(addr);
                                pos += 1;
                                continue;
                            }
                        }
                        if let Ty::Ref(Space::Thread | Space::Threadgroup, r_in) = &fty {
                            if !r_in.is_handle() {
                                if let Ok(LVal::Local(p, t)) = self.emit_lval(a) {
                                    let pv = Val { id: p, ty: Ty::Ptr(Space::Thread, Box::new(t)) };
                                    ptr_fields.insert(pos, pv.clone());
                                    self.struct_ptrs.insert((sname.clone(), pos), pv);
                                    fids[pos] = Some(self.b.const_u32(0));
                                    pos += 1;
                                    continue;
                                }
                            }
                        }
                        let v = self.emit_init(a, &fty)?;
                        if is_non_handle_local_ptr(&fty) {
                            ptr_fields.insert(pos, v.clone());
                            self.struct_ptrs.insert((sname.clone(), pos), v);
                            fids[pos] = Some(self.b.const_u32(0));
                        } else {
                            fids[pos] = Some(v.id);
                        }
                        pos += 1;
                    }
                }
                let mut final_ids = Vec::with_capacity(si.fields.len());
                for (i, f) in si.fields.iter().enumerate() {
                    if let Some(id) = fids[i] {
                        final_ids.push(id);
                    } else if is_non_handle_local_ptr(&f.ty) {
                        final_ids.push(self.b.const_u32(0));
                    } else if let Some(def) = &f.default {
                        final_ids.push(self.emit_init(def, &f.ty)?.id);
                    } else {
                        let fspv = self.unit.spv_ty(&mut self.b, &f.ty);
                        final_ids.push(self.b.const_null(fspv));
                    }
                }
                let id = if final_ids.is_empty() {
                    self.b.const_null(spv)
                } else {
                    self.b.inst(OP_COMPOSITE_CONSTRUCT, spv, &final_ids)
                };
                if !ptr_fields.is_empty() {
                    self.val_struct_ptrs.insert(id, ptr_fields);
                }
                Ok(Val { id, ty: ty.clone() })
            }
            Ty::Array(el, n) => {
                let espv = self.unit.spv_ty(&mut self.b, el);
                let mut ids = Vec::with_capacity(*n as usize);
                for a in args.iter().take(*n as usize) {
                    ids.push(self.emit_init(a, el)?.id);
                }
                while ids.len() < *n as usize {
                    ids.push(self.b.const_null(espv));
                }
                let id = self.b.inst(OP_COMPOSITE_CONSTRUCT, spv, &ids);
                Ok(Val { id, ty: ty.clone() })
            }
            _ => Ok(Val { id: self.b.const_null(spv), ty: ty.clone() }),
        }
    }

    fn pick_struct_ctor(&self, si: &StructInfo, arg_count: usize) -> Option<Rc<FuncDecl>> {
        let mut best: Option<Rc<FuncDecl>> = None;
        for m in &si.methods {
            if !matches!(m.name, FnName::Ctor) || m.deleted || m.is_static {
                continue;
            }
            if arg_count <= m.params.len() && m.params[arg_count..].iter().all(|p| p.default.is_some()) {
                if m.params.len() == arg_count {
                    return Some(m.clone());
                }
                if best.is_none() {
                    best = Some(m.clone());
                }
            }
        }
        best
    }

    fn emit_struct_ctor(&mut self, sname: &str, si: &StructInfo, ctor: &FuncDecl, args: &[Expr]) -> Result<Val, String> {
        let saved_subs = self.tsubs.clone();
        let saved_tvals = self.tvals.clone();
        self.tsubs.extend(si.aliases.clone());
        self.tvals.extend(si.tvals.clone());

        let mut arg_vals: Vec<Option<Val>> = Vec::with_capacity(args.len());
        let mut arg_lvals: Vec<Option<LVal>> = Vec::with_capacity(args.len());
        for (i, a) in args.iter().enumerate() {
            let pty = self.resolve_ty(&ctor.params[i].ty)?;
            let lv = self.emit_lval(a).ok();
            if matches!(pty, Ty::Ref(_, _)) && matches!(lv, Some(LVal::Local(..)) | Some(LVal::Bda(..))) {
                arg_vals.push(None);
            } else {
                arg_vals.push(Some(self.emit_expr(a)?));
            }
            arg_lvals.push(lv);
        }

        let this_ty = Ty::Struct(sname.to_string());
        let spv = self.unit.spv_ty(&mut self.b, &this_ty);
        let this_ptr = self.b.fn_var(spv);
        let z = self.b.const_null(spv);
        self.b.inst_void(OP_STORE, &[this_ptr, z]);

        let inited_names: std::collections::HashSet<&str> =
            ctor.ctor_inits.iter().map(|(n, _)| n.as_str()).collect();
        for (fi, f) in si.fields.iter().enumerate() {
            if !inited_names.contains(f.name.as_str()) {
                if let Some(def) = &f.default {
                    if !is_non_handle_local_ptr(&f.ty) && !matches!(f.ty, Ty::Ref(_, _)) {
                        let v = self.emit_init(def, &f.ty)?;
                        let fspv = self.unit.spv_ty(&mut self.b, &f.ty);
                        let pt = self.b.ty_ptr(SC_FUNCTION, fspv);
                        let ci = self.b.const_u32(fi as u32);
                        let fp = self.b.inst(OP_ACCESS_CHAIN, pt, &[this_ptr, ci]);
                        self.b.inst_void(OP_STORE, &[fp, v.id]);
                    }
                }
            }
        }

        self.push_scope();
        let mut param_names: std::collections::HashSet<String> = std::collections::HashSet::new();
        for (i, p) in ctor.params.iter().enumerate() {
            let pname = p.name.clone().unwrap_or_default();
            if !pname.is_empty() {
                param_names.insert(pname.clone());
            }
            let pty = self.resolve_ty(&p.ty)?;
            if matches!(pty, Ty::Ref(_, _)) {
                if let Some(Some(lv)) = arg_lvals.get(i) {
                    match lv {
                        LVal::Local(ptr, t) => {
                            self.bind(pname, Binding::Local(*ptr, t.clone()));
                            continue;
                        }
                        LVal::Bda(addr, t) => {
                            self.bind(pname, Binding::BdaRef(*addr, t.clone()));
                            continue;
                        }
                        _ => {}
                    }
                }
            }
            let val = if let Some(Some(v)) = arg_vals.get(i) {
                self.coerce_val(v.clone(), pty.deref_ref())?
            } else if let Some(def) = &p.default {
                self.emit_init(def, pty.deref_ref())?
            } else {
                let st = self.unit.spv_ty(&mut self.b, pty.deref_ref());
                Val { id: self.b.const_null(st), ty: pty.deref_ref().clone() }
            };
            let concrete = pty.deref_ref().clone();
            if matches!(concrete, Ty::Ptr(Space::Thread | Space::Threadgroup, _)) {
                self.bind(pname, Binding::Value(val));
                continue;
            }
            let pspv = self.unit.spv_ty(&mut self.b, &concrete);
            let lv = self.b.fn_var(pspv);
            self.b.inst_void(OP_STORE, &[lv, val.id]);
            if let Some(m) = self.val_struct_ptrs.get(&val.id).cloned() {
                self.val_struct_ptrs.insert(lv, m);
            }
            self.bind(pname, Binding::Local(lv, concrete));
        }

        let mut ptr_fields: HashMap<usize, Val> = HashMap::new();
        for (init_name, init_args) in &ctor.ctor_inits {
            let Some((fi, f)) = si.fields.iter().enumerate().find(|(_, f)| f.name == *init_name) else {
                continue;
            };
            match &f.ty {
                Ty::Ref(sp @ (Space::Thread | Space::Threadgroup), inner) if !inner.is_handle() => {
                    if let Some(arg0) = init_args.first() {
                        let pv = if let Ok(LVal::Local(p, t)) = self.emit_lval(arg0) {
                            Val { id: p, ty: Ty::Ptr(*sp, Box::new(t)) }
                        } else {
                            let v = self.emit_init(arg0, inner)?;
                            let st = self.unit.spv_ty(&mut self.b, inner);
                            let lv = self.b.fn_var(st);
                            self.b.inst_void(OP_STORE, &[lv, v.id]);
                            Val { id: lv, ty: Ty::Ptr(*sp, inner.clone()) }
                        };
                        ptr_fields.insert(fi, pv.clone());
                        self.struct_ptrs.insert((sname.to_string(), fi), pv);
                    }
                }
                Ty::Ref(Space::Device | Space::Constant, _) => {
                    if let Some(arg0) = init_args.first() {
                        let addr = if let Ok(LVal::Bda(a, _)) = self.emit_lval(arg0) {
                            a
                        } else {
                            self.emit_expr(arg0)?.id
                        };
                        let u64t = self.b.ty_int(64, 0);
                        let pt = self.b.ty_ptr(SC_FUNCTION, u64t);
                        let ci = self.b.const_u32(fi as u32);
                        let fp = self.b.inst(OP_ACCESS_CHAIN, pt, &[this_ptr, ci]);
                        self.b.inst_void(OP_STORE, &[fp, addr]);
                    }
                }
                _ if is_non_handle_local_ptr(&f.ty) => {
                    if let Some(arg0) = init_args.first() {
                        let v = self.emit_init(arg0, &f.ty)?;
                        ptr_fields.insert(fi, v.clone());
                        self.struct_ptrs.insert((sname.to_string(), fi), v);
                    }
                }
                _ => {
                    let target_ty = f.ty.deref_ref();
                    let v = if init_args.len() == 1 {
                        self.emit_init(&init_args[0], target_ty)?
                    } else {
                        self.emit_construct(target_ty, init_args)?
                    };
                    let fspv = self.unit.spv_ty(&mut self.b, &f.ty);
                    let pt = self.b.ty_ptr(SC_FUNCTION, fspv);
                    let ci = self.b.const_u32(fi as u32);
                    let fp = self.b.inst(OP_ACCESS_CHAIN, pt, &[this_ptr, ci]);
                    self.b.inst_void(OP_STORE, &[fp, v.id]);
                    if let Some(m) = self.val_struct_ptrs.get(&v.id).cloned() {
                        self.val_struct_ptrs.insert(fp, m);
                    }
                }
            }
        }
        if !ptr_fields.is_empty() {
            self.val_struct_ptrs.insert(this_ptr, ptr_fields);
        }

        if let Some(body) = &ctor.body {
            let has_stmts = !matches!(body.as_ref(), Stmt::Block(stmts) if stmts.is_empty());
            if has_stmts {
                self.bind("this".into(), Binding::Local(this_ptr, this_ty.clone()));
                for (fi, f) in si.fields.iter().enumerate() {
                    if param_names.contains(&f.name) {
                        continue;
                    }
                    match &f.ty {
                        Ty::Ref(Space::Thread | Space::Threadgroup, inner) if !inner.is_handle() => {
                            if let Some(pv) = self.val_struct_ptrs.get(&this_ptr).and_then(|m| m.get(&fi))
                                .or_else(|| self.struct_ptrs.get(&(sname.to_string(), fi)))
                                .cloned()
                            {
                                self.bind(f.name.clone(), Binding::Local(pv.id, (**inner).clone()));
                            }
                        }
                        Ty::Ref(Space::Thread | Space::Threadgroup, inner) if inner.is_handle() => {
                            let fspv = self.unit.spv_ty(&mut self.b, &f.ty);
                            let pt = self.b.ty_ptr(SC_FUNCTION, fspv);
                            let ci = self.b.const_u32(fi as u32);
                            let fp = self.b.inst(OP_ACCESS_CHAIN, pt, &[this_ptr, ci]);
                            let h = self.b.inst(OP_LOAD, fspv, &[fp]);
                            self.bind(f.name.clone(), Binding::Value(Val { id: h, ty: (**inner).clone() }));
                        }
                        Ty::Ref(Space::Device | Space::Constant, inner) => {
                            let u64t = self.b.ty_int(64, 0);
                            let pt = self.b.ty_ptr(SC_FUNCTION, u64t);
                            let ci = self.b.const_u32(fi as u32);
                            let fp = self.b.inst(OP_ACCESS_CHAIN, pt, &[this_ptr, ci]);
                            let addr = self.b.inst(OP_LOAD, u64t, &[fp]);
                            self.bind(f.name.clone(), Binding::BdaRef(addr, (**inner).clone()));
                        }
                        _ if is_non_handle_local_ptr(&f.ty) => {
                            if let Some(pv) = self.val_struct_ptrs.get(&this_ptr).and_then(|m| m.get(&fi))
                                .or_else(|| self.struct_ptrs.get(&(sname.to_string(), fi)))
                                .cloned()
                            {
                                self.bind(f.name.clone(), Binding::Value(pv));
                            }
                        }
                        _ => {
                            let fspv = self.unit.spv_ty(&mut self.b, &f.ty);
                            let pt = self.b.ty_ptr(SC_FUNCTION, fspv);
                            let ci = self.b.const_u32(fi as u32);
                            let fp = self.b.inst(OP_ACCESS_CHAIN, pt, &[this_ptr, ci]);
                            self.bind(f.name.clone(), Binding::Local(fp, f.ty.clone()));
                        }
                    }
                }
                let hdr = self.b.id();
                let body_lbl = self.b.id();
                let cont_lbl = self.b.id();
                let merge_lbl = self.b.id();
                let c_true = self.b.const_bool(true);
                let c_false = self.b.const_bool(false);
                self.b.inst_void(OP_BRANCH, &[hdr]);
                self.b.label(hdr);
                self.b.inst_void(OP_LOOP_MERGE, &[merge_lbl, cont_lbl, 0]);
                self.b.inst_void(OP_BRANCH_CONDITIONAL, &[c_true, body_lbl, cont_lbl]);
                self.b.label(body_lbl);
                self.inline_ret.push(InlineRetCtx { ret_var: None, ret_ty: Ty::Void, merge_lbl });
                self.emit_stmt(body)?;
                self.inline_ret.pop();
                if !self.b.block_terminated {
                    self.b.inst_void(OP_BRANCH, &[cont_lbl]);
                }
                self.b.label(cont_lbl);
                self.b.inst_void(OP_BRANCH_CONDITIONAL, &[c_false, hdr, merge_lbl]);
                self.b.label(merge_lbl);
            }
        }

        self.pop_scope();
        self.tsubs = saved_subs;
        self.tvals = saved_tvals;

        let res_id = self.b.inst(OP_LOAD, spv, &[this_ptr]);
        if let Some(m) = self.val_struct_ptrs.get(&this_ptr).cloned() {
            self.val_struct_ptrs.insert(res_id, m);
        }
        Ok(Val { id: res_id, ty: this_ty })
    }

    fn coerce_val(&mut self, v: Val, target: &Ty) -> Result<Val, String> {
        if v.ty == *target {
            return Ok(v);
        }
        // Packed <-> unpacked vec of same scalar & length is identical in SSA registers.
        if let (Ty::Vec(s1, n1, _), Ty::Vec(s2, n2, _)) = (&v.ty, target) {
            if s1 == s2 && n1 == n2 {
                return Ok(Val { id: v.id, ty: target.clone() });
            }
        }
        // Vector -> Scalar (extract component 0)
        if let (Ty::Vec(ssc, _, _), Ty::Scalar(dsc)) = (&v.ty, target) {
            let st = ssc.spv(&mut self.b);
            let e0 = self.b.inst(OP_COMPOSITE_EXTRACT, st, &[v.id, 0]);
            return self.coerce_val(Val { id: e0, ty: Ty::Scalar(*ssc) }, &Ty::Scalar(*dsc));
        }
        // Vector(N) -> Vector(M) (truncate or zero-pad)
        if let (Ty::Vec(ssc, sn, _), Ty::Vec(dsc, dn, _)) = (&v.ty, target) {
            if sn != dn {
                let sst = ssc.spv(&mut self.b);
                let dst = dsc.spv(&mut self.b);
                let mut comps = Vec::with_capacity(*dn as usize);
                for i in 0..*dn {
                    if i < *sn {
                        let c = self.b.inst(OP_COMPOSITE_EXTRACT, sst, &[v.id, i as u32]);
                        let cv = self.coerce_val(Val { id: c, ty: Ty::Scalar(*ssc) }, &Ty::Scalar(*dsc))?;
                        comps.push(cv.id);
                    } else {
                        comps.push(self.b.const_null(dst));
                    }
                }
                let vt = self.unit.spv_ty(&mut self.b, target);
                let id = self.b.inst(OP_COMPOSITE_CONSTRUCT, vt, &comps);
                return Ok(Val { id, ty: target.clone() });
            }
        }
        // Matrix(C1, R1) -> Matrix(C2, R2) (extract upper-left submatrix, identity-pad if expanding)
        if let (Ty::Mat(ssc, sc, sr), Ty::Mat(dsc, dc, dr)) = (&v.ty, target) {
            let scol_spv = self.unit.spv_ty(&mut self.b, &Ty::vec(*ssc, *sr));
            let dcol_spv = self.unit.spv_ty(&mut self.b, &Ty::vec(*dsc, *dr));
            let s_spv = ssc.spv(&mut self.b);
            let d_spv = dsc.spv(&mut self.b);
            let zero = self.b.const_null(d_spv);
            let one = self.const_one(&Ty::Scalar(*dsc)).id;
            let mut cols = Vec::with_capacity(*dc as usize);
            for c in 0..*dc {
                let mut rows = Vec::with_capacity(*dr as usize);
                if c < *sc {
                    let scol = self.b.inst(OP_COMPOSITE_EXTRACT, scol_spv, &[v.id, c as u32]);
                    for r in 0..*dr {
                        if r < *sr {
                            let el = self.b.inst(OP_COMPOSITE_EXTRACT, s_spv, &[scol, r as u32]);
                            let cv = self.coerce_val(Val { id: el, ty: Ty::Scalar(*ssc) }, &Ty::Scalar(*dsc))?;
                            rows.push(cv.id);
                        } else {
                            rows.push(if c == r { one } else { zero });
                        }
                    }
                } else {
                    for r in 0..*dr {
                        rows.push(if c == r { one } else { zero });
                    }
                }
                cols.push(self.b.inst(OP_COMPOSITE_CONSTRUCT, dcol_spv, &rows));
            }
            let mt = self.unit.spv_ty(&mut self.b, target);
            let id = self.b.inst(OP_COMPOSITE_CONSTRUCT, mt, &cols);
            return Ok(Val { id, ty: target.clone() });
        }
        // Scalar -> Vector splat
        if let (Ty::Scalar(_), Ty::Vec(dsc, dn, _)) = (&v.ty, target) {
            let sv = self.coerce_val(v, &Ty::Scalar(*dsc))?;
            let vt = self.unit.spv_ty(&mut self.b, target);
            let comps = vec![sv.id; *dn as usize];
            let id = self.b.inst(OP_COMPOSITE_CONSTRUCT, vt, &comps);
            return Ok(Val { id, ty: target.clone() });
        }
        // Scalar -> Scalar or Vec(N) -> Vec(N) numeric conversion
        if let (Some(ssc), Some(dsc)) = (v.ty.scalar(), target.scalar()) {
            let sn = v.ty.vec_len();
            let dn = target.vec_len();
            if sn == dn && sn >= 1 {
                if ssc == dsc {
                    return Ok(Val { id: v.id, ty: target.clone() });
                }
                let dst_spv = self.unit.spv_ty(&mut self.b, target);
                let id = if dsc == Scalar::Bool {
                    let src_spv = self.unit.spv_ty(&mut self.b, &v.ty);
                    let z = self.b.const_null(src_spv);
                    self.b.inst(if ssc.is_float() { OP_FUNORD_NOT_EQUAL } else { OP_INOT_EQUAL }, dst_spv, &[v.id, z])
                } else if ssc == Scalar::Bool {
                    let one = self.const_one(target).id;
                    let zero = self.b.const_null(dst_spv);
                    self.b.inst(OP_SELECT, dst_spv, &[v.id, one, zero])
                } else if ssc.is_float() && dsc.is_float() {
                    self.b.inst(OP_F_CONVERT, dst_spv, &[v.id])
                } else if ssc.is_float() && dsc.is_signed_int() {
                    self.b.inst(OP_CONVERT_F_TO_S, dst_spv, &[v.id])
                } else if ssc.is_float() && dsc.is_unsigned_int() {
                    self.b.inst(OP_CONVERT_F_TO_U, dst_spv, &[v.id])
                } else if ssc.is_signed_int() && dsc.is_float() {
                    self.b.inst(OP_CONVERT_S_TO_F, dst_spv, &[v.id])
                } else if ssc.is_unsigned_int() && dsc.is_float() {
                    self.b.inst(OP_CONVERT_U_TO_F, dst_spv, &[v.id])
                } else if ssc.bits() == dsc.bits() {
                    self.b.inst(OP_BITCAST, dst_spv, &[v.id])
                } else if dsc.is_signed_int() && ssc.is_signed_int() {
                    self.b.inst(OP_S_CONVERT, dst_spv, &[v.id])
                } else {
                    self.b.inst(OP_U_CONVERT, dst_spv, &[v.id])
                };
                return Ok(Val { id, ty: target.clone() });
            }
        }
        // Array(T1, N1) -> Array(T2, N2): coerce elements and zero-pad or truncate to exact target length.
        if let (Ty::Array(sel, sn), Ty::Array(del, dn)) = (&v.ty, target) {
            let sel_spv = self.unit.spv_ty(&mut self.b, sel);
            let del_spv = self.unit.spv_ty(&mut self.b, del);
            let mut elems = Vec::with_capacity(*dn as usize);
            for i in 0..*dn {
                if i < *sn {
                    let ev = self.b.inst(OP_COMPOSITE_EXTRACT, sel_spv, &[v.id, i]);
                    let cv = self.coerce_val(Val { id: ev, ty: (**sel).clone() }, del)?;
                    elems.push(cv.id);
                } else {
                    elems.push(self.b.const_null(del_spv));
                }
            }
            let at = self.unit.spv_ty(&mut self.b, target);
            let id = self.b.inst(OP_COMPOSITE_CONSTRUCT, at, &elems);
            return Ok(Val { id, ty: target.clone() });
        }
        // Pointer casts: BDA (Device/Constant) stays BDA u64; never silently turn BDA into Threadgroup/Thread
        if let (Ty::Ptr(src_sp, _), Ty::Ptr(dst_sp, dst_inner)) = (&v.ty, target) {
            let eff_sp = if matches!(src_sp, Space::Device | Space::Constant) { *src_sp } else { *dst_sp };
            return Ok(Val { id: v.id, ty: Ty::Ptr(eff_sp, dst_inner.clone()) });
        }
        Ok(Val { id: v.id, ty: target.clone() })
    }

    fn emit_bitcast(&mut self, v: Val, target: &Ty) -> Result<Val, String> {
        if v.ty == *target {
            return Ok(v);
        }
        if let (Ty::Ptr(src_sp, _), Ty::Ptr(dst_sp, dst_inner)) = (&v.ty, target) {
            let eff_sp = if matches!(src_sp, Space::Device | Space::Constant) { *src_sp } else { *dst_sp };
            return Ok(Val { id: v.id, ty: Ty::Ptr(eff_sp, dst_inner.clone()) });
        }
        let dst = self.unit.spv_ty(&mut self.b, target);
        let id = self.b.inst(OP_BITCAST, dst, &[v.id]);
        Ok(Val { id, ty: target.clone() })
    }

    fn to_bool(&mut self, v: Val) -> Result<u32, String> {
        Ok(self.coerce_val(v, &Ty::Scalar(Scalar::Bool))?.id)
    }

    fn const_one(&mut self, ty: &Ty) -> Val {
        let sc = ty.scalar().unwrap_or(Scalar::F32);
        let s1 = match sc {
            Scalar::Bool => self.b.const_bool(true),
            Scalar::F16 => self.b.const_f16(f32_to_f16_bits(1.0)),
            Scalar::F32 => self.b.const_f32(1.0),
            Scalar::F64 => self.b.const_f64(1.0),
            Scalar::I64 => self.b.const_i64(1),
            Scalar::U64 => self.b.const_u64(1),
            other => {
                let st = other.spv(&mut self.b);
                self.b.const_scalar(st, &[1])
            }
        };
        let n = ty.vec_len();
        if n > 1 {
            let vt = self.unit.spv_ty(&mut self.b, ty);
            let comps = vec![s1; n as usize];
            Val { id: self.b.const_comp(vt, &comps), ty: ty.clone() }
        } else {
            Val { id: s1, ty: Ty::Scalar(sc) }
        }
    }

    // ---- Calls: methods, texture ops, stdlib, user functions & templates ----

    fn emit_call(&mut self, callee: &Expr, args: &[Expr]) -> Result<Val, String> {
        // Method call: `obj.method(args)`
        if let Expr::Member(obj_e, method, arrow, mtargs) = callee {
            let mut arrow_lv: Option<LVal> = None;
            let obj_v = if *arrow {
                let pv = self.emit_expr(obj_e)?;
                match pv.ty {
                    Ty::Ptr(Space::Device | Space::Constant, inner) => {
                        arrow_lv = Some(LVal::Bda(pv.id, (*inner).clone()));
                        self.load_from_bda(pv.id, &inner)?
                    }
                    Ty::Ptr(_, inner) if inner.is_handle() => Val { id: pv.id, ty: *inner },
                    Ty::Ptr(_, inner) => {
                        arrow_lv = Some(LVal::Local(pv.id, (*inner).clone()));
                        let st = self.unit.spv_ty(&mut self.b, &inner);
                        Val { id: self.b.inst(OP_LOAD, st, &[pv.id]), ty: *inner }
                    }
                    _ => pv,
                }
            } else {
                self.emit_expr(obj_e)?
            };
            if let Ty::Texture { dim, elem, access, depth } = obj_v.ty {
                return self.emit_texture_method(obj_v.id, dim, elem, access, depth, method, args);
            }
            if let Ty::Struct(ref sname) = obj_v.ty {
                let si = self.unit.resolve_struct(sname, &HashMap::new())?;
                let mcands = self.filter_method_candidates(&si, method, mtargs.as_deref());
                if !mcands.is_empty() {
                    let saved_subs = self.tsubs.clone();
                    let saved_tv = self.tvals.clone();
                    self.tsubs.extend(si.aliases.clone());
                    self.tvals.extend(si.tvals.clone());
                    let picked = self.pick_overload_typed(&mcands, args)?;
                    self.tsubs = saved_subs;
                    self.tvals = saved_tv;
                    if let Some((mfd, pre_vals)) = picked {
                        let obj_lv = if *arrow { arrow_lv } else { self.emit_lval(obj_e).ok() };
                        if let Some((arg_vals, arg_lvals)) = pre_vals {
                            let mut subs = HashMap::new();
                            subs.extend(si.aliases);
                            return self.inline_call_full(&mfd, arg_vals, arg_lvals, subs, Some(obj_v), obj_lv);
                        }
                        return self.inline_method(&mfd, obj_v, obj_lv, args);
                    }
                }
            }
            return Err(format!("unsupported method '.{method}()' on {:?}", obj_v.ty));
        }

        // Named function / builtin / type constructor
        if let Expr::Name(q) = callee {
            let name = q.last();
            let targs = q.segs.last().and_then(|s| s.1.as_deref());

            // Compile-time `is_function_constant_defined(x)`
            if name == "is_function_constant_defined" {
                let defined = args.first().and_then(|a| {
                    if let Expr::Name(aq) = a {
                        self.unit.defined_func_consts.get(aq.last()).map(|(_, v)| v.is_some())
                    } else { None }
                }).unwrap_or(false);
                return Ok(Val { id: self.b.const_bool(defined), ty: Ty::Scalar(Scalar::Bool) });
            }

            // `discard_fragment()`
            if name == "discard_fragment" {
                self.b.inst_void(OP_KILL, &[]);
                return Ok(Val { id: 0, ty: Ty::Void });
            }

            // Barriers
            if name == "threadgroup_barrier" || name == "simdgroup_barrier" {
                let scope = self.b.const_u32(if name == "simdgroup_barrier" { 3 } else { 2 }); // Subgroup=3, Workgroup=2
                let sem = self.b.const_u32(0x108 | 0x40); // AcquireRelease | WorkgroupMemory | UniformMemory
                self.b.inst_void(OP_CONTROL_BARRIER, &[scope, scope, sem]);
                return Ok(Val { id: 0, ty: Ty::Void });
            }

            // Atomics (exact Metal stdlib names so user functions like `atomic_min` are not hijacked)
            if matches!(
                name,
                "atomic_load_explicit"
                    | "atomic_store_explicit"
                    | "atomic_exchange_explicit"
                    | "atomic_compare_exchange_weak_explicit"
                    | "atomic_compare_exchange_strong_explicit"
                    | "atomic_fetch_add_explicit"
                    | "atomic_fetch_sub_explicit"
                    | "atomic_fetch_min_explicit"
                    | "atomic_fetch_max_explicit"
                    | "atomic_fetch_and_explicit"
                    | "atomic_fetch_or_explicit"
                    | "atomic_fetch_xor_explicit"
            ) {
                return self.emit_atomic(name, args);
            }

            // SIMD-group & Quad ops (exact Metal stdlib names so user functions like `quad_solid_angle` are not hijacked)
            if matches!(
                name,
                "simd_is_first"
                    | "simd_all"
                    | "simd_any"
                    | "simd_ballot"
                    | "simd_broadcast_first"
                    | "simd_broadcast"
                    | "simd_shuffle"
                    | "simd_shuffle_down"
                    | "simd_shuffle_up"
                    | "simd_shuffle_xor"
                    | "quad_broadcast"
                    | "simd_sum"
                    | "simd_product"
                    | "simd_min"
                    | "simd_max"
                    | "simd_and"
                    | "simd_or"
                    | "simd_xor"
                    | "simd_prefix_inclusive_sum"
                    | "simd_prefix_exclusive_sum"
                    | "simd_prefix_inclusive_product"
                    | "simd_prefix_exclusive_product"
                    | "quad_sum"
                    | "quad_product"
                    | "quad_min"
                    | "quad_max"
                    | "quad_and"
                    | "quad_or"
                    | "quad_xor"
            ) {
                return self.emit_simd(name, args);
            }

            // Member method call inside a class/struct method (`sample_glyph_rgba(...)` -> `this->sample_glyph_rgba(...)`)
            if let Some(Binding::Local(this_ptr, Ty::Struct(sname))) = self.lookup("this") {
                if let Ok(si) = self.unit.resolve_struct(&sname, &HashMap::new()) {
                    let mcands = self.filter_method_candidates(&si, name, targs);
                    if !mcands.is_empty() {
                        let saved_subs = self.tsubs.clone();
                        let saved_tv = self.tvals.clone();
                        self.tsubs.extend(si.aliases.clone());
                        self.tvals.extend(si.tvals.clone());
                        let picked = self.pick_overload_typed(&mcands, args)?;
                        self.tsubs = saved_subs;
                        self.tvals = saved_tv;
                        if let Some((mfd, pre_vals)) = picked {
                            let this_ty = Ty::Struct(sname.clone());
                            let tv = Val { id: this_ptr, ty: this_ty.clone() };
                            if let Some((arg_vals, arg_lvals)) = pre_vals {
                                let mut subs = HashMap::new();
                                subs.extend(si.aliases);
                                return self.inline_call_full(&mfd, arg_vals, arg_lvals, subs, Some(tv), Some(LVal::Local(this_ptr, this_ty)));
                            }
                            return self.inline_method(&mfd, tv, Some(LVal::Local(this_ptr, this_ty)), args);
                        }
                    }
                }
            }

            // User-defined non-template function
            if let Some(cands) = self.unit.funcs.get(name).cloned() {
                if let Some((fd, pre_vals)) = self.pick_overload_typed(&cands, args)? {
                    if let Some((arg_vals, arg_lvals)) = pre_vals {
                        return self.inline_call_full(&fd, arg_vals, arg_lvals, HashMap::new(), None, None);
                    }
                    return self.inline_call(&fd, args, HashMap::new());
                }
            }

            // User-defined function template (`mx_mod<T1, T2>(x, y)`)
            if let Some(tcands) = self.unit.func_templates.get(name).cloned() {
                let matching: Vec<_> = tcands
                    .into_iter()
                    .filter(|(_, f)| {
                        f.body.is_some()
                            && args.len() <= f.params.len()
                            && f.params[args.len()..].iter().all(|p| p.default.is_some())
                    })
                    .collect();
                if !matching.is_empty() {
                    let mut arg_vals = Vec::with_capacity(args.len());
                    let mut arg_lvals = Vec::with_capacity(args.len());
                    for a in args {
                        arg_lvals.push(self.emit_lval(a).ok());
                        arg_vals.push(self.emit_expr(a)?);
                    }
                    for (tparams, fd) in matching {
                        let mut subs = HashMap::new();
                        let mut tvals_map: HashMap<String, i64> = HashMap::new();
                        for (i, tp) in tparams.iter().enumerate() {
                            if let Some(ta) = targs.and_then(|v| v.get(i)) {
                                match (&tp.kind, ta) {
                                    (TParamKind::Type(_), TArg::Type(te)) => {
                                        if let Ok(rt) = self.resolve_ty(te) {
                                            subs.insert(tp.name.clone(), rt);
                                            continue;
                                        }
                                    }
                                    (TParamKind::Value(_, _), TArg::Expr(e)) => {
                                        if let Some(v) = self.unit.eval_const_i64(e, &tvals_map) {
                                            tvals_map.insert(tp.name.clone(), v);
                                            continue;
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            // Deduce from parameter types (`T`, `vec<T, S>`, etc.)
                            for (pi, p) in fd.params.iter().enumerate() {
                                let Some(av) = arg_vals.get(pi) else { continue };
                                if let BaseType::Named(nq) = &p.ty.base {
                                    let seg = nq.segs.last().unwrap();
                                    if seg.0 == tp.name {
                                        subs.entry(tp.name.clone()).or_insert_with(|| av.ty.clone());
                                    } else if (seg.0 == "vec" || seg.0 == "packed_vec") && seg.1.is_some() {
                                        let pta = seg.1.as_deref().unwrap();
                                        if let Ty::Vec(sc, n, _) = av.ty {
                                            if let Some(TArg::Type(te0)) = pta.first() {
                                                if let BaseType::Named(q0) = &te0.base {
                                                    if q0.last() == tp.name {
                                                        subs.entry(tp.name.clone()).or_insert(Ty::Scalar(sc));
                                                    }
                                                }
                                            }
                                            if let Some(TArg::Expr(Expr::Name(q1))) = pta.get(1) {
                                                if q1.last() == tp.name {
                                                    tvals_map.entry(tp.name.clone()).or_insert(n as i64);
                                                }
                                            }
                                        }
                                    } else if let (Some(pta), Ty::Struct(inst_name)) = (seg.1.as_deref(), &av.ty) {
                                        // Deduce from struct template or alias template (`samplerBuffer<T, A>`, `_mtl_sampler<...>`)
                                        if let Some((tmpl_key, inst_ts, inst_tv)) = self.unit.struct_inst_specs.borrow().get(inst_name).cloned() {
                                            if seg.0 == tmpl_key {
                                                if let Some((st_params, _)) = self.unit.struct_templates.get(&tmpl_key) {
                                                    for (ak, pa) in pta.iter().enumerate() {
                                                        let Some(stp) = st_params.get(ak) else { break };
                                                        match pa {
                                                            TArg::Type(te_a) => {
                                                                if let BaseType::Named(qa) = &te_a.base {
                                                                    if qa.last() == tp.name {
                                                                        if let Some(ct) = inst_ts.get(&stp.name) {
                                                                            subs.entry(tp.name.clone()).or_insert_with(|| ct.clone());
                                                                        }
                                                                    }
                                                                }
                                                            }
                                                            TArg::Expr(Expr::Name(qa)) if qa.last() == tp.name => {
                                                                if let Some(&cv) = inst_tv.get(&stp.name) {
                                                                    tvals_map.entry(tp.name.clone()).or_insert(cv);
                                                                }
                                                            }
                                                            _ => {}
                                                        }
                                                    }
                                                }
                                            } else if let Some((at_params, at_te)) = self.unit.alias_templates.get(&seg.0) {
                                                if let BaseType::Named(aq) = &at_te.base {
                                                    let aseg = aq.segs.last().unwrap();
                                                    if aseg.0 == tmpl_key {
                                                        if let (Some(ata), Some((st_params, _))) = (aseg.1.as_deref(), self.unit.struct_templates.get(&tmpl_key)) {
                                                            // Map alias template param names -> concrete values from inst_ts/inst_tv
                                                            let mut alias_ts: HashMap<String, Ty> = HashMap::new();
                                                            let mut alias_tv: HashMap<String, i64> = HashMap::new();
                                                            for (ak, aa) in ata.iter().enumerate() {
                                                                let Some(stp) = st_params.get(ak) else { break };
                                                                match aa {
                                                                    TArg::Type(te_a) => {
                                                                        if let BaseType::Named(qa) = &te_a.base {
                                                                            if qa.segs.len() == 1 && qa.segs[0].1.is_none() {
                                                                                if let Some(ct) = inst_ts.get(&stp.name) {
                                                                                    alias_ts.entry(qa.segs[0].0.clone()).or_insert_with(|| ct.clone());
                                                                                }
                                                                            }
                                                                        }
                                                                    }
                                                                    TArg::Expr(Expr::Name(qa)) => {
                                                                        if let Some(&cv) = inst_tv.get(&stp.name) {
                                                                            alias_tv.entry(qa.last().to_string()).or_insert(cv);
                                                                        }
                                                                    }
                                                                    _ => {}
                                                                }
                                                            }
                                                            for (ak, pa) in pta.iter().enumerate() {
                                                                let Some(atp) = at_params.get(ak) else { break };
                                                                match pa {
                                                                    TArg::Type(te_a) => {
                                                                        if let BaseType::Named(qa) = &te_a.base {
                                                                            if qa.last() == tp.name {
                                                                                if let Some(ct) = alias_ts.get(&atp.name) {
                                                                                    subs.entry(tp.name.clone()).or_insert_with(|| ct.clone());
                                                                                }
                                                                            }
                                                                        }
                                                                    }
                                                                    TArg::Expr(Expr::Name(qa)) if qa.last() == tp.name => {
                                                                        if let Some(&cv) = alias_tv.get(&atp.name) {
                                                                            tvals_map.entry(tp.name.clone()).or_insert(cv);
                                                                        }
                                                                    }
                                                                    _ => {}
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        // Second pass: evaluate default template parameters (e.g. `typename DataVec = typename SamplerT::DataVec`)
                        for tp in &tparams {
                            match &tp.kind {
                                TParamKind::Type(Some(def)) if !subs.contains_key(&tp.name) => {
                                    // Ensure any struct type referenced in subs is resolved so its member aliases exist
                                    let s_names: Vec<String> = subs
                                        .values()
                                        .filter_map(|t| if let Ty::Struct(n) = t { Some(n.clone()) } else { None })
                                        .collect();
                                    for sn in s_names {
                                        let _ = self.unit.resolve_struct(&sn, &HashMap::new());
                                    }
                                    if let Ok(rt) = self.unit.resolve_type_with_vals(def, &subs, &tvals_map) {
                                        subs.insert(tp.name.clone(), rt);
                                    }
                                }
                                TParamKind::Value(_, Some(def)) if !tvals_map.contains_key(&tp.name) => {
                                    if let Some(v) = self.unit.eval_const_i64(def, &tvals_map) {
                                        tvals_map.insert(tp.name.clone(), v);
                                    }
                                }
                                _ => {}
                            }
                        }
                        // Verify all template type params deduced AND concrete param shapes match args
                        let all_bound = tparams.iter().all(|tp| match &tp.kind {
                            TParamKind::Type(def) => subs.contains_key(&tp.name) || def.is_some(),
                            TParamKind::Value(_, def) => tvals_map.contains_key(&tp.name) || def.is_some(),
                            TParamKind::Template => true,
                        });
                        if !all_bound {
                            continue;
                        }
                        let mut shape_ok = true;
                        for (pi, av) in arg_vals.iter().enumerate() {
                            if let Ok(pt) = self.unit.resolve_type_with_vals(&fd.params[pi].ty, &subs, &tvals_map) {
                                if let Ty::Ref(ref_sp, _) = &pt {
                                    if let Some(Some(lv)) = arg_lvals.get(pi) {
                                        let is_bda = matches!(lv, LVal::Bda(..));
                                        let wants_bda = matches!(ref_sp, Space::Device | Space::Constant);
                                        if is_bda != wants_bda {
                                            shape_ok = false;
                                            break;
                                        }
                                    }
                                }
                                let p_deref = pt.deref_ref();
                                if let (Ty::Struct(ps), Ty::Struct(as_)) = (p_deref, &av.ty) {
                                    if ps != as_ {
                                        shape_ok = false;
                                        break;
                                    }
                                }
                                let pv = p_deref.vec_len();
                                let av_l = av.ty.vec_len();
                                if pv > 0 && av_l > 0 && pv != av_l {
                                    shape_ok = false;
                                    break;
                                }
                                if matches!(p_deref.scalar(), Some(Scalar::Bool)) != matches!(av.ty.scalar(), Some(Scalar::Bool)) {
                                    shape_ok = false;
                                    break;
                                }
                            }
                        }
                        if shape_ok {
                            let saved_tv = std::mem::replace(&mut self.tvals, tvals_map);
                            let res = self.inline_call_full(&fd, arg_vals, arg_lvals, subs, None, None);
                            self.tvals = saved_tv;
                            return res;
                        }
                    }
                }
            }

            // Type constructor (`float4(...)`, `MyStruct(...)`, `vec2(...)`)
            let te = TypeExpr { base: BaseType::Named(q.clone()), konst: false, space: None, decl: Vec::new(), typename: false };
            if let Ok(ty) = self.resolve_ty(&te) {
                return self.emit_construct(&ty, args);
            }

            // Metal stdlib math / bitwise / packing functions
            return self.emit_stdlib(name, args);
        }

        Err("unsupported indirect call expression".into())
    }

    fn pick_overload_typed(
        &mut self,
        cands: &[Rc<FuncDecl>],
        args: &[Expr],
    ) -> Result<Option<(Rc<FuncDecl>, Option<(Vec<Val>, Vec<Option<LVal>>)>)>, String> {
        let matching: Vec<Rc<FuncDecl>> = cands
            .iter()
            .filter(|f| {
                f.body.is_some()
                    && args.len() <= f.params.len()
                    && f.params[args.len()..].iter().all(|p| p.default.is_some())
            })
            .cloned()
            .collect();
        if matching.is_empty() {
            return Ok(None);
        }
        let mut arg_vals = Vec::with_capacity(args.len());
        let mut arg_lvals = Vec::with_capacity(args.len());
        for a in args {
            arg_lvals.push(self.emit_lval(a).ok());
            arg_vals.push(self.emit_expr(a)?);
        }
        let mut best_idx: Option<usize> = None;
        let mut best_score = i32::MIN;
        for (idx, f) in matching.iter().enumerate() {
            let mut score = if f.params.len() == args.len() { 10 } else { 0 };
            let mut compatible = true;
            for (i, av) in arg_vals.iter().enumerate() {
                if let Ok(pt) = self.resolve_ty(&f.params[i].ty) {
                    if let Ty::Ref(ref_sp, _) = pt {
                        if let Some(Some(lv)) = arg_lvals.get(i) {
                            let is_bda = matches!(lv, LVal::Bda(..));
                            let wants_bda = matches!(ref_sp, Space::Device | Space::Constant);
                            if is_bda != wants_bda {
                                compatible = false;
                                break;
                            }
                            score += 15;
                        }
                    }
                    let pd = pt.deref_ref();
                    if *pd == av.ty {
                        score += 20;
                    } else if matches!(pd, Ty::Struct(_)) || matches!(av.ty, Ty::Struct(_)) {
                        // Different struct types cannot be implicitly coerced
                        compatible = false;
                        break;
                    } else if pd.vec_len() > 0 && pd.vec_len() == av.ty.vec_len() {
                        score += 10;
                        if pd.scalar() == av.ty.scalar() {
                            score += 5;
                        }
                    } else {
                        score -= 15;
                    }
                }
            }
            if compatible && score > best_score {
                best_score = score;
                best_idx = Some(idx);
            }
        }
        Ok(best_idx.map(|i| (matching[i].clone(), Some((arg_vals, arg_lvals)))))
    }

    fn pick_overload(&self, cands: &[Rc<FuncDecl>], args: &[Expr]) -> Option<Rc<FuncDecl>> {
        let with_body: Vec<&Rc<FuncDecl>> = cands.iter().filter(|f| f.body.is_some()).collect();
        if let Some(f) = with_body.iter().find(|f| f.params.len() == args.len()) {
            return Some((*f).clone());
        }
        with_body.iter().find(|f| {
            args.len() <= f.params.len() && f.params[args.len()..].iter().all(|p| p.default.is_some())
        }).map(|f| (*f).clone())
    }

    fn inline_call(&mut self, fd: &FuncDecl, args: &[Expr], subs: HashMap<String, Ty>) -> Result<Val, String> {
        let mut arg_vals = Vec::with_capacity(args.len());
        let mut arg_lvals = Vec::with_capacity(args.len());
        for (i, a) in args.iter().enumerate() {
            let is_ref = fd.params.get(i).map(|p| p.ty.decl.iter().any(|d| matches!(d, Decl::Ref { .. }))).unwrap_or(false);
            if is_ref {
                arg_lvals.push(self.emit_lval(a).ok());
                arg_vals.push(self.emit_expr(a)?);
            } else {
                arg_lvals.push(None);
                arg_vals.push(self.emit_expr(a)?);
            }
        }
        self.inline_call_full(fd, arg_vals, arg_lvals, subs, None, None)
    }

    fn inline_call_with_vals(&mut self, fd: &FuncDecl, arg_vals: Vec<Val>, subs: HashMap<String, Ty>) -> Result<Val, String> {
        let lvals = vec![None; arg_vals.len()];
        self.inline_call_full(fd, arg_vals, lvals, subs, None, None)
    }

    fn eval_targ_as_val(&self, ta: &TArg, tvals: &HashMap<String, i64>) -> Option<i64> {
        match ta {
            TArg::Expr(e) => self.unit.eval_const_i64(e, tvals),
            TArg::Type(te) if te.decl.is_empty() => {
                if let BaseType::Named(q) = &te.base {
                    self.unit.eval_const_i64(&Expr::Name(q.clone()), tvals)
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    fn eval_targ_as_ty(&mut self, ta: &TArg, tsubs: &HashMap<String, Ty>, tvals: &HashMap<String, i64>) -> Option<Ty> {
        match ta {
            TArg::Type(te) => self.unit.resolve_type_with_vals(te, tsubs, tvals).ok(),
            TArg::Expr(Expr::Name(q)) => {
                let te = TypeExpr { base: BaseType::Named(q.clone()), konst: false, space: None, decl: Vec::new(), typename: false };
                self.unit.resolve_type_with_vals(&te, tsubs, tvals).ok()
            }
            _ => None,
        }
    }

    /// Filter struct methods named `method`, preferring matching explicit template
    /// specializations (`template<> R f<Args...>(...)`) when `call_targs` is present.
    fn filter_method_candidates(
        &mut self,
        si: &StructInfo,
        method: &str,
        call_targs: Option<&[TArg]>,
    ) -> Vec<Rc<FuncDecl>> {
        let all: Vec<(usize, Rc<FuncDecl>)> = si
            .methods
            .iter()
            .enumerate()
            .filter(|(_, m)| matches!(&m.name, FnName::Ident(n) if n == method))
            .map(|(i, m)| (i, m.clone()))
            .collect();
        if all.is_empty() {
            return Vec::new();
        }
        let has_specs = all.iter().any(|(_, m)| m.spec_args.is_some());
        if !has_specs {
            return all.into_iter().map(|(_, m)| m).collect();
        }
        let Some(cta) = call_targs else {
            let non_spec: Vec<Rc<FuncDecl>> = all.iter().filter(|(_, m)| m.spec_args.is_none()).map(|(_, m)| m.clone()).collect();
            return if non_spec.is_empty() { all.into_iter().map(|(_, m)| m).collect() } else { non_spec };
        };

        let mut eff_tvals = self.tvals.clone();
        eff_tvals.extend(si.tvals.clone());
        let mut eff_tsubs = self.tsubs.clone();
        eff_tsubs.extend(si.aliases.clone());

        // Find primary template's TParams (for default trailing template arguments like `bool At = false`).
        let primary_tparams: Vec<TParam> = all
            .iter()
            .find_map(|(i, m)| {
                if m.spec_args.is_none() {
                    let tp = si.method_tparams.get(*i)?;
                    if !tp.is_empty() {
                        return Some(tp.clone());
                    }
                }
                None
            })
            .unwrap_or_default();

        let mut matched_specs = Vec::new();
        for (_, m) in &all {
            let Some(sa) = m.spec_args.as_deref() else { continue };
            let n = cta.len().max(sa.len());
            let mut ok = true;
            for k in 0..n {
                if k < cta.len() && k < sa.len() {
                    let cv = self.eval_targ_as_val(&cta[k], &eff_tvals);
                    let sv = self.eval_targ_as_val(&sa[k], &eff_tvals);
                    if let (Some(a), Some(b)) = (cv, sv) {
                        if a != b {
                            ok = false;
                            break;
                        }
                    } else {
                        let ct = self.eval_targ_as_ty(&cta[k], &eff_tsubs, &eff_tvals);
                        let st = self.eval_targ_as_ty(&sa[k], &eff_tsubs, &eff_tvals);
                        if ct.is_none() || ct != st {
                            ok = false;
                            break;
                        }
                    }
                } else if k < cta.len() {
                    // Extra argument in call not written in specialization: must match primary template's default.
                    match primary_tparams.get(k).map(|tp| &tp.kind) {
                        Some(TParamKind::Value(_, Some(def_e))) => {
                            let cv = self.eval_targ_as_val(&cta[k], &eff_tvals);
                            let dv = self.unit.eval_const_i64(def_e, &eff_tvals);
                            if cv.is_none() || cv != dv {
                                ok = false;
                                break;
                            }
                        }
                        Some(TParamKind::Type(Some(def_te))) => {
                            let ct = self.eval_targ_as_ty(&cta[k], &eff_tsubs, &eff_tvals);
                            let dt = self.unit.resolve_type_with_vals(def_te, &eff_tsubs, &eff_tvals).ok();
                            if ct.is_none() || ct != dt {
                                ok = false;
                                break;
                            }
                        }
                        _ => {
                            ok = false;
                            break;
                        }
                    }
                } else {
                    // Extra argument in specialization not written in call: must match primary template's default.
                    match primary_tparams.get(k).map(|tp| &tp.kind) {
                        Some(TParamKind::Value(_, Some(def_e))) => {
                            let sv = self.eval_targ_as_val(&sa[k], &eff_tvals);
                            let dv = self.unit.eval_const_i64(def_e, &eff_tvals);
                            if sv.is_none() || sv != dv {
                                ok = false;
                                break;
                            }
                        }
                        Some(TParamKind::Type(Some(def_te))) => {
                            let st = self.eval_targ_as_ty(&sa[k], &eff_tsubs, &eff_tvals);
                            let dt = self.unit.resolve_type_with_vals(def_te, &eff_tsubs, &eff_tvals).ok();
                            if st.is_none() || st != dt {
                                ok = false;
                                break;
                            }
                        }
                        _ => {
                            ok = false;
                            break;
                        }
                    }
                }
            }
            if ok {
                matched_specs.push(m.clone());
            }
        }
        if !matched_specs.is_empty() {
            return matched_specs;
        }
        let non_spec: Vec<Rc<FuncDecl>> = all.iter().filter(|(_, m)| m.spec_args.is_none()).map(|(_, m)| m.clone()).collect();
        if non_spec.is_empty() { all.into_iter().map(|(_, m)| m).collect() } else { non_spec }
    }

    fn inline_method(&mut self, fd: &FuncDecl, this_v: Val, this_lv: Option<LVal>, args: &[Expr]) -> Result<Val, String> {
        let arg_vals: Vec<Val> = args.iter().map(|a| self.emit_expr(a)).collect::<Result<_, _>>()?;
        let lvals = vec![None; arg_vals.len()];
        let mut subs = HashMap::new();
        if let Ty::Struct(ref sname) = this_v.ty {
            if let Ok(si) = self.unit.resolve_struct(sname, &HashMap::new()) {
                subs.extend(si.aliases);
            }
        }
        self.inline_call_full(fd, arg_vals, lvals, subs, Some(this_v), this_lv)
    }

    fn inline_call_full(
        &mut self,
        fd: &FuncDecl,
        arg_vals: Vec<Val>,
        arg_lvals: Vec<Option<LVal>>,
        subs: HashMap<String, Ty>,
        this_val: Option<Val>,
        this_lv: Option<LVal>,
    ) -> Result<Val, String> {
        if self.inline_depth > 24 {
            return Err("MSL function recursion depth limit exceeded".into());
        }
        self.inline_depth += 1;
        let saved_subs = std::mem::replace(&mut self.tsubs, subs);
        let saved_tvals = self.tvals.clone();
        if let Some(Val { ty: Ty::Struct(ref sname), .. }) = this_val {
            if let Ok(si) = self.unit.resolve_struct(sname, &HashMap::new()) {
                self.tvals.extend(si.tvals);
            }
        }
        let ret_ty = self.resolve_ty(&fd.ret)?;
        let ret_var = if ret_ty != Ty::Void {
            let rt_spv = self.unit.spv_ty(&mut self.b, &ret_ty);
            let v = self.b.fn_var(rt_spv);
            let z = self.b.const_null(rt_spv);
            self.b.inst_void(OP_STORE, &[v, z]);
            Some(v)
        } else {
            None
        };

        self.push_scope();
        if let Some(tv) = this_val {
            let (this_ptr, this_ty) = match this_lv {
                Some(LVal::Local(p, t)) => (p, t),
                _ => {
                    let spv = self.unit.spv_ty(&mut self.b, &tv.ty);
                    let lv = self.b.fn_var(spv);
                    self.b.inst_void(OP_STORE, &[lv, tv.id]);
                    if let Some(m) = self.val_struct_ptrs.get(&tv.id).cloned() {
                        self.val_struct_ptrs.insert(lv, m);
                    }
                    (lv, tv.ty)
                }
            };
            self.bind("this".into(), Binding::Local(this_ptr, this_ty.clone()));
            if let Ty::Struct(ref sname) = this_ty {
                if let Ok(si) = self.unit.resolve_struct(sname, &HashMap::new()) {
                    for (fi, f) in si.fields.iter().enumerate() {
                        match &f.ty {
                            Ty::Ref(Space::Thread | Space::Threadgroup, inner) if !inner.is_handle() => {
                                if let Some(pv) = self.val_struct_ptrs.get(&this_ptr).and_then(|m| m.get(&fi))
                                    .or_else(|| self.struct_ptrs.get(&(sname.clone(), fi)))
                                    .cloned()
                                {
                                    self.bind(f.name.clone(), Binding::Local(pv.id, (**inner).clone()));
                                }
                            }
                            Ty::Ref(Space::Thread | Space::Threadgroup, inner) if inner.is_handle() => {
                                let fspv = self.unit.spv_ty(&mut self.b, &f.ty);
                                let ci = self.b.const_u32(fi as u32);
                                let fp = self.access_chain(this_ptr, fspv, &[ci]);
                                let h = self.b.inst(OP_LOAD, fspv, &[fp]);
                                self.bind(f.name.clone(), Binding::Value(Val { id: h, ty: (**inner).clone() }));
                            }
                            Ty::Ref(Space::Device | Space::Constant, inner) => {
                                let u64t = self.b.ty_int(64, 0);
                                let ci = self.b.const_u32(fi as u32);
                                let fp = self.access_chain(this_ptr, u64t, &[ci]);
                                let addr = self.b.inst(OP_LOAD, u64t, &[fp]);
                                self.bind(f.name.clone(), Binding::BdaRef(addr, (**inner).clone()));
                            }
                            _ if is_non_handle_local_ptr(&f.ty) => {
                                if let Some(pv) = self.val_struct_ptrs.get(&this_ptr).and_then(|m| m.get(&fi))
                                    .or_else(|| self.struct_ptrs.get(&(sname.clone(), fi)))
                                    .cloned()
                                {
                                    self.bind(f.name.clone(), Binding::Value(pv));
                                }
                            }
                            _ => {
                                let fspv = self.unit.spv_ty(&mut self.b, &f.ty);
                                let ci = self.b.const_u32(fi as u32);
                                let fp = self.access_chain(this_ptr, fspv, &[ci]);
                                self.bind(f.name.clone(), Binding::Local(fp, f.ty.clone()));
                            }
                        }
                    }
                }
            }
        }
        for (i, p) in fd.params.iter().enumerate() {
            let pname = p.name.clone().unwrap_or_default();
            let pty = self.resolve_ty(&p.ty)?;
            if matches!(pty, Ty::Ref(_, _)) {
                if let Some(Some(lv)) = arg_lvals.get(i) {
                    match lv {
                        LVal::Local(ptr, t) => {
                            self.bind(pname, Binding::Local(*ptr, t.clone()));
                            continue;
                        }
                        LVal::Bda(addr, t) => {
                            self.bind(pname, Binding::BdaRef(*addr, t.clone()));
                            continue;
                        }
                        _ => {}
                    }
                }
            }
            let val = if let Some(v) = arg_vals.get(i) {
                self.coerce_val(v.clone(), pty.deref_ref())?
            } else if let Some(def) = &p.default {
                self.emit_init(def, pty.deref_ref())?
            } else {
                let st = self.unit.spv_ty(&mut self.b, pty.deref_ref());
                Val { id: self.b.const_null(st), ty: pty.deref_ref().clone() }
            };
            let concrete = pty.deref_ref().clone();
            if matches!(concrete, Ty::Ptr(Space::Thread | Space::Threadgroup, _)) {
                self.bind(pname, Binding::Value(val));
                continue;
            }
            let spv = self.unit.spv_ty(&mut self.b, &concrete);
            let lv = self.b.fn_var(spv);
            self.b.inst_void(OP_STORE, &[lv, val.id]);
            if let Some(m) = self.val_struct_ptrs.get(&val.id).cloned() {
                self.val_struct_ptrs.insert(lv, m);
            }
            self.bind(pname, Binding::Local(lv, concrete));
        }

        // Wrap body in a 1-trip structured loop so early `return` from nested `if`/`for` is always valid SPIR-V,
        // keeping `cont_lbl` reachable and dominated by `hdr` (required by SPIR-V structured CFG / NVIDIA glvkspirv).
        let hdr = self.b.id();
        let body_lbl = self.b.id();
        let cont_lbl = self.b.id();
        let merge_lbl = self.b.id();
        let c_true = self.b.const_bool(true);
        let c_false = self.b.const_bool(false);
        self.b.inst_void(OP_BRANCH, &[hdr]);
        self.b.label(hdr);
        self.b.inst_void(OP_LOOP_MERGE, &[merge_lbl, cont_lbl, 0]);
        self.b.inst_void(OP_BRANCH_CONDITIONAL, &[c_true, body_lbl, cont_lbl]);
        self.b.label(body_lbl);

        self.inline_ret.push(InlineRetCtx { ret_var, ret_ty: ret_ty.clone(), merge_lbl });
        if let Some(body) = &fd.body {
            self.emit_stmt(body)?;
        }
        self.inline_ret.pop();

        if !self.b.block_terminated {
            self.b.inst_void(OP_BRANCH, &[cont_lbl]);
        }
        self.b.label(cont_lbl);
        self.b.inst_void(OP_BRANCH_CONDITIONAL, &[c_false, hdr, merge_lbl]);
        self.b.label(merge_lbl);

        self.pop_scope();
        self.tsubs = saved_subs;
        self.tvals = saved_tvals;
        self.inline_depth -= 1;

        if let Some(rv) = ret_var {
            let rt_spv = self.unit.spv_ty(&mut self.b, &ret_ty);
            let id = self.b.inst(OP_LOAD, rt_spv, &[rv]);
            Ok(Val { id, ty: ret_ty })
        } else {
            Ok(Val { id: 0, ty: Ty::Void })
        }
    }

    // ---- Texture methods ----

    fn is_pixel_coord_sampler(&self, expr: &Expr) -> bool {
        let Expr::Name(q) = expr else { return false };
        let name = q.last();
        if name == "_mtl_fetch_samp" {
            return true;
        }
        if let Some(fds) = self.unit.funcs.get(name) {
            if let Some(fd) = fds.iter().find(|f| f.body.is_none()) {
                for p in &fd.params {
                    if let BaseType::Named(pq) = &p.ty.base {
                        if pq.last() == "pixel" {
                            return true;
                        }
                    }
                }
            }
        }
        false
    }

    fn emit_texture_method(
        &mut self,
        tex_slot: u32,
        dim: TexDim,
        elem: Scalar,
        access: TexAccess,
        depth: bool,
        method: &str,
        args: &[Expr],
    ) -> Result<Val, String> {
        let (spv_dim, arrayed, ms) = dim.spv_dim();
        let sampled_ty = if elem.is_signed_int() {
            self.b.ty_int(32, 1)
        } else if elem.is_unsigned_int() {
            self.b.ty_int(32, 0)
        } else {
            self.b.ty_float(32)
        };
        let ret_sc = if elem.is_signed_int() { Scalar::I32 } else if elem.is_unsigned_int() { Scalar::U32 } else { Scalar::F32 };
        let is_tex_atomic = matches!(
            method,
            "atomic_fetch_min" | "atomic_fetch_max" | "atomic_fetch_add" | "atomic_fetch_sub"
                | "atomic_fetch_and" | "atomic_fetch_or" | "atomic_fetch_xor" | "atomic_exchange"
        );
        let is_storage = is_tex_atomic || method == "write" || (method == "read" && access == TexAccess::ReadWrite);
        let binding = if is_storage { B_STORAGE } else { B_SAMPLED };
        let img_fmt = if is_tex_atomic {
            if elem.is_signed_int() { 24 /* R32i */ } else { 33 /* R32ui */ }
        } else {
            0
        };
        let img_ty = self.b.ty_image(sampled_ty, spv_dim, if depth { 1 } else { 0 }, arrayed, ms, if is_storage { 2 } else { 1 }, img_fmt);
        let img = if is_tex_atomic { 0 } else { self.b.load_bindless(binding, img_ty, tex_slot) };

        match method {
            "sample" | "sample_compare" => {
                // Metal `constexpr sampler(coord::pixel, ...)` (e.g. Blender's `_mtl_fetch_samp`)
                // uses unnormalized pixel coordinates; lower directly to SPIR-V OpImageFetch!
                if method == "sample" && self.is_pixel_coord_sampler(&args[0]) {
                    let coord_v = self.emit_expr(&args[1])?;
                    let coord_dims = dim.coord_dims();
                    let extra_start = if arrayed == 1 { 3 } else { 2 };
                    let mut lod_i32 = self.b.const_i32(0);
                    let mut offset_v: Option<Val> = None;
                    for a in args.iter().skip(extra_start) {
                        if let Expr::Call(c, cargs) = a {
                            if let Expr::Name(q) = c.as_ref() {
                                if q.last() == "level" && !cargs.is_empty() {
                                    let lv = self.emit_expr(&cargs[0])?;
                                    lod_i32 = self.coerce_val(lv, &Ty::Scalar(Scalar::I32))?.id;
                                    continue;
                                }
                            }
                        }
                        if let Ok(av) = self.emit_expr(a) {
                            if av.ty.scalar().map(|s| s.is_int()).unwrap_or(false) {
                                offset_v = Some(av);
                            }
                        }
                    }
                    let base_n = if arrayed == 1 { coord_dims - 1 } else { coord_dims };
                    let base_ty = if base_n == 1 { Ty::Scalar(Scalar::I32) } else { Ty::vec(Scalar::I32, base_n) };
                    let mut base_c = self.coerce_val(coord_v, &base_ty)?;
                    if let Some(ov) = offset_v {
                        let ov_c = self.coerce_val(ov, &base_ty)?;
                        let spv_bt = self.unit.spv_ty(&mut self.b, &base_ty);
                        base_c = Val { id: self.b.inst(OP_IADD, spv_bt, &[base_c.id, ov_c.id]), ty: base_ty.clone() };
                    }
                    let coord = if arrayed == 1 && args.len() >= 3 {
                        let slice = self.emit_expr(&args[2])?;
                        let si = self.coerce_val(slice, &Ty::Scalar(Scalar::I32))?.id;
                        let i32t = self.b.ty_int(32, 1);
                        let mut comps = Vec::new();
                        if base_n == 1 {
                            comps.push(base_c.id);
                        } else {
                            for i in 0..base_n as u32 {
                                comps.push(self.b.inst(OP_COMPOSITE_EXTRACT, i32t, &[base_c.id, i]));
                            }
                        }
                        comps.push(si);
                        let vt = self.b.ty_vec(i32t, coord_dims as u32);
                        self.b.inst(OP_COMPOSITE_CONSTRUCT, vt, &comps)
                    } else {
                        base_c.id
                    };
                    let v4_ty = Ty::vec(ret_sc, 4);
                    let v4_spv = self.unit.spv_ty(&mut self.b, &v4_ty);
                    let id = if ms == 1 {
                        let s0 = self.b.const_i32(0);
                        self.b.inst(OP_IMAGE_FETCH, v4_spv, &[img, coord, 0x40, s0])
                    } else if dim == TexDim::Buffer {
                        self.b.inst(OP_IMAGE_FETCH, v4_spv, &[img, coord])
                    } else {
                        self.b.inst(OP_IMAGE_FETCH, v4_spv, &[img, coord, 0x2, lod_i32])
                    };
                    return if depth {
                        let f32t = self.b.ty_float(32);
                        let r = self.b.inst(OP_COMPOSITE_EXTRACT, f32t, &[id, 0]);
                        Ok(Val { id: r, ty: Ty::Scalar(Scalar::F32) })
                    } else {
                        self.coerce_val(Val { id, ty: v4_ty }, &Ty::vec(elem, 4))
                    };
                }
                let samp_slot = self.emit_expr(&args[0])?.id;
                let samp_ty = self.b.ty_sampler();
                let samp = self.b.load_bindless(B_SAMPLER, samp_ty, samp_slot);
                let si_ty = self.b.ty_sampled_image(img_ty);
                let si = self.b.inst(OP_SAMPLED_IMAGE, si_ty, &[img, samp]);

                let coord_v = self.emit_expr(&args[1])?;
                let coord_dims = dim.coord_dims();
                let coord = if arrayed == 1 && args.len() >= 3 {
                    // Combine (uv, slice) into vec(coord_dims)
                    let slice = self.emit_expr(&args[2])?;
                    let sf = self.coerce_val(slice, &Ty::Scalar(Scalar::F32))?.id;
                    let base_n = coord_dims - 1;
                    let uv = self.coerce_val(coord_v, &Ty::vec(Scalar::F32, base_n))?;
                    let f32t = self.b.ty_float(32);
                    let mut comps = Vec::new();
                    if base_n == 1 {
                        comps.push(uv.id);
                    } else {
                        for i in 0..base_n as u32 {
                            comps.push(self.b.inst(OP_COMPOSITE_EXTRACT, f32t, &[uv.id, i]));
                        }
                    }
                    comps.push(sf);
                    let vt = self.b.ty_vec(f32t, coord_dims as u32);
                    self.b.inst(OP_COMPOSITE_CONSTRUCT, vt, &comps)
                } else {
                    self.coerce_val(coord_v, &Ty::vec(Scalar::F32, coord_dims))?.id
                };

                // Detect `level(lod)` / `bias(b)` / `gradient2d(dx, dy)` in trailing args
                let mut explicit_lod: Option<u32> = None;
                let mut bias_lod: Option<u32> = None;
                let mut grad: Option<(u32, u32)> = None;
                let extra_start = if arrayed == 1 { 3 } else { 2 };
                let mut dref_id = None;
                if method == "sample_compare" && args.len() > extra_start {
                    let dv = self.emit_expr(&args[extra_start])?;
                    dref_id = Some(self.coerce_val(dv, &Ty::Scalar(Scalar::F32))?.id);
                }
                for a in args.iter().skip(extra_start + usize::from(dref_id.is_some())) {
                    if let Expr::Call(c, cargs) = a {
                        if let Expr::Name(q) = c.as_ref() {
                            match q.last() {
                                "level" if !cargs.is_empty() => {
                                    let lv = self.emit_expr(&cargs[0])?;
                                    explicit_lod = Some(self.coerce_val(lv, &Ty::Scalar(Scalar::F32))?.id);
                                }
                                "bias" if !cargs.is_empty() => {
                                    let bv = self.emit_expr(&cargs[0])?;
                                    bias_lod = Some(self.coerce_val(bv, &Ty::Scalar(Scalar::F32))?.id);
                                }
                                "gradient2d" if cargs.len() >= 2 => {
                                    let dx = self.emit_expr(&cargs[0])?;
                                    let dy = self.emit_expr(&cargs[1])?;
                                    let dx = self.coerce_val(dx, &Ty::vec(Scalar::F32, 2))?.id;
                                    let dy = self.coerce_val(dy, &Ty::vec(Scalar::F32, 2))?.id;
                                    grad = Some((dx, dy));
                                }
                                "gradient3d" | "gradientcube" if cargs.len() >= 2 => {
                                    let dx = self.emit_expr(&cargs[0])?;
                                    let dy = self.emit_expr(&cargs[1])?;
                                    let dx = self.coerce_val(dx, &Ty::vec(Scalar::F32, 3))?.id;
                                    let dy = self.coerce_val(dy, &Ty::vec(Scalar::F32, 3))?.id;
                                    grad = Some((dx, dy));
                                }
                                _ => {}
                            }
                        }
                    }
                }
                // Vertex/Compute stages require explicit LOD in SPIR-V!
                if self.stage != Stage::Fragment && explicit_lod.is_none() && grad.is_none() {
                    explicit_lod = Some(self.b.const_f32(0.0));
                }

                if let Some(dref) = dref_id {
                    let f32t = self.b.ty_float(32);
                    let id = if let Some(lod) = explicit_lod {
                        self.b.inst(OP_IMAGE_SAMPLE_DREF_EXPLICIT_LOD, f32t, &[si, coord, dref, 0x2, lod])
                    } else {
                        self.b.inst(OP_IMAGE_SAMPLE_DREF_IMPLICIT_LOD, f32t, &[si, coord, dref])
                    };
                    return Ok(Val { id, ty: Ty::Scalar(Scalar::F32) });
                }

                let v4_ty = Ty::vec(ret_sc, 4);
                let v4_spv = self.unit.spv_ty(&mut self.b, &v4_ty);
                let id = if let Some(lod) = explicit_lod {
                    self.b.inst(OP_IMAGE_SAMPLE_EXPLICIT_LOD, v4_spv, &[si, coord, 0x2, lod])
                } else if let Some((dx, dy)) = grad {
                    self.b.inst(OP_IMAGE_SAMPLE_EXPLICIT_LOD, v4_spv, &[si, coord, 0x4, dx, dy])
                } else if let Some(bias) = bias_lod {
                    self.b.inst(OP_IMAGE_SAMPLE_IMPLICIT_LOD, v4_spv, &[si, coord, 0x1, bias])
                } else {
                    self.b.inst(OP_IMAGE_SAMPLE_IMPLICIT_LOD, v4_spv, &[si, coord])
                };
                if depth {
                    let f32t = self.b.ty_float(32);
                    let r = self.b.inst(OP_COMPOSITE_EXTRACT, f32t, &[id, 0]);
                    Ok(Val { id: r, ty: Ty::Scalar(Scalar::F32) })
                } else {
                    self.coerce_val(Val { id, ty: v4_ty }, &Ty::vec(elem, 4))
                }
            }
            "gather" | "gather_compare" => {
                let samp_slot = self.emit_expr(&args[0])?.id;
                let samp_ty = self.b.ty_sampler();
                let samp = self.b.load_bindless(B_SAMPLER, samp_ty, samp_slot);
                let si_ty = self.b.ty_sampled_image(img_ty);
                let si = self.b.inst(OP_SAMPLED_IMAGE, si_ty, &[img, samp]);

                let coord_v = self.emit_expr(&args[1])?;
                let coord_dims = dim.coord_dims();
                let coord = if arrayed == 1 && args.len() >= 3 {
                    let slice = self.emit_expr(&args[2])?;
                    let sf = self.coerce_val(slice, &Ty::Scalar(Scalar::F32))?.id;
                    let base_n = coord_dims - 1;
                    let uv = self.coerce_val(coord_v, &Ty::vec(Scalar::F32, base_n))?;
                    let f32t = self.b.ty_float(32);
                    let mut comps = Vec::new();
                    if base_n == 1 {
                        comps.push(uv.id);
                    } else {
                        for i in 0..base_n as u32 {
                            comps.push(self.b.inst(OP_COMPOSITE_EXTRACT, f32t, &[uv.id, i]));
                        }
                    }
                    comps.push(sf);
                    let vt = self.b.ty_vec(f32t, coord_dims as u32);
                    self.b.inst(OP_COMPOSITE_CONSTRUCT, vt, &comps)
                } else {
                    self.coerce_val(coord_v, &Ty::vec(Scalar::F32, coord_dims))?.id
                };

                let extra_start = if arrayed == 1 { 3 } else { 2 };
                let v4_ty = Ty::vec(ret_sc, 4);
                let v4_spv = self.unit.spv_ty(&mut self.b, &v4_ty);
                if method == "gather_compare" && args.len() > extra_start {
                    let dv = self.emit_expr(&args[extra_start])?;
                    let dref = self.coerce_val(dv, &Ty::Scalar(Scalar::F32))?.id;
                    let id = self.b.inst(OP_IMAGE_DREF_GATHER, v4_spv, &[si, coord, dref]);
                    return self.coerce_val(Val { id, ty: v4_ty }, &Ty::vec(elem, 4));
                }
                let mut comp: i32 = 0;
                for a in args.iter().skip(extra_start) {
                    if let Expr::Name(q) = a {
                        match q.last() {
                            "x" => comp = 0,
                            "y" => comp = 1,
                            "z" => comp = 2,
                            "w" => comp = 3,
                            _ => {}
                        }
                    }
                }
                let comp_id = self.b.const_i32(comp);
                let id = self.b.inst(OP_IMAGE_GATHER, v4_spv, &[si, coord, comp_id]);
                self.coerce_val(Val { id, ty: v4_ty }, &Ty::vec(elem, 4))
            }
            "read" => {
                let cv = self.emit_expr(&args[0])?;
                let coord_dims = dim.coord_dims();
                let (coord, extra_idx) = if arrayed == 1 && args.len() >= 2 {
                    let base_n = coord_dims - 1;
                    let base_ty = if base_n == 1 { Ty::Scalar(Scalar::I32) } else { Ty::vec(Scalar::I32, base_n) };
                    let uv = self.coerce_val(cv, &base_ty)?;
                    let sv = self.emit_expr(&args[1])?;
                    let si = self.coerce_val(sv, &Ty::Scalar(Scalar::I32))?.id;
                    let i32t = self.b.ty_int(32, 1);
                    let mut comps = Vec::new();
                    if base_n == 1 {
                        comps.push(uv.id);
                    } else {
                        for i in 0..base_n as u32 {
                            comps.push(self.b.inst(OP_COMPOSITE_EXTRACT, i32t, &[uv.id, i]));
                        }
                    }
                    comps.push(si);
                    let vt = self.b.ty_vec(i32t, coord_dims as u32);
                    (self.b.inst(OP_COMPOSITE_CONSTRUCT, vt, &comps), 2usize)
                } else {
                    let cty = if coord_dims == 1 { Ty::Scalar(Scalar::I32) } else { Ty::vec(Scalar::I32, coord_dims) };
                    (self.coerce_val(cv, &cty)?.id, 1usize)
                };
                let v4_ty = Ty::vec(ret_sc, 4);
                let v4_spv = self.unit.spv_ty(&mut self.b, &v4_ty);
                let id = if is_storage {
                    self.b.inst(OP_IMAGE_READ, v4_spv, &[img, coord])
                } else if ms == 1 {
                    let sample = if args.len() > extra_idx {
                        let sv = self.emit_expr(&args[extra_idx])?;
                        self.coerce_val(sv, &Ty::Scalar(Scalar::I32))?.id
                    } else {
                        self.b.const_i32(0)
                    };
                    self.b.inst(OP_IMAGE_FETCH, v4_spv, &[img, coord, 0x40 /* Sample */, sample])
                } else if dim == TexDim::Buffer {
                    self.b.inst(OP_IMAGE_FETCH, v4_spv, &[img, coord])
                } else {
                    let lod = if args.len() > extra_idx {
                        let lv = self.emit_expr(&args[extra_idx])?;
                        self.coerce_val(lv, &Ty::Scalar(Scalar::I32))?.id
                    } else {
                        self.b.const_i32(0)
                    };
                    self.b.inst(OP_IMAGE_FETCH, v4_spv, &[img, coord, 0x2 /* Lod */, lod])
                };
                self.coerce_val(Val { id, ty: v4_ty }, &Ty::vec(elem, 4))
            }
            "write" => {
                let vv = self.emit_expr(&args[0])?;
                let vv = self.coerce_val(vv, &Ty::vec(ret_sc, 4))?.id;
                let cv = self.emit_expr(&args[1])?;
                let coord_dims = dim.coord_dims();
                let coord = if arrayed == 1 && args.len() >= 3 {
                    let base_n = coord_dims - 1;
                    let base_ty = if base_n == 1 { Ty::Scalar(Scalar::I32) } else { Ty::vec(Scalar::I32, base_n) };
                    let uv = self.coerce_val(cv, &base_ty)?;
                    let sv = self.emit_expr(&args[2])?;
                    let si = self.coerce_val(sv, &Ty::Scalar(Scalar::I32))?.id;
                    let i32t = self.b.ty_int(32, 1);
                    let mut comps = Vec::new();
                    if base_n == 1 {
                        comps.push(uv.id);
                    } else {
                        for i in 0..base_n as u32 {
                            comps.push(self.b.inst(OP_COMPOSITE_EXTRACT, i32t, &[uv.id, i]));
                        }
                    }
                    comps.push(si);
                    let vt = self.b.ty_vec(i32t, coord_dims as u32);
                    self.b.inst(OP_COMPOSITE_CONSTRUCT, vt, &comps)
                } else {
                    let cty = if coord_dims == 1 { Ty::Scalar(Scalar::I32) } else { Ty::vec(Scalar::I32, coord_dims) };
                    self.coerce_val(cv, &cty)?.id
                };
                self.b.inst_void(OP_IMAGE_WRITE, &[img, coord, vv]);
                Ok(Val { id: 0, ty: Ty::Void })
            }
            "atomic_fetch_min" | "atomic_fetch_max" | "atomic_fetch_add" | "atomic_fetch_sub"
            | "atomic_fetch_and" | "atomic_fetch_or" | "atomic_fetch_xor" | "atomic_exchange" => {
                let cv = self.emit_expr(&args[0])?;
                let coord_dims = dim.coord_dims();
                let (coord, data_idx) = if arrayed == 1 && args.len() >= 3 {
                    let base_n = coord_dims - 1;
                    let base_ty = if base_n == 1 { Ty::Scalar(Scalar::I32) } else { Ty::vec(Scalar::I32, base_n) };
                    let uv = self.coerce_val(cv, &base_ty)?;
                    let sv = self.emit_expr(&args[1])?;
                    let si = self.coerce_val(sv, &Ty::Scalar(Scalar::I32))?.id;
                    let i32t = self.b.ty_int(32, 1);
                    let mut comps = Vec::new();
                    if base_n == 1 {
                        comps.push(uv.id);
                    } else {
                        for i in 0..base_n as u32 {
                            comps.push(self.b.inst(OP_COMPOSITE_EXTRACT, i32t, &[uv.id, i]));
                        }
                    }
                    comps.push(si);
                    let vt = self.b.ty_vec(i32t, coord_dims as u32);
                    (self.b.inst(OP_COMPOSITE_CONSTRUCT, vt, &comps), 2usize)
                } else {
                    let cty = if coord_dims == 1 { Ty::Scalar(Scalar::I32) } else { Ty::vec(Scalar::I32, coord_dims) };
                    (self.coerce_val(cv, &cty)?.id, 1usize)
                };
                let dv = self.emit_expr(&args[data_idx])?;
                let dv_id = self.coerce_val(dv, &Ty::Scalar(ret_sc))?.id;
                let (var, p_elem) = self.b.bindless_array(binding, img_ty);
                let img_ptr = self.b.inst(OP_ACCESS_CHAIN, p_elem, &[var, tex_slot]);
                self.b.decorate(img_ptr, DEC_NON_UNIFORM, &[]);
                let p_texel = self.b.ty_ptr(SC_IMAGE, sampled_ty);
                let sample0 = self.b.const_i32(0);
                let texel_ptr = self.b.inst(OP_IMAGE_TEXEL_POINTER, p_texel, &[img_ptr, coord, sample0]);
                self.b.decorate(texel_ptr, DEC_NON_UNIFORM, &[]);
                let scope = self.b.const_u32(1); // Device
                let sem = self.b.const_u32(0);   // Relaxed
                let op = match method {
                    "atomic_fetch_add" => OP_ATOMIC_IADD,
                    "atomic_fetch_sub" => OP_ATOMIC_ISUB,
                    "atomic_fetch_min" => if ret_sc.is_signed_int() { OP_ATOMIC_SMIN } else { OP_ATOMIC_UMIN },
                    "atomic_fetch_max" => if ret_sc.is_signed_int() { OP_ATOMIC_SMAX } else { OP_ATOMIC_UMAX },
                    "atomic_fetch_and" => OP_ATOMIC_AND,
                    "atomic_fetch_or" => OP_ATOMIC_OR,
                    "atomic_fetch_xor" => OP_ATOMIC_XOR,
                    _ => OP_ATOMIC_EXCHANGE,
                };
                let res = self.b.inst(op, sampled_ty, &[texel_ptr, scope, sem, dv_id]);
                let v4_spv = self.b.ty_vec(sampled_ty, 4);
                let zero = self.b.const_null(sampled_ty);
                let v4_id = self.b.inst(OP_COMPOSITE_CONSTRUCT, v4_spv, &[res, zero, zero, zero]);
                self.coerce_val(Val { id: v4_id, ty: Ty::vec(ret_sc, 4) }, &Ty::vec(elem, 4))
            }
            "get_width" | "get_height" | "get_depth" | "get_array_size" => {
                self.b.cap(CAP_IMAGE_QUERY);
                let u32t = self.b.ty_int(32, 0);
                let dims = dim.query_size_dims();
                let q_ty = if dims == 1 { u32t } else { self.b.ty_vec(u32t, dims as u32) };
                let sz = if is_storage || ms == 1 || dim == TexDim::Buffer {
                    self.b.inst(OP_IMAGE_QUERY_SIZE, q_ty, &[img])
                } else {
                    let lod = if !args.is_empty() {
                        let lv = self.emit_expr(&args[0])?;
                        self.coerce_val(lv, &Ty::Scalar(Scalar::I32))?.id
                    } else {
                        self.b.const_i32(0)
                    };
                    self.b.inst(OP_IMAGE_QUERY_SIZE_LOD, q_ty, &[img, lod])
                };
                if dims == 1 {
                    return Ok(Val { id: sz, ty: Ty::Scalar(Scalar::U32) });
                }
                let comp = match method {
                    "get_width" => 0,
                    "get_height" => 1.min(dims - 1),
                    _ => dims - 1,
                };
                let id = self.b.inst(OP_COMPOSITE_EXTRACT, u32t, &[sz, comp as u32]);
                Ok(Val { id, ty: Ty::Scalar(Scalar::U32) })
            }
            "get_num_mip_levels" => {
                self.b.cap(CAP_IMAGE_QUERY);
                let u32t = self.b.ty_int(32, 0);
                let id = self.b.inst(OP_IMAGE_QUERY_LEVELS, u32t, &[img]);
                Ok(Val { id, ty: Ty::Scalar(Scalar::U32) })
            }
            "get_num_samples" => {
                self.b.cap(CAP_IMAGE_QUERY);
                let u32t = self.b.ty_int(32, 0);
                let id = self.b.inst(OP_IMAGE_QUERY_SAMPLES, u32t, &[img]);
                Ok(Val { id, ty: Ty::Scalar(Scalar::U32) })
            }
            "fence" => Ok(Val { id: 0, ty: Ty::Void }),
            _ => Err(format!("unsupported texture method '{method}'")),
        }
    }

    // ---- Atomics ----

    fn emit_atomic(&mut self, name: &str, args: &[Expr]) -> Result<Val, String> {
        let ptr_v = self.emit_expr(&args[0])?;
        let (elem_sc, space) = match &ptr_v.ty {
            Ty::Ptr(sp, inner) => (inner.scalar().unwrap_or(Scalar::U32), *sp),
            _ => (Scalar::U32, Space::Device),
        };
        let st = elem_sc.spv(&mut self.b);
        // SPIR-V forbids OpAtomic* on StorageClass::Function (Space::Thread);
        // thread-private memory has no concurrent accesses, so lower to plain load/modify/store.
        if space == Space::Thread {
            let cur = self.b.inst(OP_LOAD, st, &[ptr_v.id]);
            return match name {
                "atomic_load_explicit" => Ok(Val { id: cur, ty: Ty::Scalar(elem_sc) }),
                "atomic_store_explicit" => {
                    let v = self.emit_expr(&args[1])?;
                    let v = self.coerce_val(v, &Ty::Scalar(elem_sc))?.id;
                    self.b.inst_void(OP_STORE, &[ptr_v.id, v]);
                    Ok(Val { id: 0, ty: Ty::Void })
                }
                "atomic_exchange_explicit" => {
                    let v = self.emit_expr(&args[1])?;
                    let v = self.coerce_val(v, &Ty::Scalar(elem_sc))?.id;
                    self.b.inst_void(OP_STORE, &[ptr_v.id, v]);
                    Ok(Val { id: cur, ty: Ty::Scalar(elem_sc) })
                }
                _ => {
                    let v = self.emit_expr(&args[1])?;
                    let v = self.coerce_val(v, &Ty::Scalar(elem_sc))?.id;
                    let nv = match name {
                        "atomic_fetch_add_explicit" => self.b.inst(if elem_sc.is_float() { OP_FADD } else { OP_IADD }, st, &[cur, v]),
                        "atomic_fetch_sub_explicit" => self.b.inst(if elem_sc.is_float() { OP_FSUB } else { OP_ISUB }, st, &[cur, v]),
                        "atomic_fetch_and_explicit" => self.b.inst(OP_BITWISE_AND, st, &[cur, v]),
                        "atomic_fetch_or_explicit" => self.b.inst(OP_BITWISE_OR, st, &[cur, v]),
                        "atomic_fetch_xor_explicit" => self.b.inst(OP_BITWISE_XOR, st, &[cur, v]),
                        _ => cur,
                    };
                    self.b.inst_void(OP_STORE, &[ptr_v.id, nv]);
                    Ok(Val { id: cur, ty: Ty::Scalar(elem_sc) })
                }
            };
        }
        let is_bda = matches!(space, Space::Device | Space::Constant);
        let ptr_id = if is_bda {
            let pt = self.b.ty_ptr(SC_PHYSICAL_STORAGE_BUFFER, st);
            self.b.inst(OP_CONVERT_U_TO_PTR, pt, &[ptr_v.id])
        } else {
            ptr_v.id
        };
        let scope = self.b.const_u32(if space == Space::Threadgroup { 2 } else { 1 }); // Workgroup or Device
        let sem = self.b.const_u32(0);   // Relaxed

        match name {
            "atomic_load_explicit" => {
                let id = self.b.inst(OP_ATOMIC_LOAD, st, &[ptr_id, scope, sem]);
                Ok(Val { id, ty: Ty::Scalar(elem_sc) })
            }
            "atomic_store_explicit" => {
                let v = self.emit_expr(&args[1])?;
                let v = self.coerce_val(v, &Ty::Scalar(elem_sc))?.id;
                self.b.inst_void(OP_ATOMIC_STORE, &[ptr_id, scope, sem, v]);
                Ok(Val { id: 0, ty: Ty::Void })
            }
            "atomic_exchange_explicit" => {
                let v = self.emit_expr(&args[1])?;
                let v = self.coerce_val(v, &Ty::Scalar(elem_sc))?.id;
                let id = self.b.inst(OP_ATOMIC_EXCHANGE, st, &[ptr_id, scope, sem, v]);
                Ok(Val { id, ty: Ty::Scalar(elem_sc) })
            }
            "atomic_compare_exchange_weak_explicit" | "atomic_compare_exchange_strong_explicit" => {
                let exp_lv = self.emit_lval(&Expr::Unary("*", Box::new(args[1].clone())))?;
                let exp_v = self.load_lval(&exp_lv)?;
                let exp_v = self.coerce_val(exp_v, &Ty::Scalar(elem_sc))?.id;
                let des_v = self.emit_expr(&args[2])?;
                let des_v = self.coerce_val(des_v, &Ty::Scalar(elem_sc))?.id;
                let old = self.b.inst(OP_ATOMIC_COMPARE_EXCHANGE, st, &[ptr_id, scope, sem, sem, des_v, exp_v]);
                self.store_lval(&exp_lv, Val { id: old, ty: Ty::Scalar(elem_sc) })?;
                let bt = self.b.ty_bool();
                let eq = self.b.inst(OP_IEQUAL, bt, &[old, exp_v]);
                Ok(Val { id: eq, ty: Ty::Scalar(Scalar::Bool) })
            }
            _ => {
                let v = self.emit_expr(&args[1])?;
                let v = self.coerce_val(v, &Ty::Scalar(elem_sc))?.id;
                let op = match name {
                    "atomic_fetch_add_explicit" => {
                        if elem_sc == Scalar::F32 {
                            self.b.cap(CAP_ATOMIC_FLOAT32_ADD_EXT);
                            self.b.ext("SPV_EXT_shader_atomic_float_add");
                            OP_ATOMIC_FADD_EXT
                        } else {
                            OP_ATOMIC_IADD
                        }
                    }
                    "atomic_fetch_sub_explicit" => OP_ATOMIC_ISUB,
                    "atomic_fetch_min_explicit" => if elem_sc.is_signed_int() { OP_ATOMIC_SMIN } else { OP_ATOMIC_UMIN },
                    "atomic_fetch_max_explicit" => if elem_sc.is_signed_int() { OP_ATOMIC_SMAX } else { OP_ATOMIC_UMAX },
                    "atomic_fetch_and_explicit" => OP_ATOMIC_AND,
                    "atomic_fetch_or_explicit" => OP_ATOMIC_OR,
                    "atomic_fetch_xor_explicit" => OP_ATOMIC_XOR,
                    _ => return Err(format!("unsupported atomic '{name}'")),
                };
                let id = self.b.inst(op, st, &[ptr_id, scope, sem, v]);
                Ok(Val { id, ty: Ty::Scalar(elem_sc) })
            }
        }
    }

    // ---- SIMD-group & Quad operations ----

    fn emit_simd(&mut self, name: &str, args: &[Expr]) -> Result<Val, String> {
        self.b.cap(CAP_GROUP_NON_UNIFORM);
        let sub = self.b.const_u32(3); // Scope::Subgroup
        match name {
            "simd_is_first" => {
                let bt = self.b.ty_bool();
                let id = self.b.inst(OP_GROUP_NON_UNIFORM_ELECT, bt, &[sub]);
                Ok(Val { id, ty: Ty::Scalar(Scalar::Bool) })
            }
            "simd_all" | "simd_any" => {
                self.b.cap(CAP_GROUP_NON_UNIFORM_VOTE);
                let v = self.emit_expr(&args[0])?;
                let b = self.to_bool(v)?;
                let bt = self.b.ty_bool();
                let op = if name == "simd_all" { OP_GROUP_NON_UNIFORM_ALL } else { OP_GROUP_NON_UNIFORM_ANY };
                let id = self.b.inst(op, bt, &[sub, b]);
                Ok(Val { id, ty: Ty::Scalar(Scalar::Bool) })
            }
            "simd_ballot" => {
                self.b.cap(CAP_GROUP_NON_UNIFORM_BALLOT);
                let v = self.emit_expr(&args[0])?;
                let b = self.to_bool(v)?;
                let u32t = self.b.ty_int(32, 0);
                let u4 = self.b.ty_vec(u32t, 4);
                let ball = self.b.inst(OP_GROUP_NON_UNIFORM_BALLOT, u4, &[sub, b]);
                let lo = self.b.inst(OP_COMPOSITE_EXTRACT, u32t, &[ball, 0]);
                let u64t = self.b.ty_int(64, 0);
                let id = self.b.inst(OP_U_CONVERT, u64t, &[lo]);
                Ok(Val { id, ty: Ty::Scalar(Scalar::U64) })
            }
            "simd_broadcast_first" => {
                self.b.cap(CAP_GROUP_NON_UNIFORM_BALLOT);
                let v = self.emit_expr(&args[0])?;
                let spv = self.unit.spv_ty(&mut self.b, &v.ty);
                let id = self.b.inst(OP_GROUP_NON_UNIFORM_BROADCAST_FIRST, spv, &[sub, v.id]);
                Ok(Val { id, ty: v.ty })
            }
            "simd_broadcast" | "simd_shuffle" | "simd_shuffle_down" | "simd_shuffle_up" | "simd_shuffle_xor" => {
                let v = self.emit_expr(&args[0])?;
                let lane = self.emit_expr(&args[1])?;
                let lane = self.coerce_val(lane, &Ty::Scalar(Scalar::U32))?.id;
                let spv = self.unit.spv_ty(&mut self.b, &v.ty);
                let op = match name {
                    "simd_broadcast" => { self.b.cap(CAP_GROUP_NON_UNIFORM_BALLOT); OP_GROUP_NON_UNIFORM_BROADCAST }
                    "simd_shuffle" => { self.b.cap(CAP_GROUP_NON_UNIFORM_SHUFFLE); OP_GROUP_NON_UNIFORM_SHUFFLE }
                    "simd_shuffle_xor" => { self.b.cap(CAP_GROUP_NON_UNIFORM_SHUFFLE); OP_GROUP_NON_UNIFORM_SHUFFLE_XOR }
                    "simd_shuffle_up" => { self.b.cap(CAP_GROUP_NON_UNIFORM_SHUFFLE_RELATIVE); OP_GROUP_NON_UNIFORM_SHUFFLE_UP }
                    _ => { self.b.cap(CAP_GROUP_NON_UNIFORM_SHUFFLE_RELATIVE); OP_GROUP_NON_UNIFORM_SHUFFLE_DOWN }
                };
                let id = self.b.inst(op, spv, &[sub, v.id, lane]);
                Ok(Val { id, ty: v.ty })
            }
            "quad_broadcast" => {
                self.b.cap(CAP_GROUP_NON_UNIFORM_QUAD);
                let v = self.emit_expr(&args[0])?;
                let lane = self.emit_expr(&args[1])?;
                let lane = self.coerce_val(lane, &Ty::Scalar(Scalar::U32))?.id;
                let spv = self.unit.spv_ty(&mut self.b, &v.ty);
                let id = self.b.inst(OP_GROUP_NON_UNIFORM_QUAD_BROADCAST, spv, &[sub, v.id, lane]);
                Ok(Val { id, ty: v.ty })
            }
            _ => {
                // Arithmetic reductions & scans: simd_sum, simd_prefix_exclusive_sum, simd_min, simd_max, simd_and, simd_or, simd_xor
                self.b.cap(CAP_GROUP_NON_UNIFORM_ARITHMETIC);
                let v = self.emit_expr(&args[0])?;
                let sc = v.ty.scalar().unwrap_or(Scalar::F32);
                let spv = self.unit.spv_ty(&mut self.b, &v.ty);
                let group_op: u32 = if name.contains("exclusive") { 2 } else if name.contains("inclusive") { 1 } else { 0 };
                let op = if name.ends_with("sum") {
                    if sc.is_float() { OP_GROUP_NON_UNIFORM_FADD } else { OP_GROUP_NON_UNIFORM_IADD }
                } else if name.ends_with("product") {
                    if sc.is_float() { OP_GROUP_NON_UNIFORM_FMUL } else { OP_GROUP_NON_UNIFORM_IMUL }
                } else if name.ends_with("min") {
                    if sc.is_float() { OP_GROUP_NON_UNIFORM_FMIN } else if sc.is_signed_int() { OP_GROUP_NON_UNIFORM_SMIN } else { OP_GROUP_NON_UNIFORM_UMIN }
                } else if name.ends_with("max") {
                    if sc.is_float() { OP_GROUP_NON_UNIFORM_FMAX } else if sc.is_signed_int() { OP_GROUP_NON_UNIFORM_SMAX } else { OP_GROUP_NON_UNIFORM_UMAX }
                } else if name.ends_with("and") {
                    OP_GROUP_NON_UNIFORM_BITWISE_AND
                } else if name.ends_with("or") {
                    OP_GROUP_NON_UNIFORM_BITWISE_OR
                } else if name.ends_with("xor") {
                    OP_GROUP_NON_UNIFORM_BITWISE_XOR
                } else {
                    return Err(format!("unsupported simd/quad op '{name}'"));
                };
                let id = self.b.inst(op, spv, &[sub, group_op, v.id]);
                Ok(Val { id, ty: v.ty })
            }
        }
    }

    // ---- Metal Stdlib Math & Utilities ----

    fn emit_stdlib(&mut self, name: &str, args: &[Expr]) -> Result<Val, String> {
        // Functions with out-reference / out-pointer parameters must be handled before evaluating args as rvalues.
        if (name == "modf" || name == "sincos") && args.len() >= 2 {
            let x = self.emit_expr(&args[0])?;
            let sc = x.ty.scalar().map(|s| if s.is_float() { s } else { Scalar::F32 }).unwrap_or(Scalar::F32);
            let ty = Ty::vec(sc, x.ty.vec_len().max(1));
            let x = self.coerce_val(x, &ty)?;
            let spv = self.unit.spv_ty(&mut self.b, &ty);
            let (ret_id, out_id) = if name == "modf" {
                let int_id = self.b.ext_inst(spv, GLSL_TRUNC, &[x.id]);
                let frac_id = self.b.inst(OP_FSUB, spv, &[x.id, int_id]);
                (frac_id, int_id)
            } else {
                let sin_id = self.b.ext_inst(spv, GLSL_SIN, &[x.id]);
                let cos_id = self.b.ext_inst(spv, GLSL_COS, &[x.id]);
                (sin_id, cos_id)
            };
            let out_val = Val { id: out_id, ty: ty.clone() };
            if let Ok(lv) = self.emit_lval(&args[1]) {
                self.store_lval(&lv, out_val)?;
            } else if let Ok(pv) = self.emit_expr(&args[1]) {
                match &pv.ty {
                    Ty::Ptr(Space::Device | Space::Constant, inner) => {
                        self.store_to_bda(pv.id, out_val, inner)?;
                    }
                    Ty::Ptr(_, inner) => {
                        let cv = self.coerce_val(out_val, inner)?;
                        self.b.inst_void(OP_STORE, &[pv.id, cv.id]);
                    }
                    _ => {}
                }
            }
            return Ok(Val { id: ret_id, ty });
        }
        let mut vals = Vec::with_capacity(args.len());
        for a in args {
            vals.push(self.emit_expr(a)?);
        }
        let f_unary = |em: &mut Self, glsl: u32, v: Val| -> Result<Val, String> {
            let sc = v.ty.scalar().map(|s| if s.is_float() { s } else { Scalar::F32 }).unwrap_or(Scalar::F32);
            let ty = Ty::vec(sc, v.ty.vec_len().max(1));
            let v = em.coerce_val(v, &ty)?;
            let spv = em.unit.spv_ty(&mut em.b, &ty);
            let id = em.b.ext_inst(spv, glsl, &[v.id]);
            Ok(Val { id, ty })
        };
        let f_binary = |em: &mut Self, glsl: u32, a: Val, b: Val| -> Result<Val, String> {
            let sc = Scalar::promote(a.ty.scalar().unwrap_or(Scalar::F32), b.ty.scalar().unwrap_or(Scalar::F32));
            let sc = if sc.is_float() { sc } else { Scalar::F32 };
            let ty = Ty::vec(sc, a.ty.vec_len().max(b.ty.vec_len()).max(1));
            let a = em.coerce_val(a, &ty)?;
            let b = em.coerce_val(b, &ty)?;
            let spv = em.unit.spv_ty(&mut em.b, &ty);
            let id = em.b.ext_inst(spv, glsl, &[a.id, b.id]);
            Ok(Val { id, ty })
        };

        match name {
            "abs" | "fabs" => {
                let v = vals.remove(0);
                let sc = v.ty.scalar().unwrap_or(Scalar::F32);
                let spv = self.unit.spv_ty(&mut self.b, &v.ty);
                let glsl = if sc.is_float() { GLSL_FABS } else if sc.is_signed_int() { GLSL_SABS } else { return Ok(v); };
                let id = self.b.ext_inst(spv, glsl, &[v.id]);
                Ok(Val { id, ty: v.ty })
            }
            "sign" => {
                let v = vals.remove(0);
                let sc = v.ty.scalar().unwrap_or(Scalar::F32);
                let spv = self.unit.spv_ty(&mut self.b, &v.ty);
                let glsl = if sc.is_float() { GLSL_FSIGN } else { GLSL_SSIGN };
                let id = self.b.ext_inst(spv, glsl, &[v.id]);
                Ok(Val { id, ty: v.ty })
            }
            "floor" => f_unary(self, GLSL_FLOOR, vals.remove(0)),
            "ceil" => f_unary(self, GLSL_CEIL, vals.remove(0)),
            "trunc" => f_unary(self, GLSL_TRUNC, vals.remove(0)),
            "round" => f_unary(self, GLSL_ROUND, vals.remove(0)),
            "rint" => f_unary(self, GLSL_ROUND_EVEN, vals.remove(0)),
            "fract" => f_unary(self, GLSL_FRACT, vals.remove(0)),
            "sin" => f_unary(self, GLSL_SIN, vals.remove(0)),
            "cos" => f_unary(self, GLSL_COS, vals.remove(0)),
            "tan" => f_unary(self, GLSL_TAN, vals.remove(0)),
            "asin" => f_unary(self, GLSL_ASIN, vals.remove(0)),
            "acos" => f_unary(self, GLSL_ACOS, vals.remove(0)),
            "atan" => f_unary(self, GLSL_ATAN, vals.remove(0)),
            "sinh" => f_unary(self, GLSL_SINH, vals.remove(0)),
            "cosh" => f_unary(self, GLSL_COSH, vals.remove(0)),
            "tanh" => f_unary(self, GLSL_TANH, vals.remove(0)),
            "asinh" => f_unary(self, GLSL_ASINH, vals.remove(0)),
            "acosh" => f_unary(self, GLSL_ACOSH, vals.remove(0)),
            "atanh" => f_unary(self, GLSL_ATANH, vals.remove(0)),
            "exp" => f_unary(self, GLSL_EXP, vals.remove(0)),
            "exp2" => f_unary(self, GLSL_EXP2, vals.remove(0)),
            "log" => f_unary(self, GLSL_LOG, vals.remove(0)),
            "log2" => f_unary(self, GLSL_LOG2, vals.remove(0)),
            "sqrt" => f_unary(self, GLSL_SQRT, vals.remove(0)),
            "rsqrt" => f_unary(self, GLSL_INV_SQRT, vals.remove(0)),
            "radians" => f_unary(self, GLSL_RADIANS, vals.remove(0)),
            "degrees" => f_unary(self, GLSL_DEGREES, vals.remove(0)),
            "normalize" => f_unary(self, GLSL_NORMALIZE, vals.remove(0)),
            "pow" | "powr" => {
                let b = vals.pop().unwrap();
                let a = vals.pop().unwrap();
                f_binary(self, GLSL_POW, a, b)
            }
            "atan2" => {
                let b = vals.pop().unwrap();
                let a = vals.pop().unwrap();
                f_binary(self, GLSL_ATAN2, a, b)
            }
            "step" => {
                let b = vals.pop().unwrap();
                let a = vals.pop().unwrap();
                f_binary(self, GLSL_STEP, a, b)
            }
            "reflect" => {
                let b = vals.pop().unwrap();
                let a = vals.pop().unwrap();
                f_binary(self, GLSL_REFLECT, a, b)
            }
            "cross" => {
                let b = vals.pop().unwrap();
                let a = vals.pop().unwrap();
                f_binary(self, GLSL_CROSS, a, b)
            }
            "fmod" => {
                let b = vals.pop().unwrap();
                let a = vals.pop().unwrap();
                self.emit_arith("%", a, b)
            }
            "min" | "fmin" | "max" | "fmax" => {
                let b = vals.pop().unwrap();
                let a = vals.pop().unwrap();
                let sc = Scalar::promote(a.ty.scalar().unwrap_or(Scalar::F32), b.ty.scalar().unwrap_or(Scalar::F32));
                let ty = Ty::vec(sc, a.ty.vec_len().max(b.ty.vec_len()).max(1));
                let a = self.coerce_val(a, &ty)?;
                let b = self.coerce_val(b, &ty)?;
                let spv = self.unit.spv_ty(&mut self.b, &ty);
                let is_min = name.ends_with("min");
                let glsl = match (is_min, sc.is_float(), sc.is_signed_int()) {
                    (true, true, _) => GLSL_FMIN,
                    (true, false, true) => GLSL_SMIN,
                    (true, false, false) => GLSL_UMIN,
                    (false, true, _) => GLSL_FMAX,
                    (false, false, true) => GLSL_SMAX,
                    (false, false, false) => GLSL_UMAX,
                };
                let id = self.b.ext_inst(spv, glsl, &[a.id, b.id]);
                Ok(Val { id, ty })
            }
            "clamp" => {
                let hi = vals.pop().unwrap();
                let lo = vals.pop().unwrap();
                let x = vals.pop().unwrap();
                let sc = Scalar::promote(x.ty.scalar().unwrap_or(Scalar::F32), lo.ty.scalar().unwrap_or(Scalar::F32));
                let ty = Ty::vec(sc, x.ty.vec_len().max(1));
                let x = self.coerce_val(x, &ty)?;
                let lo = self.coerce_val(lo, &ty)?;
                let hi = self.coerce_val(hi, &ty)?;
                let spv = self.unit.spv_ty(&mut self.b, &ty);
                let glsl = if sc.is_float() { GLSL_FCLAMP } else if sc.is_signed_int() { GLSL_SCLAMP } else { GLSL_UCLAMP };
                let id = self.b.ext_inst(spv, glsl, &[x.id, lo.id, hi.id]);
                Ok(Val { id, ty })
            }
            "saturate" => {
                let x = vals.remove(0);
                let sc = x.ty.scalar().unwrap_or(Scalar::F32);
                let ty = Ty::vec(sc, x.ty.vec_len().max(1));
                let x = self.coerce_val(x, &ty)?;
                let spv = self.unit.spv_ty(&mut self.b, &ty);
                let z = self.b.const_null(spv);
                let one = self.const_one(&ty).id;
                let id = self.b.ext_inst(spv, GLSL_FCLAMP, &[x.id, z, one]);
                Ok(Val { id, ty })
            }
            "mix" | "smoothstep" | "fma" | "mad" | "refract" => {
                let c = vals.pop().unwrap();
                let b = vals.pop().unwrap();
                let a = vals.pop().unwrap();
                let sc = a.ty.scalar().map(|s| if s.is_float() { s } else { Scalar::F32 }).unwrap_or(Scalar::F32);
                let n = a.ty.vec_len().max(b.ty.vec_len()).max(c.ty.vec_len()).max(1);
                let ty = Ty::vec(sc, n);
                let a = self.coerce_val(a, &ty)?;
                let b = self.coerce_val(b, &ty)?;
                let c = if name == "refract" { self.coerce_val(c, &Ty::Scalar(sc))? } else { self.coerce_val(c, &ty)? };
                let spv = self.unit.spv_ty(&mut self.b, &ty);
                let glsl = match name {
                    "mix" => GLSL_FMIX,
                    "smoothstep" => GLSL_SMOOTHSTEP,
                    "refract" => GLSL_REFRACT,
                    _ => GLSL_FMA,
                };
                let id = self.b.ext_inst(spv, glsl, &[a.id, b.id, c.id]);
                Ok(Val { id, ty })
            }
            "dot" => {
                let b = vals.pop().unwrap();
                let a = vals.pop().unwrap();
                let sc = Scalar::promote(a.ty.scalar().unwrap_or(Scalar::F32), b.ty.scalar().unwrap_or(Scalar::F32));
                let n = a.ty.vec_len().max(b.ty.vec_len());
                let vty = Ty::vec(sc, n);
                let a = self.coerce_val(a, &vty)?;
                let b = self.coerce_val(b, &vty)?;
                let st = sc.spv(&mut self.b);
                let id = if n <= 1 {
                    self.b.inst(OP_FMUL, st, &[a.id, b.id])
                } else {
                    self.b.inst(OP_DOT, st, &[a.id, b.id])
                };
                Ok(Val { id, ty: Ty::Scalar(sc) })
            }
            "length" => {
                let a = vals.remove(0);
                let sc = a.ty.scalar().unwrap_or(Scalar::F32);
                let st = sc.spv(&mut self.b);
                let id = self.b.ext_inst(st, GLSL_LENGTH, &[a.id]);
                Ok(Val { id, ty: Ty::Scalar(sc) })
            }
            "length_squared" => {
                let a = vals.remove(0);
                let sc = a.ty.scalar().unwrap_or(Scalar::F32);
                let st = sc.spv(&mut self.b);
                let id = if a.ty.vec_len() <= 1 {
                    self.b.inst(OP_FMUL, st, &[a.id, a.id])
                } else {
                    self.b.inst(OP_DOT, st, &[a.id, a.id])
                };
                Ok(Val { id, ty: Ty::Scalar(sc) })
            }
            "distance" => {
                let b = vals.pop().unwrap();
                let a = vals.pop().unwrap();
                let sc = a.ty.scalar().unwrap_or(Scalar::F32);
                let st = sc.spv(&mut self.b);
                let id = self.b.ext_inst(st, GLSL_DISTANCE, &[a.id, b.id]);
                Ok(Val { id, ty: Ty::Scalar(sc) })
            }
            "select" => {
                // Metal `select(a, b, c)`: returns `b` where `c` is true, `a` where `c` is false!
                let c = vals.pop().unwrap();
                let b = vals.pop().unwrap();
                let a = vals.pop().unwrap();
                let ty = a.ty.clone();
                let b = self.coerce_val(b, &ty)?;
                let c_ty = Ty::vec(Scalar::Bool, ty.vec_len().max(1));
                let c = self.coerce_val(c, &c_ty)?;
                let spv = self.unit.spv_ty(&mut self.b, &ty);
                let id = self.b.inst(OP_SELECT, spv, &[c.id, b.id, a.id]);
                Ok(Val { id, ty })
            }
            "all" | "any" => {
                let v = vals.remove(0);
                let n = v.ty.vec_len();
                let bty = Ty::vec(Scalar::Bool, n.max(1));
                let bv = self.coerce_val(v, &bty)?;
                if n <= 1 {
                    return Ok(bv);
                }
                let bt = self.b.ty_bool();
                let id = self.b.inst(if name == "all" { OP_ALL } else { OP_ANY }, bt, &[bv.id]);
                Ok(Val { id, ty: Ty::Scalar(Scalar::Bool) })
            }
            "isnan" | "isinf" | "isfinite" => {
                let v = vals.remove(0);
                let bty = Ty::vec(Scalar::Bool, v.ty.vec_len().max(1));
                let bspv = self.unit.spv_ty(&mut self.b, &bty);
                let id = match name {
                    "isnan" => self.b.inst(OP_IS_NAN, bspv, &[v.id]),
                    "isinf" => self.b.inst(OP_IS_INF, bspv, &[v.id]),
                    _ => {
                        let n1 = self.b.inst(OP_IS_NAN, bspv, &[v.id]);
                        let n2 = self.b.inst(OP_IS_INF, bspv, &[v.id]);
                        let bad = self.b.inst(OP_LOGICAL_OR, bspv, &[n1, n2]);
                        self.b.inst(OP_LOGICAL_NOT, bspv, &[bad])
                    }
                };
                Ok(Val { id, ty: bty })
            }
            "dfdx" | "dFdx" | "dfdy" | "dFdy" | "fwidth" => {
                let v = vals.remove(0);
                let spv = self.unit.spv_ty(&mut self.b, &v.ty);
                let op = match name { "dfdx" | "dFdx" => OP_DPDX, "dfdy" | "dFdy" => OP_DPDY, _ => OP_FWIDTH };
                let id = self.b.inst(op, spv, &[v.id]);
                Ok(Val { id, ty: v.ty })
            }
            "transpose" => {
                let m = vals.remove(0);
                if let Ty::Mat(sc, c, r) = m.ty {
                    let res_ty = Ty::Mat(sc, r, c);
                    let spv = self.unit.spv_ty(&mut self.b, &res_ty);
                    let id = self.b.inst(OP_TRANSPOSE, spv, &[m.id]);
                    Ok(Val { id, ty: res_ty })
                } else {
                    Ok(m)
                }
            }
            "determinant" => {
                let m = vals.remove(0);
                let sc = m.ty.scalar().unwrap_or(Scalar::F32);
                let st = sc.spv(&mut self.b);
                let id = self.b.ext_inst(st, GLSL_DETERMINANT, &[m.id]);
                Ok(Val { id, ty: Ty::Scalar(sc) })
            }
            "inverse" => {
                let m = vals.remove(0);
                let spv = self.unit.spv_ty(&mut self.b, &m.ty);
                let id = self.b.ext_inst(spv, GLSL_MATRIX_INVERSE, &[m.id]);
                Ok(Val { id, ty: m.ty })
            }
            "popcount" => {
                let v = vals.remove(0);
                let spv = self.unit.spv_ty(&mut self.b, &v.ty);
                let id = self.b.inst(OP_BIT_COUNT, spv, &[v.id]);
                Ok(Val { id, ty: v.ty })
            }
            "reverse_bits" => {
                let v = vals.remove(0);
                let spv = self.unit.spv_ty(&mut self.b, &v.ty);
                let id = self.b.inst(OP_BIT_REVERSE, spv, &[v.id]);
                Ok(Val { id, ty: v.ty })
            }
            "ctz" => {
                let v = vals.remove(0);
                let spv = self.unit.spv_ty(&mut self.b, &v.ty);
                let id = self.b.ext_inst(spv, GLSL_FIND_ILSB, &[v.id]);
                Ok(Val { id, ty: v.ty })
            }
            "clz" => {
                let v = vals.remove(0);
                let ty = v.ty.clone();
                let spv = self.unit.spv_ty(&mut self.b, &ty);
                let msb = self.b.ext_inst(spv, GLSL_FIND_UMSB, &[v.id]);
                let c31_id = self.b.const_u32(31);
                let c31 = self.coerce_val(Val { id: c31_id, ty: Ty::Scalar(Scalar::U32) }, &ty)?.id;
                let id = self.b.inst(OP_ISUB, spv, &[c31, msb]);
                Ok(Val { id, ty })
            }
            "pack_float_to_unorm4x8" | "pack_float_to_snorm4x8" | "pack_float_to_unorm2x16" | "pack_float_to_snorm2x16" => {
                let v = vals.remove(0);
                let u32t = self.b.ty_int(32, 0);
                let (glsl, n) = match name {
                    "pack_float_to_unorm4x8" => (GLSL_PACK_UNORM4X8, 4),
                    "pack_float_to_snorm4x8" => (GLSL_PACK_SNORM4X8, 4),
                    "pack_float_to_unorm2x16" => (GLSL_PACK_UNORM2X16, 2),
                    _ => (GLSL_PACK_SNORM2X16, 2),
                };
                let v = self.coerce_val(v, &Ty::vec(Scalar::F32, n))?;
                let id = self.b.ext_inst(u32t, glsl, &[v.id]);
                Ok(Val { id, ty: Ty::Scalar(Scalar::U32) })
            }
            "unpack_unorm4x8_to_float" | "unpack_snorm4x8_to_float" | "unpack_unorm2x16_to_float" | "unpack_snorm2x16_to_float" => {
                let v = vals.remove(0);
                let v = self.coerce_val(v, &Ty::Scalar(Scalar::U32))?;
                let (glsl, n) = match name {
                    "unpack_unorm4x8_to_float" => (GLSL_UNPACK_UNORM4X8, 4),
                    "unpack_snorm4x8_to_float" => (GLSL_UNPACK_SNORM4X8, 4),
                    "unpack_unorm2x16_to_float" => (GLSL_UNPACK_UNORM2X16, 2),
                    _ => (GLSL_UNPACK_SNORM2X16, 2),
                };
                let ty = Ty::vec(Scalar::F32, n);
                let spv = self.unit.spv_ty(&mut self.b, &ty);
                let id = self.b.ext_inst(spv, glsl, &[v.id]);
                Ok(Val { id, ty })
            }
            "exp10" => {
                let v = vals.remove(0);
                let k = Val { id: self.b.const_f32(std::f32::consts::LOG2_10), ty: Ty::Scalar(Scalar::F32) };
                let p = self.emit_arith("*", v, k)?;
                f_unary(self, GLSL_EXP2, p)
            }
            "log10" => {
                let v = vals.remove(0);
                let l = f_unary(self, GLSL_LOG2, v)?;
                let k = Val { id: self.b.const_f32(std::f32::consts::LOG10_2), ty: Ty::Scalar(Scalar::F32) };
                self.emit_arith("*", l, k)
            }
            "sinpi" | "cospi" | "tanpi" => {
                let v = vals.remove(0);
                let pi = Val { id: self.b.const_f32(std::f32::consts::PI), ty: Ty::Scalar(Scalar::F32) };
                let p = self.emit_arith("*", v, pi)?;
                let op = match name { "sinpi" => GLSL_SIN, "cospi" => GLSL_COS, _ => GLSL_TAN };
                f_unary(self, op, p)
            }
            "ldexp" => {
                let x = vals.remove(0);
                let e = vals.remove(0);
                let sc = x.ty.scalar().unwrap_or(Scalar::F32);
                let fsc = if sc.is_float() { sc } else { Scalar::F32 };
                let n = x.ty.vec_len().max(e.ty.vec_len()).max(1);
                let fty = Ty::vec(fsc, n);
                let ity = Ty::vec(Scalar::I32, n);
                let xv = self.coerce_val(x, &fty)?;
                let ev = self.coerce_val(e, &ity)?;
                let spv = self.unit.spv_ty(&mut self.b, &fty);
                let id = self.b.ext_inst(spv, 53 /* GLSL_LDEXP */, &[xv.id, ev.id]);
                Ok(Val { id, ty: fty })
            }
            "copysign" => {
                let x = vals.remove(0);
                let y = vals.remove(0);
                let n = x.ty.vec_len().max(y.ty.vec_len()).max(1);
                let sc = x.ty.scalar().unwrap_or(Scalar::F32);
                let fty = Ty::vec(if sc.is_float() { sc } else { Scalar::F32 }, n);
                let xv = self.coerce_val(x, &fty)?;
                let yv = self.coerce_val(y, &fty)?;
                let ax = f_unary(self, GLSL_FABS, xv)?;
                let zero = Val { id: self.b.const_f32(0.0), ty: Ty::Scalar(Scalar::F32) };
                let zv = self.coerce_val(zero, &fty)?;
                let spv = self.unit.spv_ty(&mut self.b, &fty);
                let neg_id = self.b.inst(OP_FNEGATE, spv, &[ax.id]);
                let bt = self.b.ty_bool();
                let bty = if n > 1 { self.b.ty_vec(bt, n as u32) } else { bt };
                let is_neg = self.b.inst(OP_FORD_LESS_THAN, bty, &[yv.id, zv.id]);
                let id = self.b.inst(OP_SELECT, spv, &[is_neg, neg_id, ax.id]);
                Ok(Val { id, ty: fty })
            }
            "fdim" => {
                let x = vals.remove(0);
                let y = vals.remove(0);
                let d = self.emit_arith("-", x, y)?;
                let z = Val { id: self.b.const_f32(0.0), ty: Ty::Scalar(Scalar::F32) };
                let zv = self.coerce_val(z, &d.ty)?;
                let spv = self.unit.spv_ty(&mut self.b, &d.ty);
                let id = self.b.ext_inst(spv, GLSL_FMAX, &[d.id, zv.id]);
                Ok(Val { id, ty: d.ty })
            }
            "extract_bits" => {
                let base = vals.remove(0);
                let off = self.coerce_val(vals.remove(0), &Ty::Scalar(Scalar::U32))?;
                let cnt = self.coerce_val(vals.remove(0), &Ty::Scalar(Scalar::U32))?;
                let spv = self.unit.spv_ty(&mut self.b, &base.ty);
                let op = if matches!(base.ty.scalar(), Some(Scalar::I8 | Scalar::I16 | Scalar::I32 | Scalar::I64)) { 202 /* OpBitFieldSExtract */ } else { 203 /* OpBitFieldUExtract */ };
                let id = self.b.inst(op, spv, &[base.id, off.id, cnt.id]);
                Ok(Val { id, ty: base.ty })
            }
            "insert_bits" => {
                let base = vals.remove(0);
                let ins = self.coerce_val(vals.remove(0), &base.ty)?;
                let off = self.coerce_val(vals.remove(0), &Ty::Scalar(Scalar::U32))?;
                let cnt = self.coerce_val(vals.remove(0), &Ty::Scalar(Scalar::U32))?;
                let spv = self.unit.spv_ty(&mut self.b, &base.ty);
                let id = self.b.inst(201 /* OpBitFieldInsert */, spv, &[base.id, ins.id, off.id, cnt.id]);
                Ok(Val { id, ty: base.ty })
            }
            "pack_float_to_half2x16" => {
                let v = self.coerce_val(vals.remove(0), &Ty::vec(Scalar::F32, 2))?;
                let u32t = self.b.ty_int(32, 0);
                let id = self.b.ext_inst(u32t, 58 /* GLSL_PACK_HALF2X16 */, &[v.id]);
                Ok(Val { id, ty: Ty::Scalar(Scalar::U32) })
            }
            "unpack_half2x16_to_float" => {
                let v = self.coerce_val(vals.remove(0), &Ty::Scalar(Scalar::U32))?;
                let ty = Ty::vec(Scalar::F32, 2);
                let spv = self.unit.spv_ty(&mut self.b, &ty);
                let id = self.b.ext_inst(spv, 62 /* GLSL_UNPACK_HALF2X16 */, &[v.id]);
                Ok(Val { id, ty })
            }
            _ => Err(format!("unknown MSL function '{name}'")),
        }
    }
}

impl Unit {
    pub fn from_local_item(&mut self, item: &Rc<Item>) {
        match item.as_ref() {
            Item::Struct(sd) if !sd.name.is_empty() && sd.complete => {
                self.struct_decls.insert(sd.name.clone(), sd.clone());
                let _ = self.resolve_struct(&sd.name, &HashMap::new());
            }
            Item::Alias(n, te) => {
                self.aliases.insert(n.clone(), te.clone());
            }
            _ => {}
        }
    }
}

fn is_non_handle_local_ptr(ty: &Ty) -> bool {
    match ty {
        Ty::Ptr(Space::Thread | Space::Threadgroup, inner)
        | Ty::Ref(Space::Thread | Space::Threadgroup, inner) => !inner.is_handle(),
        _ => false,
    }
}

fn parse_swizzle(s: &str, max_n: u8) -> Option<Vec<u8>> {
    if s.is_empty() || s.len() > 4 {
        return None;
    }
    let mut out = Vec::with_capacity(s.len());
    for c in s.chars() {
        let idx = match c {
            'x' | 'r' | 's' => 0,
            'y' | 'g' | 't' => 1,
            'z' | 'b' | 'p' => 2,
            'w' | 'a' | 'q' => 3,
            _ => return None,
        };
        if idx >= max_n {
            return None;
        }
        out.push(idx);
    }
    Some(out)
}
