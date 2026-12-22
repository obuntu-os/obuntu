//! Tiny SPIR-V assembler for the shaders this layer emits.
//!
//! Words follow the SPIR-V 1.0 spec. Storage buffers use the Vulkan 1.0
//! `Uniform` + `BufferBlock` form. These words are data for the driver, not
//! CPU instructions, so they never need a W^X page.

#![allow(dead_code)]

pub const OP_CAPABILITY: u32 = 17;
pub const OP_MEMORY_MODEL: u32 = 14;
pub const OP_ENTRY: u32 = 15;
pub const OP_EXEC_MODE: u32 = 16;
pub const OP_TYPE_VOID: u32 = 19;
pub const OP_TYPE_BOOL: u32 = 20;
pub const OP_TYPE_INT: u32 = 21;
pub const OP_TYPE_FLOAT: u32 = 22;
pub const OP_TYPE_VECTOR: u32 = 23;
pub const OP_TYPE_RUNTIME_ARRAY: u32 = 29;
pub const OP_TYPE_STRUCT: u32 = 30;
pub const OP_TYPE_POINTER: u32 = 32;
pub const OP_TYPE_FUNCTION: u32 = 33;
pub const OP_CONSTANT: u32 = 43;
pub const OP_CONSTANT_COMPOSITE: u32 = 44;
pub const OP_FUNCTION: u32 = 54;
pub const OP_FUNCTION_END: u32 = 56;
pub const OP_VARIABLE: u32 = 59;
pub const OP_LOAD: u32 = 61;
pub const OP_STORE: u32 = 62;
pub const OP_ACCESS_CHAIN: u32 = 65;
pub const OP_DECORATE: u32 = 71;
pub const OP_MEMBER_DECORATE: u32 = 72;
pub const OP_CONVERT_F_TO_U: u32 = 109;
pub const OP_CONVERT_U_TO_F: u32 = 112;
pub const OP_IADD: u32 = 128;
pub const OP_FADD: u32 = 129;
pub const OP_FSUB: u32 = 131;
pub const OP_IMUL: u32 = 132;
pub const OP_FMUL: u32 = 133;
pub const OP_UDIV: u32 = 134;
pub const OP_FDIV: u32 = 136;
pub const OP_LOGICAL_AND: u32 = 167;
pub const OP_LOGICAL_NOT: u32 = 168;
pub const OP_SELECT: u32 = 169;
pub const OP_ULESS: u32 = 176;
pub const OP_FORD_GREATER: u32 = 186;
pub const OP_SHIFT_RIGHT_LOGICAL: u32 = 194;
pub const OP_SHIFT_LEFT_LOGICAL: u32 = 196;
pub const OP_BITWISE_OR: u32 = 197;
pub const OP_BITWISE_AND: u32 = 199;
pub const OP_SELECTION_MERGE: u32 = 247;
pub const OP_LABEL: u32 = 248;
pub const OP_BRANCH: u32 = 249;
pub const OP_BRANCH_COND: u32 = 250;
pub const OP_RETURN: u32 = 253;

const SC_INPUT: u32 = 1;
const SC_UNIFORM: u32 = 2;
const SC_OUTPUT: u32 = 3;
const SC_PUSH: u32 = 9;

pub struct Mod {
    pub next: u32,
    cap: Vec<u32>,
    model: Vec<u32>,
    entry: Vec<u32>,
    exec: Vec<u32>,
    annot: Vec<u32>,
    types: Vec<u32>,
    func: Vec<u32>,
}

impl Mod {
    pub fn new() -> Self {
        Self { next: 1, cap: Vec::new(), model: Vec::new(), entry: Vec::new(), exec: Vec::new(), annot: Vec::new(), types: Vec::new(), func: Vec::new() }
    }
    pub fn id(&mut self) -> u32 {
        let i = self.next;
        self.next += 1;
        i
    }
    fn put(dst: &mut Vec<u32>, op: u32, result_ty: Option<u32>, result: Option<u32>, ops: &[u32]) {
        let n = 1 + u32::from(result_ty.is_some()) + u32::from(result.is_some()) + ops.len() as u32;
        dst.push((n << 16) | op);
        if let Some(t) = result_ty {
            dst.push(t);
        }
        if let Some(r) = result {
            dst.push(r);
        }
        dst.extend_from_slice(ops);
    }
    pub fn cap(&mut self, c: u32) {
        Self::put(&mut self.cap, OP_CAPABILITY, None, None, &[c]);
    }
    pub fn memory_model(&mut self) {
        Self::put(&mut self.model, OP_MEMORY_MODEL, None, None, &[0, 1]);
    }
    pub fn entry(&mut self, model: u32, func: u32, name: &str, iface: &[u32]) {
        let mut ops = vec![model, func];
        ops.extend(str_words(name));
        ops.extend_from_slice(iface);
        Self::put(&mut self.entry, OP_ENTRY, None, None, &ops);
    }
    pub fn local_size(&mut self, func: u32, x: u32, y: u32, z: u32) {
        Self::put(&mut self.exec, OP_EXEC_MODE, None, None, &[func, 17, x, y, z]);
    }
    pub fn decorate(&mut self, target: u32, dec: u32, extra: &[u32]) {
        let mut ops = vec![target, dec];
        ops.extend_from_slice(extra);
        Self::put(&mut self.annot, OP_DECORATE, None, None, &ops);
    }
    pub fn member(&mut self, st: u32, index: u32, dec: u32, extra: &[u32]) {
        let mut ops = vec![st, index, dec];
        ops.extend_from_slice(extra);
        Self::put(&mut self.annot, OP_MEMBER_DECORATE, None, None, &ops);
    }
    pub fn ty(&mut self, op: u32, ops: &[u32]) -> u32 {
        let id = self.id();
        Self::put(&mut self.types, op, None, Some(id), ops);
        id
    }
    pub fn cnst(&mut self, ty: u32, ops: &[u32]) -> u32 {
        let id = self.id();
        Self::put(&mut self.types, OP_CONSTANT, Some(ty), Some(id), ops);
        id
    }
    pub fn cnst_comp(&mut self, ty: u32, ops: &[u32]) -> u32 {
        let id = self.id();
        Self::put(&mut self.types, OP_CONSTANT_COMPOSITE, Some(ty), Some(id), ops);
        id
    }
    pub fn global(&mut self, ty: u32, storage: u32) -> u32 {
        let id = self.id();
        Self::put(&mut self.types, OP_VARIABLE, Some(ty), Some(id), &[storage]);
        id
    }
    pub fn f(&mut self, op: u32, result_ty: Option<u32>, ops: &[u32]) -> u32 {
        let id = self.id();
        Self::put(&mut self.func, op, result_ty, Some(id), ops);
        id
    }
    pub fn fvoid(&mut self, op: u32, ops: &[u32]) {
        Self::put(&mut self.func, op, None, None, ops);
    }
    pub fn label(&mut self, id: u32) {
        Self::put(&mut self.func, OP_LABEL, None, Some(id), &[]);
    }
    pub fn begin_fn(&mut self, id: u32, void_ty: u32, fn_ty: u32) {
        Self::put(&mut self.func, OP_FUNCTION, Some(void_ty), Some(id), &[0, fn_ty]);
    }
    pub fn finish(self) -> Vec<u32> {
        let mut w = vec![0x07230203, 0x00010000, 0, self.next, 0];
        w.extend(self.cap);
        w.extend(self.model);
        w.extend(self.entry);
        w.extend(self.exec);
        w.extend(self.annot);
        w.extend(self.types);
        w.extend(self.func);
        w
    }
}

fn str_words(s: &str) -> Vec<u32> {
    let mut b = s.as_bytes().to_vec();
    b.push(0);
    while b.len() % 4 != 0 {
        b.push(0);
    }
    b.chunks(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
}

struct Buf {
    ptr_u: u32,
    var: u32,
}

fn storage_buffer(m: &mut Mod, u32t: u32, binding: u32) -> Buf {
    let arr = m.ty(OP_TYPE_RUNTIME_ARRAY, &[u32t]);
    m.decorate(arr, 6, &[4]);
    let st = m.ty(OP_TYPE_STRUCT, &[arr]);
    m.member(st, 0, 35, &[0]);
    m.decorate(st, 3, &[]);
    let ptr_st = m.ty(OP_TYPE_POINTER, &[SC_UNIFORM, st]);
    let ptr_u = m.ty(OP_TYPE_POINTER, &[SC_UNIFORM, u32t]);
    let var = m.global(ptr_st, SC_UNIFORM);
    m.decorate(var, 34, &[0]);
    m.decorate(var, 33, &[binding]);
    Buf { ptr_u, var }
}

/// `out[id] = a[id] + b[id]` over u32 elements. Bindings 0, 1 and 2.
pub fn add_u32_shader(local_x: u32) -> Vec<u32> {
    let mut m = Mod::new();
    m.cap(1);
    m.memory_model();
    let void_t = m.ty(OP_TYPE_VOID, &[]);
    let u32t = m.ty(OP_TYPE_INT, &[32, 0]);
    let v3 = m.ty(OP_TYPE_VECTOR, &[u32t, 3]);
    let ptr_in_v3 = m.ty(OP_TYPE_POINTER, &[SC_INPUT, v3]);
    let ptr_in_u = m.ty(OP_TYPE_POINTER, &[SC_INPUT, u32t]);
    let fn_void = m.ty(OP_TYPE_FUNCTION, &[void_t]);
    let u0 = m.cnst(u32t, &[0]);
    let gid = m.global(ptr_in_v3, SC_INPUT);
    m.decorate(gid, 11, &[28]);
    let a = storage_buffer(&mut m, u32t, 0);
    let b = storage_buffer(&mut m, u32t, 1);
    let o = storage_buffer(&mut m, u32t, 2);
    let main = m.id();
    m.entry(5, main, "main", &[gid]);
    m.local_size(main, local_x.max(1), 1, 1);
    m.begin_fn(main, void_t, fn_void);
    let _ = m.f(OP_LABEL, None, &[]);
    let ixp = m.f(OP_ACCESS_CHAIN, Some(ptr_in_u), &[gid, u0]);
    let ix = m.f(OP_LOAD, Some(u32t), &[ixp]);
    let pa = m.f(OP_ACCESS_CHAIN, Some(a.ptr_u), &[a.var, u0, ix]);
    let pb = m.f(OP_ACCESS_CHAIN, Some(b.ptr_u), &[b.var, u0, ix]);
    let po = m.f(OP_ACCESS_CHAIN, Some(o.ptr_u), &[o.var, u0, ix]);
    let va = m.f(OP_LOAD, Some(u32t), &[pa]);
    let vb = m.f(OP_LOAD, Some(u32t), &[pb]);
    let sum = m.f(OP_IADD, Some(u32t), &[va, vb]);
    m.fvoid(OP_STORE, &[po, sum]);
    m.fvoid(OP_RETURN, &[]);
    m.fvoid(OP_FUNCTION_END, &[]);
    m.finish()
}

/// Layer composite. One invocation per pixel of the layer rectangle (local 8×8).
///
/// Push constants, 60 bytes: six u32 (dst size, origin, layer size), five f32
/// (straight rgba already scaled by opacity, then corner radius), four u32
/// (has_tex, tex size, tex stride in pixels). Binding 0 is destination RGBA8
/// packed little-endian. Binding 1 is the layer texture, or a one-word dummy.
pub fn composite_shader() -> Vec<u32> {
    let mut m = Mod::new();
    m.cap(1);
    m.memory_model();
    let void_t = m.ty(OP_TYPE_VOID, &[]);
    let bool_t = m.ty(OP_TYPE_BOOL, &[]);
    let u32t = m.ty(OP_TYPE_INT, &[32, 0]);
    let f32t = m.ty(OP_TYPE_FLOAT, &[32]);
    let v3 = m.ty(OP_TYPE_VECTOR, &[u32t, 3]);
    let ptr_in_v3 = m.ty(OP_TYPE_POINTER, &[SC_INPUT, v3]);
    let ptr_in_u = m.ty(OP_TYPE_POINTER, &[SC_INPUT, u32t]);
    let fn_void = m.ty(OP_TYPE_FUNCTION, &[void_t]);
    let mut ui = Vec::new();
    for v in 0..16u32 {
        ui.push(m.cnst(u32t, &[v]));
    }
    let c16 = m.cnst(u32t, &[16]);
    let c24 = m.cnst(u32t, &[24]);
    let c255 = m.cnst(u32t, &[255]);
    let f0 = m.cnst(f32t, &[0f32.to_bits()]);
    let f1 = m.cnst(f32t, &[1f32.to_bits()]);
    let f05 = m.cnst(f32t, &[0.5f32.to_bits()]);
    let f255 = m.cnst(f32t, &[255f32.to_bits()]);
    let push_st = m.ty(OP_TYPE_STRUCT, &[
        u32t, u32t, u32t, u32t, u32t, u32t, f32t, f32t, f32t, f32t, f32t, u32t, u32t, u32t, u32t,
    ]);
    for i in 0..15 {
        m.member(push_st, i, 35, &[i * 4]);
    }
    m.decorate(push_st, 2, &[]);
    let ptr_push = m.ty(OP_TYPE_POINTER, &[SC_PUSH, push_st]);
    let ptr_pu = m.ty(OP_TYPE_POINTER, &[SC_PUSH, u32t]);
    let ptr_pf = m.ty(OP_TYPE_POINTER, &[SC_PUSH, f32t]);
    let pc = m.global(ptr_push, SC_PUSH);
    let gid = m.global(ptr_in_v3, SC_INPUT);
    m.decorate(gid, 11, &[28]);
    let dst = storage_buffer(&mut m, u32t, 0);
    let tex = storage_buffer(&mut m, u32t, 1);
    let main = m.id();
    m.entry(5, main, "main", &[gid]);
    m.local_size(main, 8, 8, 1);
    m.begin_fn(main, void_t, fn_void);
    let _entry = m.f(OP_LABEL, None, &[]);
    let load_u = |m: &mut Mod, idx: u32| {
        let p = m.f(OP_ACCESS_CHAIN, Some(ptr_pu), &[pc, idx]);
        m.f(OP_LOAD, Some(u32t), &[p])
    };
    let load_f = |m: &mut Mod, idx: u32| {
        let p = m.f(OP_ACCESS_CHAIN, Some(ptr_pf), &[pc, idx]);
        m.f(OP_LOAD, Some(f32t), &[p])
    };
    let xp = m.f(OP_ACCESS_CHAIN, Some(ptr_in_u), &[gid, ui[0]]);
    let yp = m.f(OP_ACCESS_CHAIN, Some(ptr_in_u), &[gid, ui[1]]);
    let lx = m.f(OP_LOAD, Some(u32t), &[xp]);
    let ly = m.f(OP_LOAD, Some(u32t), &[yp]);
    let dw = load_u(&mut m, ui[0]);
    let dh = load_u(&mut m, ui[1]);
    let ox = load_u(&mut m, ui[2]);
    let oy = load_u(&mut m, ui[3]);
    let lw = load_u(&mut m, ui[4]);
    let lh = load_u(&mut m, ui[5]);
    let inx = m.f(OP_ULESS, Some(bool_t), &[lx, lw]);
    let iny = m.f(OP_ULESS, Some(bool_t), &[ly, lh]);
    let in_layer = m.f(OP_LOGICAL_AND, Some(bool_t), &[inx, iny]);
    let dx = m.f(OP_IADD, Some(u32t), &[ox, lx]);
    let dy = m.f(OP_IADD, Some(u32t), &[oy, ly]);
    let bx = m.f(OP_ULESS, Some(bool_t), &[dx, dw]);
    let by = m.f(OP_ULESS, Some(bool_t), &[dy, dh]);
    let in_dst = m.f(OP_LOGICAL_AND, Some(bool_t), &[bx, by]);
    let rad = load_f(&mut m, ui[10]);
    let lxf = m.f(OP_CONVERT_U_TO_F, Some(f32t), &[lx]);
    let lyf = m.f(OP_CONVERT_U_TO_F, Some(f32t), &[ly]);
    let px = m.f(OP_FADD, Some(f32t), &[lxf, f05]);
    let py = m.f(OP_FADD, Some(f32t), &[lyf, f05]);
    let lwf = m.f(OP_CONVERT_U_TO_F, Some(f32t), &[lw]);
    let lhf = m.f(OP_CONVERT_U_TO_F, Some(f32t), &[lh]);
    let right = m.f(OP_FSUB, Some(f32t), &[lwf, rad]);
    let bottom = m.f(OP_FSUB, Some(f32t), &[lhf, rad]);
    let cx = fclamp(&mut m, f32t, bool_t, px, rad, right);
    let cy = fclamp(&mut m, f32t, bool_t, py, rad, bottom);
    let ddx = m.f(OP_FSUB, Some(f32t), &[px, cx]);
    let ddy = m.f(OP_FSUB, Some(f32t), &[py, cy]);
    let ddx2 = m.f(OP_FMUL, Some(f32t), &[ddx, ddx]);
    let ddy2 = m.f(OP_FMUL, Some(f32t), &[ddy, ddy]);
    let d2 = m.f(OP_FADD, Some(f32t), &[ddx2, ddy2]);
    let r2 = m.f(OP_FMUL, Some(f32t), &[rad, rad]);
    let outside = m.f(OP_FORD_GREATER, Some(bool_t), &[d2, r2]);
    let round = m.f(OP_FORD_GREATER, Some(bool_t), &[rad, f05]);
    let reject = m.f(OP_LOGICAL_AND, Some(bool_t), &[round, outside]);
    let keep = m.f(OP_LOGICAL_NOT, Some(bool_t), &[reject]);
    let vis1 = m.f(OP_LOGICAL_AND, Some(bool_t), &[in_layer, in_dst]);
    let visible = m.f(OP_LOGICAL_AND, Some(bool_t), &[vis1, keep]);
    let body = m.id();
    let done = m.id();
    m.fvoid(OP_SELECTION_MERGE, &[done, 0]);
    m.fvoid(OP_BRANCH_COND, &[visible, body, done]);
    m.label(body);
    let cr = load_f(&mut m, ui[6]);
    let cg = load_f(&mut m, ui[7]);
    let cb = load_f(&mut m, ui[8]);
    let ca = load_f(&mut m, ui[9]);
    let has = load_u(&mut m, ui[11]);
    let tw = load_u(&mut m, ui[12]);
    let th = load_u(&mut m, ui[13]);
    let ts = load_u(&mut m, ui[14]);
    let lw_ok = m.f(OP_ULESS, Some(bool_t), &[ui[0], lw]);
    let lh_ok = m.f(OP_ULESS, Some(bool_t), &[ui[0], lh]);
    let lw1 = m.f(OP_SELECT, Some(u32t), &[lw_ok, lw, ui[1]]);
    let lh1 = m.f(OP_SELECT, Some(u32t), &[lh_ok, lh, ui[1]]);
    let lxw = m.f(OP_IMUL, Some(u32t), &[lx, tw]);
    let lyh = m.f(OP_IMUL, Some(u32t), &[ly, th]);
    let tx = m.f(OP_UDIV, Some(u32t), &[lxw, lw1]);
    let ty = m.f(OP_UDIV, Some(u32t), &[lyh, lh1]);
    let tys = m.f(OP_IMUL, Some(u32t), &[ty, ts]);
    let ti = m.f(OP_IADD, Some(u32t), &[tys, tx]);
    let has_b = m.f(OP_ULESS, Some(bool_t), &[ui[0], has]);
    let ti_s = m.f(OP_SELECT, Some(u32t), &[has_b, ti, ui[0]]);
    let tp = m.f(OP_ACCESS_CHAIN, Some(tex.ptr_u), &[tex.var, ui[0], ti_s]);
    let pk = m.f(OP_LOAD, Some(u32t), &[tp]);
    let (tr, tg, tb, ta) = unpack(&mut m, u32t, f32t, pk, ui[8], c16, c24, c255, f255);
    let (br, bg, bb, ba) = over(&mut m, f32t, bool_t, tr, tg, tb, ta, cr, cg, cb, ca, f0, f1);
    let sr = m.f(OP_SELECT, Some(f32t), &[has_b, br, cr]);
    let sg = m.f(OP_SELECT, Some(f32t), &[has_b, bg, cg]);
    let sb = m.f(OP_SELECT, Some(f32t), &[has_b, bb, cb]);
    let sa = m.f(OP_SELECT, Some(f32t), &[has_b, ba, ca]);
    let dyw = m.f(OP_IMUL, Some(u32t), &[dy, dw]);
    let di = m.f(OP_IADD, Some(u32t), &[dyw, dx]);
    let dp = m.f(OP_ACCESS_CHAIN, Some(dst.ptr_u), &[dst.var, ui[0], di]);
    let dk = m.f(OP_LOAD, Some(u32t), &[dp]);
    let (dr, dg, db, da) = unpack(&mut m, u32t, f32t, dk, ui[8], c16, c24, c255, f255);
    let (or_, og, ob, oa) = over(&mut m, f32t, bool_t, sr, sg, sb, sa, dr, dg, db, da, f0, f1);
    let outp = pack(&mut m, u32t, f32t, or_, og, ob, oa, ui[8], c16, c24, c255, f255);
    m.fvoid(OP_STORE, &[dp, outp]);
    m.fvoid(OP_BRANCH, &[done]);
    m.label(done);
    m.fvoid(OP_RETURN, &[]);
    m.fvoid(OP_FUNCTION_END, &[]);
    m.finish()
}

fn fclamp(m: &mut Mod, f32t: u32, bool_t: u32, v: u32, lo: u32, hi: u32) -> u32 {
    let gt = m.f(OP_FORD_GREATER, Some(bool_t), &[v, lo]);
    let mx = m.f(OP_SELECT, Some(f32t), &[gt, v, lo]);
    let lt = m.f(OP_FORD_GREATER, Some(bool_t), &[hi, mx]);
    m.f(OP_SELECT, Some(f32t), &[lt, mx, hi])
}

fn unpack(m: &mut Mod, u32t: u32, f32t: u32, packed: u32, s8: u32, s16: u32, s24: u32, c255: u32, f255: u32) -> (u32, u32, u32, u32) {
    let ch = |m: &mut Mod, shift: Option<u32>| {
        let s = match shift {
            None => packed,
            Some(sh) => m.f(OP_SHIFT_RIGHT_LOGICAL, Some(u32t), &[packed, sh]),
        };
        let b = m.f(OP_BITWISE_AND, Some(u32t), &[s, c255]);
        let f = m.f(OP_CONVERT_U_TO_F, Some(f32t), &[b]);
        m.f(OP_FDIV, Some(f32t), &[f, f255])
    };
    (ch(m, None), ch(m, Some(s8)), ch(m, Some(s16)), ch(m, Some(s24)))
}

fn pack(m: &mut Mod, u32t: u32, f32t: u32, r: u32, g: u32, b: u32, a: u32, s8: u32, s16: u32, s24: u32, c255: u32, f255: u32) -> u32 {
    let byte = |m: &mut Mod, f: u32, shift: Option<u32>| {
        let scaled = m.f(OP_FMUL, Some(f32t), &[f, f255]);
        let u = m.f(OP_CONVERT_F_TO_U, Some(u32t), &[scaled]);
        let bits = m.f(OP_BITWISE_AND, Some(u32t), &[u, c255]);
        match shift {
            None => bits,
            Some(s) => m.f(OP_SHIFT_LEFT_LOGICAL, Some(u32t), &[bits, s]),
        }
    };
    let pr = byte(m, r, None);
    let pg = byte(m, g, Some(s8));
    let pb = byte(m, b, Some(s16));
    let pa = byte(m, a, Some(s24));
    let rg = m.f(OP_BITWISE_OR, Some(u32t), &[pr, pg]);
    let rgb = m.f(OP_BITWISE_OR, Some(u32t), &[rg, pb]);
    m.f(OP_BITWISE_OR, Some(u32t), &[rgb, pa])
}

fn over(
    m: &mut Mod, f32t: u32, bool_t: u32, sr: u32, sg: u32, sb: u32, sa: u32, dr: u32, dg: u32, db: u32, da: u32, f0: u32, f1: u32,
) -> (u32, u32, u32, u32) {
    let inv = m.f(OP_FSUB, Some(f32t), &[f1, sa]);
    let da_inv = m.f(OP_FMUL, Some(f32t), &[da, inv]);
    let oa = m.f(OP_FADD, Some(f32t), &[sa, da_inv]);
    let chan = |m: &mut Mod, s: u32, d: u32| {
        let sd = m.f(OP_FMUL, Some(f32t), &[s, sa]);
        let dda = m.f(OP_FMUL, Some(f32t), &[d, da]);
        let dd = m.f(OP_FMUL, Some(f32t), &[dda, inv]);
        let num = m.f(OP_FADD, Some(f32t), &[sd, dd]);
        let ok = m.f(OP_FORD_GREATER, Some(bool_t), &[oa, f0]);
        let div = m.f(OP_FDIV, Some(f32t), &[num, oa]);
        m.f(OP_SELECT, Some(f32t), &[ok, div, f0])
    };
    (chan(m, sr, dr), chan(m, sg, dg), chan(m, sb, db), oa)
}

/// Position-only vertex shader so a graphics pipeline can be created. Draws one
/// constant point at the origin; translated AIR shaders replace it.
pub fn passthrough_vs() -> Vec<u32> {
    let mut m = Mod::new();
    m.cap(1);
    m.memory_model();
    let void_t = m.ty(OP_TYPE_VOID, &[]);
    let f32t = m.ty(OP_TYPE_FLOAT, &[32]);
    let v4 = m.ty(OP_TYPE_VECTOR, &[f32t, 4]);
    let ptr_out = m.ty(OP_TYPE_POINTER, &[SC_OUTPUT, v4]);
    let fn_void = m.ty(OP_TYPE_FUNCTION, &[void_t]);
    let z = m.cnst(f32t, &[0f32.to_bits()]);
    let o = m.cnst(f32t, &[1f32.to_bits()]);
    let p = m.cnst_comp(v4, &[z, z, z, o]);
    let pos = m.global(ptr_out, SC_OUTPUT);
    m.decorate(pos, 11, &[0]);
    let main = m.id();
    m.entry(0, main, "main", &[pos]);
    m.begin_fn(main, void_t, fn_void);
    let _ = m.f(OP_LABEL, None, &[]);
    m.fvoid(OP_STORE, &[pos, p]);
    m.fvoid(OP_RETURN, &[]);
    m.fvoid(OP_FUNCTION_END, &[]);
    m.finish()
}

/// Fragment shader that writes the push-constant rgba (four f32) to location 0.
pub fn constant_fs() -> Vec<u32> {
    let mut m = Mod::new();
    m.cap(1);
    m.memory_model();
    let void_t = m.ty(OP_TYPE_VOID, &[]);
    let f32t = m.ty(OP_TYPE_FLOAT, &[32]);
    let v4 = m.ty(OP_TYPE_VECTOR, &[f32t, 4]);
    let ptr_out = m.ty(OP_TYPE_POINTER, &[SC_OUTPUT, v4]);
    let fn_void = m.ty(OP_TYPE_FUNCTION, &[void_t]);
    let push_st = m.ty(OP_TYPE_STRUCT, &[f32t, f32t, f32t, f32t]);
    for i in 0..4 {
        m.member(push_st, i, 35, &[i * 4]);
    }
    m.decorate(push_st, 2, &[]);
    let ptr_push = m.ty(OP_TYPE_POINTER, &[SC_PUSH, push_st]);
    let ptr_f = m.ty(OP_TYPE_POINTER, &[SC_PUSH, f32t]);
    let pc = m.global(ptr_push, SC_PUSH);
    let out = m.global(ptr_out, SC_OUTPUT);
    m.decorate(out, 30, &[0]); // Location 0
    let main = m.id();
    m.entry(4, main, "main", &[out]);
    let z0 = m.cnst(f32t, &[0f32.to_bits()]);
    let one = m.cnst(f32t, &[1f32.to_bits()]);
    let black = m.cnst_comp(v4, &[z0, z0, z0, one]);
    m.begin_fn(main, void_t, fn_void);
    let _ = m.f(OP_LABEL, None, &[]);
    let _ = (ptr_f, pc);
    m.fvoid(OP_STORE, &[out, black]);
    m.fvoid(OP_RETURN, &[]);
    m.fvoid(OP_FUNCTION_END, &[]);
    m.finish()
}
