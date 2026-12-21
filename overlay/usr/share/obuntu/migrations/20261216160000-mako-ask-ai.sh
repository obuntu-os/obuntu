#!/usr/bin/env bash
# Ask AI on error pop-ups: ~/.config/mako/config is a copy made at first login, so older copies lack
# the right-click rules (a right-click on an error pop-up opens the AI card). Append them when missing;
# the user's own settings stay as they are.
set -euo pipefail
cfg="${XDG_CONFIG_HOME:-$HOME/.config}/mako/config"
[[ -f "$cfg" && ! -L "$cfg" ]] || exit 0
grep -q 'obuntu-notify-ctl ask-ai' "$cfg" && exit 0
cp -p "$cfg" "$cfg.bak-$(date +%Y%m%d%H%M%S)"
cat >> "$cfg" <<'EOF'

# Ask AI on an error pop-up: right-click opens the AI card (what would be shared, then Send) instead of
# just closing it. Any app's critical pop-up, or one whose title or text names a failure.
[urgency=critical]
on-button-right=exec obuntu-notify-ctl ask-ai

[summary~="[Ss]topped|[Cc]rash|[Ff]ailed|[Ff]ailure|[Ee]rror|[Ee]xception|[Tt]erminat|[Aa]borted|[Ff]atal|[Pp]anic|[Cc]ouldn.t|[Nn]ot responding"]
on-button-right=exec obuntu-notify-ctl ask-ai

[body~="[Ee]xception|[Tt]erminating|[Tt]erminated|[Cc]rash|[Ss]egmentation fault|[Aa]borted|[Ff]atal|[Pp]anic|[Ff]ailed"]
on-button-right=exec obuntu-notify-ctl ask-ai
EOF
command -v makoctl >/dev/null && makoctl reload >/dev/null 2>&1 || true
exit 0
