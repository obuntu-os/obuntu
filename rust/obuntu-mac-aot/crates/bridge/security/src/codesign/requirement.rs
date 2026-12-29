//! The code signing requirement language: its text and binary forms, and evaluating it.

use super::signature::CodeInfo;
use crate::algorithm::Hash;
use crate::certificate;
use crate::ossl;
use obuntu_macho::PlistValue;
use std::cmp::Ordering;
use std::fmt::Write;

/// Which certificate of the chain: 0 is the leaf, 1 its issuer; -1 is the root.
pub type Slot = i32;

#[derive(Clone, Debug, PartialEq)]
pub enum Match {
    Exists,
    Absent,
    Equals(String),
    Contains(String),
    BeginsWith(String),
    EndsWith(String),
    Less(String),
    Greater(String),
    LessOrEqual(String),
    GreaterOrEqual(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    False,
    True,
    Identifier(String),
    CdHash(Vec<u8>),
    AppleAnchor,
    AppleGenericAnchor,
    /// `certificate <slot> = H"<SHA-1>"`.
    AnchorHash(Slot, Vec<u8>),
    Trusted(Slot),
    AllTrusted,
    Info(String, Match),
    Entitlement(String, Match),
    /// A subject field such as `subject.OU`.
    CertificateField(Slot, String, Match),
    /// An extension, by dotted OID.
    CertificateExtension(Slot, String, Match),
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Not(Box<Expr>),
}

/// The expression asks something that cannot be decided here.
#[derive(Debug, PartialEq)]
pub struct Unsupported;

// --- Evaluation ---

/// Compares version-like strings: runs of digits as numbers.
fn compare(a: &str, b: &str) -> Ordering {
    let parts = |s: &str| s.split('.').map(|p| (p.parse::<u64>().ok(), p.to_owned())).collect::<Vec<_>>();
    let (a, b) = (parts(a), parts(b));
    for (x, y) in a.iter().zip(&b) {
        let order = match (x.0, y.0) {
            (Some(x), Some(y)) => x.cmp(&y),
            _ => x.1.cmp(&y.1),
        };
        if order != Ordering::Equal {
            return order;
        }
    }
    a.len().cmp(&b.len())
}

fn matches(found: &[String], rule: &Match) -> bool {
    let any = |test: &dyn Fn(&str) -> bool| found.iter().any(|f| test(f));
    match rule {
        Match::Exists => !found.is_empty(),
        Match::Absent => found.is_empty(),
        Match::Equals(v) => any(&|f| f == v),
        Match::Contains(v) => any(&|f| f.contains(v.as_str())),
        Match::BeginsWith(v) => any(&|f| f.starts_with(v.as_str())),
        Match::EndsWith(v) => any(&|f| f.ends_with(v.as_str())),
        Match::Less(v) => any(&|f| compare(f, v) == Ordering::Less),
        Match::Greater(v) => any(&|f| compare(f, v) == Ordering::Greater),
        Match::LessOrEqual(v) => any(&|f| compare(f, v) != Ordering::Greater),
        Match::GreaterOrEqual(v) => any(&|f| compare(f, v) != Ordering::Less),
    }
}

/// The values of a property list entry as strings; a false boolean counts as absent.
fn values(value: Option<&PlistValue>) -> Vec<String> {
    match value {
        Some(PlistValue::String(s)) => vec![s.clone()],
        Some(PlistValue::Integer(n)) => vec![n.to_string()],
        Some(PlistValue::Real(n)) => vec![n.to_string()],
        Some(PlistValue::Bool(true)) => vec!["true".into()],
        Some(PlistValue::Array(items)) => items.iter().flat_map(|i| values(Some(i))).collect(),
        Some(PlistValue::Dict(_) | PlistValue::Data(_) | PlistValue::Date(_) | PlistValue::Uid(_)) => vec![String::new()],
        Some(PlistValue::Bool(false)) | None => Vec::new(),
    }
}

fn entry<'a>(list: &'a Option<PlistValue>, key: &str) -> Option<&'a PlistValue> {
    list.as_ref()?.as_dict()?.get(key)
}

fn certificate_at<'a>(code: &'a CodeInfo, slot: Slot) -> Option<&'a [u8]> {
    let n = code.certificates.len() as i64;
    let index = if slot >= 0 { slot as i64 } else { n + slot as i64 };
    code.certificates.get(usize::try_from(index).ok()?).map(Vec::as_slice)
}

fn field_values(der: &[u8], field: &str) -> Result<Vec<String>, Unsupported> {
    let Some(x509) = ossl::x509(der) else { return Ok(Vec::new()) };
    if field == "email" || field == "subject.email" {
        return Ok(certificate::email_addresses(&x509));
    }
    let oid = match field {
        "subject.CN" => "2.5.4.3",
        "subject.C" => "2.5.4.6",
        "subject.L" => "2.5.4.7",
        "subject.ST" => "2.5.4.8",
        "subject.STREET" => "2.5.4.9",
        "subject.O" => "2.5.4.10",
        "subject.OU" => "2.5.4.11",
        "subject.D" => "2.5.4.13",
        _ => return Err(Unsupported),
    };
    Ok(certificate::info(&x509).subject.into_iter().filter(|(o, _)| o == oid).map(|(_, v)| v).collect())
}

pub fn evaluate(expr: &Expr, code: &CodeInfo) -> Result<bool, Unsupported> {
    Ok(match expr {
        Expr::False => false,
        Expr::True => true,
        Expr::Identifier(id) => code.identifier == *id,
        Expr::CdHash(hash) => code.cdhashes.iter().any(|h| h[..] == hash[..]),
        // Apple's own software is signed below its "Apple Code Signing" authority.
        Expr::AppleAnchor => {
            code.apple_anchored
                && certificate_at(code, 1).map(|c| field_values(c, "subject.CN")).transpose()?.is_some_and(|names| {
                    names.iter().any(|n| n == "Apple Code Signing Certification Authority")
                })
        }
        Expr::AppleGenericAnchor => code.apple_anchored,
        Expr::AnchorHash(slot, hash) => certificate_at(code, *slot).is_some_and(|der| ossl::sha1(der)[..] == hash[..]),
        Expr::Trusted(slot) => code.trusted_anchor && certificate_at(code, *slot).is_some(),
        Expr::AllTrusted => code.trusted_anchor,
        Expr::Info(key, rule) => matches(&values(entry(&code.info, key)), rule),
        Expr::Entitlement(key, rule) => matches(&values(entry(&code.entitlements, key)), rule),
        Expr::CertificateField(slot, field, rule) => {
            let found = certificate_at(code, *slot).map(|der| field_values(der, field)).transpose()?.unwrap_or_default();
            matches(&found, rule)
        }
        Expr::CertificateExtension(slot, oid, rule) => {
            let present = certificate_at(code, *slot).and_then(ossl::x509).is_some_and(|x| certificate::has_extension(&x, oid));
            match rule {
                Match::Exists => present,
                Match::Absent => !present,
                _ => return Err(Unsupported),
            }
        }
        // One decidable side can settle it.
        Expr::And(a, b) => match (evaluate(a, code), evaluate(b, code)) {
            (Ok(false), _) | (_, Ok(false)) => false,
            (a, b) => a? && b?,
        },
        Expr::Or(a, b) => match (evaluate(a, code), evaluate(b, code)) {
            (Ok(true), _) | (_, Ok(true)) => true,
            (a, b) => a? || b?,
        },
        Expr::Not(a) => !evaluate(a, code)?,
    })
}

// --- Text ---

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Word(String),
    Text(String),
    Hex(Vec<u8>),
    Symbol(&'static str),
}

fn tokens(text: &str) -> Option<Vec<Token>> {
    let mut out = Vec::new();
    let mut chars = text.char_indices().peekable();
    let word = |c: char| c.is_alphanumeric() || matches!(c, '.' | '-' | '_');
    while let Some(&(at, c)) = chars.peek() {
        let rest = &text[at..];
        if c.is_whitespace() {
            chars.next();
        } else if rest.starts_with("/*") {
            let end = at + rest.find("*/")? + 2;
            while chars.peek().is_some_and(|&(i, _)| i < end) {
                chars.next();
            }
        } else if rest.starts_with("//") || c == '#' {
            while chars.next_if(|&(_, c)| c != '\n').is_some() {}
        } else if rest.starts_with("H\"") {
            chars.next();
            chars.next();
            let mut digits = String::new();
            loop {
                match chars.next()?.1 {
                    '"' => break,
                    c => digits.push(c),
                }
            }
            if !digits.len().is_multiple_of(2) {
                return None;
            }
            let bytes = (0..digits.len()).step_by(2).map(|i| u8::from_str_radix(digits.get(i..i + 2)?, 16).ok()).collect::<Option<_>>()?;
            out.push(Token::Hex(bytes));
        } else if c == '"' {
            chars.next();
            let mut value = String::new();
            loop {
                match chars.next()?.1 {
                    '"' => break,
                    '\\' => value.push(chars.next()?.1),
                    c => value.push(c),
                }
            }
            out.push(Token::Text(value));
        } else if word(c) {
            let mut value = String::new();
            while let Some((_, c)) = chars.next_if(|&(_, c)| word(c)) {
                value.push(c);
            }
            out.push(Token::Word(value));
        } else {
            let symbol = ["=>", "<=", ">=", "(", ")", "[", "]", "!", "=", "<", ">", "*"].into_iter().find(|s| rest.starts_with(s))?;
            symbol.chars().for_each(|_| {
                chars.next();
            });
            out.push(Token::Symbol(symbol));
        }
    }
    Some(out)
}

struct Parser {
    tokens: Vec<Token>,
    at: usize,
    depth: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.at)
    }

    fn next(&mut self) -> Option<Token> {
        let token = self.tokens.get(self.at).cloned();
        self.at += 1;
        token
    }

    fn eat_word(&mut self, word: &str) -> bool {
        let found = matches!(self.peek(), Some(Token::Word(w)) if w == word);
        self.at += found as usize;
        found
    }

    fn eat(&mut self, symbol: &str) -> bool {
        let found = matches!(self.peek(), Some(Token::Symbol(s)) if *s == symbol);
        self.at += found as usize;
        found
    }

    fn value(&mut self) -> Option<String> {
        match self.next()? {
            Token::Word(w) => Some(w),
            Token::Text(t) => Some(t),
            _ => None,
        }
    }

    fn hex(&mut self) -> Option<Vec<u8>> {
        match self.next()? {
            Token::Hex(h) => Some(h),
            _ => None,
        }
    }

    fn or(&mut self) -> Option<Expr> {
        let mut left = self.and()?;
        while self.eat_word("or") {
            left = Expr::Or(Box::new(left), Box::new(self.and()?));
        }
        Some(left)
    }

    fn and(&mut self) -> Option<Expr> {
        let mut left = self.unary()?;
        while self.eat_word("and") {
            left = Expr::And(Box::new(left), Box::new(self.unary()?));
        }
        Some(left)
    }

    fn unary(&mut self) -> Option<Expr> {
        self.depth += 1;
        if self.depth > 64 {
            return None;
        }
        let expr = if self.eat("!") {
            Expr::Not(Box::new(self.unary()?))
        } else if self.eat("(") {
            let inner = self.or()?;
            self.eat(")").then_some(inner)?
        } else {
            self.primary()?
        };
        self.depth -= 1;
        Some(expr)
    }

    fn primary(&mut self) -> Option<Expr> {
        let Token::Word(word) = self.next()? else { return None };
        Some(match word.as_str() {
            "true" | "always" => Expr::True,
            "false" | "never" => Expr::False,
            "identifier" => {
                self.eat("=");
                Expr::Identifier(self.value()?)
            }
            "cdhash" => Expr::CdHash(self.hex()?),
            "anchor" if self.eat_word("apple") => {
                if self.eat_word("generic") {
                    Expr::AppleGenericAnchor
                } else {
                    Expr::AppleAnchor
                }
            }
            "anchor" => self.certificate(-1)?,
            "certificate" | "cert" => {
                let slot = match self.value()?.as_str() {
                    "leaf" => 0,
                    "root" | "anchor" => -1,
                    n => n.parse().ok()?,
                };
                self.certificate(slot)?
            }
            "info" | "entitlement" => {
                if !self.eat("[") {
                    return None;
                }
                let key = self.value()?;
                if !self.eat("]") {
                    return None;
                }
                let rule = self.rule()?;
                if word == "info" { Expr::Info(key, rule) } else { Expr::Entitlement(key, rule) }
            }
            _ => return None,
        })
    }

    fn certificate(&mut self, slot: Slot) -> Option<Expr> {
        if self.eat_word("trusted") {
            return Some(Expr::Trusted(slot));
        }
        if self.eat("=") {
            return Some(Expr::AnchorHash(slot, self.hex()?));
        }
        if !self.eat("[") {
            return None;
        }
        let key = self.value()?;
        if !self.eat("]") {
            return None;
        }
        let rule = self.rule()?;
        Some(match key.strip_prefix("field.") {
            Some(oid) => Expr::CertificateExtension(slot, oid.to_owned(), rule),
            None => Expr::CertificateField(slot, key, rule),
        })
    }

    /// The test after `info[...]` and the like; nothing means "exists".
    fn rule(&mut self) -> Option<Match> {
        for (symbol, make) in [
            ("<=", Match::LessOrEqual as fn(String) -> Match),
            (">=", Match::GreaterOrEqual),
            ("<", Match::Less),
            (">", Match::Greater),
        ] {
            if self.eat(symbol) {
                return Some(make(self.value()?));
            }
        }
        if self.eat("=") {
            let open = self.eat("*");
            let value = self.value()?;
            let close = self.eat("*");
            return Some(match (open, close) {
                (false, false) => Match::Equals(value),
                (true, true) => Match::Contains(value),
                (false, true) => Match::BeginsWith(value),
                (true, false) => Match::EndsWith(value),
            });
        }
        if self.eat_word("absent") {
            return Some(Match::Absent);
        }
        self.eat_word("exists");
        Some(Match::Exists)
    }
}

/// Parses the text form, with or without `designated =>`.
pub fn parse(text: &str) -> Option<Expr> {
    let mut parser = Parser { tokens: tokens(text)?, at: 0, depth: 0 };
    if parser.eat_word("designated") && !parser.eat("=>") {
        return None;
    }
    let expr = parser.or()?;
    (parser.at == parser.tokens.len()).then_some(expr)
}

fn quote(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

fn hex_literal(bytes: &[u8]) -> String {
    let mut out = String::from("H\"");
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out + "\""
}

fn slot_name(slot: Slot) -> String {
    match slot {
        0 => "leaf".into(),
        -1 => "root".into(),
        n => n.to_string(),
    }
}

fn rule_text(rule: &Match) -> String {
    match rule {
        Match::Exists => " /* exists */".into(),
        Match::Absent => " absent".into(),
        Match::Equals(v) => format!(" = {}", quote(v)),
        Match::Contains(v) => format!(" = *{}*", quote(v)),
        Match::BeginsWith(v) => format!(" = {}*", quote(v)),
        Match::EndsWith(v) => format!(" = *{}", quote(v)),
        Match::Less(v) => format!(" < {}", quote(v)),
        Match::Greater(v) => format!(" > {}", quote(v)),
        Match::LessOrEqual(v) => format!(" <= {}", quote(v)),
        Match::GreaterOrEqual(v) => format!(" >= {}", quote(v)),
    }
}

/// The canonical text of an expression; `parse` reads it back.
pub fn text(expr: &Expr) -> String {
    let group = |e: &Expr, within_and: bool| match e {
        Expr::Or(..) => format!("({})", text(e)),
        Expr::And(..) if !within_and => format!("({})", text(e)),
        _ => text(e),
    };
    match expr {
        Expr::False => "never".into(),
        Expr::True => "always".into(),
        Expr::Identifier(id) => format!("identifier {}", quote(id)),
        Expr::CdHash(h) => format!("cdhash {}", hex_literal(h)),
        Expr::AppleAnchor => "anchor apple".into(),
        Expr::AppleGenericAnchor => "anchor apple generic".into(),
        Expr::AnchorHash(slot, h) => format!("certificate {} = {}", slot_name(*slot), hex_literal(h)),
        Expr::Trusted(slot) => format!("certificate {} trusted", slot_name(*slot)),
        Expr::AllTrusted => "anchor trusted".into(),
        Expr::Info(k, r) => format!("info[{k}]{}", rule_text(r)),
        Expr::Entitlement(k, r) => format!("entitlement[{}]{}", quote(k), rule_text(r)),
        Expr::CertificateField(s, f, r) => format!("certificate {}[{f}]{}", slot_name(*s), rule_text(r)),
        Expr::CertificateExtension(s, oid, r) => format!("certificate {}[field.{oid}]{}", slot_name(*s), rule_text(r)),
        Expr::And(a, b) => format!("{} and {}", group(a, true), group(b, true)),
        Expr::Or(a, b) => format!("{} or {}", text(a), text(b)),
        Expr::Not(a) => format!("! {}", group(a, false)),
    }
}

// --- Binary ---

pub const MAGIC_REQUIREMENT: u32 = 0xfade0c00;
pub const MAGIC_REQUIREMENT_SET: u32 = 0xfade0c01;
const DESIGNATED_REQUIREMENT: u32 = 3;

fn oid_bytes(dotted: &str) -> Option<Vec<u8>> {
    let mut arcs = dotted.split('.').map(|a| a.parse::<u64>().ok());
    let (first, second) = (arcs.next()??, arcs.next()??);
    let mut out = Vec::new();
    for arc in std::iter::once(Some(first * 40 + second)).chain(arcs) {
        let mut arc = arc?;
        let mut digits = vec![(arc & 0x7f) as u8];
        arc >>= 7;
        while arc != 0 {
            digits.push((arc & 0x7f) as u8 | 0x80);
            arc >>= 7;
        }
        out.extend(digits.into_iter().rev());
    }
    Some(out)
}

fn oid_dotted(bytes: &[u8]) -> Option<String> {
    let mut arcs = Vec::new();
    let mut value = 0u64;
    for &b in bytes {
        value = value.checked_mul(128)? + (b & 0x7f) as u64;
        if b & 0x80 == 0 {
            arcs.push(value);
            value = 0;
        }
    }
    let first = *arcs.first()?;
    let top = (first / 40).min(2);
    let mut out = format!("{top}.{}", first - top * 40);
    for arc in &arcs[1..] {
        let _ = write!(out, ".{arc}");
    }
    Some(out)
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
    depth: usize,
}

impl<'a> Reader<'a> {
    fn word(&mut self) -> Option<u32> {
        let v = u32::from_be_bytes(self.bytes.get(self.at..self.at + 4)?.try_into().ok()?);
        self.at += 4;
        Some(v)
    }

    /// Length-prefixed bytes padded to four.
    fn data(&mut self) -> Option<&'a [u8]> {
        let n = self.word()? as usize;
        let data = self.bytes.get(self.at..self.at.checked_add(n)?)?;
        self.at += n.next_multiple_of(4);
        Some(data)
    }

    fn string(&mut self) -> Option<String> {
        Some(String::from_utf8_lossy(self.data()?).into_owned())
    }

    fn rule(&mut self) -> Option<Match> {
        let op = self.word()?;
        Some(match op {
            0 => Match::Exists,
            14 => Match::Absent,
            1 => Match::Equals(self.string()?),
            2 => Match::Contains(self.string()?),
            3 => Match::BeginsWith(self.string()?),
            4 => Match::EndsWith(self.string()?),
            5 => Match::Less(self.string()?),
            6 => Match::Greater(self.string()?),
            7 => Match::LessOrEqual(self.string()?),
            8 => Match::GreaterOrEqual(self.string()?),
            _ => return None,
        })
    }

    /// `None` for damaged input or an operation this cannot decide.
    fn expr(&mut self) -> Option<Expr> {
        self.depth += 1;
        if self.depth > 64 {
            return None;
        }
        let expr = match self.word()? {
            0 => Expr::False,
            1 => Expr::True,
            2 => Expr::Identifier(self.string()?),
            3 => Expr::AppleAnchor,
            4 => Expr::AnchorHash(self.word()? as i32, self.data()?.to_vec()),
            5 => {
                let key = self.string()?;
                Expr::Info(key, Match::Equals(self.string()?))
            }
            6 => Expr::And(Box::new(self.expr()?), Box::new(self.expr()?)),
            7 => Expr::Or(Box::new(self.expr()?), Box::new(self.expr()?)),
            8 => Expr::CdHash(self.data()?.to_vec()),
            9 => Expr::Not(Box::new(self.expr()?)),
            10 => Expr::Info(self.string()?, self.rule()?),
            11 => {
                let slot = self.word()? as i32;
                Expr::CertificateField(slot, self.string()?, self.rule()?)
            }
            12 => Expr::Trusted(self.word()? as i32),
            13 => Expr::AllTrusted,
            14 => {
                let slot = self.word()? as i32;
                let oid = oid_dotted(self.data()?)?;
                Expr::CertificateExtension(slot, oid, self.rule()?)
            }
            15 => Expr::AppleGenericAnchor,
            16 => Expr::Entitlement(self.string()?, self.rule()?),
            _ => return None,
        };
        self.depth -= 1;
        Some(expr)
    }
}

/// Reads one binary requirement blob.
pub fn decode(blob: &[u8]) -> Option<Expr> {
    let mut reader = Reader { bytes: blob, at: 0, depth: 0 };
    let (magic, length, kind) = (reader.word()?, reader.word()? as usize, reader.word()?);
    if magic != MAGIC_REQUIREMENT || kind != 1 || length != blob.len() {
        return None;
    }
    let expr = reader.expr()?;
    (reader.at == blob.len()).then_some(expr)
}

/// The designated requirement among the requirements embedded in a signature.
pub fn designated(set: &[u8]) -> Option<&[u8]> {
    let word = |at: usize| Some(u32::from_be_bytes(set.get(at..at + 4)?.try_into().ok()?));
    if word(0)? != MAGIC_REQUIREMENT_SET {
        return None;
    }
    let index = (0..word(8)?.min(16) as usize).find(|i| word(12 + i * 8) == Some(DESIGNATED_REQUIREMENT))?;
    let at = word(16 + index * 8)? as usize;
    set.get(at..at.checked_add(word(at + 4)? as usize)?)
}

fn write_word(out: &mut Vec<u8>, v: u32) {
    out.extend(v.to_be_bytes());
}

fn write_data(out: &mut Vec<u8>, data: &[u8]) {
    write_word(out, data.len() as u32);
    out.extend_from_slice(data);
    out.resize(out.len().next_multiple_of(4), 0);
}

fn write_rule(out: &mut Vec<u8>, rule: &Match) {
    let (op, value) = match rule {
        Match::Exists => (0, None),
        Match::Absent => (14, None),
        Match::Equals(v) => (1, Some(v)),
        Match::Contains(v) => (2, Some(v)),
        Match::BeginsWith(v) => (3, Some(v)),
        Match::EndsWith(v) => (4, Some(v)),
        Match::Less(v) => (5, Some(v)),
        Match::Greater(v) => (6, Some(v)),
        Match::LessOrEqual(v) => (7, Some(v)),
        Match::GreaterOrEqual(v) => (8, Some(v)),
    };
    write_word(out, op);
    if let Some(v) = value {
        write_data(out, v.as_bytes());
    }
}

fn write_expr(out: &mut Vec<u8>, expr: &Expr) -> Option<()> {
    let head = |out: &mut Vec<u8>, op: u32| write_word(out, op);
    match expr {
        Expr::False => head(out, 0),
        Expr::True => head(out, 1),
        Expr::Identifier(id) => {
            head(out, 2);
            write_data(out, id.as_bytes());
        }
        Expr::AppleAnchor => head(out, 3),
        Expr::AnchorHash(slot, h) => {
            head(out, 4);
            write_word(out, *slot as u32);
            write_data(out, h);
        }
        Expr::And(a, b) | Expr::Or(a, b) => {
            head(out, if matches!(expr, Expr::And(..)) { 6 } else { 7 });
            write_expr(out, a)?;
            write_expr(out, b)?;
        }
        Expr::CdHash(h) => {
            head(out, 8);
            write_data(out, h);
        }
        Expr::Not(a) => {
            head(out, 9);
            write_expr(out, a)?;
        }
        Expr::Info(key, rule) => {
            head(out, 10);
            write_data(out, key.as_bytes());
            write_rule(out, rule);
        }
        Expr::CertificateField(slot, field, rule) => {
            head(out, 11);
            write_word(out, *slot as u32);
            write_data(out, field.as_bytes());
            write_rule(out, rule);
        }
        Expr::Trusted(slot) => {
            head(out, 12);
            write_word(out, *slot as u32);
        }
        Expr::AllTrusted => head(out, 13),
        Expr::CertificateExtension(slot, oid, rule) => {
            head(out, 14);
            write_word(out, *slot as u32);
            write_data(out, &oid_bytes(oid)?);
            write_rule(out, rule);
        }
        Expr::AppleGenericAnchor => head(out, 15),
        Expr::Entitlement(key, rule) => {
            head(out, 16);
            write_data(out, key.as_bytes());
            write_rule(out, rule);
        }
    }
    Some(())
}

/// The binary blob of an expression.
pub fn encode(expr: &Expr) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    for word in [MAGIC_REQUIREMENT, 0, 1] {
        write_word(&mut out, word);
    }
    write_expr(&mut out, expr)?;
    let length = out.len() as u32;
    out[4..8].copy_from_slice(&length.to_be_bytes());
    Some(out)
}

/// The requirement that describes `code` itself when its signature embeds none.
pub fn designated_for(code: &CodeInfo) -> Option<Expr> {
    let identifier = Box::new(Expr::Identifier(code.identifier.clone()));
    if code.apple_anchored {
        let team = code.team.clone()?;
        let leaf = Expr::CertificateField(0, "subject.OU".into(), Match::Equals(team));
        return Some(Expr::And(identifier, Box::new(Expr::And(Box::new(Expr::AppleGenericAnchor), Box::new(leaf)))));
    }
    if let Some(root) = code.certificates.last() {
        let anchor = Expr::AnchorHash(-1, Hash::Sha1.digest(root));
        return Some(Expr::And(identifier, Box::new(anchor)));
    }
    Some(Expr::CdHash(code.cdhashes.first()?.to_vec()))
}
