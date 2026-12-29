//! Pure-Rust Universal Fat Mach-O (`FAT_MAGIC` / `FAT_MAGIC_64`) creator, parser, and extractor.
//! Works identically on Linux and Windows with zero dependency on Apple `lipo` or `llvm-lipo`.

use std::fs;
use std::path::Path;

pub const FAT_MAGIC: u32 = 0xcafe_babe;
pub const FAT_MAGIC_64: u32 = 0xcafe_babf;
pub const MH_MAGIC_64: u32 = 0xfeed_facf;

pub const CPU_TYPE_X86_64: u32 = 0x0100_0007;
pub const CPU_TYPE_ARM64: u32 = 0x0100_000c;

/// 16 KiB slice alignment (`2^14 = 16384`), required by Apple Silicon macOS and compatible with x86_64.
pub const SLICE_ALIGN_SHIFT: u32 = 14;
pub const SLICE_ALIGN_BYTES: u64 = 1u64 << SLICE_ALIGN_SHIFT;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MacArch {
    Arm64,
    X86_64,
}

impl MacArch {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Arm64 => "arm64",
            Self::X86_64 => "x86_64",
        }
    }

    pub fn clang_triple(self, min_macos: &str) -> String {
        match self {
            Self::Arm64 => format!("arm64-apple-macos{min_macos}"),
            Self::X86_64 => format!("x86_64-apple-macos{min_macos}"),
        }
    }

    pub fn rust_triple(self) -> &'static str {
        match self {
            Self::Arm64 => "aarch64-apple-darwin",
            Self::X86_64 => "x86_64-apple-darwin",
        }
    }

    pub fn cpu_type(self) -> u32 {
        match self {
            Self::Arm64 => CPU_TYPE_ARM64,
            Self::X86_64 => CPU_TYPE_X86_64,
        }
    }

    pub fn from_cpu_type(cpu: u32) -> Option<Self> {
        match cpu {
            CPU_TYPE_ARM64 => Some(Self::Arm64),
            CPU_TYPE_X86_64 => Some(Self::X86_64),
            _ => None,
        }
    }

    pub fn page_size(self) -> u64 {
        match self {
            Self::Arm64 => 16384,
            Self::X86_64 => 4096,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FatSliceDesc {
    pub cpu_type: u32,
    pub cpu_subtype: u32,
    pub offset: u64,
    pub size: u64,
    pub align: u32,
}

impl FatSliceDesc {
    pub fn arch_name(&self) -> &'static str {
        match self.cpu_type {
            CPU_TYPE_ARM64 => "arm64",
            CPU_TYPE_X86_64 => "x86_64",
            _ => "unknown",
        }
    }
}

#[inline]
fn align_up(v: u64, align: u64) -> u64 {
    let rem = v % align;
    if rem == 0 {
        v
    } else {
        v + (align - rem)
    }
}

fn read_u32_le(data: &[u8], off: usize) -> Result<u32, String> {
    let b = data
        .get(off..off + 4)
        .ok_or_else(|| format!("truncated Mach-O read at offset {off}"))?;
    Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn read_u32_be(data: &[u8], off: usize) -> Result<u32, String> {
    let b = data
        .get(off..off + 4)
        .ok_or_else(|| format!("truncated Fat header read at offset {off}"))?;
    Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

fn read_u64_be(data: &[u8], off: usize) -> Result<u64, String> {
    let b = data
        .get(off..off + 8)
        .ok_or_else(|| format!("truncated Fat64 header read at offset {off}"))?;
    Ok(u64::from_be_bytes([
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
    ]))
}

/// Inspect a thin or Universal Fat Mach-O binary and enumerate its slices.
pub fn inspect_slices(data: &[u8]) -> Result<Vec<FatSliceDesc>, String> {
    if data.len() < 32 {
        return Err(format!("binary too short ({} bytes)", data.len()));
    }
    let be_magic = read_u32_be(data, 0)?;
    if be_magic == FAT_MAGIC || be_magic == FAT_MAGIC_64 {
        let count = read_u32_be(data, 4)? as usize;
        if count == 0 || count > 32 {
            return Err(format!("invalid Fat slice count: {count}"));
        }
        let mut out = Vec::with_capacity(count);
        for i in 0..count {
            let (cpu_type, cpu_subtype, offset, size, align) = if be_magic == FAT_MAGIC_64 {
                let o = 8 + i * 32;
                (
                    read_u32_be(data, o)?,
                    read_u32_be(data, o + 4)?,
                    read_u64_be(data, o + 8)?,
                    read_u64_be(data, o + 16)?,
                    read_u32_be(data, o + 24)?,
                )
            } else {
                let o = 8 + i * 20;
                (
                    read_u32_be(data, o)?,
                    read_u32_be(data, o + 4)?,
                    read_u32_be(data, o + 8)? as u64,
                    read_u32_be(data, o + 12)? as u64,
                    read_u32_be(data, o + 16)?,
                )
            };
            if offset.saturating_add(size) > data.len() as u64 {
                return Err(format!(
                    "Fat slice {i} ({offset:#x}..{:#x}) exceeds file length ({:#x})",
                    offset.saturating_add(size),
                    data.len()
                ));
            }
            out.push(FatSliceDesc {
                cpu_type,
                cpu_subtype,
                offset,
                size,
                align,
            });
        }
        return Ok(out);
    }

    let le_magic = read_u32_le(data, 0)?;
    if le_magic == MH_MAGIC_64 {
        let cpu_type = read_u32_le(data, 4)?;
        let cpu_subtype = read_u32_le(data, 8)?;
        return Ok(vec![FatSliceDesc {
            cpu_type,
            cpu_subtype,
            offset: 0,
            size: data.len() as u64,
            align: SLICE_ALIGN_SHIFT,
        }]);
    }
    Err(format!(
        "unrecognized Mach-O / Fat magic: {be_magic:#010x} (le {le_magic:#010x})"
    ))
}

/// Extract a single thin architecture slice from a thin or Universal Fat Mach-O binary.
pub fn extract_slice(data: &[u8], arch: MacArch) -> Result<Vec<u8>, String> {
    let slices = inspect_slices(data)?;
    let target_cpu = arch.cpu_type();
    let found = slices
        .iter()
        .find(|s| s.cpu_type == target_cpu)
        .ok_or_else(|| format!("binary does not contain a {} slice", arch.as_str()))?;
    let start = found.offset as usize;
    let end = start + found.size as usize;
    Ok(data[start..end].to_vec())
}

/// Combine one or more thin 64-bit Mach-O slices into a valid Universal Fat Mach-O binary.
///
/// Slices are aligned to 16 KiB (`align = 14`), matching Apple Silicon's `lipo` requirements.
/// Automatically uses `FAT_MAGIC` for <4 GiB outputs and `FAT_MAGIC_64` when offsets exceed 32 bits.
pub fn create_universal(inputs: &[&[u8]]) -> Result<Vec<u8>, String> {
    if inputs.is_empty() {
        return Err("lipo requires at least one Mach-O slice".into());
    }

    // Flatten any Fat inputs into thin slices and validate uniqueness.
    struct ThinSlice<'a> {
        cpu_type: u32,
        cpu_subtype: u32,
        bytes: &'a [u8],
    }

    let mut thin: Vec<ThinSlice<'_>> = Vec::with_capacity(inputs.len());
    for (idx, raw) in inputs.iter().enumerate() {
        let descs = inspect_slices(raw)
            .map_err(|e| format!("invalid Mach-O slice #{idx}: {e}"))?;
        for d in descs {
            let start = d.offset as usize;
            let end = start + d.size as usize;
            let slice_bytes = &raw[start..end];
            if read_u32_le(slice_bytes, 0)? != MH_MAGIC_64 {
                return Err(format!("slice #{idx} is not a 64-bit little-endian Mach-O"));
            }
            if thin
                .iter()
                .any(|t| t.cpu_type == d.cpu_type && (t.cpu_subtype & 0x00ff_ffff) == (d.cpu_subtype & 0x00ff_ffff))
            {
                return Err(format!(
                    "duplicate architecture slice: cpu_type={:#x} subtype={:#x}",
                    d.cpu_type, d.cpu_subtype
                ));
            }
            thin.push(ThinSlice {
                cpu_type: d.cpu_type,
                cpu_subtype: d.cpu_subtype,
                bytes: slice_bytes,
            });
        }
    }

    // Canonical Apple ordering: x86_64 first, arm64 second, others by cpu_type.
    thin.sort_by_key(|s| match s.cpu_type {
        CPU_TYPE_X86_64 => (0u32, s.cpu_subtype),
        CPU_TYPE_ARM64 => (1u32, s.cpu_subtype),
        other => (other, s.cpu_subtype),
    });

    // Compute layout assuming 32-bit FAT_MAGIC first; upgrade to FAT_MAGIC_64 if needed.
    let mut use_fat64 = false;
    let layout = loop {
        let header_size = 8u64 + (thin.len() as u64) * if use_fat64 { 32 } else { 20 };
        let mut cur = align_up(header_size, SLICE_ALIGN_BYTES);
        let mut entries = Vec::with_capacity(thin.len());
        let mut overflow = false;
        for s in &thin {
            let sz = s.bytes.len() as u64;
            if !use_fat64 && (cur > u32::MAX as u64 || sz > u32::MAX as u64) {
                overflow = true;
                break;
            }
            entries.push((cur, sz));
            cur = align_up(cur + sz, SLICE_ALIGN_BYTES);
        }
        if overflow {
            use_fat64 = true;
            continue;
        }
        break (entries, cur);
    };

    let (entries, total_size) = layout;
    let total_len = entries
        .last()
        .map(|&(off, sz)| (off + sz) as usize)
        .unwrap_or(total_size as usize);
    let mut out = vec![0u8; total_len];

    // Write fat_header (big-endian)
    let magic = if use_fat64 { FAT_MAGIC_64 } else { FAT_MAGIC };
    out[0..4].copy_from_slice(&magic.to_be_bytes());
    out[4..8].copy_from_slice(&(thin.len() as u32).to_be_bytes());

    for (i, (s, &(off, sz))) in thin.iter().zip(entries.iter()).enumerate() {
        if use_fat64 {
            let o = 8 + i * 32;
            out[o..o + 4].copy_from_slice(&s.cpu_type.to_be_bytes());
            out[o + 4..o + 8].copy_from_slice(&s.cpu_subtype.to_be_bytes());
            out[o + 8..o + 16].copy_from_slice(&off.to_be_bytes());
            out[o + 16..o + 24].copy_from_slice(&sz.to_be_bytes());
            out[o + 24..o + 28].copy_from_slice(&SLICE_ALIGN_SHIFT.to_be_bytes());
            out[o + 28..o + 32].copy_from_slice(&0u32.to_be_bytes());
        } else {
            let o = 8 + i * 20;
            out[o..o + 4].copy_from_slice(&s.cpu_type.to_be_bytes());
            out[o + 4..o + 8].copy_from_slice(&s.cpu_subtype.to_be_bytes());
            out[o + 8..o + 12].copy_from_slice(&(off as u32).to_be_bytes());
            out[o + 12..o + 16].copy_from_slice(&(sz as u32).to_be_bytes());
            out[o + 16..o + 20].copy_from_slice(&SLICE_ALIGN_SHIFT.to_be_bytes());
        }
        let dst_off = off as usize;
        out[dst_off..dst_off + s.bytes.len()].copy_from_slice(s.bytes);
    }

    Ok(out)
}

/// Read slice files from disk, merge into a Universal Fat Mach-O, and write to `output`.
pub fn create_universal_files(inputs: &[&Path], output: &Path) -> Result<Vec<FatSliceDesc>, String> {
    let mut buffers = Vec::with_capacity(inputs.len());
    for path in inputs {
        let bytes = fs::read(path)
            .map_err(|e| format!("failed to read Mach-O slice {}: {e}", path.display()))?;
        buffers.push(bytes);
    }
    let refs: Vec<&[u8]> = buffers.iter().map(|b| b.as_slice()).collect();
    let fat = create_universal(&refs)?;
    if let Some(parent) = output.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create directory {}: {e}", parent.display()))?;
        }
    }
    fs::write(output, &fat)
        .map_err(|e| format!("failed to write Universal Mach-O {}: {e}", output.display()))?;
    inspect_slices(&fat)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minimal_macho(cpu_type: u32, payload_byte: u8) -> Vec<u8> {
        let mut v = vec![payload_byte; 256];
        v[0..4].copy_from_slice(&MH_MAGIC_64.to_le_bytes());
        v[4..8].copy_from_slice(&cpu_type.to_le_bytes());
        v[8..12].copy_from_slice(&0u32.to_le_bytes()); // subtype
        v[12..16].copy_from_slice(&2u32.to_le_bytes()); // MH_EXECUTE
        v
    }

    #[test]
    fn universal_roundtrip_and_alignment() {
        let arm = minimal_macho(CPU_TYPE_ARM64, 0xAA);
        let x64 = minimal_macho(CPU_TYPE_X86_64, 0x55);
        let fat = create_universal(&[&arm, &x64]).expect("universal fat creation");
        let slices = inspect_slices(&fat).expect("inspect fat");
        assert_eq!(slices.len(), 2);
        assert_eq!(slices[0].cpu_type, CPU_TYPE_X86_64);
        assert_eq!(slices[1].cpu_type, CPU_TYPE_ARM64);
        for s in &slices {
            assert_eq!(s.offset % SLICE_ALIGN_BYTES, 0);
            assert_eq!(s.align, SLICE_ALIGN_SHIFT);
        }
        assert_eq!(extract_slice(&fat, MacArch::Arm64).unwrap(), arm);
        assert_eq!(extract_slice(&fat, MacArch::X86_64).unwrap(), x64);
    }

    #[test]
    fn rejects_duplicate_arch() {
        let a = minimal_macho(CPU_TYPE_ARM64, 1);
        let b = minimal_macho(CPU_TYPE_ARM64, 2);
        assert!(create_universal(&[&a, &b]).is_err());
    }
}
