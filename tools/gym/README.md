# Obuntu Gym: verifiable computer-use tasks

Obuntu Gym is a set of everyday desktop tasks for Obuntu, each with a checker that decides whether the task
was really done. It does two jobs:

* **Benchmark.** The `heldout` split measures how well Pilot (`obuntu-computer run`) or any other agent
  can use Obuntu. Nothing in that split is ever trained on.
* **Training data.** Every run on the `train` split leaves step logs. A checker labels each one as a
  success or a failure, and those labels feed the self-improving loop described below.

Everything runs inside a throwaway VM built by `tools/vm/obuntu_vm.py`. Nothing starts a compositor,
takes a screenshot or sends input on the host.

```bash
python3 tools/gym/gym.py validate                       # schema + checkers + "doing nothing can't pass" lint
python3 tools/gym/gym.py list --split heldout
python3 tools/gym/gym.py run --dry-run --out /tmp/gym-dry  # the whole flow with nothing executed
python3 tools/gym/gym.py run --attempts 3 --split train \
    --agent 'obuntu-computer run --json --no-confirm --backend local-vlm --task-id {task_id} --max-steps {max_steps} -- {goal}'
python3 tools/gym/gym.py report ~/obuntu-models/gym/run-<date>
python3 tools/gym/gym.py export ~/obuntu-models/gym/run-<date> --out ~/obuntu-models/data/gym-<date>
python3 tools/gym/tests/test_gym.py
```

Run output goes to `~/obuntu-models/gym/run-<date>/` by default. `run` refuses to write inside the
repository.

## Layout

| Path | What |
|---|---|
| `tasks/<id>.json` | one task each (schema `obuntu-gym/1`) |
| `checkers.py` | deterministic checkers; each gets a runner `run(cmd) -> (rc, stdout)` |
| `mockweb/server.py` | the offline web apps: Chat, Shop, Social and Wiki on 127.0.0.1:8765 |
| `guest/gym_guest.py` | runs in the guest: session environment, spawn apps, wait for windows, close new ones |
| `gym.py` | the `list`, `validate`, `run`, `report` and `export` commands |
| `tests/test_gym.py` | unit tests (no VM needed) |

## Task format (`obuntu-gym/1`)

```json
{"schema": "obuntu-gym/1", "id": "dock-autohide-on", "family": "dock-autohide",
 "goal": ["Make the dock hide itself when I'm not using it", "Turn on auto-hide for the dock", "..."],
 "setup": ["obuntu-dock set autohide off"],
 "check": {"type": "json_key_equals", "cmd": "obuntu-dock get", "key": "autohide", "value": "on"},
 "teardown": ["obuntu-dock set autohide off"],
 "tags": ["settings"], "difficulty": 1, "split": "train", "max_steps": 12,
 "requires": ["command -v ..."], "timeout_s": 300, "notes": "..."}
```

* **`goal`** holds at least 3 loose phrasings, written the way people talk. Attempt *k* uses phrasing
  *k mod n* (`--phrasing first` pins it to the first one).
* **`setup`, `teardown` and `requires`** are shell commands run in the guest's Hyprland session. They can
  call `$GYMCTL`, which is `gym_guest.py`: `spawn`, `wait-window`, `open-url`, `make-png`, `mock-reset`
  and so on. If a `requires` command fails, the task is recorded as `skipped_requires`. Examples are
  "no GUI text editor installed" and "no `wlsunset`".
* **`family`** groups variants of the same skill. The heldout split is chosen **by family**, and
  `validate` rejects a family that has tasks in both splits.
* **Config facts used by the checks** all come from the overlay:
  * `~/.config/obuntu/current/shell.json`: `name` and `appearance`, written by `obuntu-theme-set`
  * `obuntu-dock get`: `size` and `autohide` from `dock-settings.json`
  * `obuntu-dock list`
  * `obuntu-bar get <key>`: `clock`, `seconds`, `date` and `autohide`
  * `obuntu-default-apps get terminal`
  * `obuntu-notify-ctl dnd status`
  * night light: the `wlsunset` or `hyprsunset` process that `obuntu-toggle nightlight` starts
  * `hyprctl -j clients`, `hyprctl -j binds`, and `special:minimized` from `obuntu-window`
  * keyboard shortcuts from `desktop/hotkeys.py` (`reset --all`)

Coverage is 65 tasks in 25 families, with 48 in `train` and 17 in `heldout`:

* **Settings:** theme mode, a named theme, dock auto-hide, dock size, dock pins, top bar, default
  terminal, keyboard shortcuts, Do Not Disturb and night light
* **Windows:** move to a workspace, fullscreen, close and minimise
* **Files:** new folder, rename, move, zip and delete
* **Text editor:** write a note
* **Web:** chat, shop, social, and the planner tasks (wiki lookup then chat, or several apps at once)

## Checkers

| Checker | What it checks |
|---|---|
| `file_exists` | a file or folder exists |
| `file_absent` | a file or folder is gone |
| `file_contains` | a file's text matches a regex |
| `json_key_equals` | a key in a JSON file, or in a command's JSON output, has the expected value |
| `command_output` | a command's output matches a regex, can be negated or required to exit with a given code |
| `hypr_client` | a window (by class or title regex) is on a given workspace, is fullscreen or floating, or a set number of them exist (`count: 0` means closed) |
| `hypr_bind` | a keyboard shortcut is present or absent, by modifiers, key, dispatcher and arg regex |
| `zip_contains` | a zip archive contains the expected files |
| `mock_state` | a predicate over the mock apps' `/state`, for example `orders[*].items[*]` with `where` conditions |
| `all_of` / `any_of` / `not` | combine other checks |

Each checker returns `{passed, score, detail}`. Partial credit works like this:

* `all_of` averages its children, which can carry a `weight`.
* A failing `guard` child sets the score to 0. Guards catch the wrong-recipient message, the extra file
  deleted, or the other shortcuts broken.
* `mock_state` can list `partial` predicates. For example, the right item and size in the basket with no
  order placed is worth 0.5.
* A checker that crashes counts as a failure, never a pass.

## The mock web suite

`mockweb/server.py` is one stdlib process on `127.0.0.1:8765` with these pages:

* `/chat`: contacts (Priya, Sam, Alex, Ravi, Maya, Leo, Nina, Omar and Design Team), a message box
  and a **Send** button
* `/shop`: search, products with a **Size** select, basket, and **Checkout** with a pretend card form
  that is already filled in. There is no payment code at all.
* `/social`: a "What's new?" box and a **Post** button
* `/wiki`: articles about the *fictional* Hollin Hills (Lake Verrin is 212 m deep, among others). The
  answers can't come from a model's memory, so the agent has to read the page.

The pages are plain HTML with labels and named buttons, so the browser's AT-SPI tree exposes them.
State is kept in one JSON file and served at `GET /state`. `POST /reset` restores the seed state. Every
write records the client's User-Agent, and the web checks require a browser UA (`Mozilla`), so a script
that posts directly to the server earns nothing. The guest has no internet. Agents reach a host model
server at `10.0.2.2` (QEMU slirp), for example through `--backend local-vlm` and its endpoint
environment variables in the `--agent` template.

## What `run` does

1. It clones and boots a VM (`obuntu_vm.clone`, `boot` and `wait_for_session`), then syncs this
   checkout's overlay with `sync_overlay` (skip that with `--no-sync`).
2. It copies `tools/gym/`, `obuntu_capture.py` and `gen_ui_grounding.py` to `~/gym/` in the guest and
   starts the mock web suite. `gym_guest.py` refuses to run anywhere but a datagen VM, using the same
   guard as `obuntu_capture.py`.
3. For each task:
   1. It checks the `requires` commands.
   2. It runs each attempt:
      1. **Setup.**
      2. **Pre-check.** The check must *fail* right after setup. If it passes, the task would reward
         doing nothing, so it is discarded with status `discarded_precheck` and its other attempts are
         skipped.
      3. **Agent.** The `--agent` template runs in the guest session with a timeout.
      4. **Check.**
      5. **Collect.** It saves the agent's stdout, the check details, the final `hyprctl clients`, and
         Pilot's `$XDG_RUNTIME_DIR/obuntu/computer/tasks/<task_id>/` folder (`steps.jsonl` and
         thumbnails).
      6. **Teardown.** It also closes any window the attempt opened.
4. It destroys the VM. `--keep-vm` skips this step for debugging.

`results.jsonl` gets one row per attempt with these fields:

* `task`, `family`, `split`, `tags`, `difficulty`, `goal`
* `status` (`success` or `fail`, plus the excluded statuses)
* `reward`, which is the checker score
* `check`, `precheck`
* `agent` (rc, status, claimed_ok, summary, seconds)
* `steps`, `time_s`, `trajectory`

`report` prints:

* success rate and average reward, overall and per split, difficulty and tag
* unbiased pass@k
* average steps and time
* how often the agent *claimed* success when the checker disagreed

## How it feeds the training loop

* **Successful trajectories go to SFT.** `export` writes `sft.jsonl`: the goal plus Pilot's step log
  for every attempt the checker passed.
* **Success and failure on the same task go to DPO.** `export` writes `pairs.jsonl` with
  chosen = passed and rejected = failed, for the same task.
* **The heldout split is the honest benchmark.** `export` drops heldout rows in code, so heldout tasks
  are never trained on. Those families also stay out of hand-written prompts and examples.
* The loop: run on `train` → export → fine-tune → run `heldout` with `--phrasing first` and compare
  `report` numbers between model versions. Look at train-only gains carefully: they may mean
  memorisation rather than skill.

## Anti-reward-hacking rules

1. **Pre-check.** Every task's check must fail right after setup. `validate` also rejects checks that
   would pass on a blank guest.
2. **Checkers read the OS, not the agent.** Rewards come only from files, settings, `hyprctl` and the
   mock apps' `/state`. The agent's summary and `ok` are recorded and never counted.
3. **Guards against collateral damage.** These tasks fail when the agent goes too far:
   * deleting more than asked
   * messaging the wrong person
   * breaking other shortcuts
4. **Browser only.** Mock web writes must come from a browser. Fictional wiki facts are only credited
   when the article was actually opened.
5. **The heldout split is never used for training.** It is split by family, enforced in `validate` and
   `export`.
6. **Throwaway machines.** Tasks only run in a disposable VM. Setup rewrites files and settings, and the
   guest helper refuses to run anywhere else.

## Known gaps

* **Text editor tasks.** The ISO purges mousepad and gnome-text-editor, and no GUI text editor ships by
  default. The three `text-note` tasks declare `requires` and are skipped until one is installed in the
  base image.
* **Shop orders.** Pilot's safety rules treat pages titled "Checkout" as sensitive and may hand control
  back to the person. Shop tasks give 0.5 credit for the right item in the basket, and a full pass needs
  the order placed. Run with `--no-confirm`, and check how the handoff counts for your agent.
* **Unverified ids and names.** The foot desktop id (it varies by package version) and the browser
  window class (`wait-window` uses a broad regex) haven't been checked on a booted guest yet.
