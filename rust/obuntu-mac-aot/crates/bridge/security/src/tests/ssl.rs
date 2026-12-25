//! SecureTransport: a client and a server joined by two in-memory pipes.

use super::trust::{authority, Authority};
use super::*;
use crate::{certificate, identity, key::Key, object, ssl, status, trust};
use cf::array;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

type Pipe = Arc<Mutex<VecDeque<u8>>>;

struct End {
    incoming: Pipe,
    outgoing: Pipe,
}

extern "C" fn read(end: *const End, data: *mut u8, length: *mut usize) -> i32 {
    let (end, wanted) = unsafe { (&*end, *length) };
    let mut pipe = end.incoming.lock().unwrap();
    let n = wanted.min(pipe.len());
    for (i, byte) in pipe.drain(..n).enumerate() {
        unsafe { *data.add(i) = byte };
    }
    unsafe { *length = n };
    if n < wanted { ssl::WOULD_BLOCK } else { 0 }
}

extern "C" fn write(end: *const End, data: *const u8, length: *mut usize) -> i32 {
    let end = unsafe { &*end };
    end.outgoing.lock().unwrap().extend(unsafe { std::slice::from_raw_parts(data, *length) });
    0
}

fn ends() -> (Box<End>, Box<End>) {
    let (a, b): (Pipe, Pipe) = Default::default();
    (Box::new(End { incoming: a.clone(), outgoing: b.clone() }), Box::new(End { incoming: b, outgoing: a }))
}

fn context(side: i32, end: &End) -> CFRef {
    let context = ssl::ssl_create_context(std::ptr::null(), side, 0);
    assert!(!context.is_null());
    let code = ssl::ssl_set_io_funcs(context, read as *const () as usize, write as *const () as usize);
    assert_eq!(code, status::SUCCESS);
    assert_eq!(ssl::ssl_set_connection(context, end as *const End as usize), status::SUCCESS);
    context
}

fn server(a: &Authority, end: &End) -> CFRef {
    let context = context(0, end);
    let leaf = certificate::object(&a.leaf).unwrap();
    let pem = std::fs::read(a.scratch.path("leaf.key")).unwrap();
    let mut items = std::ptr::null();
    let code = identity::sec_item_import(cf::data(&pem), std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut(), 0, std::ptr::null(), std::ptr::null(), &mut items);
    assert_eq!(code, status::SUCCESS);
    let private = cf::read_array(items).unwrap()[0];
    assert!(Key::load(private).unwrap().private);
    let chain = array(&[identity::object(leaf, private), certificate::object(&a.intermediate).unwrap()]);
    assert_eq!(ssl::ssl_set_certificate(context, chain), status::SUCCESS);
    context
}

/// Takes both handshakes as far as they go; returns the last results.
fn handshake(client: CFRef, server: CFRef) -> (i32, i32) {
    let mut results = (ssl::WOULD_BLOCK, ssl::WOULD_BLOCK);
    for _ in 0..10 {
        if results.0 == ssl::WOULD_BLOCK {
            results.0 = ssl::ssl_handshake(client);
        }
        if results.1 == ssl::WOULD_BLOCK {
            results.1 = ssl::ssl_handshake(server);
        }
    }
    results
}

fn send(from: CFRef, to: CFRef, message: &[u8]) {
    let mut n = 0;
    assert_eq!(ssl::ssl_write(from, message.as_ptr(), message.len(), &mut n), status::SUCCESS);
    assert_eq!(n, message.len());
    let mut buffer = [0u8; 256];
    assert_eq!(ssl::ssl_read(to, buffer.as_mut_ptr(), buffer.len(), &mut n), status::SUCCESS);
    assert_eq!(&buffer[..n], message);
}

#[test]
fn an_unknown_root_is_refused_by_default() {
    foundation();
    let a = authority();
    let (client_end, server_end) = ends();
    let client = context(1, &client_end);
    let server = server(&a, &server_end);
    ssl::ssl_set_peer_domain_name(client, b"test.example".as_ptr(), 12);
    let (client_result, _) = handshake(client, server);
    assert_eq!(client_result, ssl::UNKNOWN_ROOT);
    let mut n = 0;
    assert_ne!(ssl::ssl_write(client, b"secret".as_ptr(), 6, &mut n), status::SUCCESS, "nothing is sent to it");
    cf::release(client);
    cf::release(server);
}

#[test]
fn the_app_can_decide_on_the_peer_and_then_talk() {
    foundation();
    let a = authority();
    let (client_end, server_end) = ends();
    let client = context(1, &client_end);
    let server = server(&a, &server_end);
    assert_eq!(object::cf_get_type_id(client), ssl::ssl_context_get_type_id());
    assert_eq!(ssl::ssl_set_session_option(client, 0, 1), status::SUCCESS);
    assert_eq!(ssl::ssl_set_session_option(client, 6, 1), status::UNIMPLEMENTED);
    ssl::ssl_set_peer_domain_name(client, b"test.example".as_ptr(), 12);
    assert_eq!(ssl::ssl_set_protocol_version_min(client, 8), status::SUCCESS);
    assert_eq!(ssl::ssl_set_protocol_version_min(client, 2), status::PARAM, "SSL 3 is not offered");

    let (client_result, _) = handshake(client, server);
    assert_eq!(client_result, ssl::PEER_AUTH_COMPLETED);
    let mut object = std::ptr::null();
    assert_eq!(ssl::ssl_copy_peer_trust(client, &mut object), status::SUCCESS);
    assert_eq!(trust::sec_trust_get_certificate_count(object), 2, "leaf and intermediate");
    trust::sec_trust_set_anchor_certificates(object, array(&[certificate::object(&a.root).unwrap()]));
    assert_eq!(trust::sec_trust_evaluate_with_error(object, std::ptr::null_mut()), 1);

    assert_eq!(ssl::ssl_handshake(client), status::SUCCESS);
    assert_eq!(handshake(client, server), (status::SUCCESS, status::SUCCESS));
    let (mut state, mut protocol) = (0, 0);
    ssl::ssl_get_session_state(client, &mut state);
    ssl::ssl_get_negotiated_protocol_version(client, &mut protocol);
    assert_eq!((state, protocol), (ssl::CONNECTED, 10), "TLS 1.3");
    send(client, server, b"ping");
    send(server, client, b"pong");

    let mut n = 0;
    let mut buffer = [0u8; 8];
    assert_eq!(ssl::ssl_read(server, buffer.as_mut_ptr(), 8, &mut n), ssl::WOULD_BLOCK);
    assert_eq!(ssl::ssl_close(client), status::SUCCESS);
    assert_eq!(ssl::ssl_read(server, buffer.as_mut_ptr(), 8, &mut n), ssl::CLOSED_GRACEFUL);
    cf::release(client);
    cf::release(server);
}

#[test]
fn both_ends_agree_on_a_cipher_and_a_protocol() {
    foundation();
    let a = authority();
    let (client_end, server_end) = ends();
    let client = context(1, &client_end);
    let server = server(&a, &server_end);
    ssl::ssl_set_session_option(client, 0, 1);
    let mut n = 0;
    assert_eq!(ssl::ssl_get_number_supported_ciphers(client, &mut n), status::SUCCESS);
    let mut all = vec![0u32; n];
    assert_eq!(ssl::ssl_get_supported_ciphers(client, all.as_mut_ptr().cast(), &mut n), status::SUCCESS);
    const ECDHE_RSA_AES_256_GCM: u32 = 0xc030;
    assert!(all.contains(&ECDHE_RSA_AES_256_GCM) && all.contains(&0x1301), "{all:x?}");
    let one = [0x1303u32];
    assert_eq!(ssl::ssl_set_enabled_ciphers(client, one.as_ptr().cast(), 1), status::SUCCESS);
    assert_ne!(ssl::ssl_set_enabled_ciphers(client, [0xfeedu32].as_ptr().cast(), 1), status::SUCCESS);
    let names = |all: &[&str]| array(&all.iter().map(|n| cf::string(n) as CFRef).collect::<Vec<_>>());
    assert_eq!(ssl::ssl_set_alpn_protocols(client, names(&["http/1.1", "h2"])), status::SUCCESS);
    assert_eq!(ssl::ssl_set_alpn_protocols(server, names(&["h2", "http/1.1"])), status::SUCCESS);
    assert_eq!(handshake(client, server).0, ssl::PEER_AUTH_COMPLETED);
    assert_eq!(ssl::ssl_handshake(client), status::SUCCESS);
    let mut cipher = 0u32;
    assert_eq!(ssl::ssl_get_negotiated_cipher(client, (&raw mut cipher).cast()), status::SUCCESS);
    assert_eq!(cipher, 0x1303);
    let mut chosen = std::ptr::null();
    assert_eq!(ssl::ssl_copy_alpn_protocols(client, &mut chosen), status::SUCCESS);
    let first = obuntu_abi_darwin::cf::cf_array_get_value_at_index(chosen, 0);
    assert_eq!(obuntu_abi_darwin::cf_extra::cf_string_to_rust(first).as_deref(), Some("h2"), "what the server likes best");
    cf::release(client);
    cf::release(server);
}
