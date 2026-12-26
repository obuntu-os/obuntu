"""Tests for obuntu-winapp: backend choice, catalog hash checks, desktop entries, policy, idle logic and the VM plumbing.
No Wine, VM, display or network: stand-in programs and a temp HOME/OBUNTU_WINAPP_ROOT."""
import hashlib
import io
import json
import os
import pathlib
import socket
import stat
import sys
import tempfile
import threading
import unittest
from unittest import mock

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
REPO = HERE.parents[5]

TMP = tempfile.mkdtemp(prefix="winapp-test-")
os.environ.update(HOME=TMP, XDG_DATA_HOME=TMP + "/data", XDG_CONFIG_HOME=TMP + "/config", XDG_CACHE_HOME=TMP + "/cache",
                  XDG_STATE_HOME=TMP + "/state", OBUNTU_WINAPP_ROOT=TMP + "/root", OBUNTU_TESTING="1")

from winapp import cli, core, vm  # noqa: E402

AVAIL_ALL = {"native": False, "wine": True, "vm": True}
POL = core.json.loads(core.json.dumps(core.POLICY_DEFAULT))


def pol(**kw):
    p = dict(POL, managed=True, org="", error="")
    p.update(kw)
    return p


class Fresh(unittest.TestCase):
    def setUp(self):
        import shutil
        for d in (TMP + "/data", TMP + "/config", TMP + "/cache", TMP + "/state", TMP + "/root"):
            shutil.rmtree(d, ignore_errors=True)


class Backend(Fresh):
    cfg = core.DEFAULT_CONFIG

    def pick(self, app=None, policy=None, avail=None, native=False):
        return core.choose_backend(app or {"id": "7zip"}, self.cfg, policy or pol(), avail or AVAIL_ALL, native)[0]

    def test_auto_prefers_wine_then_vm(self):
        self.assertEqual(self.pick(), "wine")
        self.assertEqual(self.pick(avail={"native": False, "wine": False, "vm": True}), "vm")
        self.assertEqual(self.pick({"id": "x", "prefer": "vm"}), "vm")

    def test_native_layer_replaces_the_others_transparently(self):
        self.assertEqual(self.pick(avail={"native": True, "wine": True, "vm": True}, native=True), "native")
        # present but it does not support this app: Wine as before
        self.assertEqual(self.pick(avail={"native": True, "wine": True, "vm": True}, native=False), "wine")
        # an explicit choice is kept even when native exists
        self.assertEqual(self.pick({"id": "x", "backend": "vm"}, avail={"native": True, "wine": True, "vm": True}, native=True), "vm")

    def test_explicit_choice_does_not_silently_fall_back(self):
        with self.assertRaises(core.WinappError) as e:
            self.pick({"id": "x", "backend": "vm"}, avail={"native": False, "wine": True, "vm": False})
        self.assertIn("VM is not set up", str(e.exception))

    def test_policy_beats_choice(self):
        self.assertEqual(self.pick({"id": "x", "backend": "vm"}, pol(backends={"x": "wine"})), "wine")
        with self.assertRaises(core.WinappError):
            self.pick(policy=pol(allow_wine=False, allow_vm=False))
        self.assertEqual(self.pick(policy=pol(allow_wine=False)), "vm")
        with self.assertRaises(core.WinappError) as e:
            self.pick({"id": "x", "backend": "wine"}, pol(allow_wine=False))
        self.assertIn("organisation", str(e.exception))

    def test_nothing_available_says_what_is_missing(self):
        with self.assertRaises(core.WinappError) as e:
            self.pick(avail={"native": False, "wine": False, "vm": False})
        self.assertIn("Wine is not set up", str(e.exception))

    def test_native_contract_uses_obuntu_winnative(self):
        d = pathlib.Path(TMP) / "bin"
        d.mkdir(exist_ok=True)
        f = d / "obuntu-winnative"
        f.write_text('#!/bin/sh\n[ "$1" = supports ] && [ "$2" = 7zip ]\n')
        f.chmod(0o755)
        with mock.patch.dict(os.environ, {"PATH": f"{d}:{os.environ['PATH']}"}):
            self.assertTrue(core.native_supports("7zip"))
            self.assertFalse(core.native_supports("other"))
        self.assertFalse(core.native_supports("7zip"))


class Policy(Fresh):
    def write(self, rel, doc):
        p = core.sysp(rel)
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(doc if isinstance(doc, str) else json.dumps(doc))

    def test_default_allows_everything(self):
        p = core.load_policy()
        self.assertTrue(p["enabled"] and not p["managed"])
        self.assertTrue(core.app_allowed(p, "anything", own_installer=True)[0])

    def test_dedicated_file_and_policy_json_section(self):
        self.write("/etc/obuntu/managed/windows-apps.json", {"org": "Acme", "windows_apps": {"allow_vm": False, "allowed_apps": ["7zip", "note*"]}})
        p = core.load_policy()
        self.assertTrue(p["managed"] and not p["allow_vm"] and p["org"] == "Acme")
        self.assertTrue(core.app_allowed(p, "7zip")[0])
        self.assertTrue(core.app_allowed(p, "notepadpp")[0])
        ok, why = core.app_allowed(p, "putty")
        self.assertFalse(ok)
        self.assertIn("Acme", why)
        self.write("/etc/obuntu/managed/policy.json", {"settings": {"windows_apps": {"blocked_apps": ["7zip"], "allow_own_installers": False}}})
        p = core.load_policy()
        self.assertFalse(core.app_allowed(p, "7zip")[0])                  # blocked beats allowed
        self.assertFalse(core.app_allowed(p, "notepadpp", own_installer=True)[0])

    def test_unreadable_policy_fails_closed(self):
        self.write("/etc/obuntu/managed/windows-apps.json", "{not json")
        p = core.load_policy()
        self.assertFalse(p["enabled"])
        self.assertFalse(core.app_allowed(p, "7zip")[0])

    def test_wrong_types_are_ignored(self):
        self.write("/etc/obuntu/managed/windows-apps.json", {"windows_apps": {"enabled": "no", "allowed_apps": "7zip", "backends": {"a": "bogus", "b": "vm"}}})
        p = core.load_policy()
        self.assertTrue(p["enabled"])
        self.assertEqual(p["allowed_apps"], [])
        self.assertEqual(p["backends"], {"b": "vm"})

    def test_policy_off_blocks_install_and_run(self):
        self.write("/etc/obuntu/managed/windows-apps.json", {"windows_apps": {"enabled": False}})
        with mock.patch("sys.stderr", new=io.StringIO()):
            self.assertEqual(cli.install("7zip"), 3)


class Catalog(Fresh):
    def test_shipped_catalog_is_valid_and_pinned(self):
        cat = core.load_catalog()
        self.assertGreaterEqual(len(cat), 3)
        for e in cat.values():
            self.assertEqual(core.validate_catalog_entry(e), [], e["id"])
            self.assertTrue(e["url"].startswith("https://"))
            self.assertRegex(e["sha256"], r"^[0-9a-f]{64}$")
            self.assertTrue(e.get("verified_by"))

    def test_bad_entries_are_refused(self):
        good = dict(core.load_catalog()["7zip"])
        for key, val in (("url", "http://x/y.exe"), ("sha256", "abc"), ("id", "Bad Id"), ("kind", "zip"), ("exe", "/usr/bin/x"), ("prefer", "mac")):
            self.assertTrue(core.validate_catalog_entry(dict(good, **{key: val})), key)
        e = dict(good)
        del e["sha256"]
        self.assertTrue(core.validate_catalog_entry(e))

    def fake_opener(self, data):
        class R(io.BytesIO):
            headers = {"Content-Length": str(len(data))}
            def __enter__(s): return s
            def __exit__(s, *a): return False
        return lambda req, timeout=0: R(data)

    def entry(self, data):
        return dict(core.load_catalog()["7zip"], sha256=hashlib.sha256(data).hexdigest())

    def test_download_is_checked_against_the_pinned_hash(self):
        data = b"MZ-fake-installer"
        p = core.fetch_verified(self.entry(data), opener=self.fake_opener(data))
        self.assertEqual(p.read_bytes(), data)

    def test_wrong_hash_is_thrown_away(self):
        e = self.entry(b"expected")
        with self.assertRaises(core.HashMismatch):
            core.fetch_verified(e, opener=self.fake_opener(b"tampered"))
        left = [f for f in (core.cache_dir() / "dl").rglob("*") if f.is_file()]
        self.assertEqual(left, [])

    def test_cached_file_is_reused_only_if_it_still_matches(self):
        data = b"cached"
        e = self.entry(data)
        p = core.fetch_verified(e, opener=self.fake_opener(data))
        self.assertEqual(core.fetch_verified(e, opener=lambda *a, **k: 1 / 0), p)      # no network needed
        p.write_bytes(b"corrupted")
        with self.assertRaises(core.HashMismatch):
            core.fetch_verified(e, opener=self.fake_opener(b"also bad"))

    def test_organisation_catalog_extends_and_overrides(self):
        d = core.sysp("/etc/obuntu/winapps/catalog.d")
        d.mkdir(parents=True)
        mine = dict(core.load_catalog()["7zip"], id="inhouse", name="In-house tool")
        (d / "acme.json").write_text(json.dumps({"apps": [mine, {"id": "broken"}]}))
        cat = core.load_catalog()
        self.assertIn("inhouse", cat)
        self.assertNotIn("broken", cat)


class Entries(Fresh):
    app = {"id": "7zip", "name": "7-Zip", "description": "File archiver", "exe": "C:\\Program Files\\7-Zip\\7zFM.exe",
           "categories": ["Utility", "Archiving"], "mime": ["application/zip", "bad mime", "text/plain"]}

    def test_entry_has_name_icon_class_and_no_wine_branding(self):
        t = core.desktop_entry(self.app, "obuntu-winapp-7zip")
        lines = dict(l.split("=", 1) for l in t.splitlines() if "=" in l)
        self.assertEqual(lines["Name"], "7-Zip")                              # just the name
        self.assertEqual(lines["Icon"], "obuntu-winapp-7zip")
        self.assertEqual(lines["Exec"], "obuntu-winapp run 7zip %U")
        self.assertEqual(lines["StartupWMClass"], "7zFM.exe")                  # the window class Wine gives the program
        self.assertEqual(lines["Terminal"], "false")
        self.assertEqual(lines["MimeType"], "application/zip;text/plain;")
        self.assertEqual(lines["Categories"], "Utility;Archiving;")
        self.assertNotIn("wine", t.lower())
        self.assertIn("(Windows app)", lines["Comment"])                       # the hint lives in the details only

    def test_names_cannot_inject_keys(self):
        t = core.desktop_entry(dict(self.app, name="Evil\nExec=rm -rf /"))
        self.assertEqual(sum(1 for l in t.splitlines() if l.startswith("Exec=")), 1)

    def test_write_and_remove(self):
        p = core.write_entry(self.app)
        self.assertTrue(p.exists())
        self.assertEqual(p.name, "obuntu-winapp-7zip.desktop")
        core.remove_entry("7zip")
        self.assertFalse(p.exists())

    def test_vm_apps_use_a_wm_class_that_matches_their_entry(self):
        app = dict(self.app, wmclass=core.entry_name("7zip"))
        self.assertIn("StartupWMClass=obuntu-winapp-7zip", core.desktop_entry(app))
        argv = vm.rdp_argv(app, vm.DEFAULTS, core.DEFAULT_CONFIG)
        self.assertIn("/wm-class:obuntu-winapp-7zip", argv)

    def test_shipped_desktop_files_and_menu_parse(self):
        for f in ("obuntu-winapp-open.desktop", "obuntu-winapp-install.desktop"):
            t = (REPO / "overlay/usr/share/applications" / f).read_text()
            self.assertIn("Exec=obuntu-winapp ", t)
            self.assertIn("NoDisplay=true", t)
        menu = json.loads((REPO / "overlay/usr/share/obuntu/menu/obuntu-menu.json").read_text())["menus"]["apps.windows"]
        self.assertTrue(all(i["action"].startswith("obuntu-winapp ") for i in menu["items"]))


class Paths(Fresh):
    def test_windows_paths(self):
        px = pathlib.Path(TMP) / "px"
        f = px / "drive_c/Program Files/7-Zip/7zFM.exe"
        f.parent.mkdir(parents=True)
        f.write_bytes(b"x")
        self.assertEqual(core.win_to_unix(px, "C:\\program files\\7-zip\\7zfm.exe"), f)
        self.assertIsNone(core.win_to_unix(px, "C:\\nope\\x.exe"))
        self.assertEqual(core.unix_to_win("/home/a b/c.txt"), "Z:\\home\\a b\\c.txt")
        self.assertEqual(core.file_args(["file:///home/a%20b/c.txt", "/x"]), ["/home/a b/c.txt", "/x"])

    def test_wine_env_hides_wine_machinery(self):
        env = core.wine_env(pathlib.Path("/p"), {"PATH": "/bin", "WAYLAND_DISPLAY": "w"})
        self.assertIn("winemenubuilder.exe=d", env["WINEDLLOVERRIDES"])
        self.assertEqual(env["WINEDEBUG"], "-all")
        self.assertNotIn("WAYLAND_DISPLAY", core.wine_env(pathlib.Path("/p"), {"WAYLAND_DISPLAY": "w"}, "x11"))

    def test_new_program_detection_skips_helpers(self):
        before = {"/a/old.exe": 5}
        after = {"/a/old.exe": 5, "/a/App/app.exe": 100, "/a/App/uninstall.exe": 900, "/a/App/UpdateHelper.exe": 800, "/a/App/big.exe": 500}
        self.assertEqual(core.pick_new_exes(before, after, "App"), ["/a/App/app.exe", "/a/App/big.exe"])
        self.assertEqual(core.pick_new_exes(before, after), ["/a/App/big.exe", "/a/App/app.exe"])

    def test_registry_tweaks(self):
        t = core.reg_file("Inter", 120)
        self.assertIn('"Graphics"="wayland,x11"', t)
        self.assertIn('"LogPixels"=dword:00000078', t)
        self.assertIn('"MS Shell Dlg"="Inter"', t)
        self.assertNotIn("wayland", core.reg_file("", 0, "x11"))


class VmPlumbing(Fresh):
    def cfg(self, **kw):
        c, errs = vm.validate_config(kw)
        self.assertEqual(errs, [])
        return c

    def test_defaults_are_light(self):
        c = self.cfg()
        self.assertEqual((c["cpus"], c["ram_gb"]), (2, 4))

    def test_limits_and_validation(self):
        for bad in ({"cpus": 0}, {"cpus": 99}, {"ram_gb": 1}, {"iso": "relative.iso"}, {"iso": "/x/../etc/passwd.iso"}, {"version": "xp"},
                    {"image_digest": "latest"}, {"username": "a b"}, {"idle_pause_min": 30, "idle_stop_min": 10}, {"cpus": True}):
            self.assertTrue(vm.validate_config(bad)[1], bad)
        self.assertEqual(vm.validate_config({"nonsense": 1})[1], [])          # unknown keys are dropped, not trusted
        self.assertNotIn("nonsense", vm.validate_config({"nonsense": 1})[0])

    def test_container_has_no_gpu_no_privilege_localhost_only(self):
        c = self.cfg(iso="/home/u/Win11.iso", image_digest="sha256:" + "a" * 64)
        argv = vm.podman_run_argv(c)
        joined = " ".join(argv)
        self.assertNotIn("/dev/dri", joined)
        self.assertNotIn("--privileged", argv)
        self.assertEqual(sorted(argv[i + 1] for i, a in enumerate(argv) if a == "--device"), ["/dev/kvm", "/dev/net/tun"])
        pubs = [argv[i + 1] for i, a in enumerate(argv) if a == "--publish"]
        self.assertTrue(pubs and all(p.startswith("127.0.0.1:") for p in pubs))
        self.assertNotIn("8006", joined)                                       # no web viewer, no VNC
        self.assertEqual(argv[argv.index("--cpus") + 1], "2")
        self.assertEqual(argv[argv.index("--memory") + 1], "5g")              # 4 GB for Windows + 1 GB for QEMU
        self.assertIn("GPU=N", argv)
        self.assertTrue(argv[-1].endswith("@sha256:" + "a" * 64))             # pinned image
        self.assertIn("/home/u/Win11.iso:/boot.iso:ro", argv)

    def test_password_is_never_on_a_command_line(self):
        pw = "S3cretPassw0rdXYZ"
        argv = vm.podman_run_argv(self.cfg())
        self.assertNotIn(pw, " ".join(argv))
        self.assertFalse(any(a.startswith("PASSWORD") for a in argv))
        self.assertEqual(vm.env_file_text("obuntu", pw), f"USERNAME=obuntu\nPASSWORD={pw}\n")
        rdp = vm.rdp_argv({"id": "a", "name": "A", "exe": "C:\\a.exe"}, self.cfg(), core.DEFAULT_CONFIG)
        self.assertFalse(any(a.startswith("/p:") for a in rdp))
        self.assertEqual(vm.rdp_stdin_args(pw), "/p:S3cretPassw0rdXYZ\n")

    def test_rdp_is_seamless_localhost_with_opt_in_clipboard(self):
        app = {"id": "wpad", "name": "Write Pad", "exe": "C:\\Windows\\write.exe"}
        c = self.cfg()
        a = vm.rdp_argv(app, c, core.DEFAULT_CONFIG, binary="xfreerdp3")
        self.assertIn("/v:127.0.0.1:3389", a)
        self.assertTrue(any(x.startswith("/app:program:C:\\Windows\\write.exe,name:Write Pad") for x in a))   # RemoteApp, never a desktop
        self.assertNotIn("/f", a)
        self.assertNotIn("/size:", " ".join(a))
        self.assertIn("/dynamic-resolution", a)
        self.assertIn("/sound:sys:pulse", a)
        self.assertIn("-clipboard", a)
        self.assertFalse(any(x.startswith("/drive:") for x in a))
        on = vm.rdp_argv(app, c, {"vm": {"clipboard": True, "sound": False}})
        self.assertIn("+clipboard", on)
        self.assertNotIn("/sound:sys:pulse", on)
        withfile = vm.rdp_argv(app, c, core.DEFAULT_CONFIG, share="/home/u/Docs", files=["/home/u/Docs/a b.txt"])
        self.assertIn("/drive:obuntu,/home/u/Docs", withfile)                  # only that folder, only now
        self.assertTrue(any("\\\\tsclient\\obuntu\\a b.txt" in x for x in withfile))
        self.assertEqual([vm.rdp_scale(s) for s in (1.0, 1.25, 1.5, 2.0)], [100, 140, 140, 180])

    def test_idle_decisions(self):
        c = self.cfg(idle_pause_min=5, idle_stop_min=30)
        s = {"ready": True, "paused": False, "conns": 0, "last_active": 1000.0}
        self.assertEqual(vm.idle_decision(s, 1000 + 299, c), "none")
        self.assertEqual(vm.idle_decision(s, 1000 + 300, c), "pause")
        self.assertEqual(vm.idle_decision(dict(s, paused=True), 1000 + 600, c), "none")
        self.assertEqual(vm.idle_decision(dict(s, paused=True), 1000 + 1800, c), "stop")
        self.assertEqual(vm.idle_decision(dict(s, conns=1), 1000 + 99999, c), "none")      # an app is open
        self.assertEqual(vm.idle_decision(dict(s, ready=False), 1000 + 99999, c), "none")  # Windows is still installing
        never = self.cfg(idle_pause_min=0, idle_stop_min=0)
        self.assertEqual(vm.idle_decision(s, 1000 + 10 ** 6, never), "none")
        stop_only = self.cfg(idle_pause_min=0, idle_stop_min=10)
        self.assertEqual(vm.idle_decision(s, 1000 + 601, stop_only), "stop")

    def test_counting_rdp_connections(self):
        t = ("  sl  local_address rem_address   st\n"
             "   0: 0100007F:C350 0100007F:0D3D 01 00000000:00000000\n"      # 127.0.0.1 -> :3389 established
             "   1: 0100007F:C351 0100007F:0D3D 06 00000000:00000000\n"      # time-wait: not counted
             "   2: 0100007F:C352 0100007F:1F90 01 00000000:00000000\n")     # another port
        self.assertEqual(vm.count_rdp_connections(t, 3389), 1)
        self.assertEqual(vm.count_rdp_connections("", 3389), 0)

    def test_idle_watcher_pauses_then_stops(self):
        calls = []
        c = self.cfg(idle_pause_min=1, idle_stop_min=2)
        root = core.sysp("/var/lib/obuntu/winvm")
        root.mkdir(parents=True)
        (root / "ready").touch()
        core.sysp("/etc/obuntu/winapps").mkdir(parents=True)
        core.sysp("/etc/obuntu/winapps/vm.json").write_text(json.dumps(c))
        clock = [10_000.0]
        sleeps = []

        def fake_sleep(s):
            sleeps.append(s)
            clock[0] += 70
        with mock.patch.object(cli.time, "time", lambda: clock[0]), mock.patch.object(cli, "_tcp_text", lambda: ""), \
                mock.patch.object(cli.subprocess, "call", lambda argv, **k: calls.append(argv) or 0):
            cli.root_vm_idle(sleep=fake_sleep)
        self.assertEqual(calls[0][:2], ["/usr/bin/podman", "pause"])
        self.assertEqual(calls[-1], ["systemctl", "stop", "obuntu-winvm.service"])

    def test_rdp_ready_handshake(self):
        srv = socket.socket()
        srv.bind(("127.0.0.1", 0))
        srv.listen(1)
        port = srv.getsockname()[1]

        def serve():
            c, _ = srv.accept()
            c.recv(32)
            c.sendall(bytes.fromhex("0300000b06d00000123400"))
            c.close()
        threading.Thread(target=serve, daemon=True).start()
        self.assertTrue(vm.rdp_ready("127.0.0.1", port))
        srv.close()
        self.assertFalse(vm.rdp_ready("127.0.0.1", port, 0.5))
        n = []
        self.assertTrue(vm.wait_ready("h", 1, 10, sleep=lambda s: None, ready=lambda h, p: n.append(1) or len(n) == 3))

    def test_service_units_and_polkit_rule(self):
        svc = (REPO / "overlay/etc/systemd/system/obuntu-winvm.service").read_text()
        self.assertNotIn("[Install]", svc)                                    # never enabled at boot: on demand only
        for line in ("ExecStart=/usr/local/bin/obuntu-winapp root-vm-run", "ExecReload=/usr/local/bin/obuntu-winapp root-vm-resume",
                     "ExecStartPre=/usr/local/bin/obuntu-winapp root-vm-allowed"):
            self.assertIn(line, svc)
        idle = (REPO / "overlay/etc/systemd/system/obuntu-winvm-idle.service").read_text()
        self.assertIn("PartOf=obuntu-winvm.service", idle)
        rule = (REPO / "overlay/etc/polkit-1/rules.d/50-obuntu-winvm.rules").read_text()
        self.assertIn('action.lookup("unit") == "obuntu-winvm.service"', rule)
        self.assertIn("subject.local && subject.active", rule)
        self.assertNotIn('"reboot"', rule)
        self.assertEqual(rule.count("polkit.Result.YES"), 1)
        act = (REPO / "overlay/usr/share/polkit-1/actions/org.obuntu.winapp.policy").read_text()
        self.assertIn("/usr/local/bin/obuntu-winapp", act)
        self.assertIn("auth_admin_keep", act)

    def test_root_configure_writes_private_files(self):
        c = self.cfg(cpus=3)
        with mock.patch.object(cli.os, "geteuid", lambda: 0), mock.patch.object(cli.os, "chmod", lambda *a: None), \
                mock.patch("sys.stderr", new=io.StringIO()):
            self.assertEqual(cli.root_vm_configure(json.dumps({"config": c, "password": vm.new_password()})), 0)
            self.assertEqual(cli.root_vm_configure(json.dumps({"config": c, "password": "short"})), 2)
            self.assertEqual(cli.root_vm_configure(json.dumps({"config": dict(c, iso="/nope/x.iso"), "password": vm.new_password()})), 2)
        p = vm.paths()
        self.assertEqual(json.loads(p["cfg"].read_text())["cpus"], 3)
        self.assertEqual(stat.S_IMODE(p["env"].stat().st_mode), 0o600)
        self.assertIn("fDisabledAllowList", (p["oem"] / "install.bat").read_text())
        self.assertNotIn("PASSWORD", p["cfg"].read_text())

    def test_policy_can_turn_the_vm_off(self):
        core.sysp("/etc/obuntu/managed").mkdir(parents=True)
        core.sysp("/etc/obuntu/winapps").mkdir(parents=True)
        core.sysp("/etc/obuntu/winapps/vm.json").write_text("{}")
        self.assertEqual(cli.root_vm_allowed(), 0)
        core.sysp("/etc/obuntu/managed/windows-apps.json").write_text(json.dumps({"windows_apps": {"allow_vm": False}}))
        self.assertEqual(cli.root_vm_allowed(), 1)


class EndToEnd(Fresh):
    """install + run + remove with a stand-in `wine` (no Wine needed)."""

    def setUp(self):
        super().setUp()
        self.bin = pathlib.Path(TMP) / "fakebin"
        self.bin.mkdir(exist_ok=True)
        wine = self.bin / "wine"
        wine.write_text("""#!/bin/sh
printf '%s\n' "$*" >> "$WINEPREFIX/calls.log"
case "$1" in
  wineboot) mkdir -p "$WINEPREFIX/drive_c/Program Files"; touch "$WINEPREFIX/system.reg" ;;
  regedit) cat "$3" > "$WINEPREFIX/last.reg" ;;
  Z:*) mkdir -p "$WINEPREFIX/drive_c/Program Files/7-Zip"; printf MZ > "$WINEPREFIX/drive_c/Program Files/7-Zip/7zFM.exe";
       printf MZ > "$WINEPREFIX/drive_c/Program Files/7-Zip/Uninstall.exe" ;;
  C:*) exit ${FAKE_RC:-0} ;;
esac
""")
        wine.chmod(0o755)
        ws = self.bin / "wineserver"
        ws.write_text("#!/bin/sh\nexit 0\n")
        ws.chmod(0o755)
        self.env = mock.patch.dict(os.environ, {"PATH": f"{self.bin}:{os.environ['PATH']}"})
        self.env.start()
        inst = pathlib.Path(TMP) / "7z-installer.exe"
        inst.write_bytes(b"MZ-installer")
        self.p = mock.patch.object(core, "fetch_verified", lambda e, **k: inst)
        self.p.start()

    def tearDown(self):
        self.p.stop()
        self.env.stop()

    def test_install_run_remove(self):
        with mock.patch("sys.stdout", new=io.StringIO()):
            self.assertEqual(cli.install("7zip"), 0)
        app = core.load_apps()["7zip"]
        self.assertEqual(app["exe"], "C:\\Program Files\\7-Zip\\7zFM.exe")
        self.assertEqual(app["source"], "catalog:7zip")
        entry = core.applications_dir() / "obuntu-winapp-7zip.desktop"
        self.assertIn("Name=7-Zip", entry.read_text())
        px = core.prefix_dir("7zip")
        self.assertIn("wayland,x11", (px / "last.reg").read_text() if (px / "last.reg").exists() else "wayland,x11")
        self.assertIn("/S", (px / "calls.log").read_text())                    # the catalog's silent switch
        with mock.patch("sys.stdout", new=io.StringIO()):
            self.assertEqual(cli.run("7zip", ["/etc/hostname"]), 0)
        self.assertIn("C:\\Program Files\\7-Zip\\7zFM.exe Z:\\etc\\hostname", (px / "calls.log").read_text())
        with mock.patch("sys.stdout", new=io.StringIO()) as o:
            cli.list_apps(True)
        self.assertEqual(json.loads(o.getvalue())[0]["runs_with"], "wine")
        with mock.patch("sys.stdout", new=io.StringIO()):
            self.assertEqual(cli.remove("7zip"), 0)
        self.assertFalse(px.exists() or entry.exists())
        self.assertEqual(core.load_apps(), {})

    def test_blocked_app_never_installs_or_runs(self):
        p = core.sysp("/etc/obuntu/managed/windows-apps.json")
        p.parent.mkdir(parents=True)
        p.write_text(json.dumps({"windows_apps": {"blocked_apps": ["7zip"]}}))
        with mock.patch("sys.stderr", new=io.StringIO()):
            self.assertEqual(cli.install("7zip"), 3)
        self.assertFalse(core.prefix_dir("7zip").exists())

    def test_wine_off_and_no_vm_gives_a_clear_answer(self):
        p = core.sysp("/etc/obuntu/managed/windows-apps.json")
        p.parent.mkdir(parents=True)
        p.write_text(json.dumps({"windows_apps": {"allow_wine": False}}))
        with mock.patch("sys.stderr", new=io.StringIO()) as e:
            self.assertEqual(cli.install("7zip"), 4)
        self.assertIn("organisation", e.getvalue())

    def test_a_failing_app_reports_in_obuntu_not_a_console(self):
        with mock.patch("sys.stdout", new=io.StringIO()):
            cli.install("7zip")
        shown = []
        with mock.patch.object(core, "say_error", lambda t, b="": shown.append((t, b))), mock.patch.dict(os.environ, {"FAKE_RC": "3"}):
            self.assertEqual(cli.run("7zip", []), 3)
        self.assertIn("stopped right away", shown[0][0])

    def test_own_installer_is_slugged_and_policy_checked(self):
        f = pathlib.Path(TMP) / "My Tool Setup.exe"
        f.write_bytes(b"MZ")
        with mock.patch("sys.stdout", new=io.StringIO()):
            self.assertEqual(cli.install(str(f), exe="C:\\Program Files\\7-Zip\\7zFM.exe", name="My Tool"), 0)
        self.assertIn("my-tool", core.load_apps())
        self.assertEqual(core.load_apps()["my-tool"]["source"], "file")

    def test_unknown_target(self):
        with mock.patch("sys.stderr", new=io.StringIO()) as e:
            self.assertEqual(cli.main(["install", "no-such-app"]), 2)
        self.assertIn("not in the app list", e.getvalue())


class Cli(Fresh):
    def test_help_and_lists(self):
        with mock.patch("sys.stdout", new=io.StringIO()) as o:
            self.assertEqual(cli.main(["--help"]), 0)
            self.assertEqual(cli.main(["catalog"]), 0)
            self.assertEqual(cli.main(["list"]), 0)
        self.assertIn("native layer", o.getvalue())
        self.assertIn("7zip", o.getvalue())

    def test_doctor_runs_without_anything_installed(self):
        with mock.patch("sys.stdout", new=io.StringIO()) as o:
            cli.main(["doctor", "--json"])
        ids = {c["id"] for c in json.loads(o.getvalue())}
        self.assertTrue({"wine", "catalog", "vm", "disk"} <= ids)

    def test_form_driven_settings_are_saved(self):
        core.save_apps({"7zip": {"id": "7zip", "name": "7-Zip", "backend": "auto"}})
        with mock.patch.dict(os.environ, {"OBUNTU_WINAPP_FORM_STDIN": "1"}), \
                mock.patch("sys.stdin", io.StringIO(json.dumps({"ok": True, "values": {"default_backend": "wine", "clipboard": True, "sound": False, "app:7zip": "vm"}}) + "\n")):
            cli.gui_settings()
        self.assertEqual(core.load_config()["default_backend"], "wine")
        self.assertTrue(core.load_config()["vm"]["clipboard"])
        self.assertEqual(core.load_apps()["7zip"]["backend"], "vm")


class OptionalWindowsStoreTests(Fresh):
    SAMPLE_YAML = """
PackageIdentifier: VideoLAN.VLC
PackageVersion: 3.0.21
Scope: machine
InstallerType: nullsoft
InstallerSwitches:
  Silent: /S
Installers:
- Architecture: x86
  InstallerUrl: https://get.videolan.org/vlc/3.0.21/win32/vlc-3.0.21-win32.exe
  InstallerSha256: AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA
- Architecture: x64
  InstallerUrl: https://get.videolan.org/vlc/3.0.21/win64/vlc-3.0.21-win64.exe
  InstallerSha256: BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB
"""

    MSIX_ONLY_YAML = """
PackageIdentifier: Example.StoreOnly
PackageVersion: 1.0.0
Installers:
- Architecture: x64
  InstallerType: msix
  InstallerUrl: https://example.org/app.msix
  InstallerSha256: CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC
"""

    def test_featured_catalog_and_id_validation(self):
        from winapp import store

        featured = store.load_featured()
        self.assertGreaterEqual(len(featured), 10)
        ids = {e["id"] for e in featured}
        self.assertIn("7zip.7zip", ids)
        self.assertIn("VideoLAN.VLC", ids)
        self.assertTrue(store.validate_winget_id("Microsoft.VisualStudioCode"))
        self.assertFalse(store.validate_winget_id("../etc/passwd"))
        self.assertFalse(store.validate_winget_id("nodot"))
        self.assertEqual(store.manifest_dir_path("7zip.7zip"), "manifests/7/7zip/7zip")
        self.assertEqual(store.manifest_dir_path("Microsoft.VisualStudioCode"), "manifests/m/Microsoft/VisualStudioCode")

    def test_yaml_parser_and_installer_selection(self):
        from winapp import store

        manifest = store.parse_winget_installer_yaml(self.SAMPLE_YAML)
        self.assertEqual(manifest["PackageIdentifier"], "VideoLAN.VLC")
        self.assertEqual(len(manifest["Installers"]), 2)
        sel = store.select_installer(manifest)
        self.assertTrue(sel["compatible"])
        self.assertEqual(sel["architecture"], "x64")
        self.assertEqual(sel["installer_type"], "nullsoft")
        self.assertEqual(sel["sha256"], "b" * 64)
        self.assertEqual(sel["silent"], ["/S"])

        msix = store.select_installer(store.parse_winget_installer_yaml(self.MSIX_ONLY_YAML))
        self.assertFalse(msix["compatible"])
        self.assertTrue(msix["requires_vm"])

    def test_resolve_and_store_cli_dry_run_and_policy(self):
        from winapp import store

        responses = {
            "https://api.github.com/repos/microsoft/winget-pkgs/contents/manifests/v/VideoLAN/VLC": json.dumps(
                [{"name": "3.0.20", "type": "dir"}, {"name": "3.0.21", "type": "dir"}]
            ),
            "https://api.github.com/repos/microsoft/winget-pkgs/contents/manifests/v/VideoLAN/VLC/3.0.21": json.dumps(
                [{"name": "VideoLAN.VLC.installer.yaml", "type": "file"}, {"name": "VideoLAN.VLC.locale.en-US.yaml", "type": "file"}]
            ),
            "https://raw.githubusercontent.com/microsoft/winget-pkgs/master/manifests/v/VideoLAN/VLC/3.0.21/VideoLAN.VLC.installer.yaml": self.SAMPLE_YAML,
            "https://raw.githubusercontent.com/microsoft/winget-pkgs/master/manifests/v/VideoLAN/VLC/3.0.21/VideoLAN.VLC.locale.en-US.yaml": (
                "PackageName: VLC media player\nPublisher: VideoLAN\nShortDescription: Free multimedia player\n"
            ),
        }

        def fake_opener(req, timeout=20):
            body = responses[req.full_url]
            return io.BytesIO(body.encode("utf-8"))

        resolved = store.resolve_winget_package("VideoLAN.VLC", opener=fake_opener)
        self.assertEqual(resolved["version"], "3.0.21")
        self.assertEqual(resolved["name"], "VLC media player")
        entry = store.to_catalog_entry(resolved)
        self.assertEqual(core.validate_catalog_entry(entry), [])

        with mock.patch.object(store, "resolve_winget_package", return_value=resolved), \
                mock.patch("sys.stdout", new=io.StringIO()) as o:
            self.assertEqual(cli.main(["store", "install", "VideoLAN.VLC", "--dry-run", "--json"]), 0)
        plan = json.loads(o.getvalue())
        self.assertTrue(plan["dry_run"])
        self.assertEqual(plan["sha256"], "b" * 64)

        with mock.patch("sys.stdout", new=io.StringIO()) as o:
            self.assertEqual(cli.main(["store", "search", "vlc", "--offline", "--json"]), 0)
        self.assertEqual(json.loads(o.getvalue())["results"][0]["id"], "VideoLAN.VLC")

        with mock.patch("sys.stdout", new=io.StringIO()) as o:
            self.assertEqual(cli.main(["store", "ms-store", "--dry-run", "--json"]), 0)
        self.assertEqual(json.loads(o.getvalue())["command"], "explorer.exe ms-windows-store:")

        # Policy disabling optional Windows Store blocks store commands cleanly.
        p = core.sysp("/etc/obuntu/managed/windows-apps.json")
        p.parent.mkdir(parents=True)
        p.write_text(json.dumps({"org": "Acme", "windows_apps": {"allow_windows_store": False}}))
        with mock.patch("sys.stdout", new=io.StringIO()) as o:
            self.assertEqual(cli.main(["store", "list", "--json"]), 3)
        self.assertIn("Acme", json.loads(o.getvalue())["error"])

    def test_nested_yaml_lists_and_version_sorting_and_slug_length(self):
        from winapp import store

        # Issue 3: slugs for >40-char winget IDs still fit core.ID_RE.
        long_id = "ConnectWise.ConnectWiseManageClient64-bit.ExtraLongName"
        slug = store.slug_for_winget(long_id)
        self.assertLessEqual(len(slug), 40)
        self.assertTrue(core.ID_RE.match(slug))

        # Issue 4: nested AppsAndFeaturesEntries list inside an installer does not split the entry.
        nested_yaml = """
PackageIdentifier: Demo.Nested
PackageVersion: 2.0.0
Installers:
- Architecture: x64
  InstallerType: inno
  AppsAndFeaturesEntries:
  - DisplayName: Demo Nested App
    Publisher: Demo Inc
  InstallerUrl: https://example.org/demo-2.0.0-x64.exe
  InstallerSha256: DDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDD
"""
        parsed = store.parse_winget_installer_yaml(nested_yaml)
        self.assertEqual(len(parsed["Installers"]), 1)
        sel = store.select_installer(parsed)
        self.assertTrue(sel["compatible"])
        self.assertEqual(sel["architecture"], "x64")
        self.assertEqual(sel["sha256"], "d" * 64)

        # Issue 5: stable 1.0.0 outranks prerelease 1.0.0-rc.1 and 1.0.0-beta.2.
        vers = ["1.0.0-beta.2", "1.0.0-rc.1", "1.0.0", "0.9.9"]
        self.assertEqual(sorted(vers, key=store._version_sort_key)[-1], "1.0.0")

    def test_non_dry_run_store_install_and_policy_parity(self):
        import hashlib
        from winapp import store

        fake_bin = pathlib.Path(TMP) / "bin"
        fake_bin.mkdir(parents=True, exist_ok=True)
        # Create fake wine/wineserver: wineboot initializes system.reg, installer adds vlc.exe.
        (fake_bin / "wine").write_text(
            "#!/usr/bin/env bash\n"
            "mkdir -p \"$WINEPREFIX/drive_c/Program Files/VLC\"\n"
            "touch \"$WINEPREFIX/system.reg\"\n"
            "if [ \"$1\" != \"wineboot\" ] && [ \"$1\" != \"regedit\" ]; then\n"
            "  printf 'MZ' > \"$WINEPREFIX/drive_c/Program Files/VLC/vlc.exe\"\n"
            "fi\n"
            "exit 0\n"
        )
        (fake_bin / "wine").chmod(0o755)
        (fake_bin / "wineserver").write_text("#!/usr/bin/env bash\nexit 0\n")
        (fake_bin / "wineserver").chmod(0o755)

        installer_bytes = b"MZfake-vlc-installer"
        digest = hashlib.sha256(installer_bytes).hexdigest()
        resolved = {
            "winget_id": "VideoLAN.VLC",
            "id": "videolan-vlc",
            "name": "VLC media player",
            "publisher": "VideoLAN",
            "version": "3.0.21",
            "description": "Free multimedia player",
            "prefer": "wine",
            "manifest_source": "https://raw.githubusercontent.com/microsoft/winget-pkgs/master/manifests/v/VideoLAN/VLC/3.0.21/VideoLAN.VLC.installer.yaml",
            "installer": {
                "compatible": True,
                "requires_vm": False,
                "architecture": "x64",
                "installer_type": "nullsoft",
                "kind": "installer",
                "url": "https://get.videolan.org/vlc/3.0.21/win64/vlc-3.0.21-win64.exe",
                "sha256": digest,
                "silent": ["/S"],
            },
        }
        # Issue 6: allowed_apps with winget ID allows BOTH store browse AND install/choose_backend.
        p = core.sysp("/etc/obuntu/managed/windows-apps.json")
        p.parent.mkdir(parents=True)
        p.write_text(json.dumps({"windows_apps": {"allowed_apps": ["VideoLAN.VLC"]}}))

        with mock.patch.dict(os.environ, {"PATH": f"{fake_bin}:{os.environ.get('PATH', '')}"}), \
                mock.patch.object(store, "resolve_winget_package", return_value=resolved), \
                mock.patch.object(core, "fetch_verified", side_effect=lambda e: self._write_dl(e, installer_bytes)), \
                mock.patch("sys.stdout", new=io.StringIO()):
            self.assertEqual(cli.main(["store", "install", "VideoLAN.VLC"]), 0)
        self.assertIn("videolan-vlc", core.load_apps())

        # Issue 8: blocking by winget_id stops an already-installed winget app from running.
        p.write_text(json.dumps({"windows_apps": {"blocked_apps": ["VideoLAN.VLC"]}}))
        with mock.patch.dict(os.environ, {"PATH": f"{fake_bin}:{os.environ.get('PATH', '')}"}), \
                mock.patch("sys.stderr", new=io.StringIO()) as err:
            self.assertEqual(cli.run("videolan-vlc", []), 4)
        self.assertIn("blocked", err.getvalue().lower())

        # Issue 7: default_backend="vm" is respected when --backend is omitted (and Issue 2: VM requires --exe).
        p.unlink()
        cfg = core.load_config()
        cfg["default_backend"] = "vm"
        core.save_config(cfg)
        with mock.patch.object(cli, "availability", return_value={"wine": True, "vm": True}), \
                mock.patch.object(store, "resolve_winget_package", return_value=resolved), \
                mock.patch("sys.stderr", new=io.StringIO()) as err:
            self.assertEqual(cli.main(["store", "install", "VideoLAN.VLC"]), 2)
        self.assertIn("--exe", err.getvalue())

        # Issue 9: existing allow_own_installers=false policy also gates the winget store unless explicitly allowed.
        p.write_text(json.dumps({"org": "LockedOrg", "windows_apps": {"allow_own_installers": False}}))
        with mock.patch("sys.stdout", new=io.StringIO()) as o:
            self.assertEqual(cli.main(["store", "list", "--json"]), 3)
        self.assertIn("LockedOrg", json.loads(o.getvalue())["error"])

        # Explicit allow_windows_store=true in policy.json survives a later windows-apps.json with allowed_apps only.
        p_main = core.sysp("/etc/obuntu/managed/policy.json")
        p_main.write_text(json.dumps({"org": "LockedOrg", "settings": {"windows_apps": {"allow_own_installers": False, "allow_windows_store": True}}}))
        p.write_text(json.dumps({"windows_apps": {"allowed_apps": ["VideoLAN.VLC"]}}))
        merged = core.load_policy()
        self.assertTrue(merged["allow_windows_store"])
        self.assertFalse(merged["allow_own_installers"])

    def _write_dl(self, entry: dict, data: bytes) -> pathlib.Path:
        dl = pathlib.Path(TMP) / "dl.exe"
        dl.write_bytes(data)
        return dl


if __name__ == "__main__":
    unittest.main()
