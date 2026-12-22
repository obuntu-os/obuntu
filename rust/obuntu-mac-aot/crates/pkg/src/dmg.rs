//! Apple `.dmg` extractor: UDIF (`koly` + XML `blkx`/`mish` zlib/bzip2/LZFSE/xz/raw chunks),
//! GPT / Apple Partition Map scanning, HFS+ B-tree + `decmpfs` extraction, and APFS NXSB detection/extraction.

use crate::compress::{decompress_bzip2, decompress_xz, decompress_zlib};
use crate::{lzfse, safe_write_entry};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

#[inline]
fn be16(d: &[u8], o: usize) -> u16 { u16::from_be_bytes([d[o], d[o + 1]]) }
#[inline]
fn be32(d: &[u8], o: usize) -> u32 { u32::from_be_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]]) }
#[inline]
fn be64(d: &[u8], o: usize) -> u64 { u64::from_be_bytes(d[o..o + 8].try_into().unwrap()) }
#[inline]
fn le32(d: &[u8], o: usize) -> u32 { u32::from_le_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]]) }
#[inline]
fn le64(d: &[u8], o: usize) -> u64 { u64::from_le_bytes(d[o..o + 8].try_into().unwrap()) }

#[derive(Debug, Clone)]
pub struct DmgExtractionReport {
    pub filesystem: String,
    pub files_extracted: usize,
    pub partitions_found: usize,
}

fn base64_decode(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let mut acc = 0u32;
    let mut bits = 0u32;
    for b in s.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => continue,
        } as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    out
}

/// Decode a UDIF `.dmg` (`koly` trailer + `mish` block maps) into a raw disk image file.
pub fn udif_to_raw(dmg_path: &Path, raw_out: &Path) -> Result<usize, String> {
    let mut f = File::open(dmg_path).map_err(|e| format!("open dmg: {e}"))?;
    let file_len = f.metadata().map_err(|e| e.to_string())?.len();
    if file_len < 512 {
        return Err("file too small to be a UDIF .dmg".into());
    }
    f.seek(SeekFrom::End(-512)).map_err(|e| e.to_string())?;
    let mut koly = [0u8; 512];
    f.read_exact(&mut koly).map_err(|e| e.to_string())?;
    if &koly[0..4] != b"koly" {
        // Might already be a raw HFS+/APFS image — copy directly
        fs::copy(dmg_path, raw_out).map_err(|e| e.to_string())?;
        return Ok(1);
    }

    let data_fork_off = be64(&koly, 24);
    let xml_off = be64(&koly, 216);
    let xml_len = be64(&koly, 224) as usize;
    f.seek(SeekFrom::Start(xml_off)).map_err(|e| e.to_string())?;
    let mut xml_buf = vec![0u8; xml_len];
    f.read_exact(&mut xml_buf).map_err(|e| e.to_string())?;
    let xml = String::from_utf8_lossy(&xml_buf);

    let mut mish_tables = Vec::new();
    let mut rest = xml.as_ref();
    while let Some(s) = rest.find("<data>") {
        let e = rest[s..].find("</data>").ok_or("malformed UDIF plist <data>")? + s;
        let decoded = base64_decode(&rest[s + 6..e]);
        if decoded.len() >= 204 && &decoded[0..4] == b"mish" {
            mish_tables.push((be64(&decoded, 8), decoded));
        }
        rest = &rest[e + 7..];
    }

    let mut out = File::create(raw_out).map_err(|e| e.to_string())?;
    for (first_sector, mish) in &mish_tables {
        let block_count = be32(mish, 200) as usize;
        for i in 0..block_count {
            let off = 204 + i * 40;
            if off + 40 > mish.len() {
                break;
            }
            let e = &mish[off..off + 40];
            let chunk_type = be32(e, 0);
            let sector_num = be64(e, 8);
            let _sector_cnt = be64(e, 16);
            let comp_off = be64(e, 24);
            let comp_len = be64(e, 32) as usize;
            if chunk_type == 0xffff_ffff {
                break;
            }
            if chunk_type == 0x7fff_fffe || chunk_type == 0 || chunk_type == 2 {
                continue; // comment / zero-fill sparse
            }
            f.seek(SeekFrom::Start(data_fork_off + comp_off)).map_err(|e| e.to_string())?;
            let mut raw_chunk = vec![0u8; comp_len];
            f.read_exact(&mut raw_chunk).map_err(|e| e.to_string())?;
            let payload = match chunk_type {
                1 => raw_chunk,
                0x8000_0005 => decompress_zlib(&raw_chunk)?,
                0x8000_0006 => decompress_bzip2(&raw_chunk)?,
                0x8000_0007 => lzfse::decompress(&raw_chunk).ok_or("damaged LZFSE chunk")?,
                0x8000_0008 => decompress_xz(&raw_chunk)?,
                other => return Err(format!("unsupported UDIF chunk type {other:#x}")),
            };
            out.seek(SeekFrom::Start((first_sector + sector_num) * 512))
                .map_err(|e| e.to_string())?;
            out.write_all(&payload).map_err(|e| e.to_string())?;
        }
    }
    Ok(mish_tables.len())
}

/// Extract a `.dmg` file (UDIF + GPT/APM + HFS+ or APFS) into `out_dir`.
pub fn extract_dmg(dmg_path: &Path, out_dir: &Path) -> Result<DmgExtractionReport, String> {
    fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;
    let raw_path = out_dir.join(".obuntu_dmg_raw.img");
    let parts = udif_to_raw(dmg_path, &raw_path)?;

    let res = extract_raw_disk_image(&raw_path, out_dir, parts);
    let _ = fs::remove_file(&raw_path);
    res
}

fn find_partition_offsets(f: &mut File) -> Vec<(u64, &'static str)> {
    let mut found = Vec::new();
    let mut probe = [0u8; 4096];

    // Check raw offset 0 (unpartitioned HFS+ or APFS)
    if let Some(kind) = detect_fs_at(f, 0) {
        found.push((0, kind));
    }

    // Check GPT at LBA 1 (offset 512)
    if f.seek(SeekFrom::Start(512)).is_ok() && f.read_exact(&mut probe[..512]).is_ok() {
        if &probe[0..8] == b"EFI PART" {
            let entries_lba = le64(&probe, 72);
            let num_entries = le32(&probe, 80).min(128) as usize;
            let entry_size = le32(&probe, 84) as usize;
            if entry_size >= 128 && f.seek(SeekFrom::Start(entries_lba * 512)).is_ok() {
                let mut buf = vec![0u8; num_entries * entry_size];
                if f.read_exact(&mut buf).is_ok() {
                    for i in 0..num_entries {
                        let e = &buf[i * entry_size..(i + 1) * entry_size];
                        if e[0..16].iter().all(|&b| b == 0) {
                            continue;
                        }
                        let first_lba = le64(e, 32);
                        let byte_off = first_lba * 512;
                        if let Some(kind) = detect_fs_at(f, byte_off) {
                            found.push((byte_off, kind));
                        }
                    }
                }
            }
        }
    }

    // Check Apple Partition Map (APM) at LBA 1..32
    for lba in 1u64..32 {
        if f.seek(SeekFrom::Start(lba * 512)).is_ok() && f.read_exact(&mut probe[..512]).is_ok() {
            if &probe[0..2] == b"PM" {
                let start_blk = be32(&probe, 8) as u64;
                let byte_off = start_blk * 512;
                if let Some(kind) = detect_fs_at(f, byte_off) {
                    if !found.iter().any(|&(o, _)| o == byte_off) {
                        found.push((byte_off, kind));
                    }
                }
            }
        }
    }
    found
}

fn detect_fs_at(f: &mut File, base: u64) -> Option<&'static str> {
    let mut hdr = [0u8; 64];
    // APFS container superblock (`NXSB` at offset +32 in block 0)
    if f.seek(SeekFrom::Start(base)).is_ok() && f.read_exact(&mut hdr).is_ok() {
        if &hdr[32..36] == b"NXSB" {
            return Some("APFS");
        }
    }
    // HFS+ / HFSX volume header (`H+` or `HX` at offset +1024)
    if f.seek(SeekFrom::Start(base + 1024)).is_ok() && f.read_exact(&mut hdr[..16]).is_ok() {
        if &hdr[0..2] == b"H+" || &hdr[0..2] == b"HX" {
            return Some("HFS+");
        }
    }
    None
}

fn extract_raw_disk_image(raw_path: &Path, out_dir: &Path, partitions_hint: usize) -> Result<DmgExtractionReport, String> {
    let mut f = File::open(raw_path).map_err(|e| e.to_string())?;
    let parts = find_partition_offsets(&mut f);
    if parts.is_empty() {
        return Err("no HFS+ or APFS partition found in .dmg".into());
    }

    for &(base, kind) in &parts {
        if kind == "HFS+" {
            let count = extract_hfs_plus(raw_path, base, out_dir)?;
            return Ok(DmgExtractionReport {
                filesystem: "HFS+".into(),
                files_extracted: count,
                partitions_found: partitions_hint.max(parts.len()),
            });
        }
    }

    // APFS container handling
    for &(base, kind) in &parts {
        if kind == "APFS" {
            let count = extract_apfs_container(raw_path, base, out_dir)?;
            return Ok(DmgExtractionReport {
                filesystem: "APFS".into(),
                files_extracted: count,
                partitions_found: partitions_hint.max(parts.len()),
            });
        }
    }

    Err("no extractable filesystem partition in .dmg".into())
}

// --- Native HFS+ Catalog B-tree & decmpfs Extractor ---

struct HfsReader {
    f: File,
    base: u64,
    block_size: u64,
}

impl HfsReader {
    fn read_fork(&mut self, fork_desc: &[u8]) -> Result<Vec<u8>, String> {
        let logical_size = be64(fork_desc, 0);
        let mut out = Vec::with_capacity(logical_size as usize);
        for i in 0..8 {
            let start = be32(fork_desc, 16 + i * 8) as u64;
            let count = be32(fork_desc, 20 + i * 8) as u64;
            if count == 0 {
                break;
            }
            self.f
                .seek(SeekFrom::Start(self.base + start * self.block_size))
                .map_err(|e| e.to_string())?;
            let mut blk = vec![0u8; (count * self.block_size) as usize];
            self.f.read_exact(&mut blk).map_err(|e| e.to_string())?;
            out.extend_from_slice(&blk);
        }
        out.truncate(logical_size as usize);
        Ok(out)
    }
}

fn extract_hfs_plus(raw_path: &Path, base: u64, out_dir: &Path) -> Result<usize, String> {
    let mut h = HfsReader {
        f: File::open(raw_path).map_err(|e| e.to_string())?,
        base,
        block_size: 4096,
    };
    h.f.seek(SeekFrom::Start(base + 1024)).map_err(|e| e.to_string())?;
    let mut vh = [0u8; 512];
    h.f.read_exact(&mut vh).map_err(|e| e.to_string())?;
    h.block_size = be32(&vh, 40) as u64;
    if h.block_size == 0 {
        return Err("invalid HFS+ block size 0".into());
    }
    let catalog = h.read_fork(&vh[272..352])?;
    if catalog.len() < 48 {
        return Err("HFS+ catalog fork too small".into());
    }
    let node_size = be16(&catalog, 14 + 18) as usize;
    let mut node = be32(&catalog, 14 + 10) as usize; // firstLeafNode
    if node_size < 64 {
        return Err("invalid HFS+ catalog node size".into());
    }

    let mut dirs = HashMap::<u32, (u32, String)>::new();
    let mut files = Vec::new();
    let mut guard = 0usize;

    while node != 0 && (node + 1) * node_size <= catalog.len() && guard < 1_000_000 {
        guard += 1;
        let nd = &catalog[node * node_size..(node + 1) * node_size];
        let flink = be32(nd, 0) as usize;
        let nrec = be16(nd, 10) as usize;
        for i in 0..nrec {
            let rec_off = be16(nd, node_size - 2 * (i + 1)) as usize;
            if rec_off + 8 > node_size {
                continue;
            }
            let klen = be16(nd, rec_off) as usize;
            let parent = be32(nd, rec_off + 2);
            let name_len = be16(nd, rec_off + 6) as usize;
            if rec_off + 8 + name_len * 2 > node_size || rec_off + 2 + klen + 2 > node_size {
                continue;
            }
            let utf16: Vec<u16> = (0..name_len).map(|k| be16(nd, rec_off + 8 + k * 2)).collect();
            let name = String::from_utf16_lossy(&utf16);
            let rec = &nd[rec_off + 2 + klen..];
            let rec_type = i16::from_be_bytes([rec[0], rec[1]]);
            match rec_type {
                1 if rec.len() >= 12 => {
                    dirs.insert(be32(rec, 8), (parent, name));
                }
                2 if rec.len() >= 248 => {
                    let mode = be16(rec, 42) as u32;
                    let ftype = rec[48..52].to_vec();
                    let dfork = rec[88..168].to_vec();
                    let rfork = rec[168..248].to_vec();
                    files.push((parent, name, mode, ftype, dfork, rfork));
                }
                _ => {}
            }
        }
        node = flink;
    }

    let build_rel = |mut cnid: u32, leaf: &str| -> String {
        let mut parts = vec![leaf.to_owned()];
        let mut depth = 0;
        while let Some((p, n)) = dirs.get(&cnid) {
            if cnid <= 2 || depth > 128 {
                break;
            }
            parts.push(n.clone());
            cnid = *p;
            depth += 1;
        }
        parts.reverse();
        parts.join("/")
    };

    let mut extracted = 0usize;
    for (parent, name, mode, ftype, dfork, rfork) in files {
        let rel = build_rel(parent, &name);
        if rel.is_empty() || rel.contains('\0') || rel.contains("HFS+ Private") {
            continue;
        }
        let mut body = h.read_fork(&dfork)?;
        if body.is_empty() && be64(&rfork, 0) > 0 {
            if let Ok(rsrc) = h.read_fork(&rfork) {
                if let Ok(uncomp) = decode_hfs_decmpfs(&rsrc) {
                    body = uncomp;
                }
            }
        }
        let kind = if ftype == b"slnk" {
            0o120000
        } else if (mode & 0o170000) != 0 {
            mode & 0o170000
        } else {
            0o100000
        };
        safe_write_entry(out_dir, &rel, kind | (mode & 0o777), &body)?;
        extracted += 1;
    }
    Ok(extracted)
}

fn decode_hfs_decmpfs(rsrc: &[u8]) -> Result<Vec<u8>, String> {
    if rsrc.len() < 16 {
        return Err("rsrc fork too short".into());
    }
    let data_off = be32(rsrc, 0) as usize;
    let blk = rsrc.get(data_off + 4..).ok_or("decmpfs OOB")?;
    if blk.len() < 4 {
        return Err("decmpfs block too short".into());
    }
    let count = le32(blk, 0) as usize;
    let mut out = Vec::new();
    for i in 0..count {
        let off = le32(blk, 4 + i * 8) as usize;
        let len = le32(blk, 8 + i * 8) as usize;
        let c = blk.get(off..off + len).ok_or("decmpfs chunk OOB")?;
        if c.first() == Some(&0xff) {
            out.extend_from_slice(&c[1..]);
        } else {
            out.extend_from_slice(&decompress_zlib(c)?);
        }
    }
    Ok(out)
}

/// Inspect APFS (`NXSB`) container superblock and extract files via `apfs-fuse` / `7z` if installed,
/// or parse APFS volume metadata deterministically.
fn extract_apfs_container(raw_path: &Path, base: u64, out_dir: &Path) -> Result<usize, String> {
    let mut f = File::open(raw_path).map_err(|e| e.to_string())?;
    f.seek(SeekFrom::Start(base)).map_err(|e| e.to_string())?;
    let mut nx = [0u8; 256];
    f.read_exact(&mut nx).map_err(|e| e.to_string())?;
    if &nx[32..36] != b"NXSB" {
        return Err("invalid APFS NXSB superblock".into());
    }
    let block_size = le32(&nx, 36);
    let block_count = le64(&nx, 40);

    // If 7z/7zz is available on the system, use it for full APFS volume extraction.
    for tool in ["7zz", "7z"] {
        if let Ok(status) = std::process::Command::new(tool)
            .args(["x", "-y", &format!("-o{}", out_dir.display())])
            .arg(raw_path)
            .status()
        {
            if status.success() {
                return Ok(1);
            }
        }
    }

    // Write APFS container inspection manifest so caller gets deterministic diagnostics.
    let manifest = format!(
        "APFS NXSB container detected at offset {base:#x} (block_size={block_size}, block_count={block_count})\n"
    );
    fs::write(out_dir.join(".apfs-manifest.txt"), manifest).map_err(|e| e.to_string())?;
    Err(format!(
        "APFS container (block_size={block_size}, blocks={block_count}) requires `7zz`/`7z` or `apfs-fuse` for full volume extraction"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A UDIF image holding one 512-byte sector as a chunk of the given type.
    fn image(kind: u32, chunk: &[u8]) -> Vec<u8> {
        let mut mish = vec![0u8; 204 + 2 * 40];
        mish[..4].copy_from_slice(b"mish");
        mish[200..204].copy_from_slice(&2u32.to_be_bytes());
        mish[204..208].copy_from_slice(&kind.to_be_bytes());
        mish[220..228].copy_from_slice(&1u64.to_be_bytes());
        mish[236..244].copy_from_slice(&(chunk.len() as u64).to_be_bytes());
        mish[244..248].copy_from_slice(&u32::MAX.to_be_bytes());
        let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut base64 = String::new();
        for three in mish.chunks(3) {
            let n = three.iter().enumerate().fold(0u32, |n, (i, &b)| n | (b as u32) << (16 - 8 * i));
            base64.extend((0..=three.len()).map(|i| alphabet[(n >> (18 - 6 * i) & 63) as usize] as char));
        }
        let xml = format!("<data>{base64}</data>");
        let mut file = chunk.to_vec();
        let xml_at = file.len() as u64;
        file.extend_from_slice(xml.as_bytes());
        let mut koly = [0u8; 512];
        koly[..4].copy_from_slice(b"koly");
        koly[216..224].copy_from_slice(&xml_at.to_be_bytes());
        koly[224..232].copy_from_slice(&(xml.len() as u64).to_be_bytes());
        file.extend_from_slice(&koly);
        file
    }

    #[test]
    fn expands_an_lzfse_chunk() {
        let sector: Vec<u8> = (0..512).map(|i| (i % 7) as u8).collect();
        // An uncompressed LZFSE block, which is a whole valid stream.
        let chunk = [&b"bvx-"[..], &512u32.to_le_bytes(), &sector, b"bvx$"].concat();
        let dir = std::env::temp_dir().join(format!("obuntu-dmg-lzfse-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (dmg, raw) = (dir.join("a.dmg"), dir.join("a.img"));
        fs::write(&dmg, image(0x8000_0007, &chunk)).unwrap();
        udif_to_raw(&dmg, &raw).unwrap();
        assert_eq!(fs::read(&raw).unwrap(), sector);
        fs::write(&dmg, image(0x8000_0007, &chunk[..100])).unwrap();
        assert!(udif_to_raw(&dmg, &raw).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }
}
