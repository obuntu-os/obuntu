//! Reading XML: the text is gone through once, and what is in it is told in order. For
//! `NSXMLParser` ([`parser`]) and `NSXMLDocument` ([`document`]).
//!
//! Nothing outside of the text is ever fetched, whatever it asks for.

pub mod document;
pub mod parser;

use std::collections::HashMap;

pub enum Event<'a> {
    Declaration { version: &'a str, encoding: &'a str, standalone: bool },
    Start { name: &'a str, attributes: Vec<(&'a str, String)> },
    End(&'a str),
    Text(&'a str),
    Data(&'a str),
    Comment(&'a str),
    Instruction(&'a str, &'a str),
}
/// What is wrong, as libxml2 numbers it, and where.
#[derive(Clone, Debug, PartialEq)]
pub struct Fault {
    pub code: usize,
    pub at: usize,
}
pub const STOPPED: usize = 512;
const EMPTY: usize = 4;
const NOT_WELL: usize = 5;
const NO_SUCH_ENTITY: usize = 26;
const BAD_CHARACTER: usize = 9;
const NO_VALUE: usize = 41;
const TWICE: usize = 42;
const LEFT_OPEN: usize = 73;
const OTHER_END: usize = 76;
const BAD_NAME: usize = 68;
const TOO_LARGE: usize = 89;

/// The text of a file, in whichever way its letters are written.
pub fn decode(b: &[u8]) -> String {
    let wide = |b: &[u8], of: fn([u8; 2]) -> u16| String::from_utf16_lossy(&b.chunks_exact(2).map(|c| of([c[0], c[1]])).collect::<Vec<_>>());
    match b {
        [0xff, 0xfe, r @ ..] => return wide(r, u16::from_le_bytes),
        [0xfe, 0xff, r @ ..] => return wide(r, u16::from_be_bytes),
        [b'<', 0, ..] => return wide(b, u16::from_le_bytes),
        [0, b'<', ..] => return wide(b, u16::from_be_bytes),
        _ => {}
    }
    let b = b.strip_prefix(b"\xef\xbb\xbf").unwrap_or(b);
    let head = String::from_utf8_lossy(&b[..b.len().min(200)]).to_ascii_lowercase();
    let head = head.split("?>").next().unwrap_or_default();
    let is = |n: &str| head.starts_with("<?xml") && head.contains(n);
    if is("iso-8859-1") || is("latin1") || is("windows-1252") {
        // The letters between 80 and 9F, which only the second has.
        const MORE: [char; 32] = ['€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ'];
        return b.iter().map(|&c| if (0x80..0xa0).contains(&c) { MORE[c as usize - 0x80] } else { c as char }).collect();
    }
    String::from_utf8_lossy(b).into_owned()
}

fn is_name_start(c: char) -> bool {
    c.is_alphabetic() || matches!(c, '_' | ':') || c as u32 > 0x7f
}
fn is_name(c: char) -> bool {
    is_name_start(c) || c.is_numeric() || matches!(c, '-' | '.')
}
fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r' | '\n')
}

struct Reading<'a> {
    all: &'a str,
    at: usize,
    entities: HashMap<String, String>,
    /// How much came of entities: a small file may not become a huge one.
    grown: usize,
}
type Done<T> = Result<T, Fault>;
impl<'a> Reading<'a> {
    fn rest(&self) -> &'a str {
        &self.all[self.at..]
    }
    fn fault<T>(&self, code: usize) -> Done<T> {
        Err(Fault { code, at: self.at })
    }
    fn space(&mut self) -> bool {
        let n = self.rest().len() - self.rest().trim_start_matches(is_space).len();
        self.at += n;
        n > 0
    }
    fn takes(&mut self, s: &str) -> bool {
        let there = self.rest().starts_with(s);
        self.at += if there { s.len() } else { 0 };
        there
    }
    fn until(&mut self, end: &str) -> Done<&'a str> {
        let Some(n) = self.rest().find(end) else { return self.fault(NOT_WELL) };
        let s = &self.rest()[..n];
        self.at += n + end.len();
        Ok(s)
    }
    fn name(&mut self) -> Done<&'a str> {
        let r = self.rest();
        if !r.starts_with(is_name_start) {
            return self.fault(BAD_NAME);
        }
        let n = r.find(|c| !is_name(c)).unwrap_or(r.len());
        self.at += n;
        Ok(&r[..n])
    }
    /// Puts the characters in that are only named, and makes every end of a line one.
    fn plain(&mut self, s: &str, attribute: bool, depth: usize, out: &mut String) -> Done<()> {
        const DEEPEST: usize = 16;
        const MOST: usize = 10 << 20;
        let mut rest = s;
        while let Some(i) = rest.find(['&', '\r', '\n', '\t']) {
            out.push_str(&rest[..i]);
            rest = &rest[i..];
            if !rest.starts_with('&') {
                let n = if rest.starts_with("\r\n") { 2 } else { 1 };
                let c = if rest.starts_with('\t') { '\t' } else { '\n' };
                out.push(if attribute { ' ' } else { c });
                rest = &rest[n..];
                continue;
            }
            let Some(end) = rest.find(';') else { return self.fault(NO_SUCH_ENTITY) };
            let name = &rest[1..end];
            rest = &rest[end + 1..];
            if let Some(n) = name.strip_prefix('#') {
                let n = n.strip_prefix('x').map_or_else(|| n.parse().ok(), |h| u32::from_str_radix(h, 16).ok());
                match n.and_then(char::from_u32).filter(|c| *c >= ' ' || is_space(*c)) {
                    Some(c) => out.push(c),
                    None => return self.fault(BAD_CHARACTER),
                }
                continue;
            }
            match name {
                "amp" => out.push('&'),
                "lt" => out.push('<'),
                "gt" => out.push('>'),
                "quot" => out.push('"'),
                "apos" => out.push('\''),
                _ => {
                    let Some(value) = self.entities.get(name).cloned() else { return self.fault(NO_SUCH_ENTITY) };
                    self.grown += value.len();
                    if depth >= DEEPEST || self.grown > MOST {
                        return self.fault(TOO_LARGE);
                    }
                    self.plain(&value, attribute, depth + 1, out)?;
                }
            }
        }
        out.push_str(rest);
        Ok(())
    }
    fn quoted(&mut self) -> Done<&'a str> {
        match self.rest().as_bytes().first() {
            Some(b'"') => {
                self.at += 1;
                self.until("\"")
            }
            Some(b'\'') => {
                self.at += 1;
                self.until("'")
            }
            _ => self.fault(NO_VALUE),
        }
    }
    /// What the text says of its own kind; only the names for longer texts matter.
    fn kind(&mut self) -> Done<()> {
        loop {
            self.space();
            let r = self.rest();
            match () {
                _ if r.is_empty() => return self.fault(NOT_WELL),
                _ if self.takes("<!--") => drop(self.until("-->")?),
                _ if self.takes("<?") => drop(self.until("?>")?),
                _ if self.takes("<!ENTITY") => {
                    self.space();
                    let parameter = self.takes("%");
                    self.space();
                    let name = self.name()?.to_owned();
                    self.space();
                    if r.starts_with("<!ENTITY") && self.rest().starts_with(['"', '\'']) {
                        let value = self.quoted()?.to_owned();
                        if !parameter {
                            self.entities.entry(name).or_insert(value);
                        }
                    }
                    self.until(">")?;
                }
                _ if r.starts_with(['"', '\'']) => drop(self.quoted()?),
                _ if self.takes("]") => {}
                _ if self.takes(">") => return Ok(()),
                _ if self.takes("[") => {}
                _ if self.takes("<!") => {
                    // The rest of what it declares is not checked.
                    while !self.takes(">") {
                        match self.rest().chars().next() {
                            Some('"' | '\'') => drop(self.quoted()?),
                            Some(c) => self.at += c.len_utf8(),
                            None => return self.fault(NOT_WELL),
                        }
                    }
                }
                _ => self.at += r.chars().next().map_or(0, char::len_utf8),
            }
        }
    }
}

/// Goes through a text. `tell` gets each thing with where it is, and stops it with false.
pub fn read(all: &str, mut tell: impl FnMut(Event, usize) -> bool) -> Result<(), Fault> {
    let mut r = Reading { all, at: 0, entities: HashMap::new(), grown: 0 };
    let mut open: Vec<&str> = Vec::new();
    let mut had_root = false;
    macro_rules! say {
        ($e:expr) => {
            if !tell($e, r.at) {
                return r.fault(STOPPED);
            }
        };
    }
    if r.rest().starts_with("<?xml") && r.rest()[5..].starts_with(is_space) {
        r.at += 5;
        let d = r.until("?>")?;
        let value = |k: &str| {
            let v = d.split_once(k)?.1.trim_start().strip_prefix('=')?.trim_start();
            v.get(1..)?.split(v.chars().next()?).next()
        };
        say!(Event::Declaration { version: value("version").unwrap_or("1.0"), encoding: value("encoding").unwrap_or(""), standalone: value("standalone") == Some("yes") });
    }
    while !r.rest().is_empty() {
        let next = r.rest().find('<').unwrap_or(r.rest().len());
        if next > 0 {
            let raw = &r.rest()[..next];
            if open.is_empty() {
                if raw.contains(|c| !is_space(c)) {
                    return r.fault(if had_root { NOT_WELL } else { EMPTY });
                }
                r.at += next;
                continue;
            }
            let mut text = String::new();
            r.plain(raw, false, 0, &mut text)?;
            r.at += next;
            say!(Event::Text(&text));
            continue;
        }
        if r.takes("<!--") {
            let c = r.until("-->")?;
            say!(Event::Comment(c));
        } else if r.takes("<![CDATA[") {
            if open.is_empty() {
                return r.fault(NOT_WELL);
            }
            let d = r.until("]]>")?;
            say!(Event::Data(d));
        } else if r.takes("<!DOCTYPE") {
            r.kind()?;
        } else if r.takes("<?") {
            let name = r.name()?;
            let d = r.until("?>")?;
            say!(Event::Instruction(name, d.trim_start_matches(is_space)));
        } else if r.takes("</") {
            let name = r.name()?;
            r.space();
            if !r.takes(">") {
                return r.fault(LEFT_OPEN);
            }
            if open.pop() != Some(name) {
                return r.fault(OTHER_END);
            }
            say!(Event::End(name));
        } else {
            if open.is_empty() && had_root {
                return r.fault(NOT_WELL);
            }
            r.at += 1;
            let name = r.name()?;
            let mut attributes: Vec<(&str, String)> = Vec::new();
            let closed = loop {
                let apart = r.space();
                match () {
                    _ if r.takes("/>") => break true,
                    _ if r.takes(">") => break false,
                    _ if !apart => return r.fault(LEFT_OPEN),
                    _ => {}
                }
                let k = r.name()?;
                r.space();
                if !r.takes("=") {
                    return r.fault(NO_VALUE);
                }
                r.space();
                let raw = r.quoted()?;
                if raw.contains('<') {
                    return r.fault(NOT_WELL);
                }
                if attributes.iter().any(|a| a.0 == k) {
                    return r.fault(TWICE);
                }
                let mut v = String::new();
                r.plain(raw, true, 0, &mut v)?;
                attributes.push((k, v));
            };
            had_root = true;
            say!(Event::Start { name, attributes });
            if closed {
                say!(Event::End(name));
            } else {
                open.push(name);
            }
        }
    }
    match () {
        _ if !open.is_empty() => r.fault(OTHER_END),
        _ if !had_root => r.fault(EMPTY),
        _ => Ok(()),
    }
}
/// The line and the column of a place, from 1 on.
pub fn line_of(all: &str, at: usize) -> (usize, usize) {
    let before = &all[..at.min(all.len())];
    (before.matches('\n').count() + 1, before.rsplit('\n').next().unwrap_or_default().chars().count() + 1)
}

/// What the names of a place stand for: with `xmlns` for those without any.
#[derive(Default)]
pub struct Spaces(Vec<Vec<(String, String)>>);
impl Spaces {
    /// Goes into an element, and says what it names itself.
    pub fn enter(&mut self, attributes: &[(&str, String)]) -> Vec<(String, String)> {
        let own: Vec<_> = attributes.iter().filter_map(|(k, v)| if *k == "xmlns" { Some((String::new(), v.clone())) } else { Some((k.strip_prefix("xmlns:")?.to_owned(), v.clone())) }).collect();
        self.0.push(own.clone());
        own
    }
    pub fn leave(&mut self) -> Vec<(String, String)> {
        self.0.pop().unwrap_or_default()
    }
    pub fn of(&self, name: &str) -> Option<&str> {
        let prefix = name.split_once(':').map_or("", |n| n.0);
        if prefix == "xml" {
            return Some("http://www.w3.org/XML/1998/namespace");
        }
        self.0.iter().rev().flatten().find(|s| s.0 == prefix).map(|s| s.1.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(s: &str) -> Result<String, usize> {
        let mut out = String::new();
        read(s, |e, _| {
            out += &match e {
                Event::Declaration { version, encoding, standalone } => format!("({version} {encoding} {standalone})"),
                Event::Start { name, attributes } => format!("<{name}{}>", attributes.iter().map(|(k, v)| format!(" {k}={v:?}")).collect::<String>()),
                Event::End(n) => format!("</{n}>"),
                Event::Text(t) => format!("{t:?}"),
                Event::Data(d) => format!("[{d}]"),
                Event::Comment(c) => format!("#{c}#"),
                Event::Instruction(n, d) => format!("?{n} {d}?"),
            };
            true
        })
        .map(|_| out)
        .map_err(|f| f.code)
    }
    #[test]
    fn what_is_in_a_text_is_told_in_order() {
        let s = "<?xml version='1.0' encoding=\"utf-8\"?>\n<!DOCTYPE a [<!ENTITY who \"you &amp; me\"><!ELEMENT a (b|\">\")*>]><!-- hi --><a x='1&#x41;' y=\"a\nb\"><b/>t &lt; &who;\r\n<![CDATA[<raw>&]]><?do it now?></a>\n";
        assert_eq!(told(s).unwrap(), "(1.0 utf-8 false)# hi #<a x=\"1A\" y=\"a b\"><b></b>\"t < you & me\\n\"[<raw>&]?do it now?</a>");
        for (bad, code) in [("", EMPTY), ("hello", EMPTY), ("<a>", OTHER_END), ("<a></b>", OTHER_END), ("<a x=1/>", NO_VALUE), ("<a x='1' x='2'/>", TWICE), ("<a>&no;</a>", NO_SUCH_ENTITY), ("<a/><b/>", NOT_WELL), ("<a>&#1;</a>", BAD_CHARACTER), ("<1/>", BAD_NAME), ("<a><!-- </a>", NOT_WELL)] {
            assert_eq!(told(bad), Err(code), "{bad}");
        }
        let bomb: String = (1..12).map(|i| format!("<!ENTITY e{i} \"{}\">", format!("&e{};", i - 1).repeat(10))).collect();
        assert_eq!(told(&format!("<!DOCTYPE a [<!ENTITY e0 \"0123456789\">{bomb}]><a>&e11;</a>")), Err(TOO_LARGE));
        assert_eq!(told("<!DOCTYPE a [<!ENTITY e \"&e;\">]><a>&e;</a>"), Err(TOO_LARGE));
    }
    #[test]
    fn letters_are_read_in_every_way_they_are_written() {
        let wide: Vec<u8> = [0xff, 0xfe].into_iter().chain("<é/>".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        assert_eq!(decode(&wide), "<é/>");
        assert_eq!(decode(b"<?xml version='1.0' encoding='windows-1252'?><a>\x80\xe9</a>").split('>').nth(2), Some("€é</a"));
        assert_eq!(decode("\u{feff}<a/>".as_bytes()), "<a/>");
        assert_eq!(line_of("a\nbc", 3), (2, 2));
    }
}
