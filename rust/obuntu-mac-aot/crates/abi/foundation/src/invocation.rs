//! `NSMethodSignature`, `NSInvocation` and `NSProxy`: messages as objects.
//!
//! Type encodings are laid out in memory and assigned to registers the way the platform's C
//! calling convention does, so arguments and results of any type survive the round trip.

use crate::payload::{add_class_method, add_method, alloc_with_payload, define_class, get_class, payload_ref};
use obuntu_abi_objc::dispatch::{guest_imps_are_hooked, objc_release, objc_retain, set_app_msg_fp_and_rect};
use obuntu_abi_objc::forward::CallFrame;
use obuntu_abi_objc::runtime::{class_getMethodImplementation, objc_allocateRootClass, objc_msgSend, objc_registerClassPair, object_getClass, ObjcClass};
use obuntu_abi_objc::selector::intern_sel;
use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::Mutex;

// --- Type encodings ---

#[derive(Clone, Copy, PartialEq, Debug)]
enum Scalar {
    Int,
    Float,
    X87,
}

/// Size, alignment and the scalars a type is made of, by offset.
#[derive(Clone, Default, PartialEq, Debug)]
struct Layout {
    size: usize,
    align: usize,
    scalars: Vec<(usize, Scalar)>,
}

impl Layout {
    fn scalar(size: usize, kind: Scalar) -> Self {
        Self { size, align: size, scalars: vec![(0, kind)] }
    }

    /// Places `field` after what is here (`union`: over it).
    fn add(&mut self, field: Layout, union: bool) {
        let at = if union { 0 } else { self.size.next_multiple_of(field.align.max(1)) };
        self.scalars.extend(field.scalars.iter().map(|&(o, k)| (o + at, k)));
        self.size = self.size.max(at + field.size);
        self.align = self.align.max(field.align);
    }

    fn finish(mut self) -> Self {
        self.align = self.align.max(1);
        self.size = self.size.next_multiple_of(self.align);
        self
    }
}

/// How many bytes a value of an encoded type takes.
pub(crate) fn size_of_type(encoded: &[u8]) -> usize {
    read_type(encoded, &mut 0).size
}

/// Reads one type at `*i`, leaving `*i` after it.
fn read_type(b: &[u8], i: &mut usize) -> Layout {
    let at = |i: usize| b.get(i).copied().unwrap_or(0);
    // const, in, inout, out, bycopy, byref, oneway, atomic, complex qualifiers.
    while matches!(at(*i), b'r' | b'n' | b'N' | b'o' | b'O' | b'R' | b'V' | b'A') {
        *i += 1;
    }
    let c = at(*i);
    *i += 1;
    match c {
        b'c' | b'C' | b'B' => Layout::scalar(1, Scalar::Int),
        b's' | b'S' => Layout::scalar(2, Scalar::Int),
        b'i' | b'I' | b'l' | b'L' => Layout::scalar(4, Scalar::Int),
        b'q' | b'Q' | b'*' | b'#' | b':' | b'?' => Layout::scalar(8, Scalar::Int),
        b't' | b'T' => Layout { size: 16, align: 16, scalars: vec![(0, Scalar::Int), (8, Scalar::Int)] },
        b'f' => Layout::scalar(4, Scalar::Float),
        b'd' => Layout::scalar(8, Scalar::Float),
        b'D' => Layout { size: 16, align: 16, scalars: vec![(0, Scalar::X87)] },
        b'@' => {
            if at(*i) == b'?' {
                *i += 1;
                if at(*i) == b'<' {
                    skip_group(b, i, b'<', b'>');
                }
            } else if at(*i) == b'"' {
                skip_name(b, i);
            }
            Layout::scalar(8, Scalar::Int)
        }
        b'^' => {
            read_type(b, i);
            Layout::scalar(8, Scalar::Int)
        }
        b'b' => {
            let bits = read_number(b, i);
            Layout::scalar(bits.div_ceil(8).next_power_of_two().min(8), Scalar::Int)
        }
        b'[' => {
            let n = read_number(b, i);
            let one = read_type(b, i);
            if at(*i) == b']' {
                *i += 1;
            }
            let mut all = Layout::default();
            for _ in 0..n {
                all.add(one.clone(), false);
            }
            all.finish()
        }
        b'{' | b'(' => {
            let (union, end) = (c == b'(', if c == b'(' { b')' } else { b'}' });
            while !matches!(at(*i), 0 | b'=') && at(*i) != end {
                *i += 1;
            }
            let mut all = Layout::default();
            if at(*i) == b'=' {
                *i += 1;
                while at(*i) != 0 && at(*i) != end {
                    if at(*i) == b'"' {
                        skip_name(b, i);
                    }
                    all.add(read_type(b, i), union);
                }
            }
            if at(*i) == end {
                *i += 1;
            }
            all.finish()
        }
        _ => Layout::default(),
    }
}

fn read_number(b: &[u8], i: &mut usize) -> usize {
    let mut n = 0usize;
    while let Some(d) = b.get(*i).filter(|c| c.is_ascii_digit()) {
        n = n.saturating_mul(10).saturating_add((d - b'0') as usize);
        *i += 1;
    }
    n
}

fn skip_name(b: &[u8], i: &mut usize) {
    *i += 1;
    while b.get(*i).is_some_and(|&c| c != b'"') {
        *i += 1;
    }
    *i += 1;
}

fn skip_group(b: &[u8], i: &mut usize, open: u8, close: u8) {
    let mut depth = 0usize;
    while let Some(&c) = b.get(*i) {
        *i += 1;
        if c == open {
            depth += 1;
        } else if c == close {
            depth -= 1;
            if depth == 0 {
                return;
            }
        }
    }
}

struct TypedValue {
    encoding: CString,
    layout: Layout,
}

/// Splits a method's encoding into its result and arguments, dropping the frame offsets.
fn read_method_types(types: &[u8]) -> Vec<TypedValue> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < types.len() {
        let start = i;
        let layout = read_type(types, &mut i);
        let end = i.min(types.len());
        out.push(TypedValue { encoding: CString::new(&types[start..end]).unwrap_or_default(), layout });
        if types.get(i) == Some(&b'+') || types.get(i) == Some(&b'-') {
            i += 1;
        }
        read_number(types, &mut i);
    }
    out
}

// --- Registers ---

#[derive(Clone, Copy, PartialEq, Debug)]
enum Place {
    Int(usize),
    Vector(usize),
    /// Eightbyte index in the stacked arguments.
    Stack(usize),
}

/// The register class of each eightbyte, or `None` for a value passed in memory.
fn eightbytes(l: &Layout) -> Option<Vec<Scalar>> {
    if l.size > 16 || l.scalars.iter().any(|&(_, k)| k == Scalar::X87) {
        return None;
    }
    Some(
        (0..l.size.div_ceil(8))
            .map(|n| {
                let int = l.scalars.iter().any(|&(o, k)| o / 8 == n && k == Scalar::Int);
                if int { Scalar::Int } else { Scalar::Float }
            })
            .collect(),
    )
}

fn returned_in_memory(l: &Layout) -> bool {
    l.size > 16 || (l.size > 0 && eightbytes(l).is_none() && l.scalars.len() != 1)
}

/// Where every eightbyte of every argument goes, and how many are on the stack.
fn place_arguments(args: &[TypedValue], stret: bool) -> (Vec<Vec<Place>>, usize) {
    let (mut int, mut vector, mut stack) = (stret as usize, 0usize, 0usize);
    let places = args
        .iter()
        .map(|a| {
            let words = a.layout.size.div_ceil(8);
            if let Some(classes) = eightbytes(&a.layout) {
                let ints = classes.iter().filter(|&&c| c == Scalar::Int).count();
                if int + ints <= 6 && vector + classes.len() - ints <= 8 {
                    return classes
                        .into_iter()
                        .map(|c| {
                            let next = if c == Scalar::Int { &mut int } else { &mut vector };
                            *next += 1;
                            if c == Scalar::Int { Place::Int(*next - 1) } else { Place::Vector(*next - 1) }
                        })
                        .collect();
                }
            }
            if a.layout.align > 8 {
                stack = stack.next_multiple_of(2);
            }
            stack += words;
            (stack - words..stack).map(Place::Stack).collect()
        })
        .collect();
    (places, stack)
}

fn words_of(bytes: &[u8]) -> impl Iterator<Item = u64> + '_ {
    bytes.chunks(8).map(|c| {
        let mut w = [0u8; 8];
        w[..c.len()].copy_from_slice(c);
        u64::from_le_bytes(w)
    })
}

fn word_of(bytes: &[u8]) -> u64 {
    words_of(bytes).next().unwrap_or(0)
}

fn put_word(bytes: &mut [u8], n: usize, word: u64) {
    if let Some(c) = bytes.chunks_mut(8).nth(n) {
        c.copy_from_slice(&word.to_le_bytes()[..c.len()]);
    }
}

fn result_from_frame(l: &Layout, frame: &CallFrame) -> Vec<u8> {
    let mut out = vec![0u8; l.size];
    match eightbytes(l) {
        Some(classes) => {
            let (mut int, mut vector) = (0, 0);
            for (n, c) in classes.into_iter().enumerate() {
                let next = if c == Scalar::Int { &mut int } else { &mut vector };
                *next += 1;
                put_word(&mut out, n, if c == Scalar::Int { frame.int_result[*next - 1] } else { frame.vector_result[*next - 1][0] });
            }
        }
        None => {
            put_word(&mut out, 0, frame.x87_result[0]);
            put_word(&mut out, 1, frame.x87_result[1]);
        }
    }
    out
}

fn result_to_frame(l: &Layout, bytes: &[u8], frame: &mut CallFrame) {
    match eightbytes(l) {
        Some(classes) => {
            let (mut int, mut vector) = (0, 0);
            for (c, w) in classes.into_iter().zip(words_of(bytes)) {
                let next = if c == Scalar::Int { &mut int } else { &mut vector };
                *next += 1;
                if c == Scalar::Int { frame.int_result[*next - 1] = w } else { frame.vector_result[*next - 1][0] = w }
            }
        }
        None if l.size > 0 => {
            for (d, w) in frame.x87_result.iter_mut().zip(words_of(bytes)) {
                *d = w;
            }
            frame.returns_x87 = 1;
        }
        None => {}
    }
}

/// The types of a signature: what a method gives, then the object, the selector and the rest.
pub(crate) fn result_and_arguments(signature_object: *mut c_void) -> Vec<Vec<u8>> {
    let Some(s) = signature(signature_object) else { return Vec::new() };
    std::iter::once(&s.result).chain(&s.args).map(|t| t.encoding.to_bytes().to_vec()).collect()
}
/// The type of one argument of a method, by its types; the third is the first a sender gives.
pub(crate) fn argument_type(types: &[u8], n: usize) -> Vec<u8> {
    read_method_types(types).get(n + 1).map_or(b"@".to_vec(), |t| t.encoding.to_bytes().to_vec())
}
/// Calls a method with the bytes of its arguments, and gives those of its result.
pub fn call_typed(o: *mut c_void, sel: *const c_char, imp: *const c_void, types: &[u8], given: &[Vec<u8>]) -> Vec<u8> {
    let mut all = read_method_types(types).into_iter();
    let Some(result) = all.next() else { return Vec::new() };
    let types: Vec<TypedValue> = all.take(2 + given.len()).collect();
    let mut args = vec![(o as u64).to_le_bytes().to_vec(), (sel as u64).to_le_bytes().to_vec()];
    args.extend(given.iter().cloned());
    if guest_imps_are_hooked() {
        if let Some(r) = call_arm64(imp, &types, &args, &result.layout) {
            return r;
        }
    }
    let stret = returned_in_memory(&result.layout);
    let (places, words) = place_arguments(&types, stret);
    let (mut frame, mut stack) = (CallFrame::new(), vec![0u64; words.next_multiple_of(2)]);
    for (arg, places) in args.iter().zip(places) {
        for (p, w) in places.into_iter().zip(words_of(arg)) {
            match p {
                Place::Int(n) => frame.ints[n] = w,
                Place::Vector(n) => frame.vectors[n][0] = w,
                Place::Stack(n) => stack[n] = w,
            }
        }
    }
    let mut memory = vec![0u64; result.layout.size.div_ceil(8)];
    if stret {
        frame.ints[0] = memory.as_mut_ptr() as u64;
    }
    frame.returns_x87 = (!stret && result.layout.size > 0 && eightbytes(&result.layout).is_none()) as u64;
    (frame.stack, frame.stack_words) = (stack.as_mut_ptr(), stack.len());
    // A few of our methods read numbers where a sent message leaves them.
    #[cfg(target_arch = "x86_64")]
    let imp = if class_getMethodImplementation(object_getClass(o), sel) != imp {
        imp
    } else if stret {
        obuntu_abi_objc::dispatch::objc_msgSend_stret_x64_trampoline as *const c_void
    } else {
        obuntu_abi_objc::dispatch::objc_msgSend_x64_trampoline as *const c_void
    };
    // SAFETY: the method, with its arguments where its types have them.
    unsafe { obuntu_abi_objc::forward::call_frame(&mut frame, imp) };
    if stret {
        memory.iter().flat_map(|w| w.to_le_bytes()).take(result.layout.size).collect()
    } else {
        result_from_frame(&result.layout, &frame)
    }
}
/// The same for a method of an Apple Silicon program, whose processor has other rules: up to
/// four numbers of one kind go in as many registers, and bigger things by where they are.
/// `None` if this is not one, or gives its result where only its own code can get it.
fn call_arm64(imp: *const c_void, types: &[TypedValue], args: &[Vec<u8>], result: &Layout) -> Option<Vec<u8>> {
    let alike = |l: &Layout| (1..=4).contains(&l.scalars.len()) && l.scalars.iter().all(|s| s.1 == Scalar::Float) && l.size == l.scalars.len() * l.align;
    if result.size > 16 && !alike(result) {
        return None;
    }
    let (mut ints, mut reals) = (Vec::new(), Vec::new());
    for (a, t) in args.iter().zip(types) {
        if alike(&t.layout) {
            let wide = t.layout.align;
            reals.extend(a.chunks(wide).map(|c| {
                let mut w = [0u8; 8];
                w[..c.len()].copy_from_slice(c);
                f64::from_le_bytes(w)
            }));
        } else if a.len() > 16 {
            ints.push(a.as_ptr() as u64);
        } else {
            ints.extend(words_of(a));
        }
    }
    let (x, d) = obuntu_abi_darwin::guest_call::try_foreign_fp(imp as usize, &ints, &reals)?;
    if alike(result) {
        return Some(d[..result.scalars.len()].iter().flat_map(|v| v.to_le_bytes()[..result.align].to_vec()).collect());
    }
    Some(x.to_le_bytes().into_iter().chain([0; 8]).take(result.size).collect())
}

// --- NSMethodSignature ---

struct Signature {
    result: TypedValue,
    args: Vec<TypedValue>,
    /// False for a method of ours registered without types: its arguments are only counted,
    /// and a forwarded message is passed on register for register.
    typed: bool,
}

fn new_signature(cls: *const ObjcClass, types: &[u8], typed: bool) -> *mut c_void {
    let mut all = read_method_types(types).into_iter();
    let Some(result) = all.next() else { return std::ptr::null_mut() };
    alloc_with_payload(cls, Signature { result, args: all.collect(), typed })
}

extern "C-unwind" fn sig_with_types(cls: *const ObjcClass, _: *const c_char, types: *const c_char) -> *mut c_void {
    if types.is_null() {
        return std::ptr::null_mut();
    }
    new_signature(cls, unsafe { CStr::from_ptr(types) }.to_bytes(), true)
}

/// A signature for `sel` when its method carries no types.
pub fn untyped_signature(sel: *const c_char) -> *mut c_void {
    let args = unsafe { CStr::from_ptr(sel) }.to_bytes().iter().filter(|&&c| c == b':').count();
    new_signature(get_class("NSMethodSignature"), format!("@@:{}", "@".repeat(args)).as_bytes(), false)
}

fn signature<'a>(obj: *const c_void) -> Option<&'a Signature> {
    unsafe { payload_ref::<Signature>(obj) }
}

extern "C-unwind" fn sig_num_args(obj: *const c_void, _: *const c_char) -> usize {
    signature(obj).map_or(0, |s| s.args.len())
}
extern "C-unwind" fn sig_ret_len(obj: *const c_void, _: *const c_char) -> usize {
    signature(obj).map_or(0, |s| s.result.layout.size)
}
extern "C-unwind" fn sig_ret_type(obj: *const c_void, _: *const c_char) -> *const c_char {
    signature(obj).map_or(std::ptr::null(), |s| s.result.encoding.as_ptr())
}
extern "C-unwind" fn sig_arg_type(obj: *const c_void, _: *const c_char, idx: usize) -> *const c_char {
    signature(obj).and_then(|s| s.args.get(idx)).map_or(std::ptr::null(), |a| a.encoding.as_ptr())
}
extern "C-unwind" fn sig_frame_len(obj: *const c_void, _: *const c_char) -> usize {
    signature(obj).map_or(0, |s| s.args.iter().map(|a| a.layout.size.next_multiple_of(8)).sum())
}
extern "C-unwind" fn sig_is_oneway(obj: *const c_void, _: *const c_char) -> bool {
    signature(obj).is_some_and(|s| s.result.encoding.to_bytes().contains(&b'V'))
}

// --- NSInvocation ---

/// The registers a message arrived in.
struct Arrived {
    frame: CallFrame,
    stack: Vec<u64>,
    stret: bool,
}

#[derive(Default)]
struct Invocation {
    signature: usize,
    args: Vec<Vec<u8>>,
    result: Vec<u8>,
    arrived: Option<Arrived>,
    retained: Vec<usize>,
    strings: Vec<CString>,
    keeps_arguments: bool,
}

// The raw stack pointer in a kept frame is replaced before every use.
unsafe impl Send for Invocation {}

impl Drop for Invocation {
    fn drop(&mut self) {
        for o in self.retained.drain(..).chain([self.signature]).filter(|&o| o != 0) {
            objc_release(o as *mut c_void);
        }
    }
}

fn invocation<'a>(obj: *const c_void) -> Option<&'a Mutex<Invocation>> {
    unsafe { payload_ref::<Mutex<Invocation>>(obj) }
}

fn new_invocation(cls: *const ObjcClass, sig: *mut c_void) -> *mut c_void {
    let Some(s) = signature(sig) else { return std::ptr::null_mut() };
    let args = s.args.iter().map(|a| vec![0u8; a.layout.size]).collect();
    let result = vec![0u8; s.result.layout.size];
    let mut inv = Invocation::default();
    (inv.signature, inv.args, inv.result) = (objc_retain(sig) as usize, args, result);
    alloc_with_payload(cls, Mutex::new(inv))
}

extern "C-unwind" fn inv_with_sig(cls: *const ObjcClass, _: *const c_char, sig: *mut c_void) -> *mut c_void {
    new_invocation(cls, sig)
}
extern "C-unwind" fn inv_sig(obj: *const c_void, _: *const c_char) -> *mut c_void {
    invocation(obj).map_or(0, |m| m.lock().unwrap().signature) as *mut c_void
}

fn word_argument(obj: *const c_void, idx: usize) -> usize {
    invocation(obj).and_then(|m| m.lock().unwrap().args.get(idx).and_then(|a| words_of(a).next())).unwrap_or(0) as usize
}

fn set_argument(obj: *const c_void, idx: usize, from: *const c_void) {
    let Some(m) = invocation(obj) else { return };
    let mut g = m.lock().unwrap();
    if let Some(a) = g.args.get_mut(idx) {
        unsafe { std::ptr::copy_nonoverlapping(from as *const u8, a.as_mut_ptr(), a.len()) };
    }
    if g.keeps_arguments {
        g.keep(idx);
    }
}

impl Invocation {
    /// Retains an object argument, or copies a C string one.
    fn keep(&mut self, idx: usize) {
        let Some(sig) = signature(self.signature as *const c_void) else { return };
        let Some(ty) = sig.args.get(idx) else { return };
        let Some(word) = words_of(&self.args[idx]).next().filter(|&w| w != 0) else { return };
        match ty.encoding.to_bytes().iter().find(|c| !b"rnNoORV".contains(c)) {
            Some(b'@') => self.retained.push(objc_retain(word as *mut c_void) as usize),
            Some(b'*') => {
                let copy = unsafe { CStr::from_ptr(word as *const c_char) }.to_owned();
                put_word(&mut self.args[idx], 0, copy.as_ptr() as u64);
                self.strings.push(copy);
            }
            _ => {}
        }
    }
}

extern "C-unwind" fn inv_get_sel(obj: *const c_void, _: *const c_char) -> *const c_char {
    word_argument(obj, 1) as *const c_char
}
extern "C-unwind" fn inv_set_sel(obj: *mut c_void, _: *const c_char, sel: *const c_char) {
    set_argument(obj, 1, &sel as *const _ as *const c_void);
}
extern "C-unwind" fn inv_get_target(obj: *const c_void, _: *const c_char) -> *mut c_void {
    word_argument(obj, 0) as *mut c_void
}
extern "C-unwind" fn inv_set_target(obj: *mut c_void, _: *const c_char, target: *mut c_void) {
    set_argument(obj, 0, &target as *const _ as *const c_void);
}
extern "C-unwind" fn inv_set_arg(obj: *mut c_void, _: *const c_char, from: *const c_void, idx: usize) {
    if !from.is_null() {
        set_argument(obj, idx, from);
    }
}
extern "C-unwind" fn inv_get_arg(obj: *const c_void, _: *const c_char, to: *mut c_void, idx: usize) {
    let Some(m) = invocation(obj).filter(|_| !to.is_null()) else { return };
    if let Some(a) = m.lock().unwrap().args.get(idx) {
        unsafe { std::ptr::copy_nonoverlapping(a.as_ptr(), to as *mut u8, a.len()) };
    }
}
extern "C-unwind" fn inv_get_ret(obj: *const c_void, _: *const c_char, to: *mut c_void) {
    let Some(m) = invocation(obj).filter(|_| !to.is_null()) else { return };
    let g = m.lock().unwrap();
    unsafe { std::ptr::copy_nonoverlapping(g.result.as_ptr(), to as *mut u8, g.result.len()) };
}
extern "C-unwind" fn inv_set_ret(obj: *mut c_void, _: *const c_char, from: *const c_void) {
    let Some(m) = invocation(obj).filter(|_| !from.is_null()) else { return };
    let mut g = m.lock().unwrap();
    let n = g.result.len();
    unsafe { std::ptr::copy_nonoverlapping(from as *const u8, g.result.as_mut_ptr(), n) };
    // The result set here replaces whatever registers a call left.
    if let Some(a) = g.arrived.as_mut() {
        a.frame.int_result = [0; 2];
    }
    let first = words_of(&g.result).next().unwrap_or(0);
    if let Some(a) = g.arrived.as_mut() {
        a.frame.int_result[0] = first;
    }
}
extern "C-unwind" fn inv_retain_args(obj: *mut c_void, _: *const c_char) {
    let Some(m) = invocation(obj) else { return };
    let mut g = m.lock().unwrap();
    if !std::mem::replace(&mut g.keeps_arguments, true) {
        for i in 0..g.args.len() {
            g.keep(i);
        }
    }
}
extern "C-unwind" fn inv_args_retained(obj: *const c_void, _: *const c_char) -> bool {
    invocation(obj).is_some_and(|m| m.lock().unwrap().keeps_arguments)
}

/// Sends the frame's message, storing what comes back in it. `passed_on`: its receiver has no
/// method for it, so that it is one of ours that takes it further.
fn send_frame(frame: &mut CallFrame, stret: bool, passed_on: bool) {
    #[cfg(target_arch = "x86_64")]
    if passed_on || !guest_imps_are_hooked() {
        let send = if stret {
            obuntu_abi_objc::dispatch::objc_msgSend_stret_x64_trampoline as *const c_void
        } else {
            obuntu_abi_objc::dispatch::objc_msgSend_x64_trampoline as *const c_void
        };
        unsafe { obuntu_abi_objc::forward::call_frame(frame, send) };
        return;
    }
    debug_assert!(!stret || guest_imps_are_hooked());
    // Arm64 methods run through the runtime's own dispatch, which takes the integer
    // arguments, four floating-point ones and a rectangle.
    let i = frame.ints.map(|v| v as usize);
    let mut rect = [0.0; 4];
    for (r, n) in rect.iter_mut().zip(0..frame.stack_words) {
        *r = f64::from_bits(unsafe { *frame.stack.add(n) });
    }
    set_app_msg_fp_and_rect([0, 1, 2, 3].map(|n| f64::from_bits(frame.vectors[n][0])), rect);
    frame.int_result[0] = objc_msgSend(i[0] as *mut c_void, i[1] as *const c_char, i[2], i[3], i[4], i[5]) as u64;
}

fn invoke(obj: *mut c_void) {
    let Some(m) = invocation(obj) else { return };
    let mut g = m.lock().unwrap();
    let Some(sig) = signature(g.signature as *const c_void) else { return };
    let (mut frame, mut stack, stret) = match (&g.arrived, sig.typed) {
        // Our methods without types: the registers as they came, with the receiver changed.
        (Some(a), false) => {
            let mut f = a.frame;
            for (n, arg) in g.args.iter().enumerate().take(6 - a.stret as usize) {
                f.ints[n + a.stret as usize] = words_of(arg).next().unwrap_or(0);
            }
            (f, a.stack.clone(), a.stret)
        }
        _ => {
            let stret = returned_in_memory(&sig.result.layout);
            let (places, words) = place_arguments(&sig.args, stret);
            let (mut f, mut stack) = (CallFrame::new(), vec![0u64; words]);
            for (arg, places) in g.args.iter().zip(places) {
                for (p, w) in places.into_iter().zip(words_of(arg)) {
                    match p {
                        Place::Int(n) => f.ints[n] = w,
                        Place::Vector(n) => f.vectors[n][0] = w,
                        Place::Stack(n) => stack[n] = w,
                    }
                }
            }
            (f, stack, stret)
        }
    };
    let typed = sig.typed;
    let own_way = typed && guest_imps_are_hooked();
    let to = if own_way {
        let (target, sel) = (word_of(&g.args[0]) as *mut c_void, word_of(&g.args[1]) as *const c_char);
        let args = g.args.clone();
        drop(g);
        let to = obuntu_abi_objc::dispatch::destination(target, sel).filter(|d| !d.imp.is_null()).map(|to| (to, sel, args));
        g = m.lock().unwrap();
        to
    } else {
        None
    };
    let passed_on = own_way && to.is_none();
    if let Some((to, sel, args)) = to {
        drop(g);
        let types: Vec<u8> = std::iter::once(&sig.result).chain(&sig.args).flat_map(|t| t.encoding.to_bytes().to_vec()).collect();
        let r = call_typed(to.receiver, sel, to.imp, &types, &args[2..]);
        m.lock().unwrap().result = r;
        return;
    }
    let mut memory = vec![0u64; if typed { sig.result.layout.size.div_ceil(8) } else { 0 }];
    if stret && typed {
        frame.ints[0] = memory.as_mut_ptr() as u64;
    }
    let result = &sig.result.layout;
    frame.returns_x87 = (typed && !stret && result.size > 0 && eightbytes(result).is_none()) as u64;
    (frame.stack, frame.stack_words) = (stack.as_mut_ptr(), stack.len());
    // The method may use this invocation.
    drop(g);
    send_frame(&mut frame, stret, passed_on);
    let mut g = m.lock().unwrap();
    g.result = if stret && typed {
        memory.iter().flat_map(|w| w.to_le_bytes()).take(result.size).collect()
    } else {
        result_from_frame(result, &frame)
    };
    if let Some(a) = g.arrived.as_mut() {
        a.frame.int_result = frame.int_result;
        a.frame.vector_result = frame.vector_result;
    }
}

extern "C-unwind" fn inv_invoke(obj: *mut c_void, _: *const c_char) {
    if word_argument(obj, 0) != 0 && word_argument(obj, 1) != 0 {
        invoke(obj);
    }
}
extern "C-unwind" fn inv_invoke_with_target(obj: *mut c_void, sel: *const c_char, target: *mut c_void) {
    inv_set_target(obj, sel, target);
    inv_invoke(obj, sel);
}

/// `forwardInvocation:` for a message that arrived in `frame`.
fn forward(frame: &mut CallFrame, stret: bool) -> bool {
    let at = stret as usize;
    let (target, sel) = (frame.ints[at] as *mut c_void, frame.ints[at + 1] as *const c_char);
    let ask = intern_sel("methodSignatureForSelector:");
    if class_getMethodImplementation(object_getClass(target), ask).is_null() {
        return false;
    }
    let sig_obj = objc_msgSend(target, ask, sel as usize, 0, 0, 0);
    let Some(sig) = signature(sig_obj) else { return false };
    let inv = new_invocation(get_class("NSInvocation"), sig_obj);
    {
        let mut g = invocation(inv).unwrap().lock().unwrap();
        let (places, words) = place_arguments(&sig.args, stret);
        // Without types there may be arguments on the stack that nothing counts.
        let words = if sig.typed { words } else { 8 };
        let given = if frame.stack_words == 0 { words } else { words.min(frame.stack_words) };
        let stack: Vec<u64> = (0..given).map(|n| unsafe { *frame.stack.add(n) }).collect();
        for (arg, places) in g.args.iter_mut().zip(places) {
            for (n, p) in places.into_iter().enumerate() {
                let w = match p {
                    Place::Int(i) => frame.ints[i],
                    Place::Vector(i) => frame.vectors[i][0],
                    Place::Stack(i) => stack.get(i).copied().unwrap_or(0),
                };
                put_word(arg, n, w);
            }
        }
        if !sig.typed {
            g.arrived = Some(Arrived { frame: *frame, stack, stret });
        }
    }
    objc_msgSend(target, intern_sel("forwardInvocation:"), inv as usize, 0, 0, 0);
    {
        let g = invocation(inv).unwrap().lock().unwrap();
        match &g.arrived {
            Some(a) => {
                frame.int_result = a.frame.int_result;
                frame.vector_result = a.frame.vector_result;
            }
            None if stret => {
                unsafe { std::ptr::copy_nonoverlapping(g.result.as_ptr(), frame.ints[0] as *mut u8, g.result.len()) };
                frame.int_result[0] = frame.ints[0];
            }
            None => result_to_frame(&sig.result.layout, &g.result, frame),
        }
    }
    objc_release(inv);
    true
}

// --- NSProxy ---

/// `NSProxy` is a root class of its own: what it does not implement, including questions
/// like `isKindOfClass:` and `respondsToSelector:`, goes to the object it stands for.
fn register_proxy() {
    if !obuntu_abi_objc::runtime::objc_getClass(c"NSProxy".as_ptr()).is_null() {
        return;
    }
    let object = get_class("NSObject");
    let proxy = objc_allocateRootClass(c"NSProxy".as_ptr());
    let borrow = |to: *mut ObjcClass, from: *const ObjcClass, sels: &[&str]| {
        for s in sels {
            let imp = class_getMethodImplementation(from, intern_sel(s));
            if !imp.is_null() {
                add_method(to, s, imp);
            }
        }
    };
    borrow(proxy, object, &["retain", "release", "autorelease", "dealloc", "self", "class", "superclass", "hash", "isEqual:", "description", "debugDescription"]);
    let (meta, object_meta) = unsafe { ((*proxy).isa as *mut ObjcClass, (*object).isa) };
    borrow(meta, object_meta, &["alloc", "allocWithZone:", "class", "superclass", "initialize", "load", "isSubclassOfClass:", "instancesRespondToSelector:", "instanceMethodForSelector:", "instanceMethodSignatureForSelector:", "conformsToProtocol:", "respondsToSelector:"]);
    add_method(proxy, "isProxy", yes as *const c_void);
    add_method(proxy, "retainCount", one as *const c_void);
    objc_registerClassPair(proxy);
}

extern "C-unwind" fn yes(_: *mut c_void, _: *const c_char) -> bool {
    true
}
extern "C-unwind" fn no(_: *mut c_void, _: *const c_char) -> bool {
    false
}
extern "C-unwind" fn one(_: *mut c_void, _: *const c_char) -> usize {
    1
}

pub fn register() {
    let sig = define_class::<Signature>("NSMethodSignature", std::ptr::null());
    add_class_method(sig, "signatureWithObjCTypes:", sig_with_types as *const c_void);
    add_method(sig, "numberOfArguments", sig_num_args as *const c_void);
    add_method(sig, "methodReturnLength", sig_ret_len as *const c_void);
    add_method(sig, "methodReturnType", sig_ret_type as *const c_void);
    add_method(sig, "getArgumentTypeAtIndex:", sig_arg_type as *const c_void);
    add_method(sig, "frameLength", sig_frame_len as *const c_void);
    add_method(sig, "isOneway", sig_is_oneway as *const c_void);

    let inv = define_class::<Mutex<Invocation>>("NSInvocation", std::ptr::null());
    add_class_method(inv, "invocationWithMethodSignature:", inv_with_sig as *const c_void);
    add_method(inv, "methodSignature", inv_sig as *const c_void);
    add_method(inv, "selector", inv_get_sel as *const c_void);
    add_method(inv, "setSelector:", inv_set_sel as *const c_void);
    add_method(inv, "target", inv_get_target as *const c_void);
    add_method(inv, "setTarget:", inv_set_target as *const c_void);
    add_method(inv, "setArgument:atIndex:", inv_set_arg as *const c_void);
    add_method(inv, "getArgument:atIndex:", inv_get_arg as *const c_void);
    add_method(inv, "getReturnValue:", inv_get_ret as *const c_void);
    add_method(inv, "setReturnValue:", inv_set_ret as *const c_void);
    add_method(inv, "retainArguments", inv_retain_args as *const c_void);
    add_method(inv, "argumentsRetained", inv_args_retained as *const c_void);
    add_method(inv, "invoke", inv_invoke as *const c_void);
    add_method(inv, "invokeWithTarget:", inv_invoke_with_target as *const c_void);
    add_method(get_class("NSObject") as *mut ObjcClass, "isProxy", no as *const c_void);
    register_proxy();
    obuntu_abi_objc::forward::set_invocation_handler(forward);
}

#[cfg(test)]
#[cfg(target_arch = "x86_64")]
mod tests {
    use super::*;
    use obuntu_abi_objc::runtime::{class_addMethod, class_createInstance, objc_allocateClassPair, objc_getClass};

    #[repr(C)]
    #[derive(Clone, Copy, PartialEq, Debug)]
    struct Rect(f64, f64, f64, f64);
    #[repr(C)]
    #[derive(Clone, Copy, PartialEq, Debug)]
    struct Mixed(f64, i64);

    extern "C-unwind" fn real_scale(_: *mut c_void, _: *const c_char, r: Rect, by: f64, up: f32, n: i32) -> Rect {
        Rect(r.0 * by, r.1 + up as f64, r.2, n as f64)
    }
    extern "C-unwind" fn real_mixed(_: *mut c_void, _: *const c_char, m: Mixed, d: f64) -> Mixed {
        Mixed(m.0 + d, m.1 * 2)
    }
    extern "C-unwind" fn real_half(_: *mut c_void, _: *const c_char, d: f64) -> f64 {
        d / 2.0
    }
    extern "C-unwind" fn proxy_signature(obj: *mut c_void, _: *const c_char, sel: *const c_char) -> *mut c_void {
        let cls = object_getClass(behind(obj));
        crate::foundation_ext::signature_for(cls as *const c_void, sel, true)
    }
    extern "C-unwind" fn proxy_forward(obj: *mut c_void, _: *const c_char, inv: *mut c_void) {
        objc_msgSend(inv, intern_sel("invokeWithTarget:"), behind(obj) as usize, 0, 0, 0);
    }

    static BEHIND: Mutex<usize> = Mutex::new(0);
    fn behind(_: *mut c_void) -> *mut c_void {
        *BEHIND.lock().unwrap() as *mut c_void
    }

    #[test]
    fn layouts_follow_the_c_rules() {
        let read = |s: &str| read_method_types(s.as_bytes());
        let t = read("v48@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16@?<v@?@\"NSError\">24r*32");
        assert_eq!(t.iter().map(|t| t.layout.size).collect::<Vec<_>>(), [0, 8, 8, 32, 8, 8]);
        let t = read("{?=\"a\"c\"b\"i\"c\"[3s]}@:(u=qd)B^{x=ii}");
        assert_eq!(t.iter().map(|t| (t.layout.size, t.layout.align)).collect::<Vec<_>>(), [(16, 4), (8, 8), (8, 8), (8, 8), (1, 1), (8, 8)]);
        // {double, long} goes one half in each kind of register; 32 bytes go on the stack.
        let t = read("v@:{m=dq}{r=dddd}d");
        let (p, words) = place_arguments(&t[1..], false);
        assert_eq!(p[2], [Place::Vector(0), Place::Int(2)]);
        assert_eq!(p[3], [Place::Stack(0), Place::Stack(1), Place::Stack(2), Place::Stack(3)]);
        assert_eq!((&p[4][..], words), (&[Place::Vector(1)][..], 4));
    }

    #[test]
    fn a_proxy_forwards_every_kind_of_argument_and_result() {
        crate::init_foundation_classes();
        let real = objc_allocateClassPair(objc_getClass(c"NSObject".as_ptr()), c"ForwardTestReal".as_ptr(), 0);
        let add = |sel: &str, imp: *const c_void, types: &CStr| class_addMethod(real, intern_sel(sel), imp, types.as_ptr());
        add("scale:by:up:n:", real_scale as *const c_void, c"{r=dddd}@:{r=dddd}dfi");
        add("mixed:d:", real_mixed as *const c_void, c"{m=dq}@:{m=dq}d");
        class_addMethod(real, intern_sel("half:"), real_half as *const c_void, std::ptr::null());
        objc_registerClassPair(real);
        *BEHIND.lock().unwrap() = class_createInstance(real, 0) as usize;

        let proxy = objc_allocateClassPair(objc_getClass(c"NSProxy".as_ptr()), c"ForwardTestProxy".as_ptr(), 0);
        class_addMethod(proxy, intern_sel("methodSignatureForSelector:"), proxy_signature as *const c_void, c"@@::".as_ptr());
        class_addMethod(proxy, intern_sel("forwardInvocation:"), proxy_forward as *const c_void, c"v@:@".as_ptr());
        objc_registerClassPair(proxy);
        let p = class_createInstance(proxy, 0);

        let send = obuntu_abi_objc::dispatch::objc_msgSend_x64_trampoline as *const c_void;
        let stret = obuntu_abi_objc::dispatch::objc_msgSend_stret_x64_trampoline as *const c_void;
        type Scale = extern "C" fn(*mut Rect, *mut c_void, *const c_char, Rect, f64, f32, i32);
        let mut out = Rect(0.0, 0.0, 0.0, 0.0);
        let scale = unsafe { std::mem::transmute::<_, Scale>(stret) };
        scale(&mut out, p, intern_sel("scale:by:up:n:"), Rect(1.5, 2.0, 3.0, 4.0), 2.0, 0.5, -7);
        assert_eq!(out, Rect(3.0, 2.5, 3.0, -7.0));

        type Mix = extern "C-unwind" fn(*mut c_void, *const c_char, Mixed, f64) -> Mixed;
        let m = unsafe { std::mem::transmute::<_, Mix>(send) }(p, intern_sel("mixed:d:"), Mixed(1.0, 21), 0.25);
        assert_eq!(m, Mixed(1.25, 42));

        // A method with no recorded types still gets its registers and gives back its result.
        type Half = extern "C-unwind" fn(*mut c_void, *const c_char, f64) -> f64;
        assert_eq!(unsafe { std::mem::transmute::<_, Half>(send) }(p, intern_sel("half:"), 5.0), 2.5);

        // Questions about the proxy are answered by the object behind it.
        let asks = |sel: &str, arg: usize| objc_msgSend(p, intern_sel(sel), arg, 0, 0, 0) as usize & 0xff;
        assert_eq!(asks("respondsToSelector:", intern_sel("half:") as usize), 1);
        assert_eq!(asks("respondsToSelector:", intern_sel("quarter:") as usize), 0);
        assert_eq!(asks("isKindOfClass:", real as usize), 1);
        assert_eq!(asks("isProxy", 0), 1);
    }
}
