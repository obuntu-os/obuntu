//! Pure-Rust ZIP extractor (method 0 Store + method 8 Deflate via `libz.so.1`) and
//! unified `.tar` / `.tar.gz` / `.tar.bz2` / `.tar.xz` / `.tar.zst` archive unpacker.

use crate::compress::{decompress_bzip2, decompress_gzip, decompress_raw_deflate, decompress_xz, decompress_zstd};
use crate::safe_write_entry;
use std::fs;
use std::path::Path;

#[inline]
fn le16(d: &[u8], o: usize) -> u16 { u16::from_le_bytes([d[o], d[o + 1]]) }
#[inline]
fn le32(d: &[u8], o: usize) -> u32 { u32::from_le_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]]) }

/// Extract a `.zip` archive (supports Store and Deflate + Unix mode/symlink preservation).
pub fn extract_zip(zip_path: &Path, out_dir: &Path) -> Result<usize, String> {
    let data = fs::read(zip_path).map_err(|e| format!("read zip: {e}"))?;
    fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;

    // Locate End-of-Central-Directory (EOCD: PK\x05\x06)
    let search_start = data.len().saturating_sub(65557);
    let eocd_pos = (search_start..=data.len().saturating_sub(22))
        .rev()
        .find(|&i| &data[i..i + 4] == b"PK\x05\x06")
        .ok_or("not a valid ZIP archive (missing EOCD)")?;

    let entry_count = le16(&data, eocd_pos + 10) as usize;
    let cd_offset = le32(&data, eocd_pos + 16) as usize;

    let mut pos = cd_offset;
    let mut extracted = 0usize;
    for _ in 0..entry_count {
        if pos + 46 > data.len() || &data[pos..pos + 4] != b"PK\x01\x02" {
            break;
        }
        let method = le16(&data, pos + 10);
        let comp_size = le32(&data, pos + 20) as usize;
        let name_len = le16(&data, pos + 28) as usize;
        let extra_len = le16(&data, pos + 30) as usize;
        let comment_len = le16(&data, pos + 32) as usize;
        let ext_attr = le32(&data, pos + 38);
        let local_off = le32(&data, pos + 42) as usize;
        let name = String::from_utf8_lossy(&data[pos + 46..pos + 46 + name_len]).into_owned();
        pos += 46 + name_len + extra_len + comment_len;

        if name.starts_with("__MACOSX/") {
            continue;
        }
        let unix_mode = ext_attr >> 16;
        let mode = if (unix_mode & 0o170000) != 0 {
            unix_mode
        } else if name.ends_with('/') {
            0o040755
        } else {
            0o100644
        };

        if name.ends_with('/') {
            safe_write_entry(out_dir, &name, 0o040755, &[])?;
            continue;
        }
        if local_off + 30 > data.len() || &data[local_off..local_off + 4] != b"PK\x03\x04" {
            continue;
        }
        let l_name_len = le16(&data, local_off + 26) as usize;
        let l_extra_len = le16(&data, local_off + 28) as usize;
        let payload_start = local_off + 30 + l_name_len + l_extra_len;
        let comp = data
            .get(payload_start..payload_start.saturating_add(comp_size))
            .ok_or("zip entry payload out of bounds")?;
        let body = match method {
            0 => comp.to_vec(),
            8 => decompress_raw_deflate(comp)?,
            other => return Err(format!("unsupported ZIP compression method {other}")),
        };
        safe_write_entry(out_dir, &name, mode, &body)?;
        extracted += 1;
    }
    Ok(extracted)
}

/// Extract `.tar`, `.tar.gz`/`.tgz`, `.tar.bz2`, `.tar.xz`, or `.tar.zst` (POSIX ustar + PAX).
pub fn extract_tar(tar_path: &Path, out_dir: &Path) -> Result<usize, String> {
    let raw = fs::read(tar_path).map_err(|e| format!("read tar: {e}"))?;
    fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;

    let tar_bytes = if raw.starts_with(&[0x1f, 0x8b]) {
        decompress_gzip(&raw)?
    } else if raw.starts_with(b"BZh") {
        decompress_bzip2(&raw)?
    } else if raw.starts_with(&[0xfd, b'7', b'z', b'X', b'Z', 0]) {
        decompress_xz(&raw)?
    } else if raw.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]) {
        decompress_zstd(&raw)?
    } else {
        raw
    };

    let mut pos = 0usize;
    let mut extracted = 0usize;
    let mut long_name_override: Option<String> = None;

    while pos + 512 <= tar_bytes.len() {
        let hdr = &tar_bytes[pos..pos + 512];
        if hdr.iter().all(|&b| b == 0) {
            break;
        }
        pos += 512;
        let read_str = |s: &[u8]| -> String {
            let end = s.iter().position(|&c| c == 0).unwrap_or(s.len());
            String::from_utf8_lossy(&s[..end]).into_owned()
        };
        let parse_oct = |s: &[u8]| -> u64 {
            let txt = read_str(s);
            u64::from_str_radix(txt.trim(), 8).unwrap_or(0)
        };

        let prefix = read_str(&hdr[345..500]);
        let short_name = read_str(&hdr[0..100]);
        let mut name = if prefix.is_empty() {
            short_name
        } else {
            format!("{prefix}/{short_name}")
        };
        if let Some(ov) = long_name_override.take() {
            name = ov;
        }
        let mode = parse_oct(&hdr[100..108]) as u32;
        let size = parse_oct(&hdr[124..136]) as usize;
        let typeflag = hdr[156];
        let linkname = read_str(&hdr[157..257]);

        let padded = (size + 511) & !511;
        if pos + size > tar_bytes.len() {
            break;
        }
        let body = &tar_bytes[pos..pos + size];
        pos += padded.min(tar_bytes.len() - pos);

        match typeflag {
            b'L' => {
                // GNU LongLink filename
                long_name_override = Some(read_str(body));
            }
            b'x' | b'g' => {
                // PAX extended header: extract `path=...` if present
                let text = String::from_utf8_lossy(body);
                for line in text.lines() {
                    if let Some((_, rest)) = line.split_once(' ') {
                        if let Some(p) = rest.strip_prefix("path=") {
                            long_name_override = Some(p.to_owned());
                        }
                    }
                }
            }
            b'5' => {
                safe_write_entry(out_dir, &name, 0o040755, &[])?;
            }
            b'2' => {
                safe_write_entry(out_dir, &name, 0o120777, linkname.as_bytes())?;
                extracted += 1;
            }
            b'0' | 0 => {
                safe_write_entry(out_dir, &name, 0o100000 | (mode & 0o777), body)?;
                extracted += 1;
            }
            _ => {}
        }
    }
    Ok(extracted)
}
