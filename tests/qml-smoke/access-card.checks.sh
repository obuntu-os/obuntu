# Sourced by qml-smoke.sh (QML_SMOKE_EXTRA) after the steps ran; uses its ipc/expect helpers.
ipc aihub open usage >/dev/null; sleep 1.2
uid="$(ipc ui describe)"
expect "Privacy has one Remove button per allowed app" [ "$(grep -o '"name":"Remove"' <<<"$uid" | wc -l)" = "2" ]
expect "Privacy has the Always ask switch" grep -q '"name":"Always ask"' <<<"$uid"
ipc aihub close >/dev/null
expect "the access card (HUD) is never listed for agents" bash -c '! grep -q "obuntu-computer-hud" <<<"$0"' "$uid"

# The private password card: masked field, value goes to `obuntu-secret submit` on stdin, never into hud.json / the answer file
sleep 1
expect "the private card has a masked field" [ "$(ipc harness cardfield | tr -d '"')" = "masked|visible|0" ]
expect "the private card names who asks and why" bash -c 'grep -q "needs a password from you" <<<"$0" && grep -q "Install a package" <<<"$0"' "$(ipc harness cardtext)"
expect "the private card has Send privately and Cancel" bash -c 'grep -q "Send privately" <<<"$0" && grep -q "Cancel" <<<"$0"' "$(ipc harness cardtext)"
SECRET_SMOKE='Zq!smoke-pw-9'
ipc harness cardtype "$SECRET_SMOKE" >/dev/null; sleep 0.4
expect "the typed value is not shown in the card's text" bash -c '! grep -qF -- "$1" <<<"$0"' "$(ipc harness cardtext)" "$SECRET_SMOKE"
ipc harness cardpress "Send privately" >/dev/null; sleep 1.5
RT="$T/rt/obuntu/computer"
expect "the card handed the value to obuntu-secret submit on stdin" bash -c 'grep -q "argv=submit n0nce123 sha=$(printf %s "$1" | sha256sum | cut -d" " -f1) len=${#1}" "$2"' _ "$SECRET_SMOKE" "$T/home/secret-submit.log"
expect "the answer file says approve for that card and has no value" bash -c 'grep -q "\"decision\":\"approve\"" "$0" && grep -q "n0nce123\|abf" "$0" && ! grep -qF -- "$1" "$0"' "$RT/confirm.resp.json" "$SECRET_SMOKE"
expect "the value is in no file of the shell's home or runtime dir" bash -c '! grep -rqF -- "$2" "$0" "$1" 2>/dev/null' "$T/home" "$T/rt" "$SECRET_SMOKE"
expect "the field is emptied after sending" [ "$(ipc harness cardfield | tr -d '"')" = "masked|visible|0" ]
