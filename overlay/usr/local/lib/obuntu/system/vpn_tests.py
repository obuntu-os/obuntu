"""Tests for obuntu-vpn's Network-panel API (panel mode): plain-words errors, inline
secret prompts, state, adding from the inline form.

Never touches NetworkManager: a fake `nmcli` on PATH answers from a scenario file and
logs what it was asked, and the D-Bus helpers are replaced with in-memory fakes.
Run: cd overlay/usr/local/lib/obuntu && python3 -m unittest system.vpn_tests
"""
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401
import importlib.machinery
import importlib.util
import io
import json
import os
import pathlib
import stat
import sys
import tempfile
import unittest
from unittest import mock

BIN = pathlib.Path(__file__).resolve().parents[3] / "bin" / "obuntu-vpn"

FAKE_NMCLI = r'''#!/usr/bin/env python3
import json, os, sys
sc = json.load(open(os.environ["FAKE_NM"]))
args = sys.argv[1:]
rec = {"argv": args}
if "passwd-file" in args:
    rec["passwd_file"] = open(args[args.index("passwd-file") + 1]).read()
with open(os.environ["FAKE_NM_LOG"], "a") as f:
    f.write(json.dumps(rec) + "\n")
a = " ".join(args)
if "NAME,UUID,TYPE,STATE connection show" in a:
    for c in sc.get("conns", []):
        print(":".join([c["name"].replace(":", "\\:"), c["uuid"], c["type"], c.get("state", "")]))
    sys.exit(0)
if "IP4.ROUTE,IP6.ROUTE" in args:
    print("\n".join("dst = %s, nh = 0.0.0.0, mt = 50" % r for r in sc.get("routes", {}).get(args[-1], [])))
    sys.exit(0)
if "import" in args and "openvpn" in args:
    print("Connection 'x' (11111111-2222-3333-4444-555555555555) successfully added.")
    sys.exit(0)
if "modify" in args and sc.get("modify_rc"):
    sys.exit(sc["modify_rc"])
if args[-3:-1] == ["up", "uuid"] or ("up" in args and "uuid" in args and "connection" in args):
    sys.stderr.write(sc.get("up_err", ""))
    sys.exit(sc.get("up_rc", 0))
sys.exit(0)
'''


sys.dont_write_bytecode = True     # never leave a __pycache__ next to /usr/local/bin
def load():
    loader = importlib.machinery.SourceFileLoader("obuntu_vpn_under_test", str(BIN))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    m = importlib.util.module_from_spec(spec)
    loader.exec_module(m)
    return m


class VpnPanelTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        t = pathlib.Path(self.tmp.name)
        (t / "bin").mkdir()
        nm = t / "bin" / "nmcli"
        nm.write_text(FAKE_NMCLI)
        nm.chmod(nm.stat().st_mode | stat.S_IEXEC)
        jc = t / "bin" / "journalctl"           # no journal access in tests
        jc.write_text("#!/bin/sh\nexit 1\n")
        jc.chmod(0o755)
        self.scenario = t / "scenario.json"
        self.log = t / "nm.log"
        self.env = mock.patch.dict(os.environ, {
            "PATH": f"{t / 'bin'}:/usr/bin:/bin", "FAKE_NM": str(self.scenario), "FAKE_NM_LOG": str(self.log),
            "XDG_CONFIG_HOME": str(t / "cfg"), "XDG_RUNTIME_DIR": str(t / "rt"), "HOME": str(t / "home"),
            "WAYLAND_DISPLAY": ""})
        self.env.start()
        (t / "rt").mkdir()
        (t / "home").mkdir()
        self.m = load()
        self.m.STATE = t / "cfg" / "obuntu" / "vpn.json"
        self.m.HOME = t / "home"
        self.settings = {}
        self.updates = []
        self.added = []
        m = self.m
        m.nm_settings = lambda uuid: self.settings.get(uuid, {})
        m.nm_secrets = lambda uuid, setting: {}
        m.update_vpn = lambda uuid, data=None, secrets=None, user_name=None: self.updates.append((uuid, data, secrets))
        m.add_connection = lambda s: (self.added.append(s), s["connection"]["uuid"])[1]
        m.plugin_installed = lambda kind: True
        m.keyring = lambda *a, **k: ""
        m.form = mock.Mock(side_effect=AssertionError("panel mode must never open a form"))
        m.PANEL = False
        m.PANEL_IN = {}

    def tearDown(self):
        self.env.stop()
        self.tmp.cleanup()

    def scene(self, **kw):
        self.scenario.write_text(json.dumps(kw))

    def l2tp(self, uuid="u-l2tp", name="Work VPN", state="", stored_pw=False):
        self.settings[uuid] = {"vpn": {"service-type": "org.freedesktop.NetworkManager.l2tp",
                                       "data": {"gateway": "vpn.example.com", "user": "me",
                                                "password-flags": "0" if stored_pw else "2"}}}
        return {"name": name, "uuid": uuid, "type": "vpn", "state": state}

    def main(self, *argv, stdin=""):
        out = io.StringIO()
        with mock.patch.object(sys, "argv", ["obuntu-vpn", *argv]), \
                mock.patch.object(sys, "stdin", io.StringIO(stdin)), mock.patch.object(sys, "stdout", out):
            rc = self.m.main()
        return rc, json.loads(out.getvalue().strip().splitlines()[-1])

    def nm_calls(self):
        return [json.loads(x) for x in self.log.read_text().splitlines()] if self.log.exists() else []

    # ---------------------------------------------------------------- explain()
    def test_explain_maps_errors_to_plain_words(self):
        e = self.m.explain
        self.assertEqual(e("Error: Connection activation failed: Timeout was reached", "l2tp",
                           "sending packet: from 1.2.3.4[500]\nparsed AUTHENTICATION_FAILED")["code"], "psk")
        self.assertEqual(e("x", "l2tp", "NO_PROPOSAL_CHOSEN notify")["code"], "proposal")
        self.assertEqual(e("x", "ikev2", "sending packet: to 1.2.3.4[500]\nsending packet: again")["code"], "noanswer")
        r = e("Error: Connection activation failed: Secrets were required, but not provided", "ikev2")
        self.assertEqual((r["code"], r["needs"]), ("auth", ["password"]))
        self.assertEqual(e("secrets were required", "wireguard")["code"], "key")
        self.assertEqual(e("Timeout was reached", "openvpn")["code"], "timeout")
        self.assertEqual(e("getaddrinfo failed for host 'vpn.example.com': Name or service not known")["code"], "server")
        self.assertEqual(e("Error: No suitable device found for this connection")["code"], "offline")
        self.assertEqual(e("VPN service 'org.freedesktop.NetworkManager.l2tp' not available")["code"], "plugin")
        self.assertEqual(e("Please enter your one-time password (OTP)")["needs"], ["code"])
        self.assertEqual(e("something odd")["code"], "unknown")
        for r in (e("Timeout was reached"), e("??")):
            self.assertNotIn("nmcli", r["text"])         # words, not tool output

    # ---------------------------------------------------------------- status
    def test_ikev2_wrong_password_is_a_password_question(self):
        # charon-nm's own lines (journal tag charon-nm) for an EAP-MSCHAPv2 rejection
        log = ("parsed IKE_AUTH response 1 [ IDr CERT AUTH EAP/REQ/ID ]\n"
               "authentication of '10.99.0.2' with ECDSA_WITH_SHA256_DER successful\n"
               "EAP-MS-CHAPv2 failed with error ERROR_AUTHENTICATION_FAILURE: '(null)'\n"
               "EAP_MSCHAPV2 method failed\ngenerating INFORMATIONAL request 4 [ N(AUTH_FAILED) ]\n"
               "sending packet: from 10.99.0.1[4500] to 10.99.0.2[4500]\n")
        r = self.m.explain("Connection activation failed", "ikev2", log)
        self.assertEqual((r["code"], r["needs"]), ("auth", ["password"]))
        self.assertIn("user name or password", r["text"])
        self.assertIn("user name or password", self.m.ipsec_hint(0, log))

    def test_ipsec_log_reads_networkmanagers_ikev2_daemon(self):
        calls = []
        self.m.run = lambda cmd, **kw: calls.append(cmd) or type("R", (), {"returncode": 0, "stdout": ""})()
        self.m.ipsec_log(0)
        self.assertIn("charon-nm", calls[0])

    def test_panel_status_counts_and_since(self):
        self.l2tp()
        self.settings["u-wg"] = {}
        self.scene(conns=[{"name": "Work VPN", "uuid": "u-l2tp", "type": "vpn", "state": "activated"},
                          {"name": "Home WG", "uuid": "u-wg", "type": "wireguard", "state": ""},
                          {"name": "HomeWiFi", "uuid": "u-wifi", "type": "802-11-wireless", "state": "activated"}])
        st = self.m.panel_status()
        self.assertEqual((st["connected"], st["total"]), (1, 2))
        work = next(v for v in st["vpns"] if v["name"] == "Work VPN")
        self.assertEqual((work["state"], work["label"]), ("on", "L2TP/IPsec"))
        self.assertIsInstance(work["since"], int)
        self.assertEqual(next(v for v in st["vpns"] if v["name"] == "Home WG")["state"], "off")
        self.assertIn("wireguard", [t["id"] for t in st["types"]])
        # the first time it was seen connected is kept
        again = self.m.panel_status()
        self.assertEqual(next(v for v in again["vpns"] if v["name"] == "Work VPN")["since"], work["since"])

    # ---------------------------------------------------------------- connect
    def test_password_needed_is_asked_inline_not_an_error(self):
        self.l2tp()
        self.scene(conns=[{"name": "Work VPN", "uuid": "u-l2tp", "type": "vpn"}])
        rc, out = self.main("connect", "Work VPN", "--panel")
        self.assertEqual(rc, 3)
        self.assertEqual((out["code"], out["needs"]), ("password", ["password"]))
        self.assertEqual(out["user"], "me")
        self.assertFalse(any("up" in c["argv"] for c in self.nm_calls()))
        st = self.m.panel_status()
        self.assertEqual(st["vpns"][0]["state"], "off")       # asking isn't failing
        self.m.form.assert_not_called()

    def test_rejected_psk_gives_red_reason_and_psk_field(self):
        self.l2tp()
        self.scene(conns=[{"name": "Work VPN", "uuid": "u-l2tp", "type": "vpn"}],
                   up_rc=4, up_err="Error: Connection activation failed: Timeout was reached")
        self.m.ipsec_log = lambda since: "sending packet\nreceived packet\nAUTHENTICATION_FAILED"
        rc, out = self.main("connect", "Work VPN", "--panel", stdin=json.dumps({"password": "pw-123"}))
        self.assertEqual(rc, 3)
        self.assertEqual((out["code"], out["needs"]), ("psk", ["psk"]))
        self.assertIn("pre-shared key", out["text"])
        self.assertIn("Timeout was reached", out["detail"])
        st = self.m.panel_status()
        self.assertEqual(st["vpns"][0]["state"], "failed")
        self.assertEqual(st["vpns"][0]["error"]["code"], "psk")
        # the password went to nmcli in a passwd-file, never on the command line
        up = [c for c in self.nm_calls() if "up" in c["argv"]][0]
        self.assertNotIn("pw-123", " ".join(up["argv"]))
        self.assertIn("vpn.secrets.password:pw-123", up["passwd_file"])
        self.m.form.assert_not_called()

    def test_retry_with_new_psk_saves_it_and_clears_the_error(self):
        self.l2tp()
        self.m.mark_state("u-l2tp", error={"code": "psk", "text": "x"})
        self.scene(conns=[{"name": "Work VPN", "uuid": "u-l2tp", "type": "vpn"}], up_rc=0)
        rc, out = self.main("connect", "Work VPN", "--panel", stdin=json.dumps({"password": "pw", "psk": "new-key"}))
        self.assertEqual((rc, out["ok"]), (0, True))
        self.assertIn(("u-l2tp", {"ipsec-psk-flags": "0"}, {"ipsec-psk": "new-key"}), self.updates)
        me = json.loads(self.m.STATE.read_text())["u-l2tp"]
        self.assertNotIn("error", me)
        self.assertIsInstance(me["since"], int)

    def test_wireguard_connects_with_no_questions(self):
        self.settings["u-wg"] = {}
        self.scene(conns=[{"name": "Home WG", "uuid": "u-wg", "type": "wireguard"}], up_rc=0)
        rc, out = self.main("connect", "Home WG", "--panel")
        self.assertEqual((rc, out["ok"]), (0, True))

    def test_missing_plugin_asks_to_install(self):
        self.l2tp()
        self.m.plugin_installed = lambda kind: False
        self.scene(conns=[{"name": "Work VPN", "uuid": "u-l2tp", "type": "vpn"}])
        rc, out = self.main("connect", "Work VPN", "--panel")
        self.assertEqual((rc, out["code"], out["install"]), (3, "plugin", "l2tp"))
        self.m.form.assert_not_called()

    # ---------------------------------------------------------------- several at once
    def wg(self, uuid, name, allowed, address="10.9.0.2/32", state="", never=False):
        ip, pre = address.split("/")
        self.settings[uuid] = {"wireguard": {"peers": [{"allowed-ips": allowed}]},
                               "ipv4": {"method": "manual", "address-data": [{"address": ip, "prefix": int(pre)}], "dns": [1], "never-default": never},
                               "ipv6": {"method": "disabled"}}
        return {"name": name, "uuid": uuid, "type": "wireguard", "state": state}

    def ups(self):
        return [c["argv"][-1] for c in self.nm_calls() if "up" in c["argv"]]

    def modified(self):
        return [" ".join(c["argv"][2:]) for c in self.nm_calls() if "modify" in c["argv"]]

    def test_two_vpns_with_their_own_networks_just_connect(self):
        self.scene(conns=[self.wg("a", "Office", ["10.1.0.0/16"], state="activated"), self.wg("b", "Lab", ["10.2.0.0/16"])],
                   routes={"a": ["10.1.0.0/16"]})
        rc, out = self.main("connect", "Lab", "--panel")
        self.assertEqual((rc, self.ups()), (0, ["b"]), out)

    def test_only_one_can_take_all_traffic(self):
        self.scene(conns=[self.wg("a", "Office", ["0.0.0.0/0"], state="activated"), self.wg("b", "Lab", ["0.0.0.0/0", "10.2.0.0/16"])], routes={})
        rc, out = self.main("connect", "Lab", "--panel")
        self.assertEqual((rc, out["code"], [c["id"] for c in out["choices"]]), (3, "confirm", ["own", "switch:a"]))
        self.assertIn("Office already carries all", out["text"])
        self.assertEqual(self.ups(), [])
        self.m.nm_settings = lambda u, real=self.settings: {**real[u], "ipv4": {**real[u]["ipv4"], "never-default": u == "b" and bool(self.modified())}}
        rc, out = self.main("connect", "Lab", "--panel", stdin='{"choice": "own"}')
        self.assertEqual((rc, self.ups()), (0, ["b"]), out)
        self.assertIn("ipv4.never-default yes", self.modified()[0])

    def test_a_vpn_that_only_says_everything_offers_the_switch_alone(self):
        self.scene(conns=[self.wg("a", "Office", ["0.0.0.0/0"], state="activated"), self.wg("b", "Privacy", ["0.0.0.0/0", "::/0"])], routes={})
        _, out = self.main("connect", "Privacy", "--panel")
        self.assertEqual([c["id"] for c in out["choices"]], ["switch:a"])

    def test_the_same_addresses_are_asked_once_and_told_on_the_row(self):
        a, b = self.wg("a", "Office", ["192.168.1.0/24"], state="activated"), self.wg("b", "Home", ["192.168.0.0/16"])
        self.scene(conns=[a, b], routes={"a": ["192.168.1.0/24", "fe80::/64", "0.0.0.0/0", "10.9.0.2/32"], "b": ["192.168.0.0/16"]})
        rc, out = self.main("connect", "Home", "--panel")
        self.assertEqual((rc, [c["id"] for c in out["choices"]]), (3, ["switch:a", "both"]))
        self.assertIn("192.168.1.0/24", out["text"])
        self.assertEqual(self.main("connect", "Home", "--panel", stdin='{"choice": "both"}')[0], 0)
        self.assertEqual(self.main("connect", "Home", "--panel", stdin='{"password": "x"}')[0], 0)     # the answer is remembered
        self.scene(conns=[a, {**b, "state": "activated"}], routes={"a": ["192.168.1.0/24"], "b": ["192.168.0.0/16"]})
        notes = {v["name"]: v["note"] for v in self.m.panel_status()["vpns"]}
        self.assertIn("Home uses 192.168.1.0/24 too", notes["Office"])

    def test_switch_turns_the_other_one_off_first(self):
        self.scene(conns=[self.wg("a", "Office", ["0.0.0.0/0"], state="activated"), self.wg("b", "Privacy", ["0.0.0.0/0"])], routes={})
        self.m.check_clash = lambda v: None
        self.assertEqual(self.main("connect", "Privacy", "--panel", stdin='{"choice": "switch:a"}')[0], 0)
        seq = [c["argv"][1:2] + c["argv"][-1:] for c in self.nm_calls() if {"up", "down"} & set(c["argv"])]
        self.assertEqual([s[-1] for s in seq], ["a", "b"])

    def test_company_names_go_to_their_vpn(self):
        self.scene(conns=[self.wg("a", "Office", ["0.0.0.0/0", "10.1.0.0/16"])])
        rc, _ = self.main("edit", "Office", "--traffic", "own", "--domains", "Corp.example, lab.internal", "--panel")
        self.assertEqual(rc, 0)
        self.assertIn("ipv4.dns-search ~corp.example,~lab.internal ipv4.dns-priority 0", self.modified()[0])
        self.main("edit", "Office", "--traffic", "all", "--panel")
        self.assertIn("ipv4.never-default no", self.modified()[1])
        self.assertIn("ipv4.dns-search ~ ipv4.dns-priority -50", self.modified()[1])
        rc, out = self.main("edit", "Office", "--domains", "bad;name", "--panel")
        self.assertEqual((rc, len(self.modified())), (1, 2), out)

    def test_unknown_vpn(self):
        self.scene(conns=[])
        rc, out = self.main("connect", "Nope", "--panel")
        self.assertEqual((rc, out["code"]), (1, "missing"))

    # ---------------------------------------------------------------- add
    def test_add_l2tp_dry_run_never_shows_secrets(self):
        rc, out = self.main("add-quick", "--type", "l2tp", "--name", "Work VPN", "--server", "vpn.example.com",
                            "--user", "me", "--dry-run", stdin=json.dumps({"psk": "s3cret-psk"}))
        self.assertEqual(rc, 0, out)
        self.assertNotIn("s3cret-psk", json.dumps(out))
        self.assertEqual(self.added, [])

    def test_add_l2tp_needs_psk_in_plain_words(self):
        rc, out = self.main("add-quick", "--type", "l2tp", "--name", "Work VPN", "--server", "vpn.example.com",
                            "--user", "me")
        self.assertEqual((rc, out["code"]), (1, "invalid"))
        self.assertIn("pre-shared key", out["text"])

    def test_add_wireguard_makes_key_pair_and_returns_public_key(self):
        rc, out = self.main("add-quick", "--type", "wireguard", "--name", "Home WG", "--server", "vpn.example.com:51820",
                            "--peer-key", "x" * 43 + "=", "--address", "10.0.0.2/32")
        self.assertEqual(rc, 0, out)
        self.assertEqual(len(out["public_key"]), 44)
        self.assertFalse(out["connect"])                  # the admin has to add the key first
        self.assertEqual(self.added[0]["connection"]["id"], "Home WG")

    def test_add_openvpn_points_to_import(self):
        rc, out = self.main("add-quick", "--type", "openvpn", "--name", "X", "--server", "s")
        self.assertEqual(out["code"], "invalid")
        self.assertIn("Import", out["text"])

    def import_ovpn(self, text):
        f = self.m.HOME / "p.ovpn"
        f.write_text("client\nremote vpn.example.com 1194\n" + text)
        with mock.patch.object(sys, "stdout", io.StringIO()), mock.patch.object(sys, "stderr", io.StringIO()):
            rc = self.m.import_file(str(f), "P")
        return rc, [c["argv"] for c in self.nm_calls()]

    def test_openvpn_file_that_keeps_out_of_other_traffic(self):
        """`route-nopull` once became "takes all internet traffic" on import and cut a PC off."""
        self.scene()
        rc, calls = self.import_ovpn("route-nopull\nroute 10.9.0.0 255.255.255.0\n")
        self.assertEqual(rc, 0)
        mod = next(c for c in calls if "modify" in c)
        self.assertEqual(mod[-4:], ["ipv4.never-default", "yes", "ipv6.never-default", "yes"])

    def test_openvpn_own_network_only_when_the_file_says_so(self):
        own = self.m.ovpn_own_network
        self.assertTrue(own('pull-filter ignore "redirect-gateway"\n'))
        self.assertTrue(own("  route-nopull\r\n"))
        self.assertFalse(own("client\ndev tun\n"))
        self.assertFalse(own("# route-nopull\n;route-nopull\n"))
        self.assertFalse(own("route-nopull\nredirect-gateway def1\n"))
        self.assertFalse(own("<ca>\nroute-nopull\n</ca>\n"))

    def test_openvpn_import_is_undone_when_the_setting_is_refused(self):
        self.scene(modify_rc=1)
        rc, calls = self.import_ovpn("route-nopull\n")
        self.assertEqual(rc, 1)
        self.assertEqual(calls[-1][:2], ["connection", "delete"])

    def test_remove_deletes_the_extracted_key_but_not_shared_or_own_files(self):
        d = self.m.OVPN_FILES = self.m.HOME / "nm"
        d.mkdir()
        for n in ("a-key.pem", "shared-ca.pem"):
            (d / n).write_text("x")
        mine = self.m.HOME / "my.pem"
        mine.write_text("x")
        svc = "org.freedesktop.NetworkManager.openvpn"
        self.settings["u1"] = {"vpn": {"service-type": svc, "data": {"key": str(d / "a-key.pem"), "ca": str(d / "shared-ca.pem"), "cert": str(mine)}}}
        self.settings["u2"] = {"vpn": {"service-type": svc, "data": {"ca": str(d / "shared-ca.pem")}}}
        self.scene(conns=[{"name": "One", "uuid": "u1", "type": "vpn"}, {"name": "Two", "uuid": "u2", "type": "vpn"}])
        with mock.patch.object(sys, "stdout", io.StringIO()):
            self.assertTrue(self.m.remove(self.m.find_vpn("One")))
        self.assertEqual(((d / "a-key.pem").exists(), (d / "shared-ca.pem").exists(), mine.exists()), (False, True, True))

    # ---------------------------------------------------------------- files
    def test_find_vpn_files(self):
        h = self.m.HOME
        (h / "Downloads").mkdir()
        (h / "Downloads" / "home.conf").write_text("[Interface]\nPrivateKey = abc\n")
        (h / "Downloads" / "work.ovpn").write_text("client\nremote vpn.example.com 1194\n")
        (h / "Downloads" / "nginx.conf").write_text("server { listen 80; }\n")
        got = {f["name"]: f["type"] for f in self.m.find_vpn_files(h)}
        self.assertEqual(got, {"home": "wireguard", "work": "openvpn"})


if __name__ == "__main__":
    unittest.main()
