//! Pure-Rust Swift `_StringProcessing` (`Regex`, `Regex.Match`, `AnyRegexOutput`,
//! `String`/`Collection`/`RangeReplaceableCollection` search/split/trim/replace)
//! and `RegexBuilder` (`Capture`, `TryCapture`, `One`, `OneOrMore`, `ZeroOrMore`,
//! `CharacterClass`, `Reference`, `RegexComponentBuilder`, `_RegexFactory`) engine.

#![allow(non_snake_case, dead_code)]

use super::abi::{self, rd64, wr64};
use super::{heap, metadata, stdlib, swiftui_ext};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

// ---------------------------------------------------------------- Pure-Rust Regex AST & Backtracking Engine

#[derive(Clone, Debug)]
enum Expr {
    Empty,
    Any,
    Lit(char),
    Class { ranges: Vec<(char, char)>, chars: Vec<char>, negated: bool },
    AnchorStart,
    AnchorEnd,
    Seq(Vec<Expr>),
    Alt(Vec<Expr>),
    Rep { inner: Box<Expr>, min: usize, max: Option<usize>, lazy: bool },
    Group { index: usize, name: Option<String>, inner: Box<Expr> },
}

#[derive(Clone, Debug)]
struct CompiledRegex {
    expr: Expr,
    num_groups: usize,
    group_names: HashMap<String, usize>,
    case_insensitive: bool,
}

#[derive(Clone, Debug)]
struct MatchResult {
    start: usize, // byte offset in subject
    end: usize,   // byte offset in subject
    groups: Vec<Option<(usize, usize)>>,
    group_names: HashMap<String, usize>,
}

struct Parser<'a> {
    chars: Vec<char>,
    pos: usize,
    next_group: usize,
    group_names: HashMap<String, usize>,
    _pat: &'a str,
}

impl<'a> Parser<'a> {
    fn new(pat: &'a str) -> Self {
        Self { chars: pat.chars().collect(), pos: 0, next_group: 1, group_names: HashMap::new(), _pat: pat }
    }
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }
    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += 1;
        Some(c)
    }
    fn parse_alt(&mut self) -> Expr {
        let mut branches = vec![self.parse_seq()];
        while self.peek() == Some('|') {
            self.bump();
            branches.push(self.parse_seq());
        }
        if branches.len() == 1 {
            branches.pop().unwrap()
        } else {
            Expr::Alt(branches)
        }
    }
    fn parse_seq(&mut self) -> Expr {
        let mut items = Vec::new();
        while let Some(c) = self.peek() {
            if c == ')' || c == '|' {
                break;
            }
            items.push(self.parse_quant());
        }
        if items.is_empty() {
            Expr::Empty
        } else if items.len() == 1 {
            items.pop().unwrap()
        } else {
            Expr::Seq(items)
        }
    }
    fn parse_quant(&mut self) -> Expr {
        let mut atom = self.parse_atom();
        loop {
            let (min, max) = match self.peek() {
                Some('*') => {
                    self.bump();
                    (0, None)
                }
                Some('+') => {
                    self.bump();
                    (1, None)
                }
                Some('?') => {
                    self.bump();
                    (0, Some(1))
                }
                Some('{') => {
                    let saved = self.pos;
                    self.bump();
                    if let Some((a, b)) = self.parse_brace_quant() {
                        (a, b)
                    } else {
                        self.pos = saved;
                        break;
                    }
                }
                _ => break,
            };
            let lazy = if self.peek() == Some('?') {
                self.bump();
                true
            } else {
                false
            };
            atom = Expr::Rep { inner: Box::new(atom), min, max, lazy };
        }
        atom
    }
    fn parse_brace_quant(&mut self) -> Option<(usize, Option<usize>)> {
        let a = self.read_uint()?;
        if self.peek() == Some('}') {
            self.bump();
            return Some((a, Some(a)));
        }
        if self.peek() == Some(',') {
            self.bump();
            if self.peek() == Some('}') {
                self.bump();
                return Some((a, None));
            }
            let b = self.read_uint()?;
            if self.peek() == Some('}') {
                self.bump();
                return Some((a, Some(b)));
            }
        }
        None
    }
    fn read_uint(&mut self) -> Option<usize> {
        let start = self.pos;
        let mut v = 0usize;
        while let Some(c) = self.peek() {
            if let Some(d) = c.to_digit(10) {
                self.bump();
                v = v.saturating_mul(10).saturating_add(d as usize);
            } else {
                break;
            }
        }
        if self.pos > start { Some(v) } else { None }
    }
    fn parse_atom(&mut self) -> Expr {
        match self.bump() {
            None => Expr::Empty,
            Some('.') => Expr::Any,
            Some('^') => Expr::AnchorStart,
            Some('$') => Expr::AnchorEnd,
            Some('\\') => self.parse_escape(),
            Some('[') => self.parse_class(),
            Some('(') => {
                if self.peek() == Some('?') {
                    self.bump();
                    if self.peek() == Some(':') {
                        self.bump();
                        let e = self.parse_alt();
                        if self.peek() == Some(')') {
                            self.bump();
                        }
                        return e;
                    }
                    if self.peek() == Some('<') {
                        self.bump();
                        let mut name = String::new();
                        while let Some(c) = self.bump() {
                            if c == '>' {
                                break;
                            }
                            name.push(c);
                        }
                        let idx = self.next_group;
                        self.next_group += 1;
                        self.group_names.insert(name.clone(), idx);
                        let inner = self.parse_alt();
                        if self.peek() == Some(')') {
                            self.bump();
                        }
                        return Expr::Group { index: idx, name: Some(name), inner: Box::new(inner) };
                    }
                    // Inline flags (?i) etc.
                    while let Some(c) = self.peek() {
                        if c == ')' || c == ':' {
                            break;
                        }
                        self.bump();
                    }
                    if self.peek() == Some(':') {
                        self.bump();
                        let e = self.parse_alt();
                        if self.peek() == Some(')') {
                            self.bump();
                        }
                        return e;
                    }
                    if self.peek() == Some(')') {
                        self.bump();
                    }
                    return Expr::Empty;
                }
                let idx = self.next_group;
                self.next_group += 1;
                let inner = self.parse_alt();
                if self.peek() == Some(')') {
                    self.bump();
                }
                Expr::Group { index: idx, name: None, inner: Box::new(inner) }
            }
            Some(c) => Expr::Lit(c),
        }
    }
    fn parse_escape(&mut self) -> Expr {
        match self.bump() {
            None => Expr::Lit('\\'),
            Some('d') => Expr::Class { ranges: vec![('0', '9')], chars: vec![], negated: false },
            Some('D') => Expr::Class { ranges: vec![('0', '9')], chars: vec![], negated: true },
            Some('w') => Expr::Class { ranges: vec![('a', 'z'), ('A', 'Z'), ('0', '9')], chars: vec!['_'], negated: false },
            Some('W') => Expr::Class { ranges: vec![('a', 'z'), ('A', 'Z'), ('0', '9')], chars: vec!['_'], negated: true },
            Some('s') => Expr::Class { ranges: vec![], chars: vec![' ', '\t', '\n', '\r', '\x0c'], negated: false },
            Some('S') => Expr::Class { ranges: vec![], chars: vec![' ', '\t', '\n', '\r', '\x0c'], negated: true },
            Some('n') => Expr::Lit('\n'),
            Some('r') => Expr::Lit('\r'),
            Some('t') => Expr::Lit('\t'),
            Some('b') | Some('B') => Expr::Empty,
            Some(c) => Expr::Lit(c),
        }
    }
    fn parse_class(&mut self) -> Expr {
        let negated = if self.peek() == Some('^') {
            self.bump();
            true
        } else {
            false
        };
        let mut ranges = Vec::new();
        let mut chars = Vec::new();
        while let Some(c) = self.bump() {
            if c == ']' && (!ranges.is_empty() || !chars.is_empty()) {
                break;
            }
            let ch = if c == '\\' {
                match self.bump() {
                    Some('d') => {
                        ranges.push(('0', '9'));
                        continue;
                    }
                    Some('w') => {
                        ranges.extend([('a', 'z'), ('A', 'Z'), ('0', '9')]);
                        chars.push('_');
                        continue;
                    }
                    Some('s') => {
                        chars.extend([' ', '\t', '\n', '\r', '\x0c']);
                        continue;
                    }
                    Some('n') => '\n',
                    Some('r') => '\r',
                    Some('t') => '\t',
                    Some(x) => x,
                    None => '\\',
                }
            } else {
                c
            };
            if self.peek() == Some('-') && self.chars.get(self.pos + 1).copied().is_some_and(|n| n != ']') {
                self.bump();
                if let Some(hi) = self.bump() {
                    ranges.push((ch, hi));
                    continue;
                }
            }
            chars.push(ch);
        }
        Expr::Class { ranges, chars, negated }
    }
}

fn compile_regex(pat: &str, case_insensitive: bool) -> CompiledRegex {
    let mut p = Parser::new(pat);
    let expr = p.parse_alt();
    CompiledRegex { expr, num_groups: p.next_group, group_names: p.group_names, case_insensitive }
}

fn char_eq(a: char, b: char, ci: bool) -> bool {
    if ci { a.to_ascii_lowercase() == b.to_ascii_lowercase() } else { a == b }
}

fn class_match(c: char, ranges: &[(char, char)], chars: &[char], negated: bool, ci: bool) -> bool {
    let hit = chars.iter().any(|&x| char_eq(c, x, ci))
        || ranges.iter().any(|&(lo, hi)| {
            if ci {
                let lc = c.to_ascii_lowercase();
                lc >= lo.to_ascii_lowercase() && lc <= hi.to_ascii_lowercase()
            } else {
                c >= lo && c <= hi
            }
        });
    if negated { !hit } else { hit }
}

fn match_expr(
    e: &Expr,
    s: &str,
    pos: usize,
    ci: bool,
    groups: &mut Vec<Option<(usize, usize)>>,
    steps: &mut usize,
) -> Vec<usize> {
    if *steps > 50_000 {
        return Vec::new();
    }
    *steps += 1;
    match e {
        Expr::Empty => vec![pos],
        Expr::AnchorStart => if pos == 0 { vec![pos] } else { vec![] },
        Expr::AnchorEnd => if pos == s.len() { vec![pos] } else { vec![] },
        Expr::Any => {
            if let Some(ch) = s[pos..].chars().next() {
                if ch != '\n' {
                    return vec![pos + ch.len_utf8()];
                }
            }
            vec![]
        }
        Expr::Lit(want) => {
            if let Some(ch) = s[pos..].chars().next() {
                if char_eq(ch, *want, ci) {
                    return vec![pos + ch.len_utf8()];
                }
            }
            vec![]
        }
        Expr::Class { ranges, chars, negated } => {
            if let Some(ch) = s[pos..].chars().next() {
                if class_match(ch, ranges, chars, *negated, ci) {
                    return vec![pos + ch.len_utf8()];
                }
            }
            vec![]
        }
        Expr::Seq(items) => {
            let mut positions = vec![pos];
            for item in items {
                let mut next = Vec::new();
                for p in positions {
                    for np in match_expr(item, s, p, ci, groups, steps) {
                        if !next.contains(&np) {
                            next.push(np);
                        }
                    }
                }
                if next.is_empty() {
                    return vec![];
                }
                positions = next;
            }
            positions
        }
        Expr::Alt(branches) => {
            let mut out = Vec::new();
            for b in branches {
                for np in match_expr(b, s, pos, ci, groups, steps) {
                    if !out.contains(&np) {
                        out.push(np);
                    }
                }
            }
            out
        }
        Expr::Group { index, inner, .. } => {
            let ends = match_expr(inner, s, pos, ci, groups, steps);
            if let Some(&end) = ends.first() {
                if *index < groups.len() {
                    groups[*index] = Some((pos, end));
                }
            }
            ends
        }
        Expr::Rep { inner, min, max, lazy } => {
            let mut states = vec![pos];
            let mut all_valid = Vec::new();
            let limit = max.unwrap_or(1024);
            if *min == 0 {
                all_valid.push(pos);
            }
            for count in 1..=limit {
                let mut next = Vec::new();
                for p in states {
                    for np in match_expr(inner, s, p, ci, groups, steps) {
                        if np > p || count <= *min {
                            next.push(np);
                        }
                    }
                }
                next.sort_unstable();
                next.dedup();
                if next.is_empty() {
                    break;
                }
                if count >= *min {
                    all_valid.extend(&next);
                }
                states = next;
            }
            if !*lazy {
                all_valid.reverse();
            }
            all_valid
        }
    }
}

fn regex_find_first(rx: &CompiledRegex, subject: &str, whole: bool) -> Option<MatchResult> {
    let mut start_offsets = vec![0usize];
    if !whole {
        for (idx, _) in subject.char_indices().skip(1) {
            start_offsets.push(idx);
        }
        start_offsets.push(subject.len());
    }
    for start in start_offsets {
        let mut groups = vec![None; rx.num_groups];
        let mut steps = 0usize;
        let ends = match_expr(&rx.expr, subject, start, rx.case_insensitive, &mut groups, &mut steps);
        let picked = if whole {
            ends.into_iter().find(|&e| e == subject.len())
        } else {
            ends.into_iter().next()
        };
        if let Some(end) = picked {
            if !groups.is_empty() {
                groups[0] = Some((start, end));
            }
            return Some(MatchResult { start, end, groups, group_names: rx.group_names.clone() });
        }
    }
    None
}

fn regex_find_all(rx: &CompiledRegex, subject: &str) -> Vec<MatchResult> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos <= subject.len() {
        let slice = &subject[pos..];
        let Some(mut m) = regex_find_first(rx, slice, false) else { break };
        m.start += pos;
        m.end += pos;
        for g in &mut m.groups {
            if let Some((a, b)) = g {
                *a += pos;
                *b += pos;
            }
        }
        let next_pos = if m.end > m.start {
            m.end
        } else if let Some(ch) = subject[m.end..].chars().next() {
            m.end + ch.len_utf8()
        } else {
            subject.len() + 1
        };
        out.push(m);
        pos = next_pos;
    }
    out
}

// ---------------------------------------------------------------- Handle Tables

fn regex_store() -> &'static Mutex<HashMap<u64, CompiledRegex>> {
    static M: OnceLock<Mutex<HashMap<u64, CompiledRegex>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn match_store() -> &'static Mutex<HashMap<u64, (String, MatchResult)>> {
    static M: OnceLock<Mutex<HashMap<u64, (String, MatchResult)>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn alloc_regex(rx: CompiledRegex) -> u64 {
    let h = swiftui_ext::alloc_immortal_box(0);
    regex_store().lock().unwrap().insert(h, rx);
    h
}

fn get_regex(arg: u64) -> Option<CompiledRegex> {
    let st = regex_store().lock().unwrap();
    if let Some(r) = st.get(&arg) {
        return Some(r.clone());
    }
    if arg >= 0x1000 && (arg & 7) == 0 {
        let inner = rd64(arg);
        if let Some(r) = st.get(&inner) {
            return Some(r.clone());
        }
    }
    None
}

fn store_match(subject: String, mr: MatchResult) -> u64 {
    let h = swiftui_ext::alloc_immortal_box(0);
    match_store().lock().unwrap().insert(h, (subject, mr));
    h
}

/// Encode a UTF-8 byte offset into Swift 5 `String.Index._rawBits` (`(byte_offset << 16) | 1`).
fn swift_str_index(byte_off: usize) -> u64 {
    ((byte_off as u64) << 16) | 1
}

// ---------------------------------------------------------------- Entry Points

extern "C" fn body_rx_init_str(f: &mut abi::Frame) {
    let pat = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let h = alloc_regex(compile_regex(&pat, false));
    if f.indirect >= 0x1000 {
        wr64(f.indirect, h);
    }
    f.ret1(h);
}
crate::swift_entry!(obuntu_rx_init_str, body_rx_init_str);

extern "C" fn body_rx_init_builder(f: &mut abi::Frame) {
    let builder_fn = f.arg(0);
    let builder_ctx = f.arg(1);
    let mut h = 0u64;
    if builder_fn >= 0x1000 {
        let mut sc = abi::SwiftCall { func: builder_fn, self_: builder_ctx, indirect: &mut h as *mut u64 as u64, ..Default::default() };
        abi::invoke(&mut sc);
        if h == 0 {
            h = sc.ret[0];
        }
    }
    if h == 0 || get_regex(h).is_none() {
        h = alloc_regex(compile_regex("", false));
    }
    if f.indirect >= 0x1000 {
        wr64(f.indirect, h);
    }
    f.ret1(h);
}
crate::swift_entry!(obuntu_rx_init_builder, body_rx_init_builder);

extern "C" fn body_rx_ignores_case(f: &mut abi::Frame) {
    let ci = (f.arg(0) & 1) != 0;
    let mut rx = get_regex(f.self_).unwrap_or_else(|| compile_regex("", false));
    rx.case_insensitive = ci;
    let h = alloc_regex(rx);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, h);
    }
    f.ret1(h);
}
crate::swift_entry!(obuntu_rx_ignores_case, body_rx_ignores_case);

extern "C" fn body_rx_first_match(f: &mut abi::Frame) {
    let subj = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let Some(rx) = get_regex(f.self_) else {
        f.ret2(0, 1);
        return;
    };
    if let Some(m) = regex_find_first(&rx, &subj, false) {
        let mh = store_match(subj, m);
        if f.indirect >= 0x1000 {
            wr64(f.indirect, mh);
            wr64(f.indirect + 8, 0);
        }
        f.ret2(mh, 0);
    } else {
        if f.indirect >= 0x1000 {
            wr64(f.indirect, 0);
            wr64(f.indirect + 8, 1);
        }
        f.ret2(0, 1);
    }
}
crate::swift_entry!(obuntu_rx_first_match, body_rx_first_match);

extern "C" fn body_rx_whole_match(f: &mut abi::Frame) {
    let subj = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let Some(rx) = get_regex(f.self_) else {
        f.ret2(0, 1);
        return;
    };
    if let Some(m) = regex_find_first(&rx, &subj, true) {
        let mh = store_match(subj, m);
        if f.indirect >= 0x1000 {
            wr64(f.indirect, mh);
            wr64(f.indirect + 8, 0);
        }
        f.ret2(mh, 0);
    } else {
        if f.indirect >= 0x1000 {
            wr64(f.indirect, 0);
            wr64(f.indirect + 8, 1);
        }
        f.ret2(0, 1);
    }
}
crate::swift_entry!(obuntu_rx_whole_match, body_rx_whole_match);

extern "C" fn body_rx_match_range(f: &mut abi::Frame) {
    let mh = if match_store().lock().unwrap().contains_key(&f.self_) { f.self_ } else if f.self_ >= 0x1000 { rd64(f.self_) } else { 0 };
    if let Some((_, m)) = match_store().lock().unwrap().get(&mh) {
        f.ret2(swift_str_index(m.start), swift_str_index(m.end));
    } else {
        f.ret2(swift_str_index(0), swift_str_index(0));
    }
}
crate::swift_entry!(obuntu_rx_match_range, body_rx_match_range);

extern "C" fn body_rx_match_output(f: &mut abi::Frame) {
    let mh = if match_store().lock().unwrap().contains_key(&f.self_) { f.self_ } else if f.self_ >= 0x1000 { rd64(f.self_) } else { 0 };
    if let Some((subj, m)) = match_store().lock().unwrap().get(&mh) {
        let slice = subj.get(m.start..m.end).unwrap_or("");
        let (w0, w1) = stdlib::rust_to_string(slice);
        if f.indirect >= 0x1000 {
            wr64(f.indirect, w0);
            wr64(f.indirect + 8, w1);
        }
        f.ret2(w0, w1);
    } else {
        let (w0, w1) = stdlib::rust_to_string("");
        if f.indirect >= 0x1000 {
            wr64(f.indirect, w0);
            wr64(f.indirect + 8, w1);
        }
        f.ret2(w0, w1);
    }
}
crate::swift_entry!(obuntu_rx_match_output, body_rx_match_output);

extern "C" fn body_rx_any_output_sub(f: &mut abi::Frame) {
    let name = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let mh = if f.self_ >= 0x1000 { rd64(f.self_) } else { 0 };
    if let Some((_, m)) = match_store().lock().unwrap().get(&mh) {
        if let Some(&idx) = m.group_names.get(&name) {
            if let Some(Some((a, b))) = m.groups.get(idx) {
                let eh = swiftui_ext::alloc_immortal_box(0);
                let _ = (a, b);
                if f.indirect >= 0x1000 {
                    wr64(f.indirect, eh);
                    wr64(f.indirect + 8, swift_str_index(*a));
                    wr64(f.indirect + 16, swift_str_index(*b));
                }
                f.ret2(eh, 0);
                return;
            }
        }
    }
    f.ret2(0, 1);
}
crate::swift_entry!(obuntu_rx_any_output_sub, body_rx_any_output_sub);

extern "C" fn body_rx_elem_range(f: &mut abi::Frame) {
    if f.self_ >= 0x1000 {
        let a = rd64(f.self_ + 8);
        let b = rd64(f.self_ + 16);
        if a != 0 || b != 0 {
            f.ret3(a, b, 0);
            return;
        }
    }
    f.ret3(0, 0, 1);
}
crate::swift_entry!(obuntu_rx_elem_range, body_rx_elem_range);

// ---- RegexBuilder & _RegexFactory ----

extern "C" fn body_rb_charclass_any(f: &mut abi::Frame) {
    let h = alloc_regex(CompiledRegex { expr: Expr::Any, num_groups: 1, group_names: HashMap::new(), case_insensitive: false });
    if f.indirect >= 0x1000 {
        wr64(f.indirect, h);
    }
    f.ret1(h);
}
crate::swift_entry!(obuntu_rb_cc_any, body_rb_charclass_any);

extern "C" fn body_rb_charclass_digit(f: &mut abi::Frame) {
    let h = alloc_regex(CompiledRegex {
        expr: Expr::Class { ranges: vec![('0', '9')], chars: vec![], negated: false },
        num_groups: 1,
        group_names: HashMap::new(),
        case_insensitive: false,
    });
    if f.indirect >= 0x1000 {
        wr64(f.indirect, h);
    }
    f.ret1(h);
}
crate::swift_entry!(obuntu_rb_cc_digit, body_rb_charclass_digit);

extern "C" fn body_rb_charclass_anyof(f: &mut abi::Frame) {
    let chars: Vec<char> = if f.arg(0) >= 0x1000 {
        stdlib::string_to_rust(rd64(f.arg(0)), rd64(f.arg(0) + 8)).chars().collect()
    } else {
        vec![]
    };
    let h = alloc_regex(CompiledRegex {
        expr: Expr::Class { ranges: vec![], chars, negated: false },
        num_groups: 1,
        group_names: HashMap::new(),
        case_insensitive: false,
    });
    if f.indirect >= 0x1000 {
        wr64(f.indirect, h);
    }
    f.ret1(h);
}
crate::swift_entry!(obuntu_rb_cc_anyof, body_rb_charclass_anyof);

extern "C" fn body_rb_charclass_inverted(f: &mut abi::Frame) {
    let mut rx = get_regex(f.self_).unwrap_or_else(|| compile_regex("", false));
    if let Expr::Class { ref mut negated, .. } = rx.expr {
        *negated = !*negated;
    }
    let h = alloc_regex(rx);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, h);
    }
    f.ret1(h);
}
crate::swift_entry!(obuntu_rb_cc_inverted, body_rb_charclass_inverted);

extern "C" fn body_rb_passthrough(f: &mut abi::Frame) {
    let h = if get_regex(f.arg(0)).is_some() {
        f.arg(0)
    } else {
        alloc_regex(compile_regex("", false))
    };
    if f.indirect >= 0x1000 {
        wr64(f.indirect, h);
    }
    f.ret1(h);
}
crate::swift_entry!(obuntu_rb_passthrough, body_rb_passthrough);

extern "C" fn body_rb_factory_accum(f: &mut abi::Frame) {
    let a = get_regex(f.arg(0)).map(|r| r.expr).unwrap_or(Expr::Empty);
    let b = get_regex(f.arg(1)).map(|r| r.expr).unwrap_or(Expr::Empty);
    let h = alloc_regex(CompiledRegex {
        expr: Expr::Seq(vec![a, b]),
        num_groups: 4,
        group_names: HashMap::new(),
        case_insensitive: false,
    });
    if f.indirect >= 0x1000 {
        wr64(f.indirect, h);
    }
    f.ret1(h);
}
crate::swift_entry!(obuntu_rb_factory_accum, body_rb_factory_accum);

extern "C" fn body_rb_factory_rep<const MIN: usize>(f: &mut abi::Frame) {
    let inner = get_regex(f.arg(0)).map(|r| r.expr).unwrap_or(Expr::Any);
    let h = alloc_regex(CompiledRegex {
        expr: Expr::Rep { inner: Box::new(inner), min: MIN, max: None, lazy: false },
        num_groups: 4,
        group_names: HashMap::new(),
        case_insensitive: false,
    });
    if f.indirect >= 0x1000 {
        wr64(f.indirect, h);
    }
    f.ret1(h);
}
crate::swift_entry!(obuntu_rb_factory_zero_or_more, body_rb_factory_rep::<0>);
crate::swift_entry!(obuntu_rb_factory_one_or_more, body_rb_factory_rep::<1>);

extern "C" fn body_rb_ref_init(f: &mut abi::Frame) {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, id);
    }
    f.ret1(id);
}
crate::swift_entry!(obuntu_rb_ref_init, body_rb_ref_init);

extern "C" fn body_rb_ref_raw(f: &mut abi::Frame) {
    f.ret1(f.self_);
}
crate::swift_entry!(obuntu_rb_ref_raw, body_rb_ref_raw);

// ---- String/Collection _StringProcessing extensions ----

fn read_str_from_self(f: &abi::Frame) -> String {
    if f.self_ >= 0x1000 {
        stdlib::string_to_rust(rd64(f.self_), rd64(f.self_ + 8))
    } else {
        String::new()
    }
}

fn read_str_arg_ptr(ptr: u64) -> String {
    if ptr >= 0x1000 {
        stdlib::string_to_rust(rd64(ptr), rd64(ptr + 8))
    } else {
        String::new()
    }
}

extern "C" fn body_sp_first_range_of(f: &mut abi::Frame) {
    let hay = read_str_from_self(f);
    let needle = read_str_arg_ptr(f.arg(0));
    if !needle.is_empty() {
        if let Some(pos) = hay.find(&needle) {
            let a = swift_str_index(pos);
            let b = swift_str_index(pos + needle.len());
            if f.indirect >= 0x1000 {
                wr64(f.indirect, a);
                wr64(f.indirect + 8, b);
                wr64(f.indirect + 16, 0);
            }
            f.ret3(a, b, 0);
            return;
        }
    }
    if f.indirect >= 0x1000 {
        wr64(f.indirect, 0);
        wr64(f.indirect + 8, 0);
        wr64(f.indirect + 16, 1);
    }
    f.ret3(0, 0, 1);
}
crate::swift_entry!(obuntu_sp_first_range_of, body_sp_first_range_of);

extern "C" fn body_sp_ranges_of(f: &mut abi::Frame) {
    let hay = read_str_from_self(f);
    let needle = read_str_arg_ptr(f.arg(0));
    let mut pairs = Vec::new();
    if !needle.is_empty() {
        let mut off = 0usize;
        while let Some(pos) = hay[off..].find(&needle) {
            let s = off + pos;
            let e = s + needle.len();
            pairs.push((swift_str_index(s), swift_str_index(e)));
            off = e;
        }
    }
    if pairs.is_empty() {
        f.ret1(stdlib::empty_array_storage());
        return;
    }
    let elem_md = metadata::builtins().i64;
    let arr_md = stdlib::array_storage_metadata_for(elem_md);
    let obj = heap::swift_allocObject(arr_md, 32 + pairs.len() * 16, 7);
    wr64(obj + 16, pairs.len() as u64);
    wr64(obj + 24, (pairs.len() as u64) << 1);
    for (i, &(a, b)) in pairs.iter().enumerate() {
        wr64(obj + 32 + (i * 16) as u64, a);
        wr64(obj + 40 + (i * 16) as u64, b);
    }
    f.ret1(obj);
}
crate::swift_entry!(obuntu_sp_ranges_of, body_sp_ranges_of);

extern "C" fn body_sp_contains_rx(f: &mut abi::Frame) {
    let hay = read_str_from_self(f);
    let hit = if let Some(rx) = get_regex(f.arg(0)) {
        regex_find_first(&rx, &hay, false).is_some()
    } else {
        let needle = read_str_arg_ptr(f.arg(0));
        !needle.is_empty() && hay.contains(&needle)
    };
    f.ret1(hit as u64);
}
crate::swift_entry!(obuntu_sp_contains_rx, body_sp_contains_rx);

extern "C" fn body_sp_starts_rx(f: &mut abi::Frame) {
    let hay = read_str_from_self(f);
    let hit = if let Some(rx) = get_regex(f.arg(0)) {
        regex_find_first(&rx, &hay, false).is_some_and(|m| m.start == 0)
    } else {
        let needle = read_str_arg_ptr(f.arg(0));
        hay.starts_with(&needle)
    };
    f.ret1(hit as u64);
}
crate::swift_entry!(obuntu_sp_starts_rx, body_sp_starts_rx);

extern "C" fn body_sp_matches_of(f: &mut abi::Frame) {
    let hay = read_str_from_self(f);
    let Some(rx) = get_regex(f.arg(0)) else {
        f.ret1(stdlib::empty_array_storage());
        return;
    };
    let all = regex_find_all(&rx, &hay);
    if all.is_empty() {
        f.ret1(stdlib::empty_array_storage());
        return;
    }
    let arr_md = stdlib::array_storage_metadata_for(stdlib::md_int());
    let obj = heap::swift_allocObject(arr_md, 32 + all.len() * 8, 7);
    wr64(obj + 16, all.len() as u64);
    wr64(obj + 24, (all.len() as u64) << 1);
    for (i, m) in all.into_iter().enumerate() {
        let mh = store_match(hay.clone(), m);
        wr64(obj + 32 + (i * 8) as u64, mh);
    }
    f.ret1(obj);
}
crate::swift_entry!(obuntu_sp_matches_of, body_sp_matches_of);

extern "C" fn body_sp_trimming_prefix(f: &mut abi::Frame) {
    let hay = read_str_from_self(f);
    let pref = read_str_arg_ptr(f.arg(0));
    let out = hay.strip_prefix(&pref).unwrap_or(&hay);
    let (w0, w1) = stdlib::rust_to_string(out);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, w0);
        wr64(f.indirect + 8, w1);
    }
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_sp_trimming_prefix, body_sp_trimming_prefix);

extern "C" fn body_sp_trim_prefix_mut(f: &mut abi::Frame) {
    let hay = read_str_from_self(f);
    let pref = read_str_arg_ptr(f.arg(0));
    if let Some(rest) = hay.strip_prefix(&pref) {
        let (w0, w1) = stdlib::rust_to_string(rest);
        if f.self_ >= 0x1000 {
            wr64(f.self_, w0);
            wr64(f.self_ + 8, w1);
        }
    }
}
crate::swift_entry!(obuntu_sp_trim_prefix_mut, body_sp_trim_prefix_mut);

extern "C" fn body_sp_split(f: &mut abi::Frame) {
    let hay = read_str_from_self(f);
    let sep = read_str_arg_ptr(f.arg(0));
    let max_splits = f.arg(1) as usize;
    let omit_empty = (f.arg(2) & 1) != 0;
    let parts: Vec<String> = if sep.is_empty() {
        vec![hay]
    } else if max_splits == 0 || max_splits > 1_000_000 {
        hay.split(&sep).filter(|s| !omit_empty || !s.is_empty()).map(str::to_string).collect()
    } else {
        hay.splitn(max_splits + 1, &sep).filter(|s| !omit_empty || !s.is_empty()).map(str::to_string).collect()
    };
    if parts.is_empty() {
        f.ret1(stdlib::empty_array_storage());
        return;
    }
    let arr_md = stdlib::array_storage_metadata_for(stdlib::md_string());
    let obj = heap::swift_allocObject(arr_md, 32 + parts.len() * 16, 7);
    wr64(obj + 16, parts.len() as u64);
    wr64(obj + 24, (parts.len() as u64) << 1);
    for (i, s) in parts.iter().enumerate() {
        let (w0, w1) = stdlib::rust_to_string(s);
        wr64(obj + 32 + (i * 16) as u64, w0);
        wr64(obj + 40 + (i * 16) as u64, w1);
    }
    f.ret1(obj);
}
crate::swift_entry!(obuntu_sp_split, body_sp_split);

fn apply_replace(hay: &str, pat_arg: u64, rep_arg: u64, max_rep: usize) -> String {
    let repl = read_str_arg_ptr(rep_arg);
    if let Some(rx) = get_regex(pat_arg) {
        let all = regex_find_all(&rx, hay);
        let mut out = String::with_capacity(hay.len());
        let mut last = 0usize;
        let mut count = 0usize;
        for m in all {
            if count >= max_rep {
                break;
            }
            out.push_str(&hay[last..m.start]);
            out.push_str(&repl);
            last = m.end;
            count += 1;
        }
        out.push_str(&hay[last..]);
        return out;
    }
    let needle = read_str_arg_ptr(pat_arg);
    if needle.is_empty() {
        return hay.to_string();
    }
    if max_rep >= 1_000_000 {
        hay.replace(&needle, &repl)
    } else {
        hay.replacen(&needle, &repl, max_rep)
    }
}

extern "C" fn body_sp_replace_mut(f: &mut abi::Frame) {
    let hay = read_str_from_self(f);
    let max_rep = (f.arg(2) as isize).max(0) as usize;
    let max_rep = if max_rep == 0 { usize::MAX } else { max_rep };
    let res = apply_replace(&hay, f.arg(0), f.arg(1), max_rep);
    let (w0, w1) = stdlib::rust_to_string(&res);
    if f.self_ >= 0x1000 {
        wr64(f.self_, w0);
        wr64(f.self_ + 8, w1);
    }
}
crate::swift_entry!(obuntu_sp_replace_mut, body_sp_replace_mut);

extern "C" fn body_sp_replacing(f: &mut abi::Frame) {
    let hay = read_str_from_self(f);
    let max_rep = (f.arg(2) as isize).max(0) as usize;
    let max_rep = if max_rep == 0 { usize::MAX } else { max_rep };
    let res = apply_replace(&hay, f.arg(0), f.arg(1), max_rep);
    let (w0, w1) = stdlib::rust_to_string(&res);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, w0);
        wr64(f.indirect + 8, w1);
    }
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_sp_replacing, body_sp_replacing);

// ---------------------------------------------------------------- Resolver

pub fn resolve(name: &str) -> Option<u64> {
    let hit = match name {
        // Regex core & matching
        "_$s17_StringProcessing5RegexV06_regexA07versionACyxGSS_SitcfC"
        | "_$s17_StringProcessing5RegexVA2A03AnyC6OutputVRszlEyACyAEGSSKcfC" => crate::entry_addr!(obuntu_rx_init_str),
        "_$s17_StringProcessing5RegexV0C7BuilderEyACyxGqd__yXEc0C6OutputQyd__RszAA0C9ComponentRd__lufC" => crate::entry_addr!(obuntu_rx_init_builder),
        "_$s17_StringProcessing5RegexV11ignoresCaseyACyxGSbF" => crate::entry_addr!(obuntu_rx_ignores_case),
        "_$s17_StringProcessing5RegexV10firstMatch2inAC0E0Vyx_GSgSS_tKF"
        | "_$s17_StringProcessing5RegexV10firstMatch2inAC0E0Vyx_GSgSs_tKF" => crate::entry_addr!(obuntu_rx_first_match),
        "_$s17_StringProcessing5RegexV10wholeMatch2inAC0E0Vyx_GSgSs_tKF" => crate::entry_addr!(obuntu_rx_whole_match),
        "_$s17_StringProcessing5RegexV5MatchV5rangeSnySS5IndexVGvg" => crate::entry_addr!(obuntu_rx_match_range),
        "_$s17_StringProcessing5RegexV5MatchV6outputxvg"
        | "_$s17_StringProcessing5RegexV5MatchV0C7BuilderEyqd__AF9ReferenceVyqd__Gcluig"
        | "_$s17_StringProcessing5RegexV5MatchV13dynamicMemberqd__s7KeyPathCyxqd__G_tcluig" => crate::entry_addr!(obuntu_rx_match_output),
        "_$s17_StringProcessing14AnyRegexOutputVyAC7ElementVSgSScig" => crate::entry_addr!(obuntu_rx_any_output_sub),
        "_$s17_StringProcessing14AnyRegexOutputV7ElementV5rangeSnySS5IndexVGSgvg" => crate::entry_addr!(obuntu_rx_elem_range),

        // RegexBuilder & _RegexFactory
        "_$s17_StringProcessing14RegexComponentP0C7BuilderAD14CharacterClassVRszrlE3anyAFvgZ" => crate::entry_addr!(obuntu_rb_cc_any),
        "_$s17_StringProcessing14RegexComponentP0C7BuilderAD14CharacterClassVRszrlE5digitAFvgZ" => crate::entry_addr!(obuntu_rb_cc_digit),
        "_$s17_StringProcessing14RegexComponentP0C7BuilderAD14CharacterClassVRszrlE5anyOfyAFqd__STRd__SJ7ElementRtd__lFZ" => crate::entry_addr!(obuntu_rb_cc_anyof),
        "_$s12RegexBuilder14CharacterClassV8invertedACvg" => crate::entry_addr!(obuntu_rb_cc_inverted),
        "_$s12RegexBuilder9ReferenceVyACyxGxmcfC" => crate::entry_addr!(obuntu_rb_ref_init),
        "_$s12RegexBuilder9ReferenceV4_rawSivg" => crate::entry_addr!(obuntu_rb_ref_raw),
        "_$s17_StringProcessing13_RegexFactoryV10accumulateyAA0C0VyxGq__q0_tAA0C9ComponentR_AaHR0_r1_lF" => crate::entry_addr!(obuntu_rb_factory_accum),
        "_$s17_StringProcessing13_RegexFactoryV10zeroOrMoreyAA0C0VyxGq__AA0C18RepetitionBehaviorVSgtAA0C9ComponentR_r0_lF" => crate::entry_addr!(obuntu_rb_factory_zero_or_more),
        "_$s17_StringProcessing13_RegexFactoryV9oneOrMoreyAA0C0VyxGq__AA0C18RepetitionBehaviorVSgtAA0C9ComponentR_r0_lF" => crate::entry_addr!(obuntu_rb_factory_one_or_more),
        "_$s12RegexBuilder0a9ComponentB0O15buildExpressionyxx17_StringProcessing0aC0RzlFZ"
        | "_$s12RegexBuilder0a9ComponentB0O17buildPartialBlock5first17_StringProcessing0A0Vy0A6OutputQzGx_tAF0aC0RzlFZ"
        | "_$s12RegexBuilder10TryCaptureVyACyxG17_StringProcessing0A0VyxGcfC"
        | "_$s12RegexBuilder10ZeroOrMoreVyACyxG17_StringProcessing0A0VyxGcfC"
        | "_$s12RegexBuilder11makeFactory17_StringProcessing01_aD0VyF"
        | "_$s12RegexBuilder3OneVyACyxGqd__c0A6OutputQyd__Rsz17_StringProcessing0A9ComponentRd__lufC"
        | "_$s12RegexBuilder7CaptureVyACyxG17_StringProcessing0A0VyxGcfC"
        | "_$s12RegexBuilder9OneOrMoreVyACyxG17_StringProcessing0A0VyxGcfC"
        | "_$s17_StringProcessing13_RegexFactoryV15captureOptionalyAA0C0VyxGq1__SiSgq0_Sgq_KctAA0C9ComponentR1_r2_lF"
        | "_$s17_StringProcessing13_RegexFactoryV27ignoreCapturesInTypedOutputyAA0C0VySsGxAA0C9ComponentRzlF"
        | "_$s17_StringProcessing13_RegexFactoryV7captureyAA0C0VyxGq__SitAA0C9ComponentR_r0_lF"
        | "_$s17_StringProcessing23RegexRepetitionBehaviorV9reluctantACvgZ" => crate::entry_addr!(obuntu_rb_passthrough),

        // Collection/String _StringProcessing methods
        "_$sSK17_StringProcessingSL7ElementRpzrlE10firstRange2ofSny5IndexQzGSgqd___tSlRd__ABQyd__ACRSlF" => crate::entry_addr!(obuntu_sp_first_range_of),
        "_$sSl17_StringProcessingSQ7ElementRpzrlE6ranges2ofSaySny5IndexQzGGqd___tSlRd__ABQyd__ACRSlF" => crate::entry_addr!(obuntu_sp_ranges_of),
        "_$sSK17_StringProcessingSs11SubSequenceRtzrlE8containsySbqd__AA14RegexComponentRd__lF" => crate::entry_addr!(obuntu_sp_contains_rx),
        "_$sSK17_StringProcessingSs11SubSequenceRtzrlE6starts4withSbqd___tAA14RegexComponentRd__lF" => crate::entry_addr!(obuntu_sp_starts_rx),
        "_$sSK17_StringProcessingSs11SubSequenceRtzrlE7matches2ofSayAA5RegexV5MatchVyqd___GGqd_0__t0G6OutputQyd_0_Rsd__AA0G9ComponentRd_0_r0_lF" => crate::entry_addr!(obuntu_sp_matches_of),
        "_$sSl17_StringProcessingSQ7ElementRpzrlE14trimmingPrefixy11SubSequenceQzqd__STRd__ABQyd__ACRSlF" => crate::entry_addr!(obuntu_sp_trimming_prefix),
        "_$sSm17_StringProcessingSQ7ElementRpzrlE10trimPrefixyyqd__STRd__ABQyd__ACRSlF" => crate::entry_addr!(obuntu_sp_trim_prefix_mut),
        "_$sSl17_StringProcessingSQ7ElementRpzrlE5split9separator9maxSplits25omittingEmptySubsequencesSay11SubSequenceQzGqd___SiSbtSlRd__ABQyd__ACRSlF" => crate::entry_addr!(obuntu_sp_split),
        "_$sSm17_StringProcessingSQ7ElementRpzrlE7replace_4with15maxReplacementsyqd___qd_0_SitSlRd__SlRd_0_ABQyd__ACRSABQyd_0_AGRSr0_lF"
        | "_$sSm17_StringProcessingSs11SubSequenceRtzrlE7replace_15maxReplacements4withyqd_1__Siqd_0_AA5RegexV5MatchVyqd___GKXEtK0I6OutputQyd_1_Rsd__SlRd_0_AA0I9ComponentRd_1_SJ7ElementRtd_0_r1_lF"
        | "_$sSm17_StringProcessingSs11SubSequenceRtzrlE7replace_4with15maxReplacementsyqd_0__qd__SitSlRd__AA14RegexComponentRd_0_SJ7ElementRtd__r0_lF" => crate::entry_addr!(obuntu_sp_replace_mut),
        "_$sSm17_StringProcessingSs11SubSequenceRtzrlE9replacing_4with15maxReplacementsxqd_0__qd__SitSlRd__AA14RegexComponentRd_0_SJ7ElementRtd__r0_lF" => crate::entry_addr!(obuntu_sp_replacing),

        _ => return None,
    };
    Some(hit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pure_rust_regex_matches_and_captures() {
        let rx = compile_regex(r"(?<user>[a-z]+)@([a-z]+\.[a-z]+)", false);
        let m = regex_find_first(&rx, "contact alice@example.com today", false).expect("should match");
        assert_eq!(&"contact alice@example.com today"[m.start..m.end], "alice@example.com");
        let u_idx = m.group_names["user"];
        let (a, b) = m.groups[u_idx].unwrap();
        assert_eq!(&"contact alice@example.com today"[a..b], "alice");

        let rx_d = compile_regex(r"\d+", false);
        let all = regex_find_all(&rx_d, "a12b345c6");
        assert_eq!(all.len(), 3);
        assert_eq!(&"a12b345c6"[all[1].start..all[1].end], "345");
    }
}
