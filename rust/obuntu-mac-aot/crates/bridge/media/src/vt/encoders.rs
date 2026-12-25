//! What an app asks of encoders before it uses one, and the numbers other formats give colours.

use super::compress::{VTCompressionSessionCreate, VTCompressionSessionInvalidate};
use super::props::{VTSessionCopyProperty, VTSessionCopySupportedPropertyDictionary};
use super::*;

/// The properties an encoder for pictures of a size and kind takes, and its name: those of a
/// session made for the purpose.
unsafe extern "C" fn VTCopySupportedPropertyDictionaryForEncoder(w: i32, h: i32, codec: u32, spec: CFTypeRef, id: *mut CFTypeRef, properties: *mut CFTypeRef) -> i32 {
    let null = std::ptr::null();
    let mut s = null;
    let e = VTCompressionSessionCreate(null, w, h, codec, spec, null, null, 0, 0, &mut s);
    if e != 0 {
        return e;
    }
    let mut e = 0;
    if !id.is_null() {
        *id = null;
        let key = cf::str_new("EncoderID");
        e = VTSessionCopyProperty(s, key, null, id.cast());
        cf::release(key);
    }
    if e == 0 && !properties.is_null() {
        e = VTSessionCopySupportedPropertyDictionary(s, properties);
    }
    VTCompressionSessionInvalidate(s);
    cf::release(s);
    e
}
/// Apple's encoders and decoders for professional formats are installed apart from macOS. There
/// are none here either, so there is nothing to make known.
extern "C" fn no_professional_codecs() {}

/// Colours as ISO/IEC 23001-8 numbers them, and as Core Video names them.
const PRIMARIES: [(i32, &str); 7] = [(1, "ITU_R_709_2"), (5, "EBU_3213"), (6, "SMPTE_C"), (9, "ITU_R_2020"), (11, "DCI_P3"), (12, "P3_D65"), (22, "P22")];
const TRANSFERS: [(i32, &str); 9] = [(1, "ITU_R_709_2"), (7, "SMPTE_240M_1995"), (8, "Linear"), (13, "IEC_sRGB"), (14, "ITU_R_2020"), (15, "ITU_R_2020"), (16, "SMPTE_ST_2084_PQ"), (17, "SMPTE_ST_428_1"), (18, "ITU_R_2100_HLG")];
const MATRICES: [(i32, &str); 5] = [(1, "ITU_R_709_2"), (5, "ITU_R_601_4"), (6, "ITU_R_601_4"), (7, "SMPTE_240M_1995"), (9, "ITU_R_2020")];
const UNKNOWN: i32 = 2;

/// The name for a number; one that has none is named by the number, as on macOS.
fn name(all: &'static [(i32, &'static str)], what: &str, n: i32) -> CFTypeRef {
    if n == UNKNOWN {
        return std::ptr::null();
    }
    // Names are kept for good: they are the caller's to use without giving them back.
    static KEPT: std::sync::Mutex<Option<HashMap<String, usize>>> = std::sync::Mutex::new(None);
    let s = all.iter().find(|a| a.0 == n).map_or_else(|| format!("{what}#{n}"), |a| a.1.to_owned());
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    *kept.get_or_insert_default().entry(s.clone()).or_insert_with(|| cf::str_new(&s) as usize) as CFTypeRef
}
fn number(all: &[(i32, &str)], s: CFTypeRef) -> i32 {
    let Some(s) = cf::str_text(s) else { return UNKNOWN };
    all.iter().find(|a| a.1 == s).map(|a| a.0).or_else(|| s.split_once('#').and_then(|p| p.1.parse().ok())).unwrap_or(UNKNOWN)
}
extern "C" fn primaries_name(n: i32) -> CFTypeRef {
    name(&PRIMARIES, "ColorPrimaries", n)
}
extern "C" fn transfer_name(n: i32) -> CFTypeRef {
    name(&TRANSFERS, "TransferFunction", n)
}
extern "C" fn matrix_name(n: i32) -> CFTypeRef {
    name(&MATRICES, "YCbCrMatrix", n)
}
extern "C" fn primaries_number(s: CFTypeRef) -> i32 {
    number(&PRIMARIES, s)
}
extern "C" fn transfer_number(s: CFTypeRef) -> i32 {
    number(&TRANSFERS, s)
}
extern "C" fn matrix_number(s: CFTypeRef) -> i32 {
    number(&MATRICES, s)
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let all: [(&'static str, *const ()); 9] = [
        ("_VTCopySupportedPropertyDictionaryForEncoder", VTCopySupportedPropertyDictionaryForEncoder as *const ()),
        ("_VTRegisterProfessionalVideoWorkflowVideoDecoders", no_professional_codecs as *const ()),
        ("_VTRegisterProfessionalVideoWorkflowVideoEncoders", no_professional_codecs as *const ()),
        ("_CVColorPrimariesGetStringForIntegerCodePoint", primaries_name as *const ()),
        ("_CVTransferFunctionGetStringForIntegerCodePoint", transfer_name as *const ()),
        ("_CVYCbCrMatrixGetStringForIntegerCodePoint", matrix_name as *const ()),
        ("_CVColorPrimariesGetIntegerCodePointForString", primaries_number as *const ()),
        ("_CVTransferFunctionGetIntegerCodePointForString", transfer_number as *const ()),
        ("_CVYCbCrMatrixGetIntegerCodePointForString", matrix_number as *const ()),
    ];
    syms.extend(all.map(|(n, f)| (n, f as usize)));
}
