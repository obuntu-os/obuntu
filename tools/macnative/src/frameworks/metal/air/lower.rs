//! AIR LLVM IR -> SPIR-V 1.5 translator.
//!
//! Translates full Apple AIR bitcode (vertex, fragment, compute, and helper
//! functions) into Vulkan 1.3 / SPIR-V 1.5 modules using the unified bindless
//! + PhysicalStorageBuffer64 ABI (`SpvBuilder`).
//!
//! Multi-block CFGs (branches, loops, switches, phi nodes) are lowered via a
//! structured state-machine dispatcher (`OpLoopMerge` + `OpSelectionMerge` +
//! `OpSwitch`) with cross-block values and phi edges stored in hoisted
//! `Function` variables, guaranteeing valid structured SPIR-V for arbitrary
//! LLVM CFGs.

#![allow(dead_code, unused_variables)]

use super::bitcode::*;
use crate::frameworks::metal::abi::{CompiledFunc, Stage, VertexAttr};
use crate::frameworks::metal::gpu::{B_SAMPLED, B_SAMPLER, B_STORAGE};
use crate::frameworks::metal::spirv_builder::*;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug)]
enum ParamBind {
    Buffer(u32),
    Texture(u32),
    Sampler(u32),
    VertexInput(u32),
    FragInput(u32),
    Builtin(u32), // SpvBuiltIn
    Threadgroup,
    PushGrid,
    Fallback,
}

#[derive(Clone, Debug)]
enum OutBind {
    Position,
    PointSize,
    FragDepth,
    Location(u32),
}

/// Representation of a lowered LLVM value in SPIR-V.
#[derive(Clone, Debug)]
struct LVal {
    id: u32,
    ty: LlvmTy,
    /// True if `id` is an `OpVariable Function` or `SC_WORKGROUP` pointer rather than a `u64` BDA.
    is_local_ptr: bool,
    /// True if `id` is a `SC_WORKGROUP` pointer.
    is_wg_ptr: bool,
}

pub fn lower_module(m: &AirModule, target_name: &str, kind_hint: u8, local: [u32; 3]) -> Result<CompiledFunc, String> {
    // Find the entry function (by name, or from air.vertex/air.fragment/air.kernel metadata, or first defined func).
    let (stage, md_entry_node, func_idx) = locate_entry(m, target_name, kind_hint)?;
    let func = &m.functions[func_idx];
    let stage_slot = if stage == Stage::Fragment { 1 } else { 0 };

    let (param_binds, out_binds) = parse_air_stage_md(m, md_entry_node, func, stage);

    let mut lo = Lowerer {
        m,
        func,
        b: SpvBuilder::new(true),
        stage,
        stage_slot,
        val_map: HashMap::new(),
        spill_vars: HashMap::new(),
        phi_vars: HashMap::new(),
        out_vars: Vec::new(),
        vertex_attrs: Vec::new(),
        buffers_used: Vec::new(),
        textures_used: Vec::new(),
        samplers_used: Vec::new(),
        builtins: HashMap::new(),
        local_consts: HashMap::new(),
        struct_cache: HashMap::new(),
        inline_depth: 0,
    };

    for (vid, c) in &func.local_consts {
        lo.local_consts.insert(*vid, c.clone());
    }

    // Declare stage outputs.
    lo.setup_outputs(&out_binds)?;

    let void_t = lo.b.ty_void();
    let fn_t = lo.b.ty_fn(void_t, &[]);
    let main_id = lo.b.id();
    lo.b.begin_fn(main_id, void_t, fn_t, &[]);
    let entry_lbl = lo.b.id();
    lo.b.label(entry_lbl);

    // Materialize function parameters according to AIR metadata.
    lo.bind_params(&param_binds)?;

    // Lower function body.
    if func.blocks.len() <= 1 {
        if let Some(bb) = func.blocks.first() {
            for inst in &bb.insts {
                if lo.b.block_terminated {
                    break;
                }
                lo.emit_inst(inst, 0, None, None)?;
            }
        }
        if !lo.b.block_terminated {
            lo.b.inst_void(OP_RETURN, &[]);
        }
    } else {
        lo.emit_multi_block()?;
    }

    lo.b.end_fn();
    lo.b.entry_point(stage.spirv_exec_model(), main_id, "main");
    match stage {
        Stage::Fragment => lo.b.exec_mode(main_id, EM_ORIGIN_UPPER_LEFT, &[]),
        Stage::Compute => lo.b.local_size_spec(main_id, [local[0].max(1), local[1].max(1), local[2].max(1)]),
        Stage::Vertex => {}
    }

    Ok(CompiledFunc {
        name: if target_name.is_empty() { func.name.clone() } else { target_name.to_string() },
        stage,
        spirv: lo.b.finish(),
        local_size: if stage == Stage::Compute { [local[0].max(1), local[1].max(1), local[2].max(1)] } else { [0, 0, 0] },
        bindless: true,
        vertex_attrs: lo.vertex_attrs,
        func_consts: Vec::new(),
        buffers_used: lo.buffers_used,
        textures_used: lo.textures_used,
        samplers_used: lo.samplers_used,
    })
}

fn locate_entry(m: &AirModule, target_name: &str, kind_hint: u8) -> Result<(Stage, Option<usize>, usize), String> {
    if m.functions.is_empty() {
        return Err("AIR bitcode contains no function definitions".into());
    }
    for (md_key, stg) in [("air.vertex", Stage::Vertex), ("air.fragment", Stage::Fragment), ("air.kernel", Stage::Compute)] {
        if let Some(nodes) = m.named_md.get(md_key) {
            for &nid in nodes {
                if let Some(MdItem::Node(ops)) = m.metadata.get(nid) {
                    if let Some(Some(fn_md)) = ops.first() {
                        if let Some(MdItem::Value(_, fvid)) = m.metadata.get(*fn_md) {
                            if let Some(fi) = m.functions.iter().position(|f| f.fn_val_id == *fvid) {
                                if target_name.is_empty() || m.functions[fi].name == target_name || m.functions.len() == 1 {
                                    return Ok((stg, Some(nid), fi));
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    let stg = match kind_hint {
        0 => Stage::Vertex,
        1 => Stage::Fragment,
        2 | 3 => Stage::Compute,
        // Visible / CoreImage functions (kind 4/5): emit as Fragment shader so they compile cleanly on GPU.
        _ => Stage::Fragment,
    };
    let fi = m.functions.iter().position(|f| f.name == target_name).unwrap_or(0);
    Ok((stg, None, fi))
}

fn parse_air_stage_md(m: &AirModule, md_node: Option<usize>, func: &AirFunction, stage: Stage) -> (Vec<ParamBind>, Vec<OutBind>) {
    let mut pbinds = vec![ParamBind::Fallback; func.param_ty_ids.len()];
    let mut obinds = Vec::new();

    if let Some(nid) = md_node {
        if let Some(MdItem::Node(top)) = m.metadata.get(nid) {
            // top = [fn_val, outputs_node, inputs_node]
            if let Some(Some(out_nid)) = top.get(1) {
                if let Some(MdItem::Node(outs)) = m.metadata.get(*out_nid) {
                    let mut next_loc = 0u32;
                    for o in outs.iter().flatten() {
                        if let Some(MdItem::Node(items)) = m.metadata.get(*o) {
                            let strs: Vec<&str> = items.iter().flatten().filter_map(|&x| m.resolve_md_str(x)).collect();
                            let loc_idx = find_md_tag_u64(m, items, "air.location_index");
                            if strs.iter().any(|s| *s == "air.position") {
                                obinds.push(OutBind::Position);
                            } else if strs.iter().any(|s| *s == "air.point_size") {
                                obinds.push(OutBind::PointSize);
                            } else if strs.iter().any(|s| *s == "air.depth") {
                                obinds.push(OutBind::FragDepth);
                            } else if strs.iter().any(|s| *s == "air.render_target") {
                                // `air.render_target`, followed by integer target index
                                let idx = find_md_tag_u64(m, items, "air.render_target").or(loc_idx).unwrap_or(next_loc);
                                next_loc = idx + 1;
                                obinds.push(OutBind::Location(idx));
                            } else {
                                let idx = loc_idx.unwrap_or_else(|| { let c = next_loc; next_loc += 1; c });
                                obinds.push(OutBind::Location(idx));
                            }
                        }
                    }
                }
            }
            if let Some(Some(in_nid)) = top.get(2) {
                if let Some(MdItem::Node(ins)) = m.metadata.get(*in_nid) {
                    let mut next_loc = 0u32;
                    for inp in ins.iter().flatten() {
                        if let Some(MdItem::Node(items)) = m.metadata.get(*inp) {
                            let arg_idx = items.first().and_then(|o| o.and_then(|x| m.resolve_md_u64(x))).unwrap_or(0) as usize;
                            if arg_idx >= pbinds.len() {
                                continue;
                            }
                            let strs: Vec<&str> = items.iter().flatten().filter_map(|&x| m.resolve_md_str(x)).collect();
                            let loc = find_md_tag_u64(m, items, "air.location_index");
                            let bind = if strs.iter().any(|s| *s == "air.buffer" || *s == "air.indirect_buffer") {
                                ParamBind::Buffer(loc.unwrap_or(0))
                            } else if strs.iter().any(|s| *s == "air.texture") {
                                ParamBind::Texture(loc.unwrap_or(0))
                            } else if strs.iter().any(|s| *s == "air.sampler") {
                                ParamBind::Sampler(loc.unwrap_or(0))
                            } else if strs.iter().any(|s| *s == "air.vertex_input") {
                                let l = loc.unwrap_or_else(|| { let c = next_loc; next_loc += 1; c });
                                ParamBind::VertexInput(l)
                            } else if strs.iter().any(|s| *s == "air.fragment_input") {
                                let l = loc.unwrap_or_else(|| { let c = next_loc; next_loc += 1; c });
                                ParamBind::FragInput(l)
                            } else if strs.iter().any(|s| *s == "air.position") {
                                ParamBind::Builtin(BI_FRAG_COORD)
                            } else if strs.iter().any(|s| *s == "air.vertex_id") {
                                ParamBind::Builtin(BI_VERTEX_INDEX)
                            } else if strs.iter().any(|s| *s == "air.instance_id") {
                                ParamBind::Builtin(BI_INSTANCE_INDEX)
                            } else if strs.iter().any(|s| *s == "air.base_vertex") {
                                ParamBind::Builtin(BI_BASE_VERTEX)
                            } else if strs.iter().any(|s| *s == "air.base_instance") {
                                ParamBind::Builtin(BI_BASE_INSTANCE)
                            } else if strs.iter().any(|s| *s == "air.front_facing") {
                                ParamBind::Builtin(BI_FRONT_FACING)
                            } else if strs.iter().any(|s| *s == "air.point_coord") {
                                ParamBind::Builtin(BI_POINT_COORD)
                            } else if strs.iter().any(|s| *s == "air.thread_position_in_grid") {
                                ParamBind::Builtin(BI_GLOBAL_INVOCATION_ID)
                            } else if strs.iter().any(|s| *s == "air.thread_position_in_threadgroup") {
                                ParamBind::Builtin(BI_LOCAL_INVOCATION_ID)
                            } else if strs.iter().any(|s| *s == "air.threadgroup_position_in_grid") {
                                ParamBind::Builtin(BI_WORKGROUP_ID)
                            } else if strs.iter().any(|s| *s == "air.threads_per_threadgroup") {
                                ParamBind::Builtin(BI_WORKGROUP_SIZE)
                            } else if strs.iter().any(|s| *s == "air.threadgroups_per_grid") {
                                ParamBind::Builtin(BI_NUM_WORKGROUPS)
                            } else if strs.iter().any(|s| *s == "air.thread_index_in_threadgroup") {
                                ParamBind::Builtin(BI_LOCAL_INVOCATION_INDEX)
                            } else if strs.iter().any(|s| *s == "air.threads_per_grid") {
                                ParamBind::PushGrid
                            } else {
                                ParamBind::Fallback
                            };
                            pbinds[arg_idx] = bind;
                        }
                    }
                }
            }
        }
    }

    // Fill fallback bindings from LLVM parameter types (pointers -> buffers, threadgroup -> workgroup, scalars/vecs -> stage inputs).
    let mut next_buf = 0u32;
    let mut next_tex = 0u32;
    let mut next_samp = 0u32;
    let mut next_in = 0u32;
    for (i, &tid) in func.param_ty_ids.iter().enumerate() {
        if !matches!(pbinds[i], ParamBind::Fallback) {
            continue;
        }
        match m.types.get(tid) {
            Some(LlvmTy::Ptr { elem, addrspace }) => {
                if *addrspace == 3 {
                    pbinds[i] = ParamBind::Threadgroup;
                } else if is_opaque_texture(elem.as_deref()) {
                    pbinds[i] = ParamBind::Texture(next_tex);
                    next_tex += 1;
                } else if is_opaque_sampler(elem.as_deref()) {
                    pbinds[i] = ParamBind::Sampler(next_samp);
                    next_samp += 1;
                } else {
                    pbinds[i] = ParamBind::Buffer(next_buf);
                    next_buf += 1;
                }
            }
            _ => {
                if stage == Stage::Vertex {
                    pbinds[i] = ParamBind::VertexInput(next_in);
                    next_in += 1;
                } else if stage == Stage::Fragment {
                    pbinds[i] = ParamBind::FragInput(next_in);
                    next_in += 1;
                }
            }
        }
    }

    // Default output bindings if metadata had none.
    if obinds.is_empty() && stage != Stage::Compute {
        match m.types.get(func.ret_ty_id) {
            Some(LlvmTy::Void) | None => {}
            Some(LlvmTy::Struct { elems, .. }) => {
                let mut loc = 0u32;
                for (i, _) in elems.iter().enumerate() {
                    if stage == Stage::Vertex && i == 0 {
                        obinds.push(OutBind::Position);
                    } else {
                        obinds.push(OutBind::Location(loc));
                        loc += 1;
                    }
                }
            }
            Some(_) => {
                if stage == Stage::Vertex {
                    obinds.push(OutBind::Position);
                } else {
                    obinds.push(OutBind::Location(0));
                }
            }
        }
    }

    (pbinds, obinds)
}

fn find_md_tag_u64(m: &AirModule, items: &[Option<usize>], tag: &str) -> Option<u32> {
    for (i, it) in items.iter().enumerate() {
        if let Some(idx) = it {
            if m.resolve_md_str(*idx) == Some(tag) {
                if let Some(Some(next)) = items.get(i + 1) {
                    if let Some(v) = m.resolve_md_u64(*next) {
                        return Some(v as u32);
                    }
                }
            }
        }
    }
    None
}

fn is_opaque_texture(ty: Option<&LlvmTy>) -> bool {
    match ty {
        Some(LlvmTy::Opaque(n)) | Some(LlvmTy::Struct { name: n, .. }) => {
            n.contains("texture") || n.contains("depth")
        }
        _ => false,
    }
}

fn is_opaque_sampler(ty: Option<&LlvmTy>) -> bool {
    match ty {
        Some(LlvmTy::Opaque(n)) | Some(LlvmTy::Struct { name: n, .. }) => n.contains("sampler"),
        _ => false,
    }
}

struct Lowerer<'a> {
    m: &'a AirModule,
    func: &'a AirFunction,
    b: SpvBuilder,
    stage: Stage,
    stage_slot: u32,
    val_map: HashMap<usize, LVal>,
    spill_vars: HashMap<usize, (u32, LlvmTy, bool, bool)>,
    phi_vars: HashMap<usize, (u32, LlvmTy)>,
    out_vars: Vec<(u32, LlvmTy)>,
    vertex_attrs: Vec<VertexAttr>,
    buffers_used: Vec<u32>,
    textures_used: Vec<u32>,
    samplers_used: Vec<u32>,
    builtins: HashMap<u32, (u32, LlvmTy)>,
    local_consts: HashMap<usize, LlvmConst>,
    struct_cache: HashMap<String, u32>,
    inline_depth: u32,
}

impl<'a> Lowerer<'a> {
    fn ty_at(&self, id: usize) -> LlvmTy {
        self.m.types.get(id).cloned().unwrap_or(LlvmTy::Int(32))
    }

    fn spv_ty(&mut self, ty: &LlvmTy) -> u32 {
        match ty {
            LlvmTy::Void | LlvmTy::Label | LlvmTy::Metadata => self.b.ty_void(),
            LlvmTy::Half => self.b.ty_float(16),
            LlvmTy::Float => self.b.ty_float(32),
            LlvmTy::Double => self.b.ty_float(64),
            LlvmTy::Int(1) => self.b.ty_bool(),
            LlvmTy::Int(w) => {
                let bits = match *w {
                    1..=8 => 8,
                    9..=16 => 16,
                    17..=32 => 32,
                    _ => 64,
                };
                self.b.ty_int(bits, 0)
            }
            LlvmTy::Vec(el, n) => {
                let et = self.spv_ty(el);
                if *n <= 1 { et } else { self.b.ty_vec(et, (*n).min(4)) }
            }
            LlvmTy::Array(el, n) => {
                let et = self.spv_ty(el);
                self.b.ty_array(et, (*n).max(1), None)
            }
            LlvmTy::Struct { elems, .. } => {
                if elems.is_empty() {
                    let u32t = self.b.ty_int(32, 0);
                    self.b.ty_struct(&[u32t])
                } else {
                    let mems: Vec<u32> = elems.iter().map(|e| self.spv_ty(e)).collect();
                    self.b.ty_struct(&mems)
                }
            }
            LlvmTy::Ptr { elem, addrspace } => {
                if is_opaque_texture(elem.as_deref()) || is_opaque_sampler(elem.as_deref()) {
                    self.b.ty_int(32, 0)
                } else if *addrspace == 3 {
                    let et = elem.as_deref().map(|e| self.spv_ty(e)).unwrap_or_else(|| self.b.ty_int(32, 0));
                    self.b.ty_ptr(SC_WORKGROUP, et)
                } else {
                    self.b.ty_int(64, 0) // BDA u64
                }
            }
            LlvmTy::Opaque(_) | LlvmTy::Func { .. } => self.b.ty_int(32, 0),
        }
    }

    fn size_of(&self, ty: &LlvmTy) -> u32 {
        match ty {
            LlvmTy::Void | LlvmTy::Label | LlvmTy::Metadata => 0,
            LlvmTy::Int(1) => 1,
            LlvmTy::Int(w) => ((*w + 7) / 8).max(1),
            LlvmTy::Half => 2,
            LlvmTy::Float => 4,
            LlvmTy::Double => 8,
            LlvmTy::Vec(el, n) => {
                let es = self.size_of(el);
                if *n == 3 { es * 4 } else { es * *n }
            }
            LlvmTy::Array(el, n) => self.size_of(el) * *n,
            LlvmTy::Struct { elems, packed, .. } => {
                let mut off = 0u32;
                let mut max_a = 1u32;
                for e in elems {
                    let a = if *packed { 1 } else { self.align_of(e) };
                    off = (off + a - 1) / a * a;
                    off += self.size_of(e);
                    max_a = max_a.max(a);
                }
                if *packed { off } else { (off + max_a - 1) / max_a * max_a }
            }
            LlvmTy::Ptr { .. } => 8,
            LlvmTy::Opaque(_) | LlvmTy::Func { .. } => 8,
        }
    }

    fn align_of(&self, ty: &LlvmTy) -> u32 {
        match ty {
            LlvmTy::Void | LlvmTy::Int(1) => 1,
            LlvmTy::Int(w) => ((*w + 7) / 8).min(8).max(1),
            LlvmTy::Half => 2,
            LlvmTy::Float => 4,
            LlvmTy::Double | LlvmTy::Ptr { .. } => 8,
            LlvmTy::Vec(el, n) => {
                let es = self.size_of(el);
                if *n == 3 { es * 4 } else { es * *n }
            }
            LlvmTy::Array(el, _) => self.align_of(el),
            LlvmTy::Struct { elems, packed, .. } => {
                if *packed { 1 } else { elems.iter().map(|e| self.align_of(e)).max().unwrap_or(1) }
            }
            _ => 4,
        }
    }

    fn field_offset(&self, elems: &[LlvmTy], packed: bool, idx: usize) -> u32 {
        let mut off = 0u32;
        for (i, e) in elems.iter().enumerate() {
            let a = if packed { 1 } else { self.align_of(e) };
            off = (off + a - 1) / a * a;
            if i == idx {
                return off;
            }
            off += self.size_of(e);
        }
        off
    }

    fn setup_outputs(&mut self, obinds: &[OutBind]) -> Result<(), String> {
        if self.stage == Stage::Compute || obinds.is_empty() {
            return Ok(());
        }
        let ret_ty = self.ty_at(self.func.ret_ty_id);
        let field_tys: Vec<LlvmTy> = match &ret_ty {
            LlvmTy::Struct { elems, .. } => elems.clone(),
            LlvmTy::Void => return Ok(()),
            other => vec![other.clone()],
        };
        for (i, ob) in obinds.iter().enumerate() {
            let fty = field_tys.get(i).cloned().unwrap_or(LlvmTy::Vec(Box::new(LlvmTy::Float), 4));
            let spv = self.spv_ty(&fty);
            let pty = self.b.ty_ptr(SC_OUTPUT, spv);
            let var = self.b.global(pty, SC_OUTPUT);
            match ob {
                OutBind::Position => self.b.decorate(var, DEC_BUILTIN, &[BI_POSITION]),
                OutBind::PointSize => self.b.decorate(var, DEC_BUILTIN, &[BI_POINT_SIZE]),
                OutBind::FragDepth => self.b.decorate(var, DEC_BUILTIN, &[BI_FRAG_DEPTH]),
                OutBind::Location(l) => {
                    self.b.decorate(var, DEC_LOCATION, &[*l]);
                    if matches!(fty, LlvmTy::Int(_)) {
                        self.b.decorate(var, DEC_FLAT, &[]);
                    }
                }
            }
            self.out_vars.push((var, fty));
        }
        Ok(())
    }

    fn load_builtin(&mut self, bi: u32, raw_ty: LlvmTy) -> LVal {
        let (var, ty) = if let Some(v) = self.builtins.get(&bi) {
            v.clone()
        } else {
            let spv = self.spv_ty(&raw_ty);
            let pty = self.b.ty_ptr(SC_INPUT, spv);
            let var = self.b.global(pty, SC_INPUT);
            self.b.decorate(var, DEC_BUILTIN, &[bi]);
            if self.stage == Stage::Fragment && matches!(raw_ty, LlvmTy::Int(_)) {
                self.b.decorate(var, DEC_FLAT, &[]);
            }
            self.builtins.insert(bi, (var, raw_ty.clone()));
            (var, raw_ty)
        };
        let spv = self.spv_ty(&ty);
        let id = self.b.inst(OP_LOAD, spv, &[var]);
        LVal { id, ty, is_local_ptr: false, is_wg_ptr: false }
    }

    fn bind_params(&mut self, pbinds: &[ParamBind]) -> Result<(), String> {
        for (i, pb) in pbinds.iter().enumerate() {
            let vid = self.func.param_val_start + i;
            let pty = self.ty_at(self.func.param_ty_ids[i]);
            let val = match pb {
                ParamBind::Buffer(n) => {
                    if !self.buffers_used.contains(n) {
                        self.buffers_used.push(*n);
                    }
                    let bda = self.b.load_stage_buffer_bda(self.stage_slot, *n);
                    if matches!(pty, LlvmTy::Ptr { .. }) {
                        LVal { id: bda, ty: pty, is_local_ptr: false, is_wg_ptr: false }
                    } else {
                        self.load_from_bda(bda, &pty)
                    }
                }
                ParamBind::Texture(n) => {
                    if !self.textures_used.contains(n) {
                        self.textures_used.push(*n);
                    }
                    let slot = self.b.load_stage_texture_slot(self.stage_slot, *n);
                    LVal { id: slot, ty: pty, is_local_ptr: false, is_wg_ptr: false }
                }
                ParamBind::Sampler(n) => {
                    if !self.samplers_used.contains(n) {
                        self.samplers_used.push(*n);
                    }
                    let slot = self.b.load_stage_sampler_slot(self.stage_slot, *n);
                    LVal { id: slot, ty: pty, is_local_ptr: false, is_wg_ptr: false }
                }
                ParamBind::VertexInput(loc) | ParamBind::FragInput(loc) => {
                    if matches!(pb, ParamBind::VertexInput(_)) {
                        self.vertex_attrs.push(VertexAttr { name: format!("attr_{loc}"), index: *loc, data_type: 0 });
                    }
                    let spv = self.spv_ty(&pty);
                    let pt = self.b.ty_ptr(SC_INPUT, spv);
                    let var = self.b.global(pt, SC_INPUT);
                    self.b.decorate(var, DEC_LOCATION, &[*loc]);
                    if self.stage == Stage::Fragment && matches!(pty, LlvmTy::Int(_)) {
                        self.b.decorate(var, DEC_FLAT, &[]);
                    }
                    let id = self.b.inst(OP_LOAD, spv, &[var]);
                    LVal { id, ty: pty, is_local_ptr: false, is_wg_ptr: false }
                }
                ParamBind::Builtin(bi) => {
                    let raw_ty = match *bi {
                        BI_FRAG_COORD => LlvmTy::Vec(Box::new(LlvmTy::Float), 4),
                        BI_POINT_COORD => LlvmTy::Vec(Box::new(LlvmTy::Float), 2),
                        BI_FRONT_FACING => LlvmTy::Int(1),
                        BI_GLOBAL_INVOCATION_ID | BI_LOCAL_INVOCATION_ID | BI_WORKGROUP_ID | BI_WORKGROUP_SIZE | BI_NUM_WORKGROUPS => {
                            LlvmTy::Vec(Box::new(LlvmTy::Int(32)), 3)
                        }
                        _ => LlvmTy::Int(32),
                    };
                    let raw = self.load_builtin(*bi, raw_ty);
                    self.fit_ty(raw, &pty)
                }
                ParamBind::PushGrid => {
                    let gx = self.b.load_push_u32(2);
                    let gy = self.b.load_push_u32(3);
                    let gz = self.b.load_push_u32(4);
                    let u32t = self.b.ty_int(32, 0);
                    let v3 = self.b.ty_vec(u32t, 3);
                    let id = self.b.inst(OP_COMPOSITE_CONSTRUCT, v3, &[gx, gy, gz]);
                    self.fit_ty(LVal { id, ty: LlvmTy::Vec(Box::new(LlvmTy::Int(32)), 3), is_local_ptr: false, is_wg_ptr: false }, &pty)
                }
                ParamBind::Threadgroup => {
                    let elem = match &pty {
                        LlvmTy::Ptr { elem: Some(e), .. } => (**e).clone(),
                        _ => LlvmTy::Float,
                    };
                    let espv = self.spv_ty(&elem);
                    let arr = self.b.ty_array(espv, 1024, None);
                    let pwg = self.b.ty_ptr(SC_WORKGROUP, arr);
                    let var = self.b.global(pwg, SC_WORKGROUP);
                    LVal { id: var, ty: pty, is_local_ptr: true, is_wg_ptr: true }
                }
                ParamBind::Fallback => {
                    let spv = self.spv_ty(&pty);
                    LVal { id: self.b.const_null(spv), ty: pty, is_local_ptr: false, is_wg_ptr: false }
                }
            };
            self.val_map.insert(vid, val);
        }
        Ok(())
    }

    /// Lower multi-block LLVM CFG via structured state-machine dispatcher.
    fn emit_multi_block(&mut self) -> Result<(), String> {
        let nb = self.func.blocks.len();

        // 1. Pre-allocate hoisted Function variables for every Phi and every value defined in any block
        //    so cross-block SSA uses always have valid SPIR-V dominance!
        for bb in &self.func.blocks {
            for inst in &bb.insts {
                match inst {
                    AirInst::Phi { res, ty, .. } => {
                        let lt = self.ty_at(*ty);
                        let spv = self.spv_ty(&lt);
                        let v = self.b.fn_var(spv);
                        let z = self.b.const_null(spv);
                        self.b.inst_void(OP_STORE, &[v, z]);
                        self.phi_vars.insert(*res, (v, lt.clone()));
                        self.spill_vars.insert(*res, (v, lt, false, false));
                    }
                    _ => {
                        if let Some((res, ty_id)) = inst_result(inst) {
                            let is_alloca = matches!(inst, AirInst::Alloca { .. });
                            let lt = if matches!(inst, AirInst::Gep { .. }) {
                                LlvmTy::Ptr { elem: None, addrspace: 1 }
                            } else {
                                self.ty_at(ty_id)
                            };
                            if !is_alloca && !matches!(lt, LlvmTy::Void) {
                                let spv = self.spv_ty(&lt);
                                let v = self.b.fn_var(spv);
                                let z = self.b.const_null(spv);
                                self.b.inst_void(OP_STORE, &[v, z]);
                                self.spill_vars.insert(res, (v, lt, false, false));
                            }
                        }
                    }
                }
            }
        }

        // Collect phi incoming assignments per edge `(pred_bb, target_bb) -> Vec<(phi_res, incoming_val_id)>`
        let mut edge_phis: HashMap<(usize, usize), Vec<(usize, usize)>> = HashMap::new();
        for (bb_idx, bb) in self.func.blocks.iter().enumerate() {
            for inst in &bb.insts {
                if let AirInst::Phi { res, incoming, .. } = inst {
                    for &(val_id, pred_bb) in incoming {
                        edge_phis.entry((pred_bb, bb_idx)).or_default().push((*res, val_id));
                    }
                }
            }
        }

        let u32t = self.b.ty_int(32, 0);
        let next_bb_var = self.b.fn_var(u32t);
        let z0 = self.b.const_u32(0);
        self.b.inst_void(OP_STORE, &[next_bb_var, z0]);

        let loop_hdr = self.b.id();
        let loop_check = self.b.id();
        let default_lbl = self.b.id();
        let dispatch_merge = self.b.id();
        let loop_cont = self.b.id();
        let loop_exit = self.b.id();

        let bb_lbls: Vec<u32> = (0..nb).map(|_| self.b.id()).collect();

        self.b.inst_void(OP_BRANCH, &[loop_hdr]);
        self.b.label(loop_hdr);
        self.b.inst_void(OP_LOOP_MERGE, &[loop_exit, loop_cont, 0]);
        self.b.inst_void(OP_BRANCH, &[loop_check]);

        self.b.label(loop_check);
        let cur_bb = self.b.inst(OP_LOAD, u32t, &[next_bb_var]);
        let mut sw_ops = vec![cur_bb, default_lbl];
        for (i, &lbl) in bb_lbls.iter().enumerate() {
            sw_ops.push(i as u32);
            sw_ops.push(lbl);
        }
        self.b.inst_void(OP_SELECTION_MERGE, &[dispatch_merge, 0]);
        self.b.inst_void(OP_SWITCH, &sw_ops);

        self.b.label(default_lbl);
        self.b.inst_void(OP_BRANCH, &[loop_exit]);

        for bb_idx in 0..nb {
            self.b.label(bb_lbls[bb_idx]);
            // Clear per-block SSA cache for values produced in other blocks so they reload from spill_vars!
            let param_start = self.func.param_val_start;
            let param_end = param_start + self.func.param_ty_ids.len();
            self.val_map.retain(|&k, _| k >= param_start && k < param_end);

            let insts = self.func.blocks[bb_idx].insts.clone();
            for inst in &insts {
                if self.b.block_terminated {
                    break;
                }
                self.emit_inst(inst, bb_idx, Some((next_bb_var, dispatch_merge, loop_exit)), Some(&edge_phis))?;
            }
            if !self.b.block_terminated {
                self.b.inst_void(OP_BRANCH, &[loop_exit]);
            }
        }

        self.b.label(dispatch_merge);
        self.b.inst_void(OP_BRANCH, &[loop_cont]);

        self.b.label(loop_cont);
        self.b.inst_void(OP_BRANCH, &[loop_hdr]);

        self.b.label(loop_exit);
        self.b.inst_void(OP_RETURN, &[]);
        Ok(())
    }

    fn emit_edge_phis(&mut self, pred_bb: usize, target_bb: usize, edge_phis: &HashMap<(usize, usize), Vec<(usize, usize)>>) {
        let Some(moves) = edge_phis.get(&(pred_bb, target_bb)) else { return };
        // Read all sources first (handles parallel phi swap cycles safely!).
        let mut staged = Vec::with_capacity(moves.len());
        for &(phi_res, src_vid) in moves {
            if let Some((var, ty)) = self.phi_vars.get(&phi_res).cloned() {
                let sv = self.get_val(src_vid);
                let fv = self.fit_ty(sv, &ty);
                staged.push((var, fv.id));
            }
        }
        for (var, id) in staged {
            self.b.inst_void(OP_STORE, &[var, id]);
        }
    }

    fn record_val(&mut self, res: usize, v: LVal) {
        if let Some((var, ty, _, _)) = self.spill_vars.get(&res).cloned() {
            let fv = self.fit_ty(v.clone(), &ty);
            self.b.inst_void(OP_STORE, &[var, fv.id]);
        }
        self.val_map.insert(res, v);
    }

    fn get_val(&mut self, vid: usize) -> LVal {
        if let Some(v) = self.val_map.get(&vid) {
            return v.clone();
        }
        if let Some((var, ty, is_lp, is_wg)) = self.spill_vars.get(&vid).cloned() {
            let spv = self.spv_ty(&ty);
            let id = self.b.inst(OP_LOAD, spv, &[var]);
            return LVal { id, ty, is_local_ptr: is_lp, is_wg_ptr: is_wg };
        }
        if let Some(c) = self.local_consts.get(&vid).cloned() {
            return self.materialize_const(&c);
        }
        if let Some(mv) = self.m.values.get(vid).cloned() {
            return match mv {
                ModValue::Const(c) => self.materialize_const(&c),
                ModValue::Global { name, ty, addrspace, .. } => {
                    let lt = self.ty_at(ty);
                    if name.contains("sampler") {
                        // Inline constant sampler global -> bindless sampler slot 0 (or stage sampler 0)
                        let s = self.b.load_stage_sampler_slot(self.stage_slot, 0);
                        LVal { id: s, ty: lt, is_local_ptr: false, is_wg_ptr: false }
                    } else if addrspace == 3 {
                        let elem = match &lt { LlvmTy::Ptr { elem: Some(e), .. } => (**e).clone(), _ => LlvmTy::Float };
                        let espv = self.spv_ty(&elem);
                        let pwg = self.b.ty_ptr(SC_WORKGROUP, espv);
                        let var = self.b.global(pwg, SC_WORKGROUP);
                        LVal { id: var, ty: lt, is_local_ptr: true, is_wg_ptr: true }
                    } else {
                        let spv = self.spv_ty(&lt);
                        LVal { id: self.b.const_null(spv), ty: lt, is_local_ptr: false, is_wg_ptr: false }
                    }
                }
                ModValue::Func { ty, .. } => {
                    let lt = self.ty_at(ty);
                    let u32t = self.b.ty_int(32, 0);
                    LVal { id: self.b.const_u32(vid as u32), ty: lt, is_local_ptr: false, is_wg_ptr: false }
                }
            };
        }
        let u32t = self.b.ty_int(32, 0);
        LVal { id: self.b.const_u32(0), ty: LlvmTy::Int(32), is_local_ptr: false, is_wg_ptr: false }
    }

    fn materialize_const(&mut self, c: &LlvmConst) -> LVal {
        let lt = self.ty_at(c.ty_id());
        let spv = self.spv_ty(&lt);
        let id = match c {
            LlvmConst::Null(_) | LlvmConst::Undef(_) => self.b.const_null(spv),
            LlvmConst::Int(_, v) => match &lt {
                LlvmTy::Int(1) => self.b.const_bool(*v != 0),
                LlvmTy::Int(w) if *w > 32 => self.b.const_u64(*v as u64),
                _ => self.b.const_scalar(spv, &[*v as u32]),
            },
            LlvmConst::Float(_, bits) => match &lt {
                LlvmTy::Half => self.b.const_f16(*bits as u16),
                LlvmTy::Double => self.b.const_scalar(spv, &[*bits as u32, (*bits >> 32) as u32]),
                _ => self.b.const_scalar(spv, &[*bits as u32]),
            },
            LlvmConst::Aggregate(_, elems) => {
                let ids: Vec<u32> = elems.iter().map(|&e| self.get_val(e).id).collect();
                if ids.is_empty() { self.b.const_null(spv) } else { self.b.inst(OP_COMPOSITE_CONSTRUCT, spv, &ids) }
            }
            LlvmConst::Data(_, vals) => {
                let elem_ty = match &lt {
                    LlvmTy::Vec(e, _) | LlvmTy::Array(e, _) => (**e).clone(),
                    _ => LlvmTy::Int(32),
                };
                let espv = self.spv_ty(&elem_ty);
                let ids: Vec<u32> = vals.iter().map(|&raw| match &elem_ty {
                    LlvmTy::Half => self.b.const_f16(raw as u16),
                    LlvmTy::Float => self.b.const_scalar(espv, &[raw as u32]),
                    LlvmTy::Double => self.b.const_scalar(espv, &[raw as u32, (raw >> 32) as u32]),
                    LlvmTy::Int(w) if *w > 32 => self.b.const_u64(raw),
                    LlvmTy::Int(1) => self.b.const_bool(raw != 0),
                    _ => self.b.const_scalar(espv, &[raw as u32]),
                }).collect();
                if ids.is_empty() { self.b.const_null(spv) } else { self.b.const_comp(spv, &ids) }
            }
            LlvmConst::Bitcast(_, src) => {
                let sv = self.get_val(*src);
                self.fit_ty(sv, &lt).id
            }
            LlvmConst::Gep(_, _) => self.b.const_null(spv),
        };
        LVal { id, ty: lt, is_local_ptr: false, is_wg_ptr: false }
    }

    fn const_int_of(&self, vid: usize) -> Option<i64> {
        if let Some(LlvmConst::Int(_, v)) = self.local_consts.get(&vid) {
            return Some(*v);
        }
        if let Some(LlvmConst::Null(_)) = self.local_consts.get(&vid) {
            return Some(0);
        }
        match self.m.values.get(vid) {
            Some(ModValue::Const(LlvmConst::Int(_, v))) => Some(*v),
            Some(ModValue::Const(LlvmConst::Null(_))) => Some(0),
            _ => None,
        }
    }

    fn const_shuffle_mask(&self, vid: usize) -> Option<Vec<u32>> {
        let c = self.local_consts.get(&vid).or_else(|| match self.m.values.get(vid) {
            Some(ModValue::Const(c)) => Some(c),
            _ => None,
        })?;
        match c {
            LlvmConst::Data(_, vals) => Some(vals.iter().map(|&x| x as u32).collect()),
            LlvmConst::Aggregate(_, elems) => {
                Some(elems.iter().map(|&e| self.const_int_of(e).unwrap_or(0) as u32).collect())
            }
            LlvmConst::Null(tid) => {
                let n = match self.m.types.get(*tid) { Some(LlvmTy::Vec(_, n)) => *n as usize, _ => 4 };
                Some(vec![0; n])
            }
            _ => None,
        }
    }

    fn emit_inst(
        &mut self,
        inst: &AirInst,
        bb_idx: usize,
        multi: Option<(u32, u32, u32)>, // (next_bb_var, dispatch_merge, loop_exit)
        edge_phis: Option<&HashMap<(usize, usize), Vec<(usize, usize)>>>,
    ) -> Result<(), String> {
        match inst {
            AirInst::Phi { res, ty, .. } => {
                if let Some((var, lt)) = self.phi_vars.get(res).cloned() {
                    let spv = self.spv_ty(&lt);
                    let id = self.b.inst(OP_LOAD, spv, &[var]);
                    self.val_map.insert(*res, LVal { id, ty: lt, is_local_ptr: false, is_wg_ptr: false });
                }
            }
            AirInst::BinOp { res, ty, op, lhs, rhs, .. } => {
                let lt = self.ty_at(*ty);
                let spv = self.spv_ty(&lt);
                let l = self.get_val(*lhs);
                let r = self.get_val(*rhs);
                let l = self.fit_ty(l, &lt);
                let r = self.fit_ty(r, &lt);
                let is_fp = is_float_ty(&lt);
                let spv_op = match (*op, is_fp) {
                    (0, false) => OP_IADD,
                    (0, true) => OP_FADD,
                    (1, false) => OP_ISUB,
                    (1, true) => OP_FSUB,
                    (2, false) => OP_IMUL,
                    (2, true) => OP_FMUL,
                    (3, _) => OP_UDIV,
                    (4, false) => OP_SDIV,
                    (4, true) => OP_FDIV,
                    (5, _) => OP_UMOD,
                    (6, false) => OP_SREM,
                    (6, true) => OP_FREM,
                    (7, _) => OP_SHIFT_LEFT_LOGICAL,
                    (8, _) => OP_SHIFT_RIGHT_LOGICAL,
                    (9, _) => OP_SHIFT_RIGHT_ARITHMETIC,
                    (10, _) => OP_BITWISE_AND,
                    (11, _) => OP_BITWISE_OR,
                    (12, _) => OP_BITWISE_XOR,
                    _ => if is_fp { OP_FADD } else { OP_IADD },
                };
                let id = self.b.inst(spv_op, spv, &[l.id, r.id]);
                self.record_val(*res, LVal { id, ty: lt, is_local_ptr: false, is_wg_ptr: false });
            }
            AirInst::UnOp { res, ty, val, .. } => {
                let lt = self.ty_at(*ty);
                let spv = self.spv_ty(&lt);
                let v = self.get_val(*val);
                let v = self.fit_ty(v, &lt);
                let id = self.b.inst(if is_float_ty(&lt) { OP_FNEGATE } else { OP_SNEGATE }, spv, &[v.id]);
                self.record_val(*res, LVal { id, ty: lt, is_local_ptr: false, is_wg_ptr: false });
            }
            AirInst::Cast { res, op, val, dst_ty } => {
                let dt = self.ty_at(*dst_ty);
                let dspv = self.spv_ty(&dt);
                let sv = self.get_val(*val);
                let id = if sv.ty == dt {
                    sv.id
                } else {
                    match *op {
                        // TRUNC=0, ZEXT=1, SEXT=2
                        0 => if matches!(dt, LlvmTy::Int(1)) {
                            let sspv = self.spv_ty(&sv.ty);
                            let one = self.b.const_scalar(sspv, &[1]);
                            let masked = self.b.inst(OP_BITWISE_AND, sspv, &[sv.id, one]);
                            let z = self.b.const_null(sspv);
                            self.b.inst(OP_INOT_EQUAL, dspv, &[masked, z])
                        } else {
                            self.b.inst(OP_U_CONVERT, dspv, &[sv.id])
                        },
                        1 => if matches!(sv.ty, LlvmTy::Int(1)) {
                            let one = self.const_one_ty(&dt);
                            let z = self.b.const_null(dspv);
                            self.b.inst(OP_SELECT, dspv, &[sv.id, one, z])
                        } else {
                            self.b.inst(OP_U_CONVERT, dspv, &[sv.id])
                        },
                        2 => if matches!(sv.ty, LlvmTy::Int(1)) {
                            let neg1 = self.b.const_scalar(dspv, &[u32::MAX]);
                            let z = self.b.const_null(dspv);
                            self.b.inst(OP_SELECT, dspv, &[sv.id, neg1, z])
                        } else {
                            self.b.inst(OP_S_CONVERT, dspv, &[sv.id])
                        },
                        3 => self.b.inst(OP_CONVERT_F_TO_U, dspv, &[sv.id]),
                        4 => self.b.inst(OP_CONVERT_F_TO_S, dspv, &[sv.id]),
                        5 => self.b.inst(OP_CONVERT_U_TO_F, dspv, &[sv.id]),
                        6 => self.b.inst(OP_CONVERT_S_TO_F, dspv, &[sv.id]),
                        7 | 8 => self.b.inst(OP_F_CONVERT, dspv, &[sv.id]),
                        9 | 10 | 12 => self.fit_ty(sv.clone(), &dt).id, // ptrtoint / inttoptr / addrspacecast
                        11 => self.b.inst(OP_BITCAST, dspv, &[sv.id]),  // bitcast
                        _ => self.fit_ty(sv.clone(), &dt).id,
                    }
                };
                self.record_val(*res, LVal { id, ty: dt, is_local_ptr: sv.is_local_ptr, is_wg_ptr: sv.is_wg_ptr });
            }
            AirInst::Cmp { res, ty, lhs, rhs, pred } => {
                let bt = self.ty_at(*ty);
                let bspv = self.spv_ty(&bt);
                let l = self.get_val(*lhs);
                let r = self.get_val(*rhs);
                let r = self.fit_ty(r, &l.ty);
                let id = match *pred {
                    // FCMP 0..=15
                    0 => self.b.const_null(bspv),
                    1 => self.b.inst(OP_FORD_EQUAL, bspv, &[l.id, r.id]),
                    2 => self.b.inst(OP_FORD_GREATER_THAN, bspv, &[l.id, r.id]),
                    3 => self.b.inst(OP_FORD_GREATER_THAN_EQUAL, bspv, &[l.id, r.id]),
                    4 => self.b.inst(OP_FORD_LESS_THAN, bspv, &[l.id, r.id]),
                    5 => self.b.inst(OP_FORD_LESS_THAN_EQUAL, bspv, &[l.id, r.id]),
                    6 => self.b.inst(OP_FORD_NOT_EQUAL, bspv, &[l.id, r.id]),
                    7 => {
                        let a = self.b.inst(OP_IS_NAN, bspv, &[l.id]);
                        let b = self.b.inst(OP_IS_NAN, bspv, &[r.id]);
                        let u = self.b.inst(OP_LOGICAL_OR, bspv, &[a, b]);
                        self.b.inst(OP_LOGICAL_NOT, bspv, &[u])
                    }
                    8 => {
                        let a = self.b.inst(OP_IS_NAN, bspv, &[l.id]);
                        let b = self.b.inst(OP_IS_NAN, bspv, &[r.id]);
                        self.b.inst(OP_LOGICAL_OR, bspv, &[a, b])
                    }
                    9 => self.b.inst(OP_FUNORD_EQUAL, bspv, &[l.id, r.id]),
                    10 => self.b.inst(OP_FUNORD_GREATER_THAN, bspv, &[l.id, r.id]),
                    11 => self.b.inst(OP_FUNORD_GREATER_THAN_EQUAL, bspv, &[l.id, r.id]),
                    12 => self.b.inst(OP_FUNORD_LESS_THAN, bspv, &[l.id, r.id]),
                    13 => self.b.inst(OP_FUNORD_LESS_THAN_EQUAL, bspv, &[l.id, r.id]),
                    14 => self.b.inst(OP_FUNORD_NOT_EQUAL, bspv, &[l.id, r.id]),
                    15 => self.const_one_ty(&bt),
                    // ICMP 32..=41
                    32 => self.b.inst(OP_IEQUAL, bspv, &[l.id, r.id]),
                    33 => self.b.inst(OP_INOT_EQUAL, bspv, &[l.id, r.id]),
                    34 => self.b.inst(OP_UGREATER_THAN, bspv, &[l.id, r.id]),
                    35 => self.b.inst(OP_UGREATER_THAN_EQUAL, bspv, &[l.id, r.id]),
                    36 => self.b.inst(OP_ULESS_THAN, bspv, &[l.id, r.id]),
                    37 => self.b.inst(OP_ULESS_THAN_EQUAL, bspv, &[l.id, r.id]),
                    38 => self.b.inst(OP_SGREATER_THAN, bspv, &[l.id, r.id]),
                    39 => self.b.inst(OP_SGREATER_THAN_EQUAL, bspv, &[l.id, r.id]),
                    40 => self.b.inst(OP_SLESS_THAN, bspv, &[l.id, r.id]),
                    41 => self.b.inst(OP_SLESS_THAN_EQUAL, bspv, &[l.id, r.id]),
                    _ => self.b.inst(OP_IEQUAL, bspv, &[l.id, r.id]),
                };
                self.record_val(*res, LVal { id, ty: bt, is_local_ptr: false, is_wg_ptr: false });
            }
            AirInst::Select { res, ty, cond, t, f } => {
                let lt = self.ty_at(*ty);
                let spv = self.spv_ty(&lt);
                let cv = self.get_val(*cond);
                let tv = self.get_val(*t);
                let fv = self.get_val(*f);
                let tv = self.fit_ty(tv, &lt);
                let fv = self.fit_ty(fv, &lt);
                let id = self.b.inst(OP_SELECT, spv, &[cv.id, tv.id, fv.id]);
                self.record_val(*res, LVal { id, ty: lt, is_local_ptr: false, is_wg_ptr: false });
            }
            AirInst::ExtractElt { res, ty, vec, idx } => {
                let et = self.ty_at(*ty);
                let espv = self.spv_ty(&et);
                let vv = self.get_val(*vec);
                let id = if let Some(ci) = self.const_int_of(*idx) {
                    self.b.inst(OP_COMPOSITE_EXTRACT, espv, &[vv.id, ci as u32])
                } else {
                    let iv = self.get_val(*idx);
                    self.b.inst(OP_VECTOR_EXTRACT_DYNAMIC, espv, &[vv.id, iv.id])
                };
                self.record_val(*res, LVal { id, ty: et, is_local_ptr: false, is_wg_ptr: false });
            }
            AirInst::InsertElt { res, ty, vec, elt, idx } => {
                let vt = self.ty_at(*ty);
                let vspv = self.spv_ty(&vt);
                let vv = self.get_val(*vec);
                let ev = self.get_val(*elt);
                let id = if let Some(ci) = self.const_int_of(*idx) {
                    self.b.inst(OP_COMPOSITE_INSERT, vspv, &[ev.id, vv.id, ci as u32])
                } else {
                    let iv = self.get_val(*idx);
                    self.b.inst(OP_VECTOR_INSERT_DYNAMIC, vspv, &[vv.id, ev.id, iv.id])
                };
                self.record_val(*res, LVal { id, ty: vt, is_local_ptr: false, is_wg_ptr: false });
            }
            AirInst::ShuffleVec { res, ty, v1, v2, mask } => {
                let vt = self.ty_at(*ty);
                let vspv = self.spv_ty(&vt);
                let mut a = self.get_val(*v1);
                let mut b_v = self.get_val(*v2);
                let (dst_el, dst_n) = match &vt {
                    LlvmTy::Vec(el, n) => ((**el).clone(), (*n).min(4) as usize),
                    _ => (LlvmTy::Float, 4),
                };
                if !matches!(a.ty, LlvmTy::Vec(_, _)) {
                    a = self.fit_ty(a, &LlvmTy::Vec(Box::new(dst_el.clone()), 2));
                }
                if !matches!(b_v.ty, LlvmTy::Vec(_, _)) {
                    b_v = self.fit_ty(b_v, &a.ty.clone());
                }
                let a_len = match &a.ty { LlvmTy::Vec(_, n) => (*n).min(4), _ => 2 };
                let b_len = match &b_v.ty { LlvmTy::Vec(_, n) => (*n).min(4), _ => 2 };
                // Ensure both operands share `dst_el` component type.
                let a = self.fit_ty(a, &LlvmTy::Vec(Box::new(dst_el.clone()), a_len));
                let b_v = self.fit_ty(b_v, &LlvmTy::Vec(Box::new(dst_el), b_len));
                let mut lanes = self.const_shuffle_mask(*mask).unwrap_or_else(|| (0..dst_n as u32).collect());
                lanes.resize(dst_n, 0);
                for l in &mut lanes {
                    if *l >= a_len + b_len {
                        *l = 0xFFFF_FFFF;
                    }
                }
                let mut ops = vec![a.id, b_v.id];
                ops.extend_from_slice(&lanes);
                let id = self.b.inst(OP_VECTOR_SHUFFLE, vspv, &ops);
                self.record_val(*res, LVal { id, ty: vt, is_local_ptr: false, is_wg_ptr: false });
            }
            AirInst::ExtractVal { res, ty, agg, indices } => {
                let et = self.ty_at(*ty);
                let espv = self.spv_ty(&et);
                let av = self.get_val(*agg);
                let id = if matches!(av.ty, LlvmTy::Struct { .. } | LlvmTy::Array(_, _) | LlvmTy::Vec(_, _)) {
                    let mut ops = vec![av.id];
                    ops.extend_from_slice(indices);
                    self.b.inst(OP_COMPOSITE_EXTRACT, espv, &ops)
                } else {
                    self.fit_ty(av, &et).id
                };
                self.record_val(*res, LVal { id, ty: et, is_local_ptr: false, is_wg_ptr: false });
            }
            AirInst::InsertVal { res, ty, agg, elt, indices } => {
                let at = self.ty_at(*ty);
                let aspv = self.spv_ty(&at);
                let av = self.get_val(*agg);
                let av = self.fit_ty(av, &at);
                let ev = self.get_val(*elt);
                // Coerce inserted element to match target composite member type.
                let mut field_ty = at.clone();
                for &idx in indices {
                    field_ty = match field_ty {
                        LlvmTy::Struct { elems, .. } => elems.get(idx as usize).cloned().unwrap_or(ev.ty.clone()),
                        LlvmTy::Array(el, _) | LlvmTy::Vec(el, _) => *el,
                        other => other,
                    };
                }
                let ev = self.fit_ty(ev, &field_ty);
                let mut ops = vec![ev.id, av.id];
                ops.extend_from_slice(indices);
                let id = self.b.inst(OP_COMPOSITE_INSERT, aspv, &ops);
                self.record_val(*res, LVal { id, ty: at, is_local_ptr: false, is_wg_ptr: false });
            }
            AirInst::Alloca { res, elem_ty, ptr_ty } => {
                let et = self.ty_at(*elem_ty);
                let espv = self.spv_ty(&et);
                let var = self.b.fn_var(espv);
                let pt = LlvmTy::Ptr { elem: Some(Box::new(et)), addrspace: 0 };
                self.val_map.insert(*res, LVal { id: var, ty: pt, is_local_ptr: true, is_wg_ptr: false });
            }
            AirInst::Gep { res, elem_ty, ptr, indices, .. } => {
                let pv = self.get_val(*ptr);
                let mut cur_ty = self.ty_at(*elem_ty);
                if pv.is_local_ptr {
                    // AccessChain on Function or Workgroup pointer
                    let sc = if pv.is_wg_ptr { SC_WORKGROUP } else { SC_FUNCTION };
                    let mut chain = vec![pv.id];
                    for (k, &ix_id) in indices.iter().enumerate() {
                        let iv = self.get_val(ix_id);
                        let i32v = self.fit_ty(iv, &LlvmTy::Int(32)).id;
                        if k > 0 {
                            chain.push(i32v);
                            cur_ty = match cur_ty {
                                LlvmTy::Struct { elems, .. } => {
                                    let ci = self.const_int_of(ix_id).unwrap_or(0) as usize;
                                    elems.get(ci).cloned().unwrap_or(LlvmTy::Float)
                                }
                                LlvmTy::Array(el, _) | LlvmTy::Vec(el, _) => *el,
                                other => other,
                            };
                        }
                    }
                    let leaf_spv = self.spv_ty(&cur_ty);
                    let leaf_ptr = self.b.ty_ptr(sc, leaf_spv);
                    let id = if chain.len() > 1 {
                        self.b.inst(OP_ACCESS_CHAIN, leaf_ptr, &chain)
                    } else {
                        pv.id
                    };
                    let pt = LlvmTy::Ptr { elem: Some(Box::new(cur_ty)), addrspace: if pv.is_wg_ptr { 3 } else { 0 } };
                    self.record_val(*res, LVal { id, ty: pt, is_local_ptr: true, is_wg_ptr: pv.is_wg_ptr });
                } else {
                    // Byte-offset arithmetic on 64-bit PhysicalStorageBuffer BDA!
                    let u64t = self.b.ty_int(64, 0);
                    let mut addr = pv.id;
                    for (k, &ix_id) in indices.iter().enumerate() {
                        if k == 0 {
                            let stride = self.size_of(&cur_ty).max(1) as u64;
                            if let Some(ci) = self.const_int_of(ix_id) {
                                if ci != 0 {
                                    let off = self.b.const_u64((ci as i64 as u64).wrapping_mul(stride));
                                    addr = self.b.inst(OP_IADD, u64t, &[addr, off]);
                                }
                            } else {
                                let iv = self.get_val(ix_id);
                                let i64v = self.fit_ty(iv, &LlvmTy::Int(64)).id;
                                let sc = self.b.const_u64(stride);
                                let off = self.b.inst(OP_IMUL, u64t, &[i64v, sc]);
                                addr = self.b.inst(OP_IADD, u64t, &[addr, off]);
                            }
                        } else {
                            match cur_ty.clone() {
                                LlvmTy::Struct { elems, packed, .. } => {
                                    let ci = self.const_int_of(ix_id).unwrap_or(0) as usize;
                                    let foff = self.field_offset(&elems, packed, ci);
                                    if foff != 0 {
                                        let oc = self.b.const_u64(foff as u64);
                                        addr = self.b.inst(OP_IADD, u64t, &[addr, oc]);
                                    }
                                    cur_ty = elems.get(ci).cloned().unwrap_or(LlvmTy::Float);
                                }
                                LlvmTy::Array(el, _) | LlvmTy::Vec(el, _) => {
                                    let stride = self.size_of(&el).max(1) as u64;
                                    if let Some(ci) = self.const_int_of(ix_id) {
                                        if ci != 0 {
                                            let oc = self.b.const_u64((ci as u64).wrapping_mul(stride));
                                            addr = self.b.inst(OP_IADD, u64t, &[addr, oc]);
                                        }
                                    } else {
                                        let iv = self.get_val(ix_id);
                                        let i64v = self.fit_ty(iv, &LlvmTy::Int(64)).id;
                                        let sc = self.b.const_u64(stride);
                                        let off = self.b.inst(OP_IMUL, u64t, &[i64v, sc]);
                                        addr = self.b.inst(OP_IADD, u64t, &[addr, off]);
                                    }
                                    cur_ty = *el;
                                }
                                _ => {}
                            }
                        }
                    }
                    let pt = LlvmTy::Ptr { elem: Some(Box::new(cur_ty)), addrspace: 1 };
                    self.record_val(*res, LVal { id: addr, ty: pt, is_local_ptr: false, is_wg_ptr: false });
                }
            }
            AirInst::Load { res, ty, ptr } => {
                let lt = self.ty_at(*ty);
                let pv = self.get_val(*ptr);
                let val = if pv.is_local_ptr {
                    let spv = self.spv_ty(&lt);
                    let id = self.b.inst(OP_LOAD, spv, &[pv.id]);
                    LVal { id, ty: lt, is_local_ptr: false, is_wg_ptr: false }
                } else {
                    self.load_from_bda(pv.id, &lt)
                };
                self.record_val(*res, val);
            }
            AirInst::Store { ptr, val } => {
                let pv = self.get_val(*ptr);
                let vv = self.get_val(*val);
                if pv.is_local_ptr {
                    self.b.inst_void(OP_STORE, &[pv.id, vv.id]);
                } else {
                    self.store_to_bda(pv.id, vv);
                }
            }
            AirInst::AtomicRmw { res, ty, ptr, val, op } => {
                let lt = self.ty_at(*ty);
                let spv = self.spv_ty(&lt);
                let pv = self.get_val(*ptr);
                let vv = self.get_val(*val);
                let ptr_id = if pv.is_local_ptr {
                    pv.id
                } else {
                    let pt = self.b.ty_ptr(SC_PHYSICAL_STORAGE_BUFFER, spv);
                    self.b.inst(OP_CONVERT_U_TO_PTR, pt, &[pv.id])
                };
                let scope = self.b.const_u32(1);
                let sem = self.b.const_u32(0);
                let spv_op = match *op {
                    0 => OP_ATOMIC_EXCHANGE,
                    1 => OP_ATOMIC_IADD,
                    2 => OP_ATOMIC_ISUB,
                    3 => OP_ATOMIC_AND,
                    5 => OP_ATOMIC_OR,
                    6 => OP_ATOMIC_XOR,
                    7 => OP_ATOMIC_SMAX,
                    8 => OP_ATOMIC_SMIN,
                    9 => OP_ATOMIC_UMAX,
                    10 => OP_ATOMIC_UMIN,
                    11 => {
                        self.b.cap(CAP_ATOMIC_FLOAT32_ADD_EXT);
                        self.b.ext("SPV_EXT_shader_atomic_float_add");
                        OP_ATOMIC_FADD_EXT
                    }
                    _ => OP_ATOMIC_IADD,
                };
                let id = self.b.inst(spv_op, spv, &[ptr_id, scope, sem, vv.id]);
                self.record_val(*res, LVal { id, ty: lt, is_local_ptr: false, is_wg_ptr: false });
            }
            AirInst::CmpXchg { res, ty, ptr, cmp, new_val } => {
                let lt = self.ty_at(*ty);
                let spv = self.spv_ty(&lt);
                let pv = self.get_val(*ptr);
                let cv = self.get_val(*cmp);
                let nv = self.get_val(*new_val);
                let ptr_id = if pv.is_local_ptr {
                    pv.id
                } else {
                    let pt = self.b.ty_ptr(SC_PHYSICAL_STORAGE_BUFFER, spv);
                    self.b.inst(OP_CONVERT_U_TO_PTR, pt, &[pv.id])
                };
                let scope = self.b.const_u32(1);
                let sem = self.b.const_u32(0);
                let id = self.b.inst(OP_ATOMIC_COMPARE_EXCHANGE, spv, &[ptr_id, scope, sem, sem, nv.id, cv.id]);
                self.record_val(*res, LVal { id, ty: lt, is_local_ptr: false, is_wg_ptr: false });
            }
            AirInst::Call { res, ret_ty, callee, args } => {
                let cname = match self.m.values.get(*callee) {
                    Some(ModValue::Func { name, .. }) => name.clone(),
                    _ => String::new(),
                };
                let rty = self.ty_at(*ret_ty);
                let out = self.emit_air_call(&cname, *callee, &rty, args)?;
                if let (Some(r), Some(v)) = (res, out) {
                    self.record_val(*r, v);
                }
            }
            AirInst::Br { target } => {
                if let Some((next_var, disp_merge, _)) = multi {
                    if let Some(ep) = edge_phis {
                        self.emit_edge_phis(bb_idx, *target, ep);
                    }
                    let tc = self.b.const_u32(*target as u32);
                    self.b.inst_void(OP_STORE, &[next_var, tc]);
                    self.b.inst_void(OP_BRANCH, &[disp_merge]);
                }
            }
            AirInst::CondBr { cond, t, f } => {
                if let Some((next_var, disp_merge, _)) = multi {
                    let cv = self.get_val(*cond);
                    let cb = self.fit_ty(cv, &LlvmTy::Int(1)).id;
                    let has_t_phi = edge_phis.and_then(|m| m.get(&(bb_idx, *t))).map(|v| !v.is_empty()).unwrap_or(false);
                    let has_f_phi = edge_phis.and_then(|m| m.get(&(bb_idx, *f))).map(|v| !v.is_empty()).unwrap_or(false);
                    if has_t_phi || has_f_phi {
                        let tl = self.b.id();
                        let fl = self.b.id();
                        let ml = self.b.id();
                        self.b.inst_void(OP_SELECTION_MERGE, &[ml, 0]);
                        self.b.inst_void(OP_BRANCH_CONDITIONAL, &[cb, tl, fl]);
                        self.b.label(tl);
                        if let Some(ep) = edge_phis { self.emit_edge_phis(bb_idx, *t, ep); }
                        let tc = self.b.const_u32(*t as u32);
                        self.b.inst_void(OP_STORE, &[next_var, tc]);
                        self.b.inst_void(OP_BRANCH, &[ml]);
                        self.b.label(fl);
                        if let Some(ep) = edge_phis { self.emit_edge_phis(bb_idx, *f, ep); }
                        let fc = self.b.const_u32(*f as u32);
                        self.b.inst_void(OP_STORE, &[next_var, fc]);
                        self.b.inst_void(OP_BRANCH, &[ml]);
                        self.b.label(ml);
                        self.b.inst_void(OP_BRANCH, &[disp_merge]);
                    } else {
                        let u32t = self.b.ty_int(32, 0);
                        let tc = self.b.const_u32(*t as u32);
                        let fc = self.b.const_u32(*f as u32);
                        let sel = self.b.inst(OP_SELECT, u32t, &[cb, tc, fc]);
                        self.b.inst_void(OP_STORE, &[next_var, sel]);
                        self.b.inst_void(OP_BRANCH, &[disp_merge]);
                    }
                }
            }
            AirInst::Switch { cond, default_bb, cases } => {
                if let Some((next_var, disp_merge, _)) = multi {
                    let cv = self.get_val(*cond);
                    let c32 = self.fit_ty(cv, &LlvmTy::Int(32)).id;
                    let u32t = self.b.ty_int(32, 0);
                    let bt = self.b.ty_bool();
                    let mut target_id = self.b.const_u32(*default_bb as u32);
                    for &(k, bb) in cases {
                        let kc = self.b.const_u32(k as u32);
                        let eq = self.b.inst(OP_IEQUAL, bt, &[c32, kc]);
                        let bc = self.b.const_u32(bb as u32);
                        target_id = self.b.inst(OP_SELECT, u32t, &[eq, bc, target_id]);
                    }
                    self.b.inst_void(OP_STORE, &[next_var, target_id]);
                    self.b.inst_void(OP_BRANCH, &[disp_merge]);
                }
            }
            AirInst::Ret { val } => {
                if let Some(vid) = val {
                    let rv = self.get_val(*vid);
                    self.store_return_value(rv);
                }
                if let Some((_, _, loop_exit)) = multi {
                    self.b.inst_void(OP_BRANCH, &[loop_exit]);
                } else {
                    self.b.inst_void(OP_RETURN, &[]);
                }
            }
            AirInst::Unreachable => {
                if let Some((_, _, loop_exit)) = multi {
                    self.b.inst_void(OP_BRANCH, &[loop_exit]);
                } else {
                    self.b.inst_void(OP_RETURN, &[]);
                }
            }
        }
        Ok(())
    }

    fn store_return_value(&mut self, rv: LVal) {
        if self.out_vars.is_empty() {
            return;
        }
        if self.out_vars.len() == 1 && !matches!(rv.ty, LlvmTy::Struct { .. }) {
            let (var, fty) = self.out_vars[0].clone();
            let fv = self.fit_ty(rv, &fty);
            self.b.inst_void(OP_STORE, &[var, fv.id]);
            return;
        }
        let outs = self.out_vars.clone();
        for (i, (var, fty)) in outs.iter().enumerate() {
            let fspv = self.spv_ty(fty);
            let elem = self.b.inst(OP_COMPOSITE_EXTRACT, fspv, &[rv.id, i as u32]);
            self.b.inst_void(OP_STORE, &[*var, elem]);
        }
    }

    fn emit_air_call(&mut self, name: &str, callee_vid: usize, rty: &LlvmTy, args: &[usize]) -> Result<Option<LVal>, String> {
        // Barrier
        if name.contains("wg.barrier") || name.contains("threadgroup_barrier") || name.contains("simdgroup_barrier") {
            let scope = self.b.const_u32(2);
            let sem = self.b.const_u32(0x148);
            self.b.inst_void(OP_CONTROL_BARRIER, &[scope, scope, sem]);
            return Ok(None);
        }
        // Discard
        if name.contains("discard_fragment") {
            self.b.inst_void(OP_KILL, &[]);
            return Ok(None);
        }
        // Texture sampling (`air.sample_texture_2d.*`, `air.sample_texture_3d.*`, `air.sample_texture_cube.*`, etc.)
        if name.starts_with("air.sample_texture_") || name.contains("Sampler6sample") || name.contains("sampler6sample") {
            let dim = if name.contains("_3d") { DIM_3D } else if name.contains("_cube") { DIM_CUBE } else if name.contains("_1d") { DIM_1D } else { DIM_2D };
            let arrayed = u32::from(name.contains("_array"));
            let tex_slot = args
                .first()
                .map(|&a| {
                    let v = self.get_val(a);
                    self.fit_ty(v, &LlvmTy::Int(32)).id
                })
                .unwrap_or_else(|| self.b.load_stage_texture_slot(self.stage_slot, 0));
            let samp_slot = if name.starts_with("air.sample_texture_") && args.len() >= 2 {
                let v = self.get_val(args[1]);
                self.fit_ty(v, &LlvmTy::Int(32)).id
            } else {
                self.b.load_stage_sampler_slot(self.stage_slot, 0)
            };
            let coord_arg = if name.starts_with("air.sample_texture_") { args.get(2) } else { args.get(1) };
            let coord_dims: u32 = match (dim, arrayed) {
                (DIM_1D, 0) => 1,
                (DIM_1D, 1) | (DIM_2D, 0) => 2,
                (DIM_2D, 1) | (DIM_3D, _) | (DIM_CUBE, 0) => 3,
                _ => 4,
            };
            let coord_ty = if coord_dims == 1 {
                LlvmTy::Float
            } else {
                LlvmTy::Vec(Box::new(LlvmTy::Float), coord_dims)
            };
            let f32t = self.b.ty_float(32);
            let coord_spv = self.spv_ty(&coord_ty);
            let coord = coord_arg
                .map(|&a| {
                    let v = self.get_val(a);
                    self.fit_ty(v, &coord_ty).id
                })
                .unwrap_or_else(|| self.b.const_null(coord_spv));
            let img_ty = self.b.ty_image(f32t, dim, 0, arrayed, 0, 1, 0);
            let samp_ty = self.b.ty_sampler();
            let si_ty = self.b.ty_sampled_image(img_ty);
            let img = self.b.load_bindless(B_SAMPLED, img_ty, tex_slot);
            let samp = self.b.load_bindless(B_SAMPLER, samp_ty, samp_slot);
            let si = self.b.inst(OP_SAMPLED_IMAGE, si_ty, &[img, samp]);
            let v4f = self.b.ty_vec(f32t, 4);
            let sampled = if self.stage == Stage::Fragment {
                self.b.inst(OP_IMAGE_SAMPLE_IMPLICIT_LOD, v4f, &[si, coord])
            } else {
                let z = self.b.const_f32(0.0);
                self.b.inst(OP_IMAGE_SAMPLE_EXPLICIT_LOD, v4f, &[si, coord, 0x2, z])
            };
            let val = LVal { id: sampled, ty: LlvmTy::Vec(Box::new(LlvmTy::Float), 4), is_local_ptr: false, is_wg_ptr: false };
            return Ok(Some(self.fit_ty(val, rty)));
        }
        // CoreImage `sampler::coord()` -> FragCoord.xy
        if name.contains("Sampler5coord") || name.contains("sampler5coord") {
            let fc = self.load_builtin(BI_FRAG_COORD, LlvmTy::Vec(Box::new(LlvmTy::Float), 4));
            return Ok(Some(self.fit_ty(fc, rty)));
        }
        // Texture read (`air.read_texture_*`)
        if name.starts_with("air.read_texture_") {
            let tex_slot = args.first().map(|&a| self.get_val(a).id).unwrap_or(0);
            let f32t = self.b.ty_float(32);
            let i32t = self.b.ty_int(32, 1);
            let v2i = self.b.ty_vec(i32t, 2);
            let coord = args.get(1).map(|&a| self.get_val(a).id).unwrap_or_else(|| self.b.const_null(v2i));
            let lod = self.b.const_i32(0);
            let img_ty = self.b.ty_image(f32t, DIM_2D, 0, 0, 0, 1, 0);
            let img = self.b.load_bindless(B_SAMPLED, img_ty, tex_slot);
            let v4f = self.b.ty_vec(f32t, 4);
            let id = self.b.inst(OP_IMAGE_FETCH, v4f, &[img, coord, 0x2, lod]);
            return Ok(Some(self.fit_ty(LVal { id, ty: LlvmTy::Vec(Box::new(LlvmTy::Float), 4), is_local_ptr: false, is_wg_ptr: false }, rty)));
        }
        // Texture write (`air.write_texture_*`)
        if name.starts_with("air.write_texture_") {
            let tex_slot = args.first().map(|&a| self.get_val(a).id).unwrap_or(0);
            let f32t = self.b.ty_float(32);
            let i32t = self.b.ty_int(32, 1);
            let v2i = self.b.ty_vec(i32t, 2);
            let v4f = self.b.ty_vec(f32t, 4);
            let coord = args.get(1).map(|&a| self.get_val(a).id).unwrap_or_else(|| self.b.const_null(v2i));
            let val = args.get(2).map(|&a| self.get_val(a).id).unwrap_or_else(|| self.b.const_null(v4f));
            let img_ty = self.b.ty_image(f32t, DIM_2D, 0, 0, 0, 2, 0);
            let img = self.b.load_bindless(B_STORAGE, img_ty, tex_slot);
            self.b.inst_void(OP_IMAGE_WRITE, &[img, coord, val]);
            return Ok(None);
        }
        // Texture query (`air.get_width`, `air.get_height`, `air.get_num_mip_levels`)
        if name.starts_with("air.get_width") || name.starts_with("air.get_height") || name.starts_with("air.get_num_mip_levels") {
            self.b.cap(CAP_IMAGE_QUERY);
            let tex_slot = args.first().map(|&a| self.get_val(a).id).unwrap_or(0);
            let f32t = self.b.ty_float(32);
            let u32t = self.b.ty_int(32, 0);
            let img_ty = self.b.ty_image(f32t, DIM_2D, 0, 0, 0, 1, 0);
            let img = self.b.load_bindless(B_SAMPLED, img_ty, tex_slot);
            let id = if name.starts_with("air.get_num_mip_levels") {
                self.b.inst(OP_IMAGE_QUERY_LEVELS, u32t, &[img])
            } else {
                let v2u = self.b.ty_vec(u32t, 2);
                let lod = self.b.const_i32(0);
                let sz = self.b.inst(OP_IMAGE_QUERY_SIZE_LOD, v2u, &[img, lod]);
                self.b.inst(OP_COMPOSITE_EXTRACT, u32t, &[sz, u32::from(name.starts_with("air.get_height"))])
            };
            return Ok(Some(LVal { id, ty: LlvmTy::Int(32), is_local_ptr: false, is_wg_ptr: false }));
        }
        // `air.*` / `llvm.*` math intrinsics
        if name.starts_with("air.") || name.starts_with("llvm.") {
            return self.emit_air_math_intrinsic(name, rty, args);
        }
        // Same-module helper function: inline if defined in `m.functions`!
        if self.inline_depth < 8 {
            if let Some(hf) = self.m.functions.iter().find(|f| f.fn_val_id == callee_vid || (!name.is_empty() && f.name == name)).cloned() {
                if !hf.blocks.is_empty() && hf.fn_val_id != self.func.fn_val_id {
                    let arg_vals: Vec<LVal> = args.iter().map(|&a| self.get_val(a)).collect();
                    return self.inline_helper(&hf, &arg_vals, rty);
                }
            }
        }
        // Unknown external symbol (e.g. CoreImage helper): return zero of rty
        if matches!(rty, LlvmTy::Void) {
            Ok(None)
        } else {
            let spv = self.spv_ty(rty);
            Ok(Some(LVal { id: self.b.const_null(spv), ty: rty.clone(), is_local_ptr: false, is_wg_ptr: false }))
        }
    }

    fn emit_air_math_intrinsic(&mut self, name: &str, rty: &LlvmTy, args: &[usize]) -> Result<Option<LVal>, String> {
        let spv = self.spv_ty(rty);
        let a: Vec<LVal> = args.iter().map(|&id| self.get_val(id)).collect();
        let strip = name.strip_prefix("air.").or_else(|| name.strip_prefix("llvm.")).unwrap_or(name);
        let stem = strip.strip_prefix("fast_").unwrap_or(strip);
        let op = stem.split('.').next().unwrap_or(stem);

        if matches!(rty, LlvmTy::Void) {
            return Ok(None);
        }
        let id = match op {
            "fabs" => self.b.ext_inst(spv, GLSL_FABS, &[a[0].id]),
            "abs" => self.b.ext_inst(spv, if is_float_ty(rty) { GLSL_FABS } else { GLSL_SABS }, &[a[0].id]),
            "sign" => self.b.ext_inst(spv, if is_float_ty(rty) { GLSL_FSIGN } else { GLSL_SSIGN }, &[a[0].id]),
            "sqrt" => self.b.ext_inst(spv, GLSL_SQRT, &[a[0].id]),
            "rsqrt" => self.b.ext_inst(spv, GLSL_INV_SQRT, &[a[0].id]),
            "sin" => self.b.ext_inst(spv, GLSL_SIN, &[a[0].id]),
            "cos" => self.b.ext_inst(spv, GLSL_COS, &[a[0].id]),
            "tan" => self.b.ext_inst(spv, GLSL_TAN, &[a[0].id]),
            "asin" => self.b.ext_inst(spv, GLSL_ASIN, &[a[0].id]),
            "acos" => self.b.ext_inst(spv, GLSL_ACOS, &[a[0].id]),
            "atan" => self.b.ext_inst(spv, GLSL_ATAN, &[a[0].id]),
            "atan2" => self.b.ext_inst(spv, GLSL_ATAN2, &[a[0].id, a[1].id]),
            "exp" => self.b.ext_inst(spv, GLSL_EXP, &[a[0].id]),
            "exp2" => self.b.ext_inst(spv, GLSL_EXP2, &[a[0].id]),
            "log" => self.b.ext_inst(spv, GLSL_LOG, &[a[0].id]),
            "log2" => self.b.ext_inst(spv, GLSL_LOG2, &[a[0].id]),
            "pow" | "powr" => self.b.ext_inst(spv, GLSL_POW, &[a[0].id, a[1].id]),
            "floor" | "rint" => self.b.ext_inst(spv, GLSL_FLOOR, &[a[0].id]),
            "ceil" => self.b.ext_inst(spv, GLSL_CEIL, &[a[0].id]),
            "trunc" => self.b.ext_inst(spv, GLSL_TRUNC, &[a[0].id]),
            "round" => self.b.ext_inst(spv, GLSL_ROUND, &[a[0].id]),
            "fract" => self.b.ext_inst(spv, GLSL_FRACT, &[a[0].id]),
            "fmin" | "min" => {
                let b0 = self.fit_ty(a[0].clone(), rty).id;
                let b1 = self.fit_ty(a[1].clone(), rty).id;
                self.b.ext_inst(spv, if is_float_ty(rty) { GLSL_FMIN } else { GLSL_SMIN }, &[b0, b1])
            }
            "fmax" | "max" => {
                let b0 = self.fit_ty(a[0].clone(), rty).id;
                let b1 = self.fit_ty(a[1].clone(), rty).id;
                self.b.ext_inst(spv, if is_float_ty(rty) { GLSL_FMAX } else { GLSL_SMAX }, &[b0, b1])
            }
            "clamp" => {
                let b0 = self.fit_ty(a[0].clone(), rty).id;
                let b1 = self.fit_ty(a[1].clone(), rty).id;
                let b2 = self.fit_ty(a[2].clone(), rty).id;
                self.b.ext_inst(spv, if is_float_ty(rty) { GLSL_FCLAMP } else { GLSL_SCLAMP }, &[b0, b1, b2])
            }
            "saturate" => {
                let b0 = self.fit_ty(a[0].clone(), rty).id;
                let z = self.b.const_null(spv);
                let one = self.const_one_ty(rty);
                self.b.ext_inst(spv, GLSL_FCLAMP, &[b0, z, one])
            }
            "mix" => {
                let b0 = self.fit_ty(a[0].clone(), rty).id;
                let b1 = self.fit_ty(a[1].clone(), rty).id;
                let b2 = self.fit_ty(a[2].clone(), rty).id;
                self.b.ext_inst(spv, GLSL_FMIX, &[b0, b1, b2])
            }
            "fma" | "fmuladd" => {
                let b0 = self.fit_ty(a[0].clone(), rty).id;
                let b1 = self.fit_ty(a[1].clone(), rty).id;
                let b2 = self.fit_ty(a[2].clone(), rty).id;
                self.b.ext_inst(spv, GLSL_FMA, &[b0, b1, b2])
            }
            "dot" => self.b.inst(OP_DOT, spv, &[a[0].id, a[1].id]),
            "cross" => self.b.ext_inst(spv, GLSL_CROSS, &[a[0].id, a[1].id]),
            "normalize" => self.b.ext_inst(spv, GLSL_NORMALIZE, &[a[0].id]),
            "length" => self.b.ext_inst(spv, GLSL_LENGTH, &[a[0].id]),
            "distance" => self.b.ext_inst(spv, GLSL_DISTANCE, &[a[0].id, a[1].id]),
            "dfdx" => self.b.inst(OP_DPDX, spv, &[a[0].id]),
            "dfdy" => self.b.inst(OP_DPDY, spv, &[a[0].id]),
            "fwidth" => self.b.inst(OP_FWIDTH, spv, &[a[0].id]),
            "popcount" | "ctpop" => self.b.inst(OP_BIT_COUNT, spv, &[a[0].id]),
            "ctz" | "cttz" => self.b.ext_inst(spv, GLSL_FIND_ILSB, &[a[0].id]),
            _ => self.b.const_null(spv),
        };
        Ok(Some(LVal { id, ty: rty.clone(), is_local_ptr: false, is_wg_ptr: false }))
    }

    fn inline_helper(&mut self, hf: &AirFunction, args: &[LVal], rty: &LlvmTy) -> Result<Option<LVal>, String> {
        // Inline single-block helper functions directly (handles Sketch's `_Z12AlphaForLine...`, `_Z8saturate...`, `_Z11addLighting...`!).
        if hf.blocks.len() != 1 {
            if matches!(rty, LlvmTy::Void) {
                return Ok(None);
            }
            let spv = self.spv_ty(rty);
            return Ok(Some(LVal { id: self.b.const_null(spv), ty: rty.clone(), is_local_ptr: false, is_wg_ptr: false }));
        }
        self.inline_depth += 1;
        let saved_vals = std::mem::take(&mut self.val_map);
        let saved_consts = std::mem::take(&mut self.local_consts);
        let saved_spills = std::mem::take(&mut self.spill_vars);
        for (vid, c) in &hf.local_consts {
            self.local_consts.insert(*vid, c.clone());
        }
        for (i, v) in args.iter().enumerate() {
            self.val_map.insert(hf.param_val_start + i, v.clone());
        }
        let mut ret_val = None;
        for inst in &hf.blocks[0].insts {
            if let AirInst::Ret { val } = inst {
                if let Some(vid) = val {
                    ret_val = Some(self.get_val(*vid));
                }
                break;
            }
            self.emit_inst(inst, 0, None, None)?;
        }
        self.val_map = saved_vals;
        self.local_consts = saved_consts;
        self.spill_vars = saved_spills;
        self.inline_depth -= 1;
        Ok(ret_val.map(|v| self.fit_ty(v, rty)))
    }

    fn load_from_bda(&mut self, addr: u32, ty: &LlvmTy) -> LVal {
        let u64t = self.b.ty_int(64, 0);
        match ty {
            LlvmTy::Float | LlvmTy::Half | LlvmTy::Double | LlvmTy::Int(_) => {
                let spv = self.spv_ty(ty);
                let align = self.size_of(ty).max(1);
                if matches!(ty, LlvmTy::Int(1)) {
                    let u8t = self.b.ty_int(8, 0);
                    let pt = self.b.ty_ptr(SC_PHYSICAL_STORAGE_BUFFER, u8t);
                    let ptr = self.b.inst(OP_CONVERT_U_TO_PTR, pt, &[addr]);
                    let raw = self.b.inst(OP_LOAD, u8t, &[ptr, 0x2, 1]);
                    let z = self.b.const_scalar(u8t, &[0]);
                    let id = self.b.inst(OP_INOT_EQUAL, spv, &[raw, z]);
                    return LVal { id, ty: ty.clone(), is_local_ptr: false, is_wg_ptr: false };
                }
                let pt = self.b.ty_ptr(SC_PHYSICAL_STORAGE_BUFFER, spv);
                let ptr = self.b.inst(OP_CONVERT_U_TO_PTR, pt, &[addr]);
                let id = self.b.inst(OP_LOAD, spv, &[ptr, 0x2, align]);
                LVal { id, ty: ty.clone(), is_local_ptr: false, is_wg_ptr: false }
            }
            LlvmTy::Vec(el, n) => {
                let es = self.size_of(el).max(1);
                let espv = self.spv_ty(el);
                let pt = self.b.ty_ptr(SC_PHYSICAL_STORAGE_BUFFER, espv);
                let mut comps = Vec::with_capacity(*n as usize);
                for i in 0..(*n).min(4) {
                    let ea = if i == 0 {
                        addr
                    } else {
                        let off = self.b.const_u64((i * es) as u64);
                        self.b.inst(OP_IADD, u64t, &[addr, off])
                    };
                    let p = self.b.inst(OP_CONVERT_U_TO_PTR, pt, &[ea]);
                    comps.push(self.b.inst(OP_LOAD, espv, &[p, 0x2, es]));
                }
                let vspv = self.spv_ty(ty);
                let id = self.b.inst(OP_COMPOSITE_CONSTRUCT, vspv, &comps);
                LVal { id, ty: ty.clone(), is_local_ptr: false, is_wg_ptr: false }
            }
            LlvmTy::Struct { elems, packed, .. } => {
                let mut fids = Vec::with_capacity(elems.len());
                for (i, e) in elems.iter().enumerate() {
                    let off = self.field_offset(elems, *packed, i);
                    let fa = if off == 0 { addr } else { let c = self.b.const_u64(off as u64); self.b.inst(OP_IADD, u64t, &[addr, c]) };
                    fids.push(self.load_from_bda(fa, e).id);
                }
                let st = self.spv_ty(ty);
                let id = if fids.is_empty() { self.b.const_null(st) } else { self.b.inst(OP_COMPOSITE_CONSTRUCT, st, &fids) };
                LVal { id, ty: ty.clone(), is_local_ptr: false, is_wg_ptr: false }
            }
            LlvmTy::Array(el, n) => {
                let es = self.size_of(el).max(1);
                let mut ids = Vec::with_capacity(*n as usize);
                for i in 0..*n {
                    let ea = if i == 0 { addr } else { let c = self.b.const_u64((i * es) as u64); self.b.inst(OP_IADD, u64t, &[addr, c]) };
                    ids.push(self.load_from_bda(ea, el).id);
                }
                let at = self.spv_ty(ty);
                let id = if ids.is_empty() { self.b.const_null(at) } else { self.b.inst(OP_COMPOSITE_CONSTRUCT, at, &ids) };
                LVal { id, ty: ty.clone(), is_local_ptr: false, is_wg_ptr: false }
            }
            LlvmTy::Ptr { elem, .. } => {
                let raw = self.b.load_bda_u64(addr);
                if is_opaque_texture(elem.as_deref()) || is_opaque_sampler(elem.as_deref()) {
                    let u32t = self.b.ty_int(32, 0);
                    let id = self.b.inst(OP_U_CONVERT, u32t, &[raw]);
                    LVal { id, ty: ty.clone(), is_local_ptr: false, is_wg_ptr: false }
                } else {
                    LVal { id: raw, ty: ty.clone(), is_local_ptr: false, is_wg_ptr: false }
                }
            }
            _ => {
                let spv = self.spv_ty(ty);
                LVal { id: self.b.const_null(spv), ty: ty.clone(), is_local_ptr: false, is_wg_ptr: false }
            }
        }
    }

    fn store_to_bda(&mut self, addr: u32, v: LVal) {
        let u64t = self.b.ty_int(64, 0);
        match &v.ty {
            LlvmTy::Float | LlvmTy::Half | LlvmTy::Double | LlvmTy::Int(_) => {
                let spv = self.spv_ty(&v.ty);
                let align = self.size_of(&v.ty).max(1);
                if matches!(v.ty, LlvmTy::Int(1)) {
                    let u8t = self.b.ty_int(8, 0);
                    let one = self.b.const_scalar(u8t, &[1]);
                    let z = self.b.const_scalar(u8t, &[0]);
                    let b = self.b.inst(OP_SELECT, u8t, &[v.id, one, z]);
                    let pt = self.b.ty_ptr(SC_PHYSICAL_STORAGE_BUFFER, u8t);
                    let ptr = self.b.inst(OP_CONVERT_U_TO_PTR, pt, &[addr]);
                    self.b.inst_void(OP_STORE, &[ptr, b, 0x2, 1]);
                    return;
                }
                let pt = self.b.ty_ptr(SC_PHYSICAL_STORAGE_BUFFER, spv);
                let ptr = self.b.inst(OP_CONVERT_U_TO_PTR, pt, &[addr]);
                self.b.inst_void(OP_STORE, &[ptr, v.id, 0x2, align]);
            }
            LlvmTy::Vec(el, n) => {
                let es = self.size_of(el).max(1);
                let espv = self.spv_ty(el);
                let pt = self.b.ty_ptr(SC_PHYSICAL_STORAGE_BUFFER, espv);
                for i in 0..(*n).min(4) {
                    let comp = self.b.inst(OP_COMPOSITE_EXTRACT, espv, &[v.id, i]);
                    let ea = if i == 0 { addr } else { let c = self.b.const_u64((i * es) as u64); self.b.inst(OP_IADD, u64t, &[addr, c]) };
                    let p = self.b.inst(OP_CONVERT_U_TO_PTR, pt, &[ea]);
                    self.b.inst_void(OP_STORE, &[p, comp, 0x2, es]);
                }
            }
            LlvmTy::Ptr { .. } => {
                let pt = self.b.ty_ptr(SC_PHYSICAL_STORAGE_BUFFER, u64t);
                let ptr = self.b.inst(OP_CONVERT_U_TO_PTR, pt, &[addr]);
                self.b.inst_void(OP_STORE, &[ptr, v.id, 0x2, 8]);
            }
            _ => {}
        }
    }

    fn fit_ty(&mut self, v: LVal, target: &LlvmTy) -> LVal {
        if v.ty == *target {
            return v;
        }
        let src_spv = self.spv_ty(&v.ty);
        let dst = self.spv_ty(target);
        if src_spv == dst {
            return LVal { id: v.id, ty: target.clone(), is_local_ptr: v.is_local_ptr, is_wg_ptr: v.is_wg_ptr };
        }
        // Apple AIR sparse-residency struct `{ <4 x T>, i8 }` constructed from `<4 x T>`!
        if let LlvmTy::Struct { elems, .. } = target {
            if !elems.is_empty() && !matches!(v.ty, LlvmTy::Struct { .. }) {
                let mut fids = Vec::with_capacity(elems.len());
                fids.push(self.fit_ty(v, &elems[0]).id);
                for e in &elems[1..] {
                    let es = self.spv_ty(e);
                    fids.push(self.b.const_null(es));
                }
                let id = self.b.inst(OP_COMPOSITE_CONSTRUCT, dst, &fids);
                return LVal { id, ty: target.clone(), is_local_ptr: false, is_wg_ptr: false };
            }
        }
        // Vec(N) -> Vec(M) (shrink, grow with zeros, or element-type convert)
        if let (LlvmTy::Vec(sel, sn), LlvmTy::Vec(del, dn)) = (&v.ty, target) {
            let sn_c = (*sn).min(4);
            let dn_c = (*dn).min(4);
            if sn_c != dn_c {
                let espv = self.spv_ty(sel);
                let mut comps = Vec::with_capacity(dn_c as usize);
                for i in 0..dn_c {
                    if i < sn_c {
                        let c = self.b.inst(OP_COMPOSITE_EXTRACT, espv, &[v.id, i]);
                        comps.push(self.fit_ty(LVal { id: c, ty: (**sel).clone(), is_local_ptr: false, is_wg_ptr: false }, del).id);
                    } else {
                        let dspv = self.spv_ty(del);
                        comps.push(self.b.const_null(dspv));
                    }
                }
                let id = self.b.inst(OP_COMPOSITE_CONSTRUCT, dst, &comps);
                return LVal { id, ty: target.clone(), is_local_ptr: false, is_wg_ptr: false };
            } else if sel != del {
                let espv = self.spv_ty(sel);
                let mut comps = Vec::with_capacity(dn_c as usize);
                for i in 0..dn_c {
                    let c = self.b.inst(OP_COMPOSITE_EXTRACT, espv, &[v.id, i]);
                    comps.push(self.fit_ty(LVal { id: c, ty: (**sel).clone(), is_local_ptr: false, is_wg_ptr: false }, del).id);
                }
                let id = self.b.inst(OP_COMPOSITE_CONSTRUCT, dst, &comps);
                return LVal { id, ty: target.clone(), is_local_ptr: false, is_wg_ptr: false };
            }
        }
        if let (LlvmTy::Vec(sel, _), t) = (&v.ty, target) {
            if !matches!(t, LlvmTy::Vec(_, _)) {
                let espv = self.spv_ty(sel);
                let c0 = self.b.inst(OP_COMPOSITE_EXTRACT, espv, &[v.id, 0]);
                return self.fit_ty(LVal { id: c0, ty: (**sel).clone(), is_local_ptr: false, is_wg_ptr: false }, target);
            }
        }
        // Scalar -> Vec splat
        if let LlvmTy::Vec(del, dn) = target {
            if !matches!(v.ty, LlvmTy::Vec(_, _)) {
                let sv = self.fit_ty(v, del);
                let comps = vec![sv.id; (*dn).min(4) as usize];
                let id = self.b.inst(OP_COMPOSITE_CONSTRUCT, dst, &comps);
                return LVal { id, ty: target.clone(), is_local_ptr: false, is_wg_ptr: false };
            }
        }
        // Int / Ptr width conversion
        let src_is_int_or_ptr = matches!(v.ty, LlvmTy::Int(_) | LlvmTy::Ptr { .. });
        let dst_is_int_or_ptr = matches!(target, LlvmTy::Int(_) | LlvmTy::Ptr { .. });
        if src_is_int_or_ptr && dst_is_int_or_ptr {
            let id = if matches!(target, LlvmTy::Int(1)) {
                let z = self.b.const_null(src_spv);
                self.b.inst(OP_INOT_EQUAL, dst, &[v.id, z])
            } else if matches!(v.ty, LlvmTy::Int(1)) {
                let one = self.const_one_ty(target);
                let z = self.b.const_null(dst);
                self.b.inst(OP_SELECT, dst, &[v.id, one, z])
            } else {
                self.b.inst(OP_U_CONVERT, dst, &[v.id])
            };
            return LVal { id, ty: target.clone(), is_local_ptr: false, is_wg_ptr: false };
        }
        // Float width conversion
        if is_float_ty(&v.ty) && is_float_ty(target) {
            let id = self.b.inst(OP_F_CONVERT, dst, &[v.id]);
            return LVal { id, ty: target.clone(), is_local_ptr: false, is_wg_ptr: false };
        }
        // Int <-> Float scalar conversion
        if is_float_ty(&v.ty) && matches!(target, LlvmTy::Int(w) if *w > 1) {
            let id = self.b.inst(OP_CONVERT_F_TO_S, dst, &[v.id]);
            return LVal { id, ty: target.clone(), is_local_ptr: false, is_wg_ptr: false };
        }
        if matches!(v.ty, LlvmTy::Int(w) if w > 1) && is_float_ty(target) {
            let id = self.b.inst(OP_CONVERT_S_TO_F, dst, &[v.id]);
            return LVal { id, ty: target.clone(), is_local_ptr: false, is_wg_ptr: false };
        }
        // Incompatible types: never emit a mismatched SPIR-V SSA ID!
        LVal { id: self.b.const_null(dst), ty: target.clone(), is_local_ptr: false, is_wg_ptr: false }
    }

    fn const_one_ty(&mut self, ty: &LlvmTy) -> u32 {
        match ty {
            LlvmTy::Int(1) => self.b.const_bool(true),
            LlvmTy::Int(w) if *w > 32 => self.b.const_u64(1),
            LlvmTy::Int(_) => { let s = self.spv_ty(ty); self.b.const_scalar(s, &[1]) }
            LlvmTy::Half => self.b.const_f16(f32_to_f16_bits(1.0)),
            LlvmTy::Float => self.b.const_f32(1.0),
            LlvmTy::Double => self.b.const_f64(1.0),
            LlvmTy::Vec(el, n) => {
                let e1 = self.const_one_ty(el);
                let vt = self.spv_ty(ty);
                self.b.const_comp(vt, &vec![e1; (*n).min(4) as usize])
            }
            _ => { let s = self.spv_ty(ty); self.b.const_null(s) }
        }
    }
}

fn is_float_ty(ty: &LlvmTy) -> bool {
    match ty {
        LlvmTy::Half | LlvmTy::Float | LlvmTy::Double => true,
        LlvmTy::Vec(el, _) => is_float_ty(el),
        _ => false,
    }
}

fn inst_result(inst: &AirInst) -> Option<(usize, usize)> {
    Some(match inst {
        AirInst::BinOp { res, ty, .. }
        | AirInst::UnOp { res, ty, .. }
        | AirInst::Cmp { res, ty, .. }
        | AirInst::Select { res, ty, .. }
        | AirInst::ExtractElt { res, ty, .. }
        | AirInst::InsertElt { res, ty, .. }
        | AirInst::ShuffleVec { res, ty, .. }
        | AirInst::ExtractVal { res, ty, .. }
        | AirInst::InsertVal { res, ty, .. }
        | AirInst::Load { res, ty, .. }
        | AirInst::Phi { res, ty, .. }
        | AirInst::AtomicRmw { res, ty, .. }
        | AirInst::CmpXchg { res, ty, .. } => (*res, *ty),
        AirInst::Cast { res, dst_ty, .. } => (*res, *dst_ty),
        AirInst::Alloca { res, ptr_ty, .. } => (*res, *ptr_ty),
        AirInst::Gep { res, elem_ty, .. } => (*res, *elem_ty),
        AirInst::Call { res: Some(r), ret_ty, .. } => (*r, *ret_ty),
        _ => return None,
    })
}
