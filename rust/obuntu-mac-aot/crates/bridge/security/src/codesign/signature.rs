//! The code signature of a Mach-O file and its bundle: reading it and checking it.
//!
//! Checking covers the hash of every page of the executable, the hashes of `Info.plist`,
//! the requirements, the entitlements and the sealed resources, and the CMS signature over
//! the code directory, whose certificate chain must end at a trusted root (Apple's).
//! Ad-hoc signatures carry no certificates and are checked by their hashes alone.
//! Certificate validity dates are not compared with the signing time stamp.

use crate::algorithm::Hash;
use crate::certificate;
use crate::cf::parse_plist;
use crate::ossl::{self, Owned};
use crate::status;
use obuntu_macho::fat::{self, ArchPreference};
use obuntu_macho::PlistValue;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// SHA-256 of the Apple Root CA certificate.
pub const APPLE_ROOT: [u8; 32] = [
    0xb0, 0xb1, 0x73, 0x0e, 0xcb, 0xc7, 0xff, 0x45, 0x05, 0x14, 0x2c, 0x49, 0xf1, 0x29, 0x5e, 0x6e, //
    0xda, 0x6b, 0xca, 0xed, 0x7e, 0x2c, 0x68, 0xc5, 0xbe, 0x91, 0xb5, 0xa1, 0x10, 0x01, 0xf0, 0x24,
];

const LC_CODE_SIGNATURE: u32 = 0x1d;
const MAGIC_SUPERBLOB: u32 = 0xfade0cc0;
const MAGIC_DIRECTORY: u32 = 0xfade0c02;
const MAGIC_ENTITLEMENTS: u32 = 0xfade7171;
const MAGIC_CMS: u32 = 0xfade0b01;

const SLOT_DIRECTORY: u32 = 0;
const SLOT_INFO: u32 = 1;
const SLOT_REQUIREMENTS: u32 = 2;
const SLOT_RESOURCES: u32 = 3;
const SLOT_ENTITLEMENTS: u32 = 5;
const SLOT_DER_ENTITLEMENTS: u32 = 7;
const SLOT_ALTERNATE_DIRECTORIES: std::ops::Range<u32> = 0x1000..0x1006;
const SLOT_CMS: u32 = 0x10000;

pub const FLAG_ADHOC: u32 = 0x2;

/// `kSecCSCheckNestedCode`.
pub const CHECK_NESTED_CODE: u32 = 1 << 3;

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

fn be64(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(b.get(at..at.checked_add(8)?)?.try_into().ok()?))
}

/// The blob starting at `at`, cut to its stated length.
fn blob_at(b: &[u8], at: usize) -> Option<&[u8]> {
    let length = be32(b, at.checked_add(4)?)? as usize;
    (length >= 8).then(|| b.get(at..at.checked_add(length)?))?
}

/// Hash types of a code directory: SHA-1, SHA-256, truncated SHA-256, SHA-384.
fn digest(kind: u8, data: &[u8]) -> Option<Vec<u8>> {
    let (hash, length) = match kind {
        1 => (Hash::Sha1, 20),
        2 => (Hash::Sha256, 32),
        3 => (Hash::Sha256, 20),
        4 => (Hash::Sha384, 48),
        _ => return None,
    };
    let mut out = hash.digest(data);
    out.truncate(length);
    Some(out)
}

/// A parsed `CS_CodeDirectory`.
pub struct Directory<'a> {
    pub blob: &'a [u8],
    pub flags: u32,
    pub identifier: String,
    pub team: Option<String>,
    pub hash_type: u8,
    /// 0 means the whole code is one page.
    page_shift: u8,
    code_limit: u64,
    hash_size: usize,
    hash_offset: usize,
    special_slots: u32,
    code_slots: u32,
}

impl<'a> Directory<'a> {
    pub fn parse(blob: &'a [u8]) -> Option<Directory<'a>> {
        if be32(blob, 0)? != MAGIC_DIRECTORY {
            return None;
        }
        let version = be32(blob, 8)?;
        let text = |at: usize| {
            let tail = blob.get(at..)?;
            let end = tail.iter().position(|&b| b == 0)?;
            Some(String::from_utf8_lossy(&tail[..end]).into_owned())
        };
        let mut code_limit = be32(blob, 32)? as u64;
        if version >= 0x20300 {
            let wide = be64(blob, 56)?;
            if wide != 0 {
                code_limit = wide;
            }
        }
        let team_offset = if version >= 0x20200 { be32(blob, 48)? as usize } else { 0 };
        let directory = Directory {
            blob,
            flags: be32(blob, 12)?,
            identifier: text(be32(blob, 20)? as usize)?,
            team: if team_offset != 0 { Some(text(team_offset)?) } else { None },
            hash_type: *blob.get(37)?,
            page_shift: *blob.get(39)?,
            code_limit,
            hash_size: *blob.get(36)? as usize,
            hash_offset: be32(blob, 16)? as usize,
            special_slots: be32(blob, 24)?,
            code_slots: be32(blob, 28)?,
        };
        let expected = digest(directory.hash_type, &[])?.len();
        (directory.hash_size == expected && directory.page_shift < 32 && directory.special_slots <= 32).then_some(directory)
    }

    /// The first 20 bytes of the directory's hash.
    pub fn cdhash(&self) -> [u8; 20] {
        let mut out = [0; 20];
        if let Some(full) = digest(self.hash_type, self.blob) {
            out.copy_from_slice(&full[..20]);
        }
        out
    }

    /// The recorded hash of special slot `slot` (1 = Info.plist, ...), if it has one.
    pub fn special_hash(&self, slot: u32) -> Option<&'a [u8]> {
        if slot == 0 || slot > self.special_slots {
            return None;
        }
        let at = self.hash_offset.checked_sub(slot as usize * self.hash_size)?;
        self.blob.get(at..at + self.hash_size).filter(|h| h.iter().any(|&b| b != 0))
    }

    /// Whether every page of the code matches its recorded hash.
    fn pages_match(&self, code: &[u8]) -> bool {
        let Some(code) = usize::try_from(self.code_limit).ok().and_then(|n| code.get(..n)) else { return false };
        let page = if self.page_shift == 0 { code.len().max(1) } else { 1usize << self.page_shift };
        if code.len().div_ceil(page) != self.code_slots as usize {
            return false;
        }
        code.chunks(page).enumerate().all(|(i, chunk)| {
            let at = self.hash_offset + i * self.hash_size;
            self.blob.get(at..at + self.hash_size).is_some_and(|want| digest(self.hash_type, chunk).is_some_and(|d| d == want))
        })
    }
}

/// The parts of a signature superblob.
pub struct Signature<'a> {
    blobs: Vec<(u32, &'a [u8])>,
}

impl<'a> Signature<'a> {
    pub fn parse(data: &'a [u8]) -> Option<Signature<'a>> {
        if be32(data, 0)? != MAGIC_SUPERBLOB {
            return None;
        }
        let count = be32(data, 8)? as usize;
        if count > 64 {
            return None;
        }
        let blobs = (0..count)
            .map(|i| Some((be32(data, 12 + i * 8)?, blob_at(data, be32(data, 16 + i * 8)? as usize)?)))
            .collect::<Option<Vec<_>>>()?;
        Some(Signature { blobs })
    }

    pub fn blob(&self, slot: u32) -> Option<&'a [u8]> {
        self.blobs.iter().find(|(s, _)| *s == slot).map(|(_, b)| *b)
    }

    /// The code directory the CMS signature covers.
    pub fn directory(&self) -> Option<Directory<'a>> {
        Directory::parse(self.blob(SLOT_DIRECTORY)?)
    }

    pub fn alternates(&self) -> impl Iterator<Item = Directory<'a>> + '_ {
        self.blobs.iter().filter(|(s, _)| SLOT_ALTERNATE_DIRECTORIES.contains(s)).filter_map(|(_, b)| Directory::parse(b))
    }

    /// The entitlements property list.
    pub fn entitlements(&self) -> Option<&'a [u8]> {
        let blob = self.blob(SLOT_ENTITLEMENTS)?;
        (be32(blob, 0)? == MAGIC_ENTITLEMENTS).then(|| &blob[8..])
    }

    pub fn requirements(&self) -> Option<&'a [u8]> {
        self.blob(SLOT_REQUIREMENTS)
    }

    /// The DER of the CMS signature; empty for an ad-hoc signature.
    fn cms(&self) -> &'a [u8] {
        self.blob(SLOT_CMS).filter(|b| be32(b, 0) == Some(MAGIC_CMS)).map_or(&[], |b| &b[8..])
    }
}

/// The slice the engine would run, and its signature data.
pub fn split(file: &[u8]) -> Option<(&[u8], Option<&[u8]>)> {
    let slice = fat::select_slice(file, ArchPreference::Auto).ok()?;
    let code = file.get(slice.offset..slice.offset.checked_add(slice.size)?)?;
    let le = |at: usize| Some(u32::from_le_bytes(code.get(at..at.checked_add(4)?)?.try_into().ok()?));
    let count = le(16)?;
    let mut at = 32usize;
    for _ in 0..count {
        let (command, size) = (le(at)?, le(at + 4)? as usize);
        if command == LC_CODE_SIGNATURE {
            let (offset, length) = (le(at + 8)? as usize, le(at + 12)? as usize);
            return Some((code, code.get(offset..offset.checked_add(length)?)));
        }
        if size < 8 {
            break;
        }
        at = at.checked_add(size)?;
    }
    Some((code, None))
}

/// The files that make up the code at a path: a bundle or a bare executable.
#[derive(Clone, Debug)]
pub struct Bundle {
    /// What the caller named: the bundle directory or the executable.
    pub root: PathBuf,
    /// The directory the bundle's contents are relative to, if there is a bundle.
    pub contents: Option<PathBuf>,
    pub executable: PathBuf,
    pub info_plist: Option<PathBuf>,
}

fn executable_name(info: &Path) -> Option<String> {
    match parse_plist(&std::fs::read(info).ok()?)? {
        PlistValue::Dict(d) => match d.get("CFBundleExecutable") {
            Some(PlistValue::String(name)) if !name.contains('/') => Some(name.clone()),
            _ => None,
        },
        _ => None,
    }
}

impl Bundle {
    pub fn at(path: &Path) -> Option<Bundle> {
        let bare = |root: PathBuf, executable: PathBuf| Bundle { root, contents: None, executable, info_plist: None };
        if path.is_file() {
            // The main executable of a bundle stands for the bundle.
            let macos = path.parent()?;
            let contents = macos.parent()?;
            if macos.file_name()? == "MacOS" && contents.file_name()? == "Contents" {
                let outer = Bundle::at(contents.parent()?)?;
                if outer.executable == path {
                    return Some(outer);
                }
            }
            return Some(bare(path.to_owned(), path.to_owned()));
        }
        let name = path.file_stem()?.to_string_lossy().into_owned();
        // An application, plug-in or XPC service; then a framework; then a flat bundle.
        let layouts = [("Contents", "Contents/Info.plist", "MacOS"), ("Versions/Current", "Versions/Current/Resources/Info.plist", ""), ("", "Info.plist", "")];
        for (contents, info, executables) in layouts {
            let info = path.join(info);
            if !info.is_file() {
                continue;
            }
            let contents = path.join(contents);
            let executable = contents.join(executables).join(executable_name(&info).unwrap_or_else(|| name.clone()));
            if executable.is_file() {
                return Some(Bundle { root: path.to_owned(), contents: Some(contents), executable, info_plist: Some(info) });
            }
        }
        None
    }

    pub fn info(&self) -> Option<PlistValue> {
        parse_plist(&std::fs::read(self.info_plist.as_ref()?).ok()?)
    }
}

/// What a signature says about the code.
#[derive(Clone, Default)]
pub struct CodeInfo {
    pub identifier: String,
    pub team: Option<String>,
    pub flags: u32,
    /// The hash of the strongest code directory, then those of the others.
    pub cdhashes: Vec<[u8; 20]>,
    /// The signing chain, leaf first; empty when ad-hoc or unchecked.
    pub certificates: Vec<Vec<u8>>,
    /// Whether the chain ends at Apple's root.
    pub apple_anchored: bool,
    /// Whether the chain ends at any root trusted for this check.
    pub trusted_anchor: bool,
    pub info: Option<PlistValue>,
    pub entitlements: Option<PlistValue>,
    pub entitlements_xml: Option<Vec<u8>>,
    pub requirements: Option<Vec<u8>>,
}

struct Chain {
    certificates: Vec<Vec<u8>>,
    root: Option<[u8; 32]>,
}

/// Checks the detached CMS signature over `signed` and returns the signer's chain.
fn verify_cms(cms: &[u8], signed: &[u8]) -> Option<Chain> {
    const NO_SIGNER_CERT_VERIFY: u32 = 0x20;
    const BINARY: u32 = 0x80;
    // Apple's certificates carry critical extensions of its own, and expired signing
    // certificates stay valid for what they signed.
    const IGNORE_CRITICAL: std::ffi::c_ulong = 0x10;
    const NO_CHECK_TIME: std::ffi::c_ulong = 0x200000;
    unsafe {
        let mut at = cms.as_ptr();
        let message = Owned::new(ossl::d2i_CMS_ContentInfo(std::ptr::null_mut(), &mut at, cms.len() as _), ossl::CMS_ContentInfo_free)?;
        let data = Owned::new(ossl::BIO_new_mem_buf(signed.as_ptr() as _, signed.len() as i32), certificate::free_bio)?;
        let null = std::ptr::null_mut();
        let ok = ossl::CMS_verify(message.ptr, null, null, data.ptr, null, NO_SIGNER_CERT_VERIFY | BINARY) == 1;
        ossl::ERR_clear_error();
        if !ok {
            return None;
        }
        let signers = Owned::new(ossl::CMS_get0_signers(message.ptr), ossl::OPENSSL_sk_free)?;
        let leaf = ossl::OPENSSL_sk_value(signers.ptr, 0);
        let all = Owned::new(ossl::CMS_get1_certs(message.ptr), ossl::OPENSSL_sk_free)?;
        let certificates: Vec<Owned> = (0..ossl::OPENSSL_sk_num(all.ptr))
            .filter_map(|i| Owned::new(ossl::OPENSSL_sk_value(all.ptr, i), ossl::X509_free))
            .collect();

        let store = Owned::new(ossl::X509_STORE_new(), ossl::X509_STORE_free)?;
        let ctx = Owned::new(ossl::X509_STORE_CTX_new(), ossl::X509_STORE_CTX_free)?;
        // Self-signed certificates in the message end the path; which of them is trusted is
        // decided by its hash afterwards.
        const SELF_SIGNED: u32 = 0x2000;
        for c in &certificates {
            if ossl::X509_get_extension_flags(c.ptr) & SELF_SIGNED != 0 {
                ossl::X509_STORE_add_cert(store.ptr, c.ptr);
            }
        }
        if ossl::X509_STORE_CTX_init(ctx.ptr, store.ptr, leaf, all.ptr) != 1 {
            return None;
        }
        ossl::X509_VERIFY_PARAM_set_flags(ossl::X509_STORE_CTX_get0_param(ctx.ptr), IGNORE_CRITICAL | NO_CHECK_TIME);
        let anchored = ossl::X509_verify_cert(ctx.ptr) == 1;
        ossl::ERR_clear_error();
        let built = ossl::X509_STORE_CTX_get0_chain(ctx.ptr);
        let chain: Vec<Vec<u8>> = if built.is_null() {
            Vec::new()
        } else {
            (0..ossl::OPENSSL_sk_num(built)).filter_map(|i| ossl::der(ossl::i2d_X509, ossl::OPENSSL_sk_value(built, i))).collect()
        };
        let root = anchored.then(|| chain.last().map(|der| ossl::sha256(der))).flatten();
        Some(Chain { certificates: chain, root })
    }
}

/// Reads what the signature claims, without checking it.
pub fn inspect(path: &Path) -> Result<(Bundle, CodeInfo), i32> {
    let bundle = Bundle::at(path).ok_or(status::CS_STATIC_CODE_NOT_FOUND)?;
    let file = std::fs::read(&bundle.executable).map_err(|_| status::CS_STATIC_CODE_NOT_FOUND)?;
    let (_, data) = split(&file).ok_or(status::CS_BAD_OBJECT)?;
    let signature = Signature::parse(data.ok_or(status::CS_UNSIGNED)?).ok_or(status::CS_SIGNATURE_FAILED)?;
    let directory = signature.directory().ok_or(status::CS_SIGNATURE_FAILED)?;
    let info = describe(&bundle, &signature, &directory);
    Ok((bundle, info))
}

fn describe(bundle: &Bundle, signature: &Signature<'_>, directory: &Directory<'_>) -> CodeInfo {
    let strength = |kind: u8| match kind {
        4 => 3,
        2 => 2,
        3 => 1,
        _ => 0,
    };
    let mut hashes: Vec<(u8, [u8; 20])> =
        std::iter::once((directory.hash_type, directory.cdhash())).chain(signature.alternates().map(|d| (d.hash_type, d.cdhash()))).collect();
    hashes.sort_by_key(|&(kind, _)| std::cmp::Reverse(strength(kind)));
    let entitlements_xml = signature.entitlements().map(<[u8]>::to_vec);
    CodeInfo {
        identifier: directory.identifier.clone(),
        team: directory.team.clone(),
        flags: directory.flags,
        cdhashes: hashes.into_iter().map(|(_, h)| h).collect(),
        info: bundle.info(),
        entitlements: entitlements_xml.as_deref().and_then(parse_plist),
        entitlements_xml,
        requirements: signature.requirements().map(<[u8]>::to_vec),
        ..CodeInfo::default()
    }
}

/// Checks the code at `path`, resources and all. `anchors` are the SHA-256 hashes of the
/// roots a signing chain may end at, Apple's among them for real software.
pub fn verify(path: &Path, anchors: &[[u8; 32]], flags: u32) -> Result<CodeInfo, i32> {
    check(path, anchors, flags, true)
}

/// The check of running code: the executable and what its signature seals besides the
/// resources, which macOS checks only for static code. Results are kept while the
/// executable is unchanged.
pub fn verify_running(path: &Path, anchors: &[[u8; 32]]) -> Result<CodeInfo, i32> {
    use std::os::unix::fs::MetadataExt;
    type Key = (PathBuf, [i64; 5], Vec<[u8; 32]>);
    static CHECKED: Mutex<Vec<(Key, Result<CodeInfo, i32>)>> = Mutex::new(Vec::new());
    let bundle = Bundle::at(path).ok_or(status::CS_STATIC_CODE_NOT_FOUND)?;
    let file = std::fs::metadata(&bundle.executable).map_err(|_| status::CS_STATIC_CODE_NOT_FOUND)?;
    let stamp = [file.ino() as i64, file.size() as i64, file.mtime(), file.mtime_nsec(), file.ctime_nsec()];
    let key = (bundle.executable.clone(), stamp, anchors.to_vec());
    let mut checked = CHECKED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, result)) = checked.iter().find(|(k, _)| *k == key) {
        return result.clone();
    }
    let result = check(path, anchors, 0, false);
    checked.retain(|(k, _)| k.0 != key.0);
    checked.push((key, result.clone()));
    result
}

fn check(path: &Path, anchors: &[[u8; 32]], flags: u32, resources_too: bool) -> Result<CodeInfo, i32> {
    let bundle = Bundle::at(path).ok_or(status::CS_STATIC_CODE_NOT_FOUND)?;
    let file = std::fs::read(&bundle.executable).map_err(|_| status::CS_STATIC_CODE_NOT_FOUND)?;
    let (code, data) = split(&file).ok_or(status::CS_BAD_OBJECT)?;
    let signature = Signature::parse(data.ok_or(status::CS_UNSIGNED)?).ok_or(status::CS_SIGNATURE_FAILED)?;
    let directory = signature.directory().ok_or(status::CS_SIGNATURE_FAILED)?;
    if !directory.pages_match(code) {
        return Err(status::CS_SIGNATURE_FAILED);
    }
    let matches = |slot: u32, content: Option<&[u8]>| match directory.special_hash(slot) {
        None => true,
        Some(want) => content.is_some_and(|c| digest(directory.hash_type, c).is_some_and(|d| d == want)),
    };
    let info_plist = bundle.info_plist.as_ref().and_then(|p| std::fs::read(p).ok());
    // A blob that is present must be sealed, or it could have been added afterwards.
    let sealed_blob = |slot: u32| signature.blob(slot).is_none_or(|b| directory.special_hash(slot) == digest(directory.hash_type, b).as_deref());
    if !matches(SLOT_INFO, info_plist.as_deref())
        || ![SLOT_REQUIREMENTS, SLOT_ENTITLEMENTS, SLOT_DER_ENTITLEMENTS].into_iter().all(sealed_blob)
    {
        return Err(status::CS_SIGNATURE_FAILED);
    }
    if let Some(contents) = bundle.contents.as_ref().filter(|_| resources_too) {
        let resources = std::fs::read(contents.join("_CodeSignature/CodeResources")).ok();
        if !matches(SLOT_RESOURCES, resources.as_deref()) {
            return Err(status::CS_BAD_RESOURCE);
        }
        if let (Some(_), Some(list)) = (directory.special_hash(SLOT_RESOURCES), resources) {
            verify_resources(contents, &list, anchors, flags)?;
        }
    }
    let mut info = describe(&bundle, &signature, &directory);
    let cms = signature.cms();
    if cms.is_empty() {
        // Only an ad-hoc signature may be without certificates.
        if directory.flags & FLAG_ADHOC == 0 {
            return Err(status::CS_SIGNATURE_FAILED);
        }
        return Ok(info);
    }
    let chain = verify_cms(cms, directory.blob).ok_or(status::CS_SIGNATURE_FAILED)?;
    let root = chain.root.filter(|r| anchors.contains(r)).ok_or(status::NOT_TRUSTED)?;
    info.apple_anchored = root == APPLE_ROOT;
    info.trusted_anchor = true;
    info.certificates = chain.certificates;
    Ok(info)
}

/// Checks the files listed in `CodeResources` and that nothing was added under `Resources`.
fn verify_resources(contents: &Path, list: &[u8], anchors: &[[u8; 32]], flags: u32) -> Result<(), i32> {
    let Some(PlistValue::Dict(list)) = parse_plist(list) else { return Err(status::CS_BAD_RESOURCE) };
    let Some(PlistValue::Dict(files)) = list.get("files2") else { return Err(status::CS_BAD_RESOURCE) };
    for (name, entry) in files {
        if Path::new(name).components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
            return Err(status::CS_BAD_RESOURCE);
        }
        let path = contents.join(name);
        let (hash, link, cdhash, optional) = match entry {
            PlistValue::Data(hash) => (Some((2u8, hash)), None, None, false),
            PlistValue::Dict(d) => {
                let data = |key: &str| match d.get(key) {
                    Some(PlistValue::Data(x)) => Some(x),
                    _ => None,
                };
                let hash = data("hash2").map(|h| (2, h)).or_else(|| data("hash").map(|h| (1, h)));
                let link = match d.get("symlink") {
                    Some(PlistValue::String(s)) => Some(s),
                    _ => None,
                };
                (hash, link, data("cdhash"), matches!(d.get("optional"), Some(PlistValue::Bool(true))))
            }
            _ => return Err(status::CS_BAD_RESOURCE),
        };
        if let Some(target) = link {
            if std::fs::read_link(&path).ok().as_deref() != Some(Path::new(target)) {
                return Err(status::CS_BAD_RESOURCE);
            }
        } else if let Some((kind, want)) = hash {
            match std::fs::read(&path) {
                Ok(data) if digest(kind, &data).as_deref() == Some(want) => {}
                Err(e) if optional && e.kind() == std::io::ErrorKind::NotFound => {}
                _ => return Err(status::CS_BAD_RESOURCE),
            }
        } else if let Some(want) = cdhash {
            // Nested code is checked when asked for.
            if flags & CHECK_NESTED_CODE != 0 {
                let nested = verify(&path, anchors, flags)?;
                if !nested.cdhashes.iter().any(|h| h[..] == want[..]) {
                    return Err(status::CS_BAD_RESOURCE);
                }
            }
        }
    }
    added_resources(contents, &contents.join("Resources"), files)
}

/// Fails on a file under `directory` that the seal does not list. Finder's files and
/// localisations, which the standard rules make optional, are let be.
fn added_resources(contents: &Path, directory: &Path, sealed: &std::collections::BTreeMap<String, PlistValue>) -> Result<(), i32> {
    let Ok(entries) = std::fs::read_dir(directory) else { return Ok(()) };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else { return Err(status::CS_BAD_RESOURCE) };
        let Some(name) = path.strip_prefix(contents).ok().and_then(Path::to_str) else { return Err(status::CS_BAD_RESOURCE) };
        if sealed.contains_key(name) {
            continue;
        }
        if kind.is_dir() {
            added_resources(contents, &path, sealed)?;
        } else if entry.file_name() != ".DS_Store" && !name.contains(".lproj/") {
            return Err(status::CS_BAD_RESOURCE);
        }
    }
    Ok(())
}
