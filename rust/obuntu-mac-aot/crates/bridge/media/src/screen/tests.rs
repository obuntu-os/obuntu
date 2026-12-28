//! With a desktop of the tests' own that lets apps see what a stream of the tests shows.

use super::*;
use crate::obj::lock;
use obuntu_abi_darwin::runloop;
use obuntu_abi_foundation::payload::subclass;
use obuntu_abi_foundation::support::*;
use obuntu_abi_objc::blocks::host_block;
use obuntu_bridge_audio::{cf, pw};
use obuntu_bridge_desktop::bus::{Bus, TestBus, Value};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

const W: u32 = 64;
const H: u32 = 32;
const PORTAL: &str = "/org/freedesktop/portal/desktop";

struct Desktop {
    _bus: TestBus,
    service: Arc<Bus>,
    /// What was asked, and by which name.
    asked: Mutex<Vec<(String, Vec<Value>)>>,
    /// All that were made: one that is still open is used again.
    sessions: Mutex<Vec<String>>,
    no: AtomicBool,
    node: AtomicU32,
}
fn desktop() -> &'static Desktop {
    static D: OnceLock<Desktop> = OnceLock::new();
    let mut first = false;
    let d = D.get_or_init(|| {
        first = true;
        obuntu_abi_foundation::init_foundation_classes();
        let mut syms = std::collections::HashMap::new();
        obuntu_bridge_cg::register_symbols(&mut syms);
        crate::register_symbols(&mut syms);
        let bus = TestBus::new();
        std::env::set_var("DBUS_SESSION_BUS_ADDRESS", &bus.1);
        let service = Bus::connect(&bus.1).unwrap();
        Desktop { _bus: bus, service, asked: Mutex::default(), sessions: Mutex::default(), no: AtomicBool::new(false), node: AtomicU32::new(0) }
    });
    if first {
        d.service.serve(PORTAL, |m| {
            let d = desktop();
            static N: AtomicU32 = AtomicU32::new(0);
            let number = N.fetch_add(1, Ordering::SeqCst);
            lock(&d.asked).push((m.member.clone(), m.body.clone()));
            if m.member == "Get" {
                let n = match m.body[1].text()? {
                    "AvailableSourceTypes" => 3,
                    "AvailableCursorModes" => 3,
                    _ => 5,
                };
                return Some(vec![Value::U32(n).variant()]);
            }
            let path = format!("{PORTAL}/request/t/{number}");
            let (how, what) = match m.member.as_str() {
                "CreateSession" => {
                    let session = format!("{PORTAL}/session/t/{number}");
                    lock(&d.sessions).push(session.clone());
                    (0, vec![("session_handle", session.as_str().into())])
                }
                "Start" if d.no.load(Ordering::SeqCst) => (1, vec![]),
                "Start" => {
                    let size = Value::Struct(vec![Value::I32(W as i32 / 2), Value::I32(H as i32 / 2)]);
                    let about = Value::table(vec![("size", size), ("source_type", Value::U32(1))]);
                    let stream = Value::Struct(vec![Value::U32(d.node.load(Ordering::SeqCst)), about]);
                    (0, vec![("streams", Value::Array("(ua{sv})".into(), vec![stream])), ("restore_token", "again".into())])
                }
                _ => (0, vec![]),
            };
            let (service, own) = (d.service.clone(), path.clone());
            let what = Value::table(what);
            // Sometimes the answer is there before the request's name.
            service.signal(&own, "org.freedesktop.portal.Request", "Response", vec![Value::U32(how), what]);
            Some(vec![Value::Path(path)])
        });
        assert!(d.service.own("org.freedesktop.portal.Desktop"));
    }
    d
}
fn turn() -> MutexGuard<'static, ()> {
    static T: Mutex<()> = Mutex::new(());
    T.lock().unwrap_or_else(|e| e.into_inner())
}
fn until<R>(what: &str, mut f: impl FnMut() -> Option<R>) -> R {
    let from = Instant::now();
    loop {
        runloop::cf_runloop_pump_once(runloop::cf_runloop_get_main());
        if let Some(r) = f() {
            return r;
        }
        assert!(from.elapsed() < Duration::from_secs(15), "still waits for {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}
/// A screen of red on the left and blue on the right, shown for as long as this lives.
struct Screen(Arc<AtomicBool>, Option<std::thread::JoinHandle<()>>);
impl Screen {
    fn new() -> Option<Screen> {
        pw::get()?;
        let s = pw::PwStream::video_source("obuntu-mac-test-screen", W, H, |b| {
            b.chunks_exact_mut(4).enumerate().for_each(|(i, p)| p.copy_from_slice(if i % (W as usize) < W as usize / 2 { &[0, 0, 255, 0] } else { &[255, 0, 0, 0] }));
        });
        let s = s.unwrap();
        assert_eq!(s.wait_connected(3000), pw::ST_PAUSED);
        desktop().node.store(s.node_id(), Ordering::SeqCst);
        let stop = Arc::new(AtomicBool::new(false));
        let own = stop.clone();
        let t = std::thread::spawn(move || {
            while !own.load(Ordering::SeqCst) {
                s.trigger();
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        Some(Screen(stop, Some(t)))
    }
}
impl Drop for Screen {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
        let _ = self.1.take().unwrap().join();
    }
}
/// The answer of a method with a block for `n` things at the end.
fn answer(n: usize, ask: impl FnOnce(Id)) -> Vec<Held> {
    let got: Arc<Mutex<Option<Vec<Held>>>> = Arc::default();
    let own = got.clone();
    let b = host_block(n, move |a| *lock(&own) = Some(a.iter().take(n).map(|&o| Held::new(o as Id)).collect()));
    ask(b);
    until("an answer", || lock(&got).take())
}

static SAMPLES: Mutex<Vec<usize>> = Mutex::new(Vec::new());
extern "C-unwind" fn heard_sample(_: Id, _: Sel, _: Id, sample: Id, kind: isize) {
    let to = if kind == 0 { &SAMPLES } else { &SOUNDS };
    lock(to).push(cf::retain(sample) as usize);
}
static SOUNDS: Mutex<Vec<usize>> = Mutex::new(Vec::new());
static CHOSEN: Mutex<Option<Held>> = Mutex::new(None);
static CANCELLED: AtomicBool = AtomicBool::new(false);
extern "C-unwind" fn heard_choice(_: Id, _: Sel, _: Id, filter: Id, _: Id) {
    *lock(&CHOSEN) = Some(Held::new(filter));
}
extern "C-unwind" fn heard_cancel(_: Id, _: Sel, _: Id, _: Id) {
    CANCELLED.store(true, Ordering::SeqCst);
}
fn listener() -> Id {
    static C: OnceLock<usize> = OnceLock::new();
    let c = *C.get_or_init(|| {
        let c = subclass("TestScreenListener", "NSObject");
        methods(c as Id, &[
            ("stream:didOutputSampleBuffer:ofType:", heard_sample as P),
            ("contentSharingPicker:didUpdateWithFilter:forStream:", heard_choice as P),
            ("contentSharingPicker:didCancelForStream:", heard_cancel as P),
        ]);
        c as usize
    });
    send(c as Id, "new", &[])
}
fn colours(image: cf::CFTypeRef, x: usize) -> [u8; 4] {
    assert!(crate::cv::lock_base(image, false));
    let (at, row) = (crate::cv::base(image, 0), crate::cv::bytes_per_row(image, 0));
    let y = crate::cv::height(image) / 2;
    let p = unsafe { std::slice::from_raw_parts(at.add(y * row + x * 4), 4) }.try_into().unwrap();
    crate::cv::unlock_base(image, false);
    p
}

#[test]
fn an_app_sees_the_screen_the_person_chooses() {
    let _turn = turn();
    let d = desktop();
    let Some(_screen) = Screen::new() else { return eprintln!("SKIP: PipeWire is not reachable") };
    let picker = send(class("SCContentSharingPicker"), "sharedPicker", &[]);
    let me = listener();
    send(picker, "addObserver:", &[me as usize]);
    send(picker, "setActive:", &[1]);
    lock(&d.asked).clear();
    send(picker, "presentPickerUsingContentStyle:", &[2]);
    let filter = until("the choice", || lock(&CHOSEN).take());
    // A screen, with the pointer, for as long as the app runs.
    let wanted = lock(&d.asked).iter().find(|a| a.0 == "SelectSources").unwrap().1[1].clone();
    let n = |k: &str| wanted.get(k).and_then(Value::number);
    assert_eq!((n("types"), n("cursor_mode"), n("persist_mode"), wanted.get("restore_token")), (Some(1), Some(2), Some(1), None));
    assert_eq!(asks_float(filter.get(), "pointPixelScale"), 2.0);

    let c = send(class("SCStreamConfiguration"), "new", &[]);
    send(c, "setWidth:", &[W as usize / 2]);
    send(c, "setHeight:", &[H as usize / 2]);
    send(c, "setCapturesAudio:", &[1]);
    send(c, "setExcludesCurrentProcessAudio:", &[1]);
    let stream = send(send(class("SCStream"), "alloc", &[]), "initWithFilter:configuration:delegate:", &[filter.get() as usize, c as usize, me as usize]);
    let mut e = NIL;
    assert!(asks_five(stream, "addStreamOutput:type:sampleHandlerQueue:error:", [me as usize, 0, 0, &mut e as *mut Id as usize]));
    // With its sound, but not the microphone, which is said.
    assert!(asks_five(stream, "addStreamOutput:type:sampleHandlerQueue:error:", [me as usize, 1, 0, &mut e as *mut Id as usize]));
    assert!(!asks_five(stream, "addStreamOutput:type:sampleHandlerQueue:error:", [me as usize, 2, 0, &mut e as *mut Id as usize]) && !e.is_null());
    assert!(answer(1, |b| { send(stream, "startCaptureWithCompletionHandler:", &[b as usize]); })[0].get().is_null());
    let s = until("a picture", || lock(&SAMPLES).pop()) as cf::CFTypeRef;
    let image = unsafe { crate::sample::CMSampleBufferGetImageBuffer(s) };
    assert_eq!((crate::cv::width(image), crate::cv::height(image)), (W as usize / 2, H as usize / 2));
    assert_eq!((colours(image, 4), colours(image, 27)), ([0, 0, 255, 255], [255, 0, 0, 255]));
    let about = cf::arr_get(unsafe { crate::sample::CMSampleBufferGetSampleAttachmentsArray(s, 0) }, 0);
    assert_eq!(cf::num_as_i64(cf::dict_get_text(about, "SCStreamUpdateFrameStatus")), Some(0));
    assert_eq!(cf::num_as_f64(cf::dict_get_text(about, "SCStreamUpdateFrameContentScale")), Some(0.5));
    // Twenty milliseconds of sound, or of silence, each time.
    let sound = until("the sound", || lock(&SOUNDS).pop()) as cf::CFTypeRef;
    assert_eq!(unsafe { crate::sample::CMSampleBufferGetNumSamples(sound) }, 960);
    // Another size, and the other half of it.
    send(c, "setPixelFormat:", &[crate::cv::PF_NV12_VIDEO as usize]);
    answer(1, |b| { send(stream, "updateConfiguration:completionHandler:", &[c as usize, b as usize]); });
    until("a picture in two parts", || {
        let s = lock(&SAMPLES).pop()? as cf::CFTypeRef;
        (crate::cv::plane_count(unsafe { crate::sample::CMSampleBufferGetImageBuffer(s) }) == 2).then_some(())
    });
    assert!(answer(1, |b| { send(stream, "stopCaptureWithCompletionHandler:", &[b as usize]); })[0].get().is_null());
    assert!(!answer(1, |b| { send(stream, "stopCaptureWithCompletionHandler:", &[b as usize]); })[0].get().is_null());

    // The person says no.
    d.no.store(true, Ordering::SeqCst);
    send(picker, "present", &[]);
    until("the no", || CANCELLED.swap(false, Ordering::SeqCst).then_some(()));
    d.no.store(false, Ordering::SeqCst);
    send(picker, "removeObserver:", &[me as usize]);
}
fn asks_five(o: Id, m: &str, a: [usize; 4]) -> bool {
    send(o, m, &a) as usize & 0xff != 0
}
fn asks_float(o: Id, m: &str) -> f32 {
    let sel = obuntu_abi_objc::selector::intern_sel(m);
    let f = obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(o), sel);
    let f: extern "C-unwind" fn(Id, Sel) -> f32 = unsafe { std::mem::transmute(f) };
    f(o, sel)
}

#[test]
fn a_no_is_not_asked_about_again_at_once_and_a_yes_is_kept() {
    let _turn = turn();
    let d = desktop();
    let Some(_screen) = Screen::new() else { return eprintln!("SKIP: PipeWire is not reachable") };
    let starts = || lock(&d.asked).iter().filter(|a| a.0 == "Start").count();
    let wish = source::Wish::Display(77);
    let find = || {
        let (tell, hear) = std::sync::mpsc::channel();
        source::find(wish, false, Box::new(move |r| tell.send(r).unwrap()));
        hear.recv_timeout(Duration::from_secs(10)).unwrap()
    };
    let before = starts();
    d.no.store(true, Ordering::SeqCst);
    assert_eq!(find().err(), Some(portal::Refused::ByPerson));
    d.no.store(false, Ordering::SeqCst);
    assert_eq!(find().err(), Some(portal::Refused::ByPerson));
    assert_eq!(starts() - before, 1);

    let wish = source::Wish::Display(78);
    let find = || {
        let (tell, hear) = std::sync::mpsc::channel();
        source::find(wish, false, Box::new(move |r| tell.send(r).unwrap()));
        hear.recv_timeout(Duration::from_secs(10)).unwrap()
    };
    // The first picture only asks; the next is there.
    let _ = source::still(wish);
    let s = find().ok().unwrap();
    assert!(Arc::ptr_eq(&s, &find().ok().unwrap()));
    assert_eq!(starts() - before, 2);
    let p = source::still(wish).unwrap();
    let image = compose::image(&p, obuntu_bridge_cg::CGRect::new(W as f64 / 4.0, 0.0, 8.0, 8.0), None, 2.0);
    let image = unsafe { Box::from_raw(image as *mut obuntu_bridge_cg::CGImage) };
    assert_eq!((image.width, image.height, &image.rgba[..4]), (16, 16, &[0, 0, 255, 255][..]));
}

#[test]
fn an_app_is_told_of_the_displays_and_its_own_windows() {
    let _turn = turn();
    desktop();
    let got = answer(2, |b| { send(class("SCShareableContent"), "getShareableContentWithCompletionHandler:", &[b as usize]); });
    let displays = list(send(got[0].get(), "displays", &[]));
    assert!(got[1].get().is_null() && displays.len() == obuntu_bridge_wayland::displays().len());
    let f = send(send(class("SCContentFilter"), "alloc", &[]), "initWithDisplay:excludingWindows:", &[displays[0] as usize, 0]);
    assert_eq!(send(f, "style", &[]) as usize, 2);
    assert!(list(send(got[0].get(), "windows", &[])).is_empty());
}

static ENDED: AtomicBool = AtomicBool::new(false);
extern "C-unwind" fn heard_end(_: Id, _: Sel, _: Id, e: Id) {
    assert_eq!(send(e, "code", &[]) as isize, -3817);
    ENDED.store(true, Ordering::SeqCst);
}
#[test]
fn an_app_hears_when_the_person_ends_it() {
    let _turn = turn();
    let d = desktop();
    let Some(_screen) = Screen::new() else { return eprintln!("SKIP: PipeWire is not reachable") };
    let c = subclass("TestScreenDelegate", "NSObject");
    methods(c as Id, &[("stream:didStopWithError:", heard_end as P)]);
    let me = send(c as Id, "new", &[]);
    let got = answer(2, |b| { send(class("SCShareableContent"), "getShareableContentWithCompletionHandler:", &[b as usize]); });
    let display = list(send(got[0].get(), "displays", &[]))[0];
    let f = send(send(class("SCContentFilter"), "alloc", &[]), "initWithDisplay:excludingWindows:", &[display as usize, 0]);
    let stream = send(send(class("SCStream"), "alloc", &[]), "initWithFilter:configuration:delegate:", &[f as usize, 0, me as usize]);
    assert!(answer(1, |b| { send(stream, "startCaptureWithCompletionHandler:", &[b as usize]); })[0].get().is_null());
    // The stream may be of a session an earlier test began, so all there were end.
    for session in lock(&d.sessions).drain(..) {
        d.service.signal(&session, "org.freedesktop.portal.Session", "Closed", vec![]);
    }
    until("the end", || ENDED.load(Ordering::SeqCst).then_some(()));
}

#[test]
fn the_older_functions_show_a_display_too() {
    let _turn = turn();
    desktop();
    let Some(_screen) = Screen::new() else { return eprintln!("SKIP: PipeWire is not reachable") };
    let mut syms = std::collections::HashMap::new();
    quartz::register(&mut syms);
    let create: extern "C" fn(u32, usize, usize, u32, Id, Id) -> Id = unsafe { std::mem::transmute(syms["_CGDisplayStreamCreate"]) };
    let [start, stop]: [extern "C" fn(Id) -> i32; 2] = ["_CGDisplayStreamStart", "_CGDisplayStreamStop"].map(|n| unsafe { std::mem::transmute(syms[n]) });
    let rects: extern "C" fn(Id, i32, *mut usize) -> *const obuntu_bridge_cg::CGRect = unsafe { std::mem::transmute(syms["_CGDisplayStreamUpdateGetRects"]) };
    let seen: Arc<Mutex<Vec<u64>>> = Arc::default();
    let own = seen.clone();
    // The block has four arguments; the last is the update.
    let block = obuntu_abi_objc::blocks::host_block(3, move |a| {
        if a[0] == 0 && a[2] != 0 {
            assert_eq!(send(a[2] as Id, "width", &[]) as usize, 16);
        }
        lock(&own).push(a[0]);
    });
    assert!(create(9999, 16, 8, crate::cv::PF_BGRA, NIL, block).is_null());
    let s = create(1, 16, 8, crate::cv::PF_BGRA, NIL, block);
    assert_eq!(start(s), 0);
    until("a picture", || lock(&seen).contains(&0).then_some(()));
    stop(s);
    until("the last", || lock(&seen).contains(&3).then_some(()));
    let mut n = 9;
    assert!(rects(NIL, 0, &mut n).is_null() && n == 0);
}
