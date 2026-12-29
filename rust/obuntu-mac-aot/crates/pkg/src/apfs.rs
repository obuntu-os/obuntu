//! Reads the files out of an APFS container: the newest checkpoint, each volume's object map, and
//! its file system tree.

use crate::{decmpfs, safe_write_entry};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::os::unix::fs::FileExt;
use std::path::Path;

const NODE_ROOT: u16 = 1;
const NODE_LEAF: u16 = 2;
const NODE_FIXED: u16 = 4;
const NODE_HEADER: usize = 56;
/// What a root node keeps behind its values.
const TREE_INFO: usize = 40;

const REC_INODE: u8 = 3;
const REC_XATTR: u8 = 4;
const REC_EXTENT: u8 = 8;
const REC_DIR: u8 = 9;

const ROOT_FOLDER: u64 = 2;
const NAMES_HASHED: u64 = 0x1 | 0x8;
const UNENCRYPTED: u64 = 1;

fn le16(d: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_le_bytes(d.get(o..o + 2)?.try_into().ok()?))
}
fn le32(d: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(o..o + 4)?.try_into().ok()?))
}
fn le64(d: &[u8], o: usize) -> Option<u64> {
    Some(u64::from_le_bytes(d.get(o..o + 8)?.try_into().ok()?))
}

/// The checksum in front of every object, over everything behind it.
fn checksum(block: &[u8]) -> u64 {
    const M: u64 = 0xffff_ffff;
    let (mut a, mut b) = (0u64, 0u64);
    for word in block[8..].chunks_exact(4) {
        a = (a + u32::from_le_bytes(word.try_into().unwrap()) as u64) % M;
        b = (b + a) % M;
    }
    let low = M - (a + b) % M;
    let high = M - (a + low) % M;
    high << 32 | low
}

struct Container {
    f: File,
    base: u64,
    block_size: usize,
}

impl Container {
    fn block(&self, at: u64) -> Result<Vec<u8>, String> {
        let mut b = vec![0u8; self.block_size];
        let place = at.checked_mul(self.block_size as u64).and_then(|p| p.checked_add(self.base));
        self.f
            .read_exact_at(&mut b, place.ok_or("damaged APFS container")?)
            .map_err(|e| format!("reading APFS block {at}: {e}"))?;
        Ok(b)
    }

    /// A metadata block, whose checksum must match.
    fn object(&self, at: u64) -> Result<Vec<u8>, String> {
        let b = self.block(at)?;
        if le64(&b, 0) != Some(checksum(&b)) {
            return Err(format!("damaged APFS block {at}"));
        }
        Ok(b)
    }

    /// Every record of the tree at block `root`. `find` turns a child's number into its block.
    fn records(
        &self,
        root: u64,
        find: &dyn Fn(u64) -> Option<u64>,
        each: &mut dyn FnMut(&[u8], &[u8]) -> Option<()>,
    ) -> Result<(), String> {
        let mut waiting = vec![root];
        let mut seen = HashSet::new();
        while let Some(at) = waiting.pop() {
            if !seen.insert(at) {
                return Err("damaged APFS tree".into());
            }
            let n = self.object(at)?;
            self.node(&n, find, &mut waiting, each).ok_or_else(|| format!("damaged APFS tree at block {at}"))?;
        }
        Ok(())
    }

    fn node(
        &self,
        n: &[u8],
        find: &dyn Fn(u64) -> Option<u64>,
        waiting: &mut Vec<u64>,
        each: &mut dyn FnMut(&[u8], &[u8]) -> Option<()>,
    ) -> Option<()> {
        let flags = le16(n, 32)?;
        let toc = NODE_HEADER + le16(n, 40)? as usize;
        let keys = toc + le16(n, 42)? as usize;
        let values_end = n.len() - if flags & NODE_ROOT != 0 { TREE_INFO } else { 0 };
        for i in 0..le32(n, 36)? as usize {
            // Trees with keys and values of one size leave the sizes out.
            let (key, value) = if flags & NODE_FIXED != 0 {
                let t = toc + i * 4;
                (n.get(keys + le16(n, t)? as usize..)?, value_at(n, values_end, le16(n, t + 2)?)?)
            } else {
                let t = toc + i * 8;
                let start = keys + le16(n, t)? as usize;
                let key = n.get(start..start + le16(n, t + 2)? as usize)?;
                let value = value_at(n, values_end, le16(n, t + 4)?)?;
                (key, value.get(..le16(n, t + 6)? as usize)?)
            };
            if flags & NODE_LEAF != 0 {
                each(key, value)?;
            } else {
                waiting.push(find(le64(value, 0)?)?);
            }
        }
        Some(())
    }

    /// The object map at block `at`: each object's newest place, up to transaction `until`.
    fn object_map(&self, at: u64, until: u64) -> Result<HashMap<u64, u64>, String> {
        let map = self.object(at)?;
        let tree = le64(&map, 48).ok_or("damaged APFS object map")?;
        let mut newest = HashMap::<u64, (u64, u64)>::new();
        self.records(tree, &Some, &mut |k, v| {
            let (id, xid, place) = (le64(k, 0)?, le64(k, 8)?, le64(v, 8)?);
            let deleted = le32(v, 0)? & 1 != 0;
            if xid <= until && newest.get(&id).is_none_or(|n| n.0 <= xid) {
                newest.insert(id, (xid, if deleted { 0 } else { place }));
            }
            Some(())
        })?;
        Ok(newest.into_iter().filter(|e| e.1 .1 != 0).map(|(id, (_, place))| (id, place)).collect())
    }
}

/// Values are counted back from the end of the node.
fn value_at(n: &[u8], end: usize, back: u16) -> Option<&[u8]> {
    n.get(end.checked_sub(back as usize)?..end)
}

#[derive(Default)]
struct Inode {
    data: u64,
    mode: u32,
    size: u64,
}

enum Attribute {
    Here(Vec<u8>),
    /// Kept like a file's data: its number and size.
    Stream(u64, u64),
}

#[derive(Default)]
struct Tree {
    inodes: HashMap<u64, Inode>,
    /// Only the attributes that hold a file's content.
    attributes: HashMap<(u64, String), Attribute>,
    /// Data number to (offset in the file, length, block).
    extents: HashMap<u64, BTreeMap<u64, (u64, u64)>>,
    /// Folder to its (name, inode).
    folders: HashMap<u64, Vec<(String, u64)>>,
}

const SYMLINK: &str = "com.apple.fs.symlink";
const COMPRESSED: &str = "com.apple.decmpfs";
const RESOURCE_FORK: &str = "com.apple.ResourceFork";

impl Tree {
    fn add(&mut self, hashed: bool, k: &[u8], v: &[u8]) -> Option<()> {
        let head = le64(k, 0)?;
        let id = head & 0x0fff_ffff_ffff_ffff;
        let text = |at: usize, len: usize| -> Option<String> {
            let raw = k.get(at..at + len)?;
            Some(String::from_utf8_lossy(raw.strip_suffix(&[0]).unwrap_or(raw)).into_owned())
        };
        match (head >> 60) as u8 {
            REC_INODE => {
                let node = Inode { data: le64(v, 8)?, mode: le16(v, 80)? as u32, size: data_size(v).unwrap_or(0) };
                self.inodes.insert(id, node);
            }
            REC_XATTR => {
                let name = text(10, le16(k, 8)? as usize)?;
                if [SYMLINK, COMPRESSED, RESOURCE_FORK].contains(&name.as_str()) {
                    let data = v.get(4..4 + le16(v, 2)? as usize)?;
                    let value = if le16(v, 0)? & 1 != 0 {
                        Attribute::Stream(le64(data, 0)?, le64(data, 8)?)
                    } else {
                        Attribute::Here(data.to_vec())
                    };
                    self.attributes.insert((id, name), value);
                }
            }
            REC_EXTENT => {
                let len = le64(v, 0)? & 0x00ff_ffff_ffff_ffff;
                self.extents.entry(id).or_default().insert(le64(k, 8)?, (len, le64(v, 8)?));
            }
            REC_DIR => {
                let name = if hashed { text(12, (le32(k, 8)? & 0x3ff) as usize)? } else { text(10, le16(k, 8)? as usize)? };
                self.folders.entry(id).or_default().push((name, le64(v, 0)?));
            }
            _ => {}
        }
        Some(())
    }
}

/// A file's size, from the extra fields behind its inode.
fn data_size(inode: &[u8]) -> Option<u64> {
    let fields = inode.get(92..)?;
    let count = le16(fields, 0)? as usize;
    let mut at = 4 + count * 4;
    for i in 0..count {
        let head = 4 + i * 4;
        if *fields.get(head)? == 8 {
            return le64(fields, at);
        }
        at += (le16(fields, head + 2)? as usize).next_multiple_of(8);
    }
    None
}

struct Volume<'a> {
    c: &'a Container,
    tree: Tree,
}

impl Volume<'_> {
    fn stream(&self, id: u64, size: u64) -> Result<Vec<u8>, String> {
        let size = usize::try_from(size).map_err(|_| "file too large")?;
        let mut out = vec![0u8; size]; // a gap between the pieces reads as zeros
        for (&from, &(len, block)) in self.tree.extents.get(&id).into_iter().flatten() {
            let from = from as usize;
            if block == 0 || from >= size {
                continue;
            }
            let len = (len as usize).min(size - from);
            self.c
                .f
                .read_exact_at(&mut out[from..from + len], self.c.base + block * self.c.block_size as u64)
                .map_err(|e| format!("reading APFS data: {e}"))?;
        }
        Ok(out)
    }

    fn attribute(&self, id: u64, name: &str) -> Option<Result<Vec<u8>, String>> {
        Some(match self.tree.attributes.get(&(id, name.to_string()))? {
            Attribute::Here(data) => Ok(data.clone()),
            &Attribute::Stream(id, size) => self.stream(id, size),
        })
    }

    fn write(&self, out_dir: &Path) -> Result<usize, String> {
        let mut written = 0;
        let mut waiting = vec![(ROOT_FOLDER, String::new())];
        let mut seen = HashSet::new();
        while let Some((folder, path)) = waiting.pop() {
            if !seen.insert(folder) {
                continue;
            }
            for (name, id) in self.tree.folders.get(&folder).into_iter().flatten() {
                let rel = if path.is_empty() { name.clone() } else { format!("{path}/{name}") };
                let node = self.tree.inodes.get(id).ok_or_else(|| format!("{rel}: damaged APFS folder"))?;
                let mode = node.mode & 0o777;
                match node.mode & 0o170000 {
                    0o040000 => {
                        safe_write_entry(out_dir, &rel, 0o040755, &[])?;
                        waiting.push((*id, rel));
                        continue;
                    }
                    0o120000 => {
                        let target = self.attribute(*id, SYMLINK).ok_or_else(|| format!("{rel}: link without a target"))??;
                        let target = target.strip_suffix(&[0]).unwrap_or(&target);
                        safe_write_entry(out_dir, &rel, 0o120777, target)?;
                    }
                    0o100000 => {
                        let body = match self.attribute(*id, COMPRESSED) {
                            Some(header) => decmpfs::expand(&header?, || {
                                self.attribute(*id, RESOURCE_FORK).unwrap_or(Err("its content is missing".into()))
                            }),
                            None => self.stream(node.data, node.size),
                        };
                        safe_write_entry(out_dir, &rel, 0o100000 | mode, &body.map_err(|why| format!("{rel}: {why}"))?)?;
                    }
                    _ => continue, // sockets and devices
                }
                written += 1;
            }
        }
        Ok(written)
    }
}

/// Write every file of the container at `base` under `out_dir`; returns how many.
pub fn extract(raw_path: &Path, base: u64, out_dir: &Path) -> Result<usize, String> {
    let f = File::open(raw_path).map_err(|e| e.to_string())?;
    let mut c = Container { f, base, block_size: 4096 };
    let first = c.block(0)?;
    let is_super = |b: &[u8]| b.get(32..36) == Some(b"NXSB");
    let size = le32(&first, 36).unwrap_or(0) as usize;
    if !is_super(&first) || !size.is_power_of_two() || !(4096..=65536).contains(&size) {
        return Err("invalid APFS container".into());
    }
    c.block_size = size;
    let first = c.block(0)?;

    // Block 0 is only a copy. The newest one that is whole is the container as last written.
    let (count, start) = (le32(&first, 104).unwrap(), le64(&first, 112).unwrap());
    let mut newest = first;
    if count >> 31 == 0 && start >> 63 == 0 {
        for i in 0..count as u64 {
            let Ok(b) = c.object(start + i) else { continue };
            if is_super(&b) && le64(&b, 16) >= le64(&newest, 16) {
                newest = b;
            }
        }
    }
    let until = le64(&newest, 16).unwrap();
    let map = c.object_map(le64(&newest, 160).unwrap(), until)?;

    let mut written = 0;
    let mut volumes = 0;
    for i in 0..(le32(&newest, 180).unwrap() as usize).min(100) {
        let id = le64(&newest, 184 + i * 8).unwrap();
        if id == 0 {
            continue;
        }
        let v = c.object(*map.get(&id).ok_or("APFS volume missing")?)?;
        if v.get(32..36) != Some(b"APSB") {
            return Err("damaged APFS volume".into());
        }
        if le64(&v, 264).unwrap() & UNENCRYPTED == 0 {
            return Err("this APFS volume is encrypted".into());
        }
        let hashed = le64(&v, 56).unwrap() & NAMES_HASHED != 0;
        let objects = c.object_map(le64(&v, 128).unwrap(), until)?;
        let root = *objects.get(&le64(&v, 136).unwrap()).ok_or("APFS file tree missing")?;
        let mut tree = Tree::default();
        c.records(root, &|id| objects.get(&id).copied(), &mut |k, v| tree.add(hashed, k, v))?;
        written += Volume { c: &c, tree }.write(out_dir)?;
        volumes += 1;
    }
    if volumes == 0 {
        return Err("no volume in this APFS container".into());
    }
    Ok(written)
}
