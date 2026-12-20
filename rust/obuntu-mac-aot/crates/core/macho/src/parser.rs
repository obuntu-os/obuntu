//! Complete 64-bit Mach-O header, segment, section, load command, and symbol-table parser.

use crate::{read_cstr, read_u16_le, read_u32_le, read_u64_le, MachoError, Result};

pub const MH_MAGIC_64: u32 = 0xfeed_facf;
pub const CPU_TYPE_X86_64: u32 = 0x0100_0007;
pub const CPU_TYPE_ARM64: u32 = 0x0100_000c;
pub const CPU_SUBTYPE_ARM64E: u32 = 2;

pub const MH_EXECUTE: u32 = 0x2;
pub const MH_DYLIB: u32 = 0x6;
pub const MH_BUNDLE: u32 = 0x8;

const LC_SEGMENT_64: u32 = 0x19;
const LC_SYMTAB: u32 = 0x02;
const LC_UNIXTHREAD: u32 = 0x05;
const LC_DYSYMTAB: u32 = 0x0b;
const LC_LOAD_DYLIB: u32 = 0x0c;
const LC_ID_DYLIB: u32 = 0x0d;
const LC_LOAD_WEAK_DYLIB: u32 = 0x8000_0018;
const LC_RPATH: u32 = 0x8000_001c;
const LC_REEXPORT_DYLIB: u32 = 0x8000_001f;
const LC_LAZY_LOAD_DYLIB: u32 = 0x20;
const LC_LOAD_UPWARD_DYLIB: u32 = 0x8000_0023;
const LC_DYLD_INFO: u32 = 0x22;
const LC_DYLD_INFO_ONLY: u32 = 0x8000_0022;
const LC_ENCRYPTION_INFO: u32 = 0x21;
const LC_ENCRYPTION_INFO_64: u32 = 0x2c;
const LC_UUID: u32 = 0x1b;
const LC_VERSION_MIN_MACOSX: u32 = 0x24;
const LC_FUNCTION_STARTS: u32 = 0x26;
const LC_MAIN: u32 = 0x8000_0028;
const LC_BUILD_VERSION: u32 = 0x32;
const LC_DYLD_EXPORTS_TRIE: u32 = 0x8000_0033;
const LC_DYLD_CHAINED_FIXUPS: u32 = 0x8000_0034;

pub const S_SYMBOL_STUBS: u32 = 0x8;
pub const S_NON_LAZY_SYMBOL_POINTERS: u32 = 0x6;
pub const S_LAZY_SYMBOL_POINTERS: u32 = 0x7;
pub const S_MOD_INIT_FUNC_POINTERS: u32 = 0x9;
pub const S_THREAD_LOCAL_VARIABLES: u32 = 0x13;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arch {
    Arm64,
    X86_64,
}

impl Arch {
    pub fn from_cpu_type(cpu: u32) -> Option<Self> {
        match cpu {
            CPU_TYPE_ARM64 => Some(Self::Arm64),
            CPU_TYPE_X86_64 => Some(Self::X86_64),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Arm64 => "arm64",
            Self::X86_64 => "x86_64",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Section {
    pub sectname: String,
    pub segname: String,
    pub addr: u64,
    pub size: u64,
    pub offset: u32,
    pub align: u32,
    pub flags: u32,
    pub reserved1: u32,
    pub reserved2: u32,
}

impl Section {
    #[inline]
    pub fn section_type(&self) -> u32 {
        self.flags & 0xff
    }
}

#[derive(Debug, Clone)]
pub struct Segment {
    pub name: String,
    pub vmaddr: u64,
    pub vmsize: u64,
    pub fileoff: u64,
    pub filesize: u64,
    pub maxprot: u32,
    pub initprot: u32,
    pub sections: Vec<Section>,
}

#[derive(Debug, Clone)]
pub struct DylibDep {
    pub path: String,
    pub weak: bool,
    pub reexport: bool,
    pub upward: bool,
}

#[derive(Debug, Clone)]
pub struct SymtabEntry {
    pub name: String,
    pub n_type: u8,
    pub n_sect: u8,
    pub n_desc: u16,
    pub n_value: u64,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct DyldInfoOffsets {
    pub rebase_off: u32,
    pub rebase_size: u32,
    pub bind_off: u32,
    pub bind_size: u32,
    pub weak_bind_off: u32,
    pub weak_bind_size: u32,
    pub lazy_bind_off: u32,
    pub lazy_bind_size: u32,
    pub export_off: u32,
    pub export_size: u32,
}

#[derive(Debug, Clone, Default)]
pub struct ObjcMetadataSections {
    pub classlist: Option<(u64, u64)>,
    pub nlclslist: Option<(u64, u64)>,
    pub catlist: Option<(u64, u64)>,
    pub protolist: Option<(u64, u64)>,
    pub selrefs: Option<(u64, u64)>,
    pub classrefs: Option<(u64, u64)>,
    pub superrefs: Option<(u64, u64)>,
    pub swift5_types: Option<(u64, u64)>,
    pub swift5_proto: Option<(u64, u64)>,
    pub swift5_protos: Option<(u64, u64)>,
    pub mod_init_funcs: Vec<(u64, u64)>,
    pub init_offsets: Vec<(u64, u64)>,
    pub thread_vars: Option<(u64, u64)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EncryptionInfo {
    pub cryptoff: u32,
    pub cryptsize: u32,
    pub cryptid: u32,
}

impl EncryptionInfo {
    /// True when the Mach-O `__TEXT` payload is encrypted with Apple FairPlay DRM.
    #[inline]
    pub fn is_encrypted(self) -> bool {
        self.cryptid != 0 && self.cryptsize > 0
    }
}

#[derive(Debug, Clone)]
pub struct MachOImage {
    pub arch: Arch,
    pub cpu_subtype: u32,
    pub filetype: u32,
    pub flags: u32,
    pub uuid: Option<[u8; 16]>,
    pub min_macos: Option<String>,
    pub install_name: Option<String>,
    pub entryoff: Option<u64>,
    pub entry_va: Option<u64>,
    pub encryption_info: Option<EncryptionInfo>,
    pub segments: Vec<Segment>,
    pub dylibs: Vec<DylibDep>,
    pub rpaths: Vec<String>,
    pub dyld_info: Option<DyldInfoOffsets>,
    pub chained_fixups: Option<(u32, u32)>,
    pub exports_trie: Option<(u32, u32)>,
    pub function_starts: Option<(u32, u32)>,
    pub symtab: Option<(u32, u32, u32, u32)>,
    pub indirect_symtab: Option<(u32, u32)>,
    pub objc: ObjcMetadataSections,
}

impl MachOImage {
    /// Parse a single 64-bit Mach-O slice.
    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.len() < 32 {
            return Err(MachoError::TooShort {
                need: 32,
                have: data.len(),
            });
        }
        let magic = read_u32_le(data, 0)?;
        if magic != MH_MAGIC_64 {
            return Err(MachoError::InvalidMagic(magic));
        }
        let cpu = read_u32_le(data, 4)?;
        let arch = Arch::from_cpu_type(cpu).ok_or(MachoError::UnsupportedArch(cpu))?;
        let cpu_subtype = read_u32_le(data, 8)?;
        let filetype = read_u32_le(data, 12)?;
        let ncmds = read_u32_le(data, 16)?;
        let flags = read_u32_le(data, 24)?;

        let mut img = Self {
            arch,
            cpu_subtype,
            filetype,
            flags,
            uuid: None,
            min_macos: None,
            install_name: None,
            entryoff: None,
            entry_va: None,
            encryption_info: None,
            segments: Vec::new(),
            dylibs: Vec::new(),
            rpaths: Vec::new(),
            dyld_info: None,
            chained_fixups: None,
            exports_trie: None,
            function_starts: None,
            symtab: None,
            indirect_symtab: None,
            objc: ObjcMetadataSections::default(),
        };

        let mut pos = 32usize;
        for _ in 0..ncmds {
            let cmd = read_u32_le(data, pos)?;
            let cmdsize = read_u32_le(data, pos + 4)? as usize;
            if cmdsize < 8 || pos + cmdsize > data.len() {
                return Err(MachoError::CorruptLoadCommand(format!(
                    "cmd {cmd:#x} has invalid size {cmdsize} at {pos}"
                )));
            }
            let lc = &data[pos..pos + cmdsize];
            match cmd {
                LC_SEGMENT_64 => {
                    let seg = parse_segment_64(lc)?;
                    collect_metadata_sections(&seg, &mut img.objc);
                    img.segments.push(seg);
                }
                LC_LOAD_DYLIB
                | LC_LOAD_WEAK_DYLIB
                | LC_REEXPORT_DYLIB
                | LC_LAZY_LOAD_DYLIB
                | LC_LOAD_UPWARD_DYLIB => {
                    let str_off = read_u32_le(lc, 8)? as usize;
                    if str_off < lc.len() {
                        img.dylibs.push(DylibDep {
                            path: read_cstr(&lc[str_off..]),
                            weak: cmd == LC_LOAD_WEAK_DYLIB,
                            reexport: cmd == LC_REEXPORT_DYLIB,
                            upward: cmd == LC_LOAD_UPWARD_DYLIB,
                        });
                    }
                }
                LC_ID_DYLIB => {
                    let str_off = read_u32_le(lc, 8)? as usize;
                    if str_off < lc.len() {
                        img.install_name = Some(read_cstr(&lc[str_off..]));
                    }
                }
                LC_RPATH => {
                    let str_off = read_u32_le(lc, 8)? as usize;
                    if str_off < lc.len() {
                        img.rpaths.push(read_cstr(&lc[str_off..]));
                    }
                }
                LC_MAIN => {
                    img.entryoff = Some(read_u64_le(lc, 8)?);
                }
                LC_UNIXTHREAD => {
                    // x86_64 thread state: rip at offset 16 + 16*8 = 144; arm64 pc at 16 + 32*8 = 272
                    let pc_off = match arch {
                        Arch::X86_64 => 144,
                        Arch::Arm64 => 272,
                    };
                    if lc.len() >= pc_off + 8 {
                        img.entry_va = Some(read_u64_le(lc, pc_off)?);
                    }
                }
                LC_UUID if lc.len() >= 24 => {
                    let mut u = [0u8; 16];
                    u.copy_from_slice(&lc[8..24]);
                    img.uuid = Some(u);
                }
                LC_BUILD_VERSION if lc.len() >= 16 => {
                    let v = read_u32_le(lc, 12)?;
                    img.min_macos = Some(format!("{}.{}", v >> 16, (v >> 8) & 0xff));
                }
                LC_VERSION_MIN_MACOSX if img.min_macos.is_none() && lc.len() >= 12 => {
                    let v = read_u32_le(lc, 8)?;
                    img.min_macos = Some(format!("{}.{}", v >> 16, (v >> 8) & 0xff));
                }
                LC_DYLD_INFO | LC_DYLD_INFO_ONLY if lc.len() >= 48 => {
                    img.dyld_info = Some(DyldInfoOffsets {
                        rebase_off: read_u32_le(lc, 8)?,
                        rebase_size: read_u32_le(lc, 12)?,
                        bind_off: read_u32_le(lc, 16)?,
                        bind_size: read_u32_le(lc, 20)?,
                        weak_bind_off: read_u32_le(lc, 24)?,
                        weak_bind_size: read_u32_le(lc, 28)?,
                        lazy_bind_off: read_u32_le(lc, 32)?,
                        lazy_bind_size: read_u32_le(lc, 36)?,
                        export_off: read_u32_le(lc, 40)?,
                        export_size: read_u32_le(lc, 44)?,
                    });
                }
                LC_ENCRYPTION_INFO | LC_ENCRYPTION_INFO_64 if lc.len() >= 20 => {
                    img.encryption_info = Some(EncryptionInfo {
                        cryptoff: read_u32_le(lc, 8)?,
                        cryptsize: read_u32_le(lc, 12)?,
                        cryptid: read_u32_le(lc, 16)?,
                    });
                }
                LC_DYLD_CHAINED_FIXUPS if lc.len() >= 16 => {
                    img.chained_fixups = Some((read_u32_le(lc, 8)?, read_u32_le(lc, 12)?));
                }
                LC_DYLD_EXPORTS_TRIE if lc.len() >= 16 => {
                    img.exports_trie = Some((read_u32_le(lc, 8)?, read_u32_le(lc, 12)?));
                }
                LC_FUNCTION_STARTS if lc.len() >= 16 => {
                    img.function_starts = Some((read_u32_le(lc, 8)?, read_u32_le(lc, 12)?));
                }
                LC_SYMTAB if lc.len() >= 24 => {
                    img.symtab = Some((
                        read_u32_le(lc, 8)?,
                        read_u32_le(lc, 12)?,
                        read_u32_le(lc, 16)?,
                        read_u32_le(lc, 20)?,
                    ));
                }
                LC_DYSYMTAB if lc.len() >= 64 => {
                    img.indirect_symtab = Some((read_u32_le(lc, 56)?, read_u32_le(lc, 60)?));
                }
                _ => {}
            }
            pos += cmdsize;
        }

        if img.entry_va.is_none() {
            if let (Some(off), Some(text_seg)) = (img.entryoff, img.segment("__TEXT")) {
                img.entry_va = Some(text_seg.vmaddr + off);
            }
        }
        Ok(img)
    }

    /// Returns `Err(MachoError::FairPlayEncrypted { .. })` when this slice carries
    /// active Apple FairPlay Mac App Store encryption (`LC_ENCRYPTION_INFO[_64]` with `cryptid != 0`).
    pub fn check_not_fairplay_encrypted(&self) -> Result<()> {
        if let Some(enc) = self.encryption_info {
            if enc.is_encrypted() {
                return Err(MachoError::FairPlayEncrypted {
                    cryptid: enc.cryptid,
                    cryptoff: enc.cryptoff,
                    cryptsize: enc.cryptsize,
                });
            }
        }
        Ok(())
    }

    pub fn segment(&self, name: &str) -> Option<&Segment> {
        self.segments.iter().find(|s| s.name == name)
    }

    pub fn section(&self, segname: &str, sectname: &str) -> Option<&Section> {
        self.segments
            .iter()
            .filter(|s| s.name == segname)
            .flat_map(|s| s.sections.iter())
            .find(|sec| sec.sectname == sectname)
    }

    /// Preferred base virtual address (`__TEXT` vmaddr, typically `0x1_0000_0000` for executables or `0` for dylibs).
    pub fn preferred_base(&self) -> u64 {
        self.segment("__TEXT").map(|s| s.vmaddr).unwrap_or(0)
    }

    /// Translate a guest virtual address to a file offset within this slice.
    pub fn va_to_file_offset(&self, va: u64) -> Option<usize> {
        for seg in &self.segments {
            if seg.filesize > 0 && va >= seg.vmaddr && va < seg.vmaddr + seg.filesize {
                return Some((seg.fileoff + (va - seg.vmaddr)) as usize);
            }
        }
        None
    }

    /// Decode `LC_FUNCTION_STARTS` ULEB128 delta list into sorted guest function entry VAs.
    pub fn parse_function_starts(&self, data: &[u8]) -> Vec<u64> {
        let Some((off, size)) = self.function_starts else {
            return Vec::new();
        };
        let Some(slice) = data.get(off as usize..(off as usize).saturating_add(size as usize)) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut cursor = 0usize;
        let mut addr = self.preferred_base();
        while cursor < slice.len() {
            let delta = crate::exports::read_uleb128(slice, &mut cursor);
            if delta == 0 {
                break;
            }
            addr = addr.wrapping_add(delta);
            out.push(addr);
        }
        out
    }

    /// Parse `LC_SYMTAB` entries.
    pub fn parse_symtab(&self, data: &[u8]) -> Vec<SymtabEntry> {
        let Some((symoff, nsyms, stroff, strsize)) = self.symtab else {
            return Vec::new();
        };
        let Some(strtab) = data.get(stroff as usize..(stroff as usize).saturating_add(strsize as usize)) else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(nsyms as usize);
        for i in 0..nsyms as usize {
            let o = symoff as usize + i * 16;
            if o + 16 > data.len() {
                break;
            }
            let Ok(strx) = read_u32_le(data, o) else { break };
            let n_type = data[o + 4];
            let n_sect = data[o + 5];
            let Ok(n_desc) = read_u16_le(data, o + 6) else { break };
            let Ok(n_value) = read_u64_le(data, o + 8) else { break };
            let name = if (strx as usize) < strtab.len() {
                read_cstr(&strtab[strx as usize..])
            } else {
                String::new()
            };
            out.push(SymtabEntry {
                name,
                n_type,
                n_sect,
                n_desc,
                n_value,
            });
        }
        out
    }
}

fn parse_segment_64(lc: &[u8]) -> Result<Segment> {
    if lc.len() < 72 {
        return Err(MachoError::CorruptLoadCommand("LC_SEGMENT_64 too small".into()));
    }
    let name = read_cstr(&lc[8..24]);
    let vmaddr = read_u64_le(lc, 24)?;
    let vmsize = read_u64_le(lc, 32)?;
    let fileoff = read_u64_le(lc, 40)?;
    let filesize = read_u64_le(lc, 48)?;
    let maxprot = read_u32_le(lc, 56)?;
    let initprot = read_u32_le(lc, 60)?;
    let nsects = read_u32_le(lc, 64)? as usize;

    let mut sections = Vec::with_capacity(nsects);
    for i in 0..nsects {
        let o = 72 + i * 80;
        if o + 80 > lc.len() {
            return Err(MachoError::CorruptLoadCommand("section_64 out of bounds".into()));
        }
        sections.push(Section {
            sectname: read_cstr(&lc[o..o + 16]),
            segname: read_cstr(&lc[o + 16..o + 32]),
            addr: read_u64_le(lc, o + 32)?,
            size: read_u64_le(lc, o + 40)?,
            offset: read_u32_le(lc, o + 48)?,
            align: read_u32_le(lc, o + 52)?,
            flags: read_u32_le(lc, o + 64)?,
            reserved1: read_u32_le(lc, o + 68)?,
            reserved2: read_u32_le(lc, o + 72)?,
        });
    }

    Ok(Segment {
        name,
        vmaddr,
        vmsize,
        fileoff,
        filesize,
        maxprot,
        initprot,
        sections,
    })
}

fn collect_metadata_sections(seg: &Segment, meta: &mut ObjcMetadataSections) {
    for s in &seg.sections {
        let span = (s.addr, s.size);
        match s.sectname.as_str() {
            "__objc_classlist" => meta.classlist = Some(span),
            "__objc_nlclslist" => meta.nlclslist = Some(span),
            "__objc_catlist" => meta.catlist = Some(span),
            "__objc_protolist" => meta.protolist = Some(span),
            "__objc_selrefs" => meta.selrefs = Some(span),
            "__objc_classrefs" => meta.classrefs = Some(span),
            "__objc_superrefs" => meta.superrefs = Some(span),
            "__swift5_types" => meta.swift5_types = Some(span),
            "__swift5_proto" => meta.swift5_proto = Some(span),
            "__swift5_protos" => meta.swift5_protos = Some(span),
            _ => {}
        }
        if s.section_type() == S_MOD_INIT_FUNC_POINTERS {
            meta.mod_init_funcs.push(span);
        }
        if s.section_type() == 0x16 || s.sectname == "__init_offsets" {
            // S_INIT_FUNC_OFFSETS (macOS 13+ / ld64): 32-bit offsets relative to __TEXT base
            meta.init_offsets.push(span);
        }
        if s.section_type() == S_THREAD_LOCAL_VARIABLES {
            meta.thread_vars = Some(span);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_macho_with_encryption(cryptid: u32) -> Vec<u8> {
        let mut buf = Vec::new();
        // mach_header_64 (32 bytes)
        buf.extend_from_slice(&MH_MAGIC_64.to_le_bytes());
        buf.extend_from_slice(&CPU_TYPE_ARM64.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes()); // subtype
        buf.extend_from_slice(&MH_EXECUTE.to_le_bytes());
        buf.extend_from_slice(&1u32.to_le_bytes()); // ncmds = 1
        buf.extend_from_slice(&24u32.to_le_bytes()); // sizeofcmds
        buf.extend_from_slice(&0u32.to_le_bytes()); // flags
        buf.extend_from_slice(&0u32.to_le_bytes()); // reserved
        // LC_ENCRYPTION_INFO_64 (24 bytes)
        buf.extend_from_slice(&LC_ENCRYPTION_INFO_64.to_le_bytes());
        buf.extend_from_slice(&24u32.to_le_bytes());
        buf.extend_from_slice(&0x4000u32.to_le_bytes()); // cryptoff
        buf.extend_from_slice(&0x8000u32.to_le_bytes()); // cryptsize
        buf.extend_from_slice(&cryptid.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes()); // pad
        buf
    }

    #[test]
    fn detects_fairplay_encrypted_macho() {
        let raw = synthetic_macho_with_encryption(1);
        let img = MachOImage::parse(&raw).expect("parse");
        let enc = img.encryption_info.expect("encryption_info");
        assert!(enc.is_encrypted());
        let err = img.check_not_fairplay_encrypted().unwrap_err();
        assert!(matches!(err, MachoError::FairPlayEncrypted { cryptid: 1, .. }));
        assert!(err.to_string().contains("FairPlay"));
    }

    #[test]
    fn allows_unencrypted_macho_cryptid_zero() {
        let raw = synthetic_macho_with_encryption(0);
        let img = MachOImage::parse(&raw).expect("parse");
        assert!(img.check_not_fairplay_encrypted().is_ok());
    }
}
