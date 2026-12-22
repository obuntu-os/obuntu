use super::*;

unsafe fn eval(c: *mut Ctx, src: &str) -> Ref {
    let s = jstr_from_str(src);
    let mut exc: Ref = 0;
    let r = JSEvaluateScript(c, s, 0, std::ptr::null_mut(), 1, &mut exc);
    JSStringRelease(s);
    assert_eq!(exc, 0, "exception in {src}");
    r
}

#[test]
fn eval_and_convert() {
    unsafe {
        let c = JSGlobalContextCreate(std::ptr::null_mut());
        let r = eval(c, "1 + 2");
        assert_eq!(JSValueGetType(c, r), T_NUMBER);
        assert_eq!(JSValueToNumber(c, r, std::ptr::null_mut()), 3.0);
        let r = eval(c, "'h\\u00e9llo ' + String.fromCodePoint(0x1F600) + '\\ud800'");
        let s = JSValueToStringCopy(c, r, std::ptr::null_mut());
        let units: Vec<u16> = jstr(s).to_vec();
        assert_eq!(units.len(), 9);
        assert_eq!(units[1], 0xe9);
        assert_eq!(units[6], 0xD83D);
        assert_eq!(units[8], 0xD800);
        let back = JSValueMakeString(c, s);
        let g = JSContextGetGlobalObject(c);
        let name = jstr_from_str("lone");
        object::JSObjectSetProperty(c, g, name, back, 0, std::ptr::null_mut());
        let r = eval(c, "lone.length + ':' + lone.charCodeAt(8).toString(16) + ':' + lone.codePointAt(6).toString(16)");
        let s2 = JSValueToStringCopy(c, r, std::ptr::null_mut());
        assert_eq!(jstr_string(s2), "9:d800:1f600");
        JSGlobalContextRelease(c);
    }
}

#[test]
fn exceptions_and_json() {
    unsafe {
        let c = JSGlobalContextCreate(std::ptr::null_mut());
        let s = jstr_from_str("throw new Error('boom')");
        let mut exc: Ref = 0;
        let r = JSEvaluateScript(c, s, 0, std::ptr::null_mut(), 1, &mut exc);
        assert_eq!(r, 0);
        assert_ne!(exc, 0);
        let m = object::JSObjectGetProperty(c, exc, jstr_from_str("message"), std::ptr::null_mut());
        assert_eq!(jstr_string(JSValueToStringCopy(c, m, std::ptr::null_mut())), "boom");
        let j = jstr_from_str("{\"a\":[1,2,{\"b\":null}]}");
        let v = JSValueMakeFromJSONString(c, j);
        assert_ne!(v, 0);
        let out = JSValueCreateJSONString(c, v, 0, std::ptr::null_mut());
        assert_eq!(jstr_string(out), "{\"a\":[1,2,{\"b\":null}]}");
        assert!(!JSCheckScriptSyntax(c, jstr_from_str("var = ;"), std::ptr::null_mut(), 1, std::ptr::null_mut()));
        JSGlobalContextRelease(c);
    }
}

unsafe extern "C" fn add_cb(c: *mut Ctx, _f: Ref, _this: Ref, argc: usize, argv: *const Ref, exc: *mut Ref) -> Ref {
    let mut sum = 0.0;
    for i in 0..argc {
        sum += JSValueToNumber(c, *argv.add(i), exc);
    }
    JSValueMakeNumber(c, sum)
}

#[test]
fn native_function_and_arrays() {
    unsafe {
        let c = JSGlobalContextCreate(std::ptr::null_mut());
        let name = jstr_from_str("nativeAdd");
        let f = object::JSObjectMakeFunctionWithCallback(c, name, Some(add_cb));
        let g = JSContextGetGlobalObject(c);
        object::JSObjectSetProperty(c, g, name, f, 0, std::ptr::null_mut());
        let r = eval(c, "nativeAdd(1, 2, 3.5)");
        assert_eq!(JSValueToNumber(c, r, std::ptr::null_mut()), 6.5);
        assert!(object::JSObjectIsFunction(c, f));
        let mut args = [JSValueMakeNumber(c, 4.0), JSValueMakeNumber(c, 5.0)];
        let r = object::JSObjectCallAsFunction(c, f, 0, 2, args.as_mut_ptr(), std::ptr::null_mut());
        assert_eq!(JSValueToNumber(c, r, std::ptr::null_mut()), 9.0);
        let arr = object::JSObjectMakeArray(c, 2, args.as_ptr(), std::ptr::null_mut());
        assert!(JSValueIsArray(c, arr));
        let el = object::JSObjectGetPropertyAtIndex(c, arr, 1, std::ptr::null_mut());
        assert_eq!(JSValueToNumber(c, el, std::ptr::null_mut()), 5.0);
        // exception thrown from native code reaches JS
        let r = eval(c, "try { nativeAdd(Symbol()); 'no' } catch (e) { 'caught' }");
        assert_eq!(jstr_string(JSValueToStringCopy(c, r, std::ptr::null_mut())), "caught");
        JSGlobalContextRelease(c);
    }
}

static mut FINALIZED: usize = 0;
unsafe extern "C" fn fin(o: Ref) {
    assert!(!object::JSObjectGetPrivate(o).is_null());
    FINALIZED += 1;
}
unsafe extern "C" fn get_prop(c: *mut Ctx, _o: Ref, name: *mut JsStr, _e: *mut Ref) -> Ref {
    let n = jstr_string(name);
    if n == "magic" {
        JSValueMakeNumber(c, 42.0)
    } else if n == "dynamicName" {
        JSValueMakeNumber(c, 7.0)
    } else {
        0
    }
}
unsafe extern "C" fn set_prop(c: *mut Ctx, o: Ref, name: *mut JsStr, v: Ref, _e: *mut Ref) -> bool {
    let _ = (c, o);
    jstr_string(name) == "swallow" && v != 0
}
unsafe extern "C" fn method(c: *mut Ctx, _f: Ref, this: Ref, _n: usize, _a: *const Ref, _e: *mut Ref) -> Ref {
    let p = object::JSObjectGetPrivate(this) as usize;
    JSValueMakeNumber(c, p as f64)
}
unsafe extern "C" fn sv_get(c: *mut Ctx, this: Ref, _n: *mut JsStr, _e: *mut Ref) -> Ref {
    JSValueMakeNumber(c, object::JSObjectGetPrivate(this) as usize as f64 * 2.0)
}
unsafe extern "C" fn names(_c: *mut Ctx, _o: Ref, acc: *mut object::NameArray) {
    let s = jstr_from_str("dynamicName");
    object::JSPropertyNameAccumulatorAddName(acc, s);
}

#[test]
fn classes_with_callbacks() {
    unsafe {
        let c = JSGlobalContextCreate(std::ptr::null_mut());
        let funcs = [
            object::StaticFunctionC { name: c"getPrivate".as_ptr(), call: Some(method), attrs: 0 },
            object::StaticFunctionC { name: std::ptr::null(), call: None, attrs: 0 },
        ];
        let vals = [
            object::StaticValueC { name: c"doubled".as_ptr(), get: Some(sv_get), set: None, attrs: 2 },
            object::StaticValueC { name: std::ptr::null(), get: None, set: None, attrs: 0 },
        ];
        let def: object::ClassDefC = object::ClassDefC {
            version: 1,
            attributes: 0,
            class_name: c"Widget".as_ptr(),
            parent: std::ptr::null_mut(),
            static_values: vals.as_ptr(),
            static_functions: funcs.as_ptr(),
            initialize: None,
            finalize: Some(fin),
            has_property: None,
            get_property: Some(get_prop),
            set_property: Some(set_prop),
            delete_property: None,
            get_property_names: Some(names),
            call_as_function: None,
            call_as_constructor: None,
            has_instance: None,
            convert_to_type: None,
        };
        let cls = object::JSClassCreate(&def);
        let o = object::JSObjectMake(c, cls, 21 as *mut c_void);
        let g = JSContextGetGlobalObject(c);
        object::JSObjectSetProperty(c, g, jstr_from_str("w"), o, 0, std::ptr::null_mut());
        let r = eval(c, "w.getPrivate() + ':' + w.doubled + ':' + w.magic + ':' + w.nothing");
        assert_eq!(jstr_string(JSValueToStringCopy(c, r, std::ptr::null_mut())), "21:42:42:undefined");
        let r = eval(c, "w.plain = 7; w.swallow = 1; w.plain + ':' + ('plain' in w) + ':' + ('swallow' in w) + ':' + ('magic' in w)");
        assert_eq!(jstr_string(JSValueToStringCopy(c, r, std::ptr::null_mut())), "7:true:false:true");
        let r = eval(c, "Object.keys(w).join()");
        assert_eq!(jstr_string(JSValueToStringCopy(c, r, std::ptr::null_mut())), "plain,dynamicName");
        assert!(object::JSValueIsObjectOfClass(c, o, cls));
        JSGlobalContextRelease(c);
    }
}

#[test]
fn typed_arrays() {
    unsafe {
        let c = JSGlobalContextCreate(std::ptr::null_mut());
        let r = eval(c, "const t = new Uint16Array([1,2,3,4]).subarray(1,3); t");
        assert_eq!(object::JSValueGetTypedArrayType(c, r, std::ptr::null_mut()), 5);
        assert_eq!(object::JSObjectGetTypedArrayLength(c, r, std::ptr::null_mut()), 2);
        assert_eq!(object::JSObjectGetTypedArrayByteOffset(c, r, std::ptr::null_mut()), 2);
        let p = object::JSObjectGetTypedArrayBytesPtr(c, r, std::ptr::null_mut()) as *const u16;
        assert_eq!(*p, 2);
        let buf = object::JSObjectGetTypedArrayBuffer(c, r, std::ptr::null_mut());
        assert_eq!(object::JSObjectGetArrayBufferByteLength(c, buf, std::ptr::null_mut()), 8);
        let t = object::JSObjectMakeTypedArray(c, 3, 4, std::ptr::null_mut());
        assert_eq!(object::JSValueGetTypedArrayType(c, t, std::ptr::null_mut()), 3);
        let plain = eval(c, "({})");
        assert_eq!(object::JSValueGetTypedArrayType(c, plain, std::ptr::null_mut()), 10);
        JSGlobalContextRelease(c);
    }
}

#[test]
fn protect_symbols_promises_groups() {
    unsafe {
        let g = JSContextGroupCreate();
        let c = JSGlobalContextCreateInGroup(g, std::ptr::null_mut());
        let o = eval(c, "({a: 1})");
        JSValueProtect(c, o);
        let sym = JSValueMakeSymbol(c, jstr_from_str("tag"));
        assert_eq!(JSValueGetType(c, sym), T_SYMBOL);
        let r = eval(c, "globalThis.log = []; Promise.resolve(5).then(v => log.push(v)); log.length");
        assert_eq!(JSValueToNumber(c, r, std::ptr::null_mut()), 0.0);
        let r = eval(c, "log.join()");
        assert_eq!(jstr_string(JSValueToStringCopy(c, r, std::ptr::null_mut())), "5");
        assert!(JSValueIsEqual(c, JSValueMakeNumber(c, 1.0), JSValueMakeBoolean(c, true), std::ptr::null_mut()));
        assert!(!JSValueIsStrictEqual(c, JSValueMakeNumber(c, 1.0), JSValueMakeBoolean(c, true)));
        JSValueUnprotect(c, o);
        JSGlobalContextRelease(c);
        JSContextGroupRelease(g);
    }
}

#[test]
fn value_encoding() {
    unsafe {
        let c = JSGlobalContextCreate(std::ptr::null_mut());
        for d in [0.0, -0.0, 1.5, -2.25e300, f64::INFINITY, f64::NEG_INFINITY, 4294967296.0, 3.0, -7.0, i32::MIN as f64] {
            let v = JSValueMakeNumber(c, d);
            let back = JSValueToNumber(c, v, std::ptr::null_mut());
            assert_eq!(back.to_bits(), d.to_bits(), "{d}");
        }
        let n = JSValueMakeNumber(c, f64::NAN);
        assert!(JSValueToNumber(c, n, std::ptr::null_mut()).is_nan());
        assert!(JSValueIsNull(c, JSValueMakeNull(c)));
        assert!(JSValueIsUndefined(c, JSValueMakeUndefined(c)));
        assert!(JSValueToBoolean(c, JSValueMakeBoolean(c, true)));
        JSGlobalContextRelease(c);
    }
}


mod objc_tests {
    use super::super::*;
    use crate::frameworks::corefoundation::cf::bridge;
    use crate::frameworks::{foundation, objc as rt};

    unsafe fn s(recv: u64, sel: &str, args: &[u64]) -> u64 {
        rt::msg_send(recv, sel, args)
    }
    fn ns(t: &str) -> u64 {
        rt::push_autorelease(bridge::str_new(t, false) as u64)
    }
    fn text(o: u64) -> String {
        bridge::str_text(o as _).unwrap_or_default()
    }

    static SEEN: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
    extern "C" fn block_fn(_blk: *mut u8, msg: u64, n: u64) -> u64 {
        *SEEN.lock().unwrap() = format!("{}|{}", text(msg), n as i64);
        ns("from block")
    }
    #[repr(C)]
    struct Desc {
        reserved: u64,
        size: u64,
        sig: *const std::ffi::c_char,
    }
    unsafe impl Sync for Desc {}
    static DESC: Desc = Desc { reserved: 0, size: 40, sig: c"@32@?0@\"NSString\"8q16".as_ptr() };
    #[repr(C)]
    struct Blk {
        isa: u64,
        flags: i32,
        reserved: i32,
        invoke: u64,
        desc: *const Desc,
    }

    extern "C" fn dbl_fn(_blk: *mut u8, n: u64, d: f64, i: u64) -> f64 {
        d * 2.0 + n as f64 + i as f64
    }
    static DESC2: Desc = Desc { reserved: 0, size: 40, sig: c"d36@?0q8d16i24".as_ptr() };

    #[test]
    fn block_with_double_parameters() {
        unsafe {
            foundation::ensure();
            let jc = s(s(rt::class_by_name("JSContext"), "alloc", &[]), "init", &[]);
            let blk = Blk { isa: &crate::frameworks::blocks::NS_GLOBAL as *const u8 as u64, flags: (1 << 28) | (1 << 30), reserved: 0, invoke: dbl_fn as usize as u64, desc: &DESC2 };
            s(jc, "setObject:forKeyedSubscript:", &[&blk as *const Blk as u64, ns("mix")]);
            let r = s(jc, "evaluateScript:", &[ns("mix(3, 1.25, 4)")]);
            assert_eq!(bridge::num_as_f64(s(r, "toNumber", &[]) as _), Some(9.5));
        }
    }

    #[test]
    fn jscontext_and_jsvalue() {
        unsafe {
            foundation::ensure();
            let jc = s(s(rt::class_by_name("JSContext"), "alloc", &[]), "init", &[]);
            assert_ne!(jc, 0);
            let v = s(jc, "evaluateScript:", &[ns("var o = {a: 1, b: [1,2,'x'], s: 'hi', n: null}; o")]);
            assert_ne!(s(v, "isObject", &[]) & 0xFF, 0);
            let d = s(v, "toDictionary", &[]);
            assert_eq!(bridge::dict_count(d as _), 4);
            let b = s(v, "valueForProperty:", &[ns("b")]);
            let arr = s(b, "toArray", &[]);
            assert_eq!(bridge::arr_count(arr as _), 3);
            assert_eq!(text(s(s(v, "valueForProperty:", &[ns("s")]), "toString", &[])), "hi");
            let num = s(s(jc, "evaluateScript:", &[ns("6 * 7")]), "toNumber", &[]);
            assert_eq!(bridge::num_as_f64(num as _), Some(42.0));
            // native block callable from JS
            let blk = Blk { isa: &crate::frameworks::blocks::NS_GLOBAL as *const u8 as u64, flags: (1 << 28) | (1 << 30), reserved: 0, invoke: block_fn as usize as u64, desc: &DESC };
            s(jc, "setObject:forKeyedSubscript:", &[&blk as *const Blk as u64, ns("hostCall")]);
            let r = s(jc, "evaluateScript:", &[ns("hostCall('hello', 41) + '!'")]);
            assert_eq!(text(s(r, "toString", &[])), "from block!");
            assert_eq!(*SEEN.lock().unwrap(), "hello|41");
            // exception goes to the context
            let e = s(jc, "evaluateScript:", &[ns("nope.x")]);
            assert_ne!(s(e, "isUndefined", &[]) & 0xFF, 0);
            let ex = s(jc, "exception", &[]);
            assert_ne!(ex, 0);
            assert!(text(s(ex, "toString", &[])).contains("nope"));
            // callWithArguments / invokeMethod
            let f = s(jc, "evaluateScript:", &[ns("(function(a, b) { return a + b; })")]);
            let args = rt::push_autorelease(bridge::arr_new(&[bridge::num_f64(2.0), bridge::num_f64(3.0)], false) as u64);
            let sum = s(f, "callWithArguments:", &[args]);
            assert_eq!(bridge::num_as_f64(s(sum, "toNumber", &[]) as _), Some(5.0));
        }
    }
}

unsafe extern "C" fn conv(c: *mut Ctx, _o: Ref, ty: c_int, _e: *mut Ref) -> Ref {
    if ty == 4 {
        let s = jstr_from_str("widget!");
        let v = JSValueMakeString(c, s);
        JSStringRelease(s);
        v
    } else {
        JSValueMakeNumber(c, 41.0)
    }
}
unsafe extern "C" fn has_inst(_c: *mut Ctx, _ctor: Ref, inst: Ref, _e: *mut Ref) -> bool {
    inst != 0
}

#[test]
fn convert_to_type_and_has_instance() {
    unsafe {
        let c = JSGlobalContextCreate(std::ptr::null_mut());
        let def: object::ClassDefC = object::ClassDefC {
            version: 1,
            attributes: 0,
            class_name: c"Conv".as_ptr(),
            parent: std::ptr::null_mut(),
            static_values: std::ptr::null(),
            static_functions: std::ptr::null(),
            initialize: None,
            finalize: None,
            has_property: None,
            get_property: None,
            set_property: None,
            delete_property: None,
            get_property_names: None,
            call_as_function: None,
            call_as_constructor: None,
            has_instance: Some(has_inst),
            convert_to_type: Some(conv),
        };
        let cls = object::JSClassCreate(&def);
        let o = object::JSObjectMake(c, cls, std::ptr::null_mut());
        let g = JSContextGetGlobalObject(c);
        object::JSObjectSetProperty(c, g, jstr_from_str("w"), o, 0, std::ptr::null_mut());
        let r = eval(c, "(w + 1) + '|' + `${w}` + '|' + (w * 2) + '|' + ({} instanceof w)");
        assert_eq!(jstr_string(JSValueToStringCopy(c, r, std::ptr::null_mut())), "42|widget!|82|true");
        assert!(JSGlobalContextCreate(cls).is_null());
        JSGlobalContextRelease(c);
    }
}
