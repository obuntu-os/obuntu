use super::api::*;
use super::class::*;
use super::engine::*;
use super::object::*;
use super::typed::*;
use std::ffi::{c_int, c_void, CStr};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Tests that count process-wide things (leaked groups) or finalizers run one at a time.
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

const NO_EXC: *mut Ref = std::ptr::null_mut();

struct TestContext(*mut Ctx);
impl TestContext {
    fn new() -> TestContext {
        obuntu_abi_foundation::init_foundation_classes();
        TestContext(unsafe { JSGlobalContextCreate(std::ptr::null_mut()) })
    }
}
impl Drop for TestContext {
    fn drop(&mut self) {
        unsafe { JSGlobalContextRelease(self.0) };
    }
}

unsafe fn named<R>(s: &str, f: impl FnOnce(*mut JsStr) -> R) -> R {
    let j = jstr_from_str(s);
    let r = f(j);
    unsafe { JSStringRelease(j) };
    r
}
unsafe fn try_eval(c: *mut Ctx, src: &str) -> Result<Ref, Ref> {
    let mut exc = 0;
    let r = unsafe { named(src, |s| JSEvaluateScript(c, s, 0, std::ptr::null_mut(), 1, &mut exc)) };
    if exc != 0 { Err(exc) } else { Ok(r) }
}
unsafe fn eval(c: *mut Ctx, src: &str) -> Ref {
    unsafe { try_eval(c, src).unwrap_or_else(|e| panic!("{src}: {}", str_of(c, e))) }
}
unsafe fn str_of(c: *mut Ctx, v: Ref) -> String {
    unsafe {
        let s = JSValueToStringCopy(c, v, NO_EXC);
        let t = jstr_string(s);
        JSStringRelease(s);
        t
    }
}
unsafe fn eval_str(c: *mut Ctx, src: &str) -> String {
    unsafe { str_of(c, eval(c, src)) }
}
unsafe fn num(c: *mut Ctx, v: Ref) -> f64 {
    unsafe { to_number(c, v, NO_EXC) }
}
unsafe fn set_global(c: *mut Ctx, name: &str, v: Ref) {
    unsafe { named(name, |n| JSObjectSetProperty(c, JSContextGetGlobalObject(c), n, v, 0, NO_EXC)) }
}
unsafe fn prop(c: *mut Ctx, o: Ref, name: &str) -> Ref {
    unsafe { named(name, |n| JSObjectGetProperty(c, o, n, NO_EXC)) }
}
fn cells(c: *mut Ctx) -> usize {
    unsafe { (*(*c).group).cell_count() }
}
fn empty_class() -> ClassDef {
    unsafe { std::mem::zeroed() }
}
/// Overwrites dead stack below the caller so that old refs there do not keep values alive.
#[inline(never)]
fn wipe_stack() {
    let mut junk = [0u8; 64 << 10];
    std::hint::black_box(&mut junk);
}

#[test]
fn values_round_trip() {
    let t = TestContext::new();
    let c = t.0;
    for d in [0.0, -0.0, 1.5, -2.25e300, f64::INFINITY, f64::NEG_INFINITY, 4294967296.0, 3.0, -7.0, i32::MIN as f64, f64::MIN_POSITIVE] {
        assert_eq!(unsafe { num(c, number(d)) }.to_bits(), d.to_bits(), "{d}");
    }
    unsafe {
        assert!(num(c, number(f64::from_bits(0xffff_ffff_ffff_ffff))).is_nan());
        assert_eq!(JSValueGetType(c, eval(c, "1n << 80n")), T_BIGINT);
        assert_eq!(JSValueGetType(c, eval(c, "Symbol('x')")), T_SYMBOL);
        assert_eq!(JSValueIsNull(c, JSValueMakeNull(c)), 1);
        assert_eq!(JSValueIsUndefined(c, eval(c, "void 0")), 1);
        assert_eq!(JSValueToInt32(c, number(4294967295.0 + 5.0), NO_EXC), 4);
        assert_eq!(JSValueToUInt32(c, number(-1.0), NO_EXC), u32::MAX);
        assert_eq!(JSValueToInt64(c, eval(c, "-5n"), NO_EXC), -5);
        assert_eq!(str_of(c, JSBigIntCreateWithUInt64(c, u64::MAX, NO_EXC)), "18446744073709551615");
        assert_eq!(JSValueIsEqual(c, number(1.0), JSValueMakeBoolean(c, 1), NO_EXC), 1);
        assert_eq!(JSValueIsStrictEqual(c, number(1.0), JSValueMakeBoolean(c, 1)), 0);
        assert_eq!(JSValueIsDate(c, eval(c, "new Date(5)")), 1);
        assert_eq!(JSValueIsDate(c, eval(c, "({[Symbol.toStringTag]: 'Date'})")), 0);
        assert_eq!(JSValueIsArray(c, eval(c, "[1]")), 1);
        assert_ne!(JSValueIsInstanceOfConstructor(c, eval(c, "[]"), eval(c, "Array"), NO_EXC), 0);
    }
}

#[test]
fn strings_keep_every_utf16_unit() {
    let t = TestContext::new();
    let c = t.0;
    unsafe {
        let v = eval(c, "'h\\u00e9llo ' + String.fromCodePoint(0x1F600) + '\\ud800'");
        let s = JSValueToStringCopy(c, v, NO_EXC);
        assert_eq!((jstr(s).len(), jstr(s)[1], jstr(s)[6], jstr(s)[8]), (9, 0xe9, 0xD83D, 0xD800));
        set_global(c, "back", JSValueMakeString(c, s));
        assert_eq!(eval_str(c, "back.length + ':' + back.charCodeAt(8).toString(16) + ':' + back.codePointAt(6).toString(16)"), "9:d800:1f600");
        let mut buf = [0x7f as std::ffi::c_char; 4];
        assert_eq!(JSStringGetUTF8CString(s, buf.as_mut_ptr(), 3), 2, "the two-byte character does not fit");
        assert_eq!(CStr::from_ptr(buf.as_ptr()).to_bytes(), b"h");
        JSStringRelease(s);
        let cf = named("caf\u{e9}", |s| JSStringCopyCFString(std::ptr::null(), s));
        let back = JSStringCreateWithCFString(cf);
        assert_eq!(jstr_string(back), "caf\u{e9}");
        JSStringRelease(back);
    }
}

#[test]
fn exceptions_carry_message_and_position() {
    let t = TestContext::new();
    let c = t.0;
    unsafe {
        let mut exc = 0;
        let r = named("\nlet a = 1;\nthrow new Error('boom')", |s| named("file:///tmp/x.js", |u| JSEvaluateScript(c, s, 0, u, 10, &mut exc)));
        assert_eq!(r, 0);
        assert_eq!(str_of(c, prop(c, exc, "message")), "boom");
        assert_eq!(num(c, prop(c, exc, "line")), 12.0);
        assert_eq!(str_of(c, prop(c, exc, "sourceURL")), "file:///tmp/x.js");
        assert_eq!(str_of(c, try_eval(c, "throw 7").unwrap_err()), "7");
        assert_eq!(eval_str(c, "1 + 1"), "2", "the context works after an exception");
        let mut exc = 0;
        assert_eq!(named("var = ;", |s| JSCheckScriptSyntax(c, s, std::ptr::null_mut(), 1, &mut exc)), 0);
        assert!(str_of(c, exc).starts_with("SyntaxError"));
        assert_eq!(named("var x = 1; x", |s| JSCheckScriptSyntax(c, s, std::ptr::null_mut(), 1, NO_EXC)), 1);
        assert!(str_of(c, try_eval(c, "(function f() { return f() + 1 })()").unwrap_err()).contains("overflow"));
        assert_eq!(eval_str(c, "'still alive'"), "still alive");
    }
}

#[test]
fn json_and_property_apis() {
    let t = TestContext::new();
    let c = t.0;
    unsafe {
        let v = named("{\"a\":[1,2,{\"b\":null}]}", |s| JSValueMakeFromJSONString(c, s));
        let out = JSValueCreateJSONString(c, v, 0, NO_EXC);
        assert_eq!(jstr_string(out), "{\"a\":[1,2,{\"b\":null}]}");
        JSStringRelease(out);
        assert_eq!(named("{nope", |s| JSValueMakeFromJSONString(c, s)), 0);
        let mut exc = 0;
        assert!(JSValueCreateJSONString(c, eval(c, "var o = {}; o.o = o; o"), 0, &mut exc).is_null());
        assert!(str_of(c, exc).contains("TypeError"));

        let o = eval(c, "({x: 1, __proto__: {inherited: 2}})");
        named("fixed", |n| JSObjectSetProperty(c, o, n, number(3.0), 1 << 1 | 1 << 2, NO_EXC));
        set_global(c, "o", o);
        assert_eq!(eval_str(c, "o.fixed = 9; o.fixed + Object.keys(o).join()"), "3x");
        let names = JSObjectCopyPropertyNames(c, o);
        let list: Vec<String> = (0..JSPropertyNameArrayGetCount(names)).map(|i| jstr_string(JSPropertyNameArrayGetNameAtIndex(names, i))).collect();
        JSPropertyNameArrayRelease(names);
        assert_eq!(list, ["x", "inherited"]);
        assert_eq!(named("x", |n| JSObjectDeleteProperty(c, o, n, NO_EXC)), 1);
        assert_eq!(named("x", |n| JSObjectHasProperty(c, o, n)), 0);
        let sym = eval(c, "globalThis.key = Symbol('k')");
        JSObjectSetPropertyForKey(c, o, sym, number(5.0), 0, NO_EXC);
        assert_eq!(eval_str(c, "o[key]"), "5");
        assert_eq!(num(c, JSObjectGetPropertyForKey(c, o, sym, NO_EXC)), 5.0);
        let mut exc = 0;
        assert_eq!(named("bad", |n| JSObjectGetProperty(c, eval(c, "({get bad() { throw 'no' }})"), n, &mut exc)), 0);
        assert_eq!(str_of(c, exc), "no");
        let date = JSObjectMakeDate(c, 1, &number(86400000.0), NO_EXC);
        set_global(c, "date", date);
        assert_eq!(eval_str(c, "date.toISOString()"), "1970-01-02T00:00:00.000Z");
        let f = named("add", |n| named("a", |a| named("b", |b| named("return a + b", |body| {
            JSObjectMakeFunction(c, n, 2, [a, b].as_ptr(), body, std::ptr::null_mut(), 1, NO_EXC)
        }))));
        assert_eq!(num(c, JSObjectCallAsFunction(c, f, 0, 2, [number(4.0), number(5.0)].as_ptr(), NO_EXC)), 9.0);
        assert_eq!(JSObjectCallAsFunction(c, o, 0, 0, std::ptr::null(), NO_EXC), 0, "not callable");
    }
}

// ----- native callbacks -----

unsafe extern "C" fn sum(c: *mut Ctx, _f: Ref, _this: Ref, n: usize, args: *const Ref, exc: *mut Ref) -> Ref {
    let mut total = 0.0;
    for i in 0..n {
        total += unsafe { to_number(c, *args.add(i), exc) };
    }
    number(total)
}
unsafe extern "C" fn call_back(c: *mut Ctx, _f: Ref, this: Ref, n: usize, args: *const Ref, exc: *mut Ref) -> Ref {
    unsafe { JSObjectCallAsFunction(c, *args, this, n - 1, args.add(1), exc) }
}

#[test]
fn javascript_and_native_call_each_other() {
    let t = TestContext::new();
    let c = t.0;
    unsafe {
        set_global(c, "sum", named("sum", |n| JSObjectMakeFunctionWithCallback(c, n, sum as *const () as usize)));
        set_global(c, "back", JSObjectMakeFunctionWithCallback(c, std::ptr::null_mut(), call_back as *const () as usize));
        assert_eq!(eval_str(c, "sum(1, 2, 3.5)"), "6.5");
        assert_eq!(eval_str(c, "sum.name + typeof sum + sum.call(null, 1, 1) + sum.apply(null, [2, 3])"), "sumfunction25");
        assert_eq!(eval_str(c, "try { sum(Symbol()); 'no' } catch (e) { e.constructor.name }"), "TypeError");
        // JS -> native -> JS -> native, with `this` passed along
        assert_eq!(eval_str(c, "({k: 10, back}).back(function(a) { return sum(this.k, a) }, 5)"), "15");
        // an exception crosses both native frames
        assert_eq!(eval_str(c, "try { back(() => back(() => { throw new RangeError('deep') })) } catch (e) { e.name + e.message }"), "RangeErrordeep");
        // like JavaScriptCore, a missing `this` is the global object
        assert_eq!(eval_str(c, "back(function() { return this === globalThis })"), "true");
    }
}

static FINALIZED: AtomicUsize = AtomicUsize::new(0);
extern "C" fn count_finalize(o: Ref) {
    assert_eq!(unsafe { JSObjectGetPrivate(o) } as usize, 21);
    FINALIZED.fetch_add(1, Ordering::SeqCst);
}
unsafe extern "C" fn dynamic_get(_c: *mut Ctx, _o: Ref, name: *mut JsStr, exc: *mut Ref) -> Ref {
    match unsafe { jstr_string(name) }.as_str() {
        "magic" => number(42.0),
        "dynamicName" => number(7.0),
        "explode" => {
            unsafe { *exc = number(13.0) };
            0
        }
        _ => 0,
    }
}
unsafe extern "C" fn dynamic_set(_c: *mut Ctx, _o: Ref, name: *mut JsStr, _v: Ref, _e: *mut Ref) -> Bool {
    // garbage above the low byte, as compiled `bool` functions leave it
    0xABCD_00 | (unsafe { jstr_string(name) } == "swallow") as u64
}
unsafe extern "C" fn dynamic_names(_c: *mut Ctx, _o: Ref, acc: *mut NameArray) {
    unsafe { named("dynamicName", |s| JSPropertyNameAccumulatorAddName(acc, s)) };
}
unsafe extern "C" fn get_private(_c: *mut Ctx, _f: Ref, this: Ref, _n: usize, _a: *const Ref, _e: *mut Ref) -> Ref {
    number(unsafe { JSObjectGetPrivate(this) } as usize as f64)
}
unsafe extern "C" fn doubled(_c: *mut Ctx, this: Ref, _n: *mut JsStr, _e: *mut Ref) -> Ref {
    number(unsafe { JSObjectGetPrivate(this) } as usize as f64 * 2.0)
}

#[test]
fn classes_with_every_kind_of_property() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let end = StaticFunctionDef { name: std::ptr::null(), call: 0, attributes: 0 };
    let functions = [StaticFunctionDef { name: c"getPrivate".as_ptr(), call: get_private as *const () as usize, attributes: 0 }, end];
    let values = [
        StaticValueDef { name: c"doubled".as_ptr(), get: doubled as *const () as usize, set: 0, attributes: 1 << 1 },
        StaticValueDef { name: std::ptr::null(), get: 0, set: 0, attributes: 0 },
    ];
    let base = ClassDef { class_name: c"Base".as_ptr(), static_functions: functions.as_ptr(), finalize: count_finalize as *const () as usize, ..empty_class() };
    let before = FINALIZED.load(Ordering::SeqCst);
    unsafe {
        let base = JSClassCreate(&base);
        let widget = JSClassCreate(&ClassDef {
            class_name: c"Widget".as_ptr(),
            parent: base,
            static_values: values.as_ptr(),
            get_property: dynamic_get as *const () as usize,
            set_property: dynamic_set as *const () as usize,
            get_property_names: dynamic_names as *const () as usize,
            ..empty_class()
        });
        let t = TestContext::new();
        let c = t.0;
        let o = JSObjectMake(c, widget, 21 as *mut c_void);
        set_global(c, "w", o);
        assert_eq!(eval_str(c, "[w.getPrivate(), w.doubled, w.magic, w.nothing].join(':')"), "21:42:42:");
        assert_eq!(eval_str(c, "w.plain = 7; w.swallow = 1; [w.plain, 'plain' in w, 'swallow' in w, 'magic' in w, 'nope' in w].join()"), "7,true,false,true,false");
        assert_eq!(eval_str(c, "Object.keys(w).join()"), "plain,dynamicName");
        assert_eq!(eval_str(c, "String(w)"), "[object Widget]");
        assert_eq!(eval_str(c, "try { w.explode } catch (e) { 'threw ' + e }"), "threw 13");
        assert_eq!(eval_str(c, "delete w.plain; 'plain' in w"), "false");
        assert_eq!(JSValueIsObjectOfClass(c, o, base), 1);
        assert_eq!(JSValueIsObjectOfClass(c, eval(c, "({})"), base), 0);
        assert_eq!(JSObjectSetPrivate(eval(c, "({})"), 1 as *mut c_void), 0, "plain objects have no private data");
        JSClassRelease(widget);
        JSClassRelease(base);
        assert_eq!(FINALIZED.load(Ordering::SeqCst), before);
        drop(t);
        assert_eq!(FINALIZED.load(Ordering::SeqCst), before + 1, "freeing the group finalizes its objects");
    }
}

unsafe extern "C" fn construct_point(c: *mut Ctx, _ctor: Ref, n: usize, args: *const Ref, _e: *mut Ref) -> Ref {
    unsafe {
        let o = JSObjectMake(c, std::ptr::null_mut(), std::ptr::null_mut());
        named("n", |s| JSObjectSetProperty(c, o, s, number(n as f64), 0, NO_EXC));
        named("first", |s| JSObjectSetProperty(c, o, s, *args, 0, NO_EXC));
        o
    }
}
unsafe extern "C" fn convert(c: *mut Ctx, _o: Ref, ty: c_int, _e: *mut Ref) -> Ref {
    if ty == T_STRING { unsafe { string(c, "widget!") } } else { number(41.0) }
}
extern "C" fn always_instance(_c: *mut Ctx, _ctor: Ref, _v: Ref, _e: *mut Ref) -> Bool {
    1
}

#[test]
fn constructors_conversion_and_instanceof() {
    let t = TestContext::new();
    let c = t.0;
    unsafe {
        let class = JSClassCreate(&ClassDef { class_name: c"Conv".as_ptr(), has_instance: always_instance as *const () as usize, convert_to_type: convert as *const () as usize, ..empty_class() });
        set_global(c, "w", JSObjectMake(c, class, std::ptr::null_mut()));
        assert_eq!(eval_str(c, "(w + 1) + '|' + `${w}` + '|' + w * 2 + '|' + ({} instanceof w)"), "42|widget!|82|true");
        set_global(c, "Conv", JSObjectMakeConstructor(c, class, 0));
        assert_eq!(eval_str(c, "const k = new Conv(); [`${k}`, k.constructor === Conv, Conv.name].join()"), "widget!,true,Conv");
        set_global(c, "Point", JSObjectMakeConstructor(c, std::ptr::null_mut(), construct_point as *const () as usize));
        assert_eq!(eval_str(c, "const p = new Point('a', 'b'); p.first + p.n"), "a2");
        JSClassRelease(class);
    }
}

unsafe extern "C" fn global_get(c: *mut Ctx, o: Ref, name: *mut JsStr, _e: *mut Ref) -> Ref {
    unsafe {
        assert_eq!(JSObjectGetPrivate(o) as usize, 99, "callbacks get the real global object");
        match jstr_string(name).as_str() {
            "NSBundle" => string(c, "bridged"),
            _ => 0,
        }
    }
}
extern "C" fn global_init(_c: *mut Ctx, o: Ref) {
    assert_eq!(unsafe { JSObjectSetPrivate(o, 99 as *mut c_void) }, 1);
}

/// Script runtimes built on JavaScriptCore resolve native names through the global object's class.
#[test]
fn a_context_with_a_global_object_class() {
    let functions = [
        StaticFunctionDef { name: c"sum".as_ptr(), call: sum as *const () as usize, attributes: 0 },
        StaticFunctionDef { name: std::ptr::null(), call: 0, attributes: 0 },
    ];
    unsafe {
        let class = JSClassCreate(&ClassDef {
            class_name: c"Runtime".as_ptr(),
            static_functions: functions.as_ptr(),
            initialize: global_init as *const () as usize,
            get_property: global_get as *const () as usize,
            ..empty_class()
        });
        let g = JSContextGroupCreate();
        let c = JSGlobalContextCreateInGroup(g, class);
        JSClassRelease(class);
        assert_eq!(eval_str(c, "NSBundle + sum(1, 2)"), "bridged3");
        assert_eq!(eval_str(c, "var mine = 5; other = 6; mine + other + globalThis.mine"), "16");
        assert_eq!(eval_str(c, "typeof missing"), "undefined");
        assert!(str_of(c, try_eval(c, "missing").unwrap_err()).starts_with("ReferenceError"));
        assert_eq!(JSObjectGetPrivate(JSContextGetGlobalObject(c)) as usize, 99);
        JSGlobalContextRelease(c);
        JSContextGroupRelease(g);
    }
}

// ----- lifetime -----

static BIG_FINALIZED: AtomicUsize = AtomicUsize::new(0);
extern "C" fn count_big(_: Ref) {
    BIG_FINALIZED.fetch_add(1, Ordering::SeqCst);
}

#[inline(never)]
unsafe fn make_garbage(c: *mut Ctx, class: *mut Class, n: usize) {
    for _ in 0..n {
        std::hint::black_box(unsafe { JSObjectMake(c, class, std::ptr::null_mut()) });
    }
}

#[test]
fn unreferenced_values_are_collected_and_held_ones_survive() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    unsafe {
        let class = JSClassCreate(&ClassDef { finalize: count_big as *const () as usize, ..empty_class() });
        let t = TestContext::new();
        let c = t.0;
        let before = BIG_FINALIZED.load(Ordering::SeqCst);
        let done = || BIG_FINALIZED.load(Ordering::SeqCst) - before;
        // One value only on this stack, one protected, one reachable from JavaScript.
        let on_stack = JSObjectMake(c, class, std::ptr::null_mut());
        let hidden = {
            let p = JSObjectMake(c, class, std::ptr::null_mut());
            JSValueProtect(c, p);
            !p // not recognisable as a reference
        };
        set_global(c, "reachable", JSObjectMake(c, class, std::ptr::null_mut()));
        make_garbage(c, class, 1000);
        wipe_stack();
        JSGarbageCollect(c);
        assert!((990..=1000).contains(&done()), "collected {} of 1000", done());
        named("tag", |n| JSObjectSetProperty(c, on_stack, n, number(1.0), 0, NO_EXC));
        assert_eq!(num(c, prop(c, on_stack, "tag")), 1.0);
        named("tag", |n| JSObjectSetProperty(c, !hidden, n, number(2.0), 0, NO_EXC));
        assert_eq!(eval_str(c, "typeof reachable"), "object");
        JSValueUnprotect(c, !hidden);
        eval(c, "reachable = null; 0");
        // Without any explicit request the pile is bounded.
        for _ in 0..12 {
            make_garbage(c, class, 5000);
        }
        assert!(cells(c) < 25_000, "{} live refs", cells(c));
        JSClassRelease(class);
        drop(t);
        assert_eq!(done(), 1003 + 60_000);
    }
}

/// References in a translated Apple-chip program's stack count as held.
#[test]
fn guest_arm64_stacks_are_scanned() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    extern "C" fn host_function() {}
    unsafe {
        let class = JSClassCreate(&ClassDef { finalize: count_big as *const () as usize, ..empty_class() });
        let t = TestContext::new();
        let c = t.0;
        let before = BIG_FINALIZED.load(Ordering::SeqCst);
        #[inline(never)]
        unsafe fn fill(c: *mut Ctx, class: *mut Class, guest_stack: &mut [u64]) {
            for slot in guest_stack.iter_mut().rev().skip(2).take(100) {
                *slot = unsafe { JSObjectMake(c, class, std::ptr::null_mut()) };
            }
        }
        let mut guest_stack = vec![0u64; 32 * 1024];
        fill(c, class, &mut guest_stack);
        let sp = (guest_stack.as_ptr() as usize + guest_stack.len() * 8 - 1024) & !15;
        let mut ctx = obuntu_aot_arm64::context::Arm64Context::default();
        // Two frame records; the outer one, above all the refs, ends the chain.
        let top = guest_stack.len() - 2;
        let inner = top - 110;
        guest_stack[inner] = guest_stack.as_ptr().wrapping_add(top) as u64;
        guest_stack[top] = 0;
        ctx.x[29] = guest_stack.as_ptr().wrapping_add(inner) as u64;
        ctx.x[31] = sp as u64;
        ctx.guest_base = 1;
        ctx.native_text = 1;
        ctx.pcmap_ptr = 1;
        ctx.pcmap_len = 1;
        ctx.abi_call = host_function as *const () as usize as u64;
        std::hint::black_box(&mut ctx);
        wipe_stack();
        JSGarbageCollect(c);
        assert_eq!(BIG_FINALIZED.load(Ordering::SeqCst), before);
        ctx.x[31] = 0; // the guest frame returned
        std::hint::black_box(&mut ctx);
        wipe_stack();
        JSGarbageCollect(c);
        let freed = BIG_FINALIZED.load(Ordering::SeqCst) - before;
        assert!(freed >= 95, "{freed}");
        JSClassRelease(class);
    }
}

#[test]
fn values_used_by_other_threads_survive_and_groups_are_freed() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let leaked = LEAKED_GROUPS.load(Ordering::SeqCst);
    unsafe {
        let g = JSContextGroupCreate();
        let c = JSGlobalContextCreateInGroup(g, std::ptr::null_mut()) as usize;
        let threads: Vec<_> = (0..4)
            .map(|i| {
                std::thread::spawn(move || {
                    let c = c as *mut Ctx;
                    for n in 0..200 {
                        let o = eval(c, &format!("({{v: {}}})", i * 1000 + n));
                        if n % 20 == 0 {
                            JSGarbageCollect(c);
                        }
                        assert_eq!(num(c, prop(c, o, "v")), (i * 1000 + n) as f64);
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        let c = c as *mut Ctx;
        wipe_stack();
        JSGarbageCollect(c);
        assert!(cells(c) < 20, "values of finished threads are garbage: {}", cells(c));
        let second = JSGlobalContextCreateInGroup(g, std::ptr::null_mut());
        set_global(second, "shared", eval(c, "({from: 'first', f() { return this.from }})"));
        JSGlobalContextRelease(c);
        assert_eq!(eval_str(second, "shared.f()"), "first", "objects outlive the context that made them");
        eval(second, "globalThis.cycle = {}; cycle.self = cycle; cycle.f = () => cycle; Promise.resolve().then(() => cycle); 0");
        JSGlobalContextRelease(second);
        JSContextGroupRelease(g);
    }
    assert_eq!(LEAKED_GROUPS.load(Ordering::SeqCst), leaked);
}

unsafe extern "C" fn release_self(c: *mut Ctx, _f: Ref, _t: Ref, _n: usize, _a: *const Ref, _e: *mut Ref) -> Ref {
    unsafe { JSGlobalContextRelease(c) };
    number(1.0)
}

#[test]
fn a_context_can_be_released_from_inside_a_callback() {
    unsafe {
        let c = JSGlobalContextCreate(std::ptr::null_mut());
        JSGlobalContextRetain(c);
        set_global(c, "bye", JSObjectMakeFunctionWithCallback(c, std::ptr::null_mut(), release_self as *const () as usize));
        assert_eq!(eval_str(c, "bye() + 1"), "2");
        JSGlobalContextRelease(c);
    }
}

#[test]
fn weak_references_clear() {
    let t = TestContext::new();
    let c = t.0;
    unsafe {
        #[inline(never)]
        unsafe fn weak_to_new_object(c: *mut Ctx) -> *mut Weak {
            unsafe { JSWeakCreate(JSContextGetGroup(c), eval(c, "({})")) }
        }
        // A stale word on the stack may keep one of them; not all.
        let weak: Vec<_> = (0..20).map(|_| weak_to_new_object(c)).collect();
        let kept = JSWeakCreate(JSContextGetGroup(c), eval(c, "globalThis.kept = {v: 1}"));
        make_garbage(c, std::ptr::null_mut(), 50);
        wipe_stack();
        JSGarbageCollect(c);
        let cleared = weak.iter().filter(|&&w| JSWeakGetObject(w) == 0).count();
        assert_eq!(num(c, prop(c, JSWeakGetObject(kept), "v")), 1.0);
        for w in weak {
            JSWeakRelease(JSContextGetGroup(c), w);
        }
        JSWeakRelease(JSContextGetGroup(c), kept);
        assert!(cleared >= 17, "{cleared} of 20 cleared");
    }
}

#[test]
fn promises_settle_when_the_outermost_call_returns() {
    let t = TestContext::new();
    let c = t.0;
    unsafe {
        assert_eq!(eval_str(c, "globalThis.log = []; Promise.resolve(5).then(v => log.push(v)); log.length"), "0");
        assert_eq!(eval_str(c, "log.join()"), "5");
        let (mut resolve, mut reject) = (0, 0);
        set_global(c, "p", JSObjectMakeDeferredPromise(c, &mut resolve, &mut reject, NO_EXC));
        eval(c, "(async () => { log.push(await p); try { await Promise.reject('r') } catch (e) { log.push(e) } })(); 0");
        assert_eq!(eval_str(c, "log.join()"), "5");
        JSObjectCallAsFunction(c, resolve, 0, 1, &string(c, "native"), NO_EXC);
        assert_eq!(eval_str(c, "log.join()"), "5,native,r");
    }
}

#[test]
fn typed_arrays_of_every_kind() {
    static FREED: AtomicUsize = AtomicUsize::new(0);
    extern "C" fn dealloc(bytes: *mut c_void, ctx: *mut c_void) {
        assert_eq!(ctx as usize, 77);
        drop(unsafe { Box::from_raw(bytes as *mut [u8; 16]) });
        FREED.fetch_add(1, Ordering::SeqCst);
    }
    let t = TestContext::new();
    let c = t.0;
    let kinds = [
        ("Int8Array", 0, 1), ("Int16Array", 1, 2), ("Int32Array", 2, 4), ("Uint8Array", 3, 1), ("Uint8ClampedArray", 4, 1), ("Uint16Array", 5, 2),
        ("Uint32Array", 6, 4), ("Float32Array", 7, 4), ("Float64Array", 8, 8), ("BigInt64Array", 11, 8), ("BigUint64Array", 12, 8),
    ];
    unsafe {
        for (name, kind, size) in kinds {
            let a = JSObjectMakeTypedArray(c, kind, 3, NO_EXC);
            set_global(c, "a", a);
            assert_eq!(eval_str(c, "a.constructor.name"), name);
            assert_eq!(JSValueGetTypedArrayType(c, a, NO_EXC), kind);
            assert_eq!(JSObjectGetTypedArrayByteLength(c, a, NO_EXC), 3 * size);
            assert_eq!(JSObjectGetTypedArrayLength(c, a, NO_EXC), 3);
        }
        let v = eval(c, "new Uint16Array([1,2,3,4]).subarray(1,3)");
        assert_eq!(JSObjectGetTypedArrayByteOffset(c, v, NO_EXC), 2);
        assert_eq!(*(JSObjectGetTypedArrayBytesPtr(c, v, NO_EXC) as *const u16), 2);
        let buffer = JSObjectGetTypedArrayBuffer(c, v, NO_EXC);
        assert_eq!((JSValueGetTypedArrayType(c, buffer, NO_EXC), JSObjectGetArrayBufferByteLength(c, buffer, NO_EXC)), (9, 8));
        assert_eq!(JSValueGetTypedArrayType(c, eval(c, "({})"), NO_EXC), 10);
        let mut exc = 0;
        assert_eq!(JSObjectGetTypedArrayLength(c, eval(c, "({})"), &mut exc), 0);
        assert_ne!(exc, 0);
        // the app's own memory, shared with JavaScript
        let bytes = Box::into_raw(Box::new([0u8; 16]));
        let b = JSObjectMakeArrayBufferWithBytesNoCopy(c, bytes as *mut c_void, 16, dealloc as *const () as usize, 77 as *mut c_void, NO_EXC);
        set_global(c, "u", JSObjectMakeTypedArrayWithArrayBufferAndOffset(c, 6, b, 4, 2, NO_EXC));
        eval(c, "u[1] = 0x01020304; 0");
        assert_eq!(std::ptr::read(bytes)[8..12], [4, 3, 2, 1]);
        assert_eq!(FREED.load(Ordering::SeqCst), 0);
    }
    drop(t);
    assert_eq!(FREED.load(Ordering::SeqCst), 1);
}

/// `double` arguments and results work for Intel callers and for translated Apple-chip callers.
#[test]
fn floating_point_entry_points_work_for_both_architectures() {
    use obuntu_abi_swift::swiftcc::{swift_entry_body, SwiftFrame};
    let mut syms = std::collections::HashMap::new();
    super::register_symbols(&mut syms);
    let (make, to) = (syms["_JSValueMakeNumber"], syms["_JSValueToNumber"]);
    let t = TestContext::new();
    let c = t.0;
    unsafe {
        let intel_make: extern "C" fn(*mut Ctx, f64) -> Ref = std::mem::transmute(make);
        let intel_to: extern "C" fn(*mut Ctx, Ref, *mut Ref) -> f64 = std::mem::transmute(to);
        assert_eq!(intel_to(c, intel_make(c, 2.75), NO_EXC), 2.75);
        let mut exc = 0;
        assert!(intel_to(c, eval(c, "({valueOf() { throw 1 }})"), &mut exc).is_nan());
        assert_eq!(num(c, exc), 1.0);
        let mut f = SwiftFrame { arch: 1, ..Default::default() };
        f.gpr[0] = c as u64;
        f.xmm[0] = (-0.5f64).to_bits();
        swift_entry_body(make).unwrap()(&mut f);
        let mut g = SwiftFrame { arch: 1, ..Default::default() };
        g.gpr[..2].copy_from_slice(&[c as u64, f.ret[0]]);
        swift_entry_body(to).unwrap()(&mut g);
        assert_eq!(f64::from_bits(g.fret[0]), -0.5);
    }
}
