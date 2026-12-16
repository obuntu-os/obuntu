"""Offline unit tests for Enterprise Center (enterprise/center.py, center-apply, obuntu-enterprise-center).

Temporary directories and injected Ctx stand-ins only: never touches the live system, polkit, network or display.
"""
from __future__ import annotations

import contextlib
import datetime as dt
import importlib.machinery
import importlib.util
import io
import json
import os
import pathlib
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest

HERE = pathlib.Path(__file__).resolve().parent
if str(HERE.parent) not in sys.path:
    sys.path.insert(0, str(HERE.parent))

from enterprise import center  # noqa: E402

NOW = dt.datetime(2026, 12, 16, 12, 0, tzinfo=dt.timezone.utc)
CHECKS = [
    {"id": "CE-04", "area": "Firewall", "name": "UFW host firewall enabled", "pass": True, "detail": "Enabled"},
    {"id": "CE-06", "area": "Boot", "name": "UEFI Secure Boot", "pass": True, "detail": "Enabled"},
    {"id": "CE-01", "area": "Updates", "name": "Ubuntu security repos", "pass": True, "detail": "Archive"},
    {"id": "CE-03", "area": "Updates", "name": "Zero pending security patches", "pass": False, "detail": "1 pending"},
    {"id": "CE-08", "area": "Privilege", "name": "Passwordless sudo disabled", "pass": True, "detail": ""},
    {"id": "CE-05", "area": "MAC", "name": "AppArmor", "pass": True, "detail": "Enforcing"},
]


def load_script(path: pathlib.Path, name: str):
    loader = importlib.machinery.SourceFileLoader(name, str(path))
    spec = importlib.util.spec_from_loader(name, loader)
    mod = importlib.util.module_from_spec(spec)
    loader.exec_module(mod)
    return mod


def make_ctx(*, root: pathlib.Path, admin: bool = False, managed: bool = True, cloud: bool = True,
             missing: set[str] | None = None, dir_server: bool = True, perms_managed: bool = True,
             extra_files: dict[str, str] | None = None, overrides: dict[str, object] | None = None):
    missing = missing or set()
    overrides = overrides or {}
    calls: list[list[str]] = []

    files = {
        "/etc/os-release": 'PRETTY_NAME="Obuntu 26.04 LTS"\n',
        "/proc/meminfo": "MemTotal:       16777216 kB\n",
        "/proc/cpuinfo": "model name\t: Test CPU\n",
        "/proc/uptime": "10800.0 0.0\n",
        "/etc/machine-id": "abcdef0123456789abcdef0123456789\n",
        "/run/obuntu/diagnostics.json": json.dumps({
            "timestamp": "2026-12-16T11:30:00+00:00",
            "ce_status": "ATTENTION",
            "checks": CHECKS,
        }),
    }
    if dir_server:
        files[center.DIRECTORY_SERVER_JSON] = json.dumps({"domain": "corp.example", "org": "Example Ltd"})
    if extra_files:
        files.update(extra_files)
    for rel, content in files.items():
        p = root / rel.lstrip("/")
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(content)

    def which(prog: str) -> str | None:
        return None if prog in missing else f"/fake/{prog}"

    def run(argv: list[str], timeout: int = 20) -> tuple[int, str]:
        calls.append(list(argv))
        cmd = " ".join(argv)
        if cmd in overrides:
            val = overrides[cmd]
            return val if isinstance(val, tuple) else (0, json.dumps(val))
        if cmd == "id -nG":
            return 0, "alex sudo users\n"
        if cmd == "obuntu-enterprise status --json":
            if not managed:
                return 0, json.dumps({"enrolled": False, "joined": False, "kind": "", "domain": "", "org": ""})
            if cloud:
                return 0, json.dumps({
                    "enrolled": True, "org": "Example Ltd", "url": "https://cloud.example.test",
                    "ring": "stable", "revoked": False,
                    "last_sync": {"at": "2026-12-16T11:55:00+00:00", "ok": True},
                    "last_checkin": {"at": "2026-12-16T11:55:00+00:00", "ok": True},
                })
            return 0, json.dumps({
                "enrolled": True, "joined": True, "kind": "obuntu", "kind_label": "Obuntu Directory",
                "domain": "corp.example", "org": "Example Ltd", "sssd": "active",
                "greetd_pam": {"ok": True, "missing": []},
            })
        if cmd in ("obuntu-enterprise permissions show --json", "obuntu-enterprise permissions mine --json"):
            if not perms_managed or not managed:
                return 0, json.dumps({"managed": False})
            doc = {
                "managed": True, "org": "Example Ltd", "serial": 4,
                "effective": {
                    "user": "alex", "role": "helpdesk", "role_label": "Helpdesk",
                    "via": "you are in the group “Obuntu Helpdesk”", "sudo": "approved",
                    "helpdesk_actions": ["diagnostics", "updates"],
                    "caps": {
                        "apps": {"label": "Install and remove apps", "allowed": True,
                                 "how": "enforced by polkit", "why": "Helpdesk role allows this."},
                        "secure_boot": {"label": "Change Secure Boot and firmware configuration", "allowed": False,
                                        "how": "enforced by polkit",
                                        "why": "Your organisation does not allow the helpdesk role to do this."},
                    },
                },
            }
            if "show" in cmd:
                doc["model"] = {
                    "groups": {"admin": "Obuntu Admins", "helpdesk": "Obuntu Helpdesk", "user": "Users"},
                    "members": {"admin": ["pat"], "helpdesk": []},
                    "roles": {"admin": {"sudo": "full"}, "helpdesk": {"sudo": "approved"}, "user": {"sudo": "none"}},
                }
            return 0, json.dumps(doc)
        if cmd == "obuntu-policy status --json":
            return 0, json.dumps({
                "enrolled": managed, "managed": managed, "org": "Example Ltd" if managed else "",
                "serial": 4, "expires": "2027-02-01T00:00:00+00:00", "stale": False,
                "pending_changes": 0, "last_apply": {"at": "2026-12-16T11:00:00+00:00"}, "notes": [],
            })
        if cmd == "obuntu-policy show --json":
            if not managed:
                return 0, "{}"
            return 0, json.dumps({
                "org": "Example Ltd",
                "settings": {
                    "screen": {"lock_after_seconds": 300, "require_password_on_resume": True},
                    "usb": {"storage": "block"},
                    "firewall": {"enabled": True, "default_incoming": "deny", "allow": [{"port": 22}]},
                    "ai": {"mode": "local", "allow_cloud_providers": False, "computer_control": True,
                           "allow_phone_companion": False},
                    "browser": {"homepage": "https://intranet.example.test", "block_other_extensions": True},
                    "apt": {"allowed_origins": ["Ubuntu"]},
                    "windows_apps": {"enabled": True, "allow_wine": True, "allow_vm": False,
                                     "allow_own_installers": False, "allowed_apps": ["7zip"],
                                     "blocked_apps": ["legacy-tool"]},
                },
            })
        if cmd == "obuntu-directory users --json":
            return 0, json.dumps([
                {"name": "robin", "display": "Robin Example", "mail": "robin@corp.example",
                 "enabled": True, "locked": False, "groups": ["Obuntu Users"]},
                {"name": "sam", "display": "Sam Example", "mail": "",
                 "enabled": False, "locked": False, "groups": []},
                {"name": "casey", "display": "Casey Example", "mail": "",
                 "enabled": True, "locked": True, "groups": ["Obuntu Helpdesk"]},
            ])
        if cmd == "obuntu-directory groups --json":
            return 0, json.dumps([{"name": "Obuntu Users", "members": ["robin", "casey"]}])
        if cmd == "obuntu-directory computers --json":
            return 0, json.dumps([{"name": "PC-001", "dns": "pc-001.corp.example", "os": "Obuntu 26.04",
                                   "enabled": True, "created": "2026-12-01T09:00:00Z"}])
        if cmd.startswith("obuntu-security backports"):
            return 0, json.dumps({"backports_suite_enabled": True, "index": "ok", "notices": []})
        if cmd == "obuntu-vpn status --json":
            return 0, json.dumps({"active": ["Office"], "all": [{"name": "Office", "type": "wireguard", "active": True}]})
        if cmd == "obuntu-remote status --json":
            return 0, json.dumps({"active": False})
        if cmd == "obuntu-phone status --json":
            return 0, json.dumps({"enabled": False, "devices": []})
        if cmd == "obuntu-winapp list --json":
            return 0, json.dumps([{"id": "7zip", "name": "7-Zip", "backend": "wine", "runs_with": "wine", "allowed": True}])
        if cmd == "obuntu-winapp doctor --json":
            return 0, json.dumps([
                {"id": "wine", "status": "ok", "message": "Wine is installed (wine-9.0)"},
                {"id": "vm", "status": "info", "message": "The Windows VM is not set up"},
            ])
        if cmd.startswith("lpstat"):
            return 0, "printer Reception is idle. enabled\nsystem default destination: Reception\n"
        if cmd.startswith("systemctl is-active ssh"):
            return 0, "inactive\n"
        if cmd.startswith("lsblk"):
            return 0, "disk\ncrypt\n"
        if cmd.startswith("uname"):
            return 0, "6.14.0-generic\n"
        return 127, ""

    home = root / "home/alex"
    home.mkdir(parents=True, exist_ok=True)
    ctx = center.Ctx(run=run, which=which, root=str(root), home=str(home), env={"USER": "alex"}, admin=admin)
    return ctx, calls


class SectionBuilderTests(unittest.TestCase):
    def setUp(self):
        self._td = tempfile.TemporaryDirectory()
        self.root = pathlib.Path(self._td.name)

    def tearDown(self):
        self._td.cleanup()

    def test_all_sections_build_in_standard_and_admin_views(self):
        for admin in (False, True):
            ctx, _ = make_ctx(root=self.root, admin=admin)
            idx = center.index(ctx)
            self.assertEqual([s["id"] for s in idx["sections"]], [s[0] for s in center.SECTIONS])
            self.assertTrue(idx["is_admin"])
            for sid, title in center.SECTIONS:
                with self.subTest(section=sid, admin=admin):
                    doc = center.build(sid, ctx)
                    self.assertEqual(doc["id"], sid)
                    self.assertEqual(doc["title"], title)
                    self.assertTrue(doc["groups"], f"{sid} produced no groups")
                    for g in doc["groups"]:
                        self.assertTrue(g["rows"], f"{sid}/{g['title']} produced no rows")
                        if not admin:
                            self.assertFalse(g["admin"], f"admin group {g['title']} leaked into standard view")

    def test_unknown_section_raises_key_error_and_broken_builder_is_isolated(self):
        ctx, _ = make_ctx(root=self.root)
        with self.assertRaises(KeyError):
            center.build("nonexistent", ctx)

        def boom(_ctx):
            raise RuntimeError("synthetic failure")

        orig = center.BUILDERS["overview"]
        center.BUILDERS["overview"] = boom
        try:
            doc = center.build("overview", ctx)
            self.assertEqual(doc["state"], "bad")
            self.assertIn("synthetic failure", doc["summary"])
        finally:
            center.BUILDERS["overview"] = orig

    def test_standard_vs_admin_view_filtering_and_hidden_counts(self):
        std_ctx, _ = make_ctx(root=self.root, admin=False)
        adm_ctx, _ = make_ctx(root=self.root, admin=True)

        pol_std = center.build("policy", std_ctx)
        pol_adm = center.build("policy", adm_ctx)
        std_titles = [g["title"] for g in pol_std["groups"]]
        adm_titles = [g["title"] for g in pol_adm["groups"]]
        self.assertIn("Your permissions", std_titles)
        self.assertIn("Allowed", std_titles)
        self.assertIn("Blocked", std_titles)
        self.assertNotIn("Admin", std_titles)
        self.assertNotIn("Role groups", std_titles)
        self.assertGreaterEqual(pol_std["hidden_admin"], 2)
        self.assertIn("Admin", adm_titles)
        self.assertIn("Role groups", adm_titles)
        self.assertEqual(pol_adm["hidden_admin"], 0)

        join_std = center.build("join", std_ctx)
        join_adm = center.build("join", adm_ctx)
        self.assertEqual(join_std["actions"], [])
        self.assertEqual(join_std["hidden_admin"], 2)
        self.assertEqual([a["id"] for a in join_adm["actions"]], ["sync", "leave"])

        net_std = center.build("network", std_ctx)
        net_adm = center.build("network", adm_ctx)
        self.assertNotIn("Admin", [g["title"] for g in net_std["groups"]])
        self.assertIn("Admin", [g["title"] for g in net_adm["groups"]])

    def test_permissions_cli_integration_and_permissions_only_policy(self):
        ctx, _ = make_ctx(
            root=self.root, admin=True,
            overrides={"obuntu-policy status --json": {"enrolled": False, "managed": False, "org": ""},
                       "obuntu-policy show --json": {}},
        )
        doc = center.build("policy", ctx)
        self.assertEqual(doc["summary"], "Managed by Example Ltd")
        by_title = {g["title"]: g["rows"] for g in doc["groups"]}
        self.assertIn("Your permissions", by_title)
        self.assertEqual(by_title["Your permissions"][0]["value"], "Helpdesk")
        self.assertIn("Approved actions only", by_title["Your permissions"][1]["value"])
        self.assertIn("Allowed", by_title)
        self.assertIn("Blocked", by_title)
        self.assertEqual(by_title["Role groups"][0]["value"], "Obuntu Admins (+ pat)")

        admin_acts = {a["id"]: a for r in by_title["Admin"] for a in r["actions"]}
        self.assertEqual(admin_acts["perm-plan"]["argv"], ["obuntu-enterprise", "permissions", "plan"])
        self.assertEqual(admin_acts["perm-plan"]["confirm"], "")

        users_doc = center.build("users", ctx)
        acct_rows = {r["label"]: r for r in users_doc["groups"][0]["rows"]}
        self.assertEqual(acct_rows["Organisation role"]["value"], "Helpdesk")

    def test_confirm_and_approval_command_formatting(self):
        ctx, _ = make_ctx(root=self.root, admin=True)
        pol = center.build("policy", ctx)
        pol_acts = {a["id"]: a for g in pol["groups"] for r in g["rows"] for a in r["actions"]}

        # Read-only plans/checks: no confirmation, no pkexec
        for aid, argv in (
            ("plan", ["obuntu-policy", "apply", "--dry-run"]),
            ("perm-plan", ["obuntu-enterprise", "permissions", "plan"]),
            ("drift", ["obuntu-policy", "verify"]),
        ):
            self.assertEqual(pol_acts[aid]["argv"], argv)
            self.assertEqual(pol_acts[aid]["confirm"], "")
            self.assertFalse(pol_acts[aid]["admin"])

        # Root-changing policy actions: pkexec + admin + explicit confirm text
        self.assertEqual(pol_acts["apply"]["argv"], ["pkexec", "obuntu-policy", "sync"])
        self.assertTrue(pol_acts["apply"]["admin"])
        self.assertIn("backed up", pol_acts["apply"]["confirm"])
        self.assertEqual(pol_acts["rollback"]["argv"], ["pkexec", "obuntu-policy", "rollback", "last"])
        self.assertEqual(pol_acts["rollback"]["kind"], "danger")
        self.assertTrue(pol_acts["rollback"]["confirm"])

        # Directory user actions: never carry passwords on argv; newuser asks only for the user name
        users = center.build("users", ctx)
        top_acts = {a["id"]: a for a in users["actions"]}
        self.assertEqual(top_acts["newuser"]["argv"], ["obuntu-directory", "user", "add"])
        self.assertEqual(top_acts["newuser"]["ask"], "New user name")
        self.assertTrue(top_acts["newuser"]["admin"])
        self.assertTrue(top_acts["newuser"]["confirm"])

        urows = {r["label"]: r for g in users["groups"] if g["title"] == "Directory users" for r in g["rows"]}
        self.assertEqual(urows["robin"]["value"], "Enabled")
        self.assertEqual(urows["sam"]["value"], "Disabled")
        self.assertEqual(urows["casey"]["value"], "Locked")
        robin_acts = {a["id"]: a for a in urows["robin"]["actions"]}
        self.assertEqual(robin_acts["pw-robin"]["argv"], ["obuntu-directory", "user", "passwd", "robin"])
        self.assertEqual(robin_acts["pw-robin"]["ask"], "")
        self.assertEqual(robin_acts["tog-robin"]["argv"], ["obuntu-directory", "user", "disable", "robin"])
        sam_acts = {a["id"]: a for a in urows["sam"]["actions"]}
        self.assertEqual(sam_acts["tog-sam"]["argv"], ["obuntu-directory", "user", "enable", "sam"])

        # CA install helper uses pkexec + ask for file path + confirm
        net = center.build("network", ctx)
        net_acts = {a["id"]: a for g in net["groups"] for r in g["rows"] for a in r["actions"]}
        self.assertEqual(net_acts["installca"]["argv"], ["pkexec", center.CA_HELPER, "install-ca"])
        self.assertIn(".crt", net_acts["installca"]["ask"])
        self.assertTrue(net_acts["installca"]["confirm"])

    def test_missing_backends_and_non_server_client_handling(self):
        # 1. Missing obuntu-directory and obuntu-winapp binaries
        ctx_missing, calls_missing = make_ctx(
            root=self.root, admin=True, missing={"obuntu-directory", "obuntu-winapp"}, dir_server=False
        )
        users_doc = center.build("users", ctx_missing)
        dir_grp = next(g for g in users_doc["groups"] if g["title"] == "Directory users and groups")
        self.assertEqual(dir_grp["rows"][0]["label"], "Needs the Obuntu Directory update")
        self.assertEqual(dir_grp["rows"][0]["state"], "warn")

        dev_doc = center.build("devices", ctx_missing)
        org_dev = next(g for g in dev_doc["groups"] if g["title"] == "Organisation devices")
        self.assertTrue(any(r["value"] == "Needs the Obuntu Directory update" for r in org_dev["rows"]))

        apps_doc = center.build("apps", ctx_missing)
        win_grp = next(g for g in apps_doc["groups"] if g["title"] == "Windows apps")
        self.assertEqual(win_grp["rows"][0]["label"], "Needs the Windows apps update")
        self.assertEqual(apps_doc["actions"], [])
        self.assertFalse(any(argv[0] in ("obuntu-directory", "obuntu-winapp") for argv in calls_missing))

        # 2. Client PC where obuntu-directory is installed for `join`, without server.json: must not invoke admin listing
        sub_root = self.root / "client"
        ctx_client, calls_client = make_ctx(root=sub_root, admin=True, dir_server=False)
        users_client = center.build("users", ctx_client)
        dir_client = next(g for g in users_client["groups"] if g["title"] == "Directory users and groups")
        self.assertIn("not an Obuntu Directory server", dir_client["rows"][0]["label"])
        self.assertFalse(any(argv[:1] == ["obuntu-directory"] for argv in calls_client))

    def test_windows_apps_policy_and_corrupt_file_fail_closed(self):
        ctx, _ = make_ctx(root=self.root)
        apps_doc = center.build("apps", ctx)
        win_rows = {r["label"]: r for g in apps_doc["groups"] if g["title"] == "Windows apps" for r in g["rows"]}
        self.assertEqual(win_rows["Windows apps"]["value"], "Allowed")
        self.assertEqual(win_rows["Windows VM backend"]["value"], "Blocked")
        self.assertEqual(win_rows["Own .exe / .msi installers"]["value"], "Blocked")
        self.assertEqual(win_rows["Approved Windows apps"]["value"], "7zip")
        self.assertEqual(win_rows["Blocked Windows apps"]["value"], "legacy-tool")
        self.assertEqual(win_rows["Installed Windows apps"]["detail"], "7-Zip")
        self.assertIn("wine-9.0", win_rows["Wine"]["value"])
        self.assertEqual([a["id"] for a in apps_doc["actions"]], ["winapp"])

        # Corrupt /etc/obuntu/managed/windows-apps.json fails closed
        bad_root = self.root / "badwa"
        ctx_bad, _ = make_ctx(root=bad_root, extra_files={"/etc/obuntu/managed/windows-apps.json": "{not-json"})
        bad_doc = center.build("apps", ctx_bad)
        bad_win = next(g for g in bad_doc["groups"] if g["title"] == "Windows apps")["rows"]
        self.assertEqual(bad_win[0]["value"], "Blocked")
        self.assertEqual(bad_win[0]["state"], "bad")

    def test_unmanaged_state_and_compliance_themes(self):
        ctx, _ = make_ctx(root=self.root, managed=False, perms_managed=False)
        self.assertTrue(center.build("overview", ctx)["summary"].startswith("Not managed"))
        join_doc = center.build("join", ctx)
        self.assertEqual([a["id"] for a in join_doc["actions"]], ["join"])
        pol_doc = center.build("policy", ctx)
        self.assertEqual(pol_doc["groups"][0]["rows"][0]["label"], "Nothing is locked")

        comp = center.build("compliance", ctx)
        theme_rows = comp["groups"][0]["rows"]
        self.assertEqual([r["label"] for r in theme_rows], [t[1] for t in center.CE_THEMES])
        self.assertEqual(center.ago("2026-12-16T11:30:00Z", now=NOW), "30 minutes ago")


class RedactExportAndHelperTests(unittest.TestCase):
    def setUp(self):
        self._td = tempfile.TemporaryDirectory()
        self.root = pathlib.Path(self._td.name)

    def tearDown(self):
        self._td.cleanup()

    def test_redaction_and_exports(self):
        sample = (
            "host=test-box user=alex mail=person@example.org ip=192.168.1.42 mac=aa:bb:cc:dd:ee:ff "
            "ip6=2001:db8::1 token=supersecretvalue "
            "key=ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789abcdefgh "
            "-----BEGIN PRIVATE KEY-----\nabc\n-----END PRIVATE KEY-----"
        )
        cleaned = center.redact(sample, ["test-box", "alex"])
        for secret in ("test-box", "alex", "person@example.org", "192.168.1.42", "aa:bb:cc:dd:ee:ff",
                       "supersecretvalue", "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789abcdefgh", "BEGIN PRIVATE KEY"):
            self.assertNotIn(secret, cleaned)

        ctx, _ = make_ctx(root=self.root)
        ev_dir = center.export_evidence(ctx, self.root / "evidence")
        self.assertIn("Firewalls", (ev_dir / "CE-THEMES.md").read_text())
        self.assertIn("Example Ltd", (ev_dir / "organisation-policy.json").read_text())

        bundle = center.export_bundle(ctx, self.root / "bundle.tar.gz")
        with tarfile.open(bundle, "r:gz") as tf:
            names = tf.getnames()
            self.assertIn("obuntu-support-bundle/README.txt", names)
            self.assertIn("obuntu-support-bundle/diagnostics.json", names)

    def test_center_apply_validates_ca_certificates(self):
        apply_mod = load_script(HERE / "center-apply", "center_apply_test")
        ca_dir = self.root / "ca"
        old_dir, old_upd, old_env = apply_mod.DIR, apply_mod.UPDATE, os.environ.get("OBUNTU_CA_DIR")
        apply_mod.DIR = ca_dir
        apply_mod.UPDATE = "true"
        os.environ["OBUNTU_CA_DIR"] = str(ca_dir)
        buf = io.StringIO()
        try:
            with contextlib.redirect_stdout(buf), contextlib.redirect_stderr(buf):
                bad = self.root / "bad.pem"
                bad.write_text("not a certificate\n")
                with self.assertRaises(SystemExit):
                    apply_mod.main(["install-ca", str(bad)])
                with self.assertRaises(SystemExit):
                    apply_mod.main(["remove-ca", "../evil.crt"])

                if shutil.which("openssl"):
                    ca_pem = self.root / "ca.pem"
                    key_pem = self.root / "ca.key"
                    subprocess.run(
                        ["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes",
                         "-keyout", str(key_pem), "-out", str(ca_pem), "-days", "1",
                         "-subj", "/CN=Example Test Root CA", "-addext", "basicConstraints=critical,CA:TRUE"],
                        check=True, capture_output=True,
                    )
                    self.assertEqual(apply_mod.main(["install-ca", str(ca_pem)]), 0)
                    installed = list(ca_dir.glob("obuntu-org-*.crt"))
                    self.assertEqual(len(installed), 1)
                    self.assertEqual(apply_mod.main(["remove-ca", installed[0].name]), 0)
                    self.assertFalse(installed[0].exists())
        finally:
            apply_mod.DIR, apply_mod.UPDATE = old_dir, old_upd
            if old_env is None:
                os.environ.pop("OBUNTU_CA_DIR", None)
            else:
                os.environ["OBUNTU_CA_DIR"] = old_env

    def test_launcher_cli_points_to_center_qml(self):
        cli_path = HERE.parents[2] / "bin/obuntu-enterprise-center"
        cli_mod = load_script(cli_path, "obuntu_enterprise_center_test")
        self.assertTrue(cli_mod.QML.endswith("/quickshell/center.qml"), cli_mod.QML)
        with contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(cli_mod.open_window("not-a-section"), 2)


if __name__ == "__main__":
    unittest.main()
