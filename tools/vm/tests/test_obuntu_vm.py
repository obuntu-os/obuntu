#!/usr/bin/env python3
"""Offline tests for tools/vm (throwaway datagen VMs) and the guest capture script's pure logic.

Run:  python3 tools/vm/tests/test_obuntu_vm.py
No VM, no QEMU, no compositor, no display, no network: obuntu_vm.launch() and the guest Session are patched
to fail the test if anything tries to start a VM or touch a session; QEMU command lines are only built and
checked.
"""
from __future__ import annotations

import atexit
import json
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

_TMP = tempfile.mkdtemp(prefix="obuntu-vm-tests-")
atexit.register(shutil.rmtree, _TMP, True)
HERE = pathlib.Path(__file__).resolve().parent.parent
REPO = HERE.parents[1]
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(HERE / "guest"))
sys.path.insert(0, str(REPO / "tools/datasets"))

import gen_ui_grounding as G  # noqa: E402
import obuntu_capture as C  # noqa: E402
import obuntu_vm as V  # noqa: E402



def _no_vm(*a, **k):  # noqa: ANN001
    raise AssertionError(f"test tried to start a VM or a guest session: {a[:1]}")


BODY = ("- **Intel & AMD 64-bit (`amd64`):** [`obuntu-26.04.1-amd64.iso`](https://assets.obuntu.dev/iso/v1.3.0/"
        "obuntu-26.04.1-amd64.iso) (**2.6G**)\n- **ARM:** [`obuntu-26.04.1-arm64.iso`](https://assets.obuntu.dev/"
        "iso/v1.3.0/obuntu-26.04.1-arm64.iso)\n")
SUMS = ("c759d69625cfe51322192e711179652a714052517d508f84e14f41ecb11ef74c  obuntu-26.04.1-amd64.iso\n"
        "cc4386c07ca39d4a5863a2229e6039020254b89b7b3fe47bb6e90544f4fc21e6  obuntu-26.04.1-arm64.iso\n")
PUB = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIFakeFakeFakeFakeFakeFakeFakeFakeFakeFakeFake obuntu-datagen\n"


def good_argv(**kw) -> list[str]:  # noqa: ANN003
    d = pathlib.Path(_TMP)
    args = dict(disk=d / "disk.qcow2", vars_fd=d / "vars.fd", ssh_port=2222, serial_log=d / "serial.log",
                ovmf_code="/usr/share/OVMF/OVMF_CODE_4M.fd", run_id="t1")
    args.update(kw)
    return V.qemu_argv(**args)


class TestRelease(unittest.TestCase):
    def test_parse(self) -> None:
        info = V.parse_release(BODY, SUMS)
        self.assertEqual(info["name"], "obuntu-26.04.1-amd64.iso")
        self.assertTrue(info["url"].startswith("https://assets.obuntu.dev/"))
        self.assertEqual(info["sha256"][:8], "c759d696")
        self.assertEqual(V.parse_release(BODY, SUMS, "arm64")["sha256"][:8], "cc4386c0")

    def test_missing_link_or_sum(self) -> None:
        with self.assertRaises(SystemExit):
            V.parse_release("no links here", SUMS)
        with self.assertRaises(SystemExit):
            V.parse_release(BODY, "deadbeef  other.iso\n")
        with self.assertRaises(SystemExit):  # malformed hash is ignored, so nothing matches
            V.parse_release(BODY, "xyz  obuntu-26.04.1-amd64.iso\n")

    def test_fetch_skips_verified(self) -> None:
        d = pathlib.Path(_TMP) / "fetch"
        d.mkdir()
        iso = d / "obuntu-1-amd64.iso"
        iso.write_bytes(b"iso")
        sha = V.sha256_file(iso)
        (d / "obuntu-1-amd64.iso.sha256").write_text(f"{sha}  {iso.name}\n")
        with mock.patch.object(V.subprocess, "run", side_effect=AssertionError("must not download")):
            self.assertEqual(V.fetch_iso(d, {"name": iso.name, "url": "https://x/y", "sha256": sha}), iso)
        self.assertEqual(V.cached_iso(d), iso)

    def test_fetch_rejects_bad_hash(self) -> None:
        d = pathlib.Path(_TMP) / "fetch-bad"
        d.mkdir()
        (d / "obuntu-2-amd64.iso.part").write_bytes(b"corrupt")
        with mock.patch.object(V.subprocess, "run") as run:
            with self.assertRaises(SystemExit):
                V.fetch_iso(d, {"name": "obuntu-2-amd64.iso", "url": "https://x/y", "sha256": "0" * 64})
            self.assertIn("curl", run.call_args[0][0])
        self.assertFalse((d / "obuntu-2-amd64.iso").exists())


class TestSeed(unittest.TestCase):
    def test_credentials_are_generated(self) -> None:
        a, b = V.gen_credentials(), V.gen_credentials()
        self.assertRegex(a["username"], r"^demo[0-9a-f]{4}$")
        self.assertNotEqual(a["password"], b["password"])
        self.assertGreaterEqual(len(a["password"]), 20)
        self.assertEqual(a["realname"], "Demo User")

    def test_user_data(self) -> None:
        creds = {"username": "demo1a2b", "password": "x", "hostname": "obuntu-demo", "realname": "Demo User"}
        ud = V.make_user_data(creds, "$6$salt$hash", PUB)
        self.assertTrue(ud.startswith("#cloud-config\n"))
        cfg = json.loads(ud.split("\n", 1)[1])["autoinstall"]
        self.assertEqual(cfg["identity"]["username"], "demo1a2b")
        self.assertEqual(cfg["identity"]["password"], "$6$salt$hash")
        self.assertNotIn("x", cfg["identity"]["password"].split("$")[-1])  # the hash, never the password
        self.assertFalse(cfg["ssh"]["allow-pw"])
        self.assertEqual(cfg["ssh"]["authorized-keys"], [PUB.strip()])
        self.assertNotIn("interactive-sections", cfg)  # fully unattended
        self.assertNotIn("early-commands", cfg)        # no guided installer on a VT
        self.assertEqual(cfg["shutdown"], "poweroff")
        late = "\n".join(cfg["late-commands"])
        for must in ("install-obuntu-overlay.sh", "/cdrom/obuntu-overlay", V.MARKER, "[initial_session]",
                     "NOPASSWD", "ufw allow 22/tcp", "QT_LINUX_ACCESSIBILITY_ALWAYS_ON"):
            self.assertIn(must, late)
        self.assertNotIn("jordan", ud)

    def test_iso_late_commands_match_repo_autoinstall(self) -> None:
        repo_ud = (REPO / "iso/autoinstall/user-data").read_text()
        for cmd in V.iso_late_commands():
            self.assertIn(cmd.split(" -- ")[0][:40], repo_ud)

    def test_bad_inputs(self) -> None:
        with self.assertRaises(SystemExit):
            V.datagen_late_commands("root; rm -rf /")
        with self.assertRaises(SystemExit):
            V.make_user_data(V.gen_credentials(), "$6$a$b", "ssh-rsa AAAA")

    def test_write_seed(self) -> None:
        d = pathlib.Path(_TMP) / "seed"
        with mock.patch.object(V.subprocess, "run") as run:
            iso = V.write_seed(d, "#cloud-config\n{}\n", "iid-1")
        argv = run.call_args[0][0]
        self.assertIn("CIDATA", argv)
        self.assertEqual(iso, d / "seed.iso")
        self.assertIn("instance-id: iid-1", (d / "seed/meta-data").read_text())

    @unittest.skipUnless(shutil.which("openssl"), "openssl missing")
    def test_hash_password(self) -> None:
        h = V.hash_password("not-a-real-password")
        self.assertTrue(h.startswith("$6$"))
        self.assertNotIn("not-a-real-password", h)


class TestIsolation(unittest.TestCase):
    def test_default_argv_is_isolated(self) -> None:
        argv = good_argv()
        j = " ".join(argv)
        self.assertIn("-display none", j)
        self.assertIn("-nodefaults", argv)
        self.assertIn("hostfwd=tcp:127.0.0.1:2222-:22", j)
        self.assertIn("virtio-gpu-pci,xres=1920,yres=1080", argv)
        self.assertIn(f"product={V.SMBIOS_PRODUCT}", j)
        self.assertNotIn("gl=on", j)
        self.assertNotIn("vnc", j)
        self.assertEqual(argv[argv.index("-smp") + 1], "4")
        self.assertEqual(argv[argv.index("-m") + 1], "8192")

    def test_install_argv(self) -> None:
        d = pathlib.Path(_TMP)
        argv = good_argv(cdroms=(d / "a.iso", d / "seed.iso"), kernel=d / "vmlinuz", initrd=d / "initrd",
                         append="autoinstall ds=nocloud ---", no_reboot=True)
        self.assertIn("-no-reboot", argv)
        self.assertIn("-kernel", argv)

    def test_caps(self) -> None:
        with self.assertRaises(SystemExit):
            good_argv(cpus=5)
        with self.assertRaises(SystemExit):
            good_argv(mem_mb=8193)
        with self.assertRaises(SystemExit):
            good_argv(cpus=0)

    def test_rejects(self) -> None:
        base = good_argv()

        def patched(old: str, new: str) -> list[str]:
            return [a.replace(old, new) for a in base]

        bad = [
            patched("virtio-gpu-pci,xres=1920", "virtio-gpu-gl-pci,xres=1920"),
            patched("virtio-gpu-pci,xres=1920", "virtio-gpu-pci,gl=on,xres=1920"),
            patched("tcp:127.0.0.1:2222", "tcp:0.0.0.0:2222"),
            patched("tcp:127.0.0.1:2222", "tcp::2222"),
            patched("user,id=n0", "tap,id=n0"),
            [a if a != "none" or base[i - 1] != "-display" else "gtk" for i, a in enumerate(base)],
            [a for a in base if a != "-nodefaults"],
            base + ["-vnc", "127.0.0.1:0"],
            base + ["-spice", "port=5930"],
            base + ["-virtfs", "local,path=/home,mount_tag=h"],
            base + ["-device", "vfio-pci,host=01:00.0"],
            base + ["-device", "usb-host,vendorid=1"],
            base + ["-usb"],
            base + ["-device", "virtio-keyboard-pci"],
            base + ["-drive", "file=/dev/sda,format=raw"],
            base + ["-display", "egl-headless"],
            base + ["-chardev", "socket,id=c,path=/tmp/x"],
            base + ["-nic", "user"],
        ]
        for argv in bad:
            with self.subTest(argv=" ".join(argv)[-80:]):
                with self.assertRaises(SystemExit):
                    V.check_isolation(argv)

    def test_private_vm_link(self) -> None:
        a = good_argv(link=("listen", 45123, "52:54:00:aa:00:01"))
        j = " ".join(a)
        self.assertIn("socket,id=n1,listen=127.0.0.1:45123", j)
        self.assertIn("user,id=n0,restrict=on,hostfwd=tcp:127.0.0.1:2222-:22", j, "the NAT NIC cannot reach out")
        V.check_isolation(good_argv(link=("connect", 45123, "52:54:00:aa:00:02")))
        self.assertNotIn("restrict=on", " ".join(good_argv()))
        for bad in (("listen", 1, "aa:bb:cc:dd:ee:ff"), ("udp", 45123, "52:54:00:aa:00:01")):
            with self.assertRaises(SystemExit):
                good_argv(link=bad)
        for evil in ("socket,id=n1,listen=0.0.0.0:45123", "socket,id=n1,connect=192.168.1.5:45123",
                     "socket,id=n1,mcast=230.0.0.1:1234", "socket,id=n1,udp=127.0.0.1:1", "tap,id=n1"):
            with self.assertRaises(SystemExit, msg=evil):
                V.check_isolation(a + ["-netdev", evil])

    def test_launch_rechecks_and_nices(self) -> None:
        argv = good_argv()
        with mock.patch.object(V.subprocess, "Popen") as po:
            V.launch(argv, pathlib.Path(_TMP) / "q.log")
        cmd = po.call_args[0][0]
        self.assertEqual(cmd[:3], ["nice", "-n", "10"])
        with mock.patch.object(V.subprocess, "Popen") as po, self.assertRaises(SystemExit):
            V.launch(argv + ["-vnc", ":0"], pathlib.Path(_TMP) / "q.log")
        po.assert_not_called()

    def test_pid_is_ours(self) -> None:
        self.assertFalse(V.pid_is_ours(os.getpid(), "/x/disk.qcow2"))  # python, not qemu
        self.assertFalse(V.pid_is_ours(0, "/x"))
        self.assertFalse(V.pid_is_ours(1, ""))

    def test_stop_pid_never_touches_foreign(self) -> None:
        with mock.patch.object(V.os, "kill") as k:
            V.stop_pid(1, "/x/disk.qcow2")
            V.stop_pid(os.getpid(), "/x/disk.qcow2")
        k.assert_not_called()

    def test_lock_one_vm_at_a_time(self) -> None:
        d = pathlib.Path(_TMP) / "lock"
        with V.vm_lock(d):
            with self.assertRaises(SystemExit):
                with V.vm_lock(d):
                    pass
        with V.vm_lock(d):  # released
            pass


class TestCli(unittest.TestCase):
    def parse(self, *argv: str):  # noqa: ANN202
        a = V.build_parser().parse_args(["--vm-dir", f"{_TMP}/vm", *argv])
        V.validate_resources(a)
        return a

    def test_defaults(self) -> None:
        a = self.parse("capture")
        self.assertEqual((a.cpus, a.mem_mb, a.target), (4, 8192, 220))
        a = self.parse("capture", "--target", "10", "--", "--settle", "2")
        self.assertEqual(a.extra, ["--", "--settle", "2"])
        cmd = self.parse("ssh", "c1", "--", "uname", "-a").command
        self.assertEqual([c for c in cmd if c != "--"], ["uname", "-a"])

    def test_limits(self) -> None:
        for argv in (["boot", "c1", "--cpus", "8"], ["capture", "--mem-mb", "16384"], ["build-base", "--cpus", "0"]):
            with self.subTest(argv=argv), self.assertRaises(SystemExit):
                self.parse(*argv)
        with self.assertRaises(SystemExit):
            a = V.build_parser().parse_args(["--vm-dir", str(REPO / "vm"), "status"])
            V.validate_resources(a)

    def test_names(self) -> None:
        for bad in ("../x", "A", "", "x/y", "-x", "a" * 50):
            with self.subTest(bad=bad), self.assertRaises(SystemExit):
                V.run_dir(pathlib.Path(_TMP), bad)
        self.assertEqual(V.run_dir(pathlib.Path(_TMP), "cap-1").name, "cap-1")

    def test_clone_needs_base(self) -> None:
        with self.assertRaises(SystemExit):
            V.clone(pathlib.Path(_TMP) / "nobase", "c1")

    def test_status_empty(self) -> None:
        self.assertEqual(V.main(["--vm-dir", f"{_TMP}/empty", "status"]), 0)


class TestGuards(unittest.TestCase):
    def fake_vm(self, product: str = "obuntu-datagen-vm", marker: bool = True) -> tuple[str, str]:
        d = pathlib.Path(tempfile.mkdtemp(dir=_TMP))
        (d / "product_name").write_text(product + "\n")
        if marker:
            (d / "disposable").write_text("x")
        return str(d / "product_name"), str(d / "disposable")

    def test_in_disposable_vm(self) -> None:
        kvm = ["sh", "-c", "echo kvm"]
        none = ["sh", "-c", "echo none; exit 1"]
        p, m = self.fake_vm()
        self.assertTrue(G.in_disposable_vm(p, m, kvm))
        self.assertFalse(G.in_disposable_vm(p, m, none))
        self.assertFalse(G.in_disposable_vm(*self.fake_vm(product="Precision 7680"), kvm))
        self.assertFalse(G.in_disposable_vm(*self.fake_vm(marker=False), kvm))
        self.assertFalse(G.in_disposable_vm("/nonexistent", m, kvm))

    def test_this_host_is_not_the_vm(self) -> None:
        # whatever machine runs the tests, it was not started by obuntu_vm.py with the datagen SMBIOS name
        prod = pathlib.Path("/sys/class/dmi/id/product_name")
        if prod.is_file() and prod.read_text().strip() == G.DATAGEN_VM_PRODUCT:
            self.skipTest("running inside a datagen VM")
        self.assertFalse(G.in_disposable_vm())

    def test_refusal_session_socket(self) -> None:
        with mock.patch.dict(os.environ, {"OBUNTU_DATAGEN_DISPOSABLE": "1"}), \
                mock.patch.object(G, "has_graphical_session", return_value="a Wayland session socket"):
            with mock.patch.object(G, "in_disposable_vm", return_value=False):
                self.assertIn("not a disposable machine", G.disposable_refusal(True))
            with mock.patch.object(G, "in_disposable_vm", return_value=True):
                self.assertEqual(G.disposable_refusal(True), "")
            self.assertTrue(G.disposable_refusal(False))

    def test_guest_capture_refusal(self) -> None:
        with mock.patch.dict(os.environ, {"OBUNTU_DATAGEN_DISPOSABLE": "1"}):
            with mock.patch.object(G, "in_disposable_vm", return_value=False):
                self.assertIn("not an obuntu_vm datagen VM", C.refusal(True))
            with mock.patch.object(G, "in_disposable_vm", return_value=True):
                self.assertEqual(C.refusal(True), "")
                self.assertTrue(C.refusal(False))
        with mock.patch.dict(os.environ, {"OBUNTU_DATAGEN_DISPOSABLE": ""}), \
                mock.patch.object(G, "in_disposable_vm", return_value=True):
            self.assertTrue(C.refusal(True))

    def test_guest_main_refuses_on_host(self) -> None:
        with mock.patch.object(G, "in_disposable_vm", return_value=False), \
                mock.patch.dict(os.environ, {"OBUNTU_DATAGEN_DISPOSABLE": "1"}), \
                mock.patch.object(C, "Session", side_effect=AssertionError("must not touch a session")):
            with self.assertRaises(SystemExit):
                C.main(["--disposable-vm", "--out", f"{_TMP}/never"])


class TestGuestGeometry(unittest.TestCase):
    CLIENTS = [
        {"address": "0xa", "at": [10, 40], "size": [940, 1030], "pid": 100, "workspace": {"id": 1},
         "floating": False, "focusHistoryID": 1, "mapped": True, "hidden": False, "class": "thunar"},
        {"address": "0xb", "at": [600, 300], "size": [700, 500], "pid": 200, "workspace": {"id": 1},
         "floating": True, "focusHistoryID": 0, "mapped": True, "hidden": False, "class": "foot"},
        {"address": "0xc", "at": [0, 0], "size": [800, 600], "pid": 300, "workspace": {"id": 2},
         "floating": False, "focusHistoryID": 2, "mapped": True, "hidden": False, "class": "other"},
    ]
    LAYERS = {"Virtual-1": {"levels": {
        "0": [{"address": "0x1", "x": 0, "y": 0, "w": 1920, "h": 1080, "namespace": "wallpaper", "pid": 50}],
        "2": [{"address": "0x2", "x": 0, "y": 0, "w": 1920, "h": 32, "namespace": "bar", "pid": 50}],
        "3": [{"address": "0x3", "x": 1400, "y": 40, "w": 400, "h": 300, "namespace": "panel", "pid": 50}]}}}

    def surfaces(self):  # noqa: ANN201
        return C.surfaces_from_hypr(self.CLIENTS, self.LAYERS, {1})

    def test_surfaces(self) -> None:
        s = self.surfaces()
        self.assertEqual({x["name"] for x in s}, {"thunar", "foot", "wallpaper", "bar", "panel"})  # ws 2 hidden
        z = {x["name"]: x["z"] for x in s}
        self.assertLess(z["wallpaper"], z["thunar"])
        self.assertLess(z["thunar"], z["foot"])
        self.assertLess(z["foot"], z["bar"])
        self.assertLess(z["bar"], z["panel"])

    def test_match_surface(self) -> None:
        s = [x for x in self.surfaces() if x["pid"] == 50]
        self.assertEqual(C.match_surface((400, 300), s)["name"], "panel")
        self.assertEqual(C.match_surface((1920, 33), s)["name"], "bar")
        self.assertIsNone(C.match_surface((500, 500), s))
        twins = [dict(s[0], x=0), dict(s[0], x=100, address="0x9")]
        self.assertIsNone(C.match_surface((1920, 1080), twins))  # ambiguous: refuse to guess

    def test_to_screen_and_occlusion(self) -> None:
        s = {x["name"]: x for x in self.surfaces()}
        btn = C.to_screen([20, 30, 100, 30], s["thunar"])
        self.assertEqual(btn, [30, 70, 100, 30])
        hidden = C.to_screen([700, 400, 50, 20], s["thunar"])  # under the floating terminal
        pbtn = C.to_screen([10, 10, 80, 24], s["panel"])
        els = [
            {"ext": btn, "z": s["thunar"]["z"], "surface_id": "0xa", "raw_showing": True},
            {"ext": hidden, "z": s["thunar"]["z"], "surface_id": "0xa", "raw_showing": True},
            {"ext": pbtn, "z": s["panel"]["z"], "surface_id": "0x3", "raw_showing": True},
            {"ext": [100, 500, 40, 20], "z": s["wallpaper"]["z"], "surface_id": "0x1", "raw_showing": True},
        ]
        C.mark_occlusion(els, self.surfaces())
        self.assertEqual([e["occluded"] for e in els], [False, True, False, True])
        self.assertEqual([e["showing"] for e in els], [True, False, True, False])

    def test_capture_dir_builds_records(self) -> None:
        """A guest capture dir (screen-coordinate elements) goes through gen_ui_grounding --build as-is."""
        d = pathlib.Path(_TMP) / "cap"
        (d / "images").mkdir(parents=True)
        (d / "a11y").mkdir()
        from PIL import Image
        Image.new("RGB", (G.W, G.H), (20, 20, 30)).save(d / "images/0000-x-panel.png")
        els = []
        for i, (role, name) in enumerate((("push button", "Open"), ("label", "Documents"), ("check box", "Wi-Fi"))):
            ext = [300 + 120 * i, 400, 100, 30]
            els.append({"role": role, "name": name, "states": ["enabled", "showing", "visible"], "ext": ext,
                        "bbox": [ext[0], ext[1], ext[0] + 100, ext[1] + 30], "showing": True, "frame": [0, 0, G.W, G.H],
                        "clip": None, "depth": 3, "app": "quickshell", "surface": "layer:panel", "z": 11.0,
                        "coords": "screen", "origin": "hyprctl-surface", "occluded": False})
        els.append(dict(els[0], name="Hidden", showing=False, occluded=True))
        (d / "a11y/0000-x-panel.json").write_text(json.dumps(els))
        (d / "captures.json").write_text(json.dumps({
            "captures": [{"scene": "0000-x-panel", "theme": "x", "image": "images/0000-x-panel.png",
                          "a11y": "a11y/0000-x-panel.json", "baseline": ""}],
            "source": "obuntu-vm", "renderer_tag": "hyprland-vm-virtio-gpu-llvmpipe"}))
        stats = G.build_records(d, limit=50, per_scene=8)
        self.assertEqual(stats["records"], 3)
        recs = [json.loads(x) for x in (d / "records.jsonl").read_text().splitlines()]
        self.assertTrue(all(r["origin"] == "hyprctl-surface" for r in recs))
        self.assertTrue(all(r["source"] == "obuntu-vm" for r in recs))
        self.assertNotIn("Hidden", {r["target"]["name"] for r in recs})
        r = next(r for r in recs if r["target"]["name"] == "Open")
        self.assertEqual(r["target"]["bbox"], [300, 400, 400, 430])

    def test_scenes_and_browser_argv(self) -> None:
        argv = C.browser_argv("brave-browser", pathlib.Path("/home/demo"), "http://127.0.0.1:8765/form.html")
        self.assertIn("--force-renderer-accessibility", argv)
        self.assertTrue(argv[-1].startswith("http://127.0.0.1:"))
        for page in C.WEB_PAGES.values():
            self.assertNotIn("http", page[1])  # local pages only, nothing to sign in to

    def test_demo_data(self) -> None:
        home = pathlib.Path(_TMP) / "demo-home"
        C.write_demo_data(home, home / "site")
        self.assertTrue((home / "Documents/Project plan.md").is_file())
        self.assertEqual(sorted(p.name for p in (home / "site").iterdir()), sorted(C.WEB_PAGES))


if __name__ == "__main__":
    with mock.patch.object(V, "boot", _no_vm), mock.patch.object(C, "Session", _no_vm):
        unittest.main(verbosity=1)
