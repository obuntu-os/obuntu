//! What is held down right now: modifiers, keys and mouse buttons, and when input last came.
//!
//! macOS answers this for any process. An app's helpers have no window and so no input of
//! their own, so the process that gets events keeps the state in a file the others map.

use crate::ca_context::ca_ipc_runtime_dir;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

pub const FLAG_CAPS_LOCK: u64 = 1 << 16;
pub const FLAG_SHIFT: u64 = 1 << 17;
pub const FLAG_CONTROL: u64 = 1 << 18;
pub const FLAG_OPTION: u64 = 1 << 19;
pub const FLAG_COMMAND: u64 = 1 << 20;

#[repr(C)]
struct Shared {
    /// `NSEventModifierFlags`, which `CGEventFlags` shares.
    flags: AtomicU64,
    buttons: AtomicU64,
    /// Pressed macOS key codes, one bit each.
    keys: [AtomicU64; 2],
    /// `CLOCK_MONOTONIC` nanoseconds of the last event of each `CGEventType`, then of any.
    last: [AtomicU64; 33],
    /// How many of each there have been.
    count: [AtomicU64; 33],
}

const NONE_HELD: Shared = Shared {
    flags: AtomicU64::new(0),
    buttons: AtomicU64::new(0),
    keys: [const { AtomicU64::new(0) }; 2],
    last: [const { AtomicU64::new(0) }; 33],
    count: [const { AtomicU64::new(0) }; 33],
};

fn shared() -> &'static Shared {
    static S: OnceLock<&'static Shared> = OnceLock::new();
    S.get_or_init(|| map_shared().unwrap_or_else(|| Box::leak(Box::new(NONE_HELD))))
}

fn map_shared() -> Option<&'static Shared> {
    let dir = ca_ipc_runtime_dir();
    std::fs::create_dir_all(&dir).ok()?;
    let f = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).mode(0o600).open(dir.join("input_state.shm")).ok()?;
    let len = std::mem::size_of::<Shared>();
    f.set_len(len as u64).ok()?;
    const PROT_READ_WRITE: i32 = 3;
    const MAP_SHARED: i32 = 1;
    let p = unsafe { crate::ca_context::mmap(std::ptr::null_mut(), len, PROT_READ_WRITE, MAP_SHARED, f.as_raw_fd(), 0) };
    // Every bit pattern is a valid state, and the mapping is never removed.
    (p as isize != -1).then(|| unsafe { &*(p as *const Shared) })
}

fn now() -> u64 {
    #[repr(C)]
    struct Timespec {
        sec: i64,
        nsec: i64,
    }
    unsafe extern "C" {
        fn clock_gettime(clock: i32, ts: *mut Timespec) -> i32;
    }
    let mut t = Timespec { sec: 0, nsec: 0 };
    const CLOCK_MONOTONIC: i32 = 1;
    unsafe { clock_gettime(CLOCK_MONOTONIC, &mut t) };
    t.sec as u64 * 1_000_000_000 + t.nsec as u64
}

pub fn record_event(event_type: usize) {
    let (s, t) = (shared(), now());
    if let Some(l) = s.last[..32].get(event_type) {
        l.store(t, Ordering::Relaxed);
    }
    s.last[32].store(t, Ordering::Relaxed);
    if let Some(c) = s.count[..32].get(event_type) {
        c.fetch_add(1, Ordering::Relaxed);
    }
    s.count[32].fetch_add(1, Ordering::Relaxed);
}

pub fn set_flags(flags: u64) {
    shared().flags.store(flags, Ordering::Relaxed);
}

pub fn set_buttons(buttons: u64) {
    shared().buttons.store(buttons, Ordering::Relaxed);
}

pub fn set_key(code: u16, down: bool) {
    let Some(word) = shared().keys.get(code as usize / 64) else { return };
    let bit = 1u64 << (code % 64);
    if down {
        word.fetch_or(bit, Ordering::Relaxed);
    } else {
        word.fetch_and(!bit, Ordering::Relaxed);
    }
}

/// Nothing is held once the keyboard has gone to another program.
pub fn release_keys() {
    for k in &shared().keys {
        k.store(0, Ordering::Relaxed);
    }
    shared().flags.fetch_and(FLAG_CAPS_LOCK, Ordering::Relaxed);
}

pub fn flags() -> u64 {
    shared().flags.load(Ordering::Relaxed)
}

extern "C" fn source_flags(_state: i32) -> u64 {
    flags()
}

extern "C" fn source_key(_state: i32, key: u16) -> bool {
    shared().keys.get(key as usize / 64).is_some_and(|w| w.load(Ordering::Relaxed) >> (key % 64) & 1 != 0)
}

extern "C" fn source_button(_state: i32, button: u32) -> bool {
    button < 64 && shared().buttons.load(Ordering::Relaxed) >> button & 1 != 0
}

pub(crate) extern "C" fn source_counter(_state: i32, event_type: u32) -> u32 {
    let c = shared().count.get(if event_type == u32::MAX { 32 } else { (event_type as usize).min(31) });
    c.map_or(0, |c| c.load(Ordering::Relaxed)) as u32
}

extern "C" fn source_seconds_since(_state: i32, event_type: u32) -> f64 {
    // kCGAnyInputEventType is ~0. An event that never came is as old as the system.
    let l = shared().last.get(if event_type == u32::MAX { 32 } else { (event_type as usize).min(31) });
    now().saturating_sub(l.map_or(0, |l| l.load(Ordering::Relaxed))) as f64 / 1e9
}

/// Carbon's names for the same modifiers: `cmdKey`, `shiftKey`, `alphaLock`, `optionKey`,
/// `controlKey`.
pub fn carbon_modifiers(flags: u64) -> u32 {
    [(FLAG_COMMAND, 0x100), (FLAG_SHIFT, 0x200), (FLAG_CAPS_LOCK, 0x400), (FLAG_OPTION, 0x800), (FLAG_CONTROL, 0x1000)]
        .iter()
        .filter(|(f, _)| flags & f != 0)
        .fold(0, |m, (_, c)| m | c)
}

extern "C" fn current_key_modifiers() -> u32 {
    carbon_modifiers(flags())
}

extern "C" fn current_buttons() -> u32 {
    shared().buttons.load(Ordering::Relaxed) as u32
}

/// `GetKeys(KeyMap)`: 128 bits, least significant first within each byte.
extern "C" fn get_keys(map: *mut u8) {
    if !map.is_null() {
        for (n, k) in shared().keys.iter().enumerate() {
            let bytes = k.load(Ordering::Relaxed).to_le_bytes();
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), map.add(n * 8), 8) };
        }
    }
}

pub fn symbols() -> [(&'static str, usize); 9] {
    [
        ("_CGEventSourceFlagsState", source_flags as *const () as usize),
        ("_CGEventSourceKeyState", source_key as *const () as usize),
        ("_CGEventSourceButtonState", source_button as *const () as usize),
        ("_CGEventSourceSecondsSinceLastEventType", source_seconds_since as *const () as usize),
        ("_GetCurrentKeyModifiers", current_key_modifiers as *const () as usize),
        ("_GetCurrentEventKeyModifiers", current_key_modifiers as *const () as usize),
        ("_GetCurrentButtonState", current_buttons as *const () as usize),
        ("_GetCurrentEventButtonState", current_buttons as *const () as usize),
        ("_GetKeys", get_keys as *const () as usize),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_keys_and_modifiers_are_reported_until_released() {
        release_keys();
        set_flags(FLAG_SHIFT | FLAG_CAPS_LOCK);
        set_key(0x31, true);
        set_buttons(0b10);
        record_event(10);
        assert_eq!(current_key_modifiers(), 0x600);
        assert!(source_key(0, 0x31) && !source_key(0, 0x30));
        assert!(source_button(0, 1) && !source_button(0, 0));
        assert!(source_seconds_since(0, 10) < 5.0 && source_seconds_since(0, u32::MAX) < 5.0);
        let mut map = [0u8; 16];
        get_keys(map.as_mut_ptr());
        assert_eq!(map[6], 0b10);
        release_keys();
        assert!(!source_key(0, 0x31));
        assert_eq!(current_key_modifiers(), 0x400);
    }
}
