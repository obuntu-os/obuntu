//! Reads the files out of an HFS+ or HFSX volume.

use crate::{decmpfs, safe_write_entry};
use std::collections::HashMap;
use std::fs::File;
use std::os::unix::fs::FileExt;
use std::path::Path;

const EXTENTS_FILE: u32 = 3;
const CATALOG_FILE: u32 = 4;
const ATTRIBUTES_FILE: u32 = 8;
const RESOURCE_FORK: u8 = 0xff;
const DATA_FORK: u8 = 0;

fn be16(d: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_be_bytes(d.get(o..o + 2)?.try_into().ok()?))
}
fn be32(d: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_be_bytes(d.get(o..o + 4)?.try_into().ok()?))
}
fn be64(d: &[u8], o: usize) -> Option<u64> {
    Some(u64::from_be_bytes(d.get(o..o + 8)?.try_into().ok()?))
}

/// Pieces of a fork that did not fit in its own record: (file, fork) to (first block, extents).
type Overflow = HashMap<(u32, u8), Vec<(u32, Vec<(u32, u32)>)>>;

struct Volume {
    f: File,
    base: u64,
    block_size: u64,
    overflow: Overflow,
}

fn extents(d: &[u8]) -> Vec<(u32, u32)> {
    d.chunks_exact(8).take(8).filter_map(|e| Some((be32(e, 0)?, be32(e, 4)?))).take_while(|e| e.1 != 0).collect()
}

impl Volume {
    /// A whole fork from its 80-byte record.
    fn fork(&self, file: u32, which: u8, desc: &[u8]) -> Result<Vec<u8>, String> {
        let damaged = || format!("damaged HFS+ file {file}");
        let size = be64(desc, 0).ok_or_else(damaged)? as usize;
        let mut runs = extents(desc.get(16..80).ok_or_else(damaged)?);
        if let Some(more) = self.overflow.get(&(file, which)) {
            let mut more: Vec<_> = more.iter().collect();
            more.sort_by_key(|m| m.0);
            runs.extend(more.into_iter().flat_map(|m| m.1.iter().copied()));
        }
        let held: u64 = runs.iter().map(|r| r.1 as u64 * self.block_size).sum();
        if held < size as u64 {
            return Err(damaged());
        }
        let mut out = vec![0u8; size];
        let mut at = 0;
        for (start, count) in runs {
            if at >= size {
                break;
            }
            let len = (count as u64 * self.block_size).min((size - at) as u64) as usize;
            self.f
                .read_exact_at(&mut out[at..at + len], self.base + start as u64 * self.block_size)
                .map_err(|e| format!("reading HFS+ file {file}: {e}"))?;
            at += len;
        }
        Ok(out)
    }
}

/// Every leaf record of a B-tree, as (key, value).
fn records(tree: &[u8], mut each: impl FnMut(&[u8], &[u8])) -> Option<()> {
    if tree.is_empty() {
        return Some(());
    }
    let node_size = be16(tree, 32)? as usize;
    if node_size < 64 {
        return None;
    }
    let mut node = be32(tree, 24)? as usize;
    let mut left = tree.len() / node_size + 1;
    while node != 0 {
        left = left.checked_sub(1)?; // a loop in the chain
        let n = tree.get(node.checked_mul(node_size)?..(node + 1).checked_mul(node_size)?)?;
        for i in 0..be16(n, 10)? as usize {
            let at = be16(n, node_size.checked_sub(2 * (i + 1))?)? as usize;
            let key_len = be16(n, at)? as usize;
            let key = n.get(at + 2..at + 2 + key_len)?;
            // Values start on an even address.
            each(key, n.get((at + 2 + key_len).next_multiple_of(2)..)?);
        }
        node = be32(n, 0)? as usize;
    }
    Some(())
}

/// A name in a key: a length, then that many UTF-16 units. A slash in it is a colon to Unix.
fn name(d: &[u8], at: usize) -> Option<String> {
    let units: Option<Vec<u16>> = (0..be16(d, at)? as usize).map(|i| be16(d, at + 2 + i * 2)).collect();
    Some(String::from_utf16_lossy(&units?).replace('/', ":"))
}

struct Entry {
    id: u32,
    parent: u32,
    name: String,
    /// None for a folder.
    file: Option<Vec<u8>>,
    mode: u32,
}

/// Write every file of the volume at `base` under `out_dir`; returns how many.
pub fn extract(raw_path: &Path, base: u64, out_dir: &Path) -> Result<usize, String> {
    let f = File::open(raw_path).map_err(|e| e.to_string())?;
    let mut header = [0u8; 512];
    f.read_exact_at(&mut header, base + 1024).map_err(|e| e.to_string())?;
    let block_size = be32(&header, 40).unwrap() as u64;
    if !block_size.is_power_of_two() || block_size < 512 {
        return Err("invalid HFS+ block size".into());
    }
    let mut vol = Volume { f, base, block_size, overflow: HashMap::new() };

    let tree = vol.fork(EXTENTS_FILE, DATA_FORK, &header[192..272])?;
    let mut overflow = Overflow::new();
    records(&tree, |k, v| {
        if let (Some(&which), Some(file), Some(first)) = (k.first(), be32(k, 2), be32(k, 6)) {
            overflow.entry((file, which)).or_default().push((first, extents(v)));
        }
    })
    .ok_or("damaged HFS+ extents file")?;
    vol.overflow = overflow;

    // Small attributes sit in the tree itself, which is where the compression header is kept.
    let tree = vol.fork(ATTRIBUTES_FILE, DATA_FORK, &header[352..432])?;
    let mut compressed = HashMap::<u32, Vec<u8>>::new();
    records(&tree, |k, v| {
        let (Some(file), Some(name)) = (be32(k, 2), name(k, 10)) else { return };
        if name == "com.apple.decmpfs" && be32(v, 0) == Some(0x10) {
            if let Some(data) = be32(v, 12).and_then(|len| v.get(16..16 + len as usize)) {
                compressed.insert(file, data.to_vec());
            }
        }
    })
    .ok_or("damaged HFS+ attributes file")?;

    let tree = vol.fork(CATALOG_FILE, DATA_FORK, &header[272..352])?;
    let mut entries = Vec::new();
    records(&tree, |k, v| {
        let (Some(parent), Some(name), Some(kind)) = (be32(k, 0), name(k, 4), be16(v, 0)) else { return };
        let (Some(id), Some(mode)) = (be32(v, 8), be16(v, 42)) else { return };
        let file = match kind {
            1 => None,
            2 if v.len() >= 248 => Some(v[..248].to_vec()),
            _ => return,
        };
        entries.push(Entry { id, parent, name, file, mode: mode as u32 });
    })
    .ok_or("damaged HFS+ catalog")?;

    let folders: HashMap<u32, (u32, &str)> =
        entries.iter().filter(|e| e.file.is_none()).map(|e| (e.id, (e.parent, e.name.as_str()))).collect();
    let by_id: HashMap<u32, &Entry> = entries.iter().map(|e| (e.id, e)).collect();
    // The path of something in folder `parent`, or None for the file system's own hidden folders.
    // Folder 1 holds only the volume's own root folder, 2.
    let path = |mut parent: u32, leaf: &str| -> Option<String> {
        let mut parts = vec![leaf];
        while parent != 2 {
            let &(up, name) = folders.get(&parent)?;
            parts.push(name);
            parent = up;
            if parts.len() > 256 {
                return None;
            }
        }
        let hidden = |p: &&str| p.starts_with('\0') || p.starts_with(".HFS+ Private Directory Data");
        if parts.iter().any(hidden) {
            return None;
        }
        parts.reverse();
        Some(parts.join("/"))
    };
    let links: HashMap<&str, &Entry> = entries.iter().filter(|e| e.name.starts_with("iNode")).map(|e| (e.name.as_str(), e)).collect();

    let mut written = 0;
    for e in &entries {
        let Some(rel) = path(e.parent, &e.name) else { continue };
        let Some(record) = &e.file else {
            safe_write_entry(out_dir, &rel, 0o040755, &[])?;
            continue;
        };
        // A hard link names the hidden file that holds the content.
        let linked = (&record[48..56] == b"hlnkhfs+")
            .then(|| be32(record, 44).and_then(|n| links.get(format!("iNode{n}").as_str())))
            .flatten();
        let (e, record) = match linked {
            Some(real) => (*by_id.get(&real.id).unwrap_or(real), real.file.as_ref().unwrap_or(record)),
            None => (e, record),
        };
        let body = match compressed.get(&e.id) {
            Some(attribute) => decmpfs::expand(attribute, || vol.fork(e.id, RESOURCE_FORK, &record[168..248]))
                .map_err(|why| format!("{rel}: {why}"))?,
            None => vol.fork(e.id, DATA_FORK, &record[88..168])?,
        };
        let kind = if &record[48..52] == b"slnk" { 0o120000 } else { 0o100000 };
        let mode = if e.mode & 0o777 == 0 { 0o644 } else { e.mode & 0o777 };
        safe_write_entry(out_dir, &rel, kind | mode, &body)?;
        written += 1;
    }
    Ok(written)
}
