"""Organisation-managed AI / voice settings (/etc/obuntu/managed/ai.json) win over user settings.

    cd overlay/usr/local/lib/obuntu && python3 -m unittest -q ai.managed_tests
"""
from __future__ import annotations

import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import json  # noqa: E402
import os  # noqa: E402
import pathlib  # noqa: E402
import subprocess  # noqa: E402
import tempfile  # noqa: E402
import unittest  # noqa: E402
from unittest import mock  # noqa: E402

from ai import providers as ap  # noqa: E402

LIB = pathlib.Path(__file__).resolve().parents[1]
USER_HYBRID = '[ai]\nmode = "hybrid"\nallow_cloud_providers = true\nallow_subscriptions = true\n' \
              '[computer]\nenabled = true\nallow_mcp_control = true\nallow_cloud_screenshots = true\n' \
              'allow_phone_companion = true\nallow_phone_polkit = true\nallow_phone_while_locked = true\n'
ORG = {"schema": 1, "managed": True, "org": "Example Ltd", "serial": 3,
       "ai": {"mode": "local", "computer_control": False, "allow_mcp_control": False, "allow_cloud_screenshots": False},
       "voice": {"cloud_dictation": False}}


class ManagedTests(unittest.TestCase):
    def setUp(self):
        self.d = pathlib.Path(tempfile.mkdtemp())
        (self.d / "ai-policy.toml").write_text(USER_HYBRID)
        self.patches = [mock.patch.object(ap, "POLICY_PATH", self.d / "ai-policy.toml"),
                        mock.patch.object(ap, "MANAGED_AI_PATH", self.d / "ai.json")]
        for p in self.patches:
            p.start()

    def tearDown(self):
        for p in self.patches:
            p.stop()
        for f in self.d.iterdir():
            f.unlink()
        self.d.rmdir()

    def manage(self, doc=ORG):
        (self.d / "ai.json").write_text(json.dumps(doc))

    def test_unmanaged_machine_keeps_the_users_choice(self):
        pol = ap.load_full_policy()
        self.assertEqual((pol["ai"]["mode"], pol["computer"]["enabled"], pol["managed"]), ("hybrid", True, None))
        self.assertTrue(ap.voice_cloud_allowed())
        self.assertEqual(ap.managed_label("ai.mode", pol), "")

    def test_organisation_wins(self):
        self.manage()
        pol = ap.load_full_policy()
        self.assertEqual(pol["ai"]["mode"], "local")
        self.assertFalse(pol["computer"]["enabled"])
        self.assertFalse(pol["computer"]["allow_mcp_control"])
        self.assertFalse(pol["computer"]["allow_cloud_screenshots"])
        self.assertFalse(ap.voice_cloud_allowed())
        self.assertEqual(ap.managed_label("ai.mode", pol), "Set by Example Ltd")
        self.assertEqual(ap.managed_label("ai.allow_subscriptions", pol), "")       # not set by the org

    def test_routing_blocks_cloud_when_the_org_says_local(self):
        self.manage()
        ok, why = ap.policy_allows("claude-sub", ap.load_policy())
        self.assertFalse(ok)
        self.assertTrue(ap.policy_allows("ollama", ap.load_policy())[0])

    def _voice_call(self, task):
        tried = []
        with mock.patch.object(ap, "build_candidate_chain", return_value=[("anthropic", "x"), ("ollama", "y")]), \
                mock.patch.object(ap, "_call_anthropic", side_effect=lambda *a, **k: (tried.append("anthropic"), ("cloud", "anthropic:x"))[1]), \
                mock.patch.object(ap, "_call_ollama", side_effect=lambda *a, **k: (tried.append("ollama"), ("local", "ollama:y"))[1]), \
                mock.patch.object(ap, "get_api_key", return_value="test-key"), \
                mock.patch.object(ap, "_ao", None, create=True), \
                mock.patch.object(ap, "_au", None, create=True):
            text, _ = ap.chat_complete([{"role": "user", "content": "hello"}], task=task)
        return text, tried

    def test_voice_text_stays_local_when_the_org_says_so(self):
        self.manage({**ORG, "ai": {"mode": "hybrid", "allow_cloud_providers": True, "allow_subscriptions": True}})
        self.assertEqual(self._voice_call("voice"), ("local", ["ollama"]))   # cloud skipped for voice
        self.assertEqual(self._voice_call("chat")[1], ["anthropic"])          # other jobs may use cloud
        from voice import engine
        llm = engine.LLM.__new__(engine.LLM)
        llm.spec = "https://api.example.com/v1#big"
        with self.assertRaises(RuntimeError):
            llm.chat("s", "u")

    def test_pilot_and_mcp_say_who_turned_it_off(self):
        self.manage()
        env = dict(os.environ, PYTHONPATH=str(LIB))
        code = ("import sys, json; sys.path.insert(0, %r); from unittest import mock; from ai import providers as ap;"
                "import pathlib; ap.POLICY_PATH = pathlib.Path(%r); ap.MANAGED_AI_PATH = pathlib.Path(%r);"
                "from system import agent_layer as al; print(al.Layer().blocked())") % (
                    str(LIB), str(self.d / "ai-policy.toml"), str(self.d / "ai.json"))
        r = subprocess.run([__import__("sys").executable, "-c", code], env=env, capture_output=True, text=True, timeout=30)
        self.assertIn("Example Ltd", r.stdout, r.stderr)

    def test_phone_polkit_and_while_locked_managed_override_user_prefs(self):
        from companion import core as phone_core

        # Unmanaged: user ai-policy.toml and user prefs allow both
        pol = ap.load_full_policy()
        self.assertTrue(pol["computer"]["allow_phone_polkit"])
        self.assertTrue(pol["computer"]["allow_phone_while_locked"])
        self.assertTrue(phone_core.policy_allows_polkit()[0])
        self.assertTrue(phone_core.policy_allows_while_locked()[0])
        self.assertTrue(phone_core.locked_prompts_allowed({"allow_while_locked": True})[0])

        # Managed ai.json turns both off: organisation wins over ai-policy.toml and user prefs
        self.manage({
            "schema": 1, "managed": True, "org": "Example Ltd", "serial": 4,
            "ai": {"allow_phone_companion": True, "allow_phone_polkit": False, "allow_phone_while_locked": False},
            "voice": {},
        })
        pol = ap.load_full_policy()
        self.assertFalse(pol["computer"]["allow_phone_polkit"])
        self.assertFalse(pol["computer"]["allow_phone_while_locked"])
        self.assertEqual(ap.managed_label("ai.allow_phone_polkit", pol), "Set by Example Ltd")
        self.assertEqual(ap.managed_label("ai.allow_phone_while_locked", pol), "Set by Example Ltd")

        ok_pk, why_pk = phone_core.policy_allows_polkit()
        self.assertFalse(ok_pk)
        self.assertIn("organisation", why_pk)

        ok_lk, why_lk = phone_core.locked_prompts_allowed({"allow_while_locked": True})
        self.assertFalse(ok_lk)
        self.assertIn("organisation", why_lk)


if __name__ == "__main__":
    unittest.main()
