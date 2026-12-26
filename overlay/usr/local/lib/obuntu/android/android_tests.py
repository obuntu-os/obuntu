"""Unit tests for obuntu-android (Waydroid + binderfs + Wayland multi-window APK support).

Runs completely offline without Waydroid, binderfs, root privileges, network, or display.
"""
from __future__ import annotations

import io
import json
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile
import unittest
import zipfile
from contextlib import redirect_stderr, redirect_stdout
from unittest import mock

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
REPO = HERE.parents[5]

TMP = tempfile.mkdtemp(prefix="android-test-")
os.environ.update(
    HOME=TMP,
    XDG_DATA_HOME=TMP + "/data",
    XDG_CONFIG_HOME=TMP + "/config",
    XDG_CACHE_HOME=TMP + "/cache",
    XDG_STATE_HOME=TMP + "/state",
    OBUNTU_ANDROID_ROOT=TMP + "/root",
    OBUNTU_TESTING="1",
)

from android import cli, core  # noqa: E402

SAMPLE_PNG = core.PNG_MAGIC + b"\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x02\x00\x00\x00\x90wS\xde"


def make_apk(
    dest: pathlib.Path,
    *,
    include_manifest: bool = True,
    extra_entries: dict[str, bytes] | None = None,
    include_icon: bool = False,
) -> pathlib.Path:
    dest.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(dest, "w") as zf:
        if include_manifest:
            zf.writestr("AndroidManifest.xml", b"\x03\x00\x08\x00fake-axml-manifest")
        zf.writestr("classes.dex", b"dex\n035\x00")
        if include_icon:
            zf.writestr("res/mipmap-xxxhdpi-v4/ic_launcher.png", SAMPLE_PNG)
        for name, data in (extra_entries or {}).items():
            zf.writestr(name, data)
    return dest


class Fresh(unittest.TestCase):
    def setUp(self) -> None:
        for sub in ("data", "config", "cache", "state", "root", "work", "bin"):
            shutil.rmtree(pathlib.Path(TMP) / sub, ignore_errors=True)
        self.work = pathlib.Path(TMP) / "work"
        self.work.mkdir(parents=True, exist_ok=True)

    def write_root(self, rel: str, content: str | dict) -> pathlib.Path:
        p = core.sysp(rel)
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(content if isinstance(content, str) else json.dumps(content), encoding="utf-8")
        return p


class ApkValidationTests(Fresh):
    def test_valid_apk_passes_and_finds_icon(self):
        apk = make_apk(self.work / "F-Droid_1.20.apk", include_icon=True)
        meta = core.validate_apk(apk)
        self.assertTrue(meta["has_manifest"])
        self.assertTrue(meta["has_dex"])
        self.assertEqual(meta["filename"], "F-Droid_1.20.apk")
        self.assertEqual(meta["icon_member"], "res/mipmap-xxxhdpi-v4/ic_launcher.png")
        self.assertGreater(meta["size"], 0)

    def test_file_uri_unquoted_and_validated(self):
        apk = make_apk(self.work / "My App.apk")
        meta = core.validate_apk(f"file://{self.work}/My%20App.apk")
        self.assertEqual(meta["path"], str(apk.resolve()))

    def test_fake_non_zip_apk_rejected(self):
        fake = self.work / "fake.apk"
        fake.write_text("definitely not a zip file", encoding="utf-8")
        with self.assertRaises(core.AndroidError) as ctx:
            core.validate_apk(fake)
        self.assertIn("not a valid Android APK", str(ctx.exception))

    def test_empty_file_rejected(self):
        empty = self.work / "empty.apk"
        empty.write_bytes(b"")
        with self.assertRaises(core.AndroidError) as ctx:
            core.validate_apk(empty)
        self.assertIn("empty", str(ctx.exception))

    def test_missing_manifest_rejected(self):
        no_manifest = make_apk(self.work / "nomanifest.apk", include_manifest=False)
        with self.assertRaises(core.AndroidError) as ctx:
            core.validate_apk(no_manifest)
        self.assertIn("AndroidManifest.xml", str(ctx.exception))

    def test_zip_slip_traversal_rejected(self):
        for bad_entry in ("../evil.so", "res/../../etc/passwd", "/etc/shadow", "\\windows\\evil.dll", "C:evil.txt"):
            with self.subTest(entry=bad_entry):
                bad = make_apk(self.work / "evil.apk", extra_entries={bad_entry: b"boom"})
                with self.assertRaises(core.AndroidError) as ctx:
                    core.validate_apk(bad)
                self.assertIn("unsafe archive entry path", str(ctx.exception))

    def test_wrong_extension_and_directory_rejected(self):
        zip_not_apk = make_apk(self.work / "archive.zip")
        with self.assertRaises(core.AndroidError):
            core.validate_apk(zip_not_apk)
        d = self.work / "folder.apk"
        d.mkdir()
        with self.assertRaises(core.AndroidError):
            core.validate_apk(d)


class SetupPlanAndRepoTests(Fresh):
    def test_codename_detection_and_fallback(self):
        os_rel = self.write_root(
            "/etc/os-release",
            'NAME="Ubuntu"\nVERSION_CODENAME=resolute\nUBUNTU_CODENAME=resolute\n',
        )
        self.assertEqual(core.detect_ubuntu_codename(os_rel), "resolute")

        # When resolute is published upstream
        chosen, fb = core.resolve_waydroid_codename("resolute", probe=lambda u: "/resolute/" in u)
        self.assertEqual((chosen, fb), ("resolute", False))

        # When resolute is missing, gracefully fall back to questing or noble
        chosen, fb = core.resolve_waydroid_codename("resolute", probe=lambda u: "/questing/" in u)
        self.assertEqual((chosen, fb), ("questing", True))

        chosen, fb = core.resolve_waydroid_codename("resolute", probe=lambda u: "/noble/" in u)
        self.assertEqual((chosen, fb), ("noble", True))

        # Unknown future codename offline falls back to noble
        chosen, fb = core.resolve_waydroid_codename("zephyr", probe=lambda _u: False)
        self.assertEqual((chosen, fb), ("noble", True))

    def test_vanilla_default_setup_plan_and_dry_run(self):
        self.write_root("/etc/os-release", "UBUNTU_CODENAME=resolute\n")
        buf = io.StringIO()
        with redirect_stdout(buf):
            rc = cli.main(["setup", "--dry-run", "--json"])
        self.assertEqual(rc, 0)
        plan = json.loads(buf.getvalue())
        self.assertEqual(plan["system_type"], "VANILLA")
        self.assertEqual(plan["codename"], "resolute")
        self.assertEqual(plan["gpg_fingerprint"], core.WAYDROID_GPG_FPR)
        self.assertEqual(plan["files"][core.MODULES_LOAD_CONF], "binder_linux\n")
        self.assertIn('devices="binder,hwbinder,vndbinder"', plan["files"][core.MODPROBE_CONF])
        self.assertIn("https://repo.waydro.id/", plan["files"][core.APT_SOURCES_FILE])
        self.assertIn("Signed-By: /usr/share/keyrings/waydroid.gpg", plan["files"][core.APT_SOURCES_FILE])

        cmds = plan["commands"]
        self.assertIn(["modprobe", "binder_linux", "devices=binder,hwbinder,vndbinder"], cmds)
        self.assertIn(
            [core.VERIFY_GPG_SCRIPT, core.WAYDROID_KEY_URL, core.APT_KEYRING_FILE, core.WAYDROID_GPG_FPR],
            cmds,
        )
        self.assertIn(["apt-get", "install", "-y", "waydroid", "lxc"], cmds)
        self.assertIn(["waydroid", "init", "-s", "VANILLA"], cmds)
        self.assertIn(["waydroid", "prop", "set", "persist.waydroid.multi_windows", "true"], cmds)
        self.assertIn(["waydroid", "prop", "set", "persist.waydroid.uevent", "true"], cmds)

    def test_gapps_opt_in_setup_plan(self):
        plan = core.build_setup_plan(gapps=True, codename="noble", used_fallback=True)
        self.assertEqual(plan["system_type"], "GAPPS")
        self.assertTrue(plan["used_fallback"])
        self.assertIn(["waydroid", "init", "-s", "GAPPS"], plan["commands"])
        self.assertIn("Suites: noble", plan["files"][core.APT_SOURCES_FILE])


class EnterprisePolicyTests(Fresh):
    def test_default_allows_android(self):
        pol = core.load_policy()
        self.assertTrue(pol["enabled"])
        self.assertTrue(pol["allow_android_apps"])
        self.assertFalse(pol["managed"])
        self.assertTrue(core.check_policy(pol, action="setup")[0])

    def test_ai_json_without_android_key_does_not_block(self):
        self.write_root("/etc/obuntu/managed/ai.json", {"org": "Acme", "keys": {"cloud_ai": False}})
        pol = core.load_policy()
        self.assertTrue(pol["enabled"])
        self.assertTrue(pol["allow_android_apps"])

    def test_ai_json_allow_android_apps_false_blocks_setup_and_install(self):
        self.write_root("/etc/obuntu/managed/ai.json", {"org": "Acme Corp", "allow_android_apps": False})
        apk = make_apk(self.work / "app.apk")

        err = io.StringIO()
        with redirect_stderr(err):
            rc_setup = cli.main(["setup", "--dry-run"])
        self.assertEqual(rc_setup, 3)
        self.assertIn("Acme Corp", err.getvalue())

        err2 = io.StringIO()
        with redirect_stderr(err2):
            rc_install = cli.main(["install", str(apk)])
        self.assertEqual(rc_install, 3)
        self.assertIn("Acme Corp", err2.getvalue())

    def test_policy_json_and_gapps_and_app_blocklist(self):
        self.write_root(
            "/etc/obuntu/managed/policy.json",
            {
                "org": "Contoso",
                "settings": {
                    "android_apps": {
                        "enabled": True,
                        "allow_gapps": False,
                        "blocked_apps": ["com.evil.*"],
                        "allowed_apps": ["org.fdroid.*", "com.evil.*"],
                    }
                },
            },
        )
        pol = core.load_policy()
        self.assertTrue(pol["managed"])
        self.assertTrue(core.check_policy(pol, action="setup", gapps=False)[0])
        ok_gapps, why_gapps = core.check_policy(pol, action="setup", gapps=True)
        self.assertFalse(ok_gapps)
        self.assertIn("GAPPS", why_gapps)

        # Blocked beats allowed
        self.assertFalse(core.check_policy(pol, action="launch", package="com.evil.spy")[0])
        self.assertTrue(core.check_policy(pol, action="launch", package="org.fdroid.fdroid")[0])
        self.assertFalse(core.check_policy(pol, action="launch", package="org.other.app")[0])

    def test_corrupt_managed_policy_fails_closed(self):
        self.write_root("/etc/obuntu/managed/android-apps.json", "{corrupt json")
        pol = core.load_policy()
        self.assertFalse(pol["enabled"])
        self.assertFalse(pol["allow_android_apps"])
        self.assertTrue(pol["managed"])


class WaydroidParsingAndLifecycleTests(Fresh):
    def test_parse_waydroid_app_list(self):
        sample = """
Name: F-Droid
packageName: org.fdroid.fdroid
categories:
\tandroid.intent.category.LAUNCHER

Name: NewPipe
packageName: org.schabi.newpipe
categories:
\tandroid.intent.category.LAUNCHER
\tandroid.intent.category.DEFAULT
"""
        parsed = core.parse_waydroid_app_list(sample)
        self.assertEqual(len(parsed), 2)
        self.assertEqual(parsed[0]["package"], "org.fdroid.fdroid")
        self.assertEqual(parsed[0]["name"], "F-Droid")
        self.assertEqual(parsed[1]["package"], "org.schabi.newpipe")
        self.assertEqual(parsed[1]["categories"], ["android.intent.category.LAUNCHER", "android.intent.category.DEFAULT"])

    def test_desktop_entry_has_wayland_wmclass_and_launch_exec(self):
        text = core.desktop_entry({"package": "org.fdroid.fdroid", "name": "F-Droid"}, icon="obuntu-android-org-fdroid-fdroid")
        self.assertIn("Name=F-Droid\n", text)
        self.assertIn("Exec=obuntu-android launch org.fdroid.fdroid\n", text)
        self.assertIn("StartupWMClass=waydroid.org.fdroid.fdroid\n", text)
        self.assertIn("Icon=obuntu-android-org-fdroid-fdroid\n", text)
        self.assertIn("Terminal=false\n", text)
        self.assertIn("X-Obuntu-Android=true\n", text)

    def _install_fake_waydroid(self) -> tuple[pathlib.Path, pathlib.Path]:
        bindir = pathlib.Path(TMP) / "bin"
        bindir.mkdir(parents=True, exist_ok=True)
        state = self.work / "fake-waydroid-state.json"
        state.write_text(json.dumps({"installed": [], "log": []}), encoding="utf-8")

        fake_wd = bindir / "waydroid"
        fake_wd.write_text(
            f"""#!{sys.executable}
import json, pathlib, sys
state_path = pathlib.Path({str(state)!r})
st = json.loads(state_path.read_text())
args = sys.argv[1:]
st["log"].append(args)
if args[:1] == ["status"]:
    print("Session:\\tRUNNING")
    print("Container:\\tRUNNING")
elif args[:2] == ["prop", "get"]:
    print("true")
elif args[:2] == ["app", "list"]:
    for app in st["installed"]:
        print(f"Name: {{app['name']}}")
        print(f"packageName: {{app['package']}}")
        print("categories:\\n\\tandroid.intent.category.LAUNCHER\\n")
elif args[:2] == ["app", "install"]:
    st["installed"].append({{"name": "F-Droid", "package": "org.fdroid.fdroid"}})
elif args[:2] == ["app", "remove"]:
    pkg = args[2]
    st["installed"] = [a for a in st["installed"] if a["package"] != pkg]
elif args[:2] == ["app", "launch"]:
    pass
elif args[:2] == ["session", "stop"]:
    pass
state_path.write_text(json.dumps(st))
""",
            encoding="utf-8",
        )
        fake_wd.chmod(0o755)
        fake_sc = bindir / "systemctl"
        fake_sc.write_text("#!/bin/sh\necho active\nexit 0\n", encoding="utf-8")
        fake_sc.chmod(0o755)
        return bindir, state

    def test_install_list_launch_remove_and_remove_all_flow(self):
        bindir, state = self._install_fake_waydroid()
        apk = make_apk(self.work / "F-Droid.apk", include_icon=True)

        # Fake initialized waydroid config + images + binder + lxc
        self.write_root(
            "/var/lib/waydroid/waydroid.cfg",
            "[waydroid]\nimages_path = /var/lib/waydroid/images\nsystem_type = VANILLA\n"
            "[properties]\npersist.waydroid.multi_windows = true\npersist.waydroid.uevent = true\n",
        )
        self.write_root("/var/lib/waydroid/images/system.img", "img")
        self.write_root("/var/lib/waydroid/images/vendor.img", "img")
        self.write_root("/proc/modules", "binder_linux 12345 0 - Live 0x0\n")
        self.write_root("/proc/mounts", "binder /dev/binderfs binder rw 0 0\n")

        with mock.patch.dict(os.environ, {"PATH": f"{bindir}:{os.environ['PATH']}", "WAYLAND_DISPLAY": "wayland-1"}):
            # 1. install --json
            buf = io.StringIO()
            with redirect_stdout(buf):
                rc = cli.main(["install", str(apk), "--json"])
            self.assertEqual(rc, 0)
            res = json.loads(buf.getvalue())
            self.assertTrue(res["ok"])
            self.assertEqual(res["package"], "org.fdroid.fdroid")
            self.assertTrue(pathlib.Path(res["desktop_file"]).is_file())
            desktop_txt = pathlib.Path(res["desktop_file"]).read_text(encoding="utf-8")
            self.assertIn("StartupWMClass=waydroid.org.fdroid.fdroid", desktop_txt)

            # Extracted PNG icon exists
            icon_png = core.icons_dir() / "256x256" / "apps" / "obuntu-android-org-fdroid-fdroid.png"
            self.assertTrue(icon_png.is_file())

            # 2. list --json
            buf = io.StringIO()
            with redirect_stdout(buf):
                rc = cli.main(["list", "--json"])
            self.assertEqual(rc, 0)
            listed = json.loads(buf.getvalue())
            self.assertEqual([a["package"] for a in listed], ["org.fdroid.fdroid"])

            # 3. launch
            rc = cli.main(["launch", "org.fdroid.fdroid"])
            self.assertEqual(rc, 0)

            # 4. status --json & doctor --json
            buf = io.StringIO()
            with redirect_stdout(buf):
                rc = cli.main(["status", "--json"])
            self.assertEqual(rc, 0)
            st = json.loads(buf.getvalue())
            self.assertTrue(st["wayland"])
            self.assertTrue(st["binder_loaded"])
            self.assertTrue(st["binderfs"])
            self.assertTrue(st["images_initialized"])
            self.assertEqual(st["system_type"], "VANILLA")
            self.assertTrue(st["multi_windows"])
            self.assertEqual(st["installed_apps_count"], 1)

            buf = io.StringIO()
            with redirect_stdout(buf):
                rc = cli.main(["doctor", "--json"])
            self.assertEqual(rc, 0)
            checks = {c["id"]: c for c in json.loads(buf.getvalue())}
            self.assertEqual(checks["wayland"]["status"], "ok")
            self.assertEqual(checks["binder"]["status"], "ok")
            self.assertEqual(checks["image"]["status"], "ok")
            self.assertEqual(checks["multi-window"]["status"], "ok")

            # 5. remove single app
            buf = io.StringIO()
            with redirect_stdout(buf):
                rc = cli.main(["remove", "org.fdroid.fdroid"])
            self.assertEqual(rc, 0)
            self.assertFalse(pathlib.Path(res["desktop_file"]).exists())
            self.assertFalse(icon_png.exists())

            # 6. remove-all cleans up user state cleanly
            (core.waydroid_user_dir() / "data").mkdir(parents=True, exist_ok=True)
            (core.applications_dir() / "waydroid.com.example.test.desktop").write_text("[Desktop Entry]\n", encoding="utf-8")
            buf = io.StringIO()
            with redirect_stdout(buf):
                rc = cli.main(["remove-all"])
            self.assertEqual(rc, 0)
            self.assertFalse(core.waydroid_user_dir().exists())
            self.assertFalse((core.applications_dir() / "waydroid.com.example.test.desktop").exists())

        log = json.loads(state.read_text())["log"]
        self.assertIn(["app", "launch", "org.fdroid.fdroid"], log)
        self.assertIn(["app", "remove", "org.fdroid.fdroid"], log)
        self.assertIn(["session", "stop"], log)


class DesktopAndFleaIntegrationTests(Fresh):
    def test_apk_desktop_mime_handler(self):
        desktop = REPO / "overlay/usr/share/applications/obuntu-apk-install.desktop"
        self.assertTrue(desktop.is_file())
        txt = desktop.read_text(encoding="utf-8")
        self.assertIn("MimeType=application/vnd.android.package-archive;", txt)
        self.assertIn("Exec=/usr/local/bin/obuntu-android install-file %f", txt)
        self.assertIn("Terminal=false", txt)

    def test_flea_plugin_manifest_and_protocol(self):
        pdir = REPO / "overlay/usr/share/obuntu/flea/plugins/obuntu.android"
        manifest = json.loads((pdir / "manifest.json").read_text(encoding="utf-8"))
        self.assertEqual(manifest["schemaVersion"], 1)
        self.assertEqual(manifest["id"], "obuntu.android")
        action = manifest["menuActions"][0]
        self.assertEqual(action["id"], "install")
        self.assertEqual(action["label"], "Install Android App (.apk)")
        self.assertIn("application/vnd.android.package-archive", action["when"]["mime"])

        run_py = pdir / "run.py"
        self.assertTrue(os.access(run_py, os.X_OK))

        bindir = pathlib.Path(TMP) / "bin"
        bindir.mkdir(parents=True, exist_ok=True)
        fake = bindir / "obuntu-android"
        fake.write_text("#!/bin/sh\necho \"Installed $2\"\nexit 0\n", encoding="utf-8")
        fake.chmod(0o755)

        env = dict(os.environ, PATH=f"{bindir}:/usr/bin:/bin")
        with subprocess.Popen(
            [sys.executable, str(run_py)],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            text=True,
            env=env,
        ) as proc:
            assert proc.stdin and proc.stdout

            def rpc(obj: dict) -> list[dict]:
                proc.stdin.write(json.dumps(obj) + "\n")
                proc.stdin.flush()
                msgs = []
                while True:
                    line = proc.stdout.readline()
                    self.assertTrue(line, "unexpected EOF from plugin")
                    m = json.loads(line)
                    msgs.append(m)
                    if m.get("op") != "progress":
                        return msgs

            self.assertEqual(rpc({"op": "hello", "protocolVersion": 1})[-1], {"op": "ready", "protocolVersion": 1})
            res = rpc({"op": "run", "action": "install", "paths": ["/tmp/Sample.apk"]})
            self.assertEqual(res[0]["op"], "progress")
            self.assertEqual(res[-1]["op"], "done")
            self.assertIn("Sample.apk", res[-1]["message"])

            # Missing paths returns clean error
            err = rpc({"op": "run", "action": "install", "paths": []})
            self.assertEqual(err[-1]["op"], "error")

            proc.stdin.write(json.dumps({"op": "cancel"}) + "\n")
            proc.stdin.flush()
            self.assertEqual(proc.wait(timeout=5), 0)

    def test_cli_entrypoint_help_and_dry_run(self):
        cli_bin = REPO / "overlay/usr/local/bin/obuntu-android"
        self.assertTrue(os.access(cli_bin, os.X_OK))
        r = subprocess.run([sys.executable, str(cli_bin), "--help"], capture_output=True, text=True, timeout=10)
        self.assertEqual(r.returncode, 0)
        self.assertIn("obuntu-android", r.stdout)
        self.assertIn("VANILLA", r.stdout)

        r2 = subprocess.run(
            [sys.executable, str(cli_bin), "setup", "--dry-run", "--json"],
            capture_output=True,
            text=True,
            timeout=10,
            env=dict(os.environ, OBUNTU_ANDROID_ROOT=TMP + "/root", OBUNTU_TESTING="1"),
        )
        self.assertEqual(r2.returncode, 0)
        plan = json.loads(r2.stdout)
        self.assertEqual(plan["system_type"], "VANILLA")
        self.assertTrue(plan["multi_windows"])

    def test_install_file_refused_by_policy_and_bad_apk(self):
        self.write_root("/etc/obuntu/managed/ai.json", {"org": "SecureOrg", "allow_android_apps": False})
        apk = make_apk(self.work / "test.apk")
        err = io.StringIO()
        with redirect_stderr(err):
            rc = cli.main(["install-file", str(apk)])
        self.assertEqual(rc, 3)
        self.assertIn("SecureOrg", err.getvalue())

    def test_root_setup_persists_binder_and_repo_files(self):
        calls = []

        def fake_run(cmd, *args, **kwargs):
            calls.append(list(cmd))
            return subprocess.CompletedProcess(cmd, 0, stdout="", stderr="")

        def fake_call(cmd, *args, **kwargs):
            calls.append(list(cmd))
            return 0

        with mock.patch.dict(os.environ, {"OBUNTU_ANDROID_ALLOW_NONROOT_TEST": "1"}), \
                mock.patch.object(cli.subprocess, "run", side_effect=fake_run), \
                mock.patch.object(cli.subprocess, "call", side_effect=fake_call):
            buf = io.StringIO()
            with redirect_stdout(buf):
                rc = cli.root_setup(codename="resolute", gapps=False)
        self.assertEqual(rc, 0)
        self.assertEqual(core.sysp(core.MODULES_LOAD_CONF).read_text(encoding="utf-8"), "binder_linux\n")
        self.assertIn('devices="binder,hwbinder,vndbinder"', core.sysp(core.MODPROBE_CONF).read_text(encoding="utf-8"))
        self.assertIn("Suites: resolute", core.sysp(core.APT_SOURCES_FILE).read_text(encoding="utf-8"))
        self.assertIn(["waydroid", "init", "-s", "VANILLA"], calls)
        self.assertIn(["waydroid", "prop", "set", "persist.waydroid.multi_windows", "true"], calls)
        self.assertIn(["waydroid", "prop", "set", "persist.waydroid.uevent", "true"], calls)


class OptionalAndroidStoresTest(Fresh):
    def test_builtin_stores_catalog_valid_and_pinned(self):
        from android import store

        stores = store.load_stores()
        self.assertEqual(set(stores.keys()), {"fdroid", "aurora", "obtainium"})
        for sid, entry in stores.items():
            self.assertEqual(store.validate_store_entry(entry), [], f"Invalid store {sid}")
            dl_x64 = store.select_download(entry, machine="x86_64")
            dl_arm = store.select_download(entry, machine="aarch64")
            self.assertTrue(dl_x64["url"].startswith("https://"))
            self.assertEqual(len(dl_x64["sha256"]), 64)
            self.assertTrue(dl_arm["url"].startswith("https://"))
            self.assertEqual(len(dl_arm["sha256"]), 64)
        # Obtainium selects arch-specific APKs for x86_64 and aarch64, and falls back to universal.
        self.assertEqual(store.select_download(stores["obtainium"], machine="x86_64")["arch"], "x86_64")
        self.assertEqual(store.select_download(stores["obtainium"], machine="aarch64")["arch"], "aarch64")
        self.assertEqual(store.select_download(stores["obtainium"], machine="riscv64")["arch"], "universal")

    def test_download_verified_accepts_matching_hash_and_caches(self):
        import hashlib
        from android import store

        payload = b"PK\x03\x04fake-store-apk-bytes"
        digest = hashlib.sha256(payload).hexdigest()
        entry = {
            "id": "demo",
            "name": "Demo Store",
            "package": "org.example.store",
            "url": "https://example.org/demo.apk",
            "sha256": digest,
            "size": len(payload),
        }
        calls = []

        def fake_opener(req, timeout=60):
            calls.append(req.full_url)
            return io.BytesIO(payload)

        path1 = store.download_verified(entry, opener=fake_opener)
        self.assertEqual(path1.read_bytes(), payload)
        self.assertEqual(len(calls), 1)
        # Second call reuses verified cache without hitting network.
        path2 = store.download_verified(entry, opener=fake_opener)
        self.assertEqual(path1, path2)
        self.assertEqual(len(calls), 1)

    def test_download_verified_refuses_hash_mismatch_and_oversized(self):
        import hashlib
        from android import store

        good = b"good-bytes"
        bad = b"tampered-bytes"
        entry = {
            "id": "demo",
            "name": "Demo Store",
            "package": "org.example.store",
            "url": "https://example.org/demo.apk",
            "sha256": hashlib.sha256(good).hexdigest(),
        }
        with self.assertRaises(store.StoreHashMismatch):
            store.download_verified(entry, opener=lambda req, timeout=60: io.BytesIO(bad))

        with self.assertRaises(core.AndroidError):
            store.download_verified(entry, opener=lambda req, timeout=60: io.BytesIO(b"x" * 2048), max_bytes=1024)

    def test_store_cli_list_and_dry_run_and_policy_block(self):
        buf = io.StringIO()
        with redirect_stdout(buf):
            rc = cli.main(["store", "list", "--json"])
        self.assertEqual(rc, 0)
        data = json.loads(buf.getvalue())
        ids = {s["id"] for s in data["stores"]}
        self.assertEqual(ids, {"fdroid", "aurora", "obtainium"})

        buf = io.StringIO()
        with redirect_stdout(buf):
            rc = cli.main(["store", "install", "fdroid", "--dry-run", "--json"])
        self.assertEqual(rc, 0)
        plan = json.loads(buf.getvalue())
        self.assertTrue(plan["dry_run"])
        self.assertEqual(plan["package"], "org.fdroid.fdroid")

        # Enterprise policy disabling optional Android stores blocks store install cleanly.
        self.write_root(
            "/etc/obuntu/managed/android-apps.json",
            {"org": "Acme", "android_apps": {"enabled": True, "allow_android_stores": False}},
        )
        buf = io.StringIO()
        with redirect_stdout(buf):
            rc = cli.main(["store", "install", "fdroid", "--dry-run", "--json"])
        self.assertEqual(rc, 3)
        self.assertIn("Acme", json.loads(buf.getvalue())["error"])

    def test_download_refuses_http_redirect_and_wraps_stream_errors(self):
        import hashlib
        import urllib.request
        from android import store

        # HTTPS -> HTTP downgrade redirect is refused by _HttpsOnlyRedirectHandler.
        handler = store._HttpsOnlyRedirectHandler()
        req = urllib.request.Request("https://example.org/store.apk")
        with self.assertRaises(core.AndroidError):
            handler.redirect_request(req, None, 302, "Found", {}, "http://insecure.example.org/store.apk")

        # Mid-stream read error raises AndroidError cleanly (no raw traceback).
        class FailingResp:
            def __enter__(self):
                return self

            def __exit__(self, *args):
                return False

            def read(self, _n=-1):
                raise TimeoutError("connection reset mid-stream")

        entry = {
            "id": "demo",
            "name": "Demo Store",
            "package": "org.example.store",
            "url": "https://example.org/demo.apk",
            "sha256": hashlib.sha256(b"abc").hexdigest(),
        }
        with self.assertRaises(core.AndroidError) as ctx:
            store.download_verified(entry, opener=lambda req, timeout=60: FailingResp())
        self.assertIn("Could not download Demo Store", str(ctx.exception))

    def test_gui_store_offers_runtime_setup_on_fresh_install(self):
        calls = []

        def fake_status(live=False):
            return {"waydroid_installed": False, "images_initialized": False}

        with mock.patch.dict(os.environ, {"OBUNTU_ANDROID_FORM_STDIN": "1"}), \
                mock.patch.object(core, "collect_status", side_effect=fake_status), \
                mock.patch.object(cli, "pick", return_value="fdroid"), \
                mock.patch.object(cli, "confirm", return_value=True), \
                mock.patch.object(cli.shutil, "which", return_value="/usr/local/bin/obuntu-task"), \
                mock.patch.object(cli.subprocess, "call", side_effect=lambda cmd: calls.append(cmd) or 0):
            rc = cli.cmd_gui("store")
        self.assertEqual(rc, 0)
        self.assertEqual(len(calls), 1)
        self.assertIn("obuntu-android setup && obuntu-android store install fdroid", calls[0][2])


if __name__ == "__main__":
    unittest.main()
