//! Apple platform Swift overlay implementations:
//! `UniformTypeIdentifiers` (`UTType`), `AppIntents`, `Charts`, `AppKit` diffable
//! data sources, `_MapKit_SwiftUI`, `_AVKit_SwiftUI`, `CoreGraphics` color literal,
//! `FoundationModels`, `PhotosUI`, `CoreTransferable`, `Darwin`, `Network`,
//! `AVFoundation` async properties, `Symbols`, `WidgetKit`, and remaining
//! `Combine` / `Observation` / `_Concurrency` helpers.

#![allow(non_snake_case, dead_code)]

use super::abi::{self, rd64, wr32, wr64};
use super::{arena, concurrency, heap, metadata, observation, stdlib, swiftui, swiftui_ext};
use crate::frameworks::corefoundation::cf::bridge;
use crate::frameworks::coregraphics;
use crate::frameworks::objc;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

fn make_async_tu(fn_addr: u64) -> u64 {
    let p = arena::alloc(16, 8);
    arena::set_rel(p, fn_addr);
    wr32(p + 4, 64);
    p
}

fn resume_async_zero(f: &mut abi::Frame, ret0: u64, ret1: u64, err: u64) {
    let ctx = f.async_ctx;
    if ctx == 0 {
        return;
    }
    let resume = rd64(ctx + 8);
    if resume != 0 {
        let mut call = abi::SwiftCall {
            func: resume,
            self_: err,
            async_ctx: ctx,
            error: err,
            ..Default::default()
        };
        call.gpr[0] = ret0;
        call.gpr[1] = ret1;
        abi::invoke(&mut call);
    }
}

// ================================================================ UniformTypeIdentifiers (UTType)

#[derive(Clone, Debug)]
struct UtTypeInfo {
    identifier: &'static str,
    ext: Option<&'static str>,
    mime: Option<&'static str>,
    desc: &'static str,
    supertypes: &'static [&'static str],
}

const UT_TABLE: &[UtTypeInfo] = &[
    UtTypeInfo { identifier: "public.item", ext: None, mime: None, desc: "Item", supertypes: &[] },
    UtTypeInfo { identifier: "public.content", ext: None, mime: None, desc: "Content", supertypes: &[] },
    UtTypeInfo { identifier: "public.composite-content", ext: None, mime: None, desc: "Composite Content", supertypes: &["public.content"] },
    UtTypeInfo { identifier: "public.data", ext: None, mime: Some("application/octet-stream"), desc: "Data", supertypes: &["public.item"] },
    UtTypeInfo { identifier: "public.directory", ext: None, mime: None, desc: "Directory", supertypes: &["public.item"] },
    UtTypeInfo { identifier: "public.folder", ext: None, mime: None, desc: "Folder", supertypes: &["public.directory", "public.item"] },
    UtTypeInfo { identifier: "com.apple.application-bundle", ext: Some("app"), mime: None, desc: "Application", supertypes: &["public.directory", "public.item"] },
    UtTypeInfo { identifier: "public.file-url", ext: None, mime: None, desc: "File URL", supertypes: &["public.url", "public.data", "public.item"] },
    UtTypeInfo { identifier: "public.archive", ext: Some("zip"), mime: Some("application/zip"), desc: "Archive", supertypes: &["public.data", "public.item"] },
    UtTypeInfo { identifier: "public.text", ext: Some("txt"), mime: Some("text/plain"), desc: "Text", supertypes: &["public.content", "public.data", "public.item"] },
    UtTypeInfo { identifier: "public.plain-text", ext: Some("txt"), mime: Some("text/plain"), desc: "Plain Text", supertypes: &["public.text", "public.content", "public.data", "public.item"] },
    UtTypeInfo { identifier: "public.source-code", ext: Some("txt"), mime: Some("text/plain"), desc: "Source Code", supertypes: &["public.plain-text", "public.text", "public.content", "public.data", "public.item"] },
    UtTypeInfo { identifier: "public.delimited-values-text", ext: Some("csv"), mime: Some("text/plain"), desc: "Delimited Text", supertypes: &["public.text", "public.content", "public.data", "public.item"] },
    UtTypeInfo { identifier: "public.comma-separated-values-text", ext: Some("csv"), mime: Some("text/csv"), desc: "CSV", supertypes: &["public.delimited-values-text", "public.text", "public.content", "public.data", "public.item"] },
    UtTypeInfo { identifier: "public.json", ext: Some("json"), mime: Some("application/json"), desc: "JSON", supertypes: &["public.text", "public.content", "public.data", "public.item"] },
    UtTypeInfo { identifier: "com.apple.property-list", ext: Some("plist"), mime: Some("application/x-plist"), desc: "Property List", supertypes: &["public.data", "public.item"] },
    UtTypeInfo { identifier: "com.apple.xml-property-list", ext: Some("plist"), mime: Some("application/xml"), desc: "XML Property List", supertypes: &["com.apple.property-list", "public.text", "public.data", "public.item"] },
    UtTypeInfo { identifier: "com.apple.binary-property-list", ext: Some("plist"), mime: Some("application/x-plist"), desc: "Binary Property List", supertypes: &["com.apple.property-list", "public.data", "public.item"] },
    UtTypeInfo { identifier: "public.spreadsheet", ext: Some("xlsx"), mime: Some("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"), desc: "Spreadsheet", supertypes: &["public.content", "public.data", "public.item"] },
    UtTypeInfo { identifier: "public.presentation", ext: Some("pptx"), mime: Some("application/vnd.openxmlformats-officedocument.presentationml.presentation"), desc: "Presentation", supertypes: &["public.composite-content", "public.content", "public.data", "public.item"] },
    UtTypeInfo { identifier: "com.adobe.pdf", ext: Some("pdf"), mime: Some("application/pdf"), desc: "PDF Document", supertypes: &["public.composite-content", "public.content", "public.data", "public.item"] },
    UtTypeInfo { identifier: "public.image", ext: Some("png"), mime: Some("image/png"), desc: "Image", supertypes: &["public.content", "public.data", "public.item"] },
    UtTypeInfo { identifier: "public.png", ext: Some("png"), mime: Some("image/png"), desc: "PNG Image", supertypes: &["public.image", "public.content", "public.data", "public.item"] },
    UtTypeInfo { identifier: "public.jpeg", ext: Some("jpg"), mime: Some("image/jpeg"), desc: "JPEG Image", supertypes: &["public.image", "public.content", "public.data", "public.item"] },
    UtTypeInfo { identifier: "com.compuserve.gif", ext: Some("gif"), mime: Some("image/gif"), desc: "GIF Image", supertypes: &["public.image", "public.content", "public.data", "public.item"] },
    UtTypeInfo { identifier: "public.heic", ext: Some("heic"), mime: Some("image/heic"), desc: "HEIC Image", supertypes: &["public.image", "public.content", "public.data", "public.item"] },
    UtTypeInfo { identifier: "org.webmproject.webp", ext: Some("webp"), mime: Some("image/webp"), desc: "WebP Image", supertypes: &["public.image", "public.content", "public.data", "public.item"] },
    UtTypeInfo { identifier: "public.svg-image", ext: Some("svg"), mime: Some("image/svg+xml"), desc: "SVG Image", supertypes: &["public.image", "public.text", "public.content", "public.data", "public.item"] },
    UtTypeInfo { identifier: "public.audiovisual-content", ext: Some("mp4"), mime: Some("video/mp4"), desc: "Audiovisual Content", supertypes: &["public.content", "public.data", "public.item"] },
    UtTypeInfo { identifier: "public.movie", ext: Some("mov"), mime: Some("video/quicktime"), desc: "Movie", supertypes: &["public.audiovisual-content", "public.content", "public.data", "public.item"] },
    UtTypeInfo { identifier: "public.audio", ext: Some("mp3"), mime: Some("audio/mpeg"), desc: "Audio", supertypes: &["public.audiovisual-content", "public.content", "public.data", "public.item"] },
];

struct UtRecord {
    identifier: String,
    ext: Option<String>,
    mime: Option<String>,
    desc: String,
    supertypes: Vec<String>,
}

fn ut_store() -> &'static Mutex<HashMap<u64, UtRecord>> {
    static M: OnceLock<Mutex<HashMap<u64, UtRecord>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn ut_by_id() -> &'static Mutex<HashMap<String, u64>> {
    static M: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn ut_handle_for_id(id: &str) -> u64 {
    if let Some(&h) = ut_by_id().lock().unwrap().get(id) {
        return h;
    }
    let rec = if let Some(info) = UT_TABLE.iter().find(|i| i.identifier == id) {
        UtRecord {
            identifier: info.identifier.to_string(),
            ext: info.ext.map(str::to_string),
            mime: info.mime.map(str::to_string),
            desc: info.desc.to_string(),
            supertypes: info.supertypes.iter().map(|s| s.to_string()).collect(),
        }
    } else {
        UtRecord {
            identifier: id.to_string(),
            ext: id.rsplit('.').next().map(str::to_string),
            mime: None,
            desc: id.to_string(),
            supertypes: vec!["public.data".into(), "public.item".into()],
        }
    };
    let h = swiftui_ext::alloc_immortal_box(0);
    ut_store().lock().unwrap().insert(h, rec);
    ut_by_id().lock().unwrap().insert(id.to_string(), h);
    h
}

fn ut_lookup_ext(ext_raw: &str) -> u64 {
    let ext = ext_raw.trim_start_matches('.').to_ascii_lowercase();
    let id = match ext.as_str() {
        "png" => "public.png",
        "jpg" | "jpeg" => "public.jpeg",
        "gif" => "com.compuserve.gif",
        "heic" | "heif" => "public.heic",
        "webp" => "org.webmproject.webp",
        "svg" => "public.svg-image",
        "pdf" => "com.adobe.pdf",
        "json" => "public.json",
        "csv" => "public.comma-separated-values-text",
        "txt" | "md" | "log" => "public.plain-text",
        "plist" => "com.apple.property-list",
        "zip" | "tar" | "gz" => "public.archive",
        "mp4" | "mov" | "m4v" | "webm" => "public.movie",
        "mp3" | "wav" | "m4a" | "ogg" | "flac" => "public.audio",
        "app" => "com.apple.application-bundle",
        "xlsx" | "xls" | "numbers" => "public.spreadsheet",
        "pptx" | "ppt" | "key" => "public.presentation",
        "rs" | "swift" | "py" | "js" | "ts" | "c" | "cpp" | "h" | "go" | "java" => "public.source-code",
        _ => {
            let dyn_id = format!("dyn.ext.{ext}");
            return ut_handle_for_id(&dyn_id);
        }
    };
    ut_handle_for_id(id)
}

fn ut_lookup_mime(mime_raw: &str) -> u64 {
    let m = mime_raw.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    if let Some(info) = UT_TABLE.iter().find(|i| i.mime == Some(m.as_str())) {
        return ut_handle_for_id(info.identifier);
    }
    if m.starts_with("image/") {
        return ut_handle_for_id("public.image");
    }
    if m.starts_with("video/") {
        return ut_handle_for_id("public.movie");
    }
    if m.starts_with("audio/") {
        return ut_handle_for_id("public.audio");
    }
    if m.starts_with("text/") {
        return ut_handle_for_id("public.text");
    }
    ut_handle_for_id("public.data")
}

fn ut_conforms(a_h: u64, b_h: u64) -> bool {
    if a_h == b_h && a_h != 0 {
        return true;
    }
    let st = ut_store().lock().unwrap();
    let (Some(a), Some(b)) = (st.get(&a_h), st.get(&b_h)) else {
        return false;
    };
    a.identifier == b.identifier || a.supertypes.iter().any(|s| s == &b.identifier)
}

fn ut_read_self(f: &abi::Frame) -> u64 {
    if f.self_ >= 0x1000 {
        let v = rd64(f.self_);
        if ut_store().lock().unwrap().contains_key(&v) {
            return v;
        }
        if ut_store().lock().unwrap().contains_key(&f.self_) {
            return f.self_;
        }
    }
    if f.arg(0) >= 0x1000 && ut_store().lock().unwrap().contains_key(&f.arg(0)) {
        return f.arg(0);
    }
    0
}

fn ut_write_out(f: &mut abi::Frame, h: u64) {
    if f.indirect >= 0x1000 {
        wr64(f.indirect, h);
    }
    f.ret1(h);
}

extern "C" fn body_ut_static<const IDX: usize>(f: &mut abi::Frame) {
    let id = UT_TABLE.get(IDX).map(|i| i.identifier).unwrap_or("public.data");
    ut_write_out(f, ut_handle_for_id(id));
}
crate::swift_entry!(obuntu_ut_item, body_ut_static::<0>);
crate::swift_entry!(obuntu_ut_content, body_ut_static::<1>);
crate::swift_entry!(obuntu_ut_composite_content, body_ut_static::<2>);
crate::swift_entry!(obuntu_ut_data, body_ut_static::<3>);
crate::swift_entry!(obuntu_ut_folder, body_ut_static::<5>);
crate::swift_entry!(obuntu_ut_app_bundle, body_ut_static::<6>);
crate::swift_entry!(obuntu_ut_file_url, body_ut_static::<7>);
crate::swift_entry!(obuntu_ut_archive, body_ut_static::<8>);
crate::swift_entry!(obuntu_ut_text, body_ut_static::<9>);
crate::swift_entry!(obuntu_ut_source_code, body_ut_static::<11>);
crate::swift_entry!(obuntu_ut_delimited_text, body_ut_static::<12>);
crate::swift_entry!(obuntu_ut_csv, body_ut_static::<13>);
crate::swift_entry!(obuntu_ut_json, body_ut_static::<14>);
crate::swift_entry!(obuntu_ut_plist, body_ut_static::<15>);
crate::swift_entry!(obuntu_ut_xml_plist, body_ut_static::<16>);
crate::swift_entry!(obuntu_ut_bin_plist, body_ut_static::<17>);
crate::swift_entry!(obuntu_ut_spreadsheet, body_ut_static::<18>);
crate::swift_entry!(obuntu_ut_presentation, body_ut_static::<19>);
crate::swift_entry!(obuntu_ut_pdf, body_ut_static::<20>);
crate::swift_entry!(obuntu_ut_image, body_ut_static::<21>);
crate::swift_entry!(obuntu_ut_png, body_ut_static::<22>);
crate::swift_entry!(obuntu_ut_jpeg, body_ut_static::<23>);
crate::swift_entry!(obuntu_ut_gif, body_ut_static::<24>);
crate::swift_entry!(obuntu_ut_heic, body_ut_static::<25>);
crate::swift_entry!(obuntu_ut_webp, body_ut_static::<26>);
crate::swift_entry!(obuntu_ut_svg, body_ut_static::<27>);
crate::swift_entry!(obuntu_ut_av_content, body_ut_static::<28>);
crate::swift_entry!(obuntu_ut_movie, body_ut_static::<29>);
crate::swift_entry!(obuntu_ut_audio, body_ut_static::<30>);

extern "C" fn body_ut_tag_ext(f: &mut abi::Frame) {
    let (w0, w1) = stdlib::rust_to_string("public.filename-extension");
    if f.indirect >= 0x1000 {
        wr64(f.indirect, w0);
        wr64(f.indirect + 8, w1);
    }
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_ut_tag_ext, body_ut_tag_ext);

extern "C" fn body_ut_init_id(f: &mut abi::Frame) {
    let s = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let h = if s.is_empty() { 0 } else { ut_handle_for_id(&s) };
    ut_write_out(f, h);
}
crate::swift_entry!(obuntu_ut_init_id, body_ut_init_id);

extern "C" fn body_ut_init_ext(f: &mut abi::Frame) {
    let s = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let h = if s.is_empty() { 0 } else { ut_lookup_ext(&s) };
    ut_write_out(f, h);
}
crate::swift_entry!(obuntu_ut_init_ext, body_ut_init_ext);

extern "C" fn body_ut_init_mime(f: &mut abi::Frame) {
    let s = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let h = if s.is_empty() { 0 } else { ut_lookup_mime(&s) };
    ut_write_out(f, h);
}
crate::swift_entry!(obuntu_ut_init_mime, body_ut_init_mime);

extern "C" fn body_ut_identifier(f: &mut abi::Frame) {
    let h = ut_read_self(f);
    let id = ut_store()
        .lock()
        .unwrap()
        .get(&h)
        .map(|r| r.identifier.clone())
        .unwrap_or_else(|| "public.data".into());
    let (w0, w1) = stdlib::rust_to_string(&id);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_ut_identifier, body_ut_identifier);

extern "C" fn body_ut_pref_ext(f: &mut abi::Frame) {
    let h = ut_read_self(f);
    let ext = ut_store().lock().unwrap().get(&h).and_then(|r| r.ext.clone());
    if let Some(e) = ext {
        let (w0, w1) = stdlib::rust_to_string(&e);
        f.ret2(w0, w1);
    } else {
        f.ret2(0, 0);
    }
}
crate::swift_entry!(obuntu_ut_pref_ext, body_ut_pref_ext);

extern "C" fn body_ut_pref_mime(f: &mut abi::Frame) {
    let h = ut_read_self(f);
    let mime = ut_store().lock().unwrap().get(&h).and_then(|r| r.mime.clone());
    if let Some(m) = mime {
        let (w0, w1) = stdlib::rust_to_string(&m);
        f.ret2(w0, w1);
    } else {
        f.ret2(0, 0);
    }
}
crate::swift_entry!(obuntu_ut_pref_mime, body_ut_pref_mime);

extern "C" fn body_ut_loc_desc(f: &mut abi::Frame) {
    let h = ut_read_self(f);
    let d = ut_store().lock().unwrap().get(&h).map(|r| r.desc.clone());
    if let Some(desc) = d {
        let (w0, w1) = stdlib::rust_to_string(&desc);
        f.ret2(w0, w1);
    } else {
        f.ret2(0, 0);
    }
}
crate::swift_entry!(obuntu_ut_loc_desc, body_ut_loc_desc);

extern "C" fn body_ut_conforms(f: &mut abi::Frame) {
    let a = ut_read_self(f);
    let b_raw = f.arg(0);
    let b = if b_raw >= 0x1000 && !ut_store().lock().unwrap().contains_key(&b_raw) {
        rd64(b_raw)
    } else {
        b_raw
    };
    f.ret1(ut_conforms(a, b) as u64);
}
crate::swift_entry!(obuntu_ut_conforms, body_ut_conforms);

extern "C" fn body_ut_is_subtype(f: &mut abi::Frame) {
    let a = ut_read_self(f);
    let b_raw = f.arg(0);
    let b = if b_raw >= 0x1000 && !ut_store().lock().unwrap().contains_key(&b_raw) {
        rd64(b_raw)
    } else {
        b_raw
    };
    f.ret1((a != b && ut_conforms(a, b)) as u64);
}
crate::swift_entry!(obuntu_ut_is_subtype, body_ut_is_subtype);

extern "C" fn body_ut_types_for_tag(f: &mut abi::Frame) {
    let tag = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let h = if tag.contains('/') { ut_lookup_mime(&tag) } else { ut_lookup_ext(&tag) };
    let arr = make_1word_array(&[h]);
    f.ret1(arr);
}
crate::swift_entry!(obuntu_ut_types_for_tag, body_ut_types_for_tag);

extern "C" fn body_ut_bridge_objc(f: &mut abi::Frame) {
    let h = ut_read_self(f);
    let id = ut_store()
        .lock()
        .unwrap()
        .get(&h)
        .map(|r| r.identifier.clone())
        .unwrap_or_else(|| "public.data".into());
    let cls = objc::class_by_name("UTType");
    if cls != 0 {
        let ns = bridge::str_new(&id, false) as u64;
        let obj = unsafe { objc::msg_send(cls, "typeWithIdentifier:", &[ns]) };
        super::interop::objc_release(ns);
        if obj != 0 {
            f.ret1(obj);
            return;
        }
    }
    f.ret1(bridge::str_new(&id, false) as u64);
}
crate::swift_entry!(obuntu_ut_bridge_objc, body_ut_bridge_objc);

fn make_1word_array(items: &[u64]) -> u64 {
    if items.is_empty() {
        return stdlib::empty_array_storage();
    }
    let elem_md = stdlib::md_int();
    let arr_md = stdlib::array_storage_metadata_for(elem_md);
    let bytes = 32 + items.len() * 8;
    let obj = heap::swift_allocObject(arr_md, bytes, 7);
    wr64(obj + 16, items.len() as u64);
    wr64(obj + 24, (items.len() as u64) << 1);
    for (i, &v) in items.iter().enumerate() {
        wr64(obj + 32 + (i * 8) as u64, v);
    }
    obj
}

// ================================================================ Darwin Overlay

extern "C" {
    fn __errno_location() -> *mut i32;
    fn open(path: *const i8, flags: i32, ...) -> i32;
    fn fcntl(fd: i32, cmd: i32, ...) -> i32;
    static stderr: *mut std::ffi::c_void;
}

extern "C" fn body_darwin_errno(f: &mut abi::Frame) {
    let e = unsafe { *__errno_location() };
    f.ret1(e as u32 as u64);
}
crate::swift_entry!(obuntu_darwin_errno, body_darwin_errno);

extern "C" fn body_darwin_open(f: &mut abi::Frame) {
    let path = f.arg(0) as *const i8;
    let flags = f.arg(1) as i32;
    let rc = if path.is_null() { -1 } else { unsafe { open(path, flags, 0o644) } };
    f.ret1(rc as i64 as u64);
}
crate::swift_entry!(obuntu_darwin_open, body_darwin_open);

extern "C" fn body_darwin_fcntl(f: &mut abi::Frame) {
    let fd = f.arg(0) as i32;
    let cmd = f.arg(1) as i32;
    let arg = f.arg(2) as i32;
    let rc = unsafe { fcntl(fd, cmd, arg) };
    f.ret1(rc as i64 as u64);
}
crate::swift_entry!(obuntu_darwin_fcntl, body_darwin_fcntl);

extern "C" fn body_darwin_stderr(f: &mut abi::Frame) {
    f.ret1(unsafe { stderr as u64 });
}
crate::swift_entry!(obuntu_darwin_stderr, body_darwin_stderr);

extern "C" fn body_darwin_sig_ign(f: &mut abi::Frame) {
    f.ret1(1); // SIG_IGN == (void(*)(int))1
}
crate::swift_entry!(obuntu_darwin_sig_ign, body_darwin_sig_ign);

extern "C" fn body_darwin_posix_init_raw(f: &mut abi::Frame) {
    let raw = f.arg(0) as i32;
    if raw >= 1 && raw <= 107 {
        f.ret2(raw as u32 as u64, 0);
    } else {
        f.ret2(0, 1);
    }
}
crate::swift_entry!(obuntu_darwin_posix_init_raw, body_darwin_posix_init_raw);

extern "C" fn body_darwin_posix_raw(f: &mut abi::Frame) {
    f.ret1(f.self_ & 0xffff_ffff);
}
crate::swift_entry!(obuntu_darwin_posix_raw, body_darwin_posix_raw);

// ================================================================ Network Overlay (NWConnection / NWParameters)

struct NwConnState {
    host: String,
    port: u16,
    state_handler: Option<(u64, u64)>,
    queue: u64,
    stream: Option<std::net::TcpStream>,
}

fn nw_conns() -> &'static Mutex<HashMap<u64, NwConnState>> {
    static M: OnceLock<Mutex<HashMap<u64, NwConnState>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

extern "C" fn body_nw_params_tcp(f: &mut abi::Frame) {
    let obj = swiftui_ext::alloc_immortal_box(1);
    f.ret1(obj);
}
crate::swift_entry!(obuntu_nw_params_tcp, body_nw_params_tcp);

extern "C" fn body_nw_content_ctx_default(f: &mut abi::Frame) {
    let obj = swiftui_ext::alloc_immortal_box(2);
    f.ret1(obj);
}
crate::swift_entry!(obuntu_nw_content_ctx_default, body_nw_content_ctx_default);

extern "C" fn body_nw_conn_init(f: &mut abi::Frame) {
    let obj = if f.self_ >= 0x1000 { f.self_ } else { swiftui_ext::alloc_immortal_box(0) };
    nw_conns().lock().unwrap().insert(
        obj,
        NwConnState { host: "127.0.0.1".into(), port: 0, state_handler: None, queue: 0, stream: None },
    );
    f.ret1(obj);
}
crate::swift_entry!(obuntu_nw_conn_init, body_nw_conn_init);

extern "C" fn body_nw_conn_set_state_handler(f: &mut abi::Frame) {
    let obj = f.self_;
    let func = f.arg(0);
    let ctx = f.arg(1);
    if let Some(st) = nw_conns().lock().unwrap().get_mut(&obj) {
        st.state_handler = if func != 0 { Some((func, ctx)) } else { None };
    }
}
crate::swift_entry!(obuntu_nw_conn_set_state_handler, body_nw_conn_set_state_handler);

extern "C" fn body_nw_conn_start(f: &mut abi::Frame) {
    let obj = f.self_;
    let q = f.arg(0);
    if let Some(st) = nw_conns().lock().unwrap().get_mut(&obj) {
        st.queue = q;
        if st.port != 0 {
            st.stream = std::net::TcpStream::connect((st.host.as_str(), st.port)).ok();
        }
    }
}
crate::swift_entry!(obuntu_nw_conn_start, body_nw_conn_start);

extern "C" fn body_nw_conn_send(f: &mut abi::Frame) {
    let obj = f.self_;
    let _ = obj;
    // SendCompletion enum is passed; no-op if disconnected.
    f.ret1(0);
}
crate::swift_entry!(obuntu_nw_conn_send, body_nw_conn_send);

extern "C" fn body_nw_conn_receive(f: &mut abi::Frame) {
    let _ = f.self_;
    f.ret1(0);
}
crate::swift_entry!(obuntu_nw_conn_receive, body_nw_conn_receive);

// ================================================================ Combine / Observation / Concurrency

extern "C" fn body_obs_with_tracking(f: &mut abi::Frame) {
    let apply_fn = f.arg(0);
    let apply_ctx = f.arg(1);
    let change_fn = f.arg(2);
    let change_ctx = f.arg(3);
    let out = f.indirect;
    let on_change = move || {
        if change_fn >= 0x1000 {
            let mut sc = abi::SwiftCall { func: change_fn, self_: change_ctx, ..Default::default() };
            abi::invoke(&mut sc);
        }
    };
    let ret = observation::with_observation_tracking(
        || {
            if apply_fn >= 0x1000 {
                let mut sc = abi::SwiftCall {
                    func: apply_fn,
                    self_: apply_ctx,
                    indirect: out,
                    ..Default::default()
                };
                abi::invoke(&mut sc);
                (sc.ret[0], sc.ret[1])
            } else {
                (0, 0)
            }
        },
        on_change,
    );
    f.ret2(ret.0, ret.1);
}
crate::swift_entry!(obuntu_obs_with_tracking, body_obs_with_tracking);

extern "C" fn body_combine_merge_many(f: &mut abi::Frame) {
    let arr = f.arg(0);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, arr);
    }
    f.ret1(arr);
}
crate::swift_entry!(obuntu_combine_merge_many, body_combine_merge_many);

extern "C" fn body_task_escalate_priority(_f: &mut abi::Frame) {}
crate::swift_entry!(obuntu_task_escalate_priority, body_task_escalate_priority);

extern "C" fn body_async_seq_lines(f: &mut abi::Frame) {
    if f.indirect >= 0x1000 {
        wr64(f.indirect, f.self_);
    }
    f.ret1(f.self_);
}
crate::swift_entry!(obuntu_async_seq_lines, body_async_seq_lines);

// ================================================================ AVFoundation Async Properties

extern "C" fn body_av_prop_desc(f: &mut abi::Frame) {
    let (w0, w1) = stdlib::rust_to_string("AVAsyncProperty");
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_av_prop_desc, body_av_prop_desc);

extern "C" fn body_av_prop_key(f: &mut abi::Frame) {
    let key = match f.self_ {
        1 => "naturalSize",
        2 => "preferredTransform",
        3 => "duration",
        _ => "property",
    };
    let (w0, w1) = stdlib::rust_to_string(key);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_av_prop_key, body_av_prop_key);

extern "C" fn body_av_prop_const<const KIND: u64>(f: &mut abi::Frame) {
    let obj = swiftui_ext::alloc_immortal_box(KIND);
    f.ret1(obj);
}
crate::swift_entry!(obuntu_av_prop_natural_size, body_av_prop_const::<1>);
crate::swift_entry!(obuntu_av_prop_pref_xform, body_av_prop_const::<2>);
crate::swift_entry!(obuntu_av_prop_duration, body_av_prop_const::<3>);

extern "C" fn body_darwin_s_ifmt(f: &mut abi::Frame) { f.ret1(0o170000); }
crate::swift_entry!(obuntu_darwin_s_ifmt, body_darwin_s_ifmt);
extern "C" fn body_darwin_s_ifdir(f: &mut abi::Frame) { f.ret1(0o040000); }
crate::swift_entry!(obuntu_darwin_s_ifdir, body_darwin_s_ifdir);
extern "C" fn body_darwin_s_iflnk(f: &mut abi::Frame) { f.ret1(0o120000); }
crate::swift_entry!(obuntu_darwin_s_iflnk, body_darwin_s_iflnk);
extern "C" fn body_darwin_s_ifreg(f: &mut abi::Frame) { f.ret1(0o100000); }
crate::swift_entry!(obuntu_darwin_s_ifreg, body_darwin_s_ifreg);
extern "C" fn body_darwin_tiocgwinsz(f: &mut abi::Frame) { f.ret1(0x4008_7468); }
crate::swift_entry!(obuntu_darwin_tiocgwinsz, body_darwin_tiocgwinsz);
extern "C" fn body_darwin_ioctl(f: &mut abi::Frame) {
    let fd = f.arg(0) as i32;
    let req = f.arg(1);
    let ptr = f.arg(2) as *mut std::ffi::c_void;
    let linux_req: u64 = if req == 0x4008_7468 { 0x5413 } else { req }; // TIOCGWINSZ Darwin -> Linux
    extern "C" { fn ioctl(fd: i32, request: u64, ...) -> i32; }
    let rc = unsafe { ioctl(fd, linux_req, ptr) };
    f.ret1(rc as i64 as u64);
}
crate::swift_entry!(obuntu_darwin_ioctl, body_darwin_ioctl);

// ---- UTType extensions ----
extern "C" fn body_ut_eq(f: &mut abi::Frame) {
    let a = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) } else { 0 };
    let b = if f.arg(1) >= 0x1000 { rd64(f.arg(1)) } else { 0 };
    let eq = if a == b {
        1
    } else if a != 0 && b != 0 {
        (unsafe { objc::msg_send(a, "isEqual:", &[b]) } != 0) as u64
    } else {
        0
    };
    f.ret1(eq);
}
crate::swift_entry!(obuntu_ut_eq, body_ut_eq);

extern "C" fn body_ut_is_dynamic(f: &mut abi::Frame) {
    let o = if f.self_ >= 0x1000 { rd64(f.self_) } else { 0 };
    let dyn_ = if o != 0 { (unsafe { objc::msg_send(o, "isDynamic", &[]) } != 0) as u64 } else { 0 };
    f.ret1(dyn_);
}
crate::swift_entry!(obuntu_ut_is_dynamic, body_ut_is_dynamic);

// ---- CoreGraphics / QuartzCore / Accelerate Swift Overlays ----
extern "C" fn body_cgctx_clip_using(f: &mut abi::Frame) {
    let ctx = f.self_;
    let rule = f.arg(0); // 0 = winding, 1 = evenOdd
    let sym = if rule == 1 { "_CGContextEOClip" } else { "_CGContextClip" };
    if let Some(a) = crate::frameworks::coregraphics::resolve(sym) {
        let func: unsafe extern "C" fn(u64) = unsafe { std::mem::transmute(a) };
        unsafe { func(ctx) };
    }
}
crate::swift_entry!(obuntu_cgctx_clip_using, body_cgctx_clip_using);

extern "C" fn body_cgctx_stroke_segments(f: &mut abi::Frame) {
    let ctx = f.self_;
    let arr = f.arg(0);
    if arr >= 0x1000 {
        let count = rd64(arr + 16) as usize;
        let ptr = arr + 32;
        if count > 0 {
            if let Some(a) = crate::frameworks::coregraphics::resolve("_CGContextStrokeLineSegments") {
                let func: unsafe extern "C" fn(u64, u64, usize) = unsafe { std::mem::transmute(a) };
                unsafe { func(ctx, ptr, count) };
            }
        }
    }
}
crate::swift_entry!(obuntu_cgctx_stroke_segments, body_cgctx_stroke_segments);

extern "C" fn body_cgpath_add_path(f: &mut abi::Frame) {
    let dst = f.self_;
    let src = f.arg(0);
    if dst != 0 && src != 0 {
        if let Some(a) = crate::frameworks::coregraphics::resolve("_CGPathAddPath") {
            let func: unsafe extern "C" fn(u64, u64, u64) = unsafe { std::mem::transmute(a) };
            unsafe { func(dst, 0, src) };
        }
    }
}
crate::swift_entry!(obuntu_cgpath_add_path, body_cgpath_add_path);

extern "C" fn body_cgpath_add_quad(f: &mut abi::Frame) {
    let dst = f.self_;
    let x = f64::from_bits(f.xmm[0]);
    let y = f64::from_bits(f.xmm[1]);
    let cx = f64::from_bits(f.xmm[2]);
    let cy = f64::from_bits(f.xmm[3]);
    if dst != 0 {
        if let Some(a) = crate::frameworks::coregraphics::resolve("_CGPathAddQuadCurveToPoint") {
            let func: unsafe extern "C" fn(u64, u64, f64, f64, f64, f64) = unsafe { std::mem::transmute(a) };
            unsafe { func(dst, 0, cx, cy, x, y) };
        }
    }
}
crate::swift_entry!(obuntu_cgpath_add_quad, body_cgpath_add_quad);

extern "C" fn body_cgpath_add_ellipse(f: &mut abi::Frame) {
    let dst = f.self_;
    #[repr(C)]
    struct Rect { x: f64, y: f64, w: f64, h: f64 }
    let r = Rect { x: f64::from_bits(f.xmm[0]), y: f64::from_bits(f.xmm[1]), w: f64::from_bits(f.xmm[2]), h: f64::from_bits(f.xmm[3]) };
    if dst != 0 {
        if let Some(a) = crate::frameworks::coregraphics::resolve("_CGPathAddEllipseInRect") {
            let func: unsafe extern "C" fn(u64, u64, Rect) = unsafe { std::mem::transmute(a) };
            unsafe { func(dst, 0, r) };
        }
    }
}
crate::swift_entry!(obuntu_cgpath_add_ellipse, body_cgpath_add_ellipse);

extern "C" fn body_cgpath_add_arc(f: &mut abi::Frame) {
    let dst = f.self_;
    let cx = f64::from_bits(f.xmm[0]);
    let cy = f64::from_bits(f.xmm[1]);
    let r = f64::from_bits(f.xmm[2]);
    let s = f64::from_bits(f.xmm[3]);
    let e = f64::from_bits(f.xmm[4]);
    let cw = (f.arg(0) & 1) as u8;
    if dst != 0 {
        if let Some(a) = crate::frameworks::coregraphics::resolve("_CGPathAddArc") {
            let func: unsafe extern "C" fn(u64, u64, f64, f64, f64, f64, f64, u8) = unsafe { std::mem::transmute(a) };
            unsafe { func(dst, 0, cx, cy, r, s, e, cw) };
        }
    }
}
crate::swift_entry!(obuntu_cgpath_add_arc, body_cgpath_add_arc);

extern "C" fn body_cgpath_add_arc_tan(f: &mut abi::Frame) {
    let dst = f.self_;
    let x1 = f64::from_bits(f.xmm[0]);
    let y1 = f64::from_bits(f.xmm[1]);
    let x2 = f64::from_bits(f.xmm[2]);
    let y2 = f64::from_bits(f.xmm[3]);
    let r = f64::from_bits(f.xmm[4]);
    if dst != 0 {
        if let Some(a) = crate::frameworks::coregraphics::resolve("_CGPathAddArcToPoint") {
            let func: unsafe extern "C" fn(u64, u64, f64, f64, f64, f64, f64) = unsafe { std::mem::transmute(a) };
            unsafe { func(dst, 0, x1, y1, x2, y2, r) };
        }
    }
}
crate::swift_entry!(obuntu_cgpath_add_arc_tan, body_cgpath_add_arc_tan);

extern "C" fn body_cgpath_contains(f: &mut abi::Frame) {
    let path = f.self_;
    #[repr(C)]
    struct Pt { x: f64, y: f64 }
    let pt = Pt { x: f64::from_bits(f.xmm[0]), y: f64::from_bits(f.xmm[1]) };
    let eo = (f.arg(0) == 1) as u8;
    let mut hit = 0u64;
    if path != 0 {
        if let Some(a) = crate::frameworks::coregraphics::resolve("_CGPathContainsPoint") {
            let func: unsafe extern "C" fn(u64, u64, Pt, u8) -> u8 = unsafe { std::mem::transmute(a) };
            hit = unsafe { func(path, 0, pt, eo) } as u64;
        }
    }
    f.ret1(hit);
}
crate::swift_entry!(obuntu_cgpath_contains, body_cgpath_contains);

extern "C" fn body_cgpath_copy_ret(f: &mut abi::Frame) {
    let path = f.self_;
    let out = if path != 0 {
        if let Some(a) = crate::frameworks::coregraphics::resolve("_CGPathCreateCopy") {
            let func: unsafe extern "C" fn(u64) -> u64 = unsafe { std::mem::transmute(a) };
            unsafe { func(path) }
        } else {
            path
        }
    } else {
        0
    };
    f.ret1(out);
}
crate::swift_entry!(obuntu_cgpath_copy_ret, body_cgpath_copy_ret);

extern "C" fn body_cgfillrule_init(f: &mut abi::Frame) {
    let raw = f.arg(0);
    if raw <= 1 { f.ret2(raw, 0); } else { f.ret2(0, 1); }
}
crate::swift_entry!(obuntu_cgfillrule_init, body_cgfillrule_init);

extern "C" fn body_cgfillrule_raw(f: &mut abi::Frame) { f.ret1(f.arg(0) & 1); }
crate::swift_entry!(obuntu_cgfillrule_raw, body_cgfillrule_raw);

extern "C" fn body_cgaffine_eq(f: &mut abi::Frame) {
    let a = f.arg(0);
    let b = f.arg(1);
    let eq = if a >= 0x1000 && b >= 0x1000 {
        unsafe { std::slice::from_raw_parts(a as *const f64, 6) == std::slice::from_raw_parts(b as *const f64, 6) }
    } else {
        a == b
    };
    f.ret1(eq as u64);
}
crate::swift_entry!(obuntu_cgaffine_eq, body_cgaffine_eq);

extern "C" fn body_cgrect_debug_desc(f: &mut abi::Frame) {
    let s = format!(
        "({}, {}, {}, {})",
        f64::from_bits(f.xmm[0]),
        f64::from_bits(f.xmm[1]),
        f64::from_bits(f.xmm[2]),
        f64::from_bits(f.xmm[3])
    );
    let (w0, w1) = stdlib::rust_to_string(&s);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_cgrect_debug_desc, body_cgrect_debug_desc);

extern "C" fn body_cgrect_bridge_nsvalue(f: &mut abi::Frame) {
    let bytes: [f64; 4] = [
        f64::from_bits(f.xmm[0]),
        f64::from_bits(f.xmm[1]),
        f64::from_bits(f.xmm[2]),
        f64::from_bits(f.xmm[3]),
    ];
    let cls = objc::class_by_name("NSValue");
    let v = unsafe { objc::msg_send(cls, "valueWithBytes:objCType:", &[bytes.as_ptr() as u64, c"{CGRect={CGPoint=dd}{CGSize=dd}}".as_ptr() as u64]) };
    f.ret1(v);
}
crate::swift_entry!(obuntu_cgrect_bridge_nsvalue, body_cgrect_bridge_nsvalue);

extern "C" fn body_catransform3d_bridge_nsvalue(f: &mut abi::Frame) {
    let ptr = if f.self_ >= 0x1000 { f.self_ } else { f.arg(0) };
    let cls = objc::class_by_name("NSValue");
    let v = if ptr >= 0x1000 {
        unsafe { objc::msg_send(cls, "valueWithBytes:objCType:", &[ptr, c"{CATransform3D=dddddddddddddddd}".as_ptr() as u64]) }
    } else {
        0
    };
    f.ret1(v);
}
crate::swift_entry!(obuntu_catransform3d_bridge_nsvalue, body_catransform3d_bridge_nsvalue);

extern "C" fn body_cgfloat_exactly_nsnum(f: &mut abi::Frame) {
    let num = f.arg(0);
    if num == 0 {
        f.ret1(1); // Optional<CGFloat>.none
        return;
    }
    let sel = objc::selector("doubleValue");
    let cls = objc::object_get_class(num);
    let imp = objc::lookup_imp_and_types(cls, sel).0;
    let d: f64 = if imp != 0 {
        let func: unsafe extern "C" fn(u64, u64) -> f64 = unsafe { std::mem::transmute(imp as usize) };
        unsafe { func(num, sel) }
    } else {
        0.0
    };
    f.fret[0] = d.to_bits();
    f.ret1(0); // some
}
crate::swift_entry!(obuntu_cgfloat_exactly_nsnum, body_cgfloat_exactly_nsnum);

extern "C" fn body_vimage_free(f: &mut abi::Frame) {
    if f.self_ >= 0x1000 {
        let data = rd64(f.self_);
        if data >= 0x1000 {
            extern "C" { fn free(p: *mut std::ffi::c_void); }
            unsafe { free(data as *mut std::ffi::c_void); }
            wr64(f.self_, 0);
        }
    }
}
crate::swift_entry!(obuntu_vimage_free, body_vimage_free);

extern "C" fn body_vimage_opt_no_alloc(f: &mut abi::Frame) { f.ret1(512); } // kvImageNoAllocate = 512
crate::swift_entry!(obuntu_vimage_opt_no_alloc, body_vimage_opt_no_alloc);

extern "C" fn body_vimage_err_init(f: &mut abi::Frame) { f.ret1(f.arg(0)); }
crate::swift_entry!(obuntu_vimage_err_init, body_vimage_err_init);

extern "C" fn body_vimage_cgfmt_init(f: &mut abi::Frame) {
    if f.indirect >= 0x1000 {
        wr32(f.indirect, f.arg(0) as u32);      // bitsPerComponent
        wr32(f.indirect + 4, f.arg(1) as u32);  // bitsPerPixel
        wr64(f.indirect + 8, f.arg(2));         // colorSpace
        wr32(f.indirect + 16, f.arg(3) as u32); // bitmapInfo
        wr32(f.indirect + 20, 0);               // version
        wr64(f.indirect + 24, 0);               // decode
        wr32(f.indirect + 32, f.arg(4) as u32); // renderingIntent
    }
    f.ret1(0); // non-nil
}
crate::swift_entry!(obuntu_vimage_cgfmt_init, body_vimage_cgfmt_init);

// ================================================================ Symbols / WidgetKit / CoreTransferable

extern "C" fn body_zero_ret(f: &mut abi::Frame) {
    f.ret2(0, 0);
}
crate::swift_entry!(obuntu_plat_zero_ret, body_zero_ret);

extern "C" fn body_pass_self(f: &mut abi::Frame) {
    if f.indirect >= 0x1000 && f.self_ >= 0x1000 {
        wr64(f.indirect, rd64(f.self_));
    }
    f.ret1(f.self_);
}
crate::swift_entry!(obuntu_plat_pass_self, body_pass_self);

extern "C" fn body_wk_center_shared(f: &mut abi::Frame) {
    static SHARED: OnceLock<u64> = OnceLock::new();
    let obj = *SHARED.get_or_init(|| swiftui_ext::alloc_immortal_box(0));
    f.ret1(obj);
}
crate::swift_entry!(obuntu_wk_center_shared, body_wk_center_shared);

extern "C" fn body_wk_reload_noop(_f: &mut abi::Frame) {}
crate::swift_entry!(obuntu_wk_reload_noop, body_wk_reload_noop);

extern "C" fn body_symbols_speed(f: &mut abi::Frame) {
    let spd = f.xmm[0];
    if f.indirect >= 0x1000 {
        wr64(f.indirect, spd);
    }
    f.ret1(spd);
}
crate::swift_entry!(obuntu_symbols_speed, body_symbols_speed);

// ================================================================ AppIntents (66 symbols)

fn intent_param_values() -> &'static Mutex<HashMap<u64, Vec<u8>>> {
    static M: OnceLock<Mutex<HashMap<u64, Vec<u8>>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn intent_interp_store() -> &'static Mutex<HashMap<u64, String>> {
    static M: OnceLock<Mutex<HashMap<u64, String>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

extern "C" fn body_ai_interp_init(f: &mut abi::Frame) {
    let h = swiftui_ext::alloc_immortal_box(0);
    intent_interp_store().lock().unwrap().insert(h, String::new());
    if f.indirect >= 0x1000 {
        wr64(f.indirect, h);
    }
    f.ret1(h);
}
crate::swift_entry!(obuntu_ai_interp_init, body_ai_interp_init);

extern "C" fn body_ai_interp_append_lit(f: &mut abi::Frame) {
    let s = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let h = if f.self_ >= 0x1000 { rd64(f.self_) } else { 0 };
    if let Some(buf) = intent_interp_store().lock().unwrap().get_mut(&h) {
        buf.push_str(&s);
    }
}
crate::swift_entry!(obuntu_ai_interp_append_lit, body_ai_interp_append_lit);

extern "C" fn body_ai_interp_append_tok(f: &mut abi::Frame) {
    let h = if f.self_ >= 0x1000 { rd64(f.self_) } else { 0 };
    if let Some(buf) = intent_interp_store().lock().unwrap().get_mut(&h) {
        buf.push_str("(.applicationName)");
    }
}
crate::swift_entry!(obuntu_ai_interp_append_tok, body_ai_interp_append_tok);

extern "C" fn body_ai_from_interp(f: &mut abi::Frame) {
    let h = f.arg(0);
    let text = intent_interp_store().lock().unwrap().get(&h).cloned().unwrap_or_default();
    let out_h = swiftui_ext::alloc_immortal_box(0);
    intent_interp_store().lock().unwrap().insert(out_h, text);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, out_h);
    }
    f.ret1(out_h);
}
crate::swift_entry!(obuntu_ai_from_interp, body_ai_from_interp);

extern "C" fn body_ai_from_str(f: &mut abi::Frame) {
    let s = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let out_h = swiftui_ext::alloc_immortal_box(0);
    intent_interp_store().lock().unwrap().insert(out_h, s);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, out_h);
    }
    f.ret1(out_h);
}
crate::swift_entry!(obuntu_ai_from_str, body_ai_from_str);

extern "C" fn body_ai_bool_true(f: &mut abi::Frame) {
    f.ret1(1);
}
crate::swift_entry!(obuntu_ai_bool_true, body_ai_bool_true);

extern "C" fn body_ai_bool_false(f: &mut abi::Frame) {
    f.ret1(0);
}
crate::swift_entry!(obuntu_ai_bool_false, body_ai_bool_false);

extern "C" fn body_ai_persistent_id(f: &mut abi::Frame) {
    let name = if f.self_ >= 0x1000 {
        super::generic::type_name(f.self_, true)
    } else {
        "AppIntent".into()
    };
    let (w0, w1) = stdlib::rust_to_string(&name);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_ai_persistent_id, body_ai_persistent_id);

extern "C" fn body_ai_builder_block(f: &mut abi::Frame) {
    // Variadic Array<T> is already passed in arg(0)
    f.ret1(f.arg(0));
}
crate::swift_entry!(obuntu_ai_builder_block, body_ai_builder_block);

extern "C" fn body_ai_builder_expr(f: &mut abi::Frame) {
    if f.indirect >= 0x1000 && f.arg(0) >= 0x1000 {
        wr64(f.indirect, rd64(f.arg(0)));
    }
    f.ret1(f.arg(0));
}
crate::swift_entry!(obuntu_ai_builder_expr, body_ai_builder_expr);

extern "C" fn body_ai_param_init(f: &mut abi::Frame) {
    let obj = swiftui_ext::alloc_immortal_box(0);
    intent_param_values().lock().unwrap().insert(obj, vec![0u8; 64]);
    f.ret1(obj);
}
crate::swift_entry!(obuntu_ai_param_init, body_ai_param_init);

extern "C" fn body_ai_param_get(f: &mut abi::Frame) {
    let obj = f.self_;
    let out = f.indirect;
    let map = intent_param_values().lock().unwrap();
    if let Some(buf) = map.get(&obj) {
        if out >= 0x1000 {
            let n = buf.len().min(64);
            unsafe { std::ptr::copy_nonoverlapping(buf.as_ptr(), out as *mut u8, n) };
        }
        let w0 = if buf.len() >= 8 { u64::from_le_bytes(buf[0..8].try_into().unwrap()) } else { 0 };
        let w1 = if buf.len() >= 16 { u64::from_le_bytes(buf[8..16].try_into().unwrap()) } else { 0 };
        f.ret2(w0, w1);
    } else {
        if out >= 0x1000 {
            wr64(out, 0);
        }
        f.ret2(0, 0);
    }
}
crate::swift_entry!(obuntu_ai_param_get, body_ai_param_get);

extern "C" fn body_ai_param_set(f: &mut abi::Frame) {
    let obj = f.self_;
    let src = f.arg(0);
    let mut map = intent_param_values().lock().unwrap();
    let entry = map.entry(obj).or_insert_with(|| vec![0u8; 64]);
    if src >= 0x1000 {
        unsafe { std::ptr::copy_nonoverlapping(src as *const u8, entry.as_mut_ptr(), 64) };
    } else {
        entry[0..8].copy_from_slice(&src.to_le_bytes());
    }
}
crate::swift_entry!(obuntu_ai_param_set, body_ai_param_set);

extern "C" fn body_ai_param_modify_resume(_buf: u64, _yielded: u64) {}

extern "C" fn body_ai_param_modify(f: &mut abi::Frame) {
    let obj = f.self_;
    let mut map = intent_param_values().lock().unwrap();
    let entry = map.entry(obj).or_insert_with(|| vec![0u8; 64]);
    let ptr = entry.as_mut_ptr() as u64;
    f.ret2(body_ai_param_modify_resume as *const () as u64, ptr);
}
crate::swift_entry!(obuntu_ai_param_modify, body_ai_param_modify);

extern "C" fn body_ai_param_projected(f: &mut abi::Frame) {
    if f.self_ >= 0x1000 {
        heap::swift_retain(f.self_);
    }
    f.ret1(f.self_);
}
crate::swift_entry!(obuntu_ai_param_projected, body_ai_param_projected);

extern "C" fn body_ai_async_empty(f: &mut abi::Frame) {
    let empty = stdlib::empty_array_storage();
    resume_async_zero(f, empty, 0, 0);
}
crate::swift_entry!(obuntu_ai_async_empty, body_ai_async_empty);

extern "C" fn body_ai_async_nil(f: &mut abi::Frame) {
    resume_async_zero(f, 0, 1, 0);
}
crate::swift_entry!(obuntu_ai_async_nil, body_ai_async_nil);

fn ai_async_empty_tu() -> u64 {
    static TU: OnceLock<u64> = OnceLock::new();
    *TU.get_or_init(|| make_async_tu(crate::entry_addr!(obuntu_ai_async_empty)))
}

fn ai_async_nil_tu() -> u64 {
    static TU: OnceLock<u64> = OnceLock::new();
    *TU.get_or_init(|| make_async_tu(crate::entry_addr!(obuntu_ai_async_nil)))
}

extern "C" fn body_ai_attr_set(f: &mut abi::Frame) {
    let cls = objc::class_by_name("CSSearchableItemAttributeSet");
    let obj = if cls != 0 {
        unsafe { objc::msg_send(objc::msg_send(cls, "alloc", &[]), "init", &[]) }
    } else {
        swiftui_ext::alloc_immortal_box(0)
    };
    f.ret1(obj);
}
crate::swift_entry!(obuntu_ai_attr_set, body_ai_attr_set);

// ================================================================ FoundationModels (18 symbols)

fn fm_gen_id() -> &'static AtomicU64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    &NEXT
}

extern "C" fn body_fm_gen_id_init(f: &mut abi::Frame) {
    let id = fm_gen_id().fetch_add(1, Ordering::Relaxed);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, id);
    }
    f.ret1(id);
}
crate::swift_entry!(obuntu_fm_gen_id_init, body_fm_gen_id_init);

extern "C" fn body_fm_model_default(f: &mut abi::Frame) {
    static MODEL: OnceLock<u64> = OnceLock::new();
    let obj = *MODEL.get_or_init(|| swiftui_ext::alloc_immortal_box(1));
    f.ret1(obj);
}
crate::swift_entry!(obuntu_fm_model_default, body_fm_model_default);

extern "C" fn body_fm_availability(f: &mut abi::Frame) {
    // SystemLanguageModel.Availability: tag 1 = .unavailable(.deviceNotEligible)
    if f.indirect >= 0x1000 {
        wr64(f.indirect, 0);
        wr64(f.indirect + 8, 1);
    }
    f.ret2(0, 1);
}
crate::swift_entry!(obuntu_fm_availability, body_fm_availability);

extern "C" fn body_fm_avail_eq(f: &mut abi::Frame) {
    f.ret1((f.arg(0) == f.arg(1)) as u64);
}
crate::swift_entry!(obuntu_fm_avail_eq, body_fm_avail_eq);

extern "C" fn body_fm_session_init(f: &mut abi::Frame) {
    let obj = swiftui_ext::alloc_immortal_box(0);
    f.ret1(obj);
}
crate::swift_entry!(obuntu_fm_session_init, body_fm_session_init);

extern "C" fn body_fm_respond(f: &mut abi::Frame) {
    let cls = objc::class_by_name("NSError");
    let err = if cls != 0 {
        let dom = bridge::str_new("FoundationModels", false) as u64;
        let e = unsafe { objc::msg_send(cls, "errorWithDomain:code:userInfo:", &[dom, (-1i64) as u64, 0]) };
        super::interop::objc_release(dom);
        e
    } else {
        0
    };
    resume_async_zero(f, 0, 0, err);
}
crate::swift_entry!(obuntu_fm_respond, body_fm_respond);

fn fm_respond_tu() -> u64 {
    static TU: OnceLock<u64> = OnceLock::new();
    *TU.get_or_init(|| make_async_tu(crate::entry_addr!(obuntu_fm_respond)))
}

// ================================================================ PhotosUI (17 symbols)

struct PhpConfig {
    selection_limit: i64,
    selection_mode: u64,
    filter: u64,
    preselected: u64,
    repr_mode: u64,
    disabled_caps: u64,
    edges: u64,
    library: u64,
}

fn php_configs() -> &'static Mutex<HashMap<u64, PhpConfig>> {
    static M: OnceLock<Mutex<HashMap<u64, PhpConfig>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn ensure_php_cfg(slot: u64) -> u64 {
    if slot >= 0x1000 {
        let h = rd64(slot);
        if php_configs().lock().unwrap().contains_key(&h) {
            return h;
        }
    }
    let h = swiftui_ext::alloc_immortal_box(0);
    php_configs().lock().unwrap().insert(
        h,
        PhpConfig {
            selection_limit: 1,
            selection_mode: 0,
            filter: 0,
            preselected: 0,
            repr_mode: 0,
            disabled_caps: 0,
            edges: 0,
            library: 0,
        },
    );
    if slot >= 0x1000 {
        wr64(slot, h);
    }
    h
}

extern "C" fn body_php_cfg_init(f: &mut abi::Frame) {
    let lib = f.arg(0);
    let h = swiftui_ext::alloc_immortal_box(0);
    php_configs().lock().unwrap().insert(
        h,
        PhpConfig {
            selection_limit: 1,
            selection_mode: 0,
            filter: 0,
            preselected: 0,
            repr_mode: 0,
            disabled_caps: 0,
            edges: 0,
            library: lib,
        },
    );
    if f.indirect >= 0x1000 {
        wr64(f.indirect, h);
    }
    f.ret1(h);
}
crate::swift_entry!(obuntu_php_cfg_init, body_php_cfg_init);

extern "C" fn body_php_cfg_set<const FIELD: u8>(f: &mut abi::Frame) {
    let h = ensure_php_cfg(f.self_);
    if let Some(c) = php_configs().lock().unwrap().get_mut(&h) {
        match FIELD {
            0 => c.selection_limit = f.arg(0) as i64,
            1 => c.selection_mode = f.arg(0),
            2 => c.filter = f.arg(0),
            3 => c.preselected = f.arg(0),
            4 => c.repr_mode = f.arg(0),
            5 => c.disabled_caps = f.arg(0),
            6 => c.edges = f.arg(0),
            _ => {}
        }
    }
}
crate::swift_entry!(obuntu_php_set_limit, body_php_cfg_set::<0>);
crate::swift_entry!(obuntu_php_set_sel, body_php_cfg_set::<1>);
crate::swift_entry!(obuntu_php_set_filter, body_php_cfg_set::<2>);
crate::swift_entry!(obuntu_php_set_presel, body_php_cfg_set::<3>);
crate::swift_entry!(obuntu_php_set_repr, body_php_cfg_set::<4>);
crate::swift_entry!(obuntu_php_set_caps, body_php_cfg_set::<5>);
crate::swift_entry!(obuntu_php_set_edges, body_php_cfg_set::<6>);

extern "C" fn body_php_get_sel(f: &mut abi::Frame) {
    let h = ensure_php_cfg(f.self_);
    let v = php_configs().lock().unwrap().get(&h).map(|c| c.selection_mode).unwrap_or(0);
    f.ret1(v);
}
crate::swift_entry!(obuntu_php_get_sel, body_php_get_sel);

extern "C" fn body_php_filter_const<const KIND: u64>(f: &mut abi::Frame) {
    let h = swiftui_ext::alloc_immortal_box(KIND);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, h);
    }
    f.ret1(h);
}
crate::swift_entry!(obuntu_php_filter_images, body_php_filter_const::<1>);
crate::swift_entry!(obuntu_php_filter_videos, body_php_filter_const::<2>);
crate::swift_entry!(obuntu_php_filter_any, body_php_filter_const::<3>);

extern "C" fn body_php_item_provider(f: &mut abi::Frame) {
    let cls = objc::class_by_name("NSItemProvider");
    let obj = if cls != 0 {
        unsafe { objc::msg_send(objc::msg_send(cls, "alloc", &[]), "init", &[]) }
    } else {
        0
    };
    f.ret1(obj);
}
crate::swift_entry!(obuntu_php_item_provider, body_php_item_provider);

extern "C" fn body_php_load_transferable(f: &mut abi::Frame) {
    let cls = objc::class_by_name("NSProgress");
    let prog = if cls != 0 {
        unsafe { objc::msg_send(objc::msg_send(cls, "alloc", &[]), "init", &[]) }
    } else {
        0
    };
    f.ret1(prog);
}
crate::swift_entry!(obuntu_php_load_transferable, body_php_load_transferable);

// ================================================================ AppKit Diffable Data Sources (25 symbols)

#[derive(Clone, Default)]
struct DiffableSnapshot {
    sections: Vec<Vec<u8>>,
    items_by_section: Vec<Vec<Vec<u8>>>,
    sec_size: usize,
    item_size: usize,
}

fn diff_snaps() -> &'static Mutex<HashMap<u64, DiffableSnapshot>> {
    static M: OnceLock<Mutex<HashMap<u64, DiffableSnapshot>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

struct DiffableDataSource {
    view: u64,
    provider_fn: u64,
    provider_ctx: u64,
    snapshot: u64,
}

fn diff_sources() -> &'static Mutex<HashMap<u64, DiffableDataSource>> {
    static M: OnceLock<Mutex<HashMap<u64, DiffableDataSource>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn read_array_bytes(arr: u64, elem_sz: usize) -> Vec<Vec<u8>> {
    if arr < 0x1000 || elem_sz == 0 {
        return Vec::new();
    }
    let cnt = stdlib::array_count_of(arr);
    if cnt == 0 || cnt > 100_000 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(cnt);
    for i in 0..cnt {
        let mut buf = vec![0u8; elem_sz];
        unsafe { std::ptr::copy_nonoverlapping((arr + 32 + (i * elem_sz) as u64) as *const u8, buf.as_mut_ptr(), elem_sz) };
        out.push(buf);
    }
    out
}

fn build_array_from_bytes(items: &[Vec<u8>], elem_md: u64, elem_sz: usize) -> u64 {
    if items.is_empty() || elem_sz == 0 {
        return stdlib::empty_array_storage();
    }
    let md = if elem_md >= 0x1000 { elem_md } else { stdlib::md_int() };
    let arr_md = stdlib::array_storage_metadata_for(md);
    let total = 32 + items.len() * elem_sz;
    let obj = heap::swift_allocObject(arr_md, total, 7);
    wr64(obj + 16, items.len() as u64);
    wr64(obj + 24, (items.len() as u64) << 1);
    for (i, b) in items.iter().enumerate() {
        let n = b.len().min(elem_sz);
        unsafe { std::ptr::copy_nonoverlapping(b.as_ptr(), (obj + 32 + (i * elem_sz) as u64) as *mut u8, n) };
    }
    obj
}

fn snap_handle_from_self(self_: u64) -> u64 {
    if self_ >= 0x1000 {
        let v = rd64(self_);
        if diff_snaps().lock().unwrap().contains_key(&v) {
            return v;
        }
        if diff_snaps().lock().unwrap().contains_key(&self_) {
            return self_;
        }
    }
    let h = swiftui_ext::alloc_immortal_box(0);
    diff_snaps().lock().unwrap().insert(h, DiffableSnapshot { sec_size: 8, item_size: 8, ..Default::default() });
    if self_ >= 0x1000 {
        wr64(self_, h);
    }
    h
}

extern "C" fn body_diff_snap_init(f: &mut abi::Frame) {
    let sec_md = f.arg(0);
    let item_md = f.arg(1);
    let sec_sz = if sec_md >= 0x1000 { metadata::stride_of(sec_md).max(8) } else { 8 };
    let item_sz = if item_md >= 0x1000 { metadata::stride_of(item_md).max(8) } else { 8 };
    let h = swiftui_ext::alloc_immortal_box(0);
    diff_snaps().lock().unwrap().insert(
        h,
        DiffableSnapshot { sections: Vec::new(), items_by_section: Vec::new(), sec_size: sec_sz, item_size: item_sz },
    );
    if f.indirect >= 0x1000 {
        wr64(f.indirect, h);
    }
    f.ret1(h);
}
crate::swift_entry!(obuntu_diff_snap_init, body_diff_snap_init);

extern "C" fn body_diff_snap_append_sections(f: &mut abi::Frame) {
    let h = snap_handle_from_self(f.self_);
    let arr = f.arg(0);
    let mut map = diff_snaps().lock().unwrap();
    if let Some(s) = map.get_mut(&h) {
        let secs = read_array_bytes(arr, s.sec_size);
        for sec in secs {
            s.sections.push(sec);
            s.items_by_section.push(Vec::new());
        }
    }
}
crate::swift_entry!(obuntu_diff_snap_append_sections, body_diff_snap_append_sections);

extern "C" fn body_diff_snap_append_items(f: &mut abi::Frame) {
    let h = snap_handle_from_self(f.self_);
    let arr = f.arg(0);
    let mut map = diff_snaps().lock().unwrap();
    if let Some(s) = map.get_mut(&h) {
        if s.items_by_section.is_empty() {
            s.sections.push(vec![0u8; s.sec_size]);
            s.items_by_section.push(Vec::new());
        }
        let items = read_array_bytes(arr, s.item_size);
        if let Some(last) = s.items_by_section.last_mut() {
            last.extend(items);
        }
    }
}
crate::swift_entry!(obuntu_diff_snap_append_items, body_diff_snap_append_items);

extern "C" fn body_diff_snap_delete_items(f: &mut abi::Frame) {
    let h = snap_handle_from_self(f.self_);
    let arr = f.arg(0);
    let mut map = diff_snaps().lock().unwrap();
    if let Some(s) = map.get_mut(&h) {
        let del = read_array_bytes(arr, s.item_size);
        for sec in &mut s.items_by_section {
            sec.retain(|it| !del.contains(it));
        }
    }
}
crate::swift_entry!(obuntu_diff_snap_delete_items, body_diff_snap_delete_items);

extern "C" fn body_diff_snap_delete_sections(f: &mut abi::Frame) {
    let h = snap_handle_from_self(f.self_);
    let arr = f.arg(0);
    let mut map = diff_snaps().lock().unwrap();
    if let Some(s) = map.get_mut(&h) {
        let del = read_array_bytes(arr, s.sec_size);
        let mut i = 0;
        while i < s.sections.len() {
            if del.contains(&s.sections[i]) {
                s.sections.remove(i);
                if i < s.items_by_section.len() {
                    s.items_by_section.remove(i);
                }
            } else {
                i += 1;
            }
        }
    }
}
crate::swift_entry!(obuntu_diff_snap_delete_sections, body_diff_snap_delete_sections);

extern "C" fn body_diff_snap_delete_all(f: &mut abi::Frame) {
    let h = snap_handle_from_self(f.self_);
    if let Some(s) = diff_snaps().lock().unwrap().get_mut(&h) {
        s.sections.clear();
        s.items_by_section.clear();
    }
}
crate::swift_entry!(obuntu_diff_snap_delete_all, body_diff_snap_delete_all);

extern "C" fn body_diff_snap_num_items(f: &mut abi::Frame) {
    let h = snap_handle_from_self(f.self_);
    let cnt: usize = diff_snaps()
        .lock()
        .unwrap()
        .get(&h)
        .map(|s| s.items_by_section.iter().map(|v| v.len()).sum())
        .unwrap_or(0);
    f.ret1(cnt as u64);
}
crate::swift_entry!(obuntu_diff_snap_num_items, body_diff_snap_num_items);

extern "C" fn body_diff_snap_all_items(f: &mut abi::Frame) {
    let h = snap_handle_from_self(f.self_);
    let item_md = f.arg(1);
    let map = diff_snaps().lock().unwrap();
    if let Some(s) = map.get(&h) {
        let all: Vec<Vec<u8>> = s.items_by_section.iter().flat_map(|v| v.iter().cloned()).collect();
        f.ret1(build_array_from_bytes(&all, item_md, s.item_size));
    } else {
        f.ret1(stdlib::empty_array_storage());
    }
}
crate::swift_entry!(obuntu_diff_snap_all_items, body_diff_snap_all_items);

extern "C" fn body_diff_snap_all_sections(f: &mut abi::Frame) {
    let h = snap_handle_from_self(f.self_);
    let sec_md = f.arg(0);
    let map = diff_snaps().lock().unwrap();
    if let Some(s) = map.get(&h) {
        f.ret1(build_array_from_bytes(&s.sections, sec_md, s.sec_size));
    } else {
        f.ret1(stdlib::empty_array_storage());
    }
}
crate::swift_entry!(obuntu_diff_snap_all_sections, body_diff_snap_all_sections);

extern "C" fn body_diff_ds_init(f: &mut abi::Frame) {
    let view = f.arg(0);
    let pfn = f.arg(1);
    let pctx = f.arg(2);
    let snap = swiftui_ext::alloc_immortal_box(0);
    diff_snaps().lock().unwrap().insert(snap, DiffableSnapshot { sec_size: 8, item_size: 8, ..Default::default() });
    let obj = if f.self_ >= 0x1000 && f.self_ < 0x0000_8000_0000_0000 {
        f.self_
    } else {
        swiftui_ext::alloc_immortal_box(0)
    };
    diff_sources().lock().unwrap().insert(obj, DiffableDataSource { view, provider_fn: pfn, provider_ctx: pctx, snapshot: snap });
    f.ret1(obj);
}
crate::swift_entry!(obuntu_diff_ds_init, body_diff_ds_init);

extern "C" fn body_diff_ds_apply(f: &mut abi::Frame) {
    let ds = f.self_;
    let snap_in = f.arg(0);
    let snap_h = if snap_in >= 0x1000 && !diff_snaps().lock().unwrap().contains_key(&snap_in) {
        rd64(snap_in)
    } else {
        snap_in
    };
    let view = {
        let mut map = diff_sources().lock().unwrap();
        if let Some(st) = map.get_mut(&ds) {
            if snap_h != 0 {
                st.snapshot = snap_h;
            }
            st.view
        } else {
            0
        }
    };
    if view != 0 {
        unsafe { objc::msg_send(view, "reloadData", &[]) };
    }
    let comp_fn = f.arg(2);
    let comp_ctx = f.arg(3);
    if comp_fn >= 0x1000 {
        let mut sc = abi::SwiftCall { func: comp_fn, self_: comp_ctx, ..Default::default() };
        abi::invoke(&mut sc);
    }
}
crate::swift_entry!(obuntu_diff_ds_apply, body_diff_ds_apply);

extern "C" fn body_diff_ds_snapshot(f: &mut abi::Frame) {
    let ds = f.self_;
    let snap = diff_sources().lock().unwrap().get(&ds).map(|s| s.snapshot).unwrap_or(0);
    let snap = if snap != 0 {
        snap
    } else {
        let h = swiftui_ext::alloc_immortal_box(0);
        diff_snaps().lock().unwrap().insert(h, DiffableSnapshot { sec_size: 8, item_size: 8, ..Default::default() });
        h
    };
    if f.indirect >= 0x1000 {
        wr64(f.indirect, snap);
    }
    f.ret1(snap);
}
crate::swift_entry!(obuntu_diff_ds_snapshot, body_diff_ds_snapshot);

extern "C" fn body_diff_ds_item_for_row(f: &mut abi::Frame) {
    let ds = f.self_;
    let row = f.arg(0) as usize;
    let snap = diff_sources().lock().unwrap().get(&ds).map(|s| s.snapshot).unwrap_or(0);
    let map = diff_snaps().lock().unwrap();
    if let Some(s) = map.get(&snap) {
        let mut idx = 0usize;
        for sec in &s.items_by_section {
            if row < idx + sec.len() {
                let b = &sec[row - idx];
                if f.indirect >= 0x1000 {
                    unsafe { std::ptr::copy_nonoverlapping(b.as_ptr(), f.indirect as *mut u8, b.len()) };
                    // Optional tag = 0 (Some)
                    unsafe { *(f.indirect.wrapping_add(b.len() as u64) as *mut u8) = 0 };
                }
                let w0 = if b.len() >= 8 { u64::from_le_bytes(b[0..8].try_into().unwrap()) } else { 0 };
                f.ret2(w0, 0);
                return;
            }
            idx += sec.len();
        }
    }
    f.ret2(0, 1);
}
crate::swift_entry!(obuntu_diff_ds_item_for_row, body_diff_ds_item_for_row);

extern "C" fn body_diff_ds_row_for_item(f: &mut abi::Frame) {
    f.ret2(0, 1); // nil Optional<Int>
}
crate::swift_entry!(obuntu_diff_ds_row_for_item, body_diff_ds_row_for_item);

// ================================================================ Charts (55 symbols)

extern "C" fn body_charts_conformance(f: &mut abi::Frame) {
    f.ret1(swiftui::proto_view());
}
crate::swift_entry!(obuntu_charts_conformance, body_charts_conformance);

extern "C" fn body_charts_chart_init(f: &mut abi::Frame) {
    let node = swiftui::store_ui_node(swiftui::UiNode::VStack {
        spacing: 4.0,
        alignment: 1,
        children: vec![swiftui::UiNode::Text { content: "Chart".into(), font_size: 12.0, color_rgba: None }],
    });
    if f.indirect >= 0x1000 {
        wr64(f.indirect, node);
    }
    f.ret1(node);
}
crate::swift_entry!(obuntu_charts_chart_init, body_charts_chart_init);

extern "C" fn body_charts_mark_init(f: &mut abi::Frame) {
    let h = swiftui_ext::alloc_immortal_box(0);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, h);
    }
    f.ret1(h);
}
crate::swift_entry!(obuntu_charts_mark_init, body_charts_mark_init);

extern "C" fn body_charts_plot_size(f: &mut abi::Frame) {
    f.xmm[0] = 320.0f64.to_bits();
    f.xmm[1] = 200.0f64.to_bits();
    f.ret2(320.0f64.to_bits(), 200.0f64.to_bits());
}
crate::swift_entry!(obuntu_charts_plot_size, body_charts_plot_size);

extern "C" fn body_charts_angle_at(f: &mut abi::Frame) {
    let x = f64::from_bits(f.xmm[0]);
    let y = f64::from_bits(f.xmm[1]);
    let rad = y.atan2(x);
    f.xmm[0] = rad.to_bits();
    f.ret1(rad.to_bits());
}
crate::swift_entry!(obuntu_charts_angle_at, body_charts_angle_at);

// ================================================================ _MapKit_SwiftUI / _AVKit_SwiftUI / CoreGraphics literal

extern "C" fn body_cg_color_literal(f: &mut abi::Frame) {
    let r = f32::from_bits(f.xmm[0] as u32) as f64;
    let g = f32::from_bits(f.xmm[1] as u32) as f64;
    let b = f32::from_bits(f.xmm[2] as u32) as f64;
    let a = f32::from_bits(f.xmm[3] as u32) as f64;
    let cg = unsafe { coregraphics::cg::color::CGColorCreateGenericRGB(r, g, b, a) } as u64;
    f.ret1(cg);
}
crate::swift_entry!(obuntu_cg_color_literal, body_cg_color_literal);

extern "C" fn body_avkit_video_player(f: &mut abi::Frame) {
    let node = swiftui::store_ui_node(swiftui::UiNode::ColorFill(0.05, 0.05, 0.07, 1.0));
    if f.indirect >= 0x1000 {
        wr64(f.indirect, node);
    }
    f.ret1(node);
}
crate::swift_entry!(obuntu_avkit_video_player, body_avkit_video_player);

extern "C" fn body_mapkit_view(f: &mut abi::Frame) {
    let node = swiftui::store_ui_node(swiftui::UiNode::ColorFill(0.12, 0.16, 0.22, 1.0));
    if f.indirect >= 0x1000 {
        wr64(f.indirect, node);
    }
    f.ret1(node);
}
crate::swift_entry!(obuntu_mapkit_view, body_mapkit_view);

extern "C" fn body_mapkit_region_get(f: &mut abi::Frame) {
    // MKCoordinateRegion { center: (0,0), span: (0.05, 0.05) }
    if f.indirect >= 0x1000 {
        wr64(f.indirect, 0.0f64.to_bits());
        wr64(f.indirect + 8, 0.0f64.to_bits());
        wr64(f.indirect + 16, 0.05f64.to_bits());
        wr64(f.indirect + 24, 0.05f64.to_bits());
        wr64(f.indirect + 32, 0); // Some for Optional
    }
    f.xmm[0] = 0.0f64.to_bits();
    f.xmm[1] = 0.0f64.to_bits();
    f.xmm[2] = 0.05f64.to_bits();
    f.xmm[3] = 0.05f64.to_bits();
    f.ret1(0);
}
crate::swift_entry!(obuntu_mapkit_region_get, body_mapkit_region_get);

// ================================================================ Resolver

pub fn resolve(name: &str) -> Option<u64> {
    let hit = match name {
        // ---- UniformTypeIdentifiers (41) ----
        "_$s22UniformTypeIdentifiers10UTTagClassV17filenameExtensionACvgZ" => crate::entry_addr!(obuntu_ut_tag_ext),
        "_$s22UniformTypeIdentifiers6UTTypeV04mimeB012conformingToACSgSS_ACtcfC" => crate::entry_addr!(obuntu_ut_init_mime),
        "_$s22UniformTypeIdentifiers6UTTypeV17filenameExtension12conformingToACSgSS_ACtcfC" => crate::entry_addr!(obuntu_ut_init_ext),
        "_$s22UniformTypeIdentifiers6UTTypeVyACSgSScfC" => crate::entry_addr!(obuntu_ut_init_id),
        "_$s22UniformTypeIdentifiers6UTTypeV10identifierSSvg" => crate::entry_addr!(obuntu_ut_identifier),
        "_$s22UniformTypeIdentifiers6UTTypeV17preferredMIMETypeSSSgvg" => crate::entry_addr!(obuntu_ut_pref_mime),
        "_$s22UniformTypeIdentifiers6UTTypeV26preferredFilenameExtensionSSSgvg" => crate::entry_addr!(obuntu_ut_pref_ext),
        "_$s22UniformTypeIdentifiers6UTTypeV20localizedDescriptionSSSgvg" => crate::entry_addr!(obuntu_ut_loc_desc),
        "_$s22UniformTypeIdentifiers6UTTypeV8conforms2toSbAC_tF" => crate::entry_addr!(obuntu_ut_conforms),
        "_$s22UniformTypeIdentifiers6UTTypeV9isSubtype2ofSbAC_tF" => crate::entry_addr!(obuntu_ut_is_subtype),
        "_$s22UniformTypeIdentifiers6UTTypeV5types3tag0F5Class12conformingToSayACGSS_AA05UTTagG0VACSgtFZ" => crate::entry_addr!(obuntu_ut_types_for_tag),
        "_$s22UniformTypeIdentifiers6UTTypeV19_bridgeToObjectiveCSoABCyF" => crate::entry_addr!(obuntu_ut_bridge_objc),
        "_$s22UniformTypeIdentifiers6UTTypeV4itemACvgZ" => crate::entry_addr!(obuntu_ut_item),
        "_$s22UniformTypeIdentifiers6UTTypeV7contentACvgZ" => crate::entry_addr!(obuntu_ut_content),
        "_$s22UniformTypeIdentifiers6UTTypeV16compositeContentACvgZ" => crate::entry_addr!(obuntu_ut_composite_content),
        "_$s22UniformTypeIdentifiers6UTTypeV4dataACvgZ" => crate::entry_addr!(obuntu_ut_data),
        "_$s22UniformTypeIdentifiers6UTTypeV6folderACvgZ" => crate::entry_addr!(obuntu_ut_folder),
        "_$s22UniformTypeIdentifiers6UTTypeV17applicationBundleACvgZ" => crate::entry_addr!(obuntu_ut_app_bundle),
        "_$s22UniformTypeIdentifiers6UTTypeV7fileURLACvgZ" => crate::entry_addr!(obuntu_ut_file_url),
        "_$s22UniformTypeIdentifiers6UTTypeV7archiveACvgZ" => crate::entry_addr!(obuntu_ut_archive),
        "_$s22UniformTypeIdentifiers6UTTypeV4textACvgZ" => crate::entry_addr!(obuntu_ut_text),
        "_$s22UniformTypeIdentifiers6UTTypeV10sourceCodeACvgZ" => crate::entry_addr!(obuntu_ut_source_code),
        "_$s22UniformTypeIdentifiers6UTTypeV13delimitedTextACvgZ" => crate::entry_addr!(obuntu_ut_delimited_text),
        "_$s22UniformTypeIdentifiers6UTTypeV18commaSeparatedTextACvgZ" => crate::entry_addr!(obuntu_ut_csv),
        "_$s22UniformTypeIdentifiers6UTTypeV4jsonACvgZ" => crate::entry_addr!(obuntu_ut_json),
        "_$s22UniformTypeIdentifiers6UTTypeV12propertyListACvgZ" => crate::entry_addr!(obuntu_ut_plist),
        "_$s22UniformTypeIdentifiers6UTTypeV15xmlPropertyListACvgZ" => crate::entry_addr!(obuntu_ut_xml_plist),
        "_$s22UniformTypeIdentifiers6UTTypeV18binaryPropertyListACvgZ" => crate::entry_addr!(obuntu_ut_bin_plist),
        "_$s22UniformTypeIdentifiers6UTTypeV11spreadsheetACvgZ" => crate::entry_addr!(obuntu_ut_spreadsheet),
        "_$s22UniformTypeIdentifiers6UTTypeV12presentationACvgZ" => crate::entry_addr!(obuntu_ut_presentation),
        "_$s22UniformTypeIdentifiers6UTTypeV3pdfACvgZ" => crate::entry_addr!(obuntu_ut_pdf),
        "_$s22UniformTypeIdentifiers6UTTypeV5imageACvgZ" => crate::entry_addr!(obuntu_ut_image),
        "_$s22UniformTypeIdentifiers6UTTypeV3pngACvgZ" => crate::entry_addr!(obuntu_ut_png),
        "_$s22UniformTypeIdentifiers6UTTypeV4jpegACvgZ" => crate::entry_addr!(obuntu_ut_jpeg),
        "_$s22UniformTypeIdentifiers6UTTypeV3gifACvgZ" => crate::entry_addr!(obuntu_ut_gif),
        "_$s22UniformTypeIdentifiers6UTTypeV4heicACvgZ" => crate::entry_addr!(obuntu_ut_heic),
        "_$s22UniformTypeIdentifiers6UTTypeV4webPACvgZ" => crate::entry_addr!(obuntu_ut_webp),
        "_$s22UniformTypeIdentifiers6UTTypeV3svgACvgZ" => crate::entry_addr!(obuntu_ut_svg),
        "_$s22UniformTypeIdentifiers6UTTypeV18audiovisualContentACvgZ" => crate::entry_addr!(obuntu_ut_av_content),
        "_$s22UniformTypeIdentifiers6UTTypeV5movieACvgZ" => crate::entry_addr!(obuntu_ut_movie),
        "_$s22UniformTypeIdentifiers6UTTypeV5audioACvgZ" => crate::entry_addr!(obuntu_ut_audio),
        "_$s22UniformTypeIdentifiers6UTTypeV2eeoiySbAC_ACtFZ" => crate::entry_addr!(obuntu_ut_eq),
        "_$s22UniformTypeIdentifiers6UTTypeV9isDynamicSbvg" => crate::entry_addr!(obuntu_ut_is_dynamic),

        // ---- Darwin ----
        "_$s6Darwin5errnos5Int32Vvg" => crate::entry_addr!(obuntu_darwin_errno),
        "_$s6Darwin4openys5Int32VSPys4Int8VG_ADtF" => crate::entry_addr!(obuntu_darwin_open),
        "_$s6Darwin5fcntlys5Int32VAD_A2DtF" => crate::entry_addr!(obuntu_darwin_fcntl),
        "_$s6Darwin6stderrSpySo7__sFILEVGvg" => crate::entry_addr!(obuntu_darwin_stderr),
        "_$s6Darwin7SIG_IGNyys5Int32VXCvg" => crate::entry_addr!(obuntu_darwin_sig_ign),
        "_$s6Darwin14POSIXErrorCodeO8rawValueACSgs5Int32V_tcfC" => crate::entry_addr!(obuntu_darwin_posix_init_raw),
        "_$s6Darwin14POSIXErrorCodeO8rawValues5Int32Vvg" => crate::entry_addr!(obuntu_darwin_posix_raw),
        "_$s6Darwin6S_IFMTs6UInt16Vvg" => crate::entry_addr!(obuntu_darwin_s_ifmt),
        "_$s6Darwin7S_IFDIRs6UInt16Vvg" => crate::entry_addr!(obuntu_darwin_s_ifdir),
        "_$s6Darwin7S_IFLNKs6UInt16Vvg" => crate::entry_addr!(obuntu_darwin_s_iflnk),
        "_$s6Darwin7S_IFREGs6UInt16Vvg" => crate::entry_addr!(obuntu_darwin_s_ifreg),
        "_$s6Darwin10TIOCGWINSZSuvg" => crate::entry_addr!(obuntu_darwin_tiocgwinsz),
        "_$s6Darwin5ioctlys5Int32VAD_SuSvtF" => crate::entry_addr!(obuntu_darwin_ioctl),

        // ---- CoreGraphics / QuartzCore / Accelerate (vImage) ----
        "_$sSo12CGContextRefa12CoreGraphicsE4clip5usingyAC14CGPathFillRuleO_tF" => crate::entry_addr!(obuntu_cgctx_clip_using),
        "_$sSo12CGContextRefa12CoreGraphicsE18strokeLineSegments7betweenySaySo7CGPointVG_tF" => crate::entry_addr!(obuntu_cgctx_stroke_segments),
        "_$sSo16CGMutablePathRefa12CoreGraphicsE03addB0_9transformySo06CGPathC0a_So17CGAffineTransformVtF" => crate::entry_addr!(obuntu_cgpath_add_path),
        "_$sSo16CGMutablePathRefa12CoreGraphicsE12addQuadCurve2to7control9transformySo7CGPointV_AISo17CGAffineTransformVtF" => crate::entry_addr!(obuntu_cgpath_add_quad),
        "_$sSo16CGMutablePathRefa12CoreGraphicsE10addEllipse2in9transformySo6CGRectV_So17CGAffineTransformVtF" => crate::entry_addr!(obuntu_cgpath_add_ellipse),
        "_$sSo16CGMutablePathRefa12CoreGraphicsE6addArc6center6radius10startAngle03endK09clockwise9transformySo7CGPointV_AC7CGFloatVA2NSbSo17CGAffineTransformVtF" => crate::entry_addr!(obuntu_cgpath_add_arc),
        "_$sSo16CGMutablePathRefa12CoreGraphicsE6addArc11tangent1End08tangent2I06radius9transformySo7CGPointV_AjC7CGFloatVSo17CGAffineTransformVtF" => crate::entry_addr!(obuntu_cgpath_add_arc_tan),
        "_$sSo9CGPathRefa12CoreGraphicsE8contains_5using9transformSbSo7CGPointV_AC0A8FillRuleOSo17CGAffineTransformVtF" => crate::entry_addr!(obuntu_cgpath_contains),
        "_$sSo9CGPathRefa12CoreGraphicsE10intersects_5usingSbAB_AC0A8FillRuleOtF" => crate::entry_addr!(obuntu_plat_zero_ret),
        "_$sSo9CGPathRefa12CoreGraphicsE12intersection_5usingA2B_AC0A8FillRuleOtF"
        | "_$sSo9CGPathRefa12CoreGraphicsE4copy16dashingWithPhase7lengths9transformAbC7CGFloatV_SayAIGSo17CGAffineTransformVtF"
        | "_$sSo9CGPathRefa12CoreGraphicsE4copy17strokingWithWidth7lineCap0I4Join10miterLimit9transformAbC7CGFloatV_So06CGLineJ0VSo0pK0VAKSo17CGAffineTransformVtF" => {
            crate::entry_addr!(obuntu_cgpath_copy_ret)
        }
        "_$s12CoreGraphics14CGPathFillRuleO8rawValueACSgSi_tcfC" => crate::entry_addr!(obuntu_cgfillrule_init),
        "_$s12CoreGraphics14CGPathFillRuleO8rawValueSivg" => crate::entry_addr!(obuntu_cgfillrule_raw),
        "_$sSo17CGAffineTransformV12CoreGraphicsE2eeoiySbAB_ABtFZ" => crate::entry_addr!(obuntu_cgaffine_eq),
        "_$sSo6CGRectV12CoreGraphicsE16debugDescriptionSSvg" => crate::entry_addr!(obuntu_cgrect_debug_desc),
        "_$sSo6CGRectV10FoundationE19_bridgeToObjectiveCSo7NSValueCyF" => crate::entry_addr!(obuntu_cgrect_bridge_nsvalue),
        "_$sSo6CGRectV6AppKitE5frame9withWidth5usingy12CoreGraphics7CGFloatV_So22NSCompositingOperationVtF" => crate::entry_addr!(obuntu_plat_zero_ret),
        "_$sSo13CATransform3DV10QuartzCoreE19_bridgeToObjectiveCSo7NSValueCyF" => crate::entry_addr!(obuntu_catransform3d_bridge_nsvalue),
        "_$s12CoreGraphics7CGFloatV10FoundationE7exactlyACSgSo8NSNumberCh_tcfC" => crate::entry_addr!(obuntu_cgfloat_exactly_nsnum),
        "_$s10Accelerate6vImageO7OptionsV7noFlagsAEvgZ" => crate::entry_addr!(obuntu_plat_zero_ret),
        "_$s10Accelerate6vImageO7OptionsV10noAllocateAEvgZ" => crate::entry_addr!(obuntu_vimage_opt_no_alloc),
        "_$s10Accelerate6vImageO5ErrorO01vbC0AESi_tcfC" => crate::entry_addr!(obuntu_vimage_err_init),
        "_$sSo20vImage_CGImageFormatV10AccelerateE16bitsPerComponent0eF5Pixel10colorSpace10bitmapInfo15renderingIntentABSgSi_SiSo07CGColorJ3RefaSo08CGBitmapL0VSo0o9RenderingN0VtcfC" => {
            crate::entry_addr!(obuntu_vimage_cgfmt_init)
        }
        "_$sSo13vImage_BufferV10AccelerateE4freeyyF" => crate::entry_addr!(obuntu_vimage_free),
        "_$sSo13vImage_BufferV10AccelerateE02cgA06format5flagsABSo10CGImageRefa_So01va1_G6FormatVAC01vA0O7OptionsVtKcfC"
        | "_$sSo13vImage_BufferV10AccelerateE13createCGImage6format5flagsSo0E3RefaSo01va1_E6FormatV_AC01vA0O7OptionsVtKF" => {
            crate::entry_addr!(obuntu_plat_zero_ret)
        }

        // ---- Network (7) ----
        "_$s7Network12NWParametersC3tcpACvgZ" => crate::entry_addr!(obuntu_nw_params_tcp),
        "_$s7Network12NWConnectionC14ContentContextC14defaultMessageAEvgZ" => crate::entry_addr!(obuntu_nw_content_ctx_default),
        "_$s7Network12NWConnectionC2to5usingAcA10NWEndpointO_AA12NWParametersCtcfc" => crate::entry_addr!(obuntu_nw_conn_init),
        "_$s7Network12NWConnectionC18stateUpdateHandleryAC5StateOcSgvs" => crate::entry_addr!(obuntu_nw_conn_set_state_handler),
        "_$s7Network12NWConnectionC5start5queueySo012OS_dispatch_D0C_tF" => crate::entry_addr!(obuntu_nw_conn_start),
        "_$s7Network12NWConnectionC4send7content0D7Context10isComplete10completiony10Foundation4DataVSg_AC07ContentE0CSbAC14SendCompletionOtF" => crate::entry_addr!(obuntu_nw_conn_send),
        "_$s7Network12NWConnectionC7receive23minimumIncompleteLength07maximumF010completionySi_Siy10Foundation4DataVSg_AC14ContentContextCSgSbAA7NWErrorOSgtctF" => crate::entry_addr!(obuntu_nw_conn_receive),

        // ---- Combine / Observation / Concurrency (6) ----
        "_$s11Observation04withA8Tracking_8onChangexxyXE_yyYbcyXKtlF" => crate::entry_addr!(obuntu_obs_with_tracking),
        "_$s7Combine10PublishersO9MergeManyVyAEy_xGxd_tcfC" => crate::entry_addr!(obuntu_combine_merge_many),
        "_$sScG8IteratorV4next9isolationxSgScA_pSgYi_tYaF" => {
            return concurrency::resolve("_$sScG4next9isolationxSgScA_pSgYi_tYaF");
        }
        "_$sScG8IteratorV4next9isolationxSgScA_pSgYi_tYaFTu" => {
            return concurrency::resolve("_$sScG4next9isolationxSgScA_pSgYi_tYaFTu");
        }
        "_$sScT16escalatePriority2toyScP_tF" => crate::entry_addr!(obuntu_task_escalate_priority),
        "_$sSci10Foundations5UInt8V7ElementRtzrlE5linesAA17AsyncLineSequenceVyxGvg" => crate::entry_addr!(obuntu_async_seq_lines),

        // ---- AVFoundation (6) ----
        "_$s12AVFoundation15AVAsyncPropertyC6StatusO11descriptionSSvg"
        | "_$s12AVFoundation18AVAnyAsyncPropertyC11descriptionSSvgTj" => crate::entry_addr!(obuntu_av_prop_desc),
        "_$s12AVFoundation22AVPartialAsyncPropertyC15backDeployedKeySSvg" => crate::entry_addr!(obuntu_av_prop_key),
        "_$s12AVFoundation22AVPartialAsyncPropertyCAASo12AVAssetTrackCRbzlE11naturalSizeAA07AVAsyncD0CyxSo6CGSizeVGvgZ" => crate::entry_addr!(obuntu_av_prop_natural_size),
        "_$s12AVFoundation22AVPartialAsyncPropertyCAASo12AVAssetTrackCRbzlE18preferredTransformAA07AVAsyncD0CyxSo08CGAffineH0VGvgZ" => crate::entry_addr!(obuntu_av_prop_pref_xform),
        "_$s12AVFoundation22AVPartialAsyncPropertyCAASo7AVAssetCRbzlE8durationAA07AVAsyncD0CyxSo6CMTimeaGvgZ" => crate::entry_addr!(obuntu_av_prop_duration),

        // ---- Symbols (4) ----
        "_$s7Symbols19ReplaceSymbolEffectVACycfC"
        | "_$s7Symbols21AutomaticSymbolEffectVACycfC"
        | "_$s7Symbols19SymbolEffectOptionsV7defaultACvgZ" => crate::entry_addr!(obuntu_plat_zero_ret),
        "_$s7Symbols19SymbolEffectOptionsV5speedyACSdFZ" => crate::entry_addr!(obuntu_symbols_speed),

        // ---- WidgetKit (4) ----
        "_$s9WidgetKit0A6CenterC6sharedACvgZ" => crate::entry_addr!(obuntu_wk_center_shared),
        "_$s9WidgetKit0A6CenterC15reloadTimelines6ofKindySS_tFTj" => crate::entry_addr!(obuntu_wk_reload_noop),
        "_$s9WidgetKit07ControlA6ButtonV6action5labelACyxAA0caD18DefaultActionLabelVq0_Gq0__xyctcAGRs_10AppIntents0J6IntentR0_rlufC"
        | "_$s9WidgetKit26StaticControlConfigurationV4kind7contentACyxGSS_xyctcfC" => crate::entry_addr!(obuntu_charts_mark_init),

        // ---- CoreTransferable (9) ----
        "_$s16CoreTransferable18DataRepresentationV19exportedContentType9exportingACyxG07UniformG11Identifiers6UTTypeV_10Foundation0C0VxYaYbKctcfC"
        | "_$s16CoreTransferable18FileRepresentationV19exportedContentType24shouldAllowToOpenInPlace9exportingACyxG07UniformG11Identifiers6UTTypeV_SbAA015SentTransferredC0VxYaYbKctcfC"
        | "_$s16CoreTransferable19ProxyRepresentationV9exportingACyxq_Gq_xYbKc_tcfC"
        | "_$s16CoreTransferable19SentTransferredFileV_022allowAccessingOriginalE0AC10Foundation3URLV_SbtcfC"
        | "_$s16CoreTransferable27TupleTransferRepresentationVyACyxq_Gq_cfC"
        | "_$s16CoreTransferable32TransferRepresentationVisibilityV3allACvgZ" => crate::entry_addr!(obuntu_charts_mark_init),
        "_$s16CoreTransferable22TransferRepresentationPAAE10visibilityyQrAA0cD10VisibilityVF"
        | "_$s16CoreTransferable22TransferRepresentationPAAE17suggestedFileNameyQrSSSg4ItemQzYbcF"
        | "_$s16CoreTransferable22TransferRepresentationPAAE18exportingConditionyAA012_ConditionalcD0VyxGSb4ItemQzYbcF" => crate::entry_addr!(obuntu_plat_pass_self),

        // ---- PhotosUI (17) ----
        "_$s8PhotosUI21PHPickerConfigurationVACycfC"
        | "_$s8PhotosUI21PHPickerConfigurationV12photoLibraryACSo07PHPhotoF0C_tcfC" => crate::entry_addr!(obuntu_php_cfg_init),
        "_$s8PhotosUI21PHPickerConfigurationV14selectionLimitSivs" => crate::entry_addr!(obuntu_php_set_limit),
        "_$s8PhotosUI21PHPickerConfigurationV9selectionAC9SelectionOvs" => crate::entry_addr!(obuntu_php_set_sel),
        "_$s8PhotosUI21PHPickerConfigurationV9selectionAC9SelectionOvg" => crate::entry_addr!(obuntu_php_get_sel),
        "_$s8PhotosUI21PHPickerConfigurationV6filterAA0C6FilterVSgvs" => crate::entry_addr!(obuntu_php_set_filter),
        "_$s8PhotosUI21PHPickerConfigurationV27preselectedAssetIdentifiersSaySSGvs" => crate::entry_addr!(obuntu_php_set_presel),
        "_$s8PhotosUI21PHPickerConfigurationV32preferredAssetRepresentationModeAC0fgH0Ovs" => crate::entry_addr!(obuntu_php_set_repr),
        "_$s8PhotosUI21PHPickerConfigurationV20disabledCapabilitiesSo0cF0Vvs" => crate::entry_addr!(obuntu_php_set_caps),
        "_$s8PhotosUI21PHPickerConfigurationV26edgesWithoutContentMarginsSo21NSDirectionalRectEdgeVvs" => crate::entry_addr!(obuntu_php_set_edges),
        "_$s8PhotosUI14PHPickerFilterV6imagesACvgZ" => crate::entry_addr!(obuntu_php_filter_images),
        "_$s8PhotosUI14PHPickerFilterV6videosACvgZ" => crate::entry_addr!(obuntu_php_filter_videos),
        "_$s8PhotosUI14PHPickerFilterV3any2ofACSayACG_tFZ" => crate::entry_addr!(obuntu_php_filter_any),
        "_$s8PhotosUI14PHPickerResultV12itemProviderSo06NSItemF0Cvg" => crate::entry_addr!(obuntu_php_item_provider),
        "_$s8PhotosUI14PHPickerResultV15assetIdentifierSSSgvg"
        | "_$s015_PhotosUI_SwiftB00A10PickerItemV14itemIdentifierSSSgvg" => crate::entry_addr!(obuntu_plat_zero_ret),
        "_$s015_PhotosUI_SwiftB00A10PickerItemV16loadTransferable4type17completionHandlerSo10NSProgressCxm_ys6ResultOyxSgs5Error_pGct04CoreG00G0RzlF" => crate::entry_addr!(obuntu_php_load_transferable),

        // ---- FoundationModels (18) ----
        "_$s16FoundationModels12GenerationIDVACycfC" => crate::entry_addr!(obuntu_fm_gen_id_init),
        "_$s16FoundationModels19SystemLanguageModelC7defaultACvgZ" => crate::entry_addr!(obuntu_fm_model_default),
        "_$s16FoundationModels19SystemLanguageModelC12availabilityAC12AvailabilityOvg" => crate::entry_addr!(obuntu_fm_availability),
        "_$s16FoundationModels19SystemLanguageModelC12AvailabilityO2eeoiySbAE_AEtFZ" => crate::entry_addr!(obuntu_fm_avail_eq),
        "_$s16FoundationModels20LanguageModelSessionC5model5tools12instructionsAcA06SystemcD0C_SayAA4Tool_pGAA12InstructionsVSgtcfC" => crate::entry_addr!(obuntu_fm_session_init),
        "_$s16FoundationModels20LanguageModelSessionC7respond2to10generating21includeSchemaInPrompt7optionsAC8ResponseVy_xGSS_xmSbAA17GenerationOptionsVtYaKAA9GenerableRzlF" => crate::entry_addr!(obuntu_fm_respond),
        "_$s16FoundationModels20LanguageModelSessionC7respond2to10generating21includeSchemaInPrompt7optionsAC8ResponseVy_xGSS_xmSbAA17GenerationOptionsVtYaKAA9GenerableRzlFTu" => fm_respond_tu(),
        "_$s16FoundationModels16GeneratedContentV10properties2id16uniquingKeysWithACx_AA12GenerationIDVSgq_AC_ACtKXEtKcSTRzAA013ConvertibleTocD0R_SS_AaJ_pt7ElementRtzr0_lufC"
        | "_$s16FoundationModels16GeneratedContentV2idAA12GenerationIDVSgvg"
        | "_$s16FoundationModels16GeneratedContentV5value_11forPropertyxSgAFm_SStKAA015ConvertibleFromcD0RzlF"
        | "_$s16FoundationModels16GeneratedContentV5value_11forPropertyxxm_SStKAA015ConvertibleFromcD0RzlF"
        | "_$s16FoundationModels16GenerationSchemaV4type11description10propertiesAcA9Generable_pXp_SSSgSayAC8PropertyVGtcfC"
        | "_$s16FoundationModels16GenerationSchemaV8PropertyV4name11description4type6guidesAESS_SSSgxmSayAA0C5GuideVyxGGtcAA9GenerableRzlufC"
        | "_$s16FoundationModels17GenerationOptionsV12samplingMode11temperature21maximumResponseTokensA2C08SamplingF0VSg_SdSgSiSgtcfC"
        | "_$s16FoundationModels17GenerationOptionsV8sampling11temperature21maximumResponseTokensA2C12SamplingModeVSg_SdSgSiSgtcfC"
        | "_$s16FoundationModels20LanguageModelSessionC8ResponseV7contentxvg"
        | "_$s16FoundationModels29ConvertibleToGeneratedContentPAAE20promptRepresentationAA6PromptVvg"
        | "_$s16FoundationModels29ConvertibleToGeneratedContentPAAE26instructionsRepresentationAA12InstructionsVvg" => crate::entry_addr!(obuntu_plat_zero_ret),

        // ---- AppKit Diffable Data Sources (25) ----
        "_$s6AppKit28NSDiffableDataSourceSnapshotVACyxq_GycfC" => crate::entry_addr!(obuntu_diff_snap_init),
        "_$s6AppKit28NSDiffableDataSourceSnapshotV14appendSectionsyySayxGF" => crate::entry_addr!(obuntu_diff_snap_append_sections),
        "_$s6AppKit28NSDiffableDataSourceSnapshotV11appendItems_9toSectionySayq_G_xSgtF" => crate::entry_addr!(obuntu_diff_snap_append_items),
        "_$s6AppKit28NSDiffableDataSourceSnapshotV11deleteItemsyySayq_GF" => crate::entry_addr!(obuntu_diff_snap_delete_items),
        "_$s6AppKit28NSDiffableDataSourceSnapshotV14deleteSectionsyySayxGF" => crate::entry_addr!(obuntu_diff_snap_delete_sections),
        "_$s6AppKit28NSDiffableDataSourceSnapshotV14deleteAllItemsyyF" => crate::entry_addr!(obuntu_diff_snap_delete_all),
        "_$s6AppKit28NSDiffableDataSourceSnapshotV11reloadItemsyySayq_GF" => crate::entry_addr!(obuntu_wk_reload_noop),
        "_$s6AppKit28NSDiffableDataSourceSnapshotV13numberOfItemsSivg" => crate::entry_addr!(obuntu_diff_snap_num_items),
        "_$s6AppKit28NSDiffableDataSourceSnapshotV15itemIdentifiersSayq_Gvg"
        | "_$s6AppKit28NSDiffableDataSourceSnapshotV15itemIdentifiers9inSectionSayq_Gx_tF" => crate::entry_addr!(obuntu_diff_snap_all_items),
        "_$s6AppKit28NSDiffableDataSourceSnapshotV18sectionIdentifiersSayxGvg" => crate::entry_addr!(obuntu_diff_snap_all_sections),
        "_$s6AppKit29NSTableViewDiffableDataSourceC05tableD012cellProviderACyxq_GSo0cD0C_So6NSViewCAH_So0C6ColumnCSiq_tctcfCTj"
        | "_$s6AppKit29NSTableViewDiffableDataSourceC05tableD012cellProviderACyxq_GSo0cD0C_So6NSViewCAH_So0C6ColumnCSiq_tctcfc"
        | "_$s6AppKit34NSCollectionViewDiffableDataSourceC010collectionD012itemProviderACyxq_GSo0cD0C_So0cD4ItemCSgAH_10Foundation9IndexPathVq_tctcfC"
        | "_$s6AppKit34NSCollectionViewDiffableDataSourceC010collectionD012itemProviderACyxq_GSo0cD0C_So0cD4ItemCSgAH_10Foundation9IndexPathVq_tctcfc" => crate::entry_addr!(obuntu_diff_ds_init),
        "_$s6AppKit29NSTableViewDiffableDataSourceC013sectionHeaderD8ProviderSo6NSViewCSo0cD0C_SixtcSgvsTj"
        | "_$s6AppKit29NSTableViewDiffableDataSourceC03rowD8ProviderSo0c3RowD0CSo0cD0C_Sis11AnyHashableVtcSgvsTj" => crate::entry_addr!(obuntu_wk_reload_noop),
        "_$s6AppKit29NSTableViewDiffableDataSourceC5apply_20animatingDifferences10completionyAA010NSDiffablefG8SnapshotVyxq_G_SbyycSgtFTj"
        | "_$s6AppKit34NSCollectionViewDiffableDataSourceC5apply_20animatingDifferences10completionyAA010NSDiffablefG8SnapshotVyxq_G_SbyycSgtFTj" => crate::entry_addr!(obuntu_diff_ds_apply),
        "_$s6AppKit29NSTableViewDiffableDataSourceC8snapshotAA010NSDiffablefG8SnapshotVyxq_GyFTj"
        | "_$s6AppKit34NSCollectionViewDiffableDataSourceC8snapshotAA010NSDiffablefG8SnapshotVyxq_GyFTj" => crate::entry_addr!(obuntu_diff_ds_snapshot),
        "_$s6AppKit29NSTableViewDiffableDataSourceC14itemIdentifier6forRowq_SgSi_tFTj"
        | "_$s6AppKit34NSCollectionViewDiffableDataSourceC14itemIdentifier3forq_Sg10Foundation9IndexPathV_tFTj" => crate::entry_addr!(obuntu_diff_ds_item_for_row),
        "_$s6AppKit29NSTableViewDiffableDataSourceC3row17forItemIdentifierSiSgq__tFTj"
        | "_$s6AppKit34NSCollectionViewDiffableDataSourceC9indexPath3for10Foundation05IndexI0VSgq__tFTj" => crate::entry_addr!(obuntu_diff_ds_row_for_item),

        // ---- Other (_MapKit_SwiftUI 18, _AVKit_SwiftUI 1, CoreGraphics 1) ----
        "_$s12CoreGraphics22_CGColorInitTrampolinePAAE16_colorLiteralRed5green4blue5alphaxSf_S3ftcfC" => crate::entry_addr!(obuntu_cg_color_literal),
        "_$s14_AVKit_SwiftUI11VideoPlayerVAA0bC09EmptyViewVRszrlE6playerACyAFGSo8AVPlayerCSg_tcfC" => crate::entry_addr!(obuntu_avkit_video_player),
        "_$s15_MapKit_SwiftUI0A0V8position6bounds16interactionModes9selection5scope7contentACyAA0A11ContentViewVyqd__qd_0_GG0cD07BindingVyAA0A14CameraPositionVG_AA0aO6BoundsVSgAA0a11InteractionH0VAPyqd__SgGAN9NamespaceV2IDVSgqd_0_yXEtcALRszSHRd__AA0aL0Rd_0_r0_lufC"
        | "_$s15_MapKit_SwiftUI10AnnotationV_10coordinate6anchor7contentACy0cD04TextVq_Gqd___So22CLLocationCoordinate2DVAG9UnitPointVq_yXEtcAIRszSyRd__lufC"
        | "_$s15_MapKit_SwiftUI14UserAnnotationV6anchor7contentACyxG0cD09UnitPointV_xyctcfC" => crate::entry_addr!(obuntu_mapkit_view),
        "_$s15_MapKit_SwiftUI0A14CameraPositionV6regionSo18MKCoordinateRegionaSgvg"
        | "_$s15_MapKit_SwiftUI0A19CameraUpdateContextV6regionSo18MKCoordinateRegionavg" => crate::entry_addr!(obuntu_mapkit_region_get),
        "_$s15_MapKit_SwiftUI0A14CameraPositionV16positionedByUserSbvg"
        | "_$s15_MapKit_SwiftUI0A14CameraPositionV19followsUserLocationSbvg" => crate::entry_addr!(obuntu_ai_bool_false),
        "_$s15_MapKit_SwiftUI0A7ContentPAAE3tagyQrqd__SHRd__lF" => crate::entry_addr!(obuntu_plat_pass_self),
        "_$s15_MapKit_SwiftUI0A14CameraPositionV12userLocation14followsHeading8fallbackACSb_ACtFZ"
        | "_$s15_MapKit_SwiftUI0A14CameraPositionV6regionyACSo18MKCoordinateRegionaFZ"
        | "_$s15_MapKit_SwiftUI0A14CameraPositionV9automaticACvgZ"
        | "_$s15_MapKit_SwiftUI0A16InteractionModesV3panACvgZ"
        | "_$s15_MapKit_SwiftUI0A16InteractionModesV6rotateACvgZ"
        | "_$s15_MapKit_SwiftUI0A21CameraUpdateFrequencyV10continuousACvgZ"
        | "_$s15_MapKit_SwiftUI0A5StyleV16StandardEmphasisV9automaticAEvgZ"
        | "_$s15_MapKit_SwiftUI0A5StyleV8standard9elevation8emphasis16pointsOfInterest12showsTrafficA2C9ElevationV_AC16StandardEmphasisVAA05PointjK10CategoriesVSbtFZ"
        | "_$s15_MapKit_SwiftUI0A5StyleV9ElevationV9automaticAEvgZ"
        | "_$s15_MapKit_SwiftUI25PointOfInterestCategoriesV12excludingAllACvgZ" => crate::entry_addr!(obuntu_charts_mark_init),

        // ---- AppIntents (66) ----
        "_$s10AppIntents0A14ShortcutPhraseV19StringInterpolationV15literalCapacity18interpolationCountAEyx_GSi_SitcfC"
        | "_$s10AppIntents22ParameterSummaryStringV0E13InterpolationV15literalCapacity18interpolationCountAEyx_GSi_SitcfC" => crate::entry_addr!(obuntu_ai_interp_init),
        "_$s10AppIntents0A14ShortcutPhraseV19StringInterpolationV13appendLiteralyySSF"
        | "_$s10AppIntents22ParameterSummaryStringV0E13InterpolationV13appendLiteralyySSF" => crate::entry_addr!(obuntu_ai_interp_append_lit),
        "_$s10AppIntents0A14ShortcutPhraseV19StringInterpolationV06appendF0yyAA0acD5TokenOF"
        | "_$s10AppIntents0A14ShortcutPhraseV19StringInterpolationV06appendF0yyqd_0_AA12_IntentValueRd__s8SendableRd__s7KeyPathCyxAA0H9ParameterCyqd__GGRbd_0_r0_lF"
        | "_$s10AppIntents22ParameterSummaryStringV0E13InterpolationV06appendF0yyqd_0_AA12_IntentValueRd__s8SendableRd__s7KeyPathCyxAA0hC0Cyqd__GGRbd_0_r0_lF" => crate::entry_addr!(obuntu_ai_interp_append_tok),
        "_$s10AppIntents0A14ShortcutPhraseV19stringInterpolationACyxGAC06StringF0Vyx_G_tcfC"
        | "_$s10AppIntents22ParameterSummaryStringV19stringInterpolationACyxGAC0eG0Vyx_G_tcfC"
        | "_$s10AppIntents12IntentDialogV19stringInterpolationACSS10FoundationE17LocalizationValueV06StringF0V_tcfC" => crate::entry_addr!(obuntu_ai_from_interp),
        "_$s10AppIntents12IntentDialogV13stringLiteralACSS_tcfC"
        | "_$s10AppIntents21DisplayRepresentationV13stringLiteralACSS_tcfC"
        | "_$s10AppIntents22ParameterSummaryStringV13stringLiteralACyxGSS_tcfC"
        | "_$s10AppIntents25TypeDisplayRepresentationV13stringLiteralACSS_tcfC" => crate::entry_addr!(obuntu_ai_from_str),
        "_$s10AppIntents0A16ShortcutsBuilderO10buildBlockySayAA0A8ShortcutVGAFd_tFZ"
        | "_$s10AppIntents22IntentParameterSummaryV0D15KeyPathsBuilderO10buildBlockySays07PartialF4PathCyxGGAId_tFZ" => crate::entry_addr!(obuntu_ai_builder_block),
        "_$s10AppIntents0A16ShortcutsBuilderO15buildExpressionyAA0A8ShortcutVAFFZ"
        | "_$s10AppIntents22IntentParameterSummaryV0D15KeyPathsBuilderO15buildExpressionys07PartialF4PathCyxGs0fL0CyxAA0cD0Cyqd__GGAA01_C5ValueRd__s8SendableRd__lFZ" => crate::entry_addr!(obuntu_ai_builder_expr),
        "_$s10AppIntents0A6IntentPAAE14isDiscoverableSbvgZ"
        | "_$s10AppIntents10OpenIntentPAAE04openA7WhenRunSbvgZ" => crate::entry_addr!(obuntu_ai_bool_true),
        "_$s10AppIntents0A6IntentPAAE04openA7WhenRunSbvgZ"
        | "_$s10AppIntents13IndexedEntityPAAE15hideInSpotlightSbvg" => crate::entry_addr!(obuntu_ai_bool_false),
        "_$s10AppIntents0A6IntentPAAE20persistentIdentifierSSvgZ"
        | "_$s10AppIntents24PersistentlyIdentifiablePAAE20persistentIdentifierSSvgZ" => crate::entry_addr!(obuntu_ai_persistent_id),
        "_$s10AppIntents13IndexedEntityPAAE19defaultAttributeSetSo016CSSearchableItemfG0Cvg" => crate::entry_addr!(obuntu_ai_attr_set),
        "_$s10AppIntents14EntityPropertyC12wrappedValuexvg"
        | "_$s10AppIntents15IntentParameterC12wrappedValuexvg" => crate::entry_addr!(obuntu_ai_param_get),
        "_$s10AppIntents14EntityPropertyC12wrappedValuexvs"
        | "_$s10AppIntents15IntentParameterC12wrappedValuexvs" => crate::entry_addr!(obuntu_ai_param_set),
        "_$s10AppIntents15IntentParameterC12wrappedValuexvM" => crate::entry_addr!(obuntu_ai_param_modify),
        "_$s10AppIntents15IntentParameterC14projectedValueACyxGvg" => crate::entry_addr!(obuntu_ai_param_projected),
        "_$s10AppIntents14EntityPropertyCAASS9ValueTypeRtzrlE5titleACyxG10Foundation23LocalizedStringResourceV_tcfC"
        | "_$s10AppIntents15IntentParameterCA2A0A4Enum9ValueTypeRpzrlE5title11description7default07requestF6Dialog0k14DisambiguationL023inputConnectionBehavior15supportedValuesACyxG10Foundation23LocalizedStringResourceV_AQSg09UnwrappedG0QzSgYtAA0cL0VSgAxA05InputoP0OYtSayAFGtcfC"
        | "_$s10AppIntents15IntentParameterCA2A0A6Entity9ValueTypeRpzrlE5title11description7default07requestF6Dialog0k14DisambiguationL023inputConnectionBehaviorACyxG10Foundation23LocalizedStringResourceV_APSg09UnwrappedG0QzSgYtAA0cL0VSgAwA05InputoP0OYttcfC"
        | "_$s10AppIntents15IntentParameterCAASS9ValueTypeRtzrlE5title11description7default12inputOptions07requestE6Dialog0J18ConnectionBehaviorACyxG10Foundation23LocalizedStringResourceV_AOSg09UnwrappedF0QzSgYtSSAAE0c5InputK0VSgAA0cM0VSgAA0unO0OYttcfC"
        | "_$s10AppIntents15IntentParameterCAASb9ValueTypeRtzrlE5title11description7default11displayName07requestE6Dialog23inputConnectionBehaviorACyxG10Foundation23LocalizedStringResourceV_AOSg09UnwrappedF0QzSgYtSbAAE0c7DisplayK0VSgAA0cM0VSgAA05InputoP0OYttcfC" => crate::entry_addr!(obuntu_ai_param_init),
        "_$s10AppIntents11EntityQueryPAAE17suggestedEntities6ResultQzyYaKF"
        | "_$s10AppIntents11EntityQueryPAAE7results6ResultQzyYaKF" => crate::entry_addr!(obuntu_ai_async_empty),
        "_$s10AppIntents11EntityQueryPAAE17suggestedEntities6ResultQzyYaKFTu"
        | "_$s10AppIntents11EntityQueryPAAE7results6ResultQzyYaKFTu" => ai_async_empty_tu(),
        "_$s10AppIntents15IntentParameterC12requestValuey0F4TypeQzAA0C6DialogVSgYaKF"
        | "_$s10AppIntents22DynamicOptionsProviderPAAE13defaultResult12DefaultValueQzSgyYaF" => crate::entry_addr!(obuntu_ai_async_nil),
        "_$s10AppIntents15IntentParameterC12requestValuey0F4TypeQzAA0C6DialogVSgYaKFTu"
        | "_$s10AppIntents22DynamicOptionsProviderPAAE13defaultResult12DefaultValueQzSgyYaFTu" => ai_async_nil_tu(),
        "_$s10AppIntents0A17ShortcutsProviderPAAE17shortcutTileColorAA08ShortcutfG0OvgZ"
        | "_$s10AppIntents0A4EnumPAAE28defaultResolverSpecificationQrvgZ"
        | "_$s10AppIntents0A6EntityPAAE28defaultResolverSpecificationAA05EmptyeF0VyxGvgZ"
        | "_$s10AppIntents0A6IntentPAAE11descriptionAA0C11DescriptionVSgvgZ"
        | "_$s10AppIntents0A6IntentPAAE14supportedModesAA0cE0VvgZ"
        | "_$s10AppIntents0A6IntentPAAE16parameterSummaryQrvgZ"
        | "_$s10AppIntents0A6IntentPAAE20authenticationPolicyAA0c14AuthenticationE0OvgZ"
        | "_$s10AppIntents0A8ShortcutV6intent7phrases10shortTitle15systemImageNameACx_SayAA0aC6PhraseVyxGG10Foundation23LocalizedStringResourceVSSYttcAA0A6IntentRzlufC"
        | "_$s10AppIntents0A8ShortcutV6intent7phrases10shortTitle15systemImageNameACx_SayAA0aC6PhraseVyxGG10Foundation23LocalizedStringResourceVSgSSSgYttcAA0A6IntentRzlufC"
        | "_$s10AppIntents11IntentModesV10foregroundyA2C14ForegroundModeVFZ"
        | "_$s10AppIntents11IntentModesV14ForegroundModeV9immediateAEvgZ"
        | "_$s10AppIntents12IntentDialogVyAC10Foundation23LocalizedStringResourceVcfC"
        | "_$s10AppIntents12IntentResultPAAE6result5value6dialogAA0cD9ContainerVyqd__s5NeverOAjA0C6DialogVGqd___ALtAMRszAA01_C5ValueRd__lFZ"
        | "_$s10AppIntents12IntentResultPAAE6resultAA0cD9ContainerVys5NeverOA3HGyAIRszrlFZ"
        | "_$s10AppIntents15IntentParameterC15needsValueErroryAA0acG0VAA0C6DialogVSgF"
        | "_$s10AppIntents21DisplayRepresentationV5ImageV5named10isTemplateAESS_SbSgtcfC"
        | "_$s10AppIntents21DisplayRepresentationV5title8subtitle5imageAC10Foundation23LocalizedStringResourceV_AISgAC5ImageVSgtcfC"
        | "_$s10AppIntents22IntentParameterSummaryV_5tableACyxGAA0dE6StringVyxG_SSSgtcfC"
        | "_$s10AppIntents22IntentParameterSummaryV_5table_ACyxGAA0dE6StringVyxG_SSSgSays14PartialKeyPathCyxGGyXEtcfC"
        | "_$s10AppIntents24CaseDisplayRepresentablePAAE23localizedStringResource10Foundation09LocalizedgH0Vvg"
        | "_$s10AppIntents25TypeDisplayRepresentationV4name13numericFormatAC10Foundation23LocalizedStringResourceV_AHSgtcfC"
        | "_$s10AppIntents28InstanceDisplayRepresentablePAAE23localizedStringResource10Foundation09LocalizedgH0Vvg" => crate::entry_addr!(obuntu_charts_mark_init),

        // ---- Charts (55) ----
        "_$s6Charts11AxisContentPAAE013conformanceTobC0SVvgZ"
        | "_$s6Charts12ChartContentPAAE013conformanceTobC0SVvgZ"
        | "_$s6Charts8AxisMarkPAAE013conformanceTobC0SVvgZ" => crate::entry_addr!(obuntu_charts_conformance),
        "_$s6Charts5ChartV7contentACyxGxyXE_tcfC"
        | "_$s6Charts5ChartV_7contentACy7SwiftUI7ForEachVyqd__7Element_2IDQYd__qd_0_GGqd___qd_0_AHQyd__ctcAKRszSkRd__AA0B7ContentRd_0_s12IdentifiableAMRQr0_lufC" => crate::entry_addr!(obuntu_charts_chart_init),
        "_$s6Charts10ChartProxyV8plotSizeSo6CGSizeVvg" => crate::entry_addr!(obuntu_charts_plot_size),
        "_$s6Charts10ChartProxyV5angle2at7SwiftUI5AngleVSo7CGPointV_tF" => crate::entry_addr!(obuntu_charts_angle_at),
        "_$s6Charts10ChartProxyV5value2at2asx_q_tSgSo7CGPointV_x_q_tmtAA9PlottableRzAaJR_r0_lF"
        | "_$s6Charts10ChartProxyV5value3atX2asxSg12CoreGraphics7CGFloatV_xmtAA9PlottableRzlF"
        | "_$s6Charts10ChartProxyV5value7atAngle2asxSg7SwiftUI0F0V_xmtAA9PlottableRzlF"
        | "_$s6Charts10ChartProxyV8position3forSo7CGPointVSgx1x_q_1yt_tAA9PlottableRzAaKR_r0_lF"
        | "_$s6Charts10ChartProxyV9plotFrame7SwiftUI6AnchorVySo6CGRectVGSgvg"
        | "_$s6Charts9AxisValueV2asyxSgxmAA9PlottableRzlF" => crate::entry_addr!(obuntu_plat_zero_ret),
        "_$s6Charts12ChartContentPAAE10annotation8position9alignment7spacing18overflowResolution7contentQrAA18AnnotationPositionV_7SwiftUI9AlignmentV12CoreGraphics7CGFloatVSgAA0k8OverflowI0Vqd__yXEtAL4ViewRd__lF"
        | "_$s6Charts12ChartContentPAAE10annotation8position9alignment7spacing7contentQrAA18AnnotationPositionV_7SwiftUI9AlignmentV12CoreGraphics7CGFloatVSgqd__yXEtAK4ViewRd__lF"
        | "_$s6Charts12ChartContentPAAE10symbolSizeyQr12CoreGraphics7CGFloatVF"
        | "_$s6Charts12ChartContentPAAE15foregroundStyleyQrqd__7SwiftUI05ShapeE0Rd__lF"
        | "_$s6Charts12ChartContentPAAE19interpolationMethodyQrAA013InterpolationE0VF"
        | "_$s6Charts12ChartContentPAAE6symbolADQrqd__yXE_t7SwiftUI4ViewRd__lF"
        | "_$s6Charts12ChartContentPAAE6symbolyQrqd__AA0B11SymbolShapeRd__lF"
        | "_$s6Charts12ChartContentPAAE6zIndexyQrSdF"
        | "_$s6Charts12ChartContentPAAE8position2by4axis4spanQrAA14PlottableValueVyqd__G_7SwiftUI4AxisOSgAA13MarkDimensionVtAA0H0Rd__lF"
        | "_$s6Charts12ChartContentPAAE9lineStyleyQr7SwiftUI06StrokeE0VF"
        | "_$s6Charts8AxisMarkPAAE15foregroundStyleyQrqd__7SwiftUI05ShapeE0Rd__lF" => crate::entry_addr!(obuntu_plat_pass_self),
        "_$s6Charts10SectorMarkV5angle11innerRadius05outerF012angularInsetAcA14PlottableValueVyxG_AA0C9DimensionVAL12CoreGraphics7CGFloatVSgtcAA0J0RzlufC"
        | "_$s6Charts11ScaleDomainPA2A09AutomaticbC0VRszrlE9automatic12includesZero8reversedAESbSg_AItFZ"
        | "_$s6Charts12AxisGridLineV8centered6strokeACSbSg_7SwiftUI11StrokeStyleVSgtcfC"
        | "_$s6Charts14AxisMarkPresetV9automaticACvgZ"
        | "_$s6Charts14AxisMarkValuesV9automaticACvgZ"
        | "_$s6Charts14AxisValueLabelV8centered6anchor05multiD9Alignment19collisionResolution12offsetsMarks11orientation17horizontalSpacing08verticalO07contentACyxGSbSg_7SwiftUI9UnitPointVSgAO0H0VSgAA0bcd9CollisionJ0VAnA0bcD11OrientationV12CoreGraphics7CGFloatVSgA1_xyXEtcfC"
        | "_$s6Charts14AxisValueLabelV8centered6anchor05multiD9Alignment19collisionResolution12offsetsMarks11orientation17horizontalSpacing08verticalO0ACys5NeverOGSbSg_7SwiftUI9UnitPointVSgAP0H0VSgAA0bcd9CollisionJ0VAoA0bcD11OrientationV12CoreGraphics7CGFloatVSgA2_tcAMRszrlufC"
        | "_$s6Charts14AxisValueLabelV_8centered6anchor05multiD9Alignment19collisionResolution12offsetsMarks11orientation17horizontalSpacing08verticalO0ACy7SwiftUI4TextVGqd___SbSgAL9UnitPointVSgAL0H0VSgAA0bcd9CollisionJ0VApA0bcD11OrientationV12CoreGraphics7CGFloatVSgA2_tcANRszSyRd__lufC"
        | "_$s6Charts14PlottableValueV5valueyACyxGqd___xtSyRd__lFZ"
        | "_$s6Charts16AxisMarkPositionV7leadingACvgZ"
        | "_$s6Charts16AxisMarkPositionV9automaticACvgZ"
        | "_$s6Charts16ChartSymbolShapePA2A05BasicbcD0VRszrlE6circleAEvgZ"
        | "_$s6Charts18AnnotationPositionV7overlayACvgZ"
        | "_$s6Charts18AnnotationPositionV9automaticACvgZ"
        | "_$s6Charts25AxisValueLabelOrientationV9automaticACvgZ"
        | "_$s6Charts28AnnotationOverflowResolutionV1x1yA2C8StrategyV_AGtcfC"
        | "_$s6Charts28AnnotationOverflowResolutionV8BoundaryV5chartAEvgZ"
        | "_$s6Charts28AnnotationOverflowResolutionV8StrategyV3fit2toAeC8BoundaryV_tFZ"
        | "_$s6Charts28AnnotationOverflowResolutionV8StrategyV8disabledAEvgZ"
        | "_$s6Charts33AxisValueLabelCollisionResolutionV6greedy8priority14minimumSpacingACSd_12CoreGraphics7CGFloatVSgtFZ"
        | "_$s6Charts33AxisValueLabelCollisionResolutionV9automaticACvgZ"
        | "_$s6Charts7BarMarkV1x1y5width6height8stackingAcA14PlottableValueVyxG_AJyq_GAA0C9DimensionVAnA0C14StackingMethodVtcAA0G0RzAaQR_r0_lufC"
        | "_$s6Charts8AxisTickV6LengthV9automaticAEvgZ"
        | "_$s6Charts8AxisTickV8centered6length6strokeACSbSg_AC6LengthV7SwiftUI11StrokeStyleVSgtcfC"
        | "_$s6Charts8LineMarkV1x1y6seriesAcA14PlottableValueVyxG_AHyq_GAHyq0_GtcAA0E0RzAaLR_AaLR0_r1_lufC"
        | "_$s6Charts8LineMarkV1x1yAcA14PlottableValueVyxG_AGyq_GtcAA0D0RzAaJR_r0_lufC"
        | "_$s6Charts9AxisMarksV6preset8position6values6strokeACys5NeverOGAA0B10MarkPresetV_AA0bI8PositionVAA0bI6ValuesV7SwiftUI11StrokeStyleVSgtcAIRszrlufC"
        | "_$s6Charts9AxisMarksV6preset8position6values7contentACyxGAA0B10MarkPresetV_AA0bH8PositionVAA0bH6ValuesVxAA0B5ValueVctcfC"
        | "_$s6Charts9AxisMarksV6preset8position6values7contentACyxGAA0B10MarkPresetV_AA0bH8PositionVSayqd__GxAA0B5ValueVctcAA9PlottableRd__lufC"
        | "_$s6Charts9AxisMarksV6preset8position6values7contentACyxGAA0B10MarkPresetV_AA0bH8PositionVSayqd__GxyctcAA9PlottableRd__lufC"
        | "_$s6Charts9PointMarkV1x1yAcA14PlottableValueVyxG_AGyq_GtcAA0D0RzAaJR_r0_lufC" => crate::entry_addr!(obuntu_charts_mark_init),

        _ => return None,
    };
    Some(hit)
}
