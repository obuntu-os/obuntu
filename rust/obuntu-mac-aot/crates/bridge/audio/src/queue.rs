//! AudioQueue (output and input) on the audio backend.  Queue buffers are consumed by the stream
//! thread; "buffer finished" callbacks run on a worker thread (or a dispatch queue) like Apple's.

use super::backend::{self, OpenSpec, Stream, StreamIo};
use super::converter::Conv;
use super::convert::{self, Pcm};
use super::types::*;
use crate::cf::{self, CFTypeRef};
use crate::guest;
use obuntu_abi_darwin::runloop::{cf_runloop_bring, common_modes, mode_names};
use obuntu_abi_objc::blocks::host_block;
use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::thread::ThreadId;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

extern "C" {
    fn calloc(n: usize, s: usize) -> *mut c_void;
    fn free(p: *mut c_void);
}

// AudioQueueBuffer (56 bytes)
const B_CAP: usize = 0;
const B_DATA: usize = 8;
const B_SIZE: usize = 16;
const B_PD_CAP: usize = 32;
const B_PDS: usize = 40;
const B_PD_COUNT: usize = 48;

unsafe fn bget32(b: u64, off: usize) -> u32 {
    *((b as *const u8).add(off) as *const u32)
}
unsafe fn bset32(b: u64, off: usize, v: u32) {
    *((b as *mut u8).add(off) as *mut u32) = v;
}
unsafe fn bget64(b: u64, off: usize) -> u64 {
    *((b as *const u8).add(off) as *const u64)
}

#[derive(Clone, Copy, Default)]
struct Callback {
    func: u64,
    user: u64,
    block: u64,
    /// Dispatch queue for `block`.
    queue: u64,
    /// Run loop the C callback runs on (0 = one of the queue's own threads).
    run_loop: u64,
    /// The mode it is called in there, by a name that stays.
    mode: usize,
}

#[derive(Default)]
struct Enq {
    buf: u64,
    packets: Vec<(usize, usize)>,
    /// PCM bytes to skip at the start and drop at the end.
    trim: (usize, usize),
    /// Sample time the buffer should start at (silence is played until then).
    start: Option<f64>,
    /// Volume that takes effect when the buffer starts.
    volume: Option<f32>,
}

struct Aq {
    output: bool,
    fmt: Asbd,
    cb: Callback,
    buffers: Vec<u64>,
    queue: VecDeque<Enq>,
    cur: Option<(Enq, usize)>,
    done: VecDeque<(u64, u32, Vec<PacketDesc>)>,
    running: bool,
    draining: bool,
    finished: bool,
    stream: Option<Stream>,
    listeners: Vec<(u32, u64, u64)>,
    volume: f32,
    /// Gain reached so far while ramping towards `volume`.
    gain: f32,
    pan: f32,
    ramp_secs: f32,
    metering: bool,
    dispose_when_done: bool,
    device: u32,
    frames: u64,
    start_host: u64,
    conv: Option<Conv>,
    level: [f32; 2],
    timelines: Vec<(u64, f64, bool)>,
    dead: bool,
    /// Threads inside one of the app's callbacks.
    in_callback: Vec<ThreadId>,
}
unsafe impl Send for Aq {}

struct Shared {
    m: Mutex<Aq>,
    cv: Condvar,
}

/// Longest wait for a running callback when a queue is disposed.
const DISPOSE_WAIT: std::time::Duration = std::time::Duration::from_secs(1);

static QUEUES: Mutex<Option<HashMap<u64, Arc<Shared>>>> = Mutex::new(None);
static NEXT: AtomicU64 = AtomicU64::new(0x6100_0000);

fn get(h: u64) -> Option<Arc<Shared>> {
    lock(&QUEUES).as_ref().and_then(|m| m.get(&h).cloned())
}

const P_IS_RUNNING: u32 = fourcc(b"aqrn");
const P_CURRENT_DEVICE: u32 = fourcc(b"aqcd");
const P_FORMAT: u32 = fourcc(b"aqft");
const P_DEVICE_RATE: u32 = fourcc(b"aqsr");
const P_DEVICE_CHANNELS: u32 = fourcc(b"aqdc");
const P_MAX_PACKET: u32 = fourcc(b"xops");
const P_METERING: u32 = fourcc(b"aqme");
const P_LEVEL: u32 = fourcc(b"aqmv");
const P_LEVEL_DB: u32 = fourcc(b"aqmd");
const P_MAGIC_COOKIE: u32 = fourcc(b"aqmc");

fn fire_running(h: u64, s: &Shared) {
    let ls: Vec<(u64, u64)> = lock(&s.m).listeners.iter().filter(|(p, _, _)| *p == P_IS_RUNNING).map(|(_, f, u)| (*f, *u)).collect();
    for (f, u) in ls {
        guest::call(f, &[u, h, P_IS_RUNNING as u64]);
    }
}

fn worker(h: u64, s: Arc<Shared>) {
    crate::guest::attach_thread();
    loop {
        let mut job = None;
        let mut finish = false;
        {
            let mut g = lock(&s.m);
            loop {
                if g.dead {
                    return;
                }
                if let Some(d) = g.done.pop_front() {
                    job = Some(d);
                    break;
                }
                if g.finished {
                    g.finished = false;
                    finish = true;
                    break;
                }
                g = s.cv.wait_timeout(g, std::time::Duration::from_millis(50)).unwrap_or_else(|e| e.into_inner()).0;
            }
        }
        if finish {
            let st = {
                let mut g = lock(&s.m);
                g.running = false;
                g.draining = false;
                (g.stream.take(), g.dispose_when_done)
            };
            let (stream, dispose) = st;
            drop(stream);
            fire_running(h, &s);
            if dispose {
                unsafe { AudioQueueDispose(h, 1) };
                return;
            }
            continue;
        }
        if let Some((buf, n_packets, descs)) = job {
            let (output, cb) = {
                let g = lock(&s.m);
                (g.output, g.cb)
            };
            deliver(&s, h, output, cb, buf, n_packets, descs);
        }
    }
}

/// Hands a finished buffer back to the app where it asked for it: a dispatch queue, a run
/// loop, or this queue's own thread.
fn deliver(s: &Arc<Shared>, h: u64, output: bool, cb: Callback, buf: u64, n_packets: u32, descs: Vec<PacketDesc>) {
    let first = if cb.block != 0 { cb.block } else { cb.user };
    let s = s.clone();
    let run = move || {
        let me = std::thread::current().id();
        {
            let mut g = lock(&s.m);
            if g.dead {
                return;
            }
            g.in_callback.push(me);
        }
        let ts = AudioTimeStamp::now(0.0);
        let mut args = vec![first, h, buf];
        if !output {
            let descs = if descs.is_empty() { 0 } else { descs.as_ptr() as u64 };
            args.extend([&ts as *const AudioTimeStamp as u64, n_packets as u64, descs]);
        }
        let entry = if cb.block != 0 { guest::block_entry(cb.block) } else { cb.func };
        guest::call(entry, &args);
        let mut g = lock(&s.m);
        if let Some(i) = g.in_callback.iter().position(|t| *t == me) {
            g.in_callback.swap_remove(i);
        }
        let bufs = unused_buffers(&mut g);
        drop(g);
        s.cv.notify_all();
        bufs.into_iter().for_each(|b| unsafe { free_buffer(b) });
    };
    if cb.block != 0 && cb.queue != 0 {
        guest::run_on(cb.queue, run);
    } else if cb.block == 0 && cb.run_loop != 0 {
        let block = host_block(0, move |_| run());
        cf_runloop_bring(cb.run_loop as *mut c_void, cb.mode as *const c_void, block);
        guest::release_block(block as u64);
    } else {
        run();
    }
}

/// The buffers of a disposed queue, once no callback can be using them.
fn unused_buffers(g: &mut Aq) -> Vec<u64> {
    if g.dead && g.in_callback.is_empty() { std::mem::take(&mut g.buffers) } else { Vec::new() }
}
unsafe fn free_buffer(b: u64) {
    free(bget64(b, B_DATA) as *mut c_void);
    free(bget64(b, B_PDS) as *mut c_void);
    free(b as *mut c_void);
}

fn create(output: bool, fmt: *const Asbd, cb: Callback, out: *mut u64) -> OSStatus {
    if fmt.is_null() || out.is_null() {
        return AQ_INVALID_PARAMETER;
    }
    let fmt = unsafe { *fmt };
    if fmt.format_id == F_LPCM {
        // As on macOS, queue buffers hold one interleaved block of samples.
        if !Pcm::from_asbd(&fmt).is_some_and(|p| p.interleaved || p.channels == 1) {
            return AU_FORMAT_NOT_SUPPORTED;
        }
    } else if output {
        // compressed playback decodes through the converter
        let dst = Asbd::pcm_f32(fmt.rate.max(1.0), fmt.channels.max(1), true);
        if Conv::new(fmt, dst).is_err() {
            return AU_FORMAT_NOT_SUPPORTED;
        }
    } else {
        return AU_FORMAT_NOT_SUPPORTED;
    }
    let conv = if fmt.format_id != F_LPCM { Conv::new(fmt, Asbd::pcm_f32(fmt.rate.max(1.0), fmt.channels.max(1), true)).ok() } else { None };
    let aq = Aq {
        output,
        fmt,
        cb,
        buffers: Vec::new(),
        queue: VecDeque::new(),
        cur: None,
        done: VecDeque::new(),
        running: false,
        draining: false,
        finished: false,
        stream: None,
        listeners: Vec::new(),
        volume: 1.0,
        gain: 1.0,
        pan: 0.0,
        ramp_secs: 0.0,
        metering: false,
        dispose_when_done: false,
        device: 0,
        frames: 0,
        start_host: 0,
        conv,
        level: [0.0; 2],
        timelines: Vec::new(),
        dead: false,
        in_callback: Vec::new(),
    };
    let h = NEXT.fetch_add(0x10, Ordering::SeqCst);
    let sh = Arc::new(Shared { m: Mutex::new(aq), cv: Condvar::new() });
    lock(&QUEUES).get_or_insert_with(HashMap::new).insert(h, sh.clone());
    let w = sh.clone();
    std::thread::Builder::new().name("obuntu-audioqueue".into()).spawn(move || worker(h, w)).ok();
    unsafe { *out = h };
    NO_ERR
}

fn mode_name(m: u64) -> usize {
    if m == 0 { common_modes() as usize } else { mode_names(m as *const c_void)[0] as usize }
}
pub unsafe extern "C" fn AudioQueueNewOutput(fmt: *const Asbd, func: u64, user: u64, run_loop: u64, mode: u64, _flags: u32, out: *mut u64) -> OSStatus {
    create(true, fmt, Callback { func, user, run_loop, mode: mode_name(mode), ..Default::default() }, out)
}
pub unsafe extern "C" fn AudioQueueNewInput(fmt: *const Asbd, func: u64, user: u64, run_loop: u64, mode: u64, _flags: u32, out: *mut u64) -> OSStatus {
    create(false, fmt, Callback { func, user, run_loop, mode: mode_name(mode), ..Default::default() }, out)
}
pub unsafe extern "C" fn AudioQueueNewOutputWithDispatchQueue(out: *mut u64, fmt: *const Asbd, _flags: u32, queue: u64, block: *mut u8) -> OSStatus {
    let b = crate::guest::copy_block(block as u64);
    create(true, fmt, Callback { block: b, queue, ..Default::default() }, out)
}
pub unsafe extern "C" fn AudioQueueNewInputWithDispatchQueue(out: *mut u64, fmt: *const Asbd, _flags: u32, queue: u64, block: *mut u8) -> OSStatus {
    let b = crate::guest::copy_block(block as u64);
    create(false, fmt, Callback { block: b, queue, ..Default::default() }, out)
}

pub unsafe extern "C" fn AudioQueueAllocateBufferWithPacketDescriptions(h: u64, size: u32, n_descs: u32, out: *mut u64) -> OSStatus {
    let Some(s) = get(h) else { return AQ_INVALID_QUEUE };
    if out.is_null() {
        return AQ_INVALID_PARAMETER;
    }
    let b = calloc(1, 56) as *mut u8;
    let data = calloc(1, size.max(16) as usize);
    let descs = if n_descs > 0 { calloc(n_descs as usize, 16) } else { std::ptr::null_mut() };
    *(b.add(B_DATA) as *mut u64) = data as u64;
    bset32(b as u64, B_CAP, size);
    bset32(b as u64, B_PD_CAP, n_descs);
    *(b.add(B_PDS) as *mut u64) = descs as u64;
    lock(&s.m).buffers.push(b as u64);
    *out = b as u64;
    NO_ERR
}
pub unsafe extern "C" fn AudioQueueAllocateBuffer(h: u64, size: u32, out: *mut u64) -> OSStatus {
    AudioQueueAllocateBufferWithPacketDescriptions(h, size, 0, out)
}
pub unsafe extern "C" fn AudioQueueFreeBuffer(h: u64, buf: u64) -> OSStatus {
    let Some(s) = get(h) else { return AQ_INVALID_QUEUE };
    let mut g = lock(&s.m);
    let Some(pos) = g.buffers.iter().position(|b| *b == buf) else { return AQ_INVALID_BUFFER };
    g.buffers.remove(pos);
    g.queue.retain(|e| e.buf != buf);
    g.done.retain(|d| d.0 != buf);
    if g.cur.as_ref().is_some_and(|(e, _)| e.buf == buf) {
        g.cur = None;
    }
    drop(g);
    free_buffer(buf);
    NO_ERR
}

/// `AudioQueueParameterEvent`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ParamEvent {
    id: u32,
    value: f32,
}

const PARAM_VOLUME: u32 = 1;
const PARAM_VOLUME_RAMP: u32 = 4;
const PARAM_PAN: u32 = 13;

#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn AudioQueueEnqueueBufferWithParameters(h: u64, buf: u64, n_descs: u32, descs: *const PacketDesc, trim_start: u32, trim_end: u32, n_params: u32, params: *const ParamEvent, start: *const AudioTimeStamp, actual: *mut AudioTimeStamp) -> OSStatus {
    let Some(s) = get(h) else { return AQ_INVALID_QUEUE };
    let mut extra = Enq::default();
    let queued_until = {
        let g = lock(&s.m);
        let Some(pcm) = Pcm::from_asbd(&g.fmt).filter(|_| g.output) else {
            // Trimming and scheduling count PCM frames.
            return AQ_INVALID_PARAMETER;
        };
        let fb = pcm.frame_bytes().max(1);
        extra.trim = (trim_start as usize * fb, trim_end as usize * fb);
        let frames_in = |e: &Enq, pos: usize| (bget32(e.buf, B_SIZE) as usize).saturating_sub(pos + e.trim.1) / fb;
        let ahead: usize = g.queue.iter().map(|e| frames_in(e, e.trim.0)).chain(g.cur.iter().map(|(e, pos)| frames_in(e, *pos))).sum();
        g.frames as f64 + ahead as f64
    };
    if !params.is_null() {
        for p in std::slice::from_raw_parts(params, n_params as usize) {
            match p.id {
                PARAM_VOLUME => extra.volume = Some(p.value.clamp(0.0, 1.0)),
                _ => return AQ_INVALID_PARAMETER,
            }
        }
    }
    if !start.is_null() {
        let t = *start;
        if t.flags & TS_SAMPLE_TIME_VALID == 0 {
            return AQ_INVALID_PARAMETER;
        }
        extra.start = Some(t.sample_time);
    }
    let begins = extra.start.unwrap_or(0.0).max(queued_until);
    let r = enqueue(h, buf, n_descs, descs, extra);
    if r == NO_ERR && !actual.is_null() {
        *actual = AudioTimeStamp { sample_time: begins, flags: TS_SAMPLE_TIME_VALID, ..Default::default() };
    }
    r
}
pub unsafe extern "C" fn AudioQueueEnqueueBuffer(h: u64, buf: u64, n_descs: u32, descs: *const PacketDesc) -> OSStatus {
    enqueue(h, buf, n_descs, descs, Enq::default())
}

unsafe fn enqueue(h: u64, buf: u64, n_descs: u32, descs: *const PacketDesc, mut extra: Enq) -> OSStatus {
    let Some(s) = get(h) else { return AQ_INVALID_QUEUE };
    let mut g = lock(&s.m);
    if !g.buffers.contains(&buf) {
        return AQ_INVALID_BUFFER;
    }
    let mut packets = Vec::new();
    let mut d = descs;
    let mut n = n_descs;
    if d.is_null() && bget32(buf, B_PD_COUNT) > 0 {
        d = bget64(buf, B_PDS) as *const PacketDesc;
        n = bget32(buf, B_PD_COUNT);
    }
    if !d.is_null() {
        for i in 0..n as usize {
            let pd = *d.add(i);
            packets.push((pd.start_offset as usize, pd.data_byte_size as usize));
        }
    }
    if !g.output {
        bset32(buf, B_SIZE, 0);
    }
    extra.buf = buf;
    extra.packets = packets;
    g.queue.push_back(extra);
    NO_ERR
}

fn make_stream(h: u64, s: &Arc<Shared>) -> Result<Stream, OSStatus> {
    let (output, fmt, device) = {
        let g = lock(&s.m);
        (g.output, g.fmt, g.device)
    };
    let rate = fmt.rate.max(1.0) as u32;
    let channels = fmt.channels.max(1);
    let dev = if device != 0 { device } else if output { backend::default_output() } else { backend::default_input() };
    let spec = OpenSpec { device: dev, rate, channels, frames: 512, name: backend::app_name(), role: "Music", echo_cancel: false };
    let s2 = s.clone();
    let io = if output {
        StreamIo::Out(Box::new(move |out: &mut [f32], frames: u32| {
            crate::guest::attach_thread();
            fill_output(&s2, out, frames as usize, channels as usize);
        }))
    } else {
        StreamIo::In(Box::new(move |inp: &[f32], frames: u32| {
            crate::guest::attach_thread();
            take_input(&s2, inp, frames as usize, channels as usize);
        }))
    };
    let _ = h;
    backend::open_stream(&spec, io).map_err(|_| AQ_INVALID_DEVICE)
}

fn fill_output(s: &Arc<Shared>, out: &mut [f32], frames: usize, ch: usize) {
    let mut g = lock(&s.m);
    out.iter_mut().for_each(|v| *v = 0.0);
    let mut filled = 0usize;
    while filled < frames {
        if g.cur.is_none() {
            match g.queue.pop_front() {
                Some(e) => {
                    let played = g.frames as f64 + filled as f64;
                    if let Some(start) = e.start.filter(|s| *s > played) {
                        let wait = (start - played) as usize;
                        if wait >= frames - filled {
                            g.queue.push_front(e);
                            filled = frames;
                            break;
                        }
                        filled += wait;
                    }
                    if let Some(v) = e.volume {
                        g.volume = v;
                    }
                    let skip = e.trim.0;
                    g.cur = Some((e, skip));
                    // compressed: decode the whole buffer's packets now
                    if g.conv.is_some() {
                        let (buf, packets) = {
                            let (e, _) = g.cur.as_ref().unwrap();
                            (e.buf, e.packets.clone())
                        };
                        unsafe {
                            let size = bget32(buf, B_SIZE) as usize;
                            let data = bget64(buf, B_DATA) as *mut u8;
                            let ab = AudioBuffer { channels: 1, size: size as u32, data };
                            if let Some(c) = g.conv.as_mut() {
                                c.feed(&[ab], 0, &packets);
                            }
                        }
                    }
                }
                None => {
                    if g.draining && g.conv.as_ref().map(|c| c.available_frames()).unwrap_or(0) == 0 {
                        g.finished = true;
                        s.cv.notify_all();
                    }
                    break;
                }
            }
        }
        let (buf, pos, trim_end) = {
            let (e, p) = g.cur.as_ref().unwrap();
            (e.buf, *p, e.trim.1)
        };
        let want = frames - filled;
        let (got, finished_buf) = if g.conv.is_some() {
            let fb = 4 * ch;
            let mut tmp = vec![0f32; want * ch];
            let mut ab = [AudioBuffer { channels: ch as u32, size: (want * fb) as u32, data: tmp.as_mut_ptr() as *mut u8 }];
            let n = g.conv.as_mut().map(|c| c.emit(want, &mut ab)).unwrap_or(0);
            out[filled * ch..(filled + n) * ch].copy_from_slice(&tmp[..n * ch]);
            (n, n < want)
        } else {
            let fmt = g.fmt;
            let pcm = Pcm::from_asbd(&fmt).unwrap();
            let fb = pcm.frame_bytes();
            let size = (unsafe { bget32(buf, B_SIZE) } as usize).saturating_sub(trim_end);
            let avail = size.saturating_sub(pos) / fb.max(1);
            let n = avail.min(want);
            if n > 0 {
                let data = unsafe { (bget64(buf, B_DATA) as *mut u8).add(pos) };
                let ab = [AudioBuffer { channels: if pcm.interleaved { pcm.channels } else { 1 }, size: (n * fb) as u32, data }];
                let mut v = Vec::new();
                unsafe { convert::to_f32(&ab, &pcm, n, &mut v) };
                out[filled * ch..(filled + n) * ch].copy_from_slice(&v[..n * ch]);
            }
            if let Some((_, p)) = g.cur.as_mut() {
                *p += n * fb;
            }
            (n, n == avail)
        };
        filled += got;
        if finished_buf {
            if let Some((e, _)) = g.cur.take() {
                let np = e.packets.len() as u32;
                g.done.push_back((e.buf, np, Vec::new()));
                s.cv.notify_all();
            }
        }
        if got == 0 && !finished_buf {
            break;
        }
    }
    apply_gain(&mut g, out, ch);
    if g.metering {
        g.level = levels(out);
    }
    g.frames += filled as u64;
    let start = g.start_host == 0;
    if start {
        g.start_host = backend::host_time_ns();
    }
}

fn take_input(s: &Arc<Shared>, inp: &[f32], frames: usize, ch: usize) {
    let mut g = lock(&s.m);
    let fmt = g.fmt;
    let Some(pcm) = Pcm::from_asbd(&fmt) else { return };
    let fb = pcm.frame_bytes();
    let mut done_frames = 0;
    while done_frames < frames {
        let Some(front) = g.queue.front() else { break };
        let buf = front.buf;
        let cap = unsafe { bget32(buf, B_CAP) } as usize;
        let used = unsafe { bget32(buf, B_SIZE) } as usize;
        let room = (cap - used) / fb.max(1);
        let n = room.min(frames - done_frames);
        if n > 0 {
            let data = unsafe { (bget64(buf, B_DATA) as *mut u8).add(used) };
            let mut ab = [AudioBuffer { channels: if pcm.interleaved { pcm.channels } else { 1 }, size: (n * fb) as u32, data }];
            unsafe { convert::from_f32(&inp[done_frames * ch..(done_frames + n) * ch], &pcm, n, &mut ab) };
            unsafe { bset32(buf, B_SIZE, (used + n * fb) as u32) };
            done_frames += n;
        }
        let used = unsafe { bget32(buf, B_SIZE) } as usize;
        if cap - used < fb {
            if let Some(e) = g.queue.pop_front() {
                g.done.push_back((e.buf, ((used / fb.max(1)) as u32), Vec::new()));
                s.cv.notify_all();
            }
        }
    }
    g.frames += frames as u64;
    if g.metering {
        g.level = levels(inp);
    }
}

/// `[rms, peak]` of a block of samples.
fn levels(v: &[f32]) -> [f32; 2] {
    let peak = v.iter().fold(0f32, |m, s| m.max(s.abs()));
    let rms = (v.iter().map(|s| s * s).sum::<f32>() / v.len().max(1) as f32).sqrt();
    [rms, peak]
}

/// Applies the volume (ramping towards it when a ramp time is set) and stereo pan.
fn apply_gain(g: &mut Aq, out: &mut [f32], ch: usize) {
    let step = if g.ramp_secs > 0.0 { 1.0 / (g.ramp_secs * g.fmt.rate.max(1.0) as f32) } else { f32::INFINITY };
    if g.gain == g.volume && g.volume == 1.0 && g.pan == 0.0 {
        return;
    }
    let (left, right) = (1f32.min(1.0 - g.pan), 1f32.min(1.0 + g.pan));
    for frame in out.chunks_exact_mut(ch.max(1)) {
        let diff = g.volume - g.gain;
        g.gain = if diff.abs() <= step { g.volume } else { g.gain + step * diff.signum() };
        for (c, v) in frame.iter_mut().enumerate() {
            let side = match (ch, c) {
                (2, 0) => left,
                (2, _) => right,
                _ => 1.0,
            };
            *v *= g.gain * side;
        }
    }
}

pub unsafe extern "C" fn AudioQueueStart(h: u64, _start: *const AudioTimeStamp) -> OSStatus {
    let Some(s) = get(h) else { return AQ_INVALID_QUEUE };
    {
        let g = lock(&s.m);
        if g.running {
            return NO_ERR;
        }
    }
    let st = match make_stream(h, &s) {
        Ok(st) => st,
        Err(e) => return e,
    };
    st.start();
    {
        let mut g = lock(&s.m);
        g.stream = Some(st);
        g.running = true;
        g.draining = false;
    }
    fire_running(h, &s);
    NO_ERR
}
/// Decode/convert up to `n` frames of what is queued ahead of Start; reports how many are ready.
pub unsafe extern "C" fn AudioQueuePrime(h: u64, n: u32, prepared: *mut u32) -> OSStatus {
    let Some(s) = get(h) else { return AQ_INVALID_QUEUE };
    let g = lock(&s.m);
    if !g.output {
        return AQ_INVALID_PARAMETER;
    }
    let mut frames = 0u64;
    if let Some(pcm) = Pcm::from_asbd(&g.fmt) {
        let fb = pcm.frame_bytes().max(1) as u64;
        for e in g.queue.iter() {
            frames += bget32(e.buf, B_SIZE) as u64 / fb;
        }
    } else if let Some(c) = g.conv.as_ref() {
        frames = c.available_frames() as u64;
    }
    if !prepared.is_null() {
        *prepared = if n == 0 { frames.min(u32::MAX as u64) as u32 } else { frames.min(n as u64) as u32 };
    }
    NO_ERR
}
pub unsafe extern "C" fn AudioQueueStop(h: u64, immediate: u8) -> OSStatus {
    let Some(s) = get(h) else { return AQ_INVALID_QUEUE };
    let output = lock(&s.m).output;
    if immediate != 0 || !output {
        let st = {
            let mut g = lock(&s.m);
            if !g.running {
                return NO_ERR;
            }
            g.running = false;
            let st = g.stream.take();
            // hand every buffer back to the app
            if let Some((e, _)) = g.cur.take() {
                g.done.push_back((e.buf, 0, Vec::new()));
            }
            let rest: Vec<Enq> = g.queue.drain(..).collect();
            for e in rest {
                let used = if g.output { 0 } else { bget32(e.buf, B_SIZE) };
                let fb = Pcm::from_asbd(&g.fmt).map(|p| p.frame_bytes()).unwrap_or(1).max(1) as u32;
                let np = if g.output { 0 } else { used / fb };
                if g.output || used > 0 {
                    g.done.push_back((e.buf, np, Vec::new()));
                } else {
                    // empty input buffer: still returned
                    g.done.push_back((e.buf, 0, Vec::new()));
                }
            }
            st
        };
        drop(st);
        s.cv.notify_all();
        fire_running(h, &s);
    } else {
        let mut g = lock(&s.m);
        if !g.running {
            return NO_ERR;
        }
        // Returns at once; the queue stops by itself after its last buffer.
        g.draining = true;
        drop(g);
        s.cv.notify_all();
    }
    NO_ERR
}
pub unsafe extern "C" fn AudioQueuePause(h: u64) -> OSStatus {
    let Some(s) = get(h) else { return AQ_INVALID_QUEUE };
    if let Some(st) = &lock(&s.m).stream {
        st.stop();
    }
    NO_ERR
}
/// Flush the decoder of a compressed queue so its last packets become audible; PCM queues have no
/// decoder state, so there is nothing to flush.
pub unsafe extern "C" fn AudioQueueFlush(h: u64) -> OSStatus {
    let Some(s) = get(h) else { return AQ_INVALID_QUEUE };
    let mut g = lock(&s.m);
    if let Some(c) = g.conv.as_mut() {
        c.flush_decoder();
    }
    NO_ERR
}
pub unsafe extern "C" fn AudioQueueReset(h: u64) -> OSStatus {
    let Some(s) = get(h) else { return AQ_INVALID_QUEUE };
    let mut g = lock(&s.m);
    if let Some((e, _)) = g.cur.take() {
        g.done.push_back((e.buf, 0, Vec::new()));
    }
    let rest: Vec<Enq> = g.queue.drain(..).collect();
    for e in rest {
        g.done.push_back((e.buf, 0, Vec::new()));
    }
    if let Some(c) = g.conv.as_mut() {
        c.reset();
    }
    for t in g.timelines.iter_mut() {
        t.2 = true;
    }
    drop(g);
    s.cv.notify_all();
    NO_ERR
}
pub unsafe extern "C" fn AudioQueueDispose(h: u64, immediate: u8) -> OSStatus {
    let Some(s) = get(h) else { return AQ_INVALID_QUEUE };
    if immediate == 0 {
        let mut g = lock(&s.m);
        if g.running && g.output {
            g.draining = true;
            g.dispose_when_done = true;
            return NO_ERR;
        }
    }
    AudioQueueStop(h, 1);
    let removed = lock(&QUEUES).as_mut().and_then(|m| m.remove(&h));
    drop(removed);
    let mut g = lock(&s.m);
    g.dead = true;
    s.cv.notify_all();
    // The app may free what its callback uses as soon as this returns, so wait for one that is
    // running. When disposing from the callback itself, or if the callback waits for this
    // thread, the buffers go when the callback returns.
    let me = std::thread::current().id();
    if !g.in_callback.contains(&me) {
        g = s.cv.wait_timeout_while(g, DISPOSE_WAIT, |g| !g.in_callback.is_empty()).unwrap_or_else(|e| e.into_inner()).0;
    }
    let bufs = unused_buffers(&mut g);
    drop(g);
    bufs.into_iter().for_each(|b| free_buffer(b));
    NO_ERR
}

pub unsafe extern "C" fn AudioQueueSetParameter(h: u64, id: u32, v: f32) -> OSStatus {
    let Some(s) = get(h) else { return AQ_INVALID_QUEUE };
    let mut g = lock(&s.m);
    match id {
        PARAM_VOLUME => g.volume = v.clamp(0.0, 1.0),
        PARAM_VOLUME_RAMP => g.ramp_secs = v.max(0.0),
        PARAM_PAN => g.pan = v.clamp(-1.0, 1.0),
        _ => return AQ_INVALID_PARAMETER,
    }
    NO_ERR
}
pub unsafe extern "C" fn AudioQueueGetParameter(h: u64, id: u32, out: *mut f32) -> OSStatus {
    let Some(s) = get(h) else { return AQ_INVALID_QUEUE };
    if out.is_null() {
        return AQ_INVALID_PARAMETER;
    }
    let g = lock(&s.m);
    *out = match id {
        PARAM_VOLUME => g.volume,
        PARAM_VOLUME_RAMP => g.ramp_secs,
        PARAM_PAN => g.pan,
        _ => return AQ_INVALID_PARAMETER,
    };
    NO_ERR
}

fn q_prop(g: &Aq, id: u32) -> Option<Vec<u8>> {
    Some(match id {
        P_IS_RUNNING => u32_bytes(g.running as u32),
        P_FORMAT => bytes_of(&g.fmt),
        P_DEVICE_RATE => f64_bytes(g.fmt.rate),
        P_DEVICE_CHANNELS => u32_bytes(g.fmt.channels),
        P_MAX_PACKET => u32_bytes(g.fmt.bytes_per_packet.max(1)),
        P_CURRENT_DEVICE => {
            let d = backend::device(if g.device != 0 { g.device } else if g.output { backend::default_output() } else { backend::default_input() })?;
            (cf::str_new(&d.uid) as u64).to_ne_bytes().to_vec()
        }
        P_METERING => u32_bytes(g.metering as u32),
        P_LEVEL | P_LEVEL_DB => {
            let db = id == P_LEVEL_DB;
            let conv = |x: f32| if db { if x <= 1e-6 { -160.0 } else { 20.0 * x.log10() } } else { x };
            let mut v = Vec::new();
            for _ in 0..g.fmt.channels.max(1) as usize {
                v.extend(f32_bytes(conv(g.level[0])));
                v.extend(f32_bytes(conv(g.level[1])));
            }
            v
        }
        _ => return None,
    })
}

pub unsafe extern "C" fn AudioQueueGetPropertySize(h: u64, id: u32, out: *mut u32) -> OSStatus {
    let Some(s) = get(h) else { return AQ_INVALID_QUEUE };
    let g = lock(&s.m);
    match q_prop(&g, id) {
        Some(v) => {
            if id == P_CURRENT_DEVICE {
                cf::release(u64::from_ne_bytes(v[..8].try_into().unwrap_or([0; 8])) as CFTypeRef);
            }
            if !out.is_null() {
                *out = v.len() as u32;
            }
            NO_ERR
        }
        None => AQ_INVALID_PROPERTY,
    }
}
pub unsafe extern "C" fn AudioQueueGetProperty(h: u64, id: u32, data: *mut u8, size: *mut u32) -> OSStatus {
    let Some(s) = get(h) else { return AQ_INVALID_QUEUE };
    if data.is_null() || size.is_null() {
        return AQ_INVALID_PARAMETER;
    }
    let g = lock(&s.m);
    match q_prop(&g, id) {
        Some(v) => {
            if (*size as usize) < v.len() {
                if id == P_CURRENT_DEVICE {
                    cf::release(u64::from_ne_bytes(v[..8].try_into().unwrap_or([0; 8])) as CFTypeRef);
                }
                return AQ_INVALID_PROPERTY_SIZE;
            }
            std::ptr::copy_nonoverlapping(v.as_ptr(), data, v.len());
            *size = v.len() as u32;
            NO_ERR
        }
        None => AQ_INVALID_PROPERTY,
    }
}
pub unsafe extern "C" fn AudioQueueSetProperty(h: u64, id: u32, data: *const u8, size: u32) -> OSStatus {
    let Some(s) = get(h) else { return AQ_INVALID_QUEUE };
    let b: &[u8] = if data.is_null() { &[] } else { std::slice::from_raw_parts(data, size as usize) };
    let mut g = lock(&s.m);
    if id == P_CURRENT_DEVICE && b.len() >= 8 {
        let p = u64::from_ne_bytes(b[..8].try_into().unwrap_or([0; 8])) as CFTypeRef;
        if let Some(uid) = cf::str_text(p) {
            if let Some(d) = backend::devices().into_iter().find(|d| d.uid == uid) {
                g.device = d.id;
                return NO_ERR;
            }
        }
        return AQ_INVALID_DEVICE;
    }
    match id {
        P_MAGIC_COOKIE => match g.conv.as_mut() {
            Some(c) => c.cookie = b.to_vec(),
            None => return AQ_INVALID_PROPERTY,
        },
        P_METERING => {
            let Some(v) = read_struct::<u32>(b.as_ptr(), b.len()) else { return AQ_INVALID_PROPERTY_SIZE };
            g.metering = v != 0;
        }
        _ => return AQ_INVALID_PROPERTY,
    }
    NO_ERR
}
pub unsafe extern "C" fn AudioQueueAddPropertyListener(h: u64, id: u32, func: u64, user: u64) -> OSStatus {
    let Some(s) = get(h) else { return AQ_INVALID_QUEUE };
    lock(&s.m).listeners.push((id, func, user));
    NO_ERR
}
pub unsafe extern "C" fn AudioQueueRemovePropertyListener(h: u64, id: u32, func: u64, user: u64) -> OSStatus {
    let Some(s) = get(h) else { return AQ_INVALID_QUEUE };
    lock(&s.m).listeners.retain(|(p, f, u)| !(*p == id && *f == func && *u == user));
    NO_ERR
}

pub unsafe extern "C" fn AudioQueueGetCurrentTime(h: u64, timeline: u64, ts: *mut AudioTimeStamp, disc: *mut u8) -> OSStatus {
    let Some(s) = get(h) else { return AQ_INVALID_QUEUE };
    let mut g = lock(&s.m);
    if !g.running && g.start_host == 0 {
        return AQ_NOT_RUNNING;
    }
    let frames = g.frames as f64;
    let mut base = 0.0;
    let mut discontinuity = false;
    if timeline != 0 {
        if let Some(t) = g.timelines.iter_mut().find(|t| t.0 == timeline) {
            base = t.1;
            discontinuity = t.2;
            t.2 = false;
        }
    }
    if !ts.is_null() {
        *ts = AudioTimeStamp::now(frames - base);
    }
    if !disc.is_null() {
        *disc = discontinuity as u8;
    }
    NO_ERR
}
pub unsafe extern "C" fn AudioQueueDeviceGetCurrentTime(h: u64, ts: *mut AudioTimeStamp) -> OSStatus {
    AudioQueueGetCurrentTime(h, 0, ts, std::ptr::null_mut())
}
/// The earliest time the device can start: now plus one buffer period.
pub unsafe extern "C" fn AudioQueueDeviceGetNearestStartTime(h: u64, ts: *mut AudioTimeStamp, _flags: u32) -> OSStatus {
    let Some(s) = get(h) else { return AQ_INVALID_QUEUE };
    if ts.is_null() {
        return AQ_INVALID_PARAMETER;
    }
    let rate = lock(&s.m).fmt.rate.max(1.0);
    let period_ns = (hal_buffer_frames() as f64 / rate * 1e9) as u64;
    let mut t = AudioTimeStamp::now(0.0);
    t.host_time += period_ns;
    *ts = t;
    NO_ERR
}
fn hal_buffer_frames() -> u32 {
    super::hal::buffer_frames()
}
pub unsafe extern "C" fn AudioQueueDeviceTranslateTime(h: u64, i: *const AudioTimeStamp, o: *mut AudioTimeStamp) -> OSStatus {
    let Some(s) = get(h) else { return AQ_INVALID_QUEUE };
    if i.is_null() || o.is_null() {
        return AQ_INVALID_PARAMETER;
    }
    let dev = { let g = lock(&s.m); if g.device != 0 { g.device } else if g.output { backend::default_output() } else { backend::default_input() } };
    super::hal::AudioDeviceTranslateTime(dev, i, o)
}
pub unsafe extern "C" fn AudioQueueCreateTimeline(h: u64, out: *mut u64) -> OSStatus {
    let Some(s) = get(h) else { return AQ_INVALID_QUEUE };
    if out.is_null() {
        return AQ_INVALID_PARAMETER;
    }
    let mut g = lock(&s.m);
    let id = g.timelines.len() as u64 + 1;
    let base = g.frames as f64;
    g.timelines.push((id, base, false));
    *out = id;
    NO_ERR
}
pub unsafe extern "C" fn AudioQueueDisposeTimeline(h: u64, t: u64) -> OSStatus {
    let Some(s) = get(h) else { return AQ_INVALID_QUEUE };
    lock(&s.m).timelines.retain(|x| x.0 != t);
    NO_ERR
}

crate::by_value! {
    obuntu_aq_set_parameter: |a| {
        let (h, id) = (a.int(), a.int() as u32);
        let v = a.f32();
        a.ret_int(unsafe { AudioQueueSetParameter(h, id, v) } as u32 as u64);
    }
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let entries: &[(&'static str, *const ())] = &[
        ("_AudioQueueNewOutput", AudioQueueNewOutput as *const ()),
        ("_AudioQueueNewInput", AudioQueueNewInput as *const ()),
        ("_AudioQueueNewOutputWithDispatchQueue", AudioQueueNewOutputWithDispatchQueue as *const ()),
        ("_AudioQueueNewInputWithDispatchQueue", AudioQueueNewInputWithDispatchQueue as *const ()),
        ("_AudioQueueAllocateBuffer", AudioQueueAllocateBuffer as *const ()),
        ("_AudioQueueAllocateBufferWithPacketDescriptions", AudioQueueAllocateBufferWithPacketDescriptions as *const ()),
        ("_AudioQueueFreeBuffer", AudioQueueFreeBuffer as *const ()),
        ("_AudioQueueEnqueueBuffer", AudioQueueEnqueueBuffer as *const ()),
        ("_AudioQueueEnqueueBufferWithParameters", AudioQueueEnqueueBufferWithParameters as *const ()),
        ("_AudioQueueStart", AudioQueueStart as *const ()),
        ("_AudioQueuePrime", AudioQueuePrime as *const ()),
        ("_AudioQueueStop", AudioQueueStop as *const ()),
        ("_AudioQueuePause", AudioQueuePause as *const ()),
        ("_AudioQueueFlush", AudioQueueFlush as *const ()),
        ("_AudioQueueReset", AudioQueueReset as *const ()),
        ("_AudioQueueDispose", AudioQueueDispose as *const ()),
        ("_AudioQueueGetParameter", AudioQueueGetParameter as *const ()),
        ("_AudioQueueGetPropertySize", AudioQueueGetPropertySize as *const ()),
        ("_AudioQueueGetProperty", AudioQueueGetProperty as *const ()),
        ("_AudioQueueSetProperty", AudioQueueSetProperty as *const ()),
        ("_AudioQueueAddPropertyListener", AudioQueueAddPropertyListener as *const ()),
        ("_AudioQueueRemovePropertyListener", AudioQueueRemovePropertyListener as *const ()),
        ("_AudioQueueGetCurrentTime", AudioQueueGetCurrentTime as *const ()),
        ("_AudioQueueDeviceGetCurrentTime", AudioQueueDeviceGetCurrentTime as *const ()),
        ("_AudioQueueDeviceGetNearestStartTime", AudioQueueDeviceGetNearestStartTime as *const ()),
        ("_AudioQueueDeviceTranslateTime", AudioQueueDeviceTranslateTime as *const ()),
        ("_AudioQueueCreateTimeline", AudioQueueCreateTimeline as *const ()),
        ("_AudioQueueDisposeTimeline", AudioQueueDisposeTimeline as *const ()),
    ];
    syms.extend(entries.iter().map(|&(name, f)| (name, f as usize)));
    syms.insert("_AudioQueueSetParameter", crate::args::swift_entry_addr!(obuntu_aq_set_parameter));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU32;

    static DONE: AtomicU32 = AtomicU32::new(0);
    static ORDER: Mutex<Vec<u64>> = Mutex::new(Vec::new());
    extern "C" fn out_done(_user: u64, _q: u64, buf: u64) {
        DONE.fetch_add(1, Ordering::SeqCst);
        lock(&ORDER).push(unsafe { bget64(buf, 24) });
    }

    #[test]
    fn output_queue_plays_buffers_in_order() {
        backend::force_null();
        let dev = backend::null_device("aq sink", true);
        let fmt = Asbd::pcm_s16(32000.0, 1, true);
        let mut q = 0u64;
        unsafe {
            assert_eq!(AudioQueueNewOutput(&fmt, out_done as *const () as u64, 7, 0, 0, 0, &mut q), 0);
            // route to the null sink through the CurrentDevice property (its UID)
            let uid = backend::device(dev).unwrap().uid;
            let cfs = cf::str_new(&uid);
            let v = cfs as u64;
            assert_eq!(AudioQueueSetProperty(q, P_CURRENT_DEVICE, &v as *const u64 as *const u8, 8), 0);
            let mut bufs = Vec::new();
            for i in 0..3u64 {
                let mut b = 0u64;
                assert_eq!(AudioQueueAllocateBuffer(q, 3200, &mut b), 0);
                let data = bget64(b, B_DATA) as *mut i16;
                for j in 0..1600usize {
                    *data.add(j) = ((i + 1) * 1000) as i16 + j as i16;
                }
                bset32(b, B_SIZE, 3200);
                *((b as *mut u8).add(24) as *mut u64) = i;
                assert_eq!(AudioQueueEnqueueBuffer(q, b, 0, std::ptr::null()), 0);
                bufs.push(b);
            }
            assert_eq!(AudioQueueStart(q, std::ptr::null()), 0);
            let t0 = std::time::Instant::now();
            while DONE.load(Ordering::SeqCst) < 3 && t0.elapsed().as_secs() < 5 {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert_eq!(DONE.load(Ordering::SeqCst), 3);
            assert_eq!(*lock(&ORDER), vec![0, 1, 2]);
            assert_eq!(AudioQueueStop(q, 1), 0);
            assert_eq!(AudioQueueDispose(q, 1), 0);
        }
        let (frames, rate, ch) = backend::null_captured(dev).unwrap();
        assert_eq!((rate, ch), (32000, 1));
        // first buffer: 1000 + j (int16 -> float)
        assert!((frames[0] - 1000.0 / 32768.0).abs() < 1e-4, "{}", frames[0]);
        assert!((frames[1599] - 2599.0 / 32768.0).abs() < 1e-4, "{}", frames[1599]);
        assert!((frames[1600] - 2000.0 / 32768.0).abs() < 1e-4, "{}", frames[1600]);
        assert!((frames[3200] - 3000.0 / 32768.0).abs() < 1e-4);
    }

    static GOT_IN: Mutex<Vec<f32>> = Mutex::new(Vec::new());
    extern "C" fn in_cb(_user: u64, q: u64, buf: u64, _ts: *const AudioTimeStamp, n: u32, _d: *const PacketDesc) {
        let data = unsafe { bget64(buf, B_DATA) as *const i16 };
        let v: Vec<f32> = (0..n as usize).map(|i| unsafe { *data.add(i) } as f32 / 32768.0).collect();
        lock(&GOT_IN).extend(v);
        unsafe { AudioQueueEnqueueBuffer(q, buf, 0, std::ptr::null()) };
    }

    #[test]
    fn input_queue_delivers_captured_audio() {
        backend::force_null();
        let dev = backend::null_device("aq mic", true);
        let samples: Vec<f32> = (0..16000).map(|i| ((i as f64) * 2.0 * std::f64::consts::PI * 500.0 / 16000.0).sin() as f32 * 0.5).collect();
        backend::null_feed_input(dev, &samples);
        let fmt = Asbd::pcm_s16(16000.0, 1, true);
        let mut q = 0u64;
        unsafe {
            assert_eq!(AudioQueueNewInput(&fmt, in_cb as *const () as u64, 0, 0, 0, 0, &mut q), 0);
            let uid = backend::device(dev).unwrap().uid;
            let v = cf::str_new(&uid) as u64;
            AudioQueueSetProperty(q, P_CURRENT_DEVICE, &v as *const u64 as *const u8, 8);
            for _ in 0..4 {
                let mut b = 0u64;
                AudioQueueAllocateBuffer(q, 1600, &mut b);
                AudioQueueEnqueueBuffer(q, b, 0, std::ptr::null());
            }
            assert_eq!(AudioQueueStart(q, std::ptr::null()), 0);
            std::thread::sleep(std::time::Duration::from_millis(1400));
            AudioQueueStop(q, 1);
            AudioQueueDispose(q, 1);
        }
        let got = lock(&GOT_IN).clone();
        assert!(got.len() >= 12000, "got {}", got.len());
        assert!((got[8] - samples[8]).abs() < 1e-3, "{} vs {}", got[8], samples[8]);
        assert!((got[1234] - samples[1234]).abs() < 1e-3);
    }

    use std::sync::atomic::AtomicUsize;
    static USED_AFTER: AtomicUsize = AtomicUsize::new(0);
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    static DISPOSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    /// Takes its time; with a user value it disposes its own queue.
    extern "C" fn slow_cb(user: u64, q: u64, buf: u64) {
        unsafe {
            if user == 1 {
                assert_eq!(AudioQueueDispose(q, 1), 0);
            }
            CALLS.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(60));
            if user == 0 && DISPOSED.load(Ordering::SeqCst) {
                USED_AFTER.fetch_add(1, Ordering::SeqCst);
            }
            // The buffer must still be there.
            assert_eq!(*(bget64(buf, B_DATA) as *const i16), 77);
        }
    }

    #[test]
    fn disposing_waits_for_a_running_callback() {
        backend::force_null();
        let dev = backend::null_device("aq dispose", false);
        for user in [0u64, 1] {
            CALLS.store(0, Ordering::SeqCst);
            let fmt = Asbd::pcm_s16(48000.0, 1, true);
            let mut q = 0u64;
            unsafe {
                assert_eq!(AudioQueueNewOutput(&fmt, slow_cb as *const () as u64, user, 0, 0, 0, &mut q), 0);
                let v = cf::str_new(&backend::device(dev).unwrap().uid) as u64;
                AudioQueueSetProperty(q, P_CURRENT_DEVICE, &v as *const u64 as *const u8, 8);
                for _ in 0..3 {
                    let mut b = 0u64;
                    AudioQueueAllocateBuffer(q, 64, &mut b);
                    *(bget64(b, B_DATA) as *mut i16) = 77;
                    bset32(b, B_SIZE, 64);
                    AudioQueueEnqueueBuffer(q, b, 0, std::ptr::null());
                }
                assert_eq!(AudioQueueStart(q, std::ptr::null()), 0);
                let t0 = std::time::Instant::now();
                while CALLS.load(Ordering::SeqCst) == 0 && t0.elapsed().as_secs() < 10 {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                if user == 0 {
                    assert_eq!(AudioQueueDispose(q, 1), 0);
                    DISPOSED.store(true, Ordering::SeqCst);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
            assert_eq!(CALLS.load(Ordering::SeqCst), 1, "no callback after disposal");
        }
        assert_eq!(USED_AFTER.load(Ordering::SeqCst), 0);
    }
}
