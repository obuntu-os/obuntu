//! Unified logging (`os_log`): what an app says about itself. Errors and faults go to this
//! computer's own log, and all of it to the terminal when `OBUNTU_MAC_LOG` is set. What an app
//! did not mark as public is left out, as on macOS.

use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::sync::OnceLock;

/// Writes an object as text; Foundation knows how.
static DESCRIBE: OnceLock<fn(*mut c_void) -> String> = OnceLock::new();
pub fn set_describe(f: fn(*mut c_void) -> String) {
    let _ = DESCRIBE.set(f);
}
const ERROR: u8 = 0x10;
const FAULT: u8 = 0x11;

fn to_terminal() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("OBUNTU_MAC_LOG").is_some())
}
struct Item {
    public: bool,
    private: bool,
    kind: u8,
    bytes: Vec<u8>,
}
/// The values that go with a message, as the compiler packs them.
unsafe fn items(at: *const u8, size: usize) -> Vec<Item> {
    // SAFETY: a message's own values.
    let b = unsafe { std::slice::from_raw_parts(at, size) };
    let mut all = Vec::new();
    let mut i = 2;
    while i + 2 <= b.len() {
        let (flags, n) = (b[i], b[i + 1] as usize);
        let Some(bytes) = b.get(i + 2..i + 2 + n) else { break };
        all.push(Item { public: flags & 2 != 0, private: flags & 1 != 0, kind: flags >> 4, bytes: bytes.to_vec() });
        i += 2 + n;
    }
    all
}
fn word(b: &[u8]) -> u64 {
    let mut w = [0u8; 8];
    let n = b.len().min(8);
    w[..n].copy_from_slice(&b[..n]);
    u64::from_le_bytes(w)
}
const COUNT: u8 = 1;
const STRING: u8 = 2;
const DATA: u8 = 3;
const OBJECT: u8 = 4;
unsafe fn said(format: &str, all: Vec<Item>) -> String {
    let mut out = String::new();
    let mut given = all.into_iter();
    let mut c = format.chars().peekable();
    while let Some(ch) = c.next() {
        if ch != '%' {
            out.push(ch);
            continue;
        }
        if c.next_if_eq(&'%').is_some() {
            out.push('%');
            continue;
        }
        if c.next_if_eq(&'{').is_some() {
            c.by_ref().find(|&x| x == '}');
        }
        let mut spec = String::from("%");
        let mut end = 'd';
        for x in c.by_ref() {
            if x.is_ascii_alphabetic() && !"lhqjztL".contains(x) || x == '@' {
                end = x;
                break;
            }
            if !"lhqjztL".contains(x) {
                spec.push(x);
            }
        }
        if end == 'm' {
            out.push_str(&std::io::Error::last_os_error().to_string());
            continue;
        }
        let mut most = usize::MAX;
        let mut item = given.next();
        while item.as_ref().is_some_and(|i| i.kind == COUNT) {
            most = word(&item.as_ref().unwrap().bytes) as u32 as usize;
            item = given.next();
        }
        let Some(item) = item else { break };
        let v = word(&item.bytes);
        // Text is private unless it is said not to be; numbers are the other way round.
        if item.private || matches!(item.kind, STRING | DATA | OBJECT) && !item.public {
            out.push_str("<private>");
            continue;
        }
        match (item.kind, end) {
            (STRING, _) | (_, 's') => {
                let p = v as *const u8;
                if p.is_null() {
                    out.push_str("(null)");
                } else {
                    // SAFETY: a text of the caller's, up to its end or as long as it says.
                    let t = unsafe { std::slice::from_raw_parts(p, (0..most).take_while(|&i| *p.add(i) != 0).count()) };
                    out.push_str(&String::from_utf8_lossy(t));
                }
            }
            (OBJECT, _) | (_, '@') => out.push_str(&if v == 0 { "(null)".into() } else { DESCRIBE.get().map_or_else(|| format!("<{v:#x}>"), |f| f(v as *mut c_void)) }),
            (DATA, _) => out.push_str(&format!("<{} bytes>", most.min(1 << 30))),
            (_, 'f' | 'F' | 'e' | 'g' | 'a' | 'E' | 'G') => {
                let places = spec.split_once('.').and_then(|p| p.1.parse().ok()).unwrap_or(6);
                let f = if item.bytes.len() == 4 { f32::from_bits(v as u32) as f64 } else { f64::from_bits(v) };
                out.push_str(&if end == 'f' || end == 'F' { format!("{f:.places$}") } else { format!("{f}") });
            }
            (_, 'x') => out.push_str(&format!("{v:x}")),
            (_, 'X') => out.push_str(&format!("{v:X}")),
            (_, 'p') => out.push_str(&format!("{v:#x}")),
            (_, 'o') => out.push_str(&format!("{v:o}")),
            (_, 'c') => out.push(char::from_u32(v as u32).unwrap_or('?')),
            (_, 'u') => out.push_str(&v.to_string()),
            _ => out.push_str(&match item.bytes.len() {
                1 => (v as u8 as i8).to_string(),
                2 => (v as u16 as i16).to_string(),
                4 => (v as u32 as i32).to_string(),
                _ => (v as i64).to_string(),
            }),
        }
    }
    out
}
extern "C" {
    fn syslog(level: c_int, format: *const c_char, ...);
}
extern "C" fn log(_dso: *const c_void, _log: *const c_void, kind: u8, format: *const c_char, buffer: *const u8, size: u32) {
    let bad = matches!(kind, ERROR | FAULT);
    if format.is_null() || !bad && !to_terminal() {
        return;
    }
    // SAFETY: a message as the compiler made it.
    let t = unsafe { said(&CStr::from_ptr(format).to_string_lossy(), if buffer.is_null() || size < 2 { Vec::new() } else { items(buffer, size as usize) }) };
    if to_terminal() {
        eprintln!("[os_log] {t}");
    }
    if bad {
        const LOG_ERR: c_int = 3;
        if let Ok(t) = CString::new(t.replace('\0', "")) {
            // SAFETY: a plain text for a plain format.
            unsafe { syslog(LOG_ERR, c"%s".as_ptr(), t.as_ptr()) };
        }
    }
}
/// How older code logs: the arguments are read by the format, which only public text needs here.
extern "C" fn log_internal(dso: *const c_void, l: *const c_void, kind: u8, format: *const c_char) {
    log(dso, l, kind, format, std::ptr::null(), 0);
}
extern "C" fn enabled(_log: *const c_void, kind: u8) -> bool {
    matches!(kind, ERROR | FAULT) || to_terminal()
}

// ---------------------------------------------------------------- Activities

// What a thread is busy with, for those that ask: the innermost one last.
thread_local!(static BUSY: std::cell::RefCell<Vec<u64>> = const { std::cell::RefCell::new(Vec::new()) });
#[repr(C)]
struct Activity {
    id: u64,
}
extern "C" fn activity_create(_dso: *const c_void, _about: *const c_char, _parent: *const c_void, _flags: u32) -> *mut Activity {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    Box::into_raw(Box::new(Activity { id: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed) }))
}
extern "C" fn activity_enter(a: *const Activity, state: *mut u64) {
    // SAFETY: an activity made above, or one of the two that stand for none.
    let id = if (a as usize) < 0x1000 { 0 } else { unsafe { (*a).id } };
    BUSY.with_borrow_mut(|b| {
        if !state.is_null() {
            // SAFETY: a place of the caller's.
            unsafe { *state = b.len() as u64 };
        }
        b.push(id);
    });
}
extern "C" fn activity_leave(state: *mut u64) {
    // SAFETY: what `activity_enter` left there.
    let n = if state.is_null() { 0 } else { unsafe { *state } } as usize;
    BUSY.with_borrow_mut(|b| b.truncate(n));
}
extern "C" fn activity_id(_a: *const c_void, parent: *mut u64) -> u64 {
    BUSY.with_borrow(|b| {
        if !parent.is_null() {
            // SAFETY: a place of the caller's.
            unsafe { *parent = b.iter().rev().nth(1).copied().unwrap_or(0) };
        }
        b.last().copied().unwrap_or(0)
    })
}
static CURRENT: u64 = 0;
static NONE: u64 = 0;

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    for n in ["__os_log_impl", "__os_log_error_impl", "__os_log_fault_impl", "__os_log_debug_impl"] {
        syms.insert(n, log as *const () as usize);
    }
    syms.insert("__os_log_internal", log_internal as *const () as usize);
    syms.insert("_os_log_type_enabled", enabled as *const () as usize);
    syms.insert("__os_activity_create", activity_create as *const () as usize);
    syms.insert("_os_activity_scope_enter", activity_enter as *const () as usize);
    syms.insert("_os_activity_scope_leave", activity_leave as *const () as usize);
    syms.insert("_os_activity_get_identifier", activity_id as *const () as usize);
    syms.insert("__os_activity_current", &raw const CURRENT as usize);
    syms.insert("__os_activity_none", &raw const NONE as usize);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_are_put_together_and_private_parts_left_out() {
        let mut b = vec![0u8, 4];
        let name = c"file.txt";
        b.extend([0x22, 8]);
        b.extend((name.as_ptr() as u64).to_le_bytes());
        b.extend([0x00, 4]);
        b.extend((-3i32).to_le_bytes());
        b.extend([0x20, 8]);
        b.extend((name.as_ptr() as u64).to_le_bytes());
        b.extend([0x00, 8]);
        b.extend(1.5f64.to_le_bytes());
        let t = unsafe { said("open %{public}s: %d %s %.2f 100%%", items(b.as_ptr(), b.len())) };
        assert_eq!(t, "open file.txt: -3 <private> 1.50 100%");
    }
}
