//! PipeWire through dlopen (libpipewire-0.3). The C API is declared here by hand: the thread loop,
//! the registry (devices, cameras, default sink/source), node volume/mute, and `pw_stream` for
//! audio playback/capture and video capture.  Layouts follow the public headers.

use super::dl::Lib;
use super::pod;
use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};

crate::dl_api! {
    pub struct Api {
        fn pw_init(argc: *mut i32, argv: *mut *mut *mut c_char);
        fn pw_thread_loop_new(name: *const c_char, props: *const c_void) -> *mut c_void;
        fn pw_thread_loop_start(l: *mut c_void) -> i32;
        fn pw_thread_loop_stop(l: *mut c_void);
        fn pw_thread_loop_destroy(l: *mut c_void);
        fn pw_thread_loop_lock(l: *mut c_void);
        fn pw_thread_loop_unlock(l: *mut c_void);
        fn pw_thread_loop_get_loop(l: *mut c_void) -> *mut c_void;
        fn pw_context_new(lp: *mut c_void, props: *mut c_void, ud: usize) -> *mut c_void;
        fn pw_context_connect(ctx: *mut c_void, props: *mut c_void, ud: usize) -> *mut c_void;
        fn pw_context_connect_fd(ctx: *mut c_void, fd: i32, props: *mut c_void, ud: usize) -> *mut c_void;
        fn pw_context_destroy(ctx: *mut c_void);
        fn pw_core_disconnect(core: *mut c_void) -> i32;
        fn pw_properties_new_string(s: *const c_char) -> *mut c_void;
        fn pw_properties_set(p: *mut c_void, k: *const c_char, v: *const c_char) -> i32;
        fn pw_context_load_module(ctx: *mut c_void, name: *const c_char, args: *const c_char, props: *mut c_void) -> *mut c_void;
        fn pw_impl_module_destroy(m: *mut c_void);
        fn pw_stream_new(core: *mut c_void, name: *const c_char, props: *mut c_void) -> *mut c_void;
        fn pw_stream_add_listener(s: *mut c_void, hook: *mut c_void, ev: *const c_void, data: *mut c_void);
        fn pw_stream_connect(s: *mut c_void, dir: i32, target: u32, flags: u32, params: *mut *const c_void, n: u32) -> i32;
        fn pw_stream_disconnect(s: *mut c_void) -> i32;
        fn pw_stream_destroy(s: *mut c_void);
        fn pw_stream_dequeue_buffer(s: *mut c_void) -> *mut c_void;
        fn pw_stream_queue_buffer(s: *mut c_void, b: *mut c_void) -> i32;
        fn pw_stream_set_active(s: *mut c_void, active: bool) -> i32;
        fn pw_stream_get_state(s: *mut c_void, err: *mut *const c_char) -> i32;
        fn pw_stream_get_node_id(s: *mut c_void) -> u32;
        fn pw_stream_update_params(s: *mut c_void, params: *mut *const c_void, n: u32) -> i32;
    }
}

pub const DIR_INPUT: i32 = 0;
pub const DIR_OUTPUT: i32 = 1;
pub const FLAG_AUTOCONNECT: u32 = 1;
pub const FLAG_INACTIVE: u32 = 2;
pub const FLAG_MAP_BUFFERS: u32 = 4;
pub const FLAG_RT_PROCESS: u32 = 16;
pub const FLAG_DONT_RECONNECT: u32 = 128;
pub const ID_ANY: u32 = 0xffff_ffff;

pub const ST_ERROR: i32 = -1;
pub const ST_UNCONNECTED: i32 = 0;
pub const ST_CONNECTING: i32 = 1;
pub const ST_PAUSED: i32 = 2;
pub const ST_STREAMING: i32 = 3;

#[repr(C)]
struct DictItem {
    key: *const c_char,
    value: *const c_char,
}
#[repr(C)]
struct Dict {
    flags: u32,
    n_items: u32,
    items: *const DictItem,
}

unsafe fn dict_pairs(d: *const Dict) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if d.is_null() {
        return out;
    }
    for i in 0..(*d).n_items as usize {
        let it = &*(*d).items.add(i);
        if it.key.is_null() || it.value.is_null() {
            continue;
        }
        out.push((CStr::from_ptr(it.key).to_string_lossy().into_owned(), CStr::from_ptr(it.value).to_string_lossy().into_owned()));
    }
    out
}

fn cstr(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_default()
}

// ---- interface method calls (spa_interface: type, version, callbacks{funcs, data}) ----

unsafe fn funcs_data(obj: *mut c_void) -> (*const u8, *mut c_void) {
    let funcs = *(obj as *const *const u8).add(2);
    let data = *(obj as *const *mut c_void).add(3);
    (funcs, data)
}
unsafe fn method(funcs: *const u8, index: usize) -> usize {
    *(funcs.add(8 + index * 8) as *const usize)
}

#[repr(C)]
struct RegistryEvents {
    version: u32,
    global: unsafe extern "C" fn(*mut c_void, u32, u32, *const c_char, u32, *const Dict),
    global_remove: unsafe extern "C" fn(*mut c_void, u32),
}
#[repr(C)]
struct CoreEvents {
    version: u32,
    info: usize,
    done: unsafe extern "C" fn(*mut c_void, u32, i32),
    ping: usize,
    error: unsafe extern "C" fn(*mut c_void, u32, i32, i32, *const c_char),
    remove_id: usize,
    bound_id: usize,
    add_mem: usize,
    remove_mem: usize,
    bound_props: usize,
}
#[repr(C)]
struct MetadataEvents {
    version: u32,
    property: unsafe extern "C" fn(*mut c_void, u32, *const c_char, *const c_char, *const c_char) -> i32,
}
#[repr(C)]
struct NodeEvents {
    version: u32,
    info: usize,
    param: unsafe extern "C" fn(*mut c_void, i32, u32, u32, u32, *const u8),
}

/// A node PipeWire knows about.
#[derive(Clone, Debug, Default)]
pub struct Node {
    pub id: u32,
    pub serial: u64,
    pub name: String,
    pub desc: String,
    pub nick: String,
    pub class: String,
    pub rate: u32,
    pub channels: u32,
    pub volume: f32,
    pub mute: bool,
    pub bus: String,
    pub proxy: usize,
    pub props: Vec<(String, String)>,
    pub formats: Vec<VideoFormat>,
}

/// One raw-video format a camera node offers (pixel format id as SPA numbers it).
#[derive(Clone, Debug, PartialEq)]
pub struct VideoFormat {
    pub spa_format: u32,
    pub width: u32,
    pub height: u32,
    pub fps_min: f64,
    pub fps_max: f64,
}

impl Node {
    pub fn is_sink(&self) -> bool {
        self.class == "Audio/Sink"
    }
    pub fn is_source(&self) -> bool {
        self.class == "Audio/Source"
    }
    pub fn is_camera(&self) -> bool {
        self.class == "Video/Source"
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Devices,
    DefaultOutput,
    DefaultInput,
    Volume(u32),
    Settings,
}

pub struct Pw {
    pub api: Api,
    pub tl: usize,
    pub ctx: usize,
    pub core: usize,
}
unsafe impl Send for Pw {}
unsafe impl Sync for Pw {}

static NODES: Mutex<Vec<Node>> = Mutex::new(Vec::new());
/// What programs play now: the node, its number for good, and which client's it is.
static PLAYING: Mutex<Vec<(u32, u64, u32)>> = Mutex::new(Vec::new());
/// The process of each client.
static CLIENTS: Mutex<Vec<(u32, u32)>> = Mutex::new(Vec::new());
static DEFAULTS: Mutex<(String, String)> = Mutex::new((String::new(), String::new()));
static SETTINGS: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
static DEFAULT_PROXY: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static DONE: Mutex<i32> = Mutex::new(-1);
static DONE_CV: Condvar = Condvar::new();
static SEQ: AtomicU64 = AtomicU64::new(1);
static HOOK: Mutex<Vec<fn(Change)>> = Mutex::new(Vec::new());

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Register a function to be told about device / default / volume changes (each function once).
pub fn set_change_hook(f: fn(Change)) {
    let mut g = lock(&HOOK);
    if !g.iter().any(|h| *h as usize == f as usize) {
        g.push(f);
    }
}
fn notify(c: Change) {
    let fs: Vec<fn(Change)> = lock(&HOOK).clone();
    for f in fs {
        f(c);
    }
}

unsafe extern "C" fn core_done(_d: *mut c_void, _id: u32, seq: i32) {
    *lock(&DONE) = seq;
    DONE_CV.notify_all();
}
unsafe extern "C" fn core_error(_d: *mut c_void, _id: u32, _seq: i32, res: i32, msg: *const c_char) {
    if std::env::var_os("OBUNTU_MAC_DEBUG").is_some() && !msg.is_null() {
        eprintln!("pipewire: error {res}: {}", CStr::from_ptr(msg).to_string_lossy());
    }
}

static CORE_EVENTS: CoreEvents = CoreEvents { version: 0, info: 0, done: core_done, ping: 0, error: core_error, remove_id: 0, bound_id: 0, add_mem: 0, remove_mem: 0, bound_props: 0 };
static REG_EVENTS: RegistryEvents = RegistryEvents { version: 0, global: reg_global, global_remove: reg_remove };
static META_EVENTS: MetadataEvents = MetadataEvents { version: 0, property: meta_property };
static NODE_EVENTS: NodeEvents = NodeEvents { version: 0, info: 0, param: node_param };

fn prop<'a>(props: &'a [(String, String)], k: &str) -> &'a str {
    props.iter().find(|(kk, _)| kk == k).map(|(_, v)| v.as_str()).unwrap_or("")
}

unsafe extern "C" fn reg_global(_d: *mut c_void, id: u32, _perm: u32, ty: *const c_char, _ver: u32, props: *const Dict) {
    if ty.is_null() {
        return;
    }
    let ty = CStr::from_ptr(ty).to_string_lossy();
    let p = dict_pairs(props);
    let reg = REG_PTR.load(Ordering::SeqCst);
    if reg == 0 {
        return;
    }
    match ty.as_ref() {
        "PipeWire:Interface:Node" => {
            let class = prop(&p, "media.class").to_string();
            if class == "Stream/Output/Audio" {
                let n = |k: &str| prop(&p, k).parse::<u64>().unwrap_or(0);
                lock(&PLAYING).push((id, n("object.serial"), n("client.id") as u32));
                return;
            }
            if !matches!(class.as_str(), "Audio/Sink" | "Audio/Source" | "Video/Source") {
                return;
            }
            let name = prop(&p, "node.name").to_string();
            let node = Node {
                id,
                serial: prop(&p, "object.serial").parse().unwrap_or(id as u64),
                desc: {
                    let d = prop(&p, "node.description");
                    if d.is_empty() { name.clone() } else { d.to_string() }
                },
                nick: prop(&p, "node.nick").to_string(),
                class,
                name,
                rate: 48000,
                channels: prop(&p, "audio.channels").parse().unwrap_or(2),
                volume: 1.0,
                mute: false,
                bus: prop(&p, "device.bus").to_string(),
                proxy: 0,
                props: p.clone(),
                formats: Vec::new(),
            };
            let audio = node.is_sink() || node.is_source();
            let camera = node.is_camera();
            lock(&NODES).push(node);
            if audio || camera {
                // node proxy: follow Props (volume/mute)
                let ty = cstr("PipeWire:Interface:Node");
                let (funcs, data) = funcs_data(reg as *mut c_void);
                let bind: unsafe extern "C" fn(*mut c_void, u32, *const c_char, u32, usize) -> *mut c_void = std::mem::transmute(method(funcs, 1));
                let proxy = bind(data, id, ty.as_ptr(), 3, 0);
                if !proxy.is_null() {
                    if let Some(n) = lock(&NODES).iter_mut().find(|n| n.id == id) {
                        n.proxy = proxy as usize;
                    }
                    let hook = Box::leak(Box::new([0u8; 48]));
                    let (nf, nd) = funcs_data(proxy);
                    let add: unsafe extern "C" fn(*mut c_void, *mut c_void, *const c_void, *mut c_void) -> i32 = std::mem::transmute(method(nf, 0));
                    add(nd, hook.as_mut_ptr() as *mut c_void, &NODE_EVENTS as *const NodeEvents as *const c_void, id as usize as *mut c_void);
                    if audio {
                        let sub: unsafe extern "C" fn(*mut c_void, *mut u32, u32) -> i32 = std::mem::transmute(method(nf, 1));
                        let mut ids = [pod::PARAM_PROPS];
                        sub(nd, ids.as_mut_ptr(), 1);
                    } else {
                        // cameras: list every raw format the node offers
                        let enum_params: unsafe extern "C" fn(*mut c_void, i32, u32, u32, u32, *const u8) -> i32 = std::mem::transmute(method(nf, 2));
                        enum_params(nd, 1, pod::PARAM_ENUM_FORMAT, 0, 0xffff_ffff, std::ptr::null());
                    }
                }
            }
            notify(Change::Devices);
        }
        "PipeWire:Interface:Client" => {
            // As the kernel says, which the program cannot make up.
            let pid = prop(&p, "pipewire.sec.pid").parse().or_else(|_| prop(&p, "application.process.id").parse()).unwrap_or(0);
            lock(&CLIENTS).push((id, pid));
        }
        "PipeWire:Interface:Metadata" => {
            let mname = prop(&p, "metadata.name").to_string();
            if mname == "default" || mname == "settings" {
                let ty = cstr("PipeWire:Interface:Metadata");
                let (funcs, data) = funcs_data(reg as *mut c_void);
                let bind: unsafe extern "C" fn(*mut c_void, u32, *const c_char, u32, usize) -> *mut c_void = std::mem::transmute(method(funcs, 1));
                let proxy = bind(data, id, ty.as_ptr(), 3, 0);
                if !proxy.is_null() {
                    let hook = Box::leak(Box::new([0u8; 48]));
                    let (mf, md) = funcs_data(proxy);
                    let add: unsafe extern "C" fn(*mut c_void, *mut c_void, *const c_void, *mut c_void) -> i32 = std::mem::transmute(method(mf, 0));
                    add(md, hook.as_mut_ptr() as *mut c_void, &META_EVENTS as *const MetadataEvents as *const c_void, std::ptr::null_mut());
                    if mname == "default" {
                        DEFAULT_PROXY.store(proxy as usize, Ordering::SeqCst);
                    }
                }
            }
        }
        _ => {}
    }
}

unsafe extern "C" fn reg_remove(_d: *mut c_void, id: u32) {
    lock(&PLAYING).retain(|n| n.0 != id);
    lock(&CLIENTS).retain(|c| c.0 != id);
    let mut g = lock(&NODES);
    let before = g.len();
    g.retain(|n| n.id != id);
    let changed = g.len() != before;
    drop(g);
    if changed {
        notify(Change::Devices);
    }
}

fn json_name(v: &str) -> String {
    // {"name":"alsa_output..."}
    let Some(i) = v.find("\"name\"") else { return String::new() };
    let rest = &v[i + 6..];
    let Some(q1) = rest.find('"') else { return String::new() };
    let rest = &rest[q1 + 1..];
    let Some(q2) = rest.find('"') else { return String::new() };
    rest[..q2].to_string()
}

unsafe extern "C" fn meta_property(_d: *mut c_void, _subject: u32, key: *const c_char, _ty: *const c_char, value: *const c_char) -> i32 {
    if key.is_null() {
        return 0;
    }
    let key = CStr::from_ptr(key).to_string_lossy();
    let val = if value.is_null() { String::new() } else { CStr::from_ptr(value).to_string_lossy().into_owned() };
    match key.as_ref() {
        "default.audio.sink" => {
            lock(&DEFAULTS).0 = json_name(&val);
            notify(Change::DefaultOutput);
        }
        "default.audio.source" => {
            lock(&DEFAULTS).1 = json_name(&val);
            notify(Change::DefaultInput);
        }
        k if k.starts_with("clock.") => {
            {
                let mut g = lock(&SETTINGS);
                g.retain(|(kk, _)| kk != k);
                g.push((k.to_string(), val));
            }
            notify(Change::Settings);
        }
        _ => {}
    }
    0
}

unsafe extern "C" fn node_param(data: *mut c_void, _seq: i32, id: u32, _idx: u32, _next: u32, p: *const u8) {
    if id == pod::PARAM_ENUM_FORMAT && !p.is_null() {
        let node_id = data as usize as u32;
        let bytes = pod::bytes_at(p);
        let fmts = video_formats_from_pod(bytes);
        if let Some(n) = lock(&NODES).iter_mut().find(|n| n.id == node_id) {
            for f in fmts {
                if !n.formats.contains(&f) {
                    n.formats.push(f);
                }
            }
        }
        return;
    }
    if id != pod::PARAM_PROPS || p.is_null() {
        return;
    }
    let node_id = data as usize as u32;
    let bytes = pod::bytes_at(p);
    let Some((_, _, props)) = pod::read_object(bytes) else { return };
    let mut vol = None;
    let mut mute = None;
    for (k, v) in props {
        match (k, v) {
            (pod::PROP_CHANNEL_VOLUMES, pod::Val::Array(a)) => {
                let f: Vec<f32> = a.iter().filter_map(|x| if let pod::Val::Float(f) = x { Some(*f) } else { None }).collect();
                if !f.is_empty() {
                    vol = Some(f.iter().sum::<f32>() / f.len() as f32);
                }
            }
            (pod::PROP_VOLUME, pod::Val::Float(f)) if vol.is_none() => vol = Some(f),
            (pod::PROP_MUTE, pod::Val::Bool(b)) => mute = Some(b),
            _ => {}
        }
    }
    let mut changed = false;
    if let Some(n) = lock(&NODES).iter_mut().find(|n| n.id == node_id) {
        if let Some(v) = vol {
            // PipeWire's channel volumes are cubic in the UI; the HAL scalar is the raw gain.
            if (n.volume - v).abs() > 1e-6 {
                n.volume = v;
                changed = true;
            }
        }
        if let Some(m) = mute {
            if n.mute != m {
                n.mute = m;
                changed = true;
            }
        }
    }
    if changed {
        notify(Change::Volume(node_id));
    }
}


/// Expand an EnumFormat object into discrete (format, size, framerate range) entries.
pub fn video_formats_from_pod(b: &[u8]) -> Vec<VideoFormat> {
    let Some((_, _, props)) = pod::object_value_offsets(b) else { return Vec::new() };
    let find = |k: u32| props.iter().find(|(kk, _)| *kk == k).map(|(_, o)| *o);
    if let Some(o) = find(pod::FORMAT_MEDIA_SUBTYPE) {
        if pod::alternatives(b, o).first() != Some(&pod::Val::Id(pod::SUBTYPE_RAW)) {
            return Vec::new();
        }
    }
    let (Some(fo), Some(so)) = (find(pod::VIDEO_FORMAT), find(pod::VIDEO_SIZE)) else { return Vec::new() };
    let formats: Vec<u32> = pod::alternatives(b, fo).into_iter().filter_map(|v| if let pod::Val::Id(i) = v { Some(i) } else { None }).collect();
    let size_kind = pod::choice_kind(b, so);
    let size_alts: Vec<(u32, u32)> = pod::alternatives(b, so).into_iter().filter_map(|v| if let pod::Val::Rect(w, h) = v { Some((w, h)) } else { None }).collect();
    let mut sizes = Vec::new();
    if size_kind == pod::CHOICE_RANGE && size_alts.len() >= 3 {
        // default, min, max: offer the standard camera sizes that fit the range
        let (min, max) = (size_alts[1], size_alts[2]);
        for (w, h) in [(160, 120), (320, 180), (320, 240), (352, 288), (424, 240), (640, 360), (640, 480), (800, 600), (848, 480), (960, 540), (1024, 576), (1280, 720), (1280, 960), (1600, 900), (1920, 1080), (2560, 1440), (3840, 2160)] {
            if w >= min.0 && w <= max.0 && h >= min.1 && h <= max.1 {
                sizes.push((w, h));
            }
        }
        if sizes.is_empty() {
            sizes.push(size_alts[0]);
        }
    } else {
        sizes = size_alts;
    }
    let mut rates: (f64, f64) = (1.0, 30.0);
    if let Some(ro) = find(pod::VIDEO_FRAMERATE) {
        let kind = pod::choice_kind(b, ro);
        let fr: Vec<f64> = pod::alternatives(b, ro).into_iter().filter_map(|v| if let pod::Val::Fraction(n, d) = v { if d > 0 { Some(n as f64 / d as f64) } else { None } } else { None }).collect();
        if !fr.is_empty() {
            rates = if kind == pod::CHOICE_RANGE && fr.len() >= 3 { (fr[1].max(1.0), fr[2]) } else { (fr.iter().cloned().fold(f64::MAX, f64::min), fr.iter().cloned().fold(0.0, f64::max)) };
        }
    }
    let mut out = Vec::new();
    for f in &formats {
        for (w, h) in &sizes {
            out.push(VideoFormat { spa_format: *f, width: *w, height: *h, fps_min: rates.0, fps_max: rates.1 });
        }
    }
    out
}

/// PipeWire's `settings` metadata value (clock.rate, clock.quantum, clock.force-rate, ...).
pub fn setting(key: &str) -> Option<String> {
    lock(&SETTINGS).iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
}

/// Choose the user's default sink or source, as the desktop's sound settings do.
pub fn set_configured_default(output: bool, node_name: &str) -> bool {
    let proxy = DEFAULT_PROXY.load(Ordering::SeqCst);
    let Some(pw) = get() else { return false };
    if proxy == 0 {
        return false;
    }
    let key = cstr(if output { "default.configured.audio.sink" } else { "default.configured.audio.source" });
    let ty = cstr("Spa:String:JSON");
    let value = cstr(&format!("{{\"name\":\"{}\"}}", node_name.replace('\\', "\\\\").replace('"', "\\\"")));
    pw.locked(|| unsafe {
        let (f, d) = funcs_data(proxy as *mut c_void);
        let set: unsafe extern "C" fn(*mut c_void, u32, *const c_char, *const c_char, *const c_char) -> i32 = std::mem::transmute(method(f, 1));
        set(d, 0, key.as_ptr(), ty.as_ptr(), value.as_ptr()) >= 0
    })
}

/// Load a module into our PipeWire client (e.g. echo cancellation); returns a handle to unload it.
pub fn load_module(name: &str, args: &str) -> Option<usize> {
    let pw = get()?;
    let (n, a) = (cstr(name), cstr(args));
    let m = pw.locked(|| unsafe { (pw.api.pw_context_load_module)(pw.ctx as *mut c_void, n.as_ptr(), a.as_ptr(), std::ptr::null_mut()) });
    if m.is_null() { None } else { Some(m as usize) }
}
pub fn unload_module(m: usize) {
    if let Some(pw) = get() {
        pw.locked(|| unsafe { (pw.api.pw_impl_module_destroy)(m as *mut c_void) });
    }
}

static REG_PTR: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static PW: OnceLock<Option<Pw>> = OnceLock::new();

/// Library handle (stays open).
pub fn lib() -> Option<Lib> {
    static L: OnceLock<Option<Lib>> = OnceLock::new();
    *L.get_or_init(|| Lib::open(&["libpipewire-0.3.so.0", "libpipewire-0.3.so"]))
}

/// Whether libpipewire loads at all (does not connect).
pub fn available() -> bool {
    lib().and_then(|l| Api::load(&l)).is_some()
}

/// What the host's PipeWire library offers, for `obuntu-mac`'s host report.
#[derive(Debug, Clone)]
pub struct PipeWireInfo {
    pub available: bool,
    pub library_version: Option<String>,
    pub has_main_loop: bool,
    pub has_stream_api: bool,
}

pub fn probe_pipewire() -> PipeWireInfo {
    let has = |name: &str| lib().is_some_and(|l| !l.sym(name).is_null());
    let library_version = lib().map(|l| l.sym("pw_get_library_version")).filter(|p| !p.is_null()).and_then(|p| {
        let f: extern "C" fn() -> *const c_char = unsafe { std::mem::transmute(p) };
        let v = f();
        (!v.is_null()).then(|| unsafe { CStr::from_ptr(v) }.to_string_lossy().into_owned())
    });
    PipeWireInfo { available: lib().is_some(), library_version, has_main_loop: has("pw_main_loop_new"), has_stream_api: has("pw_stream_new_simple") }
}

/// The shared connection to the user's PipeWire daemon, or None when it is not reachable.
pub fn get() -> Option<&'static Pw> {
    PW.get_or_init(connect).as_ref()
}

fn connect() -> Option<Pw> {
    let lib = lib()?;
    let api = Api::load(&lib)?;
    unsafe {
        (api.pw_init)(std::ptr::null_mut(), std::ptr::null_mut());
        let tl = (api.pw_thread_loop_new)(c"obuntu-mac-audio".as_ptr(), std::ptr::null());
        if tl.is_null() {
            return None;
        }
        let lp = (api.pw_thread_loop_get_loop)(tl);
        let ctx = (api.pw_context_new)(lp, std::ptr::null_mut(), 0);
        if ctx.is_null() {
            return None;
        }
        (api.pw_thread_loop_start)(tl);
        (api.pw_thread_loop_lock)(tl);
        let core = (api.pw_context_connect)(ctx, std::ptr::null_mut(), 0);
        if core.is_null() {
            (api.pw_thread_loop_unlock)(tl);
            (api.pw_thread_loop_stop)(tl);
            (api.pw_context_destroy)(ctx);
            (api.pw_thread_loop_destroy)(tl);
            return None;
        }
        let (cf, cd) = funcs_data(core);
        let get_registry: unsafe extern "C" fn(*mut c_void, u32, usize) -> *mut c_void = std::mem::transmute(method(cf, 5));
        let registry = get_registry(cd, 3, 0);
        REG_PTR.store(registry as usize, Ordering::SeqCst);
        let chook = Box::leak(Box::new([0u8; 48]));
        let addc: unsafe extern "C" fn(*mut c_void, *mut c_void, *const c_void, *mut c_void) -> i32 = std::mem::transmute(method(cf, 0));
        addc(cd, chook.as_mut_ptr() as *mut c_void, &CORE_EVENTS as *const CoreEvents as *const c_void, std::ptr::null_mut());
        if !registry.is_null() {
            let (rf, rd) = funcs_data(registry);
            let rhook = Box::leak(Box::new([0u8; 48]));
            let addr: unsafe extern "C" fn(*mut c_void, *mut c_void, *const c_void, *mut c_void) -> i32 = std::mem::transmute(method(rf, 0));
            addr(rd, rhook.as_mut_ptr() as *mut c_void, &REG_EVENTS as *const RegistryEvents as *const c_void, std::ptr::null_mut());
        }
        (api.pw_thread_loop_unlock)(tl);
        Some(Pw { api, tl: tl as usize, ctx: ctx as usize, core: core as usize })
    }
}

impl Pw {
    pub fn locked<R>(&self, f: impl FnOnce() -> R) -> R {
        unsafe { (self.api.pw_thread_loop_lock)(self.tl as *mut c_void) };
        let r = f();
        unsafe { (self.api.pw_thread_loop_unlock)(self.tl as *mut c_void) };
        r
    }
    pub fn core_ptr(&self) -> *mut c_void {
        self.core as *mut c_void
    }
    /// Round trip to the daemon so the registry is filled.
    pub fn sync(&self) {
        let seq = SEQ.fetch_add(1, Ordering::SeqCst) as i32;
        self.locked(|| unsafe {
            let (f, d) = funcs_data(self.core as *mut c_void);
            let sync: unsafe extern "C" fn(*mut c_void, u32, i32) -> i32 = std::mem::transmute(method(f, 2));
            sync(d, 0, seq);
        });
        let mut g = lock(&DONE);
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(1500);
        while *g < seq {
            let now = std::time::Instant::now();
            if now >= deadline {
                break;
            }
            g = DONE_CV.wait_timeout(g, deadline - now).unwrap_or_else(|e| e.into_inner()).0;
        }
    }
    pub fn set_node_props(&self, node_id: u32, volume: Option<f32>, mute: Option<bool>) -> bool {
        let (proxy, ch) = {
            let g = lock(&NODES);
            match g.iter().find(|n| n.id == node_id) {
                Some(n) => (n.proxy, n.channels.max(1)),
                None => return false,
            }
        };
        if proxy == 0 {
            return false;
        }
        let vols: Vec<f32> = match volume {
            Some(v) => vec![v; ch as usize],
            None => Vec::new(),
        };
        let pod = pod::props_volume(&vols, mute);
        self.locked(|| unsafe {
            let (f, d) = funcs_data(proxy as *mut c_void);
            let set: unsafe extern "C" fn(*mut c_void, u32, u32, *const u8) -> i32 = std::mem::transmute(method(f, 3));
            set(d, pod::PARAM_PROPS, 0, pod.as_ptr()) >= 0
        })
    }
}

/// Snapshot of audio/video nodes, with the registry settled on first use.
pub fn nodes() -> Vec<Node> {
    if let Some(pw) = get() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            pw.sync();
            pw.sync();
        });
    }
    lock(&NODES).clone()
}

/// What programs play now, by a number that is not used again, and the process of each.
pub fn playing() -> Vec<(u64, u32)> {
    let clients = lock(&CLIENTS).clone();
    lock(&PLAYING).iter().map(|&(_, serial, client)| (serial, clients.iter().find(|c| c.0 == client).map_or(0, |c| c.1))).collect()
}

pub fn defaults() -> (String, String) {
    lock(&DEFAULTS).clone()
}

// ------------------------------------------------------------------ streams

#[repr(C)]
struct StreamEvents {
    version: u32,
    destroy: usize,
    state_changed: unsafe extern "C" fn(*mut c_void, i32, i32, *const c_char),
    control_info: usize,
    io_changed: usize,
    param_changed: unsafe extern "C" fn(*mut c_void, u32, *const u8),
    add_buffer: usize,
    remove_buffer: usize,
    process: unsafe extern "C" fn(*mut c_void),
    drained: usize,
    command: usize,
    trigger_done: usize,
}

static STREAM_EVENTS: StreamEvents = StreamEvents {
    version: 2,
    destroy: 0,
    state_changed: st_state,
    control_info: 0,
    io_changed: 0,
    param_changed: st_param,
    add_buffer: 0,
    remove_buffer: 0,
    process: st_process,
    drained: 0,
    command: 0,
    trigger_done: 0,
};

/// What a stream carries.
pub enum Io {
    /// Playback: fill `frames` interleaved frames.
    Out(Box<dyn FnMut(&mut [u8], u32) + Send>),
    /// Capture: audio frames.
    In(Box<dyn FnMut(&[u8], u32) + Send>),
    /// Video capture.
    Video(Box<dyn FnMut(&VideoFrame) + Send>),
}

pub struct VideoFrame<'a> {
    pub data: &'a [u8],
    pub stride: i32,
    pub width: u32,
    pub height: u32,
    pub format: u32,
}

struct StreamData {
    api: Api,
    stream: std::sync::atomic::AtomicUsize,
    io: Mutex<Io>,
    bpf: u32,
    vw: std::sync::atomic::AtomicU32,
    vh: std::sync::atomic::AtomicU32,
    vfmt: std::sync::atomic::AtomicU32,
    state: std::sync::atomic::AtomicI32,
}

pub struct PwStream {
    raw: usize,
    data: *mut StreamData,
    hook: *mut [u8; 48],
    owns_core: usize,
    pub bpf: u32,
}
unsafe impl Send for PwStream {}

unsafe extern "C" fn st_state(d: *mut c_void, _old: i32, new: i32, _err: *const c_char) {
    (*(d as *const StreamData)).state.store(new, Ordering::SeqCst);
}
unsafe extern "C" fn st_param(d: *mut c_void, id: u32, p: *const u8) {
    if id != pod::PARAM_FORMAT || p.is_null() {
        return;
    }
    let sd = &*(d as *const StreamData);
    if let Some((_, _, props)) = pod::read_object(pod::bytes_at(p)) {
        for (k, v) in props {
            match (k, v) {
                (pod::VIDEO_SIZE, pod::Val::Rect(w, h)) => {
                    sd.vw.store(w, Ordering::SeqCst);
                    sd.vh.store(h, Ordering::SeqCst);
                }
                (pod::VIDEO_FORMAT, pod::Val::Id(f)) => sd.vfmt.store(f, Ordering::SeqCst),
                _ => {}
            }
        }
    }
}

unsafe extern "C" fn st_process(d: *mut c_void) {
    crate::guest::attach_thread();
    let sd = &*(d as *const StreamData);
    let s = sd.stream.load(Ordering::SeqCst) as *mut c_void;
    if s.is_null() {
        return;
    }
    let mut io = lock(&sd.io);
    // Input streams may have several buffers waiting; output fills one per call.
    let mut guard = 0;
    loop {
        let b = (sd.api.pw_stream_dequeue_buffer)(s);
        if b.is_null() {
            break;
        }
        let sb = *(b as *const *const u8);
        let requested = *(b as *const u64).add(3);
        let n_datas = *(sb.add(4) as *const u32);
        let datas = *(sb.add(16) as *const *mut u8);
        if n_datas > 0 && !datas.is_null() {
            let maxsize = *(datas.add(20) as *const u32) as usize;
            let ptr = *(datas.add(24) as *const *mut u8);
            let chunk = *(datas.add(32) as *const *mut u32);
            if !ptr.is_null() && !chunk.is_null() {
                match &mut *io {
                    Io::Out(f) => {
                        let bpf = sd.bpf.max(1) as usize;
                        let mut frames = maxsize / bpf;
                        if requested > 0 {
                            frames = frames.min(requested as usize);
                        }
                        let buf = std::slice::from_raw_parts_mut(ptr, frames * bpf);
                        f(buf, frames as u32);
                        *chunk = 0;
                        *chunk.add(1) = (frames * bpf) as u32;
                        *(chunk.add(2) as *mut i32) = bpf as i32;
                    }
                    Io::In(f) => {
                        let off = *chunk as usize;
                        let size = (*chunk.add(1) as usize).min(maxsize.saturating_sub(off));
                        let bpf = sd.bpf.max(1) as usize;
                        if size >= bpf {
                            f(std::slice::from_raw_parts(ptr.add(off), size), (size / bpf) as u32);
                        }
                    }
                    Io::Video(f) => {
                        let off = *chunk as usize;
                        let size = (*chunk.add(1) as usize).min(maxsize.saturating_sub(off));
                        let stride = *(chunk.add(2) as *const i32);
                        let (w, h) = (sd.vw.load(Ordering::SeqCst), sd.vh.load(Ordering::SeqCst));
                        if size > 0 && w > 0 && h > 0 {
                            let fr = VideoFrame { data: std::slice::from_raw_parts(ptr.add(off), size), stride, width: w, height: h, format: sd.vfmt.load(Ordering::SeqCst) };
                            f(&fr);
                        }
                    }
                }
            }
        }
        (sd.api.pw_stream_queue_buffer)(s, b);
        guard += 1;
        if matches!(&*io, Io::Out(_)) || guard > 8 {
            break;
        }
    }
}

pub struct AudioCfg {
    pub name: String,
    pub output: bool,
    pub rate: u32,
    pub channels: u32,
    pub fmt: u32,
    pub frames: u32,
    pub target: Option<String>,
    pub autoconnect: bool,
    pub role: &'static str,
    pub extra: Vec<(String, String)>,
}

pub fn sample_bytes(afmt: u32) -> u32 {
    match afmt {
        pod::AF_S16 => 2,
        pod::AF_S24 => 3,
        pod::AF_S32 | pod::AF_S24_32 | pod::AF_F32 => 4,
        pod::AF_F64 => 8,
        _ => 4,
    }
}

fn positions(ch: u32) -> Vec<u32> {
    match ch {
        1 => vec![2],
        2 => vec![3, 4],
        3 => vec![3, 4, 5],
        4 => vec![3, 4, 12, 13],
        6 => vec![3, 4, 5, 6, 12, 13],
        8 => vec![3, 4, 5, 6, 12, 13, 7, 8],
        _ => Vec::new(),
    }
}

fn make_props(api: &Api, kv: &[(&str, String)]) -> *mut c_void {
    unsafe {
        let p = (api.pw_properties_new_string)(c"".as_ptr());
        for (k, v) in kv {
            let (k, v) = (cstr(k), cstr(v));
            (api.pw_properties_set)(p, k.as_ptr(), v.as_ptr());
        }
        p
    }
}

impl PwStream {
    pub fn audio(cfg: &AudioCfg, io: Io) -> Result<PwStream, String> {
        let pw = get().ok_or("PipeWire is not reachable")?;
        let bpf = sample_bytes(cfg.fmt) * cfg.channels.max(1);
        let mut kv: Vec<(&str, String)> = vec![
            ("media.type", "Audio".into()),
            ("media.category", if cfg.output { "Playback" } else { "Capture" }.into()),
            ("media.role", cfg.role.into()),
            ("node.name", cfg.name.clone()),
            ("node.description", cfg.name.clone()),
            ("node.latency", format!("{}/{}", cfg.frames.max(32), cfg.rate.max(1))),
            ("node.rate", format!("1/{}", cfg.rate.max(1))),
            ("application.name", cfg.name.clone()),
        ];
        if let Some(t) = &cfg.target {
            kv.push(("target.object", t.clone()));
        }
        for (k, v) in &cfg.extra {
            kv.push((k.as_str(), v.clone()));
        }
        let pod = pod::audio_format(pod::PARAM_ENUM_FORMAT, cfg.fmt, cfg.rate, cfg.channels, &positions(cfg.channels));
        let flags = FLAG_MAP_BUFFERS | FLAG_RT_PROCESS | FLAG_DONT_RECONNECT | if cfg.autoconnect { FLAG_AUTOCONNECT } else { 0 } | FLAG_INACTIVE;
        Self::create(pw, pw.core, 0, &kv, &cfg.name, cfg.output, ID_ANY, flags, &[pod], io, bpf)
    }

    /// Video capture of a PipeWire node (a camera, or a portal screencast stream on its own fd).
    pub fn video(name: &str, role: &str, core_fd: Option<i32>, node: u32, formats: &[u32], want: (u32, u32, u32), max_w: u32, max_h: u32, io: Io) -> Result<PwStream, String> {
        let pw = get().ok_or("PipeWire is not reachable")?;
        let mut core = pw.core;
        let mut owns = 0usize;
        if let Some(fd) = core_fd {
            let c = pw.locked(|| unsafe { (pw.api.pw_context_connect_fd)(pw.ctx as *mut c_void, fd, std::ptr::null_mut(), 0) });
            if c.is_null() {
                return Err("could not connect to the portal's PipeWire remote".into());
            }
            core = c as usize;
            owns = core;
        }
        let kv: Vec<(&str, String)> = vec![("media.type", "Video".into()), ("media.category", "Capture".into()), ("media.role", role.into()), ("node.name", name.to_string())];
        let pod = pod::video_enum_format(formats, want.0, want.1, want.2, max_w, max_h);
        Self::create(pw, core, owns, &kv, name, false, node, FLAG_AUTOCONNECT | FLAG_MAP_BUFFERS | FLAG_DONT_RECONNECT, &[pod], io, 0)
    }

    /// Pictures for others to see, four bytes a pixel (BGRx): `draw` fills each.
    #[cfg(any(test, feature = "testing"))]
    pub fn video_source(name: &str, w: u32, h: u32, mut draw: impl FnMut(&mut [u8]) + Send + 'static) -> Result<PwStream, String> {
        let pw = get().ok_or("PipeWire is not reachable")?;
        let kv: Vec<(&str, String)> = vec![("media.type", "Video".into()), ("media.class", "Video/Source".into()), ("media.role", "Screen".into()), ("node.name", name.to_string())];
        const DRIVER: u32 = 8;
        let row = w * 4;
        let pods = [pod::screen_format(pod::VF_BGRX, w, h), pod::buffers(row * h, row)];
        let io = Io::Out(Box::new(move |b, _| draw(b)));
        Self::create(pw, pw.core, 0, &kv, name, true, ID_ANY, FLAG_MAP_BUFFERS | DRIVER, &pods, io, row)
    }
    /// Has the next picture made.
    #[cfg(any(test, feature = "testing"))]
    pub fn trigger(&self) {
        let f = lib().map(|l| l.sym("pw_stream_trigger_process")).filter(|f| !f.is_null());
        if let (Some(pw), Some(f)) = (get(), f) {
            let f: unsafe extern "C" fn(*mut c_void) -> i32 = unsafe { std::mem::transmute(f) };
            pw.locked(|| unsafe { f(self.raw as *mut c_void) });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn create(pw: &Pw, core: usize, owns: usize, kv: &[(&str, String)], name: &str, output: bool, target: u32, flags: u32, pods: &[Vec<u8>], io: Io, bpf: u32) -> Result<PwStream, String> {
        let data = Box::into_raw(Box::new(StreamData {
            api: pw.api,
            stream: std::sync::atomic::AtomicUsize::new(0),
            io: Mutex::new(io),
            bpf,
            vw: Default::default(),
            vh: Default::default(),
            vfmt: Default::default(),
            state: std::sync::atomic::AtomicI32::new(ST_UNCONNECTED),
        }));
        let hook = Box::into_raw(Box::new([0u8; 48]));
        let r = pw.locked(|| unsafe {
            let props = make_props(&pw.api, kv);
            let cname = cstr(name);
            let s = (pw.api.pw_stream_new)(core as *mut c_void, cname.as_ptr(), props);
            if s.is_null() {
                return Err("pw_stream_new failed".to_string());
            }
            (*data).stream.store(s as usize, Ordering::SeqCst);
            (pw.api.pw_stream_add_listener)(s, hook as *mut c_void, &STREAM_EVENTS as *const StreamEvents as *const c_void, data as *mut c_void);
            let mut params: Vec<*const c_void> = pods.iter().map(|p| p.as_ptr() as *const c_void).collect();
            let dir = if output { DIR_OUTPUT } else { DIR_INPUT };
            let res = (pw.api.pw_stream_connect)(s, dir, target, flags, params.as_mut_ptr(), params.len() as u32);
            if res < 0 {
                (pw.api.pw_stream_destroy)(s);
                return Err(format!("pw_stream_connect failed ({res})"));
            }
            Ok(s as usize)
        });
        match r {
            Ok(raw) => Ok(PwStream { raw, data, hook, owns_core: owns, bpf }),
            Err(e) => {
                unsafe {
                    drop(Box::from_raw(data));
                    drop(Box::from_raw(hook));
                }
                Err(e)
            }
        }
    }

    pub fn set_active(&self, on: bool) {
        if let Some(pw) = get() {
            pw.locked(|| unsafe { (pw.api.pw_stream_set_active)(self.raw as *mut c_void, on) });
        }
    }
    pub fn state(&self) -> i32 {
        unsafe { (*self.data).state.load(Ordering::SeqCst) }
    }
    /// Wait until the stream left "connecting" (paused/streaming) or `ms` passed. Returns the state.
    pub fn wait_connected(&self, ms: u64) -> i32 {
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(ms);
        loop {
            let s = self.state();
            if s == ST_PAUSED || s == ST_STREAMING || s == ST_ERROR || std::time::Instant::now() >= deadline {
                return s;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
    pub fn node_id(&self) -> u32 {
        match get() {
            Some(pw) => pw.locked(|| unsafe { (pw.api.pw_stream_get_node_id)(self.raw as *mut c_void) }),
            None => ID_ANY,
        }
    }
    pub fn video_size(&self) -> (u32, u32, u32) {
        unsafe { ((*self.data).vw.load(Ordering::SeqCst), (*self.data).vh.load(Ordering::SeqCst), (*self.data).vfmt.load(Ordering::SeqCst)) }
    }
}

impl Drop for PwStream {
    fn drop(&mut self) {
        if let Some(pw) = get() {
            pw.locked(|| unsafe {
                (*self.data).stream.store(0, Ordering::SeqCst);
                (pw.api.pw_stream_disconnect)(self.raw as *mut c_void);
                (pw.api.pw_stream_destroy)(self.raw as *mut c_void);
                if self.owns_core != 0 {
                    (pw.api.pw_core_disconnect)(self.owns_core as *mut c_void);
                }
            });
        }
        // The loop thread may still be inside a callback for a moment; leaking the small
        // control block is safer than freeing it under a running process().
        let _ = self.hook;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Connects to the real PipeWire daemon, creates a playback stream that is NOT linked to any sink
    /// (no autoconnect, inactive) and checks the library binding gets it to the paused state.
    #[test]
    fn stream_without_sink_reaches_paused() {
        if !available() {
            eprintln!("SKIP pw: libpipewire-0.3 not installed");
            return;
        }
        let Some(pw) = get() else {
            eprintln!("SKIP pw: PipeWire daemon not reachable");
            return;
        };
        let cfg = AudioCfg {
            name: "obuntu-mac-test".into(),
            output: true,
            rate: 48000,
            channels: 2,
            fmt: pod::AF_F32,
            frames: 256,
            target: None,
            autoconnect: false,
            role: "Test",
            extra: vec![],
        };
        let s = PwStream::audio(&cfg, Io::Out(Box::new(|b, _| b.iter_mut().for_each(|x| *x = 0)))).expect("stream");
        let st = s.wait_connected(3000);
        assert_eq!(st, ST_PAUSED, "stream state {st}");
        let id = s.node_id();
        assert!(id != ID_ANY && id != 0, "node id {id}");
        pw.sync();
        let nodes = nodes();
        eprintln!("pipewire reachable: {} audio/video nodes, default sink {:?}", nodes.len(), defaults().0);
        drop(s);
    }
}
