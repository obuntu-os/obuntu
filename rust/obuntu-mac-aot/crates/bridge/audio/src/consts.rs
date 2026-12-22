//! Exported data symbols: a data import binds to the address of a cell the app loads from.

use obuntu_abi_foundation::strings::nsstring_from_str;
use obuntu_abi_objc::runtime::pin_objc_immortal;
use std::collections::HashMap;

/// Address of a cell holding a process-lifetime string object.
pub fn str_cell(text: &str) -> usize {
    let s = pin_objc_immortal(nsstring_from_str(text)) as usize;
    Box::leak(Box::new(s)) as *const usize as usize
}

/// Address of a process-lifetime copy of a plain value (`kCMTimeZero` and similar).
pub fn value_cell<T: Copy>(v: T) -> usize {
    Box::leak(Box::new(v)) as *const T as usize
}

/// Registers string constants given as `(symbol, text)`.
pub fn register_strings(syms: &mut HashMap<&'static str, usize>, table: &[(&'static str, &str)]) {
    for (sym, text) in table {
        syms.insert(sym, str_cell(text));
    }
}
