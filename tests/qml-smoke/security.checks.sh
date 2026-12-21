# Sourced by qml-smoke.sh (QML_SMOKE_EXTRA) after the steps ran; uses its ipc/expect helpers.
st() { ipc security state; }
scene() { echo "$1" > "$T/home/.fake-security"; ipc security open overview >/dev/null; sleep 1.5; }
scene action
d="$(ipc ui describe)"
expect "the overview says what needs you" grep -q '1 thing needs you' <<<"$d"
expect "and what Obuntu is handling itself" grep -q 'Obuntu is handling 2 things in the background' <<<"$d"
expect "every area is listed" bash -c 'for a in Updates "Malware & rootkits" "Known vulnerabilities" "Firewall & network" "App & system protection" "Disk & start-up"; do grep -q "$a" <<<"$0" || exit 1; done' "$d"
expect "the background updater is named with its next run" grep -q 'Automatic security updates are on' <<<"$d"
ipc security open updates >/dev/null; sleep 0.8
d="$(ipc ui describe)"
expect "waiting updates are being installed automatically, not a failure" grep -q 'Installing automatically by' <<<"$d"
expect "Ubuntu-Pro-only fixes are waiting for Obuntu's backport" grep -q '2 fixes for ffmpeg, qt6-base exist only in Ubuntu Pro' <<<"$d"
# (ui describe shortens labels to ~80 characters; center_tests.py checks the whole text)
expect "and say what Obuntu does about them" grep -q 'exist only in Ubuntu Pro so far. Obuntu is preparin' <<<"$d"
expect "a handled item can be done now" grep -q '"name":"Do it now"' <<<"$d"
ipc security open firewall >/dev/null; sleep 0.8
d="$(ipc ui describe)"
expect "the firewall finding has a Fix button" bash -c 'grep -q "The firewall is off" <<<"$0" && grep -q "\"name\":\"Fix\"" <<<"$0"' "$d"
rm -f "$T/home/security-calls.log"
ipc security fixall >/dev/null; sleep 0.6
d="$(ipc ui describe)"
expect "the confirmation says what the fix changes" bash -c 'grep -q "Blocks incoming connections you have not allowed" <<<"$0" && grep -q "Outgoing connections keep working" <<<"$0"' "$d"
expect "nothing ran before it was confirmed" bash -c '[ ! -s "$0" ]' "$T/home/security-calls.log"
ipc security confirm >/dev/null; sleep 1.5
expect "confirming runs exactly that fix" grep -q '^fix-all --only CE-04$' "$T/home/security-calls.log"
expect "and shows it finished" grep -q '|done$' <<<"$(st)"
ipc security cancel >/dev/null
scene reboot
d="$(ipc ui describe)"
expect "a needed restart is shown with what it is for" grep -q 'Restart to finish installing updates (linux-image' <<<"$d"
scene ok
d="$(ipc ui describe)"
expect "all fine: the headline says so and there is no Fix button" bash -c 'grep -q "This computer is protected" <<<"$0" && ! grep -q "\"name\":\"Fix 1\"" <<<"$0"' "$d"
