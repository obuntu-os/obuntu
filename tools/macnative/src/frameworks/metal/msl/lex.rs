//! Tokens and the C preprocessor for Metal Shading Language source.

use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    Ident(String),
    Int(u64, String),
    Float(f64, String),
    Char(u64),
    Str(String),
    Punct(&'static str),
    /// Preprocessor-only: `#`, `##`, and unparsed pp-numbers inside macro bodies.
    Hash,
    HashHash,
    PpNum(String),
    Eof,
}

#[derive(Clone, Debug)]
pub struct Token {
    pub t: Tok,
    pub line: u32,
    /// Whitespace precedes the token (needed for function-like macro detection).
    pub space: bool,
    /// Names this token may not expand (macro recursion guard).
    pub hide: Option<std::rc::Rc<HashSet<String>>>,
}

impl Token {
    pub fn is(&self, p: &str) -> bool {
        matches!(&self.t, Tok::Punct(x) if *x == p)
    }
    pub fn ident(&self) -> Option<&str> {
        match &self.t {
            Tok::Ident(s) => Some(s),
            _ => None,
        }
    }
}

const PUNCTS: &[&str] = &[
    "<<=", ">>=", "...", "->*", "<=>", "::", "->", "++", "--", "<<", ">>", "<=", ">=", "==", "!=", "&&", "||", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", ".*",
    "{", "}", "[", "]", "(", ")", ";", ":", ",", ".", "?", "~", "!", "+", "-", "*", "/", "%", "^", "&", "|", "=", "<", ">",
];

fn punct(s: &str) -> Option<&'static str> {
    PUNCTS.iter().copied().find(|p| s.starts_with(p))
}

/// Split one logical source into lines of tokens, honouring line splices and comments.
pub fn lex(src: &str) -> Result<Vec<Vec<Token>>, String> {
    // Phase 2: remove backslash-newline.
    let mut text = String::with_capacity(src.len());
    let mut line_map = Vec::new();
    let mut line = 1u32;
    let b = src.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && (i + 1 < b.len() && (b[i + 1] == b'\n' || (b[i + 1] == b'\r' && i + 2 < b.len() && b[i + 2] == b'\n'))) {
            i += if b[i + 1] == b'\r' { 3 } else { 2 };
            line += 1;
            continue;
        }
        if b[i] == b'\n' {
            line_map.push(line);
            line += 1;
        }
        text.push(b[i] as char);
        i += 1;
    }
    line_map.push(line);
    let chars: Vec<u8> = text.into_bytes();
    let mut lines: Vec<Vec<Token>> = Vec::new();
    let mut cur: Vec<Token> = Vec::new();
    let mut phys = 0usize;
    let mut i = 0usize;
    let mut space = false;
    while i < chars.len() {
        let c = chars[i];
        if c == b'\n' {
            lines.push(std::mem::take(&mut cur));
            phys += 1;
            i += 1;
            space = false;
            continue;
        }
        if c == b' ' || c == b'\t' || c == b'\r' || c == 0x0c || c == 0x0b {
            space = true;
            i += 1;
            continue;
        }
        if c == b'/' && i + 1 < chars.len() && chars[i + 1] == b'/' {
            while i < chars.len() && chars[i] != b'\n' {
                i += 1;
            }
            space = true;
            continue;
        }
        if c == b'/' && i + 1 < chars.len() && chars[i + 1] == b'*' {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == b'*' && chars[i + 1] == b'/') {
                if chars[i] == b'\n' {
                    // A comment spanning lines keeps the directive structure of the first line.
                    phys += 1;
                }
                i += 1;
            }
            i += 2;
            space = true;
            continue;
        }
        let ln = *line_map.get(phys).unwrap_or(&0);
        let start = i;
        let t = if c.is_ascii_alphabetic() || c == b'_' || c == b'$' {
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == b'_' || chars[i] == b'$') {
                i += 1;
            }
            Tok::Ident(String::from_utf8_lossy(&chars[start..i]).into_owned())
        } else if c.is_ascii_digit() || (c == b'.' && i + 1 < chars.len() && chars[i + 1].is_ascii_digit()) {
            // pp-number
            i += 1;
            while i < chars.len() {
                let d = chars[i];
                if d.is_ascii_alphanumeric() || d == b'.' || d == b'_' || d == b'\'' {
                    i += 1;
                } else if (d == b'+' || d == b'-') && matches!(chars[i - 1], b'e' | b'E' | b'p' | b'P') && !(chars[start] == b'0' && i > start + 1 && matches!(chars[start + 1], b'x' | b'X') && matches!(chars[i - 1], b'e' | b'E')) {
                    i += 1;
                } else {
                    break;
                }
            }
            Tok::PpNum(String::from_utf8_lossy(&chars[start..i]).into_owned())
        } else if c == b'\'' {
            i += 1;
            let mut v = 0u64;
            while i < chars.len() && chars[i] != b'\'' {
                let (ch, n) = escape(&chars[i..]);
                v = (v << 8) | ch as u64;
                i += n;
            }
            i += 1;
            Tok::Char(v)
        } else if c == b'"' {
            i += 1;
            let mut s = String::new();
            while i < chars.len() && chars[i] != b'"' {
                let (ch, n) = escape(&chars[i..]);
                s.push(ch as char);
                i += n;
            }
            i += 1;
            Tok::Str(s)
        } else if c == b'#' {
            if i + 1 < chars.len() && chars[i + 1] == b'#' {
                i += 2;
                Tok::HashHash
            } else {
                i += 1;
                Tok::Hash
            }
        } else {
            let rest = std::str::from_utf8(&chars[i..(i + 4).min(chars.len())]).unwrap_or_else(|_| std::str::from_utf8(&chars[i..i + 1]).unwrap_or(""));
            match punct(rest) {
                Some(p) => {
                    i += p.len();
                    Tok::Punct(p)
                }
                None => {
                    i += 1;
                    if c >= 0x80 {
                        continue;
                    }
                    return Err(format!("line {ln}: unexpected character {:?}", c as char));
                }
            }
        };
        cur.push(Token { t, line: ln, space, hide: None });
        space = false;
    }
    lines.push(cur);
    Ok(lines)
}

fn escape(s: &[u8]) -> (u8, usize) {
    if s[0] != b'\\' || s.len() < 2 {
        return (s[0], 1);
    }
    match s[1] {
        b'n' => (b'\n', 2),
        b't' => (b'\t', 2),
        b'r' => (b'\r', 2),
        b'0'..=b'7' => {
            let mut v = 0u32;
            let mut n = 1;
            while n < 4 && n < s.len() && (b'0'..=b'7').contains(&s[n]) {
                v = v * 8 + (s[n] - b'0') as u32;
                n += 1;
            }
            (v as u8, n)
        }
        b'x' => {
            let mut v = 0u32;
            let mut n = 2;
            while n < s.len() && s[n].is_ascii_hexdigit() {
                v = v * 16 + (s[n] as char).to_digit(16).unwrap();
                n += 1;
            }
            (v as u8, n)
        }
        other => (other, 2),
    }
}

/// Parse a pp-number into an integer or floating literal with its suffix.
pub fn number(s: &str) -> Result<Tok, String> {
    let t: String = s.chars().filter(|c| *c != '\'').collect();
    let lower = t.to_ascii_lowercase();
    let is_hex = lower.starts_with("0x");
    let is_float = if is_hex { lower.contains('p') || lower.contains('.') } else { lower.contains('.') || lower.contains('e') || ((lower.ends_with('f') || lower.ends_with('h')) && !is_hex) };
    if is_float {
        let mut body = lower.as_str();
        let mut suffix = String::new();
        while let Some(c) = body.chars().last() {
            if matches!(c, 'f' | 'h' | 'l') && !(is_hex && c == 'f' && !body.contains('p')) {
                suffix.insert(0, c);
                body = &body[..body.len() - 1];
            } else {
                break;
            }
        }
        let v = if is_hex { hex_float(body)? } else { body.parse::<f64>().map_err(|_| format!("bad float literal {s}"))? };
        return Ok(Tok::Float(v, suffix));
    }
    let mut body = lower.as_str();
    let mut suffix = String::new();
    while let Some(c) = body.chars().last() {
        if matches!(c, 'u' | 'l') {
            suffix.insert(0, c);
            body = &body[..body.len() - 1];
        } else {
            break;
        }
    }
    let v = if let Some(h) = body.strip_prefix("0x") {
        u64::from_str_radix(h, 16)
    } else if let Some(b2) = body.strip_prefix("0b") {
        u64::from_str_radix(b2, 2)
    } else if body.len() > 1 && body.starts_with('0') {
        u64::from_str_radix(&body[1..], 8)
    } else {
        body.parse::<u64>()
    }
    .map_err(|_| format!("bad integer literal {s}"))?;
    Ok(Tok::Int(v, suffix))
}

fn hex_float(s: &str) -> Result<f64, String> {
    let s = s.trim_start_matches("0x");
    let (mant, exp) = match s.find('p') {
        Some(p) => (&s[..p], s[p + 1..].parse::<i32>().map_err(|_| "bad hex float")?),
        None => (s, 0),
    };
    let (ip, fp) = match mant.find('.') {
        Some(d) => (&mant[..d], &mant[d + 1..]),
        None => (mant, ""),
    };
    let mut v = 0f64;
    for c in ip.chars() {
        v = v * 16.0 + c.to_digit(16).ok_or("bad hex float")? as f64;
    }
    let mut scale = 1.0 / 16.0;
    for c in fp.chars() {
        v += c.to_digit(16).ok_or("bad hex float")? as f64 * scale;
        scale /= 16.0;
    }
    Ok(v * 2f64.powi(exp))
}

// ---------------------------------------------------------------- preprocessor

#[derive(Clone)]
struct Macro {
    params: Option<Vec<String>>,
    variadic: bool,
    body: Vec<Token>,
}

pub struct Pp {
    macros: HashMap<String, Macro>,
    pub pragmas: Vec<String>,
}

impl Pp {
    pub fn new(defines: &[(String, String)]) -> Pp {
        let mut pp = Pp { macros: HashMap::new(), pragmas: Vec::new() };
        for (k, v) in defines {
            let body = lex(v).map(|l| l.into_iter().flatten().collect()).unwrap_or_default();
            pp.macros.insert(k.clone(), Macro { params: None, variadic: false, body });
        }
        pp
    }

    pub fn define(&mut self, name: &str, value: &str) {
        let body = lex(value).map(|l| l.into_iter().flatten().collect()).unwrap_or_default();
        self.macros.insert(name.to_string(), Macro { params: None, variadic: false, body });
    }

    /// Run the preprocessor over `src`; returns the token stream for the parser.
    pub fn run(&mut self, src: &str) -> Result<Vec<Token>, String> {
        let lines = lex(src)?;
        let mut out = Vec::new();
        // (active, taken, else_seen)
        let mut stack: Vec<(bool, bool)> = Vec::new();
        let mut pending: Vec<Token> = Vec::new();
        let active = |s: &Vec<(bool, bool)>| s.iter().all(|(a, _)| *a);
        let mut li = 0;
        while li < lines.len() {
            let line = &lines[li];
            li += 1;
            if !line.is_empty() && matches!(line[0].t, Tok::Hash) {
                let ln = line[0].line;
                let dir = line.get(1).and_then(|t| t.ident()).unwrap_or("").to_string();
                let rest = if line.len() > 2 { &line[2..] } else { &[][..] };
                match dir.as_str() {
                    "if" | "ifdef" | "ifndef" => {
                        if !active(&stack) {
                            stack.push((false, true));
                            continue;
                        }
                        let v = match dir.as_str() {
                            "ifdef" => rest.first().and_then(|t| t.ident()).map(|n| self.macros.contains_key(n)).unwrap_or(false),
                            "ifndef" => !rest.first().and_then(|t| t.ident()).map(|n| self.macros.contains_key(n)).unwrap_or(false),
                            _ => self.eval_if(rest, ln)?,
                        };
                        stack.push((v, v));
                    }
                    "elif" | "elifdef" | "elifndef" => {
                        let Some(top) = stack.pop() else { return Err(format!("line {ln}: #elif without #if")) };
                        if top.1 || !active(&stack) {
                            stack.push((false, true));
                        } else {
                            let v = match dir.as_str() {
                                "elifdef" => rest.first().and_then(|t| t.ident()).map(|n| self.macros.contains_key(n)).unwrap_or(false),
                                "elifndef" => !rest.first().and_then(|t| t.ident()).map(|n| self.macros.contains_key(n)).unwrap_or(false),
                                _ => self.eval_if(rest, ln)?,
                            };
                            stack.push((v, v));
                        }
                    }
                    "else" => {
                        let Some(top) = stack.pop() else { return Err(format!("line {ln}: #else without #if")) };
                        stack.push((!top.1 && active(&stack), true));
                    }
                    "endif" => {
                        if stack.pop().is_none() {
                            return Err(format!("line {ln}: #endif without #if"));
                        }
                    }
                    _ if !active(&stack) => {}
                    "define" => self.define_tokens(rest, ln)?,
                    "undef" => {
                        if let Some(n) = rest.first().and_then(|t| t.ident()) {
                            self.macros.remove(n);
                        }
                    }
                    "include" | "import" => {
                        // Metal standard headers are built in; user headers cannot be found by
                        // newLibraryWithSource (no include path), matching Apple's compiler.
                        let name: String = rest.iter().map(|t| match &t.t {
                            Tok::Str(s) => s.clone(),
                            Tok::Ident(s) => s.clone(),
                            Tok::Punct(p) => p.to_string(),
                            _ => String::new(),
                        }).collect();
                        let n = name.trim_matches(|c| c == '<' || c == '>');
                        if !(n.starts_with("metal") || n.starts_with("simd/") || n == "simd" || n.starts_with("std") || n.starts_with("TargetConditionals")) {
                            return Err(format!("line {ln}: '{n}' file not found"));
                        }
                    }
                    "pragma" => {
                        let s: Vec<String> = rest.iter().filter_map(|t| t.ident().map(|x| x.to_string())).collect();
                        self.pragmas.push(s.join(" "));
                    }
                    "error" => {
                        let s: Vec<String> = rest.iter().map(tok_text).collect();
                        return Err(format!("line {ln}: #error {}", s.join(" ")));
                    }
                    "warning" | "line" | "ident" | "" => {}
                    other => return Err(format!("line {ln}: unknown directive #{other}")),
                }
                continue;
            }
            if !active(&stack) {
                continue;
            }
            pending.extend(line.iter().cloned());
            // Function-like macro invocations can span lines: expand once parentheses balance.
            if !self.needs_more(&pending) || li >= lines.len() || lines[li].first().map(|t| matches!(t.t, Tok::Hash)).unwrap_or(false) {
                let toks = std::mem::take(&mut pending);
                out.extend(self.expand(toks, 0)?);
            }
        }
        if !pending.is_empty() {
            let toks = std::mem::take(&mut pending);
            out.extend(self.expand(toks, 0)?);
        }
        if !stack.is_empty() {
            return Err("unterminated #if".into());
        }
        for tok in &mut out {
            if let Tok::PpNum(s) = &tok.t {
                tok.t = number(s)?;
            }
        }
        let last = out.last().map(|t| t.line).unwrap_or(0);
        out.push(Token { t: Tok::Eof, line: last, space: true, hide: None });
        Ok(out)
    }

    fn needs_more(&self, toks: &[Token]) -> bool {
        // Ends with a function-like macro name, or a call to one with unbalanced parentheses.
        let mut depth = 0i32;
        let mut in_call = false;
        for (i, t) in toks.iter().enumerate() {
            if let Some(n) = t.ident() {
                if let Some(m) = self.macros.get(n) {
                    if m.params.is_some() {
                        if i + 1 == toks.len() {
                            return true;
                        }
                        if toks[i + 1].is("(") && depth == 0 {
                            in_call = true;
                        }
                    }
                }
            }
            if t.is("(") {
                depth += 1;
            } else if t.is(")") {
                depth -= 1;
                if depth == 0 {
                    in_call = false;
                }
            }
        }
        in_call && depth > 0
    }

    fn define_tokens(&mut self, rest: &[Token], ln: u32) -> Result<(), String> {
        let Some(name) = rest.first().and_then(|t| t.ident()) else { return Err(format!("line {ln}: #define needs a name")) };
        let name = name.to_string();
        let mut i = 1;
        let mut params = None;
        let mut variadic = false;
        if rest.len() > 1 && rest[1].is("(") && !rest[1].space {
            let mut ps = Vec::new();
            i = 2;
            while i < rest.len() && !rest[i].is(")") {
                match &rest[i].t {
                    Tok::Ident(p) => ps.push(p.clone()),
                    Tok::Punct("...") => {
                        variadic = true;
                        ps.push("__VA_ARGS__".into());
                    }
                    Tok::Punct(",") => {}
                    _ => return Err(format!("line {ln}: bad macro parameter list")),
                }
                i += 1;
            }
            i += 1;
            params = Some(ps);
        }
        let body = rest.get(i..).map(|s| s.to_vec()).unwrap_or_default();
        self.macros.insert(name, Macro { params, variadic, body });
        Ok(())
    }

    fn eval_if(&mut self, toks: &[Token], ln: u32) -> Result<bool, String> {
        // Resolve defined(X) before expansion.
        let mut pre = Vec::new();
        let mut i = 0;
        while i < toks.len() {
            if toks[i].ident() == Some("defined") {
                let (name, n) = if toks.get(i + 1).map(|t| t.is("(")).unwrap_or(false) {
                    (toks.get(i + 2).and_then(|t| t.ident()).unwrap_or("").to_string(), 4)
                } else {
                    (toks.get(i + 1).and_then(|t| t.ident()).unwrap_or("").to_string(), 2)
                };
                let v = self.macros.contains_key(&name) as u64;
                pre.push(Token { t: Tok::Int(v, String::new()), line: ln, space: true, hide: None });
                i += n;
                continue;
            }
            if toks[i].ident() == Some("__has_feature") || toks[i].ident() == Some("__has_extension") || toks[i].ident() == Some("__has_include") || toks[i].ident() == Some("__has_attribute") || toks[i].ident() == Some("__has_builtin") {
                let mut j = i + 1;
                let mut depth = 0;
                let mut arg = String::new();
                while j < toks.len() {
                    if toks[j].is("(") {
                        depth += 1;
                    } else if toks[j].is(")") {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    } else {
                        arg.push_str(&tok_text(&toks[j]));
                    }
                    j += 1;
                }
                let v = match toks[i].ident() {
                    Some("__has_include") => arg.contains("metal"),
                    Some("__has_builtin") => arg.starts_with("__metal") || arg.starts_with("__builtin"),
                    _ => false,
                };
                pre.push(Token { t: Tok::Int(v as u64, String::new()), line: ln, space: true, hide: None });
                i = j + 1;
                continue;
            }
            pre.push(toks[i].clone());
            i += 1;
        }
        let ex = self.expand(pre, 0)?;
        let mut p = 0;
        let v = cexpr(&ex, &mut p, 0).map_err(|e| format!("line {ln}: #if: {e}"))?;
        Ok(v != 0)
    }

    fn expand(&self, toks: Vec<Token>, depth: u32) -> Result<Vec<Token>, String> {
        if depth > 64 {
            return Err("macro expansion too deep".into());
        }
        let mut out = Vec::with_capacity(toks.len());
        let mut input: Vec<Token> = toks;
        input.reverse();
        let mut steps = 0usize;
        while let Some(t) = input.pop() {
            steps += 1;
            if steps > 4_000_000 {
                return Err("macro expansion does not terminate".into());
            }
            let Some(name) = t.ident() else {
                out.push(t);
                continue;
            };
            if t.hide.as_ref().map(|h| h.contains(name)).unwrap_or(false) {
                out.push(t);
                continue;
            }
            match name {
                "__LINE__" => {
                    out.push(Token { t: Tok::Int(t.line as u64, String::new()), ..t.clone() });
                    continue;
                }
                "__FILE__" => {
                    out.push(Token { t: Tok::Str("program_source".into()), ..t.clone() });
                    continue;
                }
                _ => {}
            }
            let Some(m) = self.macros.get(name) else {
                out.push(t);
                continue;
            };
            let mut hide: HashSet<String> = t.hide.as_ref().map(|h| (**h).clone()).unwrap_or_default();
            hide.insert(name.to_string());
            let hide = std::rc::Rc::new(hide);
            let body = match &m.params {
                None => {
                    let body: Vec<Token> = m.body.iter().map(|b| {
                        let mut b = b.clone();
                        b.line = t.line;
                        b
                    }).collect();
                    paste(body)?
                }
                Some(params) => {
                    if !input.last().map(|n| n.is("(")).unwrap_or(false) {
                        out.push(t);
                        continue;
                    }
                    input.pop();
                    let mut args: Vec<Vec<Token>> = vec![Vec::new()];
                    let mut depth_p = 1;
                    loop {
                        let Some(a) = input.pop() else {
                            return Err(format!("line {}: unterminated call to macro {name}", t.line));
                        };
                        if a.is("(") {
                            depth_p += 1;
                        } else if a.is(")") {
                            depth_p -= 1;
                            if depth_p == 0 {
                                break;
                            }
                        } else if a.is(",") && depth_p == 1 && !(m.variadic && args.len() == params.len()) {
                            args.push(Vec::new());
                            continue;
                        }
                        args.last_mut().unwrap().push(a);
                    }
                    if params.is_empty() && args.len() == 1 && args[0].is_empty() {
                        args.clear();
                    }
                    if m.variadic && args.len() == params.len() - 1 {
                        args.push(Vec::new());
                    }
                    if args.len() != params.len() {
                        return Err(format!("line {}: macro {name} expects {} arguments, got {}", t.line, params.len(), args.len()));
                    }
                    let mut expanded_args = Vec::new();
                    for a in &args {
                        expanded_args.push(self.expand(a.clone(), depth + 1)?);
                    }
                    let mut body = Vec::new();
                    let mb = &m.body;
                    let mut k = 0;
                    while k < mb.len() {
                        let bt = &mb[k];
                        if matches!(bt.t, Tok::Hash) {
                            if let Some(pn) = mb.get(k + 1).and_then(|x| x.ident()) {
                                if let Some(pi) = params.iter().position(|p| p == pn) {
                                    let s: Vec<String> = args[pi].iter().enumerate().map(|(n, x)| if n > 0 && x.space { format!(" {}", tok_text(x)) } else { tok_text(x) }).collect();
                                    body.push(Token { t: Tok::Str(s.concat()), line: t.line, space: bt.space, hide: None });
                                    k += 2;
                                    continue;
                                }
                            }
                        }
                        if let Some(pn) = bt.ident() {
                            if let Some(pi) = params.iter().position(|p| p == pn) {
                                let next_paste = mb.get(k + 1).map(|x| matches!(x.t, Tok::HashHash)).unwrap_or(false);
                                let prev_paste = k > 0 && matches!(mb[k - 1].t, Tok::HashHash);
                                let src = if next_paste || prev_paste { &args[pi] } else { &expanded_args[pi] };
                                if src.is_empty() && (next_paste || prev_paste) {
                                    body.push(Token { t: Tok::Ident(String::new()), line: t.line, space: bt.space, hide: None });
                                }
                                for (n, x) in src.iter().enumerate() {
                                    let mut x = x.clone();
                                    x.line = t.line;
                                    if n == 0 {
                                        x.space = bt.space;
                                    }
                                    body.push(x);
                                }
                                k += 1;
                                continue;
                            }
                        }
                        let mut b = bt.clone();
                        b.line = t.line;
                        body.push(b);
                        k += 1;
                    }
                    paste(body)?.into_iter().filter(|x| !matches!(&x.t, Tok::Ident(s) if s.is_empty())).collect()
                }
            };
            let mut body: Vec<Token> = body.into_iter().map(|mut x| {
                x.hide = Some(merge_hide(&x.hide, &hide));
                x
            }).collect();
            if let Some(f) = body.first_mut() {
                f.space = t.space;
            }
            body.reverse();
            input.extend(body);
        }
        Ok(out)
    }
}

fn merge_hide(a: &Option<std::rc::Rc<HashSet<String>>>, b: &std::rc::Rc<HashSet<String>>) -> std::rc::Rc<HashSet<String>> {
    match a {
        None => b.clone(),
        Some(a) => {
            let mut s = (**a).clone();
            s.extend(b.iter().cloned());
            std::rc::Rc::new(s)
        }
    }
}

fn paste(body: Vec<Token>) -> Result<Vec<Token>, String> {
    if !body.iter().any(|t| matches!(t.t, Tok::HashHash)) {
        return Ok(body);
    }
    let mut out: Vec<Token> = Vec::new();
    let mut i = 0;
    while i < body.len() {
        if matches!(body[i].t, Tok::HashHash) && !out.is_empty() && i + 1 < body.len() {
            let l = out.pop().unwrap();
            let r = &body[i + 1];
            let s = format!("{}{}", tok_text(&l), tok_text(r));
            let mut lexed = lex(&s)?.into_iter().flatten().collect::<Vec<_>>();
            if lexed.is_empty() {
                // Pasting two placemarkers.
            } else {
                for t in lexed.iter_mut() {
                    t.line = l.line;
                    t.space = false;
                    t.hide = l.hide.clone();
                }
                lexed[0].space = l.space;
                out.extend(lexed);
            }
            i += 2;
            continue;
        }
        out.push(body[i].clone());
        i += 1;
    }
    Ok(out)
}

pub fn tok_text(t: &Token) -> String {
    match &t.t {
        Tok::Ident(s) => s.clone(),
        Tok::Int(v, s) => format!("{v}{s}"),
        Tok::Float(v, s) => {
            let mut x = format!("{v:?}");
            if !x.contains('.') && !x.contains('e') {
                x.push_str(".0");
            }
            format!("{x}{s}")
        }
        Tok::Char(c) => format!("'\\x{c:x}'"),
        Tok::Str(s) => format!("{s:?}"),
        Tok::Punct(p) => p.to_string(),
        Tok::Hash => "#".into(),
        Tok::HashHash => "##".into(),
        Tok::PpNum(s) => s.clone(),
        Tok::Eof => String::new(),
    }
}

/// Integer constant expression for #if.
fn cexpr(t: &[Token], p: &mut usize, min_prec: u32) -> Result<i64, String> {
    let mut lhs = cunary(t, p)?;
    loop {
        let Some(tok) = t.get(*p) else { break };
        let Tok::Punct(op) = &tok.t else { break };
        let prec = match *op {
            "*" | "/" | "%" => 10,
            "+" | "-" => 9,
            "<<" | ">>" => 8,
            "<" | ">" | "<=" | ">=" => 7,
            "==" | "!=" => 6,
            "&" => 5,
            "^" => 4,
            "|" => 3,
            "&&" => 2,
            "||" => 1,
            "?" => 0,
            _ => break,
        };
        if prec < min_prec || (prec == 0 && min_prec > 0) {
            break;
        }
        *p += 1;
        if *op == "?" {
            let a = cexpr(t, p, 0)?;
            if !t.get(*p).map(|x| x.is(":")).unwrap_or(false) {
                return Err("expected ':'".into());
            }
            *p += 1;
            let b = cexpr(t, p, 0)?;
            lhs = if lhs != 0 { a } else { b };
            continue;
        }
        let rhs = cexpr(t, p, prec + 1)?;
        lhs = match *op {
            "*" => lhs.wrapping_mul(rhs),
            "/" => if rhs == 0 { return Err("division by zero".into()) } else { lhs / rhs },
            "%" => if rhs == 0 { return Err("division by zero".into()) } else { lhs % rhs },
            "+" => lhs.wrapping_add(rhs),
            "-" => lhs.wrapping_sub(rhs),
            "<<" => lhs.wrapping_shl(rhs as u32),
            ">>" => lhs.wrapping_shr(rhs as u32),
            "<" => (lhs < rhs) as i64,
            ">" => (lhs > rhs) as i64,
            "<=" => (lhs <= rhs) as i64,
            ">=" => (lhs >= rhs) as i64,
            "==" => (lhs == rhs) as i64,
            "!=" => (lhs != rhs) as i64,
            "&" => lhs & rhs,
            "^" => lhs ^ rhs,
            "|" => lhs | rhs,
            "&&" => (lhs != 0 && rhs != 0) as i64,
            "||" => (lhs != 0 || rhs != 0) as i64,
            _ => unreachable!(),
        };
    }
    Ok(lhs)
}

fn cunary(t: &[Token], p: &mut usize) -> Result<i64, String> {
    let Some(tok) = t.get(*p) else { return Err("unexpected end of expression".into()) };
    *p += 1;
    match &tok.t {
        Tok::Int(v, _) => Ok(*v as i64),
        Tok::PpNum(s) => match number(s)? {
            Tok::Int(v, _) => Ok(v as i64),
            other => Err(format!("unexpected {other:?}")),
        },
        Tok::Char(v) => Ok(*v as i64),
        Tok::Ident(s) => Ok(if s == "true" { 1 } else { 0 }),
        Tok::Punct("(") => {
            let v = cexpr(t, p, 0)?;
            if !t.get(*p).map(|x| x.is(")")).unwrap_or(false) {
                return Err("expected ')'".into());
            }
            *p += 1;
            Ok(v)
        }
        Tok::Punct("!") => Ok((cunary(t, p)? == 0) as i64),
        Tok::Punct("-") => Ok(cunary(t, p)?.wrapping_neg()),
        Tok::Punct("+") => cunary(t, p),
        Tok::Punct("~") => Ok(!cunary(t, p)?),
        other => Err(format!("unexpected {other:?}")),
    }
}
