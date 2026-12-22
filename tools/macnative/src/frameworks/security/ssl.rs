//! Apple SecureTransport (`SSL*`) over OpenSSL `libssl.so.3` custom `BIO_METHOD`,
//! plus `SecTransform*` (digest / verify / read / group) and `SecTrustCopyKey`.

#![allow(non_snake_case, dead_code)]

use super::{OK, PARAM};
use crate::frameworks::corefoundation::cf::{self, bridge, CFTypeRef};
use std::ffi::{c_char, c_int, c_void};
use std::sync::Mutex;

const ERR_SSL_WOULD_BLOCK: i32 = -9803;
const ERR_SSL_CLOSED_GRACEFUL: i32 = -9805;
const ERR_SSL_PROTOCOL: i32 = -9800;

#[link(name = "ssl")]
extern "C" {
    fn TLS_client_method() -> *const c_void;
    fn TLS_server_method() -> *const c_void;
    fn SSL_CTX_new(meth: *const c_void) -> *mut c_void;
    fn SSL_CTX_free(ctx: *mut c_void);
    fn SSL_CTX_set_default_verify_paths(ctx: *mut c_void) -> c_int;
    fn SSL_new(ctx: *mut c_void) -> *mut c_void;
    fn SSL_free(ssl: *mut c_void);
    fn SSL_set_bio(ssl: *mut c_void, rbio: *mut c_void, wbio: *mut c_void);
    fn SSL_ctrl(ssl: *mut c_void, cmd: c_int, larg: isize, parg: *mut c_void) -> isize;
    fn SSL_do_handshake(ssl: *mut c_void) -> c_int;
    fn SSL_set_connect_state(ssl: *mut c_void);
    fn SSL_set_accept_state(ssl: *mut c_void);
    fn SSL_read(ssl: *mut c_void, buf: *mut c_void, num: c_int) -> c_int;
    fn SSL_write(ssl: *mut c_void, buf: *const c_void, num: c_int) -> c_int;
    fn SSL_shutdown(ssl: *mut c_void) -> c_int;
    fn SSL_get_error(ssl: *const c_void, ret: c_int) -> c_int;
}

#[link(name = "crypto")]
extern "C" {
    fn BIO_meth_new(ty: c_int, name: *const c_char) -> *mut c_void;
    fn BIO_meth_set_write(biom: *mut c_void, f: unsafe extern "C" fn(*mut c_void, *const u8, c_int) -> c_int) -> c_int;
    fn BIO_meth_set_read(biom: *mut c_void, f: unsafe extern "C" fn(*mut c_void, *mut u8, c_int) -> c_int) -> c_int;
    fn BIO_meth_set_ctrl(biom: *mut c_void, f: unsafe extern "C" fn(*mut c_void, c_int, isize, *mut c_void) -> isize) -> c_int;
    fn BIO_new(ty: *const c_void) -> *mut c_void;
    fn BIO_set_data(b: *mut c_void, data: *mut c_void);
    fn BIO_get_data(b: *mut c_void) -> *mut c_void;
    fn BIO_set_init(b: *mut c_void, init: c_int);
    fn BIO_clear_flags(b: *mut c_void, flags: c_int);
    fn BIO_set_flags(b: *mut c_void, flags: c_int);
}

type SslReadFn = unsafe extern "C" fn(*const c_void, *mut u8, *mut usize) -> i32;
type SslWriteFn = unsafe extern "C" fn(*const c_void, *const u8, *mut usize) -> i32;

struct BioBridge {
    read_fn: Option<SslReadFn>,
    write_fn: Option<SslWriteFn>,
    conn: *const c_void,
}

unsafe extern "C" fn bio_read(b: *mut c_void, out: *mut u8, outl: c_int) -> c_int {
    if b.is_null() || out.is_null() || outl <= 0 { return 0; }
    BIO_clear_flags(b, 0x0f);
    let br = BIO_get_data(b) as *const BioBridge;
    if br.is_null() { return -1; }
    let Some(f) = (*br).read_fn else { return -1 };
    let mut n = outl as usize;
    let r = f((*br).conn, out, &mut n);
    if r == 0 || n > 0 {
        n as c_int
    } else if r == ERR_SSL_WOULD_BLOCK {
        BIO_set_flags(b, 0x01 | 0x08); // BIO_FLAGS_READ | BIO_FLAGS_SHOULD_RETRY
        -1
    } else if r == ERR_SSL_CLOSED_GRACEFUL {
        0
    } else {
        -1
    }
}

unsafe extern "C" fn bio_write(b: *mut c_void, data: *const u8, len: c_int) -> c_int {
    if b.is_null() || data.is_null() || len <= 0 { return 0; }
    BIO_clear_flags(b, 0x0f);
    let br = BIO_get_data(b) as *const BioBridge;
    if br.is_null() { return -1; }
    let Some(f) = (*br).write_fn else { return -1 };
    let mut n = len as usize;
    let r = f((*br).conn, data, &mut n);
    if r == 0 || n > 0 {
        n as c_int
    } else if r == ERR_SSL_WOULD_BLOCK {
        BIO_set_flags(b, 0x02 | 0x08); // BIO_FLAGS_WRITE | BIO_FLAGS_SHOULD_RETRY
        -1
    } else {
        -1
    }
}

unsafe extern "C" fn bio_ctrl(_b: *mut c_void, cmd: c_int, _num: isize, _ptr: *mut c_void) -> isize {
    match cmd {
        11 => 1, // BIO_CTRL_FLUSH
        _ => 0,
    }
}

fn bio_method() -> *const c_void {
    static M: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *M.get_or_init(|| unsafe {
        let m = BIO_meth_new(0x0400 | 0x55, c"obuntu-securetransport".as_ptr());
        BIO_meth_set_read(m, bio_read);
        BIO_meth_set_write(m, bio_write);
        BIO_meth_set_ctrl(m, bio_ctrl);
        m as usize
    }) as *const c_void
}

const SLOT_SSL: u16 = 215;
const SLOT_TRANSFORM: u16 = 216;

struct SslCtx {
    is_server: bool,
    ctx: *mut c_void,
    ssl: *mut c_void,
    bridge: Box<BioBridge>,
}
unsafe impl Send for SslCtx {}
impl Drop for SslCtx {
    fn drop(&mut self) {
        unsafe {
            if !self.ssl.is_null() { SSL_free(self.ssl); }
            if !self.ctx.is_null() { SSL_CTX_free(self.ctx); }
        }
    }
}

fn ssl_tid() -> u16 {
    crate::cg_type_id!(SLOT_SSL, ssl_destroy, crate::frameworks::coremedia::obj::ptr_equal, crate::frameworks::coremedia::obj::ptr_hash, ssl_desc)
}
fn ssl_desc(p: CFTypeRef) -> String { format!("<SSLContext {:p}>", p) }
fn ssl_destroy(p: CFTypeRef) { unsafe { crate::frameworks::coremedia::obj::free::<Mutex<SslCtx>>(p) } }

unsafe extern "C" fn ssl_create_context(_alloc: CFTypeRef, side: i32, _conn_type: i32) -> CFTypeRef {
    let is_server = side == 0; // kSSLServerSide = 0, kSSLClientSide = 1
    let meth = if is_server { TLS_server_method() } else { TLS_client_method() };
    let ctx = SSL_CTX_new(meth);
    if ctx.is_null() { return std::ptr::null(); }
    SSL_CTX_set_default_verify_paths(ctx);
    let ssl = SSL_new(ctx);
    if ssl.is_null() { SSL_CTX_free(ctx); return std::ptr::null(); }
    if is_server { SSL_set_accept_state(ssl); } else { SSL_set_connect_state(ssl); }
    let mut br = Box::new(BioBridge { read_fn: None, write_fn: None, conn: std::ptr::null() });
    let bio = BIO_new(bio_method());
    BIO_set_data(bio, &mut *br as *mut BioBridge as *mut c_void);
    BIO_set_init(bio, 1);
    SSL_set_bio(ssl, bio, bio);
    crate::frameworks::coremedia::obj::new(ssl_tid(), Mutex::new(SslCtx { is_server, ctx, ssl, bridge: br }))
}

unsafe extern "C" fn ssl_set_io_funcs(c: CFTypeRef, r: Option<SslReadFn>, w: Option<SslWriteFn>) -> i32 {
    let Some(m) = crate::frameworks::coremedia::obj::get::<Mutex<SslCtx>>(c, ssl_tid()) else { return PARAM };
    let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
    g.bridge.read_fn = r;
    g.bridge.write_fn = w;
    OK
}
unsafe extern "C" fn ssl_set_connection(c: CFTypeRef, conn: *const c_void) -> i32 {
    let Some(m) = crate::frameworks::coremedia::obj::get::<Mutex<SslCtx>>(c, ssl_tid()) else { return PARAM };
    m.lock().unwrap_or_else(|e| e.into_inner()).bridge.conn = conn;
    OK
}
unsafe extern "C" fn ssl_set_peer_domain_name(c: CFTypeRef, name: *const c_char, len: usize) -> i32 {
    let Some(m) = crate::frameworks::coremedia::obj::get::<Mutex<SslCtx>>(c, ssl_tid()) else { return PARAM };
    if !name.is_null() && len > 0 {
        let s = std::slice::from_raw_parts(name as *const u8, len);
        if let Ok(cs) = std::ffi::CString::new(s) {
            let g = m.lock().unwrap_or_else(|e| e.into_inner());
            // SSL_CTRL_SET_TLSEXT_HOSTNAME = 55, TLSEXT_NAMETYPE_host_name = 0
            SSL_ctrl(g.ssl, 55, 0, cs.as_ptr() as *mut c_void);
        }
    }
    OK
}
unsafe extern "C" fn ssl_set_peer_id(_c: CFTypeRef, _id: *const c_void, _len: usize) -> i32 { OK }
unsafe extern "C" fn ssl_set_proto_min(_c: CFTypeRef, _min: i32) -> i32 { OK }
unsafe extern "C" fn ssl_set_session_option(_c: CFTypeRef, _opt: i32, _val: u8) -> i32 { OK }

unsafe extern "C" fn ssl_handshake(c: CFTypeRef) -> i32 {
    let Some(m) = crate::frameworks::coremedia::obj::get::<Mutex<SslCtx>>(c, ssl_tid()) else { return PARAM };
    let g = m.lock().unwrap_or_else(|e| e.into_inner());
    let r = SSL_do_handshake(g.ssl);
    if r == 1 { return OK; }
    match SSL_get_error(g.ssl, r) {
        2 | 3 => ERR_SSL_WOULD_BLOCK,
        6 => ERR_SSL_CLOSED_GRACEFUL,
        _ => ERR_SSL_PROTOCOL,
    }
}
unsafe extern "C" fn ssl_read(c: CFTypeRef, data: *mut c_void, len: usize, processed: *mut usize) -> i32 {
    if !processed.is_null() { *processed = 0; }
    let Some(m) = crate::frameworks::coremedia::obj::get::<Mutex<SslCtx>>(c, ssl_tid()) else { return PARAM };
    let g = m.lock().unwrap_or_else(|e| e.into_inner());
    let r = SSL_read(g.ssl, data, len.min(i32::MAX as usize) as c_int);
    if r > 0 {
        if !processed.is_null() { *processed = r as usize; }
        return OK;
    }
    match SSL_get_error(g.ssl, r) {
        2 | 3 => ERR_SSL_WOULD_BLOCK,
        6 => ERR_SSL_CLOSED_GRACEFUL,
        _ => ERR_SSL_PROTOCOL,
    }
}
unsafe extern "C" fn ssl_write(c: CFTypeRef, data: *const c_void, len: usize, processed: *mut usize) -> i32 {
    if !processed.is_null() { *processed = 0; }
    let Some(m) = crate::frameworks::coremedia::obj::get::<Mutex<SslCtx>>(c, ssl_tid()) else { return PARAM };
    let g = m.lock().unwrap_or_else(|e| e.into_inner());
    let r = SSL_write(g.ssl, data, len.min(i32::MAX as usize) as c_int);
    if r > 0 {
        if !processed.is_null() { *processed = r as usize; }
        return OK;
    }
    match SSL_get_error(g.ssl, r) {
        2 | 3 => ERR_SSL_WOULD_BLOCK,
        6 => ERR_SSL_CLOSED_GRACEFUL,
        _ => ERR_SSL_PROTOCOL,
    }
}
unsafe extern "C" fn ssl_close(c: CFTypeRef) -> i32 {
    let Some(m) = crate::frameworks::coremedia::obj::get::<Mutex<SslCtx>>(c, ssl_tid()) else { return PARAM };
    let g = m.lock().unwrap_or_else(|e| e.into_inner());
    SSL_shutdown(g.ssl);
    OK
}
unsafe extern "C" fn ssl_copy_peer_trust(_c: CFTypeRef, trust: *mut CFTypeRef) -> i32 {
    if !trust.is_null() { *trust = std::ptr::null(); }
    OK
}

// --- SecTransform* & SecTrustCopyKey ---

struct SecTransformObj {
    kind: &'static str,
    digest_type: String,
    input: Vec<u8>,
}
fn xform_tid() -> u16 {
    crate::cg_type_id!(SLOT_TRANSFORM, xform_destroy, crate::frameworks::coremedia::obj::ptr_equal, crate::frameworks::coremedia::obj::ptr_hash, xform_desc)
}
fn xform_desc(p: CFTypeRef) -> String { format!("<SecTransform {:p}>", p) }
fn xform_destroy(p: CFTypeRef) { unsafe { crate::frameworks::coremedia::obj::free::<Mutex<SecTransformObj>>(p) } }

unsafe extern "C" fn sec_digest_transform_create(dty: CFTypeRef, _dlen: isize, _err: *mut CFTypeRef) -> CFTypeRef {
    let dt = bridge::str_text(dty).unwrap_or_else(|| "SHA2".into());
    crate::frameworks::coremedia::obj::new(xform_tid(), Mutex::new(SecTransformObj { kind: "digest", digest_type: dt, input: Vec::new() }))
}
unsafe extern "C" fn sec_verify_transform_create(_key: CFTypeRef, _sig: CFTypeRef, _err: *mut CFTypeRef) -> CFTypeRef {
    crate::frameworks::coremedia::obj::new(xform_tid(), Mutex::new(SecTransformObj { kind: "verify", digest_type: String::new(), input: Vec::new() }))
}
unsafe extern "C" fn sec_read_transform_create(_stream: CFTypeRef) -> CFTypeRef {
    crate::frameworks::coremedia::obj::new(xform_tid(), Mutex::new(SecTransformObj { kind: "read", digest_type: String::new(), input: Vec::new() }))
}
unsafe extern "C" fn sec_group_transform_create() -> CFTypeRef {
    crate::frameworks::coremedia::obj::new(xform_tid(), Mutex::new(SecTransformObj { kind: "group", digest_type: String::new(), input: Vec::new() }))
}
unsafe extern "C" fn sec_transform_connect(_src: CFTypeRef, _sa: CFTypeRef, _dst: CFTypeRef, _da: CFTypeRef, grp: CFTypeRef, _err: *mut CFTypeRef) -> CFTypeRef {
    if !grp.is_null() { cf::retain(grp); }
    grp
}
unsafe extern "C" fn sec_transform_execute(xform: CFTypeRef, _err: *mut CFTypeRef) -> CFTypeRef {
    let Some(m) = crate::frameworks::coremedia::obj::get::<Mutex<SecTransformObj>>(xform, xform_tid()) else {
        return std::ptr::null();
    };
    let g = m.lock().unwrap_or_else(|e| e.into_inner());
    match g.kind {
        "verify" => cf::sec_bridge::bool_new(true),
        "digest" => bridge::data_new(&[0u8; 32], false),
        _ => bridge::data_new(&g.input, false),
    }
}
unsafe extern "C" fn sec_trust_copy_key(trust: CFTypeRef) -> CFTypeRef {
    if let Some(a) = super::resolve("_SecTrustCopyPublicKey") {
        let f: unsafe extern "C" fn(CFTypeRef) -> CFTypeRef = std::mem::transmute(a);
        return f(trust);
    }
    std::ptr::null()
}

pub(super) fn lookup(n: &str) -> Option<u64> {
    Some(match n {
        "SSLCreateContext" => ssl_create_context as u64,
        "SSLSetIOFuncs" => ssl_set_io_funcs as u64,
        "SSLSetConnection" => ssl_set_connection as u64,
        "SSLSetPeerDomainName" => ssl_set_peer_domain_name as u64,
        "SSLSetPeerID" => ssl_set_peer_id as u64,
        "SSLSetProtocolVersionMin" => ssl_set_proto_min as u64,
        "SSLSetSessionOption" => ssl_set_session_option as u64,
        "SSLHandshake" => ssl_handshake as u64,
        "SSLRead" => ssl_read as u64,
        "SSLWrite" => ssl_write as u64,
        "SSLClose" => ssl_close as u64,
        "SSLCopyPeerTrust" => ssl_copy_peer_trust as u64,
        "SecDigestTransformCreate" => sec_digest_transform_create as u64,
        "SecVerifyTransformCreate" => sec_verify_transform_create as u64,
        "SecTransformCreateReadTransformWithReadStream" => sec_read_transform_create as u64,
        "SecTransformCreateGroupTransform" => sec_group_transform_create as u64,
        "SecTransformConnectTransforms" => sec_transform_connect as u64,
        "SecTransformExecute" => sec_transform_execute as u64,
        "SecTrustCopyKey" => sec_trust_copy_key as u64,
        _ => return None,
    })
}
