#!/usr/bin/env python3
import json
import os
import pathlib
import tempfile
import unittest

from system import tailscale_multi as M


class TailscaleMultiTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        root = pathlib.Path(self.tmp.name)
        self.old_env = {k: os.environ.get(k) for k in ("XDG_CONFIG_HOME", "XDG_STATE_HOME", "XDG_RUNTIME_DIR")}
        os.environ["XDG_CONFIG_HOME"] = str(root / "cfg")
        os.environ["XDG_STATE_HOME"] = str(root / "state")
        os.environ["XDG_RUNTIME_DIR"] = str(root / "run")
        self.addCleanup(self._restore_env)

    def _restore_env(self):
        for k, v in self.old_env.items():
            if v is None:
                os.environ.pop(k, None)
            else:
                os.environ[k] = v

    def test_slugify_validation(self):
        self.assertEqual(M.slugify("Work Account!"), "work-account")
        for bad in ("", "   ", "---", "../etc"):
            if bad == "../etc":
                self.assertEqual(M.slugify(bad), "etc")
            else:
                with self.assertRaises(ValueError):
                    M.slugify(bad)

    def test_separate_profiles_get_distinct_ports_state_and_sockets(self):
        p1 = M.create_profile("Work")
        p2 = M.create_profile("Client A")
        self.assertNotEqual(p1["socks_port"], p2["socks_port"])
        self.assertNotEqual(p1["http_port"], p2["http_port"])
        self.assertNotEqual(M.socket_path(p1["slug"]), M.socket_path(p2["slug"]))
        self.assertNotEqual(M.state_dir(p1["slug"]), M.state_dir(p2["slug"]))

        c1 = M.daemon_cmd(p1)
        self.assertIn("--tun=userspace-networking", c1)
        self.assertIn(f"--socks5-server=127.0.0.1:{p1['socks_port']}", c1)
        self.assertIn(f"--outbound-http-proxy-listen=127.0.0.1:{p1['http_port']}", c1)

        env1 = M.proxy_env(p1, {})
        env2 = M.proxy_env(p2, {})
        self.assertEqual(env1["ALL_PROXY"], f"socks5h://127.0.0.1:{p1['socks_port']}")
        self.assertEqual(env2["HTTP_PROXY"], f"http://127.0.0.1:{p2['http_port']}")
        self.assertNotEqual(env1["OBUNTU_TAILSCALE_SOCKET"], env2["OBUNTU_TAILSCALE_SOCKET"])

    def test_status_parses_isolated_daemon_json(self):
        p1 = M.create_profile("Work")
        sock = M.socket_path(p1["slug"])
        sock.parent.mkdir(parents=True, exist_ok=True)
        sock.write_text("")

        def fake_run(cmd):
            if cmd[:3] == ["systemctl", "--user", "is-active"]:
                return 0, "active", ""
            if cmd[0] == "tailscale":
                return 0, json.dumps({
                    "BackendState": "Running",
                    "Self": {"TailscaleIPs": ["100.64.10.2"]},
                    "CurrentTailnet": {"Name": "work.example"},
                    "Peer": {"a": {"Online": True}, "b": {"Online": False}},
                }), ""
            return 1, "", ""

        st = M.profile_status(p1, runner=fake_run)
        self.assertTrue(st["running"])
        self.assertEqual(st["backend"], "Running")
        self.assertEqual(st["ip"], "100.64.10.2")
        self.assertEqual(st["tailnet"], "work.example")
        self.assertEqual(st["online_peers"], 1)


if __name__ == "__main__":
    unittest.main()
