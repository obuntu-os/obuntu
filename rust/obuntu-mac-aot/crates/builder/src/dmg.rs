//! Pure-Rust Apple `.dmg` (UDIF `UDZO` + GPT + HFS+ Volume) Creator.
//!
//! Works 100% natively on Linux and Windows with zero dependency on macOS `hdiutil` or third-party
//! crates. Produces real macOS-mountable & `obuntu-mac-aot`-extractable `.dmg` disk images
//! containing `<AppName>.app` plus the standard `/Applications` drag-to-install symlink.

use crate::deflate::{base64_encode, crc32, zlib_compress};
use std::fs;
use std::path::{Path, PathBuf};

const SECTOR_SIZE: usize = 512;
const HFS_BLOCK_SIZE: usize = 4096;
const HFS_NODE_SIZE_SMALL: usize = 4096;
const HFS_CATALOG_NODE_SIZE: usize = 8192;
const UDIF_CHUNK_SECTORS: usize = 256; // 128 KiB chunks (2x finer multi-core fan-out!)

/// Options for creating a macOS `.dmg` disk image.
#[derive(Debug, Clone)]
pub struct DmgOptions {
    pub volume_name: String,
    pub include_applications_symlink: bool,
    pub extra_files: Vec<PathBuf>,
}

impl DmgOptions {
    pub fn new(volume_name: impl Into<String>) -> Self {
        Self {
            volume_name: volume_name.into(),
            include_applications_symlink: true,
            extra_files: Vec::new(),
        }
    }
}

/// Summary returned after creating a `.dmg`.
#[derive(Debug, Clone)]
pub struct DmgReport {
    pub dmg_path: PathBuf,
    pub volume_name: String,
    pub file_count: usize,
    pub folder_count: usize,
    pub raw_disk_bytes: u64,
    pub compressed_dmg_bytes: u64,
}

#[derive(Debug, Clone)]
enum FsPayload {
    Dir,
    File { data: Vec<u8>, mode: u16 },
    Symlink { target: Vec<u8> },
}

#[derive(Debug, Clone)]
struct FsNode {
    cnid: u32,
    parent_cnid: u32,
    name: String,
    payload: FsPayload,
    valence: u32,
    start_block: u32,
    block_count: u32,
}

/// Package an `.app` bundle (or arbitrary directory) into a compressed Apple UDIF `.dmg`.
pub fn create_dmg_from_app(
    app_dir: &Path,
    out_dmg: &Path,
    opts: &DmgOptions,
) -> Result<DmgReport, String> {
    if !app_dir.exists() {
        return Err(format!("input path does not exist: {}", app_dir.display()));
    }
    let app_name = app_dir
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| format!("invalid app path: {}", app_dir.display()))?
        .to_string();

    // 1. Collect complete directory tree with deterministic CNIDs (root = 2, children >= 16).
    let mut nodes: Vec<FsNode> = Vec::new();
    let mut next_cnid = 16u32;

    // Root directory (CNID 2, parent 1)
    nodes.push(FsNode {
        cnid: 2,
        parent_cnid: 1,
        name: opts.volume_name.clone(),
        payload: FsPayload::Dir,
        valence: 0,
        start_block: 0,
        block_count: 0,
    });

    collect_tree(app_dir, &app_name, 2, &mut next_cnid, &mut nodes)?;

    for extra in &opts.extra_files {
        let ename = extra
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| format!("invalid extra file path: {}", extra.display()))?
            .to_string();
        collect_tree(extra, &ename, 2, &mut next_cnid, &mut nodes)?;
    }

    if opts.include_applications_symlink {
        nodes.push(FsNode {
            cnid: next_cnid,
            parent_cnid: 2,
            name: "Applications".to_string(),
            payload: FsPayload::Symlink {
                target: b"/Applications".to_vec(),
            },
            valence: 0,
            start_block: 0,
            block_count: 0,
        });
        next_cnid += 1;
    }

    // Compute folder valences (direct child count) and counts
    let mut file_count = 0usize;
    let mut folder_count = 0usize;
    for i in 0..nodes.len() {
        let cnid = nodes[i].cnid;
        let is_dir = matches!(nodes[i].payload, FsPayload::Dir);
        if is_dir {
            if cnid != 2 {
                folder_count += 1;
            }
            let children = nodes
                .iter()
                .filter(|n| n.parent_cnid == cnid && n.cnid != cnid)
                .count() as u32;
            nodes[i].valence = children;
        } else {
            file_count += 1;
        }
    }

    // 2. Build GPT + HFS+ volume directly in ONE contiguous disk buffer (zero intermediate multi-MB copy!)
    let disk_img = build_gpt_hfs_disk(
        &mut nodes,
        next_cnid,
        file_count as u32,
        folder_count as u32,
        &opts.volume_name,
    )?;
    let raw_disk_bytes = disk_img.len() as u64;

    // 4. Encode as Apple UDIF UDZO (.dmg) with zlib-compressed chunks, XML plist, and `koly` trailer
    let dmg_bytes = encode_udif_dmg(&disk_img, &opts.volume_name);
    if let Some(parent) = out_dmg.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create dir {}: {e}", parent.display()))?;
        }
    }
    fs::write(out_dmg, &dmg_bytes)
        .map_err(|e| format!("failed to write .dmg {}: {e}", out_dmg.display()))?;

    Ok(DmgReport {
        dmg_path: out_dmg.to_path_buf(),
        volume_name: opts.volume_name.clone(),
        file_count,
        folder_count,
        raw_disk_bytes,
        compressed_dmg_bytes: dmg_bytes.len() as u64,
    })
}

fn collect_tree(
    src: &Path,
    entry_name: &str,
    parent_cnid: u32,
    next_cnid: &mut u32,
    nodes: &mut Vec<FsNode>,
) -> Result<(), String> {
    let meta = fs::symlink_metadata(src)
        .map_err(|e| format!("stat failed for {}: {e}", src.display()))?;
    let my_cnid = *next_cnid;
    *next_cnid += 1;

    if meta.file_type().is_symlink() {
        let target = fs::read_link(src)
            .map_err(|e| format!("read_link failed for {}: {e}", src.display()))?;
        nodes.push(FsNode {
            cnid: my_cnid,
            parent_cnid,
            name: entry_name.to_string(),
            payload: FsPayload::Symlink {
                target: target.to_string_lossy().as_bytes().to_vec(),
            },
            valence: 0,
            start_block: 0,
            block_count: 0,
        });
        return Ok(());
    }

    if meta.is_dir() {
        nodes.push(FsNode {
            cnid: my_cnid,
            parent_cnid,
            name: entry_name.to_string(),
            payload: FsPayload::Dir,
            valence: 0,
            start_block: 0,
            block_count: 0,
        });
        let mut children: Vec<PathBuf> = fs::read_dir(src)
            .map_err(|e| format!("read_dir failed for {}: {e}", src.display()))?
            .flatten()
            .map(|e| e.path())
            .collect();
        children.sort();
        for child in children {
            let cname = child
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            if cname.is_empty() {
                continue;
            }
            collect_tree(&child, &cname, my_cnid, next_cnid, nodes)?;
        }
        return Ok(());
    }

    let data = fs::read(src).map_err(|e| format!("read failed for {}: {e}", src.display()))?;
    let mode = detect_posix_mode(src, &meta);
    nodes.push(FsNode {
        cnid: my_cnid,
        parent_cnid,
        name: entry_name.to_string(),
        payload: FsPayload::File { data, mode },
        valence: 0,
        start_block: 0,
        block_count: 0,
    });
    Ok(())
}

#[cfg(unix)]
fn detect_posix_mode(path: &Path, meta: &fs::Metadata) -> u16 {
    use std::os::unix::fs::PermissionsExt;
    let m = (meta.permissions().mode() & 0o777) as u16;
    if m != 0 {
        m
    } else if is_macos_executable_path(path) {
        0o755
    } else {
        0o644
    }
}

#[cfg(not(unix))]
fn detect_posix_mode(path: &Path, _meta: &fs::Metadata) -> u16 {
    if is_macos_executable_path(path) {
        0o755
    } else {
        0o644
    }
}

fn is_macos_executable_path(path: &Path) -> bool {
    path.parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .is_some_and(|d| d == "MacOS")
}

// ================================================================================================
// HFS+ Volume Builder (`H+` v4)
// ================================================================================================

fn utf16_be(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn hfs_case_fold(u: u16) -> u16 {
    if (b'A' as u16..=b'Z' as u16).contains(&u) {
        u + 32
    } else {
        u
    }
}

fn cmp_hfs_keys(a_parent: u32, a_name: &[u16], b_parent: u32, b_name: &[u16]) -> std::cmp::Ordering {
    a_parent.cmp(&b_parent).then_with(|| {
        for (&ca, &cb) in a_name.iter().zip(b_name.iter()) {
            let ord = hfs_case_fold(ca).cmp(&hfs_case_fold(cb));
            if ord != std::cmp::Ordering::Equal {
                return ord;
            }
        }
        a_name.len().cmp(&b_name.len())
    })
}

fn encode_catalog_key(parent_cnid: u32, name_u16: &[u16]) -> Vec<u8> {
    let key_len = (4 + 2 + name_u16.len() * 2) as u16;
    let mut k = Vec::with_capacity(2 + key_len as usize);
    k.extend_from_slice(&key_len.to_be_bytes());
    k.extend_from_slice(&parent_cnid.to_be_bytes());
    k.extend_from_slice(&(name_u16.len() as u16).to_be_bytes());
    for &u in name_u16 {
        k.extend_from_slice(&u.to_be_bytes());
    }
    k
}

fn encode_fork_data(logical_size: u64, clump_size: u32, start_block: u32, block_count: u32) -> [u8; 80] {
    let mut d = [0u8; 80];
    d[0..8].copy_from_slice(&logical_size.to_be_bytes());
    d[8..12].copy_from_slice(&clump_size.to_be_bytes());
    d[12..16].copy_from_slice(&block_count.to_be_bytes());
    if block_count > 0 {
        d[16..20].copy_from_slice(&start_block.to_be_bytes());
        d[20..24].copy_from_slice(&block_count.to_be_bytes());
    }
    d
}

fn encode_empty_btree(node_size: usize, max_key_len: u16, key_compare: u8) -> Vec<u8> {
    let mut buf = vec![0u8; node_size];
    // BTNodeDescriptor (14 bytes)
    buf[8] = 1; // kBTHeaderNode
    buf[9] = 0; // height
    buf[10..12].copy_from_slice(&3u16.to_be_bytes()); // numRecords = 3 (header, user, map)

    // BTHeaderRec at offset 14 (106 bytes)
    let hdr = 14;
    buf[hdr + 18..hdr + 20].copy_from_slice(&(node_size as u16).to_be_bytes());
    buf[hdr + 20..hdr + 22].copy_from_slice(&max_key_len.to_be_bytes());
    buf[hdr + 22..hdr + 26].copy_from_slice(&1u32.to_be_bytes()); // totalNodes = 1
    buf[hdr + 26..hdr + 30].copy_from_slice(&0u32.to_be_bytes()); // freeNodes = 0
    buf[hdr + 32..hdr + 36].copy_from_slice(&(node_size as u32).to_be_bytes()); // clumpSize
    buf[hdr + 37] = key_compare;
    buf[hdr + 38..hdr + 42].copy_from_slice(&0x0000_0006u32.to_be_bytes()); // kBTBigKeysMask | kBTVariableIndexKeysMask

    // Map record at offset 248: mark node 0 used (0x80)
    buf[248] = 0x80;

    // Record offsets at end of node (reverse order: rec0=14, rec1=120, rec2=248, free=node_size-8)
    let end = node_size;
    buf[end - 2..end].copy_from_slice(&14u16.to_be_bytes());
    buf[end - 4..end - 2].copy_from_slice(&120u16.to_be_bytes());
    buf[end - 6..end - 4].copy_from_slice(&248u16.to_be_bytes());
    buf[end - 8..end - 6].copy_from_slice(&((node_size - 8) as u16).to_be_bytes());
    buf
}

struct CatalogRec {
    parent_cnid: u32,
    name_u16: Vec<u16>,
    key_bytes: Vec<u8>,
    val_bytes: Vec<u8>,
}

fn build_catalog_btree(nodes: &[FsNode]) -> Vec<u8> {
    const HFS_MAC_EPOCH_2026: u32 = 3_881_000_000;
    let mut recs: Vec<CatalogRec> = Vec::with_capacity(nodes.len() * 2);

    for n in nodes {
        let name_u16 = utf16_be(&n.name);
        let key_bytes = encode_catalog_key(n.parent_cnid, &name_u16);

        match &n.payload {
            FsPayload::Dir => {
                // HFSPlusCatalogFolder (88 bytes)
                let mut v = vec![0u8; 88];
                v[0..2].copy_from_slice(&1u16.to_be_bytes()); // kHFSPlusFolderRecord
                v[4..8].copy_from_slice(&n.valence.to_be_bytes());
                v[8..12].copy_from_slice(&n.cnid.to_be_bytes());
                v[12..16].copy_from_slice(&HFS_MAC_EPOCH_2026.to_be_bytes()); // createDate
                v[16..20].copy_from_slice(&HFS_MAC_EPOCH_2026.to_be_bytes()); // contentModDate
                v[20..24].copy_from_slice(&HFS_MAC_EPOCH_2026.to_be_bytes()); // attributeModDate
                v[24..28].copy_from_slice(&HFS_MAC_EPOCH_2026.to_be_bytes()); // accessDate
                // permissions (16 bytes at offset 32): owner=0, group=0, admin/owner=0, fileMode at +42
                v[42..44].copy_from_slice(&0o040755u16.to_be_bytes());
                recs.push(CatalogRec {
                    parent_cnid: n.parent_cnid,
                    name_u16: name_u16.clone(),
                    key_bytes,
                    val_bytes: v,
                });

                // FolderThread record (key = (cnid, ""))
                let tkey = encode_catalog_key(n.cnid, &[]);
                let mut tv = Vec::with_capacity(10 + name_u16.len() * 2);
                tv.extend_from_slice(&3u16.to_be_bytes()); // kHFSPlusFolderThreadRecord
                tv.extend_from_slice(&0u16.to_be_bytes());
                tv.extend_from_slice(&n.parent_cnid.to_be_bytes());
                tv.extend_from_slice(&(name_u16.len() as u16).to_be_bytes());
                for &u in &name_u16 {
                    tv.extend_from_slice(&u.to_be_bytes());
                }
                recs.push(CatalogRec {
                    parent_cnid: n.cnid,
                    name_u16: Vec::new(),
                    key_bytes: tkey,
                    val_bytes: tv,
                });
            }
            FsPayload::File { data, mode } => {
                // HFSPlusCatalogFile (248 bytes)
                let mut v = vec![0u8; 248];
                v[0..2].copy_from_slice(&2u16.to_be_bytes()); // kHFSPlusFileRecord
                v[8..12].copy_from_slice(&n.cnid.to_be_bytes());
                v[12..16].copy_from_slice(&HFS_MAC_EPOCH_2026.to_be_bytes());
                v[16..20].copy_from_slice(&HFS_MAC_EPOCH_2026.to_be_bytes());
                v[20..24].copy_from_slice(&HFS_MAC_EPOCH_2026.to_be_bytes());
                v[24..28].copy_from_slice(&HFS_MAC_EPOCH_2026.to_be_bytes());
                v[42..44].copy_from_slice(&(0o100000u16 | (*mode & 0o777)).to_be_bytes());
                let fork = encode_fork_data(data.len() as u64, HFS_BLOCK_SIZE as u32, n.start_block, n.block_count);
                v[88..168].copy_from_slice(&fork);
                recs.push(CatalogRec {
                    parent_cnid: n.parent_cnid,
                    name_u16: name_u16.clone(),
                    key_bytes,
                    val_bytes: v,
                });

                // FileThread record
                let tkey = encode_catalog_key(n.cnid, &[]);
                let mut tv = Vec::with_capacity(10 + name_u16.len() * 2);
                tv.extend_from_slice(&4u16.to_be_bytes()); // kHFSPlusFileThreadRecord
                tv.extend_from_slice(&0u16.to_be_bytes());
                tv.extend_from_slice(&n.parent_cnid.to_be_bytes());
                tv.extend_from_slice(&(name_u16.len() as u16).to_be_bytes());
                for &u in &name_u16 {
                    tv.extend_from_slice(&u.to_be_bytes());
                }
                recs.push(CatalogRec {
                    parent_cnid: n.cnid,
                    name_u16: Vec::new(),
                    key_bytes: tkey,
                    val_bytes: tv,
                });
            }
            FsPayload::Symlink { target } => {
                let mut v = vec![0u8; 248];
                v[0..2].copy_from_slice(&2u16.to_be_bytes()); // kHFSPlusFileRecord
                v[8..12].copy_from_slice(&n.cnid.to_be_bytes());
                v[12..16].copy_from_slice(&HFS_MAC_EPOCH_2026.to_be_bytes());
                v[16..20].copy_from_slice(&HFS_MAC_EPOCH_2026.to_be_bytes());
                v[20..24].copy_from_slice(&HFS_MAC_EPOCH_2026.to_be_bytes());
                v[24..28].copy_from_slice(&HFS_MAC_EPOCH_2026.to_be_bytes());
                v[42..44].copy_from_slice(&0o120777u16.to_be_bytes());
                // FinderInfo at offset 48: fileType = 'slnk', fileCreator = 'rhap'
                v[48..52].copy_from_slice(b"slnk");
                v[52..56].copy_from_slice(b"rhap");
                let fork = encode_fork_data(target.len() as u64, HFS_BLOCK_SIZE as u32, n.start_block, n.block_count);
                v[88..168].copy_from_slice(&fork);
                recs.push(CatalogRec {
                    parent_cnid: n.parent_cnid,
                    name_u16: name_u16.clone(),
                    key_bytes,
                    val_bytes: v,
                });

                let tkey = encode_catalog_key(n.cnid, &[]);
                let mut tv = Vec::with_capacity(10 + name_u16.len() * 2);
                tv.extend_from_slice(&4u16.to_be_bytes());
                tv.extend_from_slice(&0u16.to_be_bytes());
                tv.extend_from_slice(&n.parent_cnid.to_be_bytes());
                tv.extend_from_slice(&(name_u16.len() as u16).to_be_bytes());
                for &u in &name_u16 {
                    tv.extend_from_slice(&u.to_be_bytes());
                }
                recs.push(CatalogRec {
                    parent_cnid: n.cnid,
                    name_u16: Vec::new(),
                    key_bytes: tkey,
                    val_bytes: tv,
                });
            }
        }
    }

    recs.sort_by(|a, b| cmp_hfs_keys(a.parent_cnid, &a.name_u16, b.parent_cnid, &b.name_u16));

    // Pack records into 8 KiB leaf nodes (node IDs start at 1).
    let mut leaves: Vec<(Vec<u8>, Vec<u8>)> = Vec::new(); // (first_key, node_bytes)
    let mut idx = 0usize;
    while idx < recs.len() {
        let mut node = vec![0u8; HFS_CATALOG_NODE_SIZE];
        let mut offsets: Vec<u16> = Vec::new();
        let mut pos = 14usize;
        let first_key = recs[idx].key_bytes.clone();

        while idx < recs.len() {
            let rec = &recs[idx];
            let rec_start = pos;
            let val_start = (rec_start + rec.key_bytes.len()).next_multiple_of(2);
            let rec_end = (val_start + rec.val_bytes.len()).next_multiple_of(2);
            let footer_needed = (offsets.len() + 2) * 2;
            if rec_end + footer_needed > HFS_CATALOG_NODE_SIZE {
                break;
            }
            offsets.push(rec_start as u16);
            node[rec_start..rec_start + rec.key_bytes.len()].copy_from_slice(&rec.key_bytes);
            node[val_start..val_start + rec.val_bytes.len()].copy_from_slice(&rec.val_bytes);
            pos = rec_end;
            idx += 1;
        }

        // Fill BTNodeDescriptor (fLink/bLink patched below)
        node[8] = 0xff; // kBTLeafNode (-1)
        node[9] = 1; // height 1
        node[10..12].copy_from_slice(&(offsets.len() as u16).to_be_bytes());
        // Write record offset table at end of node
        for (i, &off) in offsets.iter().enumerate() {
            let slot = HFS_CATALOG_NODE_SIZE - 2 * (i + 1);
            node[slot..slot + 2].copy_from_slice(&off.to_be_bytes());
        }
        let free_slot = HFS_CATALOG_NODE_SIZE - 2 * (offsets.len() + 1);
        node[free_slot..free_slot + 2].copy_from_slice(&(pos as u16).to_be_bytes());
        leaves.push((first_key, node));
    }

    let num_leaves = leaves.len();
    for i in 0..num_leaves {
        let f_link = if i + 1 < num_leaves { (i + 2) as u32 } else { 0u32 };
        let b_link = if i > 0 { i as u32 } else { 0u32 };
        leaves[i].1[0..4].copy_from_slice(&f_link.to_be_bytes());
        leaves[i].1[4..8].copy_from_slice(&b_link.to_be_bytes());
    }

    // Optional index root node if more than 1 leaf node exists
    let (root_node_id, tree_depth, index_node_opt): (u32, u16, Option<Vec<u8>>) = if num_leaves <= 1 {
        (if num_leaves == 1 { 1 } else { 0 }, if num_leaves == 1 { 1 } else { 0 }, None)
    } else {
        let idx_id = (1 + num_leaves) as u32;
        let mut idx_node = vec![0u8; HFS_CATALOG_NODE_SIZE];
        let mut offsets: Vec<u16> = Vec::new();
        let mut pos = 14usize;
        for (i, (first_key, _)) in leaves.iter().enumerate() {
            let child_node_id = (i + 1) as u32;
            offsets.push(pos as u16);
            idx_node[pos..pos + first_key.len()].copy_from_slice(first_key);
            let p_end = (pos + first_key.len()).next_multiple_of(2);
            idx_node[p_end..p_end + 4].copy_from_slice(&child_node_id.to_be_bytes());
            pos = p_end + 4;
        }
        idx_node[8] = 0; // kBTIndexNode
        idx_node[9] = 2; // height 2
        idx_node[10..12].copy_from_slice(&(offsets.len() as u16).to_be_bytes());
        for (i, &off) in offsets.iter().enumerate() {
            let slot = HFS_CATALOG_NODE_SIZE - 2 * (i + 1);
            idx_node[slot..slot + 2].copy_from_slice(&off.to_be_bytes());
        }
        let free_slot = HFS_CATALOG_NODE_SIZE - 2 * (offsets.len() + 1);
        idx_node[free_slot..free_slot + 2].copy_from_slice(&(pos as u16).to_be_bytes());
        (idx_id, 2, Some(idx_node))
    };

    let total_nodes = 1 + num_leaves + if index_node_opt.is_some() { 1 } else { 0 };
    let mut header = vec![0u8; HFS_CATALOG_NODE_SIZE];
    header[8] = 1; // kBTHeaderNode
    header[9] = 0;
    header[10..12].copy_from_slice(&3u16.to_be_bytes());

    let h = 14;
    header[h..h + 2].copy_from_slice(&tree_depth.to_be_bytes());
    header[h + 2..h + 6].copy_from_slice(&root_node_id.to_be_bytes());
    header[h + 6..h + 10].copy_from_slice(&(recs.len() as u32).to_be_bytes());
    header[h + 10..h + 14].copy_from_slice(&(if num_leaves > 0 { 1u32 } else { 0u32 }).to_be_bytes());
    header[h + 14..h + 18].copy_from_slice(&(num_leaves as u32).to_be_bytes());
    header[h + 18..h + 20].copy_from_slice(&(HFS_CATALOG_NODE_SIZE as u16).to_be_bytes());
    header[h + 20..h + 22].copy_from_slice(&516u16.to_be_bytes()); // maxKeyLength
    header[h + 22..h + 26].copy_from_slice(&(total_nodes as u32).to_be_bytes());
    header[h + 26..h + 30].copy_from_slice(&0u32.to_be_bytes()); // freeNodes
    header[h + 32..h + 36].copy_from_slice(&(HFS_CATALOG_NODE_SIZE as u32).to_be_bytes());
    header[h + 37] = 0xcf; // kHFSPlusCaseFolding
    header[h + 38..h + 42].copy_from_slice(&0x0000_0006u32.to_be_bytes());

    // Node allocation bitmap in header node (record 2 at offset 248)
    for n_id in 0..total_nodes {
        let byte_idx = 248 + n_id / 8;
        let bit = 7 - (n_id % 8);
        if byte_idx < HFS_CATALOG_NODE_SIZE - 8 {
            header[byte_idx] |= 1u8 << bit;
        }
    }
    let end = HFS_CATALOG_NODE_SIZE;
    header[end - 2..end].copy_from_slice(&14u16.to_be_bytes());
    header[end - 4..end - 2].copy_from_slice(&120u16.to_be_bytes());
    header[end - 6..end - 4].copy_from_slice(&248u16.to_be_bytes());
    header[end - 8..end - 6].copy_from_slice(&((HFS_CATALOG_NODE_SIZE - 8) as u16).to_be_bytes());

    let mut tree = Vec::with_capacity(total_nodes * HFS_CATALOG_NODE_SIZE);
    tree.extend_from_slice(&header);
    for (_, leaf) in leaves {
        tree.extend_from_slice(&leaf);
    }
    if let Some(idx_node) = index_node_opt {
        tree.extend_from_slice(&idx_node);
    }
    tree
}

fn build_gpt_hfs_disk(
    nodes: &mut [FsNode],
    next_cnid: u32,
    file_count: u32,
    folder_count: u32,
    volume_name: &str,
) -> Result<Vec<u8>, String> {
    // Layout in 4 KiB blocks:
    //   block 0: volume header (at +1024)
    //   block 1: allocation bitmap (1+ blocks)
    //   next:    extents B-tree (1 block = 4 KiB)
    //   next:    attributes B-tree (1 block = 4 KiB)
    //   next:    file & symlink data extents
    //   next:    catalog B-tree (built AFTER data extents are assigned!)
    //   last:    backup volume header (at total_bytes - 1024)
    let extents_tree = encode_empty_btree(HFS_NODE_SIZE_SMALL, 10, 0);
    let attrs_tree = encode_empty_btree(HFS_NODE_SIZE_SMALL, 266, 0);

    // Reserve 1 block for allocation bitmap (covers up to 32,768 blocks = 128 MiB; expand if larger)
    let est_data_blocks: u32 = nodes
        .iter()
        .map(|n| match &n.payload {
            FsPayload::File { data, .. } => data.len().div_ceil(HFS_BLOCK_SIZE) as u32,
            FsPayload::Symlink { target } => target.len().div_ceil(HFS_BLOCK_SIZE) as u32,
            FsPayload::Dir => 0,
        })
        .sum();
    let est_total_blocks = 64 + est_data_blocks + (nodes.len() as u32) * 2;
    let alloc_blocks = est_total_blocks.div_ceil((HFS_BLOCK_SIZE * 8) as u32).max(1);

    let alloc_start = 1u32;
    let extents_start = alloc_start + alloc_blocks;
    let extents_blocks = (extents_tree.len() / HFS_BLOCK_SIZE) as u32;
    let attrs_start = extents_start + extents_blocks;
    let attrs_blocks = (attrs_tree.len() / HFS_BLOCK_SIZE) as u32;
    let mut cursor = attrs_start + attrs_blocks;

    // Assign contiguous allocation blocks to every file & symlink
    for n in nodes.iter_mut() {
        let len = match &n.payload {
            FsPayload::File { data, .. } => data.len(),
            FsPayload::Symlink { target } => target.len(),
            FsPayload::Dir => 0,
        };
        if len > 0 {
            let blks = len.div_ceil(HFS_BLOCK_SIZE) as u32;
            n.start_block = cursor;
            n.block_count = blks;
            cursor += blks;
        }
    }

    // Build catalog B-tree now that all data fork extents are known
    let catalog_tree = build_catalog_btree(nodes);
    let catalog_start = cursor;
    let catalog_blocks = (catalog_tree.len() / HFS_BLOCK_SIZE) as u32;
    cursor += catalog_blocks;

    // Add 16 blocks of free headroom + final backup header block
    let total_blocks = (cursor + 17).max(64);
    let free_blocks = total_blocks - cursor - 1;
    let hfs_len = (total_blocks as usize) * HFS_BLOCK_SIZE;
    let hfs_sectors = hfs_len.div_ceil(SECTOR_SIZE) as u64;
    let first_usable_lba: u64 = 40;
    let part_last_lba = first_usable_lba + hfs_sectors - 1;
    let backup_entries_lba = part_last_lba + 1;
    let total_sectors = backup_entries_lba + 33;

    // Single disk allocation holding Protective MBR + Primary GPT + HFS+ Volume + Backup GPT!
    let mut disk = vec![0u8; (total_sectors as usize) * SECTOR_SIZE];
    let hfs_off = (first_usable_lba as usize) * SECTOR_SIZE;
    let vol = &mut disk[hfs_off..hfs_off + hfs_len];

    // Write allocation bitmap
    let alloc_off = (alloc_start as usize) * HFS_BLOCK_SIZE;
    let mark_used = |buf: &mut [u8], blk: u32| {
        let byte = alloc_off + (blk as usize) / 8;
        let bit = 7 - ((blk as usize) % 8);
        if byte < alloc_off + (alloc_blocks as usize) * HFS_BLOCK_SIZE {
            buf[byte] |= 1u8 << bit;
        }
    };
    for b in 0..cursor {
        mark_used(vol, b);
    }
    mark_used(vol, total_blocks - 1); // alternate volume header block

    // Write extents, attributes, file data, and catalog B-tree directly into the GPT partition slice
    vol[(extents_start as usize) * HFS_BLOCK_SIZE
        ..(extents_start as usize) * HFS_BLOCK_SIZE + extents_tree.len()]
        .copy_from_slice(&extents_tree);
    vol[(attrs_start as usize) * HFS_BLOCK_SIZE
        ..(attrs_start as usize) * HFS_BLOCK_SIZE + attrs_tree.len()]
        .copy_from_slice(&attrs_tree);
    for n in nodes.iter() {
        let bytes: &[u8] = match &n.payload {
            FsPayload::File { data, .. } => data,
            FsPayload::Symlink { target } => target,
            FsPayload::Dir => &[],
        };
        if !bytes.is_empty() {
            let dst = (n.start_block as usize) * HFS_BLOCK_SIZE;
            vol[dst..dst + bytes.len()].copy_from_slice(bytes);
        }
    }
    vol[(catalog_start as usize) * HFS_BLOCK_SIZE
        ..(catalog_start as usize) * HFS_BLOCK_SIZE + catalog_tree.len()]
        .copy_from_slice(&catalog_tree);

    // Construct 512-byte HFS+ Volume Header
    let mut vh = [0u8; 512];
    vh[0..2].copy_from_slice(b"H+");
    vh[2..4].copy_from_slice(&4u16.to_be_bytes()); // version 4
    vh[4..8].copy_from_slice(&0x0000_0100u32.to_be_bytes()); // kHFSVolumeUnmountedBit
    vh[8..12].copy_from_slice(b"Obnt"); // lastMountedVersion
    vh[16..20].copy_from_slice(&3_881_000_000u32.to_be_bytes()); // createDate
    vh[20..24].copy_from_slice(&3_881_000_000u32.to_be_bytes()); // modifyDate
    vh[32..36].copy_from_slice(&file_count.to_be_bytes());
    vh[36..40].copy_from_slice(&folder_count.to_be_bytes());
    vh[40..44].copy_from_slice(&(HFS_BLOCK_SIZE as u32).to_be_bytes());
    vh[44..48].copy_from_slice(&total_blocks.to_be_bytes());
    vh[48..52].copy_from_slice(&free_blocks.to_be_bytes());
    vh[52..56].copy_from_slice(&cursor.to_be_bytes()); // nextAllocation
    vh[56..60].copy_from_slice(&65536u32.to_be_bytes()); // rsrcClumpSize
    vh[60..64].copy_from_slice(&65536u32.to_be_bytes()); // dataClumpSize
    vh[64..68].copy_from_slice(&next_cnid.to_be_bytes());
    vh[68..72].copy_from_slice(&1u32.to_be_bytes()); // writeCount
    vh[72..80].copy_from_slice(&1u64.to_be_bytes()); // encodingsBitmap

    vh[112..192].copy_from_slice(&encode_fork_data(
        (alloc_blocks as u64) * (HFS_BLOCK_SIZE as u64),
        HFS_BLOCK_SIZE as u32,
        alloc_start,
        alloc_blocks,
    ));
    vh[192..272].copy_from_slice(&encode_fork_data(
        extents_tree.len() as u64,
        HFS_BLOCK_SIZE as u32,
        extents_start,
        extents_blocks,
    ));
    vh[272..352].copy_from_slice(&encode_fork_data(
        catalog_tree.len() as u64,
        HFS_CATALOG_NODE_SIZE as u32,
        catalog_start,
        catalog_blocks,
    ));
    vh[352..432].copy_from_slice(&encode_fork_data(
        attrs_tree.len() as u64,
        HFS_BLOCK_SIZE as u32,
        attrs_start,
        attrs_blocks,
    ));

    vol[1024..1536].copy_from_slice(&vh);
    let alt_off = hfs_len - 1024;
    vol[alt_off..alt_off + 512].copy_from_slice(&vh);

    // Stamp Protective MBR + Primary/Backup GPT headers into `disk`
    write_gpt_headers(&mut disk, first_usable_lba, part_last_lba, backup_entries_lba, total_sectors, volume_name);
    Ok(disk)
}

// ================================================================================================
// GPT Headers (Protective MBR + Primary GPT + Backup GPT)
// ================================================================================================

fn write_gpt_headers(
    disk: &mut [u8],
    first_usable_lba: u64,
    part_last_lba: u64,
    backup_entries_lba: u64,
    total_sectors: u64,
    volume_name: &str,
) {
    // Protective MBR at LBA 0
    let mbr = &mut disk[0..512];
    mbr[446 + 4] = 0xee; // GPT Protective partition type
    mbr[446 + 8..446 + 12].copy_from_slice(&1u32.to_le_bytes());
    let mbr_sz = (total_sectors - 1).min(u32::MAX as u64) as u32;
    mbr[446 + 12..446 + 16].copy_from_slice(&mbr_sz.to_le_bytes());
    mbr[510] = 0x55;
    mbr[511] = 0xaa;

    // Build 128-entry GPT partition array (16 KiB = 32 sectors)
    let mut entries = vec![0u8; 128 * 128];
    let apple_hfs_guid: [u8; 16] = [
        0x00, 0x53, 0x46, 0x48, 0x00, 0x00, 0xaa, 0x11, 0xaa, 0x11, 0x00, 0x30, 0x65, 0x43, 0xec,
        0xac,
    ];
    let part_guid: [u8; 16] = [
        0x4f, 0x62, 0x75, 0x6e, 0x74, 0x75, 0x4d, 0x61, 0x80, 0x01, 0x00, 0x11, 0x22, 0x33, 0x44,
        0x55,
    ];
    entries[0..16].copy_from_slice(&apple_hfs_guid);
    entries[16..32].copy_from_slice(&part_guid);
    entries[32..40].copy_from_slice(&first_usable_lba.to_le_bytes());
    entries[40..48].copy_from_slice(&part_last_lba.to_le_bytes());
    for (i, u) in volume_name.encode_utf16().take(35).enumerate() {
        entries[56 + i * 2..56 + i * 2 + 2].copy_from_slice(&u.to_le_bytes());
    }
    let entries_crc = crc32(&entries);

    disk[2 * SECTOR_SIZE..2 * SECTOR_SIZE + entries.len()].copy_from_slice(&entries);
    let b_ent_off = (backup_entries_lba as usize) * SECTOR_SIZE;
    disk[b_ent_off..b_ent_off + entries.len()].copy_from_slice(&entries);

    let disk_guid: [u8; 16] = [
        0x4f, 0x62, 0x44, 0x4d, 0x47, 0x00, 0x40, 0x00, 0x90, 0x00, 0xaa, 0xbb, 0xcc, 0xdd, 0xee,
        0xff,
    ];
    let make_gpt_hdr = |my_lba: u64, alt_lba: u64, ent_lba: u64| -> [u8; 512] {
        let mut h = [0u8; 512];
        h[0..8].copy_from_slice(b"EFI PART");
        h[8..12].copy_from_slice(&0x0001_0000u32.to_le_bytes());
        h[12..16].copy_from_slice(&92u32.to_le_bytes());
        h[24..32].copy_from_slice(&my_lba.to_le_bytes());
        h[32..40].copy_from_slice(&alt_lba.to_le_bytes());
        h[40..48].copy_from_slice(&first_usable_lba.to_le_bytes());
        h[48..56].copy_from_slice(&part_last_lba.to_le_bytes());
        h[56..72].copy_from_slice(&disk_guid);
        h[72..80].copy_from_slice(&ent_lba.to_le_bytes());
        h[80..84].copy_from_slice(&128u32.to_le_bytes());
        h[84..88].copy_from_slice(&128u32.to_le_bytes());
        h[88..92].copy_from_slice(&entries_crc.to_le_bytes());
        let hdr_crc = crc32(&h[0..92]);
        h[16..20].copy_from_slice(&hdr_crc.to_le_bytes());
        h
    };

    let primary_hdr = make_gpt_hdr(1, total_sectors - 1, 2);
    let backup_hdr = make_gpt_hdr(total_sectors - 1, 1, backup_entries_lba);
    disk[SECTOR_SIZE..2 * SECTOR_SIZE].copy_from_slice(&primary_hdr);
    let b_hdr_off = ((total_sectors - 1) as usize) * SECTOR_SIZE;
    disk[b_hdr_off..b_hdr_off + SECTOR_SIZE].copy_from_slice(&backup_hdr);
}

// ================================================================================================
// Apple UDIF (`koly` + `mish` + zlib `UDZO`) Container Encoder
// ================================================================================================

fn compress_udif_chunk(sector: u64, chunk: &[u8]) -> (u64, u64, u32, Option<Vec<u8>>) {
    let scnt = (chunk.len() / SECTOR_SIZE) as u64;
    if is_all_zero_fast(chunk) {
        return (sector, scnt, 0x0000_0000, None);
    }
    let compressed = zlib_compress(chunk);
    if compressed.len() < chunk.len() {
        (sector, scnt, 0x8000_0005, Some(compressed))
    } else {
        (sector, scnt, 0x0000_0001, Some(chunk.to_vec()))
    }
}

fn is_all_zero_fast(chunk: &[u8]) -> bool {
    let mut chunks = chunk.chunks_exact(8);
    for c in &mut chunks {
        if u64::from_ne_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]) != 0 {
            return false;
        }
    }
    chunks.remainder().iter().all(|&b| b == 0)
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn encode_udif_dmg(disk_img: &[u8], volume_name: &str) -> Vec<u8> {
    let total_sectors = (disk_img.len() / SECTOR_SIZE) as u64;

    struct BlkxEntry {
        chunk_type: u32,
        sector_num: u64,
        sector_cnt: u64,
        comp_off: u64,
        comp_len: u64,
    }

    let chunk_bytes = UDIF_CHUNK_SECTORS * SECTOR_SIZE;
    let raw_chunks: Vec<(u64, &[u8])> = disk_img
        .chunks(chunk_bytes)
        .enumerate()
        .map(|(i, c)| ((i * UDIF_CHUNK_SECTORS) as u64, c))
        .collect();

    // Compress all non-zero 256 KiB UDIF chunks in parallel across CPU cores!
    let compressed_chunks: Vec<(u64, u64, u32, Option<Vec<u8>>)> = if raw_chunks.len() <= 2 {
        raw_chunks
            .iter()
            .map(|&(sector, chunk)| compress_udif_chunk(sector, chunk))
            .collect()
    } else {
        let threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
            .min(raw_chunks.len())
            .min(8);
        let per = raw_chunks.len().div_ceil(threads);
        std::thread::scope(|scope| {
            let handles: Vec<_> = raw_chunks
                .chunks(per)
                .map(|batch| {
                    scope.spawn(move || {
                        batch
                            .iter()
                            .map(|&(sector, chunk)| compress_udif_chunk(sector, chunk))
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            handles
                .into_iter()
                .flat_map(|h| h.join().unwrap())
                .collect()
        })
    };

    let mut data_fork: Vec<u8> = Vec::with_capacity(disk_img.len() / 2);
    let mut entries: Vec<BlkxEntry> = Vec::with_capacity(compressed_chunks.len() + 1);
    for (sector, scnt, kind, payload) in compressed_chunks {
        let comp_off = data_fork.len() as u64;
        let comp_len = match payload {
            Some(bytes) => {
                let len = bytes.len() as u64;
                data_fork.extend_from_slice(&bytes);
                len
            }
            None => 0,
        };
        entries.push(BlkxEntry {
            chunk_type: kind,
            sector_num: sector,
            sector_cnt: scnt,
            comp_off,
            comp_len,
        });
    }
    // End-of-table terminator entry
    entries.push(BlkxEntry {
        chunk_type: 0xffff_ffff,
        sector_num: total_sectors,
        sector_cnt: 0,
        comp_off: data_fork.len() as u64,
        comp_len: 0,
    });

    let data_crc = crc32(&data_fork);
    let raw_disk_crc = crc32(disk_img);

    // Build 204-byte Apple `mish` (`BLKXTable`) header + 40-byte entries
    let mut mish = vec![0u8; 204 + entries.len() * 40];
    mish[0..4].copy_from_slice(b"mish");
    mish[4..8].copy_from_slice(&1u32.to_be_bytes()); // version
    mish[8..16].copy_from_slice(&0u64.to_be_bytes()); // first sector
    mish[16..24].copy_from_slice(&total_sectors.to_be_bytes()); // sector count
    mish[24..32].copy_from_slice(&0u64.to_be_bytes()); // data start
    mish[32..36].copy_from_slice(&((UDIF_CHUNK_SECTORS as u32) + 8).to_be_bytes()); // buffersNeeded hint
    mish[36..40].copy_from_slice(&0u32.to_be_bytes()); // blockDescriptors
    // Checksum block inside mish at offset 64: type = 2 (CRC-32), size = 32 bits, checksum[0] = raw_disk_crc
    mish[64..68].copy_from_slice(&2u32.to_be_bytes());
    mish[68..72].copy_from_slice(&32u32.to_be_bytes());
    mish[72..76].copy_from_slice(&raw_disk_crc.to_be_bytes());
    mish[200..204].copy_from_slice(&(entries.len() as u32).to_be_bytes());

    for (i, e) in entries.iter().enumerate() {
        let o = 204 + i * 40;
        mish[o..o + 4].copy_from_slice(&e.chunk_type.to_be_bytes());
        mish[o + 8..o + 16].copy_from_slice(&e.sector_num.to_be_bytes());
        mish[o + 16..o + 24].copy_from_slice(&e.sector_cnt.to_be_bytes());
        mish[o + 24..o + 32].copy_from_slice(&e.comp_off.to_be_bytes());
        mish[o + 32..o + 40].copy_from_slice(&e.comp_len.to_be_bytes());
    }

    let mish_b64 = base64_encode(&mish, Some(72));
    let safe_vol = xml_escape(volume_name);
    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n\
         <dict>\n\
         \t<key>resource-fork</key>\n\
         \t<dict>\n\
         \t\t<key>blkx</key>\n\
         \t\t<array>\n\
         \t\t\t<dict>\n\
         \t\t\t\t<key>Attributes</key>\n\
         \t\t\t\t<string>0x0050</string>\n\
         \t\t\t\t<key>CFName</key>\n\
         \t\t\t\t<string>{safe_vol} (Apple_HFS)</string>\n\
         \t\t\t\t<key>Data</key>\n\
         \t\t\t\t<data>\n\
         {mish_b64}\n\
         \t\t\t\t</data>\n\
         \t\t\t\t<key>ID</key>\n\
         \t\t\t\t<string>0</string>\n\
         \t\t\t\t<key>Name</key>\n\
         \t\t\t\t<string>{safe_vol} (Apple_HFS)</string>\n\
         \t\t\t</dict>\n\
         \t\t</array>\n\
         \t</dict>\n\
         </dict>\n\
         </plist>\n"
    );
    let xml_bytes = xml.as_bytes();
    let data_len = data_fork.len() as u64;
    let xml_off = data_len;
    let xml_len = xml_bytes.len() as u64;

    // Exact Apple 512-byte UDIFResourceFile (`koly`) trailer:
    //   0..4:   "koly"
    //   4..8:   version = 4
    //   8..12:  headerSize = 512
    //   12..16: flags = 1 (flattened)
    //   24..32: dataForkOffset = 0
    //   32..40: dataForkLength
    //   56..60: segmentNumber = 1
    //   60..64: segmentCount = 1
    //   64..80: segmentID (16-byte UUID)
    //   80..216: dataForkChecksum (type=2 at 80, size=32 at 84, crc32 at 88..92)
    //   216..224: xmlOffset
    //   224..232: xmlLength
    //   240..248: codeSignatureOffset (0 until signed/stapled)
    //   248..256: codeSignatureSize
    //   352..488: masterChecksum (type=2 at 352, size=32 at 356, crc32 at 360..364)
    //   488..492: imageVariant = 1
    //   492..500: sectorCount
    let mut koly = [0u8; 512];
    koly[0..4].copy_from_slice(b"koly");
    koly[4..8].copy_from_slice(&4u32.to_be_bytes());
    koly[8..12].copy_from_slice(&512u32.to_be_bytes());
    koly[12..16].copy_from_slice(&1u32.to_be_bytes());
    koly[24..32].copy_from_slice(&0u64.to_be_bytes());
    koly[32..40].copy_from_slice(&data_len.to_be_bytes());
    koly[56..60].copy_from_slice(&1u32.to_be_bytes()); // segmentNumber
    koly[60..64].copy_from_slice(&1u32.to_be_bytes()); // segmentCount
    let seg_uuid: [u8; 16] = [
        0x4f, 0x62, 0x75, 0x6e, 0x74, 0x75, 0x44, 0x4d, 0x80, 0x04,
        (data_crc >> 24) as u8, (data_crc >> 16) as u8, (data_crc >> 8) as u8, data_crc as u8,
        (raw_disk_crc >> 8) as u8, raw_disk_crc as u8,
    ];
    koly[64..80].copy_from_slice(&seg_uuid);
    // dataForkChecksum at offset 80 (type=2 CRC32, size=32 bits, data[0]=data_crc)
    koly[80..84].copy_from_slice(&2u32.to_be_bytes());
    koly[84..88].copy_from_slice(&32u32.to_be_bytes());
    koly[88..92].copy_from_slice(&data_crc.to_be_bytes());
    // XML plist offset (216) & length (224)
    koly[216..224].copy_from_slice(&xml_off.to_be_bytes());
    koly[224..232].copy_from_slice(&xml_len.to_be_bytes());
    // masterChecksum at offset 352 (CRC-32 over mish checksums)
    let master_crc = crc32(&mish[72..76]);
    koly[352..356].copy_from_slice(&2u32.to_be_bytes());
    koly[356..360].copy_from_slice(&32u32.to_be_bytes());
    koly[360..364].copy_from_slice(&master_crc.to_be_bytes());
    // Image variant (488) = 1 (UDIF), sector count (492)
    koly[488..492].copy_from_slice(&1u32.to_be_bytes());
    koly[492..500].copy_from_slice(&total_sectors.to_be_bytes());

    let mut out = Vec::with_capacity(data_fork.len() + xml_bytes.len() + 512);
    out.extend_from_slice(&data_fork);
    out.extend_from_slice(xml_bytes);
    out.extend_from_slice(&koly);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_valid_udif_koly_dmg() {
        let dir = std::env::temp_dir().join(format!("obuntu_dmg_unit_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let app = dir.join("Demo.app");
        fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        fs::write(app.join("Contents/Info.plist"), "<plist></plist>").unwrap();
        fs::write(app.join("Contents/MacOS/Demo"), b"macho-payload-bytes").unwrap();

        let dmg_out = dir.join("Demo.dmg");
        let rep = create_dmg_from_app(&app, &dmg_out, &DmgOptions::new("Demo")).unwrap();
        let bytes = fs::read(&dmg_out).unwrap();
        assert!(bytes.len() > 512);
        assert_eq!(&bytes[bytes.len() - 512..bytes.len() - 508], b"koly");
        assert!(rep.file_count >= 3); // Info.plist, Demo, Applications symlink
        assert!(rep.compressed_dmg_bytes < rep.raw_disk_bytes);

        let _ = fs::remove_dir_all(&dir);
    }
}
