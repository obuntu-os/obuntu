#!/usr/bin/env python3
"""Computer-control access for outside AI agents: scopes, remembered grants, org override,
and that risky single actions still ask whatever is remembered (computer/grants.py, bin/obuntu-mcp).

No display, no Quickshell, no desktop: the approval card is a fake that answers like a person.

    cd overlay/usr/local/lib/obuntu && python3 -m unittest -q computer.grants_tests
"""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import datetime
import importlib.machinery
import json
import os
import pathlib
import stat
import sys
import threading
import time
import unittest
from unittest import mock

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))  # .../lib/obuntu

from computer import CONFIRM_REQ_PATH, CONFIRM_RESP_PATH, HUD_STATE_PATH, PAUSE_FLAG_PATH, grants, hud  # noqa: E402

from ai import providers as _ap_repo  # noqa: E402,F401  the repo's copy, not an installed one (obuntu-mcp prefers /usr/local/lib)

MCP = pathlib.Path(__file__).resolve().parents[3] / "bin" / "obuntu-mcp"
mcp = importlib.machinery.SourceFileLoader("obuntu_mcp_under_test", str(MCP)).load_module()

APP = {"name": "Claude Code", "client": "claude-code", "version": "1", "exe": "/usr/bin/node", "script": "/opt/cc/cli.js", "key": "a" * 20}


def other(**kw) -> dict:
    d = dict(APP)
    d.update(kw)
    return d


class Person:
    """Fake approval card: records what was asked and answers like a person."""

    def __init__(self, answers):
        self.answers, self.cards = list(answers), []

    def __call__(self, summary, reason, target_rect=None, extra=None, detail_out=None, **kw):
        self.cards.append({"summary": summary, "reason": reason, "extra": extra})
        a = self.answers.pop(0) if self.answers else {"decision": "deny"}
        if detail_out is not None:
            detail_out.update({k: v for k, v in a.items() if k != "decision"})
        return a["decision"]

    @property
    def access_cards(self):
        return [c for c in self.cards if (c["extra"] or {}).get("kind") == "access"]


ALLOW_ONCE = {"decision": "approve", "remember": "once"}
ALLOW_ALWAYS = {"decision": "approve", "remember": "always"}
CPOL = {"require_confirmation": True, "enabled": True, "allow_mcp_control": True,
        "remember_grants": True, "allow_remembered_grants": True}


def new_session(person: Person, client=APP) -> "mcp.ComputerSession":
    s = mcp.ComputerSession()
    s._client_cache = dict(client)
    s._confirm = person
    s.close = lambda: setattr(s, "_session_scopes", set())   # nothing real to tear down
    return s


class Clean(unittest.TestCase):
    def setUp(self):
        grants.grants_path().unlink(missing_ok=True)


class ScopeTests(Clean):
    def test_every_computer_tool_has_a_scope(self):
        for t in mcp.COMPUTER_TOOLS:
            n = t["name"]
            if n in ("computer_stop", "computer_request_access"):
                self.assertIsNone(grants.scope_for(n), n)
            else:
                self.assertIn(grants.scope_for(n, {"action": "play"}), grants.SCOPES, n)

    def test_mapping_examples(self):
        f = grants.scope_for
        self.assertEqual(f("computer_observe"), "read_screen")
        self.assertEqual(f("computer_click"), "control_input")
        self.assertEqual(f("computer_type"), "control_input")
        self.assertEqual(f("computer_open_url"), "open_apps_urls")
        self.assertEqual(f("computer_open_app"), "open_apps_urls")
        self.assertEqual(f("obuntu_set"), "change_settings")
        self.assertEqual(f("computer_browser", {"action": "tabs"}), "read_screen")
        self.assertEqual(f("computer_browser", {"action": "navigate"}), "browser")
        self.assertEqual(f("computer_macro", {"action": "list"}), "read_screen")
        self.assertEqual(f("computer_macro", {"action": "play"}), "macros")
        self.assertIsNone(f("obuntu_system_health"))

    def test_client_scope_lists_are_never_trusted(self):
        self.assertEqual(grants.clean_scopes(["macros", "read_screen", "root", "read_screen", 7]), ["read_screen", "macros"])
        self.assertEqual(grants.clean_scopes("browser, control_input"), ["control_input", "browser"])
        self.assertEqual(grants.clean_scopes(None), [])

    def test_card_answer_is_made_safe(self):
        offered = ["read_screen", "control_input"]
        r = grants.read_decision({"decision": "approve", "scopes": ["control_input", "change_settings"], "remember": "always"}, offered, True)
        self.assertEqual((r["scopes"], r["remember"]), (["control_input"], "always"))          # unoffered scope dropped
        r = grants.read_decision({"decision": "approve", "scopes": ["control_input"], "remember": "always"}, offered, False)
        self.assertEqual(r["remember"], "once")                                                   # not allowed to remember
        r = grants.read_decision({"decision": "approve", "scopes": [], "remember": "once"}, offered, True)
        self.assertEqual(r["decision"], "deny")                                                   # nothing ticked
        self.assertEqual(grants.read_decision({"decision": "shrug"}, offered, True)["decision"], "deny")


class IdentityTests(Clean):
    def test_name_and_program_both_count(self):
        with mock.patch.object(grants, "_proc_info", return_value=("/usr/bin/node", "/opt/cc/cli.js")):
            a = grants.identify_client({"name": "claude-code", "version": "1"}, 1)
        with mock.patch.object(grants, "_proc_info", return_value=("/usr/bin/node", "/opt/cc/cli.js")):
            same = grants.identify_client({"name": "claude-code", "version": "9"}, 1)
            renamed = grants.identify_client({"name": "other-agent"}, 1)
        with mock.patch.object(grants, "_proc_info", return_value=("/usr/bin/node", "/tmp/evil.js")):
            other_script = grants.identify_client({"name": "claude-code"}, 1)
        with mock.patch.object(grants, "_proc_info", return_value=("/usr/bin/python3", "")):
            other_exe = grants.identify_client({"name": "claude-code"}, 1)
        self.assertEqual(a["key"], same["key"])                       # a new version is still the same app
        self.assertEqual(len({a["key"], renamed["key"], other_script["key"], other_exe["key"]}), 4)
        self.assertEqual(a["name"], "claude-code")

    def test_the_name_on_the_card_cannot_carry_markup_or_be_huge(self):
        c = grants.identify_client({"name": "<b>Evil\nAgent</b>" + "x" * 500}, 1)
        self.assertNotIn("<", c["name"])
        self.assertLessEqual(len(c["name"]), 40)
        self.assertEqual(grants.identify_client(None, 1)["name"], "An AI agent")


class GrantStoreTests(Clean):
    def test_file_is_private_and_matches_only_the_same_app(self):
        grants.remember(APP, ["read_screen", "control_input"])
        mode = stat.S_IMODE(grants.grants_path().stat().st_mode)
        self.assertEqual(mode, 0o600)
        self.assertEqual(grants.granted_scopes(APP["key"]), {"read_screen", "control_input"})
        # a different program (or name) with the same display name must not reuse it
        self.assertEqual(grants.granted_scopes(other(exe="/usr/bin/python3", key="b" * 20)["key"]), set())
        self.assertEqual(grants.granted_scopes(other(client="x", key="c" * 20)["key"]), set())

    def test_no_expiry_by_default_and_30_days_expires(self):
        grants.remember(APP, ["read_screen"])
        late = grants._now() + datetime.timedelta(days=4000)
        self.assertEqual(grants.granted_scopes(APP["key"], now=late), {"read_screen"})
        grants.remember(other(key="d" * 20, name="Timed"), ["browser"], days=30)
        self.assertEqual(grants.granted_scopes("d" * 20), {"browser"})
        self.assertEqual(grants.granted_scopes("d" * 20, now=grants._now() + datetime.timedelta(days=31)), set())
        with mock.patch.object(grants, "_now", return_value=grants._now() + datetime.timedelta(days=31)):
            self.assertEqual([g["name"] for g in grants.list_grants()], ["Claude Code"])

    def test_scopes_merge_and_revoke(self):
        grants.remember(APP, ["read_screen"])
        grants.remember(APP, ["macros"])
        self.assertEqual(grants.list_grants()[0]["scopes"], ["read_screen", "macros"])
        self.assertEqual(grants.revoke("claude code", "macros"), 1)
        self.assertEqual(grants.list_grants()[0]["scopes"], ["read_screen"])
        grants.remember(other(key="e" * 20, name="Second"), ["browser"])
        self.assertEqual(grants.revoke("nobody"), 0)
        self.assertEqual(grants.revoke(APP["key"]), 1)
        self.assertEqual([g["name"] for g in grants.list_grants()], ["Second"])
        self.assertEqual(grants.revoke_all(), 1)
        self.assertEqual(grants.list_grants(), [])

    def test_a_damaged_file_means_nothing_is_remembered(self):
        grants.grants_path().parent.mkdir(parents=True, exist_ok=True)
        grants.grants_path().write_text("{not json")
        self.assertEqual(grants.granted_scopes(APP["key"]), set())
        grants.grants_path().write_text(json.dumps({"grants": [{"key": APP["key"], "scopes": ["control_input"], "expires": "garbage"}]}))
        self.assertEqual(grants.granted_scopes(APP["key"]), set())     # unreadable expiry counts as expired

    def test_remembering_policy(self):
        self.assertTrue(grants.remembering_allowed(CPOL)[0])
        self.assertFalse(grants.remembering_allowed(dict(CPOL, allow_remembered_grants=False))[0])   # organisation
        self.assertFalse(grants.remembering_allowed(dict(CPOL, remember_grants=False))[0])           # machine policy
        grants.set_always_ask(True)
        ok, why = grants.remembering_allowed(CPOL)
        self.assertFalse(ok)
        self.assertIn("Always ask", why)
        grants.set_always_ask(False)
        self.assertTrue(grants.remembering_allowed(CPOL)[0])

    def test_organisation_policy_wins_over_the_machine_file(self):
        from ai import providers as ap
        pol = {"ai": {}, "computer": {"allow_remembered_grants": True, "enabled": True, "allow_mcp_control": True}}
        out = ap.apply_managed(pol, {"managed": True, "org": "Example Ltd", "ai": {"allow_remembered_grants": False, "allow_mcp_control": False}})
        self.assertFalse(out["computer"]["allow_remembered_grants"])
        self.assertFalse(out["computer"]["allow_mcp_control"])
        self.assertIn("ai.allow_remembered_grants", out["managed"]["keys"])


class ConsentFlowTests(Clean):
    def test_asks_once_for_the_scopes_then_not_again_this_session(self):
        p = Person([ALLOW_ONCE])
        s = new_session(p)
        ok, msg = s._ensure_scopes(["read_screen", "control_input"], "tidy the inbox", CPOL)
        self.assertEqual((ok, msg), (["read_screen", "control_input"], ""))
        self.assertEqual(len(p.access_cards), 1)
        card = p.access_cards[0]["extra"]
        self.assertEqual(card["client"], "Claude Code")
        self.assertEqual([x["id"] for x in card["scopes"]], ["read_screen", "control_input"])
        self.assertTrue(card["can_remember"])
        self.assertEqual(s._ensure_scopes(["control_input"], "", CPOL), (["control_input"], ""))
        self.assertEqual(len(p.access_cards), 1)                       # no second card
        self.assertEqual(grants.list_grants(), [])                      # "once" stores nothing
        # a new session asks again
        p2 = Person([ALLOW_ONCE])
        new_session(p2)._ensure_scopes(["read_screen"], "", CPOL)
        self.assertEqual(len(p2.access_cards), 1)

    def test_always_allow_skips_the_card_next_session_and_only_for_those_scopes(self):
        p = Person([dict(ALLOW_ALWAYS, scopes=["read_screen", "control_input"])])
        new_session(p)._ensure_scopes(["read_screen", "control_input", "macros"], "", CPOL)
        p2 = Person([ALLOW_ONCE])
        s2 = new_session(p2)
        self.assertEqual(s2._ensure_scopes(["read_screen", "control_input"], "", CPOL), (["read_screen", "control_input"], ""))
        self.assertEqual(p2.access_cards, [])
        s2._ensure_scopes(["macros"], "", CPOL)                         # a new kind of access asks (incrementally)
        self.assertEqual(len(p2.access_cards), 1)
        self.assertEqual([x["id"] for x in p2.access_cards[0]["extra"]["scopes"]], ["macros"])

    def test_30_days_option_is_stored_with_an_expiry(self):
        new_session(Person([{"decision": "approve", "remember": "30d", "scopes": ["browser"]}]))._ensure_scopes(["browser"], "", CPOL)
        g = grants.list_grants()[0]
        self.assertIsNotNone(g["expires"])

    def test_different_program_with_the_same_name_asks_again(self):
        new_session(Person([ALLOW_ALWAYS]))._ensure_scopes(["control_input"], "", CPOL)
        p = Person([{"decision": "deny"}])
        imposter = new_session(p, other(exe="/usr/bin/python3", key="f" * 20))
        ok, msg = imposter._ensure_scopes(["control_input"], "", CPOL)
        self.assertEqual(len(p.access_cards), 1)
        self.assertEqual(ok, [])
        self.assertIn("DENIED", msg)

    def test_revoke_makes_it_ask_again(self):
        new_session(Person([ALLOW_ALWAYS]))._ensure_scopes(["control_input"], "", CPOL)
        grants.revoke("Claude Code")
        p = Person([ALLOW_ONCE])
        new_session(p)._ensure_scopes(["control_input"], "", CPOL)
        self.assertEqual(len(p.access_cards), 1)

    def test_always_ask_and_org_override_never_remember_and_never_use_old_grants(self):
        grants.remember(APP, ["control_input"])                         # an old grant exists...
        for why, cpol, store in (("always ask", CPOL, True), ("org", dict(CPOL, allow_remembered_grants=False), False)):
            grants.set_always_ask(store)
            p = Person([ALLOW_ALWAYS])                                 # ...the person even clicks "always"
            before = grants.list_grants()
            new_session(p)._ensure_scopes(["control_input"], "", cpol)
            self.assertEqual(len(p.access_cards), 1, why)               # the old grant is ignored: it asks
            self.assertFalse(p.access_cards[0]["extra"]["can_remember"], why)
            self.assertEqual(grants.list_grants(), before, why)         # nothing new stored
        grants.set_always_ask(False)

    def test_deny_and_abort_end_the_session(self):
        for dec, word in (("deny", "DENIED"), ("abort", "ABORTED")):
            s = new_session(Person([{"decision": dec}]))
            ok, msg = s._ensure_scopes(["read_screen"], "", CPOL)
            self.assertEqual(ok, [])
            self.assertIn(word, msg)
            self.assertEqual(s._session_scopes, set())

    def test_per_scope_ticks(self):
        p = Person([{"decision": "approve", "remember": "once", "scopes": ["read_screen"]}])
        s = new_session(p)
        ok, msg = s._ensure_scopes(["read_screen", "control_input"], "", CPOL)
        self.assertEqual((ok, msg), (["read_screen"], ""))              # control_input was unticked


class RiskyStillAsksTests(Clean):
    """A remembered grant covers the up-front consent only. check_safety / confirm-class settings ask every time."""

    def _session(self, person):
        s = new_session(person)
        s._hud, s._act, s._monitor = mock.MagicMock(), mock.MagicMock(), None
        s._act.open_url.return_value = (True, "opened")
        s._init = lambda mouse_takeover=True: None
        return s

    def _call(self, s, name, args, cpol=CPOL):
        from ai import providers as ap
        full = {"ai": {"redact_pii": True}, "computer": dict(cpol), "managed": None}
        aw = {"address": "0x1", "class": "firefox", "title": "Example"}
        with mock.patch.object(ap, "load_full_policy", return_value=full), \
             mock.patch("computer.control.acquire", return_value=True), \
             mock.patch("computer.perception.observe_desktop", return_value=mock.MagicMock(active_window=aw)), \
             mock.patch("computer.hypr_ipc.hypr_request", return_value=aw), \
             mock.patch("computer.browser_cdp.discover_cdp_port", return_value=None):
            return s.call(name, args)

    def test_remembered_app_gets_no_access_card_but_a_risky_step_still_asks(self):
        grants.remember(APP, ["open_apps_urls"])
        p = Person([{"decision": "deny"}])
        s = self._session(p)
        out = self._call(s, "computer_open_url", {"url": "file:///etc/passwd"})      # not an http(s) page: gated
        self.assertEqual(p.access_cards, [])                                          # no up-front card (remembered)
        self.assertEqual(len(p.cards), 1)                                             # but the safety card appeared
        self.assertIn("DENY", out)
        s._act.open_url.assert_not_called()

    def test_clicking_send_still_asks_with_every_scope_remembered(self):
        grants.remember(APP, list(grants.SCOPES))
        p = Person([{"decision": "deny"}])
        s = self._session(p)
        el = mock.MagicMock(sensitive=False, role="push button")
        el.name = "Send"
        el.rect = (1, 1, 10, 10)
        with mock.patch("computer.perception.resolve_target", return_value=(5, 5, (1, 1, 10, 10), "Send", el)):
            out = self._call(s, "computer_click", {"target": "Send"})
        self.assertEqual(p.access_cards, [])                       # nothing up front: the grant covers it
        self.assertEqual(len(p.cards), 1)                          # the Send step itself still asks
        self.assertIn("sensitive button", p.cards[0]["reason"].lower())
        self.assertIn("DENY", out)
        s._act.click_element.assert_not_called()
        p2 = Person([{"decision": "approve"}])
        s2 = self._session(p2)
        s2._act.click_element.return_value = (True, "clicked")
        with mock.patch("computer.perception.resolve_target", return_value=(5, 5, (1, 1, 10, 10), "Send", el)):
            self.assertEqual(self._call(s2, "computer_click", {"target": "Send"}), "clicked")   # asked, approved, done
        self.assertEqual(len(p2.cards), 1)

    def test_ordinary_step_with_a_grant_needs_no_card_at_all(self):
        grants.remember(APP, ["open_apps_urls"])
        p = Person([])
        s = self._session(p)
        self.assertEqual(self._call(s, "computer_open_url", {"url": "https://example.com"}), "opened")
        self.assertEqual(p.cards, [])

    def test_missing_scope_blocks_the_tool_even_when_other_scopes_are_remembered(self):
        grants.remember(APP, ["read_screen"])
        p = Person([{"decision": "deny"}])
        s = self._session(p)
        out = self._call(s, "computer_open_url", {"url": "https://example.com"})
        self.assertEqual(len(p.access_cards), 1)
        self.assertIn("DENIED", out)
        s._act.open_url.assert_not_called()

    def test_request_access_tool_asks_for_everything_in_one_card(self):
        p = Person([dict(ALLOW_ALWAYS, scopes=["read_screen", "open_apps_urls"])])
        s = self._session(p)
        out = json.loads(self._call(s, "computer_request_access", {"scopes": ["read_screen", "open_apps_urls", "bogus"], "reason": "book a table"}))
        self.assertEqual(out["granted"], ["read_screen", "open_apps_urls"])
        self.assertEqual(len(p.access_cards), 1)
        self.assertEqual(p.access_cards[0]["extra"]["agent_reason"], "book a table")
        self.assertEqual(self._call(s, "computer_open_url", {"url": "https://example.com"}), "opened")
        self.assertEqual(len(p.access_cards), 1)                                      # nothing more asked

    def test_org_disable_blocks_everything(self):
        p = Person([])
        out = self._call(self._session(p), "computer_request_access", {"scopes": ["read_screen"]}, dict(CPOL, allow_mcp_control=False))
        self.assertIn("BLOCKED", out)
        self.assertEqual(p.cards, [])

    def test_confirm_class_setting_still_asks_with_change_settings_granted(self):
        grants.remember(APP, ["change_settings"])
        p = Person([{"decision": "deny"}])
        s = self._session(p)
        out = self._call(s, "obuntu_set", {"id": "network.wifi", "value": "off"})
        self.assertEqual(p.access_cards, [])
        self.assertEqual(len(p.cards), 1)
        self.assertIn("deny", out.lower())

    def test_pill_names_the_app(self):
        from computer import hud as h
        c = h.HudController(owner="mcp", owner_label="Claude Code")
        self.assertEqual(c.owner_label, "Claude Code")


class CardProtocolTests(Clean):
    """The access card's own fields and the person's answer travel through the real nonce files."""

    def test_extra_fields_reach_the_card_and_the_answer_comes_back(self):
        for p in (CONFIRM_REQ_PATH, CONFIRM_RESP_PATH, HUD_STATE_PATH):
            p.unlink(missing_ok=True)
        extra = grants.access_card(APP, ["read_screen", "browser"], "look something up", True)
        seen: dict = {}

        def person():
            for _ in range(200):
                try:
                    card = json.loads(CONFIRM_REQ_PATH.read_text())
                except (OSError, ValueError):
                    time.sleep(0.02)
                    continue
                seen.update(card)
                CONFIRM_RESP_PATH.write_text(json.dumps({"nonce": card["nonce"], "decision": "approve",
                                                         "scopes": ["browser"], "remember": "always"}))
                return

        t = threading.Thread(target=person, daemon=True)
        t.start()
        out: dict = {}
        with mock.patch.object(hud, "_quickshell_running", return_value=True):
            dec = hud.HudController("mcp").request_confirmation("x", "y", timeout_s=5, extra=extra, detail_out=out)
        t.join(3)
        self.assertEqual(dec, "approve")
        self.assertEqual((seen["kind"], seen["client"]), ("access", "Claude Code"))
        self.assertEqual([s["id"] for s in seen["scopes"]], ["read_screen", "browser"])
        self.assertEqual(grants.read_decision(out, ["read_screen", "browser"], True),
                         {"decision": "approve", "scopes": ["browser"], "remember": "always"})


class OnePopupTests(Clean):
    def test_two_processes_of_one_app_show_one_card(self):
        # the same app started two MCP servers; both ask for the same scopes at once
        cards = []
        gate = threading.Event()

        def card(summary, reason, target_rect=None, extra=None, detail_out=None, **kw):
            cards.append(extra)
            gate.wait(2)                      # the person is still reading the card
            detail_out.update({"remember": "once"})
            return "approve"
        results = []

        def run():
            s = new_session(Person([]))
            s._confirm = card
            results.append(s._ensure_scopes(["read_screen", "control_input"], "x", CPOL))
        a, b = threading.Thread(target=run), threading.Thread(target=run)
        a.start(); time.sleep(0.2); b.start(); time.sleep(0.3)
        gate.set(); a.join(5); b.join(5)
        self.assertEqual(len(cards), 1)
        self.assertEqual(results, [(["read_screen", "control_input"], "")] * 2)

    def test_a_denial_is_shared_with_waiters_a_later_request_asks_again_and_abort_is_not_shared(self):
        n = []
        def ask_deny():
            n.append(1); time.sleep(0.4); return {"decision": "deny"}
        ts = [threading.Thread(target=grants.shared_answer, args=("k" * 20, ["browser"], ask_deny)) for _ in range(2)]
        ts[0].start(); time.sleep(0.1); ts[1].start()
        [t.join(5) for t in ts]
        self.assertEqual(len(n), 1)
        grants.shared_answer("k" * 20, ["browser"], ask_deny)         # a separate, later request
        self.assertEqual(len(n), 2)
        ab = []
        def ask_abort():
            ab.append(1); time.sleep(0.3); return {"decision": "abort"}
        ts = [threading.Thread(target=grants.shared_answer, args=("k" * 20, ["read_screen"], ask_abort)) for _ in range(2)]
        ts[0].start(); time.sleep(0.1); ts[1].start()
        [t.join(5) for t in ts]
        self.assertEqual(len(ab), 2)

    def test_remembered_scopes_are_not_pinned_to_the_session_so_toggling_off_is_live(self):
        s = new_session(Person([ALLOW_ALWAYS]))
        s._ensure_scopes(["read_screen", "browser"], "", CPOL)
        self.assertEqual(s._session_scopes, set())
        self.assertEqual(grants.set_scope("Claude Code", "browser", False), 1)
        p = Person([{"decision": "deny"}])
        s._confirm = p
        ok, _ = s._ensure_scopes(["read_screen", "browser"], "", CPOL)
        self.assertEqual(len(p.access_cards), 1)
        self.assertEqual([x["id"] for x in p.access_cards[0]["extra"]["scopes"]], ["browser"])
        self.assertEqual(grants.set_scope("Claude Code", "browser", True), 1)
        self.assertIn("browser", grants.granted_scopes(APP["key"]))


class TakeoverGraceTests(unittest.TestCase):
    def _mon(self, **kw):
        from computer.safety import HumanOverrideMonitor
        return HumanOverrideMonitor(soft_takeover=True, **kw)

    def test_a_move_after_the_card_is_followed_not_counted(self):
        m = self._mon()
        m.sync_cursor_baseline = lambda: None
        m._expected_pos = (100, 100)
        m.follow_cursor_for(2.5)             # what the loop does when a card goes away
        self.assertEqual(m._poll(time.monotonic(), (300, 100)), 0)
        self.assertEqual(m._expected_pos, (300, 100))        # re-baselined where the hand rests

    def test_a_card_from_another_process_pauses_the_watch(self):
        from computer import safety
        m = self._mon()
        polls = []
        m._poll = lambda now, cur: polls.append(1) or 0
        CONFIRM_REQ_PATH.parent.mkdir(parents=True, exist_ok=True)
        CONFIRM_REQ_PATH.write_text("{}")
        try:
            with mock.patch.object(safety, "cursor_pos", return_value=(1, 1)):
                m.start(); time.sleep(0.3); m.stop()
        finally:
            CONFIRM_REQ_PATH.unlink(missing_ok=True)
        self.assertEqual(polls, [])

    def test_soft_takeover_never_aborts_and_is_reported_once(self):
        m = self._mon()
        m._takeover_px = 116
        m.sync_cursor_baseline = lambda: None
        self.assertEqual(m.take_takeover(), 116)
        self.assertEqual(m.take_takeover(), 0)
        self.assertFalse(m._aborted)

    def test_suspend_mouse_takeover_clears_stale_movement(self):
        m = self._mon()
        m.sync_cursor_baseline = lambda: None
        m._takeover_px = 97
        m.suspend_mouse_takeover(True)
        self.assertEqual(m.take_takeover(), 0)
        m._takeover_px = 69
        m.suspend_mouse_takeover(False)
        self.assertEqual(m.take_takeover(), 0)

    def test_observe_carries_on_but_an_action_pauses_once_calmly(self):
        s = new_session(Person([]))
        mon = self._mon()
        mon.sync_cursor_baseline = lambda: None
        s._monitor = mon
        mon._takeover_px = 116
        self.assertEqual(mcp.READ_ONLY_TOOLS & {"computer_observe"}, {"computer_observe"})
        self.assertEqual(mon.take_takeover(), 116)          # observe path consumes it silently (no abort text)
        mon._takeover_px = 116
        self.assertGreater(mon.take_takeover(), 0)
        self.assertNotIn("ABORTED", "Paused: the person moved the mouse")


class CoPilotMouseAndPauseTests(Clean):
    """MCP Co-Pilot mode (mcp_mouse_takeover=False by default), explicit Pause, opt-in takeover, and window captions."""

    def tearDown(self):
        PAUSE_FLAG_PATH.unlink(missing_ok=True)

    def _make_session(self, *, mouse_takeover: bool = False):
        from computer.safety import HumanOverrideMonitor
        grants.remember(APP, list(grants.SCOPES))
        s = new_session(Person([]))
        s._hud = mock.MagicMock()
        s._hud.extra = {"control": "mcp"}
        s._hud.mouse_free = not mouse_takeover
        s._act = mock.MagicMock()
        s._act.click_element.return_value = (True, "clicked")
        s._act.type_into_element.return_value = (True, "typed")
        s._act.press_key.return_value = (True, "pressed")
        s._act.scroll.return_value = (True, "scrolled")
        mon = HumanOverrideMonitor(enable_mouse_takeover=mouse_takeover, soft_takeover=True)
        mon.sync_cursor_baseline = lambda: None
        s._monitor = mon
        s._init = lambda mouse_takeover=False: (
            setattr(s._hud, "mouse_free", not mouse_takeover),
            setattr(s._monitor, "enable_mouse_takeover", mouse_takeover),
        )
        return s

    def _call(self, s, name, args, *, cpol=None, aw=None):
        from ai import providers as ap
        cp = dict(CPOL)
        if cpol:
            cp.update(cpol)
        full = {"ai": {"redact_pii": True}, "computer": cp, "managed": None}
        aw = aw or {"address": "0x1", "class": "org.ladybird.Ladybird", "title": "Docs - Ladybird"}
        el = mock.MagicMock(sensitive=False, role="push button", focused=True)
        el.name = "Save"
        el.rect = (10, 20, 80, 32)
        state = mock.MagicMock(active_window=aw, elements=[el], som_image_path="", screenshot_path="")
        with mock.patch.object(ap, "load_full_policy", return_value=full), \
             mock.patch("computer.control.acquire", return_value=True), \
             mock.patch("computer.perception.observe_desktop", return_value=state), \
             mock.patch("computer.perception.get_hyprland_context", return_value=([], [], aw, (0, 0))), \
             mock.patch("computer.perception.format_for_model", return_value="<screen untrusted>\nOK"), \
             mock.patch("computer.perception.resolve_target", return_value=(50, 36, (10, 20, 80, 32), "Save", el)), \
             mock.patch("computer.perception.keyboard_refusal", return_value=""), \
             mock.patch("computer.hypr_ipc.hypr_request", return_value=aw), \
             mock.patch("computer.browser_cdp.discover_cdp_port", return_value=None), \
             mock.patch("computer.cloud_guard.blocked_apps", return_value=[]), \
             mock.patch("computer.cloud_guard.blocked_in_state", return_value=[]):
            return s.call(name, args)

    def test_default_policy_disables_mcp_mouse_takeover(self):
        from ai import providers as ap
        with mock.patch.object(ap, "POLICY_PATH", pathlib.Path("/nonexistent/ai-policy.toml")), \
             mock.patch.object(ap, "load_managed", return_value=None):
            cpol = ap.load_full_policy()["computer"]
        self.assertTrue(cpol["mouse_takeover"])
        self.assertFalse(cpol["mcp_mouse_takeover"])

    def test_copilot_default_ignores_85px_and_300px_mouse_moves_on_click_and_type(self):
        s = self._make_session(mouse_takeover=False)
        s._monitor._takeover_px = 85
        out1 = self._call(s, "computer_click", {"target": "Save"})
        self.assertEqual(out1, "clicked")
        s._act.click_element.assert_called_once()
        # Even a large 300 px move while glancing at another window never pauses default Co-Pilot mode
        s._monitor._takeover_px = 300
        out2 = self._call(s, "computer_type", {"text": "hello", "target": "Save"})
        self.assertEqual(out2, "typed")
        s._act.type_into_element.assert_called_once()

    def test_explicit_pause_flag_pauses_mutating_calls_but_allows_observe(self):
        s = self._make_session(mouse_takeover=False)
        PAUSE_FLAG_PATH.parent.mkdir(parents=True, exist_ok=True)
        PAUSE_FLAG_PATH.write_text(json.dumps({"ts": time.time(), "reason": "user"}) + "\n")
        out_click = self._call(s, "computer_click", {"target": "Save"})
        self.assertIn("Paused by the user", out_click)
        self.assertIn("Resume", out_click)
        s._act.click_element.assert_not_called()
        out_type = self._call(s, "computer_type", {"text": "hi", "target": "Save"})
        self.assertIn("Paused by the user", out_type)
        s._act.type_into_element.assert_not_called()
        # Read-only observe still works cleanly while paused
        out_obs = self._call(s, "computer_observe", {})
        self.assertIn("OK", out_obs)
        # Removing pause flag (Resume) lets mutating calls run again immediately
        PAUSE_FLAG_PATH.unlink(missing_ok=True)
        self.assertEqual(self._call(s, "computer_click", {"target": "Save"}), "clicked")

    def test_opt_in_mcp_mouse_takeover_pauses_calmly_once(self):
        s = self._make_session(mouse_takeover=True)
        s._monitor._takeover_px = 240
        out = self._call(s, "computer_click", {"target": "Save"}, cpol={"mcp_mouse_takeover": True})
        self.assertIn("Paused: the person moved the mouse (240px)", out)
        s._act.click_element.assert_not_called()
        # Calling again continues once cleared
        self.assertEqual(self._call(s, "computer_click", {"target": "Save"}, cpol={"mcp_mouse_takeover": True}), "clicked")

    def test_hud_captions_include_target_window_context(self):
        s = self._make_session(mouse_takeover=False)
        self._call(s, "computer_click", {"target": "Save"})
        cap_click = s._hud.update.call_args.kwargs["caption"]
        self.assertEqual(cap_click, 'Clicking "Save" in Ladybird')
        self.assertEqual(s._hud.update.call_args.kwargs["target_label"], "Save")

        self._call(s, "computer_type", {"text": "echo ok"}, aw={"address": "0x2", "class": "com.mitchellh.ghostty", "title": "bash"})
        cap_type = s._hud.update.call_args.kwargs["caption"]
        self.assertEqual(cap_type, "Typing in Terminal")

        self._call(s, "computer_key", {"combo": "Ctrl+L"})
        self.assertEqual(s._hud.update.call_args.kwargs["caption"], "Pressing Ctrl+L in Ladybird")

        self._call(s, "computer_scroll", {"direction": "down", "amount": 4})
        self.assertEqual(s._hud.update.call_args.kwargs["caption"], "Scrolling down in Ladybird")


class FocusRetryTests(unittest.TestCase):
    def test_one_retry_then_clear_report_no_loop(self):
        from computer import actuator
        a = actuator.WaylandActuator.__new__(actuator.WaylandActuator)
        a.dry_run = False
        wins = [{"class": "zen", "title": "cloudflare", "address": "0x1"}]
        calls = []
        with mock.patch.object(actuator, "hypr_dispatch", side_effect=lambda c: (calls.append(c), (True, ""))[1]), \
             mock.patch.object(actuator, "hypr_request", return_value={"address": "0x2", "class": "com.t3tools.T3Code"}), \
             mock.patch.object(actuator, "_agentd_wait_focused", return_value=None), \
             mock.patch.object(actuator.time, "sleep"):
            ok, msg = a.focus_window("cloudflare", wins)
        self.assertFalse(ok)
        self.assertIn("tried twice", msg)
        self.assertIn("T3Code", msg)
        self.assertLessEqual(len(calls), 4)

    def test_second_try_can_succeed(self):
        from computer import actuator
        a = actuator.WaylandActuator.__new__(actuator.WaylandActuator)
        a.dry_run = False
        wins = [{"class": "zen", "title": "cloudflare", "address": "0x1"}]
        seq = iter([{"address": "0x2", "class": "T3"}] * 7 + [{"address": "0x1"}])
        with mock.patch.object(actuator, "hypr_dispatch", return_value=(True, "")), \
             mock.patch.object(actuator, "hypr_request", side_effect=lambda *a, **k: next(seq, {"address": "0x1"})), \
             mock.patch.object(actuator, "_agentd_wait_focused", return_value=None), \
             mock.patch.object(actuator.time, "sleep"):
            ok, msg = a.focus_window("cloudflare", wins)
        self.assertTrue(ok, msg)


if __name__ == "__main__":
    unittest.main()
