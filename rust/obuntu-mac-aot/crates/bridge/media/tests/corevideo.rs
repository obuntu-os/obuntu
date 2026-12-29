//! VideoToolbox with the CoreVideo of this tree, through the symbols apps bind to.

use obuntu_bridge_audio::cf::{self, CFTypeRef};
use obuntu_bridge_audio::ff;
use obuntu_bridge_media::time::CMTime;
use std::collections::HashMap;
use std::sync::Mutex;

static ENCODED: Mutex<Vec<usize>> = Mutex::new(Vec::new());
static DECODED: Mutex<Vec<(usize, usize, u32, [u8; 4])>> = Mutex::new(Vec::new());
static SYMS: Mutex<Option<HashMap<&'static str, usize>>> = Mutex::new(None);

fn sym(name: &str) -> usize {
    let mut g = SYMS.lock().unwrap();
    g.get_or_insert_with(|| {
        let mut syms = HashMap::new();
        obuntu_abi_darwin::register_symbols(&mut syms);
        obuntu_bridge_cg::register_symbols(&mut syms);
        obuntu_bridge_media::register_symbols(&mut syms);
        syms
    })[name]
}
macro_rules! c {
    ($name:literal as fn($($t:ty),*) $(-> $r:ty)?) => {{
        let f: extern "C" fn($($t),*) $(-> $r)? = unsafe { std::mem::transmute(sym($name)) };
        f
    }};
}

extern "C" fn encoded(_refcon: usize, _frame: usize, status: i32, _flags: u32, sample: CFTypeRef) {
    assert_eq!(status, 0);
    c!("_CFRetain" as fn(CFTypeRef) -> CFTypeRef)(sample);
    ENCODED.lock().unwrap().push(sample as usize);
}
extern "C" fn decoded(_refcon: usize, _frame: usize, status: i32, _flags: u32, image: CFTypeRef, _pts: CMTime, _dur: CMTime) {
    assert_eq!(status, 0);
    let base = c!("_CVPixelBufferGetBaseAddress" as fn(CFTypeRef) -> *const [u8; 4])(image);
    let size = |name| -> usize {
        let f: extern "C" fn(CFTypeRef) -> usize = unsafe { std::mem::transmute(sym(name)) };
        f(image)
    };
    let format = c!("_CVPixelBufferGetPixelFormatType" as fn(CFTypeRef) -> u32)(image);
    DECODED.lock().unwrap().push((size("_CVPixelBufferGetWidth"), size("_CVPixelBufferGetHeight"), format, unsafe { *base }));
}

#[test]
fn a_picture_survives_encoding_and_decoding() {
    if ff::get().is_none() {
        eprintln!("SKIP: libavcodec 62 not available");
        return;
    }
    const H264: u32 = u32::from_be_bytes(*b"avc1");
    const BGRA: u32 = u32::from_be_bytes(*b"BGRA");
    let null: CFTypeRef = std::ptr::null();
    let software = |what: &str| cf::dict_owned(vec![(what, cf::num_bool(false))]);
    let mut image = null;
    assert_eq!(c!("_CVPixelBufferCreate" as fn(CFTypeRef, usize, usize, u32, CFTypeRef, *mut CFTypeRef) -> i32)(null, 128, 96, BGRA, null, &mut image), 0);
    let base = c!("_CVPixelBufferGetBaseAddress" as fn(CFTypeRef) -> *mut [u8; 4])(image);
    let len = c!("_CVPixelBufferGetDataSize" as fn(CFTypeRef) -> usize)(image) / 4;
    unsafe { std::slice::from_raw_parts_mut(base, len) }.fill([200, 100, 50, 255]);

    let mut enc = null;
    type Create = extern "C" fn(CFTypeRef, i32, i32, u32, CFTypeRef, CFTypeRef, CFTypeRef, extern "C" fn(usize, usize, i32, u32, CFTypeRef), usize, *mut CFTypeRef) -> i32;
    let create: Create = unsafe { std::mem::transmute(sym("_VTCompressionSessionCreate")) };
    assert_eq!(create(null, 128, 96, H264, software("EnableHardwareAcceleratedVideoEncoder"), null, null, encoded, 0, &mut enc), 0);
    let encode = c!("_VTCompressionSessionEncodeFrame" as fn(CFTypeRef, CFTypeRef, CMTime, CMTime, CFTypeRef, usize, *mut u32) -> i32);
    for i in 0..5 {
        assert_eq!(encode(enc, image, CMTime::new(i, 30), CMTime::new(1, 30), null, 0, std::ptr::null_mut()), 0);
    }
    let complete = c!("_VTCompressionSessionCompleteFrames" as fn(CFTypeRef, CMTime) -> i32);
    assert_eq!(complete(enc, CMTime::new(0, 1)), 0);
    let samples: Vec<usize> = std::mem::take(&mut *ENCODED.lock().unwrap());
    assert_eq!(samples.len(), 5);

    // Asking for a format CoreVideo cannot store must fail instead of returning broken frames.
    let desc = c!("_CMSampleBufferGetFormatDescription" as fn(CFTypeRef) -> CFTypeRef)(samples[0] as CFTypeRef);
    let mut dec = null;
    let record = [decoded as *const () as usize, 0];
    type Open = extern "C" fn(CFTypeRef, CFTypeRef, CFTypeRef, CFTypeRef, *const usize, *mut CFTypeRef) -> i32;
    let open: Open = unsafe { std::mem::transmute(sym("_VTDecompressionSessionCreate")) };
    let attrs = |f: &[u8; 4]| cf::dict_owned(vec![("PixelFormatType", cf::num_i64(u32::from_be_bytes(*f) as i64))]);
    if !obuntu_bridge_media::cv::supports(u32::from_be_bytes(*b"420v")) {
        assert_ne!(open(null, desc, null, attrs(b"420v"), record.as_ptr(), &mut dec), 0);
    }
    assert_eq!(open(null, desc, software("EnableHardwareAcceleratedVideoDecoder"), attrs(b"BGRA"), record.as_ptr(), &mut dec), 0);
    let decode = c!("_VTDecompressionSessionDecodeFrame" as fn(CFTypeRef, CFTypeRef, u32, usize, *mut u32) -> i32);
    for s in &samples {
        assert_eq!(decode(dec, *s as CFTypeRef, 0, 0, std::ptr::null_mut()), 0);
    }
    assert_eq!(c!("_VTDecompressionSessionWaitForAsynchronousFrames" as fn(CFTypeRef) -> i32)(dec), 0);
    let frames = DECODED.lock().unwrap();
    assert_eq!(frames.len(), 5);
    for (w, h, format, px) in frames.iter() {
        assert_eq!((*w, *h, *format), (128, 96, BGRA));
        assert!(px.iter().zip([200u8, 100, 50, 255]).all(|(a, b)| a.abs_diff(b) <= 4), "{px:?}");
    }
}
