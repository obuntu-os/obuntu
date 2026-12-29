//! `NSRegularExpression` and `NSTextCheckingResult`, on ICU's regular expressions — the
//! engine Apple's implementation uses, so patterns (`\p{L}`, look-behind, ...) and
//! UTF-16 ranges behave the same.

use crate::payload::{add_class_method, add_method, define_class, get_class};
use crate::strings::{nsstring_from_str, nsstring_to_string, NSRange};
use obuntu_abi_objc::runtime::{objc_alloc_init, ObjcClass};
use std::collections::HashMap;
use std::ffi::{c_char, c_void};
use std::sync::{Mutex, OnceLock};

type UOpen = unsafe extern "C" fn(*const u16, i32, u32, *mut [u8; 72], *mut i32) -> *mut c_void;
type USetText = unsafe extern "C" fn(*mut c_void, *const u16, i32, *mut i32);
type UFind = unsafe extern "C" fn(*mut c_void, i32, *mut i32) -> i8;
type UFindNext = unsafe extern "C" fn(*mut c_void, *mut i32) -> i8;
type UGroupPos = unsafe extern "C" fn(*mut c_void, i32, *mut i32) -> i32;
type UGroupCount = unsafe extern "C" fn(*mut c_void, *mut i32) -> i32;
type UClose = unsafe extern "C" fn(*mut c_void);

struct Icu {
    open: UOpen,
    set_text: USetText,
    find: UFind,
    find_next: UFindNext,
    start: UGroupPos,
    end: UGroupPos,
    group_count: UGroupCount,
    close: UClose,
}

fn icu() -> Option<&'static Icu> {
    static ICU: OnceLock<Option<Icu>> = OnceLock::new();
    ICU.get_or_init(|| {
        use crate::icu::symbol as sym;
        unsafe {
            Some(Icu {
                open: std::mem::transmute::<usize, UOpen>(sym("uregex_open")?),
                set_text: std::mem::transmute::<usize, USetText>(sym("uregex_setText")?),
                find: std::mem::transmute::<usize, UFind>(sym("uregex_find")?),
                find_next: std::mem::transmute::<usize, UFindNext>(sym("uregex_findNext")?),
                start: std::mem::transmute::<usize, UGroupPos>(sym("uregex_start")?),
                end: std::mem::transmute::<usize, UGroupPos>(sym("uregex_end")?),
                group_count: std::mem::transmute::<usize, UGroupCount>(sym("uregex_groupCount")?),
                close: std::mem::transmute::<usize, UClose>(sym("uregex_close")?),
            })
        }
    })
    .as_ref()
}

/// `NSRegularExpressionOptions` → ICU `URegexpFlag`.
fn icu_flags(opts: usize) -> u32 {
    let mut f = 0u32;
    if opts & 1 != 0 {
        f |= 2; // case insensitive
    }
    if opts & 2 != 0 {
        f |= 4; // comments
    }
    if opts & 4 != 0 {
        f |= 16; // literal
    }
    if opts & 8 != 0 {
        f |= 32; // dot-all
    }
    if opts & 16 != 0 {
        f |= 8; // multi-line
    }
    if opts & 32 != 0 {
        f |= 1; // unix lines
    }
    if opts & 64 != 0 {
        f |= 256; // unicode word boundaries
    }
    f
}

struct Compiled {
    pattern: String,
    options: usize,
    groups: usize,
}

fn regexes() -> &'static Mutex<HashMap<usize, Compiled>> {
    static M: OnceLock<Mutex<HashMap<usize, Compiled>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn results() -> &'static Mutex<HashMap<usize, Vec<NSRange>>> {
    static M: OnceLock<Mutex<HashMap<usize, Vec<NSRange>>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

#[derive(Default)]
pub struct CheckingPayload {
    pub orthography: crate::support::Held,
    pub url: crate::support::Held,
    pub phone: crate::support::Held,
    pub date: crate::support::Held,
}

struct CheckingMeta {
    kind: u64,
    payload: CheckingPayload,
}

fn result_meta() -> &'static Mutex<HashMap<usize, CheckingMeta>> {
    static M: OnceLock<Mutex<HashMap<usize, CheckingMeta>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

/// An open ICU matcher for one pattern.
struct Matcher {
    re: *mut c_void,
    _text: Vec<u16>,
}

impl Matcher {
    fn new(pattern: &str, options: usize, text: &[u16]) -> Result<Matcher, String> {
        let icu = icu().ok_or("ICU regular expressions are not installed")?;
        let pat: Vec<u16> = pattern.encode_utf16().collect();
        let mut status = 0i32;
        let mut parse_err = [0u8; 72];
        let re = unsafe { (icu.open)(pat.as_ptr(), pat.len() as i32, icu_flags(options), &mut parse_err, &mut status) };
        if re.is_null() || status > 0 {
            return Err(format!("invalid regular expression (ICU status {status})"));
        }
        let text = text.to_vec();
        unsafe { (icu.set_text)(re, text.as_ptr(), text.len() as i32, &mut status) };
        Ok(Matcher { re, _text: text })
    }

    fn groups(&self) -> usize {
        let mut s = 0;
        unsafe { (icu().unwrap().group_count)(self.re, &mut s) as usize }
    }

    /// All matches starting in `range`, each as the ranges of its groups.
    fn matches(&self, range: NSRange, limit: usize) -> Vec<Vec<NSRange>> {
        let icu = icu().unwrap();
        let end = range.location + range.length;
        let mut out = Vec::new();
        let mut status = 0i32;
        let mut found = unsafe { (icu.find)(self.re, range.location as i32, &mut status) } != 0;
        while found && status <= 0 && out.len() < limit {
            let n = self.groups();
            let mut ranges = Vec::with_capacity(n + 1);
            for g in 0..=n {
                let s = unsafe { (icu.start)(self.re, g as i32, &mut status) };
                let e = unsafe { (icu.end)(self.re, g as i32, &mut status) };
                ranges.push(if s < 0 {
                    NSRange { location: crate::strings::NS_NOT_FOUND, length: 0 }
                } else {
                    NSRange { location: s as usize, length: (e - s) as usize }
                });
            }
            if ranges[0].location + ranges[0].length > end {
                break;
            }
            out.push(ranges);
            found = unsafe { (icu.find_next)(self.re, &mut status) } != 0;
        }
        out
    }
}

impl Drop for Matcher {
    fn drop(&mut self) {
        unsafe { (icu().unwrap().close)(self.re) };
    }
}

/// Whether the pattern matches all of `text`.
pub(crate) fn matches_whole(pattern: &str, options: usize, text: &str) -> Result<bool, String> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let whole = NSRange { location: 0, length: units.len() };
    let m = Matcher::new(&format!("\\A(?:{pattern})\\z"), options, &units)?;
    Ok(!m.matches(whole, 1).is_empty())
}

fn utf16(s: usize) -> Vec<u16> {
    nsstring_to_string(s as *const c_void).unwrap_or_default().encode_utf16().collect()
}

fn set_error(err: usize, msg: &str) {
    if err >= 0x1000 {
        let e = crate::foundation_ext::make_error("NSCocoaErrorDomain", 2048, msg);
        unsafe { *(err as *mut usize) = e as usize };
    }
}

/// `-initWithPattern:options:error:`.
extern "C-unwind" fn init_with_pattern(this: *mut c_void, _: *const c_char, pat: usize, opts: usize, err: usize) -> *mut c_void {
    let pattern = nsstring_to_string(pat as *const c_void).unwrap_or_default();
    match Matcher::new(&pattern, opts, &[]) {
        Ok(m) => {
            let groups = m.groups();
            regexes().lock().unwrap().insert(this as usize, Compiled { pattern, options: opts, groups });
            this
        }
        Err(msg) => {
            set_error(err, &msg);
            std::ptr::null_mut()
        }
    }
}

extern "C-unwind" fn with_pattern(cls: *mut c_void, sel: *const c_char, pat: usize, opts: usize, err: usize) -> *mut c_void {
    let obj = objc_alloc_init(cls as *const ObjcClass);
    init_with_pattern(obj, sel, pat, opts, err)
}

fn compiled(this: *mut c_void) -> Option<(String, usize)> {
    regexes().lock().unwrap().get(&(this as usize)).map(|c| (c.pattern.clone(), c.options))
}

fn all_matches(this: *mut c_void, s: usize, loc: usize, len: usize, limit: usize) -> Vec<Vec<NSRange>> {
    let Some((pattern, options)) = compiled(this) else { return Vec::new() };
    let text = utf16(s);
    let range = NSRange { location: loc.min(text.len()), length: len.min(text.len().saturating_sub(loc)) };
    Matcher::new(&pattern, options, &text).map(|m| m.matches(range, limit)).unwrap_or_default()
}

fn make_result(ranges: Vec<NSRange>) -> *mut c_void {
    let obj = objc_alloc_init(get_class("NSTextCheckingResult"));
    results().lock().unwrap().insert(obj as usize, ranges);
    obj
}

/// `-matchesInString:options:range:`.
extern "C-unwind" fn matches_in(this: *mut c_void, _: *const c_char, s: usize, _opts: usize, loc: usize, len: usize) -> *mut c_void {
    let items = all_matches(this, s, loc, len, usize::MAX).into_iter().map(make_result).collect();
    crate::collections::nsarray_from_vec(items)
}

extern "C-unwind" fn number_of_matches(this: *mut c_void, _: *const c_char, s: usize, _opts: usize, loc: usize, len: usize) -> usize {
    all_matches(this, s, loc, len, usize::MAX).len()
}

extern "C-unwind" fn first_match(this: *mut c_void, _: *const c_char, s: usize, _opts: usize, loc: usize, len: usize) -> *mut c_void {
    all_matches(this, s, loc, len, 1).into_iter().next().map(make_result).unwrap_or(std::ptr::null_mut())
}

extern "C-unwind" fn range_of_first_match(this: *mut c_void, _: *const c_char, s: usize, _opts: usize, loc: usize, len: usize) -> NSRange {
    all_matches(this, s, loc, len, 1)
        .into_iter()
        .next()
        .map(|r| r[0])
        .unwrap_or(NSRange { location: crate::strings::NS_NOT_FOUND, length: 0 })
}

/// `-enumerateMatchesInString:options:range:usingBlock:` — the block gets
/// `(NSTextCheckingResult *, NSMatchingFlags, BOOL *stop)`.
extern "C-unwind" fn enumerate_matches(this: *mut c_void, _: *const c_char, s: usize, _opts: usize, loc: usize, len: usize, block: usize) {
    if block < 0x1000 {
        return;
    }
    let invoke = unsafe { *((block + 16) as *const usize) };
    for m in all_matches(this, s, loc, len, usize::MAX) {
        let result = make_result(m);
        let mut stop = 0u8;
        obuntu_abi_darwin::guest_call::call_c(invoke, &[block as u64, result as u64, 0, &mut stop as *mut u8 as u64]);
        if stop != 0 {
            break;
        }
    }
}

/// Expands `$0`..`$9` and `\` escapes of a replacement template for one match.
fn expand_template(template: &[u16], text: &[u16], groups: &[NSRange]) -> Vec<u16> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < template.len() {
        let c = template[i];
        if c == b'\\' as u16 && i + 1 < template.len() {
            out.push(template[i + 1]);
            i += 2;
        } else if c == b'$' as u16 && i + 1 < template.len() && (b'0' as u16..=b'9' as u16).contains(&template[i + 1]) {
            let g = (template[i + 1] - b'0' as u16) as usize;
            if let Some(r) = groups.get(g).filter(|r| r.location != crate::strings::NS_NOT_FOUND) {
                out.extend_from_slice(&text[r.location..r.location + r.length]);
            }
            i += 2;
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

fn replaced(this: *mut c_void, s: usize, loc: usize, len: usize, template: usize) -> (String, usize) {
    let text = utf16(s);
    let tpl = utf16(template);
    let matches = all_matches(this, s, loc, len, usize::MAX);
    let mut out = Vec::with_capacity(text.len());
    let mut pos = 0;
    for m in &matches {
        out.extend_from_slice(&text[pos..m[0].location]);
        out.extend(expand_template(&tpl, &text, m));
        pos = m[0].location + m[0].length;
    }
    out.extend_from_slice(&text[pos..]);
    (String::from_utf16_lossy(&out), matches.len())
}

/// `-stringByReplacingMatchesInString:options:range:withTemplate:`.
extern "C-unwind" fn replacing_matches(this: *mut c_void, _: *const c_char, s: usize, _opts: usize, loc: usize, len: usize, template: usize) -> *mut c_void {
    nsstring_from_str(&replaced(this, s, loc, len, template).0)
}

/// `-replaceMatchesInString:options:range:withTemplate:` on an `NSMutableString`.
extern "C-unwind" fn replace_matches(this: *mut c_void, _: *const c_char, s: usize, _opts: usize, loc: usize, len: usize, template: usize) -> usize {
    let (out, n) = replaced(this, s, loc, len, template);
    let new = nsstring_from_str(&out);
    obuntu_abi_objc::runtime::objc_msgSend(s as *mut c_void, obuntu_abi_objc::selector::intern_sel("setString:"), new as usize, 0, 0, 0);
    n
}

extern "C-unwind" fn pattern(this: *mut c_void, _: *const c_char) -> *mut c_void {
    nsstring_from_str(&compiled(this).map(|c| c.0).unwrap_or_default())
}

extern "C-unwind" fn options(this: *mut c_void, _: *const c_char) -> usize {
    compiled(this).map(|c| c.1).unwrap_or(0)
}

extern "C-unwind" fn number_of_capture_groups(this: *mut c_void, _: *const c_char) -> usize {
    regexes().lock().unwrap().get(&(this as usize)).map(|c| c.groups).unwrap_or(0)
}

/// `+escapedPatternForString:`.
extern "C-unwind" fn escaped_pattern(_: *mut c_void, _: *const c_char, s: usize) -> *mut c_void {
    let text = nsstring_to_string(s as *const c_void).unwrap_or_default();
    let mut out = String::with_capacity(text.len() * 2);
    for ch in text.chars() {
        if "\\^$.|?*+()[]{}".contains(ch) {
            out.push('\\');
        }
        out.push(ch);
    }
    nsstring_from_str(&out)
}

// --- NSTextCheckingResult ---

fn result_ranges(this: *mut c_void) -> Vec<NSRange> {
    results().lock().unwrap().get(&(this as usize)).cloned().unwrap_or_default()
}

extern "C-unwind" fn result_range(this: *mut c_void, _: *const c_char) -> NSRange {
    result_ranges(this).first().copied().unwrap_or(NSRange { location: crate::strings::NS_NOT_FOUND, length: 0 })
}

extern "C-unwind" fn result_range_at(this: *mut c_void, _: *const c_char, i: usize) -> NSRange {
    result_ranges(this).get(i).copied().unwrap_or(NSRange { location: crate::strings::NS_NOT_FOUND, length: 0 })
}

extern "C-unwind" fn result_number_of_ranges(this: *mut c_void, _: *const c_char) -> usize {
    result_ranges(this).len()
}

/// `NSTextCheckingResult` type (defaults to `NSTextCheckingTypeRegularExpression`).
extern "C-unwind" fn result_type(this: *mut c_void, _: *const c_char) -> u64 {
    result_meta().lock().unwrap().get(&(this as usize)).map_or(1 << 10, |m| m.kind)
}

extern "C-unwind" fn result_orthography(this: *mut c_void, _: *const c_char) -> *mut c_void {
    result_meta().lock().unwrap().get(&(this as usize)).map_or(std::ptr::null_mut(), |m| m.payload.orthography.get())
}

extern "C-unwind" fn result_url(this: *mut c_void, _: *const c_char) -> *mut c_void {
    result_meta().lock().unwrap().get(&(this as usize)).map_or(std::ptr::null_mut(), |m| m.payload.url.get())
}

extern "C-unwind" fn result_phone(this: *mut c_void, _: *const c_char) -> *mut c_void {
    result_meta().lock().unwrap().get(&(this as usize)).map_or(std::ptr::null_mut(), |m| m.payload.phone.get())
}

extern "C-unwind" fn result_date(this: *mut c_void, _: *const c_char) -> *mut c_void {
    result_meta().lock().unwrap().get(&(this as usize)).map_or(std::ptr::null_mut(), |m| m.payload.date.get())
}

pub(crate) fn result_first_range(this: *mut c_void) -> NSRange {
    result_ranges(this).first().copied().unwrap_or(NSRange { location: crate::strings::NS_NOT_FOUND, length: 0 })
}

extern "C-unwind" fn spell_checking_result(_: *mut c_void, _: *const c_char, range: NSRange) -> *mut c_void {
    make_checking_result(1 << 1, range, std::ptr::null_mut())
}

extern "C-unwind" fn orthography_checking_result(_: *mut c_void, _: *const c_char, range: NSRange, orth: *mut c_void) -> *mut c_void {
    make_checking_result(1 << 0, range, orth)
}

extern "C-unwind" fn link_checking_result(_: *mut c_void, _: *const c_char, range: NSRange, url: *mut c_void) -> *mut c_void {
    make_checking_result_full(1 << 5, range, CheckingPayload { url: crate::support::Held::new(url), ..Default::default() })
}

extern "C-unwind" fn phone_checking_result(_: *mut c_void, _: *const c_char, range: NSRange, phone: *mut c_void) -> *mut c_void {
    make_checking_result_full(1 << 11, range, CheckingPayload { phone: crate::support::Held::new(phone), ..Default::default() })
}

/// Builds an autoreleased `NSTextCheckingResult` with arbitrary typed payload.
pub fn make_checking_result_full(kind: u64, range: NSRange, payload: CheckingPayload) -> *mut c_void {
    let cls = get_class("NSTextCheckingResult");
    let obj = objc_alloc_init(cls);
    results().lock().unwrap().insert(obj as usize, vec![range]);
    result_meta().lock().unwrap().insert(obj as usize, CheckingMeta { kind, payload });
    obuntu_abi_objc::dispatch::objc_autorelease(obj)
}

/// Builds an autoreleased `NSTextCheckingResult` for spelling/orthography/grammar checks.
pub fn make_checking_result(kind: u64, range: NSRange, orthography: *mut c_void) -> *mut c_void {
    make_checking_result_full(kind, range, CheckingPayload { orthography: crate::support::Held::new(orthography), ..Default::default() })
}

pub fn register() {
    let ns_obj = get_class("NSObject");
    let regex = define_class::<u8>("NSRegularExpression", ns_obj);
    add_class_method(regex, "regularExpressionWithPattern:options:error:", with_pattern as *const c_void);
    add_class_method(regex, "escapedPatternForString:", escaped_pattern as *const c_void);
    add_method(regex, "initWithPattern:options:error:", init_with_pattern as *const c_void);
    add_method(regex, "matchesInString:options:range:", matches_in as *const c_void);
    add_method(regex, "numberOfMatchesInString:options:range:", number_of_matches as *const c_void);
    add_method(regex, "firstMatchInString:options:range:", first_match as *const c_void);
    add_method(regex, "rangeOfFirstMatchInString:options:range:", range_of_first_match as *const c_void);
    add_method(regex, "enumerateMatchesInString:options:range:usingBlock:", enumerate_matches as *const c_void);
    add_method(regex, "stringByReplacingMatchesInString:options:range:withTemplate:", replacing_matches as *const c_void);
    add_method(regex, "replaceMatchesInString:options:range:withTemplate:", replace_matches as *const c_void);
    add_method(regex, "pattern", pattern as *const c_void);
    add_method(regex, "options", options as *const c_void);
    add_method(regex, "numberOfCaptureGroups", number_of_capture_groups as *const c_void);
    let result = define_class::<u8>("NSTextCheckingResult", ns_obj);
    add_class_method(result, "spellCheckingResultWithRange:", spell_checking_result as *const c_void);
    add_class_method(result, "orthographyCheckingResultWithRange:orthography:", orthography_checking_result as *const c_void);
    add_class_method(result, "linkCheckingResultWithRange:URL:", link_checking_result as *const c_void);
    add_class_method(result, "phoneNumberCheckingResultWithRange:phoneNumber:", phone_checking_result as *const c_void);
    add_method(result, "range", result_range as *const c_void);
    add_method(result, "rangeAtIndex:", result_range_at as *const c_void);
    add_method(result, "numberOfRanges", result_number_of_ranges as *const c_void);
    add_method(result, "resultType", result_type as *const c_void);
    add_method(result, "orthography", result_orthography as *const c_void);
    add_method(result, "URL", result_url as *const c_void);
    add_method(result, "phoneNumber", result_phone as *const c_void);
    add_method(result, "date", result_date as *const c_void);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icu_matches_unicode_classes_and_lookbehind() {
        if icu().is_none() {
            return;
        }
        let text: Vec<u16> = "a.b@example.com, x@y".encode_utf16().collect();
        let m = Matcher::new(r"[\p{L}.]+@(?:[\p{L}](?<!-)\.)?\p{L}+", 0, &text).unwrap();
        let found = m.matches(NSRange { location: 0, length: text.len() }, usize::MAX);
        assert_eq!(found[0][0].location, 0);
        let tpl: Vec<u16> = "<$0>".encode_utf16().collect();
        assert_eq!(String::from_utf16_lossy(&expand_template(&tpl, &text, &found[0])), "<a.b@example>");
    }
}
