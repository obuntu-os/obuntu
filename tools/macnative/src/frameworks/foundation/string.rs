//! NSString, NSMutableString and NSConstantString. Instances are CFStrings.

use super::super::corefoundation::cf::bridge;
use super::super::objc;
use super::support::*;

pub fn register() {
    let s = Class::new("NSString", "NSObject")
        .toll()
        .meta("alloc", str_alloc as *const (), "@@:")
        .meta("new", alloc_then_init as *const (), "@@:")
        .meta("allocWithZone:", str_alloc_zone as *const (), "@@:^@")
        .meta("string", str_empty as *const (), "@@:")
        .meta("stringWithString:", str_with_string as *const (), "@@:@")
        .meta("stringWithUTF8String:", str_with_utf8 as *const (), "@@:*")
        .meta("stringWithCString:", str_with_utf8 as *const (), "@@:*")
        .meta("stringWithCString:length:", str_with_cstr_len as *const (), "@@:*Q")
        .meta("stringWithCString:encoding:", str_with_cstr as *const (), "@@:*Q")
        .meta("stringWithFormat:", str_with_format as *const (), "@@:@")
        .meta("stringWithCharacters:length:", str_with_chars as *const (), "@@:^SQ")
        .meta("localizedStringWithFormat:", str_with_format as *const (), "@@:@")
        .meta("defaultCStringEncoding", str_default_enc as *const (), "Q@:")
        .meta("availableStringEncodings", str_avail_encs as *const (), "^Q@:")
        .inst("init", str_init as *const (), "@@:")
        .inst("initWithString:", init_string as *const (), "@@:@")
        .inst("initWithUTF8String:", init_utf8 as *const (), "@@:*")
        .inst("initWithCString:", init_utf8 as *const (), "@@:*")
        .inst("initWithCString:encoding:", init_cstr_enc as *const (), "@@:*Q")
        .inst("initWithCString:length:", init_cstr_len as *const (), "@@:*Q")
        .inst("initWithFormat:", init_format as *const (), "@@:@")
        .inst("initWithFormat:arguments:", init_format_va as *const (), "@@:@^v")
        .inst("initWithFormat:locale:arguments:", init_format_locale_va as *const (), "@@:@@^v")
        .inst("initWithFormat:locale:", init_format_locale as *const (), "@@:@@")
        .inst("initWithBytes:length:encoding:", init_bytes as *const (), "@@:^vQQ")
        .inst("initWithBytesNoCopy:length:encoding:freeWhenDone:", init_bytes_nocopy as *const (), "@@:^vQQB")
        .inst("initWithData:encoding:", init_data as *const (), "@@:@Q")
        .inst("initWithCharacters:length:", init_chars as *const (), "@@:^SQ")
        .inst("length", str_length as *const (), "Q@:")
        .inst("characterAtIndex:", str_char as *const (), "S@:Q")
        .inst("getCharacters:", str_get_all_chars as *const (), "v@:^S")
        .inst("getCharacters:range:", str_get_chars as *const (), "v@:^S{_NSRange=QQ}")
        .inst("UTF8String", str_utf8 as *const (), "*@:")
        .inst("fileSystemRepresentation", str_utf8 as *const (), "*@:")
        .inst("getFileSystemRepresentation:maxLength:", str_get_fs_rep as *const (), "B@:*Q")
        .inst("cStringUsingEncoding:", str_utf8 as *const (), "*@:Q")
        .inst("cString", str_utf8 as *const (), "*@:")
        .inst("cStringLength", str_nbytes as *const (), "Q@:")
        .inst("lengthOfBytesUsingEncoding:", str_nbytes as *const (), "Q@:Q")
        .inst("maximumLengthOfBytesUsingEncoding:", str_nbytes_max as *const (), "Q@:Q")
        .inst("getCString:maxLength:encoding:", str_get_cstr as *const (), "B@:^cQQ")
        .inst("isEqualToString:", str_eq as *const (), "B@:@")
        .inst("compare:", str_cmp as *const (), "q@:@")
        .inst("compare:options:", str_cmp_opt as *const (), "q@:@Q")
        .inst("caseInsensitiveCompare:", str_cmp_case as *const (), "q@:@")
        .inst("localizedCompare:", str_cmp as *const (), "q@:@")
        .inst("localizedCaseInsensitiveCompare:", str_cmp_case as *const (), "q@:@")
        .inst("localizedStandardCompare:", str_cmp_case as *const (), "q@:@")
        .inst("hasPrefix:", str_prefix as *const (), "B@:@")
        .inst("hasSuffix:", str_suffix as *const (), "B@:@")
        .inst("containsString:", str_contains as *const (), "B@:@")
        .inst("localizedCaseInsensitiveContainsString:", str_contains_ci as *const (), "B@:@")
        .inst("localizedStandardContainsString:", str_contains_ci as *const (), "B@:@")
        .inst("rangeOfString:", str_range as *const (), "{_NSRange=QQ}@:@")
        .inst("rangeOfString:options:", str_range_opt as *const (), "{_NSRange=QQ}@:@Q")
        .inst("substringFromIndex:", str_from as *const (), "@@:Q")
        .inst("substringToIndex:", str_to as *const (), "@@:Q")
        .inst("substringWithRange:", str_sub as *const (), "@@:{_NSRange=QQ}")
        .inst("stringByAppendingString:", str_append_new as *const (), "@@:@")
        .inst("stringByAppendingFormat:", str_append_fmt as *const (), "@@:@")
        .inst("stringByPaddingToLength:withString:startingAtIndex:", str_padding as *const (), "@@:Q@Q")
        .inst("stringByReplacingOccurrencesOfString:withString:", str_replace_all as *const (), "@@:@@")
        .inst("stringByReplacingOccurrencesOfString:withString:options:range:", str_replace_opts as *const (), "@@:@@Q{_NSRange=QQ}")
        .inst("lowercaseString", str_lower as *const (), "@@:")
        .inst("uppercaseString", str_upper as *const (), "@@:")
        .inst("capitalizedString", str_cap as *const (), "@@:")
        .inst("integerValue", str_integer as *const (), "q@:")
        .inst("intValue", str_int as *const (), "i@:")
        .inst("longLongValue", str_integer as *const (), "q@:")
        .inst("floatValue", str_double as *const (), "f@:")
        .inst("doubleValue", str_double as *const (), "d@:")
        .inst("boolValue", str_bool as *const (), "B@:")
        .inst("componentsSeparatedByString:", str_split as *const (), "@@:@")
        .inst("componentsSeparatedByCharactersInSet:", str_split_set as *const (), "@@:@")
        .inst("stringByTrimmingCharactersInSet:", str_trim_set as *const (), "@@:@")
        .inst("rangeOfCharacterFromSet:", str_range_set as *const (), "{_NSRange=QQ}@:@")
        .inst("rangeOfCharacterFromSet:options:", str_range_set_opt as *const (), "{_NSRange=QQ}@:@Q")
        .inst("stringByAddingPercentEncodingWithAllowedCharacters:", str_pct_enc as *const (), "@@:@")
        .inst("stringByRemovingPercentEncoding", str_pct_dec as *const (), "@@:")
        .inst("dataUsingEncoding:", str_data as *const (), "@@:Q")
        .inst("dataUsingEncoding:allowLossyConversion:", str_data as *const (), "@@:QB")
        .inst("copy", str_copy as *const (), "@@:")
        .inst("copyWithZone:", str_copy_z as *const (), "@@:^v")
        .inst("mutableCopy", str_mut_copy as *const (), "@@:")
        .inst("mutableCopyWithZone:", str_mut_copy_z as *const (), "@@:^v")
        .inst("isAbsolutePath", path_abs as *const (), "B@:")
        .inst("lastPathComponent", path_last as *const (), "@@:")
        .inst("pathExtension", path_ext as *const (), "@@:")
        .inst("pathComponents", path_parts as *const (), "@@:")
        .inst("stringByDeletingLastPathComponent", path_del_last as *const (), "@@:")
        .inst("stringByDeletingPathExtension", path_del_ext as *const (), "@@:")
        .inst("stringByAppendingPathComponent:", path_add as *const (), "@@:@")
        .inst("stringByAppendingPathExtension:", path_add_ext as *const (), "@@:@")
        .inst("stringByStandardizingPath", path_std as *const (), "@@:")
        .inst("stringByExpandingTildeInPath", path_tilde as *const (), "@@:")
        .inst("stringByResolvingSymlinksInPath", path_sym as *const (), "@@:")
        .inst("stringByAbbreviatingWithTildeInPath", path_abbr as *const (), "@@:")
        .inst("stringByPaddingToLength:withString:startingAtIndex:", str_pad as *const (), "@@:Q@Q")
        .inst("precomposedStringWithCanonicalMapping", str_nfc as *const (), "@@:")
        .inst("precomposedStringWithCompatibilityMapping", str_nfkc as *const (), "@@:")
        .inst("decomposedStringWithCanonicalMapping", str_nfd as *const (), "@@:")
        .inst("decomposedStringWithCompatibilityMapping", str_nfkd as *const (), "@@:")
        .inst("writeToURL:atomically:encoding:error:", str_write_url as *const (), "B@:@BQ^@")
        .inst("writeToFile:atomically:encoding:error:", str_write_file as *const (), "B@:@BQ^@")
        .inst("initWithContentsOfURL:encoding:error:", str_init_url as *const (), "@@:@Q^@")
        .inst("initWithContentsOfFile:encoding:error:", str_init_file as *const (), "@@:@Q^@")
        .inst("initWithContentsOfURL:usedEncoding:error:", str_init_url_used as *const (), "@@:@^Q^@")
        .inst("initWithContentsOfFile:usedEncoding:error:", str_init_file_used as *const (), "@@:@^Q^@")
        .meta("stringWithContentsOfURL:encoding:error:", str_with_url as *const (), "@@:@Q^@")
        .meta("stringWithContentsOfFile:encoding:error:", str_with_file as *const (), "@@:@Q^@")
        .meta("stringWithContentsOfURL:usedEncoding:error:", str_with_url_used as *const (), "@@:@^Q^@")
        .meta("stringWithContentsOfFile:usedEncoding:error:", str_with_file_used as *const (), "@@:@^Q^@");
    let _ = s;
    let m = Class::new("NSMutableString", "NSString")
        .meta("alloc", str_alloc as *const (), "@@:")
        .meta("allocWithZone:", str_alloc_zone as *const (), "@@:^@")
        .meta("string", str_empty as *const (), "@@:")
        .meta("stringWithString:", str_with_string as *const (), "@@:@")
        .meta("stringWithCapacity:", str_empty as *const (), "@@:Q")
        .inst("initWithCapacity:", mut_init_cap as *const (), "@@:Q")
        .inst("appendString:", mut_append as *const (), "v@:@")
        .inst("appendFormat:", mut_append_fmt as *const (), "v@:@")
        .inst("setString:", mut_set as *const (), "v@:@")
        .inst("insertString:atIndex:", mut_insert as *const (), "v@:@Q")
        .inst("deleteCharactersInRange:", mut_delete as *const (), "v@:{_NSRange=QQ}")
        .inst("replaceCharactersInRange:withString:", mut_replace as *const (), "v@:{_NSRange=QQ}@")
        .inst("replaceOccurrencesOfString:withString:options:range:", mut_replace_all as *const (), "Q@:@:@Q{_NSRange=QQ}");
    let _ = m;
    let _ = Class::new("NSConstantString", "NSString");
    let _ = objc::class_by_name("NSString");
}

fn mutable_class(cls: u64) -> bool {
    inherits(cls, "NSMutableString")
}

fn adopt(this: u64, text: &str) -> u64 {
    let cls = objc::object_get_class(this);
    let made = stamp(bridge::str_new(text, mutable_class(cls)) as u64, cls);
    if this != 0 && this != made {
        release_msg(this);
    }
    made
}

unsafe extern "C" fn mut_init_cap(this: u64, _: u64, _cap: u64) -> u64 {
    adopt(this, "")
}

unsafe extern "C" fn str_alloc(cls: u64, _: u64) -> u64 {
    stamp(bridge::str_new("", mutable_class(cls)) as u64, cls)
}
unsafe extern "C" fn str_alloc_zone(cls: u64, _: u64, _: u64) -> u64 {
    str_alloc(cls, 0)
}
unsafe extern "C" fn str_empty(cls: u64, _: u64) -> u64 {
    autorelease(str_alloc(cls, 0))
}
unsafe extern "C" fn str_with_string(cls: u64, _: u64, other: u64) -> u64 {
    autorelease(stamp(bridge::str_new(&text(other), mutable_class(cls)) as u64, if mutable_class(cls) { cls } else { class("NSString") }))
}
/// An autoreleased string of the receiving class: `+[NSMutableString stringWith…]` answers a
/// mutable string, `+[NSString stringWith…]` an immutable one.
fn str_of_class(cls: u64, text: &str) -> u64 {
    let mutable = mutable_class(cls);
    autorelease(stamp(bridge::str_new(text, mutable) as u64, if mutable { cls } else { class("NSString") }))
}
unsafe extern "C" fn str_with_utf8(cls: u64, _: u64, p: u64) -> u64 {
    str_of_class(cls, &cstr(p))
}
unsafe extern "C" fn str_with_cstr(cls: u64, _: u64, p: u64, _enc: u64) -> u64 {
    str_with_utf8(cls, 0, p)
}
unsafe extern "C" fn str_with_format(cls: u64, _: u64, fmt: u64, mut ap: ...) -> u64 {
    let made = format_obj(fmt, &mut ap);
    if made == 0 || !mutable_class(cls) {
        return made;
    }
    str_of_class(cls, &text(made))
}
unsafe extern "C" fn str_with_chars(cls: u64, _: u64, chars: *const u16, n: u64) -> u64 {
    let units = if chars.is_null() || n == 0 { Vec::new() } else { std::slice::from_raw_parts(chars, n as usize).to_vec() };
    str_of_class(cls, &String::from_utf16_lossy(&units))
}
unsafe extern "C" fn str_init(this: u64, _: u64) -> u64 {
    this
}
unsafe extern "C" fn init_string(this: u64, _: u64, other: u64) -> u64 {
    adopt(this, &text(other))
}
unsafe extern "C" fn init_utf8(this: u64, _: u64, p: u64) -> u64 {
    adopt(this, &cstr(p))
}
unsafe extern "C" fn init_cstr_enc(this: u64, _: u64, p: u64, _enc: u64) -> u64 {
    adopt(this, &cstr(p))
}
unsafe extern "C" fn init_cstr_len(this: u64, _: u64, p: u64, len: usize) -> u64 {
    if p == 0 || len == 0 {
        return adopt(this, "");
    }
    let b = unsafe { std::slice::from_raw_parts(p as *const u8, len) };
    adopt(this, &String::from_utf8_lossy(b))
}
unsafe extern "C" fn str_with_cstr_len(cls: u64, _: u64, p: u64, len: usize) -> u64 {
    let s = if p == 0 || len == 0 {
        String::new()
    } else {
        String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(p as *const u8, len) }).into_owned()
    };
    let made = bridge::str_new(&s, mutable_class(cls)) as u64;
    autorelease(stamp(made, cls))
}
unsafe extern "C" fn init_format(this: u64, _: u64, fmt: u64, mut ap: ...) -> u64 {
    let made = bridge::str_format(fmt as _, &mut ap) as u64;
    let cls = objc::object_get_class(this);
    let made = stamp(made, cls);
    if this != made {
        release_msg(this);
    }
    made
}
unsafe extern "C" fn init_format_va(this: u64, _: u64, fmt: u64, mut ap: std::ffi::VaList) -> u64 {
    let made = bridge::str_format(fmt as _, &mut ap) as u64;
    let cls = objc::object_get_class(this);
    let made = stamp(made, cls);
    if this != made {
        release_msg(this);
    }
    made
}
unsafe extern "C" fn init_format_locale_va(this: u64, _: u64, fmt: u64, _loc: u64, mut ap: std::ffi::VaList) -> u64 {
    let made = bridge::str_format(fmt as _, &mut ap) as u64;
    let cls = objc::object_get_class(this);
    let made = stamp(made, cls);
    if this != made {
        release_msg(this);
    }
    made
}
unsafe extern "C" fn init_format_locale(this: u64, _: u64, fmt: u64, _loc: u64, mut ap: ...) -> u64 {
    let made = bridge::str_format(fmt as _, &mut ap) as u64;
    let cls = objc::object_get_class(this);
    let made = stamp(made, cls);
    if this != made {
        release_msg(this);
    }
    made
}
unsafe extern "C" fn init_bytes(this: u64, _: u64, ptr: *const u8, n: u64, enc: u64) -> u64 {
    let bytes = if ptr.is_null() || n == 0 { &[][..] } else { std::slice::from_raw_parts(ptr, n as usize) };
    adopt(this, &decode_bytes(bytes, enc))
}
unsafe extern "C" fn init_bytes_nocopy(this: u64, _: u64, ptr: *const u8, n: u64, enc: u64, free_when_done: u8) -> u64 {
    let bytes = if ptr.is_null() || n == 0 { &[][..] } else { std::slice::from_raw_parts(ptr, n as usize) };
    let s = decode_bytes(bytes, enc);
    if free_when_done != 0 && !ptr.is_null() {
        extern "C" {
            fn free(p: *mut std::ffi::c_void);
        }
        free(ptr as *mut std::ffi::c_void);
    }
    adopt(this, &s)
}
unsafe extern "C" fn init_data(this: u64, _: u64, data: u64, enc: u64) -> u64 {
    let bytes = bridge::data_bytes(data as _).unwrap_or_default();
    adopt(this, &decode_bytes(&bytes, enc))
}
unsafe extern "C" fn init_chars(this: u64, _: u64, chars: *const u16, n: u64) -> u64 {
    let units = if chars.is_null() || n == 0 { Vec::new() } else { std::slice::from_raw_parts(chars, n as usize).to_vec() };
    adopt(this, &String::from_utf16_lossy(&units))
}

fn decode_bytes(bytes: &[u8], enc: u64) -> String {
    match enc {
        // NSUTF16BigEndianStringEncoding
        0x9000_0100 => {
            let units: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
            String::from_utf16_lossy(&units)
        }
        // NSUnicodeStringEncoding (10) / NSUTF16LittleEndianStringEncoding (0x94000100)
        10 | 0x9400_0100 => {
            let (be, slice) = if enc == 10 && bytes.len() >= 2 && bytes[0] == 0xfe && bytes[1] == 0xff {
                (true, &bytes[2..])
            } else if enc == 10 && bytes.len() >= 2 && bytes[0] == 0xff && bytes[1] == 0xfe {
                (false, &bytes[2..])
            } else {
                (false, bytes)
            };
            let units: Vec<u16> = slice
                .chunks_exact(2)
                .map(|c| if be { u16::from_be_bytes([c[0], c[1]]) } else { u16::from_le_bytes([c[0], c[1]]) })
                .collect();
            String::from_utf16_lossy(&units)
        }
        // NSUTF32BigEndianStringEncoding
        0x9800_0100 => bytes
            .chunks_exact(4)
            .map(|c| char::from_u32(u32::from_be_bytes([c[0], c[1], c[2], c[3]])).unwrap_or('\u{FFFD}'))
            .collect(),
        // NSUTF32StringEncoding (0x8c000100) / NSUTF32LittleEndianStringEncoding (0x9c000100)
        0x8c00_0100 | 0x9c00_0100 => {
            let (be, slice) = if enc == 0x8c00_0100 && bytes.len() >= 4 && bytes[0..4] == [0x00, 0x00, 0xfe, 0xff] {
                (true, &bytes[4..])
            } else if enc == 0x8c00_0100 && bytes.len() >= 4 && bytes[0..4] == [0xff, 0xfe, 0x00, 0x00] {
                (false, &bytes[4..])
            } else {
                (false, bytes)
            };
            slice
                .chunks_exact(4)
                .map(|c| {
                    let v = if be {
                        u32::from_be_bytes([c[0], c[1], c[2], c[3]])
                    } else {
                        u32::from_le_bytes([c[0], c[1], c[2], c[3]])
                    };
                    char::from_u32(v).unwrap_or('\u{FFFD}')
                })
                .collect()
        }
        // NSISOLatin1StringEncoding
        5 => bytes.iter().map(|&b| b as char).collect(),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

unsafe extern "C" fn str_length(this: u64, _: u64) -> u64 {
    bridge::str_len(this as _) as u64
}
unsafe extern "C" fn str_char(this: u64, _: u64, i: u64) -> u64 {
    bridge::str_at(this as _, i as i64) as u64
}
unsafe extern "C" fn str_get_chars(this: u64, _: u64, buf: *mut u16, loc: u64, len: u64) {
    if !buf.is_null() {
        bridge::str_chars(this as _, loc as i64, len as i64, buf);
    }
}
unsafe extern "C" fn str_utf8(this: u64, _: u64) -> u64 {
    utf8_ptr(this)
}
fn encode_ns_bytes(s: &str, enc: u64) -> Vec<u8> {
    match enc {
        // NSUTF32StringEncoding | NSUTF32LittleEndianStringEncoding
        0x8c00_0100 | 0x9c00_0100 => {
            let mut out = Vec::with_capacity(s.chars().count() * 4);
            for ch in s.chars() {
                out.extend_from_slice(&(ch as u32).to_le_bytes());
            }
            out
        }
        // NSUTF32BigEndianStringEncoding
        0x9800_0100 => {
            let mut out = Vec::with_capacity(s.chars().count() * 4);
            for ch in s.chars() {
                out.extend_from_slice(&(ch as u32).to_be_bytes());
            }
            out
        }
        // NSUTF16StringEncoding | NSUTF16LittleEndianStringEncoding
        10 | 0x9400_0100 => {
            let mut out = Vec::with_capacity(s.len() * 2);
            for u in s.encode_utf16() {
                out.extend_from_slice(&u.to_le_bytes());
            }
            out
        }
        // NSUTF16BigEndianStringEncoding
        0x9000_0100 => {
            let mut out = Vec::with_capacity(s.len() * 2);
            for u in s.encode_utf16() {
                out.extend_from_slice(&u.to_be_bytes());
            }
            out
        }
        // NSISOLatin1StringEncoding
        5 => s.chars().map(|c| if (c as u32) <= 0xff { c as u8 } else { b'?' }).collect(),
        // NSASCIIStringEncoding | NSUTF8StringEncoding | default
        _ => s.as_bytes().to_vec(),
    }
}

unsafe extern "C" fn str_nbytes(this: u64, _: u64, enc: u64) -> u64 {
    encode_ns_bytes(&text(this), enc).len() as u64
}
unsafe extern "C" fn str_nbytes_max(this: u64, _: u64, enc: u64) -> u64 {
    let n = str_nbytes(this, 0, enc);
    match enc {
        0x8c00_0100 | 0x9c00_0100 | 0x9800_0100 => n.saturating_add(4),
        10 | 0x9400_0100 | 0x9000_0100 => n.saturating_add(2),
        _ => n.saturating_add(1),
    }
}
unsafe extern "C" fn str_get_cstr(this: u64, _: u64, buf: *mut i8, cap: u64, enc: u64) -> u64 {
    if buf.is_null() || cap == 0 {
        return 0;
    }
    if enc == 0 || enc == 4 || enc == 1 {
        return yes(bridge::str_write_utf8(this as _, buf, cap as i64));
    }
    let b = encode_ns_bytes(&text(this), enc);
    let nul = match enc {
        0x8c00_0100 | 0x9c00_0100 | 0x9800_0100 => 4usize,
        10 | 0x9400_0100 | 0x9000_0100 => 2usize,
        _ => 1usize,
    };
    if b.len() + nul > cap as usize {
        return 0;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(b.as_ptr(), buf as *mut u8, b.len());
        std::ptr::write_bytes((buf as *mut u8).add(b.len()), 0, nul);
    }
    1
}
unsafe extern "C" fn str_get_fs_rep(this: u64, _: u64, buf: *mut i8, cap: u64) -> u64 {
    yes(bridge::str_write_utf8(this as _, buf, cap as i64))
}
unsafe extern "C" fn str_eq(this: u64, _: u64, other: u64) -> u64 {
    yes(bridge::equal(this as _, other as _) || text(this) == text(other))
}
unsafe extern "C" fn str_cmp(this: u64, _: u64, other: u64) -> u64 {
    bridge::str_cmp(this as _, other as _, 0) as u64
}
unsafe extern "C" fn str_cmp_opt(this: u64, _: u64, other: u64, opt: u64) -> u64 {
    bridge::str_cmp(this as _, other as _, opt) as u64
}
unsafe extern "C" fn str_cmp_case(this: u64, _: u64, other: u64) -> u64 {
    str_cmp_opt(this, 0, other, 1)
}
unsafe extern "C" fn str_prefix(this: u64, _: u64, other: u64) -> u64 {
    yes(bridge::str_prefix(this as _, other as _))
}
unsafe extern "C" fn str_suffix(this: u64, _: u64, other: u64) -> u64 {
    yes(bridge::str_suffix(this as _, other as _))
}
unsafe extern "C" fn str_contains(this: u64, _: u64, sub: u64) -> u64 {
    let hay = text(this);
    let needle = text(sub);
    yes(!needle.is_empty() && hay.contains(&needle))
}
unsafe extern "C" fn str_contains_ci(this: u64, _: u64, sub: u64) -> u64 {
    let hay = text(this).to_lowercase();
    let needle = text(sub).to_lowercase();
    yes(!needle.is_empty() && hay.contains(&needle))
}
unsafe extern "C" fn str_range(this: u64, _: u64, needle: u64) -> NSRange {
    let (loc, len) = bridge::str_find(this as _, needle as _);
    NSRange::from_cf(loc, len)
}
unsafe extern "C" fn str_range_opt(this: u64, cmd: u64, needle: u64, _opt: u64) -> NSRange {
    str_range(this, cmd, needle)
}
unsafe extern "C" fn str_from(this: u64, _: u64, i: u64) -> u64 {
    let n = bridge::str_len(this as _);
    autorelease(bridge::str_sub(this as _, i as i64, n - i as i64) as u64)
}
unsafe extern "C" fn str_to(this: u64, _: u64, i: u64) -> u64 {
    autorelease(bridge::str_sub(this as _, 0, i as i64) as u64)
}
unsafe extern "C" fn str_sub(this: u64, _: u64, loc: u64, len: u64) -> u64 {
    autorelease(bridge::str_sub(this as _, loc as i64, len as i64) as u64)
}
unsafe extern "C" fn str_append_new(this: u64, _: u64, other: u64) -> u64 {
    let mut s = text(this);
    s.push_str(&text(other));
    ns(&s)
}
unsafe extern "C" fn str_append_fmt(this: u64, _: u64, fmt: u64, mut ap: ...) -> u64 {
    let extra = bridge::str_format(fmt as _, &mut ap);
    let mut s = text(this);
    s.push_str(&bridge::str_text(extra).unwrap_or_default());
    bridge::release(extra);
    ns(&s)
}
unsafe extern "C" fn str_replace_all(this: u64, _: u64, find: u64, repl: u64) -> u64 {
    ns(&text(this).replace(&text(find), &text(repl)))
}
unsafe extern "C" fn str_lower(this: u64, _: u64) -> u64 {
    ns(&text(this).to_lowercase())
}
unsafe extern "C" fn str_upper(this: u64, _: u64) -> u64 {
    ns(&text(this).to_uppercase())
}
unsafe extern "C" fn str_cap(this: u64, _: u64) -> u64 {
    let t = text(this);
    let mut out = String::new();
    let mut up = true;
    for ch in t.chars() {
        if ch.is_whitespace() {
            up = true;
            out.push(ch);
        } else if up {
            out.extend(ch.to_uppercase());
            up = false;
        } else {
            out.extend(ch.to_lowercase());
        }
    }
    ns(&out)
}
unsafe extern "C" fn str_integer(this: u64, _: u64) -> u64 {
    parse_int(&text(this)) as u64
}
unsafe extern "C" fn str_int(this: u64, _: u64) -> u64 {
    parse_int(&text(this)) as i32 as u64
}
fn parse_int(s: &str) -> i64 {
    let t = s.trim();
    let t = t.trim_start_matches('+');
    t.parse::<i64>().unwrap_or(0)
}
unsafe extern "C" fn str_double(this: u64, _: u64) -> f64 {
    text(this).trim().parse::<f64>().unwrap_or(0.0)
}
unsafe extern "C" fn str_bool(this: u64, _: u64) -> u64 {
    let t = text(this).trim().to_ascii_lowercase();
    yes(matches!(t.as_str(), "y" | "yes" | "true" | "t" | "1"))
}
unsafe extern "C" fn str_padding(this: u64, _: u64, new_len: u64, pad_obj: u64, start_idx: u64) -> u64 {
    let target_len = new_len as usize;
    let mut u16s: Vec<u16> = text(this).encode_utf16().collect();
    if u16s.len() >= target_len {
        u16s.truncate(target_len);
        return ns(&String::from_utf16_lossy(&u16s));
    }
    let pad_u16: Vec<u16> = text(pad_obj).encode_utf16().collect();
    if pad_u16.is_empty() {
        return ns(&String::from_utf16_lossy(&u16s));
    }
    let mut idx = (start_idx as usize) % pad_u16.len();
    while u16s.len() < target_len {
        u16s.push(pad_u16[idx]);
        idx = (idx + 1) % pad_u16.len();
    }
    ns(&String::from_utf16_lossy(&u16s))
}
unsafe extern "C" fn str_replace_opts(
    this: u64,
    _: u64,
    target: u64,
    repl: u64,
    opts: u64,
    range: NSRange,
) -> u64 {
    let s = text(this);
    let pat = text(target);
    let with = text(repl);
    if pat.is_empty() {
        return ns(&s);
    }
    let u16s: Vec<u16> = s.encode_utf16().collect();
    let lo = (range.location as usize).min(u16s.len());
    let hi = lo.saturating_add(range.length as usize).min(u16s.len());
    let prefix = String::from_utf16_lossy(&u16s[..lo]);
    let mid = String::from_utf16_lossy(&u16s[lo..hi]);
    let suffix = String::from_utf16_lossy(&u16s[hi..]);
    let replaced = if (opts & 1) != 0 {
        // NSCaseInsensitiveSearch
        let low_mid = mid.to_ascii_lowercase();
        let low_pat = pat.to_ascii_lowercase();
        let mut out = String::new();
        let mut idx = 0usize;
        while let Some(pos) = low_mid[idx..].find(&low_pat) {
            out.push_str(&mid[idx..idx + pos]);
            out.push_str(&with);
            idx += pos + pat.len();
        }
        out.push_str(&mid[idx..]);
        out
    } else {
        mid.replace(&pat, &with)
    };
    ns(&format!("{prefix}{replaced}{suffix}"))
}

unsafe extern "C" fn str_default_enc(_c: u64, _: u64) -> u64 { 4 } // NSUTF8StringEncoding
static AVAIL_ENCS: [u64; 3] = [4, 1, 0]; // UTF-8, ASCII, 0-terminated
unsafe extern "C" fn str_avail_encs(_c: u64, _: u64) -> u64 { AVAIL_ENCS.as_ptr() as u64 }

unsafe extern "C" fn str_split(this: u64, _: u64, sep: u64) -> u64 {
    let parts: Vec<u64> = text(this).split(&text(sep)).map(|p| bridge::str_new(p, false) as u64).collect();
    let refs: Vec<_> = parts.iter().map(|p| *p as bridge::Obj).collect();
    let arr = bridge::arr_new(&refs, false);
    for p in parts {
        bridge::release(p as _);
    }
    autorelease(arr as u64)
}
unsafe extern "C" fn str_data(this: u64, _: u64, enc: u64) -> u64 {
    let b = encode_ns_bytes(&text(this), enc);
    autorelease(bridge::data_new(&b, false) as u64)
}
unsafe extern "C" fn str_copy(this: u64, _: u64) -> u64 {
    objc::msg_send(this, "copyWithZone:", &[0])
}
unsafe extern "C" fn str_copy_z(this: u64, _: u64, _zone: u64) -> u64 {
    if bridge::is_mutable(this as _) {
        bridge::str_copy(this as _) as u64
    } else {
        bridge::retain(this as _) as u64
    }
}
unsafe extern "C" fn str_mut_copy(this: u64, _: u64) -> u64 {
    objc::msg_send(this, "mutableCopyWithZone:", &[0])
}
unsafe extern "C" fn str_mut_copy_z(this: u64, _: u64, _zone: u64) -> u64 {
    bridge::str_mut_copy(this as _) as u64
}
unsafe extern "C" fn str_trim_set(this: u64, _: u64, set: u64) -> u64 {
    let t = text(this);
    if set == 0 {
        return ns(&t);
    }
    let trimmed = t.trim_matches(|c: char| super::text::char_in_set(set, c as u32));
    ns(trimmed)
}
unsafe extern "C" fn str_split_set(this: u64, _: u64, set: u64) -> u64 {
    let t = text(this);
    let owned: Vec<u64> = if set == 0 {
        vec![bridge::str_new(&t, false) as u64]
    } else {
        t.split(|c: char| super::text::char_in_set(set, c as u32))
            .map(|p| bridge::str_new(p, false) as u64)
            .collect()
    };
    let refs: Vec<_> = owned.iter().map(|p| *p as bridge::Obj).collect();
    let arr = bridge::arr_new(&refs, false);
    for p in owned {
        bridge::release(p as _);
    }
    autorelease(arr as u64)
}
unsafe extern "C" fn str_range_set_opt(this: u64, _: u64, set: u64, opts: u64) -> NSRange {
    if set == 0 {
        return NSRange::not_found();
    }
    let t = text(this);
    let backwards = (opts & 4) != 0;
    let mut utf16_pos = 0u64;
    let mut found: Option<(u64, u64)> = None;
    for ch in t.chars() {
        let len16 = ch.len_utf16() as u64;
        if super::text::char_in_set(set, ch as u32) {
            found = Some((utf16_pos, len16));
            if !backwards {
                break;
            }
        }
        utf16_pos += len16;
    }
    match found {
        Some((loc, len)) => NSRange::new(loc, len),
        None => NSRange::not_found(),
    }
}
unsafe extern "C" fn str_range_set(this: u64, _: u64, set: u64) -> NSRange {
    str_range_set_opt(this, 0, set, 0)
}
unsafe extern "C" fn str_pct_enc(this: u64, _: u64, set: u64) -> u64 {
    let t = text(this);
    let mut out = String::with_capacity(t.len());
    for ch in t.chars() {
        if set != 0 && super::text::char_in_set(set, ch as u32) {
            out.push(ch);
        } else {
            let mut buf = [0u8; 4];
            for b in ch.encode_utf8(&mut buf).as_bytes() {
                out.push_str(&format!("%{b:02X}"));
            }
        }
    }
    ns(&out)
}
unsafe extern "C" fn str_pct_dec(this: u64, _: u64) -> u64 {
    let t = text(this);
    let bytes = t.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(b) = u8::from_str_radix(hex, 16) {
                    out.push(b);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    match String::from_utf8(out) {
        Ok(s) => ns(&s),
        Err(_) => 0,
    }
}

fn components(path: &str) -> Vec<&str> {
    let path = path.trim_end_matches('/');
    if path.is_empty() {
        return vec!["/"];
    }
    path.split('/').filter(|c| !c.is_empty()).collect()
}
unsafe extern "C" fn path_abs(this: u64, _: u64) -> u64 {
    yes(text(this).starts_with('/') || text(this).starts_with('~'))
}
unsafe extern "C" fn path_last(this: u64, _: u64) -> u64 {
    let t = text(this);
    let t = t.trim_end_matches('/');
    let name = t.rsplit('/').next().unwrap_or("");
    ns(if name.is_empty() { "/" } else { name })
}
unsafe extern "C" fn path_ext(this: u64, _: u64) -> u64 {
    let t = text(this);
    let name = t.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    ns(match name.rsplit_once('.') {
        Some((base, ext)) if !base.is_empty() && !ext.is_empty() => ext,
        _ => "",
    })
}
unsafe extern "C" fn path_parts(this: u64, _: u64) -> u64 {
    let t = text(this);
    let abs = t.starts_with('/');
    let mut owned: Vec<u64> = Vec::new();
    if abs {
        owned.push(bridge::str_new("/", false) as u64);
    }
    for c in components(&t) {
        if c != "/" {
            owned.push(bridge::str_new(c, false) as u64);
        }
    }
    let refs: Vec<_> = owned.iter().map(|p| *p as bridge::Obj).collect();
    let arr = bridge::arr_new(&refs, false);
    for p in owned {
        bridge::release(p as _);
    }
    autorelease(arr as u64)
}
unsafe extern "C" fn path_del_last(this: u64, _: u64) -> u64 {
    let t = text(this);
    if t == "/" || !t.contains('/') {
        return ns(if t.starts_with('/') { "/" } else { "" });
    }
    let t = t.trim_end_matches('/');
    match t.rfind('/') {
        Some(0) => ns("/"),
        Some(i) => ns(&t[..i]),
        None => ns(""),
    }
}
unsafe extern "C" fn path_del_ext(this: u64, _: u64) -> u64 {
    let t = text(this);
    let (dir, name) = match t.rfind('/') {
        Some(i) => (&t[..=i], &t[i + 1..]),
        None => ("", t.as_str()),
    };
    let name = name.trim_end_matches('/');
    match name.rsplit_once('.') {
        Some((base, ext)) if !base.is_empty() && !ext.is_empty() => ns(&format!("{dir}{base}")),
        _ => ns(&t),
    }
}
unsafe extern "C" fn path_add(this: u64, _: u64, other: u64) -> u64 {
    let a = text(this);
    let b = text(other);
    if a.is_empty() || a == "/" {
        return ns(&if a == "/" { format!("/{b}") } else { b });
    }
    let a = a.trim_end_matches('/');
    ns(&format!("{a}/{b}"))
}
unsafe extern "C" fn path_add_ext(this: u64, _: u64, ext: u64) -> u64 {
    let e = text(ext);
    if e.is_empty() {
        return ns(&text(this));
    }
    ns(&format!("{}.{}", text(this).trim_end_matches('/'), e.trim_start_matches('.')))
}
unsafe extern "C" fn path_std(this: u64, _: u64) -> u64 {
    ns(&standardize(&text(this)))
}
unsafe extern "C" fn path_tilde(this: u64, _: u64) -> u64 {
    ns(&rewrite_mac_path(&text(this)))
}
unsafe extern "C" fn path_sym(this: u64, _: u64) -> u64 {
    let p = standardize(&text(this));
    match std::fs::canonicalize(&p) {
        Ok(c) => ns(&c.display().to_string()),
        Err(_) => ns(&p),
    }
}
unsafe extern "C" fn path_abbr(this: u64, _: u64) -> u64 {
    let home = home_dir().display().to_string();
    let t = text(this);
    if let Some(rest) = t.strip_prefix(&home) {
        ns(&format!("~{rest}"))
    } else {
        ns(&t)
    }
}

unsafe extern "C" fn mut_append(this: u64, _: u64, other: u64) {
    bridge::str_append(this as _, other as _);
}
unsafe extern "C" fn mut_append_fmt(this: u64, _: u64, fmt: u64, mut ap: ...) {
    let extra = bridge::str_format(fmt as _, &mut ap);
    bridge::str_append(this as _, extra);
    bridge::release(extra);
}
unsafe extern "C" fn mut_set(this: u64, _: u64, other: u64) {
    bridge::str_set(this as _, other as _);
}
unsafe extern "C" fn mut_insert(this: u64, _: u64, extra: u64, idx: u64) {
    bridge::str_insert(this as _, idx as i64, extra as _);
}
unsafe extern "C" fn mut_delete(this: u64, _: u64, loc: u64, len: u64) {
    bridge::str_delete(this as _, loc as i64, len as i64);
}
unsafe extern "C" fn mut_replace(this: u64, _: u64, loc: u64, len: u64, repl: u64) {
    bridge::str_replace(this as _, loc as i64, len as i64, repl as _);
}
unsafe extern "C" fn mut_replace_all(this: u64, _: u64, find: u64, repl: u64, _opt: u64, _loc: u64, _len: u64) -> u64 {
    let n = text(this).matches(&text(find)).count() as u64;
    let next = text(this).replace(&text(find), &text(repl));
    let tmp = bridge::str_new(&next, false);
    bridge::str_set(this as _, tmp);
    bridge::release(tmp);
    n
}

fn set_err(err: *mut u64, code: i64, _msg: &str) {
    if !err.is_null() {
        unsafe {
            *err = objc::msg_send(class("NSError"), "errorWithDomain:code:userInfo:", &[ns("NSPOSIXErrorDomain"), code as u64, 0]);
        }
    }
}

fn write_string_to_path(s: &str, path: &str, atomic: bool, err: *mut u64) -> u64 {
    if path.is_empty() {
        set_err(err, 22, "empty path");
        return 0;
    }
    let p = std::path::Path::new(path);
    if let Some(parent) = p.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    let res = if atomic {
        let tmp = format!("{path}.tmp.{}", std::process::id());
        std::fs::write(&tmp, s.as_bytes()).and_then(|_| std::fs::rename(&tmp, path))
    } else {
        std::fs::write(path, s.as_bytes())
    };
    match res {
        Ok(()) => 1,
        Err(e) => {
            set_err(err, e.raw_os_error().unwrap_or(5) as i64, &e.to_string());
            0
        }
    }
}
fn url_path(url: u64) -> String {
    if url == 0 {
        return String::new();
    }
    let p = unsafe { objc::msg_send(url, "path", &[]) };
    let s = text(p);
    if !s.is_empty() {
        return s;
    }
    let raw = text(url);
    raw.strip_prefix("file://").unwrap_or(&raw).to_string()
}
unsafe extern "C" fn str_write_url(this: u64, _: u64, url: u64, atomic: u64, _enc: u64, err: *mut u64) -> u64 {
    write_string_to_path(&text(this), &url_path(url), atomic != 0, err)
}
unsafe extern "C" fn str_write_file(this: u64, _: u64, path: u64, atomic: u64, _enc: u64, err: *mut u64) -> u64 {
    write_string_to_path(&text(this), &text(path), atomic != 0, err)
}
fn read_string_from_path(path: &str, used_enc: *mut u64, err: *mut u64) -> Option<String> {
    match std::fs::read(path) {
        Ok(bytes) => {
            if let Ok(s) = String::from_utf8(bytes.clone()) {
                if !used_enc.is_null() {
                    unsafe { *used_enc = 4 }; // NSUTF8StringEncoding
                }
                return Some(s);
            }
            if bytes.len() >= 2 && bytes.len() % 2 == 0 {
                if bytes[0] == 0xFF && bytes[1] == 0xFE {
                    let u16s: Vec<u16> = bytes[2..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
                    if !used_enc.is_null() {
                        unsafe { *used_enc = 10 }; // NSUTF16StringEncoding
                    }
                    return Some(String::from_utf16_lossy(&u16s));
                }
                if bytes[0] == 0xFE && bytes[1] == 0xFF {
                    let u16s: Vec<u16> = bytes[2..].chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
                    if !used_enc.is_null() {
                        unsafe { *used_enc = 10 }; // NSUTF16StringEncoding
                    }
                    return Some(String::from_utf16_lossy(&u16s));
                }
            }
            if !used_enc.is_null() {
                unsafe { *used_enc = 5 }; // NSISOLatin1StringEncoding
            }
            Some(bytes.into_iter().map(|b| b as char).collect())
        }
        Err(e) => {
            set_err(err, e.raw_os_error().unwrap_or(2) as i64, &e.to_string());
            None
        }
    }
}
unsafe extern "C" fn str_init_file(this: u64, _: u64, path: u64, _enc: u64, err: *mut u64) -> u64 {
    match read_string_from_path(&text(path), std::ptr::null_mut(), err) {
        Some(s) => adopt(this, &s),
        None => 0,
    }
}
unsafe extern "C" fn str_init_url(this: u64, _: u64, url: u64, _enc: u64, err: *mut u64) -> u64 {
    match read_string_from_path(&url_path(url), std::ptr::null_mut(), err) {
        Some(s) => adopt(this, &s),
        None => 0,
    }
}
unsafe extern "C" fn str_init_file_used(this: u64, _: u64, path: u64, used_enc: *mut u64, err: *mut u64) -> u64 {
    match read_string_from_path(&text(path), used_enc, err) {
        Some(s) => adopt(this, &s),
        None => 0,
    }
}
unsafe extern "C" fn str_init_url_used(this: u64, _: u64, url: u64, used_enc: *mut u64, err: *mut u64) -> u64 {
    match read_string_from_path(&url_path(url), used_enc, err) {
        Some(s) => adopt(this, &s),
        None => 0,
    }
}
unsafe extern "C" fn str_with_file(cls: u64, _: u64, path: u64, enc: u64, err: *mut u64) -> u64 {
    let r = str_init_file(0, 0, path, enc, err);
    if r == 0 {
        return 0;
    }
    let r = autorelease(r);
    if mutable_class(cls) { str_of_class(cls, &text(r)) } else { r }
}
unsafe extern "C" fn str_with_url(cls: u64, _: u64, url: u64, enc: u64, err: *mut u64) -> u64 {
    let r = str_init_url(0, 0, url, enc, err);
    if r == 0 {
        return 0;
    }
    let r = autorelease(r);
    if mutable_class(cls) { str_of_class(cls, &text(r)) } else { r }
}
unsafe extern "C" fn str_with_file_used(cls: u64, _: u64, path: u64, used_enc: *mut u64, err: *mut u64) -> u64 {
    let r = str_init_file_used(0, 0, path, used_enc, err);
    if r == 0 {
        return 0;
    }
    let r = autorelease(r);
    if mutable_class(cls) { str_of_class(cls, &text(r)) } else { r }
}
unsafe extern "C" fn str_with_url_used(cls: u64, _: u64, url: u64, used_enc: *mut u64, err: *mut u64) -> u64 {
    let r = str_init_url_used(0, 0, url, used_enc, err);
    if r == 0 {
        return 0;
    }
    let r = autorelease(r);
    if mutable_class(cls) { str_of_class(cls, &text(r)) } else { r }
}

unsafe extern "C" fn str_get_all_chars(this: u64, _: u64, buf: *mut u16) {
    if buf.is_null() {
        return;
    }
    let u16s: Vec<u16> = text(this).encode_utf16().collect();
    if !u16s.is_empty() {
        unsafe { std::ptr::copy_nonoverlapping(u16s.as_ptr(), buf, u16s.len()) };
    }
}

unsafe extern "C" fn str_pad(this: u64, _: u64, new_len: u64, pad_obj: u64, pad_idx: u64) -> u64 {
    let target = new_len as usize;
    let mut u16s: Vec<u16> = text(this).encode_utf16().collect();
    if u16s.len() >= target {
        u16s.truncate(target);
    } else {
        let pad: Vec<u16> = text(pad_obj).encode_utf16().collect();
        if !pad.is_empty() {
            let mut i = (pad_idx as usize) % pad.len();
            while u16s.len() < target {
                u16s.push(pad[i]);
                i = (i + 1) % pad.len();
            }
        }
    }
    let out = String::from_utf16_lossy(&u16s);
    autorelease(bridge::str_new(&out, false) as u64)
}

fn unicode_norm(s: &str, form_idx: usize) -> String {
    if s.is_ascii() {
        return s.to_string();
    }
    type Normalize = unsafe extern "C" fn(*const u8, *const u8, usize, *mut u8, *mut usize) -> *mut u8;
    extern "C" {
        fn dlopen(name: *const std::ffi::c_char, flags: i32) -> *mut std::ffi::c_void;
        fn dlsym(lib: *mut std::ffi::c_void, name: *const std::ffi::c_char) -> *mut std::ffi::c_void;
        fn free(p: *mut u8);
    }
    static LIB: std::sync::OnceLock<Option<(usize, [usize; 4])>> = std::sync::OnceLock::new();
    let lib = LIB.get_or_init(|| unsafe {
        let h = [c"libunistring.so.5", c"libunistring.so.2"]
            .iter()
            .map(|n| dlopen(n.as_ptr(), 2))
            .find(|h| !h.is_null())?;
        let f = |n: &std::ffi::CStr| Some(dlsym(h, n.as_ptr()) as usize).filter(|&p| p != 0);
        Some((
            f(c"u8_normalize")?,
            [f(c"uninorm_nfc")?, f(c"uninorm_nfkc")?, f(c"uninorm_nfd")?, f(c"uninorm_nfkd")?],
        ))
    });
    let Some((normalize, forms)) = *lib else {
        return s.to_string();
    };
    let normalize: Normalize = unsafe { std::mem::transmute(normalize) };
    let mut n = 0usize;
    let p = unsafe { normalize(forms[form_idx] as *const u8, s.as_ptr(), s.len(), std::ptr::null_mut(), &mut n) };
    if p.is_null() {
        return s.to_string();
    }
    let out = String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(p, n) }).into_owned();
    unsafe { free(p) };
    out
}

unsafe extern "C" fn str_nfc(this: u64, _: u64) -> u64 {
    autorelease(bridge::str_new(&unicode_norm(&text(this), 0), false) as u64)
}
unsafe extern "C" fn str_nfkc(this: u64, _: u64) -> u64 {
    autorelease(bridge::str_new(&unicode_norm(&text(this), 1), false) as u64)
}
unsafe extern "C" fn str_nfd(this: u64, _: u64) -> u64 {
    autorelease(bridge::str_new(&unicode_norm(&text(this), 2), false) as u64)
}
unsafe extern "C" fn str_nfkd(this: u64, _: u64) -> u64 {
    autorelease(bridge::str_new(&unicode_norm(&text(this), 3), false) as u64)
}
