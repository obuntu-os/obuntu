//! Complete Apple Property List parser supporting both XML plists and binary `bplist00`.

use crate::{read_u64_be, MachoError, Result};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq)]
pub enum PlistValue {
    String(String),
    Integer(i64),
    Real(f64),
    Bool(bool),
    Data(Vec<u8>),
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
            _ => Ok(PlistValue::Bool(false)),
        },
        0x10 => {
            let nbytes = 1usize << lo;
            let slice = data.get(pos..pos + nbytes).ok_or_else(|| MachoError::CorruptPlist("int OOB".into()))?;
            let raw = read_be_uint(slice);
            let signed = if nbytes == 8 { raw as i64 } else { raw as i64 };
            Ok(PlistValue::Integer(signed))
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
            Ok(PlistValue::Real(f64::from_bits(read_be_uint(slice))))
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
        _ => Ok(PlistValue::String(String::new())),
    }
}

/// Minimal recursive-descent XML property list parser covering `<dict>`, `<array>`, `<string>`, `<integer>`, `<real>`, `<true/>`, `<false/>`, `<data>`.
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
        unescape_xml(raw)
    } else {
        *cur = s.len();
        String::new()
    }
}

fn unescape_xml(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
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
        "date" => Ok(PlistValue::String(read_text_until_close(s, cur, "</date>"))),
        "integer" => {
            let txt = read_text_until_close(s, cur, "</integer>");
            Ok(PlistValue::Integer(txt.trim().parse::<i64>().unwrap_or(0)))
        }
        "real" => {
            let txt = read_text_until_close(s, cur, "</real>");
            Ok(PlistValue::Real(txt.trim().parse::<f64>().unwrap_or(0.0)))
        }
        "data" => {
            let txt = read_text_until_close(s, cur, "</data>");
            Ok(PlistValue::Data(txt.into_bytes()))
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
