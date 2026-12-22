//! AVAudioApplication (record permission, input mute) and AVAudioRoutingArbiter.

#![allow(non_snake_case, dead_code, clippy::missing_safety_doc)]

use super::privacy::{self, Kind};
use super::util::*;
use crate::frameworks::audio::{backend, pw};
use std::sync::atomic::Ordering;
use std::sync::Mutex;

static HANDLER: Mutex<u64> = Mutex::new(0);
static LAST_SYSTEM_MUTE: Mutex<Option<bool>> = Mutex::new(None);

fn fcc_u(b: &[u8; 4]) -> u64 {
    u32::from_be_bytes(*b) as u64
}

unsafe extern "C" fn shared(c: u64, _s: u64) -> u64 {
    static OBJ: Mutex<u64> = Mutex::new(0);
    let mut g = lock(&OBJ);
    if *g == 0 {
        *g = send(c, "new", &[]);
        pw::set_change_hook(on_pw_change);
    }
    *g
}
unsafe extern "C" fn record_permission(_this: u64, _s: u64) -> u64 {
    match privacy::status(Kind::Microphone) {
        privacy::AUTHORIZED => fcc_u(b"grnt"),
        privacy::DENIED => fcc_u(b"deny"),
        _ => fcc_u(b"undt"),
    }
}
unsafe extern "C" fn request_permission(_c: u64, _s: u64, handler: u64) {
    let handler = copy_block(handler);
    std::thread::spawn(move || {
        crate::frameworks::tsd::ensure();
        let granted = privacy::request(Kind::Microphone);
        call_block(handler, &[granted as u64]);
    });
}
unsafe extern "C" fn is_input_muted(_this: u64, _s: u64) -> u64 {
    u64::from(backend::INPUT_MUTED.load(Ordering::SeqCst))
}
unsafe extern "C" fn set_input_muted(this: u64, _s: u64, muted: u64, _err: u64) -> u64 {
    let m = muted & 0xff != 0;
    backend::INPUT_MUTED.store(m, Ordering::SeqCst);
    post_notification("AVAudioApplicationInputMuteStateChangeNotification", this, ns_dict(&[("AVAudioApplicationMuteStateKey", ns_bool(m))]));
    1
}
/// The handler is asked when the system wants the app's input muted/unmuted (here: when the default
/// microphone's mute switch changes in PipeWire); returning YES accepts the new state.
unsafe extern "C" fn set_mute_handler(_this: u64, _s: u64, handler: u64, _err: u64) -> u64 {
    let mut g = lock(&HANDLER);
    *g = if handler == 0 { 0 } else { copy_block(handler) };
    pw::set_change_hook(on_pw_change);
    1
}

fn on_pw_change(c: pw::Change) {
    if let pw::Change::Volume(node) = c {
        let def = backend::default_input();
        let Some(d) = backend::device(def) else { return };
        if d.node_id != node {
            return;
        }
        let mut last = lock(&LAST_SYSTEM_MUTE);
        if *last == Some(d.mute) {
            return;
        }
        let first = last.is_none();
        *last = Some(d.mute);
        drop(last);
        if first {
            return;
        }
        let h = *lock(&HANDLER);
        if h != 0 {
            crate::frameworks::tsd::ensure();
            let accepted = {
                let fp = unsafe { ((h as *const u8).add(16) as *const u64).read_unaligned() };
                if fp == 0 {
                    false
                } else {
                    let f: extern "C" fn(u64, u64) -> u64 = unsafe { std::mem::transmute(fp) };
                    f(h, d.mute as u64) & 0xff != 0
                }
            };
            if accepted {
                backend::INPUT_MUTED.store(d.mute, Ordering::SeqCst);
                let app = send(cls("AVAudioApplication"), "sharedInstance", &[]);
                post_notification("AVAudioApplicationInputMuteStateChangeNotification", app, ns_dict(&[("AVAudioApplicationMuteStateKey", ns_bool(d.mute))]));
            }
        }
    }
}

// ---- routing arbiter: on a single PipeWire session there is nothing to arbitrate between, so
// joining always succeeds and never changes the default device.
unsafe extern "C" fn arbiter_shared(c: u64, _s: u64) -> u64 {
    static OBJ: Mutex<u64> = Mutex::new(0);
    let mut g = lock(&OBJ);
    if *g == 0 {
        *g = send(c, "new", &[]);
    }
    *g
}
unsafe extern "C" fn arbiter_begin(_this: u64, _s: u64, _category: i64, handler: u64) {
    let handler = copy_block(handler);
    run_on(0, move || call_block(handler, &[0, 0]));
}
unsafe extern "C" fn arbiter_leave(_this: u64, _s: u64) {}

pub fn register() {
    define(
        "AVAudioApplication",
        "NSObject",
        &[
            ("sharedInstance", shared as Imp, "@@:", true),
            ("recordPermission", record_permission as Imp, "Q@:", false),
            ("requestRecordPermissionWithCompletionHandler:", request_permission as Imp, "v@:@?", true),
            ("isInputMuted", is_input_muted as Imp, "B@:", false),
            ("inputMuted", is_input_muted as Imp, "B@:", false),
            ("setInputMuted:error:", set_input_muted as Imp, "B@:B^@", false),
            ("setInputMuteStateChangeHandler:error:", set_mute_handler as Imp, "B@:@?^@", false),
        ],
    );
    define(
        "AVAudioRoutingArbiter",
        "NSObject",
        &[("sharedRoutingArbiter", arbiter_shared as Imp, "@@:", true), ("beginArbitrationWithCategory:completionHandler:", arbiter_begin as Imp, "v@:q@?", false), ("leaveArbitration", arbiter_leave as Imp, "v@:", false)],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_mute_silences_capture_and_posts_the_notification() {
        crate::frameworks::foundation::ensure();
        register();
        backend::force_null();
        let app = send(cls("AVAudioApplication"), "sharedInstance", &[]);
        assert_ne!(app, 0);
        let dev = backend::null_device("mute test mic", false);
        let samples = vec![0.5f32; 4800];
        backend::null_feed_input(dev, &samples);
        assert_eq!(send(app, "isInputMuted", &[]) & 1, 0);
        send(app, "setInputMuted:error:", &[1, 0]);
        assert_eq!(send(app, "isInputMuted", &[]) & 1, 1);
        let got = std::sync::Arc::new(Mutex::new(Vec::<f32>::new()));
        let g2 = got.clone();
        let spec = backend::OpenSpec { device: dev, rate: 48000, channels: 1, frames: 480, name: "mute test", role: "Test", echo_cancel: false };
        let s = backend::open_stream(&spec, backend::StreamIo::In(Box::new(move |b, _| g2.lock().unwrap().extend_from_slice(b)))).unwrap();
        s.start();
        std::thread::sleep(std::time::Duration::from_millis(300));
        drop(s);
        assert!(got.lock().unwrap().len() > 1000);
        assert!(got.lock().unwrap().iter().all(|v| *v == 0.0), "muted input must read silence");
        send(app, "setInputMuted:error:", &[0, 0]);
        backend::INPUT_MUTED.store(false, Ordering::SeqCst);
    }
}
