#!/usr/bin/env python3
"""Offline tests for ai.usage + ai.orchestrator (synthetic data only).

Run:  python3 /usr/local/lib/obuntu/ai/usage_tests.py
Uses a throwaway HOME/XDG dirs; never reads real logs, never calls a provider.
"""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import json
import os
import pathlib
import sys
import tempfile
import time
import unittest

_TMP = tempfile.mkdtemp(prefix="obuntu-usage-tests-")
os.environ.update(HOME=_TMP, XDG_STATE_HOME=f"{_TMP}/state", XDG_CACHE_HOME=f"{_TMP}/cache",
                  XDG_CONFIG_HOME=f"{_TMP}/config", XDG_RUNTIME_DIR=f"{_TMP}/run")
pathlib.Path(f"{_TMP}/run").mkdir(parents=True)
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))  # .../lib/obuntu

from ai import usage as au  # noqa: E402
from ai import orchestrator as ao  # noqa: E402

NOW = time.time()


def recent(seconds: float) -> float:
    """That many seconds ago, but never yesterday: "today" totals must also hold when the tests run just after midnight."""
    return max(time.time() - seconds, au.local_midnight() + 1)


def _no_network(*a, **k):
    raise AssertionError("tests must never call a provider")


au._http_json = _no_network


def prov(pid, kind, ready=True, signed_in=True, installed=True, vision=False, model="auto", models=None,
         allowed=True):
    return {"id": pid, "kind": kind, "ready": ready, "signed_in": signed_in, "installed": installed,
            "configured": ready, "policy_allowed": allowed, "policy_reason": "" if allowed else "blocked",
            "supports_vision": vision, "model": model, "models": models or []}


def use(pid, rem=None, limited=False, exact=True, unlimited=False, windows=None, recent_fails=0):
    p = {"id": pid, "remaining_pct": rem, "exact": exact, "unlimited": unlimited,
         "windows": windows or [], "obuntu": {"recent_fails": recent_fails}}
    if limited:
        p["rate_limited"] = {"until": au.iso(NOW + 600), "reason": "test limit", "resets_in": 600}
    return p


STATUS = [
    prov("claude-sub", "subscription", model="sonnet"),
    prov("codex-sub", "subscription", model="gpt-5-codex"),
    prov("gemini-sub", "subscription", model="gemini-2.5-pro"),
    prov("ollama", "local", vision=True, models=["qwen3:4b", "qwen3:14b", "qwen2.5vl:7b"]),
]
HYBRID = {"mode": "hybrid"}


def snap(*ps):
    return {"providers": list(ps)}


class Orchestrator(unittest.TestCase):
    def pick(self, job="coding", usage=None, policy=HYBRID, routes=None, status=None, tokens=0, **kw):
        return ao.choose(job, tokens, providers_status=status or STATUS, usage=usage or snap(),
                         policy=policy, routes=routes or {}, **kw)

    def test_healthy_prefers_strong_cloud_for_coding(self):
        r = self.pick(usage=snap(use("claude-sub", 80), use("codex-sub", 90), use("gemini-sub", 95)))
        self.assertIn(r["provider"], ("claude-sub", "codex-sub"))

    def test_user_route_wins(self):
        r = self.pick(routes={"code": "gemini-sub:gemini-2.5-pro"},
                      usage=snap(use("claude-sub", 80), use("codex-sub", 90), use("gemini-sub", 95)))
        self.assertEqual(r["provider"], "gemini-sub")
        self.assertIn("route", r["reason"])

    def test_low_quota_avoided(self):
        r = self.pick(usage=snap(use("claude-sub", 6), use("codex-sub", 90), use("gemini-sub", 95)))
        self.assertNotEqual(r["provider"], "claude-sub")
        last = [a for a in r["alternatives"] if a["provider"] == "claude-sub"]
        self.assertTrue(last and last[0]["last_resort"])

    def test_low_quota_route_still_avoided(self):
        r = self.pick(routes={"code": "claude-sub"},
                      usage=snap(use("claude-sub", 5), use("codex-sub", 60), use("gemini-sub", 95)))
        self.assertNotEqual(r["provider"], "claude-sub")

    def test_rate_limited_excluded(self):
        r = self.pick(usage=snap(use("claude-sub", 50, limited=True), use("codex-sub", 50, limited=True),
                                 use("gemini-sub", 90)))
        self.assertEqual(r["provider"], "gemini-sub")
        whys = {e["provider"]: e["why"] for e in r["excluded"]}
        self.assertIn("rate-limited", whys["claude-sub"])

    def test_all_cloud_low_prefers_local(self):
        r = self.pick(usage=snap(use("claude-sub", 15), use("codex-sub", 12), use("gemini-sub", 20)))
        self.assertEqual(r["provider"], "ollama")
        self.assertIn("cloud quota low", r["reason"])

    def test_local_only_policy(self):
        r = self.pick(policy={"mode": "local"}, usage=snap(use("claude-sub", 100)))
        self.assertEqual(r["provider"], "ollama")
        self.assertTrue(all(e["why"] == "policy is local-only"
                            for e in r["excluded"] if e["provider"].endswith("-sub")))

    def test_usage_signed_out_excluded(self):
        u = use("gemini-sub", None)
        u.update(installed=True, signed_in=False)
        r = self.pick(routes={"code": "gemini-sub:gemini-2.5-pro"},
                      usage=snap(use("claude-sub", 80), use("codex-sub", 90), u))
        self.assertNotEqual(r["provider"], "gemini-sub")
        self.assertEqual({e["provider"]: e["why"] for e in r["excluded"]}["gemini-sub"], "not signed in")

    def test_signed_out_and_not_installed(self):
        st = [prov("claude-sub", "subscription", ready=False, signed_in=False),
              prov("codex-sub", "subscription", ready=False, installed=False),
              prov("gemini-sub", "subscription", model="gemini-2.5-pro")]
        r = self.pick(status=st, usage=snap(use("gemini-sub", 70)))
        self.assertEqual(r["provider"], "gemini-sub")
        whys = {e["provider"]: e["why"] for e in r["excluded"]}
        self.assertEqual(whys["claude-sub"], "not signed in")
        self.assertEqual(whys["codex-sub"], "CLI not installed")

    def test_nothing_usable(self):
        st = [prov("claude-sub", "subscription", ready=False, signed_in=False)]
        r = self.pick(status=st, policy={"mode": "local"})
        self.assertIsNone(r["provider"])
        self.assertIn("no usable model", r["reason"])

    def test_vision_needs_vision(self):
        r = self.pick(job="vision", usage=snap(use("claude-sub", 90)))
        self.assertEqual(r["provider"], "ollama")
        self.assertEqual(r["model"], "qwen2.5vl:7b")

    def test_fast_job_local_small_model(self):
        r = self.pick(job="fast", usage=snap(use("claude-sub", 90), use("codex-sub", 90), use("gemini-sub", 90)))
        self.assertEqual(r["provider"], "ollama")
        self.assertEqual(r["model"], "qwen3:4b")

    def test_fast_job_on_a_subscription_uses_its_small_model(self):
        # Token saving: a quick job on Claude Pro/Max runs on Haiku, not the plan's default model.
        st = [prov("claude-sub", "subscription", model="sonnet")]
        r = self.pick(job="fast", status=st, usage=snap(use("claude-sub", 90)))
        self.assertEqual((r["provider"], r["model"]), ("claude-sub", "haiku"))
        r = self.pick(job="coding", status=st, usage=snap(use("claude-sub", 90)))
        self.assertEqual(r["model"], "sonnet")
        st[0]["model"] = "opus"            # the person picked a model: respected for every job
        self.assertEqual(self.pick(job="fast", status=st, usage=snap(use("claude-sub", 90)))["model"], "opus")

    def test_task_costs_group_by_task_counts_only(self):
        rows = [
            {"ts": NOW - 30, "provider": "claude-sub", "model": "sonnet", "job": "computer", "in": 900, "out": 40,
             "ms": 2000, "ok": True, "est": False, "src": "pilot", "session": "p1"},
            {"ts": NOW - 20, "provider": "claude-sub", "model": "sonnet", "job": "computer", "in": 300, "out": 20,
             "ms": 1500, "ok": True, "est": False, "src": "pilot", "session": "p1"},
            {"ts": NOW - 10, "provider": "codex-sub", "model": "", "job": "coding", "in": 5000, "out": 800,
             "ms": 9000, "ok": False, "est": True, "src": "tasks", "session": "t7"},
            {"ts": NOW - 5, "provider": "ollama", "model": "qwen3:4b", "job": "fast", "in": 50, "out": 5,
             "ms": 300, "ok": True, "est": True, "src": "obuntu"},          # no task id: not a task
        ]
        out = au.task_costs(rows=rows)
        self.assertEqual([t["id"] for t in out], ["t7", "p1"])
        p1 = out[1]
        self.assertEqual((p1["in"], p1["out"], p1["total"], p1["calls"], p1["ms"]), (1200, 60, 1260, 2, 3500))
        self.assertEqual(p1["providers"], ["claude-sub:sonnet"])
        self.assertEqual((out[0]["failed"], out[0]["estimated"], out[0]["providers"]), (1, True, ["codex-sub:default"]))

    def test_scoped_window_blocks_that_model_only(self):
        w = [{"label": "Weekly (Opus)", "scope": "Opus", "remaining_pct": 2}]
        st = [prov("claude-sub", "subscription", model="opus"), prov("codex-sub", "subscription", model="gpt-5")]
        r = self.pick(status=st, usage=snap(use("claude-sub", 80, windows=w), use("codex-sub", 70)))
        self.assertEqual(r["provider"], "codex-sub")
        st[0]["model"] = "sonnet"
        r = self.pick(status=st, usage=snap(use("claude-sub", 80, windows=w), use("codex-sub", 70)))
        self.assertEqual(r["provider"], "claude-sub")

    def test_recent_failures_penalised(self):
        st = [prov("claude-sub", "subscription"), prov("codex-sub", "subscription")]
        r = self.pick(status=st, usage=snap(use("claude-sub", 90, recent_fails=3), use("codex-sub", 90)))
        self.assertEqual(r["provider"], "codex-sub")

    def test_rank_candidates_moves_limited_last(self):
        s = {"providers": [au._finish(dict(au._base("claude-sub", "c", "subscription"), available=True,
                                           rate_limited={"until": au.iso(NOW + 60), "reason": "x",
                                                         "resets_in": 60}))]}
        order, notes = ao.rank_candidates([("claude-sub", None), ("ollama", None)], usage=s)
        self.assertEqual(order[0][0], "ollama")
        self.assertTrue(notes)


class Fallback(unittest.TestCase):
    def test_switch_on_rate_limit_then_success(self):
        calls = []

        def call(pid, model):
            calls.append(pid)
            if len(calls) == 1:
                raise RuntimeError("HTTP 429: rate_limit_error, retry-after: 120")
            return "ok", {"in_tokens": 10, "out_tokens": 5}

        st = [prov("claude-sub", "subscription"), prov("codex-sub", "subscription")]
        text, sess = ao.run("coding", call, 100, providers_status=st, policy=HYBRID, routes={},
                            usage=snap(use("claude-sub", 90), use("codex-sub", 80)))
        self.assertEqual(text, "ok")
        self.assertEqual(sess["switches"], 1)
        self.assertEqual(sess["status"], "done")
        self.assertEqual(sess["provider"], calls[1])
        lim = au.active_limits()
        self.assertIn(calls[0], lim)
        self.assertGreater(lim[calls[0]]["until"], NOW + 60)
        self.assertEqual(ao.get_session(sess["id"])["switches"], 1)
        au.clear_limited(calls[0])

    def test_no_switch_on_plain_error_and_only_one_retry(self):
        n = {"c": 0}

        def bad(pid, model):
            n["c"] += 1
            raise RuntimeError("usage limit reached")

        st = [prov("claude-sub", "subscription"), prov("codex-sub", "subscription"),
              prov("gemini-sub", "subscription")]
        with self.assertRaises(RuntimeError):
            ao.run("coding", bad, providers_status=st, policy=HYBRID, routes={},
                   usage=snap(use("claude-sub", 90), use("codex-sub", 80), use("gemini-sub", 80)))
        self.assertEqual(n["c"], 2)                      # first try + one switch
        for p in ("claude-sub", "codex-sub", "gemini-sub"):
            au.clear_limited(p)

        def bug(pid, model):
            n["c"] += 1
            raise ValueError("bad json in answer")

        n["c"] = 0
        with self.assertRaises(ValueError):
            ao.run("coding", bug, providers_status=st, policy=HYBRID, routes={}, usage=snap())
        self.assertEqual(n["c"], 1)


class Usage(unittest.TestCase):
    def test_classify(self):
        self.assertEqual(au.classify_error("Error 429 Too Many Requests"), "rate_limit")
        self.assertEqual(au.classify_error("You exceeded your current quota"), "quota")
        self.assertEqual(au.classify_error("Claude AI usage limit reached|1797350000"), "rate_limit")
        self.assertEqual(au.classify_error("RESOURCE_EXHAUSTED"), "rate_limit")
        self.assertEqual(au.classify_error("401 Unauthorized"), "auth")
        self.assertEqual(au.classify_error("overloaded_error"), "overloaded")
        self.assertEqual(au.classify_error("weird"), "other")
        self.assertAlmostEqual(au.parse_retry_after("limit reached|1797350000"), 1797350000)
        self.assertAlmostEqual(au.parse_retry_after("Please try again in 2m30s") - time.time(), 150, delta=3)

    def test_record_and_stats(self):
        au.record("anthropic", "claude-x", 100, 50, 1200, True, "smart")
        au.record("anthropic", "claude-x", 0, 0, 300, False, "smart", error="secret prompt text 500 boom")
        raw = au.USAGE_LOG.read_text()
        self.assertNotIn("secret prompt", raw)            # error text is never stored
        st = au._obuntu_stats(au.read_log(), "anthropic")
        self.assertEqual(st["calls_today"], 2)
        self.assertEqual(st["fails_today"], 1)
        self.assertEqual(st["in_today"], 100)

    def test_window_rollover_and_levels(self):
        w = au._window("five_hour", "5-hour", 95, NOW - 10, 300, True, "t", NOW - 4000)
        self.assertEqual(w["used_pct"], 0.0)
        self.assertFalse(w["exact"])
        self.assertEqual(au.level_for(8), "crit")
        self.assertEqual(au.level_for(20), "warn")
        self.assertEqual(au.level_for(60), "ok")

    def test_codex_rollout_parse(self):
        d = pathlib.Path(_TMP) / ".codex/sessions/2026/12/15"
        d.mkdir(parents=True, exist_ok=True)
        ts = au.iso(recent(60))
        lines = [
            {"timestamp": ts, "type": "turn_context", "payload": {"model": "gpt-5-codex", "cwd": "/x"}},
            {"timestamp": ts, "type": "event_msg", "payload": {
                "type": "token_count",
                "info": {"last_token_usage": {"input_tokens": 1000, "cached_input_tokens": 400,
                                              "output_tokens": 200}},
                "rate_limits": {"primary": {"used_percent": 42.0, "window_minutes": 300, "resets_in_seconds": 3600},
                                "secondary": {"used_percent": 91.5, "window_minutes": 10080,
                                              "resets_at": int(NOW + 86400)}}}},
        ]
        (d / "rollout-test.jsonl").write_text("\n".join(json.dumps(x) for x in lines) + "\n")
        real_which = au._which
        au._which = lambda name: None          # same result whether or not this PC has codex installed
        try:
            p = au.collect_codex({}, au._Index(), [])
        finally:
            au._which = real_which
        self.assertTrue(p["exact"])
        self.assertAlmostEqual(p["remaining_pct"], 8.5)
        self.assertEqual(p["level"], "crit")
        self.assertEqual(p["tokens"]["today"]["in"] + p["tokens"]["today"]["cache_read"], 1000)
        ok, why = au.can_run("codex-sub", 0, {"providers": [p]})
        self.assertFalse(ok)

    def test_claude_cached_utilisation(self):
        home = pathlib.Path(_TMP)
        (home / ".claude/projects/p").mkdir(parents=True, exist_ok=True)
        (home / ".claude/.credentials.json").write_text(json.dumps(
            {"claudeAiOauth": {"subscriptionType": "max", "rateLimitTier": "default_claude_max_20x"}}))
        (home / ".claude.json").write_text(json.dumps({"cachedUsageUtilization": {
            "fetchedAtMs": int(NOW * 1000), "utilization": {"limits": [
                {"kind": "session", "group": "session", "percent_precise": 81.0,
                 "resets_at": au.iso(NOW + 3600)},
                {"kind": "weekly_all", "group": "weekly", "percent_precise": 40.0,
                 "resets_at": au.iso(NOW + 5 * 86400)}]}}}))
        msg = {"type": "assistant", "timestamp": au.iso(recent(120)), "requestId": "r1",
               "message": {"id": "m1", "model": "claude-sonnet-x", "content": [{"type": "text", "text": "PRIVATE"}],
                           "usage": {"input_tokens": 10, "output_tokens": 20, "cache_read_input_tokens": 1000,
                                     "cache_creation_input_tokens": 30}}}
        (home / ".claude/projects/p/s.jsonl").write_text(json.dumps(msg) + "\n" + json.dumps(msg) + "\n")
        p = au.collect_claude({}, au._Index(), [])
        self.assertEqual(p["plan"], "max20")
        self.assertAlmostEqual(p["remaining_pct"], 19.0)
        self.assertEqual(p["level"], "warn")
        self.assertEqual(p["tokens"]["today"]["requests"], 1)       # streamed duplicates de-duplicated
        self.assertEqual(p["tokens"]["block"]["total"], 60)
        self.assertNotIn("PRIVATE", json.dumps(p))
        self.assertNotIn("PRIVATE", au.INDEX_FILE.read_text() if au.INDEX_FILE.exists() else "")



class ClaudeLive(unittest.TestCase):
    def setUp(self):
        (au.CACHE_DIR / "claude-live-usage.json").unlink(missing_ok=True)
        cred = pathlib.Path(_TMP) / ".claude/.credentials.json"
        cred.parent.mkdir(parents=True, exist_ok=True)
        cred.write_text(json.dumps({"claudeAiOauth": {"accessToken": "tok-SECRET",
                                                      "expiresAt": (time.time() + 3600) * 1000}}))
        self.calls = 0
        self._orig = au._claude_live_fetch

    def tearDown(self):
        au._claude_live_fetch = self._orig
        (au.CACHE_DIR / "claude-live-usage.json").unlink(missing_ok=True)

    def test_live_windows_and_cache(self):
        reset = time.strftime("%Y-%m-%dT%H:%M:%S+00:00", time.gmtime(time.time() + 3600))
        def fake(token):
            self.calls += 1
            self.assertEqual(token, "tok-SECRET")
            return {"five_hour": {"utilization": 42.0, "resets_at": reset},
                    "seven_day": {"utilization": 7.0, "resets_at": reset},
                    "limits": [{"kind": "weekly_scoped", "percent": 3, "resets_at": reset,
                                "scope": {"model": {"display_name": "Fable"}}}]}
        au._claude_live_fetch = fake
        wins, err = au._claude_live_windows({})
        self.assertEqual(err, "")
        by = {w["id"]: w for w in wins}
        self.assertEqual(by["five_hour"]["used_pct"], 42.0)
        self.assertTrue(by["five_hour"]["exact"])
        self.assertEqual(by["weekly_scoped:fable"]["used_pct"], 3.0)
        au._claude_live_windows({})                      # cached: no second request
        self.assertEqual(self.calls, 1)
        self.assertNotIn("tok-SECRET", (au.CACHE_DIR / "claude-live-usage.json").read_text())

    def test_errors_back_off_and_opt_out(self):
        import urllib.error
        def boom(token):
            self.calls += 1
            raise urllib.error.HTTPError(au.CLAUDE_USAGE_URL, 429, "Too Many", {}, None)
        au._claude_live_fetch = boom
        wins, err = au._claude_live_windows({})
        self.assertEqual(wins, [])
        self.assertIn("throttling", err)
        au._claude_live_windows({})
        self.assertEqual(self.calls, 1)                  # backing off
        self.assertEqual(au._claude_live_windows({"claude": {"live": False}}), ([], ""))


def _jwt(exp):
    import base64
    body = base64.urlsafe_b64encode(json.dumps({"exp": int(exp)}).encode()).decode().rstrip("=")
    return f"hdr.{body}.sig-SECRET"


class CodexLive(unittest.TestCase):
    def setUp(self):
        (au.CACHE_DIR / "codex-live-usage.json").unlink(missing_ok=True)
        self.auth = pathlib.Path(_TMP) / ".codex/auth.json"
        self.auth.parent.mkdir(parents=True, exist_ok=True)
        self.auth.write_text(json.dumps({"tokens": {"access_token": _jwt(time.time() + 3600),
                                                    "account_id": "acct-SECRET", "id_token": "id-SECRET"}}))
        self.calls = 0
        self._orig = au._codex_live_fetch

    def tearDown(self):
        au._codex_live_fetch = self._orig
        self.auth.unlink(missing_ok=True)
        (au.CACHE_DIR / "codex-live-usage.json").unlink(missing_ok=True)

    def test_live_windows_cache_and_collect(self):
        def fake(token, account):
            self.calls += 1
            self.assertTrue(token.endswith("sig-SECRET"))
            self.assertEqual(account, "acct-SECRET")
            return {"plan_type": "plus", "email": "me@example.com", "credits": {"has_credits": False},
                    "rate_limit": {"primary_window": {"used_percent": 30, "limit_window_seconds": 18000,
                                                      "reset_at": int(time.time() + 3600)},
                                   "secondary_window": {"used_percent": 70, "limit_window_seconds": 604800,
                                                        "reset_at": int(time.time() + 86400)}}}
        au._codex_live_fetch = fake
        p = au.collect_codex({}, au._Index(), [])
        by = {w["label"]: w for w in p["windows"]}
        self.assertEqual(by["5-hour"]["used_pct"], 30.0)
        self.assertEqual(by["Weekly"]["used_pct"], 70.0)
        self.assertEqual(by["Weekly"]["source"], "ChatGPT (live)")
        self.assertEqual(p["plan"], "plus")
        self.assertAlmostEqual(p["remaining_pct"], 30.0)
        au._codex_live_windows({})
        self.assertEqual(self.calls, 1)                  # cached: one request per TTL
        cached = (au.CACHE_DIR / "codex-live-usage.json").read_text()
        for secret in ("SECRET", "example.com"):
            self.assertNotIn(secret, cached)
            self.assertNotIn(secret, json.dumps(p))

    def test_expired_token_not_refreshed(self):
        self.auth.write_text(json.dumps({"tokens": {"access_token": _jwt(time.time() - 60)}}))
        au._codex_live_fetch = lambda *a: self.fail("must not call with an expired token")
        wins, _d, err = au._codex_live_windows({})
        self.assertEqual(wins, [])
        self.assertIn("expired", err)

    def test_refused_backs_off_and_opt_out(self):
        import urllib.error
        def boom(*a):
            self.calls += 1
            raise urllib.error.HTTPError(au.CODEX_USAGE_URL, 401, "Unauthorized", {}, None)
        au._codex_live_fetch = boom
        wins, _d, err = au._codex_live_windows({})
        self.assertIn("sign in again", err)
        au._codex_live_windows({})
        self.assertEqual(self.calls, 1)
        self.assertEqual(au._codex_live_windows({"codex": {"live": False}})[0], [])


class GeminiLive(unittest.TestCase):
    def setUp(self):
        (au.CACHE_DIR / "gemini-live-usage.json").unlink(missing_ok=True)
        self.cred = pathlib.Path(_TMP) / ".gemini/oauth_creds.json"
        self.cred.parent.mkdir(parents=True, exist_ok=True)
        self.cred.write_text(json.dumps({"access_token": "ya29-SECRET", "refresh_token": "1//r-SECRET",
                                         "expiry_date": int((time.time() + 3600) * 1000)}))
        self.calls = 0
        self._orig = au._gemini_live_fetch

    def tearDown(self):
        au._gemini_live_fetch = self._orig
        self.cred.unlink(missing_ok=True)
        (au.CACHE_DIR / "gemini-live-usage.json").unlink(missing_ok=True)

    def test_live_buckets(self):
        reset = au.iso(time.time() + 7200)
        def fake(token, project):
            self.calls += 1
            self.assertEqual(token, "ya29-SECRET")
            return {"buckets": [
                {"modelId": "gemini-2.5-pro", "remainingFraction": 0.25, "resetTime": reset, "tokenType": "REQUESTS"},
                {"modelId": "gemini-2.5-flash", "remainingFraction": 0.9, "resetTime": reset, "tokenType": "REQUESTS"},
                {"modelId": "x"}]}
        au._gemini_live_fetch = fake
        p = au.collect_gemini({}, au._Index(), [])
        by = {w["id"]: w for w in p["windows"]}
        self.assertEqual(by["daily:gemini-2.5-pro"]["used_pct"], 75.0)
        self.assertEqual(by["daily:gemini-2.5-pro"]["scope"], "gemini-2.5-pro")
        self.assertAlmostEqual(p["remaining_pct"], 90.0)        # best model left
        self.assertTrue(p["exact"])
        self.assertNotIn("(est.)", json.dumps(p["windows"]))
        au._gemini_live_windows({})
        self.assertEqual(self.calls, 1)
        self.assertNotIn("SECRET", (au.CACHE_DIR / "gemini-live-usage.json").read_text())

    def test_signed_out_has_no_quota(self):
        self.cred.unlink(missing_ok=True)
        au._gemini_live_fetch = lambda *a: self.fail("must not call while signed out")
        orig_which = au.shutil.which
        au.shutil.which = lambda n: "/usr/bin/gemini" if n == "gemini" else orig_which(n)
        try:
            p = au.collect_gemini({}, au._Index(), [])
        finally:
            au.shutil.which = orig_which
        self.assertFalse(p["signed_in"])
        self.assertIsNone(p["remaining_pct"])
        self.assertEqual(p["level"], "none")
        self.assertEqual(p["windows"], [])
        self.assertTrue(p["notes"][0].startswith("signed out: sign in"))
        ok, why = au.can_run("gemini-sub", 0, {"providers": [p]})
        self.assertFalse(ok)

    def test_expired_falls_back_to_estimate(self):
        self.cred.write_text(json.dumps({"access_token": "ya29-SECRET", "expiry_date": 1000}))
        au._gemini_live_fetch = lambda *a: self.fail("must not call with an expired token")
        p = au.collect_gemini({}, au._Index(), [])
        self.assertEqual(p["windows"][0]["id"], "daily")
        self.assertIn("expired", " ".join(p["notes"]))

    def test_error_and_opt_out(self):
        def boom(*a):
            self.calls += 1
            raise OSError("network down")
        au._gemini_live_fetch = boom
        self.assertIn("couldn't reach Google", au._gemini_live_windows({})[1])
        au._gemini_live_windows({})
        self.assertEqual(self.calls, 1)
        self.assertEqual(au._gemini_live_windows({"gemini": {"live": False}}), ([], ""))



AGY_USAGE = {   # shape of `agy usage --json` (synthetic figures; descriptions trimmed)
    "conversation_id": "", "status": "SUCCESS", "response": "table text", "num_turns": 0,
    "usage": {"input_tokens": 0, "output_tokens": 0, "total_tokens": 0},
    "command": {"name": "usage", "data": {"description": "Within each group, models share limits.", "groups": [
        {"name": "Gemini Models", "description": "Models within this group: ...", "buckets": [
            {"id": "gemini-weekly", "name": "Weekly Limit Remaining", "window": "weekly",
             "remaining_fraction": 0.4, "reset_time": "2099-01-08T00:00:00Z", "description": "SECRET-ish text"},
            {"id": "gemini-5h", "name": "Five Hour Limit Remaining", "window": "5h",
             "remaining_fraction": 0.75, "reset_time": "2099-01-01T05:00:00Z"}]},
        {"name": "Claude and GPT models", "buckets": [
            {"id": "3p-weekly", "window": "weekly", "remaining_fraction": 0, "reset_time": "2099-01-02T00:00:00Z"},
            {"id": "3p-5h", "window": "5h", "disabled": True, "remaining_fraction": 1}]}]}}}


class _FakeBins:
    """Pretend only the given CLIs are installed (never runs a real one)."""
    def __init__(self, *names):
        self.names = set(names)

    def __enter__(self):
        self.orig = au._which
        au._which = lambda *ns: next((f"/usr/bin/{n}" for n in ns if n in self.names), "")
        return self

    def __exit__(self, *a):
        au._which = self.orig


def _clear_caches():
    for f in au.CACHE_DIR.glob("*live-usage.json"):
        f.unlink()
    for f in au.CACHE_DIR.glob(".*signin.json"):
        f.unlink()
    au.SIGNIN_STATE.unlink(missing_ok=True)


class AntigravityLive(unittest.TestCase):
    def setUp(self):
        _clear_caches()
        self.calls = 0
        self.signed = True
        self._orig = (au._antigravity_live_fetch, au._antigravity_signed_in)
        au._antigravity_signed_in = lambda agy: self.signed

        def fake(agy):
            self.calls += 1
            return json.loads(json.dumps(AGY_USAGE))
        au._antigravity_live_fetch = fake

    def tearDown(self):
        au._antigravity_live_fetch, au._antigravity_signed_in = self._orig
        _clear_caches()

    def test_parse_groups_and_best_group(self):
        with _FakeBins("agy"):
            p = au.collect_antigravity({}, au._Index(), [])
        by = {w["label"]: w for w in p["windows"]}
        self.assertEqual(by["Weekly (Gemini)"]["remaining_pct"], 40.0)
        self.assertEqual(by["5-hour (Gemini)"]["remaining_pct"], 75.0)
        self.assertNotIn("scope", by["Weekly (Gemini)"])            # best group: counts for the provider
        self.assertEqual(by["Weekly (Claude/GPT)"]["scope"], "Claude/GPT")
        self.assertNotIn("5-hour (Claude/GPT)", by)                  # disabled bucket is not a limit
        self.assertEqual(p["remaining_pct"], 40.0)
        self.assertEqual(p["level"], "ok")
        self.assertTrue(p["exact"])
        self.assertIsNone(p["rate_limited"])                         # one group used up is not the provider
        self.assertTrue(any("Claude/GPT models" in n for n in p["notes"]))
        cached = (au.CACHE_DIR / "antigravity-live-usage.json").read_text()
        self.assertNotIn("SECRET", cached)
        self.assertNotIn("description", cached)
        with _FakeBins("agy"):
            au.collect_antigravity({}, au._Index(), [])
        self.assertEqual(self.calls, 1)                              # cached, single fetch

    def test_opt_out_and_error_backoff(self):
        with _FakeBins("agy"):
            p = au.collect_antigravity({"antigravity": {"live": False}}, au._Index(), [])
        self.assertEqual(self.calls, 0)
        self.assertEqual(p["windows"], [])
        self.assertIn("live = false", " ".join(p["notes"]))

        def boom(agy):
            self.calls += 1
            raise RuntimeError("agy usage exited 1")
        au._antigravity_live_fetch = boom
        with _FakeBins("agy"):
            p = au.collect_antigravity({}, au._Index(), [])
            au.collect_antigravity({}, au._Index(), [])
        self.assertEqual(self.calls, 1)
        self.assertIsNone(p["remaining_pct"])
        self.assertIn("no live quota from Antigravity", " ".join(p["notes"]))

    def test_signed_out_to_signed_in_clears_backoff(self):
        self.signed = False
        with _FakeBins("agy"):
            p = au.collect_antigravity({}, au._Index(), [])
        self.assertFalse(p["signed_in"])
        self.assertEqual(p["signin_tool"], "antigravity")
        self.assertIsNone(p["remaining_pct"])
        self.assertEqual(self.calls, 0)
        # an old error back-off from before the sign-in must not hide the new account
        au._write_json_atomic(au.CACHE_DIR / "antigravity-live-usage.json",
                              {"error_at": time.time(), "error": "old", "backoff": 3600})
        self.signed = True
        with _FakeBins("agy"):
            p = au.collect_antigravity({}, au._Index(), [])
        self.assertTrue(p["signed_in"])
        self.assertEqual(self.calls, 1)
        self.assertEqual(p["remaining_pct"], 40.0)


class SignInRefresh(unittest.TestCase):
    def setUp(self):
        _clear_caches()
        self.cred = pathlib.Path(_TMP) / ".gemini/oauth_creds.json"
        self.cred.parent.mkdir(parents=True, exist_ok=True)
        self.cred.unlink(missing_ok=True)
        self._orig = (au._gemini_live_fetch, au._api_keys_present)
        au._api_keys_present = lambda catalog: set()
        self.calls = 0

        def fake(token, project):
            self.calls += 1
            return {"buckets": [{"modelId": "gemini-2.5-pro", "remainingFraction": 0.5,
                                 "resetTime": au.iso(time.time() + 3600)}]}
        au._gemini_live_fetch = fake

    def tearDown(self):
        au._gemini_live_fetch, au._api_keys_present = self._orig
        self.cred.unlink(missing_ok=True)
        _clear_caches()

    def test_gemini_sign_in_shows_up_without_waiting(self):
        with _FakeBins("gemini"):
            s1 = au.snapshot(fresh=True)
            g = next(p for p in s1["providers"] if p["id"] == "gemini-sub")
            self.assertFalse(g["signed_in"])
            self.assertTrue(g["paid"])
            au._write_json_atomic(au.CACHE_DIR / "gemini-live-usage.json",
                                  {"error_at": time.time(), "error": "old", "backoff": 3600})
            self.cred.write_text(json.dumps({"access_token": "ya29-SECRET",
                                             "expiry_date": int((time.time() + 3600) * 1000)}))
            s2 = au.snapshot()          # not --fresh: the sign-in file changed, so no stale cache
        g = next(p for p in s2["providers"] if p["id"] == "gemini-sub")
        self.assertTrue(g["signed_in"])
        self.assertEqual(self.calls, 1)
        self.assertEqual(g["remaining_pct"], 50.0)
        self.assertNotIn("SECRET", json.dumps(s2))


class UnknownQuota(unittest.TestCase):
    def setUp(self):
        _clear_caches()

    def test_signed_in_without_quota_api(self):
        auth = pathlib.Path(_TMP) / ".config/cursor/auth.json"
        auth.parent.mkdir(parents=True, exist_ok=True)
        auth.write_text('{"accessToken": "SECRET"}')
        try:
            with _FakeBins("cursor-agent"):
                p = au.collect_other_cli("cursor-sub", {}, au._Index(), [])
        finally:
            auth.unlink()
        self.assertTrue(p["installed"] and p["signed_in"] and p["available"])
        self.assertIsNone(p["remaining_pct"])
        self.assertEqual(p["windows"], [])
        self.assertEqual(p["level"], "none")
        self.assertTrue(p["notes"][0].startswith("no live quota from Cursor"))
        self.assertEqual(p["signin_tool"], "cursor")
        self.assertTrue(au.can_run("cursor-sub", 0, {"providers": [p]})[0])

    def test_signed_out_and_not_installed(self):
        orig = au._cmd_signed_in
        au._cmd_signed_in = lambda *a, **k: False
        try:
            with _FakeBins("kiro-cli"):
                p = au.collect_other_cli("kiro-sub", {}, au._Index(), [])
                q = au.collect_other_cli("opencode-sub", {}, au._Index(), [])
        finally:
            au._cmd_signed_in = orig
        self.assertTrue(p["installed"])
        self.assertFalse(p["signed_in"])
        self.assertTrue(p["notes"][0].startswith("signed out"))
        self.assertFalse(q["installed"])

    def test_opencode_local_tokens(self):
        d = pathlib.Path(_TMP) / ".local/share/opencode/storage/message/ses_1"
        d.mkdir(parents=True, exist_ok=True)
        (d / "msg_1.json").write_text(json.dumps({
            "role": "assistant", "modelID": "m1", "providerID": "zen", "time": {"created": int(time.time() * 1000)},
            "tokens": {"input": 100, "output": 20, "reasoning": 5, "cache": {"read": 50, "write": 0}}}))
        (pathlib.Path(_TMP) / ".local/share/opencode/auth.json").write_text('{"zen": {"type": "api"}}')
        with _FakeBins("opencode"):
            p = au.collect_other_cli("opencode-sub", {}, au._Index(), [])
        self.assertEqual(p["tokens"]["today"]["total"], 125)
        self.assertIn("zen/m1", p["models"])
        self.assertIn("OpenCode's own logs", p["notes"][0])

    def test_copilot_parse(self):
        r = {"copilot_plan": "individual", "quota_reset_date": "2099-02-01",
             "quota_snapshots": {"premium_interactions": {"percent_remaining": 30.0, "entitlement": 300},
                                 "chat": {"unlimited": True, "percent_remaining": 100}}}
        d = au._copilot_live_parse(r)
        self.assertEqual(d["plan"], "individual")
        self.assertEqual(d["quotas"], [{"id": "premium_interactions", "remaining_pct": 30.0}])

    def test_local_engines_not_paid(self):
        orig = au._api_keys_present
        au._api_keys_present = lambda catalog: set()
        try:
            with _FakeBins():
                s = au.snapshot(fresh=True)
        finally:
            au._api_keys_present = orig
        for p in s["providers"]:
            self.assertEqual(p["paid"], p.get("kind") != "local" and not p.get("unlimited"))
        b = au.bar_summary(s)
        self.assertFalse(any(i["id"] in au.LOCAL_PROVIDERS for i in b["items"]))


class CursorAndGrokUsage(unittest.TestCase):
    def setUp(self):
        _clear_caches()
        self.home = pathlib.Path(_TMP)
        self._orig = (au._grok_live_fetch, au._cmd_signed_in, au._api_keys_present)
        au._api_keys_present = lambda catalog: set()
        self._clean_paths()

    def tearDown(self):
        au._grok_live_fetch, au._cmd_signed_in, au._api_keys_present = self._orig
        au.clear_limited("cursor-sub")
        au.clear_limited("grok-sub")
        self._clean_paths()
        _clear_caches()

    def _clean_paths(self):
        import shutil as _sh
        for rel in (".cursor", ".config/cursor", "config/cursor", ".local/share/cursor-agent",
                    "state/obuntu", ".grok", ".t3/caches"):
            p = self.home / rel
            if p.is_dir():
                _sh.rmtree(p, ignore_errors=True)
            elif p.exists():
                p.unlink(missing_ok=True)

    def _make_cursor_db(self, db_path: pathlib.Path, runs: list[tuple]):
        import sqlite3
        db_path.parent.mkdir(parents=True, exist_ok=True)
        con = sqlite3.connect(str(db_path))
        try:
            con.execute(
                "CREATE TABLE runs (run_id TEXT, model TEXT, status TEXT, error_code TEXT, "
                "usage_json TEXT, result TEXT, created_at TEXT, finished_at TEXT)"
            )
            con.executemany(
                "INSERT INTO runs (run_id, model, status, error_code, usage_json, result, created_at, finished_at) "
                "VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                runs,
            )
            con.commit()
        finally:
            con.close()

    def test_cursor_local_sqlite_tokens_privacy_and_fallback(self):
        auth = self.home / ".cursor/auth.json"
        auth.parent.mkdir(parents=True, exist_ok=True)
        auth.write_text(json.dumps({
            "accessToken": "cur-tok-SECRET",
            "email": "person@example.com",
            "accountId": "acct-999-SECRET",
            "membershipType": "pro",
        }))
        db = self.home / ".cursor/projects/proj1/sdk-agent-store/a1/store.db"
        ts = au.iso(recent(60))
        self._make_cursor_db(db, [
            ("r1", "claude-4.5-sonnet", "FINISHED", None, json.dumps({
                "inputTokens": 1500, "outputTokens": 300, "cacheReadTokens": 1000,
                "cacheWriteTokens": 0, "totalTokens": 1800, "reasoningTokens": 80,
            }), "PRIVATE_CURSOR_REPLY", ts, ts),
        ])
        with _FakeBins("cursor-agent"):
            p = au.collect_cursor({}, au._Index(), [])
        self.assertTrue(p["installed"] and p["signed_in"] and p["available"])
        self.assertEqual(p["plan"], "pro")
        self.assertEqual(p["tokens"]["today"]["in"], 500)
        self.assertEqual(p["tokens"]["today"]["cache_read"], 1000)
        self.assertEqual(p["tokens"]["today"]["out"], 300)
        self.assertEqual(p["tokens"]["today"]["total"], 800)
        self.assertEqual(p["tokens"]["today"]["requests"], 1)
        self.assertEqual(p["models"], {"claude-4.5-sonnet": 800})
        self.assertIsNone(p["remaining_pct"])
        self.assertEqual(p["windows"], [])
        self.assertIn("no live quota from Cursor: signed in; token counts from Cursor's own logs", p["notes"])
        dumped = json.dumps(p) + (au.INDEX_FILE.read_text() if au.INDEX_FILE.exists() else "")
        for secret in ("cur-tok-SECRET", "person@example.com", "acct-999-SECRET", "PRIVATE_CURSOR_REPLY"):
            self.assertNotIn(secret, dumped)

    def test_cursor_t3_cache_windows_and_db_rate_limit(self):
        auth = self.home / ".config/cursor/auth.json"
        auth.parent.mkdir(parents=True, exist_ok=True)
        auth.write_text(json.dumps({"accessToken": "tok-SECRET", "plan": "person@example.com"}))
        t3 = self.home / ".t3/caches/cursor.json"
        t3.parent.mkdir(parents=True, exist_ok=True)
        reset = au.iso(time.time() + 86400)
        t3.write_text(json.dumps({
            "auth": {"status": "authenticated", "email": "person@example.com", "label": "Person Name"},
            "usageLimits": {
                "checkedAt": au.iso(time.time() - 30),
                "windows": [
                    {"id": "autoPercentUsed", "label": "Cursor Models", "usedPercent": 95,
                     "resetsAt": reset, "windowDurationMins": 10080},
                    {"id": "totalPercentUsed", "label": "Overall", "usedPercent": 40,
                     "resetsAt": reset, "windowDurationMins": 10080},
                ],
            },
        }))
        with _FakeBins("cursor-agent"):
            p = au.collect_cursor({}, au._Index(), [])
        self.assertIsNone(p["plan"])                  # email in plan field is rejected
        self.assertTrue(p["exact"])
        self.assertAlmostEqual(p["remaining_pct"], 60.0)
        by = {w["id"]: w for w in p["windows"]}
        self.assertNotIn("scope", by["totalPercentUsed"])
        self.assertEqual(by["autoPercentUsed"]["scope"], "Cursor Models")
        self.assertNotIn("person@example.com", json.dumps(p))
        self.assertNotIn("Person Name", json.dumps(p))

        # Local DB usage-limit error marks Cursor rate-limited until a newer run succeeds
        t3.unlink()
        db = self.home / ".cursor/projects/proj1/sdk-agent-store/a2/store.db"
        err_ts = au.iso(time.time() - 30)
        self._make_cursor_db(db, [
            ("r-lim", "gpt-5", "ERROR",
             "Weekly usage limit reached. It resets in 7 days. Buy credits to keep going now.",
             None, None, err_ts, err_ts),
        ])
        with _FakeBins("cursor-agent"):
            p_lim = au.collect_cursor({}, au._Index(), [])
        self.assertIsNotNone(p_lim["rate_limited"])
        self.assertEqual(p_lim["remaining_pct"], 0.0)
        self.assertEqual(p_lim["level"], "crit")
        self.assertFalse(au.can_run("cursor-sub", 0, {"providers": [p_lim]})[0])

    def test_cursor_obuntu_log_and_mark_limited_fallback(self):
        auth = self.home / ".cursor/auth.json"
        auth.parent.mkdir(parents=True, exist_ok=True)
        auth.write_text(json.dumps({"apiKey": "cur-key-SECRET"}))
        au.record("cursor-sub", "sonnet-4.5", 400, 120, 900, True, "coding")
        rows = au.read_log()
        with _FakeBins("cursor-agent"):
            p = au.collect_cursor({}, au._Index(), rows)
        self.assertEqual(p["tokens"]["today"]["total"], 520)
        self.assertEqual(p["tokens"]["today"]["requests"], 1)
        self.assertEqual(p["obuntu"]["calls_today"], 1)
        self.assertTrue(p["notes"][0].startswith("no live quota from Cursor"))

        au.mark_limited("cursor-sub", until=time.time() + 600, reason="rate_limit")
        with _FakeBins("cursor-agent"):
            p2 = au.collect_cursor({}, au._Index(), rows)
        self.assertIsNotNone(p2["rate_limited"])
        self.assertEqual(p2["remaining_pct"], 0.0)
        self.assertEqual(p2["level"], "crit")
        ok, why = au.can_run("cursor-sub", 0, {"providers": [p2]})
        self.assertFalse(ok)
        self.assertIn("rate_limit", why)

    def test_cursor_signed_out_and_grok_agent_symlink_ignored(self):
        # Empty auth.json + cli-config without tokens + unauthenticated JSON status => signed out
        cfg_dir = self.home / ".config/cursor"
        cfg_dir.mkdir(parents=True, exist_ok=True)
        (cfg_dir / "auth.json").write_text("{}")
        (cfg_dir / "cli-config.json").write_text('{"editor": "nvim"}')
        self.assertFalse(au._status_signed_in(
            0, '{"status":"unauthenticated","isAuthenticated":false,"message":"Not logged in"}'))
        self.assertTrue(au._status_signed_in(
            0, '{"status":"authenticated","isAuthenticated":true,"email":"secret@example.com"}'))
        au._cmd_signed_in = lambda *a, **k: False
        with _FakeBins("cursor-agent"):
            p = au.collect_cursor({}, au._Index(), [])
        self.assertTrue(p["installed"])
        self.assertFalse(p["signed_in"])
        self.assertFalse(p["available"])
        self.assertTrue(p["notes"][0].startswith("signed out"))

        # Grok's ~/.grok/bin/agent symlink must not pretend Cursor CLI is installed
        grok_agent = self.home / ".grok/bin/agent"
        grok_agent.parent.mkdir(parents=True, exist_ok=True)
        grok_agent.write_text("#!/bin/sh\n")
        grok_agent.chmod(0o755)
        orig_which = au._which
        au._which = lambda *ns: str(grok_agent) if "agent" in ns and "cursor-agent" not in ns else (
            str(grok_agent) if ns == ("agent",) else "")
        try:
            self.assertEqual(au._cursor_exe(), "")
        finally:
            au._which = orig_which

    def test_grok_local_sessions_live_quota_and_fallback(self):
        auth = self.home / ".grok/auth-xai-subscription-token.json"
        auth.parent.mkdir(parents=True, exist_ok=True)
        auth.write_text(json.dumps({
            "access_token": "xai-sub-SECRET",
            "email": "grokuser@example.com",
            "subscription_tier": "supergrok",
        }))
        sdir = self.home / ".grok/sessions/%2Fwork%2Fsecret-proj/sess-1"
        sdir.mkdir(parents=True, exist_ok=True)
        ts = au.iso(recent(45))
        (sdir / "summary.json").write_text(json.dumps({
            "generated_title": "PRIVATE GROK TITLE",
            "current_model_id": "grok-4.7",
            "created_at": ts,
            "last_active_at": ts,
            "info": {"id": "sess-1", "cwd": "/work/secret-proj"},
        }))
        (sdir / "signals.json").write_text(json.dumps({
            "tokens": {
                "input_tokens": 2400,
                "output_tokens": 600,
                "cached_input_tokens": 1400,
                "total_tokens": 3000,
            },
        }))

        # 1) When `grok usage --json` has no live quota (e.g. shell route exits 1): clean fallback
        au._grok_live_fetch = lambda exe: ""
        with _FakeBins("grok"):
            p = au.collect_grok({}, au._Index(), [])
        self.assertTrue(p["installed"] and p["signed_in"] and p["available"])
        self.assertEqual(p["plan"], "supergrok")
        self.assertEqual(p["signin_tool"], "grok")
        self.assertEqual(p["tokens"]["today"]["in"], 1000)
        self.assertEqual(p["tokens"]["today"]["cache_read"], 1400)
        self.assertEqual(p["tokens"]["today"]["out"], 600)
        self.assertEqual(p["tokens"]["today"]["total"], 1600)
        self.assertEqual(p["models"], {"grok-4.7": 1600})
        self.assertEqual(p["windows"], [])
        self.assertIsNone(p["remaining_pct"])
        self.assertIn("no live quota from Grok: signed in; token counts from Grok's own logs", p["notes"])
        dumped = json.dumps(p) + (au.INDEX_FILE.read_text() if au.INDEX_FILE.exists() else "")
        for secret in ("xai-sub-SECRET", "grokuser@example.com", "PRIVATE GROK TITLE", "secret-proj"):
            self.assertNotIn(secret, dumped)

        # 2) Active rate-limit via record() / mark_limited() works with no live quota endpoint
        _clear_caches()
        au.record("grok-sub", "grok-4.7", 200, 50, 800, False, "coding",
                  error="HTTP 429 Too Many Requests, retry-after: 300")
        with _FakeBins("grok"):
            p_lim = au.collect_grok({}, au._Index(), au.read_log())
        self.assertIsNotNone(p_lim["rate_limited"])
        self.assertEqual(p_lim["remaining_pct"], 0.0)
        self.assertEqual(p_lim["level"], "crit")
        self.assertFalse(au.can_run("grok-sub", 0, {"providers": [p_lim]})[0])
        au.clear_limited("grok-sub")

        # 3) When `grok usage --json` returns plan usage windows: cached and exact
        _clear_caches()
        calls = []
        reset = au.iso(time.time() + 7200)

        def fake_grok_usage(exe):
            calls.append(exe)
            return json.dumps({
                "email": "grokuser@example.com",
                "accountId": "grok-acct-SECRET",
                "plan": "supergrok",
                "windows": [{"id": "weekly", "label": "Weekly", "usedPercent": 35.0,
                             "resetsAt": reset, "windowDurationMins": 10080}],
            })

        au._grok_live_fetch = fake_grok_usage
        with _FakeBins("grok"):
            p_live = au.collect_grok({}, au._Index(), [])
            au.collect_grok({}, au._Index(), [])
        self.assertEqual(len(calls), 1)
        self.assertTrue(p_live["exact"])
        self.assertAlmostEqual(p_live["remaining_pct"], 65.0)
        self.assertEqual(p_live["windows"][0]["label"], "Weekly")
        cache_txt = (au.CACHE_DIR / "grok-live-usage.json").read_text()
        for secret in ("grokuser@example.com", "grok-acct-SECRET"):
            self.assertNotIn(secret, cache_txt)
            self.assertNotIn(secret, json.dumps(p_live))

        # 4) Opt-out via [grok] live = false
        with _FakeBins("grok"):
            p_off = au.collect_grok({"grok": {"live": False}}, au._Index(), [])
        self.assertEqual(p_off["windows"], [])
        self.assertTrue(p_off["notes"][0].startswith("no live quota from Grok"))
        self.assertTrue(any("live = false" in n for n in p_off["notes"]))

    def test_uninstalled_hidden_and_signin_refreshes_snapshot(self):
        au._cmd_signed_in = lambda *a, **k: False
        au._grok_live_fetch = lambda exe: "Plan usage: 25% used, resets in 2h"
        # Uninstalled Cursor & Grok do not clutter the AI Hub usage list
        with _FakeBins():
            s0 = au.snapshot(fresh=True)
        shown_ids = {p["id"] for p in s0["providers"]}
        self.assertNotIn("cursor-sub", shown_ids)
        self.assertNotIn("grok-sub", shown_ids)

        # Installed + signed-out Grok appears as signed out; signing in refreshes snapshot immediately
        with _FakeBins("grok"):
            s1 = au.snapshot(fresh=True)
            g1 = next(p for p in s1["providers"] if p["id"] == "grok-sub")
            self.assertFalse(g1["signed_in"])
            self.assertEqual(g1["windows"], [])
            auth = self.home / ".grok/auth.json"
            auth.parent.mkdir(parents=True, exist_ok=True)
            auth.write_text(json.dumps({"access_token": "xai-tok-SECRET"}))
            s2 = au.snapshot()          # no fresh=True: sign-in fingerprint invalidates cache
        g2 = next(p for p in s2["providers"] if p["id"] == "grok-sub")
        self.assertTrue(g2["signed_in"])
        self.assertAlmostEqual(g2["remaining_pct"], 75.0)
        self.assertIsNotNone(g2["resets_in"])
        self.assertNotIn("xai-tok-SECRET", json.dumps(s2))


class Accounts(unittest.TestCase):
    def setUp(self):
        from ai import accounts as ai_accounts
        self.aa = ai_accounts
        _clear_caches()
        self.aa.ACCOUNTS_FILE.unlink(missing_ok=True)
        (pathlib.Path(_TMP) / ".claude").mkdir(exist_ok=True)
        (pathlib.Path(_TMP) / ".claude/settings.json").write_text("{}")
        self._orig = (au._claude_live_fetch, au._api_keys_present)
        au._api_keys_present = lambda catalog: set()

    def tearDown(self):
        au._claude_live_fetch, au._api_keys_present = self._orig
        for a in self.aa.extra_accounts():
            self.aa.remove_account(a["id"])
        (pathlib.Path(_TMP) / ".claude/.credentials.json").unlink(missing_ok=True)
        _clear_caches()

    def _creds(self, d, tok):
        pathlib.Path(d).mkdir(parents=True, exist_ok=True)
        (pathlib.Path(d) / ".credentials.json").write_text(json.dumps(
            {"claudeAiOauth": {"accessToken": tok, "expiresAt": int((time.time() + 3600) * 1000)}}))

    def test_env_for_isolation(self):
        a = self.aa.add_account("claude", "Work")
        b = self.aa.add_account("codex", "")
        self.assertEqual(a["id"], "claude@work")
        self.assertEqual(a["usage_id"], "claude-sub@work")
        self.assertEqual(a["short"], "Claude · Work")
        self.assertEqual(self.aa.env_for("claude"), {"CLAUDE_CONFIG_DIR": None})   # default: unset
        self.assertEqual(self.aa.env_for("claude-sub@work"), {"CLAUDE_CONFIG_DIR": a["dir"]})
        self.assertEqual(self.aa.env_for(b["id"]), {"CODEX_HOME": b["dir"]})
        env = self.aa.apply_env("claude", {"CLAUDE_CONFIG_DIR": "/x", "PATH": "/usr/bin"})
        self.assertNotIn("CLAUDE_CONFIG_DIR", env)
        g = self.aa.add_account("gemini", "Personal")
        self.assertEqual(self.aa.env_for(g["id"]), {"GEMINI_CLI_HOME": g["dir"]})
        ag = self.aa.add_account("antigravity", "Two")
        e = self.aa.env_for(ag["id"])
        self.assertEqual(e["HOME"], ag["dir"])
        self.assertEqual(e["DBUS_SESSION_BUS_ADDRESS"], "disabled:")
        # shared settings are linked, credentials never are
        self.assertTrue((pathlib.Path(a["dir"]) / "settings.json").is_symlink())
        self.assertFalse((pathlib.Path(a["dir"]) / ".credentials.json").exists())
        self.assertTrue(str(pathlib.Path(a["dir"])).startswith(str(self.aa.PROFILES_DIR)))
        self.aa.rename_account("claude@work", "Job")
        self.assertEqual(self.aa.get_account("claude@work")["short"], "Claude · Job")
        self.aa.remove_account("claude@work")
        self.assertFalse(pathlib.Path(a["dir"]).exists())
        self.assertTrue((pathlib.Path(_TMP) / ".claude/settings.json").exists())   # shared file untouched
        with self.assertRaises(ValueError):
            self.aa.remove_account("claude")

    def test_two_claude_accounts_separate_windows(self):
        a = self.aa.add_account("claude", "Work")
        self._creds(pathlib.Path(_TMP) / ".claude", "tok-DEFAULT")
        self._creds(a["dir"], "tok-WORK")
        seen = []

        def fake(tok):
            seen.append(tok)
            used = 10 if tok == "tok-DEFAULT" else 80
            return {"five_hour": {"utilization": used, "resets_at": au.iso(time.time() + 3600)}}
        au._claude_live_fetch = fake
        with _FakeBins("claude"):
            s = au.snapshot(fresh=True)
            au.snapshot(fresh=True)
        by = {p["id"]: p for p in s["providers"]}
        self.assertEqual(by["claude-sub"]["remaining_pct"], 90.0)
        self.assertEqual(by["claude-sub@work"]["remaining_pct"], 20.0)
        self.assertEqual(by["claude-sub@work"]["short"], "Claude · Work")
        self.assertEqual(by["claude-sub@work"]["account"]["id"], "claude@work")
        self.assertTrue(by["claude-sub"]["account"]["default"])
        self.assertEqual(sorted(seen), ["tok-DEFAULT", "tok-WORK"])          # one fetch each, then cached
        self.assertTrue((au.CACHE_DIR / "claude@work-live-usage.json").exists())
        self.assertNotIn("tok-", json.dumps(s))

    def test_plan_named_accounts_and_capacity(self):
        import base64
        pro = self.aa.add_account("claude")                     # no label: named by its plan
        self.assertEqual(pro["id"], "claude@account-2")
        self._creds(pathlib.Path(_TMP) / ".claude", "tok-A")
        self._creds(pro["dir"], "tok-B")
        for d, sub, tier in ((pathlib.Path(_TMP) / ".claude", "max", "default_claude_max_5x"),
                             (pathlib.Path(pro["dir"]), "pro", "")):
            c = json.loads((d / ".credentials.json").read_text())
            c["claudeAiOauth"].update(subscriptionType=sub, rateLimitTier=tier)
            (d / ".credentials.json").write_text(json.dumps(c))
        self.assertEqual(self.aa.get_account("claude@account-2")["short"], "Claude · Pro")
        self.assertEqual(self.aa.detect_plan("claude")["plan_label"], "Max 5x")
        au._claude_live_fetch = lambda tok: {"five_hour": {"utilization": 50, "resets_at": au.iso(time.time() + 3600)}}
        with _FakeBins("claude"):
            snap = au.snapshot(fresh=True)
        by = {p["id"]: p for p in snap["providers"]}
        self.assertEqual(by["claude-sub"]["short"], "Claude · Max 5x")
        self.assertEqual(by["claude-sub"]["capacity"], 5.0)
        self.assertEqual(by["claude-sub@account-2"]["short"], "Claude · Pro")
        self.assertEqual(by["claude-sub@account-2"]["account"]["capacity"], 1.0)
        self.aa.rename_account("claude@account-2", "Side")
        self.assertEqual(self.aa.get_account("claude@account-2")["short"], "Claude · Side")
        self.aa.rename_account("claude@account-2", "")
        self.assertEqual(self.aa.get_account("claude@account-2")["short"], "Claude · Pro")
        # Codex: plan from the ChatGPT sign-in's own token claims (never sent anywhere)
        cx = self.aa.add_account("codex")
        claims = base64.urlsafe_b64encode(json.dumps(
            {"https://api.openai.com/auth": {"chatgpt_plan_type": "pro"}}).encode()).decode().rstrip("=")
        (pathlib.Path(cx["dir"]) / "auth.json").write_text(json.dumps({"tokens": {"id_token": f"h.{claims}.s"}}))
        cx = self.aa.get_account(cx["id"])
        self.assertEqual((cx["plan_label"], cx["capacity"], cx["short"]), ("Pro", 6.0, "Codex · Pro"))


if __name__ == "__main__":
    unittest.main(verbosity=2)
