//! ULEB128/SLEB128 readers and `LC_DYLD_EXPORTS_TRIE` decoder.

use crate::parser::MachOImage;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportKind {
    Regular,
    ThreadLocal,
    Absolute,
    Reexport,
    StubAndResolver,
}

#[derive(Debug, Clone)]
pub struct ExportEntry {
    pub name: String,
    pub kind: ExportKind,
    pub address: u64,
    pub other: u64,
    pub import_name: Option<String>,
}

pub fn read_uleb128(data: &[u8], cursor: &mut usize) -> u64 {
    let mut result = 0u64;
    let mut shift = 0u32;
    while *cursor < data.len() {
        let byte = data[*cursor];
        *cursor += 1;
        result |= ((byte & 0x7f) as u64).wrapping_shl(shift);
        if byte & 0x80 == 0 {
            break;
        }
        shift = shift.saturating_add(7);
        if shift >= 64 {
            break;
        }
    }
    result
}

pub fn read_sleb128(data: &[u8], cursor: &mut usize) -> i64 {
    let mut result = 0i64;
    let mut shift = 0u32;
    let mut byte = 0u8;
    while *cursor < data.len() {
        byte = data[*cursor];
        *cursor += 1;
        result |= ((byte & 0x7f) as i64).wrapping_shl(shift);
        shift = shift.saturating_add(7);
        if byte & 0x80 == 0 || shift >= 64 {
            break;
        }
    }
    if shift < 64 && (byte & 0x40) != 0 {
        result |= !0i64 << shift;
    }
    result
}

/// Decode all exported symbols from `LC_DYLD_EXPORTS_TRIE` or `LC_DYLD_INFO(_ONLY)` export trie.
pub fn parse_exports(img: &MachOImage, data: &[u8]) -> Vec<ExportEntry> {
    let region = img.exports_trie.or_else(|| {
        img.dyld_info
            .filter(|d| d.export_size > 0)
            .map(|d| (d.export_off, d.export_size))
    });
    let Some((off, size)) = region else {
        return Vec::new();
    };
    let Some(trie) = data.get(off as usize..(off as usize).saturating_add(size as usize)) else {
        return Vec::new();
    };
    let base = img.preferred_base();
    let mut out = Vec::new();
    let mut prefix = Vec::with_capacity(128);
    walk_trie(trie, 0, base, &mut prefix, &mut out, 0);
    out
}

fn walk_trie(
    trie: &[u8],
    node_off: usize,
    base: u64,
    prefix: &mut Vec<u8>,
    out: &mut Vec<ExportEntry>,
    depth: usize,
) {
    if node_off >= trie.len() || depth > 256 {
        return;
    }
    let mut cursor = node_off;
    let terminal_size = read_uleb128(trie, &mut cursor) as usize;
    let children_start = cursor.saturating_add(terminal_size);
    if terminal_size > 0 && children_start <= trie.len() {
        let mut tcur = cursor;
        let flags = read_uleb128(trie, &mut tcur);
        let name = String::from_utf8_lossy(prefix).into_owned();
        let is_reexport = (flags & 0x08) != 0;
        let is_stub = (flags & 0x10) != 0;
        if is_reexport {
            let ordinal = read_uleb128(trie, &mut tcur);
            let mut end = tcur;
            while end < children_start && trie[end] != 0 {
                end += 1;
            }
            let imp = if end > tcur {
                Some(String::from_utf8_lossy(&trie[tcur..end]).into_owned())
            } else {
                None
            };
            out.push(ExportEntry {
                name,
                kind: ExportKind::Reexport,
                address: 0,
                other: ordinal,
                import_name: imp,
            });
        } else {
            let offset = read_uleb128(trie, &mut tcur);
            let other = if is_stub {
                read_uleb128(trie, &mut tcur)
            } else {
                0
            };
            let kind = if is_stub {
                ExportKind::StubAndResolver
            } else {
                match flags & 0x03 {
                    1 => ExportKind::ThreadLocal,
                    2 => ExportKind::Absolute,
                    _ => ExportKind::Regular,
                }
            };
            let address = if kind == ExportKind::Absolute {
                offset
            } else {
                base.wrapping_add(offset)
            };
            out.push(ExportEntry {
                name,
                kind,
                address,
                other,
                import_name: None,
            });
        }
    }

    let mut ccur = children_start;
    if ccur >= trie.len() {
        return;
    }
    let child_count = trie[ccur] as usize;
    ccur += 1;
    for _ in 0..child_count {
        let edge_start = ccur;
        while ccur < trie.len() && trie[ccur] != 0 {
            ccur += 1;
        }
        let edge = &trie[edge_start..ccur];
        if ccur < trie.len() {
            ccur += 1; // skip NUL
        }
        let child_off = read_uleb128(trie, &mut ccur) as usize;
        let prev_len = prefix.len();
        prefix.extend_from_slice(edge);
        walk_trie(trie, child_off, base, prefix, out, depth + 1);
        prefix.truncate(prev_len);
    }
}
