//! Exported data symbols (CFString constants, small structs) for the audio/video frameworks.
//! The loader binds a data import to the *address* of a cell; the app loads the value from it.

use crate::frameworks::corefoundation::cf::bridge;
use std::collections::HashMap;
use std::sync::atomic::AtomicU64;
use std::sync::Mutex;

static CELLS: Mutex<Option<HashMap<String, u64>>> = Mutex::new(None);

/// Address of a pointer-sized cell holding an immortal CFString `text` (one per distinct text+key).
pub fn str_cell(key: &str, text: &str) -> u64 {
    let mut g = CELLS.lock().unwrap_or_else(|e| e.into_inner());
    let m = g.get_or_insert_with(HashMap::new);
    if let Some(a) = m.get(key) {
        return *a;
    }
    let cell: &'static AtomicU64 = Box::leak(Box::new(AtomicU64::new(bridge::str_immortal(text) as u64)));
    let a = cell as *const AtomicU64 as u64;
    m.insert(key.to_string(), a);
    a
}

/// Address of a leaked copy of `bytes` (struct constants such as kCMTimeZero).
pub fn data_cell(key: &str, bytes: &[u8]) -> u64 {
    let mut g = CELLS.lock().unwrap_or_else(|e| e.into_inner());
    let m = g.get_or_insert_with(HashMap::new);
    if let Some(a) = m.get(key) {
        return *a;
    }
    let mut v: Vec<u8> = bytes.to_vec();
    v.resize(v.len().max(8).div_ceil(8) * 8, 0);
    let b: &'static mut [u8] = Box::leak(v.into_boxed_slice());
    let a = b.as_ptr() as u64;
    m.insert(key.to_string(), a);
    a
}

/// Cell holding an arbitrary 64-bit value (an object pointer created at first use).
pub fn u64_cell(key: &str, make: impl FnOnce() -> u64) -> u64 {
    {
        let g = CELLS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(m) = g.as_ref() {
            if let Some(a) = m.get(key) {
                return *a;
            }
        }
    }
    let v = make();
    let cell: &'static AtomicU64 = Box::leak(Box::new(AtomicU64::new(v)));
    let a = cell as *const AtomicU64 as u64;
    CELLS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(key.to_string(), a);
    a
}
