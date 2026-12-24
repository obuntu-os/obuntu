#!/usr/bin/env python3
"""Root & permission prompts on the phone: the polkit agent's protocol and flow, the sudo askpass, USB device
authorization, and the permission bus they all share. No real polkit, no real helper, no desktop: a fake helper speaking
polkit-agent-helper-1's protocol, a fake desk prompt, the real PermissionBus + unix-socket server + stand-in phone.

    cd overlay/usr/local/lib/obuntu && python3 -m unittest -q companion.polkit_agent_tests
"""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import importlib.machinery
import io
import json
import os
import pathlib
import shutil
import socket
import stat
import subprocess
import tempfile
import threading
import time
import unittest
from contextlib import redirect_stderr, redirect_stdout
from unittest import mock

sys = _sys
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))

from companion import cards, core, mlkem, permission, polkit_agent, server  # noqa: E402
from companion.permission import BusClient  # noqa: E402

try:
    from companion_tests import Direct, Env, LOGIN_PW, WEB, BIN, SECRET  # noqa: E402
except ImportError:                                                         # run as companion.polkit_agent_tests
    from companion.companion_tests import Direct, Env, LOGIN_PW, WEB, BIN, SECRET  # noqa: E402

USER_PW = "Hunter2-" + os.urandom(5).hex()                               # the account password in these tests (typed at the desk or on the phone)
ACTION = "org.freedesktop.packagekit.package-install"


def until(fn, timeout=5.0, step=0.01):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        v = fn()
        if v:
            return v
        time.sleep(step)
    return fn()


# --------------------------------------------------------------------------- fakes

class FakeHelper:
    """polkit-agent-helper-1's protocol: prompt, read one secret line, SUCCESS or FAILURE."""

    def __init__(self, ok: bytes, extra: list[bytes] | None = None) -> None:
        self.ok, self.lines, self.got, self.buf, self.closed = ok, (extra or []) + [b"PAM_PROMPT_ECHO_OFF Password: \n"], None, None, False

    def readline(self) -> bytes:
        return self.lines.pop(0) if self.lines else b""

    def write_secret(self, buf: bytearray) -> None:
        self.buf = buf
        buf.extend(b"\n")
        self.got = bytes(buf[:-1])
        self.lines.append(b"SUCCESS\n" if self.got == self.ok else b"FAILURE\n")

    def close(self) -> None:
        self.closed = True


class Helpers:
    def __init__(self, ok: str = USER_PW) -> None:
        self.ok, self.made, self.calls = ok.encode(), [], []

    def open(self, user: str, cookie: str) -> FakeHelper:
        self.calls.append((user, cookie))
        h = FakeHelper(self.ok)
        self.made.append(h)
        return h


class FakeDesk:
    """script: per prompt, 'block' (wait until cancelled), bytes (a typed password), bool (a yes/no), None (the person cancelled)."""

    def __init__(self, script: list | None = None) -> None:
        self.script, self.cancelled, self.shown, self.cancel_calls, self.texts = list(script or []), threading.Event(), threading.Event(), 0, []
        self.typed: list = []

    def type_password(self, value: bytes) -> None:
        """The person types at the desk while its prompt is waiting."""
        self.typed.append(value)

    def _next(self, text: str):
        self.shown.set()
        self.texts.append(text)
        act = self.script.pop(0) if self.script else "block"
        if act == "block":
            while not self.cancelled.wait(0.02):
                if self.typed:
                    return self.typed.pop(0)
            return None
        return act

    def password(self, title, text, label="Password"):
        a = self._next(text)
        return bytearray(a) if isinstance(a, (bytes, str)) and a is not None else a

    def confirm(self, title, text, ok="Allow"):
        return self._next(text)

    def cancel(self) -> None:
        self.cancelled.set()
        self.cancel_calls += 1


class Rig:
    """A paired stand-in phone, the real phone-side bus behind a real unix socket, a fake desk and a fake helper."""

    def __init__(self, test: unittest.TestCase, *, phone_on: bool = True) -> None:
        self.test = test
        self.env = Env(test)
        self.ph = Direct(self.env)
        self.ph.pair(self.env.qr(), "My phone")
        if phone_on:
            self.env.devices.set_polkit(True)
        self.dev = self.env.devices.list()[0]
        self.bus = self.env.app.bus
        self.sock = self.env.tmp / "perm.sock"
        self.srv = server.BusServer(self.sock, self.bus)
        threading.Thread(target=self.srv.serve_forever, kwargs={"poll_interval": 0.05}, daemon=True).start()
        test.addCleanup(self.srv.close)
        self.helpers = Helpers()
        self.desk = FakeDesk()

    # the agent under test
    def auth(self, **kw) -> polkit_agent.Authenticator:
        s = self.env.state
        args = dict(open_helper=self.helpers.open, desk_factory=lambda: self.desk, client_factory=lambda: BusClient(self.sock),
                    enc_key=lambda: self.env.app.enc_key, phone_enabled=lambda: True, locked=lambda: s["locked"],
                    locked_ok=lambda: core.locked_prompts_allowed(s["prefs"], lambda: s["locked_policy"]),
                    uid=os.getuid(), groups=[], poll=0.02)
        args.update(kw)
        return polkit_agent.Authenticator(**args)

    def request(self, action=ACTION, cookie="cookie-" + os.urandom(4).hex(), message="Authentication is required to install software",
                details=None) -> polkit_agent.Request:
        return polkit_agent.Request(action, message, "", details if details is not None else {"program": "/usr/bin/some-installer --secret-arg"}, cookie,
                                    [("unix-user", {"uid": os.getuid()})])

    def run(self, auth, req) -> tuple[threading.Thread, list]:
        out: list = []
        t = threading.Thread(target=lambda: out.append(auth.authenticate(req)), daemon=True)
        t.start()
        self.test.addCleanup(t.join, 3)
        return t, out

    # the phone
    def card(self, timeout=5.0):
        return until(lambda: self.bus.public(self.env.devices.get(self.dev["id"])), timeout)

    def phone_pw(self, card, pw: str, key_id: str | None = None):
        ct = core.b64u(core.encrypt_password(self.env.app.enc_pub, pw.encode(), key_id or card["id"]))
        return self.bus.password(card["id"], card["seen"], ct, self.env.devices.get(self.dev["id"]))

    def in_thread(self, fn):
        box: list = []
        t = threading.Thread(target=lambda: box.append(fn()), daemon=True)
        t.start()
        self.test.addCleanup(t.join, 3)
        return t, box


# --------------------------------------------------------------------------- polkit's protocol and the request

class Protocol(unittest.TestCase):
    def test_helper_lines(self):
        P = polkit_agent.parse_helper_line
        self.assertEqual(P(b"PAM_PROMPT_ECHO_OFF Password: \n"), ("prompt-off", "Password: "))
        self.assertEqual(P(b"PAM_PROMPT_ECHO_ON Username: \n"), ("prompt-on", "Username: "))
        self.assertEqual(P(b"PAM_ERROR_MSG Authentication failure\n"), ("error", "Authentication failure"))
        self.assertEqual(P(b"PAM_TEXT_INFO Place your finger\n"), ("info", "Place your finger"))
        self.assertEqual(P(b"SUCCESS\n")[0], "success")
        self.assertEqual(P(b"FAILURE\n")[0], "failure")
        self.assertEqual(P(b"")[0], "eof")
        self.assertEqual(P(b"WHAT\n")[0], "unknown")

    def test_prompt_then_success_and_failure(self):
        rig = Rig(self, phone_on=False)
        rig.desk.script = [USER_PW.encode()]
        t, out = rig.run(rig.auth(), rig.request())
        t.join(5)
        self.assertEqual(out, ["ok"])
        self.assertEqual(rig.helpers.made[0].got, USER_PW.encode())
        rig = Rig(self, phone_on=False)
        rig.desk.script = [b"wrong1", b"wrong2", b"wrong3"]
        t, out = rig.run(rig.auth(), rig.request())
        t.join(5)
        self.assertEqual(out, ["failed"], "PAM's limit: three tries")
        self.assertEqual(len(rig.helpers.made), 3)
        self.assertIn("Wrong password, try again.", rig.desk.texts[1], "the desk is told")
        self.assertNotIn("Wrong password", rig.desk.texts[0])

    def test_messages_and_eof(self):
        rig = Rig(self, phone_on=False)
        h = FakeHelper(USER_PW.encode(), extra=[b"PAM_TEXT_INFO Place your finger on the reader\n"])
        rig.desk.script = [USER_PW.encode()]
        t, out = rig.run(rig.auth(open_helper=lambda u, c: h), rig.request())
        t.join(5)
        self.assertEqual(out, ["ok"])
        self.assertIn("Place your finger", rig.desk.texts[0], "helper messages reach the prompt")
        dead = FakeHelper(b"")
        dead.lines = []                                              # the helper died
        t, out = rig.run(rig.auth(open_helper=lambda u, c: dead, max_tries=1), rig.request())
        t.join(5)
        self.assertEqual(out, ["failed"])

    def test_who_to_authenticate_and_who_asked(self):
        me = os.getuid()
        self.assertEqual(polkit_agent.choose_user([("unix-user", {"uid": 0}), ("unix-user", {"uid": me})], me, [])[0], me)
        self.assertEqual(polkit_agent.choose_user([("unix-user", {"uid": 0})], me, [])[0], 0, "root only: root")
        self.assertEqual(polkit_agent.choose_user([("unix-group", {"gid": 27})], me, [27])[0], me, "in the admin group: this user")
        self.assertIsNone(polkit_agent.choose_user([("unix-group", {"gid": 27})], me, [5]))
        self.assertEqual(polkit_agent.program_of({"program": "/usr/bin/pkexec-thing --token=abc"}), "pkexec-thing")
        self.assertNotIn("abc", polkit_agent.program_of({"program": "/usr/bin/x"}))
        self.assertEqual(polkit_agent.program_of({"polkit.caller-pid": "42"}, readlink=lambda p: "/usr/bin/gnome-control-center"), "gnome-control-center")
        self.assertEqual(polkit_agent.program_of({}), "an unknown program")
        msg = "Authentication is needed to run `/usr/bin/apt-get install -y -q scrcpy adb' as the super user"
        self.assertEqual(polkit_agent.program_of({}, message=msg), "apt-get", "pkexec's message names the program; never its arguments")
        self.assertEqual(polkit_agent.program_label({}, "Authentication is required to change system settings"), "", "unknown: the line is left out")
        self.assertEqual(polkit_agent.program_label({"program": "/usr/bin/fwupdmgr"}), "fwupdmgr")
        self.assertEqual(polkit_agent.program_label({}, "Changing the cooling mode changes the fan", "org.obuntu.cooling.set"), "Obuntu Cooling")
        self.assertEqual(polkit_agent.program_label({}, "", "org.freedesktop.packagekit.system-update"), "Software updates")
        self.assertEqual(polkit_agent.program_label({}, "", "com.example.unknown"), "")

    def test_agent_registration_xml_is_valid_and_dispatch_replies(self):
        try:
            import gi
            gi.require_version("Gio", "2.0")
            from gi.repository import Gio
        except Exception:
            self.skipTest("PyGObject not installed")
        node = Gio.DBusNodeInfo.new_for_xml(polkit_agent.NODE_XML)
        self.assertEqual(node.interfaces[0].name, "org.freedesktop.PolicyKit1.AuthenticationAgent")
        self.assertEqual(sorted(m.name for m in node.interfaces[0].methods), ["BeginAuthentication", "CancelAuthentication"])
        rig = Rig(self, phone_on=False)
        rig.desk.script = [USER_PW.encode()]
        replies: list = []
        done = threading.Event()
        agent = polkit_agent.Agent(rig.auth())
        agent.dispatch("BeginAuthentication", (ACTION, "msg", "", {"program": "/usr/bin/x"}, "ck", [("unix-user", {"uid": os.getuid()})]),
                       lambda k, t: (replies.append((k, t)), done.set()))
        self.assertTrue(done.wait(5))
        self.assertEqual(replies, [("ok", "")])
        r2: list = []
        agent.dispatch("Nope", (), lambda k, t: r2.append(k))
        agent.dispatch("BeginAuthentication", ("only", "three"), lambda k, t: r2.append(k))
        self.assertEqual(r2, ["error:org.freedesktop.DBus.Error.UnknownMethod"] * 2)

    def test_failure_and_cancel_become_the_right_dbus_errors(self):
        rig = Rig(self, phone_on=False)
        rig.desk.script = [b"a", b"b", b"c"]
        out: list = []
        done = threading.Event()
        polkit_agent.Agent(rig.auth()).dispatch("BeginAuthentication", (ACTION, "m", "", {}, "ck1", [("unix-user", {"uid": os.getuid()})]),
                                                lambda k, t: (out.append(k), done.set()))
        self.assertTrue(done.wait(5))
        self.assertEqual(out, ["error:org.freedesktop.PolicyKit1.Error.Failed"])
        rig = Rig(self, phone_on=False)                               # polkitd withdraws the request (CancelAuthentication)
        agent = polkit_agent.Agent(rig.auth())
        out2: list = []
        done2 = threading.Event()
        agent.dispatch("BeginAuthentication", (ACTION, "m", "", {}, "ck2", [("unix-user", {"uid": os.getuid()})]), lambda k, t: (out2.append(k), done2.set()))
        self.assertTrue(rig.desk.shown.wait(5))
        agent.dispatch("CancelAuthentication", ("ck2",), lambda k, t: None)
        self.assertTrue(done2.wait(5))
        self.assertEqual(out2, ["error:org.freedesktop.PolicyKit1.Error.Cancelled"])
        self.assertTrue(rig.desk.cancelled.is_set(), "the desk prompt is cancelled too")


# --------------------------------------------------------------------------- desk and phone together

class DeskAndPhone(unittest.TestCase):
    def test_phone_answers_first_and_the_desk_prompt_is_cancelled(self):
        rig = Rig(self)
        t, out = rig.run(rig.auth(), rig.request(message="Authentication is required to install software. Mail bob@example.com"))
        card = rig.card()
        self.assertIsNotNone(card)
        self.assertEqual((card["kind"], card["action_id"], card["account"]), ("system-auth", ACTION, core.login_user()))
        self.assertEqual(card["program"], "some-installer", "a plain program name: no arguments")
        self.assertNotIn("secret-arg", json.dumps(card))
        self.assertNotIn("bob@example.com", card["summary"], "redacted like Ask AI")
        self.assertTrue(rig.desk.shown.wait(5), "the desk shows it at the same time")
        st, res = rig.phone_pw(card, USER_PW)
        t.join(5)
        self.assertEqual((st, res), (200, {"ok": True}))
        self.assertEqual(out, ["ok"])
        h = rig.helpers.made[0]
        self.assertEqual(h.got, USER_PW.encode())
        self.assertTrue(rig.desk.cancelled.is_set(), "first answer wins: the desk prompt is gone")
        self.assertIsNone(rig.bus.cur)

    def test_desk_answers_first_and_the_phone_card_is_withdrawn(self):
        rig = Rig(self)
        t, out = rig.run(rig.auth(), rig.request())
        card = rig.card()
        self.assertIsNotNone(card)
        self.assertTrue(rig.desk.shown.wait(5))
        rig.desk.type_password(USER_PW.encode())                      # the person types at the desk
        t.join(5)
        self.assertEqual(out, ["ok"])
        self.assertEqual(rig.helpers.made[0].got, USER_PW.encode())
        self.assertTrue(until(lambda: rig.bus.cur is None, 3), "the phone card is withdrawn")
        st, _ = rig.bus.password(card["id"], card["seen"], "AAAA", rig.env.devices.get(rig.dev["id"]))
        self.assertEqual(st, 409, "a late phone answer finds no prompt")

    def test_wrong_password_on_the_phone_then_try_again(self):
        rig = Rig(self)
        t, out = rig.run(rig.auth(), rig.request())
        c1 = rig.card()
        st, res = rig.phone_pw(c1, "not-it")
        self.assertEqual((st, res["error"]), (403, "Wrong password, try again."))
        c2 = until(lambda: (lambda c: c if c and c["id"] != c1["id"] else None)(rig.card(0.01)), 5)
        self.assertIsNotNone(c2, "a fresh card (new id) for the next try")
        self.assertEqual(c2["notice"], "Wrong password, try again.")
        st, res = rig.phone_pw(c2, USER_PW)
        t.join(5)
        self.assertEqual((st, out), (200, ["ok"]))
        self.assertEqual([h.got for h in rig.helpers.made], [b"not-it", USER_PW.encode()])

    def test_password_is_bound_to_card_action_and_cookie(self):
        rig = Rig(self)
        req = rig.request(cookie="cookie-one")
        t, out = rig.run(rig.auth(), req)
        card = rig.card()
        for other in (core.bind_id("zzz", ACTION, "cookie-one"), core.bind_id("zzz", "org.other.action", "cookie-one"), core.bind_id("zzz", ACTION, "cookie-two"), "pair|x|y"):
            rig.bus.pw_tries.state.clear()                             # (three tries a minute is tested elsewhere)
            st, res = rig.phone_pw(card, USER_PW, key_id=other)
            self.assertEqual(st, 403, other)
            self.assertIn("could not be read", res["error"])
        self.assertEqual(rig.helpers.made[0].got, None, "nothing reached the helper")
        # the binding itself: nonce + action id + cookie
        k = rig.env.app.enc_key
        nonce = "n" * 16
        blob = core.encrypt_password(rig.env.app.enc_pub, b"x", core.bind_id(nonce, ACTION, "ck"))
        self.assertIsNotNone(core.decrypt_password(k, blob, core.bind_id(nonce, ACTION, "ck")))
        for a, b, c in ((nonce, ACTION, "other"), (nonce, "other", "ck"), ("other" * 4, ACTION, "ck")):
            self.assertIsNone(core.decrypt_password(k, blob, core.bind_id(a, b, c)))
        self.assertNotEqual(core.bind_id("ab", "c", ""), core.bind_id("a", "bc", ""), "fields cannot be shifted into each other")
        st, res = rig.phone_pw(card, USER_PW)                           # the right ciphertext still works afterwards
        t.join(5)
        self.assertEqual(st, 200)

    def test_passwords_are_zeroed_and_never_leak(self):
        out, err = io.StringIO(), io.StringIO()
        with redirect_stdout(out), redirect_stderr(err):
            rig = Rig(self)
            t, res = rig.run(rig.auth(), rig.request())
            card = rig.card()
            rig.phone_pw(card, USER_PW)
            t.join(5)
            rig2 = Rig(self)
            rig2.desk.script = [USER_PW.encode()]
            t2, _ = rig2.run(rig2.auth(), rig2.request())
            t2.join(5)
        for r in (rig, rig2):
            h = r.helpers.made[0]
            self.assertEqual(h.got, USER_PW.encode())
            self.assertEqual(set(h.buf), {0}, "the buffer given to the helper is zeroed straight after the write")
        text = out.getvalue() + err.getvalue() + json.dumps([rig.env.announced, rig.env.audit])
        self.assertNotIn(USER_PW, text)
        for root in (rig.env.tmp, rig2.env.tmp, pathlib.Path(os.environ["HOME"]), pathlib.Path(os.environ["XDG_RUNTIME_DIR"])):
            for p in root.rglob("*"):
                if p.is_file() and not p.is_socket():
                    self.assertNotIn(USER_PW.encode(), p.read_bytes(), str(p))
        self.assertEqual(rig.env.audit[-1]["event"], "phone-permission")
        self.assertEqual(rig.env.audit[-1]["action_id"], ACTION)

    def test_cancel_from_the_phone_cancels_the_desk_and_the_request(self):
        rig = Rig(self)
        t, out = rig.run(rig.auth(), rig.request())
        card = rig.card()
        self.assertTrue(rig.desk.shown.wait(5))
        st, res = rig.bus.answer(card["id"], {"seen": card["seen"], "decision": "approve"}, rig.dev)
        self.assertEqual(st, 400, "a phone cannot approve a polkit prompt without a password")
        st, res = rig.bus.answer(card["id"], {"seen": card["seen"], "decision": "deny"}, rig.dev)
        t.join(5)
        self.assertEqual((st, out), (200, ["cancelled"]))
        self.assertTrue(rig.desk.cancelled.is_set())
        self.assertEqual(rig.helpers.made[0].got, None)

    def test_cancel_at_the_desk_withdraws_the_phone_card(self):
        rig = Rig(self)
        rig.desk.script = [None]                                      # the person presses Cancel on the desk prompt
        t, out = rig.run(rig.auth(), rig.request())
        t.join(5)
        self.assertEqual(out, ["cancelled"])
        self.assertTrue(until(lambda: rig.bus.cur is None, 3))

    def test_desk_only_actions_are_never_offered_to_a_phone(self):
        for action in ("org.freedesktop.policykit.exec", "org.freedesktop.accounts.user-administration", "org.freedesktop.udisks2.encrypted-unlock-system",
                       "org.obuntu.enterprise.join"):
            self.assertFalse(permission.phone_allowed_action(action), action)
        for action in (ACTION, "org.freedesktop.NetworkManager.settings.modify.system", "org.freedesktop.login1.reboot"):
            self.assertTrue(permission.phone_allowed_action(action), action)
        rig = Rig(self)
        rig.desk.script = [USER_PW.encode()]
        t, out = rig.run(rig.auth(admin_enabled=lambda: False), rig.request(action="org.freedesktop.policykit.exec"))
        t.join(5)
        self.assertEqual(out, ["ok"])
        self.assertIsNone(rig.bus.cur, "nothing was ever posted to the phone")
        self.assertEqual(rig.bus.public(rig.dev), None)

    def test_admin_commands_go_only_to_a_phone_with_that_switch_and_show_the_command(self):
        rig = Rig(self)
        req = rig.request(action=core.ADMIN_EXEC_ACTION,
                          details={"program": "/usr/bin/apt-get", "command_line": "/usr/bin/apt-get upgrade -y", "user": "root"})
        t, out = rig.run(rig.auth(admin_enabled=lambda: True), req)
        for _ in range(250):
            if rig.bus.cur:
                break
            time.sleep(0.02)
        self.assertIsNotNone(rig.bus.cur, "the admin command was offered to the phone")
        card = rig.bus.cur["card"]
        self.assertEqual(card["details"], [{"label": "Command", "value": "/usr/bin/apt-get upgrade -y"},
                                           {"label": "Runs as", "value": "root"}])
        self.assertIn("full control", card["warn"])
        plain = dict(rig.dev, allow_admin_commands=False)
        self.assertIsNone(rig.bus.public(plain), "a phone without the Admin commands switch never sees it")
        self.assertIsNotNone(rig.bus.public(dict(rig.dev, allow_admin_commands=True)))
        req.cancel.set()
        t.join(5)

    def test_command_for_phone_is_redacted_and_short(self):
        self.assertEqual(core.command_for_phone({"program": "/usr/bin/true"}), "/usr/bin/true")
        long = core.command_for_phone({"command_line": "/usr/bin/apt-get install " + " ".join(["libfoo-dev"] * 40)})
        self.assertEqual(len(long), 120)
        self.assertTrue(long.endswith("..."))
        tok = core.command_for_phone({"command_line": "/usr/bin/curl -H Authorization: Bearer " + "Zx9" * 20})
        self.assertNotIn("Zx9Zx9Zx9", tok, "secrets in the command line never reach the phone")
        self.assertTrue(core.policy_allows_admin_commands({"allow_phone_admin_commands": False})[0] is False)
        self.assertTrue(core.policy_allows_admin_commands({"allow_phone_polkit": False})[0] is False)
        self.assertTrue(core.policy_allows_admin_commands({})[0])
        msg = "Authentication is needed to run `/usr/bin/apt-get upgrade -y' as the super user"
        self.assertEqual(core.command_for_phone({}, msg), "/usr/bin/apt-get upgrade -y", "from polkit's message when no details")

    def test_phone_prompts_off_policy_or_no_phone_switched_on_means_desk_only(self):
        for label, tweak in (("org policy allow_phone_polkit=false", lambda r: r.env.state.update(polkit_policy=(False, "off by org"))),
                             ("no phone has the switch on", lambda r: r.env.devices.set_polkit(False)),
                             ("companion off", lambda r: r.env.state.update(enabled=False))):
            rig = Rig(self)
            tweak(rig)
            rig.desk.script = [USER_PW.encode()]
            t, out = rig.run(rig.auth(), rig.request())
            t.join(5)
            self.assertEqual((out, rig.bus.cur), (["ok"], None), label)
            self.assertIsNone(rig.bus.public(rig.env.devices.get(rig.dev["id"])), label)
        ok, why = core.policy_allows_polkit({"allow_phone_polkit": False})
        self.assertFalse(ok)
        self.assertIn("organisation", why)
        self.assertEqual(core.policy_allows_polkit({}), (True, ""), "only an explicit false blocks")

    def test_no_phone_service_at_all_is_just_the_desk(self):
        rig = Rig(self)
        rig.srv.close()
        rig.desk.script = [USER_PW.encode()]
        t, out = rig.run(rig.auth(), rig.request())
        t.join(5)
        self.assertEqual(out, ["ok"])


class LockedScreen(unittest.TestCase):
    """Phones keep working while the laptop is locked (default), unless the person or the organisation turns that off."""

    def test_default_on_prompt_reaches_the_phone_while_locked_and_the_screen_stays_alone(self):
        rig = Rig(self)
        rig.env.state["locked"] = True
        self.assertTrue(core.load_prefs()["allow_while_locked"], "default on")
        t, out = rig.run(rig.auth(), rig.request())
        card = rig.card()
        self.assertIsNotNone(card, "(a) delivered to the phone while locked")
        time.sleep(0.2)
        self.assertFalse(rig.desk.shown.is_set(), "the desk prompt does not take the lock screen's keyboard: it waits for unlock")
        st, res = rig.phone_pw(card, USER_PW)
        t.join(5)
        self.assertEqual((st, out), (200, ["ok"]), "and the phone can authenticate while the screen is locked")
        self.assertEqual(rig.helpers.made[0].got, USER_PW.encode())

    def test_desk_prompt_appears_after_unlock(self):
        rig = Rig(self)
        rig.env.state["locked"] = True
        t, out = rig.run(rig.auth(), rig.request())
        self.assertIsNotNone(rig.card())
        self.assertFalse(rig.desk.shown.wait(0.3))
        rig.env.state["locked"] = False
        self.assertTrue(rig.desk.shown.wait(3), "unlocked: the desk prompt shows")
        rig.desk.cancel()

    def test_person_turns_it_off_phone_is_not_asked_while_locked(self):
        rig = Rig(self)
        rig.env.state["locked"] = True
        rig.env.state["prefs"]["allow_while_locked"] = False
        t, out = rig.run(rig.auth(), rig.request())
        self.assertTrue(rig.desk.shown.wait(5), "(b) desk only")
        self.assertIsNone(rig.bus.cur)
        self.assertIsNone(rig.bus.public(rig.env.devices.get(rig.dev["id"])))
        rig.desk.cancel()
        # unlocked: the very same switch does not matter
        rig2 = Rig(self)
        rig2.env.state["prefs"]["allow_while_locked"] = False
        t, out = rig2.run(rig2.auth(), rig2.request())
        self.assertIsNotNone(rig2.card(), "only the locked screen is affected")
        rig2.desk.cancel()

    def test_organisation_policy_turns_it_off(self):
        rig = Rig(self)
        rig.env.state["locked"] = True
        rig.env.state["locked_policy"] = (False, "off by org")
        t, out = rig.run(rig.auth(), rig.request())
        self.assertTrue(rig.desk.shown.wait(5))
        self.assertIsNone(rig.bus.public(rig.env.devices.get(rig.dev["id"])), "(b) blocked by org policy allow_phone_while_locked = false")
        rig.desk.cancel()
        self.assertEqual(core.policy_allows_while_locked({"allow_phone_while_locked": False})[0], False)
        self.assertEqual(core.policy_allows_while_locked({}), (True, ""))
        self.assertTrue(core.policy_allows_while_locked({"allow_phone_while_locked": True})[0])

    def test_turning_it_off_while_a_card_is_up_withdraws_it(self):
        rig = Rig(self)
        t, out = rig.run(rig.auth(), rig.request())
        card = rig.card()
        self.assertIsNotNone(card)
        rig.env.state["locked"] = True
        rig.env.state["prefs"]["allow_while_locked"] = False
        self.assertTrue(until(lambda: rig.bus.cur is None, 3), "the screen locked and the person has it off: the card is taken back")
        st, _ = rig.phone_pw(card, USER_PW)
        self.assertEqual(st, 409)
        rig.desk.cancel()

    def test_server_side_gate_alone_also_blocks_a_stale_card(self):
        rig = Rig(self)
        client = BusClient(rig.sock)
        self.assertTrue(client.connect())
        ok, why = client.post({"kind": "system-auth", "id": "A" * 16, "summary": "x", "action_id": ACTION, "deadline": time.time() + 30})
        self.assertTrue(ok, why)
        card = rig.card()
        self.assertIsNotNone(card)
        rig.env.state["locked"] = True
        rig.env.state["prefs"]["allow_while_locked"] = False
        self.assertIsNone(rig.bus.public(rig.dev), "the phone stops seeing it")
        self.assertEqual(rig.bus.password(card["id"], card["seen"], "AAAA", rig.dev)[0], 409, "and cannot answer it")
        rig.env.state["prefs"]["allow_while_locked"] = True
        self.assertIsNotNone(rig.bus.public(rig.dev), "back on: visible again")
        client.close()

    def test_cli_locked_on_off_and_status(self):
        env = Env(self)
        cli = importlib.machinery.SourceFileLoader("obuntu_phone_cli2", str(BIN)).load_module()
        with mock.patch.dict(os.environ, {"OBUNTU_PHONE_NO_SYSTEMD": "1"}), mock.patch.object(core, "config_dir", lambda: env.cfg), \
             mock.patch.object(core, "run_dir", lambda: env.run), mock.patch.object(core, "list_interfaces", lambda runner=None: []):
            def run(*a):
                o = io.StringIO()
                with redirect_stdout(o), redirect_stderr(io.StringIO()):
                    rc = cli.main(["obuntu-phone", *a])
                return rc, o.getvalue()
            self.assertTrue(json.loads(run("status", "--json")[1])["allow_while_locked"], "default on")
            self.assertEqual(run("locked", "off")[0], 0)
            s = json.loads(run("status", "--json")[1])
            self.assertFalse(s["allow_while_locked"])
            self.assertFalse(core.load_prefs()["allow_while_locked"])
            self.assertEqual(run("locked", "on")[0], 0)
            self.assertTrue(json.loads(run("status", "--json")[1])["allow_while_locked"])
            self.assertEqual(run("locked", "maybe")[0], 2)
            with mock.patch.object(core, "policy_allows_while_locked", lambda c=None: (False, "off by org")):
                s = json.loads(run("status", "--json")[1])
                self.assertEqual((s["locked_allowed"], s["locked_why"]), (False, "off by org"))


# --------------------------------------------------------------------------- the helper transports

class Transports(unittest.TestCase):

    def test_cli_quantum_safe_on_off_and_status(self):
        env = Env(self)
        cli = importlib.machinery.SourceFileLoader("obuntu_phone_cli2", str(BIN)).load_module()
        with mock.patch.dict(os.environ, {"OBUNTU_PHONE_NO_SYSTEMD": "1"}), mock.patch.object(core, "config_dir", lambda: env.cfg), \
             mock.patch.object(core, "run_dir", lambda: env.run), mock.patch.object(core, "list_interfaces", lambda runner=None: []):
            def run(*a):
                o = io.StringIO()
                with redirect_stdout(o), redirect_stderr(io.StringIO()):
                    rc = cli.main(["obuntu-phone", *a])
                return rc, o.getvalue()
            s = json.loads(run("status", "--json")[1])
            self.assertEqual(s["post_quantum"]["scheme"], "ML-KEM-768 + P-256" if mlkem.available() else "P-256")
            self.assertFalse(s["post_quantum"]["required"], "off by default")
            if mlkem.available():
                self.assertEqual(run("quantum-safe", "on")[0], 0)
                self.assertTrue(json.loads(run("status", "--json")[1])["post_quantum"]["required"])
                self.assertTrue(core.load_prefs()["require_pq"])
                self.assertTrue(core.load_prefs()["allow_while_locked"], "the other switch is kept")
                self.assertEqual(run("quantum-safe", "off")[0], 0)
                self.assertFalse(core.load_prefs()["require_pq"])

    def test_setuid_style_helper_gets_the_cookie_on_stdin(self):
        d = pathlib.Path(tempfile.mkdtemp()); self.addCleanup(shutil.rmtree, d, True)
        script = d / "helper"
        script.write_text('#!/bin/sh\nread -r cookie\n[ "$cookie" = "ck1" ] && [ "$1" = "alice" ] || { echo FAILURE; exit 1; }\n'
                          'echo "PAM_PROMPT_ECHO_OFF Password: "\nread -r pw\nif [ "$pw" = "hunter2" ]; then echo SUCCESS; else echo FAILURE; fi\n')
        script.chmod(0o755)
        h = polkit_agent.open_helper("alice", "ck1", helper_bin=str(script), sock_path=str(d / "none.sock"))
        self.addCleanup(h.close)
        self.assertEqual(polkit_agent.parse_helper_line(h.readline()), ("prompt-off", "Password: "))
        pw = bytearray(b"hunter2")
        h.write_secret(pw)
        self.assertEqual(polkit_agent.parse_helper_line(h.readline())[0], "success")
        self.assertEqual(bytes(pw), b"hunter2\n", "written from the caller's own buffer")

    def test_socket_activated_helper_when_the_binary_is_not_setuid(self):
        d = pathlib.Path(tempfile.mkdtemp(prefix="hs")); self.addCleanup(shutil.rmtree, d, True)
        path = str(d / "h.sock")
        srv = socket.socket(socket.AF_UNIX); srv.bind(path); srv.listen(1); self.addCleanup(srv.close)
        got: dict = {}

        def serve():
            c, _ = srv.accept()
            f = c.makefile("rwb")
            got["user"], got["cookie"] = f.readline().strip(), f.readline().strip()
            c.sendall(b"PAM_PROMPT_ECHO_OFF Password: \n")
            got["pw"] = f.readline().strip()
            c.sendall(b"SUCCESS\n" if got["pw"] == b"hunter2" else b"FAILURE\n")
            c.close()
        threading.Thread(target=serve, daemon=True).start()
        h = polkit_agent.open_helper("alice", "ck2", helper_bin="/nonexistent/helper", sock_path=path)
        self.assertEqual(polkit_agent.parse_helper_line(h.readline())[0], "prompt-off")
        h.write_secret(bytearray(b"hunter2"))
        self.assertEqual(polkit_agent.parse_helper_line(h.readline())[0], "success")
        h.close()
        self.assertEqual((got["user"], got["cookie"], got["pw"]), (b"alice", b"ck2", b"hunter2"))

    def test_hyprpolkitagent_steps_aside_and_always_comes_back(self):
        calls: list = []
        state = pathlib.Path(tempfile.mkdtemp())
        nosleep = lambda s: None
        no_shell = lambda: False

        def run(argv, **kw):
            calls.append(argv)
            return subprocess.CompletedProcess(argv, 0)
        polkit_agent.release_desk_agent(run, state=state, sleep=nosleep)
        self.assertTrue((state / "polkit-desk-off").exists(), "the shell's own prompt is told to step aside")
        self.assertEqual(calls[0], ["systemctl", "--user", "stop", "hyprpolkitagent.service"])
        self.assertEqual(calls[1][:4], ["pkill", "-u", str(os.getuid()), "-f"])
        calls.clear()
        self.assertTrue(polkit_agent.restore_desk_agent(run, state=state, sleep=nosleep, shell_running=no_shell))
        self.assertFalse((state / "polkit-desk-off").exists(), "the shell's prompt may come back")
        self.assertEqual(calls[0], ["systemctl", "--user", "start", "hyprpolkitagent.service"])
        calls.clear()

        def run2(argv, **kw):
            calls.append(argv)
            return subprocess.CompletedProcess(argv, 1 if argv[0] == "systemctl" else 0)
        self.assertTrue(polkit_agent.restore_desk_agent(run2, exists=lambda p: p.endswith("hyprpolkitagent"), state=state,
                                                        sleep=nosleep, shell_running=no_shell), "falls back to a transient unit")
        self.assertEqual(calls[-1][0], "systemd-run")
        self.assertFalse(polkit_agent.restore_desk_agent(lambda a, **k: subprocess.CompletedProcess(a, 1), exists=lambda p: False,
                                                         state=state, sleep=nosleep, shell_running=no_shell))

    def test_the_shells_own_prompt_comes_back_instead_of_hyprpolkitagent(self):
        state = pathlib.Path(tempfile.mkdtemp())
        (state / "polkit-desk-off").write_text("x")
        (state / "polkit-shell.pid").write_text("%d\n" % os.getpid())
        calls: list = []
        run = lambda argv, **kw: calls.append(argv) or subprocess.CompletedProcess(argv, 0)
        real = polkit_agent.shell_agent_registered
        polkit_agent.shell_agent_registered = lambda st=None: True
        try:
            self.assertTrue(polkit_agent.restore_desk_agent(run, state=state, sleep=lambda s: None, shell_running=lambda: True))
        finally:
            polkit_agent.shell_agent_registered = real
        self.assertFalse((state / "polkit-desk-off").exists())
        self.assertEqual(calls, [], "hyprpolkitagent is not started while the shell's prompt is registered")

    def test_desk_helper_and_fallback_unit(self):
        overlay = pathlib.Path(__file__).resolve().parents[5]
        helper = overlay / "usr/local/bin/obuntu-polkit-desk"
        self.assertTrue(os.access(helper, os.X_OK))
        self.assertEqual(subprocess.run(["sh", "-n", str(helper)]).returncode, 0)
        home = pathlib.Path(tempfile.mkdtemp())
        st = home / ".local/state/obuntu"
        st.mkdir(parents=True)
        (st / "polkit-desk-off").write_text("x")
        env = {"HOME": str(home), "PATH": "/usr/bin:/bin"}
        self.assertEqual(subprocess.run([str(helper), "fallback-needed"], env=env, timeout=10).returncode, 1,
                         "the phone agent is in charge: no hyprpolkitagent")
        self.assertEqual(subprocess.run([str(helper), "status"], env=env, capture_output=True, text=True, timeout=10).stdout.strip(), "phone")
        dropin = (overlay / "etc/systemd/user/hyprpolkitagent.service.d/obuntu.conf").read_text()
        self.assertIn("ExecCondition=/usr/local/bin/obuntu-polkit-desk fallback-needed", dropin)
        conf = (overlay / "usr/share/obuntu/hypr/hyprland.conf").read_text()
        self.assertNotRegex(conf, r"(?m)^exec-once *= *.*hyprpolkitagent", "the shell is the agent; the unit is only the fallback")
        qml = (overlay / "usr/share/obuntu/quickshell/overlays/PolkitPrompt.qml").read_text()
        for need in ("import Quickshell.Services.Polkit", "polkit-desk-off", "polkit-shell.pid", 'field.text = ""'):
            self.assertIn(need, qml)
        qs = overlay / "usr/share/obuntu/quickshell"
        self.assertIn("PolkitPrompt {", (qs / "shell.qml").read_text() + (qs / "Late.qml").read_text())

    def test_shell_agent_registered_needs_a_live_quickshell_pid(self):
        state = pathlib.Path(tempfile.mkdtemp())
        self.assertFalse(polkit_agent.shell_agent_registered(state))
        (state / "polkit-shell.pid").write_text("%d\n" % os.getpid())        # this test process is python, not quickshell
        self.assertFalse(polkit_agent.shell_agent_registered(state))
        (state / "polkit-shell.pid").write_text("garbage")
        self.assertFalse(polkit_agent.shell_agent_registered(state))

    def test_unit_and_launcher_files(self):
        lib = pathlib.Path(__file__).resolve().parents[1]
        root = lib.parents[3]
        unit = (root / "etc/systemd/user/obuntu-polkit-agent.service").read_text()
        for need in ("ExecCondition=/usr/local/bin/obuntu-polkit-agent allowed", "ExecStart=/usr/local/bin/obuntu-polkit-agent run",
                     "ExecStopPost=-/usr/local/bin/obuntu-polkit-agent restore", "LimitCORE=0", "UMask=0077", "ProtectSystem=strict"):
            self.assertIn(need, unit)
        self.assertNotIn("NoNewPrivileges=yes", unit, "the setuid polkit helper must still be able to run")
        self.assertNotIn("0.0.0.0", unit)
        binp = root / "usr/local/bin/obuntu-polkit-agent"
        self.assertTrue(os.access(binp, os.X_OK))
        self.assertTrue(binp.read_text().startswith("#!/usr/bin/env python3"))
        ask = (root / "usr/local/lib/obuntu/sh/askpass").read_text()
        self.assertIn("obuntu-polkit-agent phone-ready", ask)
        self.assertIn("exec zenity --password", ask, "the plain desk prompt is still the fallback")
        out = subprocess.run(["sh", "-n", str(root / "usr/local/lib/obuntu/sh/askpass")], capture_output=True)
        self.assertEqual(out.returncode, 0)

    def test_polkit_dbus_registration_signatures_use_string_object_path(self):
        """polkitd's RegisterAuthenticationAgent takes ((sa{sv})ss) and UnregisterAuthenticationAgent takes ((sa{sv})s)."""
        src = pathlib.Path(polkit_agent.__file__).read_text()
        self.assertIn('GLib.Variant("((sa{sv})ss)"', src)
        self.assertIn('GLib.Variant("((sa{sv})s)"', src)
        self.assertNotIn('GLib.Variant("((sa{sv})so)"', src)
        self.assertNotIn('GLib.Variant("((sa{sv})o)"', src)

    def test_apparmor_profile_exists_is_wired_and_parses(self):
        lib = pathlib.Path(__file__).resolve().parents[1]
        overlay = lib.parents[3]
        repo = overlay.parent
        prof = overlay / "etc/apparmor.d/obuntu.polkit-agent"
        self.assertTrue(prof.is_file(), f"missing {prof}")
        text = prof.read_text()
        self.assertIn("profile obuntu-polkit-agent /usr/local/bin/obuntu-polkit-agent", text)
        self.assertNotRegex(text, r"(?m)^profile .*complain", "obuntu-confine manages complain/enforce via force-complain symlinks")
        for need in ("deny network inet,", "deny network inet6,", "deny ptrace (trace),",
                     "include <abstractions/obuntu-decoder-secrets>", "peer=(name=org.freedesktop.PolicyKit1)",
                     "peer=(name=org.freedesktop.login1)", "@{run}/polkit/agent-helper.socket rw,",
                     "/usr/lib/polkit-1/polkit-agent-helper-1 PUx,"):
            self.assertIn(need, text)
        confine = (overlay / "usr/local/lib/obuntu/sh/obuntu-confine").read_text()
        self.assertIn("obuntu.polkit-agent", confine)
        debs = (repo / "scripts/build-obuntu-debs.sh").read_text()
        self.assertIn('"etc/apparmor.d/obuntu.polkit-agent"', debs)
        if shutil.which("apparmor_parser"):
            r = subprocess.run(["apparmor_parser", "-Q", "-K", "--skip-cache",
                                "-I", str(overlay / "etc/apparmor.d"), "-I", "/etc/apparmor.d", str(prof)],
                               capture_output=True, text=True)
            self.assertEqual(r.returncode, 0, r.stderr)


# --------------------------------------------------------------------------- sudo -A

class Askpass(unittest.TestCase):
    def run_ask(self, rig, desk, *, locked=False):
        r, w = os.pipe()
        self.addCleanup(lambda: [os.close(x) for x in (r,) if True])
        client = BusClient(rig.sock)
        client.connect()
        s = rig.env.state
        rc: list = []
        t = threading.Thread(target=lambda: (rc.append(polkit_agent.askpass("[sudo] password for tester:", desk=desk, client=client, out_fd=w,
                                                                           locked=lambda: s["locked"],
                                                                           locked_ok=lambda: core.locked_prompts_allowed(s["prefs"], lambda: s["locked_policy"]),
                                                                           enc_key=rig.env.app.enc_key, program="some-gui via sudo")), os.close(w)), daemon=True)
        t.start()
        self.addCleanup(t.join, 3)
        return r, t, rc

    def test_phone_password_goes_to_sudo_on_stdout_and_the_desk_prompt_is_cancelled(self):
        rig = Rig(self)
        desk = FakeDesk()
        r, t, rc = self.run_ask(rig, desk)
        card = rig.card()
        self.assertEqual((card["kind"], card["action_id"], card["program"]), ("system-auth", "org.obuntu.sudo", "some-gui via sudo"))
        st, res = rig.phone_pw(card, USER_PW)
        t.join(5)
        self.assertEqual((st, rc), (200, [0]))
        self.assertEqual(os.read(r, 100), USER_PW.encode() + b"\n")
        self.assertTrue(desk.cancelled.is_set())

    def test_desk_password_and_cancel_and_no_phone(self):
        rig = Rig(self)
        desk = FakeDesk([USER_PW.encode()])
        r, t, rc = self.run_ask(rig, desk)
        t.join(5)
        self.assertEqual((rc, os.read(r, 100)), ([0], USER_PW.encode() + b"\n"))
        self.assertTrue(until(lambda: rig.bus.cur is None, 3))
        rig2 = Rig(self, phone_on=False)
        desk2 = FakeDesk([None])
        r2, t2, rc2 = self.run_ask(rig2, desk2)
        t2.join(5)
        self.assertEqual(rc2, [1], "cancelled by the person: exit 1, no second prompt")
        rig3 = Rig(self, phone_on=False)
        r3, t3, rc3 = self.run_ask(rig3, FakeDesk([USER_PW.encode()]))
        t3.join(5)
        self.assertEqual((rc3, os.read(r3, 100)), ([0], USER_PW.encode() + b"\n"), "phone prompts off: the plain desk prompt, as before")

    def test_works_while_locked_and_follows_the_switch(self):
        rig = Rig(self)
        rig.env.state["locked"] = True
        desk = FakeDesk()
        r, t, rc = self.run_ask(rig, desk)
        card = rig.card()
        self.assertIsNotNone(card, "sudo's prompt reaches the phone while locked")
        self.assertEqual(rig.phone_pw(card, USER_PW)[0], 200)
        t.join(5)
        self.assertEqual(rc, [0])
        rig2 = Rig(self)
        rig2.env.state.update(locked=True)
        rig2.env.state["prefs"]["allow_while_locked"] = False
        desk2 = FakeDesk([USER_PW.encode()])
        r2, t2, rc2 = self.run_ask(rig2, desk2)
        t2.join(5)
        self.assertEqual(rc2, [0])
        self.assertIsNone(rig2.bus.public(rig2.env.devices.get(rig2.dev["id"])), "switched off: never offered while locked")

    def test_askpass_script_exit_codes(self):
        d = pathlib.Path(tempfile.mkdtemp()); self.addCleanup(shutil.rmtree, d, True)
        for name, body in (("obuntu-polkit-agent", '#!/bin/sh\ncase "$1" in phone-ready) exit "${READY:-0}";; askpass) echo "$PW"; exit "${RC:-0}";; esac\n'),
                           ("zenity", '#!/bin/sh\necho desk-zenity\n')):
            (d / name).write_text(body); (d / name).chmod(0o755)
        script = pathlib.Path(__file__).resolve().parents[1] / "sh" / "askpass"

        def run(**env):
            return subprocess.run(["sh", str(script), "Password?"], capture_output=True, text=True, env={"PATH": f"{d}:/usr/bin:/bin", **env})
        r = run(PW="from-phone-or-desk")
        self.assertEqual((r.returncode, r.stdout.strip()), (0, "from-phone-or-desk"))
        r = run(RC="1", PW="")
        self.assertEqual((r.returncode, "desk-zenity" in r.stdout), (1, False), "cancelled: not asked a second time")
        r = run(READY="1")
        self.assertEqual(r.stdout.strip(), "desk-zenity", "phone prompts off: the plain desk prompt")
        r = run(RC="3", PW="")
        self.assertEqual(r.stdout.strip(), "desk-zenity", "agent unavailable: falls back to the desk prompt")


# --------------------------------------------------------------------------- USB device authorization

class UsbPrompt(unittest.TestCase):
    RULE = 'allow id 046d:c31c serial "000012345678" name "USB Keyboard <b>x</b>" hash "abc" via-port "1-4" with-interface { 03:01:01 03:00:00 }'

    def dev(self, **kw):
        d = permission.parse_usb_rule(self.RULE)
        d.update(kw)
        return d

    def prompt(self, rig, *, timeout=5.0, desk=None, locked=None):
        desk = desk or FakeDesk()
        s = rig.env.state
        client = BusClient(rig.sock)
        client.connect()
        box: list = []
        t = threading.Thread(target=lambda: box.append(permission.usb_prompt(
            self.dev(), timeout=timeout, desk=desk, client=client, locked=lambda: s["locked"],
            locked_ok=lambda: core.locked_prompts_allowed(s["prefs"], lambda: s["locked_policy"]))), daemon=True)
        t.start()
        self.addCleanup(t.join, 3)
        return desk, t, box

    def test_rule_parsing_and_the_card(self):
        d = self.dev()
        self.assertEqual((d["id"], d["serial"], d["via-port"], d["with-interface"]), ("046d:c31c", "000012345678", "1-4", ["03:01:01", "03:00:00"]))
        card, title, text = permission.usb_card(d, "I" * 16, 30)
        self.assertEqual((card["kind"], card["allow_label"], card["deny_label"]), ("usb-auth", "Allow", "Block"))
        self.assertIn("keyboard", card["warn"], "a device claiming to be a keyboard gets a plain warning")
        vals = {x["label"]: x["value"] for x in card["details"]}
        self.assertEqual(vals["Serial"], "...5678", "serial numbers are shown masked")
        self.assertEqual(vals["ID"], "046d:c31c")
        self.assertIn("keyboard", text)
        mouse, *_ = permission.usb_card({"id": "1:2", "name": "Mass storage\x00\x1b[31m", "with-interface": ["08:06:50"]}, "J" * 16, 30)
        self.assertEqual(mouse["warn"], "")
        self.assertNotIn("\x1b", json.dumps(mouse))

    def test_phone_allows(self):
        rig = Rig(self)
        desk, t, box = self.prompt(rig)
        card = rig.card()
        self.assertEqual(card["kind"], "usb-auth")
        self.assertTrue(desk.shown.wait(5), "desk and phone at once")
        st, res = rig.bus.answer(card["id"], {"seen": card["seen"], "decision": "approve"}, rig.dev)
        t.join(5)
        self.assertEqual((st, box), (200, [True]))
        self.assertTrue(desk.cancelled.is_set())

    def test_phone_blocks(self):
        rig = Rig(self)
        desk, t, box = self.prompt(rig)
        card = rig.card()
        self.assertEqual(rig.bus.answer(card["id"], {"seen": card["seen"], "decision": "deny"}, rig.dev)[0], 200)
        t.join(5)
        self.assertEqual(box, [False])

    def test_desk_allows_and_blocks_and_the_phone_card_goes(self):
        rig = Rig(self)
        desk, t, box = self.prompt(rig, desk=FakeDesk([True]))
        t.join(5)
        self.assertEqual(box, [True])
        self.assertTrue(until(lambda: rig.bus.cur is None, 3))
        rig2 = Rig(self)
        desk2, t2, box2 = self.prompt(rig2, desk=FakeDesk([False]))
        t2.join(5)
        self.assertEqual(box2, [False])

    def test_nobody_answers_means_block(self):
        rig = Rig(self)
        desk, t, box = self.prompt(rig, timeout=0.6)
        t.join(5)
        self.assertEqual(box, [False])
        self.assertTrue(desk.cancelled.is_set())
        self.assertTrue(until(lambda: rig.bus.cur is None, 3))

    def test_no_phone_and_no_desk_never_allows(self):
        rig = Rig(self, phone_on=False)
        desk = FakeDesk()
        desk.confirm = lambda *a, **k: (_ for _ in ()).throw(permission.DeskUnavailable())
        d, t, box = self.prompt(rig, desk=desk)
        t.join(5)
        self.assertEqual(box, [False])

    def test_works_while_locked_unless_switched_off(self):
        rig = Rig(self)
        rig.env.state["locked"] = True
        desk, t, box = self.prompt(rig)
        card = rig.card()
        self.assertIsNotNone(card, "USB prompts reach the phone while the screen is locked")
        self.assertFalse(desk.shown.wait(0.3))
        self.assertEqual(rig.bus.answer(card["id"], {"seen": card["seen"], "decision": "approve"}, rig.dev)[0], 200)
        t.join(5)
        self.assertEqual(box, [True])
        rig2 = Rig(self)
        rig2.env.state.update(locked=True)
        rig2.env.state["prefs"]["allow_while_locked"] = False
        desk2, t2, box2 = self.prompt(rig2, timeout=0.8)
        t2.join(5)
        self.assertEqual(box2, [False], "locked, switched off, nobody at the desk: blocked")
        self.assertIsNone(rig2.bus.public(rig2.env.devices.get(rig2.dev["id"])))

    def test_cli_usb_prompt_exit_codes_and_usbguard_apply(self):
        cli = importlib.machinery.SourceFileLoader("obuntu_phone_cli3", str(BIN)).load_module()
        seen: list = []

        def fake(dev, timeout=30.0, **kw):
            seen.append((dev, timeout))
            return dev.get("id") == "1111:2222"
        ran: list = []
        with mock.patch.object(permission, "usb_prompt", fake), mock.patch("shutil.which", lambda n: "/usr/bin/usbguard" if n == "usbguard" else None), \
             mock.patch.object(subprocess, "run", lambda argv, **k: ran.append(argv) or subprocess.CompletedProcess(argv, 0)):
            def run(*a):
                o = io.StringIO()
                with redirect_stdout(o), redirect_stderr(io.StringIO()):
                    return cli.main(["obuntu-phone", "usb-prompt", *a]), o.getvalue()
            self.assertEqual(run("--id", "1111:2222", "--name", "Stick", "--interface", "08:06:50", "--timeout", "10")[0], 0, "allow = exit 0")
            self.assertEqual(seen[0][0]["with-interface"], ["08:06:50"])
            self.assertEqual(seen[0][1], 10.0)
            rc, out = run("--rule", self.RULE, "--json")
            self.assertEqual((rc, json.loads(out)), (1, {"decision": "block"}), "block = exit 1")
            self.assertEqual(seen[1][0]["via-port"], "1-4")
            rc, _ = run("--id", "1111:2222", "--apply", "--device-id", "7")
            self.assertEqual((rc, ran[-1]), (0, ["usbguard", "allow-device", "7"]))
            rc, _ = run("--id", "9:9", "--apply", "--device-id", "8")
            self.assertEqual((rc, ran[-1]), (1, ["usbguard", "block-device", "8"]))
            rc, _ = run("--bogus")
            self.assertEqual(rc, 2)
            rc, _ = run("--timeout", "abc")
            self.assertEqual(rc, 2)


# --------------------------------------------------------------------------- the bus itself, and the phone's web API on top of it

class BusRules(unittest.TestCase):
    def test_socket_is_private_and_requests_are_validated(self):
        rig = Rig(self)
        self.assertEqual(oct(rig.sock.stat().st_mode & 0o777), oct(0o600))
        c = BusClient(rig.sock); c.connect()
        self.addCleanup(c.close)
        for bad in ({"kind": "root-shell", "id": "A" * 16}, {"kind": "system-auth", "id": "short"}, {"kind": "system-auth", "id": "../../etc/passwd/x"}):
            self.assertFalse(c.post(bad)[0], bad)
        self.assertTrue(c.post({"kind": "os-permission", "id": "B" * 16, "summary": "S" * 999, "details": [{"label": "L" * 99, "value": "V" * 300}] * 12})[0])
        card = rig.card()
        self.assertEqual(len(card["summary"]), 160)
        self.assertEqual(len(card["details"]), 8)
        self.assertEqual(len(card["details"][0]["value"]), 120)
        c2 = BusClient(rig.sock); c2.connect()
        self.addCleanup(c2.close)
        self.assertEqual(c2.post({"kind": "usb-auth", "id": "C" * 16}), (False, "busy"), "one prompt at a time")
        c.withdraw()
        self.assertTrue(until(lambda: rig.bus.cur is None))
        self.assertTrue(c2.post({"kind": "usb-auth", "id": "C" * 16})[0])
        c2.close()
        self.assertTrue(until(lambda: rig.bus.cur is None), "closing the connection withdraws the card")

    def test_cards_expire(self):
        t = [1000.0]
        env = Env(self)
        bus = cards.PermissionBus(clock=lambda: t[0], notifier=lambda a, b: None, audit=lambda r: None)
        sent: list = []

        class Conn:
            def send(self, m):
                sent.append(m)
                return True
        conn = Conn()
        self.assertTrue(bus.post(conn, {"kind": "os-permission", "id": "E" * 16, "summary": "s", "deadline": 1030.0})[0])
        dev = {"id": "d" * 16, "name": "p", "allow_polkit": True}
        self.assertIsNotNone(bus.public(dev))
        self.assertIsNone(bus.public({"id": "x", "name": "n", "allow_polkit": False}), "only phones with the switch on see it")
        t[0] = 1031.0
        self.assertIsNone(bus.public(dev))
        self.assertEqual(sent, [{"event": "expired"}])
        self.assertEqual(bus.owns("E" * 16), False)

    def test_each_unix_peer_must_be_this_user(self):
        rig = Rig(self)
        with mock.patch("os.getuid", lambda: os.geteuid() + 12345):
            c = BusClient(rig.sock)
            c.connect()
            self.assertFalse(c.post({"kind": "usb-auth", "id": "F" * 16}, wait=1.0)[0], "another account's process gets nothing")
            c.close()

    def test_phone_api_shows_the_card_and_limits_password_tries(self):
        rig = Rig(self)
        c = BusClient(rig.sock); c.connect()
        self.addCleanup(c.close)
        bound = core.bind_id("n1", ACTION, "ck")
        self.assertTrue(c.post({"kind": "system-auth", "id": bound, "summary": "Install", "action_id": ACTION, "program": "installer", "account": "tester",
                                "deadline": time.time() + 30})[0])
        card = rig.ph.card()
        self.assertEqual((card["kind"], card["id"], card["program"], card["account"]), ("system-auth", bound, "installer", "tester"))
        self.assertNotIn("cookie", json.dumps(card))
        self.assertEqual(rig.ph.answer(card, "approve")[0], 400)
        codes = []
        replies = []

        def fake_agent():
            while len(replies) < 3:
                m = c.ev.get(timeout=5)
                if m.get("event") == "password":
                    replies.append(m)
                    c.result(False, "Wrong password, try again.")
        threading.Thread(target=fake_agent, daemon=True).start()
        for _ in range(4):
            codes.append(rig.ph.send_password(card, "guess")[0])
        self.assertEqual(codes, [403, 403, 403, 429], "three tries a minute per phone")
        # a phone that is not switched on sees no card at all
        rig.env.devices.set_polkit(False)
        rig.env.app._gate = (0.0, False, "")
        self.assertIsNone(rig.ph.card())

    def test_the_web_app_draws_the_os_cards(self):
        js = (WEB / "app.js").read_text()
        for need in ("system-auth", "usb-auth", "os-permission", "Authenticate", "Cancel", "c.program", "c.action_id", "c.account", "type = 'password'"):
            self.assertIn(need, js)
        self.assertNotRegex(js, r"innerHTML|outerHTML|insertAdjacentHTML|eval\(|localStorage")


class NodeInterop(unittest.TestCase):
    """The web app's own WebCrypto code against the real server: pairing with the laptop password, a system-auth card and a usb-auth card."""

    def start(self):
        env = Env(self)
        cert = core.ensure_cert(env.app.identity, ["127.0.0.1"], env.cfg / "server-cert.pem")
        lis = server.Listener("127.0.0.1", 0, env.app, server.tls_context(cert, env.cfg / "identity.pem"))
        threading.Thread(target=lis.serve_forever, kwargs={"poll_interval": 0.1}, daemon=True).start()
        self.addCleanup(lambda: (lis.shutdown(), lis.server_close()))
        return env, f"https://127.0.0.1:{lis.server_address[1]}"

    def drive(self, env, base, mode, extra_env=None):
        tok, _ = core.new_pairing(env.run)
        qr = f"{base}/pair#t={tok}&k={core.fingerprint(env.app.id_pub)}"
        env.app.pair_global.state.clear()
        r = subprocess.run(["node", str(pathlib.Path(__file__).with_name("interop_driver.js")), str(WEB), base, qr, mode], capture_output=True, text=True, timeout=60,
                           env={**os.environ, "NODE_TLS_REJECT_UNAUTHORIZED": "0", "NODE_NO_WARNINGS": "1", **(extra_env or {})})
        self.assertNotIn(USER_PW, r.stdout + r.stderr)
        return json.loads(r.stdout.strip().splitlines()[-1])

    @unittest.skipUnless(shutil.which("node"), "node not installed")
    def test_pairing_needs_the_laptop_password_in_node(self):
        env, base = self.start()
        out = self.drive(env, base, "approve", {"OBUNTU_STANDIN_LOGIN_PASSWORD": "definitely-wrong"})
        self.assertIn("error", out)
        self.assertIn("password", out["error"].lower())
        self.assertEqual(env.devices.list(), [])
        out = self.drive(env, base, "approve")
        self.assertEqual(len(env.devices.list()), 1)
        self.assertNotIn("error", out)

    @unittest.skipUnless(shutil.which("node"), "node not installed")
    def test_system_auth_and_usb_cards_round_trip_through_webcrypto(self):
        env, base = self.start()
        orig_add = core.Devices.add

        def add(self_, *a, **k):
            d = orig_add(self_, *a, **k)
            if d:
                self_.set_polkit(True, d["id"])
            return d
        got: dict = {}
        bound = core.bind_id("nonce-1234567890", ACTION, "cookie-xyz")

        class Conn:                                   # the polkit agent's end: opens the phone's ciphertext with the bound id, tells the verdict
            def send(self_, m):
                if m.get("event") == "password":
                    pw = core.decrypt_password(env.app.enc_key, core.unb64u(m["ct"]), bound)
                    got["pw"] = bytes(pw) if pw else None
                    threading.Thread(target=lambda: env.app.bus.verdict(self_, pw is not None and bytes(got["pw"]) == USER_PW.encode()), daemon=True).start()
                if m.get("event") == "decision":
                    got["decision"] = m["decision"]
                return True
        pending: dict = {}

        def add(self_, *a, **k):                      # a phone pairs: it is switched on, and the requester's prompt is waiting for it
            d = orig_add(self_, *a, **k)
            if d:
                self_.set_polkit(True, d["id"])
                if pending:
                    got["posted"] = env.app.bus.post(pending["conn"], pending["card"])
            return d
        conn, conn2 = Conn(), Conn()
        with mock.patch.object(core.Devices, "add", add):
            pending.update(conn=conn, card={"kind": "system-auth", "id": bound, "summary": "Install software", "action_id": ACTION, "program": "installer",
                                            "account": "tester", "deadline": time.time() + 60})
            out = self.drive(env, base, f"password:{USER_PW}")
            self.assertTrue(got["posted"][0], got["posted"])
            self.assertEqual((out["status"], out["card"]["kind"]), (200, "system-auth"), out)
            self.assertEqual(got["pw"], USER_PW.encode(), "WebCrypto's ciphertext, bound to the card id, opened with Python's key")
            env.app.bus.withdraw(conn)
            pending.update(conn=conn2, card={"kind": "usb-auth", "id": core.bind_id("u", "usb", "1"), "summary": "A USB device wants access",
                                             "details": [{"label": "ID", "value": "046d:c31c"}], "deadline": time.time() + 60})
            out = self.drive(env, base, "approve")
            self.assertEqual((out["status"], out["card"]["kind"], out["data"]["decision"]), (200, "usb-auth", "approve"), out)
            self.assertEqual(got["decision"], "approve")


class CliPolkit(unittest.TestCase):
    def test_polkit_on_off_status_and_ca_qr(self):
        env = Env(self)
        cli = importlib.machinery.SourceFileLoader("obuntu_phone_cli4", str(BIN)).load_module()
        calls: list = []
        with mock.patch.dict(os.environ, {"OBUNTU_PHONE_NO_SYSTEMD": "0"}), mock.patch.object(core, "config_dir", lambda: env.cfg), \
             mock.patch.object(core, "run_dir", lambda: env.run), mock.patch.object(core, "policy_allows", lambda: (True, "")), \
             mock.patch.object(core, "list_interfaces", lambda runner=None: [{"name": "wlan0", "kind": "lan", "addrs": ["192.168.1.5"]}]), \
             mock.patch.object(cli, "_systemctl", lambda *a: calls.append(a) or 0), mock.patch.object(core, "qr_matrix", lambda t, r=None: [[1, 0], [0, 1]]):
            def run(*a):
                o, e = io.StringIO(), io.StringIO()
                with redirect_stdout(o), redirect_stderr(e):
                    rc = cli.main(["obuntu-phone", *a])
                return rc, o.getvalue(), e.getvalue()
            core.save_config({"enabled": True, "interfaces": ["wlan0"], "port": 47800})
            self.assertEqual(run("polkit", "on")[0], 1, "no phone paired yet")
            d1 = env.devices.add("Pixel", core.pub_raw(core.ec.generate_private_key(core.ec.SECP256R1())))
            d2 = env.devices.add("iPhone", core.pub_raw(core.ec.generate_private_key(core.ec.SECP256R1())))
            s = json.loads(run("status", "--json")[1])
            self.assertEqual((s["polkit_enabled"], s["polkit_allowed"], s["allow_while_locked"], s["pair_user"]), (False, True, True, core.login_user()))
            self.assertEqual(run("polkit", "on", "Pixel")[0], 0)
            self.assertIn(("enable", "--now", "obuntu-polkit-agent.service"), calls)
            s = json.loads(run("status", "--json")[1])
            self.assertTrue(s["polkit_enabled"])
            self.assertEqual({d["name"]: d["allow_polkit"] for d in s["devices"]}, {"Pixel": True, "iPhone": False})
            self.assertEqual(run("polkit", "off", "Pixel")[0], 0)
            self.assertIn(("disable", "--now", "obuntu-polkit-agent.service"), calls, "the desk's own agent comes back when no phone is left on")
            self.assertEqual(run("polkit", "on")[0], 0)
            self.assertEqual([d["allow_polkit"] for d in json.loads(run("devices", "--json")[1])], [True, True])
            self.assertEqual(run("polkit", "off", "nobody")[0], 1)
            self.assertEqual(run("polkit", "sideways")[0], 2)
            with mock.patch.object(core, "policy_allows_polkit", lambda c=None: (False, "turned off by your organisation")):
                rc, _, err = run("polkit", "on")
                self.assertEqual(rc, 2)
                self.assertIn("organisation", err)
                s = json.loads(run("status", "--json")[1])
                self.assertFalse(s["polkit_allowed"])
            # the certificate pieces of status
            self.assertEqual(run("ca-qr")[0], 3, "nothing to show until the service listens")
            server.write_status([{"iface": "wlan0", "url": "https://192.168.1.5:47800", "trusted": "local-ca"}], "FP",
                                [{"iface": "wlan0", "url": "http://192.168.1.5:47801/setup"}])
            s = json.loads(run("status", "--json")[1])
            self.assertEqual((s["tls_mode"], s["ca_setup_url"]), ("local-ca", "http://192.168.1.5:47801/setup"))
            rc, out, _ = run("ca-qr", "--json")
            self.assertEqual((rc, json.loads(out)["url"], json.loads(out)["qr"]), (0, "http://192.168.1.5:47801/setup", [[1, 0], [0, 1]]))
            server.write_status([{"iface": "tailscale0", "url": "https://laptop.tail1234.ts.net:47800", "trusted": "tailscale"},
                                 {"iface": "wlan0", "url": "https://192.168.1.5:47800", "trusted": "local-ca"}], "FP")
            s = json.loads(run("status", "--json")[1])
            self.assertEqual(s["tls_mode"], "tailscale")
            self.assertEqual(s["ca_setup_url"], "http://laptop.tail1234.ts.net:47801/setup", "derived from the primary address when the service did not publish one")
            rc, out, _ = run("pair", "--json")
            j = json.loads(out)
            self.assertEqual((rc, j["trusted"], j["user"], j["needs_password"]), (0, "tailscale", core.login_user(), True))
            self.assertTrue(j["url"].startswith("https://laptop.tail1234.ts.net:47800/pair#t="))


if __name__ == "__main__":
    unittest.main()
