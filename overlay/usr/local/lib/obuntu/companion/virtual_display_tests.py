#!/usr/bin/env python3
import json
import pathlib
import tempfile
import unittest

from companion import virtual_display as VD


class FakeHypr:
    def __init__(self):
        self.monitors = [
            {"name": "eDP-1", "x": 0, "y": 0, "width": 1920, "height": 1200, "scale": 1.0, "transform": 0, "disabled": False},
        ]
        self.workspaces = [{"id": 1, "monitor": "eDP-1"}]
        self.calls: list[tuple[str, ...]] = []

    def __call__(self, *args: str, timeout: float = 6.0):
        self.calls.append(args)
        if args == ("-j", "monitors", "all"):
            return 0, json.dumps(self.monitors), ""
        if args == ("-j", "workspaces"):
            return 0, json.dumps(self.workspaces), ""
        if args[:3] == ("output", "create", "headless"):
            name = args[3]
            self.monitors.append({"name": name, "x": 0, "y": 0, "width": 1920, "height": 1080, "scale": 1.0, "transform": 0, "disabled": False})
            self.workspaces.append({"id": 9, "monitor": name})
            return 0, "ok", ""
        if args[:2] == ("keyword", "monitor"):
            parts = args[2].split(",")
            name, mode, pos, sc = parts[0], parts[1], parts[2], float(parts[3])
            w, h = (int(x) for x in mode.split("@")[0].split("x"))
            x, y = (int(v) for v in pos.split("x"))
            for m in self.monitors:
                if m["name"] == name:
                    m.update(width=w, height=h, x=x, y=y, scale=sc)
            return 0, "ok", ""
        if args[:2] == ("output", "remove"):
            self.monitors = [m for m in self.monitors if m["name"] != args[2]]
            return 0, "ok", ""
        if args[:2] == ("dispatch", "moveworkspacetomonitor"):
            for ws in self.workspaces:
                if str(ws["id"]) == args[2]:
                    ws["monitor"] = args[3]
            return 0, "ok", ""
        return 0, "ok", ""


class VirtualDisplayTests(unittest.TestCase):
    def test_normalise_presets_and_validation(self):
        p = VD.normalise_mode(preset="portrait")
        self.assertEqual((p["width"], p["height"], p["scale"]), (1080, 2400, 2.0))
        c = VD.normalise_mode(width=1081, height=2399, scale=2.25)
        self.assertEqual((c["width"], c["height"], c["scale"]), (1080, 2398, 2.25))
        for bad in ({"preset": "tablet"}, {"width": 100}, {"height": 9000}, {"scale": 0.2}, {"refresh": 5}):
            with self.assertRaises(ValueError):
                VD.normalise_mode(**bad)

    def test_create_active_and_clean_remove(self):
        hypr = FakeHypr()
        with tempfile.TemporaryDirectory() as tmp:
            sf = pathlib.Path(tmp) / "vd.json"
            self.assertIsNone(VD.active_phone_display(ctl=hypr, sf=sf))
            info = VD.create_phone_display(preset="portrait", ctl=hypr, sf=sf)
            self.assertEqual(info["name"], "HEADLESS-OBUNTU-PHONE-1")
            self.assertEqual((info["x"], info["y"]), (1920, 0))
            self.assertEqual((info["width"], info["height"], info["scale"]), (1080, 2400, 2.0))

            act = VD.active_phone_display(ctl=hypr, sf=sf)
            self.assertIsNotNone(act)
            self.assertTrue(act["active"])

            # Removing moves workspace 9 back to eDP-1 before destroying the headless output.
            self.assertTrue(VD.remove_phone_display(ctl=hypr, sf=sf))
            self.assertEqual(hypr.workspaces[1]["monitor"], "eDP-1")
            self.assertIsNone(VD.active_phone_display(ctl=hypr, sf=sf))
            self.assertFalse(sf.exists())


if __name__ == "__main__":
    unittest.main()
