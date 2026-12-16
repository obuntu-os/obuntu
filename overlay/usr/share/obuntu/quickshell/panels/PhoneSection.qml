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
                          allow_while_locked: true, locked_allowed: true, locked_why: "" })
    property var caCard: null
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
    //   qs -p shell.qml ipc call phone act state|refresh|toggle|pair|cancel|remove ARG
    IpcHandler {
        target: "phone"
        function act(op: string, arg: string): string {
            if (op === "pair") { ph.startPair(); return "ok"; }
            if (op === "cancel") { ph.endPair(); return "ok"; }
            if (op === "refresh") { statusProc.running = false; statusProc.running = true; return "ok"; }
            if (op === "toggle") { ph.cmd([ph.info.enabled ? "off" : "on"]); return "ok"; }
            if (op === "ca") { ph.startCa(); return "ok"; }
            if (op === "closeca") { ph.endCa(); return "ok"; }
            if (op === "polkit") { ph.cmd(["polkit", ph.info.polkit_enabled ? "off" : "on"]); return "ok"; }
            if (op === "locked") { ph.cmd(["locked", ph.info.allow_while_locked ? "off" : "on"]); return "ok"; }
            if (op === "remove") { ph.cmd(["remove", arg]); return "ok"; }
            return JSON.stringify({ shown: ph.shown, enabled: !!ph.info.enabled, allowed: !!ph.info.allowed, pairing: !!ph.pair,
                                    qr: ph.pair ? ph.pair.qr.length : 0, left: ph.pairLeft, why: ph.info.why_not || "", note: ph.note,
                                    devices: (ph.info.devices || []).map(d => d.name), tls: ph.info.tls_mode || "", ca: !!ph.caCard,
                                    caqr: ph.caCard ? ph.caCard.qr.length : 0, polkit: !!ph.info.polkit_enabled, polkitAllowed: !!ph.info.polkit_allowed,
                                    whileLocked: !!ph.info.allow_while_locked, lockedAllowed: !!ph.info.locked_allowed, user: ph.info.pair_user || "",
                                    polkitWhy: ph.info.polkit_allowed ? "" : (ph.info.polkit_why || "") });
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
                text: "The phone will also ask for the login password of " + (ph.info.pair_user ? "\"" + ph.info.pair_user + "\"" : "your account") + " on this computer: the code alone does not pair it."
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

        // ---------------- prompts on the phone
        ObSection { text: "Passwords and permissions on the phone" }
        RowLayout {
            Layout.fillWidth: true
            spacing: 10
            ObToggle {
                label: "Root & permission prompts on phone"
                enabled: !!ph.info.polkit_allowed && (ph.info.devices || []).length > 0 && !actProc.running
                checked: !!ph.info.polkit_enabled
                onToggled: ph.cmd(["polkit", checked ? "off" : "on"])
            }
            Text {
                Layout.fillWidth: true; wrapMode: Text.Wrap
                text: !ph.info.polkit_allowed ? String(ph.info.polkit_why)
                      : (ph.info.devices || []).length === 0 ? "Pair a phone first."
                      : "Administrator password prompts (system settings, updates, pkexec, sudo from a panel) and new USB devices also appear on your phone. Answer at the computer or on the phone: the first answer wins."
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
                      : "The screen stays locked and nothing is typed into it; you approve or authenticate on your phone and background work carries on."
                color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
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
                              + (modelData.allow_polkit ? " · password prompts on" : "")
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
