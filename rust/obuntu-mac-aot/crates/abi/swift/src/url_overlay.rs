//! `URL`: a reference to the `NSURL` it is bridged to, never changed in place.
//!
//! Not provided: `URL.ParseStrategy`.

use crate::calendar_overlay::{class, give, give_string, send, string, text_of};
use crate::codable::enums;
use crate::conformance;
use crate::metadata::MetadataResponse;
use crate::rt::*;
use crate::swiftcc::SwiftFrame;
use obuntu_abi_foundation::url::{escape, unescape, url_data, url_object, UrlData};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::OnceLock;

const URL: &str = "10Foundation3URLV";
fn url() -> u64 {
    known_type(URL)
}
/// The URL at `p`.
pub(crate) fn at(p: u64) -> UrlData {
    url_data(rd64(p) as *const c_void).unwrap_or_default()
}
/// The one at `p` if there is any: an optional or an argument that may be nil.
fn maybe_at(p: u64) -> Option<UrlData> {
    if is_nil(url(), p) { None } else { Some(at(p)) }
}
fn result(f: &SwiftFrame, u: Option<UrlData>) {
    wr64(f.indirect, u.map_or(0, |u| url_object(u) as u64));
}
fn change(p: u64, f: impl FnOnce(UrlData) -> UrlData) {
    let old = rd64(p);
    wr64(p, url_object(f(at(p))) as u64);
    release(old);
}
/// The value of a type that is a kind of string, at `p`.
fn text_at(p: u64, ty: u64) -> String {
    if ty != known_type("SS") && ty != known_type("Ss") {
        fatal(&format!("a URL cannot be made with a {}", type_name(ty)));
    }
    crate::string_overlay::read_str_proto(p)
}

/// `URL.DirectoryHint`: a folder, not one, as the disk says, as a slash at the end says.
fn hint() -> u64 {
    static T: OnceLock<u64> = OnceLock::new();
    *T.get_or_init(|| {
        crate::foundation_overlay::foundation_types();
        enums::define(descriptor_of(url()), "DirectoryHint", "10Foundation3URLV13DirectoryHintO", &[], 4)
    })
}
extern "C" fn m_hint(_request: usize) -> MetadataResponse {
    MetadataResponse { value: hint() as *const c_void, state: 0 }
}
static CASES: [u32; 4] = [0, 1, 2, 3];
/// Whether a path is a folder, given a hint; `None` to ask the disk.
fn is_folder(hint_at: u64, path: &str) -> Option<bool> {
    match enum_case(hint(), hint_at) {
        0 => Some(true),
        1 => Some(false),
        2 => None,
        _ => Some(path.ends_with('/')),
    }
}
fn from_path(path: &str, folder: Option<bool>, base: Option<UrlData>) -> UrlData {
    match folder {
        Some(folder) => UrlData::file(path, folder, base),
        None => UrlData::file_as_found(path, base),
    }
}
fn directory(f: &SwiftFrame, which: u64) {
    let manager = send(class(c"NSFileManager"), "defaultManager", &[]);
    let all = send(manager, "URLsForDirectory:inDomains:", &[which, 1]);
    give(f, send(all, "firstObject", &[]));
}
/// `name=value` pairs of the `[URLQueryItem]` in `storage`.
fn queries(storage: u64) -> String {
    let keep = |b: u8| b.is_ascii_alphanumeric() || b"-._~!$'()*,;:@/?".contains(&b);
    let items = (0..rd64(storage + 16)).map(|i| rd64(storage + 32 + 8 * i));
    let one = |o: u64| {
        let name = escape(&text_of(send(o, "name", &[])).unwrap_or_default(), keep);
        text_of(send(o, "value", &[])).map_or(name.clone(), |v| format!("{name}={}", escape(&v, keep)))
    };
    items.map(one).collect::<Vec<_>>().join("&")
}
fn part(f: &mut SwiftFrame, message: &str) {
    let t = text_of(send(rd64(f.self_), message, &[]));
    give_string(f, t);
}
/// Runs a method whose last argument is an `NSError **`, throwing what it reports.
fn trying(f: &mut SwiftFrame, message: &str, arguments: &[u64]) -> u64 {
    let mut error = 0u64;
    let mut all = arguments.to_vec();
    all.push(&mut error as *mut u64 as u64);
    let object = if f.self_ == 0 { class(c"NSURL") } else { rd64(f.self_) };
    let r = send(object, message, &all);
    if error != 0 {
        f.error = retain(error);
    }
    r
}

macro_rules! functions {
    ($($entry:ident, $body:ident, [$($symbol:literal),*], |$f:ident| $e:expr;)*) => {
        $(
            extern "C" fn $body($f: &mut SwiftFrame) {
                $e
            }
            crate::swift_entry!($entry, $body);
        )*
        fn register_functions(syms: &mut HashMap<&'static str, usize>) {
            $($(syms.insert(concat!("_$s10Foundation3URLV", $symbol), crate::swift_entry_addr!($entry));)*)*
        }
    };
}
// self = &url
functions! {
    obuntu_aot_url_text, u_text, ["6stringACSgSSh_tcfC", "6stringACSgSS_tcfC"], |f| {
        let t = string(f, 0);
        result(f, if t.is_empty() { None } else { UrlData::new(&t, None) });
    };
    obuntu_aot_url_text_base, u_text_base, ["6string10relativeToACSgSSh_AFhtcfC"], |f| {
        let t = string(f, 0);
        result(f, if t.is_empty() { None } else { UrlData::new(&t, maybe_at(f.arg(2))) });
    };
    obuntu_aot_url_file, u_file, ["15fileURLWithPathACSSh_tcfC", "15fileURLWithPathACSS_tcfC"], |f| result(f, Some(UrlData::file_as_found(&string(f, 0), None)));
    obuntu_aot_url_file_folder, u_file_folder, ["15fileURLWithPath11isDirectoryACSSh_SbtcfC", "15fileURLWithPath11isDirectoryACSS_SbtcfC"], |f|
        result(f, Some(UrlData::file(&string(f, 0), f.arg(2) & 1 != 0, None)));
    obuntu_aot_url_file_base, u_file_base, ["15fileURLWithPath10relativeToACSSh_ACSghtcfC"], |f|
        result(f, Some(UrlData::file_as_found(&string(f, 0), maybe_at(f.arg(2)))));
    obuntu_aot_url_file_folder_base, u_file_folder_base, ["15fileURLWithPath11isDirectory10relativeToACSSh_SbACSghtcfC"], |f|
        result(f, Some(UrlData::file(&string(f, 0), f.arg(2) & 1 != 0, maybe_at(f.arg(3)))));
    obuntu_aot_url_file_hint, u_file_hint, ["8filePath13directoryHint10relativeToACSS_AC09DirectoryF0OACSgtcfC"], |f| {
        let t = string(f, 0);
        result(f, Some(from_path(&t, is_folder(f.arg(2), &t), maybe_at(f.arg(3)))));
        crate::heap::swift_bridgeObjectRelease(f.arg(1) as *mut _);
        destroy(optional_of(url()), f.arg(3));
    };
    obuntu_aot_url_for_dir, u_for_dir, ["3for2in14appropriateFor6createACSo21NSSearchPathDirectoryV_So0hI10DomainMaskVACSgSbtKcfC"], |f| {
        let dir = f.arg(0) as usize;
        let domain = f.arg(1) as usize;
        let approx_ptr = f.arg(2);
        let approx = if approx_ptr >= 0x1000 && !is_nil(url(), approx_ptr) {
            rd64(approx_ptr) as *const c_void
        } else {
            std::ptr::null()
        };
        let create = (f.arg(3) & 1) != 0;
        let mut error: *mut c_void = std::ptr::null_mut();
        let out = obuntu_abi_foundation::system::url_for_directory(dir, domain, approx, create, &mut error);
        if approx_ptr >= 0x1000 {
            destroy(optional_of(url()), approx_ptr);
        }
        if !out.is_null() {
            wr64(f.indirect, out as u64);
        } else if !error.is_null() {
            f.error = retain(error as u64);
        } else {
            let domain_str = obuntu_abi_foundation::strings::nsstring_from_str("NSCocoaErrorDomain") as u64;
            let err = send(class(c"NSError"), "errorWithDomain:code:userInfo:", &[domain_str, 4, 0]);
            f.error = retain(err);
        }
    };

    obuntu_aot_url_append_mut, u_append_mut, ["19appendPathComponentyySSF"], |f| change(f.self_, |u| u.appending(&string(f, 0), None));
    obuntu_aot_url_append_folder_mut, u_append_folder_mut, ["19appendPathComponent_11isDirectoryySS_SbtF"], |f|
        change(f.self_, |u| u.appending(&string(f, 0), Some(f.arg(2) & 1 != 0)));
    obuntu_aot_url_append, u_append, ["22appendingPathComponentyACSSF"], |f| result(f, Some(at(f.self_).appending(&string(f, 0), None)));
    obuntu_aot_url_append_folder, u_append_folder, ["22appendingPathComponent_11isDirectoryACSS_SbtF"], |f|
        result(f, Some(at(f.self_).appending(&string(f, 0), Some(f.arg(2) & 1 != 0))));
    // append(component:directoryHint:) and append(path:…): arg0 = &text, arg1 = &hint, arg2 = its type
    obuntu_aot_url_append_text_mut, u_append_text_mut, ["6append9component13directoryHintyx_AC09DirectoryF0OtSyRzlF", "6append4path13directoryHintyx_AC09DirectoryF0OtSyRzlF"], |f| {
        let t = text_at(f.arg(0), f.arg(2));
        change(f.self_, |u| u.appending(&t, is_folder(f.arg(1), &t)));
    };
    obuntu_aot_url_append_text, u_append_text, ["9appending9component13directoryHintACx_AC09DirectoryF0OtSyRzlF", "9appending4path13directoryHintACx_AC09DirectoryF0OtSyRzlF"], |f| {
        let t = text_at(f.arg(0), f.arg(2));
        result(f, Some(at(f.self_).appending(&t, is_folder(f.arg(1), &t))));
    };
    // appending(components:directoryHint:): arg0 = the array of texts
    obuntu_aot_url_append_all, u_append_all, ["9appending10components13directoryHintACxd_AC09DirectoryF0OtSyRzlF"], |f| {
        let (all, ty) = (f.arg(0), f.arg(2));
        let parts: Vec<String> = (0..rd64(all + 16)).map(|i| text_at(all + 32 + i * stride_of(ty) as u64, ty)).collect();
        let joined = parts.iter().map(|p| p.trim_matches('/')).collect::<Vec<_>>().join("/");
        result(f, Some(at(f.self_).appending(&joined, is_folder(f.arg(1), parts.last().map_or("", |p| p)))));
    };
    obuntu_aot_url_append_query, u_append_query, ["9appending10queryItemsACSayAA12URLQueryItemVG_tF"], |f| result(f, Some(at(f.self_).appending_query(&queries(f.arg(0)))));
    obuntu_aot_url_append_query_mut, u_append_query_mut, ["6append10queryItemsySayAA12URLQueryItemVG_tF"], |f| change(f.self_, |u| u.appending_query(&queries(f.arg(0))));
    obuntu_aot_url_delete_last, u_delete_last, ["25deletingLastPathComponentACyF"], |f| result(f, Some(at(f.self_).deleting_last()));
    obuntu_aot_url_delete_last_mut, u_delete_last_mut, ["23deleteLastPathComponentyyF"], |f| change(f.self_, |u| u.deleting_last());
    obuntu_aot_url_delete_ext, u_delete_ext, ["21deletingPathExtensionACyF"], |f| result(f, Some(at(f.self_).deleting_extension()));
    obuntu_aot_url_delete_ext_mut, u_delete_ext_mut, ["19deletePathExtensionyyF"], |f| change(f.self_, |u| u.deleting_extension());
    obuntu_aot_url_append_ext, u_append_ext, ["22appendingPathExtensionyACSSF"], |f| result(f, Some(at(f.self_).appending_extension(&string(f, 0))));
    obuntu_aot_url_append_ext_mut, u_append_ext_mut, ["19appendPathExtensionyySSF"], |f| change(f.self_, |u| u.appending_extension(&string(f, 0)));
    obuntu_aot_url_standard, u_standard, ["12standardizedACvg", "19standardizedFileURLACvg", "016standardizedFileB0ACvg"], |f| result(f, Some(at(f.self_).standardized()));
    obuntu_aot_url_standard_mut, u_standard_mut, ["11standardizeyyF"], |f| change(f.self_, |u| u.standardized());
    obuntu_aot_url_resolved, u_resolved, ["23resolvingSymlinksInPathACyF"], |f| give(f, send(rd64(f.self_), "URLByResolvingSymlinksInPath", &[]));
    obuntu_aot_url_absolute, u_absolute, ["11absoluteURLACvg", "08absoluteB0ACvg"], |f| give(f, send(rd64(f.self_), "absoluteURL", &[]));
    obuntu_aot_url_base, u_base, ["7baseURLACSgvg", "04baseB0ACSgvg"], |f| result(f, at(f.self_).base().cloned());

    obuntu_aot_url_forget, u_forget, ["25removeCachedResourceValue6forKeyySo013NSURLResourceH0a_tF"], |f| {
        send(rd64(f.self_), "removeCachedResourceValueForKey:", &[f.arg(0) as _]);
    };
    obuntu_aot_url_forget_all, u_forget_all, ["29removeAllCachedResourceValuesyyF"], |f| {
        send(rd64(f.self_), "removeAllCachedResourceValues", &[]);
    };
    obuntu_aot_url_apps, u_apps, ["20applicationDirectoryACvgZ"], |f| directory(f, 1);
    obuntu_aot_url_get_absolute, u_get_absolute, ["14absoluteStringSSvg"], |f| part(f, "absoluteString");
    obuntu_aot_url_get_relative, u_get_relative, ["14relativeStringSSvg"], |f| part(f, "relativeString");
    obuntu_aot_url_get_description, u_get_description, ["11descriptionSSvg", "16debugDescriptionSSvg"], |f| part(f, "description");
    obuntu_aot_url_get_last, u_get_last, ["17lastPathComponentSSvg"], |f| part(f, "lastPathComponent");
    obuntu_aot_url_get_ext, u_get_ext, ["13pathExtensionSSvg"], |f| part(f, "pathExtension");
    obuntu_aot_url_get_scheme, u_get_scheme, ["6schemeSSSgvg"], |f| part(f, "scheme");
    obuntu_aot_url_get_user, u_get_user, ["4userSSSgvg"], |f| part(f, "user");
    obuntu_aot_url_get_password, u_get_password, ["8passwordSSSgvg"], |f| part(f, "password");
    obuntu_aot_url_get_host, u_get_host, ["4hostSSSgvg"], |f| part(f, "host");
    obuntu_aot_url_get_query, u_get_query, ["5querySSSgvg"], |f| part(f, "query");
    obuntu_aot_url_get_fragment, u_get_fragment, ["8fragmentSSSgvg"], |f| part(f, "fragment");
    // These never are nil.
    obuntu_aot_url_get_path, u_get_path, ["4pathSSvg"], |f| {
        let t = at(f.self_).path().unwrap_or_default();
        give_string(f, Some(t));
    };
    obuntu_aot_url_get_relative_path, u_get_relative_path, ["12relativePathSSvg"], |f| {
        let t = text_of(send(rd64(f.self_), "relativePath", &[])).unwrap_or_default();
        give_string(f, Some(t));
    };
    obuntu_aot_url_get_path_as, u_get_path_as, ["4path14percentEncodedSSSb_tF"], |f| {
        let t = at(f.self_).escaped_path();
        give_string(f, Some(if f.arg(0) & 1 != 0 { t } else { unescape(&t).unwrap_or_default() }));
    };
    obuntu_aot_url_get_host_as, u_get_host_as, ["4host14percentEncodedSSSgSb_tF"], |f| {
        let t = text_of(send(rd64(f.self_), "host", &[]));
        let encode = f.arg(0) & 1 != 0;
        give_string(f, t.map(|t| if encode { escape(&t, |b| b.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=:[]".contains(&b)) } else { t }));
    };
    obuntu_aot_url_get_query_as, u_get_query_as, ["5query14percentEncodedSSSgSb_tF"], |f| {
        let t = text_of(send(rd64(f.self_), "query", &[]));
        let encoded = f.arg(0) & 1 != 0;
        give_string(f, if encoded { t } else { t.and_then(|t| unescape(&t)) });
    };
    obuntu_aot_url_get_port, u_get_port, ["4portSiSgvg"], |f| {
        let n = send(rd64(f.self_), "port", &[]);
        f.ret2(if n == 0 { 0 } else { send(n, "integerValue", &[]) }, (n == 0) as u64);
    };
    obuntu_aot_url_get_parts, u_get_parts, ["14pathComponentsSaySSGvg"], |f| f.ret1(crate::calendar_overlay::string_array(send(rd64(f.self_), "pathComponents", &[])));
    obuntu_aot_url_get_is_file, u_get_is_file, ["9isFileURLSbvg", "06isFileB0Sbvg"], |f| f.ret1(at(f.self_).is_file() as u64);
    obuntu_aot_url_get_is_folder, u_get_is_folder, ["16hasDirectoryPathSbvg"], |f| f.ret1(at(f.self_).is_folder() as u64);

    obuntu_aot_url_reachable, u_reachable, ["24checkResourceIsReachableSbyKF"], |f| {
        let r = trying(f, "checkResourceIsReachableAndReturnError:", &[]);
        f.ret1(r & 1);
    };
    obuntu_aot_url_start, u_start, ["36startAccessingSecurityScopedResourceSbyF"], |f| f.ret1(at(f.self_).is_file() as u64);
    obuntu_aot_url_stop, u_stop, ["35stopAccessingSecurityScopedResourceyyF"], |_f| ();
    // withUnsafeFileSystemRepresentation(_:): arg0-1 = the function, arg2 = its result's type
    obuntu_aot_url_with_path, u_with_path, ["34withUnsafeFileSystemRepresentationyxxSPys4Int8VGSgKXEKlF"], |f| {
        let path = std::ffi::CString::new(at(f.self_).path().unwrap_or_default()).unwrap_or_default();
        f.error = call(f.arg(0), f.arg(1), f.indirect, &[path.as_ptr() as u64]).error;
    };
    obuntu_aot_url_bookmark, u_bookmark, ["12bookmarkData7options30includingResourceValuesForKeys10relativeToAA0D0VSo28NSURLBookmarkCreationOptionsV_ShySo16NSURLResourceKeyaGSgACSgtKF"], |f| {
        let d = trying(f, "bookmarkDataWithOptions:includingResourceValuesForKeys:relativeToURL:error:", &[f.arg(0), 0, 0]);
        let mut words = [0u64; 2];
        if d != 0 {
            crate::from_objc::bridge(d, known_type("10Foundation4DataV"), words.as_mut_ptr() as u64);
        }
        f.ret2(words[0], words[1]);
    };
    // init(resolvingBookmarkData:options:relativeTo:bookmarkDataIsStale:): arg0-1 = the data
    obuntu_aot_url_from_bookmark, u_from_bookmark, ["21resolvingBookmarkData7options10relativeTo08bookmarkE7IsStaleAcA0E0Vh_So30NSURLBookmarkResolutionOptionsVACSghSbztKcfC"], |f| {
        let words = [f.arg(0), f.arg(1)];
        let d = crate::bridge_values::bridge_value_at(words.as_ptr() as *const c_void, known_type("10Foundation4DataV") as *const c_void) as u64;
        let mut error = 0u64;
        let sel = obuntu_abi_objc::selector::intern_sel("URLByResolvingBookmarkData:options:relativeToURL:bookmarkDataIsStale:error:");
        let c = class(c"NSURL");
        let imp = obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(c as *const c_void), sel);
        let resolve: extern "C" fn(u64, *const std::ffi::c_char, u64, u64, u64, u64, *mut u64) -> u64 = unsafe { std::mem::transmute(imp) };
        let u = resolve(c, sel, d, f.arg(2), 0, f.arg(4), &mut error);
        release(d);
        if u == 0 {
            f.error = retain(error);
        } else {
            give(f, u);
        }
    };

    obuntu_aot_url_caches, u_caches, ["15cachesDirectoryACvgZ"], |f| directory(f, 13);
    obuntu_aot_url_library, u_library, ["16libraryDirectoryACvgZ"], |f| directory(f, 5);
    obuntu_aot_url_support, u_support, ["27applicationSupportDirectoryACvgZ"], |f| directory(f, 14);
    obuntu_aot_url_documents, u_documents, ["18documentsDirectoryACvgZ", "17documentsDirectoryACvgZ"], |f| directory(f, 9);
    obuntu_aot_url_desktop, u_desktop, ["16desktopDirectoryACvgZ"], |f| directory(f, 12);
    obuntu_aot_url_downloads, u_downloads, ["18downloadsDirectoryACvgZ"], |f| directory(f, 15);
    obuntu_aot_url_movies, u_movies, ["15moviesDirectoryACvgZ"], |f| directory(f, 17);
    obuntu_aot_url_music, u_music, ["14musicDirectoryACvgZ"], |f| directory(f, 18);
    obuntu_aot_url_pictures, u_pictures, ["17picturesDirectoryACvgZ"], |f| directory(f, 19);
    obuntu_aot_url_temporary, u_temporary, ["18temporaryDirectoryACvgZ"], |f| {
        let t = text_of(obuntu_abi_foundation::system::ns_temporary_directory() as u64).unwrap_or("/tmp".into());
        result(f, Some(UrlData::file(&t, true, None)));
    };
    obuntu_aot_url_home, u_home, ["13homeDirectoryACvgZ"], |f| {
        let t = text_of(obuntu_abi_foundation::system::ns_home_directory() as u64).unwrap_or("/".into());
        result(f, Some(UrlData::file(&t, true, None)));
    };
    obuntu_aot_url_to_object, u_to_object, ["19_bridgeToObjectiveCSo5NSURLCyF"], |f| f.ret1(retain(rd64(f.self_)));
    obuntu_aot_url_from_object, u_from_object, ["36_unconditionallyBridgeFromObjectiveCyACSo5NSURLCSgFZ"], |f| {
        if f.arg(0) == 0 {
            fatal("Unexpectedly found nil while unwrapping an Optional value");
        }
        give(f, f.arg(0));
    };
}

extern "C" fn body_url_from_data_rep(f: &mut SwiftFrame) {
    let data = crate::data_overlay::SwiftData { w0: f.arg(0), w1: f.arg(1) };
    let bytes = data.to_vec();
    let base = maybe_at(f.arg(2));
    let u = std::str::from_utf8(&bytes)
        .ok()
        .and_then(|s| if s.is_empty() { None } else { UrlData::new(s, base) });
    result(f, u);
}
crate::swift_entry!(obuntu_aot_url_from_data_rep, body_url_from_data_rep);

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    obuntu_abi_foundation::init_foundation_classes();
    register_functions(syms);
    let ty = hint();
    let mut put = |name: &str, value: u64| {
        syms.insert(format!("_$s10Foundation3URLV{name}").leak(), value as usize);
    };
    put("18dataRepresentation10relativeTo10isAbsoluteACSgAA4DataVh_AGhSbtcfC", crate::swift_entry_addr!(obuntu_aot_url_from_data_rep) as u64);
    put("13DirectoryHintOMa", m_hint as *const () as u64);
    put("13DirectoryHintOMn", descriptor_of(ty));
    put("13DirectoryHintON", ty);
    for (name, tag) in ["02isC0", "03notC0", "13inferFromPath", "15checkFileSystem"].iter().zip([0usize, 1, 3, 2]) {
        put(&format!("13DirectoryHintO{name}yA2EmFWC"), &CASES[tag] as *const u32 as u64);
    }
    let described = conformance::define(descriptor_of(url()), known_protocol("s23CustomStringConvertibleP"), None, |_| vec![(1, crate::swift_entry_addr!(obuntu_aot_url_get_description) as u64)]);
    put("s23CustomStringConvertibleAAMc", described);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stdlib::SwiftString;

    #[test]
    fn swift_code_makes_and_reads_urls() {
        let mut syms = HashMap::new();
        crate::register_symbols(&mut syms);
        let f = |name: &str| syms[format!("_$s10Foundation3URLV{name}").as_str()] as u64;
        let value = || Box::leak(Box::new([0u64; 4])).as_mut_ptr() as u64;
        let text = |t: &str| {
            let s = SwiftString::from_bytes(t.as_bytes());
            [s.count_and_flags, s.object]
        };
        let said = |name: &str, p: u64| {
            let r = call(f(name), p, 0, &[0]);
            (r.ints[1] != 0).then(|| SwiftString { count_and_flags: r.ints[0], object: r.ints[1] }.to_utf8_string())
        };
        let (u, kept, h) = (value(), value(), value());
        call(f("6stringACSgSSh_tcfC"), 0, u, &text("https://é.example/a%20b?x=1#y"));
        assert_eq!(said("4pathSSvg", u).as_deref(), Some("/a b"));
        assert_eq!((said("8fragmentSSSgvg", u).as_deref(), said("4userSSSgvg", u)), (Some("y"), None));
        assert_eq!(call(f("4portSiSgvg"), u, 0, &[]).ints[1] & 1, 1);
        init_copy(url(), kept, u);
        enum_inject(hint(), h, rd32(f("13DirectoryHintO02isC0yA2EmFWC")));
        let more = text("c d");
        call(f("6append9component13directoryHintyx_AC09DirectoryF0OtSyRzlF"), u, 0, &[more.as_ptr() as u64, h, known_type("SS"), 0]);
        assert_eq!(said("14absoluteStringSSvg", u).as_deref(), Some("https://%C3%A9.example/a%20b/c%20d/?x=1#y"));
        assert_eq!(said("17lastPathComponentSSvg", kept).as_deref(), Some("a b"));
        // Nothing is no URL.
        call(f("6stringACSgSSh_tcfC"), 0, kept, &text(""));
        assert!(is_nil(url(), kept));

        let file = value();
        call(f("15fileURLWithPathACSSh_tcfC"), 0, file, &text("/no/such/ä file"));
        let r = call(f("24checkResourceIsReachableSbyKF"), file, 0, &[]);
        assert_ne!(r.error, 0);
        assert_eq!(said("4pathSSvg", file).as_deref(), Some("/no/such/ä file"));

        // URL.init(for:in:appropriateFor:create:) with NSCachesDirectory (13), NSUserDomainMask (1)
        let dir_url = value();
        let nil_approx = value();
        store_nil(url(), nil_approx, true);
        let r_dir = call(
            f("3for2in14appropriateFor6createACSo21NSSearchPathDirectoryV_So0hI10DomainMaskVACSgSbtKcfC"),
            0,
            dir_url,
            &[13, 1, nil_approx, 0],
        );
        assert_eq!(r_dir.error, 0);
        let dir_path = said("4pathSSvg", dir_url).unwrap_or_default();
        assert!(!dir_path.is_empty(), "caches URL path must be non-empty");
    }
}
