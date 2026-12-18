#!/usr/bin/env python3
"""Hermetic unit tests for LUKS2 post-quantum audit, ISO installer config,
WireGuard PQ PSK / ML-KEM-768 exchange, Rosenpass template, and obuntu-vpn pqc-psk/pqc-status.
"""
from __future__ import annotations

import pathlib as _pl  # noqa: E402
import sys as _sys  # noqa: E402

_testenv_dir = next(
    (p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file()),
    None,
)
if _testenv_dir is not None and str(_testenv_dir) not in _sys.path:
    _sys.path.insert(0, str(_testenv_dir))
    import obuntu_testenv  # noqa: E402,F401

import base64
import importlib.machinery
import importlib.util
import io
import json
import os
import pathlib
import stat
import subprocess
import sys
import tempfile
import tomllib
import unittest
from unittest import mock

LIB = pathlib.Path(__file__).resolve().parent.parent
if str(LIB) not in sys.path:
    sys.path.insert(0, str(LIB))

from security import pqc_crypto  # noqa: E402

OVERLAY = pathlib.Path(__file__).resolve().parents[5]
REPO_ROOT = OVERLAY.parent
OBUNTU_CRYPTO_BIN = OVERLAY / "usr/local/bin/obuntu-crypto"
OBUNTU_VPN_BIN = OVERLAY / "usr/local/bin/obuntu-vpn"
ISO_AUTOINSTALL = REPO_ROOT / "iso/autoinstall/user-data"
ISO_INSTALLER = REPO_ROOT / "iso/installer/obuntu-installer"


def _cp(argv: list[str], stdout: str = "", stderr: str = "", rc: int = 0) -> subprocess.CompletedProcess[str]:
    return subprocess.CompletedProcess(argv, rc, stdout=stdout, stderr=stderr)


# Valid Curtin CURTIN-DMCRYPT / Subiquity DM_Crypt schema keys
CURTIN_DMCRYPT_VALID_KEYS = frozenset({
    "id", "type", "volume", "dm_name", "key", "keyfile", "path", "preserve",
})


class Luks2AuditParserTests(unittest.TestCase):
    """LUKS2 cryptsetup status/luksDump parsing & Grover PQ symmetric strength tests."""

    STATUS_512 = (
        "/dev/mapper/dm_crypt-0 is active and is in use.\n"
        "  type:    LUKS2\n"
        "  cipher:  aes-xts-plain64\n"
        "  keysize: 512 [bits]\n"
        "  key location: keyring\n"
        "  device:  /dev/nvme0n1p3\n"
        "  sector size:  512\n"
        "  offset:  32768 sectors\n"
        "  size:    996147200 sectors\n"
        "  mode:    read/write\n"
    )

    DUMP_512_ARGON2ID = (
        "LUKS header information\n"
        "Version:       \t2\n"
        "Epoch:         \t3\n"
        "Data segments:\n"
        "  0: crypt\n"
        "\toffset: 16777216 [bytes]\n"
        "\tlength: (whole device)\n"
        "\tcipher: aes-xts-plain64\n"
        "\tsector: 512 [bytes]\n"
        "Keyslots:\n"
        "  0: luks2\n"
        "\tKey:        512 bits\n"
        "\tPriority:   normal\n"
        "\tCipher:     aes-xts-plain64\n"
        "\tCipher key: 512 bits\n"
        "\tPBKDF:      argon2id\n"
        "\tTime cost:  6\n"
        "\tMemory:     1048576\n"
        "\tThreads:    4\n"
        "Digests:\n"
        "  0: pbkdf2\n"
        "\tHash:       sha512\n"
    )

    STATUS_256 = (
        "/dev/mapper/dm_crypt-0 is active and is in use.\n"
        "  type:    LUKS2\n"
        "  cipher:  aes-xts-plain64\n"
        "  keysize: 256 bits\n"
        "  device:  /dev/vda3\n"
    )

    DUMP_256_ARGON2ID = (
        "LUKS header information\n"
        "Version:       \t2\n"
        "Data segments:\n"
        "  0: crypt\n"
        "\tcipher: aes-xts-plain64\n"
        "Keyslots:\n"
        "  0: luks2\n"
        "\tKey:        256 bits\n"
        "\tCipher:     aes-xts-plain64\n"
        "\tPBKDF:      argon2id\n"
        "Digests:\n"
        "  0: pbkdf2\n"
        "\tHash:       sha256\n"
    )

    DUMP_512_PBKDF2 = (
        "LUKS header information\n"
        "Version:       \t2\n"
        "Data segments:\n"
        "  0: crypt\n"
        "\tcipher: aes-xts-plain64\n"
        "Keyslots:\n"
        "  0: luks2\n"
        "\tKey:        512 bits\n"
        "\tPBKDF:      pbkdf2\n"
        "\tHash:       sha256\n"
    )

    def _make_fake_sys_block(self, root: pathlib.Path, dm_name: str = "dm_crypt-0", uuid: str = "CRYPT-LUKS2-abcdef-dm_crypt-0") -> pathlib.Path:
        sys_block = root / "sys_block"
        dm_dir = sys_block / "dm-0" / "dm"
        dm_dir.mkdir(parents=True)
        (dm_dir / "uuid").write_text(uuid + "\n", encoding="utf-8")
        (dm_dir / "name").write_text(dm_name + "\n", encoding="utf-8")
        return sys_block

    def test_luks2_512bit_xts_argon2id_is_pq_ready_128_bits(self):
        with tempfile.TemporaryDirectory(prefix="obuntu-luks512-") as td:
            sys_block = self._make_fake_sys_block(pathlib.Path(td))

            def fake_runner(argv: list[str]) -> subprocess.CompletedProcess[str]:
                if argv[:2] == ["/sbin/cryptsetup", "status"]:
                    return _cp(argv, stdout=self.STATUS_512)
                if argv[:2] == ["/sbin/cryptsetup", "luksDump"]:
                    return _cp(argv, stdout=self.DUMP_512_ARGON2ID)
                if argv[0] == "/bin/lsblk":
                    return _cp(argv, stdout="/dev/nvme0n1p3 crypto_LUKS\n")
                return _cp(argv, rc=1)

            rep = pqc_crypto._audit_disk(
                sys_block=sys_block,
                runner=fake_runner,
                cryptsetup_bin="/sbin/cryptsetup",
                lsblk_bin="/bin/lsblk",
            )
            self.assertTrue(rep["luks2_active"])
            self.assertTrue(rep["pq_ready"])
            self.assertTrue(rep["grover_resistant_ready"])
            self.assertEqual(len(rep["mappings"]), 1)
            m = rep["mappings"][0]
            self.assertEqual(m["cipher"], "aes-xts-plain64")
            self.assertEqual(m["keysize_bits"], 512)
            self.assertEqual(m["key_bits"], 512)
            self.assertEqual(m["pbkdf"], "argon2id")
            self.assertEqual(m["hash"], "sha512")
            self.assertEqual(m["pq_symmetric_bits"], 128)
            self.assertTrue(m["pq_ready"])

    def test_luks2_256bit_xts_is_not_pq_ready_64_bits(self):
        with tempfile.TemporaryDirectory(prefix="obuntu-luks256-") as td:
            sys_block = self._make_fake_sys_block(pathlib.Path(td))

            def fake_runner(argv: list[str]) -> subprocess.CompletedProcess[str]:
                if argv[:2] == ["/sbin/cryptsetup", "status"]:
                    return _cp(argv, stdout=self.STATUS_256)
                if argv[:2] == ["/sbin/cryptsetup", "luksDump"]:
                    return _cp(argv, stdout=self.DUMP_256_ARGON2ID)
                if argv[0] == "/bin/lsblk":
                    return _cp(argv, stdout="/dev/vda3 crypto_LUKS\n")
                return _cp(argv, rc=1)

            rep = pqc_crypto._audit_disk(
                sys_block=sys_block,
                runner=fake_runner,
                cryptsetup_bin="/sbin/cryptsetup",
                lsblk_bin="/bin/lsblk",
            )
            self.assertTrue(rep["luks2_active"])
            self.assertFalse(rep["pq_ready"])
            self.assertFalse(rep["grover_resistant_ready"])
            m = rep["mappings"][0]
            self.assertEqual(m["cipher"], "aes-xts-plain64")
            self.assertEqual(m["keysize_bits"], 256)
            self.assertEqual(m["pq_symmetric_bits"], 64)
            self.assertFalse(m["pq_ready"])

    def test_luks2_512bit_with_pbkdf2_only_is_not_pq_ready(self):
        with tempfile.TemporaryDirectory(prefix="obuntu-lukspbkdf2-") as td:
            sys_block = self._make_fake_sys_block(pathlib.Path(td))

            def fake_runner(argv: list[str]) -> subprocess.CompletedProcess[str]:
                if argv[:2] == ["/sbin/cryptsetup", "status"]:
                    return _cp(argv, stdout=self.STATUS_512)
                if argv[:2] == ["/sbin/cryptsetup", "luksDump"]:
                    return _cp(argv, stdout=self.DUMP_512_PBKDF2)
                return _cp(argv, stdout="")

            rep = pqc_crypto._audit_disk(
                sys_block=sys_block,
                runner=fake_runner,
                cryptsetup_bin="/sbin/cryptsetup",
                lsblk_bin="",
            )
            m = rep["mappings"][0]
            self.assertEqual(m["pq_symmetric_bits"], 128)
            self.assertEqual(m["pbkdf"], "pbkdf2")
            self.assertFalse(m["pq_ready"])
            self.assertFalse(rep["pq_ready"])


class IsoAutoinstallLuks2Tests(unittest.TestCase):
    """ISO installer & autoinstall LUKS2 Subiquity/Curtin schema compatibility tests."""

    def test_autoinstall_user_data_valid_yaml_and_luks2_audit_late_commands(self):
        if not ISO_AUTOINSTALL.is_file():
            self.skipTest("iso/autoinstall/user-data not present outside repo checkout")
        import yaml

        raw = ISO_AUTOINSTALL.read_text(encoding="utf-8")
        self.assertTrue(raw.startswith("#cloud-config"))
        doc = yaml.safe_load(raw)
        cfg = doc["autoinstall"]
        self.assertEqual(cfg["storage"]["layout"]["name"], "lvm")
        late = [str(c) for c in cfg["late-commands"]]
        self.assertTrue(any("cryptsetup luksDump" in c and "CRYPT-LUKS2-" in c for c in late), late)
        self.assertTrue(any("obuntu-crypto audit --json" in c for c in late), late)

    def test_obuntu_installer_write_config_dm_crypt_strict_curtin_schema(self):
        if not (ISO_INSTALLER.is_file() and ISO_AUTOINSTALL.is_file()):
            self.skipTest("ISO installer files not present outside repo checkout")
        import yaml

        with tempfile.TemporaryDirectory(prefix="obuntu-iso-luks-") as td:
            ai = pathlib.Path(td) / "autoinstall.yaml"
            ai.write_text(ISO_AUTOINSTALL.read_text(encoding="utf-8"), encoding="utf-8")

            env = dict(os.environ)
            env.update({
                "OBUNTU_AUTOINSTALL": str(ai),
                "OBI_USERNAME": "alice",
                "OBI_HOSTNAME": "obuntu-pq",
                "OBI_PASSWORD_HASH": "$6$salt$hash",
                "OBI_DISK": "/dev/nvme0n1",
                "OBI_ENCRYPT": "1",
                "OBI_LUKS_PASSWORD": "test-passphrase-123",
                "OBI_FS": "btrfs",
                "OBI_APP_SET": "bare",
            })
            r = subprocess.run(["bash", str(ISO_INSTALLER), "write-config"], env=env, capture_output=True, text=True)
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertEqual(stat.S_IMODE(ai.stat().st_mode), 0o600)

            doc = yaml.safe_load(ai.read_text(encoding="utf-8"))
            cfg = doc["autoinstall"]
            acts = cfg["storage"]["config"]
            dm_entries = [a for a in acts if a.get("type") == "dm_crypt"]
            self.assertEqual(len(dm_entries), 1)
            dm = dm_entries[0]

            # Must strictly comply with Curtin CURTIN-DMCRYPT (additionalProperties: false) & Subiquity DM_Crypt
            unknown_keys = set(dm.keys()) - CURTIN_DMCRYPT_VALID_KEYS
            self.assertEqual(unknown_keys, set(), f"Unsupported Subiquity/Curtin dm_crypt keys: {unknown_keys}")
            self.assertEqual(dm["volume"], "rootpart")
            self.assertEqual(dm["dm_name"], "dm_crypt-0")
            self.assertFalse(dm["preserve"])

            # Late-command LUKS2 PQ audit step is preserved
            late = [str(c) for c in cfg["late-commands"]]
            self.assertTrue(any("cryptsetup luksDump" in c for c in late))
            self.assertTrue(any("obuntu-crypto audit --json" in c for c in late))


class WgPskAndExchangeTests(unittest.TestCase):
    """obuntu-crypto wg-psk, Rosenpass TOML template, and real ML-KEM-768 wg-exchange tests."""

    def test_wg_psk_generates_valid_44char_32byte_key_with_0600_perms(self):
        with tempfile.TemporaryDirectory(prefix="obuntu-wgpsk-") as td:
            out_file = pathlib.Path(td) / "tunnel.psk"
            r = subprocess.run(
                [str(OBUNTU_CRYPTO_BIN), "wg-psk", "--out", str(out_file)],
                capture_output=True,
                text=True,
            )
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertTrue(out_file.is_file())
            self.assertEqual(stat.S_IMODE(out_file.stat().st_mode), 0o600)

            psk = out_file.read_text(encoding="utf-8").strip()
            self.assertEqual(len(psk), 44)
            self.assertEqual(len(base64.b64decode(psk, validate=True)), 32)
            # Raw secret must not be printed to stdout when --out is given
            self.assertNotIn(psk, r.stdout)

            # Without --out: prints raw 44-char WireGuard PSK directly
            r2 = subprocess.run(
                [str(OBUNTU_CRYPTO_BIN), "wg-psk"],
                capture_output=True,
                text=True,
            )
            self.assertEqual(r2.returncode, 0, r2.stderr)
            psk2 = r2.stdout.strip()
            self.assertEqual(len(psk2), 44)
            self.assertEqual(len(base64.b64decode(psk2, validate=True)), 32)
            self.assertNotEqual(psk, psk2)

    def test_wg_psk_peer_config_renders_peer_section(self):
        peer_pub = base64.b64encode(os.urandom(32)).decode("ascii")
        r = subprocess.run(
            [str(OBUNTU_CRYPTO_BIN), "wg-psk", "--peer-config", peer_pub],
            capture_output=True,
            text=True,
        )
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("[Peer]", r.stdout)
        self.assertIn(f"PublicKey = {peer_pub}", r.stdout)
        self.assertIn("PresharedKey = ", r.stdout)

    def test_wg_psk_rotator_template_renders_valid_rosenpass_toml(self):
        r = subprocess.run(
            [str(OBUNTU_CRYPTO_BIN), "wg-psk", "--rotator-template"],
            capture_output=True,
            text=True,
        )
        self.assertEqual(r.returncode, 0, r.stderr)
        parsed = tomllib.loads(r.stdout)
        self.assertEqual(parsed["public_key"], "/etc/rosenpass/pqpk")
        self.assertEqual(parsed["secret_key"], "/etc/rosenpass/pqsk")
        self.assertIsInstance(parsed["listen"], list)
        self.assertEqual(len(parsed["peers"]), 1)
        self.assertIn("public_key", parsed["peers"][0])
        self.assertIn("endpoint", parsed["peers"][0])
        self.assertIn("key_out", parsed["peers"][0])
        self.assertIn("rosenpass.service", r.stdout)

        # Also validate with --peer-config populated
        peer_pub = base64.b64encode(os.urandom(32)).decode("ascii")
        r2 = subprocess.run(
            [str(OBUNTU_CRYPTO_BIN), "wg-psk", "--rotator-template", "--peer-config", peer_pub],
            capture_output=True,
            text=True,
        )
        self.assertEqual(r2.returncode, 0, r2.stderr)
        parsed2 = tomllib.loads(r2.stdout)
        self.assertEqual(parsed2["peers"][0]["peer"], peer_pub)

    def test_wg_exchange_mlkem768_end_to_end_and_tamper_fail_closed(self):
        with tempfile.TemporaryDirectory(prefix="obuntu-wgex-") as td:
            p = pathlib.Path(td)
            bob = pqc_crypto.keygen("ML-KEM-768", p / "bob")
            eve = pqc_crypto.keygen("ML-KEM-768", p / "eve")

            env_file = p / "wg-psk.obpq"
            alice_psk_file = p / "alice.psk"
            bob_psk_file = p / "bob.psk"

            # Alice wraps a fresh 256-bit WireGuard PSK for Bob's ML-KEM-768 public key
            r_wrap = subprocess.run(
                [
                    str(OBUNTU_CRYPTO_BIN),
                    "wg-exchange",
                    "wrap",
                    "--pub",
                    bob["public_key"],
                    "--out",
                    str(env_file),
                    "--psk-out",
                    str(alice_psk_file),
                    "--json",
                ],
                capture_output=True,
                text=True,
            )
            self.assertEqual(r_wrap.returncode, 0, r_wrap.stderr)
            wrap_meta = json.loads(r_wrap.stdout)
            self.assertEqual(wrap_meta["alg"], "ML-KEM-768")
            self.assertEqual(wrap_meta["purpose"], "wireguard-psk")
            self.assertNotIn("psk", wrap_meta)
            self.assertEqual(stat.S_IMODE(alice_psk_file.stat().st_mode), 0o600)
            self.assertTrue(env_file.read_bytes().startswith(b"OBPQ"))

            # Bob unwraps the .obpq envelope directly into a 0600 PSK file
            r_unwrap = subprocess.run(
                [
                    str(OBUNTU_CRYPTO_BIN),
                    "wg-exchange",
                    "unwrap",
                    "--key",
                    bob["private_key"],
                    "--in",
                    str(env_file),
                    "--out",
                    str(bob_psk_file),
                    "--json",
                ],
                capture_output=True,
                text=True,
            )
            self.assertEqual(r_unwrap.returncode, 0, r_unwrap.stderr)
            unwrap_meta = json.loads(r_unwrap.stdout)
            self.assertEqual(unwrap_meta["alg"], "ML-KEM-768")
            self.assertEqual(unwrap_meta["psk_fingerprint"], wrap_meta["psk_fingerprint"])
            self.assertEqual(stat.S_IMODE(bob_psk_file.stat().st_mode), 0o600)

            alice_psk = alice_psk_file.read_text(encoding="utf-8").strip()
            bob_psk = bob_psk_file.read_text(encoding="utf-8").strip()
            self.assertEqual(alice_psk, bob_psk)
            self.assertEqual(len(bob_psk), 44)
            self.assertEqual(len(base64.b64decode(bob_psk, validate=True)), 32)
            self.assertNotIn(bob_psk, r_wrap.stdout)
            self.assertNotIn(bob_psk, r_unwrap.stdout)

            # Tamper 1 byte in ciphertext -> MUST fail closed and write NO output
            tampered = bytearray(env_file.read_bytes())
            tampered[-3] ^= 0x01
            bad_env = p / "tampered.obpq"
            bad_env.write_bytes(bytes(tampered))
            bad_out = p / "must-not-exist-tamper.psk"
            r_bad = subprocess.run(
                [
                    str(OBUNTU_CRYPTO_BIN),
                    "wg-exchange",
                    "unwrap",
                    "--key",
                    bob["private_key"],
                    "--in",
                    str(bad_env),
                    "--out",
                    str(bad_out),
                ],
                capture_output=True,
                text=True,
            )
            self.assertEqual(r_bad.returncode, 1)
            self.assertFalse(bad_out.exists(), "Tampered envelope must fail closed and write no file")

            # Wrong private key -> MUST fail closed and write NO output
            bad_out2 = p / "must-not-exist-wrongkey.psk"
            with self.assertRaises(pqc_crypto.CryptoError):
                pqc_crypto.wg_exchange_unwrap(eve["private_key"], env_file, bad_out2)
            self.assertFalse(bad_out2.exists())

            # Generic non-wireguard-psk .obpq file -> MUST fail closed (purpose mismatch)
            plain = p / "generic.txt"
            plain.write_text(alice_psk + "\n", encoding="utf-8")
            generic_obpq = p / "generic.obpq"
            pqc_crypto.encrypt_file(bob["public_key"], plain, generic_obpq)
            bad_out3 = p / "must-not-exist-purpose.psk"
            with self.assertRaises(pqc_crypto.CryptoError):
                pqc_crypto.wg_exchange_unwrap(bob["private_key"], generic_obpq, bad_out3)
            self.assertFalse(bad_out3.exists())


class AuditVpnPqcTests(unittest.TestCase):
    """Hermetic tests for obuntu-crypto _audit_vpn() across classical, partial, pq-psk, and Rosenpass."""

    def _make_sys_net(self, root: pathlib.Path, ifaces: list[str]) -> pathlib.Path:
        sys_net = root / "sys_net"
        sys_net.mkdir(parents=True)
        for name in ifaces:
            d = sys_net / name
            d.mkdir()
            (d / "uevent").write_text("DEVTYPE=wireguard\nINTERFACE=" + name + "\n", encoding="utf-8")
        return sys_net

    def test_audit_vpn_detects_active_wg_psk_via_wg_show(self):
        psk = base64.b64encode(os.urandom(32)).decode("ascii")
        pub = base64.b64encode(os.urandom(32)).decode("ascii")
        with tempfile.TemporaryDirectory(prefix="obuntu-vpn-audit-") as td:
            sys_net = self._make_sys_net(pathlib.Path(td), ["wg0"])

            def fake_which(cmd: str) -> str | None:
                return f"/usr/bin/{cmd}" if cmd in ("wg", "systemctl") else None

            def fake_runner(argv: list[str]) -> subprocess.CompletedProcess[str]:
                if argv[:3] == ["/usr/bin/wg", "show", "wg0"]:
                    return _cp(argv, stdout=f"{pub}\t{psk}\n")
                return _cp(argv, rc=3, stdout="inactive\n")

            rep = pqc_crypto._audit_vpn(sys_net=sys_net, runner=fake_runner, which=fake_which)
            self.assertEqual(rep["pqc_status"], "pq-psk")
            self.assertTrue(rep["pq_ready"])
            self.assertEqual(rep["wireguard_active_ifaces"], ["wg0"])
            self.assertEqual(rep["wireguard_psk_ifaces"], ["wg0"])

    def test_audit_vpn_detects_rosenpass_active(self):
        with tempfile.TemporaryDirectory(prefix="obuntu-rp-audit-") as td:
            sys_net = self._make_sys_net(pathlib.Path(td), ["wg0"])

            def fake_which(cmd: str) -> str | None:
                return f"/usr/bin/{cmd}" if cmd in ("wg", "rosenpass", "systemctl") else None

            def fake_runner(argv: list[str]) -> subprocess.CompletedProcess[str]:
                if argv == ["/usr/bin/systemctl", "is-active", "rosenpass"]:
                    return _cp(argv, stdout="active\n", rc=0)
                return _cp(argv, rc=1)

            rep = pqc_crypto._audit_vpn(sys_net=sys_net, runner=fake_runner, which=fake_which)
            self.assertEqual(rep["pqc_status"], "pq-hybrid-rosenpass")
            self.assertTrue(rep["rosenpass_installed"])
            self.assertTrue(rep["rosenpass_active"])
            self.assertTrue(rep["pq_ready"])

    def test_audit_vpn_detects_partial_and_classical_nm_profiles(self):
        psk = base64.b64encode(os.urandom(32)).decode("ascii")
        pub1 = base64.b64encode(os.urandom(32)).decode("ascii")
        pub2 = base64.b64encode(os.urandom(32)).decode("ascii")
        with tempfile.TemporaryDirectory(prefix="obuntu-nm-audit-") as td:
            sys_net = self._make_sys_net(pathlib.Path(td), ["wg0", "wg1"])

            def fake_which(cmd: str) -> str | None:
                return f"/usr/bin/{cmd}" if cmd in ("nmcli", "systemctl") else None

            def fake_runner(argv: list[str]) -> subprocess.CompletedProcess[str]:
                a = " ".join(argv)
                if "NAME,UUID,TYPE,STATE connection show" in a:
                    return _cp(argv, stdout="OfficeWG:u-wg0:wireguard:activated\nLabWG:u-wg1:wireguard:activated\n")
                if "connection show uuid u-wg0" in a:
                    return _cp(argv, stdout=f"wireguard-peer.{pub1}.preshared-key: {psk}\n")
                if "connection show uuid u-wg1" in a:
                    return _cp(argv, stdout=f"wireguard-peer.{pub2}.preshared-key: (none)\n")
                return _cp(argv, rc=3)

            rep = pqc_crypto._audit_vpn(sys_net=sys_net, runner=fake_runner, which=fake_which)
            self.assertEqual(rep["pqc_status"], "partial")
            self.assertFalse(rep["pq_ready"])
            self.assertEqual(len(rep["wireguard_profiles"]), 2)


FAKE_NMCLI = r'''#!/usr/bin/env python3
import json, os, sys
sc = json.load(open(os.environ["FAKE_NM"]))
args = sys.argv[1:]
with open(os.environ["FAKE_NM_LOG"], "a") as f:
    f.write(json.dumps({"argv": args}) + "\n")
a = " ".join(args)
if "NAME,UUID,TYPE,STATE connection show" in a:
    for c in sc.get("conns", []):
        print(":".join([c["name"].replace(":", "\\:"), c["uuid"], c["type"], c.get("state", "")]))
    sys.exit(0)
if "connection show uuid" in a:
    uid = args[-1]
    out = sc.get("show", {}).get(uid, "")
    print(out, end="")
    sys.exit(0)
if "up" in args and "uuid" in args:
    sys.exit(sc.get("up_rc", 0))
sys.exit(0)
'''


def _load_obuntu_vpn():
    sys.dont_write_bytecode = True
    loader = importlib.machinery.SourceFileLoader("obuntu_vpn_pqc_test", str(OBUNTU_VPN_BIN))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    assert spec is not None
    mod = importlib.util.module_from_spec(spec)
    loader.exec_module(mod)
    return mod


class ObuntuVpnPqcTests(unittest.TestCase):
    """obuntu-vpn pqc-psk (--dry-run & apply) and pqc-status tests with mocked nmcli."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="obuntu-vpn-pqc-")
        t = pathlib.Path(self.tmp.name)
        (t / "bin").mkdir()
        nm = t / "bin" / "nmcli"
        nm.write_text(FAKE_NMCLI, encoding="utf-8")
        nm.chmod(nm.stat().st_mode | stat.S_IEXEC)
        sc_bin = t / "bin" / "systemctl"
        sc_bin.write_text("#!/bin/sh\necho inactive\nexit 3\n", encoding="utf-8")
        sc_bin.chmod(0o755)

        self.scenario = t / "scenario.json"
        self.log = t / "nm.log"
        self.env = mock.patch.dict(os.environ, {
            "PATH": f"{t / 'bin'}:/usr/bin:/bin",
            "FAKE_NM": str(self.scenario),
            "FAKE_NM_LOG": str(self.log),
            "XDG_CONFIG_HOME": str(t / "cfg"),
            "XDG_RUNTIME_DIR": str(t / "rt"),
            "HOME": str(t / "home"),
            "WAYLAND_DISPLAY": "",
        })
        self.env.start()
        (t / "rt").mkdir()
        (t / "home").mkdir()
        self.m = _load_obuntu_vpn()
        self.m.STATE = t / "cfg" / "obuntu" / "vpn.json"
        self.m.HOME = t / "home"
        self.m.nm_settings = lambda uuid: {}
        self.m.nm_secrets = lambda uuid, setting: {}

    def tearDown(self):
        self.env.stop()
        self.tmp.cleanup()

    def _scene(self, **kw):
        self.scenario.write_text(json.dumps(kw), encoding="utf-8")

    def _run_cli(self, *argv: str) -> tuple[int, str, str]:
        out, err = io.StringIO(), io.StringIO()
        with mock.patch.object(sys, "argv", ["obuntu-vpn", *argv]), \
                mock.patch.object(sys, "stdout", out), \
                mock.patch.object(sys, "stderr", err):
            rc = self.m.main()
        return rc, out.getvalue(), err.getvalue()

    def test_pqc_status_reports_psk_and_classical_profiles_via_mocked_nmcli(self):
        pub1 = base64.b64encode(os.urandom(32)).decode("ascii")
        pub2 = base64.b64encode(os.urandom(32)).decode("ascii")
        psk1 = base64.b64encode(os.urandom(32)).decode("ascii")

        # 1. Single active WireGuard WITH PSK -> pq_ready=True
        self._scene(
            conns=[
                {"name": "HQ WireGuard", "uuid": "u-wg1", "type": "wireguard", "state": "activated"},
                {"name": "Office L2TP", "uuid": "u-l2tp", "type": "vpn", "state": "activated"},
            ],
            show={
                "u-wg1": f"wireguard-peer.{pub1}.public-key: {pub1}\nwireguard-peer.{pub1}.preshared-key: {psk1}\n",
            },
        )
        rc, out, err = self._run_cli("pqc-status", "--json")
        self.assertEqual(rc, 0, err)
        data = json.loads(out)
        self.assertEqual(data["total_wireguard"], 1)
        self.assertEqual(data["active_wireguard"], 1)
        self.assertEqual(data["active_with_psk"], 1)
        self.assertEqual(data["pqc_status"], "pq-psk")
        self.assertTrue(data["pq_ready"])
        # Must never leak the actual PSK into status JSON
        self.assertNotIn(psk1, out)

        # 2. Mixed: 1 active WITH PSK, 1 active WITHOUT PSK -> partial, pq_ready=False
        self._scene(
            conns=[
                {"name": "HQ WireGuard", "uuid": "u-wg1", "type": "wireguard", "state": "activated"},
                {"name": "Legacy WG", "uuid": "u-wg2", "type": "wireguard", "state": "activated"},
            ],
            show={
                "u-wg1": f"wireguard-peer.{pub1}.preshared-key: <hidden>\n",
                "u-wg2": f"wireguard-peer.{pub2}.preshared-key: (none)\n",
            },
        )
        rc2, out2, err2 = self._run_cli("pqc-status", "--json")
        self.assertEqual(rc2, 0, err2)
        data2 = json.loads(out2)
        self.assertEqual(data2["active_wireguard"], 2)
        self.assertEqual(data2["active_with_psk"], 1)
        self.assertEqual(data2["pqc_status"], "partial")
        self.assertFalse(data2["pq_ready"])

    def test_pqc_psk_dry_run_never_mutates_and_never_leaks_secret(self):
        psk = base64.b64encode(os.urandom(32)).decode("ascii")
        psk_file = pathlib.Path(self.tmp.name) / "input.psk"
        psk_file.write_text(psk + "\n", encoding="utf-8")
        out_file = pathlib.Path(self.tmp.name) / "should-not-write.psk"

        self._scene(
            conns=[{"name": "Home WG", "uuid": "u-wg", "type": "wireguard", "state": "activated"}],
        )
        called = []
        self.m.update_wg_psk = lambda *a, **kw: called.append((a, kw)) or {"peers_updated": 1}

        rc, out, err = self._run_cli(
            "pqc-psk", "Home WG", "--psk-file", str(psk_file), "--out", str(out_file), "--dry-run"
        )
        self.assertEqual(rc, 0, err)
        data = json.loads(out)
        self.assertTrue(data["ok"])
        self.assertTrue(data["dry_run"])
        self.assertEqual(data["name"], "Home WG")
        self.assertEqual(data["psk_bits"], 256)
        self.assertEqual(data["pq_symmetric_bits"], 128)
        self.assertEqual(data["preshared_key"], "<hidden>")
        self.assertNotIn(psk, out)
        self.assertEqual(called, [], "dry-run must never mutate NetworkManager")
        self.assertFalse(out_file.exists(), "dry-run must never write --out")

    def test_pqc_psk_apply_and_rejects_non_wireguard(self):
        out_file = pathlib.Path(self.tmp.name) / "applied.psk"
        self._scene(
            conns=[
                {"name": "Home WG", "uuid": "u-wg", "type": "wireguard", "state": "activated"},
                {"name": "Work L2TP", "uuid": "u-l2tp", "type": "vpn", "state": ""},
            ],
        )
        self.m.nm_settings = lambda uuid: (
            {"vpn": {"service-type": "org.freedesktop.NetworkManager.l2tp"}} if uuid == "u-l2tp" else {}
        )
        applied = []
        self.m.update_wg_psk = lambda uuid, psk, peer_pub="": (
            applied.append((uuid, psk, peer_pub)) or {"peers_updated": 1, "peer_keys": ["k1"]}
        )

        # Apply generated PSK to active WireGuard profile
        rc, out, err = self._run_cli("pqc-psk", "Home WG", "--out", str(out_file), "--json")
        self.assertEqual(rc, 0, err)
        res = json.loads(out)
        self.assertTrue(res["ok"])
        self.assertFalse(res["dry_run"])
        self.assertEqual(res["peers_updated"], 1)
        self.assertTrue(res["reapplied"])
        self.assertEqual(len(applied), 1)
        self.assertEqual(applied[0][0], "u-wg")
        saved_psk = out_file.read_text(encoding="utf-8").strip()
        self.assertEqual(saved_psk, applied[0][1])
        self.assertEqual(stat.S_IMODE(out_file.stat().st_mode), 0o600)
        self.assertNotIn(saved_psk, out)

        # Reject non-WireGuard profile cleanly
        rc_bad, _, err_bad = self._run_cli("pqc-psk", "Work L2TP", "--dry-run")
        self.assertEqual(rc_bad, 1)
        self.assertIn("not a WireGuard", err_bad)


if __name__ == "__main__":
    unittest.main()
