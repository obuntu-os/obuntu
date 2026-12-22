//! Accessibility state from AT-SPI (the Linux accessibility bus).

use crate::frameworks::session_bus::{self, Body, Val};

/// `org.a11y.Status.ScreenReaderEnabled` (set by Orca and other screen readers).
pub fn screen_reader_enabled() -> bool {
    let mut b = Body::new();
    b.str("org.a11y.Status");
    b.str("ScreenReaderEnabled");
    match session_bus::call("org.a11y.Bus", "/org/a11y/bus", "org.freedesktop.DBus.Properties", "Get", "ss", b.as_bytes()) {
        Ok(r) => match r.values.first() {
            Some(Val::Variant(v)) => matches!(**v, Val::Bool(true)),
            Some(Val::Bool(b)) => *b,
            _ => false,
        },
        Err(_) => false,
    }
}
