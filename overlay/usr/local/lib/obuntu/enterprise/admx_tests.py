"""Offline tests for the Group Policy support (`python3 -m unittest enterprise.admx_tests` from lib/obuntu)."""
from __future__ import annotations

import contextlib
import importlib.machinery
import importlib.util
import io
import json
import pathlib
import struct
import sys
import tempfile
import unittest
import xml.etree.ElementTree as ET

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))  # .../lib/obuntu

from enterprise import admx           # noqa: E402
from enterprise import policy as op   # noqa: E402

SHARE = HERE.parents[3] / "share/obuntu/enterprise/admx"
KEY = admx.reg_key
CA = "-----BEGIN CERTIFICATE-----\nMIIBszCCAVmgAwIBAgIUQ0FfdGVzdA==\n-----END CERTIFICATE-----\n"


def load_cli():
    path = HERE.parents[2] / "bin/obuntu-policy"
    loader = importlib.machinery.SourceFileLoader("obuntu_policy_cli_admx", str(path))
    mod = importlib.util.module_from_spec(importlib.util.spec_from_loader(loader.name, loader))
    loader.exec_module(mod)
    return mod


def sample_entries():
    return [
        admx.PolEntry(KEY("screen"), "lock_after_seconds", admx.REG_DWORD, 600),
        admx.PolEntry(KEY("screen"), "require_password_on_resume", admx.REG_DWORD, 1),
        admx.PolEntry(KEY("usb"), "storage", admx.REG_SZ, "block"),
        admx.PolEntry(KEY("usb"), "allow", admx.REG_MULTI_SZ, ["1050:0407", "1050:*"]),
        admx.PolEntry(KEY("firewall"), "allow", admx.REG_SZ, json.dumps([{"port": 22, "proto": "tcp", "from": "10.0.0.0/8"}])),
        admx.PolEntry(KEY("ai"), "mode", admx.REG_SZ, "local"),
        admx.PolEntry(KEY("ai"), "allow_cloud_providers", admx.REG_DWORD, 0),
        admx.PolEntry(KEY("lock"), "keys", admx.REG_MULTI_SZ, ["ai.*", "screen.*"]),
    ]


class PolFormat(unittest.TestCase):
    def test_round_trip_all_types(self):
        entries = [admx.PolEntry("Software\\X", "s", admx.REG_SZ, "héllo ✓"),
                   admx.PolEntry("Software\\X", "d", admx.REG_DWORD, 4294967295),
                   admx.PolEntry("Software\\X", "m", admx.REG_MULTI_SZ, ["a", "b c"]),
                   admx.PolEntry("Software\\X", "e", admx.REG_MULTI_SZ, []),
                   admx.PolEntry("Software\\X", "q", admx.REG_QWORD, 2 ** 40),
                   admx.PolEntry("Software\\X", "b", admx.REG_BINARY, b"\x00\x01\xff")]
        data = admx.build_registry_pol(entries)
        self.assertEqual(data[:8], b"PReg\x01\x00\x00\x00")
        self.assertEqual(admx.parse_registry_pol(data), entries)

    def test_known_bytes(self):
        data = admx.build_registry_pol([("K", "v", admx.REG_DWORD, 1)])
        want = (b"PReg\x01\x00\x00\x00" + "[K\x00;v\x00;".encode("utf-16-le") + struct.pack("<I", 4)
                + ";".encode("utf-16-le") + struct.pack("<I", 4) + ";".encode("utf-16-le")
                + struct.pack("<I", 1) + "]".encode("utf-16-le"))
        self.assertEqual(data, want)

    def test_empty_file(self):
        self.assertEqual(admx.parse_registry_pol(admx.PReg_HEADER), [])

    def test_delete_markers_round_trip(self):
        e = [admx.delete_marker(KEY("ai"), "mode"), admx.delete_marker(KEY("usb"))]
        got = admx.parse_registry_pol(admx.build_registry_pol(e))
        self.assertEqual([g.value for g in got], ["**del.mode", "**delvals."])

    def test_bad_magic_and_version(self):
        for bad in (b"", b"PReg", b"NOPE\x01\x00\x00\x00", b"PReg\x02\x00\x00\x00"):
            with self.assertRaises(op.PolicyError):
                admx.parse_registry_pol(bad)

    def test_truncated_everywhere(self):
        ents = sample_entries()[:3]
        data = admx.build_registry_pol(ents)
        whole = {len(admx.build_registry_pol(ents[:i])) for i in range(len(ents))}      # cut between records is valid
        for n in range(9, len(data)):
            if n in whole:
                continue
            with self.subTest(n=n), self.assertRaises(op.PolicyError):
                admx.parse_registry_pol(data[:n])

    def test_bad_dword_size(self):
        data = bytearray(admx.build_registry_pol([("K", "v", admx.REG_DWORD, 1)]))
        raw = bytes(data).replace(struct.pack("<I", 4) + ";".encode("utf-16-le") + struct.pack("<I", 1),
                                  struct.pack("<I", 4) + ";".encode("utf-16-le") + b"\x01")
        with self.assertRaises(op.PolicyError):
            admx.parse_registry_pol(raw.replace(b"]\x00", b"", 1))


class PolToPolicy(unittest.TestCase):
    def convert(self, entries, **kw):
        return admx.pol_to_policy(admx.build_registry_pol(entries), "Example Ltd", **kw)

    def test_mapping_and_validation(self):
        p = self.convert(sample_entries(), serial=7, valid_days=30, targets=["group:lab"])
        self.assertEqual((p["schema"], p["org"], p["serial"], p["targets"]), (1, "Example Ltd", 7, ["group:lab"]))
        self.assertEqual(p["screen"], {"lock_after_seconds": 600, "require_password_on_resume": True})
        self.assertEqual(p["usb"], {"storage": "block", "allow": ["1050:0407", "1050:*"]})
        self.assertEqual(p["firewall"]["allow"], [{"port": 22, "proto": "tcp", "from": "10.0.0.0/8"}])
        self.assertIs(p["ai"]["allow_cloud_providers"], False)
        self.assertEqual(p["lock"]["keys"], ["ai.*", "screen.*"])
        op.validate(p)                                                   # accepted by the real validator

    def test_case_insensitive_and_pem(self):
        e = [admx.PolEntry("SOFTWARE\\POLICIES\\OBUNTU\\screen", "LOCK_AFTER_SECONDS", admx.REG_DWORD, 120),
             admx.PolEntry(KEY("wifi_8021x"), "ssid", admx.REG_SZ, "Corp"),
             admx.PolEntry(KEY("wifi_8021x"), "server_name", admx.REG_SZ, "radius.example.com"),
             admx.PolEntry(KEY("wifi_8021x"), "ca_cert_pem", admx.REG_MULTI_SZ, CA.strip().split("\n"))]
        p = self.convert(e)
        self.assertEqual(p["screen"]["lock_after_seconds"], 120)
        self.assertEqual(p["wifi_8021x"]["ca_cert_pem"], CA)

    def test_inverse(self):
        p = self.convert(sample_entries())
        again = self.convert(admx.policy_to_entries(p))
        for sec in ("screen", "usb", "firewall", "ai", "lock"):
            self.assertEqual(again[sec], p[sec])

    def test_skips_are_reported(self):
        data = admx.build_registry_pol(sample_entries() + [
            admx.PolEntry("Software\\Other", "x", admx.REG_SZ, "y"),
            admx.PolEntry(KEY("screen"), "nonsense", admx.REG_DWORD, 1),
            admx.delete_marker(KEY("ai"), "mode")])
        p, notes = admx.convert_pol(data, "Example Ltd")
        self.assertEqual(p["ai"]["mode"], "local")
        self.assertEqual(len(notes), 3)

    def test_rejects_bad_values(self):
        bad = [
            [admx.PolEntry(KEY("screen"), "lock_after_seconds", admx.REG_DWORD, 5)],            # below 30
            [admx.PolEntry(KEY("screen"), "lock_after_seconds", admx.REG_SZ, "600")],           # wrong type
            [admx.PolEntry(KEY("ai"), "mode", admx.REG_SZ, "space")],                           # not an enum value
            [admx.PolEntry(KEY("ai"), "computer_control", admx.REG_DWORD, 2)],                  # not a bool
            [admx.PolEntry(KEY("usb"), "allow", admx.REG_MULTI_SZ, ["nope"])],                  # bad USB id
            [admx.PolEntry(KEY("firewall"), "allow", admx.REG_SZ, "not json")],
            [admx.PolEntry(KEY("firewall"), "allow", admx.REG_SZ, '[{"port": 0}]')],            # bad rule
            [admx.PolEntry(KEY("browser"), "homepage", admx.REG_SZ, "http://insecure")],        # needs https
            [admx.PolEntry(KEY("wifi_8021x"), "ssid", admx.REG_SZ, "Corp")],                    # CA + server name required
            [admx.PolEntry("Software\\Other", "x", admx.REG_SZ, "y")],                          # nothing for Obuntu
        ]
        for entries in bad:
            with self.subTest(entries=entries), self.assertRaises(op.PolicyError):
                self.convert(entries)
        with self.assertRaises(op.PolicyError):
            self.convert(sample_entries(), serial=0)


class Templates(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.admx_xml = (SHARE / "Obuntu.admx").read_text(encoding="utf-8")
        cls.adml_xml = (SHARE / "en-US/Obuntu.adml").read_text(encoding="utf-8")

    def test_shipped_files_match_generator(self):
        self.assertEqual(self.admx_xml, admx.generate_admx(), "run: obuntu-policy admx export --out <share dir>")
        self.assertEqual(self.adml_xml, admx.generate_adml("en-US"))

    def test_well_formed_and_namespaced(self):
        for text, root in ((self.admx_xml, "policyDefinitions"), (self.adml_xml, "policyDefinitionResources")):
            self.assertEqual(ET.fromstring(text).tag, f"{{{admx.NS}}}{root}")

    def test_verify_clean(self):
        self.assertEqual(admx.verify_admx(self.admx_xml, self.adml_xml), [])

    def test_schema_alignment(self):
        root = ET.fromstring(self.admx_xml)
        found = set()
        for p in root.iter(f"{{{admx.NS}}}policy"):
            sec = next(s for s, n in admx.SECTION_NAMES.items() if p.get("key") == f"{admx.BASE_KEY}\\{n}")
            names = [p.get("valueName")] if p.get("valueName") else [e.get("valueName") for e in p.find(f"{{{admx.NS}}}elements")]
            for n in names:
                self.assertIn(n, op.SCHEMA_KEYS[sec])
                found.add((sec, n))
        want = {(s, k) for s in admx.ADMX_SECTIONS for k in op.SCHEMA_KEYS[s]}
        self.assertEqual(found, want)
        self.assertTrue({"screen", "usb", "firewall", "ai", "voice", "flatpak", "snap", "browser",
                         "permissions", "wifi_8021x", "lock", "laps"}
                        <= set(admx.ADMX_SECTIONS))

    def test_permissions_gpo_roundtrip(self):
        from enterprise import permissions as perm
        entries = [
            admx.PolEntry(admx.reg_key("permissions"), "groups", admx.REG_SZ,
                          json.dumps({"admin": "Corp Linux Admins", "helpdesk": "Corp Helpdesk"})),
            admx.PolEntry(admx.reg_key("permissions"), "members", admx.REG_SZ,
                          json.dumps({"admin": ["alice"], "helpdesk": ["hank"]})),
            admx.PolEntry(admx.reg_key("permissions"), "roles", admx.REG_SZ,
                          json.dumps({"helpdesk": {"printers": True, "ai_computer_use": False},
                                      "user": {"camera": False, "usb_storage": False}})),
            admx.PolEntry(admx.reg_key("permissions"), "helpdesk_actions", admx.REG_MULTI_SZ,
                          ["diagnostics", "updates", "printers"]),
            admx.PolEntry(admx.reg_key("permissions"), "ssh_login_groups", admx.REG_MULTI_SZ,
                          ["Corp Linux Admins", "Corp Helpdesk"]),
            admx.PolEntry(admx.reg_key("permissions"), "rdp_login_groups", admx.REG_MULTI_SZ,
                          ["Corp Linux Admins"]),
            admx.PolEntry(admx.reg_key("permissions"), "ssh_keep_local_admins", admx.REG_DWORD, 1),
        ]
        pol_bytes = admx.build_registry_pol(entries)
        doc, notes = admx.convert_pol(pol_bytes, org="Example Ltd", serial=7)
        self.assertEqual(notes, [])
        self.assertEqual(doc["permissions"]["groups"]["admin"], "Corp Linux Admins")
        self.assertEqual(doc["permissions"]["roles"]["user"]["camera"], False)
        self.assertEqual(doc["permissions"]["helpdesk_actions"], ["diagnostics", "updates", "printers"])
        self.assertTrue(doc["permissions"]["ssh_keep_local_admins"])
        self.assertEqual(perm.validate(doc["permissions"]), [])
        # Inverse round-trip: policy -> Registry.pol -> policy produces identical permissions
        roundtrip_bytes = admx.build_registry_pol(admx.policy_to_entries(doc))
        doc2, _ = admx.convert_pol(roundtrip_bytes, org="Example Ltd", serial=7)
        self.assertEqual(doc2["permissions"], doc["permissions"])

    def test_reference_integrity(self):
        strings = {s.get("id") for s in ET.fromstring(self.adml_xml).iter(f"{{{admx.NS}}}string")}
        import re
        for kind, ref in re.findall(r"\$\((string|presentation)\.(\w+)\)", self.admx_xml):
            if kind == "string":
                self.assertIn(ref, strings)

    def test_verify_catches_breakage(self):
        self.assertTrue(admx.verify_admx("<nope"))
        self.assertTrue(admx.verify_admx(self.admx_xml, "<nope"))
        self.assertTrue(admx.verify_admx(self.admx_xml, self.adml_xml.replace('id="screen_lock_after_seconds"', 'id="zzz"', 1)))
        self.assertTrue(admx.verify_admx(self.admx_xml.replace('valueName="mode"', 'valueName="bogus"', 1), self.adml_xml))
        self.assertTrue(admx.verify_admx(self.admx_xml.replace("Software\\Policies\\Obuntu", "Software\\Other", 1), self.adml_xml))
        self.assertTrue(admx.verify_admx(self.admx_xml.replace('<string>block</string>', '<string>nope</string>', 1), self.adml_xml))
        self.assertTrue(admx.verify_admx(self.admx_xml.replace(admx.NS, "urn:wrong"), self.adml_xml))


class Cli(unittest.TestCase):
    def run_cli(self, *argv):
        cli = load_cli()
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            rc = cli.main(list(argv))
        return rc, out.getvalue(), err.getvalue()

    def test_export_import_verify(self):
        with tempfile.TemporaryDirectory() as t:
            t = pathlib.Path(t)
            rc, out, _ = self.run_cli("admx", "export", "--out", str(t / "gp"))
            self.assertEqual(rc, 0, out)
            self.assertEqual((t / "gp/Obuntu.admx").read_text(), admx.generate_admx())
            self.assertEqual((t / "gp/en-US/Obuntu.adml").read_text(), admx.generate_adml())
            rc, out, _ = self.run_cli("admx", "verify", str(t / "gp/Obuntu.admx"), str(t / "gp/en-US/Obuntu.adml"))
            self.assertEqual(rc, 0, out)
            self.assertEqual(self.run_cli("admx", "verify")[0], 0)                       # shipped files

            pol = t / "Registry.pol"
            pol.write_bytes(admx.build_registry_pol(sample_entries()))
            dest = t / "policy.json"
            rc, out, _ = self.run_cli("admx", "import-pol", str(pol), "--org", "Example Ltd", "--serial", "3",
                                      "--out", str(dest))
            self.assertEqual(rc, 0, out)
            doc = json.loads(dest.read_text())
            self.assertEqual((doc["org"], doc["serial"], doc["usb"]["storage"]), ("Example Ltd", 3, "block"))
            op.validate(doc)
            rc, out, _ = self.run_cli("admx", "import-pol", str(pol), "--org", "Example Ltd", "--json")
            self.assertEqual((rc, json.loads(out)["ok"]), (0, True))

    def test_failures(self):
        with tempfile.TemporaryDirectory() as t:
            t = pathlib.Path(t)
            bad = t / "bad.pol"
            bad.write_bytes(b"garbage!")
            rc, _, err = self.run_cli("admx", "import-pol", str(bad), "--org", "X")
            self.assertEqual(rc, 3)
            self.assertIn("Registry.pol", err)
            self.assertEqual(self.run_cli("admx", "import-pol", str(bad))[0], 3)       # --org missing
            self.assertEqual(self.run_cli("admx", "import-pol", str(t / "missing.pol"), "--org", "X")[0], 3)
            self.assertEqual(self.run_cli("admx", "bogus")[0], 3)
            broken = t / "Obuntu.admx"
            broken.write_text(admx.generate_admx().replace('valueName="mode"', 'valueName="bogus"', 1))
            self.assertEqual(self.run_cli("admx", "verify", str(broken), str(SHARE / "en-US/Obuntu.adml"))[0], 4)


if __name__ == "__main__":
    unittest.main()
