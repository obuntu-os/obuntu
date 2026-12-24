"""Unit tests for computer/perception.py's settled screen capture (no display, grim or Hyprland).

    cd overlay/usr/local/lib/obuntu && python3 -m unittest -q computer.perception_tests
"""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import os
import pathlib
import tempfile
import unittest
import unittest.mock
from unittest import mock

from computer import Rect, perception


class FakeScreen:
    """Each capture writes a file whose 'picture' is the next frame; dhash reads it back."""

    def __init__(self, frames: list[str], tmp: str) -> None:
        self.frames, self.tmp, self.shots, self.n = list(frames), tmp, [], 0

    def capture(self, region):
        frame = self.frames[min(self.n, len(self.frames) - 1)]
        self.n += 1
        path = os.path.join(self.tmp, f"shot{self.n}.png")
        pathlib.Path(path).write_text(frame)
        self.shots.append(path)
        return path, region or Rect(0, 0, 100, 100)

    @staticmethod
    def dhash(path: str) -> str:
        return pathlib.Path(path).read_text()


HUB = "ffff0000ffff0000"      # the AI Hub still fading out
FADING = "ffff0000ffff0030"   # same picture, 2 bits off (fade step)
DESKTOP = "0000ffff0000ffff"  # what is really on screen


class CaptureSettledTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix="perc-")
        self.sleeps: list[float] = []

    def tearDown(self):
        for p in pathlib.Path(self.tmp).iterdir():
            p.unlink()
        os.rmdir(self.tmp)

    def run_capture(self, frames, settled_ms=None):
        scr = FakeScreen(frames, self.tmp)
        path, _ = perception.capture_settled(Rect(0, 0, 100, 100), settled_ms=settled_ms, capture=scr.capture,
                                             dhash=scr.dhash, sleep=self.sleeps.append)
        return scr, path

    def test_stale_frame_after_hub_closes_is_not_returned(self):
        # Live-check bug: computer_observe OCR'd the AI Hub after it had closed.
        scr, path = self.run_capture([HUB, DESKTOP, DESKTOP])
        self.assertEqual(scr.dhash(path), DESKTOP)
        self.assertEqual(scr.n, 3)
        self.assertEqual([p for p in scr.shots if os.path.exists(p)], [path])   # older shots deleted

    def test_still_screen_costs_one_extra_shot(self):
        scr, path = self.run_capture([DESKTOP, DESKTOP])
        self.assertEqual(scr.n, 2)
        self.assertEqual(self.sleeps, [perception.CONFIRM_GAP_S])

    def test_small_change_counts_as_still(self):
        scr, _ = self.run_capture([HUB, FADING, DESKTOP])
        self.assertEqual(scr.n, 2)

    def test_never_settles_gives_up(self):
        frames = [f"{i:016x}" * 1 for i in (0x0, 0xffff, 0xffff0000, 0xffff00000000, 0xff00ff00ff00ff00)]
        scr, path = self.run_capture(frames)
        self.assertEqual(scr.n, perception.CONFIRM_MAX_SHOTS)
        self.assertEqual(scr.dhash(path), frames[perception.CONFIRM_MAX_SHOTS - 1])

    def test_agent_layer_waits_out_the_animation_then_one_shot(self):
        scr, _ = self.run_capture([DESKTOP], settled_ms=100)
        self.assertEqual(scr.n, 1)
        self.assertAlmostEqual(self.sleeps[0], (perception.SETTLE_MS - 100) / 1000.0)

    def test_agent_layer_already_settled_no_wait(self):
        scr, _ = self.run_capture([DESKTOP], settled_ms=5000)
        self.assertEqual((scr.n, self.sleeps), (1, []))

    def test_failed_capture(self):
        path, _ = perception.capture_settled(None, capture=lambda r: ("", Rect(0, 0, 1, 1)), dhash=str,
                                             sleep=self.sleeps.append)
        self.assertEqual((path, self.sleeps), ("", []))

    def test_observe_ocr_uses_settled_capture_with_daemon_hint(self):
        ctx = ([], [], {"address": "0x1", "x": 0, "y": 0, "w": 400, "h": 300, "_settled_ms": 50}, (0, 0))
        seen = {}

        def fake_settled(region, *, settled_ms=None, **kw):
            seen["settled_ms"] = settled_ms
            return "", region
        env = {k: v for k, v in os.environ.items() if k != "WAYLAND_DISPLAY"}   # never read the clipboard
        with mock.patch.dict(os.environ, env, clear=True), \
                mock.patch.object(perception, "_agentd_snapshot", return_value=(ctx, None)), \
                mock.patch.object(perception, "capture_settled", side_effect=fake_settled):
            st = perception.observe_desktop(tier="ocr")
        self.assertEqual(seen["settled_ms"], 50)
        self.assertNotIn("_settled_ms", st.active_window)


class FakeWlPaste:
    def __init__(self, types="text/plain\nUTF8_STRING\n", text="Meet Jo at 10, write to owner@example.com " + "x" * 200):
        self.types, self.text, self.calls = types, text, []

    def __call__(self, argv, **kw):
        import subprocess
        self.calls.append(argv)
        if "--list-types" in argv:
            return subprocess.CompletedProcess(argv, 0 if self.types else 1, self.types, "")
        return subprocess.CompletedProcess(argv, 0, self.text, "")


def screen(clip_info="", clip_text=""):
    from computer import ScreenState
    return ScreenState(
        timestamp=0.0, monitors=[], cursor=(0, 0), elements=[], tiers_used=["hyprland"],
        windows=[{"address": "0x1", "class": "thunderbird", "title": "Re: my hospital results - Mail",
                  "workspace": "1", "focused": True},
                 {"address": "0x2", "class": "signal", "title": "Chat with my bank adviser", "workspace": "2"},
                 {"address": "0x3", "class": "dev.obuntu.ai", "title": "Obuntu AI", "workspace": "3"}],
        active_window={"address": "0x1", "class": "thunderbird", "title": "Re: my hospital results - mail me at owner@example.com",
                       "workspace": "1", "x": 0, "y": 0, "w": 800, "h": 600},
        clipboard_info=clip_info, clipboard_preview=clip_text)


class PrivacyTests(unittest.TestCase):
    """Live-check bug: computer_observe said 'PII-redacted' but returned the whole clipboard and the
    titles of every one of the owner's windows."""

    def setUp(self):
        self.env = mock.patch.dict(os.environ, {"WAYLAND_DISPLAY": "wayland-test"})
        self.env.start()
        self.which = mock.patch.object(perception.shutil, "which", return_value="/usr/bin/wl-paste")
        self.which.start()

    def tearDown(self):
        self.which.stop()
        self.env.stop()

    def test_clipboard_contents_never_read_by_default(self):
        wl = FakeWlPaste()
        info, text = perception.clipboard_state(run=wl)
        self.assertEqual((info, text), ("has text", ""))
        self.assertEqual(wl.calls, [["wl-paste", "--list-types"]])        # only MIME types, never contents

    def test_clipboard_opt_in_is_short_and_redacted(self):
        wl = FakeWlPaste()
        info, text = perception.clipboard_state(include_text=True, run=wl)
        self.assertEqual(info, f"has text, {len(wl.text)} chars")
        self.assertNotIn("owner@example.com", text)
        self.assertLessEqual(len(text), 120)

    def test_clipboard_kinds(self):
        self.assertEqual(perception.clipboard_state(run=FakeWlPaste(types=""))[0], "empty")
        self.assertEqual(perception.clipboard_state(run=FakeWlPaste(types="image/png\n"))[0], "has an image")

    def test_model_text_has_no_clipboard_or_foreign_titles(self):
        txt = perception.format_for_model(screen(clip_info="has text"), elements=[])
        self.assertIn("CLIPBOARD: has text (contents not shared)", txt)
        self.assertNotIn("bank adviser", txt)                         # other apps: class only
        self.assertIn("signal(ws:2)", txt)
        self.assertIn('dev.obuntu.ai("Obuntu AI"', txt)               # Obuntu's own window keeps its title
        self.assertIn("hospital results", txt)                        # the focused target app keeps its title...
        self.assertNotIn("owner@example.com", txt)                    # ...through the PII redactor

    def test_redaction_off_is_explicit(self):
        txt = perception.format_for_model(screen(), elements=[], redact=False)
        self.assertIn("bank adviser", txt)

    def test_observe_does_not_read_clipboard_unless_asked(self):
        ctx = ([], [], {"address": "0x1", "x": 0, "y": 0, "w": 400, "h": 300}, (0, 0))
        wl = FakeWlPaste()
        with mock.patch.object(perception, "_agentd_snapshot", return_value=(ctx, [])), \
                mock.patch.object(perception, "collect_atspi_elements", return_value=[]), \
                mock.patch.object(perception, "capture_settled", return_value=("", perception.Rect(0, 0, 1, 1))), \
                mock.patch.object(perception, "describe_obuntu_ui", return_value=None), \
                mock.patch.object(perception.subprocess, "run", side_effect=wl):
            st = perception.observe_desktop(tier="atspi")
        self.assertEqual((st.clipboard_info, st.clipboard_preview), ("has text", ""))
        self.assertTrue(all("--list-types" in c for c in wl.calls if c and c[0] == "wl-paste"), wl.calls)
        self.assertIn(["wl-paste", "--list-types"], wl.calls)


UI_DESC = {"version": 1, "windows": [
    {"ns": "quickshell", "screen": "DP-1", "w": 840, "h": 620, "controls": [
        {"id": "ai-hub/page-tab/models", "role": "page tab", "name": "Models", "x": 194, "y": 74, "w": 73, "h": 30},
        {"id": "ai-hub/entry/search", "role": "entry", "name": "Search models", "x": 57, "y": 128, "w": 492, "h": 16,
         "editable": True, "value": "qwen", "focused": True},
        {"id": "ai-hub/entry/key", "role": "entry", "name": "API key", "x": 57, "y": 170, "w": 300, "h": 16,
         "editable": True, "sensitive": True},
        {"id": "ai-hub/label/x", "role": "label", "name": "write to owner@example.com", "x": 57, "y": 200, "w": 300, "h": 16}]},
    {"ns": "quickshell", "screen": "DP-1", "w": 1920, "h": 24, "controls": [
        {"id": "bar/button/clock", "role": "button", "name": "Clock and calendar", "x": 900, "y": 5, "w": 113, "h": 15}]},
    {"ns": "obuntu-dock", "screen": "DP-1", "w": 275, "h": 36, "controls": [
        {"id": "dock/button/files", "role": "button", "name": "Files", "x": 125, "y": 3, "w": 34, "h": 30}]},
    {"ns": "obuntu-gone", "screen": "DP-1", "w": 100, "h": 100, "controls": [
        {"id": "x", "role": "button", "name": "Nowhere", "x": 1, "y": 1, "w": 10, "h": 10}]},
]}
UI_LAYERS = {"DP-1": {"levels": {
    "2": [{"namespace": "quickshell", "x": 0, "y": 0, "w": 1920, "h": 24},
          {"namespace": "obuntu-dock", "x": 822, "y": 1040, "w": 275, "h": 36}],
    "3": [{"namespace": "quickshell", "x": 540, "y": 230, "w": 840, "h": 620}]}}}


class ObuntuUiTests(unittest.TestCase):
    """Agents could not see Obuntu's own panels (layer surfaces give no AT-SPI tree): the shell
    describes them (UiDescribe.qml) and perception places them with hyprctl layers."""

    def test_placed_with_exact_global_rects(self):
        panels, chrome = perception.obuntu_ui_elements(UI_DESC, UI_LAYERS)
        by = {e.name: e for e in panels + chrome}
        self.assertEqual((by["Models"].rect.x, by["Models"].rect.y), (540 + 194, 230 + 74))
        self.assertEqual((by["Files"].rect.cx, by["Files"].rect.cy), (822 + 125 + 17, 1040 + 3 + 15))
        self.assertEqual(by["Clock and calendar"].rect.x, 900)
        self.assertEqual([e.name for e in chrome], ["Clock and calendar", "Files"])        # bar + dock
        self.assertNotIn("Nowhere", by)                     # no layer to place it on: never guessed
        self.assertTrue(all(e.source == "obuntu-ui" and e.id.startswith("u") for e in panels + chrome))
        self.assertEqual(len({e.id for e in panels + chrome}), len(panels + chrome))

    def test_privacy(self):
        panels, _ = perception.obuntu_ui_elements(UI_DESC, UI_LAYERS)
        by = {e.role + e.name[:6]: e for e in panels}
        key = next(e for e in panels if e.name == "API key")
        self.assertTrue(key.sensitive)
        self.assertEqual(key.value, "")
        self.assertFalse(any("owner@example.com" in e.name for e in panels))
        self.assertEqual(next(e for e in panels if e.name == "Search models").value, "qwen")
        self.assertTrue(by)

    def test_observe_lists_panels_first_and_chrome_last(self):
        from computer import UIElement
        ctx = ([{"name": "DP-1", "x": 0, "y": 0, "w": 1920, "h": 1080, "focused": True}], [],
               {"address": "0x1", "class": "org.example.Editor", "x": 0, "y": 30, "w": 1920, "h": 1000}, (0, 0))
        app = [UIElement(id=f"e{i}", role="push button", name=f"App {i}", rect=perception.Rect(10 * i, 300, 8, 8))
               for i in range(1, 10)]
        env = {k: v for k, v in os.environ.items() if k != "WAYLAND_DISPLAY"}
        with mock.patch.dict(os.environ, env, clear=True), \
                mock.patch.object(perception, "_agentd_snapshot", return_value=(ctx, app)), \
                mock.patch.object(perception, "describe_obuntu_ui", return_value=UI_DESC), \
                mock.patch.object(perception, "hypr_request", return_value=UI_LAYERS):
            st = perception.observe_desktop(tier="atspi")
        names = [e.name for e in st.elements]
        self.assertEqual(names[:3], ["Models", "Search models", "API key"])
        self.assertTrue(names[3].startswith("write to") and "owner@example.com" not in names[3])
        self.assertEqual(names[-2:], ["Clock and calendar", "Files"])
        self.assertIn("App 1", names)
        self.assertIn("obuntu-ui", st.tiers_used)
        txt = perception.format_for_model(st, elements=st.elements)
        self.assertIn('[u2] entry "Search models" val="qwen" [focused,editable]', txt)

    def test_describe_needs_a_shell(self):
        with mock.patch.dict(os.environ, {"WAYLAND_DISPLAY": ""}):
            self.assertIsNone(perception.describe_obuntu_ui(run=lambda *a, **k: 1 / 0))
        import subprocess
        ok = lambda argv, **k: subprocess.CompletedProcess(argv, 0, '{"version":1,"windows":[]}', "")
        with mock.patch.dict(os.environ, {"WAYLAND_DISPLAY": "wayland-1"}), \
                mock.patch.object(perception.shutil, "which", return_value="/usr/bin/qs"):
            self.assertEqual(perception.describe_obuntu_ui(run=ok)["windows"], [])
            bad = lambda argv, **k: subprocess.CompletedProcess(argv, 0, "not json", "")
            self.assertIsNone(perception.describe_obuntu_ui(run=bad))


HUB_FOCUSED = {"version": 1, "windows": [
    {"ns": "quickshell", "w": 840, "h": 620, "keyboard": True, "controls": [
        {"id": "hub/entry/search", "role": "entry", "name": "Search models", "x": 1, "y": 1, "w": 10, "h": 10,
         "editable": True, "focused": True}]}]}
T3 = {"address": "0xt3", "class": "com.t3tools.T3Code"}


class KeyboardFocusTests(unittest.TestCase):
    """Live bug: an agent clicked the AI Hub search box, typed (fine), then sent Ctrl+A and
    Backspace, which went to the owner's focused app window underneath the Hub."""

    def test_panel_with_the_keyboard_wins_over_the_active_window(self):
        f = perception.keyboard_focus(HUB_FOCUSED, T3)
        self.assertEqual((f["kind"], f["name"]), ("obuntu-ui", "Search models"))
        nofield = {"windows": [{"ns": "obuntu-panel", "keyboard": True, "controls": []}]}
        self.assertEqual(perception.keyboard_focus(nofield, T3)["kind"], "obuntu-layer")
        idle = {"windows": [{"ns": "quickshell", "keyboard": False, "controls": [{"name": "x", "focused": False}]}]}
        self.assertEqual(perception.keyboard_focus(idle, T3), {"kind": "window", "address": "0xt3",
                                                               "class": "com.t3tools.T3Code"})

    def test_keys_only_go_where_the_agent_aimed(self):
        hub_target = {"kind": "obuntu-ui", "name": "Search models", "role": "entry"}
        on_app = perception.keyboard_focus({"windows": []}, T3)
        on_hub = perception.keyboard_focus(HUB_FOCUSED, T3)
        r = perception.keyboard_refusal(hub_target, on_app, "ctrl+a")
        self.assertIn("com.t3tools.T3Code", r)
        self.assertIn("Search models", r)
        self.assertEqual(perception.keyboard_refusal(hub_target, on_hub, "ctrl+a"), "")
        self.assertEqual(perception.keyboard_refusal(hub_target, on_hub, "BackSpace"), "")
        win_target = {"kind": "window", "address": "0xt3", "class": "com.t3tools.T3Code"}
        self.assertEqual(perception.keyboard_refusal(win_target, on_app, "ctrl+a"), "")
        self.assertIn("Refused", perception.keyboard_refusal(win_target, on_hub, "Return"))
        other = {"kind": "window", "address": "0xother", "class": "firefox"}
        self.assertIn("Refused", perception.keyboard_refusal(win_target, perception.keyboard_focus({"windows": []}, other)))

    @staticmethod
    def layers(*names):
        return mock.patch.object(perception, "hypr_request", side_effect=lambda what, **k: {"eDP-1": {"levels": {"3": [
            {"namespace": n, "x": 0, "y": 0, "w": 1, "h": 1} for n in names]}}} if what == "layers" else {})

    def test_password_prompts_and_forms_are_the_persons(self):
        """Seen live: with a password prompt open, an agent's Escape went to the app window underneath."""
        from computer import actuator
        win_target = {"kind": "window", "address": "0xt3", "class": "com.t3tools.T3Code"}
        for ns in ("obuntu-form", "obuntu-polkit", "obuntu-share-picker"):
            with self.layers("quickshell", ns), mock.patch.object(actuator, "hypr_dispatch") as sent, \
                    mock.patch.object(actuator.subprocess, "run") as ran, \
                    mock.patch.object(actuator.shutil, "which", return_value="/usr/bin/wtype"):
                f = perception.keyboard_focus({"windows": []}, T3)
                self.assertEqual(f, {"kind": "obuntu-private", "ns": ns})
                for target in (None, win_target):
                    self.assertIn("Refused", perception.keyboard_refusal(target, f, "Tab"))
                act = actuator.WaylandActuator()
                self.assertEqual(act.press_key("Return"), (False, actuator.PRIVATE_PROMPT))
                self.assertEqual(act.type_text("hello"), (False, actuator.PRIVATE_PROMPT))
                sent.assert_not_called()
                ran.assert_not_called()

    def test_the_docks_window_picker_gets_the_keys(self):
        with self.layers("quickshell", "obuntu-dock", "obuntu-dock-keys"):
            self.assertEqual(perception.keyboard_focus({"windows": []}, T3), {"kind": "obuntu-layer", "ns": "obuntu-dock-keys"})
        with self.layers("quickshell", "obuntu-dock"):
            self.assertEqual(perception.keyboard_focus({"windows": []}, T3)["kind"], "window")

    def test_destructive_combos_need_a_target(self):
        on_app = perception.keyboard_focus({"windows": []}, T3)
        for combo in ("Ctrl+A", "control+a", "Delete", "BackSpace", "ctrl+w", "Ctrl+Q", "alt+F4"):
            self.assertIn("Refused", perception.keyboard_refusal(None, on_app, combo), combo)
        self.assertEqual(perception.keyboard_refusal(None, on_app, "Tab"), "")
        self.assertEqual(perception.keyboard_refusal(None, on_app), "")      # plain text, nothing aimed yet

    def test_target_from_click(self):
        from computer import UIElement
        el = UIElement(id="u3", role="entry", name="Search models", rect=perception.Rect(0, 0, 1, 1), source="obuntu-ui")
        self.assertEqual(perception.focus_target_of(el, T3)["kind"], "obuntu-ui")
        app_el = UIElement(id="e1", role="entry", name="Message", rect=perception.Rect(0, 0, 1, 1))
        self.assertEqual(perception.focus_target_of(app_el, T3), {"kind": "window", "address": "0xt3",
                                                                   "class": "com.t3tools.T3Code"})


class CloudGuardTests(unittest.TestCase):
    """cloud_guard: which windows count as visible, and what is blocked."""

    @staticmethod
    def w(cls, title="", ws="1", addr=None):
        return {"address": addr or cls, "class": cls, "title": title, "workspace": ws, "x": 0, "y": 0, "w": 500, "h": 500}

    def apps(self, windows, active=None, policy=None, prefs=None, monitors=None):
        from computer import cloud_guard
        return cloud_guard.blocked_apps(windows, active if active is not None else windows[0],
                                        monitors=monitors, policy=policy, prefs=prefs or {})

    def test_teams_forms(self):
        for cls, title in (("teams", ""), ("teams-for-linux", ""), ("chrome-teams.microsoft.com__-Default", ""),
                           ("ms-teams", ""), ("firefox", "Chat | Microsoft Teams"), ("x", "microsoft teams")):
            self.assertEqual(self.apps([self.w(cls, title)]), ["Microsoft Teams"], (cls, title))

    def test_does_not_overmatch(self):
        for cls, title in (("steam", "Library"), ("foot", "~/code"), ("firefox", "Signal processing - Wikipedia"),
                           ("code", "teams.py - project")):
            self.assertEqual(self.apps([self.w(cls, title)]), [], (cls, title))

    def test_workspace_visibility(self):
        a, t = self.w("foot", ws="1"), self.w("teams-for-linux", ws="2")
        self.assertEqual(self.apps([a, t], a), [])
        t2 = self.w("teams-for-linux", ws="1")
        self.assertEqual(self.apps([a, t2], a), ["Microsoft Teams"])
        # unknown workspace and scratchpads err towards blocking
        self.assertEqual(self.apps([a, self.w("teams-for-linux", ws="")], a), ["Microsoft Teams"])
        self.assertEqual(self.apps([a, self.w("teams-for-linux", ws="special:scratch")], a), ["Microsoft Teams"])
        mons = [{"focused": True, "workspace": "2"}]
        self.assertEqual(self.apps([a, t], a, monitors=mons), ["Microsoft Teams"])   # focused monitor shows ws 2

    def test_obuntu_own_window_titles_are_not_matched(self):
        self.assertEqual(self.apps([self.w("dev.obuntu.pilot", "Message John on Teams")]), [])

    def test_policy_and_prefs_extras_and_org_wins(self):
        pol = {"computer": {"cloud_screenshot_block_apps": ["acme-vault"]}}
        self.assertEqual(self.apps([self.w("Acme-Vault")], policy=pol), ["acme-vault"])
        self.assertEqual(self.apps([self.w("notes", "Wiki")], prefs={"cloud_screenshot_block_apps": ["wiki"]}), ["wiki"])
        # built-ins can never be removed; non-core chat apps may be relaxed by the person only
        self.assertEqual(self.apps([self.w("teams")], prefs={"cloud_screenshot_unblock_apps": ["microsoft teams"]}),
                         ["Microsoft Teams"])
        self.assertEqual(self.apps([self.w("keepassxc")], prefs={"cloud_screenshot_unblock_apps": ["keepassxc"]}),
                         ["KeePassXC"])
        self.assertEqual(self.apps([self.w("Slack")], prefs={"cloud_screenshot_unblock_apps": ["slack"]}), [])
        org = {"computer": {"cloud_screenshot_block_apps": ["slack"]}}
        self.assertEqual(self.apps([self.w("Slack")], policy=org, prefs={"cloud_screenshot_unblock_apps": ["slack"]}), ["Slack", "slack"][:1])

    def test_redact_state_hides_blocked_windows(self):
        import time
        from computer import ScreenState, UIElement, cloud_guard
        t = self.w("teams-for-linux", "Chat | Microsoft Teams")
        st = ScreenState(timestamp=time.time(), monitors=[], windows=[t, self.w("foot", "ok")], active_window=dict(t),
                         cursor=(0, 0), elements=[UIElement(id="e1", role="text", name="Secret message", rect=Rect(0, 0, 1, 1))],
                         tiers_used=["atspi"], browser_tabs=[{"index": 1, "title": "Chat | Microsoft Teams", "url": ""}],
                         clipboard_preview="hunter2")
        red = cloud_guard.redact_state(st, {}, {})
        txt = perception.format_for_model(red, redact=False)
        for needle in ("Secret message", "Microsoft Teams", "teams-for-linux", "hunter2"):
            self.assertNotIn(needle, txt)
        self.assertIn("foot", txt)
        self.assertEqual(st.elements[0].name, "Secret message")   # the original is untouched

    def test_user_prefs_file_is_read(self):
        import json
        from computer import cloud_guard
        d = pathlib.Path(tempfile.mkdtemp())
        (d / "obuntu").mkdir()
        (d / "obuntu" / "pilot.json").write_text(json.dumps({"cloud_screenshot_block_apps": ["Zed Notes"]}))
        with mock.patch.dict(os.environ, {"XDG_CONFIG_HOME": str(d)}):
            self.assertEqual(cloud_guard.blocked_apps([self.w("zed notes")], self.w("zed notes")), ["zed notes"])

    def test_monitor_context_reports_the_visible_workspace(self):
        mons = perception.compact_monitors([{"name": "A", "width": 100, "height": 100, "activeWorkspace": {"id": 3, "name": "3"}}])
        self.assertEqual(mons[0]["workspace"], "3")



class DevicePixelTests(unittest.TestCase):
    """Chromium page boxes on a scaled display (measured in a VM at scale 1.25: window at (10,34) 1516x772,
    a CSS 200x60 button at (300,200) reported at (385,284,250,75), page box 1895x965)."""

    def els(self):
        from computer import UIElement
        mk = lambda i, role, r: UIElement(id=i, role=role, name=i, rect=Rect(*r), source="atspi")  # noqa: E731
        return [mk("doc", "document web", (10, 34, 1895, 965)), mk("btn", "button", (385, 284, 250, 75)),
                mk("tab", "button", (15, 40, 28, 28))]

    WIN = {"x": 10, "y": 34, "w": 1516, "h": 772}

    def test_page_boxes_are_divided_by_the_scale(self):
        out = {e.id: e.rect for e in perception.fix_device_px(self.els(), self.WIN, scale=1.25)}
        self.assertEqual((out["btn"].x, out["btn"].y, out["btn"].w, out["btn"].h), (310, 234, 200, 60))
        self.assertEqual((out["doc"].w, out["doc"].h), (1516, 772))

    def test_reported_owner_case(self):
        # window at (184,93); reported (788,523,251,75) -> real centre (767,467)
        from computer import UIElement
        els = [UIElement(id="d", role="document web", name="d", rect=Rect(184, 93, 1459, 935), source="atspi"),
               UIElement(id="b", role="button", name="b", rect=Rect(788, 523, 251, 75), source="atspi")]
        b = perception.fix_device_px(els, {"x": 184, "y": 93, "w": 1167, "h": 748}, scale=1.25)[1].rect
        self.assertEqual((b.x + b.w // 2, b.y + b.h // 2), (767, 467))

    def test_nothing_changes_when_the_page_fits_or_at_scale_1(self):
        from computer import UIElement
        fits = [UIElement(id="d", role="document web", name="d", rect=Rect(10, 34, 1516, 772), source="atspi"),
                UIElement(id="b", role="button", name="b", rect=Rect(310, 234, 200, 60), source="atspi")]
        self.assertEqual(perception.fix_device_px(fits, self.WIN, scale=1.25)[1].rect, Rect(310, 234, 200, 60))
        self.assertEqual(perception.fix_device_px(self.els(), self.WIN, scale=1.0)[1].rect, Rect(385, 284, 250, 75))

    def test_toolbar_above_the_page_stays_logical(self):
        from computer import UIElement
        # normal window: 80 px logical toolbar, page box starts at 100 device px
        els = [UIElement(id="d", role="document web", name="d", rect=Rect(10, 134, 1895, 865), source="atspi"),
               UIElement(id="back", role="button", name="Back", rect=Rect(20, 50, 28, 28), source="atspi")]
        out = perception.fix_device_px(els, self.WIN, scale=1.25)
        self.assertEqual(out[1].rect, Rect(20, 50, 28, 28))
        self.assertEqual(out[0].rect, Rect(10, 114, 1516, 692))


class ManyTabsTests(unittest.TestCase):
    WIN = {"title": "Feed - Brave", "x": 0, "y": 0, "w": 1900, "h": 1000}

    @staticmethod
    def _els(n):
        from computer import perception as PC
        E, R = PC.UIElement, PC.Rect
        out = []
        for i in range(n):
            out.append(E(id=f"e{i}", role="tab", name="Feed" if i == n - 1 else f"Page {i % 9}", rect=R(i * 40, 5, 40, 30), score=2.0))
            out.append(E(id=f"c{i}", role="button", name="Close", rect=R(i * 40 + 28, 12, 10, 10), score=2.0))
        out += [E(id=f"p{i}", role="button", name=f"Like {i}", rect=R(300, 200 + i * 30, 60, 24), score=2.0) for i in range(30)]
        return out

    def test_many_tabs_leave_room_for_the_page(self):
        from computer import perception as PC
        with unittest.mock.patch.object(PC, "_walk_atspi_elements", lambda *_a, **k: self._els(40)[:k["max_elements"]]):
            els = PC.collect_atspi_elements(self.WIN, max_elements=65)
        tabs = [e.name for e in els if e.role == "tab"]
        self.assertEqual((len(tabs), "Feed" in tabs, len(set(tabs))), (PC.MAX_TABS, True, PC.MAX_TABS))
        self.assertEqual(sum(e.name.startswith("Like") for e in els), 30)
        self.assertEqual(sum(e.name == "Close" for e in els), PC.MAX_TABS)   # only the kept tabs' own close buttons
        self.assertEqual([e.id for e in els], [f"e{i}" for i in range(1, len(els) + 1)])

    def test_a_few_tabs_are_left_alone(self):
        from computer import perception as PC
        els = self._els(5)
        self.assertIs(PC._thin_tabs(els, self.WIN), els)


if __name__ == "__main__":
    unittest.main()
