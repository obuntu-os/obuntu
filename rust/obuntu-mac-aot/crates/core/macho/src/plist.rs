//! Apple property lists: reading and writing the XML and the binary (`bplist00`) form.

use crate::{read_u64_be, MachoError, Result};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq)]
pub enum PlistValue {
    String(String),
    Integer(i64),
    Real(f64),
    Bool(bool),
    Data(Vec<u8>),
    /// Seconds since the start of 2001, UTC.
    Date(f64),
    /// A reference between objects of a keyed archive (binary form only).
    Uid(u64),
    Array(Vec<PlistValue>),
    Dict(BTreeMap<String, PlistValue>),
}

impl PlistValue {
    pub fn as_dict(&self) -> Option<&BTreeMap<String, PlistValue>> {
        if let Self::Dict(d) = self { Some(d) } else { None }
    }

    pub fn get_str(&self, key: &str) -> Option<&str> {
        match self.as_dict()?.get(key)? {
            Self::String(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        if let Self::String(s) = self { Some(s.as_str()) } else { None }
    }
}

/// Auto-detect and parse either a binary `bplist00` or XML property list.
pub fn parse_plist(data: &[u8]) -> Result<PlistValue> {
    if data.starts_with(b"bplist00") {
        parse_bplist(data)
    } else {
        let text = std::str::from_utf8(data)
            .map_err(|e| MachoError::CorruptPlist(format!("invalid UTF-8 XML plist: {e}")))?;
        parse_xml_plist(text)
    }
}

fn parse_bplist(data: &[u8]) -> Result<PlistValue> {
    if data.len() < 40 {
        return Err(MachoError::CorruptPlist("bplist00 shorter than trailer".into()));
    }
    let trailer = &data[data.len() - 32..];
    let offset_size = trailer[6] as usize;
    let obj_ref_size = trailer[7] as usize;
    let num_objects = read_u64_be(trailer, 8)? as usize;
    let top_object = read_u64_be(trailer, 16)? as usize;
    let offset_table_offset = read_u64_be(trailer, 24)? as usize;

    if offset_size == 0 || offset_size > 8 || obj_ref_size == 0 || obj_ref_size > 8 {
        return Err(MachoError::CorruptPlist("invalid bplist00 integer widths".into()));
    }
    if offset_table_offset + num_objects * offset_size > data.len() - 32 {
        return Err(MachoError::CorruptPlist("bplist00 offset table out of bounds".into()));
    }

    let mut offsets = Vec::with_capacity(num_objects);
    for i in 0..num_objects {
        let o = offset_table_offset + i * offset_size;
        offsets.push(read_be_uint(&data[o..o + offset_size]) as usize);
    }

    decode_bplist_obj(data, &offsets, obj_ref_size, top_object, 0)
}

fn read_be_uint(bytes: &[u8]) -> u64 {
    let mut v = 0u64;
    for &b in bytes {
        v = (v << 8) | b as u64;
    }
    v
}

fn read_bplist_len(data: &[u8], pos: &mut usize, low_nibble: u8) -> Result<usize> {
    if low_nibble != 0x0f {
        return Ok(low_nibble as usize);
    }
    if *pos >= data.len() {
        return Err(MachoError::CorruptPlist("truncated bplist length".into()));
    }
    let marker = data[*pos];
    *pos += 1;
    if (marker & 0xf0) != 0x10 {
        return Err(MachoError::CorruptPlist("expected integer length marker".into()));
    }
    let nbytes = 1usize << (marker & 0x0f);
    let end = pos.saturating_add(nbytes);
    let slice = data.get(*pos..end).ok_or_else(|| MachoError::CorruptPlist("truncated len int".into()))?;
    *pos = end;
    Ok(read_be_uint(slice) as usize)
}

fn decode_bplist_obj(
    data: &[u8],
    offsets: &[usize],
    ref_size: usize,
    idx: usize,
    depth: usize,
) -> Result<PlistValue> {
    if depth > 64 {
        return Err(MachoError::CorruptPlist("bplist recursion limit exceeded".into()));
    }
    let Some(&start) = offsets.get(idx) else {
        return Err(MachoError::CorruptPlist(format!("bplist object index {idx} out of bounds")));
    };
    if start >= data.len() {
        return Err(MachoError::CorruptPlist("bplist object offset out of bounds".into()));
    }
    let marker = data[start];
    let hi = marker & 0xf0;
    let lo = marker & 0x0f;
    let mut pos = start + 1;

    match hi {
        0x00 => match lo {
            0x08 => Ok(PlistValue::Bool(false)),
            0x09 => Ok(PlistValue::Bool(true)),
            _ => Err(MachoError::CorruptPlist(format!("unknown bplist object {marker:#x}"))),
        },
        0x10 => {
            // Only integers of 8 bytes are signed. Those of 16 bytes hold what fits in no 8.
            let nbytes = 1usize << lo;
            let slice = data.get(pos..pos + nbytes).ok_or_else(|| MachoError::CorruptPlist("int OOB".into()))?;
            Ok(PlistValue::Integer(read_be_uint(slice) as i64))
        }
        0x20 => {
            let nbytes = 1usize << lo;
            let slice = data.get(pos..pos + nbytes).ok_or_else(|| MachoError::CorruptPlist("real OOB".into()))?;
            let val = if nbytes == 4 {
                f32::from_bits(read_be_uint(slice) as u32) as f64
            } else if nbytes == 8 {
                f64::from_bits(read_be_uint(slice))
            } else {
                0.0
            };
            Ok(PlistValue::Real(val))
        }
        0x30 => {
            // CoreFoundation date (8-byte f64 seconds since 2001-01-01)
            let slice = data.get(pos..pos + 8).ok_or_else(|| MachoError::CorruptPlist("date OOB".into()))?;
            Ok(PlistValue::Date(f64::from_bits(read_be_uint(slice))))
        }
        0x80 => {
            let slice = data.get(pos..pos + lo as usize + 1).ok_or_else(|| MachoError::CorruptPlist("uid OOB".into()))?;
            Ok(PlistValue::Uid(read_be_uint(slice)))
        }
        0x40 => {
            let len = read_bplist_len(data, &mut pos, lo)?;
            let slice = data.get(pos..pos + len).ok_or_else(|| MachoError::CorruptPlist("data OOB".into()))?;
            Ok(PlistValue::Data(slice.to_vec()))
        }
        0x50 => {
            let len = read_bplist_len(data, &mut pos, lo)?;
            let slice = data.get(pos..pos + len).ok_or_else(|| MachoError::CorruptPlist("ascii OOB".into()))?;
            Ok(PlistValue::String(String::from_utf8_lossy(slice).into_owned()))
        }
        0x60 => {
            let len = read_bplist_len(data, &mut pos, lo)?;
            let byte_len = len * 2;
            let slice = data.get(pos..pos + byte_len).ok_or_else(|| MachoError::CorruptPlist("utf16 OOB".into()))?;
            let units: Vec<u16> = slice.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
            Ok(PlistValue::String(String::from_utf16_lossy(&units)))
        }
        0xa0 => {
            let count = read_bplist_len(data, &mut pos, lo)?;
            let mut arr = Vec::with_capacity(count);
            for i in 0..count {
                let r = pos + i * ref_size;
                let child_idx = read_be_uint(data.get(r..r + ref_size).ok_or_else(|| MachoError::CorruptPlist("arr ref OOB".into()))?) as usize;
                arr.push(decode_bplist_obj(data, offsets, ref_size, child_idx, depth + 1)?);
            }
            Ok(PlistValue::Array(arr))
        }
        0xd0 => {
            let count = read_bplist_len(data, &mut pos, lo)?;
            let mut dict = BTreeMap::new();
            let vals_start = pos + count * ref_size;
            for i in 0..count {
                let kr = pos + i * ref_size;
                let vr = vals_start + i * ref_size;
                let k_idx = read_be_uint(data.get(kr..kr + ref_size).ok_or_else(|| MachoError::CorruptPlist("dict kref OOB".into()))?) as usize;
                let v_idx = read_be_uint(data.get(vr..vr + ref_size).ok_or_else(|| MachoError::CorruptPlist("dict vref OOB".into()))?) as usize;
                let key = match decode_bplist_obj(data, offsets, ref_size, k_idx, depth + 1)? {
                    PlistValue::String(s) => s,
                    other => format!("{other:?}"),
                };
                let val = decode_bplist_obj(data, offsets, ref_size, v_idx, depth + 1)?;
                dict.insert(key, val);
            }
            Ok(PlistValue::Dict(dict))
        }
        _ => Err(MachoError::CorruptPlist(format!("unknown bplist object {marker:#x}"))),
    }
}

fn parse_xml_plist(input: &str) -> Result<PlistValue> {
    let start = input.find("<plist").unwrap_or(0);
    let body_start = input[start..].find('>').map(|i| start + i + 1).unwrap_or(0);
    let mut cursor = body_start;
    parse_xml_node(input, &mut cursor)
}

fn skip_ws_and_comments(s: &str, cur: &mut usize) {
    loop {
        while *cur < s.len() && s.as_bytes()[*cur].is_ascii_whitespace() {
            *cur += 1;
        }
        if s[*cur..].starts_with("<!--") {
            if let Some(end) = s[*cur + 4..].find("-->") {
                *cur += 4 + end + 3;
                continue;
            }
        }
        break;
    }
}

fn next_tag<'a>(s: &'a str, cur: &mut usize) -> Option<&'a str> {
    skip_ws_and_comments(s, cur);
    let rest = s.get(*cur..)?;
    if !rest.starts_with('<') {
        return None;
    }
    let end = rest.find('>')?;
    let tag = &rest[1..end];
    *cur += end + 1;
    Some(tag.trim())
}

fn read_text_until_close(s: &str, cur: &mut usize, close_tag: &str) -> String {
    let rest = &s[*cur..];
    if let Some(pos) = rest.find(close_tag) {
        let raw = &rest[..pos];
        *cur += pos + close_tag.len();
        xml_text(raw)
    } else {
        *cur = s.len();
        String::new()
    }
}

/// The text of an element: entities replaced, `CDATA` sections as they are.
fn xml_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(i) = rest.find(['&', '<']) {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        if let Some(section) = rest.strip_prefix("<![CDATA[") {
            let end = section.find("]]>").unwrap_or(section.len());
            out.push_str(&section[..end]);
            rest = section.get(end + 3..).unwrap_or("");
            continue;
        }
        let entity = rest.strip_prefix('&').and_then(|r| r.split_once(';')).and_then(|(name, _)| Some((name.len() + 2, entity(name)?)));
        match entity {
            Some((length, c)) => {
                out.push(c);
                rest = &rest[length..];
            }
            None => {
                out.push_str(&rest[..1]);
                rest = &rest[1..];
            }
        }
    }
    out + rest
}
fn entity(name: &str) -> Option<char> {
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        _ => {
            let number = name.strip_prefix('#')?;
            let code = match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16),
                None => number.parse(),
            };
            char::from_u32(code.ok()?)?
        }
    })
}

/// Decodes base64, skipping whitespace; `None` for anything else.
fn from_base64(text: &str) -> Option<Vec<u8>> {
    let (mut out, mut bits, mut count) = (Vec::with_capacity(text.len() * 3 / 4), 0u32, 0);
    for c in text.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            c if c.is_ascii_whitespace() => continue,
            _ => return None,
        };
        bits = bits << 6 | v as u32;
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    Some(out)
}
fn to_base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().fold(0u32, |n, &b| n << 8 | b as u32) << (8 * (3 - chunk.len()));
        for i in 0..4 {
            out.push(if i <= chunk.len() { DIGITS[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

/// Days from 1970 to a day of the Gregorian calendar (years starting in March, in eras of
/// 400 years).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let (era, yoe) = (y.div_euclid(400), y.rem_euclid(400));
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}
const SECONDS_TO_2001: f64 = 978_307_200.0;

/// `2026-12-22T10:30:00Z` as seconds since 2001.
fn parse_date(text: &str) -> Option<f64> {
    let (day, time) = text.trim().strip_suffix('Z')?.split_once('T')?;
    let numbers = |t: &str, by: char| t.split(by).map(|n| n.parse::<i64>().ok()).collect::<Option<Vec<_>>>();
    let ([y, m, d], [h, min, s]) = (<[i64; 3]>::try_from(numbers(day, '-')?).ok()?, <[i64; 3]>::try_from(numbers(time, ':')?).ok()?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some((days_from_civil(y, m, d) * 86_400 + h * 3600 + min * 60 + s) as f64 - SECONDS_TO_2001)
}
fn date_text(since_2001: f64) -> String {
    let t = (since_2001 + SECONDS_TO_2001).floor() as i64;
    let (day, s) = (t.div_euclid(86_400), t.rem_euclid(86_400));
    let z = day + 719_468;
    let (era, doe) = (z.div_euclid(146_097), z.rem_euclid(146_097));
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let y = yoe + era * 400 + (m <= 2) as i64;
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", s / 3600, s / 60 % 60, s % 60)
}

fn parse_xml_node(s: &str, cur: &mut usize) -> Result<PlistValue> {
    let tag = next_tag(s, cur).ok_or_else(|| MachoError::CorruptPlist("unexpected EOF in XML plist".into()))?;
    match tag {
        "true/" | "true /" => Ok(PlistValue::Bool(true)),
        "false/" | "false /" => Ok(PlistValue::Bool(false)),
        "string/" | "string /" => Ok(PlistValue::String(String::new())),
        "dict/" | "dict /" => Ok(PlistValue::Dict(BTreeMap::new())),
        "array/" | "array /" => Ok(PlistValue::Array(Vec::new())),
        "string" => Ok(PlistValue::String(read_text_until_close(s, cur, "</string>"))),
        "date" => {
            let text = read_text_until_close(s, cur, "</date>");
            parse_date(&text).map(PlistValue::Date).ok_or_else(|| MachoError::CorruptPlist(format!("not a date: {text}")))
        }
        "data/" | "data /" => Ok(PlistValue::Data(Vec::new())),
        "integer" => {
            let txt = read_text_until_close(s, cur, "</integer>");
            let digits = txt.trim();
            let value = match digits.trim_start_matches(['-', '+']).strip_prefix("0x") {
                Some(hex) => u64::from_str_radix(hex, 16).ok().map(|v| if digits.starts_with('-') { (v as i64).wrapping_neg() } else { v as i64 }),
                None => digits.parse::<i64>().ok().or_else(|| digits.parse::<u64>().ok().map(|v| v as i64)),
            };
            value.map(PlistValue::Integer).ok_or_else(|| MachoError::CorruptPlist(format!("not an integer: {digits}")))
        }
        "real" => {
            let txt = read_text_until_close(s, cur, "</real>");
            txt.trim().parse().map(PlistValue::Real).map_err(|_| MachoError::CorruptPlist(format!("not a number: {txt}")))
        }
        "data" => {
            let txt = read_text_until_close(s, cur, "</data>");
            from_base64(&txt).map(PlistValue::Data).ok_or_else(|| MachoError::CorruptPlist("not base64 data".into()))
        }
        "array" => {
            let mut arr = Vec::new();
            loop {
                skip_ws_and_comments(s, cur);
                if s[*cur..].starts_with("</array>") {
                    *cur += "</array>".len();
                    break;
                }
                if *cur >= s.len() {
                    break;
                }
                arr.push(parse_xml_node(s, cur)?);
            }
            Ok(PlistValue::Array(arr))
        }
        "dict" => {
            let mut map = BTreeMap::new();
            loop {
                skip_ws_and_comments(s, cur);
                if s[*cur..].starts_with("</dict>") {
                    *cur += "</dict>".len();
                    break;
                }
                if *cur >= s.len() {
                    break;
                }
                let ktag = next_tag(s, cur).ok_or_else(|| MachoError::CorruptPlist("expected <key>".into()))?;
                if ktag != "key" {
                    return Err(MachoError::CorruptPlist(format!("expected <key>, got <{ktag}>")));
                }
                let key = read_text_until_close(s, cur, "</key>");
                let val = parse_xml_node(s, cur)?;
                map.insert(key, val);
            }
            Ok(PlistValue::Dict(map))
        }
        other => Err(MachoError::CorruptPlist(format!("unsupported XML plist tag <{other}>"))),
    }
}

/// The XML form.
pub fn write_xml(value: &PlistValue) -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n",
    );
    write_xml_node(value, 0, &mut out);
    out + "</plist>\n"
}

fn write_xml_node(value: &PlistValue, depth: usize, out: &mut String) {
    let escape = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let tabs = "\t".repeat(depth);
    let line = match value {
        PlistValue::String(s) => format!("<string>{}</string>", escape(s)),
        PlistValue::Integer(i) => format!("<integer>{i}</integer>"),
        PlistValue::Real(r) if r.is_nan() => "<real>nan</real>".into(),
        PlistValue::Real(r) if r.is_infinite() => format!("<real>{}infinity</real>", if *r > 0.0 { "+" } else { "-" }),
        PlistValue::Real(r) => format!("<real>{r}</real>"),
        PlistValue::Bool(b) => format!("<{b}/>"),
        PlistValue::Date(d) => format!("<date>{}</date>", date_text(*d)),
        PlistValue::Data(d) => {
            let text = to_base64(d);
            let lines: String = text.as_bytes().chunks(76).map(|l| format!("{tabs}{}\n", String::from_utf8_lossy(l))).collect();
            format!("<data>\n{lines}{tabs}</data>")
        }
        // As the XML form of a keyed archive has it.
        PlistValue::Uid(u) => format!("<dict>\n{tabs}\t<key>CF$UID</key>\n{tabs}\t<integer>{u}</integer>\n{tabs}</dict>"),
        PlistValue::Array(a) if a.is_empty() => "<array/>".into(),
        PlistValue::Dict(d) if d.is_empty() => "<dict/>".into(),
        PlistValue::Array(a) => {
            out.push_str(&format!("{tabs}<array>\n"));
            a.iter().for_each(|v| write_xml_node(v, depth + 1, out));
            "</array>".into()
        }
        PlistValue::Dict(d) => {
            out.push_str(&format!("{tabs}<dict>\n"));
            for (k, v) in d {
                out.push_str(&format!("{tabs}\t<key>{}</key>\n", escape(k)));
                write_xml_node(v, depth + 1, out);
            }
            "</dict>".into()
        }
    };
    out.push_str(&format!("{tabs}{line}\n"));
}

/// The binary form.
pub fn write_binary(value: &PlistValue) -> Vec<u8> {
    /// An object with its references by index, which are written once their width is known.
    enum Object {
        Bytes(Vec<u8>),
        References(u8, usize, Vec<usize>),
    }
    fn header(kind: u8, count: usize) -> Vec<u8> {
        if count < 15 {
            return vec![kind | count as u8];
        }
        let mut b = vec![kind | 15];
        b.extend(integer(count as i64));
        b
    }
    fn integer(v: i64) -> Vec<u8> {
        let (marker, width) = match v {
            0..=0xff => (0x10, 1),
            0x100..=0xffff => (0x11, 2),
            0x1_0000..=0xffff_ffff => (0x12, 4),
            _ => (0x13, 8),
        };
        let mut b = vec![marker];
        b.extend(&v.to_be_bytes()[8 - width..]);
        b
    }
    fn string(s: &str) -> Vec<u8> {
        if s.is_ascii() {
            let mut b = header(0x50, s.len());
            b.extend(s.as_bytes());
            return b;
        }
        let units: Vec<u16> = s.encode_utf16().collect();
        let mut b = header(0x60, units.len());
        b.extend(units.iter().flat_map(|u| u.to_be_bytes()));
        b
    }
    fn add(v: &PlistValue, objects: &mut Vec<Object>, seen: &mut BTreeMap<Vec<u8>, usize>) -> usize {
        let bytes = match v {
            PlistValue::Array(items) => {
                let at = objects.len();
                objects.push(Object::Bytes(Vec::new()));
                let refs = items.iter().map(|i| add(i, objects, seen)).collect();
                objects[at] = Object::References(0xa0, items.len(), refs);
                return at;
            }
            PlistValue::Dict(d) => {
                let at = objects.len();
                objects.push(Object::Bytes(Vec::new()));
                let mut refs: Vec<usize> = d.keys().map(|k| add(&PlistValue::String(k.clone()), objects, seen)).collect();
                refs.extend(d.values().map(|v| add(v, objects, seen)).collect::<Vec<_>>());
                objects[at] = Object::References(0xd0, d.len(), refs);
                return at;
            }
            PlistValue::Bool(b) => vec![8 + *b as u8],
            PlistValue::Integer(i) => integer(*i),
            PlistValue::Real(r) => [&[0x23], &r.to_bits().to_be_bytes()[..]].concat(),
            PlistValue::Date(d) => [&[0x33], &d.to_bits().to_be_bytes()[..]].concat(),
            PlistValue::Uid(u) => {
                let mut b = integer(*u as i64);
                b[0] = 0x80 | (b.len() - 2) as u8;
                b
            }
            PlistValue::String(s) => string(s),
            PlistValue::Data(d) => {
                let mut b = header(0x40, d.len());
                b.extend(d);
                b
            }
        };
        // Equal values are written once.
        *seen.entry(bytes.clone()).or_insert_with(|| {
            objects.push(Object::Bytes(bytes));
            objects.len() - 1
        })
    }
    fn width(max: usize) -> usize {
        [1, 2, 4].into_iter().find(|w| max < 1 << (8 * w)).unwrap_or(8)
    }
    let mut objects = Vec::new();
    add(value, &mut objects, &mut BTreeMap::new());
    let reference = width(objects.len());
    let mut out = b"bplist00".to_vec();
    let mut offsets = Vec::with_capacity(objects.len());
    for o in &objects {
        offsets.push(out.len());
        match o {
            Object::Bytes(b) => out.extend(b),
            Object::References(kind, count, refs) => {
                out.extend(header(*kind, *count));
                out.extend(refs.iter().flat_map(|r| r.to_be_bytes()[8 - reference..].to_vec()));
            }
        }
    }
    let table = out.len();
    let offset = width(table);
    out.extend(offsets.iter().flat_map(|o| o.to_be_bytes()[8 - offset..].to_vec()));
    out.extend([0, 0, 0, 0, 0, 0, offset as u8, reference as u8]);
    out.extend((objects.len() as u64).to_be_bytes());
    out.extend(0u64.to_be_bytes());
    out.extend((table as u64).to_be_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_forms_give_back_what_was_written() {
        let long = "x".repeat(300);
        let dict = |v: Vec<(&str, PlistValue)>| PlistValue::Dict(v.into_iter().map(|(k, v)| (k.to_owned(), v)).collect());
        let all = dict(vec![
            ("text <&>", PlistValue::String("a & <b> \"é\" 🎨".into())),
            ("long", PlistValue::String(long)),
            ("numbers", PlistValue::Array([0, 255, 256, 70_000, 5_000_000_000, -1, i64::MIN].map(PlistValue::Integer).to_vec())),
            ("real", PlistValue::Real(-2.5)),
            ("yes", PlistValue::Bool(true)),
            ("no", PlistValue::Bool(false)),
            ("when", PlistValue::Date(819_628_200.0)),
            ("data", PlistValue::Data((0..=255).collect())),
            ("short data", PlistValue::Data(b"ab".to_vec())),
            ("empty", PlistValue::Array(vec![dict(vec![]), PlistValue::Array(vec![]), PlistValue::Data(vec![]), PlistValue::String(String::new())])),
            ("many", PlistValue::Array((0..400).map(PlistValue::Integer).collect())),
        ]);
        assert_eq!(parse_plist(write_xml(&all).as_bytes()).unwrap(), all);
        assert_eq!(parse_plist(&write_binary(&all)).unwrap(), all);
        assert_eq!(parse_plist(&write_binary(&PlistValue::Uid(300))).unwrap(), PlistValue::Uid(300));
    }

    #[test]
    fn xml_text_and_dates_are_decoded() {
        let xml = b"<plist><array><string>&#233;&#x41;&amp;lt;<![CDATA[<raw>]]></string><data>\n aGVs\n bG8= </data><date>2001-01-02T00:00:01Z</date><integer>0x10</integer></array></plist>";
        let expected = vec![
            PlistValue::String("éA&lt;<raw>".into()),
            PlistValue::Data(b"hello".to_vec()),
            PlistValue::Date(86_401.0),
            PlistValue::Integer(16),
        ];
        assert_eq!(parse_plist(xml).unwrap(), PlistValue::Array(expected));
        assert!(parse_plist(b"<plist><integer>x</integer></plist>").is_err());
    }
}
