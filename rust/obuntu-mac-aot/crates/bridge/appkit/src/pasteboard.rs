//! `NSPasteboard` and `NSPasteboardItem`. The general pasteboard is the desktop's clipboard:
//! what an app copies is offered to other programs, and what they copied is read from them.

use obuntu_abi_foundation::props::{self, Kind};
use obuntu_abi_foundation::support::*;
use obuntu_abi_foundation::uttypes;
use obuntu_bridge_wayland::NativeWaylandWindow;
use std::collections::HashMap;
use std::sync::Mutex;

const TEXT: &str = "public.utf8-plain-text";
const FILE: &str = "public.file-url";
const LINK: &str = "public.url";
const FILES: &str = "NSFilenamesPboardType";

/// Names that mean the same, by the one used now.
pub(crate) fn modern(kind: &str) -> &str {
    match kind {
        "NSStringPboardType" | "public.text" | "public.plain-text" | "NSPasteboardTypeString" => TEXT,
        "NSPasteboardTypeHTML" | "NSHTMLPboardType" | "Apple HTML pasteboard type" => "public.html",
        "NSRTFPboardType" | "NeXT Rich Text Format v1.0 pasteboard type" => "public.rtf",
        "NSTIFFPboardType" | "NeXT TIFF v4.0 pasteboard type" => "public.tiff",
        "NSPDFPboardType" | "Apple PDF pasteboard type" => "com.adobe.pdf",
        "NSURLPboardType" | "Apple URL pasteboard type" => LINK,
        k => k,
    }
}
/// What the desktop calls a kind of content; the first is what to ask others for.
fn mimes(kind: &str) -> Vec<String> {
    let known: &[&str] = match kind {
        TEXT => &["text/plain;charset=utf-8", "text/plain", "UTF8_STRING", "STRING", "TEXT"],
        "public.html" => &["text/html"],
        "public.rtf" => &["text/rtf", "application/rtf"],
        "public.png" => &["image/png"],
        "public.tiff" => &["image/tiff"],
        "public.jpeg" => &["image/jpeg"],
        "com.compuserve.gif" => &["image/gif"],
        "com.adobe.pdf" => &["application/pdf"],
        "public.svg-image" => &["image/svg+xml"],
        FILE | LINK => &["text/uri-list"],
        // Programs here know the type by what the web calls it, others from a Mac by its own name.
        k => return uttypes::tags(k, uttypes::MIME).into_iter().chain([k.to_owned()]).collect(),
    };
    known.iter().map(|s| s.to_string()).collect()
}
fn kind_of(mime: &str) -> Option<String> {
    let known = match mime {
        "text/plain;charset=utf-8" | "text/plain" | "UTF8_STRING" | "STRING" | "TEXT" => TEXT,
        "text/html" => "public.html",
        "text/rtf" | "application/rtf" => "public.rtf",
        "image/png" => "public.png",
        "image/tiff" => "public.tiff",
        "image/jpeg" => "public.jpeg",
        "image/gif" => "com.compuserve.gif",
        "image/svg+xml" => "public.svg-image",
        "application/pdf" => "com.adobe.pdf",
        // Only what is declared: the desktop offers names that are no types, too.
        _ => return uttypes::for_mime(mime).filter(|t| !t.starts_with("dyn.")),
    };
    Some(known.to_owned())
}

// ---------------------------------------------------------------- Items

#[derive(Clone)]
enum Value {
    Data(Vec<u8>),
    /// Another program's, read when it is wanted, by its MIME type.
    Desktop(String),
    /// Something dragged from another program over a window.
    Dragged(usize, String),
    /// An object that gives it when it is wanted, and whether it belongs to the board.
    Promised(Held, bool),
}
#[derive(Default)]
struct Item {
    values: Vec<(String, Value)>,
    board: usize,
}
fn item<R>(i: Id, f: impl FnOnce(&mut Item) -> R) -> R {
    with::<Item, R>(i, f)
}
fn new_item(values: Vec<(String, Value)>) -> Id {
    make(class("NSPasteboardItem"), Item { values, board: 0 })
}
fn put(i: Id, kind: &str, v: Value) {
    item(i, |x| match x.values.iter_mut().find(|e| e.0 == kind) {
        Some(e) => e.1 = v,
        None => x.values.push((kind.to_owned(), v)),
    });
}
fn bytes(i: Id, kind: &str) -> Option<Vec<u8>> {
    let v = item(i, |x| x.values.iter().find(|e| e.0 == kind).map(|e| e.1.clone()))?;
    match v {
        Value::Data(d) => Some(d),
        Value::Desktop(mime) => {
            let d = read_desktop(&mime)?;
            put(i, kind, Value::Data(d.clone()));
            Some(d)
        }
        Value::Dragged(host, mime) => {
            let d = read_dragged(host, &mime)?;
            put(i, kind, Value::Data(d.clone()));
            Some(d)
        }
        Value::Promised(who, for_board) => {
            let board = item(i, |x| x.board);
            if for_board {
                send(who.get(), "pasteboard:provideDataForType:", &[board, text(kind) as usize]);
            } else {
                send(who.get(), "pasteboard:item:provideDataForType:", &[board, i as usize, text(kind) as usize]);
            }
            match item(i, |x| x.values.iter().find(|e| e.0 == kind).map(|e| e.1.clone())) {
                Some(Value::Data(d)) => Some(d),
                _ => None,
            }
        }
    }
}
fn data(o: Id) -> Vec<u8> {
    if o.is_null() {
        return Vec::new();
    }
    let (p, n) = (send(o, "bytes", &[]) as *const u8, send(o, "length", &[]) as usize);
    if p.is_null() || n == 0 { Vec::new() } else { unsafe { std::slice::from_raw_parts(p, n) }.to_vec() }
}
fn to_data(d: &[u8]) -> Id {
    send(class("NSData"), "dataWithBytes:length:", &[d.as_ptr() as usize, d.len()])
}
/// A property list as it is kept: text as text, and anything else in XML.
fn from_list(o: Id) -> Vec<u8> {
    if is_a(o, "NSData") {
        return data(o);
    }
    if is_a(o, "NSString") {
        return string(o).unwrap_or_default().into_bytes();
    }
    const XML: usize = 100;
    data(send(class("NSPropertyListSerialization"), "dataWithPropertyList:format:options:error:", &[o as usize, XML, 0, 0]))
}
fn to_list(kind: &str, d: &[u8]) -> Id {
    let made = send(class("NSPropertyListSerialization"), "propertyListWithData:options:format:error:", &[to_data(d) as usize, 0, 0, 0]);
    if made.is_null() || !d.starts_with(b"<") && !d.starts_with(b"bplist") {
        return match std::str::from_utf8(d) {
            Ok(t) if kind != "public.png" => text(t),
            _ => to_data(d),
        };
    }
    made
}
fn kinds(i: Id) -> Vec<String> {
    item(i, |x| x.values.iter().map(|e| e.0.clone()).collect())
}
fn named(o: Id) -> String {
    modern(&string(o).unwrap_or_default()).to_owned()
}

extern "C" fn it_types(this: Id, _: Sel) -> Id {
    array(kinds(this).iter().map(|k| text(k)).collect())
}
extern "C" fn it_available(this: Id, _: Sel, wanted: Id) -> Id {
    let have = kinds(this);
    list(wanted).into_iter().find(|w| have.contains(&named(*w))).unwrap_or(NIL)
}
extern "C-unwind" fn it_set_data(this: Id, _: Sel, d: Id, kind: Id) -> bool {
    put(this, &named(kind), Value::Data(data(d)));
    changed(this);
    true
}
extern "C-unwind" fn it_set_string(this: Id, _: Sel, s: Id, kind: Id) -> bool {
    put(this, &named(kind), Value::Data(string(s).unwrap_or_default().into_bytes()));
    changed(this);
    true
}
extern "C-unwind" fn it_set_list(this: Id, _: Sel, o: Id, kind: Id) -> bool {
    put(this, &named(kind), Value::Data(from_list(o)));
    changed(this);
    true
}
extern "C-unwind" fn it_set_provider(this: Id, _: Sel, who: Id, types: Id) -> bool {
    for t in list(types) {
        put(this, &named(t), Value::Promised(Held::new(who), false));
    }
    true
}
extern "C-unwind" fn it_data(this: Id, _: Sel, kind: Id) -> Id {
    bytes(this, &named(kind)).map_or(NIL, |d| to_data(&d))
}
extern "C-unwind" fn it_string(this: Id, _: Sel, kind: Id) -> Id {
    bytes(this, &named(kind)).map_or(NIL, |d| text(&String::from_utf8_lossy(&d)))
}
extern "C-unwind" fn it_list(this: Id, _: Sel, kind: Id) -> Id {
    let k = named(kind);
    bytes(this, &k).map_or(NIL, |d| to_list(&k, &d))
}

// ---------------------------------------------------------------- The desktop's clipboard

fn windows<R>(f: impl FnMut(&mut NativeWaylandWindow) -> Option<R>) -> Option<R> {
    crate::window::windows().lock().unwrap().values_mut().filter_map(|w| w.wayland.as_mut()).find_map(f)
}
fn read_desktop(mime: &str) -> Option<Vec<u8>> {
    // The window that was told last knows best.
    let newest = crate::window::windows().lock().unwrap().values().filter_map(|w| w.wayland.as_ref()).map(|w| w.clipboard_change()).max()?;
    windows(|w| (w.clipboard_change() == newest).then(|| w.read_clipboard(mime)).flatten())
}
fn read_dragged(host: usize, mime: &str) -> Option<Vec<u8>> {
    crate::window::windows().lock().unwrap().get_mut(&host)?.wayland.as_mut()?.read_drag(mime)
}
/// The items for what a program offers. What each is comes when it is wanted, but for files
/// and links, which are read to know how many there are.
fn offered(types: &[String], later: impl Fn(String) -> Value, links: impl FnOnce() -> Option<Vec<u8>>) -> Vec<Id> {
    let mut values: Vec<(String, Value)> = Vec::new();
    for mime in types {
        // One program offers the same text under several names.
        let kind = kind_of(mime).unwrap_or_else(|| mime.clone());
        if mime != "text/uri-list" && !values.iter().any(|v| v.0 == kind) {
            let best = mimes(&kind).into_iter().find(|m| types.contains(m)).unwrap_or_else(|| mime.clone());
            values.push((kind, later(best)));
        }
    }
    let mut items = Vec::new();
    if types.iter().any(|t| t == "text/uri-list") {
        // Each file or link is an item of its own.
        let links = links().map(|d| String::from_utf8_lossy(&d).into_owned()).unwrap_or_default();
        for l in links.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            let kind = if l.starts_with("file:") { FILE } else { LINK };
            items.push(new_item(vec![(kind.to_owned(), Value::Data(l.as_bytes().to_vec()))]));
        }
    }
    match items.first() {
        Some(&first) => item(first, |x| x.values.extend(values)),
        None if !values.is_empty() => items.push(new_item(values)),
        None => {}
    }
    items
}
/// Puts what is dragged over a window on a board.
pub(crate) fn load_drag(board: Id, host: usize) {
    let types = crate::window::windows().lock().unwrap().get(&host).and_then(|w| w.wayland.as_ref()).map(|w| w.drag_types()).unwrap_or_default();
    let items = offered(&types, |m| Value::Dragged(host, m), || read_dragged(host, "text/uri-list"));
    state(board, |b| {
        b.items = items.into_iter().map(Held::new).collect();
        b.count += 1;
    });
    own(board);
}
pub(crate) fn named_board(name: &str) -> Id {
    board(name)
}
pub(crate) fn kinds_on(board: Id) -> Vec<String> {
    items(board).into_iter().flat_map(kinds).collect()
}
/// Takes note of what other programs copied since.
fn look(board: Id) {
    if !is_general(board) {
        return;
    }
    static SEEN: Mutex<u64> = Mutex::new(0);
    let (newest, owned, types) = {
        let all = crate::window::windows().lock().unwrap();
        let all: Vec<&NativeWaylandWindow> = all.values().filter_map(|w| w.wayland.as_ref()).collect();
        let Some(w) = all.iter().max_by_key(|w| w.clipboard_change()) else { return };
        (w.clipboard_change(), all.iter().any(|w| w.owns_clipboard()), w.clipboard_types())
    };
    {
        let mut seen = SEEN.lock().unwrap();
        if owned || newest <= *seen {
            return;
        }
        *seen = newest;
    }
    let items = offered(&types, Value::Desktop, || read_desktop("text/uri-list"));
    state(board, |b| {
        b.items = items.into_iter().map(Held::new).collect();
        b.count += 1;
    });
    own(board);
}
/// Offers the general pasteboard to the desktop, once what is being put on it is all there.
fn offer(board: Id) {
    if !is_general(board) {
        return;
    }
    if state(board, |b| std::mem::replace(&mut b.waits, true)) {
        return;
    }
    extern "C" fn now(board: Id) {
        pooled(|| give(board));
    }
    use obuntu_abi_darwin::sync::{dispatch_after_f, dispatch_get_main_queue, dispatch_time};
    dispatch_after_f(dispatch_time(0, 1_000_000), dispatch_get_main_queue(), board, now);
}
/// All that is on a board, by what the desktop calls it.
pub(crate) fn contents(board: Id) -> Vec<(String, Vec<u8>)> {
    let items = state(board, |b| b.items.iter().map(Held::get).collect::<Vec<_>>());
    let mut all: Vec<(String, Vec<u8>)> = Vec::new();
    let mut links = String::new();
    for i in items {
        for k in kinds(i) {
            let Some(d) = bytes(i, &k) else { continue };
            if k == FILE || k == LINK {
                links += &format!("{}\r\n", String::from_utf8_lossy(&d).trim());
            } else if k == FILES {
                for f in list(to_list(&k, &d)) {
                    let url = send(class("NSURL"), "fileURLWithPath:", &[f as usize]);
                    links += &format!("{}\r\n", string(send(url, "absoluteString", &[])).unwrap_or_default());
                }
            }
            for m in mimes(&k) {
                match all.iter_mut().find(|a| a.0 == m) {
                    // Text of several items goes on several lines.
                    Some(a) if k == TEXT => {
                        a.1.push(b'\n');
                        a.1.extend(&d);
                    }
                    Some(_) => {}
                    None if m == "text/uri-list" => {}
                    None => all.push((m, d.clone())),
                }
            }
        }
    }
    if !links.is_empty() {
        all.push(("text/uri-list".into(), links.into_bytes()));
    }
    all
}
fn give(board: Id) {
    state(board, |b| b.waits = false);
    let all = contents(board);
    if all.is_empty() {
        return;
    }
    let all = std::sync::Arc::new(all);
    let key = send(crate::app::shared_application(), "keyWindow", &[]) as usize;
    let mut map = crate::window::windows().lock().unwrap();
    // The window in use is the one that was pressed last.
    let mut order: Vec<usize> = map.keys().copied().collect();
    order.sort_by_key(|&w| w != key);
    for w in order {
        if let Some(w) = map.get_mut(&w).and_then(|w| w.wayland.as_mut()) {
            match w.set_clipboard(all.clone()) {
                Ok(true) => return,
                Ok(false) => {}
                Err(e) => eprintln!("[AppKit] the clipboard could not be set: {e}"),
            }
        }
    }
}

// ---------------------------------------------------------------- Boards

#[derive(Default)]
struct Board {
    name: String,
    items: Vec<Held>,
    count: isize,
    waits: bool,
}
fn state<R>(b: Id, f: impl FnOnce(&mut Board) -> R) -> R {
    with::<Board, R>(b, f)
}
const GENERAL: &str = "Apple CFPasteboard general";
fn is_general(b: Id) -> bool {
    state(b, |b| b.name == GENERAL)
}
fn board(name: &str) -> Id {
    static ALL: Mutex<Option<HashMap<String, usize>>> = Mutex::new(None);
    let name = match name {
        "NSPasteboardNameGeneral" | "NSGeneralPboard" => GENERAL,
        n => n,
    };
    let mut all = ALL.lock().unwrap();
    let all = all.get_or_insert_with(HashMap::new);
    *all.entry(name.to_owned()).or_insert_with(|| objc_retain(make(class("NSPasteboard"), Board { name: name.to_owned(), ..Board::default() })) as usize) as Id
}
fn items(b: Id) -> Vec<Id> {
    look(b);
    state(b, |b| b.items.iter().map(Held::get).collect())
}
fn own(b: Id) {
    for i in state(b, |b| b.items.iter().map(Held::get).collect::<Vec<_>>()) {
        item(i, |x| x.board = b as usize);
    }
}
/// An item that is on a board changed.
fn changed(i: Id) {
    let b = item(i, |x| x.board) as Id;
    if !b.is_null() {
        offer(b);
    }
}
fn first(b: Id) -> Id {
    let there = state(b, |b| b.items.first().map_or(NIL, Held::get));
    if !there.is_null() {
        return there;
    }
    let new = new_item(Vec::new());
    state(b, |b| b.items.push(Held::new(new)));
    own(b);
    new
}
extern "C" fn pb_general(_: Id, _: Sel) -> Id {
    board(GENERAL)
}
extern "C" fn pb_named(_: Id, _: Sel, name: Id) -> Id {
    board(&string(name).unwrap_or_default())
}
extern "C" fn pb_unique(_: Id, _: Sel) -> Id {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);
    board(&format!("CFPasteboardUnique-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)))
}
extern "C" fn pb_name(this: Id, _: Sel) -> Id {
    text(&state(this, |b| b.name.clone()))
}
extern "C-unwind" fn pb_clear(this: Id, _: Sel) -> isize {
    look(this);
    state(this, |b| {
        b.items.clear();
        b.count += 1;
        b.count
    })
}
extern "C" fn pb_release(this: Id, s: Sel) {
    pb_clear(this, s);
}
extern "C-unwind" fn pb_count(this: Id, _: Sel) -> isize {
    look(this);
    state(this, |b| b.count)
}
fn promise(this: Id, types: Id, owner: Id) {
    let i = first(this);
    for t in list(types) {
        let v = if responds(owner, "pasteboard:provideDataForType:") { Value::Promised(Held::new(owner), true) } else { Value::Data(Vec::new()) };
        put(i, &named(t), v);
    }
    offer(this);
}
extern "C-unwind" fn pb_declare(this: Id, s: Sel, types: Id, owner: Id) -> isize {
    let n = pb_clear(this, s);
    promise(this, types, owner);
    n
}
extern "C-unwind" fn pb_add(this: Id, _: Sel, types: Id, owner: Id) -> isize {
    promise(this, types, owner);
    state(this, |b| b.count)
}
extern "C-unwind" fn pb_items(this: Id, _: Sel) -> Id {
    array(items(this))
}
extern "C-unwind" fn pb_types(this: Id, _: Sel) -> Id {
    let mut all: Vec<String> = Vec::new();
    for k in items(this).into_iter().flat_map(kinds) {
        if !all.contains(&k) {
            all.push(k);
        }
    }
    array(all.iter().map(|k| text(k)).collect())
}
extern "C-unwind" fn pb_available(this: Id, s: Sel, wanted: Id) -> Id {
    let have: Vec<String> = list(pb_types(this, s)).into_iter().map(named).collect();
    list(wanted).into_iter().find(|w| have.contains(&named(*w))).unwrap_or(NIL)
}
fn find(this: Id, kind: &str) -> Option<Vec<u8>> {
    let all = items(this);
    if let Some(d) = all.iter().find_map(|&i| bytes(i, kind)) {
        return Some(d);
    }
    if kind == FILES {
        // The old way to name files is a list of paths.
        let paths: Vec<Id> = all.iter().filter_map(|&i| bytes(i, FILE)).map(|u| send(send(class("NSURL"), "URLWithString:", &[text(&String::from_utf8_lossy(&u)) as usize]), "path", &[])).filter(|p| !p.is_null()).collect();
        return (!paths.is_empty()).then(|| from_list(array(paths)));
    }
    None
}
extern "C-unwind" fn pb_data(this: Id, _: Sel, kind: Id) -> Id {
    find(this, &named(kind)).map_or(NIL, |d| to_data(&d))
}
extern "C-unwind" fn pb_string(this: Id, _: Sel, kind: Id) -> Id {
    let k = named(kind);
    // Text of several items is read as several lines.
    let all: Vec<String> = items(this).into_iter().filter_map(|i| bytes(i, &k)).map(|d| String::from_utf8_lossy(&d).into_owned()).collect();
    if all.is_empty() { NIL } else { text(&all.join("\n")) }
}
extern "C-unwind" fn pb_list(this: Id, _: Sel, kind: Id) -> Id {
    let k = named(kind);
    find(this, &k).map_or(NIL, |d| to_list(&k, &d))
}
extern "C-unwind" fn pb_set_data(this: Id, s: Sel, d: Id, kind: Id) -> bool {
    it_set_data(first(this), s, d, kind)
}
extern "C-unwind" fn pb_set_string(this: Id, s: Sel, t: Id, kind: Id) -> bool {
    it_set_string(first(this), s, t, kind)
}
extern "C-unwind" fn pb_set_list(this: Id, s: Sel, o: Id, kind: Id) -> bool {
    it_set_list(first(this), s, o, kind)
}
/// What an object puts on a pasteboard.
fn written(this: Id, o: Id) -> Id {
    if is_a(o, "NSPasteboardItem") {
        return o;
    }
    let one = |values: Vec<(&str, Vec<u8>)>| new_item(values.into_iter().map(|(k, d)| (k.to_owned(), Value::Data(d))).collect());
    let words = |o: Id| string(o).unwrap_or_default().into_bytes();
    if responds(o, "writableTypesForPasteboard:") {
        let i = new_item(Vec::new());
        for t in list(send(o, "writableTypesForPasteboard:", &[this as usize])) {
            let v = send(o, "pasteboardPropertyListForType:", &[t as usize]);
            if !v.is_null() {
                put(i, &named(t), Value::Data(from_list(v)));
            }
        }
        return i;
    }
    if is_a(o, "NSString") {
        return one(vec![(TEXT, words(o))]);
    }
    if is_a(o, "NSAttributedString") {
        return one(vec![(TEXT, words(send(o, "string", &[])))]);
    }
    if is_a(o, "NSURL") {
        let address = words(send(o, "absoluteString", &[]));
        return if asks(o, "isFileURL", &[]) { one(vec![(FILE, address)]) } else { one(vec![(LINK, address.clone()), (TEXT, address)]) };
    }
    if is_a(o, "NSImage") {
        let tiff = send(o, "TIFFRepresentation", &[]);
        let mut v = vec![("public.tiff", data(tiff))];
        // Programs here want PNG.
        const PNG: usize = 4;
        let rep = send(class("NSBitmapImageRep"), "imageRepWithData:", &[tiff as usize]);
        let png = if rep.is_null() { Vec::new() } else { data(send(rep, "representationUsingType:properties:", &[PNG, send(class("NSDictionary"), "dictionary", &[]) as usize])) };
        if !png.is_empty() {
            v.push(("public.png", png));
        }
        return one(v);
    }
    NIL
}
extern "C-unwind" fn pb_write(this: Id, _: Sel, objects: Id) -> bool {
    let new: Vec<Held> = list(objects).into_iter().map(|o| written(this, o)).filter(|i| !i.is_null()).map(Held::new).collect();
    if new.is_empty() {
        return false;
    }
    state(this, |b| b.items.extend(new));
    own(this);
    offer(this);
    true
}
fn is_kind(c: Id, name: &str) -> bool {
    let mut c = c;
    while !c.is_null() {
        if c == class(name) {
            return true;
        }
        c = obuntu_abi_objc::runtime::class_getSuperclass(c as *const _) as Id;
    }
    false
}
fn only_files(options: Id) -> bool {
    !options.is_null() && asks(send(options, "objectForKey:", &[text("NSPasteboardURLReadingFileURLsOnlyKey") as usize]), "boolValue", &[])
}
/// Makes an object of a class out of an item, if it can be.
fn read(this: Id, i: Id, c: Id, options: Id) -> Id {
    let have = kinds(i);
    let link = |k: &str| bytes(i, k).map(|d| send(class("NSURL"), "URLWithString:", &[text(String::from_utf8_lossy(&d).trim()) as usize])).unwrap_or(NIL);
    if c == class("NSPasteboardItem") {
        return i;
    }
    if is_kind(c, "NSURL") {
        let f = link(FILE);
        return if !f.is_null() || only_files(options) { f } else { link(LINK) };
    }
    if is_kind(c, "NSString") {
        return bytes(i, TEXT).or_else(|| bytes(i, LINK)).map_or(NIL, |d| text(&String::from_utf8_lossy(&d)));
    }
    if is_kind(c, "NSAttributedString") {
        return bytes(i, TEXT).map_or(NIL, |d| objc_autorelease(send(send(c, "alloc", &[]), "initWithString:", &[text(&String::from_utf8_lossy(&d)) as usize])));
    }
    if is_kind(c, "NSImage") {
        let k = ["public.png", "public.tiff", "public.jpeg", "com.compuserve.gif", "com.adobe.pdf"].into_iter().find(|k| have.iter().any(|h| h == k));
        return k.and_then(|k| bytes(i, k)).map_or(NIL, |d| objc_autorelease(send(send(c, "alloc", &[]), "initWithData:", &[to_data(&d) as usize])));
    }
    if responds(c, "readableTypesForPasteboard:") {
        for t in list(send(c, "readableTypesForPasteboard:", &[this as usize])) {
            let k = named(t);
            let Some(d) = have.contains(&k).then(|| bytes(i, &k)).flatten() else { continue };
            // It may want the text or the list rather than the bytes.
            const STRING: usize = 1;
            const LIST: usize = 2;
            let how = if responds(c, "readingOptionsForType:pasteboard:") { send(c, "readingOptionsForType:pasteboard:", &[t as usize, this as usize]) as usize } else { 0 };
            let v = if how & STRING != 0 { text(&String::from_utf8_lossy(&d)) } else if how & LIST != 0 { to_list(&k, &d) } else { to_data(&d) };
            let o = send(send(c, "alloc", &[]), "initWithPasteboardPropertyList:ofType:", &[v as usize, t as usize]);
            if !o.is_null() {
                return objc_autorelease(o);
            }
        }
    }
    NIL
}
extern "C-unwind" fn pb_read(this: Id, _: Sel, classes: Id, options: Id) -> Id {
    let classes = list(classes);
    array(items(this).into_iter().filter_map(|i| classes.iter().map(|&c| read(this, i, c, options)).find(|o| !o.is_null())).collect())
}
extern "C-unwind" fn pb_can_read(this: Id, _: Sel, classes: Id, options: Id) -> bool {
    let have: Vec<String> = items(this).into_iter().flat_map(kinds).collect();
    let has = |k: &[&str]| have.iter().any(|h| k.contains(&h.as_str()));
    list(classes).into_iter().any(|c| {
        if is_kind(c, "NSURL") {
            has(&[FILE]) || !only_files(options) && has(&[LINK])
        } else if is_kind(c, "NSString") || is_kind(c, "NSAttributedString") {
            has(&[TEXT, LINK])
        } else if is_kind(c, "NSImage") {
            has(&["public.png", "public.tiff", "public.jpeg", "com.compuserve.gif", "com.adobe.pdf"])
        } else if c == class("NSPasteboardItem") {
            !have.is_empty()
        } else {
            responds(c, "readableTypesForPasteboard:") && list(send(c, "readableTypesForPasteboard:", &[this as usize])).into_iter().any(|t| have.contains(&named(t)))
        }
    })
}
extern "C-unwind" fn pb_can_read_types(this: Id, _: Sel, types: Id) -> bool {
    let have: Vec<String> = items(this).into_iter().flat_map(kinds).collect();
    // A type is asked for by itself or by what it is a kind of.
    let is = |h: &str, w: &str| {
        // What an app made up is data of some kind.
        uttypes::conforms(h, w) || matches!(w, "public.data" | "public.content" | "public.item")
    };
    list(types).into_iter().filter_map(string).any(|w| have.iter().any(|h| is(h, &w)))
}
extern "C-unwind" fn pb_prepare(this: Id, s: Sel, _: usize) -> isize {
    pb_clear(this, s)
}

pub fn register() {
    let i = define::<Item>("NSPasteboardItem", "NSObject");
    methods(i, &[
        ("init", init::<Item> as P),
        ("types", it_types as P),
        ("availableTypeFromArray:", it_available as P),
        ("setData:forType:", it_set_data as P),
        ("setString:forType:", it_set_string as P),
        ("setPropertyList:forType:", it_set_list as P),
        ("setDataProvider:forTypes:", it_set_provider as P),
        ("dataForType:", it_data as P),
        ("stringForType:", it_string as P),
        ("propertyListForType:", it_list as P),
    ]);
    let p = define::<Board>("NSPasteboard", "NSObject");
    props::property(p as *mut _, "accessBehavior", Kind::Int, None, 0);
    class_methods(p, &[
        ("generalPasteboard", pb_general as P),
        ("pasteboardWithName:", pb_named as P),
        ("pasteboardWithUniqueName", pb_unique as P),
    ]);
    methods(p, &[
        ("name", pb_name as P),
        ("clearContents", pb_clear as P),
        ("prepareForNewContentsWithOptions:", pb_prepare as P),
        ("releaseGlobally", pb_release as P),
        ("changeCount", pb_count as P),
        ("declareTypes:owner:", pb_declare as P),
        ("addTypes:owner:", pb_add as P),
        ("types", pb_types as P),
        ("pasteboardItems", pb_items as P),
        ("availableTypeFromArray:", pb_available as P),
        ("dataForType:", pb_data as P),
        ("stringForType:", pb_string as P),
        ("propertyListForType:", pb_list as P),
        ("setData:forType:", pb_set_data as P),
        ("setString:forType:", pb_set_string as P),
        ("setPropertyList:forType:", pb_set_list as P),
        ("writeObjects:", pb_write as P),
        ("readObjectsForClasses:options:", pb_read as P),
        ("canReadObjectForClasses:options:", pb_can_read as P),
        ("canReadItemWithDataConformingToTypes:", pb_can_read_types as P),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique() -> Id {
        crate::init_appkit_classes();
        send(class("NSPasteboard"), "pasteboardWithUniqueName", &[])
    }

    #[test]
    fn several_things_are_written_and_read_as_what_they_are() {
        let b = unique();
        let file = send(class("NSURL"), "fileURLWithPath:", &[text("/tmp/a b.txt") as usize]);
        assert!(asks(b, "writeObjects:", &[array(vec![text("words"), file]) as usize]));
        assert_eq!(string(send(b, "stringForType:", &[text(TEXT) as usize])).as_deref(), Some("words"));
        assert_eq!(string(send(b, "stringForType:", &[text("NSStringPboardType") as usize])).as_deref(), Some("words"), "the old name works");
        let read = |c: &str| list(send(b, "readObjectsForClasses:options:", &[array(vec![class(c)]) as usize, 0]));
        assert_eq!(read("NSURL").iter().map(|&u| string(send(u, "path", &[])).unwrap()).collect::<Vec<_>>(), ["/tmp/a b.txt"]);
        assert_eq!(read("NSString").len(), 1);
        let paths = list(send(b, "propertyListForType:", &[text(FILES) as usize]));
        assert_eq!(paths.into_iter().filter_map(string).collect::<Vec<_>>(), ["/tmp/a b.txt"]);
        let n = send(b, "changeCount", &[]) as isize;
        assert_eq!(send(b, "clearContents", &[]) as isize, n + 1);
        assert!(send(b, "stringForType:", &[text(TEXT) as usize]).is_null());
    }

    #[test]
    fn data_and_lists_come_back_the_same() {
        let b = unique();
        send(b, "declareTypes:owner:", &[array(vec![text("com.example.raw"), text("com.example.list")]) as usize, 0]);
        let raw: Vec<u8> = (0..=255).collect();
        send(b, "setData:forType:", &[to_data(&raw) as usize, text("com.example.raw") as usize]);
        send(b, "setPropertyList:forType:", &[array(vec![text("x"), text("y")]) as usize, text("com.example.list") as usize]);
        assert_eq!(data(send(b, "dataForType:", &[text("com.example.raw") as usize])), raw);
        assert_eq!(list(send(b, "propertyListForType:", &[text("com.example.list") as usize])).len(), 2);
        assert_eq!(string(send(b, "availableTypeFromArray:", &[array(vec![text("nope"), text("com.example.list")]) as usize])).as_deref(), Some("com.example.list"));
    }
}
