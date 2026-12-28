//! `IOSurface`: a file in memory with a picture in it, and what there is to know of it in
//! front. A process that is sent the file has all of the same.

use crate::formats::{self, Plane, BGRA};
use obuntu_abi_darwin::mach_ipc::{fileport_makefd, fileport_makeport};
use obuntu_abi_foundation::support::*;
use obuntu_abi_objc::runtime::{class_createInstance, class_getMethodImplementation, objc_getClass};
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

extern "C" {
    fn memfd_create(name: *const c_char, flags: u32) -> c_int;
    fn ftruncate(fd: c_int, length: i64) -> c_int;
    fn lseek(fd: c_int, offset: i64, whence: c_int) -> i64;
    fn mmap(at: *mut c_void, n: usize, prot: c_int, flags: c_int, fd: c_int, from: i64) -> *mut c_void;
    fn munmap(at: *mut c_void, n: usize) -> c_int;
    fn close(fd: c_int) -> c_int;
}

const MAGIC: u64 = 0x494f_5355_5246_3032;
/// The picture begins on a page of its own.
const IN_FRONT: usize = 4096;
const MOST_PLANES: usize = 4;
const LARGEST: u32 = 16384;

/// What is in front of the picture.
#[repr(C)]
struct Shared {
    magic: u64,
    width: u32,
    height: u32,
    format: u32,
    id: u32,
    size: u32,
    /// None for a picture that is in one piece, which is the first of the planes then.
    planes: u32,
    plane: [Plane; MOST_PLANES],
    /// Counts what was written, for those who keep a copy.
    writes: AtomicU64,
    /// How many are showing it, in all processes.
    uses: AtomicU32,
}

/// An object of the class `IOSurface`.
#[repr(C)]
pub struct Surface {
    isa: usize,
    at: *mut Shared,
    mapped: usize,
    fd: c_int,
    purgeable: AtomicU32,
    /// What the app says of it: a dictionary.
    values: Mutex<usize>,
}

type S = *const c_void;
/// The surface at an address, if it is one.
pub fn of<'a>(s: S) -> Option<&'a Surface> {
    let is = s as usize >= 0x1000 && s as usize & 7 == 0 && unsafe { *(s as *const usize) } == surface_class() as usize;
    is.then(|| unsafe { &*(s as *const Surface) }).filter(|s| !s.at.is_null())
}
impl Surface {
    fn shared(&self) -> &Shared {
        unsafe { &*self.at }
    }
    pub fn width(&self) -> u32 {
        self.shared().width
    }
    pub fn height(&self) -> u32 {
        self.shared().height
    }
    pub fn format(&self) -> u32 {
        self.shared().format
    }
    pub fn size(&self) -> usize {
        self.shared().size as usize
    }
    pub fn id(&self) -> u32 {
        self.shared().id
    }
    /// How many planes it has; 0 if it is in one piece.
    pub fn planes(&self) -> usize {
        self.shared().planes as usize
    }
    /// One of its planes, or all of it.
    pub fn plane(&self, i: usize) -> Option<Plane> {
        (i < self.planes().max(1)).then(|| self.shared().plane[i])
    }
    pub fn base(&self) -> *mut u8 {
        (self.at as *mut u8).wrapping_add(IN_FRONT)
    }
    pub fn plane_base(&self, i: usize) -> Option<*mut u8> {
        self.plane(i).map(|p| self.base().wrapping_add(p.offset as usize))
    }
    /// The bytes of a plane, which others may be writing.
    pub fn bytes(&self, i: usize) -> &[u8] {
        let Some(p) = self.plane(i) else { return &[] };
        unsafe { std::slice::from_raw_parts(self.base().add(p.offset as usize), p.bytes_per_row as usize * p.height as usize) }
    }
    #[allow(clippy::mut_from_ref)]
    pub fn bytes_mut(&self, i: usize) -> &mut [u8] {
        let Some(p) = self.plane(i) else { return &mut [] };
        unsafe { std::slice::from_raw_parts_mut(self.base().add(p.offset as usize), p.bytes_per_row as usize * p.height as usize) }
    }
    pub fn writes(&self) -> u64 {
        self.shared().writes.load(Ordering::Acquire)
    }
    /// Something was written; what is drawn from it is drawn again.
    pub fn was_written(&self) -> u64 {
        obuntu_abi_darwin::runloop::SURFACE_WRITES.fetch_add(1, Ordering::Release);
        if !obuntu_abi_darwin::runloop::is_main_thread() {
            obuntu_abi_darwin::runloop::cf_runloop_wake_up(obuntu_abi_darwin::runloop::cf_runloop_get_main());
        }
        self.shared().writes.fetch_add(1, Ordering::AcqRel) + 1
    }
    pub fn is_in_use(&self) -> bool {
        self.shared().uses.load(Ordering::Acquire) > 0
    }
}

/// What a new surface is to be.
#[derive(Default, Debug)]
pub struct Wanted {
    pub width: u32,
    pub height: u32,
    pub format: u32,
    pub element: u32,
    pub row: u32,
    pub size: usize,
    pub planes: Vec<Plane>,
}
/// A new surface; the caller's to release. Null if it cannot be.
pub fn new(mut w: Wanted) -> *mut c_void {
    let null = std::ptr::null_mut();
    if w.width > LARGEST || w.height > LARGEST || w.planes.len() > MOST_PLANES {
        return null;
    }
    let mut count = w.planes.len();
    if w.planes.is_empty() {
        let known = formats::layout(w.format, w.width, w.height, 64).filter(|_| w.row == 0 && w.element == 0 || formats::is_planar(w.format));
        match known {
            Some((planes, size)) => {
                (w.planes, w.size) = (planes, w.size.max(size));
                count = if formats::is_planar(w.format) { w.planes.len() } else { 0 };
            }
            None => {
                let element = if w.element != 0 { w.element } else { formats::packed(w.format).unwrap_or(4) };
                let Some(row) = w.width.checked_mul(element) else { return null };
                let row = if w.row >= row { w.row } else { row };
                w.planes = vec![Plane { width: w.width, height: w.height, offset: 0, bytes_per_row: row, bytes_per_element: element }];
            }
        }
    }
    let needed = w.planes.iter().map(|p| p.offset as usize + p.bytes_per_row as usize * p.height as usize).max().unwrap_or(0).max(w.size);
    let Ok(size) = u32::try_from(needed) else { return null };
    if size == 0 {
        return null;
    }
    static IDS: AtomicU32 = AtomicU32::new(1);
    let mapped = IN_FRONT + needed;
    unsafe {
        const CLOSE_ON_EXEC: u32 = 1;
        let fd = memfd_create(c"obuntu-iosurf".as_ptr(), CLOSE_ON_EXEC);
        if fd < 0 {
            return null;
        }
        if ftruncate(fd, mapped as i64) != 0 {
            close(fd);
            return null;
        }
        let made = map(fd, mapped);
        if let Some(s) = of(made) {
            let mut plane = [Plane::default(); MOST_PLANES];
            plane[..w.planes.len()].copy_from_slice(&w.planes);
            s.at.write(Shared {
                magic: MAGIC,
                width: w.width,
                height: w.height,
                format: w.format,
                // Of all processes; the number of this one is in the upper half.
                id: std::process::id() << 16 | IDS.fetch_add(1, Ordering::Relaxed) & 0xffff,
                size,
                planes: count as u32,
                plane,
                writes: AtomicU64::new(1),
                uses: AtomicU32::new(0),
            });
        }
        made
    }
}
/// An object for a file with a surface in it, which it closes when it goes.
fn map(fd: c_int, mapped: usize) -> *mut c_void {
    const READ_WRITE: c_int = 3;
    const SHARED: c_int = 1;
    let at = unsafe { mmap(std::ptr::null_mut(), mapped, READ_WRITE, SHARED, fd, 0) };
    if at as isize == -1 {
        unsafe { close(fd) };
        return std::ptr::null_mut();
    }
    let o = surface_alloc(surface_class(), std::ptr::null());
    let s = unsafe { &mut *(o as *mut Surface) };
    (s.at, s.mapped, s.fd) = (at as *mut Shared, mapped, fd);
    o
}

pub fn surface_class() -> *mut c_void {
    static CLASS: OnceLock<usize> = OnceLock::new();
    *CLASS.get_or_init(|| {
        obuntu_abi_foundation::init_foundation_classes();
        let c = obuntu_abi_foundation::payload::subclass("IOSurface", "NSObject");
        methods(c, &[
            ("dealloc", surface_dealloc as P),
            ("initWithProperties:", surface_init as P),
            ("width", m_width as P),
            ("height", m_height as P),
            ("bytesPerRow", m_row as P),
            ("bytesPerElement", m_element as P),
            ("allocationSize", m_size as P),
            ("pixelFormat", m_format as P),
            ("baseAddress", m_base as P),
            ("planeCount", m_planes as P),
            ("surfaceID", m_id as P),
            ("seed", m_seed as P),
            ("widthOfPlaneAtIndex:", m_plane_width as P),
            ("heightOfPlaneAtIndex:", m_plane_height as P),
            ("bytesPerRowOfPlaneAtIndex:", m_plane_row as P),
            ("bytesPerElementOfPlaneAtIndex:", m_plane_element as P),
            ("baseAddressOfPlaneAtIndex:", m_plane_base as P),
            ("lockWithOptions:seed:", m_lock as P),
            ("unlockWithOptions:seed:", m_unlock as P),
            ("setAttachment:forKey:", m_set_value as P),
            ("attachmentForKey:", m_value as P),
            ("removeAttachmentForKey:", m_remove_value as P),
            ("allAttachments", m_values as P),
            ("incrementUseCount", m_use as P),
            ("decrementUseCount", m_end_use as P),
            ("isInUse", m_in_use as P),
        ]);
        obuntu_abi_foundation::payload::override_class_method(c as *mut _, "alloc", surface_alloc as P);
        obuntu_abi_foundation::toll_free::add_type("IOSurface", TYPE_ID);
        c as usize
    }) as *mut c_void
}
/// Above Core Foundation's own.
const TYPE_ID: usize = 300;
/// Room for all of a surface, with nothing in it.
extern "C-unwind" fn surface_alloc(c: Id, _: Sel) -> Id {
    class_createInstance(c as *const _, std::mem::size_of::<Surface>())
}
extern "C-unwind" fn surface_dealloc(o: Id, sel: Sel) {
    let s = unsafe { &mut *(o as *mut Surface) };
    if !s.at.is_null() {
        unsafe {
            munmap(s.at as *mut c_void, s.mapped);
            close(s.fd);
        }
        s.at = std::ptr::null_mut();
    }
    let values = std::mem::take(s.values.get_mut().unwrap_or_else(|e| e.into_inner()));
    obuntu_abi_objc::dispatch::objc_release(values as Id);
    let root = class_getMethodImplementation(objc_getClass(c"NSObject".as_ptr()), sel);
    let root: extern "C-unwind" fn(Id, Sel) = unsafe { std::mem::transmute(root) };
    root(o, sel);
}
extern "C-unwind" fn surface_init(o: Id, _: Sel, properties: Id) -> Id {
    // Made whole at once; what `alloc` gave has nothing in it.
    obuntu_abi_objc::dispatch::objc_release(o);
    iosurface_create(properties)
}

fn number(d: Id, key: &str) -> u64 {
    let v = send(d, "objectForKey:", &[text(key) as usize]);
    if v.is_null() { 0 } else { send(v, "longLongValue", &[]) as u64 }
}
pub extern "C" fn iosurface_create(properties: S) -> *mut c_void {
    let d = properties as Id;
    if d.is_null() {
        return std::ptr::null_mut();
    }
    let small = |k: &str| u32::try_from(number(d, k)).unwrap_or(u32::MAX);
    let planes = list(send(d, "objectForKey:", &[text("IOSurfacePlaneInfo") as usize]));
    let mut after = 0u64;
    let planes: Option<Vec<Plane>> = planes
        .into_iter()
        .map(|p| {
            let get = |k: &str| u32::try_from(number(p, k)).unwrap_or(u32::MAX);
            let (width, height) = (get("IOSurfacePlaneWidth"), get("IOSurfacePlaneHeight"));
            let element = get("IOSurfacePlaneBytesPerElement").max(1);
            let row = get("IOSurfacePlaneBytesPerRow").max(width.checked_mul(element)?);
            let there = !send(p, "objectForKey:", &[text("IOSurfacePlaneOffset") as usize]).is_null();
            let offset = if there { get("IOSurfacePlaneOffset") as u64 } else { after };
            after = (offset + row as u64 * height as u64).next_multiple_of(64);
            Some(Plane { width, height, offset: u32::try_from(offset).ok()?, bytes_per_row: row, bytes_per_element: element })
        })
        .collect();
    let Some(planes) = planes else { return std::ptr::null_mut() };
    let format = small("IOSurfacePixelFormat");
    new(Wanted {
        width: small("IOSurfaceWidth"),
        height: small("IOSurfaceHeight"),
        format: if format == 0 { BGRA } else { format },
        element: small("IOSurfaceBytesPerElement"),
        row: small("IOSurfaceBytesPerRow"),
        size: number(d, "IOSurfaceAllocSize") as usize,
        planes,
    })
}

// ---------------------------------------------------------------- What it is

pub extern "C" fn iosurface_get_width(s: S) -> usize {
    of(s).map_or(0, |s| s.width() as usize)
}
pub extern "C" fn iosurface_get_height(s: S) -> usize {
    of(s).map_or(0, |s| s.height() as usize)
}
pub extern "C" fn iosurface_get_bytes_per_row(s: S) -> usize {
    iosurface_get_bytes_per_row_of_plane(s, 0)
}
pub extern "C" fn iosurface_get_bytes_per_element(s: S) -> usize {
    iosurface_get_bytes_per_element_of_plane(s, 0)
}
pub extern "C" fn iosurface_get_alloc_size(s: S) -> usize {
    of(s).map_or(0, Surface::size)
}
pub extern "C" fn iosurface_get_pixel_format(s: S) -> u32 {
    of(s).map_or(0, Surface::format)
}
pub extern "C" fn iosurface_get_id(s: S) -> u32 {
    of(s).map_or(0, Surface::id)
}
pub extern "C" fn iosurface_get_base_address(s: *mut c_void) -> *mut c_void {
    iosurface_get_base_address_of_plane(s, 0)
}
pub extern "C" fn iosurface_get_plane_count(s: S) -> usize {
    of(s).map_or(0, Surface::planes)
}
fn plane(s: S, i: usize) -> Option<Plane> {
    of(s)?.plane(i)
}
pub extern "C" fn iosurface_get_width_of_plane(s: S, i: usize) -> usize {
    plane(s, i).map_or(0, |p| p.width as usize)
}
pub extern "C" fn iosurface_get_height_of_plane(s: S, i: usize) -> usize {
    plane(s, i).map_or(0, |p| p.height as usize)
}
pub extern "C" fn iosurface_get_bytes_per_row_of_plane(s: S, i: usize) -> usize {
    plane(s, i).map_or(0, |p| p.bytes_per_row as usize)
}
pub extern "C" fn iosurface_get_bytes_per_element_of_plane(s: S, i: usize) -> usize {
    plane(s, i).map_or(0, |p| p.bytes_per_element as usize)
}
pub extern "C" fn iosurface_get_base_address_of_plane(s: *mut c_void, i: usize) -> *mut c_void {
    let Some(s) = of(s) else { return std::ptr::null_mut() };
    // Who asks for it may write to it without a word.
    s.was_written();
    s.plane_base(i).unwrap_or(std::ptr::null_mut()) as *mut c_void
}
extern "C" fn iosurface_get_seed(s: S) -> u32 {
    of(s).map_or(0, |s| s.writes() as u32)
}
/// Rows begin on 64 bytes, and all else on 16.
extern "C" fn iosurface_align_property(key: S, value: usize) -> usize {
    let row = string(key as Id).is_some_and(|k| k.contains("BytesPerRow") || k.contains("Offset"));
    value.next_multiple_of(if row { 64 } else { 16 })
}
extern "C" fn iosurface_get_property_maximum(key: S) -> usize {
    match string(key as Id).as_deref() {
        Some("IOSurfaceWidth" | "IOSurfaceHeight" | "IOSurfacePlaneWidth" | "IOSurfacePlaneHeight") => LARGEST as usize,
        _ => u32::MAX as usize - IN_FRONT,
    }
}
extern "C" fn iosurface_get_type_id() -> usize {
    TYPE_ID
}

const READ_ONLY: u32 = 1;
const BAD_ARGUMENT: i32 = 0xe000_02c2u32 as i32;
pub extern "C" fn iosurface_lock(s: *mut c_void, _options: u32, seed: *mut u32) -> i32 {
    let Some(s) = of(s) else { return BAD_ARGUMENT };
    if !seed.is_null() {
        unsafe { *seed = s.writes() as u32 };
    }
    0
}
pub extern "C" fn iosurface_unlock(s: *mut c_void, options: u32, seed: *mut u32) -> i32 {
    let Some(s) = of(s) else { return BAD_ARGUMENT };
    if options & READ_ONLY == 0 {
        s.was_written();
    }
    if !seed.is_null() {
        unsafe { *seed = s.writes() as u32 };
    }
    0
}
extern "C" fn iosurface_increment_use_count(s: S) {
    if let Some(s) = of(s) {
        s.shared().uses.fetch_add(1, Ordering::AcqRel);
    }
}
extern "C" fn iosurface_decrement_use_count(s: S) {
    if let Some(s) = of(s) {
        let _ = s.shared().uses.try_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_sub(1));
    }
}
extern "C" fn iosurface_get_use_count(s: S) -> i32 {
    of(s).map_or(0, |s| s.shared().uses.load(Ordering::Acquire) as i32)
}
extern "C" fn iosurface_is_in_use(s: S) -> bool {
    of(s).is_some_and(Surface::is_in_use)
}
extern "C" fn iosurface_set_purgeable(s: S, state: u32, before: *mut u32) -> i32 {
    // Its contents always stay; the state is what the app last said.
    const KEEP: u32 = 3;
    let Some(s) = of(s) else { return BAD_ARGUMENT };
    let was = if state == KEEP { s.purgeable.load(Ordering::Acquire) } else { s.purgeable.swap(state, Ordering::AcqRel) };
    if !before.is_null() {
        unsafe { *before = was };
    }
    0
}

// ---------------------------------------------------------------- What the app says of it

/// Works on the dictionary, which is made when it is first needed.
fn values<R>(s: S, usual: R, f: impl FnOnce(Id) -> R) -> R {
    let Some(s) = of(s) else { return usual };
    let mut v = s.values.lock().unwrap_or_else(|e| e.into_inner());
    if *v == 0 {
        *v = send(send(class("NSMutableDictionary"), "alloc", &[]), "init", &[]) as usize;
    }
    f(*v as Id)
}
extern "C" fn iosurface_set_value(s: S, key: S, value: S) {
    values(s, (), |d| drop_id(send(d, "setObject:forKey:", &[value as usize, key as usize])));
}
/// For messages whose answer is of no use.
pub(crate) fn drop_id(_: Id) {}
extern "C" fn iosurface_set_values(s: S, all: S) {
    values(s, (), |d| drop_id(send(d, "addEntriesFromDictionary:", &[all as usize])));
}
extern "C" fn iosurface_copy_value(s: S, key: S) -> Id {
    values(s, NIL, |d| objc_retain(send(d, "objectForKey:", &[key as usize])))
}
extern "C" fn iosurface_copy_all_values(s: S) -> Id {
    values(s, NIL, |d| send(d, "copy", &[]))
}
extern "C" fn iosurface_remove_value(s: S, key: S) {
    values(s, (), |d| drop_id(send(d, "removeObjectForKey:", &[key as usize])));
}
extern "C" fn iosurface_remove_all_values(s: S) {
    values(s, (), |d| drop_id(send(d, "removeAllObjects", &[])));
}

// ---------------------------------------------------------------- To other processes

/// Ports given out where there is no broker to have them from.
static OWN_PORTS: Mutex<Option<HashMap<u32, c_int>>> = Mutex::new(None);

pub extern "C" fn iosurface_create_mach_port(s: S) -> u32 {
    let Some(s) = of(s) else { return 0 };
    let mut port = 0;
    if fileport_makeport(s.fd, &mut port) == 0 && port != 0 {
        return port;
    }
    static NEXT: AtomicU32 = AtomicU32::new(0x7000_0001);
    extern "C" {
        fn dup(fd: c_int) -> c_int;
    }
    let fd = unsafe { dup(s.fd) };
    if fd < 0 {
        return 0;
    }
    let port = NEXT.fetch_add(1, Ordering::Relaxed);
    OWN_PORTS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().insert(port, fd);
    port
}
pub extern "C" fn iosurface_lookup_from_mach_port(port: u32) -> *mut c_void {
    let null = std::ptr::null_mut();
    if port == 0 {
        return null;
    }
    extern "C" {
        fn dup(fd: c_int) -> c_int;
    }
    let mut fd = fileport_makefd(port);
    if fd < 0 {
        let own = OWN_PORTS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|p| p.get(&port).copied());
        fd = own.map_or(-1, |f| unsafe { dup(f) });
    }
    if fd < 0 {
        return null;
    }
    const FROM_END: c_int = 2;
    let there = unsafe { lseek(fd, 0, FROM_END) }.max(0) as usize;
    if there <= IN_FRONT {
        unsafe { close(fd) };
        return null;
    }
    let made = map(fd, there);
    // Another process wrote it: all it says has to fit in the file.
    let fits = of(made).is_some_and(|s| {
        let h = s.shared();
        let end = |p: &Plane| p.offset as u64 + p.bytes_per_row as u64 * p.height as u64;
        let room = (there - IN_FRONT) as u64;
        h.magic == MAGIC && h.planes as usize <= MOST_PLANES && h.width <= LARGEST && h.height <= LARGEST && h.size as u64 <= room && h.plane[..(h.planes as usize).max(1)].iter().all(|p| end(p) <= room)
    });
    if !fits && !made.is_null() {
        obuntu_abi_objc::dispatch::objc_release(made);
        return null;
    }
    made
}

// ---------------------------------------------------------------- Messages

extern "C-unwind" fn m_width(s: S, _: Sel) -> usize {
    iosurface_get_width(s)
}
extern "C-unwind" fn m_height(s: S, _: Sel) -> usize {
    iosurface_get_height(s)
}
extern "C-unwind" fn m_row(s: S, _: Sel) -> usize {
    iosurface_get_bytes_per_row(s)
}
extern "C-unwind" fn m_element(s: S, _: Sel) -> usize {
    iosurface_get_bytes_per_element(s)
}
extern "C-unwind" fn m_size(s: S, _: Sel) -> usize {
    iosurface_get_alloc_size(s)
}
extern "C-unwind" fn m_format(s: S, _: Sel) -> u32 {
    iosurface_get_pixel_format(s)
}
extern "C-unwind" fn m_base(s: Id, _: Sel) -> Id {
    iosurface_get_base_address(s)
}
extern "C-unwind" fn m_planes(s: S, _: Sel) -> usize {
    iosurface_get_plane_count(s)
}
extern "C-unwind" fn m_id(s: S, _: Sel) -> u32 {
    iosurface_get_id(s)
}
extern "C-unwind" fn m_seed(s: S, _: Sel) -> u32 {
    iosurface_get_seed(s)
}
extern "C-unwind" fn m_plane_width(s: S, _: Sel, i: usize) -> usize {
    iosurface_get_width_of_plane(s, i)
}
extern "C-unwind" fn m_plane_height(s: S, _: Sel, i: usize) -> usize {
    iosurface_get_height_of_plane(s, i)
}
extern "C-unwind" fn m_plane_row(s: S, _: Sel, i: usize) -> usize {
    iosurface_get_bytes_per_row_of_plane(s, i)
}
extern "C-unwind" fn m_plane_element(s: S, _: Sel, i: usize) -> usize {
    iosurface_get_bytes_per_element_of_plane(s, i)
}
extern "C-unwind" fn m_plane_base(s: Id, _: Sel, i: usize) -> Id {
    iosurface_get_base_address_of_plane(s, i)
}
extern "C-unwind" fn m_lock(s: Id, _: Sel, options: u32, seed: *mut u32) -> i32 {
    iosurface_lock(s, options, seed)
}
extern "C-unwind" fn m_unlock(s: Id, _: Sel, options: u32, seed: *mut u32) -> i32 {
    iosurface_unlock(s, options, seed)
}
extern "C-unwind" fn m_set_value(s: S, _: Sel, value: S, key: S) {
    iosurface_set_value(s, key, value);
}
extern "C-unwind" fn m_value(s: S, _: Sel, key: S) -> Id {
    objc_autorelease(iosurface_copy_value(s, key))
}
extern "C-unwind" fn m_remove_value(s: S, _: Sel, key: S) {
    iosurface_remove_value(s, key);
}
extern "C-unwind" fn m_values(s: S, _: Sel) -> Id {
    objc_autorelease(iosurface_copy_all_values(s))
}
extern "C-unwind" fn m_use(s: S, _: Sel) {
    iosurface_increment_use_count(s);
}
extern "C-unwind" fn m_end_use(s: S, _: Sel) {
    iosurface_decrement_use_count(s);
}
extern "C-unwind" fn m_in_use(s: S, _: Sel) -> bool {
    iosurface_is_in_use(s)
}

pub(crate) fn register(syms: &mut HashMap<&'static str, usize>) {
    surface_class();
    let all: &[(&'static str, P)] = &[
        ("_IOSurfaceCreate", iosurface_create as P),
        ("_IOSurfaceGetWidth", iosurface_get_width as P),
        ("_IOSurfaceGetHeight", iosurface_get_height as P),
        ("_IOSurfaceGetBytesPerRow", iosurface_get_bytes_per_row as P),
        ("_IOSurfaceGetBytesPerElement", iosurface_get_bytes_per_element as P),
        ("_IOSurfaceGetAllocSize", iosurface_get_alloc_size as P),
        ("_IOSurfaceGetPixelFormat", iosurface_get_pixel_format as P),
        ("_IOSurfaceGetID", iosurface_get_id as P),
        ("_IOSurfaceGetSeed", iosurface_get_seed as P),
        ("_IOSurfaceGetBaseAddress", iosurface_get_base_address as P),
        ("_IOSurfaceGetPlaneCount", iosurface_get_plane_count as P),
        ("_IOSurfaceGetWidthOfPlane", iosurface_get_width_of_plane as P),
        ("_IOSurfaceGetHeightOfPlane", iosurface_get_height_of_plane as P),
        ("_IOSurfaceGetBytesPerRowOfPlane", iosurface_get_bytes_per_row_of_plane as P),
        ("_IOSurfaceGetBytesPerElementOfPlane", iosurface_get_bytes_per_element_of_plane as P),
        ("_IOSurfaceGetBaseAddressOfPlane", iosurface_get_base_address_of_plane as P),
        ("_IOSurfaceAlignProperty", iosurface_align_property as P),
        ("_IOSurfaceGetPropertyMaximum", iosurface_get_property_maximum as P),
        ("_IOSurfaceGetTypeID", iosurface_get_type_id as P),
        ("_IOSurfaceLock", iosurface_lock as P),
        ("_IOSurfaceUnlock", iosurface_unlock as P),
        ("_IOSurfaceIncrementUseCount", iosurface_increment_use_count as P),
        ("_IOSurfaceDecrementUseCount", iosurface_decrement_use_count as P),
        ("_IOSurfaceGetUseCount", iosurface_get_use_count as P),
        ("_IOSurfaceIsInUse", iosurface_is_in_use as P),
        ("_IOSurfaceSetPurgeable", iosurface_set_purgeable as P),
        ("_IOSurfaceSetValue", iosurface_set_value as P),
        ("_IOSurfaceSetValues", iosurface_set_values as P),
        ("_IOSurfaceCopyValue", iosurface_copy_value as P),
        ("_IOSurfaceCopyAllValues", iosurface_copy_all_values as P),
        ("_IOSurfaceRemoveValue", iosurface_remove_value as P),
        ("_IOSurfaceRemoveAllValues", iosurface_remove_all_values as P),
        ("_IOSurfaceCreateMachPort", iosurface_create_mach_port as P),
        ("_IOSurfaceLookupFromMachPort", iosurface_lookup_from_mach_port as P),
    ];
    syms.extend(all.iter().map(|&(n, f)| (n, f as usize)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use obuntu_abi_darwin::sysctl::{cf_release, cf_retain};
    use obuntu_abi_foundation::values::nsnumber_int;

    fn dict(all: &[(&str, Id)]) -> Id {
        let d = send(class("NSMutableDictionary"), "dictionary", &[]);
        all.iter().for_each(|(k, v)| drop_id(send(d, "setObject:forKey:", &[*v as usize, text(k) as usize])));
        d
    }

    #[test]
    fn a_surface_is_the_same_on_both_sides_of_a_port() {
        surface_class();
        let n = |i: i64| nsnumber_int(i);
        let s = iosurface_create(dict(&[("IOSurfaceWidth", n(64)), ("IOSurfaceHeight", n(32)), ("IOSurfacePixelFormat", n(formats::code(b"420v") as i64))]));
        assert_eq!((iosurface_get_plane_count(s), iosurface_get_height_of_plane(s, 1), iosurface_get_bytes_per_element_of_plane(s, 1)), (2, 16, 2));
        let port = iosurface_create_mach_port(s);
        let other = iosurface_lookup_from_mach_port(port);
        assert!(!other.is_null() && other != s);
        assert_eq!((iosurface_get_id(other), iosurface_get_plane_count(other)), (iosurface_get_id(s), 2));
        let seed = iosurface_get_seed(other);
        iosurface_lock(s, 0, std::ptr::null_mut());
        unsafe { *(iosurface_get_base_address_of_plane(s, 1) as *mut u8).add(5) = 77 };
        iosurface_unlock(s, 0, std::ptr::null_mut());
        assert_eq!(of(other).unwrap().bytes(1)[5], 77);
        assert!(iosurface_get_seed(other) > seed, "it is told of what was written");
        iosurface_increment_use_count(other);
        assert!(iosurface_is_in_use(s));
        cf_release(other);
        iosurface_decrement_use_count(s);
        assert!(!iosurface_is_in_use(s));
        cf_retain(s);
        cf_release(s);
        assert!(of(s).is_some());
        cf_release(s);
    }

    #[test]
    fn planes_and_values_are_as_the_app_says() {
        surface_class();
        let n = |i: i64| nsnumber_int(i);
        let plane = |w, h, o, r| dict(&[("IOSurfacePlaneWidth", n(w)), ("IOSurfacePlaneHeight", n(h)), ("IOSurfacePlaneOffset", n(o)), ("IOSurfacePlaneBytesPerRow", n(r))]);
        let s = iosurface_create(dict(&[
            ("IOSurfaceWidth", n(10)),
            ("IOSurfaceHeight", n(4)),
            ("IOSurfaceAllocSize", n(4096)),
            ("IOSurfacePlaneInfo", array(vec![plane(10, 4, 0, 256), plane(5, 2, 2048, 128)])),
        ]));
        assert_eq!((iosurface_get_alloc_size(s), iosurface_get_bytes_per_row_of_plane(s, 1)), (4096, 128));
        assert_eq!(iosurface_get_base_address_of_plane(s, 1) as usize - iosurface_get_base_address(s) as usize, 2048);
        iosurface_set_value(s, text("k"), text("v"));
        assert_eq!(string(iosurface_copy_value(s, text("k"))).as_deref(), Some("v"));
        iosurface_remove_value(s, text("k"));
        assert!(iosurface_copy_value(s, text("k")).is_null());
        cf_release(s);
        assert!(iosurface_create(std::ptr::null()).is_null());
        assert!(iosurface_create(dict(&[("IOSurfaceWidth", n(1 << 20)), ("IOSurfaceHeight", n(4))])).is_null());
    }
}
