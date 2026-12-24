use super::*;
use crate::certificate::{self, sec_certificate_create_with_data};
use crate::trust::{self, RESULT_PROCEED, RESULT_RECOVERABLE_FAILURE, RESULT_UNSPECIFIED};
use crate::{identity, object, status};
use cf::{array, boolean, data, string};
use std::sync::mpsc;

/// A root, an intermediate it signs, and a server certificate for `test.example` under that.
pub struct Authority {
    pub scratch: Scratch,
    pub root: Vec<u8>,
    pub intermediate: Vec<u8>,
    pub leaf: Vec<u8>,
}

pub fn authority() -> Authority {
    let scratch = Scratch::new("ca");
    let dir = &scratch.0;
    let key = |name: &str| openssl(dir, &["ecparam", "-name", "prime256v1", "-genkey", "-noout", "-out", name]);
    for name in ["root.key", "intermediate.key", "leaf.key"] {
        key(name);
    }
    openssl(dir, &["req", "-x509", "-key", "root.key", "-out", "root.pem", "-days", "30", "-subj", "/CN=Obuntu Test Root", "-addext", "keyUsage=critical,keyCertSign,cRLSign"]);
    let sign = |name: &str, subject: &str, issuer: &str, extensions: &str| {
        std::fs::write(dir.join("extensions"), extensions).unwrap();
        openssl(dir, &["req", "-new", "-key", &format!("{name}.key"), "-out", "request", "-subj", subject]);
        openssl(dir, &["x509", "-req", "-in", "request", "-CA", &format!("{issuer}.pem"), "-CAkey", &format!("{issuer}.key"), "-CAcreateserial", "-out", &format!("{name}.pem"), "-days", "20", "-extfile", "extensions"]);
    };
    sign("intermediate", "/CN=Obuntu Test Intermediate", "root", "basicConstraints=critical,CA:TRUE\nkeyUsage=critical,keyCertSign\n");
    sign("leaf", "/C=GB/O=Obuntu/OU=TEAM123456/CN=test.example/emailAddress=dev@test.example", "intermediate", "subjectAltName=DNS:test.example,IP:192.0.2.1\nextendedKeyUsage=serverAuth,codeSigning\n");
    let der = |name: &str| openssl(dir, &["x509", "-in", &format!("{name}.pem"), "-outform", "DER"]);
    let (root, intermediate, leaf) = (der("root"), der("intermediate"), der("leaf"));
    Authority { scratch, root, intermediate, leaf }
}

fn certificate_object(der: &[u8]) -> CFRef {
    let object = sec_certificate_create_with_data(std::ptr::null(), data(der));
    assert!(!object.is_null());
    object
}

fn ssl_trust(a: &Authority, host: &str) -> CFRef {
    let certificates = array(&[certificate_object(&a.leaf), certificate_object(&a.intermediate)]);
    let policy = trust::sec_policy_create_ssl(1, string(host));
    let mut object = std::ptr::null();
    assert_eq!(trust::sec_trust_create_with_certificates(certificates, policy, &mut object), status::SUCCESS);
    object
}

fn evaluate(object: CFRef) -> (u8, isize) {
    let mut error = std::ptr::null();
    let ok = trust::sec_trust_evaluate_with_error(object, &mut error);
    let code = if error.is_null() { 0 } else { obuntu_abi_darwin::cf_extra::cf_error_get_code(error) };
    (ok, code)
}

#[test]
fn a_chain_is_trusted_only_under_its_anchor_and_name() {
    foundation();
    let a = authority();
    let t = ssl_trust(&a, "test.example");
    assert_eq!(evaluate(t), (0, status::NOT_TRUSTED as isize), "an unknown root");

    assert_eq!(trust::sec_trust_set_anchor_certificates(t, array(&[certificate_object(&a.root)])), status::SUCCESS);
    assert_eq!(evaluate(t), (1, 0));
    let mut result = 0;
    assert_eq!(trust::sec_trust_get_trust_result(t, &mut result), status::SUCCESS);
    assert_eq!(result, RESULT_UNSPECIFIED);
    assert_eq!(trust::sec_trust_get_certificate_count(t), 3, "leaf, intermediate, root");
    let top = trust::sec_trust_get_certificate_at_index(t, 2);
    assert_eq!(certificate::der_of(top), Some(a.root.clone()));
    assert!(trust::sec_trust_get_certificate_at_index(t, 3).is_null());

    assert_eq!(trust::sec_trust_set_verify_date(t, cf::date(3.0e9)), status::SUCCESS);
    assert_eq!(evaluate(t), (0, status::CERTIFICATE_EXPIRED as isize));
    assert_eq!(trust::sec_trust_set_options(t, 1), status::SUCCESS);
    assert_eq!(evaluate(t), (1, 0), "expired certificates allowed");
    assert_eq!(trust::sec_trust_set_options(t, 0x10), status::UNIMPLEMENTED, "revocation answers cannot be required");

    let wrong_name = ssl_trust(&a, "other.example");
    trust::sec_trust_set_anchor_certificates(wrong_name, array(&[certificate_object(&a.root)]));
    assert_eq!(evaluate(wrong_name), (0, status::HOSTNAME_MISMATCH as isize));
    let by_address = ssl_trust(&a, "192.0.2.1");
    trust::sec_trust_set_anchor_certificates(by_address, array(&[certificate_object(&a.root)]));
    assert_eq!(evaluate(by_address), (1, 0));

    // A pinned intermediate is anchor enough.
    let pinned = ssl_trust(&a, "test.example");
    trust::sec_trust_set_anchor_certificates(pinned, array(&[certificate_object(&a.intermediate)]));
    assert_eq!(evaluate(pinned), (1, 0));
    // Anchors replace the system's roots until the app asks for them as well.
    trust::sec_trust_set_anchor_certificates(pinned, array(&[]));
    assert_eq!(evaluate(pinned).0, 0);
}

#[test]
fn exceptions_apply_only_to_their_own_certificate() {
    foundation();
    let (a, b) = (authority(), authority());
    let t = ssl_trust(&a, "test.example");
    let other = ssl_trust(&b, "test.example");
    assert_eq!(trust::sec_trust_set_exceptions(t, trust::sec_trust_copy_exceptions(other)), 0);
    assert_eq!(evaluate(t).0, 0, "another certificate's exception changes nothing");
    assert_eq!(trust::sec_trust_set_exceptions(t, data(b"made up")), 0);
    assert_eq!(evaluate(t).0, 0);
    assert_eq!(trust::sec_trust_set_exceptions(t, trust::sec_trust_copy_exceptions(t)), 1);
    let mut result = 0;
    assert_eq!(trust::sec_trust_evaluate(t, &mut result), status::SUCCESS);
    assert_eq!(result, RESULT_PROCEED);
    let mut failure = 0;
    trust::sec_trust_evaluate(other, &mut failure);
    assert_eq!(failure, RESULT_RECOVERABLE_FAILURE);
}

#[test]
fn certificates_describe_themselves() {
    foundation();
    let a = authority();
    let leaf = certificate_object(&a.leaf);
    assert_eq!(object::cf_get_type_id(leaf), certificate::sec_certificate_get_type_id());
    assert!(obuntu_abi_darwin::cf_extra::cf_equal(leaf, certificate_object(&a.leaf)));
    assert!(!obuntu_abi_darwin::cf_extra::cf_equal(leaf, certificate_object(&a.root)));
    assert!(sec_certificate_create_with_data(std::ptr::null(), data(b"not a certificate")).is_null());
    assert_eq!(blob(certificate::sec_certificate_copy_data(leaf)), a.leaf);
    assert_eq!(text(certificate::sec_certificate_copy_subject_summary(leaf)), "test.example");
    assert_eq!(
        blob(certificate::sec_certificate_copy_normalized_issuer_sequence(leaf)),
        blob(certificate::sec_certificate_copy_normalized_subject_sequence(certificate_object(&a.intermediate)))
    );
    let mut emails = std::ptr::null();
    certificate::sec_certificate_copy_email_addresses(leaf, &mut emails);
    assert_eq!(text(cf::read_array(emails).unwrap()[0]), "dev@test.example");

    let values = certificate::sec_certificate_copy_values(leaf, std::ptr::null(), std::ptr::null_mut());
    let section = |oid: &str| cf::read_array(cf::get(cf::get(values, oid), "value")).unwrap();
    let subject: Vec<(String, String)> = section("X509V1SubjectName").into_iter().map(|p| (text(cf::get(p, "label")), text(cf::get(p, "value")))).collect();
    assert!(subject.contains(&("2.5.4.11".into(), "TEAM123456".into())));
    let names: Vec<String> = section("2.5.29.17").into_iter().map(|p| text(cf::get(p, "value"))).collect();
    assert_eq!(names, ["test.example", "192.0.2.1"]);
    let after = cf::read_number(cf::get(cf::get(values, "X509V1ValidityNotAfter"), "value")).unwrap();
    let before = cf::read_number(cf::get(cf::get(values, "X509V1ValidityNotBefore"), "value")).unwrap();
    assert_eq!(after - before, 20 * 86400);
    let only = certificate::sec_certificate_copy_values(leaf, array(&[string("2.5.29.17")]), std::ptr::null_mut());
    assert_eq!(cf::read_dict(only).unwrap().len(), 1);
}

#[test]
fn system_roots_and_trust_settings() {
    foundation();
    let mut anchors = std::ptr::null();
    assert_eq!(trust::sec_trust_copy_anchor_certificates(&mut anchors), status::SUCCESS);
    let roots = cf::read_array(anchors).unwrap();
    assert!(roots.len() > 10);
    let mut settings = std::ptr::null();
    assert_eq!(trust::sec_trust_settings_copy_trust_settings(roots[0], 2, &mut settings), status::SUCCESS);
    assert!(cf::read_array(settings).unwrap().is_empty());
    assert_eq!(trust::sec_trust_settings_copy_certificates(0, &mut settings), status::NO_TRUST_SETTINGS);
    let private = certificate_object(&authority().root);
    assert_eq!(trust::sec_trust_settings_copy_trust_settings(private, 2, &mut settings), status::ITEM_NOT_FOUND);
    // A system root is trusted without anchors.
    let mut object = std::ptr::null();
    let now_valid = roots.iter().copied().find(|&r| {
        trust::sec_trust_create_with_certificates(r, trust::sec_policy_create_basic_x509(), &mut object);
        evaluate(object).0 == 1
    });
    assert!(now_valid.is_some());
}

/// An Apple global block whose invoke reports to a channel.
#[repr(C)]
struct Block {
    isa: *const u8,
    flags: i32,
    reserved: i32,
    invoke: extern "C" fn(*const Block, CFRef, u8, CFRef),
    descriptor: *const [usize; 2],
    sender: *const mpsc::Sender<(u8, bool)>,
}

extern "C" fn evaluated(block: *const Block, trust: CFRef, ok: u8, error: CFRef) {
    assert!(object::is(trust, object::Kind::Trust));
    let sender = unsafe { &*(*block).sender };
    sender.send((ok, error.is_null())).unwrap();
}

#[test]
fn asynchronous_evaluation_calls_the_block_on_the_queue() {
    foundation();
    let a = authority();
    let t = ssl_trust(&a, "test.example");
    trust::sec_trust_set_anchor_certificates(t, array(&[certificate_object(&a.root)]));
    let (sender, receiver) = mpsc::channel();
    let descriptor: &'static [usize; 2] = Box::leak(Box::new([0, std::mem::size_of::<Block>()]));
    // BLOCK_IS_GLOBAL, so copying returns the block itself; like any global block it lives
    // for the whole program.
    let sender = Box::leak(Box::new(sender));
    let block: &'static Block =
        Box::leak(Box::new(Block { isa: std::ptr::null(), flags: 1 << 28, reserved: 0, invoke: evaluated, descriptor, sender }));
    let queue = obuntu_abi_darwin::sync::dispatch_queue_create(c"obuntu.test.trust".as_ptr(), std::ptr::null());
    let code = trust::sec_trust_evaluate_async_with_error(t, queue, block as *const Block as *const _);
    assert_eq!(code, status::SUCCESS);
    assert_eq!(receiver.recv_timeout(std::time::Duration::from_secs(60)), Ok((1, true)));
}

#[test]
fn pem_and_pkcs12_import_without_a_keychain() {
    foundation();
    let a = authority();
    let pem = [std::fs::read(a.scratch.path("leaf.pem")).unwrap(), std::fs::read(a.scratch.path("leaf.key")).unwrap()].concat();
    let (mut kind, mut items) = (0, std::ptr::null());
    let code = identity::sec_item_import(data(&pem), std::ptr::null(), std::ptr::null_mut(), &mut kind, 0, std::ptr::null(), std::ptr::null(), &mut items);
    assert_eq!((code, kind), (status::SUCCESS, 5), "a certificate and a key");
    let items = cf::read_array(items).unwrap();
    assert_eq!(certificate::der_of(items[0]), Some(a.leaf.clone()));
    let private = crate::key::Key::load(items[1]).unwrap();
    assert_eq!(private.public_der(), certificate::parse(items[0]).map(|x| certificate::info(&x).public_key));
    let nothing = identity::sec_item_import(data(b"nothing"), std::ptr::null(), std::ptr::null_mut(), &mut kind, 0, std::ptr::null(), std::ptr::null(), std::ptr::null_mut());
    assert_eq!(nothing, status::DECODE);

    openssl(&a.scratch.0, &["pkcs12", "-export", "-inkey", "leaf.key", "-in", "leaf.pem", "-certfile", "intermediate.pem", "-out", "id.p12", "-passout", "pass:x"]);
    let parsed = identity::parse_pkcs12(&std::fs::read(a.scratch.path("id.p12")).unwrap(), "x").unwrap();
    assert_eq!((parsed.certificate, parsed.others), (a.leaf.clone(), vec![a.intermediate.clone()]));
    let _ = boolean(true);
}
