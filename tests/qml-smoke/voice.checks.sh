# Sourced by qml-smoke.sh (QML_SMOKE_EXTRA) after the steps ran; uses its ipc/expect helpers.
HUD="$T/rt/obuntu/dictate-hud.json"
hud() {  # state decision label message can_undo can_stop  -> the pill's describe output
  python3 - "$@" >"$HUD.tmp" <<'PY'
import json, sys
st, dec, label, msg, undo, stop = sys.argv[1:7]
print(json.dumps({"state": st, "mode": "voice", "route": "text" if dec in ("type", "copy") else "command", "decision": dec,
                  "label": label, "message": msg, "text": "dear Sam", "level": 0, "levels": [], "seconds": 0, "answer": "",
                  "can_undo": undo == "1", "can_stop": stop == "1", "can_flip": dec in ("type", "act", "pilot"), "speaker": ""}))
PY
  mv "$HUD.tmp" "$HUD"; sleep 1.2; ipc ui describe
}
names() { python3 -c 'import json,sys
for w in json.load(sys.stdin)["windows"]:
    if w["ns"] == "obuntu-dictate":
        for c in w["controls"]: print(c["name"])' <<<"$1"; }
d="$(hud done type Typed "Typed (rules)" 1 0)"
n="$(names "$d")"
expect "the pill is showing" grep -q "obuntu-dictate" <<<"$d"
expect "typing shows what was decided: Typed" grep -q "Decided: Typed" <<<"$n"
expect "typing offers Undo" grep -q "^Undo typed text$" <<<"$n"
expect "typing offers no Stop" bash -c '! grep -q "^Stop the action$" <<<"$0"' "$n"
expect "the other-way button says Run as command" grep -q "^Run as command$" <<<"$n"
d="$(hud done act "Doing: opening firefox" "Opening firefox" 0 0)"; n="$(names "$d")"
expect "an instant action says what it is doing" grep -q "Decided: Doing: opening firefox" <<<"$n"
expect "an instant action has neither Undo nor Stop" bash -c '! grep -qE "^(Undo typed text|Stop the action)$" <<<"$0"' "$n"
expect "an instant action can be flipped to typing" grep -q "^Type it instead$" <<<"$n"
d="$(hud done pilot "Asked Pilot" "Working on it: book a table" 0 1)"; n="$(names "$d")"
expect "a request for the Pilot says Asked Pilot" grep -q "Decided: Asked Pilot" <<<"$n"
expect "a running Pilot task offers Stop" grep -q "^Stop the action$" <<<"$n"
expect "a Pilot task has no Undo" bash -c '! grep -q "^Undo typed text$" <<<"$0"' "$n"
d="$(hud done copy Copied "No text box focused: copied, paste with Ctrl+V" 0 0)"; n="$(names "$d")"
expect "words with nowhere to go say Copied" grep -q "Decided: Copied" <<<"$n"
d="$(hud error refuse "Not typed: password field" "Won't type into a password field" 0 0)"; n="$(names "$d")"
expect "a password box refusal is named, with no Undo" bash -c 'grep -q "Decided: Not typed: password field" <<<"$0" && ! grep -q "^Undo typed text$" <<<"$0"' "$n"
d="$(hud idle "" "" "" 0 0)"
expect "idle hides the pill" bash -c '! grep -q "obuntu-dictate" <<<"$0"' "$d"
