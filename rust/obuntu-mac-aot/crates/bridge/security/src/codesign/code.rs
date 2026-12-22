//! `SecCode`, `SecStaticCode`, `SecRequirement` and `SecTask`.

use super::requirement::{self, Expr};
use super::signature::{self, Bundle, CodeInfo, APPLE_ROOT};
use crate::certificate;
use crate::cf::{self, CFRef, Dict};
use crate::object::{self, Kind};
use crate::status;
use obuntu_abi_darwin::cf as darwin_cf;
use std::path::{Path, PathBuf};

// `SecCSFlags` of `SecCodeCopySigningInformation`.
const SIGNING_INFORMATION: u32 = 1 << 1;
const DYNAMIC_INFORMATION: u32 = 1 << 3;
/// `kSecCodeStatusValid`.
const STATUS_VALID: u32 = 1;

/// The executable of the app this process runs: the main bundle's, as the loader set it.
pub fn main_executable() -> PathBuf {
    let bundle = darwin_cf::cf_bundle_get_main_bundle();
    let url = darwin_cf::cf_bundle_copy_bundle_url(bundle);
    let mut buf = [0u8; 4096];
    let found = darwin_cf::cf_url_get_fs_rep(url, true, buf.as_mut_ptr(), buf.len() as isize);
    cf::release(url);
    let end = buf.iter().position(|&b| b == 0).unwrap_or(0);
    let path = PathBuf::from(String::from_utf8_lossy(&buf[..end]).into_owned());
    match Bundle::at(&path) {
        Some(bundle) if found => bundle.executable,
        _ => std::env::current_exe().unwrap_or(path),
    }
}

/// The name keychain items are filed under: team identifier, else signing or bundle
/// identifier, else the executable's name.
pub fn application_owner() -> String {
    let executable = main_executable();
    if let Ok((bundle, info)) = signature::inspect(&executable) {
        if let Some(team) = info.team {
            return team;
        }
        if bundle.contents.is_some() {
            return info.identifier;
        }
    }
    let identifier = Bundle::at(&executable).and_then(|b| b.info()).and_then(|i| i.as_dict()?.get("CFBundleIdentifier").cloned());
    match identifier {
        Some(obuntu_macho::PlistValue::String(s)) => s,
        _ => executable.file_name().map_or_else(|| "unknown".into(), |n| n.to_string_lossy().into_owned()),
    }
}

/// The roots a signing chain may end at. Tests add their own authority.
fn anchors() -> Vec<[u8; 32]> {
    #[cfg(test)]
    if let Some(extra) = *tests::EXTRA_ANCHOR.lock().unwrap_or_else(|e| e.into_inner()) {
        return vec![APPLE_ROOT, extra];
    }
    vec![APPLE_ROOT]
}

fn code_object(kind: Kind, path: &Path) -> CFRef {
    let object = object::new(kind);
    object.put("path", cf::string(&path.to_string_lossy()));
    object.0
}

fn path_of(code: CFRef) -> Option<PathBuf> {
    let text = object::text(code, Kind::Code, "path").or_else(|| object::text(code, Kind::StaticCode, "path"))?;
    Some(PathBuf::from(text))
}

fn requirement_object(expr: &Expr) -> CFRef {
    let Some(blob) = requirement::encode(expr) else { return std::ptr::null() };
    let object = object::new(Kind::Requirement);
    object.put("data", cf::data(&blob));
    object.0
}

fn requirement_of(object: CFRef) -> Option<Expr> {
    requirement::decode(&object::bytes(object, Kind::Requirement, "data")?)
}

fn file_path(value: CFRef) -> Option<PathBuf> {
    let mut buf = [0u8; 4096];
    if let Some(text) = cf::read_string(value) {
        return Some(PathBuf::from(text));
    }
    if value.is_null() || !darwin_cf::cf_url_get_fs_rep(value, true, buf.as_mut_ptr(), buf.len() as isize) {
        return None;
    }
    let end = buf.iter().position(|&b| b == 0)?;
    Some(PathBuf::from(String::from_utf8_lossy(&buf[..end]).into_owned()))
}

// --- Type identifiers ---

pub extern "C" fn sec_code_get_type_id() -> usize {
    Kind::Code.type_id()
}

pub extern "C" fn sec_static_code_get_type_id() -> usize {
    Kind::StaticCode.type_id()
}

pub extern "C" fn sec_requirement_get_type_id() -> usize {
    Kind::Requirement.type_id()
}

pub extern "C" fn sec_task_get_type_id() -> usize {
    Kind::Task.type_id()
}

// --- Finding code ---

pub extern "C" fn sec_code_copy_self(_flags: u32, out: *mut CFRef) -> i32 {
    if out.is_null() {
        return status::PARAM;
    }
    unsafe { *out = code_object(Kind::Code, &main_executable()) };
    status::SUCCESS
}

/// The executable of a running process: ours, or a Mac executable named on its command line.
fn executable_of_process(pid: i32) -> Option<PathBuf> {
    if pid == std::process::id() as i32 {
        return Some(main_executable());
    }
    let command = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    command
        .split(|&b| b == 0)
        .map(|a| PathBuf::from(String::from_utf8_lossy(a).into_owned()))
        .find(|p| p.to_string_lossy().contains("/Contents/MacOS/") && p.is_file())
}

/// The process of `kSecGuestAttributePid` or `kSecGuestAttributeAudit` (whose sixth word is
/// the process identifier).
fn guest_pid(attributes: CFRef) -> Option<i32> {
    let audit = cf::read_data(cf::get(attributes, "audit"));
    let from_audit = audit.and_then(|a| Some(i32::from_le_bytes(a.get(20..24)?.try_into().ok()?)));
    from_audit.or_else(|| i32::try_from(cf::read_number(cf::get(attributes, "pid"))?).ok()).filter(|&p| p > 0)
}

pub extern "C" fn sec_code_copy_guest_with_attributes(_host: CFRef, attributes: CFRef, _flags: u32, out: *mut CFRef) -> i32 {
    if out.is_null() {
        return status::PARAM;
    }
    unsafe { *out = std::ptr::null() };
    let Some(pid) = guest_pid(attributes) else { return status::CS_NOT_A_HOST };
    let Some(path) = executable_of_process(pid) else { return status::CS_NO_SUCH_CODE };
    unsafe { *out = code_object(Kind::Code, &path) };
    status::SUCCESS
}

pub extern "C" fn sec_static_code_create_with_path(path: CFRef, _flags: u32, out: *mut CFRef) -> i32 {
    if out.is_null() {
        return status::PARAM;
    }
    unsafe { *out = std::ptr::null() };
    let Some(path) = file_path(path) else { return status::PARAM };
    if Bundle::at(&path).is_none() {
        return status::CS_STATIC_CODE_NOT_FOUND;
    }
    unsafe { *out = code_object(Kind::StaticCode, &path) };
    status::SUCCESS
}

pub extern "C" fn sec_static_code_create_with_path_and_attributes(path: CFRef, flags: u32, _attributes: CFRef, out: *mut CFRef) -> i32 {
    sec_static_code_create_with_path(path, flags, out)
}

pub extern "C" fn sec_code_copy_static_code(code: CFRef, _flags: u32, out: *mut CFRef) -> i32 {
    let (Some(path), false) = (path_of(code), out.is_null()) else { return status::PARAM };
    unsafe { *out = code_object(Kind::StaticCode, &path) };
    status::SUCCESS
}

pub extern "C" fn sec_code_copy_path(code: CFRef, _flags: u32, out: *mut CFRef) -> i32 {
    let (Some(path), false) = (path_of(code), out.is_null()) else { return status::PARAM };
    let root = Bundle::at(&path).map_or(path, |b| b.root);
    unsafe { *out = cf::url(&root.to_string_lossy()) };
    status::SUCCESS
}

// --- Validity ---

/// Verifies the code and, if there is one, that it satisfies the requirement.
fn check(path: &Path, running: bool, flags: u32, required: Option<&Expr>) -> Result<(), i32> {
    let info = if running { signature::verify_running(path, &anchors())? } else { signature::verify(path, &anchors(), flags)? };
    if let Some(expr) = required {
        if !requirement::evaluate(expr, &info).map_err(|_| status::CS_REQ_UNSUPPORTED)? {
            return Err(status::CS_REQ_FAILED);
        }
    }
    Ok(())
}

pub extern "C" fn sec_code_check_validity_with_errors(code: CFRef, flags: u32, requirement: CFRef, error: *mut CFRef) -> i32 {
    if !error.is_null() {
        unsafe { *error = std::ptr::null() };
    }
    let run = || -> Result<(), i32> {
        let path = path_of(code).ok_or(status::PARAM)?;
        let required = if requirement.is_null() { None } else { Some(requirement_of(requirement).ok_or(status::CS_REQ_INVALID)?) };
        check(&path, object::is(code, Kind::Code), flags, required.as_ref())
    };
    match run() {
        Ok(()) => status::SUCCESS,
        Err(code) => {
            cf::set_error(error, code as i64, &status::message(code));
            code
        }
    }
}

pub extern "C" fn sec_code_check_validity(code: CFRef, flags: u32, requirement: CFRef) -> i32 {
    sec_code_check_validity_with_errors(code, flags, requirement, std::ptr::null_mut())
}

// --- Information ---

fn entitlements_dictionary(info: &CodeInfo) -> CFRef {
    info.entitlements.as_ref().map_or_else(|| Dict::new().0, cf::plist)
}

fn signing_information(path: &Path, flags: u32) -> Result<CFRef, i32> {
    // Certificates are reported only for a signature that verifies.
    let verified = signature::verify_running(path, &anchors()).ok();
    let (bundle, info) = match signature::inspect(path) {
        Ok((bundle, info)) => (bundle, verified.clone().unwrap_or(info)),
        Err(status::CS_UNSIGNED) => {
            let bundle = Bundle::at(path).ok_or(status::CS_STATIC_CODE_NOT_FOUND)?;
            let d = Dict::new();
            d.put("main-executable", cf::url(&bundle.executable.to_string_lossy()));
            return Ok(d.0);
        }
        Err(e) => return Err(e),
    };
    let d = Dict::new();
    d.put("identifier", cf::string(&info.identifier))
        .put("main-executable", cf::url(&bundle.executable.to_string_lossy()))
        .put("flags", cf::number(info.flags as i64))
        .put("format", cf::string(if bundle.contents.is_some() { "bundle with Mach-O" } else { "Mach-O" }));
    if let Some(hash) = info.cdhashes.first() {
        d.put("unique", cf::data(hash));
    }
    if let Some(team) = &info.team {
        d.put("teamid", cf::string(team));
    }
    if let Some(list) = &info.info {
        d.put("info-plist", cf::plist(list));
    }
    if let Some(xml) = &info.entitlements_xml {
        d.put("entitlements", cf::data(xml));
        d.put("entitlements-dict", entitlements_dictionary(&info));
    }
    if flags & SIGNING_INFORMATION != 0 && !info.certificates.is_empty() {
        d.put("certificates", cf::array_owned(info.certificates.iter().filter_map(|c| certificate::object(c)).collect()));
    }
    if flags & DYNAMIC_INFORMATION != 0 {
        d.put("status", cf::number(if verified.is_some() { STATUS_VALID as i64 } else { 0 }));
    }
    Ok(d.0)
}

pub extern "C" fn sec_code_copy_signing_information(code: CFRef, flags: u32, out: *mut CFRef) -> i32 {
    if out.is_null() {
        return status::PARAM;
    }
    unsafe { *out = std::ptr::null() };
    let Some(path) = path_of(code) else { return status::PARAM };
    match signing_information(&path, flags) {
        Ok(d) => {
            unsafe { *out = d };
            status::SUCCESS
        }
        Err(e) => e,
    }
}

pub extern "C" fn sec_code_copy_designated_requirement(code: CFRef, _flags: u32, out: *mut CFRef) -> i32 {
    if out.is_null() {
        return status::PARAM;
    }
    unsafe { *out = std::ptr::null() };
    let Some(path) = path_of(code) else { return status::PARAM };
    let info = match signature::verify_running(&path, &anchors()) {
        Ok(info) => info,
        Err(e) => return e,
    };
    let embedded = info.requirements.as_deref().and_then(requirement::designated).and_then(requirement::decode);
    let Some(expr) = embedded.or_else(|| requirement::designated_for(&info)) else { return status::CS_REQ_UNSUPPORTED };
    unsafe { *out = requirement_object(&expr) };
    status::SUCCESS
}

// --- Requirements ---

fn give_requirement(expr: Option<Expr>, out: *mut CFRef, failure: i32) -> i32 {
    if out.is_null() {
        return status::PARAM;
    }
    let object = expr.map_or(std::ptr::null(), |e| requirement_object(&e));
    unsafe { *out = object };
    if object.is_null() { failure } else { status::SUCCESS }
}

pub extern "C" fn sec_requirement_create_with_string(text: CFRef, _flags: u32, out: *mut CFRef) -> i32 {
    let expr = cf::read_string(text).and_then(|t| requirement::parse(&t));
    give_requirement(expr, out, status::CS_REQ_INVALID)
}

pub extern "C" fn sec_requirement_create_with_string_and_errors(text: CFRef, flags: u32, error: *mut CFRef, out: *mut CFRef) -> i32 {
    let result = sec_requirement_create_with_string(text, flags, out);
    if !error.is_null() {
        unsafe { *error = std::ptr::null() };
        if result != status::SUCCESS {
            cf::set_error(error, result as i64, &status::message(result));
        }
    }
    result
}

pub extern "C" fn sec_requirement_create_with_data(data: CFRef, _flags: u32, out: *mut CFRef) -> i32 {
    let expr = cf::read_data(data).and_then(|d| requirement::decode(&d));
    give_requirement(expr, out, status::CS_REQ_UNSUPPORTED)
}

pub extern "C" fn sec_requirement_copy_string(object: CFRef, _flags: u32, out: *mut CFRef) -> i32 {
    let (Some(expr), false) = (requirement_of(object), out.is_null()) else { return status::PARAM };
    unsafe { *out = cf::string(&requirement::text(&expr)) };
    status::SUCCESS
}

pub extern "C" fn sec_requirement_copy_data(object: CFRef, _flags: u32, out: *mut CFRef) -> i32 {
    let (Some(blob), false) = (object::bytes(object, Kind::Requirement, "data"), out.is_null()) else { return status::PARAM };
    unsafe { *out = cf::data(&blob) };
    status::SUCCESS
}

// --- Tasks ---

pub(crate) fn task(path: &Path) -> CFRef {
    code_object(Kind::Task, path)
}

pub extern "C" fn sec_task_create_from_self(_allocator: CFRef) -> CFRef {
    task(&main_executable())
}

fn task_info(task: CFRef) -> Option<CodeInfo> {
    let path = PathBuf::from(object::text(task, Kind::Task, "path")?);
    signature::inspect(&path).ok().map(|(_, info)| info)
}

/// Entitlements of a task whose signature verifies; `None` leaves them unclaimed.
fn entitlements_of(task: CFRef) -> Result<CFRef, i32> {
    let path = PathBuf::from(object::text(task, Kind::Task, "path").ok_or(status::PARAM)?);
    let info = signature::verify_running(&path, &anchors())?;
    Ok(entitlements_dictionary(&info))
}

pub extern "C" fn sec_task_copy_value_for_entitlement(task: CFRef, entitlement: CFRef, error: *mut CFRef) -> CFRef {
    if !error.is_null() {
        unsafe { *error = std::ptr::null() };
    }
    let Some(name) = cf::read_string(entitlement) else { return std::ptr::null() };
    match entitlements_of(task) {
        Ok(all) => {
            let value = cf::retain(cf::get(all, &name));
            cf::release(all);
            value
        }
        Err(code) => {
            cf::set_error(error, code as i64, &status::message(code));
            std::ptr::null()
        }
    }
}

pub extern "C" fn sec_task_copy_values_for_entitlements(task: CFRef, entitlements: CFRef, error: *mut CFRef) -> CFRef {
    if !error.is_null() {
        unsafe { *error = std::ptr::null() };
    }
    let names: Vec<String> = cf::read_array(entitlements).unwrap_or_default().into_iter().filter_map(cf::read_string).collect();
    match entitlements_of(task) {
        Ok(all) => {
            let d = Dict::new();
            for name in names {
                let value = cf::get(all, &name);
                if !value.is_null() {
                    d.set(&name, value);
                }
            }
            cf::release(all);
            d.0
        }
        Err(code) => {
            cf::set_error(error, code as i64, &status::message(code));
            std::ptr::null()
        }
    }
}

pub extern "C" fn sec_task_copy_signing_identifier(task: CFRef, error: *mut CFRef) -> CFRef {
    if !error.is_null() {
        unsafe { *error = std::ptr::null() };
    }
    match task_info(task) {
        Some(info) => cf::string(&info.identifier),
        None => {
            cf::set_error(error, status::CS_UNSIGNED as i64, &status::message(status::CS_UNSIGNED));
            std::ptr::null()
        }
    }
}

/// `CS_VALID` with the signature's flags, or 0 for code that does not verify.
pub extern "C" fn sec_task_get_code_sign_status(task: CFRef) -> u32 {
    let Some(path) = object::text(task, Kind::Task, "path") else { return 0 };
    signature::verify_running(Path::new(&path), &anchors()).map_or(0, |info| STATUS_VALID | info.flags)
}

#[cfg(test)]
pub(crate) mod tests {
    /// The SHA-256 of a test authority trusted while its test runs.
    pub static EXTRA_ANCHOR: std::sync::Mutex<Option<[u8; 32]>> = std::sync::Mutex::new(None);
}
