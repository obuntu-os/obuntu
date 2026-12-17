#!/usr/bin/env python3
"""A stand-in screen-sharing app for the VM test: asks the ScreenCast portal to share (screen, window or
region) the way a browser or a call app does, and prints what the portal answered as one JSON line.

    share_client.py [--types 3] [--persist 0] [--timeout 120]

Runs only inside the throwaway guest (share_picker_e2e.py starts it). Nothing is recorded: the stream
is never opened, the portal's answer is all it reads.
"""
import argparse
import json
import sys

import gi
gi.require_version("Gio", "2.0")
from gi.repository import Gio, GLib  # noqa: E402

BUS = "org.freedesktop.portal.Desktop"
PATH = "/org/freedesktop/portal/desktop"
CAST = "org.freedesktop.portal.ScreenCast"


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--types", type=int, default=3)
    ap.add_argument("--persist", type=int, default=0)
    ap.add_argument("--timeout", type=int, default=120)
    ap.add_argument("--start", type=int, default=1, help="0: stop after the sources are chosen (what the picker decides)")
    a = ap.parse_args()
    bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
    sender = bus.get_unique_name().lstrip(":").replace(".", "_")
    loop = GLib.MainLoop()
    out = {"code": None}

    def call(method, params, opts):
        """Call a ScreenCast method and wait for its Request's Response signal."""
        tok = "t%d" % call.n
        call.n += 1
        opts = dict(opts, handle_token=GLib.Variant("s", tok))
        req = f"{PATH}/request/{sender}/{tok}"
        got = {}

        def on_resp(_c, _s, _p, _i, _sig, args):
            got["r"] = (args[0], args[1])
            loop.quit()
        sid = bus.signal_subscribe(BUS, "org.freedesktop.portal.Request", "Response", req, None, Gio.DBusSignalFlags.NONE, on_resp)
        bus.call_sync(BUS, PATH, CAST, method, GLib.Variant(params[0], params[1](opts)), None, Gio.DBusCallFlags.NONE, -1, None)
        GLib.timeout_add_seconds(a.timeout, loop.quit)
        loop.run()
        bus.signal_unsubscribe(sid)
        return got.get("r", (None, {}))
    call.n = 0

    code, res = call("CreateSession", ("(a{sv})", lambda o: (dict(o, session_handle_token=GLib.Variant("s", "sess1")),)), {})
    if code != 0:
        print(json.dumps({"code": code, "step": "CreateSession"}))
        return 1
    session = res["session_handle"]
    code, _ = call("SelectSources", ("(oa{sv})", lambda o: (session, dict(o, types=GLib.Variant("u", a.types), multiple=GLib.Variant("b", False),
                                                                             persist_mode=GLib.Variant("u", a.persist)))), {})
    print(json.dumps({"stage": "selected", "code": code}), flush=True)
    if code != 0 or not a.start:
        return 0 if code == 0 else 1
    code, res = call("Start", ("(osa{sv})", lambda o: (session, "", o)), {})
    out["stage"] = "started"
    out["code"] = code
    streams = []
    for node, props in res.get("streams", []):
        streams.append({"node": node, "source_type": props.get("source_type"), "position": props.get("position"), "size": props.get("size")})
    out["streams"] = streams
    out["restore_data"] = "restore_data" in res
    print(json.dumps(out, default=str), flush=True)
    return 0 if code == 0 else 2


if __name__ == "__main__":
    sys.exit(main())
