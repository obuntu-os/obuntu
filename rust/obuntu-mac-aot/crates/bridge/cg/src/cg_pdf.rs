//! CoreGraphics PDF (`CGPDFDocument`, `CGPDFPage`, `CGPDFContext`, `CGPDFContentStream`,
//! `CGPDFScanner`, `CGPDFOperatorTable`, `CGPDFDictionary`, `CGPDFArray`, `CGPDFStream`,
//! `CGPDFString`, `CGPDFObject`) bridge for Chromium/CEF PDF rendering and Sketch PDF import.

use crate::context::CGContext;
use crate::types::CGRect;
use obuntu_abi_darwin::sysctl::{
    cf_data_create, cf_data_get_byte_ptr, cf_data_get_length, cf_string_create_with_cstr,
};
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::atomic::{AtomicUsize, Ordering};

const CGPDF_DOC_MAGIC: u64 = 0x5044_4644_4f43_3031;
const CGPDF_PAGE_MAGIC: u64 = 0x5044_4650_4147_3031;
const CGPDF_DICT_MAGIC: u64 = 0x5044_4644_4943_3031;
const CGPDF_ARRAY_MAGIC: u64 = 0x5044_4641_5252_3031;
const CGPDF_STREAM_MAGIC: u64 = 0x5044_4653_5452_3031;
const CGPDF_STRING_MAGIC: u64 = 0x5044_4653_5447_3031;
const CGPDF_CSTREAM_MAGIC: u64 = 0x5044_4643_5354_3031;
const CGPDF_OPTABLE_MAGIC: u64 = 0x5044_464f_5054_3031;
const CGPDF_SCANNER_MAGIC: u64 = 0x5044_4653_434e_3031;

#[repr(C)]
pub struct CGPDFDocumentObj {
    magic: u64,
    refcount: AtomicUsize,
    pub bytes: Vec<u8>,
    pub page_count: usize,
    pub pages: Vec<usize>,
}

#[repr(C)]
pub struct CGPDFPageObj {
    magic: u64,
    refcount: AtomicUsize,
    pub doc_ptr: usize,
    pub page_number: usize,
    pub media_box: CGRect,
    pub rotation: i32,
    pub dict_ptr: usize,
}

#[repr(C)]
pub struct CGPDFDictionaryObj {
    magic: u64,
    pub entries: Vec<(CString, usize)>,
}

#[repr(C)]
pub struct CGPDFArrayObj {
    magic: u64,
    pub items: Vec<usize>,
}

#[repr(C)]
pub struct CGPDFStreamObj {
    magic: u64,
    pub dict_ptr: usize,
    pub data: Vec<u8>,
}

#[repr(C)]
pub struct CGPDFStringObj {
    magic: u64,
    pub bytes: Vec<u8>,
}

#[repr(C)]
pub struct CGPDFContentStreamObj {
    magic: u64,
    pub page_ptr: usize,
}

#[repr(C)]
pub struct CGPDFOperatorTableObj {
    magic: u64,
    pub callbacks: HashMap<String, usize>,
}

#[repr(C)]
pub struct CGPDFScannerObj {
    magic: u64,
    pub content_stream: usize,
    pub table: usize,
    pub info: usize,
}

fn count_pdf_pages(bytes: &[u8]) -> usize {
    if bytes.is_empty() {
        return 0;
    }
    let text = String::from_utf8_lossy(bytes);
    let mut n = 0usize;
    let mut rest = text.as_ref();
    while let Some(pos) = rest.find("/Type") {
        let tail = rest[pos + 5..].trim_start();
        if tail.starts_with("/Page") && !tail.starts_with("/Pages") {
            n += 1;
        }
        rest = &rest[pos + 5..];
    }
    n.max(usize::from(bytes.starts_with(b"%PDF-")))
}

fn create_pdf_doc_from_bytes(bytes: Vec<u8>) -> *mut c_void {
    let page_count = count_pdf_pages(&bytes);
    let doc = Box::into_raw(Box::new(CGPDFDocumentObj {
        magic: CGPDF_DOC_MAGIC,
        refcount: AtomicUsize::new(1),
        bytes,
        page_count,
        pages: Vec::new(),
    }));
    let doc_ref = unsafe { &mut *doc };
    for idx in 1..=page_count {
        let dict_ptr = Box::into_raw(Box::new(CGPDFDictionaryObj {
            magic: CGPDF_DICT_MAGIC,
            entries: Vec::new(),
        })) as usize;
        let page_ptr = Box::into_raw(Box::new(CGPDFPageObj {
            magic: CGPDF_PAGE_MAGIC,
            refcount: AtomicUsize::new(1),
            doc_ptr: doc as usize,
            page_number: idx,
            media_box: CGRect::new(0.0, 0.0, 612.0, 792.0), // US Letter default
            rotation: 0,
            dict_ptr,
        })) as usize;
        doc_ref.pages.push(page_ptr);
    }
    doc as *mut c_void
}

// --- CGPDFDocument ---

pub extern "C" fn cg_pdf_document_create_with_provider(provider: *const c_void) -> *mut c_void {
    if provider.is_null() {
        return std::ptr::null_mut();
    }
    let cf_data = crate::ct_font::cg_data_provider_copy_data(provider);
    let bytes = if !cf_data.is_null() {
        let len = cf_data_get_length(cf_data);
        let ptr = cf_data_get_byte_ptr(cf_data);
        if !ptr.is_null() && len > 0 {
            unsafe { std::slice::from_raw_parts(ptr, len as usize).to_vec() }
        } else {
            Vec::new()
        }
    } else {
        Vec::new()
    };
    if bytes.is_empty() {
        return std::ptr::null_mut();
    }
    create_pdf_doc_from_bytes(bytes)
}

pub extern "C" fn cg_pdf_document_create_with_url(url: *const c_void) -> *mut c_void {
    if (url as usize) <= 0x1000 {
        return std::ptr::null_mut();
    }
    let mut buf = [0u8; 4096];
    if !obuntu_abi_darwin::cf::cf_url_get_fs_rep(url, true, buf.as_mut_ptr(), buf.len() as isize) {
        return std::ptr::null_mut();
    }
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    let path = String::from_utf8_lossy(&buf[..end]).into_owned();
    let Ok(bytes) = std::fs::read(&path) else {
        return std::ptr::null_mut();
    };
    create_pdf_doc_from_bytes(bytes)
}

pub extern "C" fn cg_pdf_document_get_number_of_pages(doc: *const c_void) -> usize {
    if (doc as usize) > 0x1000 && unsafe { *(doc as *const u64) } == CGPDF_DOC_MAGIC {
        unsafe { (*(doc as *const CGPDFDocumentObj)).page_count }
    } else {
        0
    }
}

pub extern "C" fn cg_pdf_document_get_page(doc: *const c_void, page_number: usize) -> *mut c_void {
    if (doc as usize) <= 0x1000 || unsafe { *(doc as *const u64) } != CGPDF_DOC_MAGIC || page_number == 0 {
        return std::ptr::null_mut();
    }
    let d = unsafe { &*(doc as *const CGPDFDocumentObj) };
    d.pages.get(page_number - 1).copied().unwrap_or(0) as *mut c_void
}

pub extern "C" fn cg_pdf_document_is_unlocked(doc: *const c_void) -> bool {
    (doc as usize) > 0x1000 && unsafe { *(doc as *const u64) } == CGPDF_DOC_MAGIC
}

pub extern "C" fn cg_pdf_document_release(doc: *mut c_void) {
    if (doc as usize) <= 0x1000 || unsafe { *(doc as *const u64) } != CGPDF_DOC_MAGIC {
        return;
    }
    let prev = unsafe { (*(doc as *const CGPDFDocumentObj)).refcount.fetch_sub(1, Ordering::AcqRel) };
    if prev <= 1 {
        let d = unsafe { Box::from_raw(doc as *mut CGPDFDocumentObj) };
        for p in d.pages {
            cg_pdf_page_release(p as *mut c_void);
        }
    }
}

// --- CGPDFPage ---

pub extern "C" fn cg_pdf_page_get_box_rect(page: *const c_void, _box_type: i32) -> CGRect {
    if (page as usize) > 0x1000 && unsafe { *(page as *const u64) } == CGPDF_PAGE_MAGIC {
        unsafe { (*(page as *const CGPDFPageObj)).media_box }
    } else {
        CGRect::new(0.0, 0.0, 612.0, 792.0)
    }
}

pub extern "C" fn cg_pdf_page_get_dictionary(page: *const c_void) -> *mut c_void {
    if (page as usize) > 0x1000 && unsafe { *(page as *const u64) } == CGPDF_PAGE_MAGIC {
        unsafe { (*(page as *const CGPDFPageObj)).dict_ptr as *mut c_void }
    } else {
        std::ptr::null_mut()
    }
}

pub extern "C" fn cg_pdf_page_get_document(page: *const c_void) -> *mut c_void {
    if (page as usize) > 0x1000 && unsafe { *(page as *const u64) } == CGPDF_PAGE_MAGIC {
        unsafe { (*(page as *const CGPDFPageObj)).doc_ptr as *mut c_void }
    } else {
        std::ptr::null_mut()
    }
}

pub extern "C" fn cg_pdf_page_get_page_number(page: *const c_void) -> usize {
    if (page as usize) > 0x1000 && unsafe { *(page as *const u64) } == CGPDF_PAGE_MAGIC {
        unsafe { (*(page as *const CGPDFPageObj)).page_number }
    } else {
        0
    }
}

pub extern "C" fn cg_pdf_page_get_rotation_angle(page: *const c_void) -> i32 {
    if (page as usize) > 0x1000 && unsafe { *(page as *const u64) } == CGPDF_PAGE_MAGIC {
        unsafe { (*(page as *const CGPDFPageObj)).rotation }
    } else {
        0
    }
}

pub extern "C" fn cg_pdf_page_retain(page: *mut c_void) -> *mut c_void {
    if (page as usize) > 0x1000 && unsafe { *(page as *const u64) } == CGPDF_PAGE_MAGIC {
        unsafe { (*(page as *const CGPDFPageObj)).refcount.fetch_add(1, Ordering::Relaxed) };
    }
    page
}

pub extern "C" fn cg_pdf_page_release(page: *mut c_void) {
    if (page as usize) <= 0x1000 || unsafe { *(page as *const u64) } != CGPDF_PAGE_MAGIC {
        return;
    }
    let prev = unsafe { (*(page as *const CGPDFPageObj)).refcount.fetch_sub(1, Ordering::AcqRel) };
    if prev <= 1 {
        let p = unsafe { Box::from_raw(page as *mut CGPDFPageObj) };
        if p.dict_ptr > 0x1000 {
            drop(unsafe { Box::from_raw(p.dict_ptr as *mut CGPDFDictionaryObj) });
        }
    }
}

// --- CGPDFContext ---

pub extern "C" fn cg_pdf_context_create(
    _consumer: *const c_void,
    media_box: *const CGRect,
    _aux_info: *const c_void,
) -> *mut c_void {
    let (w, h) = if !media_box.is_null() {
        let r = unsafe { *media_box };
        ((r.size.width.abs().ceil() as u32).clamp(1, 4096), (r.size.height.abs().ceil() as u32).clamp(1, 4096))
    } else {
        (612, 792)
    };
    Box::into_raw(Box::new(CGContext::new(w, h))) as *mut c_void
}

pub extern "C" fn cg_pdf_context_begin_page(_ctx: *mut c_void, _page_info: *const c_void) {}
pub extern "C" fn cg_pdf_context_end_page(_ctx: *mut c_void) {}
pub extern "C" fn cg_pdf_context_close(_ctx: *mut c_void) {}

// --- CGPDFContentStream / OperatorTable / Scanner / Dict / Array / Stream / String / Object ---

pub extern "C" fn cg_pdf_content_stream_create_with_page(page: *const c_void) -> *mut c_void {
    Box::into_raw(Box::new(CGPDFContentStreamObj {
        magic: CGPDF_CSTREAM_MAGIC,
        page_ptr: page as usize,
    })) as *mut c_void
}

pub extern "C" fn cg_pdf_content_stream_create_with_stream(
    stream: *const c_void,
    _resources: *const c_void,
    _parent: *const c_void,
) -> *mut c_void {
    Box::into_raw(Box::new(CGPDFContentStreamObj {
        magic: CGPDF_CSTREAM_MAGIC,
        page_ptr: stream as usize,
    })) as *mut c_void
}

pub extern "C" fn cg_pdf_content_stream_release(cs: *mut c_void) {
    if (cs as usize) > 0x1000 && unsafe { *(cs as *const u64) } == CGPDF_CSTREAM_MAGIC {
        drop(unsafe { Box::from_raw(cs as *mut CGPDFContentStreamObj) });
    }
}

pub extern "C" fn cg_pdf_operator_table_create() -> *mut c_void {
    Box::into_raw(Box::new(CGPDFOperatorTableObj {
        magic: CGPDF_OPTABLE_MAGIC,
        callbacks: HashMap::new(),
    })) as *mut c_void
}

pub extern "C" fn cg_pdf_operator_table_set_callback(
    table: *mut c_void,
    name: *const c_char,
    callback: *const c_void,
) {
    if (table as usize) > 0x1000
        && !name.is_null()
        && unsafe { *(table as *const u64) } == CGPDF_OPTABLE_MAGIC
    {
        let key = unsafe { CStr::from_ptr(name).to_string_lossy().into_owned() };
        unsafe { (*(table as *mut CGPDFOperatorTableObj)).callbacks.insert(key, callback as usize); }
    }
}

pub extern "C" fn cg_pdf_operator_table_release(table: *mut c_void) {
    if (table as usize) > 0x1000 && unsafe { *(table as *const u64) } == CGPDF_OPTABLE_MAGIC {
        drop(unsafe { Box::from_raw(table as *mut CGPDFOperatorTableObj) });
    }
}

pub extern "C" fn cg_pdf_scanner_create(
    cs: *const c_void,
    table: *const c_void,
    info: *mut c_void,
) -> *mut c_void {
    Box::into_raw(Box::new(CGPDFScannerObj {
        magic: CGPDF_SCANNER_MAGIC,
        content_stream: cs as usize,
        table: table as usize,
        info: info as usize,
    })) as *mut c_void
}

pub extern "C" fn cg_pdf_scanner_scan(_scanner: *mut c_void) -> bool { true }
pub extern "C" fn cg_pdf_scanner_pop_boolean(_s: *mut c_void, out: *mut bool) -> bool {
    if !out.is_null() { unsafe { *out = false; } }
    false
}
pub extern "C" fn cg_pdf_scanner_pop_integer(_s: *mut c_void, out: *mut isize) -> bool {
    if !out.is_null() { unsafe { *out = 0; } }
    false
}
pub extern "C" fn cg_pdf_scanner_pop_number(_s: *mut c_void, out: *mut f64) -> bool {
    if !out.is_null() { unsafe { *out = 0.0; } }
    false
}
pub extern "C" fn cg_pdf_scanner_pop_ptr(_s: *mut c_void, out: *mut *mut c_void) -> bool {
    if !out.is_null() { unsafe { *out = std::ptr::null_mut(); } }
    false
}
pub extern "C" fn cg_pdf_scanner_release(scanner: *mut c_void) {
    if (scanner as usize) > 0x1000 && unsafe { *(scanner as *const u64) } == CGPDF_SCANNER_MAGIC {
        drop(unsafe { Box::from_raw(scanner as *mut CGPDFScannerObj) });
    }
}

pub extern "C" fn cg_pdf_dictionary_get_count(dict: *const c_void) -> usize {
    if (dict as usize) > 0x1000 && unsafe { *(dict as *const u64) } == CGPDF_DICT_MAGIC {
        unsafe { (*(dict as *const CGPDFDictionaryObj)).entries.len() }
    } else {
        0
    }
}

pub extern "C" fn cg_pdf_dictionary_apply_function(
    dict: *const c_void,
    func: Option<extern "C" fn(*const c_char, *const c_void, *mut c_void)>,
    info: *mut c_void,
) {
    let Some(f) = func else { return; };
    if (dict as usize) > 0x1000 && unsafe { *(dict as *const u64) } == CGPDF_DICT_MAGIC {
        let d = unsafe { &*(dict as *const CGPDFDictionaryObj) };
        for (k, v) in &d.entries {
            f(k.as_ptr(), *v as *const c_void, info);
        }
    }
}

pub extern "C" fn cg_pdf_array_get_count(arr: *const c_void) -> usize {
    if (arr as usize) > 0x1000 && unsafe { *(arr as *const u64) } == CGPDF_ARRAY_MAGIC {
        unsafe { (*(arr as *const CGPDFArrayObj)).items.len() }
    } else {
        0
    }
}

pub extern "C" fn cg_pdf_array_get_object(
    arr: *const c_void,
    index: usize,
    value: *mut *const c_void,
) -> bool {
    if (arr as usize) > 0x1000 && unsafe { *(arr as *const u64) } == CGPDF_ARRAY_MAGIC {
        let a = unsafe { &*(arr as *const CGPDFArrayObj) };
        if let Some(&v) = a.items.get(index) {
            if !value.is_null() {
                unsafe { *value = v as *const c_void; }
            }
            return true;
        }
    }
    false
}

pub extern "C" fn cg_pdf_object_get_type(obj: *const c_void) -> i32 {
    if (obj as usize) <= 0x1000 {
        return 1; // kCGPDFObjectTypeNull
    }
    match unsafe { *(obj as *const u64) } {
        CGPDF_STRING_MAGIC => 6,
        CGPDF_ARRAY_MAGIC => 7,
        CGPDF_DICT_MAGIC => 8,
        CGPDF_STREAM_MAGIC => 9,
        _ => 1,
    }
}

pub extern "C" fn cg_pdf_object_get_value(
    obj: *const c_void,
    obj_type: i32,
    value: *mut c_void,
) -> bool {
    if cg_pdf_object_get_type(obj) != obj_type || value.is_null() {
        return false;
    }
    unsafe { *(value as *mut *const c_void) = obj; }
    true
}

pub extern "C" fn cg_pdf_stream_get_dictionary(stream: *const c_void) -> *mut c_void {
    if (stream as usize) > 0x1000 && unsafe { *(stream as *const u64) } == CGPDF_STREAM_MAGIC {
        unsafe { (*(stream as *const CGPDFStreamObj)).dict_ptr as *mut c_void }
    } else {
        std::ptr::null_mut()
    }
}

pub extern "C" fn cg_pdf_stream_copy_data(
    stream: *const c_void,
    format: *mut i32,
) -> *mut c_void {
    if !format.is_null() {
        unsafe { *format = 0; } // CGPDFDataFormatRaw
    }
    if (stream as usize) > 0x1000 && unsafe { *(stream as *const u64) } == CGPDF_STREAM_MAGIC {
        let s = unsafe { &*(stream as *const CGPDFStreamObj) };
        cf_data_create(std::ptr::null(), s.data.as_ptr(), s.data.len() as isize)
    } else {
        cf_data_create(std::ptr::null(), std::ptr::null(), 0)
    }
}

pub extern "C" fn cg_pdf_string_get_length(s: *const c_void) -> usize {
    if (s as usize) > 0x1000 && unsafe { *(s as *const u64) } == CGPDF_STRING_MAGIC {
        unsafe { (*(s as *const CGPDFStringObj)).bytes.len() }
    } else {
        0
    }
}

pub extern "C" fn cg_pdf_string_get_byte_ptr(s: *const c_void) -> *const u8 {
    if (s as usize) > 0x1000 && unsafe { *(s as *const u64) } == CGPDF_STRING_MAGIC {
        unsafe { (*(s as *const CGPDFStringObj)).bytes.as_ptr() }
    } else {
        std::ptr::null()
    }
}

pub extern "C" fn cg_pdf_string_copy_text_string(s: *const c_void) -> *mut c_void {
    let text = if (s as usize) > 0x1000 && unsafe { *(s as *const u64) } == CGPDF_STRING_MAGIC {
        let bytes = unsafe { &(*(s as *const CGPDFStringObj)).bytes };
        String::from_utf8_lossy(bytes).into_owned()
    } else {
        String::new()
    };
    let cs = CString::new(text).unwrap_or_else(|_| CString::new("").unwrap());
    cf_string_create_with_cstr(std::ptr::null(), cs.as_ptr(), 0x0800_0100)
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let entries: &[(&'static str, usize)] = &[
        ("_CGPDFDocumentCreateWithProvider", cg_pdf_document_create_with_provider as *const () as usize),
        ("_CGPDFDocumentCreateWithURL", cg_pdf_document_create_with_url as *const () as usize),
        ("_CGPDFDocumentGetNumberOfPages", cg_pdf_document_get_number_of_pages as *const () as usize),
        ("_CGPDFDocumentGetPage", cg_pdf_document_get_page as *const () as usize),
        ("_CGPDFDocumentIsUnlocked", cg_pdf_document_is_unlocked as *const () as usize),
        ("_CGPDFDocumentRelease", cg_pdf_document_release as *const () as usize),
        ("_CGPDFPageGetBoxRect", cg_pdf_page_get_box_rect as *const () as usize),
        ("_CGPDFPageGetDictionary", cg_pdf_page_get_dictionary as *const () as usize),
        ("_CGPDFPageGetDocument", cg_pdf_page_get_document as *const () as usize),
        ("_CGPDFPageGetPageNumber", cg_pdf_page_get_page_number as *const () as usize),
        ("_CGPDFPageGetRotationAngle", cg_pdf_page_get_rotation_angle as *const () as usize),
        ("_CGPDFPageRetain", cg_pdf_page_retain as *const () as usize),
        ("_CGPDFPageRelease", cg_pdf_page_release as *const () as usize),
        ("_CGPDFContextCreate", cg_pdf_context_create as *const () as usize),
        ("_CGPDFContextBeginPage", cg_pdf_context_begin_page as *const () as usize),
        ("_CGPDFContextEndPage", cg_pdf_context_end_page as *const () as usize),
        ("_CGPDFContextClose", cg_pdf_context_close as *const () as usize),
        ("_CGPDFContentStreamCreateWithPage", cg_pdf_content_stream_create_with_page as *const () as usize),
        ("_CGPDFContentStreamCreateWithStream", cg_pdf_content_stream_create_with_stream as *const () as usize),
        ("_CGPDFContentStreamRelease", cg_pdf_content_stream_release as *const () as usize),
        ("_CGPDFOperatorTableCreate", cg_pdf_operator_table_create as *const () as usize),
        ("_CGPDFOperatorTableSetCallback", cg_pdf_operator_table_set_callback as *const () as usize),
        ("_CGPDFOperatorTableRelease", cg_pdf_operator_table_release as *const () as usize),
        ("_CGPDFScannerCreate", cg_pdf_scanner_create as *const () as usize),
        ("_CGPDFScannerScan", cg_pdf_scanner_scan as *const () as usize),
        ("_CGPDFScannerPopArray", cg_pdf_scanner_pop_ptr as *const () as usize),
        ("_CGPDFScannerPopBoolean", cg_pdf_scanner_pop_boolean as *const () as usize),
        ("_CGPDFScannerPopInteger", cg_pdf_scanner_pop_integer as *const () as usize),
        ("_CGPDFScannerPopName", cg_pdf_scanner_pop_ptr as *const () as usize),
        ("_CGPDFScannerPopNumber", cg_pdf_scanner_pop_number as *const () as usize),
        ("_CGPDFScannerPopObject", cg_pdf_scanner_pop_ptr as *const () as usize),
        ("_CGPDFScannerPopString", cg_pdf_scanner_pop_ptr as *const () as usize),
        ("_CGPDFScannerRelease", cg_pdf_scanner_release as *const () as usize),
        ("_CGPDFDictionaryGetCount", cg_pdf_dictionary_get_count as *const () as usize),
        ("_CGPDFDictionaryApplyFunction", cg_pdf_dictionary_apply_function as *const () as usize),
        ("_CGPDFArrayGetCount", cg_pdf_array_get_count as *const () as usize),
        ("_CGPDFArrayGetObject", cg_pdf_array_get_object as *const () as usize),
        ("_CGPDFObjectGetType", cg_pdf_object_get_type as *const () as usize),
        ("_CGPDFObjectGetValue", cg_pdf_object_get_value as *const () as usize),
        ("_CGPDFStreamGetDictionary", cg_pdf_stream_get_dictionary as *const () as usize),
        ("_CGPDFStreamCopyData", cg_pdf_stream_copy_data as *const () as usize),
        ("_CGPDFStringGetLength", cg_pdf_string_get_length as *const () as usize),
        ("_CGPDFStringGetBytePtr", cg_pdf_string_get_byte_ptr as *const () as usize),
        ("_CGPDFStringCopyTextString", cg_pdf_string_copy_text_string as *const () as usize),
    ];
    for &(k, v) in entries {
        syms.insert(k, v);
    }
}
