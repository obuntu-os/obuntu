#!/usr/bin/env python3
"""Zero-dependency S3v4 multipart uploader for Cloudflare R2 (handles files > 300 MiB).

Uses Cloudflare's official R2 S3-compatible endpoint:
  https://<CLOUDFLARE_ACCOUNT_ID>.r2.cloudflarestorage.com/<bucket>/<key>

Credentials (either explicit R2 S3 keys or derived from an R2-enabled API token):
  R2_ACCESS_KEY_ID      (equals Cloudflare API token ID)
  R2_SECRET_ACCESS_KEY  (equals sha256(token_value) hex)
  CLOUDFLARE_ACCOUNT_ID
"""
import hashlib
import hmac
import os
import sys
import time
import urllib.parse
import urllib.request
import xml.etree.ElementTree as ET
from datetime import datetime, timezone
from pathlib import Path

CHUNK_SIZE = 25 * 1024 * 1024  # 25 MiB parts (fast & resilient to transient resets)
MAX_RETRIES = 4


def _sign(key: bytes, msg: str) -> bytes:
    return hmac.new(key, msg.encode("utf-8"), hashlib.sha256).digest()


def _signing_key(secret: str, datestamp: str, region: str = "auto", service: str = "s3") -> bytes:
    k_date = _sign(("AWS4" + secret).encode("utf-8"), datestamp)
    k_region = _sign(k_date, region)
    k_service = _sign(k_region, service)
    return _sign(k_service, "aws4_request")


def s3_request(
    method: str,
    host: str,
    path: str,
    query: dict[str, str],
    body: bytes,
    access_key: str,
    secret_key: str,
    extra_headers: dict[str, str] | None = None,
) -> tuple[int, dict[str, str], bytes]:
    now = datetime.now(timezone.utc)
    amz_date = now.strftime("%Y%m%dT%H%M%SZ")
    datestamp = now.strftime("%Y%m%d")
    payload_hash = hashlib.sha256(body).hexdigest()

    headers: dict[str, str] = {
        "host": host,
        "x-amz-content-sha256": payload_hash,
        "x-amz-date": amz_date,
    }
    if extra_headers:
        for k, v in extra_headers.items():
            headers[k.lower()] = v

    sorted_hdrs = sorted(headers.items())
    canonical_headers = "".join(f"{k}:{v.strip()}\n" for k, v in sorted_hdrs)
    signed_headers = ";".join(k for k, _ in sorted_hdrs)
    canonical_query = "&".join(
        f"{urllib.parse.quote(k, safe='-_.~')}={urllib.parse.quote(v, safe='-_.~')}"
        for k, v in sorted(query.items())
    )
    canonical_uri = urllib.parse.quote(path, safe="/-_.~")
    canonical_req = "\n".join(
        [method, canonical_uri, canonical_query, canonical_headers, signed_headers, payload_hash]
    )

    scope = f"{datestamp}/auto/s3/aws4_request"
    string_to_sign = "\n".join(
        ["AWS4-HMAC-SHA256", amz_date, scope, hashlib.sha256(canonical_req.encode("utf-8")).hexdigest()]
    )
    sig = hmac.new(_signing_key(secret_key, datestamp), string_to_sign.encode("utf-8"), hashlib.sha256).hexdigest()
    auth = f"AWS4-HMAC-SHA256 Credential={access_key}/{scope}, SignedHeaders={signed_headers}, Signature={sig}"

    url = f"https://{host}{canonical_uri}"
    if canonical_query:
        url += "?" + canonical_query
    req = urllib.request.Request(url, data=body if method in ("PUT", "POST") else None, method=method)
    for k, v in headers.items():
        if k != "host":
            req.add_header(k, v)
    req.add_header("Authorization", auth)

    try:
        with urllib.request.urlopen(req, timeout=300) as resp:
            return resp.status, {k.lower(): v for k, v in resp.headers.items()}, resp.read()
    except urllib.error.HTTPError as e:
        err_body = e.read().decode("utf-8", errors="replace")
        raise RuntimeError(f"R2 S3 {method} {path} failed ({e.code}): {err_body}") from e


def upload_multipart(bucket: str, key: str, file_path: Path, content_type: str, cache_control: str) -> None:
    account_id = os.environ["CLOUDFLARE_ACCOUNT_ID"].strip()
    access_key = os.environ["R2_ACCESS_KEY_ID"].strip()
    secret_key = os.environ["R2_SECRET_ACCESS_KEY"].strip()
    host = f"{account_id}.r2.cloudflarestorage.com"
    path = f"/{bucket}/{key.lstrip('/')}"
    size = file_path.stat().st_size

    print(f"[r2] Starting multipart upload: {file_path.name} ({size / (1024*1024):.1f} MiB) -> r2://{bucket}/{key}")
    _, _, init_xml = s3_request(
        "POST",
        host,
        path,
        {"uploads": ""},
        b"",
        access_key,
        secret_key,
        extra_headers={"content-type": content_type, "cache-control": cache_control},
    )
    root = ET.fromstring(init_xml)
    upload_id = next(el.text for el in root.iter() if el.tag.endswith("UploadId") and el.text)

    etags: list[tuple[int, str]] = []
    try:
        part_num = 1
        uploaded = 0
        with file_path.open("rb") as fh:
            while True:
                chunk = fh.read(CHUNK_SIZE)
                if not chunk:
                    break
                for attempt in range(1, MAX_RETRIES + 1):
                    try:
                        _, hdrs, _ = s3_request(
                            "PUT",
                            host,
                            path,
                            {"partNumber": str(part_num), "uploadId": upload_id},
                            chunk,
                            access_key,
                            secret_key,
                        )
                        break
                    except Exception as exc:
                        if attempt == MAX_RETRIES:
                            raise
                        wait = 2 * attempt
                        print(f"  part {part_num:2d} retry {attempt}/{MAX_RETRIES - 1} after {exc} (sleeping {wait}s)...", flush=True)
                        time.sleep(wait)
                etag = hdrs.get("etag", "").strip('"')
                etags.append((part_num, etag))
                uploaded += len(chunk)
                print(f"  part {part_num:2d}: {uploaded / (1024*1024):6.1f} / {size / (1024*1024):.1f} MiB", flush=True)
                part_num += 1

        parts_xml = "".join(
            f"<Part><PartNumber>{n}</PartNumber><ETag>\"{e}\"</ETag></Part>" for n, e in etags
        )
        complete_body = f"<CompleteMultipartUpload>{parts_xml}</CompleteMultipartUpload>".encode("utf-8")
        s3_request("POST", host, path, {"uploadId": upload_id}, complete_body, access_key, secret_key)
        print(f"[r2] Upload complete: r2://{bucket}/{key} ({len(etags)} parts)")
    except Exception:
        try:
            s3_request("DELETE", host, path, {"uploadId": upload_id}, b"", access_key, secret_key)
        except Exception:
            pass
        raise


if __name__ == "__main__":
    if len(sys.argv) < 4:
        print("Usage: upload-r2.py <bucket> <key> <file_path> [content_type] [cache_control]", file=sys.stderr)
        sys.exit(2)
    upload_multipart(
        bucket=sys.argv[1],
        key=sys.argv[2],
        file_path=Path(sys.argv[3]),
        content_type=sys.argv[4] if len(sys.argv) > 4 else "application/octet-stream",
        cache_control=sys.argv[5] if len(sys.argv) > 5 else "public, max-age=86400",
    )
