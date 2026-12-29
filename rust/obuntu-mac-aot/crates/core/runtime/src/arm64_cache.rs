//! Content-addressed on-disk Linux cache for AOT-translated ARM64 Mach-O text sections.
//!
//! File layout (`OMACAOT2`):
//! - Page 0 (4096 bytes): header (`magic`, `total_insns`, `native_bytes`, `native_padded_len`,
//!   `pcmap_len`, `first_guest_va`) zero-padded to 4096 bytes.
//! - Bytes `[4096 .. 4096 + native_padded_len]`: translated x86_64 machine code padded to a 4 KiB
//!   page boundary so Linux can `mmap(..., PROT_READ | PROT_EXEC, MAP_PRIVATE, fd, 4096)` directly
//!   from the page cache with zero copies and demand paging (never writable!). If the cache mount
//!   is `noexec`, falls back cleanly to anonymous `mmap` + `mprotect(PROT_READ | PROT_EXEC)`.
//! - Bytes `[4096 + native_padded_len .. end]`: `pcmap_len` packed little-endian `u32` native
//!   offsets (4 bytes per 4-byte ARM64 instruction, 3x smaller than storing `(u64, u32)` pairs).
//!
//! Set `OBUNTU_MAC_AOT_CACHE=0` (or `off`/`false`/`none`) to bypass the on-disk cache.

use obuntu_aot_arm64::translate_arm64_text;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::UNIX_EPOCH;

extern "C" {
    fn mmap(addr: *mut u8, len: usize, prot: i32, flags: i32, fd: i32, off: i64) -> *mut u8;
    fn mprotect(addr: *mut u8, len: usize, prot: i32) -> i32;
    fn munmap(addr: *mut u8, len: usize) -> i32;
    fn madvise(addr: *mut u8, len: usize, advice: i32) -> i32;
}

const PROT_READ: i32 = 1;
const PROT_WRITE: i32 = 2;
const PROT_EXEC: i32 = 4;
const MAP_PRIVATE: i32 = 0x02;
const MAP_PRIVATE_ANON: i32 = 0x22;
const MADV_HUGEPAGE: i32 = 14;

const PAGE_SIZE: usize = 4096;
const FILE_MAGIC: &[u8; 8] = b"OMACAOT2";
const HEADER_LEN: usize = 48;

/// Backing storage for the compact 4-byte-per-instruction `u32` native-offset table.
/// On warm cache hits, backed directly by a read-only `mmap` of the `OMACAOT2` cache file
/// (zero private heap RSS, zero startup copy, demand-paged from Linux page cache).
pub(crate) enum PcOffsets {
    Mmap { ptr: *const u32, len: usize, map_len: usize },
    Owned(Vec<u32>),
}

unsafe impl Send for PcOffsets {}
unsafe impl Sync for PcOffsets {}

impl PcOffsets {
    #[inline(always)]
    pub fn as_slice(&self) -> &[u32] {
        match self {
            PcOffsets::Mmap { ptr, len, .. } => {
                if *len == 0 || ptr.is_null() {
                    &[]
                } else {
                    unsafe { std::slice::from_raw_parts(*ptr, *len) }
                }
            }
            PcOffsets::Owned(v) => v.as_slice(),
        }
    }

    #[inline(always)]
    pub fn as_ptr(&self) -> *const u32 {
        match self {
            PcOffsets::Mmap { ptr, .. } => *ptr,
            PcOffsets::Owned(v) => v.as_ptr(),
        }
    }

    #[inline(always)]
    pub fn len(&self) -> usize {
        match self {
            PcOffsets::Mmap { len, .. } => *len,
            PcOffsets::Owned(v) => v.len(),
        }
    }
}

impl Drop for PcOffsets {
    fn drop(&mut self) {
        if let PcOffsets::Mmap { ptr, map_len, .. } = *self {
            if !ptr.is_null() && map_len > 0 {
                unsafe {
                    munmap(ptr as *mut u8, map_len);
                }
            }
        }
    }
}

pub(crate) struct MappedArm64Code {
    pub native_ptr: *mut u8,
    pub native_len: usize,
    pub emitted_bytes: u64,
    pub total_insns: u64,
    pub first_guest_va: u64,
    pub pc_offsets: PcOffsets,
}

#[inline]
fn page_align(n: usize) -> usize {
    (n.max(1) + PAGE_SIZE - 1) & !(PAGE_SIZE - 1)
}

#[inline]
fn advise_hugepages(ptr: *mut u8, len: usize) {
    if !ptr.is_null() && len >= 2 * 1024 * 1024 {
        unsafe {
            let _ = madvise(ptr, len, MADV_HUGEPAGE);
        }
    }
}

/// Fast 4-lane 256-bit mixing hash (zero external dependencies, ~8 GB/s in release builds).
struct FastHash256 {
    s: [u64; 4],
}

impl FastHash256 {
    fn new() -> Self {
        Self {
            s: [
                0x243f_6a88_85a3_08d3,
                0x1319_8a2e_0370_7344,
                0xa409_3822_299f_31d0,
                0x082e_fa98_ec4e_6c89,
            ],
        }
    }

    #[inline(always)]
    fn mix_word(mut v: u64, k: u64) -> u64 {
        v = v.wrapping_add(k);
        v = (v ^ (v >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        v = (v ^ (v >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        v ^ (v >> 31)
    }

    #[inline(always)]
    fn update_u64(&mut self, v: u64) {
        self.s[0] = Self::mix_word(self.s[0] ^ v, 0x9e37_79b9_7f4a_7c15);
        self.s[1] = Self::mix_word(self.s[1] ^ self.s[0].rotate_left(17), 0xc2b2_ae3d_27d4_eb4f);
        self.s[2] = Self::mix_word(self.s[2] ^ self.s[1].rotate_left(31), 0x1656_67b1_9e37_79f9);
        self.s[3] = Self::mix_word(self.s[3] ^ self.s[2].rotate_left(47), 0x85eb_ca77_c2b2_ae63);
    }

    fn update_bytes(&mut self, bytes: &[u8]) {
        self.update_u64(bytes.len() as u64);
        let mut chunks = bytes.chunks_exact(32);
        let mut s0 = self.s[0];
        let mut s1 = self.s[1];
        let mut s2 = self.s[2];
        let mut s3 = self.s[3];
        for c in &mut chunks {
            let w0 = u64::from_le_bytes(c[0..8].try_into().unwrap());
            let w1 = u64::from_le_bytes(c[8..16].try_into().unwrap());
            let w2 = u64::from_le_bytes(c[16..24].try_into().unwrap());
            let w3 = u64::from_le_bytes(c[24..32].try_into().unwrap());
            s0 = s0.wrapping_add(w0.wrapping_mul(0x9e37_79b9_7f4a_7c15)).rotate_left(29).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            s1 = s1.wrapping_add(w1.wrapping_mul(0xc2b2_ae3d_27d4_eb4f)).rotate_left(31).wrapping_mul(0x94d0_49bb_1331_11eb);
            s2 = s2.wrapping_add(w2.wrapping_mul(0x1656_67b1_9e37_79f9)).rotate_left(27).wrapping_mul(0x9e37_79b9_7f4a_7c15);
            s3 = s3.wrapping_add(w3.wrapping_mul(0x85eb_ca77_c2b2_ae63)).rotate_left(33).wrapping_mul(0xc2b2_ae3d_27d4_eb4f);
        }
        self.s = [s0, s1, s2, s3];
        let rem = chunks.remainder();
        for c in rem.chunks(8) {
            let mut buf = [0u8; 8];
            buf[..c.len()].copy_from_slice(c);
            self.update_u64(u64::from_le_bytes(buf));
        }
        for _ in 0..2 {
            let a = self.s[0];
            let b = self.s[1];
            let c = self.s[2];
            let d = self.s[3];
            self.s[0] = Self::mix_word(a ^ c, b);
            self.s[1] = Self::mix_word(b ^ d, c);
            self.s[2] = Self::mix_word(c ^ a, d);
            self.s[3] = Self::mix_word(d ^ b, a);
        }
    }

    fn finish_hex(self) -> String {
        format!("{:016x}{:016x}{:016x}{:016x}", self.s[0], self.s[1], self.s[2], self.s[3])
    }
}

fn engine_fingerprint() -> (u64, u64, u32) {
    static FP: OnceLock<(u64, u64, u32)> = OnceLock::new();
    *FP.get_or_init(|| {
        let Ok(exe) = std::env::current_exe() else {
            return (0, 0, 0);
        };
        let Ok(meta) = fs::metadata(&exe) else {
            return (0, 0, 0);
        };
        let len = meta.len();
        let (secs, nanos) = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| (d.as_secs(), d.subsec_nanos()))
            .unwrap_or((0, 0));
        (len, secs, nanos)
    })
}

pub(crate) fn cache_dir() -> Option<PathBuf> {
    if let Ok(v) = std::env::var("OBUNTU_MAC_AOT_CACHE") {
        let low = v.trim().to_ascii_lowercase();
        if matches!(low.as_str(), "0" | "off" | "false" | "no" | "none") {
            return None;
        }
    }
    if let Ok(dir) = std::env::var("OBUNTU_MAC_AOT_CACHE_DIR") {
        let trimmed = dir.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }
    if let Ok(xdg) = std::env::var("XDG_CACHE_HOME") {
        let trimmed = xdg.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed).join("obuntu-mac-aot").join("arm64-v2"));
        }
    }
    let home = std::env::var("HOME").ok()?;
    if home.trim().is_empty() {
        return None;
    }
    Some(PathBuf::from(home).join(".cache").join("obuntu-mac-aot").join("arm64-v2"))
}

pub(crate) fn compute_cache_key(
    text_bytes: &[u8],
    sec_addr: u64,
    preferred_base: u64,
    stub_targets: &HashMap<u64, u32>,
) -> String {
    let mut h = FastHash256::new();
    h.update_bytes(b"OMAC_ARM64_AOT_CACHE_V2");
    let (exe_len, exe_secs, exe_nanos) = engine_fingerprint();
    h.update_u64(exe_len);
    h.update_u64(exe_secs);
    h.update_u64(exe_nanos as u64);
    h.update_u64(sec_addr);
    h.update_u64(preferred_base);
    let mut stubs: Vec<(u64, u32)> = stub_targets.iter().map(|(&va, &slot)| (va, slot)).collect();
    stubs.sort_unstable_by_key(|&(va, _)| va);
    h.update_u64(stubs.len() as u64);
    for (va, slot) in stubs {
        h.update_u64(va);
        h.update_u64(slot as u64);
    }
    h.update_bytes(text_bytes);
    h.finish_hex()
}

fn map_anon_wx(bytes: &[u8]) -> Result<(*mut u8, usize), String> {
    let nlen = page_align(bytes.len());
    let nptr = unsafe { mmap(std::ptr::null_mut(), nlen, PROT_READ | PROT_WRITE, MAP_PRIVATE_ANON, -1, 0) };
    if nptr.is_null() || nptr as isize == -1 {
        return Err("mmap failed for ARM64 AOT native text".into());
    }
    advise_hugepages(nptr, nlen);
    unsafe {
        if !bytes.is_empty() {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), nptr, bytes.len());
        }
        mprotect(nptr, nlen, PROT_READ | PROT_EXEC); // strict W^X!
    }
    Ok((nptr, nlen))
}

fn read_cache_file_mapped(path: &Path) -> Option<MappedArm64Code> {
    let mut file = File::open(path).ok()?;
    let file_len = file.metadata().ok()?.len() as usize;
    if file_len < PAGE_SIZE {
        return None;
    }
    let mut hdr = [0u8; HEADER_LEN];
    file.read_exact(&mut hdr).ok()?;
    if &hdr[0..8] != FILE_MAGIC {
        return None;
    }
    let total_insns = u64::from_le_bytes(hdr[8..16].try_into().ok()?);
    let emitted_bytes = u64::from_le_bytes(hdr[16..24].try_into().ok()?);
    let native_padded_len = u64::from_le_bytes(hdr[24..32].try_into().ok()?) as usize;
    let pcmap_len = u64::from_le_bytes(hdr[32..40].try_into().ok()?) as usize;
    let first_guest_va = u64::from_le_bytes(hdr[40..48].try_into().ok()?);

    if native_padded_len == 0 || (native_padded_len & (PAGE_SIZE - 1)) != 0 || emitted_bytes as usize > native_padded_len {
        return None;
    }
    let pcmap_bytes = pcmap_len.checked_mul(4)?;
    let expected_len = PAGE_SIZE
        .checked_add(native_padded_len)?
        .checked_add(pcmap_bytes)?;
    if file_len != expected_len {
        return None;
    }

    // Zero-copy demand-paged read+exec mapping directly from Linux page cache!
    let mut native_ptr = unsafe {
        mmap(
            std::ptr::null_mut(),
            native_padded_len,
            PROT_READ | PROT_EXEC,
            MAP_PRIVATE,
            file.as_raw_fd(),
            PAGE_SIZE as i64,
        )
    };
    if native_ptr.is_null() || native_ptr as isize == -1 {
        // Fallback if cache filesystem is mounted `noexec`.
        file.seek(SeekFrom::Start(PAGE_SIZE as u64)).ok()?;
        let mut buf = vec![0u8; emitted_bytes as usize];
        file.read_exact(&mut buf).ok()?;
        let (p, l) = map_anon_wx(&buf).ok()?;
        if l != native_padded_len {
            unsafe { munmap(p, l); }
            return None;
        }
        native_ptr = p;
    }

    // Zero-copy demand-paged read-only mmap of the packed `u32` native_off table!
    // Offset `PAGE_SIZE + native_padded_len` is always 4 KiB page-aligned.
    let pc_file_off = (PAGE_SIZE + native_padded_len) as i64;
    let pc_offsets = if pcmap_bytes == 0 {
        PcOffsets::Owned(Vec::new())
    } else {
        #[cfg(target_endian = "little")]
        let mapped = unsafe {
            mmap(
                std::ptr::null_mut(),
                pcmap_bytes,
                PROT_READ,
                MAP_PRIVATE,
                file.as_raw_fd(),
                pc_file_off,
            )
        };
        #[cfg(target_endian = "big")]
        let mapped = std::ptr::null_mut::<u8>();

        if !mapped.is_null() && mapped as isize != -1 {
            PcOffsets::Mmap {
                ptr: mapped as *const u32,
                len: pcmap_len,
                map_len: pcmap_bytes,
            }
        } else {
            if file.seek(SeekFrom::Start(pc_file_off as u64)).is_err() {
                unsafe { munmap(native_ptr, native_padded_len); }
                return None;
            }
            let mut vec = vec![0u32; pcmap_len];
            let pc_byte_slice = unsafe {
                std::slice::from_raw_parts_mut(vec.as_mut_ptr() as *mut u8, pcmap_bytes)
            };
            if file.read_exact(pc_byte_slice).is_err() {
                unsafe { munmap(native_ptr, native_padded_len); }
                return None;
            }
            #[cfg(target_endian = "big")]
            for v in &mut vec {
                *v = u32::from_le(*v);
            }
            PcOffsets::Owned(vec)
        }
    };

    Some(MappedArm64Code {
        native_ptr,
        native_len: native_padded_len,
        emitted_bytes,
        total_insns,
        first_guest_va,
        pc_offsets,
    })
}

fn write_cache_file(
    dir: &Path,
    key: &str,
    total_insns: u64,
    first_guest_va: u64,
    native_text: &[u8],
    pc_offsets: &[u32],
) {
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
    if fs::create_dir_all(dir).is_err() {
        return;
    }
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = dir.join(format!(".tmp.{key}.{}.{seq}", std::process::id()));
    let final_path = dir.join(format!("{key}.aotbin"));
    let native_padded_len = page_align(native_text.len());

    let write_res = (|| -> std::io::Result<()> {
        let mut f = File::create(&tmp_path)?;
        let mut page0 = [0u8; PAGE_SIZE];
        page0[0..8].copy_from_slice(FILE_MAGIC);
        page0[8..16].copy_from_slice(&total_insns.to_le_bytes());
        page0[16..24].copy_from_slice(&(native_text.len() as u64).to_le_bytes());
        page0[24..32].copy_from_slice(&(native_padded_len as u64).to_le_bytes());
        page0[32..40].copy_from_slice(&(pc_offsets.len() as u64).to_le_bytes());
        page0[40..48].copy_from_slice(&first_guest_va.to_le_bytes());
        f.write_all(&page0)?;
        f.write_all(native_text)?;
        let pad_len = native_padded_len - native_text.len();
        if pad_len > 0 {
            let pad = vec![0xCCu8; pad_len]; // INT3 trap padding in executable page tail
            f.write_all(&pad)?;
        }
        #[cfg(target_endian = "little")]
        {
            let pc_bytes = unsafe {
                std::slice::from_raw_parts(pc_offsets.as_ptr() as *const u8, pc_offsets.len() * 4)
            };
            f.write_all(pc_bytes)?;
        }
        #[cfg(target_endian = "big")]
        {
            let mut pc_buf = Vec::with_capacity(pc_offsets.len() * 4);
            for &off in pc_offsets {
                pc_buf.extend_from_slice(&off.to_le_bytes());
            }
            f.write_all(&pc_buf)?;
        }
        f.flush()?;
        Ok(())
    })();

    if write_res.is_ok() {
        let _ = fs::rename(&tmp_path, &final_path);
    } else {
        let _ = fs::remove_file(&tmp_path);
    }
}

/// Loads AOT-translated ARM64 native code via zero-copy `PROT_READ|PROT_EXEC` `mmap` from the
/// Linux on-disk cache if present, or translates `text_bytes`, maps it strictly W^X, and persists
/// the cache atomically for future launches.
pub(crate) fn load_or_translate_mapped(
    text_bytes: &[u8],
    sec_addr: u64,
    preferred_base: u64,
    stub_targets: &HashMap<u64, u32>,
) -> Result<MappedArm64Code, String> {
    let dir = cache_dir();
    let key = dir.as_ref().map(|_| compute_cache_key(text_bytes, sec_addr, preferred_base, stub_targets));
    if let (Some(dir), Some(key)) = (&dir, &key) {
        let path = dir.join(format!("{key}.aotbin"));
        if let Some(cached) = read_cache_file_mapped(&path) {
            return Ok(cached);
        }
    }

    let aot = translate_arm64_text(text_bytes, sec_addr, preferred_base, stub_targets);
    let total_insns = aot.stats.total_insns as u64;
    let emitted_bytes = aot.native_text.len() as u64;
    let pc_offsets: Vec<u32> = aot.pc_map.iter().map(|&(_, off)| off).collect();

    if let (Some(dir), Some(key)) = (&dir, &key) {
        if text_bytes.len() >= 1024 {
            write_cache_file(dir, key, total_insns, sec_addr, &aot.native_text, &pc_offsets);
            // From the file, so that what is not in use need not be in memory.
            if let Some(cached) = read_cache_file_mapped(&dir.join(format!("{key}.aotbin"))) {
                return Ok(cached);
            }
        }
    }

    let (native_ptr, native_len) = map_anon_wx(&aot.native_text)?;
    Ok(MappedArm64Code {
        native_ptr,
        native_len,
        emitted_bytes,
        total_insns,
        first_guest_va: sec_addr,
        pc_offsets: PcOffsets::Owned(pc_offsets),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_round_trip_mmap_and_invalidation() {
        let tmp = std::env::temp_dir().join(format!("omac_arm64_cache_v2_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let mut text = Vec::with_capacity(2048);
        for _ in 0..256 {
            text.extend_from_slice(&0xd503_201fu32.to_le_bytes()); // NOP
            text.extend_from_slice(&0xd65f_03c0u32.to_le_bytes()); // RET
        }
        let mut stubs = HashMap::new();
        stubs.insert(0x1000_0400, 3u32);

        let key1 = compute_cache_key(&text, 0x1000_0000, 0x1000_0000, &stubs);
        let aot = translate_arm64_text(&text, 0x1000_0000, 0x1000_0000, &stubs);
        let offsets: Vec<u32> = aot.pc_map.iter().map(|&(_, off)| off).collect();
        write_cache_file(&tmp, &key1, aot.stats.total_insns as u64, 0x1000_0000, &aot.native_text, &offsets);

        let path = tmp.join(format!("{key1}.aotbin"));
        let loaded = read_cache_file_mapped(&path).expect("valid v2 cache file should mmap");
        assert_eq!(loaded.total_insns, aot.stats.total_insns as u64);
        assert_eq!(loaded.emitted_bytes, aot.native_text.len() as u64);
        assert_eq!(loaded.first_guest_va, 0x1000_0000);
        assert_eq!(loaded.pc_offsets.as_slice(), offsets.as_slice());
        let mapped_bytes = unsafe { std::slice::from_raw_parts(loaded.native_ptr, loaded.emitted_bytes as usize) };
        assert_eq!(mapped_bytes, aot.native_text.as_slice());
        unsafe { munmap(loaded.native_ptr, loaded.native_len); }

        // Changing a single byte, stub slot, or base VA must invalidate the key.
        let mut text2 = text.clone();
        text2[40] ^= 1;
        assert_ne!(key1, compute_cache_key(&text2, 0x1000_0000, 0x1000_0000, &stubs));
        assert_ne!(key1, compute_cache_key(&text, 0x1000_0004, 0x1000_0000, &stubs));
        stubs.insert(0x1000_0400, 4u32);
        assert_ne!(key1, compute_cache_key(&text, 0x1000_0000, 0x1000_0000, &stubs));

        // Corrupt / truncated cache file must be rejected cleanly.
        let mut corrupt = fs::read(&path).unwrap();
        corrupt.truncate(corrupt.len() - 5);
        fs::write(&path, &corrupt).unwrap();
        assert!(read_cache_file_mapped(&path).is_none());

        let _ = fs::remove_dir_all(&tmp);
    }
}
