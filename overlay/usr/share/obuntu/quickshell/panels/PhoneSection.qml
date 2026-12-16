import Quickshell
import Quickshell.Io
import QtQuick
import QtQuick.Layouts
import qs.controls
import qs.theme

// Phone companion (optional, off by default): see Obuntu's notifications and answer its approval and password
// cards from a paired phone, over Tailscale or a private network you choose. Opened from Super+Space, Connect,
// Phone companion, or `obuntu-phone open`. Behind it: obuntu-phone (status --json, on|off, interface add|remove,
// firewall allow, pair --json, pair-cancel, remove ID). Organisation policy greys the switch and says why.
// The pairing QR holds a one-time code (2 minutes): it lives only in memory here, is never logged, and is dropped
// when it expires, on Cancel, when a phone pairs, and when the panel closes.
ColumnLayout {
    id: ph
    required property var qp
    readonly property bool shown: qp.section === "phone"
    Layout.fillWidth: true
    spacing: Theme.space2

    property var info: ({ enabled: false, allowed: true, why_not: "", running: false, urls: [], interfaces: [], devices: [], pairing_seconds: 0 })
    property bool loaded: false
    property var pair: null
    property real pairEnds: 0
    property int pairLeft: 0
    property int pairDevices: 0
    property string note: ""
    property string noteKind: "ok"

    function refresh() { if (!statusProc.running) statusProc.running = true; }
    onShownChanged: {
        if (shown) { note = ""; refresh(); }
        else endPair();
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
        onExited: (code, status) => {
            if (code !== 0) ph.say("error", "That didn't work. Check obuntu-phone status.");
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
    //   qs -p shell.qml ipc call phone act state|refresh|toggle|pair|cancel|remove ARG
    IpcHandler {
        target: "phone"
        function act(op: string, arg: string): string {
            if (op === "pair") { ph.startPair(); return "ok"; }
            if (op === "cancel") { ph.endPair(); return "ok"; }
            if (op === "refresh") { statusProc.running = false; statusProc.running = true; return "ok"; }
            if (op === "toggle") { ph.cmd([ph.info.enabled ? "off" : "on"]); return "ok"; }
            if (op === "remove") { ph.cmd(["remove", arg]); return "ok"; }
            return JSON.stringify({ shown: ph.shown, enabled: !!ph.info.enabled, allowed: !!ph.info.allowed, pairing: !!ph.pair,
                                    qr: ph.pair ? ph.pair.qr.length : 0, left: ph.pairLeft, why: ph.info.why_not || "", note: ph.note,
                                    devices: (ph.info.devices || []).map(d => d.name) });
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
                  : "See Obuntu's notifications and answer its approval and password cards from your phone, over Tailscale or a private network you choose. Each phone is paired once by QR code and signs every request. Off by default."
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

        // ---------------- pairing QR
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
                Layout.fillWidth: true; wrapMode: Text.Wrap; horizontalAlignment: Text.AlignHCenter
                text: "Scan with the phone's camera. The code works once, for " + ph.pairLeft + " more seconds."
                color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textSm
            }
            Text {
                Layout.fillWidth: true; wrapMode: Text.Wrap; horizontalAlignment: Text.AlignHCenter
                text: "The phone may warn about the certificate once: that is expected, it checks this computer's identity itself."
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

        // ---------------- networks
        ObSection { text: "Where it listens" }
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
                    text: modelData.name + " · " + (modelData.kind === "tailscale" ? "Tailscale" : modelData.kind === "vpn" ? "VPN" : "local network")
                    color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textSm
                }
                ObButton {
                    visible: modelData.chosen && modelData.kind !== "tailscale"
                    kind: "secondary"
                    implicitHeight: 24
                    text: "Allow in firewall"
                    description: "Obuntu's firewall blocks incoming connections; this lets your phone reach it on " + modelData.name + " (asks for your password)"
                    onClicked: ph.cmd(["firewall", "allow", modelData.name])
                }
            }
        }

        // ---------------- phones
        ObSection { text: "Phones" }
        ObButton {
            visible: !ph.pair
            kind: "secondary"
            implicitHeight: 28
            text: "Pair a phone"
            description: "Shows a QR code to scan with the phone's camera"
            enabled_: (ph.info.urls || []).length > 0 && !pairProc.running
            onClicked: ph.startPair()
        }
        Text {
            visible: (ph.info.devices || []).length === 0
            Layout.fillWidth: true; wrapMode: Text.Wrap
            text: "No phone is paired."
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
                        text: "Paired " + String(modelData.added || "").slice(0, 10) + " · " + (modelData.last_seen ? "last seen " + String(modelData.last_seen).slice(0, 16).replace("T", " ") : "never connected")
                        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                    }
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
    }
}
