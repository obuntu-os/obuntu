//! `AVAudioApplication` (microphone permission and input mute) and `AVAudioRoutingArbiter`.

use super::privacy::{self, Kind};
use super::util::*;
use obuntu_bridge_audio::types::fourcc;
use obuntu_bridge_audio::{backend, pw};
use std::sync::atomic::Ordering;
use std::sync::Mutex;

static APP: Mutex<u64> = Mutex::new(0);
static MUTE_HANDLER: Mutex<Option<Block>> = Mutex::new(None);
/// Mute switch of the default microphone when it was last seen.
static SYSTEM_MUTE: Mutex<Option<bool>> = Mutex::new(None);

extern "C" fn shared(cls: u64, _s: u64) -> u64 {
    singleton(&APP, cls)
}
extern "C" fn record_permission(_this: u64, _s: u64) -> u64 {
    match privacy::status(Kind::Microphone) {
        privacy::AUTHORIZED => fourcc(b"grnt") as u64,
        privacy::DENIED => fourcc(b"deny") as u64,
        _ => fourcc(b"undt") as u64,
    }
}
extern "C" fn request_permission(_cls: u64, _s: u64, handler: u64) {
    let handler = Block::copy(handler);
    std::thread::spawn(move || {
        attach_thread();
        handler.call(&[privacy::request(Kind::Microphone) as u64]);
    });
}
extern "C" fn is_input_muted(_this: u64, _s: u64) -> u64 {
    backend::INPUT_MUTED.load(Ordering::SeqCst) as u64
}
fn mute_input(muted: bool) {
    backend::INPUT_MUTED.store(muted, Ordering::SeqCst);
    let app = singleton(&APP, class("AVAudioApplication"));
    notify("AVAudioApplicationInputMuteStateChangeNotification", app, dict(&[("AVAudioApplicationMuteStateKey", boolean(muted))]));
}
extern "C" fn set_input_muted(_this: u64, _s: u64, muted: u64, _err: u64) -> u64 {
    mute_input(muted & 0xff != 0);
    1
}
/// The handler is asked when the system wants the input muted: here, when the default
/// microphone's mute switch changes. Returning YES applies the new state to the app.
extern "C" fn set_mute_handler(_this: u64, _s: u64, handler: u64, _err: u64) -> u64 {
    *lock(&MUTE_HANDLER) = (handler != 0).then(|| Block::copy(handler));
    *lock(&SYSTEM_MUTE) = backend::device(backend::default_input()).map(|d| d.mute);
    pw::set_change_hook(on_change);
    1
}
fn on_change(c: pw::Change) {
    let pw::Change::Volume(node) = c else { return };
    let Some(d) = backend::device(backend::default_input()).filter(|d| d.node_id == node) else { return };
    if lock(&SYSTEM_MUTE).replace(d.mute) == Some(d.mute) {
        return;
    }
    let handler = lock(&MUTE_HANDLER).clone();
    if let Some(h) = handler {
        attach_thread();
        if h.call(&[d.mute as u64]) & 0xff != 0 {
            mute_input(d.mute);
        }
    }
}

static ARBITER: Mutex<u64> = Mutex::new(0);
extern "C" fn arbiter(cls: u64, _s: u64) -> u64 {
    singleton(&ARBITER, cls)
}
/// Arbitration decides which of a user's Apple devices a headset follows. With one computer
/// the app has the audio route already: it is granted without a change of the default device.
extern "C" fn arbiter_begin(_this: u64, _s: u64, _category: i64, handler: u64) {
    let handler = Block::copy(handler);
    run_on(0, move || {
        handler.call(&[0, 0]);
    });
}
extern "C" fn arbiter_leave(_this: u64, _s: u64) {}

pub fn register() {
    define(
        "AVAudioApplication",
        "NSObject",
        &[("sharedInstance", shared as Imp), ("requestRecordPermissionWithCompletionHandler:", request_permission as Imp)],
        &[
            ("recordPermission", record_permission as Imp),
            ("isInputMuted", is_input_muted as Imp),
            ("setInputMuted:error:", set_input_muted as Imp),
            ("setInputMuteStateChangeHandler:error:", set_mute_handler as Imp),
        ],
    );
    define(
        "AVAudioRoutingArbiter",
        "NSObject",
        &[("sharedRoutingArbiter", arbiter as Imp)],
        &[("beginArbitrationWithCategory:completionHandler:", arbiter_begin as Imp), ("leaveArbitration", arbiter_leave as Imp)],
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use obuntu_abi_objc::blocks::host_block;
    use std::sync::Arc;
    use std::time::Duration;

    #[test]
    fn muting_the_app_silences_its_capture() {
        crate::tests::syms();
        backend::force_null();
        let app = send(class("AVAudioApplication"), "sharedInstance", &[]);
        assert_eq!(app, send(class("AVAudioApplication"), "sharedInstance", &[]));
        let dev = backend::null_device("mute test mic", false);
        backend::null_feed_input(dev, &[0.5; 48000]);
        let got = Arc::new(Mutex::new(Vec::<f32>::new()));
        let sink = got.clone();
        send(app, "setInputMuted:error:", &[1, 0]);
        assert_eq!(send(app, "isInputMuted", &[]), 1);
        let spec = backend::OpenSpec { device: dev, rate: 48000, channels: 1, frames: 480, name: "mute test", role: "Test", echo_cancel: false };
        let s = backend::open_stream(&spec, backend::StreamIo::In(Box::new(move |b, _| lock(&sink).extend_from_slice(b)))).unwrap();
        s.start();
        while lock(&got).len() < 2000 {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(lock(&got).iter().all(|v| *v == 0.0));
        send(app, "setInputMuted:error:", &[0, 0]);
        let muted_until = lock(&got).len();
        while lock(&got).len() < muted_until + 4000 {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(*lock(&got).last().unwrap(), 0.5);
    }

    #[test]
    fn permission_follows_the_users_answer() {
        crate::tests::syms();
        let app = send(class("AVAudioApplication"), "sharedInstance", &[]);
        let _g = super::super::privacy::tests::answers(&[(Kind::Microphone, true)]);
        assert_eq!(send(app, "recordPermission", &[]) as u32, fourcc(b"grnt"));
        let (tx, rx) = std::sync::mpsc::channel();
        let tx = Mutex::new(tx);
        let block = host_block(1, move |a| lock(&tx).send(a[0]).unwrap());
        send(class("AVAudioApplication"), "requestRecordPermissionWithCompletionHandler:", &[block as u64]);
        assert_eq!(rx.recv_timeout(Duration::from_secs(20)), Ok(1));
        release_block(block as u64);
    }
}
