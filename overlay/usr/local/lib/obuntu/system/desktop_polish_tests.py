"""Hermetic unit tests for desktop polish & reliability fixes:
  1. obuntu-osd headphone vs speaker active-port OSD icon routing
  2. obuntu-network wifi-connect restoring connection.autoconnect=yes on saved profiles

Never touches live PulseAudio/PipeWire, Quickshell, or NetworkManager.
Run: cd overlay/usr/local/lib/obuntu && python3 -m unittest -v system.desktop_polish_tests
"""
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import contextlib
import importlib.machinery
import importlib.util
import io
import json
import os
import pathlib
import stat
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

BIN_DIR = pathlib.Path(__file__).resolve().parents[3] / "bin"
OSD_BIN = BIN_DIR / "obuntu-osd"
NET_BIN = BIN_DIR / "obuntu-network"
QS_DIR = pathlib.Path(__file__).resolve().parents[4] / "share" / "obuntu" / "quickshell"


sys.dont_write_bytecode = True


def _write_exe(path: pathlib.Path, content: str):
    path.write_text(content)
    path.chmod(path.stat().st_mode | stat.S_IEXEC)


def _load_network_module():
    loader = importlib.machinery.SourceFileLoader("obuntu_network_under_test", str(NET_BIN))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    mod = importlib.util.module_from_spec(spec)
    loader.exec_module(mod)
    return mod


class OsdHeadphoneDetectionTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.t = pathlib.Path(self.tmp.name)
        self.bin = self.t / "bin"
        self.bin.mkdir()
        self.qs_log = self.t / "qs.log"
        self.notify_log = self.t / "notify.log"
        self.home = self.t / "home"
        self.rt = self.t / "rt"
        self.home.mkdir()
        self.rt.mkdir()

        # Mock qs + pgrep so obuntu-osd takes the Quickshell IPC path hermetically
        _write_exe(self.bin / "pgrep", "#!/usr/bin/env bash\nexit 0\n")
        _write_exe(
            self.bin / "qs",
            f"#!/usr/bin/env python3\nimport json, sys\nopen({str(self.qs_log)!r}, 'a').write(json.dumps(sys.argv[1:]) + '\\n')\n",
        )
        _write_exe(
            self.bin / "notify-send",
            f"#!/usr/bin/env python3\nimport json, sys\nopen({str(self.notify_log)!r}, 'a').write(json.dumps(sys.argv[1:]) + '\\n')\n",
        )

    def tearDown(self):
        self.tmp.cleanup()

    def _install_wpctl(self, output: str):
        _write_exe(
            self.bin / "wpctl",
            f"#!/usr/bin/env bash\ncat <<'EOF'\n{output}\nEOF\n",
        )

    def _install_pactl(self, default_sink: str, sinks_output: str):
        _write_exe(
            self.bin / "pactl",
            f"""#!/usr/bin/env bash
if [[ "$1" == "get-default-sink" ]]; then
  printf '%s\\n' {default_sink!r}
  exit 0
fi
if [[ "$1" == "list" && "$2" == "sinks" ]]; then
  cat <<'EOF'
{sinks_output}
EOF
  exit 0
fi
exit 1
""",
        )

    def _run_osd(self, *args, extra_env=None, include_system_pactl=False):
        path = f"{self.bin}:/usr/bin:/bin"
        if not include_system_pactl and not (self.bin / "pactl").exists():
            # Hide host pactl when testing fallback behaviour
            _write_exe(self.bin / "pactl", "#!/usr/bin/env bash\nexit 127\n")
        env = {
            "PATH": path,
            "HOME": str(self.home),
            "XDG_CONFIG_HOME": str(self.home / ".config"),
            "XDG_RUNTIME_DIR": str(self.rt),
            "WAYLAND_DISPLAY": "wayland-test",
        }
        if extra_env:
            env.update(extra_env)
        return subprocess.run(
            ["bash", str(OSD_BIN), *args],
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )

    def _last_qs_args(self):
        lines = self.qs_log.read_text().strip().splitlines()
        self.assertTrue(lines, "expected qs to be invoked")
        return json.loads(lines[-1])

    def test_wired_headphones_active_port(self):
        self._install_wpctl("Volume: 0.65")
        self._install_pactl(
            "alsa_output.pci-0000_00_1f.3.analog-stereo",
            """Sink #58
\tName: alsa_output.pci-0000_00_1f.3.analog-stereo
\tDescription: Built-in Audio Analog Stereo
\tProperties:
\t\tdevice.form_factor = "internal"
\tActive Port: analog-output-headphones
""",
        )
        r = self._run_osd("volume")
        self.assertEqual(r.returncode, 0, r.stderr)
        args = self._last_qs_args()
        self.assertEqual(args[-5:], ["osd", "pop", "headphones", "65", "Volume: 65%"])

    def test_wired_headphones_muted(self):
        self._install_wpctl("Volume: 0.65 [MUTED]")
        self._install_pactl(
            "alsa_output.pci-0000_00_1f.3.analog-stereo",
            """Sink #58
\tName: alsa_output.pci-0000_00_1f.3.analog-stereo
\tActive Port: analog-output-headphones
""",
        )
        r = self._run_osd("volume")
        self.assertEqual(r.returncode, 0, r.stderr)
        args = self._last_qs_args()
        self.assertEqual(args[-5:], ["osd", "pop", "headphones_mute", "0", "Muted"])

    def test_speakers_active_port_uses_volume_and_mute(self):
        sinks = """Sink #58
\tName: alsa_output.pci-0000_00_1f.3.analog-stereo
\tActive Port: analog-output-speaker
Sink #59
\tName: alsa_output.usb-headset.analog-stereo
\tActive Port: analog-output-headphones
"""
        self._install_pactl("alsa_output.pci-0000_00_1f.3.analog-stereo", sinks)
        self._install_wpctl("Volume: 0.42")
        r = self._run_osd("volume")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self._last_qs_args()[-5:], ["osd", "pop", "volume", "42", "Volume: 42%"])

        self._install_wpctl("Volume: 0.42 [MUTED]")
        r = self._run_osd("volume")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self._last_qs_args()[-5:], ["osd", "pop", "mute", "0", "Muted"])

    def test_bluetooth_headset_form_factor_without_headphone_port_name(self):
        self._install_wpctl("Volume: 0.80")
        self._install_pactl(
            "bluez_output.AA_BB_CC_DD_EE_FF.1",
            """Sink #71
\tName: bluez_output.AA_BB_CC_DD_EE_FF.1
\tProperties:
\t\tdevice.form_factor = "headset"
\tActive Port: a2dp-sink
""",
        )
        r = self._run_osd("volume")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self._last_qs_args()[-5:], ["osd", "pop", "headphones", "80", "Volume: 80%"])

    def test_bluetooth_speaker_stays_volume_kind(self):
        self._install_wpctl("Volume: 0.50")
        self._install_pactl(
            "bluez_output.11_22_33_44_55_66.1",
            """Sink #72
\tName: bluez_output.11_22_33_44_55_66.1
\tProperties:
\t\tdevice.form_factor = "speaker"
\tActive Port: speaker-output
""",
        )
        r = self._run_osd("volume")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self._last_qs_args()[-5:], ["osd", "pop", "volume", "50", "Volume: 50%"])

    def test_port_hint_override(self):
        self._install_wpctl("Volume: 0.30")
        r = self._run_osd("volume", extra_env={"OBUNTU_OSD_PORT_HINT": "analog-output-headphones"})
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self._last_qs_args()[-5:], ["osd", "pop", "headphones", "30", "Volume: 30%"])

        r = self._run_osd("volume", extra_env={"OBUNTU_OSD_PORT_HINT": "hdmi-output-0"})
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self._last_qs_args()[-5:], ["osd", "pop", "volume", "30", "Volume: 30%"])

    def test_notify_send_fallback_when_quickshell_absent(self):
        _write_exe(self.bin / "pgrep", "#!/usr/bin/env bash\nexit 1\n")
        self._install_wpctl("Volume: 0.55")
        r = self._run_osd("volume", extra_env={"OBUNTU_OSD_PORT_HINT": "analog-output-headphones"})
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertFalse(self.qs_log.exists())
        args = json.loads(self.notify_log.read_text().strip().splitlines()[-1])
        self.assertIn("string:x-canonical-private-synchronous:obuntu-osd-volume", args)
        self.assertIn("Volume: 55%", args)

    def test_qml_contains_headphone_glyphs_and_port_switcher(self):
        osd_qml = (QS_DIR / "overlays" / "Osd.qml").read_text()
        self.assertIn("headphones:", osd_qml)
        self.assertIn("headphones_mute:", osd_qml)
        qp_qml = (QS_DIR / "panels" / "QuickPanel.qml").read_text()
        self.assertIn("set-sink-port", qp_qml)
        self.assertIn("audioSinkPorts", qp_qml)


FAKE_NMCLI = r'''#!/usr/bin/env python3
import json, os, sys

sc = json.load(open(os.environ["FAKE_NM"]))
args = sys.argv[1:]
with open(os.environ["FAKE_NM_LOG"], "a") as f:
    f.write(json.dumps(args) + "\n")

joined = " ".join(args)
if args == ["-t", "-f", "DEVICE,TYPE", "device"]:
    print("wlan0:wifi")
    sys.exit(0)
if args == ["-t", "-f", "WIFI-HW,WIFI,WWAN-HW,WWAN", "radio"]:
    print("enabled:enabled:missing:disabled")
    sys.exit(0)
if "connection show" in joined and "NAME,UUID,TYPE,DEVICE,ACTIVE,AUTOCONNECT,AUTOCONNECT-PRIORITY,STATE" in joined:
    for c in sc.get("conns", []):
        print(":".join([
            c["name"].replace(":", "\\:"),
            c["uuid"],
            c["type"],
            c.get("device", ""),
            "yes" if c.get("active") else "no",
            "yes" if c.get("autoconnect") else "no",
            str(c.get("priority", 0)),
            c.get("state", ""),
        ]))
    sys.exit(0)
if "802-11-wireless.ssid,802-11-wireless.mode" in joined:
    uuid = args[-1]
    for c in sc.get("conns", []):
        if c["uuid"] == uuid:
            print(f"802-11-wireless.ssid:{c.get('ssid', c['name'])}")
            print(f"802-11-wireless.mode:{c.get('mode', 'infrastructure')}")
            break
    sys.exit(0)
if "device wifi list" in joined:
    for ap in sc.get("aps", []):
        print(f"{ap['ssid']}:{ap.get('security', 'WPA2')}")
    sys.exit(0)
if args[:3] == ["connection", "modify", "uuid"]:
    sys.exit(0)
sys.exit(0)
'''


class _FakeDbusMod:
    class exceptions:
        class DBusException(Exception):
            def get_dbus_message(self):
                return str(self)

    class Interface:
        def __init__(self, obj, iface):
            self._obj = obj

        def GetDeviceByIpIface(self, dev):
            return f"/org/freedesktop/NetworkManager/Devices/{dev}"

        def ActivateConnection(self, con_path, dev_path, spec_path):
            self._obj.activated.append((con_path, dev_path, spec_path))
            return "/org/freedesktop/NetworkManager/ActiveConnection/1"


class _FakeBus:
    def __init__(self):
        self.activated = []

    def get_object(self, service, path):
        return self


class _FakeConn:
    def __init__(self, uuid):
        self.object_path = f"/org/freedesktop/NetworkManager/Settings/{uuid}"


class WifiConnectAutoconnectTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.t = pathlib.Path(self.tmp.name)
        self.bin = self.t / "bin"
        self.bin.mkdir()
        _write_exe(self.bin / "nmcli", FAKE_NMCLI)
        self.scenario = self.t / "scenario.json"
        self.log = self.t / "nm.log"
        self.env = mock.patch.dict(
            os.environ,
            {
                "PATH": f"{self.bin}:/usr/bin:/bin",
                "FAKE_NM": str(self.scenario),
                "FAKE_NM_LOG": str(self.log),
                "HOME": str(self.t / "home"),
                "XDG_CONFIG_HOME": str(self.t / "cfg"),
                "XDG_RUNTIME_DIR": str(self.t / "rt"),
                "WAYLAND_DISPLAY": "",
            },
        )
        self.env.start()
        (self.t / "home").mkdir()
        (self.t / "rt").mkdir()
        self.m = _load_network_module()
        self.m.DRY = False

    def tearDown(self):
        self.env.stop()
        self.tmp.cleanup()

    def _nm_calls(self):
        if not self.log.exists():
            return []
        return [json.loads(line) for line in self.log.read_text().splitlines() if line.strip()]

    def test_saved_profile_with_autoconnect_no_restores_autoconnect_yes(self):
        uuid = "11111111-2222-3333-4444-555555555555"
        self.scenario.write_text(json.dumps({
            "conns": [{
                "name": "OfficeWiFi",
                "ssid": "OfficeWiFi",
                "uuid": uuid,
                "type": "802-11-wireless",
                "active": False,
                "autoconnect": False,
            }],
            "aps": [{"ssid": "OfficeWiFi", "security": "WPA2"}],
        }))
        fake_bus = _FakeBus()
        stdout = io.StringIO()
        with mock.patch.object(self.m, "bus", return_value=(_FakeDbusMod, fake_bus)), \
             mock.patch.object(self.m, "nm_conn", return_value=_FakeConn(uuid)), \
             mock.patch.object(self.m, "wait_active", return_value=(True, 0)), \
             contextlib.redirect_stdout(stdout):
            rc = self.m.wifi_connect("OfficeWiFi", "", False)

        self.assertEqual(rc, 0)
        self.assertIn("Connected to OfficeWiFi.", stdout.getvalue())
        self.assertEqual(len(fake_bus.activated), 1)
        self.assertIn(
            ["connection", "modify", "uuid", uuid, "connection.autoconnect", "yes"],
            self._nm_calls(),
        )

    def test_failed_activation_does_not_enable_autoconnect(self):
        uuid = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"
        self.scenario.write_text(json.dumps({
            "conns": [{
                "name": "OfficeWiFi",
                "ssid": "OfficeWiFi",
                "uuid": uuid,
                "type": "802-11-wireless",
                "active": False,
                "autoconnect": False,
            }],
            "aps": [{"ssid": "OfficeWiFi", "security": "WPA2"}],
        }))
        fake_bus = _FakeBus()
        stderr = io.StringIO()
        with mock.patch.object(self.m, "bus", return_value=(_FakeDbusMod, fake_bus)), \
             mock.patch.object(self.m, "nm_conn", return_value=_FakeConn(uuid)), \
             mock.patch.object(self.m, "wait_active", return_value=(False, 7)), \
             contextlib.redirect_stderr(stderr):
            rc = self.m.wifi_connect("OfficeWiFi", "", False)

        self.assertEqual(rc, 1)
        self.assertNotIn(
            ["connection", "modify", "uuid", uuid, "connection.autoconnect", "yes"],
            self._nm_calls(),
        )

    def test_dry_run_reports_autoconnect_without_modifying_nm(self):
        uuid = "99999999-8888-7777-6666-555555555555"
        self.scenario.write_text(json.dumps({
            "conns": [{
                "name": "CafeNet",
                "ssid": "CafeNet",
                "uuid": uuid,
                "type": "802-11-wireless",
                "active": False,
                "autoconnect": False,
            }],
            "aps": [{"ssid": "CafeNet", "security": "WPA2"}],
        }))
        self.m.DRY = True
        stdout = io.StringIO()
        with contextlib.redirect_stdout(stdout):
            rc = self.m.wifi_connect("CafeNet", "", False)

        self.assertEqual(rc, 0)
        payload = json.loads(stdout.getvalue())
        self.assertTrue(payload["dry_run"])
        self.assertEqual(payload["plan"]["update_saved"], uuid)
        self.assertTrue(payload["plan"]["autoconnect"])
        self.assertIn(
            f"nmcli connection modify uuid {uuid} connection.autoconnect yes",
            payload["plan"]["steps"],
        )
        self.assertFalse(
            any(call[:2] == ["connection", "modify"] for call in self._nm_calls()),
            "dry-run must not execute nmcli connection modify",
        )


if __name__ == "__main__":
    unittest.main()
