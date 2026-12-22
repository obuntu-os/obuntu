# Sourced by qml-smoke.sh (QML_SMOKE_EXTRA): a form with extra answer buttons (Mac app alerts use them).
shot() { [[ -n "${shots:-}" ]] && { ipc harness grab "$shots/form-$1" >/dev/null; sleep 1; }; }
spec_b64() {
  python3 -c 'import base64, json, sys
spec = {"title": "Leave the call?", "text": "You are still in a call.", "ok": "Leave", "cancel": "Cancel",
        "buttons": [{"id": "b2", "label": "Zyxq Later"}, {"id": "b3", "label": "Zyxq Never", "kind": "danger"}],
        "fields": [{"id": "suppress", "type": "toggle", "label": "Do not ask again"}], "result": sys.argv[1]}
print("b64:" + base64.b64encode(json.dumps(spec).encode()).decode())' "$1"
}
res="$T/rt/form-buttons.json"
ipc form ask "$(spec_b64 "$res")" >/dev/null; sleep 0.8
expect "form: the form shows" has_vis "obuntu-form"
shot buttons
ipc form press b3 >/dev/null; sleep 0.6
expect "form: an extra button answers with its id" grep -q '"button":"b3"' "$res"
rm -f "$res"
ipc form ask "$(spec_b64 "$res")" >/dev/null; sleep 0.8
ipc form press nonsense >/dev/null; sleep 0.3
expect "form: an unknown id answers nothing" [ ! -e "$res" ]
ipc form press ok >/dev/null; sleep 0.6
expect "form: OK answers button=ok" grep -q '"button":"ok"' "$res"
rm -f "$res"
ipc form ask "$(spec_b64 "$res")" >/dev/null; sleep 0.8
ipc form cancel >/dev/null; sleep 0.6
expect "form: Cancel answers ok=false" grep -q '"ok":false' "$res"
