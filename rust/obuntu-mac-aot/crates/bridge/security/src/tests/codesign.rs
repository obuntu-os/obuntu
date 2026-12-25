use super::trust::{authority, Authority};
use super::*;
use crate::algorithm::Hash;
use crate::codesign::signature::{self, CodeInfo};
use crate::codesign::{code, requirement};
use crate::{object, ossl, status};
use cf::{array, string};
use std::path::{Path, PathBuf};

const IDENTIFIER: &str = "com.obuntu.test.app";
const TEAM: &str = "TEAM123456";
const ENTITLEMENTS: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?><plist version=\"1.0\"><dict><key>com.apple.security.network.client</key><true/><key>keychain-access-groups</key><array><string>TEAM123456.shared</string></array></dict></plist>";

fn be(v: u32) -> [u8; 4] {
    v.to_be_bytes()
}

fn blob_of(magic: u32, content: &[u8]) -> Vec<u8> {
    [&be(magic)[..], &be(content.len() as u32 + 8), content].concat()
}

/// A code directory over `code` with the given special slot hashes (slot 1 first).
fn directory(code: &[u8], special: &[[u8; 32]], adhoc: bool) -> Vec<u8> {
    const PAGE: usize = 4096;
    const HEADER: usize = 88;
    let identifier = [IDENTIFIER.as_bytes(), b"\0"].concat();
    let team = [TEAM.as_bytes(), b"\0"].concat();
    let hashes_at = HEADER + identifier.len() + team.len() + special.len() * 32;
    let pages: Vec<Vec<u8>> = code.chunks(PAGE).map(|p| Hash::Sha256.digest(p)).collect();
    let length = hashes_at + pages.len() * 32;
    let mut out = Vec::new();
    for word in [0xfade0c02, length as u32, 0x20400, if adhoc { 2 } else { 0x10000 }, hashes_at as u32, HEADER as u32, special.len() as u32, pages.len() as u32, code.len() as u32] {
        out.extend(be(word));
    }
    out.extend([32, 2, 0, 12]); // hash size, SHA-256, platform, page size 2^12
    out.extend(be(0)); // spare2
    out.extend(be(0)); // scatter offset
    out.extend(be((HEADER + identifier.len()) as u32));
    out.resize(HEADER, 0);
    out.extend(identifier);
    out.extend(team);
    for hash in special.iter().rev() {
        out.extend(hash);
    }
    out.extend(pages.concat());
    assert_eq!(out.len(), length);
    out
}

/// A CMS signature of `content` by the authority's leaf, as `codesign` would add.
fn cms(a: &Authority, content: &[u8]) -> Vec<u8> {
    std::fs::write(a.scratch.path("content"), content).unwrap();
    let chain = [std::fs::read(a.scratch.path("intermediate.pem")).unwrap(), std::fs::read(a.scratch.path("root.pem")).unwrap()].concat();
    std::fs::write(a.scratch.path("chain.pem"), chain).unwrap();
    openssl(&a.scratch.0, &["cms", "-sign", "-binary", "-in", "content", "-signer", "leaf.pem", "-inkey", "leaf.key", "-certfile", "chain.pem", "-outform", "DER", "-out", "signature", "-md", "sha256"]);
    std::fs::read(a.scratch.path("signature")).unwrap()
}

/// An x86_64 executable with an embedded signature, sealing the given bundle files.
fn executable(signer: Option<&Authority>, info: &[u8], resources: &[u8]) -> Vec<u8> {
    const SIGNATURE_AT: usize = 3 * 4096;
    let mut code = Vec::new();
    for word in [0xfeedfacfu32, 0x0100_0007, 3, 2, 1, 16, 0, 0, 0x1d, 16, SIGNATURE_AT as u32, 0] {
        code.extend(word.to_le_bytes());
    }
    code.extend((0..SIGNATURE_AT - code.len()).map(|i| (i % 251) as u8));

    let designated = requirement::encode(&requirement::parse(&format!("identifier \"{IDENTIFIER}\"")).unwrap()).unwrap();
    let requirements = blob_of(0xfade0c01, &[&be(1)[..], &be(3), &be(20), &designated].concat());
    let entitlements = blob_of(0xfade7171, ENTITLEMENTS.as_bytes());
    let digest = |d: &[u8]| ossl::sha256(d);
    let special = [digest(info), digest(&requirements), digest(resources), [0; 32], digest(&entitlements)];

    // The size of the signature is patched into the load command before hashing.
    let build = |code: &[u8]| {
        let directory = directory(code, &special, signer.is_none());
        let signature = signer.map(|a| cms(a, &directory));
        let mut blobs = vec![(0u32, directory), (2, requirements.clone()), (5, entitlements.clone())];
        blobs.push((0x10000, blob_of(0xfade0b01, signature.as_deref().unwrap_or_default())));
        let mut index = Vec::new();
        let mut body = Vec::new();
        let start = 12 + blobs.len() * 8;
        for (slot, blob) in &blobs {
            index.extend(be(*slot));
            index.extend(be((start + body.len()) as u32));
            body.extend(blob);
        }
        let content = [&be(blobs.len() as u32)[..], &index, &body].concat();
        blob_of(0xfade0cc0, &content)
    };
    // Signature lengths vary by a few bytes, so leave room and state the room.
    let room = build(&code).len() + 16;
    code[44..48].copy_from_slice(&(room as u32).to_le_bytes());
    let mut signature = build(&code);
    assert!(signature.len() <= room);
    signature.resize(room, 0);
    code.extend(signature);
    code
}

fn info_plist() -> Vec<u8> {
    format!("<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>CFBundleExecutable</key><string>Test</string><key>CFBundleIdentifier</key><string>{IDENTIFIER}</string><key>CFBundleShortVersionString</key><string>1.10.2</string></dict></plist>").into_bytes()
}

/// `Test.app` with one sealed resource.
fn bundle(scratch: &Scratch, signer: Option<&Authority>) -> PathBuf {
    let app = scratch.path("Test.app");
    let contents = app.join("Contents");
    for dir in ["MacOS", "Resources", "_CodeSignature"] {
        std::fs::create_dir_all(contents.join(dir)).unwrap();
    }
    let resource = b"sealed words";
    std::fs::write(contents.join("Resources/words.txt"), resource).unwrap();
    let hash = base64(&ossl::sha256(resource));
    let resources = format!("<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>files2</key><dict><key>Resources/words.txt</key><dict><key>hash2</key><data>{hash}</data></dict></dict></dict></plist>").into_bytes();
    std::fs::write(contents.join("_CodeSignature/CodeResources"), &resources).unwrap();
    std::fs::write(contents.join("Info.plist"), info_plist()).unwrap();
    std::fs::write(contents.join("MacOS/Test"), executable(signer, &info_plist(), &resources)).unwrap();
    app
}

fn base64(data: &[u8]) -> String {
    let scratch = Scratch::new("base64");
    std::fs::write(scratch.path("data"), data).unwrap();
    String::from_utf8(openssl(&scratch.0, &["base64", "-A", "-in", "data"])).unwrap()
}

fn verify(app: &Path, a: &Authority) -> Result<CodeInfo, i32> {
    signature::verify(app, &[ossl::sha256(&a.root)], 0)
}

fn change(path: &Path, edit: impl FnOnce(&mut Vec<u8>)) {
    let mut data = std::fs::read(path).unwrap();
    edit(&mut data);
    std::fs::write(path, data).unwrap();
}

#[test]
fn a_signed_bundle_verifies_and_changes_are_caught() {
    let a = authority();
    let scratch = Scratch::new("signed");
    let app = bundle(&scratch, Some(&a));
    let info = verify(&app, &a).expect("an intact bundle");
    assert_eq!((info.identifier.as_str(), info.team.as_deref()), (IDENTIFIER, Some(TEAM)));
    assert_eq!(info.certificates, [a.leaf.clone(), a.intermediate.clone(), a.root.clone()]);
    assert!(info.trusted_anchor && !info.apple_anchored);
    // Named by the executable, it is the same code.
    assert!(verify(&app.join("Contents/MacOS/Test"), &a).is_ok());
    assert_eq!(signature::verify(&app, &[signature::APPLE_ROOT], 0).err(), Some(status::NOT_TRUSTED));

    let executable = app.join("Contents/MacOS/Test");
    let original = std::fs::read(&executable).unwrap();
    change(&executable, |d| d[5000] ^= 1);
    assert_eq!(verify(&app, &a).err(), Some(status::CS_SIGNATURE_FAILED), "a changed code page");
    // The entitlements are sealed too.
    let needle = b"network.client";
    change(&executable, |d| {
        d.clone_from(&original);
        let at = d.windows(needle.len()).position(|w| w == needle).unwrap();
        d[at] = b'N';
    });
    assert_eq!(verify(&app, &a).err(), Some(status::CS_SIGNATURE_FAILED), "changed entitlements");
    std::fs::write(&executable, &original).unwrap();

    let info_path = app.join("Contents/Info.plist");
    change(&info_path, |d| d.push(b' '));
    assert_eq!(verify(&app, &a).err(), Some(status::CS_SIGNATURE_FAILED), "a changed Info.plist");
    std::fs::write(&info_path, info_plist()).unwrap();

    let words = app.join("Contents/Resources/words.txt");
    change(&words, |d| d[0] = b'S');
    assert_eq!(verify(&app, &a).err(), Some(status::CS_BAD_RESOURCE), "a changed resource");
    std::fs::write(&words, b"sealed words").unwrap();
    std::fs::write(app.join("Contents/Resources/extra.sh"), b"#!/bin/sh").unwrap();
    assert_eq!(verify(&app, &a).err(), Some(status::CS_BAD_RESOURCE), "an added resource");
    std::fs::remove_file(app.join("Contents/Resources/extra.sh")).unwrap();
    std::fs::remove_file(&words).unwrap();
    assert_eq!(verify(&app, &a).err(), Some(status::CS_BAD_RESOURCE), "a missing resource");
}

#[test]
fn a_signature_must_cover_the_directory_it_comes_with() {
    let a = authority();
    let scratch = Scratch::new("swapped");
    let app = bundle(&scratch, Some(&a));
    // Changing the identifier in the directory breaks the CMS signature.
    change(&app.join("Contents/MacOS/Test"), |d| {
        let at = d.windows(IDENTIFIER.len()).rposition(|w| w == IDENTIFIER.as_bytes()).unwrap();
        d[at] = b'C';
    });
    assert_eq!(verify(&app, &a).err(), Some(status::CS_SIGNATURE_FAILED));

    let adhoc = Scratch::new("adhoc");
    let app = bundle(&adhoc, None);
    let info = verify(&app, &a).expect("ad-hoc code verifies by its hashes");
    assert!(info.certificates.is_empty() && !info.trusted_anchor);
    assert_eq!(info.flags, signature::FLAG_ADHOC);

    let unsigned = adhoc.path("unsigned");
    std::fs::write(&unsigned, {
        let mut header: Vec<u8> = [0xfeedfacfu32, 0x0100_0007, 3, 2, 0, 0, 0, 0].iter().flat_map(|w| w.to_le_bytes()).collect();
        header.resize(4096, 0);
        header
    })
    .unwrap();
    assert_eq!(verify(&unsigned, &a).err(), Some(status::CS_UNSIGNED));
}

#[test]
fn requirements_are_evaluated_against_the_signature() {
    let a = authority();
    let scratch = Scratch::new("requirements");
    let info = verify(&bundle(&scratch, Some(&a)), &a).unwrap();
    let holds = |text: &str| {
        let expr = requirement::parse(text).unwrap_or_else(|| panic!("did not parse: {text}"));
        // The binary and text forms say the same thing.
        let binary = requirement::encode(&expr).expect("encodable");
        assert_eq!(requirement::decode(&binary).as_ref(), Some(&expr), "{text}");
        assert_eq!(requirement::parse(&requirement::text(&expr)).as_ref(), Some(&expr), "{text}");
        requirement::evaluate(&expr, &info)
    };
    let root = Hash::Sha1.digest(&a.root).iter().map(|b| format!("{b:02x}")).collect::<String>();
    for text in [
        &format!("identifier \"{IDENTIFIER}\" and certificate leaf[subject.OU] = {TEAM}"),
        "designated => anchor apple generic or certificate leaf[subject.CN] = \"test.example\"",
        &format!("anchor = H\"{root}\" and anchor trusted"),
        "certificate 1[subject.CN] = *\"Intermediate\" and certificate root[subject.CN] = *Test*",
        "certificate leaf[field.2.5.29.37] exists and !(certificate leaf[field.1.2.840.113635.100.6.1.13] exists)",
        "entitlement[\"com.apple.security.network.client\"] and entitlement[\"keychain-access-groups\"] = *shared*",
        "info[CFBundleShortVersionString] >= \"1.9\" and info[CFBundleShortVersionString] < \"1.11\"",
    ] {
        assert_eq!(holds(text), Ok(true), "{text}");
    }
    for text in [
        "identifier \"com.other.app\"",
        "anchor apple",
        "anchor apple generic",
        "certificate leaf[subject.OU] = \"OTHERTEAM1\"",
        "entitlement[\"com.apple.security.device.camera\"]",
        "info[CFBundleShortVersionString] < \"1.9\"",
        "never",
    ] {
        assert_eq!(holds(text), Ok(false), "{text}");
    }
    assert_eq!(holds("certificate leaf[subject.SERIALNUMBER] = 1"), Err(requirement::Unsupported));
    assert_eq!(holds("certificate leaf[subject.SERIALNUMBER] = 1 or always"), Ok(true));
    for text in ["", "identifier", "anchor apple and", "info[x] = \"unterminated", "nonsense", "true false"] {
        assert!(requirement::parse(text).is_none(), "{text:?} should not parse");
    }
    assert!(requirement::decode(&[0xfa, 0xde, 0x0c, 0x00, 0, 0, 0, 16, 0, 0, 0, 1, 0, 0, 0, 21]).is_none());
}

#[test]
fn the_sec_code_calls() {
    foundation();
    let a = authority();
    let scratch = Scratch::new("sec-code");
    let app = bundle(&scratch, Some(&a));
    *code::tests::EXTRA_ANCHOR.lock().unwrap() = Some(ossl::sha256(&a.root));

    let mut object_out = std::ptr::null();
    let url = cf::url(&app.to_string_lossy());
    assert_eq!(code::sec_static_code_create_with_path(url, 0, &mut object_out), status::SUCCESS);
    let code_ref = object_out;
    assert_eq!(object::cf_get_type_id(code_ref), code::sec_static_code_get_type_id());

    let requirement_from = |text: &str| {
        let mut out = std::ptr::null();
        assert_eq!(code::sec_requirement_create_with_string(string(text), 0, &mut out), status::SUCCESS);
        out
    };
    assert_eq!(code::sec_code_check_validity(code_ref, 0, std::ptr::null()), status::SUCCESS);
    assert_eq!(code::sec_code_check_validity(code_ref, 0, requirement_from(&format!("identifier {IDENTIFIER}"))), status::SUCCESS);
    let mut error = std::ptr::null();
    let code_status = code::sec_code_check_validity_with_errors(code_ref, 0, requirement_from("anchor apple"), &mut error);
    assert_eq!(code_status, status::CS_REQ_FAILED);
    assert_eq!(obuntu_abi_darwin::cf_extra::cf_error_get_code(error), status::CS_REQ_FAILED as isize);
    assert_eq!(code::sec_requirement_create_with_string(string("identifier"), 0, &mut object_out), status::CS_REQ_INVALID);
    assert!(object_out.is_null());

    let mut info = std::ptr::null();
    assert_eq!(code::sec_code_copy_signing_information(code_ref, 1 << 1, &mut info), status::SUCCESS);
    assert_eq!(text(cf::get(info, "identifier")), IDENTIFIER);
    assert_eq!(text(cf::get(info, "teamid")), TEAM);
    assert_eq!(cf::read_array(cf::get(info, "certificates")).unwrap().len(), 3);
    assert_eq!(blob(cf::get(info, "unique")).len(), 20);
    assert!(cf::read_bool(cf::get(cf::get(info, "entitlements-dict"), "com.apple.security.network.client")));
    assert_eq!(text(cf::get(cf::get(info, "info-plist"), "CFBundleIdentifier")), IDENTIFIER);

    let mut designated = std::ptr::null();
    assert_eq!(code::sec_code_copy_designated_requirement(code_ref, 0, &mut designated), status::SUCCESS);
    let mut shown = std::ptr::null();
    assert_eq!(code::sec_requirement_copy_string(designated, 0, &mut shown), status::SUCCESS);
    assert_eq!(text(shown), format!("identifier \"{IDENTIFIER}\""));

    let task = code::task(&app.join("Contents/MacOS/Test"));
    assert_eq!(text(code::sec_task_copy_signing_identifier(task, std::ptr::null_mut())), IDENTIFIER);
    assert_eq!(code::sec_task_get_code_sign_status(task), 1 | 0x10000);
    let value = code::sec_task_copy_value_for_entitlement(task, string("com.apple.security.network.client"), std::ptr::null_mut());
    assert!(cf::read_bool(value));
    assert!(code::sec_task_copy_value_for_entitlement(task, string("missing"), std::ptr::null_mut()).is_null());
    let several = code::sec_task_copy_values_for_entitlements(task, array(&[string("keychain-access-groups"), string("missing")]), std::ptr::null_mut());
    assert_eq!(cf::read_dict(several).unwrap().len(), 1);

    // A tampered bundle: not valid, no entitlements vouched for.
    change(&app.join("Contents/MacOS/Test"), |d| d[5000] ^= 1);
    assert_eq!(code::sec_code_check_validity(code_ref, 0, std::ptr::null()), status::CS_SIGNATURE_FAILED);
    assert_eq!(code::sec_task_get_code_sign_status(task), 0);
    assert!(code::sec_task_copy_value_for_entitlement(task, string("com.apple.security.network.client"), &mut error).is_null());
    assert_eq!(obuntu_abi_darwin::cf_extra::cf_error_get_code(error), status::CS_SIGNATURE_FAILED as isize);
    *code::tests::EXTRA_ANCHOR.lock().unwrap() = None;

    // This test program is not signed Mac code.
    let mut own = std::ptr::null();
    assert_eq!(code::sec_code_copy_self(0, &mut own), status::SUCCESS);
    assert_ne!(code::sec_code_check_validity(own, 0, std::ptr::null()), status::SUCCESS);
}
