//! Audio backend for the Mac audio stack: devices and real-time streams.
//!
//! * PipeWire (`pw.rs`) when the user's daemon is reachable: real sinks/sources and cameras.
//! * `OBUNTU_MAC_AUDIO=null`: a silent test backend.  Output streams are driven by a timer thread
//!   and the rendered frames are captured so tests can inspect them; input streams read from a
//!   programmable buffer (silence by default).  Used by the unit tests.
//! * Without PipeWire (and not forced): one silent "no audio" device so apps keep running.
//!
//! Streams always carry interleaved f32 at the rate/channel count the client asked for;
//! PipeWire converts to the hardware format.

use super::pod;
use super::pw;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Auto,
    Null,
}

static FORCE_NULL: AtomicBool = AtomicBool::new(false);

/// Tests (and `OBUNTU_MAC_AUDIO=null`) switch to the silent capturing backend.
pub fn force_null() {
    FORCE_NULL.store(true, Ordering::SeqCst);
}

pub fn mode() -> Mode {
    if FORCE_NULL.load(Ordering::SeqCst) {
        return Mode::Null;
    }
    match std::env::var("OBUNTU_MAC_AUDIO").as_deref() {
        Ok("null") => Mode::Null,
        _ => Mode::Auto,
    }
}

pub const TRANSPORT_BUILTIN: u32 = 0x626c746e; // 'bltn'
pub const TRANSPORT_USB: u32 = 0x75736220; // 'usb '
pub const TRANSPORT_BLUETOOTH: u32 = 0x626c7565; // 'blue'
pub const TRANSPORT_VIRTUAL: u32 = 0x76697274; // 'virt'
pub const TRANSPORT_HDMI: u32 = 0x68646d69; // 'hdmi'
pub const TRANSPORT_AGGREGATE: u32 = 0x67727570; // 'grup'

#[derive(Clone, Debug)]
pub struct Device {
    pub id: u32,
    pub uid: String,
    pub name: String,
    pub mfr: String,
    pub out_ch: u32,
    pub in_ch: u32,
    pub rate: f64,
    pub node_name: String,
    pub node_id: u32,
    pub transport: u32,
    pub null: bool,
    pub volume: f32,
    pub mute: bool,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------- null devices

pub struct NullCapture {
    pub frames: Vec<f32>,
    pub rate: u32,
    pub channels: u32,
    pub renders: u64,
}

struct NullDev {
    id: u32,
    cap: Arc<Mutex<NullCapture>>,
    input: Arc<Mutex<Vec<f32>>>,
    keep: bool,
    dev: Device,
}

static NULLS: Mutex<Vec<NullDev>> = Mutex::new(Vec::new());
static NEXT_ID: AtomicU32 = AtomicU32::new(100);

fn alloc_ids() -> u32 {
    NEXT_ID.fetch_add(10, Ordering::SeqCst)
}

/// A fresh silent device that records everything played to it (tests).
pub fn null_device(name: &str, keep: bool) -> u32 {
    null_device_shaped(name, 1, 2, keep)
}

/// A silent test device with explicit input and output channel counts.
pub fn null_device_shaped(name: &str, in_ch: u32, out_ch: u32, keep: bool) -> u32 {
    let id = alloc_ids();
    let dev = Device {
        id,
        uid: format!("obuntu.null.{id}"),
        name: name.to_string(),
        mfr: "Obuntu".into(),
        out_ch,
        in_ch,
        rate: 48000.0,
        node_name: String::new(),
        node_id: 0,
        transport: TRANSPORT_VIRTUAL,
        null: true,
        volume: 1.0,
        mute: false,
    };
    lock(&NULLS).push(NullDev {
        id,
        cap: Arc::new(Mutex::new(NullCapture { frames: Vec::new(), rate: 48000, channels: out_ch.max(1), renders: 0 })),
        input: Arc::new(Mutex::new(Vec::new())),
        keep,
        dev,
    });
    id
}

pub fn null_captured(id: u32) -> Option<(Vec<f32>, u32, u32)> {
    {
        let g = lock(&NULLS);
        if let Some(n) = g.iter().find(|n| n.id == id) {
            let c = lock(&n.cap);
            return Some((c.frames.clone(), c.rate, c.channels));
        }
    }
    let g = lock(&AGGREGATES);
    let a = g.iter().find(|a| a.id == id)?;
    let c = lock(&a.cap);
    Some((c.frames.clone(), c.rate, c.channels))
}

pub fn null_take(id: u32) -> Option<(Vec<f32>, u32, u32)> {
    {
        let g = lock(&NULLS);
        if let Some(n) = g.iter().find(|n| n.id == id) {
            let mut c = lock(&n.cap);
            let f = std::mem::take(&mut c.frames);
            return Some((f, c.rate, c.channels));
        }
    }
    let g = lock(&AGGREGATES);
    let a = g.iter().find(|a| a.id == id)?;
    let mut c = lock(&a.cap);
    let f = std::mem::take(&mut c.frames);
    Some((f, c.rate, c.channels))
}

/// Mono samples (repeated across channels) a null device's input streams will deliver.
pub fn null_feed_input(id: u32, samples: &[f32]) {
    {
        let g = lock(&NULLS);
        if let Some(n) = g.iter().find(|n| n.id == id) {
            lock(&n.input).extend_from_slice(samples);
            return;
        }
    }
    let g = lock(&AGGREGATES);
    if let Some(a) = g.iter().find(|a| a.id == id) {
        lock(&a.input).extend_from_slice(samples);
    }
}

// ---------------------------------------------------------------- aggregate devices

#[derive(Clone, Debug)]
pub struct AggregateSpec {
    pub uid: String,
    pub name: String,
    pub sub_uids: Vec<String>,
    pub main_uid: String,
    pub stacked: bool,
    pub is_private: bool,
}

struct AggregateDev {
    id: u32,
    spec: AggregateSpec,
    dev: Device,
    sink_target: Option<String>,
    source_target: Option<String>,
    pw_modules: Vec<usize>,
    out_subs: Vec<(u32, u32)>,
    in_subs: Vec<(u32, u32)>,
    cap: Arc<Mutex<NullCapture>>,
    input: Arc<Mutex<Vec<f32>>>,
}

static AGGREGATES: Mutex<Vec<AggregateDev>> = Mutex::new(Vec::new());

fn esc_pw(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn load_pw_combine(id: u32, name: &str, sink: bool, sub_nodes: &[String], channels: u32) -> (Option<String>, Option<usize>) {
    if sub_nodes.is_empty() {
        return (None, None);
    }
    if sub_nodes.len() == 1 {
        return (Some(sub_nodes[0].clone()), None);
    }
    let mode_str = if sink { "sink" } else { "source" };
    let suffix = if sink { "sink" } else { "source" };
    let combine_node = format!("obuntu.agg.{id}.{suffix}");
    let rules = sub_nodes
        .iter()
        .map(|u| format!("{{ matches = [ {{ node.name = \"{}\" }} ] actions = {{ create-stream = {{}} }} }}", esc_pw(u)))
        .collect::<Vec<_>>()
        .join(" ");
    let args = format!(
        "{{ combine.mode = {mode_str} node.name = \"{combine_node}\" node.description = \"{}\" \
         combine.latency-compensate = false audio.channels = {} \
         stream.props = {{ stream.dont-remix = true }} \
         stream.rules = [ {rules} ] }}",
        esc_pw(name),
        channels.max(1)
    );
    if let Some(m) = pw::load_module("libpipewire-module-combine-stream", &args) {
        if let Some(p) = pw::get() {
            p.sync();
        }
        (Some(combine_node), Some(m))
    } else {
        (sub_nodes.first().cloned(), None)
    }
}

pub fn create_aggregate(mut spec: AggregateSpec) -> Result<u32, i32> {
    let base = devices();
    let id = alloc_ids();
    if spec.uid.is_empty() {
        spec.uid = format!("com.obuntu.audio.aggregate.{id}");
    }
    if base.iter().any(|d| d.uid == spec.uid) {
        return Err(super::types::HW_BAD_DEVICE);
    }
    if spec.name.is_empty() {
        spec.name = "Aggregate Device".into();
    }

    let mut resolved = Vec::new();
    for u in &spec.sub_uids {
        if let Some(d) = base.iter().find(|d| &d.uid == u) {
            resolved.push(d.clone());
        }
    }
    if spec.main_uid.is_empty() {
        if let Some(first) = resolved.first() {
            spec.main_uid = first.uid.clone();
        } else if let Some(first) = spec.sub_uids.first() {
            spec.main_uid = first.clone();
        }
    }

    let out_subs: Vec<(u32, u32)> = resolved.iter().filter(|d| d.out_ch > 0).map(|d| (d.id, d.out_ch)).collect();
    let in_subs: Vec<(u32, u32)> = resolved.iter().filter(|d| d.in_ch > 0).map(|d| (d.id, d.in_ch)).collect();
    let out_nodes: Vec<String> = resolved.iter().filter(|d| d.out_ch > 0 && !d.null).map(|d| d.node_name.clone()).collect();
    let in_nodes: Vec<String> = resolved.iter().filter(|d| d.in_ch > 0 && !d.null).map(|d| d.node_name.clone()).collect();

    let out_ch = if spec.stacked {
        out_subs.iter().map(|(_, c)| *c).max().unwrap_or(0)
    } else {
        out_subs.iter().map(|(_, c)| *c).sum()
    };
    let in_ch = if spec.stacked {
        in_subs.iter().map(|(_, c)| *c).max().unwrap_or(0)
    } else {
        in_subs.iter().map(|(_, c)| *c).sum()
    };
    let rate = resolved
        .iter()
        .find(|d| d.uid == spec.main_uid)
        .or_else(|| resolved.first())
        .map(|d| d.rate)
        .unwrap_or(48000.0);
    let is_null = !use_pipewire() || (!resolved.is_empty() && resolved.iter().all(|d| d.null));

    let mut pw_modules = Vec::new();
    let (sink_target, source_target) = if !is_null && use_pipewire() {
        let (snk, m1) = load_pw_combine(id, &spec.name, true, &out_nodes, out_ch);
        let (src, m2) = load_pw_combine(id, &spec.name, false, &in_nodes, in_ch);
        if let Some(m) = m1 {
            pw_modules.push(m);
        }
        if let Some(m) = m2 {
            pw_modules.push(m);
        }
        (snk, src)
    } else {
        (None, None)
    };

    let dev = Device {
        id,
        uid: spec.uid.clone(),
        name: spec.name.clone(),
        mfr: "Obuntu".into(),
        out_ch,
        in_ch,
        rate,
        node_name: sink_target.clone().or_else(|| source_target.clone()).unwrap_or_default(),
        node_id: 0,
        transport: TRANSPORT_AGGREGATE,
        null: is_null,
        volume: 1.0,
        mute: false,
    };

    lock(&AGGREGATES).push(AggregateDev {
        id,
        spec,
        dev,
        sink_target,
        source_target,
        pw_modules,
        out_subs,
        in_subs,
        cap: Arc::new(Mutex::new(NullCapture { frames: Vec::new(), rate: rate as u32, channels: out_ch.max(1), renders: 0 })),
        input: Arc::new(Mutex::new(Vec::new())),
    });
    Ok(id)
}

pub fn destroy_aggregate(id: u32) -> bool {
    let removed = {
        let mut g = lock(&AGGREGATES);
        let Some(pos) = g.iter().position(|a| a.id == id) else {
            return false;
        };
        g.remove(pos)
    };
    for m in removed.pw_modules {
        pw::unload_module(m);
    }
    if !removed.dev.null {
        if let Some(p) = pw::get() {
            p.sync();
        }
    }
    true
}

pub fn aggregate_spec(id: u32) -> Option<AggregateSpec> {
    lock(&AGGREGATES).iter().find(|a| a.id == id).map(|a| a.spec.clone())
}

pub fn set_aggregate_main(id: u32, main_uid: String) -> bool {
    let mut g = lock(&AGGREGATES);
    if let Some(a) = g.iter_mut().find(|a| a.id == id) {
        a.spec.main_uid = main_uid;
        return true;
    }
    false
}

pub fn set_aggregate_subdevices(id: u32, sub_uids: Vec<String>) -> bool {
    let base: Vec<Device> = devices().into_iter().filter(|d| d.id != id).collect();
    let mut resolved = Vec::new();
    for u in &sub_uids {
        if let Some(d) = base.iter().find(|d| &d.uid == u) {
            resolved.push(d.clone());
        }
    }
    let mut old_mods = Vec::new();
    let updated = {
        let mut g = lock(&AGGREGATES);
        let Some(a) = g.iter_mut().find(|a| a.id == id) else {
            return false;
        };
        a.spec.sub_uids = sub_uids;
        a.out_subs = resolved.iter().filter(|d| d.out_ch > 0).map(|d| (d.id, d.out_ch)).collect();
        a.in_subs = resolved.iter().filter(|d| d.in_ch > 0).map(|d| (d.id, d.in_ch)).collect();
        a.dev.out_ch = if a.spec.stacked {
            a.out_subs.iter().map(|(_, c)| *c).max().unwrap_or(0)
        } else {
            a.out_subs.iter().map(|(_, c)| *c).sum()
        };
        a.dev.in_ch = if a.spec.stacked {
            a.in_subs.iter().map(|(_, c)| *c).max().unwrap_or(0)
        } else {
            a.in_subs.iter().map(|(_, c)| *c).sum()
        };
        old_mods.append(&mut a.pw_modules);
        Some((a.dev.null, a.dev.name.clone(), a.dev.out_ch, a.dev.in_ch))
    };
    for m in old_mods {
        pw::unload_module(m);
    }
    if let Some((is_null, name, out_ch, in_ch)) = updated {
        if !is_null && use_pipewire() {
            let out_nodes: Vec<String> = resolved.iter().filter(|d| d.out_ch > 0 && !d.null).map(|d| d.node_name.clone()).collect();
            let in_nodes: Vec<String> = resolved.iter().filter(|d| d.in_ch > 0 && !d.null).map(|d| d.node_name.clone()).collect();
            let (snk, m1) = load_pw_combine(id, &name, true, &out_nodes, out_ch);
            let (src, m2) = load_pw_combine(id, &name, false, &in_nodes, in_ch);
            let mut g = lock(&AGGREGATES);
            if let Some(a) = g.iter_mut().find(|a| a.id == id) {
                a.sink_target = snk;
                a.source_target = src;
                if let Some(m) = m1 {
                    a.pw_modules.push(m);
                }
                if let Some(m) = m2 {
                    a.pw_modules.push(m);
                }
            }
        }
    }
    true
}

fn ensure_default_null() {
    let mut need = false;
    {
        let g = lock(&NULLS);
        if g.is_empty() {
            need = true;
        }
    }
    if need {
        let id = null_device("Obuntu Test Output", true);
        let mut g = lock(&NULLS);
        if let Some(n) = g.iter_mut().find(|n| n.id == id) {
            n.dev.uid = "obuntu.null.default".into();
        }
    }
}

// ---------------------------------------------------------------- device table

#[derive(Default)]
struct Table {
    ids: Vec<(String, u32)>,
}
static TABLE: Mutex<Table> = Mutex::new(Table { ids: Vec::new() });

fn id_for_uid(uid: &str) -> u32 {
    let mut t = lock(&TABLE);
    if let Some((_, id)) = t.ids.iter().find(|(u, _)| u == uid) {
        return *id;
    }
    let id = alloc_ids();
    t.ids.push((uid.to_string(), id));
    id
}

fn use_pipewire() -> bool {
    mode() == Mode::Auto && pw::get().is_some()
}

pub fn using_pipewire() -> bool {
    use_pipewire()
}

/// All audio devices (outputs and inputs), in a stable order.
pub fn devices() -> Vec<Device> {
    if use_pipewire() {
        let mut out = Vec::new();
        for n in pw::nodes() {
            if !(n.is_sink() || n.is_source()) || n.name.starts_with("obuntu.agg.") {
                continue;
            }
            let uid = n.name.clone();
            let bus = n.bus.as_str();
            let transport = if n.name.contains("bluez") {
                TRANSPORT_BLUETOOTH
            } else if bus == "usb" || n.name.contains("usb") {
                TRANSPORT_USB
            } else if n.desc.to_lowercase().contains("hdmi") || n.desc.to_lowercase().contains("displayport") {
                TRANSPORT_HDMI
            } else {
                TRANSPORT_BUILTIN
            };
            let scalar = n.volume.max(0.0).cbrt().min(1.0);
            out.push(Device {
                id: id_for_uid(&uid),
                uid,
                name: n.desc.clone(),
                mfr: {
                    let v = n.props.iter().find(|(k, _)| k == "device.vendor.name" || k == "device.vendor.id").map(|(_, v)| v.clone()).unwrap_or_default();
                    if v.is_empty() { "Obuntu".into() } else { v }
                },
                out_ch: if n.is_sink() { n.channels.max(1) } else { 0 },
                in_ch: if n.is_source() { n.channels.max(1) } else { 0 },
                rate: n.rate as f64,
                node_name: n.name.clone(),
                node_id: n.id,
                transport,
                null: false,
                volume: scalar,
                mute: n.mute,
            });
        }
        let aggs: Vec<Device> = lock(&AGGREGATES).iter().map(|a| a.dev.clone()).collect();
        out.extend(aggs);
        if !out.is_empty() {
            return out;
        }
    }
    if mode() != Mode::Null {
        // no PipeWire daemon: there are no audio devices to report
        return lock(&AGGREGATES).iter().map(|a| a.dev.clone()).collect();
    }
    ensure_default_null();
    let mut out: Vec<Device> = lock(&NULLS).iter().map(|n| n.dev.clone()).collect();
    let aggs: Vec<Device> = lock(&AGGREGATES).iter().map(|a| a.dev.clone()).collect();
    out.extend(aggs);
    out
}

pub fn device(id: u32) -> Option<Device> {
    devices().into_iter().find(|d| d.id == id)
}

static NULL_DEFAULT_OUT: AtomicU32 = AtomicU32::new(0);

/// Test backend: choose which null device is the default output.
pub fn null_set_default_output(id: u32) {
    NULL_DEFAULT_OUT.store(id, Ordering::SeqCst);
}

pub fn default_output() -> u32 {
    if mode() == Mode::Null {
        let d = NULL_DEFAULT_OUT.load(Ordering::SeqCst);
        if d != 0 {
            return d;
        }
    }
    let ds = devices();
    if use_pipewire() {
        let (sink, _) = pw::defaults();
        if let Some(d) = ds.iter().find(|d| d.out_ch > 0 && d.uid == sink) {
            return d.id;
        }
    }
    ds.iter().find(|d| d.out_ch > 0).map(|d| d.id).unwrap_or(0)
}

pub fn default_input() -> u32 {
    let ds = devices();
    if use_pipewire() {
        let (_, src) = pw::defaults();
        if let Some(d) = ds.iter().find(|d| d.in_ch > 0 && d.uid == src) {
            return d.id;
        }
    }
    ds.iter().find(|d| d.in_ch > 0).map(|d| d.id).unwrap_or(0)
}

/// Make a device the system default (the test backend only switches its own default output).
pub fn set_default(id: u32, output: bool) -> bool {
    let Some(d) = device(id) else { return false };
    if (if output { d.out_ch } else { d.in_ch }) == 0 {
        return false;
    }
    if mode() == Mode::Null {
        if output {
            null_set_default_output(id);
        }
        return output;
    }
    pw::set_configured_default(output, &d.node_name)
}

/// The app's name as the desktop's volume controls should show it.
pub fn app_name() -> &'static str {
    use obuntu_abi_foundation::payload::get_class;
    use obuntu_abi_objc::runtime::objc_msgSend;
    use obuntu_abi_objc::selector::intern_sel;
    static NAME: OnceLock<String> = OnceLock::new();
    NAME.get_or_init(|| {
        obuntu_abi_foundation::init_foundation_classes();
        let info = objc_msgSend(get_class("NSProcessInfo") as *mut std::ffi::c_void, intern_sel("processInfo"), 0, 0, 0, 0);
        let name = objc_msgSend(info, intern_sel("processName"), 0, 0, 0, 0);
        crate::cf::str_text(name).filter(|n| !n.is_empty()).unwrap_or_else(|| "Mac app".into())
    })
}

pub fn set_volume(id: u32, scalar: f32) -> bool {
    let s = scalar.clamp(0.0, 1.0);
    let agg_subs = {
        let mut g = lock(&AGGREGATES);
        if let Some(a) = g.iter_mut().find(|a| a.id == id) {
            a.dev.volume = s;
            Some(a.out_subs.clone())
        } else {
            None
        }
    };
    if let Some(subs) = agg_subs {
        for (sid, _) in subs {
            let _ = set_volume(sid, s);
        }
        return true;
    }
    if let Some(d) = device(id) {
        if d.null {
            if let Some(n) = lock(&NULLS).iter_mut().find(|n| n.id == id) {
                n.dev.volume = s;
            }
            return true;
        }
        if let Some(p) = pw::get() {
            return p.set_node_props(d.node_id, Some(s * s * s), None);
        }
    }
    false
}

pub fn set_mute(id: u32, mute: bool) -> bool {
    let agg_subs = {
        let mut g = lock(&AGGREGATES);
        if let Some(a) = g.iter_mut().find(|a| a.id == id) {
            a.dev.mute = mute;
            Some(a.out_subs.clone())
        } else {
            None
        }
    };
    if let Some(subs) = agg_subs {
        for (sid, _) in subs {
            let _ = set_mute(sid, mute);
        }
        return true;
    }
    if let Some(d) = device(id) {
        if d.null {
            if let Some(n) = lock(&NULLS).iter_mut().find(|n| n.id == id) {
                n.dev.mute = mute;
            }
            return true;
        }
        if let Some(p) = pw::get() {
            return p.set_node_props(d.node_id, None, Some(mute));
        }
    }
    false
}

// ---------------------------------------------------------------- streams

pub enum StreamIo {
    Out(Box<dyn FnMut(&mut [f32], u32) + Send>),
    In(Box<dyn FnMut(&[f32], u32) + Send>),
}

enum Inner {
    Pw(pw::PwStream),
    Null(NullStream),
}

pub struct Stream {
    inner: Inner,
    dev: u32,
    pub rate: u32,
    pub channels: u32,
    pub output: bool,
    pub frames: u32,
}

struct NullStream {
    run: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

pub struct OpenSpec<'a> {
    pub device: u32,
    pub rate: u32,
    pub channels: u32,
    pub frames: u32,
    pub name: &'a str,
    pub role: &'static str,
    pub echo_cancel: bool,
}

fn as_f32_mut(b: &mut [u8]) -> &mut [f32] {
    let n = b.len() / 4;
    unsafe { std::slice::from_raw_parts_mut(b.as_mut_ptr() as *mut f32, n) }
}
fn as_f32(b: &[u8]) -> &[f32] {
    let n = b.len() / 4;
    unsafe { std::slice::from_raw_parts(b.as_ptr() as *const f32, n) }
}

pub fn open_stream(spec: &OpenSpec, io: StreamIo) -> Result<Stream, String> {
    let output = matches!(io, StreamIo::Out(_));
    let rate = spec.rate.max(1000);
    let channels = spec.channels.max(1);
    let frames = if spec.frames == 0 { 512 } else { spec.frames };
    let dev = device(spec.device);
    let agg_rt = dev.as_ref().and_then(|d| {
        let g = lock(&AGGREGATES);
        g.iter().find(|a| a.id == d.id).map(|a| {
            (
                a.sink_target.clone(),
                a.source_target.clone(),
                a.spec.stacked,
                a.out_subs.clone(),
                a.in_subs.clone(),
                a.cap.clone(),
                a.input.clone(),
            )
        })
    });
    if let Some(d) = &dev {
        if !d.null && use_pipewire() {
            let mut extra = Vec::new();
            if spec.echo_cancel && !output {
                extra.push(("node.group".to_string(), "echo-cancel".to_string()));
            }
            let target = if let Some((snk, src, ..)) = &agg_rt {
                if output { snk.clone() } else { src.clone() }
            } else {
                Some(d.uid.clone())
            };
            let cfg = pw::AudioCfg {
                name: spec.name.to_string(),
                output,
                rate,
                channels,
                fmt: pod::AF_F32,
                frames,
                target,
                autoconnect: true,
                role: spec.role,
                extra,
            };
            let pio = match io {
                StreamIo::Out(mut f) => pw::Io::Out(Box::new(move |b, n| f(as_f32_mut(b), n))),
                StreamIo::In(mut f) => pw::Io::In(Box::new(move |b, n| {
                    if INPUT_MUTED.load(Ordering::Relaxed) {
                        let z = vec![0f32; b.len() / 4];
                        f(&z, n);
                    } else {
                        f(as_f32(b), n)
                    }
                })),
            };
            let s = pw::PwStream::audio(&cfg, pio)?;
            note_running(d.id, 1);
            return Ok(Stream { inner: Inner::Pw(s), dev: d.id, rate, channels, output, frames });
        }
    }
    // Silent / capturing stream.
    let (cap, input, keep, agg_null) = if let Some((_, _, stacked, out_subs, in_subs, acap, ain)) = agg_rt {
        let mut sub_caps = Vec::new();
        let mut sub_ins = Vec::new();
        {
            let g = lock(&NULLS);
            for (sid, sch) in &out_subs {
                if let Some(n) = g.iter().find(|n| n.id == *sid) {
                    sub_caps.push((n.cap.clone(), *sch, n.keep));
                }
            }
            for (sid, sch) in &in_subs {
                if let Some(n) = g.iter().find(|n| n.id == *sid) {
                    sub_ins.push((n.input.clone(), *sch));
                }
            }
        }
        (acap, ain, true, Some((stacked, sub_caps, sub_ins)))
    } else {
        let g = lock(&NULLS);
        match g.iter().find(|n| Some(n.id) == dev.as_ref().map(|d| d.id)) {
            Some(n) => (n.cap.clone(), n.input.clone(), n.keep, None),
            None => (
                Arc::new(Mutex::new(NullCapture { frames: Vec::new(), rate, channels, renders: 0 })),
                Arc::new(Mutex::new(Vec::new())),
                false,
                None,
            ),
        }
    };
    {
        let mut c = lock(&cap);
        c.rate = rate;
        c.channels = channels;
    }
    let run = Arc::new(AtomicBool::new(false));
    let stop = Arc::new(AtomicBool::new(false));
    let (r2, s2) = (run.clone(), stop.clone());
    let speed: f64 = std::env::var("OBUNTU_MAC_AUDIO_SPEED").ok().and_then(|v| v.parse().ok()).unwrap_or(1.0);
    let handle = std::thread::Builder::new()
        .name("obuntu-null-audio".into())
        .spawn(move || {
            crate::guest::attach_thread();
            let mut io = io;
            let period = std::time::Duration::from_secs_f64(frames as f64 / rate as f64 / speed.max(0.01));
            let mut next = std::time::Instant::now();
            let mut buf = vec![0f32; (frames * channels) as usize];
            while !s2.load(Ordering::SeqCst) {
                if !r2.load(Ordering::SeqCst) {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                    next = std::time::Instant::now();
                    continue;
                }
                match &mut io {
                    StreamIo::Out(f) => {
                        for v in buf.iter_mut() {
                            *v = 0.0;
                        }
                        f(&mut buf, frames);
                        let mut c = lock(&cap);
                        c.renders += 1;
                        if keep {
                            c.frames.extend_from_slice(&buf);
                        }
                        drop(c);
                        if let Some((stacked, sub_caps, _)) = &agg_null {
                            let ch = channels as usize;
                            let mut off = 0usize;
                            for (scap, sch, skeep) in sub_caps {
                                let sc = (*sch).max(1) as usize;
                                let mut sc_guard = lock(scap);
                                sc_guard.rate = rate;
                                sc_guard.channels = sc as u32;
                                sc_guard.renders += 1;
                                if *skeep {
                                    for fr in 0..frames as usize {
                                        for k in 0..sc {
                                            let src_c = if *stacked { k.min(ch - 1) } else { off + k };
                                            let sample = if src_c < ch { buf[fr * ch + src_c] } else { 0.0 };
                                            sc_guard.frames.push(sample);
                                        }
                                    }
                                }
                                if !*stacked {
                                    off += sc;
                                }
                            }
                        }
                    }
                    StreamIo::In(f) => {
                        for v in buf.iter_mut() {
                            *v = 0.0;
                        }
                        let muted = INPUT_MUTED.load(Ordering::Relaxed);
                        let ch = channels as usize;
                        if let Some((stacked, _, sub_ins)) = &agg_null {
                            if !sub_ins.is_empty() {
                                let mut off = 0usize;
                                for (sinp, sch) in sub_ins {
                                    let sc = (*sch).max(1) as usize;
                                    let mut inp = lock(sinp);
                                    let take = (frames as usize).min(inp.len());
                                    for i in 0..take {
                                        let v = if muted { 0.0 } else { inp[i] };
                                        if *stacked {
                                            for c in 0..ch {
                                                buf[i * ch + c] += v;
                                            }
                                        } else {
                                            for k in 0..sc {
                                                if off + k < ch {
                                                    buf[i * ch + off + k] = v;
                                                }
                                            }
                                        }
                                    }
                                    inp.drain(..take);
                                    if !*stacked {
                                        off += sc;
                                    }
                                }
                            }
                        }
                        {
                            let mut inp = lock(&input);
                            if !inp.is_empty() {
                                let take = (frames as usize).min(inp.len());
                                for i in 0..take {
                                    for c in 0..ch {
                                        buf[i * ch + c] = if muted { 0.0 } else { inp[i] };
                                    }
                                }
                                inp.drain(..take);
                            }
                        }
                        f(&buf, frames);
                    }
                }
                next += period;
                let now = std::time::Instant::now();
                if next > now {
                    std::thread::sleep(next - now);
                } else if now - next > period * 20 {
                    next = now;
                }
            }
        })
        .map_err(|e| e.to_string())?;
    let dev_id = dev.as_ref().map(|d| d.id).unwrap_or(0);
    note_running(dev_id, 1);
    Ok(Stream { inner: Inner::Null(NullStream { run, stop, handle: Some(handle) }), dev: dev_id, rate, channels, output, frames })
}

impl Stream {
    pub fn start(&self) {
        match &self.inner {
            Inner::Pw(s) => s.set_active(true),
            Inner::Null(n) => n.run.store(true, Ordering::SeqCst),
        }
    }
    pub fn stop(&self) {
        match &self.inner {
            Inner::Pw(s) => s.set_active(false),
            Inner::Null(n) => n.run.store(false, Ordering::SeqCst),
        }
    }
    pub fn is_pipewire(&self) -> bool {
        matches!(self.inner, Inner::Pw(_))
    }
}

static RUNNING: Mutex<Vec<(u32, i32)>> = Mutex::new(Vec::new());

fn note_running(dev: u32, delta: i32) {
    let mut g = lock(&RUNNING);
    if let Some(e) = g.iter_mut().find(|(d, _)| *d == dev) {
        e.1 += delta;
    } else {
        g.push((dev, delta));
    }
}

/// How many streams are open on the device right now.
pub fn running(dev: u32) -> i32 {
    lock(&RUNNING).iter().find(|(d, _)| *d == dev).map(|(_, n)| *n).unwrap_or(0)
}

impl Drop for Stream {
    fn drop(&mut self) {
        note_running(self.dev, -1);
        if let Inner::Null(n) = &mut self.inner {
            n.stop.store(true, Ordering::SeqCst);
            if let Some(h) = n.handle.take() {
                let _ = h.join();
            }
        }
    }
}

/// AVAudioApplication.inputMuted: while set, every capture stream of this app reads silence.
pub static INPUT_MUTED: AtomicBool = AtomicBool::new(false);

/// The same clock `mach_absolute_time` gives Mac code (nanoseconds, CLOCK_MONOTONIC).
pub fn host_time_ns() -> u64 {
    obuntu_abi_darwin::mach_ipc::mach_absolute_time()
}
