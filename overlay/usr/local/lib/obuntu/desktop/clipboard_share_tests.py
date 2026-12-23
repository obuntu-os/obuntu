"""Hermetic unit tests for desktop.clipboard_share (clipboard history + safe Taildrop sharing).

    (cd overlay/usr/local/lib/obuntu && python3 -m unittest -v desktop.clipboard_share_tests)
"""
from __future__ import annotations

import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402

_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import json
import os
import stat
import tempfile
import textwrap
import time
import unittest
import uuid
from pathlib import Path

from desktop import clipboard_share as cs


def _write_exec(path: Path, body: str) -> str:
    path.write_text(textwrap.dedent(body), encoding="utf-8")
    os.chmod(path, 0o755)
    return str(path)


class PreviewAndEscapingTests(unittest.TestCase):
    def test_literal_text_preview_escapes_html_preserves_multiline_strips_nul_and_truncates(self):
        raw = b"<b>hi</b> & <script>alert(1)</script>\nline 2\x00end\nline 3"
        out = cs.format_text_preview(raw)
        self.assertEqual(out, "&lt;b&gt;hi&lt;/b&gt; &amp; &lt;script&gt;alert(1)&lt;/script&gt;\nline 2end\nline 3")
        self.assertNotIn("\x00", out)
        self.assertNotIn("<b>", out)
        self.assertNotIn("<script>", out)

    def test_preview_truncates_at_500_chars_with_ellipsis(self):
        raw = ("A" * 600).encode("utf-8")
        out = cs.format_text_preview(raw, max_chars=500)
        self.assertEqual(len(out), 501)
        self.assertTrue(out.endswith("…"))
        self.assertEqual(out[:500], "A" * 500)


class MimeAndImageTests(unittest.TestCase):
    def test_detect_and_allowlist_images(self):
        png = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDRfake"
        jpeg = b"\xff\xd8\xff\xe0\x00\x10JFIFfake"
        webp = b"RIFF\x24\x00\x00\x00WEBPfake"
        gif = b"GIF89afake"
        bmp = b"BM\x00\x00fake"
        tiff = b"II*\x00fake"
        self.assertEqual(cs.detect_image_mime(png), "image/png")
        self.assertEqual(cs.detect_image_mime(jpeg), "image/jpeg")
        self.assertEqual(cs.detect_image_mime(webp), "image/webp")
        self.assertEqual(cs.detect_image_mime(gif), "image/gif")
        self.assertEqual(cs.detect_image_mime(bmp), "image/bmp")
        self.assertEqual(cs.detect_image_mime(tiff), "image/tiff")
        self.assertIsNone(cs.detect_image_mime(b"<svg xmlns='http://www.w3.org/2000/svg'/>"))
        self.assertIsNone(cs.detect_image_mime(b"#!/bin/sh\nrm -rf /\n"))

    def test_validate_image_mime_fail_closed(self):
        self.assertEqual(cs.validate_image_mime("image/png"), "png")
        self.assertEqual(cs.validate_image_mime("image/jpeg; charset=binary"), "jpeg")
        for bad in ("image/svg+xml", "application/x-sh", "text/html", "application/octet-stream", ""):
            with self.assertRaises(ValueError):
                cs.validate_image_mime(bad)


class SecretDetectionAndRedactionTests(unittest.TestCase):
    def test_scan_secrets_returns_labels_never_values(self):
        gh = "ghp_abcdefghij0123456789ABCDEFGH"
        email = "alice@example.com"
        ip = "203.0.113.42"
        text = f"token={gh} contact {email} host {ip} loopback 127.0.0.1"
        labels = cs.scan_secrets(text)
        self.assertIn("GitHub token", labels)
        self.assertIn("Email address", labels)
        self.assertIn("IP address", labels)
        joined = " ".join(labels)
        self.assertNotIn(gh, joined)
        self.assertNotIn(email, joined)
        self.assertNotIn(ip, joined)

    def test_safe_text_has_no_secret_matches(self):
        self.assertEqual(cs.scan_secrets("localhost 127.0.0.1 and normal notes"), [])

    def test_luhn_payment_card_detection_and_redaction(self):
        # Valid Luhn payment cards (Visa 16, spaced, hyphenated, Amex 15)
        for valid in (
            "Card: 4111 1111 1111 1111",
            "Pay 4242-4242-4242-4242 now",
            "Amex 378282246310005",
            "Mastercard 5500 0000 0000 0004",
        ):
            labels = cs.scan_secrets(valid)
            self.assertIn("Payment card", labels, f"expected valid card in {valid!r}")
            redacted, count = cs.redact_text(valid)
            self.assertEqual(count, 1)
            self.assertIn("[REDACTED_CARD]", redacted)
            self.assertNotIn("4111", redacted)
            self.assertNotIn("4242", redacted)
            self.assertNotIn("378282246310005", redacted)
            self.assertNotIn("5500", redacted)

        # Invalid 16-digit numbers, repeated zeroes, and timestamps must NOT trigger false positives
        for invalid in (
            "Order ID 4111 1111 1111 1112",
            "Ref 1234567812345678",
            "Zeroes 0000 0000 0000 0000",
            "Timestamp 2026-12-18 05-32-01",
            "Hex 4111111111111111deadbeef",
        ):
            self.assertNotIn("Payment card", cs.scan_secrets(invalid), f"false positive on {invalid!r}")
            redacted, count = cs.redact_text(invalid)
            self.assertEqual(count, 0)
            self.assertEqual(redacted, invalid)


class TaildropTargetsAndSendTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.bin_dir = self.root / "bin"
        self.bin_dir.mkdir()
        self.rt_dir = self.root / "runtime"
        self.dl_dir = self.root / "Downloads"
        self.dl_dir.mkdir()

    def tearDown(self):
        self.tmp.cleanup()

    def test_targets_sorted_online_first_and_ipv6_bracketed(self):
        fake_ts = _write_exec(
            self.bin_dir / "tailscale",
            """\
            #!/usr/bin/env bash
            printf '100.64.0.3\\tzulu-phone\\toffline\\n'
            printf 'fd7a:115c:a1e0::1\\tmacbook\\t\\n'
            printf '100.64.0.1\\talpha-box\\t\\n'
            printf '100.64.0.2\\tbeta-tablet\\toffline, last seen 2h ago\\n'
            """,
        )
        cfg = cs.ClipboardConfig(tailscale_bin=fake_ts, runtime_dir=self.rt_dir, downloads_dir=self.dl_dir, no_notify=True)
        res = cs.list_targets(cfg)
        self.assertTrue(res["ok"])
        names = [p["name"] for p in res["peers"]]
        self.assertEqual(names, ["alpha-box", "macbook", "beta-tablet", "zulu-phone"])
        self.assertEqual([p["online"] for p in res["peers"]], [True, True, False, False])
        self.assertEqual(res["peers"][2]["status"], "offline, last seen 2h ago")
        self.assertEqual(cs.format_taildrop_target("fd7a:115c:a1e0::1"), "[fd7a:115c:a1e0::1]:")
        self.assertEqual(cs.format_taildrop_target("[fd7a:115c:a1e0::1]"), "[fd7a:115c:a1e0::1]:")
        self.assertEqual(cs.format_taildrop_target("100.64.0.1"), "100.64.0.1:")
        self.assertEqual(cs.format_taildrop_target("macbook"), "macbook:")

    def test_targets_graceful_error_when_tailscale_missing(self):
        cfg = cs.ClipboardConfig(tailscale_bin=str(self.bin_dir / "nonexistent-ts"), runtime_dir=self.rt_dir, no_notify=True)
        res = cs.list_targets(cfg)
        self.assertFalse(res["ok"])
        self.assertEqual(res["peers"], [])
        self.assertIn("not installed", res["error"])

    def test_send_blocks_secrets_by_default_and_redacts_before_tailscale_cp(self):
        captured_args = self.root / "ts-args.json"
        captured_bytes = self.root / "ts-bytes.bin"
        captured_mode = self.root / "ts-mode.txt"
        fake_ts = _write_exec(
            self.bin_dir / "tailscale",
            f"""\
            #!/usr/bin/env python3
            import json, os, stat, sys
            args = sys.argv[1:]
            src = args[-2]
            st = os.stat(src)
            dir_st = os.stat(os.path.dirname(src))
            open({str(captured_args)!r}, "w").write(json.dumps(args))
            open({str(captured_bytes)!r}, "wb").write(open(src, "rb").read())
            open({str(captured_mode)!r}, "w").write(f"{{stat.S_IMODE(dir_st.st_mode):o}}:{{stat.S_IMODE(st.st_mode):o}}")
            """,
        )
        cfg = cs.ClipboardConfig(tailscale_bin=fake_ts, runtime_dir=self.rt_dir, downloads_dir=self.dl_dir, no_notify=True)
        secret_payload = b"Deploy key ghp_abcdefghij0123456789ABCDEFGH for alice@example.com"

        # 1. Blocked by default without --redact or --allow-secrets
        blocked = cs.send_clipboard(cfg, peer="fd7a:115c:a1e0::1", text_bytes=secret_payload)
        self.assertFalse(blocked["ok"])
        self.assertTrue(blocked["blocked"])
        self.assertIn("GitHub token", blocked["secret_matches"])
        self.assertFalse(captured_args.exists(), "tailscale must not be invoked when blocked")

        # 2. --redact strips secrets BEFORE tailscale file cp sees bytes
        ok = cs.send_clipboard(cfg, peer="fd7a:115c:a1e0::1", text_bytes=secret_payload, redact=True)
        self.assertTrue(ok["ok"])
        self.assertEqual(ok["redacted_count"], 2)
        args = json.loads(captured_args.read_text())
        self.assertEqual(args[:3], ["file", "cp", "--update-interval=0"])
        self.assertTrue(args[3].startswith("--name=obuntu-clipboard-"))
        self.assertTrue(args[3].endswith(".txt"))
        self.assertEqual(args[-1], "[fd7a:115c:a1e0::1]:")
        sent_text = captured_bytes.read_bytes().decode("utf-8")
        self.assertNotIn("ghp_abcdefghij", sent_text)
        self.assertNotIn("alice@example.com", sent_text)
        self.assertIn("[REDACTED_GH_TOKEN]", sent_text)
        self.assertIn("[REDACTED_EMAIL]", sent_text)
        # RAM-only 0700 send dir + 0600 file, cleaned up afterward
        self.assertEqual(captured_mode.read_text(), "700:600")
        self.assertEqual(list((self.rt_dir / "send").iterdir()), [])

    def test_send_image_preserves_exact_bytes_and_rejects_svg(self):
        captured_bytes = self.root / "img-sent.bin"
        fake_ts = _write_exec(
            self.bin_dir / "tailscale",
            f"""\
            #!/usr/bin/env python3
            import sys
            open({str(captured_bytes)!r}, "wb").write(open(sys.argv[-2], "rb").read())
            """,
        )
        cfg = cs.ClipboardConfig(tailscale_bin=fake_ts, runtime_dir=self.rt_dir, downloads_dir=self.dl_dir, no_notify=True)
        png_bytes = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x01\x02\x03exact"
        img_file = self.root / "shot.png"
        img_file.write_bytes(png_bytes)

        res = cs.send_clipboard(cfg, peer="macbook", image_mime="image/png", image_path=img_file)
        self.assertTrue(res["ok"])
        self.assertEqual(captured_bytes.read_bytes(), png_bytes)

        svg_file = self.root / "bad.svg"
        svg_file.write_text("<svg/>", encoding="utf-8")
        with self.assertRaises(ValueError):
            cs.send_clipboard(cfg, peer="macbook", image_mime="image/svg+xml", image_path=svg_file)


class ReceiveAndInboxTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.bin_dir = self.root / "bin"
        self.bin_dir.mkdir()
        self.rt_dir = self.root / "runtime"
        self.dl_dir = self.root / "Downloads"
        self.dl_dir.mkdir()
        self.staging = self.dl_dir / ".obuntu-taildrop"
        self.staging.mkdir()
        os.chmod(self.staging, 0o700)

    def tearDown(self):
        self.tmp.cleanup()

    def test_claim_path_collisions_and_symlink_rejection(self):
        dest = self.root / "dest"
        dest.mkdir()
        name = f"obuntu-clipboard-{uuid.uuid4()}.txt"
        for expected_suffix, content in [("", b"one"), ("-1", b"two"), ("-2", b"three")]:
            src = self.staging / name
            src.write_bytes(content)
            claimed = cs.claim_path(src, dest, name, mode=0o600)
            self.assertFalse(src.exists())
            stem, ext = os.path.splitext(name)
            self.assertEqual(claimed.name, f"{stem}{expected_suffix}{ext}")
            self.assertEqual(claimed.read_bytes(), content)
            self.assertEqual(stat.S_IMODE(claimed.stat().st_mode), 0o600)

        # Symlink must be refused
        real = self.root / "outside.txt"
        real.write_text("secret", encoding="utf-8")
        link = self.staging / f"obuntu-clipboard-{uuid.uuid4()}.txt"
        link.symlink_to(real)
        with self.assertRaises(ValueError):
            cs.claim_path(link, dest, link.name)

    def test_receive_cross_os_obuntu_and_omarchy_plus_regular_files_and_symlinks(self):
        ob_name = f"obuntu-clipboard-{uuid.uuid4()}.txt"
        om_name = f"omarchy-clipboard-{uuid.uuid4()} (1).png"
        reg_name = "invoice.pdf"
        sym_name = f"obuntu-clipboard-{uuid.uuid4()}.txt"

        png_bytes = b"\x89PNG\r\n\x1a\n\x01\x02\x03"
        (self.staging / ob_name).write_bytes(b"hello from obuntu\n<b>literal</b>")
        (self.staging / om_name).write_bytes(png_bytes)
        (self.staging / reg_name).write_bytes(b"%PDF-1.7")
        outside = self.root / "etc-shadow-fake"
        outside.write_text("nope", encoding="utf-8")
        (self.staging / sym_name).symlink_to(outside)

        cfg = cs.ClipboardConfig(runtime_dir=self.rt_dir, downloads_dir=self.dl_dir, no_notify=True)
        res = cs.receive_staged(cfg)
        self.assertTrue(res["ok"])
        self.assertEqual(sorted(c["name"] for c in res["clipboard"]), sorted([ob_name, om_name]))
        self.assertEqual(res["skipped_symlinks"], [sym_name])
        self.assertEqual(len(res["files"]), 1)
        self.assertTrue((self.dl_dir / "Taildrop" / reg_name).is_file())

        inbox = self.rt_dir / "inbox"
        self.assertEqual(stat.S_IMODE(inbox.stat().st_mode), 0o700)
        self.assertEqual(stat.S_IMODE((inbox / ob_name).stat().st_mode), 0o600)
        self.assertEqual(stat.S_IMODE((inbox / om_name).stat().st_mode), 0o600)
        self.assertEqual((inbox / om_name).read_bytes(), png_bytes)
        self.assertFalse((self.dl_dir / "Taildrop Clipboard").exists(), "RAM-only inbox must not write to disk by default")

        # Inbox listing includes both cross-OS items
        items = cs.list_inbox(cfg)
        by_name = {it["name"]: it for it in items}
        self.assertIn(ob_name, by_name)
        self.assertIn(om_name, by_name)
        self.assertEqual(by_name[ob_name]["kind"], "text")
        self.assertIn("<b>literal</b>", by_name[ob_name]["preview"])
        self.assertEqual(by_name[om_name]["kind"], "image")
        self.assertEqual(by_name[om_name]["mime"], "image/png")

    def test_put_copies_exact_bytes_and_mime_then_unlinks_and_blocks_traversal(self):
        captured_args = self.root / "wl-args.json"
        captured_data = self.root / "wl-data.bin"
        fake_wl_copy = _write_exec(
            self.bin_dir / "wl-copy",
            f"""\
            #!/usr/bin/env python3
            import json, sys
            open({str(captured_args)!r}, "w").write(json.dumps(sys.argv[1:]))
            open({str(captured_data)!r}, "wb").write(sys.stdin.buffer.read())
            """,
        )
        cfg = cs.ClipboardConfig(
            wl_copy_bin=fake_wl_copy,
            runtime_dir=self.rt_dir,
            downloads_dir=self.dl_dir,
            no_notify=True,
            spawn_reaper=False,
        )
        inbox = cs.ensure_private_dir(cfg.inbox_dir())
        img_name = f"omarchy-clipboard-{uuid.uuid4()}.webp"
        webp_bytes = b"RIFF\x12\x00\x00\x00WEBPexactbytes\x00\xff"
        (inbox / img_name).write_bytes(webp_bytes)

        # Path traversal must be rejected
        for bad in ("../etc/passwd", "sub/file.txt", "..", "not-a-clipboard.txt"):
            with self.assertRaises(ValueError):
                cs.put_inbox_item(cfg, bad)

        # Valid put copies exact bytes with exact MIME and unlinks inbox file
        res = cs.put_inbox_item(cfg, img_name)
        self.assertTrue(res["ok"])
        self.assertEqual(json.loads(captured_args.read_text()), ["--type", "image/webp"])
        self.assertEqual(captured_data.read_bytes(), webp_bytes)
        self.assertFalse((inbox / img_name).exists())

    def test_wipe_inbox_clears_inbox_and_ram_dirs(self):
        cfg = cs.ClipboardConfig(runtime_dir=self.rt_dir, downloads_dir=self.dl_dir, no_notify=True)
        inbox = cs.ensure_private_dir(cfg.inbox_dir())
        f1 = inbox / f"obuntu-clipboard-{uuid.uuid4()}.txt"
        f1.write_text("sensitive", encoding="utf-8")
        previews = cs.ensure_private_dir(self.rt_dir / "previews")
        (previews / "1.png").write_bytes(b"\x89PNG\r\n\x1a\n")
        (self.rt_dir / "qr.png").write_bytes(b"\x89PNG\r\n\x1a\n")

        res = cs.wipe_inbox(cfg)
        self.assertTrue(res["ok"])
        self.assertEqual(res["removed_inbox"], 1)
        self.assertEqual(list(inbox.iterdir()), [])
        self.assertFalse(previews.exists())
        self.assertFalse((self.rt_dir / "qr.png").exists())

    def test_ram_only_inbox_by_default_and_never_leaks_secrets_in_notification_or_preview(self):
        xdg_rt = self.root / "xdg-rt"
        xdg_rt.mkdir()
        xdg_cfg = self.root / "xdg-cfg"
        xdg_cfg.mkdir()

        captured_notify = self.root / "notify-args.json"
        captured_wl_copy = self.root / "wl-copy-data.bin"
        fake_notify = _write_exec(
            self.bin_dir / "notify-send",
            f"""\
            #!/usr/bin/env python3
            import json, sys
            open({str(captured_notify)!r}, "w").write(json.dumps(sys.argv[1:]))
            sys.stdout.write("copy\\n")
            """,
        )
        fake_wl_copy = _write_exec(
            self.bin_dir / "wl-copy",
            f"""\
            #!/usr/bin/env python3
            import sys
            open({str(captured_wl_copy)!r}, "wb").write(sys.stdin.buffer.read())
            """,
        )
        env = {
            "HOME": str(self.root),
            "XDG_RUNTIME_DIR": str(xdg_rt),
            "XDG_CONFIG_HOME": str(xdg_cfg),
            "PATH": os.environ.get("PATH", "/usr/bin:/bin"),
        }
        cfg = cs.ClipboardConfig(
            wl_copy_bin=fake_wl_copy,
            notify_send_bin=fake_notify,
            downloads_dir=self.dl_dir,
            env=env,
            no_notify=True,
            spawn_reaper=False,
        )

        # Default inbox lives strictly in RAM ($XDG_RUNTIME_DIR/obuntu-clipboard/inbox)
        self.assertEqual(cfg.inbox_dir(), xdg_rt / "obuntu-clipboard" / "inbox")

        secret_token = "ghp_secretTokenValue1234567890ABCDEF"
        secret_name = f"obuntu-clipboard-{uuid.uuid4()}.txt"
        (self.staging / secret_name).write_bytes(f"API key: {secret_token}\n".encode("utf-8"))

        recv = cs.receive_staged(cfg)
        self.assertTrue(recv["ok"])
        self.assertEqual(len(recv["clipboard"]), 1)
        self.assertTrue(recv["clipboard"][0]["has_secrets"])
        self.assertIn("GitHub token", recv["clipboard"][0]["secret_categories"])

        ram_inbox = xdg_rt / "obuntu-clipboard" / "inbox"
        self.assertEqual(stat.S_IMODE(ram_inbox.stat().st_mode), 0o700)
        self.assertTrue((ram_inbox / secret_name).is_file())
        self.assertFalse((self.dl_dir / "Taildrop Clipboard").exists())

        # Inbox listing must mask the secret preview
        listed = cs.list_inbox(cfg)
        self.assertEqual(len(listed), 1)
        self.assertTrue(listed[0]["has_secrets"])
        self.assertNotIn(secret_token, listed[0]["preview"])
        self.assertEqual(listed[0]["preview"], cs.SENSITIVE_TAILDROP_NOTICE)

        # Notification waiter must NOT leak secret in toast body, and clicking "copy" puts exact bytes + records TTL
        rc = cs.notify_wait_inbox_item(cfg, secret_name, "txt")
        self.assertEqual(rc, 0)
        notify_argv = json.loads(captured_notify.read_text())
        self.assertNotIn(secret_token, " ".join(notify_argv))
        self.assertIn(cs.SENSITIVE_TAILDROP_NOTICE, notify_argv)
        self.assertEqual(captured_wl_copy.read_bytes(), f"API key: {secret_token}\n".encode("utf-8"))
        self.assertFalse((ram_inbox / secret_name).exists())

        # Ephemeral ledger recorded 45s TTL without storing raw secret
        ledger_path = xdg_rt / "obuntu-clipboard" / "ephemeral.json"
        self.assertTrue(ledger_path.is_file())
        ledger_text = ledger_path.read_text(encoding="utf-8")
        self.assertNotIn(secret_token, ledger_text)
        ledger = json.loads(ledger_text)
        self.assertIn(cs.LIVE_CLIPBOARD_KEY, ledger)

        # Opt-in clipboard-keep-history switches inbox_dir to ~/Downloads/Taildrop Clipboard
        opt_in = xdg_cfg / "obuntu" / "clipboard-keep-history"
        opt_in.parent.mkdir(parents=True, exist_ok=True)
        opt_in.write_text("", encoding="utf-8")
        self.assertEqual(cfg.inbox_dir(), self.dl_dir / "Taildrop Clipboard")


class CliphistOperationsTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.bin_dir = self.root / "bin"
        self.bin_dir.mkdir()
        self.rt_dir = self.root / "runtime"
        self.dl_dir = self.root / "Downloads"
        self.dl_dir.mkdir()
        self.png_bytes = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDRpngdata"
        self.long_text = "x" * 4500 + " ghp_abcdefghij0123456789ABCDEFGH"

        store = {
            "10": self.long_text,
            "11": "__PNG__",
            "12": "plain note without secrets",
        }
        store_path = self.root / "store.json"
        store_path.write_text(json.dumps(store), encoding="utf-8")
        png_path = self.root / "sample.png"
        png_path.write_bytes(self.png_bytes)

        self.fake_cliphist = _write_exec(
            self.bin_dir / "cliphist",
            f"""\
            #!/usr/bin/env python3
            import json, sys
            cmd = sys.argv[1]
            store = json.loads(open({str(store_path)!r}).read())
            if cmd == "list":
                sys.stdout.write("10\\t" + store["10"][:80] + "\\n")
                sys.stdout.write("11\\t[[ binary data 42 KiB png 800x600 ]]\\n")
                sys.stdout.write("12\\t" + store["12"] + "\\n")
            elif cmd == "decode":
                eid = sys.stdin.read().split("\\t", 1)[0].strip()
                val = store[eid]
                if val == "__PNG__":
                    sys.stdout.buffer.write(open({str(png_path)!r}, "rb").read())
                else:
                    sys.stdout.buffer.write(val.encode("utf-8"))
            elif cmd == "delete":
                sys.exit(0)
            """,
        )

    def tearDown(self):
        self.tmp.cleanup()

    def test_list_and_preview_text_and_image_with_pruning(self):
        cfg = cs.ClipboardConfig(
            cliphist_bin=self.fake_cliphist, runtime_dir=self.rt_dir, downloads_dir=self.dl_dir, no_notify=True
        )
        entries = cs.list_history(cfg)
        self.assertEqual(len(entries), 3)
        self.assertEqual(entries[1]["kind"], "image")
        self.assertEqual(entries[1]["mime"], "image/png")
        self.assertIn("42 KiB", entries[1]["size_hint"])
        self.assertIn("800x600", entries[1]["size_hint"])

        # Text preview is bounded to 4000 chars but scans full text for secrets
        txt_prev = cs.preview_entry(cfg, "10")
        self.assertEqual(txt_prev["kind"], "text")
        self.assertTrue(txt_prev["truncated"])
        self.assertEqual(len(txt_prev["text"]), 4000)
        self.assertIn("GitHub token", txt_prev["secret_matches"])

        # Pre-seed 22 stale preview files and confirm pruning keeps <= 20
        previews_dir = cs.ensure_private_dir(self.rt_dir / "previews")
        base_t = time.time() - 100
        for i in range(22):
            p = previews_dir / f"old_{i}.png"
            p.write_bytes(b"old")
            os.utime(p, (base_t + i, base_t + i))

        img_prev = cs.preview_entry(cfg, "11")
        self.assertEqual(img_prev["kind"], "image")
        self.assertEqual(img_prev["mime"], "image/png")
        out_p = Path(img_prev["path"])
        self.assertEqual(out_p.read_bytes(), self.png_bytes)
        self.assertEqual(stat.S_IMODE(out_p.stat().st_mode), 0o600)
        self.assertLessEqual(len(list(previews_dir.iterdir())), cs.MAX_PREVIEW_FILES)


class EphemeralTtlOcrAndPasswordManagerTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.bin_dir = self.root / "bin"
        self.bin_dir.mkdir()
        self.rt_dir = self.root / "runtime"
        self.dl_dir = self.root / "Downloads"
        self.dl_dir.mkdir()
        self.db_path = self.root / "cliphist_db.json"
        self.db_path.write_text(json.dumps({"next_id": 1, "items": []}), encoding="utf-8")
        self.live_path = self.root / "live_clipboard.bin"
        self.live_types_path = self.root / "live_types.txt"
        self.live_hint_path = self.root / "live_hint.txt"
        self.wl_copy_calls = self.root / "wl_copy_calls.json"
        self.wl_copy_calls.write_text("[]", encoding="utf-8")

        self.fake_cliphist = _write_exec(
            self.bin_dir / "cliphist",
            f"""\
            #!/usr/bin/env python3
            import base64, json, sys
            args = sys.argv[1:]
            cmd = args[-1]
            db_path = {str(self.db_path)!r}
            db = json.loads(open(db_path).read())
            if cmd == "store":
                raw = sys.stdin.buffer.read()
                eid = str(db["next_id"])
                db["next_id"] += 1
                is_png = raw.startswith(b"\\x89PNG\\r\\n\\x1a\\n")
                summary = "[[ binary data 12 KiB png 400x200 ]]" if is_png else raw.decode("utf-8", "replace").splitlines()[0][:100]
                db["items"].insert(0, {{"id": eid, "b64": base64.b64encode(raw).decode("ascii"), "summary": summary}})
                open(db_path, "w").write(json.dumps(db))
            elif cmd == "list":
                for it in db["items"]:
                    sys.stdout.write(f"{{it['id']}}\\t{{it['summary']}}\\n")
            elif cmd == "decode":
                eid = sys.stdin.read().split("\\t", 1)[0].strip()
                for it in db["items"]:
                    if it["id"] == eid:
                        sys.stdout.buffer.write(base64.b64decode(it["b64"]))
                        sys.exit(0)
                sys.exit(1)
            elif cmd == "delete":
                eid = sys.stdin.read().split("\\t", 1)[0].strip()
                db["items"] = [it for it in db["items"] if it["id"] != eid]
                open(db_path, "w").write(json.dumps(db))
            """,
        )

        self.fake_wl_paste = _write_exec(
            self.bin_dir / "wl-paste",
            f"""\
            #!/usr/bin/env python3
            import os, sys
            args = sys.argv[1:]
            types_path = {str(self.live_types_path)!r}
            hint_path = {str(self.live_hint_path)!r}
            live_path = {str(self.live_path)!r}
            if "--list-types" in args:
                if os.path.exists(types_path):
                    sys.stdout.write(open(types_path).read())
                else:
                    sys.stdout.write("text/plain\\n")
                sys.exit(0)
            if "--type" in args:
                idx = args.index("--type")
                mime = args[idx + 1] if idx + 1 < len(args) else ""
                if mime == "x-kde-passwordManagerHint":
                    if os.path.exists(hint_path):
                        sys.stdout.write(open(hint_path).read())
                        sys.exit(0)
                    sys.exit(1)
            if os.path.exists(live_path):
                sys.stdout.buffer.write(open(live_path, "rb").read())
                sys.exit(0)
            sys.exit(1)
            """,
        )

        self.fake_wl_copy = _write_exec(
            self.bin_dir / "wl-copy",
            f"""\
            #!/usr/bin/env python3
            import json, os, sys
            calls_path = {str(self.wl_copy_calls)!r}
            live_path = {str(self.live_path)!r}
            calls = json.loads(open(calls_path).read())
            calls.append(sys.argv[1:])
            open(calls_path, "w").write(json.dumps(calls))
            if "--clear" in sys.argv[1:] and os.path.exists(live_path):
                os.unlink(live_path)
            """,
        )

    def tearDown(self):
        self.tmp.cleanup()

    def _cfg(self, **kwargs) -> cs.ClipboardConfig:
        base = dict(
            cliphist_bin=self.fake_cliphist,
            wl_copy_bin=self.fake_wl_copy,
            wl_paste_bin=self.fake_wl_paste,
            runtime_dir=self.rt_dir,
            downloads_dir=self.dl_dir,
            no_notify=True,
            spawn_reaper=False,
        )
        base.update(kwargs)
        return cs.ClipboardConfig(**base)

    def test_scan_image_secrets_ocr_and_watch_store_image_flagging(self):
        fake_tess = _write_exec(
            self.bin_dir / "tesseract",
            """\
            #!/usr/bin/env python3
            import sys
            data = sys.stdin.buffer.read()
            if not data.startswith(b"\\x89PNG"):
                sys.exit(1)
            sys.stdout.write("Key sk-ant-abcdefghijklmnop1234567890 NINO AB123456C email bob@example.com\\n")
            """,
        )
        cfg = self._cfg(tesseract_bin=fake_tess, sensitive_ttl_sec=45, ocr_scan_images=True)
        png_bytes = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDRfake-screenshot"

        # Direct scan_image_secrets returns categories without echoing secret values
        cats = cs.scan_image_secrets(png_bytes, cfg)
        self.assertIn("Anthropic key", cats)
        self.assertIn("UK NINO", cats)
        self.assertIn("Email address", cats)
        self.assertNotIn("sk-ant-", " ".join(cats))
        self.assertNotIn("bob@example.com", " ".join(cats))

        # watch-store stores image, flags source="ocr" in ephemeral.json, and masks list --json
        now = time.time()
        res = cs.watch_store(cfg, "image", png_bytes, now=now)
        self.assertTrue(res["ok"])
        self.assertTrue(res["stored"])
        self.assertTrue(res["sensitive"])
        self.assertEqual(res["source"], "ocr")
        eid = res["id"]

        ledger = json.loads((self.rt_dir / "ephemeral.json").read_text(encoding="utf-8"))
        self.assertIn(eid, ledger)
        self.assertEqual(ledger[eid]["source"], "ocr")
        self.assertIn("Anthropic key", ledger[eid]["categories"])

        entries = cs.list_history(cfg)
        self.assertEqual(len(entries), 1)
        self.assertTrue(entries[0]["has_secrets"])
        self.assertEqual(entries[0]["secret_source"], "ocr")
        self.assertIn("Sensitive image (OCR:", entries[0]["summary"])
        self.assertIsNotNone(entries[0]["expires_in_sec"])
        self.assertGreater(entries[0]["expires_in_sec"], 0)

        # Preview exposes OCR secret metadata for the QML Privacy Shield
        prev = cs.preview_entry(cfg, eid)
        self.assertTrue(prev["has_secrets"])
        self.assertEqual(prev["secret_source"], "ocr")
        self.assertIn("Anthropic key", prev["secret_matches"])

        # Missing tesseract degrades gracefully to []
        missing_cfg = self._cfg(tesseract_bin=str(self.bin_dir / "no-such-tesseract"))
        self.assertEqual(cs.scan_image_secrets(png_bytes, missing_cfg), [])

    def test_watch_store_ttl_masking_and_prune_with_live_clipboard_hash_check(self):
        cfg = self._cfg(sensitive_ttl_sec=45)
        secret_text = b"deploy token ghp_abcdefghij0123456789ABCDEFGH"
        self.live_path.write_bytes(secret_text)
        self.live_types_path.write_text("text/plain\n", encoding="utf-8")

        t0 = time.time()
        res = cs.watch_store(cfg, "text", secret_text, now=t0)
        self.assertTrue(res["stored"])
        self.assertTrue(res["sensitive"])
        eid = res["id"]

        # ephemeral.json is 0600 and NEVER stores raw secret text
        ledger_path = self.rt_dir / "ephemeral.json"
        self.assertEqual(stat.S_IMODE(ledger_path.stat().st_mode), 0o600)
        ledger_raw = ledger_path.read_text(encoding="utf-8")
        self.assertNotIn("ghp_abcdefghij", ledger_raw)
        ledger = json.loads(ledger_raw)
        self.assertIn(eid, ledger)
        self.assertEqual(ledger[eid]["source"], "text")

        # list_history masks summary and reports expires_in_sec
        listed = cs.list_history(cfg)
        self.assertEqual(len(listed), 1)
        self.assertTrue(listed[0]["has_secrets"])
        self.assertEqual(listed[0]["secret_categories"], ["GitHub token"])
        self.assertEqual(listed[0]["secret_source"], "text")
        self.assertEqual(listed[0]["summary"], "Sensitive text (GitHub token) · hidden")
        self.assertNotIn("ghp_abcdefghij", listed[0]["summary"])
        self.assertIsNotNone(listed[0]["expires_in_sec"])

        # Create a cached preview file for this entry to verify prune removes it
        previews_dir = cs.ensure_private_dir(self.rt_dir / "previews")
        cached_preview = previews_dir / f"{eid}.png"
        cached_preview.write_bytes(b"preview-data")

        # Before expiry, prune leaves everything intact
        early = cs.prune_expired(cfg, now=t0 + 10)
        self.assertEqual(early["pruned_entries"], [])
        self.assertFalse(early["cleared_live_clipboard"])
        self.assertTrue(cached_preview.exists())

        # After expiry, prune deletes from cliphist, removes preview, AND clears matching live clipboard
        expired = cs.prune_expired(cfg, now=t0 + 46)
        self.assertEqual(expired["pruned_entries"], [eid])
        self.assertTrue(expired["cleared_live_clipboard"])
        self.assertEqual(cs.list_history(cfg), [])
        self.assertFalse(cached_preview.exists())
        calls = json.loads(self.wl_copy_calls.read_text())
        self.assertIn(["--clear"], calls)

        # Now store another secret, then overwrite live clipboard with something else before expiry:
        # prune must delete history entry but NOT clear the user's new live clipboard!
        self.wl_copy_calls.write_text("[]", encoding="utf-8")
        secret2 = b"stripe rk_live_1234567890abcdef1234"
        res2 = cs.watch_store(cfg, "text", secret2, now=t0 + 100)
        self.live_path.write_bytes(b"harmless user note")
        pruned2 = cs.prune_expired(cfg, now=t0 + 150)
        self.assertEqual(pruned2["pruned_entries"], [res2["id"]])
        self.assertFalse(pruned2["cleared_live_clipboard"])
        self.assertEqual(json.loads(self.wl_copy_calls.read_text()), [])
        self.assertEqual(self.live_path.read_bytes(), b"harmless user note")

        # Expired unclaimed Taildrop inbox files are also pruned
        inbox = cs.ensure_private_dir(cfg.inbox_dir())
        old_inbox = inbox / f"obuntu-clipboard-{uuid.uuid4()}.txt"
        old_inbox.write_text("stale taildrop", encoding="utf-8")
        os.utime(old_inbox, (t0 - 400, t0 - 400))
        p_inbox = cs.prune_expired(cfg, now=t0)
        self.assertEqual(p_inbox["pruned_inbox"], 1)
        self.assertFalse(old_inbox.exists())

    def test_sensitive_ttl_zero_skips_cliphist_completely(self):
        xdg_cfg = self.root / "cfg-zero"
        (xdg_cfg / "obuntu").mkdir(parents=True)
        (xdg_cfg / "obuntu" / "clipboard.json").write_text(
            json.dumps({"sensitive_ttl_sec": 0, "ocr_scan_images": True}),
            encoding="utf-8",
        )
        env = {"HOME": str(self.root), "XDG_CONFIG_HOME": str(xdg_cfg), "PATH": os.environ.get("PATH", "")}
        cfg = self._cfg(env=env)
        self.assertEqual(cfg.get_sensitive_ttl_sec(), 0)

        secret = b"AKIAIOSFODNN7EXAMPLE"
        self.live_path.write_bytes(secret)
        t0 = time.time()
        res = cs.watch_store(cfg, "text", secret, now=t0)
        self.assertTrue(res["ok"])
        self.assertFalse(res["stored"])
        self.assertTrue(res["sensitive"])
        self.assertEqual(res["ttl_sec"], 0)
        # Never stored in cliphist
        self.assertEqual(cs.list_history(cfg), [])
        # Live clipboard still gets cleared after 45s if hash still matches
        pruned = cs.prune_expired(cfg, now=t0 + 46)
        self.assertTrue(pruned["cleared_live_clipboard"])

    def test_password_manager_hint_skips_storing_completely(self):
        cfg = self._cfg(sensitive_ttl_sec=45)
        self.live_types_path.write_text("text/plain\nx-kde-passwordManagerHint\n", encoding="utf-8")
        self.live_hint_path.write_text("secret", encoding="utf-8")

        res = cs.watch_store(cfg, "text", b"SuperSecretVaultPassword!123")
        self.assertTrue(res["ok"])
        self.assertFalse(res["stored"])
        self.assertTrue(res["skipped"])
        self.assertEqual(res["reason"], "password_manager")
        self.assertEqual(cs.list_history(cfg), [])
        self.assertFalse((self.rt_dir / "ephemeral.json").exists())


class WlCopyKeepsRunning(unittest.TestCase):
    def test_copy_does_not_wait_for_the_child_that_serves_the_clipboard(self):
        """The real wl-copy forks a child that lives until something else is copied, holding the pipes it was given."""
        with tempfile.TemporaryDirectory() as d:
            fake = Path(d) / "wl-copy"
            fake.write_text("#!/bin/sh\ncat >/dev/null\nsleep 6 &\n")
            fake.chmod(0o755)
            cfg = cs.ClipboardConfig(wl_copy_bin=str(fake))
            t = time.monotonic()
            self.assertEqual(cs._wl_copy(cfg, b"x"), (0, ""))
            self.assertLess(time.monotonic() - t, 3)

    def test_the_error_is_still_reported(self):
        with tempfile.TemporaryDirectory() as d:
            fake = Path(d) / "wl-copy"
            fake.write_text("#!/bin/sh\necho no display >&2\nexit 1\n")
            fake.chmod(0o755)
            self.assertEqual(cs._wl_copy(cs.ClipboardConfig(wl_copy_bin=str(fake)), b"x"), (1, "no display"))

if __name__ == "__main__":
    unittest.main()
