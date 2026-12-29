use super::context::ctx_of;
use crate::jsc::api::*;
use crate::objc::*;
use obuntu_abi_foundation::collections::{nsarray_from_vec, nsarray_to_vec, nsdict_from_pairs, nsmutablearray_from_vec};
use obuntu_abi_foundation::geometry::NSPoint;
use obuntu_abi_foundation::json::nsnull_singleton;
use obuntu_abi_foundation::payload::get_class;
use obuntu_abi_foundation::url_date::{nsdate_from_unix_secs, nsdate_to_unix_secs};
use obuntu_abi_foundation::values::{nsnumber_bool, nsnumber_double, nsnumber_int, nsnumber_to_val, NumberVal};
use obuntu_abi_objc::blocks::{BlockLiteral, _NSConcreteGlobalBlock, _NSConcreteStackBlock};
use obuntu_abi_objc::dispatch::objc_msgSend_abi;
use obuntu_abi_objc::ivar::add_property;
use obuntu_abi_objc::protocol::{class_addProtocol, objc_getProtocol, protocol_addProtocol, register_named_protocol, ProtocolMethod};
use obuntu_abi_objc::runtime::{class_addMethod, class_add_class_method, objc_allocateClassPair, objc_registerClassPair, objc_release, objc_retain_count, ObjcClass};
use obuntu_abi_objc::selector::intern_sel;
use std::ffi::{c_char, c_void};
use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};
use std::sync::{Mutex, Once};

fn setup() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        crate::register_symbols(&mut Default::default());
        register_test_classes();
    });
}

/// A context whose JavaScript lives only inside `f`.
fn with_context(f: impl FnOnce(Id)) {
    setup();
    pooled(|| {
        let x = send(send(cls("JSContext"), "alloc", &[]), "init", &[]);
        f(x);
        objc_release(x);
    });
}
fn eval(x: Id, src: &str) -> Id {
    send(x, "evaluateScript:", &[ns(src) as usize])
}
fn eval_str(x: Id, src: &str) -> String {
    text(send(eval(x, src), "toString", &[]))
}
fn set(x: Id, name: &str, o: Id) {
    send(x, "setObject:forKeyedSubscript:", &[o as usize, ns(name) as usize]);
}
fn gc(x: Id) {
    #[inline(never)]
    fn wipe_stack() {
        std::hint::black_box(&mut [0u8; 64 << 10]);
    }
    wipe_stack();
    unsafe { JSGarbageCollect(ctx_of(x)) };
}
fn double(n: Id) -> f64 {
    match nsnumber_to_val(n).unwrap() {
        NumberVal::Double(d) => d,
        NumberVal::Int(i) => i as f64,
        NumberVal::UInt(u) => u as f64,
        NumberVal::Bool(b) => b as u8 as f64,
    }
}
fn int(i: i64) -> Id {
    auto(nsnumber_int(i))
}
fn array(items: &[Id]) -> Id {
    auto(nsarray_from_vec(items.to_vec()))
}

/// A compiler-style block with a type signature.
#[repr(C)]
struct Descriptor {
    reserved: usize,
    size: usize,
    signature: *const c_char,
}
#[repr(C)]
struct TestBlock {
    header: BlockLiteral,
    captured: usize,
}
fn block(f: *const (), signature: &'static std::ffi::CStr, captured: usize) -> TestBlock {
    let d = Box::leak(Box::new(Descriptor { reserved: 0, size: std::mem::size_of::<TestBlock>(), signature: signature.as_ptr() }));
    TestBlock {
        header: BlockLiteral {
            isa: _NSConcreteStackBlock.as_ptr() as *const c_void,
            flags: AtomicI32::new(1 << 30),
            reserved: 0,
            invoke: f as *const c_void,
            descriptor: d as *const Descriptor as *const _,
        },
        captured,
    }
}
impl TestBlock {
    fn id(&self) -> Id {
        self as *const TestBlock as Id
    }
}

// ----- an exported class -----

/// Tests creating `TestPoint`s count them, so they run one at a time.
static POINTS: Mutex<()> = Mutex::new(());
static POINTS_ALIVE: AtomicUsize = AtomicUsize::new(0);
const POINT_LABEL: &str = "label";

extern "C-unwind" fn point_init(this: Id, _: Sel, name: Id, value: f64) -> Id {
    POINTS_ALIVE.fetch_add(1, Ordering::SeqCst);
    use obuntu_abi_foundation::props::{store, Kind};
    store(this, POINT_LABEL, Kind::Copy, name as u64);
    store(this, "value", Kind::Real, value.to_bits());
    this
}
extern "C-unwind" fn point_dealloc(_: Id, _: Sel) {
    POINTS_ALIVE.fetch_sub(1, Ordering::SeqCst);
}
extern "C-unwind" fn point_label(this: Id, _: Sel) -> Id {
    obuntu_abi_foundation::props::load(this, POINT_LABEL) as Id
}
extern "C-unwind" fn point_set_label(this: Id, _: Sel, v: Id) {
    obuntu_abi_foundation::props::store(this, POINT_LABEL, obuntu_abi_foundation::props::Kind::Copy, v as u64);
}
extern "C-unwind" fn point_scaled(this: Id, _: Sel, by: f64, offset: f32) -> f64 {
    f64::from_bits(obuntu_abi_foundation::props::load(this, "value")) * by + offset as f64
}
extern "C-unwind" fn point_corner(_: Id, _: Sel, p: NSPoint) -> NSPoint {
    NSPoint { x: p.x + 1.0, y: p.y * 2.0 }
}
extern "C-unwind" fn point_version(_: Id, _: Sel) -> i32 {
    -3
}
extern "C-unwind" fn point_secret(_: Id, _: Sel) -> i32 {
    1
}
extern "C-unwind" fn point_fail(_: Id, _: Sel) {
    let x = send(cls("JSContext"), "currentContext", &[]);
    let e = send(cls("JSValue"), "valueWithNewErrorFromMessage:inContext:", &[ns("native failure") as usize, x as usize]);
    send(x, "setException:", &[e as usize]);
}
extern "C-unwind" fn point_takes_string(_: Id, _: Sel, s: Id, value: Id) -> Id {
    ns(&format!("{}/{}", text(s), text(send(value, "toString", &[]))))
}

fn define(name: &std::ffi::CStr, list: &[(&str, *const ())]) -> *mut ObjcClass {
    let c = objc_allocateClassPair(get_class("NSObject"), name.as_ptr(), 0);
    for (sel, imp) in list {
        class_addMethod(c, intern_sel(sel), *imp as *const c_void, std::ptr::null());
    }
    objc_registerClassPair(c);
    c
}

fn register_test_classes() {
    let c = define(c"TestPoint", &[
        ("initWithName:value:", point_init as _),
        ("dealloc", point_dealloc as _),
        ("label", point_label as _),
        ("setLabel:", point_set_label as _),
        ("scaledBy:offset:", point_scaled as _),
        ("corner:", point_corner as _),
        ("secret", point_secret as _),
        ("fail", point_fail as _),
        ("join:with:", point_takes_string as _),
    ]);
    class_add_class_method(c, intern_sel("version"), point_version as *const c_void);
    add_property(c, "label".into(), "T@\"NSString\",C,N".into());
    let p = register_named_protocol("TestPointExports");
    protocol_addProtocol(p as *mut _, objc_getProtocol(c"JSExport".as_ptr()));
    for (sel, types) in [
        ("initWithName:value:", "@32@0:8@\"NSString\"16d24"),
        ("label", "@\"NSString\"16@0:8"),
        ("setLabel:", "v24@0:8@\"NSString\"16"),
        ("scaledBy:offset:", "d28@0:8d16f24"),
        ("corner:", "{CGPoint=dd}32@0:8{CGPoint=dd}16"),
        ("version", "i16@0:8"),
        ("fail", "v16@0:8"),
        ("join:with:", "@32@0:8@\"NSString\"16@\"JSValue\"24"),
        ("join:with:__JS_EXPORT_AS__glue:", "v24@0:8@16"),
    ] {
        let (required, instance) = (!sel.contains("__JS_EXPORT_AS__"), sel != "version");
        unsafe { &*p }.add_method(ProtocolMethod { sel: intern_sel(sel) as usize, types: types.into(), full_types: None, required, instance });
    }
    class_addProtocol(c, p);
    define(c"TestPlain", &[]);
}

#[test]
fn evaluates_and_converts_both_ways() {
    with_context(|x| {
        let v = eval(x, "var o = {a: 1, b: [1, , 'x', null], s: 'hi', t: true, d: new Date(1500), u: undefined, o: {}}; o.me = o; o");
        assert!(send_bool(v, "isObject", &[]));
        let d = send(v, "toDictionary", &[]);
        let at = |k: &str| send(d, "objectForKey:", &[ns(k) as usize]);
        assert_eq!(send(d, "count", &[]) as usize, 7, "undefined properties are left out");
        assert_eq!(double(at("a")), 1.0);
        assert!(matches!(nsnumber_to_val(at("t")), Some(NumberVal::Bool(true))));
        assert_eq!(nsdate_to_unix_secs(at("d")), Some(1.5));
        assert_eq!(at("me"), d, "a cycle stays a cycle");
        let b = nsarray_to_vec(at("b")).unwrap();
        assert_eq!((b.len(), b[1], text(b[2]), b[3]), (4, nsnull_singleton(), "x".into(), nsnull_singleton()));

        let list = nsmutablearray_from_vec(vec![int(1), ns("two"), auto(nsnumber_bool(true)), nsnull_singleton(), auto(nsdate_from_unix_secs(1.5))]);
        send(list, "addObject:", &[list as usize]);
        let dict = auto(nsdict_from_pairs(vec![(ns("list"), list), (ns("again"), list), (int(5), ns("number keys are dropped"))]));
        set(x, "given", dict);
        assert_eq!(eval_str(x, "given.list.slice(0, 5).map(v => v === null ? 'null' : v.constructor.name).join()"), "Number,String,Boolean,null,Date");
        assert_eq!(eval_str(x, "[given.list === given.again, given.list[5] === given.list, Object.keys(given).join(), +given.list[4]].join('|')"), "true|true|list,again|1500");
        send(list, "removeAllObjects", &[]);
        objc_release(list);
    });
}

#[test]
fn typed_accessors_and_predicates() {
    with_context(|x| {
        let v = |s: &str| eval(x, s);
        assert_eq!(send(v("-1"), "toUInt32", &[]) as u32, u32::MAX);
        assert_eq!(send(v("'12.7'"), "toInt32", &[]) as i32, 12);
        assert!(!send_bool(v("''"), "toBool", &[]));
        assert_eq!(double(send(v("6 * 7"), "toNumber", &[])), 42.0);
        assert_eq!(nsdate_to_unix_secs(send(v("2500"), "toDate", &[])), Some(2.5));
        assert!(send(v("undefined"), "toObject", &[]).is_null());
        assert_eq!(nsarray_to_vec(send(v("({length: 2, 0: 'a', 1: 'b'})"), "toArray", &[])).unwrap().len(), 2);
        assert!(send(v("5"), "toArray", &[]).is_null());
        assert!(text(send(send(x, "exception", &[]), "toString", &[])).contains("Cannot convert primitive to NSArray"));
        for (src, sel) in [("[]", "isArray"), ("new Date", "isDate"), ("null", "isNull"), ("Symbol()", "isSymbol"), ("1.5", "isNumber")] {
            assert!(send_bool(v(src), sel, &[]), "{src} {sel}");
        }
        assert!(send_bool(v("5"), "isEqualToObject:", &[int(5) as usize]));
        assert!(!send_bool(v("5"), "isEqualToObject:", &[ns("5") as usize]));
        assert!(send_bool(v("5"), "isEqualWithTypeCoercionToObject:", &[ns("5") as usize]));
        assert!(send_bool(v("[]"), "isInstanceOf:", &[v("Array") as usize]));
        // `double` arguments and results, as compiled code passes them
        let made = objc_msgSend_abi(cls("JSValue"), intern_sel("valueWithDouble:inContext:"), x as usize, 0, 0, 0, 0, 0, 0, 0, 2.5, 0.0, 0.0, 0.0);
        let to_double: extern "C-unwind" fn(Id, Sel) -> f64 = unsafe { std::mem::transmute(obuntu_abi_objc::runtime::class_getMethodImplementation(get_class("JSValue"), intern_sel("toDouble"))) };
        assert_eq!(to_double(made, intern_sel("toDouble")), 2.5);
    });
}

#[test]
fn properties_and_calls_through_jsvalue() {
    with_context(|x| {
        let o = eval(x, "({n: 1, add(a, b) { return this.n + a + b }})");
        send(o, "setValue:forProperty:", &[int(10) as usize, ns("n") as usize]);
        assert_eq!(double(send(send(o, "invokeMethod:withArguments:", &[ns("add") as usize, array(&[int(2), int(3)]) as usize]), "toNumber", &[])), 15.0);
        assert!(send_bool(o, "hasProperty:", &[ns("n") as usize]));
        assert!(send_bool(o, "deleteProperty:", &[ns("n") as usize]));
        assert!(!send_bool(o, "hasProperty:", &[ns("n") as usize]));
        let hidden = auto(nsdict_from_pairs(vec![(ns("value"), int(4)), (ns("enumerable"), auto(nsnumber_bool(false)))]));
        send(o, "defineProperty:descriptor:", &[ns("h") as usize, hidden as usize]);
        set(x, "o", o);
        assert_eq!(eval_str(x, "o.h + Object.keys(o).join()"), "4add");
        let list = eval(x, "['a', 'b']");
        send(list, "setObject:atIndexedSubscript:", &[ns("z") as usize, 1]);
        assert_eq!(text(send(send(list, "objectAtIndexedSubscript:", &[1]), "toString", &[])), "z");
        let map = send(eval(x, "Map"), "constructWithArguments:", &[array(&[]) as usize]);
        assert_eq!(text(send(map, "toString", &[])), "[object Map]");
        assert!(send(eval(x, "({})"), "callWithArguments:", &[0]).is_null(), "not a function");
    });
}

extern "C" fn handler(b: Id, _context: Id, exception: Id) {
    let out = unsafe { &*((*(b as *const TestBlock)).captured as *const Mutex<Vec<String>>) };
    out.lock().unwrap().push(text(send(exception, "toString", &[])));
}

#[test]
fn exceptions_reach_the_context_or_its_handler() {
    with_context(|x| {
        assert!(send_bool(eval(x, "nope.x"), "isUndefined", &[]));
        let e = send(x, "exception", &[]);
        assert!(text(send(e, "toString", &[])).contains("nope"));
        assert_eq!(send(send(e, "valueForProperty:", &[ns("line") as usize]), "toInt32", &[]) as i32, 1);
        send(x, "setException:", &[0]);
        assert!(send(x, "exception", &[]).is_null());
        let seen: Mutex<Vec<String>> = Mutex::default();
        let b = block(handler as _, c"v24@?0@\"JSContext\"8@\"JSValue\"16", &seen as *const _ as usize);
        send(x, "setExceptionHandler:", &[b.id() as usize]);
        eval(x, "throw 'one'");
        send(eval(x, "(function() { throw 'two' })"), "callWithArguments:", &[0]);
        eval(x, "try { throw 'caught' } catch {}");
        assert_eq!(*seen.lock().unwrap(), ["one", "two"]);
        assert!(send(x, "exception", &[]).is_null(), "the handler took them");
        send(x, "setExceptionHandler:", &[0]);
    });
}

extern "C" fn mixed(_b: Id, n: i64, d: f64, f: f32, small: i8, flag: bool) -> f64 {
    n as f64 + d * 2.0 + f as f64 * 100.0 + small as f64 * 1000.0 + flag as u8 as f64 * 0.5
}
extern "C" fn describe(b: Id, s: Id, v: Id, any: Id) -> Id {
    let inner = nsarray_to_vec(any).map_or(-1, |a| a.len() as i64);
    ns(&format!("{} {} {} {}", text(s), send_bool(v, "isObject", &[]), inner, unsafe { (*(b as *const TestBlock)).captured }))
}
extern "C" fn inspect_call(_b: Id) -> Id {
    let k = cls("JSContext");
    let args = nsarray_to_vec(send(k, "currentArguments", &[])).unwrap();
    let this = send(send(k, "currentThis", &[]), "valueForProperty:", &[ns("tag") as usize]);
    ns(&format!("{} {} {}", args.len(), text(send(this, "toString", &[])), send_bool(send(k, "currentCallee", &[]), "isObject", &[])))
}
extern "C" fn returns_block(b: Id) -> Id {
    unsafe { (*(b as *const TestBlock)).captured as Id }
}

#[test]
fn blocks_become_functions() {
    with_context(|x| {
        let m = block(mixed as _, c"d36@?0q8d16f24c28B32", 0);
        set(x, "mixed", m.id());
        assert_eq!(eval_str(x, "mixed(3, 1.25, 0.5, 257, 'yes')"), (3.0 + 2.5 + 50.0 + 1000.0 + 0.5).to_string());
        assert_eq!(eval_str(x, "mixed.call(null, 1) + typeof mixed"), "NaNfunction", "missing arguments are undefined");
        {
            let d = block(describe as _, c"@32@?0@\"NSString\"8@\"JSValue\"16@24", 7);
            set(x, "describe", d.id());
        } // the stack block is gone; JavaScript has its own copy
        assert_eq!(eval_str(x, "describe(42, {}, [1, 2])"), "42 true 2 7");
        let i = block(inspect_call as _, c"@8@?0", 0);
        set(x, "inspect", i.id());
        assert_eq!(eval_str(x, "({tag: 'T', inspect}).inspect(1, 2, 3)"), "3 T true");
        assert!(send(cls("JSContext"), "currentContext", &[]).is_null(), "only during a call");
        let r = block(returns_block as _, c"@?8@?0", m.id() as usize);
        set(x, "make", r.id());
        assert_eq!(eval_str(x, "make()(1, 1, 0, 0, false)"), "3");
        // no signature: nothing to convert by, so an opaque object that comes back unchanged
        let mut plain = block(mixed as _, c"", 0);
        plain.header.flags = AtomicI32::new(1 << 28);
        plain.header.isa = _NSConcreteGlobalBlock.as_ptr() as *const c_void;
        set(x, "plain", plain.id());
        assert_eq!(eval_str(x, "typeof plain"), "object");
        assert_eq!(send(eval(x, "plain"), "toObject", &[]), plain.id());
    });
}

#[test]
fn exported_classes_in_javascript() {
    let _s = POINTS.lock().unwrap_or_else(|e| e.into_inner());
    with_context(|x| {
        set(x, "Point", cls("TestPoint"));
        assert_eq!(eval_str(x, "var p = new Point('origin', 1.5); [p.label, p.scaledByOffset(4, 0.25), Point.version(), p instanceof Point].join()"), "origin,6.25,-3,true");
        assert_eq!(eval_str(x, "p.label = 'moved'; p.label + Object.keys(Object.getPrototypeOf(p)).join()"), "movedlabel");
        assert_eq!(eval_str(x, "JSON.stringify(p.corner({x: 1, y: 2}))"), r#"{"x":2,"y":4}"#);
        assert_eq!(eval_str(x, "p.glue('a', 7) + typeof p.joinWith"), "a/7undefined", "renamed with JSExportAs");
        assert_eq!(eval_str(x, "typeof p.secret"), "undefined", "not in the protocol");
        assert_eq!(eval_str(x, "try { p.fail(); 'no' } catch (e) { e.message }"), "native failure");
        assert_eq!(eval_str(x, "try { p.scaledByOffset.call({}, 1, 1) } catch (e) { e.name }"), "TypeError");
        let native = send(eval(x, "p"), "toObject", &[]);
        assert!(is_kind(native, "TestPoint"));
        set(x, "same", native);
        assert_eq!(eval_str(x, "p.extra = 5; same === p && same.extra"), "5", "one object, one wrapper");
        assert_eq!(send(eval(x, "Point"), "toObject", &[]), cls("TestPoint"));
        set(x, "plain", auto(send(send(cls("TestPlain"), "alloc", &[]), "init", &[])));
        assert_eq!(eval_str(x, "[typeof plain, plain.constructor.name, Object.keys(plain).length].join()"), "object,TestPlain,0");
        set(x, "Plain", cls("TestPlain"));
        assert_eq!(eval_str(x, "try { new Plain() } catch (e) { e.name + (plain instanceof Plain) }"), "TypeErrortrue");
    });
}

/// Wrapped objects are released when JavaScript drops them, and only then.
#[test]
fn wrapped_objects_are_garbage_collected() {
    let _s = POINTS.lock().unwrap_or_else(|e| e.into_inner());
    let before = POINTS_ALIVE.load(Ordering::SeqCst);
    let alive = || POINTS_ALIVE.load(Ordering::SeqCst) as isize - before as isize;
    with_context(|x| {
        set(x, "Point", cls("TestPoint"));
        pooled(|| eval(x, "var kept = new Point('kept', 0); for (let i = 0; i < 500; i++) { const p = new Point('x', i); p.self = p } 0"));
        assert!(alive() > 1);
        gc(x);
        assert!((1..8).contains(&alive()), "{} left, including cycles", alive());
        assert_eq!(eval_str(x, "kept.label"), "kept");
        // held by native code after JavaScript let go
        let o = pooled(|| obuntu_abi_objc::runtime::objc_retain(send(eval(x, "kept"), "toObject", &[])));
        pooled(|| eval(x, "kept = null"));
        for _ in 0..3 {
            pooled(|| eval(x, "(function pad(n) { return n ? pad(n - 1) : {} })(20)"));
            gc(x);
        }
        assert_eq!(objc_retain_count(o), 1);
        assert_eq!(text(point_label(o, std::ptr::null())), "kept");
        objc_release(o);
    });
    assert_eq!(alive(), 0, "closing the context releases the rest");
}

#[test]
fn values_keep_their_context_and_vm_shares_contexts() {
    setup();
    let v = pooled(|| {
        let x = send(send(cls("JSContext"), "alloc", &[]), "init", &[]);
        let v = obuntu_abi_objc::runtime::objc_retain(eval(x, "({still: 'here'})"));
        objc_release(x);
        v
    });
    pooled(|| {
        assert_eq!(text(send(send(v, "valueForProperty:", &[ns("still") as usize]), "toString", &[])), "here");
        let x = send(v, "context", &[]);
        let vm = send(x, "virtualMachine", &[]);
        let y = send(send(cls("JSContext"), "alloc", &[]), "initWithVirtualMachine:", &[vm as usize]);
        set(y, "v", v);
        assert_eq!(eval_str(y, "v.still"), "here");
        assert_eq!(send(y, "virtualMachine", &[]), vm);
        send(y, "setName:", &[ns("second") as usize]);
        assert_eq!(text(send(y, "name", &[])), "second");
        let same = send(cls("JSContext"), "contextWithJSGlobalContextRef:", &[ctx_of(y) as usize]);
        assert_eq!(same, y);
        objc_release(y);
    });
    objc_release(v);
}

/// A word on the stack can happen to look like a reference, so collection is checked on
/// groups of ten: nearly all must go, or all must stay.
#[test]
fn managed_values_are_weak_unless_owned() {
    let _s = POINTS.lock().unwrap_or_else(|e| e.into_inner());
    let before = POINTS_ALIVE.load(Ordering::SeqCst);
    let owners = || POINTS_ALIVE.load(Ordering::SeqCst) - before;
    with_context(|x| {
        let managed = |src: &str| pooled(|| obuntu_abi_objc::runtime::objc_retain(send(cls("JSManagedValue"), "managedValueWithValue:", &[eval(x, src) as usize])));
        let ten = |src: &str| -> Vec<Id> { (0..10).map(|i| managed(&src.replace('#', &i.to_string()))).collect() };
        let alive = |v: &[Id]| pooled(|| v.iter().filter(|&&m| !send(m, "value", &[]).is_null()).count());
        let churn = || {
            for _ in 0..3 {
                pooled(|| eval(x, "(function pad(n) { return n ? pad(n - 1) : {} })(20)"));
                gc(x);
            }
        };
        let gone = ten("({})");
        let global = ten("globalThis.g# = {v: 'global'}");
        let numbers = ten("#");
        churn();
        assert!(alive(&gone) <= 2, "{}", alive(&gone));
        assert_eq!((alive(&global), alive(&numbers)), (10, 10));
        pooled(|| assert_eq!(text(send(send(send(global[3], "value", &[]), "valueForProperty:", &[ns("v") as usize]), "toString", &[])), "global"));

        // Native objects owning a callback that refers back to them.
        set(x, "Point", cls("TestPoint"));
        pooled(|| eval(x, "globalThis.owners = []; for (let i = 0; i < 10; i++) owners.push(new Point('owner' + i, 0)); 0"));
        let callbacks = ten("(() => { const me = owners[#]; return function() { return me.label } })()");
        let vm = send(x, "virtualMachine", &[]);
        for (i, &m) in callbacks.iter().enumerate() {
            pooled(|| {
                let owner = send(eval(x, &format!("owners[{i}]")), "toObject", &[]);
                send(vm, "addManagedReference:withOwner:", &[m as usize, owner as usize]);
            });
        }
        churn();
        assert_eq!((alive(&callbacks), owners()), (10, 10), "owned values stay");
        pooled(|| assert_eq!(text(send(send(send(callbacks[4], "value", &[]), "callWithArguments:", &[0]), "toString", &[])), "owner4"));
        // Dropping the owners frees both sides, although each refers to the other.
        pooled(|| eval(x, "owners = null"));
        churn();
        assert!(alive(&callbacks) <= 2 && owners() <= 2, "{} {}", alive(&callbacks), owners());

        // Undoing the ownership makes values weak again.
        let owned = ten("({})");
        pooled(|| set(x, "o2", auto(send(send(cls("TestPlain"), "alloc", &[]), "init", &[]))));
        let each = |sel: &str| pooled(|| {
            let o2 = send(eval(x, "o2"), "toObject", &[]) as usize;
            for &m in &owned {
                send(vm, sel, &[m as usize, o2]);
            }
        });
        each("addManagedReference:withOwner:");
        let kept = alive(&owned);
        churn();
        assert_eq!(alive(&owned), kept);
        each("removeManagedReference:withOwner:");
        churn();
        assert!(alive(&owned) <= 2, "{}", alive(&owned));
        for m in [gone, global, numbers, callbacks, owned].into_iter().flatten() {
            objc_release(m);
        }
    });
    assert_eq!(owners(), 0);
}

extern "C" fn executor(b: Id, resolve: Id, reject: Id) {
    let out = unsafe { &*((*(b as *const TestBlock)).captured as *const AtomicUsize) };
    out.store(obuntu_abi_objc::runtime::objc_retain(resolve) as usize, Ordering::SeqCst);
    assert!(send_bool(reject, "isObject", &[]));
}

#[test]
fn promises_between_native_and_javascript() {
    with_context(|x| {
        let resolve = AtomicUsize::new(0);
        let b = block(executor as _, c"v24@?0@\"JSValue\"8@\"JSValue\"16", &resolve as *const _ as usize);
        let p = send(cls("JSValue"), "valueWithNewPromiseInContext:fromExecutor:", &[x as usize, b.id() as usize]);
        set(x, "p", p);
        eval(x, "globalThis.log = []; p.then(v => log.push('got ' + v))");
        assert_eq!(eval_str(x, "log.length"), "0");
        let resolve = resolve.load(Ordering::SeqCst) as Id;
        send(resolve, "callWithArguments:", &[array(&[auto(nsnumber_double(1.5))]) as usize]);
        objc_release(resolve);
        assert_eq!(eval_str(x, "log.join()"), "got 1.5");
        let rejected = send(cls("JSValue"), "valueWithNewPromiseRejectedWithReason:inContext:", &[ns("why") as usize, x as usize]);
        set(x, "r", rejected);
        eval(x, "r.catch(e => log.push(e))");
        assert_eq!(eval_str(x, "log.join()"), "got 1.5,why");
    });
}
