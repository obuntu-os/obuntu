//! What Swift adds to `NSScanner` (`Scanner`), `NSFileHandle` (`FileHandle`) and
//! `NSUndoManager` (`UndoManager`). `self` is the object.

use crate::calendar_overlay::{class, give_string, ns, send, string, text_of};
use crate::codable::enums;
use crate::metadata::MetadataResponse;
use crate::rt::*;
use crate::swiftcc::SwiftFrame;
use obuntu_abi_foundation::icu;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Arc, OnceLock};

/// `Scanner.NumberRepresentation`: decimal, hexadecimal.
fn representation() -> u64 {
    static T: OnceLock<u64> = OnceLock::new();
    *T.get_or_init(|| enums::define(crate::gtype::module_descriptor("Foundation"), "NumberRepresentation", "So9NSScannerC10FoundationE20NumberRepresentationO", &[], 2))
}
extern "C" fn m_representation(_request: usize) -> MetadataResponse {
    MetadataResponse { value: representation() as *const c_void, state: 0 }
}
static DECIMAL: u32 = 0;
static HEXADECIMAL: u32 = 1;

/// Sends a `…intoString:` message and gives back the text, or nil.
fn scanned(f: &mut SwiftFrame, message: &str, argument: u64) {
    let mut out = 0u64;
    let found = send(f.self_, message, &[argument, &mut out as *mut u64 as u64]) & 0xff != 0;
    give_string(f, if found { text_of(out) } else { None });
}
/// Sends a message that fills in a number, and gives back `T?` in two words.
fn number(f: &mut SwiftFrame, message: &str) {
    let mut out = 0u64;
    let found = send(f.self_, message, &[&mut out as *mut u64 as u64]) & 0xff != 0;
    f.ret2(if found { out } else { 0 }, !found as u64);
}
fn is_hexadecimal(f: &SwiftFrame) -> bool {
    enum_case(representation(), f.arg(0)) == HEXADECIMAL
}
fn units(scanner: u64) -> Vec<u16> {
    text_of(send(scanner, "string", &[])).unwrap_or_default().encode_utf16().collect()
}

fn give_data(f: &mut SwiftFrame, object: u64) {
    let ty = known_type("10Foundation4DataV");
    let mut words = [0u64; 3];
    let p = words.as_mut_ptr() as u64;
    let found = object != 0 && crate::from_objc::bridge(object, ty, p);
    store_nil(ty, p, !found);
    f.ret2(words[0], words[1]);
}
/// Runs a method whose last argument is an `NSError **`, throwing what it reports.
fn trying(f: &mut SwiftFrame, message: &str, arguments: &[u64]) -> u64 {
    let mut error = 0u64;
    let mut all = arguments.to_vec();
    all.push(&mut error as *mut u64 as u64);
    let r = send(f.self_, message, &all);
    if error != 0 {
        f.error = retain(error);
    }
    r
}

macro_rules! functions {
    ($($entry:ident, $body:ident, [$($symbol:literal),*], |$f:ident| $e:expr;)*) => {
        $(
            extern "C" fn $body($f: &mut SwiftFrame) {
                $e
            }
            crate::swift_entry!($entry, $body);
        )*
        fn register_functions(syms: &mut HashMap<&'static str, usize>) {
            $($(syms.insert(concat!("_$sSo", $symbol), crate::swift_entry_addr!($entry));)*)*
        }
    };
}
functions! {
    // --- Scanner
    obuntu_aot_scan_exact, s_exact, ["9NSScannerC10FoundationE10scanStringySSSgSSF"], |f| scanned(f, "scanString:intoString:", ns(&string(f, 0)));
    obuntu_aot_scan_up_to, s_up_to, ["9NSScannerC10FoundationE14scanUpToStringySSSgSSF"], |f| scanned(f, "scanUpToString:intoString:", ns(&string(f, 0)));
    obuntu_aot_scan_set, s_set, ["9NSScannerC10FoundationE14scanCharacters4fromSSSgAC12CharacterSetV_tF"], |f|
        scanned(f, "scanCharactersFromSet:intoString:", rd64(f.arg(0)));
    obuntu_aot_scan_up_to_set, s_up_to_set, ["9NSScannerC10FoundationE18scanUpToCharacters4fromSSSgAC12CharacterSetV_tF"], |f|
        scanned(f, "scanUpToCharactersFromSet:intoString:", rd64(f.arg(0)));
    obuntu_aot_scan_character, s_character, ["9NSScannerC10FoundationE13scanCharacterSJSgyF"], |f| {
        // Characters to be skipped are, first.
        let skipped = send(f.self_, "charactersToBeSkipped", &[]);
        if skipped != 0 {
            send(f.self_, "setCharactersToBeSkipped:", &[0]);
            send(f.self_, "scanCharactersFromSet:intoString:", &[skipped, 0]);
            send(f.self_, "setCharactersToBeSkipped:", &[skipped]);
        }
        let (all, at) = (units(f.self_), send(f.self_, "scanLocation", &[]) as usize);
        let rest = all.get(at..).unwrap_or_default();
        let n = icu::first_character(rest);
        send(f.self_, "setScanLocation:", &[(at + n) as u64]);
        give_string(f, (n > 0).then(|| String::from_utf16_lossy(&rest[..n])));
    };
    obuntu_aot_scan_double, s_double, ["9NSScannerC10FoundationE10scanDouble14representationSdSgAbCE20NumberRepresentationO_tF"], |f| {
        if !is_hexadecimal(f) {
            return number(f, "scanDouble:");
        }
        number(f, "scanHexLongLong:");
        f.ret[0] = (f.ret[0] as f64).to_bits();
    };
    obuntu_aot_scan_int, s_int, [
        "9NSScannerC10FoundationE7scanInt14representationSiSgAbCE20NumberRepresentationO_tF", "9NSScannerC10FoundationE9scanInt6414representations0E0VSgAbCE20NumberRepresentationO_tF"
    ], |f| {
        let message = if is_hexadecimal(f) { "scanHexLongLong:" } else { "scanLongLong:" };
        number(f, message);
    };
    // An index into the text's UTF-8, on a character's edge.
    obuntu_aot_scan_index, s_index, ["9NSScannerC10FoundationE12currentIndexSS0D0Vvg"], |f| {
        let (all, at) = (units(f.self_), send(f.self_, "scanLocation", &[]) as usize);
        let bytes = String::from_utf16_lossy(&all[..at.min(all.len())]).len() as u64;
        f.ret1(bytes << 16 | 1);
    };
    obuntu_aot_scan_set_index, s_set_index, ["9NSScannerC10FoundationE12currentIndexSS0D0Vvs"], |f| {
        const IN_UTF16: u64 = 1 << 3;
        let (index, text) = (f.arg(0), text_of(send(f.self_, "string", &[])).unwrap_or_default());
        let at = (index >> 16) as usize;
        let units = if index & IN_UTF16 != 0 { at } else { text.get(..at).map_or(usize::MAX, |t| t.encode_utf16().count()) };
        send(f.self_, "setScanLocation:", &[units as u64]);
    };

    // --- FileHandle
    obuntu_aot_file_read, h_read, ["12NSFileHandleC10FoundationE4read9upToCountAC4DataVSgSi_tKF"], |f| {
        let d = trying(f, "readDataUpToLength:error:", &[f.arg(0)]);
        // Nothing at all is the end of the file.
        give_data(f, if d != 0 && send(d, "length", &[]) == 0 && f.arg(0) != 0 { 0 } else { d });
    };
    obuntu_aot_file_read_all, h_read_all, ["12NSFileHandleC10FoundationE9readToEndAC4DataVSgyKF"], |f| {
        let d = trying(f, "readDataToEndOfFileAndReturnError:", &[]);
        give_data(f, if d != 0 && send(d, "length", &[]) == 0 { 0 } else { d });
    };
    // write(contentsOf:): arg0 = &data, arg1 = its type
    obuntu_aot_file_write, h_write, ["12NSFileHandleC10FoundationE5write10contentsOfyx_tKAC12DataProtocolRzlF"], |f| {
        let ty = f.arg(1);
        let own = if ty == known_type("10Foundation4DataV") {
            crate::bridge_values::bridge_value_at(f.arg(0) as *const c_void, ty as *const c_void) as u64
        } else if ty == array_of(known_type("s5UInt8V")) {
            let bytes = rd64(f.arg(0));
            send(send(class(c"NSData"), "alloc", &[]), "initWithBytes:length:", &[bytes + 32, rd64(bytes + 16)])
        } else {
            fatal(&format!("FileHandle cannot write a {}", type_name(ty)))
        };
        trying(f, "writeData:error:", &[own]);
        release(own);
    };
    obuntu_aot_file_to_end, h_to_end, ["12NSFileHandleC10FoundationE9seekToEnds6UInt64VyKF"], |f| {
        let mut at = 0u64;
        trying(f, "seekToEndReturningOffset:error:", &[&mut at as *mut u64 as u64]);
        f.ret1(at);
    };
    obuntu_aot_file_offset, h_offset, ["12NSFileHandleC10FoundationE6offsets6UInt64VyKF"], |f| {
        let mut at = 0u64;
        trying(f, "getOffset:error:", &[&mut at as *mut u64 as u64]);
        f.ret1(at);
    };

    // --- UndoManager.registerUndo(withTarget:handler:): arg0 = target, arg1-2 = the function
    obuntu_aot_undo_register, u_register, ["13NSUndoManagerC10FoundationE12registerUndo10withTarget7handleryx_yxctRlzClF"], |f| {
        struct Handler(u64, u64);
        impl Drop for Handler {
            fn drop(&mut self) {
                release(self.1);
            }
        }
        let h = Handler(f.arg(1), retain(f.arg(2)));
        obuntu_abi_foundation::undo::register_undo(f.self_ as *mut c_void, f.arg(0) as *mut c_void, Arc::new(move |target| {
            let h = &h;
            // The function's own values come in the register methods have `self` in.
            call(h.0, h.1, 0, &[target]);
        }));
    };
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    register_functions(syms);
    let ty = representation();
    let stem = "_$sSo9NSScannerC10FoundationE20NumberRepresentationO";
    for (end, value) in [
        ("Ma", m_representation as *const () as usize),
        ("Mn", descriptor_of(ty) as usize),
        ("N", ty as usize),
        ("7decimalyA2EmFWC", &DECIMAL as *const u32 as usize),
        ("11hexadecimalyA2EmFWC", &HEXADECIMAL as *const u32 as usize),
    ] {
        syms.insert(format!("{stem}{end}").leak(), value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stdlib::SwiftString;

    #[test]
    fn swift_scans_reads_and_undoes() {
        let mut syms = HashMap::new();
        crate::register_symbols(&mut syms);
        let f = |name: &str| syms[format!("_$sSo{name}").as_str()] as u64;
        let said = |r: crate::swiftcc::SwiftReturn| (r.ints[1] != 0).then(|| SwiftString { count_and_flags: r.ints[0], object: r.ints[1] }.to_utf8_string());
        let s = send(class(c"NSScanner"), "scannerWithString:", &[ns(" é👩‍👩‍👧 12.5 ff rest")]);
        let character = || said(call(f("9NSScannerC10FoundationE13scanCharacterSJSgyF"), s, 0, &[]));
        assert_eq!((character().as_deref(), character().as_deref()), (Some("é"), Some("👩‍👩‍👧")));
        assert_eq!(call(f("9NSScannerC10FoundationE12currentIndexSS0D0Vvg"), s, 0, &[]).ints[0] >> 16, 21);
        let kind = Box::leak(Box::new([0u64; 2])).as_mut_ptr() as u64;
        enum_inject(representation(), kind, DECIMAL);
        let double = "9NSScannerC10FoundationE10scanDouble14representationSdSgAbCE20NumberRepresentationO_tF";
        let r = call(f(double), s, 0, &[kind]);
        assert_eq!((f64::from_bits(r.ints[0]), r.ints[1] & 1), (12.5, 0));
        assert_eq!(call(f(double), s, 0, &[kind]).ints[1] & 1, 1);
        enum_inject(representation(), kind, HEXADECIMAL);
        assert_eq!(call(f("9NSScannerC10FoundationE7scanInt14representationSiSgAbCE20NumberRepresentationO_tF"), s, 0, &[kind]).ints[0], 255);

        let missing = send(class(c"NSFileHandle"), "fileHandleWithNullDevice", &[]);
        assert_eq!(call(f("12NSFileHandleC10FoundationE9readToEndAC4DataVSgyKF"), missing, 0, &[]).error, 0);
        let closed = send(send(class(c"NSFileHandle"), "alloc", &[]), "initWithFileDescriptor:", &[-1i64 as u64]);
        assert_ne!(call(f("12NSFileHandleC10FoundationE9seekToEnds6UInt64VyKF"), closed, 0, &[]).error, 0);
    }
}
