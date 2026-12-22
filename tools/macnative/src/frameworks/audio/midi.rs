//! CoreMIDI over the Linux ALSA Sequencer (`libasound.so.2` via `dlopen`).
//!
//! Clients open real `snd_seq_t` handles on `/dev/snd/seq`, enumerate hardware and software
//! ALSA sequencer ports as CoreMIDI sources/destinations/devices, subscribe to the kernel
//! `System:Announce` port for hotplug notifications, and exchange MIDI 1.0 byte packets and
//! MIDI 1.0 / 2.0 Universal MIDI Packets (UMP) in real time.

#![allow(non_snake_case, dead_code, clippy::missing_safety_doc)]

use super::backend::host_time_ns;
use super::consts;
use super::dl::Lib;
use super::types::*;
use crate::frameworks::corefoundation::cf::{self, bridge, CFTypeRef};
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_long, c_uint, c_void, CStr, CString};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

extern "C" {
    fn poll(fds: *mut PollFd, nfds: u64, timeout: c_int) -> c_int;
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct PollFd {
    fd: c_int,
    events: i16,
    revents: i16,
}

const POLLIN: i16 = 1;

crate::dl_api! {
    pub struct Alsa {
        fn snd_seq_open(handle: *mut *mut c_void, name: *const c_char, streams: c_int, mode: c_int) -> c_int;
        fn snd_seq_close(handle: *mut c_void) -> c_int;
        fn snd_seq_set_client_name(seq: *mut c_void, name: *const c_char) -> c_int;
        fn snd_seq_client_id(seq: *mut c_void) -> c_int;
        fn snd_seq_create_simple_port(seq: *mut c_void, name: *const c_char, caps: c_uint, ty: c_uint) -> c_int;
        fn snd_seq_delete_simple_port(seq: *mut c_void, port: c_int) -> c_int;
        fn snd_seq_connect_from(seq: *mut c_void, my_port: c_int, src_client: c_int, src_port: c_int) -> c_int;
        fn snd_seq_connect_to(seq: *mut c_void, my_port: c_int, dest_client: c_int, dest_port: c_int) -> c_int;
        fn snd_seq_disconnect_from(seq: *mut c_void, my_port: c_int, src_client: c_int, src_port: c_int) -> c_int;
        fn snd_seq_disconnect_to(seq: *mut c_void, my_port: c_int, dest_client: c_int, dest_port: c_int) -> c_int;
        fn snd_seq_event_output_direct(seq: *mut c_void, ev: *mut SndSeqEvent) -> c_int;
        fn snd_seq_drain_output(seq: *mut c_void) -> c_int;
        fn snd_seq_event_input(seq: *mut c_void, ev: *mut *mut SndSeqEvent) -> c_int;
        fn snd_seq_event_input_pending(seq: *mut c_void, fetch_sequencer: c_int) -> c_int;
        fn snd_seq_poll_descriptors_count(seq: *mut c_void, events: i16) -> c_int;
        fn snd_seq_poll_descriptors(seq: *mut c_void, pfds: *mut PollFd, space: c_uint, events: i16) -> c_int;
        fn snd_seq_client_info_malloc(ptr: *mut *mut c_void) -> c_int;
        fn snd_seq_client_info_free(ptr: *mut c_void);
        fn snd_seq_client_info_set_client(info: *mut c_void, client: c_int);
        fn snd_seq_client_info_get_client(info: *const c_void) -> c_int;
        fn snd_seq_client_info_get_name(info: *const c_void) -> *const c_char;
        fn snd_seq_client_info_get_type(info: *const c_void) -> c_int;
        fn snd_seq_client_info_get_card(info: *const c_void) -> c_int;
        fn snd_seq_query_next_client(seq: *mut c_void, info: *mut c_void) -> c_int;
        fn snd_seq_port_info_malloc(ptr: *mut *mut c_void) -> c_int;
        fn snd_seq_port_info_free(ptr: *mut c_void);
        fn snd_seq_port_info_set_client(info: *mut c_void, client: c_int);
        fn snd_seq_port_info_set_port(info: *mut c_void, port: c_int);
        fn snd_seq_port_info_get_port(info: *const c_void) -> c_int;
        fn snd_seq_port_info_get_name(info: *const c_void) -> *const c_char;
        fn snd_seq_port_info_get_capability(info: *const c_void) -> c_uint;
        fn snd_seq_port_info_get_type(info: *const c_void) -> c_uint;
        fn snd_seq_query_next_port(seq: *mut c_void, info: *mut c_void) -> c_int;
        fn snd_midi_event_new(bufsize: usize, rdev: *mut *mut c_void) -> c_int;
        fn snd_midi_event_free(dev: *mut c_void);
        fn snd_midi_event_no_status(dev: *mut c_void, on: c_int);
        fn snd_midi_event_reset_encode(dev: *mut c_void);
        fn snd_midi_event_reset_decode(dev: *mut c_void);
        fn snd_midi_event_encode_byte(dev: *mut c_void, c: c_int, ev: *mut SndSeqEvent) -> c_int;
        fn snd_midi_event_decode(dev: *mut c_void, buf: *mut u8, count: c_long, ev: *const SndSeqEvent) -> c_long;
    }
}

fn alsa() -> Option<&'static Alsa> {
    static A: OnceLock<Option<Alsa>> = OnceLock::new();
    A.get_or_init(|| Alsa::load(&Lib::open(&["libasound.so.2"])?)).as_ref()
}

const SND_SEQ_OPEN_DUPLEX: c_int = 3;
const SND_SEQ_NONBLOCK: c_int = 1;
const SND_SEQ_PORT_CAP_READ: c_uint = 0x01;
const SND_SEQ_PORT_CAP_WRITE: c_uint = 0x02;
const SND_SEQ_PORT_CAP_SUBS_READ: c_uint = 0x20;
const SND_SEQ_PORT_CAP_SUBS_WRITE: c_uint = 0x40;
const SND_SEQ_PORT_CAP_NO_EXPORT: c_uint = 0x80;
const SND_SEQ_PORT_TYPE_MIDI_GENERIC: c_uint = 0x02;
const SND_SEQ_PORT_TYPE_APPLICATION: c_uint = 0x10_0000;
const SND_SEQ_QUEUE_DIRECT: u8 = 253;
const SND_SEQ_ADDRESS_SUBSCRIBERS: u8 = 254;
const SND_SEQ_CLIENT_SYSTEM: c_int = 0;
const SND_SEQ_PORT_SYSTEM_ANNOUNCE: c_int = 1;

// System announce event types in <sound/asequencer.h>
const EV_CLIENT_START: u8 = 60;
const EV_CLIENT_EXIT: u8 = 61;
const EV_PORT_START: u8 = 63;
const EV_PORT_EXIT: u8 = 64;
const EV_PORT_CHANGE: u8 = 65;

/// `snd_seq_addr_t` (2 bytes).
#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash, Debug)]
pub struct SeqAddr {
    pub client: u8,
    pub port: u8,
}

/// `snd_seq_event_t` (28 bytes on x86_64 Linux).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct SndSeqEvent {
    pub ty: u8,
    pub flags: u8,
    pub tag: u8,
    pub queue: u8,
    pub time: [u8; 8],
    pub source: SeqAddr,
    pub dest: SeqAddr,
    pub data: [u8; 12],
}
impl Default for SndSeqEvent {
    fn default() -> Self {
        SndSeqEvent {
            ty: 0,
            flags: 0,
            tag: 0,
            queue: SND_SEQ_QUEUE_DIRECT,
            time: [0; 8],
            source: SeqAddr::default(),
            dest: SeqAddr::default(),
            data: [0; 12],
        }
    }
}

// CoreMIDI OSStatus codes
pub const ERR_INVALID_CLIENT: OSStatus = -10830;
pub const ERR_INVALID_PORT: OSStatus = -10831;
pub const ERR_WRONG_ENDPOINT_TYPE: OSStatus = -10832;
pub const ERR_NO_CONNECTION: OSStatus = -10833;
pub const ERR_UNKNOWN_ENDPOINT: OSStatus = -10834;
pub const ERR_UNKNOWN_PROPERTY: OSStatus = -10835;
pub const ERR_WRONG_PROPERTY_TYPE: OSStatus = -10836;
pub const ERR_ID_NOT_UNIQUE: OSStatus = -10843;
pub const ERR_SERVER_START: OSStatus = -10844;

pub const PROTOCOL_1_0: u32 = 1;
pub const PROTOCOL_2_0: u32 = 2;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn cstr(s: &str) -> CString {
    CString::new(s.replace('\0', " ")).unwrap_or_default()
}

fn cf_text(s: CFTypeRef, fallback: &str) -> String {
    if s.is_null() {
        fallback.to_string()
    } else {
        cf::string::to_string(s).filter(|v| !v.is_empty()).unwrap_or_else(|| fallback.to_string())
    }
}

// ------------------------------------------------------------------ Endpoint & Object Registry

#[derive(Clone, Debug)]
struct EndpointInfo {
    handle: u32,
    addr: SeqAddr,
    is_source: bool,
    name: String,
    display_name: String,
    manufacturer: String,
    model: String,
    unique_id: i32,
    driver_version: i32,
    offline: i32,
    protocol: i32,
    is_kernel: bool,
}

#[derive(Clone, Debug)]
struct DeviceInfo {
    handle: u32,
    entity_handle: u32,
    client_id: u8,
    name: String,
    manufacturer: String,
    unique_id: i32,
    sources: Vec<u32>,
    destinations: Vec<u32>,
}

enum ReadCb {
    Proc { func: u64, refcon: u64 },
    Block1 { block: u64 },
    BlockUmp { protocol: u32, block: u64 },
}

struct PortEntry {
    handle: u32,
    client_handle: u32,
    local_port: c_int,
    name: String,
    is_output: bool,
    is_virtual_endpoint: bool,
    endpoint_handle: u32,
    cb: Option<ReadCb>,
    /// Source handle -> `connRefCon` passed to `MIDIPortConnectSource`.
    connections: Vec<(u32, SeqAddr, u64)>,
}

struct ClientEntry {
    handle: u32,
    seq: usize,
    alsa_client: c_int,
    name: String,
    notify_proc: u64,
    notify_refcon: u64,
    notify_block: u64,
    announce_port: c_int,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}
unsafe impl Send for ClientEntry {}

#[derive(Default)]
struct Registry {
    endpoints: HashMap<(u8, u8, bool), EndpointInfo>,
    by_handle: HashMap<u32, (u8, u8, bool)>,
    devices: Vec<DeviceInfo>,
    custom_int_props: HashMap<(u32, String), i32>,
    custom_str_props: HashMap<(u32, String), String>,
    clients: HashMap<u32, Arc<Mutex<ClientEntry>>>,
    ports: HashMap<u32, Arc<Mutex<PortEntry>>>,
    /// `(alsa_client, alsa_port)` of internal `MIDIInputPort` / `MIDIOutputPort` ports (never listed as endpoints).
    internal_ports: Vec<(u8, u8)>,
}

static REG: Mutex<Option<Registry>> = Mutex::new(None);
static NEXT_HANDLE: AtomicU32 = AtomicU32::new(0x1000);

fn alloc_handle() -> u32 {
    NEXT_HANDLE.fetch_add(1, Ordering::SeqCst)
}

fn with_reg<R>(f: impl FnOnce(&mut Registry) -> R) -> R {
    let mut g = lock(&REG);
    f(g.get_or_insert_with(Registry::default))
}

/// Open a short-lived query connection (or reuse an existing client's `snd_seq_t`) to refresh endpoints.
fn refresh_endpoints() {
    let Some(a) = alsa() else { return };
    unsafe {
        let mut seq: *mut c_void = std::ptr::null_mut();
        if (a.snd_seq_open)(&mut seq, c"default".as_ptr(), SND_SEQ_OPEN_DUPLEX, SND_SEQ_NONBLOCK) < 0 || seq.is_null() {
            return;
        }
        let my_cid = (a.snd_seq_client_id)(seq);
        let mut cinfo: *mut c_void = std::ptr::null_mut();
        let mut pinfo: *mut c_void = std::ptr::null_mut();
        if (a.snd_seq_client_info_malloc)(&mut cinfo) < 0 || (a.snd_seq_port_info_malloc)(&mut pinfo) < 0 {
            if !cinfo.is_null() {
                (a.snd_seq_client_info_free)(cinfo);
            }
            (a.snd_seq_close)(seq);
            return;
        }

        let internal: Vec<(u8, u8)> = with_reg(|r| r.internal_ports.clone());
        let mut seen_keys = Vec::new();
        let mut client_rows: Vec<(u8, String, String, Vec<(u8, String, c_uint, bool)>)> = Vec::new();

        (a.snd_seq_client_info_set_client)(cinfo, -1);
        while (a.snd_seq_query_next_client)(seq, cinfo) >= 0 {
            let cid = (a.snd_seq_client_info_get_client)(cinfo);
            if cid == SND_SEQ_CLIENT_SYSTEM || cid == my_cid || !(0..=255).contains(&cid) {
                continue;
            }
            let cname_p = (a.snd_seq_client_info_get_name)(cinfo);
            let cname = if cname_p.is_null() { format!("Client {cid}") } else { CStr::from_ptr(cname_p).to_string_lossy().into_owned() };
            let ctype = (a.snd_seq_client_info_get_type)(cinfo);
            let card = (a.snd_seq_client_info_get_card)(cinfo);
            let is_kernel = ctype == 2 || card >= 0;
            let mfr = if is_kernel { "ALSA Hardware".to_string() } else { "ALSA Software".to_string() };

            let mut ports = Vec::new();
            (a.snd_seq_port_info_set_client)(pinfo, cid);
            (a.snd_seq_port_info_set_port)(pinfo, -1);
            while (a.snd_seq_query_next_port)(seq, pinfo) >= 0 {
                let pid = (a.snd_seq_port_info_get_port)(pinfo);
                if !(0..=255).contains(&pid) {
                    continue;
                }
                if internal.contains(&(cid as u8, pid as u8)) {
                    continue;
                }
                let cap = (a.snd_seq_port_info_get_capability)(pinfo);
                if cap & SND_SEQ_PORT_CAP_NO_EXPORT != 0 {
                    continue;
                }
                let pname_p = (a.snd_seq_port_info_get_name)(pinfo);
                let pname = if pname_p.is_null() { format!("Port {pid}") } else { CStr::from_ptr(pname_p).to_string_lossy().into_owned() };
                // Skip PipeWire / ALSA "Midi Through" only? No — Midi Through IS a real ALSA MIDI loopback port on Linux!
                ports.push((pid as u8, pname, cap, is_kernel));
            }
            if !ports.is_empty() {
                client_rows.push((cid as u8, cname, mfr, ports));
            }
        }

        (a.snd_seq_port_info_free)(pinfo);
        (a.snd_seq_client_info_free)(cinfo);
        (a.snd_seq_close)(seq);

        with_reg(|reg| {
            let mut devices = Vec::new();
            for (cid, cname, mfr, ports) in client_rows {
                let mut dev_sources = Vec::new();
                let mut dev_dests = Vec::new();
                for (pid, pname, cap, is_kernel) in ports {
                    let can_src = (cap & (SND_SEQ_PORT_CAP_READ | SND_SEQ_PORT_CAP_SUBS_READ)) == (SND_SEQ_PORT_CAP_READ | SND_SEQ_PORT_CAP_SUBS_READ);
                    let can_dst = (cap & (SND_SEQ_PORT_CAP_WRITE | SND_SEQ_PORT_CAP_SUBS_WRITE)) == (SND_SEQ_PORT_CAP_WRITE | SND_SEQ_PORT_CAP_SUBS_WRITE);
                    let disp = if pname.starts_with(&cname) { pname.clone() } else { format!("{cname} {pname}") };
                    for (flag, is_source) in [(can_src, true), (can_dst, false)] {
                        if !flag {
                            continue;
                        }
                        let key = (cid, pid, is_source);
                        seen_keys.push(key);
                        let uid = ((cid as i32) << 16) | ((pid as i32) << 1) | (is_source as i32);
                        let handle = if let Some(existing) = reg.endpoints.get_mut(&key) {
                            existing.name = pname.clone();
                            existing.display_name = disp.clone();
                            existing.manufacturer = mfr.clone();
                            existing.model = cname.clone();
                            existing.offline = 0;
                            existing.handle
                        } else {
                            let h = alloc_handle();
                            reg.endpoints.insert(
                                key,
                                EndpointInfo {
                                    handle: h,
                                    addr: SeqAddr { client: cid, port: pid },
                                    is_source,
                                    name: pname.clone(),
                                    display_name: disp.clone(),
                                    manufacturer: mfr.clone(),
                                    model: cname.clone(),
                                    unique_id: uid,
                                    driver_version: 0x0001_020f,
                                    offline: 0,
                                    protocol: PROTOCOL_1_0 as i32,
                                    is_kernel,
                                },
                            );
                            reg.by_handle.insert(h, key);
                            h
                        };
                        if is_source {
                            dev_sources.push(handle);
                        } else {
                            dev_dests.push(handle);
                        }
                    }
                }
                if !dev_sources.is_empty() || !dev_dests.is_empty() {
                    let existing = reg.devices.iter().find(|d| d.client_id == cid).map(|d| (d.handle, d.entity_handle));
                    let (dh, eh) = existing.unwrap_or_else(|| (alloc_handle(), alloc_handle()));
                    devices.push(DeviceInfo {
                        handle: dh,
                        entity_handle: eh,
                        client_id: cid,
                        name: cname,
                        manufacturer: mfr,
                        unique_id: (cid as i32) << 16,
                        sources: dev_sources,
                        destinations: dev_dests,
                    });
                }
            }
            for (k, ep) in reg.endpoints.iter_mut() {
                if !seen_keys.contains(k) {
                    ep.offline = 1;
                }
            }
            reg.devices = devices;
        });
    }
}

fn live_endpoints(is_source: bool) -> Vec<EndpointInfo> {
    refresh_endpoints();
    with_reg(|reg| {
        let mut list: Vec<EndpointInfo> = reg
            .endpoints
            .values()
            .filter(|e| e.is_source == is_source && e.offline == 0)
            .cloned()
            .collect();
        list.sort_by_key(|e| (e.addr.client, e.addr.port));
        list
    })
}

// ------------------------------------------------------------------ MIDI 1.0 <-> UMP conversion

/// Convert raw MIDI 1.0 message bytes into Universal MIDI Packet (UMP) 32-bit words.
pub fn midi1_to_ump(bytes: &[u8], protocol: u32) -> Vec<u32> {
    let mut words = Vec::new();
    let mut i = 0usize;
    let mut running_status = 0u8;

    while i < bytes.len() {
        let b0 = bytes[i];
        if b0 >= 0xF8 {
            // System Real-Time (1 byte): MT=0x1, group=0
            words.push(0x1000_0000 | ((b0 as u32) << 16));
            i += 1;
            continue;
        }
        if b0 == 0xF0 {
            // SysEx: gather up to 0xF7 (or end of slice) and emit MT=0x3 64-bit SysEx7 packets (up to 6 payload bytes each).
            i += 1;
            let start = i;
            while i < bytes.len() && bytes[i] != 0xF7 && (bytes[i] < 0x80 || bytes[i] >= 0xF8) {
                i += 1;
            }
            let payload: Vec<u8> = bytes[start..i].iter().copied().filter(|b| *b < 0x80).collect();
            if i < bytes.len() && bytes[i] == 0xF7 {
                i += 1;
            }
            if payload.is_empty() {
                words.push(0x3000_0000);
                words.push(0);
            } else {
                let chunks: Vec<&[u8]> = payload.chunks(6).collect();
                let n_chunks = chunks.len();
                for (ci, ch) in chunks.into_iter().enumerate() {
                    let status: u32 = if n_chunks == 1 {
                        0x0 // complete in one UMP
                    } else if ci == 0 {
                        0x1 // start
                    } else if ci + 1 == n_chunks {
                        0x3 // end
                    } else {
                        0x2 // continue
                    };
                    let mut p = [0u8; 6];
                    p[..ch.len()].copy_from_slice(ch);
                    let w0 = 0x3000_0000 | (status << 20) | ((ch.len() as u32) << 16) | ((p[0] as u32) << 8) | (p[1] as u32);
                    let w1 = ((p[2] as u32) << 24) | ((p[3] as u32) << 16) | ((p[4] as u32) << 8) | (p[5] as u32);
                    words.push(w0);
                    words.push(w1);
                }
            }
            running_status = 0;
            continue;
        }
        if (0xF1..=0xF6).contains(&b0) {
            running_status = 0;
            let len = match b0 {
                0xF1 | 0xF3 => 2,
                0xF2 => 3,
                _ => 1,
            };
            let d1 = if len >= 2 && i + 1 < bytes.len() { bytes[i + 1] & 0x7F } else { 0 };
            let d2 = if len >= 3 && i + 2 < bytes.len() { bytes[i + 2] & 0x7F } else { 0 };
            words.push(0x1000_0000 | ((b0 as u32) << 16) | ((d1 as u32) << 8) | (d2 as u32));
            i += len.min(bytes.len() - i);
            continue;
        }
        let status = if b0 & 0x80 != 0 {
            running_status = b0;
            i += 1;
            b0
        } else if running_status != 0 {
            running_status
        } else {
            i += 1;
            continue;
        };
        let high = status & 0xF0;
        let d_len = if high == 0xC0 || high == 0xD0 { 1 } else { 2 };
        if i + d_len > bytes.len() {
            break;
        }
        let d1 = bytes[i] & 0x7F;
        let d2 = if d_len == 2 { bytes[i + 1] & 0x7F } else { 0 };
        i += d_len;

        if protocol == PROTOCOL_2_0 {
            let ch = (status & 0x0F) as u32;
            let scale7_16 = |v: u8| -> u32 {
                let v = v as u32;
                if v <= 64 { v << 9 } else { (v << 9) | ((v - 64) << 3) | ((v - 64) >> 3) }
            };
            let scale7_32 = |v: u8| -> u32 {
                let s16 = scale7_16(v);
                (s16 << 16) | s16
            };
            let scale14_32 = |v: u32| -> u32 {
                if v <= 0x2000 { v << 18 } else { (v << 18) | ((v - 0x2000) << 5) | ((v - 0x2000) >> 8) }
            };
            match high {
                0x80 => {
                    words.push(0x4000_0000 | (0x8 << 20) | (ch << 16) | ((d1 as u32) << 8));
                    words.push(scale7_16(d2) << 16);
                }
                0x90 => {
                    let vel16 = if d2 == 0 { 0 } else { scale7_16(d2).max(1) };
                    let op = if d2 == 0 { 0x8 } else { 0x9 };
                    words.push(0x4000_0000 | (op << 20) | (ch << 16) | ((d1 as u32) << 8));
                    words.push(vel16 << 16);
                }
                0xA0 => {
                    words.push(0x4000_0000 | (0xA << 20) | (ch << 16) | ((d1 as u32) << 8));
                    words.push(scale7_32(d2));
                }
                0xB0 => {
                    words.push(0x4000_0000 | (0xB << 20) | (ch << 16) | ((d1 as u32) << 8));
                    words.push(scale7_32(d2));
                }
                0xC0 => {
                    words.push(0x4000_0000 | (0xC << 20) | (ch << 16));
                    words.push((d1 as u32) << 24);
                }
                0xD0 => {
                    words.push(0x4000_0000 | (0xD << 20) | (ch << 16));
                    words.push(scale7_32(d1));
                }
                0xE0 => {
                    let v14 = ((d2 as u32) << 7) | (d1 as u32);
                    words.push(0x4000_0000 | (0xE << 20) | (ch << 16));
                    words.push(scale14_32(v14));
                }
                _ => {}
            }
        } else {
            words.push(0x2000_0000 | ((status as u32) << 16) | ((d1 as u32) << 8) | (d2 as u32));
        }
    }
    words
}

/// Convert Universal MIDI Packet (UMP) 32-bit words into raw MIDI 1.0 bytes for ALSA sequencer encoding.
pub fn ump_to_midi1(words: &[u32]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut sysex_open = false;
    let mut i = 0usize;
    while i < words.len() {
        let w0 = words[i];
        let mt = (w0 >> 28) & 0xF;
        let step = match mt {
            0x0..=0x2 | 0x6..=0x7 => 1,
            0x3..=0x4 | 0x8..=0xA => 2,
            0xB..=0xC => 3,
            _ => 4,
        };
        match mt {
            0x1 => {
                let status = ((w0 >> 16) & 0xFF) as u8;
                let d1 = ((w0 >> 8) & 0x7F) as u8;
                let d2 = (w0 & 0x7F) as u8;
                out.push(status);
                match status {
                    0xF1 | 0xF3 => out.push(d1),
                    0xF2 => {
                        out.push(d1);
                        out.push(d2);
                    }
                    _ => {}
                }
            }
            0x2 => {
                let status = ((w0 >> 16) & 0xFF) as u8;
                let d1 = ((w0 >> 8) & 0x7F) as u8;
                let d2 = (w0 & 0x7F) as u8;
                let high = status & 0xF0;
                if high >= 0x80 && high <= 0xE0 {
                    out.push(status);
                    out.push(d1);
                    if high != 0xC0 && high != 0xD0 {
                        out.push(d2);
                    }
                }
            }
            0x3 if i + 1 < words.len() => {
                let w1 = words[i + 1];
                let status = (w0 >> 20) & 0xF;
                let count = ((w0 >> 16) & 0xF).min(6) as usize;
                let payload = [
                    ((w0 >> 8) & 0x7F) as u8,
                    (w0 & 0x7F) as u8,
                    ((w1 >> 24) & 0x7F) as u8,
                    ((w1 >> 16) & 0x7F) as u8,
                    ((w1 >> 8) & 0x7F) as u8,
                    (w1 & 0x7F) as u8,
                ];
                if (status == 0 || status == 1) && !sysex_open {
                    out.push(0xF0);
                    sysex_open = true;
                }
                out.extend_from_slice(&payload[..count]);
                if (status == 0 || status == 3) && sysex_open {
                    out.push(0xF7);
                    sysex_open = false;
                }
            }
            0x4 if i + 1 < words.len() => {
                let w1 = words[i + 1];
                let op = ((w0 >> 20) & 0xF) as u8;
                let ch = ((w0 >> 16) & 0xF) as u8;
                let idx = ((w0 >> 8) & 0x7F) as u8;
                match op {
                    0x8 => out.extend_from_slice(&[0x80 | ch, idx, ((w1 >> 25) & 0x7F) as u8]),
                    0x9 => {
                        let vel7 = (((w1 >> 25) & 0x7F) as u8).max(if (w1 >> 16) != 0 { 1 } else { 0 });
                        out.extend_from_slice(&[0x90 | ch, idx, vel7]);
                    }
                    0xA => out.extend_from_slice(&[0xA0 | ch, idx, ((w1 >> 25) & 0x7F) as u8]),
                    0xB => out.extend_from_slice(&[0xB0 | ch, idx, ((w1 >> 25) & 0x7F) as u8]),
                    0xC => {
                        if w0 & 1 != 0 {
                            out.extend_from_slice(&[0xB0 | ch, 0x00, ((w1 >> 8) & 0x7F) as u8, 0xB0 | ch, 0x20, (w1 & 0x7F) as u8]);
                        }
                        out.extend_from_slice(&[0xC0 | ch, ((w1 >> 24) & 0x7F) as u8]);
                    }
                    0xD => out.extend_from_slice(&[0xD0 | ch, ((w1 >> 25) & 0x7F) as u8]),
                    0xE => {
                        let v14 = (w1 >> 18) & 0x3FFF;
                        out.extend_from_slice(&[0xE0 | ch, (v14 & 0x7F) as u8, ((v14 >> 7) & 0x7F) as u8]);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        i += step;
    }
    if sysex_open {
        out.push(0xF7);
    }
    out
}

// ------------------------------------------------------------------ Packet list / Event list walkers & senders

unsafe fn parse_packet_list(list: *const u8) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    if list.is_null() {
        return out;
    }
    let n = (list as *const u32).read_unaligned() as usize;
    let mut cur = list.add(4);
    for _ in 0..n {
        let len = (cur.add(8) as *const u16).read_unaligned() as usize;
        let slice = std::slice::from_raw_parts(cur.add(10), len);
        out.push(slice.to_vec());
        cur = cur.add(10 + len);
    }
    out
}

unsafe fn parse_event_list(list: *const u8) -> Vec<u32> {
    let mut out = Vec::new();
    if list.is_null() {
        return out;
    }
    let n = (list.add(4) as *const u32).read_unaligned() as usize;
    let mut cur = list.add(8);
    for _ in 0..n {
        let wc = ((cur.add(8) as *const u32).read_unaligned() as usize).min(64);
        let words = std::slice::from_raw_parts(cur.add(12) as *const u32, wc);
        out.extend_from_slice(words);
        cur = cur.add(12 + wc * 4);
    }
    out
}

fn send_midi_bytes_alsa(seq: *mut c_void, src: SeqAddr, dst: SeqAddr, packets: &[Vec<u8>]) -> OSStatus {
    let Some(a) = alsa() else { return ERR_SERVER_START };
    unsafe {
        let mut mev: *mut c_void = std::ptr::null_mut();
        if (a.snd_midi_event_new)(4096, &mut mev) < 0 || mev.is_null() {
            return ERR_SERVER_START;
        }
        (a.snd_midi_event_no_status)(mev, 1);
        for pkt in packets {
            (a.snd_midi_event_reset_encode)(mev);
            let mut ev = SndSeqEvent::default();
            for &byte in pkt {
                let r = (a.snd_midi_event_encode_byte)(mev, byte as c_int, &mut ev);
                if r == 1 {
                    ev.source = src;
                    ev.dest = dst;
                    ev.queue = SND_SEQ_QUEUE_DIRECT;
                    ev.flags &= !0x03;
                    (a.snd_seq_event_output_direct)(seq, &mut ev);
                    ev = SndSeqEvent::default();
                }
            }
        }
        (a.snd_midi_event_free)(mev);
    }
    NO_ERR
}

// ------------------------------------------------------------------ Client event loop

fn deliver_incoming_bytes(cb: &ReadCb, conn_refcon: u64, bytes: &[u8], ts: u64) {
    if bytes.is_empty() {
        return;
    }
    match cb {
        ReadCb::Proc { func, refcon } => {
            let cap = 64 + bytes.len();
            let mut buf = vec![0u8; cap];
            unsafe {
                let p = MIDIPacketListInit(buf.as_mut_ptr());
                let ok = MIDIPacketListAdd(buf.as_mut_ptr(), cap as u64, p, ts, bytes.len() as u64, bytes.as_ptr());
                if !ok.is_null() && *func != 0 {
                    let f: extern "C" fn(*const u8, u64, u64) = std::mem::transmute(*func);
                    f(buf.as_ptr(), *refcon, conn_refcon);
                }
            }
        }
        ReadCb::Block1 { block } => {
            let cap = 64 + bytes.len();
            let mut buf = vec![0u8; cap];
            unsafe {
                let p = MIDIPacketListInit(buf.as_mut_ptr());
                let ok = MIDIPacketListAdd(buf.as_mut_ptr(), cap as u64, p, ts, bytes.len() as u64, bytes.as_ptr());
                if !ok.is_null() && *block != 0 {
                    let fp = ((*block as *const u8).add(16) as *const u64).read_unaligned();
                    if fp != 0 {
                        let fp = crate::rosetta::bridge::ensure_host_callable(fp);
                        let f: extern "C" fn(u64, *const u8, u64) = std::mem::transmute(fp);
                        f(*block, buf.as_ptr(), conn_refcon);
                    }
                }
            }
        }
        ReadCb::BlockUmp { protocol, block } => {
            let words = midi1_to_ump(bytes, *protocol);
            if words.is_empty() || *block == 0 {
                return;
            }
            let cap = 64 + words.len() * 8;
            let mut buf = vec![0u8; cap];
            unsafe {
                let mut cur = MIDIEventListInit(buf.as_mut_ptr(), *protocol);
                for chunk in words.chunks(64) {
                    cur = MIDIEventListAdd(buf.as_mut_ptr(), cap as u64, cur, ts, chunk.len() as u64, chunk.as_ptr());
                    if cur.is_null() {
                        break;
                    }
                }
                let fp = ((*block as *const u8).add(16) as *const u64).read_unaligned();
                if fp != 0 {
                    let fp = crate::rosetta::bridge::ensure_host_callable(fp);
                    let f: extern "C" fn(u64, *const u8, u64) = std::mem::transmute(fp);
                    f(*block, buf.as_ptr(), conn_refcon);
                }
            }
        }
    }
}

fn spawn_client_reader(client_handle: u32, seq_usize: usize, announce_port: c_int, stop: Arc<AtomicBool>) -> Option<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name("obuntu-coremidi".into())
        .spawn(move || {
            crate::frameworks::tsd::ensure();
            let Some(a) = alsa() else { return };
            let seq = seq_usize as *mut c_void;
            let mut decoder: *mut c_void = std::ptr::null_mut();
            unsafe {
                if (a.snd_midi_event_new)(4096, &mut decoder) >= 0 && !decoder.is_null() {
                    (a.snd_midi_event_no_status)(decoder, 1);
                }
            }
            let mut decode_buf = vec![0u8; 4096];
            while !stop.load(Ordering::SeqCst) {
                let mut pfds = [PollFd::default(); 4];
                let nfds = unsafe {
                    let cnt = (a.snd_seq_poll_descriptors_count)(seq, POLLIN).clamp(0, 4) as c_uint;
                    if cnt == 0 { 0 } else { (a.snd_seq_poll_descriptors)(seq, pfds.as_mut_ptr(), cnt, POLLIN).max(0) as u64 }
                };
                if nfds > 0 {
                    let r = unsafe { poll(pfds.as_mut_ptr(), nfds, 25) };
                    if r <= 0 {
                        continue;
                    }
                } else {
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }

                loop {
                    if stop.load(Ordering::SeqCst) {
                        break;
                    }
                    let mut ev_ptr: *mut SndSeqEvent = std::ptr::null_mut();
                    let rc = unsafe { (a.snd_seq_event_input)(seq, &mut ev_ptr) };
                    if rc < 0 || ev_ptr.is_null() {
                        break;
                    }
                    let ev = unsafe { *ev_ptr };
                    let ts = host_time_ns();

                    // Check system announce notifications
                    if ev.dest.port as c_int == announce_port
                        && matches!(ev.ty, EV_CLIENT_START | EV_CLIENT_EXIT | EV_PORT_START | EV_PORT_EXIT | EV_PORT_CHANGE)
                    {
                        let notify = with_reg(|reg| {
                            reg.clients
                                .get(&client_handle)
                                .map(|c| {
                                    let g = lock(c);
                                    (g.notify_proc, g.notify_refcon, g.notify_block)
                                })
                        });
                        if let Some((np, nref, nb)) = notify {
                            // MIDINotification { messageID: SInt32 = 1 (kMIDIMsgSetupChanged), messageSize: UInt32 = 8 }
                            let msg: [u32; 2] = [1, 8];
                            if np != 0 {
                                let f: extern "C" fn(*const u32, u64) = unsafe { std::mem::transmute(np) };
                                f(msg.as_ptr(), nref);
                            }
                            if nb != 0 {
                                let fp = unsafe { ((nb as *const u8).add(16) as *const u64).read_unaligned() };
                                if fp != 0 {
                                    let f: extern "C" fn(u64, *const u32) = unsafe { std::mem::transmute(fp) };
                                    f(nb, msg.as_ptr());
                                }
                            }
                        }
                        continue;
                    }

                    if decoder.is_null() {
                        continue;
                    }
                    let n_bytes = unsafe {
                        (a.snd_midi_event_reset_decode)(decoder);
                        (a.snd_midi_event_decode)(decoder, decode_buf.as_mut_ptr(), decode_buf.len() as c_long, &ev)
                    };
                    if n_bytes <= 0 {
                        continue;
                    }
                    let bytes = &decode_buf[..n_bytes as usize];

                    // Find the target port on this client and its connection refcon for `ev.source`.
                    let target_port = with_reg(|reg| {
                        reg.ports
                            .values()
                            .find(|p| {
                                let g = lock(p);
                                g.client_handle == client_handle && g.local_port == ev.dest.port as c_int
                            })
                            .cloned()
                    });
                    if let Some(p_arc) = target_port {
                        let pg = lock(&p_arc);
                        let conn_refcon = pg
                            .connections
                            .iter()
                            .find(|(_, addr, _)| *addr == ev.source)
                            .map(|(_, _, rc)| *rc)
                            .unwrap_or(0);
                        if let Some(cb) = &pg.cb {
                            deliver_incoming_bytes(cb, conn_refcon, bytes, ts);
                        }
                    }
                }
            }
            if !decoder.is_null() {
                unsafe { (a.snd_midi_event_free)(decoder) };
            }
        })
        .ok()
}

// ------------------------------------------------------------------ CoreMIDI C API

fn create_client_inner(name: CFTypeRef, notify_proc: u64, notify_refcon: u64, notify_block: u64, out: *mut u32) -> OSStatus {
    if out.is_null() {
        return PARAM_ERR;
    }
    let cname = cf_text(name, "Obuntu CoreMIDI Client");
    let h = alloc_handle();
    let stop = Arc::new(AtomicBool::new(false));
    let mut seq_usize = 0usize;
    let mut alsa_cid = -1;
    let mut announce_port = -1;
    let mut thread = None;

    if let Some(a) = alsa() {
        unsafe {
            let mut seq: *mut c_void = std::ptr::null_mut();
            if (a.snd_seq_open)(&mut seq, c"default".as_ptr(), SND_SEQ_OPEN_DUPLEX, SND_SEQ_NONBLOCK) >= 0 && !seq.is_null() {
                let cs = cstr(&cname);
                (a.snd_seq_set_client_name)(seq, cs.as_ptr());
                alsa_cid = (a.snd_seq_client_id)(seq);
                seq_usize = seq as usize;
                let ap = (a.snd_seq_create_simple_port)(
                    seq,
                    c"announce".as_ptr(),
                    SND_SEQ_PORT_CAP_WRITE | SND_SEQ_PORT_CAP_NO_EXPORT,
                    SND_SEQ_PORT_TYPE_APPLICATION,
                );
                if ap >= 0 {
                    announce_port = ap;
                    with_reg(|r| r.internal_ports.push((alsa_cid as u8, ap as u8)));
                    (a.snd_seq_connect_from)(seq, ap, SND_SEQ_CLIENT_SYSTEM, SND_SEQ_PORT_SYSTEM_ANNOUNCE);
                }
                thread = spawn_client_reader(h, seq_usize, announce_port, stop.clone());
            }
        }
    }

    let entry = Arc::new(Mutex::new(ClientEntry {
        handle: h,
        seq: seq_usize,
        alsa_client: alsa_cid,
        name: cname,
        notify_proc,
        notify_refcon,
        notify_block,
        announce_port,
        stop,
        thread,
    }));
    with_reg(|r| {
        r.clients.insert(h, entry);
    });
    unsafe { *out = h };
    NO_ERR
}

pub unsafe extern "C" fn MIDIClientCreate(name: CFTypeRef, notify: u64, refcon: u64, out: *mut u32) -> OSStatus {
    create_client_inner(name, notify, refcon, 0, out)
}
pub unsafe extern "C" fn MIDIClientCreateWithBlock(name: CFTypeRef, out: *mut u32, block: u64) -> OSStatus {
    let b = if block != 0 { crate::frameworks::blocks::copy(block as *const u8) as u64 } else { 0 };
    create_client_inner(name, 0, 0, b, out)
}
pub unsafe extern "C" fn MIDIClientDispose(client: u32) -> OSStatus {
    let (removed, ports) = with_reg(|r| {
        let c = r.clients.remove(&client);
        let p_ids: Vec<u32> = r.ports.iter().filter(|(_, p)| lock(p).client_handle == client).map(|(k, _)| *k).collect();
        let mut ps = Vec::new();
        for pid in p_ids {
            if let Some(p) = r.ports.remove(&pid) {
                ps.push(p);
            }
        }
        (c, ps)
    });
    let Some(c_arc) = removed else { return ERR_INVALID_CLIENT };
    let mut cg = lock(&c_arc);
    cg.stop.store(true, Ordering::SeqCst);
    let handle = cg.thread.take();
    let seq = cg.seq as *mut c_void;
    let cid = cg.alsa_client;
    let ap = cg.announce_port;
    drop(cg);
    if let Some(t) = handle {
        let _ = t.join();
    }
    if !seq.is_null() {
        if let Some(a) = alsa() {
            for p in ports {
                let lp = lock(&p).local_port;
                if lp >= 0 {
                    with_reg(|r| r.internal_ports.retain(|x| *x != (cid as u8, lp as u8)));
                    (a.snd_seq_delete_simple_port)(seq, lp);
                }
            }
            if ap >= 0 {
                with_reg(|r| r.internal_ports.retain(|x| *x != (cid as u8, ap as u8)));
                (a.snd_seq_delete_simple_port)(seq, ap);
            }
            (a.snd_seq_close)(seq);
        }
    }
    NO_ERR
}

pub unsafe extern "C" fn MIDIGetNumberOfSources() -> u64 {
    live_endpoints(true).len() as u64
}
pub unsafe extern "C" fn MIDIGetSource(i: u64) -> u32 {
    live_endpoints(true).get(i as usize).map(|e| e.handle).unwrap_or(0)
}
pub unsafe extern "C" fn MIDIGetNumberOfDestinations() -> u64 {
    live_endpoints(false).len() as u64
}
pub unsafe extern "C" fn MIDIGetDestination(i: u64) -> u32 {
    live_endpoints(false).get(i as usize).map(|e| e.handle).unwrap_or(0)
}
pub unsafe extern "C" fn MIDIGetNumberOfDevices() -> u64 {
    refresh_endpoints();
    with_reg(|r| r.devices.len() as u64)
}
pub unsafe extern "C" fn MIDIGetDevice(i: u64) -> u32 {
    refresh_endpoints();
    with_reg(|r| r.devices.get(i as usize).map(|d| d.handle).unwrap_or(0))
}
pub unsafe extern "C" fn MIDIDeviceGetNumberOfEntities(dev: u32) -> u64 {
    with_reg(|r| u64::from(r.devices.iter().any(|d| d.handle == dev)))
}
pub unsafe extern "C" fn MIDIDeviceGetEntity(dev: u32, idx: u64) -> u32 {
    if idx != 0 {
        return 0;
    }
    with_reg(|r| r.devices.iter().find(|d| d.handle == dev).map(|d| d.entity_handle).unwrap_or(0))
}
pub unsafe extern "C" fn MIDIEntityGetNumberOfSources(ent: u32) -> u64 {
    with_reg(|r| r.devices.iter().find(|d| d.entity_handle == ent).map(|d| d.sources.len() as u64).unwrap_or(0))
}
pub unsafe extern "C" fn MIDIEntityGetSource(ent: u32, idx: u64) -> u32 {
    with_reg(|r| r.devices.iter().find(|d| d.entity_handle == ent).and_then(|d| d.sources.get(idx as usize).copied()).unwrap_or(0))
}
pub unsafe extern "C" fn MIDIEntityGetNumberOfDestinations(ent: u32) -> u64 {
    with_reg(|r| r.devices.iter().find(|d| d.entity_handle == ent).map(|d| d.destinations.len() as u64).unwrap_or(0))
}
pub unsafe extern "C" fn MIDIEntityGetDestination(ent: u32, idx: u64) -> u32 {
    with_reg(|r| r.devices.iter().find(|d| d.entity_handle == ent).and_then(|d| d.destinations.get(idx as usize).copied()).unwrap_or(0))
}

fn create_port_inner(client: u32, name: CFTypeRef, is_output: bool, export_endpoint: Option<bool>, cb: Option<ReadCb>, out: *mut u32) -> OSStatus {
    if out.is_null() {
        return PARAM_ERR;
    }
    let Some(c_arc) = with_reg(|r| r.clients.get(&client).cloned()) else { return ERR_INVALID_CLIENT };
    let (seq, alsa_cid, client_name) = {
        let g = lock(&c_arc);
        (g.seq as *mut c_void, g.alsa_client, g.name.clone())
    };
    let pname = cf_text(name, if is_output { "Output" } else { "Input" });
    let mut local_port = -1;
    if !seq.is_null() {
        if let Some(a) = alsa() {
            let caps = match export_endpoint {
                Some(true) => SND_SEQ_PORT_CAP_READ | SND_SEQ_PORT_CAP_SUBS_READ,
                Some(false) => SND_SEQ_PORT_CAP_WRITE | SND_SEQ_PORT_CAP_SUBS_WRITE,
                None if is_output => SND_SEQ_PORT_CAP_READ | SND_SEQ_PORT_CAP_NO_EXPORT,
                None => SND_SEQ_PORT_CAP_WRITE | SND_SEQ_PORT_CAP_SUBS_WRITE | SND_SEQ_PORT_CAP_NO_EXPORT,
            };
            let cs = cstr(&pname);
            local_port = unsafe { (a.snd_seq_create_simple_port)(seq, cs.as_ptr(), caps, SND_SEQ_PORT_TYPE_MIDI_GENERIC | SND_SEQ_PORT_TYPE_APPLICATION) };
            if local_port >= 0 && export_endpoint.is_none() {
                with_reg(|r| r.internal_ports.push((alsa_cid as u8, local_port as u8)));
            }
        }
    }

    let h = alloc_handle();
    let mut ep_handle = 0;
    if let Some(is_src) = export_endpoint {
        ep_handle = h;
        if alsa_cid >= 0 && local_port >= 0 {
            let key = (alsa_cid as u8, local_port as u8, is_src);
            let uid = ((alsa_cid) << 16) | ((local_port) << 1) | (is_src as i32);
            let disp = if pname.starts_with(&client_name) { pname.clone() } else { format!("{client_name} {pname}") };
            with_reg(|r| {
                r.endpoints.insert(
                    key,
                    EndpointInfo {
                        handle: h,
                        addr: SeqAddr { client: alsa_cid as u8, port: local_port as u8 },
                        is_source: is_src,
                        name: pname.clone(),
                        display_name: disp,
                        manufacturer: "Obuntu".into(),
                        model: client_name,
                        unique_id: uid,
                        driver_version: 0x0001_020f,
                        offline: 0,
                        protocol: PROTOCOL_1_0 as i32,
                        is_kernel: false,
                    },
                );
                r.by_handle.insert(h, key);
            });
        }
    }

    let entry = Arc::new(Mutex::new(PortEntry {
        handle: h,
        client_handle: client,
        local_port,
        name: pname,
        is_output,
        is_virtual_endpoint: export_endpoint.is_some(),
        endpoint_handle: ep_handle,
        cb,
        connections: Vec::new(),
    }));
    with_reg(|r| {
        r.ports.insert(h, entry);
    });
    unsafe { *out = h };
    NO_ERR
}

pub unsafe extern "C" fn MIDIInputPortCreate(c: u32, name: CFTypeRef, proc_fn: u64, refcon: u64, out: *mut u32) -> OSStatus {
    create_port_inner(c, name, false, None, Some(ReadCb::Proc { func: proc_fn, refcon }), out)
}
pub unsafe extern "C" fn MIDIInputPortCreateWithBlock(c: u32, name: CFTypeRef, out: *mut u32, block: u64) -> OSStatus {
    let b = if block != 0 { crate::frameworks::blocks::copy(block as *const u8) as u64 } else { 0 };
    create_port_inner(c, name, false, None, Some(ReadCb::Block1 { block: b }), out)
}
pub unsafe extern "C" fn MIDIInputPortCreateWithProtocol(c: u32, name: CFTypeRef, proto: u32, out: *mut u32, block: u64) -> OSStatus {
    let b = if block != 0 { crate::frameworks::blocks::copy(block as *const u8) as u64 } else { 0 };
    create_port_inner(c, name, false, None, Some(ReadCb::BlockUmp { protocol: proto, block: b }), out)
}
pub unsafe extern "C" fn MIDIOutputPortCreate(c: u32, name: CFTypeRef, out: *mut u32) -> OSStatus {
    create_port_inner(c, name, true, None, None, out)
}
pub unsafe extern "C" fn MIDISourceCreate(c: u32, name: CFTypeRef, out: *mut u32) -> OSStatus {
    create_port_inner(c, name, true, Some(true), None, out)
}
pub unsafe extern "C" fn MIDISourceCreateWithProtocol(c: u32, name: CFTypeRef, proto: u32, out: *mut u32) -> OSStatus {
    let r = create_port_inner(c, name, true, Some(true), None, out);
    if r == NO_ERR && !out.is_null() {
        let h = *out;
        with_reg(|reg| {
            if let Some(k) = reg.by_handle.get(&h).copied() {
                if let Some(ep) = reg.endpoints.get_mut(&k) {
                    ep.protocol = proto as i32;
                }
            }
        });
    }
    r
}
pub unsafe extern "C" fn MIDIDestinationCreate(c: u32, name: CFTypeRef, proc_fn: u64, refcon: u64, out: *mut u32) -> OSStatus {
    create_port_inner(c, name, false, Some(false), Some(ReadCb::Proc { func: proc_fn, refcon }), out)
}
pub unsafe extern "C" fn MIDIDestinationCreateWithBlock(c: u32, name: CFTypeRef, out: *mut u32, block: u64) -> OSStatus {
    let b = if block != 0 { crate::frameworks::blocks::copy(block as *const u8) as u64 } else { 0 };
    create_port_inner(c, name, false, Some(false), Some(ReadCb::Block1 { block: b }), out)
}
pub unsafe extern "C" fn MIDIDestinationCreateWithProtocol(c: u32, name: CFTypeRef, proto: u32, out: *mut u32, block: u64) -> OSStatus {
    let b = if block != 0 { crate::frameworks::blocks::copy(block as *const u8) as u64 } else { 0 };
    create_port_inner(c, name, false, Some(false), Some(ReadCb::BlockUmp { protocol: proto, block: b }), out)
}

pub unsafe extern "C" fn MIDIPortConnectSource(port: u32, src: u32, conn_refcon: u64) -> OSStatus {
    let (p_arc, ep) = with_reg(|r| {
        let p = r.ports.get(&port).cloned();
        let e = r.by_handle.get(&src).and_then(|k| r.endpoints.get(k)).cloned();
        (p, e)
    });
    let Some(p_arc) = p_arc else { return ERR_INVALID_PORT };
    let Some(ep) = ep else { return ERR_UNKNOWN_ENDPOINT };
    if !ep.is_source {
        return ERR_WRONG_ENDPOINT_TYPE;
    }
    let (client_h, local_port) = {
        let g = lock(&p_arc);
        if g.is_output {
            return ERR_INVALID_PORT;
        }
        (g.client_handle, g.local_port)
    };
    let seq = with_reg(|r| r.clients.get(&client_h).map(|c| lock(c).seq).unwrap_or(0)) as *mut c_void;
    if !seq.is_null() && local_port >= 0 {
        if let Some(a) = alsa() {
            let rc = (a.snd_seq_connect_from)(seq, local_port, ep.addr.client as c_int, ep.addr.port as c_int);
            if rc < 0 {
                return ERR_NO_CONNECTION;
            }
        }
    }
    let mut pg = lock(&p_arc);
    pg.connections.retain(|(s, _, _)| *s != src);
    pg.connections.push((src, ep.addr, conn_refcon));
    NO_ERR
}

pub unsafe extern "C" fn MIDIPortDisconnectSource(port: u32, src: u32) -> OSStatus {
    let Some(p_arc) = with_reg(|r| r.ports.get(&port).cloned()) else { return ERR_INVALID_PORT };
    let (client_h, local_port, addr) = {
        let mut pg = lock(&p_arc);
        let found = pg.connections.iter().find(|(s, _, _)| *s == src).map(|(_, a, _)| *a);
        pg.connections.retain(|(s, _, _)| *s != src);
        (pg.client_handle, pg.local_port, found)
    };
    let Some(addr) = addr else { return ERR_NO_CONNECTION };
    let seq = with_reg(|r| r.clients.get(&client_h).map(|c| lock(c).seq).unwrap_or(0)) as *mut c_void;
    if !seq.is_null() && local_port >= 0 {
        if let Some(a) = alsa() {
            (a.snd_seq_disconnect_from)(seq, local_port, addr.client as c_int, addr.port as c_int);
        }
    }
    NO_ERR
}

pub unsafe extern "C" fn MIDIPortDispose(port: u32) -> OSStatus {
    let Some(p_arc) = with_reg(|r| r.ports.remove(&port)) else { return ERR_INVALID_PORT };
    let (client_h, local_port, is_virt) = {
        let g = lock(&p_arc);
        (g.client_handle, g.local_port, g.is_virtual_endpoint)
    };
    let (seq, cid) = with_reg(|r| {
        if is_virt {
            if let Some(k) = r.by_handle.remove(&port) {
                r.endpoints.remove(&k);
            }
        }
        r.clients.get(&client_h).map(|c| { let g = lock(c); (g.seq, g.alsa_client) }).unwrap_or((0, -1))
    });
    if seq != 0 && local_port >= 0 {
        if let Some(a) = alsa() {
            with_reg(|r| r.internal_ports.retain(|x| *x != (cid as u8, local_port as u8)));
            (a.snd_seq_delete_simple_port)(seq as *mut c_void, local_port);
        }
    }
    NO_ERR
}

pub unsafe extern "C" fn MIDIEndpointDispose(ep: u32) -> OSStatus {
    MIDIPortDispose(ep)
}

pub unsafe extern "C" fn MIDIFlushOutput(_ep: u32) -> OSStatus {
    NO_ERR
}

pub unsafe extern "C" fn MIDIRestart() -> OSStatus {
    refresh_endpoints();
    NO_ERR
}

pub unsafe extern "C" fn MIDISend(port: u32, dest: u32, list: *const u8) -> OSStatus {
    if list.is_null() {
        return PARAM_ERR;
    }
    let (p_arc, ep) = with_reg(|r| {
        let p = r.ports.get(&port).cloned();
        let e = r.by_handle.get(&dest).and_then(|k| r.endpoints.get(k)).cloned();
        (p, e)
    });
    let Some(p_arc) = p_arc else { return ERR_INVALID_PORT };
    let Some(ep) = ep else { return ERR_UNKNOWN_ENDPOINT };
    if ep.is_source {
        return ERR_WRONG_ENDPOINT_TYPE;
    }
    let (client_h, local_port) = {
        let g = lock(&p_arc);
        if !g.is_output {
            return ERR_INVALID_PORT;
        }
        (g.client_handle, g.local_port)
    };
    let (seq, cid) = with_reg(|r| r.clients.get(&client_h).map(|c| { let g = lock(c); (g.seq, g.alsa_client) }).unwrap_or((0, -1)));
    if seq == 0 || local_port < 0 {
        return NO_ERR;
    }
    let packets = parse_packet_list(list);
    send_midi_bytes_alsa(seq as *mut c_void, SeqAddr { client: cid as u8, port: local_port as u8 }, ep.addr, &packets)
}

pub unsafe extern "C" fn MIDISendEventList(port: u32, dest: u32, list: *const u8) -> OSStatus {
    if list.is_null() {
        return PARAM_ERR;
    }
    let (p_arc, ep) = with_reg(|r| {
        let p = r.ports.get(&port).cloned();
        let e = r.by_handle.get(&dest).and_then(|k| r.endpoints.get(k)).cloned();
        (p, e)
    });
    let Some(p_arc) = p_arc else { return ERR_INVALID_PORT };
    let Some(ep) = ep else { return ERR_UNKNOWN_ENDPOINT };
    if ep.is_source {
        return ERR_WRONG_ENDPOINT_TYPE;
    }
    let (client_h, local_port) = {
        let g = lock(&p_arc);
        if !g.is_output {
            return ERR_INVALID_PORT;
        }
        (g.client_handle, g.local_port)
    };
    let (seq, cid) = with_reg(|r| r.clients.get(&client_h).map(|c| { let g = lock(c); (g.seq, g.alsa_client) }).unwrap_or((0, -1)));
    if seq == 0 || local_port < 0 {
        return NO_ERR;
    }
    let words = parse_event_list(list);
    let bytes = ump_to_midi1(&words);
    if bytes.is_empty() {
        return NO_ERR;
    }
    send_midi_bytes_alsa(seq as *mut c_void, SeqAddr { client: cid as u8, port: local_port as u8 }, ep.addr, &[bytes])
}

pub unsafe extern "C" fn MIDIReceived(src: u32, list: *const u8) -> OSStatus {
    if list.is_null() {
        return PARAM_ERR;
    }
    let Some(p_arc) = with_reg(|r| r.ports.get(&src).cloned()) else { return ERR_UNKNOWN_ENDPOINT };
    let (client_h, local_port, is_virt) = {
        let g = lock(&p_arc);
        (g.client_handle, g.local_port, g.is_virtual_endpoint && g.is_output)
    };
    if !is_virt {
        return ERR_WRONG_ENDPOINT_TYPE;
    }
    let (seq, cid) = with_reg(|r| r.clients.get(&client_h).map(|c| { let g = lock(c); (g.seq, g.alsa_client) }).unwrap_or((0, -1)));
    if seq == 0 || local_port < 0 {
        return NO_ERR;
    }
    let packets = parse_packet_list(list);
    send_midi_bytes_alsa(
        seq as *mut c_void,
        SeqAddr { client: cid as u8, port: local_port as u8 },
        SeqAddr { client: SND_SEQ_ADDRESS_SUBSCRIBERS, port: 0 },
        &packets,
    )
}

pub unsafe extern "C" fn MIDIReceivedEventList(src: u32, list: *const u8) -> OSStatus {
    if list.is_null() {
        return PARAM_ERR;
    }
    let Some(p_arc) = with_reg(|r| r.ports.get(&src).cloned()) else { return ERR_UNKNOWN_ENDPOINT };
    let (client_h, local_port, is_virt) = {
        let g = lock(&p_arc);
        (g.client_handle, g.local_port, g.is_virtual_endpoint && g.is_output)
    };
    if !is_virt {
        return ERR_WRONG_ENDPOINT_TYPE;
    }
    let (seq, cid) = with_reg(|r| r.clients.get(&client_h).map(|c| { let g = lock(c); (g.seq, g.alsa_client) }).unwrap_or((0, -1)));
    if seq == 0 || local_port < 0 {
        return NO_ERR;
    }
    let words = parse_event_list(list);
    let bytes = ump_to_midi1(&words);
    if bytes.is_empty() {
        return NO_ERR;
    }
    send_midi_bytes_alsa(
        seq as *mut c_void,
        SeqAddr { client: cid as u8, port: local_port as u8 },
        SeqAddr { client: SND_SEQ_ADDRESS_SUBSCRIBERS, port: 0 },
        &[bytes],
    )
}

// ------------------------------------------------------------------ Properties

pub unsafe extern "C" fn MIDIObjectGetIntegerProperty(obj: u32, key: CFTypeRef, out: *mut i32) -> OSStatus {
    if key.is_null() || out.is_null() {
        return PARAM_ERR;
    }
    let Some(k) = cf::string::to_string(key) else { return ERR_UNKNOWN_PROPERTY };
    with_reg(|r| {
        if let Some(&v) = r.custom_int_props.get(&(obj, k.clone())) {
            *out = v;
            return NO_ERR;
        }
        if let Some(ep) = r.by_handle.get(&obj).and_then(|ek| r.endpoints.get(ek)) {
            let v = match k.as_str() {
                "uniqueID" => ep.unique_id,
                "driver version" => ep.driver_version,
                "offline" => ep.offline,
                "private" => 0,
                "protocolID" => ep.protocol,
                "embedded" => i32::from(ep.is_kernel),
                "broadcast" => 1,
                "maxSysExSpeed" => 3125,
                "advanceScheduleTimeMuSec" => 0,
                "receiveChannels" | "transmitChannels" => 0xFFFF,
                "receivesNotes" | "transmitsNotes" | "receivesProgramChanges" | "transmitsProgramChanges" => 1,
                _ => return ERR_UNKNOWN_PROPERTY,
            };
            *out = v;
            return NO_ERR;
        }
        if let Some(dev) = r.devices.iter().find(|d| d.handle == obj || d.entity_handle == obj) {
            let v = match k.as_str() {
                "uniqueID" => if dev.handle == obj { dev.unique_id } else { dev.unique_id | 1 },
                "driver version" => 0x0001_020f,
                "offline" => 0,
                _ => return ERR_UNKNOWN_PROPERTY,
            };
            *out = v;
            return NO_ERR;
        }
        if let Some(c) = r.clients.get(&obj) {
            if k == "uniqueID" {
                *out = lock(c).handle as i32;
                return NO_ERR;
            }
        }
        if let Some(p) = r.ports.get(&obj) {
            if k == "uniqueID" {
                *out = lock(p).handle as i32;
                return NO_ERR;
            }
        }
        ERR_UNKNOWN_PROPERTY
    })
}

pub unsafe extern "C" fn MIDIObjectSetIntegerProperty(obj: u32, key: CFTypeRef, val: i32) -> OSStatus {
    let Some(k) = cf::string::to_string(key) else { return PARAM_ERR };
    with_reg(|r| {
        if k == "uniqueID" {
            if let Some(ek) = r.by_handle.get(&obj).copied() {
                if let Some(ep) = r.endpoints.get_mut(&ek) {
                    ep.unique_id = val;
                }
            }
        }
        r.custom_int_props.insert((obj, k), val);
    });
    NO_ERR
}

pub unsafe extern "C" fn MIDIObjectGetStringProperty(obj: u32, key: CFTypeRef, out: *mut CFTypeRef) -> OSStatus {
    if key.is_null() || out.is_null() {
        return PARAM_ERR;
    }
    let Some(k) = cf::string::to_string(key) else { return ERR_UNKNOWN_PROPERTY };
    with_reg(|r| {
        if let Some(v) = r.custom_str_props.get(&(obj, k.clone())) {
            *out = cf::string::from_str(v);
            return NO_ERR;
        }
        if let Some(ep) = r.by_handle.get(&obj).and_then(|ek| r.endpoints.get(ek)) {
            let s = match k.as_str() {
                "name" => &ep.name,
                "displayName" => &ep.display_name,
                "manufacturer" => &ep.manufacturer,
                "model" => &ep.model,
                "driver" => "ALSA Sequencer",
                _ => return ERR_UNKNOWN_PROPERTY,
            };
            *out = cf::string::from_str(s);
            return NO_ERR;
        }
        if let Some(dev) = r.devices.iter().find(|d| d.handle == obj || d.entity_handle == obj) {
            let s = match k.as_str() {
                "name" | "displayName" | "model" => &dev.name,
                "manufacturer" => &dev.manufacturer,
                "driver" => "ALSA Sequencer",
                _ => return ERR_UNKNOWN_PROPERTY,
            };
            *out = cf::string::from_str(s);
            return NO_ERR;
        }
        if let Some(c) = r.clients.get(&obj) {
            if k == "name" || k == "displayName" {
                *out = cf::string::from_str(&lock(c).name);
                return NO_ERR;
            }
        }
        if let Some(p) = r.ports.get(&obj) {
            if k == "name" || k == "displayName" {
                *out = cf::string::from_str(&lock(p).name);
                return NO_ERR;
            }
        }
        ERR_UNKNOWN_PROPERTY
    })
}

pub unsafe extern "C" fn MIDIObjectSetStringProperty(obj: u32, key: CFTypeRef, val: CFTypeRef) -> OSStatus {
    let (Some(k), Some(v)) = (cf::string::to_string(key), cf::string::to_string(val)) else { return PARAM_ERR };
    with_reg(|r| {
        r.custom_str_props.insert((obj, k), v);
    });
    NO_ERR
}

pub unsafe extern "C" fn MIDIObjectGetProperties(obj: u32, out: *mut CFTypeRef, _deep: u8) -> OSStatus {
    if out.is_null() {
        return PARAM_ERR;
    }
    refresh_endpoints();
    with_reg(|r| {
        let Some(ep) = r.by_handle.get(&obj).and_then(|ek| r.endpoints.get(ek)) else { return ERR_UNKNOWN_ENDPOINT };
        let d = bridge::dict_new(true);
        let put_s = |k: &str, v: &str| {
            let (kk, vv) = (cf::string::from_str(k), cf::string::from_str(v));
            bridge::dict_set(d, kk, vv);
            cf::release(kk);
            cf::release(vv);
        };
        let put_i = |k: &str, v: i32| {
            let (kk, vv) = (cf::string::from_str(k), bridge::num_i64(v as i64));
            bridge::dict_set(d, kk, vv);
            cf::release(kk);
            cf::release(vv);
        };
        put_s("name", &ep.name);
        put_s("displayName", &ep.display_name);
        put_s("manufacturer", &ep.manufacturer);
        put_s("model", &ep.model);
        put_i("uniqueID", ep.unique_id);
        put_i("driver version", ep.driver_version);
        put_i("offline", ep.offline);
        *out = d;
        NO_ERR
    })
}

pub unsafe extern "C" fn MIDIObjectFindByUniqueID(uid: i32, out_obj: *mut u32, out_type: *mut i32) -> OSStatus {
    refresh_endpoints();
    with_reg(|r| {
        if let Some(ep) = r.endpoints.values().find(|e| e.unique_id == uid) {
            if !out_obj.is_null() {
                *out_obj = ep.handle;
            }
            if !out_type.is_null() {
                *out_type = if ep.is_source { 2 } else { 3 }; // kMIDIObjectType_Source / Destination
            }
            return NO_ERR;
        }
        if let Some(d) = r.devices.iter().find(|d| d.unique_id == uid) {
            if !out_obj.is_null() {
                *out_obj = d.handle;
            }
            if !out_type.is_null() {
                *out_type = 0; // kMIDIObjectType_Device
            }
            return NO_ERR;
        }
        ERR_UNKNOWN_ENDPOINT
    })
}

// ------------------------------------------------------------------ MIDIPacketList & MIDIEventList

/// MIDIPacketList: u32 numPackets, then packed packets {u64 timeStamp; u16 length; u8 data[]}.
pub unsafe extern "C" fn MIDIPacketListInit(list: *mut u8) -> *mut u8 {
    if list.is_null() {
        return list;
    }
    (list as *mut u32).write_unaligned(0);
    list.add(4)
}
pub unsafe extern "C" fn MIDIPacketListAdd(list: *mut u8, size: u64, cur: *mut u8, time: u64, n: u64, data: *const u8) -> *mut u8 {
    if list.is_null() || cur.is_null() {
        return std::ptr::null_mut();
    }
    let used = cur as usize - list as usize;
    if used + 10 + n as usize > size as usize || n > 0xffff {
        return std::ptr::null_mut();
    }
    (cur as *mut u64).write_unaligned(time);
    (cur.add(8) as *mut u16).write_unaligned(n as u16);
    if !data.is_null() && n > 0 {
        std::ptr::copy_nonoverlapping(data, cur.add(10), n as usize);
    }
    let cnt = (list as *mut u32).read_unaligned();
    (list as *mut u32).write_unaligned(cnt + 1);
    cur.add(10 + n as usize)
}
/// MIDIEventList: u32 protocol, u32 numPackets, packets {u64 timeStamp; u32 wordCount; u32 words[]}.
pub unsafe extern "C" fn MIDIEventListInit(list: *mut u8, protocol: u32) -> *mut u8 {
    if list.is_null() {
        return list;
    }
    (list as *mut u32).write_unaligned(protocol);
    (list.add(4) as *mut u32).write_unaligned(0);
    list.add(8)
}
pub unsafe extern "C" fn MIDIEventListAdd(list: *mut u8, size: u64, cur: *mut u8, time: u64, words: u64, data: *const u32) -> *mut u8 {
    if list.is_null() || cur.is_null() {
        return std::ptr::null_mut();
    }
    let used = cur as usize - list as usize;
    if used + 12 + words as usize * 4 > size as usize || words > 64 {
        return std::ptr::null_mut();
    }
    (cur as *mut u64).write_unaligned(time);
    (cur.add(8) as *mut u32).write_unaligned(words as u32);
    if !data.is_null() && words > 0 {
        std::ptr::copy_nonoverlapping(data as *const u8, cur.add(12), words as usize * 4);
    }
    let cnt = (list.add(4) as *mut u32).read_unaligned();
    (list.add(4) as *mut u32).write_unaligned(cnt + 1);
    cur.add(12 + words as usize * 4)
}

pub fn constant(n: &str) -> Option<u64> {
    let text = match n {
        "kMIDIPropertyName" => "name",
        "kMIDIPropertyManufacturer" => "manufacturer",
        "kMIDIPropertyModel" => "model",
        "kMIDIPropertyUniqueID" => "uniqueID",
        "kMIDIPropertyDeviceID" => "deviceID",
        "kMIDIPropertyReceiveChannels" => "receiveChannels",
        "kMIDIPropertyTransmitChannels" => "transmitChannels",
        "kMIDIPropertyMaxSysExSpeed" => "maxSysExSpeed",
        "kMIDIPropertyAdvanceScheduleTimeMuSec" => "advanceScheduleTimeMuSec",
        "kMIDIPropertyIsEmbeddedEntity" => "embedded",
        "kMIDIPropertyIsBroadcast" => "broadcast",
        "kMIDIPropertySingleRealtimeEntity" => "singleRealtime",
        "kMIDIPropertyConnectionUniqueID" => "connUniqueID",
        "kMIDIPropertyOffline" => "offline",
        "kMIDIPropertyPrivate" => "private",
        "kMIDIPropertyDriverOwner" => "driver",
        "kMIDIPropertyNameConfiguration" => "nameConfiguration",
        "kMIDIPropertyDisplayName" => "displayName",
        "kMIDIPropertyDriverVersion" => "driver version",
        "kMIDIPropertySupportsGeneralMIDI" => "General MIDI",
        "kMIDIPropertySupportsMMC" => "MMC",
        "kMIDIPropertyCanRoute" => "can route",
        "kMIDIPropertyReceivesClock" => "receivesClock",
        "kMIDIPropertyReceivesMTC" => "receivesMTC",
        "kMIDIPropertyReceivesNotes" => "receivesNotes",
        "kMIDIPropertyReceivesProgramChanges" => "receivesProgramChanges",
        "kMIDIPropertyReceivesBankSelectMSB" => "receivesBankSelectMSB",
        "kMIDIPropertyReceivesBankSelectLSB" => "receivesBankSelectLSB",
        "kMIDIPropertyTransmitsClock" => "transmitsClock",
        "kMIDIPropertyTransmitsMTC" => "transmitsMTC",
        "kMIDIPropertyTransmitsNotes" => "transmitsNotes",
        "kMIDIPropertyTransmitsProgramChanges" => "transmitsProgramChanges",
        "kMIDIPropertyTransmitsBankSelectMSB" => "transmitsBankSelectMSB",
        "kMIDIPropertyTransmitsBankSelectLSB" => "transmitsBankSelectLSB",
        "kMIDIPropertyProtocolID" => "protocolID",
        _ => return None,
    };
    Some(consts::str_cell(n, text))
}

pub fn lookup(n: &str) -> Option<u64> {
    let fp = |f: *const ()| f as u64;
    if let Some(c) = constant(n) {
        return Some(c);
    }
    Some(match n {
        "MIDIClientCreate" => fp(MIDIClientCreate as *const ()),
        "MIDIClientCreateWithBlock" => fp(MIDIClientCreateWithBlock as *const ()),
        "MIDIClientDispose" => fp(MIDIClientDispose as *const ()),
        "MIDIGetNumberOfSources" => fp(MIDIGetNumberOfSources as *const ()),
        "MIDIGetSource" => fp(MIDIGetSource as *const ()),
        "MIDIGetNumberOfDestinations" => fp(MIDIGetNumberOfDestinations as *const ()),
        "MIDIGetDestination" => fp(MIDIGetDestination as *const ()),
        "MIDIGetNumberOfDevices" => fp(MIDIGetNumberOfDevices as *const ()),
        "MIDIGetDevice" => fp(MIDIGetDevice as *const ()),
        "MIDIDeviceGetNumberOfEntities" => fp(MIDIDeviceGetNumberOfEntities as *const ()),
        "MIDIDeviceGetEntity" => fp(MIDIDeviceGetEntity as *const ()),
        "MIDIEntityGetNumberOfSources" => fp(MIDIEntityGetNumberOfSources as *const ()),
        "MIDIEntityGetSource" => fp(MIDIEntityGetSource as *const ()),
        "MIDIEntityGetNumberOfDestinations" => fp(MIDIEntityGetNumberOfDestinations as *const ()),
        "MIDIEntityGetDestination" => fp(MIDIEntityGetDestination as *const ()),
        "MIDIInputPortCreate" => fp(MIDIInputPortCreate as *const ()),
        "MIDIInputPortCreateWithBlock" => fp(MIDIInputPortCreateWithBlock as *const ()),
        "MIDIInputPortCreateWithProtocol" => fp(MIDIInputPortCreateWithProtocol as *const ()),
        "MIDIOutputPortCreate" => fp(MIDIOutputPortCreate as *const ()),
        "MIDISourceCreate" => fp(MIDISourceCreate as *const ()),
        "MIDISourceCreateWithProtocol" => fp(MIDISourceCreateWithProtocol as *const ()),
        "MIDIDestinationCreate" => fp(MIDIDestinationCreate as *const ()),
        "MIDIDestinationCreateWithBlock" => fp(MIDIDestinationCreateWithBlock as *const ()),
        "MIDIDestinationCreateWithProtocol" => fp(MIDIDestinationCreateWithProtocol as *const ()),
        "MIDIEndpointDispose" => fp(MIDIEndpointDispose as *const ()),
        "MIDIPortConnectSource" => fp(MIDIPortConnectSource as *const ()),
        "MIDIPortDisconnectSource" => fp(MIDIPortDisconnectSource as *const ()),
        "MIDIPortDispose" => fp(MIDIPortDispose as *const ()),
        "MIDISend" => fp(MIDISend as *const ()),
        "MIDISendEventList" => fp(MIDISendEventList as *const ()),
        "MIDIReceived" => fp(MIDIReceived as *const ()),
        "MIDIReceivedEventList" => fp(MIDIReceivedEventList as *const ()),
        "MIDIFlushOutput" => fp(MIDIFlushOutput as *const ()),
        "MIDIRestart" => fp(MIDIRestart as *const ()),
        "MIDIObjectGetIntegerProperty" => fp(MIDIObjectGetIntegerProperty as *const ()),
        "MIDIObjectSetIntegerProperty" => fp(MIDIObjectSetIntegerProperty as *const ()),
        "MIDIObjectGetStringProperty" => fp(MIDIObjectGetStringProperty as *const ()),
        "MIDIObjectSetStringProperty" => fp(MIDIObjectSetStringProperty as *const ()),
        "MIDIObjectGetProperties" => fp(MIDIObjectGetProperties as *const ()),
        "MIDIObjectFindByUniqueID" => fp(MIDIObjectFindByUniqueID as *const ()),
        "MIDIPacketListInit" => fp(MIDIPacketListInit as *const ()),
        "MIDIPacketListAdd" => fp(MIDIPacketListAdd as *const ()),
        "MIDIEventListInit" => fp(MIDIEventListInit as *const ()),
        "MIDIEventListAdd" => fp(MIDIEventListAdd as *const ()),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packet_list_and_ump_conversions_round_trip() {
        let mut buf = [0u8; 256];
        unsafe {
            let p = MIDIPacketListInit(buf.as_mut_ptr());
            let data = [0x90u8, 60, 100];
            let p2 = MIDIPacketListAdd(buf.as_mut_ptr(), 256, p, 5, 3, data.as_ptr());
            assert!(!p2.is_null());
            assert_eq!((buf.as_ptr() as *const u32).read_unaligned(), 1);
            assert_eq!(parse_packet_list(buf.as_ptr()), vec![vec![0x90, 60, 100]]);
        }

        // MIDI 1.0 -> UMP 2.0 -> MIDI 1.0 (Note On, CC, Pitch Bend, multi-chunk SysEx)
        let msg = vec![
            0x92, 64, 100, // Note On ch 2
            0xB2, 7, 127,  // CC 7 = 127
            0xE2, 0x00, 0x40, // Pitch bend centre (0x2000)
            0xF0, 0x7E, 0x7F, 0x09, 0x01, 0x02, 0x03, 0x04, 0xF7, // 7-byte SysEx -> 2 UMP SysEx7 packets
        ];
        let ump2 = midi1_to_ump(&msg, PROTOCOL_2_0);
        assert!(ump2.len() >= 10);
        let back = ump_to_midi1(&ump2);
        assert_eq!(back, msg);
    }

    static RECV_PKTS: Mutex<Vec<(u64, Vec<u8>)>> = Mutex::new(Vec::new());
    static DEST_PKTS: Mutex<Vec<Vec<u8>>> = Mutex::new(Vec::new());

    extern "C" fn on_in_read(list: *const u8, read_ref: u64, conn_ref: u64) {
        let pkts = unsafe { parse_packet_list(list) };
        for p in pkts {
            lock(&RECV_PKTS).push((read_ref ^ conn_ref, p));
        }
    }
    extern "C" fn on_dest_read(list: *const u8, _read_ref: u64, _conn_ref: u64) {
        let pkts = unsafe { parse_packet_list(list) };
        for p in pkts {
            lock(&DEST_PKTS).push(p);
        }
    }

    #[test]
    fn alsa_sequencer_delivers_real_midi_packets_and_ump_events() {
        for sym in [
            "MIDIClientCreate",
            "MIDIClientDispose",
            "MIDIGetNumberOfSources",
            "MIDIGetSource",
            "MIDIGetNumberOfDestinations",
            "MIDIGetDestination",
            "MIDIInputPortCreate",
            "MIDIInputPortCreateWithProtocol",
            "MIDIOutputPortCreate",
            "MIDIPortConnectSource",
            "MIDISend",
            "MIDISendEventList",
            "MIDIPacketListInit",
            "MIDIPacketListAdd",
            "MIDIEventListInit",
            "MIDIEventListAdd",
            "MIDIObjectGetIntegerProperty",
            "MIDIObjectGetStringProperty",
            "kMIDIPropertyUniqueID",
            "kMIDIPropertyDriverVersion",
            "kMIDIPropertyDisplayName",
            "kMIDIPropertyManufacturer",
        ] {
            assert!(lookup(sym).is_some(), "{sym} must resolve");
        }

        let Some(a) = alsa() else {
            eprintln!("SKIP midi: libasound.so.2 not installed");
            return;
        };
        let mut probe: *mut c_void = std::ptr::null_mut();
        if unsafe { (a.snd_seq_open)(&mut probe, c"default".as_ptr(), SND_SEQ_OPEN_DUPLEX, SND_SEQ_NONBLOCK) } < 0 || probe.is_null() {
            eprintln!("SKIP midi: /dev/snd/seq not accessible");
            return;
        }
        unsafe { (a.snd_seq_close)(probe) };

        unsafe {
            let cname_a = cf::string::from_str("ObuntuSynthA");
            let cname_b = cf::string::from_str("ObuntuControllerB");
            let sname = cf::string::from_str("Keyboard Out");
            let dname = cf::string::from_str("Synth In");
            let iname = cf::string::from_str("Listener");
            let oname = cf::string::from_str("Sender");

            let (mut ca, mut cb) = (0u32, 0u32);
            assert_eq!(MIDIClientCreate(cname_a, 0, 0, &mut ca), NO_ERR);
            assert_eq!(MIDIClientCreate(cname_b, 0, 0, &mut cb), NO_ERR);

            let (mut vsrc, mut vdst) = (0u32, 0u32);
            assert_eq!(MIDISourceCreate(ca, sname, &mut vsrc), NO_ERR);
            assert_eq!(MIDIDestinationCreate(ca, dname, on_dest_read as usize as u64, 0, &mut vdst), NO_ERR);

            // Both endpoints appear in CoreMIDI's ALSA-backed enumeration with real properties.
            assert!(MIDIGetNumberOfSources() >= 1);
            assert!(MIDIGetNumberOfDestinations() >= 1);
            let mut uid = 0i32;
            let k_uid = *(constant("kMIDIPropertyUniqueID").unwrap() as *const CFTypeRef);
            let k_ver = *(constant("kMIDIPropertyDriverVersion").unwrap() as *const CFTypeRef);
            let k_disp = *(constant("kMIDIPropertyDisplayName").unwrap() as *const CFTypeRef);
            let k_mfr = *(constant("kMIDIPropertyManufacturer").unwrap() as *const CFTypeRef);
            assert_eq!(MIDIObjectGetIntegerProperty(vsrc, k_uid, &mut uid), NO_ERR);
            assert_ne!(uid, 0);
            let mut ver = 0i32;
            assert_eq!(MIDIObjectGetIntegerProperty(vsrc, k_ver, &mut ver), NO_ERR);
            assert!(ver > 0);
            let mut disp: CFTypeRef = std::ptr::null();
            assert_eq!(MIDIObjectGetStringProperty(vsrc, k_disp, &mut disp), NO_ERR);
            assert!(cf::string::to_string(disp).unwrap_or_default().contains("Keyboard Out"));
            cf::release(disp);
            let mut mfr: CFTypeRef = std::ptr::null();
            assert_eq!(MIDIObjectGetStringProperty(vsrc, k_mfr, &mut mfr), NO_ERR);
            assert!(!cf::string::to_string(mfr).unwrap_or_default().is_empty());
            cf::release(mfr);

            // Connect Client B's input port to Client A's virtual source, and send via MIDIReceived.
            let mut in_port = 0u32;
            assert_eq!(MIDIInputPortCreate(cb, iname, on_in_read as usize as u64, 0xAA00, &mut in_port), NO_ERR);
            assert_eq!(MIDIPortConnectSource(in_port, vsrc, 0x0055), NO_ERR);
            lock(&RECV_PKTS).clear();

            let mut pbuf = [0u8; 128];
            let p = MIDIPacketListInit(pbuf.as_mut_ptr());
            let note = [0x90u8, 60, 112];
            MIDIPacketListAdd(pbuf.as_mut_ptr(), 128, p, 0, 3, note.as_ptr());
            assert_eq!(MIDIReceived(vsrc, pbuf.as_ptr()), NO_ERR);

            let t0 = std::time::Instant::now();
            while lock(&RECV_PKTS).is_empty() && t0.elapsed().as_millis() < 1500 {
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
            let got = lock(&RECV_PKTS).clone();
            assert_eq!(got, vec![(0xAA55, vec![0x90, 60, 112])]);

            // Send UMP MIDI 2.0 EventList from Client B's output port to Client A's virtual destination.
            let mut out_port = 0u32;
            assert_eq!(MIDIOutputPortCreate(cb, oname, &mut out_port), NO_ERR);
            lock(&DEST_PKTS).clear();
            let mut ebuf = [0u8; 128];
            let ep = MIDIEventListInit(ebuf.as_mut_ptr(), PROTOCOL_2_0);
            let ump = midi1_to_ump(&[0xB1, 10, 64], PROTOCOL_2_0);
            MIDIEventListAdd(ebuf.as_mut_ptr(), 128, ep, 0, ump.len() as u64, ump.as_ptr());
            assert_eq!(MIDISendEventList(out_port, vdst, ebuf.as_ptr()), NO_ERR);

            let t1 = std::time::Instant::now();
            while lock(&DEST_PKTS).is_empty() && t1.elapsed().as_millis() < 1500 {
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
            assert_eq!(*lock(&DEST_PKTS), vec![vec![0xB1, 10, 64]]);

            assert_eq!(MIDIPortDisconnectSource(in_port, vsrc), NO_ERR);
            assert_eq!(MIDIPortDispose(in_port), NO_ERR);
            assert_eq!(MIDIPortDispose(out_port), NO_ERR);
            assert_eq!(MIDIEndpointDispose(vsrc), NO_ERR);
            assert_eq!(MIDIEndpointDispose(vdst), NO_ERR);
            assert_eq!(MIDIClientDispose(cb), NO_ERR);
            assert_eq!(MIDIClientDispose(ca), NO_ERR);
            for s in [cname_a, cname_b, sname, dname, iname, oname] {
                cf::release(s);
            }
        }
    }
}
