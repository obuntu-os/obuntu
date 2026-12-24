import Quickshell
import Quickshell.Io
import QtQuick
import QtQuick.Layouts
import qs.controls
import qs.theme

// The Network panel (top-bar network chip): Wi-Fi | VPN | Tailscale | Wired tabs and
// an Aeroplane mode switch. Everything happens right here, never in another window:
//   VPN rows: status dot, name, "type · connected 2h 14m", a ⋯ menu (edit, details,
//   delete) and a switch that connects with no dialog. A password, one-time code or
//   pre-shared key is asked inline in the row; a failure shows a red box with the
//   reason in plain words, the field to fix it, Retry and Show details.
//   + Add VPN is an inline form; Import lists the .conf / .ovpn files it finds.
// Backend: obuntu-vpn (panel mode, JSON) on top of nmcli / NetworkManager; Wi-Fi
// keeps using QuickPanel's nmcli helpers; Aeroplane mode is obuntu-network radio.
ColumnLayout {
    id: ns
    required property var qp
    readonly property bool shown: qp.section === "network"
    readonly property string tab: qp.netTab
    Layout.fillWidth: true
    spacing: 6

    // ------------------------------------------------------------ state
    property var vpn: ({ vpns: [], connected: 0, total: 0, types: [], protocols: [] })
    property bool vpnLoaded: false
    property var busy: ({})          // uuid -> "connecting" | "disconnecting" | "saving"
    property var ask: ({})           // uuid -> { code, needs, text, user, confirm, install, detail }
    property string menuFor: ""      // uuid with its ⋯ menu open
    property string detailsFor: ""
    property var details: null
    property string editFor: ""
    property string deleteFor: ""
    property bool adding: false
    property bool importing: false
    property var files: []
    property string addType: "wireguard"
    property string addProtocol: "anyconnect"
    property string addMsg: ""
    property bool addBad: false
    property string addPub: ""        // a new WireGuard key pair's public key, to send to the admin
    property bool airplane: false
    property var wired: []
    property real now: Date.now() / 1000

    function set(obj, key, val) { const o = Object.assign({}, obj); if (val === undefined) delete o[key]; else o[key] = val; return o; }
    function since(t) {
        if (!t) return "";
        const s = Math.max(0, ns.now - t);
        if (s < 60) return "connected just now";
        const m = Math.floor(s / 60), h = Math.floor(m / 60), d = Math.floor(h / 24);
        if (d > 0) return "connected " + d + "d " + (h % 24) + "h";
        if (h > 0) return "connected " + h + "h " + (m % 60) + "m";
        return "connected " + m + "m";
    }
    function typeOf(id) { return (ns.vpn.types || []).find(t => t.id === id) || { id: id, label: id, hint: "", installed: true }; }

    function refresh() {
        if (!vpnProc.running) vpnProc.running = true;
        if (!radioProc.running) radioProc.running = true;
        if (!wiredProc.running) wiredProc.running = true;
    }
    onShownChanged: if (shown) { refresh(); ns.now = Date.now() / 1000; } else { menuFor = ""; deleteFor = ""; }
    Timer { interval: 30000; repeat: true; running: ns.shown; onTriggered: ns.now = Date.now() / 1000 }
    Timer { interval: 5000; repeat: true; running: ns.shown && ns.tab !== "wifi"; onTriggered: ns.refresh() }
    Component.onCompleted: vpnProc.running = true

    Process {
        id: vpnProc
        command: ["obuntu-vpn", "panel"]
        stdout: StdioCollector {
            onStreamFinished: { try { ns.vpn = JSON.parse(this.text); ns.vpnLoaded = true; } catch (e) {} }
        }
    }
    Process {
        id: radioProc
        command: ["obuntu-network", "radio", "status"]
        stdout: StdioCollector { onStreamFinished: { try { ns.airplane = !!JSON.parse(this.text).airplane; } catch (e) {} } }
    }
    Process {
        id: radioSet
        onExited: { radioProc.running = true; ns.qp.refreshWifi(); }
    }
    function setAirplane() {
        if (radioSet.running) return;
        ns.airplane = !ns.airplane;                 // instant feedback; re-read when done
        radioSet.command = ["obuntu-network", "radio", "airplane", ns.airplane ? "on" : "off"];
        radioSet.running = true;
    }
    Process {
        id: wiredProc
        command: ["nmcli", "-t", "-f", "DEVICE,TYPE,STATE,CONNECTION", "device"]
        stdout: StdioCollector {
            onStreamFinished: {
                const out = [];
                this.text.split("\n").forEach(l => {
                    const f = ns.qp.splitTerse(l);
                    if (f.length >= 4 && f[1] === "ethernet") out.push({ dev: f[0], state: f[2], conn: f[3] });
                });
                ns.wired = out;
            }
        }
    }
    Process { id: wiredAct; onExited: wiredProc.running = true }

    // ---------------------------------------------------------- this connection
    // Stats for the connection in use (the default route): link + speed, ping and packet
    // loss, live receive/send rates, totals since boot, IP address and gateway. Read only
    // while the panel is open on the Wi-Fi or Wired tab (nothing polls in the background),
    // and shown only here: never logged or sent anywhere.
    readonly property bool statsOn: ns.shown && (ns.tab === "wifi" || ns.tab === "wired")
    property var cur: ({ ok: false })
    property real rxRate: -1
    property real txRate: -1
    property real rxTotal: -1
    property real txTotal: -1
    property var lastBytes: null        // { rx, tx, t }
    property real pingMs: -1
    property var pings: []              // last 20 answers: true = reply
    readonly property real loss: ns.pings.length ? 100 * ns.pings.filter(x => !x).length / ns.pings.length : -1
    property var speed: ({})            // last speed test: { running, pct, ping, down, up, failed }
    property string dnsBusy: ""
    property string dnsMsg: ""
    property bool dnsCustom: false
    onStatsOnChanged: if (statsOn) { ns.lastBytes = null; ns.rxRate = -1; ns.txRate = -1; ns.pings = []; ns.pingMs = -1; curProc.running = true; }

    Process {
        id: curProc
        command: ["obuntu-netinfo", "active"]
        stdout: StdioCollector {
            onStreamFinished: {
                let j = null;
                try { j = JSON.parse(this.text); } catch (e) {}
                const was = ns.cur.dev;
                ns.cur = j || { ok: false };
                if (ns.cur.dev !== was) { ns.lastBytes = null; ns.pings = []; }
            }
        }
    }
    Timer { interval: 5000; repeat: true; running: ns.statsOn; onTriggered: if (!curProc.running) curProc.running = true }

    FileView { id: rxFile; path: ns.cur.ok ? "/sys/class/net/" + ns.cur.dev + "/statistics/rx_bytes" : ""; printErrors: false }
    FileView { id: txFile; path: ns.cur.ok ? "/sys/class/net/" + ns.cur.dev + "/statistics/tx_bytes" : ""; printErrors: false }
    Timer {
        interval: 1000; repeat: true; triggeredOnStart: true
        running: ns.statsOn && ns.cur.ok
        onTriggered: {
            rxFile.reload(); txFile.reload();
            const rx = Number(String(rxFile.text()).trim()), tx = Number(String(txFile.text()).trim()), t = Date.now() / 1000;
            if (!isFinite(rx) || !isFinite(tx) || rx <= 0) return;
            if (ns.lastBytes && t > ns.lastBytes.t) {
                ns.rxRate = Math.max(0, (rx - ns.lastBytes.rx) / (t - ns.lastBytes.t));
                ns.txRate = Math.max(0, (tx - ns.lastBytes.tx) / (t - ns.lastBytes.t));
            }
            ns.rxTotal = rx; ns.txTotal = tx;
            ns.lastBytes = { rx: rx, tx: tx, t: t };
        }
    }
    // Ping the gateway (else 1.1.1.1) every 2 s while open; loss over the last 20
    Process {
        id: pingProc
        command: ["obuntu-netinfo", "ping", ns.cur.gateway || "1.1.1.1"]
        stdout: StdioCollector {
            onStreamFinished: {
                let j = null;
                try { j = JSON.parse(this.text); } catch (e) {}
                const ok = !!(j && j.ok);
                ns.pings = ns.pings.concat([ok]).slice(-20);
                if (ok) ns.pingMs = Number(j.ms);
            }
        }
    }
    Timer { interval: 2000; repeat: true; triggeredOnStart: true; running: ns.statsOn && ns.cur.ok; onTriggered: if (!pingProc.running) pingProc.running = true }

    function bytes(n) {
        if (n < 0) return "–";
        const u = ["B", "KB", "MB", "GB", "TB"];
        let i = 0;
        while (n >= 1000 && i < u.length - 1) { n /= 1000; i++; }
        return (i === 0 || n >= 100 ? n.toFixed(0) : n.toFixed(1)) + " " + u[i];
    }
    function rate(n) { return n < 0 ? "–" : ns.bytes(n) + "/s"; }

    // Speed test: the existing obuntu-speedtest, as a panel task (top-bar chip), with
    // its result read back here
    function speedTest() {
        if (ns.speed.running) return;
        ns.speed = { running: true, pct: 0 };
        ns.qp.runTask("Network speed test", ["obuntu-speedtest", "network", "--plain"]);
    }
    function parseSpeed() {
        if (ns.qp.taskTitle !== "Network speed test") return;
        const o = { running: ns.qp.taskState === "running", pct: ns.qp.taskPct };
        for (const l of ns.qp.taskLines) {
            let m;
            if ((m = /^Ping: ([0-9.]+) ms/.exec(l))) o.ping = m[1] + " ms";
            else if ((m = /^Download: ([0-9.]+ Mbit\/s)/.exec(l))) o.down = m[1];
            else if ((m = /^Upload: ([0-9.]+ Mbit\/s)/.exec(l))) o.up = m[1];
        }
        o.failed = ns.qp.taskState === "failed" || (!o.running && !o.down && !o.up);
        ns.speed = o;
    }
    Connections {
        target: ns.qp
        function onTaskLinesChanged() { ns.parseSpeed(); }
        function onTaskStateChanged() { ns.parseSpeed(); }
    }

    // DNS provider for this connection (NetworkManager asks for a password only if needed)
    Process {
        id: dnsProc
        stdout: StdioCollector {
            onStreamFinished: {
                let j = null;
                try { j = JSON.parse(this.text); } catch (e) {}
                ns.dnsBusy = "";
                ns.dnsMsg = j && j.ok ? "" : (j && j.error ? j.error : "Could not change the DNS servers");
                if (j && j.ok) ns.dnsCustom = false;
                curProc.running = true;
            }
        }
    }
    function setDns(mode, servers) {
        if (!ns.cur.uuid || dnsProc.running) return;
        ns.dnsBusy = mode; ns.dnsMsg = "";
        dnsProc.command = ["obuntu-netinfo", "dns", ns.cur.uuid, mode].concat(servers || []);
        dnsProc.running = true;
    }

    // One label/value cell of the stats grid
    component Stat: ColumnLayout {
        id: st
        property string label: ""
        property string value: ""
        Layout.fillWidth: true
        Layout.preferredWidth: 1
        spacing: 0
        Accessible.role: Accessible.StaticText
        Accessible.name: st.label + ": " + st.value
        Text { text: st.label; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs; Accessible.ignored: true }
        Text {
            Layout.fillWidth: true
            text: st.value; elide: Text.ElideRight
            color: Theme.c.fg; font.family: Theme.mono; font.pixelSize: Theme.textSm
            Accessible.ignored: true
        }
    }
    // Speed test button (gauge), next to the connection switch
    component SpeedButton: ObButton {
        kind: "ghost"; icon: "󰓅"; text: ""
        implicitHeight: 26
        accessibleName: ns.speed.running ? "Speed test running" : "Run a speed test"
        description: "Measures download, upload and ping; the result shows below"
        enabled_: !ns.speed.running && ns.cur.ok
        onClicked: ns.speedTest()
    }
    // The card: stats grid, speed-test result, DNS provider
    component ConnCard: ColumnLayout {
        id: cc
        Layout.fillWidth: true
        Layout.topMargin: 4
        Layout.bottomMargin: 4
        spacing: 6
        Accessible.role: Accessible.Grouping
        Accessible.name: "This connection"
        GridLayout {
            Layout.fillWidth: true
            columns: 3
            columnSpacing: 10
            rowSpacing: 6
            Stat { label: "Link"; value: ns.cur.label + (ns.cur.speed ? " (" + ns.cur.speed + ")" : "") }
            Stat { label: "Ping"; value: ns.pingMs >= 0 ? Math.round(ns.pingMs) + " ms" : "–" }
            Stat { label: "Packet loss"; value: ns.loss >= 0 ? Math.round(ns.loss) + "%" : "–" }
            Stat { label: "Receiving"; value: ns.rate(ns.rxRate) }
            Stat { label: "Sending"; value: ns.rate(ns.txRate) }
            Stat { label: "Downloaded"; value: ns.bytes(ns.rxTotal) }
            Stat { label: "Uploaded"; value: ns.bytes(ns.txTotal) }
            Stat { label: "IP address"; value: ns.cur.ip || "–" }
            Stat { label: "Gateway"; value: ns.cur.gateway || "–" }
        }
        Sub {
            visible: ns.speed.running !== undefined
            text: ns.speed.running ? "Speed test running… " + (ns.speed.pct >= 0 ? ns.speed.pct + "%" : "")
                : ns.speed.failed ? "Speed test failed: no connection to the test server."
                : "Speed test: ↓ " + (ns.speed.down || "–") + "  ·  ↑ " + (ns.speed.up || "–") + "  ·  ping " + (ns.speed.ping || "–")
            color: ns.speed.failed && !ns.speed.running ? Theme.redText : Theme.c.muted
            Accessible.role: Accessible.StaticText
            Accessible.name: text
        }
        ColumnLayout {
            Layout.fillWidth: true
            spacing: 4
            Text { text: "DNS provider"; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs; Accessible.ignored: true }
            Choice {
                label: "DNS provider"
                value: ns.dnsCustom ? "custom" : (ns.dnsBusy || (ns.cur.dns ? ns.cur.dns.mode : "auto"))
                options: [{ id: "auto", label: "Automatic" }, { id: "cloudflare", label: "Cloudflare" },
                          { id: "google", label: "Google" }, { id: "quad9", label: "Quad9" }, { id: "custom", label: "Custom…" }]
                onPicked: v => {
                    if (v === "custom") { ns.dnsCustom = true; ns.dnsMsg = ""; return; }
                    ns.dnsCustom = false;
                    if (!ns.cur.dns || v !== ns.cur.dns.mode) ns.setDns(v, []);
                }
            }
        }
        RowLayout {
            visible: ns.dnsCustom
            Layout.fillWidth: true
            spacing: 6
            ObField {
                id: dnsF
                Layout.fillWidth: true
                implicitHeight: 30
                placeholder: "DNS servers, e.g. 1.1.1.1, 2606:4700:4700::1111"
                accessibleName: "Custom DNS servers"
                onVisibleChanged: if (visible) { text = ns.cur.dns && ns.cur.dns.mode === "custom" ? ns.cur.dns.servers.join(", ") : ""; input.forceActiveFocus(); }
                Keys.onReturnPressed: dnsSave.clicked()
                Keys.onEscapePressed: ns.dnsCustom = false
            }
            ObButton {
                id: dnsSave
                kind: "primary"; text: "Save"; implicitHeight: 30
                accessibleName: "Save custom DNS servers"
                onClicked: ns.setDns("custom", dnsF.text.split(/[\s,;]+/).filter(x => x))
            }
        }
        Sub {
            visible: ns.dnsBusy !== "" || ns.dnsMsg !== ""
            text: ns.dnsBusy !== "" ? "Changing DNS…" : ns.dnsMsg
            color: ns.dnsBusy !== "" ? Theme.c.muted : Theme.redText
        }
        Rectangle { Layout.fillWidth: true; implicitHeight: 1; color: Theme.c.border }
    }

    // One obuntu-vpn action (connect, add, edit…): answers go in on stdin as one JSON
    // line (never argv), one JSON line comes back. Several can run at once.
    Component {
        id: actC
        Process {
            property var input: null
            property var done: null
            stdinEnabled: true
            stdout: StdioCollector { id: actOut }
            onStarted: { write(JSON.stringify(input || {}) + "\n"); input = null; }
            onExited: code => {
                let res = null;
                try { const ls = actOut.text.trim().split("\n"); res = JSON.parse(ls[ls.length - 1]); } catch (e) {}
                if (!res) res = { ok: false, code: "error", text: "obuntu-vpn didn't answer." };
                if (done) done(res, code);
                destroy();
            }
        }
    }
    function act(args, input, done) {
        const p = actC.createObject(ns, { input: input, done: done });
        p.command = ["obuntu-vpn"].concat(args);
        p.running = true;
    }

    // ------------------------------------------------------------ VPN actions
    function connectVpn(v, input) {
        ns.busy = ns.set(ns.busy, v.uuid, "connecting");
        ns.ask = ns.set(ns.ask, v.uuid, undefined);
        ns.qp.vpnActivity(v.name, "running");
        ns.act(["connect", v.uuid, "--panel"], input || {}, (res, code) => {
            ns.busy = ns.set(ns.busy, v.uuid, undefined);
            if (res.ok) ns.qp.vpnActivity(v.name, "done");
            else {
                ns.ask = ns.set(ns.ask, v.uuid, res);
                // Asking for a password the first time isn't a failure
                const asking = ["password", "confirm", "plugin", "needs"].indexOf(res.code) >= 0;
                ns.qp.vpnActivity(v.name, asking ? "" : "failed");
                if (asking) ns.qp.vpnActName = "";
            }
            ns.refresh();
        });
    }
    function disconnectVpn(v) {
        ns.busy = ns.set(ns.busy, v.uuid, "disconnecting");
        ns.act(["disconnect", v.uuid, "--panel"], {}, res => {
            ns.busy = ns.set(ns.busy, v.uuid, undefined);
            if (!res.ok) ns.ask = ns.set(ns.ask, v.uuid, res);
            ns.refresh();
        });
    }
    function toggleVpn(v) {
        if (ns.busy[v.uuid]) return;
        if (v.state === "on" || v.state === "connecting") disconnectVpn(v);
        else connectVpn(v, {});
    }
    function dismissError(v) {
        ns.ask = ns.set(ns.ask, v.uuid, undefined);
        ns.act(["clear-error", v.uuid], {}, () => ns.refresh());
    }
    function showDetails(v) {
        ns.menuFor = "";
        if (ns.detailsFor === v.uuid) { ns.detailsFor = ""; return; }
        ns.detailsFor = v.uuid;
        ns.details = null;
        ns.act(["details", v.uuid], {}, res => { if (ns.detailsFor === v.uuid) ns.details = res; });
    }
    function installPlugin(kind, after) {
        const t = ns.typeOf(kind);
        ns.qp.runTask("Installing " + t.label + " support", ["obuntu-vpn", "install-plugin", kind],
                      { after: code => { ns.refresh(); if (code === 0 && after) after(); } });
    }

    // ------------------------------------------------------------ building blocks
    component Sub: Text {
        Layout.fillWidth: true
        color: Theme.c.muted
        font.family: Theme.font; font.pixelSize: Theme.textSm
        wrapMode: Text.WordWrap
    }
    component Dot: Rectangle {
        property string st: "off"
        implicitWidth: 8; implicitHeight: 8; radius: width / 2
        color: st === "on" ? Theme.c.green : st === "failed" ? Theme.c.red : st === "connecting" ? Theme.c.yellow : Theme.c.border
        Accessible.ignored: true
        SequentialAnimation on opacity {
            running: st === "connecting" && !Theme.reduceMotion
            loops: Animation.Infinite
            NumberAnimation { to: 0.3; duration: Theme.pulse / 2; easing.type: Easing.InOutSine }
            NumberAnimation { to: 1; duration: Theme.pulse / 2; easing.type: Easing.InOutSine }
        }
    }
    // A small text link-button ("Show details", "All network settings")
    component Link: Text {
        id: lk
        signal activated()
        property string name: text
        color: lkMa.containsMouse || activeFocus ? Theme.c.fg : Theme.c.accent
        font.family: Theme.font; font.pixelSize: Theme.textSm
        activeFocusOnTab: true
        Accessible.role: Accessible.Link
        Accessible.name: lk.name
        Accessible.onPressAction: lk.activated()
        Keys.onPressed: ev => { if (Theme.isActivate(ev)) { lk.activated(); ev.accepted = true; } }
        FocusRing {}
        MouseArea { id: lkMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: lk.activated() }
    }
    component Choice: Flow {
        id: chs
        property var options: []        // [{id, label}]
        property string value: ""
        property string label: ""
        signal picked(string v)
        Layout.fillWidth: true
        spacing: 4
        Accessible.role: Accessible.Grouping
        Accessible.name: chs.label
        Repeater {
            id: chRep
            model: chs.options
            delegate: ObChip {
                id: cb
                required property var modelData
                required property int index
                text: modelData.label
                clickable: true
                grouped: true
                tone: "accent"
                selected: chs.value === modelData.id
                tabStop: selected || (index === 0 && !chs.options.some(o => o.id === chs.value))
                function goTo(j) {
                    chs.picked(chs.options[j].id);
                    Qt.callLater(() => { const it = chRep.itemAt(j); if (it) it.forceActiveFocus(Qt.TabFocusReason); });
                }
                onClicked: chs.picked(modelData.id)
                onStep: d => goTo((index + d + chs.options.length) % chs.options.length)
                onJump: last => goTo(last ? chs.options.length - 1 : 0)
            }
        }
    }

    // ------------------------------------------------------------ header + tabs
    NetTabs {
        qp: ns.qp
        airplane: ns.airplane
        onAirplaneToggled: ns.setAirplane()
    }
    Sub {
        visible: ns.airplane
        text: "Aeroplane mode is on: Wi-Fi, Bluetooth and mobile broadband are off."
        color: Theme.yellowText
    }

    // ============================================================ Wi-Fi
    ColumnLayout {
        visible: ns.tab === "wifi"
        Layout.fillWidth: true
        spacing: 2
        RowLayout {
            Layout.fillWidth: true
            Layout.topMargin: 2
            Text { Layout.fillWidth: true; text: "Wi-Fi"; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.text; font.weight: Font.DemiBold }
            SpeedButton { visible: ns.cur.ok && ns.cur.kind === "wifi" }
            ObToggle {
                label: "Wi-Fi"
                checked: ns.qp.wifiOn
                onToggled: ns.qp.nm(["radio", "wifi", ns.qp.wifiOn ? "off" : "on"], ns.qp.wifiOn ? "Turning Wi-Fi off…" : "Turning Wi-Fi on…")
            }
        }
        Sub { visible: ns.qp.netStatus !== ""; text: ns.qp.netStatus; color: ns.qp.netBusy ? Theme.c.muted : Theme.redText }
        ConnCard { visible: ns.cur.ok && ns.cur.kind === "wifi" && ns.qp.wifiOn }
        Sub { visible: !ns.qp.wifiOn; text: "Wi-Fi is off." }
        Sub { visible: ns.qp.wifiOn && ns.qp.wifiList.length === 0; text: "Looking for networks…" }
        Repeater {
            model: ns.qp.wifiOn ? ns.qp.wifiList : []
            delegate: ColumnLayout {
                id: wrow
                required property var modelData
                Layout.fillWidth: true
                spacing: 2
                ObRow {
                    icon: wrow.modelData.signal >= 70 ? "󰤨" : wrow.modelData.signal >= 45 ? "󰤥" : wrow.modelData.signal >= 20 ? "󰤢" : "󰤟"
                    label: wrow.modelData.ssid
                    detail: (wrow.modelData.secure ? "󰌾 " : "") + (wrow.modelData.active ? "Connected" : (ns.qp.savedNets[wrow.modelData.ssid] ? "Saved" : ""))
                    active: wrow.modelData.active
                    onClicked: ns.qp.wifiClicked(wrow.modelData)
                }
                // A new secured network: its password right under it
                RowLayout {
                    visible: ns.qp.wifiPassFor === wrow.modelData.ssid
                    Layout.fillWidth: true
                    Layout.leftMargin: 32
                    spacing: 6
                    ObField {
                        id: wpw
                        password: true
                        placeholder: "Password"
                        accessibleName: "Password for " + wrow.modelData.ssid
                        implicitHeight: 30
                        onVisibleChanged: if (visible) { text = ""; input.forceActiveFocus(); }
                        Keys.onReturnPressed: wgo.clicked()
                        Keys.onEscapePressed: ns.qp.wifiPassFor = ""
                    }
                    ObButton {
                        id: wgo
                        kind: "primary"; text: "Connect"; implicitHeight: 30
                        onClicked: if (wpw.text.length > 0) { ns.qp.joinWifi(wrow.modelData.ssid, wpw.text); wpw.text = ""; }
                    }
                }
            }
        }
    }

    // ============================================================ VPN
    ColumnLayout {
        visible: ns.tab === "vpn"
        Layout.fillWidth: true
        spacing: 4

        ObState { visible: !ns.vpnLoaded; kind: "loading"; title: "Loading your VPNs" }
        ObState {
            visible: ns.vpnLoaded && ns.vpn.total === 0 && !ns.adding && !ns.importing
            kind: "empty"; title: "No VPNs yet"
            hint: "Add one below, or import the file your VPN provider or IT team gave you."
        }

        Repeater {
            model: ns.vpn.vpns || []
            delegate: ColumnLayout {
                id: vr
                required property var modelData
                readonly property var v: modelData
                readonly property string busyAs: ns.busy[v.uuid] || ""
                readonly property string st: busyAs === "connecting" ? "connecting" : busyAs === "disconnecting" ? "on" : v.state
                readonly property var q: ns.ask[v.uuid] || (v.state === "failed" ? v.error : null)
                readonly property bool failed: !!q && ["password", "confirm", "plugin", "needs"].indexOf(q.code) < 0
                Layout.fillWidth: true
                spacing: 4

                // --- the row
                Rectangle {
                    Layout.fillWidth: true
                    implicitHeight: 46
                    radius: Theme.radiusMd
                    color: vr.st === "on" ? Theme.alpha(Theme.c.accent, 0.12) : (rowHover.hovered ? Theme.c.surface : "transparent")
                    HoverHandler { id: rowHover }
                    RowLayout {
                        anchors.fill: parent
                        anchors.leftMargin: 10
                        anchors.rightMargin: 8
                        spacing: 10
                        Dot { st: vr.failed ? "failed" : vr.st }
                        ColumnLayout {
                            Layout.fillWidth: true
                            spacing: 1
                            Text { Layout.fillWidth: true; text: vr.v.name; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.text; font.weight: vr.st === "on" ? Font.DemiBold : Font.Normal; elide: Text.ElideRight }
                            Text {
                                Layout.fillWidth: true
                                text: vr.st === "on" ? (vr.v.traffic === "own" ? "Own network · " : "All traffic · ") + (vr.busyAs === "disconnecting" ? "disconnecting…" : ns.since(vr.v.since))
                                    : vr.v.label + " · " + (vr.st === "connecting" ? "connecting…" : vr.failed ? "didn't connect" : "off")
                                color: vr.failed ? Theme.redText : Theme.c.muted
                                font.family: Theme.font; font.pixelSize: Theme.textSm
                                elide: Text.ElideRight
                            }
                        }
                        ObButton {
                            kind: "ghost"; icon: "󰇘"; text: ""
                            implicitWidth: 28; implicitHeight: 28
                            accessibleName: "More for " + vr.v.name
                            description: "Edit, show details or delete"
                            onClicked: { ns.menuFor = ns.menuFor === vr.v.uuid ? "" : vr.v.uuid; ns.deleteFor = ""; }
                        }
                        ObToggle {
                            label: "Connect " + vr.v.name
                            checked: vr.st === "on" || vr.st === "connecting"
                            onToggled: ns.toggleVpn(vr.v)
                        }
                    }
                }

                Sub { visible: vr.st === "on" && !!vr.v.note; Layout.leftMargin: 18; text: vr.v.note || ""; color: Theme.yellowText }

                // --- ⋯ menu, inline
                ColumnLayout {
                    visible: ns.menuFor === vr.v.uuid
                    Layout.fillWidth: true
                    Layout.leftMargin: 18
                    spacing: 0
                    ObRow { icon: "󰏫"; label: "Edit…"; height_: 30; onClicked: { ns.menuFor = ""; ns.editFor = vr.v.uuid; } }
                    ObRow { icon: "󰋼"; label: ns.detailsFor === vr.v.uuid ? "Hide details" : "Show details"; height_: 30; onClicked: ns.showDetails(vr.v) }
                    ObRow { icon: "󰆴"; label: "Delete…"; tint: Theme.redText; height_: 30; onClicked: { ns.menuFor = ""; ns.deleteFor = vr.v.uuid; } }
                }
                // Delete: confirm inline
                RowLayout {
                    visible: ns.deleteFor === vr.v.uuid
                    Layout.fillWidth: true
                    Layout.leftMargin: 18
                    spacing: 6
                    Sub { text: "Delete " + vr.v.name + " and any password saved for it?" }
                    ObButton { kind: "ghost"; text: "Keep"; implicitHeight: 28; onClicked: ns.deleteFor = "" }
                    ObButton {
                        kind: "danger"; text: "Delete"; implicitHeight: 28
                        onClicked: { ns.deleteFor = ""; ns.act(["remove", vr.v.uuid, "--panel"], {}, () => ns.refresh()); }
                    }
                }

                // --- inline question / failure box: plain reason, the field to fix it, Retry
                Rectangle {
                    id: box
                    visible: !!vr.q && vr.busyAs === ""
                    Layout.fillWidth: true
                    Layout.leftMargin: 18
                    implicitHeight: boxCol.implicitHeight + 16
                    radius: Theme.radiusMd
                    color: vr.failed ? Theme.alpha(Theme.c.red, 0.1) : Theme.c.surface
                    border.width: 1
                    border.color: vr.failed ? Theme.c.red : Theme.c.border
                    readonly property var needs: (vr.q && vr.q.needs) || []
                    function has(n) { return box.needs.indexOf(n) >= 0; }
                    readonly property var choices: (vr.q && vr.q.choices) || []
                    function submit(choice) {
                        const inp = typeof choice === "string" ? { choice: choice } : {};
                        if (box.has("password")) { inp.password = pwF.text; inp.user = userF.text; inp.remember = remT.checked; }
                        if (box.has("code")) inp.code = codeF.text;
                        if (box.has("psk")) inp.psk = pskF.text;
                        if (box.has("confirm")) inp.confirm = vr.q.confirm;
                        pwF.text = ""; codeF.text = ""; pskF.text = "";
                        ns.connectVpn(vr.v, inp);
                    }
                    onVisibleChanged: if (visible) focusFirst.restart()
                    Timer { id: focusFirst; interval: 60; onTriggered: { const f = Theme.firstFocusable(boxCol); if (f) f.forceActiveFocus(Qt.TabFocusReason); } }
                    ColumnLayout {
                        id: boxCol
                        anchors.left: parent.left; anchors.right: parent.right; anchors.top: parent.top
                        anchors.margins: 8
                        spacing: 6
                        Text {
                            Layout.fillWidth: true
                            text: vr.q ? vr.q.text : ""
                            color: Theme.c.fg
                            font.family: Theme.font; font.pixelSize: Theme.textMd
                            wrapMode: Text.WordWrap
                            Accessible.role: vr.failed ? Accessible.AlertMessage : Accessible.StaticText
                            Accessible.name: text
                        }
                        ObField {
                            id: userF
                            visible: box.has("password") && !!vr.q && vr.q.user !== undefined && vr.q.code === "password"
                            placeholder: "User name"; implicitHeight: 30
                            text: vr.q && vr.q.user ? vr.q.user : ""
                        }
                        ObField {
                            id: pwF
                            visible: box.has("password")
                            password: true; placeholder: "Password"; implicitHeight: 30
                            accessibleName: "Password for " + vr.v.name
                            Keys.onReturnPressed: box.submit()
                        }
                        ObField {
                            id: codeF
                            visible: box.has("code")
                            placeholder: "One-time code from your app or SMS"; implicitHeight: 30
                            Keys.onReturnPressed: box.submit()
                        }
                        ObField {
                            id: pskF
                            visible: box.has("psk")
                            password: true; placeholder: "Pre-shared key (shared secret)"; implicitHeight: 30
                            accessibleName: "Pre-shared key for " + vr.v.name
                            Keys.onReturnPressed: box.submit()
                        }
                        RowLayout {
                            visible: box.has("password")
                            spacing: 8
                            ObToggle { id: remT; label: "Remember password" }
                            Sub { text: "Remember password"; Layout.fillWidth: false }
                        }
                        // One under the other: VPN names can be long
                        Repeater {
                            model: box.choices
                            delegate: ObButton {
                                required property var modelData
                                required property int index
                                Layout.fillWidth: true
                                kind: index === 0 ? "primary" : "secondary"; implicitHeight: 28
                                text: modelData.label
                                onClicked: box.submit(modelData.id)
                            }
                        }
                        RowLayout {
                            Layout.fillWidth: true
                            spacing: 6
                            ObButton {
                                visible: box.has("install")
                                kind: "primary"; implicitHeight: 28
                                text: "Install " + ns.typeOf(vr.q && vr.q.install ? vr.q.install : vr.v.type).label + " support"
                                onClicked: ns.installPlugin(vr.q.install || vr.v.type, () => ns.connectVpn(vr.v, {}))
                            }
                            ObButton {
                                visible: !box.has("install") && box.choices.length === 0
                                kind: vr.failed && !box.has("confirm") ? "secondary" : (vr.q && vr.q.danger ? "danger" : "primary")
                                implicitHeight: 28
                                text: box.has("confirm") ? (vr.q.ok || "Continue") : vr.failed ? "Retry" : "Connect"
                                onClicked: box.submit()
                            }
                            Link {
                                visible: vr.failed && !!(vr.q && vr.q.detail)
                                text: ns.detailsFor === vr.v.uuid ? "Hide details" : "Show details"
                                onActivated: ns.showDetails(vr.v)
                            }
                            Item { Layout.fillWidth: true }
                            Link { text: vr.failed ? "Dismiss" : "Cancel"; onActivated: ns.dismissError(vr.v) }
                        }
                    }
                }

                // --- Show details
                Rectangle {
                    visible: ns.detailsFor === vr.v.uuid
                    Layout.fillWidth: true
                    Layout.leftMargin: 18
                    implicitHeight: detCol.implicitHeight + 16
                    radius: Theme.radiusMd
                    color: Theme.c.surface
                    ColumnLayout {
                        id: detCol
                        anchors.left: parent.left; anchors.right: parent.right; anchors.top: parent.top
                        anchors.margins: 8
                        spacing: 3
                        readonly property var d: ns.details
                        Sub { visible: !detCol.d; text: "Loading…" }
                        Repeater {
                            model: detCol.d ? [["Type", detCol.d.label], ["Server", detCol.d.server || "–"], ["User", detCol.d.user || "–"],
                                               ["Saved password", detCol.d.saved_password ? "yes" : "no"]] : []
                            delegate: RowLayout {
                                required property var modelData
                                Layout.fillWidth: true
                                Text { text: modelData[0]; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; Layout.preferredWidth: 100 }
                                Text { text: modelData[1]; color: Theme.c.fg; font.family: Theme.mono; font.pixelSize: Theme.textSm; Layout.fillWidth: true; elide: Text.ElideMiddle }
                            }
                        }
                        RowLayout {
                            visible: !!detCol.d
                            Layout.fillWidth: true
                            Text { text: "Connect automatically"; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; Layout.fillWidth: true }
                            ObToggle {
                                label: "Connect " + vr.v.name + " automatically"
                                checked: !!(detCol.d && detCol.d.autoconnect)
                                onToggled: {
                                    const on = !(detCol.d && detCol.d.autoconnect);
                                    ns.details = Object.assign({}, ns.details, { autoconnect: on });
                                    ns.act(["edit", vr.v.uuid, "--autoconnect", on ? "yes" : "no", "--panel"], {}, () => {});
                                }
                            }
                        }
                        RowLayout {
                            visible: !!detCol.d
                            Layout.fillWidth: true
                            Text { text: "Use for all internet traffic"; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; Layout.fillWidth: true }
                            ObToggle {
                                label: "Use " + vr.v.name + " for all internet traffic"
                                checked: !!(detCol.d && detCol.d.traffic === "all")
                                onToggled: {
                                    const t = detCol.d && detCol.d.traffic === "all" ? "own" : "all";
                                    ns.details = Object.assign({}, ns.details, { traffic: t });
                                    ns.act(["edit", vr.v.uuid, "--traffic", t, "--panel"], {}, res => { if (!res.ok) ns.ask = ns.set(ns.ask, vr.v.uuid, res); ns.refresh(); });
                                }
                            }
                        }
                        Sub {
                            visible: !!detCol.d
                            text: !detCol.d ? "" : (detCol.d.traffic === "all" ? "One VPN at a time can do this." : "Only its own network goes through it" + (detCol.d.networks.length ? " (" + detCol.d.networks.join(", ") + ")" : "") + ". Other VPNs can be on too.")
                                  + (vr.st === "on" ? " A change applies the next time it connects." : "")
                        }
                        RowLayout {
                            visible: !!(detCol.d && detCol.d.traffic === "own")
                            Layout.fillWidth: true
                            spacing: 6
                            ObField {
                                id: domF
                                Layout.fillWidth: true; implicitHeight: 30
                                placeholder: "Company names, e.g. corp.example"
                                accessibleName: "Names that " + vr.v.name + " looks up"
                                text: detCol.d ? detCol.d.domains || "" : ""
                            }
                            ObButton {
                                kind: "ghost"; text: "Save"; implicitHeight: 28
                                enabled_: !!detCol.d && domF.text.trim() !== (detCol.d.domains || "")
                                accessibleName: "Save the names for " + vr.v.name
                                onClicked: ns.act(["edit", vr.v.uuid, "--domains", domF.text.trim(), "--panel"], {}, res => { if (!res.ok) ns.ask = ns.set(ns.ask, vr.v.uuid, res); else ns.details = Object.assign({}, ns.details, { domains: domF.text.trim() }); })
                            }
                        }
                        Link {
                            visible: !!(detCol.d && detCol.d.saved_password)
                            text: "Forget saved password"
                            onActivated: ns.act(["forget-password", vr.v.uuid], {}, () => ns.showDetails(vr.v))
                        }
                        Text {
                            visible: !!(detCol.d && detCol.d.error && detCol.d.error.detail)
                            Layout.fillWidth: true
                            text: detCol.d && detCol.d.error ? "What the system said:\n" + detCol.d.error.detail : ""
                            color: Theme.c.muted
                            font.family: Theme.mono; font.pixelSize: Theme.textXs
                            wrapMode: Text.WrapAnywhere
                            maximumLineCount: 12
                            elide: Text.ElideRight
                        }
                    }
                }

                // --- Edit, inline
                Rectangle {
                    visible: ns.editFor === vr.v.uuid
                    Layout.fillWidth: true
                    Layout.leftMargin: 18
                    implicitHeight: edCol.implicitHeight + 16
                    radius: Theme.radiusMd
                    color: Theme.c.surface
                    onVisibleChanged: if (visible) { edName.text = vr.v.name; edServer.text = ""; edUser.text = ""; edPsk.text = ""; edName.input.forceActiveFocus(); }
                    readonly property bool full: ["l2tp", "ikev2", "pptp", "openconnect"].indexOf(vr.v.type) >= 0
                    ColumnLayout {
                        id: edCol
                        anchors.left: parent.left; anchors.right: parent.right; anchors.top: parent.top
                        anchors.margins: 8
                        spacing: 6
                        ObField { id: edName; placeholder: "Name"; implicitHeight: 30 }
                        ObField { id: edServer; visible: parent.parent.full; placeholder: "Server (leave empty to keep)"; implicitHeight: 30 }
                        ObField { id: edUser; visible: parent.parent.full; placeholder: "User name (leave empty to keep)"; implicitHeight: 30 }
                        ObField { id: edPsk; visible: vr.v.type === "l2tp"; password: true; placeholder: "New pre-shared key (leave empty to keep)"; implicitHeight: 30 }
                        RowLayout {
                            Layout.fillWidth: true
                            Item { Layout.fillWidth: true }
                            ObButton { kind: "ghost"; text: "Cancel"; implicitHeight: 28; onClicked: ns.editFor = "" }
                            ObButton {
                                kind: "primary"; text: "Save"; implicitHeight: 28
                                onClicked: {
                                    const a = ["edit", vr.v.uuid, "--new-name", edName.text.trim(), "--server", edServer.text.trim(), "--user", edUser.text.trim(), "--panel"];
                                    const inp = edPsk.text ? { psk: edPsk.text } : {};
                                    edPsk.text = "";
                                    ns.editFor = "";
                                    ns.act(a, inp, res => { if (!res.ok) ns.ask = ns.set(ns.ask, vr.v.uuid, res); ns.refresh(); });
                                }
                            }
                        }
                    }
                }
            }
        }

        // ---------------- + Add VPN (inline guided form)
        ColumnLayout {
            visible: ns.adding
            Layout.fillWidth: true
            Layout.topMargin: 4
            spacing: 6
            readonly property var t: ns.typeOf(ns.addType)
            onVisibleChanged: if (visible) { addName.text = ""; addServer.text = ""; addUser.text = ""; addPsk.text = ""; addPeer.text = ""; addAddr.text = ""; ns.addMsg = ""; ns.addPub = ""; }
            Text { text: "Add a VPN"; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.text; font.weight: Font.DemiBold }
            Choice {
                label: "VPN type"
                options: (ns.vpn.types || []).map(t => ({ id: t.id, label: t.id === "openconnect" ? "Company" : t.label }))
                value: ns.addType
                onPicked: v => { ns.addType = v; ns.addMsg = ""; }
            }
            Sub { text: parent.t.hint + (parent.t.installed ? "" : " Its support gets installed first (your password is asked once).") }
            Choice {
                visible: ns.addType === "openconnect"
                label: "Which company VPN"
                options: (ns.vpn.protocols || []).map(p => ({ id: p.id, label: p.label.split(" / ")[0] }))
                value: ns.addProtocol
                onPicked: v => ns.addProtocol = v
            }
            ObField { id: addName; visible: ns.addType !== "openvpn"; placeholder: "Name, e.g. Work VPN"; implicitHeight: 30 }
            ObField { id: addServer; visible: ns.addType !== "openvpn"; placeholder: ns.addType === "wireguard" ? "Server and port, e.g. vpn.example.com:51820" : "Server, e.g. vpn.example.com"; implicitHeight: 30 }
            ObField { id: addPeer; visible: ns.addType === "wireguard"; placeholder: "Server public key"; implicitHeight: 30 }
            ObField { id: addAddr; visible: ns.addType === "wireguard"; placeholder: "Your VPN address, e.g. 10.0.0.2/32"; implicitHeight: 30 }
            ObField { id: addUser; visible: ["l2tp", "ikev2", "openconnect"].indexOf(ns.addType) >= 0; placeholder: "Your user name"; implicitHeight: 30 }
            ObField { id: addPsk; visible: ns.addType === "l2tp"; password: true; placeholder: "Pre-shared key (shared secret)"; implicitHeight: 30 }
            Sub { visible: ns.addMsg !== ""; text: ns.addMsg; color: ns.addBad ? Theme.redText : Theme.c.fg }
            TextEdit {
                visible: ns.addPub !== ""
                Layout.fillWidth: true
                text: ns.addPub
                readOnly: true; selectByMouse: true
                color: Theme.c.fg
                font.family: Theme.mono; font.pixelSize: Theme.textSm
                wrapMode: TextEdit.WrapAnywhere
                Accessible.name: "Your public key"
            }
            RowLayout {
                Layout.fillWidth: true
                spacing: 6
                Item { Layout.fillWidth: true }
                ObButton { kind: "ghost"; text: ns.addPub !== "" ? "Done" : "Cancel"; implicitHeight: 28; onClicked: ns.adding = false }
                ObButton {
                    visible: ns.addType === "openvpn"
                    kind: "primary"; text: "Import .ovpn"; implicitHeight: 28
                    onClicked: { ns.adding = false; ns.openImport(); }
                }
                ObButton {
                    visible: ns.addType !== "openvpn" && ns.addPub === ""
                    kind: "primary"; text: "Save and connect"; implicitHeight: 28
                    enabled_: addName.text.trim() !== "" && addServer.text.trim() !== ""
                    onClicked: ns.saveNew(addName.text, addServer.text, addUser.text, addPeer.text, addAddr.text, addPsk.text, () => { addPsk.text = ""; })
                }
            }
        }

        // ---------------- Import .conf / .ovpn
        ColumnLayout {
            visible: ns.importing
            Layout.fillWidth: true
            Layout.topMargin: 4
            spacing: 4
            Text { text: "Import a VPN file"; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.text; font.weight: Font.DemiBold }
            Sub { text: ns.files.length ? "Found in Downloads, Desktop and Documents:" : "No .conf or .ovpn files in Downloads, Desktop or Documents. Type the file's path:" }
            Repeater {
                model: ns.files
                delegate: ObRow {
                    required property var modelData
                    icon: modelData.type === "wireguard" ? "󰖂" : "󰦝"
                    label: modelData.name
                    sublabel: (modelData.type === "wireguard" ? "WireGuard" : "OpenVPN") + " · " + modelData.where
                    onClicked: ns.importFile(modelData.path, modelData.name)
                }
            }
            RowLayout {
                Layout.fillWidth: true
                spacing: 6
                ObField { id: impPath; placeholder: "~/path/to/file.conf"; implicitHeight: 30; Keys.onReturnPressed: impGo.clicked() }
                ObButton {
                    id: impGo
                    kind: "secondary"; text: "Import"; implicitHeight: 30
                    enabled_: impPath.text.trim() !== ""
                    onClicked: {
                        const p = impPath.text.trim().replace(/^~(?=\/)/, Quickshell.env("HOME"));
                        ns.importFile(p, p.split("/").pop().replace(/\.(conf|ovpn)$/i, ""));
                    }
                }
            }
            Sub { visible: ns.addMsg !== "" && ns.importing; text: ns.addMsg; color: ns.addBad ? Theme.redText : Theme.c.fg }
            RowLayout { Item { Layout.fillWidth: true } ObButton { kind: "ghost"; text: "Cancel"; implicitHeight: 28; onClicked: ns.importing = false } }
        }

        RowLayout {
            visible: !ns.adding && !ns.importing
            Layout.fillWidth: true
            Layout.topMargin: 4
            spacing: 6
            ObButton { kind: "secondary"; icon: "󰐕"; text: "Add VPN"; implicitHeight: 28; onClicked: { ns.addType = "wireguard"; ns.adding = true; } }
            ObButton { kind: "ghost"; icon: "󰈔"; text: "Import .conf / .ovpn"; implicitHeight: 28; onClicked: ns.openImport() }
        }
    }

    // ============================================================ Wired
    ColumnLayout {
        visible: ns.tab === "wired"
        Layout.fillWidth: true
        spacing: 2
        Sub { visible: ns.wired.length === 0; text: "This computer has no network cable port (or its adapter is unplugged)." }
        ConnCard { visible: ns.cur.ok && ns.cur.kind === "ethernet" }
        Repeater {
            model: ns.wired
            delegate: RowLayout {
                required property var modelData
                readonly property bool up: modelData.state === "connected"
                Layout.fillWidth: true
                spacing: 8
                ObRow {
                    focusable: false
                    icon: "󰈀"
                    label: "Cable (" + modelData.dev + ")"
                    sublabel: parent.up ? "Connected" : modelData.state === "unavailable" ? "No cable plugged in" : modelData.state === "connecting" ? "Connecting…" : "Not connected"
                    active: parent.up
                }
                SpeedButton { visible: parent.up && ns.cur.ok && ns.cur.dev === modelData.dev }
                ObToggle {
                    visible: modelData.state !== "unavailable"
                    label: "Use cable " + modelData.dev
                    checked: parent.up
                    onToggled: { wiredAct.command = ["nmcli", "device", parent.up ? "disconnect" : "connect", modelData.dev]; wiredAct.running = true; }
                }
            }
        }
    }

    // ============================================================ footer
    Rectangle { Layout.fillWidth: true; Layout.topMargin: 4; implicitHeight: 1; color: Theme.c.border }
    RowLayout {
        Layout.fillWidth: true
        spacing: 6
        Text {
            Layout.fillWidth: true
            text: ns.tab === "vpn" ? (ns.vpn.total ? ns.vpn.connected + " of " + ns.vpn.total + " connected" : "")
                : ns.tab === "wifi" ? (ns.qp.wifiList.some(n => n.active) ? "Connected" : "") : ""
            color: Theme.c.muted
            font.family: Theme.font; font.pixelSize: Theme.textSm
        }
        Link {
            text: "All network settings"
            onActivated: { ns.qp.close(); Quickshell.execDetached(["obuntu-network"]); }
        }
    }

    // ------------------------------------------------------------ add / import
    Process {
        id: filesProc
        command: ["obuntu-vpn", "files"]
        stdout: StdioCollector { onStreamFinished: { try { ns.files = JSON.parse(this.text); } catch (e) { ns.files = []; } } }
    }
    function openImport() {
        ns.addMsg = "";
        ns.importing = true;
        if (!filesProc.running) filesProc.running = true;
    }
    function afterAdd(res, name) {
        if (res.ok) {
            ns.addBad = false;
            if (res.public_key) { ns.addPub = res.public_key; ns.addMsg = res.text || ""; ns.refresh(); return; }
            ns.adding = false; ns.importing = false;
            ns.qp.netTab = "vpn";
            const n = res.name || name;
            ns.refresh();
            if (res.connect !== false) connectLater.go(n);
        } else if (res.code === "plugin") {
            ns.addBad = false;
            ns.addMsg = res.text;
            ns.installPlugin(res.install, null);
        } else { ns.addBad = true; ns.addMsg = res.text || "That didn't work."; }
    }
    Timer {
        id: connectLater
        interval: 300
        property string name: ""
        function go(n) { name = n; restart(); }
        onTriggered: { const v = (ns.vpn.vpns || []).find(x => x.name === name); if (v) ns.connectVpn(v, {}); else ns.connectVpn({ name: name, uuid: name }, {}); }
    }
    function saveNew(name, server, user, peer, addr, psk, clear) {
        ns.addMsg = "Saving…"; ns.addBad = false;
        const a = ["add-quick", "--type", ns.addType, "--name", name.trim(), "--server", server.trim(), "--user", user.trim(), "--panel"];
        if (ns.addType === "openconnect") a.push("--protocol", ns.addProtocol);
        if (ns.addType === "wireguard") a.push("--peer-key", peer.trim(), "--address", addr.trim());
        ns.act(a, psk ? { psk: psk } : {}, res => { clear(); ns.afterAdd(res, name.trim()); });
    }
    function importFile(path, name) {
        ns.addMsg = "Importing…"; ns.addBad = false;
        ns.act(["import", path, "--name", name, "--panel"], {}, res => ns.afterAdd(res, name));
    }
}
