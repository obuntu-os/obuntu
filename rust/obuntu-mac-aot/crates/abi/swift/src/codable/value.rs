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
}

/// Reads a JSON document. The error says what is wrong and where.
pub fn parse(bytes: &[u8]) -> Result<Value, String> {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    if let Err(e) = std::str::from_utf8(bytes) {
        return Err(format!("Unable to convert data to a string around character {}.", e.valid_up_to()));
    }
    let mut r = Reader { text: bytes, at: 0, depth: 0 };
    r.space();
    if r.at == bytes.len() {
        return Err("Unexpected end of file".into());
    }
    let v = r.value()?;
    r.space();
    if r.at != bytes.len() {
        return Err(r.unexpected("after the document"));
    }
    Ok(v)
}

impl Reader<'_> {
    fn peek(&self) -> Option<u8> {
        self.text.get(self.at).copied()
    }
    fn space(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.at += 1;
        }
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
                    if r.peek() != Some(b'"') {
                        return Err(r.unexpected("where a key should be"));
                    }
                    let k = r.string()?;
                    r.space();
                    if r.peek() != Some(b':') {
                        return Err(r.unexpected("after a key"));
                    }
                    r.at += 1;
                    r.space();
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
            Some(b'"') => self.string().map(Value::String),
            Some(b't') => self.word("true", Value::Bool(true)),
            Some(b'f') => self.word("false", Value::Bool(false)),
            Some(b'n') => self.word("null", Value::Null),
            Some(b'-' | b'0'..=b'9') => self.number(),
            _ => Err(self.unexpected("where a value should be")),
        }
    }
    /// The items between a bracket and `end`, separated by commas.
    fn list(&mut self, end: u8, mut item: impl FnMut(&mut Self) -> Result<(), String>) -> Result<(), String> {
        self.at += 1;
        self.space();
        if self.peek() == Some(end) {
            self.at += 1;
            return Ok(());
        }
        loop {
            self.space();
            item(self)?;
            self.space();
            match self.peek() {
                Some(b',') => self.at += 1,
                Some(c) if c == end => {
                    self.at += 1;
                    return Ok(());
                }
                _ => return Err(self.unexpected("in a list")),
            }
        }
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
        if self.peek() == Some(b'-') {
            self.at += 1;
        }
        let zero = self.peek() == Some(b'0');
        let n = digits(self);
        if n == 0 || (zero && n > 1) {
            return Err(self.unexpected("in a number"));
        }
        if self.peek() == Some(b'.') {
            self.at += 1;
            if digits(self) == 0 {
                return Err(self.unexpected("in a number"));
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
        Ok(Value::Number(String::from_utf8_lossy(&self.text[start..self.at]).into_owned()))
    }
    fn hex4(&mut self) -> Result<u32, String> {
        let h = self.text.get(self.at..self.at + 4).and_then(|h| std::str::from_utf8(h).ok());
        let v = h.filter(|h| h.bytes().all(|c| c.is_ascii_hexdigit())).and_then(|h| u32::from_str_radix(h, 16).ok());
        let v = v.ok_or_else(|| self.unexpected("in an escape"))?;
        self.at += 4;
        Ok(v)
    }
    fn string(&mut self) -> Result<String, String> {
        self.at += 1;
        let mut out = String::new();
        loop {
            let from = self.at;
            while !matches!(self.peek(), None | Some(b'"' | b'\\' | 0..=0x1f)) {
                self.at += 1;
            }
            out.push_str(std::str::from_utf8(&self.text[from..self.at]).unwrap_or_default());
            match self.peek() {
                Some(b'"') => {
                    self.at += 1;
                    return Ok(out);
                }
                Some(b'\\') => {
                    self.at += 1;
                    let c = self.peek();
                    self.at += 1;
                    out.push(match c {
                        Some(c @ (b'"' | b'\\' | b'/')) => c as char,
                        Some(b'b') => '\u{8}',
                        Some(b'f') => '\u{c}',
                        Some(b'n') => '\n',
                        Some(b'r') => '\r',
                        Some(b't') => '\t',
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
                            char::from_u32(code).ok_or_else(|| self.unexpected("after half a character"))?
                        }
                        _ => {
                            self.at -= 1;
                            return Err(self.unexpected("in an escape"));
                        }
                    });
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
