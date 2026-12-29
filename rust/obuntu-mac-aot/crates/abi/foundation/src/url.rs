//! `NSURL`, by the rules of RFC 3986: text, perhaps relative to another URL, whose parts are
//! read when asked for.

use crate::collections::nsarray_to_vec;
use crate::payload::{add_class_method, add_method, alloc_with_payload, payload_ref, set_payload};
use crate::support::*;
use obuntu_abi_objc::runtime::{is_objc_instance, ObjcClass};
use std::ffi::{c_char, c_void, CStr};
use std::path::Path;

#[derive(Clone, Default, PartialEq, Debug)]
pub struct UrlData {
    text: String,
    base: Option<Box<UrlData>>,
}

/// The parts of a URL as written; those that are not there are `None`.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Parts<'a> {
    pub scheme: Option<&'a str>,
    pub authority: Option<&'a str>,
    pub path: &'a str,
    pub query: Option<&'a str>,
    pub fragment: Option<&'a str>,
}
impl<'a> Parts<'a> {
    pub fn of(text: &'a str) -> Parts<'a> {
        let (rest, fragment) = text.split_once('#').map_or((text, None), |(a, b)| (a, Some(b)));
        let (rest, query) = rest.split_once('?').map_or((rest, None), |(a, b)| (a, Some(b)));
        let is_scheme = |s: &str| s.starts_with(|c: char| c.is_ascii_alphabetic()) && s.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c));
        let (scheme, rest) = rest.split_once(':').filter(|(s, _)| is_scheme(s)).map_or((None, rest), |(s, r)| (Some(s), r));
        let (authority, path) = match rest.strip_prefix("//") {
            Some(r) => {
                let (a, p) = r.split_at(r.find('/').unwrap_or(r.len()));
                (Some(a), p)
            }
            None => (None, rest),
        };
        Parts { scheme, authority, path, query, fragment }
    }
    fn text(&self) -> String {
        let mut out = String::new();
        if let Some(s) = self.scheme {
            out += s;
            out.push(':');
        }
        if let Some(a) = self.authority {
            out += "//";
            out += a;
        }
        out += self.path;
        for (mark, part) in [('?', self.query), ('#', self.fragment)] {
            if let Some(p) = part {
                out.push(mark);
                out += p;
            }
        }
        out
    }
    /// User name and password, host, and port.
    pub fn split_authority(&self) -> (Option<&'a str>, Option<&'a str>, Option<&'a str>, Option<&'a str>) {
        let Some(a) = self.authority else { return (None, None, None, None) };
        let (login, place) = a.rsplit_once('@').map_or((None, a), |(l, p)| (Some(l), p));
        let (user, password) = login.map_or((None, None), |l| l.split_once(':').map_or((Some(l), None), |(u, p)| (Some(u), Some(p))));
        // An address in brackets has colons of its own.
        let end = place.rfind(']').map_or(0, |i| i + 1);
        let (host, port) = place[end..].rfind(':').map_or((place, None), |i| (&place[..end + i], Some(&place[end + i + 1..])));
        (user, password, Some(host.trim_start_matches('[').trim_end_matches(']')), port.filter(|p| !p.is_empty()))
    }
}

/// `%`-escapes every byte that `keep` does not let stay.
pub fn escape(text: &str, keep: impl Fn(u8) -> bool) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii() && keep(b) { out.push(b as char) } else { out.push_str(&format!("%{b:02X}")) }
    }
    out
}
/// The text with its escapes read; `None` when they do not spell UTF-8.
pub fn unescape(text: &str) -> Option<String> {
    let b = text.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let digit = |k: usize| b.get(i + k).and_then(|&c| (c as char).to_digit(16));
        match (b[i], digit(1), digit(2)) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
            }
            (c, ..) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}
const PLAIN: &[u8] = b"-._~!$&'()*+,=:@";
fn in_path(b: u8) -> bool {
    b.is_ascii_alphanumeric() || PLAIN.contains(&b) || b == b'/'
}
fn in_component(b: u8) -> bool {
    in_path(b) && b != b'/'
}
/// What may be written in a URL at all, escapes included.
fn in_url(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"-._~:/?#[]@!$&'()*+,;=%".contains(&b)
}

/// Takes `.` and `..` out of a path.
fn without_dots(path: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    let rooted = path.starts_with('/');
    let mut parts = path.split('/').skip(rooted as usize).peekable();
    while let Some(p) = parts.next() {
        let last = parts.peek().is_none();
        match p {
            "." => {}
            ".." => {
                out.pop();
            }
            p => {
                out.push(p);
                continue;
            }
        }
        // A path that ended in dots names a folder.
        if last {
            out.push("");
        }
    }
    format!("{}{}", if rooted { "/" } else { "" }, out.join("/"))
}

impl UrlData {
    /// Reads a URL. Characters that URLs cannot have are escaped, as Foundation does.
    pub fn new(text: &str, base: Option<UrlData>) -> Option<UrlData> {
        let mut text = escape(text, in_url);
        // A percent sign that escapes nothing stands for itself.
        if text.contains('%') {
            let b = text.as_bytes();
            let bad: Vec<usize> = (0..b.len()).filter(|&i| b[i] == b'%' && !(i + 2 < b.len() && b[i + 1].is_ascii_hexdigit() && b[i + 2].is_ascii_hexdigit())).collect();
            bad.into_iter().rev().for_each(|i| text.insert_str(i + 1, "25"));
        }
        let has_scheme = Parts::of(&text).scheme.is_some();
        let port_is_number = Parts::of(&text).split_authority().3.is_none_or(|p| p.bytes().all(|b| b.is_ascii_digit()));
        port_is_number.then(|| UrlData { text, base: base.filter(|_| !has_scheme).map(Box::new) })
    }
    /// A file's URL; that of a folder ends in a slash.
    pub fn file(path: &str, folder: bool, base: Option<UrlData>) -> UrlData {
        let slash = if folder && !path.ends_with('/') { "/" } else { "" };
        let path = format!("{}{slash}", escape(path, in_path));
        if path.starts_with('/') {
            return UrlData { text: format!("file://{path}"), base: None };
        }
        let base = base.unwrap_or_else(|| UrlData::file(&std::env::current_dir().unwrap_or("/".into()).to_string_lossy(), true, None));
        // A colon before any slash would read as a scheme.
        let guard = if path.split('/').next().is_some_and(|p| p.contains(':')) { "./" } else { "" };
        UrlData { text: format!("{guard}{path}"), base: Some(Box::new(base)) }
    }
    /// The same, asking the disk whether it is a folder.
    pub fn file_as_found(path: &str, base: Option<UrlData>) -> UrlData {
        let plain = UrlData::file(path, false, base);
        let folder = !path.ends_with('/') && plain.path().is_some_and(|p| Path::new(&p).is_dir());
        if folder { UrlData { text: plain.text + "/", base: plain.base } } else { plain }
    }

    /// As written, without what it is relative to.
    pub fn relative(&self) -> &str {
        &self.text
    }
    pub fn base(&self) -> Option<&UrlData> {
        self.base.as_deref()
    }
    pub fn absolute(&self) -> String {
        let Some(base) = &self.base else { return self.text.clone() };
        let (own, under) = (Parts::of(&self.text), base.absolute());
        let below = Parts::of(&under);
        if own.scheme.is_some() {
            return self.text.clone();
        }
        let path;
        let mut out = Parts { scheme: below.scheme, authority: below.authority, ..own.clone() };
        if own.authority.is_some() {
            out.authority = own.authority;
        } else if own.path.is_empty() {
            out.path = below.path;
            out.query = own.query.or(below.query);
        } else {
            path = if own.path.starts_with('/') {
                without_dots(own.path)
            } else {
                let folder = below.path.rfind('/').map_or(if below.authority.is_some() { "/" } else { "" }, |i| &below.path[..=i]);
                without_dots(&format!("{folder}{}", own.path))
            };
            out.path = &path;
        }
        out.text()
    }
    /// The URL with another path, relative to what it was.
    fn with_path(&self, f: impl FnOnce(&Parts) -> String) -> UrlData {
        let parts = Parts::of(&self.text);
        let path = f(&parts);
        UrlData { text: Parts { path: &path, ..parts }.text(), base: self.base.clone() }
    }
    fn part<R>(&self, f: impl for<'a> FnOnce(Parts<'a>) -> R) -> R {
        f(Parts::of(&self.absolute()))
    }
    pub fn scheme(&self) -> Option<String> {
        self.part(|p| p.scheme.map(str::to_owned))
    }
    pub fn is_file(&self) -> bool {
        self.scheme().is_some_and(|s| s.eq_ignore_ascii_case("file"))
    }
    /// The path with its escapes read and no slash at the end.
    pub fn path(&self) -> Option<String> {
        self.part(|p| plain_path(p.path))
    }
    pub fn escaped_path(&self) -> String {
        self.part(|p| p.path.to_owned())
    }
    pub fn is_folder(&self) -> bool {
        self.part(|p| p.path.ends_with('/') || p.path.ends_with("/.") || p.path.ends_with("/.."))
    }

    /// With `component` (which may have slashes) added to the path.
    pub fn appending(&self, component: &str, folder: Option<bool>) -> UrlData {
        let more = escape(component.trim_start_matches('/'), in_path);
        let new = self.with_path(|p| {
            let has_place = p.authority.is_some();
            let slash = if p.path.ends_with('/') || p.path.is_empty() && !has_place { "" } else { "/" };
            format!("{}{slash}{more}", p.path)
        });
        let folder = folder.unwrap_or_else(|| new.is_file() && new.path().is_some_and(|p| Path::new(&p).is_dir()));
        new.ending_in_slash(folder || component.ends_with('/'))
    }
    fn ending_in_slash(&self, on: bool) -> UrlData {
        self.with_path(|p| {
            let bare = p.path.trim_end_matches('/');
            if on { format!("{bare}/") } else if bare.is_empty() { p.path.to_owned() } else { bare.to_owned() }
        })
    }
    pub fn deleting_last(&self) -> UrlData {
        // What is left of a relative path may be nothing, which its base stands for.
        self.with_path(|p| {
            let bare = p.path.trim_end_matches('/');
            match bare.rfind('/') {
                Some(_) if bare.ends_with("/..") => format!("{bare}/../"),
                Some(i) => bare[..=i].to_owned(),
                None if p.path.starts_with('/') => "/".into(),
                None if bare.is_empty() || bare == ".." => format!("{bare}{}../", if bare.is_empty() { "" } else { "/" }),
                None => "./".into(),
            }
        })
    }
    pub fn last_component(&self) -> String {
        let p = self.path().unwrap_or_default();
        if p == "/" { p } else { p.rsplit('/').next().unwrap_or("").to_owned() }
    }
    pub fn extension(&self) -> String {
        extension(&self.last_component()).to_owned()
    }
    pub fn deleting_extension(&self) -> UrlData {
        let ext = self.extension();
        if ext.is_empty() {
            return self.clone();
        }
        let folder = self.is_folder();
        self.with_path(|p| {
            let bare = p.path.trim_end_matches('/');
            format!("{}{}", &bare[..bare.rfind('.').unwrap_or(bare.len())], if folder { "/" } else { "" })
        })
    }
    pub fn appending_extension(&self, ext: &str) -> UrlData {
        if ext.is_empty() || self.last_component().is_empty() || self.last_component() == "/" {
            return self.clone();
        }
        let more = escape(ext, in_component);
        let folder = self.is_folder();
        self.with_path(|p| {
            format!("{}.{more}{}", p.path.trim_end_matches('/'), if folder { "/" } else { "" })
        })
    }
    pub fn standardized(&self) -> UrlData {
        UrlData { text: self.absolute(), base: None }.with_path(|p| {
            without_dots(p.path)
        })
    }
    fn resolving_links(&self) -> UrlData {
        match self.path().filter(|_| self.is_file()).and_then(|p| std::fs::canonicalize(p).ok()) {
            Some(p) => UrlData::file(&p.to_string_lossy(), self.is_folder(), None),
            None => self.standardized(),
        }
    }
    pub fn appending_query(&self, items: &str) -> UrlData {
        let parts = Parts::of(&self.text);
        let query = match parts.query.filter(|q| !q.is_empty()) {
            Some(q) => format!("{q}&{items}"),
            None => items.to_owned(),
        };
        UrlData { text: Parts { query: Some(&query), ..parts }.text(), base: self.base.clone() }
    }
}
fn plain_path(escaped: &str) -> Option<String> {
    let bare = if escaped.len() > 1 { escaped.trim_end_matches('/') } else { escaped };
    unescape(if bare.is_empty() && !escaped.is_empty() { "/" } else { bare })
}
/// The ending of a name: letters after its last dot, if it does not begin with that.
fn extension(name: &str) -> &str {
    match name.rfind('.') {
        Some(i) if i > 0 && i + 1 < name.len() && !name[i..].contains(' ') => &name[i + 1..],
        _ => "",
    }
}

// ---------------------------------------------------------------- Objects

pub fn url_object(u: UrlData) -> *mut c_void {
    alloc_with_payload(crate::payload::get_class("NSURL"), u)
}
/// A new (+1) `NSURL`, or nil for text that is not one.
pub fn nsurl_from_string(s: &str) -> *mut c_void {
    UrlData::new(s, None).map_or(NIL, url_object)
}
/// A new (+1) `NSURL` for a file.
pub fn nsurl_file_path(path: &str) -> *mut c_void {
    url_object(UrlData::file_as_found(path, None))
}
/// The URL an `NSURL` or a `CFURL` stands for.
pub fn url_data(o: *const c_void) -> Option<UrlData> {
    if (o as usize) < 0x1000 {
        return None;
    }
    if let Some(u) = unsafe { payload_ref::<UrlData>(o) } {
        return Some(u.clone());
    }
    // An `NSURL` that was never initialized has nothing to ask for.
    if is_objc_instance(o) {
        return None;
    }
    let s = obuntu_abi_darwin::cf_extra::cf_url_get_string(o);
    UrlData::new(&string(s as Id).unwrap_or_default(), None)
}
/// The path of an `NSURL` or a `CFURL`.
pub fn nsurl_to_path(o: *const c_void) -> Option<String> {
    url_data(o)?.path()
}

fn data(o: Id) -> UrlData {
    url_data(o).unwrap_or_default()
}
fn give(u: UrlData) -> Id {
    objc_autorelease(url_object(u))
}
fn put(this: Id, u: Option<UrlData>) -> Id {
    match u {
        Some(u) => {
            set_payload(this, u);
            this
        }
        None => {
            obuntu_abi_objc::runtime::objc_release(this);
            NIL
        }
    }
}
fn maybe(t: Option<String>) -> Id {
    t.map_or(NIL, |t| text(&t))
}

extern "C-unwind" fn u_string(_: Id, _: Sel, s: Id) -> Id {
    string(s).and_then(|s| UrlData::new(&s, None)).map_or(NIL, give)
}
extern "C-unwind" fn u_string_base(_: Id, _: Sel, s: Id, base: Id) -> Id {
    string(s).and_then(|s| UrlData::new(&s, url_data(base))).map_or(NIL, give)
}
/// Text with characters a URL cannot have is refused when they are not to be escaped.
fn strict(s: Id, lenient: bool) -> Option<UrlData> {
    string(s).filter(|s| lenient || s.bytes().all(in_url)).and_then(|s| UrlData::new(&s, None))
}
extern "C-unwind" fn u_string_encoding(_: Id, _: Sel, s: Id, lenient: bool) -> Id {
    strict(s, lenient).map_or(NIL, give)
}
extern "C-unwind" fn u_file(_: Id, _: Sel, p: Id) -> Id {
    string(p).map_or(NIL, |p| give(UrlData::file_as_found(&p, None)))
}
extern "C-unwind" fn u_file_folder(_: Id, _: Sel, p: Id, folder: bool) -> Id {
    string(p).map_or(NIL, |p| give(UrlData::file(&p, folder, None)))
}
extern "C-unwind" fn u_file_base(_: Id, _: Sel, p: Id, base: Id) -> Id {
    string(p).map_or(NIL, |p| give(UrlData::file_as_found(&p, url_data(base))))
}
extern "C-unwind" fn u_file_folder_base(_: Id, _: Sel, p: Id, folder: bool, base: Id) -> Id {
    string(p).map_or(NIL, |p| give(UrlData::file(&p, folder, url_data(base))))
}
fn c_path(p: *const c_char, folder: bool, base: Id) -> Option<UrlData> {
    ((p as usize) >= 0x1000).then(|| UrlData::file(&unsafe { CStr::from_ptr(p) }.to_string_lossy(), folder, url_data(base)))
}
extern "C-unwind" fn u_c_path(_: Id, _: Sel, p: *const c_char, folder: bool, base: Id) -> Id {
    c_path(p, folder, base).map_or(NIL, give)
}
extern "C-unwind" fn u_components(_: Id, _: Sel, parts: Id) -> Id {
    let parts: Vec<String> = nsarray_to_vec(parts).unwrap_or_default().into_iter().filter_map(string).collect();
    if parts.is_empty() {
        return NIL;
    }
    give(UrlData::file_as_found(&parts.join("/").replacen("//", "/", 1), None))
}
extern "C-unwind" fn u_init_string(this: Id, _: Sel, s: Id) -> Id {
    put(this, string(s).and_then(|s| UrlData::new(&s, None)))
}
extern "C-unwind" fn u_init_string_base(this: Id, _: Sel, s: Id, base: Id) -> Id {
    put(this, string(s).and_then(|s| UrlData::new(&s, url_data(base))))
}
extern "C-unwind" fn u_init_string_encoding(this: Id, _: Sel, s: Id, lenient: bool) -> Id {
    put(this, strict(s, lenient))
}
extern "C-unwind" fn u_init_file(this: Id, _: Sel, p: Id) -> Id {
    put(this, string(p).map(|p| UrlData::file_as_found(&p, None)))
}
extern "C-unwind" fn u_init_file_folder(this: Id, _: Sel, p: Id, folder: bool) -> Id {
    put(this, string(p).map(|p| UrlData::file(&p, folder, None)))
}
extern "C-unwind" fn u_init_file_base(this: Id, _: Sel, p: Id, base: Id) -> Id {
    put(this, string(p).map(|p| UrlData::file_as_found(&p, url_data(base))))
}
extern "C-unwind" fn u_init_file_folder_base(this: Id, _: Sel, p: Id, folder: bool, base: Id) -> Id {
    put(this, string(p).map(|p| UrlData::file(&p, folder, url_data(base))))
}
extern "C-unwind" fn u_init_c_path(this: Id, _: Sel, p: *const c_char, folder: bool, base: Id) -> Id {
    put(this, c_path(p, folder, base))
}

macro_rules! texts {
    ($($name:ident |$u:ident| $e:expr;)*) => { $(
        extern "C-unwind" fn $name(this: Id, _: Sel) -> Id {
            let $u = data(this);
            maybe($e)
        }
    )* };
}
texts! {
    u_absolute |u| Some(u.absolute());
    u_relative |u| Some(u.text.clone());
    u_scheme |u| u.scheme();
    u_user |u| u.part(|p| p.split_authority().0.and_then(unescape));
    u_password |u| u.part(|p| p.split_authority().1.map(str::to_owned));
    u_host |u| u.part(|p| p.split_authority().2.filter(|h| !h.is_empty()).and_then(unescape));
    u_path |u| u.path();
    u_relative_path |u| plain_path(Parts::of(&u.text).path);
    u_query |u| u.part(|p| p.query.map(str::to_owned));
    u_fragment |u| u.part(|p| p.fragment.map(str::to_owned));
    u_specifier |u| Some(u.absolute()).map(|a| u.scheme().map_or(a.clone(), |s| a[s.len() + 1..].to_owned()));
    u_last |u| Some(u.last_component());
    u_extension |u| Some(u.extension());
}
extern "C-unwind" fn u_description(this: Id, _: Sel) -> Id {
    let u = data(this);
    text(&u.base().map_or(u.text.clone(), |b| format!("{} -- {}", u.text, b.absolute())))
}
extern "C-unwind" fn u_port(this: Id, _: Sel) -> Id {
    let port = data(this).part(|p| p.split_authority().3.and_then(|p| p.parse::<i64>().ok()));
    port.map_or(NIL, |n| objc_autorelease(crate::values::nsnumber_int(n)))
}
extern "C-unwind" fn u_base(this: Id, _: Sel) -> Id {
    data(this).base().cloned().map_or(NIL, give)
}
extern "C-unwind" fn u_absolute_url(this: Id, _: Sel) -> Id {
    let u = data(this);
    if u.base.is_none() { this } else { give(UrlData { text: u.absolute(), base: None }) }
}
extern "C-unwind" fn u_path_components(this: Id, _: Sel) -> Id {
    let Some(p) = data(this).path().filter(|p| !p.is_empty()) else { return NIL };
    let root = p.starts_with('/').then_some("/");
    array(root.into_iter().chain(p.split('/').filter(|c| !c.is_empty())).map(text).collect())
}
extern "C-unwind" fn u_is_file(this: Id, _: Sel) -> bool {
    data(this).is_file()
}
extern "C-unwind" fn u_is_folder(this: Id, _: Sel) -> bool {
    data(this).is_folder()
}
extern "C-unwind" fn u_c_string(this: Id, _: Sel) -> *const c_char {
    send(text(&data(this).path().unwrap_or_default()), "UTF8String", &[]) as *const c_char
}
extern "C-unwind" fn u_get_c_string(this: Id, _: Sel, to: *mut u8, room: usize) -> bool {
    let p = data(this).path().unwrap_or_default();
    let fits = p.len() < room;
    if fits {
        unsafe {
            std::ptr::copy_nonoverlapping(p.as_ptr(), to, p.len());
            *to.add(p.len()) = 0;
        }
    }
    fits
}
extern "C-unwind" fn u_bytes(this: Id, _: Sel) -> Id {
    objc_autorelease(crate::values::nsdata_from_bytes(data(this).text.as_bytes()))
}
macro_rules! changed {
    ($($name:ident($($arg:ident : $ty:ty),*) |$u:ident| $e:expr;)*) => { $(
        extern "C-unwind" fn $name(this: Id, _: Sel $(, $arg: $ty)*) -> Id {
            let $u = data(this);
            give($e)
        }
    )* };
}
changed! {
    u_append(c: Id) |u| u.appending(&string(c).unwrap_or_default(), None);
    u_append_folder(c: Id, folder: bool) |u| u.appending(&string(c).unwrap_or_default(), Some(folder));
    u_delete_last() |u| u.deleting_last();
    u_append_extension(e: Id) |u| u.appending_extension(&string(e).unwrap_or_default());
    u_delete_extension() |u| u.deleting_extension();
    u_standard() |u| u.standardized();
    u_resolved() |u| u.resolving_links();
}
extern "C-unwind" fn u_reachable(this: Id, _: Sel, error: *mut Id) -> bool {
    let u = data(this);
    let there = u.is_file() && u.path().is_some_and(|p| Path::new(&p).exists());
    if !there && !error.is_null() {
        let (code, why) = if u.is_file() { (260, format!("The file “{}” couldn’t be opened because there is no such file.", u.last_component())) } else { (262, "The file couldn’t be opened because the specified URL type isn’t supported.".into()) };
        unsafe { *error = objc_autorelease(crate::extras::nserror_new("NSCocoaErrorDomain", code, &why)) };
    }
    there
}
/// Nothing keeps files from an app here, so there is nothing to ask for or give back.
extern "C-unwind" fn u_start(this: Id, _: Sel) -> bool {
    data(this).is_file()
}
extern "C-unwind" fn u_stop(_: Id, _: Sel) {}

// Bookmarks: where a file is and which file it is, so that another in its place is noticed.
const MARK: &str = "obuntu-bookmark";
fn identity(path: &str) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).ok().map(|m| format!("{}:{}", m.dev(), m.ino()))
}
fn missing(path: &str, error: *mut Id) -> Id {
    if !error.is_null() {
        unsafe { *error = objc_autorelease(crate::extras::nserror_new("NSCocoaErrorDomain", 4, &format!("The file “{path}” doesn’t exist."))) };
    }
    NIL
}
extern "C-unwind" fn u_bookmark(this: Id, _: Sel, _options: usize, _keys: Id, _base: Id, error: *mut Id) -> Id {
    let u = data(this);
    let path = u.path().unwrap_or_default();
    match identity(&path) {
        Some(id) => objc_autorelease(crate::values::nsdata_from_bytes(format!("{MARK}\n{id}\n{}\n{path}", u.is_folder() as u8).as_bytes())),
        None => missing(&path, error),
    }
}
fn from_bookmark(bytes: Id, stale: *mut bool, error: *mut Id) -> Option<UrlData> {
    let b = String::from_utf8(crate::values::nsdata_to_vec(bytes).unwrap_or_default()).unwrap_or_default();
    let mut lines = b.splitn(4, '\n');
    let (mark, id, folder, path) = (lines.next(), lines.next()?, lines.next()?, lines.next()?);
    let now = identity(path);
    if mark != Some(MARK) || now.is_none() {
        missing(path, error);
        return None;
    }
    if !stale.is_null() {
        unsafe { *stale = now.as_deref() != Some(id) };
    }
    Some(UrlData::file(path, folder == "1", None))
}
extern "C-unwind" fn u_from_bookmark(_: Id, _: Sel, bytes: Id, _options: usize, _base: Id, stale: *mut bool, error: *mut Id) -> Id {
    from_bookmark(bytes, stale, error).map_or(NIL, give)
}
extern "C-unwind" fn u_init_bookmark(this: Id, _: Sel, bytes: Id, _options: usize, _base: Id, stale: *mut bool, error: *mut Id) -> Id {
    put(this, from_bookmark(bytes, stale, error))
}

fn path_hook(o: *const c_void) -> Option<String> {
    unsafe { payload_ref::<UrlData>(o) }?.path()
}

pub fn register() -> *mut ObjcClass {
    obuntu_abi_darwin::cf::register_nsurl_path_hook(path_hook);
    let c = crate::payload::define_class::<UrlData>("NSURL", std::ptr::null());
    for (s, f) in [
        ("URLWithString:", u_string as P),
        ("URLWithString:relativeToURL:", u_string_base as P),
        ("URLWithString:encodingInvalidCharacters:", u_string_encoding as P),
        ("fileURLWithPath:", u_file as P),
        ("fileURLWithPath:isDirectory:", u_file_folder as P),
        ("fileURLWithPath:relativeToURL:", u_file_base as P),
        ("fileURLWithPath:isDirectory:relativeToURL:", u_file_folder_base as P),
        ("fileURLWithFileSystemRepresentation:isDirectory:relativeToURL:", u_c_path as P),
        ("fileURLWithPathComponents:", u_components as P),
        ("URLByResolvingBookmarkData:options:relativeToURL:bookmarkDataIsStale:error:", u_from_bookmark as P),
    ] {
        add_class_method(c, s, f);
    }
    for (s, f) in [
        ("initWithString:", u_init_string as P),
        ("initWithString:relativeToURL:", u_init_string_base as P),
        ("initWithString:encodingInvalidCharacters:", u_init_string_encoding as P),
        ("initFileURLWithPath:", u_init_file as P),
        ("initFileURLWithPath:isDirectory:", u_init_file_folder as P),
        ("initFileURLWithPath:relativeToURL:", u_init_file_base as P),
        ("initFileURLWithPath:isDirectory:relativeToURL:", u_init_file_folder_base as P),
        ("initFileURLWithFileSystemRepresentation:isDirectory:relativeToURL:", u_init_c_path as P),
        ("initByResolvingBookmarkData:options:relativeToURL:bookmarkDataIsStale:error:", u_init_bookmark as P),
        ("absoluteString", u_absolute as P),
        ("relativeString", u_relative as P),
        ("baseURL", u_base as P),
        ("absoluteURL", u_absolute_url as P),
        ("standardizedURL", u_standard as P),
        ("scheme", u_scheme as P),
        ("user", u_user as P),
        ("password", u_password as P),
        ("host", u_host as P),
        ("port", u_port as P),
        ("path", u_path as P),
        ("relativePath", u_relative_path as P),
        ("query", u_query as P),
        ("fragment", u_fragment as P),
        ("resourceSpecifier", u_specifier as P),
        ("description", u_description as P),
        ("isFileURL", u_is_file as P),
        ("hasDirectoryPath", u_is_folder as P),
        ("fileSystemRepresentation", u_c_string as P),
        ("getFileSystemRepresentation:maxLength:", u_get_c_string as P),
        ("dataRepresentation", u_bytes as P),
        ("filePathURL", same_url as P),
        ("lastPathComponent", u_last as P),
        ("pathExtension", u_extension as P),
        ("pathComponents", u_path_components as P),
        ("URLByAppendingPathComponent:", u_append as P),
        ("URLByAppendingPathComponent:isDirectory:", u_append_folder as P),
        ("URLByDeletingLastPathComponent", u_delete_last as P),
        ("URLByAppendingPathExtension:", u_append_extension as P),
        ("URLByDeletingPathExtension", u_delete_extension as P),
        ("URLByStandardizingPath", u_standard as P),
        ("URLByResolvingSymlinksInPath", u_resolved as P),
        ("checkResourceIsReachableAndReturnError:", u_reachable as P),
        ("startAccessingSecurityScopedResource", u_start as P),
        ("stopAccessingSecurityScopedResource", u_stop as P),
        ("bookmarkDataWithOptions:includingResourceValuesForKeys:relativeToURL:error:", u_bookmark as P),
    ] {
        add_method(c, s, f);
    }
    c
}
extern "C-unwind" fn same_url(this: Id, _: Sel) -> Id {
    if data(this).is_file() { this } else { NIL }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(s: &str) -> UrlData {
        UrlData::new(s, None).unwrap()
    }

    /// The examples of RFC 3986, section 5.4.
    #[test]
    fn relative_urls_resolve_as_the_standard_says() {
        let base = url("http://a/b/c/d;p?q");
        for (own, whole) in [
            ("g:h", "g:h"), ("g", "http://a/b/c/g"), ("./g", "http://a/b/c/g"), ("g/", "http://a/b/c/g/"), ("/g", "http://a/g"), ("//g", "http://g"),
            ("?y", "http://a/b/c/d;p?y"), ("g?y", "http://a/b/c/g?y"), ("#s", "http://a/b/c/d;p?q#s"), ("g#s", "http://a/b/c/g#s"), (";x", "http://a/b/c/;x"),
            ("", "http://a/b/c/d;p?q"), (".", "http://a/b/c/"), ("./", "http://a/b/c/"), ("..", "http://a/b/"), ("../g", "http://a/b/g"), ("../..", "http://a/"),
            ("../../g", "http://a/g"), ("../../../g", "http://a/g"), ("/./g", "http://a/g"), ("/../g", "http://a/g"), ("g.", "http://a/b/c/g."), ("..g", "http://a/b/c/..g"),
            ("./../g", "http://a/b/g"), ("g/./h", "http://a/b/c/g/h"), ("g/../h", "http://a/b/c/h"), ("g?y/./x", "http://a/b/c/g?y/./x"),
        ] {
            assert_eq!(UrlData::new(own, Some(base.clone())).unwrap().absolute(), whole, "{own}");
        }
    }

    #[test]
    fn parts_are_told_apart() {
        crate::init_foundation_classes();
        let u = send(class("NSURL"), "URLWithString:", &[text("https://me:pw@[::1]:8080/a%20b/c.tar.gz?x=1&y=%20#top") as usize]);
        let of = |m: &str| string(send(u, m, &[])).unwrap_or_default();
        assert_eq!([of("scheme"), of("user"), of("password"), of("host")], ["https", "me", "pw", "::1"]);
        assert_eq!([of("path"), of("query"), of("fragment"), of("lastPathComponent"), of("pathExtension")], ["/a b/c.tar.gz", "x=1&y=%20", "top", "c.tar.gz", "gz"]);
        assert_eq!(send(send(u, "port", &[]), "integerValue", &[]) as usize, 8080);
        let mail = url("mailto:someone@example.com");
        assert_eq!((mail.scheme().as_deref(), mail.part(|p| p.authority.is_none()), mail.path().as_deref()), (Some("mailto"), true, Some("someone@example.com")));
        assert_eq!(url("https://example.com/a b?q=é").absolute(), "https://example.com/a%20b?q=%C3%A9");
        assert_eq!(url("100%").absolute(), "100%25");
    }

    #[test]
    fn file_urls_keep_every_name() {
        for name in ["/tmp/a b", "/tmp/é#1?.txt", "/tmp/100%", "/tmp/%20", "/tmp/x;y"] {
            let u = UrlData::file(name, false, None);
            assert_eq!(u.path().as_deref(), Some(name), "{}", u.absolute());
            assert_eq!(url(&u.absolute()).path().as_deref(), Some(name));
        }
        let folder = UrlData::file("/tmp/dir", true, None);
        assert_eq!((folder.absolute().as_str(), folder.path().as_deref()), ("file:///tmp/dir/", Some("/tmp/dir")));
        assert_eq!(folder.appending("ä/b.txt", Some(false)).absolute(), "file:///tmp/dir/%C3%A4/b.txt");
        assert_eq!(UrlData::file("/tmp/a.txt", false, None).appending("b", Some(true)).absolute(), "file:///tmp/a.txt/b/");
        assert_eq!(folder.deleting_last().absolute(), "file:///tmp/");
        assert_eq!(UrlData::file("/", true, None).last_component(), "/");
        assert_eq!(url("https://a.b/x/y.tar.gz?q").deleting_extension().absolute(), "https://a.b/x/y.tar?q");
        assert_eq!(folder.appending_extension("app").absolute(), "file:///tmp/dir.app/");
        assert_eq!(UrlData::file("/a/./b/../c", false, None).standardized().absolute(), "file:///a/c");
        assert_eq!((extension(".hidden"), extension("a.b c"), extension("v1.")), ("", "", ""));
        assert_eq!(UrlData::file("sub/x", false, Some(folder)).absolute(), "file:///tmp/dir/sub/x");
        assert_eq!(url("https://a.b").appending("c", None).absolute(), "https://a.b/c");
    }
}
