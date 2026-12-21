//! Keyboard layout handling with the system's xkbcommon (loaded at runtime): the
//! compositor's keymap, modifier state, and the text and keysym each key produces.

use std::ffi::{c_char, c_int, c_void, CString};
use std::sync::OnceLock;

extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

#[allow(clippy::type_complexity)]
struct Xkb {
    context_new: extern "C" fn(c_int) -> *mut c_void,
    keymap_new_from_string: extern "C" fn(*mut c_void, *const c_char, c_int, c_int) -> *mut c_void,
    keymap_new_from_names: extern "C" fn(*mut c_void, *const c_void, c_int) -> *mut c_void,
    keymap_unref: extern "C" fn(*mut c_void),
    state_new: extern "C" fn(*mut c_void) -> *mut c_void,
    state_unref: extern "C" fn(*mut c_void),
    state_update_mask: extern "C" fn(*mut c_void, u32, u32, u32, u32, u32, u32) -> c_int,
    state_key_get_utf8: extern "C" fn(*mut c_void, u32, *mut c_char, usize) -> c_int,
    state_key_get_one_sym: extern "C" fn(*mut c_void, u32) -> u32,
    state_mod_name_is_active: extern "C" fn(*mut c_void, *const c_char, c_int) -> c_int,
    keymap_key_repeats: extern "C" fn(*mut c_void, u32) -> c_int,
    context: usize,
}

unsafe impl Send for Xkb {}
unsafe impl Sync for Xkb {}

fn xkb() -> Option<&'static Xkb> {
    static X: OnceLock<Option<Xkb>> = OnceLock::new();
    X.get_or_init(|| unsafe {
        let h = dlopen(c"libxkbcommon.so.0".as_ptr(), 2);
        if h.is_null() {
            return None;
        }
        macro_rules! sym {
            ($n:literal) => {{
                let p = dlsym(h, concat!($n, "\0").as_ptr() as *const c_char);
                if p.is_null() {
                    return None;
                }
                std::mem::transmute::<*mut c_void, _>(p)
            }};
        }
        let context_new: extern "C" fn(c_int) -> *mut c_void = sym!("xkb_context_new");
        let ctx = context_new(0);
        if ctx.is_null() {
            return None;
        }
        Some(Xkb {
            context_new,
            keymap_new_from_string: sym!("xkb_keymap_new_from_string"),
            keymap_new_from_names: sym!("xkb_keymap_new_from_names"),
            keymap_unref: sym!("xkb_keymap_unref"),
            state_new: sym!("xkb_state_new"),
            state_unref: sym!("xkb_state_unref"),
            state_update_mask: sym!("xkb_state_update_mask"),
            state_key_get_utf8: sym!("xkb_state_key_get_utf8"),
            state_key_get_one_sym: sym!("xkb_state_key_get_one_sym"),
            state_mod_name_is_active: sym!("xkb_state_mod_name_is_active"),
            keymap_key_repeats: sym!("xkb_keymap_key_repeats"),
            context: ctx as usize,
        })
    })
    .as_ref()
}

/// Active modifiers, as the keymap names them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    pub logo: bool,
    pub caps_lock: bool,
}

/// A keymap plus its live state.
pub struct Keyboard {
    keymap: *mut c_void,
    state: *mut c_void,
    /// Keymap without modifiers applied, for "characters ignoring modifiers".
    plain: *mut c_void,
}

unsafe impl Send for Keyboard {}

impl Drop for Keyboard {
    fn drop(&mut self) {
        if let Some(x) = xkb() {
            for s in [self.state, self.plain] {
                if !s.is_null() {
                    (x.state_unref)(s);
                }
            }
            if !self.keymap.is_null() {
                (x.keymap_unref)(self.keymap);
            }
        }
    }
}

/// xkb keycodes are evdev keycodes + 8.
const EVDEV_OFFSET: u32 = 8;

impl Keyboard {
    /// From the keymap text a compositor sends (`wl_keyboard.keymap`, XKB v1 format).
    pub fn from_keymap_text(text: &str) -> Option<Keyboard> {
        let x = xkb()?;
        let c = CString::new(text.trim_end_matches('\0')).ok()?;
        let keymap = (x.keymap_new_from_string)(x.context as *mut c_void, c.as_ptr(), 1, 0);
        Self::from_keymap(keymap)
    }

    /// The system default layout (used before or without a compositor keymap).
    pub fn system_default() -> Option<Keyboard> {
        let x = xkb()?;
        let keymap = (x.keymap_new_from_names)(x.context as *mut c_void, std::ptr::null(), 0);
        Self::from_keymap(keymap)
    }

    fn from_keymap(keymap: *mut c_void) -> Option<Keyboard> {
        let x = xkb()?;
        if keymap.is_null() {
            return None;
        }
        let _ = x.context_new;
        Some(Keyboard { keymap, state: (x.state_new)(keymap), plain: (x.state_new)(keymap) })
    }

    /// `wl_keyboard.modifiers`.
    pub fn update_modifiers(&mut self, depressed: u32, latched: u32, locked: u32, group: u32) {
        if let Some(x) = xkb() {
            (x.state_update_mask)(self.state, depressed, latched, locked, 0, 0, group);
            (x.state_update_mask)(self.plain, 0, 0, 0, 0, 0, group);
        }
    }

    fn utf8(state: *mut c_void, evdev: u32) -> String {
        let Some(x) = xkb() else { return String::new() };
        let mut buf = [0 as c_char; 64];
        let n = (x.state_key_get_utf8)(state, evdev + EVDEV_OFFSET, buf.as_mut_ptr(), buf.len());
        if n <= 0 {
            return String::new();
        }
        let bytes: Vec<u8> = buf[..(n as usize).min(63)].iter().map(|&c| c as u8).collect();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    /// Text the key produces with the current modifiers.
    pub fn text(&self, evdev: u32) -> String {
        Self::utf8(self.state, evdev)
    }

    /// Text the key produces with no modifiers (same layout group).
    pub fn text_unmodified(&self, evdev: u32) -> String {
        Self::utf8(self.plain, evdev)
    }

    pub fn keysym(&self, evdev: u32) -> u32 {
        xkb().map(|x| (x.state_key_get_one_sym)(self.state, evdev + EVDEV_OFFSET)).unwrap_or(0)
    }

    pub fn repeats(&self, evdev: u32) -> bool {
        xkb().map(|x| (x.keymap_key_repeats)(self.keymap, evdev + EVDEV_OFFSET) != 0).unwrap_or(true)
    }

    pub fn modifiers(&self) -> Modifiers {
        let Some(x) = xkb() else { return Modifiers::default() };
        let on = |n: &std::ffi::CStr| (x.state_mod_name_is_active)(self.state, n.as_ptr(), 8) > 0; // XKB_STATE_MODS_EFFECTIVE
        Modifiers {
            shift: on(c"Shift"),
            control: on(c"Control"),
            alt: on(c"Mod1"),
            logo: on(c"Mod4"),
            caps_lock: on(c"Lock"),
        }
    }
}

pub fn available() -> bool {
    xkb().is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_layout_translates_keys() {
        let Some(mut kb) = Keyboard::system_default() else {
            eprintln!("xkbcommon or layout data missing; skipping");
            return;
        };
        // evdev 30 = KEY_A. Shift is modifier bit 0 in the default keymaps.
        let a = kb.text(30);
        assert!(!a.is_empty());
        kb.update_modifiers(1, 0, 0, 0);
        assert!(kb.modifiers().shift);
        assert_ne!(kb.text(30), a);
        assert_eq!(kb.text_unmodified(30), a);
    }
}
