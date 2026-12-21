//! A small D-Bus binding over libdbus-1 (dlopen): own a bus name, serve method calls and
//! properties, emit signals.  Used for MPRIS2 (MediaPlayer) and the screen-cast portal.

#![allow(non_snake_case, dead_code, clippy::missing_safety_doc)]

use crate::frameworks::audio::dl::Lib;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::sync::OnceLock;

crate::dl_api! {
    pub struct Dbus {
        fn dbus_error_init(e: *mut u8);
        fn dbus_error_free(e: *mut u8);
        fn dbus_error_is_set(e: *const u8) -> u32;
        fn dbus_connection_open_private(addr: *const c_char, e: *mut u8) -> *mut c_void;
        fn dbus_bus_get_private(ty: c_int, e: *mut u8) -> *mut c_void;
        fn dbus_bus_register(c: *mut c_void, e: *mut u8) -> u32;
        fn dbus_bus_request_name(c: *mut c_void, name: *const c_char, flags: u32, e: *mut u8) -> c_int;
        fn dbus_bus_add_match(c: *mut c_void, rule: *const c_char, e: *mut u8);
        fn dbus_connection_add_filter(c: *mut c_void, f: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> c_int, user: *mut c_void, free: *const c_void) -> u32;
        fn dbus_connection_send(c: *mut c_void, m: *mut c_void, serial: *mut u32) -> u32;
        fn dbus_connection_send_with_reply_and_block(c: *mut c_void, m: *mut c_void, timeout: c_int, e: *mut u8) -> *mut c_void;
        fn dbus_connection_flush(c: *mut c_void);
        fn dbus_connection_read_write_dispatch(c: *mut c_void, timeout: c_int) -> u32;
        fn dbus_connection_close(c: *mut c_void);
        fn dbus_connection_unref(c: *mut c_void);
        fn dbus_connection_set_exit_on_disconnect(c: *mut c_void, v: u32);
        fn dbus_message_new_method_call(dest: *const c_char, path: *const c_char, iface: *const c_char, member: *const c_char) -> *mut c_void;
        fn dbus_message_new_method_return(m: *mut c_void) -> *mut c_void;
        fn dbus_message_new_error(m: *mut c_void, name: *const c_char, text: *const c_char) -> *mut c_void;
        fn dbus_message_new_signal(path: *const c_char, iface: *const c_char, name: *const c_char) -> *mut c_void;
        fn dbus_message_unref(m: *mut c_void);
        fn dbus_message_get_type(m: *mut c_void) -> c_int;
        fn dbus_message_get_path(m: *mut c_void) -> *const c_char;
        fn dbus_message_get_interface(m: *mut c_void) -> *const c_char;
        fn dbus_message_get_member(m: *mut c_void) -> *const c_char;
        fn dbus_message_get_sender(m: *mut c_void) -> *const c_char;
        fn dbus_message_get_signature(m: *mut c_void) -> *const c_char;
        fn dbus_message_get_no_reply(m: *mut c_void) -> u32;
        fn dbus_message_iter_init(m: *mut c_void, it: *mut u8) -> u32;
        fn dbus_message_iter_next(it: *mut u8) -> u32;
        fn dbus_message_iter_get_arg_type(it: *mut u8) -> c_int;
        fn dbus_message_iter_get_basic(it: *mut u8, out: *mut c_void);
        fn dbus_message_iter_recurse(it: *mut u8, sub: *mut u8);
        fn dbus_message_iter_init_append(m: *mut c_void, it: *mut u8);
        fn dbus_message_iter_append_basic(it: *mut u8, ty: c_int, v: *const c_void) -> u32;
        fn dbus_message_iter_open_container(it: *mut u8, ty: c_int, sig: *const c_char, sub: *mut u8) -> u32;
        fn dbus_message_iter_close_container(it: *mut u8, sub: *mut u8) -> u32;
    }
}

pub fn api() -> Option<&'static Dbus> {
    static A: OnceLock<Option<Dbus>> = OnceLock::new();
    A.get_or_init(|| Dbus::load(&Lib::open(&["libdbus-1.so.3"])?)).as_ref()
}

pub const TYPE_METHOD_CALL: c_int = 1;
pub const TYPE_METHOD_RETURN: c_int = 2;
pub const TYPE_ERROR: c_int = 3;
pub const TYPE_SIGNAL: c_int = 4;
pub const HANDLED: c_int = 0;
pub const NOT_YET_HANDLED: c_int = 1;

// type codes
pub const T_BYTE: c_int = b'y' as c_int;
pub const T_BOOL: c_int = b'b' as c_int;
pub const T_INT32: c_int = b'i' as c_int;
pub const T_UINT32: c_int = b'u' as c_int;
pub const T_INT64: c_int = b'x' as c_int;
pub const T_UINT64: c_int = b't' as c_int;
pub const T_DOUBLE: c_int = b'd' as c_int;
pub const T_STRING: c_int = b's' as c_int;
pub const T_OBJPATH: c_int = b'o' as c_int;
pub const T_VARIANT: c_int = b'v' as c_int;
pub const T_ARRAY: c_int = b'a' as c_int;
pub const T_DICT_ENTRY: c_int = b'e' as c_int;
pub const T_STRUCT: c_int = b'r' as c_int;
pub const T_UNIX_FD: c_int = b'h' as c_int;

/// A value to append to a message.
#[derive(Clone, Debug, PartialEq)]
pub enum V {
    U8(u8),
    Str(String),
    Obj(String),
    Bool(bool),
    I32(i32),
    U32(u32),
    I64(i64),
    U64(u64),
    F64(f64),
    Fd(i32),
    StrArray(Vec<String>),
    TypedArray(String, Vec<V>),
    Struct(Vec<V>),
    Variant(Box<V>),
    /// a{sv}
    Dict(Vec<(String, V)>),
    /// array of (key, value) with explicit signature ("{sv}") built from Dict only
    Raw(Vec<u8>),
}

fn cstr(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_default()
}

unsafe fn append(it: *mut u8, v: &V) {
    let d = api().unwrap();
    match v {
        V::U8(x) => {
            (d.dbus_message_iter_append_basic)(it, T_BYTE, x as *const _ as *const c_void);
        }
        V::Str(s) => {
            let c = cstr(s);
            let p = c.as_ptr();
            (d.dbus_message_iter_append_basic)(it, T_STRING, &p as *const _ as *const c_void);
        }
        V::Obj(s) => {
            let c = cstr(s);
            let p = c.as_ptr();
            (d.dbus_message_iter_append_basic)(it, T_OBJPATH, &p as *const _ as *const c_void);
        }
        V::Bool(b) => {
            let x = *b as u32;
            (d.dbus_message_iter_append_basic)(it, T_BOOL, &x as *const _ as *const c_void);
        }
        V::I32(x) => {
            (d.dbus_message_iter_append_basic)(it, T_INT32, x as *const _ as *const c_void);
        }
        V::U32(x) => {
            (d.dbus_message_iter_append_basic)(it, T_UINT32, x as *const _ as *const c_void);
        }
        V::I64(x) => {
            (d.dbus_message_iter_append_basic)(it, T_INT64, x as *const _ as *const c_void);
        }
        V::U64(x) => {
            (d.dbus_message_iter_append_basic)(it, T_UINT64, x as *const _ as *const c_void);
        }
        V::F64(x) => {
            (d.dbus_message_iter_append_basic)(it, T_DOUBLE, x as *const _ as *const c_void);
        }
        V::Fd(fd) => {
            (d.dbus_message_iter_append_basic)(it, T_UNIX_FD, fd as *const _ as *const c_void);
        }
        V::StrArray(a) => {
            let mut sub = [0u8; 256];
            (d.dbus_message_iter_open_container)(it, T_ARRAY, c"s".as_ptr(), sub.as_mut_ptr());
            for s in a {
                append(sub.as_mut_ptr(), &V::Str(s.clone()));
            }
            (d.dbus_message_iter_close_container)(it, sub.as_mut_ptr());
        }
        V::TypedArray(elem_sig, items) => {
            let cs = cstr(elem_sig);
            let mut sub = [0u8; 256];
            (d.dbus_message_iter_open_container)(it, T_ARRAY, cs.as_ptr(), sub.as_mut_ptr());
            for item in items {
                append(sub.as_mut_ptr(), item);
            }
            (d.dbus_message_iter_close_container)(it, sub.as_mut_ptr());
        }
        V::Struct(fields) => {
            let mut sub = [0u8; 256];
            (d.dbus_message_iter_open_container)(it, T_STRUCT, std::ptr::null(), sub.as_mut_ptr());
            for f in fields {
                append(sub.as_mut_ptr(), f);
            }
            (d.dbus_message_iter_close_container)(it, sub.as_mut_ptr());
        }
        V::Variant(inner) => {
            let sig = signature(inner);
            let c = cstr(&sig);
            let mut sub = [0u8; 256];
            (d.dbus_message_iter_open_container)(it, T_VARIANT, c.as_ptr(), sub.as_mut_ptr());
            append(sub.as_mut_ptr(), inner);
            (d.dbus_message_iter_close_container)(it, sub.as_mut_ptr());
        }
        V::Dict(entries) => {
            let mut arr = [0u8; 256];
            (d.dbus_message_iter_open_container)(it, T_ARRAY, c"{sv}".as_ptr(), arr.as_mut_ptr());
            for (k, val) in entries {
                let mut e = [0u8; 256];
                (d.dbus_message_iter_open_container)(arr.as_mut_ptr(), T_DICT_ENTRY, std::ptr::null(), e.as_mut_ptr());
                append(e.as_mut_ptr(), &V::Str(k.clone()));
                append(e.as_mut_ptr(), &V::Variant(Box::new(val.clone())));
                (d.dbus_message_iter_close_container)(arr.as_mut_ptr(), e.as_mut_ptr());
            }
            (d.dbus_message_iter_close_container)(it, arr.as_mut_ptr());
        }
        V::Raw(_) => {}
    }
}

pub fn signature(v: &V) -> String {
    match v {
        V::U8(_) => "y".into(),
        V::Str(_) => "s".into(),
        V::Obj(_) => "o".into(),
        V::Bool(_) => "b".into(),
        V::I32(_) => "i".into(),
        V::U32(_) => "u".into(),
        V::I64(_) => "x".into(),
        V::U64(_) => "t".into(),
        V::F64(_) => "d".into(),
        V::Fd(_) => "h".into(),
        V::StrArray(_) => "as".into(),
        V::TypedArray(elem, _) => format!("a{elem}"),
        V::Struct(fields) => format!("({})", fields.iter().map(signature).collect::<String>()),
        V::Variant(_) => "v".into(),
        V::Dict(_) => "a{sv}".into(),
        V::Raw(_) => "".into(),
    }
}

/// A received value (the shapes MPRIS and the portal use).
#[derive(Clone, Debug, PartialEq)]
pub enum R {
    Str(String),
    Obj(String),
    Bool(bool),
    I32(i32),
    U32(u32),
    I64(i64),
    U64(u64),
    F64(f64),
    Fd(i32),
    Array(Vec<R>),
    Struct(Vec<R>),
    Dict(Vec<(String, R)>),
    Variant(Box<R>),
    Other(c_int),
}

unsafe fn read_iter(it: *mut u8) -> Vec<R> {
    let d = api().unwrap();
    let mut out = Vec::new();
    loop {
        let ty = (d.dbus_message_iter_get_arg_type)(it);
        if ty == 0 {
            break;
        }
        out.push(read_one(it, ty));
        if (d.dbus_message_iter_next)(it) == 0 {
            break;
        }
    }
    out
}

unsafe fn read_one(it: *mut u8, ty: c_int) -> R {
    let d = api().unwrap();
    match ty {
        T_STRING | T_OBJPATH => {
            let mut p: *const c_char = std::ptr::null();
            (d.dbus_message_iter_get_basic)(it, &mut p as *mut _ as *mut c_void);
            let s = if p.is_null() { String::new() } else { CStr::from_ptr(p).to_string_lossy().into_owned() };
            if ty == T_STRING { R::Str(s) } else { R::Obj(s) }
        }
        T_BOOL => {
            let mut x = 0u32;
            (d.dbus_message_iter_get_basic)(it, &mut x as *mut _ as *mut c_void);
            R::Bool(x != 0)
        }
        T_INT32 => {
            let mut x = 0i32;
            (d.dbus_message_iter_get_basic)(it, &mut x as *mut _ as *mut c_void);
            R::I32(x)
        }
        T_UINT32 => {
            let mut x = 0u32;
            (d.dbus_message_iter_get_basic)(it, &mut x as *mut _ as *mut c_void);
            R::U32(x)
        }
        T_INT64 => {
            let mut x = 0i64;
            (d.dbus_message_iter_get_basic)(it, &mut x as *mut _ as *mut c_void);
            R::I64(x)
        }
        T_UINT64 => {
            let mut x = 0u64;
            (d.dbus_message_iter_get_basic)(it, &mut x as *mut _ as *mut c_void);
            R::U64(x)
        }
        T_DOUBLE => {
            let mut x = 0f64;
            (d.dbus_message_iter_get_basic)(it, &mut x as *mut _ as *mut c_void);
            R::F64(x)
        }
        T_UNIX_FD => {
            let mut fd = -1i32;
            (d.dbus_message_iter_get_basic)(it, &mut fd as *mut _ as *mut c_void);
            R::Fd(fd)
        }
        T_STRUCT => {
            let mut sub = [0u8; 256];
            (d.dbus_message_iter_recurse)(it, sub.as_mut_ptr());
            R::Struct(read_iter(sub.as_mut_ptr()))
        }
        T_VARIANT => {
            let mut sub = [0u8; 256];
            (d.dbus_message_iter_recurse)(it, sub.as_mut_ptr());
            let mut inner = read_iter(sub.as_mut_ptr());
            R::Variant(Box::new(inner.pop().unwrap_or(R::Other(0))))
        }
        T_ARRAY => {
            let mut sub = [0u8; 256];
            (d.dbus_message_iter_recurse)(it, sub.as_mut_ptr());
            let first = (d.dbus_message_iter_get_arg_type)(sub.as_mut_ptr());
            if first == T_DICT_ENTRY {
                let mut entries = Vec::new();
                loop {
                    let mut e = [0u8; 256];
                    (d.dbus_message_iter_recurse)(sub.as_mut_ptr(), e.as_mut_ptr());
                    let mut kv = read_iter(e.as_mut_ptr());
                    if kv.len() == 2 {
                        let v = kv.pop().unwrap();
                        if let R::Str(k) = kv.pop().unwrap() {
                            entries.push((k, v));
                        }
                    }
                    if (d.dbus_message_iter_next)(sub.as_mut_ptr()) == 0 {
                        break;
                    }
                }
                R::Dict(entries)
            } else {
                R::Array(read_iter(sub.as_mut_ptr()))
            }
        }
        other => R::Other(other),
    }
}

pub struct Msg(pub *mut c_void);
impl Msg {
    pub fn kind(&self) -> c_int {
        unsafe { (api().unwrap().dbus_message_get_type)(self.0) }
    }
    fn s(&self, f: unsafe extern "C" fn(*mut c_void) -> *const c_char) -> String {
        let p = unsafe { f(self.0) };
        if p.is_null() { String::new() } else { unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned() }
    }
    pub fn path(&self) -> String {
        self.s(api().unwrap().dbus_message_get_path)
    }
    pub fn interface(&self) -> String {
        self.s(api().unwrap().dbus_message_get_interface)
    }
    pub fn member(&self) -> String {
        self.s(api().unwrap().dbus_message_get_member)
    }
    pub fn sender(&self) -> String {
        self.s(api().unwrap().dbus_message_get_sender)
    }
    pub fn signature(&self) -> String {
        self.s(api().unwrap().dbus_message_get_signature)
    }
    pub fn args(&self) -> Vec<R> {
        let mut it = [0u8; 256];
        unsafe {
            if (api().unwrap().dbus_message_iter_init)(self.0, it.as_mut_ptr()) == 0 {
                return Vec::new();
            }
            read_iter(it.as_mut_ptr())
        }
    }
    pub fn no_reply(&self) -> bool {
        unsafe { (api().unwrap().dbus_message_get_no_reply)(self.0) != 0 }
    }
}
impl Drop for Msg {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { (api().unwrap().dbus_message_unref)(self.0) };
        }
    }
}

pub type Handler = Box<dyn FnMut(&Conn, &Msg) -> bool + Send>;

pub struct Conn {
    raw: *mut c_void,
    handler: std::sync::Mutex<Option<Handler>>,
}
unsafe impl Send for Conn {}
unsafe impl Sync for Conn {}

unsafe extern "C" fn filter(_c: *mut c_void, m: *mut c_void, user: *mut c_void) -> c_int {
    let conn = &*(user as *const Conn);
    let msg = Msg(m);
    let handled = {
        let mut g = conn.handler.lock().unwrap_or_else(|e| e.into_inner());
        match g.as_mut() {
            Some(h) => h(conn, &msg),
            None => false,
        }
    };
    std::mem::forget(msg); // libdbus owns the incoming message
    if handled { HANDLED } else { NOT_YET_HANDLED }
}

fn err_text(e: &[u8; 64]) -> String {
    unsafe {
        let d = api().unwrap();
        let msg = *(e.as_ptr().add(8) as *const *const c_char);
        let name = *(e.as_ptr() as *const *const c_char);
        let _ = d;
        let n = if name.is_null() { String::new() } else { CStr::from_ptr(name).to_string_lossy().into_owned() };
        let m = if msg.is_null() { String::new() } else { CStr::from_ptr(msg).to_string_lossy().into_owned() };
        format!("{n}: {m}")
    }
}

impl Conn {
    /// Connect to the session bus (honours DBUS_SESSION_BUS_ADDRESS) or to an explicit address.
    pub fn open(address: Option<&str>) -> Result<Box<Conn>, String> {
        let d = api().ok_or("libdbus-1 is not installed")?;
        let mut e = [0u8; 64];
        unsafe {
            (d.dbus_error_init)(e.as_mut_ptr());
            let raw = match address {
                Some(a) => {
                    let c = cstr(a);
                    let r = (d.dbus_connection_open_private)(c.as_ptr(), e.as_mut_ptr());
                    if !r.is_null() && (d.dbus_bus_register)(r, e.as_mut_ptr()) == 0 {
                        std::ptr::null_mut()
                    } else {
                        r
                    }
                }
                None => (d.dbus_bus_get_private)(0, e.as_mut_ptr()), // DBUS_BUS_SESSION
            };
            if raw.is_null() {
                let t = err_text(&e);
                (d.dbus_error_free)(e.as_mut_ptr());
                return Err(t);
            }
            (d.dbus_connection_set_exit_on_disconnect)(raw, 0);
            Ok(Box::new(Conn { raw, handler: std::sync::Mutex::new(None) }))
        }
    }

    /// Install the function that sees every incoming message; return true when it was handled.
    pub fn set_handler(&self, h: Handler) {
        *self.handler.lock().unwrap_or_else(|e| e.into_inner()) = Some(h);
        unsafe { (api().unwrap().dbus_connection_add_filter)(self.raw, filter, self as *const Conn as *mut c_void, std::ptr::null()) };
    }

    /// Own `name` (queues behind an existing owner, never replaces it). Returns whether it is ours.
    pub fn request_name(&self, name: &str) -> Result<bool, String> {
        let d = api().unwrap();
        let mut e = [0u8; 64];
        let c = cstr(name);
        unsafe {
            (d.dbus_error_init)(e.as_mut_ptr());
            let r = (d.dbus_bus_request_name)(self.raw, c.as_ptr(), 0, e.as_mut_ptr());
            if r < 0 {
                let t = err_text(&e);
                (d.dbus_error_free)(e.as_mut_ptr());
                return Err(t);
            }
            Ok(r == 1) // DBUS_REQUEST_NAME_REPLY_PRIMARY_OWNER
        }
    }

    pub fn add_match(&self, rule: &str) {
        let d = api().unwrap();
        let mut e = [0u8; 64];
        let c = cstr(rule);
        unsafe {
            (d.dbus_error_init)(e.as_mut_ptr());
            (d.dbus_bus_add_match)(self.raw, c.as_ptr(), e.as_mut_ptr());
            (d.dbus_error_free)(e.as_mut_ptr());
        }
    }

    pub fn reply(&self, to: &Msg, values: &[V]) {
        let d = api().unwrap();
        unsafe {
            let m = (d.dbus_message_new_method_return)(to.0);
            self.fill_and_send(m, values);
        }
    }
    pub fn error(&self, to: &Msg, name: &str, text: &str) {
        let d = api().unwrap();
        let (n, t) = (cstr(name), cstr(text));
        unsafe {
            let m = (d.dbus_message_new_error)(to.0, n.as_ptr(), t.as_ptr());
            self.fill_and_send(m, &[]);
        }
    }
    pub fn signal(&self, path: &str, iface: &str, name: &str, values: &[V]) {
        let d = api().unwrap();
        let (p, i, n) = (cstr(path), cstr(iface), cstr(name));
        unsafe {
            let m = (d.dbus_message_new_signal)(p.as_ptr(), i.as_ptr(), n.as_ptr());
            self.fill_and_send(m, values);
        }
    }
    unsafe fn fill_and_send(&self, m: *mut c_void, values: &[V]) {
        let d = api().unwrap();
        if m.is_null() {
            return;
        }
        if !values.is_empty() {
            let mut it = [0u8; 256];
            (d.dbus_message_iter_init_append)(m, it.as_mut_ptr());
            for v in values {
                append(it.as_mut_ptr(), v);
            }
        }
        (d.dbus_connection_send)(self.raw, m, std::ptr::null_mut());
        (d.dbus_message_unref)(m);
    }

    /// Blocking method call; returns the reply arguments.
    pub fn call(&self, dest: &str, path: &str, iface: &str, member: &str, args: &[V], timeout_ms: i32) -> Result<Vec<R>, String> {
        let d = api().unwrap();
        let (de, p, i, me) = (cstr(dest), cstr(path), cstr(iface), cstr(member));
        let mut e = [0u8; 64];
        unsafe {
            let m = (d.dbus_message_new_method_call)(de.as_ptr(), p.as_ptr(), i.as_ptr(), me.as_ptr());
            if m.is_null() {
                return Err("out of memory".into());
            }
            if !args.is_empty() {
                let mut it = [0u8; 256];
                (d.dbus_message_iter_init_append)(m, it.as_mut_ptr());
                for a in args {
                    append(it.as_mut_ptr(), a);
                }
            }
            (d.dbus_error_init)(e.as_mut_ptr());
            let r = (d.dbus_connection_send_with_reply_and_block)(self.raw, m, timeout_ms, e.as_mut_ptr());
            (d.dbus_message_unref)(m);
            if r.is_null() {
                let t = err_text(&e);
                (d.dbus_error_free)(e.as_mut_ptr());
                return Err(t);
            }
            let msg = Msg(r);
            Ok(msg.args())
        }
    }

    /// Process incoming messages for up to `ms`; false once the connection is gone.
    pub fn pump(&self, ms: i32) -> bool {
        unsafe { (api().unwrap().dbus_connection_read_write_dispatch)(self.raw, ms) != 0 }
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        if let Some(d) = api() {
            unsafe {
                (d.dbus_connection_flush)(self.raw);
                (d.dbus_connection_close)(self.raw);
                (d.dbus_connection_unref)(self.raw);
            }
        }
    }
}
