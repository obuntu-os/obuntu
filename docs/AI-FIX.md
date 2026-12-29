# Let AI fix it (Experimental)

After "Ask AI" explains a problem, on the PC or in the phone app, **Let AI fix it** goes one step further. It is also in Problems.

1. **It proposes.** The AI gets the same redacted question you already saw, at the same place it went before, and picks steps.
2. **You approve.** Each step shows what it does, the exact command or changed line, whether it can be undone and whether it needs your
   password. On the phone, approving takes your fingerprint. Nothing changes before that.
3. **The computer checks.** A failed service has to run again and stay up; a failed security check has to pass. If the computer can't
   tell, it asks you. The AI never decides that it worked.
4. **If it did not help, it is put back**, and you can ask for something else. The AI is told what did not work. Three tries at most.
5. **Fix it for everyone** (only when a program's own code is at fault): an AI thread writes the smallest change in a sandbox. You read
   the title, the text and every changed line. **Post it** opens a *draft* pull request from your GitHub account.

## What the AI can and cannot do

It never writes a command. It picks from a fixed list, and each choice is checked against this computer first:

| Step | Undo |
| --- | --- |
| restart a service, or a part of the desktop (bar, sound, Wi-Fi, Bluetooth) | nothing to undo |
| switch on a service that is off | switches it off again |
| install a missing package from your own sources | removes it |
| reinstall a damaged package | nothing to undo |
| move an app's cache or settings aside | moves them back |
| change one line in an app's settings | puts the old file back, unless you changed it since |
| run a fix that Security Center already has | as Security Center says |

Never: services that could end your session or lock you out, files outside an app's own folders, anything that starts programs (autostart,
shells, Hyprland, systemd) or holds keys, and new values that look like commands or addresses. Text in a log may try to talk the AI into
something: the worst it can get is one of the steps above, shown to you first. Approval is tied to a hash of what was on screen, and the
commands are made again from the checked steps when they run.

A settings file named in the problem is only shown to an AI that runs on this computer, never to a cloud AI.

## Sending a fix upstream

The project comes from Ubuntu's own record of the package, never from the AI. Not prepared at all: changes over 8 files or 300 lines,
automation (CI) files, permission changes, and anything that looks private. Changed Obuntu files must pass their own tests, offline in the
sandbox; for other projects the text says that nothing was built or tested yet. The commit carries GitHub's no-reply address, and the text
says that AI wrote it. An organisation can switch this off with `[ai] allow_problem_reports = false`.

It uses your coding AI (AI Threads picks which one) and therefore its quota.

## Command line

`obuntu-ai fix help`. State and backups: `~/.local/state/obuntu/ai-fixes/` (private, 30 days). Code: `ai/fixer.py`, `ai/upstream.py`; tests: `ai/fixer_tests.py`.
