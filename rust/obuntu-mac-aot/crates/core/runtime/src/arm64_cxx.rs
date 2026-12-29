//! The C++ library between arm64 programs and this processor.
//!
//! Besides how objects are given back, one thing differs in the objects themselves: on Apple's
//! arm64 a string has its three words in another order, so that the text is what comes first.
//! Both keep long text in the same kind of block, so a string goes from one to the other by
//! moving its words. What the library takes and gives is told by the names of its functions.

use crate::arm64_bridge::{make, Call};
use obuntu_aot_arm64::Arm64Context;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{c_char, c_void};
use std::sync::OnceLock;

/// A string, in either order. `w` is how long one of its characters is, 1 or 4 bytes.
type Text = [u64; 3];
const LONG: u64 = 1 << 63;

/// How many characters a short one has.
fn short_length(t: &Text) -> usize {
    (t[2] >> 56) as usize
}
/// From Apple's arm64 order to the library's.
fn to_host(t: Text, w: usize) -> Text {
    if t[2] & LONG != 0 {
        // The room is even, and the lowest bit says that it is long.
        return [(t[2] & !LONG) | 1, t[1], t[0]];
    }
    let mut from = [0u8; 24];
    t.iter().zip(from.chunks_exact_mut(8)).for_each(|(v, b)| b.copy_from_slice(&v.to_le_bytes()));
    let mut to = [0u8; 24];
    let n = 24 - w.max(1);
    to[w..].copy_from_slice(&from[..n]);
    // What was the last byte is no text.
    if w == 1 {
        to[23] = 0;
    }
    to[0] = (short_length(&t) as u8) << 1;
    words(&to)
}
fn from_host(t: Text, w: usize) -> Text {
    if t[0] & 1 != 0 {
        return [t[2], t[1], (t[0] & !1) | LONG];
    }
    let mut from = [0u8; 24];
    t.iter().zip(from.chunks_exact_mut(8)).for_each(|(v, b)| b.copy_from_slice(&v.to_le_bytes()));
    let mut to = [0u8; 24];
    to[..24 - w].copy_from_slice(&from[w..]);
    to[23] = from[0] >> 1;
    words(&to)
}
fn words(b: &[u8; 24]) -> Text {
    std::array::from_fn(|i| u64::from_le_bytes(b[i * 8..][..8].try_into().unwrap()))
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Arg {
    Plain,
    /// A string to read, to change, to make, and one that is gone after; of so long characters.
    In(usize),
    Change(usize),
    Make(usize),
    Gone(usize),
    /// A place in the text of the first argument.
    Into,
    /// `path::iterator`, which has a string and points to a path.
    PathPlace,
    /// A buffer that has a string in it.
    Buffer,
    /// A place in a stream, which macOS has 136 bytes for and passes as they are.
    Place,
}
#[derive(Clone, Copy, PartialEq, Debug)]
enum Gives {
    /// A word, or the address of something in the first argument.
    Word,
    This,
    /// Something in a place of the caller's, whose address is told by itself on arm64.
    Object,
    Text(usize),
    PathPlace,
    /// Something of the library's that begins with a path.
    Entry,
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Rule {
    args: [Arg; 4],
    gives: Gives,
}
fn rule(args: &[Arg], gives: Gives) -> Option<Rule> {
    let mut all = [Arg::Plain; 4];
    all[..args.len()].copy_from_slice(args);
    Some(Rule { args: all, gives })
}


/// What has to be done around a function, by its name in the library.
fn rule_of(symbol: &str) -> Option<Rule> {
    use Arg::*;
    let name = symbol.strip_prefix('_').filter(|s| s.starts_with("_Z"))?;
    if name.starts_with("_ZT") {
        return None;
    }
    for (class, w) in [("St3__112basic_stringIcNS_11char_traitsIcEENS_9allocatorIcEEE", 1), ("St3__112basic_stringIwNS_11char_traitsIwEENS_9allocatorIwEEE", 4)] {
        if let Some(what) = name.strip_prefix("_ZNK").and_then(|n| n.strip_prefix(class)) {
            // Only one compares with part of another string.
            return if what.starts_with("7compareEmmRKS5_") { rule(&[In(w), Plain, Plain, In(w)], Gives::Word) } else { rule(&[In(w)], Gives::Word) };
        }
        let Some(what) = name.strip_prefix("_ZN").and_then(|n| n.strip_prefix(class)) else { continue };
        if what.starts_with("D1") || what.starts_with("D2") {
            return rule(&[Gone(w)], Gives::This);
        }
        if what.starts_with("C1") || what.starts_with("C2") {
            return if what[2..].starts_with("ERKS5_") { rule(&[Make(w), In(w)], Gives::This) } else { rule(&[Make(w)], Gives::This) };
        }
        if what.starts_with("6__init") {
            return rule(&[Make(w)], Gives::Word);
        }
        if what.starts_with("6insertENS_11__wrap_iter") {
            return rule(&[Change(w), Into], Gives::Word);
        }
        let other = |lead: &str| what.find("ERKS5_").map(|i| i + 1).or_else(|| what.find("mRKS5_").map(|i| i + 1)).filter(|_| what.contains(lead));
        return match other("RKS5_") {
            // Numbers before it take a register each.
            Some(at) => match what[..at].bytes().rev().take_while(|b| *b == b'm').count() {
                0 => rule(&[Change(w), In(w)], Gives::Word),
                1 => rule(&[Change(w), Plain, In(w)], Gives::Word),
                _ => rule(&[Change(w), Plain, Plain, In(w)], Gives::Word),
            },
            None => rule(&[Change(w)], Gives::Word),
        };
    }
    if let Some(what) = name.strip_prefix("_ZNSt3__14__fs10filesystem") {
        if let Some(what) = what.strip_prefix("4path") {
            return match what {
                w if w.starts_with("17replace_extension") => rule(&[Change(1), In(1)], Gives::Word),
                w if w.starts_with("8iterator") => rule(&[PathPlace], Gives::Word),
                _ => None,
            };
        }
        if what.contains("directory_iteratorC") {
            return rule(&[Plain, In(1)], Gives::This);
        }
        if what.contains("directory_iterator") {
            return None;
        }
        let gives = match what {
            w if ["10__absoluteE", "11__canonicalE", "18__weakly_canonicalE", "14__read_symlinkE", "14__current_pathEPNS_", "21__temp_directory_pathE"].iter().any(|n| w.starts_with(n)) => Gives::Text(1),
            w if ["8__statusE", "16__symlink_statusE", "7__spaceE"].iter().any(|n| w.starts_with(n)) => Gives::Object,
            _ => Gives::Word,
        };
        return match what.find("ERKNS1_4pathE") {
            Some(i) if what[i..].starts_with("ERKNS1_4pathES4_") => rule(&[In(1), In(1)], gives),
            Some(_) => rule(&[In(1)], gives),
            None => rule(&[], gives),
        };
    }
    if let Some(what) = name.strip_prefix("_ZNKSt3__14__fs10filesystem") {
        return match what {
            w if w.contains("directory_iterator13__dereference") => rule(&[], Gives::Entry),
            w if w.starts_with("4path5beginEv") || w.starts_with("4path3endEv") => rule(&[In(1)], Gives::PathPlace),
            w if w.starts_with("4path16lexically_normal") => rule(&[In(1)], Gives::Text(1)),
            w if w.starts_with("4path18lexically_relative") => rule(&[In(1), In(1)], Gives::Text(1)),
            w if w.starts_with("4path") => rule(&[In(1)], Gives::Word),
            _ => None,
        };
    }
    if name.contains("15basic_stringbufIcNS_11char_traitsIcEENS_9allocatorIcEEE") {
        return match name {
            n if n.starts_with("_ZNKS") && n.ends_with("3strEv") => rule(&[Buffer], Gives::Text(1)),
            n if n.contains("3strERK") => rule(&[Buffer, In(1)], Gives::Word),
            n if n.contains("aSEO") || n.contains("4swapE") => rule(&[Buffer, Buffer], Gives::Word),
            _ => None,
        };
    }
    if name.contains("5tellgEv") || name.contains("5tellpEv") {
        return rule(&[], Gives::Object);
    }
    if name.contains("5seekgENS_4fpos") || name.contains("5seekpENS_4fpos") {
        return rule(&[Plain, Place], Gives::Word);
    }
    // Text made of a number, or of a message.
    if name.starts_with("_ZNSt3__19to_stringE") {
        return rule(&[], Gives::Text(1));
    }
    if name.starts_with("_ZNSt3__110to_wstringE") {
        return rule(&[], Gives::Text(4));
    }
    let member = name.starts_with("_ZNKSt3__1");
    if member && (name.ends_with("7messageEi") || name.ends_with("7messageEv") || name.ends_with("6locale4nameEv") || name.ends_with("11do_groupingEv")) {
        return rule(&[], Gives::Text(1));
    }
    if member && ["11do_truenameEv", "12do_falsenameEv"].iter().any(|n| name.ends_with(n)) {
        return rule(&[], Gives::Text(if name.contains("Iw") { 4 } else { 1 }));
    }
    if name.starts_with("_ZNSt3__1plIcNS_11char_traitsIcEENS_9allocatorIcEEEENS_12basic_stringI") {
        return if name.contains("EEPK") { rule(&[Plain, In(1)], Gives::Text(1)) } else { rule(&[In(1), In(1)], Gives::Text(1)) };
    }
    if name.starts_with("_ZNSt3__1") && ["4stod", "4stof", "4stoi", "4stol", "5stold", "5stoll", "5stoul", "6stoull"].iter().any(|n| name["_ZNSt3__1".len()..].starts_with(n)) {
        return rule(&[In(if name.contains("12basic_stringIw") { 4 } else { 1 })], Gives::Word);
    }
    // Those made or opened by a text: where it is depends on what is before it.
    let made = is_made_or_ended(name);
    if let Some(i) = ["RKNS_12basic_stringIc", "RKNSt3__112basic_stringIc"].iter().find_map(|s| name.find(s)) {
        let gives = if made { Gives::This } else { Gives::Word };
        return if name[..i].ends_with("ENS_10error_codeE") || name[..i].ends_with("EiRKNS_14error_categoryE") {
            rule(&[Plain, Plain, Plain, In(1)], gives)
        } else {
            rule(&[Plain, In(1)], gives)
        };
    }
    /// Others that give an object which has no text in it.
    const OBJECTS: &[&str] = &[
        "_ZNSt3__16locale6globalERKS0_",
        "_ZNKSt3__18ios_base6getlocEv",
        "_ZNSt3__18ios_base5imbueERKNS_6localeE",
        "_ZSt17current_exceptionv",
        "_ZNSt3__17promiseIvE10get_futureEv",
    ];
    if OBJECTS.iter().any(|o| name.starts_with(o)) {
        return rule(&[], Gives::Object);
    }
    if made { rule(&[], Gives::This) } else { None }
}
/// Constructors and destructors, which Apple's give back the object for. `C1`, `C2`, `D1` and
/// `D2` end a function's own name, before what it takes.
fn is_made_or_ended(name: &str) -> bool {
    if !name.starts_with("_ZN") || name.starts_with("_ZNK") {
        return false;
    }
    let b = name.as_bytes();
    let (mut i, mut depth) = (3, 0usize);
    while i < b.len() {
        if depth == 0 && ["C1E", "C2E", "D1E", "D2E"].iter().any(|k| name[i..].starts_with(k)) {
            return true;
        }
        match b[i] {
            // A name of so many letters.
            b'0'..=b'9' => {
                let digits = b[i..].iter().take_while(|c| c.is_ascii_digit()).count();
                i += digits + name[i..i + digits].parse::<usize>().unwrap_or(0);
                continue;
            }
            // `St`, `Sa`, `S1_`.
            b'S' => {
                i += if b.get(i + 1).is_some_and(u8::is_ascii_lowercase) { 2 } else { 2 + b[i + 1..].iter().take_while(|c| **c != b'_').count() };
                continue;
            }
            b'I' | b'N' | b'X' | b'L' | b'J' => depth += 1,
            b'E' if depth == 0 => return false,
            b'E' => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    false
}

/// The rule for a function, remembered by its address. One called through a table of its
/// class's has no name in the program: the library has it.
pub fn rule_at(f: usize, symbol: &str) -> Option<Rule> {
    thread_local!(static KNOWN: RefCell<HashMap<usize, Option<Rule>>> = RefCell::new(HashMap::new()));
    if let Some(r) = KNOWN.try_with(|k| k.borrow().get(&f).copied()).ok().flatten() {
        return r;
    }
    use obuntu_abi_darwin::pthread_sync::{libcxx_filebuf_seekoff_darwin, libcxx_filebuf_seekpos_darwin};
    let r = if f == buffer_seek_offset as *const () as usize || f == libcxx_filebuf_seekoff_darwin as *const () as usize {
        rule(&[], Gives::Object)
    } else if f == buffer_seek_place as *const () as usize || f == libcxx_filebuf_seekpos_darwin as *const () as usize {
        rule(&[Arg::Plain, Arg::Place], Gives::Object)
    } else if symbol.is_empty() {
        crate::diag::host_symbol(f).and_then(|n| rule_of(&format!("_{n}")))
    } else {
        rule_of(symbol)
    };
    let _ = KNOWN.try_with(|k| k.borrow_mut().insert(f, r));
    r
}

/// `path::iterator`: a piece of its own, the path, and which part of that it is at.
#[repr(C)]
#[derive(Clone, Copy)]
struct PathPlace {
    piece: Text,
    path: usize,
    at: usize,
    length: usize,
    state: u64,
}
/// A string while it is the library's: where it came from, and what it is there.
struct Lent {
    own: usize,
    text: Box<Text>,
    w: usize,
}
impl Lent {
    fn new(own: usize, w: usize, begun: bool) -> Lent {
        // SAFETY: the program's string, if it is one yet.
        let text = if begun { to_host(unsafe { *(own as *const Text) }, w) } else { [0; 3] };
        Lent { own, text: Box::new(text), w }
    }
    fn at(&self) -> usize {
        &raw const *self.text as usize
    }
    /// An address the library gives, in the program's string if it is in this one.
    fn back(&self, p: usize) -> usize {
        match p.checked_sub(self.at()) {
            Some(0) => self.own,
            Some(n) if n < 24 && self.text[0] & 1 == 0 => self.own + n - self.w,
            _ => p,
        }
    }
    fn there(&self, p: usize) -> usize {
        match p.checked_sub(self.own) {
            Some(n) if n < 24 && self.text[0] & 1 == 0 => self.at() + n + self.w,
            _ => p,
        }
    }
    fn return_it(&self) {
        // SAFETY: as above.
        unsafe { *(self.own as *mut Text) = from_host(*self.text, self.w) };
    }
}

/// Calls a function of the library by its rule.
pub fn call(c: &mut Arm64Context, f: usize, rule: Rule) {
    let x: [u64; 8] = std::array::from_fn(|i| c.x[i]);
    let mut lent: [Option<Lent>; 4] = [const { None }; 4];
    let mut given = x;
    let mut place: Option<(Box<PathPlace>, Lent)> = None;
    let mut ahead: Vec<u64> = Vec::new();
    for i in 0..4 {
        let own = x[i] as usize;
        let mut lend = |w, begun| {
            let l = Lent::new(own, w, begun);
            given[i] = l.at() as u64;
            lent[i] = Some(l);
        };
        match rule.args[i] {
            Arg::Plain | Arg::Place => {}
            Arg::In(w) | Arg::Change(w) | Arg::Gone(w) => lend(w, true),
            Arg::Make(w) => lend(w, false),
            Arg::Into => given[i] = lent[0].as_ref().map_or(own, |l| l.there(own)) as u64,
            Arg::Buffer => unsafe { buffer_to_host(own) },
            Arg::PathPlace => {
                // SAFETY: the program's iterator, and the path it is in.
                let mut p = Box::new(unsafe { *(own as *const PathPlace) });
                let path = Lent::new(p.path, 1, true);
                (p.piece, p.path, p.at) = (to_host(p.piece, 1), path.at(), path.there(p.at));
                given[i] = &raw const *p as u64;
                place = Some((p, path));
            }
        }
    }
    let hidden = matches!(rule.gives, Gives::Object | Gives::Text(_) | Gives::PathPlace);
    let mut numbers = Vec::with_capacity(9);
    if hidden {
        numbers.push(c.x[8]);
    }
    for i in 0..8 {
        if i < 4 && rule.args[i] == Arg::Place {
            const WORDS: usize = 17;
            // SAFETY: as long as macOS's is; arm64 tells where it is.
            ahead.extend((0..WORDS).map(|k| unsafe { *(x[i] as *const u64).add(k) }));
        } else {
            numbers.push(given[i]);
        }
    }
    let mut stack = ahead;
    stack.extend(&numbers[6..]);
    // What did not go in registers there either.
    const PAST: usize = 4;
    if c.x[31] != 0 {
        stack.extend((0..PAST).map(|i| unsafe { (c.x[31] as *const u64).add(i).read() }));
    }
    let mut k = Call { f: f as u64, rax: 8, stack: stack.as_ptr() as u64, words: stack.len() as u64, ..Default::default() };
    k.gp.copy_from_slice(&numbers[..6]);
    k.xmm = std::array::from_fn(|i| c.v[i]);
    // SAFETY: the function is called as it was declared.
    unsafe { make(&mut k) };
    for (l, a) in lent.iter().zip(rule.args) {
        if let (Some(l), Arg::Change(_) | Arg::Make(_)) = (l, a) {
            l.return_it();
        }
    }
    if let Some((p, path)) = place.as_ref() {
        // SAFETY: as above.
        unsafe { *(x[0] as *mut PathPlace) = PathPlace { piece: from_host(p.piece, 1), path: path.own, at: path.back(p.at), ..**p } };
    }
    for i in 0..4 {
        if rule.args[i] == Arg::Buffer {
            unsafe { buffer_from_host(x[i] as usize) };
        }
    }
    let back = |p: u64| match (&place, &lent[0]) {
        (Some((place, _)), _) if p == &raw const **place as u64 => x[0],
        (_, Some(l)) => l.back(p as usize) as u64,
        _ => p,
    };
    (c.x[0], c.x[1]) = (k.ret[0], k.ret[1]);
    (c.v[0], c.v[1]) = (k.fret[0], k.fret[1]);
    match rule.gives {
        // A part of a string is its address, and how long it is.
        Gives::Word => c.x[0] = back(k.ret[0]),
        Gives::This => c.x[0] = x[0],
        Gives::Object => {}
        Gives::Text(w) => unsafe {
            let t = c.x[8] as *mut Text;
            *t = from_host(*t, w);
        },
        Gives::PathPlace => unsafe {
            let p = &mut *(c.x[8] as *mut PathPlace);
            p.piece = from_host(p.piece, 1);
            (p.path, p.at) = (back(p.path as u64) as usize, back(p.at as u64) as usize);
        },
        Gives::Entry => c.x[0] = entry(k.ret[0] as usize) as u64,
    }
}
/// A folder's entry with its path as the program reads it; good until the same iterator is
/// asked again, as the library's own is.
fn entry(e: usize) -> usize {
    /// The path, and what is known of the file.
    type Entry = [u64; 10];
    const MOST: usize = 256;
    thread_local!(static ENTRIES: RefCell<Vec<(usize, Box<Entry>)>> = const { RefCell::new(Vec::new()) });
    // SAFETY: the library's entry.
    let mut new = unsafe { *(e as *const Entry) };
    let path = from_host([new[0], new[1], new[2]], 1);
    new[..3].copy_from_slice(&path);
    ENTRIES.with(|all| {
        let mut all = all.borrow_mut();
        if let Some(i) = all.iter().position(|x| x.0 == e) {
            *all[i].1 = new;
            return &raw const *all[i].1 as usize;
        }
        if all.len() == MOST {
            all.remove(0);
        }
        all.push((e, Box::new(new)));
        &raw const *all[all.len() - 1].1 as usize
    })
}

// ---------------------------------------------------------------- Streams of text

/// `basic_stringbuf` as far as it matters: its table and place, six addresses in its text (what is
/// read and what is written, where each begins, is and ends), the text, and how far it is good.
#[repr(C)]
struct Buffer {
    table: usize,
    place: usize,
    at: [usize; 6],
    text: Text,
    good: usize,
}
/// # Safety
/// `b` is a program's buffer.
unsafe fn buffer_turned(b: usize, to: fn(Text, usize) -> Text, by: isize, is_long: bool) {
    let b = unsafe { &mut *(b as *mut Buffer) };
    if !is_long {
        // Short text is in the buffer itself, and begins one byte further on in the library's.
        let own = &raw const b.text as usize;
        let near = own..own + 24;
        for p in b.at.iter_mut().chain([&mut b.good]).filter(|p| near.contains(*p)) {
            *p = p.wrapping_add_signed(by);
        }
    }
    b.text = to(b.text, 1);
}
unsafe fn buffer_to_host(b: usize) {
    unsafe { buffer_turned(b, to_host, 1, (*(b as *const Buffer)).text[2] & LONG != 0) }
}
unsafe fn buffer_from_host(b: usize) {
    unsafe { buffer_turned(b, from_host, -1, (*(b as *const Buffer)).text[0] & 1 != 0) }
}

fn library(name: &str) -> usize {
    unsafe extern "C" {
        fn dlopen(name: *const c_char, how: i32) -> *mut c_void;
        fn dlsym(from: *mut c_void, name: *const c_char) -> *mut c_void;
    }
    const RTLD_LAZY: i32 = 1;
    let name = std::ffi::CString::new(name).unwrap_or_default();
    // SAFETY: a library's own function or table, by name.
    unsafe { dlsym(dlopen(c"libc++.so.1".as_ptr(), RTLD_LAZY), name.as_ptr()) as usize }
}
const OF_TEXT: &str = "IcNS_11char_traitsIcEENS_9allocatorIcEEEE";
/// Where each function of a buffer is in its table.
const SEEK_OFFSET: usize = 4;
const SEEK_PLACE: usize = 5;
const UNDERFLOW: usize = 9;
const PUT_BACK: usize = 11;
const OVERFLOW: usize = 13;
fn buffer_function(i: usize) -> usize {
    static TABLE: OnceLock<usize> = OnceLock::new();
    let t = *TABLE.get_or_init(|| library(&format!("_ZTVNSt3__115basic_stringbuf{OF_TEXT}")));
    // SAFETY: the library's table, after its two first words.
    unsafe { *(t as *const usize).add(2 + i) }
}
/// Does something with a buffer while it is as the library has them.
fn as_host<R>(b: usize, f: impl FnOnce() -> R) -> R {
    // SAFETY: the tables below are only for buffers of arm64 programs.
    unsafe {
        buffer_to_host(b);
        let r = f();
        buffer_from_host(b);
        r
    }
}
extern "C-unwind" fn buffer_underflow(b: usize) -> i32 {
    let f: extern "C-unwind" fn(usize) -> i32 = unsafe { std::mem::transmute(buffer_function(UNDERFLOW)) };
    as_host(b, || f(b))
}
extern "C-unwind" fn buffer_put_back(b: usize, c: i32) -> i32 {
    let f: extern "C-unwind" fn(usize, i32) -> i32 = unsafe { std::mem::transmute(buffer_function(PUT_BACK)) };
    as_host(b, || f(b, c))
}
extern "C-unwind" fn buffer_overflow(b: usize, c: i32) -> i32 {
    let f: extern "C-unwind" fn(usize, i32) -> i32 = unsafe { std::mem::transmute(buffer_function(OVERFLOW)) };
    as_host(b, || f(b, c))
}
/// A place in a stream here, and as macOS has it: with more room for a state between characters.
#[repr(C)]
#[derive(Clone, Copy)]
struct Place {
    state: u64,
    offset: i64,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct MacPlace {
    state: [u64; 16],
    offset: i64,
}
fn to_mac(p: Place) -> MacPlace {
    let mut state = [0; 16];
    state[0] = p.state;
    MacPlace { state, offset: p.offset }
}
extern "C-unwind" fn buffer_seek_offset(b: usize, offset: i64, from: u32, which: u32) -> MacPlace {
    let f: extern "C-unwind" fn(usize, i64, u32, u32) -> Place = unsafe { std::mem::transmute(buffer_function(SEEK_OFFSET)) };
    to_mac(as_host(b, || f(b, offset, from, which)))
}
extern "C-unwind" fn buffer_seek_place(b: usize, to: MacPlace, which: u32) -> MacPlace {
    let f: extern "C-unwind" fn(usize, Place, u32) -> Place = unsafe { std::mem::transmute(buffer_function(SEEK_PLACE)) };
    to_mac(as_host(b, || f(b, Place { state: to.state[0], offset: to.offset }, which)))
}
fn delete(p: usize) {
    let f: extern "C" fn(usize) = unsafe { std::mem::transmute(library("_ZdlPv")) };
    f(p)
}
extern "C-unwind" fn buffer_end(b: usize) -> usize {
    unsafe { buffer_to_host(b) };
    let f: extern "C-unwind" fn(usize) = unsafe { std::mem::transmute(buffer_function(0)) };
    f(b);
    b
}
extern "C-unwind" fn buffer_delete(b: usize) {
    buffer_end(b);
    delete(b);
}

/// The streams that have a buffer in them, and where it is.
const STREAMS: [(&str, usize); 3] = [("18basic_stringstream", 24), ("19basic_ostringstream", 8), ("19basic_istringstream", 16)];
/// Ends stream `N`, told by any of its parts: each has the way to the whole before its table.
extern "C-unwind" fn stream_end<const N: usize>(part: usize) -> usize {
    // SAFETY: a stream made with one of the tables below.
    let whole = unsafe { part.wrapping_add_signed(*(*(part as *const usize) as *const isize).sub(2)) };
    let (class, buffer) = STREAMS[N];
    unsafe { buffer_to_host(whole + buffer) };
    let f: extern "C-unwind" fn(usize) = unsafe { std::mem::transmute(library(&format!("_ZNSt3__1{class}IcNS_11char_traitsIcEENS_9allocatorIcEEED1Ev"))) };
    f(whole);
    whole
}
extern "C-unwind" fn stream_delete<const N: usize>(part: usize) {
    delete(stream_end::<N>(part));
}

/// A copy of one of the library's tables, with some functions changed.
fn copied(name: &str, words: usize, change: impl Fn(usize, usize) -> Option<usize>) -> Option<(usize, usize)> {
    let host = library(name);
    if host == 0 {
        return None;
    }
    // SAFETY: as long as the library's own is.
    let all: Vec<usize> = (0..words).map(|i| unsafe { *(host as *const usize).add(i) }).collect();
    let all: Vec<usize> = all.iter().enumerate().map(|(i, &w)| change(i, w).unwrap_or(w)).collect();
    Some((host, all.leak().as_ptr() as usize))
}
/// How many words there are in a table of the library's.
fn length_of(name: &str) -> usize {
    match name {
        n if n.contains("15basic_stringbuf") => 16,
        n if n.starts_with("_ZTV") && n.contains("18basic_stringstream") => 15,
        n if n.starts_with("_ZTV") => 10,
        n if n.contains("18basic_stringstream") => 10,
        _ => 4,
    }
}
fn stream_table(class: usize) -> Option<(usize, usize)> {
    static MADE: [OnceLock<Option<(usize, usize)>>; 3] = [const { OnceLock::new() }; 3];
    let ends: [(usize, usize); 3] = [
        (stream_end::<0> as *const () as usize, stream_delete::<0> as *const () as usize),
        (stream_end::<1> as *const () as usize, stream_delete::<1> as *const () as usize),
        (stream_end::<2> as *const () as usize, stream_delete::<2> as *const () as usize),
    ];
    *MADE[class].get_or_init(|| {
        let name = format!("_ZTVNSt3__1{}{OF_TEXT}", STREAMS[class].0);
        copied(&name, length_of(&name), |_, w| {
            let f = crate::diag::host_symbol(w)?;
            if f.ends_with("D0Ev") { Some(ends[class].1) } else { f.ends_with("D1Ev").then_some(ends[class].0) }
        })
    })
}
/// What an arm64 program gets for a name of the library's instead of the library's own.
pub fn symbol(raw: &str) -> Option<usize> {
    let name = raw.strip_prefix('_')?;
    // Apple's `long double` there is a `double`, which has functions of its own.
    match name {
        "_ZNSt3__19to_stringEe" => return Some(library("_ZNSt3__19to_stringEd")),
        "_ZNSt3__110to_wstringEe" => return Some(library("_ZNSt3__110to_wstringEd")),
        n if n.starts_with("_ZNSt3__15stoldERK") => return Some(library(&n.replacen("5stold", "4stod", 1))),
        _ => {}
    }
    if !name.starts_with("_ZT") || !name.ends_with(OF_TEXT) {
        return None;
    }
    if name.starts_with("_ZTVNSt3__115basic_stringbuf") {
        static MADE: OnceLock<Option<(usize, usize)>> = OnceLock::new();
        return MADE
            .get_or_init(|| {
                copied(name, length_of(name), |i, _| {
                    Some(match i.checked_sub(2)? {
                        0 => buffer_end as *const () as usize,
                        1 => buffer_delete as *const () as usize,
                        SEEK_OFFSET => buffer_seek_offset as *const () as usize,
                        SEEK_PLACE => buffer_seek_place as *const () as usize,
                        UNDERFLOW => buffer_underflow as *const () as usize,
                        PUT_BACK => buffer_put_back as *const () as usize,
                        OVERFLOW => buffer_overflow as *const () as usize,
                        _ => return None,
                    })
                })
            })
            .map(|m| m.1);
    }
    let class = STREAMS.iter().position(|s| name[4..].starts_with(&format!("NSt3__1{}", s.0)))?;
    let (host, own) = stream_table(class)?;
    if name.starts_with("_ZTV") {
        return Some(own);
    }
    // The table of tables, of which some are for its parts while they are made.
    static MADE: [OnceLock<Option<(usize, usize)>>; 3] = [const { OnceLock::new() }; 3];
    let bytes = length_of(&format!("_ZTVNSt3__1{}", STREAMS[class].0)) * 8;
    let made = MADE[class].get_or_init(|| copied(name, length_of(name), |_, w| (host..host + bytes).contains(&w).then(|| w - host + own)));
    made.map(|m| m.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLASS: &str = "__ZNSt3__112basic_stringIcNS_11char_traitsIcEENS_9allocatorIcEEE";
    /// Calls a function of the library as an arm64 program does.
    fn ask(name: &str, x: &[u64], to: u64) -> u64 {
        let f = symbol(name).unwrap_or_else(|| library(&name[1..]));
        assert_ne!(f, 0, "{name}");
        let mut c = Arm64Context::default();
        c.x[..x.len()].copy_from_slice(x);
        c.x[8] = to;
        call(&mut c, f, rule_at(f, name).unwrap_or_else(|| panic!("{name}")));
        c.x[0]
    }
    fn at<T>(t: &T) -> u64 {
        std::ptr::from_ref(t) as u64
    }
    fn read(t: &Text) -> String {
        let (p, n) = if t[2] & LONG != 0 { (t[0] as *const u8, t[1] as usize) } else { (at(t) as *const u8, short_length(t)) };
        String::from_utf8(unsafe { std::slice::from_raw_parts(p, n) }.to_vec()).unwrap()
    }
    fn end(t: &Text) {
        ask(&format!("{CLASS}D1Ev"), &[at(t)], 0);
    }

    #[test]
    fn functions_are_told_by_their_names() {
        use Arg::*;
        for (name, args, gives) in [
            ("6appendEPKc", &[Change(1)][..], Gives::Word),
            ("6insertEmRKS5_mm", &[Change(1), Plain, In(1)], Gives::Word),
            ("7replaceEmmRKS5_mm", &[Change(1), Plain, Plain, In(1)], Gives::Word),
            ("aSERKS5_", &[Change(1), In(1)], Gives::Word),
            ("C1ERKS5_mmRKS4_", &[Make(1), In(1)], Gives::This),
            ("7replaceEmmPKcm", &[Change(1)], Gives::Word),
        ] {
            assert_eq!(rule_of(&format!("{CLASS}{name}")), rule(args, gives), "{name}");
        }
        for (name, r) in [
            ("__ZNSt3__16locale6globalERKS0_", rule(&[], Gives::Object)),
            ("__ZNKSt3__112future_error7messageEi", rule(&[], Gives::Text(1))),
            ("__ZNSt3__16localeC1ERKS0_", rule(&[], Gives::This)),
            ("__ZNSt13runtime_errorC2EPKc", rule(&[], Gives::This)),
            ("__ZNSt13runtime_errorC1ERKNSt3__112basic_stringIcNS0_11char_traitsIcEENS0_9allocatorIcEEEE", rule(&[Plain, In(1)], Gives::This)),
            ("__ZNSt3__112system_errorC1ENS_10error_codeERKNS_12basic_stringIcNS_11char_traitsIcEENS_9allocatorIcEEEE", rule(&[Plain, Plain, Plain, In(1)], Gives::This)),
            ("__ZNSt3__14stoiERKNS_12basic_stringIcNS_11char_traitsIcEENS_9allocatorIcEEEEPmi", rule(&[In(1)], Gives::Word)),
            ("__ZNSt3__14__fs10filesystem8__renameERKNS1_4pathES4_PNS_10error_codeE", rule(&[In(1), In(1)], Gives::Word)),
            ("__ZNSt3__16localeaSERKS0_", None),
            ("_strlen", None),
        ] {
            assert_eq!(rule_of(name), r, "{name}");
        }
    }

    #[test]
    fn strings_keep_their_text_on_the_way() {
        let s: Text = [0; 3];
        let word = |t: &'static std::ffi::CStr| t.as_ptr() as u64;
        assert_eq!(ask(&format!("{CLASS}6appendEPKc"), &[at(&s), word(c"short")], 0), at(&s));
        assert_eq!((read(&s).as_str(), s[2] & LONG), ("short", 0));
        // A place in short text is in the program's string.
        assert_eq!(ask(&format!("{CLASS}2atEm"), &[at(&s), 2], 0), at(&s) + 2);
        assert_eq!(ask(&format!("{CLASS}6insertENS_11__wrap_iterIPKcEEc"), &[at(&s), at(&s) + 1, b'-' as u64], 0), at(&s) + 1);
        assert_eq!(read(&s), "s-hort");
        // The most that is short, and one more.
        ask(&format!("{CLASS}6assignEmc"), &[at(&s), 22, b'x' as u64], 0);
        assert_eq!((read(&s).len(), s[2] & LONG), (22, 0));
        ask(&format!("{CLASS}9push_backEc"), &[at(&s), b'y' as u64], 0);
        assert_eq!((read(&s), s[2] & LONG), ("x".repeat(22) + "y", LONG));
        let copy: Text = [9; 3];
        assert_eq!(ask(&format!("{CLASS}C1ERKS5_"), &[at(&copy), at(&s)], 0), at(&copy));
        assert_eq!(read(&copy), read(&s));
        let number: Text = [9; 3];
        ask("__ZNSt3__19to_stringEi", &[-1234i32 as u32 as u64], at(&number));
        assert_eq!(read(&number), "-1234");
        assert_eq!(ask("__ZNSt3__14stoiERKNS_12basic_stringIcNS_11char_traitsIcEENS_9allocatorIcEEEEPmi", &[at(&number), 0, 10], 0) as i32, -1234);
        [s, copy].iter().for_each(end);
    }

    #[test]
    fn wide_strings_hold_four_short() {
        let class = CLASS.replace("Ic", "Iw");
        let s: Text = [0; 3];
        for (i, c) in "wide!".chars().enumerate() {
            ask(&format!("{class}9push_backEw"), &[at(&s), c as u64], 0);
            assert_eq!(s[2] & LONG != 0, i == 4);
        }
        assert_eq!((s[1], unsafe { *(s[0] as *const u32).add(4) }), (5, '!' as u32));
        ask(&format!("{class}D1Ev"), &[at(&s)], 0);
    }

    #[test]
    fn paths_go_there_and_their_parts_come_back() {
        let p: Text = [0; 3];
        ask(&format!("{CLASS}6appendEPKc"), &[at(&p), c"/tmp/a.txt".as_ptr() as u64], 0);
        let f = "__ZNKSt3__14__fs10filesystem4path";
        assert_eq!(ask(&format!("{f}10__filenameEv"), &[at(&p)], 0), at(&p) + 5);
        assert_eq!(ask(&format!("{f}11__extensionEv"), &[at(&p)], 0), at(&p) + 6);
        let place = PathPlace { piece: [0; 3], path: 0, at: 0, length: 0, state: 0 };
        ask(&format!("{f}5beginEv"), &[at(&p)], at(&place));
        let next = "__ZNSt3__14__fs10filesystem4path8iterator11__incrementEv";
        assert_eq!((place.path as u64, place.at as u64, place.length), (at(&p), at(&p), 1), "the root");
        assert_eq!(ask(next, &[at(&place)], 0), at(&place));
        let seen = unsafe { std::ptr::read_volatile(&place) };
        assert_eq!((seen.path as u64, seen.at as u64, seen.length), (at(&p), at(&p) + 1, 3), "tmp");
    }

    #[test]
    fn a_stream_of_text_is_written_and_read() {
        // As a program makes one: empty, for writing at the end of what is short.
        let table = symbol(&format!("__ZTVNSt3__115basic_stringbuf{OF_TEXT}")).unwrap();
        const READ_AND_WRITE: u32 = 8 | 16;
        #[repr(C)]
        struct Whole {
            b: Buffer,
            mode: u32,
        }
        let mut w = Whole { b: Buffer { table: table + 16, place: 0, at: [0; 6], text: [0; 3], good: 0 }, mode: READ_AND_WRITE };
        let locale: extern "C" fn(*mut usize) = unsafe { std::mem::transmute(library("_ZNSt3__16localeC1Ev")) };
        locale(&mut w.b.place);
        let own = &raw const w.b.text as usize;
        w.b.at = [own, own, own, own, own, own];
        w.b.good = own;
        let b = &raw mut w as usize;
        "a text that is longer than twenty-two".bytes().for_each(|c| {
            let s = unsafe { &mut *(b as *mut Buffer) };
            // Straight into the buffer while there is room, as the header does.
            if s.at[4] < s.at[5] {
                unsafe { *(s.at[4] as *mut u8) = c };
                s.at[4] += 1;
            } else {
                assert_eq!(buffer_overflow(b, c as i32), c as i32);
            }
        });
        let out: Text = [0; 3];
        ask(&format!("__ZNKSt3__115basic_stringbuf{}3strEv", &OF_TEXT[..OF_TEXT.len() - 1]), &[b as u64], at(&out));
        assert_eq!(read(&out), "a text that is longer than twenty-two");
        assert_eq!(buffer_underflow(b), b'a' as i32);
        const FROM_START: u32 = 0;
        assert_eq!(buffer_seek_offset(b, 7, FROM_START, 8).offset, 7);
        assert_eq!(buffer_underflow(b), b't' as i32);
        end(&out);
        buffer_end(b);
    }
}
