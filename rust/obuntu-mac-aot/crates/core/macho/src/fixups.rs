//! Complete `LC_DYLD_CHAINED_FIXUPS`, `LC_DYLD_INFO(_ONLY)` rebase/bind bytecode,
//! and `__TEXT,__stubs` indirect symbol pre-analyzer for install-time AOT binding.

use crate::exports::{read_sleb128, read_uleb128};
use crate::parser::{
    MachOImage, S_LAZY_SYMBOL_POINTERS, S_NON_LAZY_SYMBOL_POINTERS, S_SYMBOL_STUBS,
};
use crate::Arch;
use crate::{read_cstr, read_u16_le, read_u32_le, read_u64_le, MachoError, Result};

const DYLD_CHAINED_IMPORT: u32 = 1;
const DYLD_CHAINED_IMPORT_ADDEND: u32 = 2;
const DYLD_CHAINED_IMPORT_ADDEND64: u32 = 3;

const DYLD_CHAINED_PTR_ARM64E: u16 = 1;
const DYLD_CHAINED_PTR_64: u16 = 2;
const DYLD_CHAINED_PTR_64_OFFSET: u16 = 6;
const DYLD_CHAINED_PTR_ARM64E_KERNEL: u16 = 7;
const DYLD_CHAINED_PTR_ARM64E_USERLAND: u16 = 9;
const DYLD_CHAINED_PTR_ARM64E_USERLAND24: u16 = 12;

const DYLD_CHAINED_PTR_START_NONE: u16 = 0xffff;
const DYLD_CHAINED_PTR_START_MULTI: u16 = 0x8000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindKind {
    Regular,
    Weak,
    Lazy,
    Chained,
}

#[derive(Debug, Clone)]
pub struct BindEntry {
    pub symbol: String,
    pub dylib_ordinal: i32,
    pub address: u64,
    pub addend: i64,
    pub kind: BindKind,
    pub weak_import: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct RebaseEntry {
    pub address: u64,
    pub target_va: u64,
}

#[derive(Debug, Clone)]
pub struct StubMapping {
    pub stub_va: u64,
    pub stub_size: u32,
    pub symbol: String,
    pub got_va: Option<u64>,
}

#[derive(Debug, Clone, Default)]
pub struct FixupAnalysis {
    pub binds: Vec<BindEntry>,
    pub rebases: Vec<RebaseEntry>,
    pub stubs: Vec<StubMapping>,
    without_inner: bool,
}
impl FixupAnalysis {
    fn rebase(&mut self, address: u64, target_va: u64) {
        if !self.without_inner {
            self.rebases.push(RebaseEntry { address, target_va });
        }
    }
}

/// Perform full install-time fixup extraction: chained fixups OR dyld opcodes + stub table analysis.
pub fn analyze_fixups(img: &MachOImage, data: &[u8]) -> Result<FixupAnalysis> {
    analyze_fixups_with(img, data, true)
}
/// The same, with or without the addresses inside the library itself.
pub fn analyze_fixups_with(img: &MachOImage, data: &[u8], inner: bool) -> Result<FixupAnalysis> {
    let mut out = FixupAnalysis { without_inner: !inner, ..Default::default() };
    if let Some((off, size)) = img.chained_fixups {
        parse_chained_fixups(img, data, off as usize, size as usize, &mut out)?;
    } else if let Some(info) = img.dyld_info {
        if inner {
            parse_dyld_rebases(img, data, info.rebase_off as usize, info.rebase_size as usize, &mut out);
        }
        parse_dyld_binds(img, data, info.bind_off as usize, info.bind_size as usize, BindKind::Regular, &mut out);
        parse_dyld_binds(img, data, info.weak_bind_off as usize, info.weak_bind_size as usize, BindKind::Weak, &mut out);
        parse_dyld_binds(img, data, info.lazy_bind_off as usize, info.lazy_bind_size as usize, BindKind::Lazy, &mut out);
    }
    analyze_stubs(img, data, &mut out);
    Ok(out)
}

#[derive(Debug)]
struct ChainedImport {
    name: String,
    lib_ordinal: i32,
    weak: bool,
    addend: i64,
}

fn parse_chained_fixups(
    img: &MachOImage,
    data: &[u8],
    base_off: usize,
    size: usize,
    out: &mut FixupAnalysis,
) -> Result<()> {
    let region = data.get(base_off..base_off.saturating_add(size)).ok_or(MachoError::TooShort {
        need: base_off + size,
        have: data.len(),
    })?;
    if region.len() < 28 {
        return Err(MachoError::CorruptFixups("chained fixups header too small".into()));
    }
    let starts_offset = read_u32_le(region, 4)? as usize;
    let imports_offset = read_u32_le(region, 8)? as usize;
    let symbols_offset = read_u32_le(region, 12)? as usize;
    let imports_count = read_u32_le(region, 16)? as usize;
    let imports_format = read_u32_le(region, 20)?;

    let mut imports = Vec::with_capacity(imports_count);
    let syms = region.get(symbols_offset..).unwrap_or(&[]);
    for i in 0..imports_count {
        match imports_format {
            DYLD_CHAINED_IMPORT => {
                let raw = read_u32_le(region, imports_offset + i * 4)?;
                let lib_ordinal = (raw & 0xff) as i8 as i32;
                let weak = ((raw >> 8) & 1) != 0;
                let name_off = (raw >> 9) as usize;
                let name = syms.get(name_off..).map(read_cstr).unwrap_or_default();
                imports.push(ChainedImport {
                    name,
                    lib_ordinal,
                    weak,
                    addend: 0,
                });
            }
            DYLD_CHAINED_IMPORT_ADDEND => {
                let raw = read_u32_le(region, imports_offset + i * 8)?;
                let addend = read_u32_le(region, imports_offset + i * 8 + 4)? as i32 as i64;
                let lib_ordinal = (raw & 0xff) as i8 as i32;
                let weak = ((raw >> 8) & 1) != 0;
                let name_off = (raw >> 9) as usize;
                let name = syms.get(name_off..).map(read_cstr).unwrap_or_default();
                imports.push(ChainedImport {
                    name,
                    lib_ordinal,
                    weak,
                    addend,
                });
            }
            DYLD_CHAINED_IMPORT_ADDEND64 => {
                let raw = read_u64_le(region, imports_offset + i * 16)?;
                let addend = read_u64_le(region, imports_offset + i * 16 + 8)? as i64;
                let lib_ordinal = (raw & 0xffff) as i16 as i32;
                let weak = ((raw >> 16) & 1) != 0;
                let name_off = ((raw >> 32) & 0xffff_ffff) as usize;
                let name = syms.get(name_off..).map(read_cstr).unwrap_or_default();
                imports.push(ChainedImport {
                    name,
                    lib_ordinal,
                    weak,
                    addend,
                });
            }
            other => {
                return Err(MachoError::CorruptFixups(format!(
                    "unsupported chained imports format {other}"
                )));
            }
        }
    }

    if starts_offset + 4 > region.len() {
        return Ok(());
    }
    let seg_count = read_u32_le(region, starts_offset)? as usize;
    let preferred_base = img.preferred_base();

    for seg_idx in 0..seg_count {
        let seg_info_rel = read_u32_le(region, starts_offset + 4 + seg_idx * 4)? as usize;
        if seg_info_rel == 0 {
            continue;
        }
        let s_off = starts_offset + seg_info_rel;
        if s_off + 22 > region.len() {
            continue;
        }
        let page_size = read_u16_le(region, s_off + 4)? as u64;
        let pointer_format = read_u16_le(region, s_off + 6)?;
        let segment_offset = read_u64_le(region, s_off + 8)?;
        let page_count = read_u16_le(region, s_off + 20)? as usize;

        for page_idx in 0..page_count {
            let page_start = read_u16_le(region, s_off + 22 + page_idx * 2)?;
            if page_start == DYLD_CHAINED_PTR_START_NONE {
                continue;
            }
            if (page_start & DYLD_CHAINED_PTR_START_MULTI) != 0 {
                // Multi-chain overflow array
                let mut overflow_idx = (page_start & !DYLD_CHAINED_PTR_START_MULTI) as usize;
                loop {
                    let entry = read_u16_le(region, s_off + 22 + overflow_idx * 2)?;
                    let done = (entry & 0x8000) != 0;
                    let chain_off = (entry & 0x7fff) as u64;
                    walk_chain(
                        img,
                        data,
                        preferred_base,
                        segment_offset + (page_idx as u64) * page_size + chain_off,
                        pointer_format,
                        &imports,
                        out,
                    );
                    if done {
                        break;
                    }
                    overflow_idx += 1;
                }
            } else {
                walk_chain(
                    img,
                    data,
                    preferred_base,
                    segment_offset + (page_idx as u64) * page_size + (page_start as u64),
                    pointer_format,
                    &imports,
                    out,
                );
            }
        }
    }
    Ok(())
}

/// Follows a chain from `vm_off`, an offset from where the image is loaded. Segments with
/// more memory than file contents put later ones at other offsets in the file.
fn walk_chain(
    img: &MachOImage,
    data: &[u8],
    preferred_base: u64,
    mut vm_off: u64,
    pointer_format: u16,
    imports: &[ChainedImport],
    out: &mut FixupAnalysis,
) {
    let stride: u64 = match pointer_format {
        DYLD_CHAINED_PTR_ARM64E
        | DYLD_CHAINED_PTR_ARM64E_USERLAND
        | DYLD_CHAINED_PTR_ARM64E_USERLAND24 => 8,
        _ => 4,
    };
    let mut guard = 0usize;
    let holds = |s: &crate::parser::Segment, va: u64| va >= s.vmaddr && va - s.vmaddr + 8 <= s.filesize;
    let mut here: Option<&crate::parser::Segment> = None;
    while guard < 65_536 {
        guard += 1;
        let va = preferred_base.wrapping_add(vm_off);
        // A chain seldom leaves its segment.
        let Some(seg) = here.filter(|s| holds(s, va)).or_else(|| img.segments.iter().find(|s| holds(s, va))) else {
            break;
        };
        here = Some(seg);
        let Ok(raw) = read_u64_le(data, (seg.fileoff + (va - seg.vmaddr)) as usize) else {
            break;
        };
        let next: u64;

        match pointer_format {
            DYLD_CHAINED_PTR_64 | DYLD_CHAINED_PTR_64_OFFSET => {
                let is_bind = ((raw >> 63) & 1) != 0;
                next = (raw >> 51) & 0xfff;
                if is_bind {
                    let ordinal = (raw & 0x00ff_ffff) as usize;
                    let inline_addend = ((raw >> 24) & 0xff) as i64;
                    if let Some(imp) = imports.get(ordinal) {
                        out.binds.push(BindEntry {
                            symbol: imp.name.clone(),
                            dylib_ordinal: imp.lib_ordinal,
                            address: va,
                            addend: imp.addend + inline_addend,
                            kind: BindKind::Chained,
                            weak_import: imp.weak,
                        });
                    }
                } else {
                    let target = raw & 0x000f_ffff_ffff; // 36 bits
                    let high8 = (raw >> 36) & 0xff;
                    let target_va = if pointer_format == DYLD_CHAINED_PTR_64_OFFSET {
                        preferred_base.wrapping_add(target) | (high8 << 56)
                    } else {
                        target | (high8 << 56)
                    };
                    out.rebase(va, target_va);
                }
            }
            DYLD_CHAINED_PTR_ARM64E
            | DYLD_CHAINED_PTR_ARM64E_KERNEL
            | DYLD_CHAINED_PTR_ARM64E_USERLAND
            | DYLD_CHAINED_PTR_ARM64E_USERLAND24 => {
                let is_auth = ((raw >> 63) & 1) != 0;
                let is_bind = ((raw >> 62) & 1) != 0;
                next = (raw >> 51) & 0x7ff;
                if is_bind {
                    let ordinal = if pointer_format == DYLD_CHAINED_PTR_ARM64E_USERLAND24 {
                        (raw & 0x00ff_ffff) as usize
                    } else {
                        (raw & 0xffff) as usize
                    };
                    if let Some(imp) = imports.get(ordinal) {
                        out.binds.push(BindEntry {
                            symbol: imp.name.clone(),
                            dylib_ordinal: imp.lib_ordinal,
                            address: va,
                            addend: imp.addend,
                            kind: BindKind::Chained,
                            weak_import: imp.weak,
                        });
                    }
                } else if is_auth {
                    let target = raw & 0xffff_ffff;
                    out.rebase(va, preferred_base.wrapping_add(target));
                } else {
                    let target = raw & 0x07ff_ffff_ffff; // 43 bits
                    let target_va = if pointer_format == DYLD_CHAINED_PTR_ARM64E {
                        target
                    } else {
                        preferred_base.wrapping_add(target)
                    };
                    out.rebase(va, target_va);
                }
            }
            _ => break,
        }

        if next == 0 {
            break;
        }
        vm_off = vm_off.wrapping_add(next * stride);
    }
}

fn parse_dyld_rebases(
    img: &MachOImage,
    data: &[u8],
    off: usize,
    size: usize,
    out: &mut FixupAnalysis,
) {
    let Some(stream) = data.get(off..off.saturating_add(size)) else {
        return;
    };
    let mut cur = 0usize;
    let mut seg_idx = 0usize;
    let mut seg_off = 0u64;
    while cur < stream.len() {
        let byte = stream[cur];
        cur += 1;
        let opcode = byte & 0xf0;
        let imm = (byte & 0x0f) as u64;
        match opcode {
            0x00 => break, // DONE
            0x10 => {}     // SET_TYPE_IMM
            0x20 => {
                seg_idx = imm as usize;
                seg_off = read_uleb128(stream, &mut cur);
            }
            0x30 => {
                seg_off = seg_off.wrapping_add(read_uleb128(stream, &mut cur));
            }
            0x40 => {
                seg_off = seg_off.wrapping_add(imm * 8);
            }
            0x50 => {
                for _ in 0..imm {
                    emit_rebase(img, data, seg_idx, seg_off, out);
                    seg_off = seg_off.wrapping_add(8);
                }
            }
            0x60 => {
                let count = read_uleb128(stream, &mut cur);
                for _ in 0..count {
                    emit_rebase(img, data, seg_idx, seg_off, out);
                    seg_off = seg_off.wrapping_add(8);
                }
            }
            0x70 => {
                let skip = read_uleb128(stream, &mut cur);
                emit_rebase(img, data, seg_idx, seg_off, out);
                seg_off = seg_off.wrapping_add(8u64.wrapping_add(skip));
            }
            0x80 => {
                let count = read_uleb128(stream, &mut cur);
                let skip = read_uleb128(stream, &mut cur);
                for _ in 0..count {
                    emit_rebase(img, data, seg_idx, seg_off, out);
                    seg_off = seg_off.wrapping_add(8u64.wrapping_add(skip));
                }
            }
            _ => break,
        }
    }
}

fn emit_rebase(
    img: &MachOImage,
    data: &[u8],
    seg_idx: usize,
    seg_off: u64,
    out: &mut FixupAnalysis,
) {
    if let Some(seg) = img.segments.get(seg_idx) {
        let va = seg.vmaddr.wrapping_add(seg_off);
        let file_off = seg.fileoff.wrapping_add(seg_off) as usize;
        if let Ok(target_va) = read_u64_le(data, file_off) {
            out.rebase(va, target_va);
        }
    }
}

fn parse_dyld_binds(
    img: &MachOImage,
    data: &[u8],
    off: usize,
    size: usize,
    kind: BindKind,
    out: &mut FixupAnalysis,
) {
    let Some(stream) = data.get(off..off.saturating_add(size)) else {
        return;
    };
    let mut cur = 0usize;
    let mut lib_ordinal = 0i32;
    let mut symbol = String::new();
    let mut weak_import = false;
    let mut addend = 0i64;
    let mut seg_idx = 0usize;
    let mut seg_off = 0u64;

    while cur < stream.len() {
        let byte = stream[cur];
        cur += 1;
        let opcode = byte & 0xf0;
        let imm = byte & 0x0f;
        match opcode {
            0x00 => {
                if kind == BindKind::Lazy {
                    continue;
                }
                break;
            }
            0x10 => lib_ordinal = imm as i32,
            0x20 => lib_ordinal = read_uleb128(stream, &mut cur) as i32,
            0x30 => {
                lib_ordinal = if imm == 0 {
                    0
                } else {
                    (imm as i8 | -16i8) as i32
                };
            }
            0x40 => {
                weak_import = (imm & 1) != 0;
                let start = cur;
                while cur < stream.len() && stream[cur] != 0 {
                    cur += 1;
                }
                symbol = String::from_utf8_lossy(&stream[start..cur]).into_owned();
                if cur < stream.len() {
                    cur += 1;
                }
            }
            0x50 => {} // SET_TYPE_IMM
            0x60 => addend = read_sleb128(stream, &mut cur),
            0x70 => {
                seg_idx = imm as usize;
                seg_off = read_uleb128(stream, &mut cur);
            }
            0x80 => seg_off = seg_off.wrapping_add(read_uleb128(stream, &mut cur)),
            0x90 => {
                emit_bind(img, seg_idx, seg_off, &symbol, lib_ordinal, addend, kind, weak_import, out);
                seg_off = seg_off.wrapping_add(8);
            }
            0xa0 => {
                let skip = read_uleb128(stream, &mut cur);
                emit_bind(img, seg_idx, seg_off, &symbol, lib_ordinal, addend, kind, weak_import, out);
                seg_off = seg_off.wrapping_add(8u64.wrapping_add(skip));
            }
            0xb0 => {
                emit_bind(img, seg_idx, seg_off, &symbol, lib_ordinal, addend, kind, weak_import, out);
                seg_off = seg_off.wrapping_add(8 + (imm as u64) * 8);
            }
            0xc0 => {
                let count = read_uleb128(stream, &mut cur);
                let skip = read_uleb128(stream, &mut cur);
                for _ in 0..count {
                    emit_bind(img, seg_idx, seg_off, &symbol, lib_ordinal, addend, kind, weak_import, out);
                    seg_off = seg_off.wrapping_add(8u64.wrapping_add(skip));
                }
            }
            _ => break,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_bind(
    img: &MachOImage,
    seg_idx: usize,
    seg_off: u64,
    symbol: &str,
    dylib_ordinal: i32,
    addend: i64,
    kind: BindKind,
    weak_import: bool,
    out: &mut FixupAnalysis,
) {
    if let Some(seg) = img.segments.get(seg_idx) {
        out.binds.push(BindEntry {
            symbol: symbol.to_owned(),
            dylib_ordinal,
            address: seg.vmaddr.wrapping_add(seg_off),
            addend,
            kind,
            weak_import,
        });
    }
}

/// What each arm64 stub does, from its instructions: it loads an address from a slot and goes
/// there. The table of stubs is not to be relied on, because a Mac has no use for it; Go's linker
/// gives a wrong size there.
fn read_arm64_stubs(img: &MachOImage, data: &[u8], out: &mut FixupAnalysis) {
    let slots: std::collections::HashMap<u64, &str> = out.binds.iter().map(|b| (b.address, b.symbol.as_str())).collect();
    let mut found = Vec::new();
    for sec in img.segments.iter().flat_map(|s| &s.sections).filter(|s| s.section_type() == S_SYMBOL_STUBS) {
        let mut known = [None::<u64>; 32];
        let mut from = sec.addr;
        for at in (0..sec.size).step_by(4) {
            let Ok(w) = read_u32_le(data, sec.offset as usize + at as usize) else { break };
            let pc = sec.addr + at;
            let (rd, rn) = ((w & 31) as usize, (w >> 5 & 31) as usize);
            if w & 0x1f00_0000 == 0x1000_0000 {
                // adr, adrp
                let distance = ((w as i32) << 8 >> 13) as i64 * 4 + (w >> 29 & 3) as i64;
                known[rd] = Some(if w >> 31 != 0 { (pc & !0xfff).wrapping_add_signed(distance << 12) } else { pc.wrapping_add_signed(distance) });
            } else if w & 0xffc0_0000 == 0x9100_0000 {
                known[rd] = known[rn].map(|v| v + (w >> 10 & 0xfff) as u64);
            } else if w & 0xffc0_0000 == 0xf940_0000 {
                // The slot, and what is in it is where this goes.
                known[rd] = known[rn].map(|v| v + (w >> 10 & 0xfff) as u64 * 8);
            } else if w & 0xfe1f_f000 == 0xd61f_0000 || w & 0xfeff_f000 == 0xd61f_0000 {
                // br, braa
                if let Some((slot, symbol)) = known[rn].and_then(|v| Some((v, *slots.get(&v)?))) {
                    found.push(StubMapping { stub_va: from, stub_size: (pc + 4 - from) as u32, got_va: Some(slot), symbol: symbol.to_owned() });
                }
                (known, from) = ([None; 32], pc + 4);
            }
        }
    }
    out.stubs = found;
}

/// Map `__TEXT,__stubs` entries directly to their imported symbol names using the indirect symbol table
/// (and fallback to matching GOT/lazy-pointer binds).
fn analyze_stubs(img: &MachOImage, data: &[u8], out: &mut FixupAnalysis) {
    if img.arch == Arch::Arm64 {
        read_arm64_stubs(img, data, out);
        if !out.stubs.is_empty() {
            return;
        }
    }
    if let Some((ind_off, ind_count)) = img.indirect_symtab {
        let syms = img.parse_symtab(data);
        if !syms.is_empty() {
            // Build symbol -> GOT VA lookup from parsed binds + indirect pointer sections.
            let mut got_by_sym = std::collections::HashMap::<String, u64>::new();
            for b in &out.binds {
                got_by_sym.entry(b.symbol.clone()).or_insert(b.address);
            }
            for seg in &img.segments {
                for sec in &seg.sections {
                    let stype = sec.section_type();
                    if stype == S_NON_LAZY_SYMBOL_POINTERS || stype == S_LAZY_SYMBOL_POINTERS {
                        let count = (sec.size / 8) as usize;
                        let base_idx = sec.reserved1 as usize;
                        for i in 0..count {
                            if base_idx + i >= ind_count as usize {
                                break;
                            }
                            let Ok(sym_idx) = read_u32_le(data, ind_off as usize + (base_idx + i) * 4) else {
                                break;
                            };
                            if let Some(sym) = syms.get(sym_idx as usize) {
                                got_by_sym
                                    .entry(sym.name.clone())
                                    .or_insert(sec.addr + (i as u64) * 8);
                            }
                        }
                    }
                }
            }

            for seg in &img.segments {
                for sec in &seg.sections {
                    if sec.section_type() != S_SYMBOL_STUBS || sec.reserved2 == 0 {
                        continue;
                    }
                    let stride = sec.reserved2 as u64;
                    let count = (sec.size / stride) as usize;
                    let base_idx = sec.reserved1 as usize;
                    for i in 0..count {
                        if base_idx + i >= ind_count as usize {
                            break;
                        }
                        let Ok(sym_idx) = read_u32_le(data, ind_off as usize + (base_idx + i) * 4) else {
                            break;
                        };
                        if let Some(sym) = syms.get(sym_idx as usize) {
                            if !sym.name.is_empty() {
                                out.stubs.push(StubMapping {
                                    stub_va: sec.addr + (i as u64) * stride,
                                    stub_size: sec.reserved2,
                                    got_va: got_by_sym.get(&sym.name).copied(),
                                    symbol: sym.name.clone(),
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    // Fallback for stripped Mach-O binaries without LC_DYSYMTAB indirect symtab:
    // resolve ARM64 (`ADRP x16; LDR x16, [x16, #off]; BR x16`) and x86_64 (`JMP [rip+disp32]`)
    // directly from `__TEXT,__stubs` against `out.binds` GOT addresses!
    if out.stubs.is_empty() && !out.binds.is_empty() {
        let mut bind_by_va = std::collections::HashMap::<u64, &str>::new();
        for b in &out.binds {
            bind_by_va.insert(b.address, b.symbol.as_str());
        }
        for seg in &img.segments {
            for sec in &seg.sections {
                if sec.section_type() != S_SYMBOL_STUBS || sec.reserved2 == 0 {
                    continue;
                }
                let stride = sec.reserved2 as usize;
                let count = (sec.size as usize) / stride;
                for i in 0..count {
                    let foff = (sec.offset as usize) + i * stride;
                    let sva = sec.addr + (i * stride) as u64;
                    let got_va = if stride >= 12 && foff + 12 <= data.len() {
                        if let (Ok(w0), Ok(w1)) = (read_u32_le(data, foff), read_u32_le(data, foff + 4)) {
                            if (w0 & 0x9f00_001f) == 0x9000_0010 && (w1 & 0xffc0_03ff) == 0xf940_0210 {
                                let immlo = ((w0 >> 29) & 3) as i64;
                                let immhi = ((w0 >> 5) & 0x7ffff) as i64;
                                let mut pages = (immhi << 2) | immlo;
                                if (pages & (1 << 20)) != 0 { pages |= !0x1f_ffff; }
                                let page = ((sva & !0xfff) as i64).wrapping_add(pages << 12) as u64;
                                let off = (((w1 >> 10) & 0xfff) as u64) * 8;
                                Some(page.wrapping_add(off))
                            } else { None }
                        } else { None }
                    } else if stride >= 6 && foff + 6 <= data.len() && data[foff] == 0xff && data[foff + 1] == 0x25 {
                        read_u32_le(data, foff + 2).ok().map(|d| (sva + 6).wrapping_add(d as i32 as i64 as u64))
                    } else {
                        None
                    };
                    if let Some(gva) = got_va {
                        if let Some(&sym) = bind_by_va.get(&gva) {
                            out.stubs.push(StubMapping {
                                stub_va: sva,
                                stub_size: sec.reserved2,
                                got_va: Some(gva),
                                symbol: sym.to_owned(),
                            });
                        }
                    }
                }
            }
        }
    }
}
