//! D-Bus client and service over the system's libdbus-1 (dlopen): typed values, blocking method
//! calls, signal subscriptions, owning a well-known name and exporting objects. One dispatch
//! thread per bus reads the socket; calls from other threads block on their own reply.
//!
//! Used by CoreBluetooth (BlueZ), MediaPlayer (MPRIS) and the AT-SPI accessibility bus address
//! lookup. Callbacks run on the dispatch thread: they must not call [`Bus::call`] (hand the work
//! to another thread instead).

use super::dl::{cs, cstr};
use std::ffi::{c_char, c_int, c_uint, c_void};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

dyn_lib! { Dbus, ["libdbus-1.so.3", "libdbus-1.so"], {
    fn dbus_threads_init_default() -> c_uint;
    fn dbus_error_init(*mut c_void);
    fn dbus_error_free(*mut c_void);
    fn dbus_error_is_set(*const c_void) -> c_uint;
    fn dbus_bus_get_private(c_int, *mut c_void) -> *mut c_void;
    fn dbus_connection_open_private(*const c_char, *mut c_void) -> *mut c_void;
    fn dbus_bus_register(*mut c_void, *mut c_void) -> c_uint;
    fn dbus_connection_set_exit_on_disconnect(*mut c_void, c_uint);
    fn dbus_connection_get_is_connected(*mut c_void) -> c_uint;
    fn dbus_connection_send(*mut c_void, *mut c_void, *mut u32) -> c_uint;
    fn dbus_connection_flush(*mut c_void);
    fn dbus_connection_send_with_reply_and_block(*mut c_void, *mut c_void, c_int, *mut c_void) -> *mut c_void;
    fn dbus_connection_read_write(*mut c_void, c_int) -> c_uint;
    fn dbus_connection_pop_message(*mut c_void) -> *mut c_void;
    fn dbus_connection_read_write_dispatch(*mut c_void, c_int) -> c_uint;
    fn dbus_connection_add_filter(*mut c_void, unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> c_int, *mut c_void, *mut c_void) -> c_uint;
    fn dbus_bus_add_match(*mut c_void, *const c_char, *mut c_void);
    fn dbus_bus_remove_match(*mut c_void, *const c_char, *mut c_void);
    fn dbus_bus_request_name(*mut c_void, *const c_char, c_uint, *mut c_void) -> c_int;
    fn dbus_bus_get_unique_name(*mut c_void) -> *const c_char;
    fn dbus_message_new_method_call(*const c_char, *const c_char, *const c_char, *const c_char) -> *mut c_void;
    fn dbus_message_new_method_return(*mut c_void) -> *mut c_void;
    fn dbus_message_new_error(*mut c_void, *const c_char, *const c_char) -> *mut c_void;
    fn dbus_message_new_signal(*const c_char, *const c_char, *const c_char) -> *mut c_void;
    fn dbus_message_unref(*mut c_void);
    fn dbus_message_get_type(*mut c_void) -> c_int;
    fn dbus_message_get_path(*mut c_void) -> *const c_char;
    fn dbus_message_get_interface(*mut c_void) -> *const c_char;
    fn dbus_message_get_member(*mut c_void) -> *const c_char;
    fn dbus_message_get_sender(*mut c_void) -> *const c_char;
    fn dbus_message_get_error_name(*mut c_void) -> *const c_char;
    fn dbus_message_iter_init(*mut c_void, *mut c_void) -> c_uint;
    fn dbus_message_iter_init_append(*mut c_void, *mut c_void);
    fn dbus_message_iter_next(*mut c_void) -> c_uint;
    fn dbus_message_iter_get_arg_type(*mut c_void) -> c_int;
    fn dbus_message_iter_get_basic(*mut c_void, *mut c_void);
    fn dbus_message_iter_recurse(*mut c_void, *mut c_void);
    fn dbus_message_iter_append_basic(*mut c_void, c_int, *const c_void) -> c_uint;
    fn dbus_message_iter_open_container(*mut c_void, c_int, *const c_char, *mut c_void) -> c_uint;
    fn dbus_message_iter_close_container(*mut c_void, *mut c_void) -> c_uint;
} }

const BUS_SESSION: c_int = 0;
const BUS_SYSTEM: c_int = 1;
const MSG_METHOD_CALL: c_int = 1;
const MSG_ERROR: c_int = 3;
const MSG_SIGNAL: c_int = 4;
const NOT_YET_HANDLED: c_int = 1;
const HANDLED: c_int = 0;
/// Room for a `DBusMessageIter` (about 72 bytes in libdbus).
type Iter = [u64; 16];
type ErrBuf = [u64; 4];

/// A D-Bus value.
#[derive(Clone, Debug, PartialEq)]
pub enum V {
    U8(u8),
    Bool(bool),
    I16(i16),
    U16(u16),
    I32(i32),
    U32(u32),
    I64(i64),
    U64(u64),
    F64(f64),
    Str(String),
    Path(String),
    Sig(String),
    Fd(i32),
    /// Element signature, elements.
    Array(String, Vec<V>),
    Struct(Vec<V>),
    /// One `{kv}` entry (only inside an array).
    Entry(Box<V>, Box<V>),
    Variant(Box<V>),
}

impl V {
    pub fn s(x: &str) -> V {
        V::Str(x.to_string())
    }
    pub fn path(x: &str) -> V {
        V::Path(x.to_string())
    }
    pub fn var(v: V) -> V {
        V::Variant(Box::new(v))
    }
    pub fn bytes(b: &[u8]) -> V {
        V::Array("y".into(), b.iter().map(|x| V::U8(*x)).collect())
    }
    pub fn strs(list: &[String]) -> V {
        V::Array("s".into(), list.iter().map(|x| V::Str(x.clone())).collect())
    }
    /// `a{sv}`
    pub fn dict_sv(items: Vec<(&str, V)>) -> V {
        V::Array(
            "{sv}".into(),
            items.into_iter().map(|(k, v)| V::Entry(Box::new(V::s(k)), Box::new(V::var(v)))).collect(),
        )
    }
    pub fn sig(&self) -> String {
        match self {
            V::U8(_) => "y".into(),
            V::Bool(_) => "b".into(),
            V::I16(_) => "n".into(),
            V::U16(_) => "q".into(),
            V::I32(_) => "i".into(),
            V::U32(_) => "u".into(),
            V::I64(_) => "x".into(),
            V::U64(_) => "t".into(),
            V::F64(_) => "d".into(),
            V::Str(_) => "s".into(),
            V::Path(_) => "o".into(),
            V::Sig(_) => "g".into(),
            V::Fd(_) => "h".into(),
            V::Array(e, _) => format!("a{e}"),
            V::Struct(f) => format!("({})", f.iter().map(|x| x.sig()).collect::<String>()),
            V::Entry(k, v) => format!("{{{}{}}}", k.sig(), v.sig()),
            V::Variant(_) => "v".into(),
        }
    }
    /// The value inside any number of variant wrappers.
    pub fn inner(&self) -> &V {
        match self {
            V::Variant(v) => v.inner(),
            o => o,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        match self.inner() {
            V::Str(s) | V::Path(s) | V::Sig(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_bool(&self) -> Option<bool> {
        match self.inner() {
            V::Bool(b) => Some(*b),
            _ => None,
        }
    }
    pub fn as_i64(&self) -> Option<i64> {
        Some(match self.inner() {
            V::U8(x) => *x as i64,
            V::I16(x) => *x as i64,
            V::U16(x) => *x as i64,
            V::I32(x) => *x as i64,
            V::U32(x) => *x as i64,
            V::I64(x) => *x,
            V::U64(x) => *x as i64,
            V::Bool(b) => *b as i64,
            _ => return None,
        })
    }
    pub fn as_f64(&self) -> Option<f64> {
        match self.inner() {
            V::F64(x) => Some(*x),
            o => o.as_i64().map(|x| x as f64),
        }
    }
    pub fn as_array(&self) -> Option<&[V]> {
        match self.inner() {
            V::Array(_, v) | V::Struct(v) => Some(v),
            _ => None,
        }
    }
    pub fn as_bytes(&self) -> Option<Vec<u8>> {
        match self.inner() {
            V::Array(e, v) if e == "y" => Some(v.iter().filter_map(|x| if let V::U8(b) = x { Some(*b) } else { None }).collect()),
            _ => None,
        }
    }
    pub fn as_strings(&self) -> Vec<String> {
        self.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default()
    }
    /// Lookup in an `a{sv}` / `a{ss}` / `a{s?}`.
    pub fn get(&self, key: &str) -> Option<&V> {
        match self.inner() {
            V::Array(_, v) => v.iter().find_map(|e| match e {
                V::Entry(k, val) if k.as_str() == Some(key) => Some(val.inner()),
                _ => None,
            }),
            _ => None,
        }
    }
    /// All `(key, value)` pairs of a dictionary with string keys.
    pub fn entries(&self) -> Vec<(String, &V)> {
        match self.inner() {
            V::Array(_, v) => v
                .iter()
                .filter_map(|e| match e {
                    V::Entry(k, val) => Some((k.as_str()?.to_string(), val.inner())),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        }
    }
}

unsafe fn read_value(d: &Dbus, it: *mut c_void) -> Option<V> {
    let t = unsafe { (d.dbus_message_iter_get_arg_type)(it) };
    let mut buf = [0u64; 2];
    let b = buf.as_mut_ptr() as *mut c_void;
    Some(match t as u8 as char {
        'y' => {
            unsafe { (d.dbus_message_iter_get_basic)(it, b) };
            V::U8(buf[0] as u8)
        }
        'b' => {
            unsafe { (d.dbus_message_iter_get_basic)(it, b) };
            V::Bool(buf[0] as u32 != 0)
        }
        'n' => {
            unsafe { (d.dbus_message_iter_get_basic)(it, b) };
            V::I16(buf[0] as u16 as i16)
        }
        'q' => {
            unsafe { (d.dbus_message_iter_get_basic)(it, b) };
            V::U16(buf[0] as u16)
        }
        'i' => {
            unsafe { (d.dbus_message_iter_get_basic)(it, b) };
            V::I32(buf[0] as u32 as i32)
        }
        'u' => {
            unsafe { (d.dbus_message_iter_get_basic)(it, b) };
            V::U32(buf[0] as u32)
        }
        'x' => {
            unsafe { (d.dbus_message_iter_get_basic)(it, b) };
            V::I64(buf[0] as i64)
        }
        't' => {
            unsafe { (d.dbus_message_iter_get_basic)(it, b) };
            V::U64(buf[0])
        }
        'd' => {
            unsafe { (d.dbus_message_iter_get_basic)(it, b) };
            V::F64(f64::from_bits(buf[0]))
        }
        'h' => {
            unsafe { (d.dbus_message_iter_get_basic)(it, b) };
            V::Fd(buf[0] as u32 as i32)
        }
        's' | 'o' | 'g' => {
            unsafe { (d.dbus_message_iter_get_basic)(it, b) };
            let s = unsafe { cstr(buf[0] as *const c_char) }.unwrap_or_default();
            match t as u8 as char {
                's' => V::Str(s),
                'o' => V::Path(s),
                _ => V::Sig(s),
            }
        }
        'v' => {
            let mut sub: Iter = [0; 16];
            unsafe { (d.dbus_message_iter_recurse)(it, sub.as_mut_ptr() as *mut c_void) };
            V::Variant(Box::new(unsafe { read_value(d, sub.as_mut_ptr() as *mut c_void) }?))
        }
        'a' => {
            let mut sub: Iter = [0; 16];
            unsafe { (d.dbus_message_iter_recurse)(it, sub.as_mut_ptr() as *mut c_void) };
            let sp = sub.as_mut_ptr() as *mut c_void;
            let mut items = Vec::new();
            let mut esig = String::new();
            while unsafe { (d.dbus_message_iter_get_arg_type)(sp) } != 0 {
                let v = unsafe { read_value(d, sp) }?;
                esig = v.sig();
                items.push(v);
                if unsafe { (d.dbus_message_iter_next)(sp) } == 0 {
                    break;
                }
            }
            V::Array(esig, items)
        }
        'r' | '(' => {
            let mut sub: Iter = [0; 16];
            unsafe { (d.dbus_message_iter_recurse)(it, sub.as_mut_ptr() as *mut c_void) };
            let sp = sub.as_mut_ptr() as *mut c_void;
            let mut items = Vec::new();
            while unsafe { (d.dbus_message_iter_get_arg_type)(sp) } != 0 {
                items.push(unsafe { read_value(d, sp) }?);
                if unsafe { (d.dbus_message_iter_next)(sp) } == 0 {
                    break;
                }
            }
            V::Struct(items)
        }
        'e' | '{' => {
            let mut sub: Iter = [0; 16];
            unsafe { (d.dbus_message_iter_recurse)(it, sub.as_mut_ptr() as *mut c_void) };
            let sp = sub.as_mut_ptr() as *mut c_void;
            let k = unsafe { read_value(d, sp) }?;
            unsafe { (d.dbus_message_iter_next)(sp) };
            let v = unsafe { read_value(d, sp) }?;
            V::Entry(Box::new(k), Box::new(v))
        }
        _ => return None,
    })
}

unsafe fn read_message(d: &Dbus, msg: *mut c_void) -> Vec<V> {
    let mut it: Iter = [0; 16];
    let ip = it.as_mut_ptr() as *mut c_void;
    let mut out = Vec::new();
    if unsafe { (d.dbus_message_iter_init)(msg, ip) } == 0 {
        return out;
    }
    while unsafe { (d.dbus_message_iter_get_arg_type)(ip) } != 0 {
        match unsafe { read_value(d, ip) } {
            Some(v) => out.push(v),
            None => break,
        }
        if unsafe { (d.dbus_message_iter_next)(ip) } == 0 {
            break;
        }
    }
    out
}

unsafe fn append_value(d: &Dbus, it: *mut c_void, v: &V) -> bool {
    let basic = |ty: char, p: *const c_void| unsafe { (d.dbus_message_iter_append_basic)(it, ty as c_int, p) != 0 };
    match v {
        V::U8(x) => basic('y', x as *const u8 as *const c_void),
        V::Bool(x) => {
            let b: u32 = *x as u32;
            basic('b', &b as *const u32 as *const c_void)
        }
        V::I16(x) => basic('n', x as *const i16 as *const c_void),
        V::U16(x) => basic('q', x as *const u16 as *const c_void),
        V::I32(x) => basic('i', x as *const i32 as *const c_void),
        V::U32(x) => basic('u', x as *const u32 as *const c_void),
        V::I64(x) => basic('x', x as *const i64 as *const c_void),
        V::U64(x) => basic('t', x as *const u64 as *const c_void),
        V::F64(x) => basic('d', x as *const f64 as *const c_void),
        V::Fd(x) => basic('h', x as *const i32 as *const c_void),
        V::Str(s) | V::Path(s) | V::Sig(s) => {
            let c = cs(s);
            let p = c.as_ptr();
            let ty = match v {
                V::Str(_) => 's',
                V::Path(_) => 'o',
                _ => 'g',
            };
            basic(ty, &p as *const *const c_char as *const c_void)
        }
        V::Variant(inner) => {
            let sig = cs(&inner.sig());
            let mut sub: Iter = [0; 16];
            let sp = sub.as_mut_ptr() as *mut c_void;
            if unsafe { (d.dbus_message_iter_open_container)(it, 'v' as c_int, sig.as_ptr(), sp) } == 0 {
                return false;
            }
            let ok = unsafe { append_value(d, sp, inner) };
            unsafe { (d.dbus_message_iter_close_container)(it, sp) };
            ok
        }
        V::Array(esig, items) => {
            let sig = cs(esig);
            let mut sub: Iter = [0; 16];
            let sp = sub.as_mut_ptr() as *mut c_void;
            if unsafe { (d.dbus_message_iter_open_container)(it, 'a' as c_int, sig.as_ptr(), sp) } == 0 {
                return false;
            }
            let mut ok = true;
            for i in items {
                ok &= unsafe { append_value(d, sp, i) };
            }
            unsafe { (d.dbus_message_iter_close_container)(it, sp) };
            ok
        }
        V::Struct(items) => {
            let mut sub: Iter = [0; 16];
            let sp = sub.as_mut_ptr() as *mut c_void;
            if unsafe { (d.dbus_message_iter_open_container)(it, 'r' as c_int, std::ptr::null(), sp) } == 0 {
                return false;
            }
            let mut ok = true;
            for i in items {
                ok &= unsafe { append_value(d, sp, i) };
            }
            unsafe { (d.dbus_message_iter_close_container)(it, sp) };
            ok
        }
        V::Entry(k, val) => {
            let mut sub: Iter = [0; 16];
            let sp = sub.as_mut_ptr() as *mut c_void;
            if unsafe { (d.dbus_message_iter_open_container)(it, 'e' as c_int, std::ptr::null(), sp) } == 0 {
                return false;
            }
            let ok = unsafe { append_value(d, sp, k) && append_value(d, sp, val) };
            unsafe { (d.dbus_message_iter_close_container)(it, sp) };
            ok
        }
    }
}

unsafe fn fill_message(d: &Dbus, msg: *mut c_void, args: &[V]) -> bool {
    let mut it: Iter = [0; 16];
    let ip = it.as_mut_ptr() as *mut c_void;
    unsafe { (d.dbus_message_iter_init_append)(msg, ip) };
    args.iter().all(|a| unsafe { append_value(d, ip, a) })
}

unsafe fn error_text(d: &Dbus, e: &mut ErrBuf) -> String {
    let name = unsafe { cstr(e[0] as *const c_char) }.unwrap_or_default();
    let msg = unsafe { cstr(e[1] as *const c_char) }.unwrap_or_default();
    unsafe { (d.dbus_error_free)(e.as_mut_ptr() as *mut c_void) };
    if msg.is_empty() {
        name
    } else {
        format!("{name}: {msg}")
    }
}

/// A signal delivered to a subscription.
#[derive(Clone, Debug)]
pub struct Signal {
    pub sender: String,
    pub path: String,
    pub iface: String,
    pub member: String,
    pub args: Vec<V>,
}

/// A method call received on an exported object.
#[derive(Clone, Debug)]
pub struct MethodCall {
    pub sender: String,
    pub path: String,
    pub iface: String,
    pub member: String,
    pub args: Vec<V>,
}

/// What an exported object answers with.
pub enum Answer {
    Return(Vec<V>),
    Error(String, String),
    /// Not this object's method: let other handlers (and libdbus) answer.
    Pass,
}

/// Which signals a subscription wants. `None` fields match anything.
#[derive(Clone, Default, Debug)]
pub struct Rule {
    pub sender: Option<String>,
    pub path: Option<String>,
    pub path_namespace: Option<String>,
    pub iface: Option<String>,
    pub member: Option<String>,
    pub arg0: Option<String>,
}

impl Rule {
    pub fn text(&self) -> String {
        let mut p = vec!["type='signal'".to_string()];
        if let Some(x) = &self.sender {
            p.push(format!("sender='{x}'"));
        }
        if let Some(x) = &self.path {
            p.push(format!("path='{x}'"));
        }
        if let Some(x) = &self.path_namespace {
            p.push(format!("path_namespace='{x}'"));
        }
        if let Some(x) = &self.iface {
            p.push(format!("interface='{x}'"));
        }
        if let Some(x) = &self.member {
            p.push(format!("member='{x}'"));
        }
        if let Some(x) = &self.arg0 {
            p.push(format!("arg0='{x}'"));
        }
        p.join(",")
    }
    fn matches(&self, s: &Signal) -> bool {
        if let Some(x) = &self.path {
            if &s.path != x {
                return false;
            }
        }
        if let Some(x) = &self.path_namespace {
            if !(s.path == *x || s.path.starts_with(&format!("{}/", x.trim_end_matches('/')))) {
                return false;
            }
        }
        if let Some(x) = &self.iface {
            if &s.iface != x {
                return false;
            }
        }
        if let Some(x) = &self.member {
            if &s.member != x {
                return false;
            }
        }
        if let Some(x) = &self.arg0 {
            if s.args.first().and_then(|a| a.as_str()) != Some(x.as_str()) {
                return false;
            }
        }
        true
    }
}

type SignalFn = Box<dyn Fn(&Signal) + Send + Sync>;
type MethodFn = Box<dyn Fn(&MethodCall) -> Answer + Send + Sync>;

struct Sub {
    id: u64,
    rule: Rule,
    cb: SignalFn,
}
struct Obj {
    id: u64,
    /// Exact object path, or a prefix ending in `/` for a whole subtree.
    path: String,
    cb: MethodFn,
}

enum BusTarget {
    Kind(c_int),
    Address(String),
}

/// One bus connection (session or system), with a dedicated private connection for
/// blocking RPCs (`conn`) and a separate on-demand connection for incoming signals (`sig_conn`)
/// so the signal dispatch thread can never race or steal replies from `call_timeout`.
pub struct Bus {
    d: &'static Dbus,
    target: BusTarget,
    conn: *mut c_void,
    sig_conn: Mutex<Option<*mut c_void>>,
    io: Mutex<()>,
    subs: Mutex<Vec<Sub>>,
    objs: Mutex<Vec<Obj>>,
    next: AtomicU64,
    thread: Mutex<bool>,
}
unsafe impl Send for Bus {}
unsafe impl Sync for Bus {}

impl Bus {
    fn open_raw(d: &'static Dbus, target: &BusTarget) -> Option<*mut c_void> {
        let mut e: ErrBuf = [0; 4];
        unsafe { (d.dbus_error_init)(e.as_mut_ptr() as *mut c_void) };
        let conn = match target {
            BusTarget::Kind(kind) => unsafe { (d.dbus_bus_get_private)(*kind, e.as_mut_ptr() as *mut c_void) },
            BusTarget::Address(addr) => {
                let a = cs(addr);
                let c = unsafe { (d.dbus_connection_open_private)(a.as_ptr(), e.as_mut_ptr() as *mut c_void) };
                if !c.is_null() && unsafe { (d.dbus_bus_register)(c, e.as_mut_ptr() as *mut c_void) } == 0 {
                    unsafe { (d.dbus_error_free)(e.as_mut_ptr() as *mut c_void) };
                    return None;
                }
                c
            }
        };
        if conn.is_null() {
            unsafe { (d.dbus_error_free)(e.as_mut_ptr() as *mut c_void) };
            return None;
        }
        unsafe {
            (d.dbus_error_free)(e.as_mut_ptr() as *mut c_void);
            (d.dbus_connection_set_exit_on_disconnect)(conn, 0);
        }
        Some(conn)
    }

    fn connect(kind: c_int) -> Option<Bus> {
        let d = Dbus::get()?;
        static INIT: OnceLock<()> = OnceLock::new();
        INIT.get_or_init(|| unsafe {
            (d.dbus_threads_init_default)();
        });
        let target = BusTarget::Kind(kind);
        let conn = Self::open_raw(d, &target)?;
        Some(Bus {
            d,
            target,
            conn,
            sig_conn: Mutex::new(None),
            io: Mutex::new(()),
            subs: Mutex::new(Vec::new()),
            objs: Mutex::new(Vec::new()),
            next: AtomicU64::new(1),
            thread: Mutex::new(false),
        })
    }

    /// Connect to an explicit bus address (the AT-SPI bus).
    pub fn connect_address(addr: &str) -> Option<Bus> {
        let d = Dbus::get()?;
        unsafe { (d.dbus_threads_init_default)() };
        let target = BusTarget::Address(addr.to_string());
        let conn = Self::open_raw(d, &target)?;
        Some(Bus {
            d,
            target,
            conn,
            sig_conn: Mutex::new(None),
            io: Mutex::new(()),
            subs: Mutex::new(Vec::new()),
            objs: Mutex::new(Vec::new()),
            next: AtomicU64::new(1),
            thread: Mutex::new(false),
        })
    }

    fn signal_conn(&self) -> *mut c_void {
        let mut g = self.sig_conn.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(c) = *g {
            return c;
        }
        let c = Self::open_raw(self.d, &self.target).unwrap_or(self.conn);
        *g = Some(c);
        c
    }

    pub fn session() -> Option<&'static Bus> {
        static B: OnceLock<Option<Bus>> = OnceLock::new();
        B.get_or_init(|| Bus::connect(BUS_SESSION)).as_ref()
    }
    pub fn system() -> Option<&'static Bus> {
        static B: OnceLock<Option<Bus>> = OnceLock::new();
        B.get_or_init(|| Bus::connect(BUS_SYSTEM)).as_ref()
    }

    pub fn unique_name(&self) -> String {
        unsafe { cstr((self.d.dbus_bus_get_unique_name)(self.conn)) }.unwrap_or_default()
    }

    /// Blocking method call. `Err` carries the D-Bus error name and text.
    pub fn call(&self, dest: &str, path: &str, iface: &str, member: &str, args: &[V]) -> Result<Vec<V>, String> {
        self.call_timeout(dest, path, iface, member, args, 25_000)
    }

    pub fn call_timeout(&self, dest: &str, path: &str, iface: &str, member: &str, args: &[V], ms: i32) -> Result<Vec<V>, String> {
        let d = self.d;
        let (dc, pc, ic, mc) = (cs(dest), cs(path), cs(iface), cs(member));
        let msg = unsafe { (d.dbus_message_new_method_call)(dc.as_ptr(), pc.as_ptr(), ic.as_ptr(), mc.as_ptr()) };
        if msg.is_null() {
            return Err("out of memory".into());
        }
        if !unsafe { fill_message(d, msg, args) } {
            unsafe { (d.dbus_message_unref)(msg) };
            return Err("could not encode arguments".into());
        }
        let _io = self.io.lock().unwrap_or_else(|e| e.into_inner());
        let mut e: ErrBuf = [0; 4];
        unsafe { (d.dbus_error_init)(e.as_mut_ptr() as *mut c_void) };
        let reply = unsafe { (d.dbus_connection_send_with_reply_and_block)(self.conn, msg, ms, e.as_mut_ptr() as *mut c_void) };
        unsafe { (d.dbus_message_unref)(msg) };
        if reply.is_null() {
            return Err(unsafe { error_text(d, &mut e) });
        }
        unsafe { (d.dbus_error_free)(e.as_mut_ptr() as *mut c_void) };
        let is_err = unsafe { (d.dbus_message_get_type)(reply) } == MSG_ERROR;
        let vals = unsafe { read_message(d, reply) };
        let out = if is_err {
            let n = unsafe { cstr((d.dbus_message_get_error_name)(reply)) }.unwrap_or_default();
            Err(format!("{n}: {}", vals.first().and_then(|v| v.as_str()).unwrap_or("")))
        } else {
            Ok(vals)
        };
        unsafe { (d.dbus_message_unref)(reply) };
        out
    }

    /// `org.freedesktop.DBus.Properties.Get`
    pub fn get_property(&self, dest: &str, path: &str, iface: &str, prop: &str) -> Result<V, String> {
        let r = self.call(dest, path, "org.freedesktop.DBus.Properties", "Get", &[V::s(iface), V::s(prop)])?;
        r.into_iter().next().map(|v| v.inner().clone()).ok_or_else(|| "empty reply".into())
    }

    pub fn set_property(&self, dest: &str, path: &str, iface: &str, prop: &str, v: V) -> Result<(), String> {
        self.call(dest, path, "org.freedesktop.DBus.Properties", "Set", &[V::s(iface), V::s(prop), V::var(v)]).map(|_| ())
    }

    pub fn get_all(&self, dest: &str, path: &str, iface: &str) -> Result<V, String> {
        let r = self.call(dest, path, "org.freedesktop.DBus.Properties", "GetAll", &[V::s(iface)])?;
        r.into_iter().next().ok_or_else(|| "empty reply".into())
    }

    /// `org.freedesktop.DBus.ObjectManager.GetManagedObjects`: `a{oa{sa{sv}}}`.
    pub fn managed_objects(&self, dest: &str, path: &str) -> Result<Vec<(String, V)>, String> {
        self.managed_objects_timeout(dest, path, 25_000)
    }

    pub fn managed_objects_timeout(&self, dest: &str, path: &str, ms: i32) -> Result<Vec<(String, V)>, String> {
        let r = self.call_timeout(dest, path, "org.freedesktop.DBus.ObjectManager", "GetManagedObjects", &[], ms)?;
        let Some(V::Array(_, items)) = r.into_iter().next() else { return Ok(Vec::new()) };
        Ok(items
            .into_iter()
            .filter_map(|e| match e {
                V::Entry(k, v) => Some((k.as_str()?.to_string(), *v)),
                _ => None,
            })
            .collect())
    }

    fn start_thread(&'static self) {
        let mut g = self.thread.lock().unwrap_or_else(|e| e.into_inner());
        if *g {
            return;
        }
        *g = true;
        let sc = self.signal_conn() as usize;
        let this: &'static Bus = self;
        std::thread::Builder::new()
            .name("obuntu-dbus".into())
            .spawn(move || {
                let sconn = sc as *mut c_void;
                loop {
                    let ok = unsafe { (this.d.dbus_connection_read_write)(sconn, 50) != 0 };
                    if !ok {
                        break;
                    }
                    loop {
                        let m = unsafe { (this.d.dbus_connection_pop_message)(sconn) };
                        if m.is_null() {
                            break;
                        }
                        this.on_message(m);
                        unsafe { (this.d.dbus_message_unref)(m) };
                    }
                }
            })
            .ok();
    }

    fn on_message(&self, msg: *mut c_void) -> c_int {
        let d = self.d;
        let ty = unsafe { (d.dbus_message_get_type)(msg) };
        let s = |p: *const c_char| unsafe { cstr(p) }.unwrap_or_default();
        if ty == MSG_SIGNAL {
            let sig = Signal {
                sender: s(unsafe { (d.dbus_message_get_sender)(msg) }),
                path: s(unsafe { (d.dbus_message_get_path)(msg) }),
                iface: s(unsafe { (d.dbus_message_get_interface)(msg) }),
                member: s(unsafe { (d.dbus_message_get_member)(msg) }),
                args: unsafe { read_message(d, msg) },
            };
            let subs = self.subs.lock().unwrap_or_else(|e| e.into_inner());
            for sub in subs.iter() {
                if sub.rule.matches(&sig) {
                    (sub.cb)(&sig);
                }
            }
            return NOT_YET_HANDLED;
        }
        if ty == MSG_METHOD_CALL {
            let call = MethodCall {
                sender: s(unsafe { (d.dbus_message_get_sender)(msg) }),
                path: s(unsafe { (d.dbus_message_get_path)(msg) }),
                iface: s(unsafe { (d.dbus_message_get_interface)(msg) }),
                member: s(unsafe { (d.dbus_message_get_member)(msg) }),
                args: unsafe { read_message(d, msg) },
            };
            let objs = self.objs.lock().unwrap_or_else(|e| e.into_inner());
            for o in objs.iter() {
                let hit = if o.path.ends_with('/') && o.path.len() > 1 { call.path.starts_with(&o.path) || call.path == o.path.trim_end_matches('/') } else { call.path == o.path };
                if !hit {
                    continue;
                }
                match (o.cb)(&call) {
                    Answer::Pass => continue,
                    Answer::Return(vals) => {
                        let r = unsafe { (d.dbus_message_new_method_return)(msg) };
                        if !r.is_null() {
                            unsafe {
                                fill_message(d, r, &vals);
                                (d.dbus_connection_send)(self.conn, r, std::ptr::null_mut());
                                (d.dbus_message_unref)(r);
                            }
                        }
                        return HANDLED;
                    }
                    Answer::Error(name, text) => {
                        let (n, t) = (cs(&name), cs(&text));
                        let r = unsafe { (d.dbus_message_new_error)(msg, n.as_ptr(), t.as_ptr()) };
                        if !r.is_null() {
                            unsafe {
                                (d.dbus_connection_send)(self.conn, r, std::ptr::null_mut());
                                (d.dbus_message_unref)(r);
                            }
                        }
                        return HANDLED;
                    }
                }
            }
        }
        NOT_YET_HANDLED
    }

    /// Subscribe to signals. Returns an id for [`Bus::unsubscribe`].
    pub fn subscribe(&'static self, rule: Rule, cb: impl Fn(&Signal) + Send + Sync + 'static) -> u64 {
        let sconn = self.signal_conn();
        self.start_thread();
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let text = cs(&rule.text());
        unsafe {
            // Passing NULL error makes `dbus_bus_add_match` non-blocking (fire-and-forget).
            (self.d.dbus_bus_add_match)(sconn, text.as_ptr(), std::ptr::null_mut());
            (self.d.dbus_connection_flush)(sconn);
        }
        self.subs.lock().unwrap_or_else(|e| e.into_inner()).push(Sub { id, rule, cb: Box::new(cb) });
        id
    }

    pub fn unsubscribe(&self, id: u64) {
        let mut g = self.subs.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = g.iter().position(|s| s.id == id) {
            let sub = g.remove(i);
            let sconn = self.signal_conn();
            let text = cs(&sub.rule.text());
            unsafe {
                (self.d.dbus_bus_remove_match)(sconn, text.as_ptr(), std::ptr::null_mut());
                (self.d.dbus_connection_flush)(sconn);
            }
        }
    }

    /// Export an object (or, when `path` ends in `/`, a subtree). Calls arrive on the dispatch thread.
    pub fn export(&'static self, path: &str, cb: impl Fn(&MethodCall) -> Answer + Send + Sync + 'static) -> u64 {
        self.start_thread();
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        self.objs.lock().unwrap_or_else(|e| e.into_inner()).push(Obj { id, path: path.to_string(), cb: Box::new(cb) });
        id
    }

    pub fn unexport(&self, id: u64) {
        self.objs.lock().unwrap_or_else(|e| e.into_inner()).retain(|o| o.id != id);
    }

    /// Own a well-known name (not queued: fails when taken).
    pub fn request_name(&self, name: &str) -> Result<(), String> {
        let n = cs(name);
        let mut e: ErrBuf = [0; 4];
        unsafe { (self.d.dbus_error_init)(e.as_mut_ptr() as *mut c_void) };
        // DBUS_NAME_FLAG_DO_NOT_QUEUE = 4
        let r = unsafe { (self.d.dbus_bus_request_name)(self.conn, n.as_ptr(), 4, e.as_mut_ptr() as *mut c_void) };
        if r < 0 {
            return Err(unsafe { error_text(self.d, &mut e) });
        }
        unsafe { (self.d.dbus_error_free)(e.as_mut_ptr() as *mut c_void) };
        // 1 = primary owner, 4 = already owner
        if r == 1 || r == 4 {
            Ok(())
        } else {
            Err(format!("could not own {name} (reply {r})"))
        }
    }

    pub fn emit(&self, path: &str, iface: &str, member: &str, args: &[V]) -> bool {
        let (p, i, m) = (cs(path), cs(iface), cs(member));
        let msg = unsafe { (self.d.dbus_message_new_signal)(p.as_ptr(), i.as_ptr(), m.as_ptr()) };
        if msg.is_null() {
            return false;
        }
        let ok = unsafe { fill_message(self.d, msg, args) && (self.d.dbus_connection_send)(self.conn, msg, std::ptr::null_mut()) != 0 };
        unsafe {
            (self.d.dbus_connection_flush)(self.conn);
            (self.d.dbus_message_unref)(msg);
        }
        ok
    }

    pub fn is_connected(&self) -> bool {
        unsafe { (self.d.dbus_connection_get_is_connected)(self.conn) != 0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variant_values_round_trip_through_a_real_bus_call() {
        // Read-only: ask the bus daemon for its own name list and features.
        let Some(bus) = Bus::session().or_else(Bus::system) else {
            eprintln!("no D-Bus bus; skipped");
            return;
        };
        let names = bus.call("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "ListNames", &[]).expect("ListNames");
        let list = names[0].as_strings();
        assert!(list.iter().any(|n| n == "org.freedesktop.DBus"));
        let feats = bus.get_property("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "Features").expect("Features");
        assert!(feats.as_array().is_some());
        let bad = bus.call("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "NoSuchMember", &[]);
        assert!(bad.unwrap_err().contains("UnknownMethod"));
    }

    #[test]
    fn signature_of_nested_values() {
        let v = V::Struct(vec![V::U32(1), V::dict_sv(vec![("a", V::Bool(true))])]);
        assert_eq!(v.sig(), "(ua{sv})");
        assert_eq!(V::bytes(&[1, 2]).sig(), "ay");
        let d = V::dict_sv(vec![("x", V::s("y"))]);
        assert_eq!(d.get("x").and_then(|v| v.as_str()), Some("y"));
    }
}
