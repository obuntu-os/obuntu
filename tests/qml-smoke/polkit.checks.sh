# Sourced by qml-smoke.sh (QML_SMOKE_EXTRA) after the steps ran; uses its ipc/expect/kb helpers.
like() { [[ "$1" == $2 ]]; }
pst() { ipc polkit state | tr -d '"'; }
sub() { ipc polkit submitted | tr -d '"'; }
shot() { [[ -n "${shots:-}" ]] && { ipc harness grab "$shots/polkit-$1" >/dev/null; sleep 1; }; }

expect "polkit: nothing shown and no real agent registered in the tests" [ "$(pst)" = "closed|waiting|unregistered|desk-on|" ]
ipc polkit demo org.freedesktop.packagekit.system-update 1 >/dev/null; sleep 0.8
expect "polkit: a request opens the prompt" like "$(pst)" 'open|asking|*|org.freedesktop.packagekit.system-update'
expect "polkit: the prompt is the only layer that takes the keyboard" like "$(kb)" '*obuntu-polkit*'
shot ask
ipc polkit press >/dev/null; sleep 0.3
expect "polkit: an empty box submits nothing" [ "$(sub)" = "0|-1|0|-" ]
ipc polkit type "wrong one" >/dev/null; ipc polkit press >/dev/null; sleep 0.4
expect "polkit: a wrong password is submitted once, the box is cleared and a retry note shows" [ "$(sub)" = "1|9|0|retry" ]
expect "polkit: still asking after a wrong password" like "$(pst)" 'open|asking|*'
shot retry
ipc polkit type "correct horse" >/dev/null; ipc polkit press >/dev/null; sleep 0.5
expect "polkit: the right password closes the prompt" like "$(pst)" 'closed|*'
expect "polkit: the box is empty afterwards" [ "$(sub | cut -d'|' -f3)" = "0" ]
ipc polkit demo org.freedesktop.NetworkManager.settings.modify.system 2 >/dev/null; sleep 0.6
shot two-admins
ipc polkit cancel >/dev/null; sleep 0.4
expect "polkit: Cancel closes it" like "$(pst)" 'closed|*'
expect "polkit: nothing keeps the keyboard after it closed" bash -c '[[ "$1" != *obuntu-polkit* ]]' _ "$(kb)"
