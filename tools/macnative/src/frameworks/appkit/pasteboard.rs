//! NSPasteboard and NSPasteboardItem.
//!
//! Each named pasteboard holds items of (UTI → bytes). The general pasteboard is
//! the system clipboard: on Wayland it is offered through wl_data_device (MIME
//! types mapped from the UTIs) and read back from the current selection when
//! another client owns it. Without a display it is the process's own clipboard.

use super::support::*;
use crate::frameworks::corefoundation::cf::bridge;
use crate::frameworks::objc;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct Item {
    /// Ordered (type, bytes) pairs; property lists are stored serialised (binary plist).
    data: Vec<(String, Vec<u8>)>,
    /// Lazy data providers registered via `-[NSPasteboardItem setDataProvider:forTypes:]`.
    providers: Vec<(u64, Vec<String>)>,
}

#[derive(Default)]
struct Board {
    name: String,
    items: Vec<Item>,
    change: i64,
    owner: u64,
}

static BOARDS: Mutex<Option<HashMap<String, (u64, Board)>>> = Mutex::new(None);

fn with_board<R>(obj: u64, f: impl FnOnce(&mut Board) -> R) -> Option<R> {
    let mut g = BOARDS.lock().unwrap_or_else(|e| e.into_inner());
    let m = g.get_or_insert_with(HashMap::new);
    m.values_mut().find(|(o, _)| *o == obj).map(|(_, b)| f(b))
}

pub const GENERAL: &str = "Apple CFPasteboard general";

fn board_named(name: &str) -> u64 {
    {
        let g = BOARDS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((o, _)) = g.as_ref().and_then(|m| m.get(name)) {
            return *o;
        }
    }
    let obj = unsafe { objc::msg_send(class("NSPasteboard"), "alloc", &[]) };
    let mut g = BOARDS.lock().unwrap_or_else(|e| e.into_inner());
    g.get_or_insert_with(HashMap::new).insert(name.to_string(), (obj, Board { name: name.to_string(), ..Default::default() }));
    obj
}

/// Legacy pasteboard type names → UTIs.
pub fn uti(t: &str) -> String {
    match t {
        "NSStringPboardType" | "NeXT plain ascii pasteboard type" => "public.utf8-plain-text".into(),
        "NSFilenamesPboardType" => "NSFilenamesPboardType".into(),
        "NSURLPboardType" | "Apple URL pasteboard type" => "public.url".into(),
        "NSHTMLPboardType" | "Apple HTML pasteboard type" => "public.html".into(),
        "NSRTFPboardType" | "NeXT Rich Text Format v1.0 pasteboard type" => "public.rtf".into(),
        "NSTIFFPboardType" | "NeXT TIFF v4.0 pasteboard type" => "public.tiff".into(),
        "NSPDFPboardType" | "Apple PDF pasteboard type" => "com.adobe.pdf".into(),
        "Apple PNG pasteboard type" => "public.png".into(),
        other => other.to_string(),
    }
}

/// UTI ↔ MIME for the Wayland clipboard.
fn uti_to_mime(u: &str) -> Vec<&'static str> {
    match u {
        "public.utf8-plain-text" | "public.plain-text" => vec!["text/plain;charset=utf-8", "text/plain", "UTF8_STRING", "STRING", "TEXT"],
        "public.utf16-plain-text" => vec!["text/plain;charset=utf-16"],
        "public.html" => vec!["text/html"],
        "public.rtf" => vec!["text/rtf"],
        "public.png" => vec!["image/png"],
        "public.tiff" => vec!["image/tiff"],
        "public.jpeg" => vec!["image/jpeg"],
        "public.svg-image" => vec!["image/svg+xml"],
        "com.adobe.pdf" => vec!["application/pdf"],
        "public.url" | "public.file-url" | "NSFilenamesPboardType" => vec!["text/uri-list"],
        _ => vec![],
    }
}
fn mime_to_uti(m: &str) -> Option<&'static str> {
    Some(match m {
        "text/plain;charset=utf-8" | "text/plain" | "UTF8_STRING" | "STRING" | "TEXT" => "public.utf8-plain-text",
        "text/html" => "public.html",
        "text/rtf" => "public.rtf",
        "image/png" => "public.png",
        "image/tiff" => "public.tiff",
        "image/jpeg" => "public.jpeg",
        "image/svg+xml" => "public.svg-image",
        "application/pdf" => "com.adobe.pdf",
        "text/uri-list" => "public.file-url",
        _ => return None,
    })
}

fn is_general(obj: u64) -> bool {
    with_board(obj, |b| b.name == GENERAL).unwrap_or(false)
}

fn image_convert_to_png(bytes: &[u8]) -> Option<Vec<u8>> {
    let (w, h, rgba, _) = crate::frameworks::coregraphics::cg::image::decode_encoded(bytes)?;
    crate::frameworks::coregraphics::cg::image::encode_png(w, h, &rgba)
}

fn image_convert_to_tiff(bytes: &[u8]) -> Option<Vec<u8>> {
    let (w, h, rgba, _) = crate::frameworks::coregraphics::cg::image::decode_encoded(bytes)?;
    Some(super::image::encode_tiff(w, h, &rgba))
}

/// Publish the general pasteboard's first item to the Wayland clipboard.
fn publish(obj: u64) {
    if !is_general(obj) {
        return;
    }
    let mut item = with_board(obj, |b| b.items.first().cloned()).flatten().unwrap_or_default();
    // Ensure Wayland/Linux peers always receive image/png even if a macOS app wrote only TIFF/JPEG.
    if !item.data.iter().any(|(t, _)| t == "public.png") {
        let src = item
            .data
            .iter()
            .find(|(t, b)| (t == "public.tiff" || t == "public.jpeg") && !b.is_empty())
            .map(|(_, b)| b.clone());
        if let Some(raw) = src {
            if let Some(png) = image_convert_to_png(&raw) {
                item.data.push(("public.png".into(), png));
            }
        }
    }
    let mut mimes: Vec<String> = Vec::new();
    for (t, b) in &item.data {
        if b.is_empty() {
            continue;
        }
        for m in uti_to_mime(t) {
            if !mimes.iter().any(|x| x == m) {
                mimes.push(m.to_string());
            }
        }
    }
    if mimes.is_empty() {
        return;
    }
    let data = item.data.clone();
    let provider: Arc<dyn Fn(&str) -> Option<Vec<u8>> + Send + Sync> = Arc::new(move |mime: &str| {
        let u = mime_to_uti(mime)?;
        let found = data.iter().find(|(t, _)| t == u || (u == "public.file-url" && (t == "public.url" || t == "NSFilenamesPboardType")));
        found.map(|(t, b)| if t == "NSFilenamesPboardType" { filenames_to_uri_list(b) } else if u == "public.file-url" && !b.ends_with(b"\n") { [b.as_slice(), b"\r\n"].concat() } else { b.clone() })
    });
    super::backend::clipboard_offer(&mimes, provider);
}

fn filenames_to_uri_list(plist: &[u8]) -> Vec<u8> {
    let d = bridge::data_new(plist, false);
    let arr = bridge::plist_read(d, false);
    let mut out = String::new();
    for v in bridge::arr_values(arr) {
        if let Some(p) = bridge::str_text(v) {
            out.push_str("file://");
            out.push_str(&p);
            out.push_str("\r\n");
        }
    }
    out.into_bytes()
}

/// When another Wayland client owns the clipboard, mirror its offer into the general board.
fn refresh_from_system(obj: u64) {
    if !is_general(obj) {
        return;
    }
    // Debounce rapid back-to-back queries during a single paste operation (e.g. Chromium
    // probing types, availableTypeFromArray:, items, and data within 1-2ms).
    static LAST_SYNC: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    {
        let mut g = LAST_SYNC.lock().unwrap_or_else(|e| e.into_inner());
        let now = std::time::Instant::now();
        if let Some(prev) = *g {
            if now.duration_since(prev) < std::time::Duration::from_millis(25) {
                return;
            }
        }
        *g = Some(now);
    }
    let Some(types) = super::backend::clipboard_types() else { return };
    // Our own process's offer: nothing to import (other obuntu-mac PIDs ARE imported).
    let own_tag = format!("application/x-obuntu-mac-owner-{}", std::process::id());
    if types.iter().any(|t| t == &own_tag) {
        return;
    }
    let mut item = Item::default();
    for m in &types {
        let Some(u) = mime_to_uti(m) else { continue };
        if item.data.iter().any(|(t, _)| t == u) {
            continue;
        }
        if let Some(bytes) = super::backend::clipboard_read(m) {
            item.data.push((u.to_string(), bytes));
        }
    }
    if item.data.is_empty() {
        return;
    }
    with_board(obj, |b| {
        // Don't clobber rich multi-UTI local items if wl-paste simply echoes back the exact
        // bytes we already hold for every imported UTI (e.g. after wl-copy).
        let already_superset = !b.items.is_empty()
            && item.data.iter().all(|(u, bytes)| {
                b.items[0].data.iter().any(|(bu, bb)| bu == u && bb == bytes)
                    || (u == "public.png"
                        && b.items[0].data.iter().any(|(bu, bb)| {
                            bu == "public.tiff" && image_convert_to_png(bb).as_deref() == Some(bytes.as_slice())
                        }))
            });
        if !already_superset {
            b.items = vec![item];
            b.change += 1;
            b.owner = 0;
        }
    });
}

fn get_bytes_from_item(it: &Item, u: &str) -> Option<Vec<u8>> {
    if let Some((_, d)) = it.data.iter().find(|(t, _)| t == u) {
        if !d.is_empty() {
            return Some(d.clone());
        }
    }
    // Transparent PNG <-> TIFF conversion so Wayland PNG screenshots satisfy macOS TIFF
    // queries and macOS TIFF images satisfy PNG queries.
    if u == "public.tiff" {
        for alt in ["public.png", "public.jpeg"] {
            if let Some((_, d)) = it.data.iter().find(|(t, b)| t == alt && !b.is_empty()) {
                if let Some(t) = image_convert_to_tiff(d) {
                    return Some(t);
                }
            }
        }
    } else if u == "public.png" {
        for alt in ["public.tiff", "public.jpeg"] {
            if let Some((_, d)) = it.data.iter().find(|(t, b)| t == alt && !b.is_empty()) {
                if let Some(p) = image_convert_to_png(d) {
                    return Some(p);
                }
            }
        }
    }
    it.data.iter().find(|(t, _)| t == u).map(|(_, d)| d.clone())
}

fn types_from_item(it: &Item) -> Vec<String> {
    let mut out: Vec<String> = it.data.iter().map(|(t, _)| t.clone()).collect();
    let has_png = out.iter().any(|t| t == "public.png");
    let has_tiff = out.iter().any(|t| t == "public.tiff");
    let has_jpeg = out.iter().any(|t| t == "public.jpeg");
    if (has_png || has_jpeg) && !has_tiff {
        out.push("public.tiff".into());
    }
    if (has_tiff || has_jpeg) && !has_png {
        out.push("public.png".into());
    }
    out
}

fn set_bytes(obj: u64, ty: &str, bytes: Vec<u8>) -> bool {
    let u = uti(ty);
    let ok = with_board(obj, |b| {
        if b.items.is_empty() {
            b.items.push(Item::default());
        }
        let it = &mut b.items[0];
        if let Some(e) = it.data.iter_mut().find(|(t, _)| *t == u) {
            e.1 = bytes;
        } else {
            it.data.push((u, bytes));
        }
        true
    })
    .unwrap_or(false);
    publish(obj);
    ok
}

fn get_bytes(obj: u64, ty: &str) -> Option<Vec<u8>> {
    refresh_from_system(obj);
    let u = uti(ty);
    with_board(obj, |b| b.items.first().and_then(|i| get_bytes_from_item(i, &u))).flatten()
}

fn types_of(obj: u64) -> Vec<String> {
    refresh_from_system(obj);
    with_board(obj, |b| b.items.first().map(types_from_item).unwrap_or_default()).unwrap_or_default()
}

unsafe extern "C" fn pb_general(_: u64, _: u64) -> u64 { board_named(GENERAL) }
unsafe extern "C" fn pb_named(_: u64, _: u64, name: u64) -> u64 {
    let n = text(name);
    board_named(if n.is_empty() { GENERAL } else { &n })
}
unsafe extern "C" fn pb_unique(_: u64, _: u64) -> u64 {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    board_named(&format!("Apple CFPasteboard unique-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)))
}
unsafe extern "C" fn pb_name(this: u64, _: u64) -> u64 { ns(&with_board(this, |b| b.name.clone()).unwrap_or_default()) }
unsafe extern "C" fn pb_change(this: u64, _: u64) -> i64 {
    refresh_from_system(this);
    with_board(this, |b| b.change).unwrap_or(0)
}
unsafe extern "C" fn pb_clear(this: u64, _: u64) -> i64 {
    with_board(this, |b| {
        b.items.clear();
        b.change += 1;
        b.owner = 0;
        b.change
    })
    .unwrap_or(0)
}
unsafe extern "C" fn pb_prepare_new(this: u64, sel: u64, _opts: u64) -> i64 {
    unsafe { pb_clear(this, sel) }
}
unsafe extern "C" fn pb_can_read_item_types(this: u64, _: u64, types: u64) -> u64 {
    if types == 0 {
        return 0;
    }
    let have = types_of(this);
    let n = unsafe { objc::msg_send(types, "count", &[]) };
    for i in 0..n {
        let t = uti(&text(unsafe { objc::msg_send(types, "objectAtIndex:", &[i]) }));
        if have.contains(&t) {
            return 1;
        }
        // Broad UTI conformance (e.g. public.image matches public.png/tiff/jpeg, public.text matches plain-text/html/rtf).
        if t == "public.image" && have.iter().any(|h| matches!(h.as_str(), "public.png" | "public.tiff" | "public.jpeg" | "public.svg-image" | "com.microsoft.bmp")) {
            return 1;
        }
        if (t == "public.text" || t == "public.plain-text") && have.iter().any(|h| matches!(h.as_str(), "public.utf8-plain-text" | "public.utf16-plain-text" | "public.plain-text" | "public.html" | "public.rtf")) {
            return 1;
        }
    }
    0
}
unsafe extern "C" fn pb_index_of_item(_this: u64, _: u64, _item: u64) -> u64 { 0 }
unsafe extern "C" fn pb_access_behavior(_this: u64, _: u64) -> i64 { 2 } // NSPasteboardAccessBehaviorAlwaysAllow
unsafe extern "C" fn pb_write_file_contents(this: u64, _: u64, path: u64) -> u64 {
    match std::fs::read(text(path)) {
        Ok(b) => yes(set_bytes(this, "public.data", b)),
        Err(_) => 0,
    }
}
unsafe extern "C" fn pb_read_file_contents(this: u64, _: u64, ty: u64, path: u64) -> u64 {
    let p = text(path);
    if let Some(b) = get_bytes(this, &text(ty)) {
        if std::fs::write(&p, b).is_ok() {
            return ns(&p);
        }
    }
    0
}
unsafe extern "C" fn pb_declare(this: u64, _: u64, types: u64, owner: u64) -> i64 {
    let n = unsafe { objc::msg_send(types, "count", &[]) };
    let list: Vec<String> = (0..n).map(|i| uti(&text(unsafe { objc::msg_send(types, "objectAtIndex:", &[i]) }))).collect();
    with_board(this, |b| {
        b.items = vec![Item { data: list.into_iter().map(|t| (t, Vec::new())).collect(), providers: Vec::new() }];
        b.change += 1;
        b.owner = owner;
        b.change
    })
    .unwrap_or(0)
}
unsafe extern "C" fn pb_add_types(this: u64, _: u64, types: u64, owner: u64) -> i64 {
    let n = unsafe { objc::msg_send(types, "count", &[]) };
    let list: Vec<String> = (0..n).map(|i| uti(&text(unsafe { objc::msg_send(types, "objectAtIndex:", &[i]) }))).collect();
    with_board(this, |b| {
        if b.items.is_empty() {
            b.items.push(Item::default());
        }
        for t in list {
            if !b.items[0].data.iter().any(|(x, _)| *x == t) {
                b.items[0].data.push((t, Vec::new()));
            }
        }
        if owner != 0 {
            b.owner = owner;
        }
        b.change
    })
    .unwrap_or(0)
}
unsafe extern "C" fn pb_types(this: u64, _: u64) -> u64 {
    let objs: Vec<u64> = types_of(this).iter().map(|t| ns(t)).collect();
    array_of(&objs)
}
unsafe extern "C" fn pb_avail(this: u64, _: u64, wanted: u64) -> u64 {
    let have = types_of(this);
    let n = unsafe { objc::msg_send(wanted, "count", &[]) };
    for i in 0..n {
        let t = unsafe { objc::msg_send(wanted, "objectAtIndex:", &[i]) };
        if have.contains(&uti(&text(t))) {
            return t;
        }
    }
    0
}
unsafe extern "C" fn pb_string(this: u64, _: u64, ty: u64) -> u64 {
    match get_bytes(this, &text(ty)) {
        Some(b) => ns(&String::from_utf8_lossy(&b)),
        None => 0,
    }
}
unsafe extern "C" fn pb_set_string(this: u64, _: u64, s: u64, ty: u64) -> u64 { yes(set_bytes(this, &text(ty), text(s).into_bytes())) }
unsafe extern "C" fn pb_data(this: u64, _: u64, ty: u64) -> u64 {
    match get_bytes(this, &text(ty)) {
        Some(b) => objc::push_autorelease(bridge::data_new(&b, false) as u64),
        None => 0,
    }
}
unsafe extern "C" fn pb_set_data(this: u64, _: u64, d: u64, ty: u64) -> u64 {
    yes(set_bytes(this, &text(ty), bridge::data_bytes(d as _).unwrap_or_default()))
}
unsafe extern "C" fn pb_plist(this: u64, _: u64, ty: u64) -> u64 {
    match get_bytes(this, &text(ty)) {
        Some(b) => {
            let d = bridge::data_new(&b, false);
            let v = bridge::plist_read(d, false);
            bridge::release(d);
            if v.is_null() { 0 } else { objc::push_autorelease(v as u64) }
        }
        None => 0,
    }
}
unsafe extern "C" fn pb_set_plist(this: u64, _: u64, v: u64, ty: u64) -> u64 {
    let d = bridge::plist_write(v as _, 200);
    let bytes = bridge::data_bytes(d).unwrap_or_default();
    bridge::release(d);
    yes(set_bytes(this, &text(ty), bytes))
}
unsafe extern "C" fn pb_write(this: u64, _: u64, objs: u64) -> u64 {
    let n = unsafe { objc::msg_send(objs, "count", &[]) };
    let mut ok = false;
    for i in 0..n {
        let o = unsafe { objc::msg_send(objs, "objectAtIndex:", &[i]) };
        if is_kind(o, "NSPasteboardItem") {
            // Materialize any lazy NSPasteboardItemDataProvider types right now so both
            // local reads and Wayland clipboard offers receive real bytes.
            let providers = st_get::<Item>(o).map(|it| it.providers.clone()).unwrap_or_default();
            for (prov, types) in providers {
                if prov != 0 && (unsafe { objc::msg_send(prov, "respondsToSelector:", &[objc::selector("pasteboard:item:provideDataForType:")]) } & 0xff) != 0 {
                    for t in types {
                        let already = st_get::<Item>(o)
                            .and_then(|it| it.data.iter().find(|(k, _)| *k == t))
                            .map(|(_, b)| !b.is_empty())
                            .unwrap_or(false);
                        if !already {
                            unsafe { objc::msg_send(prov, "pasteboard:item:provideDataForType:", &[this, o, ns(&t)]) };
                        }
                    }
                }
            }
            let item = st_get::<Item>(o).cloned().unwrap_or_default();
            with_board(this, |b| b.items.push(item));
            ok = true;
        } else if is_kind(o, "NSURL") {
            let s = text(unsafe { objc::msg_send(o, "absoluteString", &[]) });
            let ty = if s.starts_with("file:") { "public.file-url" } else { "public.url" };
            ok |= set_bytes(this, ty, s.into_bytes());
        } else if is_kind(o, "NSString") {
            ok |= set_bytes(this, "public.utf8-plain-text", text(o).into_bytes());
        } else if is_kind(o, "NSImage") {
            if let Some(png) = super::image::image_to_png_bytes(o) {
                ok |= set_bytes(this, "public.png", png);
            }
            let tiff = unsafe { objc::msg_send(o, "TIFFRepresentation", &[]) };
            if tiff != 0 {
                ok |= set_bytes(this, "public.tiff", bridge::data_bytes(tiff as _).unwrap_or_default());
            }
        } else if (unsafe { objc::msg_send(o, "respondsToSelector:", &[objc::selector("writableTypesForPasteboard:")]) } & 0xff) != 0 {
            let wtypes = unsafe { objc::msg_send(o, "writableTypesForPasteboard:", &[this]) };
            let wc = if wtypes != 0 { unsafe { objc::msg_send(wtypes, "count", &[]) } } else { 0 };
            let mut item = Item::default();
            for j in 0..wc {
                let ty_obj = unsafe { objc::msg_send(wtypes, "objectAtIndex:", &[j]) };
                let u = uti(&text(ty_obj));
                if (unsafe { objc::msg_send(o, "respondsToSelector:", &[objc::selector("pasteboardPropertyListForType:")]) } & 0xff) != 0 {
                    let v = unsafe { objc::msg_send(o, "pasteboardPropertyListForType:", &[ty_obj]) };
                    if v != 0 {
                        let bytes = if is_kind(v, "NSData") {
                            bridge::data_bytes(v as _).unwrap_or_default()
                        } else if is_kind(v, "NSString") {
                            text(v).into_bytes()
                        } else {
                            let d = bridge::plist_write(v as _, 200);
                            let b = bridge::data_bytes(d).unwrap_or_default();
                            bridge::release(d);
                            b
                        };
                        if !bytes.is_empty() {
                            item.data.push((u, bytes));
                            ok = true;
                        }
                    }
                }
            }
            if !item.data.is_empty() {
                with_board(this, |b| b.items.push(item));
            }
        }
    }
    publish(this);
    yes(ok)
}
unsafe extern "C" fn pb_read(this: u64, _: u64, classes: u64, _opts: u64) -> u64 {
    let n = unsafe { objc::msg_send(classes, "count", &[]) };
    let mut out = Vec::new();
    for i in 0..n {
        let c = unsafe { objc::msg_send(classes, "objectAtIndex:", &[i]) };
        let name = objc::class_name_of_object(c);
        let cname = unsafe { std::ffi::CStr::from_ptr(objc::resolve("_class_getName").map(|f| {
            let f: extern "C" fn(u64) -> *const i8 = std::mem::transmute(f);
            f(c)
        }).unwrap_or(b"\0".as_ptr() as *const i8)) }.to_string_lossy().into_owned();
        let _ = name;
        match cname.as_str() {
            "NSString" | "NSMutableString" => {
                if let Some(b) = get_bytes(this, "public.utf8-plain-text") {
                    out.push(ns(&String::from_utf8_lossy(&b)));
                }
            }
            "NSURL" => {
                for t in ["public.file-url", "public.url"] {
                    if let Some(b) = get_bytes(this, t) {
                        for line in String::from_utf8_lossy(&b).lines() {
                            let l = line.trim();
                            if !l.is_empty() && !l.starts_with('#') {
                                let u = unsafe { objc::msg_send(class("NSURL"), "URLWithString:", &[ns(l)]) };
                                if u != 0 {
                                    out.push(u);
                                }
                            }
                        }
                        break;
                    }
                }
            }
            "NSImage" => {
                for t in ["public.png", "public.tiff", "public.jpeg"] {
                    if let Some(b) = get_bytes(this, t) {
                        let d = bridge::data_new(&b, false);
                        let img = unsafe { objc::msg_send(class("NSImage"), "alloc", &[]) };
                        let img = unsafe { objc::msg_send(img, "initWithData:", &[d as u64]) };
                        bridge::release(d);
                        if img != 0 {
                            out.push(objc::push_autorelease(img));
                            break;
                        }
                    }
                }
            }
            "NSPasteboardItem" => {
                refresh_from_system(this);
                let items = with_board(this, |b| b.items.clone()).unwrap_or_default();
                for it in items {
                    let o = unsafe { objc::msg_send(class("NSPasteboardItem"), "new", &[]) };
                    if let Some(s) = st::<Item>(o) {
                        *s = it;
                    }
                    out.push(objc::push_autorelease(o));
                }
            }
            _ => {}
        }
    }
    if out.is_empty() { 0 } else { array_of(&out) }
}
unsafe extern "C" fn pb_can_read(this: u64, s: u64, classes: u64, opts: u64) -> u64 {
    let r = unsafe { pb_read(this, s, classes, opts) };
    yes(r != 0 && unsafe { objc::msg_send(r, "count", &[]) } > 0)
}
unsafe extern "C" fn pb_items(this: u64, _: u64) -> u64 {
    refresh_from_system(this);
    let items = with_board(this, |b| b.items.clone()).unwrap_or_default();
    let objs: Vec<u64> = items
        .into_iter()
        .map(|it| {
            let o = unsafe { objc::msg_send(class("NSPasteboardItem"), "new", &[]) };
            if let Some(s) = st::<Item>(o) {
                *s = it;
            }
            objc::push_autorelease(o)
        })
        .collect();
    array_of(&objs)
}
unsafe extern "C" fn pb_release_global(this: u64, _: u64) {
    let name = with_board(this, |b| b.name.clone()).unwrap_or_default();
    if name != GENERAL {
        BOARDS.lock().unwrap_or_else(|e| e.into_inner()).as_mut().map(|m| m.remove(&name));
    }
}

// NSPasteboardItem
fn item(obj: u64) -> Option<&'static mut Item> {
    st_of::<Item>(obj, "NSPasteboardItem")
}
unsafe extern "C" fn it_types(this: u64, _: u64) -> u64 {
    let v: Vec<u64> = item(this).map(|i| types_from_item(i).into_iter().map(|t| ns(&t)).collect()).unwrap_or_default();
    array_of(&v)
}
unsafe extern "C" fn it_set_provider(this: u64, _: u64, provider: u64, types: u64) -> u64 {
    if provider == 0 || types == 0 {
        return 0;
    }
    let n = unsafe { objc::msg_send(types, "count", &[]) };
    let mut list = Vec::new();
    for i in 0..n {
        let t = uti(&text(unsafe { objc::msg_send(types, "objectAtIndex:", &[i]) }));
        if !t.is_empty() {
            list.push(t);
        }
    }
    let Some(it) = item(this) else { return 0 };
    for t in &list {
        if !it.data.iter().any(|(k, _)| k == t) {
            it.data.push((t.clone(), Vec::new()));
        }
    }
    objc::retain_object(provider);
    it.providers.push((provider, list));
    1
}
fn it_set(this: u64, ty: &str, bytes: Vec<u8>) -> bool {
    let u = uti(ty);
    let Some(i) = item(this) else { return false };
    if let Some(e) = i.data.iter_mut().find(|(t, _)| *t == u) {
        e.1 = bytes;
    } else {
        i.data.push((u, bytes));
    }
    true
}
fn it_get(this: u64, ty: &str) -> Option<Vec<u8>> {
    let u = uti(ty);
    item(this).and_then(|i| get_bytes_from_item(i, &u))
}
unsafe extern "C" fn it_set_string(this: u64, _: u64, s: u64, ty: u64) -> u64 { yes(it_set(this, &text(ty), text(s).into_bytes())) }
unsafe extern "C" fn it_set_data(this: u64, _: u64, d: u64, ty: u64) -> u64 { yes(it_set(this, &text(ty), bridge::data_bytes(d as _).unwrap_or_default())) }
unsafe extern "C" fn it_set_plist(this: u64, _: u64, v: u64, ty: u64) -> u64 {
    let d = bridge::plist_write(v as _, 200);
    let bytes = bridge::data_bytes(d).unwrap_or_default();
    bridge::release(d);
    yes(it_set(this, &text(ty), bytes))
}
unsafe extern "C" fn it_string(this: u64, _: u64, ty: u64) -> u64 {
    match it_get(this, &text(ty)) {
        Some(b) => ns(&String::from_utf8_lossy(&b)),
        None => 0,
    }
}
unsafe extern "C" fn it_data(this: u64, _: u64, ty: u64) -> u64 {
    match it_get(this, &text(ty)) {
        Some(b) => objc::push_autorelease(bridge::data_new(&b, false) as u64),
        None => 0,
    }
}
unsafe extern "C" fn it_plist(this: u64, _: u64, ty: u64) -> u64 {
    match it_get(this, &text(ty)) {
        Some(b) => {
            let d = bridge::data_new(&b, false);
            let v = bridge::plist_read(d, false);
            bridge::release(d);
            if v.is_null() { 0 } else { objc::push_autorelease(v as u64) }
        }
        None => 0,
    }
}
unsafe extern "C" fn it_avail(this: u64, _: u64, wanted: u64) -> u64 {
    let have: Vec<String> = item(this).map(|i| types_from_item(i)).unwrap_or_default();
    let n = unsafe { objc::msg_send(wanted, "count", &[]) };
    for i in 0..n {
        let t = unsafe { objc::msg_send(wanted, "objectAtIndex:", &[i]) };
        if have.contains(&uti(&text(t))) {
            return t;
        }
    }
    0
}

pub fn register() {
    let _ = root("NSPasteboard")
        .meta("generalPasteboard", pb_general as *const (), "@@:")
        .meta("pasteboardWithName:", pb_named as *const (), "@@:@")
        .meta("pasteboardWithUniqueName", pb_unique as *const (), "@@:")
        .inst("name", pb_name as *const (), "@@:")
        .inst("changeCount", pb_change as *const (), "q@:")
        .inst("clearContents", pb_clear as *const (), "q@:")
        .inst("prepareForNewContentsWithOptions:", pb_prepare_new as *const (), "q@:Q")
        .inst("declareTypes:owner:", pb_declare as *const (), "q@:@@")
        .inst("addTypes:owner:", pb_add_types as *const (), "q@:@@")
        .inst("types", pb_types as *const (), "@@:")
        .inst("availableTypeFromArray:", pb_avail as *const (), "@@:@")
        .inst("stringForType:", pb_string as *const (), "@@:@")
        .inst("setString:forType:", pb_set_string as *const (), "B@:@@")
        .inst("dataForType:", pb_data as *const (), "@@:@")
        .inst("setData:forType:", pb_set_data as *const (), "B@:@@")
        .inst("propertyListForType:", pb_plist as *const (), "@@:@")
        .inst("setPropertyList:forType:", pb_set_plist as *const (), "B@:@@")
        .inst("writeObjects:", pb_write as *const (), "B@:@")
        .inst("readObjectsForClasses:options:", pb_read as *const (), "@@:@@")
        .inst("canReadObjectForClasses:options:", pb_can_read as *const (), "B@:@@")
        .inst("canReadItemWithDataConformingToTypes:", pb_can_read_item_types as *const (), "B@:@")
        .inst("indexOfPasteboardItem:", pb_index_of_item as *const (), "Q@:@")
        .inst("accessBehavior", pb_access_behavior as *const (), "q@:")
        .inst("writeFileContents:", pb_write_file_contents as *const (), "B@:@")
        .inst("readFileContentsType:toFile:", pb_read_file_contents as *const (), "@@:@@")
        .inst("pasteboardItems", pb_items as *const (), "@@:")
        .inst("releaseGlobally", pb_release_global as *const (), "v@:");
    let _ = root("NSPasteboardItem")
        .inst("init", init_self as *const (), "@@:")
        .inst("types", it_types as *const (), "@@:")
        .inst("setDataProvider:forTypes:", it_set_provider as *const (), "B@:@@")
        .inst("setString:forType:", it_set_string as *const (), "B@:@@")
        .inst("setData:forType:", it_set_data as *const (), "B@:@@")
        .inst("setPropertyList:forType:", it_set_plist as *const (), "B@:@@")
        .inst("stringForType:", it_string as *const (), "@@:@")
        .inst("dataForType:", it_data as *const (), "@@:@")
        .inst("propertyListForType:", it_plist as *const (), "@@:@")
        .inst("availableTypeFromArray:", it_avail as *const (), "@@:@");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasteboard_prepare_and_png_tiff_roundtrip() {
        crate::frameworks::foundation::ensure();
        crate::frameworks::appkit::ensure();
        let pb = unsafe { objc::msg_send(class("NSPasteboard"), "pasteboardWithUniqueName", &[]) };
        let c1 = unsafe { objc::msg_send(pb, "prepareForNewContentsWithOptions:", &[0]) } as i64;
        assert!(c1 >= 1);

        // Encode a small 2x2 RGBA PNG and write it via NSPasteboardItem -> writeObjects:
        let rgba = [255u8, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255];
        let png = crate::frameworks::coregraphics::cg::image::encode_png(2, 2, &rgba).unwrap();
        let item = unsafe { objc::msg_send(class("NSPasteboardItem"), "new", &[]) };
        let d = bridge::data_new(&png, false);
        assert_eq!(unsafe { objc::msg_send(item, "setData:forType:", &[d as u64, ns("public.png")]) }, 1);
        bridge::release(d);
        let arr = array_of(&[item]);
        assert_eq!(unsafe { objc::msg_send(pb, "writeObjects:", &[arr]) }, 1);

        // Reading TIFF must transparently convert PNG -> TIFF, and NSImage initWithPasteboard: must succeed!
        let tiff_data = unsafe { objc::msg_send(pb, "dataForType:", &[ns("public.tiff")]) };
        assert_ne!(tiff_data, 0);
        let tiff_bytes = bridge::data_bytes(tiff_data as _).unwrap();
        assert!(tiff_bytes.starts_with(b"II*\0"));
        let (w, h, dec, ty) = crate::frameworks::coregraphics::cg::image::decode_encoded(&tiff_bytes).unwrap();
        assert_eq!((w, h, ty), (2, 2, "public.tiff"));
        assert_eq!(dec[0..4], [255, 0, 0, 255]);

        assert_eq!(unsafe { objc::msg_send(class("NSImage"), "canInitWithPasteboard:", &[pb]) }, 1);
        let img = unsafe { objc::msg_send(class("NSImage"), "alloc", &[]) };
        let img = unsafe { objc::msg_send(img, "initWithPasteboard:", &[pb]) };
        assert_ne!(img, 0);
        assert_eq!(unsafe { objc::msg_send(pb, "canReadItemWithDataConformingToTypes:", &[array_of(&[ns("public.image")])]) }, 1);
    }
}

/// Test hook: raw bytes on a named pasteboard.
#[cfg(test)]
pub fn peek(name: &str, ty: &str) -> Option<Vec<u8>> {
    let b = board_named(name);
    get_bytes(b, ty)
}
