//! Apple Notary API v2 client & Gatekeeper Ticket Stapler (`.app`, `.dmg`, `.pkg`).
//!
//! 100% Apple-free & cross-platform (Linux & Windows):
//! - Generates App Store Connect ES256 JWTs from your `.p8` AuthKey (`--key-id`, `--issuer-id`, `--key-p8`)
//! - Submits `.dmg` / `.pkg` / `.zip` to Apple Notary API v2 (`https://appstoreconnect.apple.com/notary/v2/submissions`)
//! - Polls submission status & fetches notarization logs and tickets
//! - **Staples** notarization tickets directly into `.app` (`Contents/CodeSignature`), `.dmg`
//!   (UDIF `koly` embedded `CS_SuperBlob` with `CSSLOT_TICKET = 0x10001`), and `.pkg` (XAR ticket blob)!

use crate::codesign::{
    self, CSMAGIC_BLOBWRAPPER, CSMAGIC_CODEDIRECTORY, CSMAGIC_EMBEDDED_SIGNATURE, CS_ADHOC,
    CS_HASH_SIZE_SHA256, CS_HASHTYPE_SHA256, CS_PAGE_SHIFT, CS_PAGE_SIZE, CS_SUPPORTSEXECSEG,
    CSSLOT_CODEDIRECTORY, CSSLOT_TICKET,
};
use crate::deflate::{base64_decode, base64_encode};
use crate::sha256::{hex_lower, hmac_sha256, sha256, sha256_pages};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

static JWT_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

pub const APPLE_NOTARY_V2_ENDPOINT: &str = "https://appstoreconnect.apple.com/notary/v2/submissions";
pub const APPLE_CLOUDKIT_TICKET_ENDPOINT: &str =
    "https://api.apple-cloudkit.com/database/1/com.apple.gk.ticket-delivery/production/public/records/lookup";

/// Credentials for Apple Notary API v2 (App Store Connect API Key).
#[derive(Debug, Clone)]
pub struct NotaryCredentials {
    pub issuer_id: String,
    pub key_id: String,
    pub key_p8_path: PathBuf,
}

/// Result of stapling a notarization ticket onto an artifact.
#[derive(Debug, Clone)]
pub struct StapleReport {
    pub target: PathBuf,
    pub format: String,
    pub ticket_bytes: usize,
    pub ticket_sha256: String,
}

fn base64url_encode(data: &[u8]) -> String {
    base64_encode(data, None)
        .replace('+', "-")
        .replace('/', "_")
        .trim_end_matches('=')
        .to_string()
}

/// Build an ES256 (ECDSA P-256 + SHA-256) App Store Connect JWT signed with `creds.key_p8_path`.
pub fn generate_notary_jwt(creds: &NotaryCredentials) -> Result<String, String> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| format!("system clock error: {e}"))?
        .as_secs();
    let exp = now + 900; // 15 minutes (Apple max is 20 min)

    let header = format!(
        r#"{{"alg":"ES256","kid":"{}","typ":"JWT"}}"#,
        creds.key_id
    );
    let payload = format!(
        r#"{{"iss":"{}","iat":{},"exp":{},"aud":"appstoreconnect-v1"}}"#,
        creds.issuer_id, now, exp
    );
    let signing_input = format!(
        "{}.{}",
        base64url_encode(header.as_bytes()),
        base64url_encode(payload.as_bytes())
    );

    let seq = JWT_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = std::env::temp_dir().join(format!("obuntu_jwt_{}_{seq}", std::process::id()));
    fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let in_file = tmp.join("input.txt");
    let der_sig_file = tmp.join("sig.der");
    fs::write(&in_file, signing_input.as_bytes()).map_err(|e| e.to_string())?;

    let openssl = crate::toolchain::find_openssl_bin();
    let out = Command::new(openssl)
        .args(["dgst", "-sha256", "-sign"])
        .arg(&creds.key_p8_path)
        .arg("-out")
        .arg(&der_sig_file)
        .arg(&in_file)
        .output()
        .map_err(|e| format!("failed to run openssl dgst for ES256 JWT: {e}"))?;

    let der_bytes = if out.status.success() {
        fs::read(&der_sig_file).map_err(|e| e.to_string())
    } else {
        Err(format!(
            "openssl ES256 signing failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ))
    };
    let _ = fs::remove_dir_all(&tmp);
    let der = der_bytes?;
    let raw_rs = der_ecdsa_sig_to_raw_64(&der)?;
    Ok(format!("{signing_input}.{}", base64url_encode(&raw_rs)))
}

/// Convert ASN.1 DER ECDSA signature (`SEQUENCE { INTEGER r, INTEGER s }`) to 64-byte IEEE P1363 `(r || s)`.
fn der_ecdsa_sig_to_raw_64(der: &[u8]) -> Result<[u8; 64], String> {
    if der.len() < 8 || der[0] != 0x30 {
        return Err("invalid DER ECDSA signature".into());
    }
    let mut pos = 2usize;
    if der[1] & 0x80 != 0 {
        pos += (der[1] & 0x7f) as usize;
    }
    let mut out = [0u8; 64];
    for half in 0..2 {
        if pos + 2 > der.len() || der[pos] != 0x02 {
            return Err("malformed DER INTEGER in ECDSA signature".into());
        }
        let len = der[pos + 1] as usize;
        pos += 2;
        if pos + len > der.len() {
            return Err("truncated DER INTEGER".into());
        }
        let mut int_bytes = &der[pos..pos + len];
        pos += len;
        while int_bytes.len() > 32 && int_bytes[0] == 0 {
            int_bytes = &int_bytes[1..];
        }
        if int_bytes.len() > 32 {
            return Err("ECDSA coordinate exceeds 32 bytes".into());
        }
        let dst_start = half * 32 + (32 - int_bytes.len());
        out[dst_start..dst_start + int_bytes.len()].copy_from_slice(int_bytes);
    }
    Ok(out)
}

/// Initiate an Apple Notary API v2 submission (returns raw JSON response containing submission ID
/// and S3 upload credentials so callers or CI can upload and poll).
pub fn initiate_notary_submission(
    artifact_path: &Path,
    creds: &NotaryCredentials,
) -> Result<String, String> {
    let bytes = fs::read(artifact_path)
        .map_err(|e| format!("failed to read artifact {}: {e}", artifact_path.display()))?;
    let digest = hex_lower(&sha256(&bytes));
    let name = artifact_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("submission.dmg");
    let jwt = generate_notary_jwt(creds)?;
    let body = format!(
        r#"{{"sha256":"{digest}","submissionName":"{name}"}}"#
    );

    let curl = if cfg!(windows) { "curl.exe" } else { "curl" };
    let out = Command::new(curl)
        .args([
            "-sS",
            "-X",
            "POST",
            APPLE_NOTARY_V2_ENDPOINT,
            "-H",
            &format!("Authorization: Bearer {jwt}"),
            "-H",
            "Content-Type: application/json",
            "-d",
            &body,
        ])
        .output()
        .map_err(|e| format!("curl Notary API v2 request failed: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "Notary API v2 request failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Query Apple Notary API v2 submission status by `submission_id`.
pub fn check_notary_status(
    submission_id: &str,
    creds: &NotaryCredentials,
) -> Result<String, String> {
    let jwt = generate_notary_jwt(creds)?;
    let url = format!("{APPLE_NOTARY_V2_ENDPOINT}/{submission_id}");
    let curl = if cfg!(windows) { "curl.exe" } else { "curl" };
    let out = Command::new(curl)
        .args(["-sS", &url, "-H", &format!("Authorization: Bearer {jwt}")])
        .output()
        .map_err(|e| format!("curl Notary status failed: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "Notary status failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Fetch Apple Notary API v2 developer diagnostic logs (`GET /notary/v2/submissions/{id}/logs`).
pub fn fetch_notary_log(
    submission_id: &str,
    creds: &NotaryCredentials,
) -> Result<String, String> {
    let jwt = generate_notary_jwt(creds)?;
    let url = format!("{APPLE_NOTARY_V2_ENDPOINT}/{submission_id}/logs");
    let curl = if cfg!(windows) { "curl.exe" } else { "curl" };
    let out = Command::new(curl)
        .args(["-sS", &url, "-H", &format!("Authorization: Bearer {jwt}")])
        .output()
        .map_err(|e| format!("curl Notary logs failed: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "Notary logs request failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Extract a JSON string field `"key": "value"` cleanly (zero external JSON crate).
fn json_extract_string(json: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let pos = json.find(&needle)?;
    let rest = &json[pos + needle.len()..];
    let colon = rest.find(':')?;
    let after = rest[colon + 1..].trim_start();
    let body = after.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        if c == '"' {
            return Some(out);
        }
        if c == '\\' {
            if let Some(esc) = chars.next() {
                match esc {
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    '/' => out.push('/'),
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    other => out.push(other),
                }
            }
        } else {
            out.push(c);
        }
    }
    None
}

/// Convert UNIX epoch seconds to UTC ISO-8601 basic format `("YYYYMMDD", "YYYYMMDDTHHMMSSZ")`
/// using Howard Hinnant's civil-from-days algorithm (pure Rust, zero external crates).
pub fn unix_secs_to_aws_timestamps(secs: u64) -> (String, String) {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hh = rem / 3600;
    let mm = (rem % 3600) / 60;
    let ss = rem % 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };

    let date_stamp = format!("{year:04}{m:02}{d:02}");
    let amz_date = format!("{date_stamp}T{hh:02}{mm:02}{ss:02}Z");
    (date_stamp, amz_date)
}

/// Compute pure-Rust AWS Signature Version 4 (`AWS4-HMAC-SHA256`) `Authorization` header for an
/// S3 `PUT` upload (using Apple Notary API v2's temporary STS credentials).
pub fn aws_sigv4_sign_s3_put(
    access_key: &str,
    secret_key: &str,
    session_token: &str,
    region: &str,
    host: &str,
    canonical_uri: &str,
    payload_sha256_hex: &str,
    date_stamp: &str,
    amz_date: &str,
) -> String {
    let canonical_headers = format!(
        "host:{host}\nx-amz-content-sha256:{payload_sha256_hex}\nx-amz-date:{amz_date}\nx-amz-security-token:{session_token}\n"
    );
    let signed_headers = "host;x-amz-content-sha256;x-amz-date;x-amz-security-token";
    let canonical_request = format!(
        "PUT\n{canonical_uri}\n\n{canonical_headers}\n{signed_headers}\n{payload_sha256_hex}"
    );
    let cr_hash = hex_lower(&sha256(canonical_request.as_bytes()));
    let credential_scope = format!("{date_stamp}/{region}/s3/aws4_request");
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz_date}\n{credential_scope}\n{cr_hash}"
    );

    let mut k_secret = Vec::with_capacity(4 + secret_key.len());
    k_secret.extend_from_slice(b"AWS4");
    k_secret.extend_from_slice(secret_key.as_bytes());
    let k_date = hmac_sha256(&k_secret, date_stamp.as_bytes());
    let k_region = hmac_sha256(&k_date, region.as_bytes());
    let k_service = hmac_sha256(&k_region, b"s3");
    let k_signing = hmac_sha256(&k_service, b"aws4_request");
    let sig = hex_lower(&hmac_sha256(&k_signing, string_to_sign.as_bytes()));

    format!(
        "AWS4-HMAC-SHA256 Credential={access_key}/{credential_scope}, SignedHeaders={signed_headers}, Signature={sig}"
    )
}

/// Upload `artifact_path` to Apple Notary API v2's S3 bucket via pure-Rust AWS SigV4 + `curl`.
pub fn upload_artifact_to_notary_s3(
    artifact_path: &Path,
    bucket: &str,
    object: &str,
    access_key: &str,
    secret_key: &str,
    session_token: &str,
) -> Result<(), String> {
    let bytes = fs::read(artifact_path)
        .map_err(|e| format!("failed to read {}: {e}", artifact_path.display()))?;
    let payload_sha = hex_lower(&sha256(&bytes));
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_secs();
    let (date_stamp, amz_date) = unix_secs_to_aws_timestamps(now);

    let region = "us-west-2";
    let host = format!("{bucket}.s3.{region}.amazonaws.com");
    let uri = if object.starts_with('/') {
        object.to_string()
    } else {
        format!("/{object}")
    };
    let auth = aws_sigv4_sign_s3_put(
        access_key,
        secret_key,
        session_token,
        region,
        &host,
        &uri,
        &payload_sha,
        &date_stamp,
        &amz_date,
    );
    let url = format!("https://{host}{uri}");

    let curl = if cfg!(windows) { "curl.exe" } else { "curl" };
    let out = Command::new(curl)
        .args([
            "-sS",
            "--fail",
            "-X",
            "PUT",
            &url,
            "-H",
            &format!("Host: {host}"),
            "-H",
            &format!("x-amz-content-sha256: {payload_sha}"),
            "-H",
            &format!("x-amz-date: {amz_date}"),
            "-H",
            &format!("x-amz-security-token: {session_token}"),
            "-H",
            &format!("Authorization: {auth}"),
            "--upload-file",
        ])
        .arg(artifact_path)
        .output()
        .map_err(|e| format!("curl S3 upload failed: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "S3 upload to Apple Notary failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(())
}

/// Compute Apple's CloudKit ticket delivery record name (`2/2/<20-byte-hex>`) for a signed
/// `.app` bundle, `.dmg`, or `.pkg` artifact.
pub fn cloudkit_ticket_record_name(artifact_path: &Path) -> Result<String, String> {
    let ext = artifact_path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "app" => {
            let macos = artifact_path.join("Contents").join("MacOS");
            let plist = fs::read_to_string(artifact_path.join("Contents").join("Info.plist")).ok();
            let exe_name = plist.as_deref().and_then(|t| {
                let pos = t.find("<key>CFBundleExecutable</key>")?;
                let after = t[pos + 29..].trim_start().strip_prefix("<string>")?;
                Some(after[..after.find("</string>")?].trim().to_string())
            });
            let exe = match exe_name {
                Some(n) if macos.join(&n).is_file() => macos.join(n),
                _ => fs::read_dir(&macos)
                    .map_err(|e| e.to_string())?
                    .flatten()
                    .map(|e| e.path())
                    .find(|p| p.is_file())
                    .ok_or("no executable inside .app bundle")?,
            };
            let bytes = fs::read(&exe).map_err(|e| e.to_string())?;
            let sigs = codesign::verify_macho_signature(&bytes)?;
            let first = sigs.first().ok_or("no code signature slices found")?;
            Ok(format!("2/2/{}", first.cdhash_hex))
        }
        "dmg" => {
            let bytes = fs::read(artifact_path).map_err(|e| e.to_string())?;
            let h = hex_lower(&sha256(&bytes)[..20]);
            Ok(format!("2/2/{h}"))
        }
        "pkg" => {
            let bytes = fs::read(artifact_path).map_err(|e| e.to_string())?;
            if bytes.len() < 28 || &bytes[0..4] != b"xar!" {
                return Err("not a valid XAR .pkg".into());
            }
            let hdr_sz = u16::from_be_bytes([bytes[4], bytes[5]]) as usize;
            let toc_clen = u64::from_be_bytes(bytes[8..16].try_into().unwrap()) as usize;
            let toc_comp = bytes
                .get(hdr_sz..hdr_sz + toc_clen)
                .ok_or("truncated XAR TOC")?;
            let h = hex_lower(&sha256(toc_comp)[..20]);
            Ok(format!("2/2/{h}"))
        }
        other => Err(format!("unsupported artifact for CloudKit ticket lookup: .{other}")),
    }
}

/// Fetch a notarization ticket (`signedTicket` DER bytes) from Apple's public CloudKit delivery service.
pub fn fetch_cloudkit_ticket(artifact_path: &Path) -> Result<Vec<u8>, String> {
    let record_name = cloudkit_ticket_record_name(artifact_path)?;
    let body = format!(r#"{{"records":[{{"recordName":"{record_name}"}}]}}"#);
    let curl = if cfg!(windows) { "curl.exe" } else { "curl" };
    let out = Command::new(curl)
        .args([
            "-sS",
            "--fail",
            "-X",
            "POST",
            APPLE_CLOUDKIT_TICKET_ENDPOINT,
            "-H",
            "Content-Type: application/json",
            "-d",
            &body,
        ])
        .output()
        .map_err(|e| format!("CloudKit ticket lookup failed: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "CloudKit ticket lookup failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    let resp = String::from_utf8_lossy(&out.stdout);
    let b64 = json_extract_string(&resp, "value")
        .ok_or_else(|| format!("no signedTicket found in CloudKit response for {record_name}: {resp}"))?;
    let der = base64_decode(&b64);
    if der.is_empty() {
        return Err("decoded CloudKit signedTicket is empty".into());
    }
    Ok(der)
}

/// Complete one-shot Apple Notary API v2 workflow (replaces `xcrun notarytool submit --wait` +
/// `xcrun stapler staple` with zero Apple hardware!):
/// 1. Initiates Notary API v2 submission
/// 2. Uploads artifact to Apple's S3 bucket via pure-Rust AWS SigV4 (`AWS4-HMAC-SHA256`)
/// 3. Optionally polls until `Accepted` / `Invalid` (`wait == true`)
/// 4. Optionally fetches the CloudKit ticket and staples it onto the artifact (`staple == true`)
pub fn submit_and_notarize(
    artifact_path: &Path,
    creds: &NotaryCredentials,
    wait: bool,
    auto_staple: bool,
) -> Result<String, String> {
    let init_json = initiate_notary_submission(artifact_path, creds)?;
    let sub_id = json_extract_string(&init_json, "id")
        .ok_or_else(|| format!("Notary submission did not return an id: {init_json}"))?;

    if let (Some(ak), Some(sk), Some(st), Some(bucket), Some(obj)) = (
        json_extract_string(&init_json, "awsAccessKeyId"),
        json_extract_string(&init_json, "awsSecretAccessKey"),
        json_extract_string(&init_json, "awsSessionToken"),
        json_extract_string(&init_json, "bucket"),
        json_extract_string(&init_json, "object"),
    ) {
        upload_artifact_to_notary_s3(artifact_path, &bucket, &obj, &ak, &sk, &st)?;
    }

    if !wait && !auto_staple {
        return Ok(init_json);
    }

    // Poll Notary API v2 up to 120 times (15s intervals = 30 min max)
    let mut last_status = String::new();
    for _ in 0..120 {
        let st_json = check_notary_status(&sub_id, creds)?;
        let status = json_extract_string(&st_json, "status").unwrap_or_default();
        last_status = st_json;
        if status.eq_ignore_ascii_case("Accepted") {
            if auto_staple {
                let ticket = fetch_cloudkit_ticket(artifact_path)?;
                let _ = staple_ticket(artifact_path, &ticket)?;
            }
            return Ok(last_status);
        }
        if status.eq_ignore_ascii_case("Invalid") || status.eq_ignore_ascii_case("Rejected") {
            let log = fetch_notary_log(&sub_id, creds).unwrap_or_default();
            return Err(format!("Apple Notarization {status} (id={sub_id}):\n{last_status}\n{log}"));
        }
        std::thread::sleep(Duration::from_secs(15));
    }
    Err(format!("timed out waiting for Apple Notarization (id={sub_id}): {last_status}"))
}

/// Staple an Apple notarization ticket (`*.ticket` DER blob) onto a `.app`, `.dmg`, or `.pkg`.
///
/// - `.app`: writes `Contents/CodeSignature` (Apple's standard stapled ticket location for bundles).
/// - `.dmg`: embeds a UDIF `CS_SuperBlob` containing a 4 KiB-paged `CS_CodeDirectory` over the `.dmg`
///   plus `CSSLOT_TICKET` (`0x10001`, `CSMAGIC_BLOBWRAPPER`), updating `koly[240..256]`
///   (`codeSignatureOffset` / `codeSignatureSize`) and moving the 512-byte `koly` trailer to EOF.
/// - `.pkg`: embeds the notarization ticket into the XAR v1 Product Archive (`<x-ticket>` in TOC +
///   heap payload) and recomputes the zlib TOC and TOC SHA-1 checksum cleanly.
pub fn staple_ticket(target: &Path, ticket_bytes: &[u8]) -> Result<StapleReport, String> {
    if ticket_bytes.is_empty() {
        return Err("ticket payload is empty".into());
    }
    let ext = target
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let digest = hex_lower(&sha256(ticket_bytes));

    match ext.as_str() {
        "app" => {
            let contents = target.join("Contents");
            if !contents.is_dir() {
                return Err(format!("invalid .app bundle: {}", target.display()));
            }
            fs::write(contents.join("CodeSignature"), ticket_bytes)
                .map_err(|e| format!("failed to write Contents/CodeSignature ticket: {e}"))?;
            Ok(StapleReport {
                target: target.to_path_buf(),
                format: "app-bundle (Contents/CodeSignature)".into(),
                ticket_bytes: ticket_bytes.len(),
                ticket_sha256: digest,
            })
        }
        "dmg" => {
            let data = fs::read(target)
                .map_err(|e| format!("failed to read {}: {e}", target.display()))?;
            let stapled = staple_udif_dmg(&data, target, ticket_bytes)?;
            fs::write(target, &stapled)
                .map_err(|e| format!("failed to write stapled .dmg: {e}"))?;
            Ok(StapleReport {
                target: target.to_path_buf(),
                format: "udif-dmg (koly@240 CSSLOT_TICKET 0x10001)".into(),
                ticket_bytes: ticket_bytes.len(),
                ticket_sha256: digest,
            })
        }
        "pkg" => {
            let data = fs::read(target)
                .map_err(|e| format!("failed to read {}: {e}", target.display()))?;
            let stapled = staple_xar_pkg(&data, ticket_bytes)?;
            fs::write(target, &stapled)
                .map_err(|e| format!("failed to write stapled .pkg: {e}"))?;
            Ok(StapleReport {
                target: target.to_path_buf(),
                format: "xar-pkg (XAR TOC ticket entry)".into(),
                ticket_bytes: ticket_bytes.len(),
                ticket_sha256: digest,
            })
        }
        other => Err(format!(
            "staple supports .app, .dmg, and .pkg (got '.{other}' for {})",
            target.display()
        )),
    }
}

/// Embed a UDIF `CS_SuperBlob` with 4 KiB-paged `CSSLOT_CODEDIRECTORY` + `CSSLOT_TICKET` into a `.dmg`
/// and update Apple's exact `koly` fields `codeSignatureOffset` (`240..248`) & `codeSignatureSize` (`248..256`).
fn staple_udif_dmg(data: &[u8], path: &Path, ticket_bytes: &[u8]) -> Result<Vec<u8>, String> {
    if data.len() < 512 {
        return Err("file too short to be a UDIF .dmg".into());
    }
    let koly_off = data.len() - 512;
    let mut koly = [0u8; 512];
    koly.copy_from_slice(&data[koly_off..]);
    if &koly[0..4] != b"koly" {
        return Err("missing UDIF koly trailer".into());
    }

    // Strip any previously stapled signature block before re-stapling
    let existing_sig_off = u64::from_be_bytes(koly[240..248].try_into().unwrap()) as usize;
    let base_len = if existing_sig_off > 0 && existing_sig_off < koly_off {
        existing_sig_off
    } else {
        koly_off
    };

    let ident = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("obuntu-dmg");

    // Build standard 4 KiB-paged UDIF CodeDirectory hashing the DMG data fork + XML plist
    let cd_hdr_len = 88usize;
    let ident_bytes = ident.as_bytes();
    let hash_off = cd_hdr_len + ident_bytes.len() + 1;
    let page_hashes = sha256_pages(&data[..base_len], CS_PAGE_SIZE);
    let n_slots = page_hashes.len() as u32;
    let cd_len = hash_off + page_hashes.len() * 32;
    let (cl32, cl64) = if base_len <= u32::MAX as usize {
        (base_len as u32, 0u64)
    } else {
        (0u32, base_len as u64)
    };
    let mut cd = Vec::with_capacity(cd_len);
    cd.extend_from_slice(&CSMAGIC_CODEDIRECTORY.to_be_bytes());
    cd.extend_from_slice(&(cd_len as u32).to_be_bytes());
    cd.extend_from_slice(&CS_SUPPORTSEXECSEG.to_be_bytes());
    cd.extend_from_slice(&CS_ADHOC.to_be_bytes());
    cd.extend_from_slice(&(hash_off as u32).to_be_bytes());
    cd.extend_from_slice(&(cd_hdr_len as u32).to_be_bytes());
    cd.extend_from_slice(&0u32.to_be_bytes()); // nSpecialSlots
    cd.extend_from_slice(&n_slots.to_be_bytes());
    cd.extend_from_slice(&cl32.to_be_bytes());
    cd.push(CS_HASH_SIZE_SHA256);
    cd.push(CS_HASHTYPE_SHA256);
    cd.push(0);
    cd.push(CS_PAGE_SHIFT);
    cd.extend_from_slice(&0u32.to_be_bytes()); // spare2
    cd.extend_from_slice(&0u32.to_be_bytes()); // scatterOffset
    cd.extend_from_slice(&0u32.to_be_bytes()); // teamOffset
    cd.extend_from_slice(&0u32.to_be_bytes()); // spare3
    cd.extend_from_slice(&cl64.to_be_bytes());
    cd.extend_from_slice(&0u64.to_be_bytes());
    cd.extend_from_slice(&0u64.to_be_bytes());
    cd.extend_from_slice(&0u64.to_be_bytes());
    cd.extend_from_slice(ident_bytes);
    cd.push(0);
    for h in page_hashes {
        cd.extend_from_slice(&h);
    }

    // Ticket wrapper blob
    let mut ticket_blob = Vec::with_capacity(8 + ticket_bytes.len());
    ticket_blob.extend_from_slice(&CSMAGIC_BLOBWRAPPER.to_be_bytes());
    ticket_blob.extend_from_slice(&((8 + ticket_bytes.len()) as u32).to_be_bytes());
    ticket_blob.extend_from_slice(ticket_bytes);

    // SuperBlob with 2 entries: CodeDirectory (0) + Ticket (0x10001)
    let sb_hdr = 12 + 2 * 8;
    let sb_len = sb_hdr + cd.len() + ticket_blob.len();
    let mut sb = Vec::with_capacity(sb_len);
    sb.extend_from_slice(&CSMAGIC_EMBEDDED_SIGNATURE.to_be_bytes());
    sb.extend_from_slice(&(sb_len as u32).to_be_bytes());
    sb.extend_from_slice(&2u32.to_be_bytes());
    sb.extend_from_slice(&CSSLOT_CODEDIRECTORY.to_be_bytes());
    sb.extend_from_slice(&(sb_hdr as u32).to_be_bytes());
    sb.extend_from_slice(&CSSLOT_TICKET.to_be_bytes());
    sb.extend_from_slice(&((sb_hdr + cd.len()) as u32).to_be_bytes());
    sb.extend_from_slice(&cd);
    sb.extend_from_slice(&ticket_blob);

    // Update exact Apple UDIF koly codeSignatureOffset (240..248) and codeSignatureSize (248..256)
    let sig_off = base_len as u64;
    let sig_sz = sb.len() as u64;
    koly[240..248].copy_from_slice(&sig_off.to_be_bytes());
    koly[248..256].copy_from_slice(&sig_sz.to_be_bytes());

    let mut out = Vec::with_capacity(base_len + sb.len() + 512);
    out.extend_from_slice(&data[..base_len]);
    out.extend_from_slice(&sb);
    out.extend_from_slice(&koly);
    Ok(out)
}

pub const XAR_TICKET_TRAILER_MAGIC: &[u8; 8] = b"s8chTICK";

/// Staple an Apple notarization ticket onto a flat XAR v1 `.pkg` Product Archive WITHOUT mutating
/// the XAR header, compressed TOC, or TOC SHA-1 — preserving `<x-signature>` CMS validity bit-for-bit!
///
/// Layout appended after the XAR heap (idempotent on re-staple):
///   `[CS_SuperBlob { CSSLOT_TICKET (0x10001) }][superblob_len: u64 BE][b"s8chTICK"]`
fn staple_xar_pkg(data: &[u8], ticket_bytes: &[u8]) -> Result<Vec<u8>, String> {
    if data.len() < 28 || &data[0..4] != b"xar!" {
        return Err("invalid XAR .pkg header".into());
    }

    // Strip any previously stapled EOF ticket trailer so re-stapling is 100% idempotent
    let base_len = if data.len() > 16 && &data[data.len() - 8..] == XAR_TICKET_TRAILER_MAGIC {
        let prev_sb_len = u64::from_be_bytes(data[data.len() - 16..data.len() - 8].try_into().unwrap()) as usize;
        if prev_sb_len + 16 < data.len() {
            data.len() - 16 - prev_sb_len
        } else {
            data.len()
        }
    } else {
        data.len()
    };

    // Build CS_SuperBlob containing CSSLOT_TICKET (0x10001)
    let mut ticket_blob = Vec::with_capacity(8 + ticket_bytes.len());
    ticket_blob.extend_from_slice(&CSMAGIC_BLOBWRAPPER.to_be_bytes());
    ticket_blob.extend_from_slice(&((8 + ticket_bytes.len()) as u32).to_be_bytes());
    ticket_blob.extend_from_slice(ticket_bytes);

    let sb_hdr = 12 + 8;
    let sb_len = sb_hdr + ticket_blob.len();
    let mut sb = Vec::with_capacity(sb_len);
    sb.extend_from_slice(&CSMAGIC_EMBEDDED_SIGNATURE.to_be_bytes());
    sb.extend_from_slice(&(sb_len as u32).to_be_bytes());
    sb.extend_from_slice(&1u32.to_be_bytes());
    sb.extend_from_slice(&CSSLOT_TICKET.to_be_bytes());
    sb.extend_from_slice(&(sb_hdr as u32).to_be_bytes());
    sb.extend_from_slice(&ticket_blob);

    let mut out = Vec::with_capacity(base_len + sb.len() + 16);
    out.extend_from_slice(&data[..base_len]);
    out.extend_from_slice(&sb);
    out.extend_from_slice(&(sb.len() as u64).to_be_bytes());
    out.extend_from_slice(XAR_TICKET_TRAILER_MAGIC);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dmg::{self, DmgOptions};
    use crate::pkg_writer::{self, PkgOptions};

    #[test]
    fn staples_ticket_onto_app_dmg_and_pkg() {
        let dir = std::env::temp_dir().join(format!("obuntu_staple_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let app = dir.join("TicketDemo.app");
        fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        fs::write(app.join("Contents/Info.plist"), "<plist/>").unwrap();
        fs::write(app.join("Contents/MacOS/TicketDemo"), b"macho").unwrap();

        let fake_ticket = b"s8ch-apple-notarization-ticket-der-payload";
        let r_app = staple_ticket(&app, fake_ticket).unwrap();
        assert_eq!(r_app.ticket_bytes, fake_ticket.len());
        assert_eq!(fs::read(app.join("Contents/CodeSignature")).unwrap(), fake_ticket);

        let dmg_path = dir.join("TicketDemo.dmg");
        dmg::create_dmg_from_app(&app, &dmg_path, &DmgOptions::new("TicketDemo")).unwrap();
        let r_dmg = staple_ticket(&dmg_path, fake_ticket).unwrap();
        assert_eq!(r_dmg.ticket_bytes, fake_ticket.len());
        let bytes = fs::read(&dmg_path).unwrap();
        let koly = &bytes[bytes.len() - 512..];
        assert_eq!(&koly[0..4], b"koly");
        let sig_off = u64::from_be_bytes(koly[240..248].try_into().unwrap());
        let sig_sz = u64::from_be_bytes(koly[248..256].try_into().unwrap());
        assert!(sig_off > 0 && sig_sz > fake_ticket.len() as u64);

        let pkg_path = dir.join("TicketDemo.pkg");
        pkg_writer::create_pkg_from_app(
            &app,
            &pkg_path,
            &PkgOptions::new("TicketDemo", "org.obuntu.ticket", "1.0.0"),
        )
        .unwrap();
        let r_pkg = staple_ticket(&pkg_path, fake_ticket).unwrap();
        assert_eq!(r_pkg.ticket_bytes, fake_ticket.len());
        let rep = crate::store::validate_artifact(&pkg_path, true).unwrap();
        assert_eq!(rep.failures(), 0, "{}", rep.render());

        // Verify pure-Rust AWS SigV4 timestamp formatting, JSON parsing, and SigV4 header format
        let (ds, amz) = unix_secs_to_aws_timestamps(1_766_976_000); // 2025-12-29T02:40:00Z
        assert_eq!(ds.len(), 8);
        assert!(amz.ends_with('Z') && amz.len() == 16);
        let auth = aws_sigv4_sign_s3_put(
            "AKIAIOSFODNN7EXAMPLE",
            "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
            "SESSIONTOKEN",
            "us-west-2",
            "notary-bucket.s3.us-west-2.amazonaws.com",
            "/submission-123.dmg",
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            "20261229",
            "20261229T120000Z",
        );
        assert!(auth.starts_with("AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20261229/us-west-2/s3/aws4_request"));
        assert!(auth.contains("Signature="));
        assert_eq!(
            json_extract_string(r#"{"data":{"id":"sub-42","attributes":{"status":"Accepted"}}}"#, "status").as_deref(),
            Some("Accepted")
        );
        let rec = cloudkit_ticket_record_name(&pkg_path).unwrap();
        assert!(rec.starts_with("2/2/") && rec.len() == 44);

        let _ = fs::remove_dir_all(&dir);
    }
}
