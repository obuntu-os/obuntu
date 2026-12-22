//! Vision (`VNImageRequestHandler`, `VNSequenceRequestHandler`, `VNDetectBarcodesRequest`,
//! `VNRecognizeTextRequest`, `VNBarcodeObservation`, `VNRecognizedTextObservation`,
//! `VNRecognizedText`, `VNRequest`, `VNObservation`) backed by `libzbar.so.0` and
//! `libtesseract.so.5` via `dlopen`.

use super::coreimage;
use super::dl::{cs, cstr};
use super::objc_util::{self as ou, States};
use crate::frameworks::corefoundation::cf::{bridge, CFTypeRef};
use crate::frameworks::coregraphics::cg::{
    geom::{CGPoint, CGRect, CGSize},
    image as cgimg,
};
use crate::frameworks::services::constant_str;
use std::ffi::{c_char, c_int, c_uint, c_ulong, c_void};

// ------------------------------------------------------------------ ZBar (libzbar.so.0)

const ZBAR_FOURCC_Y800: c_ulong = (b'Y' as c_ulong)
    | ((b'8' as c_ulong) << 8)
    | ((b'0' as c_ulong) << 16)
    | ((b'0' as c_ulong) << 24);

dyn_lib! { ZBar, ["libzbar.so.0", "libzbar.so"], {
    fn zbar_image_scanner_create() -> *mut c_void;
    fn zbar_image_scanner_destroy(*mut c_void);
    fn zbar_image_scanner_set_config(*mut c_void, c_int, c_int, c_int) -> c_int;
    fn zbar_image_create() -> *mut c_void;
    fn zbar_image_destroy(*mut c_void);
    fn zbar_image_set_format(*mut c_void, c_ulong);
    fn zbar_image_set_size(*mut c_void, c_uint, c_uint);
    fn zbar_image_set_data(*mut c_void, *const c_void, c_ulong, Option<unsafe extern "C" fn(*mut c_void)>);
    fn zbar_scan_image(*mut c_void, *mut c_void) -> c_int;
    fn zbar_image_first_symbol(*mut c_void) -> *const c_void;
    fn zbar_symbol_next(*const c_void) -> *const c_void;
    fn zbar_symbol_get_type(*const c_void) -> c_int;
    fn zbar_symbol_get_data(*const c_void) -> *const c_char;
    fn zbar_symbol_get_data_length(*const c_void) -> c_uint;
    fn zbar_symbol_get_quality(*const c_void) -> c_int;
    fn zbar_symbol_get_loc_size(*const c_void) -> c_uint;
    fn zbar_symbol_get_loc_x(*const c_void, c_uint) -> c_int;
    fn zbar_symbol_get_loc_y(*const c_void, c_uint) -> c_int;
} }

fn map_zbar_symbology(ty: c_int) -> Option<&'static str> {
    Some(match ty {
        8 => "VNBarcodeSymbologyEAN8",
        9 => "VNBarcodeSymbologyUPCE",
        10 | 12 | 13 | 14 => "VNBarcodeSymbologyEAN13",
        25 => "VNBarcodeSymbologyI2of5",
        34 | 35 => "VNBarcodeSymbologyGS1DataBar",
        38 => "VNBarcodeSymbologyCodabar",
        39 => "VNBarcodeSymbologyCode39",
        57 => "VNBarcodeSymbologyPDF417",
        64 | 80 => "VNBarcodeSymbologyQR",
        93 => "VNBarcodeSymbologyCode93",
        128 => "VNBarcodeSymbologyCode128",
        _ => return None,
    })
}

#[derive(Clone, Debug)]
pub struct BarcodeHit {
    pub symbology: &'static str,
    pub payload: String,
    pub raw_bytes: Vec<u8>,
    pub confidence: f32,
    pub norm_bbox: CGRect, // bottom-left normalized [0..1]
    pub corners: [CGPoint; 4], // topLeft, topRight, bottomRight, bottomLeft
}

pub fn scan_zbar_rgba(w: u32, h: u32, rgba: &[u8]) -> Vec<BarcodeHit> {
    let Some(z) = ZBar::get() else {
        return Vec::new();
    };
    if w == 0 || h == 0 || rgba.len() < (w as usize) * (h as usize) * 4 {
        return Vec::new();
    }
    let npix = (w as usize) * (h as usize);
    let mut gray = Vec::with_capacity(npix);
    for px in rgba[..npix * 4].chunks_exact(4) {
        let y = ((77 * px[0] as u32 + 150 * px[1] as u32 + 29 * px[2] as u32) >> 8) as u8;
        gray.push(y);
    }
    let mut out = Vec::new();
    unsafe {
        let scanner = (z.zbar_image_scanner_create)();
        if scanner.is_null() {
            return out;
        }
        // ZBAR_NONE = 0, ZBAR_CFG_ENABLE = 0 -> enable all supported symbologies
        (z.zbar_image_scanner_set_config)(scanner, 0, 0, 1);
        let img = (z.zbar_image_create)();
        if !img.is_null() {
            (z.zbar_image_set_format)(img, ZBAR_FOURCC_Y800);
            (z.zbar_image_set_size)(img, w, h);
            (z.zbar_image_set_data)(img, gray.as_ptr() as *const c_void, gray.len() as c_ulong, None);
            let n = (z.zbar_scan_image)(scanner, img);
            if n > 0 {
                let mut sym = (z.zbar_image_first_symbol)(img);
                while !sym.is_null() {
                    let ty = (z.zbar_symbol_get_type)(sym);
                    if let Some(vn_sym) = map_zbar_symbology(ty) {
                        let dptr = (z.zbar_symbol_get_data)(sym);
                        let dlen = (z.zbar_symbol_get_data_length)(sym) as usize;
                        let raw_bytes = if dptr.is_null() || dlen == 0 {
                            Vec::new()
                        } else {
                            std::slice::from_raw_parts(dptr as *const u8, dlen).to_vec()
                        };
                        let payload = String::from_utf8_lossy(&raw_bytes).into_owned();
                        let qual = (z.zbar_symbol_get_quality)(sym);
                        let confidence = if qual <= 0 { 0.8 } else { (1.0 - 1.0 / (1.0 + qual as f32 * 0.25)).clamp(0.5, 1.0) };

                        let nloc = (z.zbar_symbol_get_loc_size)(sym);
                        let (mut min_x, mut min_y, mut max_x, mut max_y) = (w as i32, h as i32, 0i32, 0i32);
                        let mut pts = Vec::new();
                        for i in 0..nloc {
                            let px = (z.zbar_symbol_get_loc_x)(sym, i);
                            let py = (z.zbar_symbol_get_loc_y)(sym, i);
                            min_x = min_x.min(px);
                            min_y = min_y.min(py);
                            max_x = max_x.max(px);
                            max_y = max_y.max(py);
                            pts.push(CGPoint {
                                x: (px as f64 / w as f64).clamp(0.0, 1.0),
                                y: (1.0 - py as f64 / h as f64).clamp(0.0, 1.0),
                            });
                        }
                        let norm_bbox = if nloc > 0 && max_x >= min_x && max_y >= min_y {
                            let nx = (min_x as f64 / w as f64).clamp(0.0, 1.0);
                            let nw = (((max_x - min_x).max(1)) as f64 / w as f64).clamp(0.0, 1.0 - nx);
                            let ny_bot = (1.0 - (max_y as f64 / h as f64)).clamp(0.0, 1.0);
                            let nh = (((max_y - min_y).max(1)) as f64 / h as f64).clamp(0.0, 1.0 - ny_bot);
                            CGRect { origin: CGPoint { x: nx, y: ny_bot }, size: CGSize { width: nw, height: nh } }
                        } else {
                            CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 1.0, height: 1.0 } }
                        };
                        let corners = [
                            CGPoint { x: norm_bbox.origin.x, y: norm_bbox.origin.y + norm_bbox.size.height },
                            CGPoint {
                                x: norm_bbox.origin.x + norm_bbox.size.width,
                                y: norm_bbox.origin.y + norm_bbox.size.height,
                            },
                            CGPoint { x: norm_bbox.origin.x + norm_bbox.size.width, y: norm_bbox.origin.y },
                            CGPoint { x: norm_bbox.origin.x, y: norm_bbox.origin.y },
                        ];
                        out.push(BarcodeHit { symbology: vn_sym, payload, raw_bytes, confidence, norm_bbox, corners });
                    }
                    sym = (z.zbar_symbol_next)(sym);
                }
            }
            (z.zbar_image_destroy)(img);
        }
        (z.zbar_image_scanner_destroy)(scanner);
    }
    out
}

// ------------------------------------------------------------------ Tesseract (libtesseract.so.5)

const RIL_TEXTLINE: c_int = 2;

dyn_lib! { Tess, ["libtesseract.so.5", "libtesseract.so"], {
    fn TessBaseAPICreate() -> *mut c_void;
    fn TessBaseAPIDelete(*mut c_void);
    fn TessBaseAPIEnd(*mut c_void);
    fn TessBaseAPIInit3(*mut c_void, *const c_char, *const c_char) -> c_int;
    fn TessBaseAPISetImage(*mut c_void, *const u8, c_int, c_int, c_int, c_int);
    fn TessBaseAPISetSourceResolution(*mut c_void, c_int);
    fn TessBaseAPIRecognize(*mut c_void, *mut c_void) -> c_int;
    fn TessBaseAPIGetIterator(*mut c_void) -> *mut c_void;
    fn TessBaseAPIGetUTF8Text(*mut c_void) -> *mut c_char;
    fn TessBaseAPIMeanTextConf(*mut c_void) -> c_int;
    fn TessDeleteText(*mut c_char);
    fn TessResultIteratorDelete(*mut c_void);
    fn TessResultIteratorNext(*mut c_void, c_int) -> c_int;
    fn TessResultIteratorGetUTF8Text(*mut c_void, c_int) -> *mut c_char;
    fn TessResultIteratorConfidence(*mut c_void, c_int) -> f32;
    fn TessResultIteratorGetPageIteratorConst(*mut c_void) -> *const c_void;
    fn TessPageIteratorBoundingBox(*const c_void, c_int, *mut c_int, *mut c_int, *mut c_int, *mut c_int) -> c_int;
} }

fn find_tessdata_dir() -> Option<std::path::PathBuf> {
    if let Ok(env_p) = std::env::var("TESSDATA_PREFIX") {
        let p = std::path::PathBuf::from(&env_p);
        if p.is_dir() {
            return Some(p);
        }
    }
    for cand in [
        "/usr/share/tesseract-ocr/5/tessdata",
        "/usr/share/tesseract-ocr/4.00/tessdata",
        "/usr/share/tessdata",
    ] {
        let p = std::path::Path::new(cand);
        if p.is_dir() {
            return Some(p.to_path_buf());
        }
    }
    if let Ok(rd) = std::fs::read_dir("/usr/share/tesseract-ocr") {
        for ent in rd.flatten() {
            let sub = ent.path().join("tessdata");
            if sub.is_dir() {
                return Some(sub);
            }
        }
    }
    None
}

fn map_bcp47_to_tess(tag: &str) -> &'static str {
    let low = tag.to_ascii_lowercase();
    if low.starts_with("zh-hant") || low.starts_with("zh_tw") || low.starts_with("zh_hk") {
        return "chi_tra";
    }
    if low.starts_with("zh") {
        return "chi_sim";
    }
    match low.split(['-', '_']).next().unwrap_or("en") {
        "en" | "eng" => "eng",
        "de" | "deu" => "deu",
        "fr" | "fra" => "fra",
        "es" | "spa" => "spa",
        "it" | "ita" => "ita",
        "pt" | "por" => "por",
        "ru" | "rus" => "rus",
        "ja" | "jpn" => "jpn",
        "ko" | "kor" => "kor",
        "nl" | "nld" => "nld",
        "pl" | "pol" => "pol",
        "ar" | "ara" => "ara",
        _ => "eng",
    }
}

fn installed_bcp47_languages() -> Vec<&'static str> {
    let Some(dir) = find_tessdata_dir() else {
        return vec!["en-US"];
    };
    let mut out = Vec::new();
    let pairs = [
        ("eng", "en-US"),
        ("deu", "de-DE"),
        ("fra", "fr-FR"),
        ("spa", "es-ES"),
        ("ita", "it-IT"),
        ("por", "pt-BR"),
        ("rus", "ru-RU"),
        ("chi_sim", "zh-Hans"),
        ("chi_tra", "zh-Hant"),
        ("jpn", "ja-JP"),
        ("kor", "ko-KR"),
    ];
    for (tcode, bcp) in pairs {
        if dir.join(format!("{tcode}.traineddata")).is_file() {
            out.push(bcp);
        }
    }
    if out.is_empty() {
        out.push("en-US");
    }
    out
}

#[derive(Clone, Debug)]
pub struct TextHit {
    pub text: String,
    pub confidence: f32,
    pub norm_bbox: CGRect,
}

pub fn scan_tesseract_rgba(w: u32, h: u32, rgba: &[u8], tess_lang: &str) -> Vec<TextHit> {
    let Some(t) = Tess::get() else {
        return Vec::new();
    };
    let Some(datadir) = find_tessdata_dir() else {
        return Vec::new();
    };
    if w == 0 || h == 0 || rgba.len() < (w as usize) * (h as usize) * 4 {
        return Vec::new();
    }
    let lang = if datadir.join(format!("{tess_lang}.traineddata")).is_file() {
        tess_lang
    } else if datadir.join("eng.traineddata").is_file() {
        "eng"
    } else {
        return Vec::new();
    };
    let mut out = Vec::new();
    unsafe {
        let api = (t.TessBaseAPICreate)();
        if api.is_null() {
            return out;
        }
        let dp = cs(&datadir.to_string_lossy());
        let lg = cs(lang);
        if (t.TessBaseAPIInit3)(api, dp.as_ptr(), lg.as_ptr()) == 0 {
            (t.TessBaseAPISetImage)(api, rgba.as_ptr(), w as c_int, h as c_int, 4, (w * 4) as c_int);
            (t.TessBaseAPISetSourceResolution)(api, 150);
            if (t.TessBaseAPIRecognize)(api, std::ptr::null_mut()) == 0 {
                let rit = (t.TessBaseAPIGetIterator)(api);
                if !rit.is_null() {
                    let pit = (t.TessResultIteratorGetPageIteratorConst)(rit);
                    loop {
                        let txt_p = (t.TessResultIteratorGetUTF8Text)(rit, RIL_TEXTLINE);
                        if !txt_p.is_null() {
                            let s = cstr(txt_p).unwrap_or_default();
                            (t.TessDeleteText)(txt_p);
                            let trimmed = s.trim();
                            if !trimmed.is_empty() {
                                let conf = ((t.TessResultIteratorConfidence)(rit, RIL_TEXTLINE) / 100.0).clamp(0.0, 1.0);
                                let (mut l, mut top, mut r, mut bot) = (0, 0, w as c_int, h as c_int);
                                let has_bb = !pit.is_null()
                                    && (t.TessPageIteratorBoundingBox)(pit, RIL_TEXTLINE, &mut l, &mut top, &mut r, &mut bot) != 0;
                                let norm_bbox = if has_bb && r > l && bot > top {
                                    let nx = (l as f64 / w as f64).clamp(0.0, 1.0);
                                    let nw = ((r - l) as f64 / w as f64).clamp(0.0, 1.0 - nx);
                                    let ny = (1.0 - bot as f64 / h as f64).clamp(0.0, 1.0);
                                    let nh = ((bot - top) as f64 / h as f64).clamp(0.0, 1.0 - ny);
                                    CGRect { origin: CGPoint { x: nx, y: ny }, size: CGSize { width: nw, height: nh } }
                                } else {
                                    CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 1.0, height: 1.0 } }
                                };
                                out.push(TextHit { text: trimmed.to_string(), confidence: conf, norm_bbox });
                            }
                        }
                        if (t.TessResultIteratorNext)(rit, RIL_TEXTLINE) == 0 {
                            break;
                        }
                    }
                    (t.TessResultIteratorDelete)(rit);
                }
            }
            (t.TessBaseAPIEnd)(api);
        }
        (t.TessBaseAPIDelete)(api);
    }
    out
}

// ------------------------------------------------------------------ Vision ObjC state & classes

struct ReqState {
    completion: u64, // copied block: void (^)(VNRequest *request, NSError *error)
    results: Vec<u64>,
    roi: CGRect,
    revision: usize,
    prefer_bg: bool,
    // Barcode options
    symbologies: Vec<String>,
    // Text options
    rec_level: i64, // 0 = Accurate, 1 = Fast
    languages: Vec<String>,
    lang_correction: bool,
    min_text_height: f32,
}
impl Default for ReqState {
    fn default() -> Self {
        ReqState {
            completion: 0,
            results: Vec::new(),
            roi: CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 1.0, height: 1.0 } },
            revision: 1,
            prefer_bg: false,
            symbologies: Vec::new(),
            rec_level: 0,
            languages: vec!["en-US".into()],
            lang_correction: true,
            min_text_height: 0.0,
        }
    }
}
static REQUESTS: States<ReqState> = States::new();

struct ObsState {
    uuid: u64,
    confidence: f32,
    bbox: CGRect,
    corners: [CGPoint; 4],
    symbology: String,
    payload: String,
    raw_data: u64,
    candidates: Vec<u64>, // retained VNRecognizedText
}
impl Default for ObsState {
    fn default() -> Self {
        let b = CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 1.0, height: 1.0 } };
        ObsState {
            uuid: 0,
            confidence: 1.0,
            bbox: b,
            corners: [
                CGPoint { x: 0.0, y: 1.0 },
                CGPoint { x: 1.0, y: 1.0 },
                CGPoint { x: 1.0, y: 0.0 },
                CGPoint { x: 0.0, y: 0.0 },
            ],
            symbology: String::new(),
            payload: String::new(),
            raw_data: 0,
            candidates: Vec::new(),
        }
    }
}
static OBSERVATIONS: States<ObsState> = States::new();

struct RecTextState {
    text: String,
    confidence: f32,
    bbox: CGRect,
}
impl Default for RecTextState {
    fn default() -> Self {
        RecTextState {
            text: String::new(),
            confidence: 0.0,
            bbox: CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 0.0, height: 0.0 } },
        }
    }
}
static REC_TEXTS: States<RecTextState> = States::new();

#[derive(Default)]
struct HandlerState {
    w: u32,
    h: u32,
    rgba: Vec<u8>,
}
static HANDLERS: States<HandlerState> = States::new();

// ------------------------------------------------------------------ Request & Observation methods

unsafe extern "C" fn req_init(this: u64, _s: u64) -> u64 {
    let _ = REQUESTS.of(this);
    this
}
unsafe extern "C" fn req_init_cb(this: u64, _s: u64, cb: u64) -> u64 {
    ou::lock(&REQUESTS.of(this)).completion = ou::copy_block(cb);
    this
}
unsafe extern "C" fn req_results(this: u64, _s: u64) -> u64 {
    let r = ou::lock(&REQUESTS.of(this)).results.clone();
    ou::ns_array(&r)
}
unsafe extern "C" fn req_completion(this: u64, _s: u64) -> u64 {
    ou::lock(&REQUESTS.of(this)).completion
}
unsafe extern "C" fn req_revision(this: u64, _s: u64) -> usize {
    ou::lock(&REQUESTS.of(this)).revision
}
unsafe extern "C" fn req_set_revision(this: u64, _s: u64, r: usize) {
    ou::lock(&REQUESTS.of(this)).revision = r;
}
unsafe extern "C" fn req_cancel(_this: u64, _s: u64) {}
unsafe extern "C" fn req_prefer_bg(this: u64, _s: u64) -> u8 {
    u8::from(ou::lock(&REQUESTS.of(this)).prefer_bg)
}
unsafe extern "C" fn req_set_prefer_bg(this: u64, _s: u64, b: u8) {
    ou::lock(&REQUESTS.of(this)).prefer_bg = b != 0;
}
unsafe extern "C" fn req_roi(this: u64, _s: u64) -> CGRect {
    ou::lock(&REQUESTS.of(this)).roi
}
unsafe extern "C" fn req_set_roi(this: u64, _s: u64, r: CGRect) {
    ou::lock(&REQUESTS.of(this)).roi = r;
}

unsafe extern "C" fn bc_supported_syms(_c: u64, _s: u64) -> u64 {
    let syms = [
        "VNBarcodeSymbologyQR",
        "VNBarcodeSymbologyEAN13",
        "VNBarcodeSymbologyEAN8",
        "VNBarcodeSymbologyUPCE",
        "VNBarcodeSymbologyCode128",
        "VNBarcodeSymbologyCode39",
        "VNBarcodeSymbologyCode93",
        "VNBarcodeSymbologyI2of5",
        "VNBarcodeSymbologyPDF417",
    ];
    let v: Vec<u64> = syms.iter().map(|s| ou::ns(s)).collect();
    ou::ns_array(&v)
}
unsafe extern "C" fn bc_syms_inst(this: u64, _s: u64) -> u64 {
    let list = ou::lock(&REQUESTS.of(this)).symbologies.clone();
    if list.is_empty() {
        return unsafe { bc_supported_syms(0, 0) };
    }
    let v: Vec<u64> = list.iter().map(|s| ou::ns(s)).collect();
    ou::ns_array(&v)
}
unsafe extern "C" fn bc_set_syms(this: u64, _s: u64, arr: u64) {
    let v: Vec<String> = ou::array_items(arr).into_iter().map(ou::text).filter(|s| !s.is_empty()).collect();
    ou::lock(&REQUESTS.of(this)).symbologies = v;
}

unsafe extern "C" fn txt_sup_langs(_c: u64, _s: u64, _lvl: i64, _rev: usize, _err: *mut u64) -> u64 {
    let v: Vec<u64> = installed_bcp47_languages().into_iter().map(ou::ns).collect();
    ou::ns_array(&v)
}
unsafe extern "C" fn txt_sup_langs_inst(this: u64, _s: u64, err: *mut u64) -> u64 {
    let lvl = ou::lock(&REQUESTS.of(this)).rec_level;
    unsafe { txt_sup_langs(0, 0, lvl, 1, err) }
}
unsafe extern "C" fn txt_level(this: u64, _s: u64) -> i64 {
    ou::lock(&REQUESTS.of(this)).rec_level
}
unsafe extern "C" fn txt_set_level(this: u64, _s: u64, l: i64) {
    ou::lock(&REQUESTS.of(this)).rec_level = l;
}
unsafe extern "C" fn txt_langs(this: u64, _s: u64) -> u64 {
    let v: Vec<u64> = ou::lock(&REQUESTS.of(this)).languages.iter().map(|s| ou::ns(s)).collect();
    ou::ns_array(&v)
}
unsafe extern "C" fn txt_set_langs(this: u64, _s: u64, arr: u64) {
    let v: Vec<String> = ou::array_items(arr).into_iter().map(ou::text).filter(|s| !s.is_empty()).collect();
    if !v.is_empty() {
        ou::lock(&REQUESTS.of(this)).languages = v;
    }
}
unsafe extern "C" fn txt_corr(this: u64, _s: u64) -> u8 {
    u8::from(ou::lock(&REQUESTS.of(this)).lang_correction)
}
unsafe extern "C" fn txt_set_corr(this: u64, _s: u64, b: u8) {
    ou::lock(&REQUESTS.of(this)).lang_correction = b != 0;
}
unsafe extern "C" fn txt_min_h(this: u64, _s: u64) -> f32 {
    ou::lock(&REQUESTS.of(this)).min_text_height
}
unsafe extern "C" fn txt_set_min_h(this: u64, _s: u64, h: f32) {
    ou::lock(&REQUESTS.of(this)).min_text_height = h;
}
unsafe extern "C" fn req_dealloc(this: u64, _s: u64) {
    if let Some(st) = REQUESTS.remove(this) {
        let mut g = ou::lock(&st);
        ou::release_block(g.completion);
        for o in g.results.drain(..) {
            ou::release(o);
        }
    }
}

unsafe extern "C" fn obs_uuid(this: u64, _s: u64) -> u64 {
    let st = OBSERVATIONS.of(this);
    let mut g = ou::lock(&st);
    if g.uuid == 0 {
        g.uuid = ou::retain(ou::alloc_init("NSUUID"));
    }
    g.uuid
}
unsafe extern "C" fn obs_conf(this: u64, _s: u64) -> f32 {
    ou::lock(&OBSERVATIONS.of(this)).confidence
}
unsafe extern "C" fn obs_bbox(this: u64, _s: u64) -> CGRect {
    ou::lock(&OBSERVATIONS.of(this)).bbox
}
unsafe extern "C" fn obs_tl(this: u64, _s: u64) -> CGPoint { ou::lock(&OBSERVATIONS.of(this)).corners[0] }
unsafe extern "C" fn obs_tr(this: u64, _s: u64) -> CGPoint { ou::lock(&OBSERVATIONS.of(this)).corners[1] }
unsafe extern "C" fn obs_br(this: u64, _s: u64) -> CGPoint { ou::lock(&OBSERVATIONS.of(this)).corners[2] }
unsafe extern "C" fn obs_bl(this: u64, _s: u64) -> CGPoint { ou::lock(&OBSERVATIONS.of(this)).corners[3] }
unsafe extern "C" fn obs_symbology(this: u64, _s: u64) -> u64 {
    ou::ns(&ou::lock(&OBSERVATIONS.of(this)).symbology)
}
unsafe extern "C" fn obs_payload_str(this: u64, _s: u64) -> u64 {
    ou::ns(&ou::lock(&OBSERVATIONS.of(this)).payload)
}
unsafe extern "C" fn obs_payload_data(this: u64, _s: u64) -> u64 {
    ou::lock(&OBSERVATIONS.of(this)).raw_data
}
unsafe extern "C" fn obs_top_candidates(this: u64, _s: u64, max_n: usize) -> u64 {
    let c = ou::lock(&OBSERVATIONS.of(this)).candidates.clone();
    let take = max_n.min(c.len());
    ou::ns_array(&c[..take])
}
unsafe extern "C" fn obs_dealloc(this: u64, _s: u64) {
    if let Some(st) = OBSERVATIONS.remove(this) {
        let mut g = ou::lock(&st);
        ou::release(g.uuid);
        ou::release(g.raw_data);
        for c in g.candidates.drain(..) {
            ou::release(c);
        }
    }
}

unsafe extern "C" fn rt_string(this: u64, _s: u64) -> u64 {
    ou::ns(&ou::lock(&REC_TEXTS.of(this)).text)
}
unsafe extern "C" fn rt_conf(this: u64, _s: u64) -> f32 {
    ou::lock(&REC_TEXTS.of(this)).confidence
}
unsafe extern "C" fn rt_bbox_range(this: u64, _s: u64, _loc: usize, _len: usize, _err: *mut u64) -> u64 {
    let bbox = ou::lock(&REC_TEXTS.of(this)).bbox;
    let o = ou::new_inst("VNRectangleObservation");
    ou::lock(&OBSERVATIONS.of(o)).bbox = bbox;
    o
}

// ------------------------------------------------------------------ VNImageRequestHandler & Sequence

fn crop_roi(w: u32, h: u32, rgba: &[u8], roi: CGRect) -> (u32, u32, Vec<u8>, CGRect) {
    let rx = roi.origin.x.clamp(0.0, 1.0);
    let ry = roi.origin.y.clamp(0.0, 1.0);
    let rw = roi.size.width.clamp(0.0, 1.0 - rx);
    let rh = roi.size.height.clamp(0.0, 1.0 - ry);
    if (rx == 0.0 && ry == 0.0 && rw >= 0.999 && rh >= 0.999) || rw <= 0.0 || rh <= 0.0 {
        return (
            w,
            h,
            rgba.to_vec(),
            CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 1.0, height: 1.0 } },
        );
    }
    let px0 = ((rx * w as f64).floor() as usize).min(w as usize - 1);
    let pw = ((rw * w as f64).ceil() as usize).clamp(1, w as usize - px0);
    // Normalized bottom-left `ry..ry+rh` -> top-down rows `(1 - ry - rh)*h .. (1 - ry)*h`
    let py0 = (((1.0 - ry - rh).max(0.0) * h as f64).floor() as usize).min(h as usize - 1);
    let ph = ((rh * h as f64).ceil() as usize).clamp(1, h as usize - py0);
    let mut sub = Vec::with_capacity(pw * ph * 4);
    for y in py0..py0 + ph {
        let start = (y * w as usize + px0) * 4;
        sub.extend_from_slice(&rgba[start..start + pw * 4]);
    }
    (
        pw as u32,
        ph as u32,
        sub,
        CGRect { origin: CGPoint { x: rx, y: ry }, size: CGSize { width: rw, height: rh } },
    )
}

fn uncrop_bbox(b: CGRect, roi: CGRect) -> CGRect {
    CGRect {
        origin: CGPoint {
            x: roi.origin.x + b.origin.x * roi.size.width,
            y: roi.origin.y + b.origin.y * roi.size.height,
        },
        size: CGSize {
            width: b.size.width * roi.size.width,
            height: b.size.height * roi.size.height,
        },
    }
}

fn execute_requests(w: u32, h: u32, rgba: &[u8], reqs: u64, err_out: *mut u64) -> u8 {
    if w == 0 || h == 0 || rgba.len() < (w as usize) * (h as usize) * 4 {
        ou::set_error(err_out, "com.apple.Vision", 14, "VNImageRequestHandler has no valid image data");
        return 0;
    }
    let items = ou::array_items(reqs);
    let cls_bc = ou::cls("VNDetectBarcodesRequest");
    let cls_tx = ou::cls("VNRecognizeTextRequest");

    for req in items {
        let is_bc = ou::send(req, "isKindOfClass:", &[cls_bc]) & 0xff != 0;
        let is_tx = ou::send(req, "isKindOfClass:", &[cls_tx]) & 0xff != 0;
        let (roi, sym_filter, langs, min_h, completion) = {
            let st = REQUESTS.of(req);
            let mut g = ou::lock(&st);
            for old in g.results.drain(..) {
                ou::release(old);
            }
            (g.roi, g.symbologies.clone(), g.languages.clone(), g.min_text_height, g.completion)
        };
        let (cw, ch, crgba, croi) = crop_roi(w, h, rgba, roi);
        if is_bc {
            if ZBar::get().is_none() {
                let err = ou::make_error("com.apple.Vision", 9, "libzbar.so.0 is not installed");
                if !err_out.is_null() {
                    unsafe { *err_out = err };
                }
                if completion != 0 {
                    ou::call_block(completion, &[req, err]);
                }
                return 0;
            }
            let hits = scan_zbar_rgba(cw, ch, &crgba);
            let mut results = Vec::new();
            for hit in hits {
                if !sym_filter.is_empty() && !sym_filter.iter().any(|s| s == hit.symbology) {
                    continue;
                }
                let obs = ou::alloc_init("VNBarcodeObservation");
                let bbox = uncrop_bbox(hit.norm_bbox, croi);
                let raw_d = ou::retain(ou::ns_data(&hit.raw_bytes));
                {
                    let ost = OBSERVATIONS.of(obs);
                    let mut og = ou::lock(&ost);
                    og.confidence = hit.confidence;
                    og.bbox = bbox;
                    og.corners = [
                        CGPoint { x: bbox.origin.x, y: bbox.origin.y + bbox.size.height },
                        CGPoint { x: bbox.origin.x + bbox.size.width, y: bbox.origin.y + bbox.size.height },
                        CGPoint { x: bbox.origin.x + bbox.size.width, y: bbox.origin.y },
                        CGPoint { x: bbox.origin.x, y: bbox.origin.y },
                    ];
                    og.symbology = hit.symbology.to_string();
                    og.payload = hit.payload;
                    og.raw_data = raw_d;
                }
                results.push(obs);
            }
            ou::lock(&REQUESTS.of(req)).results = results;
        } else if is_tx {
            if Tess::get().is_none() {
                let err = ou::make_error("com.apple.Vision", 9, "libtesseract.so.5 is not installed");
                if !err_out.is_null() {
                    unsafe { *err_out = err };
                }
                if completion != 0 {
                    ou::call_block(completion, &[req, err]);
                }
                return 0;
            }
            let mut tlangs: Vec<&str> = langs.iter().map(|l| map_bcp47_to_tess(l)).collect();
            tlangs.dedup();
            let joined = if tlangs.is_empty() { "eng".to_string() } else { tlangs.join("+") };
            let hits = scan_tesseract_rgba(cw, ch, &crgba, &joined);
            let mut results = Vec::new();
            for hit in hits {
                let bbox = uncrop_bbox(hit.norm_bbox, croi);
                if (bbox.size.height as f32) < min_h {
                    continue;
                }
                let rt = ou::alloc_init("VNRecognizedText");
                {
                    let rst = REC_TEXTS.of(rt);
                    let mut rg = ou::lock(&rst);
                    rg.text = hit.text;
                    rg.confidence = hit.confidence;
                    rg.bbox = bbox;
                }
                let obs = ou::alloc_init("VNRecognizedTextObservation");
                {
                    let ost = OBSERVATIONS.of(obs);
                    let mut og = ou::lock(&ost);
                    og.confidence = hit.confidence;
                    og.bbox = bbox;
                    og.corners = [
                        CGPoint { x: bbox.origin.x, y: bbox.origin.y + bbox.size.height },
                        CGPoint { x: bbox.origin.x + bbox.size.width, y: bbox.origin.y + bbox.size.height },
                        CGPoint { x: bbox.origin.x + bbox.size.width, y: bbox.origin.y },
                        CGPoint { x: bbox.origin.x, y: bbox.origin.y },
                    ];
                    og.candidates = vec![rt];
                }
                results.push(obs);
            }
            ou::lock(&REQUESTS.of(req)).results = results;
        }
        if completion != 0 {
            ou::call_block(completion, &[req, 0]);
        }
    }
    1
}

unsafe extern "C" fn hdl_init_cg(this: u64, _s: u64, cg: u64, _opts: u64) -> u64 {
    let Some(im) = cgimg::image_body(cg as CFTypeRef) else {
        ou::release(this);
        return 0;
    };
    let st = HANDLERS.of(this);
    let mut g = ou::lock(&st);
    g.w = im.w;
    g.h = im.h;
    g.rgba = im.rgba.clone();
    this
}
unsafe extern "C" fn hdl_init_cg_ori(this: u64, _s: u64, cg: u64, _ori: u32, opts: u64) -> u64 {
    unsafe { hdl_init_cg(this, 0, cg, opts) }
}

unsafe extern "C" fn hdl_init_cv(this: u64, _s: u64, cvb: u64, _opts: u64) -> u64 {
    let Some((w, h, rgba)) = coreimage::cv_pixel_buffer_to_rgba(cvb as usize) else {
        ou::release(this);
        return 0;
    };
    let st = HANDLERS.of(this);
    let mut g = ou::lock(&st);
    g.w = w;
    g.h = h;
    g.rgba = rgba;
    this
}
unsafe extern "C" fn hdl_init_cv_ori(this: u64, _s: u64, cvb: u64, _ori: u32, opts: u64) -> u64 {
    unsafe { hdl_init_cv(this, 0, cvb, opts) }
}

unsafe extern "C" fn hdl_init_ci(this: u64, _s: u64, ci: u64, _opts: u64) -> u64 {
    let Some((w, h, rgba)) = coreimage::render_ciimage_to_rgba(ci) else {
        ou::release(this);
        return 0;
    };
    let st = HANDLERS.of(this);
    let mut g = ou::lock(&st);
    g.w = w;
    g.h = h;
    g.rgba = rgba;
    this
}
unsafe extern "C" fn hdl_init_ci_ori(this: u64, _s: u64, ci: u64, _ori: u32, opts: u64) -> u64 {
    unsafe { hdl_init_ci(this, 0, ci, opts) }
}

unsafe extern "C" fn hdl_init_data(this: u64, _s: u64, data: u64, _opts: u64) -> u64 {
    let Some(bytes) = ou::data_bytes(data) else {
        ou::release(this);
        return 0;
    };
    let Some((w, h, rgba, _)) = cgimg::decode_encoded(&bytes) else {
        ou::release(this);
        return 0;
    };
    let st = HANDLERS.of(this);
    let mut g = ou::lock(&st);
    g.w = w;
    g.h = h;
    g.rgba = rgba;
    this
}
unsafe extern "C" fn hdl_init_data_ori(this: u64, _s: u64, data: u64, _ori: u32, opts: u64) -> u64 {
    unsafe { hdl_init_data(this, 0, data, opts) }
}

unsafe extern "C" fn hdl_init_url(this: u64, _s: u64, url: u64, _opts: u64) -> u64 {
    let Some(path) = bridge::url_fs_path(url as CFTypeRef) else {
        ou::release(this);
        return 0;
    };
    let Ok(bytes) = std::fs::read(path) else {
        ou::release(this);
        return 0;
    };
    let Some((w, h, rgba, _)) = cgimg::decode_encoded(&bytes) else {
        ou::release(this);
        return 0;
    };
    let st = HANDLERS.of(this);
    let mut g = ou::lock(&st);
    g.w = w;
    g.h = h;
    g.rgba = rgba;
    this
}
unsafe extern "C" fn hdl_init_url_ori(this: u64, _s: u64, url: u64, _ori: u32, opts: u64) -> u64 {
    unsafe { hdl_init_url(this, 0, url, opts) }
}

unsafe extern "C" fn hdl_perform(this: u64, _s: u64, reqs: u64, err: *mut u64) -> u8 {
    let (w, h, rgba) = {
        let st = HANDLERS.of(this);
        let g = ou::lock(&st);
        (g.w, g.h, g.rgba.clone())
    };
    execute_requests(w, h, &rgba, reqs, err)
}
unsafe extern "C" fn hdl_dealloc(this: u64, _s: u64) {
    HANDLERS.remove(this);
}

unsafe extern "C" fn seq_perform_cg(_this: u64, _s: u64, reqs: u64, cg: u64, err: *mut u64) -> u8 {
    let Some(im) = cgimg::image_body(cg as CFTypeRef) else {
        ou::set_error(err, "com.apple.Vision", 14, "Invalid CGImage");
        return 0;
    };
    execute_requests(im.w, im.h, &im.rgba, reqs, err)
}
unsafe extern "C" fn seq_perform_cv(_this: u64, _s: u64, reqs: u64, cvb: u64, err: *mut u64) -> u8 {
    let Some((w, h, rgba)) = coreimage::cv_pixel_buffer_to_rgba(cvb as usize) else {
        ou::set_error(err, "com.apple.Vision", 14, "Invalid CVPixelBuffer");
        return 0;
    };
    execute_requests(w, h, &rgba, reqs, err)
}
unsafe extern "C" fn seq_perform_ci(_this: u64, _s: u64, reqs: u64, ci: u64, err: *mut u64) -> u8 {
    let Some((w, h, rgba)) = coreimage::render_ciimage_to_rgba(ci) else {
        ou::set_error(err, "com.apple.Vision", 14, "Invalid CIImage");
        return 0;
    };
    execute_requests(w, h, &rgba, reqs, err)
}

// ------------------------------------------------------------------ Registration & symbols

pub fn register() {
    ou::def_class(
        "VNRequest",
        "NSObject",
        &[
            ("init", req_init as *const (), "@@:", false),
            ("initWithCompletionHandler:", req_init_cb as *const (), "@@:@?", false),
            ("results", req_results as *const (), "@@:", false),
            ("completionHandler", req_completion as *const (), "@?@:", false),
            ("revision", req_revision as *const (), "Q@:", false),
            ("setRevision:", req_set_revision as *const (), "v@:Q", false),
            ("preferBackgroundProcessing", req_prefer_bg as *const (), "c@:", false),
            ("setPreferBackgroundProcessing:", req_set_prefer_bg as *const (), "v@:c", false),
            ("cancel", req_cancel as *const (), "v@:", false),
            ("dealloc", req_dealloc as *const (), "v@:", false),
        ],
    );
    ou::def_class(
        "VNImageBasedRequest",
        "VNRequest",
        &[
            ("regionOfInterest", req_roi as *const (), "{CGRect=dddd}@:", false),
            ("setRegionOfInterest:", req_set_roi as *const (), "v@:{CGRect=dddd}", false),
        ],
    );
    ou::def_class(
        "VNDetectBarcodesRequest",
        "VNImageBasedRequest",
        &[
            ("supportedSymbologies", bc_supported_syms as *const (), "@@:", true),
            ("supportedSymbologiesAndReturnError:", bc_supported_syms as *const (), "@@:^@", false),
            ("symbologies", bc_syms_inst as *const (), "@@:", false),
            ("setSymbologies:", bc_set_syms as *const (), "v@:@", false),
        ],
    );
    ou::def_class(
        "VNRecognizeTextRequest",
        "VNImageBasedRequest",
        &[
            (
                "supportedRecognitionLanguagesForTextRecognitionLevel:revision:error:",
                txt_sup_langs as *const (),
                "@@:qQ^@",
                true,
            ),
            ("supportedRecognitionLanguagesAndReturnError:", txt_sup_langs_inst as *const (), "@@:^@", false),
            ("recognitionLevel", txt_level as *const (), "q@:", false),
            ("setRecognitionLevel:", txt_set_level as *const (), "v@:q", false),
            ("recognitionLanguages", txt_langs as *const (), "@@:", false),
            ("setRecognitionLanguages:", txt_set_langs as *const (), "v@:@", false),
            ("usesLanguageCorrection", txt_corr as *const (), "c@:", false),
            ("setUsesLanguageCorrection:", txt_set_corr as *const (), "v@:c", false),
            ("minimumTextHeight", txt_min_h as *const (), "f@:", false),
            ("setMinimumTextHeight:", txt_set_min_h as *const (), "v@:f", false),
        ],
    );
    ou::def_class("VNDetectFaceRectanglesRequest", "VNImageBasedRequest", &[]);
    ou::def_class("VNDetectFaceLandmarksRequest", "VNImageBasedRequest", &[]);
    ou::def_class("VNGenerateForegroundInstanceMaskRequest", "VNImageBasedRequest", &[]);
    ou::def_class("VNGeneratePersonInstanceMaskRequest", "VNImageBasedRequest", &[]);
    ou::def_class("VNTrackObjectRequest", "VNImageBasedRequest", &[]);

    ou::def_class(
        "VNObservation",
        "NSObject",
        &[
            ("uuid", obs_uuid as *const (), "@@:", false),
            ("confidence", obs_conf as *const (), "f@:", false),
            ("dealloc", obs_dealloc as *const (), "v@:", false),
        ],
    );
    ou::def_class(
        "VNDetectedObjectObservation",
        "VNObservation",
        &[("boundingBox", obs_bbox as *const (), "{CGRect=dddd}@:", false)],
    );
    ou::def_class(
        "VNRectangleObservation",
        "VNDetectedObjectObservation",
        &[
            ("topLeft", obs_tl as *const (), "{CGPoint=dd}@:", false),
            ("topRight", obs_tr as *const (), "{CGPoint=dd}@:", false),
            ("bottomRight", obs_br as *const (), "{CGPoint=dd}@:", false),
            ("bottomLeft", obs_bl as *const (), "{CGPoint=dd}@:", false),
        ],
    );
    ou::def_class(
        "VNBarcodeObservation",
        "VNRectangleObservation",
        &[
            ("symbology", obs_symbology as *const (), "@@:", false),
            ("payloadStringValue", obs_payload_str as *const (), "@@:", false),
            ("payloadData", obs_payload_data as *const (), "@@:", false),
        ],
    );
    ou::def_class(
        "VNRecognizedTextObservation",
        "VNRectangleObservation",
        &[("topCandidates:", obs_top_candidates as *const (), "@@:Q", false)],
    );
    ou::def_class(
        "VNRecognizedText",
        "NSObject",
        &[
            ("string", rt_string as *const (), "@@:", false),
            ("confidence", rt_conf as *const (), "f@:", false),
            ("boundingBoxForRange:error:", rt_bbox_range as *const (), "@@:{_NSRange=QQ}^@", false),
        ],
    );
    ou::def_class("VNFaceObservation", "VNDetectedObjectObservation", &[]);
    ou::def_class("VNInstanceMaskObservation", "VNObservation", &[]);

    ou::def_class(
        "VNImageRequestHandler",
        "NSObject",
        &[
            ("initWithCGImage:options:", hdl_init_cg as *const (), "@@:^v@", false),
            ("initWithCGImage:orientation:options:", hdl_init_cg_ori as *const (), "@@:^vI@", false),
            ("initWithCVPixelBuffer:options:", hdl_init_cv as *const (), "@@:^v@", false),
            ("initWithCVPixelBuffer:orientation:options:", hdl_init_cv_ori as *const (), "@@:^vI@", false),
            ("initWithCIImage:options:", hdl_init_ci as *const (), "@@:@@", false),
            ("initWithCIImage:orientation:options:", hdl_init_ci_ori as *const (), "@@:@I@", false),
            ("initWithData:options:", hdl_init_data as *const (), "@@:@@", false),
            ("initWithData:orientation:options:", hdl_init_data_ori as *const (), "@@:@I@", false),
            ("initWithURL:options:", hdl_init_url as *const (), "@@:@@", false),
            ("initWithURL:orientation:options:", hdl_init_url_ori as *const (), "@@:@I@", false),
            ("performRequests:error:", hdl_perform as *const (), "c@:@^@", false),
            ("dealloc", hdl_dealloc as *const (), "v@:", false),
        ],
    );
    ou::def_class(
        "VNSequenceRequestHandler",
        "NSObject",
        &[
            ("performRequests:onCGImage:error:", seq_perform_cg as *const (), "c@:@^v^@", false),
            ("performRequests:onCVPixelBuffer:error:", seq_perform_cv as *const (), "c@:@^v^@", false),
            ("performRequests:onCIImage:error:", seq_perform_ci as *const (), "c@:@@^@", false),
        ],
    );
}

pub fn resolve(name: &str) -> Option<u64> {
    let n = name.strip_prefix('_').unwrap_or(name);
    let s = match n {
        "VNErrorDomain" => "com.apple.Vision",
        "VNBarcodeSymbologyAztec"
        | "VNBarcodeSymbologyCode39"
        | "VNBarcodeSymbologyCode39Checksum"
        | "VNBarcodeSymbologyCode39FullASCII"
        | "VNBarcodeSymbologyCode39FullASCIIChecksum"
        | "VNBarcodeSymbologyCode93"
        | "VNBarcodeSymbologyCode93i"
        | "VNBarcodeSymbologyCode128"
        | "VNBarcodeSymbologyDataMatrix"
        | "VNBarcodeSymbologyEAN8"
        | "VNBarcodeSymbologyEAN13"
        | "VNBarcodeSymbologyI2of5"
        | "VNBarcodeSymbologyI2of5Checksum"
        | "VNBarcodeSymbologyITF14"
        | "VNBarcodeSymbologyPDF417"
        | "VNBarcodeSymbologyQR"
        | "VNBarcodeSymbologyUPCE"
        | "VNBarcodeSymbologyCodabar"
        | "VNBarcodeSymbologyGS1DataBar"
        | "VNBarcodeSymbologyGS1DataBarExpanded"
        | "VNBarcodeSymbologyGS1DataBarLimited"
        | "VNBarcodeSymbologyMicroPDF417"
        | "VNBarcodeSymbologyMicroQR" => n,
        _ => return None,
    };
    Some(constant_str(s))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frameworks::corefoundation::cf;
    use crate::frameworks::coregraphics::cg::color as cgcolor;

    fn make_cgimage_rgba(w: usize, h: usize, rgba: &[u8]) -> CFTypeRef {
        let prov = unsafe { cgimg::CGDataProviderCreateWithData(std::ptr::null_mut(), rgba.as_ptr(), rgba.len(), None) };
        let cs = unsafe { cgcolor::CGColorSpaceCreateDeviceRGB() };
        let cg = unsafe { cgimg::CGImageCreate(w, h, 8, 32, w * 4, cs, cgimg::ALPHA_LAST, prov, std::ptr::null(), false, 0) };
        cf::release(cs);
        cf::release(prov);
        cg
    }

    /// Render a standard Code 39 barcode `*OBUNTU42*` into an RGBA8 image.
    fn render_code39_obuntu42() -> (usize, usize, Vec<u8>) {
        // 9-element Code 39 patterns ('n' = narrow 3px, 'w' = wide 9px), alternating bar/space.
        let pat = |ch: char| -> &'static [u8; 9] {
            match ch {
                '*' => b"nwnnwnwnn",
                'O' => b"wnnnwnnwn",
                'B' => b"nnwnnwnnw",
                'U' => b"wwnnnnnnw",
                'N' => b"nnnnwnnww",
                'T' => b"nnnnwnwwn",
                '4' => b"nnnwwnnnw",
                '2' => b"nnwwnnnnw",
                _ => b"nwnnwnwnn",
            }
        };
        let mut bars: Vec<(bool, usize)> = vec![(false, 36)]; // quiet zone
        for ch in "*OBUNTU42*".chars() {
            for (i, &w) in pat(ch).iter().enumerate() {
                bars.push((i % 2 == 0, if w == b'w' { 9 } else { 3 }));
            }
            bars.push((false, 3)); // inter-character narrow gap
        }
        bars.push((false, 36));
        let width: usize = bars.iter().map(|(_, w)| *w).sum();
        let height: usize = 100;
        let mut rgba = vec![255u8; width * height * 4];
        let mut x0 = 0usize;
        for (black, bw) in bars {
            if black {
                for y in 15..85 {
                    for x in x0..x0 + bw {
                        let off = (y * width + x) * 4;
                        rgba[off..off + 4].copy_from_slice(&[0, 0, 0, 255]);
                    }
                }
            }
            x0 += bw;
        }
        (width, height, rgba)
    }

    /// Render crisp geometric sans-serif `"HELLO"` (dark text on white background) for Tesseract OCR.
    fn render_hello_bitmap() -> (usize, usize, Vec<u8>) {
        let (w, h) = (320usize, 120usize);
        let mut rgba = vec![255u8; w * h * 4];
        let mut rect = |x0: usize, y0: usize, x1: usize, y1: usize| {
            for y in y0..y1.min(h) {
                for x in x0..x1.min(w) {
                    let off = (y * w + x) * 4;
                    rgba[off..off + 4].copy_from_slice(&[0, 0, 0, 255]);
                }
            }
        };
        let top = 34usize;
        let bot = 86usize;
        let mid = 57usize;
        // H at x=40..72
        rect(40, top, 47, bot);
        rect(65, top, 72, bot);
        rect(40, mid, 72, mid + 7);
        // E at x=88..118
        rect(88, top, 95, bot);
        rect(88, top, 118, top + 7);
        rect(88, mid, 114, mid + 7);
        rect(88, bot - 7, 118, bot);
        // L at x=134..162
        rect(134, top, 141, bot);
        rect(134, bot - 7, 162, bot);
        // L at x=176..204
        rect(176, top, 183, bot);
        rect(176, bot - 7, 204, bot);
        // O at x=218..258 (smooth oval annulus)
        let (cx, cy) = (238.0f64, 60.0f64);
        for y in top..bot {
            for x in 216..260 {
                let dx = (x as f64 - cx) / 19.0;
                let dy = (y as f64 - cy) / 26.0;
                let r2 = dx * dx + dy * dy;
                if (0.42..=1.0).contains(&r2) {
                    let off = (y * w + x) * 4;
                    rgba[off..off + 4].copy_from_slice(&[0, 0, 0, 255]);
                }
            }
        }
        (w, h, rgba)
    }

    #[test]
    fn zbar_decodes_real_barcode_through_vndetectbarcodesrequest() {
        crate::frameworks::foundation::ensure();
        coreimage::register();
        register();

        let Some(_) = ZBar::get() else {
            eprintln!("libzbar.so.0 not present; skipping live ZBar barcode test");
            return;
        };

        let (w, h, rgba) = render_code39_obuntu42();
        let cg = make_cgimage_rgba(w, h, &rgba);
        let hdl_a = ou::send(ou::cls("VNImageRequestHandler"), "alloc", &[]);
        let hdl = ou::send(hdl_a, "initWithCGImage:options:", &[cg as u64, ou::ns_dict(&[])]);
        assert_ne!(hdl, 0);

        let req = ou::alloc_init("VNDetectBarcodesRequest");
        let mut err: u64 = 0;
        let ok = ou::send(hdl, "performRequests:error:", &[ou::ns_array(&[req]), &mut err as *mut u64 as u64]) & 0xff;
        assert_eq!(ok, 1, "performRequests failed");
        assert_eq!(err, 0);

        let results = ou::array_items(ou::send(req, "results", &[]));
        assert_eq!(results.len(), 1, "expected 1 barcode observation");
        let obs = results[0];
        assert_eq!(ou::text(ou::send(obs, "symbology", &[])), "VNBarcodeSymbologyCode39");
        assert_eq!(ou::text(ou::send(obs, "payloadStringValue", &[])), "OBUNTU42");

        ou::release(req);
        ou::release(hdl);
        cf::release(cg);
    }

    #[test]
    fn tesseract_recognizes_real_text_through_vnrecognizetextrequest() {
        crate::frameworks::foundation::ensure();
        coreimage::register();
        register();

        if Tess::get().is_none() || find_tessdata_dir().is_none() {
            eprintln!("libtesseract.so.5 or tessdata not present; skipping live Tesseract OCR test");
            return;
        };

        let (w, h, rgba) = render_hello_bitmap();
        let cg = make_cgimage_rgba(w, h, &rgba);
        let hdl_a = ou::send(ou::cls("VNImageRequestHandler"), "alloc", &[]);
        let hdl = ou::send(hdl_a, "initWithCGImage:options:", &[cg as u64, ou::ns_dict(&[])]);
        assert_ne!(hdl, 0);

        let req = ou::alloc_init("VNRecognizeTextRequest");
        let mut err: u64 = 0;
        let ok = ou::send(hdl, "performRequests:error:", &[ou::ns_array(&[req]), &mut err as *mut u64 as u64]) & 0xff;
        assert_eq!(ok, 1);
        assert_eq!(err, 0);

        let results = ou::array_items(ou::send(req, "results", &[]));
        assert!(!results.is_empty(), "Tesseract should recognize HELLO");
        let top = ou::array_items(ou::send(results[0], "topCandidates:", &[1]));
        assert_eq!(top.len(), 1);
        let recognized = ou::text(ou::send(top[0], "string", &[])).to_ascii_uppercase();
        assert!(recognized.contains("HELLO"), "expected HELLO, got {recognized:?}");

        ou::release(req);
        ou::release(hdl);
        cf::release(cg);
    }
}
