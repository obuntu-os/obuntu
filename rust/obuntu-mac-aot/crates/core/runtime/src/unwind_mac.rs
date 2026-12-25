//! Mach-O x86_64 C++ exception unwinding (`__TEXT,__unwind_info` + `__TEXT,__eh_frame`)
//! registered with host `libgcc_s.so.1` via `__register_frame`.
//!
//! macOS x86_64 binaries encode almost all functions in Apple's compact unwind format
//! (`__TEXT,__unwind_info`) with complex functions spilling into `__TEXT,__eh_frame`.
//! Host `libc++abi.so.1` / `libgcc_s.so.1` only understands DWARF `.eh_frame`, so we
//! translate `__unwind_info` + relocate `__eh_frame` into a 0-terminated DWARF `.eh_frame`
//! table using absolute 64-bit pointers and register it once each image's GOT is bound.

use obuntu_macho::Arch;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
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

fn build_eh_frame_from_unwind_info(base: u64, ui: &[u8]) -> Option<Vec<u8>> {
    if ui.len() < 28 || rd32(ui, 0)? != 1 {
        return None;
    }
    let common_off = rd32(ui, 4)? as usize;
    let common_cnt = rd32(ui, 8)? as usize;
    let pers_off = rd32(ui, 12)? as usize;
    let pers_cnt = rd32(ui, 16)? as usize;
    let idx_off = rd32(ui, 20)? as usize;
    let idx_cnt = rd32(ui, 24)? as usize;
    if idx_cnt < 2 {
        return None;
    }

    let mut common = Vec::with_capacity(common_cnt);
    for i in 0..common_cnt {
        common.push(rd32(ui, common_off + i * 4)?);
    }

    let mut personalities = Vec::with_capacity(pers_cnt);
    for i in 0..pers_cnt {
        let got_rel = rd32(ui, pers_off + i * 4)? as u64;
        let ptr = if got_rel != 0 {
            unsafe { ((base + got_rel) as *const u64).read_unaligned() }
        } else {
            0
        };
        personalities.push(ptr);
    }

    let first_lsda_off = rd32(ui, idx_off + 8)? as usize;
    let last_lsda_off = rd32(ui, idx_off + (idx_cnt - 1) * 12 + 8)? as usize;
    let mut lsda_map: HashMap<u32, u32> = HashMap::new();
    if last_lsda_off >= first_lsda_off && last_lsda_off <= ui.len() {
        let mut p = first_lsda_off;
        while p + 8 <= last_lsda_off {
            let fn_off = rd32(ui, p)?;
            let lsda_off = rd32(ui, p + 4)?;
            lsda_map.insert(fn_off, lsda_off);
            p += 8;
        }
    }

    let mut entries: Vec<(u32, u32)> = Vec::new();
    for i in 0..(idx_cnt - 1) {
        let e_off = idx_off + i * 12;
        let page_fn_base = rd32(ui, e_off)?;
        let page_off = rd32(ui, e_off + 4)? as usize;
        if page_off == 0 || page_off + 8 > ui.len() {
            continue;
        }
        let kind = rd32(ui, page_off)?;
        if kind == SECOND_LEVEL_REGULAR {
            let ent_off = rd16(ui, page_off + 4)? as usize;
            let ent_cnt = rd16(ui, page_off + 6)? as usize;
            for j in 0..ent_cnt {
                let p = page_off + ent_off + j * 8;
                if let (Some(fo), Some(enc)) = (rd32(ui, p), rd32(ui, p + 4)) {
                    entries.push((fo, enc));
                }
            }
        } else if kind == SECOND_LEVEL_COMPRESSED {
            let ent_off = rd16(ui, page_off + 4)? as usize;
            let ent_cnt = rd16(ui, page_off + 6)? as usize;
            let encs_off = rd16(ui, page_off + 8)? as usize;
            let encs_cnt = rd16(ui, page_off + 10)? as usize;
            for j in 0..ent_cnt {
                let Some(word) = rd32(ui, page_off + ent_off + j * 4) else {
                    break;
                };
                let fo = page_fn_base.wrapping_add(word & 0x00ff_ffff);
                let idx = (word >> 24) as usize;
                let enc = if idx < common.len() {
                    common[idx]
                } else {
                    let local = idx - common.len();
                    if local < encs_cnt {
                        rd32(ui, page_off + encs_off + local * 4).unwrap_or(0)
                    } else {
                        0
                    }
                };
                entries.push((fo, enc));
            }
        }
    }
    let sentinel_end = rd32(ui, idx_off + (idx_cnt - 1) * 12)?;
    if entries.is_empty() {
        return None;
    }

    let mut eh = Vec::with_capacity(entries.len() * 48);
    let cie_none = emit_cie(&mut eh, None);
    let mut cie_pers: Vec<Option<usize>> = Vec::with_capacity(personalities.len());
    for &p in &personalities {
        cie_pers.push(if p != 0 { Some(emit_cie(&mut eh, Some(p))) } else { None });
    }

    for i in 0..entries.len() {
        let (fn_off, enc) = entries[i];
        let next_off = if i + 1 < entries.len() {
            entries[i + 1].0
        } else {
            sentinel_end
        };
        if next_off <= fn_off {
            continue;
        }
        let mode = enc & UNWIND_MODE_MASK;
        if mode == MODE_DWARF {
            continue;
        }
        let pidx = ((enc & UNWIND_PERSONALITY_MASK) >> 28) as usize;
        let (cie_off, has_pers) = if pidx > 0 && pidx <= cie_pers.len() {
            match cie_pers[pidx - 1] {
                Some(co) => (co, true),
                None => (cie_none, false),
            }
        } else {
            (cie_none, false)
        };
        let lsda = if has_pers && (enc & UNWIND_HAS_LSDA) != 0 {
            lsda_map.get(&fn_off).map(|&o| base + o as u64).unwrap_or(0)
        } else {
            0
        };
        emit_fde(
            &mut eh,
            cie_off,
            has_pers,
            base + fn_off as u64,
            (next_off - fn_off) as u64,
            lsda,
            enc,
        );
    }

    Some(eh)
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

fn append_relocated_eh_frame(out: &mut Vec<u8>, eh_addr: u64, src: &[u8]) {
    struct CieMeta {
        new_off: usize,
        orig_has_z: bool,
        new_has_lsda: bool,
        fde_enc: u8,
        lsda_enc: Option<u8>,
    }
    let mut cies: HashMap<usize, CieMeta> = HashMap::new();
    let mut pos = 0usize;
    while pos + 4 <= src.len() {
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
            let Some(&ver) = src.get(q) else { pos = rec_end; continue };
            q += 1;
            let Some(nul_rel) = src[q..rec_end].iter().position(|&c| c == 0) else { pos = rec_end; continue };
            let aug = &src[q..q + nul_rel];
            q += nul_rel + 1;
            let Some(code_align) = read_uleb(src, &mut q) else { pos = rec_end; continue };
            let Some(data_align) = read_sleb(src, &mut q) else { pos = rec_end; continue };
            let ra_reg = if ver == 1 {
                let Some(&b) = src.get(q) else { pos = rec_end; continue };
                q += 1;
                b as u64
            } else {
                let Some(v) = read_uleb(src, &mut q) else { pos = rec_end; continue };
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
            let Some(orig_cie) = (pos + 4).checked_sub(id as usize) else { pos = rec_end; continue };
            let Some(meta) = cies.get(&orig_cie) else { pos = rec_end; continue };
            let mut q = pos + 8;
            let Some(pc_begin) = decode_eh_ptr(src, &mut q, eh_addr, meta.fde_enc) else { pos = rec_end; continue };
            let Some(pc_range) = decode_eh_raw(src, &mut q, meta.fde_enc) else { pos = rec_end; continue };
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
        pos = rec_end;
    }
}

unsafe extern "C" {
    fn dlopen(name: *const i8, flags: i32) -> *mut c_void;
    fn dlsym(h: *mut c_void, name: *const i8) -> *mut c_void;
}

type RegisterFrameFn = unsafe extern "C" fn(*const u8);

fn register_frame_fn() -> Option<RegisterFrameFn> {
    static FN: OnceLock<Option<RegisterFrameFn>> = OnceLock::new();
    *FN.get_or_init(|| unsafe {
        let h = dlopen(b"libgcc_s.so.1\0".as_ptr() as *const i8, 0x102);
        let sym = dlsym(
            if h.is_null() { std::ptr::null_mut() } else { h },
            b"__register_frame\0".as_ptr() as *const i8,
        );
        if sym.is_null() {
            None
        } else {
            Some(std::mem::transmute::<*mut c_void, RegisterFrameFn>(sym))
        }
    })
}

struct PendingImage {
    base: u64,
    unwind_info: Option<(u64, usize)>,
    eh_frame: Option<(u64, usize)>,
}

static REGISTERED_TABLES: OnceLock<Mutex<Vec<Vec<u8>>>> = OnceLock::new();
static PENDING_IMAGES: OnceLock<Mutex<Vec<PendingImage>>> = OnceLock::new();
static HAS_PENDING: AtomicBool = AtomicBool::new(false);

/// Register `__TEXT,__unwind_info` and `__TEXT,__eh_frame` for a bound x86_64 Mach-O image
/// with host `libgcc_s.so.1` so C++ `try/catch` (`__cxa_throw`) unwinds cleanly through guest frames.
pub fn register_sections(
    arch: Arch,
    image_base: u64,
    unwind_info: Option<(u64, usize)>,
    eh_frame: Option<(u64, usize)>,
) {
    if arch != Arch::X86_64 {
        return;
    }
    if unwind_info.is_some() || eh_frame.is_some() {
        PENDING_IMAGES
            .get_or_init(|| Mutex::new(Vec::new()))
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(PendingImage {
                base: image_base,
                unwind_info,
                eh_frame,
            });
        HAS_PENDING.store(true, Ordering::Release);
        ensure_registered();
    }
}

/// Materialize and register any queued `__unwind_info` / `__eh_frame` tables with `libgcc_s`.
pub fn ensure_registered() {
    if !HAS_PENDING.load(Ordering::Acquire) {
        return;
    }
    let Some(pending_lock) = PENDING_IMAGES.get() else {
        HAS_PENDING.store(false, Ordering::Release);
        return;
    };
    let mut g = pending_lock.lock().unwrap_or_else(|e| e.into_inner());
    if g.is_empty() {
        HAS_PENDING.store(false, Ordering::Release);
        return;
    }
    let batch: Vec<PendingImage> = std::mem::take(&mut *g);
    let Some(reg) = register_frame_fn() else {
        HAS_PENDING.store(false, Ordering::Release);
        return;
    };
    let tables = REGISTERED_TABLES.get_or_init(|| Mutex::new(Vec::new()));
    let mut tg = tables.lock().unwrap_or_else(|e| e.into_inner());
    for item in batch {
        let mut eh = match item.unwind_info {
            Some((ui_addr, ui_size)) => {
                let ui = unsafe { std::slice::from_raw_parts(ui_addr as *const u8, ui_size) };
                build_eh_frame_from_unwind_info(item.base, ui).unwrap_or_default()
            }
            None => Vec::new(),
        };
        if let Some((eh_addr, eh_size)) = item.eh_frame {
            let raw = unsafe { std::slice::from_raw_parts(eh_addr as *const u8, eh_size) };
            append_relocated_eh_frame(&mut eh, eh_addr, raw);
        }
        if !eh.is_empty() {
            eh.extend_from_slice(&0u32.to_le_bytes());
            let ptr = eh.as_ptr();
            tg.push(eh);
            unsafe { reg(ptr) };
        }
    }
    if g.is_empty() {
        HAS_PENDING.store(false, Ordering::Release);
    }
}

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
}
