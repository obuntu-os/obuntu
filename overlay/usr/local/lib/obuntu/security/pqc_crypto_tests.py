#!/usr/bin/env python3
"""Unit and live-OpenSSL/OpenSSH tests for Obuntu PQC Cryptography & Kernel 7.0 Hardening."""
from __future__ import annotations

import json
import os
import shutil
import pathlib
import re
import stat
import subprocess
import sys
import tempfile
import unittest

LIB = pathlib.Path(__file__).resolve().parent.parent
if str(LIB) not in sys.path:
    sys.path.insert(0, str(LIB))

from security import pqc_crypto  # noqa: E402

# Locate overlay/ root (works inside repo checkout and skips overlay-only checks if installed)
OVERLAY = pathlib.Path(__file__).resolve().parents[5]
REPO_ROOT = OVERLAY.parent
OBUNTU_CRYPTO_BIN = OVERLAY / "usr/local/bin/obuntu-crypto"


class PqcCryptoRoundTripTests(unittest.TestCase):
    """Real end-to-end OpenSSL 3.5.5 ML-KEM-768 encryption and ML-DSA-65 signing tests."""

    def test_mlkem768_encrypt_decrypt_roundtrip_and_tamper_fail_closed(self):
        with tempfile.TemporaryDirectory(prefix="obuntu-pqc-test-") as td:
            p = pathlib.Path(td)
            prefix = p / "alice"
            kp = pqc_crypto.keygen("ML-KEM-768", prefix)
            priv = pathlib.Path(kp["private_key"])
            pub = pathlib.Path(kp["public_key"])

            self.assertEqual(stat.S_IMODE(priv.stat().st_mode), 0o600)
            self.assertEqual(stat.S_IMODE(pub.stat().st_mode), 0o644)

            plain = p / "secret.bin"
            payload = b"Obuntu Post-Quantum Payload!\n" + os.urandom(4096)
            plain.write_bytes(payload)

            enc = p / "secret.bin.obpq"
            enc_info = pqc_crypto.encrypt_file(pub, plain, enc)
            self.assertEqual(enc_info["alg"], "ML-KEM-768")
            self.assertEqual(enc_info["cipher"], "AES-256-GCM")
            self.assertTrue(enc.read_bytes().startswith(b"OBPQ"))

            dec = p / "secret.dec"
            dec_info = pqc_crypto.decrypt_file(priv, enc, dec)
            self.assertEqual(dec_info["alg"], "ML-KEM-768")
            self.assertEqual(dec.read_bytes(), payload)
            self.assertEqual(stat.S_IMODE(dec.stat().st_mode), 0o600)

            # Tamper test 1: flip 1 byte in ciphertext -> decrypt MUST fail and write NO output
            tampered_ct = bytearray(enc.read_bytes())
            tampered_ct[-5] ^= 0x01
            bad_ct_file = p / "tampered_ct.obpq"
            bad_ct_file.write_bytes(bytes(tampered_ct))
            bad_out = p / "must-not-exist-1"
            with self.assertRaises(pqc_crypto.CryptoError):
                pqc_crypto.decrypt_file(priv, bad_ct_file, bad_out)
            self.assertFalse(bad_out.exists(), "Decryption must fail closed and write no output on ciphertext tamper")

            # Tamper test 2: wrong recipient private key -> decrypt MUST fail and write NO output
            bob = pqc_crypto.keygen("ML-KEM-768", p / "bob")
            bad_out2 = p / "must-not-exist-2"
            with self.assertRaises(pqc_crypto.CryptoError):
                pqc_crypto.decrypt_file(bob["private_key"], enc, bad_out2)
            self.assertFalse(bad_out2.exists(), "Decryption must fail closed with wrong private key")

            # Empty file round-trip
            empty = p / "empty.txt"
            empty.write_bytes(b"")
            empty_enc = p / "empty.txt.obpq"
            empty_dec = p / "empty.dec"
            pqc_crypto.encrypt_file(pub, empty, empty_enc)
            pqc_crypto.decrypt_file(priv, empty_enc, empty_dec)
            self.assertEqual(empty_dec.read_bytes(), b"")

    def test_mldsa65_sign_verify_roundtrip_and_tamper_fail_closed(self):
        with tempfile.TemporaryDirectory(prefix="obuntu-mldsa-test-") as td:
            p = pathlib.Path(td)
            kp = pqc_crypto.keygen("ML-DSA-65", p / "signer")
            priv = pathlib.Path(kp["private_key"])
            pub = pathlib.Path(kp["public_key"])
            self.assertEqual(stat.S_IMODE(priv.stat().st_mode), 0o600)
            self.assertEqual(stat.S_IMODE(pub.stat().st_mode), 0o644)

            doc = p / "release.txt"
            doc.write_bytes(b"obuntu-workstation 26.04.1 sha256=deadbeef\n")
            sig = p / "release.txt.sig"

            sres = pqc_crypto.sign_file(priv, doc, sig)
            self.assertEqual(sres["alg"], "ML-DSA-65")
            self.assertGreater(sres["signature_bytes"], 1000)

            vres = pqc_crypto.verify_file(pub, doc, sig)
            self.assertTrue(vres["ok"], vres)

            # Tamper 1 byte in message -> verify MUST fail closed
            doc.write_bytes(b"obuntu-workstation 26.04.1 sha256=deadbeee\n")
            vres_bad = pqc_crypto.verify_file(pub, doc, sig)
            self.assertFalse(vres_bad["ok"])

            # CLI exit code MUST be 1 on tampered message
            rc = pqc_crypto.main(["verify", "--pub", str(pub), str(doc), "--sig", str(sig)])
            self.assertEqual(rc, 1)


class OpenSslPolicyTests(unittest.TestCase):
    def test_openssl_pqc_config_valid_standalone_and_idempotent_apply(self):
        policy = OVERLAY / "etc/ssl/obuntu-pqc.cnf"
        self.assertTrue(policy.is_file(), f"missing {policy}")

        env = dict(os.environ)
        env["OPENSSL_CONF"] = str(policy)
        r_ver = subprocess.run(["openssl", "version"], env=env, capture_output=True, text=True)
        self.assertEqual(r_ver.returncode, 0, r_ver.stderr)
        self.assertIn("OpenSSL 3.", r_ver.stdout)

        r_sc = subprocess.run(["openssl", "s_client", "-help"], env=env, capture_output=True, text=True)
        self.assertEqual(r_sc.returncode, 0, r_sc.stderr)

        ok, detail = pqc_crypto.validate_openssl_config(policy)
        self.assertTrue(ok, detail)

        # Idempotent apply via conf.d (Ubuntu 26.04 style, never modifies openssl.cnf)
        with tempfile.TemporaryDirectory(prefix="obuntu-ssl-apply-") as td:
            t = pathlib.Path(td)
            conf_d = t / "openssl.conf.d"
            conf_d.mkdir()
            cnf = t / "openssl.cnf"
            orig_cnf = (
                "openssl_conf = openssl_init\n"
                "[openssl_init]\n"
                "providers = provider_sect\n"
                "[provider_sect]\n"
                "default = default_sect\n"
                "[default_sect]\n"
                "activate = 1\n"
                f".include {conf_d}\n"
            )
            cnf.write_text(orig_cnf, encoding="utf-8")

            r1 = pqc_crypto.apply_openssl_policy(policy_path=policy, openssl_cnf=cnf, conf_d=conf_d)
            self.assertTrue(r1["ok"])
            self.assertEqual(r1["method"], "conf.d")
            self.assertTrue(r1["changed"])
            # /etc/ssl/openssl.cnf itself remains untouched!
            self.assertEqual(cnf.read_text(encoding="utf-8"), orig_cnf)

            r2 = pqc_crypto.apply_openssl_policy(policy_path=policy, openssl_cnf=cnf, conf_d=conf_d)
            self.assertTrue(r2["ok"])
            self.assertFalse(r2["changed"])

            # Combined config loads cleanly in Python ssl
            ok_combined, detail_combined = pqc_crypto.validate_openssl_config(cnf)
            self.assertTrue(ok_combined, detail_combined)

            # Fallback `.include` path when conf.d is absent
            cnf2 = t / "openssl_legacy.cnf"
            cnf2.write_text(orig_cnf.replace(f".include {conf_d}\n", ""), encoding="utf-8")
            r3 = pqc_crypto.apply_openssl_policy(policy_path=policy, openssl_cnf=cnf2, conf_d=t / "missing_d")
            self.assertTrue(r3["ok"])
            self.assertEqual(r3["method"], "include")
            self.assertTrue(r3["changed"])
            self.assertIn(f".include {policy}", cnf2.read_text(encoding="utf-8"))
            r4 = pqc_crypto.apply_openssl_policy(policy_path=policy, openssl_cnf=cnf2, conf_d=t / "missing_d")
            self.assertFalse(r4["changed"])


class OpenSshPolicyTests(unittest.TestCase):
    def test_ssh_client_pqc_config_enforces_mlkem_first_and_strips_weak_algos(self):
        client_cfg = OVERLAY / "etc/ssh/ssh_config.d/99-obuntu-pqc.conf"
        server_cfg = OVERLAY / "etc/ssh/sshd_config.d/99-obuntu-pqc.conf"
        self.assertTrue(client_cfg.is_file())
        self.assertTrue(server_cfg.is_file())

        # Verify client config statically (always runs, even in minimal containers without openssh-client)
        ctext = "\n".join(
            ln for ln in client_cfg.read_text(encoding="utf-8").splitlines()
            if ln.strip() and not ln.strip().startswith("#")
        )
        self.assertIn("KexAlgorithms mlkem768x25519-sha256", ctext)
        self.assertIn("sntrup761x25519-sha512", ctext)
        for weak in ("hmac-sha1", "umac-64", "aes128-ctr", "diffie-hellman-group14-sha256"):
            self.assertNotIn(weak, ctext)

        if shutil.which("ssh"):
            r = subprocess.run(
                ["ssh", "-F", str(client_cfg), "-G", "localhost"],
                capture_output=True,
                text=True,
            )
            self.assertEqual(r.returncode, 0, r.stderr)
            opts = {}
            for line in r.stdout.splitlines():
                parts = line.split(None, 1)
                if len(parts) == 2:
                    opts[parts[0].lower()] = parts[1].strip()

            kex = opts["kexalgorithms"].split(",")
            macs = opts["macs"].split(",")
            ciphers = opts["ciphers"].split(",")

            self.assertEqual(kex[0], "mlkem768x25519-sha256")
            self.assertIn("sntrup761x25519-sha512", kex)
            self.assertNotIn("diffie-hellman-group14-sha256", kex)
            self.assertNotIn("hmac-sha1", macs)
            self.assertNotIn("umac-64@openssh.com", macs)
            self.assertNotIn("aes128-ctr", ciphers)

        # Verify server config matches hardened KEX/Ciphers/MACs and strips weak algorithms
        stext = "\n".join(
            ln for ln in server_cfg.read_text(encoding="utf-8").splitlines()
            if ln.strip() and not ln.strip().startswith("#")
        )
        self.assertIn("KexAlgorithms mlkem768x25519-sha256", stext)
        for weak in ("hmac-sha1", "umac-64", "aes128-ctr", "diffie-hellman-group14-sha256"):
            self.assertNotIn(weak, stext)

    def test_strict_ssh_mode_toggle_creates_and_removes_override(self):
        with tempfile.TemporaryDirectory(prefix="obuntu-ssh-mode-") as td:
            t = pathlib.Path(td)
            c_dir = t / "ssh_config.d"
            s_dir = t / "sshd_config.d"
            c_dir.mkdir()
            s_dir.mkdir()
            c_strict = c_dir / "99-obuntu-pqc-strict.conf"
            s_strict = s_dir / "99-obuntu-pqc-strict.conf"

            res_strict = pqc_crypto.set_pqc_mode(
                "strict",
                ssh_client_strict=c_strict,
                ssh_server_strict=s_strict,
                apply_ssl=False,
            )
            self.assertEqual(res_strict["mode"], "strict")
            self.assertTrue(c_strict.is_file())
            self.assertTrue(s_strict.is_file())

            self.assertIn("KexAlgorithms mlkem768x25519-sha256,sntrup761x25519-sha512", c_strict.read_text(encoding="utf-8"))
            self.assertIn("KexAlgorithms mlkem768x25519-sha256,sntrup761x25519-sha512", s_strict.read_text(encoding="utf-8"))

            # Validate strict client config directly with `ssh -F ... -G localhost` when openssh-client is installed
            if shutil.which("ssh"):
                r = subprocess.run(["ssh", "-F", str(c_strict), "-G", "localhost"], capture_output=True, text=True)
                self.assertEqual(r.returncode, 0, r.stderr)
                kex_line = [ln for ln in r.stdout.splitlines() if ln.lower().startswith("kexalgorithms ")][0]
                self.assertEqual(kex_line.split()[1], "mlkem768x25519-sha256,sntrup761x25519-sha512")

            res_bal = pqc_crypto.set_pqc_mode(
                "balanced",
                ssh_client_strict=c_strict,
                ssh_server_strict=s_strict,
                apply_ssl=False,
            )
            self.assertEqual(res_bal["mode"], "balanced")
            self.assertFalse(c_strict.exists())
            self.assertFalse(s_strict.exists())


class Kernel7HardeningConfigTests(unittest.TestCase):
    def test_sysctl_ceplus_preserves_existing_and_adds_kernel7_knobs(self):
        cfg = OVERLAY / "etc/sysctl.d/99-obuntu-ceplus.conf"
        text = cfg.read_text(encoding="utf-8")

        # Preserve existing CE+ lines
        for existing in (
            "kernel.kptr_restrict = 2",
            "kernel.dmesg_restrict = 1",
            "kernel.yama.ptrace_scope = 1",
            "kernel.unprivileged_bpf_disabled = 1",
            "fs.suid_dumpable = 0",
            "net.ipv4.tcp_syncookies = 1",
        ):
            self.assertIn(existing, text)

        # Verify new Kernel 7.0 hardening knobs
        for added in (
            "kernel.kexec_load_disabled = 1",
            "net.core.bpf_jit_harden = 2",
            "kernel.perf_event_paranoid = 3",
            "kernel.sysrq = 0",
            "-vm.mmap_rnd_bits = 32",
            "-vm.mmap_rnd_compat_bits = 16",
        ):
            self.assertIn(added, text)

    def test_modprobe_blacklist_blocks_obsolete_and_preserves_essentials(self):
        cfg = OVERLAY / "etc/modprobe.d/99-obuntu-hardening.conf"
        text = cfg.read_text(encoding="utf-8")

        installed_false = set(re.findall(r"^\s*install\s+(\S+)\s+/bin/false\s*$", text, re.M))
        blacklisted = set(re.findall(r"^\s*blacklist\s+(\S+)\s*$", text, re.M))

        required_blocked = {
            "dccp", "sctp", "rds", "tipc", "n-hdlc", "ax25", "netrom", "x25", "rose",
            "decnet", "econet", "af_802154", "ipx", "appletalk", "psnap", "p8023",
            "p8022", "can", "atm", "cramfs", "freevxfs", "jffs2", "hfs", "hfsplus",
            "udf", "firewire-core", "firewire-ohci",
        }
        self.assertEqual(installed_false, required_blocked)
        self.assertEqual(blacklisted, required_blocked)

        must_not_touch = {
            "usb_storage", "usb-storage", "btusb", "nvidia", "kvm", "kvm_intel", "kvm_amd",
            "vfat", "exfat", "ntfs3", "ext4", "btrfs", "overlay", "wireguard", "zram",
        }
        self.assertEqual(blacklisted & must_not_touch, set())
        self.assertEqual(installed_false & must_not_touch, set())

    def test_grub_hardening_cfg_balanced_and_strict_flags(self):
        cfg = OVERLAY / "etc/default/grub.d/99-obuntu-hardening.cfg"
        self.assertTrue(cfg.is_file())

        # Syntax check
        r_syn = subprocess.run(["sh", "-n", str(cfg)], capture_output=True, text=True)
        self.assertEqual(r_syn.returncode, 0, r_syn.stderr)

        # Balanced mode: all 7 flags appended once, idempotent if sourced twice
        r_bal = subprocess.run(
            [
                "sh",
                "-c",
                f'GRUB_CMDLINE_LINUX_DEFAULT="quiet splash"; . "{cfg}"; . "{cfg}"; printf "%s" "$GRUB_CMDLINE_LINUX_DEFAULT"',
            ],
            capture_output=True,
            text=True,
        )
        self.assertEqual(r_bal.returncode, 0, r_bal.stderr)
        tokens = r_bal.stdout.split()
        for flag in pqc_crypto.EXPECTED_BOOT_PARAMS_BALANCED:
            self.assertEqual(tokens.count(flag), 1, f"expected {flag} once in {tokens}")

        # Verify strict mode support is wired in the script
        cfg_text = cfg.read_text(encoding="utf-8")
        self.assertIn("/etc/obuntu/kernel-hardening.mode", cfg_text)
        self.assertIn("init_on_free=1", cfg_text)


class AuditAndCliTests(unittest.TestCase):
    def test_audit_json_schema(self):
        r = subprocess.run(
            [str(OBUNTU_CRYPTO_BIN), "audit", "--json"],
            capture_output=True,
            text=True,
        )
        self.assertEqual(r.returncode, 0, r.stderr)
        data = json.loads(r.stdout)

        for key in ("summary", "mode", "tls", "ssh", "disk", "kernel", "vpn"):
            self.assertIn(key, data)
        self.assertIn(data["mode"]["pqc"], ("balanced", "strict"))
        self.assertIn(data["mode"]["kernel"], ("balanced", "strict"))

        # TLS checks
        self.assertIn("ML-KEM-768", data["tls"]["ml_kem"])
        self.assertIn("X25519MLKEM768", data["tls"]["ml_kem"])
        self.assertIn("ML-DSA-65", data["tls"]["ml_dsa"])
        self.assertGreater(len(data["tls"]["slh_dsa"]), 0)

        # SSH checks
        self.assertIsInstance(data["ssh"]["active_kex"], list)
        self.assertIn("pqc_kex_first", data["ssh"])

        # Disk checks
        self.assertIsInstance(data["disk"]["luks2_active"], bool)
        self.assertIsInstance(data["disk"]["mappings"], list)

        # Kernel checks
        self.assertIn("lockdown", data["kernel"])
        self.assertIn("landlock", data["kernel"])
        self.assertIn("apparmor", data["kernel"])
        self.assertIn("sysctls", data["kernel"])
        self.assertIn("kernel.kexec_load_disabled", data["kernel"]["sysctls"])

        # VPN checks
        self.assertEqual(data["vpn"]["pqc_status"], "classical")
        self.assertIn("Rosenpass", data["vpn"]["recommendation"])

    def test_deb_packaging_classifies_pqc_and_kernel7_files_into_obuntu_core(self):
        script = REPO_ROOT / "scripts/build-obuntu-debs.sh"
        if not script.is_file():
            self.skipTest("scripts/build-obuntu-debs.sh not present outside repo")
        text = script.read_text(encoding="utf-8")
        # Extract classify() function from build-obuntu-debs.sh and evaluate it directly
        m = re.search(r"(POSTINST_MANAGED = \{.*?\n\ndef classify\(rel: str\).*?return \"obuntu-core\")", text, re.S)
        self.assertIsNotNone(m, "classify() block not found in build-obuntu-debs.sh")
        ns: dict = {}
        exec(m.group(1), ns)
        classify = ns["classify"]
        for rel in (
            "etc/ssl/obuntu-pqc.cnf",
            "etc/ssh/ssh_config.d/99-obuntu-pqc.conf",
            "etc/ssh/sshd_config.d/99-obuntu-pqc.conf",
            "etc/modprobe.d/99-obuntu-hardening.conf",
            "etc/default/grub.d/99-obuntu-hardening.cfg",
            "usr/local/bin/obuntu-crypto",
            "usr/local/lib/obuntu/security/pqc_crypto.py",
        ):
            self.assertEqual(classify(rel), "obuntu-core", f"{rel} should classify into obuntu-core")


if __name__ == "__main__":
    unittest.main()
