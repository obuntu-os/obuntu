use super::*;
use crate::item::{sec_item_add, sec_item_copy_matching, sec_item_delete, sec_item_update};
use crate::{certificate, identity, key, legacy, object, secret, status};
use cf::{array, boolean, data, number, string};
use std::sync::atomic::{AtomicUsize, Ordering};

fn password_query(service: &str, account: &str, extra: &[(&str, CFRef)]) -> CFRef {
    let q = cf::Dict::new();
    q.put("class", string("genp")).put("svce", string(service)).put("acct", string(account));
    for &(k, v) in extra {
        q.put(k, v);
    }
    q.0
}

fn copy(query: CFRef) -> (i32, CFRef) {
    let mut out = std::ptr::null();
    let code = sec_item_copy_matching(query, &mut out);
    cf::release(query);
    (code, out)
}

fn run(call: impl FnOnce(CFRef) -> i32, query: CFRef) -> i32 {
    let code = call(query);
    cf::release(query);
    code
}

fn add(attributes: CFRef) -> i32 {
    run(|q| sec_item_add(q, std::ptr::null_mut()), attributes)
}

fn delete(query: CFRef) -> i32 {
    run(|q| sec_item_delete(q), query)
}

#[test]
fn a_password_is_added_found_updated_and_deleted() {
    keyring();
    let service = "obuntu-test.password";
    assert_eq!(copy(password_query(service, "alice", &[("r_Data", boolean(true))])).0, status::ITEM_NOT_FOUND);
    let item = || password_query(service, "alice", &[("v_Data", data(b"first"))]);
    assert_eq!(add(item()), status::SUCCESS);
    assert_eq!(add(item()), status::DUPLICATE_ITEM);

    let (code, found) = copy(password_query(service, "alice", &[("r_Data", boolean(true))]));
    assert_eq!(code, status::SUCCESS);
    assert_eq!(blob(found), b"first");

    // Attributes, data and a persistent reference together come as one dictionary.
    let wanted = [("r_Data", boolean(true)), ("r_Attributes", boolean(true)), ("r_PersistentRef", boolean(true))];
    let (code, found) = copy(password_query(service, "alice", &wanted));
    assert_eq!(code, status::SUCCESS);
    assert_eq!(text(cf::get(found, "acct")), "alice");
    assert_eq!(text(cf::get(found, "svce")), service);
    assert_eq!(blob(cf::get(found, "v_Data")), b"first");
    assert!(cf::read_date(cf::get(found, "cdat")).is_some_and(|d| d > 7.0e8));
    assert!(cf::get(found, "srvr").is_null(), "unset attributes are absent");
    let persistent = blob(cf::get(found, "v_PersistentRef"));

    let changes = dictionary(&[("v_Data", data(b"second")), ("labl", string("renamed"))]);
    assert_eq!(sec_item_update(password_query(service, "alice", &[]), changes), status::SUCCESS);
    let by_reference = dictionary(&[("v_PersistentRef", data(&persistent)), ("r_Attributes", boolean(true)), ("r_Data", boolean(true))]);
    let (code, found) = copy(by_reference);
    assert_eq!(code, status::SUCCESS);
    assert_eq!(blob(cf::get(found, "v_Data")), b"second");
    assert_eq!(text(cf::get(found, "labl")), "renamed");

    assert_eq!(delete(password_query(service, "alice", &[])), status::SUCCESS);
    assert_eq!(delete(password_query(service, "alice", &[])), status::ITEM_NOT_FOUND);
}

#[test]
fn match_limits_and_constraints_choose_the_results() {
    keyring();
    let service = "obuntu-test.limits";
    for account in ["Bob", "carol"] {
        assert_eq!(add(password_query(service, account, &[("v_Data", data(account.as_bytes()))])), status::SUCCESS);
    }
    let all = || dictionary(&[("class", string("genp")), ("svce", string(service)), ("m_Limit", string("m_LimitAll")), ("r_Attributes", boolean(true))]);
    let (code, found) = copy(all());
    assert_eq!(code, status::SUCCESS);
    let mut accounts: Vec<String> = cf::read_array(found).unwrap().into_iter().map(|d| text(cf::get(d, "acct"))).collect();
    accounts.sort();
    assert_eq!(accounts, ["Bob", "carol"]);

    assert_eq!(copy(password_query(service, "bob", &[("r_Data", boolean(true))])).0, status::ITEM_NOT_FOUND);
    let folded = [("r_Data", boolean(true)), ("m_CaseInsensitive", boolean(true))];
    let (code, found) = copy(password_query(service, "bob", &folded));
    assert_eq!(code, status::SUCCESS);
    assert_eq!(blob(found), b"Bob");
    // A constraint that cannot be honoured is refused rather than ignored.
    assert_eq!(copy(password_query(service, "Bob", &[("m_DiacriticInsensitive", boolean(true))])).0, status::UNIMPLEMENTED);
    // Synchronizable items are only seen when asked for.
    assert_eq!(add(password_query(service, "dave", &[("v_Data", data(b"d")), ("sync", boolean(true))])), status::SUCCESS);
    assert_eq!(copy(password_query(service, "dave", &[])).0, status::ITEM_NOT_FOUND);
    assert_eq!(copy(password_query(service, "dave", &[("sync", string("syna"))])).0, status::SUCCESS);

    assert_eq!(delete(dictionary(&[("class", string("genp")), ("svce", string(service)), ("sync", string("syna"))])), status::SUCCESS);
    assert_eq!(copy(all()).0, status::ITEM_NOT_FOUND);
}

#[test]
fn foundation_dictionaries_work_as_queries() {
    keyring();
    use obuntu_abi_foundation::{collections, strings, values};
    let service = "obuntu-test.foundation";
    let ns = |k: &str, v: *mut std::ffi::c_void| (strings::nsstring_from_str(k), v);
    let base = || vec![ns("class", strings::nsstring_from_str("genp")), ns("svce", strings::nsstring_from_str(service))];
    let mut attributes = base();
    attributes.push(ns("v_Data", values::nsdata_from_bytes(b"from-swift")));
    let attributes = collections::nsdict_from_pairs(attributes);
    assert_eq!(sec_item_add(attributes as CFRef, std::ptr::null_mut()), status::SUCCESS);
    let mut query = base();
    query.push(ns("r_Data", values::nsnumber_bool(true)));
    // The defaults an item gets, and a prompt option that is not an attribute.
    query.push(ns("pdmn", strings::nsstring_from_str("ak")));
    query.push(ns("u_OpPrompt", strings::nsstring_from_str("Sign in")));
    let query = collections::nsdict_from_pairs(query);
    let mut found = std::ptr::null();
    assert_eq!(sec_item_copy_matching(query as CFRef, &mut found), status::SUCCESS);
    assert_eq!(blob(found), b"from-swift");
    assert_eq!(delete(dictionary(&[("class", string("genp")), ("svce", string(service))])), status::SUCCESS);
}

#[test]
fn another_apps_items_stay_out_of_reach() {
    keyring();
    let service = "obuntu-test.other-app";
    let attributes: Vec<(String, String)> = [("obuntu.app", "OTHERTEAM"), ("obuntu.class", "genp"), ("a.svce", "s:obuntu-test.other-app"), ("a.sync", "b:0")]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    let item = secret::create("other", &attributes, b"theirs", true).expect("other app's item");
    let query = dictionary(&[("class", string("genp")), ("svce", string(service)), ("r_Data", boolean(true))]);
    assert_eq!(copy(query).0, status::ITEM_NOT_FOUND);
    let reference = format!("obuntu-item:{}", item.path());
    assert_eq!(copy(dictionary(&[("v_PersistentRef", data(reference.as_bytes())), ("r_Data", boolean(true))])).0, status::ITEM_NOT_FOUND);
    item.delete().expect("cleanup");
}

#[test]
fn access_control_that_needs_the_user_is_refused() {
    keyring();
    let control = crate::access::sec_access_control_create_with_flags(std::ptr::null(), string("aku"), 1, std::ptr::null_mut());
    let secure = password_query("obuntu-test.presence", "a", &[("v_Data", data(b"x")), ("accc", control)]);
    assert_eq!(add(secure), status::UNIMPLEMENTED);
    let enclave = password_query("obuntu-test.presence", "a", &[("v_Data", data(b"x")), ("tkid", string("com.apple.setoken"))]);
    assert_eq!(add(enclave), status::UNIMPLEMENTED);
    assert_eq!(copy(password_query("obuntu-test.presence", "a", &[])).0, status::ITEM_NOT_FOUND);
}

static ADDED: AtomicUsize = AtomicUsize::new(0);
static DELETED: AtomicUsize = AtomicUsize::new(0);

extern "C" fn keychain_event(event: u32, info: *const u8, context: *mut u8) -> i32 {
    assert!(!info.is_null() && context as usize == 0x1234);
    match event {
        3 => ADDED.fetch_add(1, Ordering::SeqCst),
        4 => DELETED.fetch_add(1, Ordering::SeqCst),
        _ => 0,
    };
    0
}

#[test]
fn the_classic_password_calls_use_the_same_items() {
    keyring();
    let (service, account) = (b"obuntu-test.classic", b"erin");
    assert_eq!(legacy::sec_keychain_add_callback(keychain_event as *const () as usize, 1 << 3 | 1 << 4, 0x1234), status::SUCCESS);
    let mut item = std::ptr::null();
    let code = legacy::sec_keychain_add_generic_password(std::ptr::null(), service.len() as u32, service.as_ptr(), 4, account.as_ptr(), 3, b"pw1".as_ptr(), &mut item);
    assert_eq!(code, status::SUCCESS);
    assert!(object::is(item, object::Kind::KeychainItem));

    let find = || {
        let (mut length, mut password, mut item) = (0u32, std::ptr::null_mut(), std::ptr::null());
        let code = legacy::sec_keychain_find_generic_password(std::ptr::null(), service.len() as u32, service.as_ptr(), 4, account.as_ptr(), &mut length, &mut password, &mut item);
        let value = if code == status::SUCCESS { unsafe { std::slice::from_raw_parts(password as *const u8, length as usize) }.to_vec() } else { Vec::new() };
        legacy::sec_keychain_item_free_content(std::ptr::null_mut(), password);
        (code, value, item)
    };
    let (code, value, found) = find();
    assert_eq!((code, value), (status::SUCCESS, b"pw1".to_vec()));
    assert_eq!(legacy::sec_keychain_item_modify(found, std::ptr::null(), 3, b"pw2".as_ptr()), status::SUCCESS);
    assert_eq!(find().1, b"pw2");
    // The same item through SecItem.
    let (code, via_item) = copy(password_query("obuntu-test.classic", "erin", &[("r_Data", boolean(true))]));
    assert_eq!((code, blob(via_item)), (status::SUCCESS, b"pw2".to_vec()));
    assert_eq!(legacy::sec_keychain_item_delete(found), status::SUCCESS);
    assert_eq!(find().0, status::ITEM_NOT_FOUND);
    assert_eq!(legacy::sec_keychain_remove_callback(keychain_event as *const () as usize), status::SUCCESS);
    // Other tests add items while the callback is registered, so the counts are lower bounds.
    assert!(ADDED.load(Ordering::SeqCst) >= 1 && DELETED.load(Ordering::SeqCst) >= 1);
}

#[test]
fn keys_certificates_and_identities_are_stored() {
    keyring();
    let scratch = Scratch::new("identity");
    openssl(&scratch.0, &["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", "key.pem", "-out", "cert.pem", "-days", "2", "-subj", "/CN=Obuntu Test Identity"]);
    let der = openssl(&scratch.0, &["x509", "-in", "cert.pem", "-outform", "DER"]);
    openssl(&scratch.0, &["pkcs12", "-export", "-inkey", "key.pem", "-in", "cert.pem", "-out", "id.p12", "-passout", "pass:sesame"]);
    let p12 = std::fs::read(scratch.path("id.p12")).unwrap();

    let import = |password: &str| {
        let mut items = std::ptr::null();
        let options = dictionary(&[("passphrase", string(password))]);
        (identity::sec_pkcs12_import(data(&p12), options, &mut items), items)
    };
    assert_eq!(import("wrong").0, status::AUTH_FAILED);
    let (code, items) = import("sesame");
    assert_eq!(code, status::SUCCESS);
    let entry = cf::read_array(items).unwrap()[0];
    let imported = cf::get(entry, "identity");
    assert_eq!(text(cf::get(entry, "label")), "Obuntu Test Identity");

    assert_eq!(add(dictionary(&[("v_Ref", cf::retain(imported))])), status::SUCCESS);
    let query = dictionary(&[("class", string("idnt")), ("labl", string("Obuntu Test Identity")), ("r_Ref", boolean(true))]);
    let (code, found) = copy(query);
    assert_eq!(code, status::SUCCESS);
    assert_eq!(certificate::der_of(identity::certificate_of(found).unwrap()).unwrap(), der);
    let private = key::Key::load(identity::key_of(found).unwrap()).unwrap();
    assert!(private.private && private.is_rsa());
    // What the key may do, and its type as a number, select identities.
    let signing = |can: bool| {
        let query = dictionary(&[("class", string("idnt")), ("labl", string("Obuntu Test Identity")), ("sign", boolean(can)), ("type", number(42)), ("r_Ref", boolean(true))]);
        copy(query).0
    };
    assert_eq!((signing(true), signing(false)), (status::SUCCESS, status::ITEM_NOT_FOUND));

    // The preferred identity for a name is remembered.
    let name = string("obuntu-test.example");
    assert!(identity::sec_identity_copy_preferred(name, std::ptr::null(), std::ptr::null()).is_null());
    assert_eq!(identity::sec_identity_set_preferred(found, name, std::ptr::null()), status::SUCCESS);
    let preferred = identity::sec_identity_copy_preferred(name, std::ptr::null(), std::ptr::null());
    assert_eq!(identity::certificate_of(preferred).and_then(certificate::der_of), Some(der.clone()));
    assert_eq!(identity::sec_identity_set_preferred(std::ptr::null(), name, std::ptr::null()), status::SUCCESS);

    assert_eq!(delete(dictionary(&[("class", string("idnt")), ("labl", string("Obuntu Test Identity"))])), status::SUCCESS);
    assert_eq!(copy(dictionary(&[("class", string("cert")), ("labl", string("Obuntu Test Identity"))])).0, status::ITEM_NOT_FOUND);
}

#[test]
fn a_permanent_key_is_found_by_its_tag() {
    keyring();
    let tag = b"com.obuntu.test.permanent";
    let private_attributes = dictionary(&[("perm", boolean(true)), ("atag", data(tag))]);
    let parameters = dictionary(&[("type", string("73")), ("bsiz", number(256)), ("private", private_attributes)]);
    let made = key::sec_key_create_random_key(parameters, std::ptr::null_mut());
    assert!(!made.is_null());
    let query = dictionary(&[("class", string("keys")), ("atag", data(tag)), ("r_Ref", boolean(true))]);
    let (code, found) = copy(cf::retain(query));
    assert_eq!(code, status::SUCCESS);
    let external = |k: CFRef| blob(key::sec_key_copy_external_representation(k, std::ptr::null_mut()));
    assert_eq!(external(found), external(made));
    let (code, raw) = copy(dictionary(&[("class", string("keys")), ("atag", data(tag)), ("r_Data", boolean(true))]));
    assert_eq!((code, blob(raw)), (status::SUCCESS, external(made)));
    assert_eq!(delete(dictionary(&[("class", string("keys")), ("atag", data(tag))])), status::SUCCESS);
    assert_eq!(copy(query).0, status::ITEM_NOT_FOUND);
    let _ = array(&[]);
}

/// The file format the crate wrote before it used the Secret Service.
fn old_store(records: &[(&str, &str, &[u8])], home: &str) -> Vec<u8> {
    use crate::ossl;
    let mut plain = (records.len() as u32).to_le_bytes().to_vec();
    for (service, account, password) in records {
        for part in [service.as_bytes(), account.as_bytes(), password] {
            plain.extend((part.len() as u32).to_le_bytes());
            plain.extend_from_slice(part);
        }
    }
    let key = ossl::sha256(format!("obuntu-mac-aot-keychain-v1:{home}").as_bytes());
    let nonce = [7u8; 12];
    let mut sealed = vec![0; plain.len() + 16];
    let mut tag = [0u8; 16];
    let (mut n, mut last) = (0, 0);
    unsafe {
        let ctx = ossl::Owned::new(ossl::EVP_CIPHER_CTX_new(), ossl::EVP_CIPHER_CTX_free).unwrap();
        assert_eq!(ossl::EVP_CipherInit_ex(ctx.ptr, ossl::EVP_aes_256_gcm(), std::ptr::null_mut(), key.as_ptr(), nonce.as_ptr(), 1), 1);
        assert_eq!(ossl::EVP_CipherUpdate(ctx.ptr, sealed.as_mut_ptr(), &mut n, plain.as_ptr(), plain.len() as i32), 1);
        assert_eq!(ossl::EVP_CipherFinal_ex(ctx.ptr, sealed.as_mut_ptr().add(n as usize), &mut last), 1);
        assert_eq!(ossl::EVP_CIPHER_CTX_ctrl(ctx.ptr, 0x10, 16, tag.as_mut_ptr() as *mut _), 1);
    }
    sealed.truncate((n + last) as usize);
    [&b"OKC1"[..], &nonce, &tag, &sealed].concat()
}

#[test]
fn passwords_from_the_old_file_move_into_the_keyring() {
    keyring();
    let scratch = Scratch::new("old-store");
    let path = scratch.path("keychain.enc");
    let records: [(&str, &str, &[u8]); 1] = [("obuntu-test.old Safe Storage", "Chromium", b"cookie-key")];
    std::fs::write(&path, old_store(&records, "/home/someone")).unwrap();

    // The wrong key leaves the file as it is.
    legacy::import_file(&path, "/home/someone-else");
    assert!(!scratch.path("keychain.enc.imported").exists());
    legacy::import_file(&path, "/home/someone");
    assert!(path.exists() && scratch.path("keychain.enc.imported").exists(), "the old file stays");

    // Listing everything does not claim them.
    let listing = copy(dictionary(&[("class", string("genp")), ("acct", string("Chromium")), ("r_Attributes", boolean(true))]));
    assert_eq!(listing.0, status::ITEM_NOT_FOUND);
    let query = || password_query("obuntu-test.old Safe Storage", "Chromium", &[("r_Data", boolean(true))]);
    for _ in 0..2 {
        let (code, found) = copy(query());
        assert_eq!((code, blob(found)), (status::SUCCESS, b"cookie-key".to_vec()));
    }
    let left = secret::search(&[("obuntu.app".into(), "unclaimed".into()), ("a.svce".into(), "s:obuntu-test.old Safe Storage".into())], true).unwrap();
    assert!(left.is_empty(), "the app that asked now owns it");
    assert_eq!(delete(password_query("obuntu-test.old Safe Storage", "Chromium", &[])), status::SUCCESS);
    // A later start does not bring a deleted password back.
    legacy::import_file(&path, "/home/someone");
    assert_eq!(copy(query()).0, status::ITEM_NOT_FOUND);
}
