use super::bus::{Bus, TestBus, Value};
use super::*;
use obuntu_abi_darwin::runloop;
use obuntu_abi_foundation::payload::subclass;
use obuntu_abi_objc::blocks::host_block;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// A bus for the tests alone, and what was asked of the notification service on it.
struct Desktop {
    _bus: TestBus,
    service: Arc<Bus>,
    asked: Arc<Mutex<Vec<(String, Vec<Value>)>>>,
}
fn desktop() -> &'static Desktop {
    static D: OnceLock<Desktop> = OnceLock::new();
    D.get_or_init(|| {
        obuntu_abi_foundation::init_foundation_classes();
        register_symbols(&mut HashMap::new());
        let bus = TestBus::new();
        std::env::set_var("DBUS_SESSION_BUS_ADDRESS", &bus.1);
        let cache = std::env::temp_dir().join("obuntu-desktop-test");
        std::env::set_var("XDG_CACHE_HOME", cache);
        let service = Bus::connect(&bus.1).unwrap();
        // Before anything asks for it, or the bus would start the real one.
        assert!(service.own("org.freedesktop.portal.Desktop"));
        let asked = Arc::new(Mutex::new(Vec::new()));
        let heard = asked.clone();
        let count = Mutex::new(0u32);
        service.serve("/org/freedesktop/Notifications", move |m| {
            heard.lock().unwrap().push((m.member.clone(), m.body.clone()));
            Some(match m.member.as_str() {
                "GetCapabilities" => vec![Value::strings(&["body", "body-markup", "actions", "inline-reply"])],
                "Notify" => {
                    let mut n = count.lock().unwrap();
                    *n += 1;
                    let given = m.body[1].number().unwrap() as u32;
                    vec![Value::U32(if given != 0 { given } else { *n })]
                }
                _ => vec![],
            })
        });
        assert!(service.own("org.freedesktop.Notifications"));
        Desktop { _bus: bus, service, asked }
    })
}
/// The tests share a main thread's run loop, so they take turns.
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
        assert!(from.elapsed() < Duration::from_secs(10), "still waits for {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}
impl Desktop {
    fn next(&self, member: &str) -> Vec<Value> {
        until(member, || {
            let mut a = self.asked.lock().unwrap();
            let at = a.iter().position(|m| m.0 == member)?;
            Some(a.remove(at).1)
        })
    }
    fn signal(&self, member: &str, body: Vec<Value>) {
        self.service.signal("/org/freedesktop/Notifications", "org.freedesktop.Notifications", member, body);
    }
}
static HEARD: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// What an app's part heard of one thing; the others' tests leave theirs.
fn heard_of(what: &str) -> Option<String> {
    let mut h = HEARD.lock().unwrap();
    let at = h.iter().position(|t| t.contains(what))?;
    Some(h.remove(at))
}
extern "C-unwind" fn on_response(_: Id, _: Sel, _: Id, r: Id, done: Id) {
    let request = send(send(r, "notification", &[]), "request", &[]);
    let field = |o: Id, k: &str| string(send(o, k, &[])).unwrap_or_default();
    let written = if responds(r, "userText") { field(r, "userText") } else { String::new() };
    HEARD.lock().unwrap().push(format!("{} {} {written}", field(request, "identifier"), field(r, "actionIdentifier")));
    call(done, &[]);
}

#[test]
fn a_notification_is_shown_and_its_answer_heard() {
    let _turn = turn();
    let d = desktop();
    let new = |c: &str| objc_autorelease(send(class(c), "new", &[]));
    let center = send(class("UNUserNotificationCenter"), "currentNotificationCenter", &[]);
    let delegate = subclass("TestNotificationDelegate", "NSObject");
    methods(delegate, &[("userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:", on_response as P)]);
    let delegate = Held::new(objc_autorelease(send(delegate, "new", &[])));
    send(center, "setDelegate:", &[delegate.get() as usize]);

    let granted = Arc::new(Mutex::new(None));
    let g = granted.clone();
    send(center, "requestAuthorizationWithOptions:completionHandler:", &[7, host_block(2, move |a| *g.lock().unwrap() = Some((a[0], a[1]))) as usize]);
    assert_eq!(until("leave", || *granted.lock().unwrap()), (1, 0));

    let open = send(class("UNNotificationAction"), "actionWithIdentifier:title:options:", &[text("open") as usize, text("Open it") as usize, 0]);
    let categories = class("UNTextInputNotificationAction");
    let make: extern "C-unwind" fn(Id, Sel, Id, Id, usize, Id, Id) -> Id = {
        let sel = obuntu_abi_objc::selector::intern_sel("actionWithIdentifier:title:options:textInputButtonTitle:textInputPlaceholder:");
        let f = obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(categories), sel);
        unsafe { std::mem::transmute(f) }
    };
    let reply = make(categories, std::ptr::null(), text("say"), text("Reply"), 0, text("Send"), text("Message"));
    let category = send(class("UNNotificationCategory"), "categoryWithIdentifier:actions:intentIdentifiers:options:", &[text("chat") as usize, array(vec![open, reply]) as usize, 0, 1]);
    send(center, "setNotificationCategories:", &[send(class("NSSet"), "setWithObject:", &[category as usize]) as usize]);

    let content = new("UNMutableNotificationContent");
    assert_eq!(string(send(content, "subtitle", &[])).as_deref(), Some(""));
    send(content, "setTitle:", &[text("Tom & Ann") as usize]);
    send(content, "setBody:", &[text("a < b") as usize]);
    send(content, "setCategoryIdentifier:", &[text("chat") as usize]);
    let ask = |id: &str, trigger: Id| send(class("UNNotificationRequest"), "requestWithIdentifier:content:trigger:", &[text(id) as usize, content as usize, trigger as usize]);
    send(center, "addNotificationRequest:withCompletionHandler:", &[ask("one", NIL) as usize, 0]);
    let n = d.next("Notify");
    assert_eq!((n[3].text(), n[4].text()), (Some("Tom & Ann"), Some("a &lt; b")));
    assert_eq!(n[5], Value::strings(&["default", "", "open", "Open it", "inline-reply", "Reply"]));
    let delivered = || {
        let found = Arc::new(Mutex::new(None));
        let f = found.clone();
        send(center, "getDeliveredNotificationsWithCompletionHandler:", &[host_block(1, move |a| *f.lock().unwrap() = Some(list(a[0] as Id).len())) as usize]);
        until("what was said", || *found.lock().unwrap())
    };
    assert_eq!(delivered(), 1);

    // Said again it takes the place of the first.
    send(content, "setBody:", &[text("c") as usize]);
    send(center, "addNotificationRequest:withCompletionHandler:", &[ask("one", NIL) as usize, 0]);
    let again = d.next("Notify");
    let number = again[1].number().unwrap();
    assert!(number > 0);
    assert_eq!(delivered(), 1);
    d.signal("ActionInvoked", vec![Value::U32(number as u32), "open".into()]);
    assert_eq!(until("the answer", || heard_of("one ")), "one open ");
    assert_eq!(delivered(), 0);

    let soon = {
        let sel = obuntu_abi_objc::selector::intern_sel("triggerWithTimeInterval:repeats:");
        let c = class("UNTimeIntervalNotificationTrigger");
        let f: extern "C-unwind" fn(Id, Sel, f64, bool) -> Id = unsafe { std::mem::transmute(obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(c), sel)) };
        f(c, sel, 0.05, false)
    };
    let from = Instant::now();
    send(center, "addNotificationRequest:withCompletionHandler:", &[ask("two", soon) as usize, 0]);
    send(center, "addNotificationRequest:withCompletionHandler:", &[ask("never", soon) as usize, 0]);
    send(center, "removePendingNotificationRequestsWithIdentifiers:", &[array(vec![text("never")]) as usize]);
    d.next("Notify");
    assert!(from.elapsed() >= Duration::from_millis(50));
    assert_eq!(delivered(), 1);
    (1..9).for_each(|i| d.signal("NotificationReplied", vec![Value::U32(i), "hello".into()]));
    assert_eq!(until("what was written", || heard_of("two ")), "two say hello");

    send(center, "addNotificationRequest:withCompletionHandler:", &[ask("three", NIL) as usize, 0]);
    d.next("Notify");
    assert_eq!(delivered(), 1);
    send(center, "removeAllDeliveredNotifications", &[]);
    d.next("CloseNotification");
    assert_eq!(delivered(), 0);
}

#[test]
fn older_notifications_are_shown_too() {
    extern "C-unwind" fn activated(_: Id, _: Sel, _: Id, n: Id) {
        HEARD.lock().unwrap().push(format!("{} {}", string(send(n, "identifier", &[])).unwrap_or_default(), send(n, "activationType", &[]) as usize));
    }
    let _turn = turn();
    let d = desktop();
    let center = send(class("NSUserNotificationCenter"), "defaultUserNotificationCenter", &[]);
    let delegate = subclass("TestOldNotificationDelegate", "NSObject");
    methods(delegate, &[("userNotificationCenter:didActivateNotification:", activated as P)]);
    let delegate = Held::new(objc_autorelease(send(delegate, "new", &[])));
    send(center, "setDelegate:", &[delegate.get() as usize]);
    let n = objc_autorelease(send(class("NSUserNotification"), "new", &[]));
    for (m, t) in [("setTitle:", "Song"), ("setSubtitle:", "Singer"), ("setInformativeText:", "Album"), ("setIdentifier:", "old"), ("setActionButtonTitle:", "Skip")] {
        send(n, m, &[text(t) as usize]);
    }
    send(center, "deliverNotification:", &[n as usize]);
    let said = d.next("Notify");
    assert_eq!((said[3].text(), said[4].text()), (Some("Song"), Some("Singer\nAlbum")));
    assert_eq!(said[5], Value::strings(&["default", "", "action", "Skip"]));
    until("it to be kept", || (list(send(center, "deliveredNotifications", &[])).len() == 1).then_some(()));
    assert!(asks(n, "isPresented", &[]));
    // Which number it has depends on the other test, so all of them are answered.
    (1..9).for_each(|i| d.signal("ActionInvoked", vec![Value::U32(i), "action".into()]));
    assert_eq!(until("the button", || heard_of("old ")), "old 2");
    send(center, "removeDeliveredNotification:", &[n as usize]);
    d.next("CloseNotification");
}

#[test]
fn what_is_playing_is_told_and_keys_are_heard() {
    let _turn = turn();
    let d = desktop();
    let bus = &d.service;
    let commands = send(class("MPRemoteCommandCenter"), "sharedCommandCenter", &[]);
    let on = |name: &'static str| {
        let block = host_block(1, move |a| {
            let e = a[0] as Id;
            let at = if responds(e, "positionTime") { asks_real(e, "positionTime") } else { 0.0 };
            HEARD.lock().unwrap().push(format!("{name} {at}"));
        });
        send(send(commands, name, &[]), "addTargetWithHandler:", &[block as usize])
    };
    on("nextTrackCommand");
    on("playCommand");
    on("changePlaybackPositionCommand");
    let pause = on("pauseCommand");

    let info = send(class("NSMutableDictionary"), "dictionary", &[]);
    let real = |n: f64| objc_autorelease(obuntu_abi_foundation::values::nsnumber_double(n));
    let put = |k: &str, v: Id| send(info, "setObject:forKey:", &[v as usize, text(k) as usize]);
    put("title", text("Tune"));
    put("artist", text("Band"));
    put("playbackDuration", real(200.0));
    put("MPNowPlayingInfoPropertyElapsedPlaybackTime", real(10.0));
    let center = send(class("MPNowPlayingInfoCenter"), "defaultCenter", &[]);
    send(center, "setNowPlayingInfo:", &[info as usize]);

    let player = until("the player", || {
        let names = bus.call("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "ListNames", vec![]).ok()?;
        names[0].items().iter().find_map(|n| n.text().filter(|n| n.starts_with("org.mpris.MediaPlayer2.")).map(str::to_owned))
    });
    const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
    let all = || bus.call(&player, "/org/mpris/MediaPlayer2", "org.freedesktop.DBus.Properties", "GetAll", vec![PLAYER.into()]).unwrap().remove(0);
    let v = all();
    let song = v.get("Metadata").unwrap();
    assert_eq!((song.get("xesam:title").unwrap().text(), song.get("xesam:artist").unwrap()), (Some("Tune"), &Value::strings(&["Band"])));
    assert_eq!(song.get("mpris:length").unwrap().number(), Some(200_000_000));
    assert_eq!(v.get("PlaybackStatus").unwrap().text(), Some("Playing"));
    let at = v.get("Position").unwrap().number().unwrap();
    assert!((10_000_000..12_000_000).contains(&at), "{at}");
    let can = |k: &str| all().get(k) == Some(&Value::Bool(true));
    assert!(can("CanGoNext") && can("CanPause") && can("CanSeek") && !can("CanGoPrevious"));

    let press = |m: &str, body| bus.call(&player, "/org/mpris/MediaPlayer2", PLAYER, m, body).map(drop);
    press("Next", vec![]).unwrap();
    assert_eq!(until("the key", || heard_of("nextTrackCommand")), "nextTrackCommand 0");
    press("PlayPause", vec![]).unwrap();
    assert_eq!(until("the key", || heard_of("pauseCommand")), "pauseCommand 0");
    let track = song.get("mpris:trackid").unwrap().clone();
    press("SetPosition", vec![track, Value::I64(42_500_000)]).unwrap();
    assert_eq!(until("the place", || heard_of("changePlaybackPositionCommand")), "changePlaybackPositionCommand 42.5");
    press("SetPosition", vec![Value::Path("/an/older/one".into()), Value::I64(1)]).unwrap();
    assert!(press("Fly", vec![]).is_err());

    // Changes are told.
    let (tell, told) = std::sync::mpsc::channel();
    let tell = Mutex::new(tell);
    bus.hear("org.freedesktop.DBus.Properties", move |m| {
        let _ = tell.lock().unwrap().send(m.body[1].clone());
    }).unwrap();
    const PAUSED: usize = 2;
    send(center, "setPlaybackState:", &[PAUSED]);
    let change = until("the change", || told.try_recv().ok());
    assert_eq!(change.get("PlaybackStatus").unwrap().text(), Some("Paused"));
    press("PlayPause", vec![]).unwrap();
    assert_eq!(until("the key", || heard_of("playCommand")), "playCommand 0");
    send(send(commands, "pauseCommand", &[]), "removeTarget:", &[pause as usize]);
    until("one less", || (!can("CanPause")).then_some(()));

    send(center, "setNowPlayingInfo:", &[0]);
    until("the player to go", || {
        let there = bus.call("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "NameHasOwner", vec![player.as_str().into()]).unwrap();
        (there[0] == Value::Bool(false)).then_some(())
    });
    assert!(heard_of("Command").is_none());
}

#[test]
fn apps_hear_each_other_and_the_desktop() {
    let _turn = turn();
    let d = desktop();
    let center = send(class("NSDistributedNotificationCenter"), "defaultCenter", &[]);
    let heard = Arc::new(Mutex::new(Vec::new()));
    for name in ["TestHello", "AppleInterfaceThemeChangedNotification", "com.apple.screenIsLocked", "com.apple.screenIsUnlocked"] {
        let own = heard.clone();
        let b = host_block(1, move |a| {
            let n = a[0] as Id;
            own.lock().unwrap().push((string(send(n, "name", &[])).unwrap(), string(send(send(n, "userInfo", &[]), "objectForKey:", &[text("k") as usize]))));
        });
        send(center, "addObserverForName:object:queue:usingBlock:", &[text(name) as usize, 0, 0, b as usize]);
    }
    // It listens a little later.
    std::thread::sleep(Duration::from_millis(300));
    const BETWEEN: &str = "org.obuntu.mac.Between";
    let list = "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>k</key><string>v</string></dict></plist>";
    d.service.signal("/x", BETWEEN, "Notification", vec!["TestHello".into(), Value::strings(&[]), Value::strings(&[list]), Value::U32(1)]);
    until("another app", || heard.lock().unwrap().contains(&("TestHello".into(), Some("v".into()))).then_some(()));
    d.service.signal("/y", "org.freedesktop.portal.Settings", "SettingChanged", vec!["org.freedesktop.appearance".into(), "color-scheme".into(), Value::U32(1).variant()]);
    until("the theme", || heard.lock().unwrap().iter().any(|h| h.0.starts_with("AppleInterfaceTheme")).then_some(()));
    for (on, name) in [(true, "com.apple.screenIsLocked"), (false, "com.apple.screenIsUnlocked")] {
        d.service.signal("/z", "org.freedesktop.ScreenSaver", "ActiveChanged", vec![Value::Bool(on)]);
        until(name, || heard.lock().unwrap().iter().any(|h| h.0 == name).then_some(()));
    }
    // What is said here is heard here once, and by others.
    let theirs = Arc::new(Mutex::new(Vec::new()));
    let own = theirs.clone();
    d.service.hear(BETWEEN, move |m| own.lock().unwrap().push(m.body[0].text().unwrap().to_owned())).unwrap();
    heard.lock().unwrap().clear();
    send(center, "postNotificationName:object:", &[text("TestHello") as usize, 0]);
    until("the others", || theirs.lock().unwrap().contains(&"TestHello".to_owned()).then_some(()));
    std::thread::sleep(Duration::from_millis(50));
    until("this app", || (!heard.lock().unwrap().is_empty()).then_some(()));
    assert_eq!(heard.lock().unwrap().len(), 1);
}

#[test]
fn a_key_works_whichever_app_is_in_front() {
    let _turn = turn();
    let d = desktop();
    const PORTAL: &str = "/org/freedesktop/portal/desktop";
    let asked = Arc::new(Mutex::new(Vec::new()));
    let (heard, service) = (asked.clone(), d.service.clone());
    d.service.serve(PORTAL, move |m| {
        if m.interface != "org.freedesktop.portal.GlobalShortcuts" {
            return None;
        }
        let n = {
            let mut a = heard.lock().unwrap();
            a.push((m.member.clone(), m.body.clone()));
            a.len()
        };
        let path = format!("{PORTAL}/request/{n}");
        let what = if m.member == "CreateSession" { vec![("session_handle", format!("{PORTAL}/session/{n}").as_str().into())] } else { vec![] };
        service.signal(&path, "org.freedesktop.portal.Request", "Response", vec![Value::U32(0), Value::table(what)]);
        Some(vec![Value::Path(path)])
    });
    assert!(d.service.own("org.freedesktop.portal.Desktop"));
    let press = |what: &str, session: &str| {
        let bound = asked.lock().unwrap().iter().find(|a| a.0 == "BindShortcuts").unwrap().1.clone();
        let key = &bound[1].items()[0].items();
        assert_eq!(key[1].get("preferred_trigger").and_then(Value::text), Some("CTRL+SHIFT+space"));
        let id = key[0].text().unwrap();
        d.service.signal(PORTAL, "org.freedesktop.portal.GlobalShortcuts", what, vec![Value::Path(session.into()), id.into(), Value::U64(1), Value::table(vec![])]);
    };
    shortcuts::tests::try_it(|what, f| until(what, || f().then_some(())), press);
    d.service.give_up("org.freedesktop.portal.Desktop");
}

#[test]
fn a_mail_is_written_with_what_is_shared() {
    let _turn = turn();
    let d = desktop();
    const PORTAL: &str = "/org/freedesktop/portal/desktop";
    let asked = Arc::new(Mutex::new(Vec::new()));
    let (heard, service) = (asked.clone(), d.service.clone());
    d.service.serve(PORTAL, move |m| {
        heard.lock().unwrap().push((m.member.clone(), m.body.clone()));
        let path = format!("{PORTAL}/request/mail");
        service.signal(&path, "org.freedesktop.portal.Request", "Response", vec![Value::U32(0), Value::table(vec![])]);
        Some(vec![Value::Path(path)])
    });
    assert!(d.service.own("org.freedesktop.portal.Desktop"));
    let s = send(class("NSSharingService"), "sharingServiceNamed:", &[text("com.apple.share.Mail.compose") as usize]);
    send(s, "setSubject:", &[text("Hello") as usize]);
    send(s, "setRecipients:", &[array(vec![text("a@example.org")]) as usize]);
    send(s, "performWithItems:", &[array(vec![text("One"), text("Two")]) as usize]);
    let (member, body) = until("the mail", || asked.lock().unwrap().pop());
    let said = |k: &str| body[1].get(k).and_then(Value::text).map(str::to_owned);
    assert_eq!((member.as_str(), said("subject").as_deref(), said("body").as_deref()), ("ComposeEmail", Some("Hello"), Some("One\nTwo")));
    d.service.give_up("org.freedesktop.portal.Desktop");
}

/// Asks an item or a menu as a bar does.
fn bar_asks(d: &Desktop, path: &str, interface: &str, member: &str, body: Vec<Value>) -> Vec<Value> {
    let name = d.service.call("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "GetNameOwner", vec![BAR_KNOWS.lock().unwrap().as_str().into()]);
    let to = name.map(|n| n[0].text().unwrap().to_owned()).unwrap_or_else(|_| BAR_KNOWS.lock().unwrap().clone());
    let (path, interface, member, bus) = (path.to_owned(), interface.to_owned(), member.to_owned(), d.service.clone());
    let answer = std::thread::spawn(move || bus.call(&to, &path, &interface, &member, body));
    until("the item's answer", || answer.is_finished().then_some(()));
    answer.join().unwrap().unwrap()
}
static BAR_KNOWS: Mutex<String> = Mutex::new(String::new());
static PRESSED: Mutex<Vec<String>> = Mutex::new(Vec::new());
extern "C-unwind" fn pressed(_: Id, _: Sel, from: Id) {
    let said = if is_a(from, "NSMenuItem") { string(send(from, "title", &[])).unwrap() } else { "the button".into() };
    PRESSED.lock().unwrap().push(said);
}
#[test]
fn an_item_on_the_bar_is_seen_pressed_and_has_its_menu() {
    let _turn = turn();
    let d = desktop();
    // The bar: it is told of items by who sends that and where they are.
    let told = Arc::new(Mutex::new(Vec::new()));
    let heard = told.clone();
    d.service.serve("/StatusNotifierWatcher", move |m| {
        *BAR_KNOWS.lock().unwrap() = m.sender.clone();
        heard.lock().unwrap().push(m.body[0].text()?.to_owned());
        Some(vec![])
    });
    pooled(|| {
        let c = subclass("BarTest", "NSObject");
        obuntu_abi_foundation::payload::add_method(c as *mut _, "press:", pressed as *const std::ffi::c_void);
        let o = Held::owned(send(class("BarTest"), "new", &[]));
        let action = obuntu_abi_objc::selector::intern_sel("press:") as usize;
        let bar = send(class("NSStatusBar"), "systemStatusBar", &[]);
        let s = obuntu_abi_objc::selector::intern_sel("statusItemWithLength:");
        let f = obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(bar), s) as usize;
        let item = Held::new(obuntu_abi_darwin::guest_call::call_c_fp(f, &[bar as u64, s as u64], &[-1.0]) as Id);
        let b = send(item.get(), "button", &[]);
        send(b, "setTitle:", &[text("42%") as usize]);
        send(b, "setTarget:", &[o.get() as usize]);
        send(b, "setAction:", &[action]);
        // A bar that comes only now finds it too.
        assert!(d.service.own("org.kde.StatusNotifierWatcher"));
        let path = until("the bar to be told", || told.lock().unwrap().last().cloned());
        let get = |k: &str| bar_asks(d, &path, "org.freedesktop.DBus.Properties", "Get", vec!["org.kde.StatusNotifierItem".into(), k.into()]).remove(0);
        until("its words", || (get("Title").text() == Some("42%")).then_some(()));
        assert_eq!((get("Status").text(), get("ItemIsMenu").number()), (Some("Active"), Some(0)));
        let picture = get("IconPixmap");
        let p = picture.items()[0].items();
        assert_eq!(p[2].items().len() as i64, p[0].number().unwrap() * p[1].number().unwrap() * 4);
        bar_asks(d, &path, "org.kde.StatusNotifierItem", "Activate", vec![Value::I32(500), Value::I32(20)]);
        until("the press", || PRESSED.lock().unwrap().pop().filter(|p| p == "the button"));

        let menu = Held::owned(send(send(class("NSMenu"), "alloc", &[]), "initWithTitle:", &[text("") as usize]));
        let more = Held::owned(send(send(class("NSMenu"), "alloc", &[]), "initWithTitle:", &[text("") as usize]));
        let add = |m: Id, t: &str| {
            let i = send(m, "addItemWithTitle:action:keyEquivalent:", &[text(t) as usize, action, text("q") as usize]);
            send(i, "setTarget:", &[o.get() as usize]);
            i
        };
        send(add(menu.get(), "Snake_case"), "setState:", &[1]);
        send(menu.get(), "addItem:", &[send(class("NSMenuItem"), "separatorItem", &[]) as usize]);
        send(add(menu.get(), "More"), "setSubmenu:", &[more.get() as usize]);
        add(more.get(), "Deep");
        send(item.get(), "setMenu:", &[menu.get() as usize]);
        until("the menu", || (get("ItemIsMenu").number() == Some(1)).then_some(()));
        let at = get("Menu").text().unwrap().to_owned();
        let all = bar_asks(d, &at, "com.canonical.dbusmenu", "GetLayout", vec![Value::I32(0), Value::I32(-1), Value::strings(&[])]);
        let under = |v: &Value| match v { Value::Variant(v) => v.items()[2].items().to_vec(), v => v.items()[2].items().to_vec() };
        let table = |v: &Value| match v { Value::Variant(v) => v.items()[1].clone(), v => v.items()[1].clone() };
        let first = under(&all[1]);
        assert_eq!(first.len(), 3);
        assert_eq!((table(&first[0]).get("label").and_then(Value::text), table(&first[0]).get("toggle-state").and_then(Value::number)), (Some("Snake__case"), Some(1)));
        assert_eq!((table(&first[1]).get("type").and_then(Value::text), table(&first[2]).get("children-display").and_then(Value::text)), (Some("separator"), Some("submenu")));
        let deep = under(&first[2]);
        assert_eq!(table(&deep[0]).get("label").and_then(Value::text), Some("Deep"));
        let id = match &deep[0] { Value::Variant(v) => v.items()[0].number().unwrap(), v => v.items()[0].number().unwrap() };
        bar_asks(d, &at, "com.canonical.dbusmenu", "Event", vec![Value::I32(id as i32), "clicked".into(), Value::I32(0).variant(), Value::U32(0)]);
        until("the choice", || PRESSED.lock().unwrap().pop().filter(|p| p == "Deep"));
        send(bar, "removeStatusItem:", &[item.get() as usize]);
        let gone = || d.service.call("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "NameHasOwner", vec![BAR_KNOWS.lock().unwrap().as_str().into()]).unwrap()[0] == Value::Bool(false);
        until("it to be gone from the bus", || gone().then_some(()));
    });
}
