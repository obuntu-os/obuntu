//! What a JSON or property list document holds, and reading and writing JSON text.

/// A number keeps its text: which Swift type it becomes decides how it is read.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Number(String),
    String(String),
    Array(Vec<Value>),
    /// In document order. A key written twice counts with its first value, as in Foundation.
    Object(Vec<(String, Value)>),
    /// Only property lists have these; seconds since 2001.
    Date(f64),
    Data(Vec<u8>),
}

impl Value {
    #[cfg(test)]
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Object(o) => o.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    /// What it is called in messages.
    pub fn kind(&self) -> &'static str {
        match self {
            Value::Null => "null",
            Value::Bool(_) => "bool",
            Value::Number(_) => "number",
            Value::String(_) => "a string",
            Value::Array(_) => "an array",
            Value::Object(_) => "a dictionary",
            Value::Date(_) => "a date",
            Value::Data(_) => "data",
        }
    }
}

struct Reader<'a> {
    text: &'a [u8],
    at: usize,
    depth: usize,
    json5: bool,
}

/// Reads a strict JSON document. The error says what is wrong and where.
pub fn parse(bytes: &[u8]) -> Result<Value, String> {
    parse_with(bytes, false)
}

/// Reads a JSON5 document (single-quoted strings, unquoted identifier keys, comments, trailing
/// commas, signed/hex/leading-or-trailing-dot numbers, `Infinity`, `NaN`).
pub fn parse_json5(bytes: &[u8]) -> Result<Value, String> {
    parse_with(bytes, true)
}

fn parse_with(bytes: &[u8], json5: bool) -> Result<Value, String> {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    if let Err(e) = std::str::from_utf8(bytes) {
        return Err(format!("Unable to convert data to a string around character {}.", e.valid_up_to()));
    }
    let mut r = Reader { text: bytes, at: 0, depth: 0, json5 };
    r.space()?;
    if r.at == bytes.len() {
        return Err("Unexpected end of file".into());
    }
    let v = r.value()?;
    r.space()?;
    if r.at != bytes.len() {
        return Err(r.unexpected("after the document"));
    }
    Ok(v)
}

impl Reader<'_> {
    fn peek(&self) -> Option<u8> {
        self.text.get(self.at).copied()
    }
    fn space(&mut self) -> Result<(), String> {
        loop {
            while let Some(b) = self.peek() {
                if matches!(b, b' ' | b'\t' | b'\n' | b'\r')
                    || (self.json5 && matches!(b, 0x0b | 0x0c))
                {
                    self.at += 1;
                } else if self.json5 && self.text[self.at..].starts_with("\u{00a0}".as_bytes()) {
                    self.at += 2;
                } else if self.json5
                    && (self.text[self.at..].starts_with("\u{feff}".as_bytes())
                        || self.text[self.at..].starts_with("\u{2028}".as_bytes())
                        || self.text[self.at..].starts_with("\u{2029}".as_bytes()))
                {
                    self.at += 3;
                } else {
                    break;
                }
            }
            if !self.json5 {
                return Ok(());
            }
            if self.text[self.at..].starts_with(b"//") {
                self.at += 2;
                while let Some(b) = self.peek() {
                    self.at += 1;
                    if b == b'\n' || b == b'\r' {
                        break;
                    }
                }
                continue;
            }
            if self.text[self.at..].starts_with(b"/*") {
                self.at += 2;
                let mut closed = false;
                while self.at + 1 < self.text.len() {
                    if self.text[self.at] == b'*' && self.text[self.at + 1] == b'/' {
                        self.at += 2;
                        closed = true;
                        break;
                    }
                    self.at += 1;
                }
                if !closed {
                    return Err("Unterminated block comment".into());
                }
                continue;
            }
            return Ok(());
        }
    }
    /// The character here, whatever comes after it.
    fn character(&self) -> Option<char> {
        const LONGEST: usize = 4;
        let near = &self.text[self.at..self.text.len().min(self.at + LONGEST)];
        near.utf8_chunks().next()?.valid().chars().next()
    }
    fn unexpected(&self, place: &str) -> String {
        match self.text.get(self.at) {
            None => "Unexpected end of file".into(),
            Some(_) => {
                let rest = std::str::from_utf8(&self.text[self.at..]).unwrap_or("?");
                let line = self.text[..self.at].iter().filter(|&&c| c == b'\n').count() + 1;
                let column = self.at - self.text[..self.at].iter().rposition(|&c| c == b'\n').map_or(0, |p| p + 1);
                format!("Unexpected character '{}' {place} around line {line}, column {column}.", rest.chars().next().unwrap_or('?'))
            }
        }
    }
    fn word(&mut self, w: &str, v: Value) -> Result<Value, String> {
        if self.text[self.at..].starts_with(w.as_bytes()) {
            self.at += w.len();
            Ok(v)
        } else {
            Err(self.unexpected("where a value should be"))
        }
    }
    fn value(&mut self) -> Result<Value, String> {
        const MAX_DEPTH: usize = 512;
        if self.depth == MAX_DEPTH {
            return Err("Too many nested arrays or dictionaries".into());
        }
        match self.peek() {
            Some(b'{') => {
                self.depth += 1;
                let mut o = Vec::new();
                self.list(b'}', |r| {
                    let k = match r.peek() {
                        Some(b'"') => r.string(b'"')?,
                        Some(b'\'') if r.json5 => r.string(b'\'')?,
                        Some(_) if r.json5 => r.identifier_key()?,
                        _ => return Err(r.unexpected("where a key should be")),
                    };
                    r.space()?;
                    if r.peek() != Some(b':') {
                        return Err(r.unexpected("after a key"));
                    }
                    r.at += 1;
                    r.space()?;
                    o.push((k, r.value()?));
                    Ok(())
                })?;
                self.depth -= 1;
                Ok(Value::Object(o))
            }
            Some(b'[') => {
                self.depth += 1;
                let mut a = Vec::new();
                self.list(b']', |r| r.value().map(|v| a.push(v)))?;
                self.depth -= 1;
                Ok(Value::Array(a))
            }
            Some(b'"') => self.string(b'"').map(Value::String),
            Some(b'\'') if self.json5 => self.string(b'\'').map(Value::String),
            Some(b't') => self.word("true", Value::Bool(true)),
            Some(b'f') => self.word("false", Value::Bool(false)),
            Some(b'n') => self.word("null", Value::Null),
            Some(b'I') if self.json5 => self.word("Infinity", Value::Number("inf".into())),
            Some(b'N') if self.json5 => self.word("NaN", Value::Number("NaN".into())),
            Some(b'+' | b'.') if self.json5 => self.number(),
            Some(b'-' | b'0'..=b'9') => self.number(),
            _ => Err(self.unexpected("where a value should be")),
        }
    }
    /// The items between a bracket and `end`, separated by commas.
    fn list(&mut self, end: u8, mut item: impl FnMut(&mut Self) -> Result<(), String>) -> Result<(), String> {
        self.at += 1;
        self.space()?;
        if self.peek() == Some(end) {
            self.at += 1;
            return Ok(());
        }
        loop {
            self.space()?;
            item(self)?;
            self.space()?;
            match self.peek() {
                Some(b',') => {
                    self.at += 1;
                    if self.json5 {
                        self.space()?;
                        if self.peek() == Some(end) {
                            self.at += 1;
                            return Ok(());
                        }
                    }
                }
                Some(c) if c == end => {
                    self.at += 1;
                    return Ok(());
                }
                _ => return Err(self.unexpected("in a list")),
            }
        }
    }
    fn identifier_key(&mut self) -> Result<String, String> {
        let mut out = String::new();
        let mut first = true;
        loop {
            if self.text[self.at..].starts_with(b"\\u") {
                self.at += 2;
                let code = self.hex4()?;
                let ch = char::from_u32(code).ok_or_else(|| self.unexpected("in a key"))?;
                out.push(ch);
                first = false;
                continue;
            }
            let Some(ch) = self.character() else { break };
            let ok = if first {
                ch == '$' || ch == '_' || ch.is_alphabetic()
            } else {
                ch == '$' || ch == '_' || ch.is_alphanumeric() || ch == '\u{200c}' || ch == '\u{200d}'
            };
            if !ok {
                break;
            }
            out.push(ch);
            self.at += ch.len_utf8();
            first = false;
        }
        if out.is_empty() {
            return Err(self.unexpected("where a key should be"));
        }
        Ok(out)
    }
    fn number(&mut self) -> Result<Value, String> {
        let start = self.at;
        let digits = |r: &mut Self| {
            let from = r.at;
            while r.peek().is_some_and(|c| c.is_ascii_digit()) {
                r.at += 1;
            }
            r.at - from
        };
        let mut neg = false;
        let mut has_plus = false;
        if self.peek() == Some(b'-') {
            neg = true;
            self.at += 1;
        } else if self.json5 && self.peek() == Some(b'+') {
            has_plus = true;
            self.at += 1;
        }
        if self.json5 {
            if self.text[self.at..].starts_with(b"Infinity") {
                self.at += 8;
                return Ok(Value::Number(if neg { "-inf".into() } else { "inf".into() }));
            }
            if self.text[self.at..].starts_with(b"NaN") {
                self.at += 3;
                return Ok(Value::Number("NaN".into()));
            }
            if self.text[self.at..].starts_with(b"0x") || self.text[self.at..].starts_with(b"0X") {
                self.at += 2;
                let hex_start = self.at;
                while self.peek().is_some_and(|c| c.is_ascii_hexdigit()) {
                    self.at += 1;
                }
                if self.at == hex_start {
                    return Err(self.unexpected("in a hex number"));
                }
                let hex_str = std::str::from_utf8(&self.text[hex_start..self.at]).unwrap_or("");
                let val = u128::from_str_radix(hex_str, 16).map_err(|_| self.unexpected("in a hex number"))?;
                return Ok(Value::Number(if neg { format!("-{val}") } else { val.to_string() }));
            }
        }
        let num_start = self.at;
        let zero = self.peek() == Some(b'0');
        let n = digits(self);
        let leading_dot = self.json5 && n == 0 && self.peek() == Some(b'.');
        if (!leading_dot && n == 0) || (zero && n > 1) {
            return Err(self.unexpected("in a number"));
        }
        let mut trailing_dot = false;
        if self.peek() == Some(b'.') {
            self.at += 1;
            let frac = digits(self);
            if frac == 0 {
                if self.json5 && n > 0 {
                    trailing_dot = true;
                } else {
                    return Err(self.unexpected("in a number"));
                }
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.at += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.at += 1;
            }
            if digits(self) == 0 {
                return Err(self.unexpected("in a number"));
            }
        }
        if !has_plus && !leading_dot && !trailing_dot {
            return Ok(Value::Number(String::from_utf8_lossy(&self.text[start..self.at]).into_owned()));
        }
        let raw = std::str::from_utf8(&self.text[num_start..self.at]).unwrap_or("");
        let mut norm = String::with_capacity(raw.len() + 3);
        if neg {
            norm.push('-');
        }
        if leading_dot {
            norm.push('0');
        }
        if trailing_dot {
            if let Some(pos) = raw.find('.') {
                norm.push_str(&raw[..=pos]);
                norm.push('0');
                norm.push_str(&raw[pos + 1..]);
            } else {
                norm.push_str(raw);
            }
        } else {
            norm.push_str(raw);
        }
        Ok(Value::Number(norm))
    }
    fn hex2(&mut self) -> Result<u32, String> {
        let h = self.text.get(self.at..self.at + 2).and_then(|h| std::str::from_utf8(h).ok());
        let v = h.filter(|h| h.bytes().all(|c| c.is_ascii_hexdigit())).and_then(|h| u32::from_str_radix(h, 16).ok());
        let v = v.ok_or_else(|| self.unexpected("in an escape"))?;
        self.at += 2;
        Ok(v)
    }
    fn hex4(&mut self) -> Result<u32, String> {
        let h = self.text.get(self.at..self.at + 4).and_then(|h| std::str::from_utf8(h).ok());
        let v = h.filter(|h| h.bytes().all(|c| c.is_ascii_hexdigit())).and_then(|h| u32::from_str_radix(h, 16).ok());
        let v = v.ok_or_else(|| self.unexpected("in an escape"))?;
        self.at += 4;
        Ok(v)
    }
    fn string(&mut self, quote: u8) -> Result<String, String> {
        self.at += 1;
        let mut out = String::new();
        loop {
            let from = self.at;
            while let Some(b) = self.peek() {
                if b == quote || b == b'\\' || (!self.json5 && b < 0x20) || (self.json5 && matches!(b, b'\n' | b'\r')) {
                    break;
                }
                self.at += 1;
            }
            out.push_str(std::str::from_utf8(&self.text[from..self.at]).unwrap_or_default());
            match self.peek() {
                Some(b) if b == quote => {
                    self.at += 1;
                    return Ok(out);
                }
                Some(b'\\') => {
                    self.at += 1;
                    let c = self.peek();
                    self.at += 1;
                    match c {
                        Some(c @ (b'"' | b'\\' | b'/')) => out.push(c as char),
                        Some(b'\'') if self.json5 => out.push('\''),
                        Some(b'b') => out.push('\u{8}'),
                        Some(b'f') => out.push('\u{c}'),
                        Some(b'n') => out.push('\n'),
                        Some(b'r') => out.push('\r'),
                        Some(b't') => out.push('\t'),
                        Some(b'v') if self.json5 => out.push('\u{b}'),
                        Some(b'0') if self.json5 && !self.peek().is_some_and(|n| n.is_ascii_digit()) => out.push('\0'),
                        Some(b'\n') if self.json5 => {} // JSON5 line continuation
                        Some(b'\r') if self.json5 => {
                            if self.peek() == Some(b'\n') {
                                self.at += 1;
                            }
                        }
                        Some(b'x') if self.json5 => {
                            let code = self.hex2()?;
                            out.push(char::from_u32(code).ok_or_else(|| self.unexpected("in an escape"))?);
                        }
                        Some(b'u') => {
                            let hi = self.hex4()?;
                            let code = if (0xd800..0xdc00).contains(&hi) {
                                if !self.text[self.at..].starts_with(b"\\u") {
                                    return Err(self.unexpected("after half a character"));
                                }
                                self.at += 2;
                                let lo = self.hex4()?;
                                0x10000 + ((hi - 0xd800) << 10) + lo.wrapping_sub(0xdc00).min(0x10_ffff)
                            } else {
                                hi
                            };
                            out.push(char::from_u32(code).ok_or_else(|| self.unexpected("after half a character"))?);
                        }
                        Some(other) if self.json5 && !other.is_ascii_digit() => {
                            // JSON5 SingleEscapeCharacter / NonEscapeCharacter
                            self.at -= 1;
                            let ch = self.character().ok_or_else(|| self.unexpected("in an escape"))?;
                            self.at += ch.len_utf8();
                            out.push(ch);
                        }
                        _ => {
                            self.at -= 1;
                            return Err(self.unexpected("in an escape"));
                        }
                    }
                }
                _ => return Err(self.unexpected("in a string")),
            }
        }
    }
}

/// How `JSONEncoder` lays its output out.
#[derive(Clone, Copy, Default)]
pub struct Format {
    pub pretty: bool,
    pub sorted: bool,
    pub plain_slashes: bool,
}

pub fn write(v: &Value, f: Format) -> String {
    let mut out = String::new();
    put(v, f, 0, &mut out);
    out
}

fn put_string(s: &str, f: Format, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '/' if !f.plain_slashes => out.push_str("\\/"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if c < ' ' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

fn put(v: &Value, f: Format, depth: usize, out: &mut String) {
    let line = |out: &mut String, depth: usize| {
        if f.pretty {
            out.push('\n');
            out.push_str(&"  ".repeat(depth));
        }
    };
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(n),
        Value::String(s) => put_string(s, f, out),
        // Encoders turn these into other values before writing JSON.
        Value::Date(d) => out.push_str(&d.to_string()),
        Value::Data(d) => put_string(&crate::data_overlay::base64(d), f, out),
        Value::Array(a) => {
            out.push('[');
            for (i, v) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                line(out, depth + 1);
                put(v, f, depth + 1, out);
            }
            line(out, depth);
            out.push(']');
        }
        Value::Object(o) => {
            let mut items: Vec<&(String, Value)> = o.iter().collect();
            if f.sorted {
                items.sort_by(|a, b| a.0.cmp(&b.0));
            }
            out.push('{');
            for (i, (k, v)) in items.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                line(out, depth + 1);
                put_string(k, f, out);
                out.push_str(if f.pretty { " : " } else { ":" });
                put(v, f, depth + 1, out);
            }
            line(out, depth);
            out.push('}');
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_is_read_strictly_and_written_as_foundation_does() {
        let v = parse(r#" {"a/b": [1, -2.5e3, true, null], "s": "\u00e9\ud83d\ude00\n"} "#.as_bytes()).unwrap();
        assert_eq!(v.get("a/b"), Some(&Value::Array(vec![Value::Number("1".into()), Value::Number("-2.5e3".into()), Value::Bool(true), Value::Null])));
        assert_eq!(v.get("s"), Some(&Value::String("é😀\n".into())));
        assert_eq!(write(&v, Format::default()), "{\"a\\/b\":[1,-2.5e3,true,null],\"s\":\"é😀\\n\"}");
        let pretty = Format { pretty: true, sorted: true, plain_slashes: true };
        assert_eq!(write(&parse(b"{\"b\":[1],\"a/\":2}").unwrap(), pretty), "{\n  \"a/\" : 2,\n  \"b\" : [\n    1\n  ]\n}");
        for bad in ["", "{", "[1,]", "{\"a\" 1}", "01", "1.", "\"\\x\"", "nul", "[1] 2", "\"\\ud800x\"", "'a'"] {
            assert!(parse(bad.as_bytes()).is_err(), "{bad:?} was accepted");
        }
        assert!(parse(b"{\n  \"a\": ?}").unwrap_err().contains("line 2, column 7"));
    }
}
