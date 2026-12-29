//! `NSPropertyListSerialization`, and collections saving themselves as property lists.

use crate::collections::{nsarray_to_vec, nsdict_to_pairs, plist_value_to_objc};
use crate::extras::nserror_new;
use crate::payload::{add_class_method, add_method, get_class};
use crate::strings::nsstring_to_string;
use crate::url_date::{nsdate_time_interval_since_ref, nsurl_to_path};
use crate::values::{nsdata_from_bytes, nsdata_to_vec, nsnumber_to_val, NumberVal};
use obuntu_abi_objc::dispatch::objc_autorelease;
use obuntu_abi_objc::runtime::{objc_msgSend, ObjcClass};
use obuntu_abi_objc::selector::intern_sel;
use obuntu_macho::plist::{parse_plist, write_binary, write_xml, PlistValue};
use std::ffi::{c_char, c_void};

type Id = *mut c_void;
type Sel = *const c_char;

const XML: usize = 100;
const BINARY: usize = 200;
const READ_CORRUPT: isize = 3840;
const WRITE_INVALID: isize = 3851;
const WRITE_FAILED: isize = 512;

/// The property list `object` is, or what in it cannot be in one.
pub(crate) fn value_of(object: *const c_void) -> Result<PlistValue, String> {
    if object.is_null() {
        return Err("nil".into());
    }
    if let Some(s) = nsstring_to_string(object) {
        return Ok(PlistValue::String(s));
    }
    if let Some(n) = nsnumber_to_val(object) {
        return Ok(match n {
            NumberVal::Bool(b) => PlistValue::Bool(b),
            NumberVal::Int(v) => PlistValue::Integer(v),
            NumberVal::UInt(v) => PlistValue::Integer(i64::try_from(v).map_err(|_| format!("the number {v}"))?),
            NumberVal::Double(v) => PlistValue::Real(v),
        });
    }
    if let Some(d) = nsdata_to_vec(object) {
        return Ok(PlistValue::Data(d));
    }
    if let Some(d) = nsdate_time_interval_since_ref(object) {
        return Ok(PlistValue::Date(d));
    }
    if let Some(items) = nsarray_to_vec(object) {
        // A set can be read like an array, but is no property list.
        if obuntu_abi_objc::runtime::objc_opt_isKindOfClass(object, get_class("NSArray")) {
            return Ok(PlistValue::Array(items.into_iter().map(|i| value_of(i)).collect::<Result<_, _>>()?));
        }
    }
    if let Some(pairs) = nsdict_to_pairs(object) {
        let entry = |(k, v): (Id, Id)| Ok((nsstring_to_string(k).ok_or("a key that is not a string")?, value_of(v)?));
        return Ok(PlistValue::Dict(pairs.into_iter().map(entry).collect::<Result<_, String>>()?));
    }
    let class = obuntu_abi_objc::runtime::class_getName(obuntu_abi_objc::runtime::object_getClass(object));
    Err(format!("an object of class {}", unsafe { std::ffi::CStr::from_ptr(class) }.to_string_lossy()))
}

fn fail(error: *mut Id, code: isize, message: &str) {
    if !error.is_null() {
        unsafe { *error = objc_autorelease(nserror_new("NSCocoaErrorDomain", code, message)) };
    }
}

fn written(object: Id, format: usize) -> Result<Vec<u8>, String> {
    let value = value_of(object).map_err(|what| format!("Property list invalid for format: it contains {what}"))?;
    match format {
        XML => Ok(write_xml(&value).into_bytes()),
        BINARY => Ok(write_binary(&value)),
        _ => Err(format!("Property lists cannot be written in format {format}")),
    }
}

extern "C-unwind" fn data_with_list(_: Id, _: Sel, object: Id, format: usize, _options: usize, error: *mut Id) -> Id {
    match written(object, format) {
        Ok(bytes) => objc_autorelease(nsdata_from_bytes(&bytes)),
        Err(e) => {
            fail(error, WRITE_INVALID, &e);
            std::ptr::null_mut()
        }
    }
}
extern "C-unwind" fn is_valid(_: Id, _: Sel, object: Id, format: usize) -> bool {
    written(object, format).is_ok()
}

/// `object` with collections that can be changed, and with `leaves` strings and data too.
fn mutable(object: Id, leaves: bool) -> Id {
    let copy = |o: Id| objc_msgSend(o, intern_sel("mutableCopy"), 0, 0, 0, 0);
    let set = |o: Id, selector: &str, a: Id, b: usize| {
        objc_msgSend(o, intern_sel(selector), a as usize, b, 0, 0);
    };
    if let Some(items) = nsarray_to_vec(object) {
        let new = objc_msgSend(get_class("NSMutableArray") as Id, intern_sel("new"), 0, 0, 0, 0);
        items.into_iter().for_each(|i| set(new, "addObject:", mutable(i, leaves), 0));
        return new;
    }
    if let Some(pairs) = nsdict_to_pairs(object) {
        let new = objc_msgSend(get_class("NSMutableDictionary") as Id, intern_sel("new"), 0, 0, 0, 0);
        pairs.into_iter().for_each(|(k, v)| set(new, "setObject:forKey:", mutable(v, leaves), k as usize));
        return new;
    }
    if leaves && (nsstring_to_string(object).is_some() || nsdata_to_vec(object).is_some()) { copy(object) } else { object }
}

extern "C-unwind" fn list_with_data(_: Id, _: Sel, data: Id, options: usize, format: *mut usize, error: *mut Id) -> Id {
    let Some(bytes) = nsdata_to_vec(data) else {
        fail(error, READ_CORRUPT, "There is no data to read a property list from.");
        return std::ptr::null_mut();
    };
    match parse_plist(&bytes) {
        Ok(value) => {
            if !format.is_null() {
                unsafe { *format = if bytes.starts_with(b"bplist") { BINARY } else { XML } };
            }
            let object = plist_value_to_objc(&value);
            objc_autorelease(if options & 3 != 0 { mutable(object, options & 2 != 0) } else { object })
        }
        Err(e) => {
            fail(error, READ_CORRUPT, &e.to_string());
            std::ptr::null_mut()
        }
    }
}

/// Saves a collection as an XML property list. The file is replaced in one step.
fn save(object: Id, path: Option<String>, error: *mut Id) -> bool {
    let done = path.ok_or_else(|| (WRITE_FAILED, "There is no file to write to.".to_owned())).and_then(|path| {
        let bytes = written(object, XML).map_err(|e| (WRITE_INVALID, e))?;
        let part = format!("{path}.{}.part", std::process::id());
        std::fs::write(&part, bytes).and_then(|()| std::fs::rename(&part, &path)).map_err(|e| {
            let _ = std::fs::remove_file(&part);
            (WRITE_FAILED, e.to_string())
        })
    });
    if let Err((code, message)) = &done {
        fail(error, *code, message);
    }
    done.is_ok()
}
extern "C-unwind" fn write_to_url_error(this: Id, _: Sel, url: Id, error: *mut Id) -> bool {
    save(this, nsurl_to_path(url), error)
}
extern "C-unwind" fn write_to_url(this: Id, _: Sel, url: Id, _atomically: bool) -> bool {
    save(this, nsurl_to_path(url), std::ptr::null_mut())
}
extern "C-unwind" fn write_to_file(this: Id, _: Sel, path: Id, _atomically: bool) -> bool {
    save(this, nsstring_to_string(path), std::ptr::null_mut())
}

pub fn register() {
    let c = crate::payload::define_class::<()>("NSPropertyListSerialization", std::ptr::null());
    add_class_method(c, "dataWithPropertyList:format:options:error:", data_with_list as *const c_void);
    add_class_method(c, "propertyListWithData:options:format:error:", list_with_data as *const c_void);
    add_class_method(c, "propertyList:isValidForFormat:", is_valid as *const c_void);
    for class in ["NSArray", "NSDictionary"] {
        let c = get_class(class) as *mut ObjcClass;
        add_method(c, "writeToURL:error:", write_to_url_error as *const c_void);
        add_method(c, "writeToURL:atomically:", write_to_url as *const c_void);
        add_method(c, "writeToFile:atomically:", write_to_file as *const c_void);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collections::{nsarray_from_vec, nsdict_from_pairs};
    use crate::payload::objc_objects_equal;
    use crate::strings::nsstring_from_str as s;
    use crate::values::{nsnumber_bool, nsnumber_double, nsnumber_int};

    #[test]
    fn lists_come_back_as_they_were_written() {
        crate::init_foundation_classes();
        let c = get_class("NSPropertyListSerialization") as Id;
        let items = nsarray_from_vec(vec![nsnumber_int(-3), nsnumber_double(0.5), nsnumber_bool(true), nsdata_from_bytes(b"\0\x01")]);
        let list = nsdict_from_pairs(vec![(s("items"), items), (s("when"), crate::url_date::nsdate_from_reference(1000.0)), (s("é"), s("<&>"))]);
        for format in [XML, BINARY] {
            let mut error = std::ptr::null_mut();
            let data = data_with_list(c, std::ptr::null(), list, format, 0, &mut error);
            assert!(error.is_null() && !data.is_null());
            let mut found = 0;
            let back = list_with_data(c, std::ptr::null(), data, 1, &mut found, &mut error);
            assert_eq!(found, format);
            assert!(objc_objects_equal(list, back));
            // It was asked for collections that can be changed.
            objc_msgSend(back, intern_sel("removeObjectForKey:"), s("items") as usize, 0, 0, 0);
            assert_eq!(nsdict_to_pairs(back).unwrap().len(), 2);
        }
    }

    #[test]
    fn what_is_no_property_list_is_an_error() {
        crate::init_foundation_classes();
        let mut error = std::ptr::null_mut();
        let odd = nsarray_from_vec(vec![objc_msgSend(get_class("NSObject") as Id, intern_sel("new"), 0, 0, 0, 0)]);
        assert!(data_with_list(std::ptr::null_mut(), std::ptr::null(), odd, XML, 0, &mut error).is_null());
        assert!(!error.is_null());
        assert!(!write_to_file(odd, std::ptr::null(), s("/tmp/never-written.plist"), true));
    }
}
