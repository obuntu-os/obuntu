#!/usr/bin/env python3
"""Private passwords for AI agents (computer/secret_vault.py, bin/obuntu-secret, obuntu-mcp tools).

No display, no desktop: the private card is a fake person who hands the value to the real broker the way the
card does; wtype, sudo and docker are stand-ins that record only a hash of what they were fed.

    cd overlay/usr/local/lib/obuntu && python3 -m unittest -q computer.secret_vault_tests
"""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import hashlib
import importlib.machinery
import json
import os
import pathlib
import stat
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from unittest import mock

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))  # .../lib/obuntu

from computer import grants, secret_vault as sv  # noqa: E402
from ai import providers as _ap_repo  # noqa: E402,F401

MCP = pathlib.Path(__file__).resolve().parents[3] / "bin" / "obuntu-mcp"
CLI = pathlib.Path(__file__).resolve().parents[3] / "bin" / "obuntu-secret"
mcp = importlib.machinery.SourceFileLoader("obuntu_mcp_under_test", str(MCP)).load_module()

SECRET = "Zq!7-hunter2-correct horse"
SHA = hashlib.sha256(SECRET.encode()).hexdigest()
APP = {"name": "Claude Code", "client": "claude-code", "version": "1", "exe": "/usr/bin/node", "script": "/opt/cc/cli.js", "key": "a" * 20}
OTHER = "b" * 20


class Clock:
    def __init__(self) -> None:
        self.t = 1000.0

    def __call__(self) -> float:
        return self.t


class VaultTests(unittest.TestCase):
    def setUp(self):
        self.clock = Clock()
        self.v = sv.Vault(self.clock)

    def given(self, owner="o", value=SECRET):
        n = self.v.request(owner, "Wi-Fi", "password")
        self.assertTrue(self.v.submit(n, value.encode()))
        return self.v.claim(n, owner)

    def test_a_reference_works_once(self):
        got = self.given()
        self.assertRegex(got["ref"], r"^secret-ref-[0-9a-f]{32}$")
        self.assertEqual(bytes(self.v.take(got["ref"], "o")), SECRET.encode())
        self.assertIsNone(self.v.take(got["ref"], "o"))                  # cannot be reused
        self.assertIsNone(self.v.peek(got["ref"], "o"))

    def test_the_reference_describes_itself_without_the_value(self):
        got = self.given()
        self.assertNotIn(SECRET, json.dumps(got))
        info = self.v.peek(got["ref"], "o")
        self.assertEqual(set(info), {"label", "kind", "expires_in"})
        self.assertNotIn(SECRET, repr(info) + repr(self.v._refs.keys()))

    def test_expires_after_two_minutes_and_is_zeroed(self):
        got = self.given()
        stored = self.v._refs[got["ref"]]["value"]
        self.clock.t += sv.TTL_S - 1
        self.assertIsNotNone(self.v.peek(got["ref"], "o"))
        self.clock.t += 2
        self.assertIsNone(self.v.take(got["ref"], "o"))
        self.assertEqual(bytes(stored), b"\0" * len(SECRET))             # wiped, not just forgotten

    def test_a_used_value_is_zeroed_by_the_caller(self):
        got = self.given()
        val = self.v.take(got["ref"], "o")
        sv.zero(val)
        self.assertEqual(bytes(val), b"\0" * len(SECRET))

    def test_another_app_cannot_use_or_burn_it(self):
        got = self.given("o")
        self.assertIsNone(self.v.take(got["ref"], OTHER))
        self.assertIsNone(self.v.peek(got["ref"], OTHER))
        self.assertIsNotNone(self.v.take(got["ref"], "o"))                # still the owner's

    def test_a_card_answers_once_and_only_for_its_asker(self):
        n = self.v.request("o", "x", "password")
        self.assertIsNone(self.v.claim(n, "o"))                           # nothing typed yet
        self.assertTrue(self.v.submit(n, b"first"))
        self.assertFalse(self.v.submit(n, b"second"))                     # cannot be overwritten
        self.assertIsNone(self.v.claim(n, OTHER))
        self.assertIsNotNone(self.v.claim(n, "o"))
        self.assertIsNone(self.v.claim(n, "o"))

    def test_an_unanswered_card_times_out_and_a_cancelled_one_is_gone(self):
        n = self.v.request("o", "x", "password", wait_s=10)
        self.clock.t += 11
        self.assertFalse(self.v.submit(n, b"late"))
        n2 = self.v.request("o", "x", "code")
        self.v.cancel(n2)
        self.assertFalse(self.v.submit(n2, b"too late"))
        self.assertFalse(self.v.busy())

    def test_empty_and_unknown_are_refused(self):
        n = self.v.request("o", "x", "password")
        self.assertFalse(self.v.submit(n, b""))
        self.assertFalse(self.v.submit("nope", b"x"))
        self.assertIsNone(self.v.take("secret-ref-" + "0" * 32, "o"))


class CommandShapeTests(unittest.TestCase):
    def ok(self, line: str) -> bool:
        return sv.check_command(sv.parse_command(line))[0]

    def test_allowed_shapes(self):
        for line in ("sudo -S -p '' apt-get update", "sudo -k -S -p '' -u root id", "sudo -S -p '' -v",
                     "nmcli --ask connection up Home", "nmcli -a device wifi connect Home",
                     "obuntu-network wifi-connect Home", "docker login --username me --password-stdin",
                     "gpg --batch --passphrase-fd 0 -d f.gpg", "openssl enc -d -in f -passin stdin",
                     "cryptsetup open --key-file - /dev/x y"):
            self.assertTrue(self.ok(line), line)

    def test_refused_shapes(self):
        for line in ("sudo apt-get update", "sudo -S apt-get update", "sudo -S -p x id", "sudo -S -p '' ",
                     "sudo -A -S -p '' id", "nmcli connection up Home", "obuntu-network forget X",
                     "docker login --password hunter2", "bash -c 'cat'", "cat", "curl http://x", "ssh host",
                     "python3 -c 'import sys'", ""):
            self.assertFalse(self.ok(line), line)

    def test_a_shell_never_sees_the_line(self):
        self.assertEqual(sv.parse_command("sudo -S -p '' sh -c 'id; id'"), ["sudo", "-S", "-p", "", "sh", "-c", "id; id"])
        self.assertEqual(sv.parse_command("unterminated 'quote"), [])

    def test_output_is_scrubbed(self):
        self.assertEqual(sv.redact(f"hello {SECRET} bye", SECRET.encode()), "hello [secret] bye")


class FocusTests(unittest.TestCase):
    WIN = {"address": "0x1", "class": "app", "pid": 50}

    def refuse(self, target, focus, atspi=None):
        return sv.secret_focus_refusal(target, focus, self.WIN, atspi_focus=atspi)

    def test_window_needs_a_password_field_of_the_same_app(self):
        t = {"kind": "window", "address": "0x1", "class": "app"}
        f = {"kind": "window", "address": "0x1", "class": "app"}
        self.assertEqual(self.refuse(t, f, {"role": "password text", "pid": 50, "secret": True}), "")
        self.assertIn("password field", self.refuse(t, f, {"role": "text", "pid": 50, "secret": False}))
        self.assertIn("different app", self.refuse(t, f, {"role": "password text", "pid": 51, "secret": True}))
        self.assertIn("cannot confirm", self.refuse(t, f, None))
        self.assertIn("not on the app", self.refuse(t, {"kind": "window", "address": "0x2", "class": "x"}, {"secret": True, "pid": 50}))
        self.assertIn("not on the app", self.refuse(t, {"kind": "obuntu-ui", "name": "x", "role": "entry", "secret": True}, {"secret": True, "pid": 50}))

    def test_obuntu_panel_needs_a_control_marked_secret(self):
        t = {"kind": "obuntu-ui", "name": "Password", "role": "entry"}
        self.assertEqual(self.refuse(t, {"kind": "obuntu-ui", "name": "Password", "role": "entry", "secret": True}), "")
        self.assertIn("password field", self.refuse(t, {"kind": "obuntu-ui", "name": "Search", "role": "entry", "secret": False}))
        self.assertIn("password field", self.refuse(t, {"kind": "window", "address": "0x1"}))

    def test_nothing_aimed_at_is_refused(self):
        self.assertIn("Refused", self.refuse(None, {"kind": "window", "address": "0x1"}, {"secret": True, "pid": 50}))


class Fixture(unittest.TestCase):
    """A real broker on a temp socket, stand-in wtype/sudo/docker first on PATH."""

    @classmethod
    def setUpClass(cls):
        cls.tmp = pathlib.Path(tempfile.mkdtemp(prefix="sv"))
        cls.bin = cls.tmp / "bin"
        cls.bin.mkdir()
        cls.out = pathlib.Path(os.environ["XDG_RUNTIME_DIR"]) / "typed"
        def script(name, body):
            (cls.bin / name).write_text("#!/bin/bash\n" + body)
            (cls.bin / name).chmod(0o755)
        script("wtype", f'echo "$@" > "{cls.out}.argv"; sha256sum | cut -d" " -f1 > "{cls.out}.sha"\n')
        script("sudo", 'IFS= read -r pw; echo "sha=$(printf %s "$pw" | sha256sum | cut -d" " -f1) echoed=$pw"\n')
        script("docker", 'IFS= read -r pw; echo "sha=$(printf %s "$pw" | sha256sum | cut -d" " -f1)"; echo "login with $pw" >&2; exit 0\n')
        cls.old_path = os.environ["PATH"]
        os.environ["PATH"] = f"{cls.bin}:{cls.old_path}"
        cls.sock = pathlib.Path(os.environ["XDG_RUNTIME_DIR"]) / "obuntu" / "secret" / "broker.sock"
        os.environ["OBUNTU_SECRET_SOCK"] = str(cls.sock)
        cls.server = sv.Broker(cls.sock)
        threading.Thread(target=cls.server.serve_forever, daemon=True).start()

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()
        cls.server.server_close()
        os.environ["PATH"] = cls.old_path
        os.environ.pop("OBUNTU_SECRET_SOCK", None)

    def setUp(self):
        self.server.vault.clear()
        for suf in (".argv", ".sha"):
            pathlib.Path(str(self.out) + suf).unlink(missing_ok=True)

    def give(self, owner="a" * 20, value=SECRET):
        """What the private card does: the broker gets the value from the person, the asker gets a reference."""
        n = sv.begin(owner, "sudo password", "password")
        self.assertTrue(sv.submit(n, value))
        return sv.claim(n, owner)["ref"]


class BrokerTests(Fixture):
    def test_socket_and_dir_are_private(self):
        self.assertEqual(stat.S_IMODE(self.sock.stat().st_mode), 0o600)
        self.assertEqual(stat.S_IMODE(self.sock.parent.stat().st_mode), 0o700)

    def test_type_feeds_stdin_once_never_argv(self):
        ref = self.give()
        self.assertEqual(sv.type_ref(ref, "a" * 20), (True, ""))
        self.assertEqual(pathlib.Path(str(self.out) + ".sha").read_text().strip(), SHA)
        self.assertEqual(pathlib.Path(str(self.out) + ".argv").read_text().strip(), "-")     # `wtype -`: the text is not an argument
        ok, why = sv.type_ref(ref, "a" * 20)
        self.assertFalse(ok)
        self.assertIn("already used", why)

    def test_the_command_line_cannot_type_and_other_apps_cannot_use_a_reference(self):
        ref = self.give()
        self.assertFalse(sv.type_ref(ref, sv.ANY)[0])
        self.assertFalse(sv.type_ref(ref, "c" * 20)[0])
        self.assertTrue(sv.status(ref, "a" * 20))                  # neither burned it

    def test_run_gets_the_value_on_stdin_and_output_is_scrubbed(self):
        ref = self.give()
        r = sv.run_ref(ref, "a" * 20, ["sudo", "-S", "-p", "", "id"])
        self.assertTrue(r["ok"])
        self.assertIn(f"sha={SHA}", r["stdout"])
        self.assertNotIn(SECRET, json.dumps(r))
        self.assertIn("[secret]", r["stdout"])
        self.assertFalse(sv.run_ref(ref, "a" * 20, ["sudo", "-S", "-p", "", "id"])["ok"])     # used up

    def test_a_refused_command_does_not_use_the_reference_up(self):
        ref = self.give()
        r = sv.run_ref(ref, "a" * 20, ["bash", "-c", "cat"])
        self.assertFalse(r["ok"])
        self.assertTrue(sv.status(ref, "a" * 20))
        self.assertTrue(sv.run_ref(ref, sv.ANY, ["docker", "login", "--password-stdin"])["ok"])   # the CLI path, any owner

    def test_docker_stderr_is_scrubbed_too(self):
        ref = self.give()
        r = sv.run_ref(ref, "a" * 20, ["docker", "login", "--password-stdin"])
        self.assertNotIn(SECRET, r["stderr"])

    def test_cli_submit_reads_one_line_of_stdin(self):
        n = sv.begin("a" * 20, "x", "password")
        env = dict(os.environ, OBUNTU_LIB=str(pathlib.Path(sv.__file__).resolve().parents[1]))
        r = subprocess.run([sys.executable, str(CLI), "submit", n], input=SECRET + "\n", text=True, env=env, capture_output=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertTrue(sv.claim(n, "a" * 20)["ref"].startswith("secret-ref-"))
        r = subprocess.run([sys.executable, str(CLI), "submit", "nope"], input="x\n", text=True, env=env, capture_output=True)
        self.assertEqual(r.returncode, 1)

    def test_a_standalone_broker_cannot_be_read_by_its_own_user(self):
        env = dict(os.environ, OBUNTU_SECRET_SOCK=str(self.tmp / "own.sock"))
        p = subprocess.Popen([sys.executable, "-I", str(pathlib.Path(sv.__file__)), "serve"], env=env)
        try:
            for _ in range(50):
                if (self.tmp / "own.sock").exists():
                    break
                import time
                time.sleep(0.1)
            self.assertTrue((self.tmp / "own.sock").exists())
            import time
            time.sleep(0.2)
            self.assertEqual(os.stat(f"/proc/{p.pid}/mem").st_uid, 0)    # not dumpable: /proc/PID/mem is root's, no ptrace for the same user
        finally:
            p.terminate()
            p.wait(5)


class FakeHud:
    def __init__(self): self.log = []
    def update(self, **kw): self.log.append(kw)


class FakeAct:
    def __init__(self): self.keys = []
    def click(self, x, y): return True, "ok"
    def window_changed(self, addr): return False
    def press_key(self, k): self.keys.append(k); return True, ""


class Person:
    """The private card: answers like a person who types SECRET (or cancels)."""

    def __init__(self, answers):
        self.answers, self.cards = list(answers), []

    def __call__(self, summary, reason, target_rect=None, extra=None, detail_out=None, **kw):
        self.cards.append({"summary": summary, "reason": reason, "extra": extra})
        a = self.answers.pop(0) if self.answers else "deny"
        if (extra or {}).get("kind") == "secret":
            if a == "type":
                sv.submit(extra["secret_nonce"], SECRET)
                return "approve"
            return "deny"
        return a


CPOL = {"require_confirmation": True, "enabled": True, "allow_mcp_control": True, "allow_secret_requests": True}
WIN = {"address": "0x1", "class": "testapp", "pid": 50, "title": "Sign in"}
FIELD = {"kind": "window", "address": "0x1", "class": "testapp"}


class ToolTests(Fixture):
    def session(self, answers):
        person = Person(answers)
        s = mcp.ComputerSession()
        s._client_cache = dict(APP)
        s._confirm = person
        s._hud, s._act = FakeHud(), FakeAct()
        s._kb_target = dict(FIELD)
        self.person = person
        return s

    def req(self, s, **kw):
        return json.loads(s._secret_tool("computer_request_secret", {"label": "sudo password", "reason": "Install a package", **kw}, CPOL))

    def patched(self, atspi, focus=FIELD):
        return mock.patch.multiple("computer.control", acquire=mock.DEFAULT, read=mock.DEFAULT), \
            mock.patch("computer.hypr_ipc.hypr_request", return_value=dict(WIN)), \
            mock.patch("computer.perception.keyboard_focus", return_value=dict(focus)), \
            mock.patch("computer.secret_vault.atspi_focused", return_value=atspi)

    def type_it(self, s, ref, atspi, focus=FIELD):
        ps = self.patched(atspi, focus)
        with ps[0] as m, ps[1], ps[2], ps[3]:
            m["acquire"].return_value = True
            return json.loads(s._secret_tool("computer_type_secret", {"ref": ref}, CPOL))

    def test_ask_shows_a_card_and_returns_only_a_reference(self):
        s = self.session(["type"])
        r = self.req(s)
        self.assertTrue(r["ok"])
        self.assertRegex(r["ref"], r"^secret-ref-[0-9a-f]{32}$")
        self.assertNotIn(SECRET, json.dumps(r))
        card = self.person.cards[0]["extra"]
        self.assertEqual((card["kind"], card["client"], card["secret_kind"]), ("secret", "Claude Code", "password"))
        self.assertNotIn(SECRET, json.dumps(self.person.cards))

    def test_cancel_is_a_plain_no_and_every_request_shows_a_card(self):
        s = self.session(["deny", "type", "type"])
        self.assertFalse(self.req(s)["ok"])
        self.assertTrue(self.req(s)["ok"])
        self.assertTrue(self.req(s)["ok"])
        self.assertEqual(len(self.person.cards), 3)                      # never remembered
        self.assertIn("secrets", grants.PER_REQUEST)
        grants.remember(APP, ["read_screen", "secrets"])
        self.assertNotIn("secrets", grants.granted_scopes(APP["key"]))

    def test_types_only_into_a_password_field(self):
        s = self.session(["type"])
        ref = self.req(s)["ref"]
        r = self.type_it(s, ref, {"role": "text", "pid": 50, "secret": False})
        self.assertFalse(r["ok"])
        self.assertIn("password field", r["error"])
        self.assertTrue(r["ref_still_valid"])
        self.assertFalse(pathlib.Path(str(self.out) + ".sha").exists())              # nothing typed
        r = self.type_it(s, ref, None)
        self.assertIn("cannot confirm", r["error"])
        r = self.type_it(s, ref, {"role": "password text", "pid": 50, "secret": True})
        self.assertTrue(r["ok"], r)
        self.assertEqual(pathlib.Path(str(self.out) + ".sha").read_text().strip(), SHA)
        self.assertFalse(self.type_it(s, ref, {"role": "password text", "pid": 50, "secret": True})["ok"])   # once only

    def test_run_asks_to_confirm_the_command_and_refuses_other_shapes(self):
        s = self.session(["type", "deny", "approve"])
        ref = self.req(s)["ref"]
        run = lambda c: json.loads(s._secret_tool("computer_run_with_secret", {"ref": ref, "command": c}, CPOL))
        self.assertIn("not a command", run("curl http://x")["error"])
        self.assertEqual(len(self.person.cards), 1)                          # refused before any card
        self.assertIn("deny", run("sudo -S -p '' id")["error"])            # the person said no: still valid
        r = run("sudo -S -p '' id")
        self.assertTrue(r["ok"])
        self.assertIn(f"sha={SHA}", r["stdout"])
        self.assertEqual(self.person.cards[1]["summary"], "Run with your private password: sudo -S -p  id")

    def test_policy_can_turn_it_off(self):
        with mock.patch.object(mcp.ap, "load_full_policy", return_value={"ai": {}, "computer": dict(CPOL, allow_secret_requests=False), "managed": {}}):
            s = self.session([])
            s._init = lambda **k: None
            out = s.call("computer_request_secret", {"label": "x", "reason": "y"})
        self.assertIn("BLOCKED", out)
        self.assertEqual(self.person.cards, [])

    def test_the_secret_is_in_no_file_log_or_state(self):
        s = self.session(["type", "type"])
        ref = self.req(s)["ref"]
        self.type_it(s, ref, {"role": "password text", "pid": 50, "secret": True})
        ref2 = self.req(s)["ref"]
        s._secret_tool("computer_run_with_secret", {"ref": ref2, "command": "sudo -S -p '' id"}, CPOL)
        sv.run_ref(self.give(), "a" * 20, ["docker", "login", "--password-stdin"])
        needle = SECRET.encode()
        hits = []
        for root in {os.environ["HOME"], os.environ["XDG_RUNTIME_DIR"], str(self.tmp)}:
            for dp, _dn, fns in os.walk(root, followlinks=False):
                for fn in fns:
                    p = os.path.join(dp, fn)
                    try:
                        with open(p, "rb") as fh:
                            if needle in fh.read():
                                hits.append(p)
                    except OSError:
                        pass
        self.assertEqual(hits, [])
        self.assertNotIn(SECRET, json.dumps(s._hud.log))


class PilotTests(Fixture):
    """Pilot: "Type your password privately" on the Something-needs-you card."""

    def setUp(self):
        super().setUp()
        from computer import control, pilot_loop as PL
        from computer.safety import HumanOverrideMonitor
        self.PL, self.control = PL, control
        control.acquire("pilot", "test", wait=False)
        self.mon = HumanOverrideMonitor(enable_mouse_takeover=False, pause_on_takeover=True)
        self.hud = _PilotHud()

    def tearDown(self):
        self.PL.PAUSE_FLAG_PATH.unlink(missing_ok=True)
        self.control.release("pilot")

    def pause(self, offer=True):
        self.mon.request_pause("handoff", "Mail wants you to sign in.", kind="sign_in", accepted=False, secret_offer=offer)

    def test_the_card_offers_it_and_pilot_carries_on_after_typing(self):
        self.pause()
        threading.Timer(0.15, self.PL.request_private_password).start()
        note = self.PL.wait_paused(self.mon, self.hud, None, 1, 5, sleep=lambda s: __import__("time").sleep(0.01),
                                   private_typer=lambda: (True, "typed privately"))
        self.assertEqual(note, "typed privately")
        self.assertFalse(self.PL.PAUSE_FLAG_PATH.exists())                 # resumed by itself
        self.assertTrue(self.hud.offered)
        self.assertEqual(self.control.read()["owner"], "pilot")

    def test_a_failed_private_answer_becomes_the_persons_turn(self):
        self.pause()
        threading.Timer(0.15, self.PL.request_private_password).start()
        threading.Timer(0.6, self.PL.handback).start()
        note = self.PL.wait_paused(self.mon, self.hud, None, 1, 5, sleep=lambda s: __import__("time").sleep(0.01),
                                   private_typer=lambda: (False, "The person chose not to give it."))
        self.assertIn("dealt with this themselves", note)
        self.assertTrue(any("Your turn: The person chose not to give it." in str(u.get("caption", "")) for u in self.hud.updates))

    def test_no_offer_when_policy_or_the_kind_says_no(self):
        self.pause(offer=False)
        self.assertFalse(self.PL.request_private_password())
        self.PL.PAUSE_FLAG_PATH.unlink(missing_ok=True)
        with mock.patch.object(self.PL, "private_password_allowed", return_value=False):
            self.assertFalse(self.PL.private_password_allowed())

    def test_pilot_types_it_through_the_broker_and_never_holds_it(self):
        from types import SimpleNamespace as NS
        from computer import Rect
        field = NS(editable=True, sensitive=True, role="password", name="Password", rect=Rect(10, 10, 100, 20), source="atspi")
        state = NS(elements=[field])
        hud = _PilotHud(answer="type")
        act = FakeAct()
        with mock.patch("computer.pilot_loop.hypr_request", return_value=dict(WIN)), \
                mock.patch("computer.perception.keyboard_focus", return_value=dict(FIELD)), \
                mock.patch("computer.secret_vault.atspi_focused", return_value={"role": "password text", "pid": 50, "secret": True}):
            ok, note = self.PL.type_private_password(hud, act, state, "Check mail")
        self.assertTrue(ok, note)
        self.assertEqual(pathlib.Path(str(self.out) + ".sha").read_text().strip(), SHA)
        self.assertNotIn(SECRET, note + json.dumps(hud.cards))
        self.assertEqual(hud.cards[0]["extra"]["client"], "Pilot")

    def test_no_card_when_the_password_field_does_not_have_focus(self):
        from types import SimpleNamespace as NS
        state = NS(elements=[])
        hud = _PilotHud(answer="type")
        with mock.patch("computer.pilot_loop.hypr_request", return_value=dict(WIN)), \
                mock.patch("computer.perception.keyboard_focus", return_value=dict(FIELD)), \
                mock.patch("computer.secret_vault.atspi_focused", return_value={"role": "text", "pid": 50, "secret": False}):
            ok, note = self.PL.type_private_password(hud, FakeAct(), state, "x")
        self.assertFalse(ok)
        self.assertEqual(hud.cards, [])                                   # the person is not asked in vain
        self.assertFalse(pathlib.Path(str(self.out) + ".sha").exists())


class _PilotHud:
    def __init__(self, answer="deny"):
        self.extra, self.updates, self.cards, self.answer = {}, [], [], answer

    @property
    def offered(self):
        return any((u.get("handoff") or {}).get("secret_offer") for u in self.updates)

    def update(self, **kw):
        self.updates.append(dict(kw, handoff=dict(self.extra.get("handoff") or {})))

    def request_confirmation(self, summary, reason, target_rect=None, extra=None, timeout_s=40, **kw):
        self.cards.append({"extra": extra})
        if self.answer == "type":
            sv.submit(extra["secret_nonce"], SECRET)
            return "approve"
        return "deny"


class IsolatedBrokerTests(unittest.TestCase):
    """The real broker process is spawned `python3 -I`; lockstate must still import (no ModuleNotFoundError)."""

    def test_isolated_broker_imports_lockstate_and_types_a_password(self):
        tmp = pathlib.Path(tempfile.mkdtemp(prefix="svi"))
        try:
            (tmp / "bin").mkdir()
            out = tmp / "typed"
            w = tmp / "bin" / "wtype"
            w.write_text(f'#!/bin/bash\nsha256sum | cut -d" " -f1 > "{out}"\n')
            w.chmod(0o755)
            sock = tmp / "d" / "broker.sock"
            env = dict(os.environ, PATH=f"{tmp / 'bin'}:{os.environ['PATH']}", OBUNTU_SECRET_SOCK=str(sock))
            script = pathlib.Path(sv.__file__).resolve()
            proc = subprocess.Popen([sys.executable, "-I", str(script)], env=env, cwd=str(tmp),
                                    stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            try:
                for _ in range(100):
                    try:
                        if sv._call({"op": "ping"}, timeout=1, path=sock).get("ok"):
                            break
                    except (OSError, ValueError):
                        time.sleep(0.1)
                else:
                    self.fail("isolated broker did not start")
                with mock.patch.dict(os.environ, {"OBUNTU_SECRET_SOCK": str(sock)}):
                    n = sv.begin("a" * 20, "sudo password", "password")
                    self.assertTrue(sv.submit(n, SECRET))
                    ref = sv.claim(n, "a" * 20)["ref"]
                    self.assertEqual(sv.type_ref(ref, "a" * 20), (True, ""))
                self.assertEqual(out.read_text().strip(), SHA)
            finally:
                proc.terminate()
                _, err = proc.communicate(timeout=10)
                self.assertNotIn(b"ModuleNotFoundError", err)
        finally:
            import shutil
            shutil.rmtree(tmp, ignore_errors=True)


class GrantsTests(unittest.TestCase):
    def test_secrets_is_a_scope_that_is_never_remembered_or_offered(self):
        self.assertIn("secrets", grants.SCOPES)
        self.assertEqual(grants.scope_for("computer_request_secret"), "secrets")
        self.assertEqual(grants.scope_for("computer_run_with_secret"), "secrets")
        self.assertEqual(grants.scope_for("computer_type_secret"), "control_input")
        card = grants.access_card(APP, ["read_screen", "secrets"], "x", True)
        self.assertEqual([s["id"] for s in card["scopes"]], ["read_screen"])
        r = grants.read_decision({"decision": "approve", "scopes": ["secrets"], "remember": "always"}, ["secrets"], True)
        self.assertEqual(r["decision"], "deny")
        self.assertTrue(all("secrets" not in g["scopes"] for g in grants.list_grants()))


class HudTests(unittest.TestCase):
    def test_a_secret_card_needs_the_masked_overlay(self):
        from computer import hud
        with mock.patch.object(hud, "_quickshell_running", return_value=False):
            h = hud.HudController(model_label="t", owner="mcp", owner_label="t")
            self.assertEqual(h.request_confirmation("s", "r", extra={"kind": "secret", "secret_nonce": "n"}, timeout_s=1), "deny")


if __name__ == "__main__":
    unittest.main()
