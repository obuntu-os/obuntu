//! C++ and Objective-C exceptions through the code of x86_64 Mac programs.
//!
//! `libgcc_s` asks `_Unwind_Find_FDE` how each function's frame is laid out. The engine answers
//! that itself for a Mac program's code, from Apple's compact table (`__unwind_info`) and what
//! that leaves to `__eh_frame`: an entry is made when a frame is first gone through, as few ever
//! are, and a browser has half a million functions.

use obuntu_macho::Arch;
use std::collections::{BTreeMap, HashMap};
use std::ffi::c_void;
use std::sync::atomic::{AtomicPtr, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

const UNWIND_HAS_LSDA: u32 = 0x4000_0000;
const UNWIND_PERSONALITY_MASK: u32 = 0x3000_0000;
const UNWIND_MODE_MASK: u32 = 0x0F00_0000;

const MODE_RBP_FRAME: u32 = 0x0100_0000;
const MODE_STACK_IMMD: u32 = 0x0200_0000;
const MODE_STACK_IND: u32 = 0x0300_0000;
const MODE_DWARF: u32 = 0x0400_0000;

const SECOND_LEVEL_REGULAR: u32 = 2;
const SECOND_LEVEL_COMPRESSED: u32 = 3;

const DW_RBX: u8 = 3;
const DW_RBP: u8 = 6;
const DW_RSP: u8 = 7;
const DW_R12: u8 = 12;
const DW_R13: u8 = 13;
const DW_R14: u8 = 14;
const DW_R15: u8 = 15;
const DW_RIP: u8 = 16;

const DW_EH_PE_ABSPTR: u8 = 0x00;

const DW_CFA_NOP: u8 = 0x00;
const DW_CFA_DEF_CFA: u8 = 0x0c;
const DW_CFA_OFFSET_BASE: u8 = 0x80;

fn rd16(b: &[u8], o: usize) -> Option<u16> {
    let s = b.get(o..o + 2)?;
    Some(u16::from_le_bytes([s[0], s[1]]))
}

fn rd32(b: &[u8], o: usize) -> Option<u32> {
    let s = b.get(o..o + 4)?;
    Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn push_uleb(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let mut byte = (v & 0x7f) as u8;
        v >>= 7;
        if v != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if v == 0 {
            break;
        }
    }
}

fn push_sleb(out: &mut Vec<u8>, mut v: i64) {
    loop {
        let byte = (v & 0x7f) as u8;
        v >>= 7;
        let done = (v == 0 && (byte & 0x40) == 0) || (v == -1 && (byte & 0x40) != 0);
        out.push(if done { byte } else { byte | 0x80 });
        if done {
            break;
        }
    }
}

fn read_uleb(b: &[u8], p: &mut usize) -> Option<u64> {
    let (mut v, mut shift) = (0u64, 0u32);
    loop {
        let byte = *b.get(*p)?;
        *p += 1;
        v |= ((byte & 0x7f) as u64).wrapping_shl(shift);
        if (byte & 0x80) == 0 {
            return Some(v);
        }
        shift += 7;
        if shift >= 64 {
            return None;
        }
    }
}

fn read_sleb(b: &[u8], p: &mut usize) -> Option<i64> {
    let (mut v, mut shift) = (0i64, 0u32);
    loop {
        let byte = *b.get(*p)?;
        *p += 1;
        v |= ((byte & 0x7f) as i64).wrapping_shl(shift);
        shift += 7;
        if (byte & 0x80) == 0 {
            if shift < 64 && (byte & 0x40) != 0 {
                v |= -1i64 << shift;
            }
            return Some(v);
        }
        if shift >= 64 {
            return None;
        }
    }
}

fn compact_reg_to_dwarf(code: u32) -> Option<u8> {
    match code {
        1 => Some(DW_RBX),
        2 => Some(DW_R12),
        3 => Some(DW_R13),
        4 => Some(DW_R14),
        5 => Some(DW_R15),
        6 => Some(DW_RBP),
        _ => None,
    }
}

/// Decode Apple's x86_64 frameless register permutation (Lehmer code for up to 6 regs).
fn decode_frameless_regs(reg_count: u32, mut perm: u32) -> Vec<u8> {
    if reg_count == 0 || reg_count > 6 {
        return Vec::new();
    }
    let mut r = [0u32; 6];
    match reg_count {
        6 => {
            r[0] = perm / 120; perm -= r[0] * 120;
            r[1] = perm / 24;  perm -= r[1] * 24;
            r[2] = perm / 6;   perm -= r[2] * 6;
            r[3] = perm / 2;   perm -= r[3] * 2;
            r[4] = perm;
            r[5] = 0;
        }
        5 => {
            r[0] = perm / 120; perm -= r[0] * 120;
            r[1] = perm / 24;  perm -= r[1] * 24;
            r[2] = perm / 6;   perm -= r[2] * 6;
            r[3] = perm / 2;   perm -= r[3] * 2;
            r[4] = perm;
        }
        4 => {
            r[0] = perm / 60; perm -= r[0] * 60;
            r[1] = perm / 12; perm -= r[1] * 12;
            r[2] = perm / 3;  perm -= r[2] * 3;
            r[3] = perm;
        }
        3 => {
            r[0] = perm / 20; perm -= r[0] * 20;
            r[1] = perm / 4;  perm -= r[1] * 4;
            r[2] = perm;
        }
        2 => {
            r[0] = perm / 5; perm -= r[0] * 5;
            r[1] = perm;
        }
        1 => {
            r[0] = perm;
        }
        _ => return Vec::new(),
    }
    let mut used = [false; 7];
    let mut out = Vec::with_capacity(reg_count as usize);
    for &ri in r.iter().take(reg_count as usize) {
        let mut rem = ri;
        let mut chosen = 0u32;
        for c in 1..=6u32 {
            if !used[c as usize] {
                if rem == 0 {
                    chosen = c;
                    used[c as usize] = true;
                    break;
                }
                rem -= 1;
            }
        }
        if let Some(dw) = compact_reg_to_dwarf(chosen) {
            out.push(dw);
        }
    }
    out
}

fn emit_cie(buf: &mut Vec<u8>, personality: Option<u64>) -> usize {
    let start = buf.len();
    buf.extend_from_slice(&0u32.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());
    buf.push(1);
    if personality.is_some() {
        buf.extend_from_slice(b"zPLR\0");
    } else {
        buf.extend_from_slice(b"zR\0");
    }
    push_uleb(buf, 1);
    push_sleb(buf, -8);
    buf.push(DW_RIP);
    if let Some(pers) = personality {
        push_uleb(buf, 11);
        buf.push(DW_EH_PE_ABSPTR);
        buf.extend_from_slice(&pers.to_le_bytes());
        buf.push(DW_EH_PE_ABSPTR);
        buf.push(DW_EH_PE_ABSPTR);
    } else {
        push_uleb(buf, 1);
        buf.push(DW_EH_PE_ABSPTR);
    }
    buf.push(DW_CFA_DEF_CFA);
    push_uleb(buf, DW_RSP as u64);
    push_uleb(buf, 8);
    buf.push(DW_CFA_OFFSET_BASE | DW_RIP);
    push_uleb(buf, 1);
    while !(buf.len() - start).is_multiple_of(8) {
        buf.push(DW_CFA_NOP);
    }
    let body_len = (buf.len() - start - 4) as u32;
    buf[start..start + 4].copy_from_slice(&body_len.to_le_bytes());
    start
}

fn emit_fde(
    buf: &mut Vec<u8>,
    cie_off: usize,
    has_pers: bool,
    pc_begin: u64,
    pc_range: u64,
    lsda: u64,
    encoding: u32,
) {
    let start = buf.len();
    buf.extend_from_slice(&0u32.to_le_bytes());
    let cie_delta = (buf.len() - cie_off) as u32;
    buf.extend_from_slice(&cie_delta.to_le_bytes());
    buf.extend_from_slice(&pc_begin.to_le_bytes());
    buf.extend_from_slice(&pc_range.to_le_bytes());
    if has_pers {
        push_uleb(buf, 8);
        buf.extend_from_slice(&lsda.to_le_bytes());
    } else {
        push_uleb(buf, 0);
    }

    let mode = encoding & UNWIND_MODE_MASK;
    match mode {
        MODE_RBP_FRAME => {
            buf.push(DW_CFA_DEF_CFA);
            push_uleb(buf, DW_RBP as u64);
            push_uleb(buf, 16);
            buf.push(DW_CFA_OFFSET_BASE | DW_RBP);
            push_uleb(buf, 2);
            let stack_off_qwords = ((encoding >> 16) & 0xff) as u64;
            let mut reg_bits = encoding & 0x7fff;
            for k in 0..5u64 {
                let code = reg_bits & 0x7;
                reg_bits >>= 3;
                if let Some(dw) = compact_reg_to_dwarf(code) {
                    if 2 + stack_off_qwords >= k {
                        let fact = 2 + stack_off_qwords - k;
                        buf.push(DW_CFA_OFFSET_BASE | dw);
                        push_uleb(buf, fact);
                    }
                }
            }
        }
        MODE_STACK_IMMD | MODE_STACK_IND => {
            let stack_bytes: u64 = if mode == MODE_STACK_IMMD {
                (((encoding >> 16) & 0xff) as u64) * 8
            } else {
                let instr_off = ((encoding >> 16) & 0xff) as u64;
                let adj = (((encoding >> 13) & 0x7) as u64) * 8;
                let imm = unsafe { ((pc_begin + instr_off) as *const u32).read_unaligned() } as u64;
                imm.saturating_add(adj)
            };
            if stack_bytes >= 8 {
                buf.push(DW_CFA_DEF_CFA);
                push_uleb(buf, DW_RSP as u64);
                push_uleb(buf, stack_bytes);
                let reg_count = (encoding >> 10) & 0x7;
                let perm = encoding & 0x3ff;
                let regs = decode_frameless_regs(reg_count, perm);
                let n = regs.len() as u64;
                for (i, &dw) in regs.iter().enumerate() {
                    let fact = 1 + n - (i as u64);
                    buf.push(DW_CFA_OFFSET_BASE | dw);
                    push_uleb(buf, fact);
                }
            }
        }
        _ => {}
    }

    while !(buf.len() - start).is_multiple_of(8) {
        buf.push(DW_CFA_NOP);
    }
    let body_len = (buf.len() - start - 4) as u32;
    buf[start..start + 4].copy_from_slice(&body_len.to_le_bytes());
}

/// What the compact table says of the function an address is in.
struct Compact {
    start: u64,
    end: u64,
    encoding: u32,
    /// The function that handles its exceptions, and what that is given.
    personality: u64,
    lsda: u64,
}
/// The last of `n` ordered numbers that is not above `v`.
fn last_not_above(n: usize, v: u32, at: impl Fn(usize) -> Option<u32>) -> Option<usize> {
    let (mut lo, mut hi) = (0, n);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if at(mid)? <= v { lo = mid + 1 } else { hi = mid }
    }
    lo.checked_sub(1)
}
fn find_compact(base: u64, ui: &[u8], pc: u64) -> Option<Compact> {
    if rd32(ui, 0)? != 1 {
        return None;
    }
    let word = |i: usize| rd32(ui, i * 4).map(|v| v as usize);
    let (common, common_n, handlers, handlers_n, index, index_n) = (word(1)?, word(2)?, word(3)?, word(4)?, word(5)?, word(6)?);
    let pc = u32::try_from(pc.checked_sub(base)?).ok()?;
    // Each part of the index says where its functions begin, a page of them and their handlers' data.
    const PART: usize = 12;
    let part = last_not_above(index_n, pc, |i| rd32(ui, index + i * PART))?;
    if part + 1 >= index_n {
        return None;
    }
    let at = index + part * PART;
    let (first, page, data) = (rd32(ui, at)?, rd32(ui, at + 4)? as usize, rd32(ui, at + 8)? as usize);
    let (next_part, data_end) = (rd32(ui, at + PART)?, rd32(ui, at + PART + 8)? as usize);
    if page == 0 {
        return None;
    }
    let (entries, n) = (page + rd16(ui, page + 4)? as usize, rd16(ui, page + 6)? as usize);
    let (start, end, encoding) = match rd32(ui, page)? {
        SECOND_LEVEL_REGULAR => {
            let start = |i: usize| rd32(ui, entries + i * 8);
            let i = last_not_above(n, pc, start)?;
            (start(i)?, if i + 1 < n { start(i + 1)? } else { next_part }, rd32(ui, entries + i * 8 + 4)?)
        }
        SECOND_LEVEL_COMPRESSED => {
            const OFFSET: u32 = 0x00ff_ffff;
            let entry = |i: usize| rd32(ui, entries + i * 4);
            let start = |i: usize| Some(first.wrapping_add(entry(i)? & OFFSET));
            let i = last_not_above(n, pc, start)?;
            let which = (entry(i)? >> 24) as usize;
            let encoding = if which < common_n { rd32(ui, common + which * 4)? } else { rd32(ui, page + rd16(ui, page + 8)? as usize + (which - common_n) * 4)? };
            (start(i)?, if i + 1 < n { start(i + 1)? } else { next_part }, encoding)
        }
        _ => return None,
    };
    let handler = ((encoding & UNWIND_PERSONALITY_MASK) >> 28) as usize;
    let personality = match handler {
        1.. if handler <= handlers_n => {
            let slot = rd32(ui, handlers + (handler - 1) * 4)? as u64;
            // SAFETY: a slot of the image's own, which its imports were written to.
            if slot == 0 { 0 } else { unsafe { ((base + slot) as *const u64).read_unaligned() } }
        }
        _ => 0,
    };
    let mut lsda = 0;
    if personality != 0 && encoding & UNWIND_HAS_LSDA != 0 && data_end >= data {
        let all = (data_end - data) / 8;
        if let Some(i) = last_not_above(all, start, |i| rd32(ui, data + i * 8)).filter(|i| rd32(ui, data + i * 8) == Some(start)) {
            lsda = base + rd32(ui, data + i * 8 + 4)? as u64;
        }
    }
    Some(Compact { start: base + start as u64, end: base + end as u64, encoding, personality, lsda })
}

fn decode_eh_raw(b: &[u8], p: &mut usize, enc: u8) -> Option<u64> {
    match enc & 0x0f {
        0x00 | 0x04 | 0x0c => {
            let s = b.get(*p..*p + 8)?;
            *p += 8;
            Some(u64::from_le_bytes(s.try_into().ok()?))
        }
        0x03 => {
            let v = rd32(b, *p)? as u64;
            *p += 4;
            Some(v)
        }
        0x0b => {
            let v = rd32(b, *p)? as i32 as i64 as u64;
            *p += 4;
            Some(v)
        }
        0x02 => {
            let v = rd16(b, *p)? as u64;
            *p += 2;
            Some(v)
        }
        0x0a => {
            let v = rd16(b, *p)? as i16 as i64 as u64;
            *p += 2;
            Some(v)
        }
        0x01 => read_uleb(b, p),
        0x09 => read_sleb(b, p).map(|v| v as u64),
        _ => None,
    }
}

fn decode_eh_ptr(b: &[u8], p: &mut usize, base_addr: u64, enc: u8) -> Option<u64> {
    if enc == 0xff {
        return Some(0);
    }
    let here = base_addr.wrapping_add(*p as u64);
    let raw = decode_eh_raw(b, p, enc)?;
    if raw == 0 {
        return Some(0);
    }
    let mut val = match enc & 0x70 {
        0x00 => raw,
        0x10 => here.wrapping_add(raw),
        _ => return None,
    };
    if (enc & 0x80) != 0 {
        val = unsafe { (val as *const u64).read_unaligned() };
    }
    Some(val)
}

/// Copies one record and the one it goes by, with addresses as they are; says where it is then.
fn relocated_record(out: &mut Vec<u8>, eh_addr: u64, src: &[u8], record: usize) -> Option<usize> {
    let shared = (record + 4).checked_sub(rd32(src, record + 4)? as usize)?;
    let mut found = None;
    struct CieMeta {
        new_off: usize,
        orig_has_z: bool,
        new_has_lsda: bool,
        fde_enc: u8,
        lsda_enc: Option<u8>,
    }
    let mut cies: HashMap<usize, CieMeta> = HashMap::new();
    for pos in [shared, record] {
        let Some(len) = rd32(src, pos) else { break };
        if len == 0 || len == 0xffff_ffff {
            break;
        }
        let rec_end = pos + 4 + len as usize;
        if rec_end > src.len() || len < 4 {
            break;
        }
        let id = rd32(src, pos + 4).unwrap_or(0);
        if id == 0 {
            let mut q = pos + 8;
            let Some(&ver) = src.get(q) else { return None };
            q += 1;
            let Some(nul_rel) = src[q..rec_end].iter().position(|&c| c == 0) else { return None };
            let aug = &src[q..q + nul_rel];
            q += nul_rel + 1;
            let Some(code_align) = read_uleb(src, &mut q) else { return None };
            let Some(data_align) = read_sleb(src, &mut q) else { return None };
            let ra_reg = if ver == 1 {
                let Some(&b) = src.get(q) else { return None };
                q += 1;
                b as u64
            } else {
                let Some(v) = read_uleb(src, &mut q) else { return None };
                v
            };
            let orig_has_z = aug.first() == Some(&b'z');
            let is_signal = aug.contains(&b'S');
            let mut pers: Option<u64> = None;
            let mut lsda_enc: Option<u8> = None;
            let mut fde_enc: u8 = DW_EH_PE_ABSPTR;
            let mut ok = true;
            if orig_has_z {
                if let Some(alen) = read_uleb(src, &mut q) {
                    let aend = q + alen as usize;
                    if aend <= rec_end {
                        for &ch in &aug[1..] {
                            match ch {
                                b'P' => {
                                    if let Some(&penc) = src.get(q) {
                                        q += 1;
                                        match decode_eh_ptr(src, &mut q, eh_addr, penc) {
                                            Some(p) if p != 0 => pers = Some(p),
                                            Some(_) => {}
                                            None => { ok = false; break; }
                                        }
                                    } else {
                                        ok = false;
                                        break;
                                    }
                                }
                                b'L' => {
                                    if let Some(&lenc) = src.get(q) {
                                        q += 1;
                                        if lenc != 0xff {
                                            lsda_enc = Some(lenc);
                                        }
                                    } else {
                                        ok = false;
                                        break;
                                    }
                                }
                                b'R' => {
                                    if let Some(&renc) = src.get(q) {
                                        q += 1;
                                        fde_enc = renc;
                                    } else {
                                        ok = false;
                                        break;
                                    }
                                }
                                _ => {}
                            }
                        }
                        q = aend;
                    } else {
                        ok = false;
                    }
                } else {
                    ok = false;
                }
            }
            if ok && q <= rec_end {
                let init_insns = &src[q..rec_end];
                let new_off = out.len();
                out.extend_from_slice(&0u32.to_le_bytes());
                out.extend_from_slice(&0u32.to_le_bytes());
                out.push(ver);
                let mut new_aug = Vec::with_capacity(6);
                new_aug.push(b'z');
                if pers.is_some() { new_aug.push(b'P'); }
                if lsda_enc.is_some() { new_aug.push(b'L'); }
                new_aug.push(b'R');
                if is_signal { new_aug.push(b'S'); }
                new_aug.push(0);
                out.extend_from_slice(&new_aug);
                push_uleb(out, code_align);
                push_sleb(out, data_align);
                if ver == 1 {
                    out.push(ra_reg as u8);
                } else {
                    push_uleb(out, ra_reg);
                }
                let mut aug_data = Vec::with_capacity(12);
                if let Some(p) = pers {
                    aug_data.push(DW_EH_PE_ABSPTR);
                    aug_data.extend_from_slice(&p.to_le_bytes());
                }
                if lsda_enc.is_some() {
                    aug_data.push(DW_EH_PE_ABSPTR);
                }
                aug_data.push(DW_EH_PE_ABSPTR);
                push_uleb(out, aug_data.len() as u64);
                out.extend_from_slice(&aug_data);
                out.extend_from_slice(init_insns);
                while !(out.len() - new_off).is_multiple_of(8) {
                    out.push(DW_CFA_NOP);
                }
                let blen = (out.len() - new_off - 4) as u32;
                out[new_off..new_off + 4].copy_from_slice(&blen.to_le_bytes());
                cies.insert(pos, CieMeta {
                    new_off,
                    orig_has_z,
                    new_has_lsda: lsda_enc.is_some(),
                    fde_enc,
                    lsda_enc,
                });
            }
        } else {
            let Some(orig_cie) = (pos + 4).checked_sub(id as usize) else { return None };
            let Some(meta) = cies.get(&orig_cie) else { return None };
            let mut q = pos + 8;
            let Some(pc_begin) = decode_eh_ptr(src, &mut q, eh_addr, meta.fde_enc) else { return None };
            let Some(pc_range) = decode_eh_raw(src, &mut q, meta.fde_enc) else { return None };
            let mut lsda = 0u64;
            let mut ok = pc_begin != 0 && pc_range != 0;
            if ok && meta.orig_has_z {
                if let Some(alen) = read_uleb(src, &mut q) {
                    let aend = q + alen as usize;
                    if aend <= rec_end {
                        if let Some(lenc) = meta.lsda_enc {
                            if alen > 0 {
                                match decode_eh_ptr(src, &mut q, eh_addr, lenc) {
                                    Some(v) => lsda = v,
                                    None => ok = false,
                                }
                            }
                        }
                        q = aend;
                    } else {
                        ok = false;
                    }
                } else {
                    ok = false;
                }
            }
            if ok && q <= rec_end {
                let cfa_insns = &src[q..rec_end];
                let start = out.len();
                found = Some(start);
                out.extend_from_slice(&0u32.to_le_bytes());
                let cie_ptr = (out.len() - meta.new_off) as u32;
                out.extend_from_slice(&cie_ptr.to_le_bytes());
                out.extend_from_slice(&pc_begin.to_le_bytes());
                out.extend_from_slice(&pc_range.to_le_bytes());
                if meta.new_has_lsda {
                    push_uleb(out, 8);
                    out.extend_from_slice(&lsda.to_le_bytes());
                } else {
                    push_uleb(out, 0);
                }
                out.extend_from_slice(cfa_insns);
                while !(out.len() - start).is_multiple_of(8) {
                    out.push(DW_CFA_NOP);
                }
                let blen = (out.len() - start - 4) as u32;
                out[start..start + 4].copy_from_slice(&blen.to_le_bytes());
            }
        }
    }
    found
}

/// Where the functions of `__eh_frame` are: for programs that have no compact table, and for what
/// it says nothing of.
fn index_of_records(eh_addr: u64, src: &[u8]) -> Vec<(u64, u64, u32)> {
    let mut all = Vec::new();
    let mut shared: HashMap<usize, Option<u8>> = HashMap::new();
    let mut pos = 0;
    while let Some(len) = rd32(src, pos).filter(|l| (4..u32::MAX).contains(l)) {
        let end = pos + 4 + len as usize;
        if end > src.len() {
            break;
        }
        let id = rd32(src, pos + 4).unwrap_or(0) as usize;
        if id != 0 {
            let of = (pos + 4).wrapping_sub(id);
            let how = *shared.entry(of).or_insert_with(|| address_encoding(src, of));
            let mut q = pos + 8;
            if let Some((start, size)) = how.and_then(|e| Some((decode_eh_ptr(src, &mut q, eh_addr, e)?, decode_eh_raw(src, &mut q, e)?))) {
                if start != 0 && size != 0 {
                    all.push((start, start + size, pos as u32));
                }
            }
        }
        pos = end;
    }
    all.sort_unstable();
    all
}
/// How the records that go by one of the shared kind write addresses.
fn address_encoding(src: &[u8], at: usize) -> Option<u8> {
    let end = at + 4 + rd32(src, at)? as usize;
    let mut q = at + 9;
    let text = src.get(q..end)?;
    let text = &text[..text.iter().position(|c| *c == 0)?];
    q += text.len() + 1;
    if text.first() != Some(&b'z') {
        return Some(DW_EH_PE_ABSPTR);
    }
    read_uleb(src, &mut q)?;
    read_sleb(src, &mut q)?;
    if src[at + 8] == 1 { q += 1 } else { read_uleb(src, &mut q)?; }
    read_uleb(src, &mut q)?;
    for c in &text[1..] {
        match c {
            b'R' => return src.get(q).copied(),
            b'L' => q += 1,
            b'P' => {
                let e = *src.get(q)?;
                q += 1;
                decode_eh_raw(src, &mut q, e)?;
            }
            _ => {}
        }
    }
    Some(DW_EH_PE_ABSPTR)
}

/// The code of a program, and its tables.
struct Image {
    start: u64,
    end: u64,
    compact: &'static [u8],
    frames: (u64, &'static [u8]),
    records: OnceLock<Vec<(u64, u64, u32)>>,
}
/// They are only ever added to, so a signal handler can go through them.
const MOST: usize = 4096;
static IMAGES: [AtomicPtr<Image>; MOST] = [const { AtomicPtr::new(std::ptr::null_mut()) }; MOST];
static COUNT: AtomicUsize = AtomicUsize::new(0);

/// Has exceptions go through the code of a program.
pub fn register_sections(arch: Arch, base: u64, size: usize, unwind_info: Option<(u64, usize)>, eh_frame: Option<(u64, usize)>) {
    if arch != Arch::X86_64 || unwind_info.is_none() && eh_frame.is_none() {
        return;
    }
    // SAFETY: parts of the image, which stays.
    let of = |p: Option<(u64, usize)>| p.map_or(&[][..], |(at, n)| unsafe { std::slice::from_raw_parts(at as *const u8, n) });
    let i = Image { start: base, end: base + size as u64, compact: of(unwind_info), frames: (eh_frame.map_or(0, |e| e.0), of(eh_frame)), records: OnceLock::new() };
    let at = COUNT.fetch_add(1, Ordering::AcqRel);
    assert!(at < MOST, "more than {MOST} parts of programs");
    IMAGES[at].store(Box::into_raw(Box::new(i)), Ordering::Release);
}
fn image_of(pc: u64) -> Option<&'static Image> {
    IMAGES[..COUNT.load(Ordering::Acquire).min(MOST)].iter().rev().find_map(|i| {
        // SAFETY: never freed.
        unsafe { i.load(Ordering::Acquire).as_ref() }.filter(|i| (i.start..i.end).contains(&pc))
    })
}

/// An entry as `libgcc_s` reads it: the record, and the function it is of.
#[derive(Clone, Copy)]
struct Entry {
    record: usize,
    start: u64,
    end: u64,
}
fn make(i: &Image, pc: u64) -> Option<Entry> {
    let (at, src) = i.frames;
    let copied = |record: usize, start: u64, end: u64| {
        let mut out = Vec::new();
        let own = relocated_record(&mut out, at, src, record)?;
        Some(Entry { record: out.leak().as_ptr() as usize + own, start, end })
    };
    let recorded = |pc: u64| {
        let all = i.records.get_or_init(|| index_of_records(at, src));
        let (start, end, record) = *all[..all.partition_point(|r| r.0 <= pc)].last().filter(|r| pc < r.1)?;
        copied(record as usize, start, end)
    };
    let Some(c) = find_compact(i.start, i.compact, pc) else { return recorded(pc) };
    match c.encoding & UNWIND_MODE_MASK {
        MODE_DWARF => {
            // It says where the record is, if that is near enough.
            const NEAR: u32 = 0x00ff_ffff;
            let near = (c.encoding & NEAR) as usize;
            return if near != 0 { copied(near, c.start, c.end) } else { None }.or_else(|| recorded(pc));
        }
        0 => {
            if let Some(e) = recorded(pc) {
                return Some(e);
            }
        }
        _ => {}
    }
    let mut out = Vec::new();
    let shared = emit_cie(&mut out, (c.personality != 0).then_some(c.personality));
    let own = out.len();
    emit_fde(&mut out, shared, c.personality != 0, c.start, c.end - c.start, c.lsda, c.encoding);
    Some(Entry { record: out.leak().as_ptr() as usize + own, start: c.start, end: c.end })
}
fn entry(pc: u64) -> Option<Entry> {
    static MADE: Mutex<BTreeMap<u64, Entry>> = Mutex::new(BTreeMap::new());
    let i = image_of(pc)?;
    let had = |all: &BTreeMap<u64, Entry>| all.range(..=pc).next_back().map(|e| *e.1).filter(|e| pc < e.end);
    // A signal may have come while this thread had it: then one is made without it.
    if let Some(e) = MADE.try_lock().ok().and_then(|all| had(&all)) {
        return Some(e);
    }
    let e = make(i, pc)?;
    if let Ok(mut all) = MADE.try_lock() {
        all.insert(e.start, e);
    }
    Some(e)
}

#[repr(C)]
pub struct Bases {
    text: usize,
    data: usize,
    function: usize,
}
type Find = unsafe extern "C" fn(*const c_void, *mut Bases) -> *const c_void;
unsafe extern "C" {
    fn dlsym(h: *mut c_void, name: *const std::ffi::c_char) -> *mut c_void;
}
/// Takes the place of the one in `libgcc_s`, which calls it for each frame it goes through.
///
/// # Safety
/// `bases` has room for one.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn _Unwind_Find_FDE(pc: *const c_void, bases: *mut Bases) -> *const c_void {
    if let Some(e) = entry(pc as u64) {
        unsafe { *bases = Bases { text: 0, data: 0, function: e.start as usize } };
        return e.record as *const c_void;
    }
    static THEIRS: AtomicUsize = AtomicUsize::new(0);
    let mut f = THEIRS.load(Ordering::Acquire);
    if f == 0 {
        const NEXT: *mut c_void = -1isize as *mut c_void;
        f = unsafe { dlsym(NEXT, c"_Unwind_Find_FDE".as_ptr()) } as usize;
        THEIRS.store(f, Ordering::Release);
    }
    if f == 0 {
        return std::ptr::null();
    }
    let f: Find = unsafe { std::mem::transmute(f) };
    unsafe { f(pc, bases) }
}
/// Keeps it in the program: nothing here calls it.
#[used]
static FIND: Find = _Unwind_Find_FDE;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frameless_lehmer_decodes_known_permutations() {
        assert_eq!(decode_frameless_regs(1, 0), vec![DW_RBX]);
        assert_eq!(decode_frameless_regs(2, 0), vec![DW_RBX, DW_R12]);
        assert_eq!(decode_frameless_regs(3, 0), vec![DW_RBX, DW_R12, DW_R13]);
    }

    #[test]
    fn synthesize_cie_and_fde_aligns_to_8_bytes() {
        let mut buf = Vec::new();
        let cie = emit_cie(&mut buf, Some(0x1122_3344_5566_7788));
        assert_eq!(cie, 0);
        assert!(buf.len().is_multiple_of(8));
        emit_fde(&mut buf, cie, true, 0x1000_0000, 0x100, 0x2000_0000, MODE_RBP_FRAME);
        assert!(buf.len().is_multiple_of(8));
    }

    /// A table's head and index, for two pages that follow.
    fn table() -> Vec<u8> {
        let mut t: Vec<u32> = vec![1, 28, 1, 32, 1, 36, 3];
        t.push(MODE_RBP_FRAME); // the common encoding
        t.push(0); // the handler's slot: none
        // where functions begin, a page of them, their handlers' data
        t.extend([0x1000, 96, 72, 0x3000, 112, 80, 0x5000, 0, 88]);
        t.extend([0x1000, 0x9000, 0x3010, 0x9100]); // functions and their data
        t.extend([0, 0]);
        t.iter().flat_map(|w| w.to_le_bytes()).collect()
    }
    #[test]
    fn a_function_is_found_in_apples_table() {
        let mut t = table();
        // The first page: header of 12 bytes, two entries, one encoding.
        let page: Vec<u8> = [3u32, 12 | 2 << 16, 20 | 1 << 16, 0, 1 << 24 | 0x40, MODE_STACK_IMMD | 2 << 16].iter().flat_map(|w| w.to_le_bytes()).collect();
        let first = t.len() as u32;
        t.extend(page);
        t[36 + 4..36 + 8].copy_from_slice(&first.to_le_bytes());
        let second = t.len() as u32;
        t.extend([2u32, 8 | 1 << 16, 0x3010, MODE_DWARF | 0x44].iter().flat_map(|w| w.to_le_bytes()));
        t[48 + 4..48 + 8].copy_from_slice(&second.to_le_bytes());
        const BASE: u64 = 0x10_0000;
        let find = |pc: u64| find_compact(BASE, &t, BASE + pc).map(|c| (c.start - BASE, c.end - BASE, c.encoding));
        assert_eq!(find(0xfff), None);
        assert_eq!(find(0x1000), Some((0x1000, 0x1040, MODE_RBP_FRAME)));
        assert_eq!(find(0x103f), Some((0x1000, 0x1040, MODE_RBP_FRAME)));
        assert_eq!(find(0x1040), Some((0x1040, 0x3000, MODE_STACK_IMMD | 2 << 16)));
        assert_eq!(find(0x3010), Some((0x3010, 0x5000, MODE_DWARF | 0x44)));
        assert_eq!((find(0x3000), find(0x5000)), (None, None));
    }
}
