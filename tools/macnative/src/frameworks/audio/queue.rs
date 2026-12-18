//! AudioQueue (output and input) on the audio backend.  Queue buffers are consumed by the stream
//! thread; "buffer finished" callbacks run on a worker thread (or a dispatch queue) like Apple's.

#![allow(non_snake_case, dead_code, clippy::missing_safety_doc)]

use super::backend::{self, OpenSpec, Stream, StreamIo};
use super::converter::Conv;
use super::convert::{self, Pcm};
use super::types::*;
use crate::frameworks::corefoundation::cf::{self, CFTypeRef};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

extern "C" {
    fn calloc(n: usize, s: usize) -> *mut u8;
    fn malloc(n: usize) -> *mut u8;
    fn free(p: *mut u8);
}

// AudioQueueBuffer (56 bytes)
const B_CAP: usize = 0;
const B_DATA: usize = 8;
const B_SIZE: usize = 16;
const B_USER: usize = 24;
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
    queue: u64,
}

struct Enq {
    buf: u64,
    packets: Vec<(usize, usize)>,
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
    props: HashMap<u32, Vec<u8>>,
    listeners: Vec<(u32, u64, u64)>,
    volume: f32,
    device: u32,
    frames: u64,
    start_host: u64,
    conv: Option<Conv>,
    // input fill state
    fill_pos: usize,
    level: [f32; 2],
    timelines: Vec<(u64, f64, bool)>,
    dead: bool,
    sample_time_base: f64,
    in_queue_frames: u64,
}
unsafe impl Send for Aq {}

struct Shared {
    m: Mutex<Aq>,
    cv: Condvar,
}

static QUEUES: Mutex<Option<HashMap<u64, Arc<Shared>>>> = Mutex::new(None);
static NEXT: AtomicU64 = AtomicU64::new(0x6100_0000);

fn get(h: u64) -> Option<Arc<Shared>> {
    lock(&QUEUES).as_ref().and_then(|m| m.get(&h).cloned())
}

const P_IS_RUNNING: u32 = fourcc(b"aqrn");

fn fire_running(h: u64, s: &Shared) {
    let ls: Vec<(u64, u64)> = lock(&s.m).listeners.iter().filter(|(p, _, _)| *p == P_IS_RUNNING).map(|(_, f, u)| (*f, *u)).collect();
    for (f, u) in ls {
        let func: extern "C" fn(u64, u64, u32) = unsafe { std::mem::transmute(f) };
        func(u, h, P_IS_RUNNING);
    }
}

fn worker(h: u64, s: Arc<Shared>) {
    crate::frameworks::tsd::ensure();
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
                g.stream.take()
            };
            drop(st);
            fire_running(h, &s);
            continue;
        }
        if let Some((buf, n_packets, mut descs)) = job {
            let (output, cb) = {
                let g = lock(&s.m);
                (g.output, g.cb)
            };
            if cb.block != 0 {
                let fp = unsafe { ((cb.block as *const u8).add(16) as *const u64).read_unaligned() };
                if fp != 0 {
                    let fp = crate::rosetta::bridge::ensure_host_callable(fp);
                    if output {
                        let f: extern "C" fn(u64, u64, u64) = unsafe { std::mem::transmute(fp) };
                        f(cb.block, h, buf);
                    } else {
                        let f: extern "C" fn(u64, u64, u64, *const AudioTimeStamp, u32, *const PacketDesc) = unsafe { std::mem::transmute(fp) };
                        let ts = AudioTimeStamp::now(0.0);
                        f(cb.block, h, buf, &ts, n_packets, if descs.is_empty() { std::ptr::null() } else { descs.as_mut_ptr() });
                    }
                }
            } else if cb.func != 0 {
                if output {
                    let f: extern "C" fn(u64, u64, u64) = unsafe { std::mem::transmute(cb.func) };
                    f(cb.user, h, buf);
                } else {
                    let f: extern "C" fn(u64, u64, u64, *const AudioTimeStamp, u32, *const PacketDesc) = unsafe { std::mem::transmute(cb.func) };
                    let ts = AudioTimeStamp::now(0.0);
                    f(cb.user, h, buf, &ts, n_packets, if descs.is_empty() { std::ptr::null() } else { descs.as_mut_ptr() });
                }
            }
        }
    }
}

fn create(output: bool, fmt: *const Asbd, cb: Callback, out: *mut u64) -> OSStatus {
    if fmt.is_null() || out.is_null() {
        return AQ_INVALID_PARAMETER;
    }
    let fmt = unsafe { *fmt };
    if fmt.format_id == F_LPCM {
        if Pcm::from_asbd(&fmt).is_none() {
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
        props: HashMap::new(),
        listeners: Vec::new(),
        volume: 1.0,
        device: 0,
        frames: 0,
        start_host: 0,
        conv,
        fill_pos: 0,
        level: [0.0; 2],
        timelines: Vec::new(),
        dead: false,
        sample_time_base: 0.0,
        in_queue_frames: 0,
    };
    let h = NEXT.fetch_add(0x10, Ordering::SeqCst);
    let sh = Arc::new(Shared { m: Mutex::new(aq), cv: Condvar::new() });
    lock(&QUEUES).get_or_insert_with(HashMap::new).insert(h, sh.clone());
    let w = sh.clone();
    std::thread::Builder::new().name("obuntu-audioqueue".into()).spawn(move || worker(h, w)).ok();
    unsafe { *out = h };
    NO_ERR
}

pub unsafe extern "C" fn AudioQueueNewOutput(fmt: *const Asbd, func: u64, user: u64, _rl: u64, _mode: u64, _flags: u32, out: *mut u64) -> OSStatus {
    create(true, fmt, Callback { func, user, block: 0, queue: 0 }, out)
}
pub unsafe extern "C" fn AudioQueueNewInput(fmt: *const Asbd, func: u64, user: u64, _rl: u64, _mode: u64, _flags: u32, out: *mut u64) -> OSStatus {
    create(false, fmt, Callback { func, user, block: 0, queue: 0 }, out)
}
pub unsafe extern "C" fn AudioQueueNewOutputWithDispatchQueue(out: *mut u64, fmt: *const Asbd, _flags: u32, queue: u64, block: *mut u8) -> OSStatus {
    let b = crate::frameworks::blocks::copy(block) as u64;
    create(true, fmt, Callback { func: 0, user: 0, block: b, queue }, out)
}
pub unsafe extern "C" fn AudioQueueNewInputWithDispatchQueue(out: *mut u64, fmt: *const Asbd, _flags: u32, queue: u64, block: *mut u8) -> OSStatus {
    let b = crate::frameworks::blocks::copy(block) as u64;
    create(false, fmt, Callback { func: 0, user: 0, block: b, queue }, out)
}

pub unsafe extern "C" fn AudioQueueAllocateBufferWithPacketDescriptions(h: u64, size: u32, n_descs: u32, out: *mut u64) -> OSStatus {
    let Some(s) = get(h) else { return AQ_INVALID_QUEUE };
    if out.is_null() {
        return AQ_INVALID_PARAMETER;
    }
    let b = calloc(1, 56);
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
    drop(g);
    free(bget64(buf, B_DATA) as *mut u8);
    free(bget64(buf, B_PDS) as *mut u8);
    free(buf as *mut u8);
    NO_ERR
}

pub unsafe extern "C" fn AudioQueueEnqueueBufferWithParameters(h: u64, buf: u64, n_descs: u32, descs: *const PacketDesc, _trim_start: u32, _trim_end: u32, _n_params: u32, _params: *const u8, _start: *const AudioTimeStamp, _actual: *mut AudioTimeStamp) -> OSStatus {
    AudioQueueEnqueueBuffer(h, buf, n_descs, descs)
}
pub unsafe extern "C" fn AudioQueueEnqueueBuffer(h: u64, buf: u64, n_descs: u32, descs: *const PacketDesc) -> OSStatus {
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
    if g.output {
        g.in_queue_frames += 1;
        g.queue.push_back(Enq { buf, packets });
    } else {
        bset32(buf, B_SIZE, 0);
        g.queue.push_back(Enq { buf, packets });
    }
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
    let spec = OpenSpec { device: dev, rate, channels, frames: 512, name: "obuntu-mac AudioQueue", role: "Music", echo_cancel: false };
    let s2 = s.clone();
    let io = if output {
        StreamIo::Out(Box::new(move |out: &mut [f32], frames: u32| {
            crate::frameworks::tsd::ensure();
            fill_output(&s2, out, frames as usize, channels as usize);
        }))
    } else {
        StreamIo::In(Box::new(move |inp: &[f32], frames: u32| {
            crate::frameworks::tsd::ensure();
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
    let vol = g.volume;
    while filled < frames {
        if g.cur.is_none() {
            match g.queue.pop_front() {
                Some(e) => {
                    g.cur = Some((e, 0));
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
        let (buf, pos) = {
            let (e, p) = g.cur.as_ref().unwrap();
            (e.buf, *p)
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
            let size = unsafe { bget32(buf, B_SIZE) } as usize;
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
    if vol != 1.0 {
        out.iter_mut().for_each(|v| *v *= vol);
    }
    let peak = out.iter().fold(0f32, |m, v| m.max(v.abs()));
    let rms = (out.iter().map(|v| v * v).sum::<f32>() / out.len().max(1) as f32).sqrt();
    g.level = [rms, peak];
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
            if !pcm.interleaved {
                // planar needs room per channel; capture queues use interleaved formats in practice
                continue_planar(&pcm, &inp[done_frames * ch..(done_frames + n) * ch], n, data);
            } else {
                unsafe { convert::from_f32(&inp[done_frames * ch..(done_frames + n) * ch], &pcm, n, &mut ab) };
            }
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
    let peak = inp.iter().fold(0f32, |m, v| m.max(v.abs()));
    let rms = (inp.iter().map(|v| v * v).sum::<f32>() / inp.len().max(1) as f32).sqrt();
    g.level = [rms, peak];
}

fn continue_planar(_pcm: &Pcm, _src: &[f32], _n: usize, _data: *mut u8) {}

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
        g.draining = true;
        drop(g);
        s.cv.notify_all();
        // block until the queue has played out (Apple's synchronous stop semantic is async; wait briefly)
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            if !lock(&s.m).running || std::time::Instant::now() > deadline {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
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
    AudioQueueStop(h, immediate | 1);
    let removed = lock(&QUEUES).as_mut().and_then(|m| m.remove(&h));
    drop(removed);
    let bufs = {
        let mut g = lock(&s.m);
        g.dead = true;
        std::mem::take(&mut g.buffers)
    };
    s.cv.notify_all();
    for b in bufs {
        free(bget64(b, B_DATA) as *mut u8);
        free(bget64(b, B_PDS) as *mut u8);
        free(b as *mut u8);
    }
    NO_ERR
}

pub unsafe extern "C" fn AudioQueueSetParameter(h: u64, id: u32, v: f32) -> OSStatus {
    let Some(s) = get(h) else { return AQ_INVALID_QUEUE };
    if id == 1 {
        lock(&s.m).volume = v.clamp(0.0, 4.0);
    }
    NO_ERR
}
pub unsafe extern "C" fn AudioQueueGetParameter(h: u64, id: u32, out: *mut f32) -> OSStatus {
    let Some(s) = get(h) else { return AQ_INVALID_QUEUE };
    if !out.is_null() {
        *out = if id == 1 { lock(&s.m).volume } else if id == 2 { 1.0 } else { 0.0 };
    }
    NO_ERR
}

fn q_prop(g: &Aq, id: u32) -> Option<Vec<u8>> {
    Some(match id {
        P_IS_RUNNING => u32_bytes(g.running as u32),
        0x61716674 /* 'aqft' */ => bytes_of(&g.fmt),
        0x61717372 /* 'aqsr' */ => f64_bytes(g.fmt.rate),
        0x61716463 /* 'aqdc' */ => u32_bytes(g.fmt.channels),
        0x786f7073 /* 'xops' */ => u32_bytes(g.fmt.bytes_per_packet.max(1)),
        0x6171636d /* 'aqcd' */ => {
            let d = backend::device(if g.device != 0 { g.device } else if g.output { backend::default_output() } else { backend::default_input() })?;
            (cf::string::from_str(&d.uid) as u64).to_ne_bytes().to_vec()
        }
        0x6171636c /* 'aqcl' */ => return None,
        0x61716d65 /* 'aqme' */ => g.props.get(&id).cloned().unwrap_or_else(|| u32_bytes(0)),
        0x61716d76 /* 'aqmv' linear */ | 0x61716d64 /* 'aqmd' dB */ => {
            let db = id == 0x61716d64;
            let conv = |x: f32| if db { if x <= 1e-6 { -160.0 } else { 20.0 * x.log10() } } else { x };
            let mut v = Vec::new();
            for _ in 0..g.fmt.channels.max(1) as usize {
                v.extend(f32_bytes(conv(g.level[0])));
                v.extend(f32_bytes(conv(g.level[1])));
            }
            v
        }
        0x64636266 /* 'dcbf' */ => u32_bytes(4096),
        0x71637665 /* 'qcve' */ => u32_bytes(0),
        _ => g.props.get(&id)?.clone(),
    })
}

pub unsafe extern "C" fn AudioQueueGetPropertySize(h: u64, id: u32, out: *mut u32) -> OSStatus {
    let Some(s) = get(h) else { return AQ_INVALID_QUEUE };
    let g = lock(&s.m);
    match q_prop(&g, id) {
        Some(v) => {
            if id == 0x6171636d {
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
                if id == 0x6171636d {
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
    if id == 0x6171636d && b.len() >= 8 {
        let p = u64::from_ne_bytes(b[..8].try_into().unwrap_or([0; 8])) as CFTypeRef;
        if let Some(uid) = cf::string::to_string(p) {
            if let Some(d) = backend::devices().into_iter().find(|d| d.uid == uid) {
                g.device = d.id;
            }
        }
        return NO_ERR;
    }
    if id == 0x6171636b /* 'aqck' magic cookie */ || id == 0x61716d63 {
        if let Some(c) = g.conv.as_mut() {
            c.cookie = b.to_vec();
        }
    }
    g.props.insert(id, b.to_vec());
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU32;

    static DONE: AtomicU32 = AtomicU32::new(0);
    static ORDER: Mutex<Vec<u64>> = Mutex::new(Vec::new());
    extern "C" fn out_done(_user: u64, _q: u64, buf: u64) {
        DONE.fetch_add(1, Ordering::SeqCst);
        lock(&ORDER).push(unsafe { bget64(buf, B_USER) });
    }

    #[test]
    fn output_queue_plays_buffers_in_order() {
        backend::force_null();
        let dev = backend::null_device("aq sink", true);
        let fmt = Asbd::pcm_s16(32000.0, 1, true);
        let mut q = 0u64;
        unsafe {
            assert_eq!(AudioQueueNewOutput(&fmt, out_done as usize as u64, 7, 0, 0, 0, &mut q), 0);
            // route to the null sink through the CurrentDevice property (its UID)
            let uid = backend::device(dev).unwrap().uid;
            let cfs = cf::string::from_str(&uid);
            let v = cfs as u64;
            assert_eq!(AudioQueueSetProperty(q, 0x6171636d, &v as *const u64 as *const u8, 8), 0);
            let mut bufs = Vec::new();
            for i in 0..3u64 {
                let mut b = 0u64;
                assert_eq!(AudioQueueAllocateBuffer(q, 3200, &mut b), 0);
                let data = bget64(b, B_DATA) as *mut i16;
                for j in 0..1600usize {
                    *data.add(j) = ((i + 1) * 1000) as i16 + j as i16;
                }
                bset32(b, B_SIZE, 3200);
                *((b as *mut u8).add(B_USER) as *mut u64) = i;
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
            assert_eq!(AudioQueueNewInput(&fmt, in_cb as usize as u64, 0, 0, 0, 0, &mut q), 0);
            let uid = backend::device(dev).unwrap().uid;
            let v = cf::string::from_str(&uid) as u64;
            AudioQueueSetProperty(q, 0x6171636d, &v as *const u64 as *const u8, 8);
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
}
