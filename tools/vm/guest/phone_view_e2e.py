#!/usr/bin/env python3
"""This screen on a phone, inside a throwaway Obuntu VM clone: real Hyprland, real capture and video, real pointer and keys.
The phone is this script: it holds the session keys, opens every record and decodes the video like the app does.

  python3 phone_view_e2e.py        exit 0 when every check passes. Pictures: /tmp/pv-*.png
"""
from __future__ import annotations

import json
import os
import pathlib
import subprocess
import sys
import threading
import time

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from obuntu_capture import Session  # noqa: E402

S = Session()
os.environ.update({k: v for k, v in S.env.items() if isinstance(v, str)})
sys.path.insert(0, "/usr/local/lib/obuntu")
from companion import core, view  # noqa: E402

bad = 0


def check(name: str, ok: object, detail: object = "") -> None:
    global bad
    bad += not ok
    print(("PASS " if ok else "FAIL ") + name + ("" if ok else f"  [{str(detail)[:200]}]"), flush=True)


def sh(cmd: str) -> str:
    return (S.run("sh", "-c", cmd, timeout=25).stdout or "").strip()


class Phone:
    def __init__(self, control: bool, quality: str) -> None:
        self.v = view.Viewer(allowed=lambda d: "control" if control else "watch", notify=lambda t, b: None)
        mon = view.focused_monitor()
        s = view.Session({"id": "vm", "name": "Test phone"}, control, quality, False, mon, "sid", b"1" * 32, b"2" * 32, view.Hands(mon) if control else None)
        self.v.session = s
        self.s, self.open_, self.seal = s, view.Sealer(b"1" * 32, "sid"), view.Sealer(b"2" * 32, "sid")
        self.recs: list[tuple[float, int, bytes]] = []
        self.t0 = time.time()
        self.t = threading.Thread(target=self._read, daemon=True)
        self.t.start()

    def _read(self) -> None:
        for r in self.v.stream("sid", "vm") or []:
            k, p = self.open_.open(r[4:])
            self.recs.append((time.time(), k, p))

    def picture(self, name: str) -> tuple[int, int, bytes]:
        """The last picture, decoded from the last fresh start on."""
        i = max(n for n, r in enumerate(self.recs) if r[1] == view.T_INFO)
        info = json.loads(self.recs[i][2])
        h264 = b"".join(p for _t, k, p in self.recs[i:] if k in (view.T_KEY, view.T_DELTA))
        subprocess.run(["ffmpeg", "-v", "error", "-y", "-f", "h264", "-i", "-", "-update", "1", f"/tmp/pv-{name}.png"], input=h264, timeout=40, check=True)
        raw = subprocess.run(["ffmpeg", "-v", "error", "-i", f"/tmp/pv-{name}.png", "-pix_fmt", "gray", "-f", "rawvideo", "-"], capture_output=True, timeout=40).stdout
        return info["w"], info["h"], raw

    def do(self, **e: object) -> None:
        self.v.feed(self.s, self.seal.seal(0, json.dumps(e).encode())[4:])

    def stop(self) -> None:
        view.state_path().unlink(missing_ok=True)
        self.t.join(5)


def light(raw: bytes, w: int, h: int, win: dict, mw: int, mh: int) -> int:
    """The brightest point inside a window (0 = solid black)."""
    x0, y0 = win["at"][0] * w // mw + 12, win["at"][1] * h // mh + 12
    x1, y1 = (win["at"][0] + win["size"][0]) * w // mw - 12, (win["at"][1] + win["size"][1]) * h // mh - 12
    return max(max(raw[y * w + x0:y * w + x1]) for y in range(y0, y1, 3))


def win(cls: str) -> dict:
    return next(c for c in json.loads(sh("hyprctl clients -j")) if c["class"] == cls)


# No phone is paired in the clone, so the phone service would not stay up; the capture is bound to it.
drop = pathlib.Path(os.environ["XDG_RUNTIME_DIR"], "systemd/user/obuntu-phone.service.d/e2e.conf")
drop.parent.mkdir(parents=True, exist_ok=True)
drop.write_text("[Service]\nType=exec\nExecCondition=\nExecStart=\nExecStart=/usr/bin/sleep 600\n")
sh("systemctl --user daemon-reload; systemctl --user restart obuntu-phone")
sh("pkill -x hypridle; pkill -USR1 -x hyprlock")
for c in ("com.example.slack", "openapp", "obuntu-float"):
    S.dispatch("closewindow", f"class:{c}")
S.dispatch("exec", "foot -a com.example.slack sh -c 'echo PRIVATE; cat'")
S.dispatch("exec", "foot -a openapp sh -c 'stty -echo -icanon; echo OPEN; cat > /tmp/pv-typed'")
time.sleep(3)
mon = view.focused_monitor()
mw, mh = int(mon["width"] / mon["scale"]), int(mon["height"] / mon["scale"])

p = Phone(True, view.SHARP)
time.sleep(4)
first = next((t for t, k, _p in p.recs if k == view.T_KEY), None)
check("a picture arrives", first, [k for _t, k, _p in p.recs][:5])
if not first:
    print("     ended with", p.recs[-1:] and p.recs[-1][2])
    sys.exit(1)
print("     first picture after %.2f s, encoder %s" % ((first or 0) - p.t0, view._good_encoder))
w, h, raw = p.picture("one")
check("another window is visible", light(raw, w, h, win("openapp"), mw, mh) > 60)
check("a private window is solid black", light(raw, w, h, win("com.example.slack"), mw, mh) < 24, light(raw, w, h, win("com.example.slack"), mw, mh))
check("the computer says who is watching", json.loads(view.state_path().read_text())["name"] == "Test phone")

o = win("openapp")
p.do(t="click", x=(o["at"][0] + o["size"][0] / 2) / mw, y=(o["at"][1] + o["size"][1] / 2) / mh)
time.sleep(0.6)
check("a tap lands on the right window", json.loads(sh("hyprctl activewindow -j")).get("class") == "openapp")
p.do(t="text", s="hello from the phone")
p.do(t="key", k="Return")
time.sleep(1.5)
typed = pathlib.Path("/tmp/pv-typed").read_text()
check("typing arrives", "hello from the phone\n" in typed.replace("\r", "\n"), repr(typed))
n = len(p.recs)
p.do(t="action", a="next")
time.sleep(1)
p.do(t="action", a="previous")
time.sleep(1)
check("changes on screen keep coming", len(p.recs) > n)

starts = sum(k == view.T_INFO for _t, k, _p in p.recs)
sh("hyprctl reload")
time.sleep(0.3)
sh("notify-send hi there")                            # something moves, so there are new pictures
time.sleep(3)
check("a settings reload starts afresh", sum(k == view.T_INFO for _t, k, _p in p.recs) > starts)
w, h, raw = p.picture("reload")
check("the private window is still black after a reload", light(raw, w, h, win("com.example.slack"), mw, mh) < 24)

view.state_path().unlink()
p.t.join(4)
check("Stop on the computer ends it", not p.t.is_alive() and json.loads(p.recs[-1][2])["reason"] == "stopped", p.recs[-1][1:])
time.sleep(1.5)
check("the capture is really gone", sh("pgrep -c wf-recorder") == "0")
sh("grim /tmp/pv-after.png")
raw = subprocess.run(["ffmpeg", "-v", "error", "-i", "/tmp/pv-after.png", "-pix_fmt", "gray", "-f", "rawvideo", "-"], capture_output=True, timeout=40).stdout
check("your own screenshots show every window again", light(raw, mon["width"], mon["height"], win("com.example.slack"), mw, mh) > 60)

q = Phone(False, view.SAVER)
time.sleep(3)
S.dispatch("exec", "hyprlock")
q.t.join(8)
check("locking the screen ends it", not q.t.is_alive() and json.loads(q.recs[-1][2])["reason"] == "locked", q.recs[-1][1:])
sh("pkill -USR1 -x hyprlock")
sys.exit(1 if bad else 0)
