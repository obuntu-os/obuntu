# Obuntu Doctor (Tested)

Obuntu notices when something goes wrong (an app crashes, a service fails, an Obuntu tool shows an error, a panel task
fails), works out what it can on this computer, offers a **safe fix you approve**, and, when the problem is in Obuntu's
own code, can prepare a **bug report or pull request for the Obuntu project that you read, edit and approve before
anything is sent**. It also gives developers a clear, reproducible, redacted report.

Status: **Tested** (2026-12-17, `obuntu-doctor` in [feature-status.json](feature-status.json)). The native Rust
`/usr/bin/obuntu-doctor` daemon is verified running live on real hardware (Dell Precision 7680: `obuntu-doctor status --json`
and `list --json` live crash/problem tracking), covered by 93 cargo unit tests (fake `gh` and local git only), an offscreen
QML UI test, and the practice-VM end-to-end run (`doctor_e2e`, 29/29; see "What has been proven").

## What you see

* A calm notification once per **new** problem: "obuntu-widget stopped unexpectedly. Obuntu Doctor can look into it.
  Nothing changes until you approve." with **Diagnose**. Repeats of the same problem only raise a counter. Never more than
  two pop-ups in ten minutes; the rest are folded into one "N more problems found".
* **Problems** (top bar: Security, Problems; or Super+Space, "Problems"; or `obuntu-doctor open`): the history with a
  status for each (New, Looked at, Fixed, Dismissed, Reported), and for the open one:
  * **Diagnose**: collects a redacted summary and checks the *known fixes*. Changes nothing.
  * **Known fix** cards: what it will do, whether it asks for your password, whether it can be undone, and the **exact
    command** it will run. **Approve and run** runs it as a panel task (progress in the top bar). Fixes that can be undone
    have an **Undo** button afterwards.
  * **Explain with AI**: shows exactly what the AI would receive and where it goes (this computer's local model, or which
    cloud AI) before anything is sent. Local model first; a cloud AI only if your AI policy allows it *and* you press Send
    on a preview that says it leaves this computer. The answer is words only: nothing the AI says is ever run.
  * **Let AI fix it**: opens Ask AI, which can go on to propose steps you approve one by one (see [AI-FIX.md](AI-FIX.md)).
  * **Report to Obuntu** (Obuntu's own problems) / **Report to its maker** (everything else): the full draft, editable.
  * **Copy developer report** / **Save**: everything a developer needs, redacted, as Markdown.
  * **Forget** (one) / **Forget all**, and **Pause Doctor**.
* Everything works from the keyboard (Tab, Enter, Esc) and has screen-reader names.

## What is collected (and what is not)

Doctor is a small native program (Rust, package `obuntu-doctor`, `/usr/bin/obuntu-doctor`; about 2 MB of memory while
idle and a CLI that starts in milliseconds; there is no Python in the background). Only the explicit AI commands
(`diagnose --ai/--preview`, `report --pr`) ask `python3` for the Ask-AI router; the service never starts Python.

One light user service, `obuntu-doctor.service`, runs `journalctl --follow` for exactly two kinds of journal entry:
systemd-coredump crashes and "Failed with result" of units. It sleeps on a pipe the rest of the time: no polling, no timers,
about 0 CPU while idle. On start it also looks once at units that are already failed. Obuntu's own tools add to the history
too: an error notification (`obuntu_notify … critical`) and a failed panel task are recorded quietly (they already showed
their own notification). Crashes of other users' programs are ignored, as are SIGTERM/SIGINT/SIGHUP/SIGQUIT, and a crashing
service is one problem, not a crash plus a failed unit.

A record holds: what failed (program, unit, signal, result), the command line, a few log lines, when and how often. It does
**not** hold file contents, screenshots, memory/core dumps, browsing, or anything outside the failing program's own log
lines. Before anything is written, **every field is redacted**: your user and real name, the computer's name, saved
Wi-Fi/VPN names, e-mail addresses, IP and MAC addresses, tokens/keys/passwords and URL credentials, machine/disk ids, and
your home folder (shown as `~`). The same redactor is applied again to any AI preview text and to every report draft.

Where it is kept: `~/.local/state/obuntu/doctor/problems.json` (and drafts next to it), mode 0600, in a 0700 folder. Capped
at 200 problems and 1 MB (oldest handled ones go first), handled problems older than 30 days expire (`keep_days` in
`~/.config/obuntu/doctor.json`). `obuntu-doctor forget ID` / `forget --all` deletes at once; `obuntu-doctor pause` stops
recording; `systemctl --user disable --now obuntu-doctor` turns the service off.

Nothing leaves the computer unless **you** press Send on something you were shown.

## Diagnosis and fixes

`obuntu-doctor diagnose ID` builds a redacted context (the problem, what was recorded, the backtrace summary from
`coredumpctl` when the core is still kept, the unit's state and recent log, the versions of Obuntu, Ubuntu, the kernel and
the package, recent apt changes) and runs the **known-fix rules** (`rust/obuntu-doctor/src/fixes.rs`):

| Rule | When | Fix (always shown first) |
| --- | --- | --- |
| restart a failed unit | a service failed | `systemctl [--user] restart UNIT` (resets a start-limit first); system units ask for your password. Never offered for risky units (disk encryption, fsck, logind, udev, journald, D-Bus, display manager…) |
| restart a desktop part | the bar/sound/Wi-Fi/Bluetooth crashed | Obuntu's own `obuntu-restart bar\|audio\|wifi\|bluetooth` |
| damaged cache | the log says a cache/database is corrupt and `~/.cache/<app>` exists | **moves** the folder aside (nothing deleted); Undo moves it back |
| broken package | `dpkg --verify` finds missing/changed files, or the log says a library is missing | `apt-get install --reinstall PKG` (password) |
| roll back an update | the problem started within two days after the package was updated (apt history) | go back to the previous version of that package (password; Undo reinstalls the new one); and, if a system snapshot older than the update exists, an offer to roll the whole system back (a bigger step, flagged as such) |

Plus plain advice for a full disk or out-of-memory (no command). Only then, and only if you ask, the local AI explains the
likely cause. **A fix is never run without your approval**: the CLI needs `--yes` (or a typed "y" in a terminal) and the
panel needs the "Approve and run" click on the card that shows the command. The command that runs is regenerated from the
rules at that moment and must match what you were shown, so an edited history file cannot smuggle a command in. Nothing is
destructive: caches are moved, packages reinstalled or downgraded one at a time, snapshots only offered.

## Reports

**Problems in Obuntu's own code** (anything under `/usr/local/bin`, `/usr/local/lib/obuntu`, `/usr/share/obuntu`, an
`obuntu-*` unit or package, also a Python/shell script run by `python3`/`bash`):

* **Report to Obuntu** prepares a GitHub issue for `obuntu-os/obuntu`: title, summary, steps to reproduce, expected,
  actual, versions, "what I tried", the AI's analysis (marked unverified) and the redacted logs. You see it in full in an
  editable box. **Post this issue** asks once more ("public, cannot be unsent") and then runs `gh issue create` with
  exactly the text in the box and your own signed-in GitHub account. If `gh` is not signed in it says so and you can copy
  the text instead.
* When the AI is **confident** and the fix is small, `obuntu-doctor report ID --pr` also drafts a **draft pull request**:
  the patch is checked (only files under `overlay/` or `tests/`, at most 3 files / 60 changed lines, no new files, no
  binary or mode changes, and it must apply with `git apply --check` to the installed copy of the file), then, only on
  approval, forked to your GitHub account, committed on a `doctor/<id>` branch and opened as a **draft** PR. Nothing is
  pushed to the Obuntu repository itself.
* Never automatic: `--send` without `--yes` is refused, and the text sent must match the text you approved.
* **Organisation policy** can switch reporting off (`[ai] allow_problem_reports = false`, see ENTERPRISE.md): drafts can
  still be read and copied, but nothing can be sent.

**Third-party apps** get an upstream report draft and where to file it (Launchpad for Ubuntu/Debian packages, the app's
homepage otherwise), never a pull request and never an Obuntu issue.

## For developers

`obuntu-doctor report ID --bundle [--out FILE]` (or **Copy developer report** / **Save** in the panel) writes one
Markdown document: classification (Obuntu or third party, component, path, package), counts and times, every context
section (backtrace summary, unit state, logs, recent changes, versions), the fixes proposed and tried, any AI analysis, and
where to report. It is redacted the same way and safe to attach to an issue.

## Push hooks (opt-in, off by default)

With no `~/.config/obuntu/doctor-hooks.json` (mode 0600) Doctor never opens a network connection. You can add webhooks and
local commands that are told about **new** problems and, throttled, about ones that keep repeating:

```
obuntu-doctor hook add --name NAME --url HTTPS_URL [--secret S] [--min-delta 10] [--min-seconds 1800] [--disabled]
obuntu-doctor hook list [--json] | remove NAME | test [ID] [--name NAME]
```

* A webhook receives only `{"event_id", "event", "problem": {"id", "kind", "count", "origin"}}` with `event` one of
  `problem.new`, `problem.milestone` (a repeat after at least `--min-delta` more occurrences AND `--min-seconds`) or
  `problem.test`: **no title, log, path, command line, user or host name ever leaves the computer.**
* The URL must be `https://` (or loopback `http://`). With a secret, the body is signed:
  `X-Obuntu-Doctor-Signature: sha256=<HMAC-SHA256 of the body>`.
* Delivery runs in the background with a 5 second limit and goes through the system `curl`; the URL, the signature and the
  body are handed over on curl's standard input, never on a command line. `hook list` hides URL tokens and secrets.
* `"commands": [["/path/to/script", "arg"]]` in the hooks file runs a local program with `OBUNTU_DOCTOR_PROBLEM_ID`,
  `_EVENT`, `_COUNT`, `_KIND` and `_ORIGIN` in its environment.
* Quiet records (error notifications, failed panel tasks) and a paused Doctor never trigger hooks.

## Command line

```
obuntu-doctor list [--json]                 problems, newest first
obuntu-doctor show ID [--json|--markdown]
obuntu-doctor diagnose ID [--ai] [--allow-cloud] [--preview]
obuntu-doctor fix ID [FIXID] [--yes]         list the fixes, or run one after approval
obuntu-doctor undo ID FIXID
obuntu-doctor report ID [--upstream|--pr|--bundle [--out FILE]|--send --yes|--send-pr --yes --hash H]
obuntu-doctor forget ID | --all
obuntu-doctor record --source notification|task --title T [--body B --component C --log L --code N]
obuntu-doctor hook list|add|remove|test [ARG] [--name N --url U --secret S --min-delta N --min-seconds N --disabled --json]
obuntu-doctor open [ID] | focus | status [--json] | pause | resume | daemon | --version
```

## What has been proven (and what has not)

* Unit tests (`cargo test -p obuntu-doctor`, 93 tests ported from the former Python suite): grouping and the notification rate limit, redaction with made-up names/IPs/tokens,
  Obuntu-vs-third-party classification, each fix rule and its approval gate and undo, a tampered history, context building,
  issue/upstream/bundle drafts, patch checks, sending through a **fake `gh`** with local git repositories only (issue,
  fork branch, draft PR, wrong hash, policy off, signed out), the push hooks (zero-PII payload, HMAC, throttling, cleartext
  refusal, network errors) and Chromium/Electron crashes named after the program instead of their thread (`CrBrowserMain`).
* Offscreen UI test (`tests/qml-smoke-problems.sh`): the list, Diagnose, the fix card and its approval, the AI preview,
  the editable report, the posting confirmation, the policy lock, forget and pause.
* Practice VM (`tools/vm/guest/doctor_e2e.py`): a real coredump, a real failing user service and an Obuntu error
  notification through the real service; see `docs/feature-status.json` for the result and date.
* Real hardware (Dell Precision 7680, 2026-12-17): live native Rust `/usr/bin/obuntu-doctor` daemon verified via `obuntu-doctor status --json` and `list --json`.
* Not yet exercised live: posting a real GitHub issue/PR, a live AI answer, or the panel inside a live Hyprland session.
