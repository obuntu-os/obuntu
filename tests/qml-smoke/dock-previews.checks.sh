# Sourced by qml-smoke.sh (QML_SMOKE_EXTRA) after the steps ran; uses its ipc/expect helpers.
notlike() { ! like "$@"; }
like() { [[ "$1" == $2 ]]; }
st() { ipc harness dockstate | tr -d '"'; }
wins3='{"w":[{"appId":"thunar","title":"Documents","focused":true},{"appId":"thunar","title":"Downloads"},{"appId":"thunar","title":"Pictures","min":true},{"appId":"zyxqb-win","title":"Home page"}]}'
ipc harness dockwins "$wins3" >/dev/null; sleep 0.5
expect "stand-in windows reach the dock" [ "$(st | cut -d'|' -f1)" = "closed" ]

# Hover: nothing at once, the popover after ~0.4 s, one card per window, minimised ones marked
ipc harness dockhover Files >/dev/null; sleep 0.15
expect "hover: no popover yet after 150 ms" [ "$(st | cut -d'|' -f1)" = "closed" ]
sleep 0.7
expect "hover: popover opens (hover mode, Files)" like "$(st)" 'open|hover|Files|*'
expect "hover: one card per window, focused * and minimised ~ marked, thumbnails mode" like "$(st)" '*|*Documents;Downloads;~Pictures|thumbs|*'
expect "hover: a hover popover never holds the keyboard" no_kb "obuntu-dock"
expect "hover: keys are ignored (it is not a picker)" [ "$(ipc harness dockkey Down | tr -d '"')" = false ]
# Pointer leaves: closes after the grace delay, not before
ipc harness dockleave Files >/dev/null; sleep 0.15
expect "leave: still open during the grace delay" like "$(st)" 'open*'
sleep 0.6
expect "leave: closed after the grace delay" [ "$(st | cut -d'|' -f1)" = "closed" ]
# Back onto the icon during the grace delay keeps it
ipc harness dockhover Files >/dev/null; sleep 0.8
ipc harness dockleave Files >/dev/null; sleep 0.15; ipc harness dockhover Files >/dev/null; sleep 0.6
expect "re-entering within the grace delay keeps the popover" like "$(st)" 'open*'
# A single-window app: hover shows its one card; click focuses it, no picker
ipc harness dockhover "Zyxqb Win App" >/dev/null; sleep 0.2
expect "hover another app switches at once" like "$(st)" 'open|hover|Zyxqb Win App|*'
ipc harness dockclick "Zyxqb Win App" >/dev/null; sleep 0.3
expect "click on a one-window app focuses it and closes the popover" like "$(st)" 'closed*activate Home page*'

# Several windows: first click opens the picker, with the focused window selected
ipc harness dockclick Files >/dev/null; sleep 0.5
expect "click on a multi-window app opens the picker (focused window selected)" like "$(st)" 'open|picker|Files|0|*'
ipc harness dockkey Down >/dev/null
expect "picker: Down moves the selection" like "$(st)" 'open|picker|Files|1|*'
ipc harness dockkey Down >/dev/null; ipc harness dockkey Down >/dev/null
expect "picker: selection wraps" like "$(st)" 'open|picker|Files|0|*'
ipc harness dockkey End >/dev/null
expect "picker: End selects the last window" like "$(st)" 'open|picker|Files|2|*'
ipc harness dockkey Left >/dev/null
ipc harness dockkey Enter >/dev/null; sleep 0.3
expect "picker: Enter focuses the selected window and closes" like "$(st)" 'closed*activate Downloads*'

# Esc closes without doing anything
ipc harness dockwins "$wins3" >/dev/null; sleep 0.3
ipc harness dockclick Files >/dev/null; sleep 0.5
ipc harness dockkey Esc >/dev/null; sleep 0.3
expect "picker: Esc closes without focusing anything" like "$(st)" 'closed*|'

# Second click on the icon cycles instead of reopening
ipc harness dockclick Files >/dev/null; sleep 0.5
ipc harness dockclick Files >/dev/null; sleep 0.3
expect "second click on the icon cycles to the next window and closes the picker" like "$(st)" 'closed*activate Downloads*'
ipc harness dockslot 3 >/dev/null; sleep 0.3
expect "Super+Alt+number cycles that app's windows (never opens the picker)" like "$(st)" 'closed*activate Downloads;activate Documents*'

# Close ×: only that window; the last window going away closes the popover
ipc harness dockwins "$wins3" >/dev/null; sleep 0.3
ipc harness dockclick Files >/dev/null; sleep 0.5
ipc harness dockkey Down >/dev/null; ipc harness dockkey Delete >/dev/null; sleep 0.4
expect "close: Delete closes just the selected window (Downloads), others stay" like "$(st)" 'open|picker|Files|*|*Documents;~Pictures|*close Downloads'
ipc harness dockwins '{"w":[{"appId":"thunar","title":"Documents"},{"appId":"thunar","title":"Pictures"}]}' >/dev/null; sleep 0.4
ipc harness dockwins '{"w":[{"appId":"thunar","title":"Documents"}]}' >/dev/null; sleep 0.4
expect "an app down to one window still shows its card" like "$(st)" '*|Documents|*'
ipc harness dockwins '{"w":[{"appId":"zyxqb-win","title":"Home page"}]}' >/dev/null; sleep 0.5
expect "the popover closes when the app's last window is gone" [ "$(st | cut -d'|' -f1)" = "closed" ]

# Minimised windows are shown dimmed and a click restores them
ipc harness dockwins '{"w":[{"appId":"thunar","title":"Documents","focused":true},{"appId":"thunar","title":"Music","min":true}]}' >/dev/null; sleep 0.3
ipc harness dockclick Files >/dev/null; sleep 0.5
ipc harness dockkey Right >/dev/null; ipc harness dockkey Enter >/dev/null; sleep 0.3
expect "minimised: choosing a minimised window restores it" like "$(st)" 'closed*restore Music*'
expect "minimised: and it is no longer marked minimised" notlike "$(st)" '*~Music*'
ipc harness dockwins '{"w":[{"appId":"thunar","title":"Documents"}]}' >/dev/null; sleep 0.3
ipc harness dockclick Files >/dev/null; sleep 0.3
ipc harness dockwins '{"w":[{"appId":"thunar","title":"A","min":true},{"appId":"thunar","title":"B","min":true}]}' >/dev/null; sleep 0.3
ipc harness dockhover Files >/dev/null; sleep 0.8
expect "minimised windows are listed (marked ~) in the popover" like "$(st)" '*~A;~B*'
ipc harness dockleave Files >/dev/null; sleep 0.8

# Sensitive windows are flagged for blurring (by app, by title, or marked by the caller)
ipc harness dockwins '{"w":[{"appId":"keepassxc","title":"Database"},{"appId":"thunar","title":"Enter Password"},{"appId":"thunar","title":"Notes"}]}' >/dev/null; sleep 0.3
ipc harness dockhover Files >/dev/null; sleep 0.9
expect "a password prompt window is blurred, an ordinary one is not" like "$(st)" '*#Enter Password;Notes*'
ipc harness dockleave Files >/dev/null; sleep 0.8
ipc harness dockwins '{"w":[{"appId":"keepassxc","title":"Database"},{"appId":"keepassxc","title":"Other"}]}' >/dev/null; sleep 0.5
ipc harness dockhover Database >/dev/null 2>&1; sleep 0.9
expect "a password manager's windows are blurred" like "$(st)" '*#Database;#Other*'
ipc harness dockleave Database >/dev/null 2>&1; sleep 0.8

# Window previews: Off = titles only (no thumbnails, no capture), same flow
ipc harness dockset previews off >/dev/null
ipc harness dockwins "$wins3" >/dev/null; sleep 0.3
ipc harness dockhover Files >/dev/null; sleep 0.9
expect "previews Off: the popover lists titles only" like "$(st)" 'open|hover|Files|*|titles|*'
ipc harness dockkey Esc >/dev/null; ipc harness dockleave Files >/dev/null; sleep 0.8
ipc harness dockset previews on >/dev/null

# Without screen capture the cards fall back to icon + title: the stand-in windows cannot
# be captured, so every card above already rendered that way (hasContent stays false)
expect "no capture without a real window (stand-ins show icon + title, nothing is recorded)" [ ! -e "$T/home/.cache" ] || ! find "$T/home" -name '*.png' | grep -q .

# Middle click asks for a new window (the app's own action) and leaves no popover behind
ipc harness dockwins '{"w":[{"appId":"zyxqb-win","title":"Home page"}]}' >/dev/null; sleep 0.3
ipc harness dockhover "Zyxqb Win App" >/dev/null; sleep 0.7
ipc harness dockmiddle "Zyxqb Win App" >/dev/null; sleep 0.3
expect "middle click closes the popover (and runs the app's New window action)" like "$(st)" 'closed*'

# Regression: sliding from an unpinned app to Browser/Terminal repositions the popover anchor,
# matches appIds case-insensitively, and hovering an unrunning pin closes the stale popover.
ipc harness dockset sysBrowser zen.desktop >/dev/null; sleep 0.2
ipc harness dockwins '{"w":[{"appId":"COM.MITCHELLH.GHOSTTY","title":"Shell"},{"appId":"Zen","title":"Docs"},{"appId":"zyxqb-win","title":"Chat"}]}' >/dev/null; sleep 0.4
ipc harness dockhover "Zyxqb Win App" >/dev/null; sleep 0.7
ax_other="$(ipc harness dockanchorx | tr -d '"')"
expect "hovering unpinned app opens its preview" like "$(st)" 'open|hover|Zyxqb Win App|*|Chat|*'
ipc harness dockhover Browser >/dev/null; sleep 0.25
ax_browser="$(ipc harness dockanchorx | tr -d '"')"
expect "sliding to Browser switches preview and matches case-insensitively" like "$(st)" 'open|hover|Browser|*|Docs|*'
expect "sliding to Browser moves popup anchor left of unpinned app ($ax_browser < $ax_other)" [ "$ax_browser" -lt "$ax_other" ]
ipc harness dockhover Terminal >/dev/null; sleep 0.25
ax_term="$(ipc harness dockanchorx | tr -d '"')"
expect "sliding to Terminal switches preview and matches case-insensitively" like "$(st)" 'open|hover|Terminal|*|Shell|*'
expect "sliding to Terminal moves popup anchor left of Browser ($ax_term < $ax_browser)" [ "$ax_term" -lt "$ax_browser" ]
ipc harness dockhover Setup >/dev/null; sleep 0.6
expect "hovering an unrunning pin closes the previous preview after grace delay" [ "$(st | cut -d'|' -f1)" = "closed" ]

# Regression: right-click context menu on Hyprland 0.53 (grabFocus: false, OnDemand key-catcher,
# PopupDismiss grab, autohide stability, menuReopen switching, toggle close, Escape & outside dismiss).
mst() { ipc harness dockmenustate | tr -d '"'; }
ipc harness dockset autohide on >/dev/null
ipc harness dockset hovering false >/dev/null
ipc harness dockwins "$wins3" >/dev/null; sleep 0.3
expect "menu: closed initially and autohide dock is hidden without hover" like "$(mst)" 'closed|-|nograb|hidden|*'

# Pinned app (not running): opens with grabFocus=false, keeps autohide dock shown even with hovering=false
ipc harness dockmenu Monitor >/dev/null; sleep 0.25
ipc harness dockset hovering false >/dev/null
expect "menu: pinned app opens with grabFocus=false and keeps autohide dock shown" like "$(mst)" 'open|Monitor|nograb|shown|*|*+ Open;- Unpin from dock'
expect "menu: mouse-opened menu activates OnDemand key-catcher" has_kb "obuntu-dock-menu"
mh_pin="$(mst | cut -d'|' -f5)"
expect "menu: pinned app menu has laid-out implicitHeight ($mh_pin > 50)" [ "$mh_pin" -gt 50 ]
mx_mon="$(ipc harness dockmenuanchorx | tr -d '"')"

# Switch to a running pinned app via menuReopen: updates items, height, and anchorX
ipc harness dockmenu Files >/dev/null; sleep 0.25
ipc harness dockset hovering false >/dev/null
expect "menu: switching to running app shows windows, New window, Minimise, Unpin and Close" like "$(mst)" 'open|Files|nograb|shown|*|*Documents;*Downloads;*Pictures;+ New window;*Minimise all;- Unpin from dock;*Close all 3 windows'
mh_run="$(mst | cut -d'|' -f5)"
expect "menu: running app menu is taller than unrunning pin ($mh_run > $mh_pin)" [ "$mh_run" -gt "$mh_pin" ]
mx_files="$(ipc harness dockmenuanchorx | tr -d '"')"
expect "menu: switching from Monitor to Files moves anchor left ($mx_files < $mx_mon)" [ "$mx_files" -lt "$mx_mon" ]

# Switch to an unpinned running app: shows Pin to dock + Close and moves anchor right
ipc harness dockmenu "Zyxqb Win App" >/dev/null; sleep 0.25
ipc harness dockset hovering false >/dev/null
expect "menu: unpinned running app offers Pin to dock and Close" like "$(mst)" 'open|Zyxqb Win App|nograb|shown|*|*Home page;+ New window;*Minimise;+ Pin to dock;*Close'
mx_unpin="$(ipc harness dockmenuanchorx | tr -d '"')"
expect "menu: switching to unpinned app moves anchor right ($mx_unpin > $mx_files)" [ "$mx_unpin" -gt "$mx_files" ]

# Right-clicking the same icon toggles closed and releases key-catcher
ipc harness dockmenu "Zyxqb Win App" >/dev/null; sleep 0.2
ipc harness dockset hovering false >/dev/null
expect "menu: right-clicking the same icon toggles it closed" like "$(mst)" 'closed|*|nograb|hidden|*'
expect "menu: closing releases key-catcher" no_kb "obuntu-dock-menu"

# Keyboard navigation and Escape dismiss
ipc harness dockmenu Files >/dev/null; sleep 0.25
ipc harness dockset hovering false >/dev/null
ipc harness dockmenukey Down >/dev/null
expect "menu: Down selects the first item" like "$(mst)" 'open|Files|nograb|shown|*|0|*'
ipc harness dockmenukey Up >/dev/null
expect "menu: Up wraps to the last item" like "$(mst)" 'open|Files|nograb|shown|*|6|*'
ipc harness dockmenukey Esc >/dev/null; sleep 0.2
ipc harness dockset hovering false >/dev/null
expect "menu: Escape closes the menu" like "$(mst)" 'closed|*|nograb|hidden|*'
expect "menu: Escape releases key-catcher" no_kb "obuntu-dock-menu"

# Outside dismiss via PopupDismiss (requires grab: true in mouse mode)
ipc harness dockmenu Files >/dev/null; sleep 0.25
ipc harness dockset hovering false >/dev/null
expect "menu: reopened for outside-dismiss test" like "$(mst)" 'open|Files|nograb|shown|*'
ipc harness dockmenudismiss >/dev/null; sleep 0.2
ipc harness dockset hovering false >/dev/null
expect "menu: outside dismiss closes the menu" like "$(mst)" 'closed|*|nograb|hidden|*'
expect "menu: outside dismiss releases key-catcher" no_kb "obuntu-dock-menu"

# Opening another exclusive panel closes the dock menu
ipc harness dockmenu Files >/dev/null; sleep 0.25
ipc panel open audio >/dev/null; sleep 0.4
expect "menu: opening another panel closes the dock menu" like "$(mst)" 'closed|*'
ipc panel close >/dev/null; sleep 0.2
ipc harness dockset autohide off >/dev/null

# Optional 9-dot App Grid button on Obuntu dock: visible by default, tracks appsButton, opens AppGrid
ab_on="$(ipc harness dockappsbtn | tr -d '"')"
expect "dock app grid button is enabled and visible by default: $ab_on" like "$ab_on" 'on|visible|*'
tiles_on="$(echo "$ab_on" | cut -d'|' -f3)"
apps_on="$(echo "$ab_on" | cut -d'|' -f4)"
ipc harness dockset appsButton false >/dev/null; sleep 0.2
ab_off="$(ipc harness dockappsbtn | tr -d '"')"
expect "dock app grid button hides when appsButton is false: $ab_off" like "$ab_off" 'off|hidden|*'
tiles_off="$(echo "$ab_off" | cut -d'|' -f3)"
apps_off="$(echo "$ab_off" | cut -d'|' -f4)"
expect "hiding app grid button drops tile count by 1 without affecting app slots ($tiles_off == $tiles_on - 1, $apps_off == $apps_on)" [ "$tiles_off" -eq $((tiles_on - 1)) ] && [ "$apps_off" -eq "$apps_on" ]
ipc harness dockset appsButton true >/dev/null; sleep 0.2
expect "dock app grid button reappears when appsButton is true" like "$(ipc harness dockappsbtn | tr -d '"')" 'on|visible|*'
ipc harness dockclickapps >/dev/null; sleep 0.4
expect "clicking dock app grid button opens AppGrid" like "$(ipc appgrid state | tr -d '"')" 'true|*'
ipc harness dockclickapps >/dev/null; sleep 0.3
expect "clicking dock app grid button again toggles AppGrid closed" like "$(ipc appgrid state | tr -d '"')" 'false|*'
