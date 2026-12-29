//! Uniform types: `UTType`, `kUTType…` and the functions of LaunchServices about them.
//!
//! What macOS declares is in `uttypes.txt`; an app's `Info.plist` adds its own. A tag nobody
//! declares has a dynamic type, whose identifier says what it is for, written as macOS does.
//!
//! Not provided: `UTTypeCopyDeclaringBundleURL`.

use crate::payload::pin_immortal;
use crate::support::*;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

pub const EXTENSION: &str = "public.filename-extension";
pub const MIME: &str = "public.mime-type";
const PASTEBOARD: &str = "com.apple.nspboard-type";
const OS_TYPE: &str = "com.apple.ostype";
const DATA: &str = "public.data";

#[derive(Clone, Default, Debug)]
struct Declaration {
    id: String,
    parents: Vec<String>,
    /// By tag class.
    tags: Vec<(String, Vec<String>)>,
    description: Option<String>,
    reference: Option<String>,
    version: Option<String>,
    declared: bool,
}
impl Declaration {
    fn tags(&self, class: &str) -> &[String] {
        self.tags.iter().find(|t| t.0 == class).map_or(&[], |t| &t.1)
    }
    fn has(&self, class: &str, tag: &str) -> bool {
        // Endings and MIME types are the same in capitals.
        self.tags(class).iter().any(|t| if class == EXTENSION || class == MIME { t.eq_ignore_ascii_case(tag) } else { t == tag })
    }
}

/// `(constant, declaration)` of macOS' own.
fn system() -> &'static [(&'static str, Declaration)] {
    static S: OnceLock<Vec<(&str, Declaration)>> = OnceLock::new();
    S.get_or_init(|| {
        let words = |s: &str| -> Vec<String> { s.split(',').filter(|w| !w.is_empty()).map(str::to_owned).collect() };
        include_str!("uttypes.txt")
            .lines()
            .map(|line| {
                let mut f = line.split('|');
                let mut next = || f.next().unwrap_or_default();
                let (constant, id, parents) = (next(), next(), next());
                let tags = [EXTENSION, MIME].iter().map(|c| (c.to_string(), words(next()))).filter(|t| !t.1.is_empty()).collect();
                let d = Declaration { id: id.into(), parents: words(parents), tags, description: Some(next().into()), declared: true, ..Default::default() };
                (constant, d)
            })
            .collect()
    })
}

fn texts(o: Id) -> Vec<String> {
    if is_a(o, "NSArray") { list(o).into_iter().filter_map(string).collect() } else { string(o).into_iter().collect() }
}
fn from_plist(o: Id) -> Option<Declaration> {
    let get = |o: Id, k: &str| send(o, "objectForKey:", &[text(k) as usize]);
    if !is_a(o, "NSDictionary") {
        return None;
    }
    let tags = get(o, "UTTypeTagSpecification");
    let tags = if is_a(tags, "NSDictionary") {
        list(send(tags, "allKeys", &[])).into_iter().filter_map(string).map(|k| (k.clone(), texts(get(tags, &k)))).collect()
    } else {
        Vec::new()
    };
    let one = |k: &str| texts(get(o, k)).into_iter().next();
    Some(Declaration {
        id: one("UTTypeIdentifier")?,
        parents: texts(get(o, "UTTypeConformsTo")),
        tags,
        description: one("UTTypeDescription"),
        reference: one("UTTypeReferenceURL"),
        version: one("UTTypeVersion"),
        declared: true,
    })
}

struct Known {
    /// Those the app exports, macOS' own, then those it only imports.
    all: Vec<Arc<Declaration>>,
    by_id: HashMap<String, usize>,
}
impl Known {
    fn new(exported: Vec<Declaration>, imported: Vec<Declaration>) -> Known {
        let mut k = Known { all: Vec::new(), by_id: HashMap::new() };
        for d in exported.into_iter().chain(system().iter().map(|s| s.1.clone())).chain(imported) {
            if let std::collections::hash_map::Entry::Vacant(e) = k.by_id.entry(d.id.to_lowercase()) {
                e.insert(k.all.len());
                k.all.push(Arc::new(d));
            }
        }
        k
    }
}
fn known() -> &'static Known {
    static K: OnceLock<Known> = OnceLock::new();
    K.get_or_init(|| {
        pooled(|| {
            let info = send(send(class("NSBundle"), "mainBundle", &[]), "infoDictionary", &[]);
            let of = |k: &str| {
                let all = if info.is_null() { NIL } else { send(info, "objectForKey:", &[text(k) as usize]) };
                if is_a(all, "NSArray") { list(all).into_iter().filter_map(from_plist).collect() } else { Vec::new() }
            };
            Known::new(of("UTExportedTypeDeclarations"), of("UTImportedTypeDeclarations"))
        })
    })
}
/// Types the app spoke of in code and declares nowhere.
fn undeclared() -> &'static Mutex<HashMap<String, Arc<Declaration>>> {
    static U: OnceLock<Mutex<HashMap<String, Arc<Declaration>>>> = OnceLock::new();
    U.get_or_init(Default::default)
}
fn find(id: &str) -> Option<Arc<Declaration>> {
    let key = id.to_lowercase();
    let k = known();
    k.by_id
        .get(&key)
        .map(|&i| k.all[i].clone())
        .or_else(|| undeclared().lock().unwrap_or_else(|e| e.into_inner()).get(&key).cloned())
        .or_else(|| dynamic(id).map(Arc::new))
}

// ---------------------------------------------------------------- Dynamic types

const LETTERS: &[u8; 32] = b"abcdefghkmnpqrstuvwxyz0123456789\0".first_chunk().unwrap();
/// What has a digit of its own in a dynamic identifier.
const SHORT: [&str; 16] = [
    "UTTypeConformsTo",
    EXTENSION,
    OS_TYPE,
    MIME,
    PASTEBOARD,
    "public.url-scheme",
    DATA,
    "public.text",
    "public.plain-text",
    "public.utf16-plain-text",
    "com.apple.traditional-mac-plain-text",
    "public.image",
    "public.video",
    "public.audio",
    "public.directory",
    "public.folder",
];
fn dynamic_id(class: &str, tag: &str, parents: &[&str]) -> String {
    let short = |s: &str| match SHORT.iter().position(|x| *x == s) {
        Some(i) => format!("{i:X}"),
        None => s.chars().flat_map(|c| if "?:=,\\".contains(c) { vec!['\\', c] } else { vec![c] }).collect(),
    };
    let parents: Vec<String> = parents.iter().map(|p| short(p)).collect();
    // A tag is written out even when it is one of the names above.
    let tag: String = tag.chars().flat_map(|c| if "?:=,\\".contains(c) { vec!['\\', c] } else { vec![c] }).collect();
    let said = format!("?0={}:{}={tag}", parents.join(","), short(class));
    let (mut r, mut bits, mut n) = (String::from("dyn.a"), 0u32, 0);
    for b in said.bytes() {
        bits = bits << 8 | b as u32;
        n += 8;
        while n >= 5 {
            n -= 5;
            r.push(LETTERS[(bits >> n & 31) as usize] as char);
        }
    }
    if n > 0 {
        r.push(LETTERS[(bits << (5 - n) & 31) as usize] as char);
    }
    r
}
fn dynamic(id: &str) -> Option<Declaration> {
    let (mut said, mut bits, mut n) = (Vec::new(), 0u32, 0);
    for c in id.strip_prefix("dyn.a")?.bytes() {
        bits = bits << 5 | LETTERS.iter().position(|l| *l == c)? as u32;
        n += 5;
        if n >= 8 {
            n -= 8;
            said.push((bits >> n) as u8);
        }
    }
    let said = String::from_utf8(said).ok()?;
    // Words, each with the mark that ends it.
    let (mut words, mut word, mut chars) = (Vec::new(), String::new(), said.strip_prefix('?')?.chars());
    while let Some(c) = chars.next() {
        match c {
            '\\' => word.push(chars.next()?),
            ':' | '=' | ',' => words.push((std::mem::take(&mut word), c)),
            c => word.push(c),
        }
    }
    words.push((word, ':'));
    let long = |s: &str| match s.as_bytes() {
        [_] => usize::from_str_radix(s, 16).map_or(s.to_owned(), |i| SHORT[i].to_owned()),
        _ => s.to_owned(),
    };
    let mut d = Declaration { id: id.into(), ..Default::default() };
    let mut key = String::new();
    for (w, end) in words {
        if end == '=' {
            key = long(&w);
        } else if key == SHORT[0] {
            d.parents.push(long(&w));
        } else if let Some(t) = d.tags.iter_mut().find(|t| t.0 == key) {
            t.1.push(w);
        } else {
            d.tags.push((key.clone(), vec![w]));
        }
    }
    Some(d)
}

// ---------------------------------------------------------------- What is asked

/// Every type this is a kind of, itself not among them, nearest first.
fn ancestors(id: &str) -> Vec<String> {
    let (mut all, mut seen) = (Vec::new(), HashSet::from([id.to_lowercase()]));
    let mut next = vec![id.to_owned()];
    while !next.is_empty() {
        next = next.iter().filter_map(|t| find(t)).flat_map(|d| d.parents.clone()).filter(|p| seen.insert(p.to_lowercase())).collect();
        all.extend(next.iter().cloned());
    }
    all
}
/// Whether a type is another or a kind of it.
pub fn conforms(id: &str, to: &str) -> bool {
    id.eq_ignore_ascii_case(to) || ancestors(id).iter().any(|a| a.eq_ignore_ascii_case(to))
}
/// The declared types with a tag, those that are a kind of `kind`.
fn tagged(class: &str, tag: &str, kind: Option<&str>) -> Vec<String> {
    known().all.iter().filter(|d| d.has(class, tag) && kind.is_none_or(|k| conforms(&d.id, k))).map(|d| d.id.clone()).collect()
}
fn type_for(class: &str, tag: &str, kind: Option<&str>) -> Option<String> {
    if tag.is_empty() {
        return None;
    }
    Some(tagged(class, tag, kind).into_iter().next().unwrap_or_else(|| dynamic_id(class, tag, &[kind.unwrap_or(DATA)])))
}
/// The type of data with a file name ending.
pub fn for_extension(ending: &str) -> Option<String> {
    type_for(EXTENSION, ending, Some(DATA))
}
/// The type of data the web calls this.
pub fn for_mime(mime: &str) -> Option<String> {
    type_for(MIME, mime, Some(DATA)).filter(|_| mime.contains('/'))
}
/// The names a type has in a tag class, the preferred one first.
pub fn tags(id: &str, class: &str) -> Vec<String> {
    find(id).map(|d| d.tags(class).to_vec()).unwrap_or_default()
}
/// A type's preferred name in a tag class, or that of what it is a kind of when it has none.
fn preferred(id: &str, class: &str) -> Option<String> {
    tags(id, class).into_iter().next()
}
/// The endings of files that are of a type, kinds of it included; `None` when any may be.
pub fn endings(id: &str) -> Option<Vec<String>> {
    let any = ["public.item", "public.content", DATA];
    if any.iter().any(|a| a.eq_ignore_ascii_case(id)) {
        return None;
    }
    let mut all = tags(id, EXTENSION);
    let kinds = known().all.iter().filter(|d| !d.id.eq_ignore_ascii_case(id) && conforms(&d.id, id));
    all.extend(kinds.flat_map(|d| d.tags(EXTENSION).to_vec()));
    let mut seen = HashSet::new();
    all.retain(|e| seen.insert(e.clone()));
    Some(all)
}
fn description(id: &str) -> Option<String> {
    let of = |id: &str| find(id).and_then(|d| d.description.clone());
    of(id).filter(|d| !d.is_empty())
}
/// The type of what is at a path; nothing when nothing is.
pub fn of_file(path: &Path) -> Option<String> {
    use std::os::unix::fs::PermissionsExt;
    let meta = std::fs::symlink_metadata(path).ok()?;
    let ending = path.extension().and_then(|e| e.to_str()).unwrap_or_default();
    let kind = meta.file_type();
    Some(if kind.is_symlink() {
        "public.symlink".into()
    } else if kind.is_dir() {
        let package = tagged(EXTENSION, ending, Some("public.directory")).into_iter().next();
        package.unwrap_or_else(|| if path.parent().is_none() { "public.volume" } else { "public.folder" }.into())
    } else if !ending.is_empty() {
        for_extension(ending)?
    } else if meta.permissions().mode() & 0o111 != 0 {
        "public.unix-executable".into()
    } else {
        DATA.into()
    })
}
/// Whether the folder at a path is shown as one thing.
pub fn is_package(path: &Path) -> bool {
    path.is_dir() && of_file(path).is_some_and(|t| conforms(&t, "com.apple.package"))
}

// ---------------------------------------------------------------- UTType

/// The one object of a type. Constants are made before the app's own declarations can be read.
fn object(id: &str) -> Id {
    static ALL: OnceLock<Mutex<HashMap<String, usize>>> = OnceLock::new();
    let mut all = ALL.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    *all.entry(id.to_lowercase()).or_insert_with(|| {
        pin_immortal(crate::payload::alloc_with_payload(class("UTType") as *const _, Mutex::new(id.to_owned()))) as usize
    }) as Id
}
/// The `UTType` with an identifier; nil when nobody declares it.
pub fn uttype(id: &str) -> Id {
    find(id).map_or(NIL, |d| object(&d.id))
}
/// The identifier of a `UTType`; nothing for anything else.
pub fn id_of(o: Id) -> Option<String> {
    if is_a(o, "UTType") { Some(with::<String, _>(o, |s| s.clone())) } else { None }
}
fn me(o: Id) -> String {
    id_of(o).unwrap_or_default()
}
fn or_nil(id: Option<String>) -> Id {
    id.map_or(NIL, |i| uttype(&i))
}
fn text_or_nil(t: Option<String>) -> Id {
    t.map_or(NIL, |t| text(&t))
}
fn objects(ids: Vec<String>) -> Vec<Id> {
    ids.iter().map(|i| object(i)).collect()
}

extern "C-unwind" fn t_identified(_: Id, _: Sel, id: Id) -> Id {
    or_nil(string(id))
}
extern "C-unwind" fn t_extension(_: Id, _: Sel, ending: Id) -> Id {
    or_nil(string(ending).and_then(|e| for_extension(&e)))
}
extern "C-unwind" fn t_extension_of(_: Id, _: Sel, ending: Id, kind: Id) -> Id {
    or_nil(string(ending).and_then(|e| type_for(EXTENSION, &e, id_of(kind).as_deref())))
}
extern "C-unwind" fn t_mime(_: Id, _: Sel, mime: Id) -> Id {
    or_nil(string(mime).and_then(|m| for_mime(&m)))
}
extern "C-unwind" fn t_mime_of(_: Id, _: Sel, mime: Id, kind: Id) -> Id {
    or_nil(string(mime).filter(|m| m.contains('/')).and_then(|m| type_for(MIME, &m, id_of(kind).as_deref())))
}
extern "C-unwind" fn t_tag(_: Id, _: Sel, tag: Id, class: Id, kind: Id) -> Id {
    let (Some(tag), Some(class)) = (string(tag), string(class)) else { return NIL };
    or_nil(type_for(&class, &tag, id_of(kind).as_deref()))
}
extern "C-unwind" fn t_all(_: Id, _: Sel, tag: Id, class: Id, kind: Id) -> Id {
    let (Some(tag), Some(class)) = (string(tag), string(class)) else { return array(Vec::new()) };
    let kind = id_of(kind);
    let mut all = tagged(&class, &tag, kind.as_deref());
    if all.is_empty() {
        all.extend(type_for(&class, &tag, kind.as_deref()));
    }
    array(all.iter().map(|i| uttype(i)).collect())
}
/// A type the app says it declares, which is one even if it forgot to.
fn said(id: Id, kind: Id) -> Id {
    let Some(id) = string(id).filter(|i| !i.is_empty()) else { return NIL };
    if find(&id).is_none() {
        let parents = vec![id_of(kind).unwrap_or(DATA.into())];
        let d = Declaration { id: id.clone(), parents, ..Default::default() };
        undeclared().lock().unwrap_or_else(|e| e.into_inner()).insert(id.to_lowercase(), Arc::new(d));
    }
    uttype(&id)
}
extern "C-unwind" fn t_said(_: Id, _: Sel, id: Id) -> Id {
    said(id, NIL)
}
extern "C-unwind" fn t_said_of(_: Id, _: Sel, id: Id, kind: Id) -> Id {
    said(id, kind)
}

extern "C-unwind" fn t_id(this: Id, _: Sel) -> Id {
    text(&me(this))
}
extern "C-unwind" fn t_ending(this: Id, _: Sel) -> Id {
    text_or_nil(preferred(&me(this), EXTENSION))
}
extern "C-unwind" fn t_preferred_mime(this: Id, _: Sel) -> Id {
    text_or_nil(preferred(&me(this), MIME))
}
extern "C-unwind" fn t_description(this: Id, _: Sel) -> Id {
    text_or_nil(description(&me(this)))
}
extern "C-unwind" fn t_version(this: Id, _: Sel) -> Id {
    let v = find(&me(this)).and_then(|d| d.version.as_ref()?.trim().parse::<f64>().ok());
    v.map_or(NIL, |v| obuntu_abi_objc::dispatch::objc_autorelease(if v.fract() == 0.0 { crate::values::nsnumber_int(v as i64) } else { crate::values::nsnumber_double(v) }))
}
extern "C-unwind" fn t_reference(this: Id, _: Sel) -> Id {
    let u = find(&me(this)).and_then(|d| d.reference.clone());
    u.map_or(NIL, |u| send(class("NSURL"), "URLWithString:", &[text(&u) as usize]))
}
extern "C-unwind" fn t_dynamic(this: Id, _: Sel) -> bool {
    me(this).starts_with("dyn.")
}
extern "C-unwind" fn t_declared(this: Id, _: Sel) -> bool {
    find(&me(this)).is_some_and(|d| d.declared)
}
extern "C-unwind" fn t_public(this: Id, _: Sel) -> bool {
    me(this).starts_with("public.")
}
extern "C-unwind" fn t_tags(this: Id, _: Sel) -> Id {
    let all = send(class("NSMutableDictionary"), "dictionary", &[]);
    for (k, v) in find(&me(this)).map(|d| d.tags.clone()).unwrap_or_default() {
        let v = array(v.iter().map(|t| text(t)).collect());
        send(all, "setObject:forKey:", &[v as usize, text(&k) as usize]);
    }
    all
}
extern "C-unwind" fn t_supertypes(this: Id, _: Sel) -> Id {
    send(class("NSSet"), "setWithArray:", &[array(objects(ancestors(&me(this)))) as usize])
}
extern "C-unwind" fn t_conforms(this: Id, _: Sel, other: Id) -> bool {
    id_of(other).is_some_and(|o| conforms(&me(this), &o))
}
extern "C-unwind" fn t_below(this: Id, _: Sel, other: Id) -> bool {
    id_of(other).is_some_and(|o| this != other && conforms(&me(this), &o))
}
extern "C-unwind" fn t_above(this: Id, _: Sel, other: Id) -> bool {
    id_of(other).is_some_and(|o| this != other && conforms(&o, &me(this)))
}
extern "C-unwind" fn t_equal(this: Id, _: Sel, other: Id) -> bool {
    this == other || id_of(other).is_some_and(|o| o.eq_ignore_ascii_case(&me(this)))
}
extern "C-unwind" fn t_hash(this: Id, _: Sel) -> usize {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    me(this).to_lowercase().hash(&mut h);
    h.finish() as usize
}
extern "C-unwind" fn t_encode(this: Id, _: Sel, coder: Id) {
    send(coder, "encodeObject:forKey:", &[text(&me(this)) as usize, text("identifier") as usize]);
}
extern "C-unwind" fn t_decode(_: Id, _: Sel, coder: Id) -> Id {
    said(send(coder, "decodeObjectForKey:", &[text("identifier") as usize]), NIL)
}
extern "C-unwind" fn yes(_: Id, _: Sel) -> bool {
    true
}

/// `name` with the ending of a type, unless it already has one of its endings.
fn named(name: &str, kind: Id) -> String {
    let Some(kind) = id_of(kind) else { return name.into() };
    let now = Path::new(name).extension().and_then(|e| e.to_str()).unwrap_or_default();
    match preferred(&kind, EXTENSION) {
        Some(e) if !tags(&kind, EXTENSION).iter().any(|t| t.eq_ignore_ascii_case(now)) => format!("{name}.{e}"),
        _ => name.into(),
    }
}
extern "C-unwind" fn appending_component(this: Id, _: Sel, name: Id, kind: Id) -> Id {
    let name = named(&string(name).unwrap_or_default(), kind);
    if is_a(this, "NSURL") {
        let folder = id_of(kind).is_some_and(|k| conforms(&k, "public.directory"));
        send(this, "URLByAppendingPathComponent:isDirectory:", &[text(&name) as usize, folder as usize])
    } else {
        send(this, "stringByAppendingPathComponent:", &[text(&name) as usize])
    }
}
extern "C-unwind" fn appending_ending(this: Id, _: Sel, kind: Id) -> Id {
    let last = string(send(this, "lastPathComponent", &[])).unwrap_or_default();
    let new = named(&last, kind);
    match new.strip_prefix(&format!("{last}.")) {
        Some(e) => send(this, if is_a(this, "NSURL") { "URLByAppendingPathExtension:" } else { "stringByAppendingPathExtension:" }, &[text(e) as usize]),
        None => this,
    }
}

// ---------------------------------------------------------------- LaunchServices

/// An owned string, or nil.
fn own(t: Option<String>) -> Id {
    t.map_or(NIL, |t| crate::strings::nsstring_from_str(&t))
}
fn own_list(all: Vec<String>) -> Id {
    if all.is_empty() { NIL } else { objc_retain(array(all.iter().map(|t| text(t)).collect())) }
}
extern "C" fn ut_equal(a: Id, b: Id) -> bool {
    matches!((string(a), string(b)), (Some(a), Some(b)) if a.eq_ignore_ascii_case(&b))
}
extern "C" fn ut_conforms(a: Id, b: Id) -> bool {
    matches!((string(a), string(b)), (Some(a), Some(b)) if conforms(&a, &b))
}
extern "C" fn ut_for_tag(class: Id, tag: Id, kind: Id) -> Id {
    let (Some(class), Some(tag)) = (string(class), string(tag)) else { return NIL };
    own(type_for(&class, &tag, string(kind).as_deref()))
}
extern "C" fn ut_all_for_tag(class: Id, tag: Id, kind: Id) -> Id {
    let (Some(class), Some(tag)) = (string(class), string(tag)) else { return NIL };
    let mut all = tagged(&class, &tag, string(kind).as_deref());
    if all.is_empty() {
        all.extend(type_for(&class, &tag, string(kind).as_deref()));
    }
    own_list(all)
}
extern "C" fn ut_tag(id: Id, class: Id) -> Id {
    let (Some(id), Some(class)) = (string(id), string(class)) else { return NIL };
    own(preferred(&id, &class))
}
extern "C" fn ut_tags(id: Id, class: Id) -> Id {
    let (Some(id), Some(class)) = (string(id), string(class)) else { return NIL };
    own_list(tags(&id, &class))
}
extern "C" fn ut_description(id: Id) -> Id {
    own(string(id).and_then(|i| description(&i)))
}
extern "C" fn ut_declared(id: Id) -> bool {
    string(id).and_then(|i| find(&i)).is_some_and(|d| d.declared)
}
extern "C" fn ut_dynamic(id: Id) -> bool {
    string(id).is_some_and(|i| i.starts_with("dyn."))
}
extern "C" fn ut_declaration(id: Id) -> Id {
    let Some(d) = string(id).and_then(|i| find(&i)).filter(|d| d.declared) else { return NIL };
    let all = send(class("NSMutableDictionary"), "dictionary", &[]);
    let put = |to: Id, k: &str, v: Id| {
        send(to, "setObject:forKey:", &[v as usize, text(k) as usize]);
    };
    let strings = |v: &[String]| array(v.iter().map(|t| text(t)).collect());
    put(all, "UTTypeIdentifier", text(&d.id));
    if !d.parents.is_empty() {
        put(all, "UTTypeConformsTo", strings(&d.parents));
    }
    for (k, v) in [("UTTypeDescription", &d.description), ("UTTypeReferenceURL", &d.reference), ("UTTypeVersion", &d.version)] {
        if let Some(v) = v {
            put(all, k, text(v));
        }
    }
    if !d.tags.is_empty() {
        let tags = send(class("NSMutableDictionary"), "dictionary", &[]);
        d.tags.iter().for_each(|(k, v)| put(tags, k, strings(v)));
        put(all, "UTTypeTagSpecification", tags);
    }
    objc_retain(all)
}
/// An `OSType` as the text of a tag, and back.
extern "C" fn ut_from_os_type(code: u32) -> Id {
    let bytes = code.to_be_bytes();
    own(Some(if code == 0 { String::new() } else { bytes.iter().map(|&b| b as char).collect() }))
}
extern "C" fn ut_to_os_type(t: Id) -> u32 {
    let mut code = [b' '; 4];
    let t = string(t).unwrap_or_default();
    if t.is_empty() {
        return 0;
    }
    t.chars().take(4).enumerate().for_each(|(i, c)| code[i] = c as u32 as u8);
    u32::from_be_bytes(code)
}

/// `kUTType…` with names of their own: `(name, identifier)`.
const OLDER: &[(&str, &str)] = &[
    ("AliasRecord", "com.apple.alias-record"),
    ("AppleICNS", "com.apple.icns"),
    ("ApplicationFile", "com.apple.application-file"),
    ("AssemblyLanguageSource", "public.assembly-source"),
    ("AudioInterchangeFileFormat", "public.aiff-audio"),
    ("AVIMovie", "public.avi"),
    ("Bzip2Archive", "public.bzip2-archive"),
    ("ElectronicPublication", "org.idpf.epub-container"),
    ("GNUZipArchive", "org.gnu.gnu-zip-archive"),
    ("InkText", "com.apple.ink.inktext"),
    ("JavaArchive", "com.sun.java-archive"),
    ("JavaClass", "com.sun.java-class"),
    ("JavaSource", "com.sun.java-source"),
    ("JPEG2000", "public.jpeg-2000"),
    ("MIDIAudio", "public.midi-audio"),
    ("MPEG4", "public.mpeg-4"),
    ("PICT", "com.apple.pict"),
    ("QuickTimeImage", "com.apple.quicktime-image"),
    ("RawImage", "public.camera-raw-image"),
    ("ScalableVectorGraphics", "public.svg-image"),
    ("3DContent", "public.3d-content"),
    ("ToDoItem", "public.to-do-item"),
    ("TXNTextAndMultimediaData", "com.apple.txn.text-multimedia-data"),
    ("UniversalSceneDescription", "com.pixar.universal-scene-description"),
    ("UniversalSceneDescriptionMobile", "com.pixar.universal-scene-description-mobile"),
    ("URLName", "public.url-name"),
    ("WaveformAudio", "com.microsoft.waveform-audio"),
    ("WindowsExecutable", "com.microsoft.windows-executable"),
    ("ZipArchive", "public.zip-archive"),
];

pub fn register() {
    let c = define::<String>("UTType", "NSObject");
    class_methods(c, &[
        ("typeWithIdentifier:", t_identified as P),
        ("typeWithFilenameExtension:", t_extension as P),
        ("typeWithFilenameExtension:conformingToType:", t_extension_of as P),
        ("typeWithMIMEType:", t_mime as P),
        ("typeWithMIMEType:conformingToType:", t_mime_of as P),
        ("typeWithTag:tagClass:conformingToType:", t_tag as P),
        ("typesWithTag:tagClass:conformingToType:", t_all as P),
        ("exportedTypeWithIdentifier:", t_said as P),
        ("exportedTypeWithIdentifier:conformingToType:", t_said_of as P),
        ("importedTypeWithIdentifier:", t_said as P),
        ("importedTypeWithIdentifier:conformingToType:", t_said_of as P),
        ("supportsSecureCoding", yes as P),
    ]);
    methods(c, &[
        ("identifier", t_id as P),
        ("description", t_id as P),
        ("preferredFilenameExtension", t_ending as P),
        ("preferredMIMEType", t_preferred_mime as P),
        ("localizedDescription", t_description as P),
        ("version", t_version as P),
        ("referenceURL", t_reference as P),
        ("isDynamic", t_dynamic as P),
        ("isDeclared", t_declared as P),
        ("isPublicType", t_public as P),
        ("tags", t_tags as P),
        ("supertypes", t_supertypes as P),
        ("conformsToType:", t_conforms as P),
        ("isSubtypeOfType:", t_below as P),
        ("isSupertypeOfType:", t_above as P),
        ("isEqual:", t_equal as P),
        ("hash", t_hash as P),
        ("copyWithZone:", same as P),
        ("encodeWithCoder:", t_encode as P),
        ("initWithCoder:", t_decode as P),
    ]);
    methods(class("NSString"), &[
        ("stringByAppendingPathComponent:conformingToType:", appending_component as P),
        ("stringByAppendingPathExtensionForType:", appending_ending as P),
    ]);
    methods(class("NSURL"), &[
        ("URLByAppendingPathComponent:conformingToType:", appending_component as P),
        ("URLByAppendingPathExtensionForType:", appending_ending as P),
    ]);
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    static CELLS: OnceLock<Vec<(&'static str, usize)>> = OnceLock::new();
    let cells = CELLS.get_or_init(|| {
        let cell = |o: Id| Box::leak(Box::new(o as usize)) as *const usize as usize;
        let words = |t: &str| cell(pin_immortal(crate::strings::nsstring_from_str(t)));
        let name = |n: String| -> &'static str { n.leak() };
        let mut all = Vec::new();
        for (constant, d) in system().iter().filter(|s| !s.0.is_empty()) {
            all.push((name(format!("_UTType{constant}")), cell(object(&d.id))));
            all.push((name(format!("_kUTType{constant}")), words(&d.id)));
        }
        all.extend(OLDER.iter().map(|(n, id)| (name(format!("_kUTType{n}")), words(id))));
        for (n, class) in [("FilenameExtension", EXTENSION), ("MIMEType", MIME), ("NSPboardType", PASTEBOARD), ("OSType", OS_TYPE)] {
            all.push((name(format!("_kUTTagClass{n}")), words(class)));
            all.push((name(format!("_UTTagClass{n}")), words(class)));
        }
        for k in ["Exported", "Imported"] {
            all.push((name(format!("_kUT{k}TypeDeclarationsKey")), words(&format!("UT{k}TypeDeclarations"))));
        }
        for k in ["Identifier", "TagSpecification", "ConformsTo", "Description", "IconFile", "ReferenceURL", "Version"] {
            all.push((name(format!("_kUTType{k}Key")), words(&format!("UTType{k}"))));
        }
        all
    });
    syms.extend(cells.iter().copied());
    let functions: &[(&'static str, P)] = &[
        ("_UTTypeEqual", ut_equal as P),
        ("_UTTypeConformsTo", ut_conforms as P),
        ("_UTTypeCreatePreferredIdentifierForTag", ut_for_tag as P),
        ("_UTTypeCreateAllIdentifiersForTag", ut_all_for_tag as P),
        ("_UTTypeCopyPreferredTagWithClass", ut_tag as P),
        ("_UTTypeCopyAllTagsWithClass", ut_tags as P),
        ("_UTTypeCopyDescription", ut_description as P),
        ("_UTTypeCopyDeclaration", ut_declaration as P),
        ("_UTTypeIsDeclared", ut_declared as P),
        ("_UTTypeIsDynamic", ut_dynamic as P),
        ("_UTCreateStringForOSType", ut_from_os_type as P),
        ("_UTGetOSTypeFromString", ut_to_os_type as P),
    ];
    syms.extend(functions.iter().map(|&(n, f)| (n, f as usize)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_types_nobody_declares_are_macos_own() {
        // Both are from Macs.
        let lisp = "dyn.ah62d4rv4gq81k3p2su11uppqrf31appxr741e25f";
        assert_eq!(dynamic_id(MIME, "text/x-lisp-source", &[DATA]), lisp);
        assert_eq!(dynamic_id(EXTENSION, "bmd", &[DATA]), "dyn.ah62d4rv4ge80e5pe");
        let d = dynamic(lisp).unwrap();
        assert_eq!((d.parents, d.tags), (vec![DATA.to_string()], vec![(MIME.to_string(), vec!["text/x-lisp-source".to_string()])]));
        let odd = dynamic(&dynamic_id("a:b", "x=\\,?6", &["public.image", "com.x.y"])).unwrap();
        assert_eq!((odd.parents, odd.tags), (vec!["public.image".to_string(), "com.x.y".into()], vec![("a:b".to_string(), vec!["x=\\,?6".to_string()])]));
        assert!(dynamic("dyn.a!").is_none() && dynamic("public.data").is_none());
        assert_eq!(for_extension("6").and_then(|t| preferred(&t, EXTENSION)).as_deref(), Some("6"));
    }

    #[test]
    fn an_app_asks_what_a_type_is() {
        crate::init_foundation_classes();
        let t = class("UTType");
        let named = |s: &str, a: &str| send(t, s, &[text(a) as usize]);
        let says = |o: Id, m: &str| string(send(o, m, &[]));
        let png = named("typeWithFilenameExtension:", "PNG");
        assert_eq!((says(png, "identifier").as_deref(), says(png, "preferredMIMEType").as_deref()), (Some("public.png"), Some("image/png")));
        assert_eq!(named("typeWithMIMEType:", "image/png"), png);
        let mut syms = HashMap::new();
        register_symbols(&mut syms);
        let constant = |n: &str| unsafe { *(syms[n] as *const Id) };
        assert_eq!(constant("_UTTypePNG"), png);
        assert_eq!(string(constant("_kUTTypeGIF")).as_deref(), Some("com.compuserve.gif"));
        let image = constant("_UTTypeImage") as usize;
        assert!(asks(png, "conformsToType:", &[image]) && asks(png, "isSubtypeOfType:", &[image]) && asks(image as Id, "isSupertypeOfType:", &[png as usize]));
        assert!(!asks(png, "isSubtypeOfType:", &[png as usize]) && !asks(png, "conformsToType:", &[constant("_UTTypeText") as usize]));
        assert!(asks(send(png, "supertypes", &[]), "containsObject:", &[constant("_UTTypeItem") as usize]));
        // A tag nobody has, one that is of another kind, and an identifier nobody has.
        let odd = named("typeWithFilenameExtension:", "zork");
        assert!(asks(odd, "isDynamic", &[]) && !asks(odd, "isDeclared", &[]) && asks(odd, "conformsToType:", &[constant("_UTTypeData") as usize]));
        assert_eq!(says(odd, "preferredFilenameExtension").as_deref(), Some("zork"));
        let app = [text("app") as usize, constant("_UTTagClassFilenameExtension") as usize];
        assert_eq!(says(send(t, "typeWithTag:tagClass:conformingToType:", &[app[0], app[1], constant("_UTTypeDirectory") as usize]), "identifier").as_deref(), Some("com.apple.application-bundle"));
        assert!(named("typeWithIdentifier:", "org.example.nobody").is_null());
        let mine = send(t, "exportedTypeWithIdentifier:conformingToType:", &[text("org.example.mine") as usize, image]);
        assert!(asks(mine, "conformsToType:", &[image]) && !asks(mine, "isDeclared", &[]));
        // Names of files.
        let join = |a: &str, k: Id| string(send(text("/x"), "stringByAppendingPathComponent:conformingToType:", &[text(a) as usize, k as usize]));
        assert_eq!((join("a", png).as_deref(), join("a.png", png).as_deref()), (Some("/x/a.png"), Some("/x/a.png")));
        let url = send(send(class("NSURL"), "fileURLWithPath:", &[text("/x/b") as usize]), "URLByAppendingPathExtensionForType:", &[png as usize]);
        assert_eq!(string(send(url, "path", &[])).as_deref(), Some("/x/b.png"));
        assert_eq!(endings("public.image").map(|e| e.contains(&"webp".into()) && e.contains(&"jpg".into())), Some(true));
        assert_eq!(endings("public.data"), None);
        // LaunchServices, with text.
        let id = ut_for_tag(text(MIME), text("application/pdf"), NIL);
        assert_eq!(string(id).as_deref(), Some("com.adobe.pdf"));
        assert!(ut_conforms(id, text("public.composite-content")) && ut_equal(id, text("COM.Adobe.PDF")));
        assert_eq!((ut_to_os_type(text("TEXT")), string(ut_from_os_type(0x5445_5854)).as_deref()), (0x5445_5854, Some("TEXT")));
    }

    #[test]
    fn an_apps_own_declarations_are_known() {
        crate::init_foundation_classes();
        let plist = "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>UTTypeIdentifier</key><string>org.example.drawing</string><key>UTTypeConformsTo</key><string>public.image</string><key>UTTypeVersion</key><string>2</string><key>UTTypeTagSpecification</key><dict><key>public.filename-extension</key><array><string>drw</string></array></dict></dict></plist>";
        let data = send(text(plist), "dataUsingEncoding:", &[4]);
        let d = from_plist(send(class("NSPropertyListSerialization"), "propertyListWithData:options:format:error:", &[data as usize])).unwrap();
        let png = Declaration { id: "public.png".into(), ..Default::default() };
        let k = Known::new(vec![d], vec![png]);
        let mine = &k.all[0];
        assert_eq!((mine.id.as_str(), mine.parents[0].as_str(), mine.has(EXTENSION, "DRW")), ("org.example.drawing", "public.image", true));
        // What an app says of macOS' own types does not change them.
        assert_eq!(k.all[k.by_id["public.png"]].parents, ["public.image"]);
    }

    #[test]
    fn files_have_types() {
        crate::init_foundation_classes();
        let dir = std::env::temp_dir().join(format!("uttypes-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("A.app")).unwrap();
        std::fs::create_dir_all(dir.join("plain")).unwrap();
        for f in ["a.PNG", "b"] {
            std::fs::write(dir.join(f), "x").unwrap();
        }
        let of = |n: &str| of_file(&dir.join(n));
        assert_eq!(of("a.PNG").as_deref(), Some("public.png"));
        assert_eq!((of("b").as_deref(), of("plain").as_deref(), of("none")), (Some("public.data"), Some("public.folder"), None));
        assert!(is_package(&dir.join("A.app")) && !is_package(&dir.join("plain")));
        let url = send(class("NSURL"), "fileURLWithPath:", &[text(dir.join("a.PNG").to_str().unwrap()) as usize]);
        let mut found = NIL;
        assert!(asks(url, "getResourceValue:forKey:error:", &[&mut found as *mut Id as usize, text("NSURLContentTypeKey") as usize]));
        assert_eq!(id_of(found).as_deref(), Some("public.png"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
