//! Apple `.dmg` extractor: UDIF (`koly` + XML `blkx`/`mish` zlib/bzip2/LZFSE/xz/raw chunks),
//! and GPT / Apple Partition Map scanning. `hfs` and `apfs` read the files.

use crate::compress::{decompress_bzip2, decompress_xz, decompress_zlib};
use crate::{apfs, hfs, lzfse};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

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

/// Apple's oldest disk image compression: literal runs, and copies from what is already written.
fn decompress_adc(src: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < src.len() {
        let c = src[at] as usize;
        if c & 0x80 != 0 {
            let len = (c & 0x7f) + 1;
            out.extend_from_slice(src.get(at + 1..at + 1 + len)?);
            at += 1 + len;
            continue;
        }
        let b = |i: usize| src.get(at + i).map(|&b| b as usize);
        let (len, back, used) = if c & 0x40 != 0 {
            ((c & 0x3f) + 4, (b(1)? << 8 | b(2)?) + 1, 3)
        } else {
            ((c >> 2 & 0xf) + 3, ((c & 3) << 8 | b(1)?) + 1, 2)
        };
        let from = out.len().checked_sub(back)?;
        (0..len).for_each(|i| out.push(out[from + i]));
        at += used;
    }
    Some(out)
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
    let mut end = 0;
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
            let sector_cnt = be64(e, 16);
            let comp_off = be64(e, 24);
            let comp_len = be64(e, 32) as usize;
            if chunk_type == 0xffff_ffff {
                break;
            }
            end = end.max((first_sector + sector_num + sector_cnt) * 512);
            if chunk_type == 0x7fff_fffe || chunk_type == 0 || chunk_type == 2 {
                continue; // comment / zero-fill sparse
            }
            f.seek(SeekFrom::Start(data_fork_off + comp_off)).map_err(|e| e.to_string())?;
            let mut raw_chunk = vec![0u8; comp_len];
            f.read_exact(&mut raw_chunk).map_err(|e| e.to_string())?;
            let payload = match chunk_type {
                1 => raw_chunk,
                0x8000_0004 => decompress_adc(&raw_chunk).ok_or("damaged ADC chunk")?,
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
    // Empty space at the end of the disk is only counted, not stored.
    if out.metadata().map_err(|e| e.to_string())?.len() < end {
        out.set_len(end).map_err(|e| e.to_string())?;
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
            let count = hfs::extract(raw_path, base, out_dir)?;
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
            let count = apfs::extract(raw_path, base, out_dir)?;
            return Ok(DmgExtractionReport {
                filesystem: "APFS".into(),
                files_extracted: count,
                partitions_found: partitions_hint.max(parts.len()),
            });
        }
    }

    Err("no extractable filesystem partition in .dmg".into())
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
    fn expands_adc() {
        // "abc", a short copy of 3 from 3 back, a long copy of 5 from 1 back.
        assert_eq!(decompress_adc(&[0x82, b'a', b'b', b'c', 0x00, 2, 0x41, 0, 0]).unwrap(), b"abcabcccccc");
        assert!(decompress_adc(&[0x00, 9]).is_none());
        assert!(decompress_adc(&[0x85, b'a']).is_none());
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
