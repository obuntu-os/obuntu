import Quickshell
import Quickshell.Io
import QtQuick
import QtQuick.Layouts
import qs.controls
import qs.theme

// Phone companion (optional, off by default): see Obuntu's notifications and answer its approval and password
// cards from a paired phone, over Tailscale or a private network you choose. Opened from Super+Space, Connect,
// Phone companion, or `obuntu-phone open`. Behind it: obuntu-phone (status --json, on|off, interface add|remove,
// firewall allow, pair --json, pair-cancel, remove ID, ca-qr --json, polkit on|off, locked on|off). Organisation policy greys the
// switch and says why. Pairing needs the QR and the login password of this computer's user (typed on the phone).
// "Fix SSL on phone" shows the QR of the certificate setup page (install the CA once; Tailscale HTTPS needs none).
// The pairing QR holds a one-time code (2 minutes): it lives only in memory here, is never logged, and is dropped
// when it expires, on Cancel, when a phone pairs, and when the panel closes.
ColumnLayout {
    id: ph
    required property var qp
    readonly property bool shown: qp.section === "phone"
    Layout.fillWidth: true
    spacing: Theme.space2

    property var info: ({ enabled: false, allowed: true, why_not: "", running: false, urls: [], interfaces: [], devices: [], pairing_seconds: 0,
                          tls_mode: "local-ca", ca_setup_url: "", pair_user: "", polkit_enabled: false, polkit_allowed: true, polkit_why: "",
                          admin_commands_enabled: false, admin_commands_allowed: true, admin_commands_why: "", all_alerts: false,
                          allow_while_locked: true, locked_allowed: true, locked_why: "",
                          post_quantum: { offered: false, scheme: "P-256", required: false, required_by_policy: false },
                          screen: { active: false, session: null, tools: { scrcpy: false, adb: false, uxplay: false, idevice_id: false, ideviceinfo: false, android_ready: false, ios_ready: false }, devices: [], capabilities: {} } })
    readonly property var pq: (ph.info && ph.info.post_quantum) ? ph.info.post_quantum : ({ offered: false, scheme: "P-256", required: false, required_by_policy: false })
    readonly property var screenInfo: (ph.info && ph.info.screen) ? ph.info.screen : ({ active: false, session: null, tools: {}, devices: [], capabilities: {} })
    readonly property var screenTools: (screenInfo && screenInfo.tools) ? screenInfo.tools : ({})
    readonly property var screenDevices: (screenInfo && screenInfo.devices) ? screenInfo.devices : []
    readonly property bool missingScreenTools: !screenTools.scrcpy || !screenTools.adb || !screenTools.uxplay
    property var caCard: null
    property bool loaded: false
    property var pair: null
    property bool more: false               // "More settings": networks, certificates, phone screen
    property real pairEnds: 0
    property int pairLeft: 0
    property int pairDevices: 0
    property string note: ""
    property string noteKind: "ok"

    function refresh() { if (!statusProc.running) statusProc.running = true; }
    onShownChanged: {
        if (shown) { note = ""; refresh(); }
        else { endPair(); endCa(); }
    }

    Process {
        id: statusProc
        command: ["obuntu-phone", "status", "--json"]
        stdout: StdioCollector {
            onStreamFinished: {
                try {
                    const d = JSON.parse(this.text.trim());
                    if (!d) return;
                    ph.info = d;
                    ph.loaded = true;
                    if (ph.pair && (d.devices || []).length > ph.pairDevices) {
                        ph.endPair();
                        ph.say("ok", "Phone paired.");
                    }
                } catch (e) {}
            }
        }
    }
    Process {
        id: actProc
        stderr: StdioCollector { id: actErrCollector }
        onExited: (code, status) => {
            if (code !== 0) {
                const msg = (actErrCollector.text || "").trim();
                ph.say("error", msg !== "" ? msg : "That didn't work. Check obuntu-phone status.");
            }
            ph.refresh();
        }
    }
    function say(kind, text) { noteKind = kind; note = text; }
    function cmd(argv) {
        if (actProc.running) return;
        note = "";
        actProc.command = ["obuntu-phone"].concat(argv);
        actProc.running = true;
    }
    function firstAndroidSerial() {
        const list = ph.screenDevices || [];
        for (let i = 0; i < list.length; i++) {
            if (list[i] && list[i].platform === "android" && list[i].connected && list[i].serial) return String(list[i].serial);
        }
        return "";
    }
    function startScreen(sub) {
        if (sub === "start" || sub === "dex") {
            const ser = ph.firstAndroidSerial();
            ph.cmd(ser ? ["screen", sub, "--serial", ser] : ["screen", sub]);
            return;
        }
        ph.cmd(["screen", sub]);
    }
    function installScreenTools() {
        const t = ph.screenTools || {};
        const needAndroid = !t.scrcpy || !t.adb;
        const needIos = !t.uxplay;
        const target = (needAndroid && needIos) ? "all" : needAndroid ? "android" : "ios";
        ph.cmd(["screen", "install", target]);
    }
    Process {
        id: pairProc
        command: ["obuntu-phone", "pair", "--json"]
        stdout: StdioCollector {
            onStreamFinished: {
                try {
                    const d = JSON.parse(this.text.trim());
                    if (d && d.url && d.qr && d.qr.length) {
                        ph.pairDevices = (ph.info.devices || []).length;
                        ph.pairEnds = Date.now() + d.expires_in * 1000;
                        ph.pairLeft = d.expires_in;
                        ph.pair = d;
                    }
                } catch (e) {}
            }
        }
        onExited: (code, status) => {
            if (code !== 0 || !ph.pair) ph.say("error", "Couldn't make a pairing code. Is Tailscale connected, or a network chosen?");
        }
    }
    function startPair() { if (!pairProc.running) { note = ""; pairProc.running = true; } }
    Process {
        id: caProc
        command: ["obuntu-phone", "ca-qr", "--json"]
        stdout: StdioCollector {
            onStreamFinished: {
                try {
                    const d = JSON.parse(this.text.trim());
                    if (d && d.url && d.qr && d.qr.length) ph.caCard = d;
                } catch (e) {}
            }
        }
        onExited: (code, status) => { if (code !== 0 || !ph.caCard) ph.say("error", "Couldn't make the certificate code. Is the phone companion listening on a network?"); }
    }
    function startCa() { if (!caProc.running) { note = ""; caProc.running = true; } }
    function endCa() { ph.caCard = null; }
    function endPair() {
        if (ph.pair) Quickshell.execDetached(["obuntu-phone", "pair-cancel"]);
        ph.pair = null; ph.pairLeft = 0;
    }
    Timer {
        interval: 1000; repeat: true
        running: ph.shown && !!ph.info.enabled && (ph.info.urls || []).length === 0 && !actProc.running
        onTriggered: ph.refresh()
    }
    Timer {
        interval: 1000; repeat: true
        running: !!ph.pair
        property int ticks: 0
        onTriggered: {
            ph.pairLeft = Math.max(0, Math.round((ph.pairEnds - Date.now()) / 1000));
            if (ph.pairLeft <= 0 || !ph.shown) { ph.endPair(); return; }
            if (++ticks % 2 === 0 && !statusProc.running) statusProc.running = true;     // notice the phone pairing
        }
    }

    // What the section shows, and its buttons without a pointer (offscreen smoke test):
    //   qs -p shell.qml ipc call phone act state|refresh|toggle|pair|cancel|remove|polkit|admin|more ARG
    IpcHandler {
        target: "phone"
        function act(op: string, arg: string): string {
            if (op === "pair") { ph.startPair(); return "ok"; }
            if (op === "cancel") { ph.endPair(); return "ok"; }
            if (op === "refresh") { statusProc.running = false; statusProc.running = true; return "ok"; }
            if (op === "toggle") { ph.cmd([ph.info.enabled ? "off" : "on"]); return "ok"; }
            if (op === "ca") { ph.startCa(); return "ok"; }
            if (op === "closeca") { ph.endCa(); return "ok"; }
            if (op === "alerts") { ph.cmd(["alerts", ph.info.all_alerts ? "obuntu" : "all"]); return "ok"; }
            if (op === "polkit") { ph.cmd(["polkit", ph.info.polkit_enabled ? "off" : "on"]); return "ok"; }
            if (op === "admin") { ph.cmd(["admin-commands", ph.info.admin_commands_enabled ? "off" : "on"]); return "ok"; }
            if (op === "more") { ph.more = arg !== "off"; return "ok"; }
            if (op === "locked") { ph.cmd(["locked", ph.info.allow_while_locked ? "off" : "on"]); return "ok"; }
            if (op === "quantum") { ph.cmd(["quantum-safe", ph.pq.required ? "off" : "on"]); return "ok"; }
            if (op === "remove") { ph.cmd(["remove", arg]); return "ok"; }
            if (op === "screen_mirror") { ph.startScreen("start"); return "ok"; }
            if (op === "screen_dex") { ph.startScreen("dex"); return "ok"; }
            if (op === "screen_ios") { ph.startScreen("ios"); return "ok"; }
            if (op === "screen_stop") { ph.cmd(["screen", "stop"]); return "ok"; }
            if (op === "screen_install") { ph.installScreenTools(); return "ok"; }
            if (op === "screen_connect") { ph.cmd(["screen", "connect", "--host", arg]); return "ok"; }
            return JSON.stringify({ shown: ph.shown, enabled: !!ph.info.enabled, allowed: !!ph.info.allowed, pairing: !!ph.pair,
                                    qr: ph.pair ? ph.pair.qr.length : 0, left: ph.pairLeft, why: ph.info.why_not || "", note: ph.note,
                                    devices: (ph.info.devices || []).map(d => d.name), tls: ph.info.tls_mode || "", ca: !!ph.caCard,
                                    caqr: ph.caCard ? ph.caCard.qr.length : 0, polkit: !!ph.info.polkit_enabled, polkitAllowed: !!ph.info.polkit_allowed,
                                    whileLocked: !!ph.info.allow_while_locked, lockedAllowed: !!ph.info.locked_allowed, user: ph.info.pair_user || "",
                                    pq: ph.pq.scheme || "", pqRequired: !!ph.pq.required,
                                    polkitWhy: ph.info.polkit_allowed ? "" : (ph.info.polkit_why || ""),
                                    screenActive: !!ph.screenInfo.active,
                                    screenMode: (ph.screenInfo.session && ph.screenInfo.session.mode) ? String(ph.screenInfo.session.mode) : "",
                                    screenDevices: (ph.screenDevices || []).map(d => d.name),
                                    screenMissingTools: ph.missingScreenTools });
        }
    }

    // ---------------- title + state
    RowLayout {
        Layout.fillWidth: true
        Text {
            Layout.fillWidth: true
            text: "Phone companion"
            color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textLg; font.weight: Font.DemiBold
            Accessible.role: Accessible.Heading
            Accessible.name: text
        }
        ObChip {
            visible: ph.loaded
            text: !ph.info.allowed ? "Not allowed" : ph.info.enabled ? "On" : "Off"
            selected: true
            tone: !ph.info.allowed ? "warn" : ph.info.enabled ? "ok" : "neutral"
            accessibleName: "Phone companion: " + text
        }
    }
    RowLayout {
        Layout.fillWidth: true
        spacing: 10
        ObToggle {
            label: "Phone companion"
            enabled: !!ph.info.allowed && !actProc.running
            checked: !!ph.info.enabled
            onToggled: { if (checked) ph.endPair(); ph.cmd([checked ? "off" : "on"]); }
        }
        Text {
            Layout.fillWidth: true; wrapMode: Text.Wrap
            text: !ph.info.allowed ? String(ph.info.why_not)
                  : "Get this computer's alerts on your phone and answer its password and permission requests there."
            color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
        }
    }
    Text {
        visible: ph.note !== ""
        Layout.fillWidth: true; wrapMode: Text.Wrap
        text: ph.note
        color: ph.noteKind === "error" ? Theme.redText : Theme.c.fg
        font.family: Theme.font; font.pixelSize: Theme.textSm
        Accessible.role: Accessible.StaticText
        Accessible.name: text
    }

    ColumnLayout {
        visible: !!ph.info.enabled
        Layout.fillWidth: true
        spacing: Theme.space2

        // ---------------- phones
        ObSection { text: "Your phones" }
        // pairing QR: right where Pair a phone was clicked, with the three steps next to it
        ColumnLayout {
            visible: !!ph.pair
            Layout.fillWidth: true
            spacing: 6
            Rectangle {
                Layout.alignment: Qt.AlignHCenter
                Layout.preferredWidth: 224; Layout.preferredHeight: 224
                radius: Theme.radiusSm
                color: "white"   // lint-ok: a QR code is always black on white
                Canvas {
                    id: qrCanvas
                    anchors.fill: parent; anchors.margins: 8
                    property var modules: ph.pair ? ph.pair.qr : []
                    Accessible.role: Accessible.Graphic
                    Accessible.name: "Pairing QR code"
                    onModulesChanged: requestPaint()
                    onPaint: {
                        const ctx = getContext("2d");
                        ctx.fillStyle = "white"; ctx.fillRect(0, 0, width, height);   // lint-ok: QR colours
                        const m = modules || [], n = m.length;
                        if (!n) return;
                        const sz = Math.floor(Math.min(width, height) / n), off = Math.floor((width - sz * n) / 2);
                        ctx.fillStyle = "black";   // lint-ok: QR colours
                        for (let y = 0; y < n; y++) for (let x = 0; x < n; x++) if (m[y][x]) ctx.fillRect(off + x * sz, off + y * sz, sz, sz);
                    }
                }
            }
            Text {
                Layout.fillWidth: true; wrapMode: Text.Wrap
                text: "1  Open Obuntu Companion on your phone\n2  Tap Scan the code and point it here\n3  Type your password for " + (ph.info.pair_user ? "\"" + ph.info.pair_user + "\"" : "this computer")
                color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textSm; lineHeight: 1.3
            }
            Text {
                Layout.fillWidth: true; wrapMode: Text.Wrap; horizontalAlignment: Text.AlignHCenter
                text: "This code works once, for " + ph.pairLeft + " more seconds."
                color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs
            }
            ObButton {
                Layout.alignment: Qt.AlignHCenter
                kind: "secondary"
                implicitHeight: 28
                text: "Cancel"
                onClicked: ph.endPair()
            }
        }

        ObButton {
            visible: !ph.pair
            Layout.fillWidth: true
            kind: "primary"
            implicitHeight: 36
            icon: "󰏲"
            text: (ph.info.devices || []).length ? "Pair another phone" : "Pair a phone"
            description: "Shows a code to scan with the Obuntu Companion app"
            enabled_: (ph.info.urls || []).length > 0 && !pairProc.running
            onClicked: ph.startPair()
        }
        Text {
            visible: (ph.info.devices || []).length === 0 && !ph.pair
            Layout.fillWidth: true; wrapMode: Text.Wrap
            text: "No phone yet. Install Obuntu Companion on your phone, then pair it here."
            color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
        }
        Repeater {
            model: ph.info.devices || []
            delegate: RowLayout {
                required property var modelData
                Layout.fillWidth: true
                spacing: 10
                ColumnLayout {
                    Layout.fillWidth: true
                    spacing: 0
                    Text { text: modelData.name; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textMd; elide: Text.ElideRight; Layout.fillWidth: true; textFormat: Text.PlainText }
                    Text {
                        text: (modelData.last_seen ? "Last connected " + String(modelData.last_seen).slice(0, 16).replace("T", " ") : "Not connected yet")
                              + (modelData.allow_polkit ? " · answers password requests" : "")
                        Layout.fillWidth: true; elide: Text.ElideRight
                        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                    }
                }
                // This screen on that phone: one button that steps Off > See > See and use
                ObButton {
                    readonly property string mode: String(modelData.view || "off")
                    visible: !!ph.info.view_allowed || mode !== "off"
                    kind: mode === "off" ? "ghost" : "secondary"
                    implicitHeight: 28
                    icon: mode === "control" ? "󰍽" : mode === "watch" ? "󰈈" : "󰈉"
                    text: mode === "control" ? "Sees and uses screen" : mode === "watch" ? "Sees screen" : "Screen off"
                    accessibleName: "This screen on " + modelData.name + ": " + text
                    description: "Switch between: can't see this screen, can see it, can see and use it"
                    onClicked: ph.cmd(["view", mode === "off" ? "watch" : mode === "watch" ? "control" : "off", modelData.id])
                }
                ObButton {
                    kind: "secondary"
                    implicitHeight: 28
                    text: "Remove"
                    accessibleName: "Remove " + modelData.name
                    description: "Unpair " + modelData.name + ": it stops working at once"
                    onClicked: ph.cmd(["remove", modelData.id])
                }
            }
        }

        // ---------------- prompts on the phone
        ObSection { text: "On your phone" }
        RowLayout {
            Layout.fillWidth: true
            spacing: 10
            ObToggle {
                label: "Alerts from every app"
                enabled: (ph.info.devices || []).length > 0 && !actProc.running
                checked: !!ph.info.all_alerts
                onToggled: ph.cmd(["alerts", checked ? "obuntu" : "all"])
            }
            Text {
                Layout.fillWidth: true; wrapMode: Text.Wrap
                text: ph.info.all_alerts ? "Every app's alerts also go to your phone, chat and mail included."
                      : "Off: your phone gets Obuntu's own alerts only (security, malware, updates, requests)."
                color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
            }
        }
        RowLayout {
            Layout.fillWidth: true
            spacing: 10
            ObToggle {
                label: "Password and permission requests"
                enabled: !!ph.info.polkit_allowed && (ph.info.devices || []).length > 0 && !actProc.running
                checked: !!ph.info.polkit_enabled
                onToggled: ph.cmd(["polkit", checked ? "off" : "on"])
            }
            Text {
                Layout.fillWidth: true; wrapMode: Text.Wrap
                text: !ph.info.polkit_allowed ? String(ph.info.polkit_why)
                      : (ph.info.devices || []).length === 0 ? "Pair a phone first."
                      : "Admin password requests and new USB devices also show on your phone. Answer on either: the first answer wins."
                color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
            }
        }
        RowLayout {
            visible: !!ph.info.polkit_enabled
            Layout.fillWidth: true
            spacing: 10
            ObToggle {
                label: "Admin commands (sudo)"
                enabled: !!ph.info.admin_commands_allowed && !actProc.running
                checked: !!ph.info.admin_commands_enabled
                onToggled: ph.cmd(["admin-commands", checked ? "off" : "on"])
            }
            Text {
                Layout.fillWidth: true; wrapMode: Text.Wrap
                text: !ph.info.admin_commands_allowed ? String(ph.info.admin_commands_why)
                      : "Commands run as admin, like a system upgrade, also ask on your phone. It shows the exact command first."
                color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
            }
        }
        RowLayout {
            visible: !!ph.info.polkit_enabled
            Layout.fillWidth: true
            spacing: 10
            ObToggle {
                label: "Also while the screen is locked"
                enabled: !!ph.info.locked_allowed && !actProc.running
                checked: !!ph.info.allow_while_locked
                onToggled: ph.cmd(["locked", checked ? "off" : "on"])
            }
            Text {
                Layout.fillWidth: true; wrapMode: Text.Wrap
                text: !ph.info.locked_allowed ? String(ph.info.locked_why)
                      : "Answer from your phone while this computer stays locked."
                color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
            }
        }
        RowLayout {
            visible: !!ph.info.polkit_enabled && !!ph.pq.offered
            Layout.fillWidth: true
            spacing: 10
            ObToggle {
                label: "Quantum-safe phones only"
                enabled: !ph.pq.required_by_policy && !actProc.running
                checked: !!ph.pq.required
                onToggled: ph.cmd(["quantum-safe", checked ? "off" : "on"])
            }
            Text {
                Layout.fillWidth: true; wrapMode: Text.Wrap
                text: ph.pq.required_by_policy ? "Your organisation requires post-quantum encryption for passwords sent from a phone."
                      : "Refuse phone apps too old for post-quantum encryption (" + ph.pq.scheme + ")."
                color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
            }
        }

        // everything technical, out of the way until asked for
        ObButton {
            Layout.fillWidth: true
            kind: "ghost"
            implicitHeight: 28
            text: ph.more ? "Fewer settings" : "More settings (networks, security, phone screen)"
            onClicked: ph.more = !ph.more
        }
        ColumnLayout {
            visible: ph.more
            Layout.fillWidth: true
            spacing: Theme.space2
            // ---------------- networks
            ObSection { text: "Networks" }
            Text {
                Layout.fillWidth: true; wrapMode: Text.Wrap
                text: {
                    const ifaces = Array.from(new Set((ph.info.urls || []).map(u => u.iface)));
                    if (ifaces.length > 0) return "Listening on " + ifaces.join(", ") + " only.";
                    return ph.info.running ? "Starting…" : "Not listening yet: connect Tailscale, or choose a private network below.";
                }
                color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
            }
            Repeater {
                model: (ph.info.interfaces || []).filter(i => i.usable)
                delegate: RowLayout {
                    required property var modelData
                    Layout.fillWidth: true
                    spacing: 10
                    ObToggle {
                        label: "Listen on " + modelData.name
                        checked: modelData.chosen || (modelData.name === ph.info.default_interface && !(ph.info.interfaces || []).some(i => i.chosen))
                        onToggled: ph.cmd(["interface", checked ? "remove" : "add", modelData.name])
                    }
                    Text {
                        Layout.fillWidth: true; elide: Text.ElideRight
                        text: (modelData.kind === "tailscale" ? "Tailscale" : modelData.kind === "vpn" ? "VPN" : modelData.name.startsWith("w") ? "Wi-Fi" : "Home or office network") + "  (" + modelData.name + ")"
                        color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textSm
                    }
                    ObButton {
                        visible: modelData.chosen && modelData.kind !== "tailscale"
                        kind: "secondary"
                        implicitHeight: 24
                        text: "Allow"
                        description: "Obuntu's firewall blocks incoming connections; this lets your phone reach it on " + modelData.name + " (asks for your password)"
                        onClicked: ph.cmd(["firewall", "allow", modelData.name])
                    }
                }
            }

            // ---------------- connection security (HTTPS certificate)
            ObSection { text: "Secure connection" }
            RowLayout {
                visible: ph.info.tls_mode === "tailscale"
                Layout.fillWidth: true
                spacing: 8
                ObChip {
                    text: "Trusted"
                    selected: true
                    tone: "ok"
                    accessibleName: "Trusted HTTPS certificate"
                }
                Text {
                    Layout.fillWidth: true; wrapMode: Text.Wrap
                    text: "Trusted HTTPS certificate (Tailscale)"
                    color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textSm
                    Accessible.role: Accessible.StaticText
                    Accessible.name: text
                }
            }
            ColumnLayout {
                visible: ph.info.tls_mode !== "tailscale"
                Layout.fillWidth: true
                spacing: 6
                ObButton {
                    visible: !ph.caCard
                    kind: "secondary"
                    implicitHeight: 28
                    text: "Fix SSL on phone (Install CA)"
                    description: "Shows a QR code for a one-time certificate setup page: iPhone and Android, no more security warning"
                    enabled_: !!ph.info.ca_setup_url && !caProc.running
                    onClicked: ph.startCa()
                }
                ColumnLayout {
                    visible: !!ph.caCard
                    Layout.fillWidth: true
                    spacing: 6
                    Rectangle {
                        Layout.alignment: Qt.AlignHCenter
                        Layout.preferredWidth: 200; Layout.preferredHeight: 200
                        radius: Theme.radiusSm
                        color: "white"   // lint-ok: a QR code is always black on white
                        Canvas {
                            id: caCanvas
                            anchors.fill: parent; anchors.margins: 8
                            property var modules: ph.caCard ? ph.caCard.qr : []
                            Accessible.role: Accessible.Graphic
                            Accessible.name: "Certificate setup QR code"
                            onModulesChanged: requestPaint()
                            onPaint: {
                                const ctx = getContext("2d");
                                ctx.fillStyle = "white"; ctx.fillRect(0, 0, width, height);   // lint-ok: QR colours
                                const m = modules || [], n = m.length;
                                if (!n) return;
                                const sz = Math.floor(Math.min(width, height) / n), off = Math.floor((width - sz * n) / 2);
                                ctx.fillStyle = "black";   // lint-ok: QR colours
                                for (let y = 0; y < n; y++) for (let x = 0; x < n; x++) if (m[y][x]) ctx.fillRect(off + x * sz, off + y * sz, sz, sz);
                            }
                        }
                    }
                    Text {
                        Layout.fillWidth: true; wrapMode: Text.Wrap; horizontalAlignment: Text.AlignHCenter
                        text: "Scan with the phone's camera, then follow the three steps on the page. It holds no passwords or pairing code."
                        color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textSm
                    }
                    Text {
                        Layout.fillWidth: true; wrapMode: Text.Wrap; horizontalAlignment: Text.AlignHCenter
                        text: ph.caCard ? String(ph.caCard.url) : ""
                        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs
                        textFormat: Text.PlainText
                    }
                    ObButton {
                        Layout.alignment: Qt.AlignHCenter
                        kind: "secondary"
                        implicitHeight: 28
                        text: "Done"
                        onClicked: ph.endCa()
                    }
                }
                Text {
                    Layout.fillWidth: true; wrapMode: Text.Wrap
                    text: "Tip: turn on HTTPS Certificates in your Tailscale admin console and this computer gets an automatic, trusted Let's Encrypt certificate: nothing to install on the phone."
                    color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs
                }
            }
        }
    }

    // ---------------- phone screen & DeX control (works over USB / wireless ADB / AirPlay even when daemon is off)
    ColumnLayout {
        visible: !!ph.info.allowed && (ph.more || !ph.info.enabled)
        Layout.fillWidth: true
        spacing: Theme.space2

        ObSection {
            text: "Phone screen & DeX control"
            action: "Refresh"
            onActivated: ph.refresh()
        }
        RowLayout {
            visible: !!ph.screenInfo.active
            Layout.fillWidth: true
            spacing: Theme.space2
            ObChip {
                text: (ph.screenInfo.session && ph.screenInfo.session.mode === "dex") ? "DeX active"
                    : (ph.screenInfo.session && ph.screenInfo.session.mode === "ios") ? "AirPlay active"
                    : "Mirroring"
                selected: true
                tone: "ok"
                accessibleName: "Phone screen session: " + text
            }
            Text {
                Layout.fillWidth: true; elide: Text.ElideRight
                text: {
                    const s = ph.screenInfo.session;
                    if (!s) return "";
                    if (s.mode === "dex") return (s.resolution ? s.resolution + " virtual desktop" : "Android DeX desktop") + (s.serial ? " · " + s.serial : "");
                    if (s.mode === "ios") return "AirPlay receiver: " + (s.title || "Obuntu");
                    return "Android screen" + (s.serial ? " · " + s.serial : "");
                }
                textFormat: Text.PlainText
                color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textSm
            }
        }
        Text {
            visible: (ph.screenDevices || []).length === 0
            Layout.fillWidth: true; wrapMode: Text.Wrap
            text: "No phone detected. Plug in an Android phone with USB debugging, pair wireless ADB (obuntu-phone screen pair), or tap iOS Screen (AirPlay) and pick Obuntu in Control Center."
            color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
        }
        Repeater {
            model: ph.screenDevices || []
            delegate: RowLayout {
                required property var modelData
                Layout.fillWidth: true
                spacing: Theme.space2
                ColumnLayout {
                    Layout.fillWidth: true
                    spacing: 0
                    Text {
                        Layout.fillWidth: true; elide: Text.ElideRight
                        text: String(modelData.name || modelData.serial || "")
                        textFormat: Text.PlainText
                        color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textMd
                    }
                    Text {
                        Layout.fillWidth: true; elide: Text.ElideRight
                        text: (modelData.platform === "ios" ? "iOS" : "Android")
                              + " · " + (modelData.transport === "wireless" ? "Wireless" : "USB")
                              + " · " + (modelData.connected ? "Connected" : modelData.state === "saved" ? "Saved" : String(modelData.state || ""))
                        textFormat: Text.PlainText
                        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                    }
                }
                ObButton {
                    visible: modelData.platform === "android" && modelData.state === "saved"
                    kind: "secondary"
                    implicitHeight: 24
                    text: "Connect"
                    accessibleName: "Connect " + String(modelData.name || modelData.serial || "")
                    description: "Reconnect saved wireless ADB endpoint"
                    enabled_: !actProc.running && !!ph.screenTools.adb
                    onClicked: ph.cmd(["screen", "connect", "--host", String(modelData.serial || "")])
                }
                ObChip {
                    visible: !(modelData.platform === "android" && modelData.state === "saved")
                    text: modelData.platform === "ios" ? "AirPlay mirror"
                        : modelData.connected ? "Control + DeX"
                        : String(modelData.state || "Offline")
                    selected: !!modelData.connected
                    tone: modelData.platform === "ios" ? "accent" : modelData.connected ? "ok" : "warn"
                    accessibleName: String(modelData.name || "Phone") + ": " + text
                }
            }
        }
        Flow {
            Layout.fillWidth: true
            spacing: Theme.space2
            ObButton {
                kind: "secondary"
                implicitHeight: 28
                text: "Mirror & Control"
                description: "Mirror your Android screen with full mouse, keyboard and clipboard control (scrcpy)"
                enabled_: !actProc.running && !!ph.screenTools.scrcpy
                onClicked: ph.startScreen("start")
            }
            ObButton {
                kind: "primary"
                implicitHeight: 28
                text: "DeX Desktop"
                description: "Launch an Android desktop-sized virtual display controllable like Samsung DeX"
                enabled_: !actProc.running && !!ph.screenTools.scrcpy
                onClicked: ph.startScreen("dex")
            }
            ObButton {
                kind: "secondary"
                implicitHeight: 28
                text: "iOS Screen (AirPlay)"
                description: "Start an AirPlay receiver (uxplay) to mirror iPhone or iPad video and audio into an Obuntu window"
                enabled_: !actProc.running && !!ph.screenTools.uxplay
                onClicked: ph.startScreen("ios")
            }
            ObButton {
                visible: !!ph.screenInfo.active
                kind: "danger"
                implicitHeight: 28
                text: "Stop"
                description: "Stop the active phone screen, DeX or AirPlay session"
                enabled_: !actProc.running
                onClicked: ph.cmd(["screen", "stop"])
            }
            ObButton {
                visible: ph.missingScreenTools
                kind: "secondary"
                implicitHeight: 28
                text: "Install tools"
                description: "Install scrcpy, adb, uxplay and libimobiledevice-utils on demand (asks for your password)"
                enabled_: !actProc.running
                onClicked: ph.installScreenTools()
            }
        }
        Text {
            Layout.fillWidth: true; wrapMode: Text.Wrap
            text: "Android supports full mouse, keyboard, clipboard control and DeX virtual desktop (scrcpy). iOS mirrors screen and audio over AirPlay (uxplay); remote touch control is restricted by iOS."
            color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs
        }
    }
}
