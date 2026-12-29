//! Pure-Rust Apple Flat Product Archive `.pkg` Creator (`xar!` + `Distribution` + `PackageInfo`
//! + `Bom` + gzip-compressed ODC `070707` CPIO `Payload`).
//!
//! Follows Apple's Mac App Store `productbuild --component App.app /Applications App.pkg` layout
//! natively on both Linux and Windows with zero Apple tools and zero third-party crates.

use crate::codesign::CmsSigningIdentity;
use crate::deflate::{base64_encode, crc32, gzip_compress_parallel, sha1, zlib_compress};
use crate::sha256::hex_lower;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Configuration for building an Apple flat installer `.pkg`.
#[derive(Debug, Clone)]
pub struct PkgOptions {
    pub bundle_id: String,
    pub version: String,
    pub install_location: String,
    pub title: String,
    pub min_macos: String,
    /// Optional Apple Installer certificate (`3rd Party Mac Developer Installer` /
    /// `Developer ID Installer`) for `productsign`-equivalent XAR TOC signing.
    pub installer_identity: Option<CmsSigningIdentity>,
}

impl PkgOptions {
    pub fn new(title: impl Into<String>, bundle_id: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            bundle_id: bundle_id.into(),
            version: version.into(),
            install_location: "/Applications".to_string(),
            min_macos: "14.0".to_string(),
            installer_identity: None,
        }
    }
}

/// Summary returned after creating a flat `.pkg`.
#[derive(Debug, Clone)]
pub struct PkgReport {
    pub pkg_path: PathBuf,
    pub payload_files: usize,
    pub payload_uncompressed_bytes: u64,
    pub pkg_bytes: u64,
    pub signed: bool,
}

struct PayloadEntry {
    rel_path: String,
    mode: u32,
    data: Vec<u8>,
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

/// Build an Apple Mac App Store–structured flat Product Archive `.pkg` wrapping `app_dir`.
pub fn create_pkg_from_app(
    app_dir: &Path,
    out_pkg: &Path,
    opts: &PkgOptions,
) -> Result<PkgReport, String> {
    if !app_dir.is_dir() {
        return Err(format!("app bundle directory not found: {}", app_dir.display()));
    }
    let app_name = app_dir
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| format!("invalid app dir name: {}", app_dir.display()))?
        .to_string();

    // 1. Collect all files & dirs into ODC 070707 CPIO Payload
    let mut entries = Vec::new();
    entries.push(PayloadEntry {
        rel_path: ".".to_string(),
        mode: 0o040755,
        data: Vec::new(),
    });
    collect_payload(app_dir, &format!("./{app_name}"), &mut entries)?;

    let est_cpio: usize = entries.iter().map(|e| 96 + e.rel_path.len() + e.data.len()).sum::<usize>() + 128;
    let mut total_kbytes = 0u64;
    let mut payload_uncompressed = 0u64;
    let mut cpio = Vec::with_capacity(est_cpio);
    for (idx, e) in entries.iter().enumerate() {
        payload_uncompressed += e.data.len() as u64;
        total_kbytes += e.data.len().div_ceil(1024) as u64;
        push_cpio_odc(&mut cpio, (idx + 1) as u32, e.mode, &e.rel_path, &e.data);
    }
    push_cpio_odc(&mut cpio, 0, 0, "TRAILER!!!", &[]);

    let payload_gz = gzip_compress_parallel(&cpio);

    // 2. Build component PackageInfo XML + Distribution XML + real Apple BOMStore v1
    let comp_name = format!("{}.pkg", opts.title);
    let install_kb = total_kbytes.max(1);
    let safe_id = xml_escape(&opts.bundle_id);
    let safe_ver = xml_escape(&opts.version);
    let safe_loc = xml_escape(&opts.install_location);
    let safe_app = xml_escape(&app_name);
    let safe_title = xml_escape(&opts.title);
    let safe_min = xml_escape(&opts.min_macos);
    let safe_comp = xml_escape(&comp_name);

    let pkg_info_xml = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
         <pkg-info format-version=\"2\" identifier=\"{safe_id}\" version=\"{safe_ver}\" install-location=\"{safe_loc}\" auth=\"root\">\n\
           <payload installKBytes=\"{install_kb}\" numberOfFiles=\"{n}\"/>\n\
           <bundle-version>\n\
             <bundle id=\"{safe_id}\" CFBundleIdentifier=\"{safe_id}\" path=\"./{safe_app}\" CFBundleShortVersionString=\"{safe_ver}\" CFBundleVersion=\"{safe_ver}\"/>\n\
           </bundle-version>\n\
         </pkg-info>\n",
        n = entries.len(),
    );

    let dist_xml = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
         <installer-gui-script minSpecVersion=\"2\">\n\
           <title>{safe_title}</title>\n\
           <product id=\"{safe_id}\" version=\"{safe_ver}\"/>\n\
           <options customize=\"never\" require-scripts=\"false\" hostArchitectures=\"arm64,x86_64\"/>\n\
           <volume-check>\n\
             <allowed-os-versions>\n\
               <os-version min=\"{safe_min}\"/>\n\
             </allowed-os-versions>\n\
           </volume-check>\n\
           <choices-outline>\n\
             <line choice=\"default\">\n\
               <line choice=\"{safe_id}\"/>\n\
             </line>\n\
           </choices-outline>\n\
           <choice id=\"default\"/>\n\
           <choice id=\"{safe_id}\" visible=\"false\">\n\
             <pkg-ref id=\"{safe_id}\"/>\n\
           </choice>\n\
           <pkg-ref id=\"{safe_id}\" version=\"{safe_ver}\" installKBytes=\"{install_kb}\" onConclusion=\"none\">#{safe_comp}</pkg-ref>\n\
         </installer-gui-script>\n"
    );

    let bom_bytes = build_real_bom(&entries);

    // 3. Assemble XAR v1 flat archive (`xar!` + zlib XML TOC + heap + optional productsign XAR TOC signature)
    let (xar_bytes, signed) = build_xar_product_archive(
        dist_xml.as_bytes(),
        &comp_name,
        pkg_info_xml.as_bytes(),
        &bom_bytes,
        &payload_gz,
        opts.installer_identity.as_ref(),
    )?;

    if let Some(parent) = out_pkg.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create dir {}: {e}", parent.display()))?;
        }
    }
    fs::write(out_pkg, &xar_bytes)
        .map_err(|e| format!("failed to write .pkg {}: {e}", out_pkg.display()))?;

    Ok(PkgReport {
        pkg_path: out_pkg.to_path_buf(),
        payload_files: entries.len().saturating_sub(1),
        payload_uncompressed_bytes: payload_uncompressed,
        pkg_bytes: xar_bytes.len() as u64,
        signed,
    })
}

fn collect_payload(src: &Path, rel: &str, out: &mut Vec<PayloadEntry>) -> Result<(), String> {
    let meta = fs::symlink_metadata(src)
        .map_err(|e| format!("stat failed for {}: {e}", src.display()))?;
    if meta.file_type().is_symlink() {
        let target = fs::read_link(src)
            .map_err(|e| format!("read_link failed for {}: {e}", src.display()))?;
        out.push(PayloadEntry {
            rel_path: rel.to_string(),
            mode: 0o120777,
            data: target.to_string_lossy().as_bytes().to_vec(),
        });
        return Ok(());
    }
    if meta.is_dir() {
        out.push(PayloadEntry {
            rel_path: rel.to_string(),
            mode: 0o040755,
            data: Vec::new(),
        });
        let mut children: Vec<PathBuf> = fs::read_dir(src)
            .map_err(|e| format!("read_dir failed for {}: {e}", src.display()))?
            .flatten()
            .map(|e| e.path())
            .collect();
        children.sort();
        for child in children {
            let name = child.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if !name.is_empty() {
                collect_payload(&child, &format!("{rel}/{name}"), out)?;
            }
        }
        return Ok(());
    }
    let data = fs::read(src).map_err(|e| format!("read failed for {}: {e}", src.display()))?;
    let perm = detect_perm(src, &meta);
    out.push(PayloadEntry {
        rel_path: rel.to_string(),
        mode: 0o100000 | perm,
        data,
    });
    Ok(())
}

#[cfg(unix)]
fn detect_perm(path: &Path, meta: &fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    let m = meta.permissions().mode() & 0o777;
    if m != 0 {
        m
    } else if path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        == Some("MacOS")
    {
        0o755
    } else {
        0o644
    }
}

#[cfg(not(unix))]
fn detect_perm(path: &Path, _meta: &fs::Metadata) -> u32 {
    if path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        == Some("MacOS")
    {
        0o755
    } else {
        0o644
    }
}

fn push_cpio_odc(out: &mut Vec<u8>, ino: u32, mode: u32, name: &str, data: &[u8]) {
    let namesize = name.len() + 1;
    let hdr = format!(
        "070707000000{:06o}{:06o}00000000000000000100000000000000000{:06o}{:011o}",
        ino & 0o777777,
        mode & 0o777777,
        namesize & 0o777777,
        data.len()
    );
    out.extend_from_slice(hdr.as_bytes());
    out.extend_from_slice(name.as_bytes());
    out.push(0);
    out.extend_from_slice(data);
}

/// Build a real Apple `BOMStore` v1 Bill of Materials with `BomInfo` and `Paths` (`BOMTree`
/// leaf `BOMPaths`) listing every directory and file with POSIX mode, size, and CRC-32.
fn build_real_bom(entries: &[PayloadEntry]) -> Vec<u8> {
    // Block 0: null (0, 0)
    // Block 1: BomInfo (24 bytes: version=1, numberOfPaths, numberOfInfoEntries=1, infoEntry)
    // Block 2: Paths BOMTree header (21 bytes: 'tree', version=1, child=3, blockSize=4096, pathCount, unknown=0)
    // Block 3: Paths BOMPaths leaf node (isLeaf=1, count, forward=0, backward=0, (valIdx, keyIdx)*)
    // Blocks 4..: alternating (BOMPathInfo2, BOMPathIndices) for each entry
    let mut blocks: Vec<Vec<u8>> = Vec::with_capacity(4 + entries.len() * 2);
    blocks.push(Vec::new()); // block 0 = reserved null

    let mut bom_info = Vec::with_capacity(28);
    bom_info.extend_from_slice(&1u32.to_be_bytes()); // version
    bom_info.extend_from_slice(&(entries.len() as u32).to_be_bytes()); // numberOfPaths
    bom_info.extend_from_slice(&1u32.to_be_bytes()); // numberOfInfoEntries
    bom_info.extend_from_slice(&0u32.to_be_bytes());
    bom_info.extend_from_slice(&0u32.to_be_bytes());
    bom_info.extend_from_slice(&(entries.len() as u32).to_be_bytes());
    bom_info.extend_from_slice(&0u32.to_be_bytes());
    blocks.push(bom_info); // block 1

    let mut tree_hdr = Vec::with_capacity(21);
    tree_hdr.extend_from_slice(b"tree");
    tree_hdr.extend_from_slice(&1u32.to_be_bytes()); // version
    tree_hdr.extend_from_slice(&3u32.to_be_bytes()); // child = block 3
    tree_hdr.extend_from_slice(&4096u32.to_be_bytes()); // blockSize
    tree_hdr.extend_from_slice(&(entries.len() as u32).to_be_bytes()); // pathCount
    tree_hdr.push(0);
    blocks.push(tree_hdr); // block 2

    blocks.push(Vec::new()); // placeholder for block 3 (leaf BOMPaths)

    // Assign numeric path IDs (1-based) and build sorted (parent_id, leaf_name) entries per BOMTree spec
    let mut id_by_path = std::collections::HashMap::<String, u32>::new();
    let mut leaf_records: Vec<(u32, String, u32, u32)> = Vec::with_capacity(entries.len());

    for (idx, e) in entries.iter().enumerate() {
        let my_id = (idx + 1) as u32;
        id_by_path.insert(e.rel_path.clone(), my_id);
        let (parent_id, leaf_name) = if e.rel_path == "." {
            (0u32, ".")
        } else if let Some((par, name)) = e.rel_path.rsplit_once('/') {
            (*id_by_path.get(par).unwrap_or(&1), name)
        } else {
            (1u32, e.rel_path.as_str())
        };

        let is_dir = (e.mode & 0o170000) == 0o040000;
        let is_link = (e.mode & 0o170000) == 0o120000;
        let bom_type: u8 = if is_dir {
            2 // kBOMDirType
        } else if is_link {
            3 // kBOMLinkType
        } else {
            1 // kBOMFileType
        };

        // BOMPathInfo2: type(1) + pad(1) + arch(2) + mode(2) + uid(4) + gid(4) + modtime(4) +
        // size(4) + pad(1) + crc32(4) + linkNameLength(4) + [linkName + NUL if symlink]
        let info2_block_idx = blocks.len() as u32;
        let mut info2 = Vec::with_capacity(35 + if is_link { e.data.len() + 1 } else { 0 });
        info2.push(bom_type);
        info2.push(0);
        info2.extend_from_slice(&0u16.to_be_bytes()); // architecture
        info2.extend_from_slice(&(e.mode as u16).to_be_bytes());
        info2.extend_from_slice(&0u32.to_be_bytes()); // uid
        info2.extend_from_slice(&0u32.to_be_bytes()); // gid
        info2.extend_from_slice(&1_766_976_000u32.to_be_bytes()); // modtime
        info2.extend_from_slice(&(e.data.len() as u32).to_be_bytes());
        info2.push(0);
        info2.extend_from_slice(&crc32(&e.data).to_be_bytes());
        if is_link {
            info2.extend_from_slice(&((e.data.len() + 1) as u32).to_be_bytes());
            info2.extend_from_slice(&e.data);
            info2.push(0);
        } else {
            info2.extend_from_slice(&0u32.to_be_bytes());
        }
        blocks.push(info2);

        let info1_block_idx = blocks.len() as u32;
        let mut info1 = Vec::with_capacity(8);
        info1.extend_from_slice(&my_id.to_be_bytes());
        info1.extend_from_slice(&info2_block_idx.to_be_bytes());
        blocks.push(info1);

        let key_block_idx = blocks.len() as u32;
        let mut key = Vec::with_capacity(4 + leaf_name.len() + 1);
        key.extend_from_slice(&parent_id.to_be_bytes());
        key.extend_from_slice(leaf_name.as_bytes());
        key.push(0);
        blocks.push(key);

        leaf_records.push((parent_id, leaf_name.to_string(), info1_block_idx, key_block_idx));
    }
    leaf_records.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

    let mut leaf = Vec::with_capacity(12 + entries.len() * 8);
    leaf.extend_from_slice(&1u16.to_be_bytes()); // isLeaf = 1
    leaf.extend_from_slice(&(leaf_records.len() as u16).to_be_bytes()); // count
    leaf.extend_from_slice(&0u32.to_be_bytes()); // forward
    leaf.extend_from_slice(&0u32.to_be_bytes()); // backward
    for (_, _, info1_idx, key_idx) in leaf_records {
        leaf.extend_from_slice(&info1_idx.to_be_bytes());
        leaf.extend_from_slice(&key_idx.to_be_bytes());
    }
    // Ensure BOMTree blockSize in block 2 is always >= leaf.len() (safe even for 1,000+ file apps!)
    let block_sz = (leaf.len().max(4096)).next_multiple_of(4096) as u32;
    blocks[2][12..16].copy_from_slice(&block_sz.to_be_bytes());
    blocks[3] = leaf;

    // Serialize BOMStore: 512-byte header + block data + block table + vars table
    let mut out = vec![0u8; 512];
    let mut ptrs: Vec<(u32, u32)> = Vec::with_capacity(blocks.len());
    for blk in &blocks {
        if blk.is_empty() {
            ptrs.push((0, 0));
        } else {
            let off = out.len() as u32;
            out.extend_from_slice(blk);
            ptrs.push((off, blk.len() as u32));
        }
    }

    // BOMBlockTable: count (u32) + (address: u32, length: u32)* + free list count (u32 = 0)
    let index_off = out.len() as u32;
    out.extend_from_slice(&(ptrs.len() as u32).to_be_bytes());
    for (addr, len) in &ptrs {
        out.extend_from_slice(&addr.to_be_bytes());
        out.extend_from_slice(&len.to_be_bytes());
    }
    out.extend_from_slice(&0u32.to_be_bytes()); // free list count
    let index_len = (out.len() as u32) - index_off;

    // BOMVars: count=2 ("BomInfo" -> 1, "Paths" -> 2)
    let vars_off = out.len() as u32;
    out.extend_from_slice(&2u32.to_be_bytes());
    for &(blk_idx, name) in &[(1u32, "BomInfo"), (2u32, "Paths")] {
        out.extend_from_slice(&blk_idx.to_be_bytes());
        out.push(name.len() as u8);
        out.extend_from_slice(name.as_bytes());
    }
    let vars_len = (out.len() as u32) - vars_off;

    // Patch 512-byte BOMHeader
    out[0..8].copy_from_slice(b"BOMStore");
    out[8..12].copy_from_slice(&1u32.to_be_bytes());
    out[12..16].copy_from_slice(&((blocks.len() - 1) as u32).to_be_bytes());
    out[16..20].copy_from_slice(&index_off.to_be_bytes());
    out[20..24].copy_from_slice(&index_len.to_be_bytes());
    out[24..28].copy_from_slice(&vars_off.to_be_bytes());
    out[28..32].copy_from_slice(&vars_len.to_be_bytes());
    out
}

fn read_cert_der_b64(pem_path: &Path) -> Result<Vec<String>, String> {
    let text = fs::read_to_string(pem_path)
        .map_err(|e| format!("failed to read PEM {}: {e}", pem_path.display()))?;
    let mut certs = Vec::new();
    let mut rest = text.as_str();
    while let Some(s) = rest.find("-----BEGIN CERTIFICATE-----") {
        let after = &rest[s + "-----BEGIN CERTIFICATE-----".len()..];
        let Some(e) = after.find("-----END CERTIFICATE-----") else { break };
        let body: String = after[..e]
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        if !body.is_empty() {
            certs.push(body);
        }
        rest = &after[e + "-----END CERTIFICATE-----".len()..];
    }
    if certs.is_empty() {
        return Err(format!("no X.509 CERTIFICATE block found in {}", pem_path.display()));
    }
    Ok(certs)
}

fn sign_xar_toc_cms_files(
    toc_sha1: &[u8],
    cert_path: &Path,
    key_path: &Path,
    chain_opt: Option<&Path>,
) -> Result<Vec<u8>, String> {
    let openssl = crate::toolchain::find_openssl_bin();
    let mut cmd = Command::new(openssl);
    cmd.args([
        "cms",
        "-sign",
        "-binary",
        "-nosmimecap",
        "-md",
        "sha256",
        "-outform",
        "DER",
        "-signer",
    ])
    .arg(cert_path)
    .arg("-inkey")
    .arg(key_path);
    if let Some(chain) = chain_opt {
        cmd.arg("-certfile").arg(chain);
    }
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to spawn openssl for XAR productsign: {e}"))?;
    {
        use std::io::Write;
        child
            .stdin
            .as_mut()
            .ok_or("openssl stdin unavailable")?
            .write_all(toc_sha1)
            .map_err(|e| e.to_string())?;
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(format!(
            "XAR productsign CMS failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(out.stdout)
}

fn build_xar_product_archive(
    dist_xml: &[u8],
    comp_dir_name: &str,
    pkg_info_xml: &[u8],
    bom_bytes: &[u8],
    payload_gz: &[u8],
    installer_id: Option<&CmsSigningIdentity>,
) -> Result<(Vec<u8>, bool), String> {
    // Resolve PEM or .p12 installer identity cleanly once (works on both Linux & Windows!)
    let resolved_id = match installer_id {
        Some(id) => Some(crate::codesign::resolve_pem_files(id)?),
        None => None,
    };

    // Pre-measure exact CMS DER length on a 20-byte digest so `<x-signature><size>` matches the
    // exact DER payload length with ZERO trailing zero-byte garbage (required by Apple pkgutil/Transporter)!
    let sig_meta: Option<(usize, String)> = match &resolved_id {
        Some((cert_p, key_p, chain_opt, _)) => {
            let probe_der = sign_xar_toc_cms_files(&[0u8; 20], cert_p, key_p, chain_opt.as_deref())?;
            let _ = base64_encode(&probe_der, None);
            let mut cert_tags = String::new();
            for b64 in read_cert_der_b64(cert_p)? {
                cert_tags.push_str(&format!("        <X509Certificate>{b64}</X509Certificate>\n"));
            }
            if let Some(ch) = chain_opt {
                if let Ok(more) = read_cert_der_b64(ch) {
                    for b64 in more {
                        cert_tags.push_str(&format!("        <X509Certificate>{b64}</X509Certificate>\n"));
                    }
                }
            }
            Some((probe_der.len(), cert_tags))
        }
        None => None,
    };

    let dist_sha = hex_lower(&sha1(dist_xml));
    let info_sha = hex_lower(&sha1(pkg_info_xml));
    let bom_sha = hex_lower(&sha1(bom_bytes));
    let pay_sha = hex_lower(&sha1(payload_gz));

    // Up to 2 passes if ECDSA DER signature length varies by 1-2 bytes between probe & real digest
    let mut sig_len_est = sig_meta.as_ref().map(|(l, _)| *l).unwrap_or(0);
    let result = (|| -> Result<(Vec<u8>, bool), String> {
        for _attempt in 0..3 {
            let mut heap = Vec::with_capacity(
                20 + sig_len_est + dist_xml.len() + pkg_info_xml.len() + bom_bytes.len() + payload_gz.len(),
            );
            let cksum_off = 0usize;
            heap.extend_from_slice(&[0u8; 20]); // placeholder for TOC SHA-1

            let sig_off = heap.len();
            if sig_len_est > 0 {
                heap.resize(sig_off + sig_len_est, 0);
            }

            let dist_off = heap.len();
            heap.extend_from_slice(dist_xml);
            let info_off = heap.len();
            heap.extend_from_slice(pkg_info_xml);
            let bom_off = heap.len();
            heap.extend_from_slice(bom_bytes);
            let pay_off = heap.len();
            heap.extend_from_slice(payload_gz);

            let sig_xml = match &sig_meta {
                Some((_, certs)) => format!(
                    "  <x-signature style=\"CMS\">\n\
                       <offset>{sig_off}</offset>\n\
                       <size>{sig_len_est}</size>\n\
                       <KeyInfo xmlns=\"http://www.w3.org/2000/09/xmldsig#\">\n\
                         <X509Data>\n\
                     {certs}\
                         </X509Data>\n\
                       </KeyInfo>\n\
                     </x-signature>\n"
                ),
                None => String::new(),
            };

            let toc_xml = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
                 <xar>\n\
                 <toc>\n\
                   <checksum style=\"sha1\">\n\
                     <offset>{cksum_off}</offset>\n\
                     <size>20</size>\n\
                   </checksum>\n\
                 {sig_xml}\
                   <file id=\"1\">\n\
                     <name>Distribution</name>\n\
                     <type>file</type>\n\
                     <data>\n\
                       <offset>{dist_off}</offset>\n\
                       <size>{dist_len}</size>\n\
                       <length>{dist_len}</length>\n\
                       <encoding style=\"application/octet-stream\"/>\n\
                       <extracted-checksum style=\"sha1\">{dist_sha}</extracted-checksum>\n\
                       <archived-checksum style=\"sha1\">{dist_sha}</archived-checksum>\n\
                     </data>\n\
                   </file>\n\
                   <file id=\"2\">\n\
                     <name>{comp_dir_name}</name>\n\
                     <type>directory</type>\n\
                     <file id=\"3\">\n\
                       <name>PackageInfo</name>\n\
                       <type>file</type>\n\
                       <data>\n\
                         <offset>{info_off}</offset>\n\
                         <size>{info_len}</size>\n\
                         <length>{info_len}</length>\n\
                         <encoding style=\"application/octet-stream\"/>\n\
                         <extracted-checksum style=\"sha1\">{info_sha}</extracted-checksum>\n\
                         <archived-checksum style=\"sha1\">{info_sha}</archived-checksum>\n\
                       </data>\n\
                     </file>\n\
                     <file id=\"4\">\n\
                       <name>Bom</name>\n\
                       <type>file</type>\n\
                       <data>\n\
                         <offset>{bom_off}</offset>\n\
                         <size>{bom_len}</size>\n\
                         <length>{bom_len}</length>\n\
                         <encoding style=\"application/octet-stream\"/>\n\
                         <extracted-checksum style=\"sha1\">{bom_sha}</extracted-checksum>\n\
                         <archived-checksum style=\"sha1\">{bom_sha}</archived-checksum>\n\
                       </data>\n\
                     </file>\n\
                     <file id=\"5\">\n\
                       <name>Payload</name>\n\
                       <type>file</type>\n\
                       <data>\n\
                         <offset>{pay_off}</offset>\n\
                         <size>{pay_len}</size>\n\
                         <length>{pay_len}</length>\n\
                         <encoding style=\"application/octet-stream\"/>\n\
                         <extracted-checksum style=\"sha1\">{pay_sha}</extracted-checksum>\n\
                         <archived-checksum style=\"sha1\">{pay_sha}</archived-checksum>\n\
                       </data>\n\
                     </file>\n\
                   </file>\n\
                 </toc>\n\
                 </xar>\n",
                dist_len = dist_xml.len(),
                info_len = pkg_info_xml.len(),
                bom_len = bom_bytes.len(),
                pay_len = payload_gz.len(),
            );

            let toc_raw = toc_xml.as_bytes();
            let toc_comp = zlib_compress(toc_raw);
            let toc_sha1 = sha1(&toc_comp);
            heap[0..20].copy_from_slice(&toc_sha1);

            let signed = if let Some((cert_p, key_p, chain_opt, _)) = &resolved_id {
                let der = sign_xar_toc_cms_files(&toc_sha1, cert_p, key_p, chain_opt.as_deref())?;
                if der.len() != sig_len_est {
                    sig_len_est = der.len();
                    continue;
                }
                heap[sig_off..sig_off + der.len()].copy_from_slice(&der);
                true
            } else {
                false
            };

            let mut out = Vec::with_capacity(28 + toc_comp.len() + heap.len());
            out.extend_from_slice(b"xar!");
            out.extend_from_slice(&28u16.to_be_bytes());
            out.extend_from_slice(&1u16.to_be_bytes());
            out.extend_from_slice(&(toc_comp.len() as u64).to_be_bytes());
            out.extend_from_slice(&(toc_raw.len() as u64).to_be_bytes());
            out.extend_from_slice(&1u32.to_be_bytes());
            out.extend_from_slice(&toc_comp);
            out.extend_from_slice(&heap);
            return Ok((out, signed));
        }
        Err("XAR CMS signature length did not converge".into())
    })();

    if let Some((_, _, _, Some(tmp_dir))) = resolved_id {
        let _ = fs::remove_dir_all(tmp_dir);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_valid_xar_flat_pkg() {
        let dir = std::env::temp_dir().join(format!("obuntu_pkg_unit_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let app = dir.join("StoreDemo.app");
        fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        fs::write(app.join("Contents/Info.plist"), "<plist></plist>").unwrap();
        fs::write(app.join("Contents/MacOS/StoreDemo"), b"macho").unwrap();

        let pkg_out = dir.join("StoreDemo.pkg");
        let rep = create_pkg_from_app(
            &app,
            &pkg_out,
            &PkgOptions::new("StoreDemo", "org.obuntu.storedemo", "1.0.0"),
        )
        .unwrap();
        let bytes = fs::read(&pkg_out).unwrap();
        assert_eq!(&bytes[0..4], b"xar!");
        assert!(rep.payload_files >= 4);
        let _ = fs::remove_dir_all(&dir);
    }
}
