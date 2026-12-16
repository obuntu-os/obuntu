"""
The Obuntu agent layer switch (obuntu-agent-layer on | off | status | uinput ...).

The agent layer is optional and OFF by default. "on" turns on, for this user only:
  1. obuntu-agentd.service (systemd user unit, in obuntu-agent.slice): the live desktop model;
  2. toolkit accessibility, so apps expose their AT-SPI trees:
       - GNOME/GTK: gsettings org.gnome.desktop.interface toolkit-accessibility true
         (the previous value is saved and put back by "off");
       - Qt: QT_LINUX_ACCESSIBILITY_ALWAYS_ON=1, Chromium/Electron: ACCESSIBILITY_ENABLED=1,
         both in ~/.config/environment.d/60-obuntu-agent-layer.conf (apps started after the next
         login) and in the systemd user manager's environment (services started from now on).
     Chromium's --force-renderer-accessibility is only passed where Obuntu already launches the
     browser with flags (obuntu-launch browser with browser control on); no new flag files.
"off" reverts exactly what "on" changed and nothing else. State: ~/.local/state/obuntu/agent-layer.json.

"uinput on|off" (root only, separate and optional) gives the obuntu-agent group rw access to
/dev/uinput through an ACL (never world-writable, nobody is added to the group).
"""
from __future__ import annotations

import json
import os
import pathlib
import shutil
import subprocess
import time
from typing import Any, Callable

UNIT = "obuntu-agentd.service"
ENV_NAME = "60-obuntu-agent-layer.conf"
MARK = "# Written by obuntu-agent-layer (Obuntu agent layer). `obuntu-agent-layer off` removes this file."
ENV = {"QT_LINUX_ACCESSIBILITY_ALWAYS_ON": "1", "ACCESSIBILITY_ENABLED": "1"}
GSCHEMA, GKEY = "org.gnome.desktop.interface", "toolkit-accessibility"
UINPUT_GROUP = "obuntu-agent"
UINPUT_RULE_SRC = pathlib.Path("/usr/share/obuntu/agent-layer/70-obuntu-agent-uinput.rules")
UINPUT_RULE_DST = pathlib.Path("/etc/udev/rules.d/70-obuntu-agent-uinput.rules")
CHROMIUM_NOTE = ("Chromium/Electron: ACCESSIBILITY_ENABLED=1 for apps started after the next login; "
                 "obuntu-launch already adds --force-renderer-accessibility when browser control is on. "
                 "No other browser flag files are written.")

Runner = Callable[[list[str]], tuple[int, str]]


def run(argv: list[str]) -> tuple[int, str]:
    if not shutil.which(argv[0]):
        return 127, f"{argv[0]} not installed"
    try:
        r = subprocess.run(argv, capture_output=True, text=True, timeout=30)
        return r.returncode, (r.stdout or "") + (r.stderr or "")
    except (OSError, subprocess.TimeoutExpired) as e:
        return 1, type(e).__name__


class Layer:
    def __init__(self, runner: Runner = run, home: pathlib.Path | None = None,
                 policy: Callable[[], dict[str, Any]] | None = None,
                 daemon_status: Callable[[], dict[str, Any] | None] | None = None) -> None:
        self.r = runner
        home = home or pathlib.Path.home()
        cfg = pathlib.Path(os.environ.get("XDG_CONFIG_HOME") or home / ".config")
        st = pathlib.Path(os.environ.get("XDG_STATE_HOME") or home / ".local/state")
        self.env_file = cfg / "environment.d" / ENV_NAME
        self.state_file = st / "obuntu" / "agent-layer.json"
        self.policy = policy or _computer_policy
        self.daemon_status = daemon_status or _daemon_status

    # -- state ----------------------------------------------------------
    def state(self) -> dict[str, Any]:
        try:
            d = json.loads(self.state_file.read_text())
            return d if isinstance(d, dict) else {}
        except (OSError, ValueError):
            return {}

    def _save(self, d: dict[str, Any]) -> None:
        self.state_file.parent.mkdir(parents=True, exist_ok=True)
        tmp = self.state_file.with_suffix(".tmp")
        tmp.write_text(json.dumps(d, indent=1))
        os.replace(tmp, self.state_file)

    def _gget(self) -> str | None:
        rc, out = self.r(["gsettings", "get", GSCHEMA, GKEY])
        v = out.strip()
        return v if rc == 0 and v in ("true", "false") else None

    def env_file_ours(self) -> bool:
        try:
            return self.env_file.read_text().startswith(MARK)
        except OSError:
            return False

    def blocked(self) -> str:
        p = self.policy()
        if p.get("enabled") is False:
            try:
                from ai import providers as ap  # type: ignore
                who = ap.managed_label("ai.computer_control")
            except Exception:
                who = ""
            if who:
                return f"computer control for AI is off: s{who[1:]}"
            return "computer control is disabled in /etc/obuntu/ai-policy.toml ([computer].enabled = false)"
        if p.get("agent_layer") is False:
            return "the agent layer is disabled in /etc/obuntu/ai-policy.toml ([computer].agent_layer = false)"
        return ""

    # -- commands -------------------------------------------------------
    def on(self) -> tuple[bool, list[str]]:
        why = self.blocked()
        if why:
            return False, [why]
        msgs: list[str] = []
        st = self.state()
        saved = st.get("saved") or {}
        if "toolkit_accessibility" not in saved:
            saved["toolkit_accessibility"] = self._gget()
        st.update(enabled=True, since=int(time.time()), saved=saved)
        self._save(st)   # saved first, so "off" can undo a half-finished "on"

        prev = saved.get("toolkit_accessibility")
        if prev is None:
            msgs.append("GTK accessibility: gsettings unavailable, skipped")
        elif prev != "true":
            rc, _ = self.r(["gsettings", "set", GSCHEMA, GKEY, "true"])
            msgs.append("GTK accessibility: on" if rc == 0 else "GTK accessibility: could not be set")
        else:
            msgs.append("GTK accessibility: was already on (left as is)")

        if self.env_file.exists() and not self.env_file_ours():
            msgs.append(f"{self.env_file} exists and is not ours: left untouched")
        else:
            self.env_file.parent.mkdir(parents=True, exist_ok=True)
            body = MARK + "\n" + "".join(f"{k}={v}\n" for k, v in ENV.items())
            tmp = self.env_file.with_suffix(".tmp")
            tmp.write_text(body)
            os.chmod(tmp, 0o644)
            os.replace(tmp, self.env_file)
            msgs.append("Qt/Chromium/Electron accessibility: on for apps started after the next login")
        self.r(["systemctl", "--user", "set-environment", *[f"{k}={v}" for k, v in ENV.items()]])

        rc, out = self.r(["systemctl", "--user", "enable", "--now", UNIT])
        if rc != 0:
            msgs.append(f"obuntu-agentd could not start: {out.strip()[:200]}")
            return False, msgs
        msgs.append("obuntu-agentd: running (starts at login while the layer is on)")
        msgs.append(CHROMIUM_NOTE)
        return True, msgs

    def off(self) -> tuple[bool, list[str]]:
        msgs: list[str] = []
        ok = True
        rc, out = self.r(["systemctl", "--user", "disable", "--now", UNIT])
        if rc != 0 and "not loaded" not in out and "does not exist" not in out:
            ok = False
            msgs.append(f"obuntu-agentd could not be stopped: {out.strip()[:200]}")
        else:
            msgs.append("obuntu-agentd: stopped and disabled")
        if self.env_file_ours():
            self.env_file.unlink()
            msgs.append("Qt/Chromium/Electron accessibility variables: removed (apps started after the next login)")
        self.r(["systemctl", "--user", "unset-environment", *ENV])
        st = self.state()
        prev = (st.get("saved") or {}).get("toolkit_accessibility")
        if prev == "false" and self._gget() == "true":
            rc, _ = self.r(["gsettings", "set", GSCHEMA, GKEY, "false"])
            msgs.append("GTK accessibility: restored to off" if rc == 0 else "GTK accessibility: could not be restored")
        elif prev is not None:
            msgs.append(f"GTK accessibility: left {prev} (as it was before)")
        self._save({"enabled": False, "since": int(time.time())})
        return ok, msgs

    def status(self) -> dict[str, Any]:
        _, enabled = self.r(["systemctl", "--user", "is-enabled", UNIT])
        _, active = self.r(["systemctl", "--user", "is-active", UNIT])
        st = self.state()
        d: dict[str, Any] = {
            "on": bool(st.get("enabled")),
            "daemon_enabled": enabled.strip() or "unknown",
            "daemon_active": active.strip() or "unknown",
            "toolkit_accessibility": self._gget(),
            "env_file": str(self.env_file) if self.env_file_ours() else None,
            "blocked_by_policy": self.blocked() or None,
            "uinput_rule": UINPUT_RULE_DST.exists(),
            "chromium": CHROMIUM_NOTE,
        }
        ds = self.daemon_status()
        if ds:
            d["daemon"] = {k: ds.get(k) for k in ("pid", "rss_kb", "backoff", "walks", "walk_ms_avg", "windows",
                                                  "atspi_events", "hyprland", "vsock_port")}
        return d

    # -- optional uinput access (root) ------------------------------------
    def uinput(self, action: str, *, euid: int | None = None) -> tuple[bool, list[str]]:
        if (os.geteuid() if euid is None else euid) != 0:
            return False, [f"needs root: sudo obuntu-agent-layer uinput {action}"]
        if action == "on":
            if not UINPUT_RULE_SRC.is_file():
                return False, [f"missing {UINPUT_RULE_SRC}"]
            if not shutil.which("setfacl"):
                return False, ["the rule needs setfacl: sudo apt install acl"]
            rc, _ = self.r(["getent", "group", UINPUT_GROUP])
            if rc != 0:
                rc, out = self.r(["groupadd", "--system", UINPUT_GROUP])
                if rc != 0:
                    return False, [f"groupadd failed: {out.strip()[:200]}"]
            UINPUT_RULE_DST.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(UINPUT_RULE_SRC, UINPUT_RULE_DST)
            os.chmod(UINPUT_RULE_DST, 0o644)
        elif action == "off":
            UINPUT_RULE_DST.unlink(missing_ok=True)
            self.r(["setfacl", "-x", f"g:{UINPUT_GROUP}", "/dev/uinput"])
        else:
            return False, ["usage: obuntu-agent-layer uinput on|off"]
        self.r(["udevadm", "control", "--reload"])
        self.r(["udevadm", "trigger", "--subsystem-match=misc", "--sysname-match=uinput"])
        if action == "on":
            return True, [f"/dev/uinput: rw for group {UINPUT_GROUP} (ACL); nobody is in that group yet.",
                          f"Add an account only if you want it: sudo usermod -aG {UINPUT_GROUP} ACCOUNT"]
        return True, ["/dev/uinput: obuntu-agent access removed (the group is kept, empty or not)"]


def _computer_policy() -> dict[str, Any]:
    try:
        from ai import providers as ap
        return ap.load_computer_policy()
    except Exception:
        return {}


def _daemon_status() -> dict[str, Any] | None:
    try:
        from computer import agentd_client
        if not agentd_client.available(refresh=True):
            return None
        return agentd_client.call("status", timeout=1.0)
    except Exception:
        return None
