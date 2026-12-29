//! Pure-Rust Apple Mach-O Code Signer (`LC_CODE_SIGNATURE`, SHA-256 `CS_CodeDirectory` v0x20400).
//!
//! Supports BOTH:
//! - **Ad-hoc signing** (`CS_ADHOC`, zero keys required — valid on `obuntu-mac-aot` and local Apple Silicon macOS)
//! - **Apple Store / Developer ID CMS signing** (`CSSLOT_SIGNATURESLOT` PKCS#7/CMS `SignedData` using
//!   your Apple-issued `Apple Distribution` or `Developer ID Application` cert/key PEM + WWDR chain,
//!   `teamOffset`, `CS_RUNTIME` Hardened Runtime, `CodeResources` v2 seal in slot `-3`, XML entitlements
//!   in slot `-5`, and ASN.1 DER entitlements in slot `-7` — zero Mac hardware required!).

use crate::deflate::{base64_encode, sha1};
use crate::lipo::{self, FAT_MAGIC, FAT_MAGIC_64, MH_MAGIC_64, MacArch};
use crate::sha256::{hex_lower, sha256, sha256_pages};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static CS_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

pub const LC_SEGMENT_64: u32 = 0x19;
pub const LC_CODE_SIGNATURE: u32 = 0x1d;
pub const MH_EXECUTE: u32 = 0x2;

pub const CSMAGIC_EMBEDDED_SIGNATURE: u32 = 0xfade_0cc0;
pub const CSMAGIC_CODEDIRECTORY: u32 = 0xfade_0c02;
pub const CSMAGIC_REQUIREMENTS: u32 = 0xfade_0c01;
pub const CSMAGIC_REQUIREMENT: u32 = 0xfade_0c00;
pub const CSMAGIC_EMBEDDED_ENTITLEMENTS: u32 = 0xfade_7171;
pub const CSMAGIC_EMBEDDED_ENTITLEMENTS_DER: u32 = 0xfade_7172;
pub const CSMAGIC_BLOBWRAPPER: u32 = 0xfade_0b01;

pub const CSSLOT_CODEDIRECTORY: u32 = 0;
pub const CSSLOT_INFOSLOT: u32 = 1;
pub const CSSLOT_REQUIREMENTS: u32 = 2;
pub const CSSLOT_RESOURCEDIR: u32 = 3;
pub const CSSLOT_ENTITLEMENTS: u32 = 5;
pub const CSSLOT_ENTITLEMENTS_DER: u32 = 7;
pub const CSSLOT_SIGNATURESLOT: u32 = 0x0001_0000;
pub const CSSLOT_TICKET: u32 = 0x0001_0001;

pub const CS_SUPPORTSEXECSEG: u32 = 0x0002_0400;
pub const CS_SUPPORTSRUNTIME: u32 = 0x0002_0500;
pub const CS_ADHOC: u32 = 0x0000_0002;
pub const CS_RUNTIME: u32 = 0x0001_0000;
pub const CS_HASHTYPE_SHA256: u8 = 2;
pub const CS_HASH_SIZE_SHA256: u8 = 32;
pub const CS_PAGE_SHIFT: u8 = 12; // 4096-byte code signing pages
pub const CS_PAGE_SIZE: usize = 1usize << CS_PAGE_SHIFT;
pub const CS_EXECSEG_MAIN_BINARY: u64 = 0x1;

const CODEDIRECTORY_V20500_HEADER_LEN: usize = 96;

/// Optional Apple Developer / App Store CMS signing credentials (PEM or PKCS#12 `.p12`).
#[derive(Debug, Clone)]
pub struct CmsSigningIdentity {
    /// Path to signer certificate PEM (`Apple Distribution` or `Developer ID Application`),
    /// OR path to a `.p12` / `.pfx` PKCS#12 bundle when `p12_password` is used.
    pub cert_pem: PathBuf,
    /// Path to matching private key PEM (unused if `cert_pem` is a `.p12` bundle).
    pub key_pem: PathBuf,
    /// Optional intermediate chain PEM (e.g. Apple WWDR G3/G4 / Developer ID CA).
    pub chain_pem: Option<PathBuf>,
    /// Optional PKCS#12 password when `cert_pem` points to a `.p12`/`.pfx` file.
    pub p12_password: Option<String>,
    /// 10-character Apple Team ID written into `CS_CodeDirectory.teamOffset`.
    pub team_id: Option<String>,
    /// Optional RFC 3161 timestamp authority URL (e.g. `http://timestamp.apple.com/ts01`).
    pub timestamp_url: Option<String>,
}

/// Options for Mach-O code signing (ad-hoc or Apple CMS certificate-backed).
#[derive(Debug, Clone)]
pub struct AdHocSignOptions<'a> {
    /// Code signing identifier (typically `CFBundleIdentifier` or executable basename).
    pub identifier: &'a str,
    /// Optional raw `Info.plist` bytes to bind into special slot `-1` (`CSSLOT_INFOSLOT`).
    pub info_plist: Option<&'a [u8]>,
    /// Optional raw `Contents/_CodeSignature/CodeResources` bytes to bind into special slot `-3`.
    pub code_resources: Option<&'a [u8]>,
    /// Optional raw XML entitlements plist bytes (bound into XML slot `-5` AND DER slot `-7`).
    pub entitlements: Option<&'a [u8]>,
    /// Set `CS_RUNTIME` (`0x10000`) Hardened Runtime flag (required for Apple Notarization).
    pub hardened_runtime: bool,
    /// Optional Apple Developer / App Store CMS signing identity. When `None`, signs ad-hoc (`CS_ADHOC`).
    pub cms_identity: Option<&'a CmsSigningIdentity>,
}

impl<'a> AdHocSignOptions<'a> {
    pub fn adhoc(identifier: &'a str) -> Self {
        Self {
            identifier,
            info_plist: None,
            code_resources: None,
            entitlements: None,
            hardened_runtime: false,
            cms_identity: None,
        }
    }
}

/// Summary returned after signing or verifying a single Mach-O slice.
#[derive(Debug, Clone)]
pub struct SliceSignatureInfo {
    pub arch: String,
    pub identifier: String,
    pub team_id: Option<String>,
    pub cdhash_hex: String,
    pub code_limit: u64,
    pub code_slots: u32,
    pub special_slots: u32,
    pub signature_offset: u32,
    pub signature_size: u32,
    pub flags: u32,
    pub version: u32,
    pub has_cms_signature: bool,
    pub has_entitlements_xml: bool,
    pub has_entitlements_der: bool,
}

#[inline]
fn align_up_usize(v: usize, align: usize) -> usize {
    let rem = v % align;
    if rem == 0 {
        v
    } else {
        v + (align - rem)
    }
}

#[inline]
fn align_up_u64(v: u64, align: u64) -> u64 {
    let rem = v % align;
    if rem == 0 {
        v
    } else {
        v + (align - rem)
    }
}

fn read_u32_le(data: &[u8], off: usize) -> Result<u32, String> {
    let b = data
        .get(off..off + 4)
        .ok_or_else(|| format!("truncated Mach-O u32 at {off}"))?;
    Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn read_u64_le(data: &[u8], off: usize) -> Result<u64, String> {
    let b = data
        .get(off..off + 8)
        .ok_or_else(|| format!("truncated Mach-O u64 at {off}"))?;
    Ok(u64::from_le_bytes([
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
    ]))
}

fn read_u32_be(data: &[u8], off: usize) -> Result<u32, String> {
    let b = data
        .get(off..off + 4)
        .ok_or_else(|| format!("truncated CS u32 at {off}"))?;
    Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

fn read_u64_be(data: &[u8], off: usize) -> Result<u64, String> {
    let b = data
        .get(off..off + 8)
        .ok_or_else(|| format!("truncated CS u64 at {off}"))?;
    Ok(u64::from_be_bytes([
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
    ]))
}

fn write_u32_le(buf: &mut [u8], off: usize, v: u32) {
    buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

fn write_u64_le(buf: &mut [u8], off: usize, v: u64) {
    buf[off..off + 8].copy_from_slice(&v.to_le_bytes());
}

fn seg_name(lc: &[u8]) -> &str {
    let raw = &lc[8..24];
    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    std::str::from_utf8(&raw[..end]).unwrap_or("")
}

/// Generate Mac App Store–compliant App Sandbox XML entitlements.
pub fn default_app_store_entitlements(
    allow_network_client: bool,
    allow_user_selected_files: bool,
) -> String {
    let mut keys = String::new();
    keys.push_str("\t<key>com.apple.security.app-sandbox</key>\n\t<true/>\n");
    if allow_network_client {
        keys.push_str("\t<key>com.apple.security.network.client</key>\n\t<true/>\n");
    }
    if allow_user_selected_files {
        keys.push_str("\t<key>com.apple.security.files.user-selected.read-write</key>\n\t<true/>\n");
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n\
         <dict>\n\
         {keys}\
         </dict>\n\
         </plist>\n"
    )
}

/// Generate Apple Code Signing Seal v2 `Contents/_CodeSignature/CodeResources` XML plist
/// hashing every resource under `Contents/Resources/` with both SHA-1 and SHA-256.
pub fn generate_code_resources_v2(app_dir: &Path) -> Result<Vec<u8>, String> {
    let contents = app_dir.join("Contents");
    let res_dir = contents.join("Resources");
    let fw_dir = contents.join("Frameworks");
    let mut rel_files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    if res_dir.is_dir() {
        collect_resource_files(&res_dir, "Resources", &mut rel_files)?;
    }
    if fw_dir.is_dir() {
        collect_resource_files(&fw_dir, "Frameworks", &mut rel_files)?;
    }

    let mut files1 = String::new();
    let mut files2 = String::new();
    for (rel, data) in &rel_files {
        let s1 = base64_encode(&sha1(data), None);
        let s256 = base64_encode(&sha256(data), None);
        files1.push_str(&format!(
            "\t\t<key>{rel}</key>\n\t\t<data>{s1}</data>\n"
        ));
        files2.push_str(&format!(
            "\t\t<key>{rel}</key>\n\t\t<dict>\n\t\t\t<key>hash</key>\n\t\t\t<data>{s1}</data>\n\t\t\t<key>hash2</key>\n\t\t\t<data>{s256}</data>\n\t\t</dict>\n"
        ));
    }

    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n\
         <dict>\n\
         \t<key>files</key>\n\
         \t<dict>\n\
         {files1}\
         \t</dict>\n\
         \t<key>files2</key>\n\
         \t<dict>\n\
         {files2}\
         \t</dict>\n\
         \t<key>rules</key>\n\
         \t<dict>\n\
         \t\t<key>^Resources/</key>\n\
         \t\t<true/>\n\
         \t\t<key>^Resources/.*\\.lproj/</key>\n\
         \t\t<dict>\n\
         \t\t\t<key>optional</key>\n\
         \t\t\t<true/>\n\
         \t\t\t<key>weight</key>\n\
         \t\t\t<real>1000</real>\n\
         \t\t</dict>\n\
         \t</dict>\n\
         \t<key>rules2</key>\n\
         \t<dict>\n\
         \t\t<key>^.*</key>\n\
         \t\t<true/>\n\
         \t\t<key>^Info\\.plist$</key>\n\
         \t\t<dict>\n\
         \t\t\t<key>omit</key>\n\
         \t\t\t<true/>\n\
         \t\t\t<key>weight</key>\n\
         \t\t\t<real>20</real>\n\
         \t\t</dict>\n\
         \t\t<key>^PkgInfo$</key>\n\
         \t\t<dict>\n\
         \t\t\t<key>omit</key>\n\
         \t\t\t<true/>\n\
         \t\t\t<key>weight</key>\n\
         \t\t\t<real>20</real>\n\
         \t\t</dict>\n\
         \t\t<key>^_CodeSignature/</key>\n\
         \t\t<dict>\n\
         \t\t\t<key>omit</key>\n\
         \t\t\t<true/>\n\
         \t\t\t<key>weight</key>\n\
         \t\t\t<real>10000</real>\n\
         \t\t</dict>\n\
         \t</dict>\n\
         </dict>\n\
         </plist>\n"
    );

    let cs_dir = contents.join("_CodeSignature");
    fs::create_dir_all(&cs_dir)
        .map_err(|e| format!("failed to create _CodeSignature dir: {e}"))?;
    let bytes = xml.into_bytes();
    fs::write(cs_dir.join("CodeResources"), &bytes)
        .map_err(|e| format!("failed to write CodeResources: {e}"))?;
    Ok(bytes)
}

fn collect_resource_files(
    dir: &Path,
    prefix: &str,
    out: &mut BTreeMap<String, Vec<u8>>,
) -> Result<(), String> {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .map_err(|e| format!("failed to read {}: {e}", dir.display()))?
        .flatten()
        .map(|e| e.path())
        .collect();
    entries.sort();
    for p in entries {
        let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if name.is_empty() {
            continue;
        }
        let rel = format!("{prefix}/{name}");
        if p.is_dir() {
            collect_resource_files(&p, &rel, out)?;
        } else if p.is_file() {
            let data = fs::read(&p).map_err(|e| format!("failed to read {}: {e}", p.display()))?;
            out.insert(rel, data);
        }
    }
    Ok(())
}

/// Pure-Rust ASN.1 DER encoder for Apple `CSSLOT_ENTITLEMENTS_DER` (`0xfade7172`),
/// matching macOS 12+ / Apple Silicon `CoreEntitlements` / `libDER` entitlements encoding.
/// Supports `<true/>`, `<false/>`, `<string>`, `<integer>`, and `<array><string>...</string></array>`,
/// with canonical X.690 DER `SET` ordering.
pub fn encode_entitlements_der(xml: &[u8]) -> Vec<u8> {
    let text = String::from_utf8_lossy(xml);
    let mut pairs: BTreeMap<String, EntVal> = BTreeMap::new();

    let mut rest = text.as_ref();
    while let Some(ks) = rest.find("<key>") {
        let after_k = &rest[ks + 5..];
        let Some(ke) = after_k.find("</key>") else { break };
        let key = after_k[..ke].trim().to_string();
        rest = &after_k[ke + 6..];
        let trimmed = rest.trim_start();
        if trimmed.starts_with("<true/>") {
            pairs.insert(key, EntVal::Bool(true));
        } else if trimmed.starts_with("<false/>") {
            pairs.insert(key, EntVal::Bool(false));
        } else if let Some(s_after) = trimmed.strip_prefix("<string>") {
            if let Some(se) = s_after.find("</string>") {
                pairs.insert(key, EntVal::Str(s_after[..se].to_string()));
                rest = &s_after[se + 9..];
            }
        } else if let Some(i_after) = trimmed.strip_prefix("<integer>") {
            if let Some(ie) = i_after.find("</integer>") {
                if let Ok(v) = i_after[..ie].trim().parse::<i64>() {
                    pairs.insert(key, EntVal::Int(v));
                }
                rest = &i_after[ie + 10..];
            }
        } else if let Some(a_after) = trimmed.strip_prefix("<array>") {
            if let Some(ae) = a_after.find("</array>") {
                let mut items = Vec::new();
                let mut ar = &a_after[..ae];
                while let Some(ss) = ar.find("<string>") {
                    let sa = &ar[ss + 8..];
                    let Some(se) = sa.find("</string>") else { break };
                    items.push(sa[..se].to_string());
                    ar = &sa[se + 9..];
                }
                pairs.insert(key, EntVal::StrArray(items));
                rest = &a_after[ae + 8..];
            }
        }
    }

    // Encode each (UTF8String, value) pair as a DER SEQUENCE, then sort canonically per X.690 DER SET
    let mut encoded_pairs: Vec<Vec<u8>> = Vec::with_capacity(pairs.len());
    for (k, v) in &pairs {
        let mut pair_body = Vec::new();
        der_push_tlv(&mut pair_body, 0x0c, k.as_bytes()); // UTF8String
        match v {
            EntVal::Bool(b) => der_push_tlv(&mut pair_body, 0x01, &[if *b { 0xff } else { 0x00 }]),
            EntVal::Str(s) => der_push_tlv(&mut pair_body, 0x0c, s.as_bytes()),
            EntVal::Int(n) => {
                let mut ib = der_encode_int(*n);
                der_push_tlv(&mut pair_body, 0x02, &ib);
                ib.clear();
            }
            EntVal::StrArray(items) => {
                let mut arr_body = Vec::new();
                for item in items {
                    der_push_tlv(&mut arr_body, 0x0c, item.as_bytes());
                }
                der_push_tlv(&mut pair_body, 0x30, &arr_body);
            }
        }
        let mut seq = Vec::new();
        der_push_tlv(&mut seq, 0x30, &pair_body);
        encoded_pairs.push(seq);
    }
    encoded_pairs.sort();

    let mut set_body = Vec::new();
    for seq in encoded_pairs {
        set_body.extend_from_slice(&seq);
    }

    let mut inner = Vec::new();
    der_push_tlv(&mut inner, 0x02, &[0x01]); // INTEGER version = 1
    der_push_tlv(&mut inner, 0x31, &set_body); // SET of pairs

    let mut payload = Vec::new();
    der_push_tlv(&mut payload, 0x70, &inner); // [APPLICATION 16] CONSTRUCTED

    let total_len = (8 + payload.len()) as u32;
    let mut blob = Vec::with_capacity(total_len as usize);
    blob.extend_from_slice(&CSMAGIC_EMBEDDED_ENTITLEMENTS_DER.to_be_bytes());
    blob.extend_from_slice(&total_len.to_be_bytes());
    blob.extend_from_slice(&payload);
    blob
}

enum EntVal {
    Bool(bool),
    Int(i64),
    Str(String),
    StrArray(Vec<String>),
}

fn der_encode_int(v: i64) -> Vec<u8> {
    let bytes = v.to_be_bytes();
    let mut start = 0usize;
    while start + 1 < 8 {
        if (bytes[start] == 0x00 && (bytes[start + 1] & 0x80) == 0)
            || (bytes[start] == 0xff && (bytes[start + 1] & 0x80) != 0)
        {
            start += 1;
        } else {
            break;
        }
    }
    bytes[start..].to_vec()
}

fn der_push_tlv(out: &mut Vec<u8>, tag: u8, body: &[u8]) {
    out.push(tag);
    let len = body.len();
    if len < 0x80 {
        out.push(len as u8);
    } else if len <= 0xff {
        out.push(0x81);
        out.push(len as u8);
    } else if len <= 0xffff {
        out.push(0x82);
        out.push((len >> 8) as u8);
        out.push((len & 0xff) as u8);
    } else {
        out.push(0x83);
        out.push((len >> 16) as u8);
        out.push(((len >> 8) & 0xff) as u8);
        out.push((len & 0xff) as u8);
    }
    out.extend_from_slice(body);
}

fn push_req_data(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    out.extend_from_slice(bytes);
    let padded = align_up_usize(bytes.len(), 4);
    for _ in bytes.len()..padded {
        out.push(0);
    }
}

/// Build a valid Apple `CSMAGIC_REQUIREMENTS` (`0xfade0c01`) SuperBlob containing a designated
/// requirement (`CSMAGIC_REQUIREMENT = 0xfade0c00`).
///
/// - Ad-hoc (`team_id == None`): `identifier "<id>"` (`opIdent`).
/// - Apple CMS (`team_id == Some(tid)`): `identifier "<id>" and anchor apple generic and
///   certificate leaf[subject.OU] = "<tid>"` (`opAnd`, `opIdent`, `opAppleGenericAnchor`, `opCertField`).
pub fn build_requirements_blob(identifier: &str, team_id: Option<&str>) -> Vec<u8> {
    let mut expr = Vec::with_capacity(128);
    if let Some(tid) = team_id.filter(|t| !t.is_empty()) {
        // opAnd(opIdent(id), opAnd(opAppleGenericAnchor, opCertField(0, "subject.OU", matchEqual, tid)))
        expr.extend_from_slice(&6u32.to_be_bytes()); // opAnd
        expr.extend_from_slice(&2u32.to_be_bytes()); // opIdent
        push_req_data(&mut expr, identifier.as_bytes());
        expr.extend_from_slice(&6u32.to_be_bytes()); // opAnd
        expr.extend_from_slice(&15u32.to_be_bytes()); // opAppleGenericAnchor
        expr.extend_from_slice(&11u32.to_be_bytes()); // opCertField
        expr.extend_from_slice(&0i32.to_be_bytes()); // leaf cert (slot 0)
        push_req_data(&mut expr, b"subject.OU");
        expr.extend_from_slice(&1u32.to_be_bytes()); // matchEqual
        push_req_data(&mut expr, tid.as_bytes());
    } else {
        expr.extend_from_slice(&2u32.to_be_bytes()); // opIdent
        push_req_data(&mut expr, identifier.as_bytes());
    }

    let req_len = 12 + expr.len(); // magic (4) + length (4) + kind=1 (4) + expr
    let mut req = Vec::with_capacity(req_len);
    req.extend_from_slice(&CSMAGIC_REQUIREMENT.to_be_bytes());
    req.extend_from_slice(&(req_len as u32).to_be_bytes());
    req.extend_from_slice(&1u32.to_be_bytes()); // kSecRequirementKindExpression
    req.extend_from_slice(&expr);

    // Wrap in CSMAGIC_REQUIREMENTS SuperBlob with 1 entry (kSecDesignatedRequirementType = 3)
    let sb_len = 12 + 8 + req.len();
    let mut sb = Vec::with_capacity(sb_len);
    sb.extend_from_slice(&CSMAGIC_REQUIREMENTS.to_be_bytes());
    sb.extend_from_slice(&(sb_len as u32).to_be_bytes());
    sb.extend_from_slice(&1u32.to_be_bytes());
    sb.extend_from_slice(&3u32.to_be_bytes()); // kSecDesignatedRequirementType
    sb.extend_from_slice(&20u32.to_be_bytes()); // offset
    sb.extend_from_slice(&req);
    sb
}

fn openssl_bin() -> PathBuf {
    crate::toolchain::find_openssl_bin()
}

/// Extract PEM cert, private key, and optional chain from a `.p12`/`.pfx` bundle into a race-free temp dir.
pub(crate) fn resolve_pem_files(
    id: &CmsSigningIdentity,
) -> Result<(PathBuf, PathBuf, Option<PathBuf>, Option<PathBuf>), String> {
    let ext = id
        .cert_pem
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ext != "p12" && ext != "pfx" {
        return Ok((id.cert_pem.clone(), id.key_pem.clone(), id.chain_pem.clone(), None));
    }

    let seq = CS_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = std::env::temp_dir().join(format!("obuntu_p12_{}_{seq}", std::process::id()));
    fs::create_dir_all(&tmp).map_err(|e| format!("failed to create p12 temp dir: {e}"))?;
    let cert_out = tmp.join("cert.pem");
    let key_out = tmp.join("key.pem");
    let chain_out = tmp.join("chain.pem");
    let pass = format!("pass:{}", id.p12_password.as_deref().unwrap_or(""));

    let run_p12 = |extra: &[&str], out_file: &Path| -> Result<(), String> {
        let out = Command::new(openssl_bin())
            .arg("pkcs12")
            .arg("-in")
            .arg(&id.cert_pem)
            .arg("-passin")
            .arg(&pass)
            .args(extra)
            .arg("-out")
            .arg(out_file)
            .output()
            .map_err(|e| format!("openssl pkcs12 failed: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "openssl pkcs12 extraction failed: {}",
                String::from_utf8_lossy(&out.stderr)
            ));
        }
        Ok(())
    };

    run_p12(&["-clcerts", "-nokeys"], &cert_out)?;
    run_p12(&["-nocerts", "-nodes"], &key_out)?;
    let _ = run_p12(&["-cacerts", "-nokeys"], &chain_out);
    let chain_opt = if fs::metadata(&chain_out).map(|m| m.len() > 0).unwrap_or(false) {
        Some(chain_out)
    } else {
        id.chain_pem.clone()
    };
    Ok((cert_out, key_out, chain_opt, Some(tmp)))
}

/// Request an RFC 3161 Time-Stamp Protocol (TSP) response (`TimeStampResp`) for `data` from `tsa_url`.
pub fn fetch_rfc3161_timestamp(data: &[u8], tsa_url: &str) -> Result<Vec<u8>, String> {
    let seq = CS_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = std::env::temp_dir().join(format!("obuntu_tsa_{}_{seq}", std::process::id()));
    fs::create_dir_all(&tmp).map_err(|e| format!("failed to create TSA temp dir: {e}"))?;
    let in_path = tmp.join("payload.bin");
    let req_path = tmp.join("req.tsq");
    let resp_path = tmp.join("resp.tsr");
    fs::write(&in_path, data).map_err(|e| e.to_string())?;

    let st = Command::new(openssl_bin())
        .args(["ts", "-query", "-data"])
        .arg(&in_path)
        .args(["-sha256", "-cert", "-out"])
        .arg(&req_path)
        .status()
        .map_err(|e| format!("openssl ts -query failed: {e}"))?;
    if !st.success() {
        let _ = fs::remove_dir_all(&tmp);
        return Err("openssl ts -query exited with non-zero status".into());
    }

    let curl_bin = if cfg!(windows) { "curl.exe" } else { "curl" };
    let st2 = Command::new(curl_bin)
        .args([
            "-sS",
            "--fail",
            "-H",
            "Content-Type: application/timestamp-query",
            "--data-binary",
        ])
        .arg(format!("@{}", req_path.display()))
        .arg(tsa_url)
        .arg("-o")
        .arg(&resp_path)
        .status()
        .map_err(|e| format!("curl RFC 3161 request failed: {e}"))?;
    let result = if st2.success() {
        fs::read(&resp_path).map_err(|e| format!("failed to read TSA response: {e}"))
    } else {
        Err(format!("TSA server {tsa_url} returned error"))
    };
    let _ = fs::remove_dir_all(&tmp);
    result
}

/// Minimal DER TLV reader: returns `(tag, value_start, value_end)`.
fn der_read_tlv(data: &[u8], off: usize) -> Result<(u8, usize, usize), String> {
    let &tag = data.get(off).ok_or("truncated DER tag")?;
    let &l0 = data.get(off + 1).ok_or("truncated DER len")?;
    let (len, val_start) = if l0 < 0x80 {
        (l0 as usize, off + 2)
    } else {
        let nbytes = (l0 & 0x7f) as usize;
        if nbytes == 0 || nbytes > 4 || off + 2 + nbytes > data.len() {
            return Err("unsupported or truncated DER length".into());
        }
        let mut v = 0usize;
        for i in 0..nbytes {
            v = (v << 8) | (data[off + 2 + i] as usize);
        }
        (v, off + 2 + nbytes)
    };
    let val_end = val_start + len;
    if val_end > data.len() {
        return Err("DER value exceeds buffer".into());
    }
    Ok((tag, val_start, val_end))
}

/// Unwrap the RFC 3161 `TimeStampToken` (`ContentInfo` SEQUENCE) from a `TimeStampResp`
/// (`SEQUENCE { status PKIStatusInfo, timeStampToken ContentInfo }`).
fn unwrap_rfc3161_token(tsr: &[u8]) -> Result<&[u8], String> {
    let (tag, s, e) = der_read_tlv(tsr, 0)?;
    if tag != 0x30 {
        return Err("TimeStampResp is not a DER SEQUENCE".into());
    }
    let (_, _, status_end) = der_read_tlv(tsr, s)?;
    if status_end >= e {
        return Err("TimeStampResp contains no timeStampToken".into());
    }
    let (tok_tag, _, tok_end) = der_read_tlv(tsr, status_end)?;
    if tok_tag != 0x30 {
        return Err("timeStampToken is not a DER ContentInfo SEQUENCE".into());
    }
    Ok(&tsr[status_end..tok_end])
}

/// Extract the `signature` (`OCTET STRING`) from the first `SignerInfo` inside a CMS `SignedData`
/// DER `ContentInfo`, and optionally embed an RFC 3161 `TimeStampToken` as `unsignedAttrs [1]`
/// (`OID 1.2.840.113549.1.9.16.2.14`) while re-encoding all enclosing DER lengths cleanly!
fn cms_extract_sig_and_embed_tsa(cms_der: &[u8], ts_token_opt: Option<&[u8]>) -> Result<(Vec<u8>, Vec<u8>), String> {
    // ContentInfo ::= SEQUENCE { contentType OID, [0] EXPLICIT SignedData }
    let (t0, ci_s, ci_e) = der_read_tlv(cms_der, 0)?;
    if t0 != 0x30 {
        return Err("CMS ContentInfo not a SEQUENCE".into());
    }
    let (_, _, oid_end) = der_read_tlv(cms_der, ci_s)?;
    let (ctag, c0_s, _) = der_read_tlv(cms_der, oid_end)?;
    if ctag != 0xa0 {
        return Err("CMS missing [0] SignedData".into());
    }
    // SignedData ::= SEQUENCE { version, digestAlgs, encapContentInfo, [0] certs?, [1] crls?, signerInfos SET }
    let (sd_tag, sd_s, sd_e) = der_read_tlv(cms_der, c0_s)?;
    if sd_tag != 0x30 {
        return Err("CMS SignedData not a SEQUENCE".into());
    }
    let mut pos = sd_s;
    let mut signer_infos_off = None;
    let mut signer_infos_end = 0usize;
    while pos < sd_e {
        let (tag, _, end) = der_read_tlv(cms_der, pos)?;
        if tag == 0x31 && end == sd_e {
            signer_infos_off = Some(pos);
            signer_infos_end = end;
        }
        pos = end;
    }
    let si_set_off = signer_infos_off.ok_or("CMS SignedData missing signerInfos SET")?;
    let (_, si_set_s, si_set_e) = der_read_tlv(cms_der, si_set_off)?;
    let (si_tag, si_s, si_e) = der_read_tlv(cms_der, si_set_s)?;
    if si_tag != 0x30 {
        return Err("CMS SignerInfo not a SEQUENCE".into());
    }
    // Walk SignerInfo fields to locate `signature OCTET STRING` (tag 0x04)
    let mut sp = si_s;
    let mut sig_val: Option<Vec<u8>> = None;
    while sp < si_e {
        let (tag, vs, ve) = der_read_tlv(cms_der, sp)?;
        if tag == 0x04 {
            sig_val = Some(cms_der[vs..ve].to_vec());
        }
        sp = ve;
    }
    let sig_bytes = sig_val.ok_or("CMS SignerInfo missing signature OCTET STRING")?;

    let Some(ts_token) = ts_token_opt else {
        return Ok((sig_bytes, cms_der.to_vec()));
    };

    // Build RFC 3161 unsigned attribute:
    //   [1] IMPLICIT { SEQUENCE { OID 1.2.840.113549.1.9.16.2.14, SET { ts_token } } }
    const OID_TIME_STAMP_TOKEN: &[u8] = &[
        0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x09, 0x10, 0x02, 0x0e,
    ];
    let mut attr_val_set = Vec::new();
    der_push_tlv(&mut attr_val_set, 0x31, ts_token);
    let mut attr_body = Vec::new();
    der_push_tlv(&mut attr_body, 0x06, OID_TIME_STAMP_TOKEN);
    attr_body.extend_from_slice(&attr_val_set);
    let mut attr_seq = Vec::new();
    der_push_tlv(&mut attr_seq, 0x30, &attr_body);
    let mut unsigned_attrs = Vec::new();
    der_push_tlv(&mut unsigned_attrs, 0xa1, &attr_seq);

    // Rebuild SignerInfo -> signerInfos SET -> SignedData -> [0] -> ContentInfo cleanly
    let mut new_si_body = Vec::with_capacity((si_e - si_s) + unsigned_attrs.len());
    new_si_body.extend_from_slice(&cms_der[si_s..si_e]);
    new_si_body.extend_from_slice(&unsigned_attrs);
    let mut new_si = Vec::new();
    der_push_tlv(&mut new_si, 0x30, &new_si_body);

    let mut new_si_set_body = Vec::new();
    new_si_set_body.extend_from_slice(&new_si);
    if si_e < si_set_e {
        new_si_set_body.extend_from_slice(&cms_der[si_e..si_set_e]);
    }
    let mut new_si_set = Vec::new();
    der_push_tlv(&mut new_si_set, 0x31, &new_si_set_body);

    let mut new_sd_body = Vec::new();
    new_sd_body.extend_from_slice(&cms_der[sd_s..si_set_off]);
    new_sd_body.extend_from_slice(&new_si_set);
    let _ = signer_infos_end;
    let mut new_sd = Vec::new();
    der_push_tlv(&mut new_sd, 0x30, &new_sd_body);

    let mut new_c0 = Vec::new();
    der_push_tlv(&mut new_c0, 0xa0, &new_sd);

    let mut new_ci_body = Vec::new();
    new_ci_body.extend_from_slice(&cms_der[ci_s..oid_end]);
    new_ci_body.extend_from_slice(&new_c0);
    let _ = ci_e;
    let mut new_ci = Vec::new();
    der_push_tlv(&mut new_ci, 0x30, &new_ci_body);

    Ok((sig_bytes, new_ci))
}

/// Produce a detached DER PKCS#7 / CMS signature over `cd_bytes` using the user's Apple certificate
/// & private key (PEM or `.p12`), embedding an RFC 3161 `TimeStampToken` in `SignerInfo.unsignedAttrs`
/// when `timestamp_url` is supplied!
fn sign_cms_detached(cd_bytes: &[u8], id: &CmsSigningIdentity) -> Result<Vec<u8>, String> {
    let (cert_path, key_path, chain_opt, cleanup_dir) = resolve_pem_files(id)?;

    let mut cmd = Command::new(openssl_bin());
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
    .arg(&cert_path)
    .arg("-inkey")
    .arg(&key_path);
    if let Some(ref chain) = chain_opt {
        cmd.arg("-certfile").arg(chain);
    }
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let res = (|| -> Result<Vec<u8>, String> {
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("failed to launch openssl for Apple CMS signing: {e}"))?;
        {
            use std::io::Write;
            let stdin = child.stdin.as_mut().ok_or("openssl stdin unavailable")?;
            stdin
                .write_all(cd_bytes)
                .map_err(|e| format!("failed to feed CodeDirectory to openssl: {e}"))?;
        }
        let out = child
            .wait_with_output()
            .map_err(|e| format!("openssl cms failed: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "openssl cms signing failed: {}",
                String::from_utf8_lossy(&out.stderr)
            ));
        }
        let mut der = out.stdout;
        if let Some(ref tsa) = id.timestamp_url {
            let (sig_bytes, _) = cms_extract_sig_and_embed_tsa(&der, None)?;
            let tsr = fetch_rfc3161_timestamp(&sig_bytes, tsa)?;
            let ts_token = unwrap_rfc3161_token(&tsr)?;
            let (_, stamped) = cms_extract_sig_and_embed_tsa(&der, Some(ts_token))?;
            der = stamped;
        }
        Ok(der)
    })();

    if let Some(dir) = cleanup_dir {
        let _ = fs::remove_dir_all(dir);
    }
    res
}

/// Sign a thin 64-bit Mach-O or a Universal Fat Mach-O binary in memory.
pub fn sign_macho_adhoc(
    data: &[u8],
    opts: &AdHocSignOptions<'_>,
) -> Result<(Vec<u8>, Vec<SliceSignatureInfo>), String> {
    if data.len() < 32 {
        return Err("binary too short for Mach-O signing".into());
    }
    let be_magic = read_u32_be(data, 0)?;
    if be_magic == FAT_MAGIC || be_magic == FAT_MAGIC_64 {
        let descs = lipo::inspect_slices(data)?;
        let results: Vec<Result<(Vec<u8>, SliceSignatureInfo), String>> =
            std::thread::scope(|scope| {
                let handles: Vec<_> = descs
                    .iter()
                    .map(|d| {
                        let start = d.offset as usize;
                        let end = start + d.size as usize;
                        let slice = &data[start..end];
                        scope.spawn(move || sign_thin_macho_adhoc(slice, opts))
                    })
                    .collect();
                handles.into_iter().map(|h| h.join().unwrap()).collect()
            });
        let mut signed_slices = Vec::with_capacity(descs.len());
        let mut infos = Vec::with_capacity(descs.len());
        for res in results {
            let (signed, info) = res?;
            signed_slices.push(signed);
            infos.push(info);
        }
        let refs: Vec<&[u8]> = signed_slices.iter().map(|s| s.as_slice()).collect();
        let fat = lipo::create_universal(&refs)?;
        return Ok((fat, infos));
    }

    let (signed, info) = sign_thin_macho_adhoc(data, opts)?;
    Ok((signed, vec![info]))
}

/// Sign a single thin 64-bit Mach-O binary with an embedded SHA-256 `LC_CODE_SIGNATURE`.
pub fn sign_thin_macho_adhoc(
    data: &[u8],
    opts: &AdHocSignOptions<'_>,
) -> Result<(Vec<u8>, SliceSignatureInfo), String> {
    if data.len() < 32 {
        return Err("thin Mach-O too short".into());
    }
    let magic = read_u32_le(data, 0)?;
    if magic != MH_MAGIC_64 {
        return Err(format!("expected 64-bit Mach-O (0xfeedfacf), got {magic:#010x}"));
    }
    let cputype = read_u32_le(data, 4)?;
    let filetype = read_u32_le(data, 12)?;
    let ncmds = read_u32_le(data, 16)?;
    let sizeofcmds = read_u32_le(data, 20)? as usize;

    let arch_page_size = MacArch::from_cpu_type(cputype)
        .map(|a| a.page_size())
        .unwrap_or(16384);
    let arch_name = MacArch::from_cpu_type(cputype)
        .map(|a| a.as_str().to_string())
        .unwrap_or_else(|| format!("cpu_{cputype:#x}"));

    let mut pos = 32usize;
    let mut text_fileoff = 0u64;
    let mut text_filesize = 0u64;
    let mut first_sect_offset = usize::MAX;
    let mut linkedit_lc_off: Option<usize> = None;
    let mut linkedit_fileoff = 0u64;
    let mut linkedit_filesize = 0u64;
    let mut linkedit_vmsize = 0u64;
    let mut existing_cs_lc_off: Option<usize> = None;
    let mut existing_cs_dataoff: Option<u32> = None;

    for _ in 0..ncmds {
        if pos + 8 > data.len() {
            return Err("truncated Mach-O load command table".into());
        }
        let cmd = read_u32_le(data, pos)?;
        let cmdsize = read_u32_le(data, pos + 4)? as usize;
        if cmdsize < 8 || pos + cmdsize > data.len() {
            return Err(format!("corrupt load command {cmd:#x} size {cmdsize}"));
        }
        match cmd {
            LC_SEGMENT_64 if cmdsize >= 72 => {
                let lc = &data[pos..pos + cmdsize];
                let name = seg_name(lc);
                let vmsize = read_u64_le(lc, 32)?;
                let fileoff = read_u64_le(lc, 40)?;
                let filesize = read_u64_le(lc, 48)?;
                let nsects = read_u32_le(lc, 64)? as usize;
                for s in 0..nsects {
                    let so = 72 + s * 80;
                    if so + 80 <= cmdsize {
                        let sect_off = read_u32_le(lc, so + 48)? as usize;
                        if sect_off > 0 && sect_off < first_sect_offset {
                            first_sect_offset = sect_off;
                        }
                    }
                }
                if name == "__TEXT" {
                    text_fileoff = fileoff;
                    text_filesize = filesize;
                } else if name == "__LINKEDIT" {
                    linkedit_lc_off = Some(pos);
                    linkedit_fileoff = fileoff;
                    linkedit_filesize = filesize;
                    linkedit_vmsize = vmsize;
                }
            }
            LC_CODE_SIGNATURE if cmdsize == 16 => {
                existing_cs_lc_off = Some(pos);
                existing_cs_dataoff = Some(read_u32_le(data, pos + 8)?);
            }
            _ => {}
        }
        pos += cmdsize;
    }

    let linkedit_off =
        linkedit_lc_off.ok_or_else(|| "Mach-O image has no __LINKEDIT segment".to_string())?;

    let base_end = if let Some(old_cs_off) = existing_cs_dataoff {
        let old = old_cs_off as usize;
        if old >= linkedit_fileoff as usize && old <= data.len() {
            old
        } else {
            (linkedit_fileoff + linkedit_filesize) as usize
        }
    } else {
        let le_end = (linkedit_fileoff + linkedit_filesize) as usize;
        le_end.min(data.len())
    };

    let mut buf = data[..base_end].to_vec();
    let code_limit = align_up_usize(buf.len(), 16);
    buf.resize(code_limit, 0);

    let cs_lc_off = if let Some(off) = existing_cs_lc_off {
        off
    } else {
        let insert_at = 32 + sizeofcmds;
        if insert_at + 16 > first_sect_offset {
            return Err(format!(
                "insufficient Mach-O header padding for LC_CODE_SIGNATURE (need {}, first section at {})",
                insert_at + 16,
                first_sect_offset
            ));
        }
        if insert_at + 16 > buf.len() {
            return Err("Mach-O buffer shorter than load commands".into());
        }
        write_u32_le(&mut buf, 16, ncmds + 1);
        write_u32_le(&mut buf, 20, (sizeofcmds + 16) as u32);
        write_u32_le(&mut buf, insert_at, LC_CODE_SIGNATURE);
        write_u32_le(&mut buf, insert_at + 4, 16);
        insert_at
    };

    // Always emit a valid designated Requirements blob (`0xfade0c01`, slot -2)
    let team_id_str = opts
        .cms_identity
        .and_then(|c| c.team_id.as_deref())
        .filter(|t| !t.is_empty());
    let requirements_blob = build_requirements_blob(opts.identifier, team_id_str);

    // Build optional XML entitlements + DER entitlements blobs
    let entitlements_xml_blob: Option<Vec<u8>> = opts.entitlements.map(|xml| {
        let len = (8 + xml.len()) as u32;
        let mut b = Vec::with_capacity(len as usize);
        b.extend_from_slice(&CSMAGIC_EMBEDDED_ENTITLEMENTS.to_be_bytes());
        b.extend_from_slice(&len.to_be_bytes());
        b.extend_from_slice(xml);
        b
    });
    let entitlements_der_blob: Option<Vec<u8>> = opts.entitlements.map(encode_entitlements_der);

    let n_special_slots: u32 = if entitlements_der_blob.is_some() {
        CSSLOT_ENTITLEMENTS_DER
    } else if entitlements_xml_blob.is_some() {
        CSSLOT_ENTITLEMENTS
    } else if opts.code_resources.is_some() {
        CSSLOT_RESOURCEDIR
    } else {
        CSSLOT_REQUIREMENTS
    };

    let n_code_slots = code_limit.div_ceil(CS_PAGE_SIZE) as u32;
    let ident_bytes = opts.identifier.as_bytes();

    let ident_offset = CODEDIRECTORY_V20500_HEADER_LEN;
    let (team_offset, special_slots_offset) = if let Some(tid) = team_id_str {
        let toff = ident_offset + ident_bytes.len() + 1;
        (toff, toff + tid.len() + 1)
    } else {
        (0usize, ident_offset + ident_bytes.len() + 1)
    };
    let hash_offset = special_slots_offset + (n_special_slots as usize) * (CS_HASH_SIZE_SHA256 as usize);
    let cd_len = hash_offset + (n_code_slots as usize) * (CS_HASH_SIZE_SHA256 as usize);

    let mut flags = if opts.cms_identity.is_some() {
        0u32
    } else {
        CS_ADHOC
    };
    if opts.hardened_runtime {
        flags |= CS_RUNTIME;
    }

    let cms_reserve_len: usize = if opts.cms_identity.is_some() { 16384 } else { 0 };
    let mut blob_count: u32 = 2; // CodeDirectory + Requirements
    if entitlements_xml_blob.is_some() {
        blob_count += 1;
    }
    if entitlements_der_blob.is_some() {
        blob_count += 1;
    }
    if opts.cms_identity.is_some() {
        blob_count += 1;
    }

    let sb_header_len = 12 + (blob_count as usize) * 8;
    let req_len = requirements_blob.len();
    let ent_xml_len = entitlements_xml_blob.as_ref().map(|b| b.len()).unwrap_or(0);
    let ent_der_len = entitlements_der_blob.as_ref().map(|b| b.len()).unwrap_or(0);
    let cms_wrapper_len = if cms_reserve_len > 0 { 8 + cms_reserve_len } else { 0 };
    let superblob_len = sb_header_len + cd_len + req_len + ent_xml_len + ent_der_len + cms_wrapper_len;
    let sig_size = align_up_usize(superblob_len, 16);

    // Finalize LC_CODE_SIGNATURE and __LINKEDIT BEFORE computing page hashes!
    write_u32_le(&mut buf, cs_lc_off + 8, code_limit as u32);
    write_u32_le(&mut buf, cs_lc_off + 12, sig_size as u32);

    let new_linkedit_filesize = (code_limit as u64 - linkedit_fileoff) + sig_size as u64;
    let new_linkedit_vmsize = align_up_u64(new_linkedit_filesize.max(linkedit_vmsize), arch_page_size);
    write_u64_le(&mut buf, linkedit_off + 32, new_linkedit_vmsize);
    write_u64_le(&mut buf, linkedit_off + 48, new_linkedit_filesize);

    // Assemble CS_CodeDirectory (v0x20500, 96-byte header, big-endian)
    let mut cd = Vec::with_capacity(cd_len);
    cd.extend_from_slice(&CSMAGIC_CODEDIRECTORY.to_be_bytes());
    cd.extend_from_slice(&(cd_len as u32).to_be_bytes());
    cd.extend_from_slice(&CS_SUPPORTSRUNTIME.to_be_bytes());
    cd.extend_from_slice(&flags.to_be_bytes());
    cd.extend_from_slice(&(hash_offset as u32).to_be_bytes());
    cd.extend_from_slice(&(ident_offset as u32).to_be_bytes());
    cd.extend_from_slice(&n_special_slots.to_be_bytes());
    cd.extend_from_slice(&n_code_slots.to_be_bytes());
    let (code_limit_32, code_limit_64) = if code_limit <= u32::MAX as usize {
        (code_limit as u32, 0u64)
    } else {
        (0u32, code_limit as u64)
    };
    cd.extend_from_slice(&code_limit_32.to_be_bytes());
    cd.push(CS_HASH_SIZE_SHA256);
    cd.push(CS_HASHTYPE_SHA256);
    cd.push(0); // platform
    cd.push(CS_PAGE_SHIFT);
    cd.extend_from_slice(&0u32.to_be_bytes()); // spare2
    cd.extend_from_slice(&0u32.to_be_bytes()); // scatterOffset
    cd.extend_from_slice(&(team_offset as u32).to_be_bytes()); // teamOffset
    cd.extend_from_slice(&0u32.to_be_bytes()); // spare3
    cd.extend_from_slice(&code_limit_64.to_be_bytes());
    cd.extend_from_slice(&text_fileoff.to_be_bytes());
    cd.extend_from_slice(&text_filesize.to_be_bytes());
    let exec_seg_flags = if filetype == MH_EXECUTE {
        CS_EXECSEG_MAIN_BINARY
    } else {
        0
    };
    cd.extend_from_slice(&exec_seg_flags.to_be_bytes());
    // v0x20500 fields: runtime version (14.0.0 = 0x000e_0000 when hardened) + preEncryptOffset (0)
    let runtime_ver: u32 = if opts.hardened_runtime { 0x000e_0000 } else { 0 };
    cd.extend_from_slice(&runtime_ver.to_be_bytes());
    cd.extend_from_slice(&0u32.to_be_bytes());
    debug_assert_eq!(cd.len(), CODEDIRECTORY_V20500_HEADER_LEN);

    cd.extend_from_slice(ident_bytes);
    cd.push(0);
    if let Some(tid) = team_id_str {
        cd.extend_from_slice(tid.as_bytes());
        cd.push(0);
    }

    // Special slots stored from -nSpecialSlots up to -1
    for slot in (1..=n_special_slots).rev() {
        let digest = match slot {
            CSSLOT_INFOSLOT => opts.info_plist.map(sha256).unwrap_or([0u8; 32]),
            CSSLOT_REQUIREMENTS => sha256(&requirements_blob),
            CSSLOT_RESOURCEDIR => opts.code_resources.map(sha256).unwrap_or([0u8; 32]),
            CSSLOT_ENTITLEMENTS => entitlements_xml_blob
                .as_deref()
                .map(sha256)
                .unwrap_or([0u8; 32]),
            CSSLOT_ENTITLEMENTS_DER => entitlements_der_blob
                .as_deref()
                .map(sha256)
                .unwrap_or([0u8; 32]),
            _ => [0u8; 32],
        };
        cd.extend_from_slice(&digest);
    }
    debug_assert_eq!(cd.len(), hash_offset);

    for digest in sha256_pages(&buf[..code_limit], CS_PAGE_SIZE) {
        cd.extend_from_slice(&digest);
    }
    debug_assert_eq!(cd.len(), cd_len);

    let cdhash = sha256(&cd);

    // Optional CMS / PKCS#7 detached signature over CodeDirectory
    let cms_blob: Option<Vec<u8>> = if let Some(cms_id) = opts.cms_identity {
        let der_sig = sign_cms_detached(&cd, cms_id)?;
        if der_sig.len() > cms_reserve_len {
            return Err(format!(
                "CMS signature ({} bytes) exceeds reserved slot ({cms_reserve_len} bytes)",
                der_sig.len()
            ));
        }
        let actual_len = (8 + der_sig.len()) as u32;
        let mut b = Vec::with_capacity(cms_wrapper_len);
        b.extend_from_slice(&CSMAGIC_BLOBWRAPPER.to_be_bytes());
        b.extend_from_slice(&actual_len.to_be_bytes());
        b.extend_from_slice(&der_sig);
        b.resize(cms_wrapper_len, 0);
        Some(b)
    } else {
        None
    };

    // Build CS_SuperBlob
    let mut sb = Vec::with_capacity(sig_size);
    sb.extend_from_slice(&CSMAGIC_EMBEDDED_SIGNATURE.to_be_bytes());
    sb.extend_from_slice(&(superblob_len as u32).to_be_bytes());
    sb.extend_from_slice(&blob_count.to_be_bytes());

    let mut cur_off = sb_header_len as u32;
    sb.extend_from_slice(&CSSLOT_CODEDIRECTORY.to_be_bytes());
    sb.extend_from_slice(&cur_off.to_be_bytes());
    cur_off += cd_len as u32;

    sb.extend_from_slice(&CSSLOT_REQUIREMENTS.to_be_bytes());
    sb.extend_from_slice(&cur_off.to_be_bytes());
    cur_off += req_len as u32;

    if entitlements_xml_blob.is_some() {
        sb.extend_from_slice(&CSSLOT_ENTITLEMENTS.to_be_bytes());
        sb.extend_from_slice(&cur_off.to_be_bytes());
        cur_off += ent_xml_len as u32;
    }
    if entitlements_der_blob.is_some() {
        sb.extend_from_slice(&CSSLOT_ENTITLEMENTS_DER.to_be_bytes());
        sb.extend_from_slice(&cur_off.to_be_bytes());
        cur_off += ent_der_len as u32;
    }
    if cms_blob.is_some() {
        sb.extend_from_slice(&CSSLOT_SIGNATURESLOT.to_be_bytes());
        sb.extend_from_slice(&cur_off.to_be_bytes());
    }

    sb.extend_from_slice(&cd);
    sb.extend_from_slice(&requirements_blob);
    if let Some(ref b) = entitlements_xml_blob {
        sb.extend_from_slice(b);
    }
    if let Some(ref b) = entitlements_der_blob {
        sb.extend_from_slice(b);
    }
    if let Some(ref b) = cms_blob {
        sb.extend_from_slice(b);
    }
    sb.resize(sig_size, 0);

    buf.extend_from_slice(&sb);

    Ok((
        buf,
        SliceSignatureInfo {
            arch: arch_name,
            identifier: opts.identifier.to_string(),
            team_id: team_id_str.map(|s| s.to_string()),
            cdhash_hex: hex_lower(&cdhash[..20]),
            code_limit: code_limit as u64,
            code_slots: n_code_slots,
            special_slots: n_special_slots,
            signature_offset: code_limit as u32,
            signature_size: sig_size as u32,
            flags,
            version: CS_SUPPORTSRUNTIME,
            has_cms_signature: cms_blob.is_some(),
            has_entitlements_xml: entitlements_xml_blob.is_some(),
            has_entitlements_der: entitlements_der_blob.is_some(),
        },
    ))
}

/// Cryptographically verify the embedded `LC_CODE_SIGNATURE` of a thin or Universal Fat Mach-O.
pub fn verify_macho_signature(data: &[u8]) -> Result<Vec<SliceSignatureInfo>, String> {
    if data.len() < 32 {
        return Err("binary too short".into());
    }
    let be_magic = read_u32_be(data, 0)?;
    if be_magic == FAT_MAGIC || be_magic == FAT_MAGIC_64 {
        let descs = lipo::inspect_slices(data)?;
        let mut out = Vec::with_capacity(descs.len());
        for d in &descs {
            let start = d.offset as usize;
            let end = start + d.size as usize;
            out.push(verify_thin_macho_signature(&data[start..end])?);
        }
        return Ok(out);
    }
    Ok(vec![verify_thin_macho_signature(data)?])
}

/// Cryptographically verify all SHA-256 page digests in a single thin 64-bit Mach-O's signature.
pub fn verify_thin_macho_signature(data: &[u8]) -> Result<SliceSignatureInfo, String> {
    let magic = read_u32_le(data, 0)?;
    if magic != MH_MAGIC_64 {
        return Err(format!("not a 64-bit Mach-O ({magic:#010x})"));
    }
    let cputype = read_u32_le(data, 4)?;
    let arch_name = MacArch::from_cpu_type(cputype)
        .map(|a| a.as_str().to_string())
        .unwrap_or_else(|| format!("cpu_{cputype:#x}"));
    let ncmds = read_u32_le(data, 16)?;

    let mut pos = 32usize;
    let mut cs_loc: Option<(u32, u32)> = None;
    for _ in 0..ncmds {
        let cmd = read_u32_le(data, pos)?;
        let cmdsize = read_u32_le(data, pos + 4)? as usize;
        if cmd == LC_CODE_SIGNATURE && cmdsize == 16 {
            cs_loc = Some((read_u32_le(data, pos + 8)?, read_u32_le(data, pos + 12)?));
        }
        pos += cmdsize;
    }

    let (sig_off, sig_size) =
        cs_loc.ok_or_else(|| format!("{arch_name} slice has no LC_CODE_SIGNATURE"))?;
    let sb = data
        .get(sig_off as usize..(sig_off as usize) + (sig_size as usize))
        .ok_or_else(|| format!("{arch_name} LC_CODE_SIGNATURE out of bounds"))?;
    if read_u32_be(sb, 0)? != CSMAGIC_EMBEDDED_SIGNATURE {
        return Err(format!("{arch_name} signature missing CS_SuperBlob magic"));
    }
    let count = read_u32_be(sb, 8)? as usize;
    let mut cd_off: Option<usize> = None;
    let mut req_off: Option<usize> = None;
    let mut ent_xml_off: Option<usize> = None;
    let mut ent_der_off: Option<usize> = None;
    let mut has_cms = false;
    for i in 0..count {
        let idx_off = 12 + i * 8;
        let slot_type = read_u32_be(sb, idx_off)?;
        let blob_off = read_u32_be(sb, idx_off + 4)? as usize;
        match slot_type {
            CSSLOT_CODEDIRECTORY => cd_off = Some(blob_off),
            CSSLOT_REQUIREMENTS => req_off = Some(blob_off),
            CSSLOT_ENTITLEMENTS => ent_xml_off = Some(blob_off),
            CSSLOT_ENTITLEMENTS_DER => ent_der_off = Some(blob_off),
            CSSLOT_SIGNATURESLOT => {
                if blob_off + 8 <= sb.len() {
                    let blen = read_u32_be(sb, blob_off + 4)? as usize;
                    if blen > 8 && blob_off + blen <= sb.len() {
                        let cms_payload = &sb[blob_off + 8..blob_off + blen];
                        if der_read_tlv(cms_payload, 0).is_ok_and(|(tag, _, _)| tag == 0x30) {
                            has_cms = true;
                        }
                    }
                }
            }
            _ => {}
        }
    }
    let has_ent_xml = ent_xml_off.is_some();
    let has_ent_der = ent_der_off.is_some();
    let cd_start = cd_off.ok_or_else(|| format!("{arch_name} SuperBlob missing CodeDirectory"))?;
    let cd_magic = read_u32_be(sb, cd_start)?;
    if cd_magic != CSMAGIC_CODEDIRECTORY {
        return Err(format!("{arch_name} invalid CodeDirectory magic {cd_magic:#x}"));
    }
    let cd_len = read_u32_be(sb, cd_start + 4)? as usize;
    let cd = sb
        .get(cd_start..cd_start + cd_len)
        .ok_or_else(|| format!("{arch_name} CodeDirectory truncated"))?;

    let version = read_u32_be(cd, 8)?;
    let flags = read_u32_be(cd, 12)?;
    let hash_offset = read_u32_be(cd, 16)? as usize;
    let ident_offset = read_u32_be(cd, 20)? as usize;
    let n_special = read_u32_be(cd, 24)?;
    let n_code = read_u32_be(cd, 28)?;
    let code_limit_32 = read_u32_be(cd, 32)? as u64;
    let hash_size = cd[36] as usize;
    let hash_type = cd[37];
    let page_shift = cd[39];
    if hash_type != CS_HASHTYPE_SHA256 || hash_size != 32 {
        return Err(format!(
            "{arch_name} unsupported hash type={hash_type} size={hash_size}"
        ));
    }

    // Cryptographically verify embedded special slot blobs (-2 Requirements, -5 XML Ent, -7 DER Ent)
    let check_special = |slot: u32, blob_start_opt: Option<usize>, label: &str| -> Result<(), String> {
        if let Some(bs) = blob_start_opt {
            if n_special >= slot && hash_offset >= (slot as usize) * 32 {
                let blen = read_u32_be(sb, bs + 4)? as usize;
                let blob = sb
                    .get(bs..bs + blen)
                    .ok_or_else(|| format!("{arch_name} {label} blob truncated"))?;
                let slot_off = hash_offset - (slot as usize) * 32;
                let expected = &cd[slot_off..slot_off + 32];
                if sha256(blob).as_slice() != expected {
                    return Err(format!(
                        "{arch_name} SHA-256 mismatch on special slot -{slot} ({label})"
                    ));
                }
            }
        }
        Ok(())
    };
    check_special(CSSLOT_REQUIREMENTS, req_off, "Requirements")?;
    check_special(CSSLOT_ENTITLEMENTS, ent_xml_off, "Entitlements XML")?;
    check_special(CSSLOT_ENTITLEMENTS_DER, ent_der_off, "Entitlements DER")?;
    let team_offset = if version >= 0x0002_0200 && cd.len() >= 52 {
        read_u32_be(cd, 48)? as usize
    } else {
        0
    };
    let team_id = if team_offset > 0 && team_offset < cd.len() {
        let s = &cd[team_offset..];
        let end = s.iter().position(|&b| b == 0).unwrap_or(s.len());
        Some(String::from_utf8_lossy(&s[..end]).into_owned())
    } else {
        None
    };

    let code_limit = if code_limit_32 == 0 && version >= 0x0002_0300 && cd.len() >= 64 {
        read_u64_be(cd, 56)?
    } else {
        code_limit_32
    };
    let page_size = 1usize << page_shift;
    let ident_slice = &cd[ident_offset..];
    let ident_end = ident_slice.iter().position(|&b| b == 0).unwrap_or(ident_slice.len());
    let identifier = String::from_utf8_lossy(&ident_slice[..ident_end]).into_owned();

    let actual_pages = sha256_pages(&data[..(code_limit as usize).min(data.len())], page_size);
    if actual_pages.len() < n_code as usize {
        return Err(format!("{arch_name} code_limit exceeds binary length"));
    }
    for (i, actual) in actual_pages.iter().take(n_code as usize).enumerate() {
        let expected = &cd[hash_offset + i * 32..hash_offset + (i + 1) * 32];
        if actual.as_slice() != expected {
            let start = i * page_size;
            let end = (start + page_size).min(code_limit as usize);
            return Err(format!(
                "{arch_name} SHA-256 mismatch on code page {i} ({start:#x}..{end:#x})"
            ));
        }
    }

    let cdhash = sha256(cd);
    Ok(SliceSignatureInfo {
        arch: arch_name,
        identifier,
        team_id,
        cdhash_hex: hex_lower(&cdhash[..20]),
        code_limit,
        code_slots: n_code,
        special_slots: n_special,
        signature_offset: sig_off,
        signature_size: sig_size,
        flags,
        version,
        has_cms_signature: has_cms,
        has_entitlements_xml: has_ent_xml,
        has_entitlements_der: has_ent_der,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_thin_macho(cputype: u32) -> Vec<u8> {
        let mut buf = vec![0u8; 8192];
        write_u32_le(&mut buf, 0, MH_MAGIC_64);
        write_u32_le(&mut buf, 4, cputype);
        write_u32_le(&mut buf, 8, 0);
        write_u32_le(&mut buf, 12, MH_EXECUTE);
        write_u32_le(&mut buf, 16, 2);
        write_u32_le(&mut buf, 20, 72 + 80 + 72);

        let mut pos = 32;
        write_u32_le(&mut buf, pos, LC_SEGMENT_64);
        write_u32_le(&mut buf, pos + 4, 72 + 80);
        buf[pos + 8..pos + 14].copy_from_slice(b"__TEXT");
        write_u64_le(&mut buf, pos + 24, 0x1_0000_0000);
        write_u64_le(&mut buf, pos + 32, 4096);
        write_u64_le(&mut buf, pos + 40, 0);
        write_u64_le(&mut buf, pos + 48, 4096);
        write_u32_le(&mut buf, pos + 64, 1);
        write_u32_le(&mut buf, pos + 72 + 48, 0x400);
        pos += 72 + 80;

        write_u32_le(&mut buf, pos, LC_SEGMENT_64);
        write_u32_le(&mut buf, pos + 4, 72);
        buf[pos + 8..pos + 18].copy_from_slice(b"__LINKEDIT");
        write_u64_le(&mut buf, pos + 24, 0x1_0000_1000);
        write_u64_le(&mut buf, pos + 32, 4096);
        write_u64_le(&mut buf, pos + 40, 4096);
        write_u64_le(&mut buf, pos + 48, 4096);
        buf
    }

    #[test]
    fn sign_and_verify_thin_universal_with_store_entitlements() {
        let arm = synthetic_thin_macho(lipo::CPU_TYPE_ARM64);
        let x64 = synthetic_thin_macho(lipo::CPU_TYPE_X86_64);
        let fat = lipo::create_universal(&[&arm, &x64]).unwrap();
        let ent = default_app_store_entitlements(true, true);

        let opts = AdHocSignOptions {
            identifier: "org.obuntu.test",
            info_plist: Some(b"<plist></plist>"),
            code_resources: Some(b"<plist><dict/></plist>"),
            entitlements: Some(ent.as_bytes()),
            hardened_runtime: true,
            cms_identity: None,
        };
        let (signed_fat, infos) = sign_macho_adhoc(&fat, &opts).unwrap();
        assert_eq!(infos.len(), 2);

        let verified = verify_macho_signature(&signed_fat).unwrap();
        assert_eq!(verified.len(), 2);
        for v in &verified {
            assert_eq!(v.identifier, "org.obuntu.test");
            assert_eq!(v.special_slots, CSSLOT_ENTITLEMENTS_DER);
            assert!(v.has_entitlements_xml);
            assert!(v.has_entitlements_der);
            assert_ne!(v.flags & CS_RUNTIME, 0);
        }

        // Re-signing must be idempotent
        let (resigned, _) = sign_macho_adhoc(&signed_fat, &opts).unwrap();
        verify_macho_signature(&resigned).unwrap();

        // Tampering with a code byte must fail cryptographic verification
        let mut tampered = signed_fat.clone();
        tampered[16384 + 0x410] ^= 0xff;
        assert!(verify_macho_signature(&tampered).is_err());

        // Rich DER entitlements (bool, int, string, array) + Apple Team-ID designated requirement
        let rich_ent = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>com.apple.security.app-sandbox</key><true/>
  <key>com.apple.security.network.server</key><false/>
  <key>com.apple.security.application-groups</key>
  <array><string>TEAM123456.org.obuntu.shared</string><string>TEAM123456.org.obuntu.ipc</string></array>
  <key>com.apple.application-identifier</key><string>TEAM123456.org.obuntu.test</string>
  <key>com.apple.developer.max-tasks</key><integer>42</integer>
</dict></plist>"#;
        let der_blob = encode_entitlements_der(rich_ent.as_bytes());
        assert_eq!(u32::from_be_bytes(der_blob[0..4].try_into().unwrap()), CSMAGIC_EMBEDDED_ENTITLEMENTS_DER);
        assert!(der_blob.windows(b"TEAM123456.org.obuntu.shared".len()).any(|w| w == b"TEAM123456.org.obuntu.shared"));

        let req_blob = build_requirements_blob("org.obuntu.test", Some("TEAM123456"));
        assert_eq!(u32::from_be_bytes(req_blob[0..4].try_into().unwrap()), CSMAGIC_REQUIREMENTS);
        assert!(req_blob.windows(b"subject.OU".len()).any(|w| w == b"subject.OU"));
        assert!(req_blob.windows(b"TEAM123456".len()).any(|w| w == b"TEAM123456"));

        // Verify RFC 3161 TimeStampToken DER embedding into synthetic CMS ContentInfo
        let mut si_body = Vec::new();
        der_push_tlv(&mut si_body, 0x02, &[1]); // version
        der_push_tlv(&mut si_body, 0x04, b"sig-value-bytes"); // signature
        let mut si = Vec::new();
        der_push_tlv(&mut si, 0x30, &si_body);
        let mut si_set = Vec::new();
        der_push_tlv(&mut si_set, 0x31, &si);
        let mut sd_body = Vec::new();
        der_push_tlv(&mut sd_body, 0x02, &[1]);
        sd_body.extend_from_slice(&si_set);
        let mut sd = Vec::new();
        der_push_tlv(&mut sd, 0x30, &sd_body);
        let mut c0 = Vec::new();
        der_push_tlv(&mut c0, 0xa0, &sd);
        let mut ci_body = Vec::new();
        der_push_tlv(&mut ci_body, 0x06, &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x07, 0x02]);
        ci_body.extend_from_slice(&c0);
        let mut cms = Vec::new();
        der_push_tlv(&mut cms, 0x30, &ci_body);

        let mut ts_token = Vec::new();
        der_push_tlv(&mut ts_token, 0x30, b"fake-tst-info");
        let (extracted_sig, stamped_cms) = cms_extract_sig_and_embed_tsa(&cms, Some(&ts_token)).unwrap();
        assert_eq!(extracted_sig, b"sig-value-bytes");
        assert!(stamped_cms.len() > cms.len());
        let (re_sig, _) = cms_extract_sig_and_embed_tsa(&stamped_cms, None).unwrap();
        assert_eq!(re_sig, b"sig-value-bytes");
        assert!(stamped_cms.windows(b"fake-tst-info".len()).any(|w| w == b"fake-tst-info"));
    }
}
