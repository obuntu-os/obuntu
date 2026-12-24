#!/usr/bin/env python3
"""obuntu-network: which properties a DNS choice writes. Never talks to NetworkManager."""
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401
import importlib.machinery
import importlib.util
import pathlib
import sys
import unittest
from unittest import mock

BIN = pathlib.Path(__file__).resolve().parents[3] / "bin" / "obuntu-network"
sys.dont_write_bytecode = True


def load():
    loader = importlib.machinery.SourceFileLoader("obuntu_network_under_test", str(BIN))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    m = importlib.util.module_from_spec(spec)
    sys.modules[loader.name] = m
    loader.exec_module(m)
    return m


class DnsProps(unittest.TestCase):
    def props(self, ipv6_method, preset="quad9", **kw):
        m = load()
        with mock.patch.object(m, "conn_props", return_value={"ipv6.method": ipv6_method}):
            return dict(m.dns_props({"uuid": "u"}, preset, **kw))

    def test_ipv6_servers_only_where_networkmanager_takes_them(self):
        self.assertIn("ipv6.dns", self.props("auto"))
        for method in ("link-local", "disabled", "ignore"):
            for preset in ("quad9", "auto"):
                self.assertFalse([k for k in self.props(method, preset) if k.startswith("ipv6.")], (method, preset))

    def test_link_local_also_when_the_form_says_ipv6_is_on(self):
        self.assertNotIn("ipv6.dns", self.props("link-local", ipv6_disabled=False))
        self.assertIn("ipv6.dns", self.props("disabled", ipv6_disabled=False))      # being switched on in the same save


if __name__ == "__main__":
    unittest.main()
