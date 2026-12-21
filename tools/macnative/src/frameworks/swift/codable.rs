//! Swift `Codable`, `JSONDecoder`, `JSONEncoder`, `PropertyListDecoder`,
//! `KeyedDecodingContainer<K>`, `KeyedDecodingContainerProtocol`,
//! `UnkeyedDecodingContainer`, `SingleValueDecodingContainer`, and stdlib
//! `Decodable` initializers (`String`, `Optional`, `RawRepresentable`, `Date`,
//! `Data`, `URL`, `UUID`, `Array`, `Set`, `Dictionary`).

#![allow(non_snake_case, dead_code)]

use super::abi::{self, rd32, rd64, rd8, wr16, wr32, wr64, wr8, Frame};
use super::{arena, conformance, desc, generic, heap, interop, metadata, overlays, protocols, stdlib};
use crate::frameworks::corefoundation::cf::bridge;
use crate::frameworks::corefoundation::cf::plist::PValue;
use crate::frameworks::objc;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

// ---------------------------------------------------------------- CodableVal AST

#[derive(Clone, Debug, PartialEq)]
pub enum CodableVal {
    Null,
    Bool(bool),
    Int(i64),
    UInt(u64),
    Float(f64),
    Str(String),
    Bytes(Vec<u8>),
    Date(f64), // seconds since 2001-01-01 00:00:00 UTC
    Arr(Vec<CodableVal>),
    Obj(Vec<(String, CodableVal)>),
}

impl CodableVal {
    pub fn from_pvalue(pv: &PValue) -> Self {
        match pv {
            PValue::Null => CodableVal::Null,
            PValue::Bool(b) => CodableVal::Bool(*b),
            PValue::Int(i) => {
                if let Ok(v) = i64::try_from(*i) {
                    CodableVal::Int(v)
                } else if let Ok(v) = u64::try_from(*i) {
                    CodableVal::UInt(v)
                } else {
                    CodableVal::Float(*i as f64)
                }
            }
            PValue::Real(r) => CodableVal::Float(*r),
            PValue::String(s) => CodableVal::Str(s.clone()),
            PValue::Data(b) => CodableVal::Bytes(b.clone()),
            PValue::Date(t) => CodableVal::Date(*t),
            PValue::Array(items) => CodableVal::Arr(items.iter().map(Self::from_pvalue).collect()),
            PValue::Dict(pairs) => {
                CodableVal::Obj(pairs.iter().map(|(k, v)| (k.clone(), Self::from_pvalue(v))).collect())
            }
            PValue::Uid(u) => CodableVal::UInt(*u),
        }
    }

    pub fn is_null(&self) -> bool {
        matches!(self, CodableVal::Null)
    }
}

// ---------------------------------------------------------------- JSON / JSON5 Parser

const MAX_JSON_DEPTH: usize = 256;

struct JsonParser<'a> {
    b: &'a [u8],
    i: usize,
    json5: bool,
}

impl<'a> JsonParser<'a> {
    fn new(mut b: &'a [u8], json5: bool) -> Self {
        if b.starts_with(&[0xef, 0xbb, 0xbf]) {
            b = &b[3..];
        }
        Self { b, i: 0, json5 }
    }

    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }

    fn skip_ws(&mut self) {
        loop {
            while let Some(c) = self.peek() {
                if matches!(c, b' ' | b'\t' | b'\r' | b'\n' | 0x0b | 0x0c) {
                    self.i += 1;
                } else {
                    break;
                }
            }
            if !self.json5 {
                break;
            }
            if self.b[self.i..].starts_with(b"//") {
                self.i += 2;
                while let Some(c) = self.peek() {
                    self.i += 1;
                    if c == b'\n' {
                        break;
                    }
                }
                continue;
            }
            if self.b[self.i..].starts_with(b"/*") {
                self.i += 2;
                while self.i + 1 < self.b.len() {
                    if self.b[self.i] == b'*' && self.b[self.i + 1] == b'/' {
                        self.i += 2;
                        break;
                    }
                    self.i += 1;
                }
                continue;
            }
            break;
        }
    }

    fn parse_value(&mut self, depth: usize) -> Result<CodableVal, ()> {
        if depth > MAX_JSON_DEPTH {
            return Err(());
        }
        self.skip_ws();
        let c = self.peek().ok_or(())?;
        match c {
            b'{' => self.parse_obj(depth + 1),
            b'[' => self.parse_arr(depth + 1),
            b'"' => self.parse_str(b'"').map(CodableVal::Str),
            b'\'' if self.json5 => self.parse_str(b'\'').map(CodableVal::Str),
            b't' => self.expect_lit(b"true", CodableVal::Bool(true)),
            b'f' => self.expect_lit(b"false", CodableVal::Bool(false)),
            b'n' => self.expect_lit(b"null", CodableVal::Null),
            b'N' if self.json5 => self.expect_lit(b"NaN", CodableVal::Float(f64::NAN)),
            b'I' if self.json5 => self.expect_lit(b"Infinity", CodableVal::Float(f64::INFINITY)),
            b'-' | b'0'..=b'9' => self.parse_num(),
            b'+' | b'.' if self.json5 => self.parse_num(),
            _ => Err(()),
        }
    }

    fn expect_lit(&mut self, lit: &[u8], val: CodableVal) -> Result<CodableVal, ()> {
        if self.b[self.i..].starts_with(lit) {
            self.i += lit.len();
            Ok(val)
        } else {
            Err(())
        }
    }

    fn parse_hex4(&mut self) -> Result<u16, ()> {
        if self.i + 4 > self.b.len() {
            return Err(());
        }
        let s = std::str::from_utf8(&self.b[self.i..self.i + 4]).map_err(|_| ())?;
        let v = u16::from_str_radix(s, 16).map_err(|_| ())?;
        self.i += 4;
        Ok(v)
    }

    fn parse_str(&mut self, quote: u8) -> Result<String, ()> {
        if self.peek() != Some(quote) {
            return Err(());
        }
        self.i += 1;
        let mut out = String::new();
        let mut start = self.i;
        while self.i < self.b.len() {
            let c = self.b[self.i];
            if c == quote {
                if self.i > start {
                    out.push_str(std::str::from_utf8(&self.b[start..self.i]).map_err(|_| ())?);
                }
                self.i += 1;
                return Ok(out);
            }
            if c == b'\\' {
                if self.i > start {
                    out.push_str(std::str::from_utf8(&self.b[start..self.i]).map_err(|_| ())?);
                }
                self.i += 1;
                let esc = self.peek().ok_or(())?;
                self.i += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\'' => out.push('\''),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\x08'),
                    b'f' => out.push('\x0c'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'v' if self.json5 => out.push('\x0b'),
                    b'0' if self.json5 => out.push('\0'),
                    b'\n' if self.json5 => {}
                    b'\r' if self.json5 => {
                        if self.peek() == Some(b'\n') {
                            self.i += 1;
                        }
                    }
                    b'u' => {
                        let u = self.parse_hex4()?;
                        if (0xD800..=0xDBFF).contains(&u) {
                            if self.b[self.i..].starts_with(b"\\u") {
                                self.i += 2;
                                let lo = self.parse_hex4()?;
                                if (0xDC00..=0xDFFF).contains(&lo) {
                                    let cp = 0x10000 + (((u as u32 - 0xD800) << 10) | (lo as u32 - 0xDC00));
                                    out.push(char::from_u32(cp).unwrap_or('\u{FFFD}'));
                                } else {
                                    out.push('\u{FFFD}');
                                }
                            } else {
                                out.push('\u{FFFD}');
                            }
                        } else {
                            out.push(char::from_u32(u as u32).unwrap_or('\u{FFFD}'));
                        }
                    }
                    b'x' if self.json5 => {
                        if self.i + 2 > self.b.len() {
                            return Err(());
                        }
                        let s = std::str::from_utf8(&self.b[self.i..self.i + 2]).map_err(|_| ())?;
                        let v = u8::from_str_radix(s, 16).map_err(|_| ())?;
                        self.i += 2;
                        out.push(v as char);
                    }
                    _ => return Err(()),
                }
                start = self.i;
            } else if c < 0x20 && !self.json5 {
                return Err(());
            } else {
                self.i += 1;
            }
        }
        Err(())
    }

    fn parse_num(&mut self) -> Result<CodableVal, ()> {
        if self.json5 {
            if self.b[self.i..].starts_with(b"-Infinity") {
                self.i += 9;
                return Ok(CodableVal::Float(f64::NEG_INFINITY));
            }
            if self.b[self.i..].starts_with(b"+Infinity") {
                self.i += 9;
                return Ok(CodableVal::Float(f64::INFINITY));
            }
            if self.b[self.i..].starts_with(b"+NaN") || self.b[self.i..].starts_with(b"-NaN") {
                self.i += 4;
                return Ok(CodableVal::Float(f64::NAN));
            }
        }
        let start = self.i;
        let mut neg = false;
        if self.peek() == Some(b'-') {
            neg = true;
            self.i += 1;
        } else if self.json5 && self.peek() == Some(b'+') {
            self.i += 1;
        }
        if self.json5 && (self.b[self.i..].starts_with(b"0x") || self.b[self.i..].starts_with(b"0X")) {
            self.i += 2;
            let hs = self.i;
            while matches!(self.peek(), Some(c) if c.is_ascii_hexdigit()) {
                self.i += 1;
            }
            if self.i == hs {
                return Err(());
            }
            let hstr = std::str::from_utf8(&self.b[hs..self.i]).map_err(|_| ())?;
            let u = u64::from_str_radix(hstr, 16).map_err(|_| ())?;
            return Ok(if neg {
                CodableVal::Int(-(u as i64))
            } else if let Ok(v) = i64::try_from(u) {
                CodableVal::Int(v)
            } else {
                CodableVal::UInt(u)
            });
        }
        let mut is_float = false;
        let mut digits = 0usize;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.i += 1;
            digits += 1;
        }
        if self.peek() == Some(b'.') {
            is_float = true;
            self.i += 1;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.i += 1;
                digits += 1;
            }
        }
        if digits == 0 {
            return Err(());
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            is_float = true;
            self.i += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.i += 1;
            }
            let es = self.i;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.i += 1;
            }
            if self.i == es {
                return Err(());
            }
        }
        let raw = std::str::from_utf8(&self.b[start..self.i]).map_err(|_| ())?;
        let trimmed = raw.strip_prefix('+').unwrap_or(raw);
        if !is_float {
            if let Ok(v) = trimmed.parse::<i64>() {
                return Ok(CodableVal::Int(v));
            }
            if let Ok(v) = trimmed.parse::<u64>() {
                return Ok(CodableVal::UInt(v));
            }
        }
        let f = trimmed.parse::<f64>().map_err(|_| ())?;
        Ok(CodableVal::Float(f))
    }

    fn parse_arr(&mut self, depth: usize) -> Result<CodableVal, ()> {
        self.i += 1; // '['
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.i += 1;
            return Ok(CodableVal::Arr(items));
        }
        loop {
            items.push(self.parse_value(depth)?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.i += 1;
                    self.skip_ws();
                    if self.json5 && self.peek() == Some(b']') {
                        self.i += 1;
                        return Ok(CodableVal::Arr(items));
                    }
                }
                Some(b']') => {
                    self.i += 1;
                    return Ok(CodableVal::Arr(items));
                }
                _ => return Err(()),
            }
        }
    }

    fn parse_key(&mut self) -> Result<String, ()> {
        self.skip_ws();
        match self.peek() {
            Some(b'"') => self.parse_str(b'"'),
            Some(b'\'') if self.json5 => self.parse_str(b'\''),
            Some(c) if self.json5 && (c.is_ascii_alphabetic() || c == b'_' || c == b'$') => {
                let start = self.i;
                while matches!(self.peek(), Some(x) if x.is_ascii_alphanumeric() || x == b'_' || x == b'$') {
                    self.i += 1;
                }
                std::str::from_utf8(&self.b[start..self.i]).map(|s| s.to_string()).map_err(|_| ())
            }
            _ => Err(()),
        }
    }

    fn parse_obj(&mut self, depth: usize) -> Result<CodableVal, ()> {
        self.i += 1; // '{'
        let mut pairs: Vec<(String, CodableVal)> = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.i += 1;
            return Ok(CodableVal::Obj(pairs));
        }
        loop {
            let key = self.parse_key()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(());
            }
            self.i += 1;
            let val = self.parse_value(depth)?;
            // Last key wins for duplicate JSON keys (matches Foundation JSONDecoder).
            if let Some(existing) = pairs.iter_mut().find(|(k, _)| *k == key) {
                existing.1 = val;
            } else {
                pairs.push((key, val));
            }
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.i += 1;
                    self.skip_ws();
                    if self.json5 && self.peek() == Some(b'}') {
                        self.i += 1;
                        return Ok(CodableVal::Obj(pairs));
                    }
                }
                Some(b'}') => {
                    self.i += 1;
                    return Ok(CodableVal::Obj(pairs));
                }
                _ => return Err(()),
            }
        }
    }
}

pub fn parse_json(bytes: &[u8], json5: bool) -> Result<CodableVal, ()> {
    let mut p = JsonParser::new(bytes, json5);
    let v = p.parse_value(0)?;
    p.skip_ws();
    if p.i != p.b.len() {
        return Err(());
    }
    Ok(v)
}

// ---------------------------------------------------------------- Strategies & Helpers

#[derive(Clone, Debug, Default)]
pub enum KeyStrategy {
    #[default]
    UseDefaultKeys,
    ConvertFromSnakeCase,
    Custom(u64, u64),
}

#[derive(Clone, Debug, Default)]
pub enum DateStrategy {
    #[default]
    DeferredToDate,
    SecondsSince1970,
    MillisecondsSince1970,
    Iso8601,
    Formatted(u64),
    Custom(u64, u64),
}

#[derive(Clone, Debug, Default)]
pub enum DataStrategy {
    DeferredToData,
    #[default]
    Base64,
    Custom(u64, u64),
}

#[derive(Clone, Debug)]
pub struct DecoderConfig {
    pub key_strategy: KeyStrategy,
    pub date_strategy: DateStrategy,
    pub data_strategy: DataStrategy,
    pub user_info: u64,
}

impl Default for DecoderConfig {
    fn default() -> Self {
        Self {
            key_strategy: KeyStrategy::UseDefaultKeys,
            date_strategy: DateStrategy::DeferredToDate,
            data_strategy: DataStrategy::Base64,
            user_info: stdlib::empty_dict_singleton(),
        }
    }
}

/// Exact Apple `JSONDecoder.KeyDecodingStrategy.convertFromSnakeCase`.
pub fn convert_from_snake_case(s: &str) -> String {
    if s.is_empty() || !s.contains('_') {
        return s.to_string();
    }
    let bytes = s.as_bytes();
    let leading = bytes.iter().take_while(|&&b| b == b'_').count();
    if leading == bytes.len() {
        return s.to_string();
    }
    let trailing = bytes.iter().rev().take_while(|&&b| b == b'_').count();
    let mid = &s[leading..bytes.len() - trailing];
    let mut out = String::with_capacity(s.len());
    for _ in 0..leading {
        out.push('_');
    }
    let mut first = true;
    for part in mid.split('_') {
        if part.is_empty() {
            continue;
        }
        if first {
            out.push_str(part);
            first = false;
        } else {
            let mut chars = part.chars();
            if let Some(c) = chars.next() {
                for uc in c.to_uppercase() {
                    out.push(uc);
                }
                out.push_str(chars.as_str());
            }
        }
    }
    for _ in 0..trailing {
        out.push('_');
    }
    out
}

pub fn convert_to_snake_case(s: &str) -> String {
    if s.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len() + 4);
    for (i, &c) in chars.iter().enumerate() {
        if c.is_uppercase() {
            if i > 0 {
                let prev = chars[i - 1];
                let next_lower = chars.get(i + 1).map(|n| n.is_lowercase()).unwrap_or(false);
                if prev.is_lowercase() || prev.is_ascii_digit() || (prev.is_uppercase() && next_lower) {
                    out.push('_');
                }
            }
            for lc in c.to_lowercase() {
                out.push(lc);
            }
        } else {
            out.push(c);
        }
    }
    out
}

const APPLE_REF_EPOCH: f64 = 978_307_200.0;

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = y - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Parse RFC 3339 / ISO-8601 date string into Apple reference date (seconds since 2001-01-01 UTC).
pub fn parse_iso8601_date(s: &str) -> Option<f64> {
    let s = s.trim();
    if s.len() < 10 {
        return None;
    }
    let b = s.as_bytes();
    if b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let year: i64 = s[0..4].parse().ok()?;
    let month: i64 = s[5..7].parse().ok()?;
    let day: i64 = s[8..10].parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let mut hour: i64 = 0;
    let mut min: i64 = 0;
    let mut sec: i64 = 0;
    let mut frac: f64 = 0.0;
    let mut tz_off: i64 = 0;

    if s.len() > 10 {
        if !matches!(b[10], b'T' | b't' | b' ') || s.len() < 19 {
            return None;
        }
        hour = s[11..13].parse().ok()?;
        if b[13] != b':' || b[16] != b':' {
            return None;
        }
        min = s[14..16].parse().ok()?;
        sec = s[17..19].parse().ok()?;
        let mut rest = &s[19..];
        if let Some(after_dot) = rest.strip_prefix('.') {
            let n = after_dot.bytes().take_while(|c| c.is_ascii_digit()).count();
            if n > 0 {
                let frac_str = format!("0.{}", &after_dot[..n]);
                frac = frac_str.parse().unwrap_or(0.0);
                rest = &after_dot[n..];
            }
        }
        if !rest.is_empty() && !rest.eq_ignore_ascii_case("z") {
            let sign: i64 = match rest.as_bytes()[0] {
                b'+' => 1,
                b'-' => -1,
                _ => return None,
            };
            let tz = &rest[1..];
            let (th, tm): (i64, i64) = if tz.len() == 5 && tz.as_bytes()[2] == b':' {
                (tz[0..2].parse().ok()?, tz[3..5].parse().ok()?)
            } else if tz.len() == 4 {
                (tz[0..2].parse().ok()?, tz[2..4].parse().ok()?)
            } else if tz.len() == 2 {
                (tz[0..2].parse().ok()?, 0)
            } else {
                return None;
            };
            tz_off = sign * (th * 3600 + tm * 60);
        }
    }
    let days = days_from_civil(year, month, day);
    let unix_secs = (days * 86_400 + hour * 3600 + min * 60 + sec - tz_off) as f64 + frac;
    Some(unix_secs - APPLE_REF_EPOCH)
}

pub fn decode_base64(s: &str) -> Option<Vec<u8>> {
    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' | b'-' => Some(62),
            b'/' | b'_' => Some(63),
            _ => None,
        }
    }
    let clean: Vec<u8> = s.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if clean.is_empty() {
        return Some(Vec::new());
    }
    let mut out = Vec::with_capacity((clean.len() * 3) / 4);
    let mut buf = 0u32;
    let mut bits = 0u32;
    for b in clean {
        if b == b'=' {
            break;
        }
        let v = val(b)?;
        buf = (buf << 6) | (v as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    Some(out)
}

fn parse_uuid_bytes(s: &str) -> Option<[u8; 16]> {
    let hex: String = s.chars().filter(|&c| c != '-').collect();
    if hex.len() != 32 || !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let mut b = [0u8; 16];
    for i in 0..16 {
        b[i] = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(b)
}

pub fn make_cocoa_error(code: i64) -> u64 {
    let cls = objc::class_by_name("NSError");
    if cls == 0 {
        return 0;
    }
    let dom = bridge::str_new("NSCocoaErrorDomain", false) as u64;
    let err = unsafe { objc::msg_send(cls, "errorWithDomain:code:userInfo:", &[dom, code as u64, 0]) };
    interop::objc_release(dom);
    interop::objc_retain(err)
}

// ---------------------------------------------------------------- Strategy Enum Case Tags (*mFWC)

fn strategy_tag_cell(val: u32) -> u64 {
    let cell = arena::alloc(8, 8);
    wr32(cell, val);
    cell
}

fn kds_tag(v: u32) -> u64 {
    static CELLS: OnceLock<[u64; 3]> = OnceLock::new();
    CELLS.get_or_init(|| [strategy_tag_cell(0), strategy_tag_cell(1), strategy_tag_cell(2)])[v as usize]
}

fn dds_tag(v: u32) -> u64 {
    static CELLS: OnceLock<[u64; 6]> = OnceLock::new();
    CELLS.get_or_init(|| [
        strategy_tag_cell(0),
        strategy_tag_cell(1),
        strategy_tag_cell(2),
        strategy_tag_cell(3),
        strategy_tag_cell(4),
        strategy_tag_cell(5),
    ])[v as usize]
}

fn data_ds_tag(v: u32) -> u64 {
    static CELLS: OnceLock<[u64; 3]> = OnceLock::new();
    CELLS.get_or_init(|| [strategy_tag_cell(0), strategy_tag_cell(1), strategy_tag_cell(2)])[v as usize]
}

fn kes_tag(v: u32) -> u64 {
    static CELLS: OnceLock<[u64; 3]> = OnceLock::new();
    CELLS.get_or_init(|| [strategy_tag_cell(0), strategy_tag_cell(1), strategy_tag_cell(2)])[v as usize]
}

fn des_tag(v: u32) -> u64 {
    static CELLS: OnceLock<[u64; 6]> = OnceLock::new();
    CELLS.get_or_init(|| [
        strategy_tag_cell(0),
        strategy_tag_cell(1),
        strategy_tag_cell(2),
        strategy_tag_cell(3),
        strategy_tag_cell(4),
        strategy_tag_cell(5),
    ])[v as usize]
}

// ---------------------------------------------------------------- Refcounted Codable Box

enum BoxInner {
    Decoder {
        val: Arc<CodableVal>,
        cfg: Arc<DecoderConfig>,
        path: Vec<String>,
    },
    Keyed {
        val: Arc<CodableVal>,
        cfg: Arc<DecoderConfig>,
        path: Vec<String>,
        key_md: u64,
        key_wt: u64,
    },
    KeyedCustom {
        c_ptr: u64,
        c_md: u64,
        c_wt: u64,
        key_md: u64,
    },
    Unkeyed {
        val: Arc<CodableVal>,
        cfg: Arc<DecoderConfig>,
        path: Vec<String>,
        index: AtomicUsize,
    },
    SingleValue {
        val: Arc<CodableVal>,
        cfg: Arc<DecoderConfig>,
        path: Vec<String>,
    },
}

extern "C" fn body_codable_box_destroy(f: &mut Frame) {
    let obj = f.self_;
    if obj >= 0x10000 {
        let raw = rd64(obj + 16) as *mut BoxInner;
        if !raw.is_null() {
            wr64(obj + 16, 0);
            let inner = unsafe { Box::from_raw(raw) };
            if let BoxInner::KeyedCustom { c_ptr, c_md, .. } = *inner {
                if c_ptr >= 0x1000 && c_md >= 0x1000 {
                    let sz = metadata::size_of(c_md);
                    let align = metadata::align_mask_of(c_md).max(15);
                    if sz > 0 {
                        metadata::vwt_destroy(c_md, c_ptr);
                    }
                    heap::swift_slowDealloc(c_ptr, sz.max(16), align);
                }
            }
        }
        heap::swift_deallocObject(obj, 32, 7);
    }
}
crate::swift_entry!(obuntu_codable_box_destroy, body_codable_box_destroy);

fn codable_box_md() -> u64 {
    static MD: OnceLock<u64> = OnceLock::new();
    *MD.get_or_init(|| {
        let full = arena::alloc(16 + 80, 16);
        wr64(full, crate::entry_addr!(obuntu_codable_box_destroy));
        wr64(full + 8, metadata::builtins().native);
        let md = full + 16;
        wr64(md, 0);
        wr64(md + 8, interop::swift_object_class());
        wr32(md + 32, 2); // Swift class flag
        wr32(md + 40, metadata::CF_USES_SWIFT_REFCOUNTING);
        wr32(md + 48, 32); // instanceSize
        wr16(md + 52, 7); // alignMask
        wr32(md + 56, 80); // classSize
        wr32(md + 60, 16); // classAddressPoint
        md
    })
}

fn alloc_box(inner: BoxInner) -> u64 {
    let obj = heap::swift_allocObject(codable_box_md(), 32, 7);
    let raw = Box::into_raw(Box::new(inner)) as u64;
    wr64(obj + 16, raw);
    obj
}

fn unwrap_box_ptr(self_arg: u64) -> Option<u64> {
    if self_arg < 0x10000 {
        return None;
    }
    let bm = codable_box_md();
    if abi::try_rd64(self_arg) == Some(bm) {
        return Some(self_arg);
    }
    if let Some(p) = abi::try_rd64(self_arg) {
        if p >= 0x10000 && abi::try_rd64(p) == Some(bm) {
            return Some(p);
        }
    }
    None
}

fn box_inner<'a>(self_arg: u64) -> Option<&'a BoxInner> {
    let obj = unwrap_box_ptr(self_arg)?;
    let raw = rd64(obj + 16) as *const BoxInner;
    if raw.is_null() {
        None
    } else {
        Some(unsafe { &*raw })
    }
}

/// Check if an existential `any Decoder` pointer (`dec_ex`) is our `ObuntuDecoder`.
pub fn decoder_ex_val(dec_ex: u64) -> Option<(Arc<CodableVal>, Arc<DecoderConfig>, Vec<String>)> {
    if dec_ex < 0x10000 {
        return None;
    }
    if abi::try_rd64(dec_ex + 24) != Some(obuntu_decoder_struct_md()) {
        return None;
    }
    match box_inner(dec_ex)? {
        BoxInner::Decoder { val, cfg, path } => Some((val.clone(), cfg.clone(), path.clone())),
        _ => None,
    }
}

// ---------------------------------------------------------------- Struct Metadata & Witness Tables

fn make_box_holder_struct(name: &str) -> (u64, u64) {
    stdlib::make_value_type("Swift", name, false, metadata::builtins().native)
}

fn obuntu_decoder_type() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| make_box_holder_struct("_ObuntuDecoder"))
}
pub fn obuntu_decoder_struct_md() -> u64 { obuntu_decoder_type().1 }

fn obuntu_unkeyed_type() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| make_box_holder_struct("_ObuntuUnkeyedDecodingContainer"))
}
fn obuntu_unkeyed_struct_md() -> u64 { obuntu_unkeyed_type().1 }

fn obuntu_svc_type() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| make_box_holder_struct("_ObuntuSingleValueDecodingContainer"))
}
fn obuntu_svc_struct_md() -> u64 { obuntu_svc_type().1 }

fn desc_kdc() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| {
        stdlib::make_generic_value_desc(
            "Swift",
            "KeyedDecodingContainer",
            false,
            1,
            metadata::builtins().native,
            0,
        )
    })
}

extern "C" fn ma_kdc(req: u64, key_md: u64) -> metadata::MetadataResponse {
    let args = [key_md];
    generic::swift_getGenericMetadata(req, args.as_ptr() as u64, desc_kdc())
}

fn set_proto_slot(wt: u64, proto: u64, req_sym: &str, impl_addr: u64) {
    if let Some(req) = protocols::requirement(req_sym) {
        let start = desc::protocol_requirements_start(proto);
        if req >= start {
            wr64(wt + 8 + (req - start), impl_addr);
        }
    }
}

pub fn obuntu_decoder_wt() -> u64 {
    static WT: OnceLock<u64> = OnceLock::new();
    *WT.get_or_init(|| {
        let p = stdlib::proto_decoder();
        let n = desc::protocol_num_requirements(p) as usize;
        let wt = stdlib::make_witness_table(p, obuntu_decoder_type().0, &vec![0u64; n]);
        set_proto_slot(wt, p, "_$ss7DecoderP10codingPathSays9CodingKey_pGvgTq", crate::entry_addr!(obuntu_dec_coding_path));
        set_proto_slot(wt, p, "_$ss7DecoderP8userInfoSDys010CodingUserC3KeyVypGvgTq", crate::entry_addr!(obuntu_dec_user_info));
        set_proto_slot(wt, p, "_$ss7DecoderP9container7keyedBys22KeyedDecodingContainerVyqd__Gqd__m_tKs9CodingKeyRd__lFTq", crate::entry_addr!(obuntu_dec_keyed_container));
        set_proto_slot(wt, p, "_$ss7DecoderP16unkeyedContainers015UnkeyedDecodingC0_pyKFTq", crate::entry_addr!(obuntu_dec_unkeyed_container));
        set_proto_slot(wt, p, "_$ss7DecoderP20singleValueContainers06Singlec8DecodingD0_pyKFTq", crate::entry_addr!(obuntu_dec_single_value_container));
        conformance::register_direct_conformance(obuntu_decoder_struct_md(), p, wt);
        wt
    })
}

fn obuntu_svc_wt() -> u64 {
    static WT: OnceLock<u64> = OnceLock::new();
    *WT.get_or_init(|| {
        let p = stdlib::proto_single_value_decoding_container();
        let n = desc::protocol_num_requirements(p) as usize;
        let wt = stdlib::make_witness_table(p, obuntu_svc_type().0, &vec![0u64; n]);
        set_proto_slot(wt, p, "_$ss28SingleValueDecodingContainerP10codingPathSays9CodingKey_pGvgTq", crate::entry_addr!(obuntu_dec_coding_path));
        set_proto_slot(wt, p, "_$ss28SingleValueDecodingContainerP9decodeNilSbyFTq", crate::entry_addr!(obuntu_svc_decode_nil));
        set_proto_slot(wt, p, "_$ss28SingleValueDecodingContainerP6decodeyS2bmKFTq", crate::entry_addr!(obuntu_svc_decode_bool));
        set_proto_slot(wt, p, "_$ss28SingleValueDecodingContainerP6decodeyS2SmKFTq", crate::entry_addr!(obuntu_svc_decode_string));
        set_proto_slot(wt, p, "_$ss28SingleValueDecodingContainerP6decodeyS2dmKFTq", crate::entry_addr!(obuntu_svc_decode_double));
        set_proto_slot(wt, p, "_$ss28SingleValueDecodingContainerP6decodeyS2fmKFTq", crate::entry_addr!(obuntu_svc_decode_float));
        set_proto_slot(wt, p, "_$ss28SingleValueDecodingContainerP6decodeyS2imKFTq", crate::entry_addr!(obuntu_svc_decode_int));
        set_proto_slot(wt, p, "_$ss28SingleValueDecodingContainerP6decodeys4Int8VAEmKFTq", crate::entry_addr!(obuntu_svc_decode_int8));
        set_proto_slot(wt, p, "_$ss28SingleValueDecodingContainerP6decodeys5Int16VAEmKFTq", crate::entry_addr!(obuntu_svc_decode_int16));
        set_proto_slot(wt, p, "_$ss28SingleValueDecodingContainerP6decodeys5Int32VAEmKFTq", crate::entry_addr!(obuntu_svc_decode_int32));
        set_proto_slot(wt, p, "_$ss28SingleValueDecodingContainerP6decodeys5Int64VAEmKFTq", crate::entry_addr!(obuntu_svc_decode_int64));
        set_proto_slot(wt, p, "_$ss28SingleValueDecodingContainerP6decodeyS2umKFTq", crate::entry_addr!(obuntu_svc_decode_uint));
        set_proto_slot(wt, p, "_$ss28SingleValueDecodingContainerP6decodeys5UInt8VAEmKFTq", crate::entry_addr!(obuntu_svc_decode_uint8));
        set_proto_slot(wt, p, "_$ss28SingleValueDecodingContainerP6decodeys6UInt16VAEmKFTq", crate::entry_addr!(obuntu_svc_decode_uint16));
        set_proto_slot(wt, p, "_$ss28SingleValueDecodingContainerP6decodeys6UInt32VAEmKFTq", crate::entry_addr!(obuntu_svc_decode_uint32));
        set_proto_slot(wt, p, "_$ss28SingleValueDecodingContainerP6decodeys6UInt64VAEmKFTq", crate::entry_addr!(obuntu_svc_decode_uint64));
        set_proto_slot(wt, p, "_$ss28SingleValueDecodingContainerP6decodeyqd__qd__mKSeRd__lFTq", crate::entry_addr!(obuntu_svc_decode_generic));
        conformance::register_direct_conformance(obuntu_svc_struct_md(), p, wt);
        wt
    })
}

fn obuntu_unkeyed_wt() -> u64 {
    static WT: OnceLock<u64> = OnceLock::new();
    *WT.get_or_init(|| {
        let p = stdlib::proto_unkeyed_decoding_container();
        let n = desc::protocol_num_requirements(p) as usize;
        let wt = stdlib::make_witness_table(p, obuntu_unkeyed_type().0, &vec![0u64; n]);
        set_proto_slot(wt, p, "_$ss24UnkeyedDecodingContainerP10codingPathSays9CodingKey_pGvgTq", crate::entry_addr!(obuntu_dec_coding_path));
        set_proto_slot(wt, p, "_$ss24UnkeyedDecodingContainerP5countSiSgvgTq", crate::entry_addr!(obuntu_udc_count));
        set_proto_slot(wt, p, "_$ss24UnkeyedDecodingContainerP7isAtEndSbvgTq", crate::entry_addr!(obuntu_udc_is_at_end));
        set_proto_slot(wt, p, "_$ss24UnkeyedDecodingContainerP12currentIndexSivgTq", crate::entry_addr!(obuntu_udc_current_index));
        set_proto_slot(wt, p, "_$ss24UnkeyedDecodingContainerP9decodeNilSbyKFTq", crate::entry_addr!(obuntu_udc_decode_nil));
        set_proto_slot(wt, p, "_$ss24UnkeyedDecodingContainerP6decodeyS2bmKFTq", crate::entry_addr!(obuntu_udc_decode_bool));
        set_proto_slot(wt, p, "_$ss24UnkeyedDecodingContainerP6decodeyS2SmKFTq", crate::entry_addr!(obuntu_udc_decode_string));
        set_proto_slot(wt, p, "_$ss24UnkeyedDecodingContainerP6decodeyS2dmKFTq", crate::entry_addr!(obuntu_udc_decode_double));
        set_proto_slot(wt, p, "_$ss24UnkeyedDecodingContainerP6decodeyS2fmKFTq", crate::entry_addr!(obuntu_udc_decode_float));
        set_proto_slot(wt, p, "_$ss24UnkeyedDecodingContainerP6decodeyS2imKFTq", crate::entry_addr!(obuntu_udc_decode_int));
        set_proto_slot(wt, p, "_$ss24UnkeyedDecodingContainerP6decodeys4Int8VAEmKFTq", crate::entry_addr!(obuntu_udc_decode_int8));
        set_proto_slot(wt, p, "_$ss24UnkeyedDecodingContainerP6decodeys5Int16VAEmKFTq", crate::entry_addr!(obuntu_udc_decode_int16));
        set_proto_slot(wt, p, "_$ss24UnkeyedDecodingContainerP6decodeys5Int32VAEmKFTq", crate::entry_addr!(obuntu_udc_decode_int32));
        set_proto_slot(wt, p, "_$ss24UnkeyedDecodingContainerP6decodeys5Int64VAEmKFTq", crate::entry_addr!(obuntu_udc_decode_int64));
        set_proto_slot(wt, p, "_$ss24UnkeyedDecodingContainerP6decodeyS2umKFTq", crate::entry_addr!(obuntu_udc_decode_uint));
        set_proto_slot(wt, p, "_$ss24UnkeyedDecodingContainerP6decodeys5UInt8VAEmKFTq", crate::entry_addr!(obuntu_udc_decode_uint8));
        set_proto_slot(wt, p, "_$ss24UnkeyedDecodingContainerP6decodeys6UInt16VAEmKFTq", crate::entry_addr!(obuntu_udc_decode_uint16));
        set_proto_slot(wt, p, "_$ss24UnkeyedDecodingContainerP6decodeys6UInt32VAEmKFTq", crate::entry_addr!(obuntu_udc_decode_uint32));
        set_proto_slot(wt, p, "_$ss24UnkeyedDecodingContainerP6decodeys6UInt64VAEmKFTq", crate::entry_addr!(obuntu_udc_decode_uint64));
        set_proto_slot(wt, p, "_$ss24UnkeyedDecodingContainerP6decodeyqd__qd__mKSeRd__lFTq", crate::entry_addr!(obuntu_udc_decode_generic));
        set_proto_slot(wt, p, "_$ss24UnkeyedDecodingContainerP15decodeIfPresentyS2bmKFTq", crate::entry_addr!(obuntu_udc_opt_bool));
        set_proto_slot(wt, p, "_$ss24UnkeyedDecodingContainerP15decodeIfPresentySbSgSbmKFTq", crate::entry_addr!(obuntu_udc_opt_bool));
        set_proto_slot(wt, p, "_$ss24UnkeyedDecodingContainerP15decodeIfPresentySSSgSSmKFTq", crate::entry_addr!(obuntu_udc_opt_string));
        set_proto_slot(wt, p, "_$ss24UnkeyedDecodingContainerP15decodeIfPresentySdSgSdmKFTq", crate::entry_addr!(obuntu_udc_opt_double));
        set_proto_slot(wt, p, "_$ss24UnkeyedDecodingContainerP15decodeIfPresentySfSgSfmKFTq", crate::entry_addr!(obuntu_udc_opt_float));
        set_proto_slot(wt, p, "_$ss24UnkeyedDecodingContainerP15decodeIfPresentySiSgSimKFTq", crate::entry_addr!(obuntu_udc_opt_int));
        set_proto_slot(wt, p, "_$ss24UnkeyedDecodingContainerP15decodeIfPresentys4Int8VSgAEmKFTq", crate::entry_addr!(obuntu_udc_opt_int8));
        set_proto_slot(wt, p, "_$ss24UnkeyedDecodingContainerP15decodeIfPresentys5Int16VSgAEmKFTq", crate::entry_addr!(obuntu_udc_opt_int16));
        set_proto_slot(wt, p, "_$ss24UnkeyedDecodingContainerP15decodeIfPresentys5Int32VSgAEmKFTq", crate::entry_addr!(obuntu_udc_opt_int32));
        set_proto_slot(wt, p, "_$ss24UnkeyedDecodingContainerP15decodeIfPresentys5Int64VSgAEmKFTq", crate::entry_addr!(obuntu_udc_opt_int64));
        set_proto_slot(wt, p, "_$ss24UnkeyedDecodingContainerP15decodeIfPresentySuSgSumKFTq", crate::entry_addr!(obuntu_udc_opt_uint));
        set_proto_slot(wt, p, "_$ss24UnkeyedDecodingContainerP15decodeIfPresentys5UInt8VSgAEmKFTq", crate::entry_addr!(obuntu_udc_opt_uint8));
        set_proto_slot(wt, p, "_$ss24UnkeyedDecodingContainerP15decodeIfPresentys6UInt16VSgAEmKFTq", crate::entry_addr!(obuntu_udc_opt_uint16));
        set_proto_slot(wt, p, "_$ss24UnkeyedDecodingContainerP15decodeIfPresentys6UInt32VSgAEmKFTq", crate::entry_addr!(obuntu_udc_opt_uint32));
        set_proto_slot(wt, p, "_$ss24UnkeyedDecodingContainerP15decodeIfPresentys6UInt64VSgAEmKFTq", crate::entry_addr!(obuntu_udc_opt_uint64));
        set_proto_slot(wt, p, "_$ss24UnkeyedDecodingContainerP15decodeIfPresentyqd__Sgqd__mKSeRd__lFTq", crate::entry_addr!(obuntu_udc_opt_generic));
        set_proto_slot(wt, p, "_$ss24UnkeyedDecodingContainerP06nestedC07keyedBys05KeyedbC0Vyqd__Gqd__m_tKs9CodingKeyRd__lFTq", crate::entry_addr!(obuntu_udc_nested_keyed));
        set_proto_slot(wt, p, "_$ss24UnkeyedDecodingContainerP06nestedaC0sAA_pyKFTq", crate::entry_addr!(obuntu_udc_nested_unkeyed));
        set_proto_slot(wt, p, "_$ss24UnkeyedDecodingContainerP12superDecoders0E0_pyKFTq", crate::entry_addr!(obuntu_udc_super_decoder));
        conformance::register_direct_conformance(obuntu_unkeyed_struct_md(), p, wt);
        wt
    })
}

fn kdc_protocol_wt() -> u64 {
    static WT: OnceLock<u64> = OnceLock::new();
    *WT.get_or_init(|| {
        let p = stdlib::proto_keyed_decoding_container_protocol();
        let n = desc::protocol_num_requirements(p) as usize;
        let wt = stdlib::make_witness_table_unregistered(p, desc_kdc(), &vec![0u64; n]);
        set_proto_slot(wt, p, "_$ss30KeyedDecodingContainerProtocolP10codingPathSays9CodingKey_pGvgTq", crate::entry_addr!(obuntu_dec_coding_path));
        set_proto_slot(wt, p, "_$ss30KeyedDecodingContainerProtocolP7allKeysSay3KeyQzGvgTq", crate::entry_addr!(obuntu_kdc_all_keys));
        set_proto_slot(wt, p, "_$ss30KeyedDecodingContainerProtocolP8containsySb3KeyQzFTq", crate::entry_addr!(obuntu_kdc_contains));
        set_proto_slot(wt, p, "_$ss30KeyedDecodingContainerProtocolP9decodeNil6forKeySb0H0Qz_tKFTq", crate::entry_addr!(obuntu_kdc_decode_nil));
        set_proto_slot(wt, p, "_$ss30KeyedDecodingContainerProtocolP6decode_6forKeyS2bm_0G0QztKFTq", crate::entry_addr!(obuntu_kdc_decode_bool));
        set_proto_slot(wt, p, "_$ss30KeyedDecodingContainerProtocolP6decode_6forKeyS2Sm_0G0QztKFTq", crate::entry_addr!(obuntu_kdc_decode_string));
        set_proto_slot(wt, p, "_$ss30KeyedDecodingContainerProtocolP6decode_6forKeyS2dm_0G0QztKFTq", crate::entry_addr!(obuntu_kdc_decode_double));
        set_proto_slot(wt, p, "_$ss30KeyedDecodingContainerProtocolP6decode_6forKeyS2fm_0G0QztKFTq", crate::entry_addr!(obuntu_kdc_decode_float));
        set_proto_slot(wt, p, "_$ss30KeyedDecodingContainerProtocolP6decode_6forKeyS2im_0G0QztKFTq", crate::entry_addr!(obuntu_kdc_decode_int));
        set_proto_slot(wt, p, "_$ss30KeyedDecodingContainerProtocolP6decode_6forKeys4Int8VAFm_0G0QztKFTq", crate::entry_addr!(obuntu_kdc_decode_int8));
        set_proto_slot(wt, p, "_$ss30KeyedDecodingContainerProtocolP6decode_6forKeys5Int16VAFm_0G0QztKFTq", crate::entry_addr!(obuntu_kdc_decode_int16));
        set_proto_slot(wt, p, "_$ss30KeyedDecodingContainerProtocolP6decode_6forKeys5Int32VAFm_0G0QztKFTq", crate::entry_addr!(obuntu_kdc_decode_int32));
        set_proto_slot(wt, p, "_$ss30KeyedDecodingContainerProtocolP6decode_6forKeys5Int64VAFm_0G0QztKFTq", crate::entry_addr!(obuntu_kdc_decode_int64));
        set_proto_slot(wt, p, "_$ss30KeyedDecodingContainerProtocolP6decode_6forKeyS2um_0G0QztKFTq", crate::entry_addr!(obuntu_kdc_decode_uint));
        set_proto_slot(wt, p, "_$ss30KeyedDecodingContainerProtocolP6decode_6forKeys5UInt8VAFm_0G0QztKFTq", crate::entry_addr!(obuntu_kdc_decode_uint8));
        set_proto_slot(wt, p, "_$ss30KeyedDecodingContainerProtocolP6decode_6forKeys6UInt16VAFm_0G0QztKFTq", crate::entry_addr!(obuntu_kdc_decode_uint16));
        set_proto_slot(wt, p, "_$ss30KeyedDecodingContainerProtocolP6decode_6forKeys6UInt32VAFm_0G0QztKFTq", crate::entry_addr!(obuntu_kdc_decode_uint32));
        set_proto_slot(wt, p, "_$ss30KeyedDecodingContainerProtocolP6decode_6forKeys6UInt64VAFm_0G0QztKFTq", crate::entry_addr!(obuntu_kdc_decode_uint64));
        set_proto_slot(wt, p, "_$ss30KeyedDecodingContainerProtocolP6decode_6forKeyqd__qd__m_0G0QztKSeRd__lFTq", crate::entry_addr!(obuntu_kdc_decode_generic));
        set_proto_slot(wt, p, "_$ss30KeyedDecodingContainerProtocolP15decodeIfPresent_6forKeySbSgSbm_0I0QztKFTq", crate::entry_addr!(obuntu_kdc_opt_bool));
        set_proto_slot(wt, p, "_$ss30KeyedDecodingContainerProtocolP15decodeIfPresent_6forKeySSSgSSm_0I0QztKFTq", crate::entry_addr!(obuntu_kdc_opt_string));
        set_proto_slot(wt, p, "_$ss30KeyedDecodingContainerProtocolP15decodeIfPresent_6forKeySdSgSdm_0I0QztKFTq", crate::entry_addr!(obuntu_kdc_opt_double));
        set_proto_slot(wt, p, "_$ss30KeyedDecodingContainerProtocolP15decodeIfPresent_6forKeySfSgSfm_0I0QztKFTq", crate::entry_addr!(obuntu_kdc_opt_float));
        set_proto_slot(wt, p, "_$ss30KeyedDecodingContainerProtocolP15decodeIfPresent_6forKeySiSgSim_0I0QztKFTq", crate::entry_addr!(obuntu_kdc_opt_int));
        set_proto_slot(wt, p, "_$ss30KeyedDecodingContainerProtocolP15decodeIfPresent_6forKeys4Int8VSgAFm_0I0QztKFTq", crate::entry_addr!(obuntu_kdc_opt_int8));
        set_proto_slot(wt, p, "_$ss30KeyedDecodingContainerProtocolP15decodeIfPresent_6forKeys5Int16VSgAFm_0I0QztKFTq", crate::entry_addr!(obuntu_kdc_opt_int16));
        set_proto_slot(wt, p, "_$ss30KeyedDecodingContainerProtocolP15decodeIfPresent_6forKeys5Int32VSgAFm_0I0QztKFTq", crate::entry_addr!(obuntu_kdc_opt_int32));
        set_proto_slot(wt, p, "_$ss30KeyedDecodingContainerProtocolP15decodeIfPresent_6forKeys5Int64VSgAFm_0I0QztKFTq", crate::entry_addr!(obuntu_kdc_opt_int64));
        set_proto_slot(wt, p, "_$ss30KeyedDecodingContainerProtocolP15decodeIfPresent_6forKeySuSgSum_0I0QztKFTq", crate::entry_addr!(obuntu_kdc_opt_uint));
        set_proto_slot(wt, p, "_$ss30KeyedDecodingContainerProtocolP15decodeIfPresent_6forKeys5UInt8VSgAFm_0I0QztKFTq", crate::entry_addr!(obuntu_kdc_opt_uint8));
        set_proto_slot(wt, p, "_$ss30KeyedDecodingContainerProtocolP15decodeIfPresent_6forKeys6UInt16VSgAFm_0I0QztKFTq", crate::entry_addr!(obuntu_kdc_opt_uint16));
        set_proto_slot(wt, p, "_$ss30KeyedDecodingContainerProtocolP15decodeIfPresent_6forKeys6UInt32VSgAFm_0I0QztKFTq", crate::entry_addr!(obuntu_kdc_opt_uint32));
        set_proto_slot(wt, p, "_$ss30KeyedDecodingContainerProtocolP15decodeIfPresent_6forKeys6UInt64VSgAFm_0I0QztKFTq", crate::entry_addr!(obuntu_kdc_opt_uint64));
        set_proto_slot(wt, p, "_$ss30KeyedDecodingContainerProtocolP15decodeIfPresent_6forKeyqd__Sgqd__m_0I0QztKSeRd__lFTq", crate::entry_addr!(obuntu_kdc_opt_generic));
        set_proto_slot(wt, p, "_$ss30KeyedDecodingContainerProtocolP06nestedC07keyedBy6forKeys0abC0Vyqd__Gqd__m_0G0Qzts9CodingKeyRd__lFTq", crate::entry_addr!(obuntu_kdc_nested_keyed));
        set_proto_slot(wt, p, "_$ss30KeyedDecodingContainerProtocolP013nestedUnkeyedC06forKeys0gbC0_p0G0Qz_tKFTq", crate::entry_addr!(obuntu_kdc_nested_unkeyed));
        set_proto_slot(wt, p, "_$ss30KeyedDecodingContainerProtocolP12superDecoders0F0_pyKFTq", crate::entry_addr!(obuntu_kdc_super_decoder_default));
        set_proto_slot(wt, p, "_$ss30KeyedDecodingContainerProtocolP12superDecoder6forKeys0F0_p0G0Qz_tKFTq", crate::entry_addr!(obuntu_kdc_super_decoder_for_key));
        wt
    })
}

fn kdc_protocol_cd() -> u64 {
    rd64(kdc_protocol_wt())
}

// ---------------------------------------------------------------- CodingKey Extraction

fn coding_key_string(key_ptr: u64, key_md: u64, mut key_wt: u64) -> String {
    if key_ptr < 0x1000 || key_md < 0x10000 {
        return String::new();
    }
    if key_wt == 0 || !protocols::is_witness_table_for(key_wt, stdlib::proto_coding_key()) {
        key_wt = conformance::swift_conformsToProtocol2(key_md, stdlib::proto_coding_key());
    }
    if key_wt != 0 {
        let f = protocols::proto_slot_fn(
            key_wt,
            stdlib::proto_coding_key(),
            "_$ss9CodingKeyP11stringValueSSvgTq",
        );
        if f != 0 {
            let mut c = abi::SwiftCall { func: f, self_: key_ptr, ..Default::default() };
            c.gpr[0] = key_md;
            c.gpr[1] = key_wt;
            abi::invoke(&mut c);
            let s = stdlib::string_to_rust(c.ret[0], c.ret[1]);
            stdlib::string_release(c.ret[0], c.ret[1]);
            return s;
        }
    }
    // Fallback for plain CodingKey enums without explicit witness table registration
    if metadata::kind(key_md) == metadata::K_ENUM {
        let td = generic::descriptor_of(key_md);
        if td >= 0x10000 {
            let tag = metadata::vwt_get_enum_tag(key_md, key_ptr) as usize;
            let recs = desc::field_records(desc::fields(td));
            if let Some(r) = recs.get(tag) {
                return r.name.clone();
            }
        }
    }
    if key_md == stdlib::md_string() {
        return stdlib::string_to_rust(rd64(key_ptr), rd64(key_ptr + 8));
    }
    String::new()
}

fn make_coding_key_from_string(s: &str, key_md: u64, mut key_wt: u64, out_key: u64) -> bool {
    if key_md < 0x10000 || out_key == 0 {
        return false;
    }
    if key_wt == 0 || !protocols::is_witness_table_for(key_wt, stdlib::proto_coding_key()) {
        key_wt = conformance::swift_conformsToProtocol2(key_md, stdlib::proto_coding_key());
    }
    if key_wt != 0 {
        let f = protocols::proto_slot_fn(
            key_wt,
            stdlib::proto_coding_key(),
            "_$ss9CodingKeyP11stringValuexSgSS_tcfCTq",
        );
        if f != 0 {
            let opt_sz = metadata::size_of(key_md) + 16;
            let mut opt_buf = vec![0u64; (opt_sz + 7) / 8];
            let (w0, w1) = stdlib::rust_to_string(s);
            let mut c = abi::SwiftCall {
                func: f,
                self_: key_md,
                indirect: opt_buf.as_mut_ptr() as u64,
                ..Default::default()
            };
            c.gpr[0] = w0;
            c.gpr[1] = w1;
            c.gpr[2] = key_md;
            c.gpr[3] = key_wt;
            abi::invoke(&mut c);
            if metadata::vwt_get_tag_sp(key_md, opt_buf.as_ptr() as u64, 1) == 0 {
                metadata::vwt_init_with_take(key_md, out_key, opt_buf.as_mut_ptr() as u64);
                return true;
            }
            return false;
        }
    }
    false
}

fn lookup_keyed_val<'a>(val: &'a CodableVal, cfg: &DecoderConfig, key_str: &str) -> Option<&'a CodableVal> {
    let CodableVal::Obj(pairs) = val else {
        return None;
    };
    if let Some((_, v)) = pairs.iter().find(|(k, _)| k == key_str) {
        return Some(v);
    }
    if matches!(cfg.key_strategy, KeyStrategy::ConvertFromSnakeCase) {
        if let Some((_, v)) = pairs.iter().find(|(k, _)| convert_from_snake_case(k) == key_str) {
            return Some(v);
        }
    }
    None
}

// ---------------------------------------------------------------- Primitive Converters

fn val_as_bool(v: &CodableVal) -> Result<bool, i64> {
    match v {
        CodableVal::Bool(b) => Ok(*b),
        _ => Err(4864),
    }
}

fn val_as_str(v: &CodableVal) -> Result<&str, i64> {
    match v {
        CodableVal::Str(s) => Ok(s.as_str()),
        _ => Err(4864),
    }
}

fn val_as_f64(v: &CodableVal) -> Result<f64, i64> {
    match v {
        CodableVal::Float(f) => Ok(*f),
        CodableVal::Int(i) => Ok(*i as f64),
        CodableVal::UInt(u) => Ok(*u as f64),
        CodableVal::Date(d) => Ok(*d),
        _ => Err(4864),
    }
}

fn val_as_i128(v: &CodableVal) -> Result<i128, i64> {
    match v {
        CodableVal::Int(i) => Ok(*i as i128),
        CodableVal::UInt(u) => Ok(*u as i128),
        CodableVal::Float(f) if f.is_finite() && f.fract() == 0.0 && *f >= (i64::MIN as f64) && *f <= (u64::MAX as f64) => {
            Ok(*f as i128)
        }
        _ => Err(4864),
    }
}

fn val_as_int_sized<T: TryFrom<i128>>(v: &CodableVal) -> Result<T, i64> {
    let n = val_as_i128(v)?;
    T::try_from(n).map_err(|_| 4864)
}

fn val_as_date(v: &CodableVal, cfg: &DecoderConfig, path: &[String]) -> Result<f64, u64> {
    match &cfg.date_strategy {
        DateStrategy::DeferredToDate => match v {
            CodableVal::Date(t) => Ok(*t),
            CodableVal::Float(f) => Ok(*f),
            CodableVal::Int(i) => Ok(*i as f64),
            CodableVal::UInt(u) => Ok(*u as f64),
            _ => Err(make_cocoa_error(4864)),
        },
        DateStrategy::SecondsSince1970 => match v {
            CodableVal::Date(t) => Ok(*t),
            CodableVal::Float(f) => Ok(*f - APPLE_REF_EPOCH),
            CodableVal::Int(i) => Ok(*i as f64 - APPLE_REF_EPOCH),
            CodableVal::UInt(u) => Ok(*u as f64 - APPLE_REF_EPOCH),
            _ => Err(make_cocoa_error(4864)),
        },
        DateStrategy::MillisecondsSince1970 => match v {
            CodableVal::Date(t) => Ok(*t),
            CodableVal::Float(f) => Ok(*f / 1000.0 - APPLE_REF_EPOCH),
            CodableVal::Int(i) => Ok(*i as f64 / 1000.0 - APPLE_REF_EPOCH),
            CodableVal::UInt(u) => Ok(*u as f64 / 1000.0 - APPLE_REF_EPOCH),
            _ => Err(make_cocoa_error(4864)),
        },
        DateStrategy::Iso8601 => match v {
            CodableVal::Date(t) => Ok(*t),
            CodableVal::Str(s) => parse_iso8601_date(s).ok_or_else(|| make_cocoa_error(4864)),
            _ => Err(make_cocoa_error(4864)),
        },
        DateStrategy::Formatted(df) => match v {
            CodableVal::Date(t) => Ok(*t),
            CodableVal::Str(s) => {
                if *df >= 0x10000 {
                    let ns_s = bridge::str_new(s, false) as u64;
                    let ns_d = unsafe { objc::msg_send(*df, "dateFromString:", &[ns_s]) };
                    interop::objc_release(ns_s);
                    if ns_d != 0 {
                        let sel = objc::selector("timeIntervalSinceReferenceDate");
                        let msg: unsafe extern "C" fn(u64, u64) -> f64 =
                            unsafe { std::mem::transmute(objc::resolve("_objc_msgSend").unwrap() as usize) };
                        let t = unsafe { msg(ns_d, sel) };
                        return Ok(t);
                    }
                }
                parse_iso8601_date(s).ok_or_else(|| make_cocoa_error(4864))
            }
            _ => Err(make_cocoa_error(4864)),
        },
        DateStrategy::Custom(fn_ptr, ctx) => {
            if *fn_ptr != 0 {
                let dec_box = alloc_box(BoxInner::Decoder {
                    val: Arc::new(v.clone()),
                    cfg: Arc::new(cfg.clone()),
                    path: path.to_vec(),
                });
                let mut ex = [dec_box, 0, 0, obuntu_decoder_struct_md(), obuntu_decoder_wt()];
                let mut c = abi::SwiftCall { func: *fn_ptr, self_: *ctx, ..Default::default() };
                c.gpr[0] = ex.as_mut_ptr() as u64;
                abi::invoke(&mut c);
                heap::swift_release(dec_box);
                if c.error != 0 {
                    return Err(c.error);
                }
                return Ok(f64::from_bits(c.fret[0]));
            }
            Err(make_cocoa_error(4864))
        }
    }
}

fn val_as_data(v: &CodableVal, cfg: &DecoderConfig, path: &[String]) -> Result<Vec<u8>, u64> {
    if let CodableVal::Bytes(b) = v {
        return Ok(b.clone());
    }
    match &cfg.data_strategy {
        DataStrategy::Base64 => match v {
            CodableVal::Str(s) => decode_base64(s).ok_or_else(|| make_cocoa_error(4864)),
            CodableVal::Arr(items) => {
                let mut out = Vec::with_capacity(items.len());
                for it in items {
                    let b: u8 = val_as_int_sized(it).map_err(make_cocoa_error)?;
                    out.push(b);
                }
                Ok(out)
            }
            _ => Err(make_cocoa_error(4864)),
        },
        DataStrategy::DeferredToData => match v {
            CodableVal::Arr(items) => {
                let mut out = Vec::with_capacity(items.len());
                for it in items {
                    let b: u8 = val_as_int_sized(it).map_err(make_cocoa_error)?;
                    out.push(b);
                }
                Ok(out)
            }
            CodableVal::Str(s) => decode_base64(s).ok_or_else(|| make_cocoa_error(4864)),
            _ => Err(make_cocoa_error(4864)),
        },
        DataStrategy::Custom(fn_ptr, ctx) => {
            if *fn_ptr != 0 {
                let dec_box = alloc_box(BoxInner::Decoder {
                    val: Arc::new(v.clone()),
                    cfg: Arc::new(cfg.clone()),
                    path: path.to_vec(),
                });
                let mut ex = [dec_box, 0, 0, obuntu_decoder_struct_md(), obuntu_decoder_wt()];
                let mut c = abi::SwiftCall { func: *fn_ptr, self_: *ctx, ..Default::default() };
                c.gpr[0] = ex.as_mut_ptr() as u64;
                abi::invoke(&mut c);
                heap::swift_release(dec_box);
                if c.error != 0 {
                    return Err(c.error);
                }
                return Ok(overlays::data_words_to_vec(c.ret[0], c.ret[1]));
            }
            Err(make_cocoa_error(4864))
        }
    }
}

// ---------------------------------------------------------------- Core Recursive Value Decoder

/// Decode `val` into uninitialized `out` buffer of Swift type `ty_md` (using `dec_wt` if provided).
/// Returns `Ok(())` on success, or `Err(swift_error_ptr)` on failure.
pub fn decode_any_value(
    val: &CodableVal,
    ty_md: u64,
    dec_wt: u64,
    cfg: &Arc<DecoderConfig>,
    path: &[String],
    out: u64,
) -> Result<(), u64> {
    if ty_md < 0x10000 || out == 0 {
        return Err(make_cocoa_error(4864));
    }

    // 1. Optional<Wrapped>
    if metadata::kind(ty_md) == metadata::K_OPTIONAL {
        let wrapped = rd64(generic::generic_args_ptr(ty_md));
        if wrapped == 0 {
            return Err(make_cocoa_error(4864));
        }
        if val.is_null() {
            let sz = metadata::size_of(ty_md);
            unsafe { std::ptr::write_bytes(out as *mut u8, 0, sz) };
            metadata::vwt_store_tag_sp(wrapped, out, 1, 1);
            return Ok(());
        }
        let w_wt = conformance::swift_conformsToProtocol2(wrapped, stdlib::proto_decodable());
        decode_any_value(val, wrapped, w_wt, cfg, path, out)?;
        metadata::vwt_store_tag_sp(wrapped, out, 0, 1);
        return Ok(());
    }

    // 2. Foundation strategy types: Date, Data, URL, UUID
    if ty_md == overlays::md_date() {
        let t = val_as_date(val, cfg, path)?;
        wr64(out, t.to_bits());
        return Ok(());
    }
    if ty_md == overlays::md_data() {
        let bytes = val_as_data(val, cfg, path)?;
        let (w0, w1) = overlays::data_from_bytes(&bytes);
        wr64(out, w0);
        wr64(out + 8, w1);
        return Ok(());
    }
    if ty_md == overlays::md_uuid() {
        let s = val_as_str(val).map_err(make_cocoa_error)?;
        let b = parse_uuid_bytes(s).ok_or_else(|| make_cocoa_error(4864))?;
        wr64(out, u64::from_le_bytes(b[0..8].try_into().unwrap()));
        wr64(out + 8, u64::from_le_bytes(b[8..16].try_into().unwrap()));
        return Ok(());
    }
    if ty_md == overlays::md_url() {
        let cls = objc::class_by_name("NSURL");
        let nsurl = match val {
            CodableVal::Str(s) => {
                let ns_s = bridge::str_new(s, false) as u64;
                let u = unsafe { objc::msg_send(cls, "URLWithString:", &[ns_s]) };
                interop::objc_release(ns_s);
                u
            }
            CodableVal::Obj(pairs) => {
                let rel = pairs
                    .iter()
                    .find(|(k, _)| k == "relative")
                    .and_then(|(_, v)| match v {
                        CodableVal::Str(s) => Some(s.as_str()),
                        _ => None,
                    })
                    .ok_or_else(|| make_cocoa_error(4864))?;
                let base_url = pairs
                    .iter()
                    .find(|(k, _)| k == "base")
                    .and_then(|(_, v)| match v {
                        CodableVal::Str(s) => {
                            let ns_b = bridge::str_new(s, false) as u64;
                            let bu = unsafe { objc::msg_send(cls, "URLWithString:", &[ns_b]) };
                            interop::objc_release(ns_b);
                            Some(bu)
                        }
                        _ => None,
                    })
                    .unwrap_or(0);
                let ns_r = bridge::str_new(rel, false) as u64;
                let u = if base_url != 0 {
                    unsafe { objc::msg_send(cls, "URLWithString:relativeToURL:", &[ns_r, base_url]) }
                } else {
                    unsafe { objc::msg_send(cls, "URLWithString:", &[ns_r]) }
                };
                interop::objc_release(ns_r);
                u
            }
            _ => return Err(make_cocoa_error(4864)),
        };
        if nsurl == 0 {
            return Err(make_cocoa_error(4864));
        }
        wr64(out, interop::objc_retain(nsurl));
        return Ok(());
    }

    // 3. Stdlib primitives
    if ty_md == stdlib::md_string() {
        let s = val_as_str(val).map_err(make_cocoa_error)?;
        let (w0, w1) = stdlib::rust_to_string(s);
        wr64(out, w0);
        wr64(out + 8, w1);
        return Ok(());
    }
    if ty_md == stdlib::md_bool() {
        let b = val_as_bool(val).map_err(make_cocoa_error)?;
        wr8(out, u8::from(b));
        return Ok(());
    }
    if let Some((bits, signed)) = protocols::integer(ty_md) {
        let n = val_as_i128(val).map_err(make_cocoa_error)?;
        if protocols::store_int(out, n, bits / 8, signed) {
            return Err(make_cocoa_error(4864));
        }
        return Ok(());
    }
    if ty_md == stdlib::md_double() || ty_md == stdlib::md_cgfloat() {
        let v = val_as_f64(val).map_err(make_cocoa_error)?;
        wr64(out, v.to_bits());
        return Ok(());
    }
    if ty_md == stdlib::md_float() {
        let v = val_as_f64(val).map_err(make_cocoa_error)? as f32;
        wr32(out, v.to_bits());
        return Ok(());
    }

    // 4. Stdlib generic collections (Array, ContiguousArray, Set, Dictionary)
    let td = generic::descriptor_of(ty_md);
    if td == stdlib::desc_array() || td == stdlib::desc_contiguous_array() {
        let CodableVal::Arr(items) = val else {
            return Err(make_cocoa_error(4864));
        };
        if items.is_empty() {
            wr64(out, stdlib::empty_array_storage());
            return Ok(());
        }
        let elem = rd64(generic::generic_args_ptr(ty_md));
        let elem_wt = conformance::swift_conformsToProtocol2(elem, stdlib::proto_decodable());
        let stride = metadata::stride_of(elem) as u64;
        let (storage, base) = stdlib::alloc_array_storage(elem, items.len(), items.len());
        for (i, item) in items.iter().enumerate() {
            let mut sub_path = path.to_vec();
            sub_path.push(format!("Index {i}"));
            if let Err(e) = decode_any_value(item, elem, elem_wt, cfg, &sub_path, base + (i as u64) * stride) {
                for j in 0..i {
                    metadata::vwt_destroy(elem, base + (j as u64) * stride);
                }
                wr64(storage + 16, 0);
                heap::swift_release(storage);
                return Err(e);
            }
        }
        wr64(out, storage);
        return Ok(());
    }
    if td == stdlib::desc_set() {
        let CodableVal::Arr(items) = val else {
            return Err(make_cocoa_error(4864));
        };
        if items.is_empty() {
            wr64(out, stdlib::empty_dict_singleton());
            return Ok(());
        }
        let ga = generic::generic_args_ptr(ty_md);
        let elem = rd64(ga);
        let elem_hash_wt = rd64(ga + 8);
        let elem_dec_wt = conformance::swift_conformsToProtocol2(elem, stdlib::proto_decodable());
        let storage = stdlib::alloc_dict_storage_ex(elem, 0, items.len(), true);
        let e_size = metadata::size_of(elem).max(8);
        let mut e_buf = vec![0u64; (e_size + 7) / 8];
        for (i, item) in items.iter().enumerate() {
            let mut sub_path = path.to_vec();
            sub_path.push(format!("Index {i}"));
            if let Err(e) = decode_any_value(item, elem, elem_dec_wt, cfg, &sub_path, e_buf.as_mut_ptr() as u64) {
                heap::swift_release(storage);
                return Err(e);
            }
            stdlib::dict_insert_take(storage, elem, 0, elem_hash_wt, e_buf.as_mut_ptr() as u64, 0, true);
        }
        wr64(out, storage);
        return Ok(());
    }
    if td == stdlib::desc_dictionary() {
        let ga = generic::generic_args_ptr(ty_md);
        let k_ty = rd64(ga);
        let v_ty = rd64(ga + 8);
        let k_hash_wt = rd64(ga + 16);
        let k_dec_wt = conformance::swift_conformsToProtocol2(k_ty, stdlib::proto_decodable());
        let v_dec_wt = conformance::swift_conformsToProtocol2(v_ty, stdlib::proto_decodable());
        match val {
            CodableVal::Obj(pairs) => {
                if pairs.is_empty() {
                    wr64(out, stdlib::empty_dict_singleton());
                    return Ok(());
                }
                let storage = stdlib::alloc_dict_storage(k_ty, v_ty, pairs.len());
                let k_size = metadata::size_of(k_ty).max(8);
                let v_size = metadata::size_of(v_ty).max(8);
                let mut k_buf = vec![0u64; (k_size + 7) / 8];
                let mut v_buf = vec![0u64; (v_size + 7) / 8];
                for (k, v) in pairs {
                    let key_val = if protocols::integer(k_ty).is_some() {
                        if let Ok(n) = k.parse::<i64>() {
                            CodableVal::Int(n)
                        } else if let Ok(n) = k.parse::<u64>() {
                            CodableVal::UInt(n)
                        } else {
                            heap::swift_release(storage);
                            return Err(make_cocoa_error(4864));
                        }
                    } else {
                        CodableVal::Str(k.clone())
                    };
                    let mut sub_path = path.to_vec();
                    sub_path.push(k.clone());
                    if let Err(e) = decode_any_value(&key_val, k_ty, k_dec_wt, cfg, &sub_path, k_buf.as_mut_ptr() as u64) {
                        heap::swift_release(storage);
                        return Err(e);
                    }
                    if let Err(e) = decode_any_value(v, v_ty, v_dec_wt, cfg, &sub_path, v_buf.as_mut_ptr() as u64) {
                        metadata::vwt_destroy(k_ty, k_buf.as_mut_ptr() as u64);
                        heap::swift_release(storage);
                        return Err(e);
                    }
                    stdlib::dict_insert_take(
                        storage,
                        k_ty,
                        v_ty,
                        k_hash_wt,
                        k_buf.as_mut_ptr() as u64,
                        v_buf.as_mut_ptr() as u64,
                        false,
                    );
                }
                wr64(out, storage);
                return Ok(());
            }
            CodableVal::Arr(items) if items.len() % 2 == 0 => {
                if items.is_empty() {
                    wr64(out, stdlib::empty_dict_singleton());
                    return Ok(());
                }
                let storage = stdlib::alloc_dict_storage(k_ty, v_ty, items.len() / 2);
                let k_size = metadata::size_of(k_ty).max(8);
                let v_size = metadata::size_of(v_ty).max(8);
                let mut k_buf = vec![0u64; (k_size + 7) / 8];
                let mut v_buf = vec![0u64; (v_size + 7) / 8];
                for pair in items.chunks_exact(2) {
                    if let Err(e) = decode_any_value(&pair[0], k_ty, k_dec_wt, cfg, path, k_buf.as_mut_ptr() as u64) {
                        heap::swift_release(storage);
                        return Err(e);
                    }
                    if let Err(e) = decode_any_value(&pair[1], v_ty, v_dec_wt, cfg, path, v_buf.as_mut_ptr() as u64) {
                        metadata::vwt_destroy(k_ty, k_buf.as_mut_ptr() as u64);
                        heap::swift_release(storage);
                        return Err(e);
                    }
                    stdlib::dict_insert_take(
                        storage,
                        k_ty,
                        v_ty,
                        k_hash_wt,
                        k_buf.as_mut_ptr() as u64,
                        v_buf.as_mut_ptr() as u64,
                        false,
                    );
                }
                wr64(out, storage);
                return Ok(());
            }
            _ => return Err(make_cocoa_error(4864)),
        }
    }

    // 5. Compiled Swift `Decodable.init(from:)` witness!
    let wt = if protocols::is_witness_table_for(dec_wt, stdlib::proto_decodable()) {
        dec_wt
    } else {
        conformance::swift_conformsToProtocol2(ty_md, stdlib::proto_decodable())
    };
    if wt != 0 {
        let init_fn = rd64(wt + 8); // Decodable slot 0: `init(from: any Decoder) throws`
        if init_fn != 0 && init_fn != protocols::plain_decode_addr() {
            let dec_box = alloc_box(BoxInner::Decoder {
                val: Arc::new(val.clone()),
                cfg: cfg.clone(),
                path: path.to_vec(),
            });
            let mut ex = [dec_box, 0, 0, obuntu_decoder_struct_md(), obuntu_decoder_wt()];
            let mut c = abi::SwiftCall {
                func: init_fn,
                self_: ty_md,
                indirect: out,
                ..Default::default()
            };
            c.gpr[0] = ex.as_mut_ptr() as u64;
            c.gpr[1] = ty_md;
            c.gpr[2] = wt;
            abi::invoke(&mut c);
            // Initializer arguments are passed owned: `init(from:)` consumes the decoder
            // existential (and releases the box), so there is nothing left to release here.
            if c.error != 0 {
                return Err(c.error);
            }
            return Ok(());
        }
    }

    // 6. Reflection fallback for simple structs/enums when no witness table exists
    decode_via_reflection(val, ty_md, cfg, path, out)
}

fn decode_via_reflection(
    val: &CodableVal,
    ty_md: u64,
    cfg: &Arc<DecoderConfig>,
    path: &[String],
    out: u64,
) -> Result<(), u64> {
    let td = generic::descriptor_of(ty_md);
    match metadata::kind(ty_md) {
        metadata::K_STRUCT if td >= 0x10000 => {
            if !matches!(val, CodableVal::Obj(_)) {
                return Err(make_cocoa_error(4864));
            }
            let fd = desc::fields(td);
            let recs = desc::field_records(fd);
            let fov = desc::struct_field_offset_vector_offset(td) as u64;
            if recs.is_empty() || fov == 0 {
                return Err(make_cocoa_error(4864));
            }
            let ga = generic::generic_args_ptr(ty_md);
            let mut initialized: Vec<(u64, u64)> = Vec::with_capacity(recs.len());
            for (i, r) in recs.iter().enumerate() {
                let off = rd32(ty_md + fov * 8 + (i as u64) * 4) as u64;
                let fty = if r.mangled_type != 0 {
                    super::demangle::resolve_mangled_type(
                        r.mangled_type,
                        super::demangle::mangled_name_len(r.mangled_type),
                        td,
                        ga,
                    )
                } else {
                    0
                };
                if fty == 0 {
                    for (t, p) in initialized {
                        metadata::vwt_destroy(t, p);
                    }
                    return Err(make_cocoa_error(4864));
                }
                let field_ptr = out + off;
                if let Some(fval) = lookup_keyed_val(val, cfg, &r.name) {
                    let mut sub_path = path.to_vec();
                    sub_path.push(r.name.clone());
                    let fwt = conformance::swift_conformsToProtocol2(fty, stdlib::proto_decodable());
                    if let Err(e) = decode_any_value(fval, fty, fwt, cfg, &sub_path, field_ptr) {
                        for (t, p) in initialized {
                            metadata::vwt_destroy(t, p);
                        }
                        return Err(e);
                    }
                    initialized.push((fty, field_ptr));
                } else if metadata::kind(fty) == metadata::K_OPTIONAL {
                    let wrapped = rd64(generic::generic_args_ptr(fty));
                    let sz = metadata::size_of(fty);
                    unsafe { std::ptr::write_bytes(field_ptr as *mut u8, 0, sz) };
                    if wrapped != 0 {
                        metadata::vwt_store_tag_sp(wrapped, field_ptr, 1, 1);
                    }
                    initialized.push((fty, field_ptr));
                } else {
                    for (t, p) in initialized {
                        metadata::vwt_destroy(t, p);
                    }
                    return Err(make_cocoa_error(4865));
                }
            }
            Ok(())
        }
        metadata::K_ENUM if td >= 0x10000 => {
            if desc::enum_num_payload_cases(td) == 0 {
                let recs = desc::field_records(desc::fields(td));
                let tag = match val {
                    CodableVal::Str(name) => recs
                        .iter()
                        .position(|r| r.name == *name)
                        .ok_or_else(|| make_cocoa_error(4864))?,
                    CodableVal::Int(i) if *i >= 0 && (*i as usize) < recs.len() => *i as usize,
                    CodableVal::UInt(u) if (*u as usize) < recs.len() => *u as usize,
                    _ => return Err(make_cocoa_error(4864)),
                };
                metadata::vwt_inject_enum(ty_md, out, tag as u32);
                return Ok(());
            }
            Err(make_cocoa_error(4864))
        }
        _ => Err(make_cocoa_error(4864)),
    }
}

// ---------------------------------------------------------------- JSONDecoder & JSONEncoder State

struct JsonCoderState {
    user_info: u64,
    formatting: u64,
    allows_json5: bool,
    key_strategy: KeyStrategy,
    date_strategy: DateStrategy,
    data_strategy: DataStrategy,
    key_enc_snake: bool,
    date_enc_mode: u32, // 0=deferred, 1=sec1970, 2=ms1970, 3=iso8601
}

impl Default for JsonCoderState {
    fn default() -> Self {
        Self {
            user_info: stdlib::empty_dict_singleton(),
            formatting: 0,
            allows_json5: false,
            key_strategy: KeyStrategy::UseDefaultKeys,
            date_strategy: DateStrategy::DeferredToDate,
            data_strategy: DataStrategy::Base64,
            key_enc_snake: false,
            date_enc_mode: 0,
        }
    }
}

fn json_coders() -> &'static Mutex<HashMap<u64, JsonCoderState>> {
    static M: OnceLock<Mutex<HashMap<u64, JsonCoderState>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn init_json_coder(obj: u64) {
    if obj != 0 {
        json_coders().lock().unwrap().insert(obj, JsonCoderState::default());
    }
}

extern "C" fn body_json_coder_init_cfc(f: &mut Frame) {
    let obj = f.self_;
    init_json_coder(obj);
    f.ret1(obj);
}
crate::swift_entry!(obuntu_cod_json_init_cfc, body_json_coder_init_cfc);

extern "C" fn body_json_encoder_alloc_init(f: &mut Frame) {
    let md = if f.self_ >= 0x10000 { f.self_ } else { overlays::md_json_encoder() };
    let obj = heap::swift_allocObject(md, 64, 7);
    init_json_coder(obj);
    f.ret1(obj);
}
crate::swift_entry!(obuntu_cod_json_enc_alloc_init, body_json_encoder_alloc_init);

extern "C" fn body_json_decoder_alloc_init(f: &mut Frame) {
    let md = if f.self_ >= 0x10000 { f.self_ } else { overlays::md_json_decoder() };
    let obj = heap::swift_allocObject(md, 64, 7);
    init_json_coder(obj);
    f.ret1(obj);
}
crate::swift_entry!(obuntu_cod_json_dec_alloc_init, body_json_decoder_alloc_init);

extern "C" fn body_json_set_fmt(f: &mut Frame) {
    let mut g = json_coders().lock().unwrap();
    g.entry(f.self_).or_default().formatting = f.arg(0);
}
crate::swift_entry!(obuntu_cod_json_set_fmt, body_json_set_fmt);

extern "C" fn body_json_set_json5(f: &mut Frame) {
    let mut g = json_coders().lock().unwrap();
    g.entry(f.self_).or_default().allows_json5 = (f.arg(0) & 1) != 0;
}
crate::swift_entry!(obuntu_cod_json_set_json5, body_json_set_json5);

extern "C" fn body_json_set_key_dec_strat(f: &mut Frame) {
    let ptr = f.arg(0);
    let tag = if ptr >= 0x10000 { rd32(ptr + 28) } else { ptr as u32 };
    let strat = match tag {
        1 => KeyStrategy::ConvertFromSnakeCase,
        2 if ptr >= 0x10000 => KeyStrategy::Custom(rd64(ptr), rd64(ptr + 8)),
        _ => KeyStrategy::UseDefaultKeys,
    };
    let mut g = json_coders().lock().unwrap();
    g.entry(f.self_).or_default().key_strategy = strat;
}
crate::swift_entry!(obuntu_cod_json_set_kds, body_json_set_key_dec_strat);

extern "C" fn body_json_set_date_dec_strat(f: &mut Frame) {
    let ptr = f.arg(0);
    let tag = if ptr >= 0x10000 { rd32(ptr + 28) } else { ptr as u32 };
    let strat = match tag {
        1 => DateStrategy::SecondsSince1970,
        2 => DateStrategy::MillisecondsSince1970,
        3 => DateStrategy::Iso8601,
        4 if ptr >= 0x10000 => DateStrategy::Formatted(rd64(ptr)),
        5 if ptr >= 0x10000 => DateStrategy::Custom(rd64(ptr), rd64(ptr + 8)),
        _ => DateStrategy::DeferredToDate,
    };
    let mut g = json_coders().lock().unwrap();
    g.entry(f.self_).or_default().date_strategy = strat;
}
crate::swift_entry!(obuntu_cod_json_set_dds, body_json_set_date_dec_strat);

extern "C" fn body_json_set_data_dec_strat(f: &mut Frame) {
    let ptr = f.arg(0);
    let tag = if ptr >= 0x10000 { rd32(ptr + 28) } else { ptr as u32 };
    let strat = match tag {
        0 => DataStrategy::DeferredToData,
        2 if ptr >= 0x10000 => DataStrategy::Custom(rd64(ptr), rd64(ptr + 8)),
        _ => DataStrategy::Base64,
    };
    let mut g = json_coders().lock().unwrap();
    g.entry(f.self_).or_default().data_strategy = strat;
}
crate::swift_entry!(obuntu_cod_json_set_datads, body_json_set_data_dec_strat);

extern "C" fn body_json_set_key_enc_strat(f: &mut Frame) {
    let ptr = f.arg(0);
    let tag = if ptr >= 0x10000 { rd32(ptr + 28) } else { ptr as u32 };
    let mut g = json_coders().lock().unwrap();
    g.entry(f.self_).or_default().key_enc_snake = tag == 1;
}
crate::swift_entry!(obuntu_cod_json_set_kes, body_json_set_key_enc_strat);

extern "C" fn body_json_set_date_enc_strat(f: &mut Frame) {
    let ptr = f.arg(0);
    let tag = if ptr >= 0x10000 { rd32(ptr + 28) } else { ptr as u32 };
    let mut g = json_coders().lock().unwrap();
    g.entry(f.self_).or_default().date_enc_mode = tag;
}
crate::swift_entry!(obuntu_cod_json_set_des, body_json_set_date_enc_strat);

extern "C" fn body_json_userinfo_get(f: &mut Frame) {
    let d = json_coders()
        .lock()
        .unwrap()
        .get(&f.self_)
        .map(|s| s.user_info)
        .unwrap_or_else(stdlib::empty_dict_singleton);
    f.ret1(d);
}
crate::swift_entry!(obuntu_cod_json_userinfo_get, body_json_userinfo_get);

extern "C" fn body_json_userinfo_set(f: &mut Frame) {
    let mut g = json_coders().lock().unwrap();
    g.entry(f.self_).or_default().user_info = f.arg(0);
}
crate::swift_entry!(obuntu_cod_json_userinfo_set, body_json_userinfo_set);

extern "C" fn body_json_userinfo_modify_resume(f: &mut Frame) {
    let coro_buf = f.arg(0);
    if coro_buf != 0 {
        let obj = rd64(coro_buf);
        let slot = rd64(coro_buf + 8);
        if slot != 0 {
            let mut g = json_coders().lock().unwrap();
            g.entry(obj).or_default().user_info = rd64(slot);
        }
    }
}
crate::swift_entry!(obuntu_cod_json_userinfo_resume, body_json_userinfo_modify_resume);

extern "C" fn body_json_userinfo_modify(f: &mut Frame) {
    let coro_buf = f.arg(0);
    let d = json_coders()
        .lock()
        .unwrap()
        .get(&f.self_)
        .map(|s| s.user_info)
        .unwrap_or_else(stdlib::empty_dict_singleton);
    let slot = abi::alloc_permanent(8, 8);
    wr64(slot, d);
    if coro_buf != 0 {
        wr64(coro_buf, f.self_);
        wr64(coro_buf + 8, slot);
    }
    f.ret2(crate::entry_addr!(obuntu_cod_json_userinfo_resume), slot);
}
crate::swift_entry!(obuntu_cod_json_userinfo_modify, body_json_userinfo_modify);

extern "C" fn body_json_decode(f: &mut Frame) {
    let out = f.indirect;
    let ty_md = if f.arg(3) >= 0x10000 { f.arg(3) } else { f.arg(0) };
    let dec_wt = f.arg(4);
    let bytes = overlays::data_words_to_vec(f.arg(1), f.arg(2));

    let (allows_json5, cfg) = {
        let g = json_coders().lock().unwrap();
        if let Some(st) = g.get(&f.self_) {
            (
                st.allows_json5,
                Arc::new(DecoderConfig {
                    key_strategy: st.key_strategy.clone(),
                    date_strategy: st.date_strategy.clone(),
                    data_strategy: st.data_strategy.clone(),
                    user_info: st.user_info,
                }),
            )
        } else {
            (false, Arc::new(DecoderConfig::default()))
        }
    };

    let val = match parse_json(&bytes, allows_json5) {
        Ok(v) => v,
        Err(_) => {
            f.error = make_cocoa_error(4864);
            return;
        }
    };

    if let Err(err) = decode_any_value(&val, ty_md, dec_wt, &cfg, &[], out) {
        f.error = if err != 0 { err } else { make_cocoa_error(4864) };
    }
}
crate::swift_entry!(obuntu_cod_json_decode, body_json_decode);

// ---------------------------------------------------------------- Decoder Protocol Witnesses

extern "C" fn body_dec_coding_path(f: &mut Frame) {
    f.ret1(stdlib::empty_array_storage());
}
crate::swift_entry!(obuntu_dec_coding_path, body_dec_coding_path);

extern "C" fn body_dec_user_info(f: &mut Frame) {
    let d = match box_inner(f.self_) {
        Some(BoxInner::Decoder { cfg, .. }) => cfg.user_info,
        _ => stdlib::empty_dict_singleton(),
    };
    f.ret1(d);
}
crate::swift_entry!(obuntu_dec_user_info, body_dec_user_info);

extern "C" fn body_dec_keyed_container(f: &mut Frame) {
    // Decoder.container<Key: CodingKey>(keyedBy: Key.Type) throws -> KeyedDecodingContainer<Key>
    // indirect = &out_kdc, arg(0) = Key.Type, arg(1) = Key md, arg(2) = Key: CodingKey wt
    let key_md = if f.arg(1) >= 0x10000 { f.arg(1) } else { f.arg(0) };
    let key_wt = f.arg(2);
    let Some(BoxInner::Decoder { val, cfg, path }) = box_inner(f.self_) else {
        f.error = make_cocoa_error(4864);
        return;
    };
    if !matches!(val.as_ref(), CodableVal::Obj(_)) {
        f.error = make_cocoa_error(4864);
        return;
    }
    let kdc_box = alloc_box(BoxInner::Keyed {
        val: val.clone(),
        cfg: cfg.clone(),
        path: path.clone(),
        key_md,
        key_wt,
    });
    if f.indirect >= 0x1000 {
        wr64(f.indirect, kdc_box);
    }
    f.ret1(kdc_box);
}
crate::swift_entry!(obuntu_dec_keyed_container, body_dec_keyed_container);

extern "C" fn body_dec_unkeyed_container(f: &mut Frame) {
    let Some(BoxInner::Decoder { val, cfg, path }) = box_inner(f.self_) else {
        f.error = make_cocoa_error(4864);
        return;
    };
    if !matches!(val.as_ref(), CodableVal::Arr(_)) {
        f.error = make_cocoa_error(4864);
        return;
    }
    let udc_box = alloc_box(BoxInner::Unkeyed {
        val: val.clone(),
        cfg: cfg.clone(),
        path: path.clone(),
        index: AtomicUsize::new(0),
    });
    if f.indirect >= 0x1000 {
        wr64(f.indirect, udc_box);
        wr64(f.indirect + 8, 0);
        wr64(f.indirect + 16, 0);
        wr64(f.indirect + 24, obuntu_unkeyed_struct_md());
        wr64(f.indirect + 32, obuntu_unkeyed_wt());
    }
}
crate::swift_entry!(obuntu_dec_unkeyed_container, body_dec_unkeyed_container);

extern "C" fn body_dec_single_value_container(f: &mut Frame) {
    let Some(BoxInner::Decoder { val, cfg, path }) = box_inner(f.self_) else {
        f.error = make_cocoa_error(4864);
        return;
    };
    let svc_box = alloc_box(BoxInner::SingleValue {
        val: val.clone(),
        cfg: cfg.clone(),
        path: path.clone(),
    });
    if f.indirect >= 0x1000 {
        wr64(f.indirect, svc_box);
        wr64(f.indirect + 8, 0);
        wr64(f.indirect + 16, 0);
        wr64(f.indirect + 24, obuntu_svc_struct_md());
        wr64(f.indirect + 32, obuntu_svc_wt());
    }
}
crate::swift_entry!(obuntu_dec_single_value_container, body_dec_single_value_container);

// ---------------------------------------------------------------- SingleValueDecodingContainer Witnesses

extern "C" fn body_svc_decode_nil(f: &mut Frame) {
    let is_nil = match box_inner(f.self_) {
        Some(BoxInner::SingleValue { val, .. }) => val.is_null(),
        _ => true,
    };
    f.ret1(u64::from(is_nil));
}
crate::swift_entry!(obuntu_svc_decode_nil, body_svc_decode_nil);

extern "C" fn body_svc_decode_bool(f: &mut Frame) {
    let Some(BoxInner::SingleValue { val, .. }) = box_inner(f.self_) else {
        f.error = make_cocoa_error(4864);
        return;
    };
    match val_as_bool(val) {
        Ok(b) => f.ret1(u64::from(b)),
        Err(c) => f.error = make_cocoa_error(c),
    }
}
crate::swift_entry!(obuntu_svc_decode_bool, body_svc_decode_bool);

extern "C" fn body_svc_decode_string(f: &mut Frame) {
    let Some(BoxInner::SingleValue { val, .. }) = box_inner(f.self_) else {
        f.error = make_cocoa_error(4864);
        return;
    };
    match val_as_str(val) {
        Ok(s) => {
            let (w0, w1) = stdlib::rust_to_string(s);
            f.ret2(w0, w1);
        }
        Err(c) => f.error = make_cocoa_error(c),
    }
}
crate::swift_entry!(obuntu_svc_decode_string, body_svc_decode_string);

extern "C" fn body_svc_decode_double(f: &mut Frame) {
    let Some(BoxInner::SingleValue { val, .. }) = box_inner(f.self_) else {
        f.error = make_cocoa_error(4864);
        return;
    };
    match val_as_f64(val) {
        Ok(v) => f.fret[0] = v.to_bits(),
        Err(c) => f.error = make_cocoa_error(c),
    }
}
crate::swift_entry!(obuntu_svc_decode_double, body_svc_decode_double);

extern "C" fn body_svc_decode_float(f: &mut Frame) {
    let Some(BoxInner::SingleValue { val, .. }) = box_inner(f.self_) else {
        f.error = make_cocoa_error(4864);
        return;
    };
    match val_as_f64(val) {
        Ok(v) => f.fret[0] = (v as f32).to_bits() as u64,
        Err(c) => f.error = make_cocoa_error(c),
    }
}
crate::swift_entry!(obuntu_svc_decode_float, body_svc_decode_float);

macro_rules! svc_int_entry {
    ($sym:ident, $body:ident, $ty:ty) => {
        extern "C" fn $body(f: &mut Frame) {
            let Some(BoxInner::SingleValue { val, .. }) = box_inner(f.self_) else {
                f.error = make_cocoa_error(4864);
                return;
            };
            match val_as_int_sized::<$ty>(val) {
                Ok(v) => f.ret1(v as u64),
                Err(c) => f.error = make_cocoa_error(c),
            }
        }
        crate::swift_entry!($sym, $body);
    };
}
svc_int_entry!(obuntu_svc_decode_int, body_svc_decode_int, i64);
svc_int_entry!(obuntu_svc_decode_int8, body_svc_decode_int8, i8);
svc_int_entry!(obuntu_svc_decode_int16, body_svc_decode_int16, i16);
svc_int_entry!(obuntu_svc_decode_int32, body_svc_decode_int32, i32);
svc_int_entry!(obuntu_svc_decode_int64, body_svc_decode_int64, i64);
svc_int_entry!(obuntu_svc_decode_uint, body_svc_decode_uint, u64);
svc_int_entry!(obuntu_svc_decode_uint8, body_svc_decode_uint8, u8);
svc_int_entry!(obuntu_svc_decode_uint16, body_svc_decode_uint16, u16);
svc_int_entry!(obuntu_svc_decode_uint32, body_svc_decode_uint32, u32);
svc_int_entry!(obuntu_svc_decode_uint64, body_svc_decode_uint64, u64);

extern "C" fn body_svc_decode_generic(f: &mut Frame) {
    // arg(0) = T.Type, arg(1) = T md, arg(2) = T: Decodable wt, indirect = &out
    let ty_md = if f.arg(1) >= 0x10000 { f.arg(1) } else { f.arg(0) };
    let dec_wt = f.arg(2);
    let Some(BoxInner::SingleValue { val, cfg, path }) = box_inner(f.self_) else {
        f.error = make_cocoa_error(4864);
        return;
    };
    if let Err(e) = decode_any_value(val, ty_md, dec_wt, cfg, path, f.indirect) {
        f.error = if e != 0 { e } else { make_cocoa_error(4864) };
    }
}
crate::swift_entry!(obuntu_svc_decode_generic, body_svc_decode_generic);

// ---------------------------------------------------------------- KeyedDecodingContainer<K>

extern "C" fn body_kdc_init(f: &mut Frame) {
    // KeyedDecodingContainer.init<C: KeyedDecodingContainerProtocol>(_ container: C)
    // arg(0) = &container, arg(1) = K md, arg(2) = C md, arg(3) = C: KDCP wt
    let src = f.arg(0);
    let key_md = f.arg(1);
    let c_md = f.arg(2);
    let c_wt = f.arg(3);
    // If wrapping our own box-backed container, reuse it directly
    if let Some(existing_box) = unwrap_box_ptr(src) {
        heap::swift_retain(existing_box);
        if f.indirect >= 0x1000 {
            wr64(f.indirect, existing_box);
        }
        f.ret1(existing_box);
        return;
    }
    let c_ptr = if c_md >= 0x10000 && src >= 0x1000 {
        let sz = metadata::size_of(c_md);
        let align = metadata::align_mask_of(c_md).max(15);
        let buf = heap::swift_slowAlloc(sz.max(16), align);
        unsafe { std::ptr::write_bytes(buf as *mut u8, 0, sz.max(16)) };
        if sz > 0 {
            metadata::vwt_init_with_take(c_md, buf, src);
        }
        buf
    } else {
        0
    };
    let obj = alloc_box(BoxInner::KeyedCustom { c_ptr, c_md, c_wt, key_md });
    if f.indirect >= 0x1000 {
        wr64(f.indirect, obj);
    }
    f.ret1(obj);
}
crate::swift_entry!(obuntu_kdc_init, body_kdc_init);

fn kdc_custom_call_scalar(c_ptr: u64, c_md: u64, c_wt: u64, req_sym: &str, key_ptr: u64) -> (u64, u64, u64, u64) {
    let func = protocols::proto_slot_fn(c_wt, stdlib::proto_keyed_decoding_container_protocol(), req_sym);
    if func == 0 {
        return (0, 0, 0, make_cocoa_error(4864));
    }
    let mut c = abi::SwiftCall { func, self_: c_ptr, ..Default::default() };
    c.gpr[0] = key_ptr;
    c.gpr[1] = c_md;
    c.gpr[2] = c_wt;
    abi::invoke(&mut c);
    (c.ret[0], c.ret[1], c.fret[0], c.error)
}

extern "C" fn body_kdc_all_keys(f: &mut Frame) {
    match box_inner(f.self_) {
        Some(BoxInner::Keyed { val, cfg, key_md, key_wt, .. }) => {
            let CodableVal::Obj(pairs) = val.as_ref() else {
                f.ret1(stdlib::empty_array_storage());
                return;
            };
            if pairs.is_empty() || *key_md < 0x10000 {
                f.ret1(stdlib::empty_array_storage());
                return;
            }
            let stride = metadata::stride_of(*key_md) as u64;
            let (storage, base) = stdlib::alloc_array_storage(*key_md, pairs.len(), 0);
            let mut count = 0usize;
            for (k, _) in pairs {
                let effective = if matches!(cfg.key_strategy, KeyStrategy::ConvertFromSnakeCase) {
                    convert_from_snake_case(k)
                } else {
                    k.clone()
                };
                if make_coding_key_from_string(&effective, *key_md, *key_wt, base + (count as u64) * stride) {
                    count += 1;
                }
            }
            wr64(storage + 16, count as u64);
            f.ret1(storage);
        }
        Some(BoxInner::KeyedCustom { c_ptr, c_md, c_wt, .. }) => {
            let func = protocols::proto_slot_fn(
                *c_wt,
                stdlib::proto_keyed_decoding_container_protocol(),
                "_$ss30KeyedDecodingContainerProtocolP7allKeysSay3KeyQzGvgTq",
            );
            if func != 0 {
                let mut c = abi::SwiftCall { func, self_: *c_ptr, ..Default::default() };
                c.gpr[0] = *c_md;
                c.gpr[1] = *c_wt;
                abi::invoke(&mut c);
                f.ret1(c.ret[0]);
            } else {
                f.ret1(stdlib::empty_array_storage());
            }
        }
        _ => f.ret1(stdlib::empty_array_storage()),
    }
}
crate::swift_entry!(obuntu_kdc_all_keys, body_kdc_all_keys);

extern "C" fn body_kdc_contains(f: &mut Frame) {
    let key_ptr = f.arg(0);
    match box_inner(f.self_) {
        Some(BoxInner::Keyed { val, cfg, key_md, key_wt, .. }) => {
            let k = coding_key_string(key_ptr, *key_md, *key_wt);
            let has = lookup_keyed_val(val, cfg, &k).is_some();
            f.ret1(u64::from(has));
        }
        Some(BoxInner::KeyedCustom { c_ptr, c_md, c_wt, .. }) => {
            let (r, _, _, _) = kdc_custom_call_scalar(
                *c_ptr,
                *c_md,
                *c_wt,
                "_$ss30KeyedDecodingContainerProtocolP8containsySb3KeyQzFTq",
                key_ptr,
            );
            f.ret1(r & 1);
        }
        _ => f.ret1(0),
    }
}
crate::swift_entry!(obuntu_kdc_contains, body_kdc_contains);

extern "C" fn body_kdc_decode_nil(f: &mut Frame) {
    let key_ptr = f.arg(0);
    match box_inner(f.self_) {
        Some(BoxInner::Keyed { val, cfg, key_md, key_wt, .. }) => {
            let k = coding_key_string(key_ptr, *key_md, *key_wt);
            match lookup_keyed_val(val, cfg, &k) {
                Some(v) => f.ret1(u64::from(v.is_null())),
                None => f.ret1(1), // Swift JSONDecoder: missing key returns true for decodeNil(forKey:)
            }
        }
        Some(BoxInner::KeyedCustom { c_ptr, c_md, c_wt, .. }) => {
            let (r, _, _, e) = kdc_custom_call_scalar(
                *c_ptr,
                *c_md,
                *c_wt,
                "_$ss30KeyedDecodingContainerProtocolP9decodeNil6forKeySb0H0Qz_tKFTq",
                key_ptr,
            );
            f.ret1(r & 1);
            f.error = e;
        }
        _ => f.ret1(1),
    }
}
crate::swift_entry!(obuntu_kdc_decode_nil, body_kdc_decode_nil);

extern "C" fn body_kdc_decode_string(f: &mut Frame) {
    let key_ptr = f.arg(0);
    match box_inner(f.self_) {
        Some(BoxInner::Keyed { val, cfg, key_md, key_wt, .. }) => {
            let k = coding_key_string(key_ptr, *key_md, *key_wt);
            let Some(v) = lookup_keyed_val(val, cfg, &k) else {
                f.error = make_cocoa_error(4865);
                return;
            };
            match val_as_str(v) {
                Ok(s) => {
                    let (w0, w1) = stdlib::rust_to_string(s);
                    f.ret2(w0, w1);
                }
                Err(c) => f.error = make_cocoa_error(c),
            }
        }
        Some(BoxInner::KeyedCustom { c_ptr, c_md, c_wt, .. }) => {
            let (r0, r1, _, e) = kdc_custom_call_scalar(
                *c_ptr, *c_md, *c_wt,
                "_$ss30KeyedDecodingContainerProtocolP6decode_6forKeyS2Sm_0G0QztKFTq",
                key_ptr,
            );
            f.ret2(r0, r1);
            f.error = e;
        }
        _ => f.error = make_cocoa_error(4865),
    }
}
crate::swift_entry!(obuntu_kdc_decode_string, body_kdc_decode_string);

extern "C" fn body_kdc_decode_bool(f: &mut Frame) {
    let key_ptr = f.arg(0);
    match box_inner(f.self_) {
        Some(BoxInner::Keyed { val, cfg, key_md, key_wt, .. }) => {
            let k = coding_key_string(key_ptr, *key_md, *key_wt);
            let Some(v) = lookup_keyed_val(val, cfg, &k) else {
                f.error = make_cocoa_error(4865);
                return;
            };
            match val_as_bool(v) {
                Ok(b) => f.ret1(u64::from(b)),
                Err(c) => f.error = make_cocoa_error(c),
            }
        }
        Some(BoxInner::KeyedCustom { c_ptr, c_md, c_wt, .. }) => {
            let (r0, _, _, e) = kdc_custom_call_scalar(
                *c_ptr, *c_md, *c_wt,
                "_$ss30KeyedDecodingContainerProtocolP6decode_6forKeyS2bm_0G0QztKFTq",
                key_ptr,
            );
            f.ret1(r0 & 1);
            f.error = e;
        }
        _ => f.error = make_cocoa_error(4865),
    }
}
crate::swift_entry!(obuntu_kdc_decode_bool, body_kdc_decode_bool);

extern "C" fn body_kdc_decode_double(f: &mut Frame) {
    let key_ptr = f.arg(0);
    match box_inner(f.self_) {
        Some(BoxInner::Keyed { val, cfg, key_md, key_wt, .. }) => {
            let k = coding_key_string(key_ptr, *key_md, *key_wt);
            let Some(v) = lookup_keyed_val(val, cfg, &k) else {
                f.error = make_cocoa_error(4865);
                return;
            };
            match val_as_f64(v) {
                Ok(d) => f.fret[0] = d.to_bits(),
                Err(c) => f.error = make_cocoa_error(c),
            }
        }
        Some(BoxInner::KeyedCustom { c_ptr, c_md, c_wt, .. }) => {
            let (_, _, f0, e) = kdc_custom_call_scalar(
                *c_ptr, *c_md, *c_wt,
                "_$ss30KeyedDecodingContainerProtocolP6decode_6forKeyS2dm_0G0QztKFTq",
                key_ptr,
            );
            f.fret[0] = f0;
            f.error = e;
        }
        _ => f.error = make_cocoa_error(4865),
    }
}
crate::swift_entry!(obuntu_kdc_decode_double, body_kdc_decode_double);

extern "C" fn body_kdc_decode_float(f: &mut Frame) {
    let key_ptr = f.arg(0);
    match box_inner(f.self_) {
        Some(BoxInner::Keyed { val, cfg, key_md, key_wt, .. }) => {
            let k = coding_key_string(key_ptr, *key_md, *key_wt);
            let Some(v) = lookup_keyed_val(val, cfg, &k) else {
                f.error = make_cocoa_error(4865);
                return;
            };
            match val_as_f64(v) {
                Ok(d) => f.fret[0] = (d as f32).to_bits() as u64,
                Err(c) => f.error = make_cocoa_error(c),
            }
        }
        Some(BoxInner::KeyedCustom { c_ptr, c_md, c_wt, .. }) => {
            let (_, _, f0, e) = kdc_custom_call_scalar(
                *c_ptr, *c_md, *c_wt,
                "_$ss30KeyedDecodingContainerProtocolP6decode_6forKeyS2fm_0G0QztKFTq",
                key_ptr,
            );
            f.fret[0] = f0;
            f.error = e;
        }
        _ => f.error = make_cocoa_error(4865),
    }
}
crate::swift_entry!(obuntu_kdc_decode_float, body_kdc_decode_float);

macro_rules! kdc_int_entry {
    ($sym:ident, $body:ident, $ty:ty, $req:literal) => {
        extern "C" fn $body(f: &mut Frame) {
            let key_ptr = f.arg(0);
            match box_inner(f.self_) {
                Some(BoxInner::Keyed { val, cfg, key_md, key_wt, .. }) => {
                    let k = coding_key_string(key_ptr, *key_md, *key_wt);
                    let Some(v) = lookup_keyed_val(val, cfg, &k) else {
                        f.error = make_cocoa_error(4865);
                        return;
                    };
                    match val_as_int_sized::<$ty>(v) {
                        Ok(n) => f.ret1(n as u64),
                        Err(c) => f.error = make_cocoa_error(c),
                    }
                }
                Some(BoxInner::KeyedCustom { c_ptr, c_md, c_wt, .. }) => {
                    let (r0, _, _, e) = kdc_custom_call_scalar(*c_ptr, *c_md, *c_wt, $req, key_ptr);
                    f.ret1(r0);
                    f.error = e;
                }
                _ => f.error = make_cocoa_error(4865),
            }
        }
        crate::swift_entry!($sym, $body);
    };
}
kdc_int_entry!(obuntu_kdc_decode_int, body_kdc_decode_int, i64, "_$ss30KeyedDecodingContainerProtocolP6decode_6forKeyS2im_0G0QztKFTq");
kdc_int_entry!(obuntu_kdc_decode_int8, body_kdc_decode_int8, i8, "_$ss30KeyedDecodingContainerProtocolP6decode_6forKeys4Int8VAFm_0G0QztKFTq");
kdc_int_entry!(obuntu_kdc_decode_int16, body_kdc_decode_int16, i16, "_$ss30KeyedDecodingContainerProtocolP6decode_6forKeys5Int16VAFm_0G0QztKFTq");
kdc_int_entry!(obuntu_kdc_decode_int32, body_kdc_decode_int32, i32, "_$ss30KeyedDecodingContainerProtocolP6decode_6forKeys5Int32VAFm_0G0QztKFTq");
kdc_int_entry!(obuntu_kdc_decode_int64, body_kdc_decode_int64, i64, "_$ss30KeyedDecodingContainerProtocolP6decode_6forKeys5Int64VAFm_0G0QztKFTq");
kdc_int_entry!(obuntu_kdc_decode_uint, body_kdc_decode_uint, u64, "_$ss30KeyedDecodingContainerProtocolP6decode_6forKeyS2um_0G0QztKFTq");
kdc_int_entry!(obuntu_kdc_decode_uint8, body_kdc_decode_uint8, u8, "_$ss30KeyedDecodingContainerProtocolP6decode_6forKeys5UInt8VAFm_0G0QztKFTq");
kdc_int_entry!(obuntu_kdc_decode_uint16, body_kdc_decode_uint16, u16, "_$ss30KeyedDecodingContainerProtocolP6decode_6forKeys6UInt16VAFm_0G0QztKFTq");
kdc_int_entry!(obuntu_kdc_decode_uint32, body_kdc_decode_uint32, u32, "_$ss30KeyedDecodingContainerProtocolP6decode_6forKeys6UInt32VAFm_0G0QztKFTq");
kdc_int_entry!(obuntu_kdc_decode_uint64, body_kdc_decode_uint64, u64, "_$ss30KeyedDecodingContainerProtocolP6decode_6forKeys6UInt64VAFm_0G0QztKFTq");

extern "C" fn body_kdc_decode_generic(f: &mut Frame) {
    // Concrete KDC<K>.decode<T>: indirect = &out_T, arg(0) = T.Type, arg(1) = key_ptr, arg(2) = K md, arg(3) = T md, arg(4) = T: Decodable wt
    // Protocol witness KDCP.decode<T>: indirect = &out_T, arg(0) = T.Type, arg(1) = key_ptr, arg(2) = T md, arg(3) = T: Decodable wt, arg(4) = Self md, arg(5) = Self wt
    let key_ptr = f.arg(1);
    let (ty_md, dec_wt) = if protocols::is_witness_table_for(f.arg(4), stdlib::proto_decodable()) {
        (if f.arg(3) >= 0x10000 { f.arg(3) } else { f.arg(0) }, f.arg(4))
    } else if protocols::is_witness_table_for(f.arg(3), stdlib::proto_decodable()) {
        (if f.arg(2) >= 0x10000 { f.arg(2) } else { f.arg(0) }, f.arg(3))
    } else {
        (f.arg(0), 0)
    };
    match box_inner(f.self_) {
        Some(BoxInner::Keyed { val, cfg, path, key_md, key_wt }) => {
            let k = coding_key_string(key_ptr, *key_md, *key_wt);
            let Some(v) = lookup_keyed_val(val, cfg, &k) else {
                // If T is Optional<W>, decode(Optional<W>.self, forKey:) returns nil instead of throwing!
                if metadata::kind(ty_md) == metadata::K_OPTIONAL {
                    let wrapped = rd64(generic::generic_args_ptr(ty_md));
                    let sz = metadata::size_of(ty_md);
                    if f.indirect != 0 {
                        unsafe { std::ptr::write_bytes(f.indirect as *mut u8, 0, sz) };
                        if wrapped != 0 {
                            metadata::vwt_store_tag_sp(wrapped, f.indirect, 1, 1);
                        }
                    }
                    return;
                }
                f.error = make_cocoa_error(4865);
                return;
            };
            let mut sub_path = path.clone();
            sub_path.push(k);
            if let Err(e) = decode_any_value(v, ty_md, dec_wt, cfg, &sub_path, f.indirect) {
                f.error = if e != 0 { e } else { make_cocoa_error(4864) };
            }
        }
        Some(BoxInner::KeyedCustom { c_ptr, c_md, c_wt, .. }) => {
            let func = protocols::proto_slot_fn(
                *c_wt,
                stdlib::proto_keyed_decoding_container_protocol(),
                "_$ss30KeyedDecodingContainerProtocolP6decode_6forKeyqd__qd__m_0G0QztKSeRd__lFTq",
            );
            if func != 0 {
                let mut c = abi::SwiftCall { func, self_: *c_ptr, indirect: f.indirect, ..Default::default() };
                c.gpr[0] = ty_md;
                c.gpr[1] = key_ptr;
                c.gpr[2] = ty_md;
                c.gpr[3] = dec_wt;
                c.gpr[4] = *c_md;
                c.gpr[5] = *c_wt;
                abi::invoke(&mut c);
                f.error = c.error;
            } else {
                f.error = make_cocoa_error(4864);
            }
        }
        _ => f.error = make_cocoa_error(4865),
    }
}
crate::swift_entry!(obuntu_kdc_decode_generic, body_kdc_decode_generic);

// ---- KeyedDecodingContainer<K>.decodeIfPresent ----

extern "C" fn body_kdc_opt_string(f: &mut Frame) {
    let key_ptr = f.arg(0);
    match box_inner(f.self_) {
        Some(BoxInner::Keyed { val, cfg, key_md, key_wt, .. }) => {
            let k = coding_key_string(key_ptr, *key_md, *key_wt);
            let Some(v) = lookup_keyed_val(val, cfg, &k) else {
                f.ret2(0, 0);
                return;
            };
            if v.is_null() {
                f.ret2(0, 0);
                return;
            }
            match val_as_str(v) {
                Ok(s) => {
                    let (w0, w1) = stdlib::rust_to_string(s);
                    f.ret2(w0, w1);
                }
                Err(c) => f.error = make_cocoa_error(c),
            }
        }
        Some(BoxInner::KeyedCustom { c_ptr, c_md, c_wt, .. }) => {
            let (r0, r1, _, e) = kdc_custom_call_scalar(
                *c_ptr, *c_md, *c_wt,
                "_$ss30KeyedDecodingContainerProtocolP15decodeIfPresent_6forKeySSSgSSm_0I0QztKFTq",
                key_ptr,
            );
            f.ret2(r0, r1);
            f.error = e;
        }
        _ => f.ret2(0, 0),
    }
}
crate::swift_entry!(obuntu_kdc_opt_string, body_kdc_opt_string);

extern "C" fn body_kdc_opt_bool(f: &mut Frame) {
    let key_ptr = f.arg(0);
    match box_inner(f.self_) {
        Some(BoxInner::Keyed { val, cfg, key_md, key_wt, .. }) => {
            let k = coding_key_string(key_ptr, *key_md, *key_wt);
            let Some(v) = lookup_keyed_val(val, cfg, &k) else {
                f.ret1(2); // Optional<Bool>.none = 2
                return;
            };
            if v.is_null() {
                f.ret1(2);
                return;
            }
            match val_as_bool(v) {
                Ok(b) => f.ret1(u64::from(b)),
                Err(c) => f.error = make_cocoa_error(c),
            }
        }
        Some(BoxInner::KeyedCustom { c_ptr, c_md, c_wt, .. }) => {
            let (r0, _, _, e) = kdc_custom_call_scalar(
                *c_ptr, *c_md, *c_wt,
                "_$ss30KeyedDecodingContainerProtocolP15decodeIfPresent_6forKeySbSgSbm_0I0QztKFTq",
                key_ptr,
            );
            f.ret1(r0 & 0xff);
            f.error = e;
        }
        _ => f.ret1(2),
    }
}
crate::swift_entry!(obuntu_kdc_opt_bool, body_kdc_opt_bool);

extern "C" fn body_kdc_opt_double(f: &mut Frame) {
    let key_ptr = f.arg(0);
    match box_inner(f.self_) {
        Some(BoxInner::Keyed { val, cfg, key_md, key_wt, .. }) => {
            let k = coding_key_string(key_ptr, *key_md, *key_wt);
            let Some(v) = lookup_keyed_val(val, cfg, &k) else {
                f.ret2(0, 1);
                return;
            };
            if v.is_null() {
                f.ret2(0, 1);
                return;
            }
            match val_as_f64(v) {
                Ok(d) => f.ret2(d.to_bits(), 0),
                Err(c) => f.error = make_cocoa_error(c),
            }
        }
        Some(BoxInner::KeyedCustom { c_ptr, c_md, c_wt, .. }) => {
            let (r0, r1, _, e) = kdc_custom_call_scalar(
                *c_ptr, *c_md, *c_wt,
                "_$ss30KeyedDecodingContainerProtocolP15decodeIfPresent_6forKeySdSgSdm_0I0QztKFTq",
                key_ptr,
            );
            f.ret2(r0, r1);
            f.error = e;
        }
        _ => f.ret2(0, 1),
    }
}
crate::swift_entry!(obuntu_kdc_opt_double, body_kdc_opt_double);

extern "C" fn body_kdc_opt_float(f: &mut Frame) {
    let key_ptr = f.arg(0);
    match box_inner(f.self_) {
        Some(BoxInner::Keyed { val, cfg, key_md, key_wt, .. }) => {
            let k = coding_key_string(key_ptr, *key_md, *key_wt);
            let Some(v) = lookup_keyed_val(val, cfg, &k) else {
                f.ret2(0, 1);
                return;
            };
            if v.is_null() {
                f.ret2(0, 1);
                return;
            }
            match val_as_f64(v) {
                Ok(d) => f.ret2((d as f32).to_bits() as u64, 0),
                Err(c) => f.error = make_cocoa_error(c),
            }
        }
        Some(BoxInner::KeyedCustom { c_ptr, c_md, c_wt, .. }) => {
            let (r0, r1, _, e) = kdc_custom_call_scalar(
                *c_ptr, *c_md, *c_wt,
                "_$ss30KeyedDecodingContainerProtocolP15decodeIfPresent_6forKeySfSgSfm_0I0QztKFTq",
                key_ptr,
            );
            f.ret2(r0, r1);
            f.error = e;
        }
        _ => f.ret2(0, 1),
    }
}
crate::swift_entry!(obuntu_kdc_opt_float, body_kdc_opt_float);

macro_rules! kdc_opt_int_entry {
    ($sym:ident, $body:ident, $ty:ty, $req:literal) => {
        extern "C" fn $body(f: &mut Frame) {
            let key_ptr = f.arg(0);
            match box_inner(f.self_) {
                Some(BoxInner::Keyed { val, cfg, key_md, key_wt, .. }) => {
                    let k = coding_key_string(key_ptr, *key_md, *key_wt);
                    let Some(v) = lookup_keyed_val(val, cfg, &k) else {
                        f.ret2(0, 1);
                        return;
                    };
                    if v.is_null() {
                        f.ret2(0, 1);
                        return;
                    }
                    match val_as_int_sized::<$ty>(v) {
                        Ok(n) => f.ret2(n as u64, 0),
                        Err(c) => f.error = make_cocoa_error(c),
                    }
                }
                Some(BoxInner::KeyedCustom { c_ptr, c_md, c_wt, .. }) => {
                    let (r0, r1, _, e) = kdc_custom_call_scalar(*c_ptr, *c_md, *c_wt, $req, key_ptr);
                    f.ret2(r0, r1);
                    f.error = e;
                }
                _ => f.ret2(0, 1),
            }
        }
        crate::swift_entry!($sym, $body);
    };
}
kdc_opt_int_entry!(obuntu_kdc_opt_int, body_kdc_opt_int, i64, "_$ss30KeyedDecodingContainerProtocolP15decodeIfPresent_6forKeySiSgSim_0I0QztKFTq");
kdc_opt_int_entry!(obuntu_kdc_opt_int8, body_kdc_opt_int8, i8, "_$ss30KeyedDecodingContainerProtocolP15decodeIfPresent_6forKeys4Int8VSgAFm_0I0QztKFTq");
kdc_opt_int_entry!(obuntu_kdc_opt_int16, body_kdc_opt_int16, i16, "_$ss30KeyedDecodingContainerProtocolP15decodeIfPresent_6forKeys5Int16VSgAFm_0I0QztKFTq");
kdc_opt_int_entry!(obuntu_kdc_opt_int32, body_kdc_opt_int32, i32, "_$ss30KeyedDecodingContainerProtocolP15decodeIfPresent_6forKeys5Int32VSgAFm_0I0QztKFTq");
kdc_opt_int_entry!(obuntu_kdc_opt_int64, body_kdc_opt_int64, i64, "_$ss30KeyedDecodingContainerProtocolP15decodeIfPresent_6forKeys5Int64VSgAFm_0I0QztKFTq");
kdc_opt_int_entry!(obuntu_kdc_opt_uint, body_kdc_opt_uint, u64, "_$ss30KeyedDecodingContainerProtocolP15decodeIfPresent_6forKeySuSgSum_0I0QztKFTq");
kdc_opt_int_entry!(obuntu_kdc_opt_uint8, body_kdc_opt_uint8, u8, "_$ss30KeyedDecodingContainerProtocolP15decodeIfPresent_6forKeys5UInt8VSgAFm_0I0QztKFTq");
kdc_opt_int_entry!(obuntu_kdc_opt_uint16, body_kdc_opt_uint16, u16, "_$ss30KeyedDecodingContainerProtocolP15decodeIfPresent_6forKeys6UInt16VSgAFm_0I0QztKFTq");
kdc_opt_int_entry!(obuntu_kdc_opt_uint32, body_kdc_opt_uint32, u32, "_$ss30KeyedDecodingContainerProtocolP15decodeIfPresent_6forKeys6UInt32VSgAFm_0I0QztKFTq");
kdc_opt_int_entry!(obuntu_kdc_opt_uint64, body_kdc_opt_uint64, u64, "_$ss30KeyedDecodingContainerProtocolP15decodeIfPresent_6forKeys6UInt64VSgAFm_0I0QztKFTq");

extern "C" fn body_kdc_opt_generic(f: &mut Frame) {
    let key_ptr = f.arg(1);
    let (ty_md, dec_wt) = if protocols::is_witness_table_for(f.arg(4), stdlib::proto_decodable()) {
        (if f.arg(3) >= 0x10000 { f.arg(3) } else { f.arg(0) }, f.arg(4))
    } else if protocols::is_witness_table_for(f.arg(3), stdlib::proto_decodable()) {
        (if f.arg(2) >= 0x10000 { f.arg(2) } else { f.arg(0) }, f.arg(3))
    } else {
        (f.arg(0), 0)
    };
    let store_none = |out: u64, md: u64| {
        if out >= 0x1000 && md >= 0x10000 {
            let sz = metadata::size_of(md);
            unsafe { std::ptr::write_bytes(out as *mut u8, 0, sz) };
            metadata::vwt_store_tag_sp(md, out, 1, 1);
        }
    };
    match box_inner(f.self_) {
        Some(BoxInner::Keyed { val, cfg, path, key_md, key_wt }) => {
            let k = coding_key_string(key_ptr, *key_md, *key_wt);
            let Some(v) = lookup_keyed_val(val, cfg, &k) else {
                store_none(f.indirect, ty_md);
                return;
            };
            if v.is_null() {
                store_none(f.indirect, ty_md);
                return;
            }
            let mut sub_path = path.clone();
            sub_path.push(k);
            match decode_any_value(v, ty_md, dec_wt, cfg, &sub_path, f.indirect) {
                Ok(()) => {
                    if f.indirect >= 0x1000 && ty_md >= 0x10000 {
                        metadata::vwt_store_tag_sp(ty_md, f.indirect, 0, 1);
                    }
                }
                Err(e) => {
                    f.error = if e != 0 { e } else { make_cocoa_error(4864) };
                }
            }
        }
        Some(BoxInner::KeyedCustom { c_ptr, c_md, c_wt, .. }) => {
            let func = protocols::proto_slot_fn(
                *c_wt,
                stdlib::proto_keyed_decoding_container_protocol(),
                "_$ss30KeyedDecodingContainerProtocolP15decodeIfPresent_6forKeyqd__Sgqd__m_0I0QztKSeRd__lFTq",
            );
            if func != 0 {
                let mut c = abi::SwiftCall { func, self_: *c_ptr, indirect: f.indirect, ..Default::default() };
                c.gpr[0] = ty_md;
                c.gpr[1] = key_ptr;
                c.gpr[2] = ty_md;
                c.gpr[3] = dec_wt;
                c.gpr[4] = *c_md;
                c.gpr[5] = *c_wt;
                abi::invoke(&mut c);
                f.error = c.error;
            } else {
                store_none(f.indirect, ty_md);
            }
        }
        _ => store_none(f.indirect, ty_md),
    }
}
crate::swift_entry!(obuntu_kdc_opt_generic, body_kdc_opt_generic);

extern "C" fn body_kdc_nested_keyed(f: &mut Frame) {
    // arg(0) = NestedKey.Type, arg(1) = key_ptr, arg(2) = K md (or NestedKey md), arg(3) = NestedKey md (or wt), arg(4) = NestedKey: CodingKey wt
    let key_ptr = f.arg(1);
    let (nkey_md, nkey_wt) = if protocols::is_witness_table_for(f.arg(4), stdlib::proto_coding_key()) {
        (if f.arg(3) >= 0x10000 { f.arg(3) } else { f.arg(0) }, f.arg(4))
    } else if protocols::is_witness_table_for(f.arg(3), stdlib::proto_coding_key()) {
        (if f.arg(2) >= 0x10000 { f.arg(2) } else { f.arg(0) }, f.arg(3))
    } else {
        (f.arg(0), conformance::swift_conformsToProtocol2(f.arg(0), stdlib::proto_coding_key()))
    };
    match box_inner(f.self_) {
        Some(BoxInner::Keyed { val, cfg, path, key_md, key_wt }) => {
            let k = coding_key_string(key_ptr, *key_md, *key_wt);
            let Some(v) = lookup_keyed_val(val, cfg, &k) else {
                f.error = make_cocoa_error(4865);
                return;
            };
            if !matches!(v, CodableVal::Obj(_)) {
                f.error = make_cocoa_error(4864);
                return;
            }
            let mut sub_path = path.clone();
            sub_path.push(k);
            let box_obj = alloc_box(BoxInner::Keyed {
                val: Arc::new(v.clone()),
                cfg: cfg.clone(),
                path: sub_path,
                key_md: nkey_md,
                key_wt: nkey_wt,
            });
            if f.indirect >= 0x1000 {
                wr64(f.indirect, box_obj);
            }
            f.ret1(box_obj);
        }
        _ => f.error = make_cocoa_error(4865),
    }
}
crate::swift_entry!(obuntu_kdc_nested_keyed, body_kdc_nested_keyed);

extern "C" fn body_kdc_nested_unkeyed(f: &mut Frame) {
    let key_ptr = f.arg(0);
    match box_inner(f.self_) {
        Some(BoxInner::Keyed { val, cfg, path, key_md, key_wt }) => {
            let k = coding_key_string(key_ptr, *key_md, *key_wt);
            let Some(v) = lookup_keyed_val(val, cfg, &k) else {
                f.error = make_cocoa_error(4865);
                return;
            };
            if !matches!(v, CodableVal::Arr(_)) {
                f.error = make_cocoa_error(4864);
                return;
            }
            let mut sub_path = path.clone();
            sub_path.push(k);
            let box_obj = alloc_box(BoxInner::Unkeyed {
                val: Arc::new(v.clone()),
                cfg: cfg.clone(),
                path: sub_path,
                index: AtomicUsize::new(0),
            });
            if f.indirect >= 0x1000 {
                wr64(f.indirect, box_obj);
                wr64(f.indirect + 8, 0);
                wr64(f.indirect + 16, 0);
                wr64(f.indirect + 24, obuntu_unkeyed_struct_md());
                wr64(f.indirect + 32, obuntu_unkeyed_wt());
            }
        }
        _ => f.error = make_cocoa_error(4865),
    }
}
crate::swift_entry!(obuntu_kdc_nested_unkeyed, body_kdc_nested_unkeyed);

extern "C" fn body_kdc_super_decoder_default(f: &mut Frame) {
    match box_inner(f.self_) {
        Some(BoxInner::Keyed { val, cfg, path, .. }) => {
            let child = lookup_keyed_val(val, cfg, "super")
                .cloned()
                .unwrap_or(CodableVal::Null);
            let mut sub_path = path.clone();
            sub_path.push("super".to_string());
            let dec_box = alloc_box(BoxInner::Decoder {
                val: Arc::new(child),
                cfg: cfg.clone(),
                path: sub_path,
            });
            if f.indirect >= 0x1000 {
                wr64(f.indirect, dec_box);
                wr64(f.indirect + 8, 0);
                wr64(f.indirect + 16, 0);
                wr64(f.indirect + 24, obuntu_decoder_struct_md());
                wr64(f.indirect + 32, obuntu_decoder_wt());
            }
        }
        _ => f.error = make_cocoa_error(4865),
    }
}
crate::swift_entry!(obuntu_kdc_super_decoder_default, body_kdc_super_decoder_default);

extern "C" fn body_kdc_super_decoder_for_key(f: &mut Frame) {
    let key_ptr = f.arg(0);
    match box_inner(f.self_) {
        Some(BoxInner::Keyed { val, cfg, path, key_md, key_wt }) => {
            let k = coding_key_string(key_ptr, *key_md, *key_wt);
            let child = lookup_keyed_val(val, cfg, &k)
                .cloned()
                .unwrap_or(CodableVal::Null);
            let mut sub_path = path.clone();
            sub_path.push(k);
            let dec_box = alloc_box(BoxInner::Decoder {
                val: Arc::new(child),
                cfg: cfg.clone(),
                path: sub_path,
            });
            if f.indirect >= 0x1000 {
                wr64(f.indirect, dec_box);
                wr64(f.indirect + 8, 0);
                wr64(f.indirect + 16, 0);
                wr64(f.indirect + 24, obuntu_decoder_struct_md());
                wr64(f.indirect + 32, obuntu_decoder_wt());
            }
        }
        _ => f.error = make_cocoa_error(4865),
    }
}
crate::swift_entry!(obuntu_kdc_super_decoder_for_key, body_kdc_super_decoder_for_key);

// ---------------------------------------------------------------- UnkeyedDecodingContainer Witnesses

fn udc_peek<'a>(self_arg: u64) -> Option<(&'a [CodableVal], &'a Arc<DecoderConfig>, &'a [String], &'a AtomicUsize)> {
    match box_inner(self_arg)? {
        BoxInner::Unkeyed { val, cfg, path, index } => match val.as_ref() {
            CodableVal::Arr(items) => Some((items.as_slice(), cfg, path.as_slice(), index)),
            _ => None,
        },
        _ => None,
    }
}

extern "C" fn body_udc_count(f: &mut Frame) {
    if let Some((items, _, _, _)) = udc_peek(f.self_) {
        f.ret2(items.len() as u64, 0);
    } else {
        f.ret2(0, 1);
    }
}
crate::swift_entry!(obuntu_udc_count, body_udc_count);

extern "C" fn body_udc_is_at_end(f: &mut Frame) {
    if let Some((items, _, _, idx)) = udc_peek(f.self_) {
        f.ret1(u64::from(idx.load(Ordering::Relaxed) >= items.len()));
    } else {
        f.ret1(1);
    }
}
crate::swift_entry!(obuntu_udc_is_at_end, body_udc_is_at_end);

extern "C" fn body_udc_current_index(f: &mut Frame) {
    if let Some((_, _, _, idx)) = udc_peek(f.self_) {
        f.ret1(idx.load(Ordering::Relaxed) as u64);
    } else {
        f.ret1(0);
    }
}
crate::swift_entry!(obuntu_udc_current_index, body_udc_current_index);

extern "C" fn body_udc_decode_nil(f: &mut Frame) {
    let Some((items, _, _, idx)) = udc_peek(f.self_) else {
        f.error = make_cocoa_error(4865);
        return;
    };
    let i = idx.load(Ordering::Relaxed);
    if i >= items.len() {
        f.error = make_cocoa_error(4865);
        return;
    }
    if items[i].is_null() {
        idx.store(i + 1, Ordering::Relaxed);
        f.ret1(1);
    } else {
        f.ret1(0);
    }
}
crate::swift_entry!(obuntu_udc_decode_nil, body_udc_decode_nil);

extern "C" fn body_udc_decode_bool(f: &mut Frame) {
    let Some((items, _, _, idx)) = udc_peek(f.self_) else {
        f.error = make_cocoa_error(4865);
        return;
    };
    let i = idx.load(Ordering::Relaxed);
    let Some(v) = items.get(i) else {
        f.error = make_cocoa_error(4865);
        return;
    };
    match val_as_bool(v) {
        Ok(b) => {
            idx.store(i + 1, Ordering::Relaxed);
            f.ret1(u64::from(b));
        }
        Err(c) => f.error = make_cocoa_error(c),
    }
}
crate::swift_entry!(obuntu_udc_decode_bool, body_udc_decode_bool);

extern "C" fn body_udc_decode_string(f: &mut Frame) {
    let Some((items, _, _, idx)) = udc_peek(f.self_) else {
        f.error = make_cocoa_error(4865);
        return;
    };
    let i = idx.load(Ordering::Relaxed);
    let Some(v) = items.get(i) else {
        f.error = make_cocoa_error(4865);
        return;
    };
    match val_as_str(v) {
        Ok(s) => {
            idx.store(i + 1, Ordering::Relaxed);
            let (w0, w1) = stdlib::rust_to_string(s);
            f.ret2(w0, w1);
        }
        Err(c) => f.error = make_cocoa_error(c),
    }
}
crate::swift_entry!(obuntu_udc_decode_string, body_udc_decode_string);

extern "C" fn body_udc_decode_double(f: &mut Frame) {
    let Some((items, _, _, idx)) = udc_peek(f.self_) else {
        f.error = make_cocoa_error(4865);
        return;
    };
    let i = idx.load(Ordering::Relaxed);
    let Some(v) = items.get(i) else {
        f.error = make_cocoa_error(4865);
        return;
    };
    match val_as_f64(v) {
        Ok(d) => {
            idx.store(i + 1, Ordering::Relaxed);
            f.fret[0] = d.to_bits();
        }
        Err(c) => f.error = make_cocoa_error(c),
    }
}
crate::swift_entry!(obuntu_udc_decode_double, body_udc_decode_double);

extern "C" fn body_udc_decode_float(f: &mut Frame) {
    let Some((items, _, _, idx)) = udc_peek(f.self_) else {
        f.error = make_cocoa_error(4865);
        return;
    };
    let i = idx.load(Ordering::Relaxed);
    let Some(v) = items.get(i) else {
        f.error = make_cocoa_error(4865);
        return;
    };
    match val_as_f64(v) {
        Ok(d) => {
            idx.store(i + 1, Ordering::Relaxed);
            f.fret[0] = (d as f32).to_bits() as u64;
        }
        Err(c) => f.error = make_cocoa_error(c),
    }
}
crate::swift_entry!(obuntu_udc_decode_float, body_udc_decode_float);

macro_rules! udc_int_entry {
    ($sym:ident, $body:ident, $ty:ty) => {
        extern "C" fn $body(f: &mut Frame) {
            let Some((items, _, _, idx)) = udc_peek(f.self_) else {
                f.error = make_cocoa_error(4865);
                return;
            };
            let i = idx.load(Ordering::Relaxed);
            let Some(v) = items.get(i) else {
                f.error = make_cocoa_error(4865);
                return;
            };
            match val_as_int_sized::<$ty>(v) {
                Ok(n) => {
                    idx.store(i + 1, Ordering::Relaxed);
                    f.ret1(n as u64);
                }
                Err(c) => f.error = make_cocoa_error(c),
            }
        }
        crate::swift_entry!($sym, $body);
    };
}
udc_int_entry!(obuntu_udc_decode_int, body_udc_decode_int, i64);
udc_int_entry!(obuntu_udc_decode_int8, body_udc_decode_int8, i8);
udc_int_entry!(obuntu_udc_decode_int16, body_udc_decode_int16, i16);
udc_int_entry!(obuntu_udc_decode_int32, body_udc_decode_int32, i32);
udc_int_entry!(obuntu_udc_decode_int64, body_udc_decode_int64, i64);
udc_int_entry!(obuntu_udc_decode_uint, body_udc_decode_uint, u64);
udc_int_entry!(obuntu_udc_decode_uint8, body_udc_decode_uint8, u8);
udc_int_entry!(obuntu_udc_decode_uint16, body_udc_decode_uint16, u16);
udc_int_entry!(obuntu_udc_decode_uint32, body_udc_decode_uint32, u32);
udc_int_entry!(obuntu_udc_decode_uint64, body_udc_decode_uint64, u64);

extern "C" fn body_udc_decode_generic(f: &mut Frame) {
    let ty_md = if f.arg(1) >= 0x10000 { f.arg(1) } else { f.arg(0) };
    let dec_wt = f.arg(2);
    let Some((items, cfg, path, idx)) = udc_peek(f.self_) else {
        f.error = make_cocoa_error(4865);
        return;
    };
    let i = idx.load(Ordering::Relaxed);
    let Some(v) = items.get(i) else {
        f.error = make_cocoa_error(4865);
        return;
    };
    let mut sub_path = path.to_vec();
    sub_path.push(format!("Index {i}"));
    match decode_any_value(v, ty_md, dec_wt, cfg, &sub_path, f.indirect) {
        Ok(()) => idx.store(i + 1, Ordering::Relaxed),
        Err(e) => f.error = if e != 0 { e } else { make_cocoa_error(4864) },
    }
}
crate::swift_entry!(obuntu_udc_decode_generic, body_udc_decode_generic);

// ---- UnkeyedDecodingContainer.decodeIfPresent ----

extern "C" fn body_udc_opt_bool(f: &mut Frame) {
    let Some((items, _, _, idx)) = udc_peek(f.self_) else {
        f.ret1(2);
        return;
    };
    let i = idx.load(Ordering::Relaxed);
    let Some(v) = items.get(i) else {
        f.ret1(2);
        return;
    };
    if v.is_null() {
        idx.store(i + 1, Ordering::Relaxed);
        f.ret1(2);
        return;
    }
    match val_as_bool(v) {
        Ok(b) => {
            idx.store(i + 1, Ordering::Relaxed);
            f.ret1(u64::from(b));
        }
        Err(c) => f.error = make_cocoa_error(c),
    }
}
crate::swift_entry!(obuntu_udc_opt_bool, body_udc_opt_bool);

extern "C" fn body_udc_opt_string(f: &mut Frame) {
    let Some((items, _, _, idx)) = udc_peek(f.self_) else {
        f.ret2(0, 0);
        return;
    };
    let i = idx.load(Ordering::Relaxed);
    let Some(v) = items.get(i) else {
        f.ret2(0, 0);
        return;
    };
    if v.is_null() {
        idx.store(i + 1, Ordering::Relaxed);
        f.ret2(0, 0);
        return;
    }
    match val_as_str(v) {
        Ok(s) => {
            idx.store(i + 1, Ordering::Relaxed);
            let (w0, w1) = stdlib::rust_to_string(s);
            f.ret2(w0, w1);
        }
        Err(c) => f.error = make_cocoa_error(c),
    }
}
crate::swift_entry!(obuntu_udc_opt_string, body_udc_opt_string);

extern "C" fn body_udc_opt_double(f: &mut Frame) {
    let Some((items, _, _, idx)) = udc_peek(f.self_) else {
        f.ret2(0, 1);
        return;
    };
    let i = idx.load(Ordering::Relaxed);
    let Some(v) = items.get(i) else {
        f.ret2(0, 1);
        return;
    };
    if v.is_null() {
        idx.store(i + 1, Ordering::Relaxed);
        f.ret2(0, 1);
        return;
    }
    match val_as_f64(v) {
        Ok(d) => {
            idx.store(i + 1, Ordering::Relaxed);
            f.ret2(d.to_bits(), 0);
        }
        Err(c) => f.error = make_cocoa_error(c),
    }
}
crate::swift_entry!(obuntu_udc_opt_double, body_udc_opt_double);

extern "C" fn body_udc_opt_float(f: &mut Frame) {
    let Some((items, _, _, idx)) = udc_peek(f.self_) else {
        f.ret2(0, 1);
        return;
    };
    let i = idx.load(Ordering::Relaxed);
    let Some(v) = items.get(i) else {
        f.ret2(0, 1);
        return;
    };
    if v.is_null() {
        idx.store(i + 1, Ordering::Relaxed);
        f.ret2(0, 1);
        return;
    }
    match val_as_f64(v) {
        Ok(d) => {
            idx.store(i + 1, Ordering::Relaxed);
            f.ret2((d as f32).to_bits() as u64, 0);
        }
        Err(c) => f.error = make_cocoa_error(c),
    }
}
crate::swift_entry!(obuntu_udc_opt_float, body_udc_opt_float);

macro_rules! udc_opt_int_entry {
    ($sym:ident, $body:ident, $ty:ty) => {
        extern "C" fn $body(f: &mut Frame) {
            let Some((items, _, _, idx)) = udc_peek(f.self_) else {
                f.ret2(0, 1);
                return;
            };
            let i = idx.load(Ordering::Relaxed);
            let Some(v) = items.get(i) else {
                f.ret2(0, 1);
                return;
            };
            if v.is_null() {
                idx.store(i + 1, Ordering::Relaxed);
                f.ret2(0, 1);
                return;
            }
            match val_as_int_sized::<$ty>(v) {
                Ok(n) => {
                    idx.store(i + 1, Ordering::Relaxed);
                    f.ret2(n as u64, 0);
                }
                Err(c) => f.error = make_cocoa_error(c),
            }
        }
        crate::swift_entry!($sym, $body);
    };
}
udc_opt_int_entry!(obuntu_udc_opt_int, body_udc_opt_int, i64);
udc_opt_int_entry!(obuntu_udc_opt_int8, body_udc_opt_int8, i8);
udc_opt_int_entry!(obuntu_udc_opt_int16, body_udc_opt_int16, i16);
udc_opt_int_entry!(obuntu_udc_opt_int32, body_udc_opt_int32, i32);
udc_opt_int_entry!(obuntu_udc_opt_int64, body_udc_opt_int64, i64);
udc_opt_int_entry!(obuntu_udc_opt_uint, body_udc_opt_uint, u64);
udc_opt_int_entry!(obuntu_udc_opt_uint8, body_udc_opt_uint8, u8);
udc_opt_int_entry!(obuntu_udc_opt_uint16, body_udc_opt_uint16, u16);
udc_opt_int_entry!(obuntu_udc_opt_uint32, body_udc_opt_uint32, u32);
udc_opt_int_entry!(obuntu_udc_opt_uint64, body_udc_opt_uint64, u64);

extern "C" fn body_udc_opt_generic(f: &mut Frame) {
    let ty_md = if f.arg(1) >= 0x10000 { f.arg(1) } else { f.arg(0) };
    let dec_wt = f.arg(2);
    let store_none = |out: u64, md: u64| {
        if out >= 0x1000 && md >= 0x10000 {
            let sz = metadata::size_of(md);
            unsafe { std::ptr::write_bytes(out as *mut u8, 0, sz) };
            metadata::vwt_store_tag_sp(md, out, 1, 1);
        }
    };
    let Some((items, cfg, path, idx)) = udc_peek(f.self_) else {
        store_none(f.indirect, ty_md);
        return;
    };
    let i = idx.load(Ordering::Relaxed);
    let Some(v) = items.get(i) else {
        store_none(f.indirect, ty_md);
        return;
    };
    if v.is_null() {
        idx.store(i + 1, Ordering::Relaxed);
        store_none(f.indirect, ty_md);
        return;
    }
    let mut sub_path = path.to_vec();
    sub_path.push(format!("Index {i}"));
    match decode_any_value(v, ty_md, dec_wt, cfg, &sub_path, f.indirect) {
        Ok(()) => {
            idx.store(i + 1, Ordering::Relaxed);
            if f.indirect >= 0x1000 && ty_md >= 0x10000 {
                metadata::vwt_store_tag_sp(ty_md, f.indirect, 0, 1);
            }
        }
        Err(e) => f.error = if e != 0 { e } else { make_cocoa_error(4864) },
    }
}
crate::swift_entry!(obuntu_udc_opt_generic, body_udc_opt_generic);

extern "C" fn body_udc_nested_keyed(f: &mut Frame) {
    let key_md = if f.arg(1) >= 0x10000 { f.arg(1) } else { f.arg(0) };
    let key_wt = f.arg(2);
    let Some((items, cfg, path, idx)) = udc_peek(f.self_) else {
        f.error = make_cocoa_error(4865);
        return;
    };
    let i = idx.load(Ordering::Relaxed);
    let Some(v) = items.get(i) else {
        f.error = make_cocoa_error(4865);
        return;
    };
    if !matches!(v, CodableVal::Obj(_)) {
        f.error = make_cocoa_error(4864);
        return;
    }
    idx.store(i + 1, Ordering::Relaxed);
    let mut sub_path = path.to_vec();
    sub_path.push(format!("Index {i}"));
    let box_obj = alloc_box(BoxInner::Keyed {
        val: Arc::new(v.clone()),
        cfg: cfg.clone(),
        path: sub_path,
        key_md,
        key_wt,
    });
    if f.indirect >= 0x1000 {
        wr64(f.indirect, box_obj);
    }
    f.ret1(box_obj);
}
crate::swift_entry!(obuntu_udc_nested_keyed, body_udc_nested_keyed);

extern "C" fn body_udc_nested_unkeyed(f: &mut Frame) {
    let Some((items, cfg, path, idx)) = udc_peek(f.self_) else {
        f.error = make_cocoa_error(4865);
        return;
    };
    let i = idx.load(Ordering::Relaxed);
    let Some(v) = items.get(i) else {
        f.error = make_cocoa_error(4865);
        return;
    };
    if !matches!(v, CodableVal::Arr(_)) {
        f.error = make_cocoa_error(4864);
        return;
    }
    idx.store(i + 1, Ordering::Relaxed);
    let mut sub_path = path.to_vec();
    sub_path.push(format!("Index {i}"));
    let box_obj = alloc_box(BoxInner::Unkeyed {
        val: Arc::new(v.clone()),
        cfg: cfg.clone(),
        path: sub_path,
        index: AtomicUsize::new(0),
    });
    if f.indirect >= 0x1000 {
        wr64(f.indirect, box_obj);
        wr64(f.indirect + 8, 0);
        wr64(f.indirect + 16, 0);
        wr64(f.indirect + 24, obuntu_unkeyed_struct_md());
        wr64(f.indirect + 32, obuntu_unkeyed_wt());
    }
}
crate::swift_entry!(obuntu_udc_nested_unkeyed, body_udc_nested_unkeyed);

extern "C" fn body_udc_super_decoder(f: &mut Frame) {
    let Some((items, cfg, path, idx)) = udc_peek(f.self_) else {
        f.error = make_cocoa_error(4865);
        return;
    };
    let i = idx.load(Ordering::Relaxed);
    let Some(v) = items.get(i) else {
        f.error = make_cocoa_error(4865);
        return;
    };
    idx.store(i + 1, Ordering::Relaxed);
    let mut sub_path = path.to_vec();
    sub_path.push(format!("Index {i}"));
    let dec_box = alloc_box(BoxInner::Decoder {
        val: Arc::new(v.clone()),
        cfg: cfg.clone(),
        path: sub_path,
    });
    if f.indirect >= 0x1000 {
        wr64(f.indirect, dec_box);
        wr64(f.indirect + 8, 0);
        wr64(f.indirect + 16, 0);
        wr64(f.indirect + 24, obuntu_decoder_struct_md());
        wr64(f.indirect + 32, obuntu_decoder_wt());
    }
}
crate::swift_entry!(obuntu_udc_super_decoder, body_udc_super_decoder);

// ---------------------------------------------------------------- Stdlib & Foundation Decodable Initializers

extern "C" fn body_string_init_from_decoder(f: &mut Frame) {
    let dec = f.arg(0);
    if let Some((val, _, _)) = decoder_ex_val(dec) {
        match val_as_str(&val) {
            Ok(s) => {
                let (w0, w1) = stdlib::rust_to_string(s);
                f.ret2(w0, w1);
            }
            Err(c) => f.error = make_cocoa_error(c),
        }
        return;
    }
    let mut out = [0u64; 2];
    let e = protocols::decode_value_from_decoder(out.as_mut_ptr() as u64, stdlib::md_string(), dec);
    if e != 0 {
        f.error = e;
    } else {
        f.ret2(out[0], out[1]);
    }
}
crate::swift_entry!(obuntu_cod_string_from_dec, body_string_init_from_decoder);

extern "C" fn body_optional_init_from_decoder(f: &mut Frame) {
    // Optional<Wrapped>.init(from: any Decoder) throws
    // indirect = &out_opt, arg(0) = &dec_ex, arg(1) = Wrapped md, arg(2) = Wrapped: Decodable wt
    let dec = f.arg(0);
    let wrapped = f.arg(1);
    let w_wt = f.arg(2);
    if let Some((val, cfg, path)) = decoder_ex_val(dec) {
        if val.is_null() {
            if f.indirect >= 0x1000 && wrapped >= 0x10000 {
                let sz = metadata::size_of(wrapped);
                unsafe { std::ptr::write_bytes(f.indirect as *mut u8, 0, sz) };
                metadata::vwt_store_tag_sp(wrapped, f.indirect, 1, 1);
            }
            return;
        }
        match decode_any_value(&val, wrapped, w_wt, &cfg, &path, f.indirect) {
            Ok(()) => {
                if f.indirect >= 0x1000 && wrapped >= 0x10000 {
                    metadata::vwt_store_tag_sp(wrapped, f.indirect, 0, 1);
                }
            }
            Err(e) => f.error = if e != 0 { e } else { make_cocoa_error(4864) },
        }
        return;
    }
    let opt_md = stdlib::md_optional(wrapped);
    f.error = protocols::decode_value_from_decoder(f.indirect, opt_md, dec);
}
crate::swift_entry!(obuntu_cod_optional_from_dec, body_optional_init_from_decoder);

fn raw_rep_init_from_decoder(f: &mut Frame, raw_md: u64) {
    // RawRepresentable.init(from: any Decoder) throws where RawValue == raw_md
    // indirect = &out_Self, self_ = Self.Type, arg(0) = &dec_ex, arg(1) = Self md, arg(2) = Self: RawRepresentable wt
    let dec = f.arg(0);
    let self_md = if f.arg(1) >= 0x10000 { f.arg(1) } else { f.self_ };
    let rr_wt = if protocols::is_witness_table_for(f.arg(2), stdlib::proto_raw_representable()) {
        f.arg(2)
    } else {
        conformance::swift_conformsToProtocol2(self_md, stdlib::proto_raw_representable())
    };
    if self_md < 0x10000 || rr_wt == 0 {
        f.error = make_cocoa_error(4864);
        return;
    }
    let mut raw_buf = [0u64; 2];
    let dec_err = if let Some((val, cfg, path)) = decoder_ex_val(dec) {
        decode_any_value(&val, raw_md, 0, &cfg, &path, raw_buf.as_mut_ptr() as u64).err().unwrap_or(0)
    } else {
        protocols::decode_value_from_decoder(raw_buf.as_mut_ptr() as u64, raw_md, dec)
    };
    if dec_err != 0 {
        f.error = dec_err;
        return;
    }
    // RawRepresentable slot 2 (`8rawValuexSg03RawB0Qz_tcfCTq`) -> rd64(rr_wt + 8 * 3) = rd64(rr_wt + 24)
    let init_raw_fn = rd64(rr_wt + 24);
    if init_raw_fn == 0 {
        metadata::vwt_destroy(raw_md, raw_buf.as_mut_ptr() as u64);
        f.error = make_cocoa_error(4864);
        return;
    }
    let opt_sz = metadata::size_of(self_md) + 16;
    let mut opt_buf = vec![0u64; (opt_sz + 7) / 8];
    let mut c = abi::SwiftCall {
        func: init_raw_fn,
        self_: self_md,
        indirect: opt_buf.as_mut_ptr() as u64,
        ..Default::default()
    };
    c.gpr[0] = raw_buf.as_mut_ptr() as u64;
    c.gpr[1] = self_md;
    c.gpr[2] = rr_wt;
    abi::invoke(&mut c);
    if metadata::vwt_get_tag_sp(self_md, opt_buf.as_ptr() as u64, 1) != 0 {
        f.error = make_cocoa_error(4864);
        return;
    }
    if f.indirect >= 0x1000 {
        metadata::vwt_init_with_take(self_md, f.indirect, opt_buf.as_mut_ptr() as u64);
    }
}

extern "C" fn body_rr_str_from_dec(f: &mut Frame) { raw_rep_init_from_decoder(f, stdlib::md_string()); }
crate::swift_entry!(obuntu_cod_rr_str_from_dec, body_rr_str_from_dec);
extern "C" fn body_rr_int_from_dec(f: &mut Frame) { raw_rep_init_from_decoder(f, stdlib::md_int()); }
crate::swift_entry!(obuntu_cod_rr_int_from_dec, body_rr_int_from_dec);
extern "C" fn body_rr_uint_from_dec(f: &mut Frame) { raw_rep_init_from_decoder(f, stdlib::md_uint()); }
crate::swift_entry!(obuntu_cod_rr_uint_from_dec, body_rr_uint_from_dec);
extern "C" fn body_rr_i32_from_dec(f: &mut Frame) { raw_rep_init_from_decoder(f, stdlib::md_int32()); }
crate::swift_entry!(obuntu_cod_rr_i32_from_dec, body_rr_i32_from_dec);
extern "C" fn body_rr_i64_from_dec(f: &mut Frame) { raw_rep_init_from_decoder(f, stdlib::md_int64()); }
crate::swift_entry!(obuntu_cod_rr_i64_from_dec, body_rr_i64_from_dec);
extern "C" fn body_rr_u32_from_dec(f: &mut Frame) { raw_rep_init_from_decoder(f, stdlib::md_uint32()); }
crate::swift_entry!(obuntu_cod_rr_u32_from_dec, body_rr_u32_from_dec);
extern "C" fn body_rr_u64_from_dec(f: &mut Frame) { raw_rep_init_from_decoder(f, stdlib::md_uint64()); }
crate::swift_entry!(obuntu_cod_rr_u64_from_dec, body_rr_u64_from_dec);

extern "C" fn body_date_init_from_decoder(f: &mut Frame) {
    let dec = f.arg(0);
    if let Some((val, cfg, path)) = decoder_ex_val(dec) {
        match val_as_date(&val, &cfg, &path) {
            Ok(t) => f.fret[0] = t.to_bits(),
            Err(e) => f.error = e,
        }
        return;
    }
    let mut out = 0u64;
    let e = protocols::decode_value_from_decoder(&mut out as *mut u64 as u64, stdlib::md_double(), dec);
    if e != 0 {
        f.error = e;
    } else {
        f.fret[0] = out;
    }
}
crate::swift_entry!(obuntu_cod_date_from_dec, body_date_init_from_decoder);

extern "C" fn body_data_init_from_decoder(f: &mut Frame) {
    let dec = f.arg(0);
    if let Some((val, cfg, path)) = decoder_ex_val(dec) {
        match val_as_data(&val, &cfg, &path) {
            Ok(bytes) => {
                let (w0, w1) = overlays::data_from_bytes(&bytes);
                f.ret2(w0, w1);
            }
            Err(e) => f.error = e,
        }
        return;
    }
    // Generic Decoder fallback: decode [UInt8] or String base64
    let mut out = [0u64; 2];
    let e = protocols::decode_value_from_decoder(out.as_mut_ptr() as u64, overlays::md_data(), dec);
    if e != 0 {
        f.error = e;
    } else {
        f.ret2(out[0], out[1]);
    }
}
crate::swift_entry!(obuntu_cod_data_from_dec, body_data_init_from_decoder);

extern "C" fn body_url_init_from_decoder(f: &mut Frame) {
    let dec = f.arg(0);
    let mut out = 0u64;
    let err = if let Some((val, cfg, path)) = decoder_ex_val(dec) {
        decode_any_value(&val, overlays::md_url(), 0, &cfg, &path, &mut out as *mut u64 as u64).err().unwrap_or(0)
    } else {
        protocols::decode_value_from_decoder(&mut out as *mut u64 as u64, overlays::md_url(), dec)
    };
    if err != 0 {
        f.error = err;
    } else {
        if f.indirect >= 0x1000 {
            wr64(f.indirect, out);
        }
        f.ret1(out);
    }
}
crate::swift_entry!(obuntu_cod_url_from_dec, body_url_init_from_decoder);

extern "C" fn body_uuid_init_from_decoder(f: &mut Frame) {
    let dec = f.arg(0);
    let mut out = [0u64; 2];
    let err = if let Some((val, cfg, path)) = decoder_ex_val(dec) {
        decode_any_value(&val, overlays::md_uuid(), 0, &cfg, &path, out.as_mut_ptr() as u64).err().unwrap_or(0)
    } else {
        protocols::decode_value_from_decoder(out.as_mut_ptr() as u64, overlays::md_uuid(), dec)
    };
    if err != 0 {
        f.error = err;
    } else {
        if f.indirect >= 0x1000 {
            wr64(f.indirect, out[0]);
            wr64(f.indirect + 8, out[1]);
        }
        f.ret2(out[0], out[1]);
    }
}
crate::swift_entry!(obuntu_cod_uuid_from_dec, body_uuid_init_from_decoder);

// ---------------------------------------------------------------- JSONEncoder (Rich + Reflection)

fn json_escape_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((bytes.len() + 2) / 3 * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(n & 63) as usize] as char } else { '=' });
    }
    out
}

fn format_iso8601_date(ref_secs: f64) -> String {
    let unix = (ref_secs + APPLE_REF_EPOCH).floor() as i64;
    let days = unix.div_euclid(86_400);
    let sod = unix.rem_euclid(86_400);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let y = y + if m <= 2 { 1 } else { 0 };
    let h = sod / 3600;
    let mi = (sod % 3600) / 60;
    let s = sod % 60;
    format!("{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
}

fn encode_swift_to_json(ptr: u64, md: u64, snake: bool, date_mode: u32, sorted: bool, depth: usize) -> String {
    if depth > 64 || ptr == 0 || md == 0 {
        return "null".to_string();
    }
    if metadata::kind(md) == metadata::K_OPTIONAL {
        let wrapped = rd64(generic::generic_args_ptr(md));
        if wrapped == 0 || metadata::vwt_get_tag_sp(wrapped, ptr, 1) != 0 {
            return "null".to_string();
        }
        return encode_swift_to_json(ptr, wrapped, snake, date_mode, sorted, depth + 1);
    }
    if md == stdlib::md_string() {
        return json_escape_str(&stdlib::string_to_rust(rd64(ptr), rd64(ptr + 8)));
    }
    if md == stdlib::md_bool() {
        return if rd8(ptr) & 1 != 0 { "true".into() } else { "false".into() };
    }
    if let Some((bits, signed)) = protocols::integer(md) {
        return format!("{}", protocols::load_int(ptr, bits / 8, signed));
    }
    if md == stdlib::md_double() || md == stdlib::md_cgfloat() {
        let v = f64::from_bits(rd64(ptr));
        return if v.is_finite() { format!("{v}") } else { "0".into() };
    }
    if md == stdlib::md_float() {
        let v = f32::from_bits(rd32(ptr));
        return if v.is_finite() { format!("{v}") } else { "0".into() };
    }
    if md == overlays::md_date() {
        let t = f64::from_bits(rd64(ptr));
        return match date_mode {
            1 => format!("{}", t + APPLE_REF_EPOCH),
            2 => format!("{}", (t + APPLE_REF_EPOCH) * 1000.0),
            3 => json_escape_str(&format_iso8601_date(t)),
            _ => format!("{t}"),
        };
    }
    if md == overlays::md_data() {
        let b = overlays::data_words_to_vec(rd64(ptr), rd64(ptr + 8));
        return json_escape_str(&base64_encode(&b));
    }
    if md == overlays::md_uuid() {
        let b: [u8; 16] = std::array::from_fn(|i| rd8(ptr + i as u64));
        let s = format!(
            "{:02X}{:02X}{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
        );
        return json_escape_str(&s);
    }
    if md == overlays::md_url() {
        let ns = rd64(ptr);
        if ns == 0 {
            return "null".into();
        }
        let s_obj = unsafe { objc::msg_send(ns, "absoluteString", &[]) };
        return json_escape_str(&overlays::nsstring_to_rust(s_obj));
    }
    let td = generic::descriptor_of(md);
    if td == stdlib::desc_array() || td == stdlib::desc_contiguous_array() {
        let storage = rd64(ptr);
        if storage == 0 || storage == stdlib::empty_array_storage() {
            return "[]".into();
        }
        let elem = rd64(generic::generic_args_ptr(md));
        let p = heap::bridge_pointer(storage);
        let n = rd64(p + 16) as usize;
        let base = stdlib::array_storage_elems(p, elem);
        let stride = metadata::stride_of(elem) as u64;
        let mut items = Vec::with_capacity(n.min(8192));
        for i in 0..n.min(8192) {
            items.push(encode_swift_to_json(base + (i as u64) * stride, elem, snake, date_mode, sorted, depth + 1));
        }
        return format!("[{}]", items.join(","));
    }
    if td == stdlib::desc_set() {
        let storage = rd64(ptr);
        let elem = rd64(generic::generic_args_ptr(md));
        let entries = stdlib::dict_occupied_entries(storage, elem, 0, true);
        let items: Vec<String> = entries
            .into_iter()
            .map(|(kp, _)| encode_swift_to_json(kp, elem, snake, date_mode, sorted, depth + 1))
            .collect();
        return format!("[{}]", items.join(","));
    }
    if td == stdlib::desc_dictionary() {
        let storage = rd64(ptr);
        if storage == 0 || storage == stdlib::empty_dict_singleton() {
            return "{}".into();
        }
        let ga = generic::generic_args_ptr(md);
        let k_ty = rd64(ga);
        let v_ty = rd64(ga + 8);
        let entries = stdlib::dict_occupied_entries(storage, k_ty, v_ty, false);
        let mut pairs: Vec<(String, String)> = Vec::with_capacity(entries.len());
        for (kp, vp) in entries {
            let k_str = if k_ty == stdlib::md_string() {
                stdlib::string_to_rust(rd64(kp), rd64(kp + 8))
            } else {
                stdlib::describe_value(kp, k_ty)
            };
            let v_json = encode_swift_to_json(vp, v_ty, snake, date_mode, sorted, depth + 1);
            pairs.push((k_str, v_json));
        }
        if sorted {
            pairs.sort_by(|a, b| a.0.cmp(&b.0));
        }
        let body: Vec<String> = pairs.into_iter().map(|(k, v)| format!("{}:{v}", json_escape_str(&k))).collect();
        return format!("{{{}}}", body.join(","));
    }
    match metadata::kind(md) {
        metadata::K_STRUCT if td >= 0x10000 => {
            let fd = desc::fields(td);
            let recs = desc::field_records(fd);
            let fov = desc::struct_field_offset_vector_offset(td) as u64;
            if !recs.is_empty() && fov != 0 {
                let ga = generic::generic_args_ptr(md);
                let mut pairs: Vec<(String, String)> = Vec::with_capacity(recs.len());
                for (i, r) in recs.iter().enumerate() {
                    let off = rd32(md + fov * 8 + (i as u64) * 4) as u64;
                    let fty = if r.mangled_type != 0 {
                        super::demangle::resolve_mangled_type(
                            r.mangled_type,
                            super::demangle::mangled_name_len(r.mangled_type),
                            td,
                            ga,
                        )
                    } else {
                        0
                    };
                    if fty == 0 || r.name.is_empty() {
                        continue;
                    }
                    let key_name = if snake { convert_to_snake_case(&r.name) } else { r.name.clone() };
                    if metadata::kind(fty) == metadata::K_OPTIONAL {
                        let wrapped = rd64(generic::generic_args_ptr(fty));
                        if wrapped == 0 || metadata::vwt_get_tag_sp(wrapped, ptr + off, 1) != 0 {
                            continue;
                        }
                        pairs.push((key_name, encode_swift_to_json(ptr + off, wrapped, snake, date_mode, sorted, depth + 1)));
                    } else {
                        pairs.push((key_name, encode_swift_to_json(ptr + off, fty, snake, date_mode, sorted, depth + 1)));
                    }
                }
                if sorted {
                    pairs.sort_by(|a, b| a.0.cmp(&b.0));
                }
                let body: Vec<String> = pairs.into_iter().map(|(k, v)| format!("{}:{v}", json_escape_str(&k))).collect();
                return format!("{{{}}}", body.join(","));
            }
            "{}".into()
        }
        metadata::K_ENUM if td >= 0x10000 => {
            let tag = metadata::vwt_get_enum_tag(md, ptr) as usize;
            let recs = desc::field_records(desc::fields(td));
            if let Some(r) = recs.get(tag) {
                if !r.name.is_empty() {
                    return json_escape_str(&r.name);
                }
            }
            format!("{tag}")
        }
        _ => "{}".into(),
    }
}

extern "C" fn body_json_encode(f: &mut Frame) {
    let val_ptr = f.arg(0);
    let val_md = f.arg(1);
    let (snake, date_mode, sorted) = {
        let g = json_coders().lock().unwrap();
        g.get(&f.self_)
            .map(|s| (s.key_enc_snake, s.date_enc_mode, (s.formatting & 2) != 0))
            .unwrap_or((false, 0, false))
    };
    let json = encode_swift_to_json(val_ptr, val_md, snake, date_mode, sorted, 0);
    let (w0, w1) = overlays::data_from_bytes(json.as_bytes());
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_cod_json_encode, body_json_encode);

// ---------------------------------------------------------------- PropertyListDecoder helper

/// Decode a parsed `PValue` into `out` using full `Decodable.init(from:)` witness dispatch.
pub fn decode_pvalue_via_codable(pv: &PValue, ty_md: u64, dec_wt: u64, user_info: u64, out: u64) -> Result<(), u64> {
    let val = CodableVal::from_pvalue(pv);
    let cfg = Arc::new(DecoderConfig {
        key_strategy: KeyStrategy::UseDefaultKeys,
        date_strategy: DateStrategy::DeferredToDate,
        data_strategy: DataStrategy::DeferredToData,
        user_info,
    });
    decode_any_value(&val, ty_md, dec_wt, &cfg, &[], out)
}

// ---------------------------------------------------------------- Resolver

pub fn resolve(name: &str) -> Option<u64> {
    let hit = match name {
        // KeyedDecodingContainer<K> metadata, descriptor, conformance, init & methods
        "_$ss22KeyedDecodingContainerVMn" => desc_kdc(),
        "_$ss22KeyedDecodingContainerVMa" => ma_kdc as *const () as u64,
        "_$ss22KeyedDecodingContainerVyxGs0abC8ProtocolsMc" => kdc_protocol_cd(),
        "_$ss22KeyedDecodingContainerVyAByxGqd__c3KeyQyd__Rszs0abC8ProtocolRd__lufC" => {
            crate::entry_addr!(obuntu_kdc_init)
        }
        "_$ss22KeyedDecodingContainerV10codingPathSays9CodingKey_pGvg" => crate::entry_addr!(obuntu_dec_coding_path),
        "_$ss22KeyedDecodingContainerV7allKeysSayxGvg" => crate::entry_addr!(obuntu_kdc_all_keys),
        "_$ss22KeyedDecodingContainerV8containsySbxF" => crate::entry_addr!(obuntu_kdc_contains),
        "_$ss22KeyedDecodingContainerV9decodeNil6forKeySbx_tKF" => crate::entry_addr!(obuntu_kdc_decode_nil),
        "_$ss22KeyedDecodingContainerV6decode_6forKeyS2Sm_xtKF" => crate::entry_addr!(obuntu_kdc_decode_string),
        "_$ss22KeyedDecodingContainerV6decode_6forKeyS2bm_xtKF" => crate::entry_addr!(obuntu_kdc_decode_bool),
        "_$ss22KeyedDecodingContainerV6decode_6forKeyS2dm_xtKF" => crate::entry_addr!(obuntu_kdc_decode_double),
        "_$ss22KeyedDecodingContainerV6decode_6forKeyS2fm_xtKF" => crate::entry_addr!(obuntu_kdc_decode_float),
        "_$ss22KeyedDecodingContainerV6decode_6forKeyS2im_xtKF" => crate::entry_addr!(obuntu_kdc_decode_int),
        "_$ss22KeyedDecodingContainerV6decode_6forKeys4Int8VAFm_xtKF" => crate::entry_addr!(obuntu_kdc_decode_int8),
        "_$ss22KeyedDecodingContainerV6decode_6forKeys5Int16VAFm_xtKF" => crate::entry_addr!(obuntu_kdc_decode_int16),
        "_$ss22KeyedDecodingContainerV6decode_6forKeys5Int32VAFm_xtKF" => crate::entry_addr!(obuntu_kdc_decode_int32),
        "_$ss22KeyedDecodingContainerV6decode_6forKeys5Int64VAFm_xtKF" => crate::entry_addr!(obuntu_kdc_decode_int64),
        "_$ss22KeyedDecodingContainerV6decode_6forKeyS2um_xtKF" => crate::entry_addr!(obuntu_kdc_decode_uint),
        "_$ss22KeyedDecodingContainerV6decode_6forKeys5UInt8VAFm_xtKF" => crate::entry_addr!(obuntu_kdc_decode_uint8),
        "_$ss22KeyedDecodingContainerV6decode_6forKeys6UInt16VAFm_xtKF" => crate::entry_addr!(obuntu_kdc_decode_uint16),
        "_$ss22KeyedDecodingContainerV6decode_6forKeys6UInt32VAFm_xtKF" => crate::entry_addr!(obuntu_kdc_decode_uint32),
        "_$ss22KeyedDecodingContainerV6decode_6forKeys6UInt64VAFm_xtKF" => crate::entry_addr!(obuntu_kdc_decode_uint64),
        "_$ss22KeyedDecodingContainerV6decode_6forKeyqd__qd__m_xtKSeRd__lF" => crate::entry_addr!(obuntu_kdc_decode_generic),
        "_$ss22KeyedDecodingContainerV15decodeIfPresent_6forKeySSSgSSm_xtKF"
        | "_$ss30KeyedDecodingContainerProtocolPsE15decodeIfPresent_6forKeySSSgSSm_0I0QztKF" => {
            crate::entry_addr!(obuntu_kdc_opt_string)
        }
        "_$ss22KeyedDecodingContainerV15decodeIfPresent_6forKeySbSgSbm_xtKF"
        | "_$ss30KeyedDecodingContainerProtocolPsE15decodeIfPresent_6forKeySbSgSbm_0I0QztKF" => {
            crate::entry_addr!(obuntu_kdc_opt_bool)
        }
        "_$ss22KeyedDecodingContainerV15decodeIfPresent_6forKeySdSgSdm_xtKF"
        | "_$ss30KeyedDecodingContainerProtocolPsE15decodeIfPresent_6forKeySdSgSdm_0I0QztKF" => {
            crate::entry_addr!(obuntu_kdc_opt_double)
        }
        "_$ss22KeyedDecodingContainerV15decodeIfPresent_6forKeySfSgSfm_xtKF"
        | "_$ss30KeyedDecodingContainerProtocolPsE15decodeIfPresent_6forKeySfSgSfm_0I0QztKF" => {
            crate::entry_addr!(obuntu_kdc_opt_float)
        }
        "_$ss22KeyedDecodingContainerV15decodeIfPresent_6forKeySiSgSim_xtKF"
        | "_$ss30KeyedDecodingContainerProtocolPsE15decodeIfPresent_6forKeySiSgSim_0I0QztKF" => {
            crate::entry_addr!(obuntu_kdc_opt_int)
        }
        "_$ss22KeyedDecodingContainerV15decodeIfPresent_6forKeys4Int8VSgAFm_xtKF"
        | "_$ss30KeyedDecodingContainerProtocolPsE15decodeIfPresent_6forKeys4Int8VSgAFm_0I0QztKF" => {
            crate::entry_addr!(obuntu_kdc_opt_int8)
        }
        "_$ss22KeyedDecodingContainerV15decodeIfPresent_6forKeys5Int16VSgAFm_xtKF"
        | "_$ss30KeyedDecodingContainerProtocolPsE15decodeIfPresent_6forKeys5Int16VSgAFm_0I0QztKF" => {
            crate::entry_addr!(obuntu_kdc_opt_int16)
        }
        "_$ss22KeyedDecodingContainerV15decodeIfPresent_6forKeys5Int32VSgAFm_xtKF"
        | "_$ss30KeyedDecodingContainerProtocolPsE15decodeIfPresent_6forKeys5Int32VSgAFm_0I0QztKF" => {
            crate::entry_addr!(obuntu_kdc_opt_int32)
        }
        "_$ss22KeyedDecodingContainerV15decodeIfPresent_6forKeys5Int64VSgAFm_xtKF"
        | "_$ss30KeyedDecodingContainerProtocolPsE15decodeIfPresent_6forKeys5Int64VSgAFm_0I0QztKF" => {
            crate::entry_addr!(obuntu_kdc_opt_int64)
        }
        "_$ss22KeyedDecodingContainerV15decodeIfPresent_6forKeySuSgSum_xtKF"
        | "_$ss30KeyedDecodingContainerProtocolPsE15decodeIfPresent_6forKeySuSgSum_0I0QztKF" => {
            crate::entry_addr!(obuntu_kdc_opt_uint)
        }
        "_$ss22KeyedDecodingContainerV15decodeIfPresent_6forKeys5UInt8VSgAFm_xtKF"
        | "_$ss30KeyedDecodingContainerProtocolPsE15decodeIfPresent_6forKeys5UInt8VSgAFm_0I0QztKF" => {
            crate::entry_addr!(obuntu_kdc_opt_uint8)
        }
        "_$ss22KeyedDecodingContainerV15decodeIfPresent_6forKeys6UInt16VSgAFm_xtKF"
        | "_$ss30KeyedDecodingContainerProtocolPsE15decodeIfPresent_6forKeys6UInt16VSgAFm_0I0QztKF" => {
            crate::entry_addr!(obuntu_kdc_opt_uint16)
        }
        "_$ss22KeyedDecodingContainerV15decodeIfPresent_6forKeys6UInt32VSgAFm_xtKF"
        | "_$ss30KeyedDecodingContainerProtocolPsE15decodeIfPresent_6forKeys6UInt32VSgAFm_0I0QztKF" => {
            crate::entry_addr!(obuntu_kdc_opt_uint32)
        }
        "_$ss22KeyedDecodingContainerV15decodeIfPresent_6forKeys6UInt64VSgAFm_xtKF"
        | "_$ss30KeyedDecodingContainerProtocolPsE15decodeIfPresent_6forKeys6UInt64VSgAFm_0I0QztKF" => {
            crate::entry_addr!(obuntu_kdc_opt_uint64)
        }
        "_$ss22KeyedDecodingContainerV15decodeIfPresent_6forKeyqd__Sgqd__m_xtKSeRd__lF"
        | "_$ss30KeyedDecodingContainerProtocolPsE15decodeIfPresent_6forKeyqd__Sgqd__m_0I0QztKSeRd__lF" => {
            crate::entry_addr!(obuntu_kdc_opt_generic)
        }
        "_$ss22KeyedDecodingContainerV06nestedC07keyedBy6forKeyAByqd__Gqd__m_xtKs06CodingH0Rd__lF" => {
            crate::entry_addr!(obuntu_kdc_nested_keyed)
        }
        "_$ss22KeyedDecodingContainerV013nestedUnkeyedC06forKeys0ebC0_px_tKF" => {
            crate::entry_addr!(obuntu_kdc_nested_unkeyed)
        }
        "_$ss22KeyedDecodingContainerV12superDecoders0E0_pyKF" => {
            crate::entry_addr!(obuntu_kdc_super_decoder_default)
        }
        "_$ss22KeyedDecodingContainerV12superDecoder6forKeys0E0_px_tKF" => {
            crate::entry_addr!(obuntu_kdc_super_decoder_for_key)
        }

        // UnkeyedDecodingContainer default extensions
        "_$ss24UnkeyedDecodingContainerPsE15decodeIfPresentySbSgSbmKF" => crate::entry_addr!(obuntu_udc_opt_bool),
        "_$ss24UnkeyedDecodingContainerPsE15decodeIfPresentySSSgSSmKF" => crate::entry_addr!(obuntu_udc_opt_string),
        "_$ss24UnkeyedDecodingContainerPsE15decodeIfPresentySdSgSdmKF" => crate::entry_addr!(obuntu_udc_opt_double),
        "_$ss24UnkeyedDecodingContainerPsE15decodeIfPresentySfSgSfmKF" => crate::entry_addr!(obuntu_udc_opt_float),
        "_$ss24UnkeyedDecodingContainerPsE15decodeIfPresentySiSgSimKF" => crate::entry_addr!(obuntu_udc_opt_int),
        "_$ss24UnkeyedDecodingContainerPsE15decodeIfPresentys4Int8VSgAEmKF" => crate::entry_addr!(obuntu_udc_opt_int8),
        "_$ss24UnkeyedDecodingContainerPsE15decodeIfPresentys5Int16VSgAEmKF" => crate::entry_addr!(obuntu_udc_opt_int16),
        "_$ss24UnkeyedDecodingContainerPsE15decodeIfPresentys5Int32VSgAEmKF" => crate::entry_addr!(obuntu_udc_opt_int32),
        "_$ss24UnkeyedDecodingContainerPsE15decodeIfPresentys5Int64VSgAEmKF" => crate::entry_addr!(obuntu_udc_opt_int64),
        "_$ss24UnkeyedDecodingContainerPsE15decodeIfPresentySuSgSumKF" => crate::entry_addr!(obuntu_udc_opt_uint),
        "_$ss24UnkeyedDecodingContainerPsE15decodeIfPresentys5UInt8VSgAEmKF" => crate::entry_addr!(obuntu_udc_opt_uint8),
        "_$ss24UnkeyedDecodingContainerPsE15decodeIfPresentys6UInt16VSgAEmKF" => crate::entry_addr!(obuntu_udc_opt_uint16),
        "_$ss24UnkeyedDecodingContainerPsE15decodeIfPresentys6UInt32VSgAEmKF" => crate::entry_addr!(obuntu_udc_opt_uint32),
        "_$ss24UnkeyedDecodingContainerPsE15decodeIfPresentys6UInt64VSgAEmKF" => crate::entry_addr!(obuntu_udc_opt_uint64),
        "_$ss24UnkeyedDecodingContainerPsE15decodeIfPresentyqd__Sgqd__mKSeRd__lF" => crate::entry_addr!(obuntu_udc_opt_generic),

        // Stdlib & Foundation Decodable initializers
        "_$sSS4fromSSs7Decoder_p_tKcfC" => crate::entry_addr!(obuntu_cod_string_from_dec),
        "_$sSqsSeRzlE4fromxSgs7Decoder_p_tKcfC" => crate::entry_addr!(obuntu_cod_optional_from_dec),
        "_$sSYsSeRzSS8RawValueSYRtzrlE4fromxs7Decoder_p_tKcfC" => crate::entry_addr!(obuntu_cod_rr_str_from_dec),
        "_$sSYsSeRzSi8RawValueSYRtzrlE4fromxs7Decoder_p_tKcfC" => crate::entry_addr!(obuntu_cod_rr_int_from_dec),
        "_$sSYsSeRzSu8RawValueSYRtzrlE4fromxs7Decoder_p_tKcfC" => crate::entry_addr!(obuntu_cod_rr_uint_from_dec),
        "_$sSYsSeRzs5Int32V8RawValueSYRtzrlE4fromxs7Decoder_p_tKcfC" => crate::entry_addr!(obuntu_cod_rr_i32_from_dec),
        "_$sSYsSeRzs5Int64V8RawValueSYRtzrlE4fromxs7Decoder_p_tKcfC" => crate::entry_addr!(obuntu_cod_rr_i64_from_dec),
        "_$sSYsSeRzs6UInt32V8RawValueSYRtzrlE4fromxs7Decoder_p_tKcfC" => crate::entry_addr!(obuntu_cod_rr_u32_from_dec),
        "_$sSYsSeRzs6UInt64V8RawValueSYRtzrlE4fromxs7Decoder_p_tKcfC" => crate::entry_addr!(obuntu_cod_rr_u64_from_dec),
        "_$s10Foundation4DateV4fromACs7Decoder_p_tKcfC" => crate::entry_addr!(obuntu_cod_date_from_dec),
        "_$s10Foundation4DataV4fromACs7Decoder_p_tKcfC" => crate::entry_addr!(obuntu_cod_data_from_dec),
        "_$s10Foundation3URLV4fromACs7Decoder_p_tKcfC" => crate::entry_addr!(obuntu_cod_url_from_dec),
        "_$s10Foundation4UUIDV4fromACs7Decoder_p_tKcfC" => crate::entry_addr!(obuntu_cod_uuid_from_dec),

        // JSONEncoder & JSONDecoder
        "_$s10Foundation11JSONEncoderCACycfc" | "_$s10Foundation11JSONDecoderCACycfc" => {
            crate::entry_addr!(obuntu_cod_json_init_cfc)
        }
        "_$s10Foundation11JSONEncoderCACycfC" => crate::entry_addr!(obuntu_cod_json_enc_alloc_init),
        "_$s10Foundation11JSONDecoderCACycfC" => crate::entry_addr!(obuntu_cod_json_dec_alloc_init),
        "_$s10Foundation11JSONEncoderC16outputFormattingAC06OutputD0VvsTj"
        | "_$s10Foundation11JSONEncoderC16outputFormattingAC06OutputD0Vvs" => {
            crate::entry_addr!(obuntu_cod_json_set_fmt)
        }
        "_$s10Foundation11JSONDecoderC11allowsJSON5SbvsTj"
        | "_$s10Foundation11JSONDecoderC11allowsJSON5Sbvs" => crate::entry_addr!(obuntu_cod_json_set_json5),
        "_$s10Foundation11JSONDecoderC19keyDecodingStrategyAC03KeydE0OvsTj"
        | "_$s10Foundation11JSONDecoderC19keyDecodingStrategyAC03KeydE0Ovs" => {
            crate::entry_addr!(obuntu_cod_json_set_kds)
        }
        "_$s10Foundation11JSONDecoderC20dateDecodingStrategyAC04DatedE0OvsTj"
        | "_$s10Foundation11JSONDecoderC20dateDecodingStrategyAC04DatedE0Ovs" => {
            crate::entry_addr!(obuntu_cod_json_set_dds)
        }
        "_$s10Foundation11JSONDecoderC20dataDecodingStrategyAC04DatadE0OvsTj"
        | "_$s10Foundation11JSONDecoderC20dataDecodingStrategyAC04DatadE0Ovs" => {
            crate::entry_addr!(obuntu_cod_json_set_datads)
        }
        "_$s10Foundation11JSONEncoderC19keyEncodingStrategyAC03KeydE0OvsTj"
        | "_$s10Foundation11JSONEncoderC19keyEncodingStrategyAC03KeydE0Ovs" => {
            crate::entry_addr!(obuntu_cod_json_set_kes)
        }
        "_$s10Foundation11JSONEncoderC20dateEncodingStrategyAC04DatedE0OvsTj"
        | "_$s10Foundation11JSONEncoderC20dateEncodingStrategyAC04DatedE0Ovs" => {
            crate::entry_addr!(obuntu_cod_json_set_des)
        }
        "_$s10Foundation11JSONEncoderC8userInfoSDys010CodingUserD3KeyVypGvgTj"
        | "_$s10Foundation11JSONDecoderC8userInfoSDys010CodingUserD3KeyVypGvgTj"
        | "_$s10Foundation11JSONEncoderC8userInfoSDys010CodingUserD3KeyVypGvg"
        | "_$s10Foundation11JSONDecoderC8userInfoSDys010CodingUserD3KeyVypGvg" => {
            crate::entry_addr!(obuntu_cod_json_userinfo_get)
        }
        "_$s10Foundation11JSONEncoderC8userInfoSDys010CodingUserD3KeyVypGvsTj"
        | "_$s10Foundation11JSONDecoderC8userInfoSDys010CodingUserD3KeyVypGvsTj" => {
            crate::entry_addr!(obuntu_cod_json_userinfo_set)
        }
        "_$s10Foundation11JSONEncoderC8userInfoSDys010CodingUserD3KeyVypGvMTj"
        | "_$s10Foundation11JSONDecoderC8userInfoSDys010CodingUserD3KeyVypGvMTj" => {
            crate::entry_addr!(obuntu_cod_json_userinfo_modify)
        }
        "_$s10Foundation11JSONEncoderC6encodeyAA4DataVxKSERzlFTj"
        | "_$s10Foundation11JSONEncoderC6encodeyAA4DataVxKSERzlF" => crate::entry_addr!(obuntu_cod_json_encode),
        "_$s10Foundation11JSONDecoderC6decode_4fromxxm_AA4DataVtKSeRzlFTj"
        | "_$s10Foundation11JSONDecoderC6decode_4fromxxm_AA4DataVtKSeRzlF" => {
            crate::entry_addr!(obuntu_cod_json_decode)
        }

        // Deterministic Strategy Enum Case Tags (*mFWC)
        "_$s10Foundation11JSONDecoderC19KeyDecodingStrategyO14useDefaultKeysyA2EmFWC" => kds_tag(0),
        "_$s10Foundation11JSONDecoderC19KeyDecodingStrategyO20convertFromSnakeCaseyA2EmFWC" => kds_tag(1),
        "_$s10Foundation11JSONDecoderC19KeyDecodingStrategyO6customyAEs9CodingKey_pSayAE_pGcAEmFWC" => kds_tag(2),

        "_$s10Foundation11JSONDecoderC20DateDecodingStrategyO14deferredToDateyA2EmFWC" => dds_tag(0),
        "_$s10Foundation11JSONDecoderC20DateDecodingStrategyO16secondsSince1970yA2EmFWC" => dds_tag(1),
        "_$s10Foundation11JSONDecoderC20DateDecodingStrategyO21millisecondsSince1970yA2EmFWC" => dds_tag(2),
        "_$s10Foundation11JSONDecoderC20DateDecodingStrategyO7iso8601yA2EmFWC" => dds_tag(3),
        "_$s10Foundation11JSONDecoderC20DateDecodingStrategyO9formattedyAESo15NSDateFormatterCcAEmFWC" => dds_tag(4),
        "_$s10Foundation11JSONDecoderC20DateDecodingStrategyO6customyAeA0C0Vs7Decoder_pKccAEmFWC" => dds_tag(5),

        "_$s10Foundation11JSONDecoderC20DataDecodingStrategyO14deferredToDatayA2EmFWC" => data_ds_tag(0),
        "_$s10Foundation11JSONDecoderC20DataDecodingStrategyO6base64yA2EmFWC" => data_ds_tag(1),
        "_$s10Foundation11JSONDecoderC20DataDecodingStrategyO6customyAeA0C0Vs7Decoder_pKccAEmFWC" => data_ds_tag(2),

        "_$s10Foundation11JSONEncoderC19KeyEncodingStrategyO14useDefaultKeysyA2EmFWC" => kes_tag(0),
        "_$s10Foundation11JSONEncoderC19KeyEncodingStrategyO18convertToSnakeCaseyA2EmFWC" => kes_tag(1),
        "_$s10Foundation11JSONEncoderC19KeyEncodingStrategyO6customyAEs9CodingKey_pSayAE_pGcAEmFWC" => kes_tag(2),

        "_$s10Foundation11JSONEncoderC20DateEncodingStrategyO14deferredToDateyA2EmFWC" => des_tag(0),
        "_$s10Foundation11JSONEncoderC20DateEncodingStrategyO16secondsSince1970yA2EmFWC" => des_tag(1),
        "_$s10Foundation11JSONEncoderC20DateEncodingStrategyO21millisecondsSince1970yA2EmFWC" => des_tag(2),
        "_$s10Foundation11JSONEncoderC20DateEncodingStrategyO7iso8601yA2EmFWC" => des_tag(3),
        "_$s10Foundation11JSONEncoderC20DateEncodingStrategyO9formattedyAESo15NSDateFormatterCcAEmFWC" => des_tag(4),
        "_$s10Foundation11JSONEncoderC20DateEncodingStrategyO6customyAEyAA0C0V_s7Encoder_ptKccAEmFWC" => des_tag(5),

        _ => return None,
    };
    Some(hit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_parser_and_strategies() {
        let v = parse_json(
            br#"{"user_name": "Jordan", "age": 32, "big": 9007199254740993, "pi": 3.14, "ok": true, "nil": null, "arr": [1, "two\u0021", false]}"#,
            false,
        )
        .unwrap();
        let cfg = DecoderConfig { key_strategy: KeyStrategy::ConvertFromSnakeCase, ..Default::default() };
        assert_eq!(lookup_keyed_val(&v, &cfg, "userName"), Some(&CodableVal::Str("Jordan".into())));
        assert_eq!(lookup_keyed_val(&v, &cfg, "big"), Some(&CodableVal::Int(9007199254740993)));

        // JSON5 comments & trailing commas
        let v5 = parse_json(b"/* hdr */ { a: 1, // line\n b: 'hi', }", true).unwrap();
        assert_eq!(lookup_keyed_val(&v5, &DecoderConfig::default(), "b"), Some(&CodableVal::Str("hi".into())));

        // Snake case conversion
        assert_eq!(convert_from_snake_case("my_cool_field"), "myCoolField");
        assert_eq!(convert_from_snake_case("_leading_key_"), "_leadingKey_");
        assert_eq!(convert_to_snake_case("myCoolField"), "my_cool_field");

        // ISO-8601 date
        let d = parse_iso8601_date("2001-01-01T00:00:00Z").unwrap();
        assert!((d - 0.0).abs() < 1e-6);
        let d2 = parse_iso8601_date("1970-01-01T00:00:00Z").unwrap();
        assert!((d2 + APPLE_REF_EPOCH).abs() < 1e-6);
    }

    #[test]
    fn json_decoder_decodes_collections_and_custom_decodable() {
        super::super::ensure();
        let mut sc = abi::SwiftCall {
            func: resolve("_$s10Foundation11JSONDecoderCACycfC").unwrap(),
            self_: overlays::md_json_decoder(),
            ..Default::default()
        };
        abi::invoke(&mut sc);
        let dec = sc.ret[0];
        assert_ne!(dec, 0);

        // Decode [String: [Int]] via JSONDecoder.decode(_:from:)
        let arr_int_md = stdlib::md_array(stdlib::md_int());
        let dict_md = stdlib::md_dictionary(stdlib::md_string(), arr_int_md);
        let dict_wt = conformance::swift_conformsToProtocol2(dict_md, stdlib::proto_decodable());
        let (dw0, dw1) = overlays::data_from_bytes(br#"{"nums":[10,20,30],"empty":[]}"#);
        let mut out_dict = 0u64;
        let mut call = abi::SwiftCall {
            func: resolve("_$s10Foundation11JSONDecoderC6decode_4fromxxm_AA4DataVtKSeRzlFTj").unwrap(),
            self_: dec,
            indirect: &mut out_dict as *mut u64 as u64,
            ..Default::default()
        };
        call.gpr[0] = dict_md;
        call.gpr[1] = dw0;
        call.gpr[2] = dw1;
        call.gpr[3] = dict_md;
        call.gpr[4] = dict_wt;
        abi::invoke(&mut call);
        assert_eq!(call.error, 0);
        assert_ne!(out_dict, 0);
        let entries = stdlib::dict_occupied_entries(out_dict, stdlib::md_string(), arr_int_md, false);
        assert_eq!(entries.len(), 2);
        let mut found_nums = false;
        for (kp, vp) in entries {
            let k = stdlib::string_to_rust(rd64(kp), rd64(kp + 8));
            if k == "nums" {
                let arr = rd64(vp);
                assert_eq!(stdlib::array_count_of(arr), 3);
                let base = stdlib::array_storage_elems(arr, stdlib::md_int());
                assert_eq!(rd64(base) as i64, 10);
                assert_eq!(rd64(base + 8) as i64, 20);
                assert_eq!(rd64(base + 16) as i64, 30);
                found_nums = true;
            }
        }
        assert!(found_nums);
    }

    // Custom CodingKey witness (`"title"` / `"count"` / `"missing"`) + custom Decodable struct test!
    extern "C" fn body_test_ck_str(f: &mut Frame) {
        let tag = rd8(f.self_);
        let s = match tag {
            0 => "title",
            1 => "count",
            _ => "missing",
        };
        let (w0, w1) = stdlib::rust_to_string(s);
        f.ret2(w0, w1);
    }
    crate::swift_entry!(obuntu_test_ck_str, body_test_ck_str);

    extern "C" fn body_test_custom_decodable_init(f: &mut Frame) {
        // Simulates compiler-synthesized `init(from decoder: Decoder) throws`!
        let dec_ex = f.arg(0);
        let dec_md = rd64(dec_ex + 24);
        let dec_wt = rd64(dec_ex + 32);
        let dec_self = metadata::project_buffer(dec_md, dec_ex);

        let key_md = stdlib::md_uint8();
        let ck_proto = stdlib::proto_coding_key();
        let ck_n = desc::protocol_num_requirements(ck_proto) as usize;
        let ck_wt = stdlib::make_witness_table(ck_proto, stdlib::desc_uint8(), &vec![0u64; ck_n]);
        set_proto_slot(ck_wt, ck_proto, "_$ss9CodingKeyP11stringValueSSvgTq", crate::entry_addr!(obuntu_test_ck_str));

        // 1. decoder.container(keyedBy: Key.self)
        let cont_fn = protocols::proto_slot_fn(
            dec_wt,
            stdlib::proto_decoder(),
            "_$ss7DecoderP9container7keyedBys22KeyedDecodingContainerVyqd__Gqd__m_tKs9CodingKeyRd__lFTq",
        );
        let mut kdc = 0u64;
        let mut c1 = abi::SwiftCall { func: cont_fn, self_: dec_self, indirect: &mut kdc as *mut u64 as u64, ..Default::default() };
        c1.gpr[0] = key_md;
        c1.gpr[1] = key_md;
        c1.gpr[2] = ck_wt;
        c1.gpr[3] = dec_md;
        c1.gpr[4] = dec_wt;
        abi::invoke(&mut c1);
        if c1.error != 0 {
            f.error = c1.error;
            return;
        }

        // 2. container.decode(String.self, forKey: .title)
        let key0: u8 = 0;
        let mut c2 = abi::SwiftCall {
            func: resolve("_$ss22KeyedDecodingContainerV6decode_6forKeyS2Sm_xtKF").unwrap(),
            self_: &kdc as *const u64 as u64,
            ..Default::default()
        };
        c2.gpr[0] = &key0 as *const u8 as u64;
        c2.gpr[1] = key_md;
        abi::invoke(&mut c2);
        if c2.error != 0 {
            heap::swift_release(kdc);
            f.error = c2.error;
            return;
        }
        wr64(f.indirect, c2.ret[0]);
        wr64(f.indirect + 8, c2.ret[1]);

        // 3. container.decodeIfPresent(Int.self, forKey: .count)
        let key1: u8 = 1;
        let mut c3 = abi::SwiftCall {
            func: resolve("_$ss22KeyedDecodingContainerV15decodeIfPresent_6forKeySiSgSim_xtKF").unwrap(),
            self_: &kdc as *const u64 as u64,
            ..Default::default()
        };
        c3.gpr[0] = &key1 as *const u8 as u64;
        c3.gpr[1] = key_md;
        abi::invoke(&mut c3);
        wr64(f.indirect + 16, if (c3.ret[1] & 1) == 0 { c3.ret[0] } else { 0 });

        // 4. container.decodeIfPresent(Int.self, forKey: .missing) -> must be nil (ret[1] == 1)
        let key2: u8 = 2;
        let mut c4 = abi::SwiftCall {
            func: resolve("_$ss22KeyedDecodingContainerV15decodeIfPresent_6forKeySiSgSim_xtKF").unwrap(),
            self_: &kdc as *const u64 as u64,
            ..Default::default()
        };
        c4.gpr[0] = &key2 as *const u8 as u64;
        c4.gpr[1] = key_md;
        abi::invoke(&mut c4);
        wr64(f.indirect + 24, c4.ret[1] & 1);
        heap::swift_release(kdc);
    }
    crate::swift_entry!(obuntu_test_custom_decodable_init, body_test_custom_decodable_init);

    #[test]
    fn json_decoder_invokes_custom_decodable_with_keyed_container() {
        super::super::ensure();
        let (d, md) = stdlib::make_value_type("Test", "CustomPayload", false, metadata::make_vwt(metadata::pod_spec(32, 7)));
        let dec_wt = stdlib::make_witness_table(
            stdlib::proto_decodable(),
            d,
            &[crate::entry_addr!(obuntu_test_custom_decodable_init)],
        );

        let mut sc = abi::SwiftCall {
            func: resolve("_$s10Foundation11JSONDecoderCACycfC").unwrap(),
            self_: overlays::md_json_decoder(),
            ..Default::default()
        };
        abi::invoke(&mut sc);
        let dec = sc.ret[0];

        let (dw0, dw1) = overlays::data_from_bytes(br#"{"title":"Obuntu Native","count":42}"#);
        let mut out = [0u64; 4];
        let mut call = abi::SwiftCall {
            func: resolve("_$s10Foundation11JSONDecoderC6decode_4fromxxm_AA4DataVtKSeRzlFTj").unwrap(),
            self_: dec,
            indirect: out.as_mut_ptr() as u64,
            ..Default::default()
        };
        call.gpr[0] = md;
        call.gpr[1] = dw0;
        call.gpr[2] = dw1;
        call.gpr[3] = md;
        call.gpr[4] = dec_wt;
        abi::invoke(&mut call);
        assert_eq!(call.error, 0);
        assert_eq!(stdlib::string_to_rust(out[0], out[1]), "Obuntu Native");
        assert_eq!(out[2], 42);
        assert_eq!(out[3], 1); // missing key returned Optional.none!
    }
}
