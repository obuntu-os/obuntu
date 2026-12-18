//! Apple Metallib (`MTLB`) container reader and full AIR (LLVM bitcode) -> SPIR-V 1.5 translator.
//!
//! Supports both real Apple 88-byte `MTLB` containers (with `NAME`/`TYPE`/`OFFT`/`MDSZ`
//! tagged function directories and `0x0B17C0DE` bitcode wrappers) and minimal synthetic
//! `MTLB` containers. Translated SPIR-V is cached on disk under `~/.cache/obuntu-mac/shaders/`.

#![allow(dead_code)]

pub mod bitcode;
pub mod lower;

use super::abi::{CompiledFunc, Stage};
use super::spirv::Mod;

pub const AIR_COVERAGE: &str = "\
Full AIR (Apple metallib) -> SPIR-V 1.5 translator:\n\
- Real Apple 88-byte MTLB containers (NAME/TYPE/OFFT/MDSZ tags, 0x0B17C0DE wrapper) and raw BC bitcode.\n\
- Complete LLVM bitstream reader: VBR(8) block IDs, BLOCKINFO, all DEFINE_ABBREV encodings\n\
  (Literal, Fixed, VBR, Array, Char6, Blob), TYPE_BLOCK_ID_NEW, CONSTANTS_BLOCK, METADATA_BLOCK\n\
  (including METADATA_STRINGS 6-bit VBR length tables), STRTAB_BLOCK, VALUE_SYMTAB_BLOCK, FUNCTION_BLOCK.\n\
- Full AIR -> SPIR-V 1.5 lowering: branches, loops, switches, phi nodes (structured CFG),\n\
  int8/16/32/64, half/float/double, vectors, structs, arrays, GEP, load/store, casts/bitcasts,\n\
  select, extract/insert/shuffle, threadgroup memory (addrspace 3), textures & samplers,\n\
  atomics, air.*/llvm.* math intrinsics, helper inlining, vertex/fragment/compute stages & argument buffers.\n";

#[derive(Clone, Debug)]
pub struct MetalFunc {
    pub name: String,
    /// Apple MTLB function type: 0=Vertex, 1=Fragment, 2/3=Kernel, 4=Visible, 5=Stitchable/CI.
    pub kind: u8,
    pub local: [u32; 3],
    pub bitcode: Vec<u8>,
}

/// Read functions from a real Apple 88-byte `MTLB` container, a synthetic 80-byte
/// `MTLB` container, or a raw `BC\xc0\xde` stream.
pub fn read_metallib(bytes: &[u8]) -> Vec<MetalFunc> {
    if bytes.len() >= 88 && &bytes[0..4] == b"MTLB" {
        if let Some(funcs) = read_apple_mtlb(bytes) {
            if !funcs.is_empty() {
                return funcs;
            }
        }
    }
    if bytes.len() >= 80 && &bytes[0..4] == b"MTLB" {
        let n = u16::from_le_bytes([bytes[14], bytes[15]]) as usize;
        let dir = u64::from_le_bytes(bytes[16..24].try_into().unwrap()) as usize;
        let size = u64::from_le_bytes(bytes[24..32].try_into().unwrap()) as usize;
        if n > 0 && dir.saturating_add(size) <= bytes.len() && size >= n * 32 {
            let mut out = Vec::new();
            for i in 0..n {
                let r = &bytes[dir + i * 32..dir + i * 32 + 32];
                let no = u32::from_le_bytes(r[0..4].try_into().unwrap()) as usize;
                let nl = u32::from_le_bytes(r[4..8].try_into().unwrap()) as usize;
                let co = u32::from_le_bytes(r[8..12].try_into().unwrap()) as usize;
                let cl = u32::from_le_bytes(r[12..16].try_into().unwrap()) as usize;
                if no + nl > bytes.len() || co + cl > bytes.len() {
                    continue;
                }
                out.push(MetalFunc {
                    name: String::from_utf8_lossy(&bytes[no..no + nl]).into_owned(),
                    kind: r[16],
                    local: [
                        u32::from_le_bytes(r[20..24].try_into().unwrap()),
                        u32::from_le_bytes(r[24..28].try_into().unwrap()),
                        u32::from_le_bytes(r[28..32].try_into().unwrap()),
                    ],
                    bitcode: bytes[co..co + cl].to_vec(),
                });
            }
            if !out.is_empty() {
                return out;
            }
        }
    }
    // Raw BC\xc0\xde fallback
    let mut out = Vec::new();
    let mut i = 0;
    while i + 4 <= bytes.len() {
        if bytes[i..i + 4] == [b'B', b'C', 0xC0, 0xDE] {
            let rest = &bytes[i + 4..];
            let end = rest
                .windows(4)
                .position(|w| w == [b'B', b'C', 0xC0, 0xDE])
                .map(|p| i + 4 + p)
                .unwrap_or(bytes.len());
            out.push(MetalFunc { name: format!("kernel{}", out.len()), kind: 3, local: [1, 1, 1], bitcode: bytes[i..end].to_vec() });
            i = end;
        } else {
            i += 1;
        }
    }
    out
}

/// Real Apple MTLB header (88 bytes = 0x58):
/// - 0x10..0x18: file_size
/// - 0x18..0x20: func_list_off (typically 0x58)
/// - 0x20..0x28: func_list_size
/// - 0x48..0x50: bitcode_off
/// - 0x50..0x58: bitcode_size
fn read_apple_mtlb(bytes: &[u8]) -> Option<Vec<MetalFunc>> {
    let fl_off = u64::from_le_bytes(bytes[0x18..0x20].try_into().ok()?) as usize;
    let fl_sz = u64::from_le_bytes(bytes[0x20..0x28].try_into().ok()?) as usize;
    let bc_off = u64::from_le_bytes(bytes[0x48..0x50].try_into().ok()?) as usize;
    let bc_sz = u64::from_le_bytes(bytes[0x50..0x58].try_into().ok()?) as usize;
    if fl_off < 0x58 || fl_off + 4 > bytes.len() || bc_off + bc_sz > bytes.len() || fl_sz == 0 {
        return None;
    }
    let count = u32::from_le_bytes(bytes[fl_off..fl_off + 4].try_into().ok()?) as usize;
    if count == 0 || count > 65536 {
        return None;
    }
    let mut pos = fl_off + 4;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        if pos + 4 > bytes.len() {
            break;
        }
        let entry_sz = u32::from_le_bytes(bytes[pos..pos + 4].try_into().ok()?) as usize;
        if entry_sz < 8 || pos + entry_sz > bytes.len() {
            break;
        }
        let end = pos + entry_sz;
        let mut p = pos + 4;
        let mut name = String::new();
        let mut kind = 2u8;
        let mut bc_rel_off = 0usize;
        let mut mdsz = 0usize;
        while p + 4 <= end {
            let tag = &bytes[p..p + 4];
            p += 4;
            if tag == b"ENDT" {
                break;
            }
            if p + 2 > end {
                break;
            }
            let tsz = u16::from_le_bytes(bytes[p..p + 2].try_into().ok()?) as usize;
            p += 2;
            if p + tsz > end {
                break;
            }
            let val = &bytes[p..p + tsz];
            p += tsz;
            match tag {
                b"NAME" => {
                    let trimmed = val.iter().position(|&b| b == 0).unwrap_or(val.len());
                    name = String::from_utf8_lossy(&val[..trimmed]).into_owned();
                }
                b"TYPE" if !val.is_empty() => kind = val[0],
                b"OFFT" if val.len() >= 24 => {
                    bc_rel_off = u64::from_le_bytes(val[16..24].try_into().ok()?) as usize;
                }
                b"MDSZ" if val.len() >= 8 => {
                    mdsz = u64::from_le_bytes(val[0..8].try_into().ok()?) as usize;
                }
                _ => {}
            }
        }
        let start = bc_off.saturating_add(bc_rel_off);
        let slice_end = if mdsz > 0 { start.saturating_add(mdsz).min(bytes.len()) } else { bc_off + bc_sz };
        if start < slice_end && !name.is_empty() {
            out.push(MetalFunc {
                name,
                kind,
                local: [1, 1, 1],
                bitcode: bytes[start..slice_end].to_vec(),
            });
        }
        pos = end;
    }
    Some(out)
}

pub fn write_metallib(funcs: &[MetalFunc]) -> Vec<u8> {
    let header = 80usize;
    let mut names = Vec::new();
    for f in funcs {
        names.extend(f.name.as_bytes());
        names.push(0);
    }
    let names_off = header;
    let dir_off = names_off + names.len();
    let code_off = (dir_off + funcs.len() * 32 + 7) & !7;
    let mut code = Vec::new();
    let mut recs = Vec::new();
    let mut name_at = names_off;
    for f in funcs {
        let c_off = code_off + code.len();
        code.extend_from_slice(&f.bitcode);
        while code.len() % 4 != 0 {
            code.push(0);
        }
        let mut rec = [0u8; 32];
        rec[0..4].copy_from_slice(&(name_at as u32).to_le_bytes());
        rec[4..8].copy_from_slice(&(f.name.len() as u32).to_le_bytes());
        rec[8..12].copy_from_slice(&(c_off as u32).to_le_bytes());
        rec[12..16].copy_from_slice(&(f.bitcode.len() as u32).to_le_bytes());
        rec[16] = f.kind;
        rec[17] = 1;
        rec[20..24].copy_from_slice(&f.local[0].to_le_bytes());
        rec[24..28].copy_from_slice(&f.local[1].to_le_bytes());
        rec[28..32].copy_from_slice(&f.local[2].to_le_bytes());
        recs.extend_from_slice(&rec);
        name_at += f.name.len() + 1;
    }
    let mut out = vec![0u8; code_off];
    out[0..4].copy_from_slice(b"MTLB");
    out[4..6].copy_from_slice(&1u16.to_le_bytes());
    out[6..8].copy_from_slice(&2u16.to_le_bytes());
    out[12..14].copy_from_slice(&1u16.to_le_bytes());
    out[14..16].copy_from_slice(&(funcs.len() as u16).to_le_bytes());
    out[16..24].copy_from_slice(&(dir_off as u64).to_le_bytes());
    out[24..32].copy_from_slice(&(recs.len() as u64).to_le_bytes());
    out[32..40].copy_from_slice(&(names_off as u64).to_le_bytes());
    out[40..48].copy_from_slice(&(names.len() as u64).to_le_bytes());
    out[64..72].copy_from_slice(&(code_off as u64).to_le_bytes());
    out[72..80].copy_from_slice(&(code.len() as u64).to_le_bytes());
    out[names_off..names_off + names.len()].copy_from_slice(&names);
    out[dir_off..dir_off + recs.len()].copy_from_slice(&recs);
    out.extend(code);
    out
}

/// Translate `func` into a full `CompiledFunc` (with on-disk SPIR-V cache).
pub fn translate_to_compiled(func: &MetalFunc) -> Result<CompiledFunc, String> {
    if let Ok(m) = bitcode::parse_bitcode(&func.bitcode) {
        if !m.types.is_empty() && !m.functions.is_empty() {
            let mut key = Vec::with_capacity(func.bitcode.len() + func.name.len() + 16);
            key.extend_from_slice(b"air-v3\0");
            key.extend_from_slice(func.name.as_bytes());
            key.push(func.kind);
            key.extend_from_slice(&func.bitcode);
            let sum = sha256(&key);
            let path = cache_path(&sum);
            let mut cf = lower::lower_module(&m, &func.name, func.kind, func.local)?;
            if let Some(cached) = read_spv_file(&path) {
                cf.spirv = cached;
            } else {
                write_spv_file(&path, &cf.spirv);
            }
            return Ok(cf);
        }
    }
    // Legacy minimal untyped bitcode path (`encode_add_kernel`).
    let spirv = translate_cached(func)?;
    Ok(CompiledFunc {
        name: func.name.clone(),
        stage: match func.kind { 0 => Stage::Vertex, 1 => Stage::Fragment, _ => Stage::Compute },
        spirv,
        local_size: func.local,
        bindless: false,
        vertex_attrs: Vec::new(),
        func_consts: Vec::new(),
        buffers_used: vec![0, 1, 2],
        textures_used: Vec::new(),
        samplers_used: Vec::new(),
    })
}

pub fn translate(func: &MetalFunc) -> Result<Vec<u32>, String> {
    if let Ok(m) = bitcode::parse_bitcode(&func.bitcode) {
        if !m.types.is_empty() && !m.functions.is_empty() {
            return Ok(lower::lower_module(&m, &func.name, func.kind, func.local)?.spirv);
        }
    }
    // Minimal untyped bitcode path (compatible with `vk::Gpu::dispatch` test).
    translate_legacy_add(func)
}

pub fn translate_cached(func: &MetalFunc) -> Result<Vec<u32>, String> {
    let mut key = Vec::with_capacity(func.bitcode.len() + 16);
    key.extend_from_slice(b"air-v2\0");
    key.extend_from_slice(&func.bitcode);
    let sum = sha256(&key);
    let path = cache_path(&sum);
    if let Some(cached) = read_spv_file(&path) {
        return Ok(cached);
    }
    let spirv = translate(func)?;
    write_spv_file(&path, &spirv);
    Ok(spirv)
}

fn read_spv_file(path: &std::path::Path) -> Option<Vec<u32>> {
    let bytes = std::fs::read(path).ok()?;
    if bytes.len() >= 20 && bytes.len() % 4 == 0 && bytes[0..4] == 0x0723_0203u32.to_le_bytes() {
        Some(bytes.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect())
    } else {
        None
    }
}

fn write_spv_file(path: &std::path::Path, spirv: &[u32]) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let bytes: Vec<u8> = spirv.iter().flat_map(|w| w.to_le_bytes()).collect();
    let _ = std::fs::write(path, bytes);
}

pub fn cache_path(sum: &[u8; 32]) -> std::path::PathBuf {
    let hex: String = sum.iter().map(|b| format!("{b:02x}")).collect();
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
    std::path::PathBuf::from(home).join(".cache/obuntu-mac/shaders").join(format!("{hex}.spv"))
}

fn sha256(data: &[u8]) -> [u8; 32] {
    #[link(name = "crypto")]
    extern "C" {
        fn SHA256(d: *const u8, n: usize, md: *mut u8) -> *mut u8;
    }
    let mut o = [0u8; 32];
    unsafe { SHA256(data.as_ptr(), data.len(), o.as_mut_ptr()) };
    o
}

// ---- Legacy synthetic add kernel encoder & decoder (for existing unit test compatibility) ----

const FN_BINOP: u32 = 2;
const FN_RET: u32 = 10;
const FN_LOAD: u32 = 20;
const FN_STORE: u32 = 24;
const FN_GEP: u32 = 30;
const FN_CALL: u32 = 34;
const AIR_THREAD: u32 = 0xA17;

pub fn encode_add_kernel() -> Vec<u8> {
    let mut w = Bits::new();
    w.prefix.extend_from_slice(&[b'B', b'C', 0xC0, 0xDE]);
    w.enter(8, |w| {
        w.record(1, &[1]);
        w.enter(12, |w| {
            w.record(FN_CALL, &[AIR_THREAD, 0]);
            w.record(FN_GEP, &[4, 1]);
            w.record(FN_GEP, &[4, 2]);
            w.record(FN_GEP, &[4, 3]);
            w.record(FN_LOAD, &[3]);
            w.record(FN_LOAD, &[3]);
            w.record(FN_BINOP, &[2, 1, 0]);
            w.record(FN_STORE, &[1, 4]);
            w.record(FN_RET, &[]);
        });
    });
    w.finish()
}

fn translate_legacy_add(func: &MetalFunc) -> Result<Vec<u32>, String> {
    if func.bitcode.len() < 4 || &func.bitcode[0..4] != b"BC\xc0\xde" {
        return Err("not llvm bitcode".into());
    }
    let mut r = LegReader::new(&func.bitcode[4..]);
    let mut found = None;
    leg_consume(&mut r, 2, &mut found)?;
    let recs = found.ok_or("no function block")?;
    for n in 1..8u32 {
        if let Ok(ir) = leg_decode(&recs, n) {
            return leg_emit(&ir, func.local);
        }
    }
    Err("could not decode legacy AIR function".into())
}

enum LegInst { Thread, Add(u32, u32), Load(u32), Store(u32, u32), Gep(u32, u32), Ret }
struct LegIr { n_args: u32, inst: Vec<LegInst> }

fn leg_decode(records: &[(u32, Vec<u32>)], n_args: u32) -> Result<LegIr, String> {
    let mut next = n_args;
    let mut inst = Vec::new();
    for (code, ops) in records {
        let rel = |enc: u32| next.checked_sub(enc).ok_or_else(|| format!("rel {enc} at {next}"));
        match *code {
            FN_CALL if ops.first().copied() == Some(AIR_THREAD) => { inst.push(LegInst::Thread); next += 1; }
            FN_BINOP if ops.len() >= 3 && ops[2] == 0 => { inst.push(LegInst::Add(rel(ops[0])?, rel(ops[1])?)); next += 1; }
            FN_LOAD if !ops.is_empty() => { inst.push(LegInst::Load(rel(ops[0])?)); next += 1; }
            FN_STORE if ops.len() >= 2 => { inst.push(LegInst::Store(rel(ops[0])?, rel(ops[1])?)); }
            FN_GEP if ops.len() >= 2 => { inst.push(LegInst::Gep(rel(ops[0])?, rel(ops[1])?)); next += 1; }
            FN_RET => inst.push(LegInst::Ret),
            other => return Err(format!("unsupported legacy record {other}")),
        }
    }
    if inst.is_empty() { return Err("empty".into()); }
    Ok(LegIr { n_args, inst })
}

struct LegReader { words: Vec<u32>, idx: usize, bits: u32, n: u32 }
impl LegReader {
    fn new(bytes: &[u8]) -> Self {
        let words = bytes.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
        Self { words, idx: 0, bits: 0, n: 0 }
    }
    fn bit(&mut self) -> Result<u32, String> {
        if self.n == 0 {
            if self.idx >= self.words.len() { return Err("eof".into()); }
            self.bits = self.words[self.idx]; self.idx += 1; self.n = 32;
        }
        let b = self.bits & 1; self.bits >>= 1; self.n -= 1; Ok(b)
    }
    fn take(&mut self, n: u32) -> Result<u32, String> {
        let mut v = 0; for i in 0..n { v |= self.bit()? << i; } Ok(v)
    }
    fn vbr(&mut self, w: u32) -> Result<u32, String> {
        let chunk = w - 1; let mut v = 0; let mut sh = 0;
        loop { let c = self.take(w)?; v |= (c & ((1 << chunk) - 1)) << sh; if c & (1 << chunk) == 0 { return Ok(v); } sh += chunk; }
    }
    fn align(&mut self) { self.n = 0; }
    fn word(&mut self) -> Result<u32, String> { self.align(); let w = *self.words.get(self.idx).ok_or("eof")?; self.idx += 1; Ok(w) }
}

fn leg_consume(r: &mut LegReader, w: u32, found: &mut Option<Vec<(u32, Vec<u32>)>>) -> Result<(), String> {
    while r.idx < r.words.len() || r.n > 0 {
        let Ok(ab) = r.take(w) else { break };
        if ab == 0 { r.align(); break; }
        else if ab == 1 {
            let id = r.vbr(6)?; let nw = r.vbr(4)?.max(2); r.align(); let len = r.word()? as usize;
            let end = (r.idx + len).min(r.words.len());
            let mut ch = LegReader { words: r.words[r.idx..end].to_vec(), idx: 0, bits: 0, n: 0 };
            r.idx = end; r.n = 0;
            if id == 12 {
                let mut recs = Vec::new();
                while ch.idx < ch.words.len() || ch.n > 0 {
                    let Ok(a2) = ch.take(nw) else { break };
                    if a2 == 0 { ch.align(); break; }
                    if a2 == 3 {
                        let code = ch.vbr(6)?; let n = ch.vbr(6)? as usize;
                        let mut ops = Vec::with_capacity(n);
                        for _ in 0..n { ops.push(ch.vbr(6)?); }
                        recs.push((code, ops));
                    }
                }
                *found = Some(recs);
            } else {
                leg_consume(&mut ch, nw, found)?;
            }
        } else if ab == 3 {
            let _ = r.vbr(6)?; let n = r.vbr(6)? as usize;
            for _ in 0..n { let _ = r.vbr(6)?; }
        }
    }
    Ok(())
}

fn leg_emit(ir: &LegIr, local: [u32; 3]) -> Result<Vec<u32>, String> {
    use super::spirv::*;
    let mut m = Mod::new();
    m.cap(1); m.memory_model();
    let void_t = m.ty(OP_TYPE_VOID, &[]);
    let u32t = m.ty(OP_TYPE_INT, &[32, 0]);
    let v3 = m.ty(OP_TYPE_VECTOR, &[u32t, 3]);
    let ptr_in_v3 = m.ty(OP_TYPE_POINTER, &[1, v3]);
    let ptr_in_u = m.ty(OP_TYPE_POINTER, &[1, u32t]);
    let fn_void = m.ty(OP_TYPE_FUNCTION, &[void_t]);
    let u0 = m.cnst(u32t, &[0]);
    let gid = m.global(ptr_in_v3, 1); m.decorate(gid, 11, &[28]);
    let mut bufs = Vec::new();
    for i in 0..ir.n_args {
        let arr = m.ty(OP_TYPE_RUNTIME_ARRAY, &[u32t]); m.decorate(arr, 6, &[4]);
        let st = m.ty(OP_TYPE_STRUCT, &[arr]); m.member(st, 0, 35, &[0]); m.decorate(st, 3, &[]);
        let ptr_st = m.ty(OP_TYPE_POINTER, &[2, st]);
        let ptr_u = m.ty(OP_TYPE_POINTER, &[2, u32t]);
        let var = m.global(ptr_st, 2); m.decorate(var, 34, &[0]); m.decorate(var, 33, &[i]);
        bufs.push((var, ptr_u));
    }
    let main = m.id();
    m.entry(5, main, "main", &[gid]);
    m.local_size(main, local[0].max(1), local[1].max(1), local[2].max(1));
    m.begin_fn(main, void_t, fn_void);
    let entry = m.id(); m.label(entry);
    #[derive(Clone, Copy)] enum V { Ptr(u32), Int(u32) }
    let mut vals: Vec<V> = (0..ir.n_args).map(V::Ptr).collect();
    for inst in &ir.inst {
        match *inst {
            LegInst::Thread => { let p = m.f(OP_ACCESS_CHAIN, Some(ptr_in_u), &[gid, u0]); vals.push(V::Int(m.f(OP_LOAD, Some(u32t), &[p]))); }
            LegInst::Add(l, r) => { let (V::Int(a), V::Int(b)) = (vals[l as usize], vals[r as usize]) else { return Err("add".into()) }; vals.push(V::Int(m.f(OP_IADD, Some(u32t), &[a, b]))); }
            LegInst::Gep(p, ix) => { let V::Ptr(b) = vals[p as usize] else { return Err("gep".into()) }; let V::Int(idx) = vals[ix as usize] else { return Err("gep".into()) }; let (v, pu) = bufs[b as usize]; vals.push(V::Int(m.f(OP_ACCESS_CHAIN, Some(pu), &[v, u0, idx]))); }
            LegInst::Load(p) => { let V::Int(ptr) = vals[p as usize] else { return Err("load".into()) }; vals.push(V::Int(m.f(OP_LOAD, Some(u32t), &[ptr]))); }
            LegInst::Store(v, p) => { let V::Int(val) = vals[v as usize] else { return Err("store".into()) }; let V::Int(ptr) = vals[p as usize] else { return Err("store".into()) }; m.fvoid(OP_STORE, &[ptr, val]); }
            LegInst::Ret => {}
        }
    }
    m.fvoid(OP_RETURN, &[]); m.fvoid(OP_FUNCTION_END, &[]);
    Ok(m.finish())
}

/// Bitstream writer (used by legacy `encode_add_kernel` and AIR tests).
pub struct Bits {
    pub prefix: Vec<u8>,
    pub data: Vec<u32>,
    cur: u32,
    n: u32,
    abbrev: u32,
}
impl Bits {
    pub fn new() -> Self { Self { prefix: Vec::new(), data: Vec::new(), cur: 0, n: 0, abbrev: 2 } }
    pub fn bits(&mut self, mut val: u32, mut n: u32) {
        while n > 0 {
            let room = 32 - self.n;
            let take = n.min(room);
            let mask = if take == 32 { u32::MAX } else { (1u32 << take) - 1 };
            self.cur |= (val & mask) << self.n;
            self.n += take; val >>= take; n -= take;
            if self.n == 32 { self.data.push(self.cur); self.cur = 0; self.n = 0; }
        }
    }
    pub fn vbr(&mut self, mut v: u32, width: u32) {
        let chunk = width - 1; let mask = (1u32 << chunk) - 1;
        loop {
            let c = v & mask; v >>= chunk;
            if v != 0 { self.bits(c | (1 << chunk), width); } else { self.bits(c, width); break; }
        }
    }
    pub fn align(&mut self) { if self.n != 0 { self.data.push(self.cur); self.cur = 0; self.n = 0; } }
    pub fn record(&mut self, code: u32, ops: &[u32]) {
        self.bits(3, self.abbrev);
        self.vbr(code, 6);
        self.vbr(ops.len() as u32, 6);
        for o in ops { self.vbr(*o, 6); }
    }
    pub fn enter(&mut self, id: u32, body: impl FnOnce(&mut Self)) {
        self.bits(1, self.abbrev);
        self.vbr(id, 6);
        self.vbr(2, 4);
        self.align();
        let at = self.data.len(); self.data.push(0);
        let start = self.data.len();
        let saved = self.abbrev; self.abbrev = 2;
        body(self);
        self.bits(0, self.abbrev); self.align();
        self.data[at] = (self.data.len() - start) as u32;
        self.abbrev = saved;
    }
    pub fn enter_vbr8(&mut self, id: u32, body: impl FnOnce(&mut Self)) {
        self.bits(1, self.abbrev);
        self.vbr(id, 8);
        self.vbr(2, 4);
        self.align();
        let at = self.data.len(); self.data.push(0);
        let start = self.data.len();
        let saved = self.abbrev; self.abbrev = 2;
        body(self);
        self.bits(0, self.abbrev); self.align();
        self.data[at] = (self.data.len() - start) as u32;
        self.abbrev = saved;
    }
    pub fn finish(mut self) -> Vec<u8> {
        self.align();
        let mut out = std::mem::take(&mut self.prefix);
        for w in &self.data { out.extend_from_slice(&w.to_le_bytes()); }
        out
    }
}
