#!/usr/bin/env python3
"""Obuntu agent layer (obuntu-agentd + obuntu-agent-layer) live end-to-end proof INSIDE a throwaway VM.

Runs inside a disposable Obuntu KVM clone built by tools/vm/obuntu_vm.py (never on a real desktop).
Uses a self-contained GTK3 test window (via ctypes against libgtk-3.so.0, which ships on every Obuntu
system) with a real button, an editable text entry, a masked password entry, and dynamically added/removed
widgets so Hyprland IPC events and AT-SPI2 events fire for real:

  A  obuntu-agent-layer on -> obuntu-agentd.service active, 0600 socket in 0700 dir, ping & status
  B  live Hyprland socket2 events: open, focus, title, floating move (window-relative stitching), close
  C  live AT-SPI2 caching, global coordinates, password redaction (<HIDDEN_PASSWORD>), remote redaction,
     background event-driven re-walks, and event-driven wait_for (element exists / gone)
  D  act: AT-SPI2 invoke, set_text (verified on widget + snapshot), stale ref rejection, password refusal,
     dispatcher allowlist (refuses exec/pass/sendshortcut/exit/killactive and arg injection)
  E  safety gates: Pilot abort and pause flags refuse act
  F  live latency measurements (cold get_hyprland_context + collect_atspi_elements vs warm agentd snapshot,
     300 ms Hyprland-refresh snapshot, event-driven wait_for window/element latencies, RSS & idle CPU)
  G  clean shutdown: obuntu-agent-layer off stops service, removes socket/env file, restores gsettings

    python3 agent_layer_e2e.py [--out DIR]
    (internal) python3 agent_layer_e2e.py --probe-app --title T --prgname P --state FILE
"""
from __future__ import annotations

import argparse
import ctypes
import json
import os
import pathlib
import select
import shutil
import socket
import stat
import statistics
import subprocess
import sys
import tempfile
import threading
import time
from typing import Any

sys.path.insert(0, "/usr/local/lib/obuntu")
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))

import vm_guard  # noqa: E402

RESULTS: list[dict[str, Any]] = []
SECRET_PW = "SuperSecret99!"


def check(name: str, ok: bool, detail: str = "") -> bool:
    RESULTS.append({"check": name, "ok": bool(ok), "detail": str(detail)[:300]})
    print(("PASS " if ok else "FAIL ") + name + (f"  [{str(detail)[:200]}]" if detail and not ok else ""), flush=True)
    return bool(ok)


def percentile(vals: list[float], p: float) -> float:
    if not vals:
        return 0.0
    s = sorted(vals)
    idx = (len(s) - 1) * p
    lo = int(idx)
    hi = min(lo + 1, len(s) - 1)
    frac = idx - lo
    return s[lo] * (1.0 - frac) + s[hi] * frac


def stats_ms(vals: list[float]) -> dict[str, float]:
    if not vals:
        return {"n": 0, "median_ms": 0.0, "p90_ms": 0.0, "min_ms": 0.0, "max_ms": 0.0}
    return {
        "n": len(vals),
        "median_ms": round(statistics.median(vals), 2),
        "p90_ms": round(percentile(vals, 0.90), 2),
        "min_ms": round(min(vals), 2),
        "max_ms": round(max(vals), 2),
    }


def cpu_ticks(pid: int) -> int:
    fields = pathlib.Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    return int(fields[11]) + int(fields[12])


# ---------------------------------------------------------------------------
# Self-contained GTK3 accessible probe window (runs as a child process)
# ---------------------------------------------------------------------------

def run_probe_app(title: str, prgname: str, state_path: pathlib.Path) -> int:
    gtk = ctypes.CDLL("libgtk-3.so.0")
    atk = ctypes.CDLL("libatk-1.0.so.0")
    gobj = ctypes.CDLL("libgobject-2.0.so.0")
    glib = ctypes.CDLL("libglib-2.0.so.0")

    glib.g_set_prgname.argtypes = [ctypes.c_char_p]
    glib.g_set_prgname(prgname.encode("utf-8"))

    gtk.gtk_init.argtypes = [ctypes.c_void_p, ctypes.c_void_p]
    gtk.gtk_window_new.restype = ctypes.c_void_p
    gtk.gtk_window_new.argtypes = [ctypes.c_int]
    gtk.gtk_window_set_title.argtypes = [ctypes.c_void_p, ctypes.c_char_p]
    gtk.gtk_window_set_default_size.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_int]
    gtk.gtk_box_new.restype = ctypes.c_void_p
    gtk.gtk_box_new.argtypes = [ctypes.c_int, ctypes.c_int]
    gtk.gtk_container_add.argtypes = [ctypes.c_void_p, ctypes.c_void_p]
    gtk.gtk_box_pack_start.argtypes = [ctypes.c_void_p, ctypes.c_void_p, ctypes.c_int, ctypes.c_int, ctypes.c_uint]
    gtk.gtk_button_new_with_label.restype = ctypes.c_void_p
    gtk.gtk_button_new_with_label.argtypes = [ctypes.c_char_p]
    gtk.gtk_button_set_label.argtypes = [ctypes.c_void_p, ctypes.c_char_p]
    gtk.gtk_entry_new.restype = ctypes.c_void_p
    gtk.gtk_entry_set_text.argtypes = [ctypes.c_void_p, ctypes.c_char_p]
    gtk.gtk_entry_get_text.restype = ctypes.c_char_p
    gtk.gtk_entry_get_text.argtypes = [ctypes.c_void_p]
    gtk.gtk_entry_set_visibility.argtypes = [ctypes.c_void_p, ctypes.c_int]
    gtk.gtk_widget_show.argtypes = [ctypes.c_void_p]
    gtk.gtk_widget_show_all.argtypes = [ctypes.c_void_p]
    gtk.gtk_widget_destroy.argtypes = [ctypes.c_void_p]
    gtk.gtk_widget_get_accessible.restype = ctypes.c_void_p
    gtk.gtk_widget_get_accessible.argtypes = [ctypes.c_void_p]
    atk.atk_object_set_name.argtypes = [ctypes.c_void_p, ctypes.c_char_p]

    CLICK_CB = ctypes.CFUNCTYPE(None, ctypes.c_void_p, ctypes.c_void_p)
    TIMEOUT_CB = ctypes.CFUNCTYPE(ctypes.c_int, ctypes.c_void_p)
    gobj.g_signal_connect_data.restype = ctypes.c_ulong
    gobj.g_signal_connect_data.argtypes = [
        ctypes.c_void_p, ctypes.c_char_p, ctypes.c_void_p, ctypes.c_void_p, ctypes.c_void_p, ctypes.c_int,
    ]
    glib.g_timeout_add.restype = ctypes.c_uint
    glib.g_timeout_add.argtypes = [ctypes.c_uint, TIMEOUT_CB, ctypes.c_void_p]

    gtk.gtk_init(None, None)
    win = gtk.gtk_window_new(0)
    gtk.gtk_window_set_title(win, title.encode("utf-8"))
    gtk.gtk_window_set_default_size(win, 520, 320)

    box = gtk.gtk_box_new(1, 10)
    gtk.gtk_container_add(win, box)

    btn = gtk.gtk_button_new_with_label(b"Trigger Probe")
    gtk.gtk_box_pack_start(box, btn, 0, 0, 4)

    ent = gtk.gtk_entry_new()
    atk.atk_object_set_name(gtk.gtk_widget_get_accessible(ent), b"Notes Field")
    gtk.gtk_entry_set_text(ent, b"initial note")
    gtk.gtk_box_pack_start(box, ent, 0, 0, 4)

    pw = gtk.gtk_entry_new()
    atk.atk_object_set_name(gtk.gtk_widget_get_accessible(pw), b"Secret Password")
    gtk.gtk_entry_set_visibility(pw, 0)
    gtk.gtk_entry_set_text(pw, SECRET_PW.encode("utf-8"))
    gtk.gtk_box_pack_start(box, pw, 0, 0, 4)

    state: dict[str, Any] = {"clicks": 0, "dynamic": False, "entry_text": "initial note", "pw_intact": True}
    dyn_widget: list[int | None] = [None]

    def write_state() -> None:
        raw_ent = gtk.gtk_entry_get_text(ent)
        raw_pw = gtk.gtk_entry_get_text(pw)
        state["entry_text"] = raw_ent.decode("utf-8", "replace") if raw_ent else ""
        state["pw_intact"] = (raw_pw.decode("utf-8", "replace") if raw_pw else "") == SECRET_PW
        tmp = state_path.with_suffix(".tmp")
        tmp.write_text(json.dumps(state))
        os.replace(tmp, state_path)

    def add_dynamic(label: str = "Dynamic Ready") -> None:
        if dyn_widget[0] is not None:
            return
        w = gtk.gtk_button_new_with_label(label.encode("utf-8"))
        gtk.gtk_box_pack_start(box, w, 0, 0, 4)
        gtk.gtk_widget_show(w)
        dyn_widget[0] = w
        state["dynamic"] = True
        write_state()

    def remove_dynamic() -> None:
        if dyn_widget[0] is None:
            return
        gtk.gtk_widget_destroy(dyn_widget[0])
        dyn_widget[0] = None
        state["dynamic"] = False
        write_state()

    @CLICK_CB
    def on_clicked(_widget: Any, _data: Any) -> None:
        state["clicks"] += 1
        add_dynamic("Dynamic Ready")
        write_state()

    @CLICK_CB
    def on_changed(_widget: Any, _data: Any) -> None:
        write_state()

    @CLICK_CB
    def on_destroy(_widget: Any, _data: Any) -> None:
        gtk.gtk_main_quit()

    gobj.g_signal_connect_data(btn, b"clicked", ctypes.cast(on_clicked, ctypes.c_void_p), None, None, 0)
    gobj.g_signal_connect_data(ent, b"changed", ctypes.cast(on_changed, ctypes.c_void_p), None, None, 0)
    gobj.g_signal_connect_data(pw, b"changed", ctypes.cast(on_changed, ctypes.c_void_p), None, None, 0)
    gobj.g_signal_connect_data(win, b"destroy", ctypes.cast(on_destroy, ctypes.c_void_p), None, None, 0)

    stdin_fd = sys.stdin.fileno()
    os.set_blocking(stdin_fd, False)
    cmd_buf = bytearray()

    @TIMEOUT_CB
    def poll_stdin(_data: Any) -> int:
        r, _, _ = select.select([stdin_fd], [], [], 0)
        if not r:
            return 1
        try:
            chunk = os.read(stdin_fd, 4096)
        except BlockingIOError:
            return 1
        except OSError:
            gtk.gtk_main_quit()
            return 0
        if not chunk:
            gtk.gtk_main_quit()
            return 0
        cmd_buf.extend(chunk)
        while b"\n" in cmd_buf:
            idx = cmd_buf.index(b"\n")
            line = bytes(cmd_buf[:idx]).decode("utf-8", "replace").strip()
            del cmd_buf[:idx + 1]
            if line == "add":
                add_dynamic("Dynamic Ready")
            elif line.startswith("add "):
                add_dynamic(line[4:].strip())
            elif line == "remove":
                remove_dynamic()
            elif line.startswith("title "):
                gtk.gtk_window_set_title(win, line[6:].strip().encode("utf-8"))
            elif line.startswith("relabel "):
                gtk.gtk_button_set_label(btn, line[8:].strip().encode("utf-8"))
            elif line == "sync":
                write_state()
            elif line == "quit":
                gtk.gtk_main_quit()
                return 0
        return 1

    gtk.gtk_widget_show_all(win)
    write_state()
    glib.g_timeout_add(20, poll_stdin, None)
    gtk.gtk_main()
    return 0


class ProbeWindow:
    def __init__(self, title: str, prgname: str, state_path: pathlib.Path, env: dict[str, str]) -> None:
        self.title = title
        self.prgname = prgname
        self.state_path = state_path
        self.proc = subprocess.Popen(
            [sys.executable, str(pathlib.Path(__file__).resolve()), "--probe-app",
             "--title", title, "--prgname", prgname, "--state", str(state_path)],
            stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, env=env,
        )

    def send(self, cmd: str) -> None:
        assert self.proc.stdin is not None
        self.proc.stdin.write((cmd + "\n").encode("utf-8"))
        self.proc.stdin.flush()

    def state(self) -> dict[str, Any]:
        if not self.state_path.is_file():
            return {}
        try:
            return json.loads(self.state_path.read_text())
        except Exception:
            return {}

    def close(self) -> None:
        try:
            self.send("quit")
            self.proc.wait(timeout=4)
        except Exception:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=3)
            except Exception:
                self.proc.kill()


# ---------------------------------------------------------------------------
# E2E Driver
# ---------------------------------------------------------------------------

def sh(argv: list[str], *, env: dict[str, str] | None = None, timeout: float = 30.0) -> subprocess.CompletedProcess:
    return subprocess.run(argv, capture_output=True, text=True, env=env, timeout=timeout)


def setup_session_env() -> dict[str, str]:
    uid = os.getuid()
    rt = f"/run/user/{uid}"
    hypr_dir = pathlib.Path(rt) / "hypr"
    sigs = sorted(
        (d.name for d in hypr_dir.iterdir() if (d / ".socket2.sock").exists()),
        key=lambda n: (hypr_dir / n / ".socket2.sock").stat().st_mtime,
    ) if hypr_dir.is_dir() else []
    sig = sigs[-1] if sigs else ""
    env = dict(os.environ)
    env.update(
        XDG_RUNTIME_DIR=rt,
        DBUS_SESSION_BUS_ADDRESS=f"unix:path={rt}/bus",
        WAYLAND_DISPLAY="wayland-1",
        HYPRLAND_INSTANCE_SIGNATURE=sig,
        GTK_A11Y="atspi",
        GNOME_ACCESSIBILITY="1",
        ACCESSIBILITY_ENABLED="1",
        QT_LINUX_ACCESSIBILITY_ALWAYS_ON="1",
        NO_AT_BRIDGE="0",
        GDK_BACKEND="wayland",
    )
    os.environ.update(env)
    return env


def run_wait_bg(ad: Any, condition: dict[str, Any], within: float = 5.0) -> tuple[threading.Thread, dict[str, Any]]:
    box: dict[str, Any] = {}

    def _run() -> None:
        t0 = time.perf_counter()
        try:
            box["res"] = ad.wait_for(condition, within=within)
        except Exception as e:
            box["res"] = {"ok": False, "error": f"{type(e).__name__}: {e}"}
        box["elapsed_ms"] = (time.perf_counter() - t0) * 1000.0

    th = threading.Thread(target=_run, daemon=True)
    th.start()
    return th, box


def find_el(elements: list[dict[str, Any]], *, name: str = "", role: str = "") -> dict[str, Any] | None:
    for el in elements:
        if name and str(el.get("name", "")).lower() != name.lower():
            continue
        if role and str(el.get("role", "")).lower() != role.lower():
            continue
        return el
    return None


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", default="agent-layer-e2e")
    ap.add_argument("--probe-app", action="store_true")
    ap.add_argument("--title", default="AgentProbeOne")
    ap.add_argument("--prgname", default="obuntu-agent-probe")
    ap.add_argument("--state", type=pathlib.Path)
    args = ap.parse_args()

    if args.probe_app:
        return run_probe_app(args.title, args.prgname, args.state or pathlib.Path("/tmp/probe-state.json"))

    if not vm_guard.in_disposable_vm():
        print("REFUSING: agent_layer_e2e.py only runs inside a disposable Obuntu VM clone", file=sys.stderr)
        return 2

    out = pathlib.Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    env = setup_session_env()
    rt = pathlib.Path(env["XDG_RUNTIME_DIR"])
    work = pathlib.Path(tempfile.mkdtemp(prefix="agent-e2e-"))
    procs: list[ProbeWindow] = []
    metrics: dict[str, Any] = {}

    from computer import ABORT_FLAG_PATH, PAUSE_FLAG_PATH, agentd, agentd_client as ad, perception

    def cleanup() -> None:
        for p in procs:
            p.close()
        ABORT_FLAG_PATH.unlink(missing_ok=True)
        PAUSE_FLAG_PATH.unlink(missing_ok=True)
        shutil.rmtree(work, ignore_errors=True)

    try:
        # Ensure clean baseline (off)
        sh(["obuntu-agent-layer", "off"], env=env)
        time.sleep(0.4)

        # ---- Group A: Lifecycle, socket security, ping & status
        st0 = json.loads(sh(["obuntu-agent-layer", "status", "--json"], env=env).stdout or "{}")
        check("A  baseline agent layer is off", st0.get("on") is False and st0.get("daemon_active") != "active",
              json.dumps(st0))

        r_on = sh(["obuntu-agent-layer", "on"], env=env)
        check("A  obuntu-agent-layer on succeeds", r_on.returncode == 0, (r_on.stdout + r_on.stderr).strip())

        sock_path = rt / "obuntu" / "agentd.sock"
        deadline = time.monotonic() + 8.0
        while time.monotonic() < deadline and not sock_path.exists():
            time.sleep(0.1)

        svc_active = sh(["systemctl", "--user", "is-active", "obuntu-agentd.service"], env=env).stdout.strip()
        svc_enabled = sh(["systemctl", "--user", "is-enabled", "obuntu-agentd.service"], env=env).stdout.strip()
        check("A  obuntu-agentd.service is active and enabled",
              svc_active == "active" and svc_enabled == "enabled", f"active={svc_active} enabled={svc_enabled}")

        sock_ok = False
        sock_detail = "missing"
        if sock_path.exists():
            sst = sock_path.lstat()
            dst = sock_path.parent.stat()
            smode = sst.st_mode & 0o777
            dmode = dst.st_mode & 0o777
            sock_ok = stat.S_ISSOCK(sst.st_mode) and smode == 0o600 and dmode == 0o700 and sst.st_uid == os.getuid()
            sock_detail = f"sock={oct(smode)} dir={oct(dmode)} is_sock={stat.S_ISSOCK(sst.st_mode)}"
        check("A  agentd.sock is 0600 inside 0700 dir", sock_ok, sock_detail)

        ping_ans = ad.call("ping", timeout=2.0)
        check("A  ping answers ok proto=1", ping_ans.get("ok") is True and ping_ans.get("proto") == 1, json.dumps(ping_ans))

        st_ans = ad.call("status", timeout=2.0)
        check("A  status reports hyprland up and atspi_events on",
              st_ans.get("ok") is True and st_ans.get("hyprland") is True and st_ans.get("atspi_events") is True
              and int(st_ans.get("pid", 0)) > 0 and int(st_ans.get("rss_kb", 0)) > 0,
              json.dumps(st_ans))

        gs_on = sh(["gsettings", "get", "org.gnome.desktop.interface", "toolkit-accessibility"], env=env).stdout.strip()
        env_conf = pathlib.Path.home() / ".config/environment.d/60-obuntu-agent-layer.conf"
        check("A  gsettings toolkit-accessibility=true and env file written",
              gs_on == "true" and env_conf.is_file(), f"gs={gs_on} env_file={env_conf.exists()}")

        st_cli = json.loads(sh(["obuntu-agent-layer", "status", "--json"], env=env).stdout or "{}")
        check("A  obuntu-agent-layer status reports on with live daemon metrics",
              st_cli.get("on") is True and isinstance(st_cli.get("daemon"), dict) and st_cli["daemon"].get("pid") == st_ans.get("pid"),
              json.dumps(st_cli))

        # ---- Group B: Live Hyprland IPC events (open, focus, title, move, close)
        th_open, box_open = run_wait_bg(ad, {"window": {"title_contains": "AgentProbeOne"}, "state": "exists"}, within=8.0)
        time.sleep(0.15)
        p1 = ProbeWindow("AgentProbeOne", "obuntu-agent-probe", work / "p1.json", env)
        procs.append(p1)
        th_open.join(9.0)
        res_open = box_open.get("res", {})
        check("B  wait_for(window exists) resolves on live openwindow event",
              res_open.get("ok") is True and "AgentProbeOne" in str((res_open.get("matched") or {}).get("title", "")),
              json.dumps(res_open))

        snap1 = ad.call("snapshot", max_elements=65)
        addr1 = (snap1.get("active") or {}).get("address", "")
        aw_direct = json.loads(sh(["hyprctl", "activewindow", "-j"], env=env).stdout or "{}")
        check("B  snapshot active window matches Hyprland activewindow",
              bool(addr1) and addr1 == aw_direct.get("address") and snap1["active"].get("pid") == p1.proc.pid,
              f"snap={snap1.get('active')} direct={aw_direct.get('address')}/{aw_direct.get('pid')}")

        # Open second window and verify event-driven wait_for(focused)
        th_foc2, box_foc2 = run_wait_bg(ad, {"window": {"title_contains": "AgentProbeTwo"}, "state": "focused"}, within=8.0)
        time.sleep(0.15)
        p2 = ProbeWindow("AgentProbeTwo", "obuntu-agent-probe-two", work / "p2.json", env)
        procs.append(p2)
        th_foc2.join(9.0)
        res_foc2 = box_foc2.get("res", {})
        addr2 = (res_foc2.get("matched") or {}).get("address", "")
        check("B  wait_for(window focused) resolves when second window opens",
              res_foc2.get("ok") is True and bool(addr2) and addr2 != addr1,
              json.dumps(res_foc2))

        # Focus back to window 1 via act(op=focus) + wait_for
        th_foc1, box_foc1 = run_wait_bg(ad, {"window": {"address": addr1}, "state": "focused"}, within=5.0)
        time.sleep(0.1)
        t_foc_start = time.perf_counter()
        r_foc = ad.call("act", op="focus", window=addr1)
        th_foc1.join(6.0)
        foc_ms = (time.perf_counter() - t_foc_start) * 1000.0
        res_foc1 = box_foc1.get("res", {})
        check("B  act(focus) + wait_for(focused) switches active window immediately",
              r_foc.get("ok") is True and res_foc1.get("ok") is True and (res_foc1.get("matched") or {}).get("address") == addr1,
              f"act={r_foc} wait={res_foc1} ms={foc_ms:.1f}")

        # Live window title update via Hyprland windowtitlev2 event
        p1.send("title AgentProbeRenamed")
        renamed_ok = False
        for _ in range(30):
            s_chk = ad.call("snapshot", elements=False)
            if (s_chk.get("active") or {}).get("title") == "AgentProbeRenamed":
                renamed_ok = True
                break
            time.sleep(0.05)
        check("B  live windowtitlev2 updates snapshot title", renamed_ok,
              f"title={(ad.call('snapshot', elements=False).get('active') or {}).get('title')!r}")

        # Close window 2 and verify event-driven wait_for(gone) and no stale entry
        th_gone2, box_gone2 = run_wait_bg(ad, {"window": {"address": addr2}, "state": "gone"}, within=6.0)
        time.sleep(0.1)
        p2.close()
        procs.remove(p2)
        th_gone2.join(7.0)
        res_gone2 = box_gone2.get("res", {})
        snap_after_close = ad.call("snapshot", elements=False)
        addrs_after = [w.get("address") for w in snap_after_close.get("windows", [])]
        check("B  wait_for(window gone) resolves on close with no stale window",
              res_gone2.get("ok") is True and addr2 not in addrs_after,
              f"wait={res_gone2} windows={addrs_after}")

        # Float window 1, settle cache, move it, and verify stitched global coordinates shift without re-walk
        ad.call("act", op="dispatch", dispatcher="togglefloating", arg="")
        time.sleep(0.35)
        snap_before_move = ad.call("snapshot", max_elements=65)
        w_before = snap_before_move.get("active") or {}
        btn_before = find_el(snap_before_move.get("elements", []), name="Trigger Probe", role="button")
        walks_before_move = int(ad.call("status").get("walks", 0))

        ad.call("act", op="dispatch", dispatcher="moveactive", arg="120 80")
        time.sleep(0.35)
        snap_after_move = ad.call("snapshot", max_elements=65)
        w_after = snap_after_move.get("active") or {}
        btn_after = find_el(snap_after_move.get("elements", []), name="Trigger Probe", role="button")
        walks_after_move = int(ad.call("status").get("walks", 0))

        dx_win = int(w_after.get("x", 0)) - int(w_before.get("x", 0))
        dy_win = int(w_after.get("y", 0)) - int(w_before.get("y", 0))
        dx_btn = (int(btn_after["rect"]["x"]) - int(btn_before["rect"]["x"])) if (btn_before and btn_after) else -9999
        dy_btn = (int(btn_after["rect"]["y"]) - int(btn_before["rect"]["y"])) if (btn_before and btn_after) else -9999
        check("B  moving window stitches global element coords accurately without re-walk",
              bool(btn_before and btn_after) and (dx_win != 0 or dy_win != 0)
              and dx_btn == dx_win and dy_btn == dy_win and walks_after_move == walks_before_move,
              f"win_d=({dx_win},{dy_win}) btn_d=({dx_btn},{dy_btn}) walks={walks_before_move}->{walks_after_move}")

        # ---- Group C: Live AT-SPI2 elements, coordinates, redaction, caching & event-driven re-walks
        snap_c = ad.call("snapshot", max_elements=65)
        els_c = snap_c.get("elements", [])
        w_c = snap_c.get("active") or {}
        btn_el = find_el(els_c, name="Trigger Probe", role="button")
        ent_el = find_el(els_c, name="Notes Field")
        pw_el = find_el(els_c, name="Secret Password")

        check("C  snapshot exposes real button, text entry, and password entry",
              bool(btn_el and ent_el and pw_el) and ent_el.get("value") == "initial note" and ent_el.get("editable") is True,
              json.dumps([(e.get("role"), e.get("name"), e.get("value"), e.get("sensitive")) for e in els_c]))

        def inside_win(el: dict[str, Any] | None) -> bool:
            if not el:
                return False
            r = el.get("rect") or {}
            wx, wy, ww, wh = int(w_c.get("x", 0)), int(w_c.get("y", 0)), int(w_c.get("w", 0)), int(w_c.get("h", 0))
            return (r.get("w", 0) > 5 and r.get("h", 0) > 5
                    and r.get("x", -1) >= wx - 4 and r.get("y", -1) >= wy - 4
                    and r.get("x", 0) + r.get("w", 0) <= wx + ww + 4
                    and r.get("y", 0) + r.get("h", 0) <= wy + wh + 4)

        check("C  global stitched coordinates of widgets lie inside window bounds",
              inside_win(btn_el) and inside_win(ent_el) and inside_win(pw_el),
              f"win=({w_c.get('x')},{w_c.get('y')},{w_c.get('w')},{w_c.get('h')}) "
              f"btn={btn_el and btn_el.get('rect')} ent={ent_el and ent_el.get('rect')} pw={pw_el and pw_el.get('rect')}")

        els_rpc = ad.call("elements", window=addr1, max_elements=65)
        status_blob = json.dumps(ad.call("status"))
        journal_tail = sh(["journalctl", "--user", "-u", "obuntu-agentd.service", "-n", "100", "--no-pager"], env=env).stdout
        check("C  password entry is sensitive and always redacted to <HIDDEN_PASSWORD>",
              bool(pw_el) and pw_el.get("sensitive") is True and pw_el.get("value") == "<HIDDEN_PASSWORD>"
              and SECRET_PW not in json.dumps(snap_c) and SECRET_PW not in json.dumps(els_rpc)
              and SECRET_PW not in status_blob and SECRET_PW not in journal_tail,
              f"pw={pw_el}")

        snap_remote = ad.call("snapshot", max_elements=65, as_remote=True)
        remote_ent = find_el(snap_remote.get("elements", []), name="Notes Field")
        check("C  remote view redacts titles, values, and omits atspi_ref",
              (snap_remote.get("active") or {}).get("title") == agentd.HIDDEN
              and bool(remote_ent) and remote_ent.get("value") == agentd.HIDDEN
              and all("atspi_ref" not in e for e in snap_remote.get("elements", [])),
              f"active_title={(snap_remote.get('active') or {}).get('title')!r} ent={remote_ent}")

        # Back-to-back snapshot cache hit
        w_cnt_1 = int(ad.call("status").get("walks", 0))
        ad.call("snapshot", max_elements=65)
        ad.call("snapshot", max_elements=65)
        w_cnt_2 = int(ad.call("status").get("walks", 0))
        check("C  back-to-back snapshots hit cache without re-walking", w_cnt_2 == w_cnt_1,
              f"walks {w_cnt_1} -> {w_cnt_2}")

        # Live AT-SPI2 event-driven background re-walk (without fresh=True or act)
        st_pre_ev = ad.call("status")
        atspi_ev_before = int((st_pre_ev.get("events") or {}).get("atspi", 0))
        walks_pre_ev = int(st_pre_ev.get("walks", 0))
        p1.send("add")
        dyn_seen_cached = False
        for _ in range(40):
            time.sleep(0.05)
            s_now = ad.call("snapshot", max_elements=65)
            if find_el(s_now.get("elements", []), name="Dynamic Ready", role="button"):
                dyn_seen_cached = True
                break
        st_post_ev = ad.call("status")
        atspi_ev_after = int((st_post_ev.get("events") or {}).get("atspi", 0))
        walks_post_ev = int(st_post_ev.get("walks", 0))
        check("C  live AT-SPI2 event triggers background re-walk and updates cache",
              dyn_seen_cached and atspi_ev_after > atspi_ev_before and walks_post_ev > walks_pre_ev,
              f"seen={dyn_seen_cached} atspi_events={atspi_ev_before}->{atspi_ev_after} walks={walks_pre_ev}->{walks_post_ev}")

        # Event-driven wait_for(element gone)
        th_el_gone, box_el_gone = run_wait_bg(ad, {"element": {"name": "Dynamic Ready", "role": "button"}, "state": "gone"}, within=6.0)
        time.sleep(0.15)
        t_el_gone_0 = time.perf_counter()
        p1.send("remove")
        th_el_gone.join(7.0)
        el_gone_ms = (time.perf_counter() - t_el_gone_0) * 1000.0
        res_el_gone = box_el_gone.get("res", {})
        check("C  wait_for(element gone) resolves via live AT-SPI2 event",
              res_el_gone.get("ok") is True and el_gone_ms < 3000.0,
              f"res={res_el_gone} ms={el_gone_ms:.1f}")

        # Event-driven wait_for(element exists)
        th_el_ex, box_el_ex = run_wait_bg(ad, {"element": {"name": "Dynamic Ready", "role": "button"}, "state": "exists"}, within=6.0)
        time.sleep(0.15)
        t_el_ex_0 = time.perf_counter()
        p1.send("add")
        th_el_ex.join(7.0)
        el_ex_ms = (time.perf_counter() - t_el_ex_0) * 1000.0
        res_el_ex = box_el_ex.get("res", {})
        check("C  wait_for(element exists) resolves via live AT-SPI2 event",
              res_el_ex.get("ok") is True and (res_el_ex.get("matched") or {}).get("name") == "Dynamic Ready" and el_ex_ms < 3000.0,
              f"res={res_el_ex} ms={el_ex_ms:.1f}")

        # Live AT-SPI2 label-change event (object:property-change:accessible-name)
        th_lbl, box_lbl = run_wait_bg(ad, {"element": {"name": "Probe Relabeled", "role": "button"}, "state": "exists"}, within=6.0)
        time.sleep(0.15)
        p1.send("relabel Probe Relabeled")
        th_lbl.join(7.0)
        res_lbl = box_lbl.get("res", {})
        check("C  wait_for(element exists) resolves on live widget label change",
              res_lbl.get("ok") is True and (res_lbl.get("matched") or {}).get("name") == "Probe Relabeled",
              json.dumps(res_lbl))
        p1.send("relabel Trigger Probe")
        ad.wait_for({"element": {"name": "Trigger Probe", "role": "button"}, "state": "exists"}, within=5.0)

        p1.send("remove")
        time.sleep(0.35)

        # ---- Group D: act (AT-SPI2 invoke, set_text, password refusal, dispatcher allowlist)
        snap_d = ad.call("snapshot", max_elements=65, fresh=True)
        els_d = snap_d.get("elements", [])
        btn_d = find_el(els_d, name="Trigger Probe", role="button")
        ent_d = find_el(els_d, name="Notes Field")
        pw_d = find_el(els_d, name="Secret Password")
        old_btn_ref = btn_d["ref"] if btn_d else ""

        clicks_before = int(p1.state().get("clicks", 0))
        r_inv = ad.call("act", op="invoke", ref=old_btn_ref)
        time.sleep(0.25)
        clicks_after = int(p1.state().get("clicks", 0))
        check("D  act(invoke) fires real GTK button clicked handler via AT-SPI2",
              r_inv.get("ok") is True and r_inv.get("method") == "atspi" and clicks_after == clicks_before + 1,
              f"act={r_inv} clicks={clicks_before}->{clicks_after}")

        # Next snapshot triggers re-walk and invalidates old refs
        snap_d2 = ad.call("snapshot", max_elements=65)
        r_stale = ad.call("act", op="invoke", ref=old_btn_ref)
        check("D  stale element ref from previous tree generation is rejected",
              r_stale.get("ok") is False and "stale" in str(r_stale.get("error", "")).lower(),
              json.dumps(r_stale))

        els_d2 = snap_d2.get("elements", [])
        ent_d2 = find_el(els_d2, name="Notes Field")
        pw_d2 = find_el(els_d2, name="Secret Password")
        new_text = "updated via agentd"
        r_set = ad.call("act", op="set_text", ref=ent_d2["ref"], text=new_text, focus=True)
        time.sleep(0.25)
        p1.send("sync")
        time.sleep(0.1)
        snap_d3 = ad.call("snapshot", max_elements=65)
        ent_d3 = find_el(snap_d3.get("elements", []), name="Notes Field")
        check("D  act(set_text) updates GTK entry and reflects in snapshot",
              r_set.get("ok") is True and r_set.get("status") == "ok"
              and p1.state().get("entry_text") == new_text
              and bool(ent_d3) and ent_d3.get("value") == new_text,
              f"act={r_set} state={p1.state()} snap_val={ent_d3 and ent_d3.get('value')}")

        # Password field must refuse set_text and invoke
        pw_d3 = find_el(snap_d3.get("elements", []), name="Secret Password")
        r_pw_set = ad.call("act", op="set_text", ref=pw_d3["ref"], text="hacked")
        r_pw_inv = ad.call("act", op="invoke", ref=pw_d3["ref"])
        p1.send("sync")
        time.sleep(0.1)
        check("D  password entry refuses set_text and invoke; value stays untouched",
              r_pw_set.get("ok") is False and "password" in str(r_pw_set.get("error", "")).lower()
              and r_pw_inv.get("ok") is False and "password" in str(r_pw_inv.get("error", "")).lower()
              and p1.state().get("pw_intact") is True,
              f"set={r_pw_set} inv={r_pw_inv} pw_intact={p1.state().get('pw_intact')}")

        # Disallowed dispatchers & argument injection
        bad_dispatches = [
            ("exec", "foot"),
            ("pass", ""),
            ("sendshortcut", "SUPER,Q"),
            ("exit", ""),
            ("killactive", ""),
            ("workspace", "2; exec foot"),
            ("focuswindow", "class:a\nexec x"),
        ]
        bad_results = [(d, a, ad.call("act", op="dispatch", dispatcher=d, arg=a)) for d, a in bad_dispatches]
        check("D  disallowed Hyprland dispatchers and injected args are refused",
              all(res.get("ok") is False for _, _, res in bad_results),
              json.dumps([(d, res.get("ok"), res.get("error")) for d, _, res in bad_results]))

        # ---- Group E: Safety gates (Pilot abort and pause flags)
        snap_e = ad.call("snapshot", max_elements=65)
        btn_e = find_el(snap_e.get("elements", []), name="Trigger Probe", role="button")
        ABORT_FLAG_PATH.write_text("{}")
        r_ab_inv = ad.call("act", op="invoke", ref=btn_e["ref"])
        r_ab_disp = ad.call("act", op="dispatch", dispatcher="workspace", arg="1")
        ABORT_FLAG_PATH.unlink(missing_ok=True)
        check("E  Pilot abort flag refuses act (invoke & dispatch)",
              r_ab_inv.get("ok") is False and "stopped" in str(r_ab_inv.get("error", "")).lower()
              and r_ab_disp.get("ok") is False and "stopped" in str(r_ab_disp.get("error", "")).lower(),
              f"inv={r_ab_inv} disp={r_ab_disp}")

        PAUSE_FLAG_PATH.touch()
        r_pa_inv = ad.call("act", op="invoke", ref=btn_e["ref"])
        r_pa_disp = ad.call("act", op="dispatch", dispatcher="workspace", arg="1")
        PAUSE_FLAG_PATH.unlink(missing_ok=True)
        check("E  Pilot pause flag refuses act (invoke & dispatch)",
              r_pa_inv.get("ok") is False and "paused" in str(r_pa_inv.get("error", "")).lower()
              and r_pa_disp.get("ok") is False and "paused" in str(r_pa_disp.get("error", "")).lower(),
              f"inv={r_pa_inv} disp={r_pa_disp}")

        r_resumed = ad.call("act", op="dispatch", dispatcher="centerwindow", arg="")
        check("E  clearing abort/pause flags re-enables act", r_resumed.get("ok") is True, json.dumps(r_resumed))

        # ---- Group F: Live Latency Measurements (Real GTK3 Accessible Window)
        # Ensure clean state for benchmarks
        p1.send("remove")
        time.sleep(0.35)
        ad.call("snapshot", max_elements=65)

        cold_total_ms: list[float] = []
        cold_hypr_ms: list[float] = []
        cold_atspi_ms: list[float] = []
        cold_el_counts: list[int] = []
        for _ in range(20):
            t0 = time.perf_counter()
            _, _, active, _ = perception.get_hyprland_context()
            t1 = time.perf_counter()
            els = perception.collect_atspi_elements(active, max_elements=65, budget_s=1.0)
            t2 = time.perf_counter()
            cold_hypr_ms.append((t1 - t0) * 1000.0)
            cold_atspi_ms.append((t2 - t1) * 1000.0)
            cold_total_ms.append((t2 - t0) * 1000.0)
            cold_el_counts.append(len(els))

        warm_hit_ms: list[float] = []
        for _ in range(30):
            t0 = time.perf_counter()
            s_hit = ad.call("snapshot", max_elements=65)
            warm_hit_ms.append((time.perf_counter() - t0) * 1000.0)
            assert s_hit.get("ok") is True

        warm_refresh_ms: list[float] = []
        for _ in range(10):
            time.sleep(0.31)  # > 250 ms hypr_max_age: re-reads j/clients, reuses AT-SPI cache
            t0 = time.perf_counter()
            s_ref = ad.call("snapshot", max_elements=65)
            warm_refresh_ms.append((time.perf_counter() - t0) * 1000.0)
            assert s_ref.get("ok") is True

        # Event-driven wait_for(element exists/gone) latencies (5 cycles)
        wait_el_exists_ms: list[float] = []
        wait_el_gone_ms: list[float] = []
        for i in range(5):
            lbl = f"BenchItem{i}"
            th_w, bx_w = run_wait_bg(ad, {"element": {"name": lbl, "role": "button"}, "state": "exists"}, within=5.0)
            time.sleep(0.08)
            t0 = time.perf_counter()
            p1.send(f"add {lbl}")
            th_w.join(6.0)
            if (bx_w.get("res") or {}).get("ok"):
                wait_el_exists_ms.append((time.perf_counter() - t0) * 1000.0)

            th_g, bx_g = run_wait_bg(ad, {"element": {"name": lbl, "role": "button"}, "state": "gone"}, within=5.0)
            time.sleep(0.08)
            t0 = time.perf_counter()
            p1.send("remove")
            th_g.join(6.0)
            if (bx_g.get("res") or {}).get("ok"):
                wait_el_gone_ms.append((time.perf_counter() - t0) * 1000.0)

        # Event-driven wait_for(window focused) latencies (5 switches between 2 live windows)
        p3 = ProbeWindow("AgentBenchTwo", "obuntu-agent-bench-two", work / "p3.json", env)
        procs.append(p3)
        w3 = ad.wait_for({"window": {"title_contains": "AgentBenchTwo"}, "state": "focused"}, within=6.0)
        addr3 = (w3.get("matched") or {}).get("address", "")
        wait_win_focus_ms: list[float] = []
        if addr3:
            for idx in range(5):
                target = addr1 if idx % 2 == 0 else addr3
                th_f, bx_f = run_wait_bg(ad, {"window": {"address": target}, "state": "focused"}, within=5.0)
                time.sleep(0.05)
                t0 = time.perf_counter()
                ad.call("act", op="focus", window=target)
                th_f.join(6.0)
                if (bx_f.get("res") or {}).get("ok"):
                    wait_win_focus_ms.append((time.perf_counter() - t0) * 1000.0)
        p3.close()
        procs.remove(p3)

        # Idle CPU & RSS sample over 5 seconds
        st_bench = ad.call("status")
        dpid = int(st_bench.get("pid", 0))
        t_cpu_0 = cpu_ticks(dpid)
        t_wall_0 = time.monotonic()
        time.sleep(5.0)
        cpu_used_ms = ((cpu_ticks(dpid) - t_cpu_0) / os.sysconf("SC_CLK_TCK")) * 1000.0
        wall_s = time.monotonic() - t_wall_0
        st_final = ad.call("status")

        metrics = {
            "cold_total": stats_ms(cold_total_ms),
            "cold_hypr": stats_ms(cold_hypr_ms),
            "cold_atspi": stats_ms(cold_atspi_ms),
            "cold_elements_count": cold_el_counts[0] if cold_el_counts else 0,
            "warm_snapshot_hit": stats_ms(warm_hit_ms),
            "warm_snapshot_300ms_refresh": stats_ms(warm_refresh_ms),
            "wait_for_window_focus": stats_ms(wait_win_focus_ms),
            "wait_for_element_exists": stats_ms(wait_el_exists_ms),
            "wait_for_element_gone": stats_ms(wait_el_gone_ms),
            "daemon_rss_kb": st_final.get("rss_kb"),
            "daemon_walks": st_final.get("walks"),
            "daemon_walk_ms_avg": st_final.get("walk_ms_avg"),
            "daemon_events": st_final.get("events"),
            "idle_cpu_ms": round(cpu_used_ms, 1),
            "idle_wall_s": round(wall_s, 2),
        }
        print("METRICS " + json.dumps(metrics), flush=True)

        check("F  warm snapshot cache hit is substantially faster than cold path",
              metrics["cold_elements_count"] >= 3
              and metrics["warm_snapshot_hit"]["median_ms"] < metrics["cold_total"]["median_ms"] / 3.0
              and len(wait_win_focus_ms) == 5 and len(wait_el_exists_ms) == 5 and len(wait_el_gone_ms) == 5,
              f"cold_med={metrics['cold_total']['median_ms']}ms warm_med={metrics['warm_snapshot_hit']['median_ms']}ms")

        # Close probe window before shutdown
        p1.close()
        procs.remove(p1)

        # ---- Group G: Clean shutdown (obuntu-agent-layer off)
        r_off = sh(["obuntu-agent-layer", "off"], env=env)
        time.sleep(0.5)
        svc_active_off = sh(["systemctl", "--user", "is-active", "obuntu-agentd.service"], env=env).stdout.strip()
        svc_enabled_off = sh(["systemctl", "--user", "is-enabled", "obuntu-agentd.service"], env=env).stdout.strip()
        gs_off = sh(["gsettings", "get", "org.gnome.desktop.interface", "toolkit-accessibility"], env=env).stdout.strip()
        st_off = json.loads(sh(["obuntu-agent-layer", "status", "--json"], env=env).stdout or "{}")

        check("G  obuntu-agent-layer off stops and disables obuntu-agentd.service",
              r_off.returncode == 0 and svc_active_off == "inactive" and svc_enabled_off == "disabled",
              f"rc={r_off.returncode} active={svc_active_off} enabled={svc_enabled_off}")
        check("G  socket and env file removed; gsettings restored to false",
              not sock_path.exists() and not env_conf.exists() and gs_off == "false" and st_off.get("on") is False,
              f"sock={sock_path.exists()} env={env_conf.exists()} gs={gs_off} on={st_off.get('on')}")

    finally:
        cleanup()

    failed = [r for r in RESULTS if not r["ok"]]
    report = {"checks": RESULTS, "total": len(RESULTS), "passed": len(RESULTS) - len(failed),
              "failed": len(failed), "metrics": metrics}
    (out / "report.json").write_text(json.dumps(report, indent=2))
    print(json.dumps({"checks": len(RESULTS), "passed": len(RESULTS) - len(failed), "failed": len(failed)}))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
