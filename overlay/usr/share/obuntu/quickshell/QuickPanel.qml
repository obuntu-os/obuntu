import Quickshell
import Quickshell.Wayland
import Quickshell.Io
import Quickshell.Hyprland
import Quickshell.Services.Pipewire
import Quickshell.Services.UPower
import Quickshell.Bluetooth
import QtQuick
import QtQuick.Layouts

// Drop-down control panels opened from the top bar: Sound, Wi-Fi, Bluetooth,
// Battery & power, System. Native Pipewire / BlueZ / UPower bindings and nmcli,
// so nothing opens a terminal. Click outside or press Esc to close.
//   qs ipc call panel open audio|network|bluetooth|power|system
Scope {
    id: qp
    required property var theme
    property var diagState: ({})
    property var monState: ({})

    property string section: ""
    property var targetScreen: null

    function toggle(name, scr) {
        if (section === name && targetScreen === scr) { close(); return; }
        targetScreen = scr || Quickshell.screens[0];
        section = name;
    }
    function close() { section = ""; }
    function run(cmd) { Quickshell.execDetached(["bash", "-lc", cmd]); }

    IpcHandler {
        target: "panel"
        function open(name: string): void { qp.toggle(name, Quickshell.screens[0]); }
        function close(): void { qp.close(); }
    }

    onSectionChanged: {
        confirmAction = "";
        wifiPassFor = "";
        netStatus = "";
        if (section === "network") { radioProc.running = true; savedProc.running = true; wifiProc.running = true; }
        if (section === "power") brightProc.running = true;
    }

    PwObjectTracker {
        objects: [Pipewire.defaultAudioSink, Pipewire.defaultAudioSource]
    }

    // ---------- shared building blocks ----------
    component Title: Text {
        color: qp.theme.fg
        font.family: "Inter"
        font.pixelSize: 14
        font.bold: true
        Layout.fillWidth: true
    }
    component Label: Text {
        color: qp.theme.muted
        font.family: "Inter"
        font.pixelSize: 11
        Layout.fillWidth: true
        Layout.topMargin: 6
        elide: Text.ElideRight
    }
    component Sep: Rectangle {
        Layout.fillWidth: true
        Layout.topMargin: 4
        Layout.bottomMargin: 4
        implicitHeight: 1
        color: qp.theme.border
    }
    component Btn: Item {
        id: b
        property string icon: ""
        property string label: ""
        property string detail: ""
        property bool active: false
        property color tint: qp.theme.fg
        signal clicked()
        Layout.fillWidth: true
        implicitHeight: 32
        Rectangle {
            anchors.fill: parent
            radius: 6
            color: qp.theme.surface
            visible: ma.containsMouse && !b.active
        }
        Rectangle {
            anchors.fill: parent
            radius: 6
            color: qp.theme.accent
            opacity: 0.16
            visible: b.active
        }
        RowLayout {
            anchors.fill: parent
            anchors.leftMargin: 10
            anchors.rightMargin: 10
            spacing: 10
            Text {
                visible: b.icon !== ""
                text: b.icon
                color: b.active ? qp.theme.accent : b.tint
                font.family: "JetBrains Mono"
                font.pixelSize: 14
                Layout.preferredWidth: 18
            }
            Text {
                text: b.label
                color: b.active ? qp.theme.accent : b.tint
                font.family: "Inter"
                font.pixelSize: 12
                font.bold: b.active
                elide: Text.ElideRight
                Layout.fillWidth: true
            }
            Text {
                visible: b.detail !== ""
                text: b.detail
                color: qp.theme.muted
                font.family: "JetBrains Mono"
                font.pixelSize: 10
            }
        }
        MouseArea {
            id: ma
            anchors.fill: parent
            hoverEnabled: true
            cursorShape: Qt.PointingHandCursor
            onClicked: b.clicked()
        }
    }
    component Toggle: Item {
        id: t
        property bool checked: false
        signal toggled()
        implicitWidth: 34
        implicitHeight: 18
        Rectangle {
            anchors.fill: parent
            radius: 9
            color: t.checked ? qp.theme.accent : qp.theme.surface
            border.color: qp.theme.border
            Rectangle {
                width: 14; height: 14; radius: 7
                y: 2
                x: t.checked ? parent.width - width - 2 : 2
                color: qp.theme.fg
                Behavior on x { NumberAnimation { duration: 120 } }
            }
        }
        MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: t.toggled() }
    }
    component Slider: Item {
        id: s
        property real value: 0
        signal moved(real v)
        Layout.fillWidth: true
        implicitHeight: 20
        readonly property real v: Math.max(0, Math.min(1, value))
        Rectangle {
            anchors.verticalCenter: parent.verticalCenter
            width: parent.width
            height: 6
            radius: 3
            color: qp.theme.surface
            Rectangle { width: parent.width * s.v; height: parent.height; radius: 3; color: qp.theme.accent }
        }
        Rectangle {
            width: 14; height: 14; radius: 7
            anchors.verticalCenter: parent.verticalCenter
            x: (s.width - width) * s.v
            color: qp.theme.fg
        }
        MouseArea {
            anchors.fill: parent
            cursorShape: Qt.PointingHandCursor
            function setAt(mx) { s.moved(Math.max(0, Math.min(1, mx / width))); }
            onPressed: m => setAt(m.x)
            onPositionChanged: m => { if (pressed) setAt(m.x); }
            onWheel: w => s.moved(Math.max(0, Math.min(1, s.v + (w.angleDelta.y > 0 ? 0.05 : -0.05))))
        }
    }

    // ---------- Wi-Fi via nmcli ----------
    property var wifiList: []
    property var savedNets: ({})
    property bool wifiOn: true
    property string wifiPassFor: ""
    property string netStatus: ""
    property bool netBusy: false
    property string wifiDev: "wlan0"
    Process {
        id: devProc
        running: true
        command: ["nmcli", "-t", "-f", "DEVICE,TYPE", "device"]
        stdout: StdioCollector {
            onStreamFinished: this.text.split("\n").forEach(l => { const f = l.split(":"); if (f[1] === "wifi") qp.wifiDev = f[0]; })
        }
    }

    // nmcli -t escapes ':' as '\:' inside fields
    function splitTerse(line) {
        const out = []; let cur = "";
        for (let i = 0; i < line.length; i++) {
            const c = line[i];
            if (c === "\\" && i + 1 < line.length) { cur += line[++i]; continue; }
            if (c === ":") { out.push(cur); cur = ""; continue; }
            cur += c;
        }
        out.push(cur);
        return out;
    }

    Process {
        id: radioProc
        command: ["nmcli", "radio", "wifi"]
        stdout: StdioCollector { onStreamFinished: qp.wifiOn = this.text.trim() === "enabled" }
    }
    // Saved Wi-Fi profiles keyed by SSID (profile names can differ, e.g. "netplan-wlp0s20f3-<ssid>")
    Process {
        id: savedProc
        command: ["bash", "-c", "nmcli -t -f NAME,TYPE connection show | while IFS= read -r l; do t=${l##*:}; n=${l%:*}; [ \"$t\" = 802-11-wireless ] && nmcli -g 802-11-wireless.ssid connection show \"${n//\\\\:/:}\"; done; true"]
        stdout: StdioCollector {
            onStreamFinished: {
                const m = {};
                this.text.split("\n").forEach(l => { if (l.trim() !== "") m[l.replace(/\\:/g, ":")] = true; });
                qp.savedNets = m;
            }
        }
    }
    Process {
        id: wifiProc
        command: ["nmcli", "-t", "-f", "IN-USE,SSID,SIGNAL,SECURITY", "device", "wifi", "list", "--rescan", "auto"]
        stdout: StdioCollector {
            onStreamFinished: {
                const seen = {}; const nets = [];
                this.text.trim().split("\n").forEach(l => {
                    const f = qp.splitTerse(l);
                    if (f.length < 4 || f[1] === "") return;
                    const n = { active: f[0] === "*", ssid: f[1], signal: parseInt(f[2]) || 0, secure: f[3] !== "" && f[3] !== "--" };
                    if (seen[n.ssid] !== undefined) {
                        const o = nets[seen[n.ssid]];
                        o.active = o.active || n.active;
                        o.signal = Math.max(o.signal, n.signal);
                        return;
                    }
                    seen[n.ssid] = nets.length; nets.push(n);
                });
                nets.sort((a, b) => (b.active - a.active) || (b.signal - a.signal));
                qp.wifiList = nets.slice(0, 12);
            }
        }
    }
    Process {
        id: netAction
        stdout: StdioCollector { id: netOut }
        stderr: StdioCollector { id: netErr }
        onExited: code => {
            qp.netBusy = false;
            qp.netStatus = code === 0 ? "" : (netErr.text.trim().split("\n").pop() || "Failed");
            if (code === 0) qp.wifiPassFor = "";
            radioProc.running = true; savedProc.running = true; wifiProc.running = true;
        }
    }
    function nm(args, status) {
        if (netAction.running) return;
        netStatus = status || "";
        netBusy = true;
        netAction.command = ["nmcli"].concat(args);
        netAction.running = true;
    }
    function wifiClicked(n) {
        if (n.active) nm(["device", "disconnect", wifiDev], "Disconnecting…");
        else if (savedNets[n.ssid] || !n.secure) nm(["device", "wifi", "connect", n.ssid], "Connecting to " + n.ssid + "…");
        else { wifiPassFor = n.ssid; netStatus = ""; }
    }
    Timer {
        interval: 8000
        repeat: true
        running: qp.section === "network"
        onTriggered: if (!netAction.running) wifiProc.running = true
    }

    // ---------- brightness via brightnessctl ----------
    property real brightness: -1
    Process {
        id: brightProc
        command: ["brightnessctl", "-m", "-c", "backlight"]
        stdout: StdioCollector {
            onStreamFinished: {
                const f = this.text.trim().split(",");
                qp.brightness = f.length >= 4 ? (parseInt(f[3]) || 0) / 100 : -1;
            }
        }
    }

    // ---------- system actions (two-click confirm for destructive ones) ----------
    property string confirmAction: ""
    function sysAction(key, cmd) {
        if (key === "lock" || key === "suspend" || confirmAction === key) {
            close();
            run(cmd);
        } else {
            confirmAction = key;
        }
    }

    function fmtTime(sec) {
        if (!sec || sec <= 0) return "";
        const h = Math.floor(sec / 3600), m = Math.round((sec % 3600) / 60);
        return h > 0 ? (h + " h " + m + " min") : (m + " min");
    }

    // ---------- windows ----------
    // Transparent click-catcher: clicking anywhere else closes the panel
    PanelWindow {
        visible: qp.section !== ""
        screen: qp.targetScreen
        color: "transparent"
        anchors { top: true; bottom: true; left: true; right: true }
        WlrLayershell.layer: WlrLayer.Top
        WlrLayershell.exclusionMode: ExclusionMode.Ignore
        WlrLayershell.namespace: "obuntu-panel-backdrop"
        MouseArea { anchors.fill: parent; onClicked: qp.close() }
    }

    PanelWindow {
        id: win
        visible: qp.section !== ""
        screen: qp.targetScreen
        color: "transparent"
        anchors { top: true; right: true }
        margins { top: 6; right: 8 }
        implicitWidth: 340
        implicitHeight: body.implicitHeight + 28
        WlrLayershell.layer: WlrLayer.Overlay
        WlrLayershell.namespace: "obuntu-panel"
        WlrLayershell.keyboardFocus: qp.wifiPassFor !== "" ? WlrKeyboardFocus.Exclusive : WlrKeyboardFocus.OnDemand

        Rectangle {
            anchors.fill: parent
            radius: 10
            color: qp.theme.bg
            border.color: qp.theme.border
            border.width: 1
            focus: true
            Keys.onEscapePressed: qp.close()

            ColumnLayout {
                id: body
                anchors.left: parent.left
                anchors.right: parent.right
                anchors.top: parent.top
                anchors.margins: 14
                spacing: 2

                // ===== Sound =====
                ColumnLayout {
                    visible: qp.section === "audio"
                    Layout.fillWidth: true
                    spacing: 4
                    readonly property var sink: Pipewire.defaultAudioSink
                    readonly property var source: Pipewire.defaultAudioSource
                    Title { text: "Sound" }

                    Label { text: "Output" }
                    RowLayout {
                        Layout.fillWidth: true
                        spacing: 10
                        Text {
                            readonly property bool m: !!(parent.parent.sink && parent.parent.sink.audio && parent.parent.sink.audio.muted)
                            text: m ? "󰖁" : "󰕾"
                            color: m ? qp.theme.muted : qp.theme.fg
                            font.family: "JetBrains Mono"; font.pixelSize: 16
                            MouseArea {
                                anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                onClicked: { const s = parent.parent.parent.sink; if (s && s.audio) s.audio.muted = !s.audio.muted; }
                            }
                        }
                        Slider {
                            value: (parent.parent.sink && parent.parent.sink.audio) ? parent.parent.sink.audio.volume : 0
                            onMoved: v => { const s = parent.parent.sink; if (s && s.audio) { s.audio.muted = false; s.audio.volume = v; } }
                        }
                        Text {
                            text: (parent.parent.sink && parent.parent.sink.audio) ? Math.round(parent.parent.sink.audio.volume * 100) + "%" : "–"
                            color: qp.theme.muted; font.family: "JetBrains Mono"; font.pixelSize: 11
                            Layout.preferredWidth: 34
                            horizontalAlignment: Text.AlignRight
                        }
                    }
                    Repeater {
                        model: Pipewire.nodes.values.filter(n => n.isSink && !n.isStream && n.audio)
                        delegate: Btn {
                            required property var modelData
                            icon: "󰓃"
                            label: modelData.description || modelData.nickname || modelData.name
                            active: modelData === Pipewire.defaultAudioSink
                            onClicked: Pipewire.preferredDefaultAudioSink = modelData
                        }
                    }

                    Label { text: "Microphone" }
                    RowLayout {
                        Layout.fillWidth: true
                        spacing: 10
                        Text {
                            readonly property bool m: !!(parent.parent.source && parent.parent.source.audio && parent.parent.source.audio.muted)
                            text: m ? "󰍭" : "󰍬"
                            color: m ? qp.theme.red : qp.theme.fg
                            font.family: "JetBrains Mono"; font.pixelSize: 16
                            MouseArea {
                                anchors.fill: parent; cursorShape: Qt.PointingHandCursor
                                onClicked: { const s = parent.parent.parent.source; if (s && s.audio) s.audio.muted = !s.audio.muted; }
                            }
                        }
                        Slider {
                            value: (parent.parent.source && parent.parent.source.audio) ? parent.parent.source.audio.volume : 0
                            onMoved: v => { const s = parent.parent.source; if (s && s.audio) { s.audio.muted = false; s.audio.volume = v; } }
                        }
                        Text {
                            text: (parent.parent.source && parent.parent.source.audio) ? Math.round(parent.parent.source.audio.volume * 100) + "%" : "–"
                            color: qp.theme.muted; font.family: "JetBrains Mono"; font.pixelSize: 11
                            Layout.preferredWidth: 34
                            horizontalAlignment: Text.AlignRight
                        }
                    }
                    Repeater {
                        model: Pipewire.nodes.values.filter(n => !n.isSink && !n.isStream && n.audio)
                        delegate: Btn {
                            required property var modelData
                            icon: "󰍬"
                            label: modelData.description || modelData.nickname || modelData.name
                            active: modelData === Pipewire.defaultAudioSource
                            onClicked: Pipewire.preferredDefaultAudioSource = modelData
                        }
                    }
                }

                // ===== Wi-Fi =====
                ColumnLayout {
                    visible: qp.section === "network"
                    Layout.fillWidth: true
                    spacing: 4
                    RowLayout {
                        Layout.fillWidth: true
                        Title { text: "Wi-Fi" }
                        Toggle {
                            checked: qp.wifiOn
                            onToggled: qp.nm(["radio", "wifi", qp.wifiOn ? "off" : "on"], qp.wifiOn ? "Turning Wi-Fi off…" : "Turning Wi-Fi on…")
                        }
                    }
                    Label {
                        visible: qp.netStatus !== ""
                        text: qp.netStatus
                        color: qp.netBusy ? qp.theme.muted : qp.theme.red
                        wrapMode: Text.WordWrap
                        elide: Text.ElideNone
                    }
                    Label { visible: !qp.wifiOn; text: "Wi-Fi is off." }
                    Label { visible: qp.wifiOn && qp.wifiList.length === 0; text: "Scanning…" }
                    Repeater {
                        model: qp.wifiOn ? qp.wifiList : []
                        delegate: ColumnLayout {
                            required property var modelData
                            Layout.fillWidth: true
                            spacing: 2
                            Btn {
                                icon: modelData.signal >= 70 ? "󰤨" : modelData.signal >= 45 ? "󰤥" : modelData.signal >= 20 ? "󰤢" : "󰤟"
                                label: modelData.ssid
                                detail: (modelData.secure ? "󰌾 " : "") + (modelData.active ? "Connected" : (qp.savedNets[modelData.ssid] ? "Saved" : ""))
                                active: modelData.active
                                onClicked: qp.wifiClicked(modelData)
                            }
                            // Inline password entry for a new secured network
                            RowLayout {
                                visible: qp.wifiPassFor === modelData.ssid
                                Layout.fillWidth: true
                                Layout.leftMargin: 38
                                spacing: 6
                                Rectangle {
                                    Layout.fillWidth: true
                                    implicitHeight: 28
                                    radius: 6
                                    color: qp.theme.surface
                                    border.color: pw.activeFocus ? qp.theme.accent : qp.theme.border
                                    TextInput {
                                        id: pw
                                        anchors.fill: parent
                                        anchors.leftMargin: 8
                                        anchors.rightMargin: 8
                                        verticalAlignment: TextInput.AlignVCenter
                                        echoMode: TextInput.Password
                                        color: qp.theme.fg
                                        font.family: "Inter"; font.pixelSize: 12
                                        clip: true
                                        onVisibleChanged: if (visible) { text = ""; forceActiveFocus(); }
                                        Keys.onReturnPressed: go.clicked()
                                        Keys.onEscapePressed: qp.wifiPassFor = ""
                                        Text {
                                            visible: pw.text === ""
                                            anchors.verticalCenter: parent.verticalCenter
                                            text: "Password"
                                            color: qp.theme.muted
                                            font: pw.font
                                        }
                                    }
                                }
                                Btn {
                                    id: go
                                    Layout.fillWidth: false
                                    implicitWidth: 76
                                    label: "Connect"
                                    tint: qp.theme.accent
                                    onClicked: if (pw.text.length > 0) qp.nm(["device", "wifi", "connect", modelData.ssid, "password", pw.text], "Connecting to " + modelData.ssid + "…")
                                }
                            }
                        }
                    }
                    Sep {}
                    Btn { icon: "󰒓"; label: "Network settings"; tint: qp.theme.muted; onClicked: { qp.close(); qp.run("obuntu-setup network"); } }
                }

                // ===== Bluetooth =====
                ColumnLayout {
                    visible: qp.section === "bluetooth"
                    Layout.fillWidth: true
                    spacing: 4
                    readonly property var adapter: Bluetooth.defaultAdapter
                    RowLayout {
                        Layout.fillWidth: true
                        Title { text: "Bluetooth" }
                        Toggle {
                            visible: !!parent.parent.adapter
                            checked: !!(parent.parent.adapter && parent.parent.adapter.enabled)
                            onToggled: { const a = parent.parent.adapter; if (a) a.enabled = !a.enabled; }
                        }
                    }
                    Label { visible: !parent.adapter; text: "No Bluetooth adapter found." }
                    Label { visible: !!(parent.adapter && !parent.adapter.enabled); text: "Bluetooth is off." }
                    Repeater {
                        model: (parent.adapter && parent.adapter.enabled)
                            ? parent.adapter.devices.values
                                .filter(d => d.name && d.name !== d.address && (d.paired || d.connected || parent.adapter.discovering))
                                .sort((a, b) => (b.connected - a.connected) || (b.paired - a.paired))
                            : []
                        delegate: Btn {
                            required property var modelData
                            icon: modelData.connected ? "󰂱" : "󰂯"
                            label: modelData.name
                            detail: modelData.connected
                                ? ((modelData.batteryAvailable ? Math.round(modelData.battery * 100) + "%  " : "") + "Connected")
                                : (modelData.paired ? "Paired" : "Pair")
                            active: modelData.connected
                            onClicked: {
                                if (modelData.connected) modelData.disconnect();
                                else if (modelData.paired) modelData.connect();
                                else { modelData.trusted = true; modelData.pair(); }
                            }
                        }
                    }
                    Btn {
                        visible: !!(parent.adapter && parent.adapter.enabled)
                        icon: "󰂰"
                        label: (parent.adapter && parent.adapter.discovering) ? "Searching for devices…  (click to stop)" : "Search for new devices"
                        tint: qp.theme.muted
                        onClicked: { const a = parent.parent.adapter; if (a) a.discovering = !a.discovering; }
                    }
                }

                // ===== Battery & power =====
                ColumnLayout {
                    visible: qp.section === "power"
                    Layout.fillWidth: true
                    spacing: 4
                    readonly property var dev: UPower.displayDevice
                    readonly property real pct: dev ? (dev.percentage <= 1 ? dev.percentage * 100 : dev.percentage) : 0
                    Title { text: "Battery & power" }
                    RowLayout {
                        visible: !!(parent.dev && parent.dev.isLaptopBattery)
                        Layout.fillWidth: true
                        spacing: 10
                        Text {
                            text: Math.round(parent.parent.pct) + "%"
                            color: parent.parent.pct <= 15 ? qp.theme.red : qp.theme.fg
                            font.family: "Inter"; font.pixelSize: 22; font.bold: true
                        }
                        Text {
                            readonly property var d: parent.parent.dev
                            readonly property bool charging: !!d && d.state === UPowerDeviceState.Charging
                            text: !d ? "" : charging
                                ? ("Charging" + (qp.fmtTime(d.timeToFull) ? " · full in " + qp.fmtTime(d.timeToFull) : ""))
                                : (d.state === UPowerDeviceState.FullyCharged ? "Fully charged"
                                : ("On battery" + (qp.fmtTime(d.timeToEmpty) ? " · " + qp.fmtTime(d.timeToEmpty) + " left" : "")))
                            color: qp.theme.muted
                            font.family: "Inter"; font.pixelSize: 11
                            Layout.fillWidth: true
                            elide: Text.ElideRight
                        }
                    }

                    Label { text: "Power mode" }
                    Btn { icon: "󰾆"; label: "Power saver"; active: PowerProfiles.profile === PowerProfile.PowerSaver; onClicked: PowerProfiles.profile = PowerProfile.PowerSaver }
                    Btn { icon: "󰾅"; label: "Balanced"; active: PowerProfiles.profile === PowerProfile.Balanced; onClicked: PowerProfiles.profile = PowerProfile.Balanced }
                    Btn {
                        visible: PowerProfiles.hasPerformanceProfile
                        icon: "󰓅"; label: "Performance"
                        active: PowerProfiles.profile === PowerProfile.Performance
                        onClicked: PowerProfiles.profile = PowerProfile.Performance
                    }

                    Label { visible: qp.brightness >= 0; text: "Screen brightness" }
                    RowLayout {
                        visible: qp.brightness >= 0
                        Layout.fillWidth: true
                        spacing: 10
                        Text { text: "󰃠"; color: qp.theme.fg; font.family: "JetBrains Mono"; font.pixelSize: 16 }
                        Slider {
                            value: qp.brightness
                            onMoved: v => {
                                const p = Math.max(5, Math.round(v * 100));
                                qp.brightness = p / 100;
                                Quickshell.execDetached(["brightnessctl", "-q", "-c", "backlight", "set", p + "%"]);
                            }
                        }
                        Text {
                            text: Math.round(qp.brightness * 100) + "%"
                            color: qp.theme.muted; font.family: "JetBrains Mono"; font.pixelSize: 11
                            Layout.preferredWidth: 34
                            horizontalAlignment: Text.AlignRight
                        }
                    }
                }

                // ===== System =====
                ColumnLayout {
                    visible: qp.section === "system"
                    Layout.fillWidth: true
                    spacing: 4
                    readonly property var failing: (qp.diagState && qp.diagState.checks) ? qp.diagState.checks.filter(c => !c.pass) : []
                    readonly property var mem: (qp.monState && qp.monState.memory) ? qp.monState.memory : null
                    Title { text: "System" }

                    Label {
                        text: parent.mem
                            ? ("Memory " + (parent.mem.used_mb / 1024).toFixed(1) + " of " + (parent.mem.total_mb / 1024).toFixed(0) + " GB in use")
                            : ""
                        visible: text !== ""
                    }
                    Label {
                        visible: !!(qp.diagState && qp.diagState.score_pct !== undefined)
                        text: "Security checks: " + (qp.diagState.passed || 0) + " of " + (qp.diagState.total || 0) + " passing"
                            + (((qp.diagState.pending_security || 0) > 0) ? " · " + qp.diagState.pending_security + " security updates waiting" : "")
                    }
                    Repeater {
                        model: parent.failing
                        delegate: Btn {
                            required property var modelData
                            icon: "󰀦"
                            tint: qp.theme.yellow
                            label: modelData.name
                            detail: modelData.id
                            onClicked: { qp.close(); qp.run("obuntu-security"); }
                        }
                    }
                    Btn {
                        visible: (qp.diagState.pending_security || 0) > 0
                        icon: "󰚰"; label: "Install updates now"; tint: qp.theme.accent
                        onClicked: { qp.close(); qp.run("obuntu-update"); }
                    }
                    Sep {}
                    Btn { icon: "󰒓"; label: "Settings & apps"; onClicked: { qp.close(); qp.run("obuntu-menu"); } }
                    Sep {}
                    Btn { icon: "󰌾"; label: "Lock"; onClicked: qp.sysAction("lock", "obuntu-computer stop 2>/dev/null || true; pidof hyprlock || hyprlock") }
                    Btn { icon: "󰒲"; label: "Suspend"; onClicked: qp.sysAction("suspend", "systemctl suspend") }
                    Btn {
                        icon: "󰍃"
                        label: qp.confirmAction === "logout" ? "Click again to log out" : "Log out"
                        tint: qp.confirmAction === "logout" ? qp.theme.yellow : qp.theme.fg
                        onClicked: qp.sysAction("logout", "hyprctl dispatch exit")
                    }
                    Btn {
                        icon: "󰜉"
                        label: qp.confirmAction === "reboot" ? "Click again to restart" : "Restart"
                        tint: qp.confirmAction === "reboot" ? qp.theme.yellow : qp.theme.fg
                        onClicked: qp.sysAction("reboot", "systemctl reboot")
                    }
                    Btn {
                        icon: "󰐥"
                        label: qp.confirmAction === "poweroff" ? "Click again to shut down" : "Shut down"
                        tint: qp.confirmAction === "poweroff" ? qp.theme.red : qp.theme.fg
                        onClicked: qp.sysAction("poweroff", "systemctl poweroff")
                    }
                }
            }
        }
    }
}
