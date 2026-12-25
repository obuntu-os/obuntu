//! CoreVideo's buffers: a picture in a surface, or in memory the app has, with what is known
//! of it attached.

use crate::formats::{self, Plane};
use crate::surface::{self, drop_id, Surface, Wanted};
use obuntu_abi_darwin::guest_call::call_c;
use obuntu_abi_foundation::support::*;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Mutex;

#[repr(C)]
pub struct CGPoint {
    x: f64,
    y: f64,
}
#[repr(C)]
pub struct CGSize {
    width: f64,
    height: f64,
}
#[repr(C)]
pub struct CGRect {
    origin: CGPoint,
    size: CGSize,
}

pub type B = *const c_void;
pub const DONE: i32 = 0;
const BAD_ARGUMENT: i32 = -6661;
const NO_MEMORY: i32 = -6662;
const BAD_FORMAT: i32 = -6680;
const BAD_SIZE: i32 = -6681;
/// Above Core Foundation's own.
const TYPE_ID: usize = 301;
const CLASS: &str = "_ObuntuPixelBuffer";

/// Where the bytes are, and what is done when nothing needs them.
pub(crate) enum Memory {
    None,
    /// A surface, and the pool that would have it back.
    Surface(usize, Option<std::sync::Weak<crate::pool::Shelf>>),
    /// The app's own; it is told with these when they are not used any more.
    App { release: usize, args: Vec<u64> },
}
impl Drop for Memory {
    fn drop(&mut self) {
        match self {
            Memory::None => {}
            Memory::Surface(s, shelf) => match shelf.take().and_then(|s| s.upgrade()) {
                Some(shelf) => shelf.put_back(*s),
                None => obuntu_abi_darwin::sysctl::cf_release(*s as *mut c_void),
            },
            Memory::App { release, args } if *release != 0 => {
                call_c(*release, args);
            }
            _ => {}
        }
    }
}
struct Buffer {
    width: usize,
    height: usize,
    format: u32,
    /// With where each begins; one for a picture in one piece.
    planes: Vec<(Plane, usize)>,
    size: usize,
    memory: Memory,
    /// Dictionaries of what goes along to what is made from it, and of what does not.
    attached: [Held; 2],
}
impl Default for Buffer {
    fn default() -> Self {
        Buffer { width: 0, height: 0, format: 0, planes: Vec::new(), size: 0, memory: Memory::None, attached: Default::default() }
    }
}

fn buffer_class() -> Id {
    static MADE: std::sync::Once = std::sync::Once::new();
    MADE.call_once(|| {
        obuntu_abi_foundation::init_foundation_classes();
        define::<Buffer>(CLASS, "NSObject");
        obuntu_abi_foundation::toll_free::add_type(CLASS, TYPE_ID);
    });
    class(CLASS)
}
fn read<R>(b: B, usual: R, f: impl FnOnce(&mut Buffer) -> R) -> R {
    if is_buffer(b) { with::<Buffer, R>(b as Id, f) } else { usual }
}
pub fn is_buffer(b: B) -> bool {
    is_a(b as Id, CLASS)
}
fn made(b: Buffer) -> Id {
    obuntu_abi_foundation::payload::alloc_with_payload(buffer_class() as *const _, Mutex::new(b))
}
fn give(out: *mut Id, b: Id) -> i32 {
    unsafe { *out = b };
    DONE
}

/// A buffer for a picture that is in a surface, whose reference it takes over.
pub(crate) fn in_surface(s: Id, shelf: Option<std::sync::Weak<crate::pool::Shelf>>) -> Id {
    let Some(p) = surface::of(s) else { return NIL };
    let planes = (0..p.planes().max(1)).filter_map(|i| Some((p.plane(i)?, p.plane_base(i)? as usize))).collect();
    made(Buffer { width: p.width() as usize, height: p.height() as usize, format: p.format(), planes, size: p.size(), memory: Memory::Surface(s as usize, shelf), attached: Default::default() })
}
pub fn attribute(attributes: Id, key: &str) -> Option<i64> {
    let v = send(attributes, "objectForKey:", &[text(key) as usize]);
    // Several formats may be given; the first is the best.
    let v = if is_a(v, "NSArray") { send(v, "firstObject", &[]) } else { v };
    (!v.is_null()).then(|| send(v, "longLongValue", &[]) as i64)
}
/// A surface for a picture; `Err` says why there is none.
pub(crate) fn surface_for(width: usize, height: usize, format: u32, attributes: Id) -> Result<Id, i32> {
    const LARGEST: usize = 16384;
    if width == 0 || height == 0 || width > LARGEST || height > LARGEST {
        return Err(BAD_SIZE);
    }
    let row = attribute(attributes, "BytesPerRowAlignment").and_then(|n| u32::try_from(n).ok()).unwrap_or(0).max(64);
    let (planes, size) = formats::layout(format, width as u32, height as u32, row).ok_or(BAD_FORMAT)?;
    let planar = formats::is_planar(format);
    let one = planes[0];
    let wanted = Wanted {
        width: width as u32,
        height: height as u32,
        format,
        element: one.bytes_per_element,
        row: one.bytes_per_row,
        size,
        planes: if planar { planes } else { Vec::new() },
    };
    Some(surface::new(wanted)).filter(|s| !s.is_null()).ok_or(NO_MEMORY)
}
extern "C" fn create(_: B, width: usize, height: usize, format: u32, attributes: Id, out: *mut Id) -> i32 {
    if out.is_null() {
        return BAD_ARGUMENT;
    }
    match surface_for(width, height, format, attributes) {
        Ok(s) => give(out, in_surface(s, None)),
        Err(e) => e,
    }
}
extern "C" fn create_in_surface(_: B, s: Id, _attributes: Id, out: *mut Id) -> i32 {
    if out.is_null() || surface::of(s).is_none() {
        return BAD_ARGUMENT;
    }
    obuntu_abi_darwin::sysctl::cf_retain(s);
    give(out, in_surface(s, None))
}
#[allow(clippy::too_many_arguments)]
extern "C" fn create_with_bytes(_: B, width: usize, height: usize, format: u32, at: usize, row: usize, release: usize, context: u64, _attributes: Id, out: *mut Id) -> i32 {
    if out.is_null() || at == 0 {
        return BAD_ARGUMENT;
    }
    let Some(bytes_per_element) = formats::packed(format) else { return BAD_FORMAT };
    let plane = Plane { width: width as u32, height: height as u32, offset: 0, bytes_per_row: row as u32, bytes_per_element };
    let memory = Memory::App { release, args: vec![context, at as u64] };
    give(out, made(Buffer { width, height, format, planes: vec![(plane, at)], size: row * height, memory, attached: Default::default() }))
}
#[allow(clippy::too_many_arguments)]
extern "C" fn create_with_planes(
    _: B,
    width: usize,
    height: usize,
    format: u32,
    data: u64,
    size: usize,
    count: usize,
    at: *const usize,
    widths: *const usize,
    heights: *const usize,
    rows: *const usize,
    release: usize,
    context: u64,
    _attributes: Id,
    out: *mut Id,
) -> i32 {
    const MOST: usize = 8;
    if out.is_null() || count == 0 || count > MOST || at.is_null() {
        return BAD_ARGUMENT;
    }
    let of = |p: *const usize| unsafe { std::slice::from_raw_parts(p, count) };
    let element = |i: usize| formats::layout(format, width as u32, height as u32, 1).and_then(|l| l.0.get(i).map(|p| p.bytes_per_element)).unwrap_or(1);
    let planes = (0..count)
        .map(|i| (Plane { width: of(widths)[i] as u32, height: of(heights)[i] as u32, offset: 0, bytes_per_row: of(rows)[i] as u32, bytes_per_element: element(i) }, of(at)[i]))
        .collect::<Vec<_>>();
    // It is told where they were; the list the app gave may be gone by then.
    let list: &'static [usize] = Box::leak(of(at).to_vec().into_boxed_slice());
    let memory = Memory::App { release, args: vec![context, data, size as u64, count as u64, list.as_ptr() as u64] };
    let size = if size != 0 { size } else { planes.iter().map(|(p, _)| p.bytes_per_row as usize * p.height as usize).sum() };
    give(out, made(Buffer { width, height, format, planes, size, memory, attached: Default::default() }))
}

// ---------------------------------------------------------------- What it is

extern "C" fn retain(b: Id) -> Id {
    obuntu_abi_darwin::sysctl::cf_retain(b)
}
extern "C" fn release(b: Id) {
    if !b.is_null() {
        obuntu_abi_darwin::sysctl::cf_release(b);
    }
}
extern "C" fn type_id() -> usize {
    TYPE_ID
}
extern "C" fn width(b: B) -> usize {
    read(b, 0, |b| b.width)
}
extern "C" fn height(b: B) -> usize {
    read(b, 0, |b| b.height)
}
extern "C" fn format(b: B) -> u32 {
    read(b, 0, |b| b.format)
}
extern "C" fn size(b: B) -> usize {
    read(b, 0, |b| b.size)
}
extern "C" fn plane_count(b: B) -> usize {
    read(b, 0, |b| if formats::is_planar(b.format) || b.planes.len() > 1 { b.planes.len() } else { 0 })
}
extern "C" fn is_planar(b: B) -> bool {
    plane_count(b) > 0
}
fn plane(b: B, i: usize) -> Option<(Plane, usize)> {
    read(b, None, |b| b.planes.get(i).copied())
}
extern "C" fn row(b: B) -> usize {
    row_of_plane(b, 0)
}
extern "C" fn base(b: B) -> usize {
    base_of_plane(b, 0)
}
pub extern "C" fn row_of_plane(b: B, i: usize) -> usize {
    plane(b, i).map_or(0, |p| p.0.bytes_per_row as usize)
}
extern "C" fn width_of_plane(b: B, i: usize) -> usize {
    plane(b, i).map_or(0, |p| p.0.width as usize)
}
extern "C" fn height_of_plane(b: B, i: usize) -> usize {
    plane(b, i).map_or(0, |p| p.0.height as usize)
}
pub extern "C" fn base_of_plane(b: B, i: usize) -> usize {
    plane(b, i).map_or(0, |p| p.1)
}
/// The surface of a buffer, which it keeps.
pub extern "C" fn surface_of(b: B) -> Id {
    read(b, NIL, |b| if let Memory::Surface(s, _) = b.memory { s as Id } else { NIL })
}
/// There is nothing around a picture here.
extern "C" fn extended(_: B, left: *mut usize, right: *mut usize, top: *mut usize, bottom: *mut usize) {
    [left, right, top, bottom].into_iter().filter(|p| !p.is_null()).for_each(|p| unsafe { *p = 0 });
}
extern "C" fn fill_extended(b: B) -> i32 {
    if is_buffer(b) { DONE } else { BAD_ARGUMENT }
}
const READ_ONLY: u64 = 1;
/// The bytes are always where they are; the surface is told when they were changed.
extern "C" fn lock(b: B, _options: u64) -> i32 {
    if is_buffer(b) { DONE } else { BAD_ARGUMENT }
}
extern "C" fn unlock(b: B, options: u64) -> i32 {
    if !is_buffer(b) {
        return BAD_ARGUMENT;
    }
    if let Some(s) = surface::of(surface_of(b)).filter(|_| options & READ_ONLY == 0) {
        Surface::was_written(s);
    }
    DONE
}
extern "C" fn attributes(b: B) -> Id {
    let d = objc_autorelease(send(send(class("NSMutableDictionary"), "alloc", &[]), "init", &[]));
    let put = |k: &str, v: Id| drop_id(send(d, "setObject:forKey:", &[v as usize, text(k) as usize]));
    put("Width", number(width(b) as i64));
    put("Height", number(height(b) as i64));
    put("PixelFormatType", number(format(b) as i64));
    if !surface_of(b).is_null() {
        put("IOSurfaceProperties", send(class("NSDictionary"), "dictionary", &[]));
    }
    d
}
fn number(n: i64) -> Id {
    objc_autorelease(obuntu_abi_foundation::values::nsnumber_int(n))
}
extern "C" fn copy_attributes(b: B) -> Id {
    if is_buffer(b) { objc_retain(attributes(b)) } else { NIL }
}
extern "C" fn fits(b: B, wanted: Id) -> bool {
    let same = |k: &str, n: usize| attribute(wanted, k).is_none_or(|v| v as usize == n);
    is_buffer(b) && same("Width", width(b)) && same("Height", height(b)) && same("PixelFormatType", format(b) as usize)
}

// ---------------------------------------------------------------- What is attached

const NOT_ALONG: u32 = 0;
const ALONG: u32 = 1;
/// The dictionary for one of the two kinds, made if it is needed.
fn attached(b: B, mode: u32, make: bool) -> Id {
    let i = (mode == ALONG) as usize;
    let there = read(b, NIL, |b| b.attached[i].get());
    if !there.is_null() || !make || !is_buffer(b) {
        return there;
    }
    let new = objc_autorelease(send(send(class("NSMutableDictionary"), "alloc", &[]), "init", &[]));
    read(b, (), |b| b.attached[i] = Held::new(new));
    new
}
fn put(d: Id, key: B, value: B) {
    send(d, "setObject:forKey:", &[value as usize, key as usize]);
}
fn take(d: Id, key: B) {
    send(d, "removeObjectForKey:", &[key as usize]);
}
extern "C" fn set_attachment(b: B, key: B, value: B, mode: u32) {
    if value.is_null() {
        return remove_attachment(b, key);
    }
    // It is one or the other.
    take(attached(b, 1 - mode.min(1), false), key);
    put(attached(b, mode, true), key, value);
}
extern "C" fn set_attachments(b: B, all: Id, mode: u32) {
    for k in list(send(all, "allKeys", &[])) {
        set_attachment(b, k, send(all, "objectForKey:", &[k as usize]), mode);
    }
}
extern "C" fn get_attachment(b: B, key: B, mode: *mut u32) -> Id {
    for m in [ALONG, NOT_ALONG] {
        let v = send(attached(b, m, false), "objectForKey:", &[key as usize]);
        if !v.is_null() {
            if !mode.is_null() {
                unsafe { *mode = m };
            }
            return v;
        }
    }
    NIL
}
extern "C" fn copy_attachment(b: B, key: B, mode: *mut u32) -> Id {
    objc_retain(get_attachment(b, key, mode))
}
extern "C" fn has_attachment(b: B, key: B) -> bool {
    !get_attachment(b, key, std::ptr::null_mut()).is_null()
}
extern "C" fn get_attachments(b: B, mode: u32) -> Id {
    let d = attached(b, mode, false);
    if send(d, "count", &[]).is_null() { NIL } else { d }
}
extern "C" fn copy_attachments(b: B, mode: u32) -> Id {
    send(get_attachments(b, mode), "copy", &[])
}
extern "C" fn remove_attachment(b: B, key: B) {
    [ALONG, NOT_ALONG].into_iter().for_each(|m| take(attached(b, m, false), key));
}
extern "C" fn remove_attachments(b: B) {
    [ALONG, NOT_ALONG].into_iter().for_each(|m| drop_id(send(attached(b, m, false), "removeAllObjects", &[])));
}
extern "C" fn pass_on(from: B, to: B) {
    set_attachments(to, get_attachments(from, ALONG), ALONG);
}

/// A number in a dictionary that is attached.
fn number_in(b: B, dictionary: &str, key: &str) -> Option<f64> {
    let v = send(get_attachment(b, text(dictionary), std::ptr::null_mut()), "objectForKey:", &[text(key) as usize]);
    // Some write it as a fraction: a list of two.
    let real = |v: Id| asks_real(v, "doubleValue");
    let two = list(if is_a(v, "NSArray") { v } else { NIL });
    match two[..] {
        [a, b] if real(b) != 0.0 => Some(real(a) / real(b)),
        _ => (!v.is_null()).then(|| real(v)),
    }
}
extern "C" fn encoded_size(b: B) -> CGSize {
    CGSize { width: width(b) as f64, height: height(b) as f64 }
}
/// The part of the picture that is to be seen; its place is from the middle.
extern "C" fn clean_rect(b: B) -> CGRect {
    let all = encoded_size(b);
    let of = |k: &str| number_in(b, "CVCleanAperture", k);
    let (w, h) = (of("Width").unwrap_or(all.width), of("Height").unwrap_or(all.height));
    let (x, y) = (of("HorizontalOffset").unwrap_or(0.0), of("VerticalOffset").unwrap_or(0.0));
    CGRect { origin: CGPoint { x: (all.width - w) / 2.0 + x, y: (all.height - h) / 2.0 - y }, size: CGSize { width: w, height: h } }
}
extern "C" fn display_size(b: B) -> CGSize {
    let of = |k: &str| number_in(b, "CVDisplayDimensions", k);
    if let (Some(width), Some(height)) = (of("DisplayWidth"), of("DisplayHeight")) {
        return CGSize { width, height };
    }
    let seen = clean_rect(b).size;
    let ratio = |k: &str| number_in(b, "CVPixelAspectRatio", k).filter(|n| *n > 0.0).unwrap_or(1.0);
    CGSize { width: (seen.width * ratio("HorizontalSpacing") / ratio("VerticalSpacing")).round(), height: seen.height }
}
/// Its first row is at the top.
extern "C" fn is_flipped(_: B) -> bool {
    true
}
extern "C" fn colour_space(b: B) -> Id {
    get_attachment(b, text("CGColorSpace"), std::ptr::null_mut())
}

/// What is known of a format, or nil.
extern "C" fn describe(_: B, format: u32) -> Id {
    let Some((planes, _)) = formats::layout(format, 16, 16, 1) else { return NIL };
    let dictionary = || objc_autorelease(send(send(class("NSMutableDictionary"), "alloc", &[]), "init", &[]));
    let set = |d: Id, k: &str, v: Id| drop_id(send(d, "setObject:forKey:", &[v as usize, text(k) as usize]));
    let d = dictionary();
    set(d, "PixelFormat", number(format as i64));
    let yes = |b: bool| objc_autorelease(obuntu_abi_foundation::values::nsnumber_bool(b));
    let all: Vec<Id> = planes
        .iter()
        .map(|p| {
            let e = if planes.len() > 1 { dictionary() } else { d };
            set(e, "BitsPerBlock", number(p.bytes_per_element as i64 * 8));
            set(e, "HorizontalSubsampling", number(16 / p.width.max(1) as i64));
            set(e, "VerticalSubsampling", number(16 / p.height.max(1) as i64));
            e
        })
        .collect();
    if all.len() > 1 {
        set(d, "Planes", array(all));
    }
    let named = |list: &[&[u8; 4]]| list.contains(&&format.to_be_bytes());
    let packed_colour = named(&[b"2vuy", b"yuvs", b"yuvf"]);
    let ycbcr = planes.len() > 1 || packed_colour;
    let grey = named(&[b"L008", b"L016", b"L010", b"L00h", b"L00f"]);
    let alpha = format == 32 || named(&[b"BGRA", b"RGBA", b"ABGR", b"ARGB", b"RGhA", b"RGfA", b"b64a", b"l64r", b"v0a8"]);
    set(d, "ContainsAlpha", yes(alpha));
    set(d, "ContainsYCbCr", yes(ycbcr));
    set(d, "ContainsRGB", yes(!ycbcr && !grey));
    set(d, "ContainsGrayscale", yes(grey));
    set(d, "ComponentRange", text(if ycbcr && !formats::is_full_range(format) { "VideoRange" } else { "FullRange" }));
    objc_retain(d)
}
/// No memory here is kept packed for the graphics card.
extern "C" fn is_packed_format(_format: u32) -> bool {
    false
}

pub(crate) fn register(syms: &mut HashMap<&'static str, usize>) {
    buffer_class();
    let all: &[(&'static str, P)] = &[
        ("_CVPixelBufferCreate", create as P),
        ("_CVPixelBufferCreateWithIOSurface", create_in_surface as P),
        ("_CVPixelBufferCreateWithBytes", create_with_bytes as P),
        ("_CVPixelBufferCreateWithPlanarBytes", create_with_planes as P),
        ("_CVPixelBufferRetain", retain as P),
        ("_CVPixelBufferRelease", release as P),
        ("_CVBufferRetain", retain as P),
        ("_CVBufferRelease", release as P),
        ("_CVPixelBufferGetTypeID", type_id as P),
        ("_CVPixelBufferGetWidth", width as P),
        ("_CVPixelBufferGetHeight", height as P),
        ("_CVPixelBufferGetPixelFormatType", format as P),
        ("_CVPixelBufferGetDataSize", size as P),
        ("_CVPixelBufferGetPlaneCount", plane_count as P),
        ("_CVPixelBufferIsPlanar", is_planar as P),
        ("_CVPixelBufferGetBytesPerRow", row as P),
        ("_CVPixelBufferGetBaseAddress", base as P),
        ("_CVPixelBufferGetBytesPerRowOfPlane", row_of_plane as P),
        ("_CVPixelBufferGetWidthOfPlane", width_of_plane as P),
        ("_CVPixelBufferGetHeightOfPlane", height_of_plane as P),
        ("_CVPixelBufferGetBaseAddressOfPlane", base_of_plane as P),
        ("_CVPixelBufferGetIOSurface", surface_of as P),
        ("_CVPixelBufferGetExtendedPixels", extended as P),
        ("_CVPixelBufferFillExtendedPixels", fill_extended as P),
        ("_CVPixelBufferLockBaseAddress", lock as P),
        ("_CVPixelBufferUnlockBaseAddress", unlock as P),
        ("_CVPixelBufferCopyCreationAttributes", copy_attributes as P),
        ("_CVPixelBufferIsCompatibleWithAttributes", fits as P),
        ("_CVBufferSetAttachment", set_attachment as P),
        ("_CVBufferSetAttachments", set_attachments as P),
        ("_CVBufferGetAttachment", get_attachment as P),
        ("_CVBufferCopyAttachment", copy_attachment as P),
        ("_CVBufferHasAttachment", has_attachment as P),
        ("_CVBufferGetAttachments", get_attachments as P),
        ("_CVBufferCopyAttachments", copy_attachments as P),
        ("_CVBufferRemoveAttachment", remove_attachment as P),
        ("_CVBufferRemoveAllAttachments", remove_attachments as P),
        ("_CVBufferPropagateAttachments", pass_on as P),
        ("_CVImageBufferGetEncodedSize", encoded_size as P),
        ("_CVImageBufferGetDisplaySize", display_size as P),
        ("_CVImageBufferGetCleanRect", clean_rect as P),
        ("_CVImageBufferIsFlipped", is_flipped as P),
        ("_CVImageBufferGetColorSpace", colour_space as P),
        ("_CVPixelFormatDescriptionCreateWithPixelFormatType", describe as P),
        ("_CVIsCompressedPixelFormatAvailable", is_packed_format as P),
    ];
    syms.extend(all.iter().map(|&(n, f)| (n, f as usize)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use obuntu_abi_darwin::sysctl::{cf_release, cf_retain};
    use std::sync::atomic::{AtomicU64, Ordering};

    fn new(w: usize, h: usize, f: &[u8; 4]) -> Id {
        surface::surface_class();
        buffer_class();
        let mut b = NIL;
        assert_eq!(create(std::ptr::null(), w, h, formats::code(f), NIL, &mut b), DONE);
        b
    }

    #[test]
    fn a_picture_for_video_has_its_planes() {
        let b = new(1919, 1079, b"420v");
        assert_eq!((plane_count(b), is_planar(b), width(b), height(b)), (2, true, 1919, 1079));
        assert_eq!((width_of_plane(b, 1), height_of_plane(b, 1), row_of_plane(b, 1)), (960, 540, 1920));
        unsafe { std::ptr::write_bytes(base_of_plane(b, 1) as *mut u8, 128, row_of_plane(b, 1) * 540) };
        let s = surface_of(b);
        assert_eq!(surface::of(s).unwrap().bytes(1)[7], 128);
        // What keeps the surface has it after the buffer is gone.
        cf_retain(s);
        assert_eq!((obuntu_abi_objc::runtime::objc_retain_count(b), obuntu_abi_darwin::cf_extra::cf_get_type_id(b)), (1, TYPE_ID));
        cf_retain(b);
        release(b);
        release(b);
        assert_eq!(surface::of(s).unwrap().bytes(1)[7], 128);
        cf_release(s);
        let packed = new(100, 10, b"BGRA");
        assert_eq!((plane_count(packed), row(packed), size(packed)), (0, 448, 4480));
        let mut none = NIL;
        assert_eq!(create(std::ptr::null(), 8, 8, 0x1234_5678, NIL, &mut none), BAD_FORMAT);
        assert_eq!(create(std::ptr::null(), 0, 8, formats::BGRA, NIL, &mut none), BAD_SIZE);
    }

    #[test]
    fn what_is_attached_goes_along_or_stays() {
        let (a, b) = (new(8, 8, b"BGRA"), new(8, 8, b"BGRA"));
        set_attachment(a, text("CVImageBufferYCbCrMatrix"), text("ITU_R_709_2"), ALONG);
        set_attachment(a, text("here"), text("only"), NOT_ALONG);
        pass_on(a, b);
        let mut mode = 9;
        assert_eq!(string(get_attachment(b, text("CVImageBufferYCbCrMatrix"), &mut mode)).as_deref(), Some("ITU_R_709_2"));
        assert_eq!((mode, has_attachment(b, text("here"))), (ALONG, false));
        set_attachment(a, text("here"), text("only"), ALONG);
        assert!(get_attachments(a, NOT_ALONG).is_null());
        remove_attachments(a);
        assert!(!has_attachment(a, text("here")));
        let d = send(class("NSMutableDictionary"), "dictionary", &[]);
        for (k, v) in [("Width", 6), ("Height", 4), ("HorizontalOffset", 1)] {
            send(d, "setObject:forKey:", &[number(v) as usize, text(k) as usize]);
        }
        set_attachment(a, text("CVCleanAperture"), d, ALONG);
        let r = clean_rect(a);
        assert_eq!((r.origin.x, r.origin.y, r.size.width, display_size(a).height), (2.0, 2.0, 6.0, 4.0));
    }

    #[test]
    fn the_app_is_told_when_its_bytes_are_free() {
        static TOLD: AtomicU64 = AtomicU64::new(0);
        extern "C" fn free(context: u64, _: u64, size: u64, count: u64, at: *const usize) {
            assert_eq!((size, count, unsafe { *at.add(1) } != 0), (150, 2, true));
            TOLD.fetch_add(context, Ordering::SeqCst);
        }
        buffer_class();
        let bytes = vec![3u8; 150];
        let at = [bytes.as_ptr() as usize, bytes.as_ptr() as usize + 100];
        let mut b = NIL;
        let r = create_with_planes(std::ptr::null(), 10, 10, formats::code(b"420f"), bytes.as_ptr() as u64, 150, 2, at.as_ptr(), [10, 5].as_ptr(), [10, 5].as_ptr(), [10, 10].as_ptr(), free as *const () as usize, 7, NIL, &mut b);
        assert_eq!((r, base_of_plane(b, 1), surface_of(b)), (DONE, at[1], NIL));
        assert_eq!(TOLD.load(Ordering::SeqCst), 0);
        release(b);
        assert_eq!(TOLD.load(Ordering::SeqCst), 7);
        let d = describe(std::ptr::null(), formats::code(b"420f"));
        assert_eq!(list(send(d, "objectForKey:", &[text("Planes") as usize])).len(), 2);
    }
}
