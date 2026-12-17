#!/usr/bin/env bash
# Every `source =` file in the shipped hypridle.conf must exist in the overlay: hypridle exits on
# a missing one, and then idle locking silently does nothing. Also verify managed screen-lock
# policy integration: direct hyprlock (no loginctl lock-session), Hyprland wrapper launch, and
# non-bypassable /etc/obuntu/managed/hypridle.conf loading when a user edits ~/.config/hypr/hypridle.conf.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
conf="$ROOT/overlay/usr/share/obuntu/hypr/hypridle.conf"
hyprland="$ROOT/overlay/usr/share/obuntu/hypr/hyprland.conf"
idle_lock="$ROOT/overlay/usr/local/bin/obuntu-idle-lock"
rc=0
while read -r _ _ path; do
  [[ "$path" == /* ]] || continue
  if [[ ! -f "$ROOT/overlay$path" ]]; then echo "hypridle.conf sources $path but the overlay doesn't ship it" >&2; rc=1; fi
done < <(grep -E '^[[:space:]]*source[[:space:]]*=' "$conf" | sed 's/^[[:space:]]*//')
if ! grep -Eq '^[[:space:]]*source[[:space:]]*=[[:space:]]*/etc/obuntu/managed/hypridle\.conf([[:space:]]|$|#)' "$conf"; then
  echo "hypridle.conf must actively source /etc/obuntu/managed/hypridle.conf" >&2; rc=1
fi
# `loginctl lock-session` needs $XDG_SESSION_ID (hypridle has none: exits 0, locks nothing) and `lock-sessions` is refused for a
# normal user (polkit interactive authentication): lock with hyprlock directly instead.
if grep -En 'loginctl[[:space:]]+lock-sessions?([[:space:]]|$)' "$conf" | grep -v '^[0-9]*:[[:space:]]*#' >&2; then
  echo "hypridle.conf uses loginctl lock-session(s); lock with 'pidof hyprlock || hyprlock'" >&2; rc=1
fi
# before_sleep_cmd must hand hyprlock to the background (a foreground hyprlock never exits, so suspend would hang)
bs="$(grep -E '^[[:space:]]*before_sleep_cmd' "$conf" || true)"
if [[ "$bs" != *hyprlock* || "$bs" != *'&)'* ]]; then
  echo "hypridle.conf before_sleep_cmd must start hyprlock in the background" >&2; rc=1
fi
# Hyprland must launch hypridle through obuntu-idle-lock start so edited user configs still load managed policy
if ! grep -Eq '^[[:space:]]*exec-once[[:space:]]*=[[:space:]]*obuntu-idle-lock start([[:space:]]|$)' "$hyprland"; then
  echo "hyprland.conf must launch hypridle via 'exec-once = obuntu-idle-lock start'" >&2; rc=1
fi
# Verify managed policy output + obuntu-idle-lock effective_config wrapper
python3 - "$ROOT" "$idle_lock" <<'PY' || rc=1
import importlib.machinery, importlib.util, pathlib, sys, tempfile

root = pathlib.Path(sys.argv[1])
idle_lock_path = pathlib.Path(sys.argv[2])
sys.path.insert(0, str(root / "overlay/usr/local/lib/obuntu"))
from enterprise import enforcers as pe, policy as op

with tempfile.TemporaryDirectory() as td:
    t = pathlib.Path(td)
    acts, _ = pe.plan_screen({"screen": {"lock_after_seconds": 240}}, pe.Context(paths=op.Paths(t), org="Test Org", serial=1))
    hypr_body = acts[1].content
    assert "timeout = 240" in hypr_body, hypr_body
    assert "pidof hyprlock || hyprlock" in hypr_body, hypr_body
    assert "loginctl lock-session" not in hypr_body, hypr_body

    loader = importlib.machinery.SourceFileLoader("obuntu_idle_lock_sh_test", str(idle_lock_path))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    mod = importlib.util.module_from_spec(spec)
    loader.exec_module(mod)

    managed = t / "managed.conf"
    managed.write_text(hypr_body)
    default = t / "default.conf"
    default.write_text(f"source = {managed}\n")
    user = t / "user.conf"
    rt = t / "rt"
    rt.mkdir()

    user.write_text("listener {\n    timeout = 999\n}\n")
    eff = mod.effective_config(user, managed, default, rt)
    assert eff != user, "edited user config without managed include must be wrapped"
    txt = eff.read_text()
    assert f"source = {user}" in txt and f"source = {managed}" in txt, txt

    user.write_text(f"source = {default}\n")
    assert mod.effective_config(user, managed, default, rt) == user, "config sourcing default needs no wrapper"
PY
(( rc )) || echo "hypridle sources ok"
exit $rc
