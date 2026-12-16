# Decision model first, LLM second (the cascade) and the step verifier

Status: **Experimental** (feature `ai-cascade`). Code: `overlay/usr/local/lib/obuntu/ai/cascade.py`, `computer/verifier.py`, wiring in `computer/agent.py` and `computer/pilot_loop.py`. Calibration: `tools/bench/cascade_calibrate.py`.

## What happens to a request

1. **S1 reads it first** (~5 ms from the resident `obuntu-s1 daemon`): `route`, `perception` (none / accessibility tree / screenshot), `job`, and the top action guesses with probabilities.
2. **act**: route says act with p >= `act_min_route_p`, the intent has p >= `act_min_p`, the action is marked safe, every slot was understood, and the request does not sound multi-step -> run it. No LLM, no prompt tokens.
3. **hand_off**: anything else goes to the LLM planner/actor *with S1's reading* as one short line (about 40 tokens), e.g. `On-device pre-read (a small model, may be wrong; check the screen): looks like: needs several steps on the screen (97%); needs: the accessibility tree; closest Obuntu actions: Volume up or down (62%).` When S1 is at least `skip_image_min_p` sure the accessibility tree is enough, the first screenshot is skipped (a failed step still brings the picture).
4. **none**: S1 not installed or failing -> exactly the old behaviour.

Thresholds live in one place: `/usr/share/obuntu/ai/cascade.json` (calibrated, packaged), overridden by `~/.config/obuntu/cascade.json`; keys: `act_min_p`, `act_min_route_p`, `hint_min_p`, `hint_max`, `route_hint_min_p`, `skip_image_min_p`, `enabled`, `verify`, `verify_finish`. `ai.cascade.stats()` (file `~/.local/state/obuntu/cascade-stats.json`) counts how often each branch ran and the prompt tokens saved.

## Calibration (held-out only)

`tools/bench/cascade_calibrate.py` picks `act_min_p` on **dev** data only (Obuntu `s1_dev` + the real-request dev split, texts that were in S1's training split removed): the smallest threshold with act precision >= 97% on the Obuntu dev set and <= 1% false-act on the real dev set. It then *reports* (never tunes on) the test sets. Result for S1 v3: `act_min_p` = 0.70 (was 0.50).

| Test set (never used to choose) | gate | one-step requests answered alone | precision | non-commands run as actions |
|---|---|---|---|---|
| Obuntu held-out, 875 one-step | 0.50 -> 0.70 | 519 -> 513 | 95.6% -> 96.5% | 0 -> 0 of 144 |
| SLURP test, 54 | 0.50 -> 0.70 | 32 -> 29 | 93.8% -> 96.6% | 15 -> 14 of 2,918 |
| MASSIVE held-out, 44 | 0.50 -> 0.70 | 25 -> 22 | 92.0% -> 95.5% | 13 -> 12 of 2,316 |
| CLINC150 test, 72 | 0.50 -> 0.70 | 61 -> 59 | 100% -> 100% | 4 -> 4 of 5,324 |

So the higher gate gives up ~1% of the answered requests for ~1 point of precision. About 57% of Obuntu's own one-step commands are answered with no LLM at all; the other 43% are mostly near-duplicate actions (same words, several valid actions) that S1 abstains on and the LLM gets the top guesses for (the right action is among the hinted top three for 88% of the handed-off Obuntu one-step requests, 12-38% on the noisier real sets). The hand-off for requests that are not Obuntu commands carries only the route and perception.

**Not measured:** accuracy against an LLM-only baseline (running one costs real quota and is not done in tests), and real Pilot sessions end to end. The prompt-token saving is an estimate: an answered request avoids one LLM turn, about 900 prompt tokens plus 8-20 s on a subscription CLI backend or ~3 s on a local model.

## The step verifier (what it does today, and the label schema for the learned one)

After every Pilot action `computer/verifier.py` compares the screen before and after from signals that cost nothing (window list, accessibility / Obuntu-UI element list, active window and URL, whether the typed text is on screen, whether a new dialog / error / sign-in window appeared) and answers `effect` (worked / no_effect / error), `blocker` (none / dialog / error_message / sign_in), `goal_done` (yes / no / unknown) with a confidence:

- `no_effect` with confidence (only when there is a readable tree) -> a one-line note to the LLM ("the last action changed nothing") and a picture on the next look.
- a dialog / error / sign-in appearing -> a note (never type credentials).
- the whole goal was "open X" / "go to X" and X is now in front -> the task ends without another LLM call.
- anything it cannot tell (thin accessibility tree, ambiguous change) -> confidence < 0.75 -> `ask_llm`: the LLM decides, as before.

**Learned verifier (not trained yet).** `verifier.SCHEMA = "obuntu-verifier/1"`: one row per (observation n, action n, observation n+1) with the `signals` above as features and `label = {effect, blocker, goal_done}`. `rows_from_episode()` builds weakly labelled rows from the Gym trajectory recorder's episodes (`obuntu-gym-traj/1`, `tools/gym/recorder.py`: effect from the step result and whether the screen changed, `goal_done = yes` only on the last step of an episode the checker passed). It refuses held-out (`eval`) episodes. Plan: when enough verified trajectories exist, train a small head on the S1 encoder features + these signals, calibrate its confidence threshold on held-out Gym families, and replace the rule thresholds; blockers need human-checked labels, which the weak rows do not give (all `none`).

## Speed numbers

See `docs/models/ai-latency.md`.
