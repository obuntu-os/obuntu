"""Checks for the Obuntu menu (usr/share/obuntu/menu/obuntu-menu.json).

Nine job groups, about 12 items a level, no duplicate actions, every old action still
reachable, shortcut hints that match the real key bindings, old menu ids that still
open something, and labels that say what happens.
Run: cd overlay/usr/local/lib/obuntu && python3 -m unittest desktop.menu_tests
"""
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401
import json
import pathlib
import re
import unittest

SHARE = pathlib.Path(__file__).resolve().parents[4] / "share" / "obuntu"
MENU = SHARE / "menu" / "obuntu-menu.json"
BINDINGS = SHARE / "hypr" / "bindings.conf"

GROUPS = ["Apps", "Connect", "Look & feel", "AI & voice", "Capture", "Devices", "Privacy & security", "System", "Help"]
# Listed twice on purpose: Devices > Keyboard & shortcuts and Help > Keyboard shortcuts
SHARED_ACTIONS = {"obuntu-hotkeys open"}
# Menu ids other programs open (key bindings, obuntu-setup, obuntu-security, the dock...)
EXTERNAL_IDS = ["root", "apps", "setup", "system", "setup.security", "setup.privacy", "trigger.capture", "appearance",
                "trigger.hardware", "trigger.toggle", "capture", "hardware", "toggles"]

# Every action the menu had before the job-group rework (2026-12): none may disappear.
BEFORE = """
obuntu-menu apps|obuntu-setup appearance|obuntu-theme-set --mode toggle|obuntu-setup display|obuntu-menu themes
obuntu-cursor menu|obuntu-toggle dock|obuntu-titlebars panel|obuntu-theme-set --cycle|obuntu-theme-set --rollback
obuntu-toggle gaps|obuntu-toggle opacity|obuntu-toggle animations|obuntu-toggle layout|obuntu-toggle layout floating
obuntu-bar settings|obuntu-bar toggle|obuntu-screensaver toggle|obuntu-screensaver preview|obuntu-wallpaper menu
obuntu-wallpaper next|obuntu-wallpaper add|obuntu-font menu|obuntu-icons menu|obuntu-toggle corners
obuntu-theme-set --install-gui|obuntu-wallpaper theme|obuntu-ai overlay|obuntu-computer voice|obuntu-computer voice --live
obuntu-ai scratchpad|obuntu-ai selection|obuntu-ai vision|obuntu-quick-actions|obuntu-awake menu|obuntu-diag --interactive
obuntu-voice toggle|obuntu-voice always-on toggle|obuntu-tailscale menu|obuntu-share|obuntu-clipboard pick|obuntu-menu emoji
obuntu-transcode|obuntu-voice-models|obuntu-ai panel|obuntu-ai threads open|obuntu-ai route|obuntu-ai-workspace local
obuntu-computer browser launch|obuntu-computer pilot panel|obuntu-computer macro record --gui|obuntu-ai triage
obuntu-ai-workspace sandbox|obuntu-dictate setup|obuntu-dock set autohide toggle|obuntu-bar set autohide toggle
obuntu-toggle nightlight|obuntu-toggle presentation|obuntu-clipboard wipe|obuntu-window float-pin|obuntu-window aspect
obuntu-window close-all|obuntu-window desktop|obuntu-input touchpad toggle|obuntu-input touchscreen toggle
obuntu-notify-ctl center|obuntu-notify-ctl restore|obuntu-notify-ctl dismiss-all|obuntu-notify-ctl dnd toggle
obuntu-capture region|obuntu-capture monitor|obuntu-capture window|obuntu-capture region --edit|obuntu-capture edit
obuntu-capture record|obuntu-capture record-no-audio|obuntu-capture ocr|obuntu-capture qr|obuntu-capture color
obuntu-capture purge|obuntu-capture record-mic|obuntu-capture record-webcam|obuntu-reminder set|obuntu-reminder show
obuntu-reminder clear|obuntu-setup gpu|obuntu-setup audio|obuntu-setup bluetooth|obuntu-setup power|obuntu-setup mem
obuntu-security fde|obuntu-osd fine-steps toggle|obuntu-osd kbd toggle|obuntu-gpu-mode|obuntu-gpu|obuntu-speedtest network
obuntu-speedtest disk|obuntu-setup plugins|obuntu-setup git|obuntu-setup input|obuntu-voice-models setup --panel
obuntu-setup profile|obuntu-setup ai-policy|obuntu-sync menu|obuntu-default-apps|obuntu-apps-setup|obuntu-enterprise
obuntu-policy|obuntu-security audit|obuntu-security evidence|obuntu-setup pro|obuntu-setup qualys|obuntu-trivy menu
obuntu-security ssh|obuntu-setup fingerprint|obuntu-setup fido2|obuntu-security tpm|obuntu-security firewall
obuntu-security apparmor|obuntu-security docker|obuntu-security sudo|obuntu-security login|obuntu-security usb
obuntu-clipboard redact|obuntu-privacy camera toggle|obuntu-setup edit-hypr|obuntu-setup edit-foot|obuntu-setup keyboard
obuntu-hotkeys open|obuntu-input-method|obuntu-setup timezone|obuntu-setup locale|obuntu-formats|obuntu-network
obuntu-setup network|obuntu-connect connect|obuntu-connect remote|obuntu-remote menu|obuntu-setup dns-select
obuntu-setup hostname|obuntu-setup wifi-qr|obuntu-wifi portal|obuntu-vpn|obuntu-vpn import|obuntu-pkg interactive-install
obuntu-appimage pick-add|obuntu-deb-install|obuntu-webapp menu|obuntu-install-item ollama|obuntu-install-item whisper
obuntu-install-item openwhispr|obuntu-ai-setup|obuntu-ai-setup antigravity|obuntu-ai-setup claude|obuntu-ai-setup codex
obuntu-ai-setup gemini|obuntu-ai-setup opencode|obuntu-ai-setup cursor|obuntu-ai-setup kiro|obuntu-ai-setup copilot
obuntu-install-item aider|obuntu-install-item pi-agent|obuntu-install-item t3-code|obuntu-webapp launch claude
obuntu-webapp launch chatgpt|obuntu-install-item gh|obuntu-install-item docker.io|obuntu-install-item podman
obuntu-install-item ansible|obuntu-install-item postgresql-client|obuntu-install-item redis-tools|obuntu-install-item lynis
obuntu-tailscale install|obuntu-install-item keepassxc|obuntu-install-item 1password|obuntu-install-item remmina
obuntu-install-item obuntu-gliff|obuntu-install-item usbguard|obuntu-install-item aide|obuntu-webapp install-presets
obuntu-scaffold menu|obuntu-project|obuntu-dev menu|obuntu-install-item rust|obuntu-install-item dotnet
obuntu-install-item golang-go|obuntu-install-item openjdk-21-jdk|obuntu-install-item python-uv|obuntu-install-item mise
obuntu-install-item clang|obuntu-install-item qemu-kvm|obuntu-ssh-github|obuntu-tui|obuntu-dev db menu
obuntu-install-item ruby|obuntu-install-item node|obuntu-install-item bun|obuntu-install-item deno|obuntu-install-item php
obuntu-install-item elixir|obuntu-install-item zig|obuntu-install-item ocaml|obuntu-install-item clojure
obuntu-install-item scala|obuntu-install-item kotlin|obuntu-install-item hyprscrolling|obuntu-install-item neovim
obuntu-install-item helix|obuntu-install-item vscode|obuntu-install-item zed|obuntu-install-item zen
obuntu-install-item firefox|obuntu-install-item chromium-browser|obuntu-install-item google-chrome|obuntu-install-item brave
obuntu-install-item signal|obuntu-install-item slack|obuntu-install-item dropbox|obuntu-install-item bitwarden
obuntu-install-item notion|obuntu-restart audio|obuntu-restart wifi|obuntu-restart bluetooth|obuntu-restart bar
obuntu-restart input|obuntu-restart nightlight|obuntu-install-item steam|obuntu-install-item lutris|obuntu-install-item heroic
obuntu-install-item retroarch|obuntu-install-item moonlight|obuntu-install-item sunshine|obuntu-install-item geforce-now
obuntu-install-item xbox-cloud|obuntu-install-item minecraft|obuntu-pkg interactive-remove|obuntu-appimage pick-remove
obuntu-tailscale remove|obuntu-webapp remove|obuntu-security purge-gnome|obuntu-remove-apps|obuntu-update --interactive
obuntu-setup firmware|hyprctl reload|/usr/local/lib/obuntu/sh/init-user.sh|obuntu-setup ntp|obuntu-kernel
obuntu-setup docs-ceplus|xdg-open https://obuntu.dev/|xdg-open https://obuntu.dev/share/|xdg-open https://wiki.hypr.land/
xdg-open https://github.com/obuntu-os/obuntu|obuntu-menu about|hyprlock|systemctl suspend|hyprctl dispatch exit
obuntu-setup disk-space|obuntu-recovery menu|systemctl reboot|systemctl reboot --firmware-setup|systemctl poweroff
obuntu-hibernate now|obuntu-hibernate setup|obuntu-hibernate remove
"""
BEFORE_PREFIXES = ["obuntu-task "]   # obuntu-task '<title>' '<cmd>' items: checked by the command inside


def load():
    return json.loads(MENU.read_text())


def items(data):
    for mid, m in data["menus"].items():
        for it in m["items"]:
            yield mid, it


def item_commands(it):
    """Yield every executable command on an item (either top-level action or choices[].cmd)."""
    if it.get("action"):
        yield it["action"]
    for ch in it.get("choices") or []:
        if ch.get("cmd"):
            yield ch["cmd"]


def bindings() -> dict:
    """'Super+Ctrl+N' -> the command it runs."""
    out = {}
    mods = {"$mod": "Super", "SUPER": "Super", "CTRL": "Ctrl", "CONTROL": "Ctrl", "ALT": "Alt", "SHIFT": "Shift"}
    order = ["Super", "Ctrl", "Shift", "Alt"]
    for ln in BINDINGS.read_text().splitlines():
        if re.match(r"^\s*bindr\s*=", ln):
            continue                              # key-release half of a press/release pair
        m = re.match(r"^\s*bind[a-z]*\s*=\s*([^,]*),\s*([^,]+),\s*exec,\s*(.*?)(?:\s+#.*)?$", ln)
        if not m:
            continue
        ms = sorted({mods.get(x, x) for x in m.group(1).split()}, key=lambda x: order.index(x) if x in order else 9)
        key = {"Print": "PrtSc", "Return": "Enter", "space": "Space", "escape": "Escape"}.get(m.group(2).strip(), m.group(2).strip())
        out["+".join(ms + [key[0].upper() + key[1:] if len(key) == 1 else key])] = m.group(3).strip()
    return out


class MenuTests(unittest.TestCase):
    def test_universal_copy_paste_targets_active_window(self):
        # Hyprland's sendshortcut window arg is a regex; the literal 'activewindow' matches nothing,
        # so the keystroke was dropped. An empty window argument means the focused window.
        txt = BINDINGS.read_text()
        for mods, key, sc in (("", "C", "CTRL, Insert"), (" SHIFT", "V", "SHIFT, Insert")):
            self.assertRegex(txt, rf"(?m)^bind = \$mod{mods}, {key}, sendshortcut, {sc}, +# @desc")
        self.assertRegex(txt, r"(?m)^bind = \$mod, V, exec, obuntu-clipboard pick-paste +# @desc")
        self.assertNotIn("sendshortcut, CTRL, Insert, activewindow", txt)

    def setUp(self):
        self.data = load()
        self.menus = self.data["menus"]

    def test_root_is_the_nine_jobs(self):
        self.assertEqual([it["label"] for it in self.menus["root"]["items"]], GROUPS)

    def test_every_level_is_short(self):
        for mid, m in self.menus.items():
            self.assertLessEqual(len(m["items"]), 13, mid)

    def test_submenus_and_parents_exist(self):
        for mid, it in items(self.data):
            if "submenu" in it:
                self.assertIn(it["submenu"], self.menus, (mid, it["id"]))
            else:
                has_action = bool(it.get("action"))
                has_choices = isinstance(it.get("choices"), list) and len(it["choices"]) > 0
                self.assertTrue(has_action or has_choices, (mid, it["id"]))
        for mid, m in self.menus.items():
            if mid != "root":
                self.assertIn(m.get("parent"), self.menus, mid)

    def test_no_duplicate_actions(self):
        seen = {}
        for mid, it in items(self.data):
            for a in item_commands(it):
                if not a or a in SHARED_ACTIONS:
                    continue
                self.assertNotIn(a, seen, f"{a!r} in both {seen.get(a)} and {mid}")
                seen[a] = mid

    def test_choices_are_valid_and_commands_exist(self):
        import shlex
        bin_dir = SHARE.parents[1] / "local" / "bin"
        rust_dir = SHARE.parents[3] / "rust"
        sys_cmds = {"hyprctl", "hyprlock", "systemctl", "xdg-open", "jq", "pgrep", "[", "/usr/local/lib/obuntu/sh/init-user.sh"}
        choice_items = 0
        for mid, it in items(self.data):
            if "choices" in it:
                choice_items += 1
                choices = it["choices"]
                self.assertIsInstance(choices, list, (mid, it["id"]))
                self.assertGreaterEqual(len(choices), 2, (mid, it["id"]))
                seen_vals = set()
                seen_lbls = set()
                for ch in choices:
                    val = str(ch.get("value", "")).strip().lower()
                    lbl = str(ch.get("label", "")).strip()
                    cmd = str(ch.get("cmd", "")).strip()
                    self.assertTrue(val, f"{mid}:{it['id']} choice missing value")
                    self.assertTrue(lbl, f"{mid}:{it['id']} choice missing label")
                    self.assertTrue(cmd, f"{mid}:{it['id']} choice {val} missing cmd")
                    self.assertNotIn(val, seen_vals, f"{mid}:{it['id']} duplicate choice value {val!r}")
                    self.assertNotIn(lbl.lower(), seen_lbls, f"{mid}:{it['id']} duplicate choice label {lbl!r}")
                    seen_vals.add(val)
                    seen_lbls.add(lbl.lower())
            for cmd in item_commands(it):
                toks = shlex.split(cmd)
                self.assertTrue(toks, (mid, it["id"]))
                exe = toks[0]
                if exe == "obuntu-task":
                    inner = shlex.split(toks[-1])
                    self.assertTrue(inner, (mid, it["id"], cmd))
                    exe = inner[0]
                self.assertTrue((bin_dir / exe).is_file() or (rust_dir / exe).is_dir() or exe in sys_cmds,
                                f"{mid}:{it['id']} unknown command {exe!r} in {cmd!r}")
        self.assertGreaterEqual(choice_items, 10)

    def test_every_old_action_is_still_reachable(self):
        acts = {cmd for _, it in items(self.data) for cmd in item_commands(it)}
        joined = "\n".join(acts)
        # Deliberate replacements (the old action still works from the command line)
        replaced = {
            "obuntu-setup edit-foot": "obuntu-setup edit-terminal",   # Ghostty is the terminal
            "obuntu-theme-set --mode toggle": "obuntu-theme-set --mode dark",
            "obuntu-toggle dock": "obuntu-dock visibility off",
            "obuntu-dock set autohide toggle": "obuntu-dock visibility autohide",
            "obuntu-bar toggle": "obuntu-bar visibility off",
            "obuntu-bar set autohide toggle": "obuntu-bar visibility autohide",
            "obuntu-toggle presentation": "obuntu-notify-ctl quiet presentation",
            "obuntu-notify-ctl dnd toggle": "obuntu-notify-ctl quiet dnd",
            "obuntu-privacy camera toggle": "obuntu-privacy camera off",
        }
        for a in [x for line in BEFORE.strip().splitlines() for x in line.split("|")]:
            a = replaced.get(a, a)
            self.assertIn(a, acts | ({a} if a in joined else set()), a)

    def test_old_menu_ids_still_open_something(self):
        aliases = self.data.get("aliases", {})
        for mid in EXTERNAL_IDS:
            target = mid if mid in self.menus else aliases.get(mid)
            if mid == "apps":
                continue                         # the app list, handled by the launcher itself
            self.assertIn(target, self.menus, mid)

    def test_labels_say_what_happens(self):
        for mid, it in items(self.data):
            lbl = it["label"]
            self.assertNotRegex(lbl, r"->|→|\(Toggle\)|Super\+|Ctrl\+|Alt\+", (mid, lbl))   # shortcuts go in "hint"
            self.assertLessEqual(len(lbl), 52, (mid, lbl))

    def test_shortcut_hints_match_the_key_bindings(self):
        b = bindings()
        for mid, it in items(self.data):
            h = it.get("hint")
            if not h:
                continue
            self.assertIn(h, b, f"{mid}:{it['id']} hint {h} isn't a key binding")
            cmd, act = b[h], it.get("action", "")
            same_tool = {"obuntu-dictate": "obuntu-voice"}         # Alt+Space: the voice key
            tool = lambda c: same_tool.get(c.split()[0], c.split()[0])
            same = cmd == act or tool(cmd) == tool(act) or ("exec " + act) in cmd
            self.assertTrue(same, f"{mid}:{it['id']} hint {h} runs {cmd!r}, the item runs {act!r}")

    def test_toggles_show_state(self):
        with_state = {it["id"] for _, it in items(self.data) if it.get("state")}
        for must in ("dock", "bar_toggle", "nightlight", "notif_dnd", "touchpad", "camera", "screensaver",
                     "window_layout_mode", "window_focus", "perf_mode", "perf_zram", "wifi_powersave"):
            self.assertIn(must, with_state)

    def test_secure_boot_is_under_privacy(self):
        self.assertIn("obuntu-secureboot", [it.get("action") for it in self.menus["privacy"]["items"]])

    def test_phone_companion_is_under_connect_not_the_ai_hub(self):
        # The phone companion is not an AI feature: Super+Space, Connect opens its panel and shows On/Off; Super+Shift+P too.
        it = next(i for i in self.menus["setup.network"]["items"] if i["id"] == "net_phone")
        self.assertEqual(it["action"], "obuntu-phone open")
        self.assertEqual(it.get("state"), "obuntu-phone state")
        self.assertEqual(it.get("hint"), "Super+Shift+P")
        self.assertEqual(bindings().get("Super+Shift+P"), "obuntu-phone open")

    def test_printscreen_snips_an_area(self):
        # The owner asked for PrtSc on its own to select an area (snipping tool); the menu is Ctrl+Shift+PrtSc.
        self.assertEqual(bindings().get("PrtSc"), "obuntu-capture region")
        self.assertEqual(bindings().get("Ctrl+Shift+PrtSc"), "obuntu-menu capture")
        self.assertIn(self.data["aliases"].get("capture", "capture"), self.menus)

    def test_all_apps_grid_is_under_apps_and_the_command_knows_it(self):
        # Super+Space, Apps, All apps opens the icon grid (`obuntu-menu grid`, the shell's appgrid); right-click options
        # work on every row and tile (see tests/qml-smoke.sh)
        it = next(i for i in self.menus["apps.menu"]["items"] if i["id"] == "apps_grid")
        self.assertEqual(it["action"], "obuntu-menu grid")
        import subprocess
        out = subprocess.run([_sys.executable, str(SHARE.parents[1] / "local" / "bin" / "obuntu-menu"), "--help"], capture_output=True, text=True).stdout
        self.assertIn("obuntu-menu grid", out)
        self.assertIn('"appgrid", "toggle"', (SHARE.parents[1] / "local" / "bin" / "obuntu-menu").read_text())
        qs = SHARE / "quickshell"
        self.assertIn('target: "appgrid"', (qs / "overlays" / "AppGrid.qml").read_text())
        self.assertIn("AppGrid {", (qs / "shell.qml").read_text() + (qs / "Late.qml").read_text())

    def test_all_apps_grid_rows_do_not_stretch_and_assign_shortcut_sticks_in_capture(self):
        qs = SHARE / "quickshell"
        grid = (qs / "overlays" / "AppGrid.qml").read_text()
        # header and footer RowLayouts must not take the free height (a nested layout fills by default),
        # or the tile grid is squeezed to a clipped strip and tiles cannot be right-clicked
        self.assertGreaterEqual(grid.count("Layout.fillHeight: false"), 2)
        self.assertIn("function layout(): string", grid)
        sp = (qs / "panels" / "ShortcutsPanel.qml").read_text()
        self.assertIn("assignSettle", sp)
        self.assertIn("pendingAssign", sp)
        self.assertIn("sp.startCapture();", sp.split("function assign(")[1].split("IpcHandler")[0])

    def test_apps_visual_grid_is_integrated_in_menu_overlay_and_dock_stays_clean(self):
        # Obuntu Dock stays clean (logo + user pins only): no separate 9-dot App Grid button or toggle row
        bar_ids = {i["id"] for i in self.menus["look.bars"]["items"]}
        self.assertNotIn("dock_apps_button", bar_ids)
        qs = SHARE / "quickshell"
        dock_qml = (qs / "panels" / "Dock.qml").read_text()
        self.assertNotIn("appGridBtn", dock_qml)
        self.assertNotIn("apps_button", dock_qml)

        # Visual App Icon Grid lives inside MenuOverlay when currentMenuId === "apps" && trimmedQuery === ""
        # so users can go back to root AND use full Unified Spotlight seamlessly without being locked in.
        menu_qml = (qs / "overlays" / "MenuOverlay.qml").read_text()
        self.assertNotIn("openAppGridRequested", menu_qml)
        self.assertIn('readonly property bool appsGridActive: overlay.currentMenuId === "apps" && overlay.trimmedQuery === ""', menu_qml)
        self.assertIn("property var menuHistory: []", menu_qml)
        self.assertIn("id: appGridView", menu_qml)
        self.assertIn("appQuickActions", menu_qml)
        self.assertGreaterEqual(menu_qml.count("Layout.fillHeight: false"), 5)
        obuntu_menu = (SHARE.parents[1] / "local" / "bin" / "obuntu-menu").read_text()
        self.assertIn('if arg == "grid":', obuntu_menu)
        self.assertIn('arg == "apps" or arg in load_menus()', obuntu_menu)


if __name__ == "__main__":
    unittest.main()
