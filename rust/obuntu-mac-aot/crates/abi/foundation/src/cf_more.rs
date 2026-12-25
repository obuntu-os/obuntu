//! More of Core Foundation over the same methods of Foundation: bundles, what formatters are set
//! to, bookmarks, and collections that Foundation has no class for.

use crate::support::*;
use crate::toll_free::Ref;
use obuntu_abi_darwin::guest_call::call_c;
use std::collections::HashMap;

fn at(o: Ref, m: &str, a: &[usize]) -> Id {
    if o.is_null() { NIL } else { send(o as Id, m, a) }
}
/// For functions that say Create or Copy, whose result is the caller's to release.
fn given(o: Id) -> Id {
    objc_retain(o)
}
fn said(s: Ref) -> String {
    string(s as Id).unwrap_or_default()
}
fn new(name: &str) -> Id {
    send(send(class(name), "alloc", &[]), "init", &[])
}

// ---------------------------------------------------------------- Bundles

extern "C" fn plug_ins(b: Ref) -> Id {
    given(at(b, "builtInPlugInsURL", &[]))
}
extern "C" fn private_frameworks(b: Ref) -> Id {
    given(at(b, "privateFrameworksURL", &[]))
}
extern "C" fn shared_frameworks(b: Ref) -> Id {
    given(at(b, "sharedFrameworksURL", &[]))
}
extern "C" fn shared_support(b: Ref) -> Id {
    given(at(b, "sharedSupportURL", &[]))
}
extern "C" fn support_files(b: Ref) -> Id {
    given(at(at(b, "bundleURL", &[]), "URLByAppendingPathComponent:isDirectory:", &[text("Contents") as usize, 1]))
}
/// The same object each time, which is not the caller's to release.
extern "C" fn bundle_with_identifier(id: Ref) -> Id {
    static KNOWN: std::sync::Mutex<Vec<(String, usize)>> = std::sync::Mutex::new(Vec::new());
    let Some(id) = string(id as Id) else { return NIL };
    let main = obuntu_abi_darwin::cf::cf_bundle_get_main_bundle();
    if string(obuntu_abi_darwin::cf_extra::cf_bundle_get_identifier(main) as Id).as_deref() == Some(id.as_str()) {
        return main;
    }
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(k) = known.iter().find(|k| k.0 == id) {
        return k.1 as Id;
    }
    let Some((path, _)) = crate::system::bundle_of_id(&id) else { return NIL };
    let made = obuntu_abi_darwin::cf_extra::cf_bundle_at(path);
    known.push((id, made as usize));
    made
}
extern "C" fn all_bundles() -> Id {
    // As with the function itself, the list is not the caller's.
    send(class("NSBundle"), "allBundles", &[])
}
extern "C" fn load_with_error(b: Ref, error: *mut Id) -> bool {
    let done = asks(b as Id, "loadAndReturnError:", &[error as usize]);
    if !done && !error.is_null() {
        // SAFETY: the caller's variable, set by the method.
        objc_retain(unsafe { *error });
    }
    done
}
fn code(s: &str) -> u32 {
    let b = s.as_bytes();
    if b.len() == 4 { u32::from_be_bytes([b[0], b[1], b[2], b[3]]) } else { u32::from_be_bytes(*b"????") }
}
/// The four-letter kind and maker of a bundle in a folder; false if there is none.
extern "C" fn package_info(url: Ref, kind: *mut u32, maker: *mut u32) -> bool {
    let b = send(class("NSBundle"), "bundleWithURL:", &[url as usize]);
    let info = at(b as Ref, "infoDictionary", &[]);
    if info.is_null() {
        return false;
    }
    for (key, to) in [("CFBundlePackageType", kind), ("CFBundleSignature", maker)] {
        if !to.is_null() {
            // SAFETY: the caller's variables.
            unsafe { *to = code(&said(at(info as Ref, "objectForKey:", &[text(key) as usize]))) };
        }
    }
    true
}

// ---------------------------------------------------------------- Locales, formatters, calendars

extern "C" fn first_weekday(c: Ref) -> isize {
    at(c, "firstWeekday", &[]) as isize
}
extern "C" fn display_name(l: Ref, key: Ref, value: Ref) -> Id {
    given(at(l, "displayNameForKey:value:", &[key as usize, value as usize]))
}

/// What the method for a property is called: `kCFNumberFormatterMaxFractionDigits` is
/// `maximumFractionDigits`.
fn property(prefix: &str, key: Ref) -> Option<String> {
    let k = said(key);
    let k = k.strip_prefix(prefix)?.trim_end_matches("Key");
    Some(match k {
        "MaxFractionDigits" => "maximumFractionDigits".into(),
        "MinFractionDigits" => "minimumFractionDigits".into(),
        "MaxIntegerDigits" => "maximumIntegerDigits".into(),
        "MinIntegerDigits" => "minimumIntegerDigits".into(),
        "MaxSignificantDigits" => "maximumSignificantDigits".into(),
        "MinSignificantDigits" => "minimumSignificantDigits".into(),
        "UseSignificantDigits" => "usesSignificantDigits".into(),
        "UseGroupingSeparator" => "usesGroupingSeparator".into(),
        "IsLenient" => "lenient".into(),
        "NaNSymbol" => "notANumberSymbol".into(),
        "InfinitySymbol" => "positiveInfinitySymbol".into(),
        "ZeroSymbol" => "zeroSymbol".into(),
        "InternationalCurrencySymbol" => "internationalCurrencySymbol".into(),
        "DefaultFormat" => if prefix == NUMBER { "positiveFormat" } else { "dateFormat" }.into(),
        "PMSymbol" | "AMSymbol" => k.into(),
        "CalendarName" => "calendar".into(),
        _ => {
            let mut c = k.chars();
            c.next()?.to_lowercase().chain(c).collect()
        }
    })
}
const NUMBER: &str = "kCFNumberFormatter";
const DATE: &str = "kCFDateFormatter";

fn get_property(prefix: &str, f: Ref, key: Ref) -> Id {
    let Some(name) = property(prefix, key) else { return NIL };
    if !responds(f as Id, &name) {
        return NIL;
    }
    given(at(f, "valueForKey:", &[text(&name) as usize]))
}
fn set_property(prefix: &str, f: Ref, key: Ref, value: Ref) {
    if let Some(name) = property(prefix, key) {
        at(f, "setValue:forKey:", &[value as usize, text(&name) as usize]);
    }
}
extern "C" fn number_property(f: Ref, key: Ref) -> Id {
    get_property(NUMBER, f, key)
}
extern "C" fn set_number_property(f: Ref, key: Ref, value: Ref) {
    set_property(NUMBER, f, key, value);
}
extern "C" fn date_property(f: Ref, key: Ref) -> Id {
    get_property(DATE, f, key)
}
extern "C" fn set_date_property(f: Ref, key: Ref, value: Ref) {
    set_property(DATE, f, key, value);
}
extern "C" fn formatter_locale(f: Ref) -> Id {
    at(f, "locale", &[])
}

// ---------------------------------------------------------------- Preferences, addresses, texts

/// Methods that give an error give one that is not the caller's, and functions one that is.
fn keep_error(result: Id, error: *mut Id) -> Id {
    if result.is_null() && !error.is_null() {
        // SAFETY: the caller's variable, set by the method.
        objc_retain(unsafe { *error });
    }
    given(result)
}
extern "C" fn url_properties(url: Ref, keys: Ref, error: *mut Id) -> Id {
    keep_error(at(url, "resourceValuesForKeys:error:", &[keys as usize, error as usize]), error)
}
extern "C" fn url_reachable(url: Ref, error: *mut Id) -> bool {
    let there = asks(url as Id, "checkResourceIsReachableAndReturnError:", &[error as usize]);
    if !there && !error.is_null() {
        // SAFETY: as above.
        objc_retain(unsafe { *error });
    }
    there
}
extern "C" fn bookmark(_: Ref, url: Ref, options: usize, keys: Ref, base: Ref, error: *mut Id) -> Id {
    let m = "bookmarkDataWithOptions:includingResourceValuesForKeys:relativeToURL:error:";
    keep_error(at(url, m, &[options, keys as usize, base as usize, error as usize]), error)
}
extern "C" fn from_bookmark(_: Ref, data: Ref, options: usize, base: Ref, _keys: Ref, stale: *mut bool, error: *mut Id) -> Id {
    let m = "URLByResolvingBookmarkData:options:relativeToURL:bookmarkDataIsStale:error:";
    keep_error(send(class("NSURL"), m, &[data as usize, options, base as usize, stale as usize, error as usize]), error)
}
extern "C" fn bookmark_in_file(_: Ref, url: Ref, error: *mut Id) -> Id {
    keep_error(send(class("NSURL"), "bookmarkDataWithContentsOfURL:error:", &[url as usize, error as usize]), error)
}
extern "C" fn file_path_url(_: Ref, url: Ref, _: *mut Id) -> Id {
    given(at(url, "filePathURL", &[]))
}
/// A mutable text that begins as the caller's characters. It keeps its own copy of them.
extern "C" fn text_from_units(_: Ref, units: *const u16, n: isize, _room: isize, _: Ref) -> Id {
    // SAFETY: the caller's characters.
    let u = if units.is_null() { &[] } else { unsafe { std::slice::from_raw_parts(units, n.max(0) as usize) } };
    let s = send(class("NSMutableString"), "stringWithString:", &[text(&String::from_utf16_lossy(u)) as usize]);
    given(s)
}
extern "C" fn encoding_said(e: u32) -> Id {
    send(class("NSString"), "localizedNameOfStringEncoding:", &[crate::cf_api::to_ns_encoding(e)])
}

// ---------------------------------------------------------------- Heaps

pub const HEAP_TYPE: usize = 241;
const HEAP: &str = "__NSCFBinaryHeap";

#[derive(Default)]
struct Heap {
    /// The least first; the rest in order too, which costs little for the sizes programs keep.
    all: Vec<usize>,
    retain: usize,
    release: usize,
    compare: usize,
    context: usize,
}
impl Drop for Heap {
    fn drop(&mut self) {
        if self.release != 0 {
            self.all.iter().for_each(|&v| {
                call_c(self.release, &[0, v as u64]);
            });
        }
    }
}
extern "C" fn heap_new(_: Ref, _room: isize, calls: *const [usize; 5], compare_context: *const [usize; 5]) -> Id {
    // SAFETY: the caller's structures: version, retain, release, description, compare; and version, info.
    let c = if calls.is_null() { [0; 5] } else { unsafe { *calls } };
    let context = if compare_context.is_null() { 0 } else { unsafe { (*compare_context)[1] } };
    objc_retain(make(class(HEAP), Heap { all: Vec::new(), retain: c[1], release: c[2], compare: c[4], context }))
}
fn heap_order(h: &Heap, a: usize, b: usize) -> isize {
    if h.compare == 0 { (a > b) as isize - (a < b) as isize } else { call_c(h.compare, &[a as u64, b as u64, h.context as u64]) as i32 as isize }
}
fn heap_view(h: Id) -> Heap {
    // The program's comparison runs without the heap being held.
    with::<Heap, _>(h, |h| Heap { all: h.all.clone(), retain: h.retain, release: 0, compare: h.compare, context: h.context })
}
extern "C" fn heap_add(h: Id, v: usize) {
    let view = heap_view(h);
    let v = if view.retain != 0 { call_c(view.retain, &[0, v as u64]) as usize } else { v };
    let place = view.all.partition_point(|&o| heap_order(&view, o, v) <= 0);
    with::<Heap, _>(h, |h| h.all.insert(place.min(h.all.len()), v));
}
extern "C" fn heap_count(h: Id) -> isize {
    with::<Heap, _>(h, |h| h.all.len() as isize)
}
extern "C" fn heap_least(h: Id) -> usize {
    with::<Heap, _>(h, |h| h.all.first().copied().unwrap_or(0))
}
extern "C" fn heap_least_if(h: Id, out: *mut usize) -> bool {
    let v = with::<Heap, _>(h, |h| h.all.first().copied());
    if let (Some(v), false) = (v, out.is_null()) {
        // SAFETY: the caller's variable.
        unsafe { *out = v };
    }
    v.is_some()
}
extern "C" fn heap_remove_least(h: Id) {
    let gone = with::<Heap, _>(h, |h| (!h.all.is_empty()).then(|| (h.release, h.all.remove(0))));
    if let Some((release, v)) = gone.filter(|g| g.0 != 0) {
        call_c(release, &[0, v as u64]);
    }
}
extern "C" fn heap_clear(h: Id) {
    while heap_count(h) > 0 {
        heap_remove_least(h);
    }
}
extern "C" fn heap_has(h: Id, v: usize) -> bool {
    let view = heap_view(h);
    view.all.iter().any(|&o| heap_order(&view, o, v) == 0)
}
extern "C" fn heap_values(h: Id, out: *mut usize) {
    let all = with::<Heap, _>(h, |h| h.all.clone());
    // SAFETY: the caller's room for as many as there are.
    unsafe { std::ptr::copy_nonoverlapping(all.as_ptr(), out, all.len()) };
}
extern "C" fn heap_each(h: Id, f: usize, context: usize) {
    for v in with::<Heap, _>(h, |h| h.all.clone()) {
        call_c(f, &[v as u64, context as u64]);
    }
}
extern "C" fn heap_type() -> usize {
    HEAP_TYPE
}

// ---------------------------------------------------------------- The system's version

extern "C" fn system_version() -> Id {
    use obuntu_abi_darwin::os_identity as os;
    let d = new("NSMutableDictionary");
    let say = [("ProductBuildVersion", os::MACOS_BUILD), ("ProductName", "macOS"), ("ProductUserVisibleVersion", os::MACOS_VERSION_STRING), ("ProductVersion", os::MACOS_VERSION_STRING)];
    for (key, value) in say {
        send(d, "setObject:forKey:", &[text(value) as usize, text(key) as usize]);
    }
    d
}
/// The address of a constant that holds a string.
fn constant(s: &str) -> usize {
    Box::into_raw(Box::new(objc_retain(text(s)))) as usize
}

/// Copies its keys instead of keeping them.
extern "C" fn copy_key(_: Ref, key: Ref) -> Ref {
    at(key, "copy", &[]) as Ref
}
fn string_keys() -> usize {
    use obuntu_abi_darwin::cf_extra::{CfDictionaryKeyCallBacks as Calls, K_CF_TYPE_DICT_KEY_CALLBACKS as USUAL};
    let calls = Calls { version: 0, retain: Some(copy_key), release: USUAL.release, copy_description: USUAL.copy_description, equal: USUAL.equal, hash: USUAL.hash };
    Box::into_raw(Box::new(calls)) as usize
}

pub fn init() {
    define::<Heap>(HEAP, "NSObject");
    crate::toll_free::add_type(HEAP, HEAP_TYPE);
    crate::cf_socket::init();
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    crate::cf_socket::register(syms);
    let all: &[(&'static str, P)] = &[
        ("_CFBundleCopyBuiltInPlugInsURL", plug_ins as P),
        ("_CFBundleCopyPrivateFrameworksURL", private_frameworks as P),
        ("_CFBundleCopySharedFrameworksURL", shared_frameworks as P),
        ("_CFBundleCopySharedSupportURL", shared_support as P),
        ("_CFBundleCopySupportFilesDirectoryURL", support_files as P),
        ("_CFBundleGetAllBundles", all_bundles as P),
        ("_CFBundleGetBundleWithIdentifier", bundle_with_identifier as P),
        ("_CFBundleLoadExecutableAndReturnError", load_with_error as P),
        ("_CFBundleGetPackageInfoInDirectory", package_info as P),
        ("_CFCalendarGetFirstWeekday", first_weekday as P),
        ("_CFLocaleCopyDisplayNameForPropertyValue", display_name as P),
        ("_CFNumberFormatterCopyProperty", number_property as P),
        ("_CFNumberFormatterSetProperty", set_number_property as P),
        ("_CFNumberFormatterGetLocale", formatter_locale as P),
        ("_CFDateFormatterCopyProperty", date_property as P),
        ("_CFDateFormatterSetProperty", set_date_property as P),
        ("_CFDateFormatterGetLocale", formatter_locale as P),
        ("_CFURLCopyResourcePropertiesForKeys", url_properties as P),
        ("_CFURLResourceIsReachable", url_reachable as P),
        ("_CFURLCreateBookmarkData", bookmark as P),
        ("_CFURLCreateByResolvingBookmarkData", from_bookmark as P),
        ("_CFURLCreateBookmarkDataFromFile", bookmark_in_file as P),
        ("_CFURLCreateFilePathURL", file_path_url as P),
        ("_CFStringCreateMutableWithExternalCharactersNoCopy", text_from_units as P),
        ("_CFStringGetNameOfEncoding", encoding_said as P),
        ("_CFBinaryHeapCreate", heap_new as P),
        ("_CFBinaryHeapAddValue", heap_add as P),
        ("_CFBinaryHeapGetCount", heap_count as P),
        ("_CFBinaryHeapGetMinimum", heap_least as P),
        ("_CFBinaryHeapGetMinimumIfPresent", heap_least_if as P),
        ("_CFBinaryHeapRemoveMinimumValue", heap_remove_least as P),
        ("_CFBinaryHeapRemoveAllValues", heap_clear as P),
        ("_CFBinaryHeapContainsValue", heap_has as P),
        ("_CFBinaryHeapGetValues", heap_values as P),
        ("_CFBinaryHeapApplyFunction", heap_each as P),
        ("_CFBinaryHeapGetTypeID", heap_type as P),
        ("__CFCopySystemVersionDictionary", system_version as P),
    ];
    syms.extend(all.iter().map(|&(n, f)| (n, f as usize)));
    syms.extend([
        ("__kCFSystemVersionBuildVersionKey", constant("ProductBuildVersion")),
        ("__kCFSystemVersionProductNameKey", constant("ProductName")),
        ("__kCFSystemVersionProductVersionKey", constant("ProductVersion")),
        ("__kCFSystemVersionProductVersionExtraKey", constant("ProductVersionExtra")),
        ("__kCFBundleNumericVersionKey", constant("CFBundleNumericVersion")),
        ("_kCFCopyStringDictionaryKeyCallBacks", string_keys()),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::c_void;

    #[test]
    fn a_heap_gives_the_least_first() {
        crate::init_foundation_classes();
        extern "C" fn by_number(a: usize, b: usize, _: usize) -> i32 {
            a.cmp(&b) as i32
        }
        let h = heap_new(std::ptr::null(), 0, &[0, 0, 0, 0, by_number as *const () as usize], std::ptr::null());
        for v in [5, 1, 4, 1, 3] {
            heap_add(h, v);
        }
        let mut out = Vec::new();
        let mut v = 0;
        while heap_least_if(h, &mut v) {
            out.push(v);
            heap_remove_least(h);
        }
        assert_eq!(out, [1, 1, 3, 4, 5]);
        assert_eq!(heap_count(h), 0);
    }

    #[test]
    fn formatters_say_and_take_what_they_are_set_to() {
        crate::init_foundation_classes();
        let f = new("NSNumberFormatter");
        let two = send(class("NSNumber"), "numberWithInteger:", &[2]);
        set_number_property(f, text("kCFNumberFormatterMaxFractionDigits"), two);
        assert_eq!(send(f, "maximumFractionDigits", &[]) as usize, 2);
        assert_eq!(send(number_property(f, text("kCFNumberFormatterMaxFractionDigits")), "integerValue", &[]) as usize, 2);
        assert!(number_property(f, text("kCFNumberFormatterNoSuchThing")).is_null());
        let v = system_version();
        assert_eq!(said(at(v, "objectForKey:", &[text("ProductName") as usize])), "macOS");
    }

    #[test]
    fn a_socket_tells_its_run_loop_what_arrives() {
        use std::io::Write as _;
        use std::os::fd::IntoRawFd as _;
        use std::sync::Mutex;
        crate::init_foundation_classes();
        static GOT: Mutex<Vec<u8>> = Mutex::new(Vec::new());
        extern "C" fn news(_: Id, what: usize, _: Ref, data: Ref, _: usize) {
            const DATA: usize = 3;
            assert_eq!(what, DATA);
            GOT.lock().unwrap().extend(crate::values::nsdata_to_vec(data as Id).unwrap_or_default());
        }
        let (mut here, there) = std::os::unix::net::UnixStream::pair().unwrap();
        let mut syms = HashMap::new();
        crate::cf_socket::register(&mut syms);
        // SAFETY: the functions of those names.
        unsafe {
            let create: extern "C" fn(Ref, i32, usize, usize, Ref) -> Id = std::mem::transmute(syms["_CFSocketCreateWithNative"]);
            let source: extern "C" fn(Ref, Id, isize) -> *mut c_void = std::mem::transmute(syms["_CFSocketCreateRunLoopSource"]);
            let end: extern "C" fn(Id) = std::mem::transmute(syms["_CFSocketInvalidate"]);
            let s = create(std::ptr::null(), there.into_raw_fd(), 3, news as *const () as usize, std::ptr::null());
            let r = source(std::ptr::null(), s, 0);
            use obuntu_abi_darwin::runloop as rl;
            let mode = text("kCFRunLoopDefaultMode");
            rl::cf_runloop_add_source(rl::cf_runloop_get_current(), r, mode);
            for word in ["one ", "two"] {
                here.write_all(word.as_bytes()).unwrap();
                rl::cf_runloop_run_in_mode(mode, 1.0, true);
            }
            assert_eq!(*GOT.lock().unwrap(), b"one two");
            end(s);
        }
    }
}
