//! `NSXMLDocument`, `NSXMLElement` and `NSXMLNode`: XML as a tree that can be changed and
//! written again, with paths to find things in it.
//!
//! Of XPath there are places (`/a//b/@c`, `..`, `*`, `text()`), several with `|`, and conditions
//! by number, `last()`, by what is there, and by equality. Anything else is told as an error.
//! Not provided: what a document says of its own kind (`NSXMLDTD`), XQuery and XSLT.

use super::{decode, parser, read, Event};
use crate::support::*;
use crate::values::{nsdata_from_bytes, nsdata_to_vec};

const NODE: &str = "NSXMLNode";
const ELEMENT: &str = "NSXMLElement";
const DOCUMENT: &str = "NSXMLDocument";

/// `NSXMLNodeKind`.
const IS_DOCUMENT: usize = 1;
const IS_ELEMENT: usize = 2;
const IS_ATTRIBUTE: usize = 3;
const IS_NAMESPACE: usize = 4;
const IS_INSTRUCTION: usize = 5;
const IS_COMMENT: usize = 6;
const IS_TEXT: usize = 7;

struct Node {
    kind: usize,
    name: String,
    value: String,
    uri: Option<String>,
    children: Vec<Held>,
    attributes: Vec<Held>,
    parent: Weak,
    /// Text that is written as it is.
    raw: bool,
    version: String,
    encoding: String,
    standalone: bool,
}
impl Default for Node {
    fn default() -> Node {
        Node { kind: 0, name: String::new(), value: String::new(), uri: None, children: Vec::new(), attributes: Vec::new(), parent: Weak::default(), raw: false, version: "1.0".into(), encoding: String::new(), standalone: false }
    }
}
fn at<R>(n: Id, f: impl FnOnce(&mut Node) -> R) -> R {
    with::<Node, _>(n, f)
}
fn is_node(n: Id) -> bool {
    is_a(n, NODE)
}
fn new(kind: usize, name: &str, value: &str) -> Id {
    let c = match kind {
        IS_DOCUMENT => DOCUMENT,
        IS_ELEMENT => ELEMENT,
        _ => NODE,
    };
    make(class(c), Node { kind, name: name.into(), value: value.into(), ..Node::default() })
}
fn kind(n: Id) -> usize {
    at(n, |n| n.kind)
}
fn children(n: Id) -> Vec<Held> {
    at(n, |n| n.children.clone())
}
fn parent(n: Id) -> Held {
    at(n, |n| n.parent.held())
}
fn some(t: String) -> Id {
    if t.is_empty() { NIL } else { text(&t) }
}
fn given(h: Held) -> Id {
    if h.get().is_null() { NIL } else { objc_autorelease(objc_retain(h.get())) }
}
/// Text has all that is in it, one after another.
fn value(n: Id) -> String {
    match kind(n) {
        IS_DOCUMENT | IS_ELEMENT => children(n).iter().filter(|c| matches!(kind(c.get()), IS_ELEMENT | IS_TEXT)).map(|c| value(c.get())).collect(),
        _ => at(n, |n| n.value.clone()),
    }
}
fn put(p: Id, i: usize, child: Id) {
    if !is_node(child) {
        return;
    }
    detach_node(child);
    at(child, |c| c.parent = Weak::new(p));
    at(p, |p| {
        let i = i.min(p.children.len());
        p.children.insert(i, Held::new(child));
    });
}
fn put_attribute(p: Id, a: Id) {
    if !is_node(a) {
        return;
    }
    let name = at(a, |a| a.name.clone());
    detach_node(a);
    at(a, |c| c.parent = Weak::new(p));
    let _old = at(p, |p| match p.attributes.iter().position(|o| at(o.get(), |o| o.name == name)) {
        Some(i) => Some(std::mem::replace(&mut p.attributes[i], Held::new(a))),
        None => {
            p.attributes.push(Held::new(a));
            None
        }
    });
}
fn detach_node(n: Id) {
    let p = parent(n);
    if p.get().is_null() {
        return;
    }
    let _gone: Vec<Held> = at(p.get(), |p| {
        let own = |l: &mut Vec<Held>| l.iter().position(|c| c.get() == n).map(|i| l.remove(i));
        own(&mut p.children).into_iter().chain(own(&mut p.attributes)).collect()
    });
    at(n, |n| n.parent = Weak::default());
}

// ---------------------------------------------------------------- Reading and writing

const KEEP_SPACE: usize = 1 << 24 | 1 << 25;
fn load(all: &str, how: usize) -> Result<Id, Id> {
    let doc = new(IS_DOCUMENT, "", "");
    let mut open = vec![doc];
    let done = read(all, |e, _| {
        let top = *open.last().unwrap_or(&doc);
        let last = |n: Id| at(n, |n| n.children.len());
        match e {
            Event::Declaration { version, encoding, standalone } => at(doc, |d| (d.version, d.encoding, d.standalone) = (version.into(), encoding.into(), standalone)),
            Event::Start { name, attributes } => {
                let n = new(IS_ELEMENT, name, "");
                for (k, v) in attributes {
                    let space = k == "xmlns" || k.starts_with("xmlns:");
                    put_attribute(n, new(if space { IS_NAMESPACE } else { IS_ATTRIBUTE }, k, &v));
                }
                put(top, last(top), n);
                open.push(n);
            }
            Event::End(_) => drop(open.pop()),
            // Space between elements is only how it is laid out.
            Event::Text(t) => {
                if how & KEEP_SPACE != 0 || t.contains(|c: char| !c.is_ascii_whitespace()) {
                    put(top, last(top), new(IS_TEXT, "", t));
                }
            }
            Event::Data(t) => {
                let n = new(IS_TEXT, "", t);
                at(n, |n| n.raw = true);
                put(top, last(top), n);
            }
            Event::Comment(c) => put(top, last(top), new(IS_COMMENT, "", c)),
            Event::Instruction(n, d) => put(top, last(top), new(IS_INSTRUCTION, n, d)),
        }
        true
    });
    done.map(|_| doc).map_err(|f| parser::error(all, &f))
}
fn escaped(s: &str, attribute: bool, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' if !attribute => out.push_str("&gt;"),
            '"' if attribute => out.push_str("&quot;"),
            '\n' if attribute => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            c => out.push(c),
        }
    }
}
const PRETTY: usize = 1 << 17;
const SHORT: usize = 1 << 2;
fn write(n: Id, how: usize, depth: usize, out: &mut String) {
    let (kind, name, value, raw) = at(n, |n| (n.kind, n.name.clone(), n.value.clone(), n.raw));
    match kind {
        IS_DOCUMENT => {
            let (version, encoding, alone) = at(n, |n| (n.version.clone(), n.encoding.clone(), n.standalone));
            let encoding = if encoding.is_empty() { encoding } else { format!(" encoding=\"{encoding}\"") };
            *out += &format!("<?xml version=\"{version}\"{encoding}{}?>", if alone { " standalone=\"yes\"" } else { "" });
            for c in children(n) {
                if how & PRETTY != 0 {
                    out.push('\n');
                }
                write(c.get(), how, 0, out);
            }
        }
        IS_ELEMENT => {
            *out += &format!("<{name}");
            for a in at(n, |n| n.attributes.clone()) {
                out.push(' ');
                write(a.get(), how, 0, out);
            }
            let all = children(n);
            if all.is_empty() {
                *out += &if how & SHORT != 0 { "/>".to_owned() } else { format!("></{name}>") };
                return;
            }
            out.push('>');
            // Text is not to get space that it had not.
            let apart = how & PRETTY != 0 && all.iter().all(|c| self::kind(c.get()) != IS_TEXT);
            for c in all {
                if apart {
                    *out += &format!("\n{}", "    ".repeat(depth + 1));
                }
                write(c.get(), how, depth + 1, out);
            }
            if apart {
                *out += &format!("\n{}", "    ".repeat(depth));
            }
            *out += &format!("</{name}>");
        }
        IS_ATTRIBUTE | IS_NAMESPACE => {
            *out += &format!("{name}=\"");
            escaped(&value, true, out);
            out.push('"');
        }
        IS_TEXT if raw => *out += &format!("<![CDATA[{}]]>", value.replace("]]>", "]]]]><![CDATA[>")),
        IS_TEXT => escaped(&value, false, out),
        IS_COMMENT => *out += &format!("<!--{value}-->"),
        IS_INSTRUCTION => *out += &format!("<?{name} {value}?>"),
        _ => {}
    }
}
fn written(n: Id, how: usize) -> String {
    let mut s = String::new();
    write(n, how, 0, &mut s);
    s
}
fn copied(n: Id) -> Id {
    let c = at(n, |n| Node { kind: n.kind, name: n.name.clone(), value: n.value.clone(), uri: n.uri.clone(), raw: n.raw, version: n.version.clone(), encoding: n.encoding.clone(), standalone: n.standalone, ..Node::default() });
    let c = make(obuntu_abi_objc::runtime::object_getClass(n) as Id, c);
    at(n, |n| n.attributes.clone()).iter().for_each(|a| put_attribute(c, copied(a.get())));
    children(n).iter().enumerate().for_each(|(i, x)| put(c, i, copied(x.get())));
    c
}

// ---------------------------------------------------------------- Paths

/// Where a step leads to.
#[derive(Clone, Copy, PartialEq)]
enum Way {
    Children,
    Below,
    Attributes,
    Own,
    Parent,
}
/// Splits at `by` where no bracket or quote is open.
fn split<'a>(s: &'a str, by: &str) -> Vec<&'a str> {
    let (mut out, mut from, mut depth, mut quote) = (Vec::new(), 0, 0, None);
    let mut i = 0;
    while i < s.len() {
        let c = s[i..].chars().next().unwrap_or(' ');
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if matches!(c, '"' | '\'') => quote = Some(c),
            None if matches!(c, '[' | '(') => depth += 1,
            None if matches!(c, ']' | ')') => depth -= 1,
            None if depth == 0 && s[i..].starts_with(by) => {
                out.push(&s[from..i]);
                i += by.len();
                from = i;
                continue;
            }
            None => {}
        }
        i += c.len_utf8();
    }
    out.push(&s[from..]);
    out
}
fn local(n: &str) -> &str {
    n.rsplit_once(':').map_or(n, |n| n.1)
}
/// The nodes that a path leads to, each once and in order; none if it is not understood.
fn find(from: Id, path: &str) -> Option<Vec<Held>> {
    let mut all: Vec<Held> = Vec::new();
    let parts = split(path, "|");
    for one in &parts {
        for n in follow(from, one.trim())? {
            if !all.iter().any(|a| a.get() == n.get()) {
                all.push(n);
            }
        }
    }
    if parts.len() > 1 {
        // They come as they are in the document.
        let top = root(from);
        let order: Vec<Id> = std::iter::once(top.clone()).chain(under(top.get())).flat_map(|n| std::iter::once(n.get()).chain(at(n.get(), |n| n.attributes.iter().map(Held::get).collect::<Vec<_>>())).collect::<Vec<_>>()).collect();
        all.sort_by_key(|n| order.iter().position(|o| *o == n.get()));
    }
    Some(all)
}
fn root(n: Id) -> Held {
    let mut top = Held::new(n);
    loop {
        let p = parent(top.get());
        if p.get().is_null() {
            return top;
        }
        top = p;
    }
}
fn follow(from: Id, path: &str) -> Option<Vec<Held>> {
    if path.is_empty() {
        return None;
    }
    let mut now = vec![if path.starts_with('/') { root(from) } else { Held::new(from) }];
    let mut below = false;
    let steps = split(path, "/");
    for (i, step) in steps.iter().enumerate() {
        let step = step.trim();
        if step.is_empty() {
            // The first is before the root, and the others make `//`.
            below |= i > 0 && i + 1 < steps.len();
            if i > 0 && i + 1 == steps.len() && steps.len() > 2 {
                return None;
            }
            continue;
        }
        let (test, conditions) = step.split_at(step.find('[').unwrap_or(step.len()));
        let test = test.trim().strip_prefix("child::").unwrap_or(test.trim());
        let (way, test) = match test {
            "." => (Way::Own, "*"),
            ".." => (Way::Parent, "*"),
            t => match t.strip_prefix('@').or_else(|| t.strip_prefix("attribute::")) {
                Some(a) => (Way::Attributes, a),
                None => match t.strip_prefix("descendant::") {
                    Some(d) => (Way::Below, d),
                    None => (Way::Children, t),
                },
            },
        };
        if test.contains("::") || test.contains('(') && !matches!(test, "text()" | "node()" | "comment()") {
            return None;
        }
        let starts: Vec<Held> = if std::mem::take(&mut below) { now.iter().flat_map(|n| std::iter::once(n.clone()).chain(under(n.get()))).collect() } else { now };
        let mut next: Vec<Held> = Vec::new();
        for s in starts {
            let near = match way {
                Way::Children => children(s.get()),
                Way::Below => under(s.get()),
                Way::Attributes => at(s.get(), |n| n.attributes.clone()).into_iter().filter(|a| kind(a.get()) == IS_ATTRIBUTE).collect(),
                Way::Own => vec![s.clone()],
                Way::Parent => Some(parent(s.get())).filter(|p| !p.get().is_null()).into_iter().collect(),
            };
            let mut fit: Vec<Held> = near.into_iter().filter(|n| way == Way::Own || fits(n.get(), test)).collect();
            for c in in_brackets(conditions)? {
                fit = chosen(fit, c)?;
            }
            for n in fit {
                if !next.iter().any(|o| o.get() == n.get()) {
                    next.push(n);
                }
            }
        }
        now = next;
    }
    Some(now)
}
/// What is in each of the brackets that follow one another.
fn in_brackets(s: &str) -> Option<Vec<&str>> {
    let (mut out, mut rest) = (Vec::new(), s.trim());
    while !rest.is_empty() {
        let (mut depth, mut quote) = (0, None);
        let end = rest.char_indices().find(|&(_, c)| {
            match quote {
                Some(q) => quote = Some(q).filter(|q| *q != c),
                None if matches!(c, '"' | '\'') => quote = Some(c),
                None => depth += (c == '[') as i32 - (c == ']') as i32,
            }
            depth == 0
        })?;
        out.push(rest[..end.0].strip_prefix('[')?.trim());
        rest = rest[end.0 + 1..].trim_start();
    }
    Some(out)
}
fn under(n: Id) -> Vec<Held> {
    children(n).into_iter().flat_map(|c| std::iter::once(c.clone()).chain(under(c.get())).collect::<Vec<_>>()).collect()
}
fn fits(n: Id, test: &str) -> bool {
    let k = kind(n);
    match test {
        "node()" => true,
        "text()" => k == IS_TEXT,
        "comment()" => k == IS_COMMENT,
        "*" => matches!(k, IS_ELEMENT | IS_ATTRIBUTE | IS_DOCUMENT),
        // A name with a prefix is that name; one without is it wherever it comes from.
        _ => matches!(k, IS_ELEMENT | IS_ATTRIBUTE) && at(n, |n| n.name == test || !test.contains(':') && !n.name.contains(':') && local(&n.name) == test),
    }
}
fn chosen(all: Vec<Held>, c: &str) -> Option<Vec<Held>> {
    if let Ok(n) = c.parse::<usize>() {
        return Some(n.checked_sub(1).and_then(|i| all.get(i).cloned()).into_iter().collect());
    }
    if c == "last()" {
        return Some(all.last().cloned().into_iter().collect());
    }
    let mut out = Vec::new();
    for n in all {
        if holds(n.get(), c)? {
            out.push(n);
        }
    }
    Some(out)
}
fn holds(n: Id, c: &str) -> Option<bool> {
    let either = split(c, " or ");
    if either.len() > 1 {
        return either.into_iter().try_fold(false, |t, c| Some(t | holds(n, c.trim())?));
    }
    let both = split(c, " and ");
    if both.len() > 1 {
        return both.into_iter().try_fold(true, |t, c| Some(t & holds(n, c.trim())?));
    }
    if let Some(c) = c.strip_prefix("not(").and_then(|c| c.strip_suffix(')')) {
        return holds(n, c.trim()).map(|t| !t);
    }
    for (sign, same) in [("!=", false), ("=", true)] {
        let sides = split(c, sign);
        if let [path, wanted] = sides[..] {
            let wanted = wanted.trim();
            let wanted = match wanted.chars().next()? {
                q @ ('"' | '\'') => wanted.strip_prefix(q)?.strip_suffix(q)?,
                _ if wanted.parse::<f64>().is_ok() => wanted,
                _ => return None,
            };
            return Some(find(n, path.trim())?.iter().any(|v| (value(v.get()) == wanted) == same));
        }
    }
    if c.contains(['<', '>', '+', '(']) && !c.ends_with("text()") {
        return None;
    }
    Some(!find(n, c)?.is_empty())
}

// ---------------------------------------------------------------- What apps call

extern "C-unwind" fn n_init(this: Id, s: Sel, k: usize) -> Id {
    n_init_how(this, s, k, 0)
}
extern "C-unwind" fn n_init_how(this: Id, _: Sel, k: usize, _how: usize) -> Id {
    at(this, |n| n.kind = k);
    this
}
extern "C-unwind" fn n_kind(this: Id, _: Sel) -> usize {
    kind(this)
}
extern "C-unwind" fn n_name(this: Id, _: Sel) -> Id {
    some(at(this, |n| n.name.clone()))
}
extern "C-unwind" fn n_set_name(this: Id, _: Sel, s: Id) {
    let s = string(s).unwrap_or_default();
    at(this, |n| n.name = s);
}
extern "C-unwind" fn n_local(this: Id, _: Sel) -> Id {
    some(local(&at(this, |n| n.name.clone())).into())
}
extern "C-unwind" fn n_prefix(this: Id, _: Sel) -> Id {
    text(at(this, |n| n.name.clone()).rsplit_once(':').map_or("", |n| n.0))
}
extern "C-unwind" fn n_value(this: Id, _: Sel) -> Id {
    text(&value(this))
}
extern "C-unwind" fn n_set_value(this: Id, _: Sel, v: Id) {
    let v = string(v).or_else(|| string(send(v, "description", &[]))).unwrap_or_default();
    if !matches!(kind(this), IS_DOCUMENT | IS_ELEMENT) {
        return at(this, |n| n.value = v);
    }
    let _old = at(this, |n| std::mem::take(&mut n.children));
    _old.iter().for_each(|c| at(c.get(), |c| c.parent = Weak::default()));
    if !v.is_empty() {
        put(this, 0, new(IS_TEXT, "", &v));
    }
}
extern "C-unwind" fn n_uri(this: Id, _: Sel) -> Id {
    if let Some(u) = at(this, |n| n.uri.clone()) {
        return text(&u);
    }
    // It is what the nearest that names it says.
    let name = at(this, |n| n.name.clone());
    let wanted = name.rsplit_once(':').map_or("xmlns".to_owned(), |n| format!("xmlns:{}", n.0));
    let mut n = Held::new(this);
    if kind(this) == IS_ATTRIBUTE && !name.contains(':') {
        return NIL;
    }
    while !n.get().is_null() {
        if let Some(a) = attribute(n.get(), &wanted) {
            return some(at(a.get(), |a| a.value.clone()));
        }
        n = parent(n.get());
    }
    NIL
}
extern "C-unwind" fn n_set_uri(this: Id, _: Sel, u: Id) {
    let u = string(u);
    at(this, |n| n.uri = u);
}
fn listed(all: Vec<Held>) -> Id {
    array(all.iter().map(Held::get).collect())
}
extern "C-unwind" fn n_children(this: Id, _: Sel) -> Id {
    let all = children(this);
    if all.is_empty() && !matches!(kind(this), IS_DOCUMENT | IS_ELEMENT) { NIL } else { listed(all) }
}
extern "C-unwind" fn n_count(this: Id, _: Sel) -> usize {
    at(this, |n| n.children.len())
}
extern "C-unwind" fn n_child(this: Id, _: Sel, i: usize) -> Id {
    children(this).get(i).cloned().map_or(NIL, given)
}
extern "C-unwind" fn n_parent(this: Id, _: Sel) -> Id {
    given(parent(this))
}
extern "C-unwind" fn n_document(this: Id, _: Sel) -> Id {
    let r = root(this);
    if kind(r.get()) == IS_DOCUMENT { given(r) } else { NIL }
}
fn beside(this: Id, by: isize) -> Id {
    let p = parent(this);
    if p.get().is_null() {
        return NIL;
    }
    let all = children(p.get());
    let i = all.iter().position(|c| c.get() == this).and_then(|i| i.checked_add_signed(by));
    i.and_then(|i| all.get(i).cloned()).map_or(NIL, given)
}
extern "C-unwind" fn n_next(this: Id, _: Sel) -> Id {
    beside(this, 1)
}
extern "C-unwind" fn n_before(this: Id, _: Sel) -> Id {
    beside(this, -1)
}
extern "C-unwind" fn n_index(this: Id, _: Sel) -> usize {
    let p = parent(this);
    if p.get().is_null() { 0 } else { children(p.get()).iter().position(|c| c.get() == this).unwrap_or(0) }
}
extern "C-unwind" fn n_level(this: Id, _: Sel) -> usize {
    let (mut n, mut l) = (parent(this), 0);
    while !n.get().is_null() {
        l += 1;
        n = parent(n.get());
    }
    l
}
extern "C-unwind" fn n_detach(this: Id, _: Sel) {
    let _own = Held::new(this);
    detach_node(this);
}
extern "C-unwind" fn n_written(this: Id, _: Sel) -> Id {
    text(&written(this, 0))
}
extern "C-unwind" fn n_written_how(this: Id, _: Sel, how: usize) -> Id {
    text(&written(this, how))
}
extern "C-unwind" fn n_copy(this: Id, _: Sel, _zone: usize) -> Id {
    objc_retain(pooled(|| Held::new(copied(this))).get())
}
extern "C-unwind" fn n_equal(this: Id, _: Sel, other: Id) -> bool {
    this == other || is_node(other) && kind(this) == kind(other) && written(this, 0) == written(other, 0)
}
extern "C-unwind" fn n_hash(this: Id, _: Sel) -> usize {
    kind(this)
}
extern "C-unwind" fn n_find(this: Id, _: Sel, path: Id, error: *mut Id) -> Id {
    let p = string(path).unwrap_or_default();
    match pooled(|| find(this, p.trim())) {
        Some(all) => listed(all),
        None => {
            if !error.is_null() {
                let info = send(class("NSDictionary"), "dictionaryWithObject:forKey:", &[text(&format!("The path \"{p}\" is not one that is understood here.")) as usize, text("NSLocalizedDescription") as usize]);
                unsafe { *error = send(class("NSError"), "errorWithDomain:code:userInfo:", &[text("NSXMLParserErrorDomain") as usize, 1, info as usize]) };
            }
            NIL
        }
    }
}
macro_rules! makes {
    ($($f:ident($($a:ident),*) $kind:ident $name:expr, $value:expr;)*) => { $(extern "C-unwind" fn $f(_: Id, _: Sel, $($a: Id),*) -> Id {
        $(let $a = string($a).unwrap_or_default();)*
        new($kind, $name, $value)
    })* };
}
makes! {
    m_document() IS_DOCUMENT "", "";
    m_element(n) IS_ELEMENT &n, "";
    m_attribute(n, v) IS_ATTRIBUTE &n, &v;
    m_space(n, v) IS_NAMESPACE &(if n.is_empty() { "xmlns".to_owned() } else { format!("xmlns:{n}") }), &v;
    m_instruction(n, v) IS_INSTRUCTION &n, &v;
    m_comment(v) IS_COMMENT "", &v;
    m_text(v) IS_TEXT "", &v;
}
extern "C-unwind" fn m_element_value(_: Id, s: Sel, n: Id, v: Id) -> Id {
    let e = new(IS_ELEMENT, &string(n).unwrap_or_default(), "");
    n_set_value(e, s, v);
    e
}
extern "C-unwind" fn m_element_uri(_: Id, s: Sel, n: Id, u: Id) -> Id {
    let e = new(IS_ELEMENT, &string(n).unwrap_or_default(), "");
    n_set_uri(e, s, u);
    e
}
extern "C-unwind" fn m_element_children(_: Id, s: Sel, n: Id, all: Id, attributes: Id) -> Id {
    let e = new(IS_ELEMENT, &string(n).unwrap_or_default(), "");
    e_set_attributes(e, s, attributes);
    e_set_children(e, s, all);
    e
}
extern "C-unwind" fn m_document_root(_: Id, s: Sel, r: Id) -> Id {
    let d = new(IS_DOCUMENT, "", "");
    d_set_root(d, s, r);
    d
}

fn attribute(n: Id, name: &str) -> Option<Held> {
    at(n, |n| n.attributes.clone()).into_iter().find(|a| at(a.get(), |a| a.name == name))
}
extern "C-unwind" fn e_init(this: Id, _: Sel, name: Id) -> Id {
    let name = string(name).unwrap_or_default();
    at(this, |n| (n.kind, n.name) = (IS_ELEMENT, name));
    this
}
extern "C-unwind" fn e_init_value(this: Id, s: Sel, name: Id, v: Id) -> Id {
    e_init(this, s, name);
    n_set_value(this, s, v);
    this
}
extern "C-unwind" fn e_init_uri(this: Id, s: Sel, name: Id, u: Id) -> Id {
    e_init(this, s, name);
    n_set_uri(this, s, u);
    this
}
extern "C-unwind" fn e_init_text(this: Id, _: Sel, s: Id, error: *mut Id) -> Id {
    match load(&string(s).unwrap_or_default(), 0) {
        Ok(d) => {
            let r = children(d).into_iter().find(|c| kind(c.get()) == IS_ELEMENT).unwrap_or_default();
            let (name, all, attributes) = at(r.get(), |r| (r.name.clone(), std::mem::take(&mut r.children), std::mem::take(&mut r.attributes)));
            all.iter().chain(&attributes).for_each(|c| at(c.get(), |c| c.parent = Weak::new(this)));
            at(this, |n| (n.kind, n.name, n.children, n.attributes) = (IS_ELEMENT, name, all, attributes));
            this
        }
        Err(e) => fails(this, e, error),
    }
}
fn fails(this: Id, e: Id, error: *mut Id) -> Id {
    if !error.is_null() {
        unsafe { *error = e };
    }
    obuntu_abi_objc::dispatch::objc_release(this);
    NIL
}
extern "C-unwind" fn e_named(this: Id, _: Sel, name: Id) -> Id {
    let name = string(name).unwrap_or_default();
    listed(children(this).into_iter().filter(|c| at(c.get(), |c| c.kind == IS_ELEMENT && c.name == name)).collect())
}
extern "C-unwind" fn e_named_uri(this: Id, s: Sel, name: Id, uri: Id) -> Id {
    let (name, uri) = (string(name).unwrap_or_default(), string(uri));
    listed(children(this).into_iter().filter(|c| at(c.get(), |c| c.kind == IS_ELEMENT && local(&c.name) == local(&name)) && string(n_uri(c.get(), s)) == uri).collect())
}
fn of_kind(this: Id, k: usize) -> Vec<Held> {
    at(this, |n| n.attributes.clone()).into_iter().filter(|a| kind(a.get()) == k).collect()
}
extern "C-unwind" fn e_attributes(this: Id, _: Sel) -> Id {
    let all = of_kind(this, IS_ATTRIBUTE);
    if all.is_empty() { NIL } else { listed(all) }
}
extern "C-unwind" fn e_spaces(this: Id, _: Sel) -> Id {
    let all = of_kind(this, IS_NAMESPACE);
    if all.is_empty() { NIL } else { listed(all) }
}
extern "C-unwind" fn e_attribute(this: Id, _: Sel, name: Id) -> Id {
    string(name).and_then(|n| attribute(this, &n)).map_or(NIL, given)
}
extern "C-unwind" fn e_put_attribute(this: Id, _: Sel, a: Id) {
    put_attribute(this, a);
}
extern "C-unwind" fn e_remove_attribute(this: Id, _: Sel, name: Id) {
    if let Some(a) = string(name).and_then(|n| attribute(this, &n)) {
        detach_node(a.get());
    }
}
extern "C-unwind" fn e_set_attributes(this: Id, _: Sel, all: Id) {
    for a in of_kind(this, IS_ATTRIBUTE) {
        detach_node(a.get());
    }
    list(all).into_iter().for_each(|a| put_attribute(this, a));
}
extern "C-unwind" fn e_set_table(this: Id, s: Sel, d: Id) {
    e_set_attributes(this, s, NIL);
    for k in list(send(d, "allKeys", &[])) {
        let v = send(d, "objectForKey:", &[k as usize]);
        put_attribute(this, new(IS_ATTRIBUTE, &string(k).unwrap_or_default(), &string(v).or_else(|| string(send(v, "description", &[]))).unwrap_or_default()));
    }
}
extern "C-unwind" fn e_add(this: Id, _: Sel, c: Id) {
    put(this, usize::MAX, c);
}
extern "C-unwind" fn e_insert(this: Id, _: Sel, c: Id, i: usize) {
    put(this, i, c);
}
extern "C-unwind" fn e_insert_all(this: Id, _: Sel, all: Id, i: usize) {
    list(all).into_iter().enumerate().for_each(|(n, c)| put(this, i + n, c));
}
extern "C-unwind" fn e_remove(this: Id, _: Sel, i: usize) {
    if let Some(c) = children(this).get(i) {
        detach_node(c.get());
    }
}
extern "C-unwind" fn e_replace(this: Id, s: Sel, i: usize, c: Id) {
    e_remove(this, s, i);
    put(this, i, c);
}
extern "C-unwind" fn e_set_children(this: Id, s: Sel, all: Id) {
    let all: Vec<Held> = list(all).into_iter().map(Held::new).collect();
    children(this).iter().for_each(|c| detach_node(c.get()));
    all.iter().for_each(|c| e_add(this, s, c.get()));
}

fn take_over(this: Id, all: &str, how: usize, error: *mut Id) -> Id {
    match pooled(|| load(all, how).map(Held::new).map_err(Held::new)) {
        Ok(d) => {
            let (list, version, encoding, alone) = at(d.get(), |d| (std::mem::take(&mut d.children), d.version.clone(), d.encoding.clone(), d.standalone));
            list.iter().for_each(|c| at(c.get(), |c| c.parent = Weak::new(this)));
            at(this, |n| (n.kind, n.children, n.version, n.encoding, n.standalone) = (IS_DOCUMENT, list, version, encoding, alone));
            this
        }
        Err(e) => fails(this, given(e), error),
    }
}
extern "C-unwind" fn d_init(this: Id, _: Sel) -> Id {
    at(this, |n| n.kind = IS_DOCUMENT);
    this
}
extern "C-unwind" fn d_init_data(this: Id, _: Sel, d: Id, how: usize, error: *mut Id) -> Id {
    take_over(this, &decode(&nsdata_to_vec(d).unwrap_or_default()), how, error)
}
extern "C-unwind" fn d_init_text(this: Id, _: Sel, s: Id, how: usize, error: *mut Id) -> Id {
    take_over(this, &string(s).unwrap_or_default(), how, error)
}
extern "C-unwind" fn d_init_url(this: Id, _: Sel, url: Id, how: usize, error: *mut Id) -> Id {
    let d = send(class("NSData"), "dataWithContentsOfURL:options:error:", &[url as usize, 0, error as usize]);
    if d.is_null() {
        obuntu_abi_objc::dispatch::objc_release(this);
        return NIL;
    }
    d_init_data(this, std::ptr::null(), d, how, error)
}
extern "C-unwind" fn d_init_root(this: Id, s: Sel, r: Id) -> Id {
    d_init(this, s);
    d_set_root(this, s, r);
    this
}
extern "C-unwind" fn d_root(this: Id, _: Sel) -> Id {
    children(this).into_iter().find(|c| kind(c.get()) == IS_ELEMENT).map_or(NIL, given)
}
extern "C-unwind" fn d_set_root(this: Id, _: Sel, r: Id) {
    let all = children(this);
    let i = all.iter().position(|c| kind(c.get()) == IS_ELEMENT);
    if let Some(i) = i {
        detach_node(all[i].get());
    }
    put(this, i.unwrap_or(usize::MAX), r);
}
extern "C-unwind" fn d_data(this: Id, s: Sel) -> Id {
    d_data_how(this, s, SHORT)
}
extern "C-unwind" fn d_data_how(this: Id, _: Sel, how: usize) -> Id {
    // It is written in these letters, whatever it was in before.
    let old = at(this, |n| std::mem::replace(&mut n.encoding, "UTF-8".into()));
    let t = written(this, how);
    if old.is_empty() {
        at(this, |n| n.encoding = old);
    }
    objc_autorelease(nsdata_from_bytes(t.as_bytes()))
}
macro_rules! words {
    ($($get:ident $set:ident $field:ident;)*) => { $(
        extern "C-unwind" fn $get(this: Id, _: Sel) -> Id {
            some(at(this, |n| n.$field.clone()))
        }
        extern "C-unwind" fn $set(this: Id, _: Sel, v: Id) {
            let v = string(v).unwrap_or_default();
            at(this, |n| n.$field = v);
        }
    )* };
}
words! {
    d_version d_set_version version;
    d_encoding d_set_encoding encoding;
}
extern "C-unwind" fn d_alone(this: Id, _: Sel) -> bool {
    at(this, |n| n.standalone)
}
extern "C-unwind" fn d_set_alone(this: Id, _: Sel, v: bool) {
    at(this, |n| n.standalone = v);
}

pub fn register() {
    let n = define::<Node>(NODE, "NSObject");
    class_methods(n, &[
        ("document", m_document as P), ("documentWithRootElement:", m_document_root as P), ("elementWithName:", m_element as P), ("elementWithName:stringValue:", m_element_value as P), ("elementWithName:URI:", m_element_uri as P),
        ("elementWithName:children:attributes:", m_element_children as P), ("attributeWithName:stringValue:", m_attribute as P), ("namespaceWithName:stringValue:", m_space as P), ("processingInstructionWithName:stringValue:", m_instruction as P),
        ("commentWithStringValue:", m_comment as P), ("textWithStringValue:", m_text as P),
    ]);
    methods(n, &[
        ("initWithKind:", n_init as P), ("initWithKind:options:", n_init_how as P), ("kind", n_kind as P), ("name", n_name as P), ("setName:", n_set_name as P), ("localName", n_local as P), ("prefix", n_prefix as P),
        ("stringValue", n_value as P), ("setStringValue:", n_set_value as P), ("objectValue", n_value as P), ("setObjectValue:", n_set_value as P), ("URI", n_uri as P), ("setURI:", n_set_uri as P),
        ("children", n_children as P), ("childCount", n_count as P), ("childAtIndex:", n_child as P), ("parent", n_parent as P), ("rootDocument", n_document as P), ("nextSibling", n_next as P), ("previousSibling", n_before as P),
        ("index", n_index as P), ("level", n_level as P), ("detach", n_detach as P), ("XMLString", n_written as P), ("description", n_written as P), ("XMLStringWithOptions:", n_written_how as P), ("copyWithZone:", n_copy as P),
        ("isEqual:", n_equal as P), ("hash", n_hash as P), ("nodesForXPath:error:", n_find as P),
    ]);
    let tree: &[(&str, P)] = &[("addChild:", e_add as P), ("insertChild:atIndex:", e_insert as P), ("insertChildren:atIndex:", e_insert_all as P), ("removeChildAtIndex:", e_remove as P), ("replaceChildAtIndex:withNode:", e_replace as P), ("setChildren:", e_set_children as P)];
    let e = define::<Node>(ELEMENT, NODE);
    methods(e, tree);
    methods(e, &[
        ("initWithName:", e_init as P), ("initWithName:stringValue:", e_init_value as P), ("initWithName:URI:", e_init_uri as P), ("initWithXMLString:error:", e_init_text as P), ("elementsForName:", e_named as P), ("elementsForLocalName:URI:", e_named_uri as P),
        ("attributes", e_attributes as P), ("setAttributes:", e_set_attributes as P), ("setAttributesWithDictionary:", e_set_table as P), ("setAttributesAsDictionary:", e_set_table as P), ("attributeForName:", e_attribute as P), ("addAttribute:", e_put_attribute as P),
        ("removeAttributeForName:", e_remove_attribute as P), ("namespaces", e_spaces as P), ("addNamespace:", e_put_attribute as P),
    ]);
    let d = define::<Node>(DOCUMENT, NODE);
    methods(d, tree);
    methods(d, &[
        ("init", d_init as P), ("initWithData:options:error:", d_init_data as P), ("initWithXMLString:options:error:", d_init_text as P), ("initWithContentsOfURL:options:error:", d_init_url as P), ("initWithRootElement:", d_init_root as P),
        ("rootElement", d_root as P), ("setRootElement:", d_set_root as P), ("XMLData", d_data as P), ("XMLDataWithOptions:", d_data_how as P), ("version", d_version as P), ("setVersion:", d_set_version as P),
        ("characterEncoding", d_encoding as P), ("setCharacterEncoding:", d_set_encoding as P), ("isStandalone", d_alone as P), ("setStandalone:", d_set_alone as P),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_document_is_read_searched_changed_and_written() {
        crate::init_foundation_classes();
        pooled(|| {
            let feed = "<?xml version=\"1.0\" encoding=\"utf-8\"?><rss xmlns:sparkle='urn:s'><channel>\n <item><title>1 &amp; 1</title><enclosure url='a' sparkle:version='10'/></item>\n <item><title>Two</title><enclosure url='b' sparkle:version='20'/></item></channel></rss>";
            let of = |s: &str, e: *mut Id| objc_autorelease(send(send(class(DOCUMENT), "alloc", &[]), "initWithXMLString:options:error:", &[text(s) as usize, 0, e as usize]));
            let d = of(feed, std::ptr::null_mut());
            let find = |p: &str| {
                let all = send(d, "nodesForXPath:error:", &[text(p) as usize, 0]);
                (!all.is_null()).then(|| list(all).into_iter().map(|n| string(send(n, "stringValue", &[])).unwrap()).collect::<Vec<_>>())
            };
            assert_eq!(find("/rss/channel/item/title").unwrap(), ["1 & 1", "Two"]);
            assert_eq!(find("//enclosure/@sparkle:version").unwrap(), ["10", "20"]);
            assert_eq!(find("//item[2]/title/text() | //item[1]/title").unwrap(), ["1 & 1", "Two"]);
            assert_eq!(find("//item[enclosure/@url='b' and not(@no)]/title").unwrap(), ["Two"]);
            assert_eq!(find("//title[last()]/../enclosure[@url]/@url").unwrap(), ["a", "b"]);
            assert_eq!(find("//title[contains(.,'T')]"), None);
            assert!(find("/no").unwrap().is_empty());
            let root = send(d, "rootElement", &[]);
            let item = send(send(root, "childAtIndex:", &[0]), "childAtIndex:", &[1]);
            let e = list(send(item, "elementsForName:", &[text("enclosure") as usize]))[0];
            let a = send(e, "attributeForName:", &[text("sparkle:version") as usize]);
            assert_eq!((string(send(a, "URI", &[])).as_deref(), string(send(a, "localName", &[])).as_deref(), send(item, "level", &[]) as usize), (Some("urn:s"), Some("version"), 3));
            let new = send(class(NODE), "elementWithName:stringValue:", &[text("note") as usize, text("<b>") as usize]);
            send(new, "addAttribute:", &[send(class(NODE), "attributeWithName:stringValue:", &[text("q") as usize, text("\"") as usize]) as usize]);
            send(item, "insertChild:atIndex:", &[new as usize, 0]);
            assert_eq!(string(send(new, "XMLString", &[])).as_deref(), Some("<note q=\"&quot;\">&lt;b&gt;</note>"));
            assert_eq!((send(new, "parent", &[]), send(new, "rootDocument", &[])), (item, d));
            let again = decode(&nsdata_to_vec(send(d, "XMLData", &[])).unwrap());
            assert_eq!(string(send(of(&again, std::ptr::null_mut()), "XMLString", &[])), string(send(d, "XMLString", &[])).map(|s| s.replace("utf-8", "UTF-8")));
            send(new, "detach", &[]);
            assert_eq!(send(item, "childCount", &[]) as usize, 2);
            let copy = objc_autorelease(send(item, "copy", &[]));
            assert!(asks(copy, "isEqual:", &[item as usize]) && send(copy, "parent", &[]).is_null());
            assert_eq!(string(send(send(class(NODE), "elementWithName:", &[text("a") as usize]), "XMLStringWithOptions:", &[SHORT])).as_deref(), Some("<a/>"));
            let mut e = NIL;
            assert!(objc_is_nil(of("<a><b></a>", &mut e)) && send(e, "code", &[]) as usize == 76);
        });
    }
    fn objc_is_nil(o: Id) -> bool {
        o.is_null()
    }
}
