//! XML and binary property lists. Binary files start with `bplist00`.

use super::{release, CFTypeRef};

pub const FMT_OPENSTEP: i64 = 1;
pub const FMT_XML: i64 = 100;
pub const FMT_BINARY: i64 = 200;
const OPT_MUTABLE_CONTAINERS: usize = 1;
const OPT_MUTABLE_LEAVES: usize = 2;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum PValue {
    Null,
    Bool(bool),
    Int(i128),
    Real(f64),
    String(String),
    Data(Vec<u8>),
    Date(f64),
    Array(Vec<PValue>),
    Dict(Vec<(String, PValue)>),
    /// A keyed-archive object reference (binary marker 0x8n; XML `<dict><key>CF$UID</key>…`).
    Uid(u64),
}

/// The key of the one-entry dictionary that stands for a UID in XML and in CF objects.
pub(crate) const UID_KEY: &str = "CF$UID";

impl PValue {
    /// A one-entry `{CF$UID = n}` dictionary is how XML and CF spell a UID.
    fn uid_from_pairs(pairs: &[(String, PValue)]) -> Option<u64> {
        match pairs {
            [(k, PValue::Int(n))] if k == UID_KEY && *n >= 0 && *n <= u32::MAX as i128 => Some(*n as u64),
            _ => None,
        }
    }
}

/// Top-level string value `key` of a property list (XML or binary), e.g. an app's Info.plist.
pub fn top_string(data: &[u8], key: &str) -> Option<String> {
    match parse_bytes(data).ok()? {
        PValue::Dict(kv) => kv.into_iter().find(|(k, _)| k == key).and_then(|(_, v)| match v {
            PValue::String(s) => Some(s),
            _ => None,
        }),
        _ => None,
    }
}

pub(crate) fn parse_bytes(data: &[u8]) -> Result<PValue, String> {
    let data = trim_bom(data);
    if data.starts_with(b"bplist0") {
        parse_binary(data)
    } else if data.windows(5).any(|w| w == b"<dict" || w == b"<plist" || w == b"<array" || w == b"<?xml") || data.starts_with(b"<") {
        parse_xml(data)
    } else {
        parse_openstep(data)
    }
}

fn trim_bom(data: &[u8]) -> &[u8] {
    if data.starts_with(&[0xef, 0xbb, 0xbf]) { &data[3..] } else { data }
}

pub(crate) fn write_bytes(v: &PValue, format: i64) -> Result<Vec<u8>, String> {
    if format == FMT_BINARY {
        Ok(write_binary(v))
    } else {
        Ok(write_xml(v).into_bytes())
    }
}

pub(crate) fn to_cf(v: &PValue, containers: bool, leaves: bool) -> CFTypeRef {
    match v {
        PValue::Null => super::prim::null_obj(),
        PValue::Uid(n) => to_cf(&PValue::Dict(vec![(UID_KEY.into(), PValue::Int(*n as i128))]), containers, leaves),
        PValue::Bool(true) => super::prim::true_obj(),
        PValue::Bool(false) => super::prim::false_obj(),
        PValue::Int(i) => {
            if let Ok(n) = i64::try_from(*i) {
                let p = &n as *const i64 as *const u8;
                unsafe { super::number::cf_number_create(std::ptr::null(), super::number::SINT64, p) }
            } else {
                let n = *i as f64;
                let p = &n as *const f64 as *const u8;
                unsafe { super::number::cf_number_create(std::ptr::null(), super::number::FLOAT64, p) }
            }
        }
        PValue::Real(f) => {
            let p = f as *const f64 as *const u8;
            unsafe { super::number::cf_number_create(std::ptr::null(), super::number::FLOAT64, p) }
        }
        PValue::String(s) => {
            if leaves {
                let m = unsafe { super::string::cf_string_create_mutable(std::ptr::null(), 0) };
                let src = super::string::from_str(s);
                unsafe { super::string::cf_string_set_string(m, src) };
                release(src);
                m
            } else {
                super::string::from_str(s)
            }
        }
        PValue::Data(b) => {
            if leaves {
                let d = unsafe { super::data::cf_data_create_mutable(std::ptr::null(), 0) };
                unsafe { super::data::cf_data_append_bytes(d, b.as_ptr(), b.len() as i64) };
                d
            } else {
                unsafe { super::data::cf_data_create(std::ptr::null(), b.as_ptr(), b.len() as i64) }
            }
        }
        PValue::Date(t) => unsafe { super::date::cf_date_create(std::ptr::null(), *t) },
        PValue::Array(items) => {
            let mut vals = Vec::new();
            for item in items {
                vals.push(to_cf(item, containers, leaves));
            }
            let arr = if containers {
                let a = unsafe { super::array::cf_array_create_mutable(std::ptr::null(), 0, std::ptr::null()) };
                // null callbacks won't retain; retain by using type callbacks via from_values after creating with type cbs.
                release(a);
                let typed = super::array::from_values(&vals);
                if containers {
                    // from_values is immutable. Build a mutable type-callback array.
                    let m = unsafe { super::array::cf_array_create_mutable(std::ptr::null(), 0, super::array::type_callbacks()) };
                    for v in &vals {
                        unsafe { super::array::cf_array_append_value(m, *v) };
                    }
                    release(typed);
                    m
                } else {
                    typed
                }
            } else {
                super::array::from_values(&vals)
            };
            for v in vals {
                release(v);
            }
            arr
        }
        PValue::Dict(pairs) => {
            let mut keys = Vec::new();
            let mut vals = Vec::new();
            for (k, v) in pairs {
                keys.push(super::string::from_str(k));
                vals.push(to_cf(v, containers, leaves));
            }
            let dict = if containers {
                let d = unsafe {
                    super::dict::cf_dictionary_create_mutable(
                        std::ptr::null(),
                        0,
                        super::dict::type_key_callbacks(),
                        super::dict::type_val_callbacks(),
                    )
                };
                for (k, v) in keys.iter().zip(vals.iter()) {
                    unsafe { super::dict::cf_dictionary_set_value(d, *k, *v) };
                }
                d
            } else {
                super::dict::create_typed(&keys, &vals)
            };
            for k in keys {
                release(k);
            }
            for v in vals {
                release(v);
            }
            dict
        }
    }
}

pub(crate) fn from_cf(p: CFTypeRef) -> Option<PValue> {
    if p.is_null() {
        return None;
    }
    let tid = super::bridged_type_id(p) as u16;
    Some(match tid {
        super::TYPE_NULL => PValue::Null,
        super::TYPE_BOOLEAN => PValue::Bool(super::prim::bool_value(p)),
        super::TYPE_NUMBER => number_value(p),
        super::TYPE_STRING => PValue::String(super::string::to_string(p)?),
        super::TYPE_DATA => PValue::Data(super::data::bytes(p)?),
        super::TYPE_DATE => PValue::Date(unsafe { super::date::cf_date_get_absolute_time(p) }),
        super::TYPE_ARRAY => {
            let n = unsafe { super::array::cf_array_get_count(p) };
            let mut items = Vec::new();
            for i in 0..n {
                let v = unsafe { super::array::cf_array_get_value_at_index(p, i) };
                items.push(from_cf(v).unwrap_or(PValue::Null));
            }
            PValue::Array(items)
        }
        super::TYPE_DICTIONARY => {
            let n = unsafe { super::dict::cf_dictionary_get_count(p) };
            let mut keys = vec![std::ptr::null(); n as usize];
            let mut vals = vec![std::ptr::null(); n as usize];
            unsafe { super::dict::cf_dictionary_get_keys_and_values(p, keys.as_mut_ptr(), vals.as_mut_ptr()) };
            let mut pairs = Vec::new();
            for i in 0..n as usize {
                let k = super::string::to_string(keys[i]).unwrap_or_default();
                pairs.push((k, from_cf(vals[i]).unwrap_or(PValue::Null)));
            }
            match PValue::uid_from_pairs(&pairs) {
                Some(n) => PValue::Uid(n),
                None => PValue::Dict(pairs),
            }
        }
        _ => return None,
    })
}

fn number_value(p: CFTypeRef) -> PValue {
    if unsafe { super::number::cf_number_is_float(p) } != 0 {
        let mut f = 0f64;
        unsafe { super::number::cf_number_get_value(p, super::number::FLOAT64, &mut f as *mut f64 as *mut u8) };
        PValue::Real(f)
    } else {
        let mut i = 0i64;
        unsafe { super::number::cf_number_get_value(p, super::number::SINT64, &mut i as *mut i64 as *mut u8) };
        PValue::Int(i as i128)
    }
}

// The C entry points used above are private to their modules. Re-export wrappers live next to them;
// this module calls the `pub(super)` wrappers added on those modules.

struct Xml<'a> {
    s: &'a [u8],
    i: usize,
}

impl<'a> Xml<'a> {
    fn skip_noise(&mut self) {
        loop {
            self.skip_ws();
            if self.s[self.i..].starts_with(b"<!--") {
                if let Some(rel) = self.s[self.i..].windows(3).position(|w| w == b"-->") {
                    self.i += rel + 3;
                    continue;
                }
            }
            if self.s[self.i..].starts_with(b"<?") {
                if let Some(rel) = self.s[self.i..].windows(2).position(|w| w == b"?>") {
                    self.i += rel + 2;
                    continue;
                }
            }
            if self.s[self.i..].starts_with(b"<!DOCTYPE") || self.s[self.i..].starts_with(b"<!doctype") {
                while self.i < self.s.len() && self.s[self.i] != b'>' {
                    self.i += 1;
                }
                if self.i < self.s.len() {
                    self.i += 1;
                }
                continue;
            }
            break;
        }
    }
    fn skip_ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }
    fn parse_value(&mut self) -> Result<PValue, String> {
        self.skip_noise();
        if self.i >= self.s.len() || self.s[self.i] != b'<' {
            return Err("expected tag".into());
        }
        self.i += 1;
        let name = self.read_name();
        let mut empty = false;
        while self.i < self.s.len() && self.s[self.i] != b'>' {
            if self.s[self.i] == b'/' {
                empty = true;
            }
            self.i += 1;
        }
        if self.i >= self.s.len() {
            return Err(format!("unclosed <{name}>"));
        }
        self.i += 1;
        if name == "plist" {
            let inner = self.parse_value()?;
            self.expect_close("plist")?;
            return Ok(inner);
        }
        if empty || name == "true" || name == "false" {
            if !empty && (name == "true" || name == "false") {
                self.expect_close(&name)?;
            }
            return Ok(match name.as_str() {
                "true" => PValue::Bool(true),
                "false" => PValue::Bool(false),
                "dict" => PValue::Dict(Vec::new()),
                "array" => PValue::Array(Vec::new()),
                "string" => PValue::String(String::new()),
                "null" => PValue::Null,
                other => return Err(format!("unknown empty tag {other}")),
            });
        }
        match name.as_str() {
            "string" => {
                let text = self.read_text_until("</string>")?;
                Ok(PValue::String(decode_entities(&text)))
            }
            "key" => {
                let text = self.read_text_until("</key>")?;
                Ok(PValue::String(decode_entities(&text)))
            }
            "integer" => {
                let text = self.read_text_until("</integer>")?;
                let t = decode_entities(&text);
                let n = t.trim().parse::<i128>().map_err(|_| format!("bad integer {t}"))?;
                Ok(PValue::Int(n))
            }
            "real" => {
                let text = self.read_text_until("</real>")?;
                let n = decode_entities(&text).trim().parse::<f64>().map_err(|_| "bad real".to_string())?;
                Ok(PValue::Real(n))
            }
            "date" => {
                let text = self.read_text_until("</date>")?;
                Ok(PValue::Date(parse_date(&decode_entities(&text))?))
            }
            "data" => {
                let text = self.read_text_until("</data>")?;
                Ok(PValue::Data(b64_decode(&decode_entities(&text))))
            }
            "array" => {
                let mut items = Vec::new();
                loop {
                    self.skip_noise();
                    if self.s[self.i..].starts_with(b"</array>") {
                        self.i += "</array>".len();
                        break;
                    }
                    items.push(self.parse_value()?);
                }
                Ok(PValue::Array(items))
            }
            "dict" => {
                let mut pairs = Vec::new();
                loop {
                    self.skip_noise();
                    if self.s[self.i..].starts_with(b"</dict>") {
                        self.i += "</dict>".len();
                        break;
                    }
                    let key = self.parse_value()?;
                    let PValue::String(k) = key else { return Err("dict key is not a string".into()) };
                    let val = self.parse_value()?;
                    pairs.push((k, val));
                }
                Ok(match PValue::uid_from_pairs(&pairs) {
                    Some(n) => PValue::Uid(n),
                    None => PValue::Dict(pairs),
                })
            }
            other => Err(format!("unknown tag {other}")),
        }
    }
    fn read_name(&mut self) -> String {
        let start = self.i;
        while self.i < self.s.len() && (self.s[self.i].is_ascii_alphanumeric() || self.s[self.i] == b':' || self.s[self.i] == b'_') {
            self.i += 1;
        }
        String::from_utf8_lossy(&self.s[start..self.i]).into_owned()
    }
    fn read_text_until(&mut self, end: &str) -> Result<String, String> {
        let bytes = end.as_bytes();
        if let Some(rel) = self.s[self.i..].windows(bytes.len()).position(|w| w == bytes) {
            let text = String::from_utf8_lossy(&self.s[self.i..self.i + rel]).into_owned();
            self.i += rel + bytes.len();
            Ok(text)
        } else {
            Err(format!("missing {end}"))
        }
    }
    fn expect_close(&mut self, name: &str) -> Result<(), String> {
        self.skip_noise();
        let end = format!("</{name}>");
        if self.s[self.i..].starts_with(end.as_bytes()) {
            self.i += end.len();
            Ok(())
        } else {
            Err(format!("missing {end}"))
        }
    }
}

fn parse_xml(data: &[u8]) -> Result<PValue, String> {
    let mut xml = Xml { s: data, i: 0 };
    xml.parse_value()
}

fn decode_entities(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'&' {
            if let Some(rel) = b[i..].iter().position(|&c| c == b';') {
                let name = &s[i + 1..i + rel];
                let ch = match name {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    n if n.starts_with('#') => {
                        let code = if let Some(hex) = n.strip_prefix("#x").or_else(|| n.strip_prefix("#X")) {
                            u32::from_str_radix(hex, 16).ok()
                        } else {
                            n[1..].parse().ok()
                        };
                        code.and_then(char::from_u32)
                    }
                    _ => None,
                };
                if let Some(c) = ch {
                    out.push(c);
                    i += rel + 1;
                    continue;
                }
            }
        }
        out.push(b[i] as char);
        i += 1;
    }
    out
}

fn b64_decode(s: &str) -> Vec<u8> {
    fn val(c: u8) -> Option<u8> {
        match c {
            b'A'..=b'Z' => Some(c - b'A'),
            b'a'..=b'z' => Some(c - b'a' + 26),
            b'0'..=b'9' => Some(c - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let bytes: Vec<u8> = s.bytes().filter(|c| !c.is_ascii_whitespace()).collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i + 3 < bytes.len() || (i < bytes.len() && bytes.get(i).is_some()) {
        if i >= bytes.len() || bytes[i] == b'=' {
            break;
        }
        let a = val(bytes[i]).unwrap_or(0);
        let b = bytes.get(i + 1).copied().and_then(val).unwrap_or(0);
        let c = bytes.get(i + 2).copied().and_then(val).unwrap_or(0);
        let d = bytes.get(i + 3).copied().and_then(val).unwrap_or(0);
        out.push((a << 2) | (b >> 4));
        if bytes.get(i + 2).copied().unwrap_or(b'=') != b'=' {
            out.push((b << 4) | (c >> 2));
        }
        if bytes.get(i + 3).copied().unwrap_or(b'=') != b'=' {
            out.push((c << 6) | d);
        }
        i += 4;
    }
    out
}

fn b64_encode(data: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    let mut i = 0;
    while i < data.len() {
        let b0 = data[i];
        let b1 = if i + 1 < data.len() { data[i + 1] } else { 0 };
        let b2 = if i + 2 < data.len() { data[i + 2] } else { 0 };
        out.push(T[(b0 >> 2) as usize] as char);
        out.push(T[(((b0 & 3) << 4) | (b1 >> 4)) as usize] as char);
        if i + 1 < data.len() {
            out.push(T[(((b1 & 0xf) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if i + 2 < data.len() {
            out.push(T[(b2 & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        i += 3;
    }
    out
}

fn parse_date(s: &str) -> Result<f64, String> {
    // YYYY-MM-DDTHH:MM:SSZ → CFAbsoluteTime (seconds since 2001-01-01).
    let s = s.trim();
    if s.len() < 20 {
        return Err(format!("bad date {s}"));
    }
    let year: i32 = s[0..4].parse().map_err(|_| "year")?;
    let month: u32 = s[5..7].parse().map_err(|_| "month")?;
    let day: u32 = s[8..10].parse().map_err(|_| "day")?;
    let hour: u32 = s[11..13].parse().map_err(|_| "hour")?;
    let min: u32 = s[14..16].parse().map_err(|_| "min")?;
    let sec: u32 = s[17..19].parse().map_err(|_| "sec")?;
    let days = days_from_civil(year, month, day);
    let unix = days * 86400 + hour as i64 * 3600 + min as i64 * 60 + sec as i64;
    Ok(unix as f64 - 978307200.0)
}

fn days_from_civil(mut y: i32, m: u32, d: u32) -> i64 {
    // Howard Hinnant's civil_from_days inverse, public-domain algorithm.
    y -= if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u32;
    let doy = (153 * (m + if m > 2 { 0 } else { 12 } - 3) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era as i64 * 146097 + doe as i64 - 719468
}

fn format_date(at: f64) -> String {
    let unix = (at + 978307200.0).round() as i64;
    let (y, m, d) = civil_from_days(unix.div_euclid(86400));
    let tod = unix.rem_euclid(86400);
    let (hh, mm, ss) = (tod / 3600, (tod % 3600) / 60, tod % 60);
    format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}Z")
}

fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i32 + era as i32 * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = ((5 * doy + 2) / 153) as i64;
    let d = doy - ((153 * mp as u64 + 2) / 5) + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m as u32, d as u32)
}

fn xml_escape(s: &str) -> String {
    let mut o = String::new();
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            _ => o.push(c),
        }
    }
    o
}

fn write_xml(v: &PValue) -> String {
    let mut s = String::from(r#"<?xml version="1.0" encoding="UTF-8"?>"#);
    s.push_str("\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n");
    write_xml_value(&mut s, v, 0);
    s.push_str("\n</plist>\n");
    s
}

fn write_xml_value(out: &mut String, v: &PValue, indent: usize) {
    let pad = "  ".repeat(indent);
    match v {
        PValue::Null => out.push_str("<null/>"),
        PValue::Uid(n) => {
            out.push_str("<dict>\n");
            out.push_str(&pad);
            out.push_str(&format!("  <key>{UID_KEY}</key>\n"));
            out.push_str(&pad);
            out.push_str(&format!("  <integer>{n}</integer>\n"));
            out.push_str(&pad);
            out.push_str("</dict>");
        }
        PValue::Bool(true) => out.push_str("<true/>"),
        PValue::Bool(false) => out.push_str("<false/>"),
        PValue::Int(i) => out.push_str(&format!("<integer>{i}</integer>")),
        PValue::Real(f) => out.push_str(&format!("<real>{f}</real>")),
        PValue::String(s) => out.push_str(&format!("<string>{}</string>", xml_escape(s))),
        PValue::Data(b) => out.push_str(&format!("<data>{}</data>", b64_encode(b))),
        PValue::Date(t) => out.push_str(&format!("<date>{}</date>", format_date(*t))),
        PValue::Array(items) => {
            if items.is_empty() {
                out.push_str("<array/>");
            } else {
                out.push_str("<array>\n");
                for item in items {
                    out.push_str(&pad);
                    out.push_str("  ");
                    write_xml_value(out, item, indent + 1);
                    out.push('\n');
                }
                out.push_str(&pad);
                out.push_str("</array>");
            }
        }
        PValue::Dict(pairs) => {
            if pairs.is_empty() {
                out.push_str("<dict/>");
            } else {
                out.push_str("<dict>\n");
                for (k, v) in pairs {
                    out.push_str(&pad);
                    out.push_str("  <key>");
                    out.push_str(&xml_escape(k));
                    out.push_str("</key>\n");
                    out.push_str(&pad);
                    out.push_str("  ");
                    write_xml_value(out, v, indent + 1);
                    out.push('\n');
                }
                out.push_str(&pad);
                out.push_str("</dict>");
            }
        }
    }
}

fn parse_openstep(data: &[u8]) -> Result<PValue, String> {
    let text = String::from_utf8_lossy(data).into_owned();
    let mut p = Os { s: &text, i: 0 };
    p.skip();
    if p.starts('{') {
        p.parse_dict()
    } else {
        // .strings file: "k" = "v";
        let mut pairs = Vec::new();
        while p.skip() && p.i < p.s.len() {
            let k = p.parse_string()?;
            p.skip();
            if !p.eat('=') {
                return Err("expected =".into());
            }
            let v = p.parse_value()?;
            p.skip();
            let _ = p.eat(';');
            pairs.push((k, v));
        }
        Ok(PValue::Dict(pairs))
    }
}

struct Os<'a> {
    s: &'a str,
    i: usize,
}
impl<'a> Os<'a> {
    fn skip(&mut self) -> bool {
        let b = self.s.as_bytes();
        while self.i < b.len() {
            if b[self.i].is_ascii_whitespace() {
                self.i += 1;
                continue;
            }
            if b[self.i..].starts_with(b"//") {
                while self.i < b.len() && b[self.i] != b'\n' {
                    self.i += 1;
                }
                continue;
            }
            if b[self.i..].starts_with(b"/*") {
                if let Some(rel) = b[self.i..].windows(2).position(|w| w == b"*/") {
                    self.i += rel + 2;
                    continue;
                }
            }
            break;
        }
        self.i < b.len()
    }
    fn starts(&mut self, c: char) -> bool {
        self.skip();
        self.s[self.i..].starts_with(c)
    }
    fn eat(&mut self, c: char) -> bool {
        if self.starts(c) {
            self.i += c.len_utf8();
            true
        } else {
            false
        }
    }
    fn parse_value(&mut self) -> Result<PValue, String> {
        self.skip();
        if self.eat('{') {
            return self.parse_dict_body();
        }
        if self.eat('(') {
            let mut items = Vec::new();
            loop {
                self.skip();
                if self.eat(')') {
                    break;
                }
                items.push(self.parse_value()?);
                self.skip();
                let _ = self.eat(',');
            }
            return Ok(PValue::Array(items));
        }
        if self.starts('"') || self.s.as_bytes().get(self.i).is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_' || *c == b'.' || *c == b'/') {
            let t = self.parse_string()?;
            if t == "true" {
                return Ok(PValue::Bool(true));
            }
            if t == "false" {
                return Ok(PValue::Bool(false));
            }
            if let Ok(i) = t.parse::<i128>() {
                return Ok(PValue::Int(i));
            }
            if let Ok(f) = t.parse::<f64>() {
                return Ok(PValue::Real(f));
            }
            return Ok(PValue::String(t));
        }
        Err("bad openstep value".into())
    }
    fn parse_dict(&mut self) -> Result<PValue, String> {
        if !self.eat('{') {
            return Err("expected {".into());
        }
        self.parse_dict_body()
    }
    fn parse_dict_body(&mut self) -> Result<PValue, String> {
        let mut pairs = Vec::new();
        loop {
            self.skip();
            if self.eat('}') {
                break;
            }
            let k = self.parse_string()?;
            self.skip();
            if !self.eat('=') {
                return Err("expected =".into());
            }
            let v = self.parse_value()?;
            self.skip();
            let _ = self.eat(';');
            pairs.push((k, v));
        }
        Ok(PValue::Dict(pairs))
    }
    fn parse_string(&mut self) -> Result<String, String> {
        self.skip();
        let b = self.s.as_bytes();
        if self.eat('"') {
            let mut out = String::new();
            while self.i < b.len() {
                let c = b[self.i];
                if c == b'\\' && self.i + 1 < b.len() {
                    let n = b[self.i + 1];
                    out.push(match n {
                        b'n' => '\n',
                        b't' => '\t',
                        b'r' => '\r',
                        other => other as char,
                    });
                    self.i += 2;
                    continue;
                }
                if c == b'"' {
                    self.i += 1;
                    return Ok(out);
                }
                out.push(c as char);
                self.i += 1;
            }
            return Err("unterminated string".into());
        }
        let start = self.i;
        while self.i < b.len() && (b[self.i].is_ascii_alphanumeric() || matches!(b[self.i], b'_' | b'.' | b'/' | b'-' | b'$')) {
            self.i += 1;
        }
        if self.i == start {
            Err("expected string".into())
        } else {
            Ok(self.s[start..self.i].to_string())
        }
    }
}

fn parse_binary(data: &[u8]) -> Result<PValue, String> {
    if data.len() < 40 || &data[..6] != b"bplist" {
        return Err("not a binary plist".into());
    }
    let trailer = &data[data.len() - 32..];
    let offset_size = trailer[6] as usize;
    let ref_size = trailer[7] as usize;
    let num = be_usize(&trailer[8..16])?;
    let top = be_usize(&trailer[16..24])?;
    let table = be_usize(&trailer[24..32])?;
    if offset_size == 0 || ref_size == 0 || table >= data.len() {
        return Err("bad trailer".into());
    }
    let mut offsets = Vec::with_capacity(num);
    for i in 0..num {
        let start = table + i * offset_size;
        offsets.push(be_usize(data.get(start..start + offset_size).ok_or("offset table")?)?);
    }
    read_object(data, &offsets, ref_size, top)
}

fn be_usize(b: &[u8]) -> Result<usize, String> {
    if b.len() > 8 {
        return Err("int too wide".into());
    }
    let mut v = 0u64;
    for &c in b {
        v = (v << 8) | c as u64;
    }
    Ok(v as usize)
}

fn read_object(data: &[u8], offsets: &[usize], ref_size: usize, index: usize) -> Result<PValue, String> {
    let off = *offsets.get(index).ok_or("bad ref")?;
    if off >= data.len() {
        return Err("object past end".into());
    }
    let marker = data[off];
    let kind = marker >> 4;
    let mut size = (marker & 0x0f) as usize;
    let mut p = off + 1;
    if size == 0x0f && kind != 0x0 {
        let (n, np) = read_inline_int(data, p)?;
        size = n;
        p = np;
    }
    match kind {
        0x0 => match marker {
            0x00 => Ok(PValue::Null),
            0x08 => Ok(PValue::Bool(false)),
            0x09 => Ok(PValue::Bool(true)),
            _ => Ok(PValue::Null),
        },
        0x1 => {
            let n = 1usize << size;
            let bytes = data.get(p..p + n).ok_or("int")?;
            Ok(PValue::Int(be_signed(bytes)))
        }
        0x2 => {
            let n = 1usize << size;
            let bytes = data.get(p..p + n).ok_or("real")?;
            let f = if n == 4 {
                f32::from_bits(u32::from_be_bytes(bytes.try_into().unwrap())) as f64
            } else if n == 8 {
                f64::from_bits(u64::from_be_bytes(bytes.try_into().unwrap()))
            } else {
                return Err("bad real".into());
            };
            Ok(PValue::Real(f))
        }
        0x3 => {
            let bytes = data.get(p..p + 8).ok_or("date")?;
            let f = f64::from_bits(u64::from_be_bytes(bytes.try_into().unwrap()));
            Ok(PValue::Date(f))
        }
        0x4 => {
            let bytes = data.get(p..p + size).ok_or("data")?.to_vec();
            Ok(PValue::Data(bytes))
        }
        0x5 => {
            let bytes = data.get(p..p + size).ok_or("ascii")?;
            Ok(PValue::String(String::from_utf8_lossy(bytes).into_owned()))
        }
        0x6 => {
            if size * 2 + p > data.len() {
                return Err("utf16".into());
            }
            let mut u = Vec::with_capacity(size);
            for i in 0..size {
                u.push(u16::from_be_bytes([data[p + i * 2], data[p + i * 2 + 1]]));
            }
            Ok(PValue::String(String::from_utf16_lossy(&u)))
        }
        0x8 => {
            // `1000 nnnn`: a big-endian UID of nnnn+1 bytes.
            let n = (marker & 0x0f) as usize + 1;
            let bytes = data.get(off + 1..off + 1 + n).ok_or("uid")?;
            if n > 8 {
                return Err("uid too wide".into());
            }
            Ok(PValue::Uid(bytes.iter().fold(0u64, |a, b| (a << 8) | *b as u64)))
        }
        0xA | 0xC => {
            let mut items = Vec::with_capacity(size);
            for i in 0..size {
                let r = be_usize(data.get(p + i * ref_size..p + (i + 1) * ref_size).ok_or("ref")?)?;
                items.push(read_object(data, offsets, ref_size, r)?);
            }
            Ok(PValue::Array(items))
        }
        0xD => {
            let mut pairs = Vec::with_capacity(size);
            for i in 0..size {
                let kr = be_usize(data.get(p + i * ref_size..p + (i + 1) * ref_size).ok_or("kref")?)?;
                let vr = be_usize(data.get(p + (size + i) * ref_size..p + (size + i + 1) * ref_size).ok_or("vref")?)?;
                let key = read_object(data, offsets, ref_size, kr)?;
                let val = read_object(data, offsets, ref_size, vr)?;
                let ks = match key {
                    PValue::String(s) => s,
                    other => format!("{other:?}"),
                };
                pairs.push((ks, val));
            }
            Ok(PValue::Dict(pairs))
        }
        _ => Err(format!("object type {marker:#x}")),
    }
}

fn read_inline_int(data: &[u8], p: usize) -> Result<(usize, usize), String> {
    let marker = *data.get(p).ok_or("size marker")?;
    if marker >> 4 != 0x1 {
        return Err("size is not an int".into());
    }
    let n = 1usize << (marker & 0x0f);
    let bytes = data.get(p + 1..p + 1 + n).ok_or("size bytes")?;
    Ok((be_usize(bytes)?, p + 1 + n))
}

fn be_signed(bytes: &[u8]) -> i128 {
    if bytes.is_empty() {
        return 0;
    }
    let mut v: i128 = if bytes[0] & 0x80 != 0 { -1 } else { 0 };
    for &b in bytes {
        v = (v << 8) | b as i128;
    }
    v
}

struct BinObj {
    bytes: Vec<u8>,
    refs: Vec<usize>,
}

fn write_binary(v: &PValue) -> Vec<u8> {
    let mut objs: Vec<PValue> = Vec::new();
    fn intern(objs: &mut Vec<PValue>, v: &PValue) -> usize {
        // Share only bools and null; everything else is unique so round-trips keep identity of strings.
        match v {
            PValue::Null | PValue::Bool(_) => {
                if let Some(i) = objs.iter().position(|e| e == v) {
                    return i;
                }
            }
            _ => {}
        }
        let idx = objs.len();
        objs.push(v.clone());
        match v {
            PValue::Array(items) => {
                for item in items {
                    intern(objs, item);
                }
            }
            PValue::Dict(pairs) => {
                for (k, val) in pairs {
                    intern(objs, &PValue::String(k.clone()));
                    intern(objs, val);
                }
            }
            _ => {}
        }
        idx
    }
    // Build in a stable order: walk and assign indexes depth-first, recording child indexes.
    struct Built {
        value: PValue,
        children: Vec<usize>,
    }
    fn build(v: &PValue, out: &mut Vec<Built>) -> usize {
        match v {
            PValue::Array(items) => {
                let idx = out.len();
                out.push(Built { value: PValue::Array(Vec::new()), children: Vec::new() });
                let kids: Vec<usize> = items.iter().map(|i| build(i, out)).collect();
                out[idx].children = kids;
                idx
            }
            PValue::Dict(pairs) => {
                let idx = out.len();
                out.push(Built { value: PValue::Dict(Vec::new()), children: Vec::new() });
                let mut kids = Vec::new();
                for (k, val) in pairs {
                    kids.push(build(&PValue::String(k.clone()), out));
                    kids.push(build(val, out));
                }
                out[idx].children = kids;
                idx
            }
            other => {
                let idx = out.len();
                out.push(Built { value: other.clone(), children: Vec::new() });
                idx
            }
        }
    }
    let mut built = Vec::new();
    let top = build(v, &mut built);
    let _ = intern;
    let _ = objs;
    let ref_size = if built.len() < 256 { 1 } else if built.len() < 65536 { 2 } else { 4 };
    let mut body = Vec::new();
    let mut offsets = Vec::new();
    for b in &built {
        offsets.push(8 + body.len());
        body.extend(encode_one(&b.value, &b.children, ref_size));
    }
    let table_off = 8 + body.len();
    let mut offset_size = 1;
    let max_off = offsets.iter().copied().max().unwrap_or(0);
    while (1usize << (8 * offset_size)) <= max_off && offset_size < 8 {
        offset_size += 1;
    }
    if offset_size == 3 {
        offset_size = 4;
    }
    let mut out = b"bplist00".to_vec();
    out.extend(body);
    for off in offsets {
        let bytes = off.to_be_bytes();
        out.extend_from_slice(&bytes[8 - offset_size..]);
    }
    let mut trailer = [0u8; 32];
    trailer[6] = offset_size as u8;
    trailer[7] = ref_size as u8;
    trailer[8..16].copy_from_slice(&(built.len() as u64).to_be_bytes());
    trailer[16..24].copy_from_slice(&(top as u64).to_be_bytes());
    trailer[24..32].copy_from_slice(&(table_off as u64).to_be_bytes());
    out.extend_from_slice(&trailer);
    out
}

fn encode_one(v: &PValue, children: &[usize], ref_size: usize) -> Vec<u8> {
    match v {
        PValue::Null => vec![0x00],
        PValue::Uid(n) => {
            let width = if *n <= 0xff { 1 } else if *n <= 0xffff { 2 } else if *n <= 0xffff_ffff { 4 } else { 8 };
            let mut o = vec![0x80 | (width as u8 - 1)];
            o.extend_from_slice(&n.to_be_bytes()[8 - width..]);
            o
        }
        PValue::Bool(false) => vec![0x08],
        PValue::Bool(true) => vec![0x09],
        PValue::Int(i) => encode_int(*i),
        PValue::Real(f) => {
            let mut o = vec![0x23];
            o.extend_from_slice(&f.to_bits().to_be_bytes());
            o
        }
        PValue::Date(f) => {
            let mut o = vec![0x33];
            o.extend_from_slice(&f.to_bits().to_be_bytes());
            o
        }
        PValue::Data(b) => {
            let mut o = count_marker(0x40, b.len());
            o.extend_from_slice(b);
            o
        }
        PValue::String(s) => {
            if s.is_ascii() {
                let mut o = count_marker(0x50, s.len());
                o.extend_from_slice(s.as_bytes());
                o
            } else {
                let units: Vec<u16> = s.encode_utf16().collect();
                let mut o = count_marker(0x60, units.len());
                for u in units {
                    o.extend_from_slice(&u.to_be_bytes());
                }
                o
            }
        }
        PValue::Array(_) => {
            let mut o = count_marker(0xA0, children.len());
            for c in children {
                push_ref(&mut o, *c, ref_size);
            }
            o
        }
        PValue::Dict(_) => {
            let n = children.len() / 2;
            let mut o = count_marker(0xD0, n);
            for c in children.iter().step_by(2) {
                push_ref(&mut o, *c, ref_size);
            }
            for c in children.iter().skip(1).step_by(2) {
                push_ref(&mut o, *c, ref_size);
            }
            o
        }
    }
}

fn encode_int(i: i128) -> Vec<u8> {
    let (marker, n) = if i >= i8::MIN as i128 && i <= u8::MAX as i128 {
        (0x10, 1)
    } else if i >= i16::MIN as i128 && i <= u16::MAX as i128 {
        (0x11, 2)
    } else if i >= i32::MIN as i128 && i <= u32::MAX as i128 {
        (0x12, 4)
    } else {
        (0x13, 8)
    };
    let bytes = (i as i64).to_be_bytes();
    let mut o = vec![marker];
    o.extend_from_slice(&bytes[8 - n..]);
    o
}

fn count_marker(base: u8, n: usize) -> Vec<u8> {
    if n < 15 {
        vec![base | n as u8]
    } else {
        let mut o = vec![base | 0x0f];
        o.extend(encode_int(n as i128));
        o
    }
}

fn push_ref(out: &mut Vec<u8>, r: usize, size: usize) {
    let bytes = (r as u64).to_be_bytes();
    out.extend_from_slice(&bytes[8 - size..]);
}

fn set_error(err: *mut CFTypeRef, msg: &str) {
    if err.is_null() {
        return;
    }
    unsafe { *err = super::error::create_simple(super::error::domain_cocoa(), 3840, msg) };
}

pub(super) fn lookup(n: &str) -> Option<u64> {
    match n {
        "CFPropertyListCreateWithData" => Some(cf_property_list_create_with_data as u64),
        "CFPropertyListCreateFromXMLData" => Some(cf_property_list_create_from_xml_data as u64),
        "CFPropertyListCreateData" => Some(cf_property_list_create_data as u64),
        "CFPropertyListCreateDeepCopy" => Some(cf_property_list_create_deep_copy as u64),
        "CFPropertyListIsValid" => Some(cf_property_list_is_valid as u64),
        _ => None,
    }
}

pub(super) unsafe extern "C" fn cf_property_list_create_with_data(_a: CFTypeRef, data: CFTypeRef, options: usize, fmt: *mut i64, err: *mut CFTypeRef) -> CFTypeRef {
    let Some(bytes) = super::data::bytes(data) else {
        set_error(err, "property list data is not CFData");
        return std::ptr::null();
    };
    match parse_bytes(&bytes) {
        Ok(v) => {
            if !fmt.is_null() {
                *fmt = if bytes.starts_with(b"bplist") { FMT_BINARY } else if bytes.starts_with(b"<") || bytes.windows(5).any(|w| w == b"<?xml") {
                    FMT_XML
                } else {
                    FMT_OPENSTEP
                };
            }
            let containers = options & OPT_MUTABLE_CONTAINERS != 0 || options & OPT_MUTABLE_LEAVES != 0;
            let leaves = options & OPT_MUTABLE_LEAVES != 0;
            to_cf(&v, containers, leaves)
        }
        Err(e) => {
            set_error(err, &e);
            std::ptr::null()
        }
    }
}
pub(super) unsafe extern "C" fn cf_property_list_create_from_xml_data(a: CFTypeRef, data: CFTypeRef, mutopt: usize, _err_str: *mut CFTypeRef) -> CFTypeRef {
    cf_property_list_create_with_data(a, data, mutopt, std::ptr::null_mut(), std::ptr::null_mut())
}
pub(super) unsafe extern "C" fn cf_property_list_create_data(_a: CFTypeRef, plist: CFTypeRef, format: i64, _options: usize, err: *mut CFTypeRef) -> CFTypeRef {
    let Some(v) = from_cf(plist) else {
        set_error(err, "value is not a property list");
        return std::ptr::null();
    };
    match write_bytes(&v, format) {
        Ok(b) => super::data::cf_data_create(std::ptr::null(), b.as_ptr(), b.len() as i64),
        Err(e) => {
            set_error(err, &e);
            std::ptr::null()
        }
    }
}
pub(super) unsafe extern "C" fn cf_property_list_create_deep_copy(_a: CFTypeRef, plist: CFTypeRef, options: usize) -> CFTypeRef {
    let Some(v) = from_cf(plist) else { return std::ptr::null() };
    let containers = options & OPT_MUTABLE_CONTAINERS != 0 || options & OPT_MUTABLE_LEAVES != 0;
    let leaves = options & OPT_MUTABLE_LEAVES != 0;
    to_cf(&v, containers, leaves)
}
pub(super) unsafe extern "C" fn cf_property_list_is_valid(plist: CFTypeRef, _format: i64) -> u8 {
    u8::from(from_cf(plist).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xml_binary_and_hand_built_string() {
        let v = PValue::Dict(vec![
            ("name".into(), PValue::String("spotify".into())),
            ("n".into(), PValue::Int(42)),
            ("ok".into(), PValue::Bool(true)),
            ("f".into(), PValue::Real(1.5)),
            ("d".into(), PValue::Data(vec![1, 2, 3, 4])),
            ("t".into(), PValue::Date(0.0)),
            ("a".into(), PValue::Array(vec![PValue::String("x".into()), PValue::Null])),
        ]);
        for fmt in [FMT_XML, FMT_BINARY] {
            let bytes = write_bytes(&v, fmt).unwrap();
            let back = parse_bytes(&bytes).unwrap();
            assert_eq!(back, v, "format {fmt}");
        }
        // Hand-built bplist00 containing the ASCII string "hi".
        let mut raw = b"bplist00".to_vec();
        raw.extend_from_slice(&[0x52, b'h', b'i']);
        raw.push(8);
        let mut trailer = [0u8; 32];
        trailer[6] = 1;
        trailer[7] = 1;
        trailer[15] = 1; // num objects
        trailer[31] = 11; // offset table
        raw.extend_from_slice(&trailer);
        match parse_bytes(&raw).unwrap() {
            PValue::String(s) => assert_eq!(s, "hi"),
            other => panic!("{other:?}"),
        }
        let xml = br#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>com.example.demo</string><key>N</key><integer>3</integer><key>Ok</key><true/></dict></plist>"#;
        let parsed = parse_bytes(xml).unwrap();
        match parsed {
            PValue::Dict(pairs) => {
                assert_eq!(pairs[0].0, "CFBundleIdentifier");
                assert_eq!(pairs[0].1, PValue::String("com.example.demo".into()));
                assert_eq!(pairs[2].1, PValue::Bool(true));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(parse_date("2001-01-01T00:00:00Z").unwrap(), 0.0);
        assert_eq!(format_date(0.0), "2001-01-01T00:00:00Z");
    }
}
