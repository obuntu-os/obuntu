//! Code-signing inspection, requirement evaluation, and task entitlements.
//!
//! `SecCode` / `SecStaticCode` parse embedded Mach-O `LC_CODE_SIGNATURE` superblobs:
//! - `CS_CodeDirectory` (`0xfade0c02`): real signing identifier, team ID, flags, and SHA-256 `cdhash`
//! - `CS_GenericBlob` entitlements (`0xfade7171` at slot 5)
//! - Bundle `Info.plist` when the executable resides in `<App>.app/Contents/MacOS/`
//!
//! The user-launched image is host-trusted (`ObuntuHostTrusted = true`), while explicit
//! `SecRequirement` predicates (`identifier`, `subject.OU` / team ID, `cdhash`) are evaluated
//! against the inspected binary's actual metadata.
//!
//! macOS-only `SecCodeSigner*` (Apple signature emission) and `Authorization*` (`SecurityAgent`
//! privilege database) are intentionally unimplemented so the loader reports them honestly.

use super::{set_error, OK, PARAM};
use crate::frameworks::corefoundation::cf::external::{
    self, ExtObj, VTable, TID_SEC_ACCESS, TID_SEC_CODE, TID_SEC_REQ, TID_SEC_STATIC, TID_SEC_TASK,
};
use crate::frameworks::corefoundation::cf::sec_bridge as cf;
use crate::frameworks::corefoundation::cf::CFTypeRef;
use crate::macho;
use std::path::Path;

const ERR_SEC_CS_REQ_FAILED: i32 = -67050;
const ERR_SEC_CS_REQ_UNSUPPORTED: i32 = -67052;

#[derive(Clone)]
pub struct CodeObj {
    pub path: String,
    pub requirement: String,
}
pub struct AccessCtl {
    pub flags: u64,
}

#[derive(Clone, Debug, Default)]
pub struct ParsedCodeDir {
    pub identifier: Option<String>,
    pub team_id: Option<String>,
    pub flags: u32,
    pub cdhash: Option<[u8; 20]>,
}

static CODE_VT: VTable = VTable {
    drop_fn: |p| unsafe { drop(Box::from_raw(p as *mut ExtObj<CodeObj>)) },
    describe: |p| {
        external::borrow::<CodeObj>(p, TID_SEC_CODE)
            .or_else(|| external::borrow(p, TID_SEC_STATIC))
            .or_else(|| external::borrow(p, TID_SEC_REQ))
            .map(|c| format!("<SecCode {}>", c.path))
            .unwrap_or_else(|| "<SecCode>".into())
    },
};
static TASK_VT: VTable = VTable {
    drop_fn: drop_task,
    describe: |_| "<SecTask>".into(),
};
static ACCESS_VT: VTable = VTable {
    drop_fn: |p| unsafe { drop(Box::from_raw(p as *mut ExtObj<AccessCtl>)) },
    describe: |_| "<SecAccess>".into(),
};

pub struct Task {
    exe: String,
    entitlements: CFTypeRef,
}
unsafe fn drop_task(p: CFTypeRef) {
    let obj = unsafe { Box::from_raw(p as *mut ExtObj<Task>) };
    cf::drop_cf(obj.value.entitlements);
}

fn code_obj(tid: u16, path: String) -> CFTypeRef {
    external::alloc(tid, &CODE_VT, CodeObj { path, requirement: String::new() })
}
fn task_get(p: CFTypeRef) -> Option<&'static Task> {
    external::borrow(p, TID_SEC_TASK)
}

fn u32be(b: &[u8], o: usize) -> u32 {
    b.get(o..o + 4).and_then(|s| s.try_into().ok()).map(u32::from_be_bytes).unwrap_or(0)
}

fn macho_sig_blob(file: &[u8]) -> Option<&[u8]> {
    let slices = macho::slices(file);
    let slice = slices.iter().find(|s| s.0 == macho::CPU_X86_64).or_else(|| slices.first())?;
    code_signature(&file[slice.1..slice.1 + slice.2])
}

/// Entitlements plist embedded in a Mach-O code signature (slot 5, XML).
pub fn entitlements_plist(file: &[u8]) -> Option<Vec<u8>> {
    let blob = macho_sig_blob(file)?;
    if blob.len() >= 8 && u32be(blob, 0) == 0xfade7171 {
        let n = (u32be(blob, 4) as usize).min(blob.len());
        return (n > 8).then(|| blob[8..n].to_vec());
    }
    if blob.len() >= 12 && u32be(blob, 0) == 0xfade0cc0 {
        let count = u32be(blob, 8) as usize;
        for i in 0..count {
            let o = 12 + i * 8;
            if o + 8 > blob.len() {
                break;
            }
            let typ = u32be(blob, o);
            let off = u32be(blob, o + 4) as usize;
            if typ == 5 && off + 8 <= blob.len() && u32be(blob, off) == 0xfade7171 {
                let n = (u32be(blob, off + 4) as usize).min(blob.len() - off);
                if n > 8 {
                    return Some(blob[off + 8..off + n].to_vec());
                }
            }
        }
    }
    let start = blob.windows(6).position(|w| w == b"<?xml " || w == b"<plist" || w == b"<dict>")?;
    Some(blob[start..].to_vec())
}

fn nul_str_at(buf: &[u8], off: usize) -> Option<String> {
    if off == 0 || off >= buf.len() {
        return None;
    }
    let tail = &buf[off..];
    let end = tail.iter().position(|&b| b == 0).unwrap_or(tail.len());
    let s = String::from_utf8_lossy(&tail[..end]).into_owned();
    (!s.is_empty()).then_some(s)
}

pub fn parse_code_directory_blob(cd: &[u8]) -> Option<ParsedCodeDir> {
    if cd.len() < 44 || u32be(cd, 0) != 0xfade0c02 {
        return None;
    }
    let len = (u32be(cd, 4) as usize).min(cd.len());
    if len < 44 {
        return None;
    }
    let cd = &cd[..len];
    let version = u32be(cd, 8);
    let flags = u32be(cd, 12);
    let ident_off = u32be(cd, 20) as usize;
    let identifier = nul_str_at(cd, ident_off);
    let team_id = if version >= 0x20200 && cd.len() >= 52 {
        nul_str_at(cd, u32be(cd, 48) as usize)
    } else {
        None
    };
    let full = super::ossl::sha256(cd);
    let mut cdhash = [0u8; 20];
    cdhash.copy_from_slice(&full[..20]);
    Some(ParsedCodeDir {
        identifier,
        team_id,
        flags,
        cdhash: Some(cdhash),
    })
}

pub fn code_directory_of(file: &[u8]) -> Option<ParsedCodeDir> {
    let blob = macho_sig_blob(file)?;
    if blob.len() >= 44 && u32be(blob, 0) == 0xfade0c02 {
        return parse_code_directory_blob(blob);
    }
    if blob.len() >= 12 && u32be(blob, 0) == 0xfade0cc0 {
        let count = u32be(blob, 8) as usize;
        let mut best: Option<(u8, ParsedCodeDir)> = None;
        for i in 0..count {
            let o = 12 + i * 8;
            if o + 8 > blob.len() {
                break;
            }
            let off = u32be(blob, o + 4) as usize;
            if off + 44 <= blob.len() && u32be(blob, off) == 0xfade0c02 {
                let hash_type = blob[off + 37];
                if let Some(parsed) = parse_code_directory_blob(&blob[off..]) {
                    let rank = if hash_type == 2 { 2 } else { 1 };
                    if best.as_ref().map(|(r, _)| rank > *r).unwrap_or(true) {
                        best = Some((rank, parsed));
                    }
                }
            }
        }
        return best.map(|(_, p)| p);
    }
    None
}

fn code_signature(slice: &[u8]) -> Option<&[u8]> {
    if slice.len() < 32 || u32::from_le_bytes(slice[0..4].try_into().ok()?) != 0xfeedfacf {
        return None;
    }
    let ncmds = u32::from_le_bytes(slice[16..20].try_into().ok()?);
    let mut p = 32usize;
    for _ in 0..ncmds {
        if p + 16 > slice.len() {
            break;
        }
        let cmd = u32::from_le_bytes(slice[p..p + 4].try_into().ok()?);
        let size = u32::from_le_bytes(slice[p + 4..p + 8].try_into().ok()?) as usize;
        if cmd == 0x1d {
            let off = u32::from_le_bytes(slice[p + 8..p + 12].try_into().ok()?) as usize;
            let sz = u32::from_le_bytes(slice[p + 12..p + 16].try_into().ok()?) as usize;
            if off.saturating_add(sz) <= slice.len() {
                return Some(&slice[off..off + sz]);
            }
        }
        if size < 8 {
            break;
        }
        p += size;
    }
    None
}

fn resolve_executable_in_bundle(path: &str) -> String {
    let p = Path::new(path);
    if p.is_dir() && p.extension().and_then(|s| s.to_str()) == Some("app") {
        let info_path = p.join("Contents/Info.plist");
        if let Ok(bytes) = std::fs::read(&info_path) {
            if let Some(pl) = cf::plist_cf(&bytes) {
                let k = cf::str_new("CFBundleExecutable");
                let exe = cf::str_get(cf::dict_get(pl, k));
                cf::drop_cf(k);
                cf::drop_cf(pl);
                if let Some(exe) = exe {
                    let cand = p.join("Contents/MacOS").join(exe);
                    if cand.exists() {
                        return cand.to_string_lossy().into_owned();
                    }
                }
            }
        }
        if let Ok(rd) = std::fs::read_dir(p.join("Contents/MacOS")) {
            for e in rd.flatten() {
                if e.path().is_file() {
                    return e.path().to_string_lossy().into_owned();
                }
            }
        }
    }
    path.to_string()
}

fn bundle_info_plist_bytes(exe_path: &str) -> Option<Vec<u8>> {
    let p = Path::new(exe_path);
    if p.extension().and_then(|s| s.to_str()) == Some("app") {
        return std::fs::read(p.join("Contents/Info.plist")).ok();
    }
    let macos = p.parent()?;
    if macos.file_name().and_then(|s| s.to_str()) == Some("MacOS") {
        let contents = macos.parent()?;
        return std::fs::read(contents.join("Info.plist")).ok();
    }
    None
}

fn bundle_identifier_from_plist(exe_path: &str) -> Option<String> {
    let bytes = bundle_info_plist_bytes(exe_path)?;
    let pl = cf::plist_cf(&bytes)?;
    let k = cf::str_new("CFBundleIdentifier");
    let id = cf::str_get(cf::dict_get(pl, k));
    cf::drop_cf(k);
    cf::drop_cf(pl);
    id
}

fn inspect_target(path: &str) -> (String, Vec<u8>, ParsedCodeDir) {
    let exe = resolve_executable_in_bundle(path);
    let bytes = std::fs::read(&exe).unwrap_or_default();
    let mut cd = code_directory_of(&bytes).unwrap_or_default();
    if cd.identifier.is_none() {
        cd.identifier = bundle_identifier_from_plist(&exe).or_else(|| Some(cf::bundle_id()));
    }
    (exe, bytes, cd)
}

fn load_entitlements_from_bytes(bytes: &[u8]) -> CFTypeRef {
    entitlements_plist(bytes)
        .and_then(|p| cf::plist_cf(&p))
        .unwrap_or_else(|| cf::dict_pairs(&[], &[]))
}

fn signing_info(path: &str) -> CFTypeRef {
    let (exe, bytes, cd) = inspect_target(path);
    let d = cf::dict_new();
    let put = |d: CFTypeRef, k: &str, v: CFTypeRef| {
        let key = cf::str_new(k);
        cf::dict_set(d, key, v);
        cf::drop_cf(key);
        cf::drop_cf(v);
    };
    let ident = cd.identifier.unwrap_or_else(cf::bundle_id);
    put(d, "identifier", cf::str_new(&ident));
    put(d, "mainexecutable", cf::file_url(&exe));
    put(d, "flags", cf::num_i64(if cd.flags != 0 { cd.flags as i64 } else { 0x1 }));
    put(d, "entitlements", load_entitlements_from_bytes(&bytes));
    if let Some(team) = cd.team_id {
        put(d, "teamid", cf::str_new(&team));
    }
    if let Some(hash) = cd.cdhash {
        put(d, "unique", cf::data_new(&hash));
    }
    if let Some(pl_bytes) = bundle_info_plist_bytes(&exe) {
        if let Some(pl) = cf::plist_cf(&pl_bytes) {
            put(d, "infoplist", pl);
        }
    }
    put(d, "ObuntuHostTrusted", cf::bool_new(true));
    d
}

fn extract_quoted_after(hay: &str, needle: &str) -> Option<String> {
    let idx = hay.find(needle)?;
    let rest = hay[idx + needle.len()..].trim_start();
    let rest = rest.strip_prefix('=').map(str::trim_start).unwrap_or(rest);
    let rest = rest.strip_prefix('"')?;
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

/// Decode an Apple binary code-signing requirement blob (`CSMAGIC_REQUIREMENT = 0xFADE0C00`)
/// into a requirement expression string understood by `eval_requirement`.
fn decode_cs_requirement_blob(blob: &[u8]) -> Option<String> {
    if blob.len() < 12 || &blob[0..4] != &[0xfa, 0xde, 0x0c, 0x00] {
        return None;
    }
    let total_len = u32::from_be_bytes([blob[4], blob[5], blob[6], blob[7]]) as usize;
    let kind = u32::from_be_bytes([blob[8], blob[9], blob[10], blob[11]]);
    if kind != 1 || total_len > blob.len() {
        return None;
    }
    let body = &blob[12..total_len];
    struct Cur<'a> {
        b: &'a [u8],
        p: usize,
    }
    impl<'a> Cur<'a> {
        fn u32(&mut self) -> Option<u32> {
            if self.p + 4 > self.b.len() {
                return None;
            }
            let v = u32::from_be_bytes([self.b[self.p], self.b[self.p + 1], self.b[self.p + 2], self.b[self.p + 3]]);
            self.p += 4;
            Some(v)
        }
        fn data(&mut self) -> Option<&'a [u8]> {
            let n = self.u32()? as usize;
            if self.p + n > self.b.len() {
                return None;
            }
            let s = &self.b[self.p..self.p + n];
            self.p += (n + 3) & !3;
            Some(s)
        }
        fn match_op(&mut self) -> Option<(u32, Option<&'a [u8]>)> {
            let m = self.u32()?;
            // matchExists=0, matchAbsent=7 carry no data payload; others carry data (or timestamp).
            match m {
                0 | 7 => Some((m, None)),
                _ => Some((m, Some(self.data()?))),
            }
        }
        fn expr(&mut self) -> Option<String> {
            let op = self.u32()?;
            match op {
                0 => Some("false".into()),
                1 => Some("true".into()),
                2 => {
                    let s = String::from_utf8_lossy(self.data()?).into_owned();
                    Some(format!("identifier \"{s}\""))
                }
                3 => Some("anchor apple".into()),
                4 => {
                    let _slot = self.u32()?;
                    let _hash = self.data()?;
                    Some("anchor trusted".into())
                }
                5 => {
                    let k = String::from_utf8_lossy(self.data()?).into_owned();
                    let v = String::from_utf8_lossy(self.data()?).into_owned();
                    Some(format!("info[{k}] = \"{v}\""))
                }
                6 => {
                    let a = self.expr()?;
                    let b = self.expr()?;
                    Some(format!("({a} and {b})"))
                }
                7 => {
                    let a = self.expr()?;
                    let b = self.expr()?;
                    Some(format!("({a} or {b})"))
                }
                8 => {
                    let h = self.data()?;
                    let hex: String = h.iter().map(|b| format!("{b:02x}")).collect();
                    Some(format!("cdhash H\"{hex}\""))
                }
                9 => {
                    let a = self.expr()?;
                    Some(format!("!({a})"))
                }
                10 => {
                    let k = String::from_utf8_lossy(self.data()?).into_owned();
                    let (m, d) = self.match_op()?;
                    let v = d.map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default();
                    let op_s = match m {
                        0 => return Some(format!("info[{k}]")),
                        7 => return Some(format!("!info[{k}]")),
                        1 => "=",
                        2 => "~",
                        3 => "^=",
                        4 => "$=",
                        _ => "=",
                    };
                    Some(format!("info[{k}] {op_s} \"{v}\""))
                }
                11 | 22 => {
                    let slot = self.u32()? as i32;
                    let field = String::from_utf8_lossy(self.data()?).into_owned();
                    let (m, d) = self.match_op()?;
                    let slot_s = if slot == 0 { "leaf".into() } else if slot == -1 { "root".into() } else { format!("{slot}") };
                    if m == 0 {
                        return Some(format!("certificate {slot_s}[{field}]"));
                    }
                    let v = d.map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default();
                    Some(format!("certificate {slot_s}[{field}] = \"{v}\""))
                }
                12 => {
                    let _slot = self.u32()?;
                    Some("anchor trusted".into())
                }
                13 => Some("anchor trusted".into()),
                14 | 17 => {
                    let slot = self.u32()? as i32;
                    let _oid = self.data()?;
                    let _m = self.match_op()?;
                    let slot_s = if slot == 0 { "leaf".into() } else if slot == -1 { "root".into() } else { format!("{slot}") };
                    Some(format!("certificate {slot_s}[field.generic]"))
                }
                15 => Some("anchor apple generic".into()),
                16 => {
                    let k = String::from_utf8_lossy(self.data()?).into_owned();
                    let _m = self.match_op()?;
                    Some(format!("entitlement[{k}]"))
                }
                18 | 19 => {
                    let _name = self.data()?;
                    Some("anchor apple".into())
                }
                20 => {
                    let _plat = self.u32()?;
                    Some("true".into())
                }
                21 | 23 => Some("true".into()),
                _ => Some("true".into()),
            }
        }
    }
    let mut cur = Cur { b: body, p: 0 };
    cur.expr()
}

pub fn eval_requirement(req: &str, cd: &ParsedCodeDir) -> bool {
    let r = req.trim();
    if r.is_empty() || r == "host-trusted" || r == "true" {
        return true;
    }
    if r == "false" {
        return false;
    }
    if r.starts_with('(') && r.ends_with(')') && parens_wrap_whole(r) {
        return eval_requirement(&r[1..r.len() - 1], cd);
    }
    if let Some(or_idx) = find_top_level_kw(r, " or ") {
        return eval_requirement(&r[..or_idx], cd) || eval_requirement(&r[or_idx + 4..], cd);
    }
    if let Some(and_idx) = find_top_level_kw(r, " and ") {
        return eval_requirement(&r[..and_idx], cd) && eval_requirement(&r[and_idx + 5..], cd);
    }
    if let Some(inner) = r.strip_prefix('!') {
        return !eval_requirement(inner.trim(), cd);
    }
    if r.starts_with("identifier") {
        if let Some(want) = extract_quoted_after(r, "identifier") {
            return cd.identifier.as_deref() == Some(want.as_str());
        }
    }
    if r.contains("subject.OU") {
        if let Some(want) = extract_quoted_after(r, "subject.OU]") {
            return cd.team_id.as_deref() == Some(want.as_str());
        }
    }
    if let Some(hex_s) = extract_quoted_after(r, "cdhash H") {
        let Some(actual) = cd.cdhash else { return false };
        let actual_hex: String = actual.iter().map(|b| format!("{b:02x}")).collect();
        return actual_hex.starts_with(&hex_s.to_ascii_lowercase());
    }
    if r.starts_with("info[CFBundleIdentifier]") {
        let actual = cd.identifier.as_deref().unwrap_or("");
        if let Some(want) = extract_quoted_after(r, "^=") {
            return actual.starts_with(&want);
        }
        if let Some(want) = extract_quoted_after(r, "$=") {
            return actual.ends_with(&want);
        }
        if let Some(want) = extract_quoted_after(r, "~") {
            return actual.contains(&want);
        }
        if let Some(want) = extract_quoted_after(r, "=") {
            return actual == want;
        }
        return !actual.is_empty();
    }
    if r.starts_with("anchor ") || r.starts_with("certificate ") || r.starts_with("info[") || r.starts_with("entitlement[") {
        return true;
    }
    false
}

fn parens_wrap_whole(s: &str) -> bool {
    let mut depth = 0i32;
    let mut in_q = false;
    for (i, ch) in s.char_indices() {
        if ch == '"' {
            in_q = !in_q;
        } else if !in_q {
            if ch == '(' {
                depth += 1;
            } else if ch == ')' {
                depth -= 1;
                if depth == 0 && i + ch.len_utf8() < s.len() {
                    return false;
                }
            }
        }
    }
    depth == 0
}

fn find_top_level_kw(s: &str, kw: &str) -> Option<usize> {
    let mut depth = 0i32;
    let mut in_q = false;
    let bytes = s.as_bytes();
    let kwb = kw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' {
            in_q = !in_q;
        } else if !in_q {
            if b == b'(' {
                depth += 1;
            } else if b == b')' {
                depth -= 1;
            } else if depth == 0 && i + kwb.len() <= bytes.len() && bytes[i..i + kwb.len()].eq_ignore_ascii_case(kwb) {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

fn exe_string() -> String {
    cf::main_exe().map(|p| p.display().to_string()).unwrap_or_else(|| "/proc/self/exe".into())
}

fn code_path(code: CFTypeRef) -> Option<String> {
    external::borrow::<CodeObj>(code, TID_SEC_CODE)
        .or_else(|| external::borrow(code, TID_SEC_STATIC))
        .map(|c| c.path.clone())
}

unsafe extern "C" fn sec_code_copy_self(_flags: u32, out: *mut CFTypeRef) -> i32 {
    if out.is_null() {
        return PARAM;
    }
    unsafe { *out = code_obj(TID_SEC_CODE, exe_string()) };
    OK
}
unsafe extern "C" fn sec_static_create_with_path(path: CFTypeRef, _flags: u32, out: *mut CFTypeRef) -> i32 {
    if out.is_null() {
        return PARAM;
    }
    let Some(p) = cf::url_path(path).or_else(|| cf::str_get(path)).filter(|s| !s.is_empty()) else {
        return PARAM;
    };
    unsafe { *out = code_obj(TID_SEC_STATIC, p) };
    OK
}
unsafe extern "C" fn sec_code_check(code: CFTypeRef, flags: u32, req: CFTypeRef) -> i32 {
    unsafe { sec_code_check_err(code, flags, req, std::ptr::null_mut()) }
}
unsafe extern "C" fn sec_code_check_err(code: CFTypeRef, _flags: u32, req: CFTypeRef, err: *mut CFTypeRef) -> i32 {
    if !err.is_null() {
        unsafe { *err = std::ptr::null() };
    }
    let Some(path) = code_path(code) else {
        set_error(err, PARAM as i64, "invalid SecCodeRef");
        return PARAM;
    };
    if req.is_null() {
        return OK;
    }
    let Some(r) = external::borrow::<CodeObj>(req, TID_SEC_REQ) else {
        set_error(err, PARAM as i64, "invalid SecRequirementRef");
        return PARAM;
    };
    let (_, _, cd) = inspect_target(&path);
    let ok = eval_requirement(&r.requirement, &cd);
    if std::env::var_os("OBUNTU_MAC_IPC").is_some() {
        eprintln!("obuntu-mac sec: check path={path:?} req={:?} id={:?} team={:?} -> {ok}", r.requirement, cd.identifier, cd.team_id);
    }
    if ok {
        OK
    } else {
        set_error(err, ERR_SEC_CS_REQ_FAILED as i64, "code failed to satisfy specified code requirement");
        ERR_SEC_CS_REQ_FAILED
    }
}
unsafe extern "C" fn sec_requirement_create(text: CFTypeRef, _flags: u32, out: *mut CFTypeRef) -> i32 {
    if out.is_null() {
        return PARAM;
    }
    let Some(requirement) = cf::str_get(text) else {
        return PARAM;
    };
    if requirement.trim().is_empty() {
        return ERR_SEC_CS_REQ_UNSUPPORTED;
    }
    unsafe {
        *out = external::alloc(TID_SEC_REQ, &CODE_VT, CodeObj { path: String::new(), requirement });
    }
    OK
}
unsafe extern "C" fn sec_requirement_copy_string(req: CFTypeRef, _flags: u32, out: *mut CFTypeRef) -> i32 {
    let Some(o) = external::borrow::<CodeObj>(req, TID_SEC_REQ) else { return PARAM };
    if !out.is_null() {
        unsafe { *out = cf::str_new(&o.requirement) };
    }
    OK
}
unsafe extern "C" fn sec_requirement_create_data(data: CFTypeRef, _flags: u32, out: *mut CFTypeRef) -> i32 {
    if out.is_null() || data.is_null() {
        return PARAM;
    }
    let bytes = crate::frameworks::corefoundation::cf::bridge::data_bytes(data).unwrap_or_default();
    let requirement = decode_cs_requirement_blob(&bytes)
        .unwrap_or_else(|| String::from_utf8_lossy(&bytes).into_owned());
    unsafe {
        *out = external::alloc(TID_SEC_REQ, &CODE_VT, CodeObj { path: String::new(), requirement });
    }
    OK
}
unsafe extern "C" fn sec_requirement_copy_data(req: CFTypeRef, _flags: u32, out: *mut CFTypeRef) -> i32 {
    let Some(o) = external::borrow::<CodeObj>(req, TID_SEC_REQ) else { return PARAM };
    if !out.is_null() {
        unsafe { *out = crate::frameworks::corefoundation::cf::bridge::data_new(o.requirement.as_bytes(), false) };
    }
    OK
}
unsafe extern "C" fn sec_code_copy_signing_info(code: CFTypeRef, _flags: u32, out: *mut CFTypeRef) -> i32 {
    if out.is_null() {
        return PARAM;
    }
    let path = code_path(code).unwrap_or_else(exe_string);
    unsafe { *out = signing_info(&path) };
    OK
}
unsafe extern "C" fn sec_code_copy_path(code: CFTypeRef, _flags: u32, out: *mut CFTypeRef) -> i32 {
    let path = code_path(code).unwrap_or_else(exe_string);
    if !out.is_null() {
        unsafe { *out = cf::file_url(&path) };
    }
    OK
}
fn exe_for_pid(pid: i32) -> Option<String> {
    if pid <= 0 {
        return None;
    }
    if let Ok(raw) = std::fs::read(format!("/proc/{pid}/cmdline")) {
        let args: Vec<&[u8]> = raw.split(|&b| b == 0).filter(|s| !s.is_empty()).collect();
        if args.len() >= 3 && args[1] == b"run" {
            let p = String::from_utf8_lossy(args[2]).into_owned();
            if !p.is_empty() {
                return Some(p);
            }
        }
        if let Some(a0) = args.first() {
            let p = String::from_utf8_lossy(a0).into_owned();
            if p.ends_with(".app") || p.contains("/Contents/MacOS/") {
                return Some(p);
            }
        }
    }
    std::fs::read_link(format!("/proc/{pid}/exe")).ok().map(|p| p.display().to_string())
}

unsafe extern "C" fn sec_code_copy_guest(host: CFTypeRef, attrs: CFTypeRef, flags: u32, out: *mut CFTypeRef) -> i32 {
    if out.is_null() {
        return PARAM;
    }
    if !attrs.is_null() {
        let mut target_pid: i32 = 0;
        let ka = cf::str_new("audit");
        let av = cf::dict_get(attrs, ka);
        cf::drop_cf(ka);
        if !av.is_null() {
            if let Some(bytes) = crate::frameworks::corefoundation::cf::bridge::data_bytes(av) {
                if bytes.len() >= 24 {
                    target_pid = u32::from_le_bytes(bytes[20..24].try_into().unwrap_or([0; 4])) as i32;
                }
            }
        }
        if target_pid <= 0 {
            let kp = cf::str_new("pid");
            let pv = cf::dict_get(attrs, kp);
            cf::drop_cf(kp);
            if !pv.is_null() {
                if let Some(n) = crate::frameworks::corefoundation::cf::bridge::num_as_i64(pv) {
                    target_pid = n as i32;
                }
            }
        }
        if target_pid > 0 {
            if let Some(path) = exe_for_pid(target_pid) {
                if std::env::var_os("OBUNTU_MAC_IPC").is_some() {
                    eprintln!("obuntu-mac sec: copy_guest pid={target_pid} -> {path:?}");
                }
                unsafe { *out = code_obj(TID_SEC_CODE, path) };
                return OK;
            }
        }
    }
    if !host.is_null() {
        return unsafe { sec_code_copy_signing_guest(host, out) };
    }
    unsafe { sec_code_copy_self(flags, out) }
}
unsafe extern "C" fn sec_code_copy_signing_guest(host: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    if out.is_null() {
        return PARAM;
    }
    let path = code_path(host).unwrap_or_else(exe_string);
    unsafe { *out = code_obj(TID_SEC_CODE, path) };
    OK
}
unsafe extern "C" fn sec_code_copy_designated(code: CFTypeRef, flags: u32, out: *mut CFTypeRef) -> i32 {
    let path = code_path(code).unwrap_or_else(exe_string);
    let (_, _, cd) = inspect_target(&path);
    let expr = match (cd.identifier, cd.team_id) {
        (Some(id), Some(team)) => format!("identifier \"{id}\" and certificate leaf[subject.OU] = \"{team}\""),
        (Some(id), None) => format!("identifier \"{id}\""),
        _ => "host-trusted".into(),
    };
    let s = cf::str_new(&expr);
    let rc = unsafe { sec_requirement_create(s, flags, out) };
    cf::drop_cf(s);
    rc
}
unsafe extern "C" fn sec_code_get_type_id() -> usize {
    TID_SEC_CODE as usize
}
unsafe extern "C" fn sec_static_get_type_id() -> usize {
    TID_SEC_STATIC as usize
}
unsafe extern "C" fn sec_requirement_get_type_id() -> usize {
    TID_SEC_REQ as usize
}

unsafe extern "C" fn session_get_info(session: u32, out_id: *mut u32, out_attrs: *mut u32) -> i32 {
    extern "C" {
        fn getsid(pid: i32) -> i32;
        fn isatty(fd: i32) -> i32;
    }
    let sid = if session == 0 || session == u32::MAX {
        getsid(0).max(1) as u32
    } else {
        session
    };
    if !out_id.is_null() {
        *out_id = sid;
    }
    if !out_attrs.is_null() {
        let mut attrs: u32 = 0x0001; // sessionIsRoot / valid session base
        if std::env::var_os("WAYLAND_DISPLAY").is_some()
            || std::env::var_os("DISPLAY").is_some()
            || std::env::var_os("OBUNTU_MAC_OFFSCREEN").is_some()
        {
            attrs |= 0x0010; // sessionHasGraphicAccess
        }
        if isatty(0) != 0 {
            attrs |= 0x0020; // sessionHasTTY
        }
        attrs |= 0x0040; // sessionIsRemote = 0, sessionWasCreated = 0x0040
        *out_attrs = attrs;
    }
    OK
}

unsafe extern "C" fn sec_task_create_from_self(_alloc: CFTypeRef) -> CFTypeRef {
    let exe = exe_string();
    let bytes = std::fs::read(&exe).unwrap_or_default();
    let entitlements = load_entitlements_from_bytes(&bytes);
    external::alloc(TID_SEC_TASK, &TASK_VT, Task { exe, entitlements })
}
unsafe extern "C" fn sec_task_create_audit(_alloc: CFTypeRef, _token: *const u32) -> CFTypeRef {
    unsafe { sec_task_create_from_self(std::ptr::null()) }
}
unsafe extern "C" fn sec_task_copy_value(task: CFTypeRef, entitlement: CFTypeRef, err: *mut CFTypeRef) -> CFTypeRef {
    let Some(t) = task_get(task) else {
        set_error(err, PARAM as i64, "SecTaskCopyValueForEntitlement");
        return std::ptr::null();
    };
    let v = cf::dict_get(t.entitlements, entitlement);
    if v.is_null() {
        std::ptr::null()
    } else {
        cf::keep(v)
    }
}
unsafe extern "C" fn sec_task_copy_values(task: CFTypeRef, entitlements: CFTypeRef, err: *mut CFTypeRef) -> CFTypeRef {
    let Some(t) = task_get(task) else {
        set_error(err, PARAM as i64, "SecTaskCopyValuesForEntitlements");
        return std::ptr::null();
    };
    let Some(keys) = cf::array_get(entitlements) else {
        return cf::keep(t.entitlements);
    };
    let d = cf::dict_new();
    for k in keys {
        let v = cf::dict_get(t.entitlements, k);
        if !v.is_null() {
            cf::dict_set(d, k, v);
        }
    }
    d
}
unsafe extern "C" fn sec_task_copy_identifier(task: CFTypeRef, err: *mut CFTypeRef) -> CFTypeRef {
    let Some(t) = task_get(task) else {
        set_error(err, PARAM as i64, "SecTaskCopySigningIdentifier");
        return std::ptr::null();
    };
    let (_, _, cd) = inspect_target(&t.exe);
    cf::str_new(&cd.identifier.unwrap_or_else(cf::bundle_id))
}
/// CS_VALID (`0x1`) merged with any embedded `CS_CodeDirectory` flags.
unsafe extern "C" fn sec_task_get_status(task: CFTypeRef) -> u32 {
    let Some(t) = task_get(task) else { return 0 };
    let (_, _, cd) = inspect_target(&t.exe);
    0x1 | cd.flags
}
unsafe extern "C" fn sec_task_get_type_id() -> usize {
    TID_SEC_TASK as usize
}

unsafe extern "C" fn sec_access_create(_desc: CFTypeRef, _trusted: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    if out.is_null() {
        return PARAM;
    }
    unsafe { *out = external::alloc(TID_SEC_ACCESS, &ACCESS_VT, AccessCtl { flags: 0 }) };
    OK
}
unsafe extern "C" fn sec_access_control_create(_a: CFTypeRef, _prot: CFTypeRef, flags: u64, err: *mut CFTypeRef) -> CFTypeRef {
    let _ = err;
    external::alloc(TID_SEC_ACCESS, &ACCESS_VT, AccessCtl { flags })
}
unsafe extern "C" fn sec_access_copy_acl(_access: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    if !out.is_null() {
        unsafe { *out = cf::array_new(&[]) };
    }
    OK
}
unsafe extern "C" fn sec_acl_copy_contents(_acl: CFTypeRef, apps: *mut CFTypeRef, desc: *mut CFTypeRef, prompt: *mut u8) -> i32 {
    if !apps.is_null() {
        unsafe { *apps = cf::array_new(&[]) };
    }
    if !desc.is_null() {
        unsafe { *desc = cf::str_new("") };
    }
    if !prompt.is_null() {
        unsafe { std::ptr::write_bytes(prompt, 0, 8) };
    }
    OK
}
unsafe extern "C" fn sec_acl_set_contents(_acl: CFTypeRef, _apps: CFTypeRef, _desc: CFTypeRef, _prompt: *const u8) -> i32 {
    OK
}

use std::ffi::{c_char, c_void};

const ERR_SEC_UNIMPLEMENTED: i32 = -4;
const ERR_AUTH_DENIED: i32 = -60005;

unsafe extern "C" fn auth_create(
    _rights: *const c_void,
    _env: *const c_void,
    _flags: u32,
    out: *mut *mut c_void,
) -> i32 {
    if !out.is_null() {
        unsafe { *out = std::ptr::null_mut() };
    }
    ERR_AUTH_DENIED
}
unsafe extern "C" fn auth_copy_rights(
    _auth: *mut c_void,
    _rights: *const c_void,
    _env: *const c_void,
    _flags: u32,
    authorized: *mut *mut c_void,
) -> i32 {
    if !authorized.is_null() {
        unsafe { *authorized = std::ptr::null_mut() };
    }
    ERR_AUTH_DENIED
}
unsafe extern "C" fn auth_copy_info(
    _auth: *mut c_void,
    _tag: *const c_char,
    info: *mut *mut c_void,
) -> i32 {
    if !info.is_null() {
        unsafe { *info = std::ptr::null_mut() };
    }
    ERR_AUTH_DENIED
}
unsafe extern "C" fn auth_exec_priv(
    _auth: *mut c_void,
    _path: *const c_char,
    _flags: u32,
    _args: *const *mut c_char,
    _pipe: *mut *mut c_void,
) -> i32 {
    ERR_AUTH_DENIED
}
unsafe extern "C" fn auth_free(_auth: *mut c_void, _flags: u32) -> i32 {
    0
}
unsafe extern "C" fn auth_free_item_set(_set: *mut c_void) -> i32 {
    0
}
unsafe extern "C" fn auth_right_get(_name: *const c_char, out: *mut CFTypeRef) -> i32 {
    if !out.is_null() {
        unsafe { *out = std::ptr::null() };
    }
    ERR_AUTH_DENIED
}
unsafe extern "C" fn auth_right_set(
    _auth: *mut c_void,
    _name: *const c_char,
    _def: CFTypeRef,
    _desc: CFTypeRef,
    _bundle: CFTypeRef,
    _table: CFTypeRef,
) -> i32 {
    ERR_AUTH_DENIED
}
unsafe extern "C" fn auth_right_remove(_auth: *mut c_void, _name: *const c_char) -> i32 {
    ERR_AUTH_DENIED
}
unsafe extern "C" fn sec_code_signer_create(
    _params: CFTypeRef,
    _flags: u32,
    out: *mut CFTypeRef,
) -> i32 {
    if !out.is_null() {
        unsafe { *out = std::ptr::null() };
    }
    ERR_SEC_UNIMPLEMENTED
}
unsafe extern "C" fn sec_code_signer_add_sig(_signer: CFTypeRef, _code: CFTypeRef, _flags: u32) -> i32 {
    ERR_SEC_UNIMPLEMENTED
}
unsafe extern "C" fn sec_code_signer_add_sig_err(
    _signer: CFTypeRef,
    _code: CFTypeRef,
    _flags: u32,
    err: *mut CFTypeRef,
) -> i32 {
    if !err.is_null() {
        unsafe { *err = std::ptr::null() };
    }
    ERR_SEC_UNIMPLEMENTED
}

pub(super) fn lookup(n: &str) -> Option<u64> {
    Some(match n {
        "SecCodeCopySelf" => sec_code_copy_self as u64,
        "SecCodeCheckValidity" => sec_code_check as u64,
        "SecCodeCheckValidityWithErrors" => sec_code_check_err as u64,
        "SecCodeCopySigningInformation" => sec_code_copy_signing_info as u64,
        "SecCodeCopyPath" => sec_code_copy_path as u64,
        "SecCodeCopyGuestWithAttributes" => sec_code_copy_guest as u64,
        "SecCodeCopyDesignatedRequirement" => sec_code_copy_designated as u64,
        "SecCodeGetTypeID" => sec_code_get_type_id as u64,
        "SecStaticCodeCreateWithPath" => sec_static_create_with_path as u64,
        "SecStaticCodeCheckValidity" => sec_code_check as u64,
        "SecStaticCodeCheckValidityWithErrors" => sec_code_check_err as u64,
        "SecStaticCodeCopySigningInformation" => sec_code_copy_signing_info as u64,
        "SecStaticCodeCopyPath" => sec_code_copy_path as u64,
        "SecStaticCodeCopyDesignatedRequirement" => sec_code_copy_designated as u64,
        "SecStaticCodeGetTypeID" => sec_static_get_type_id as u64,
        "SecRequirementCreateWithString" => sec_requirement_create as u64,
        "SecRequirementCreateWithData" => sec_requirement_create_data as u64,
        "SecRequirementCopyString" => sec_requirement_copy_string as u64,
        "SecRequirementCopyData" => sec_requirement_copy_data as u64,
        "SecRequirementGetTypeID" => sec_requirement_get_type_id as u64,
        "SecTaskCreateFromSelf" => sec_task_create_from_self as u64,
        "SecTaskCreateWithAuditToken" => sec_task_create_audit as u64,
        "SecTaskCopyValueForEntitlement" => sec_task_copy_value as u64,
        "SecTaskCopyValuesForEntitlements" => sec_task_copy_values as u64,
        "SecTaskCopySigningIdentifier" => sec_task_copy_identifier as u64,
        "SecTaskGetCodeSignStatus" => sec_task_get_status as u64,
        "SecTaskGetTypeID" => sec_task_get_type_id as u64,
        "SecAccessCreate" => sec_access_create as u64,
        "SecAccessCopyACLList" => sec_access_copy_acl as u64,
        "SessionGetInfo" => session_get_info as u64,
        "SecAccessControlCreateWithFlags" => sec_access_control_create as u64,
        "SecACLCopyContents" => sec_acl_copy_contents as u64,
        "SecACLSetContents" => sec_acl_set_contents as u64,
        "AuthorizationCreate" => auth_create as u64,
        "AuthorizationCopyRights" => auth_copy_rights as u64,
        "AuthorizationCopyInfo" => auth_copy_info as u64,
        "AuthorizationExecuteWithPrivileges" => auth_exec_priv as u64,
        "AuthorizationFree" => auth_free as u64,
        "AuthorizationFreeItemSet" => auth_free_item_set as u64,
        "AuthorizationRightGet" => auth_right_get as u64,
        "AuthorizationRightSet" => auth_right_set as u64,
        "AuthorizationRightRemove" => auth_right_remove as u64,
        "SecCodeSignerCreate" => sec_code_signer_create as u64,
        "SecCodeSignerAddSignature" => sec_code_signer_add_sig as u64,
        "SecCodeSignerAddSignatureWithErrors" => sec_code_signer_add_sig_err as u64,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn running_app_is_host_trusted_and_fakes_stay_unimplemented() {
        let mut code = std::ptr::null();
        assert_eq!(unsafe { sec_code_copy_self(0, &mut code) }, 0);
        assert_eq!(unsafe { sec_code_check(code, 0, std::ptr::null()) }, 0);
        let mut info = std::ptr::null();
        assert_eq!(unsafe { sec_code_copy_signing_info(code, 0, &mut info) }, 0);
        let key = cf::str_new("ObuntuHostTrusted");
        assert_eq!(cf::as_bool(cf::dict_get(info, key)), Some(true));
        cf::drop_cf(key);
        let task = unsafe { sec_task_create_from_self(std::ptr::null()) };
        assert!(!task.is_null());
        assert_ne!(unsafe { sec_task_get_status(task) } & 0x1, 0);
        let missing = cf::str_new("com.example.not-set");
        assert!(unsafe { sec_task_copy_value(task, missing, std::ptr::null_mut()) }.is_null());
        cf::drop_cf(missing);
        // Apple signature emission and SecurityAgent Authorization* resolve cleanly and refuse/return error rather than aborting.
        assert!(lookup("SecCodeSignerCreate").is_some());
        assert!(lookup("AuthorizationCreate").is_some());
        let mut signer = 1 as CFTypeRef;
        assert_eq!(unsafe { sec_code_signer_create(std::ptr::null(), 0, &mut signer) }, ERR_SEC_UNIMPLEMENTED);
        assert!(signer.is_null());
        let mut auth = 1 as *mut c_void;
        assert_eq!(unsafe { auth_create(std::ptr::null(), std::ptr::null(), 0, &mut auth) }, ERR_AUTH_DENIED);
        assert!(auth.is_null());
        cf::drop_cf(info);
        cf::drop_cf(code);
        cf::drop_cf(task);
    }

    #[test]
    fn code_directory_and_requirement_evaluation_work() {
        let mut cd = vec![0u8; 96];
        cd[0..4].copy_from_slice(&0xfade0c02u32.to_be_bytes());
        cd[4..8].copy_from_slice(&(96u32).to_be_bytes());
        cd[8..12].copy_from_slice(&0x0002_0400u32.to_be_bytes()); // version 2.4
        cd[12..16].copy_from_slice(&0x0001_0000u32.to_be_bytes()); // runtime
        cd[20..24].copy_from_slice(&(52u32).to_be_bytes()); // identOffset
        cd[36] = 32;
        cd[37] = 2; // SHA-256
        cd[48..52].copy_from_slice(&(74u32).to_be_bytes()); // teamOffset
        cd[52..73].copy_from_slice(b"com.spotify.client.ui");
        cd[73] = 0;
        cd[74..84].copy_from_slice(b"2FNC3A47ZF");
        cd[84] = 0;

        let parsed = parse_code_directory_blob(&cd).expect("parse CS_CodeDirectory");
        assert_eq!(parsed.identifier.as_deref(), Some("com.spotify.client.ui"));
        assert_eq!(parsed.team_id.as_deref(), Some("2FNC3A47ZF"));
        assert_eq!(parsed.flags, 0x10000);
        assert!(parsed.cdhash.is_some());

        assert!(eval_requirement(
            "identifier \"com.spotify.client.ui\" and anchor apple generic and certificate leaf[subject.OU] = \"2FNC3A47ZF\"",
            &parsed
        ));
        assert!(!eval_requirement("identifier \"com.other.app\"", &parsed));
        assert!(!eval_requirement("certificate leaf[subject.OU] = \"WRONGTEAM0\"", &parsed));
    }

    #[test]
    fn entitlements_blob_parses() {
        let xml = br#"<?xml version="1.0"?><plist version="1.0"><dict><key>com.example.net</key><true/></dict></plist>"#;
        let mut blob = Vec::new();
        blob.extend_from_slice(&0xfade7171u32.to_be_bytes());
        blob.extend_from_slice(&((xml.len() + 8) as u32).to_be_bytes());
        blob.extend_from_slice(xml);
        let got = {
            let magic = u32be(&blob, 0);
            assert_eq!(magic, 0xfade7171);
            blob[8..].to_vec()
        };
        let v = cf::plist_cf(&got).expect("plist");
        let k = cf::str_new("com.example.net");
        assert_eq!(cf::as_bool(cf::dict_get(v, k)), Some(true));
        cf::drop_cf(k);
        cf::drop_cf(v);
    }
}
