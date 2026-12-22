//! On-disk translation cache (`~/.cache/obuntu-mac/rosetta`) for Obuntu Rosetta.
//!
//! Each arm64 Mach-O image gets a cache file keyed by a content fingerprint of
//! the binary. Cached native x86-64 blocks carry compact relocation records so
//! they can be copied straight into a W^X code chunk at any ASLR slide without
//! re-decoding or re-translating the guest A64 instructions.

use super::x64::{Reloc, RelocKind};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

const MAGIC: [u8; 8] = *b"OROC\x01\x00\x00\x00";
/// Bump whenever JIT codegen or Cpu layout changes.
const ABI_TAG: u64 = 0x2026_1216_0001_0001;

#[derive(Clone, Debug)]
pub struct CachedBlock {
    pub guest_rva: u64,
    pub guest_len: u32,
    pub code: Vec<u8>,
    pub relocs: Vec<Reloc>,
    /// For each chainable exit: `(slot_idx, unlinked_code_offset)`
    pub exits: Vec<(u8, u32)>,
    /// Mapping `(native_off, guest_off)` for precise fault reporting
    pub insn_map: Vec<(u16, u16)>,
}

/// Fast, deterministic content fingerprint for a Mach-O slice.
pub fn fingerprint(path: &str, data: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |bytes: &[u8]| {
        for &b in bytes {
            h ^= b as u64;
            h = h.wrapping_mul(0x1000_0000_01b3);
        }
    };
    mix(&(data.len() as u64).to_le_bytes());
    let head = data.len().min(4096);
    mix(&data[..head]);
    if data.len() > 8192 {
        let mid = data.len() / 2;
        mix(&data[mid..mid + 4096.min(data.len() - mid)]);
    }
    if data.len() > 4096 {
        mix(&data[data.len() - 4096..]);
    }
    // Include basename for readability/uniqueness
    if let Some(name) = path.rsplit('/').next() {
        mix(name.as_bytes());
    }
    h
}

pub fn cache_dir() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("OBUNTU_MAC_ROSETTA_CACHE") {
        if p == "0" || p == "off" || p.is_empty() {
            return None;
        }
        return Some(PathBuf::from(p));
    }
    if let Ok(xdg) = std::env::var("XDG_CACHE_HOME") {
        if !xdg.is_empty() {
            return Some(PathBuf::from(xdg).join("obuntu-mac").join("rosetta"));
        }
    }
    let home = std::env::var("HOME").ok()?;
    if home.is_empty() {
        return None;
    }
    Some(PathBuf::from(home).join(".cache").join("obuntu-mac").join("rosetta"))
}

fn cache_path(fp: u64) -> Option<PathBuf> {
    Some(cache_dir()?.join(format!("{fp:016x}.rcache")))
}

pub fn load_image_cache(fp: u64) -> HashMap<u64, CachedBlock> {
    let mut map = HashMap::new();
    let Some(path) = cache_path(fp) else { return map };
    let Ok(bytes) = fs::read(&path) else { return map };
    if bytes.len() < 28 || bytes[..8] != MAGIC {
        return map;
    }
    let abi = u64::from_le_bytes(bytes[8..16].try_into().unwrap());
    let file_fp = u64::from_le_bytes(bytes[16..24].try_into().unwrap());
    let nblocks = u32::from_le_bytes(bytes[24..28].try_into().unwrap()) as usize;
    if abi != ABI_TAG || file_fp != fp || nblocks > 500_000 {
        return map;
    }
    let mut p = 28usize;
    let rd_u8 = |b: &[u8], p: &mut usize| -> Option<u8> {
        let v = *b.get(*p)?;
        *p += 1;
        Some(v)
    };
    let rd_u16 = |b: &[u8], p: &mut usize| -> Option<u16> {
        let s = b.get(*p..*p + 2)?;
        *p += 2;
        Some(u16::from_le_bytes(s.try_into().unwrap()))
    };
    let rd_u32 = |b: &[u8], p: &mut usize| -> Option<u32> {
        let s = b.get(*p..*p + 4)?;
        *p += 4;
        Some(u32::from_le_bytes(s.try_into().unwrap()))
    };
    let rd_u64 = |b: &[u8], p: &mut usize| -> Option<u64> {
        let s = b.get(*p..*p + 8)?;
        *p += 8;
        Some(u64::from_le_bytes(s.try_into().unwrap()))
    };

    for _ in 0..nblocks {
        let Some(guest_rva) = rd_u64(&bytes, &mut p) else { break };
        let Some(guest_len) = rd_u32(&bytes, &mut p) else { break };
        let Some(code_len) = rd_u32(&bytes, &mut p) else { break };
        if code_len as usize > 1 << 20 || p + code_len as usize > bytes.len() {
            break;
        }
        let code = bytes[p..p + code_len as usize].to_vec();
        p += code_len as usize;

        let Some(nrelocs) = rd_u16(&bytes, &mut p) else { break };
        let mut relocs = Vec::with_capacity(nrelocs as usize);
        let mut ok = true;
        for _ in 0..nrelocs {
            let (Some(code_off), Some(k), Some(addend)) = (rd_u32(&bytes, &mut p), rd_u8(&bytes, &mut p), rd_u64(&bytes, &mut p)) else {
                ok = false;
                break;
            };
            let kind = match k {
                1 => RelocKind::ImageBase,
                2 => RelocKind::ExitSlot,
                _ => {
                    ok = false;
                    break;
                }
            };
            relocs.push(Reloc { code_off, kind, addend: addend as i64 });
        }
        if !ok {
            break;
        }

        let Some(nexits) = rd_u8(&bytes, &mut p) else { break };
        let mut exits = Vec::with_capacity(nexits as usize);
        for _ in 0..nexits {
            let (Some(idx), Some(off)) = (rd_u8(&bytes, &mut p), rd_u32(&bytes, &mut p)) else {
                ok = false;
                break;
            };
            exits.push((idx, off));
        }
        if !ok {
            break;
        }

        let Some(ninsns) = rd_u16(&bytes, &mut p) else { break };
        let mut insn_map = Vec::with_capacity(ninsns as usize);
        for _ in 0..ninsns {
            let (Some(no), Some(go)) = (rd_u16(&bytes, &mut p), rd_u16(&bytes, &mut p)) else {
                ok = false;
                break;
            };
            insn_map.push((no, go));
        }
        if !ok {
            break;
        }

        map.insert(guest_rva, CachedBlock { guest_rva, guest_len, code, relocs, exits, insn_map });
    }
    map
}

pub fn save_image_cache(fp: u64, blocks: &HashMap<u64, CachedBlock>) {
    if blocks.is_empty() {
        return;
    }
    let Some(dir) = cache_dir() else { return };
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    let Some(path) = cache_path(fp) else { return };
    let mut out = Vec::with_capacity(28 + blocks.len() * 128);
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&ABI_TAG.to_le_bytes());
    out.extend_from_slice(&fp.to_le_bytes());
    out.extend_from_slice(&(blocks.len() as u32).to_le_bytes());
    for b in blocks.values() {
        out.extend_from_slice(&b.guest_rva.to_le_bytes());
        out.extend_from_slice(&b.guest_len.to_le_bytes());
        out.extend_from_slice(&(b.code.len() as u32).to_le_bytes());
        out.extend_from_slice(&b.code);
        out.extend_from_slice(&(b.relocs.len() as u16).to_le_bytes());
        for r in &b.relocs {
            out.extend_from_slice(&r.code_off.to_le_bytes());
            out.push(r.kind as u8);
            out.extend_from_slice(&(r.addend as u64).to_le_bytes());
        }
        out.push(b.exits.len() as u8);
        for &(idx, off) in &b.exits {
            out.push(idx);
            out.extend_from_slice(&off.to_le_bytes());
        }
        out.extend_from_slice(&(b.insn_map.len() as u16).to_le_bytes());
        for &(no, go) in &b.insn_map {
            out.extend_from_slice(&no.to_le_bytes());
            out.extend_from_slice(&go.to_le_bytes());
        }
    }
    let tmp = path.with_extension(format!("rcache.{}.tmp", std::process::id()));
    if fs::write(&tmp, &out).is_ok() {
        let _ = fs::rename(&tmp, &path);
    }
}
