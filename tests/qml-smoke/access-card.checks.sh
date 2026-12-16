# Sourced by qml-smoke.sh (QML_SMOKE_EXTRA) after the steps ran; uses its ipc/expect helpers.
ipc aihub open usage >/dev/null; sleep 1.2
uid="$(ipc ui describe)"
expect "Privacy has one Remove button per allowed app" [ "$(grep -o '"name":"Remove"' <<<"$uid" | wc -l)" = "2" ]
expect "Privacy has the Always ask switch" grep -q '"name":"Always ask"' <<<"$uid"
ipc aihub close >/dev/null
expect "the access card (HUD) is never listed for agents" bash -c '! grep -q "obuntu-computer-hud" <<<"$0"' "$uid"
