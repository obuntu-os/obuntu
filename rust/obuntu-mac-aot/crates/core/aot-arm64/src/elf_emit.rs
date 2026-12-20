//! Standard Linux ELF64 (`ET_DYN`, `EM_X86_64`) emitter and zero-copy reader for cached AOT artifacts.
//!
//! Emits a spec-valid Linux ELF64 shared object inspectable with `readelf`/`objdump`/`perf`,
//! carrying:
//! - `.text`        (AX) native x86_64 code
//! - `.rodata`      (A)  guest read-only segments
//! - `.data`        (AW) guest writable segments
//! - `.got.oma`     (AW) contiguous GOT slot array bound at launch
//! - `.oma.meta`    (A)  fixed binary metadata header (`OMAELF01`)
//! - `.oma.pcmap`   (A)  sorted `(guest_va: u64, native_off: u32, _pad: u32)` table
//! - `.oma.imports` (A)  pre-resolved flat import records + UTF-8 symbol pool
//! - `.oma.rebases` (A)  pre-flattened `(va: u64, target_va: u64)` rebase records
//! - `.oma.objc`    (A)  pre-indexed ObjC/Swift/mod_init section spans

use obuntu_macho::{Arch, ObjcMetadataSections};

pub const OMA_ELF_MAGIC: [u8; 8] = *b"OMAELF01";
pub const OMA_ELF_VERSION: u32 = 1;

const PAGE_ALIGN: usize = 4096;

#[derive(Debug, Clone)]
pub struct OmaImportRecord {
    pub symbol: String,
    pub dylib_ordinal: i32,
    pub bind_va: u64,
    pub addend: i64,
    pub got_slot: u32,
    pub weak: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct OmaMetaHeader {
    pub magic: [u8; 8],
    pub version: u32,
    pub source_arch: u32, // 0 = arm64, 1 = x86_64
    pub flags: u32,       // bit 0 = has_raw_xnu_syscalls
    pub preferred_base: u64,
    pub entry_va: u64,
    pub entry_native_off: u64,
    pub text_guest_va: u64,
    pub text_guest_size: u64,
    pub rodata_guest_va: u64,
    pub data_guest_va: u64,
    pub got_slot_count: u32,
    pub pcmap_count: u32,
    pub import_count: u32,
    pub rebase_count: u32,
}

impl OmaMetaHeader {
    pub const SIZE: usize = 8 + 4 * 3 + 8 * 7 + 4 * 4;

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(Self::SIZE);
        b.extend_from_slice(&self.magic);
        b.extend_from_slice(&self.version.to_le_bytes());
        b.extend_from_slice(&self.source_arch.to_le_bytes());
        b.extend_from_slice(&self.flags.to_le_bytes());
        b.extend_from_slice(&self.preferred_base.to_le_bytes());
        b.extend_from_slice(&self.entry_va.to_le_bytes());
        b.extend_from_slice(&self.entry_native_off.to_le_bytes());
        b.extend_from_slice(&self.text_guest_va.to_le_bytes());
        b.extend_from_slice(&self.text_guest_size.to_le_bytes());
        b.extend_from_slice(&self.rodata_guest_va.to_le_bytes());
        b.extend_from_slice(&self.data_guest_va.to_le_bytes());
        b.extend_from_slice(&self.got_slot_count.to_le_bytes());
        b.extend_from_slice(&self.pcmap_count.to_le_bytes());
        b.extend_from_slice(&self.import_count.to_le_bytes());
        b.extend_from_slice(&self.rebase_count.to_le_bytes());
        debug_assert_eq!(b.len(), Self::SIZE);
        b
    }

    pub fn from_bytes(b: &[u8]) -> Result<Self, String> {
        if b.len() < Self::SIZE {
            return Err("OMA metadata header too short".into());
        }
        let mut magic = [0u8; 8];
        magic.copy_from_slice(&b[0..8]);
        if magic != OMA_ELF_MAGIC {
            return Err("invalid OMAELF01 magic".into());
        }
        let u32_at = |o: usize| u32::from_le_bytes(b[o..o + 4].try_into().unwrap());
        let u64_at = |o: usize| u64::from_le_bytes(b[o..o + 8].try_into().unwrap());
        Ok(Self {
            magic,
            version: u32_at(8),
            source_arch: u32_at(12),
            flags: u32_at(16),
            preferred_base: u64_at(20),
            entry_va: u64_at(28),
            entry_native_off: u64_at(36),
            text_guest_va: u64_at(44),
            text_guest_size: u64_at(52),
            rodata_guest_va: u64_at(60),
            data_guest_va: u64_at(68),
            got_slot_count: u32_at(76),
            pcmap_count: u32_at(80),
            import_count: u32_at(84),
            rebase_count: u32_at(88),
        })
    }

    pub fn arch(&self) -> Arch {
        if self.source_arch == 0 { Arch::Arm64 } else { Arch::X86_64 }
    }
}

pub struct ElfBuildInput {
    pub meta: OmaMetaHeader,
    pub text: Vec<u8>,
    pub rodata: Vec<u8>,
    pub data: Vec<u8>,
    pub pc_map: Vec<(u64, u32)>,
    pub imports: Vec<OmaImportRecord>,
    pub rebases: Vec<(u64, u64)>,
    pub objc: ObjcMetadataSections,
}

fn align_up(v: usize, align: usize) -> usize {
    (v + align - 1) & !(align - 1)
}

fn serialize_pcmap(pc_map: &[(u64, u32)]) -> Vec<u8> {
    let mut out = Vec::with_capacity(pc_map.len() * 16);
    for &(va, off) in pc_map {
        out.extend_from_slice(&va.to_le_bytes());
        out.extend_from_slice(&off.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
    }
    out
}

fn serialize_imports(imports: &[OmaImportRecord]) -> Vec<u8> {
    // Header: count(u32), strings_off(u32)
    // Per entry (32 bytes): str_off(u32), str_len(u32), dylib_ord(i32), got_slot(u32), bind_va(u64), addend(i64)
    let table_size = 8 + imports.len() * 32;
    let mut strings = Vec::with_capacity(imports.len() * 24);
    let mut out = Vec::with_capacity(table_size + imports.len() * 24);
    out.extend_from_slice(&(imports.len() as u32).to_le_bytes());
    out.extend_from_slice(&(table_size as u32).to_le_bytes());

    for imp in imports {
        let s_off = strings.len() as u32;
        let sb = imp.symbol.as_bytes();
        strings.extend_from_slice(sb);
        let flags_ord = imp.dylib_ordinal;
        out.extend_from_slice(&s_off.to_le_bytes());
        out.extend_from_slice(&(sb.len() as u32).to_le_bytes());
        out.extend_from_slice(&flags_ord.to_le_bytes());
        out.extend_from_slice(&imp.got_slot.to_le_bytes());
        out.extend_from_slice(&imp.bind_va.to_le_bytes());
        out.extend_from_slice(&imp.addend.to_le_bytes());
    }
    out.extend_from_slice(&strings);
    out
}

fn serialize_rebases(rebases: &[(u64, u64)]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rebases.len() * 16);
    for &(addr, target) in rebases {
        out.extend_from_slice(&addr.to_le_bytes());
        out.extend_from_slice(&target.to_le_bytes());
    }
    out
}

fn serialize_objc(objc: &ObjcMetadataSections) -> Vec<u8> {
    let mut out = Vec::with_capacity(16 * 12);
    let push_opt = |buf: &mut Vec<u8>, opt: Option<(u64, u64)>| {
        let (a, s) = opt.unwrap_or((0, 0));
        buf.extend_from_slice(&a.to_le_bytes());
        buf.extend_from_slice(&s.to_le_bytes());
    };
    push_opt(&mut out, objc.classlist);
    push_opt(&mut out, objc.nlclslist);
    push_opt(&mut out, objc.catlist);
    push_opt(&mut out, objc.protolist);
    push_opt(&mut out, objc.selrefs);
    push_opt(&mut out, objc.classrefs);
    push_opt(&mut out, objc.superrefs);
    push_opt(&mut out, objc.swift5_types);
    push_opt(&mut out, objc.swift5_proto);
    push_opt(&mut out, objc.swift5_protos);
    push_opt(&mut out, objc.thread_vars);
    out.extend_from_slice(&(objc.mod_init_funcs.len() as u64).to_le_bytes());
    for &(a, s) in &objc.mod_init_funcs {
        out.extend_from_slice(&a.to_le_bytes());
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// Emit a complete, page-aligned, W^X-compliant Linux ELF64 (`ET_DYN`, `EM_X86_64`) image.
pub fn emit_elf64(input: &ElfBuildInput) -> Vec<u8> {
    let meta_bytes = input.meta.to_bytes();
    let pcmap_bytes = serialize_pcmap(&input.pc_map);
    let imports_bytes = serialize_imports(&input.imports);
    let rebases_bytes = serialize_rebases(&input.rebases);
    let objc_bytes = serialize_objc(&input.objc);
    let got_bytes = vec![0u8; (input.meta.got_slot_count as usize).max(1) * 8];

    // Section string table
    let section_names = [
        "",
        ".text",
        ".rodata",
        ".oma.meta",
        ".oma.pcmap",
        ".oma.imports",
        ".oma.rebases",
        ".oma.objc",
        ".data",
        ".got.oma",
        ".shstrtab",
    ];
    let mut shstrtab = Vec::new();
    let mut name_offs = Vec::with_capacity(section_names.len());
    for name in section_names {
        name_offs.push(shstrtab.len() as u32);
        shstrtab.extend_from_slice(name.as_bytes());
        shstrtab.push(0);
    }

    // Layout:
    // 0x0000: Elf64_Ehdr (64) + 3 * Elf64_Phdr (3*56 = 168)
    // 0x1000: PT_LOAD #0 (PF_R | PF_X): .text
    // next page: PT_LOAD #1 (PF_R): .rodata + .oma.*
    // next page: PT_LOAD #2 (PF_R | PF_W): .data + .got.oma
    // trailing: .shstrtab + Elf64_Shdr table
    let text_off = PAGE_ALIGN;
    let text_size = input.text.len();

    let ro_start = align_up(text_off + text_size.max(1), PAGE_ALIGN);
    let rodata_off = ro_start;
    let meta_off = align_up(rodata_off + input.rodata.len(), 16);
    let pcmap_off = align_up(meta_off + meta_bytes.len(), 16);
    let imports_off = align_up(pcmap_off + pcmap_bytes.len(), 16);
    let rebases_off = align_up(imports_off + imports_bytes.len(), 16);
    let objc_off = align_up(rebases_off + rebases_bytes.len(), 16);
    let ro_end = objc_off + objc_bytes.len();

    let rw_start = align_up(ro_end.max(ro_start + 1), PAGE_ALIGN);
    let data_off = rw_start;
    let got_off = align_up(data_off + input.data.len(), 16);
    let rw_end = got_off + got_bytes.len();

    let shstrtab_off = align_up(rw_end, 16);
    let shdr_off = align_up(shstrtab_off + shstrtab.len(), 8);
    let num_shdrs = section_names.len();
    let total_size = shdr_off + num_shdrs * 64;

    let mut elf = vec![0u8; total_size];

    // --- ELF64 Header (64 bytes) ---
    elf[0..4].copy_from_slice(b"\x7fELF");
    elf[4] = 2; // ELFCLASS64
    elf[5] = 1; // ELFDATA2LSB
    elf[6] = 1; // EV_CURRENT
    elf[7] = 3; // ELFOSABI_LINUX
    elf[16..18].copy_from_slice(&3u16.to_le_bytes()); // ET_DYN
    elf[18..20].copy_from_slice(&62u16.to_le_bytes()); // EM_X86_64
    elf[20..24].copy_from_slice(&1u32.to_le_bytes()); // EV_CURRENT
    let entry_vaddr = (text_off as u64) + input.meta.entry_native_off;
    elf[24..32].copy_from_slice(&entry_vaddr.to_le_bytes()); // e_entry
    elf[32..40].copy_from_slice(&64u64.to_le_bytes()); // e_phoff
    elf[40..48].copy_from_slice(&(shdr_off as u64).to_le_bytes()); // e_shoff
    elf[52..54].copy_from_slice(&64u16.to_le_bytes()); // e_ehsize
    elf[54..56].copy_from_slice(&56u16.to_le_bytes()); // e_phentsize
    elf[56..58].copy_from_slice(&3u16.to_le_bytes()); // e_phnum
    elf[58..60].copy_from_slice(&64u16.to_le_bytes()); // e_shentsize
    elf[60..62].copy_from_slice(&(num_shdrs as u16).to_le_bytes()); // e_shnum
    elf[62..64].copy_from_slice(&((num_shdrs - 1) as u16).to_le_bytes()); // e_shstrndx

    // --- 3 PT_LOAD Program Headers (strict W^X: RX, R, RW) ---
    write_phdr(&mut elf, 64, 1, 5, text_off as u64, text_off as u64, text_size as u64);
    write_phdr(&mut elf, 64 + 56, 1, 4, ro_start as u64, ro_start as u64, (ro_end - ro_start) as u64);
    write_phdr(&mut elf, 64 + 112, 1, 6, rw_start as u64, rw_start as u64, (rw_end - rw_start) as u64);

    // --- Copy section payloads ---
    elf[text_off..text_off + text_size].copy_from_slice(&input.text);
    elf[rodata_off..rodata_off + input.rodata.len()].copy_from_slice(&input.rodata);
    elf[meta_off..meta_off + meta_bytes.len()].copy_from_slice(&meta_bytes);
    elf[pcmap_off..pcmap_off + pcmap_bytes.len()].copy_from_slice(&pcmap_bytes);
    elf[imports_off..imports_off + imports_bytes.len()].copy_from_slice(&imports_bytes);
    elf[rebases_off..rebases_off + rebases_bytes.len()].copy_from_slice(&rebases_bytes);
    elf[objc_off..objc_off + objc_bytes.len()].copy_from_slice(&objc_bytes);
    elf[data_off..data_off + input.data.len()].copy_from_slice(&input.data);
    elf[got_off..got_off + got_bytes.len()].copy_from_slice(&got_bytes);
    elf[shstrtab_off..shstrtab_off + shstrtab.len()].copy_from_slice(&shstrtab);

    // --- Section Headers ---
    const SHT_PROGBITS: u32 = 1;
    const SHT_STRTAB: u32 = 3;
    const SHF_WRITE: u64 = 1;
    const SHF_ALLOC: u64 = 2;
    const SHF_EXEC: u64 = 4;

    let shdrs: [(u32, u32, u64, usize, usize, u64); 11] = [
        (name_offs[0], 0, 0, 0, 0, 0),
        (name_offs[1], SHT_PROGBITS, SHF_ALLOC | SHF_EXEC, text_off, text_size, 16),
        (name_offs[2], SHT_PROGBITS, SHF_ALLOC, rodata_off, input.rodata.len(), 16),
        (name_offs[3], SHT_PROGBITS, SHF_ALLOC, meta_off, meta_bytes.len(), 16),
        (name_offs[4], SHT_PROGBITS, SHF_ALLOC, pcmap_off, pcmap_bytes.len(), 16),
        (name_offs[5], SHT_PROGBITS, SHF_ALLOC, imports_off, imports_bytes.len(), 16),
        (name_offs[6], SHT_PROGBITS, SHF_ALLOC, rebases_off, rebases_bytes.len(), 16),
        (name_offs[7], SHT_PROGBITS, SHF_ALLOC, objc_off, objc_bytes.len(), 16),
        (name_offs[8], SHT_PROGBITS, SHF_ALLOC | SHF_WRITE, data_off, input.data.len(), 16),
        (name_offs[9], SHT_PROGBITS, SHF_ALLOC | SHF_WRITE, got_off, got_bytes.len(), 16),
        (name_offs[10], SHT_STRTAB, 0, shstrtab_off, shstrtab.len(), 1),
    ];

    for (i, &(name, ty, flags, off, sz, align)) in shdrs.iter().enumerate() {
        let base = shdr_off + i * 64;
        let addr = if (flags & SHF_ALLOC) != 0 { off as u64 } else { 0 };
        elf[base..base + 4].copy_from_slice(&name.to_le_bytes());
        elf[base + 4..base + 8].copy_from_slice(&ty.to_le_bytes());
        elf[base + 8..base + 16].copy_from_slice(&flags.to_le_bytes());
        elf[base + 16..base + 24].copy_from_slice(&addr.to_le_bytes());
        elf[base + 24..base + 32].copy_from_slice(&(off as u64).to_le_bytes());
        elf[base + 32..base + 40].copy_from_slice(&(sz as u64).to_le_bytes());
        elf[base + 48..base + 56].copy_from_slice(&align.to_le_bytes());
    }

    elf
}

fn write_phdr(buf: &mut [u8], off: usize, p_type: u32, p_flags: u32, p_off: u64, p_vaddr: u64, p_size: u64) {
    buf[off..off + 4].copy_from_slice(&p_type.to_le_bytes());
    buf[off + 4..off + 8].copy_from_slice(&p_flags.to_le_bytes());
    buf[off + 8..off + 16].copy_from_slice(&p_off.to_le_bytes());
    buf[off + 16..off + 24].copy_from_slice(&p_vaddr.to_le_bytes());
    buf[off + 24..off + 32].copy_from_slice(&p_vaddr.to_le_bytes());
    buf[off + 32..off + 40].copy_from_slice(&p_size.to_le_bytes());
    buf[off + 40..off + 48].copy_from_slice(&p_size.to_le_bytes());
    buf[off + 48..off + 56].copy_from_slice(&(PAGE_ALIGN as u64).to_le_bytes());
}

/// Parsed view of an emitted `.aot.elf` artifact for fast launch-time loading.
#[derive(Debug)]
pub struct ParsedAotElf<'a> {
    pub meta: OmaMetaHeader,
    pub text: &'a [u8],
    pub rodata: &'a [u8],
    pub data: &'a [u8],
    pub pcmap_raw: &'a [u8],
    pub imports: Vec<OmaImportRecord>,
    pub rebases: Vec<(u64, u64)>,
}

impl<'a> ParsedAotElf<'a> {
    pub fn parse(elf: &'a [u8]) -> Result<Self, String> {
        if elf.len() < 64 || &elf[0..4] != b"\x7fELF" {
            return Err("not an ELF64 file".into());
        }
        let shoff = u64::from_le_bytes(elf[40..48].try_into().unwrap()) as usize;
        let shnum = u16::from_le_bytes(elf[60..62].try_into().unwrap()) as usize;
        let shstrndx = u16::from_le_bytes(elf[62..64].try_into().unwrap()) as usize;
        if shoff + shnum * 64 > elf.len() || shstrndx >= shnum {
            return Err("corrupt ELF section header table".into());
        }
        let str_sh = shoff + shstrndx * 64;
        let str_off = u64::from_le_bytes(elf[str_sh + 24..str_sh + 32].try_into().unwrap()) as usize;
        let str_sz = u64::from_le_bytes(elf[str_sh + 32..str_sh + 40].try_into().unwrap()) as usize;
        let shstr = elf.get(str_off..str_off + str_sz).ok_or("corrupt .shstrtab")?;

        let mut sections = std::collections::HashMap::<&str, &'a [u8]>::new();
        for i in 0..shnum {
            let b = shoff + i * 64;
            let name_i = u32::from_le_bytes(elf[b..b + 4].try_into().unwrap()) as usize;
            let off = u64::from_le_bytes(elf[b + 24..b + 32].try_into().unwrap()) as usize;
            let sz = u64::from_le_bytes(elf[b + 32..b + 40].try_into().unwrap()) as usize;
            if let Some(sub) = shstr.get(name_i..) {
                let end = sub.iter().position(|&c| c == 0).unwrap_or(sub.len());
                if let Ok(name) = std::str::from_utf8(&sub[..end]) {
                    if let Some(payload) = elf.get(off..off + sz) {
                        sections.insert(name, payload);
                    }
                }
            }
        }

        let meta_raw = sections.get(".oma.meta").ok_or("missing .oma.meta")?;
        let meta = OmaMetaHeader::from_bytes(meta_raw)?;
        let text = sections.get(".text").copied().unwrap_or(&[]);
        let rodata = sections.get(".rodata").copied().unwrap_or(&[]);
        let data = sections.get(".data").copied().unwrap_or(&[]);
        let pcmap_raw = sections.get(".oma.pcmap").copied().unwrap_or(&[]);

        let imports = deserialize_imports(sections.get(".oma.imports").copied().unwrap_or(&[]));
        let rebases = deserialize_rebases(sections.get(".oma.rebases").copied().unwrap_or(&[]));

        Ok(Self {
            meta,
            text,
            rodata,
            data,
            pcmap_raw,
            imports,
            rebases,
        })
    }
}

fn deserialize_imports(raw: &[u8]) -> Vec<OmaImportRecord> {
    if raw.len() < 8 {
        return Vec::new();
    }
    let count = u32::from_le_bytes(raw[0..4].try_into().unwrap()) as usize;
    let strings_off = u32::from_le_bytes(raw[4..8].try_into().unwrap()) as usize;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let o = 8 + i * 32;
        if o + 32 > raw.len() {
            break;
        }
        let s_off = u32::from_le_bytes(raw[o..o + 4].try_into().unwrap()) as usize;
        let s_len = u32::from_le_bytes(raw[o + 4..o + 8].try_into().unwrap()) as usize;
        let ord = i32::from_le_bytes(raw[o + 8..o + 12].try_into().unwrap());
        let got_slot = u32::from_le_bytes(raw[o + 12..o + 16].try_into().unwrap());
        let bind_va = u64::from_le_bytes(raw[o + 16..o + 24].try_into().unwrap());
        let addend = i64::from_le_bytes(raw[o + 24..o + 32].try_into().unwrap());
        let sym = raw
            .get(strings_off + s_off..strings_off + s_off + s_len)
            .map(|s| String::from_utf8_lossy(s).into_owned())
            .unwrap_or_default();
        out.push(OmaImportRecord {
            symbol: sym,
            dylib_ordinal: ord,
            bind_va,
            addend,
            got_slot,
            weak: false,
        });
    }
    out
}

fn deserialize_rebases(raw: &[u8]) -> Vec<(u64, u64)> {
    let count = raw.len() / 16;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let o = i * 16;
        let a = u64::from_le_bytes(raw[o..o + 8].try_into().unwrap());
        let t = u64::from_le_bytes(raw[o + 8..o + 16].try_into().unwrap());
        out.push((a, t));
    }
    out
}
