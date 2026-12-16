#!/usr/bin/env bash
# Shared helper library for Obuntu utilities
set -euo pipefail

OBUNTU_SHARE="/usr/share/obuntu"
OBUNTU_ETC="/etc/obuntu"
OBUNTU_LIB="/usr/local/lib/obuntu"
# systemd system services (and `env -i`) run without HOME; under `set -u` the
# lines below would abort every tool that sources this file (e.g. obuntu-diag
# calling obuntu-privacy reported "obuntu-privacy unavailable").
if [[ -z "${HOME:-}" ]]; then
  HOME="$(getent passwd "$(id -u)" | cut -d: -f6)"
  export HOME="${HOME:-/root}"
fi
OBUNTU_USER_CONFIG="${XDG_CONFIG_HOME:-$HOME/.config}/obuntu"
OBUNTU_USER_STATE="${XDG_STATE_HOME:-$HOME/.local/state}/obuntu"
OBUNTU_USER_DATA="${XDG_DATA_HOME:-$HOME/.local/share}/obuntu"

# Open a Quickshell drop-down panel (audio|network|bluetooth|power|system|
# tailscale|share|voice). Returns non-zero when the shell isn't running so
# callers can fall back to their terminal/fuzzel flow.
# Without a terminal (panel buttons, menus) plain sudo can't ask for the
# password and fails. Ask graphically instead; sudo's per-session timestamp
# means one prompt covers every sudo call in the same run.
if [[ -n "${WAYLAND_DISPLAY:-}" && ( ! -t 0 || "$(readlink /proc/self/fd/0)" == /dev/tty[0-9]* ) && -x /usr/local/lib/obuntu/sh/askpass ]] && command -v zenity >/dev/null 2>&1; then
  export SUDO_ASKPASS=/usr/local/lib/obuntu/sh/askpass
  sudo() { command sudo -A "$@"; }
fi

# Run a command with live progress in the top-bar panel instead of a terminal.
# Returns non-zero when the shell isn't running so callers can fall back.
obuntu_panel_run() {
  [[ -n "${WAYLAND_DISPLAY:-}" ]] || return 1
  command -v qs >/dev/null 2>&1 || return 1
  local cfg="/usr/share/obuntu/quickshell/shell.qml"
  local user_cfg="${XDG_CONFIG_HOME:-$HOME/.config}/quickshell/obuntu/shell.qml"
  [[ -f "$user_cfg" ]] && cfg="$user_cfg"
  qs -p "$cfg" ipc call panel run "$1" "$2" >/dev/null 2>&1
}

# Same, for a sign-in (obuntu-ai-signin): the panel shows its status, sign-in link and
# device code as buttons and can send answers to it. Non-zero without the shell.
obuntu_panel_signin() {
  [[ -n "${WAYLAND_DISPLAY:-}" ]] || return 1
  command -v qs >/dev/null 2>&1 || return 1
  local cfg="/usr/share/obuntu/quickshell/shell.qml"
  local user_cfg="${XDG_CONFIG_HOME:-$HOME/.config}/quickshell/obuntu/shell.qml"
  [[ -f "$user_cfg" ]] && cfg="$user_cfg"
  qs -p "$cfg" ipc call panel signin "$1" "$2" >/dev/null 2>&1
}

# Native GUI prompts (obuntu-form); return 2 when no Obuntu shell is running.
#   v="$(obuntu_ask "Title" "Label" [default] [placeholder])" || exit 0
#   obuntu_confirm "Delete this?" "It can't be undone." "Delete" || exit 0
#   choice="$(obuntu_choose "Title" "Text" "opt1" "opt2" ...)" || exit 0
obuntu_ask() {
  local spec
  spec="$(python3 -c 'import json,sys; t,l,v,p=(sys.argv[1:]+["","",""])[:4]; print(json.dumps({"title":t,"ok":"OK","fields":[{"id":"v","type":"text","label":l,"value":v,"placeholder":p}]}))' "$@")"
  obuntu-form --get v "$spec"
}
obuntu_ask_secret() {
  local spec
  spec="$(python3 -c 'import json,sys; t,l=(sys.argv[1:]+[""])[:2]; print(json.dumps({"title":t,"icon":"󰌾","ok":"OK","fields":[{"id":"v","type":"password","label":l}]}))' "$@")"
  obuntu-form --get v "$spec"
}
obuntu_confirm() { obuntu-form --confirm "$1" "${2:-}" "${3:-OK}"; }
obuntu_info() { obuntu-form --info "$1" "${2:-}"; }
obuntu_choose() {
  local spec
  spec="$(python3 -c 'import json,sys; t,x=sys.argv[1:3]; print(json.dumps({"title":t,"text":x,"ok":"Choose","fields":[{"id":"v","type":"choice","options":sys.argv[3:]}]}))' "$@")"
  obuntu-form --get v "$spec"
}

obuntu_panel() {
  [[ -n "${WAYLAND_DISPLAY:-}" ]] || return 1
  command -v qs >/dev/null 2>&1 || return 1
  local cfg="/usr/share/obuntu/quickshell/shell.qml"
  local user_cfg="${XDG_CONFIG_HOME:-$HOME/.config}/quickshell/obuntu/shell.qml"
  [[ -f "$user_cfg" ]] && cfg="$user_cfg"
  qs -p "$cfg" ipc call panel open "$1" >/dev/null 2>&1
}

# Clipboard history lives in RAM ($XDG_RUNTIME_DIR, gone at logout/reboot).
# cliphist 0.5 has no database-path option and ignores CLIPHIST_DB_PATH; it
# keeps its database under $XDG_CACHE_HOME/cliphist, so point that at RAM.
# Opt in to history that survives reboots: touch ~/.config/obuntu/clipboard-keep-history
obuntu_cliphist_env() {
  if [[ -e "${XDG_CONFIG_HOME:-$HOME/.config}/obuntu/clipboard-keep-history" || -z "${XDG_RUNTIME_DIR:-}" ]]; then
    return 0
  fi
  export XDG_CACHE_HOME="${XDG_RUNTIME_DIR}/obuntu-clipboard"
  mkdir -p "${XDG_CACHE_HOME}" && chmod 700 "${XDG_CACHE_HOME}"
}

obuntu_profile() {
  if [[ -f "${OBUNTU_ETC}/profile" ]]; then
    # Older installers wrote "ubuntu-ceplus" for the enterprise (CE+) profile
    local p; p="$(tr -d '[:space:]' < "${OBUNTU_ETC}/profile")"
    [[ "$p" == "ubuntu-ceplus" ]] && p=enterprise
    echo "$p"
  else
    echo "enterprise"
  fi
}

obuntu_notify() {
  local title="$1"
  local body="${2:-}"
  local urgency="${3:-normal}"
  local component="${4:-${0##*/}}"
  # Obuntu Doctor keeps a quiet record of errors (this notification is already the one pop-up for it)
  if [[ "$urgency" == critical && -z "${OBUNTU_NO_ASK_AI:-}" && ! "$title" =~ [Rr]eboot|[Rr]estart ]] && command -v obuntu-doctor >/dev/null 2>&1; then
    ( obuntu-doctor record --source notification --title "$title" --body "$body" --component "$component" >/dev/null 2>&1 & )
  fi
  if command -v notify-send >/dev/null 2>&1 && [[ -n "${WAYLAND_DISPLAY:-}${DISPLAY:-}" ]]; then
    # An error (critical, not a "restart needed" notice) can be put to the AI: clicking it (the
    # "default" action) or "Ask AI" in the notification list runs `obuntu-ai explain`, which
    # shows what would be shared before anything is sent. Waits for the click in the background.
    if [[ "$urgency" == critical && -z "${OBUNTU_NO_ASK_AI:-}" && ! "$title" =~ [Rr]eboot|[Rr]estart ]] \
       && command -v obuntu-ai >/dev/null 2>&1; then
      ( act="$(timeout 900 notify-send -a "Obuntu" -u critical -A "default=Ask AI" "$title" "${body:+$body$'\n\n'}Click to ask AI what went wrong" 2>/dev/null)" || exit 0
        [[ "$act" == default ]] && obuntu-ai explain --from notification --title "$title" --body "$body" --component "$component" ) >/dev/null 2>&1 &
      disown 2>/dev/null || true
    else
      notify-send -a "Obuntu" -u "$urgency" "$title" "$body" || true
    fi
  fi
}

obuntu_term_run() {
  local title="$1"
  shift
  # A floating window in Obuntu's terminal (Ghostty; foot only if Ghostty is missing).
  # Waits for it and returns the command's exit code, like running it here would.
  if command -v obuntu-launch >/dev/null 2>&1 && [[ -n "${WAYLAND_DISPLAY:-}" ]] \
     && { command -v ghostty || command -v foot; } >/dev/null 2>&1; then
    obuntu-launch terminal --float --title "$title" --wait -- "$@"
  else
    "$@"
  fi
}

obuntu_ensure_user_dirs() {
  mkdir -p \
    "${OBUNTU_USER_CONFIG}" \
    "${OBUNTU_USER_STATE}" \
    "${OBUNTU_USER_DATA}" \
    "${XDG_CONFIG_HOME:-$HOME/.config}/hypr" \
    "${XDG_CONFIG_HOME:-$HOME/.config}/quickshell/obuntu" \
    "${XDG_CONFIG_HOME:-$HOME/.config}/foot" \
    "${XDG_CONFIG_HOME:-$HOME/.config}/waybar" \
    "${XDG_CONFIG_HOME:-$HOME/.config}/mako" \
    "${XDG_CONFIG_HOME:-$HOME/.config}/fuzzel" \
    "${XDG_CONFIG_HOME:-$HOME/.config}/btop/themes"
}
