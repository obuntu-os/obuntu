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
const PNG: &str = "public.png";
const TIFF: &str = "public.tiff";

const RASTER_IMAGE_TYPES: &[&str] = &[
    PNG,
    TIFF,
    "public.jpeg",
    "org.webmproject.webp",
    "com.microsoft.bmp",
    "com.compuserve.gif",
    "public.svg-image",
];

fn is_raster_image(kind: &str) -> bool {
    RASTER_IMAGE_TYPES.contains(&kind)
}

fn is_image_file_ext(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    [".png", ".jpg", ".jpeg", ".webp", ".gif", ".bmp", ".tif", ".tiff", ".svg"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

fn transcode_image(src: &[u8], target_kind: &str) -> Option<Vec<u8>> {
    if src.is_empty() {
        return None;
    }
    if target_kind == PNG && src.starts_with(b"\x89PNG") {
        return Some(src.to_vec());
    }
    if target_kind == TIFF && (src.starts_with(b"II\x2a\x00") || src.starts_with(b"MM\x00\x2a")) {
        return Some(src.to_vec());
    }
    let decoded = obuntu_bridge_cg::image_decode::decode_image(src)?;
    match target_kind {
        PNG => Some(obuntu_bridge_cg::image_decode::encode_png(decoded.width, decoded.height, &decoded.rgba)),
        TIFF => Some(crate::image::encode_minimal_tiff(decoded.width, decoded.height, &decoded.rgba)),
        "public.jpeg" => obuntu_bridge_cg::image_decode::encode("jpeg", decoded.width, decoded.height, &decoded.rgba, Some(0.92)),
        "com.microsoft.bmp" => obuntu_bridge_cg::image_decode::encode("bmp", decoded.width, decoded.height, &decoded.rgba, None),
        _ => None,
    }
}

/// Names that mean the same, by the one used now.
pub(crate) fn modern(kind: &str) -> &str {
    match kind {
        "NSStringPboardType" | "public.text" | "public.plain-text" | "NSPasteboardTypeString" => TEXT,
        "NSPasteboardTypeHTML" | "NSHTMLPboardType" | "Apple HTML pasteboard type" => "public.html",
        "NSRTFPboardType" | "NeXT Rich Text Format v1.0 pasteboard type" => "public.rtf",
        "NSPasteboardTypePNG" | "Apple PNG pasteboard type" => PNG,
        "NSPasteboardTypeTIFF" | "NSTIFFPboardType" | "NeXT TIFF v4.0 pasteboard type" => TIFF,
        "NSPDFPboardType" | "Apple PDF pasteboard type" => "com.adobe.pdf",
        "NSPasteboardTypeFileURL" | "NSFileURLPboardType" => FILE,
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
        PNG => &["image/png"],
        TIFF => &["image/tiff"],
        "public.jpeg" => &["image/jpeg"],
        "org.webmproject.webp" => &["image/webp"],
        "com.microsoft.bmp" => &["image/bmp", "image/x-bmp", "image/x-ms-bmp"],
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
        "image/png" => PNG,
        "image/tiff" => TIFF,
        "image/jpeg" | "image/jpg" => "public.jpeg",
        "image/webp" => "org.webmproject.webp",
        "image/bmp" | "image/x-bmp" | "image/x-ms-bmp" => "com.microsoft.bmp",
        "image/gif" => "com.compuserve.gif",
        "image/svg+xml" => "public.svg-image",
        "image/x-icon" | "image/vnd.microsoft.icon" => "com.microsoft.ico",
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
    /// Synthesized on demand from another image type on the same item (e.g. PNG <-> TIFF).
    Converted(String),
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
        Value::Converted(source_kind) => {
            if source_kind == kind {
                return None;
            }
            let src = bytes(i, &source_kind)?;
            let out = transcode_image(&src, kind)?;
            put(i, kind, Value::Data(out.clone()));
            Some(out)
        }
    }
}

/// Ensures an item with any raster image also exposes `public.png` and `public.tiff` lazily,
/// matching macOS pasteboard format synthesis (e.g. Chromium / Teams `ClipboardMac::ReadPng`).
fn synthesize_image_pair(values: &mut Vec<(String, Value)>) {
    let primary = [PNG, TIFF, "public.jpeg", "org.webmproject.webp", "com.microsoft.bmp", "com.compuserve.gif"]
        .into_iter()
        .find(|k| values.iter().any(|v| v.0 == *k && !matches!(v.1, Value::Converted(_))));
    let Some(src) = primary else { return };
    if !values.iter().any(|v| v.0 == PNG) {
        values.push((PNG.to_owned(), Value::Converted(src.to_owned())));
    }
    if !values.iter().any(|v| v.0 == TIFF) {
        values.push((TIFF.to_owned(), Value::Converted(src.to_owned())));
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

extern "C-unwind" fn it_types(this: Id, _: Sel) -> Id {
    array(kinds(this).iter().map(|k| text(k)).collect())
}
extern "C-unwind" fn it_available(this: Id, _: Sel, wanted: Id) -> Id {
    let have = kinds(this);
    list(wanted).into_iter().find(|w| have.contains(&named(*w))).unwrap_or(NIL)
}
extern "C-unwind" fn it_set_data(this: Id, _: Sel, d: Id, kind: Id) -> bool {
    let k = named(kind);
    put(this, &k, Value::Data(data(d)));
    if is_raster_image(&k) {
        item(this, |x| synthesize_image_pair(&mut x.values));
    }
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

fn read_desktop(mime: &str) -> Option<Vec<u8>> {
    // Prefer the window with the most recent clipboard update that actually holds an active offer.
    let mut map = crate::window::windows().lock().unwrap();
    let mut candidates: Vec<(u64, bool, usize)> = map
        .iter()
        .filter_map(|(&k, w)| {
            let wl = w.wayland.as_ref()?;
            let has_mime = wl.clipboard_types().iter().any(|t| t == mime);
            Some((wl.clipboard_change(), has_mime, k))
        })
        .collect();
    candidates.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.0.cmp(&a.0)));
    for (_, _, k) in candidates {
        if let Some(d) = map.get_mut(&k).and_then(|w| w.wayland.as_mut()).and_then(|w| w.read_clipboard(mime)) {
            return Some(d);
        }
    }
    None
}
fn read_dragged(host: usize, mime: &str) -> Option<Vec<u8>> {
    crate::window::windows().lock().unwrap().get_mut(&host)?.wayland.as_mut()?.read_drag(mime)
}
/// The items for what a program offers. What each is comes when it is wanted, but for files
/// and links, which are read to know how many there are.
fn offered(types: &[String], later: impl Fn(String) -> Value, links: impl FnOnce() -> Option<Vec<u8>>) -> Vec<Id> {
    let mut values: Vec<(String, Value)> = Vec::new();
    for mime in types {
        if mime == "text/uri-list" || mime == "x-special/gnome-copied-files" {
            continue;
        }
        // One program offers the same text under several names.
        let kind = kind_of(mime).unwrap_or_else(|| mime.clone());
        if !values.iter().any(|v| v.0 == kind) {
            let best = mimes(&kind).into_iter().find(|m| types.contains(m)).unwrap_or_else(|| mime.clone());
            values.push((kind, later(best)));
        }
    }
    synthesize_image_pair(&mut values);
    let mut items = Vec::new();
    if types.iter().any(|t| t == "text/uri-list" || t == "x-special/gnome-copied-files") {
        // Each file or link is an item of its own.
        let links = links().map(|d| String::from_utf8_lossy(&d).into_owned()).unwrap_or_default();
        for l in links
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#') && *l != "copy" && *l != "cut")
        {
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
    let items = offered(&types, |m| Value::Dragged(host, m), || {
        read_dragged(host, "text/uri-list").or_else(|| read_dragged(host, "x-special/gnome-copied-files"))
    });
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
/// Whether `board` contains any raster image (or image file URL) that `NSImage` can read.
pub(crate) fn pasteboard_has_image(board: Id) -> bool {
    let all = items(board);
    for &i in &all {
        if kinds(i).iter().any(|k| is_raster_image(k) || k == "com.adobe.pdf") {
            return true;
        }
        if let Some(u) = bytes(i, FILE) {
            let url = send(class("NSURL"), "URLWithString:", &[text(String::from_utf8_lossy(&u).trim()) as usize]);
            if let Some(p) = string(send(url, "path", &[])) {
                if is_image_file_ext(&p) && std::path::Path::new(&p).is_file() {
                    return true;
                }
            }
        }
    }
    false
}
/// Reads the best image bytes from `board` for `-[NSImage initWithPasteboard:]`.
pub(crate) fn pasteboard_image_bytes(board: Id) -> Option<Vec<u8>> {
    let all = items(board);
    for k in [PNG, TIFF, "public.jpeg", "org.webmproject.webp", "com.microsoft.bmp", "com.compuserve.gif", "public.svg-image"] {
        if let Some(d) = all.iter().find_map(|&i| bytes(i, k)) {
            if !d.is_empty() {
                return Some(d);
            }
        }
    }
    for &i in &all {
        if let Some(u) = bytes(i, FILE) {
            let url = send(class("NSURL"), "URLWithString:", &[text(String::from_utf8_lossy(&u).trim()) as usize]);
            if let Some(p) = string(send(url, "path", &[])) {
                if is_image_file_ext(&p) {
                    if let Ok(d) = std::fs::read(&p) {
                        if !d.is_empty() {
                            return Some(d);
                        }
                    }
                }
            }
        }
    }
    None
}
/// Takes note of what other programs copied since.
fn look(board: Id) {
    if !is_general(board) {
        return;
    }
    static SEEN: Mutex<u64> = Mutex::new(0);
    let (newest, owned, types) = {
        let mut map = crate::window::windows().lock().unwrap();
        for w in map.values_mut().filter_map(|w| w.wayland.as_mut()) {
            w.refresh_clipboard();
        }
        let all: Vec<&NativeWaylandWindow> = map.values().filter_map(|w| w.wayland.as_ref()).collect();
        let Some(w) = all
            .iter()
            .max_by_key(|w| (w.clipboard_change(), !w.clipboard_types().is_empty()))
        else {
            return;
        };
        (w.clipboard_change(), all.iter().any(|w| w.owns_clipboard()), w.clipboard_types())
    };
    {
        let mut seen = SEEN.lock().unwrap();
        if owned || newest <= *seen {
            return;
        }
        *seen = newest;
    }
    let items = offered(&types, Value::Desktop, || {
        read_desktop("text/uri-list").or_else(|| read_desktop("x-special/gnome-copied-files"))
    });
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
    // Linux apps almost universally expect `image/png` when pasting images.
    if !all.iter().any(|(m, _)| m == "image/png") {
        let src_img = all
            .iter()
            .find(|(m, d)| !d.is_empty() && matches!(m.as_str(), "image/tiff" | "image/jpeg" | "image/bmp" | "image/webp" | "image/gif"))
            .map(|(_, d)| d.clone());
        if let Some(src) = src_img {
            if let Some(png) = transcode_image(&src, PNG) {
                all.insert(0, ("image/png".into(), png));
            }
        }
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
extern "C-unwind" fn pb_general(_: Id, _: Sel) -> Id {
    board(GENERAL)
}
extern "C-unwind" fn pb_named(_: Id, _: Sel, name: Id) -> Id {
    board(&string(name).unwrap_or_default())
}
extern "C-unwind" fn pb_unique(_: Id, _: Sel) -> Id {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);
    board(&format!("CFPasteboardUnique-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)))
}
extern "C-unwind" fn pb_name(this: Id, _: Sel) -> Id {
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
extern "C-unwind" fn pb_release(this: Id, s: Sel) {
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
    let mut has_file = false;
    for k in items(this).into_iter().flat_map(kinds) {
        if k == FILE {
            has_file = true;
        }
        if !all.contains(&k) {
            all.push(k);
        }
    }
    if has_file && !all.iter().any(|k| k == FILES) {
        all.push(FILES.to_owned());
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
        let k = [PNG, TIFF, "public.jpeg", "org.webmproject.webp", "com.microsoft.bmp", "com.compuserve.gif", "com.adobe.pdf", "public.svg-image"]
            .into_iter()
            .find(|k| have.iter().any(|h| h == k));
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
            has(&[PNG, TIFF, "public.jpeg", "org.webmproject.webp", "com.microsoft.bmp", "com.compuserve.gif", "com.adobe.pdf", "public.svg-image"])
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

    #[test]
    fn image_pasteboard_supports_png_tiff_transcode_and_chromium_read_flow() {
        let b = unique();
        let png = obuntu_bridge_cg::image_decode::encode_png(
            3,
            2,
            &[
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255,
                255, 255, 0, 255, 0, 255, 255, 255, 255, 0, 255, 255,
            ],
        );
        assert!(png.starts_with(b"\x89PNG"));

        // 1. Desktop puts PNG on pasteboard -> both public.png and synthesized public.tiff exist.
        assert!(asks(b, "setData:forType:", &[to_data(&png) as usize, text("public.png") as usize]));
        assert!(asks(class("NSImage"), "canInitWithPasteboard:", &[b as usize]));
        assert_eq!(
            string(send(b, "availableTypeFromArray:", &[array(vec![text("public.tiff")]) as usize])).as_deref(),
            Some("public.tiff")
        );
        let tiff_bytes = data(send(b, "dataForType:", &[text("public.tiff") as usize]));
        assert!(tiff_bytes.starts_with(b"II\x2a\x00"), "PNG transparently synthesizes TIFF");

        // 2. Exact Chromium/Edge/Teams ClipboardMac::ReadPng flow:
        //    [[NSImage alloc] initWithPasteboard:pb] -> TIFFRepresentation -> NSBitmapImageRep -> representationUsingType:PNG
        let img = send(send(class("NSImage"), "alloc", &[]), "initWithPasteboard:", &[b as usize]);
        assert!(!img.is_null(), "NSImage initWithPasteboard: must succeed");
        let rep_tiff = send(img, "TIFFRepresentation", &[]);
        assert!(!rep_tiff.is_null());
        let bmp = send(class("NSBitmapImageRep"), "imageRepWithData:", &[rep_tiff as usize]);
        assert!(!bmp.is_null());
        let out_png = data(send(
            bmp,
            "representationUsingType:properties:",
            &[4, send(class("NSDictionary"), "dictionary", &[]) as usize],
        ));
        assert!(out_png.starts_with(b"\x89PNG"), "representationUsingType:4 must encode real PNG");
        let dec = obuntu_bridge_cg::image_decode::decode_image(&out_png).expect("round-trip PNG decodes");
        assert_eq!((dec.width, dec.height), (3, 2));

        // 3. Mac app puts ONLY public.tiff on pasteboard -> public.png is synthesized AND
        //    Wayland contents() offers image/png!
        let b2 = unique();
        assert!(asks(b2, "setData:forType:", &[to_data(&tiff_bytes) as usize, text("public.tiff") as usize]));
        let syn_png = data(send(b2, "dataForType:", &[text("public.png") as usize]));
        assert!(syn_png.starts_with(b"\x89PNG"), "TIFF transparently synthesizes PNG");
        let wl = contents(b2);
        let wl_png = wl.iter().find(|(m, _)| m == "image/png").map(|(_, d)| d.as_slice());
        assert!(wl_png.is_some_and(|d| d.starts_with(b"\x89PNG")), "Wayland export includes image/png");

        // 4. NSFilenamesPboardType is advertised when public.file-url is present.
        let b3 = unique();
        let file = send(class("NSURL"), "fileURLWithPath:", &[text("/tmp/clip.png") as usize]);
        assert!(asks(b3, "writeObjects:", &[array(vec![file]) as usize]));
        assert_eq!(
            string(send(b3, "availableTypeFromArray:", &[array(vec![text(FILES)]) as usize])).as_deref(),
            Some(FILES)
        );
    }
}
