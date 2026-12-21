# Sourced by qml-smoke.sh (QML_SMOKE_EXTRA) after the steps ran; uses its ipc/expect helpers.
CALLS="$T/home/doctor-calls.log"
pstate() { ipc problems act state x | tr -d '\\'; }
ipc panel close >/dev/null; sleep 0.3; : > "$CALLS"; rm -f "$T/home/doctor-state.json" "$T/home/doctor-policy-off"
ipc panel open problems >/dev/null; sleep 1.5
d="$(ipc ui describe)"

# 1. Opens as its own panel; the list and the badge
expect "the Problems panel is showing" grep -q '"shown":true' <<<"$(pstate)"
expect "both problems are listed, both open" grep -q '"rows":2,"open":2' <<<"$(pstate)"
expect "the badge says how many are open" grep -q '"name":"Problems: 2 open"' <<<"$d"
expect "each row is a named button" grep -q 'obuntu-widget stopped unexpectedly, New, 3 times' <<<"$d"
ipc panel close >/dev/null; sleep 0.3
ipc panel open doctor >/dev/null; sleep 0.8
expect "doctor is an alias for the panel" grep -q '"shown":true' <<<"$(pstate)"

# 2. A notification's Diagnose click opens the panel on that problem
ipc panel close >/dev/null; sleep 0.3
printf 'bbbbbbbbbb\n' > "$T/home/doctor-focus"
ipc panel open problems >/dev/null; sleep 1.5
expect "the problem named by the notification is open" grep -q '"sel":"bbbbbbbbbb"' <<<"$(pstate)"

# 3. Diagnose shows the known fix with its exact command; nothing runs until it is approved
d="$(ipc ui describe)"
expect "Diagnose, Explain with AI and the report button are offered" bash -c 'grep -q "\"name\":\"Diagnose\"" <<<"$0" && grep -q "\"name\":\"Explain with AI\"" <<<"$0" && grep -q "\"name\":\"Report to its maker\"" <<<"$0"' "$d"
ipc problems act diagnose x >/dev/null; sleep 1.5
d="$(ipc ui describe)"
[[ -n "${PROBLEMS_DEBUG:-}" ]] && { tr '{' '\n' <<<"$d" | grep -iE "fix|diagn|look" >&2; pstate >&2; }
expect "one known fix is offered" grep -q '"fixes":1' <<<"$(pstate)"
expect "the fix button names the fix" grep -q '"name":"Fix this: Restart zyxqa-sync"' <<<"$d"
ipc problems act fix restart-unit >/dev/null; sleep 0.8
d="$(ipc ui describe)"
expect "approval shows the exact command" grep -q 'Command: systemctl --user restart zyxqa-sync.service' <<<"$d"
expect "Approve and run is a button; the fix has not run yet" bash -c 'grep -q "\"name\":\"Approve and run\"" <<<"$0" && ! grep -q "\"fix\"" "$1"' "$d" "$CALLS"
ipc problems act approve restart-unit >/dev/null; sleep 3
expect "approving ran obuntu-doctor fix ID FIXID --yes (as a panel task)" grep -q '\["fix", "bbbbbbbbbb", "restart-unit", "--yes"\]' "$CALLS"
ipc panel open problems >/dev/null; ipc problems act refresh x >/dev/null; sleep 1.2
expect "the row now says Fixed" grep -q 'zyxqa-sync failed, Fixed' <<<"$(ipc ui describe)"

# 4. The AI: what would be shared and where it goes, first; the answer only after Send
ipc problems act explain x >/dev/null; sleep 1.2
d="$(ipc ui describe)"
expect "the preview is showing, nothing sent yet" grep -q '"ai":"preview"' <<<"$(pstate)"
expect "the exact text is readable" grep -q '"name":"What the AI would receive"' <<<"$d"
expect "Send is local-wording when it stays on this computer" grep -q '"name":"Ask the local AI"' <<<"$d"
expect "no AI call happened before Send" bash -c '! grep -q -- "--ai" "$0"' "$CALLS"
ipc problems act sendai x >/dev/null; sleep 1.2
expect "the answer is shown, marked as a guess" bash -c 'grep -q "\"ai\":\"answer\"" <<<"$0" && grep -q "An AI.s guess, not a fix: nothing was run." "$1"' "$(pstate)" "$ROOT/overlay/usr/share/obuntu/quickshell/panels/ProblemsSection.qml"

# 5. An Obuntu problem: Report to Obuntu shows the whole draft, editable; posting needs a second click
ipc problems act select aaaaaaaaaa >/dev/null; sleep 1.2
expect "the Obuntu problem is open" grep -q '"obuntu":true' <<<"$(pstate)"
ipc problems act diagnose x >/dev/null; sleep 1.2
expect "advice (not a command) is shown for a full disk" grep -q 'The disk looks full' <<<"$(ipc ui describe | tr -d '\\')"
ipc problems act report x >/dev/null; sleep 1.2
d="$(ipc ui describe)"
expect "the draft is open with its title" grep -q '"draft":"obuntu-widget: obuntu-widget stopped unexpectedly"' <<<"$(pstate)"
expect "the report text is an editable box for screen readers" grep -q '"name":"Report text (editable)"' <<<"$d"
expect "a Send to GitHub button is there, and Copy" bash -c 'grep -q "Send to GitHub" <<<"$0" && grep -q "\"name\":\"Copy report text\"" <<<"$0"' "$d"
expect "nothing was sent by drafting" bash -c '! grep -q -- "--send" "$0"' "$CALLS"
ipc problems act send x >/dev/null; sleep 0.8
d="$(ipc ui describe)"
expect "posting asks once more, saying it is public and cannot be unsent" bash -c 'grep -q "\"name\":\"Post this issue\"" <<<"$0"' "$d"
ipc problems act approvesend x >/dev/null; sleep 1.5
expect "the approved text went by stdin with --yes" bash -c 'grep -q "\"report\", \"aaaaaaaaaa\", \"--send\", \"--stdin\", \"--yes\", \"--json\"" "$0" && grep -q "obuntu-widget: obuntu-widget stopped unexpectedly" "$1"' "$CALLS" "$T/home/doctor-stdin.log"
expect "the result is shown with its link" grep -q 'Sent: https://github.example.invalid/issues/1' <<<"$(pstate)"

# 6. Organisation policy: the draft can be read and copied but not sent
touch "$T/home/doctor-policy-off"
ipc problems act report x >/dev/null; sleep 1.2
d="$(ipc ui describe)"
expect "no Send to GitHub when policy turned reporting off" bash -c '! grep -q "Send to GitHub" <<<"$0"' "$d"
expect "the panel says why" grep -q 'Example Ltd has turned off problem reporting' <<<"$(ipc ui describe | tr -d '\\')"

# 7. Developer report: copied through wl-copy, never typed anywhere
ipc problems act copy x >/dev/null; sleep 1.5
expect "Copy developer report ran report ID --bundle" grep -q '\["report", "aaaaaaaaaa", "--bundle"\]' "$CALLS"

# 8. Forget asks first, then deletes; pause is a button
ipc problems act forget x >/dev/null; sleep 0.6
expect "forgetting asks first" grep -q '"name":"Forget it"' <<<"$(ipc ui describe)"
expect "nothing was deleted yet" bash -c '! grep -q "\"forget\"" "$0"' "$CALLS"
ipc problems act forgetyes x >/dev/null; sleep 1.5
expect "obuntu-doctor forget ID ran" grep -q '\["forget", "aaaaaaaaaa"\]' "$CALLS"
expect "one problem is left" grep -q '"rows":1' <<<"$(pstate)"
expect "Pause Doctor is a button" grep -q '"name":"Pause Doctor"' <<<"$(ipc ui describe)"
ipc problems act pause x >/dev/null; sleep 1.5
expect "pausing shows Paused" grep -q '"name":"Problems: Paused"' <<<"$(ipc ui describe)"
ipc panel close >/dev/null
