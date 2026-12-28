//! `NSPredicate`, its compound and comparison kinds, and `NSExpression`: the format language,
//! and asking objects about it through key-value coding.

use crate::calendar::Held;
use crate::collections::{nsarray_from_vec, nsarray_to_vec, nsdict_to_pairs};
use crate::payload::{add_class_method, add_method, alloc_with_payload, define_class, get_class, objc_objects_equal, payload_ref, set_payload};
use crate::strings::{nsstring_from_str, nsstring_to_string};
use crate::strings_ext::fold;
use crate::values::{nsnumber_bool, nsnumber_double, nsnumber_int, nsnumber_to_val, NumberVal};
use obuntu_abi_objc::blocks::{block_copy, block_release};
use obuntu_abi_objc::dispatch::{objc_autorelease, objc_retain};
use obuntu_abi_objc::runtime::{class_getMethodImplementation, objc_msgSend, objc_opt_isKindOfClass, object_getClass, ObjcClass};
use obuntu_abi_objc::selector::intern_sel;
use obuntu_abi_objc::variadic::{EntryFrame, VaArgs};
use obuntu_abi_objc::variadic_entry;
use std::cmp::Ordering;
use std::ffi::{c_char, c_void};
use std::sync::Arc;

type Id = *mut c_void;
type Sel = *const c_char;
type P = *const c_void;
const NIL: Id = std::ptr::null_mut();

fn send(o: Id, m: &str, a: &[Id]) -> Id {
    let arg = |i: usize| a.get(i).map_or(0, |x| *x as usize);
    objc_msgSend(o, intern_sel(m), arg(0), arg(1), arg(2), arg(3))
}
fn text(s: &str) -> Id {
    objc_autorelease(nsstring_from_str(s))
}
fn number(v: f64) -> Id {
    objc_autorelease(if v.fract() == 0.0 && v.abs() < 9.0e15 { nsnumber_int(v as i64) } else { nsnumber_double(v) })
}
fn boolean(v: bool) -> Id {
    objc_autorelease(nsnumber_bool(v))
}
fn is_a(o: Id, class: &str) -> bool {
    !o.is_null() && objc_opt_isKindOfClass(o, get_class(class))
}
fn value(o: Id) -> Option<f64> {
    if o.is_null() { None } else { nsnumber_to_val(o).map(|n| n.as_f64()) }
}
fn string(o: Id) -> Option<String> {
    if o.is_null() { None } else { nsstring_to_string(o) }
}
/// The members of an array, set or ordered set, or a dictionary's values.
fn members(o: Id) -> Option<Vec<Id>> {
    if o.is_null() {
        return None;
    }
    crate::collections::members(o).or_else(|| nsdict_to_pairs(o).map(|p| p.into_iter().map(|(_, v)| v).collect()))
}

// ---------------------------------------------------------------- What a predicate says

#[derive(Clone)]
enum Expr {
    Constant(Held),
    Itself,
    /// `of.path`, or the path of the object itself.
    Path(Option<Arc<Expr>>, String),
    Variable(String),
    List(Vec<Expr>),
    /// `sum:`, `add:to:`, … as `NSExpression` names its functions.
    Function(String, Vec<Expr>),
    /// `collection[index]`; the index may be `FIRST`, `LAST` or `SIZE`.
    Index(Arc<Expr>, Arc<Expr>),
    /// The members of a collection for which the predicate holds with the variable set to them.
    Subquery(Arc<Expr>, String, Arc<Pred>),
    Block(Block, Vec<Expr>),
}
#[derive(Clone)]
struct Block(Arc<Kept>);
struct Kept(usize);
impl Drop for Kept {
    fn drop(&mut self) {
        block_release(self.0 as Id);
    }
}
impl Block {
    fn new(b: Id) -> Block {
        Block(Arc::new(Kept(block_copy(b) as usize)))
    }
    fn call(&self, args: &[Id]) -> u64 {
        let b = self.0 .0;
        let mut all = vec![b as u64];
        all.extend(args.iter().map(|a| *a as u64));
        obuntu_abi_darwin::guest_call::call_c(unsafe { *((b + 16) as *const usize) }, &all)
    }
}

/// `NSPredicateOperatorType`.
const OPERATORS: [&str; 12] = ["<", "<=", ">", ">=", "==", "!=", "MATCHES", "LIKE", "BEGINSWITH", "ENDSWITH", "IN", "CONTAINS"];
const LESS: usize = 0;
const EQUAL: usize = 4;
const NOT_EQUAL: usize = 5;
const MATCHES: usize = 6;
const LIKE: usize = 7;
const BEGINS: usize = 8;
const ENDS: usize = 9;
const IN: usize = 10;
/// As Foundation numbers them these two are 99 and 100.
const CONTAINS: usize = 11;
const BETWEEN: usize = 12;
const CUSTOM: usize = 13;

#[derive(Clone)]
struct Comparison {
    left: Expr,
    right: Expr,
    operator: usize,
    /// `NSComparisonPredicateOptions`: case, diacritic insensitive.
    options: usize,
    /// Direct, all, any.
    modifier: usize,
    selector: usize,
}
#[derive(Clone)]
enum Pred {
    And(Vec<Pred>),
    Or(Vec<Pred>),
    Not(Vec<Pred>),
    Compare(Comparison),
    Fixed(bool),
    Block(Block),
    /// A predicate object of the app's own.
    Object(Held),
}

/// Values for `$name`s.
#[derive(Clone, Default)]
struct Scope(Vec<(String, Held)>);
impl Scope {
    fn of(bindings: Id) -> Scope {
        let pairs = if bindings.is_null() { Vec::new() } else { nsdict_to_pairs(bindings).unwrap_or_default() };
        Scope(pairs.into_iter().filter_map(|(k, v)| Some((string(k)?, Held::new(v)))).collect())
    }
    fn with(&self, name: &str, v: Id) -> Scope {
        let mut s = self.clone();
        s.0.push((name.to_owned(), Held::new(v)));
        s
    }
    fn dictionary(&self) -> Id {
        let pairs = self.0.iter().map(|(k, v)| (text(k), v.get())).collect();
        objc_autorelease(crate::collections::nsdict_from_pairs(pairs))
    }
}

fn wrong(what: &str) -> ! {
    crate::extras::raise("NSInvalidArgumentException", what);
    unreachable!("an exception was thrown")
}

// ---------------------------------------------------------------- Evaluation

/// The value at a key path. Collections answer for each of their members.
fn value_at(object: Id, path: &str) -> Id {
    let mut o = object;
    let mut parts = path.split('.').peekable();
    while let Some(key) = parts.next() {
        if o.is_null() {
            return NIL;
        }
        if key == "self" || key == "SELF" {
            continue;
        }
        let items = if is_a(o, "NSDictionary") { None } else { members(o) };
        o = match (items, key.strip_prefix('@')) {
            (Some(items), Some("count")) => number(items.len() as f64),
            (Some(_), Some(operator)) => {
                // `@sum.price`: the operator over what the rest of the path gives.
                let rest: Vec<&str> = parts.by_ref().collect();
                let of = if rest.is_empty() { o } else { value_at(o, &rest.join(".")) };
                aggregate(operator, of)
            }
            (Some(items), None) => {
                let values = items.into_iter().map(|i| value_at(i, key)).map(|v| if v.is_null() { crate::json::nsnull_singleton() } else { v });
                objc_autorelease(nsarray_from_vec(values.collect()))
            }
            _ => send(o, "valueForKey:", &[text(key)]),
        };
    }
    o
}
fn aggregate(name: &str, of: Id) -> Id {
    let items = members(of).unwrap_or_default();
    let numbers: Vec<f64> = items.iter().filter_map(|&i| value(i)).collect();
    let extreme = |want: Ordering| {
        let best = items.iter().copied().filter(|i| !i.is_null()).reduce(|a, b| if order(b, a) == Some(want) { b } else { a });
        best.unwrap_or(NIL)
    };
    match name {
        "count" => number(items.len() as f64),
        "sum" => number(numbers.iter().sum()),
        "avg" | "average" if numbers.is_empty() => NIL,
        "avg" | "average" => number(numbers.iter().sum::<f64>() / numbers.len() as f64),
        "min" => extreme(Ordering::Less),
        "max" => extreme(Ordering::Greater),
        "distinctUnionOfObjects" => {
            let mut out: Vec<Id> = Vec::new();
            for i in items {
                if !out.iter().any(|&o| objc_objects_equal(o, i)) {
                    out.push(i);
                }
            }
            objc_autorelease(nsarray_from_vec(out))
        }
        "unionOfObjects" => of,
        _ => wrong(&format!("unsupported collection operator @{name}")),
    }
}
/// How two objects compare, if they can be compared.
fn order(a: Id, b: Id) -> Option<Ordering> {
    if a.is_null() || b.is_null() {
        return None;
    }
    if let (Some(x), Some(y)) = (value(a), value(b)) {
        return x.partial_cmp(&y);
    }
    // A number and a text do not compare, nor other mixtures.
    if value(a).is_some() != value(b).is_some() || string(a).is_some() != string(b).is_some() {
        return None;
    }
    let sel = intern_sel("compare:");
    (!class_getMethodImplementation(object_getClass(a), sel).is_null()).then(|| (send(a, "compare:", &[b]) as i32).cmp(&0))
}

impl Expr {
    fn value(&self, object: Id, scope: &Scope) -> Id {
        match self {
            Expr::Constant(c) => c.get(),
            Expr::Itself => object,
            Expr::Path(None, path) => value_at(object, path),
            Expr::Path(Some(of), path) => value_at(of.value(object, scope), path),
            Expr::Variable(name) => match scope.0.iter().rev().find(|(n, _)| n == name) {
                Some((_, v)) => v.get(),
                None => wrong(&format!("Can't get value for '{name}' in bindings.")),
            },
            Expr::List(items) => objc_autorelease(nsarray_from_vec(items.iter().map(|i| i.value(object, scope)).filter(|v| !v.is_null()).collect())),
            Expr::Function(name, args) => {
                let values: Vec<Id> = args.iter().map(|a| a.value(object, scope)).collect();
                function(name, &values)
            }
            Expr::Index(of, index) => {
                let (of, index) = (of.value(object, scope), index.value(object, scope));
                if let Some(d) = Some(of).filter(|&d| is_a(d, "NSDictionary")) {
                    return send(d, "objectForKey:", &[index]);
                }
                let items = members(of).unwrap_or_default();
                let at = match string(index).as_deref() {
                    Some("FIRST") => 0,
                    Some("LAST") => items.len().wrapping_sub(1),
                    Some("SIZE") => return number(items.len() as f64),
                    _ => value(index).unwrap_or(-1.0) as usize,
                };
                items.get(at).copied().unwrap_or(NIL)
            }
            Expr::Subquery(of, name, pred) => {
                let items = members(of.value(object, scope)).unwrap_or_default();
                objc_autorelease(nsarray_from_vec(items.into_iter().filter(|&i| pred.holds(i, &scope.with(name, i))).collect()))
            }
            Expr::Block(b, args) => {
                let values = args.iter().map(|a| a.value(object, scope)).collect();
                b.call(&[object, objc_autorelease(nsarray_from_vec(values)), NIL]) as Id
            }
        }
    }

    fn written(&self) -> String {
        const SIGNS: [(&str, &str); 5] = [("add:to:", "+"), ("from:subtract:", "-"), ("multiply:by:", "*"), ("divide:by:", "/"), ("raise:toPower:", "**")];
        match self {
            Expr::Constant(c) => constant_written(c.get()),
            Expr::Itself => "SELF".into(),
            Expr::Path(None, p) => p.clone(),
            Expr::Path(Some(of), p) => format!("{}.{p}", of.written()),
            Expr::Variable(v) => format!("${v}"),
            Expr::List(l) => format!("{{{}}}", l.iter().map(Expr::written).collect::<Vec<_>>().join(", ")),
            Expr::Index(of, i) => format!("{}[{}]", of.written(), i.written().trim_matches('"')),
            Expr::Subquery(of, v, p) => format!("SUBQUERY({}, ${v}, {})", of.written(), p.written(false)),
            Expr::Block(..) => "BLOCK".into(),
            Expr::Function(n, a) => match SIGNS.iter().find(|(f, _)| f == n) {
                Some((_, sign)) if a.len() == 2 => format!("({} {sign} {})", a[0].written(), a[1].written()),
                _ => format!("{}({})", n.trim_end_matches(':'), a.iter().map(Expr::written).collect::<Vec<_>>().join(", ")),
            },
        }
    }
    fn bound(&self, scope: &Scope) -> Expr {
        let all = |v: &[Expr]| v.iter().map(|e| e.bound(scope)).collect();
        match self {
            Expr::Variable(n) => scope.0.iter().find(|(m, _)| m == n).map_or(self.clone(), |(_, v)| Expr::Constant(v.clone())),
            Expr::Path(Some(of), p) => Expr::Path(Some(Arc::new(of.bound(scope))), p.clone()),
            Expr::List(l) => Expr::List(all(l)),
            Expr::Function(n, a) => Expr::Function(n.clone(), all(a)),
            Expr::Index(a, b) => Expr::Index(Arc::new(a.bound(scope)), Arc::new(b.bound(scope))),
            Expr::Subquery(of, v, p) => Expr::Subquery(Arc::new(of.bound(scope)), v.clone(), Arc::new(p.bound(scope))),
            other => other.clone(),
        }
    }
}
fn constant_written(o: Id) -> String {
    if let Some(s) = string(o) {
        return format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""));
    }
    if o.is_null() {
        return "nil".into();
    }
    if let Some(NumberVal::Bool(b)) = nsnumber_to_val(o) {
        return if b { "1" } else { "0" }.into();
    }
    if let Some(items) = nsarray_to_vec(o) {
        return format!("{{{}}}", items.into_iter().map(constant_written).collect::<Vec<_>>().join(", "));
    }
    string(send(o, "description", &[])).unwrap_or_default()
}

/// The functions `NSExpression` knows by name.
fn function(name: &str, v: &[Id]) -> Id {
    let at = |i: usize| v.get(i).copied().unwrap_or(NIL);
    let n = |i: usize| value(at(i));
    let two = |f: fn(f64, f64) -> f64| match (n(0), n(1)) {
        (Some(a), Some(b)) => number(f(a, b)),
        _ => NIL,
    };
    let one = |f: fn(f64) -> f64| n(0).map_or(NIL, |a| number(f(a)));
    let bits = |f: fn(i64, i64) -> i64| match (n(0), n(1)) {
        (Some(a), Some(b)) => number(f(a as i64, b as i64) as f64),
        _ => NIL,
    };
    // `sum(1, 2)` lists its numbers; `sum(prices)` is given them.
    let listed = || if v.len() == 1 && members(at(0)).is_some() { at(0) } else { objc_autorelease(nsarray_from_vec(v.to_vec())) };
    match name.trim_end_matches(':') {
        "sum" | "count" | "min" | "max" | "average" => aggregate(name.trim_end_matches(':'), listed()),
        "add:to" => two(|a, b| a + b),
        "from:subtract" => two(|a, b| a - b),
        "multiply:by" => two(|a, b| a * b),
        "divide:by" => two(|a, b| a / b),
        "raise:toPower" => two(f64::powf),
        "modulus:by" => two(|a, b| a % b),
        "sqrt" => one(f64::sqrt),
        "ln" => one(f64::ln),
        "log" => one(f64::log10),
        "exp" => one(f64::exp),
        "abs" => one(f64::abs),
        "ceiling" => one(f64::ceil),
        "floor" => one(f64::floor),
        "trunc" => one(f64::trunc),
        "median" => {
            let mut all: Vec<f64> = members(listed()).unwrap_or_default().into_iter().filter_map(value).collect();
            all.sort_by(f64::total_cmp);
            match all.len() {
                0 => NIL,
                l if l % 2 == 1 => number(all[l / 2]),
                l => number((all[l / 2 - 1] + all[l / 2]) / 2.0),
            }
        }
        "bitwiseAnd:with" => bits(|a, b| a & b),
        "bitwiseOr:with" => bits(|a, b| a | b),
        "bitwiseXor:with" => bits(|a, b| a ^ b),
        "leftshift:by" => bits(|a, b| a.wrapping_shl(b as u32)),
        "rightshift:by" => bits(|a, b| a.wrapping_shr(b as u32)),
        "onesComplement" => n(0).map_or(NIL, |a| number(!(a as i64) as f64)),
        "uppercase" => string(at(0)).map_or(NIL, |s| text(&s.to_uppercase())),
        "lowercase" => string(at(0)).map_or(NIL, |s| text(&s.to_lowercase())),
        "length" => string(at(0)).map_or(NIL, |s| number(s.encode_utf16().count() as f64)),
        "now" => send(get_class("NSDate") as Id, "date", &[]),
        "castObject:toType" => match string(at(1)).as_deref() {
            Some("NSDate") => n(0).map_or(at(0), |t| objc_autorelease(crate::url_date::nsdate_from_reference(t))),
            Some("NSNumber") => string(at(0)).and_then(|s| s.trim().parse().ok()).map_or(at(0), number),
            Some("NSString") => text(&string(send(at(0), "description", &[])).unwrap_or_default()),
            other => wrong(&format!("cannot cast to {}", other.unwrap_or("nothing"))),
        },
        // `FUNCTION(object, 'selector:', argument)`: a method of the app's.
        selector => send(at(0), selector, &v[1.min(v.len())..]),
    }
}

fn folded(s: &str, options: usize) -> String {
    // The same bits as `NSStringCompareOptions` has for them.
    let o = (options & 1) | if options & 2 != 0 { 128 } else { 0 };
    s.chars().flat_map(|c| fold(c, o)).collect()
}
/// `*` stands for any text and `?` for a character.
fn like(text: &[char], pattern: &[char]) -> bool {
    let (mut t, mut p, mut star) = (0, 0, None);
    while t < text.len() {
        let escaped = pattern.get(p) == Some(&'\\') && p + 1 < pattern.len();
        match pattern.get(p) {
            Some('*') => {
                star = Some((p, t));
                p += 1;
            }
            Some('?') => (t, p) = (t + 1, p + 1),
            _ if escaped && pattern[p + 1] == text[t] => (t, p) = (t + 1, p + 2),
            Some(&c) if !escaped && c == text[t] => (t, p) = (t + 1, p + 1),
            _ => match star {
                Some((sp, st)) => {
                    (p, t) = (sp + 1, st + 1);
                    star = Some((sp, st + 1));
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

impl Comparison {
    fn holds(&self, object: Id, scope: &Scope) -> bool {
        let (left, right) = (self.left.value(object, scope), self.right.value(object, scope));
        const ALL: usize = 1;
        const ANY: usize = 2;
        match self.modifier {
            ALL => members(left).unwrap_or_default().into_iter().all(|l| self.compares(l, right)),
            ANY => members(left).unwrap_or_default().into_iter().any(|l| self.compares(l, right)),
            _ => self.compares(left, right),
        }
    }
    fn equal(&self, a: Id, b: Id) -> bool {
        let nil = |o: Id| o.is_null() || o == crate::json::nsnull_singleton();
        match (nil(a), nil(b)) {
            (true, true) => return true,
            (false, false) => {}
            _ => return false,
        }
        match (string(a), string(b)) {
            (Some(x), Some(y)) if self.options & 3 != 0 => folded(&x, self.options) == folded(&y, self.options),
            _ => order(a, b).map_or_else(|| objc_objects_equal(a, b), |o| o == Ordering::Equal),
        }
    }
    fn compares(&self, a: Id, b: Id) -> bool {
        let texts = || Some((folded(&string(a)?, self.options), folded(&string(b)?, self.options)));
        match self.operator {
            EQUAL => self.equal(a, b),
            NOT_EQUAL => !self.equal(a, b),
            LESS..=3 => {
                let o = match texts() {
                    Some((x, y)) => Some(x.cmp(&y)),
                    None => order(a, b),
                };
                o.is_some_and(|o| match self.operator {
                    0 => o == Ordering::Less,
                    1 => o != Ordering::Greater,
                    2 => o == Ordering::Greater,
                    _ => o != Ordering::Less,
                })
            }
            MATCHES => string(a).zip(string(b)).is_some_and(|(t, p)| {
                let options = self.options & 1;
                crate::regex::matches_whole(&p, options, &t).unwrap_or_else(|e| wrong(&format!("Can't do regex matching, reason: {e} (pattern {p})")))
            }),
            LIKE => texts().is_some_and(|(t, p)| like(&t.chars().collect::<Vec<_>>(), &p.chars().collect::<Vec<_>>())),
            BEGINS => texts().is_some_and(|(t, p)| t.starts_with(&p)),
            ENDS => texts().is_some_and(|(t, p)| t.ends_with(&p)),
            IN => self.contains(b, a),
            CONTAINS => self.contains(a, b),
            BETWEEN => members(b).is_some_and(|m| m.len() == 2 && order(a, m[0]).is_some_and(Ordering::is_ge) && order(a, m[1]).is_some_and(Ordering::is_le)),
            _ => objc_msgSend(a, self.selector as Sel, b as usize, 0, 0, 0) as usize & 0xff != 0,
        }
    }
    fn contains(&self, whole: Id, part: Id) -> bool {
        match (string(whole), string(part)) {
            (Some(w), Some(p)) => folded(&w, self.options).contains(&folded(&p, self.options)),
            _ => members(whole).is_some_and(|m| m.into_iter().any(|i| self.equal(i, part))),
        }
    }
    fn written(&self) -> String {
        let modifier = ["", "ALL ", "ANY "][self.modifier.min(2)];
        let options = [(1, 'c'), (2, 'd'), (4, 'n'), (8, 'l')].iter().filter(|(b, _)| self.options & b != 0).map(|(_, c)| *c).collect::<String>();
        let options = if options.is_empty() { options } else { format!("[{options}]") };
        let operator = match self.operator {
            BETWEEN => "BETWEEN".to_owned(),
            CUSTOM => unsafe { std::ffi::CStr::from_ptr(self.selector as Sel) }.to_string_lossy().into_owned(),
            o => OPERATORS[o].to_owned(),
        };
        format!("{modifier}{} {operator}{options} {}", self.left.written(), self.right.written())
    }
}

impl Pred {
    fn holds(&self, object: Id, scope: &Scope) -> bool {
        match self {
            Pred::And(all) => all.iter().all(|p| p.holds(object, scope)),
            Pred::Or(any) => any.iter().any(|p| p.holds(object, scope)),
            Pred::Not(all) => !all.iter().all(|p| p.holds(object, scope)),
            Pred::Compare(c) => c.holds(object, scope),
            Pred::Fixed(b) => *b,
            Pred::Block(b) => b.call(&[object, scope.dictionary()]) & 0xff != 0,
            Pred::Object(o) => send(o.get(), "evaluateWithObject:substitutionVariables:", &[object, scope.dictionary()]) as usize & 0xff != 0,
        }
    }
    /// `inner`: it is part of a larger one, so it may need parentheses.
    fn written(&self, inner: bool) -> String {
        let joined = |v: &[Pred], by: &str| {
            let all = v.iter().map(|p| p.written(true)).collect::<Vec<_>>().join(by);
            if inner && v.len() > 1 { format!("({all})") } else { all }
        };
        match self {
            Pred::And(v) if v.is_empty() => "TRUEPREDICATE".into(),
            Pred::Or(v) if v.is_empty() => "FALSEPREDICATE".into(),
            Pred::And(v) => joined(v, " AND "),
            Pred::Or(v) => joined(v, " OR "),
            Pred::Not(v) => format!("NOT {}", v.iter().map(|p| p.written(true)).collect::<Vec<_>>().join(" AND ")),
            Pred::Compare(c) => c.written(),
            Pred::Fixed(true) => "TRUEPREDICATE".into(),
            Pred::Fixed(false) => "FALSEPREDICATE".into(),
            Pred::Block(b) => format!("BLOCKPREDICATE({:#x})", b.0 .0),
            Pred::Object(o) => string(send(o.get(), "predicateFormat", &[])).unwrap_or_default(),
        }
    }
    fn bound(&self, scope: &Scope) -> Pred {
        let all = |v: &[Pred]| v.iter().map(|p| p.bound(scope)).collect();
        match self {
            Pred::And(v) => Pred::And(all(v)),
            Pred::Or(v) => Pred::Or(all(v)),
            Pred::Not(v) => Pred::Not(all(v)),
            Pred::Compare(c) => Pred::Compare(Comparison { left: c.left.bound(scope), right: c.right.bound(scope), ..c.clone() }),
            Pred::Object(o) => Pred::Object(Held::new(send(o.get(), "predicateWithSubstitutionVariables:", &[scope.dictionary()]))),
            other => other.clone(),
        }
    }
}

// ---------------------------------------------------------------- The format language

#[derive(Clone)]
enum Token {
    Word(String),
    /// An argument given for `%K`: always a key path, even if it reads like a keyword.
    Key(String),
    Constant(Held),
    Variable(String),
    Sign(&'static str),
    End,
}
const SIGNS: [&str; 30] = [
    "==", "=<", "=>", "=", "!=", "<>", "<=", "<", ">=", ">", "&&", "||", "!", "(", ")", "{", "}", "[", "]", ",", "+", "-", "**", "*", "/", ":=", ".", "|", "&", "^",
];

/// What gives the values of `%@` and the like.
enum Arguments<'a> {
    Passed(&'a mut VaArgs),
    Listed(std::vec::IntoIter<Id>),
}
impl Arguments<'_> {
    fn object(&mut self) -> Id {
        match self {
            Arguments::Passed(a) => a.int() as Id,
            Arguments::Listed(l) => l.next().unwrap_or_else(|| wrong("Insufficient arguments for conversion characters specified in format string.")),
        }
    }
    fn number(&mut self, of: impl FnOnce(&mut VaArgs) -> Id) -> Id {
        match self {
            Arguments::Passed(a) => of(a),
            Arguments::Listed(_) => self.object(),
        }
    }
}

fn tokens(format: &str, args: &mut Arguments) -> Vec<Token> {
    let c: Vec<char> = format.chars().collect();
    let mut i = 0;
    let mut out = Vec::new();
    let word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '@' | '#');
    while i < c.len() {
        let start = i;
        match c[i] {
            ch if ch.is_whitespace() => i += 1,
            quote @ ('"' | '\'') => {
                let mut s = String::new();
                i += 1;
                while i < c.len() && c[i] != quote {
                    if c[i] == '\\' && i + 1 < c.len() {
                        i += 1;
                        s.push(match c[i] {
                            'n' => '\n',
                            't' => '\t',
                            'r' => '\r',
                            other => other,
                        });
                    } else {
                        s.push(c[i]);
                    }
                    i += 1;
                }
                if i >= c.len() {
                    wrong(&format!("Unable to parse the format string \"{format}\""));
                }
                i += 1;
                out.push(Token::Constant(Held::new(text(&s))));
            }
            '%' => {
                i += 1;
                let mut long = false;
                while i < c.len() && matches!(c[i], 'l' | 'q' | 'h' | 'z') {
                    long |= c[i] != 'h';
                    i += 1;
                }
                let kind = c.get(i).copied().unwrap_or(' ');
                i += 1;
                out.push(match kind {
                    '@' => Token::Constant(Held::new(args.object())),
                    'K' => Token::Key(string(args.object()).unwrap_or_default()),
                    'd' | 'i' | 'D' => Token::Constant(Held::new(args.number(|a| number(if long { a.int() as i64 as f64 } else { a.int() as i32 as f64 })))),
                    'u' | 'U' | 'x' | 'X' | 'o' => Token::Constant(Held::new(args.number(|a| number(if long { a.int() as f64 } else { a.int() as u32 as f64 })))),
                    'f' | 'F' | 'g' | 'G' | 'e' | 'E' => Token::Constant(Held::new(args.number(|a| objc_autorelease(nsnumber_double(a.double()))))),
                    's' => Token::Constant(Held::new(args.number(|a| {
                        text(&unsafe { std::ffi::CStr::from_ptr(a.int() as *const c_char) }.to_string_lossy())
                    }))),
                    _ => wrong(&format!("Unable to parse the format string \"{format}\"")),
                });
            }
            '$' => {
                i += 1;
                let from = i;
                while i < c.len() && word(c[i]) {
                    i += 1;
                }
                out.push(Token::Variable(c[from..i].iter().collect()));
            }
            d if d.is_ascii_digit() || d == '.' && c.get(i + 1).is_some_and(char::is_ascii_digit) => {
                let hex = d == '0' && matches!(c.get(i + 1), Some('x' | 'X'));
                i += if hex { 2 } else { 0 };
                while i < c.len() && (c[i].is_ascii_hexdigit() && (hex || c[i].is_ascii_digit() || matches!(c[i], 'e' | 'E')) || c[i] == '.' && !hex || matches!(c[i], '+' | '-') && matches!(c[i - 1], 'e' | 'E') && !hex) {
                    i += 1;
                }
                let s: String = c[start..i].iter().collect();
                let v = if hex { i64::from_str_radix(&s[2..], 16).ok().map(|v| v as f64) } else { s.parse().ok() };
                let v = v.unwrap_or_else(|| wrong(&format!("Unable to parse the format string \"{format}\"")));
                out.push(Token::Constant(Held::new(if s.contains('.') { objc_autorelease(nsnumber_double(v)) } else { number(v) })));
            }
            w if word(w) => {
                while i < c.len() && word(c[i]) {
                    i += 1;
                }
                out.push(Token::Word(c[start..i].iter().collect()));
            }
            _ => {
                let rest: String = c[i..c.len().min(i + 2)].iter().collect();
                let sign = SIGNS.iter().filter(|s| rest.starts_with(**s)).max_by_key(|s| s.len());
                let Some(sign) = sign else { wrong(&format!("Unable to parse the format string \"{format}\"")) };
                out.push(Token::Sign(sign));
                i += sign.len();
            }
        }
    }
    out.push(Token::End);
    out
}

struct Parser<'a> {
    format: &'a str,
    tokens: Vec<Token>,
    at: usize,
}
impl Parser<'_> {
    fn fail<T>(&self) -> T {
        wrong(&format!("Unable to parse the format string \"{}\"", self.format))
    }
    fn peek(&self) -> &Token {
        &self.tokens[self.at]
    }
    fn next(&mut self) -> Token {
        let t = self.tokens[self.at].clone();
        self.at = (self.at + 1).min(self.tokens.len() - 1);
        t
    }
    fn sign(&mut self, s: &str) -> bool {
        let found = matches!(self.peek(), Token::Sign(x) if *x == s);
        self.at += found as usize;
        found
    }
    fn word(&mut self, w: &str) -> bool {
        let found = matches!(self.peek(), Token::Word(x) if x.eq_ignore_ascii_case(w));
        self.at += found as usize;
        found
    }
    fn need(&mut self, s: &str) {
        if !self.sign(s) {
            self.fail()
        }
    }

    fn predicate(&mut self) -> Option<Pred> {
        let mut any = vec![self.all()?];
        while self.word("OR") || self.sign("||") {
            any.push(self.all()?);
        }
        Some(if any.len() == 1 { any.remove(0) } else { Pred::Or(any) })
    }
    fn all(&mut self) -> Option<Pred> {
        let mut all = vec![self.not()?];
        while self.word("AND") || self.sign("&&") {
            all.push(self.not()?);
        }
        Some(if all.len() == 1 { all.remove(0) } else { Pred::And(all) })
    }
    fn not(&mut self) -> Option<Pred> {
        if self.word("NOT") || self.sign("!") {
            return Some(Pred::Not(vec![self.not()?]));
        }
        if self.word("TRUEPREDICATE") {
            return Some(Pred::Fixed(true));
        }
        if self.word("FALSEPREDICATE") {
            return Some(Pred::Fixed(false));
        }
        // `(` may begin a predicate or an expression: whichever can be read.
        let start = self.at;
        if self.sign("(") {
            if let Some(p) = self.predicate() {
                if self.sign(")") && self.ends_predicate() {
                    return Some(p);
                }
            }
            self.at = start;
        }
        self.comparison()
    }
    fn ends_predicate(&self) -> bool {
        match self.peek() {
            Token::End | Token::Sign(")" | "&&" | "||" | ",") => true,
            Token::Word(w) => w.eq_ignore_ascii_case("AND") || w.eq_ignore_ascii_case("OR"),
            _ => false,
        }
    }
    fn comparison(&mut self) -> Option<Pred> {
        let (mut modifier, mut negated) = (0, false);
        if self.word("ANY") || self.word("SOME") {
            modifier = 2;
        } else if self.word("ALL") {
            modifier = 1;
        } else if self.word("NONE") {
            (modifier, negated) = (2, true);
        }
        let left = self.expression()?;
        let operator = match self.next() {
            Token::Sign("==" | "=") => EQUAL,
            Token::Sign("!=" | "<>") => NOT_EQUAL,
            Token::Sign("<") => LESS,
            Token::Sign("<=" | "=<") => 1,
            Token::Sign(">") => 2,
            Token::Sign(">=" | "=>") => 3,
            Token::Word(w) => match w.to_ascii_uppercase().as_str() {
                "BETWEEN" => BETWEEN,
                name => OPERATORS.iter().position(|o| *o == name)?,
            },
            _ => return None,
        };
        let mut options = 0;
        let start = self.at;
        if self.sign("[") {
            match self.next() {
                Token::Word(w) if w.chars().all(|c| "cdnlCDNL".contains(c)) && self.sign("]") => {
                    for c in w.to_ascii_lowercase().chars() {
                        options |= 1 << "cdnl".find(c)?;
                    }
                }
                _ => self.at = start,
            }
        }
        let right = self.expression()?;
        let p = Pred::Compare(Comparison { left, right, operator, options, modifier, selector: 0 });
        Some(if negated { Pred::Not(vec![p]) } else { p })
    }

    fn expression(&mut self) -> Option<Expr> {
        let mut left = self.term()?;
        loop {
            let name = if self.sign("+") {
                "add:to:"
            } else if self.sign("-") {
                "from:subtract:"
            } else {
                return Some(left);
            };
            left = Expr::Function(name.into(), vec![left, self.term()?]);
        }
    }
    fn term(&mut self) -> Option<Expr> {
        let mut left = self.power()?;
        loop {
            let name = if self.sign("*") {
                "multiply:by:"
            } else if self.sign("/") {
                "divide:by:"
            } else {
                return Some(left);
            };
            left = Expr::Function(name.into(), vec![left, self.power()?]);
        }
    }
    fn power(&mut self) -> Option<Expr> {
        let base = self.postfix()?;
        if self.sign("**") {
            return Some(Expr::Function("raise:toPower:".into(), vec![base, self.power()?]));
        }
        Some(base)
    }
    fn postfix(&mut self) -> Option<Expr> {
        let mut e = self.primary()?;
        loop {
            if self.sign("[") {
                let index = match self.peek().clone() {
                    Token::Word(w) if matches!(w.to_ascii_uppercase().as_str(), "FIRST" | "LAST" | "SIZE") => {
                        self.at += 1;
                        Expr::Constant(Held::new(text(&w.to_ascii_uppercase())))
                    }
                    _ => self.expression()?,
                };
                self.need("]");
                e = Expr::Index(Arc::new(e), Arc::new(index));
            } else if self.sign(".") {
                let key = match self.next() {
                    Token::Word(w) | Token::Key(w) => w,
                    _ => return None,
                };
                e = match e {
                    Expr::Path(of, p) => Expr::Path(of, format!("{p}.{key}")),
                    Expr::Itself => Expr::Path(None, key),
                    other => Expr::Path(Some(Arc::new(other)), key),
                };
            } else {
                return Some(e);
            }
        }
    }
    fn list(&mut self, end: &str) -> Option<Vec<Expr>> {
        let mut items = Vec::new();
        while !self.sign(end) {
            items.push(self.expression()?);
            if !self.sign(",") {
                self.need(end);
                break;
            }
        }
        Some(items)
    }
    fn primary(&mut self) -> Option<Expr> {
        Some(match self.next() {
            Token::Constant(c) => Expr::Constant(c),
            Token::Variable(v) => Expr::Variable(v),
            Token::Key(k) => Expr::Path(None, k),
            Token::Sign("-") => match self.primary()? {
                Expr::Constant(c) if value(c.get()).is_some() => Expr::Constant(Held::new(number(-value(c.get())?))),
                e => Expr::Function("from:subtract:".into(), vec![Expr::Constant(Held::new(number(0.0))), e]),
            },
            Token::Sign("(") => {
                let e = self.expression()?;
                if !self.sign(")") {
                    return None;
                }
                e
            }
            Token::Sign("{") => Expr::List(self.list("}")?),
            Token::Word(w) => match w.to_ascii_uppercase().as_str() {
                "SELF" => Expr::Itself,
                "NIL" | "NULL" => Expr::Constant(Held::default()),
                "TRUE" | "YES" => Expr::Constant(Held::new(boolean(true))),
                "FALSE" | "NO" => Expr::Constant(Held::new(boolean(false))),
                "SUBQUERY" if self.sign("(") => {
                    let of = self.expression()?;
                    self.need(",");
                    let Token::Variable(v) = self.next() else { return None };
                    self.need(",");
                    let p = self.predicate()?;
                    self.need(")");
                    Expr::Subquery(Arc::new(of), v, Arc::new(p))
                }
                "FUNCTION" if self.sign("(") => {
                    let mut args = self.list(")")?;
                    if args.len() < 2 {
                        return None;
                    }
                    let name = string(args.remove(1).value(NIL, &Scope::default()))?;
                    Expr::Function(name, args)
                }
                "CAST" if self.sign("(") => Expr::Function("castObject:toType:".into(), self.list(")")?),
                "AND" | "OR" | "NOT" | "IN" | "CONTAINS" | "LIKE" | "MATCHES" | "BEGINSWITH" | "ENDSWITH" | "BETWEEN" => return None,
                _ if self.sign("(") => {
                    let args = self.list(")")?;
                    // `now()` and `sum(…)`; those that take two name both, as in `add:to:`.
                    let name = match (w.as_str(), args.len()) {
                        ("modulus", 2) => "modulus:by:".to_owned(),
                        (n, 0) => n.to_owned(),
                        (n, _) => format!("{n}:"),
                    };
                    Expr::Function(name, args)
                }
                _ => Expr::Path(None, w.trim_start_matches('#').to_owned()),
            },
            _ => return None,
        })
    }
}

fn parser<'a>(format: &'a str, args: &mut Arguments) -> Parser<'a> {
    Parser { format, tokens: tokens(format, args), at: 0 }
}
fn parse(format: &str, args: &mut Arguments) -> Pred {
    let mut p = parser(format, args);
    match p.predicate() {
        Some(pred) if matches!(p.peek(), Token::End) => pred,
        _ => p.fail(),
    }
}
fn parse_expression(format: &str, args: &mut Arguments) -> Expr {
    let mut p = parser(format, args);
    match p.expression() {
        Some(e) if matches!(p.peek(), Token::End) => e,
        _ => p.fail(),
    }
}

/// A new (+1) predicate for a format string and its arguments: Swift's `NSPredicate(format:)`.
pub fn predicate_with_format(format: &str, args: &mut VaArgs) -> *mut c_void {
    make(parse(format, &mut Arguments::Passed(args)))
}

// ---------------------------------------------------------------- Objects

fn make(p: Pred) -> Id {
    let class = match &p {
        Pred::And(_) | Pred::Or(_) | Pred::Not(_) => "NSCompoundPredicate",
        Pred::Compare(_) => "NSComparisonPredicate",
        _ => "NSPredicate",
    };
    alloc_with_payload(get_class(class), p)
}
fn new(p: Pred) -> Id {
    objc_autorelease(make(p))
}
/// What a predicate object says. One the app has a class of its own for is asked.
fn of(o: Id) -> Pred {
    let evaluate = intern_sel("evaluateWithObject:substitutionVariables:");
    let ours = class_getMethodImplementation(object_getClass(o), evaluate) == evaluate_with as P
        && class_getMethodImplementation(object_getClass(o), intern_sel("evaluateWithObject:")) == evaluate_plain as P;
    match unsafe { payload_ref::<Pred>(o) } {
        Some(p) if ours => p.clone(),
        _ => Pred::Object(Held::new(o)),
    }
}
fn own(o: Id) -> Pred {
    unsafe { payload_ref::<Pred>(o) }.cloned().unwrap_or(Pred::Fixed(false))
}

extern "C-unwind" fn with_format(f: &EntryFrame) -> u64 {
    let format = string(f.gp[2] as Id).unwrap_or_default();
    new(parse(&format, &mut Arguments::Passed(&mut VaArgs::of_message(f, 3)))) as u64
}
variadic_entry!(e_with_format, with_format);
extern "C-unwind" fn with_format_list(_: Id, _: Sel, format: Id, args: Id) -> Id {
    let list = members(args).unwrap_or_default();
    new(parse(&string(format).unwrap_or_default(), &mut Arguments::Listed(list.into_iter())))
}
extern "C-unwind" fn with_format_arguments(_: Id, _: Sel, format: Id, args: *const c_void) -> Id {
    let mut args = unsafe { VaArgs::in_message_va_list(args) };
    new(parse(&string(format).unwrap_or_default(), &mut Arguments::Passed(&mut args)))
}
extern "C-unwind" fn with_value(_: Id, _: Sel, v: bool) -> Id {
    new(Pred::Fixed(v))
}
extern "C-unwind" fn with_block(_: Id, _: Sel, b: Id) -> Id {
    new(Pred::Block(Block::new(b)))
}
extern "C-unwind" fn evaluate_plain(this: Id, _: Sel, object: Id) -> bool {
    own(this).holds(object, &Scope::default())
}
extern "C-unwind" fn evaluate_with(this: Id, _: Sel, object: Id, bindings: Id) -> bool {
    own(this).holds(object, &Scope::of(bindings))
}
extern "C-unwind" fn format_of(this: Id, _: Sel) -> Id {
    text(&own(this).written(false))
}
extern "C-unwind" fn substituted(this: Id, _: Sel, bindings: Id) -> Id {
    new(own(this).bound(&Scope::of(bindings)))
}
extern "C-unwind" fn copy(this: Id, _: Sel, _zone: usize) -> Id {
    objc_retain(this)
}
extern "C-unwind" fn equal(this: Id, _: Sel, other: Id) -> bool {
    this == other || is_a(other, "NSPredicate") && own(this).written(false) == own(other).written(false)
}
extern "C-unwind" fn hash(this: Id, _: Sel) -> usize {
    send(text(&own(this).written(false)), "hash", &[]) as usize
}

// --- NSCompoundPredicate: not, and, or

fn compound(kind: usize, parts: Id) -> Pred {
    let parts = members(parts).unwrap_or_default().into_iter().map(of).collect();
    match kind {
        0 => Pred::Not(parts),
        1 => Pred::And(parts),
        _ => Pred::Or(parts),
    }
}
extern "C-unwind" fn compound_init(this: Id, _: Sel, kind: usize, parts: Id) -> Id {
    set_payload(this, compound(kind, parts));
    this
}
extern "C-unwind" fn compound_and(_: Id, _: Sel, parts: Id) -> Id {
    new(compound(1, parts))
}
extern "C-unwind" fn compound_or(_: Id, _: Sel, parts: Id) -> Id {
    new(compound(2, parts))
}
extern "C-unwind" fn compound_not(_: Id, _: Sel, part: Id) -> Id {
    new(Pred::Not(vec![of(part)]))
}
extern "C-unwind" fn compound_kind(this: Id, _: Sel) -> usize {
    match own(this) {
        Pred::Not(_) => 0,
        Pred::And(_) => 1,
        _ => 2,
    }
}
extern "C-unwind" fn compound_parts(this: Id, _: Sel) -> Id {
    let (Pred::And(v) | Pred::Or(v) | Pred::Not(v)) = own(this) else { return NIL };
    let object = |p: Pred| match p {
        Pred::Object(o) => objc_autorelease(objc_retain(o.get())),
        p => new(p),
    };
    objc_autorelease(nsarray_from_vec(v.into_iter().map(object).collect()))
}

// --- NSComparisonPredicate

fn operator_from(kind: usize) -> usize {
    match kind {
        99 => CONTAINS,
        100 => BETWEEN,
        11 => CUSTOM,
        k => k.min(IN),
    }
}
fn expression(o: Id) -> Expr {
    unsafe { payload_ref::<Expr>(o) }.cloned().unwrap_or_else(|| Expr::Constant(Held::new(o)))
}
extern "C-unwind" fn comparison_init(this: Id, _: Sel, left: Id, right: Id, modifier: usize, kind: usize, options: usize) -> Id {
    set_payload(this, Pred::Compare(Comparison { left: expression(left), right: expression(right), operator: operator_from(kind), options, modifier, selector: 0 }));
    this
}
extern "C-unwind" fn comparison_make(_: Id, _: Sel, left: Id, right: Id, modifier: usize, kind: usize, options: usize) -> Id {
    new(Pred::Compare(Comparison { left: expression(left), right: expression(right), operator: operator_from(kind), options, modifier, selector: 0 }))
}
extern "C-unwind" fn comparison_make_custom(_: Id, _: Sel, left: Id, right: Id, selector: Sel) -> Id {
    new(Pred::Compare(Comparison { left: expression(left), right: expression(right), operator: CUSTOM, options: 0, modifier: 0, selector: selector as usize }))
}
fn comparison(o: Id) -> Option<Comparison> {
    match own(o) {
        Pred::Compare(c) => Some(c),
        _ => None,
    }
}
extern "C-unwind" fn comparison_left(this: Id, _: Sel) -> Id {
    comparison(this).map_or(NIL, |c| new_expression(c.left))
}
extern "C-unwind" fn comparison_right(this: Id, _: Sel) -> Id {
    comparison(this).map_or(NIL, |c| new_expression(c.right))
}
extern "C-unwind" fn comparison_kind(this: Id, _: Sel) -> usize {
    comparison(this).map_or(0, |c| match c.operator {
        CONTAINS => 99,
        BETWEEN => 100,
        CUSTOM => 11,
        o => o,
    })
}
extern "C-unwind" fn comparison_options(this: Id, _: Sel) -> usize {
    comparison(this).map_or(0, |c| c.options)
}
extern "C-unwind" fn comparison_modifier(this: Id, _: Sel) -> usize {
    comparison(this).map_or(0, |c| c.modifier)
}
extern "C-unwind" fn comparison_selector(this: Id, _: Sel) -> Sel {
    comparison(this).map_or(std::ptr::null(), |c| c.selector as Sel)
}

// --- NSExpression

fn new_expression(e: Expr) -> Id {
    objc_autorelease(alloc_with_payload(get_class("NSExpression"), e))
}
extern "C-unwind" fn expression_format(f: &EntryFrame) -> u64 {
    let format = string(f.gp[2] as Id).unwrap_or_default();
    new_expression(parse_expression(&format, &mut Arguments::Passed(&mut VaArgs::of_message(f, 3)))) as u64
}
variadic_entry!(e_expression_format, expression_format);
extern "C-unwind" fn expression_format_list(_: Id, _: Sel, format: Id, args: Id) -> Id {
    let list = members(args).unwrap_or_default();
    new_expression(parse_expression(&string(format).unwrap_or_default(), &mut Arguments::Listed(list.into_iter())))
}
extern "C-unwind" fn expression_constant(_: Id, _: Sel, v: Id) -> Id {
    new_expression(Expr::Constant(Held::new(v)))
}
extern "C-unwind" fn expression_itself(_: Id, _: Sel) -> Id {
    new_expression(Expr::Itself)
}
extern "C-unwind" fn expression_variable(_: Id, _: Sel, name: Id) -> Id {
    new_expression(Expr::Variable(string(name).unwrap_or_default()))
}
extern "C-unwind" fn expression_path(_: Id, _: Sel, path: Id) -> Id {
    new_expression(Expr::Path(None, string(path).unwrap_or_default()))
}
extern "C-unwind" fn expression_list(_: Id, _: Sel, items: Id) -> Id {
    new_expression(Expr::List(members(items).unwrap_or_default().into_iter().map(expression).collect()))
}
extern "C-unwind" fn expression_function(_: Id, _: Sel, name: Id, args: Id) -> Id {
    let args = members(args).unwrap_or_default().into_iter().map(expression).collect();
    new_expression(Expr::Function(string(name).unwrap_or_default(), args))
}
extern "C-unwind" fn expression_block(_: Id, _: Sel, b: Id, args: Id) -> Id {
    let args = members(args).unwrap_or_default().into_iter().map(expression).collect();
    new_expression(Expr::Block(Block::new(b), args))
}
extern "C-unwind" fn expression_value(this: Id, _: Sel, object: Id, bindings: Id) -> Id {
    expression(this).value(object, &Scope::of(bindings))
}
extern "C-unwind" fn expression_kind(this: Id, _: Sel) -> usize {
    match expression(this) {
        Expr::Constant(_) => 0,
        Expr::Itself => 1,
        Expr::Variable(_) => 2,
        Expr::Path(..) => 3,
        Expr::Function(..) | Expr::Index(..) => 4,
        Expr::Subquery(..) => 13,
        Expr::List(_) => 14,
        Expr::Block(..) => 19,
    }
}
extern "C-unwind" fn expression_constant_value(this: Id, _: Sel) -> Id {
    match expression(this) {
        Expr::Constant(c) => c.get(),
        Expr::List(items) => objc_autorelease(nsarray_from_vec(items.into_iter().map(new_expression).collect())),
        _ => NIL,
    }
}
extern "C-unwind" fn expression_key_path(this: Id, _: Sel) -> Id {
    match expression(this) {
        Expr::Path(_, p) => text(&p),
        _ => NIL,
    }
}
extern "C-unwind" fn expression_variable_name(this: Id, _: Sel) -> Id {
    match expression(this) {
        Expr::Variable(v) | Expr::Subquery(_, v, _) => text(&v),
        _ => NIL,
    }
}
extern "C-unwind" fn expression_function_name(this: Id, _: Sel) -> Id {
    match expression(this) {
        Expr::Function(n, _) => text(&n),
        _ => NIL,
    }
}
extern "C-unwind" fn expression_arguments(this: Id, _: Sel) -> Id {
    match expression(this) {
        Expr::Function(_, a) | Expr::Block(_, a) => objc_autorelease(nsarray_from_vec(a.into_iter().map(new_expression).collect())),
        _ => NIL,
    }
}
extern "C-unwind" fn expression_description(this: Id, _: Sel) -> Id {
    text(&expression(this).written())
}

// --- Collections

fn kept(collection: Id, predicate: Id) -> Vec<Id> {
    let keep = |o: &Id| send(predicate, "evaluateWithObject:", &[*o]) as usize & 0xff != 0;
    members(collection).unwrap_or_default().into_iter().filter(keep).collect()
}
extern "C-unwind" fn array_filtered(this: Id, _: Sel, predicate: Id) -> Id {
    objc_autorelease(nsarray_from_vec(kept(this, predicate)))
}
extern "C-unwind" fn set_filtered(this: Id, _: Sel, predicate: Id) -> Id {
    send(get_class("NSSet") as Id, "setWithArray:", &[objc_autorelease(nsarray_from_vec(kept(this, predicate)))])
}
extern "C-unwind" fn filter(this: Id, _: Sel, predicate: Id) {
    let keep = kept(this, predicate);
    for o in members(this).unwrap_or_default().into_iter().filter(|o| !keep.contains(o)) {
        send(this, if is_a(this, "NSArray") { "removeObjectIdenticalTo:" } else { "removeObject:" }, &[o]);
    }
}

pub fn register() {
    let root = get_class("NSObject");
    let on = |c: *mut ObjcClass, list: &[(&str, P)]| list.iter().for_each(|&(s, f)| add_method(c, s, f));
    let on_class = |c: *mut ObjcClass, list: &[(&str, P)]| list.iter().for_each(|&(s, f)| add_class_method(c, s, f));
    let p = define_class::<Pred>("NSPredicate", root);
    on_class(p, &[
        ("predicateWithFormat:", e_with_format as P), ("predicateWithFormat:argumentArray:", with_format_list as P),
        ("predicateWithFormat:arguments:", with_format_arguments as P), ("predicateWithValue:", with_value as P), ("predicateWithBlock:", with_block as P),
    ]);
    on(p, &[
        ("evaluateWithObject:", evaluate_plain as P), ("evaluateWithObject:substitutionVariables:", evaluate_with as P), ("predicateFormat", format_of as P),
        ("description", format_of as P), ("predicateWithSubstitutionVariables:", substituted as P), ("copyWithZone:", copy as P),
        ("isEqual:", equal as P), ("hash", hash as P),
    ]);
    let c = define_class::<Pred>("NSCompoundPredicate", p);
    on_class(c, &[
        ("andPredicateWithSubpredicates:", compound_and as P), ("orPredicateWithSubpredicates:", compound_or as P), ("notPredicateWithSubpredicate:", compound_not as P),
    ]);
    on(c, &[("initWithType:subpredicates:", compound_init as P), ("compoundPredicateType", compound_kind as P), ("subpredicates", compound_parts as P)]);
    let c = define_class::<Pred>("NSComparisonPredicate", p);
    on_class(c, &[
        ("predicateWithLeftExpression:rightExpression:modifier:type:options:", comparison_make as P),
        ("predicateWithLeftExpression:rightExpression:customSelector:", comparison_make_custom as P),
    ]);
    on(c, &[
        ("initWithLeftExpression:rightExpression:modifier:type:options:", comparison_init as P), ("leftExpression", comparison_left as P),
        ("rightExpression", comparison_right as P), ("predicateOperatorType", comparison_kind as P), ("options", comparison_options as P),
        ("comparisonPredicateModifier", comparison_modifier as P), ("customSelector", comparison_selector as P),
    ]);
    let e = define_class::<Expr>("NSExpression", root);
    on_class(e, &[
        ("expressionWithFormat:", e_expression_format as P), ("expressionWithFormat:argumentArray:", expression_format_list as P),
        ("expressionForConstantValue:", expression_constant as P), ("expressionForEvaluatedObject", expression_itself as P),
        ("expressionForVariable:", expression_variable as P), ("expressionForKeyPath:", expression_path as P),
        ("expressionForAggregate:", expression_list as P), ("expressionForFunction:arguments:", expression_function as P),
        ("expressionForBlock:arguments:", expression_block as P),
    ]);
    on(e, &[
        ("expressionValueWithObject:context:", expression_value as P), ("expressionType", expression_kind as P), ("constantValue", expression_constant_value as P),
        ("collection", expression_constant_value as P), ("keyPath", expression_key_path as P), ("variable", expression_variable_name as P),
        ("function", expression_function_name as P), ("arguments", expression_arguments as P), ("description", expression_description as P), ("copyWithZone:", copy as P),
    ]);
    add_method(get_class("NSArray") as *mut ObjcClass, "filteredArrayUsingPredicate:", array_filtered as P);
    add_method(get_class("NSSet") as *mut ObjcClass, "filteredSetUsingPredicate:", set_filtered as P);
    for class in ["NSMutableArray", "NSMutableSet"] {
        add_method(get_class(class) as *mut ObjcClass, "filterUsingPredicate:", filter as P);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collections::nsdict_from_pairs;

    fn list(v: Vec<Id>) -> Id {
        objc_autorelease(nsarray_from_vec(v))
    }
    fn person() -> Id {
        crate::init_foundation_classes();
        let child = |name: &str, age: f64| objc_autorelease(nsdict_from_pairs(vec![(text("name"), text(name)), (text("age"), number(age))]));
        let children = list(vec![child("Ann", 4.0), child("Bob", 9.0)]);
        objc_autorelease(nsdict_from_pairs(vec![(text("name"), text("Zoë Smith")), (text("age"), number(42.0)), (text("children"), children)]))
    }
    fn holds(format: &str, args: Vec<Id>) -> bool {
        parse(format, &mut Arguments::Listed(args.into_iter())).holds(person(), &Scope::default())
    }

    #[test]
    fn formats_say_what_they_mean() {
        crate::init_foundation_classes();
        for (format, answer) in [
            ("name == 'Zoë Smith'", true),
            ("name ==[cd] 'zoe smith'", true),
            ("name == 'zoe smith'", false),
            ("age > 40 AND age < 42", false),
            ("age > 40 && (age < 42 || age = 42)", true),
            ("NOT age BETWEEN {40, 45}", false),
            ("name BEGINSWITH 'Zo' and name ENDSWITH[c] 'SMITH'", true),
            ("name CONTAINS 'ë S'", true),
            ("name LIKE 'Z?? *th'", true),
            ("name LIKE 'Z?'", false),
            ("name MATCHES '[A-Z].+ \\\\w+'", true),
            ("name MATCHES 'Zo'", false),
            ("age IN {1, 42}", true),
            ("ANY children.age > 8", true),
            ("ALL children.age > 8", false),
            ("NONE children.name == 'Cat'", true),
            ("children.@count == 2 AND children.@sum.age == 13", true),
            ("children[LAST].name == 'Bob' AND children[SIZE] == 2", true),
            ("SUBQUERY(children, $c, $c.age < 5 AND $c.name == 'Ann').@count == 1", true),
            ("(age + 8) / 2 == 25 AND age ** 2 == 1764", true),
            ("missing == nil AND name != nil", true),
            ("TRUEPREDICATE AND NOT FALSEPREDICATE", true),
            ("max({3, 7, 5}) == 7 AND abs(-2) == 2", true),
            ("'ob' IN children[1].name", true),
        ] {
            assert_eq!(holds(format, vec![]), answer, "{format}");
        }
    }

    #[test]
    fn arguments_and_variables_fill_in() {
        assert!(holds("%K == %@ AND SELF.age == %d", vec![text("name"), text("Zoë Smith"), number(42.0)]));
        let of = |t: &str| parse("SELF BEGINSWITH 'MSTeams_' AND SELF ENDSWITH '.log'", &mut Arguments::Listed(vec![].into_iter())).holds(text(t), &Scope::default());
        assert!(of("MSTeams_1.log") && !of("MSTeams_1.txt"));
        let p = parse("age == $AGE", &mut Arguments::Listed(vec![].into_iter()));
        assert_eq!(p.written(false), "age == $AGE");
        let bound = p.bound(&Scope(vec![("AGE".into(), Held::new(number(42.0)))]));
        assert!(bound.holds(person(), &Scope::default()));
        assert_eq!(bound.written(false), "age == 42");
    }

    #[test]
    fn objects_filter_and_describe_themselves() {
        let numbers = list([1.0, 5.0, 9.0].map(number).to_vec());
        crate::init_foundation_classes();
        let c = get_class("NSPredicate") as Id;
        let big = send(c, "predicateWithFormat:argumentArray:", &[text("SELF > %@"), list(vec![number(4.0)])]);
        let odd = send(c, "predicateWithFormat:argumentArray:", &[text("NOT SELF == 5"), NIL]);
        let both = send(get_class("NSCompoundPredicate") as Id, "andPredicateWithSubpredicates:", &[list(vec![big, odd])]);
        assert_eq!(string(send(both, "predicateFormat", &[])).as_deref(), Some("SELF > 4 AND NOT SELF == 5"));
        let left = members(send(numbers, "filteredArrayUsingPredicate:", &[both])).unwrap();
        assert_eq!(left.iter().map(|&n| value(n)).collect::<Vec<_>>(), [Some(9.0)]);
        let set = send(get_class("NSSet") as Id, "setWithArray:", &[numbers]);
        assert_eq!(members(send(set, "filteredSetUsingPredicate:", &[both])).unwrap().len(), 1);
        for copy in ["copy", "mutableCopy"] {
            assert!(objc_objects_equal(set, send(set, copy, &[])), "{copy}");
        }
    }
}
