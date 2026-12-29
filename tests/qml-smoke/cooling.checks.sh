# Sourced by qml-smoke.sh (QML_SMOKE_EXTRA) after the steps ran; uses its ipc/expect helpers.
scene() { echo "$1" > "$T/home/.fake-cooling"; ipc panel close >/dev/null; sleep 0.3; ipc panel open power >/dev/null; sleep 1.5; ipc ui describe; }
d="$(scene cool)"
[[ -n "${COOLING_DEBUG:-}" ]] && echo "$d" | tr ',' '\n' | grep -i 'name' | head -60
for m in Cool Balanced Quiet Performance; do
  expect "Cooling row has a $m button" grep -q "\"name\":\"$m\"" <<<"$d"
done
expect "the current mode (Cool) is checked" grep -q '"name":"Cool"[^}]*"checked":true' <<<"$d"
expect "Quiet is not checked while Cool is" bash -c '! grep -q "\"name\":\"Quiet\"[^}]*\"checked\":true" <<<"$0"' "$d"
expect "a plain one-line explanation of the current mode" grep -q 'Fans work earlier to keep the laptop cooler' <<<"$d"
expect "CPU and skin temperature and both fan speeds are shown" bash -c 'grep -q "CPU 61 °C" <<<"$0" && grep -q "Skin 38 °C" <<<"$0" && grep -q "Fan 1 2415 rpm" <<<"$0" && grep -q "Fan 2 26" <<<"$0"' "$d"
expect "CPU boost cap is hidden when uncapped (100%)" bash -c '! grep -q "CPU boost" <<<"$0"' "$d"
expect "no restart note when nothing is pending" bash -c '! grep -q "Restart to fully apply" <<<"$0"' "$d"
expect "the 90 °C limit and the separate power mode are explained" bash -c 'grep -q "never gets hotter than 90 °C, in any mode. The power mode above doesn" <<<"$0"' "$d"
for l in Light Normal Full; do
  expect "Background AI work has a $l button" grep -q "\"name\":\"$l\"" <<<"$d"
done
expect "Normal is the checked Background AI work level" grep -q '"name":"Normal"[^}]*"checked":true' <<<"$d"
expect "the power-saver buttons are still there" grep -q '"name":"Power saver"' <<<"$d"
d="$(scene restart)"
expect "a pending BIOS change says restart to fully apply" grep -q 'Restart to fully apply' <<<"$d"
d="$(scene capped)"
expect "CPU boost cap is shown when thermal protection caps performance below 100%" grep -q 'CPU boost 60%' <<<"$d"
d="$(scene quiet)"
expect "Quiet is checked when the laptop is in Quiet" grep -q '"name":"Quiet"[^}]*"checked":true' <<<"$d"
expect "and its explanation is shown" grep -q 'Fans stay low, so the laptop slows down sooner' <<<"$d"
expect "no temperature promise when the CPU has no limit of its own" bash -c '! grep -q "never gets hotter" <<<"$0"' "$d"
d="$(scene switched)"
expect "a switch Cooling followed on its own is named, with the time" bash -c 'grep -q "Switched from Cool at [0-9][0-9]:[0-9][0-9] because the power profile was changed" <<<"$0"' "$d"
expect "and one button takes it back" grep -q '"name":"Back to Cool"' <<<"$d"
d="$(scene held)"
expect "an app holding Performance for now is named, with what comes back" grep -q 'bench.py asked for this mode for now (GPU benchmark). Cool comes back' <<<"$d"
expect "no Back button while an app holds it" bash -c '! grep -q "Back to Cool" <<<"$0"' "$d"
d="$(scene cool)"
expect "no switch note when the mode is the one picked" bash -c '! grep -q "Switched from\|asked for this mode" <<<"$0"' "$d"
d="$(scene none)"
expect "a laptop without cooling controls shows no Cooling row" bash -c '! grep -q "\"name\":\"Cool\"" <<<"$0" && ! grep -q "\"name\":\"Light\"" <<<"$0"' "$d"
expect "the Power panel still shows the power modes then" grep -q '"name":"Balanced"' <<<"$d"
ipc panel close >/dev/null
# Readings refresh while the panel is open and stop when it closes
slog() { cat "$T/home/cooling-status.log" 2>/dev/null | wc -l; }
echo cool > "$T/home/.fake-cooling"
ipc panel open power >/dev/null; sleep 0.5; n="$(slog)"; sleep 7
expect "the open Power panel keeps reading temperatures and fan speeds" [ "$(slog)" -gt "$n" ]
ipc panel close >/dev/null; sleep 1; n="$(slog)"; sleep 7
expect "readings stop when the panel closes (no background polling)" [ "$(slog)" = "$n" ]
