//! OpenGL for apps: `CGLContext`, `NSOpenGLContext`, `NSOpenGLPixelFormat` and `NSOpenGLView` over
//! the system's own OpenGL, by way of EGL. A context draws to a buffer of its view's size, and
//! each finished frame is put where the view is.

use obuntu_abi_foundation::payload::override_method;
use obuntu_abi_foundation::props;
use obuntu_abi_foundation::support::*;
use obuntu_abi_objc::runtime::{class_getMethodImplementation, objc_release, object_getClass, ObjcClass};
use obuntu_abi_objc::selector::intern_sel;
use obuntu_bridge_cg::{CGImage, CGRect};
use std::cell::Cell;
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------- EGL and GL

type Ptr = *mut c_void;
macro_rules! library {
    ($name:ident { $($f:ident: $n:literal ($($a:ty),*) $(-> $r:ty)?;)* }) => {
        #[allow(non_snake_case)]
        struct $name { $($f: unsafe extern "C" fn($($a),*) $(-> $r)?,)* }
        impl $name {
            fn load(find: impl Fn(&CStr) -> Ptr) -> Option<Self> {
                // SAFETY: each is a function of that name and shape.
                Some(Self { $($f: { let p = find($n); if p.is_null() { return None } unsafe { std::mem::transmute::<Ptr, unsafe extern "C" fn($($a),*) $(-> $r)?>(p) } },)* })
            }
        }
    };
}
library!(Egl {
    proc_address: c"eglGetProcAddress" (*const c_char) -> Ptr;
    initialize: c"eglInitialize" (Ptr, *mut c_int, *mut c_int) -> u32;
    bind_api: c"eglBindAPI" (u32) -> u32;
    choose: c"eglChooseConfig" (Ptr, *const c_int, *mut Ptr, c_int, *mut c_int) -> u32;
    attribute: c"eglGetConfigAttrib" (Ptr, Ptr, c_int, *mut c_int) -> u32;
    create_context: c"eglCreateContext" (Ptr, Ptr, Ptr, *const c_int) -> Ptr;
    destroy_context: c"eglDestroyContext" (Ptr, Ptr) -> u32;
    create_pbuffer: c"eglCreatePbufferSurface" (Ptr, Ptr, *const c_int) -> Ptr;
    destroy_surface: c"eglDestroySurface" (Ptr, Ptr) -> u32;
    make_current: c"eglMakeCurrent" (Ptr, Ptr, Ptr, Ptr) -> u32;
    get_display: c"eglGetDisplay" (Ptr) -> Ptr;
});
library!(Gl {
    get_integer: c"glGetIntegerv" (u32, *mut c_int);
    bind_framebuffer: c"glBindFramebuffer" (u32, u32);
    bind_buffer: c"glBindBuffer" (u32, u32);
    pixel_store: c"glPixelStorei" (u32, c_int);
    read_buffer: c"glReadBuffer" (u32);
    read_pixels: c"glReadPixels" (c_int, c_int, c_int, c_int, u32, u32, Ptr);
    tex_image: c"glTexImage2D" (u32, c_int, c_int, c_int, c_int, c_int, u32, u32, *const c_void);
    get_error: c"glGetError" () -> u32;
});
struct System {
    egl: Egl,
    gl: Gl,
    display: Ptr,
}
// SAFETY: functions, and a display that any thread may use.
unsafe impl Send for System {}
unsafe impl Sync for System {}
/// The program is on its way out, and the driver with it: what is left goes with them.
static ENDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
extern "C" fn ending() {
    ENDING.store(true, Ordering::Release);
}
extern "C" {
    fn atexit(f: extern "C" fn()) -> c_int;
    fn dlopen(name: *const c_char, how: c_int) -> Ptr;
    fn dlsym(library: Ptr, name: *const c_char) -> Ptr;
}
const OPENGL: u32 = 0x30a2;
fn system() -> Option<&'static System> {
    static S: OnceLock<Option<System>> = OnceLock::new();
    S.get_or_init(|| {
        const LAZY_GLOBAL: c_int = 0x101;
        // SAFETY: the system's own library, by its documented functions.
        unsafe {
            let lib = dlopen(c"libEGL.so.1".as_ptr(), LAZY_GLOBAL);
            if lib.is_null() {
                return None;
            }
            let egl = Egl::load(|n| dlsym(lib, n.as_ptr()))?;
            let display = display(&egl)?;
            (egl.bind_api)(OPENGL);
            let gl = Gl::load(|n| (egl.proc_address)(n.as_ptr()))?;
            // Before the driver's own, which are there already.
            atexit(ending);
            Some(System { egl, gl, display })
        }
    })
    .as_ref()
}
/// A display that needs no window: any of the graphics cards'.
unsafe fn display(egl: &Egl) -> Option<Ptr> {
    const SURFACELESS: u32 = 0x31dd;
    const DEVICE: u32 = 0x313f;
    // SAFETY: extension functions by their documented shapes, used only where they are.
    unsafe {
        let works = |d: Ptr| !d.is_null() && (egl.initialize)(d, std::ptr::null_mut(), std::ptr::null_mut()) != 0;
        let of = (egl.proc_address)(c"eglGetPlatformDisplayEXT".as_ptr());
        if !of.is_null() {
            let of: unsafe extern "C" fn(u32, Ptr, *const c_int) -> Ptr = std::mem::transmute(of);
            let d = of(SURFACELESS, std::ptr::null_mut(), std::ptr::null());
            if works(d) {
                return Some(d);
            }
            let list = (egl.proc_address)(c"eglQueryDevicesEXT".as_ptr());
            if !list.is_null() {
                let list: unsafe extern "C" fn(c_int, *mut Ptr, *mut c_int) -> u32 = std::mem::transmute(list);
                let (mut all, mut n) = ([std::ptr::null_mut(); 16], 0);
                list(16, all.as_mut_ptr(), &mut n);
                for &device in &all[..n.clamp(0, 16) as usize] {
                    let d = of(DEVICE, device, std::ptr::null());
                    if works(d) {
                        return Some(d);
                    }
                }
            }
        }
        let d = (egl.get_display)(std::ptr::null_mut());
        works(d).then_some(d)
    }
}
/// A function of OpenGL by name. macOS has some that began as extensions of Apple's under their
/// old names, which do the same as those of today.
pub fn function(name: &str) -> Option<usize> {
    let s = system()?;
    let look = |n: &str| {
        let c = CString::new(n).ok()?;
        // SAFETY: a name.
        let p = unsafe { (s.egl.proc_address)(c.as_ptr()) } as usize;
        (p != 0).then_some(p)
    };
    match name {
        "glFlushRenderAPPLE" => look("glFlush"),
        "glFinishRenderAPPLE" => look("glFinish"),
        "glSwapAPPLE" => Some(swap_current as *const () as usize),
        _ => match name.strip_suffix("APPLE") {
            Some(plain) => ["VertexArray", "FlushMappedBuffer", "Sync"].iter().any(|k| plain.contains(k)).then(|| look(plain))?,
            None => look(name),
        },
    }
}

// ---------------------------------------------------------------- Pixel formats

const NO_ERROR: i32 = 0;
const BAD_ATTRIBUTE: i32 = 10000;
const BAD_PIXEL_FORMAT: i32 = 10002;
const BAD_CONTEXT: i32 = 10004;
const BAD_DISPLAY: i32 = 10006;
const BAD_VALUE: i32 = 10008;
const BAD_ALLOC: i32 = 10016;

const DOUBLE: i32 = 5;
const COLOUR_SIZE: i32 = 8;
const ALPHA_SIZE: i32 = 11;
const DEPTH_SIZE: i32 = 12;
const STENCIL_SIZE: i32 = 13;
const SAMPLE_BUFFERS: i32 = 55;
const SAMPLES: i32 = 56;
const PROFILE: i32 = 99;
const LEGACY: i32 = 0x1000;
/// Those that are followed by a number; the others are there or not.
const WITH_VALUE: [i32; 14] = [7, COLOUR_SIZE, ALPHA_SIZE, DEPTH_SIZE, STENCIL_SIZE, 14, SAMPLE_BUFFERS, SAMPLES, 70, 84, PROFILE, 104, 128, 131];

struct Format {
    uses: AtomicU32,
    config: usize,
    asked: HashMap<i32, i32>,
}
fn format<'a>(f: P) -> Option<&'a Format> {
    // SAFETY: one made below, or none.
    unsafe { f.cast::<Format>().as_ref() }
}
fn choose(attributes: *const i32) -> Result<*mut Format, i32> {
    let mut asked = HashMap::new();
    let mut at = attributes;
    // SAFETY: a list that ends in nought.
    unsafe {
        while !at.is_null() && *at != 0 {
            let k = *at;
            at = at.add(1);
            if WITH_VALUE.contains(&k) {
                asked.insert(k, *at);
                at = at.add(1);
            } else {
                asked.insert(k, 1);
            }
        }
    }
    let s = system().ok_or(BAD_DISPLAY)?;
    let of = |k: i32| asked.get(&k).copied().unwrap_or(0);
    const SURFACE: [c_int; 2] = [0x3033, 1];
    const FOR_OPENGL: [c_int; 2] = [0x3040, 8];
    const RGB: [c_int; 6] = [0x3024, 8, 0x3023, 8, 0x3022, 8];
    const END: c_int = 0x3038;
    // As a Mac does, fewer samples rather than none.
    let mut samples = if of(SAMPLE_BUFFERS) > 0 || of(SAMPLES) > 0 { of(SAMPLES).max(1) } else { 0 };
    loop {
        let mut want: Vec<c_int> = [&SURFACE[..], &FOR_OPENGL, &RGB].concat();
        want.extend([0x3021, of(ALPHA_SIZE).clamp(0, 8), 0x3025, of(DEPTH_SIZE).clamp(0, 24), 0x3026, of(STENCIL_SIZE).clamp(0, 8), 0x3032, (samples > 1) as c_int, 0x3031, if samples > 1 { samples } else { 0 }, END]);
        let (mut all, mut n) = ([std::ptr::null_mut(); 64], 0);
        // SAFETY: a list that ends, and room for 64.
        let ok = unsafe { (s.egl.choose)(s.display, want.as_ptr(), all.as_mut_ptr(), 64, &mut n) } != 0;
        if ok && n > 0 {
            let value = |c: Ptr, k: c_int| {
                let mut v = 0;
                // SAFETY: a configuration of this display's.
                unsafe { (s.egl.attribute)(s.display, c, k, &mut v) };
                v
            };
            // Eight bits a colour, which is what a window shows: EGL has deeper ones first.
            let c = all[..n as usize].iter().copied().find(|&c| value(c, 0x3024) == 8).unwrap_or(all[0]);
            for (k, of) in [(COLOUR_SIZE, 0x3020), (ALPHA_SIZE, 0x3021), (DEPTH_SIZE, 0x3025), (STENCIL_SIZE, 0x3026), (SAMPLE_BUFFERS, 0x3032), (SAMPLES, 0x3031)] {
                asked.insert(k, value(c, of));
            }
            asked.entry(PROFILE).or_insert(LEGACY);
            return Ok(Box::into_raw(Box::new(Format { uses: AtomicU32::new(1), config: c as usize, asked })));
        }
        if samples <= 1 {
            return Err(BAD_PIXEL_FORMAT);
        }
        samples /= 2;
    }
}
extern "C" fn cgl_choose(attributes: *const i32, out: *mut *mut Format, screens: *mut i32) -> i32 {
    let r = choose(attributes);
    // SAFETY: the caller's variables.
    unsafe {
        if !screens.is_null() {
            *screens = r.is_ok() as i32;
        }
        if out.is_null() {
            return BAD_VALUE;
        }
        *out = r.as_ref().map_or(std::ptr::null_mut(), |f| *f);
    }
    // A format there is none of is no error, only none.
    match r {
        Err(BAD_PIXEL_FORMAT) | Ok(_) => NO_ERROR,
        Err(e) => e,
    }
}
extern "C" fn cgl_format_retain(f: *mut Format) -> *mut Format {
    if let Some(f) = format(f.cast()) {
        f.uses.fetch_add(1, Ordering::Relaxed);
    }
    f
}
extern "C" fn cgl_format_release(f: *mut Format) -> i32 {
    match format(f.cast()) {
        Some(x) => {
            if x.uses.fetch_sub(1, Ordering::AcqRel) == 1 {
                // SAFETY: nobody has it any more.
                drop(unsafe { Box::from_raw(f) });
            }
            NO_ERROR
        }
        None => BAD_PIXEL_FORMAT,
    }
}
fn told(f: &Format, k: i32) -> i32 {
    const VIRTUAL_SCREENS: i32 = 128;
    const ACCELERATED: i32 = 73;
    const SCREENS: i32 = 84;
    // One graphics card draws for all of them, whichever were asked for.
    if k == SCREENS {
        return obuntu_bridge_cg::displays().iter().enumerate().fold(0, |m, (i, _)| m | 1 << i);
    }
    f.asked.get(&k).copied().unwrap_or(matches!(k, VIRTUAL_SCREENS | ACCELERATED) as i32)
}
extern "C" fn cgl_describe(f: *mut Format, _screen: i32, k: i32, out: *mut i32) -> i32 {
    let Some(f) = format(f.cast()).filter(|_| !out.is_null()) else { return BAD_PIXEL_FORMAT };
    // SAFETY: the caller's variable.
    unsafe { *out = told(f, k) };
    NO_ERROR
}

// ---------------------------------------------------------------- Contexts

#[derive(Default)]
struct Target {
    surface: usize,
    size: (i32, i32),
    /// The view it draws for, and the size that has in pixels.
    view: Weak,
    wanted: (i32, i32),
}
struct Context {
    uses: AtomicU32,
    context: usize,
    format: *mut Format,
    target: Mutex<Target>,
    settings: Mutex<HashMap<i32, i32>>,
    shown: Mutex<Option<Instant>>,
    /// `CGLLockContext`, which a thread may take more than once.
    turn: (Mutex<(u64, u32)>, std::sync::Condvar),
}
// SAFETY: what is behind its pointers is only used through functions made for that.
unsafe impl Send for Context {}
unsafe impl Sync for Context {}
thread_local!(static CURRENT: Cell<*const Context> = const { Cell::new(std::ptr::null()) });
const SWAP_INTERVAL: i32 = 222;
const OPACITY: i32 = 236;

fn context<'a>(c: P) -> Option<&'a Context> {
    // SAFETY: one made below, or none.
    unsafe { c.cast::<Context>().as_ref() }
}
fn locked<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
fn new_context(f: *mut Format, share: P) -> Result<*const Context, i32> {
    let s = system().ok_or(BAD_DISPLAY)?;
    let of = format(f.cast()).ok_or(BAD_PIXEL_FORMAT)?;
    let profile = told(of, PROFILE);
    const END: c_int = 0x3038;
    // A Mac's core contexts are 4.1 whichever version was asked for, and at least that is here.
    let core = [0x3098, 4, 0x30fb, 1, 0x30fd, 1, END];
    let old = [END];
    let shared = context(share).map_or(std::ptr::null_mut(), |c| c.context as Ptr);
    // SAFETY: a configuration of the display's, and a list that ends.
    let c = unsafe {
        (s.egl.bind_api)(OPENGL);
        (s.egl.create_context)(s.display, of.config as Ptr, shared, if profile == LEGACY { old.as_ptr() } else { core.as_ptr() })
    };
    if c.is_null() {
        return Err(BAD_ALLOC);
    }
    let settings = HashMap::from([(SWAP_INTERVAL, 0), (OPACITY, 1)]);
    Ok(Box::into_raw(Box::new(Context { uses: AtomicU32::new(1), context: c as usize, format: cgl_format_retain(f), target: Mutex::default(), settings: Mutex::new(settings), shown: Mutex::new(None), turn: Default::default() })))
}
/// Gives a context a buffer of the size its view has, when it has another.
fn fit(c: &Context) -> Option<Ptr> {
    let s = system()?;
    let mut t = locked(&c.target);
    let want = (t.wanted.0.max(1), t.wanted.1.max(1));
    if t.surface == 0 || t.size != want {
        const WIDTH: c_int = 0x3057;
        const HEIGHT: c_int = 0x3056;
        const END: c_int = 0x3038;
        let of = format(c.format.cast())?;
        // SAFETY: a configuration that can have such buffers.
        let new = unsafe { (s.egl.create_pbuffer)(s.display, of.config as Ptr, [WIDTH, want.0, HEIGHT, want.1, END].as_ptr()) };
        if new.is_null() {
            return None;
        }
        let old = std::mem::replace(&mut t.surface, new as usize);
        t.size = want;
        if old != 0 {
            // One that is in use goes once it is not.
            // SAFETY: made here before.
            unsafe { (s.egl.destroy_surface)(s.display, old as Ptr) };
        }
    }
    Some(t.surface as Ptr)
}
/// Sees what size the view is now. Views are the main thread's; another keeps to what is known.
fn measure(c: &Context) {
    let v = locked(&c.target).view.get();
    if v.is_null() {
        return;
    }
    let f = crate::state::store().lock().ok().and_then(|s| s.views.get(&(v as usize)).map(|v| v.frame.size));
    let Some(f) = f else { return };
    let fine = props::load(v, "wantsBestResolutionOpenGLSurface") != 0;
    let scale = if fine { obuntu_bridge_wayland::window_scale().max(1) as f64 } else { 1.0 };
    let px = |v: f64| (v * scale).round().clamp(1.0, 16384.0) as i32;
    locked(&c.target).wanted = (px(f.width), px(f.height));
}
fn make_current(c: *const Context) -> i32 {
    if ENDING.load(Ordering::Acquire) {
        return BAD_CONTEXT;
    }
    let Some(s) = system() else { return BAD_DISPLAY };
    let none = std::ptr::null_mut();
    let Some(x) = context(c.cast()) else {
        // SAFETY: lets go of what this thread has.
        unsafe { (s.egl.make_current)(s.display, none, none, none) };
        CURRENT.set(std::ptr::null());
        return NO_ERROR;
    };
    measure(x);
    let Some(surface) = fit(x) else { return BAD_ALLOC };
    // SAFETY: a context and a buffer made for one another.
    let ok = unsafe {
        (s.egl.bind_api)(OPENGL);
        (s.egl.make_current)(s.display, surface, surface, x.context as Ptr)
    };
    if ok == 0 {
        return BAD_CONTEXT;
    }
    CURRENT.set(c);
    NO_ERROR
}
/// Reads the finished frame and shows it.
fn flush(c: *const Context) -> i32 {
    let (Some(s), Some(x)) = (system(), context(c.cast())) else { return BAD_CONTEXT };
    let before = CURRENT.get();
    if before != c && make_current(c) != NO_ERROR {
        return BAD_CONTEXT;
    }
    let (w, h) = locked(&x.target).size;
    let mut raw = vec![0u8; w as usize * h as usize * 4];
    const READ_FRAMEBUFFER: (u32, u32) = (0x8ca8, 0x8caa);
    const PACK_BUFFER: (u32, u32) = (0x88eb, 0x88ed);
    const READ_BUFFER: u32 = 0x0c02;
    const PACK: [(u32, c_int); 4] = [(0x0d05, 4), (0x0d02, 0), (0x0d03, 0), (0x0d04, 0)];
    const BACK: u32 = 0x0405;
    const FRONT: u32 = 0x0404;
    const RGBA: u32 = 0x1908;
    const BYTES: u32 = 0x1401;
    let g = &s.gl;
    let doubled = format(x.format.cast()).is_some_and(|f| told(f, DOUBLE) != 0);
    // SAFETY: this thread has the context, and `raw` has room for all of it. What is changed to
    // read it is put back.
    unsafe {
        let ask = |k: u32| {
            let mut v = 0;
            (g.get_integer)(k, &mut v);
            v
        };
        let (frame, pack) = (ask(READ_FRAMEBUFFER.1), ask(PACK_BUFFER.1));
        let kept = PACK.map(|p| ask(p.0));
        (g.bind_framebuffer)(READ_FRAMEBUFFER.0, 0);
        (g.bind_buffer)(PACK_BUFFER.0, 0);
        let from = ask(READ_BUFFER);
        PACK.iter().for_each(|p| (g.pixel_store)(p.0, p.1));
        (g.read_buffer)(if doubled { BACK } else { FRONT });
        (g.read_pixels)(0, 0, w, h, RGBA, BYTES, raw.as_mut_ptr().cast());
        // A buffer nobody sees has one side only, which some drivers call the back.
        if (g.get_error)() != 0 {
            (g.read_buffer)(if doubled { FRONT } else { BACK });
            (g.read_pixels)(0, 0, w, h, RGBA, BYTES, raw.as_mut_ptr().cast());
        }
        (g.read_buffer)(from as u32);
        PACK.iter().zip(kept).for_each(|(p, v)| (g.pixel_store)(p.0, v));
        (g.bind_buffer)(PACK_BUFFER.0, pack as u32);
        (g.bind_framebuffer)(READ_FRAMEBUFFER.0, frame as u32);
        while (g.get_error)() != 0 {}
    }
    let solid = locked(&x.settings).get(&OPACITY).is_none_or(|&o| o != 0);
    // OpenGL counts rows from the foot.
    let row = w as usize * 4;
    let mut rgba = Vec::with_capacity(raw.len());
    raw.chunks_exact(row).rev().for_each(|r| rgba.extend_from_slice(r));
    if solid {
        rgba.chunks_exact_mut(4).for_each(|p| p[3] = 255);
    }
    let v = locked(&x.target).view.get();
    if !v.is_null() {
        crate::frames::show(v as usize, CGImage { width: w as u32, height: h as u32, rgba });
    }
    wait_for_display(x);
    // The view may have grown since.
    measure(x);
    let grown = {
        let t = locked(&x.target);
        t.size != t.wanted && t.wanted != (0, 0)
    };
    if before != c {
        make_current(before);
    } else if grown {
        make_current(c);
    }
    NO_ERROR
}
/// No sooner than the display shows the next picture, for one that asked for that.
fn wait_for_display(x: &Context) {
    let every = locked(&x.settings).get(&SWAP_INTERVAL).copied().unwrap_or(0).max(0);
    let mut last = locked(&x.shown);
    if every > 0 {
        let hz = obuntu_bridge_wayland::displays().first().map_or(60.0, |d| d.refresh_hz).max(1.0);
        let due = last.map(|l| l + Duration::from_secs_f64(every as f64 / hz));
        if let Some(left) = due.and_then(|d| d.checked_duration_since(Instant::now())) {
            std::thread::sleep(left);
        }
        // Kept in step rather than a little later each time.
        *last = Some(due.filter(|d| d.elapsed() < Duration::from_millis(5)).unwrap_or_else(Instant::now));
    }
}
extern "C" fn swap_current() {
    let c = CURRENT.get();
    if !c.is_null() {
        flush(c);
    }
}

extern "C" fn cgl_create(f: *mut Format, share: P, out: *mut *const Context) -> i32 {
    if out.is_null() {
        return BAD_VALUE;
    }
    let r = new_context(f, share);
    // SAFETY: the caller's variable.
    unsafe { *out = r.unwrap_or(std::ptr::null()) };
    r.err().unwrap_or(NO_ERROR)
}
extern "C" fn cgl_retain(c: *const Context) -> *const Context {
    if let Some(c) = context(c.cast()) {
        c.uses.fetch_add(1, Ordering::Relaxed);
    }
    c
}
extern "C" fn cgl_release(c: *const Context) -> i32 {
    let Some(x) = context(c.cast()) else { return BAD_CONTEXT };
    if x.uses.fetch_sub(1, Ordering::AcqRel) != 1 {
        return NO_ERROR;
    }
    if CURRENT.get() == c {
        make_current(std::ptr::null());
    }
    if let Some(s) = system().filter(|_| !ENDING.load(Ordering::Acquire)) {
        // SAFETY: made here, and nobody's any more.
        unsafe {
            let t = locked(&x.target).surface;
            if t != 0 {
                (s.egl.destroy_surface)(s.display, t as Ptr);
            }
            (s.egl.destroy_context)(s.display, x.context as Ptr);
        }
    }
    cgl_format_release(x.format);
    // SAFETY: as above.
    drop(unsafe { Box::from_raw(c as *mut Context) });
    NO_ERROR
}
extern "C" fn cgl_uses(c: *const Context) -> u32 {
    context(c.cast()).map_or(0, |c| c.uses.load(Ordering::Acquire))
}
extern "C" fn cgl_format_uses(f: *const Format) -> u32 {
    format(f.cast()).map_or(0, |f| f.uses.load(Ordering::Acquire))
}
extern "C" fn cgl_format_of(c: *const Context) -> *mut Format {
    context(c.cast()).map_or(std::ptr::null_mut(), |c| c.format)
}
extern "C" fn cgl_set_current(c: *const Context) -> i32 {
    make_current(c)
}
extern "C" fn cgl_current() -> *const Context {
    CURRENT.get()
}
extern "C" fn cgl_flush(c: *const Context) -> i32 {
    flush(c)
}
fn me() -> u64 {
    thread_local!(static ME: Cell<u64> = const { Cell::new(0) });
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    if ME.get() == 0 {
        ME.set(NEXT.fetch_add(1, Ordering::Relaxed));
    }
    ME.get()
}
extern "C" fn cgl_lock(c: *const Context) -> i32 {
    let Some(x) = context(c.cast()) else { return BAD_CONTEXT };
    let mut t = locked(&x.turn.0);
    while t.1 > 0 && t.0 != me() {
        t = x.turn.1.wait(t).unwrap_or_else(|e| e.into_inner());
    }
    *t = (me(), t.1 + 1);
    NO_ERROR
}
extern "C" fn cgl_unlock(c: *const Context) -> i32 {
    let Some(x) = context(c.cast()) else { return BAD_CONTEXT };
    let mut t = locked(&x.turn.0);
    if t.1 == 0 || t.0 != me() {
        return BAD_CONTEXT;
    }
    t.1 -= 1;
    x.turn.1.notify_one();
    NO_ERROR
}
extern "C" fn cgl_set(c: *const Context, k: i32, v: *const i32) -> i32 {
    let Some(x) = context(c.cast()).filter(|_| !v.is_null()) else { return BAD_CONTEXT };
    // SAFETY: the caller's number.
    locked(&x.settings).insert(k, unsafe { *v });
    NO_ERROR
}
extern "C" fn cgl_get(c: *const Context, k: i32, v: *mut i32) -> i32 {
    let Some(x) = context(c.cast()).filter(|_| !v.is_null()) else { return BAD_CONTEXT };
    const ON_CARD: [i32; 2] = [310, 311];
    const HAS_DRAWABLE: i32 = 314;
    let n = match k {
        _ if ON_CARD.contains(&k) => 1,
        HAS_DRAWABLE => !locked(&x.target).view.get().is_null() as i32,
        _ => locked(&x.settings).get(&k).copied().unwrap_or(0),
    };
    // SAFETY: the caller's variable.
    unsafe { *v = n };
    NO_ERROR
}
/// Settings that are on or off are kept among the numbers, out of their way.
const SWITCH: i32 = 1 << 20;
extern "C" fn cgl_enable(c: *const Context, k: i32) -> i32 {
    cgl_set(c, k | SWITCH, &1)
}
extern "C" fn cgl_disable(c: *const Context, k: i32) -> i32 {
    cgl_set(c, k | SWITCH, &0)
}
extern "C" fn cgl_enabled(c: *const Context, k: i32, v: *mut i32) -> i32 {
    cgl_get(c, k | SWITCH, v)
}
extern "C" fn cgl_first_screen(c: *const Context, v: *mut i32) -> i32 {
    if context(c.cast()).is_none() || v.is_null() {
        return BAD_CONTEXT;
    }
    // SAFETY: the caller's variable.
    unsafe { *v = 0 };
    NO_ERROR
}
extern "C" fn cgl_error(e: i32) -> *const c_char {
    match e {
        NO_ERROR => c"no error",
        BAD_ATTRIBUTE => c"invalid pixel format attribute",
        BAD_PIXEL_FORMAT => c"invalid pixel format",
        BAD_CONTEXT => c"invalid context",
        BAD_DISPLAY => c"invalid display",
        BAD_VALUE => c"invalid numerical value",
        BAD_ALLOC => c"invalid memory allocation",
        _ => c"invalid operation",
    }
    .as_ptr()
}
extern "C" fn cgl_version(major: *mut i32, minor: *mut i32) {
    // SAFETY: the caller's variables.
    unsafe {
        if !major.is_null() {
            *major = 1;
        }
        if !minor.is_null() {
            *minor = 4;
        }
    }
}
/// Fills the bound texture from a surface as it is now.
#[allow(clippy::too_many_arguments)]
extern "C" fn cgl_surface_texture(_c: *const Context, target: u32, inside: i32, w: i32, h: i32, layout: u32, kind: u32, surface: P, plane: u32) -> i32 {
    use obuntu_bridge_surface::surface as io;
    let Some(s) = system() else { return BAD_DISPLAY };
    if surface.is_null() {
        return BAD_VALUE;
    }
    const UNPACK_ROW: (u32, u32) = (0x0cf2, 0x0cf5);
    const UNPACK_BUFFER: (u32, u32) = (0x88ec, 0x88ef);
    const READ_ONLY: u32 = 1;
    let surface = surface as Ptr;
    io::iosurface_lock(surface, READ_ONLY, std::ptr::null_mut());
    let size = io::iosurface_get_bytes_per_element_of_plane(surface, plane as usize).max(1);
    let row = io::iosurface_get_bytes_per_row_of_plane(surface, plane as usize);
    let from = io::iosurface_get_base_address_of_plane(surface, plane as usize);
    // SAFETY: the surface is held, and has at least what was asked for. What is changed is put back.
    unsafe {
        let g = &s.gl;
        let (mut length, mut align, mut buffer) = (0, 0, 0);
        (g.get_integer)(UNPACK_ROW.0, &mut length);
        (g.get_integer)(UNPACK_ROW.1, &mut align);
        (g.get_integer)(UNPACK_BUFFER.1, &mut buffer);
        (g.bind_buffer)(UNPACK_BUFFER.0, 0);
        (g.pixel_store)(UNPACK_ROW.0, (row / size) as c_int);
        (g.pixel_store)(UNPACK_ROW.1, 1);
        (g.tex_image)(target, 0, inside, w, h, 0, layout, kind, from.cast());
        (g.pixel_store)(UNPACK_ROW.0, length);
        (g.pixel_store)(UNPACK_ROW.1, align);
        (g.bind_buffer)(UNPACK_BUFFER.0, buffer as u32);
    }
    io::iosurface_unlock(surface, READ_ONLY, std::ptr::null_mut());
    NO_ERROR
}
/// Displays have a bit each, in their order.
extern "C" fn mask_of_display(id: u32) -> u32 {
    obuntu_bridge_cg::displays().iter().position(|d| d.id == id).map_or(0, |i| 1 << i)
}
extern "C" fn display_of_mask(mask: u32) -> u32 {
    obuntu_bridge_cg::displays().get(mask.trailing_zeros() as usize).map_or(0, |d| d.id)
}
extern "C" fn link_to_context(link: P, c: *const Context, _format: P) -> i32 {
    let v = context(c.cast()).map_or(NIL, |c| locked(&c.target).view.get());
    let screen = send(send(v, "window", &[]), "screen", &[]);
    let number = send(send(screen, "deviceDescription", &[]), "objectForKey:", &[text("NSScreenNumber") as usize]);
    let id = if number.is_null() { obuntu_bridge_cg::cg_main_display_id() } else { send(number, "unsignedIntValue", &[]) as usize as u32 };
    obuntu_bridge_cg::cv_display::CVDisplayLinkSetCurrentCGDisplay(link as Ptr, id)
}

// ---------------------------------------------------------------- The classes

#[derive(Default)]
struct FormatObject(usize);
#[derive(Default)]
struct ContextObject(usize);
impl Drop for FormatObject {
    fn drop(&mut self) {
        cgl_format_release(self.0 as *mut Format);
    }
}
impl Drop for ContextObject {
    fn drop(&mut self) {
        cgl_release(self.0 as *const Context);
    }
}
fn format_in(o: Id) -> *mut Format {
    if o.is_null() { std::ptr::null_mut() } else { with::<FormatObject, _>(o, |f| f.0) as *mut Format }
}
fn context_in(o: Id) -> *const Context {
    if o.is_null() { std::ptr::null() } else { with::<ContextObject, _>(o, |c| c.0) as *const Context }
}
fn none(o: Id) -> Id {
    objc_release(o);
    NIL
}
extern "C-unwind" fn format_init(o: Id, _: Sel, attributes: *const i32) -> Id {
    match choose(attributes) {
        Ok(f) => {
            with::<FormatObject, _>(o, |x| x.0 = f as usize);
            o
        }
        Err(_) => none(o),
    }
}
extern "C-unwind" fn format_init_cgl(o: Id, _: Sel, f: *mut Format) -> Id {
    if f.is_null() {
        return none(o);
    }
    with::<FormatObject, _>(o, |x| x.0 = cgl_format_retain(f) as usize);
    o
}
extern "C-unwind" fn format_cgl(o: Id, _: Sel) -> P {
    format_in(o).cast()
}
extern "C-unwind" fn format_get(o: Id, _: Sel, out: *mut i32, k: i32, _screen: i32) {
    cgl_describe(format_in(o), 0, k, out);
}
extern "C-unwind" fn one(_: Id, _: Sel) -> i32 {
    1
}
extern "C-unwind" fn first(_: Id, _: Sel) -> i32 {
    0
}
/// The object of each context, not kept.
static OBJECTS: Mutex<Vec<(usize, Weak)>> = Mutex::new(Vec::new());
fn known(o: Id, c: *const Context) {
    let mut all = locked(&OBJECTS);
    all.retain(|x| !x.1.get().is_null());
    all.push((c as usize, Weak::new(o)));
}
extern "C-unwind" fn context_init(o: Id, _: Sel, f: Id, share: Id) -> Id {
    match new_context(format_in(f), context_in(share).cast()) {
        Ok(c) => {
            with::<ContextObject, _>(o, |x| x.0 = c as usize);
            known(o, c);
            o
        }
        Err(_) => none(o),
    }
}
extern "C-unwind" fn context_init_cgl(o: Id, _: Sel, c: *const Context) -> Id {
    if c.is_null() {
        return none(o);
    }
    with::<ContextObject, _>(o, |x| x.0 = cgl_retain(c) as usize);
    known(o, c);
    o
}
extern "C-unwind" fn context_cgl(o: Id, _: Sel) -> P {
    context_in(o).cast()
}
extern "C-unwind" fn context_format(o: Id, _: Sel) -> Id {
    let f = cgl_format_of(context_in(o));
    objc_autorelease(send(send(class("NSOpenGLPixelFormat"), "alloc", &[]), "initWithCGLPixelFormatObj:", &[f as usize]))
}
extern "C-unwind" fn context_make_current(o: Id, _: Sel) {
    make_current(context_in(o));
}
extern "C-unwind" fn context_clear_current(_: Id, _: Sel) {
    make_current(std::ptr::null());
}
extern "C-unwind" fn context_current(_: Id, _: Sel) -> Id {
    let c = CURRENT.get() as usize;
    if c == 0 {
        return NIL;
    }
    let o = locked(&OBJECTS).iter().find(|x| x.0 == c && !x.1.get().is_null()).map(|x| x.1.get());
    // A context made with CGL has an object when it is asked for one.
    o.unwrap_or_else(|| objc_autorelease(send(send(class("NSOpenGLContext"), "alloc", &[]), "initWithCGLContextObj:", &[c])))
}
extern "C-unwind" fn context_flush(o: Id, _: Sel) {
    flush(context_in(o));
}
extern "C-unwind" fn context_set_view(o: Id, _: Sel, v: Id) {
    if let Some(c) = context(context_in(o).cast()) {
        locked(&c.target).view = Weak::new(v);
        update(context_in(o));
    }
}
extern "C-unwind" fn context_view(o: Id, _: Sel) -> Id {
    context(context_in(o).cast()).map_or(NIL, |c| locked(&c.target).view.get())
}
/// The view was moved or changed size.
fn update(c: *const Context) {
    let Some(x) = context(c.cast()) else { return };
    measure(x);
    if CURRENT.get() == c {
        make_current(c);
    }
}
extern "C-unwind" fn context_update(o: Id, _: Sel) {
    update(context_in(o));
}
extern "C-unwind" fn context_clear_view(o: Id, _: Sel) {
    if let Some(c) = context(context_in(o).cast()) {
        locked(&c.target).view = Weak::default();
    }
}
extern "C-unwind" fn context_set(o: Id, _: Sel, v: *const i32, k: isize) {
    cgl_set(context_in(o), k as i32, v);
}
extern "C-unwind" fn context_get(o: Id, _: Sel, v: *mut i32, k: isize) {
    cgl_get(context_in(o), k as i32, v);
}

// ---------------------------------------------------------------- A view with a context

fn default_format() -> Id {
    let a = [DOUBLE, COLOUR_SIZE, 24, DEPTH_SIZE, 24, 0];
    objc_autorelease(send(send(class("NSOpenGLPixelFormat"), "alloc", &[]), "initWithAttributes:", &[a.as_ptr() as usize]))
}
extern "C-unwind" fn view_default_format(_: Id, _: Sel) -> Id {
    default_format()
}
extern "C-unwind" fn view_init(v: Id, _: Sel, frame: CGRect, f: Id) -> Id {
    let imp = class_getMethodImplementation(object_getClass(v), intern_sel("initWithFrame:")) as usize;
    let r = obuntu_abi_darwin::guest_call::GuestRect { x: frame.origin.x, y: frame.origin.y, w: frame.size.width, h: frame.size.height };
    let v = obuntu_abi_darwin::guest_call::call_c_with_rect(imp, &[v as u64, intern_sel("initWithFrame:") as u64], r) as Id;
    if !v.is_null() {
        view_set_format(v, std::ptr::null(), f);
    }
    v
}
extern "C-unwind" fn view_set_format(v: Id, _: Sel, f: Id) {
    props::store(v, "openGLPixelFormat", props::Kind::Strong, f as u64);
}
extern "C-unwind" fn view_format(v: Id, _: Sel) -> Id {
    match props::load(v, "openGLPixelFormat") as Id {
        f if f.is_null() => {
            let f = send(object_getClass(v) as Id, "defaultPixelFormat", &[]);
            view_set_format(v, std::ptr::null(), f);
            f
        }
        f => f,
    }
}
extern "C-unwind" fn view_context(v: Id, s: Sel) -> Id {
    let c = props::load(v, "openGLContext") as Id;
    if !c.is_null() {
        return c;
    }
    let c = objc_autorelease(send(send(class("NSOpenGLContext"), "alloc", &[]), "initWithFormat:shareContext:", &[view_format(v, s) as usize, 0]));
    send(c, "setView:", &[v as usize]);
    props::store(v, "openGLContext", props::Kind::Strong, c as u64);
    c
}
extern "C-unwind" fn view_set_context(v: Id, _: Sel, c: Id) {
    props::store(v, "openGLContext", props::Kind::Strong, c as u64);
    if !c.is_null() {
        send(c, "setView:", &[v as usize]);
    }
}
extern "C-unwind" fn view_clear_context(v: Id, _: Sel) {
    let c = props::load(v, "openGLContext") as Id;
    if !c.is_null() {
        send(c, "clearDrawable", &[]);
        props::store(v, "openGLContext", props::Kind::Strong, 0);
    }
}
extern "C-unwind" fn view_update(v: Id, _: Sel) {
    send(view_context(v, std::ptr::null()), "update", &[]);
}
/// For a subclass to do more in: nothing is to be done for every view.
extern "C-unwind" fn for_subclasses(_: Id, _: Sel) {}
/// Gets a view with a context ready to draw, as AppKit does before each time.
pub(crate) fn before_draw(v: Id) {
    static VIEW: OnceLock<usize> = OnceLock::new();
    let c = *VIEW.get_or_init(|| class("NSOpenGLView") as usize) as *const ObjcClass;
    if c.is_null() || !obuntu_abi_objc::runtime::objc_opt_isKindOfClass(v, c) {
        return;
    }
    let context = send(v, "openGLContext", &[]);
    if context.is_null() {
        return;
    }
    send(context, "makeCurrentContext", &[]);
    if props::load(v, "openGLPrepared") == 0 {
        props::store(v, "openGLPrepared", props::Kind::Int, 1);
        send(v, "prepareOpenGL", &[]);
    }
    let size = crate::state::store().lock().ok().and_then(|s| s.views.get(&(v as usize)).map(|v| v.frame.size));
    let size = size.map_or(0, |s| (s.width as u64) << 32 | s.height as u64);
    if props::load(v, "openGLSize") != size {
        props::store(v, "openGLSize", props::Kind::Int, size);
        send(v, "update", &[]);
        send(v, "reshape", &[]);
    }
}

pub fn symbols(syms: &mut HashMap<&'static str, usize>) {
    let all: [(&'static str, P); 30] = [
        ("_CGLChoosePixelFormat", cgl_choose as P),
        ("_CGLRetainPixelFormat", cgl_format_retain as P),
        ("_CGLReleasePixelFormat", cgl_format_release as P),
        ("_CGLDestroyPixelFormat", cgl_format_release as P),
        ("_CGLGetPixelFormatRetainCount", cgl_format_uses as P),
        ("_CGLDescribePixelFormat", cgl_describe as P),
        ("_CGLCreateContext", cgl_create as P),
        ("_CGLRetainContext", cgl_retain as P),
        ("_CGLReleaseContext", cgl_release as P),
        ("_CGLDestroyContext", cgl_release as P),
        ("_CGLGetContextRetainCount", cgl_uses as P),
        ("_CGLGetPixelFormat", cgl_format_of as P),
        ("_CGLSetCurrentContext", cgl_set_current as P),
        ("_CGLGetCurrentContext", cgl_current as P),
        ("_CGLFlushDrawable", cgl_flush as P),
        ("_CGLLockContext", cgl_lock as P),
        ("_CGLUnlockContext", cgl_unlock as P),
        ("_CGLSetParameter", cgl_set as P),
        ("_CGLGetParameter", cgl_get as P),
        ("_CGLEnable", cgl_enable as P),
        ("_CGLDisable", cgl_disable as P),
        ("_CGLIsEnabled", cgl_enabled as P),
        ("_CGLGetVirtualScreen", cgl_first_screen as P),
        ("_CGLErrorString", cgl_error as P),
        ("_CGLGetVersion", cgl_version as P),
        ("_CGLTexImageIOSurface2D", cgl_surface_texture as P),
        ("_CGDisplayIDToOpenGLDisplayMask", mask_of_display as P),
        ("_CGOpenGLDisplayMaskToDisplayID", display_of_mask as P),
        ("_CVDisplayLinkSetCurrentCGDisplayFromOpenGLContext", link_to_context as P),
        ("_glSwapAPPLE", swap_current as P),
    ];
    syms.extend(all.map(|(n, f)| (n, f as usize)));
}
/// The classes of formats and contexts.
pub(crate) fn classes() -> (*mut ObjcClass, *mut ObjcClass) {
    (define::<FormatObject>("NSOpenGLPixelFormat", "NSObject").cast(), define::<ContextObject>("NSOpenGLContext", "NSObject").cast())
}
pub(crate) fn register() {
    let (f, c) = classes();
    let (f, c) = (f as Id, c as Id);
    methods(f, &[
        ("initWithAttributes:", format_init as P), ("initWithCGLPixelFormatObj:", format_init_cgl as P), ("CGLPixelFormatObj", format_cgl as P), ("getValues:forAttribute:forVirtualScreen:", format_get as P), ("numberOfVirtualScreens", one as P),
    ]);
    class_methods(c, &[("currentContext", context_current as P), ("clearCurrentContext", context_clear_current as P)]);
    methods(c, &[
        ("initWithFormat:shareContext:", context_init as P), ("initWithCGLContextObj:", context_init_cgl as P), ("CGLContextObj", context_cgl as P), ("pixelFormat", context_format as P), ("makeCurrentContext", context_make_current as P),
        ("flushBuffer", context_flush as P), ("setView:", context_set_view as P), ("view", context_view as P), ("update", context_update as P), ("clearDrawable", context_clear_view as P), ("setValues:forParameter:", context_set as P),
        ("getValues:forParameter:", context_get as P), ("currentVirtualScreen", first as P),
    ]);
    let v = class("NSOpenGLView");
    class_methods(v, &[("defaultPixelFormat", view_default_format as P)]);
    for (s, f) in [
        ("initWithFrame:pixelFormat:", view_init as P), ("pixelFormat", view_format as P), ("setPixelFormat:", view_set_format as P), ("openGLContext", view_context as P), ("setOpenGLContext:", view_set_context as P),
        ("clearGLContext", view_clear_context as P), ("update", view_update as P), ("prepareOpenGL", for_subclasses as P), ("reshape", for_subclasses as P),
    ] {
        override_method(v as *mut _, s, f);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_is_drawn_and_shown_upright() {
        crate::init_appkit_classes();
        let _l = crate::KEY_WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        if system().is_none() {
            eprintln!("this computer has no OpenGL without a window");
            return;
        }
        pooled(|| {
            let w = crate::window::create_window("GL", 100, 80);
            let f = objc_autorelease(send(send(class("NSOpenGLPixelFormat"), "alloc", &[]), "initWithAttributes:", &[[DOUBLE, DEPTH_SIZE, 24, PROFILE, 0x3200, 0].as_ptr() as usize]));
            assert!(!f.is_null());
            let c = objc_autorelease(send(send(class("NSOpenGLContext"), "alloc", &[]), "initWithFormat:shareContext:", &[f as usize, 0]));
            assert!(!c.is_null());
            let v = send(w, "contentView", &[]);
            send(c, "setView:", &[v as usize]);
            send(c, "makeCurrentContext", &[]);
            assert_eq!(send(class("NSOpenGLContext"), "currentContext", &[]), c);
            let g = |n: &str| function(n).unwrap();
            let string: extern "C" fn(u32) -> *const c_char = unsafe { std::mem::transmute(g("glGetString")) };
            let version = unsafe { CStr::from_ptr(string(0x1f02)) }.to_string_lossy().into_owned();
            assert!(version.as_bytes()[0] >= b'4', "{version}");
            let colour: extern "C" fn(f32, f32, f32, f32) = unsafe { std::mem::transmute(g("glClearColor")) };
            let (clear, scissor): (extern "C" fn(u32), extern "C" fn(i32, i32, i32, i32)) = unsafe { (std::mem::transmute(g("glClear")), std::mem::transmute(g("glScissor"))) };
            let enable: extern "C" fn(u32) = unsafe { std::mem::transmute(g("glEnable")) };
            colour(0.0, 0.0, 1.0, 1.0);
            clear(0x4000);
            // The lower half is red: OpenGL counts from the foot.
            enable(0x0c11);
            scissor(0, 0, 100, 40);
            colour(1.0, 0.0, 0.0, 1.0);
            clear(0x4000);
            send(c, "flushBuffer", &[]);
            let p = obuntu_bridge_cg::frames::last(v as usize).unwrap();
            assert_eq!((p.width, p.height), (100, 80));
            let at = |x: usize, y: usize| p.rgba[(y * 100 + x) * 4..][..4].to_vec();
            assert_eq!((at(50, 10), at(50, 70)), (vec![0, 0, 255, 255], vec![255, 0, 0, 255]));
            assert!(function("glGenVertexArraysAPPLE").is_some() && function("glNoSuchThingAPPLE").is_none());
            send(class("NSOpenGLContext"), "clearCurrentContext", &[]);
            crate::window::windows().lock().unwrap().remove(&(w as usize));
        });
    }
}
