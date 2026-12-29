//! Universal Mach-O (Fat) binary slice parser and architecture selector.

use crate::parser::{Arch, CPU_TYPE_ARM64, CPU_TYPE_X86_64, MH_MAGIC_64};
use crate::{read_u32_be, read_u32_le, read_u64_be, MachoError, Result};

const FAT_MAGIC: u32 = 0xcafe_babe;
const FAT_MAGIC_64: u32 = 0xcafe_babf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchPreference {
    /// Prefer native x86_64 when present, otherwise AOT-translate arm64.
    Auto,
    /// Explicitly select Apple Silicon arm64 (even in Universal binaries).
    Arm64,
    /// Explicitly select Intel x86_64.
    X86_64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FatSlice {
    pub arch: Arch,
    pub cpu_type: u32,
    pub cpu_subtype: u32,
    pub offset: usize,
    pub size: usize,
}

/// Enumerate all 64-bit Mach-O slices in a thin or universal (Fat) binary.
pub fn parse_slices(data: &[u8]) -> Result<Vec<FatSlice>> {
    parse_head(data, data.len())
}

/// The same from the first bytes of a file that is `whole` bytes long.
pub fn parse_head(data: &[u8], whole: usize) -> Result<Vec<FatSlice>> {
    if data.len() < 32 {
        return Err(MachoError::TooShort {
            need: 32,
            have: data.len(),
        });
    }
    let be_magic = read_u32_be(data, 0)?;
    if be_magic == FAT_MAGIC || be_magic == FAT_MAGIC_64 {
        let count = read_u32_be(data, 4)? as usize;
        if count == 0 || count > 32 {
            return Err(MachoError::InvalidMagic(be_magic));
        }
        let mut out = Vec::with_capacity(count);
        for i in 0..count {
            let (cpu, subtype, offset, size) = if be_magic == FAT_MAGIC_64 {
                let o = 8 + i * 32;
                (
                    read_u32_be(data, o)?,
                    read_u32_be(data, o + 4)?,
                    read_u64_be(data, o + 8)? as usize,
                    read_u64_be(data, o + 16)? as usize,
                )
            } else {
                let o = 8 + i * 20;
                (
                    read_u32_be(data, o)?,
                    read_u32_be(data, o + 4)?,
                    read_u32_be(data, o + 8)? as usize,
                    read_u32_be(data, o + 12)? as usize,
                )
            };
            if offset.saturating_add(size) > whole {
                continue;
            }
            if let Some(arch) = Arch::from_cpu_type(cpu) {
                out.push(FatSlice {
                    arch,
                    cpu_type: cpu,
                    cpu_subtype: subtype,
                    offset,
                    size,
                });
            }
        }
        if out.is_empty() {
            return Err(MachoError::UnsupportedArch(0));
        }
        return Ok(out);
    }

    let le_magic = read_u32_le(data, 0)?;
    if le_magic == MH_MAGIC_64 {
        let cpu = read_u32_le(data, 4)?;
        let subtype = read_u32_le(data, 8)?;
        let arch = Arch::from_cpu_type(cpu).ok_or(MachoError::UnsupportedArch(cpu))?;
        return Ok(vec![FatSlice {
            arch,
            cpu_type: cpu,
            cpu_subtype: subtype,
            offset: 0,
            size: whole,
        }]);
    }
    Err(MachoError::InvalidMagic(le_magic))
}

/// Select the best slice according to the requested architecture policy.
pub fn select_slice(data: &[u8], pref: ArchPreference) -> Result<FatSlice> {
    let slices = parse_slices(data)?;
    let find_x64 = || slices.iter().copied().find(|s| s.arch == Arch::X86_64);
    // Prefer plain `arm64` over `arm64e` when a universal binary contains both,
    // and select `arm64e` seamlessly when it is the only ARM64 slice (Apple system apps).
    let find_arm64 = || {
        slices
            .iter()
            .copied()
            .find(|s| s.arch == Arch::Arm64 && (s.cpu_subtype & 0x00ff_ffff) != crate::parser::CPU_SUBTYPE_ARM64E)
            .or_else(|| slices.iter().copied().find(|s| s.arch == Arch::Arm64))
    };
    match pref {
        ArchPreference::Auto => find_x64()
            .or_else(find_arm64)
            .ok_or(MachoError::UnsupportedArch(0)),
        ArchPreference::Arm64 => find_arm64().ok_or(MachoError::UnsupportedArch(CPU_TYPE_ARM64)),
        ArchPreference::X86_64 => find_x64().ok_or(MachoError::UnsupportedArch(CPU_TYPE_X86_64)),
    }
}
