//! Zero-copy Apple `dyld_shared_cache` (`dyld_v1 arm64e` / `arm64` / `x86_64h` / `x86_64`)
//! parser and framework extractor.
//!
//! On macOS 11+, Apple system frameworks and private frameworks (such as `AppStoreKit`,
//! `CommerceKit`, `AppleMediaServices`, `JetEngine`, `AuthKit`, etc.) no longer exist as
//! standalone `.dylib` files on disk — they are packed into `dyld_shared_cache_*` (and split
//! subcaches `.01`, `.02`, ...). This reader parses a user-supplied macOS shared cache via
//! read-only `mmap`, indexes all embedded images, and extracts any requested framework into a
//! standalone Mach-O 64-bit image consumable by `MachOImage::parse` and `RecursiveLinker`.

use crate::parser::{Arch, MH_MAGIC_64};
use crate::{read_u32_le, read_u64_le, MachoError, Result};
use std::collections::HashMap;
use std::fs::File;
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};

extern "C" {
    fn mmap(addr: *mut u8, len: usize, prot: i32, flags: i32, fd: i32, off: i64) -> *mut u8;
    fn munmap(addr: *mut u8, len: usize) -> i32;
}

const PROT_READ: i32 = 1;
const MAP_PRIVATE: i32 = 0x02;

struct MmapRegion {
    ptr: *mut u8,
    len: usize,
}

unsafe impl Send for MmapRegion {}
unsafe impl Sync for MmapRegion {}

impl MmapRegion {
    fn open(path: &Path) -> Result<Self> {
        let file = File::open(path)?;
        let len = file.metadata()?.len() as usize;
        if len == 0 {
            return Err(MachoError::TooShort { need: 32, have: 0 });
        }
        let ptr = unsafe { mmap(std::ptr::null_mut(), len, PROT_READ, MAP_PRIVATE, file.as_raw_fd(), 0) };
        if ptr.is_null() || ptr as isize == -1 {
            return Err(MachoError::Io(format!("mmap failed for {}", path.display())));
        }
        Ok(Self { ptr, len })
    }

    #[inline]
    fn as_slice(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
}

impl Drop for MmapRegion {
    fn drop(&mut self) {
        if self.len > 0 && !self.ptr.is_null() {
            unsafe {
                munmap(self.ptr, self.len);
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct DscMapping {
    pub file_index: usize,
    pub vm_addr: u64,
    pub size: u64,
    pub file_offset: u64,
    pub max_prot: u32,
    pub init_prot: u32,
}

#[derive(Debug, Clone)]
pub struct DscImageInfo {
    pub path: String,
    pub address: u64,
    pub mod_time: u64,
    pub inode: u64,
}

pub struct DyldSharedCache {
    pub arch: Arch,
    pub is_arm64e: bool,
    pub magic: String,
    pub base_path: PathBuf,
    files: Vec<MmapRegion>,
    pub mappings: Vec<DscMapping>,
    pub images: Vec<DscImageInfo>,
    image_by_path: HashMap<String, usize>,
}

fn parse_magic(raw: &[u8]) -> Result<(Arch, bool, String)> {
    if raw.len() < 16 {
        return Err(MachoError::TooShort {
            need: 16,
            have: raw.len(),
        });
    }
    let trimmed = std::str::from_utf8(&raw[..16])
        .unwrap_or("")
        .trim_end_matches('\0');
    if !trimmed.starts_with("dyld_v1") {
        return Err(MachoError::CorruptCache(format!(
            "not a dyld_shared_cache header (magic={trimmed:?})"
        )));
    }
    let arch_part = trimmed["dyld_v1".len()..].trim();
    match arch_part {
        "arm64e" => Ok((Arch::Arm64, true, trimmed.to_owned())),
        "arm64" => Ok((Arch::Arm64, false, trimmed.to_owned())),
        "x86_64h" | "x86_64" => Ok((Arch::X86_64, false, trimmed.to_owned())),
        other => Err(MachoError::CorruptCache(format!(
            "unsupported dyld_shared_cache arch {other:?}"
        ))),
    }
}

fn read_cstr(data: &[u8], off: usize) -> Option<String> {
    if off >= data.len() {
        return None;
    }
    let end = data[off..].iter().position(|&b| b == 0)?;
    std::str::from_utf8(&data[off..off + end]).ok().map(str::to_owned)
}

fn parse_mappings_from_header(data: &[u8], file_index: usize) -> Result<Vec<DscMapping>> {
    if data.len() < 0x28 {
        return Err(MachoError::TooShort {
            need: 0x28,
            have: data.len(),
        });
    }
    let mapping_offset = read_u32_le(data, 0x10)? as usize;
    let mapping_count = read_u32_le(data, 0x14)? as usize;
    if mapping_count > 64 {
        return Err(MachoError::CorruptCache(format!(
            "implausible mapping_count={mapping_count}"
        )));
    }
    let mut out = Vec::with_capacity(mapping_count);
    for i in 0..mapping_count {
        let o = mapping_offset.saturating_add(i * 32);
        if o + 32 > data.len() {
            break;
        }
        out.push(DscMapping {
            file_index,
            vm_addr: read_u64_le(data, o)?,
            size: read_u64_le(data, o + 8)?,
            file_offset: read_u64_le(data, o + 16)?,
            max_prot: read_u32_le(data, o + 24)?,
            init_prot: read_u32_le(data, o + 28)?,
        });
    }
    Ok(out)
}

impl DyldSharedCache {
    /// Open a macOS `dyld_shared_cache` file (automatically loading split subcaches `.01`, `.02`,
    /// ... when referenced by the header and present alongside `path`).
    pub fn open(path: &Path) -> Result<Self> {
        let main = MmapRegion::open(path)?;
        let (arch, is_arm64e, magic) = parse_magic(main.as_slice())?;
        let data = main.as_slice();
        let mapping_offset = read_u32_le(data, 0x10)? as usize;

        let mut mappings = parse_mappings_from_header(data, 0)?;

        // Images table: old location (0x18/0x1c) or macOS 12+ location (0x1c0/0x1c4).
        let images_offset_old = read_u32_le(data, 0x18)? as usize;
        let images_count_old = read_u32_le(data, 0x1c)? as usize;
        let (images_offset, images_count) = if images_count_old > 0 && images_offset_old > 0 {
            (images_offset_old, images_count_old)
        } else if mapping_offset >= 0x1c8 && data.len() >= 0x1c8 {
            (read_u32_le(data, 0x1c0)? as usize, read_u32_le(data, 0x1c4)? as usize)
        } else {
            (0, 0)
        };

        let mut images = Vec::with_capacity(images_count.min(16384));
        let mut image_by_path = HashMap::with_capacity(images_count.min(16384));
        for i in 0..images_count {
            let o = images_offset.saturating_add(i * 32);
            if o + 32 > data.len() {
                break;
            }
            let address = read_u64_le(data, o)?;
            let mod_time = read_u64_le(data, o + 8)?;
            let inode = read_u64_le(data, o + 16)?;
            let path_off = read_u32_le(data, o + 24)? as usize;
            if let Some(img_path) = read_cstr(data, path_off) {
                let idx = images.len();
                image_by_path.insert(img_path.clone(), idx);
                images.push(DscImageInfo {
                    path: img_path,
                    address,
                    mod_time,
                    inode,
                });
            }
        }

        // Load split subcaches (macOS 12+ `.01`, `.02`, ... or custom suffixes).
        let mut files = vec![main];
        let base_str = path.to_string_lossy().to_string();
        if mapping_offset >= 0x1d0 && files[0].as_slice().len() >= 0x1d0 {
            let sub_off = read_u32_le(files[0].as_slice(), 0x1c8)? as usize;
            let sub_cnt = read_u32_le(files[0].as_slice(), 0x1cc)? as usize;
            if sub_off > 0 && sub_cnt > 0 && sub_cnt <= 64 {
                // v2 subcache entry (56 bytes) includes a 32-byte suffix; v1 (24 bytes) uses `.01`, `.02`, ...
                let is_v2 = mapping_offset >= 0x1e8;
                let stride = if is_v2 { 56 } else { 24 };
                let mut sub_paths = Vec::with_capacity(sub_cnt);
                {
                    let main_bytes = files[0].as_slice();
                    for idx in 0..sub_cnt {
                        let o = sub_off.saturating_add(idx * stride);
                        if o + stride > main_bytes.len() {
                            break;
                        }
                        let suffix = if is_v2 {
                            read_cstr(main_bytes, o + 24).unwrap_or_else(|| format!(".{:02}", idx + 1))
                        } else {
                            format!(".{:02}", idx + 1)
                        };
                        sub_paths.push(PathBuf::from(format!("{base_str}{suffix}")));
                    }
                }
                for sub_path in sub_paths {
                    if let Ok(sub_region) = MmapRegion::open(&sub_path) {
                        let file_idx = files.len();
                        if let Ok(sub_maps) = parse_mappings_from_header(sub_region.as_slice(), file_idx) {
                            mappings.extend(sub_maps);
                            files.push(sub_region);
                        }
                    }
                }
            }
        }

        Ok(Self {
            arch,
            is_arm64e,
            magic,
            base_path: path.to_path_buf(),
            files,
            mappings,
            images,
            image_by_path,
        })
    }

    /// Look up an embedded dylib/framework by its exact Darwin install path.
    pub fn find_image(&self, install_path: &str) -> Option<&DscImageInfo> {
        let &idx = self.image_by_path.get(install_path)?;
        self.images.get(idx)
    }

    /// Resolve a cache virtual address range `[vm_addr, vm_addr + len)` to a zero-copy byte slice.
    pub fn slice_at_va(&self, vm_addr: u64, len: usize) -> Option<&[u8]> {
        for m in &self.mappings {
            if vm_addr >= m.vm_addr && vm_addr < m.vm_addr.saturating_add(m.size) {
                let delta = (vm_addr - m.vm_addr) as usize;
                let file_off = (m.file_offset as usize).checked_add(delta)?;
                let region = self.files.get(m.file_index)?.as_slice();
                let avail = (m.size as usize).saturating_sub(delta);
                if len <= avail && file_off.checked_add(len)? <= region.len() {
                    return Some(&region[file_off..file_off + len]);
                }
                return None;
            }
        }
        None
    }

    /// Extract an embedded dylib/framework into a standalone 64-bit Mach-O byte buffer whose
    /// `LC_SEGMENT_64` file offsets and section offsets are rewritten to be self-contained.
    pub fn extract_macho(&self, install_path: &str) -> Result<Vec<u8>> {
        let img = self.find_image(install_path).ok_or_else(|| {
            MachoError::CorruptCache(format!("image not found in dyld_shared_cache: {install_path}"))
        })?;
        let hdr = self.slice_at_va(img.address, 32).ok_or_else(|| {
            MachoError::CorruptCache(format!("unmapped Mach-O header at {:#x}", img.address))
        })?;
        let magic = read_u32_le(hdr, 0)?;
        if magic != MH_MAGIC_64 {
            return Err(MachoError::InvalidMagic(magic));
        }
        let ncmds = read_u32_le(hdr, 16)? as usize;
        let sizeofcmds = read_u32_le(hdr, 20)? as usize;
        let header_total = 32usize.saturating_add(sizeofcmds);
        let full_hdr = self.slice_at_va(img.address, header_total).ok_or_else(|| {
            MachoError::CorruptCache(format!("truncated load commands for {install_path}"))
        })?;

        #[derive(Clone)]
        struct SegPlan {
            cmd_off: usize,
            nsects: usize,
            vmaddr: u64,
            filesize: u64,
            new_fileoff: u64,
            is_text: bool,
        }

        const LC_SEGMENT_64: u32 = 0x19;
        const LC_DYLD_EXPORTS_TRIE: u32 = 0x8000_0033;
        const LC_DYLD_CHAINED_FIXUPS: u32 = 0x8000_0034;

        let mut plans = Vec::new();
        let mut cur = 32usize;
        for _ in 0..ncmds {
            if cur + 8 > full_hdr.len() {
                break;
            }
            let cmd = read_u32_le(full_hdr, cur)?;
            let cmdsize = read_u32_le(full_hdr, cur + 4)? as usize;
            if cmdsize < 8 || cur + cmdsize > full_hdr.len() {
                break;
            }
            if cmd == LC_SEGMENT_64 && cmdsize >= 72 {
                let segname = std::str::from_utf8(&full_hdr[cur + 8..cur + 24])
                    .unwrap_or("")
                    .trim_end_matches('\0');
                let vmaddr = read_u64_le(full_hdr, cur + 24)?;
                let filesize = read_u64_le(full_hdr, cur + 48)?;
                let nsects = read_u32_le(full_hdr, cur + 64)? as usize;
                plans.push(SegPlan {
                    cmd_off: cur,
                    nsects,
                    vmaddr,
                    filesize,
                    new_fileoff: 0,
                    is_text: segname == "__TEXT",
                });
            }
            cur += cmdsize;
        }

        // Lay out extracted segments page-aligned starting at 0 (with __TEXT at fileoff 0).
        let mut cursor = 0u64;
        for p in &mut plans {
            if p.is_text {
                p.new_fileoff = 0;
                cursor = cursor.max((p.filesize.max(header_total as u64) + 0xfff) & !0xfff);
            }
        }
        for p in &mut plans {
            if !p.is_text && p.filesize > 0 {
                p.new_fileoff = cursor;
                cursor = (cursor + p.filesize + 0xfff) & !0xfff;
            }
        }

        let mut out = vec![0u8; cursor.max(header_total as u64) as usize];
        for p in &plans {
            if p.filesize == 0 {
                continue;
            }
            let dst_off = p.new_fileoff as usize;
            let copy_len = (p.filesize as usize).min(out.len().saturating_sub(dst_off));
            if let Some(src) = self.slice_at_va(p.vmaddr, copy_len) {
                out[dst_off..dst_off + copy_len].copy_from_slice(src);
            }
        }

        // Write patched Mach-O header & rewritten segment/section file offsets at offset 0.
        out[..header_total].copy_from_slice(full_hdr);
        let translate_va = |va: u64| -> Option<u32> {
            for p in &plans {
                if va >= p.vmaddr && va < p.vmaddr.saturating_add(p.filesize) {
                    return Some((p.new_fileoff + (va - p.vmaddr)) as u32);
                }
            }
            None
        };

        for p in &plans {
            out[p.cmd_off + 40..p.cmd_off + 48].copy_from_slice(&p.new_fileoff.to_le_bytes());
            for s in 0..p.nsects {
                let so = p.cmd_off + 72 + s * 80;
                if so + 80 > header_total {
                    break;
                }
                let sect_addr = read_u64_le(&out, so + 32)?;
                let sect_size = read_u64_le(&out, so + 40)?;
                if sect_size > 0 {
                    if let Some(new_off) = translate_va(sect_addr) {
                        out[so + 48..so + 52].copy_from_slice(&new_off.to_le_bytes());
                    }
                }
            }
        }

        // Zero out stale cache-relative linkedit data commands whose raw fileoff belonged to the
        // monolithic shared cache rather than this extracted slice.
        let mut lc_off = 32usize;
        for _ in 0..ncmds {
            if lc_off + 8 > header_total {
                break;
            }
            let cmd = read_u32_le(&out, lc_off)?;
            let cmdsize = read_u32_le(&out, lc_off + 4)? as usize;
            if cmdsize < 8 || lc_off + cmdsize > header_total {
                break;
            }
            if (cmd == LC_DYLD_EXPORTS_TRIE || cmd == LC_DYLD_CHAINED_FIXUPS) && cmdsize >= 16 {
                let dataoff = read_u32_le(&out, lc_off + 8)? as usize;
                let datasize = read_u32_le(&out, lc_off + 12)? as usize;
                if dataoff.saturating_add(datasize) > out.len() {
                    out[lc_off + 8..lc_off + 16].fill(0);
                }
            }
            lc_off += cmdsize;
        }

        Ok(out)
    }
}

/// Candidate filesystem paths for a user-supplied macOS `dyld_shared_cache` matching `arch`.
pub fn discover_shared_cache_paths(arch: Arch) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(explicit) = std::env::var("OBUNTU_MAC_DYLD_SHARED_CACHE") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() && !matches!(trimmed.to_ascii_lowercase().as_str(), "0" | "off" | "none") {
            let p = PathBuf::from(trimmed);
            if p.is_file() {
                out.push(p);
            } else if p.is_dir() {
                for name in cache_filenames(arch) {
                    let cand = p.join(name);
                    if cand.is_file() {
                        out.push(cand);
                    }
                }
            }
        }
    }
    let mut dirs = vec![
        PathBuf::from("/usr/share/obuntu/mac-aot/dyld"),
        PathBuf::from("/usr/local/share/obuntu/mac-aot/dyld"),
    ];
    if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
        let t = xdg.trim();
        if !t.is_empty() {
            dirs.push(PathBuf::from(t).join("obuntu/mac-aot/dyld"));
        }
    } else if let Ok(home) = std::env::var("HOME") {
        dirs.push(PathBuf::from(home).join(".local/share/obuntu/mac-aot/dyld"));
    }
    for dir in dirs {
        for name in cache_filenames(arch) {
            let cand = dir.join(name);
            if cand.is_file() && !out.contains(&cand) {
                out.push(cand);
            }
        }
    }
    out
}

fn cache_filenames(arch: Arch) -> &'static [&'static str] {
    match arch {
        Arch::Arm64 => &["dyld_shared_cache_arm64e", "dyld_shared_cache_arm64"],
        Arch::X86_64 => &["dyld_shared_cache_x86_64h", "dyld_shared_cache_x86_64"],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MachOImage;

    fn build_synthetic_dsc(path: &Path) {
        // Minimal 16 KiB dyld_v1 arm64e cache with 1 mapping and 1 embedded Mach-O 64-bit dylib.
        let mut buf = vec![0u8; 16384];
        buf[0..16].copy_from_slice(b"dyld_v1   arm64e");
        // mapping_offset = 0x200, mapping_count = 1
        buf[0x10..0x14].copy_from_slice(&0x200u32.to_le_bytes());
        buf[0x14..0x18].copy_from_slice(&1u32.to_le_bytes());
        // images_offset_old = 0x240, images_count_old = 1
        buf[0x18..0x1c].copy_from_slice(&0x240u32.to_le_bytes());
        buf[0x1c..0x20].copy_from_slice(&1u32.to_le_bytes());

        // Mapping 0: vm_addr = 0x1_8000_0000, size = 0x4000, file_offset = 0, prot = R|X
        let vm_base: u64 = 0x1_8000_0000;
        buf[0x200..0x208].copy_from_slice(&vm_base.to_le_bytes());
        buf[0x208..0x210].copy_from_slice(&0x4000u64.to_le_bytes());
        buf[0x210..0x218].copy_from_slice(&0u64.to_le_bytes());
        buf[0x218..0x21c].copy_from_slice(&5u32.to_le_bytes());
        buf[0x21c..0x220].copy_from_slice(&5u32.to_le_bytes());

        // Image path string at 0x280
        let install_path = b"/System/Library/PrivateFrameworks/AppStoreKit.framework/Versions/A/AppStoreKit\0";
        buf[0x280..0x280 + install_path.len()].copy_from_slice(install_path);

        // Image 0 info at 0x240 -> Mach-O header at file offset 0x1000 (VA 0x1_8000_1000)
        let img_va = vm_base + 0x1000;
        buf[0x240..0x248].copy_from_slice(&img_va.to_le_bytes());
        buf[0x258..0x25c].copy_from_slice(&0x280u32.to_le_bytes());

        // Minimal arm64e Mach-O 64-bit dylib at offset 0x1000 with 1 __TEXT segment (size 0x1000)
        let m = 0x1000usize;
        buf[m..m + 4].copy_from_slice(&MH_MAGIC_64.to_le_bytes());
        buf[m + 4..m + 8].copy_from_slice(&crate::parser::CPU_TYPE_ARM64.to_le_bytes());
        buf[m + 8..m + 12].copy_from_slice(&crate::parser::CPU_SUBTYPE_ARM64E.to_le_bytes());
        buf[m + 12..m + 16].copy_from_slice(&6u32.to_le_bytes()); // MH_DYLIB
        buf[m + 16..m + 20].copy_from_slice(&1u32.to_le_bytes()); // ncmds = 1
        buf[m + 20..m + 24].copy_from_slice(&152u32.to_le_bytes()); // sizeofcmds = 72 + 80

        // LC_SEGMENT_64 __TEXT with 1 section __text
        let lc = m + 32;
        buf[lc..lc + 4].copy_from_slice(&0x19u32.to_le_bytes());
        buf[lc + 4..lc + 8].copy_from_slice(&152u32.to_le_bytes());
        buf[lc + 8..lc + 14].copy_from_slice(b"__TEXT");
        buf[lc + 24..lc + 32].copy_from_slice(&img_va.to_le_bytes());
        buf[lc + 32..lc + 40].copy_from_slice(&0x1000u64.to_le_bytes());
        buf[lc + 40..lc + 48].copy_from_slice(&0x1000u64.to_le_bytes());
        buf[lc + 48..lc + 56].copy_from_slice(&0x1000u64.to_le_bytes());
        buf[lc + 56..lc + 60].copy_from_slice(&5u32.to_le_bytes());
        buf[lc + 60..lc + 64].copy_from_slice(&5u32.to_le_bytes());
        buf[lc + 64..lc + 68].copy_from_slice(&1u32.to_le_bytes()); // nsects = 1

        // Section __TEXT,__text at img_va + 0x200, size 4 (RETAB = 0xd65f0fff)
        let sc = lc + 72;
        buf[sc..sc + 6].copy_from_slice(b"__text");
        buf[sc + 16..sc + 22].copy_from_slice(b"__TEXT");
        buf[sc + 32..sc + 40].copy_from_slice(&(img_va + 0x200).to_le_bytes());
        buf[sc + 40..sc + 48].copy_from_slice(&4u64.to_le_bytes());
        buf[sc + 48..sc + 52].copy_from_slice(&0x1200u32.to_le_bytes());
        buf[m + 0x200..m + 0x204].copy_from_slice(&0xd65f_0fffu32.to_le_bytes()); // RETAB

        std::fs::write(path, &buf).unwrap();
    }

    #[test]
    fn open_and_extract_arm64e_framework_from_shared_cache() {
        let tmp = std::env::temp_dir().join(format!("omac_dsc_test_{}.bin", std::process::id()));
        build_synthetic_dsc(&tmp);
        let dsc = DyldSharedCache::open(&tmp).expect("parse synthetic dyld_shared_cache");
        assert_eq!(dsc.arch, Arch::Arm64);
        assert!(dsc.is_arm64e);
        assert_eq!(dsc.images.len(), 1);
        let target = "/System/Library/PrivateFrameworks/AppStoreKit.framework/Versions/A/AppStoreKit";
        assert!(dsc.find_image(target).is_some());

        let extracted = dsc.extract_macho(target).expect("extract standalone Mach-O");
        let parsed = MachOImage::parse(&extracted).expect("parse extracted Mach-O");
        assert_eq!(parsed.arch, Arch::Arm64);
        let text = parsed.section("__TEXT", "__text").expect("__text section");
        assert_eq!(text.offset, 0x200);
        assert_eq!(&extracted[0x200..0x204], &0xd65f_0fffu32.to_le_bytes());

        let _ = std::fs::remove_file(&tmp);
    }
}
