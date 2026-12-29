//! Access descriptions: `SecAccessControl`, and the classic `SecAccess`, `SecACL` and
//! `SecTrustedApplication` objects.
//!
//! These hold what an app says about who may use an item. The Secret Service has no
//! per-application access lists, so nothing here restricts a stored item; an access control
//! that would need the user's presence makes `SecItemAdd` fail instead.

use crate::cf::{self, CFRef, Dict};
use crate::object::{self, Kind};
use crate::status;
use std::ffi::{c_char, CStr};

const ANY_AUTHORIZATION: &str = "ACLAuthorizationAny";

pub extern "C" fn sec_access_control_get_type_id() -> usize {
    Kind::AccessControl.type_id()
}

pub extern "C" fn sec_access_control_create_with_flags(_allocator: CFRef, protection: CFRef, flags: u64, error: *mut CFRef) -> CFRef {
    if !error.is_null() {
        unsafe { *error = std::ptr::null() };
    }
    if protection.is_null() {
        cf::set_error(error, status::PARAM as i64, "SecAccessControlCreateWithFlags needs a protection class");
        return std::ptr::null();
    }
    let object = object::new(Kind::AccessControl);
    object.set("protection", protection).put("flags", cf::number(flags as i64));
    object.0
}

fn acl(applications: CFRef, description: CFRef, prompt: u16) -> CFRef {
    let object = object::new(Kind::Acl);
    object.put("prompt", cf::number(prompt as i64));
    if !applications.is_null() {
        object.set("applications", applications);
    }
    if !description.is_null() {
        object.set("description", description);
    }
    object.0
}

pub extern "C" fn sec_access_get_type_id() -> usize {
    Kind::Access.type_id()
}

pub extern "C" fn sec_acl_get_type_id() -> usize {
    Kind::Acl.type_id()
}

/// A new access object has one entry, for everything, naming the trusted applications.
pub extern "C" fn sec_access_create(description: CFRef, trusted: CFRef, out: *mut CFRef) -> i32 {
    if out.is_null() || description.is_null() {
        return status::PARAM;
    }
    let object = object::new(Kind::Access);
    object.put("entries", cf::array_owned(vec![acl(trusted, description, 0)]));
    unsafe { *out = object.0 };
    status::SUCCESS
}

fn entries(access: CFRef) -> Option<Vec<CFRef>> {
    cf::read_array(object::field(access, Kind::Access, "entries"))
}

pub extern "C" fn sec_access_copy_acl_list(access: CFRef, out: *mut CFRef) -> i32 {
    let (Some(entries), false) = (entries(access), out.is_null()) else { return status::PARAM };
    unsafe { *out = cf::array(&entries) };
    status::SUCCESS
}

/// The entries covering an authorization; every entry here covers all of them.
pub extern "C" fn sec_access_copy_matching_acl_list(access: CFRef, authorization: CFRef) -> CFRef {
    let Some(entries) = entries(access) else { return std::ptr::null() };
    let known = cf::read_string(authorization).is_some_and(|a| a == ANY_AUTHORIZATION || a.starts_with("ACLAuthorization"));
    if known { cf::array(&entries) } else { std::ptr::null() }
}

pub extern "C" fn sec_acl_copy_contents(entry: CFRef, applications: *mut CFRef, description: *mut CFRef, prompt: *mut u16) -> i32 {
    if !object::is(entry, Kind::Acl) {
        return status::PARAM;
    }
    cf::give(applications, cf::retain(object::field(entry, Kind::Acl, "applications")));
    cf::give(description, cf::retain(object::field(entry, Kind::Acl, "description")));
    if !prompt.is_null() {
        unsafe { *prompt = cf::read_number(object::field(entry, Kind::Acl, "prompt")).unwrap_or(0) as u16 };
    }
    status::SUCCESS
}

pub extern "C" fn sec_acl_set_contents(entry: CFRef, applications: CFRef, description: CFRef, prompt: u16) -> i32 {
    if !object::is(entry, Kind::Acl) {
        return status::PARAM;
    }
    let object = Dict(entry);
    object.put("prompt", cf::number(prompt as i64));
    // A null list means any application.
    for (name, value) in [("applications", applications), ("description", description)] {
        if value.is_null() {
            let key = cf::string(name);
            obuntu_abi_darwin::cf_extra::cf_dictionary_remove_value(entry as *mut _, key);
            cf::release(key);
        } else {
            object.set(name, value);
        }
    }
    status::SUCCESS
}

pub extern "C" fn sec_trusted_application_get_type_id() -> usize {
    Kind::TrustedApplication.type_id()
}

fn trusted_application(data: &[u8], out: *mut CFRef) -> i32 {
    let object = object::new(Kind::TrustedApplication);
    object.put("data", cf::data(data));
    unsafe { *out = object.0 };
    status::SUCCESS
}

/// A null path means the calling application.
pub extern "C" fn sec_trusted_application_create_from_path(path: *const c_char, out: *mut CFRef) -> i32 {
    if out.is_null() {
        return status::PARAM;
    }
    let path = if path.is_null() {
        crate::codesign::code::main_executable().into_os_string().into_encoded_bytes()
    } else {
        unsafe { CStr::from_ptr(path) }.to_bytes().to_vec()
    };
    trusted_application(&path, out)
}

pub extern "C" fn sec_trusted_application_create_from_requirement(description: *const c_char, requirement: CFRef, out: *mut CFRef) -> i32 {
    let blob = object::bytes(requirement, Kind::Requirement, "data");
    let (Some(blob), false) = (blob, out.is_null() || description.is_null()) else { return status::PARAM };
    let mut data = unsafe { CStr::from_ptr(description) }.to_bytes_with_nul().to_vec();
    data.extend(blob);
    trusted_application(&data, out)
}

pub extern "C" fn sec_trusted_application_copy_data(application: CFRef, out: *mut CFRef) -> i32 {
    let (Some(data), false) = (object::bytes(application, Kind::TrustedApplication, "data"), out.is_null()) else { return status::PARAM };
    unsafe { *out = cf::data(&data) };
    status::SUCCESS
}

pub extern "C" fn sec_trusted_application_set_data(application: CFRef, data: CFRef) -> i32 {
    if !object::is(application, Kind::TrustedApplication) || cf::read_data(data).is_none() {
        return status::PARAM;
    }
    Dict(application).set("data", data);
    status::SUCCESS
}
