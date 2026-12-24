//! Carbon's events, as far as apps still need them: keys that work whichever app is in front.
//!
//! They are the desktop's to give, through `org.freedesktop.portal.GlobalShortcuts`. Where it
//! has the person choose the keys (Hyprland, in its settings), an app's are only what it would
//! like, and nothing is heard until they did.
//!
//! Not provided: events of other kinds, which AppKit has long told apps of instead.

use crate::bus::{Bus, Value};
use crate::portal::{self, Session};
use obuntu_abi_darwin::guest_call::call_c;
use obuntu_abi_darwin::{mach_ipc, queues};
use obuntu_abi_foundation::support::*;
use obuntu_bridge_appkit::{input, keyboard_layout};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

const PORTAL: &str = "org.freedesktop.portal.GlobalShortcuts";
const EVENT: &str = "OBCarbonEvent";
const fn code(s: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*s)
}
const KEYBOARD: u32 = code(b"keyb");
const PRESSED: u32 = 5;
const RELEASED: u32 = 6;
const DIRECT: u32 = code(b"----");
const HOT_KEY: u32 = code(b"hkid");
const DONE: i32 = 0;
const BAD_ARGUMENT: i32 = -50;
const NOT_HANDLED: i32 = -9874;
const NOT_THERE: i32 = -9870;
const TOO_SMALL: i32 = -9871;
const EXISTS: i32 = -9878;
const NO_KEY: i32 = -9879;

struct Event {
    class: u32,
    kind: u32,
    at: f64,
    /// By name: its type and bytes.
    parts: HashMap<u32, (u32, Vec<u8>)>,
}
#[derive(Clone)]
struct Handler {
    id: usize,
    code: usize,
    context: u64,
    wants: Vec<(u32, u32)>,
}
#[derive(Clone, Debug)]
struct Key {
    id: usize,
    key: u32,
    modifiers: u32,
    /// The app's own name for it, as it gave it: eight bytes.
    own: u64,
}
struct All {
    handlers: Vec<Handler>,
    keys: Vec<Key>,
    last: usize,
    session: Option<Session>,
    path: String,
}
static ALL: Mutex<All> = Mutex::new(All { handlers: Vec::new(), keys: Vec::new(), last: 0, session: None, path: String::new() });
fn all() -> MutexGuard<'static, All> {
    ALL.lock().unwrap_or_else(|e| e.into_inner())
}
fn next_id() -> usize {
    let mut a = all();
    a.last += 1;
    // Apps take it for an address, so it is not small.
    0x4000_0000 + a.last * 16
}

// ---------------------------------------------------------------- Handlers

extern "C" fn target() -> usize {
    // There is one, for the app and whatever is in it.
    const TARGET: usize = 0x4000_0000;
    TARGET
}
extern "C" fn install(_target: usize, f: usize, n: usize, wants: *const [u32; 2], context: u64, out: *mut usize) -> i32 {
    if f == 0 || n > 0 && wants.is_null() {
        return BAD_ARGUMENT;
    }
    let wants = if n == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(wants, n) } };
    let id = next_id();
    all().handlers.push(Handler { id, code: f, context, wants: wants.iter().map(|w| (w[0], w[1])).collect() });
    if !out.is_null() {
        unsafe { *out = id };
    }
    DONE
}
extern "C" fn remove(handler: usize) -> i32 {
    let mut a = all();
    let before = a.handlers.len();
    a.handlers.retain(|h| h.id != handler);
    if a.handlers.len() < before { DONE } else { BAD_ARGUMENT }
}
extern "C" fn add_types(handler: usize, n: usize, wants: *const [u32; 2]) -> i32 {
    if n > 0 && wants.is_null() {
        return BAD_ARGUMENT;
    }
    let slice = if n == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(wants, n) } };
    let mut a = all();
    let Some(h) = a.handlers.iter_mut().find(|h| h.id == handler) else {
        return BAD_ARGUMENT;
    };
    for &[class, kind] in slice {
        if !h.wants.contains(&(class, kind)) {
            h.wants.push((class, kind));
        }
    }
    DONE
}
extern "C" fn remove_types(handler: usize, n: usize, wants: *const [u32; 2]) -> i32 {
    if n > 0 && wants.is_null() {
        return BAD_ARGUMENT;
    }
    let slice = if n == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(wants, n) } };
    let mut a = all();
    let Some(h) = a.handlers.iter_mut().find(|h| h.id == handler) else {
        return BAD_ARGUMENT;
    };
    for &[class, kind] in slice {
        h.wants.retain(|&w| w != (class, kind));
    }
    DONE
}
/// Those an event is still to go to, for a handler that passes it on.
struct Rest(Vec<Handler>);
fn pass(rest: &mut Rest, event: Id) -> i32 {
    // The last that came is asked first.
    while let Some(h) = rest.0.pop() {
        let r = call_c(h.code, &[rest as *mut Rest as u64, event as u64, h.context]) as i32;
        if r != NOT_HANDLED {
            return r;
        }
    }
    NOT_HANDLED
}
extern "C" fn call_next(rest: *mut Rest, event: Id) -> i32 {
    match unsafe { rest.as_mut() } {
        Some(r) => pass(r, event),
        None => NOT_HANDLED,
    }
}
fn send_event(e: Event) -> i32 {
    let mut to = Rest(all().handlers.iter().filter(|h| h.wants.contains(&(e.class, e.kind))).cloned().collect());
    let e = make(class(EVENT), Some(e));
    pass(&mut to, e)
}

// ---------------------------------------------------------------- Events

fn read<R>(e: Id, usual: R, f: impl FnOnce(&Event) -> R) -> R {
    if !is_a(e, EVENT) {
        return usual;
    }
    with::<Option<Event>, _>(e, |e| match e {
        Some(e) => f(e),
        None => usual,
    })
}
extern "C" fn event_class(e: Id) -> u32 {
    read(e, 0, |e| e.class)
}
extern "C" fn event_kind(e: Id) -> u32 {
    read(e, 0, |e| e.kind)
}
extern "C" fn event_time(e: Id) -> f64 {
    read(e, 0.0, |e| e.at)
}
extern "C" fn event_part(e: Id, name: u32, wanted: u32, kind: *mut u32, room: usize, size: *mut usize, out: *mut u8) -> i32 {
    const ANY: u32 = code(b"****");
    let Some((k, b)) = read(e, None, |e| e.parts.get(&name).cloned()) else { return NOT_THERE };
    if wanted != ANY && wanted != k {
        return NOT_THERE;
    }
    unsafe {
        if !kind.is_null() {
            *kind = k;
        }
        if !size.is_null() {
            *size = b.len();
        }
        if !out.is_null() {
            if room < b.len() {
                return TOO_SMALL;
            }
            std::ptr::copy_nonoverlapping(b.as_ptr(), out, b.len());
        }
    }
    DONE
}
extern "C" fn event_retain(e: Id) -> Id {
    objc_retain(e)
}
extern "C" fn event_release(e: Id) {
    if is_a(e, EVENT) {
        obuntu_abi_objc::dispatch::objc_release(e);
    }
}

// ---------------------------------------------------------------- Keys

const COMMAND: u32 = 1 << 8;
const SHIFT: u32 = 1 << 9;
const OPTION: u32 = 1 << 11;
const CONTROL: u32 = 1 << 12;

/// A key by the name Linux has for it.
fn key_name(key: u32) -> Option<String> {
    let named = match key {
        0x24 => "Return",
        0x30 => "Tab",
        0x31 => "space",
        0x33 => "BackSpace",
        0x35 => "Escape",
        0x4c => "KP_Enter",
        0x73 => "Home",
        0x74 => "Prior",
        0x75 => "Delete",
        0x77 => "End",
        0x79 => "Next",
        0x7b => "Left",
        0x7c => "Right",
        0x7d => "Down",
        0x7e => "Up",
        0x7a => "F1",
        0x78 => "F2",
        0x63 => "F3",
        0x76 => "F4",
        0x60 => "F5",
        0x61 => "F6",
        0x62 => "F7",
        0x64 => "F8",
        0x65 => "F9",
        0x6d => "F10",
        0x67 => "F11",
        0x6f => "F12",
        _ => "",
    };
    if !named.is_empty() {
        return Some(named.into());
    }
    let typed = keyboard_layout::text_of_key(key as u16, 0).chars().next()?;
    let mark = match typed {
        '-' => "minus",
        '=' => "equal",
        ',' => "comma",
        '.' => "period",
        '/' => "slash",
        ';' => "semicolon",
        '\'' => "apostrophe",
        '[' => "bracketleft",
        ']' => "bracketright",
        '\\' => "backslash",
        '`' => "grave",
        c if c.is_alphanumeric() => return Some(c.to_lowercase().collect()),
        _ => return None,
    };
    Some(mark.into())
}
/// The keys as the desktop writes them, `CTRL+SHIFT+a`: Command is where it is in all apps.
fn trigger(key: &str, modifiers: u32, physical: bool) -> String {
    let (command, control) = if physical { ("LOGO", "CTRL") } else { ("CTRL", "LOGO") };
    let held = [(COMMAND, command), (CONTROL, control), (OPTION, "ALT"), (SHIFT, "SHIFT")];
    held.iter().filter(|m| modifiers & m.0 != 0).map(|m| m.1).chain([key]).collect::<Vec<_>>().join("+")
}

extern "C" fn register_key(key: u32, modifiers: u32, own: u64, _target: usize, _options: u32, out: *mut usize) -> i32 {
    if out.is_null() {
        return BAD_ARGUMENT;
    }
    if key_name(key).is_none() {
        return NO_KEY;
    }
    if all().keys.iter().any(|k| (k.key, k.modifiers) == (key, modifiers)) {
        return EXISTS;
    }
    let id = next_id();
    all().keys.push(Key { id, key, modifiers, own });
    unsafe { *out = id };
    changed();
    DONE
}
extern "C" fn unregister_key(id: usize) -> i32 {
    let gone = {
        let mut a = all();
        let i = a.keys.iter().position(|k| k.id == id);
        i.map(|i| a.keys.remove(i))
    };
    if gone.is_none() {
        return NO_KEY;
    }
    changed();
    DONE
}
/// Asks the desktop for the keys there are now, once an app is done naming them: a session
/// takes them all at once.
fn changed() {
    static TURN: AtomicU64 = AtomicU64::new(0);
    static ONE: Mutex<()> = Mutex::new(());
    let mine = TURN.fetch_add(1, Ordering::AcqRel) + 1;
    let work = move || {
        std::thread::sleep(Duration::from_millis(250));
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        if TURN.load(Ordering::Acquire) != mine {
            return;
        }
        let (keys, old) = {
            let mut a = all();
            a.path.clear();
            (a.keys.clone(), a.session.take())
        };
        drop(old);
        if keys.is_empty() {
            return;
        }
        match bind(&keys) {
            Ok(s) => {
                let mut a = all();
                a.path = s.path.clone();
                a.session = Some(s);
            }
            Err(e) => eprintln!("[shortcuts] the desktop gave none: {e:?}"),
        }
    };
    let _ = obuntu_abi_darwin::gs_tls::spawn_named("shortcuts", work);
}
fn bind(keys: &[Key]) -> Result<Session, portal::Refused> {
    let bus = Bus::session().ok_or_else(|| portal::Refused::Failed("there is no desktop bus".into()))?;
    listen(&bus).map_err(portal::Refused::Failed)?;
    let session = Session::new(&bus, PORTAL)?;
    let name = crate::app_name();
    let one = |k: &Key| {
        let keys = trigger(&key_name(k.key).unwrap_or_default(), k.modifiers, input::physical_keys());
        // The same from one run to the next, so that what the person chose for it stays.
        Value::Struct(vec![id_of(k).as_str().into(), Value::table(vec![("description", format!("{name}: {keys}").as_str().into()), ("preferred_trigger", keys.as_str().into())])])
    };
    let wanted = Value::Array("(sa{sv})".into(), keys.iter().map(one).collect());
    portal::ask(&bus, PORTAL, "BindShortcuts", vec![Value::Path(session.path.clone()), wanted, "".into()], vec![], None)?;
    Ok(session)
}
fn id_of(k: &Key) -> String {
    format!("key-{}-{}", k.key, k.modifiers)
}
fn listen(bus: &Bus) -> Result<(), String> {
    static HEARD: Mutex<usize> = Mutex::new(0);
    let this = bus as *const Bus as usize;
    if std::mem::replace(&mut *HEARD.lock().unwrap_or_else(|e| e.into_inner()), this) == this {
        return Ok(());
    }
    bus.hear(PORTAL, |m| {
        let kind = match m.member.as_str() {
            "Activated" => PRESSED,
            "Deactivated" => RELEASED,
            _ => return,
        };
        let part = |i: usize| m.body.get(i).and_then(Value::text);
        let key = {
            let a = all();
            if part(0) != Some(&a.path) || a.path.is_empty() {
                return;
            }
            a.keys.iter().find(|k| part(1) == Some(&id_of(k))).cloned()
        };
        let Some(key) = key else { return };
        let at = mach_ipc::mach_absolute_time() as f64 / 1e9;
        queues::on_main_queue(move || {
            pooled(|| {
                let parts = HashMap::from([(DIRECT, (HOT_KEY, key.own.to_ne_bytes().to_vec()))]);
                send_event(Event { class: KEYBOARD, kind, at, parts });
            })
        });
    })?;
    Ok(())
}
/// `CopySymbolicHotKeys`: none of the desktop's own are known here.
extern "C" fn system_keys(out: *mut Id) -> i32 {
    if out.is_null() {
        return BAD_ARGUMENT;
    }
    unsafe { *out = objc_retain(array(Vec::new())) };
    DONE
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    define::<Option<Event>>(EVENT, "NSObject");
    let functions: &[(&'static str, P)] = &[
        ("_GetApplicationEventTarget", target as P),
        ("_GetEventDispatcherTarget", target as P),
        ("_InstallEventHandler", install as P),
        ("_RemoveEventHandler", remove as P),
        ("_AddEventTypesToHandler", add_types as P),
        ("_RemoveEventTypesFromHandler", remove_types as P),
        ("_CallNextEventHandler", call_next as P),
        ("_GetEventClass", event_class as P),
        ("_GetEventKind", event_kind as P),
        ("_GetEventTime", event_time as P),
        ("_GetEventParameter", event_part as P),
        ("_RetainEvent", event_retain as P),
        ("_ReleaseEvent", event_release as P),
        ("_RegisterEventHotKey", register_key as P),
        ("_UnregisterEventHotKey", unregister_key as P),
        ("_CopySymbolicHotKeys", system_keys as P),
    ];
    syms.extend(functions.iter().map(|&(n, f)| (n, f as usize)));
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn keys_are_written_as_the_desktop_does() {
        assert_eq!(trigger("a", COMMAND | SHIFT, false), "CTRL+SHIFT+a");
        assert_eq!(trigger("space", COMMAND | OPTION | CONTROL, true), "LOGO+CTRL+ALT+space");
        assert_eq!((key_name(0x31).as_deref(), key_name(0x7a).as_deref()), (Some("space"), Some("F1")));
    }

    #[test]
    fn event_types_can_be_added_and_removed_from_a_handler() {
        let mut h = 0;
        let initial = [[KEYBOARD, PRESSED]];
        assert_eq!(install(target(), first as *const () as usize, 1, initial.as_ptr(), 7, &mut h), DONE);
        let more = [[KEYBOARD, RELEASED], [KEYBOARD, PRESSED]];
        assert_eq!(add_types(h, more.len(), more.as_ptr()), DONE);
        let wants = all().handlers.iter().find(|x| x.id == h).unwrap().wants.clone();
        assert_eq!(wants, vec![(KEYBOARD, PRESSED), (KEYBOARD, RELEASED)]);
        let drop_one = [[KEYBOARD, PRESSED]];
        assert_eq!(remove_types(h, 1, drop_one.as_ptr()), DONE);
        let wants = all().handlers.iter().find(|x| x.id == h).unwrap().wants.clone();
        assert_eq!(wants, vec![(KEYBOARD, RELEASED)]);
        assert_eq!(add_types(0, 1, more.as_ptr()), BAD_ARGUMENT);
        assert_eq!(remove(h), DONE);
    }

    static CALLS: Mutex<Vec<(u64, u32, u64)>> = Mutex::new(Vec::new());
    extern "C" fn first(_: *mut Rest, e: Id, context: u64) -> i32 {
        let mut own = 0u64;
        assert_eq!(event_part(e, DIRECT, HOT_KEY, std::ptr::null_mut(), 8, std::ptr::null_mut(), &mut own as *mut u64 as *mut u8), DONE);
        assert_eq!(event_part(e, 1, HOT_KEY, std::ptr::null_mut(), 0, std::ptr::null_mut(), std::ptr::null_mut()), NOT_THERE);
        CALLS.lock().unwrap().push((context, event_kind(e), own));
        DONE
    }
    extern "C" fn passes_on(rest: *mut Rest, e: Id, context: u64) -> i32 {
        CALLS.lock().unwrap().push((context, event_kind(e), 0));
        call_next(rest, e)
    }
    /// Has a key registered, and says what it did when the desktop says it is pressed.
    pub fn try_it(until: impl Fn(&str, &dyn Fn() -> bool), press: impl Fn(&str, &str)) {
        let wants = [[KEYBOARD, PRESSED], [KEYBOARD, RELEASED]];
        let mut handler = 0;
        assert_eq!(install(target(), first as *const () as usize, 2, wants.as_ptr(), 1, std::ptr::null_mut()), DONE);
        assert_eq!(install(target(), passes_on as *const () as usize, 1, wants.as_ptr(), 2, &mut handler), DONE);
        let (mut a, mut b) = (0, 0);
        assert_eq!(register_key(0x31, COMMAND | SHIFT, 0x1234_5678, target(), 0, &mut a), DONE);
        assert_eq!(register_key(0x31, COMMAND | SHIFT, 1, target(), 0, &mut b), EXISTS);
        until("the shortcuts", &|| !all().path.is_empty());
        let path = all().path.clone();
        press("Activated", &path);
        press("Deactivated", &path);
        until("the key", &|| CALLS.lock().unwrap().len() == 3);
        assert_eq!(*CALLS.lock().unwrap(), [(2, PRESSED, 0), (1, PRESSED, 0x1234_5678), (1, RELEASED, 0x1234_5678)]);
        assert_eq!((remove(handler), remove(handler), unregister_key(a), unregister_key(a)), (DONE, BAD_ARGUMENT, DONE, NO_KEY));
        until("the end", &|| all().session.is_none());
    }
}
