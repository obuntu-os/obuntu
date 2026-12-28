//! Foundation's variadic functions and methods.

use crate::collections::{dedup_retained_items, ArrayPayload, DictPayload};
use crate::format::{format, separators_of, Separators};
use crate::payload::{alloc_with_payload, get_class, set_payload};
use crate::strings::{append_to_mutable, nsstring_from_str, nsstring_to_string, StringPayload};
use obuntu_abi_darwin::cf_extra::new_cf_string_from_str;
use obuntu_abi_darwin::sysctl::{cf_release, cf_string_append};
use obuntu_abi_objc::runtime::{is_known_objc_class, objc_msgSend, objc_retain, ObjcClass};
use obuntu_abi_objc::selector::intern_sel;
use obuntu_abi_objc::variadic::{EntryFrame, VaArgs, VaListX64};
use obuntu_abi_objc::variadic_entry;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Mutex;

fn object(v: u64) -> *mut c_void {
    v as *mut c_void
}
/// The format string `fmt` with its arguments.
fn text(fmt: u64, args: &mut VaArgs, locale: Option<Separators>) -> String {
    format(&nsstring_to_string(object(fmt)).unwrap_or_default(), args, locale)
}
fn locale(l: u64) -> Option<Separators> {
    (l != 0).then(|| separators_of(object(l)))
}

/// The object a class method makes of its class, or an `init…` method makes of its receiver.
fn build<T: 'static>(receiver: u64, payload: T) -> u64 {
    if is_known_objc_class(receiver as usize) {
        return alloc_with_payload(receiver as *const ObjcClass, payload) as u64;
    }
    if set_payload(object(receiver), payload) { receiver } else { 0 }
}
fn string(receiver: u64, text: String) -> u64 {
    build(receiver, StringPayload::new(text))
}

// [receiver, selector, format, …]
extern "C-unwind" fn with_format(f: &EntryFrame) -> u64 {
    string(f.gp[0], text(f.gp[2], &mut VaArgs::of_message(f, 3), None))
}
// [NSString, selector, format, …]: with the user's separators.
extern "C-unwind" fn localized_with_format(f: &EntryFrame) -> u64 {
    let current = objc_msgSend(object(get_class("NSLocale") as u64), intern_sel("currentLocale"), 0, 0, 0, 0);
    string(f.gp[0], text(f.gp[2], &mut VaArgs::of_message(f, 3), locale(current as u64)))
}
// [string, selector, format, locale, …]
extern "C-unwind" fn with_format_locale(f: &EntryFrame) -> u64 {
    string(f.gp[0], text(f.gp[2], &mut VaArgs::of_message(f, 4), locale(f.gp[3])))
}
// [string, selector, format, va_list]
extern "C-unwind" fn with_format_arguments(f: &EntryFrame) -> u64 {
    let mut args = unsafe { VaArgs::in_message_va_list(f.gp[3] as *const c_void) };
    string(f.gp[0], text(f.gp[2], &mut args, None))
}
// [string, selector, format, locale, va_list]
extern "C-unwind" fn with_format_locale_arguments(f: &EntryFrame) -> u64 {
    let mut args = unsafe { VaArgs::in_message_va_list(f.gp[4] as *const c_void) };
    string(f.gp[0], text(f.gp[2], &mut args, locale(f.gp[3])))
}
extern "C-unwind" fn appending_format(f: &EntryFrame) -> u64 {
    let mut s = nsstring_to_string(object(f.gp[0])).unwrap_or_default();
    s += &text(f.gp[2], &mut VaArgs::of_message(f, 3), None);
    nsstring_from_str(&s) as u64
}
extern "C-unwind" fn append_format(f: &EntryFrame) -> u64 {
    append_to_mutable(object(f.gp[0]), &text(f.gp[2], &mut VaArgs::of_message(f, 3), None));
    0
}

fn raise(name: u64, reason: &str) -> u64 {
    let name = nsstring_to_string(object(name)).unwrap_or_else(|| "NSGenericException".into());
    crate::extras::raise(&name, reason);
    0
}
// [NSException, selector, name, format, …]
extern "C-unwind" fn raise_format(f: &EntryFrame) -> u64 {
    raise(f.gp[2], &text(f.gp[3], &mut VaArgs::of_message(f, 4), None))
}
extern "C-unwind" fn raise_format_arguments(f: &EntryFrame) -> u64 {
    let mut args = unsafe { VaArgs::in_message_va_list(f.gp[4] as *const c_void) };
    raise(f.gp[2], &text(f.gp[3], &mut args, None))
}

/// Objects up to nil, the first of them a named argument.
fn objects(f: &EntryFrame) -> Vec<*mut c_void> {
    if f.gp[2] == 0 {
        return Vec::new();
    }
    let mut v = vec![object(f.gp[2])];
    v.extend(VaArgs::of_message(f, 3).objects_to_nil());
    v
}
extern "C-unwind" fn array_of_objects(f: &EntryFrame) -> u64 {
    let items: Vec<usize> = objects(f).into_iter().map(|o| objc_retain(o) as usize).collect();
    build(f.gp[0], ArrayPayload(Mutex::new(items.into())))
}
extern "C-unwind" fn set_of_objects(f: &EntryFrame) -> u64 {
    build(f.gp[0], ArrayPayload(Mutex::new(dedup_retained_items(&objects(f)).into())))
}
extern "C-unwind" fn dictionary_of_objects_and_keys(f: &EntryFrame) -> u64 {
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    for pair in objects(f).chunks_exact(2) {
        let (value, key) = (pair[0], pair[1]);
        // The first value given for a key stays.
        if !pairs.iter().any(|&(k, _)| crate::payload::objc_objects_equal(k as *mut c_void, key)) {
            pairs.push((objc_retain(key) as usize, objc_retain(value) as usize));
        }
    }
    build(f.gp[0], DictPayload(Mutex::new(pairs.into())))
}

/// `NSDictionaryOfVariableBindings(a, b)`: the names as they are written, then what they stand for.
extern "C-unwind" fn dictionary_of_variables(f: &EntryFrame) -> u64 {
    let names = nsstring_to_string(object(f.gp[0])).unwrap_or_default();
    let mut values = vec![object(f.gp[1])];
    values.extend(VaArgs::after(f, 2).objects_to_nil());
    let pairs: Vec<(usize, usize)> = names.split(',').zip(values).filter(|p| !p.1.is_null()).map(|(n, v)| (nsstring_from_str(n.trim()) as usize, objc_retain(v) as usize)).collect();
    obuntu_abi_objc::dispatch::objc_autorelease(alloc_with_payload(get_class("NSDictionary"), DictPayload(Mutex::new(pairs.into())))) as u64
}
fn log(text: &str) -> u64 {
    eprintln!("[NSLog] {text}");
    0
}
extern "C-unwind" fn ns_log(f: &EntryFrame) -> u64 {
    log(&text(f.gp[0], &mut VaArgs::after(f, 1), None))
}
extern "C-unwind" fn ns_logv(f: &EntryFrame) -> u64 {
    log(&text(f.gp[0], &mut unsafe { VaArgs::in_va_list(f.gp[1] as *const VaListX64) }, None))
}

// (allocator, options, format, …); the options' locale entry is what separators come from.
extern "C-unwind" fn cf_string_with_format(f: &EntryFrame) -> u64 {
    cf_string(f, &mut VaArgs::after(f, 3))
}
extern "C-unwind" fn cf_string_with_format_arguments(f: &EntryFrame) -> u64 {
    cf_string(f, &mut unsafe { VaArgs::in_va_list(f.gp[3] as *const VaListX64) })
}
fn cf_string(f: &EntryFrame, args: &mut VaArgs) -> u64 {
    new_cf_string_from_str(&text(f.gp[2], args, None)) as u64
}
// (string, options, format, …)
extern "C-unwind" fn cf_append_format(f: &EntryFrame) -> u64 {
    cf_append(f, &mut VaArgs::after(f, 3))
}
extern "C-unwind" fn cf_append_format_arguments(f: &EntryFrame) -> u64 {
    cf_append(f, &mut unsafe { VaArgs::in_va_list(f.gp[3] as *const VaListX64) })
}
fn cf_append(f: &EntryFrame, args: &mut VaArgs) -> u64 {
    let text = text(f.gp[2], args, None);
    // It may just as well be an `NSMutableString`.
    append_to_mutable(object(f.gp[0]), &text);
    let more = new_cf_string_from_str(&text);
    cf_string_append(object(f.gp[0]), more);
    cf_release(more);
    0
}

macro_rules! entries {
    ($($entry:ident = $body:ident,)*) => { $( variadic_entry!($entry, $body); )* };
}
entries! {
    e_with_format = with_format,
    e_localized = localized_with_format,
    e_with_format_locale = with_format_locale,
    e_with_format_arguments = with_format_arguments,
    e_with_format_locale_arguments = with_format_locale_arguments,
    e_appending_format = appending_format,
    e_append_format = append_format,
    e_raise_format = raise_format,
    e_raise_format_arguments = raise_format_arguments,
    e_array = array_of_objects,
    e_set = set_of_objects,
    e_dictionary = dictionary_of_objects_and_keys,
    e_variables = dictionary_of_variables,
    e_ns_log = ns_log,
    e_ns_logv = ns_logv,
    e_cf_string = cf_string_with_format,
    e_cf_string_arguments = cf_string_with_format_arguments,
    e_cf_append = cf_append_format,
    e_cf_append_arguments = cf_append_format_arguments,
}

pub fn register() {
    use crate::payload::{add_class_method, add_method};
    let (string, array, set, dictionary) = (get_class("NSString"), get_class("NSArray"), get_class("NSSet"), get_class("NSDictionary"));
    type Entry = unsafe extern "C-unwind" fn();
    let on_class = |c: *const ObjcClass, sel, e: Entry| add_class_method(c as *mut ObjcClass, sel, e as *const c_void);
    let on_instance = |c: *const ObjcClass, sel, e: Entry| add_method(c as *mut ObjcClass, sel, e as *const c_void);
    on_class(string, "stringWithFormat:", e_with_format);
    on_class(string, "localizedStringWithFormat:", e_localized);
    on_instance(string, "initWithFormat:", e_with_format);
    on_instance(string, "initWithFormat:locale:", e_with_format_locale);
    on_instance(string, "initWithFormat:arguments:", e_with_format_arguments);
    on_instance(string, "initWithFormat:locale:arguments:", e_with_format_locale_arguments);
    on_instance(string, "stringByAppendingFormat:", e_appending_format);
    on_instance(get_class("NSMutableString"), "appendFormat:", e_append_format);
    on_class(get_class("NSException"), "raise:format:", e_raise_format);
    on_class(get_class("NSException"), "raise:format:arguments:", e_raise_format_arguments);
    for (class, sel, init, e) in [
        (array, "arrayWithObjects:", "initWithObjects:", e_array as Entry),
        (set, "setWithObjects:", "initWithObjects:", e_set),
        (dictionary, "dictionaryWithObjectsAndKeys:", "initWithObjectsAndKeys:", e_dictionary),
    ] {
        on_class(class, sel, e);
        on_instance(class, init, e);
    }
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    for (name, e) in [
        ("_NSLog", e_ns_log as unsafe extern "C-unwind" fn()),
        ("_NSLogv", e_ns_logv),
        ("__NSDictionaryOfVariableBindings", e_variables),
        ("_CFStringCreateWithFormat", e_cf_string),
        ("_CFStringCreateWithFormatAndArguments", e_cf_string_arguments),
        ("_CFStringAppendFormat", e_cf_append),
        ("_CFStringAppendFormatAndArguments", e_cf_append_arguments),
    ] {
        syms.insert(name, e as *const () as usize);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collections::{nsarray_to_vec, nsdict_from_pairs};
    use obuntu_abi_objc::dispatch::objc_msgSend_x64_trampoline;

    /// `objc_msgSend` as compiled code calls it.
    fn send() -> unsafe extern "C-unwind" fn(*mut c_void, *const std::ffi::c_char, ...) -> *mut c_void {
        unsafe { std::mem::transmute(objc_msgSend_x64_trampoline as *const ()) }
    }
    fn class(name: &str) -> *mut c_void {
        crate::init_foundation_classes();
        get_class(name) as *mut c_void
    }

    #[test]
    fn methods_take_any_number_of_arguments() {
        let s = |t: &str| nsstring_from_str(t);
        let string = class("NSString");
        let made = unsafe {
            send()(string, intern_sel("stringWithFormat:"), s("%@ %d %.2f %d %d %g %d %@"), s("a"), 1i32, 2.5f64, 3i32, 4i32, 0.125f64, 5i32, s("end"))
        };
        assert_eq!(nsstring_to_string(made).as_deref(), Some("a 1 2.50 3 4 0.125 5 end"));
        let items: Vec<_> = (0..14).map(|i| s(&i.to_string())).collect();
        let i = &items;
        let array = unsafe {
            send()(class("NSArray"), intern_sel("arrayWithObjects:"), i[0], i[1], i[2], i[3], i[4], i[5], i[6], i[7], i[8], i[9], i[10], i[11], i[12], i[13], 0usize)
        };
        assert_eq!(nsarray_to_vec(array), Some(items.clone()));
        let empty = unsafe { send()(class("NSArray"), intern_sel("arrayWithObjects:"), 0usize) };
        assert_eq!(nsarray_to_vec(empty), Some(Vec::new()));
        let dictionary = unsafe {
            send()(class("NSMutableDictionary"), intern_sel("dictionaryWithObjectsAndKeys:"), i[0], s("k"), i[1], s("l"), i[2], s("m"), 0usize)
        };
        let same = nsdict_from_pairs(vec![(s("k"), i[0]), (s("l"), i[1]), (s("m"), i[2])]);
        assert!(crate::payload::objc_objects_equal(dictionary, same));
    }

    #[test]
    fn core_foundation_formats_and_appends() {
        let mut syms = HashMap::new();
        register_symbols(&mut syms);
        crate::init_foundation_classes();
        type Variadic = unsafe extern "C" fn(*mut c_void, usize, *mut c_void, ...) -> *mut c_void;
        let create: Variadic = unsafe { std::mem::transmute(syms["_CFStringCreateWithFormat"]) };
        let append: Variadic = unsafe { std::mem::transmute(syms["_CFStringAppendFormat"]) };
        let s = unsafe { create(std::ptr::null_mut(), 0, nsstring_from_str("%.1f/%d"), 1.5f64, 7i32) };
        unsafe { append(s, 0, nsstring_from_str(" %s"), c"more".as_ptr()) };
        assert_eq!(nsstring_to_string(s).as_deref(), Some("1.5/7 more"));
    }
}
