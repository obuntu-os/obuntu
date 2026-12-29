import Quickshell
import Quickshell.Wayland
import Quickshell.Io
import Quickshell.Hyprland
import Quickshell.Services.Pipewire
import Quickshell.Services.UPower
import Quickshell.Bluetooth
import QtQuick
import QtQuick.Layouts
import qs.controls
import qs.theme

// Drop-down control panels opened from the top bar: Sound, Wi-Fi, Bluetooth,
// Battery & power, System, Tailscale, Share (Taildrop), Voice typing, plus a
// task runner that shows live progress for installs and sign-ins. Native Pipewire / BlueZ / UPower bindings and nmcli,
// so nothing opens a terminal. Click outside or press Esc to close.
//   qs -p /usr/share/obuntu/quickshell/shell.qml ipc call panel open audio|network|bluetooth|power|perf|security|secureboot|malware|session|calendar|titlebars|tailscale|share|voice|phone
Scope {
    id: qp
    readonly property var uiWindow: win   // for UiDescribe (qs -p shell.qml ipc call ui describe)
    required property var theme
    property var diagState: ({})
    property var monState: ({})

    property string section: ""
    property var targetScreen: null
    property real anchorX: -1          // screen x of the bar icon that opened us; -1 = right edge

    // Old names still work: "system" is now Security, "mem"/"cpu" are Performance, "windows"/"layout" open Windows
    function norm(n) { return n === "system" ? "security" : (n === "mem" || n === "cpu") ? "perf" : (n === "windows" || n === "layout") ? "titlebars" : (n === "secure-boot" || n === "sb") ? "secureboot" : (n === "antivirus" || n === "av") ? "malware" : (n === "screen-share" || n === "sharing") ? "screenshare" : (n === "phone-companion" || n === "phones") ? "phone" : n === "doctor" ? "problems" : n; }
    function toggle(name, scr, x) {
        name = norm(name);
        if (dismiss.justClosed(scr) && dismiss.lastSection === name) return;   // that click already closed it
        if (section === name && targetScreen === scr) { close(); return; }
        targetScreen = scr || Quickshell.screens[0];
        anchorX = (x === undefined || x === null) ? -1 : x;
        section = name;
    }
    function close() { section = ""; }
    // IPC opens (ipc call panel open|network|appearance|toggle): the focused monitor, centred under
    // the bar because no bar icon is known. Always re-resolved, so a stale screen from an earlier
    // click can't keep the panel on a monitor the user isn't looking at.
    function ipcScreen() {
        const list = Quickshell.screens, mon = Hyprland.focusedMonitor;
        let scr = list.length ? list[0] : null;
        for (let i = 0; i < list.length; i++) if (mon && list[i].name === mon.name) scr = list[i];
        return scr;
    }
    function ipcPlace() {
        const scr = ipcScreen();
        targetScreen = scr;
        anchorX = scr ? Math.round(scr.width / 2) : -1;
    }
    function run(cmd) { Quickshell.execDetached(["bash", "-lc", cmd]); }

    IpcHandler {
        target: "panel"
        function open(name: string): void { qp.ipcPlace(); qp.section = qp.norm(name); }
        function toggle(name: string): void { const s = qp.ipcScreen(); qp.toggle(name, s, s ? s.width / 2 : undefined); }
        function close(): void { qp.close(); }
        // The "Ask AI" buttons' actions (also for the offscreen smoke test): the failed task / a Security check
        function askaitask(): void { qp.askAiTask(); }
        function askaicheck(id: string, name: string, detail: string): void { qp.askAiCheck({ id: id, fail_name: name, detail: detail }); }
        // VPN tab with its inline form open: qs -p /usr/share/obuntu/quickshell/shell.qml ipc call panel vpn add | import | list
        function vpn(action: string): void {
            network("vpn");
            if (action === "add") { netSection.addType = "wireguard"; netSection.adding = true; }
            else if (action === "import") netSection.openImport();
        }
        // Network panel on a tab: qs -p /usr/share/obuntu/quickshell/shell.qml ipc call panel network vpn   (wifi | vpn | tailscale | wired)
        function network(tab: string): void {
            qp.ipcPlace();
            if (tab === "tailscale") { qp.section = "tailscale"; return; }
            qp.netTab = tab || "wifi"; qp.section = "network";
        }
        // Show a shell command's progress in the panel: qs -p /usr/share/obuntu/quickshell/shell.qml ipc call panel run "<title>" "<command>"
        function run(title: string, command: string): void { qp.runTask(title, ["bash", "-c", command]); }
        // A sign-in (obuntu-ai-signin): status, link and device code as buttons, answers via stdin
        function signin(title: string, command: string): void { qp.runTask(title, ["bash", "-c", command], { interactive: true }); }
        // What the top-bar progress chip shows now (JSON: show, kind, state, title, pct, queue)
        function chip(): string { return JSON.stringify(qp.chip); }
    }

    onSectionChanged: {
        confirmAction = "";
        wifiPassFor = "";
        netStatus = "";
        if (section === "audio") audioPortsProc.running = true;
        if (section === "network") { radioProc.running = true; savedProc.running = true; wifiProc.running = true; }
        if (section === "security") pqcProc.running = true;
        if (section === "power") { brightProc.running = true; kbdProc.running = true; qp.coolError = ""; qp.coolRefresh(); sleepProc.running = true; }
        if (section === "perf") { perfConfirm = ""; perfProc.running = true; }
        if (section === "calendar") calOffset = 0;
        if (section === "titlebars") { tbProc.running = true; layoutProc.running = true; }
        if (section === "display") { qp.keepLeft = 0; dispProc.running = true; nightProc.running = true; }
        if (section === "appearance") { themeProc.running = true; dockProc.running = true; layoutProc.running = true; appLoad(); }
        if (section === "tailscale" || section === "share") tsProc.running = true;
        if (section === "voice") { voiceProc.running = true; vmMore = ""; vmListProc.running = true; }
        if (section !== "share") qrPath = "";
        if (section === "voice") voiceStatusProc.running = true;
        // Closing the panel while a task waits for a typed answer cancels that task
        if (section !== "task" && taskState === "input") { taskState = ""; nextTaskTimer.restart(); }
        if (section !== "") qpFocus.restart();
        Theme.ringHidden = section !== "";     // sticks only for a mouse open (Theme.pointerOpen)
    }

    PwObjectTracker {
        objects: [Pipewire.defaultAudioSink, Pipewire.defaultAudioSource]
    }

    // ---------- audio output port inspection & switching (pactl) ----------
    property var audioSinkPorts: ({})
    function audioPortIsHeadphone(portName, portDesc, sinkName, formFactor, iconName) {
        const p = ((portName || "") + " " + (portDesc || "")).toLowerCase();
        if (/headphone|headset|earpiece|hands-?free/.test(p)) return true;
        if ((sinkName || "").indexOf("bluez_output") === 0) {
            const meta = ((formFactor || "") + " " + (iconName || "")).toLowerCase();
            if (/headphone|headset|earpiece|hands-?free/.test(meta)) return true;
        }
        return false;
    }
    function parsePactlSinksText(raw) {
        const out = {};
        let cur = null;
        let inPorts = false;
        const lines = (raw || "").split("\n");
        const finish = () => {
            if (!cur || !cur.name) return;
            let activeDesc = "";
            const avail = [];
            for (let i = 0; i < cur.ports.length; i++) {
                const pt = cur.ports[i];
                if (pt.name === cur.activePort) activeDesc = pt.description;
                if (pt.available || pt.name === cur.activePort) avail.push(pt);
            }
            out[cur.name] = {
                activePort: cur.activePort,
                activeDesc: activeDesc,
                isHeadphone: audioPortIsHeadphone(cur.activePort, activeDesc, cur.name, cur.formFactor, cur.iconName),
                ports: avail
            };
        };
        for (let i = 0; i < lines.length; i++) {
            const l = lines[i];
            if (/^Sink #\d+/.test(l)) {
                finish();
                cur = { name: "", activePort: "", formFactor: "", iconName: "", ports: [] };
                inPorts = false;
                continue;
            }
            if (!cur) continue;
            if (/^\tName:\s*/.test(l)) { cur.name = l.replace(/^\tName:\s*/, "").trim(); inPorts = false; continue; }
            if (/^\tActive Port:\s*/.test(l)) { cur.activePort = l.replace(/^\tActive Port:\s*/, "").trim(); inPorts = false; continue; }
            if (/^\tPorts:\s*$/.test(l)) { inPorts = true; continue; }
            if (/^\t[^\t]/.test(l)) { inPorts = false; }
            if (inPorts) {
                const m = l.match(/^\t\t([^:]+):\s*(.+?)\s*\(([^)]*)\)\s*$/);
                if (m) {
                    const pname = m[1].trim(), pdesc = m[2].trim(), pmeta = m[3].toLowerCase();
                    const available = pmeta.indexOf("not available") === -1;
                    cur.ports.push({
                        name: pname, description: pdesc, available: available,
                        isHeadphone: audioPortIsHeadphone(pname, pdesc, cur.name, cur.formFactor, cur.iconName)
                    });
                }
                continue;
            }
            const ff = l.match(/device\.form_factor\s*=\s*"([^"]*)"/);
            if (ff) cur.formFactor = ff[1];
            const ic = l.match(/device\.icon_name\s*=\s*"([^"]*)"/);
            if (ic) cur.iconName = ic[1];
        }
        finish();
        return out;
    }
    function parsePactlSinks(raw) {
        const text = (raw || "").trim();
        if (!text) { qp.audioSinkPorts = ({}); return; }
        try {
            const arr = JSON.parse(text);
            if (Array.isArray(arr)) {
                const out = {};
                for (let i = 0; i < arr.length; i++) {
                    const s = arr[i];
                    if (!s || !s.name) continue;
                    const props = s.properties || {};
                    const ff = props["device.form_factor"] || "";
                    const iconName = props["device.icon_name"] || "";
                    const activePort = s.active_port || "";
                    let activeDesc = "";
                    const avail = [];
                    const rawPorts = Array.isArray(s.ports) ? s.ports : [];
                    for (let j = 0; j < rawPorts.length; j++) {
                        const p = rawPorts[j];
                        if (!p || !p.name) continue;
                        const desc = p.description || p.name;
                        if (p.name === activePort) activeDesc = desc;
                        const isAvail = String(p.availability || "").toLowerCase() !== "not available";
                        if (isAvail || p.name === activePort) {
                            avail.push({
                                name: p.name,
                                description: desc,
                                available: isAvail,
                                isHeadphone: audioPortIsHeadphone(p.name, desc, s.name, ff, iconName)
                            });
                        }
                    }
                    out[s.name] = {
                        activePort: activePort,
                        activeDesc: activeDesc,
                        isHeadphone: audioPortIsHeadphone(activePort, activeDesc, s.name, ff, iconName),
                        ports: avail
                    };
                }
                qp.audioSinkPorts = out;
                return;
            }
        } catch (e) {}
        qp.audioSinkPorts = parsePactlSinksText(text);
    }
    Connections {
        target: Pipewire
        function onDefaultAudioSinkChanged() {
            if (qp.section === "audio") audioPortsProc.running = true;
        }
    }
    Timer {
        id: audioPortsRefreshTimer
        interval: 150
        onTriggered: if (qp.section === "audio") audioPortsProc.running = true
    }
    Process {
        id: audioPortsProc
        command: ["bash", "-c", "command -v pactl >/dev/null 2>&1 || exit 0; pactl -f json list sinks 2>/dev/null || pactl list sinks 2>/dev/null || true"]
        stdout: StdioCollector {
            onStreamFinished: qp.parsePactlSinks(this.text)
        }
    }
    Process {
        id: audioPortSetProc
        onExited: audioPortsProc.running = true
    }
    function setAudioPort(sinkName, portName) {
        if (!sinkName || !portName || audioPortSetProc.running) return;
        audioPortSetProc.command = ["pactl", "set-sink-port", sinkName, portName];
        audioPortSetProc.running = true;
    }

    // ---------- shared building blocks ----------
    // Big-number stat card with a thin usage bar (Performance panel)
    component Stat: Rectangle {
        property string label: ""
        property real value: 0
        property string big: ""
        property string sub: ""
        property bool warn: false
        Layout.fillWidth: true
        implicitHeight: 78
        radius: Theme.radius
        color: qp.theme.surface
        ColumnLayout {
            anchors.fill: parent
            anchors.margins: 10
            spacing: 2
            Text { text: parent.parent.label; color: qp.theme.muted; font.family: Theme.font; font.pixelSize: Theme.textXs }
            Text {
                text: parent.parent.big !== "" ? parent.parent.big : Math.round(parent.parent.value) + "%"
                color: parent.parent.warn || parent.parent.value >= 90 ? Theme.redText : qp.theme.fg
                font.family: Theme.font; font.pixelSize: Theme.textXl; font.bold: true
            }
            Rectangle {
                Layout.fillWidth: true; implicitHeight: 3; radius: 2; color: qp.theme.border
                Rectangle {
                    width: parent.width * Math.min(1, parent.parent.parent.value / 100); height: 3; radius: 2
                    color: parent.parent.parent.value >= 90 ? qp.theme.red : parent.parent.parent.value >= 70 ? qp.theme.yellow : qp.theme.accent
                    Behavior on width { NumberAnimation { duration: Theme.slow; easing.type: Theme.easing } }
                }
            }
            Text {
                Layout.fillWidth: true
                text: parent.parent.sub; color: qp.theme.muted; font.family: Theme.font; font.pixelSize: Theme.textXs
                elide: Text.ElideRight
            }
        }
    }
    // Row of mutually exclusive choices
    // One radio group: Tab lands on the chosen option, Left/Right/Home/End pick, Space picks
    component Choice: RowLayout {
        id: ch
        property var options: []        // [{value, label}]
        property string value: ""
        property string label: ""
        signal picked(string v)
        Layout.fillWidth: true
        spacing: 6
        Accessible.role: Accessible.Grouping
        Accessible.name: ch.label
        function pickAt(i) {
            const n = chRep.count;
            if (!n) return;
            const c = chRep.itemAt(Math.max(0, Math.min(n - 1, i)));
            c.forceActiveFocus();          // focus first: the old chip can then drop out of the Tab order
            ch.picked(c.modelData.value);
        }
        Repeater {
            id: chRep
            model: ch.options
            delegate: ObChip {
                required property var modelData
                required property int index
                Layout.fillWidth: true
                text: modelData.label
                clickable: true
                grouped: true
                tone: "accent"
                selected: ch.value === modelData.value
                tabStop: selected || activeFocus || (index === 0 && !ch.options.some(o => o.value === ch.value))
                onClicked: ch.picked(modelData.value)
                onStep: d => ch.pickAt(index + d)
                onJump: last => ch.pickAt(last ? chRep.count - 1 : 0)
            }
        }
    }
    // Clickable area that is also a keyboard control: Tab reaches it, Enter/Space
    // activate it, arrows move to the previous/next control, Delete runs `deleted`
    // (for removable tiles). Draws the focus ring around itself.
    component Hit: MouseArea {
        id: h
        property string name: ""
        property string desc: ""
        property int role: Accessible.Button
        property bool checkable: false
        property bool checked: false
        property bool arrows: true
        property bool deletable: false
        property real radius: Theme.radiusSm
        property real ringGap: 2
        signal activated()
        signal deleted()
        anchors.fill: parent
        hoverEnabled: true
        cursorShape: Qt.PointingHandCursor
        activeFocusOnTab: true
        onClicked: h.activated()
        Keys.onPressed: ev => {
            const k = ev.key;
            if (Theme.isActivate(ev)) h.activated();
            else if (h.deletable && k === Qt.Key_Delete) h.deleted();
            else if (h.arrows && (k === Qt.Key_Down || k === Qt.Key_Right || k === Qt.Key_Up || k === Qt.Key_Left)) {
                const fwd = k === Qt.Key_Down || k === Qt.Key_Right;
                const n = h.nextItemInFocusChain(fwd);
                if (n && n !== h) n.forceActiveFocus(fwd ? Qt.TabFocusReason : Qt.BacktabFocusReason);
            } else return;
            ev.accepted = true;
        }
        Accessible.role: h.role
        Accessible.name: h.name
        Accessible.description: h.desc
        Accessible.checkable: h.checkable
        Accessible.checked: h.checked
        Accessible.focusable: true
        Accessible.onPressAction: h.activated()
        FocusRing { gap: h.ringGap }
    }
    // Label on the left, switch on the right
    component SwitchRow: RowLayout {
        id: sr
        property string text: ""
        property string sub: ""
        property bool checked: false
        property bool notFirst: false      // the panel must not open with the keyboard on it (Theme.firstFocusable)
        signal toggled()
        Layout.fillWidth: true
        Layout.topMargin: 4
        spacing: 10
        ColumnLayout {
            Layout.fillWidth: true
            spacing: 0
            Text { text: sr.text; color: qp.theme.fg; font.family: Theme.font; font.pixelSize: Theme.textMd }
            Text { visible: sr.sub !== ""; Layout.fillWidth: true; text: sr.sub; wrapMode: Text.WordWrap; color: qp.theme.muted; font.family: Theme.font; font.pixelSize: Theme.textXs }
        }
        ObToggle { readonly property bool notFirst: sr.notFirst; checked: sr.checked; label: sr.text; description: sr.sub; onToggled: sr.toggled() }
    }
    component Title: Text {
        color: qp.theme.fg
        font.family: Theme.font
        font.pixelSize: Theme.textLg
        font.bold: true
        Accessible.role: Accessible.Heading
        Accessible.name: text
        Layout.fillWidth: true
    }
    component Label: Text {
        color: qp.theme.muted
        font.family: Theme.font
        font.pixelSize: Theme.textSm
        Layout.fillWidth: true
        Layout.topMargin: Theme.space2 - 2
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
            radius: Theme.radiusSm
            color: qp.theme.surface
            visible: ma.containsMouse && !b.active
        }
        Rectangle {
            anchors.fill: parent
            radius: Theme.radiusSm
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
                font.family: Theme.mono
                font.pixelSize: 14
                Layout.preferredWidth: 18
            }
            Text {
                text: b.label
                color: b.active ? qp.theme.accent : b.tint
                font.family: Theme.font
                font.pixelSize: Theme.textMd
                font.bold: b.active
                elide: Text.ElideRight
                Layout.fillWidth: true
            }
            Text {
                visible: b.detail !== ""
                text: b.detail
                color: qp.theme.muted
                font.family: Theme.mono
                font.pixelSize: Theme.textXs
            }
        }
        Hit {
            id: ma
            name: b.label
            desc: b.detail
            checked: b.active
            ringGap: 0
            onActivated: b.clicked()
        }
    }
    component Toggle: Item {
        id: t
        property bool checked: false
        property string label: ""
        signal toggled()
        implicitWidth: 34
        implicitHeight: 18
        Rectangle {
            anchors.fill: parent
            radius: 9
            color: t.checked ? qp.theme.accent : qp.theme.surface
            border.color: t.checked ? qp.theme.accent : Theme.c.muted
            Rectangle {
                width: 14; height: 14; radius: 7
                y: 2
                x: t.checked ? parent.width - width - 2 : 2
                color: t.checked ? Theme.onAccent : Theme.c.muted
                Behavior on x { NumberAnimation { duration: Theme.fast; easing.type: Theme.easing } }
            }
        }
        Hit {
            name: t.label; role: Accessible.CheckBox; checkable: true; checked: t.checked
            arrows: false; radius: 9
            onActivated: t.toggled()
        }
    }
    component Slider: Item {
        id: s
        property real value: 0
        property string label: ""
        property real step: 0.05
        signal moved(real v)
        Layout.fillWidth: true
        implicitHeight: 20
        readonly property real v: Math.max(0, Math.min(1, value))
        readonly property real radius: height / 2
        // Keyboard: arrows step 5%, Page Up/Down 10%, Home/End 0 / 100%
        activeFocusOnTab: true
        Accessible.role: Accessible.Slider
        Accessible.name: s.label
        Accessible.description: Math.round(s.v * 100) + "%"
        Accessible.focusable: true
        Accessible.onIncreaseAction: s.nudge(s.step)
        Accessible.onDecreaseAction: s.nudge(-s.step)
        function nudge(d) { s.moved(Math.max(0, Math.min(1, s.v + d))); }
        Keys.onPressed: ev => {
            Theme.keyed();
            const k = ev.key;
            if (k === Qt.Key_Right || k === Qt.Key_Up) s.nudge(s.step);
            else if (k === Qt.Key_Left || k === Qt.Key_Down) s.nudge(-s.step);
            else if (k === Qt.Key_PageUp) s.nudge(s.step * 2);
            else if (k === Qt.Key_PageDown) s.nudge(-s.step * 2);
            else if (k === Qt.Key_Home) s.moved(0);
            else if (k === Qt.Key_End) s.moved(1);
            else return;
            ev.accepted = true;
        }
        FocusRing { gap: 0 }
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
        if (netAction.running || wifiJoin.running) return;
        netStatus = status || "";
        netBusy = true;
        netAction.command = ["nmcli"].concat(args);
        netAction.running = true;
    }
    // Join through obuntu-network: the password goes to NetworkManager over D-Bus via
    // stdin, never argv (so it never shows in ps). Prints one plain-English line on failure.
    Process {
        id: wifiJoin
        property string pass: ""
        stdinEnabled: true
        stdout: StdioCollector { }
        stderr: StdioCollector { id: joinErr }
        onStarted: { write(pass + "\n"); pass = ""; }
        onExited: code => {
            pass = "";
            qp.netBusy = false;
            qp.netStatus = code === 0 ? "" : (joinErr.text.trim().split("\n").pop() || "Couldn't connect");
            if (code === 0) qp.wifiPassFor = "";
            radioProc.running = true; savedProc.running = true; wifiProc.running = true;
        }
    }
    function joinWifi(ssid, password) {
        if (netAction.running || wifiJoin.running) return;
        netStatus = "Connecting to " + ssid + "…";
        netBusy = true;
        wifiJoin.pass = password || "";
        wifiJoin.command = ["obuntu-network", "wifi-connect", ssid];
        wifiJoin.running = true;
    }
    function refreshWifi() { radioProc.running = true; savedProc.running = true; wifiProc.running = true; }
    function wifiClicked(n) {
        if (n.active) nm(["device", "disconnect", wifiDev], "Disconnecting…");
        else if (savedNets[n.ssid] || !n.secure) joinWifi(n.ssid, "");
        else { wifiPassFor = n.ssid; netStatus = ""; }
    }
    Timer {
        interval: 8000
        repeat: true
        running: qp.section === "network"
        onTriggered: if (!netAction.running && !wifiJoin.running) wifiProc.running = true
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

    // ---------- keyboard backlight (shown only when the laptop has one) ----------
    property real kbdLevel: -1          // 0..1, -1 = no keyboard backlight
    property int kbdMax: 0
    Process {
        id: kbdProc
        command: ["brightnessctl", "-m", "-d", "*kbd_backlight*"]
        stdout: StdioCollector {
            onStreamFinished: {
                const f = this.text.trim().split("\n")[0].split(",");
                const mx = f.length >= 5 ? parseInt(f[4]) || 0 : 0;
                qp.kbdMax = mx;
                qp.kbdLevel = mx > 0 ? (parseInt(f[2]) || 0) / mx : -1;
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

    // ---------- background task runner (replaces "Press Enter…" terminals) ----------
    // runTask(title, argv, { secretLabel, secretEnv, doneHint, after })
    //   secretLabel/secretEnv: ask for a password/API key in the panel and pass it
    //   via the environment (never argv). Root steps use pkexec (graphical prompt).
    property string taskTitle: ""
    property var taskArgv: []
    property var taskLines: []
    property string taskState: ""        // input | running | done | failed
    property string taskUrl: ""
    property bool taskUrlOpened: false
    property string taskSecretLabel: ""
    property string taskSecretEnv: ""
    property string taskDoneHint: ""
    property var taskAfter: null
    // Interactive sign-ins speak a tiny protocol on stdout (see obuntu-ai-signin):
    // @@status <text>, @@url <link>, @@code <device code>, @@ask <question>
    property bool taskInteractive: false
    property string taskStatus: ""
    property string taskCode: ""
    property string taskAsk: ""
    signal taskFinished(string title, int code)

    // "Ask AI" on a problem: `obuntu-ai explain` builds a small redacted pack and opens the
    // quick-ask card, which shows exactly what would be shared; nothing is sent before Send.
    // kind: task | check | notification; the AI gets the details itself (no copy-paste).
    function askAi(kind, id, title, body, component, log) {
        Quickshell.execDetached(["obuntu-ai", "explain", "--from", kind, "--id", id || "",
                                 "--title", title || "", "--body", body || "",
                                 "--component", component || "", "--log", (log || "").slice(-6000)]);
        qp.close();
    }
    function askAiTask() {
        askAi("task", "", qp.taskTitle, "Didn't finish", qp.taskArgv.join(" "), qp.taskLines.slice(-60).join("\n"));
    }
    function askAiCheck(c) {
        askAi("check", c.id || "", c.fail_name || c.name || "", c.detail || "", "", "");
    }

    // Progress shows in the top-bar chip (TopBar.qml), never as a window that takes the
    // keyboard: an install that asks for a password (pkexec) must find the prompt free.
    // The panel only opens when the task needs an answer typed here (secretLabel,
    // interactive sign-ins) or someone clicks the chip. Tasks started while one runs
    // wait their turn (taskQueue) instead of being dropped.
    property var taskQueue: []
    property real taskPct: -1            // last "NN%" the task printed; -1 = unknown
    property bool taskSeen: false        // a failure stays red in the bar until looked at
    property real taskEndedAt: 0
    function runTask(title, argv, opts) {
        opts = opts || {};
        if (taskProc.running || taskState === "input") {
            taskQueue = taskQueue.concat([{ title: title, argv: argv, opts: opts }]);
            return;
        }
        targetScreen = opts.screen || targetScreen || Quickshell.screens[0];
        taskTitle = title;
        taskArgv = argv;
        taskLines = [];
        taskUrl = "";
        taskUrlOpened = false;
        taskDoneHint = opts.doneHint || "";
        taskAfter = opts.after || null;
        taskSecretLabel = opts.secretLabel || "";
        taskSecretEnv = opts.secretEnv || "";
        taskInteractive = !!opts.interactive;
        taskStatus = "";
        taskCode = "";
        taskAsk = "";
        taskPct = -1;
        taskSeen = false;
        if (taskSecretLabel !== "" || taskInteractive) section = "task";
        if (taskSecretLabel !== "") { taskState = "input"; return; }
        startTask("");
    }
    // The chip was clicked: show the details under it
    function showTask(scr, x) {
        taskSeen = true;
        toggle("task", scr, x);
    }
    // A task still waiting for its secret was turned down: it never started, so it
    // must not hold the chip ("needs your answer") or the queue behind it
    function cancelTaskInput() {
        if (taskState !== "input") return;
        taskState = "";
        taskSecretLabel = "";
        nextTaskTimer.restart();
    }
    function nextTask() {
        if (!taskQueue.length || taskProc.running) return;
        const t = taskQueue[0];
        taskQueue = taskQueue.slice(1);
        runTask(t.title, t.argv, t.opts);
    }
    Timer { id: nextTaskTimer; interval: 600; onTriggered: qp.nextTask() }

    // ---------- top-bar progress chip (TopBar.qml draws it) ----------
    // One model for everything long-running: the task runner above and VPN connects
    // from the Network panel. state: running | asking | done | failed.
    property string vpnActName: ""
    property string vpnActState: ""      // running | done | failed
    property bool vpnActSeen: false
    function vpnActivity(name, state) {
        vpnActName = name;
        vpnActState = state;
        if (state === "failed") vpnActSeen = section === "network";
        if (state === "done") { chipToast.kind = "vpn"; chipToast.restart(); }
    }
    onTaskStateChanged: if (taskState === "done") { chipToast.kind = "task"; chipToast.restart(); }
    Timer { id: chipToast; interval: 4000; property string kind: "" }
    readonly property var chip: {
        if (vpnActState === "running")
            return { show: true, kind: "vpn", state: "running", title: "Connecting " + vpnActName, pct: -1, queue: 0 };
        if (vpnActState === "failed" && !vpnActSeen)
            return { show: true, kind: "vpn", state: "failed", title: vpnActName + " · didn't connect", pct: -1, queue: 0 };
        const asking = taskState === "input" || (taskState === "running" && taskAsk !== "");
        if (asking)
            return { show: true, kind: "task", state: "asking", title: taskTitle + " · needs your answer", pct: -1, queue: taskQueue.length };
        if (taskState === "running")
            return { show: true, kind: "task", state: "running", title: taskTitle, pct: taskPct, queue: taskQueue.length };
        if (chipToast.running && chipToast.kind === "vpn" && vpnActState === "done")
            return { show: true, kind: "vpn", state: "done", title: vpnActName + " · connected", pct: -1, queue: 0 };
        if (chipToast.running && chipToast.kind === "task" && taskState === "done")
            return { show: true, kind: "task", state: "done", title: taskTitle + " · done", pct: -1, queue: 0 };
        if (taskState === "failed" && !taskSeen)
            return { show: true, kind: "task", state: "failed", title: taskTitle + " · didn't finish", pct: -1, queue: 0 };
        return { show: false, kind: "", state: "", title: "", pct: -1, queue: 0 };
    }
    // The chip was clicked
    function openChip(scr, x) {
        if (chip.kind === "vpn") { vpnActSeen = true; netTab = "vpn"; if (section !== "network") toggle("network", scr, x); }
        else showTask(scr, x);
    }
    property string netTab: "wifi"       // Network panel tab: wifi | vpn | tailscale | wired
    function startTask(secret) {
        const env = {};
        if (taskSecretEnv !== "") env[taskSecretEnv] = secret;
        taskProc.environment = env;
        taskProc.stdinEnabled = taskInteractive;
        taskProc.command = ["bash", "-c", "\"$@\" 2>&1", "_"].concat(taskArgv);
        taskState = "running";
        taskProc.running = true;
    }
    Process {
        id: taskProc
        stdout: SplitParser {
            onRead: line => {
                const l = line.split("\r").pop().replace(/\x1b\[[0-9;?]*[A-Za-z]/g, "");
                if (l.trim() === "") return;
                const cm = qp.taskInteractive ? l.match(/^@@(status|url|code|ask)\s?(.*)$/) : null;
                if (cm) {
                    if (cm[1] === "status") qp.taskStatus = cm[2];
                    else if (cm[1] === "url") qp.taskUrl = cm[2];
                    else if (cm[1] === "code") qp.taskCode = cm[2];
                    else if (cm[1] === "ask") qp.taskAsk = cm[2] || "Answer";   // the chip asks for it
                    return;
                }
                // Only a sign-in link (tailscale up, CLI logins print one and wait) offers
                // "Open sign-in page"; ordinary links in update/install logs (mirrors,
                // release notes, npm funding) are just log text.
                const m = qp.taskInteractive ? null : l.match(/https:\/\/[^\s"'<>]+/);
                if (m && qp.taskUrl === "" && /login|auth|device|verify|activate|signin|sign-in/i.test(m[0])) {
                    qp.taskUrl = m[0];
                    if (!qp.taskUrlOpened) {
                        qp.taskUrlOpened = true;
                        Quickshell.execDetached(["xdg-open", m[0]]);
                    }
                }
                const pm = l.match(/(\d{1,3}(?:[.,]\d+)?)\s?%/g);
                if (pm) { const v = parseFloat(pm[pm.length - 1].replace(",", ".")); if (v >= 0 && v <= 100) qp.taskPct = v; }
                const a = qp.taskLines.slice(-399);    // whole log, scrollable
                a.push(l);
                qp.taskLines = a;
            }
        }
        onExited: code => {
            qp.taskState = code === 0 ? "done" : "failed";
            qp.taskAsk = "";
            qp.taskEndedAt = Date.now();
            if (qp.section === "task") qp.taskSeen = true;
            // Success is a 4-second toast in the bar; a failure stays red there (and
            // says so once in a notification, for a hidden bar)
            if (code !== 0 && qp.section !== "task")
                Quickshell.execDetached(["notify-send", "-a", "Obuntu", qp.taskTitle, "Didn't finish: click the red item in the top bar for details"]);
            // Obuntu Doctor keeps a record of failed tasks (its own fixes excluded) so Problems can offer help
            if (code !== 0 && !/^Doctor:/.test(qp.taskTitle))
                Quickshell.execDetached(["obuntu-doctor", "record", "--source", "task", "--title", qp.taskTitle,
                                         "--log", qp.taskLines.slice(-60).join("\n"), "--code", String(code)]);
            nextTaskTimer.restart();
            const after = qp.taskAfter;
            qp.taskAfter = null;
            if (after) after(code);
            qp.taskFinished(qp.taskTitle, code);
            tsProc.running = true;
            voiceProc.running = true;
        }
    }

    // ---------- Post-Quantum Cryptography & Kernel 7.0 status ----------
    property var pqcState: ({})
    property string pqcSummary: "TLS ML-KEM · SSH ML-KEM · Kernel 7.0"
    property string pqcMode: "balanced"
    Process {
        id: pqcProc
        command: ["obuntu-security", "pqc", "status", "--json"]
        stdout: StdioCollector {
            onStreamFinished: {
                const raw = this.text.trim();
                if (!raw) return;
                try {
                    const d = JSON.parse(raw);
                    qp.pqcState = d;
                    if (d.summary) qp.pqcSummary = d.summary;
                    if (d.mode && d.mode.pqc) qp.pqcMode = d.mode.pqc;
                } catch (e) {}
            }
        }
    }

    // ---------- Tailscale ----------
    property bool tsInstalled: false
    property string tsBackend: ""        // Running | NeedsLogin | Stopped | NoState | ""
    property var tsSelf: null
    property var tsPeers: []
    property bool tsHasExit: false
    property var tsAccounts: []          // [{id, nickname, tailnet, account, selected}]
    property var tsMulti: []             // [{slug, label, running, backend, ip, socks_port, http_port, socks_proxy}]
    Process {
        id: tsAcctProc
        command: ["obuntu-tailscale", "accounts"]
        stdout: StdioCollector { onStreamFinished: { try { qp.tsAccounts = JSON.parse(this.text) || []; } catch (e) { qp.tsAccounts = []; } } }
    }
    Process {
        id: tsMultiProc
        command: ["obuntu-tailscale", "multi", "list", "--json"]
        stdout: StdioCollector { onStreamFinished: { try { qp.tsMulti = JSON.parse(this.text) || []; } catch (e) { qp.tsMulti = []; } } }
    }
    function tsAccountName(a) { return a.nickname || a.tailnet || a.account || "Account"; }
    Process {
        id: tsProc
        running: true
        command: ["bash", "-c", "command -v tailscale >/dev/null || { echo NOTINSTALLED; exit 0; }; tailscale status --json 2>/dev/null || echo '{}'"]
        stdout: StdioCollector {
            onStreamFinished: {
                const t = this.text.trim();
                if (t === "NOTINSTALLED") { qp.tsInstalled = false; qp.tsBackend = ""; qp.tsPeers = []; return; }
                qp.tsInstalled = true;
                let d = {};
                try { d = JSON.parse(t); } catch (e) {}
                qp.tsBackend = d.BackendState || "NoState";
                qp.tsSelf = d.Self || null;
                const peers = [];
                let exitActive = false;
                const P = d.Peer || {};
                for (const k in P) {
                    const p = P[k];
                    if (p.ExitNode) exitActive = true;
                    peers.push({
                        name: (p.HostName || (p.DNSName || "").split(".")[0] || "device"),
                        ip: (p.TailscaleIPs && p.TailscaleIPs[0]) || "",
                        online: !!p.Online,
                        os: p.OS || "",
                        exitOption: !!p.ExitNodeOption,
                        exitNode: !!p.ExitNode
                    });
                }
                peers.sort((a, b) => (b.online - a.online) || a.name.localeCompare(b.name));
                qp.tsPeers = peers;
                qp.tsHasExit = exitActive;
            }
        }
    }
    Timer {
        interval: 5000
        repeat: true
        running: qp.section === "tailscale" || qp.section === "share"
        triggeredOnStart: true
        onTriggered: { if (!tsProc.running) tsProc.running = true; if (!tsAcctProc.running) tsAcctProc.running = true; if (!tsMultiProc.running) tsMultiProc.running = true; }
    }
    readonly property string userName: Quickshell.env("USER") || ""
    function tsUp() {
        runTask("Sign in to Tailscale", ["pkexec", "tailscale", "up", "--operator=" + userName, "--reset"],
                { doneHint: "Connected. This device is now on your tailnet." });
    }
    function osIcon(os) {
        os = (os || "").toLowerCase();
        return os === "ios" || os === "android" ? "󰄜" : (os === "macos" ? "󰀵" : (os === "windows" ? "󰍲" : "󰟀"));
    }

    // ---------- Share (Taildrop) ----------
    property string shareFile: ""
    property string qrPath: ""
    property int qrRev: 0
    Process {
        id: pickProc
        command: ["zenity", "--file-selection", "--title=Choose a file to send"]
        stdout: StdioCollector { onStreamFinished: { const f = this.text.trim(); if (f !== "") qp.shareFile = f; } }
    }
    Process {
        id: qrProc
        command: ["bash", "-c", "f=\"${XDG_RUNTIME_DIR:-/tmp}/obuntu-share-qr.png\"; wl-paste --no-newline 2>/dev/null | head -c 2000 | qrencode -s 8 -m 2 -o \"$f\" && echo \"$f\""]
        stdout: StdioCollector { onStreamFinished: { qp.qrPath = this.text.trim(); qp.qrRev++; } }
    }
    function sendTo(peer) {
        const f = shareFile;
        runTask("Sending " + f.split("/").pop() + " to " + peer.name, ["tailscale", "file", "cp", f, peer.name + ":"],
                { doneHint: "Sent. It will appear in the other device's Taildrop inbox." });
        shareFile = "";
    }

    // ---------- Voice typing (OpenWhisper) ----------
    property string voiceModel: ""
    property bool voiceInstalled: false
    property string voiceState: ""
    Process {
        id: voiceProc
        running: true
        command: ["bash", "-c", "s=$(obuntu-dictate status 2>/dev/null); echo \"$s\"; PY=\"$HOME/.local/share/obuntu/dictate-venv/bin/python3\"; if command -v whisper-cli >/dev/null || { [ -x \"$PY\" ] && \"$PY\" -c 'import faster_whisper' 2>/dev/null; }; then echo yes; else echo no; fi"]
        stdout: StdioCollector {
            onStreamFinished: {
                const l = this.text.trim().split("\n");
                const s = l[0] || "";
                const m = s.match(/\(([^)]+)\)/);
                qp.voiceModel = m ? m[1] : qp.voiceModel;
                qp.voiceState = s.split(" ")[0];
                qp.voiceInstalled = (l[1] || "") === "yes";
            }
        }
    }

    // Hands-free ("Hey Obuntu"), spoken replies and which engine Alt+Space uses (obuntu-voice status/voices --json)
    property bool voiceHave: false      // obuntu-voice answered
    property bool voiceAlwaysOn: false
    property bool voiceSpeakReplies: false
    property bool voiceSpeakInstalled: false
    property bool voiceListening: false
    property bool voiceShowAdvanced: false
    property string altSpace: ""        // voice | openwhispr | builtin
    property bool owInstalled: false
    Process {
        id: voiceStatusProc
        command: ["bash", "-c", "obuntu-voice status --json 2>/dev/null | tr -d '\\n'; echo; obuntu-voice voices --json 2>/dev/null | tr -d '\\n'; echo; [ -x /opt/OpenWhispr/open-whispr ] && echo OW; true"]
        stdout: StdioCollector {
            onStreamFinished: {
                const l = this.text.split("\n");
                qp.owInstalled = l.indexOf("OW") >= 0;
                try {
                    const d = JSON.parse(l[0]);
                    qp.voiceHave = d.always_on !== undefined;
                    qp.voiceAlwaysOn = d.always_on === true;
                    qp.voiceListening = !!(d.service && d.service.listening);
                    qp.altSpace = d.alt_space_backend || qp.altSpace;
                } catch (e) { qp.voiceHave = false; }
                try {
                    const v = JSON.parse(l[1]);
                    qp.voiceSpeakReplies = v.speak_replies === true;
                    qp.voiceSpeakInstalled = v.installed === true;
                } catch (e) {}
            }
        }
    }
    Process { id: voiceSet; onExited: voiceStatusProc.running = true }
    function voiceRun(argv) {
        if (voiceSet.running) return;
        voiceSet.command = argv;
        voiceSet.running = true;
    }

    // ---------- Voice models (obuntu-voice-models: dictation / cleanup / assistant) ----------
    property var vmData: ({})          // obuntu-voice-models list --json
    property var vmProg: ({})          // id -> {pct, text} while downloading
    property string vmBusy: ""         // what vmActProc is doing: "<verb> <id>" or "setup"
    property string vmError: ""
    property string vmMore: ""         // role whose other models are listed
    property var vmShown: ({})         // role -> model id picked from "other models"
    Process {
        id: vmListProc
        command: ["obuntu-voice-models", "list", "--json"]
        stdout: StdioCollector {
            onStreamFinished: { try { qp.vmData = JSON.parse(this.text); } catch (e) {} }
        }
    }
    Process {
        id: vmActProc
        stdout: SplitParser {
            onRead: line => {
                const m = line.match(/^PROGRESS (\d+) (\S+) ?(.*)$/);
                if (m) {
                    const p = Object.assign({}, qp.vmProg);
                    p[m[2]] = { pct: parseInt(m[1]), text: m[3] };
                    qp.vmProg = p;
                } else if (line.startsWith("ERROR")) {
                    qp.vmError = line.replace(/^ERROR:? */, "");
                }
            }
        }
        onExited: code => {
            qp.vmBusy = "";
            qp.vmProg = ({});
            vmListProc.running = true;
        }
    }
    function vmRun(busy, args) {
        if (vmActProc.running) return;
        vmError = "";
        vmBusy = busy;
        vmActProc.command = ["obuntu-voice-models"].concat(args);
        vmActProc.running = true;
    }
    function vmModels(role) { return (vmData.roles && vmData.roles[role]) || []; }
    function vmFind(role, id) { const l = vmModels(role); for (let i = 0; i < l.length; i++) if (l[i].id === id) return l[i]; return null; }
    // The card shows: the model picked under "other models", else the one in use, else the recommendation
    function vmCardModel(role) {
        const l = vmModels(role);
        return vmFind(role, vmShown[role] || "") || l.find(m => m.in_use) || l.find(m => m.recommended) || l[0] || null;
    }
    function vmSize(mb) { return mb < 1000 ? mb + " MB" : (mb * 1e6 / 1073741824).toFixed(1) + " GB"; }
    function vmAccel(a) { return a === "cuda" ? "GPU · CUDA" : a === "vulkan" ? "GPU · Vulkan" : a === "rocm" ? "GPU · ROCm" : a === "sycl" ? "GPU · SYCL" : "Processor"; }
    readonly property bool vmAllSet: {
        const r = vmData.recommended || {};
        for (const role of ["dictation", "cleanup", "assistant"]) {
            if (!r[role]) continue;
            const m = vmFind(role, r[role]);
            if (!m || !m.installed || !m.in_use) return false;
        }
        return !!vmData.roles;
    }
    Timer {      // a download started elsewhere (CLI, setup task) shows up here too
        interval: 3000; repeat: true
        running: qp.section === "voice" && !vmActProc.running
        onTriggered: if (!vmListProc.running) vmListProc.running = true
    }
    component VmCard: Rectangle {
        id: card
        property string role: ""
        property string roleLabel: ""
        readonly property var m: qp.vmCardModel(role)
        readonly property var prog: m ? (qp.vmProg[m.id] || (m.downloading !== null && m.downloading !== undefined ? { pct: m.downloading, text: "downloading…" } : null)) : null
        Layout.fillWidth: true
        implicitHeight: cardCol.implicitHeight + 20
        radius: Theme.radius
        color: qp.theme.surface
        border.width: m && m.in_use ? 1 : 0
        border.color: Qt.rgba(Qt.color(qp.theme.accent).r, Qt.color(qp.theme.accent).g, Qt.color(qp.theme.accent).b, 0.5)
        ColumnLayout {
            id: cardCol
            anchors.left: parent.left; anchors.right: parent.right; anchors.top: parent.top
            anchors.margins: 10
            spacing: 3
            RowLayout {
                Layout.fillWidth: true
                spacing: 6
                Text { text: card.roleLabel; color: qp.theme.muted; font.family: Theme.font; font.pixelSize: Theme.textXs; font.bold: true; font.capitalization: Font.AllUppercase }
                Rectangle {
                    visible: card.role !== "dictation"
                    implicitWidth: optT.implicitWidth + 10; implicitHeight: 15; radius: 7
                    color: "transparent"; border.width: 1; border.color: qp.theme.border
                    Text { id: optT; anchors.centerIn: parent; text: "Optional"; color: qp.theme.muted; font.family: Theme.font; font.pixelSize: 9 }
                }
                Item { Layout.fillWidth: true }
                Rectangle {
                    visible: !!(card.m && card.m.recommended)
                    implicitWidth: recT.implicitWidth + 12; implicitHeight: 16; radius: Theme.radiusMd
                    color: Qt.rgba(Qt.color(qp.theme.accent).r, Qt.color(qp.theme.accent).g, Qt.color(qp.theme.accent).b, 0.18)
                    Text { id: recT; anchors.centerIn: parent; text: "Recommended for this PC"; color: qp.theme.accent; font.family: Theme.font; font.pixelSize: 9; font.bold: true }
                }
            }
            Text {
                Layout.fillWidth: true
                text: card.m ? card.m.name + "  ·  " + qp.vmSize(card.m.size_mb) : (qp.vmData.roles ? "No model fits this PC" : "Checking this PC…")
                color: qp.theme.fg; font.family: Theme.font; font.pixelSize: Theme.text; font.bold: true
                elide: Text.ElideRight
            }
            Text {
                Layout.fillWidth: true
                visible: !!card.m
                text: card.m ? card.m.note : ""
                color: qp.theme.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                wrapMode: Text.WordWrap
            }
            Text {
                Layout.fillWidth: true
                visible: !!card.m
                text: card.m ? (qp.vmAccel(card.m.accel) + "  ·  " + card.m.licence
                                + (card.m.fits ? "" : "  ·  " + card.m.fit_reason)
                                + (card.m.installed && !card.m.runtime_ready ? "  ·  needs " + card.m.runtime : "")
                                + (card.m.installed && card.m.source && card.m.source !== "obuntu" && card.m.source !== "legacy"
                                   ? "  ·  from " + (card.m.source === "openwhispr" ? "OpenWhispr" : card.m.source === "ollama" ? "Ollama" : "Hugging Face") : "")) : ""
                color: card.m && !card.m.fits ? Theme.yellowText : qp.theme.muted
                font.family: Theme.mono; font.pixelSize: 9
                elide: Text.ElideRight
            }
            // Download progress
            ColumnLayout {
                visible: card.prog !== null
                Layout.fillWidth: true
                Layout.topMargin: 3
                spacing: 2
                Rectangle {
                    Layout.fillWidth: true; implicitHeight: 4; radius: 2; color: qp.theme.border
                    Rectangle {
                        width: parent.width * Math.min(1, (card.prog ? card.prog.pct : 0) / 100); height: 4; radius: 2
                        color: qp.theme.accent
                        Behavior on width { NumberAnimation { duration: Theme.normal } }
                    }
                }
                Text {
                    Layout.fillWidth: true
                    text: card.prog ? card.prog.pct + "%  " + card.prog.text : ""
                    color: qp.theme.muted; font.family: Theme.mono; font.pixelSize: 9; elide: Text.ElideRight
                }
            }
            RowLayout {
                visible: !!card.m && card.prog === null
                Layout.fillWidth: true
                Layout.topMargin: 4
                spacing: 6
                ObButton {
                    visible: !!card.m && !card.m.installed
                    implicitHeight: 26; kind: card.m && card.m.recommended ? "primary" : "secondary"
                    icon: "󰇚"; text: "Download"
                    enabled_: qp.vmBusy === ""
                    onClicked: qp.vmRun("download " + card.m.id, ["download", card.m.id])
                }
                ObButton {
                    visible: !!card.m && card.m.installed && !card.m.in_use
                    implicitHeight: 26; kind: "primary"; text: "Use"
                    enabled_: qp.vmBusy === ""
                    onClicked: qp.vmRun("use " + card.m.id, ["use", card.role, card.m.id])
                }
                Text {
                    visible: !!card.m && card.m.in_use
                    text: "󰄬 In use"; color: qp.theme.accent; font.family: Theme.font; font.pixelSize: Theme.textSm; font.bold: true
                }
                ObButton {
                    visible: !!card.m && card.m.in_use && card.role !== "dictation"
                    implicitHeight: 26; kind: "ghost"; text: "Turn off"
                    enabled_: qp.vmBusy === ""
                    onClicked: qp.vmRun("use none", ["use", card.role, "none"])
                }
                ObButton {
                    visible: !!card.m && card.m.removable && !card.m.in_use
                    implicitHeight: 26; kind: "ghost"; text: "Remove"
                    enabled_: qp.vmBusy === ""
                    onClicked: qp.vmRun("remove " + card.m.id, ["remove", card.m.id])
                }
                Item { Layout.fillWidth: true }
                Text {
                    text: qp.vmMore === card.role ? "Hide" : "Other models"
                    color: moreMa.containsMouse ? qp.theme.fg : qp.theme.muted
                    font.family: Theme.font; font.pixelSize: Theme.textXs
                    Hit { id: moreMa; name: (qp.vmMore === card.role ? "Hide other " : "Other ") + card.roleLabel.toLowerCase() + " models"
                          onActivated: qp.vmMore = qp.vmMore === card.role ? "" : card.role }
                }
            }
            Repeater {
                model: qp.vmMore === card.role ? qp.vmModels(card.role) : []
                delegate: Btn {
                    required property var modelData
                    implicitHeight: 26
                    icon: modelData.in_use ? "󰄬" : (modelData.installed ? "󰄲" : (modelData.fits ? "󰇚" : "󰅖"))
                    label: modelData.name + (modelData.recommended ? "  ★" : "")
                    detail: qp.vmSize(modelData.size_mb) + (modelData.fits ? "" : " · won't fit")
                    tint: modelData.fits ? qp.theme.fg : qp.theme.muted
                    active: card.m && card.m.id === modelData.id
                    onClicked: { const s = Object.assign({}, qp.vmShown); s[card.role] = modelData.id; qp.vmShown = s; qp.vmMore = ""; }
                }
            }
        }
    }

    // ---------- Performance (sampled only while its panel is open) ----------
    property var perf: ({})
    property string perfConfirm: ""
    property string perfOpen: ""        // app row expanded to show its processes
    // App rows: a ListModel of app names updated in place, so a refresh never
    // rebuilds the rows (focus, the ring and the end-app X stay where they are).
    // Each row reads its figures from perfByName. While the pointer or keyboard
    // is in the list the order is frozen: new apps go to the end.
    property var perfByName: ({})
    property bool perfListBusy: false   // pointer over / focus in the app list
    ListModel { id: perfApps }
    function perfSync(apps) {
        const by = {}, order = [];
        for (const a of apps || []) { if (a && a.name && !by[a.name]) { by[a.name] = a; order.push(a.name); } }
        // Remember the focused row, to put focus back if that row goes away
        const fi = win.visible ? qpCard.Window.activeFocusItem : null;
        let focusKey = "", focusAt = -1;
        for (let p = fi; p; p = p.parent) if (p.perfKey !== undefined) { focusKey = p.perfKey; focusAt = p.perfIndex; break; }
        for (let i = perfApps.count - 1; i >= 0; i--) if (!by[perfApps.get(i).key]) perfApps.remove(i);
        qp.perfByName = by;
        const have = {};
        for (let i = 0; i < perfApps.count; i++) have[perfApps.get(i).key] = true;
        for (const k of order) if (!have[k]) perfApps.append({ key: k });
        if (!qp.perfListBusy) {
            for (let want = 0; want < order.length; want++) {
                for (let i = want; i < perfApps.count; i++) {
                    if (perfApps.get(i).key === order[want]) { if (i !== want) perfApps.move(i, want, 1); break; }
                }
            }
        }
        if (focusKey !== "" && !by[focusKey]) Qt.callLater(qp.perfRefocus, focusAt);
        if (qp.perfConfirm !== "" && !by[qp.perfConfirm]) qp.perfConfirm = "";
        if (qp.perfOpen !== "" && !by[qp.perfOpen]) qp.perfOpen = "";
    }
    // The focused app went away (ended): focus the row now in its place, or the next control
    function perfRefocus(at) {
        if (qp.section !== "perf") return;
        const n = perfRep.count;
        const row = n > 0 ? perfRep.itemAt(Math.max(0, Math.min(n - 1, at))) : null;
        if (row) row.focusRow();
        else { const f = Theme.firstFocusable(perfTail); if (f) f.forceActiveFocus(Qt.TabFocusReason); }
    }
    Process {
        id: perfProc
        command: ["python3", "/usr/local/lib/obuntu/system/perf_snapshot.py"]
        stdout: StdioCollector {
            onStreamFinished: { try { qp.perf = JSON.parse(this.text); qp.perfSync(qp.perf.apps); } catch (e) {} }
        }
    }
    Timer {
        interval: 2000; repeat: true
        running: qp.section === "perf"
        onTriggered: if (!perfProc.running) perfProc.running = true
    }

    // ---------- Cooling + Background AI work (Power panel; obuntu-cooling, obuntu-heavy) ----------
    property var cool: null           // obuntu-cooling status --json
    property bool coolBusy: false
    property string coolError: ""
    function coolRefresh() { if (!coolProc.running && !qp.coolBusy) coolProc.running = true; }
    function coolSet(mode) {
        if (qp.coolBusy) return;
        qp.coolBusy = true; qp.coolError = "";
        coolSetProc.command = ["obuntu-cooling", "set", mode, "--json"];
        coolSetProc.running = true;
    }
    function bgSet(level) {
        bgProc.command = ["obuntu-heavy", "level", level];
        bgProc.running = true;
        if (qp.cool) qp.cool = Object.assign({}, qp.cool, { background: Object.assign({}, qp.cool.background, { level: level }) });
    }
    function tempText(v) { return v === null || v === undefined ? "–" : Math.round(v) + " °C"; }
    Process {
        id: coolProc
        command: ["obuntu-cooling", "status", "--json"]
        stdout: StdioCollector { onStreamFinished: { try { qp.cool = JSON.parse(this.text); } catch (e) {} } }
    }
    Process {
        id: coolSetProc
        stdout: StdioCollector {
            onStreamFinished: {
                try { const r = JSON.parse(this.text.trim().split("\n").pop()); qp.coolError = r.ok ? "" : (r.error || "Could not change the fan mode."); }
                catch (e) { qp.coolError = "Could not change the fan mode."; }
            }
        }
        onExited: { qp.coolBusy = false; coolProc.running = true; }
    }
    Process { id: bgProc; onExited: coolProc.running = true }
    Timer {
        interval: 3000; repeat: true
        running: qp.section === "power"          // readings refresh only while the Power panel is open
        onTriggered: qp.coolRefresh()
    }

    // ---------- Sleep check (Power panel; obuntu-sleep) ----------
    property var sleepInfo: null
    Process {
        id: sleepProc
        command: ["obuntu-sleep", "status", "--json"]
        stdout: StdioCollector { onStreamFinished: { try { qp.sleepInfo = JSON.parse(this.text); } catch (e) {} } }
    }

    // ---------- Window title bars & layout (obuntu-titlebars / obuntu-window) ----------
    property var tb: ({})
    Process {
        id: tbProc
        command: ["obuntu-titlebars", "get"]
        stdout: StdioCollector { onStreamFinished: { try { qp.tb = JSON.parse(this.text); } catch (e) {} } }
    }
    Process { id: tbSet; onExited: tbProc.running = true }
    function tbSetKey(k, v) {
        const t = Object.assign({}, qp.tb); t[k] = v; qp.tb = t;        // instant feedback
        tbSet.command = ["obuntu-titlebars", "set", k, String(v)];
        tbSet.running = true;
    }
    property string winLayout: "tiling"
    Process {
        id: layoutProc
        command: ["obuntu-window", "layout", "status", "--json"]
        stdout: StdioCollector {
            onStreamFinished: {
                try {
                    const d = JSON.parse(this.text);
                    if (d && d.layout) qp.winLayout = d.layout;
                } catch (e) {}
            }
        }
    }
    Process { id: layoutSet; onExited: layoutProc.running = true }
    function setWinLayout(mode) {
        qp.winLayout = mode;
        layoutSet.command = ["obuntu-window", "layout", mode, "--quiet"];
        layoutSet.running = true;
    }

    // ---------- Displays (obuntu-display) ----------
    property var disp: ({ monitors: [], can_revert: false })
    property string dispSel: ""
    property int keepLeft: 0              // seconds left to confirm a risky change
    property bool nightOn: false
    readonly property var dispCur: {
        const ms = qp.disp.monitors || [];
        return ms.find(m => m.name === qp.dispSel) || ms[0] || null;
    }
    Process {
        id: dispProc
        command: ["obuntu-display", "state"]
        stdout: StdioCollector {
            onStreamFinished: {
                try {
                    qp.disp = JSON.parse(this.text);
                    const ms = qp.disp.monitors || [];
                    if (!ms.find(m => m.name === qp.dispSel)) qp.dispSel = ms.length ? ms[0].name : "";
                } catch (e) {}
            }
        }
    }
    Process {
        id: nightProc
        command: ["sh", "-c", "pgrep -x wlsunset >/dev/null || pgrep -x hyprsunset >/dev/null || pgrep -x gammastep >/dev/null && echo 1 || echo 0"]
        stdout: StdioCollector { onStreamFinished: qp.nightOn = this.text.trim() === "1" }
    }
    Process { id: dispSet; onExited: dispRefresh.restart() }
    Timer { id: dispRefresh; interval: 400; onTriggered: { dispProc.running = true; nightProc.running = true; } }
    function dispRun(args, risky) {
        dispSet.command = ["obuntu-display"].concat(args);
        dispSet.running = true;
        if (risky) qp.keepLeft = 15;
    }
    Timer {
        interval: 1000; repeat: true; running: qp.keepLeft > 0
        onTriggered: { qp.keepLeft -= 1; if (qp.keepLeft === 0) qp.dispRun(["revert"], false); }
    }

    // ---------- Dock (obuntu-dock) ----------
    property var dockCfg: ({ size: "small", autohide: "off", style: "obuntu" })
    Process {
        id: dockProc
        command: ["obuntu-dock", "get"]
        stdout: StdioCollector { onStreamFinished: { try { qp.dockCfg = JSON.parse(this.text); } catch (e) {} } }
    }
    Process { id: dockSet }
    function dockSetKey(k, v) {
        const d = Object.assign({}, qp.dockCfg); d[k] = v; qp.dockCfg = d;
        dockSet.command = ["obuntu-dock", "set", k, v];
        dockSet.running = true;
    }

    // ---------- Appearance (obuntu-theme-set) ----------
    property var themes: []
    property string themeBusy: ""
    readonly property var curTheme: qp.themes.find(t => t.current) || null
    readonly property string mode: qp.curTheme ? qp.curTheme.appearance : "dark"
    Process {
        id: themeProc
        command: ["obuntu-theme-set", "--list", "--json"]
        stdout: StdioCollector { onStreamFinished: { try { qp.themes = JSON.parse(this.text); } catch (e) {} qp.themeBusy = ""; } }
    }
    Process { id: themeSet; onExited: themeProc.running = true }
    function applyTheme(args, busy) {
        qp.themeBusy = busy;
        themeSet.command = ["obuntu-theme-set"].concat(args);
        themeSet.running = true;
    }
    // Tabs: theme | wallpaper | fonts | more  (qs -p /usr/share/obuntu/quickshell/shell.qml ipc call appearance open wallpaper)
    property string appTab: "theme"
    onAppTabChanged: if (qp.section === "appearance") qp.appLoad()
    function appLoad() {
        if (qp.appTab === "wallpaper" || qp.appTab === "theme") wallProc.running = true;
        else if (qp.appTab === "fonts") fontProc.running = true;
        else if (qp.appTab === "more") { iconProc.running = true; extrasProc.running = true; cornersProc.running = true; dockProc.running = true; }
    }
    function openAppearance(tab) {
        qp.ipcPlace();
        qp.appTab = tab || "theme";
        if (qp.section === "appearance") qp.appLoad(); else qp.section = "appearance";
    }
    IpcHandler {
        target: "appearance"
        function open(tab: string): void { qp.openAppearance(tab); }
    }
    // Run an appearance command; refresh `proc` when it's done
    Process {
        id: appSet
        property var refresh: null
        property var pending: null       // a click made while the last command still runs
        onExited: {
            if (refresh) refresh.running = true;
            const p = pending;
            pending = null;
            if (p) qp.appRun(p.argv, p.refresh);
        }
    }
    function appRun(argv, refresh) {
        if (appSet.running) { appSet.pending = { argv: argv, refresh: refresh || null }; return; }
        appSet.refresh = refresh || null;
        appSet.command = argv;
        appSet.running = true;
    }
    function fileUrl(p) { return "file://" + String(p).split("/").map(encodeURIComponent).join("/"); }
    // Close the panel first for anything that opens a window or a form
    function appDetached(argv) { qp.close(); Quickshell.execDetached(argv); }
    function appInstall(title, argv, tab) {
        qp.runTask(title, ["env", "OBUNTU_IN_PANEL=1"].concat(argv), {
            doneHint: "Installed. Pick it in Appearance.",
            after: code => { if (code === 0 && qp.section === "task") qp.openAppearance(tab); }
        });
    }
    // Wallpaper (obuntu-wallpaper)
    property var walls: ({ current: "", custom: false, items: [] })
    Process {
        id: wallProc
        command: ["obuntu-wallpaper", "list", "--json"]
        stdout: StdioCollector { onStreamFinished: { try { qp.walls = JSON.parse(this.text); } catch (e) {} } }
    }
    function setWall(it) {
        qp.walls = Object.assign({}, qp.walls, { current: it.path, custom: it.kind !== "theme" });
        qp.appRun(it.kind === "theme" ? ["obuntu-wallpaper", "theme"] : ["obuntu-wallpaper", "set", it.path], wallProc);
    }
    // Fonts (obuntu-font)
    property var fontInfo: ({ current: { ui: { family: "Inter", size: 10 }, mono: { family: "JetBrains Mono", size: 11 } }, fonts: { ui: [], mono: [] }, get: [] })
    property string fontKind: "mono"
    readonly property var fontCur: (qp.fontInfo.current || {})[qp.fontKind] || ({ family: "", size: 11 })
    Process {
        id: fontProc
        command: ["obuntu-font", "list", "--json"]
        stdout: StdioCollector { onStreamFinished: { try { qp.fontInfo = JSON.parse(this.text); } catch (e) {} } }
    }
    function setFont(family, size) {
        const c = JSON.parse(JSON.stringify(qp.fontInfo.current));
        c[qp.fontKind] = { family: family, size: size };
        qp.fontInfo = Object.assign({}, qp.fontInfo, { current: c });
        qp.appRun(["obuntu-font", "set", qp.fontKind, family, String(size)], fontProc);
    }
    // Icons, window corners, opt-in extras
    property var iconInfo: ({ current: "", themes: [], get: [] })
    property string corners: "theme"
    property var extras: ({})
    Process {
        id: iconProc
        command: ["obuntu-icons", "list", "--json"]
        stdout: StdioCollector { onStreamFinished: { try { qp.iconInfo = JSON.parse(this.text); } catch (e) {} } }
    }
    Process {
        id: cornersProc
        command: ["obuntu-toggle", "corners", "get"]
        stdout: StdioCollector { onStreamFinished: { const v = this.text.trim(); if (v) qp.corners = v; } }
    }
    Process {
        id: extrasProc
        command: ["obuntu-theme-set", "--extras-json"]
        stdout: StdioCollector { onStreamFinished: { try { qp.extras = JSON.parse(this.text); } catch (e) {} } }
    }

    // ---------- Calendar ----------
    property int calOffset: 0
    property date calNow: new Date()
    // Fresh the moment the panel opens (triggeredOnStart), then every second while it is
    // open: with a 30 s tick it showed the time it was last closed, and around
    // midnight yesterday's date
    Timer { interval: 1000; repeat: true; triggeredOnStart: true; running: qp.section === "calendar"; onTriggered: qp.calNow = new Date() }
    onCalOffsetChanged: calNow = new Date()
    function isoWeek(d) {
        const t = new Date(Date.UTC(d.getFullYear(), d.getMonth(), d.getDate()));
        const day = t.getUTCDay() || 7;
        t.setUTCDate(t.getUTCDate() + 4 - day);
        const y0 = new Date(Date.UTC(t.getUTCFullYear(), 0, 1));
        return Math.ceil(((t - y0) / 86400000 + 1) / 7);
    }
    readonly property string hostName: Quickshell.env("HOSTNAME") || hostFile.text().trim() || "obuntu"
    FileView { id: hostFile; path: "/etc/hostname" }

    // ---------- windows ----------
    // Closes on a click outside (this monitor, other apps, the dock, other monitors),
    // Esc, another panel opening, focus or workspace changes and password prompts.
    // justClosed() stops the bar icon whose press closed it from reopening it.
    PopupDismiss {
        id: dismiss
        name: "quickpanel"
        active: qp.section !== ""
        screen: qp.targetScreen
        windows: [win]
        onDismissed: why => { dismiss.lastSection = qp.section; qp.close(); }
        property string lastSection: ""
    }

    PanelWindow {
        id: win
        visible: qp.section !== ""
        screen: qp.targetScreen
        color: "transparent"
        readonly property int sw: qp.targetScreen ? qp.targetScreen.width : 1920
        anchors { top: true; left: true }
        // Drop down under the icon that was clicked, kept on screen
        margins {
            top: 6
            left: qp.anchorX < 0 ? win.sw - win.implicitWidth - 8
                : Math.max(8, Math.min(win.sw - win.implicitWidth - 8, Math.round(qp.anchorX - win.implicitWidth / 2)))
        }
        implicitWidth: qp.section === "calendar" ? Theme.panelNarrow
            : (qp.section === "session" || qp.section === "perf" || qp.section === "display" || qp.section === "appearance" || qp.section === "titlebars" || qp.section === "voice" || qp.section === "network" || qp.section === "tailscale" || qp.section === "secureboot" || qp.section === "malware" || qp.section === "screenshare" || qp.section === "phone" || qp.section === "problems") ? Theme.panelWide : Theme.panelW
        implicitHeight: body.implicitHeight + 28
        WlrLayershell.layer: WlrLayer.Overlay
        WlrLayershell.namespace: "obuntu-panel"
        // Take the keyboard while open (the backdrop click closes it), so Tab, arrows
        // and Escape work however the panel was opened (bar click, keyboard, IPC).
        WlrLayershell.keyboardFocus: dismiss.focusMode

        Timer {
            id: qpFocus
            interval: 50
            onTriggered: { const f = Theme.firstFocusable(qpCard); if (f) f.forceActiveFocus(Qt.TabFocusReason); else qpCard.forceActiveFocus(); }
        }

        Rectangle {
            id: qpCard
            anchors.fill: parent
            radius: Theme.panelRadius(Theme.radius)
            color: Theme.panelBg
            border.color: Theme.panelBorder
            border.width: 1
            GlassRim {}
            focus: true
            // Open: a short fade and 6 px drop-in (instant with reduced motion)
            transform: Translate { id: cardShift }
            Connections {
                target: win
                function onVisibleChanged() { if (win.visible) openAnim.restart(); }
            }
            ParallelAnimation {
                id: openAnim
                NumberAnimation { target: qpCard; property: "opacity"; from: 0; to: 1; duration: Theme.normal; easing.type: Theme.easing }
                NumberAnimation { target: cardShift; property: "y"; from: -6; to: 0; duration: Theme.normal; easing.type: Theme.easing }
            }
            Keys.onEscapePressed: qp.close()
            PointerSpy {}
            Keys.onPressed: ev => {
                Theme.keyed();   // any key shows the focus ring (hidden after a mouse open)
                if (qp.section !== "session") return;
                const fi = qpCard.Window.activeFocusItem;
                if (fi && fi.echoMode !== undefined) return;     // typing in a text field
                const m = { [Qt.Key_L]: ["lock", "pidof hyprlock || hyprlock"], [Qt.Key_S]: ["suspend", "systemctl suspend"],
                            [Qt.Key_E]: ["logout", "hyprctl dispatch exit"], [Qt.Key_R]: ["reboot", "systemctl reboot"],
                            [Qt.Key_P]: ["poweroff", "systemctl poweroff"] }[ev.key];
                if (m) { qp.sysAction(m[0], m[1]); ev.accepted = true; }
            }

            ColumnLayout {
                id: body
                anchors.left: parent.left
                anchors.right: parent.right
                anchors.top: parent.top
                anchors.margins: 14
                spacing: 2

                // ===== Sound =====
                ColumnLayout {
                    id: audioCol
                    visible: qp.section === "audio"
                    Layout.fillWidth: true
                    spacing: 4
                    readonly property var sink: Pipewire.defaultAudioSink
                    readonly property var source: Pipewire.defaultAudioSource
                    readonly property var sinkInfo: (sink && sink.name && qp.audioSinkPorts[sink.name]) ? qp.audioSinkPorts[sink.name] : null
                    Title { text: "Sound" }

                    Label { text: "Output" }
                    RowLayout {
                        Layout.fillWidth: true
                        spacing: 10
                        Text {
                            readonly property bool m: !!(audioCol.sink && audioCol.sink.audio && audioCol.sink.audio.muted)
                            readonly property bool hp: !!(audioCol.sinkInfo && audioCol.sinkInfo.isHeadphone)
                            text: hp ? (m ? "󰟎" : "󰋋") : (m ? "󰖁" : "󰕾")
                            color: m ? qp.theme.muted : qp.theme.fg
                            font.family: Theme.mono; font.pixelSize: 16
                            Hit {
                                name: "Mute output"; checkable: true; checked: parent.m; radius: Theme.radiusXs
                                onActivated: { const s = audioCol.sink; if (s && s.audio) s.audio.muted = !s.audio.muted; }
                            }
                        }
                        Slider {
                            label: "Output volume"
                            value: (audioCol.sink && audioCol.sink.audio) ? audioCol.sink.audio.volume : 0
                            onMoved: v => { const s = audioCol.sink; if (s && s.audio) { s.audio.muted = false; s.audio.volume = v; } }
                        }
                        Text {
                            text: (audioCol.sink && audioCol.sink.audio) ? Math.round(audioCol.sink.audio.volume * 100) + "%" : "–"
                            color: qp.theme.muted; font.family: Theme.mono; font.pixelSize: Theme.textSm
                            Layout.preferredWidth: 34
                            horizontalAlignment: Text.AlignRight
                        }
                    }
                    Repeater {
                        model: Pipewire.nodes.values.filter(n => n.isSink && !n.isStream && n.audio)
                        delegate: Btn {
                            required property var modelData
                            readonly property var pinfo: (modelData.name && qp.audioSinkPorts[modelData.name]) ? qp.audioSinkPorts[modelData.name] : null
                            readonly property string baseName: modelData.description || modelData.nickname || modelData.name
                            readonly property string portDesc: (pinfo && pinfo.activeDesc) ? pinfo.activeDesc : ""
                            icon: (pinfo && pinfo.isHeadphone) ? "󰋋" : "󰓃"
                            label: (portDesc && baseName.toLowerCase().indexOf(portDesc.toLowerCase()) === -1)
                                ? (baseName + " · " + portDesc)
                                : baseName
                            active: modelData === Pipewire.defaultAudioSink
                            onClicked: {
                                Pipewire.preferredDefaultAudioSink = modelData;
                                audioPortsRefreshTimer.restart();
                            }
                        }
                    }
                    Label {
                        visible: !!(audioCol.sinkInfo && audioCol.sinkInfo.ports && audioCol.sinkInfo.ports.length > 1)
                        text: "Output port"
                    }
                    Repeater {
                        model: (audioCol.sinkInfo && audioCol.sinkInfo.ports && audioCol.sinkInfo.ports.length > 1)
                            ? audioCol.sinkInfo.ports : []
                        delegate: Btn {
                            required property var modelData
                            icon: modelData.isHeadphone ? "󰋋" : "󰓃"
                            label: modelData.description
                            active: !!(audioCol.sinkInfo && audioCol.sinkInfo.activePort === modelData.name)
                            onClicked: { if (audioCol.sink && audioCol.sink.name) qp.setAudioPort(audioCol.sink.name, modelData.name); }
                        }
                    }

                    Label { text: "Microphone" }
                    RowLayout {
                        Layout.fillWidth: true
                        spacing: 10
                        Text {
                            readonly property bool m: !!(parent.parent.source && parent.parent.source.audio && parent.parent.source.audio.muted)
                            text: m ? "󰍭" : "󰍬"
                            color: m ? Theme.redText : qp.theme.fg
                            font.family: Theme.mono; font.pixelSize: 16
                            Hit {
                                name: "Mute microphone"; checkable: true; checked: parent.m; radius: Theme.radiusXs
                                onActivated: { const s = parent.parent.parent.source; if (s && s.audio) s.audio.muted = !s.audio.muted; }
                            }
                        }
                        Slider {
                            label: "Microphone volume"
                            value: (parent.parent.source && parent.parent.source.audio) ? parent.parent.source.audio.volume : 0
                            onMoved: v => { const s = parent.parent.source; if (s && s.audio) { s.audio.muted = false; s.audio.volume = v; } }
                        }
                        Text {
                            text: (parent.parent.source && parent.parent.source.audio) ? Math.round(parent.parent.source.audio.volume * 100) + "%" : "–"
                            color: qp.theme.muted; font.family: Theme.mono; font.pixelSize: Theme.textSm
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
                    MicLevelSection { shown: qp.section === "audio" }
                }

                // ===== Network: Wi-Fi | VPN | Tailscale | Wired (NetworkSection.qml) =====
                NetworkSection {
                    id: netSection
                    qp: qp
                    visible: qp.section === "network"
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
                            label: "Bluetooth"
                            visible: !!parent.parent.adapter
                            checked: !!(parent.parent.adapter && parent.parent.adapter.enabled)
                            onToggled: { const a = parent.parent.adapter; if (a) a.enabled = !a.enabled; }
                        }
                    }
                    ObState { visible: !parent.adapter; kind: "empty"; icon: "󰂲"; title: "No Bluetooth adapter found"; hint: "Plug one in and it appears here." }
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
                            color: parent.parent.pct <= 15 ? Theme.redText : qp.theme.fg
                            font.family: Theme.font; font.pixelSize: 22; font.bold: true
                        }
                        Text {
                            readonly property var d: parent.parent.dev
                            readonly property bool charging: !!d && d.state === UPowerDeviceState.Charging
                            text: !d ? "" : charging
                                ? ("Charging" + (qp.fmtTime(d.timeToFull) ? " · full in " + qp.fmtTime(d.timeToFull) : ""))
                                : (d.state === UPowerDeviceState.FullyCharged ? "Fully charged"
                                : ("On battery" + (qp.fmtTime(d.timeToEmpty) ? " · " + qp.fmtTime(d.timeToEmpty) + " left" : "")))
                            color: qp.theme.muted
                            font.family: Theme.font; font.pixelSize: Theme.textSm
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

                    // ----- Cooling: how hard the fans work (obuntu-cooling) -----
                    ColumnLayout {
                        id: coolCol
                        visible: !!qp.cool && qp.cool.supported
                        Layout.fillWidth: true
                        spacing: 4
                        readonly property var cur: qp.cool ? qp.cool.mode : ""
                        Label { text: "Fan mode" }
                        Repeater {
                            model: qp.cool ? qp.cool.options : []
                            delegate: Btn {
                                required property var modelData
                                visible: modelData.available
                                label: modelData.label
                                icon: ({ cool: "󰔄", balanced: "󰾅", quiet: "󰌪", performance: "󰓅" })[modelData.id]
                                active: coolCol.cur === modelData.id
                                enabled: !qp.coolBusy
                                onClicked: qp.coolSet(modelData.id)
                            }
                        }
                        Text {
                            Layout.fillWidth: true
                            readonly property var o: qp.cool ? qp.cool.options.find(x => x.id === coolCol.cur) : null
                            text: qp.coolBusy ? "Changing the fan mode…" : (o ? o.text : "")
                            wrapMode: Text.WordWrap
                            color: qp.theme.muted
                            font.family: Theme.font; font.pixelSize: Theme.textSm
                            Accessible.role: Accessible.StaticText
                            Accessible.name: "Cooling: " + (o ? o.label + ". " + o.text : "")
                        }
                        Text {
                            visible: !!qp.cool && (!!qp.cool.limit || !!qp.cool.separate)
                            Layout.fillWidth: true
                            text: [qp.cool && qp.cool.limit ? "The CPU never gets hotter than " + qp.cool.limit + " °C, in any mode." : "",
                                   qp.cool && qp.cool.separate ? "The power mode above doesn't change the fans." : ""].filter(x => x).join(" ")
                            wrapMode: Text.WordWrap
                            color: qp.theme.muted
                            font.family: Theme.font; font.pixelSize: Theme.textSm
                            Accessible.role: Accessible.StaticText
                            Accessible.name: text
                        }
                        // Why the mode is not what the person picked: an app holding it, or a power-profile change
                        ColumnLayout {
                            readonly property var ch: qp.cool ? qp.cool.changed : null
                            readonly property var held: qp.cool ? qp.cool.held_by : null
                            visible: !qp.coolBusy && (!!held || !!ch)
                            Layout.fillWidth: true
                            spacing: 2
                            Text {
                                Layout.fillWidth: true
                                text: parent.held
                                      ? parent.held.app + " asked for this mode for now" + (parent.held.reason ? " (" + parent.held.reason + ")" : "")
                                        + ". " + parent.held.back_to + " comes back when it finishes."
                                      : parent.ch
                                        ? "Switched from " + parent.ch.from_label + " at "
                                          + Qt.formatTime(new Date(parent.ch.at * 1000), "hh:mm")
                                          + " because the power profile was changed."
                                        : ""
                                wrapMode: Text.WordWrap
                                color: Theme.yellowText
                                font.family: Theme.font; font.pixelSize: Theme.textSm
                                Accessible.role: Accessible.StaticText
                                Accessible.name: text
                            }
                            Btn {
                                visible: !parent.held && !!parent.ch
                                icon: parent.ch ? ({ cool: "󰔄", balanced: "󰾅", quiet: "󰌪", performance: "󰓅" })[parent.ch.from] : ""
                                label: "Back to " + (parent.ch ? parent.ch.from_label : "")
                                enabled: !qp.coolBusy
                                onClicked: qp.coolSet(parent.ch.from)
                            }
                        }
                        Text {
                            Layout.fillWidth: true
                            readonly property var f: qp.cool ? qp.cool.fans : []
                            text: "CPU " + qp.tempText(qp.cool ? qp.cool.temps.cpu : null) + "  ·  Skin " + qp.tempText(qp.cool ? qp.cool.temps.skin : null)
                                  + (f.length ? "  ·  " + f.map(x => x.label + " " + x.rpm + " rpm").join("  ·  ") : "")
                            wrapMode: Text.WordWrap
                            color: qp.theme.fg
                            font.family: Theme.mono; font.pixelSize: Theme.textXs
                            Accessible.role: Accessible.StaticText
                            Accessible.name: "Temperatures and fan speeds: " + text
                        }
                        Text {
                            readonly property int cap: (qp.cool && qp.cool.cpu_perf_pct !== undefined && qp.cool.cpu_perf_pct !== null)
                                                       ? Number(qp.cool.cpu_perf_pct) : 100
                            visible: cap < 100
                            Layout.fillWidth: true
                            text: "CPU boost " + cap + "% (thermal protection)"
                            wrapMode: Text.WordWrap
                            color: qp.theme.muted
                            font.family: Theme.mono; font.pixelSize: Theme.textXs
                            Accessible.role: Accessible.StaticText
                            Accessible.name: text
                        }
                        Text {
                            visible: !!qp.cool && qp.cool.restart
                            Layout.fillWidth: true
                            text: "Restart to fully apply: the BIOS cooling mode changes at the next start."
                            wrapMode: Text.WordWrap
                            color: Theme.yellowText
                            font.family: Theme.font; font.pixelSize: Theme.textSm
                            Accessible.role: Accessible.StaticText
                            Accessible.name: text
                        }
                        Text {
                            visible: qp.coolError !== ""
                            Layout.fillWidth: true
                            text: qp.coolError
                            wrapMode: Text.WordWrap
                            color: Theme.redText
                            font.family: Theme.font; font.pixelSize: Theme.textSm
                            Accessible.role: Accessible.StaticText
                            Accessible.name: text
                        }

                        Label { text: "Background AI work" }
                        Repeater {
                            model: [{ id: "light", label: "Light", detail: "25% of the CPU" }, { id: "normal", label: "Normal", detail: "50%" }, { id: "full", label: "Full", detail: "no limit" }]
                            delegate: Btn {
                                required property var modelData
                                label: modelData.label
                                detail: modelData.detail
                                active: !!qp.cool && !!qp.cool.background && qp.cool.background.level === modelData.id
                                onClicked: qp.bgSet(modelData.id)
                            }
                        }
                        Text {
                            Layout.fillWidth: true
                            text: "Practice VMs, model training and local models run at low priority within this limit, and pause by themselves when the CPU stays above 86 °C."
                            wrapMode: Text.WordWrap
                            color: qp.theme.muted
                            font.family: Theme.font; font.pixelSize: Theme.textSm
                        }
                    }

                    // ----- Sleep: did it really sleep, and what did it cost -----
                    ColumnLayout {
                        id: sleepBox
                        visible: !!qp.sleepInfo && !!qp.sleepInfo.mode && (!!qp.sleepInfo.last || UPower.displayDevice.isLaptopBattery)
                        Layout.fillWidth: true
                        spacing: 2
                        readonly property var last: qp.sleepInfo ? qp.sleepInfo.last : null
                        Label { text: "Sleep" }
                        RowLayout {
                            visible: !!sleepBox.last
                            Layout.fillWidth: true
                            spacing: 10
                            Accessible.role: Accessible.StaticText
                            Accessible.name: sleepBox.last ? sleepBox.last.title + ". " + sleepBox.last.text + ". " + sleepBox.last.hint : ""
                            Text {
                                Layout.alignment: Qt.AlignTop
                                readonly property string v: sleepBox.last ? sleepBox.last.verdict : ""
                                text: v === "bad" || v === "fair" ? "󰀦" : v === "good" ? "󰄬" : "󰒲"
                                color: v === "bad" || v === "fair" ? Theme.yellowText : v === "good" ? Theme.greenText : qp.theme.muted
                                font.family: Theme.mono; font.pixelSize: 16
                            }
                            ColumnLayout {
                                Layout.fillWidth: true
                                spacing: 1
                                Text { Layout.fillWidth: true; text: sleepBox.last ? sleepBox.last.title : ""; color: qp.theme.fg; font.family: Theme.font; font.pixelSize: Theme.text; wrapMode: Text.WordWrap }
                                Text { Layout.fillWidth: true; text: sleepBox.last ? sleepBox.last.text : ""; color: qp.theme.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; wrapMode: Text.WordWrap }
                                Text { visible: text !== ""; Layout.fillWidth: true; text: sleepBox.last ? sleepBox.last.hint : ""; color: Theme.yellowText; font.family: Theme.font; font.pixelSize: Theme.textSm; wrapMode: Text.WordWrap }
                                Text {
                                    visible: !!qp.sleepInfo && qp.sleepInfo.recent.nights > 1
                                    Layout.fillWidth: true
                                    text: qp.sleepInfo ? qp.sleepInfo.recent.good + " of the last " + qp.sleepInfo.recent.nights + " were good" : ""
                                    color: qp.theme.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                                }
                            }
                        }
                        Text {
                            visible: !sleepBox.last
                            Layout.fillWidth: true
                            text: "Nothing measured yet. After the next sleep this shows how much battery it used" + (qp.sleepInfo && qp.sleepInfo.measures_depth ? " and how deeply the computer slept." : ".")
                            color: qp.theme.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; wrapMode: Text.WordWrap
                        }
                    }

                    Label { visible: qp.brightness >= 0; text: "Screen brightness" }
                    RowLayout {
                        visible: qp.brightness >= 0
                        Layout.fillWidth: true
                        spacing: 10
                        Text { text: "󰃠"; color: qp.theme.fg; font.family: Theme.mono; font.pixelSize: 16 }
                        Slider {
                            label: "Screen brightness"
                            value: qp.brightness
                            onMoved: v => {
                                const p = Math.max(5, Math.round(v * 100));
                                qp.brightness = p / 100;
                                Quickshell.execDetached(["obuntu-osd", "brightness", "set", String(p), "--quiet"]);
                            }
                        }
                        Text {
                            text: Math.round(qp.brightness * 100) + "%"
                            color: qp.theme.muted; font.family: Theme.mono; font.pixelSize: Theme.textSm
                            Layout.preferredWidth: 34
                            horizontalAlignment: Text.AlignRight
                        }
                    }

                    Label { visible: qp.kbdLevel >= 0; text: "Keyboard backlight" }
                    RowLayout {
                        visible: qp.kbdLevel >= 0
                        Layout.fillWidth: true
                        spacing: 10
                        Text { text: "󰌌"; color: qp.theme.fg; font.family: Theme.mono; font.pixelSize: 16 }
                        Slider {
                            label: "Keyboard backlight"
                            value: qp.kbdLevel
                            onMoved: v => {
                                const lvl = Math.round(v * qp.kbdMax);
                                qp.kbdLevel = qp.kbdMax > 0 ? lvl / qp.kbdMax : 0;
                                Quickshell.execDetached(["obuntu-osd", "kbd", "set", String(lvl), "--quiet"]);
                            }
                        }
                        Text {
                            text: qp.kbdLevel <= 0 ? "Off" : Math.round(qp.kbdLevel * qp.kbdMax) + "/" + qp.kbdMax
                            color: qp.theme.muted; font.family: Theme.mono; font.pixelSize: Theme.textSm
                            Layout.preferredWidth: 34
                            horizontalAlignment: Text.AlignRight
                        }
                    }
                }

                // ===== Task progress =====
                ColumnLayout {
                    visible: qp.section === "task"
                    Layout.fillWidth: true
                    spacing: 6
                    RowLayout {
                        Layout.fillWidth: true
                        Title { text: qp.taskTitle; elide: Text.ElideRight }
                        Text {
                            text: qp.taskState === "running" ? (qp.taskPct >= 0 ? Math.round(qp.taskPct) + "%" : "Working…") : qp.taskState === "done" ? "Done" : qp.taskState === "failed" ? "Failed" : ""
                            color: qp.taskState === "done" ? Theme.greenText : qp.taskState === "failed" ? Theme.redText : qp.theme.muted
                            font.family: Theme.font; font.pixelSize: Theme.textSm; font.bold: true
                        }
                    }
                    // Same thin bar as the top-bar chip: filled to the last NN% printed,
                    // or a slow pulse when the task doesn't say how far it is
                    Rectangle {
                        visible: qp.taskState === "running"
                        Layout.fillWidth: true
                        implicitHeight: 3; radius: 2; color: qp.theme.border
                        Rectangle {
                            height: 3; radius: 2; color: qp.theme.accent
                            width: qp.taskPct >= 0 ? parent.width * qp.taskPct / 100 : parent.width
                            SequentialAnimation on opacity {
                                running: qp.taskState === "running" && qp.taskPct < 0 && qp.section === "task" && !Theme.reduceMotion
                                loops: Animation.Infinite
                                NumberAnimation { to: 0.3; duration: Theme.pulse / 2; easing.type: Easing.InOutSine }
                                NumberAnimation { to: 1; duration: Theme.pulse / 2; easing.type: Easing.InOutSine }
                            }
                        }
                    }
                    Label {
                        visible: qp.taskQueue.length > 0
                        text: "Next: " + qp.taskQueue.map(t => t.title).join(", ")
                        Layout.topMargin: 0
                        elide: Text.ElideRight
                    }
                    // Secret entry (API key / password), passed via environment only
                    ColumnLayout {
                        visible: qp.taskState === "input"
                        Layout.fillWidth: true
                        spacing: 6
                        Label { text: qp.taskSecretLabel; Layout.topMargin: 0 }
                        Rectangle {
                            Layout.fillWidth: true
                            implicitHeight: 30
                            radius: Theme.radiusSm
                            color: qp.theme.surface
                            border.width: secretIn.activeFocus ? Theme.focusWidth : 1
                            border.color: secretIn.activeFocus ? Theme.focusRing : qp.theme.border
                            TextInput {
                                id: secretIn
                                activeFocusOnTab: true
                                Accessible.role: Accessible.EditableText
                                Accessible.passwordEdit: true
                                Accessible.name: qp.taskSecretLabel
                                anchors.fill: parent
                                anchors.leftMargin: 8; anchors.rightMargin: 8
                                verticalAlignment: TextInput.AlignVCenter
                                echoMode: TextInput.Password
                                color: qp.theme.fg
                                font.family: Theme.font; font.pixelSize: Theme.textMd
                                clip: true
                                onVisibleChanged: if (visible) { text = ""; forceActiveFocus(); }
                                Keys.onReturnPressed: secretGo.clicked()
                            }
                        }
                        Btn {
                            id: secretGo
                            label: "Continue"; icon: "󰄬"; tint: qp.theme.accent
                            onClicked: if (secretIn.text.length > 0) { const s = secretIn.text; secretIn.text = ""; qp.startTask(s); }
                        }
                    }
                    // Sign-in: where we are, the device code to type, and the CLI's questions
                    Text {
                        visible: qp.taskInteractive && qp.taskStatus !== ""
                        Layout.fillWidth: true
                        text: qp.taskStatus
                        color: qp.taskState === "failed" ? Theme.redText : qp.taskState === "done" ? Theme.greenText : qp.theme.fg
                        font.family: Theme.font; font.pixelSize: Theme.textMd; font.bold: true
                        wrapMode: Text.WordWrap
                    }
                    RowLayout {
                        visible: qp.taskInteractive && qp.taskCode !== "" && qp.taskState === "running"
                        Layout.fillWidth: true
                        spacing: 8
                        Label { text: "Code to enter on the page:" }
                        Text {
                            text: qp.taskCode
                            color: qp.theme.accent
                            font.family: Theme.mono; font.pixelSize: 16; font.bold: true
                            Layout.fillWidth: true
                        }
                        Btn {
                            Layout.fillWidth: false; Layout.preferredWidth: 84
                            icon: "󰆏"; label: "Copy"; tint: qp.theme.accent
                            onClicked: Quickshell.execDetached(["wl-copy", "--", qp.taskCode])
                        }
                    }
                    ColumnLayout {
                        visible: qp.taskInteractive && qp.taskAsk !== "" && qp.taskState === "running"
                        Layout.fillWidth: true
                        spacing: 6
                        Label { text: qp.taskAsk; wrapMode: Text.WordWrap; Layout.fillWidth: true; elide: Text.ElideNone }
                        Rectangle {
                            Layout.fillWidth: true
                            implicitHeight: 30
                            radius: Theme.radiusSm
                            color: qp.theme.surface
                            border.width: askIn.activeFocus ? Theme.focusWidth : 1
                            border.color: askIn.activeFocus ? Theme.focusRing : qp.theme.border
                            TextInput {
                                id: askIn
                                activeFocusOnTab: true
                                Accessible.role: Accessible.EditableText
                                Accessible.name: qp.taskAsk
                                anchors.fill: parent
                                anchors.leftMargin: 8; anchors.rightMargin: 8
                                verticalAlignment: TextInput.AlignVCenter
                                color: qp.theme.fg
                                font.family: Theme.mono; font.pixelSize: Theme.textMd
                                clip: true
                                onVisibleChanged: if (visible) { text = ""; forceActiveFocus(); }
                                Keys.onReturnPressed: askGo.clicked()
                            }
                        }
                        Btn {
                            id: askGo
                            label: "Send"; icon: "󰄬"; tint: qp.theme.accent
                            onClicked: {
                                if (!taskProc.running) return;
                                taskProc.write(askIn.text + "\n");
                                askIn.text = "";
                                qp.taskAsk = "";
                            }
                        }
                    }
                    Rectangle {
                        visible: qp.taskState !== "input"
                        Layout.fillWidth: true
                        implicitHeight: Math.min(qp.taskInteractive ? 110 : 260, logText.implicitHeight + 16)
                        radius: Theme.radiusSm
                        color: qp.theme.surface
                        clip: true
                        // Scroll back through the whole output; follows new lines while at the bottom
                        Flickable {
                            id: logFlick
                            anchors.fill: parent
                            anchors.margins: 8
                            contentHeight: logText.implicitHeight
                            boundsBehavior: Flickable.StopAtBounds
                            property bool follow: true
                            onMovementEnded: follow = contentY >= contentHeight - height - 4
                            onContentHeightChanged: if (follow) contentY = Math.max(0, contentHeight - height)
                            Text {
                                id: logText
                                width: logFlick.width
                                text: qp.taskLines.length ? qp.taskLines.join("\n") : "Starting…"
                                color: qp.theme.muted
                                font.family: Theme.mono; font.pixelSize: Theme.textXs
                                wrapMode: Text.WrapAnywhere
                            }
                        }
                    }
                    Label {
                        visible: qp.taskState === "done" && qp.taskDoneHint !== ""
                        text: qp.taskDoneHint
                        color: Theme.greenText
                        wrapMode: Text.WordWrap; elide: Text.ElideNone
                    }
                    Btn {
                        visible: qp.taskUrl !== "" && qp.taskState === "running"
                        icon: "󰖟"; label: qp.taskInteractive ? "Open sign-in page again" : "Open sign-in page"; tint: qp.theme.accent
                        onClicked: Quickshell.execDetached(["xdg-open", qp.taskUrl])
                    }
                    Btn {
                        visible: qp.taskInteractive && qp.taskUrl !== "" && qp.taskState === "running"
                        icon: "󰆏"; label: "Copy link (to use another browser)"; tint: qp.theme.muted
                        onClicked: Quickshell.execDetached(["wl-copy", "--", qp.taskUrl])
                    }
                    Btn {
                        visible: qp.taskInteractive && qp.taskState === "running"
                        icon: "󰜺"; label: "Cancel sign-in"; tint: qp.theme.muted
                        // SIGTERM the helper itself (the bash wrappers around it then report the result)
                        onClicked: Quickshell.execDetached(["pkill", "-TERM", "-f", "^[^ ]*python3[^ ]* [^ ]*obuntu-ai-signin "])
                    }
                    Btn {
                        visible: qp.taskState === "failed"
                        icon: "󰧑"; label: "Ask AI what went wrong"; tint: qp.theme.accent
                        onClicked: qp.askAiTask()
                    }
                    Btn {
                        icon: qp.taskState === "running" ? "󰘕" : "󰅖"
                        // Success shows briefly in the top bar; a failure stays red there
                        // (and sends one notification), so "Hide" promises only that
                        label: qp.taskState === "running" ? "Hide (keeps running in the top bar)"
                             : qp.taskState === "input" ? "Cancel" : "Close"
                        tint: qp.theme.muted
                        onClicked: { if (qp.taskState === "input") qp.cancelTaskInput(); qp.close(); }
                    }
                }

                // ===== Tailscale =====
                ColumnLayout {
                    visible: qp.section === "tailscale"
                    Layout.fillWidth: true
                    spacing: 4
                    // Tailscale is a tab of the Network panel
                    NetTabs {
                        qp: qp
                        airplane: netSection.airplane
                        onAirplaneToggled: netSection.setAirplane()
                    }
                    RowLayout {
                        Layout.fillWidth: true
                        Title { text: "Tailscale" }
                        Toggle {
                            label: "Tailscale"
                            visible: qp.tsInstalled && qp.tsBackend !== "NeedsLogin" && qp.tsBackend !== "NoState"
                            checked: qp.tsBackend === "Running"
                            onToggled: {
                                if (qp.tsBackend === "Running") qp.runTask("Disconnecting Tailscale", ["bash", "-c", "tailscale down || pkexec tailscale down"]);
                                else qp.runTask("Connecting Tailscale", ["bash", "-c", "tailscale up || pkexec tailscale up --operator=" + qp.userName]);
                            }
                        }
                    }
                    Label {
                        visible: !qp.tsInstalled
                        text: "Tailscale links your devices into a private network, so you can reach this PC from your phone or laptop anywhere and share files between them."
                        wrapMode: Text.WordWrap; elide: Text.ElideNone
                    }
                    Btn {
                        visible: !qp.tsInstalled
                        icon: "󰇚"; label: "Install Tailscale"; tint: qp.theme.accent
                        onClicked: qp.runTask("Installing Tailscale", ["pkexec", "/usr/local/bin/obuntu-tailscale", "install"],
                                              { doneHint: "Installed. Next: sign in.", after: code => { if (code === 0) qp.tsUp(); } })
                    }
                    Btn {
                        visible: qp.tsInstalled && (qp.tsBackend === "NeedsLogin" || qp.tsBackend === "NoState")
                        icon: "󰍂"; label: "Sign in to Tailscale"; tint: qp.theme.accent
                        onClicked: qp.tsUp()
                    }
                    Label {
                        visible: qp.tsBackend === "Running" && !!qp.tsSelf
                        text: qp.tsSelf ? ("This PC: " + (qp.tsSelf.HostName || "") + "  ·  " + ((qp.tsSelf.TailscaleIPs && qp.tsSelf.TailscaleIPs[0]) || "")) : ""
                    }
                    Label { visible: qp.tsInstalled && qp.tsAccounts.length > 0; text: "Accounts" }
                    Repeater {
                        model: qp.tsInstalled ? qp.tsAccounts : []
                        delegate: RowLayout {
                            id: acct
                            required property var modelData
                            Layout.fillWidth: true
                            spacing: 4
                            Btn {
                                Layout.fillWidth: true
                                icon: "󰀄"; label: qp.tsAccountName(acct.modelData); active: !!acct.modelData.selected
                                detail: acct.modelData.selected ? "in use" : "switch"
                                onClicked: if (!acct.modelData.selected)
                                    qp.runTask("Switching to " + qp.tsAccountName(acct.modelData), ["obuntu-tailscale", "switch-account", acct.modelData.id])
                            }
                            ObButton {
                                visible: !acct.modelData.selected
                                text: "Remove"; kind: "ghost"; implicitHeight: 28
                                accessibleName: "Remove the account " + qp.tsAccountName(acct.modelData)
                                onClicked: { Quickshell.execDetached(["obuntu-tailscale", "remove-account", acct.modelData.id, qp.tsAccountName(acct.modelData)]); qp.close(); }
                            }
                        }
                    }
                    Btn {
                        visible: qp.tsInstalled && qp.tsAccounts.length > 0
                        icon: "󰐕"; label: "Add another account"
                        onClicked: qp.runTask("Adding a Tailscale account", ["obuntu-tailscale", "add-account"],
                                              { doneHint: "Signed in. The new account is in use; your other accounts are kept." })
                    }
                    Label {
                        visible: qp.tsAccounts.length > 1
                        text: "Main accounts switch one at a time. To keep two or more connected at once, add an isolated extra account below."
                        wrapMode: Text.WordWrap; elide: Text.ElideNone
                    }
                    Label { visible: qp.tsInstalled; text: "Extra accounts (connected at the same time)" }
                    Repeater {
                        model: qp.tsInstalled ? qp.tsMulti : []
                        delegate: RowLayout {
                            id: mprof
                            required property var modelData
                            Layout.fillWidth: true
                            spacing: 4
                            Btn {
                                Layout.fillWidth: true
                                icon: "󰌘"
                                label: mprof.modelData.label || mprof.modelData.slug
                                active: mprof.modelData.backend === "Running"
                                detail: mprof.modelData.ip ? (mprof.modelData.ip + " · :" + mprof.modelData.socks_port) : (mprof.modelData.running ? mprof.modelData.backend : "off")
                                onClicked: {
                                    if (mprof.modelData.running)
                                        qp.runTask("Stopping " + (mprof.modelData.label || mprof.modelData.slug), ["obuntu-tailscale", "multi", "down", mprof.modelData.slug]);
                                    else
                                        qp.runTask("Connecting " + (mprof.modelData.label || mprof.modelData.slug), ["obuntu-tailscale", "multi", "up", mprof.modelData.slug]);
                                }
                            }
                            ObButton {
                                visible: mprof.modelData.backend === "Running"
                                text: "Proxy"; kind: "ghost"; implicitHeight: 28
                                accessibleName: "Copy proxy address for " + (mprof.modelData.label || mprof.modelData.slug)
                                onClicked: {
                                    Quickshell.execDetached(["wl-copy", mprof.modelData.socks_proxy || ("socks5h://127.0.0.1:" + mprof.modelData.socks_port)]);
                                    Quickshell.execDetached(["notify-send", "-a", "Tailscale", "Copied proxy address", mprof.modelData.socks_proxy || ""]);
                                }
                            }
                            ObButton {
                                text: "Remove"; kind: "ghost"; implicitHeight: 28
                                accessibleName: "Remove isolated profile " + (mprof.modelData.label || mprof.modelData.slug)
                                onClicked: qp.runTask("Removing " + (mprof.modelData.label || mprof.modelData.slug), ["obuntu-tailscale", "multi", "remove", mprof.modelData.slug])
                            }
                        }
                    }
                    Btn {
                        visible: qp.tsInstalled
                        icon: "󰌘"; label: "Connect another account at the same time"
                        onClicked: { Quickshell.execDetached(["obuntu-tailscale", "multi", "add-gui"]); qp.close(); }
                    }
                    Label { visible: qp.tsBackend === "Running"; text: "Devices (click to copy address)" }
                    Label { visible: qp.tsBackend === "Running" && qp.tsPeers.length === 0; text: "No other devices yet. Install Tailscale on your phone or laptop and sign in with the same account." ; wrapMode: Text.WordWrap; elide: Text.ElideNone }
                    Repeater {
                        model: qp.tsBackend === "Running" ? qp.tsPeers.slice(0, 10) : []
                        delegate: Btn {
                            required property var modelData
                            icon: qp.osIcon(modelData.os)
                            label: modelData.name
                            detail: modelData.online ? modelData.ip : "offline"
                            tint: modelData.online ? qp.theme.fg : qp.theme.muted
                            onClicked: {
                                Quickshell.execDetached(["wl-copy", modelData.ip]);
                                Quickshell.execDetached(["notify-send", "-a", "Tailscale", "Copied " + modelData.ip, modelData.name]);
                            }
                        }
                    }
                    Label { visible: qp.tsBackend === "Running" && qp.tsPeers.some(p => p.exitOption); text: "Exit node (route internet through another device)" }
                    Btn {
                        visible: qp.tsBackend === "Running" && qp.tsPeers.some(p => p.exitOption)
                        icon: "󰒍"; label: "Off"; active: !qp.tsHasExit
                        onClicked: qp.runTask("Turning exit node off", ["tailscale", "set", "--exit-node="])
                    }
                    Repeater {
                        model: qp.tsBackend === "Running" ? qp.tsPeers.filter(p => p.exitOption) : []
                        delegate: Btn {
                            required property var modelData
                            icon: "󰖂"; label: modelData.name; active: modelData.exitNode
                            onClicked: qp.runTask("Routing via " + modelData.name, ["tailscale", "set", "--exit-node=" + modelData.ip])
                        }
                    }
                    Sep { visible: qp.tsBackend === "Running" }
                    Btn {
                        visible: qp.tsBackend === "Running"
                        icon: "󰕒"; label: "Share files with your devices"
                        onClicked: qp.section = "share"
                    }
                }

                // ===== Share (Taildrop) =====
                ColumnLayout {
                    visible: qp.section === "share"
                    Layout.fillWidth: true
                    spacing: 4
                    Title { text: "Share" }
                    Label {
                        visible: qp.tsBackend !== "Running"
                        text: "Sharing sends files straight to your own phones and computers over Tailscale. Set up Tailscale first."
                        wrapMode: Text.WordWrap; elide: Text.ElideNone
                    }
                    Btn {
                        visible: qp.tsBackend !== "Running"
                        icon: "󰖂"; label: "Set up Tailscale"; tint: qp.theme.accent
                        onClicked: qp.section = "tailscale"
                    }
                    Btn {
                        visible: qp.tsBackend === "Running"
                        icon: "󰈔"
                        label: qp.shareFile === "" ? "Choose a file to send…" : qp.shareFile.split("/").pop()
                        detail: qp.shareFile === "" ? "" : "change"
                        active: qp.shareFile !== ""
                        onClicked: if (!pickProc.running) pickProc.running = true
                    }
                    Label { visible: qp.tsBackend === "Running" && qp.shareFile !== ""; text: "Send to" }
                    Repeater {
                        model: (qp.tsBackend === "Running" && qp.shareFile !== "") ? qp.tsPeers.filter(p => p.online) : []
                        delegate: Btn {
                            required property var modelData
                            icon: qp.osIcon(modelData.os); label: modelData.name
                            onClicked: qp.sendTo(modelData)
                        }
                    }
                    Label {
                        visible: qp.tsBackend === "Running" && qp.shareFile !== "" && !qp.tsPeers.some(p => p.online)
                        text: "None of your other devices are online right now."
                    }
                    Btn {
                        visible: qp.tsBackend === "Running"
                        icon: "󰇚"; label: "Receive files"
                        detail: "~/Downloads/Taildrop"
                        onClicked: qp.runTask("Receiving files", ["obuntu-tailscale", "receive"],
                                              { doneHint: "Files saved to Downloads/Taildrop; clipboard items copied to your Taildrop inbox." })
                    }
                    Sep {}
                    Btn {
                        icon: "󰐲"; label: "Show clipboard as QR code"
                        onClicked: if (!qrProc.running) qrProc.running = true
                    }
                    Image {
                        visible: qp.qrPath !== ""
                        Layout.alignment: Qt.AlignHCenter
                        Layout.preferredWidth: 200
                        Layout.preferredHeight: 200
                        fillMode: Image.PreserveAspectFit
                        cache: false
                        smooth: false
                        source: qp.qrPath !== "" ? ("file://" + qp.qrPath + "?" + qp.qrRev) : ""
                    }
                }

                // ===== Voice =====
                ColumnLayout {
                    visible: qp.section === "voice"
                    Layout.fillWidth: true
                    spacing: Theme.space2 - 2
                    Title { text: "Voice" }
                    Text {
                        Layout.fillWidth: true
                        text: "Speak to type in text boxes or ask Obuntu to do things — everything stays on this computer."
                        color: qp.theme.muted
                        font.family: Theme.font
                        font.pixelSize: Theme.textSm
                        wrapMode: Text.WordWrap
                    }
                    ObButton {
                        visible: !qp.voiceInstalled
                        Layout.fillWidth: true
                        Layout.topMargin: Theme.space1
                        implicitHeight: Theme.rowH
                        kind: "primary"
                        icon: "󰇚"
                        text: "Set up voice (~300 MB)"
                        description: "Installs local speech recognition on this computer"
                        onClicked: qp.runTask("Installing voice recognition", ["obuntu-install-item", "whisper"],
                                              { doneHint: "Installed. Press Alt+Space anytime to talk to Obuntu." })
                    }
                    ObButton {
                        visible: qp.voiceInstalled
                        Layout.fillWidth: true
                        Layout.topMargin: Theme.space1
                        implicitHeight: Theme.rowH
                        readonly property bool live: qp.voiceListening || qp.voiceState === "active" || qp.voiceState === "live-streaming"
                        kind: live ? "danger" : "primary"
                        icon: live ? "󰍭" : "󰍬"
                        text: live ? "Listening… (tap to stop)" : "Talk to Obuntu  ·  Alt+Space"
                        description: "Types in text boxes or controls your PC automatically"
                        onClicked: { qp.close(); qp.run("obuntu-dictate toggle"); }
                    }
                    Text {
                        visible: qp.voiceInstalled
                        Layout.fillWidth: true
                        text: "Types in text boxes or controls your PC automatically."
                        color: qp.theme.muted
                        font.family: Theme.font
                        font.pixelSize: Theme.textXs
                        wrapMode: Text.WordWrap
                    }
                    Rectangle {
                        visible: qp.voiceHave
                        Layout.fillWidth: true
                        Layout.topMargin: Theme.space1
                        implicitHeight: voiceTogglesCol.implicitHeight + Theme.space3 * 2
                        radius: Theme.radius
                        color: qp.theme.surface
                        border.color: qp.theme.border
                        border.width: 1
                        ColumnLayout {
                            id: voiceTogglesCol
                            anchors.left: parent.left
                            anchors.right: parent.right
                            anchors.top: parent.top
                            anchors.margins: Theme.space3
                            spacing: Theme.space2
                            SwitchRow {
                                Layout.topMargin: 0
                                text: "Hands-free (\"Hey Obuntu\")"
                                sub: qp.voiceAlwaysOn ? "On · listens quietly on this computer only" : "Say \"Hey Obuntu\" without touching the keyboard"
                                checked: qp.voiceAlwaysOn
                                onToggled: { qp.voiceAlwaysOn = !qp.voiceAlwaysOn; qp.voiceRun(["obuntu-voice", "always-on", qp.voiceAlwaysOn ? "on" : "off"]); }
                            }
                            Rectangle { Layout.fillWidth: true; implicitHeight: 1; color: qp.theme.border }
                            SwitchRow {
                                Layout.topMargin: 0
                                text: "Speak replies aloud"
                                sub: qp.voiceSpeakReplies
                                     ? (qp.voiceSpeakInstalled ? "On · reads answers aloud on this computer" : "On · install the voice model in Options to hear replies")
                                     : "Have Obuntu read its answers out loud"
                                checked: qp.voiceSpeakReplies
                                onToggled: { qp.voiceSpeakReplies = !qp.voiceSpeakReplies; qp.voiceRun(["obuntu-voice", "set", "speak_replies", qp.voiceSpeakReplies ? "on" : "off"]); }
                            }
                        }
                    }
                    Sep {}
                    Btn {
                        icon: "󰚩"; label: "Open Pilot assistant"; detail: "Super+Alt+P"; tint: qp.theme.accent
                        onClicked: { qp.close(); Quickshell.execDetached(["qs", "-p", "/usr/share/obuntu/quickshell/shell.qml", "ipc", "call", "pilot", "open"]); }
                    }
                    Btn {
                        icon: "󰀄"; label: "Manage voices & train my voice"
                        onClicked: { qp.close(); Quickshell.execDetached(["obuntu-voice-profiles"]); }
                    }
                    // Advanced voice models & engine selector (collapsed by default; opens automatically while downloading/error)
                    RowLayout {
                        Layout.fillWidth: true
                        Layout.topMargin: Theme.space1
                        Text {
                            Layout.fillWidth: true
                            text: qp.vmAllSet ? "Local voice models ready" : "Voice models & engine"
                            color: qp.theme.muted
                            font.family: Theme.font
                            font.pixelSize: Theme.textSm
                            elide: Text.ElideRight
                        }
                        ObButton {
                            visible: !qp.vmAllSet && !!qp.vmData.roles && !qp.voiceShowAdvanced
                            implicitHeight: Theme.chipH + 2; kind: "secondary"; icon: "󰁨"
                            text: qp.vmBusy === "setup" ? "Setting up…" : "Set up"
                            enabled_: qp.vmBusy === ""
                            onClicked: qp.vmRun("setup", ["setup"])
                        }
                        ObButton {
                            implicitHeight: Theme.chipH + 2
                            kind: "ghost"
                            text: (qp.voiceShowAdvanced || qp.vmBusy !== "" || qp.vmError !== "") ? "Options ▴" : "Options ▾"
                            accessibleName: "Toggle voice models and engine options"
                            onClicked: qp.voiceShowAdvanced = !qp.voiceShowAdvanced
                        }
                    }
                    ColumnLayout {
                        visible: qp.voiceShowAdvanced || qp.vmBusy !== "" || qp.vmError !== ""
                        Layout.fillWidth: true
                        spacing: Theme.space1
                        Label { visible: qp.voiceHave; text: "Alt+Space uses" }
                        Choice {
                            visible: qp.voiceHave
                            label: "Alt+Space uses"
                            options: [{ value: "voice", label: "Obuntu Voice" }]
                                     .concat(qp.owInstalled || qp.altSpace === "openwhispr" ? [{ value: "openwhispr", label: "OpenWhispr" }] : [])
                                     .concat([{ value: "builtin", label: "Basic Whisper" }])
                            value: qp.altSpace
                            onPicked: v => { if (v !== qp.altSpace) { qp.altSpace = v; qp.voiceRun(["obuntu-dictate", "backend", v]); } }
                        }
                        // ----- Voice models: three roles that work together, picked for this PC -----
                        RowLayout {
                            Layout.fillWidth: true
                            Layout.topMargin: Theme.space2
                            Label { Layout.topMargin: 0; text: "Voice models" }
                            ObButton {
                                visible: !qp.vmAllSet && !!qp.vmData.roles
                                implicitHeight: Theme.chipH + 2; kind: "primary"; icon: "󰁨"
                                text: qp.vmBusy === "setup" ? "Setting up…" : "Set up recommended"
                                enabled_: qp.vmBusy === ""
                                onClicked: qp.vmRun("setup", ["setup"])
                            }
                        }
                        Text {
                            Layout.fillWidth: true
                            visible: !!qp.vmData.hardware
                            readonly property var h: qp.vmData.hardware || ({})
                            text: "This PC: " + Math.round(h.ram_gb || 0) + " GB RAM"
                                  + (h.gpu ? "  ·  " + h.gpu.replace(/^NVIDIA |^AMD |^Intel /, "").replace(/ Generation| Laptop GPU/g, "") + (h.vram_gb ? " " + h.vram_gb + " GB" : "") : "")
                                  + "  ·  " + (h.cpu_threads || "?") + " threads" + (h.on_battery ? "  ·  on battery" : "")
                            color: qp.theme.muted; font.family: Theme.font; font.pixelSize: Theme.textXs
                            elide: Text.ElideRight
                        }
                        Text {
                            Layout.fillWidth: true
                            visible: qp.vmError !== ""
                            text: qp.vmError
                            color: Theme.redText; font.family: Theme.font; font.pixelSize: Theme.textXs
                            wrapMode: Text.WordWrap
                        }
                        VmCard { role: "dictation"; roleLabel: "Dictation"; Layout.topMargin: Theme.space1 }
                        VmCard { role: "cleanup"; roleLabel: "Cleanup" }
                        VmCard { role: "assistant"; roleLabel: "Assistant" }
                    }
                }

                // ===== Performance (CPU / memory / GPU / top apps) =====
                ColumnLayout {
                    visible: qp.section === "perf"
                    Layout.fillWidth: true
                    spacing: 8
                    RowLayout {
                        Layout.fillWidth: true
                        Title { text: "Performance" }
                        Text {
                            text: qp.perf.uptime_s ? "up " + qp.fmtTime(qp.perf.uptime_s) : ""
                            color: qp.theme.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                        }
                    }
                    RowLayout {
                        Layout.fillWidth: true
                        spacing: 8
                        Stat {
                            label: "CPU"; value: qp.perf.cpu || 0
                            sub: (qp.perf.temp_c ? qp.perf.temp_c + "°C · " : "") + (qp.perf.cpus || "?") + " threads"
                            warn: (qp.perf.temp_c || 0) >= 90
                        }
                        Stat {
                            readonly property var m: qp.perf.mem || ({})
                            readonly property real usedMb: m.real_used_mb !== undefined ? m.real_used_mb : (m.used_mb || 0)
                            label: "Memory"
                            value: m.real_pct !== undefined ? m.real_pct : (m.pct || 0)
                            sub: m.total_mb ? ((usedMb / 1024).toFixed(1) + " of " + Math.round(m.total_mb / 1024) + " GB") : ""
                        }
                        // One tile per GPU (NVIDIA, AMD, Intel), discrete first
                        Repeater {
                            model: qp.perf.gpus || (qp.perf.gpu ? [qp.perf.gpu] : [])
                            Stat {
                                required property var modelData
                                readonly property var g: modelData
                                readonly property int n: (qp.perf.gpus || []).length
                                label: n > 1 ? (g.kind === "integrated" ? "GPU · built-in" : "GPU · " + (g.vendor === "nvidia" ? "NVIDIA" : g.vendor === "amd" ? "AMD" : "Intel")) : "GPU"
                                value: !g.asleep ? (g.util || 0) : 0
                                big: g.asleep ? "Off" : (g.util === null || g.util === undefined) ? "–" : ""
                                sub: g.asleep ? "asleep (saving power)"
                                    : ((g.temp_c ? g.temp_c + "°C · " : "")
                                       + (g.mem_total_mb ? (g.mem_used_mb / 1024).toFixed(1) + " of " + Math.round(g.mem_total_mb / 1024) + " GB"
                                          : g.freq_mhz ? g.freq_mhz + " MHz" : g.name))
                            }
                        }
                    }
                    // Compact Local AI headroom & kswapd reserve strip
                    Rectangle {
                        id: headroomStrip
                        readonly property var m: qp.perf.mem || ({})
                        readonly property var hr: m.model_headroom || null
                        visible: !!hr && ((hr.ram_avail_gib || 0) > 0 || (hr.gpu_free_gib || 0) > 0)
                        Layout.fillWidth: true
                        implicitHeight: headroomCol.implicitHeight + Theme.space2 * 2
                        radius: Theme.radiusMd
                        color: qp.theme.surface
                        ColumnLayout {
                            id: headroomCol
                            anchors.left: parent.left; anchors.right: parent.right; anchors.top: parent.top
                            anchors.margins: Theme.space2
                            spacing: 2
                            RowLayout {
                                Layout.fillWidth: true
                                spacing: Theme.space2
                                Text {
                                    Layout.fillWidth: true
                                    elide: Text.ElideRight
                                    text: {
                                        const h = headroomStrip.hr;
                                        if (!h) return "";
                                        const head = h.mode === "discrete"
                                            ? Number(h.gpu_free_gib || 0).toFixed(1) + " GB VRAM" + (h.gpu_asleep ? " (asleep)" : "") + " · " + Number(h.hybrid_gib || 0).toFixed(1) + " GB hybrid"
                                            : h.mode === "unified"
                                                ? Number(h.gpu_free_gib || 0).toFixed(1) + " GB unified GPU · " + Number(h.ram_avail_gib || 0).toFixed(1) + " GB RAM"
                                                : Number(h.ram_avail_gib || 0).toFixed(1) + " GB RAM available";
                                        return "Local AI headroom: " + head;
                                    }
                                    color: qp.theme.fg; font.family: Theme.font; font.pixelSize: Theme.textSm; font.weight: Font.Medium
                                }
                                Text {
                                    visible: !!headroomStrip.hr && (headroomStrip.hr.running_count || 0) > 0
                                    text: headroomStrip.hr ? (headroomStrip.hr.running_count + " loaded: " + (headroomStrip.hr.running_label || "")) : ""
                                    color: qp.theme.accent; font.family: Theme.mono; font.pixelSize: Theme.textXs
                                    elide: Text.ElideRight
                                    Layout.maximumWidth: 180
                                }
                            }
                            Text {
                                Layout.fillWidth: true
                                elide: Text.ElideRight
                                text: {
                                    const m = headroomStrip.m;
                                    const h = headroomStrip.hr;
                                    if (!h) return "";
                                    const parts = [];
                                    if (h.fit_summary) parts.push(h.fit_summary);
                                    if ((m.reserve_mb || 0) >= 512)
                                        parts.push((m.reserve_mb / 1024).toFixed(1) + " GB kswapd reserve");
                                    return parts.join(" · ");
                                }
                                color: qp.theme.muted; font.family: Theme.font; font.pixelSize: Theme.textXs
                            }
                        }
                    }
                    Label { text: "Apps using the most"; visible: perfApps.count > 0 }
                    ColumnLayout {
                    id: perfList
                    Layout.fillWidth: true
                    spacing: 0
                    HoverHandler { id: perfHover }
                    // Freeze the row order while the pointer or the keyboard is in the list
                    readonly property bool busy: perfHover.hovered || (win.visible && Theme.within(perfList, qpCard.Window.activeFocusItem))
                    onBusyChanged: qp.perfListBusy = busy
                    Repeater {
                        id: perfRep
                        model: perfApps
                        delegate: Item {
                            id: perfRow
                            required property string key
                            required property int index
                            readonly property string perfKey: key
                            readonly property int perfIndex: index
                            readonly property var modelData: qp.perfByName[key] || ({ name: key, cpu: 0, rss_mb: 0, count: 0, pids: [], procs: [], mine: false })
                            readonly property bool confirming: qp.perfConfirm === modelData.name
                            readonly property bool expanded: qp.perfOpen === modelData.name
                            function focusRow() { rowMa.forceActiveFocus(Qt.TabFocusReason); }
                            Layout.fillWidth: true
                            implicitHeight: 30 + (expanded ? procCol.implicitHeight + 6 : 0)
                            Rectangle {
                                anchors.fill: parent; radius: Theme.radiusMd
                                border.width: expanded ? 1 : 0; border.color: qp.theme.border
                                color: rowMa.containsMouse ? qp.theme.surface : "transparent"
                            }
                            Hit {
                                id: rowMa
                                anchors.fill: undefined
                                anchors { top: parent.top; left: parent.left; right: parent.right }
                                height: 30; radius: Theme.radiusMd; ringGap: -Theme.focusWidth
                                role: Accessible.ListItem
                                name: modelData.name + ", processor " + Math.round(modelData.cpu) + "%, memory " + modelData.rss_mb + " MB"
                                desc: modelData.mine ? (confirming ? "Press Delete again to end the app" : "Enter shows its processes, Delete ends it") : "Enter shows its processes"
                                deletable: modelData.mine
                                // Click to see the app's processes (tabs, GPU, network...)
                                onActivated: qp.perfOpen = expanded ? "" : modelData.name
                                onDeleted: endMa.activated()
                            }
                            RowLayout {
                                anchors { top: parent.top; left: parent.left; right: parent.right; leftMargin: 8; rightMargin: 6 }
                                height: 30
                                spacing: 10
                                Text {
                                    Layout.fillWidth: true
                                    text: (modelData.count > 1 ? (expanded ? "▾  " : "▸  ") : "    ") + modelData.name + (modelData.count > 1 ? "  ×" + modelData.count : "")
                                    color: qp.theme.fg; font.family: Theme.font; font.pixelSize: Theme.textMd
                                    elide: Text.ElideRight
                                }
                                Text {
                                    text: modelData.cpu.toFixed(modelData.cpu < 10 ? 1 : 0) + "%"
                                    Layout.preferredWidth: 40; horizontalAlignment: Text.AlignRight
                                    color: modelData.cpu >= 25 ? Theme.yellowText : qp.theme.muted
                                    font.family: Theme.mono; font.pixelSize: Theme.textSm
                                }
                                Text {
                                    text: modelData.rss_mb >= 1024 ? (modelData.rss_mb / 1024).toFixed(1) + " GB" : modelData.rss_mb + " MB"
                                    Layout.preferredWidth: 56; horizontalAlignment: Text.AlignRight
                                    color: qp.theme.muted; font.family: Theme.mono; font.pixelSize: Theme.textSm
                                }
                                // End app: own processes only, click twice
                                Rectangle {
                                    Layout.preferredWidth: confirming ? 64 : 26
                                    Layout.preferredHeight: 22
                                    radius: 11
                                    visible: modelData.mine && (rowMa.containsMouse || endMa.containsMouse || confirming || rowMa.activeFocus)
                                    color: confirming ? qp.theme.red : (endMa.containsMouse ? qp.theme.border : "transparent")
                                    Text {
                                        anchors.centerIn: parent
                                        text: confirming ? "End app" : "󰅖"
                                        color: confirming ? Theme.onRed : qp.theme.muted
                                        font.family: confirming ? "Inter" : "JetBrains Mono"; font.pixelSize: Theme.textSm
                                        font.bold: confirming
                                    }
                                    Hit {
                                        id: endMa
                                        activeFocusOnTab: false     // the row's Delete key does this
                                        name: "End " + modelData.name
                                        onActivated: {
                                            if (!confirming) { qp.perfConfirm = modelData.name; return; }
                                            if (!(modelData.pids || []).length) { qp.perfConfirm = ""; return; }
                                            Quickshell.execDetached(["kill", "-TERM"].concat(modelData.pids.map(p => String(p))));
                                            qp.perfConfirm = "";
                                            perfProc.running = true;
                                        }
                                    }
                                }
                                Item { Layout.preferredWidth: 26; visible: !(modelData.mine && (rowMa.containsMouse || endMa.containsMouse || confirming || rowMa.activeFocus)) }
                            }
                            Column {
                                id: procCol
                                visible: expanded
                                anchors { top: parent.top; topMargin: 30; left: parent.left; right: parent.right; leftMargin: 26; rightMargin: 38 }
                                spacing: 1
                                Repeater {
                                    model: expanded ? (modelData.procs || []) : []
                                    delegate: RowLayout {
                                        required property var modelData
                                        width: procCol.width
                                        spacing: 8
                                        Text {
                                            Layout.fillWidth: true
                                            text: modelData.label
                                            color: qp.theme.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                                            elide: Text.ElideRight
                                        }
                                        Text {
                                            text: modelData.cpu.toFixed(modelData.cpu < 10 ? 1 : 0) + "%"
                                            Layout.preferredWidth: 40; horizontalAlignment: Text.AlignRight
                                            color: modelData.cpu >= 25 ? Theme.yellowText : qp.theme.muted
                                            font.family: Theme.mono; font.pixelSize: Theme.textXs
                                        }
                                        Text {
                                            text: modelData.rss_mb >= 1024 ? (modelData.rss_mb / 1024).toFixed(1) + " GB" : modelData.rss_mb + " MB"
                                            Layout.preferredWidth: 56; horizontalAlignment: Text.AlignRight
                                            color: qp.theme.muted; font.family: Theme.mono; font.pixelSize: Theme.textXs
                                        }
                                    }
                                }
                                Text {
                                    visible: (modelData.more || 0) > 0
                                    text: "+ " + modelData.more + " smaller processes"
                                    color: qp.theme.muted; font.family: Theme.font; font.pixelSize: Theme.textXs
                                }
                            }
                        }
                    }
                    }
                    Text {
                        Layout.fillWidth: true
                        visible: (qp.perf.disk || null) !== null
                        text: qp.perf.disk ? ("Disk " + qp.perf.disk.pct + "% full · " + qp.perf.disk.free_gb + " GB free"
                            + ((qp.perf.mem && qp.perf.mem.swap_used_mb > 0) ? " · swap " + (qp.perf.mem.swap_used_mb / 1024).toFixed(1) + " GB" : "")) : ""
                        color: qp.theme.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                    }
                    RowLayout {
                        id: perfTail
                        Layout.fillWidth: true
                        spacing: 8
                        ObButton {
                            icon: "󰃢"; text: "Free memory"
                            onClicked: qp.runTask("Freeing memory", ["pkexec", "/bin/sh", "-c", "sync; echo 3 > /proc/sys/vm/drop_caches; echo 1 > /proc/sys/vm/compact_memory; free -h"],
                                                 { doneHint: "Cached files were released. Apps' own memory is unchanged: end an app above to free that." })
                        }
                        Item { Layout.fillWidth: true }
                        ObButton {
                            kind: "ghost"; icon: "󰄪"; text: "System monitor"
                            onClicked: { qp.close(); qp.run("xdg-terminal-exec btop 2>/dev/null || ghostty -e btop || foot btop"); }
                        }
                    }
                }

                // ===== Security =====
                ColumnLayout {
                    visible: qp.section === "security"
                    Layout.fillWidth: true
                    spacing: 6
                    readonly property var failing: (qp.diagState && qp.diagState.checks) ? qp.diagState.checks.filter(c => !c.pass) : []
                    readonly property int score: (qp.diagState && qp.diagState.score_pct !== undefined) ? qp.diagState.score_pct : -1
                    // Optional antivirus: its CE+ check when on, otherwise the "optional, off" note
                    readonly property string avText: {
                        const c = (qp.diagState && qp.diagState.checks) ? qp.diagState.checks.find(x => x.id === "AV-01") : null;
                        return c ? c.detail : "Optional antivirus: off";
                    }
                    Title { text: "Security" }
                    RowLayout {
                        Layout.fillWidth: true
                        spacing: 12
                        visible: parent.score >= 0
                        Text {
                            text: parent.parent.score + "%"
                            color: parent.parent.score >= 90 ? Theme.greenText : parent.parent.score >= 75 ? Theme.yellowText : Theme.redText
                            font.family: Theme.font; font.pixelSize: 26; font.bold: true
                        }
                        ColumnLayout {
                            Layout.fillWidth: true
                            spacing: 0
                            Text {
                                text: (qp.diagState.passed || 0) + " of " + (qp.diagState.total || 0) + " checks passing"
                                color: qp.theme.fg; font.family: Theme.font; font.pixelSize: Theme.textMd
                            }
                            Text {
                                Layout.fillWidth: true
                                text: (qp.diagState.pending_security || 0) > 0
                                    ? qp.diagState.pending_security + " security update" + (qp.diagState.pending_security > 1 ? "s" : "") + " waiting"
                                    : ((qp.diagState.pending_total || 0) > 0 ? qp.diagState.pending_total + " updates available" : "Up to date")
                                    + (qp.diagState.reboot_required ? " · restart needed" : "")
                                color: qp.theme.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                                elide: Text.ElideRight
                            }
                        }
                    }
                    ObRow {
                        icon: "󰒃"
                        label: "Security Center"
                        sublabel: "Every finding in plain words, its fix and what the fix changes"
                        chevron: true
                        onClicked: { qp.close(); Quickshell.execDetached(["obuntu-security", "center", "open", "overview"]); }
                    }
                    ObRow {
                        icon: "󰒃"
                        label: "Secure Boot"
                        sublabel: "Check it and set it up in one click"
                        chevron: true
                        onClicked: qp.section = "secureboot"
                    }
                    ObRow {
                        icon: "󰹑"
                        label: "Screen sharing"
                        sublabel: "Apps allowed to share without asking"
                        chevron: true
                        onClicked: qp.section = "screenshare"
                    }
                    ObRow {
                        icon: "󰀦"
                        label: "Problems"
                        sublabel: "Crashes and failed services, with safe fixes"
                        chevron: true
                        onClicked: qp.section = "problems"
                    }
                    ObRow {
                        icon: "󰯙"
                        label: "Malware protection"
                        sublabel: parent.avText
                        chevron: true
                        onClicked: qp.section = "malware"
                    }
                    Rectangle {
                        Layout.fillWidth: true
                        implicitHeight: pqcCol.implicitHeight + 2 * Theme.space2
                        radius: Theme.radiusMd
                        color: qp.theme.surface
                        border.width: 1
                        border.color: qp.theme.border
                        ColumnLayout {
                            id: pqcCol
                            anchors.fill: parent
                            anchors.margins: Theme.space2
                            spacing: Theme.space2
                            ObRow {
                                icon: "󰌾"
                                label: "Post-Quantum & Kernel"
                                sublabel: qp.pqcSummary
                                detail: "Report"
                                onClicked: qp.runTask("PQC & Kernel report", ["obuntu-security", "pqc", "status"],
                                                      { doneHint: "Audit complete." })
                            }
                            Choice {
                                label: "Post-Quantum & Kernel hardening mode"
                                value: qp.pqcMode
                                options: [
                                    { value: "balanced", label: "Balanced" },
                                    { value: "strict", label: "Strict" }
                                ]
                                onPicked: v => {
                                    if (v === qp.pqcMode) return;
                                    qp.runTask(
                                        "Switching PQC & Kernel to " + v,
                                        ["bash", "-lc", "obuntu-security pqc " + v + " && obuntu-security kernel " + v],
                                        { doneHint: "PQC & Kernel mode set to " + v + ".", after: () => { pqcProc.running = true; } }
                                    );
                                }
                            }
                        }
                    }
                    Label { visible: parent.failing.length > 0; text: "Needs attention" }
                    Repeater {
                        model: parent.failing
                        delegate: RowLayout {
                            id: failRow
                            required property var modelData
                            Layout.fillWidth: true
                            spacing: 6
                            ObRow {
                                icon: "󰀦"
                                tint: Theme.yellowText
                                label: failRow.modelData.fail_name || failRow.modelData.name     // the problem, not the goal
                                sublabel: failRow.modelData.detail || failRow.modelData.id
                                // Each problem goes straight to its fix, not a general report
                                onClicked: {
                                    const id = failRow.modelData.id || "";
                                    if (id === "CE-06") { sbSection.autoStart = true; qp.section = "secureboot"; }
                                    else if (id === "AV-01") qp.section = "malware";
                                    else if (id === "CE-03") qp.runTask("Installing updates", ["bash", "-lc", "OBUNTU_IN_PANEL=1 obuntu-update --now"], { doneHint: "Updates installed." });
                                    else if (id === "SY-01") qp.runTask("Fixing failed services", ["obuntu-security", "fix-all"], { doneHint: "Failed services fixed." });
                                    else if (id === "CE-02" || id === "CE-04" || id === "CE-05" || id === "VS-01" || id === "VS-04")
                                        qp.runTask("Fixing security issues", ["obuntu-security", "fix-all"], { doneHint: "Security fixes finished." });
                                    else { qp.close(); Quickshell.execDetached(["obuntu-security", "center", "open", "overview"]); }
                                }
                            }
                            // Secondary action: the row itself still goes straight to the fix
                            ObButton {
                                kind: "ghost"; icon: "󰧑"; text: "Ask AI"
                                accessibleName: "Ask AI about " + (failRow.modelData.fail_name || failRow.modelData.name)
                                onClicked: qp.askAiCheck(failRow.modelData)
                            }
                        }
                    }
                    RowLayout {
                        Layout.fillWidth: true
                        Layout.topMargin: 6
                        spacing: 8
                        ObButton {
                            visible: parent.parent.failing.length > 0 || (qp.diagState.pending_security || 0) > 0
                            kind: "primary"
                            icon: "󰒃"; text: "Fix all security issues"
                            accessibleName: "Fix all security issues in one click"
                            onClicked: qp.runTask("Fixing security issues", ["obuntu-security", "fix-all"],
                                                  { doneHint: "Security fixes finished." })
                        }
                        ObButton {
                            visible: (qp.diagState.pending_total || 0) > 0 && parent.parent.failing.length === 0 && (qp.diagState.pending_security || 0) === 0
                            kind: "secondary"
                            icon: "󰚰"; text: "Install updates"
                            onClicked: qp.runTask("Installing updates", ["bash", "-lc", "OBUNTU_IN_PANEL=1 obuntu-update --now"],
                                                  { doneHint: "Updates installed." })
                        }
                        Item { Layout.fillWidth: true }
                        ObButton {
                            kind: "ghost"; icon: "󰒃"; text: "Security Center"
                            accessibleName: "Open the Security Center: every finding, its fix and what the fix changes"
                            onClicked: { qp.close(); Quickshell.execDetached(["obuntu-security", "center", "open", "overview"]); }
                        }
                    }
                }

                // ===== Privacy & security > Secure Boot (SecureBootSection.qml) =====
                SecureBootSection {
                    id: sbSection
                    qp: qp
                    visible: qp.section === "secureboot"
                }

                // ===== Privacy & security > Screen sharing (ScreenShareSection.qml) =====
                ScreenShareSection {
                    qp: qp
                    visible: qp.section === "screenshare"
                }

                // ===== Connect > Phone companion (PhoneSection.qml) =====
                PhoneSection {
                    qp: qp
                    visible: qp.section === "phone"
                }

                // ===== Security > Problems (ProblemsSection.qml: Obuntu Doctor) =====
                ProblemsSection {
                    qp: qp
                    visible: qp.section === "problems"
                }

                // ===== Security > Malware protection (MalwareSection.qml) =====
                MalwareSection {
                    qp: qp
                    visible: qp.section === "malware"
                }

                // ===== Session (lock / suspend / log out / restart / shut down) =====
                ColumnLayout {
                    visible: qp.section === "session"
                    Layout.fillWidth: true
                    spacing: 10
                    RowLayout {
                        Layout.fillWidth: true
                        Title { text: qp.userName + "@" + qp.hostName }
                        Text {
                            text: "L  S  E  R  P keys"
                            color: qp.theme.muted; font.family: Theme.font; font.pixelSize: Theme.textXs
                        }
                    }
                    RowLayout {
                        Layout.fillWidth: true
                        spacing: 8
                        Repeater {
                            model: [
                                { key: "lock", icon: "󰌾", label: "Lock", cmd: "pidof hyprlock || hyprlock" },
                                { key: "suspend", icon: "󰒲", label: "Suspend", cmd: "systemctl suspend" },
                                { key: "logout", icon: "󰍃", label: "Log out", cmd: "hyprctl dispatch exit" },
                                { key: "reboot", icon: "󰜉", label: "Restart", cmd: "systemctl reboot" },
                                { key: "poweroff", icon: "󰐥", label: "Shut down", cmd: "systemctl poweroff" }
                            ]
                            delegate: Rectangle {
                                required property var modelData
                                readonly property bool armed: qp.confirmAction === modelData.key
                                Layout.fillWidth: true
                                implicitHeight: 84
                                radius: 12
                                color: armed ? (modelData.key === "poweroff" ? qp.theme.red : qp.theme.yellow)
                                     : (tileMa.containsMouse ? qp.theme.border : qp.theme.surface)
                                Behavior on color { ColorAnimation { duration: Theme.fast } }
                                Column {
                                    anchors.centerIn: parent
                                    spacing: 8
                                    Text {
                                        anchors.horizontalCenter: parent.horizontalCenter
                                        text: modelData.icon
                                        color: armed ? Theme.onRed : qp.theme.fg
                                        font.family: Theme.mono; font.pixelSize: 24
                                    }
                                    Text {
                                        anchors.horizontalCenter: parent.horizontalCenter
                                        text: armed ? "Click again" : modelData.label
                                        color: armed ? Theme.onRed : qp.theme.fg
                                        font.family: Theme.font; font.pixelSize: Theme.textSm; font.bold: armed
                                    }
                                }
                                Hit {
                                    id: tileMa
                                    radius: 12
                                    name: armed ? modelData.label + ": press again to confirm" : modelData.label
                                    desc: "Key " + ({ lock: "L", suspend: "S", logout: "E", reboot: "R", poweroff: "P" })[modelData.key]
                                    onActivated: qp.sysAction(modelData.key, modelData.cmd)
                                }
                            }
                        }
                    }
                    Text {
                        Layout.fillWidth: true
                        text: qp.confirmAction !== "" ? "Unsaved work in open apps will be lost." : ""
                        visible: text !== ""
                        horizontalAlignment: Text.AlignHCenter
                        color: qp.theme.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                    }
                }

                // ===== Window title bars & moving =====
                ColumnLayout {
                    visible: qp.section === "titlebars"
                    Layout.fillWidth: true
                    spacing: 4
                    readonly property bool on: qp.tb.enabled !== false
                    readonly property var btns: (qp.tb.buttons !== undefined ? qp.tb.buttons : "close,minimise,maximise").split(",").filter(b => b)
                    function setBtn(b, want) {
                        const order = ["close", "minimise", "maximise", "float"];
                        const cur = btns.filter(x => x !== b);
                        if (want) cur.push(b);
                        qp.tbSetKey("buttons", order.filter(x => cur.indexOf(x) >= 0).join(","));
                    }
                    Title { text: "Windows" }
                    Label { text: "Window layout" }
                    Choice {
                        label: "Window layout"
                        options: [
                            { value: "freedom", label: "Freedom" },
                            { value: "stacked", label: "Stacked" },
                            { value: "tiling",  label: "Tiling" },
                            { value: "master",  label: "Master" }
                        ]
                        value: qp.winLayout
                        onPicked: v => qp.setWinLayout(v)
                    }
                    Text {
                        Layout.fillWidth: true
                        wrapMode: Text.WordWrap
                        text: qp.winLayout === "freedom"
                            ? "Floating overlays like macOS, Windows & ChromeOS. Snap with Super+Ctrl+arrows."
                            : qp.winLayout === "stacked"
                            ? "Tabbed full-area stack. Switch tabs with Super+Alt+Tab; Super+G toggles grouping."
                            : qp.winLayout === "master"
                            ? "One primary master pane with a side stack."
                            : "Automatic split panes (dwindle). Toggle float on any window with Super+T."
                        color: qp.theme.muted; font.family: Theme.font; font.pixelSize: Theme.textXs
                    }
                    Sep {}
                    SwitchRow {
                        text: "Title bars"
                        sub: "Drag a bar to move its window, double-click to maximise"
                        checked: parent.on
                        onToggled: qp.tbSetKey("enabled", !parent.on)
                    }
                    ColumnLayout {
                        Layout.fillWidth: true
                        spacing: 4
                        visible: parent.on
                        opacity: parent.on ? 1 : 0.4
                        Label { text: "Show on" }
                        Choice {
                            options: [{ value: "floating", label: "Floating" }, { value: "all", label: "All windows" }]
                            value: qp.tb.mode === "all" ? "all" : "floating"
                            onPicked: v => qp.tbSetKey("mode", v)
                        }
                        Label { text: "Size" }
                        Choice {
                            options: [{ value: "small", label: "Small" }, { value: "normal", label: "Normal" }, { value: "large", label: "Large" }]
                            value: qp.tb.size || "normal"
                            onPicked: v => qp.tbSetKey("size", v)
                        }
                        Label { text: "Buttons" }
                        Choice {
                            options: [{ value: "dots", label: "Dots" }, { value: "icons", label: "Icons" }]
                            value: qp.tb.style || "dots"
                            onPicked: v => qp.tbSetKey("style", v)
                        }
                        Choice {
                            options: [{ value: "left", label: "Left side" }, { value: "right", label: "Right side" }]
                            value: qp.tb.side || "right"
                            onPicked: v => qp.tbSetKey("side", v)
                        }
                        // Which buttons to show (each chip toggles one)
                        RowLayout {
                            id: btnChips
                            readonly property var col: parent.parent
                            Layout.fillWidth: true
                            spacing: 6
                            Repeater {
                                model: [{ v: "close", l: "Close", c: "red" }, { v: "minimise", l: "Min", c: "yellow" }, { v: "maximise", l: "Max", c: "green" }, { v: "float", l: "Float", c: "accent" }]
                                delegate: Rectangle {
                                    required property var modelData
                                    readonly property bool on: btnChips.col.btns.indexOf(modelData.v) >= 0
                                    Layout.fillWidth: true
                                    implicitHeight: 28
                                    radius: Theme.radiusMd
                                    color: on ? qp.theme.surface : "transparent"
                                    border.width: 1
                                    border.color: on ? qp.theme.border : Qt.rgba(Qt.color(qp.theme.border).r, Qt.color(qp.theme.border).g, Qt.color(qp.theme.border).b, 0.5)
                                    Row {
                                        anchors.centerIn: parent
                                        spacing: 6
                                        Rectangle { width: 8; height: 8; radius: width / 2; anchors.verticalCenter: parent.verticalCenter; color: on ? (modelData.v === "float" && (qp.theme.accent === qp.theme.green || qp.theme.accent === qp.theme.red || qp.theme.accent === qp.theme.yellow) ? qp.theme.cyan : qp.theme[modelData.c]) : qp.theme.border }
                                        Text { text: modelData.l; color: on ? qp.theme.fg : qp.theme.muted; font.family: Theme.font; font.pixelSize: Theme.textSm }
                                    }
                                    Hit { radius: Theme.radiusMd; name: modelData.l + " button"; role: Accessible.CheckBox; checkable: true; checked: on; onActivated: btnChips.col.setBtn(modelData.v, !on) }
                                }
                            }
                        }
                        Label { text: "Close button" }
                        Choice {
                            options: [{ value: "app", label: "Quit the app" }, { value: "window", label: "Close window only" }]
                            value: qp.tb.close || "app"
                            onPicked: v => qp.tbSetKey("close", v)
                        }
                        Label { text: "Window title" }
                        Choice {
                            options: [{ value: "left", label: "Left" }, { value: "center", label: "Centre" }, { value: "off", label: "Hidden" }]
                            value: qp.tb.title || "left"
                            onPicked: v => qp.tbSetKey("title", v)
                        }
                    }
                    Sep {}
                    SwitchRow {
                        text: "Move with Alt + drag"
                        sub: "Super + drag always works. Alt + right-drag resizes. Some apps (GIMP, Blender) use Alt + drag themselves."
                        checked: qp.tb.alt_drag === true
                        onToggled: qp.tbSetKey("alt_drag", !(qp.tb.alt_drag === true))
                    }
                    Text {
                        Layout.fillWidth: true
                        Layout.topMargin: 6
                        wrapMode: Text.WordWrap
                        text: "Keys: Super+Shift+L layout · Super+Ctrl+arrows snap · Super+T float · Super+G tabs · Super+F fullscreen"
                        color: qp.theme.muted; font.family: Theme.font; font.pixelSize: Theme.textXs
                    }
                }

                // ===== Displays =====
                ColumnLayout {
                    id: dispCol
                    visible: qp.section === "display"
                    Layout.fillWidth: true
                    spacing: 4
                    readonly property var m: qp.dispCur
                    readonly property var ms: qp.disp.monitors || []
                    readonly property var res: {
                        const seen = [], out = [];
                        for (const md of (m ? m.modes : [])) {
                            const k = md.w + "x" + md.h;
                            if (seen.indexOf(k) < 0) { seen.push(k); out.push({ value: k, label: md.w + " × " + md.h }); }
                        }
                        return out.slice(0, 8);
                    }
                    readonly property string curRes: m ? (m.width + "x" + m.height) : ""
                    readonly property var rates: m ? m.modes.filter(md => (md.w + "x" + md.h) === curRes).map(md => ({ value: md.id, label: Math.round(md.hz) + " Hz" })) : []

                    Title { text: "Displays" }

                    // Layout map: click a screen to choose it
                    Item {
                        id: map
                        visible: dispCol.ms.length > 1
                        Layout.fillWidth: true
                        implicitHeight: 110
                        readonly property var box: {
                            let x0 = 1e9, y0 = 1e9, x1 = -1e9, y1 = -1e9;
                            for (const d of dispCol.ms) {
                                const w = (d.rotate % 180 ? d.height : d.width) / d.scale, h = (d.rotate % 180 ? d.width : d.height) / d.scale;
                                x0 = Math.min(x0, d.x); y0 = Math.min(y0, d.y); x1 = Math.max(x1, d.x + w); y1 = Math.max(y1, d.y + h);
                            }
                            const k = Math.min((map.width - 20) / Math.max(1, x1 - x0), (map.height - 16) / Math.max(1, y1 - y0));
                            return { x0: x0, y0: y0, k: k, ox: (map.width - (x1 - x0) * k) / 2, oy: (map.height - (y1 - y0) * k) / 2 };
                        }
                        Repeater {
                            model: dispCol.ms
                            delegate: Rectangle {
                                required property var modelData
                                required property int index
                                readonly property bool sel: qp.dispCur && qp.dispCur.name === modelData.name
                                x: map.box.ox + (modelData.x - map.box.x0) * map.box.k
                                y: map.box.oy + (modelData.y - map.box.y0) * map.box.k
                                width: Math.max(30, (modelData.rotate % 180 ? modelData.height : modelData.width) / modelData.scale * map.box.k - 3)
                                height: Math.max(20, (modelData.rotate % 180 ? modelData.width : modelData.height) / modelData.scale * map.box.k - 3)
                                radius: Theme.radiusSm
                                opacity: modelData.enabled ? 1 : 0.45
                                color: sel ? Qt.rgba(Qt.color(qp.theme.accent).r, Qt.color(qp.theme.accent).g, Qt.color(qp.theme.accent).b, 0.22) : qp.theme.surface
                                border.width: sel ? 2 : 1
                                border.color: sel ? qp.theme.accent : qp.theme.border
                                Text { anchors.centerIn: parent; text: index + 1; color: qp.theme.fg; font.family: Theme.font; font.pixelSize: 16; font.bold: true }
                                Hit { name: "Screen " + (index + 1) + ", " + (modelData.builtin ? "built-in" : (modelData.label || modelData.name)); role: Accessible.RadioButton; checkable: true; checked: sel; onActivated: qp.dispSel = modelData.name }
                            }
                        }
                    }

                    // Screen name + on/off
                    SwitchRow {
                        visible: !!dispCol.m
                        notFirst: true         // one Enter on a just-opened panel would turn the screen off
                        text: dispCol.m ? ((dispCol.ms.length > 1 ? (dispCol.ms.indexOf(dispCol.m) + 1) + ". " : "") + (dispCol.m.builtin ? "Built-in screen" : dispCol.m.label)) : ""
                        sub: dispCol.m ? (dispCol.m.width + " × " + dispCol.m.height + " · " + Math.round(dispCol.m.refresh) + " Hz · " + Math.round(dispCol.m.scale * 100) + "%" + (dispCol.m.builtin ? "" : " · " + dispCol.m.name)) : ""
                        checked: !!dispCol.m && dispCol.m.enabled
                        onToggled: qp.dispRun(["set", dispCol.m.name, dispCol.m.enabled ? "--off" : "--on"], dispCol.m.enabled)
                    }

                    ColumnLayout {
                        Layout.fillWidth: true
                        spacing: 4
                        visible: !!dispCol.m && dispCol.m.enabled

                        // Where this screen sits (only with more than one)
                        Label { visible: dispCol.ms.length > 1; text: "Position" }
                        Choice {
                            visible: dispCol.ms.length > 1
                            readonly property string other: { const o = dispCol.ms.find(d => dispCol.m && d.name !== dispCol.m.name && d.enabled); return o ? o.name : ""; }
                            options: [{ value: "left", label: "Left" }, { value: "right", label: "Right" }, { value: "above", label: "Above" }, { value: "below", label: "Below" }, { value: "mirror", label: "Mirror" }]
                            value: dispCol.m && dispCol.m.mirror ? "mirror" : ""
                            onPicked: v => {
                                if (!other) return;
                                if (v === "mirror") qp.dispRun(["set", dispCol.m.name, "--mirror", other], true);
                                else qp.dispRun(["place", dispCol.m.name, v, other], false);
                            }
                        }

                        Label { text: "Scale" }
                        Choice {
                            options: (dispCol.m ? dispCol.m.scales : []).filter(s => [1, 1.25, 1.5, 1.6, 1.75, 2, 2.5, 3].indexOf(s) >= 0).slice(0, 5)
                                     .map(s => ({ value: String(s), label: Math.round(s * 100) + "%" }))
                            value: dispCol.m ? String(dispCol.m.scale) : ""
                            onPicked: v => qp.dispRun(["set", dispCol.m.name, "--scale", v], true)
                        }
                        Text {
                            Layout.fillWidth: true
                            text: dispCol.m ? ("Looks like " + Math.round(dispCol.m.width / dispCol.m.scale) + " × " + Math.round(dispCol.m.height / dispCol.m.scale) + ". Bigger % = bigger text and windows.") : ""
                            color: qp.theme.muted; font.family: Theme.font; font.pixelSize: Theme.textXs; wrapMode: Text.WordWrap
                        }

                        Label { text: "Resolution" }
                        Flow {
                            Layout.fillWidth: true
                            spacing: 6
                            Repeater {
                                model: dispCol.res
                                delegate: Rectangle {
                                    required property var modelData
                                    readonly property bool on: modelData.value === dispCol.curRes
                                    implicitWidth: rTxt.implicitWidth + 20; implicitHeight: 28; radius: Theme.radiusMd
                                    color: on ? Qt.rgba(Qt.color(qp.theme.accent).r, Qt.color(qp.theme.accent).g, Qt.color(qp.theme.accent).b, 0.18) : (rMa.containsMouse ? qp.theme.surface : "transparent")
                                    border.width: 1; border.color: on ? qp.theme.accent : qp.theme.border
                                    Text { id: rTxt; anchors.centerIn: parent; text: modelData.label + (index === 0 ? " (best)" : ""); color: parent.on ? qp.theme.fg : qp.theme.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; font.bold: parent.on }
                                    required property int index
                                    Hit {
                                        id: rMa; radius: Theme.radiusMd
                                        name: modelData.label; role: Accessible.RadioButton; checkable: true; checked: parent.on
                                        onActivated: { const md = dispCol.m.modes.find(x => (x.w + "x" + x.h) === modelData.value); if (md) qp.dispRun(["set", dispCol.m.name, "--mode", md.id], true); }
                                    }
                                }
                            }
                        }

                        Label { visible: dispCol.rates.length > 1; text: "Refresh rate" }
                        Choice {
                            visible: dispCol.rates.length > 1
                            options: dispCol.rates.slice(0, 5)
                            value: { const r = dispCol.rates.find(x => Math.abs(parseFloat(x.value.split("@")[1]) - (dispCol.m ? dispCol.m.refresh : 0)) < 0.6); return r ? r.value : ""; }
                            onPicked: v => qp.dispRun(["set", dispCol.m.name, "--mode", v], true)
                        }

                        Label { text: "Rotation" }
                        Choice {
                            options: [{ value: "0", label: "Normal" }, { value: "90", label: "90°" }, { value: "180", label: "180°" }, { value: "270", label: "270°" }]
                            value: dispCol.m ? String(dispCol.m.rotate) : "0"
                            onPicked: v => qp.dispRun(["set", dispCol.m.name, "--rotate", v], true)
                        }
                    }

                    // Keep-or-revert bar after a change that could leave the screen unusable
                    Rectangle {
                        visible: qp.keepLeft > 0
                        Layout.fillWidth: true
                        Layout.topMargin: 6
                        implicitHeight: 44
                        radius: Theme.radiusMd
                        color: Qt.rgba(Qt.color(qp.theme.yellow).r, Qt.color(qp.theme.yellow).g, Qt.color(qp.theme.yellow).b, 0.14)
                        border.width: 1; border.color: qp.theme.yellow
                        RowLayout {
                            anchors.fill: parent; anchors.leftMargin: 10; anchors.rightMargin: 6; spacing: 6
                            Text { Layout.fillWidth: true; text: "Keep these settings? Undoing in " + qp.keepLeft + "s"; color: qp.theme.fg; font.family: Theme.font; font.pixelSize: Theme.textSm; wrapMode: Text.WordWrap }
                            ObButton { implicitHeight: 28; kind: "ghost"; text: "Undo"; onClicked: { qp.keepLeft = 0; qp.dispRun(["revert"], false); } }
                            ObButton { implicitHeight: 28; kind: "primary"; text: "Keep"; onClicked: qp.keepLeft = 0 }
                        }
                    }

                    Sep {}
                    SwitchRow {
                        text: "Night light"
                        sub: "Warmer colours, easier on the eyes in the evening"
                        checked: qp.nightOn
                        onToggled: { qp.nightOn = !qp.nightOn; qp.run("obuntu-toggle nightlight"); dispRefresh.restart(); }
                    }
                    Btn { icon: "󰏘"; label: "Appearance: dark & light, themes"; onClicked: qp.section = "appearance" }
                }

                // ===== Appearance =====
                ColumnLayout {
                    visible: qp.section === "appearance"
                    Layout.fillWidth: true
                    spacing: 4
                    Title { text: "Appearance" }
                    Choice {
                        Layout.topMargin: 4
                        label: "Appearance section"
                        options: [{ value: "theme", label: "Theme" }, { value: "wallpaper", label: "Wallpaper" },
                                  { value: "fonts", label: "Fonts" }, { value: "more", label: "More" }]
                        value: qp.appTab
                        onPicked: v => qp.appTab = v
                    }

                    // --- Theme: mode + colour themes ---
                    ColumnLayout {
                        visible: qp.appTab === "theme"
                        Layout.fillWidth: true
                        spacing: 4
                        Label { text: "Mode" }
                        Choice {
                            options: [{ value: "dark", label: "󰖔  Dark" }, { value: "light", label: "󰖨  Light" }]
                            value: qp.mode
                            onPicked: v => { if (v !== qp.mode) qp.applyTheme(["--mode", v], v); }
                        }
                        Text {
                            Layout.fillWidth: true
                            text: qp.themeBusy !== "" ? "Applying…" : ((qp.curTheme ? "Theme: " + qp.curTheme.display_name + ". " : "") + "Switching mode brings back your last " + (qp.mode === "dark" ? "light" : "dark") + " theme.")
                            color: qp.theme.muted; font.family: Theme.font; font.pixelSize: Theme.textXs; wrapMode: Text.WordWrap
                        }
                        Label { text: (qp.mode === "dark" ? "Dark" : "Light") + " themes" }
                        GridLayout {
                            Layout.fillWidth: true
                            columns: 3
                            rowSpacing: 6
                            columnSpacing: 6
                            Repeater {
                                model: qp.themes.filter(t => t.appearance === qp.mode)
                                delegate: Rectangle {
                                    id: tTile
                                    required property var modelData
                                    Layout.fillWidth: true
                                    implicitHeight: 52
                                    radius: Theme.radiusMd
                                    color: modelData.colors.bg
                                    border.width: modelData.current ? 2 : 1
                                    border.color: modelData.current ? qp.theme.accent : (tMa.containsMouse || tX.containsMouse ? qp.theme.muted : qp.theme.border)
                                    Row {
                                        x: 8; y: 8; spacing: 4
                                        Repeater {
                                            model: ["accent", "accent2", "green", "yellow", "red"]
                                            Rectangle { required property string modelData; width: 10; height: 10; radius: 5; color: tTile.modelData.colors[modelData] || "transparent" }
                                        }
                                    }
                                    Text {
                                        x: 8; y: 28; width: parent.width - 16
                                        text: tTile.modelData.display_name
                                        elide: Text.ElideRight
                                        color: tTile.modelData.colors.fg
                                        font.family: Theme.font; font.pixelSize: Theme.textXs; font.bold: tTile.modelData.current
                                    }
                                    Hit {
                                        id: tMa; radius: Theme.radiusMd
                                        name: tTile.modelData.display_name; role: Accessible.RadioButton; checkable: true; checked: !!tTile.modelData.current
                                        desc: tTile.modelData.user ? "Delete removes this theme" : ""
                                        deletable: !!tTile.modelData.user
                                        onActivated: if (!tTile.modelData.current) qp.applyTheme([tTile.modelData.name], tTile.modelData.name)
                                        onDeleted: qp.appDetached(["obuntu-theme-set", "--remove-gui", tTile.modelData.name])
                                    }
                                    // Themes you installed can be removed
                                    Text {
                                        visible: !!tTile.modelData.user && (tMa.containsMouse || tX.containsMouse)
                                        anchors.right: parent.right; anchors.top: parent.top; anchors.margins: 5
                                        text: "󰅖"
                                        color: tX.containsMouse ? Theme.redText : tTile.modelData.colors.fg
                                        font.family: Theme.mono; font.pixelSize: Theme.textMd
                                        MouseArea {
                                            id: tX; anchors.fill: parent; anchors.margins: -4
                                            hoverEnabled: true; cursorShape: Qt.PointingHandCursor
                                            onClicked: qp.appDetached(["obuntu-theme-set", "--remove-gui", tTile.modelData.name])   // keyboard: Delete on the tile
                                        }
                                    }
                                }
                            }
                        }
                        // A background you picked yourself stays when the colour theme changes
                        RowLayout {
                            visible: !!qp.walls.custom
                            Layout.fillWidth: true
                            Layout.topMargin: 4
                            Text {
                                Layout.fillWidth: true
                                text: "Your own wallpaper is kept when you change theme."
                                color: qp.theme.muted; font.family: Theme.font; font.pixelSize: Theme.textXs; wrapMode: Text.WordWrap
                            }
                            ObButton {
                                implicitHeight: 24; kind: "ghost"; text: "Use theme's"
                                onClicked: {
                                    qp.walls = Object.assign({}, qp.walls, { custom: false });
                                    qp.appRun(["obuntu-theme-set", "--reset-wallpaper"], wallProc);
                                }
                            }
                        }
                        Btn { icon: "󰊢"; label: "Install a theme from Git…"; onClicked: qp.appDetached(["obuntu-theme-set", "--install-gui"]) }
                    }

                    // --- Wallpaper: kept across theme changes ---
                    ColumnLayout {
                        visible: qp.appTab === "wallpaper"
                        Layout.fillWidth: true
                        spacing: 4
                        Text {
                            Layout.fillWidth: true
                            Layout.topMargin: 6
                            text: qp.walls.custom ? "Your pick stays when you change theme. Choose \"Theme's\" to follow the theme again."
                                                  : "Following the theme's background. Pick another to keep it when you change theme."
                            color: qp.theme.muted; font.family: Theme.font; font.pixelSize: Theme.textXs; wrapMode: Text.WordWrap
                        }
                        Flickable {
                            id: wallFlick
                            Layout.fillWidth: true
                            Layout.topMargin: 4
                            Layout.preferredHeight: Math.min(wallGrid.implicitHeight, 290)
                            contentHeight: wallGrid.implicitHeight
                            clip: true
                            boundsBehavior: Flickable.StopAtBounds
                            GridLayout {
                                id: wallGrid
                                width: wallFlick.width
                                columns: 3
                                rowSpacing: 6
                                columnSpacing: 6
                                Repeater {
                                    model: qp.walls.items || []
                                    delegate: Rectangle {
                                        id: wTile
                                        required property var modelData
                                        readonly property bool on: modelData.path === qp.walls.current
                                        Layout.fillWidth: true
                                        implicitWidth: 100
                                        implicitHeight: 62
                                        radius: Theme.radiusSm
                                        color: qp.theme.surface
                                        border.width: on ? 2 : 1
                                        border.color: on ? qp.theme.accent : (wMa.containsMouse || wX.containsMouse ? qp.theme.muted : qp.theme.border)
                                        Image {
                                            anchors.fill: parent
                                            anchors.margins: wTile.on ? 3 : 1
                                            source: qp.fileUrl(wTile.modelData.path)
                                            sourceSize.width: 240
                                            sourceSize.height: 136
                                            fillMode: Image.PreserveAspectCrop
                                            asynchronous: true
                                        }
                                        Rectangle {
                                            visible: wTile.modelData.kind === "theme"
                                            anchors.left: parent.left; anchors.bottom: parent.bottom; anchors.margins: 5
                                            width: wLbl.implicitWidth + 10; height: 15; radius: Theme.radiusXs
                                            color: Qt.rgba(0, 0, 0, 0.6)
                                            // lint-ok: white over a photo, not a theme surface
                                            Text { id: wLbl; anchors.centerIn: parent; text: "Theme's"; color: "#ffffff"; font.family: Theme.font; font.pixelSize: 9 }
                                        }
                                        Hit {
                                            id: wMa; radius: Theme.radiusSm
                                            name: wTile.modelData.kind === "theme" ? "Theme's wallpaper" : String(wTile.modelData.path).split("/").pop()
                                            role: Accessible.RadioButton; checkable: true; checked: wTile.on
                                            desc: wTile.modelData.removable ? "Delete moves it to the bin" : ""
                                            deletable: !!wTile.modelData.removable
                                            onActivated: if (!wTile.on) qp.setWall(wTile.modelData)
                                            onDeleted: qp.appRun(["obuntu-wallpaper", "remove", wTile.modelData.path], wallProc)
                                        }
                                        // Your own images (~/Pictures/Wallpapers): move to the bin
                                        Rectangle {
                                            visible: !!wTile.modelData.removable && (wMa.containsMouse || wX.containsMouse)
                                            anchors.right: parent.right; anchors.top: parent.top; anchors.margins: 4
                                            width: 18; height: 18; radius: 9
                                            color: wX.containsMouse ? qp.theme.red : Qt.rgba(0, 0, 0, 0.6)
                                            // lint-ok: white over a photo, not a theme surface
                                            Text { anchors.centerIn: parent; text: "󰅖"; color: "#ffffff"; font.family: Theme.mono; font.pixelSize: Theme.textXs }
                                            MouseArea {
                                                id: wX; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor
                                                onClicked: qp.appRun(["obuntu-wallpaper", "remove", wTile.modelData.path], wallProc)
                                            }
                                        }
                                    }
                                }
                                Rectangle {
                                    Layout.fillWidth: true
                                    implicitWidth: 100
                                    implicitHeight: 62
                                    radius: Theme.radiusSm
                                    color: addMa.containsMouse ? qp.theme.surface : "transparent"
                                    border.width: 1
                                    border.color: addMa.containsMouse ? qp.theme.muted : qp.theme.border
                                    Column {
                                        anchors.centerIn: parent
                                        spacing: 2
                                        Text { anchors.horizontalCenter: parent.horizontalCenter; text: "󰐕"; color: qp.theme.fg; font.family: Theme.mono; font.pixelSize: 14 }
                                        Text { anchors.horizontalCenter: parent.horizontalCenter; text: "Add image…"; color: qp.theme.muted; font.family: Theme.font; font.pixelSize: Theme.textXs }
                                    }
                                    Hit { id: addMa; radius: Theme.radiusSm; name: "Add image"; onActivated: qp.appDetached(["obuntu-wallpaper", "add"]) }
                                }
                            }
                        }
                        Text {
                            Layout.fillWidth: true
                            Layout.topMargin: 4
                            text: "Super+Ctrl+W shows the next one. Added images are copied to ~/Pictures/Wallpapers."
                            color: qp.theme.muted; font.family: Theme.font; font.pixelSize: Theme.textXs; wrapMode: Text.WordWrap
                        }
                        Btn {
                            icon: "󰉋"; label: "Open the wallpapers folder"
                            onClicked: qp.appDetached(["bash", "-c", "mkdir -p \"$1\" && xdg-open \"$1\"", "_", qp.walls.folder || (Quickshell.env("HOME") + "/Pictures/Wallpapers")])
                        }
                    }

                    // --- Fonts ---
                    ColumnLayout {
                        visible: qp.appTab === "fonts"
                        Layout.fillWidth: true
                        spacing: 4
                        Choice {
                            Layout.topMargin: 6
                            options: [{ value: "mono", label: "Terminal & code" }, { value: "ui", label: "Interface" }]
                            value: qp.fontKind
                            onPicked: v => qp.fontKind = v
                        }
                        Rectangle {
                            Layout.fillWidth: true
                            Layout.topMargin: 4
                            implicitHeight: 40
                            radius: Theme.radiusMd
                            color: qp.theme.surface
                            Text {
                                anchors.fill: parent; anchors.leftMargin: 10; anchors.rightMargin: 10
                                verticalAlignment: Text.AlignVCenter
                                text: qp.fontKind === "mono" ? "fn main() { 0O 1lI => != }" : "The quick brown fox jumps"
                                elide: Text.ElideRight
                                color: qp.theme.fg
                                font.family: qp.fontCur.family
                                font.pointSize: qp.fontCur.size + 1
                            }
                        }
                        Label { text: "Size" }
                        Choice {
                            options: (qp.fontKind === "mono" ? [9, 10, 11, 12, 13, 14, 16] : [9, 10, 11, 12, 13]).map(n => ({ value: String(n), label: String(n) }))
                            value: String(qp.fontCur.size)
                            onPicked: v => qp.setFont(qp.fontCur.family, parseInt(v))
                        }
                        Label { text: qp.fontKind === "mono" ? "Monospace fonts" : "Interface fonts" }
                        Flickable {
                            id: fontFlick
                            Layout.fillWidth: true
                            Layout.preferredHeight: Math.min(fontCol.implicitHeight, 200)
                            contentHeight: fontCol.implicitHeight
                            clip: true
                            boundsBehavior: Flickable.StopAtBounds
                            Column {
                                id: fontCol
                                width: fontFlick.width
                                spacing: 1
                                Repeater {
                                    model: (qp.fontInfo.fonts || {})[qp.fontKind] || []
                                    delegate: Rectangle {
                                        id: fRow
                                        required property string modelData
                                        readonly property bool on: modelData === qp.fontCur.family
                                        width: fontCol.width
                                        height: 28
                                        radius: Theme.radiusSm
                                        color: on ? Qt.rgba(Qt.color(qp.theme.accent).r, Qt.color(qp.theme.accent).g, Qt.color(qp.theme.accent).b, 0.16)
                                             : (fMa.containsMouse ? qp.theme.surface : "transparent")
                                        Text {
                                            x: 10; width: parent.width - 36
                                            anchors.verticalCenter: parent.verticalCenter
                                            text: fRow.modelData
                                            elide: Text.ElideRight
                                            color: fRow.on ? qp.theme.accent : qp.theme.fg
                                            font.family: fRow.modelData
                                            font.pixelSize: Theme.text
                                        }
                                        Text {
                                            visible: fRow.on
                                            anchors.right: parent.right; anchors.rightMargin: 10; anchors.verticalCenter: parent.verticalCenter
                                            text: "󰄬"; color: qp.theme.accent; font.family: Theme.mono; font.pixelSize: Theme.textMd
                                        }
                                        Hit { id: fMa; ringGap: -Theme.focusWidth; name: fRow.modelData; role: Accessible.RadioButton; checkable: true; checked: fRow.on; onActivated: if (!fRow.on) qp.setFont(fRow.modelData, qp.fontCur.size) }
                                    }
                                }
                            }
                        }
                        Text {
                            Layout.fillWidth: true
                            text: qp.fontKind === "mono" ? "Used by foot, Ghostty and code text in apps. Terminals already open keep their font until they're reopened."
                                                         : "Used by apps, the launcher and Obuntu's panels."
                            color: qp.theme.muted; font.family: Theme.font; font.pixelSize: Theme.textXs; wrapMode: Text.WordWrap
                        }
                        Label {
                            readonly property var more: (qp.fontInfo.get || []).filter(g => g.status === "available" && (g.kind === "both" || g.kind === qp.fontKind))
                            visible: more.length > 0
                            text: "Get more fonts"
                        }
                        Repeater {
                            model: (qp.fontInfo.get || []).filter(g => g.status === "available" && (g.kind === "both" || g.kind === qp.fontKind))
                            delegate: RowLayout {
                                id: gRow
                                required property var modelData
                                Layout.fillWidth: true
                                Text { Layout.fillWidth: true; Layout.leftMargin: 10; text: gRow.modelData.label; color: qp.theme.fg; font.family: Theme.font; font.pixelSize: Theme.textMd; elide: Text.ElideRight }
                                ObButton { implicitHeight: 24; kind: "ghost"; text: "Install"; onClicked: qp.appInstall("Installing " + gRow.modelData.label, ["obuntu-font", "install", gRow.modelData.pkg], "fonts") }
                            }
                        }
                        Btn {
                            visible: qp.fontCur.family !== (qp.fontKind === "mono" ? "JetBrains Mono" : "Inter")
                            icon: "󰑓"; label: "Back to Obuntu's default"
                            onClicked: qp.appRun(["obuntu-font", "reset", qp.fontKind], fontProc)
                        }
                    }

                    // --- More: icons, corners, extras, dock ---
                    ColumnLayout {
                        visible: qp.appTab === "more"
                        Layout.fillWidth: true
                        spacing: 4
                        Label { text: "Icons" }
                        Flickable {
                            id: iconFlick
                            Layout.fillWidth: true
                            Layout.preferredHeight: Math.min(iconCol.implicitHeight, 160)
                            contentHeight: iconCol.implicitHeight
                            clip: true
                            boundsBehavior: Flickable.StopAtBounds
                            Column {
                                id: iconCol
                                width: iconFlick.width
                                spacing: 1
                                Repeater {
                                    model: qp.iconInfo.themes || []
                                    delegate: Rectangle {
                                        id: iRow
                                        required property var modelData
                                        readonly property bool on: modelData.name === qp.iconInfo.current
                                        width: iconCol.width
                                        height: 30
                                        radius: Theme.radiusSm
                                        color: on ? Qt.rgba(Qt.color(qp.theme.accent).r, Qt.color(qp.theme.accent).g, Qt.color(qp.theme.accent).b, 0.16)
                                             : (iMa.containsMouse ? qp.theme.surface : "transparent")
                                        Row {
                                            x: 10; anchors.verticalCenter: parent.verticalCenter
                                            spacing: 4
                                            width: 66
                                            Repeater {
                                                model: iRow.modelData.preview || []
                                                Image { required property string modelData; width: 18; height: 18; sourceSize.width: 36; sourceSize.height: 36; source: qp.fileUrl(modelData); asynchronous: true }
                                            }
                                        }
                                        Text {
                                            x: 82; width: parent.width - 110
                                            anchors.verticalCenter: parent.verticalCenter
                                            text: iRow.modelData.label
                                            elide: Text.ElideRight
                                            color: iRow.on ? qp.theme.accent : qp.theme.fg
                                            font.family: Theme.font; font.pixelSize: Theme.textMd; font.bold: iRow.on
                                        }
                                        Text {
                                            visible: iRow.on
                                            anchors.right: parent.right; anchors.rightMargin: 10; anchors.verticalCenter: parent.verticalCenter
                                            text: "󰄬"; color: qp.theme.accent; font.family: Theme.mono; font.pixelSize: Theme.textMd
                                        }
                                        Hit {
                                            id: iMa; ringGap: -Theme.focusWidth
                                            name: iRow.modelData.label; role: Accessible.RadioButton; checkable: true; checked: iRow.on
                                            onActivated: if (!iRow.on) {
                                                qp.iconInfo = Object.assign({}, qp.iconInfo, { current: iRow.modelData.name });
                                                qp.appRun(["obuntu-icons", "set", iRow.modelData.name], iconProc);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        Repeater {
                            model: qp.iconInfo.get || []
                            delegate: RowLayout {
                                id: igRow
                                required property var modelData
                                Layout.fillWidth: true
                                Text { Layout.fillWidth: true; Layout.leftMargin: 10; text: igRow.modelData.label + " icons"; color: qp.theme.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; elide: Text.ElideRight }
                                ObButton { implicitHeight: 24; kind: "ghost"; text: "Install"; onClicked: qp.appInstall("Installing " + igRow.modelData.label + " icons", ["obuntu-icons", "install", igRow.modelData.pkg], "more") }
                            }
                        }
                        Label { text: "Window layout" }
                        Choice {
                            label: "Window layout"
                            options: [
                                { value: "freedom", label: "Freedom" },
                                { value: "stacked", label: "Stacked" },
                                { value: "tiling",  label: "Tiling" },
                                { value: "master",  label: "Master" }
                            ]
                            value: qp.winLayout
                            onPicked: v => qp.setWinLayout(v)
                        }
                        Label { text: "Window corners" }
                        Choice {
                            options: [{ value: "theme", label: "Theme default" }, { value: "rounded", label: "Rounded" }, { value: "sharp", label: "Sharp" }]
                            value: qp.corners
                            onPicked: v => { qp.corners = v; qp.appRun(["obuntu-toggle", "corners", v, "--quiet"], cornersProc); }
                        }
                        Sep {}
                        Label { text: "Theme colours for other apps"; Layout.topMargin: 2 }
                        SwitchRow {
                            text: "VS Code / VSCodium"
                            sub: qp.extras.vscode_found ? "Editor colours follow the theme (settings.json is backed up first)." : "Not installed"
                            checked: !!qp.extras.vscode
                            onToggled: {
                                const on = !qp.extras.vscode;
                                qp.extras = Object.assign({}, qp.extras, { vscode: on });
                                qp.appRun(["obuntu-theme-set", "--extra", "vscode", on ? "on" : "off"], extrasProc);
                            }
                        }
                        SwitchRow {
                            visible: !!qp.extras.qt6ct_found
                            text: "Qt apps"
                            sub: "Colours via qt6ct"
                            checked: !!qp.extras.qt
                            onToggled: {
                                const on = !qp.extras.qt;
                                qp.extras = Object.assign({}, qp.extras, { qt: on });
                                qp.appRun(["obuntu-theme-set", "--extra", "qt", on ? "on" : "off"], extrasProc);
                            }
                        }
                        Sep {}
                        Label { text: "Dock style" }
                        Choice {
                            options: [{ value: "obuntu", label: "Obuntu" }, { value: "spacedock", label: "Spacedock" }]
                            value: qp.dockCfg.style || "obuntu"
                            onPicked: v => qp.dockSetKey("style", v)
                        }
                        Btn {
                            visible: (qp.dockCfg.style || "obuntu") === "spacedock"
                            icon: "󰒓"
                            label: "Spacedock settings…"
                            onClicked: { qp.close(); Quickshell.execDetached(["obuntu-spacedock", "settings"]); }
                        }
                        Label { text: "Dock size" }
                        Choice {
                            options: [{ value: "small", label: "Small" }, { value: "medium", label: "Medium" }, { value: "large", label: "Large" }]
                            value: qp.dockCfg.size || "small"
                            onPicked: v => qp.dockSetKey("size", v)
                        }
                        Label { text: "Hide the dock" }
                        Choice {
                            options: [{ value: "off", label: "Never" }, { value: "smart", label: "When windows open" }, { value: "on", label: "Always" }]
                            value: qp.dockCfg.autohide || "off"
                            onPicked: v => qp.dockSetKey("autohide", v)
                        }
                        Text {
                            Layout.fillWidth: true
                            text: qp.dockCfg.autohide === "off" ? "Pin apps: right-click one in the dock, or use Pin to dock in Super+Space search."
                                  : "Move the mouse to the bottom edge to bring it back."
                            color: qp.theme.muted; font.family: Theme.font; font.pixelSize: Theme.textXs; wrapMode: Text.WordWrap
                        }
                    }
                    Sep {}
                    Btn { icon: "󰍹"; label: "Displays & scaling"; onClicked: qp.section = "display" }
                    Btn { icon: "󰖯"; label: "Windows, layout & title bars"; onClicked: qp.section = "titlebars" }
                }

                // ===== Calendar =====
                ColumnLayout {
                    visible: qp.section === "calendar"
                    Layout.fillWidth: true
                    spacing: 6
                    readonly property date now: qp.calNow
                    readonly property date first: new Date(now.getFullYear(), now.getMonth() + qp.calOffset, 1)
                    Text {
                        text: Qt.formatDateTime(parent.now, "dddd d MMMM")
                        color: qp.theme.fg; font.family: Theme.font; font.pixelSize: 16; font.bold: true
                    }
                    Text {
                        text: Qt.formatDateTime(parent.now, "HH:mm") + " · week " + qp.isoWeek(parent.now)
                        color: qp.theme.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                    }
                    RowLayout {
                        Layout.fillWidth: true
                        Layout.topMargin: 6
                        Text {
                            Layout.fillWidth: true
                            text: Qt.formatDate(parent.parent.first, "MMMM yyyy")
                            color: qp.theme.fg; font.family: Theme.font; font.pixelSize: Theme.text; font.bold: true
                        }
                        Repeater {
                            model: [{ g: "󰅁", d: -1 }, { g: "󰃭", d: 0 }, { g: "󰅂", d: 1 }]
                            delegate: Rectangle {
                                required property var modelData
                                implicitWidth: 26; implicitHeight: 24; radius: Theme.radiusSm
                                color: navMa.containsMouse ? qp.theme.surface : "transparent"
                                Text { anchors.centerIn: parent; text: modelData.g; color: qp.theme.fg; font.family: Theme.mono; font.pixelSize: Theme.text }
                                Hit {
                                    id: navMa
                                    name: modelData.d < 0 ? "Previous month" : (modelData.d > 0 ? "Next month" : "This month")
                                    onActivated: qp.calOffset = modelData.d === 0 ? 0 : qp.calOffset + modelData.d
                                }
                            }
                        }
                    }
                    GridLayout {
                        Layout.fillWidth: true
                        columns: 7
                        rowSpacing: 2
                        columnSpacing: 2
                        Repeater {
                            model: ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"]
                            delegate: Text {
                                required property var modelData
                                Layout.fillWidth: true
                                horizontalAlignment: Text.AlignHCenter
                                text: modelData; color: qp.theme.muted; font.family: Theme.font; font.pixelSize: Theme.textXs
                            }
                        }
                        Repeater {
                            // 6 weeks starting on the Monday on/before the 1st
                            model: 42
                            delegate: Rectangle {
                                required property int index
                                readonly property date first: parent.parent.first
                                readonly property int lead: (first.getDay() + 6) % 7
                                readonly property date day: new Date(first.getFullYear(), first.getMonth(), 1 - lead + index)
                                readonly property bool inMonth: day.getMonth() === first.getMonth()
                                readonly property bool today: day.toDateString() === qp.calNow.toDateString()
                                Layout.fillWidth: true
                                implicitHeight: 30
                                radius: 15
                                color: today ? qp.theme.accent : "transparent"
                                Text {
                                    anchors.centerIn: parent
                                    text: parent.day.getDate()
                                    color: parent.today ? Theme.onAccent : (parent.inMonth ? qp.theme.fg : qp.theme.border)
                                    font.family: Theme.font; font.pixelSize: Theme.textMd; font.bold: parent.today
                                }
                            }
                        }
                    }
                }

            }
        }
    }
}
