//! Full LLVM Bitcode & Apple AIR bitstream reader (zero external crates).
//!
//! Supports:
//! - LLVM Bitcode Wrapper (`0x0B17C0DE`) and raw `BC\xc0\xde` streams
//! - `VBR(8)` block IDs, `BLOCKINFO` global abbreviations, all `DEFINE_ABBREV`
//!   encodings (Literal, Fixed, VBR, Array, Char6, Blob)
//! - `TYPE_BLOCK_ID_NEW` (17), `CONSTANTS_BLOCK` (11), `METADATA_BLOCK` (15,
//!   including `METADATA_STRINGS` 6-bit VBR length tables), `STRTAB_BLOCK` (23),
//!   `VALUE_SYMTAB_BLOCK` (14), `MODULE_BLOCK` (8), `FUNCTION_BLOCK` (12).

#![allow(dead_code)]

use std::collections::HashMap;

// ---- IR representation ----

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LlvmTy {
    Void,
    Half,
    Float,
    Double,
    Label,
    Metadata,
    Opaque(String),
    Int(u32),
    Ptr { elem: Option<Box<LlvmTy>>, addrspace: u32 },
    Array(Box<LlvmTy>, u32),
    Vec(Box<LlvmTy>, u32),
    Struct { name: String, elems: Vec<LlvmTy>, packed: bool },
    Func { ret: Box<LlvmTy>, params: Vec<LlvmTy>, vararg: bool },
}

#[derive(Clone, Debug)]
pub enum LlvmConst {
    Null(usize),
    Undef(usize),
    Int(usize, i64),
    Float(usize, u64), // raw bits (f16/f32/f64 depending on ty)
    Aggregate(usize, Vec<usize>), // global value ids
    Data(usize, Vec<u64>),
    Bitcast(usize, usize),
    Gep(usize, Vec<usize>),
}

#[derive(Clone, Debug)]
pub enum ModValue {
    Global { name: String, ty: usize, addrspace: u32, is_const: bool, init: usize },
    Func { name: String, ty: usize, is_proto: bool },
    Const(LlvmConst),
}

#[derive(Clone, Debug)]
pub enum MdItem {
    Str(String),
    Value(usize, usize), // (ty_id, val_id)
    Node(Vec<Option<usize>>), // 0-based indices into `metadata`
    Other,
}

#[derive(Clone, Debug)]
pub enum AirInst {
    BinOp { res: usize, ty: usize, op: u32, lhs: usize, rhs: usize, flags: u32 },
    UnOp { res: usize, ty: usize, op: u32, val: usize },
    Cast { res: usize, op: u32, val: usize, dst_ty: usize },
    Cmp { res: usize, ty: usize, lhs: usize, rhs: usize, pred: u32 },
    Select { res: usize, ty: usize, cond: usize, t: usize, f: usize },
    ExtractElt { res: usize, ty: usize, vec: usize, idx: usize },
    InsertElt { res: usize, ty: usize, vec: usize, elt: usize, idx: usize },
    ShuffleVec { res: usize, ty: usize, v1: usize, v2: usize, mask: usize },
    ExtractVal { res: usize, ty: usize, agg: usize, indices: Vec<u32> },
    InsertVal { res: usize, ty: usize, agg: usize, elt: usize, indices: Vec<u32> },
    Alloca { res: usize, elem_ty: usize, ptr_ty: usize },
    Load { res: usize, ty: usize, ptr: usize },
    Store { ptr: usize, val: usize },
    Gep { res: usize, elem_ty: usize, ptr: usize, indices: Vec<usize>, inbounds: bool },
    Phi { res: usize, ty: usize, incoming: Vec<(usize, usize)> }, // (val_id, bb_idx)
    Call { res: Option<usize>, ret_ty: usize, callee: usize, args: Vec<usize> },
    AtomicRmw { res: usize, ty: usize, ptr: usize, val: usize, op: u32 },
    CmpXchg { res: usize, ty: usize, ptr: usize, cmp: usize, new_val: usize },
    Br { target: usize },
    CondBr { cond: usize, t: usize, f: usize },
    Switch { cond: usize, default_bb: usize, cases: Vec<(i64, usize)> },
    Ret { val: Option<usize> },
    Unreachable,
}

#[derive(Clone, Debug)]
pub struct AirBlock {
    pub insts: Vec<AirInst>,
}

#[derive(Clone, Debug)]
pub struct AirFunction {
    pub name: String,
    pub fn_val_id: usize,
    pub fn_ty_id: usize,
    pub ret_ty_id: usize,
    pub param_ty_ids: Vec<usize>,
    pub param_val_start: usize,
    pub local_consts: Vec<(usize, LlvmConst)>,
    pub val_types: HashMap<usize, usize>,
    pub blocks: Vec<AirBlock>,
}

#[derive(Clone, Debug)]
pub struct AirModule {
    pub version: u32,
    pub types: Vec<LlvmTy>,
    pub values: Vec<ModValue>,
    pub functions: Vec<AirFunction>,
    pub metadata: Vec<MdItem>,
    pub named_md: HashMap<String, Vec<usize>>,
    pub strtab: Vec<u8>,
}

impl AirModule {
    pub fn value_type(&self, val_id: usize, func: &AirFunction) -> Option<usize> {
        if let Some(&t) = func.val_types.get(&val_id) {
            return Some(t);
        }
        match self.values.get(val_id)? {
            ModValue::Global { ty, .. } => Some(*ty),
            ModValue::Func { ty, .. } => Some(*ty),
            ModValue::Const(c) => Some(c.ty_id()),
        }
    }

    pub fn resolve_md_str(&self, idx: usize) -> Option<&str> {
        match self.metadata.get(idx)? {
            MdItem::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn resolve_md_u64(&self, idx: usize) -> Option<u64> {
        match self.metadata.get(idx)? {
            MdItem::Value(_, vid) => match self.values.get(*vid)? {
                ModValue::Const(LlvmConst::Int(_, v)) => Some(*v as u64),
                ModValue::Const(LlvmConst::Null(_)) => Some(0),
                _ => None,
            },
            _ => None,
        }
    }
}

impl LlvmConst {
    pub fn ty_id(&self) -> usize {
        match self {
            LlvmConst::Null(t)
            | LlvmConst::Undef(t)
            | LlvmConst::Int(t, _)
            | LlvmConst::Float(t, _)
            | LlvmConst::Aggregate(t, _)
            | LlvmConst::Data(t, _)
            | LlvmConst::Bitcast(t, _)
            | LlvmConst::Gep(t, _) => *t,
        }
    }
}

// ---- Low-level Bitstream Reader ----

#[derive(Clone, Debug)]
enum AbbrevOp {
    Lit(u64),
    Fixed(u32),
    Vbr(u32),
    Array,
    Char6,
    Blob,
}

#[derive(Clone, Debug)]
enum RecVal {
    Int(u64),
    Arr(Vec<u64>),
    Blob(Vec<u8>),
}

impl RecVal {
    fn as_u64(&self) -> u64 {
        match self {
            RecVal::Int(v) => *v,
            _ => 0,
        }
    }
}

struct BitReader<'a> {
    words: &'a [u32],
    idx: usize,
    cur: u32,
    nb: u32,
}

impl<'a> BitReader<'a> {
    fn new(words: &'a [u32]) -> Self {
        Self { words, idx: 0, cur: 0, nb: 0 }
    }
    fn at_end(&self) -> bool {
        self.idx >= self.words.len() && self.nb == 0
    }
    fn read(&mut self, mut n: u32) -> Result<u64, String> {
        let mut out = 0u64;
        let mut shift = 0u32;
        while n > 0 {
            if self.nb == 0 {
                if self.idx >= self.words.len() {
                    return Err("truncated LLVM bitstream".into());
                }
                self.cur = self.words[self.idx];
                self.idx += 1;
                self.nb = 32;
            }
            let take = n.min(self.nb);
            let mask = if take == 32 { u32::MAX } else { (1u32 << take) - 1 };
            out |= ((self.cur & mask) as u64) << shift;
            self.cur = if take == 32 { 0 } else { self.cur >> take };
            self.nb -= take;
            shift += take;
            n -= take;
        }
        Ok(out)
    }
    fn vbr(&mut self, w: u32) -> Result<u64, String> {
        if w <= 1 {
            return Err("invalid vbr width".into());
        }
        let chunk = w - 1;
        let mask = (1u64 << chunk) - 1;
        let cont = 1u64 << chunk;
        let mut val = 0u64;
        let mut shift = 0u32;
        loop {
            let c = self.read(w)?;
            if shift < 64 {
                val |= (c & mask).wrapping_shl(shift);
            }
            if c & cont == 0 {
                return Ok(val);
            }
            shift += chunk;
            if shift > 70 {
                return Err("vbr overflow".into());
            }
        }
    }
    fn align32(&mut self) {
        self.nb = 0;
        self.cur = 0;
    }
    fn word(&mut self) -> Result<u32, String> {
        self.align32();
        if self.idx >= self.words.len() {
            return Err("unexpected end reading block size".into());
        }
        let w = self.words[self.idx];
        self.idx += 1;
        Ok(w)
    }
}

fn decode_char6(v: u64) -> u8 {
    match v {
        0..=25 => b'a' + v as u8,
        26..=51 => b'A' + (v - 26) as u8,
        52..=61 => b'0' + (v - 52) as u8,
        62 => b'.',
        _ => b'_',
    }
}

pub fn decode_svbr(v: u64) -> i64 {
    if v & 1 == 0 {
        (v >> 1) as i64
    } else if v == 1 {
        i64::MIN
    } else {
        -((v >> 1) as i64)
    }
}

/// Raw parsed block tree so we can read `STRTAB_BLOCK` (which appears AFTER
/// `MODULE_BLOCK` in the bitstream!) before resolving function/global names.
#[derive(Debug)]
struct RawRecord {
    code: u32,
    vals: Vec<RecVal>,
}

#[derive(Debug)]
struct RawBlock {
    id: u32,
    records: Vec<RawRecord>,
    subblocks: Vec<RawBlock>,
}

impl RawRecord {
    fn ints(&self) -> Vec<u64> {
        let mut out = Vec::new();
        for v in &self.vals {
            match v {
                RecVal::Int(x) => out.push(*x),
                RecVal::Arr(xs) => out.extend_from_slice(xs),
                RecVal::Blob(_) => {}
            }
        }
        out
    }
    fn bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for v in &self.vals {
            match v {
                RecVal::Int(x) => out.push(*x as u8),
                RecVal::Arr(xs) => out.extend(xs.iter().map(|x| *x as u8)),
                RecVal::Blob(b) => out.extend_from_slice(b),
            }
        }
        out
    }
    fn blob(&self) -> Option<&[u8]> {
        for v in &self.vals {
            if let RecVal::Blob(b) = v {
                return Some(b.as_slice());
            }
        }
        None
    }
}

fn parse_stream_blocks(
    r: &mut BitReader,
    width: u32,
    block_id: u32,
    blockinfo: &mut HashMap<u32, Vec<Vec<AbbrevOp>>>,
) -> Result<RawBlock, String> {
    let mut abbrevs: Vec<Vec<AbbrevOp>> = blockinfo.get(&block_id).cloned().unwrap_or_default();
    let mut cur_bi: Option<u32> = None;
    let mut records = Vec::new();
    let mut subblocks = Vec::new();

    while !r.at_end() {
        let ab = match r.read(width) {
            Ok(v) => v as u32,
            Err(_) => break,
        };
        match ab {
            0 => {
                r.align32();
                break;
            }
            1 => {
                let sub_id = r.vbr(8)? as u32;
                let nw = (r.vbr(4)? as u32).max(2);
                r.align32();
                let len = r.word()? as usize;
                let end = r.idx.checked_add(len).ok_or("block length overflow")?;
                if end > r.words.len() {
                    return Err(format!("block {sub_id} overruns bitstream ({end} > {})", r.words.len()));
                }
                let mut sub_r = BitReader::new(&r.words[r.idx..end]);
                r.idx = end;
                r.nb = 0;
                let sb = parse_stream_blocks(&mut sub_r, nw, sub_id, blockinfo)?;
                if sub_id != 0 {
                    subblocks.push(sb);
                }
            }
            2 => {
                let nops = r.vbr(5)? as usize;
                let mut ops = Vec::with_capacity(nops);
                for _ in 0..nops {
                    if r.read(1)? == 1 {
                        ops.push(AbbrevOp::Lit(r.vbr(8)?));
                    } else {
                        let enc = r.read(3)? as u32;
                        match enc {
                            1 => ops.push(AbbrevOp::Fixed(r.vbr(5)? as u32)),
                            2 => ops.push(AbbrevOp::Vbr(r.vbr(5)? as u32)),
                            3 => ops.push(AbbrevOp::Array),
                            4 => ops.push(AbbrevOp::Char6),
                            5 => ops.push(AbbrevOp::Blob),
                            _ => return Err(format!("unknown abbrev encoding {enc}")),
                        }
                    }
                }
                if block_id == 0 {
                    if let Some(bi) = cur_bi {
                        blockinfo.entry(bi).or_default().push(ops);
                    }
                } else {
                    abbrevs.push(ops);
                }
            }
            3 => {
                let code = r.vbr(6)? as u32;
                let n = r.vbr(6)? as usize;
                let mut vals = Vec::with_capacity(n);
                for _ in 0..n {
                    vals.push(RecVal::Int(r.vbr(6)?));
                }
                if block_id == 0 && code == 1 {
                    cur_bi = vals.first().map(|v| v.as_u64() as u32);
                } else {
                    records.push(RawRecord { code, vals });
                }
            }
            other => {
                let idx = (other - 4) as usize;
                let ops = abbrevs
                    .get(idx)
                    .ok_or_else(|| format!("block {block_id}: unknown abbrev {other} (have {})", abbrevs.len()))?
                    .clone();
                let mut raw: Vec<RecVal> = Vec::new();
                let mut i = 0;
                while i < ops.len() {
                    match ops[i] {
                        AbbrevOp::Lit(v) => raw.push(RecVal::Int(v)),
                        AbbrevOp::Fixed(w) => raw.push(RecVal::Int(r.read(w)?)),
                        AbbrevOp::Vbr(w) => raw.push(RecVal::Int(r.vbr(w)?)),
                        AbbrevOp::Char6 => raw.push(RecVal::Int(decode_char6(r.read(6)?) as u64)),
                        AbbrevOp::Array => {
                            let cnt = r.vbr(6)? as usize;
                            i += 1;
                            let elem_op = ops.get(i).ok_or("array abbrev missing element op")?;
                            let mut arr = Vec::with_capacity(cnt);
                            for _ in 0..cnt {
                                let v = match *elem_op {
                                    AbbrevOp::Lit(x) => x,
                                    AbbrevOp::Fixed(w) => r.read(w)?,
                                    AbbrevOp::Vbr(w) => r.vbr(w)?,
                                    AbbrevOp::Char6 => decode_char6(r.read(6)?) as u64,
                                    _ => 0,
                                };
                                arr.push(v);
                            }
                            raw.push(RecVal::Arr(arr));
                        }
                        AbbrevOp::Blob => {
                            let cnt = r.vbr(6)? as usize;
                            r.align32();
                            let nwords = (cnt + 3) / 4;
                            if r.idx + nwords > r.words.len() {
                                return Err("blob overruns block".into());
                            }
                            let mut b = Vec::with_capacity(cnt);
                            for w in &r.words[r.idx..r.idx + nwords] {
                                b.extend_from_slice(&w.to_le_bytes());
                            }
                            b.truncate(cnt);
                            r.idx += nwords;
                            raw.push(RecVal::Blob(b));
                        }
                    }
                    i += 1;
                }
                if !raw.is_empty() {
                    let code = raw[0].as_u64() as u32;
                    let vals = raw[1..].to_vec();
                    if block_id == 0 && code == 1 {
                        cur_bi = vals.first().map(|v| v.as_u64() as u32);
                    } else {
                        records.push(RawRecord { code, vals });
                    }
                }
            }
        }
    }
    Ok(RawBlock { id: block_id, records, subblocks })
}

// ---- High-level LLVM Module Decoder ----

pub fn parse_bitcode(raw_bytes: &[u8]) -> Result<AirModule, String> {
    let bc = unwrap_bitcode(raw_bytes)?;
    if bc.len() < 8 || &bc[0..4] != b"BC\xc0\xde" {
        return Err("not an LLVM bitcode stream".into());
    }
    let body = &bc[4..];
    let words: Vec<u32> = body
        .chunks_exact(4)
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect();
    let mut r = BitReader::new(&words);
    let mut blockinfo = HashMap::new();
    let root = parse_stream_blocks(&mut r, 2, u32::MAX, &mut blockinfo)?;

    // Grab STRTAB_BLOCK (id=23) first so module declarations can slice names immediately.
    let mut strtab = Vec::new();
    for sb in &root.subblocks {
        if sb.id == 23 {
            for rec in &sb.records {
                if let Some(b) = rec.blob() {
                    strtab.extend_from_slice(b);
                }
            }
        }
    }

    let mod_blk = root
        .subblocks
        .iter()
        .find(|b| b.id == 8)
        .ok_or("no MODULE_BLOCK (8) in bitcode")?;

    let mut version = 0u32;
    for rec in &mod_blk.records {
        if rec.code == 1 {
            version = rec.vals.first().map(|v| v.as_u64() as u32).unwrap_or(0);
        }
    }

    // 1. Decode TYPE_BLOCK_ID_NEW (17)
    let mut types: Vec<LlvmTy> = Vec::new();
    if let Some(tb) = mod_blk.subblocks.iter().find(|b| b.id == 17) {
        types = decode_types(tb)?;
    }

    // 2. Decode MODULE_BLOCK globals & functions (preserving exact LLVM value ID order!)
    let mut values: Vec<ModValue> = Vec::new();
    let mut func_defs: Vec<(usize, String, usize)> = Vec::new(); // (val_id, name, fn_ty_id)
    let mut symtab_names: HashMap<usize, String> = HashMap::new();

    // Check VALUE_SYMTAB_BLOCK (14) for pre-strtab (version < 2) names
    if let Some(vst) = mod_blk.subblocks.iter().find(|b| b.id == 14) {
        for rec in &vst.records {
            if rec.code == 1 || rec.code == 4 {
                let ints = rec.ints();
                if ints.len() >= 2 {
                    let vid = ints[0] as usize;
                    let s: String = ints[1..].iter().map(|&c| c as u8 as char).collect();
                    symtab_names.insert(vid, s);
                }
            }
        }
    }

    let slice_str = |off: usize, len: usize| -> String {
        if off + len <= strtab.len() {
            String::from_utf8_lossy(&strtab[off..off + len]).into_owned()
        } else {
            String::new()
        }
    };

    for rec in &mod_blk.records {
        let ints = rec.ints();
        match rec.code {
            // MODULE_CODE_GLOBALVAR = 7
            7 => {
                let (name, base) = if version >= 2 && ints.len() >= 4 {
                    (slice_str(ints[0] as usize, ints[1] as usize), 2)
                } else {
                    (String::new(), 0)
                };
                let raw_ty = ints.get(base).copied().unwrap_or(0) as usize;
                let flags = ints.get(base + 1).copied().unwrap_or(0);
                let is_const = (flags & 1) != 0;
                let explicit_ty = (flags & 2) != 0;
                let addrspace = ((flags >> 2) & 0x3fff_ffff) as u32;
                let init = ints.get(base + 2).copied().unwrap_or(0) as usize;
                let ty = if explicit_ty {
                    // Wrap value type in a pointer type
                    let pt = LlvmTy::Ptr { elem: types.get(raw_ty).cloned().map(Box::new), addrspace };
                    types.push(pt);
                    types.len() - 1
                } else {
                    raw_ty
                };
                values.push(ModValue::Global { name, ty, addrspace, is_const, init });
            }
            // MODULE_CODE_FUNCTION = 8
            8 => {
                let (name, base) = if version >= 2 && ints.len() >= 5 {
                    (slice_str(ints[0] as usize, ints[1] as usize), 2)
                } else {
                    (String::new(), 0)
                };
                let fn_ty = ints.get(base).copied().unwrap_or(0) as usize;
                let is_proto = ints.get(base + 2).copied().unwrap_or(0) != 0;
                let vid = values.len();
                values.push(ModValue::Func { name: name.clone(), ty: fn_ty, is_proto });
                if !is_proto {
                    func_defs.push((vid, name, fn_ty));
                }
            }
            // MODULE_CODE_ALIAS = 9 / 14
            9 | 14 => {
                values.push(ModValue::Const(LlvmConst::Null(0)));
            }
            _ => {}
        }
    }

    // Apply VALUE_SYMTAB names for version < 2 modules
    for (vid, name) in &symtab_names {
        if let Some(v) = values.get_mut(*vid) {
            match v {
                ModValue::Func { name: n, .. } | ModValue::Global { name: n, .. } if n.is_empty() => {
                    *n = name.clone();
                }
                _ => {}
            }
        }
    }
    for (vid, name, _) in &mut func_defs {
        if name.is_empty() {
            if let Some(s) = symtab_names.get(vid) {
                *name = s.clone();
            }
        }
    }

    // 3. Decode module-level CONSTANTS_BLOCK (11)
    for sb in &mod_blk.subblocks {
        if sb.id == 11 {
            let consts = decode_constants(sb, &types, values.len());
            for c in consts {
                values.push(ModValue::Const(c));
            }
        }
    }

    // 4. Decode module-level METADATA_BLOCK (15)
    let mut metadata = Vec::new();
    let mut named_md = HashMap::new();
    for sb in &mod_blk.subblocks {
        if sb.id == 15 {
            decode_metadata(sb, &mut metadata, &mut named_md);
        }
    }

    // 5. Decode each FUNCTION_BLOCK (12), matching `func_defs` in order!
    let mut functions = Vec::new();
    let fn_blocks: Vec<&RawBlock> = mod_blk.subblocks.iter().filter(|b| b.id == 12).collect();
    for (fi, fb) in fn_blocks.iter().enumerate() {
        let (fn_val_id, name, fn_ty_id) = func_defs
            .get(fi)
            .cloned()
            .unwrap_or((0, format!("func_{fi}"), 0));
        let f = decode_function(fb, fn_val_id, name, fn_ty_id, &types, &values)?;
        functions.push(f);
    }

    Ok(AirModule {
        version,
        types,
        values,
        functions,
        metadata,
        named_md,
        strtab,
    })
}

pub fn unwrap_bitcode(raw: &[u8]) -> Result<&[u8], String> {
    if raw.len() >= 20 && raw[0..4] == [0xde, 0xc0, 0x17, 0x0b] {
        let off = u32::from_le_bytes(raw[8..12].try_into().unwrap()) as usize;
        let sz = u32::from_le_bytes(raw[12..16].try_into().unwrap()) as usize;
        if off + sz <= raw.len() {
            return Ok(&raw[off..off + sz]);
        }
        if off < raw.len() {
            return Ok(&raw[off..]);
        }
    }
    Ok(raw)
}

fn decode_types(tb: &RawBlock) -> Result<Vec<LlvmTy>, String> {
    let mut tys: Vec<LlvmTy> = Vec::new();
    let mut pending_name = String::new();
    let get = |tys: &[LlvmTy], i: usize| tys.get(i).cloned().unwrap_or(LlvmTy::Void);
    for rec in &tb.records {
        let ints = rec.ints();
        match rec.code {
            1 => {} // NUMENTRY
            2 => tys.push(LlvmTy::Void),
            3 => tys.push(LlvmTy::Float),
            4 => tys.push(LlvmTy::Double),
            5 => tys.push(LlvmTy::Label),
            6 => {
                let n = std::mem::take(&mut pending_name);
                tys.push(LlvmTy::Opaque(n));
            }
            7 => tys.push(LlvmTy::Int(ints.first().copied().unwrap_or(32) as u32)),
            8 => {
                let elem = get(&tys, ints.first().copied().unwrap_or(0) as usize);
                let addrspace = ints.get(1).copied().unwrap_or(0) as u32;
                tys.push(LlvmTy::Ptr { elem: Some(Box::new(elem)), addrspace });
            }
            9 | 21 => {
                // FUNCTION_OLD (9) / FUNCTION (21): [vararg, ret, params...]
                let vararg = ints.first().copied().unwrap_or(0) != 0;
                let ret = get(&tys, ints.get(1).copied().unwrap_or(0) as usize);
                let params: Vec<LlvmTy> = ints.iter().skip(2).map(|&p| get(&tys, p as usize)).collect();
                tys.push(LlvmTy::Func { ret: Box::new(ret), params, vararg });
            }
            10 => tys.push(LlvmTy::Half),
            11 => {
                let len = ints.first().copied().unwrap_or(1) as u32;
                let elem = get(&tys, ints.get(1).copied().unwrap_or(0) as usize);
                tys.push(LlvmTy::Array(Box::new(elem), len));
            }
            12 => {
                let len = ints.first().copied().unwrap_or(2) as u32;
                let elem = get(&tys, ints.get(1).copied().unwrap_or(0) as usize);
                tys.push(LlvmTy::Vec(Box::new(elem), len));
            }
            16 => tys.push(LlvmTy::Metadata),
            18 => {
                // STRUCT_ANON: [is_packed, field_tys...]
                let packed = ints.first().copied().unwrap_or(0) != 0;
                let elems = ints.iter().skip(1).map(|&f| get(&tys, f as usize)).collect();
                tys.push(LlvmTy::Struct { name: String::new(), elems, packed });
            }
            19 => {
                // STRUCT_NAME
                pending_name = String::from_utf8_lossy(&rec.bytes()).into_owned();
            }
            20 => {
                // STRUCT_NAMED: [is_packed, field_tys...]
                let name = std::mem::take(&mut pending_name);
                let packed = ints.first().copied().unwrap_or(0) != 0;
                let elems = ints.iter().skip(1).map(|&f| get(&tys, f as usize)).collect();
                tys.push(LlvmTy::Struct { name, elems, packed });
            }
            25 => {
                // OPAQUE_POINTER: [addrspace]
                let addrspace = ints.first().copied().unwrap_or(0) as u32;
                tys.push(LlvmTy::Ptr { elem: None, addrspace });
            }
            _ => tys.push(LlvmTy::Void),
        }
    }
    Ok(tys)
}

fn decode_constants(cb: &RawBlock, _types: &[LlvmTy], _base_val: usize) -> Vec<LlvmConst> {
    let mut out = Vec::new();
    let mut cur_ty = 0usize;
    for rec in &cb.records {
        let ints = rec.ints();
        match rec.code {
            1 => {
                // SETTYPE
                cur_ty = ints.first().copied().unwrap_or(0) as usize;
            }
            2 => out.push(LlvmConst::Null(cur_ty)),
            3 | 26 => out.push(LlvmConst::Undef(cur_ty)), // UNDEF / POISON
            4 => {
                let v = decode_svbr(ints.first().copied().unwrap_or(0));
                out.push(LlvmConst::Int(cur_ty, v));
            }
            5 => {
                let v = decode_svbr(ints.first().copied().unwrap_or(0));
                out.push(LlvmConst::Int(cur_ty, v));
            }
            6 => {
                let bits = ints.first().copied().unwrap_or(0);
                out.push(LlvmConst::Float(cur_ty, bits));
            }
            7 => {
                let elems = ints.iter().map(|&x| x as usize).collect();
                out.push(LlvmConst::Aggregate(cur_ty, elems));
            }
            8 | 9 => {
                let bytes: Vec<u64> = rec.bytes().into_iter().map(|b| b as u64).collect();
                out.push(LlvmConst::Data(cur_ty, bytes));
            }
            11 => {
                // CE_CAST: [opcode, opty, opval]
                let opval = ints.get(2).copied().unwrap_or(0) as usize;
                out.push(LlvmConst::Bitcast(cur_ty, opval));
            }
            12 | 20 => {
                // CE_GEP / CE_INBOUNDS_GEP
                let args: Vec<usize> = ints.iter().map(|&x| x as usize).collect();
                out.push(LlvmConst::Gep(cur_ty, args));
            }
            22 => {
                // CST_CODE_DATA: raw element values
                out.push(LlvmConst::Data(cur_ty, ints));
            }
            _ => out.push(LlvmConst::Null(cur_ty)),
        }
    }
    out
}

fn decode_metadata(mb: &RawBlock, meta: &mut Vec<MdItem>, named: &mut HashMap<String, Vec<usize>>) {
    let mut cur_name = String::new();
    for rec in &mb.records {
        let ints = rec.ints();
        match rec.code {
            // METADATA_STRING_OLD = 1
            1 => {
                let s = String::from_utf8_lossy(&rec.bytes()).into_owned();
                meta.push(MdItem::Str(s));
            }
            // METADATA_VALUE = 2: [ty, val]
            2 => {
                let ty = ints.first().copied().unwrap_or(0) as usize;
                let val = ints.get(1).copied().unwrap_or(0) as usize;
                meta.push(MdItem::Value(ty, val));
            }
            // METADATA_NODE = 3 / METADATA_DISTINCT_NODE = 5
            3 | 5 => {
                let ops = ints.iter().map(|&x| if x == 0 { None } else { Some((x - 1) as usize) }).collect();
                meta.push(MdItem::Node(ops));
            }
            // METADATA_NAME = 4
            4 => {
                cur_name = String::from_utf8_lossy(&rec.bytes()).into_owned();
            }
            // METADATA_NAMED_NODE = 10
            10 => {
                let nodes: Vec<usize> = ints.iter().map(|&x| x as usize).collect();
                if !cur_name.is_empty() {
                    named.insert(std::mem::take(&mut cur_name), nodes);
                }
            }
            // METADATA_STRINGS = 35: [num_strings, offset_to_strings, blob]
            35 => {
                let nstr = ints.first().copied().unwrap_or(0) as usize;
                let off_s = ints.get(1).copied().unwrap_or(0) as usize;
                if let Some(blob) = rec.blob() {
                    // Lengths in blob[..off_s] are 6-bit VBR packed into a bit stream.
                    let mut pad = blob[..off_s.min(blob.len())].to_vec();
                    while pad.len() % 4 != 0 {
                        pad.push(0);
                    }
                    let lwords: Vec<u32> = pad
                        .chunks_exact(4)
                        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                        .collect();
                    let mut lr = BitReader::new(&lwords);
                    let mut sp = off_s;
                    for _ in 0..nstr {
                        let len = lr.vbr(6).unwrap_or(0) as usize;
                        if sp + len <= blob.len() {
                            let s = String::from_utf8_lossy(&blob[sp..sp + len]).into_owned();
                            meta.push(MdItem::Str(s));
                        } else {
                            meta.push(MdItem::Str(String::new()));
                        }
                        sp = sp.saturating_add(len);
                    }
                }
            }
            // METADATA_INDEX_OFFSET (38) / METADATA_INDEX (39) -> do not occupy metadata slots!
            38 | 39 | 6 | 7 => {}
            _ => meta.push(MdItem::Other),
        }
    }
}

fn find_ty_id(types: &[LlvmTy], want: &LlvmTy) -> usize {
    types.iter().position(|t| t == want).unwrap_or(0)
}

fn decode_function(
    fb: &RawBlock,
    fn_val_id: usize,
    name: String,
    fn_ty_id: usize,
    types: &[LlvmTy],
    mod_values: &[ModValue],
) -> Result<AirFunction, String> {
    let (ret_ty_id, param_ty_ids) = match types.get(fn_ty_id) {
        Some(LlvmTy::Func { ret, params, .. }) => {
            let rt = find_ty_id(types, ret);
            let pts: Vec<usize> = params.iter().map(|p| find_ty_id(types, p)).collect();
            (rt, pts)
        }
        _ => (0, Vec::new()),
    };

    let param_val_start = mod_values.len();
    let mut val_types: HashMap<usize, usize> = HashMap::new();
    for (i, &pt) in param_ty_ids.iter().enumerate() {
        val_types.insert(param_val_start + i, pt);
    }
    let mut next_val = param_val_start + param_ty_ids.len();

    // Decode function-local CONSTANTS_BLOCK (11)
    let mut local_consts = Vec::new();
    for sb in &fb.subblocks {
        if sb.id == 11 {
            let cs = decode_constants(sb, types, next_val);
            for c in cs {
                val_types.insert(next_val, c.ty_id());
                local_consts.push((next_val, c));
                next_val += 1;
            }
        }
    }

    let mut num_blocks = 1usize;
    let mut blocks: Vec<AirBlock> = Vec::new();
    let mut cur_insts: Vec<AirInst> = Vec::new();

    let ty_of = |vid: usize, vt: &HashMap<usize, usize>| -> usize {
        if let Some(&t) = vt.get(&vid) {
            return t;
        }
        match mod_values.get(vid) {
            Some(ModValue::Global { ty, .. }) => *ty,
            Some(ModValue::Func { ty, .. }) => *ty,
            Some(ModValue::Const(c)) => c.ty_id(),
            None => 0,
        }
    };

    let get_rel = |next: usize, ops: &[u64], pos: &mut usize| -> (usize, Option<usize>) {
        let enc = ops.get(*pos).copied().unwrap_or(0) as usize;
        *pos += 1;
        if enc <= next {
            (next - enc, None)
        } else {
            // Forward reference: next operand is explicit type ID!
            let explicit_ty = ops.get(*pos).copied().unwrap_or(0) as usize;
            *pos += 1;
            (next.wrapping_sub(enc), Some(explicit_ty))
        }
    };

    for rec in &fb.records {
        let ops = rec.ints();
        let mut p = 0usize;
        let finish_bb = |blocks: &mut Vec<AirBlock>, cur: &mut Vec<AirInst>, term: AirInst| {
            cur.push(term);
            blocks.push(AirBlock { insts: std::mem::take(cur) });
        };

        match rec.code {
            // DECLAREBLOCKS = 1
            1 => {
                num_blocks = ops.first().copied().unwrap_or(1).max(1) as usize;
            }
            // INST_BINOP = 2: [lhs, rhs, opcode, (flags)]
            2 => {
                let (lhs, lt) = get_rel(next_val, &ops, &mut p);
                let rhs = next_val.wrapping_sub(ops.get(p).copied().unwrap_or(0) as usize);
                p += 1;
                let opcode = ops.get(p).copied().unwrap_or(0) as u32;
                let flags = ops.get(p + 1).copied().unwrap_or(0) as u32;
                let ty = lt.unwrap_or_else(|| ty_of(lhs, &val_types));
                let res = next_val;
                val_types.insert(res, ty);
                next_val += 1;
                cur_insts.push(AirInst::BinOp { res, ty, op: opcode, lhs, rhs, flags });
            }
            // INST_CAST = 3: [val, dst_ty, opcode]
            3 => {
                let (val, _) = get_rel(next_val, &ops, &mut p);
                let dst_ty = ops.get(p).copied().unwrap_or(0) as usize;
                let opcode = ops.get(p + 1).copied().unwrap_or(0) as u32;
                let res = next_val;
                val_types.insert(res, dst_ty);
                next_val += 1;
                cur_insts.push(AirInst::Cast { res, op: opcode, val, dst_ty });
            }
            // INST_EXTRACTELT = 6: [vec, idx]
            6 => {
                let (vec, vt) = get_rel(next_val, &ops, &mut p);
                let (idx, _) = get_rel(next_val, &ops, &mut p);
                let vty_id = vt.unwrap_or_else(|| ty_of(vec, &val_types));
                let ety = match types.get(vty_id) {
                    Some(LlvmTy::Vec(el, _)) => find_ty_id(types, el),
                    _ => 0,
                };
                let res = next_val;
                val_types.insert(res, ety);
                next_val += 1;
                cur_insts.push(AirInst::ExtractElt { res, ty: ety, vec, idx });
            }
            // INST_INSERTELT = 7: [vec, elt, idx]
            7 => {
                let (vec, vt) = get_rel(next_val, &ops, &mut p);
                let elt = next_val.wrapping_sub(ops.get(p).copied().unwrap_or(0) as usize);
                p += 1;
                let (idx, _) = get_rel(next_val, &ops, &mut p);
                let vty_id = vt.unwrap_or_else(|| ty_of(vec, &val_types));
                let res = next_val;
                val_types.insert(res, vty_id);
                next_val += 1;
                cur_insts.push(AirInst::InsertElt { res, ty: vty_id, vec, elt, idx });
            }
            // INST_SHUFFLEVEC = 8: [v1, v2, mask]
            8 => {
                let (v1, vt) = get_rel(next_val, &ops, &mut p);
                let v2 = next_val.wrapping_sub(ops.get(p).copied().unwrap_or(0) as usize);
                p += 1;
                let (mask, mt) = get_rel(next_val, &ops, &mut p);
                let vty_id = vt.unwrap_or_else(|| ty_of(v1, &val_types));
                let mty_id = mt.unwrap_or_else(|| ty_of(mask, &val_types));
                let res_ty = match (types.get(vty_id), types.get(mty_id)) {
                    (Some(LlvmTy::Vec(el, _)), Some(LlvmTy::Vec(_, mlen))) => {
                        find_ty_id(types, &LlvmTy::Vec(el.clone(), *mlen))
                    }
                    _ => vty_id,
                };
                let res = next_val;
                val_types.insert(res, res_ty);
                next_val += 1;
                cur_insts.push(AirInst::ShuffleVec { res, ty: res_ty, v1, v2, mask });
            }
            // INST_RET = 10: [] or [val]
            10 => {
                let val = if ops.is_empty() {
                    None
                } else {
                    let (v, _) = get_rel(next_val, &ops, &mut p);
                    Some(v)
                };
                finish_bb(&mut blocks, &mut cur_insts, AirInst::Ret { val });
            }
            // INST_BR = 11: [bb] or [t_bb, f_bb, cond]
            11 => {
                if ops.len() == 1 {
                    finish_bb(&mut blocks, &mut cur_insts, AirInst::Br { target: ops[0] as usize });
                } else if ops.len() >= 3 {
                    let t = ops[0] as usize;
                    let f = ops[1] as usize;
                    let cond = next_val.wrapping_sub(ops[2] as usize);
                    finish_bb(&mut blocks, &mut cur_insts, AirInst::CondBr { cond, t, f });
                }
            }
            // INST_SWITCH = 12: [opty, cond, default_bb, (val, bb)...]
            12 => {
                if ops.len() >= 3 {
                    let cond = next_val.wrapping_sub(ops[1] as usize);
                    let default_bb = ops[2] as usize;
                    let mut cases = Vec::new();
                    let mut k = 3;
                    while k + 1 < ops.len() {
                        let cv_id = ops[k] as usize;
                        let target = ops[k + 1] as usize;
                        let cv = match mod_values.get(cv_id) {
                            Some(ModValue::Const(LlvmConst::Int(_, x))) => *x,
                            _ => 0,
                        };
                        cases.push((cv, target));
                        k += 2;
                    }
                    finish_bb(&mut blocks, &mut cur_insts, AirInst::Switch { cond, default_bb, cases });
                }
            }
            // INST_UNREACHABLE = 15
            15 => finish_bb(&mut blocks, &mut cur_insts, AirInst::Unreachable),
            // INST_PHI = 16: [ty, (svbr_val, bb)...]
            16 => {
                let ty = ops.first().copied().unwrap_or(0) as usize;
                let mut incoming = Vec::new();
                let mut k = 1;
                while k + 1 < ops.len() {
                    let delta = decode_svbr(ops[k]);
                    let vid = (next_val as i64 - delta) as usize;
                    let bb = ops[k + 1] as usize;
                    incoming.push((vid, bb));
                    k += 2;
                }
                let res = next_val;
                val_types.insert(res, ty);
                next_val += 1;
                cur_insts.push(AirInst::Phi { res, ty, incoming });
            }
            // INST_ALLOCA = 19: [elem_ty, size_ty, size_val, align_flags]
            19 => {
                let elem_ty = ops.first().copied().unwrap_or(0) as usize;
                let ptr_ty = types.iter().position(|t| matches!(t, LlvmTy::Ptr { elem: Some(e), .. } if **e == types[elem_ty])).unwrap_or(elem_ty);
                let res = next_val;
                val_types.insert(res, ptr_ty);
                next_val += 1;
                cur_insts.push(AirInst::Alloca { res, elem_ty, ptr_ty });
            }
            // INST_LOAD = 20: [ptr, (explicit_ty if >=4 ops), align, volatile]
            20 => {
                let (ptr, pt) = get_rel(next_val, &ops, &mut p);
                let ty = if p + 2 < ops.len() {
                    // Explicit loaded type operand (LLVM 3.8+)
                    ops[p] as usize
                } else {
                    let pty_id = pt.unwrap_or_else(|| ty_of(ptr, &val_types));
                    match types.get(pty_id) {
                        Some(LlvmTy::Ptr { elem: Some(el), .. }) => find_ty_id(types, el),
                        _ => 0,
                    }
                };
                let res = next_val;
                val_types.insert(res, ty);
                next_val += 1;
                cur_insts.push(AirInst::Load { res, ty, ptr });
            }
            // INST_STORE_OLD (24) / INST_STORE (44): [ptr, val, align, volatile]
            24 | 44 => {
                let (ptr, _) = get_rel(next_val, &ops, &mut p);
                let (val, _) = get_rel(next_val, &ops, &mut p);
                cur_insts.push(AirInst::Store { ptr, val });
            }
            // INST_EXTRACTVAL = 26: [agg, indices...]
            26 => {
                let (agg, at) = get_rel(next_val, &ops, &mut p);
                let indices: Vec<u32> = ops[p..].iter().map(|&x| x as u32).collect();
                let mut cur_t = types.get(at.unwrap_or_else(|| ty_of(agg, &val_types))).cloned().unwrap_or(LlvmTy::Void);
                for &ix in &indices {
                    cur_t = match cur_t {
                        LlvmTy::Struct { elems, .. } => elems.get(ix as usize).cloned().unwrap_or(LlvmTy::Void),
                        LlvmTy::Array(el, _) => *el,
                        _ => LlvmTy::Void,
                    };
                }
                let ty = find_ty_id(types, &cur_t);
                let res = next_val;
                val_types.insert(res, ty);
                next_val += 1;
                cur_insts.push(AirInst::ExtractVal { res, ty, agg, indices });
            }
            // INST_INSERTVAL = 27: [agg, elt, indices...]
            27 => {
                let (agg, at) = get_rel(next_val, &ops, &mut p);
                let (elt, _) = get_rel(next_val, &ops, &mut p);
                let indices: Vec<u32> = ops[p..].iter().map(|&x| x as u32).collect();
                let ty = at.unwrap_or_else(|| ty_of(agg, &val_types));
                let res = next_val;
                val_types.insert(res, ty);
                next_val += 1;
                cur_insts.push(AirInst::InsertVal { res, ty, agg, elt, indices });
            }
            // INST_CMP2 = 28: [lhs, rhs, pred, (fmf)]
            28 => {
                let (lhs, lt) = get_rel(next_val, &ops, &mut p);
                let rhs = next_val.wrapping_sub(ops.get(p).copied().unwrap_or(0) as usize);
                p += 1;
                let pred = ops.get(p).copied().unwrap_or(0) as u32;
                let lty = lt.unwrap_or_else(|| ty_of(lhs, &val_types));
                let bty = match types.get(lty) {
                    Some(LlvmTy::Vec(_, n)) => find_ty_id(types, &LlvmTy::Vec(Box::new(LlvmTy::Int(1)), *n)),
                    _ => find_ty_id(types, &LlvmTy::Int(1)),
                };
                let res = next_val;
                val_types.insert(res, bty);
                next_val += 1;
                cur_insts.push(AirInst::Cmp { res, ty: bty, lhs, rhs, pred });
            }
            // INST_VSELECT = 29: [t, f, cond]
            29 => {
                let (t, tt) = get_rel(next_val, &ops, &mut p);
                let f = next_val.wrapping_sub(ops.get(p).copied().unwrap_or(0) as usize);
                p += 1;
                let (cond, _) = get_rel(next_val, &ops, &mut p);
                let ty = tt.unwrap_or_else(|| ty_of(t, &val_types));
                let res = next_val;
                val_types.insert(res, ty);
                next_val += 1;
                cur_insts.push(AirInst::Select { res, ty, cond, t, f });
            }
            // INST_CALL = 34
            34 => {
                let _attr = ops.get(p).copied().unwrap_or(0);
                p += 1;
                let ccinfo = ops.get(p).copied().unwrap_or(0);
                p += 1;
                if (ccinfo & (1 << 17)) != 0 {
                    // FMF present
                    p += 1;
                }
                let explicit_fn_ty = if (ccinfo & (1 << 15)) != 0 {
                    let ft = ops.get(p).copied().unwrap_or(0) as usize;
                    p += 1;
                    Some(ft)
                } else {
                    None
                };
                let (callee, ct) = get_rel(next_val, &ops, &mut p);
                let fn_ty_idx = explicit_fn_ty.or(ct).unwrap_or_else(|| ty_of(callee, &val_types));
                let fn_ty = match types.get(fn_ty_idx) {
                    Some(LlvmTy::Ptr { elem: Some(inner), .. }) => inner.as_ref(),
                    Some(other) => other,
                    None => &LlvmTy::Void,
                };
                let (ret_is_void, ret_ty) = match fn_ty {
                    LlvmTy::Func { ret, .. } => (matches!(**ret, LlvmTy::Void), find_ty_id(types, ret)),
                    _ => (true, 0),
                };
                let mut args = Vec::new();
                while p < ops.len() {
                    let (a, _) = get_rel(next_val, &ops, &mut p);
                    args.push(a);
                }
                let res = if ret_is_void {
                    None
                } else {
                    let r = next_val;
                    val_types.insert(r, ret_ty);
                    next_val += 1;
                    Some(r)
                };
                cur_insts.push(AirInst::Call { res, ret_ty, callee, args });
            }
            // INST_CMPXCHG = 37 / 46
            37 | 46 => {
                let (ptr, _) = get_rel(next_val, &ops, &mut p);
                let (cmp, ct) = get_rel(next_val, &ops, &mut p);
                let new_val = next_val.wrapping_sub(ops.get(p).copied().unwrap_or(0) as usize);
                let ty = ct.unwrap_or_else(|| ty_of(cmp, &val_types));
                let res = next_val;
                val_types.insert(res, ty);
                next_val += 1;
                cur_insts.push(AirInst::CmpXchg { res, ty, ptr, cmp, new_val });
            }
            // INST_ATOMICRMW = 38: [ptr, val, op, volatile, ordering, syncscope]
            38 => {
                let (ptr, _) = get_rel(next_val, &ops, &mut p);
                let (val, vt) = get_rel(next_val, &ops, &mut p);
                let op = ops.get(p).copied().unwrap_or(0) as u32;
                let ty = vt.unwrap_or_else(|| ty_of(val, &val_types));
                let res = next_val;
                val_types.insert(res, ty);
                next_val += 1;
                cur_insts.push(AirInst::AtomicRmw { res, ty, ptr, val, op });
            }
            // INST_GEP = 43: [inbounds, elem_ty, ptr, indices...]
            43 => {
                let inbounds = ops.get(p).copied().unwrap_or(0) != 0;
                p += 1;
                let elem_ty = ops.get(p).copied().unwrap_or(0) as usize;
                p += 1;
                let (ptr, pt) = get_rel(next_val, &ops, &mut p);
                let mut indices = Vec::new();
                while p < ops.len() {
                    let (ix, _) = get_rel(next_val, &ops, &mut p);
                    indices.push(ix);
                }
                let pty = pt.unwrap_or_else(|| ty_of(ptr, &val_types));
                let res = next_val;
                val_types.insert(res, pty);
                next_val += 1;
                cur_insts.push(AirInst::Gep { res, elem_ty, ptr, indices, inbounds });
            }
            // INST_UNOP = 56: [val, opcode, (fmf)]
            56 => {
                let (val, vt) = get_rel(next_val, &ops, &mut p);
                let opcode = ops.get(p).copied().unwrap_or(0) as u32;
                let ty = vt.unwrap_or_else(|| ty_of(val, &val_types));
                let res = next_val;
                val_types.insert(res, ty);
                next_val += 1;
                cur_insts.push(AirInst::UnOp { res, ty, op: opcode, val });
            }
            // Debug/metadata/fence records inside FUNCTION_BLOCK (e.g. DEBUG_LOC = 32, DEBUG_LOC_AGAIN = 33, FENCE = 36)
            _ => {}
        }
    }
    if !cur_insts.is_empty() {
        blocks.push(AirBlock { insts: cur_insts });
    }
    let _ = num_blocks;

    Ok(AirFunction {
        name,
        fn_val_id,
        fn_ty_id,
        ret_ty_id,
        param_ty_ids,
        param_val_start,
        local_consts,
        val_types,
        blocks,
    })
}
