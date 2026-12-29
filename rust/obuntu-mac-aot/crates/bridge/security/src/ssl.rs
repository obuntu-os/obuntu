//! SecureTransport (`SSL*`) over `libssl.so.3`, with the app's own read and write functions
//! as the transport.
//!
//! A server's certificate is verified against the system roots and the peer domain name,
//! unless the app asks to decide itself (`kSSLSessionOptionBreakOnServerAuth`), in which
//! case the handshake stops for it to evaluate `SSLCopyPeerTrust`. Datagram TLS is not
//! provided.

use crate::certificate;
use crate::cf::{self, CFRef};
use crate::ffi::dynlib;
use crate::identity;
use crate::key::Key;
use crate::object::{self, Kind};
use crate::ossl::{self, Owned, P};
use crate::status;
use crate::trust;
use obuntu_abi_darwin::{cf as darwin_cf, guest_call};
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_long, c_void, CString};
use std::sync::{Mutex, MutexGuard};

dynlib! { "libssl.so.3";
    fn TLS_client_method() -> P;
    fn TLS_server_method() -> P;
    fn SSL_CTX_new(method: P) -> P;
    fn SSL_CTX_free(ctx: P);
    fn SSL_CTX_set_default_verify_paths(ctx: P) -> c_int;
    fn SSL_new(ctx: P) -> P;
    fn SSL_free(ssl: P);
    fn SSL_set_bio(ssl: P, read: P, write: P);
    fn SSL_ctrl(ssl: P, command: c_int, number: c_long, pointer: P) -> c_long;
    fn SSL_set_connect_state(ssl: P);
    fn SSL_set_accept_state(ssl: P);
    fn SSL_set_verify(ssl: P, mode: c_int, callback: P);
    fn SSL_get0_param(ssl: P) -> P;
    fn SSL_do_handshake(ssl: P) -> c_int;
    fn SSL_read(ssl: P, buffer: *mut u8, length: c_int) -> c_int;
    fn SSL_pending(ssl: P) -> c_int;
    fn SSL_write(ssl: P, buffer: *const u8, length: c_int) -> c_int;
    fn SSL_shutdown(ssl: P) -> c_int;
    fn SSL_get_error(ssl: P, result: c_int) -> c_int;
    fn SSL_get_verify_result(ssl: P) -> c_long;
    fn SSL_get_peer_cert_chain(ssl: P) -> P;
    fn SSL_get0_peer_certificate(ssl: P) -> P;
    fn SSL_use_certificate(ssl: P, certificate: P) -> c_int;
    fn SSL_use_PrivateKey(ssl: P, key: P) -> c_int;
    fn SSL_version(ssl: P) -> c_int;
    fn SSL_get_ciphers(ssl: P) -> P;
    fn SSL_get1_supported_ciphers(ssl: P) -> P;
    fn SSL_get_current_cipher(ssl: P) -> P;
    fn SSL_CIPHER_get_protocol_id(cipher: P) -> u16;
    fn SSL_CIPHER_get_name(cipher: P) -> *const c_char;
    fn SSL_set_cipher_list(ssl: P, names: *const c_char) -> c_int;
    fn SSL_set_ciphersuites(ssl: P, names: *const c_char) -> c_int;
    fn SSL_set_alpn_protos(ssl: P, names: *const u8, length: u32) -> c_int;
    fn SSL_get0_alpn_selected(ssl: P, names: *mut *const u8, length: *mut u32);
    fn SSL_CTX_set_alpn_select_cb(ctx: P, choose: unsafe extern "C" fn(P, *mut *const u8, *mut u8, *const u8, u32, P) -> c_int, argument: P);
    fn SSL_set0_tmp_dh_pkey(ssl: P, key: P) -> c_int;
    fn SSL_get1_session(ssl: P) -> P;
    fn SSL_set_session(ssl: P, session: P) -> c_int;
    fn SSL_SESSION_free(session: P);
}

dynlib! { "libcrypto.so.3";
    fn OSSL_DECODER_CTX_new_for_pkey(key: *mut P, form: *const c_char, structure: *const c_char, kind: *const c_char, selection: c_int, library: P, wanted: *const c_char) -> P;
    fn OSSL_DECODER_from_data(reader: P, data: *mut *const u8, length: *mut usize) -> c_int;
    fn OSSL_DECODER_CTX_free(reader: P);
    fn BIO_meth_new(kind: c_int, name: *const c_char) -> P;
    fn BIO_meth_set_write(method: P, function: unsafe extern "C" fn(P, *const u8, c_int) -> c_int) -> c_int;
    fn BIO_meth_set_read(method: P, function: unsafe extern "C" fn(P, *mut u8, c_int) -> c_int) -> c_int;
    fn BIO_meth_set_ctrl(method: P, function: unsafe extern "C" fn(P, c_int, c_long, P) -> c_long) -> c_int;
    fn BIO_new(method: P) -> P;
    fn BIO_set_data(bio: P, data: P);
    fn BIO_get_data(bio: P) -> P;
    fn BIO_set_init(bio: P, init: c_int);
    fn BIO_clear_flags(bio: P, flags: c_int);
    fn BIO_set_flags(bio: P, flags: c_int);
}

// SecureTransport results.
pub const PROTOCOL: i32 = -9800;
pub const WOULD_BLOCK: i32 = -9803;
pub const CLOSED_GRACEFUL: i32 = -9805;
pub const CLOSED_ABORT: i32 = -9806;
pub const CERTIFICATE_CHAIN_INVALID: i32 = -9807;
pub const UNKNOWN_ROOT: i32 = -9812;
pub const CERTIFICATE_EXPIRED: i32 = -9814;
pub const CLOSED_NO_NOTIFY: i32 = -9816;
pub const PEER_AUTH_COMPLETED: i32 = -9841;
pub const HOST_NAME_MISMATCH: i32 = -9843;

/// `SSLSessionState`.
pub const IDLE: i32 = 0;
pub const HANDSHAKING: i32 = 1;
pub const CONNECTED: i32 = 2;
pub const CLOSED: i32 = 3;
pub const ABORTED: i32 = 4;

const SERVER_SIDE: i32 = 0;
const STREAM: i32 = 0;
const BREAK_ON_SERVER_AUTH: i32 = 0;
const FALSE_START: i32 = 3;

/// What the transport BIO calls.
#[derive(Default)]
struct Transport {
    read: usize,
    write: usize,
    connection: usize,
    /// The status of the last failed call, to tell a closed connection from a broken one.
    last: i32,
}

struct Session {
    server: bool,
    ssl: P,
    context: P,
    /// Boxed so the BIO's pointer stays valid wherever the session moves.
    transport: Box<Transport>,
    host: Option<String>,
    peer_id: Vec<u8>,
    break_on_server_auth: bool,
    awaiting_auth: bool,
    client_authentication: i32,
    state: i32,
}

/// The part of a context object that owns OpenSSL state; freed with the object.
#[repr(C)]
struct Holder {
    magic: u64,
    session: Mutex<Session>,
}
const HOLDER_MAGIC: u64 = 0x6f62_7561_7373_6c31;

impl Drop for Session {
    fn drop(&mut self) {
        self.remember();
        if self.server {
            if let Some(s) = SERVED.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                s.remove(&(self.ssl as usize));
            }
        }
        unsafe {
            SSL_free(self.ssl);
            SSL_CTX_free(self.context);
        }
    }
}

/// Sessions of verified connections, for resuming with the same peer.
static SESSIONS: Mutex<Option<HashMap<(Vec<u8>, Option<String>), usize>>> = Mutex::new(None);

impl Session {
    fn remember(&self) {
        // Only a session this library verified may skip verification next time.
        if self.server || self.peer_id.is_empty() || self.break_on_server_auth || !matches!(self.state, CONNECTED | CLOSED) {
            return;
        }
        let session = unsafe { SSL_get1_session(self.ssl) };
        if session.is_null() {
            return;
        }
        let mut sessions = SESSIONS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(old) = sessions.get_or_insert_default().insert((self.peer_id.clone(), self.host.clone()), session as usize) {
            unsafe { SSL_SESSION_free(old as P) };
        }
    }

    fn resume(&self) {
        let sessions = SESSIONS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(&session) = sessions.as_ref().and_then(|s| s.get(&(self.peer_id.clone(), self.host.clone()))) {
            unsafe { SSL_set_session(self.ssl, session as P) };
        }
    }

    /// Applies who is verified and how, before the handshake starts.
    fn prepare(&mut self) -> Result<(), i32> {
        const VERIFY_PEER: c_int = 1;
        const FAIL_IF_NO_PEER_CERT: c_int = 2;
        let mode = if self.server {
            match self.client_authentication {
                1 => VERIFY_PEER | FAIL_IF_NO_PEER_CERT,
                2 => VERIFY_PEER,
                _ => 0,
            }
        } else if self.break_on_server_auth {
            0
        } else {
            VERIFY_PEER
        };
        unsafe { SSL_set_verify(self.ssl, mode, std::ptr::null_mut()) };
        if let (false, Some(host)) = (self.server, &self.host) {
            let text = CString::new(host.as_str()).map_err(|_| status::PARAM)?;
            let is_address = host.parse::<std::net::IpAddr>().is_ok();
            unsafe {
                let parameters = SSL_get0_param(self.ssl);
                let set = if is_address {
                    ossl::X509_VERIFY_PARAM_set1_ip_asc(parameters, text.as_ptr())
                } else {
                    // SSL_CTRL_SET_TLSEXT_HOSTNAME with TLSEXT_NAMETYPE_host_name.
                    SSL_ctrl(self.ssl, 55, 0, text.as_ptr() as P);
                    ossl::X509_VERIFY_PARAM_set1_host(parameters, text.as_ptr(), host.len())
                };
                if set != 1 {
                    return Err(status::PARAM);
                }
            }
        }
        if !self.server && !self.break_on_server_auth && !self.peer_id.is_empty() {
            self.resume();
        }
        Ok(())
    }

    /// The status for a call OpenSSL reported as failed.
    fn failure(&mut self, result: c_int) -> i32 {
        let error = unsafe { SSL_get_error(self.ssl, result) };
        let verification = unsafe { SSL_get_verify_result(self.ssl) };
        unsafe { ossl::ERR_clear_error() };
        match error {
            // Want read, want write.
            2 | 3 => WOULD_BLOCK,
            // The peer closed the TLS session.
            6 => {
                self.state = CLOSED;
                CLOSED_GRACEFUL
            }
            _ => {
                self.state = ABORTED;
                let verifying = !self.server && !self.break_on_server_auth;
                match verification {
                    10 if verifying => CERTIFICATE_EXPIRED,
                    18 | 19 | 20 | 21 if verifying => UNKNOWN_ROOT,
                    62 | 64 if verifying => HOST_NAME_MISMATCH,
                    0 => match self.transport.last {
                        CLOSED_GRACEFUL | CLOSED_NO_NOTIFY => CLOSED_NO_NOTIFY,
                        CLOSED_ABORT => CLOSED_ABORT,
                        _ => PROTOCOL,
                    },
                    _ if verifying => CERTIFICATE_CHAIN_INVALID,
                    _ => PROTOCOL,
                }
            }
        }
    }

    fn handshake(&mut self) -> i32 {
        if self.awaiting_auth {
            // The app has looked at the trust and goes on.
            self.awaiting_auth = false;
            self.state = CONNECTED;
            return status::SUCCESS;
        }
        match self.state {
            CONNECTED => return status::SUCCESS,
            CLOSED => return CLOSED_GRACEFUL,
            ABORTED => return CLOSED_ABORT,
            IDLE => {
                if let Err(e) = self.prepare() {
                    return e;
                }
                self.state = HANDSHAKING;
            }
            _ => {}
        }
        let result = unsafe { SSL_do_handshake(self.ssl) };
        if result != 1 {
            return self.failure(result);
        }
        if self.break_on_server_auth && !self.server {
            self.awaiting_auth = true;
            return PEER_AUTH_COMPLETED;
        }
        self.state = CONNECTED;
        status::SUCCESS
    }

    /// The peer's certificates, leaf first.
    fn peer_chain(&self) -> Vec<Vec<u8>> {
        unsafe {
            let chain = SSL_get_peer_cert_chain(self.ssl);
            let mut out: Vec<Vec<u8>> = if chain.is_null() {
                Vec::new()
            } else {
                (0..ossl::OPENSSL_sk_num(chain)).filter_map(|i| ossl::der(ossl::i2d_X509, ossl::OPENSSL_sk_value(chain, i))).collect()
            };
            // A server's copy of the chain leaves the client's own certificate out.
            if let Some(leaf) = ossl::der(ossl::i2d_X509, SSL_get0_peer_certificate(self.ssl)) {
                if out.first() != Some(&leaf) {
                    out.insert(0, leaf);
                }
            }
            out
        }
    }
}

// --- The transport BIO ---

const BIO_READ: c_int = 0x01;
const BIO_WRITE: c_int = 0x02;
const BIO_SHOULD_RETRY: c_int = 0x08;

/// Calls `OSStatus (*)(SSLConnectionRef, void *, size_t *)` and returns the bytes moved, or
/// -1 (retry or failure) or 0 (closed) as a BIO does.
unsafe fn transfer(bio: P, function: impl Fn(&Transport) -> usize, buffer: usize, length: c_int, direction: c_int) -> c_int {
    unsafe {
        BIO_clear_flags(bio, BIO_READ | BIO_WRITE | BIO_SHOULD_RETRY);
        let transport = &mut *(BIO_get_data(bio) as *mut Transport);
        let function = function(transport);
        if function == 0 || length <= 0 {
            return -1;
        }
        let mut n = length as usize;
        let result = guest_call::call_c(function, &[transport.connection as u64, buffer as u64, &mut n as *mut usize as u64]) as i32;
        if n > 0 && (result == status::SUCCESS || result == WOULD_BLOCK) {
            return n.min(length as usize) as c_int;
        }
        transport.last = result;
        match result {
            status::SUCCESS | WOULD_BLOCK => {
                BIO_set_flags(bio, direction | BIO_SHOULD_RETRY);
                -1
            }
            CLOSED_GRACEFUL | CLOSED_NO_NOTIFY => 0,
            _ => -1,
        }
    }
}

unsafe extern "C" fn bio_read(bio: P, out: *mut u8, length: c_int) -> c_int {
    unsafe { transfer(bio, |t| t.read, out as usize, length, BIO_READ) }
}

unsafe extern "C" fn bio_write(bio: P, data: *const u8, length: c_int) -> c_int {
    unsafe { transfer(bio, |t| t.write, data as usize, length, BIO_WRITE) }
}

unsafe extern "C" fn bio_control(_bio: P, command: c_int, _number: c_long, _pointer: P) -> c_long {
    // BIO_CTRL_FLUSH: nothing is buffered here.
    (command == 11) as c_long
}

fn bio_method() -> P {
    static METHOD: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *METHOD.get_or_init(|| unsafe {
        // BIO_TYPE_SOURCE_SINK with a private index.
        let method = BIO_meth_new(0x0400 | 0x80, c"obuntu-securetransport".as_ptr());
        BIO_meth_set_read(method, bio_read);
        BIO_meth_set_write(method, bio_write);
        BIO_meth_set_ctrl(method, bio_control);
        method as usize
    }) as P
}

// --- The context object ---

/// Whether a dictionary value is a [`Holder`] rather than a CoreFoundation object.
fn is_holder(value: *const c_void) -> bool {
    !value.is_null() && unsafe { *(value as *const u64) } == HOLDER_MAGIC
}

extern "C" fn retain_value(_allocator: *const c_void, value: *const c_void) -> *const c_void {
    if !is_holder(value) {
        cf::retain(value);
    }
    value
}

extern "C" fn release_value(_allocator: *const c_void, value: *const c_void) {
    if is_holder(value) {
        unsafe {
            (*(value as *mut Holder)).magic = 0;
            drop(Box::from_raw(value as *mut Holder));
        }
    } else {
        cf::release(value);
    }
}

#[repr(C)]
struct ValueCallbacks {
    version: isize,
    retain: extern "C" fn(*const c_void, *const c_void) -> *const c_void,
    release: extern "C" fn(*const c_void, *const c_void),
    description: usize,
    equal: usize,
}

static CALLBACKS: ValueCallbacks = ValueCallbacks { version: 0, retain: retain_value, release: release_value, description: 0, equal: 0 };

/// A Security object whose release also frees the OpenSSL state.
fn context_object(session: Session) -> CFRef {
    let object = darwin_cf::cf_dict_create_mutable(
        std::ptr::null(),
        0,
        &obuntu_abi_darwin::cf_extra::K_CF_TYPE_DICT_KEY_CALLBACKS as *const _ as CFRef,
        &CALLBACKS as *const ValueCallbacks as CFRef,
    );
    let dict = cf::Dict(object);
    object::tag(&dict, Kind::SslContext);
    let holder = Box::into_raw(Box::new(Holder { magic: HOLDER_MAGIC, session: Mutex::new(session) }));
    dict.set("session", holder as CFRef);
    object
}

fn session<'a>(context: CFRef) -> Option<MutexGuard<'a, Session>> {
    let value = object::field(context, Kind::SslContext, "session");
    is_holder(value).then(|| {
        let holder = unsafe { &*(value as *const Holder) };
        holder.session.lock().unwrap_or_else(|e| e.into_inner())
    })
}

// --- C API ---

pub extern "C" fn ssl_context_get_type_id() -> usize {
    Kind::SslContext.type_id()
}

pub extern "C" fn ssl_create_context(_allocator: CFRef, side: i32, connection_type: i32) -> CFRef {
    if connection_type != STREAM {
        return std::ptr::null();
    }
    let server = side == SERVER_SIDE;
    unsafe {
        let method = if server { TLS_server_method() } else { TLS_client_method() };
        let context = SSL_CTX_new(method);
        if context.is_null() {
            return std::ptr::null();
        }
        SSL_CTX_set_default_verify_paths(context);
        let ssl = SSL_new(context);
        let bio = BIO_new(bio_method());
        if ssl.is_null() || bio.is_null() {
            SSL_CTX_free(context);
            return std::ptr::null();
        }
        let mut transport = Box::new(Transport::default());
        BIO_set_data(bio, &mut *transport as *mut Transport as P);
        BIO_set_init(bio, 1);
        SSL_set_bio(ssl, bio, bio);
        // SSL_CTRL_SET_MIN_PROTO_VERSION: TLS 1.2, as SecureTransport's default.
        SSL_ctrl(ssl, 123, 0x0303, std::ptr::null_mut());
        if server {
            SSL_set_accept_state(ssl);
        } else {
            SSL_set_connect_state(ssl);
        }
        context_object(Session {
            server,
            ssl,
            context,
            transport,
            host: None,
            peer_id: Vec::new(),
            break_on_server_auth: false,
            awaiting_auth: false,
            client_authentication: 0,
            state: IDLE,
        })
    }
}

/// Changes a setting that only matters before the handshake.
fn configure(context: CFRef, change: impl FnOnce(&mut Session) -> i32) -> i32 {
    match session(context) {
        Some(mut s) if s.state == IDLE => change(&mut s),
        _ => status::PARAM,
    }
}

pub extern "C" fn ssl_set_io_funcs(context: CFRef, read: usize, write: usize) -> i32 {
    if read == 0 || write == 0 {
        return status::PARAM;
    }
    configure(context, |s| {
        s.transport.read = read;
        s.transport.write = write;
        status::SUCCESS
    })
}

pub extern "C" fn ssl_set_connection(context: CFRef, connection: usize) -> i32 {
    configure(context, |s| {
        s.transport.connection = connection;
        status::SUCCESS
    })
}

pub extern "C" fn ssl_set_peer_domain_name(context: CFRef, name: *const u8, length: usize) -> i32 {
    let bytes = if name.is_null() || length == 0 { &[] } else { unsafe { std::slice::from_raw_parts(name, length) } };
    // Some callers count the terminating NUL.
    let bytes = bytes.strip_suffix(&[0]).unwrap_or(bytes);
    let Ok(text) = std::str::from_utf8(bytes) else { return status::PARAM };
    configure(context, |s| {
        s.host = (!text.is_empty()).then(|| text.to_owned());
        status::SUCCESS
    })
}

pub extern "C" fn ssl_set_peer_id(context: CFRef, id: *const u8, length: usize) -> i32 {
    if id.is_null() && length > 0 {
        return status::PARAM;
    }
    let id = if length == 0 { Vec::new() } else { unsafe { std::slice::from_raw_parts(id, length) }.to_vec() };
    configure(context, |s| {
        s.peer_id = id;
        status::SUCCESS
    })
}

/// `SSLProtocol` as a TLS version number; SSL 3 and earlier are not offered.
fn version_of(protocol: i32) -> Option<c_long> {
    Some(match protocol {
        4 => 0x0301,
        7 => 0x0302,
        8 => 0x0303,
        10 => 0x0304,
        _ => return None,
    })
}

fn set_version(context: CFRef, command: c_int, protocol: i32) -> i32 {
    let Some(version) = version_of(protocol) else { return status::PARAM };
    configure(context, |s| {
        let ok = unsafe { SSL_ctrl(s.ssl, command, version, std::ptr::null_mut()) } == 1;
        if ok { status::SUCCESS } else { status::PARAM }
    })
}

pub extern "C" fn ssl_set_protocol_version_min(context: CFRef, protocol: i32) -> i32 {
    set_version(context, 123, protocol)
}

pub extern "C" fn ssl_set_protocol_version_max(context: CFRef, protocol: i32) -> i32 {
    set_version(context, 124, protocol)
}

pub extern "C" fn ssl_get_negotiated_protocol_version(context: CFRef, out: *mut i32) -> i32 {
    let (Some(s), false) = (session(context), out.is_null()) else { return status::PARAM };
    let version = if s.state == IDLE { 0 } else { unsafe { SSL_version(s.ssl) } };
    unsafe {
        *out = match version {
            0x0301 => 4,
            0x0302 => 7,
            0x0303 => 8,
            0x0304 => 10,
            _ => 0,
        };
    }
    status::SUCCESS
}

pub extern "C" fn ssl_set_session_option(context: CFRef, option: i32, value: u8) -> i32 {
    configure(context, |s| match option {
        BREAK_ON_SERVER_AUTH => {
            s.break_on_server_auth = value != 0;
            status::SUCCESS
        }
        // False start is permission to send early, which a client may decline.
        FALSE_START => status::SUCCESS,
        _ => status::UNIMPLEMENTED,
    })
}

pub extern "C" fn ssl_set_client_side_authenticate(context: CFRef, authentication: i32) -> i32 {
    if !(0..=2).contains(&authentication) {
        return status::PARAM;
    }
    configure(context, |s| {
        s.client_authentication = authentication;
        status::SUCCESS
    })
}

/// The identity to present, followed by any intermediate certificates.
pub extern "C" fn ssl_set_certificate(context: CFRef, certificates: CFRef) -> i32 {
    let list = cf::read_array(certificates).unwrap_or_default();
    let Some((&first, chain)) = list.split_first() else { return status::PARAM };
    let leaf = identity::certificate_of(first).and_then(certificate::parse);
    let key = identity::key_of(first).and_then(Key::load).and_then(|k| k.der()).and_then(|d| ossl::private_key(&d));
    let (Some(leaf), Some(key)) = (leaf, key) else { return status::PARAM };
    let chain: Vec<Owned> = chain.iter().filter_map(|&c| certificate::parse(c)).collect();
    configure(context, |s| unsafe {
        if SSL_use_certificate(s.ssl, leaf.ptr) != 1 || SSL_use_PrivateKey(s.ssl, key.ptr) != 1 {
            ossl::ERR_clear_error();
            return status::PARAM;
        }
        for c in &chain {
            // SSL_CTRL_CHAIN_CERT, keeping the caller's reference.
            SSL_ctrl(s.ssl, 89, 1, c.ptr);
        }
        status::SUCCESS
    })
}

pub extern "C" fn ssl_handshake(context: CFRef) -> i32 {
    let Some(mut s) = session(context) else { return status::PARAM };
    if s.transport.read == 0 {
        return status::PARAM;
    }
    s.handshake()
}

pub extern "C" fn ssl_get_session_state(context: CFRef, out: *mut i32) -> i32 {
    let (Some(s), false) = (session(context), out.is_null()) else { return status::PARAM };
    unsafe { *out = s.state };
    status::SUCCESS
}

pub extern "C" fn ssl_read(context: CFRef, data: *mut u8, length: usize, processed: *mut usize) -> i32 {
    if processed.is_null() {
        return status::PARAM;
    }
    unsafe { *processed = 0 };
    let Some(mut s) = session(context) else { return status::PARAM };
    if s.state != CONNECTED || data.is_null() {
        return if s.state == CLOSED { CLOSED_GRACEFUL } else { status::PARAM };
    }
    let mut done = 0;
    while done < length {
        let room = (length - done).min(c_int::MAX as usize) as c_int;
        let n = unsafe { SSL_read(s.ssl, data.add(done), room) };
        if n <= 0 {
            // What has been read is delivered; the condition is met again next time.
            if done > 0 {
                unsafe { ossl::ERR_clear_error() };
                break;
            }
            return s.failure(n);
        }
        done += n as usize;
        unsafe { *processed = done };
        // Do not block for more when some has arrived.
        if done < length {
            break;
        }
    }
    status::SUCCESS
}

pub extern "C" fn ssl_write(context: CFRef, data: *const u8, length: usize, processed: *mut usize) -> i32 {
    if processed.is_null() {
        return status::PARAM;
    }
    unsafe { *processed = 0 };
    let Some(mut s) = session(context) else { return status::PARAM };
    if s.state != CONNECTED || data.is_null() {
        return status::PARAM;
    }
    let mut done = 0;
    while done < length {
        let piece = (length - done).min(c_int::MAX as usize) as c_int;
        let n = unsafe { SSL_write(s.ssl, data.add(done), piece) };
        if n <= 0 {
            return s.failure(n);
        }
        done += n as usize;
        unsafe { *processed = done };
    }
    status::SUCCESS
}

pub extern "C" fn ssl_close(context: CFRef) -> i32 {
    let Some(mut s) = session(context) else { return status::PARAM };
    if s.state == CONNECTED {
        s.remember();
        unsafe {
            SSL_shutdown(s.ssl);
            ossl::ERR_clear_error();
        }
    }
    s.state = CLOSED;
    status::SUCCESS
}

/// A trust object for the peer's chain under an SSL policy, or null before there is one.
pub extern "C" fn ssl_copy_peer_trust(context: CFRef, out: *mut CFRef) -> i32 {
    if out.is_null() {
        return status::PARAM;
    }
    unsafe { *out = std::ptr::null() };
    let Some(s) = session(context) else { return status::PARAM };
    let certificates: Vec<CFRef> = s.peer_chain().iter().filter_map(|der| certificate::object(der)).collect();
    if certificates.is_empty() {
        return status::SUCCESS;
    }
    let host = s.host.as_deref().map_or(std::ptr::null(), cf::string);
    let policy = trust::sec_policy_create_ssl(u8::from(!s.server), host);
    unsafe { *out = trust::create(&certificates, &[policy]) };
    for value in certificates.into_iter().chain([host, policy]) {
        cf::release(value);
    }
    status::SUCCESS
}

// --- Ciphers and protocols above ---

/// A cipher's number is two bytes to programs for Apple's chips and four to those for Intel's.
fn number_size() -> usize {
    if obuntu_abi_darwin::os_identity::guest_is_arm64() { 2 } else { 4 }
}
/// Each cipher's number and OpenSSL's name for it, those of a list that is `owned` freed.
fn ciphers_in(list: P, owned: bool) -> Vec<(u16, String)> {
    if list.is_null() {
        return Vec::new();
    }
    // SAFETY: a list of OpenSSL's, whose ciphers are always there.
    unsafe {
        let all = (0..ossl::OPENSSL_sk_num(list))
            .map(|i| {
                let c = ossl::OPENSSL_sk_value(list, i);
                (SSL_CIPHER_get_protocol_id(c), std::ffi::CStr::from_ptr(SSL_CIPHER_get_name(c)).to_string_lossy().into_owned())
            })
            .collect();
        if owned {
            ossl::OPENSSL_sk_free(list);
        }
        all
    }
}
/// Every cipher there could be, which is what a new connection may be told to use.
fn every_cipher() -> Vec<(u16, String)> {
    // SAFETY: a connection of our own that never connects.
    unsafe {
        let context = SSL_CTX_new(TLS_client_method());
        let ssl = SSL_new(context);
        SSL_set_cipher_list(ssl, c"ALL".as_ptr());
        let all = ciphers_in(SSL_get_ciphers(ssl), false);
        SSL_free(ssl);
        SSL_CTX_free(context);
        all
    }
}
/// Gives a list of numbers to a program that has room for `*n` of them.
fn give(all: &[(u16, String)], to: *mut u8, n: *mut usize) -> i32 {
    const NO_ROOM: i32 = -9850;
    if to.is_null() || n.is_null() {
        return status::PARAM;
    }
    // SAFETY: the program's list and its length.
    unsafe {
        if *n < all.len() {
            return NO_ROOM;
        }
        *n = all.len();
        for (i, c) in all.iter().enumerate() {
            match number_size() {
                2 => to.cast::<u16>().add(i).write_unaligned(c.0),
                _ => to.cast::<u32>().add(i).write_unaligned(c.0 as u32),
            }
        }
    }
    status::SUCCESS
}
fn count(all: usize, n: *mut usize) -> i32 {
    if n.is_null() {
        return status::PARAM;
    }
    // SAFETY: the program's variable.
    unsafe { *n = all };
    status::SUCCESS
}
pub extern "C" fn ssl_get_number_supported_ciphers(context: CFRef, n: *mut usize) -> i32 {
    if session(context).is_none() { status::PARAM } else { count(every_cipher().len(), n) }
}
pub extern "C" fn ssl_get_supported_ciphers(context: CFRef, to: *mut u8, n: *mut usize) -> i32 {
    if session(context).is_none() { status::PARAM } else { give(&every_cipher(), to, n) }
}
pub extern "C" fn ssl_get_number_enabled_ciphers(context: CFRef, n: *mut usize) -> i32 {
    // SAFETY: the connection's own.
    session(context).map_or(status::PARAM, |s| count(ciphers_in(unsafe { SSL_get1_supported_ciphers(s.ssl) }, true).len(), n))
}
pub extern "C" fn ssl_get_enabled_ciphers(context: CFRef, to: *mut u8, n: *mut usize) -> i32 {
    // SAFETY: as above.
    session(context).map_or(status::PARAM, |s| give(&ciphers_in(unsafe { SSL_get1_supported_ciphers(s.ssl) }, true), to, n))
}
pub extern "C" fn ssl_set_enabled_ciphers(context: CFRef, from: *const u8, n: usize) -> i32 {
    const BAD_CIPHER_SUITE: i32 = -9849;
    let Some(s) = session(context).filter(|_| !from.is_null() && n > 0) else { return status::PARAM };
    // SAFETY: the program's list of `n`.
    let wanted: Vec<u16> = (0..n).map(|i| unsafe { if number_size() == 2 { from.cast::<u16>().add(i).read_unaligned() } else { from.cast::<u32>().add(i).read_unaligned() as u16 } }).collect();
    let all = every_cipher();
    // Those of TLS 1.3 are a list of their own.
    let names = |new: bool| wanted.iter().filter_map(|w| all.iter().find(|a| a.0 == *w && (a.0 >> 8 == 0x13) == new)).map(|a| a.1.as_str()).collect::<Vec<_>>().join(":");
    let (old, new) = (names(false), names(true));
    if old.is_empty() && new.is_empty() {
        return BAD_CIPHER_SUITE;
    }
    let (old, new) = (CString::new(old).unwrap_or_default(), CString::new(new).unwrap_or_default());
    // SAFETY: lists of names that OpenSSL gave.
    unsafe {
        let good = SSL_set_ciphersuites(s.ssl, new.as_ptr()) == 1 && (old.is_empty() || SSL_set_cipher_list(s.ssl, old.as_ptr()) == 1);
        ossl::ERR_clear_error();
        if good { status::SUCCESS } else { BAD_CIPHER_SUITE }
    }
}
pub extern "C" fn ssl_get_negotiated_cipher(context: CFRef, to: *mut u8) -> i32 {
    let Some(s) = session(context).filter(|_| !to.is_null()) else { return status::PARAM };
    // SAFETY: the connection's own, and the program's variable.
    unsafe {
        let c = SSL_get_current_cipher(s.ssl);
        let n = if c.is_null() { 0 } else { SSL_CIPHER_get_protocol_id(c) };
        if number_size() == 2 { to.cast::<u16>().write_unaligned(n) } else { to.cast::<u32>().write_unaligned(n as u32) }
    }
    status::SUCCESS
}

/// What a server of ours speaks above TLS, as its connections are asked in the handshake.
static SERVED: Mutex<Option<HashMap<usize, Vec<u8>>>> = Mutex::new(None);
unsafe extern "C" fn choose_protocol(ssl: P, out: *mut *const u8, length: *mut u8, offered: *const u8, n: u32, _: P) -> c_int {
    const FOUND: c_int = 0;
    const NONE: c_int = 3;
    let served = SERVED.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|s| s.get(&(ssl as usize)).cloned()).unwrap_or_default();
    // SAFETY: what the client offered, each with its length before it.
    let offered = unsafe { std::slice::from_raw_parts(offered, n as usize) };
    for mine in protocols(&served) {
        let mut at = 0;
        while at < offered.len() {
            let end = at + 1 + offered[at] as usize;
            if offered.get(at + 1..end) == Some(mine) {
                // SAFETY: it stays where it is until the handshake is over.
                unsafe {
                    *out = offered[at + 1..].as_ptr();
                    *length = offered[at];
                }
                return FOUND;
            }
            at = end;
        }
    }
    NONE
}
fn protocols(packed: &[u8]) -> Vec<&[u8]> {
    let (mut all, mut at) = (Vec::new(), 0);
    while let Some(p) = packed.get(at).and_then(|&n| packed.get(at + 1..at + 1 + n as usize)) {
        all.push(p);
        at += 1 + p.len();
    }
    all
}
pub extern "C" fn ssl_set_alpn_protocols(context: CFRef, names: CFRef) -> i32 {
    let Some(s) = session(context).filter(|_| !names.is_null()) else { return status::PARAM };
    let mut packed = Vec::new();
    for i in 0..darwin_cf::cf_array_get_count(names) {
        let name = obuntu_abi_darwin::cf_extra::cf_string_to_rust(darwin_cf::cf_array_get_value_at_index(names, i)).unwrap_or_default();
        if name.is_empty() || name.len() > 255 {
            return status::PARAM;
        }
        packed.push(name.len() as u8);
        packed.extend(name.bytes());
    }
    // SAFETY: the connection's own; OpenSSL copies the names.
    unsafe {
        if s.server {
            SERVED.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().insert(s.ssl as usize, packed);
            SSL_CTX_set_alpn_select_cb(s.context, choose_protocol, std::ptr::null_mut());
        } else {
            SSL_set_alpn_protos(s.ssl, packed.as_ptr(), packed.len() as u32);
        }
    }
    status::SUCCESS
}
pub extern "C" fn ssl_copy_alpn_protocols(context: CFRef, out: *mut CFRef) -> i32 {
    let Some(s) = session(context).filter(|_| !out.is_null()) else { return status::PARAM };
    let list = darwin_cf::cf_array_create_mutable(std::ptr::null(), 0, (&raw const obuntu_abi_darwin::cf_extra::K_CF_TYPE_ARRAY_CALLBACKS).cast());
    let (mut at, mut n) = (std::ptr::null(), 0);
    // SAFETY: the connection's own, and the program's variable.
    unsafe {
        SSL_get0_alpn_selected(s.ssl, &mut at, &mut n);
        if !at.is_null() && n > 0 {
            let name = obuntu_abi_darwin::cf_extra::new_cf_string_from_str(&String::from_utf8_lossy(std::slice::from_raw_parts(at, n as usize)));
            darwin_cf::cf_array_append_value(list, name);
            cf::release(name);
        }
        *out = list;
    }
    status::SUCCESS
}
/// The numbers a server makes its keys from, in the usual form of a file of them.
pub extern "C" fn ssl_set_diffie_hellman_params(context: CFRef, from: *const u8, n: usize) -> i32 {
    let Some(s) = session(context).filter(|_| !from.is_null() && n > 0) else { return status::PARAM };
    // SAFETY: the program's bytes; a key that is read is the connection's from then on.
    unsafe {
        let (mut at, mut key) = (from, std::ptr::null_mut());
        let reader = OSSL_DECODER_CTX_new_for_pkey(&mut key, c"DER".as_ptr(), std::ptr::null(), c"DH".as_ptr(), 0, std::ptr::null_mut(), std::ptr::null());
        let mut left = n;
        let read = !reader.is_null() && OSSL_DECODER_from_data(reader, &mut at, &mut left) == 1 && !key.is_null();
        OSSL_DECODER_CTX_free(reader);
        let used = read && SSL_set0_tmp_dh_pkey(s.ssl, key) == 1;
        ossl::ERR_clear_error();
        if used { status::SUCCESS } else { status::PARAM }
    }
}

pub extern "C" fn ssl_get_buffered_read_size(context: CFRef, buf_size: *mut usize) -> i32 {
    let Some(s) = session(context).filter(|_| !buf_size.is_null()) else { return status::PARAM };
    let pending = unsafe { SSL_pending(s.ssl) };
    unsafe { *buf_size = pending.max(0) as usize };
    status::SUCCESS
}
