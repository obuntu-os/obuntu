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
    keymap_new_from_string: extern "C-unwind" fn(*mut c_void, *const c_char, c_int, c_int) -> *mut c_void,
    keymap_new_from_names: extern "C" fn(*mut c_void, *const c_void, c_int) -> *mut c_void,
    keymap_unref: extern "C" fn(*mut c_void),
    state_new: extern "C" fn(*mut c_void) -> *mut c_void,
    state_unref: extern "C" fn(*mut c_void),
    state_update_mask: extern "C" fn(*mut c_void, u32, u32, u32, u32, u32, u32) -> c_int,
    state_key_get_utf8: extern "C" fn(*mut c_void, u32, *mut c_char, usize) -> c_int,
    state_key_get_one_sym: extern "C" fn(*mut c_void, u32) -> u32,
    state_mod_name_is_active: extern "C-unwind" fn(*mut c_void, *const c_char, c_int) -> c_int,
    keymap_key_repeats: extern "C" fn(*mut c_void, u32) -> c_int,
    keymap_num_layouts: extern "C" fn(*mut c_void) -> u32,
    keymap_layout_get_name: extern "C" fn(*mut c_void, u32) -> *const c_char,
    context_unref: extern "C" fn(*mut c_void),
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
        Some(Xkb {
            context_new: sym!("xkb_context_new"),
            context_unref: sym!("xkb_context_unref"),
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
            keymap_num_layouts: sym!("xkb_keymap_num_layouts"),
            keymap_layout_get_name: sym!("xkb_keymap_layout_get_name"),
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
        Self::load(x, |ctx| (x.keymap_new_from_string)(ctx, c.as_ptr(), 1, 0))
    }

    /// The system default layout (used before or without a compositor keymap).
    pub fn system_default() -> Option<Keyboard> {
        let x = xkb()?;
        Self::load(x, |ctx| (x.keymap_new_from_names)(ctx, std::ptr::null(), 0))
    }

    /// A layout by its short name ("us", "gb", "de").
    pub fn named(layout: &str) -> Option<Keyboard> {
        #[repr(C)]
        struct RuleNames([*const c_char; 5]);
        let x = xkb()?;
        let layout = CString::new(layout).ok()?;
        let none = std::ptr::null();
        let names = RuleNames([none, none, layout.as_ptr(), none, none]);
        Self::load(x, |ctx| (x.keymap_new_from_names)(ctx, &names as *const _ as *const c_void, 0))
    }

    /// The names of the keymap's layouts, such as "English (UK)", in group order.
    pub fn layout_names(&self) -> Vec<String> {
        let Some(x) = xkb() else { return Vec::new() };
        (0..(x.keymap_num_layouts)(self.keymap))
            .map(|i| {
                let n = (x.keymap_layout_get_name)(self.keymap, i);
                if n.is_null() { String::new() } else { unsafe { std::ffi::CStr::from_ptr(n) }.to_string_lossy().into_owned() }
            })
            .collect()
    }

    /// Each keymap has a context of its own, which it keeps alive: contexts belong to one
    /// thread at a time.
    fn load(x: &Xkb, keymap: impl FnOnce(*mut c_void) -> *mut c_void) -> Option<Keyboard> {
        let ctx = (x.context_new)(0);
        if ctx.is_null() {
            return None;
        }
        let keymap = keymap(ctx);
        (x.context_unref)(ctx);
        (!keymap.is_null()).then(|| Keyboard { keymap, state: (x.state_new)(keymap), plain: (x.state_new)(keymap) })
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

/// The desktop's keymap and active layout group, shared with an app's helper processes,
/// which have no keyboard of their own.
static DESKTOP: std::sync::Mutex<(Option<String>, u32)> = std::sync::Mutex::new((None, 0));

fn shared_keymap_file() -> Option<std::path::PathBuf> {
    let dir = match std::env::var_os("OBUNTU_MAC_IPC_RUNTIME_DIR").filter(|d| !d.is_empty()) {
        Some(d) => d.into(),
        None => std::path::PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?).join("obuntu-mac-aot-ipc"),
    };
    Some(dir.join("keymap.xkb"))
}

pub(crate) fn set_desktop_keymap(text: &str) {
    DESKTOP.lock().unwrap().0 = Some(text.to_owned());
    // Without the file, helpers use the system's default layout.
    let Some(file) = shared_keymap_file() else { return };
    let part = file.with_extension(format!("{}", std::process::id()));
    if std::fs::write(&part, text).and_then(|()| std::fs::rename(&part, &file)).is_err() {
        let _ = std::fs::remove_file(&part);
    }
}

pub(crate) fn set_desktop_group(group: u32) {
    DESKTOP.lock().unwrap().1 = group;
}

/// The desktop's keyboard, with no key held, and its active layout group.
pub fn desktop_keyboard() -> Option<(Keyboard, u32)> {
    let (text, group) = DESKTOP.lock().unwrap().clone();
    let text = text.or_else(|| std::fs::read_to_string(shared_keymap_file()?).ok());
    let kb = text.and_then(|t| Keyboard::from_keymap_text(&t)).or_else(Keyboard::system_default)?;
    Some((kb, group))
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
