//! Text in the encodings there were before Unicode, converted by the C library.

use std::ffi::{c_char, c_int, c_void, CString};

extern "C" {
    fn iconv_open(to: *const c_char, from: *const c_char) -> *mut c_void;
    fn iconv(cd: *mut c_void, from: *mut *const u8, left: *mut usize, to: *mut *mut u8, room: *mut usize) -> usize;
    fn iconv_close(cd: *mut c_void) -> c_int;
}

/// Core Foundation's numbers for encodings and Foundation's, with their names on the net.
pub(crate) const ENCODINGS: &[(u32, usize, &str)] = &[
    (0x0800_0100, 4, "utf-8"),
    (0x0600, 1, "us-ascii"),
    (0x0201, 5, "iso-8859-1"),
    (0x0202, 9, "iso-8859-2"),
    (0x0100, 10, "utf-16"),
    (0x1000_0100, 0x9000_0100, "utf-16be"),
    (0x1400_0100, 0x9400_0100, "utf-16le"),
    (0x0C00_0100, 0x8C00_0100, "utf-32"),
    (0x1800_0100, 0x9800_0100, "utf-32be"),
    (0x1C00_0100, 0x9C00_0100, "utf-32le"),
    (0x0500, 12, "windows-1252"),
    (0x0501, 15, "windows-1250"),
    (0x0502, 11, "windows-1251"),
    (0x0503, 13, "windows-1253"),
    (0x0504, 14, "windows-1254"),
    (0x0000, 30, "macintosh"),
    (0x0A01, 8, "shift_jis"),
    (0x0920, 3, "euc-jp"),
    (0x0820, 21, "iso-2022-jp"),
    (0x0203, 0x8000_0203, "iso-8859-3"),
    (0x0204, 0x8000_0204, "iso-8859-4"),
    (0x0205, 0x8000_0205, "iso-8859-5"),
    (0x0206, 0x8000_0206, "iso-8859-6"),
    (0x0207, 0x8000_0207, "iso-8859-7"),
    (0x0208, 0x8000_0208, "iso-8859-8"),
    (0x0209, 0x8000_0209, "iso-8859-9"),
    (0x020F, 0x8000_020F, "iso-8859-15"),
    (0x0505, 0x8000_0505, "windows-1255"),
    (0x0506, 0x8000_0506, "windows-1256"),
    (0x0507, 0x8000_0507, "windows-1257"),
    (0x0508, 0x8000_0508, "windows-1258"),
    (0x0A02, 0x8000_0A02, "koi8-r"),
    (0x0A03, 0x8000_0A03, "big5"),
    (0x0632, 0x8000_0632, "gb18030"),
    (0x0930, 0x8000_0930, "gb2312"),
    (0x0940, 0x8000_0940, "euc-kr"),
];

fn name(encoding: usize) -> Option<CString> {
    ENCODINGS.iter().find(|e| e.1 == encoding).and_then(|e| CString::new(e.2.to_uppercase()).ok())
}
/// What does not convert is a question mark if that may be, or else there is no result.
fn convert(bytes: &[u8], from: &CString, to: &CString, unit: impl Fn(&[u8]) -> usize, lossy: bool) -> Option<Vec<u8>> {
    let cd = unsafe { iconv_open(to.as_ptr(), from.as_ptr()) };
    if cd as isize == -1 {
        return None;
    }
    let mut out = vec![0u8; bytes.len() * 4 + 16];
    let (mut p, mut left, mut at) = (bytes.as_ptr(), bytes.len(), 0);
    let mut ok = true;
    loop {
        let (mut o, mut room) = (unsafe { out.as_mut_ptr().add(at) }, out.len() - at);
        let r = unsafe { iconv(cd, if left == 0 { std::ptr::null_mut() } else { &mut p }, &mut left, &mut o, &mut room) };
        at = out.len() - room;
        if r != usize::MAX {
            if left == 0 && p as usize == bytes.as_ptr() as usize + bytes.len() {
                // The last call puts what a state in the text needs at its end.
                let (mut o, mut room) = (unsafe { out.as_mut_ptr().add(at) }, out.len() - at);
                unsafe { iconv(cd, std::ptr::null_mut(), &mut left, &mut o, &mut room) };
                at = out.len() - room;
                break;
            }
            continue;
        }
        const TOO_SMALL: i32 = 7;
        if std::io::Error::last_os_error().raw_os_error() == Some(TOO_SMALL) {
            out.resize(out.len() * 2, 0);
        } else if lossy {
            let rest = &bytes[bytes.len() - left..];
            let n = unit(rest).clamp(1, left);
            p = unsafe { p.add(n) };
            left -= n;
            if at == out.len() {
                out.push(0);
            }
            out[at] = b'?';
            at += 1;
        } else {
            ok = false;
            break;
        }
    }
    unsafe { iconv_close(cd) };
    out.truncate(at);
    ok.then_some(out)
}
fn utf8() -> CString {
    CString::from(c"UTF-8")
}
const ASCII: usize = 1;
const UTF8: usize = 4;
/// Text in an encoding other than one of 16 or 32 bits; `None` if it has characters that are
/// not in it, or the encoding is not known.
pub(crate) fn encode(s: &str, encoding: usize, lossy: bool) -> Option<Vec<u8>> {
    match encoding {
        UTF8 => Some(s.as_bytes().to_vec()),
        ASCII if s.is_ascii() => Some(s.as_bytes().to_vec()),
        ASCII => lossy.then(|| s.chars().map(|c| if c.is_ascii() { c as u8 } else { b'?' }).collect()),
        _ => {
            let width = |b: &[u8]| 1 + b.iter().skip(1).take_while(|b| **b & 0xc0 == 0x80).count();
            convert(s.as_bytes(), &utf8(), &name(encoding)?, width, lossy)
        }
    }
}
pub(crate) fn decode(b: &[u8], encoding: usize) -> Option<String> {
    match encoding {
        UTF8 => String::from_utf8(b.to_vec()).ok(),
        ASCII => b.is_ascii().then(|| String::from_utf8_lossy(b).into_owned()),
        _ => String::from_utf8(convert(b, &name(encoding)?, &utf8(), |_| 1, false)?).ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_goes_to_other_encodings_and_back() {
        for (encoding, s, bytes) in [
            (5, "Grüße", &b"Gr\xfc\xdfe"[..]),
            (12, "“€”", b"\x93\x80\x94"),
            (30, "é†", b"\x8e\xa0"),
            (8, "日本", b"\x93\xfa\x96\x7b"),
            (0x8000_0A02, "Да", b"\xe4\xc1"),
        ] {
            assert_eq!(encode(s, encoding, false).as_deref(), Some(bytes), "{encoding}");
            assert_eq!(decode(bytes, encoding).as_deref(), Some(s));
        }
        assert_eq!(encode("a日b", 5, false), None);
        assert_eq!(encode("a日b", 5, true).as_deref(), Some(&b"a?b"[..]));
        assert_eq!(encode("é", 1, false), None);
        assert_eq!(decode(b"\xff\xfe", 4), None);
        assert_eq!(encode("", 5, false), Some(Vec::new()));
        assert!(encode("ab", 0x1234, true).is_none());
    }
}
