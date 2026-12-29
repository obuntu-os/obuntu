//! `print`, `debugPrint` and writing values to text streams.

use crate::protocols::describe_value;
use crate::rt::*;
use crate::stdlib::SwiftString;
use crate::swiftcc::SwiftFrame;
use std::collections::HashMap;
use std::io::Write;

/// Writes `text` to the stream at `stream`, of type `ty`, by its `TextOutputStream` table.
fn write_to(stream: u64, ty: u64, table: u64, text: &str) {
    let s = SwiftString::from_bytes(text.as_bytes());
    // The conformances apps get from us are of strings, and `write(_:)` comes first in them.
    call(rd64(table + 8), stream, 0, &[s.count_and_flags, s.object, ty, table]);
    crate::heap::swift_bridgeObjectRelease(s.object as *mut _);
}
fn string(f: &SwiftFrame, at: usize) -> String {
    SwiftString { count_and_flags: f.arg(at), object: f.arg(at + 1) }.to_utf8_string()
}
/// The text of `items` (an `[Any]`), with arguments 1-2 between them and 3-4 at the end.
fn line(f: &SwiftFrame, debug: bool) -> String {
    let any = crate::stdlib::stdlib_types().t_any.meta as u64;
    let (separator, terminator) = (string(f, 1), string(f, 3));
    let items = crate::combine::sources::array_elements(f.arg(0), any);
    let texts: Vec<String> = items.iter().map(|v| describe_value(v.p(), any, debug)).collect();
    texts.join(&separator) + &terminator
}
fn to_stdout(text: &str) {
    // As in Swift, output that cannot be written is dropped.
    let _ = std::io::stdout().write_all(text.as_bytes());
}

macro_rules! functions {
    ($($symbol:literal, $entry:ident, $body:ident, |$f:ident| $e:expr;)*) => {
        $(
            extern "C" fn $body($f: &mut SwiftFrame) {
                $e
            }
            crate::swift_entry!($entry, $body);
        )*
        pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
            syms.extend([$(($symbol, crate::swift_entry_addr!($entry))),*]);
        }
    };
}
functions! {
    "_$ss5print_9separator10terminatoryypd_S2StF", obuntu_aot_print, b_print, |f| to_stdout(&line(f, false));
    "_$ss10debugPrint_9separator10terminatoryypd_S2StF", obuntu_aot_debug_print, b_debug_print, |f| to_stdout(&line(f, true));
    // arg5 = &stream, arg6 = its type, arg7 = its conformance
    "_$ss10debugPrint_9separator10terminator2toyypd_S2Sxzts16TextOutputStreamRzlF", obuntu_aot_debug_print_to, b_debug_print_to, |f| {
        let text = line(f, true);
        write_to(f.arg(5), f.arg(6), f.arg(7), &text);
    };
    // _print_unlocked(_:_:): arg0 = &value, arg1 = &stream, arg2-3 = their types, arg4 = conformance
    "_$ss15_print_unlockedyyx_q_zts16TextOutputStreamR_r0_lF", obuntu_aot_print_unlocked, b_print_unlocked, |f| {
        write_to(f.arg(1), f.arg(3), f.arg(4), &describe_value(f.arg(0), f.arg(2), false));
    };
    // write(to:): the number itself, arg0 = &stream, arg1 = its type, arg2 = conformance
    "_$sSd5write2toyxz_ts16TextOutputStreamRzlF", obuntu_aot_double_write, b_double_write, |f| {
        let v = f.f64_arg(0);
        write_to(f.arg(0), f.arg(1), f.arg(2), &describe_value(&v as *const f64 as u64, known_type("Sd"), false));
    };
    "_$sSf5write2toyxz_ts16TextOutputStreamRzlF", obuntu_aot_float_write, b_float_write, |f| {
        let v = f.xmm[0];
        write_to(f.arg(0), f.arg(1), f.arg(2), &describe_value(&v as *const u64 as u64, known_type("Sf"), false));
    };
    // Character: arg0 = &stream, arg1-2 = the character, a string; arg3 = the stream's type
    "_$sSJ5write2toyxz_ts16TextOutputStreamRzlF", obuntu_aot_character_write, b_character_write, |f| {
        write_to(f.arg(0), f.arg(3), f.arg(4), &string(f, 1));
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_written_into_strings() {
        let mut syms = HashMap::new();
        crate::register_symbols(&mut syms);
        let text = SwiftString::from_bytes(b"n = ");
        let mut stream = [text.count_and_flags, text.object];
        let value = 42u64;
        let table = syms["_$sSSs16TextOutputStreamsWP"] as u64;
        let print = syms["_$ss15_print_unlockedyyx_q_zts16TextOutputStreamR_r0_lF"] as u64;
        call(print, 0, 0, &[&value as *const u64 as u64, stream.as_mut_ptr() as u64, known_type("Si"), known_type("SS"), table]);
        assert_eq!(SwiftString { count_and_flags: stream[0], object: stream[1] }.to_utf8_string(), "n = 42");
    }
}
