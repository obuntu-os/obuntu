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

/// What the end of a name in the tree says of it: its kind and address. `None` for one that
/// another library has.
fn terminal(trie: &[u8], node: usize, base: u64) -> Option<(ExportKind, u64)> {
    let mut at = node;
    if read_uleb128(trie, &mut at) == 0 {
        return None;
    }
    let flags = read_uleb128(trie, &mut at);
    const REEXPORT: u64 = 8;
    const RESOLVER: u64 = 0x10;
    if flags & REEXPORT != 0 {
        return None;
    }
    let kind = match flags & 3 {
        _ if flags & RESOLVER != 0 => ExportKind::StubAndResolver,
        1 => ExportKind::ThreadLocal,
        2 => ExportKind::Absolute,
        _ => ExportKind::Regular,
    };
    let v = read_uleb128(trie, &mut at);
    Some((kind, if kind == ExportKind::Absolute { v } else { base.wrapping_add(v) }))
}
/// The branches of a node: the letters on each, and where it leads.
pub fn branches(trie: &[u8], node: usize) -> impl Iterator<Item = (&[u8], usize)> {
    let mut at = node;
    let own = read_uleb128(trie, &mut at) as usize;
    at = at.saturating_add(own);
    let mut left = trie.get(at).copied().unwrap_or(0);
    at += 1;
    std::iter::from_fn(move || {
        left = left.checked_sub(1)?;
        let rest = trie.get(at..)?;
        let n = rest.iter().position(|c| *c == 0)?;
        at += n + 1;
        Some((&rest[..n], read_uleb128(trie, &mut at) as usize))
    })
}
/// Whether a name ends at a node.
pub fn export_at(trie: &[u8], node: usize) -> bool {
    node < trie.len() && terminal(trie, node, 0).is_some()
}
/// Looks a name up in the tree of a library's exports, where it is.
pub fn find_export(trie: &[u8], base: u64, name: &str) -> Option<(ExportKind, u64)> {
    let (mut node, mut left) = (0, name.as_bytes());
    // Each step takes a letter at least.
    while !left.is_empty() {
        let (letters, next) = branches(trie, node).find(|(l, _)| !l.is_empty() && left.starts_with(l))?;
        (node, left) = (next, &left[letters.len()..]);
    }
    if node >= trie.len() { None } else { terminal(trie, node, base) }
}
/// Goes through all exports: each one's name, node, kind and address, until told to stop.
pub fn each_export(trie: &[u8], base: u64, f: &mut dyn FnMut(&[u8], usize, ExportKind, u64) -> bool) {
    const DEEPEST: usize = 256;
    fn go(trie: &[u8], node: usize, base: u64, name: &mut Vec<u8>, deep: usize, f: &mut dyn FnMut(&[u8], usize, ExportKind, u64) -> bool) -> bool {
        if node >= trie.len() || deep > DEEPEST {
            return true;
        }
        if let Some((kind, at)) = terminal(trie, node, base) {
            if !f(name, node, kind, at) {
                return false;
            }
        }
        for (letters, next) in branches(trie, node) {
            let had = name.len();
            name.extend_from_slice(letters);
            let more = go(trie, next, base, name, deep + 1, f);
            name.truncate(had);
            if !more {
                return false;
            }
        }
        true
    }
    go(trie, 0, base, &mut Vec::new(), 0, f);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_found_where_they_are() {
        // Nodes are laid one after the other, and pointed at once their places are known.
        let mut t = vec![0u8, 1, b'_', 0, 0];
        let middle = t.len() as u8;
        t[4] = middle;
        t.extend([0, 3, b'a', b'b', 0, 0, b'x', 0, 0, b'y', 0, 0]);
        let ab = t.len() as u8;
        t[middle as usize + 5] = ab;
        t.extend([2, 0, 5, 1, b'c', 0, 0]);
        let abc = t.len() as u8;
        t[ab as usize + 6] = abc;
        t.extend([3, 0, 0xac, 0x02, 0]);
        let x = t.len() as u8;
        t[middle as usize + 8] = x;
        t.extend([3, 8, 1, 0, 0]);
        let y = t.len() as u8;
        t[middle as usize + 11] = y;
        t.extend([2, 2, 7, 0]);
        let find = |n: &str| find_export(&t, 0x1000, n);
        assert_eq!(find("_ab"), Some((ExportKind::Regular, 0x1005)));
        assert_eq!(find("_abc"), Some((ExportKind::Regular, 0x1000 + 300)));
        assert_eq!(find("_y"), Some((ExportKind::Absolute, 7)));
        assert_eq!([find("_x"), find("_a"), find("_abcd"), find("_"), find(""), find("b")], [None; 6]);
        let mut all = Vec::new();
        each_export(&t, 0x1000, &mut |n, node, _, at| {
            all.push((String::from_utf8_lossy(n).into_owned(), node as u8, at));
            true
        });
        assert_eq!(all, [("_ab".into(), ab, 0x1005), ("_abc".into(), abc, 0x112c), ("_y".into(), y, 7)]);
    }
}
