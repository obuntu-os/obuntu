//! Messages as an Intel app sends them, the real symbol table, and generated media.
#![allow(dead_code)]

use obuntu_abi_objc::dispatch::{objc_msgSend_stret_x64_trampoline, objc_msgSend_x64_trampoline};
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Mutex, MutexGuard, OnceLock};

pub fn syms() -> &'static HashMap<&'static str, usize> {
    static SYMS: OnceLock<HashMap<&'static str, usize>> = OnceLock::new();
    SYMS.get_or_init(|| {
        obuntu_bridge_audio::backend::force_null();
        std::env::set_var("OBUNTU_MAC_CAMERA", "test");
        let mut syms = HashMap::new();
        obuntu_abi_darwin::register_symbols(&mut syms);
        obuntu_abi_foundation::register_symbols(&mut syms);
        obuntu_bridge_cg::register_symbols(&mut syms);
        obuntu_bridge_audio::register_symbols(&mut syms);
        obuntu_bridge_media::register_symbols(&mut syms);
        syms
    })
}

/// Tests share the default audio device, so those that play sound take turns.
pub fn turn() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn send_addr() -> usize {
    objc_msgSend_x64_trampoline as *const () as usize
}
pub fn send_stret_addr() -> usize {
    objc_msgSend_stret_x64_trampoline as *const () as usize
}

/// `msg!(object, "selector:" (value: Type, ...) -> Result)`; `big` for results returned in memory.
#[macro_export]
macro_rules! msg {
    ($o:expr, big $sel:literal ($($a:expr => $t:ty),*) -> $r:ty) => { $crate::msg!(@ $crate::common::send_stret_addr(), $o, $sel, ($($a => $t),*), $r) };
    ($o:expr, $sel:literal ($($a:expr => $t:ty),*) -> $r:ty) => { $crate::msg!(@ $crate::common::send_addr(), $o, $sel, ($($a => $t),*), $r) };
    (@ $f:expr, $o:expr, $sel:literal, ($($a:expr => $t:ty),*), $r:ty) => {{
        let f: extern "C" fn(u64, *const std::ffi::c_char $(, $t)*) -> $r = unsafe { std::mem::transmute($f) };
        f($o, obuntu_abi_objc::selector::intern_sel($sel) $(, $a)*)
    }};
}

/// Runs ffmpeg once for `name` and returns the file.
pub fn generate(name: &str, args: &str) -> Option<PathBuf> {
    static MADE: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let dir = std::env::temp_dir().join(format!("obuntu-media-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(name);
    let mut made = MADE.lock().unwrap_or_else(|e| e.into_inner());
    if !made.iter().any(|m| m == name) {
        let ok = Command::new("ffmpeg")
            .stdin(std::process::Stdio::null())
            .args(["-nostdin", "-v", "error", "-y"])
            .args(args.split_whitespace())
            .arg(&path)
            .status()
            .ok()?
            .success();
        if !ok {
            return None;
        }
        made.push(name.to_string());
    }
    Some(path)
}

/// One second of 160x120 H.264 at 25 fps with a 440 Hz AAC tone.
pub fn movie() -> PathBuf {
    generate("movie.mp4", "-f lavfi -i testsrc=size=160x120:rate=25 -f lavfi -i sine=frequency=440:sample_rate=48000 -t 1 -c:v libx264 -bf 2 -pix_fmt yuv420p -c:a aac").expect("ffmpeg")
}

/// A movie whose brightness is the time: black at 0 s, white at 1 s.
pub fn ramp() -> PathBuf {
    generate("ramp.mp4", "-f lavfi -i color=black:s=64x64:r=25,format=yuv420p,geq=lum='16+T*219':cb=128:cr=128 -t 1 -c:v libx264 -bf 2").expect("ffmpeg")
}

pub fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
    let start = std::time::Instant::now();
    while !ready() {
        assert!(start.elapsed().as_secs() < 8, "timed out waiting for {what}");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// Strength of `hz` in mono samples, 1.0 for a full-scale sine.
pub fn tone(samples: &[f32], rate: f64, hz: f64) -> f64 {
    let (mut re, mut im) = (0.0, 0.0);
    for (i, s) in samples.iter().enumerate() {
        let a = i as f64 * 2.0 * std::f64::consts::PI * hz / rate;
        re += *s as f64 * a.cos();
        im += *s as f64 * a.sin();
    }
    2.0 * (re * re + im * im).sqrt() / samples.len().max(1) as f64
}

/// A block whose function receives the block itself first; `ctx` is its only captured value.
#[repr(C)]
pub struct TestBlock {
    isa: usize,
    flags: i32,
    reserved: i32,
    invoke: usize,
    desc: *const [usize; 2],
    pub ctx: usize,
}
static DESC: [usize; 2] = [0, 40];
pub fn block(invoke: usize, ctx: usize) -> TestBlock {
    TestBlock { isa: obuntu_abi_objc::blocks::_NSConcreteStackBlock.as_ptr() as usize, flags: 0, reserved: 0, invoke, desc: &DESC, ctx }
}
impl TestBlock {
    pub fn id(&self) -> u64 {
        self as *const TestBlock as u64
    }
}

/// Runs a test on the one thread that owns the main queue.
pub fn on_main_thread(test: fn()) {
    use std::sync::mpsc::{channel, Sender};
    type Job = (fn(), Sender<std::thread::Result<()>>);
    static MAIN: Mutex<Option<Sender<Job>>> = Mutex::new(None);
    let (done, result) = channel();
    let mut main = MAIN.lock().unwrap_or_else(|e| e.into_inner());
    let jobs = main.get_or_insert_with(|| {
        let (tx, rx) = channel::<Job>();
        std::thread::spawn(move || {
            obuntu_abi_darwin::runloop::mark_main_thread();
            for (test, done) in rx {
                let _ = done.send(std::panic::catch_unwind(test));
            }
        });
        tx
    });
    jobs.send((test, done)).unwrap();
    drop(main);
    if let Err(e) = result.recv().unwrap() {
        std::panic::resume_unwind(e);
    }
}

/// Runs the main queue for a moment, on whichever thread the test has.
pub fn run_main(seconds: f64) {
    let mode: u64 = unsafe { *(syms()["_kCFRunLoopDefaultMode"] as *const u64) };
    let f: extern "C" fn(u64, f64, u8) -> i32 = unsafe { std::mem::transmute(syms()["_CFRunLoopRunInMode"]) };
    f(mode, seconds, 0);
}
pub fn wait_on_main(what: &str, mut ready: impl FnMut() -> bool) {
    let start = std::time::Instant::now();
    while !ready() {
        assert!(start.elapsed().as_secs() < 12, "timed out waiting for {what}");
        run_main(0.02);
    }
}
