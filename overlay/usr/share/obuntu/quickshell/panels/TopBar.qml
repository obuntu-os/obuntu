import Quickshell
import Quickshell.Wayland
import Quickshell.Hyprland
import Quickshell.Io
import QtQuick
import QtQuick.Layouts
import qs.controls
import qs.theme
import "BatteryHelper.js" as BatteryHelper

// Razor-thin 24px flush edge-to-edge Obuntu top bar
// Zero pill boxes, pure monochrome Nerd Font glyphs, silent-until-needed status dots
PanelWindow {
    id: bar
    required property var theme
    required property var diagState
    required property var monState
    property var trivyState: ({})
    property var panel: null
    property var barPanel: null          // Top bar settings (BarPanel.qml)
    property var notifyPanel: null       // Notification history (NotifyCenter.qml)

    // Open a drop-down panel; fall back to the old command if the panel isn't loaded
    // `from` is the clicked bar item, so the panel drops down right under it
    function openPanel(name, fallback, from) {
        if (!bar.panel) { bar.runCmd(fallback); return; }
        const x = from ? from.mapToItem(null, from.width / 2, 0).x : -1;
        bar.panel.toggle(name, bar.screen, x);
    }
    property var pilotState: ({ active: false, status: "idle", step: 0, max_steps: 0 })

    anchors {
        top: true
        left: true
        right: true
    }
    // Auto-hide (Top Bar settings): only a thin strip stays at the top edge;
    // touching it (or having one of the bar's panels open) brings the bar back.
    readonly property bool autohide: bar.cfg.autohide === true
    property bool hovering: false
    readonly property bool shown: !autohide || hovering || kbActive || (bar.panel && bar.panel.section !== "")
    margins.top: Theme.isGlass && shown ? 6 : 0
    margins.left: Theme.isGlass && shown ? 10 : 0
    margins.right: Theme.isGlass && shown ? 10 : 0
    implicitHeight: shown ? (Theme.isGlass ? 28 : 24) : 2
    exclusiveZone: autohide ? 0 : (Theme.isGlass ? 34 : 24)
    color: (shown && !Theme.isGlass) ? Theme.barBg : "transparent"
    surfaceFormat.opaque: false        // a bar that starts solid could otherwise never turn to glass
    // Floating sculpted liquid-glass capsule (strictly for glass themes; solid themes keep the 24px flush strip)
    Rectangle {
        visible: Theme.isGlass && bar.shown
        anchors.fill: parent
        radius: height / 2
        color: Theme.barBg
        border.width: 1
        border.color: Theme.panelBorder
        GlassRim {}
    }
    visible: bar.cfg.visible !== false
    MouseArea {
        id: edgeHover
        anchors.fill: parent
        hoverEnabled: true
        acceptedButtons: Qt.NoButton
        z: -1
        onContainsMouseChanged: {
            if (containsMouse) { barHideDelay.stop(); bar.hovering = true; }
            else barHideDelay.restart();
        }
    }
    Timer {
        id: barHideDelay
        interval: 700
        onTriggered: bar.hovering = edgeHover.containsMouse
    }

    // Bar settings: ~/.config/obuntu/bar.json (obuntu-bar / right-click the bar), reloaded live
    readonly property var cfgDefaults: ({ visible: true, autohide: false, clock: "24h", seconds: false, date: "long", battery_pct: true, world_tz: "", world_label: "", notifications: true })
    property var cfg: bar.cfgDefaults
    FileView {
        path: Quickshell.env("HOME") + "/.config/obuntu/bar.json"
        printErrors: false   // optional file: a missing one is normal, not log spam
        watchChanges: true
        onFileChanged: reload()
        onLoaded: {
            try {
                const j = JSON.parse(text());
                if (j && typeof j === "object") bar.cfg = Object.assign({}, bar.cfgDefaults, j);
            } catch (e) {}
        }
        onLoadFailed: bar.cfg = bar.cfgDefaults
    }
    readonly property string timeFmt: (bar.cfg.clock === "12h" ? "h:mm" : "HH:mm") + (bar.cfg.seconds ? ":ss" : "") + (bar.cfg.clock === "12h" ? " AP" : "")
    readonly property string dateFmt: bar.cfg.date === "off" ? "" : (bar.cfg.date === "short" ? "ddd d" : "ddd dd MMM")
    function fmtClock() {
        const now = new Date();
        return (bar.dateFmt !== "" ? Qt.formatDateTime(now, bar.dateFmt) + "  " : "") + Qt.formatDateTime(now, bar.timeFmt);
    }
    onTimeFmtChanged: bar.clockText = bar.fmtClock()
    onDateFmtChanged: bar.clockText = bar.fmtClock()

    // World clock: UTC offset of the second zone, refreshed every 15 min (DST changes)
    property int worldOffsetMin: 0
    property bool worldReady: false
    property string worldText: ""
    readonly property string worldTz: (bar.cfg.world_tz || "").toString()
    readonly property string worldLabel: bar.cfg.world_label ? bar.cfg.world_label : bar.worldTz.split("/").pop().replace(/_/g, " ")
    onWorldTzChanged: { bar.worldReady = false; bar.worldText = ""; bar.fetchWorldOffset(); }
    function fetchWorldOffset() {
        if (bar.worldTz === "" || worldProc.running) return;
        worldProc.command = ["env", "TZ=" + bar.worldTz, "date", "+%z"];
        worldProc.running = true;
    }
    Process {
        id: worldProc
        stdout: StdioCollector {
            onStreamFinished: {
                const m = this.text.trim().match(/^([+-])(\d\d)(\d\d)$/);
                if (m) {
                    bar.worldOffsetMin = (m[1] === "-" ? -1 : 1) * (parseInt(m[2]) * 60 + parseInt(m[3]));
                    bar.worldReady = true;
                    bar.updateWorld();
                }
            }
        }
    }
    Timer { interval: 900000; repeat: true; running: bar.worldTz !== ""; onTriggered: bar.fetchWorldOffset() }
    function updateWorld() {
        if (bar.worldTz === "" || !bar.worldReady) { bar.worldText = ""; return; }
        const now = new Date();
        // Shift so the *local* getters show the zone's wall time, then format normally
        const shifted = new Date(now.getTime() + (bar.worldOffsetMin + now.getTimezoneOffset()) * 60000);
        bar.worldText = Qt.formatDateTime(shifted, bar.cfg.clock === "12h" ? "h:mm AP" : "HH:mm");
    }

    // Clock ticks every second (cheap); status poll stays at 5 s
    Timer {
        interval: 1000
        running: bar.visible
        repeat: true
        triggeredOnStart: true
        onTriggered: { bar.clockText = bar.fmtClock(); bar.updateWorld(); }
    }

    property string clockText: Qt.formatDateTime(new Date(), "ddd dd MMM  HH:mm")
    property string netText: ""
    property string volText: ""
    property string batText: ""
    property int batPct: -1
    property string batStatus: ""
    property int batWarnTier: 100
    property bool dictateActive: false
    // Obuntu Voice hands-free listening ($XDG_RUNTIME_DIR/obuntu/voice-listen.json, lib/obuntu/voice/listen.py)
    property var voiceListen: ({ on: false, listening: false, paused: "" })
    FileView {
        id: voiceListenFile
        path: (Quickshell.env("XDG_RUNTIME_DIR") || "/tmp") + "/obuntu/voice-listen.json"
        printErrors: false   // optional file: a missing one is normal, not log spam
        watchChanges: true
        onFileChanged: reload()
        onLoaded: { try { const j = JSON.parse(text()); if (j) bar.voiceListen = j; } catch (e) {} }
        onLoadFailed: bar.voiceListen = ({ on: false, listening: false, paused: "" })
    }
    // the file appears when hands-free starts: look again now and then
    Timer { interval: 10000; repeat: true; running: !bar.voiceListen.on; onTriggered: voiceListenFile.reload() }
    // The phone that sees this screen right now, or null (companion/view.py writes the file and removes it at the end)
    property var phoneView: null
    FileView {
        id: phoneViewFile
        path: (Quickshell.env("XDG_RUNTIME_DIR") || "/tmp") + "/obuntu/phone/view.json"
        printErrors: false
        watchChanges: true
        onFileChanged: reload()
        onLoaded: { try { const j = JSON.parse(text()); bar.phoneView = j && j.name ? j : null; } catch (e) {} }
        onLoadFailed: bar.phoneView = null
    }
    Timer { interval: 1500; repeat: true; running: true; onTriggered: phoneViewFile.reload() }   // it appears and disappears
    property bool aiLive: false

    // AI quota: tightest subscription window (obuntu-ai-usage bar --json; cached, ~0.1 s)
    property var aiLimits: ({ show: false })
    Process {
        id: aiLimitsProc
        command: ["obuntu-ai-usage", "bar", "--json"]
        stdout: StdioCollector { onStreamFinished: { try { bar.aiLimits = JSON.parse(this.text.trim()) || ({ show: false }); } catch (e) {} } }
    }
    Timer { interval: 15000; repeat: true; running: true; triggeredOnStart: true; onTriggered: if (!aiLimitsProc.running) aiLimitsProc.running = true }
    // Open the AI Hub on its Usage tab
    function openAiUsage() {
        bar.runCmd("printf '{\"tab\": \"usage\", \"ts\": %s}\\n' \"$(date +%s)\" > /tmp/obuntu-qs-ai-hub.trigger");
    }
    property string awakeLabel: ""
    property string tsState: ""          // "" = not installed, else Running / Stopped / NeedsLogin ...
    property bool vpnUp: false            // a VPN or WireGuard connection is up (green dot + "VPN")
    // Live CPU / memory / every GPU (NVIDIA, AMD, Intel) every 3 s; obuntu-monitor (1 min) is only the fallback
    property var live: ({})
    Process {
        id: liveProc
        command: ["python3", "/usr/local/lib/obuntu/system/barstat.py", "3"]
        running: true
        stdout: SplitParser { onRead: line => { try { bar.live = JSON.parse(line); } catch (e) {} } }
        onExited: liveRestart.start()
    }
    Timer { id: liveRestart; interval: 10000; onTriggered: liveProc.running = true }
    readonly property int cpuPct: bar.live.cpu !== undefined ? bar.live.cpu
        : Math.round((bar.monState.system && bar.monState.system.cpu_load_pct) || 0)
    // Busiest awake GPU; -1 = none to show (no GPU found, or the only ones are asleep)
    readonly property var gpuList: (bar.live.gpus || []).filter(g => !g.asleep && g.util !== null && g.util !== undefined)
    readonly property int gpuPct: gpuList.length ? Math.max(...gpuList.map(g => g.util)) : -1

    readonly property string pilotStatus: (bar.pilotState && bar.pilotState.status) ? bar.pilotState.status : "idle"
    readonly property int pilotStep: (bar.pilotState && bar.pilotState.step) ? bar.pilotState.step : 0
    readonly property int pilotMaxSteps: (bar.pilotState && bar.pilotState.max_steps) ? bar.pilotState.max_steps : 0
    readonly property bool pilotActive: !!(bar.pilotState && bar.pilotState.active) && (pilotStatus === "active" || pilotStatus === "guide" || pilotStatus === "paused" || pilotStatus === "confirm")

    readonly property int aiCount: (bar.monState.ai && bar.monState.ai.active_count) ? bar.monState.ai.active_count : 0
    readonly property int trivyCritHigh: ((bar.trivyState && bar.trivyState.critical) || 0) + ((bar.trivyState && bar.trivyState.high) || 0)
    // Security updates install by themselves every 4 hours: waiting ones are only worth showing when automatic updates are
    // off. A restart that updates need is always shown. Both open the Security Center.
    readonly property bool autoUpdates: !!(bar.diagState.checks && bar.diagState.checks.some(c => c.id === "CE-02" && c.pass))
    readonly property int secWaiting: bar.autoUpdates ? 0 : (bar.diagState.pending_security || 0)
    readonly property bool needsRestart: !!bar.diagState.reboot_required
    readonly property bool secAlert: bar.secWaiting > 0 || bar.needsRestart
    readonly property bool hasAlert: (bar.monState.status && bar.monState.status !== "OK") || bar.secAlert
    readonly property int ramPct: bar.live.mem !== undefined ? bar.live.mem
        : Math.round((bar.monState.memory && bar.monState.memory.used_pct) || 0)

    // Security alerts open the Security Center (what needs you, the fix and what it changes); other alerts the panel
    function openSecurity(it) {
        if (bar.secAlert) Quickshell.execDetached(["obuntu-security", "center", "open", "overview"]);
        else bar.openPanel("security", "obuntu-security", it);
    }

    function updateBattery(pctVal, statusVal) {
        const raw = (pctVal === undefined || pctVal === null) ? "" : String(pctVal).trim();
        const parsed = /^\d+$/.test(raw) ? parseInt(raw, 10) : -1;
        bar.batPct = (parsed >= 0 && parsed <= 100) ? parsed : -1;
        bar.batStatus = (statusVal === undefined || statusVal === null) ? "" : String(statusVal).trim();
        bar.batText = bar.batPct >= 0 ? (bar.batPct + "%") : "";
        const w = BatteryHelper.nextWarning(bar.batPct, bar.batStatus, bar.batWarnTier);
        bar.batWarnTier = w.newLastTier;
        if (w.tier > 0) {
            Quickshell.execDetached([
                "notify-send",
                "-a", "Obuntu",
                "-i", "battery-caution",
                "-u", w.urgency,
                "-h", "string:x-canonical-private-synchronous:obuntu-battery-low",
                w.title,
                w.body
            ]);
        }
        return w;
    }

    function batteryDebugState() {
        return {
            pct: bar.batPct,
            status: bar.batStatus,
            state: batChip.state,
            fillWidth: batChip.fillWidth,
            warnTier: bar.batWarnTier
        };
    }

    Timer {
        interval: 5000
        running: bar.visible
        repeat: true
        triggeredOnStart: true
        onTriggered: if (!statusProc.running) statusProc.running = true
    }

    // Keep low-battery monitoring alive when the top bar is hidden (zero extra daemons)
    Timer {
        id: batHiddenTimer
        interval: 15000
        running: !bar.visible
        repeat: true
        triggeredOnStart: true
        onTriggered: if (!batMonitorProc.running) batMonitorProc.running = true
    }

    Process {
        id: batMonitorProc
        command: ["bash", "-lc", "bat=$(cat /sys/class/power_supply/BAT*/capacity 2>/dev/null | head -n1); bat_st=$(cat /sys/class/power_supply/BAT*/status 2>/dev/null | head -n1); printf '%s|%s' \"${bat:-}\" \"${bat_st:-}\""]
        stdout: SplitParser {
            onRead: data => {
                const parts = data.trim().split("|");
                bar.updateBattery(parts[0] || "", parts.length > 1 ? parts[1] : "");
            }
        }
    }

    Process {
        id: statusProc
        command: ["bash", "-lc", "
            command -v obuntu-awake >/dev/null 2>&1 && obuntu-awake sync >/dev/null 2>&1 || true;
            vol=$(wpctl get-volume @DEFAULT_AUDIO_SINK@ 2>/dev/null | awk '{if($3==\"[MUTED]\") print \"MUTE\"; else printf \"%d%%\", $2*100}');
            net=$(nmcli -t -f ACTIVE,SSID dev wifi 2>/dev/null | awk -F: '$1==\"yes\"{print $2; exit}'); [ -z \"$net\" ] && nmcli -t -f TYPE,STATE dev 2>/dev/null | grep -q '^ethernet:connected' && net=Wired;
            bat=$(cat /sys/class/power_supply/BAT*/capacity 2>/dev/null | head -n1);
            bat_st=$(cat /sys/class/power_supply/BAT*/status 2>/dev/null | head -n1);
            dic=$( (test -f /tmp/obuntu-dictate.pid || test -f /tmp/obuntu-dictate-capture.pid || grep -qs 'state.: .listening' \"${XDG_RUNTIME_DIR:-/tmp}/obuntu/dictate-hud.json\") && echo 1 || echo 0);
            ail=$(test -f /tmp/obuntu-ai-active.json && echo 1 || echo 0);
            awk_lbl=$(cat /tmp/obuntu-awake.active 2>/dev/null | head -n1);
            ts=; command -v tailscale >/dev/null 2>&1 && { ts=$(timeout 2 tailscale status --json --peers=false 2>/dev/null | jq -r '.BackendState // empty' 2>/dev/null); ts=${ts:-Stopped}; };
            vpn=$(nmcli -t -f TYPE,STATE connection show --active 2>/dev/null | grep -cE '^(vpn|wireguard):activated');
            printf '%s|%s|%s|%s|%s|%s|%s|%s|%s' \"${vol:-}\" \"${net:-}\" \"${bat:-}\" \"$dic\" \"$ail\" \"${awk_lbl:-}\" \"${ts:-}\" \"${vpn:-0}\" \"${bat_st:-}\"
        "]
        stdout: SplitParser {
            onRead: data => {
                const parts = data.trim().split("|");
                if (parts.length >= 6) {
                    bar.volText = parts[0];
                    bar.netText = parts[1];
                    bar.updateBattery(parts[2], parts.length > 8 ? parts[8] : "");
                    bar.dictateActive = parts[3] === "1";
                    bar.aiLive = parts[4] === "1";
                    bar.awakeLabel = parts[5] || "";
                    bar.tsState = parts[6] || "";
                    bar.vpnUp = (parseInt(parts[7]) || 0) > 0;
                }
            }
        }
    }

    // How many pixels the right side reaches past the space beside a centred clock (0 = it fits)
    readonly property int crowding: Math.max(0, Math.round(rightRow.width + 26 - (bar.width - centerClock.width) / 2))

    function runCmd(cmd) {
        Quickshell.execDetached(["bash", "-lc", cmd]);
    }

    // ---- Keyboard access ----------------------------------------------
    // `qs -p /usr/share/obuntu/quickshell/shell.qml ipc call shell bar` (shell.qml) focuses this bar on the focused monitor:
    // Tab/Left/Right/Home/End move between items, Enter/Space click, Shift+F10 or
    // the Menu key is the right-click, Escape leaves. The bar holds the keyboard
    // only in this mode and lets go after 20 s without a key.
    property bool kbActive: false
    WlrLayershell.keyboardFocus: (kbActive && !FocusGuard.locked) ? WlrKeyboardFocus.Exclusive : WlrKeyboardFocus.None
    function kbFocus() {
        if (!bar.visible) return;
        Theme.keyed();                   // reached from a key binding: show the ring
        if (bar.kbActive) {
            // Called again (or the compositor dropped the grab): ask for the keyboard
            // afresh, since re-setting the same value is a no-op for the layer shell
            bar.kbActive = false;
            kbRegrab.restart();
        } else {
            bar.kbActive = true;
        }
        kbIdle.restart();
        kbFocusTimer.restart();
    }
    function kbRelease() {
        kbRegrab.stop();
        kbFocusTimer.stop();
        kbIdle.stop();
        // Move focus off the item first: activeFocusOnTab (bound to kbActive) can't
        // be turned off while an item still has active focus
        const fi = barRow.Window.activeFocusItem;
        if (fi && fi !== barRow) barRow.forceActiveFocus();
        bar.kbActive = false;
    }
    // Keyboard mode lets go when a password prompt opens or focus moves to an app
    Connections {
        target: FocusGuard
        function onAuthOpenChanged() { if (FocusGuard.authOpen && bar.kbActive) bar.kbRelease(); }
        function onFocusEpochChanged() { if (bar.kbActive) bar.kbRelease(); }
        function onScreenLocked() { if (bar.kbActive) bar.kbRelease(); }   // the lock screen always gets the keyboard
    }
    Timer { id: kbRegrab; interval: 30; onTriggered: bar.kbActive = true }
    Timer { id: kbFocusTimer; interval: 60; onTriggered: if (bar.kbActive) logoMark.forceActiveFocus(Qt.TabFocusReason) }
    Timer { id: kbIdle; interval: 20000; onTriggered: bar.kbRelease() }
    // Enter/Space run `act`, the menu key runs `alt` (the item's right-click); both
    // get the focused item (to place drop-downs) and hand the keyboard back.
    function itemKey(ev, act, alt) {
        kbIdle.restart();
        const it = barRow.Window.activeFocusItem;
        if (Theme.isActivate(ev)) { bar.kbRelease(); act(it); ev.accepted = true; }
        else if (alt && Theme.isMenuKey(ev)) { bar.kbRelease(); alt(it); ev.accepted = true; }
    }

    // Crisp 1px bottom hairline
    Rectangle {
        anchors.left: parent.left
        anchors.right: parent.right
        anchors.bottom: parent.bottom
        height: 1
        color: bar.theme.border
    }

    // Right-click any empty part of the bar: Top bar settings. A left click on an
    // empty part closes whatever popup is open (the bar is let through popups'
    // focus grabs so its icons switch panels in one click; see FocusGuard).
    MouseArea {
        anchors.fill: parent
        acceptedButtons: Qt.LeftButton | Qt.RightButton
        onPressed: mouse => { if (mouse.button === Qt.LeftButton) FocusGuard.barPressed(bar); }
        onClicked: mouse => {
            if (mouse.button !== Qt.RightButton) return;
            if (bar.barPanel) bar.barPanel.toggle(bar.screen);
            else bar.runCmd("obuntu-bar settings");
        }
    }
    Component.onCompleted: FocusGuard.addPassWindow(bar)
    Component.onDestruction: FocusGuard.removePassWindow(bar)

    RowLayout {
        id: barRow
        anchors.fill: parent
        anchors.leftMargin: 10
        anchors.rightMargin: 10
        spacing: 12
        visible: bar.shown
        // Keys the focused item didn't use bubble up here: move along the bar or leave it
        Keys.onPressed: ev => {
            kbIdle.restart();
            const cur = barRow.Window.activeFocusItem;
            const k = ev.key;
            if (k === Qt.Key_Right && cur) cur.nextItemInFocusChain(true).forceActiveFocus(Qt.TabFocusReason);
            else if (k === Qt.Key_Left && cur) cur.nextItemInFocusChain(false).forceActiveFocus(Qt.BacktabFocusReason);
            else if (k === Qt.Key_Home) logoMark.forceActiveFocus(Qt.TabFocusReason);
            else if (k === Qt.Key_End) logoMark.nextItemInFocusChain(false).forceActiveFocus(Qt.BacktabFocusReason);
            else if (k === Qt.Key_Escape) bar.kbRelease();
            else return;
            ev.accepted = true;
        }

        // LEFT: Obuntu mark (ring + tiled window, drawn in theme colours) + dynamic Workspaces
        Canvas {
            id: logoMark
            Layout.preferredWidth: 15
            Layout.preferredHeight: 15
            property color ink: menuMa.containsMouse ? bar.theme.cyan : bar.theme.accent
            onInkChanged: requestPaint()
            onPaint: {
                const c = getContext("2d"), s = width / 64;
                c.reset();
                c.strokeStyle = ink; c.fillStyle = ink;
                c.lineWidth = 7 * s; c.lineCap = "round";
                c.beginPath();
                c.arc(30 * s, 35 * s, 15 * s, 0, 1.5 * Math.PI, false);
                c.stroke();
                c.beginPath();
                c.roundedRect(38.5 * s, 11.5 * s, 14 * s, 14 * s, 3.5 * s, 3.5 * s);
                c.fill();
            }
            activeFocusOnTab: bar.kbActive
            Keys.onPressed: ev => bar.itemKey(ev, it => bar.runCmd("obuntu-menu"), null)
            Accessible.role: Accessible.Button
            Accessible.name: "Search apps, settings and files"
            FocusRing {}
            MouseArea {
                id: menuMa
                anchors.fill: parent
                hoverEnabled: true
                cursorShape: Qt.PointingHandCursor
                onClicked: bar.runCmd("obuntu-menu")
            }
        }

        Row {
            spacing: 2
            Repeater {
                model: 10
                delegate: Item {
                    readonly property int wsId: index + 1
                    readonly property bool isFocused: Hyprland.focusedWorkspace && Hyprland.focusedWorkspace.id === wsId
                    readonly property bool isVisible: wsId <= 5 || isFocused
                    visible: isVisible
                    implicitWidth: isVisible ? 18 : 0
                    implicitHeight: 24

                    Text {
                        anchors.centerIn: parent
                        text: wsId === 10 ? "0" : wsId.toString()
                        color: isFocused ? bar.theme.fg : bar.theme.muted
                        font.family: Theme.mono
                        font.pixelSize: Theme.textSm
                        font.bold: isFocused
                    }
                    Rectangle {
                        visible: isFocused
                        anchors.left: parent.left
                        anchors.right: parent.right
                        anchors.bottom: parent.bottom
                        anchors.leftMargin: 3
                        anchors.rightMargin: 3
                        height: 2
                        color: bar.theme.accent
                    }
                    activeFocusOnTab: bar.kbActive
                    Keys.onPressed: ev => bar.itemKey(ev, it => Hyprland.dispatch("workspace " + wsId), null)
                    Accessible.role: Accessible.Button
                    Accessible.name: "Workspace " + (wsId === 10 ? 0 : wsId) + (isFocused ? ", current" : "")
                    FocusRing {}
                    MouseArea {
                        anchors.fill: parent
                        cursorShape: Qt.PointingHandCursor
                        onClicked: Hyprland.dispatch("workspace " + wsId)
                    }
                }
            }
        }

        // Focused window title + close. Moving, maximising and floating live on the
        // windows' own title bars (obuntu-titlebars); keys: Super+W/F/T, Super+drag.
        Row {
            id: activeWin
            readonly property var win: Hyprland.activeToplevel
            readonly property string winTitle: (win && win.title) ? win.title : ""
            visible: winTitle !== "" && !!(Hyprland.focusedWorkspace && Hyprland.focusedWorkspace.toplevels && Hyprland.focusedWorkspace.toplevels.values.length > 0)
            spacing: 2
            Layout.maximumWidth: 480

            Repeater {
                model: [
                    { glyph: "×",  tip: "Close  Super+W",           cmd: "killactive",     hot: "red",   size: 14 }
                ]
                delegate: Text {
                    id: ctl
                    required property var modelData
                    anchors.verticalCenter: parent.verticalCenter
                    width: 18
                    horizontalAlignment: Text.AlignHCenter
                    text: modelData.glyph
                    color: ctlMa.containsMouse ? bar.theme[modelData.hot] : bar.theme.muted
                    font.family: Theme.mono
                    font.pixelSize: modelData.size
                    font.bold: modelData.glyph === "×"
                    activeFocusOnTab: bar.kbActive
                    Keys.onPressed: ev => bar.itemKey(ev, it => Hyprland.dispatch(ctl.modelData.cmd), null)
                    Accessible.role: Accessible.Button
                    Accessible.name: "Close window"
                    FocusRing {}
                    MouseArea {
                        id: ctlMa
                        anchors.fill: parent
                        anchors.margins: -3
                        hoverEnabled: true
                        cursorShape: Qt.PointingHandCursor
                        onClicked: Hyprland.dispatch(ctl.modelData.cmd)
                    }
                    PopupWindow {
                        anchor.item: ctl
                        anchor.rect.x: ctl.width / 2 - implicitWidth / 2
                        anchor.rect.y: ctl.height + 8
                        implicitWidth: ctlTip.implicitWidth + 14
                        implicitHeight: ctlTip.implicitHeight + 8
                        visible: ctlMa.containsMouse || ctl.activeFocus
                        color: "transparent"
                        Rectangle {
                            anchors.fill: parent
                            radius: 2
                            color: bar.theme.bg
                            border.width: 1
                            border.color: bar.theme.border
                            Text { id: ctlTip; anchors.centerIn: parent; text: ctl.modelData.tip; color: bar.theme.fg; font.family: Theme.mono; font.pixelSize: Theme.textSm }
                        }
                    }
                }
            }
            Text {
                anchors.verticalCenter: parent.verticalCenter
                leftPadding: 4
                // Never wider than about a quarter of the bar, so a long title can't
                // run into the clock, status icons or buttons
                // ...and it gives way before it reaches the clock, whatever else is on the left
                width: Math.max(0, Math.min(implicitWidth, 400, bar.width * 0.25, bar.width / 2 - centerClock.width / 2 - 24 - activeWin.x - 22))
                elide: Text.ElideRight
                text: activeWin.winTitle
                color: bar.theme.muted
                font.family: Theme.mono
                font.pixelSize: Theme.textSm
                MouseArea {
                    anchors.fill: parent
                    onDoubleClicked: Hyprland.dispatch("fullscreen 1")
                }
            }
        }

        // Silent-until-active Dictation dot
        Text {
            visible: bar.dictateActive
            text: "● DICT"
            color: Theme.redText
            font.family: Theme.mono
            font.pixelSize: Theme.textSm
            font.bold: true
            activeFocusOnTab: bar.kbActive
            Keys.onPressed: ev => bar.itemKey(ev, it => bar.runCmd("obuntu-dictate capture-stop; obuntu-dictate stop"), null)
            Accessible.role: Accessible.Button
            Accessible.name: "Stop dictation"
            FocusRing {}
            MouseArea {
                anchors.fill: parent
                cursorShape: Qt.PointingHandCursor
                onClicked: bar.runCmd("obuntu-dictate capture-stop; obuntu-dictate stop")
            }
        }

        // Obuntu Voice hands-free: the microphone is open for "Hey Obuntu". Click to turn it off.
        Text {
            visible: bar.voiceListen.on === true && bar.voiceListen.listening === true
            text: "󰍬 Hey Obuntu"
            color: Theme.redText
            font.family: Theme.mono
            font.pixelSize: Theme.textSm
            font.bold: true
            activeFocusOnTab: bar.kbActive
            Keys.onPressed: ev => bar.itemKey(ev, it => bar.runCmd("obuntu-voice always-on off"), null)
            Accessible.role: Accessible.Button
            Accessible.name: "Hands-free listening on. Turn off"
            FocusRing {}
            MouseArea {
                anchors.fill: parent
                cursorShape: Qt.PointingHandCursor
                onClicked: bar.runCmd("obuntu-voice always-on off")
            }
        }

        // A phone is seeing this screen: always said, for as long as it lasts. Click: stop it.
        Text {
            id: viewItem
            readonly property var v: bar.phoneView
            visible: v !== null
            text: viewMa.containsMouse ? "󰅖 Stop" : "󰄜 " + (v ? v.name : "") + (v && v.control ? " is using this screen" : " sees this screen")
            color: Theme.redText
            font.family: Theme.mono
            font.pixelSize: Theme.textSm
            font.bold: true
            activeFocusOnTab: bar.kbActive && visible
            Keys.onPressed: ev => bar.itemKey(ev, it => bar.runCmd("obuntu-phone view stop"), null)
            Accessible.role: Accessible.Button
            Accessible.name: (v ? v.name : "A phone") + " sees this screen. Stop"
            FocusRing {}
            MouseArea {
                id: viewMa
                anchors.fill: parent
                hoverEnabled: true
                cursorShape: Qt.PointingHandCursor
                onClicked: bar.runCmd("obuntu-phone view stop")
            }
        }

        // Silent-until-active Computer Pilot indicator (stable-width wrapper prevents hover flicker / clock jump)
        Item {
            id: pilotBox
            visible: bar.pilotActive
            readonly property string baseLabel: {
                const tag = bar.pilotStatus === "guide" ? "GUIDE"
                    : (bar.pilotStatus === "confirm" ? "CONFIRM"
                    : (bar.pilotStatus === "paused" ? "PAUSED" : "PILOT"));
                return (bar.pilotStep > 0 && bar.pilotMaxSteps > 0)
                    ? ("● " + tag + " " + bar.pilotStep + "/" + bar.pilotMaxSteps)
                    : ("● " + tag);
            }
            TextMetrics {
                id: pilotBaseMetrics
                font.family: Theme.mono
                font.pixelSize: Theme.textSm
                font.bold: true
                text: pilotBox.baseLabel
            }
            TextMetrics {
                id: pilotStopMetrics
                font.family: Theme.mono
                font.pixelSize: Theme.textSm
                font.bold: true
                text: "× STOP PILOT"
            }
            Layout.preferredWidth: Math.ceil(Math.max(pilotBaseMetrics.width, pilotStopMetrics.width)) + 2
            Layout.preferredHeight: 24

            Text {
                anchors.verticalCenter: parent.verticalCenter
                anchors.left: parent.left
                text: pilotMa.containsMouse ? "× STOP PILOT" : parent.baseLabel
                color: {
                    if (pilotMa.containsMouse) return bar.theme.red;
                    if (bar.pilotStatus === "confirm" || bar.pilotStatus === "paused") return bar.theme.yellow;
                    if (bar.pilotStatus === "guide") return bar.theme.green;
                    return bar.theme.cyan;
                }
                font.family: Theme.mono
                font.pixelSize: Theme.textSm
                font.bold: true
            }
            activeFocusOnTab: bar.kbActive
            Keys.onPressed: ev => bar.itemKey(ev, it => Quickshell.execDetached(["obuntu-computer-esc", "--stop"]), null)
            Accessible.role: Accessible.Button
            Accessible.name: "Stop computer pilot, " + pilotBox.baseLabel.replace("● ", "")
            FocusRing {}
            MouseArea {
                id: pilotMa
                anchors.fill: parent
                hoverEnabled: true
                cursorShape: Qt.PointingHandCursor
                onClicked: Quickshell.execDetached(["obuntu-computer-esc", "--stop"])
            }
        }

        Item { Layout.fillWidth: true }

        // RIGHT: Minimal monochrome glyphs + silent-until-needed AI & System alert dots
        Row {
            id: rightRow
            spacing: 12
            height: 24
            Layout.preferredHeight: 24
            Layout.alignment: Qt.AlignVCenter

            // Keep-Awake (left-click: menu, right-click: manual toggle). Shown only while on; an open padlock beside it
            // means the screen won't lock. Which app it is for is in the tip, not in the bar.
            Text {
                id: awakeItem
                anchors.verticalCenter: parent.verticalCenter
                visible: bar.awakeLabel !== ""
                readonly property bool lockOff: / · lock off$/.test(bar.awakeLabel)
                readonly property string appName: {
                    const id = bar.awakeLabel.replace(/ · lock off$/, "");
                    if (id === "manual") return "";
                    const e = DesktopEntries.heuristicLookup(id);
                    return (e && e.name) ? e.name : id.split(".").pop();
                }
                readonly property string say: "Staying awake" + (appName !== "" ? " while " + appName + " is open" : "") + (lockOff ? ". The screen won't lock" : "")
                text: lockOff ? "󰅶 󰌿" : "󰅶"
                color: bar.theme.accent
                font.family: Theme.mono
                font.pixelSize: Theme.textSm
                activeFocusOnTab: bar.kbActive && visible
                Keys.onPressed: ev => bar.itemKey(ev, it => bar.runCmd("obuntu-awake menu"), it => bar.runCmd("obuntu-awake force toggle"))
                Accessible.role: Accessible.Button
                Accessible.name: say
                FocusRing {}
                MouseArea {
                    id: awakeMa
                    anchors.fill: parent
                    hoverEnabled: true
                    cursorShape: Qt.PointingHandCursor
                    acceptedButtons: Qt.LeftButton | Qt.RightButton
                    onClicked: mouse => {
                        if (mouse.button === Qt.RightButton) bar.runCmd("obuntu-awake force toggle");
                        else bar.runCmd("obuntu-awake menu");
                    }
                }
                BarTip { anchorItem: awakeItem; text: awakeItem.say; shown: awakeMa.containsMouse || awakeItem.activeFocus }
            }

            // Active AI / Local Model / Computer Pilot indicator
            // Left: Ask/@ Pilot (Super+A) · Right: AI Hub (Super+Ctrl+X) · Middle: Voice Pilot (Super+Alt+V)
            // A thin line under it appears only when an AI plan is running low; then a left click opens Usage.
            Item {
                id: aiStatusBtn
                anchors.verticalCenter: parent.verticalCenter
                readonly property bool busy: bar.aiLive || bar.aiCount > 0 || bar.pilotActive
                readonly property bool low: bar.aiLimits.show === true && (bar.aiLimits.level === "warn" || bar.aiLimits.level === "crit")
                readonly property color lowTone: bar.aiLimits.level === "crit" ? bar.theme.red : bar.theme.yellow
                readonly property string say: (busy ? Math.max(1, bar.aiCount) + " AI " + (Math.max(1, bar.aiCount) === 1 ? "task" : "tasks") + " running" : "Ask AI")
                    + (low ? ". " + (bar.aiLimits.short || "An AI plan") + ": " + (bar.aiLimits.text || "little") + " left" : "")
                function open() {
                    if (low) bar.openAiUsage();
                    else Quickshell.execDetached(["obuntu-ai", "overlay"]);
                }
                implicitWidth: aiIndRow.implicitWidth
                implicitHeight: 14
                activeFocusOnTab: bar.kbActive
                Keys.onPressed: ev => bar.itemKey(ev, it => aiStatusBtn.open(), it => Quickshell.execDetached(["obuntu-ai", "panel"]))
                Accessible.role: Accessible.Button
                Accessible.name: say
                FocusRing {}
                Rectangle {
                    visible: aiStatusBtn.low
                    anchors.horizontalCenter: parent.horizontalCenter
                    anchors.top: parent.bottom
                    anchors.topMargin: 1
                    width: Math.max(10, parent.width); height: 2; radius: 1
                    color: aiStatusBtn.lowTone
                }
                BarTip { anchorItem: aiStatusBtn; text: aiStatusBtn.say; shown: aiMa.containsMouse || aiStatusBtn.activeFocus }
                Row {
                    id: aiIndRow
                    anchors.centerIn: parent
                    spacing: 4
                    Text {
                        anchors.verticalCenter: parent.verticalCenter
                        anchors.verticalCenterOffset: 1
                        text: "✦"
                        color: aiStatusBtn.busy ? bar.theme.cyan : bar.theme.muted
                        font.family: Theme.mono
                        font.pixelSize: Theme.textSm
                        font.bold: aiStatusBtn.busy
                    }
                    Text {
                        visible: aiStatusBtn.busy
                        anchors.verticalCenter: parent.verticalCenter
                        text: String(Math.max(1, bar.aiCount))
                        color: bar.theme.cyan
                        font.family: Theme.mono
                        font.pixelSize: Theme.textSm
                        font.bold: true
                    }
                }
                MouseArea {
                    id: aiMa
                    anchors.fill: parent
                    hoverEnabled: true
                    cursorShape: Qt.PointingHandCursor
                    acceptedButtons: Qt.LeftButton | Qt.RightButton | Qt.MiddleButton
                    onClicked: mouse => {
                        if (mouse.button === Qt.RightButton) Quickshell.execDetached(["obuntu-ai", "panel"]);
                        else if (mouse.button === Qt.MiddleButton) Quickshell.execDetached(["obuntu-computer", "voice"]);
                        else aiStatusBtn.open();
                    }
                }
            }

            // Silent-until-needed Trivy CVE alert (only visible when Critical or High CVEs found)
            Text {
                anchors.verticalCenter: parent.verticalCenter
                visible: bar.trivyCritHigh > 0
                text: "󰒃 " + bar.trivyCritHigh + " CVE"
                color: ((bar.trivyState && bar.trivyState.critical) || 0) > 0 ? Theme.redText : Theme.yellowText
                font.family: Theme.mono
                font.pixelSize: Theme.textSm
                font.bold: true
                activeFocusOnTab: bar.kbActive
                Keys.onPressed: ev => bar.itemKey(ev, it => bar.runCmd("obuntu-trivy dashboard"), it => bar.runCmd("obuntu-trivy menu"))
                Accessible.role: Accessible.Button
                Accessible.name: bar.trivyCritHigh + " critical or high vulnerabilities"
                FocusRing {}
                MouseArea {
                    anchors.fill: parent
                    cursorShape: Qt.PointingHandCursor
                    acceptedButtons: Qt.LeftButton | Qt.RightButton
                    onClicked: mouse => {
                        if (mouse.button === Qt.RightButton) bar.runCmd("obuntu-trivy menu");
                        else bar.runCmd("obuntu-trivy dashboard");
                    }
                }
            }

            // Silent-until-needed Security / System Alert dot (click -> AI Triage / Security)
            Text {
                anchors.verticalCenter: parent.verticalCenter
                visible: bar.hasAlert
                text: bar.needsRestart ? "● restart"
                    : bar.secWaiting > 0 ? ("● " + bar.secWaiting + " sec")
                    : "● alert"
                color: Theme.yellowText
                font.family: Theme.mono
                font.pixelSize: Theme.textSm
                font.bold: true
                activeFocusOnTab: bar.kbActive
                Keys.onPressed: ev => bar.itemKey(ev, it => bar.openSecurity(it), null)
                Accessible.role: Accessible.Button
                Accessible.name: bar.needsRestart ? "Restart needed to finish security updates" : "Security alert, " + text.replace("● ", "")
                FocusRing {}
                MouseArea {
                    anchors.fill: parent
                    cursorShape: Qt.PointingHandCursor
                    onClicked: bar.openSecurity(parent)
                }
            }

            // Performance: one figure, the processor's, unless memory or the graphics card is what's under strain. All three
            // are in the tip and the panel. Red only when the computer is really short of something (a busy graphics card
            // is not a problem by itself).
            Text {
                id: perfItem
                anchors.verticalCenter: parent.verticalCenter
                readonly property bool memTight: bar.ramPct >= 85
                readonly property bool cpuTight: bar.cpuPct >= 90
                readonly property bool gpuBusiest: bar.gpuPct >= 80 && bar.cpuPct < 50
                readonly property string say: "Processor " + bar.cpuPct + "%" + (bar.gpuPct >= 0 ? ", graphics " + bar.gpuPct + "%" : "") + ", memory " + bar.ramPct + "%"
                text: memTight ? "󰍛 " + bar.ramPct + "%" : gpuBusiest ? "󰢮 " + bar.gpuPct + "%" : "󰻠 " + bar.cpuPct + "%"
                color: memTight || cpuTight ? Theme.redText : bar.theme.muted
                font.family: Theme.mono
                font.pixelSize: Theme.textSm
                activeFocusOnTab: bar.kbActive
                Keys.onPressed: ev => bar.itemKey(ev, it => bar.openPanel("perf", "obuntu-setup mem", it), null)
                Accessible.role: Accessible.Button
                Accessible.name: say
                FocusRing {}
                MouseArea {
                    id: perfMa
                    anchors.fill: parent
                    hoverEnabled: true
                    cursorShape: Qt.PointingHandCursor
                    onClicked: bar.openPanel("perf", "obuntu-setup mem", parent)
                }
                BarTip { anchorItem: perfItem; text: perfItem.say; shown: perfMa.containsMouse || perfItem.activeFocus }
            }

            // Sound: the icon follows the level; the number is in the tip and shows on screen when it changes. Scroll to change it.
            Text {
                id: volItem
                anchors.verticalCenter: parent.verticalCenter
                visible: bar.volText !== ""
                readonly property int level: parseInt(bar.volText) || 0
                text: bar.volText === "MUTE" ? "󰖁" : level < 34 ? "󰕿" : level < 67 ? "󰖀" : "󰕾"
                color: bar.volText === "MUTE" ? bar.theme.muted : bar.theme.fg
                font.family: Theme.mono
                font.pixelSize: Theme.textSm
                activeFocusOnTab: bar.kbActive
                Keys.onPressed: ev => bar.itemKey(ev, it => bar.openPanel("audio", "obuntu-setup audio", it), null)
                Accessible.role: Accessible.Button
                Accessible.name: "Sound, " + (bar.volText === "MUTE" ? "muted" : "volume " + bar.volText)
                FocusRing {}
                MouseArea {
                    anchors.fill: parent
                    cursorShape: Qt.PointingHandCursor
                    id: volMa
                    hoverEnabled: true
                    onClicked: bar.openPanel("audio", "obuntu-setup audio", parent)
                    onWheel: w => Quickshell.execDetached(["wpctl", "set-volume", "-l", "1.0", "@DEFAULT_AUDIO_SINK@", w.angleDelta.y > 0 ? "5%+" : "5%-"])
                }
                BarTip { anchorItem: volItem; text: bar.volText === "MUTE" ? "Sound is off" : "Volume " + bar.volText; shown: volMa.containsMouse || volItem.activeFocus }
            }

            // Progress chip: installs, downloads, VPN connects ("Installing Brave · 62%").
            // Never takes the keyboard (only the bar's own keyboard mode reaches it), so a
            // password prompt for that install always gets the keys. Click: details.
            // Success: a 4-second toast. Failure: stays red until someone looks.
            Item {
                id: taskChip
                anchors.verticalCenter: parent.verticalCenter
                readonly property var c: bar.panel ? bar.panel.chip : ({ show: false })
                readonly property bool show: !!c.show
                visible: show
                implicitWidth: show ? chipRow.implicitWidth : 0
                implicitHeight: 16
                Layout.maximumWidth: 260
                clip: true
                readonly property color tone: c.state === "failed" ? bar.theme.red : c.state === "done" ? bar.theme.green
                    : c.state === "asking" ? bar.theme.yellow : bar.theme.fg
                readonly property string label: !show ? "" : c.title
                    + (c.state === "running" && c.pct >= 0 ? " · " + Math.round(c.pct) + "%" : "")
                    + (c.queue ? "  +" + c.queue : "")
                activeFocusOnTab: bar.kbActive && show
                Keys.onPressed: ev => bar.itemKey(ev, it => taskChip.open(it), null)
                Accessible.role: Accessible.Button
                Accessible.name: label + ". Show details"
                FocusRing {}
                function open(from) {
                    if (!bar.panel) return;
                    const x = from ? from.mapToItem(null, from.width / 2, 0).x : -1;
                    bar.panel.openChip(bar.screen, x);
                }
                RowLayout {
                    id: chipRow
                    anchors.verticalCenter: parent.verticalCenter
                    spacing: 5
                    Text {
                        text: taskChip.c.state === "failed" ? "󰀦" : taskChip.c.state === "done" ? "󰄬"
                            : taskChip.c.state === "asking" ? "󰌾" : taskChip.c.kind === "vpn" ? "󰖂" : "󰇚"
                        color: taskChip.tone
                        font.family: Theme.mono; font.pixelSize: Theme.textSm
                    }
                    Text {
                        text: taskChip.label
                        color: taskChip.tone
                        font.family: Theme.mono; font.pixelSize: Theme.textSm
                        elide: Text.ElideMiddle
                        Layout.maximumWidth: Math.max(60, Math.min(200, 200 - bar.crowding))
                    }
                    // Mini bar: how far along (a slow pulse when the task doesn't say)
                    Rectangle {
                        visible: taskChip.c.state === "running"
                        implicitWidth: 34; implicitHeight: 3; radius: 2
                        color: bar.theme.border
                        Rectangle {
                            height: 3; radius: 2; color: bar.theme.accent
                            width: taskChip.c.pct >= 0 ? parent.width * taskChip.c.pct / 100 : parent.width
                            SequentialAnimation on opacity {
                                running: taskChip.visible && taskChip.c.state === "running" && taskChip.c.pct < 0 && !Theme.reduceMotion
                                loops: Animation.Infinite
                                NumberAnimation { to: 0.25; duration: Theme.pulse / 2; easing.type: Easing.InOutSine }
                                NumberAnimation { to: 1; duration: Theme.pulse / 2; easing.type: Easing.InOutSine }
                            }
                        }
                    }
                }
                MouseArea {
                    anchors.fill: parent
                    cursorShape: Qt.PointingHandCursor
                    onClicked: taskChip.open(taskChip)
                }
            }

            // Network: Wi-Fi or cable, with one dot while a VPN or Tailscale is connected. Words only when offline.
            // Opens the Network panel (Wi-Fi | VPN | Tailscale | Wired).
            Item {
                id: netChip
                anchors.verticalCenter: parent.verticalCenter
                readonly property bool wired: bar.netText === "Wired"
                readonly property bool tunnel: bar.vpnUp || bar.tsState === "Running"
                readonly property string links: (bar.vpnUp ? ", VPN on" : "") + (bar.tsState === "Running" ? ", Tailscale on" : bar.tsState !== "" ? ", Tailscale off" : "")
                readonly property string say: (bar.netText ? (wired ? "Connected by cable" : "Wi-Fi: " + bar.netText) : "Offline") + links
                // for AI agents (overlays/UiDescribe.qml): never the network's name
                readonly property string uiName: (bar.netText ? (wired ? "Connected by cable" : "Wi-Fi connected") : "Offline") + links
                implicitWidth: netRow.implicitWidth
                implicitHeight: 16
                activeFocusOnTab: bar.kbActive
                Keys.onPressed: ev => bar.itemKey(ev, it => bar.openPanel("network", "obuntu-network", it), it => bar.openPanel("tailscale", "obuntu-tailscale menu", it))
                Accessible.role: Accessible.Button
                Accessible.name: say
                FocusRing {}
                RowLayout {
                    id: netRow
                    anchors.verticalCenter: parent.verticalCenter
                    spacing: 3
                    Text {
                        text: !bar.netText ? "󰖪 Offline" : netChip.wired ? "󰈀" : "󰖩"
                        color: bar.netText ? bar.theme.fg : Theme.yellowText
                        font.family: Theme.mono
                        font.pixelSize: Theme.textSm
                    }
                    Rectangle {
                        visible: netChip.tunnel
                        implicitWidth: 5; implicitHeight: 5; radius: 2.5
                        color: bar.theme.green
                        Layout.alignment: Qt.AlignVCenter
                    }
                }
                MouseArea {
                    id: netMa
                    anchors.fill: parent
                    hoverEnabled: true
                    cursorShape: Qt.PointingHandCursor
                    acceptedButtons: Qt.LeftButton | Qt.RightButton
                    onClicked: mouse => {
                        if (mouse.button === Qt.RightButton && bar.tsState !== "") bar.openPanel("tailscale", "obuntu-tailscale menu", parent);
                        else bar.openPanel("network", "obuntu-network", parent);
                    }
                }
                BarTip { anchorItem: netChip; text: netChip.say; shown: netMa.containsMouse || netChip.activeFocus }
            }

            // Bluetooth
            Text {
                anchors.verticalCenter: parent.verticalCenter
                text: "󰂯"
                color: bar.theme.muted
                font.family: Theme.mono
                font.pixelSize: Theme.textSm
                activeFocusOnTab: bar.kbActive
                Keys.onPressed: ev => bar.itemKey(ev, it => bar.openPanel("bluetooth", "obuntu-setup bluetooth", it), null)
                Accessible.role: Accessible.Button
                Accessible.name: "Bluetooth"
                FocusRing {}
                MouseArea {
                    anchors.fill: parent
                    cursorShape: Qt.PointingHandCursor
                    onClicked: bar.openPanel("bluetooth", "obuntu-setup bluetooth", parent)
                }
            }

            // Notification history (bell; slashed while Do not disturb is on)
            Text {
                anchors.verticalCenter: parent.verticalCenter
                visible: bar.cfg.notifications !== false && bar.notifyPanel !== null
                text: (bar.notifyPanel && bar.notifyPanel.dnd) ? "󰂛" : "󰂚"
                color: bellMa.containsMouse ? bar.theme.fg : bar.theme.muted
                font.family: Theme.mono
                font.pixelSize: Theme.textSm
                activeFocusOnTab: bar.kbActive
                Keys.onPressed: ev => bar.itemKey(ev, it => bar.notifyPanel.toggle(bar.screen, it.mapToItem(null, it.width / 2, 0).x), it => bar.notifyPanel.setDnd(!bar.notifyPanel.dnd))
                Accessible.role: Accessible.Button
                Accessible.name: "Notifications" + (bar.notifyPanel && bar.notifyPanel.dnd ? ", do not disturb on" : "")
                FocusRing {}
                MouseArea {
                    id: bellMa
                    anchors.fill: parent
                    hoverEnabled: true
                    cursorShape: Qt.PointingHandCursor
                    acceptedButtons: Qt.LeftButton | Qt.RightButton
                    onClicked: mouse => {
                        if (mouse.button === Qt.RightButton) bar.notifyPanel.setDnd(!bar.notifyPanel.dnd);
                        else bar.notifyPanel.toggle(bar.screen, parent.mapToItem(null, parent.width / 2, 0).x);
                    }
                }
            }

            // Battery (only on laptops; horizontal vector shell whose fill shrinks with level)
            Item {
                id: batChip
                visible: bar.batPct >= 0
                implicitWidth: batRow.implicitWidth
                implicitHeight: Math.max(16, batRow.implicitHeight)
                anchors.verticalCenter: parent.verticalCenter
                readonly property string state: BatteryHelper.levelState(bar.batPct, bar.batStatus)
                readonly property color iconColor: state === "critical" ? bar.theme.red
                    : (state === "low" ? bar.theme.yellow
                    : (state === "charging" ? bar.theme.green : bar.theme.fg))
                readonly property color textColor: state === "critical" ? Theme.redText
                    : (state === "low" ? Theme.yellowText
                    : (state === "charging" ? Theme.greenText : bar.theme.fg))
                readonly property int fillWidth: Math.max(bar.batPct > 0 ? 1 : 0, Math.round(14 * BatteryHelper.fillRatio(bar.batPct)))
                activeFocusOnTab: bar.kbActive && visible
                Keys.onPressed: ev => bar.itemKey(ev, it => bar.openPanel("power", "obuntu-setup power", it), null)
                Accessible.role: Accessible.Button
                Accessible.name: "Battery " + bar.batPct + "%"
                    + (state === "charging" ? ", charging"
                    : (state === "critical" ? ", critical"
                    : (state === "low" ? ", low" : "")))
                FocusRing {}
                Row {
                    id: batRow
                    anchors.verticalCenter: parent.verticalCenter
                    spacing: 4
                    Row {
                        anchors.verticalCenter: parent.verticalCenter
                        spacing: 1
                        Rectangle {
                            id: batShell
                            width: 18
                            height: 10
                            radius: 2
                            border.width: 1
                            border.color: batChip.iconColor
                            color: "transparent"
                            anchors.verticalCenter: parent.verticalCenter
                            Rectangle {
                                id: batFill
                                anchors.left: parent.left
                                anchors.leftMargin: 2
                                anchors.top: parent.top
                                anchors.topMargin: 2
                                anchors.bottom: parent.bottom
                                anchors.bottomMargin: 2
                                width: batChip.fillWidth
                                radius: 1
                                color: batChip.iconColor
                            }
                        }
                        Rectangle {
                            id: batNub
                            width: 2
                            height: 4
                            radius: 1
                            color: batChip.iconColor
                            anchors.verticalCenter: parent.verticalCenter
                        }
                    }
                    Text {
                        visible: batChip.state === "charging"
                        anchors.verticalCenter: parent.verticalCenter
                        text: "󱐋"
                        color: batChip.textColor
                        font.family: Theme.mono
                        font.pixelSize: Theme.textXs
                    }
                    Text {
                        visible: bar.cfg.battery_pct !== false
                        anchors.verticalCenter: parent.verticalCenter
                        text: bar.batPct + "%"
                        color: batChip.textColor
                        font.family: Theme.mono
                        font.pixelSize: Theme.textSm
                        font.bold: batChip.state === "critical"
                    }
                }
                MouseArea {
                    anchors.fill: parent
                    anchors.margins: -3
                    cursorShape: Qt.PointingHandCursor
                    onClicked: bar.openPanel("power", "obuntu-setup power", parent)
                }
            }

            // Power glyph
            Text {
                anchors.verticalCenter: parent.verticalCenter
                text: "󰐥"
                color: pwrMa.containsMouse ? Theme.redText : bar.theme.muted
                font.family: Theme.mono
                font.pixelSize: Theme.textMd
                activeFocusOnTab: bar.kbActive
                Keys.onPressed: ev => bar.itemKey(ev, it => bar.openPanel("session", "obuntu-menu system", it), null)
                Accessible.role: Accessible.Button
                Accessible.name: "Power and session"
                FocusRing {}
                MouseArea {
                    id: pwrMa
                    anchors.fill: parent
                    hoverEnabled: true
                    cursorShape: Qt.PointingHandCursor
                    onClicked: bar.openPanel("session", "obuntu-menu system", parent)
                }
            }
        }
    }

    // CENTRE: True screen-centered crisp clock (+ optional muted world clock)
    Row {
        id: centerClock
        visible: bar.shown
        // Centred on the screen while there is room; when the right side is long it slides left, just clear of it
        anchors.verticalCenter: parent.verticalCenter
        x: Math.round(Math.min((bar.width - width) / 2, bar.width - 10 - rightRow.width - 16 - width))
        height: 24
        spacing: 8
        z: 1
        Text {
            anchors.verticalCenter: parent.verticalCenter
            visible: bar.worldText !== ""
            text: bar.worldLabel + " " + bar.worldText
            color: bar.theme.muted
            font.family: Theme.mono
            font.pixelSize: Theme.textSm
            activeFocusOnTab: bar.kbActive
            Keys.onPressed: ev => bar.itemKey(ev, it => bar.openPanel("calendar", "obuntu-quick-actions", it), null)
            Accessible.role: Accessible.Button
            Accessible.name: "World clock, " + bar.worldLabel + " " + bar.worldText
            FocusRing {}
            MouseArea {
                anchors.fill: parent
                cursorShape: Qt.PointingHandCursor
                onClicked: bar.openPanel("calendar", "obuntu-quick-actions", parent)
            }
        }
        Text {
            anchors.verticalCenter: parent.verticalCenter
            text: bar.clockText
            color: bar.theme.fg
            font.family: Theme.mono
            font.pixelSize: Theme.textSm
            font.bold: true
            activeFocusOnTab: bar.kbActive
            Keys.onPressed: ev => bar.itemKey(ev, it => bar.openPanel("calendar", "obuntu-quick-actions", it), null)
            Accessible.role: Accessible.Button
            Accessible.name: "Clock and calendar, " + bar.clockText
            FocusRing {}
            MouseArea {
                anchors.fill: parent
                cursorShape: Qt.PointingHandCursor
                onClicked: bar.openPanel("calendar", "obuntu-quick-actions", parent)
            }
        }
    }

    // Notes clicks so a panel opened with the mouse keeps its focus ring hidden
    PointerSpy {}
}
