//! CorePrinting (`PM*`) and CUPS/IPP (`cups*`, `ipp*`, `http*`, `pwg*`) backed by the system's
//! `libcups.so.2` via `dlopen`.
//!
//! Printer lists, defaults, media/paper sizes, resolutions, and print-job submission talk to the
//! running CUPS server through `libcups.so.2`. File/preview destinations render pages through
//! `CGBitmapContext` into a multi-page PDF 1.4 file; printer destinations render PDF and spool it
//! through `cupsCreateDestJob` / `cupsStartDestDocument` / `cupsWriteRequestData` /
//! `cupsFinishDestDocument`. Unit tests are strictly read-only against CUPS (and test PDF output
//! to `$TMPDIR` only) — they never send a job to a printer.

use super::cfx;
use super::dl::{cs, cstr};
use crate::cg_type_id;
use crate::frameworks::coregraphics::cg::{color as cgcolor, context as cgctx, geom as cggeom, obj as cgobj};
use crate::frameworks::corefoundation::cf::{self, bridge, CFTypeRef};
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_uint, c_void};
use std::sync::Mutex;

const SLOT_PM_SESSION: u16 = 257;
const SLOT_PM_PRINTER: u16 = 258;
const SLOT_PM_PAPER: u16 = 259;
const SLOT_PM_FORMAT: u16 = 260;
const SLOT_PM_SETTINGS: u16 = 261;

const NO_ERR: i32 = 0;
const K_PM_INVALID_PARAMETER: i32 = -50;
const K_PM_NO_SUCH_ENTRY: i32 = -30874;
const K_PM_VALUE_OUT_OF_RANGE: i32 = -30877;
const K_PM_OUT_OF_SCOPE: i32 = -30878;
const K_PM_INVALID_PRINTER: i32 = -30880;
const K_PM_NOT_IMPLEMENTED: i32 = -30873;

const K_PM_DEST_PRINTER: u16 = 1;
const K_PM_DEST_FILE: u16 = 2;
const K_PM_DEST_PREVIEW: u16 = 4;

const K_PM_PORTRAIT: u16 = 1;
const K_PM_LANDSCAPE: u16 = 2;
const K_PM_REVERSE_PORTRAIT: u16 = 3;
const K_PM_REVERSE_LANDSCAPE: u16 = 4;

const IPP_STATUS_ERROR_SERVICE_UNAVAILABLE: c_int = 0x0502;
const CUPS_MEDIA_FLAGS_DEFAULT: c_uint = 0;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CupsOption {
    pub name: *const c_char,
    pub value: *const c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CupsDest {
    pub name: *const c_char,
    pub instance: *const c_char,
    pub is_default: c_int,
    pub num_options: c_int,
    pub options: *const CupsOption,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CupsSize {
    pub media: [c_char; 128],
    pub width: c_int,
    pub length: c_int,
    pub bottom: c_int,
    pub left: c_int,
    pub right: c_int,
    pub top: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct PwgMedia {
    pub pwg: *const c_char,
    pub legacy: *const c_char,
    pub ppd: *const c_char,
    pub width: c_int,
    pub length: c_int,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PMRect {
    pub top: f64,
    pub left: f64,
    pub bottom: f64,
    pub right: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PMResolution {
    pub h_res: f64,
    pub v_res: f64,
}

type CupsDestCb = unsafe extern "C" fn(*mut c_void, c_uint, *mut CupsDest) -> c_int;

dyn_lib! { Cups, ["libcups.so.2", "libcups.so"], {
    fn cupsServer() -> *const c_char;
    fn cupsUser() -> *const c_char;
    fn cupsUserAgent() -> *const c_char;
    fn cupsLastError() -> c_int;
    fn cupsLastErrorString() -> *const c_char;
    fn cupsGetDests2(*mut c_void, *mut *mut CupsDest) -> c_int;
    fn cupsEnumDests(c_uint, c_int, *mut c_int, c_uint, c_uint, CupsDestCb, *mut c_void) -> c_int;
    fn cupsFreeDests(c_int, *mut CupsDest);
    fn cupsGetNamedDest(*mut c_void, *const c_char, *const c_char) -> *mut CupsDest;
    fn cupsCopyDest(*mut CupsDest, c_int, *mut *mut CupsDest) -> c_int;
    fn cupsGetOption(*const c_char, c_int, *const CupsOption) -> *const c_char;
    fn cupsAddOption(*const c_char, *const c_char, c_int, *mut *mut CupsOption) -> c_int;
    fn cupsFreeOptions(c_int, *mut CupsOption);
    fn cupsCopyDestInfo(*mut c_void, *mut CupsDest) -> *mut c_void;
    fn cupsFreeDestInfo(*mut c_void);
    fn cupsCheckDestSupported(*mut c_void, *mut CupsDest, *mut c_void, *const c_char, *const c_char) -> c_int;
    fn cupsFindDestDefault(*mut c_void, *mut CupsDest, *mut c_void, *const c_char) -> *mut c_void;
    fn cupsFindDestSupported(*mut c_void, *mut CupsDest, *mut c_void, *const c_char) -> *mut c_void;
    fn cupsLocalizeDestValue(*mut c_void, *mut CupsDest, *mut c_void, *const c_char, *const c_char) -> *const c_char;
    fn cupsGetDestMediaCount(*mut c_void, *mut CupsDest, *mut c_void, c_uint) -> c_int;
    fn cupsGetDestMediaByIndex(*mut c_void, *mut CupsDest, *mut c_void, c_int, c_uint, *mut CupsSize) -> c_int;
    fn cupsGetDestMediaDefault(*mut c_void, *mut CupsDest, *mut c_void, c_uint, *mut CupsSize) -> c_int;
    fn cupsCreateDestJob(*mut c_void, *mut CupsDest, *mut c_void, *mut c_int, *const c_char, c_int, *const CupsOption) -> c_int;
    fn cupsStartDestDocument(*mut c_void, *mut CupsDest, *mut c_void, c_int, *const c_char, *const c_char, c_int, *const CupsOption, c_int) -> c_int;
    fn cupsWriteRequestData(*mut c_void, *const c_char, usize) -> c_int;
    fn cupsFinishDestDocument(*mut c_void, *mut CupsDest, *mut c_void) -> c_int;
    fn cupsCancelJob2(*mut c_void, *const c_char, c_int, c_int) -> c_int;
    fn cupsSendRequest(*mut c_void, *mut c_void, *const c_char, usize) -> c_int;
    fn cupsDoRequest(*mut c_void, *mut c_void, *const c_char) -> *mut c_void;
    fn cupsGetResponse(*mut c_void, *const c_char) -> *mut c_void;
    fn pwgMediaForSize(c_int, c_int) -> *const PwgMedia;
    fn pwgMediaForPWG(*const c_char) -> *const PwgMedia;
    fn httpConnect2(*const c_char, c_int, *mut c_void, c_int, c_int, c_int, c_int, *mut c_int) -> *mut c_void;
    fn httpClose(*mut c_void);
    fn ippPort() -> c_int;
    fn ippNew() -> *mut c_void;
    fn ippNewRequest(c_int) -> *mut c_void;
    fn ippDelete(*mut c_void);
    fn ippSetVersion(*mut c_void, c_int, c_int) -> c_int;
    fn ippValidateAttributes(*mut c_void) -> c_int;
    fn ippGetString(*mut c_void, c_int, *mut *const c_char) -> *const c_char;
    fn ippGetStatusCode(*mut c_void) -> c_int;
    fn ippGetResolution(*mut c_void, c_int, *mut c_int, *mut c_int) -> c_int;
    fn ippGetRange(*mut c_void, c_int, *mut c_int) -> c_int;
    fn ippGetName(*mut c_void) -> *const c_char;
    fn ippGetInteger(*mut c_void, c_int) -> c_int;
    fn ippGetGroupTag(*mut c_void) -> c_int;
    fn ippGetCount(*mut c_void) -> c_int;
    fn ippGetCollection(*mut c_void, c_int) -> *mut c_void;
    fn ippGetBoolean(*mut c_void, c_int) -> c_int;
    fn ippFirstAttribute(*mut c_void) -> *mut c_void;
    fn ippNextAttribute(*mut c_void) -> *mut c_void;
    fn ippFindAttribute(*mut c_void, *const c_char, c_int) -> *mut c_void;
    fn ippDeleteAttribute(*mut c_void, *mut c_void);
    fn ippCopyAttribute(*mut c_void, *mut c_void, c_int) -> *mut c_void;
    fn ippAddStrings(*mut c_void, c_int, c_int, *const c_char, c_int, *const c_char, *const *const c_char) -> *mut c_void;
    fn ippAddString(*mut c_void, c_int, c_int, *const c_char, *const c_char, *const c_char) -> *mut c_void;
    fn ippAddRange(*mut c_void, c_int, *const c_char, c_int, c_int) -> *mut c_void;
    fn ippAddInteger(*mut c_void, c_int, c_int, *const c_char, c_int) -> *mut c_void;
    fn ippAddCollections(*mut c_void, c_int, *const c_char, c_int, *const *const c_void) -> *mut c_void;
    fn ippAddCollection(*mut c_void, c_int, *const c_char, *mut c_void) -> *mut c_void;
    fn ippAddBoolean(*mut c_void, c_int, *const c_char, c_char) -> *mut c_void;
} }

dyn_lib! { Zlib, ["libz.so.1", "libz.so"], {
    fn compress2(*mut u8, *mut usize, *const u8, usize, c_int) -> c_int;
} }

/// Convert CUPS hundredths-of-a-millimeter (1/2540 in) to PostScript points (1/72 in).
fn hmm_to_pt(hmm: c_int) -> f64 {
    (hmm as f64) * 72.0 / 2540.0
}
fn pt_to_hmm(pt: f64) -> c_int {
    ((pt * 2540.0) / 72.0).round() as c_int
}

// ------------------------------------------------------------------ CoreFoundation PM types

#[derive(Clone)]
struct PaperData {
    id_str: String,
    ppd_name: String,
    width: f64,
    height: f64,
    margins: PMRect, // top, left, bottom, right (all >= 0, in points)
    cf_id: CFTypeRef,
    cf_ppd: CFTypeRef,
}
unsafe impl Send for PaperData {}
unsafe impl Sync for PaperData {}

fn paper_tid() -> u16 {
    cg_type_id!(SLOT_PM_PAPER, paper_destroy, ptr_eq, ptr_hash, paper_desc)
}
fn paper_destroy(p: CFTypeRef) {
    if let Some(d) = cgobj::body::<PaperData>(p, paper_tid()) {
        cf::release(d.cf_id);
        cf::release(d.cf_ppd);
    }
    cgobj::free::<PaperData>(p);
}
fn paper_desc(p: CFTypeRef) -> String {
    cgobj::body::<PaperData>(p, paper_tid())
        .map(|d| format!("<PMPaper {} {:.1}x{:.1}>", d.id_str, d.width, d.height))
        .unwrap_or_else(|| "<PMPaper>".into())
}

fn make_paper(id_str: &str, ppd_name: &str, width: f64, height: f64, margins: PMRect) -> CFTypeRef {
    cgobj::adopt(
        paper_tid(),
        PaperData {
            id_str: id_str.to_string(),
            ppd_name: ppd_name.to_string(),
            width,
            height,
            margins,
            cf_id: cfx::s(id_str),
            cf_ppd: cfx::s(ppd_name),
        },
    )
}

fn default_letter_paper() -> CFTypeRef {
    make_paper(
        "na_letter_8.5x11in",
        "Letter",
        612.0,
        792.0,
        PMRect { top: 18.0, left: 18.0, bottom: 18.0, right: 18.0 },
    )
}

fn standard_papers() -> Vec<CFTypeRef> {
    let m = PMRect { top: 18.0, left: 18.0, bottom: 18.0, right: 18.0 };
    vec![
        make_paper("iso_a4_210x297mm", "A4", 595.27559, 841.88976, m),
        make_paper("na_letter_8.5x11in", "Letter", 612.0, 792.0, m),
        make_paper("na_legal_8.5x14in", "Legal", 612.0, 1008.0, m),
        make_paper("iso_a3_297x420mm", "A3", 841.88976, 1190.55118, m),
        make_paper("iso_a5_148x210mm", "A5", 419.52756, 595.27559, m),
        make_paper("na_ledger_11x17in", "Tabloid", 792.0, 1224.0, m),
    ]
}

struct PrinterData {
    id: String,
    name: String,
    location: String,
    make_model: String,
    device_uri: String,
    is_default: bool,
    state: u16, // 0 idle, 1 processing, 2 stopped
    resolutions: Vec<PMResolution>,
    cf_id: CFTypeRef,
    cf_name: CFTypeRef,
    cf_location: CFTypeRef,
    papers_cache: Mutex<CFTypeRef>, // CFArray of PMPaper, lazily populated
}
unsafe impl Send for PrinterData {}
unsafe impl Sync for PrinterData {}

fn printer_tid() -> u16 {
    cg_type_id!(SLOT_PM_PRINTER, printer_destroy, printer_eq, ptr_hash, printer_desc)
}
fn printer_destroy(p: CFTypeRef) {
    if let Some(d) = cgobj::body::<PrinterData>(p, printer_tid()) {
        cf::release(d.cf_id);
        cf::release(d.cf_name);
        cf::release(d.cf_location);
        let arr = *d.papers_cache.lock().unwrap_or_else(|e| e.into_inner());
        if !arr.is_null() {
            cf::release(arr);
        }
    }
    cgobj::free::<PrinterData>(p);
}
fn printer_eq(a: CFTypeRef, b: CFTypeRef) -> bool {
    match (cgobj::body::<PrinterData>(a, printer_tid()), cgobj::body::<PrinterData>(b, printer_tid())) {
        (Some(x), Some(y)) => x.id == y.id,
        _ => false,
    }
}
fn printer_desc(p: CFTypeRef) -> String {
    cgobj::body::<PrinterData>(p, printer_tid())
        .map(|d| format!("<PMPrinter {}>", d.id))
        .unwrap_or_else(|| "<PMPrinter>".into())
}

#[derive(Clone)]
struct PageFormatState {
    paper: CFTypeRef, // retained PMPaper
    orientation: u16,
    scale: f64,
}
unsafe impl Send for PageFormatState {}

fn format_tid() -> u16 {
    cg_type_id!(SLOT_PM_FORMAT, format_destroy, ptr_eq, ptr_hash, format_desc)
}
fn format_destroy(p: CFTypeRef) {
    if let Some(m) = cgobj::body::<Mutex<PageFormatState>>(p, format_tid()) {
        let g = m.lock().unwrap_or_else(|e| e.into_inner());
        cf::release(g.paper);
    }
    cgobj::free::<Mutex<PageFormatState>>(p);
}
fn format_desc(_: CFTypeRef) -> String {
    "<PMPageFormat>".into()
}

#[derive(Clone)]
struct PrintSettingsState {
    job_name: String,
    copies: u32,
    collate: bool,
    duplex: u32, // 1 none, 2 no-tumble, 3 tumble
    first_page: u32,
    last_page: u32,
    output_res: PMResolution,
    dest_type: u16,
    dest_format: String,
    dest_url: CFTypeRef, // retained CFURLRef or null
    extra: HashMap<String, CFTypeRef>,
}
unsafe impl Send for PrintSettingsState {}

impl Default for PrintSettingsState {
    fn default() -> Self {
        PrintSettingsState {
            job_name: "Document".into(),
            copies: 1,
            collate: true,
            duplex: 1,
            first_page: 1,
            last_page: u32::MAX,
            output_res: PMResolution { h_res: 300.0, v_res: 300.0 },
            dest_type: K_PM_DEST_PRINTER,
            dest_format: "application/pdf".into(),
            dest_url: std::ptr::null(),
            extra: HashMap::new(),
        }
    }
}

fn settings_tid() -> u16 {
    cg_type_id!(SLOT_PM_SETTINGS, settings_destroy, ptr_eq, ptr_hash, settings_desc)
}
fn settings_destroy(p: CFTypeRef) {
    if let Some(m) = cgobj::body::<Mutex<PrintSettingsState>>(p, settings_tid()) {
        let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
        if !g.dest_url.is_null() {
            cf::release(g.dest_url);
        }
        for (_, v) in g.extra.drain() {
            cf::release(v);
        }
    }
    cgobj::free::<Mutex<PrintSettingsState>>(p);
}
fn settings_desc(_: CFTypeRef) -> String {
    "<PMPrintSettings>".into()
}

struct PageImg {
    pt_w: f64,
    pt_h: f64,
    px_w: usize,
    px_h: usize,
    rgb: Vec<u8>,
}

struct SessionState {
    current_printer: CFTypeRef, // retained PMPrinter or null
    err: i32,
    active_settings: CFTypeRef,
    active_format: CFTypeRef,
    page_ctx: CFTypeRef, // retained CGContextRef during an open page
    page_pt: (f64, f64),
    page_px: (usize, usize),
    pages: Vec<PageImg>,
}
unsafe impl Send for SessionState {}

fn session_tid() -> u16 {
    cg_type_id!(SLOT_PM_SESSION, session_destroy, ptr_eq, ptr_hash, session_desc)
}
fn session_destroy(p: CFTypeRef) {
    if let Some(m) = cgobj::body::<Mutex<SessionState>>(p, session_tid()) {
        let g = m.lock().unwrap_or_else(|e| e.into_inner());
        cf::release(g.current_printer);
        cf::release(g.active_settings);
        cf::release(g.active_format);
        cf::release(g.page_ctx);
    }
    cgobj::free::<Mutex<SessionState>>(p);
}
fn session_desc(_: CFTypeRef) -> String {
    "<PMPrintSession>".into()
}

fn ptr_eq(a: CFTypeRef, b: CFTypeRef) -> bool {
    a == b
}
fn ptr_hash(p: CFTypeRef) -> u64 {
    p as u64
}

// ------------------------------------------------------------------ CUPS queries

unsafe fn dest_opt(c: &Cups, d: &CupsDest, key: &str) -> Option<String> {
    let k = cs(key);
    let v = unsafe { (c.cupsGetOption)(k.as_ptr(), d.num_options, d.options) };
    unsafe { cstr(v) }
}

unsafe fn build_printer_from_dest(c: &Cups, d: &mut CupsDest) -> CFTypeRef {
    let raw_name = unsafe { cstr(d.name) }.unwrap_or_default();
    let id = match unsafe { cstr(d.instance) }.filter(|s| !s.is_empty()) {
        Some(inst) => format!("{raw_name}/{inst}"),
        None => raw_name.clone(),
    };
    let info_name = unsafe { dest_opt(c, d, "printer-info") }.filter(|s| !s.is_empty()).unwrap_or_else(|| raw_name.clone());
    let location = unsafe { dest_opt(c, d, "printer-location") }.unwrap_or_default();
    let make_model = unsafe { dest_opt(c, d, "printer-make-and-model") }.unwrap_or_else(|| info_name.clone());
    let device_uri = unsafe { dest_opt(c, d, "device-uri") }
        .or_else(|| unsafe { dest_opt(c, d, "printer-uri-supported") })
        .unwrap_or_else(|| format!("ipp://localhost:631/printers/{raw_name}"));
    let state = match unsafe { dest_opt(c, d, "printer-state") }.and_then(|s| s.parse::<i32>().ok()) {
        Some(4) => 1, // processing
        Some(5) => 2, // stopped
        _ => 0,       // idle
    };
    let mut resolutions = Vec::new();
    let dinfo = unsafe { (c.cupsCopyDestInfo)(std::ptr::null_mut(), d) };
    if !dinfo.is_null() {
        let attr_name = cs("printer-resolution-supported");
        let attr = unsafe { (c.cupsFindDestSupported)(std::ptr::null_mut(), d, dinfo, attr_name.as_ptr()) };
        if !attr.is_null() {
            let cnt = unsafe { (c.ippGetCount)(attr) };
            for i in 0..cnt {
                let mut yres: c_int = 0;
                let mut units: c_int = 0; // 3 = DPI, 4 = DPCM
                let xres = unsafe { (c.ippGetResolution)(attr, i, &mut yres, &mut units) };
                if xres > 0 && yres > 0 {
                    let scale = if units == 4 { 2.54 } else { 1.0 };
                    resolutions.push(PMResolution { h_res: xres as f64 * scale, v_res: yres as f64 * scale });
                }
            }
        }
        unsafe { (c.cupsFreeDestInfo)(dinfo) };
    }
    if resolutions.is_empty() {
        resolutions.push(PMResolution { h_res: 300.0, v_res: 300.0 });
        resolutions.push(PMResolution { h_res: 600.0, v_res: 600.0 });
    }
    cgobj::adopt(
        printer_tid(),
        PrinterData {
            cf_id: cfx::s(&id),
            cf_name: cfx::s(&info_name),
            cf_location: cfx::s(&location),
            id,
            name: info_name,
            location,
            make_model,
            device_uri,
            is_default: d.is_default != 0,
            state,
            resolutions,
            papers_cache: Mutex::new(std::ptr::null()),
        },
    )
}

/// Enumerate all real CUPS destinations. Returns `(printers, default_index)`.
fn enumerate_cups_printers() -> Result<(Vec<CFTypeRef>, Option<usize>), i32> {
    let Some(c) = Cups::get() else {
        return Err(K_PM_NOT_IMPLEMENTED);
    };
    let mut dests: *mut CupsDest = std::ptr::null_mut();
    let count = unsafe { (c.cupsGetDests2)(std::ptr::null_mut(), &mut dests) };
    if count <= 0 || dests.is_null() {
        return Ok((Vec::new(), None));
    }
    let mut out = Vec::with_capacity(count as usize);
    let mut def_idx = None;
    for i in 0..count as usize {
        let d = unsafe { &mut *dests.add(i) };
        if d.is_default != 0 && def_idx.is_none() {
            def_idx = Some(i);
        }
        out.push(unsafe { build_printer_from_dest(c, d) });
    }
    unsafe { (c.cupsFreeDests)(count, dests) };
    if def_idx.is_none() && !out.is_empty() {
        def_idx = Some(0);
    }
    Ok((out, def_idx))
}

fn papers_for_printer(pr: &PrinterData) -> CFTypeRef {
    let mut g = pr.papers_cache.lock().unwrap_or_else(|e| e.into_inner());
    if !(*g).is_null() {
        return *g;
    }
    let mut items: Vec<CFTypeRef> = Vec::new();
    if let Some(c) = Cups::get() {
        let (base, inst) = pr.id.split_once('/').unwrap_or((&pr.id, ""));
        let c_base = cs(base);
        let c_inst = cs(inst);
        let inst_ptr = if inst.is_empty() { std::ptr::null() } else { c_inst.as_ptr() };
        let dest = unsafe { (c.cupsGetNamedDest)(std::ptr::null_mut(), c_base.as_ptr(), inst_ptr) };
        if !dest.is_null() {
            let dinfo = unsafe { (c.cupsCopyDestInfo)(std::ptr::null_mut(), dest) };
            if !dinfo.is_null() {
                let n = unsafe { (c.cupsGetDestMediaCount)(std::ptr::null_mut(), dest, dinfo, CUPS_MEDIA_FLAGS_DEFAULT) };
                for i in 0..n {
                    let mut sz: CupsSize = unsafe { std::mem::zeroed() };
                    if unsafe { (c.cupsGetDestMediaByIndex)(std::ptr::null_mut(), dest, dinfo, i, CUPS_MEDIA_FLAGS_DEFAULT, &mut sz) } != 0
                        && sz.width > 0
                        && sz.length > 0
                    {
                        let pwg_id = unsafe { cstr(sz.media.as_ptr()) }.unwrap_or_else(|| format!("custom_{i}"));
                        let ppd = unsafe {
                            let cname = cs(&pwg_id);
                            let pm = (c.pwgMediaForPWG)(cname.as_ptr());
                            if !pm.is_null() {
                                cstr((*pm).ppd).or_else(|| cstr((*pm).legacy)).unwrap_or_else(|| pwg_id.clone())
                            } else {
                                pwg_id.clone()
                            }
                        };
                        items.push(make_paper(
                            &pwg_id,
                            &ppd,
                            hmm_to_pt(sz.width),
                            hmm_to_pt(sz.length),
                            PMRect {
                                top: hmm_to_pt(sz.top),
                                left: hmm_to_pt(sz.left),
                                bottom: hmm_to_pt(sz.bottom),
                                right: hmm_to_pt(sz.right),
                            },
                        ));
                    }
                }
                unsafe { (c.cupsFreeDestInfo)(dinfo) };
            }
            unsafe { (c.cupsFreeDests)(1, dest) };
        }
    }
    if items.is_empty() {
        items = standard_papers();
    }
    let arr = cfx::arr(items);
    *g = arr;
    arr
}

// ------------------------------------------------------------------ PDF 1.4 generator

fn build_pdf(pages: &[PageImg]) -> Vec<u8> {
    let mut pdf = Vec::with_capacity(4096);
    pdf.extend_from_slice(b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n");
    let mut offsets: Vec<usize> = Vec::new();
    // obj 1: Catalog, obj 2: Pages, then for each page i: obj (3+2*i) = Page, obj (4+2*i) = Image XObject, obj (3+2*N+i) = Contents
    let n = pages.len();
    let total_objs = 2 + n * 3;
    offsets.resize(total_objs + 1, 0);

    offsets[1] = pdf.len();
    pdf.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");

    offsets[2] = pdf.len();
    let kids: String = (0..n).map(|i| format!("{} 0 R", 3 + 2 * i)).collect::<Vec<_>>().join(" ");
    pdf.extend_from_slice(format!("2 0 obj\n<< /Type /Pages /Count {n} /Kids [ {kids} ] >>\nendobj\n").as_bytes());

    for (i, pg) in pages.iter().enumerate() {
        let page_id = 3 + 2 * i;
        let img_id = 4 + 2 * i;
        let cnt_id = 3 + 2 * n + i;

        offsets[page_id] = pdf.len();
        pdf.extend_from_slice(
            format!(
                "{page_id} 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {:.2} {:.2}] /Resources << /XObject << /Im0 {img_id} 0 R >> >> /Contents {cnt_id} 0 R >>\nendobj\n",
                pg.pt_w, pg.pt_h
            )
            .as_bytes(),
        );

        let (stream_bytes, filter): (Vec<u8>, &str) = if let Some(z) = Zlib::get() {
            let mut cap = pg.rgb.len() + pg.rgb.len() / 100 + 64;
            let mut comp = vec![0u8; cap];
            if unsafe { (z.compress2)(comp.as_mut_ptr(), &mut cap, pg.rgb.as_ptr(), pg.rgb.len(), 6) } == 0 {
                comp.truncate(cap);
                (comp, " /Filter /FlateDecode")
            } else {
                (pg.rgb.clone(), "")
            }
        } else {
            (pg.rgb.clone(), "")
        };

        offsets[img_id] = pdf.len();
        pdf.extend_from_slice(
            format!(
                "{img_id} 0 obj\n<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceRGB /BitsPerComponent 8{filter} /Length {} >>\nstream\n",
                pg.px_w,
                pg.px_h,
                stream_bytes.len()
            )
            .as_bytes(),
        );
        pdf.extend_from_slice(&stream_bytes);
        pdf.extend_from_slice(b"\nendstream\nendobj\n");

        let content = format!("q {:.2} 0 0 {:.2} 0 0 cm /Im0 Do Q\n", pg.pt_w, pg.pt_h);
        offsets[cnt_id] = pdf.len();
        pdf.extend_from_slice(format!("{cnt_id} 0 obj\n<< /Length {} >>\nstream\n{content}endstream\nendobj\n", content.len()).as_bytes());
    }

    let xref_at = pdf.len();
    pdf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", total_objs + 1).as_bytes());
    for off in offsets.iter().skip(1) {
        pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_at}\n%%EOF\n", total_objs + 1).as_bytes());
    pdf
}

fn spool_pdf_to_cups(printer_id: &str, settings: &PrintSettingsState, pdf: &[u8]) -> i32 {
    let Some(c) = Cups::get() else {
        return K_PM_NOT_IMPLEMENTED;
    };
    let (base, inst) = printer_id.split_once('/').unwrap_or((printer_id, ""));
    let c_base = cs(base);
    let c_inst = cs(inst);
    let inst_ptr = if inst.is_empty() { std::ptr::null() } else { c_inst.as_ptr() };
    let dest = unsafe { (c.cupsGetNamedDest)(std::ptr::null_mut(), c_base.as_ptr(), inst_ptr) };
    if dest.is_null() {
        return K_PM_INVALID_PRINTER;
    }
    let dinfo = unsafe { (c.cupsCopyDestInfo)(std::ptr::null_mut(), dest) };
    if dinfo.is_null() {
        unsafe { (c.cupsFreeDests)(1, dest) };
        return K_PM_INVALID_PRINTER;
    }
    let mut num_opts: c_int = 0;
    let mut opts: *mut CupsOption = std::ptr::null_mut();
    let copies_s = cs(&settings.copies.max(1).to_string());
    num_opts = unsafe { (c.cupsAddOption)(c"copies".as_ptr(), copies_s.as_ptr(), num_opts, &mut opts) };
    let collate_s = if settings.collate { c"true" } else { c"false" };
    num_opts = unsafe { (c.cupsAddOption)(c"collate".as_ptr(), collate_s.as_ptr(), num_opts, &mut opts) };
    let sides = match settings.duplex {
        2 => c"two-sided-long-edge",
        3 => c"two-sided-short-edge",
        _ => c"one-sided",
    };
    num_opts = unsafe { (c.cupsAddOption)(c"sides".as_ptr(), sides.as_ptr(), num_opts, &mut opts) };

    let title = cs(if settings.job_name.is_empty() { "Document" } else { &settings.job_name });
    let mut job_id: c_int = 0;
    let mut rc = NO_ERR;
    if unsafe { (c.cupsCreateDestJob)(std::ptr::null_mut(), dest, dinfo, &mut job_id, title.as_ptr(), num_opts, opts) } >= 0x0300 || job_id <= 0 {
        rc = K_PM_INVALID_PRINTER;
    } else if unsafe {
        (c.cupsStartDestDocument)(
            std::ptr::null_mut(),
            dest,
            dinfo,
            job_id,
            title.as_ptr(),
            c"application/pdf".as_ptr(),
            num_opts,
            opts,
            1,
        )
    } != 100
    {
        // HTTP_STATUS_CONTINUE = 100
        rc = K_PM_INVALID_PRINTER;
    } else {
        // HTTP_STATUS_CONTINUE = 100
        if unsafe { (c.cupsWriteRequestData)(std::ptr::null_mut(), pdf.as_ptr() as *const c_char, pdf.len()) } != 100 {
            rc = K_PM_INVALID_PRINTER;
        }
        if unsafe { (c.cupsFinishDestDocument)(std::ptr::null_mut(), dest, dinfo) } >= 0x0300 {
            rc = K_PM_INVALID_PRINTER;
        }
    }
    if !opts.is_null() {
        unsafe { (c.cupsFreeOptions)(num_opts, opts) };
    }
    unsafe {
        (c.cupsFreeDestInfo)(dinfo);
        (c.cupsFreeDests)(1, dest);
    }
    rc
}

// ------------------------------------------------------------------ PM* C entry points

extern "C" fn pm_retain(obj: CFTypeRef) -> i32 {
    if obj.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    cf::retain(obj);
    NO_ERR
}

extern "C" fn pm_release(obj: CFTypeRef) -> i32 {
    if obj.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    cf::release(obj);
    NO_ERR
}

extern "C" fn pm_create_session(out: *mut CFTypeRef) -> i32 {
    if out.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    let default_printer = match enumerate_cups_printers() {
        Ok((list, def)) => {
            let chosen = def.and_then(|i| list.get(i).copied()).map(cf::retain).unwrap_or(std::ptr::null());
            for p in list {
                cf::release(p);
            }
            chosen
        }
        Err(_) => std::ptr::null(),
    };
    let s = cgobj::adopt(
        session_tid(),
        Mutex::new(SessionState {
            current_printer: default_printer,
            err: NO_ERR,
            active_settings: std::ptr::null(),
            active_format: std::ptr::null(),
            page_ctx: std::ptr::null(),
            page_pt: (0.0, 0.0),
            page_px: (0, 0),
            pages: Vec::new(),
        }),
    );
    unsafe { *out = s };
    NO_ERR
}

extern "C" fn pm_server_create_printer_list(_server: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    if out.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    match enumerate_cups_printers() {
        Ok((list, _)) => {
            unsafe { *out = cfx::arr(list) };
            NO_ERR
        }
        Err(e) => {
            unsafe { *out = std::ptr::null() };
            e
        }
    }
}

extern "C" fn pm_session_create_printer_list(
    session: CFTypeRef,
    list_out: *mut CFTypeRef,
    idx_out: *mut i64,
    printer_out: *mut CFTypeRef,
) -> i32 {
    let Some(sm) = cgobj::body::<Mutex<SessionState>>(session, session_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    let (list, def_idx) = match enumerate_cups_printers() {
        Ok(r) => r,
        Err(e) => return e,
    };
    let mut g = sm.lock().unwrap_or_else(|e| e.into_inner());
    let cur_id = cgobj::body::<PrinterData>(g.current_printer, printer_tid()).map(|p| p.id.clone());
    let chosen_idx = cur_id
        .and_then(|id| list.iter().position(|p| cgobj::body::<PrinterData>(*p, printer_tid()).map(|d| d.id == id).unwrap_or(false)))
        .or(def_idx);
    if g.current_printer.is_null() {
        if let Some(i) = chosen_idx {
            g.current_printer = cf::retain(list[i]);
        }
    }
    if !idx_out.is_null() {
        unsafe { *idx_out = chosen_idx.map(|i| i as i64).unwrap_or(-1) };
    }
    if !printer_out.is_null() {
        unsafe { *printer_out = g.current_printer };
    }
    let arr = cfx::arr(list);
    if !list_out.is_null() {
        unsafe { *list_out = arr };
    } else {
        cf::release(arr);
    }
    NO_ERR
}

extern "C" fn pm_session_get_current_printer(session: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    let Some(sm) = cgobj::body::<Mutex<SessionState>>(session, session_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    if out.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    let g = sm.lock().unwrap_or_else(|e| e.into_inner());
    if g.current_printer.is_null() {
        unsafe { *out = std::ptr::null() };
        return K_PM_NO_SUCH_ENTRY;
    }
    unsafe { *out = g.current_printer };
    NO_ERR
}

extern "C" fn pm_session_set_current_printer(session: CFTypeRef, printer: CFTypeRef) -> i32 {
    let (Some(sm), Some(_)) = (
        cgobj::body::<Mutex<SessionState>>(session, session_tid()),
        cgobj::body::<PrinterData>(printer, printer_tid()),
    ) else {
        return K_PM_INVALID_PARAMETER;
    };
    let mut g = sm.lock().unwrap_or_else(|e| e.into_inner());
    let next = cf::retain(printer);
    cf::release(g.current_printer);
    g.current_printer = next;
    NO_ERR
}

extern "C" fn pm_session_error(session: CFTypeRef) -> i32 {
    cgobj::body::<Mutex<SessionState>>(session, session_tid())
        .map(|m| m.lock().unwrap_or_else(|e| e.into_inner()).err)
        .unwrap_or(K_PM_INVALID_PARAMETER)
}

extern "C" fn pm_session_set_error(session: CFTypeRef, err: i32) -> i32 {
    let Some(sm) = cgobj::body::<Mutex<SessionState>>(session, session_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    sm.lock().unwrap_or_else(|e| e.into_inner()).err = err;
    NO_ERR
}

extern "C" fn pm_printer_create_from_id(printer_id: CFTypeRef) -> CFTypeRef {
    let Some(want) = cfx::text(printer_id) else {
        return std::ptr::null();
    };
    let Some(c) = Cups::get() else {
        return std::ptr::null();
    };
    let (base, inst) = want.split_once('/').unwrap_or((&want, ""));
    let c_base = cs(base);
    let c_inst = cs(inst);
    let inst_ptr = if inst.is_empty() { std::ptr::null() } else { c_inst.as_ptr() };
    let dest = unsafe { (c.cupsGetNamedDest)(std::ptr::null_mut(), c_base.as_ptr(), inst_ptr) };
    if dest.is_null() {
        return std::ptr::null();
    }
    let pr = unsafe { build_printer_from_dest(c, &mut *dest) };
    unsafe { (c.cupsFreeDests)(1, dest) };
    pr
}

extern "C" fn pm_printer_get_id(printer: CFTypeRef) -> CFTypeRef {
    cgobj::body::<PrinterData>(printer, printer_tid()).map(|p| p.cf_id).unwrap_or(std::ptr::null())
}

extern "C" fn pm_printer_get_name(printer: CFTypeRef) -> CFTypeRef {
    cgobj::body::<PrinterData>(printer, printer_tid()).map(|p| p.cf_name).unwrap_or(std::ptr::null())
}

extern "C" fn pm_printer_get_location(printer: CFTypeRef) -> CFTypeRef {
    cgobj::body::<PrinterData>(printer, printer_tid()).map(|p| p.cf_location).unwrap_or(std::ptr::null())
}

extern "C" fn pm_printer_is_default(printer: CFTypeRef) -> u8 {
    cgobj::body::<PrinterData>(printer, printer_tid()).map(|p| u8::from(p.is_default)).unwrap_or(0)
}

extern "C" fn pm_printer_get_state(printer: CFTypeRef, out: *mut u16) -> i32 {
    let Some(p) = cgobj::body::<PrinterData>(printer, printer_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    if out.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    unsafe { *out = p.state };
    NO_ERR
}

extern "C" fn pm_printer_get_make_and_model(printer: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    let Some(p) = cgobj::body::<PrinterData>(printer, printer_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    if out.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    unsafe { *out = cfx::s(&p.make_model) };
    NO_ERR
}

extern "C" fn pm_printer_copy_device_uri(printer: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    let Some(p) = cgobj::body::<PrinterData>(printer, printer_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    if out.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    let s = cfx::s(&p.device_uri);
    unsafe { *out = bridge::url_from_string(s, std::ptr::null()) };
    cf::release(s);
    NO_ERR
}

extern "C" fn pm_printer_get_paper_list(printer: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    let Some(p) = cgobj::body::<PrinterData>(printer, printer_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    if out.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    unsafe { *out = papers_for_printer(p) };
    NO_ERR
}

extern "C" fn pm_printer_get_res_count(printer: CFTypeRef, out: *mut u32) -> i32 {
    let Some(p) = cgobj::body::<PrinterData>(printer, printer_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    if out.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    unsafe { *out = p.resolutions.len() as u32 };
    NO_ERR
}

extern "C" fn pm_printer_get_indexed_res(printer: CFTypeRef, index: u32, out: *mut PMResolution) -> i32 {
    let Some(p) = cgobj::body::<PrinterData>(printer, printer_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    if out.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    if index == 0 || (index as usize) > p.resolutions.len() {
        return K_PM_OUT_OF_SCOPE;
    }
    unsafe { *out = p.resolutions[index as usize - 1] };
    NO_ERR
}

extern "C" fn pm_printer_get_output_res(printer: CFTypeRef, settings: CFTypeRef, out: *mut PMResolution) -> i32 {
    if out.is_null() || cgobj::body::<PrinterData>(printer, printer_tid()).is_none() {
        return K_PM_INVALID_PARAMETER;
    }
    let Some(sm) = cgobj::body::<Mutex<PrintSettingsState>>(settings, settings_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    unsafe { *out = sm.lock().unwrap_or_else(|e| e.into_inner()).output_res };
    NO_ERR
}

extern "C" fn pm_printer_set_output_res(_printer: CFTypeRef, settings: CFTypeRef, res: *const PMResolution) -> i32 {
    let Some(sm) = cgobj::body::<Mutex<PrintSettingsState>>(settings, settings_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    if res.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    let r = unsafe { *res };
    if r.h_res <= 0.0 || r.v_res <= 0.0 {
        return K_PM_VALUE_OUT_OF_RANGE;
    }
    sm.lock().unwrap_or_else(|e| e.into_inner()).output_res = r;
    NO_ERR
}

extern "C" fn pm_paper_create_custom(
    _printer: CFTypeRef,
    id: CFTypeRef,
    name: CFTypeRef,
    width: f64,
    height: f64,
    margins: *const PMRect,
    out: *mut CFTypeRef,
) -> i32 {
    if out.is_null() || width <= 0.0 || height <= 0.0 {
        return K_PM_INVALID_PARAMETER;
    }
    let id_s = cfx::text(id).unwrap_or_else(|| {
        if let Some(c) = Cups::get() {
            let pm = unsafe { (c.pwgMediaForSize)(pt_to_hmm(width), pt_to_hmm(height)) };
            if !pm.is_null() {
                if let Some(pwg) = unsafe { cstr((*pm).pwg) } {
                    return pwg;
                }
            }
        }
        format!("custom_{width:.0}x{height:.0}pt")
    });
    let name_s = cfx::text(name).unwrap_or_else(|| id_s.clone());
    let m = if margins.is_null() {
        PMRect { top: 0.0, left: 0.0, bottom: 0.0, right: 0.0 }
    } else {
        unsafe { *margins }
    };
    unsafe { *out = make_paper(&id_s, &name_s, width, height, m) };
    NO_ERR
}

extern "C" fn pm_paper_get_width(paper: CFTypeRef, out: *mut f64) -> i32 {
    let Some(p) = cgobj::body::<PaperData>(paper, paper_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    if out.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    unsafe { *out = p.width };
    NO_ERR
}

extern "C" fn pm_paper_get_height(paper: CFTypeRef, out: *mut f64) -> i32 {
    let Some(p) = cgobj::body::<PaperData>(paper, paper_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    if out.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    unsafe { *out = p.height };
    NO_ERR
}

extern "C" fn pm_paper_get_margins(paper: CFTypeRef, out: *mut PMRect) -> i32 {
    let Some(p) = cgobj::body::<PaperData>(paper, paper_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    if out.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    unsafe { *out = p.margins };
    NO_ERR
}

extern "C" fn pm_paper_get_id(paper: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    let Some(p) = cgobj::body::<PaperData>(paper, paper_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    if out.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    unsafe { *out = p.cf_id };
    NO_ERR
}

extern "C" fn pm_paper_get_ppd_name(paper: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    let Some(p) = cgobj::body::<PaperData>(paper, paper_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    if out.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    unsafe { *out = p.cf_ppd };
    NO_ERR
}

extern "C" fn pm_paper_create_localized_name(paper: CFTypeRef, _printer: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    let Some(p) = cgobj::body::<PaperData>(paper, paper_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    if out.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    unsafe { *out = cfx::s(&p.ppd_name) };
    NO_ERR
}

// ------------------------------------------------------------------ PageFormat

extern "C" fn pm_create_page_format(out: *mut CFTypeRef) -> i32 {
    if out.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    let pf = cgobj::adopt(
        format_tid(),
        Mutex::new(PageFormatState {
            paper: default_letter_paper(),
            orientation: K_PM_PORTRAIT,
            scale: 100.0,
        }),
    );
    unsafe { *out = pf };
    NO_ERR
}

extern "C" fn pm_create_page_format_with_paper(out: *mut CFTypeRef, paper: CFTypeRef) -> i32 {
    if out.is_null() || cgobj::body::<PaperData>(paper, paper_tid()).is_none() {
        return K_PM_INVALID_PARAMETER;
    }
    let pf = cgobj::adopt(
        format_tid(),
        Mutex::new(PageFormatState {
            paper: cf::retain(paper),
            orientation: K_PM_PORTRAIT,
            scale: 100.0,
        }),
    );
    unsafe { *out = pf };
    NO_ERR
}

extern "C" fn pm_session_default_page_format(session: CFTypeRef, format: CFTypeRef) -> i32 {
    let Some(fm) = cgobj::body::<Mutex<PageFormatState>>(format, format_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    let mut new_paper = std::ptr::null();
    if let Some(sm) = cgobj::body::<Mutex<SessionState>>(session, session_tid()) {
        let cur = sm.lock().unwrap_or_else(|e| e.into_inner()).current_printer;
        if let Some(pr) = cgobj::body::<PrinterData>(cur, printer_tid()) {
            let list = papers_for_printer(pr);
            if bridge::arr_count(list) > 0 {
                new_paper = cf::retain(bridge::arr_get(list, 0));
            }
        }
    }
    if new_paper.is_null() {
        new_paper = default_letter_paper();
    }
    let mut g = fm.lock().unwrap_or_else(|e| e.into_inner());
    cf::release(g.paper);
    g.paper = new_paper;
    g.orientation = K_PM_PORTRAIT;
    g.scale = 100.0;
    NO_ERR
}

extern "C" fn pm_copy_page_format(src: CFTypeRef, dst: CFTypeRef) -> i32 {
    if src == dst {
        return NO_ERR;
    }
    let (Some(sm), Some(dm)) = (
        cgobj::body::<Mutex<PageFormatState>>(src, format_tid()),
        cgobj::body::<Mutex<PageFormatState>>(dst, format_tid()),
    ) else {
        return K_PM_INVALID_PARAMETER;
    };
    let s = sm.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let next_paper = cf::retain(s.paper);
    let mut d = dm.lock().unwrap_or_else(|e| e.into_inner());
    cf::release(d.paper);
    d.paper = next_paper;
    d.orientation = s.orientation;
    d.scale = s.scale;
    NO_ERR
}

extern "C" fn pm_get_page_format_paper(format: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    let Some(fm) = cgobj::body::<Mutex<PageFormatState>>(format, format_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    if out.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    unsafe { *out = fm.lock().unwrap_or_else(|e| e.into_inner()).paper };
    NO_ERR
}

extern "C" fn pm_get_orientation(format: CFTypeRef, out: *mut u16) -> i32 {
    let Some(fm) = cgobj::body::<Mutex<PageFormatState>>(format, format_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    if out.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    unsafe { *out = fm.lock().unwrap_or_else(|e| e.into_inner()).orientation };
    NO_ERR
}

extern "C" fn pm_set_orientation(format: CFTypeRef, orientation: u16, _lock: u8) -> i32 {
    let Some(fm) = cgobj::body::<Mutex<PageFormatState>>(format, format_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    if !matches!(orientation, K_PM_PORTRAIT..=K_PM_REVERSE_LANDSCAPE) {
        return K_PM_VALUE_OUT_OF_RANGE;
    }
    fm.lock().unwrap_or_else(|e| e.into_inner()).orientation = orientation;
    NO_ERR
}

extern "C" fn pm_get_scale(format: CFTypeRef, out: *mut f64) -> i32 {
    let Some(fm) = cgobj::body::<Mutex<PageFormatState>>(format, format_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    if out.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    unsafe { *out = fm.lock().unwrap_or_else(|e| e.into_inner()).scale };
    NO_ERR
}

extern "C" fn pm_set_scale(format: CFTypeRef, scale: f64) -> i32 {
    let Some(fm) = cgobj::body::<Mutex<PageFormatState>>(format, format_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    if scale <= 0.0 {
        return K_PM_VALUE_OUT_OF_RANGE;
    }
    fm.lock().unwrap_or_else(|e| e.into_inner()).scale = scale;
    NO_ERR
}

fn oriented_geometry(fg: &PageFormatState) -> (f64, f64, PMRect, f64) {
    let p = cgobj::body::<PaperData>(fg.paper, paper_tid()).expect("paper");
    let scale = (fg.scale / 100.0).max(0.01);
    let (w, h, m) = match fg.orientation {
        K_PM_LANDSCAPE => (
            p.height,
            p.width,
            PMRect { top: p.margins.left, left: p.margins.bottom, bottom: p.margins.right, right: p.margins.top },
        ),
        K_PM_REVERSE_PORTRAIT => (
            p.width,
            p.height,
            PMRect { top: p.margins.bottom, left: p.margins.right, bottom: p.margins.top, right: p.margins.left },
        ),
        K_PM_REVERSE_LANDSCAPE => (
            p.height,
            p.width,
            PMRect { top: p.margins.right, left: p.margins.top, bottom: p.margins.left, right: p.margins.bottom },
        ),
        _ => (p.width, p.height, p.margins),
    };
    (w / scale, h / scale, PMRect { top: m.top / scale, left: m.left / scale, bottom: m.bottom / scale, right: m.right / scale }, scale)
}

extern "C" fn pm_get_adjusted_page_rect(format: CFTypeRef, out: *mut PMRect) -> i32 {
    let Some(fm) = cgobj::body::<Mutex<PageFormatState>>(format, format_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    if out.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    let g = fm.lock().unwrap_or_else(|e| e.into_inner());
    let (w, h, m, _) = oriented_geometry(&g);
    unsafe {
        *out = PMRect {
            top: 0.0,
            left: 0.0,
            bottom: (h - m.top - m.bottom).max(0.0),
            right: (w - m.left - m.right).max(0.0),
        };
    }
    NO_ERR
}

extern "C" fn pm_get_adjusted_paper_rect(format: CFTypeRef, out: *mut PMRect) -> i32 {
    let Some(fm) = cgobj::body::<Mutex<PageFormatState>>(format, format_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    if out.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    let g = fm.lock().unwrap_or_else(|e| e.into_inner());
    let (w, h, m, _) = oriented_geometry(&g);
    unsafe {
        *out = PMRect {
            top: -m.top,
            left: -m.left,
            bottom: h - m.top,
            right: w - m.left,
        };
    }
    NO_ERR
}

extern "C" fn pm_get_unadjusted_page_rect(format: CFTypeRef, out: *mut PMRect) -> i32 {
    let Some(fm) = cgobj::body::<Mutex<PageFormatState>>(format, format_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    if out.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    let g = fm.lock().unwrap_or_else(|e| e.into_inner());
    let p = cgobj::body::<PaperData>(g.paper, paper_tid()).expect("paper");
    unsafe {
        *out = PMRect {
            top: p.margins.top,
            left: p.margins.left,
            bottom: (p.height - p.margins.bottom).max(p.margins.top),
            right: (p.width - p.margins.right).max(p.margins.left),
        };
    }
    NO_ERR
}

extern "C" fn pm_get_unadjusted_paper_rect(format: CFTypeRef, out: *mut PMRect) -> i32 {
    let Some(fm) = cgobj::body::<Mutex<PageFormatState>>(format, format_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    if out.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    let g = fm.lock().unwrap_or_else(|e| e.into_inner());
    let p = cgobj::body::<PaperData>(g.paper, paper_tid()).expect("paper");
    unsafe {
        *out = PMRect { top: 0.0, left: 0.0, bottom: p.height, right: p.width };
    }
    NO_ERR
}

extern "C" fn pm_page_format_create_data(format: CFTypeRef, out: *mut CFTypeRef, _fmt: u32) -> i32 {
    let Some(fm) = cgobj::body::<Mutex<PageFormatState>>(format, format_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    if out.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    let g = fm.lock().unwrap_or_else(|e| e.into_inner());
    let p = cgobj::body::<PaperData>(g.paper, paper_tid()).expect("paper");
    let d = cfx::dict(vec![
        (cfx::s("id"), cfx::s(&p.id_str)),
        (cfx::s("ppd"), cfx::s(&p.ppd_name)),
        (cfx::s("width"), cfx::flt(p.width)),
        (cfx::s("height"), cfx::flt(p.height)),
        (cfx::s("mtop"), cfx::flt(p.margins.top)),
        (cfx::s("mleft"), cfx::flt(p.margins.left)),
        (cfx::s("mbottom"), cfx::flt(p.margins.bottom)),
        (cfx::s("mright"), cfx::flt(p.margins.right)),
        (cfx::s("orientation"), cfx::int(g.orientation as i64)),
        (cfx::s("scale"), cfx::flt(g.scale)),
    ]);
    let data = bridge::plist_write(d, bridge::PLIST_XML);
    cf::release(d);
    if data.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    unsafe { *out = data };
    NO_ERR
}

extern "C" fn pm_page_format_from_data(data: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    if data.is_null() || out.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    let d = bridge::plist_read(data, false);
    if d.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    let gs = |k: &str| cfx::text(cfx::dict_get_str(d, k));
    let gf = |k: &str, def: f64| {
        let v = cfx::dict_get_str(d, k);
        if v.is_null() { def } else { bridge::num_as_f64(v).unwrap_or(def) }
    };
    let id = gs("id").unwrap_or_else(|| "na_letter_8.5x11in".into());
    let ppd = gs("ppd").unwrap_or_else(|| "Letter".into());
    let paper = make_paper(
        &id,
        &ppd,
        gf("width", 612.0),
        gf("height", 792.0),
        PMRect {
            top: gf("mtop", 18.0),
            left: gf("mleft", 18.0),
            bottom: gf("mbottom", 18.0),
            right: gf("mright", 18.0),
        },
    );
    let orient = (gf("orientation", 1.0) as u16).clamp(1, 4);
    let scale = gf("scale", 100.0).max(1.0);
    cf::release(d);
    let pf = cgobj::adopt(format_tid(), Mutex::new(PageFormatState { paper, orientation: orient, scale }));
    unsafe { *out = pf };
    NO_ERR
}

// ------------------------------------------------------------------ PrintSettings

extern "C" fn pm_create_print_settings(out: *mut CFTypeRef) -> i32 {
    if out.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    unsafe { *out = cgobj::adopt(settings_tid(), Mutex::new(PrintSettingsState::default())) };
    NO_ERR
}

extern "C" fn pm_session_default_print_settings(_session: CFTypeRef, settings: CFTypeRef) -> i32 {
    let Some(sm) = cgobj::body::<Mutex<PrintSettingsState>>(settings, settings_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    let mut g = sm.lock().unwrap_or_else(|e| e.into_inner());
    if !g.dest_url.is_null() {
        cf::release(g.dest_url);
    }
    for (_, v) in g.extra.drain() {
        cf::release(v);
    }
    *g = PrintSettingsState::default();
    NO_ERR
}

extern "C" fn pm_copy_print_settings(src: CFTypeRef, dst: CFTypeRef) -> i32 {
    if src == dst {
        return NO_ERR;
    }
    let (Some(sm), Some(dm)) = (
        cgobj::body::<Mutex<PrintSettingsState>>(src, settings_tid()),
        cgobj::body::<Mutex<PrintSettingsState>>(dst, settings_tid()),
    ) else {
        return K_PM_INVALID_PARAMETER;
    };
    let s = sm.lock().unwrap_or_else(|e| e.into_inner());
    let next_url = if s.dest_url.is_null() { std::ptr::null() } else { cf::retain(s.dest_url) };
    let next_extra: HashMap<String, CFTypeRef> = s.extra.iter().map(|(k, v)| (k.clone(), cf::retain(*v))).collect();
    let cloned = PrintSettingsState {
        job_name: s.job_name.clone(),
        copies: s.copies,
        collate: s.collate,
        duplex: s.duplex,
        first_page: s.first_page,
        last_page: s.last_page,
        output_res: s.output_res,
        dest_type: s.dest_type,
        dest_format: s.dest_format.clone(),
        dest_url: next_url,
        extra: next_extra,
    };
    drop(s);
    let mut d = dm.lock().unwrap_or_else(|e| e.into_inner());
    if !d.dest_url.is_null() {
        cf::release(d.dest_url);
    }
    for (_, v) in d.extra.drain() {
        cf::release(v);
    }
    *d = cloned;
    NO_ERR
}

extern "C" fn pm_settings_set_job_name(settings: CFTypeRef, name: CFTypeRef) -> i32 {
    let (Some(sm), Some(n)) = (cgobj::body::<Mutex<PrintSettingsState>>(settings, settings_tid()), cfx::text(name)) else {
        return K_PM_INVALID_PARAMETER;
    };
    sm.lock().unwrap_or_else(|e| e.into_inner()).job_name = n;
    NO_ERR
}

extern "C" fn pm_settings_get_job_name(settings: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    let Some(sm) = cgobj::body::<Mutex<PrintSettingsState>>(settings, settings_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    if out.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    let name = sm.lock().unwrap_or_else(|e| e.into_inner()).job_name.clone();
    unsafe { *out = cfx::s(&name) };
    NO_ERR
}

extern "C" fn pm_settings_set_value(settings: CFTypeRef, key: CFTypeRef, val: CFTypeRef, _lock: u8) -> i32 {
    let (Some(sm), Some(k)) = (cgobj::body::<Mutex<PrintSettingsState>>(settings, settings_tid()), cfx::text(key)) else {
        return K_PM_INVALID_PARAMETER;
    };
    let mut g = sm.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(old) = g.extra.remove(&k) {
        cf::release(old);
    }
    if !val.is_null() {
        g.extra.insert(k, cf::retain(val));
    }
    NO_ERR
}

extern "C" fn pm_settings_get_value(settings: CFTypeRef, key: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    let (Some(sm), Some(k)) = (cgobj::body::<Mutex<PrintSettingsState>>(settings, settings_tid()), cfx::text(key)) else {
        return K_PM_INVALID_PARAMETER;
    };
    if out.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    let g = sm.lock().unwrap_or_else(|e| e.into_inner());
    match g.extra.get(&k) {
        Some(v) => {
            unsafe { *out = *v };
            NO_ERR
        }
        None => {
            unsafe { *out = std::ptr::null() };
            K_PM_NO_SUCH_ENTRY
        }
    }
}

extern "C" fn pm_set_copies(settings: CFTypeRef, copies: u32, _lock: u8) -> i32 {
    let Some(sm) = cgobj::body::<Mutex<PrintSettingsState>>(settings, settings_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    if copies == 0 {
        return K_PM_VALUE_OUT_OF_RANGE;
    }
    sm.lock().unwrap_or_else(|e| e.into_inner()).copies = copies;
    NO_ERR
}

extern "C" fn pm_get_copies(settings: CFTypeRef, out: *mut u32) -> i32 {
    let Some(sm) = cgobj::body::<Mutex<PrintSettingsState>>(settings, settings_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    if out.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    unsafe { *out = sm.lock().unwrap_or_else(|e| e.into_inner()).copies };
    NO_ERR
}

extern "C" fn pm_set_collate(settings: CFTypeRef, collate: u8) -> i32 {
    let Some(sm) = cgobj::body::<Mutex<PrintSettingsState>>(settings, settings_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    sm.lock().unwrap_or_else(|e| e.into_inner()).collate = collate != 0;
    NO_ERR
}

extern "C" fn pm_get_collate(settings: CFTypeRef, out: *mut u8) -> i32 {
    let Some(sm) = cgobj::body::<Mutex<PrintSettingsState>>(settings, settings_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    if out.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    unsafe { *out = u8::from(sm.lock().unwrap_or_else(|e| e.into_inner()).collate) };
    NO_ERR
}

extern "C" fn pm_set_duplex(settings: CFTypeRef, duplex: u32) -> i32 {
    let Some(sm) = cgobj::body::<Mutex<PrintSettingsState>>(settings, settings_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    if !matches!(duplex, 1..=3) {
        return K_PM_VALUE_OUT_OF_RANGE;
    }
    sm.lock().unwrap_or_else(|e| e.into_inner()).duplex = duplex;
    NO_ERR
}

extern "C" fn pm_get_duplex(settings: CFTypeRef, out: *mut u32) -> i32 {
    let Some(sm) = cgobj::body::<Mutex<PrintSettingsState>>(settings, settings_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    if out.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    unsafe { *out = sm.lock().unwrap_or_else(|e| e.into_inner()).duplex };
    NO_ERR
}

extern "C" fn pm_set_first_page(settings: CFTypeRef, first: u32, _lock: u8) -> i32 {
    let Some(sm) = cgobj::body::<Mutex<PrintSettingsState>>(settings, settings_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    if first == 0 {
        return K_PM_VALUE_OUT_OF_RANGE;
    }
    sm.lock().unwrap_or_else(|e| e.into_inner()).first_page = first;
    NO_ERR
}

extern "C" fn pm_get_first_page(settings: CFTypeRef, out: *mut u32) -> i32 {
    let Some(sm) = cgobj::body::<Mutex<PrintSettingsState>>(settings, settings_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    if out.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    unsafe { *out = sm.lock().unwrap_or_else(|e| e.into_inner()).first_page };
    NO_ERR
}

extern "C" fn pm_set_last_page(settings: CFTypeRef, last: u32, _lock: u8) -> i32 {
    let Some(sm) = cgobj::body::<Mutex<PrintSettingsState>>(settings, settings_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    if last == 0 {
        return K_PM_VALUE_OUT_OF_RANGE;
    }
    sm.lock().unwrap_or_else(|e| e.into_inner()).last_page = last;
    NO_ERR
}

extern "C" fn pm_get_last_page(settings: CFTypeRef, out: *mut u32) -> i32 {
    let Some(sm) = cgobj::body::<Mutex<PrintSettingsState>>(settings, settings_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    if out.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    unsafe { *out = sm.lock().unwrap_or_else(|e| e.into_inner()).last_page };
    NO_ERR
}

extern "C" fn pm_set_page_range(settings: CFTypeRef, min_p: u32, max_p: u32) -> i32 {
    if min_p == 0 || max_p < min_p {
        return K_PM_VALUE_OUT_OF_RANGE;
    }
    let rc = pm_set_first_page(settings, min_p, 0);
    if rc != NO_ERR {
        return rc;
    }
    pm_set_last_page(settings, max_p, 0)
}

extern "C" fn pm_settings_create_data(settings: CFTypeRef, out: *mut CFTypeRef, _fmt: u32) -> i32 {
    let Some(sm) = cgobj::body::<Mutex<PrintSettingsState>>(settings, settings_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    if out.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    let g = sm.lock().unwrap_or_else(|e| e.into_inner());
    let mut pairs = vec![
        (cfx::s("job_name"), cfx::s(&g.job_name)),
        (cfx::s("copies"), cfx::int(g.copies as i64)),
        (cfx::s("collate"), cfx::boolean(g.collate)),
        (cfx::s("duplex"), cfx::int(g.duplex as i64)),
        (cfx::s("first_page"), cfx::int(g.first_page as i64)),
        (cfx::s("last_page"), cfx::int(g.last_page as i64)),
        (cfx::s("h_res"), cfx::flt(g.output_res.h_res)),
        (cfx::s("v_res"), cfx::flt(g.output_res.v_res)),
        (cfx::s("dest_type"), cfx::int(g.dest_type as i64)),
        (cfx::s("dest_format"), cfx::s(&g.dest_format)),
    ];
    if !g.dest_url.is_null() {
        if let Some(u) = cfx::text(bridge::url_string(g.dest_url)) {
            pairs.push((cfx::s("dest_url"), cfx::s(&u)));
        }
    }
    let d = cfx::dict(pairs);
    let data = bridge::plist_write(d, bridge::PLIST_XML);
    cf::release(d);
    if data.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    unsafe { *out = data };
    NO_ERR
}

extern "C" fn pm_settings_from_data(data: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    if data.is_null() || out.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    let d = bridge::plist_read(data, false);
    if d.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    let gs = |k: &str| cfx::text(cfx::dict_get_str(d, k));
    let gi = |k: &str, def: i64| {
        let v = cfx::dict_get_str(d, k);
        if v.is_null() { def } else { bridge::num_as_i64(v).unwrap_or(def) }
    };
    let gf = |k: &str, def: f64| {
        let v = cfx::dict_get_str(d, k);
        if v.is_null() { def } else { bridge::num_as_f64(v).unwrap_or(def) }
    };
    let cb = cfx::dict_get_str(d, "collate");
    let collate = if cb.is_null() { true } else { bridge::bool_of(cb) };
    let dest_url = gs("dest_url")
        .map(|u| {
            let s = cfx::s(&u);
            let url = bridge::url_from_string(s, std::ptr::null());
            cf::release(s);
            url
        })
        .unwrap_or(std::ptr::null());
    let st = PrintSettingsState {
        job_name: gs("job_name").unwrap_or_else(|| "Document".into()),
        copies: (gi("copies", 1) as u32).max(1),
        collate,
        duplex: (gi("duplex", 1) as u32).clamp(1, 3),
        first_page: (gi("first_page", 1) as u32).max(1),
        last_page: gi("last_page", u32::MAX as i64) as u32,
        output_res: PMResolution { h_res: gf("h_res", 300.0), v_res: gf("v_res", 300.0) },
        dest_type: gi("dest_type", K_PM_DEST_PRINTER as i64) as u16,
        dest_format: gs("dest_format").unwrap_or_else(|| "application/pdf".into()),
        dest_url,
        extra: HashMap::new(),
    };
    cf::release(d);
    unsafe { *out = cgobj::adopt(settings_tid(), Mutex::new(st)) };
    NO_ERR
}

// ------------------------------------------------------------------ Destinations & Validation

extern "C" fn pm_session_get_dest_type(_session: CFTypeRef, settings: CFTypeRef, out: *mut u16) -> i32 {
    let Some(sm) = cgobj::body::<Mutex<PrintSettingsState>>(settings, settings_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    if out.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    unsafe { *out = sm.lock().unwrap_or_else(|e| e.into_inner()).dest_type };
    NO_ERR
}

extern "C" fn pm_session_copy_dest_format(_session: CFTypeRef, settings: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    let Some(sm) = cgobj::body::<Mutex<PrintSettingsState>>(settings, settings_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    if out.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    let fmt = sm.lock().unwrap_or_else(|e| e.into_inner()).dest_format.clone();
    unsafe { *out = cfx::s(&fmt) };
    NO_ERR
}

extern "C" fn pm_session_copy_dest_location(_session: CFTypeRef, settings: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    let Some(sm) = cgobj::body::<Mutex<PrintSettingsState>>(settings, settings_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    if out.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    let u = sm.lock().unwrap_or_else(|e| e.into_inner()).dest_url;
    unsafe { *out = if u.is_null() { std::ptr::null() } else { cf::retain(u) } };
    NO_ERR
}

extern "C" fn pm_session_set_dest(
    _session: CFTypeRef,
    settings: CFTypeRef,
    dest_type: u16,
    dest_format: CFTypeRef,
    dest_loc: CFTypeRef,
) -> i32 {
    let Some(sm) = cgobj::body::<Mutex<PrintSettingsState>>(settings, settings_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    let mut g = sm.lock().unwrap_or_else(|e| e.into_inner());
    g.dest_type = dest_type;
    if let Some(f) = cfx::text(dest_format) {
        g.dest_format = f;
    }
    let next_u = if dest_loc.is_null() { std::ptr::null() } else { cf::retain(dest_loc) };
    if !g.dest_url.is_null() {
        cf::release(g.dest_url);
    }
    g.dest_url = next_u;
    NO_ERR
}

extern "C" fn pm_session_validate_format(_session: CFTypeRef, format: CFTypeRef, changed: *mut u8) -> i32 {
    if cgobj::body::<Mutex<PageFormatState>>(format, format_tid()).is_none() {
        return K_PM_INVALID_PARAMETER;
    }
    if !changed.is_null() {
        unsafe { *changed = 0 };
    }
    NO_ERR
}

extern "C" fn pm_session_validate_settings(_session: CFTypeRef, settings: CFTypeRef, changed: *mut u8) -> i32 {
    if cgobj::body::<Mutex<PrintSettingsState>>(settings, settings_tid()).is_none() {
        return K_PM_INVALID_PARAMETER;
    }
    if !changed.is_null() {
        unsafe { *changed = 0 };
    }
    NO_ERR
}

// ------------------------------------------------------------------ Document & Page Rendering

extern "C" fn pm_session_begin_doc(session: CFTypeRef, settings: CFTypeRef, format: CFTypeRef) -> i32 {
    let (Some(sm), Some(_), Some(_)) = (
        cgobj::body::<Mutex<SessionState>>(session, session_tid()),
        cgobj::body::<Mutex<PrintSettingsState>>(settings, settings_tid()),
        cgobj::body::<Mutex<PageFormatState>>(format, format_tid()),
    ) else {
        return K_PM_INVALID_PARAMETER;
    };
    let mut g = sm.lock().unwrap_or_else(|e| e.into_inner());
    cf::release(g.active_settings);
    cf::release(g.active_format);
    cf::release(g.page_ctx);
    g.active_settings = cf::retain(settings);
    g.active_format = cf::retain(format);
    g.page_ctx = std::ptr::null();
    g.pages.clear();
    g.err = NO_ERR;
    NO_ERR
}

extern "C" fn pm_session_begin_page(session: CFTypeRef, format: CFTypeRef, _frame: *const PMRect) -> i32 {
    let Some(sm) = cgobj::body::<Mutex<SessionState>>(session, session_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    let mut g = sm.lock().unwrap_or_else(|e| e.into_inner());
    let fmt_ref = if !format.is_null() { format } else { g.active_format };
    let Some(fm) = cgobj::body::<Mutex<PageFormatState>>(fmt_ref, format_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    let dpi = cgobj::body::<Mutex<PrintSettingsState>>(g.active_settings, settings_tid())
        .map(|s| s.lock().unwrap_or_else(|e| e.into_inner()).output_res.h_res)
        .unwrap_or(150.0)
        .clamp(72.0, 600.0);
    let fg = fm.lock().unwrap_or_else(|e| e.into_inner());
    let (pt_w, pt_h, m, _) = oriented_geometry(&fg);
    drop(fg);
    let px_w = ((pt_w * dpi / 72.0).round() as usize).max(1);
    let px_h = ((pt_h * dpi / 72.0).round() as usize).max(1);
    let cs = unsafe { cgcolor::CGColorSpaceCreateDeviceRGB() };
    let ctx = unsafe { cgctx::CGBitmapContextCreate(std::ptr::null_mut(), px_w, px_h, 8, px_w * 4, cs, 1) };
    cf::release(cs);
    if ctx.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    unsafe {
        // White paper background, then scale to points and translate to the imageable page origin.
        cgctx::CGContextSetRGBFillColor(ctx as *mut c_void, 1.0, 1.0, 1.0, 1.0);
        cgctx::CGContextFillRect(
            ctx as *mut c_void,
            cggeom::CGRect {
                origin: cggeom::CGPoint { x: 0.0, y: 0.0 },
                size: cggeom::CGSize { width: px_w as f64, height: px_h as f64 },
            },
        );
        let s = dpi / 72.0;
        cgctx::CGContextScaleCTM(ctx as *mut c_void, s, s);
        cgctx::CGContextTranslateCTM(ctx as *mut c_void, m.left, m.bottom);
    }
    cf::release(g.page_ctx);
    g.page_ctx = ctx;
    g.page_pt = (pt_w, pt_h);
    g.page_px = (px_w, px_h);
    NO_ERR
}

extern "C" fn pm_session_get_cg_context(session: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    let Some(sm) = cgobj::body::<Mutex<SessionState>>(session, session_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    if out.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    let g = sm.lock().unwrap_or_else(|e| e.into_inner());
    if g.page_ctx.is_null() {
        unsafe { *out = std::ptr::null() };
        return K_PM_OUT_OF_SCOPE;
    }
    unsafe { *out = g.page_ctx };
    NO_ERR
}

extern "C" fn pm_session_end_page(session: CFTypeRef) -> i32 {
    let Some(sm) = cgobj::body::<Mutex<SessionState>>(session, session_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    let mut g = sm.lock().unwrap_or_else(|e| e.into_inner());
    if g.page_ctx.is_null() {
        return K_PM_OUT_OF_SCOPE;
    }
    let (px_w, px_h) = g.page_px;
    let (pt_w, pt_h) = g.page_pt;
    let mut rgb = Vec::with_capacity(px_w * px_h * 3);
    for y in 0..px_h {
        for x in 0..px_w {
            let px = cgctx::pixel(g.page_ctx as *mut c_void, x as i32, y as i32);
            rgb.extend_from_slice(&[px[0], px[1], px[2]]);
        }
    }
    cf::release(g.page_ctx);
    g.page_ctx = std::ptr::null();
    g.pages.push(PageImg { pt_w, pt_h, px_w, px_h, rgb });
    NO_ERR
}

extern "C" fn pm_session_end_doc(session: CFTypeRef) -> i32 {
    let Some(sm) = cgobj::body::<Mutex<SessionState>>(session, session_tid()) else {
        return K_PM_INVALID_PARAMETER;
    };
    let mut g = sm.lock().unwrap_or_else(|e| e.into_inner());
    if !g.page_ctx.is_null() {
        cf::release(g.page_ctx);
        g.page_ctx = std::ptr::null();
    }
    let Some(set_m) = cgobj::body::<Mutex<PrintSettingsState>>(g.active_settings, settings_tid()) else {
        return K_PM_OUT_OF_SCOPE;
    };
    let st = set_m.lock().unwrap_or_else(|e| e.into_inner());
    let first = (st.first_page as usize).saturating_sub(1);
    let last = (st.last_page as usize).min(g.pages.len());
    let slice = if first < last { &g.pages[first..last] } else { &[][..] };
    let pdf = build_pdf(slice);
    let rc = match st.dest_type {
        K_PM_DEST_FILE | K_PM_DEST_PREVIEW => {
            if let Some(path) = (!st.dest_url.is_null()).then(|| bridge::url_fs_path(st.dest_url)).flatten() {
                std::fs::write(path, &pdf).map(|_| NO_ERR).unwrap_or(K_PM_INVALID_PARAMETER)
            } else {
                K_PM_INVALID_PARAMETER
            }
        }
        _ => match cgobj::body::<PrinterData>(g.current_printer, printer_tid()) {
            Some(pr) => spool_pdf_to_cups(&pr.id, &st, &pdf),
            None => K_PM_INVALID_PRINTER,
        },
    };
    drop(st);
    g.pages.clear();
    cf::release(g.active_settings);
    cf::release(g.active_format);
    g.active_settings = std::ptr::null();
    g.active_format = std::ptr::null();
    g.err = rc;
    rc
}

// ------------------------------------------------------------------ Direct CUPS/IPP/HTTP C forwards

extern "C" fn c_cups_server() -> *const c_char {
    Cups::get().map(|c| unsafe { (c.cupsServer)() }).unwrap_or(c"localhost".as_ptr())
}
extern "C" fn c_cups_user() -> *const c_char {
    Cups::get().map(|c| unsafe { (c.cupsUser)() }).unwrap_or(c"user".as_ptr())
}
extern "C" fn c_cups_user_agent() -> *const c_char {
    Cups::get().map(|c| unsafe { (c.cupsUserAgent)() }).unwrap_or(c"CUPS/2.4".as_ptr())
}
extern "C" fn c_cups_last_error() -> c_int {
    Cups::get().map(|c| unsafe { (c.cupsLastError)() }).unwrap_or(IPP_STATUS_ERROR_SERVICE_UNAVAILABLE)
}
extern "C" fn c_cups_last_error_string() -> *const c_char {
    Cups::get().map(|c| unsafe { (c.cupsLastErrorString)() }).unwrap_or(c"libcups.so.2 unavailable".as_ptr())
}
extern "C" fn c_cups_enum_dests(
    flags: c_uint,
    msec: c_int,
    cancel: *mut c_int,
    ty: c_uint,
    mask: c_uint,
    cb: CupsDestCb,
    ud: *mut c_void,
) -> c_int {
    struct Ctx {
        cb: CupsDestCb,
        ud: *mut c_void,
    }
    unsafe extern "C" fn tramp(p: *mut c_void, flags: c_uint, dest: *mut CupsDest) -> c_int {
        crate::frameworks::tsd::ensure();
        let ctx = unsafe { &*(p as *const Ctx) };
        unsafe { (ctx.cb)(ctx.ud, flags, dest) }
    }
    let Some(c) = Cups::get() else { return 0 };
    let mut ctx = Ctx { cb, ud };
    unsafe { (c.cupsEnumDests)(flags, msec, cancel, ty, mask, tramp, &mut ctx as *mut Ctx as *mut c_void) }
}
extern "C" fn c_cups_free_dests(n: c_int, d: *mut CupsDest) {
    if let Some(c) = Cups::get() {
        unsafe { (c.cupsFreeDests)(n, d) };
    }
}
extern "C" fn c_cups_free_dest_info(di: *mut c_void) {
    if let Some(c) = Cups::get() {
        unsafe { (c.cupsFreeDestInfo)(di) };
    }
}
extern "C" fn c_cups_copy_dest(d: *mut CupsDest, n: c_int, out: *mut *mut CupsDest) -> c_int {
    Cups::get().map(|c| unsafe { (c.cupsCopyDest)(d, n, out) }).unwrap_or(0)
}
extern "C" fn c_cups_copy_dest_info(http: *mut c_void, d: *mut CupsDest) -> *mut c_void {
    Cups::get().map(|c| unsafe { (c.cupsCopyDestInfo)(http, d) }).unwrap_or(std::ptr::null_mut())
}
extern "C" fn c_cups_check_dest_supported(http: *mut c_void, d: *mut CupsDest, di: *mut c_void, opt: *const c_char, val: *const c_char) -> c_int {
    Cups::get().map(|c| unsafe { (c.cupsCheckDestSupported)(http, d, di, opt, val) }).unwrap_or(0)
}
extern "C" fn c_cups_find_dest_default(http: *mut c_void, d: *mut CupsDest, di: *mut c_void, opt: *const c_char) -> *mut c_void {
    Cups::get().map(|c| unsafe { (c.cupsFindDestDefault)(http, d, di, opt) }).unwrap_or(std::ptr::null_mut())
}
extern "C" fn c_cups_find_dest_supported(http: *mut c_void, d: *mut CupsDest, di: *mut c_void, opt: *const c_char) -> *mut c_void {
    Cups::get().map(|c| unsafe { (c.cupsFindDestSupported)(http, d, di, opt) }).unwrap_or(std::ptr::null_mut())
}
extern "C" fn c_cups_get_named_dest(http: *mut c_void, name: *const c_char, inst: *const c_char) -> *mut CupsDest {
    Cups::get().map(|c| unsafe { (c.cupsGetNamedDest)(http, name, inst) }).unwrap_or(std::ptr::null_mut())
}
extern "C" fn c_cups_get_option(name: *const c_char, n: c_int, opts: *const CupsOption) -> *const c_char {
    Cups::get().map(|c| unsafe { (c.cupsGetOption)(name, n, opts) }).unwrap_or(std::ptr::null())
}
extern "C" fn c_cups_localize_dest_value(http: *mut c_void, d: *mut CupsDest, di: *mut c_void, opt: *const c_char, val: *const c_char) -> *const c_char {
    Cups::get().map(|c| unsafe { (c.cupsLocalizeDestValue)(http, d, di, opt, val) }).unwrap_or(val)
}
extern "C" fn c_cups_send_request(http: *mut c_void, req: *mut c_void, res: *const c_char, len: usize) -> c_int {
    Cups::get().map(|c| unsafe { (c.cupsSendRequest)(http, req, res, len) }).unwrap_or(-1)
}
extern "C" fn c_cups_do_request(http: *mut c_void, req: *mut c_void, res: *const c_char) -> *mut c_void {
    Cups::get().map(|c| unsafe { (c.cupsDoRequest)(http, req, res) }).unwrap_or(std::ptr::null_mut())
}
extern "C" fn c_cups_get_response(http: *mut c_void, res: *const c_char) -> *mut c_void {
    Cups::get().map(|c| unsafe { (c.cupsGetResponse)(http, res) }).unwrap_or(std::ptr::null_mut())
}
extern "C" fn c_cups_write_request_data(http: *mut c_void, buf: *const c_char, len: usize) -> c_int {
    Cups::get().map(|c| unsafe { (c.cupsWriteRequestData)(http, buf, len) }).unwrap_or(-1)
}
extern "C" fn c_cups_cancel_job2(http: *mut c_void, dest: *const c_char, job_id: c_int, purge: c_int) -> c_int {
    Cups::get().map(|c| unsafe { (c.cupsCancelJob2)(http, dest, job_id, purge) }).unwrap_or(IPP_STATUS_ERROR_SERVICE_UNAVAILABLE)
}
extern "C" fn c_pwg_media_for_size(w: c_int, l: c_int) -> *const PwgMedia {
    Cups::get().map(|c| unsafe { (c.pwgMediaForSize)(w, l) }).unwrap_or(std::ptr::null())
}
extern "C" fn c_http_connect2(host: *const c_char, port: c_int, al: *mut c_void, fam: c_int, enc: c_int, blk: c_int, msec: c_int, cancel: *mut c_int) -> *mut c_void {
    Cups::get().map(|c| unsafe { (c.httpConnect2)(host, port, al, fam, enc, blk, msec, cancel) }).unwrap_or(std::ptr::null_mut())
}
extern "C" fn c_http_close(http: *mut c_void) {
    if let Some(c) = Cups::get() {
        unsafe { (c.httpClose)(http) };
    }
}
extern "C" fn c_ipp_port() -> c_int {
    Cups::get().map(|c| unsafe { (c.ippPort)() }).unwrap_or(631)
}
extern "C" fn c_ipp_new() -> *mut c_void {
    Cups::get().map(|c| unsafe { (c.ippNew)() }).unwrap_or(std::ptr::null_mut())
}
extern "C" fn c_ipp_new_request(op: c_int) -> *mut c_void {
    Cups::get().map(|c| unsafe { (c.ippNewRequest)(op) }).unwrap_or(std::ptr::null_mut())
}
extern "C" fn c_ipp_delete(ipp: *mut c_void) {
    if let Some(c) = Cups::get() {
        unsafe { (c.ippDelete)(ipp) };
    }
}
extern "C" fn c_ipp_set_version(ipp: *mut c_void, maj: c_int, min: c_int) -> c_int {
    Cups::get().map(|c| unsafe { (c.ippSetVersion)(ipp, maj, min) }).unwrap_or(0)
}
extern "C" fn c_ipp_validate_attributes(ipp: *mut c_void) -> c_int {
    Cups::get().map(|c| unsafe { (c.ippValidateAttributes)(ipp) }).unwrap_or(0)
}
extern "C" fn c_ipp_get_string(attr: *mut c_void, elem: c_int, lang: *mut *const c_char) -> *const c_char {
    Cups::get().map(|c| unsafe { (c.ippGetString)(attr, elem, lang) }).unwrap_or(std::ptr::null())
}
extern "C" fn c_ipp_get_status_code(ipp: *mut c_void) -> c_int {
    Cups::get().map(|c| unsafe { (c.ippGetStatusCode)(ipp) }).unwrap_or(IPP_STATUS_ERROR_SERVICE_UNAVAILABLE)
}
extern "C" fn c_ipp_get_resolution(attr: *mut c_void, elem: c_int, yres: *mut c_int, units: *mut c_int) -> c_int {
    Cups::get().map(|c| unsafe { (c.ippGetResolution)(attr, elem, yres, units) }).unwrap_or(0)
}
extern "C" fn c_ipp_get_range(attr: *mut c_void, elem: c_int, upper: *mut c_int) -> c_int {
    Cups::get().map(|c| unsafe { (c.ippGetRange)(attr, elem, upper) }).unwrap_or(0)
}
extern "C" fn c_ipp_get_name(attr: *mut c_void) -> *const c_char {
    Cups::get().map(|c| unsafe { (c.ippGetName)(attr) }).unwrap_or(std::ptr::null())
}
extern "C" fn c_ipp_get_integer(attr: *mut c_void, elem: c_int) -> c_int {
    Cups::get().map(|c| unsafe { (c.ippGetInteger)(attr, elem) }).unwrap_or(0)
}
extern "C" fn c_ipp_get_group_tag(attr: *mut c_void) -> c_int {
    Cups::get().map(|c| unsafe { (c.ippGetGroupTag)(attr) }).unwrap_or(0)
}
extern "C" fn c_ipp_get_count(attr: *mut c_void) -> c_int {
    Cups::get().map(|c| unsafe { (c.ippGetCount)(attr) }).unwrap_or(0)
}
extern "C" fn c_ipp_get_collection(attr: *mut c_void, elem: c_int) -> *mut c_void {
    Cups::get().map(|c| unsafe { (c.ippGetCollection)(attr, elem) }).unwrap_or(std::ptr::null_mut())
}
extern "C" fn c_ipp_get_boolean(attr: *mut c_void, elem: c_int) -> c_int {
    Cups::get().map(|c| unsafe { (c.ippGetBoolean)(attr, elem) }).unwrap_or(0)
}
extern "C" fn c_ipp_first_attribute(ipp: *mut c_void) -> *mut c_void {
    Cups::get().map(|c| unsafe { (c.ippFirstAttribute)(ipp) }).unwrap_or(std::ptr::null_mut())
}
extern "C" fn c_ipp_next_attribute(ipp: *mut c_void) -> *mut c_void {
    Cups::get().map(|c| unsafe { (c.ippNextAttribute)(ipp) }).unwrap_or(std::ptr::null_mut())
}
extern "C" fn c_ipp_find_attribute(ipp: *mut c_void, name: *const c_char, ty: c_int) -> *mut c_void {
    Cups::get().map(|c| unsafe { (c.ippFindAttribute)(ipp, name, ty) }).unwrap_or(std::ptr::null_mut())
}
extern "C" fn c_ipp_delete_attribute(ipp: *mut c_void, attr: *mut c_void) {
    if let Some(c) = Cups::get() {
        unsafe { (c.ippDeleteAttribute)(ipp, attr) };
    }
}
extern "C" fn c_ipp_copy_attribute(dst: *mut c_void, attr: *mut c_void, quick: c_int) -> *mut c_void {
    Cups::get().map(|c| unsafe { (c.ippCopyAttribute)(dst, attr, quick) }).unwrap_or(std::ptr::null_mut())
}
extern "C" fn c_ipp_add_strings(ipp: *mut c_void, grp: c_int, vt: c_int, name: *const c_char, n: c_int, lang: *const c_char, vals: *const *const c_char) -> *mut c_void {
    Cups::get().map(|c| unsafe { (c.ippAddStrings)(ipp, grp, vt, name, n, lang, vals) }).unwrap_or(std::ptr::null_mut())
}
extern "C" fn c_ipp_add_string(ipp: *mut c_void, grp: c_int, vt: c_int, name: *const c_char, lang: *const c_char, val: *const c_char) -> *mut c_void {
    Cups::get().map(|c| unsafe { (c.ippAddString)(ipp, grp, vt, name, lang, val) }).unwrap_or(std::ptr::null_mut())
}
extern "C" fn c_ipp_add_range(ipp: *mut c_void, grp: c_int, name: *const c_char, lo: c_int, hi: c_int) -> *mut c_void {
    Cups::get().map(|c| unsafe { (c.ippAddRange)(ipp, grp, name, lo, hi) }).unwrap_or(std::ptr::null_mut())
}
extern "C" fn c_ipp_add_integer(ipp: *mut c_void, grp: c_int, vt: c_int, name: *const c_char, val: c_int) -> *mut c_void {
    Cups::get().map(|c| unsafe { (c.ippAddInteger)(ipp, grp, vt, name, val) }).unwrap_or(std::ptr::null_mut())
}
extern "C" fn c_ipp_add_collections(ipp: *mut c_void, grp: c_int, name: *const c_char, n: c_int, vals: *const *const c_void) -> *mut c_void {
    Cups::get().map(|c| unsafe { (c.ippAddCollections)(ipp, grp, name, n, vals) }).unwrap_or(std::ptr::null_mut())
}
extern "C" fn c_ipp_add_collection(ipp: *mut c_void, grp: c_int, name: *const c_char, val: *mut c_void) -> *mut c_void {
    Cups::get().map(|c| unsafe { (c.ippAddCollection)(ipp, grp, name, val) }).unwrap_or(std::ptr::null_mut())
}
extern "C" fn c_ipp_add_boolean(ipp: *mut c_void, grp: c_int, name: *const c_char, val: c_char) -> *mut c_void {
    Cups::get().map(|c| unsafe { (c.ippAddBoolean)(ipp, grp, name, val) }).unwrap_or(std::ptr::null_mut())
}

pub fn resolve(name: &str) -> Option<u64> {
    let n = name.strip_prefix('_').unwrap_or(name);
    let p: *const () = match n {
        // CorePrinting (PM*)
        "PMRetain" => pm_retain as *const (),
        "PMRelease" => pm_release as *const (),
        "PMCreateSession" => pm_create_session as *const (),
        "PMServerCreatePrinterList" => pm_server_create_printer_list as *const (),
        "PMSessionCreatePrinterList" => pm_session_create_printer_list as *const (),
        "PMSessionGetCurrentPrinter" => pm_session_get_current_printer as *const (),
        "PMSessionSetCurrentPMPrinter" => pm_session_set_current_printer as *const (),
        "PMSessionError" => pm_session_error as *const (),
        "PMSessionSetError" => pm_session_set_error as *const (),
        "PMSessionGetDestinationType" => pm_session_get_dest_type as *const (),
        "PMSessionCopyDestinationFormat" => pm_session_copy_dest_format as *const (),
        "PMSessionCopyDestinationLocation" => pm_session_copy_dest_location as *const (),
        "PMSessionSetDestination" => pm_session_set_dest as *const (),
        "PMSessionValidatePageFormat" => pm_session_validate_format as *const (),
        "PMSessionValidatePrintSettings" => pm_session_validate_settings as *const (),
        "PMSessionBeginCGDocumentNoDialog" => pm_session_begin_doc as *const (),
        "PMSessionEndDocumentNoDialog" => pm_session_end_doc as *const (),
        "PMSessionBeginPageNoDialog" => pm_session_begin_page as *const (),
        "PMSessionEndPageNoDialog" => pm_session_end_page as *const (),
        "PMSessionGetCGGraphicsContext" => pm_session_get_cg_context as *const (),
        "PMSessionDefaultPageFormat" => pm_session_default_page_format as *const (),
        "PMSessionDefaultPrintSettings" => pm_session_default_print_settings as *const (),
        "PMPrinterCreateFromPrinterID" => pm_printer_create_from_id as *const (),
        "PMPrinterGetID" => pm_printer_get_id as *const (),
        "PMPrinterGetName" => pm_printer_get_name as *const (),
        "PMPrinterGetLocation" => pm_printer_get_location as *const (),
        "PMPrinterIsDefault" => pm_printer_is_default as *const (),
        "PMPrinterGetState" => pm_printer_get_state as *const (),
        "PMPrinterGetMakeAndModelName" => pm_printer_get_make_and_model as *const (),
        "PMPrinterCopyDeviceURI" => pm_printer_copy_device_uri as *const (),
        "PMPrinterGetPaperList" => pm_printer_get_paper_list as *const (),
        "PMPrinterGetPrinterResolutionCount" => pm_printer_get_res_count as *const (),
        "PMPrinterGetIndexedPrinterResolution" => pm_printer_get_indexed_res as *const (),
        "PMPrinterGetOutputResolution" => pm_printer_get_output_res as *const (),
        "PMPrinterSetOutputResolution" => pm_printer_set_output_res as *const (),
        "PMPaperCreateCustom" => pm_paper_create_custom as *const (),
        "PMPaperGetWidth" => pm_paper_get_width as *const (),
        "PMPaperGetHeight" => pm_paper_get_height as *const (),
        "PMPaperGetMargins" => pm_paper_get_margins as *const (),
        "PMPaperGetID" => pm_paper_get_id as *const (),
        "PMPaperGetPPDPaperName" => pm_paper_get_ppd_name as *const (),
        "PMPaperCreateLocalizedName" => pm_paper_create_localized_name as *const (),
        "PMCreatePageFormat" => pm_create_page_format as *const (),
        "PMCreatePageFormatWithPMPaper" => pm_create_page_format_with_paper as *const (),
        "PMCopyPageFormat" => pm_copy_page_format as *const (),
        "PMGetPageFormatPaper" => pm_get_page_format_paper as *const (),
        "PMGetOrientation" => pm_get_orientation as *const (),
        "PMSetOrientation" => pm_set_orientation as *const (),
        "PMGetScale" => pm_get_scale as *const (),
        "PMSetScale" => pm_set_scale as *const (),
        "PMGetAdjustedPageRect" => pm_get_adjusted_page_rect as *const (),
        "PMGetAdjustedPaperRect" => pm_get_adjusted_paper_rect as *const (),
        "PMGetUnadjustedPageRect" => pm_get_unadjusted_page_rect as *const (),
        "PMGetUnadjustedPaperRect" => pm_get_unadjusted_paper_rect as *const (),
        "PMPageFormatCreateDataRepresentation" => pm_page_format_create_data as *const (),
        "PMPageFormatCreateWithDataRepresentation" => pm_page_format_from_data as *const (),
        "PMCreatePrintSettings" => pm_create_print_settings as *const (),
        "PMCopyPrintSettings" => pm_copy_print_settings as *const (),
        "PMPrintSettingsSetJobName" => pm_settings_set_job_name as *const (),
        "PMPrintSettingsGetJobName" => pm_settings_get_job_name as *const (),
        "PMPrintSettingsSetValue" => pm_settings_set_value as *const (),
        "PMPrintSettingsGetValue" => pm_settings_get_value as *const (),
        "PMPrintSettingsCreateDataRepresentation" => pm_settings_create_data as *const (),
        "PMPrintSettingsCreateWithDataRepresentation" => pm_settings_from_data as *const (),
        "PMSetCopies" => pm_set_copies as *const (),
        "PMGetCopies" => pm_get_copies as *const (),
        "PMSetCollate" => pm_set_collate as *const (),
        "PMGetCollate" => pm_get_collate as *const (),
        "PMSetDuplex" => pm_set_duplex as *const (),
        "PMGetDuplex" => pm_get_duplex as *const (),
        "PMSetFirstPage" => pm_set_first_page as *const (),
        "PMGetFirstPage" => pm_get_first_page as *const (),
        "PMSetLastPage" => pm_set_last_page as *const (),
        "PMGetLastPage" => pm_get_last_page as *const (),
        "PMSetPageRange" => pm_set_page_range as *const (),
        // Direct CUPS / IPP / HTTP
        "cupsServer" => c_cups_server as *const (),
        "cupsUser" => c_cups_user as *const (),
        "cupsUserAgent" => c_cups_user_agent as *const (),
        "cupsLastError" => c_cups_last_error as *const (),
        "cupsLastErrorString" => c_cups_last_error_string as *const (),
        "cupsEnumDests" => c_cups_enum_dests as *const (),
        "cupsFreeDests" => c_cups_free_dests as *const (),
        "cupsFreeDestInfo" => c_cups_free_dest_info as *const (),
        "cupsCopyDest" => c_cups_copy_dest as *const (),
        "cupsCopyDestInfo" => c_cups_copy_dest_info as *const (),
        "cupsCheckDestSupported" => c_cups_check_dest_supported as *const (),
        "cupsFindDestDefault" => c_cups_find_dest_default as *const (),
        "cupsFindDestSupported" => c_cups_find_dest_supported as *const (),
        "cupsGetNamedDest" => c_cups_get_named_dest as *const (),
        "cupsGetOption" => c_cups_get_option as *const (),
        "cupsLocalizeDestValue" => c_cups_localize_dest_value as *const (),
        "cupsSendRequest" => c_cups_send_request as *const (),
        "cupsDoRequest" => c_cups_do_request as *const (),
        "cupsGetResponse" => c_cups_get_response as *const (),
        "cupsWriteRequestData" => c_cups_write_request_data as *const (),
        "cupsCancelJob2" => c_cups_cancel_job2 as *const (),
        "pwgMediaForSize" => c_pwg_media_for_size as *const (),
        "httpConnect2" => c_http_connect2 as *const (),
        "httpClose" => c_http_close as *const (),
        "ippPort" => c_ipp_port as *const (),
        "ippNew" => c_ipp_new as *const (),
        "ippNewRequest" => c_ipp_new_request as *const (),
        "ippDelete" => c_ipp_delete as *const (),
        "ippSetVersion" => c_ipp_set_version as *const (),
        "ippValidateAttributes" => c_ipp_validate_attributes as *const (),
        "ippGetString" => c_ipp_get_string as *const (),
        "ippGetStatusCode" => c_ipp_get_status_code as *const (),
        "ippGetResolution" => c_ipp_get_resolution as *const (),
        "ippGetRange" => c_ipp_get_range as *const (),
        "ippGetName" => c_ipp_get_name as *const (),
        "ippGetInteger" => c_ipp_get_integer as *const (),
        "ippGetGroupTag" => c_ipp_get_group_tag as *const (),
        "ippGetCount" => c_ipp_get_count as *const (),
        "ippGetCollection" => c_ipp_get_collection as *const (),
        "ippGetBoolean" => c_ipp_get_boolean as *const (),
        "ippFirstAttribute" => c_ipp_first_attribute as *const (),
        "ippNextAttribute" => c_ipp_next_attribute as *const (),
        "ippFindAttribute" => c_ipp_find_attribute as *const (),
        "ippDeleteAttribute" => c_ipp_delete_attribute as *const (),
        "ippCopyAttribute" => c_ipp_copy_attribute as *const (),
        "ippAddStrings" => c_ipp_add_strings as *const (),
        "ippAddString" => c_ipp_add_string as *const (),
        "ippAddRange" => c_ipp_add_range as *const (),
        "ippAddInteger" => c_ipp_add_integer as *const (),
        "ippAddCollections" => c_ipp_add_collections as *const (),
        "ippAddCollection" => c_ipp_add_collection as *const (),
        "ippAddBoolean" => c_ipp_add_boolean as *const (),
        _ => return None,
    };
    Some(p as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn libcups_ipp_and_pwg_media_work_in_memory() {
        let Some(_) = Cups::get() else {
            eprintln!("libcups.so.2 not installed; skipping live libcups test");
            return;
        };
        let srv = unsafe { cstr(c_cups_server()) }.unwrap_or_default();
        assert!(!srv.is_empty());
        assert!(c_ipp_port() > 0);
        // PWG media lookup for ISO A4 (210x297mm = 21000 x 29700 hundredths mm).
        let pwg = c_pwg_media_for_size(21000, 29700);
        assert!(!pwg.is_null());
        let pwg_name = unsafe { cstr((*pwg).pwg) }.unwrap_or_default();
        assert_eq!(pwg_name, "iso_a4_210x297mm");
        // IPP message round-trip in memory (read-only, no network/daemon required).
        let req = c_ipp_new_request(0x000b); // IPP_OP_GET_PRINTER_ATTRIBUTES
        assert!(!req.is_null());
        let attr = c_ipp_add_string(req, 1, 0x45, c"printer-uri".as_ptr(), std::ptr::null(), c"ipp://localhost/printers/test".as_ptr());
        assert!(!attr.is_null());
        let found = c_ipp_find_attribute(req, c"printer-uri".as_ptr(), 0);
        assert_eq!(found, attr);
        assert_eq!(c_ipp_get_count(found), 1);
        let val = unsafe { cstr(c_ipp_get_string(found, 0, std::ptr::null_mut())) };
        assert_eq!(val.as_deref(), Some("ipp://localhost/printers/test"));
        c_ipp_delete(req);
    }

    #[test]
    fn session_paper_page_format_settings_and_file_pdf_round_trip_read_only() {
        let mut sess: CFTypeRef = std::ptr::null();
        assert_eq!(pm_create_session(&mut sess), NO_ERR);
        assert!(!sess.is_null());

        if Cups::get().is_some() {
            let mut list: CFTypeRef = std::ptr::null();
            let mut idx: i64 = -2;
            let mut cur: CFTypeRef = std::ptr::null();
            assert_eq!(pm_session_create_printer_list(sess, &mut list, &mut idx, &mut cur), NO_ERR);
            assert!(!list.is_null());
            let n = bridge::arr_count(list);
            if n > 0 {
                assert!(idx >= 0 && idx < n);
                assert!(!cur.is_null());
                let pid = pm_printer_get_id(cur);
                assert!(cfx::text(pid).map(|s| !s.is_empty()).unwrap_or(false));
                let mut papers: CFTypeRef = std::ptr::null();
                assert_eq!(pm_printer_get_paper_list(cur, &mut papers), NO_ERR);
                assert!(bridge::arr_count(papers) >= 1);
                let mut rcount: u32 = 0;
                assert_eq!(pm_printer_get_res_count(cur, &mut rcount), NO_ERR);
                assert!(rcount >= 1);
                let mut res = PMResolution { h_res: 0.0, v_res: 0.0 };
                assert_eq!(pm_printer_get_indexed_res(cur, 1, &mut res), NO_ERR);
                assert!(res.h_res > 0.0 && res.v_res > 0.0);
            }
            cf::release(list);
        }

        // Custom paper + PageFormat orientation & data representation round-trip.
        let margins = PMRect { top: 36.0, left: 18.0, bottom: 36.0, right: 18.0 };
        let mut paper: CFTypeRef = std::ptr::null();
        let lname = cfx::s("Letter");
        assert_eq!(
            pm_paper_create_custom(std::ptr::null(), std::ptr::null(), lname, 612.0, 792.0, &margins, &mut paper),
            NO_ERR
        );
        cf::release(lname);
        let (mut w, mut h) = (0.0, 0.0);
        assert_eq!(pm_paper_get_width(paper, &mut w), NO_ERR);
        assert_eq!(pm_paper_get_height(paper, &mut h), NO_ERR);
        assert_eq!((w, h), (612.0, 792.0));

        let mut pf: CFTypeRef = std::ptr::null();
        assert_eq!(pm_create_page_format_with_paper(&mut pf, paper), NO_ERR);
        let mut page_rect = PMRect { top: 0.0, left: 0.0, bottom: 0.0, right: 0.0 };
        assert_eq!(pm_get_adjusted_page_rect(pf, &mut page_rect), NO_ERR);
        assert_eq!(page_rect, PMRect { top: 0.0, left: 0.0, bottom: 720.0, right: 576.0 });
        assert_eq!(pm_set_orientation(pf, K_PM_LANDSCAPE, 0), NO_ERR);
        assert_eq!(pm_get_adjusted_page_rect(pf, &mut page_rect), NO_ERR);
        assert_eq!(page_rect, PMRect { top: 0.0, left: 0.0, bottom: 576.0, right: 720.0 });

        let mut pf_data: CFTypeRef = std::ptr::null();
        assert_eq!(pm_page_format_create_data(pf, &mut pf_data, 0), NO_ERR);
        let mut pf2: CFTypeRef = std::ptr::null();
        assert_eq!(pm_page_format_from_data(pf_data, &mut pf2), NO_ERR);
        let mut orient: u16 = 0;
        assert_eq!(pm_get_orientation(pf2, &mut orient), NO_ERR);
        assert_eq!(orient, K_PM_LANDSCAPE);
        cf::release(pf_data);
        cf::release(pf2);

        // PrintSettings + print-to-PDF file destination (never touches a printer!).
        let mut settings: CFTypeRef = std::ptr::null();
        assert_eq!(pm_create_print_settings(&mut settings), NO_ERR);
        assert_eq!(pm_set_copies(settings, 2, 0), NO_ERR);
        assert_eq!(pm_set_duplex(settings, 2), NO_ERR);
        let job_title = cfx::s("Obuntu Read-Only Test");
        assert_eq!(pm_settings_set_job_name(settings, job_title), NO_ERR);
        cf::release(job_title);

        let dir = std::env::var("TMPDIR").unwrap_or_else(|_| "/tmp".into());
        let pdf_path = format!("{dir}/obuntu-pm-test-{}.pdf", std::process::id());
        let ps = cfx::s(&pdf_path);
        let url = bridge::url_from_path(ps, false);
        cf::release(ps);
        let fmt = cfx::s("application/pdf");
        assert_eq!(pm_session_set_dest(sess, settings, K_PM_DEST_FILE, fmt, url), NO_ERR);
        cf::release(fmt);
        cf::release(url);

        assert_eq!(pm_session_begin_doc(sess, settings, pf), NO_ERR);
        assert_eq!(pm_session_begin_page(sess, pf, std::ptr::null()), NO_ERR);
        let mut cg: CFTypeRef = std::ptr::null();
        assert_eq!(pm_session_get_cg_context(sess, &mut cg), NO_ERR);
        assert!(!cg.is_null());
        unsafe {
            cgctx::CGContextSetRGBFillColor(cg as *mut c_void, 0.1, 0.4, 0.8, 1.0);
            cgctx::CGContextFillRect(
                cg as *mut c_void,
                cggeom::CGRect {
                    origin: cggeom::CGPoint { x: 10.0, y: 10.0 },
                    size: cggeom::CGSize { width: 100.0, height: 50.0 },
                },
            );
        }
        assert_eq!(pm_session_end_page(sess), NO_ERR);
        assert_eq!(pm_session_end_doc(sess), NO_ERR);

        let written = std::fs::read(&pdf_path).expect("pdf written");
        let _ = std::fs::remove_file(&pdf_path);
        assert!(written.starts_with(b"%PDF-1.4\n"));
        assert!(written.windows(5).any(|w| w == b"%%EOF"));

        pm_release(settings);
        pm_release(pf);
        pm_release(paper);
        pm_release(sess);
    }
}
