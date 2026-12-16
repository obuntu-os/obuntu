#!/usr/bin/env python3
"""Calibrate and measure the decision-model + LLM cascade (ai/cascade.py) on HELD-OUT data.

Thresholds are chosen on DEV data only (Obuntu s1_dev + the real-request dev split); the TEST sets are only
reported, never used to choose anything. No benchmark data, no training data (exact-text overlaps with the
S1 training split are dropped). Needs onnxruntime + tokenizers (models venv).

  python3 tools/bench/cascade_calibrate.py --model /path/to/s1/onnx --write overlay/usr/share/obuntu/ai/cascade.json

For every threshold on a grid: coverage (share of one-step requests answered with no LLM), act precision
(of those, how many ran the right action) and false-act rate (requests that are NOT one-step commands but
would still have been run as one). The chosen act_min_p is the smallest threshold meeting both targets.
"""
from __future__ import annotations

import argparse
import json
import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import s1_compare as C  # noqa: E402

REPO = pathlib.Path(__file__).resolve().parents[2]
HELD = pathlib.Path("/root/obuntu-models/s1-heldout")
REAL = pathlib.Path("/root/obuntu-models/s1v3-data/real")


def gold_intents(r: dict) -> list[str]:
    return r.get("intents") or ([r["intent"]] if r.get("intent") not in (None, "none") else [])


def predictions(m: C.Model, rows: list[dict], safe: set[str]) -> list[dict]:
    out = []
    for r in rows:
        p = m.predict(r["text"])
        top = m.s.run(None, {"input_ids": __import__("numpy").array([m.tok.encode(r["text"]).ids], dtype="int64"),
                             "attention_mask": __import__("numpy").array([m.tok.encode(r["text"]).attention_mask], dtype="int64")})[3][0]
        idx = top.argsort()[::-1][:3]
        p["top3"] = [(m.labels["intent"][int(i)], float(top[i])) for i in idx]
        out.append({"row": r, "p": p, "safe": p["intent"] in safe})
    return out


def at(preds: list[dict], min_p: float, route_min: float) -> dict:
    gold_act = answered = ok = false_act = non_act = 0
    for x in preds:
        r, p = x["row"], x["p"]
        alone = (p["route"] == "act" and p["route_p"] >= route_min and p["intent_p"] >= min_p
                 and p["intent"] != "none" and x["safe"])
        if r["route"] == "act":
            gold_act += 1
            if alone:
                answered += 1
                ok += p["intent"] in gold_intents(r)
        else:
            non_act += 1
            false_act += alone
    return {"coverage": ok / max(1, gold_act), "answered": answered, "precision": ok / max(1, answered),
            "false_act_rate": false_act / max(1, non_act), "false_act": false_act, "gold_act": gold_act, "non_act": non_act}


def hint_recall(preds: list[dict], min_p: float, route_min: float, hint_min: float) -> dict:
    """Among one-step requests NOT answered alone, how often the LLM's hint contains the right action."""
    n = hit = 0
    for x in preds:
        r, p = x["row"], x["p"]
        if r["route"] != "act":
            continue
        alone = p["route"] == "act" and p["route_p"] >= route_min and p["intent_p"] >= min_p and p["intent"] != "none" and x["safe"]
        if alone:
            continue
        n += 1
        hit += any(a in gold_intents(r) and q >= hint_min for a, q in p["top3"])
    return {"handed_off_one_step": n, "right_action_in_hint": hit, "recall": hit / max(1, n)}


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--model", required=True)
    ap.add_argument("--train-data", default="/root/obuntu-models/s1v3-data")
    ap.add_argument("--target-precision", type=float, default=0.97)
    ap.add_argument("--target-false-act", type=float, default=0.01)
    ap.add_argument("--route-min", type=float, default=0.5)
    ap.add_argument("--hint-min", type=float, default=0.15)
    ap.add_argument("--write", default="")
    a = ap.parse_args()
    td = pathlib.Path(a.train_data)
    train = {r["text"] for r in C.rows_of(td / "actions/utterances.jsonl") if r["split"] == "train"}
    train |= {r["text"] for r in C.rows_of(td / "router/router.jsonl") if r["split"] == "train"}
    acts = {r["id"]: r for r in C.rows_of(td / "actions/actions.jsonl")}
    safe = {k for k, v in acts.items() if v.get("safety") == "safe" and v.get("source") != "bind"}
    m = C.Model(pathlib.Path(a.model))

    def load(*paths: pathlib.Path) -> list[dict]:
        rows = []
        for p in paths:
            rows += [r for r in C.rows_of(p) if r["text"] not in train]
        return predictions(m, rows, safe)
    dev_obuntu = load(HELD / "s1_dev.jsonl")
    dev_real = load(REAL / "dev.jsonl")
    grid = [round(0.30 + 0.05 * i, 2) for i in range(14)]          # 0.30 .. 0.95
    table = []
    for g in grid:
        o, r = at(dev_obuntu, g, a.route_min), at(dev_real, g, a.route_min)
        table.append({"p": g, "obuntu_cov": o["coverage"], "obuntu_prec": o["precision"],
                      "real_false_act": r["false_act_rate"], "real_cov": r["coverage"]})
    ok = [t for t in table if t["obuntu_prec"] >= a.target_precision and t["real_false_act"] <= a.target_false_act]
    chosen = (ok[0] if ok else table[-1])["p"]
    print("DEV (threshold chosen here)\n p     obuntu cov  obuntu prec  real false-act  real cov")
    for t in table:
        print(f" {t['p']:.2f}  {t['obuntu_cov']:.3f}       {t['obuntu_prec']:.3f}        {t['real_false_act']:.4f}          {t['real_cov']:.3f}"
              + ("   <-- chosen" if t["p"] == chosen else ""))
    cfg = {"act_min_p": chosen, "act_min_route_p": a.route_min, "hint_min_p": a.hint_min,
           "_calibrated_on": "s1_dev + real request dev split (no test, no benchmark, training texts removed)",
           "_targets": {"act_precision_obuntu_dev": a.target_precision, "false_act_rate_real_dev": a.target_false_act},
           "_dev_rows": {"obuntu": len(dev_obuntu), "real": len(dev_real)}}
    report = {"chosen": cfg, "test": {}}
    print("\nTEST (reported only)           n   alone/one-step  coverage precision false-act   hint has right action")
    for name, f in [("obuntu_s1_test", HELD / "s1_test.jsonl"), ("everyday", HELD / "everyday.jsonl"),
                    ("slurp_test", REAL / "eval/slurp_test.jsonl"), ("massive_test", REAL / "eval/massive_test_rest.jsonl"),
                    ("hwu64_test", REAL / "eval/hwu64_test.jsonl"), ("clinc_test", REAL / "eval/clinc_test.jsonl")]:
        preds = load(f)
        for label, p in (("old 0.50", 0.5), ("chosen", chosen)):
            x = at(preds, p, a.route_min)
            h = hint_recall(preds, p, a.route_min, a.hint_min)
            alone_all = sum(1 for y in preds if y["p"]["route"] == "act" and y["p"]["route_p"] >= a.route_min and y["p"]["intent_p"] >= p
                            and y["p"]["intent"] != "none" and y["safe"])
            print(f" {name:16s} {label:8s} {len(preds):5d}   {x['answered']:4d}/{x['gold_act']:<5d}     {x['coverage']:.3f}    {x['precision']:.3f}   {x['false_act']:3d}/{x['non_act']:<5d} {h['recall']:.2f} ({h['right_action_in_hint']}/{h['handed_off_one_step']})")
            report["test"].setdefault(name, {})[label] = {**x, "all_answered_alone": alone_all, "n": len(preds), "hint": h}
    if a.write:
        pathlib.Path(a.write).write_text(json.dumps(cfg, indent=1) + "\n")
        print("wrote", a.write)
    pathlib.Path(a.write or "/dev/null").exists()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
