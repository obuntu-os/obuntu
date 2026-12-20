//! Apple `.pkg` installer extractor: `xar!` archive + zlib XML TOC + `pbzx` (XZ/raw) +
//! gzip/cpio (`070707` ODC & `070701` newc) payload unpacking.

use crate::compress::{decompress_gzip, decompress_xz, decompress_zlib};
use crate::safe_write_entry;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

#[inline]
fn be16(d: &[u8], o: usize) -> u16 { u16::from_be_bytes([d[o], d[o + 1]]) }
#[inline]
fn be64(d: &[u8], o: usize) -> u64 { u64::from_be_bytes(d[o..o + 8].try_into().unwrap()) }

#[derive(Default, Debug)]
struct XarFile {
    name: String,
    kind: String,
    offset: u64,
    length: u64,
    encoding: String,
    children: Vec<XarFile>,
}

#[derive(Debug, Clone)]
pub struct PkgExtractionReport {
    pub xar_entries: usize,
    pub payload_files_extracted: usize,
}

/// Extract an Apple `.pkg` (xar -> Payload -> pbzx/gzip -> cpio) into `out_dir`.
pub fn extract_pkg(pkg_path: &Path, out_dir: &Path) -> Result<PkgExtractionReport, String> {
    fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;
    let mut f = File::open(pkg_path).map_err(|e| format!("open pkg: {e}"))?;
    let mut hdr = [0u8; 28];
    f.read_exact(&mut hdr).map_err(|e| e.to_string())?;
    if &hdr[0..4] != b"xar!" {
        return Err("not a valid xar! .pkg archive".into());
    }
    let header_size = be16(&hdr, 4) as u64;
    let toc_comp_len = be64(&hdr, 8) as usize;
    f.seek(SeekFrom::Start(header_size)).map_err(|e| e.to_string())?;
    let mut toc_comp = vec![0u8; toc_comp_len];
    f.read_exact(&mut toc_comp).map_err(|e| e.to_string())?;
    let toc_xml_bytes = decompress_zlib(&toc_comp)?;
    let toc_xml = String::from_utf8_lossy(&toc_xml_bytes);
    let tree = parse_xar_toc(&toc_xml);
    let heap_base = header_size + (toc_comp_len as u64);

    let mut report = PkgExtractionReport {
        xar_entries: 0,
        payload_files_extracted: 0,
    };
    extract_xar_nodes(&mut f, heap_base, &tree, out_dir, &mut report)?;
    Ok(report)
}

fn extract_xar_nodes(
    f: &mut File,
    heap_base: u64,
    nodes: &[XarFile],
    out_dir: &Path,
    report: &mut PkgExtractionReport,
) -> Result<(), String> {
    for node in nodes {
        report.xar_entries += 1;
        if node.kind == "directory" || !node.children.is_empty() {
            extract_xar_nodes(f, heap_base, &node.children, out_dir, report)?;
            continue;
        }
        if node.name == "Payload" && node.length > 0 {
            f.seek(SeekFrom::Start(heap_base + node.offset))
                .map_err(|e| e.to_string())?;
            let mut raw = vec![0u8; node.length as usize];
            f.read_exact(&mut raw).map_err(|e| e.to_string())?;
            let body = if node.encoding.contains("zlib") {
                decompress_zlib(&raw)?
            } else {
                raw
            };
            let cpio_stream = unpack_payload_stream(&body)?;
            report.payload_files_extracted += extract_cpio(&cpio_stream, out_dir)?;
        }
    }
    Ok(())
}

/// Unpack a `.pkg` `Payload` stream: supports `pbzx` (XZ/raw chunked), `gzip` (`1f 8b`), or raw `cpio`.
pub fn unpack_payload_stream(data: &[u8]) -> Result<Vec<u8>, String> {
    if data.starts_with(b"pbzx") {
        let mut out = Vec::new();
        let mut pos = 12usize; // 4-byte magic + 8-byte flags
        while pos + 16 <= data.len() {
            let uncomp_len = be64(data, pos) as usize;
            let comp_len = be64(data, pos + 8) as usize;
            pos += 16;
            if pos + comp_len > data.len() {
                break;
            }
            let chunk = &data[pos..pos + comp_len];
            pos += comp_len;
            if comp_len == uncomp_len {
                out.extend_from_slice(chunk);
            } else if chunk.starts_with(&[0xfd, b'7', b'z', b'X', b'Z', 0]) {
                out.extend_from_slice(&decompress_xz(chunk)?);
            } else {
                out.extend_from_slice(chunk);
            }
        }
        return Ok(out);
    }
    if data.starts_with(&[0x1f, 0x8b]) {
        return decompress_gzip(data);
    }
    if data.starts_with(&[0xfd, b'7', b'z', b'X', b'Z', 0]) {
        return decompress_xz(data);
    }
    Ok(data.to_vec())
}

/// Extract both `070707` (ODC / macOS standard) and `070701`/`070702` (SVR4 newc) CPIO streams.
pub fn extract_cpio(data: &[u8], out_dir: &Path) -> Result<usize, String> {
    let mut pos = 0usize;
    let mut count = 0usize;

    while pos + 6 <= data.len() {
        if &data[pos..pos + 6] == b"070707" {
            // ODC ASCII CPIO header (76 bytes)
            if pos + 76 > data.len() {
                break;
            }
            let parse_oct = |a: usize, b: usize| -> usize {
                let s = std::str::from_utf8(&data[pos + a..pos + b]).unwrap_or("0");
                usize::from_str_radix(s.trim(), 8).unwrap_or(0)
            };
            let mode = parse_oct(18, 24) as u32;
            let namesize = parse_oct(59, 65);
            let filesize = parse_oct(65, 76);
            pos += 76;
            if pos + namesize + filesize > data.len() {
                break;
            }
            let name = String::from_utf8_lossy(&data[pos..pos + namesize.saturating_sub(1)]).into_owned();
            pos += namesize;
            let body = &data[pos..pos + filesize];
            pos += filesize;
            if name == "TRAILER!!!" {
                break;
            }
            if !name.is_empty() && name != "." {
                safe_write_entry(out_dir, &name, mode, body)?;
                count += 1;
            }
        } else if &data[pos..pos + 6] == b"070701" || &data[pos..pos + 6] == b"070702" {
            // SVR4 newc ASCII CPIO header (110 bytes, 4-byte aligned name & body)
            if pos + 110 > data.len() {
                break;
            }
            let parse_hex = |a: usize, b: usize| -> usize {
                let s = std::str::from_utf8(&data[pos + a..pos + b]).unwrap_or("0");
                usize::from_str_radix(s.trim(), 16).unwrap_or(0)
            };
            let mode = parse_hex(14, 22) as u32;
            let filesize = parse_hex(54, 62);
            let namesize = parse_hex(94, 102);
            pos += 110;
            if pos + namesize > data.len() {
                break;
            }
            let name = String::from_utf8_lossy(&data[pos..pos + namesize.saturating_sub(1)]).into_owned();
            pos = (pos + namesize + 3) & !3;
            if pos + filesize > data.len() {
                break;
            }
            let body = &data[pos..pos + filesize];
            pos = (pos + filesize + 3) & !3;
            if name == "TRAILER!!!" {
                break;
            }
            if !name.is_empty() && name != "." {
                safe_write_entry(out_dir, &name, mode, body)?;
                count += 1;
            }
        } else {
            break;
        }
    }
    Ok(count)
}

fn parse_xar_toc(xml: &str) -> Vec<XarFile> {
    let mut stack = vec![XarFile::default()];
    let mut path = Vec::<String>::new();
    let mut i = 0usize;
    let b = xml.as_bytes();
    let mut text = String::new();

    while i < b.len() {
        if b[i] != b'<' {
            text.push(b[i] as char);
            i += 1;
            continue;
        }
        let Some(rel_end) = xml[i..].find('>') else { break };
        let tag = &xml[i + 1..i + rel_end];
        i += rel_end + 1;
        if tag.starts_with('?') || tag.starts_with('!') {
            continue;
        }
        let self_close = tag.ends_with('/');
        if let Some(close) = tag.strip_prefix('/') {
            let name = close.trim();
            let parent = path.get(path.len().wrapping_sub(2)).map(String::as_str).unwrap_or("");
            let val = text.trim();
            if let Some(cur) = stack.last_mut() {
                match (name, parent) {
                    ("name", "file") => cur.name = val.to_owned(),
                    ("type", "file") => cur.kind = val.to_owned(),
                    ("offset", "data") => cur.offset = val.parse().unwrap_or(0),
                    ("length", "data") => cur.length = val.parse().unwrap_or(0),
                    _ => {}
                }
            }
            if name == "file" {
                if let Some(done) = stack.pop() {
                    if let Some(parent_node) = stack.last_mut() {
                        parent_node.children.push(done);
                    }
                }
            }
            path.pop();
            text.clear();
            continue;
        }
        let tname = tag.trim_end_matches('/').split_whitespace().next().unwrap_or("");
        if tname == "encoding" && path.last().map(String::as_str) == Some("data") {
            if let Some(pos) = tag.find("style=\"") {
                let r = &tag[pos + 7..];
                if let Some(endq) = r.find('"') {
                    if let Some(cur) = stack.last_mut() {
                        cur.encoding = r[..endq].to_owned();
                    }
                }
            }
        }
        if !self_close {
            if tname == "file" {
                stack.push(XarFile::default());
            }
            path.push(tname.to_owned());
        }
        text.clear();
    }
    stack.pop().map(|r| r.children).unwrap_or_default()
}
