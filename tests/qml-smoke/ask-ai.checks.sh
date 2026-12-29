# Sourced by qml-smoke.sh (QML_SMOKE_EXTRA) after the steps ran; uses its ipc/expect helpers.
CALLS="$T/home/explain-calls.log"
calls() { cat "$CALLS" 2>/dev/null; }
sleep 1.2

# 1. A failed panel task has an "Ask AI what went wrong" button next to its log
ipc panel open task >/dev/null; sleep 0.8
d="$(ipc ui describe)"
[[ -n "${ASKAI_DEBUG:-}" ]] && { tr '{' '\n' <<<"$d" | grep -i 'ask ai'; cat "$CALLS"; }
expect "a failed task offers Ask AI" grep -q '"name":"Ask AI what went wrong"' <<<"$d"
expect "the Ask AI button is a real button for the keyboard and screen readers" grep -q '"role":"button","name":"Ask AI what went wrong"' <<<"$d"
ipc panel askaitask >/dev/null; sleep 0.8
expect "the task's title, command and log went to obuntu-ai explain --from task" bash -c 'grep -q "\"--from\", \"task\"" "$0" && grep -q "Zyxqa update" "$0" && grep -q "\"--component\", \"bash -c false\"" "$0"' "$CALLS"

# 2. A Security "Needs attention" row: the secondary Ask AI action sends that check's id
ipc panel askaicheck CE-03 "Updates are waiting" "2 pending" >/dev/null; sleep 0.8
expect "a Security check goes to explain --from check --id CE-03" bash -c 'grep -q "\"--from\", \"check\", \"--id\", \"CE-03\"" "$0"' "$CALLS"
ipc panel close >/dev/null

# 3. Error notifications in the notification list have Ask AI; plain ones do not
ipc notifications open >/dev/null; sleep 1.2
d="$(ipc ui describe)"
expect "the error notification has Ask AI" grep -q '"name":"Ask AI about: Zyxqa capture failed"' <<<"$d"
expect "an ordinary notification has none" bash -c '! grep -q "Ask AI about: Zyxqa saved a file" <<<"$0"' "$d"
ipc notifications askai 7 >/dev/null; sleep 0.8
expect "it asks explain --from notification --id 7" bash -c 'grep -q "\"--from\", \"notification\", \"--id\", \"7\"" "$0"' "$CALLS"
expect "another app's pop-up that says it stopped has Ask AI too (urgency normal)" grep -q '"name":"Ask AI about: Zyxqa App stopped"' <<<"$d"
expect "a chat message has none" bash -c '! grep -q "Ask AI about: Mia" <<<"$0"' "$d"
ipc notifications askai 9 >/dev/null; sleep 0.8
expect "it sends the app name and the notification text" bash -c 'grep -q "\"--from\", \"notification\", \"--id\", \"9\", \"--title\", \"Zyxqa App stopped\", \"--body\", \"libc++abi: terminating" "$0" && grep -q "\"--component\", \"Zyxqa App\"" "$0"' "$CALLS"
# 3b. A click (or Enter) on a notification opens what it is about: a Doctor problem opens the Problems window
NCALLS="$T/home/notify-calls.log"
expect "a Doctor notification is listed" grep -q "Obuntu Doctor: Zyxqa Player stopped unexpectedly" <<<"$d"
: > "$NCALLS"
ipc notifications openitem 10 >/dev/null; sleep 0.8
expect "clicking it runs obuntu-notify-ctl open 10" grep -q '\["open", "10"\]' "$NCALLS"
ipc notifications open >/dev/null; sleep 1.0
: > "$NCALLS"
ipc notifications openitem 8 >/dev/null; sleep 0.8
expect "a plain chat line with nothing to open is not run" bash -c '! grep -q "\"open\"" "$0"' "$NCALLS"
ipc notifications close >/dev/null

# 4. The card: what is shared and where it goes, nothing sent before Send
ipc askai explain aaaaaaaaaaaa >/dev/null; sleep 1.2
s="$(ipc askai state)"
expect "the card opens with the title" grep -q 'Fix: Zyxqa update failed' <<<"$s"
expect "a local route says it stays on this computer" grep -q 'Stays on this computer' <<<"$s"
d="$(ipc ui describe)"
for b in Send Edit Cancel "Show exactly what is shared"; do
  expect "the card has a $b button" grep -q "\"name\":\"$b\"" <<<"$d"
done
expect "nothing was sent while the card is open" bash -c '! grep -q -- "--send" "$0"' "$CALLS"
ipc askai expand >/dev/null; sleep 0.5
expect "the exact text can be shown" grep -q '"expanded":true' <<<"$(ipc askai state)"
ipc askai edit >/dev/null; sleep 0.4
expect "Edit makes the text editable" grep -q '"editing":true' <<<"$(ipc askai state)"
ipc askai send >/dev/null; sleep 1.5
expect "Send asks obuntu-ai explain --send for that pack, with the edited text" bash -c 'grep -q "\"--send\", \"aaaaaaaaaaaa\", \"--json\", \"--text\"" "$0"' "$CALLS"
expect "the answer shows in the panel" grep -q 'Made-up answer' <<<"$(ipc askai state)"
# Let AI fix it: offered under the answer; nothing runs before Approve; then sent upstream only after Post
expect "a fix is offered, not started" grep -q '"fix":"offered"' <<<"$(ipc askai state)"
expect "and nothing was asked for yet" test ! -s "$T/home/fix-calls.log"
ipc askai fixpress start >/dev/null; sleep 3
expect "the steps are shown first" grep -q '"fix":"plan"' <<<"$(ipc askai state)"
expect "and did not run" bash -c '! grep -q approve "$1"' _ "$T/home/fix-calls.log"
ipc askai fixpress approve >/dev/null; sleep 3
expect "Approve sends the hash of what was shown" grep -q '"approve", "ffffffffffff", "dddddddddddddddddddddddddddddddd"' "$T/home/fix-calls.log"
expect "the result shows" grep -q '"fix":"fixed"' <<<"$(ipc askai state)"
ipc askai fixpress upstream >/dev/null; sleep 3
expect "the draft is shown before anything is public" grep -q '"upstream":"draft"' <<<"$(ipc askai state)"
expect "and was not posted" bash -c '! grep -q post "$1"' _ "$T/home/fix-calls.log"
ipc askai fixpress post >/dev/null; sleep 1.5
expect "Post sends the hash of that draft" grep -q '"post", "ffffffffffff", "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee"' "$T/home/fix-calls.log"
ipc askai cancel >/dev/null; sleep 0.5

# 5. Cancel sends nothing and drops the pack; a cloud route names where it goes
: > "$CALLS"
ipc askai explain bbbbbbbbbbbb >/dev/null; sleep 1.2
expect "a cloud route says it leaves the computer" grep -q 'Leaves this computer' <<<"$(ipc askai state)"
ipc askai cancel >/dev/null; sleep 0.8
expect "Cancel drops the prepared pack and sends nothing" bash -c 'grep -q "\"--cancel\", \"bbbbbbbbbbbb\"" "$0" && ! grep -q -- "--send" "$0"' "$CALLS"
ipc askai explain not-an-id >/dev/null; sleep 0.5
expect "a malformed pack id never opens a card" grep -q '"card":false' <<<"$(ipc askai state)"
