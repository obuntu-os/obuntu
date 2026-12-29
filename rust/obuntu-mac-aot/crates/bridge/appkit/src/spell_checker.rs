//! `NSSpellChecker`: word counting, spelling checks, suggestions, completions, learned words,
//! and per-document ignored words, backed by system Hunspell or wordlists when installed.

use obuntu_abi_foundation::regex::make_checking_result;
use obuntu_abi_foundation::strings::{NSRange, NS_NOT_FOUND};
use obuntu_abi_foundation::support::*;
use obuntu_abi_objc::runtime::objc_alloc_init;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

const CHECK_ORTHOGRAPHY: u64 = 1 << 0;
const CHECK_SPELLING: u64 = 1 << 1;

// ---------------------------------------------------------------- Hunspell / wordlist backend

type HunspellCreate = unsafe extern "C" fn(*const c_char, *const c_char) -> *mut c_void;
type HunspellDestroy = unsafe extern "C" fn(*mut c_void);
type HunspellSpell = unsafe extern "C" fn(*mut c_void, *const c_char) -> c_int;
type HunspellSuggest = unsafe extern "C" fn(*mut c_void, *mut *mut *mut c_char, *const c_char) -> c_int;
type HunspellFreeList = unsafe extern "C" fn(*mut c_void, *mut *mut *mut c_char, c_int);

struct HunspellApi {
    create: HunspellCreate,
    destroy: HunspellDestroy,
    spell: HunspellSpell,
    suggest: HunspellSuggest,
    free_list: HunspellFreeList,
}

struct HunspellHandle {
    api: &'static HunspellApi,
    raw: *mut c_void,
}
unsafe impl Send for HunspellHandle {}
impl Drop for HunspellHandle {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            unsafe { (self.api.destroy)(self.raw) };
        }
    }
}

fn hunspell_api() -> Option<&'static HunspellApi> {
    static API: OnceLock<Option<HunspellApi>> = OnceLock::new();
    API.get_or_init(|| {
        extern "C" {
            fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
            fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        }
        const RTLD_LAZY: c_int = 1;
        let libs = ["libhunspell-1.7.so.0\0", "libhunspell-1.7.so\0", "libhunspell-1.6.so.0\0", "libhunspell.so\0"];
        let h = libs.iter().find_map(|l| {
            let p = unsafe { dlopen(l.as_ptr().cast(), RTLD_LAZY) };
            (!p.is_null()).then_some(p)
        })?;
        let sym = |name: &[u8]| -> Option<*mut c_void> {
            let p = unsafe { dlsym(h, name.as_ptr().cast()) };
            (!p.is_null()).then_some(p)
        };
        unsafe {
            Some(HunspellApi {
                create: std::mem::transmute::<*mut c_void, HunspellCreate>(sym(b"Hunspell_create\0")?),
                destroy: std::mem::transmute::<*mut c_void, HunspellDestroy>(sym(b"Hunspell_destroy\0")?),
                spell: std::mem::transmute::<*mut c_void, HunspellSpell>(sym(b"Hunspell_spell\0")?),
                suggest: std::mem::transmute::<*mut c_void, HunspellSuggest>(sym(b"Hunspell_suggest\0")?),
                free_list: std::mem::transmute::<*mut c_void, HunspellFreeList>(sym(b"Hunspell_free_list\0")?),
            })
        }
    })
    .as_ref()
}

fn find_hunspell_dicts() -> Vec<(String, PathBuf, PathBuf)> {
    let mut out = Vec::new();
    for dir in ["/usr/share/hunspell", "/usr/share/myspell/dicts", "/usr/share/myspell"] {
        let Ok(entries) = std::fs::read_dir(dir) else { continue };
        for entry in entries.flatten() {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) == Some("dic") {
                let aff = p.with_extension("aff");
                if aff.exists() {
                    if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                        out.push((stem.to_owned(), aff, p));
                    }
                }
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out.dedup_by(|a, b| a.0 == b.0);
    out
}

fn load_wordlist() -> Option<HashSet<String>> {
    let candidates = [
        "/usr/share/dict/words",
        "/usr/share/dict/american-english",
        "/usr/share/dict/british-english",
    ];
    for p in candidates {
        let Ok(content) = std::fs::read_to_string(p) else { continue };
        let set: HashSet<String> = content.lines().map(|l| l.trim().to_lowercase()).filter(|l| !l.is_empty()).collect();
        if !set.is_empty() {
            return Some(set);
        }
    }
    None
}

enum Backend {
    Hunspell { dicts: Vec<(String, PathBuf, PathBuf)>, loaded: HashMap<String, HunspellHandle> },
    Wordlist(HashSet<String>),
    None,
}

impl Backend {
    fn detect() -> Self {
        let dicts = find_hunspell_dicts();
        if !dicts.is_empty() && hunspell_api().is_some() {
            return Backend::Hunspell { dicts, loaded: HashMap::new() };
        }
        if let Some(wl) = load_wordlist() {
            return Backend::Wordlist(wl);
        }
        Backend::None
    }

    fn available_languages(&self) -> Vec<String> {
        match self {
            Backend::Hunspell { dicts, .. } => dicts.iter().map(|d| d.0.clone()).collect(),
            Backend::Wordlist(_) | Backend::None => vec!["en".to_owned(), "en_US".to_owned()],
        }
    }

    fn hunspell_for(&mut self, lang: &str) -> Option<&HunspellHandle> {
        let Backend::Hunspell { dicts, loaded } = self else { return None };
        let api = hunspell_api()?;
        let pick = dicts
            .iter()
            .find(|d| d.0.eq_ignore_ascii_case(lang))
            .or_else(|| {
                let prefix = lang.split(['_', '-']).next().unwrap_or(lang);
                dicts.iter().find(|d| d.0.starts_with(prefix))
            })
            .or_else(|| dicts.first())?;
        let key = pick.0.clone();
        if !loaded.contains_key(&key) {
            let aff = CString::new(pick.1.to_string_lossy().as_bytes()).ok()?;
            let dic = CString::new(pick.2.to_string_lossy().as_bytes()).ok()?;
            let raw = unsafe { (api.create)(aff.as_ptr(), dic.as_ptr()) };
            if raw.is_null() {
                return None;
            }
            loaded.insert(key.clone(), HunspellHandle { api, raw });
        }
        loaded.get(&key)
    }

    /// Returns `Some(true)` if known valid, `Some(false)` if known misspelled, `None` when
    /// no dictionary is installed on the host.
    fn check(&mut self, word: &str, lang: &str) -> Option<bool> {
        match self {
            Backend::Hunspell { .. } => {
                let h = self.hunspell_for(lang)?;
                let c = CString::new(word).ok()?;
                Some(unsafe { (h.api.spell)(h.raw, c.as_ptr()) } != 0)
            }
            Backend::Wordlist(set) => Some(set.contains(&word.to_lowercase())),
            Backend::None => None,
        }
    }

    fn suggest(&mut self, word: &str, lang: &str) -> Vec<String> {
        match self {
            Backend::Hunspell { .. } => {
                let Some(h) = self.hunspell_for(lang) else { return Vec::new() };
                let Ok(c) = CString::new(word) else { return Vec::new() };
                let mut list: *mut *mut c_char = std::ptr::null_mut();
                let n = unsafe { (h.api.suggest)(h.raw, &mut list, c.as_ptr()) };
                let mut out = Vec::new();
                if n > 0 && !list.is_null() {
                    for i in 0..n as usize {
                        let p = unsafe { *list.add(i) };
                        if !p.is_null() {
                            out.push(unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned());
                        }
                    }
                    unsafe { (h.api.free_list)(h.raw, &mut list, n) };
                }
                out
            }
            Backend::Wordlist(set) => edit_distance_suggestions(word, set.iter().map(String::as_str), 8),
            Backend::None => Vec::new(),
        }
    }

    fn completions(&self, prefix: &str) -> Vec<String> {
        let lower = prefix.to_lowercase();
        if lower.is_empty() {
            return Vec::new();
        }
        match self {
            Backend::Wordlist(set) => {
                let mut hits: Vec<String> = set.iter().filter(|w| w.starts_with(&lower)).take(20).cloned().collect();
                hits.sort();
                hits
            }
            _ => Vec::new(),
        }
    }
}

fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.len().abs_diff(b.len()) > 2 {
        return 3;
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut curr = vec![0; b.len() + 1];
    for (i, &ca) in a.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b.len()]
}

fn edit_distance_suggestions<'a>(word: &str, vocab: impl Iterator<Item = &'a str>, limit: usize) -> Vec<String> {
    let lower = word.to_lowercase();
    let mut ranked: Vec<(usize, String)> = Vec::new();
    for cand in vocab {
        let d = edit_distance(&lower, cand);
        if d <= 2 {
            ranked.push((d, cand.to_owned()));
        }
    }
    ranked.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    ranked.into_iter().take(limit).map(|(_, w)| w).collect()
}

// ---------------------------------------------------------------- State

struct Checker {
    backend: Backend,
    language: String,
    auto_lang: bool,
    learned: BTreeSet<String>,
    ignored: HashMap<isize, HashSet<String>>,
    accessory: Held,
}

impl Checker {
    fn new() -> Self {
        let backend = Backend::detect();
        let language = backend.available_languages().into_iter().next().unwrap_or_else(|| "en".to_owned());
        let learned = load_learned();
        Self { backend, language, auto_lang: true, learned, ignored: HashMap::new(), accessory: Held::default() }
    }

    fn is_valid(&mut self, word: &str, lang: &str, tag: isize) -> bool {
        if word.len() <= 1 || word.chars().all(|c| !c.is_alphabetic()) {
            return true;
        }
        let lower = word.to_lowercase();
        if self.learned.contains(word) || self.learned.contains(&lower) {
            return true;
        }
        if self.ignored.get(&tag).is_some_and(|s| s.contains(word) || s.contains(&lower)) {
            return true;
        }
        // When no system dictionary is installed, treat words as valid rather than flagging
        // every word in every document with red underlines.
        self.backend.check(word, lang).unwrap_or(true)
    }

    fn suggestions(&mut self, word: &str, lang: &str) -> Vec<String> {
        let mut out = self.backend.suggest(word, lang);
        if out.is_empty() && !self.learned.is_empty() {
            out = edit_distance_suggestions(word, self.learned.iter().map(String::as_str), 8);
        }
        out
    }

    fn completions(&self, prefix: &str) -> Vec<String> {
        let mut out = self.backend.completions(prefix);
        let lower = prefix.to_lowercase();
        for w in &self.learned {
            if w.to_lowercase().starts_with(&lower) && !out.contains(w) {
                out.push(w.clone());
            }
        }
        out.sort();
        out
    }
}

fn learned_path() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(Path::new(&home).join(".local/share/obuntu-mac/LocalDictionary"))
}

fn load_learned() -> BTreeSet<String> {
    let Some(p) = learned_path() else { return BTreeSet::new() };
    std::fs::read_to_string(p)
        .map(|s| s.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_owned).collect())
        .unwrap_or_default()
}

fn save_learned(words: &BTreeSet<String>) {
    let Some(p) = learned_path() else { return };
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let body: String = words.iter().map(|w| format!("{w}\n")).collect();
    if std::fs::write(&p, body).is_ok() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600));
        }
    }
}

/// Splits `s` into `(utf16_offset, utf16_len, word_str)` tokens.
fn words_utf16(s: &str) -> Vec<(usize, usize, String)> {
    let mut out = Vec::new();
    let mut utf16 = 0usize;
    let mut start_u16 = 0usize;
    let mut buf = String::new();
    for ch in s.chars() {
        let w = ch.len_utf16();
        let in_word = ch.is_alphanumeric() || (ch == '\'' && !buf.is_empty());
        if in_word {
            if buf.is_empty() {
                start_u16 = utf16;
            }
            buf.push(ch);
        } else if !buf.is_empty() {
            while buf.ends_with('\'') {
                buf.pop();
            }
            if !buf.is_empty() {
                let len_u16: usize = buf.chars().map(char::len_utf16).sum();
                out.push((start_u16, len_u16, std::mem::take(&mut buf)));
            }
        }
        utf16 += w;
    }
    while buf.ends_with('\'') {
        buf.pop();
    }
    if !buf.is_empty() {
        let len_u16: usize = buf.chars().map(char::len_utf16).sum();
        out.push((start_u16, len_u16, buf));
    }
    out
}

fn slice_utf16(s: &str, range: NSRange) -> String {
    let units: Vec<u16> = s.encode_utf16().collect();
    if range.location >= units.len() {
        return String::new();
    }
    let end = range.location.saturating_add(range.length).min(units.len());
    String::from_utf16_lossy(&units[range.location..end])
}

fn checker() -> &'static Mutex<Checker> {
    static STATE: OnceLock<Mutex<Checker>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(Checker::new()))
}

static SHARED_EXISTS: AtomicBool = AtomicBool::new(false);
static NEXT_TAG: AtomicIsize = AtomicIsize::new(1);
static NEXT_SEQ: AtomicIsize = AtomicIsize::new(1);
static SHARED_INSTANCE: AtomicUsize = AtomicUsize::new(0);

// ---------------------------------------------------------------- ObjC methods

extern "C-unwind" fn sc_shared(cls: Id, _: Sel) -> Id {
    let existing = SHARED_INSTANCE.load(Ordering::Acquire);
    if existing != 0 {
        return existing as Id;
    }
    let obj = objc_alloc_init(cls as *const _);
    match SHARED_INSTANCE.compare_exchange(0, obj as usize, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => {
            SHARED_EXISTS.store(true, Ordering::Release);
            obj
        }
        Err(winner) => {
            obuntu_abi_objc::runtime::objc_release(obj);
            winner as Id
        }
    }
}
extern "C-unwind" fn sc_shared_exists(_: Id, _: Sel) -> bool {
    SHARED_EXISTS.load(Ordering::Acquire)
}
extern "C-unwind" fn sc_unique_tag(_: Id, _: Sel) -> isize {
    NEXT_TAG.fetch_add(1, Ordering::Relaxed)
}
extern "C-unwind" fn sc_bool_false(_: Id, _: Sel) -> bool {
    false
}
extern "C-unwind" fn sc_available_langs(_: Id, _: Sel) -> Id {
    let langs = checker().lock().unwrap_or_else(|e| e.into_inner()).backend.available_languages();
    array(langs.iter().map(|l| text(l)).collect())
}
extern "C-unwind" fn sc_user_langs(_: Id, _: Sel) -> Id {
    let lang = checker().lock().unwrap_or_else(|e| e.into_inner()).language.clone();
    array(vec![text(&lang)])
}
extern "C-unwind" fn sc_language(_: Id, _: Sel) -> Id {
    text(&checker().lock().unwrap_or_else(|e| e.into_inner()).language)
}
extern "C-unwind" fn sc_set_language(_: Id, _: Sel, lang: Id) -> bool {
    let Some(l) = string(lang) else { return false };
    checker().lock().unwrap_or_else(|e| e.into_inner()).language = l;
    true
}
extern "C-unwind" fn sc_auto_lang(_: Id, _: Sel) -> bool {
    checker().lock().unwrap_or_else(|e| e.into_inner()).auto_lang
}
extern "C-unwind" fn sc_set_auto_lang(_: Id, _: Sel, flag: bool) {
    checker().lock().unwrap_or_else(|e| e.into_inner()).auto_lang = flag;
}
extern "C-unwind" fn sc_count_words(_: Id, _: Sel, s: Id, _lang: Id) -> isize {
    string(s).map_or(0, |t| words_utf16(&t).len() as isize)
}

fn check_spelling_impl(s: Id, start: isize, lang: Id, wrap: bool, tag: isize, word_count: *mut isize) -> NSRange {
    let Some(txt) = string(s) else {
        if !word_count.is_null() {
            unsafe { *word_count = 0 };
        }
        return NSRange { location: NS_NOT_FOUND, length: 0 };
    };
    let tokens = words_utf16(&txt);
    if !word_count.is_null() {
        unsafe { *word_count = tokens.len() as isize };
    }
    let start_u16 = start.max(0) as usize;
    let mut guard = checker().lock().unwrap_or_else(|e| e.into_inner());
    let chosen = string(lang).filter(|l| !l.is_empty()).unwrap_or_else(|| guard.language.clone());
    for (loc, len, w) in tokens.iter().filter(|(loc, len, _)| loc + len > start_u16) {
        if !guard.is_valid(w, &chosen, tag) {
            return NSRange { location: *loc, length: *len };
        }
    }
    if wrap && start_u16 > 0 {
        for (loc, len, w) in tokens.iter().filter(|(loc, _, _)| *loc < start_u16) {
            if !guard.is_valid(w, &chosen, tag) {
                return NSRange { location: *loc, length: *len };
            }
        }
    }
    NSRange { location: NS_NOT_FOUND, length: 0 }
}

extern "C-unwind" fn sc_check_spelling_simple(_: Id, _: Sel, s: Id, start: isize) -> NSRange {
    check_spelling_impl(s, start, NIL, false, 0, std::ptr::null_mut())
}
extern "C-unwind" fn sc_check_spelling(
    _: Id,
    _: Sel,
    s: Id,
    start: isize,
    lang: Id,
    wrap: bool,
    tag: isize,
    word_count: *mut isize,
) -> NSRange {
    check_spelling_impl(s, start, lang, wrap, tag, word_count)
}
extern "C-unwind" fn sc_check_grammar(
    _: Id,
    _: Sel,
    _s: Id,
    _start: isize,
    _lang: Id,
    _wrap: bool,
    details: *mut Id,
) -> NSRange {
    if !details.is_null() {
        unsafe { *details = array(Vec::new()) };
    }
    NSRange { location: NS_NOT_FOUND, length: 0 }
}

fn check_string_results(s: Id, range: NSRange, types: u64, tag: isize) -> (Vec<Id>, Id, isize) {
    let txt = string(s).unwrap_or_default();
    let sub = slice_utf16(&txt, range);
    let tokens = words_utf16(&sub);
    let count = tokens.len() as isize;
    let lang = checker().lock().unwrap_or_else(|e| e.into_inner()).language.clone();
    let orth = send(class("NSOrthography"), "defaultOrthographyForLanguage:", &[text(&lang) as usize]);
    let mut out = Vec::new();
    if types & CHECK_ORTHOGRAPHY != 0 && range.length > 0 {
        out.push(make_checking_result(CHECK_ORTHOGRAPHY, range, orth));
    }
    if types & CHECK_SPELLING != 0 {
        let mut guard = checker().lock().unwrap_or_else(|e| e.into_inner());
        for (loc, len, w) in &tokens {
            if !guard.is_valid(w, &lang, tag) {
                let abs_range = NSRange { location: range.location + loc, length: *len };
                out.push(make_checking_result(CHECK_SPELLING, abs_range, NIL));
            }
        }
    }
    (out, orth, count)
}

extern "C-unwind" fn sc_check_string(
    _: Id,
    _: Sel,
    s: Id,
    range: NSRange,
    types: u64,
    _options: Id,
    tag: isize,
    out_orth: *mut Id,
    out_count: *mut isize,
) -> Id {
    let (res, orth, count) = check_string_results(s, range, types, tag);
    if !out_orth.is_null() {
        unsafe { *out_orth = orth };
    }
    if !out_count.is_null() {
        unsafe { *out_count = count };
    }
    array(res)
}

extern "C-unwind" fn sc_request_checking(
    _: Id,
    _: Sel,
    s: Id,
    range: NSRange,
    types: u64,
    _options: Id,
    tag: isize,
    completion: Id,
) -> isize {
    let seq = NEXT_SEQ.fetch_add(1, Ordering::Relaxed);
    let s_held = Held::new(s);
    let blk = keep_block(completion);
    if !blk.get().is_null() {
        obuntu_abi_darwin::queues::on_main_queue(move || {
            pooled(|| {
                let (res, orth, count) = check_string_results(s_held.get(), range, types, tag);
                let arr = array(res);
                call(blk.get(), &[seq as u64, arr as u64, orth as u64, count as u64]);
            });
        });
    }
    seq
}

extern "C-unwind" fn sc_guesses(_: Id, _: Sel, range: NSRange, s: Id, lang: Id, _tag: isize) -> Id {
    let word = string(s).map(|t| slice_utf16(&t, range)).unwrap_or_default();
    if word.is_empty() {
        return array(Vec::new());
    }
    let mut guard = checker().lock().unwrap_or_else(|e| e.into_inner());
    let chosen = string(lang).filter(|l| !l.is_empty()).unwrap_or_else(|| guard.language.clone());
    let out = guard.suggestions(&word, &chosen);
    array(out.iter().map(|w| text(w)).collect())
}
extern "C-unwind" fn sc_correction(_: Id, _: Sel, range: NSRange, s: Id, lang: Id, _tag: isize) -> Id {
    let word = string(s).map(|t| slice_utf16(&t, range)).unwrap_or_default();
    if word.is_empty() {
        return NIL;
    }
    let mut guard = checker().lock().unwrap_or_else(|e| e.into_inner());
    let chosen = string(lang).filter(|l| !l.is_empty()).unwrap_or_else(|| guard.language.clone());
    guard.suggestions(&word, &chosen).first().map_or(NIL, |w| text(w))
}
extern "C-unwind" fn sc_completions(_: Id, _: Sel, range: NSRange, s: Id, _lang: Id, _tag: isize) -> Id {
    let prefix = string(s).map(|t| slice_utf16(&t, range)).unwrap_or_default();
    let out = checker().lock().unwrap_or_else(|e| e.into_inner()).completions(&prefix);
    array(out.iter().map(|w| text(w)).collect())
}

extern "C-unwind" fn sc_learn(_: Id, _: Sel, word: Id) {
    let Some(w) = string(word).filter(|s| !s.is_empty()) else { return };
    let mut guard = checker().lock().unwrap_or_else(|e| e.into_inner());
    if guard.learned.insert(w) {
        save_learned(&guard.learned);
    }
}
extern "C-unwind" fn sc_unlearn(_: Id, _: Sel, word: Id) {
    let Some(w) = string(word) else { return };
    let mut guard = checker().lock().unwrap_or_else(|e| e.into_inner());
    if guard.learned.remove(&w) {
        save_learned(&guard.learned);
    }
}
extern "C-unwind" fn sc_has_learned(_: Id, _: Sel, word: Id) -> bool {
    let Some(w) = string(word) else { return false };
    checker().lock().unwrap_or_else(|e| e.into_inner()).learned.contains(&w)
}
extern "C-unwind" fn sc_ignore(_: Id, _: Sel, word: Id, tag: isize) {
    let Some(w) = string(word).filter(|s| !s.is_empty()) else { return };
    checker().lock().unwrap_or_else(|e| e.into_inner()).ignored.entry(tag).or_default().insert(w);
}
extern "C-unwind" fn sc_set_ignored(_: Id, _: Sel, words: Id, tag: isize) {
    let set: HashSet<String> = list(words).into_iter().filter_map(string).collect();
    checker().lock().unwrap_or_else(|e| e.into_inner()).ignored.insert(tag, set);
}
extern "C-unwind" fn sc_ignored(_: Id, _: Sel, tag: isize) -> Id {
    let guard = checker().lock().unwrap_or_else(|e| e.into_inner());
    let items: Vec<Id> = guard
        .ignored
        .get(&tag)
        .map(|s| s.iter().map(|w| text(w)).collect())
        .unwrap_or_default();
    array(items)
}
extern "C-unwind" fn sc_close_tag(_: Id, _: Sel, tag: isize) {
    checker().lock().unwrap_or_else(|e| e.into_inner()).ignored.remove(&tag);
}
extern "C-unwind" fn sc_accessory(_: Id, _: Sel) -> Id {
    checker().lock().unwrap_or_else(|e| e.into_inner()).accessory.get()
}
extern "C-unwind" fn sc_set_accessory(_: Id, _: Sel, view: Id) {
    checker().lock().unwrap_or_else(|e| e.into_inner()).accessory = Held::new(view);
}
extern "C-unwind" fn sc_noop1(_: Id, _: Sel, _a: Id) {}
extern "C-unwind" fn sc_noop2(_: Id, _: Sel, _a: Id, _b: Id) {}
extern "C-unwind" fn sc_noop0(_: Id, _: Sel) {}
extern "C-unwind" fn sc_nil(_: Id, _: Sel) -> Id {
    NIL
}
extern "C-unwind" fn sc_quotes(_: Id, _: Sel, _lang: Id) -> Id {
    array(["\u{201C}", "\u{201D}", "\u{2018}", "\u{2019}"].into_iter().map(text).collect())
}
extern "C-unwind" fn sc_replacements(_: Id, _: Sel) -> Id {
    objc_autorelease(obuntu_abi_foundation::collections::nsdict_from_pairs(Vec::new()))
}
extern "C-unwind" fn sc_menu_for_result(
    _: Id,
    _: Sel,
    _res: Id,
    _s: Id,
    _opts: Id,
    _loc: obuntu_abi_foundation::geometry::NSPoint,
    _view: Id,
) -> Id {
    NIL
}

pub fn register() {
    let cls = define::<u8>("NSSpellChecker", "NSObject");
    class_methods(cls, &[
        ("sharedSpellChecker", sc_shared as P),
        ("sharedSpellCheckerExists", sc_shared_exists as P),
        ("uniqueSpellDocumentTag", sc_unique_tag as P),
        ("isAutomaticTextReplacementEnabled", sc_bool_false as P),
        ("isAutomaticSpellingCorrectionEnabled", sc_bool_false as P),
        ("isAutomaticQuoteSubstitutionEnabled", sc_bool_false as P),
        ("isAutomaticDashSubstitutionEnabled", sc_bool_false as P),
        ("isAutomaticPeriodSubstitutionEnabled", sc_bool_false as P),
        ("isAutomaticTextCompletionEnabled", sc_bool_false as P),
        ("isAutomaticCapitalizationEnabled", sc_bool_false as P),
    ]);
    methods(cls, &[
        ("availableLanguages", sc_available_langs as P),
        ("userPreferredLanguages", sc_user_langs as P),
        ("language", sc_language as P),
        ("setLanguage:", sc_set_language as P),
        ("automaticallyIdentifiesLanguages", sc_auto_lang as P),
        ("setAutomaticallyIdentifiesLanguages:", sc_set_auto_lang as P),
        ("countWordsInString:language:", sc_count_words as P),
        ("checkSpellingOfString:startingAt:", sc_check_spelling_simple as P),
        ("checkSpellingOfString:startingAt:language:wrap:inSpellDocumentWithTag:wordCount:", sc_check_spelling as P),
        ("checkGrammarOfString:startingAt:language:wrap:inSpellDocumentWithTag:details:", sc_check_grammar as P),
        ("checkString:range:types:options:inSpellDocumentWithTag:orthography:wordCount:", sc_check_string as P),
        ("requestCheckingOfString:range:types:options:inSpellDocumentWithTag:completionHandler:", sc_request_checking as P),
        ("guessesForWordRange:inString:language:inSpellDocumentWithTag:", sc_guesses as P),
        ("correctionForWordRange:inString:language:inSpellDocumentWithTag:", sc_correction as P),
        ("completionsForPartialWordRange:inString:language:inSpellDocumentWithTag:", sc_completions as P),
        ("learnWord:", sc_learn as P),
        ("unlearnWord:", sc_unlearn as P),
        ("hasLearnedWord:", sc_has_learned as P),
        ("ignoreWord:inSpellDocumentWithTag:", sc_ignore as P),
        ("setIgnoredWords:inSpellDocumentWithTag:", sc_set_ignored as P),
        ("ignoredWordsInSpellDocumentWithTag:", sc_ignored as P),
        ("closeSpellDocumentWithTag:", sc_close_tag as P),
        ("accessoryView", sc_accessory as P),
        ("setAccessoryView:", sc_set_accessory as P),
        ("updateSpellingPanelWithMisspelledWord:", sc_noop1 as P),
        ("updateSpellingPanelWithGrammarString:detail:", sc_noop2 as P),
        ("updatePanels", sc_noop0 as P),
        ("dismissCorrectionIndicatorForView:", sc_noop1 as P),
        ("spellingPanel", sc_nil as P),
        ("substitutionsPanel", sc_nil as P),
        ("userQuotesArrayForLanguage:", sc_quotes as P),
        ("userReplacementsDictionary", sc_replacements as P),
        ("menuForResult:string:options:atLocation:inView:", sc_menu_for_result as P),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_counting_learned_and_ignored_words_work() {
        crate::init_appkit_classes();
        let sc = send(class("NSSpellChecker"), "sharedSpellChecker", &[]);
        assert!(!sc.is_null());
        assert!(asks(class("NSSpellChecker"), "sharedSpellCheckerExists", &[]));

        let n = send(sc, "countWordsInString:language:", &[text("Hello, world! It's Obuntu.") as usize, 0]) as isize;
        assert_eq!(n, 4);

        let tag1 = send(class("NSSpellChecker"), "uniqueSpellDocumentTag", &[]) as isize;
        let tag2 = send(class("NSSpellChecker"), "uniqueSpellDocumentTag", &[]) as isize;
        assert_ne!(tag1, tag2);

        send(sc, "ignoreWord:inSpellDocumentWithTag:", &[text("Obuntu") as usize, tag1 as usize]);
        let ignored = list(send(sc, "ignoredWordsInSpellDocumentWithTag:", &[tag1 as usize]));
        assert_eq!(ignored.len(), 1);
        assert_eq!(string(ignored[0]).as_deref(), Some("Obuntu"));
        send(sc, "closeSpellDocumentWithTag:", &[tag1 as usize]);
        assert!(list(send(sc, "ignoredWordsInSpellDocumentWithTag:", &[tag1 as usize])).is_empty());

        let w = text("ObuntuTestWord");
        send(sc, "learnWord:", &[w as usize]);
        assert!(asks(sc, "hasLearnedWord:", &[w as usize]));
        send(sc, "unlearnWord:", &[w as usize]);
        assert!(!asks(sc, "hasLearnedWord:", &[w as usize]));

        // Check edit-distance suggestions and completions directly on a small wordlist.
        let dict: HashSet<String> = ["apple", "application", "apply", "banana"].into_iter().map(str::to_owned).collect();
        let guesses = edit_distance_suggestions("aple", dict.iter().map(String::as_str), 4);
        assert_eq!(guesses.first().map(String::as_str), Some("apple"));
        let b = Backend::Wordlist(dict);
        assert_eq!(b.completions("appl"), vec!["apple", "application", "apply"]);
    }
}
