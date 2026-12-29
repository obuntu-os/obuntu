import Quickshell
import Quickshell.Wayland
import Quickshell.Io
import Quickshell.Services.Polkit
import QtQuick
import QtQuick.Layouts
import qs.controls
import qs.theme

// Obuntu's own root / permission password prompt: the shell is the session's polkit
// authentication agent (Quickshell.Services.Polkit), so pkexec, updates, Secure Boot,
// printers, VPN and every other "needs your password" request shows this card in
// Obuntu's look instead of hyprpolkitagent's window.
//
// Privacy: the password lives only in the text box of this process. It goes straight to
// polkit's own helper through the agent (flow.submit) and the box is cleared at once;
// it is never written to a file, a log or an IPC reply.
//
// Hand-over:
//  * ~/.local/state/obuntu/polkit-desk-off exists -> another Obuntu agent (the phone
//    companion's obuntu-polkit-agent) is the agent: this one unregisters until it is gone.
//  * hyprpolkitagent is only a fallback for when the shell is not running
//    (hyprpolkitagent.service has an ExecCondition: obuntu-polkit-desk fallback-needed).
//    If it got there first, this agent asks it to stop and registers again.
//  * ~/.local/state/obuntu/polkit-shell.pid holds the shell's PID while this agent is
//    registered; obuntu-polkit-desk reads it.
PanelWindow {
    id: pp

    readonly property string stateDir: Quickshell.env("HOME") + "/.local/state/obuntu"
    property bool deskOff: false
    property bool deskChecked: false            // the hand-over file was looked at once: never register before that
    property int tries: 0                       // registration attempts since the agent was (re)loaded
    property string retryNote: ""

    // The offscreen tests never register a real agent: they drive a stand-in request (IPC polkit demo)
    readonly property bool testMode: Quickshell.env("OBUNTU_QML_SMOKE") === "1"
    property var testFlow: null
    property int testSubmits: 0
    property int testLastLength: -1
    readonly property var agent: agentLoader.item
    readonly property var flow: testFlow ? testFlow : (agent ? agent.flow : null)
    readonly property bool registered: !!(agent && agent.isRegistered)
    readonly property bool open: testFlow !== null || !!(agent && agent.isActive && flow)
    readonly property bool asking: !!(open && flow && flow.isResponseRequired)
    readonly property var identities: flow && flow.identities ? flow.identities : []

    // While it is up every other shell layer steps aside (FocusGuard.authOpen)
    onOpenChanged: {
        FocusGuard.shellAuth = open;
        if (open) { field.text = ""; pp.grabKeys(); }
    }
    Component.onDestruction: FocusGuard.shellAuth = false

    visible: open
    anchors { top: true; bottom: true; left: true; right: true }
    color: "transparent"
    exclusionMode: ExclusionMode.Ignore
    WlrLayershell.layer: WlrLayer.Overlay
    WlrLayershell.namespace: "obuntu-polkit"
    WlrLayershell.keyboardFocus: (open && !FocusGuard.keysBlocked) ? WlrKeyboardFocus.Exclusive : WlrKeyboardFocus.None

    // ---- the agent, loaded unless another Obuntu agent has taken over
    FileView {
        path: pp.stateDir + "/polkit-desk-off"
        printErrors: false
        watchChanges: true
        onFileChanged: reload()
        onLoaded: { pp.deskOff = true; pp.deskChecked = true; }
        onLoadFailed: { pp.deskOff = false; pp.deskChecked = true; }
    }
    Timer {                                     // FileView does not report a deleted file on every kernel: look again
        interval: 5000; repeat: true; running: pp.deskOff
        onTriggered: probe.running = true
    }
    Process {
        id: probe
        command: ["test", "-e", pp.stateDir + "/polkit-desk-off"]
        onExited: code => pp.deskOff = code === 0
    }
    onDeskOffChanged: tries = 0

    Loader {
        id: agentLoader
        active: pp.deskChecked && !pp.deskOff && !pp.testMode
        sourceComponent: Component {
            PolkitAgent {
                onIsRegisteredChanged: pp.publish()
                onFlowChanged: pp.retryNote = ""
            }
        }
        onLoaded: regCheck.restart()
        onActiveChanged: pp.publish()
    }
    // Not registered a moment after loading: hyprpolkitagent (or another agent) holds the session.
    // Ask the fallback to stop and try again, a few times; then leave the fallback in charge.
    Timer {
        id: regCheck
        interval: 1500
        onTriggered: {
            if (pp.registered || pp.deskOff || pp.tries >= 4) return;
            pp.tries += 1;
            releaser.running = true;
        }
    }
    Process {
        id: releaser
        command: ["systemctl", "--user", "stop", "hyprpolkitagent.service"]
        onExited: { agentLoader.active = false; Qt.callLater(() => { agentLoader.active = pp.deskChecked && !pp.deskOff && !pp.testMode; }); }
    }
    function publish() {
        pidWriter.command = pp.registered
            ? ["sh", "-c", "mkdir -p \"$1\" && printf '%s\\n' \"$PPID\" > \"$1/polkit-shell.pid.tmp\" && mv -f \"$1/polkit-shell.pid.tmp\" \"$1/polkit-shell.pid\"", "sh", pp.stateDir]
            : ["rm", "-f", pp.stateDir + "/polkit-shell.pid"];
        pidWriter.running = true;
    }
    Process { id: pidWriter }

    // ---- answering
    function submit() {
        if (!pp.asking || field.text === "") return;      // Enter on an empty box is not an attempt
        const t = field.text;
        field.text = "";                         // gone from the box before polkit even answers
        pp.flow.submit(t);
    }
    function cancel() {
        if (pp.flow) pp.flow.cancelAuthenticationRequest();
        field.text = "";
    }
    Connections {
        target: pp.flow
        ignoreUnknownSignals: true
        function onAuthenticationFailed() { pp.retryNote = "That password didn't work. Try again."; field.text = ""; pp.grabKeys(); }
        function onAuthenticationSucceeded() { pp.retryNote = ""; field.text = ""; }
        function onAuthenticationRequestCancelled() { pp.retryNote = ""; field.text = ""; }
    }

    function grabKeys() {
        Qt.callLater(() => { if (pp.open) field.input.forceActiveFocus(); });
        grabRetry.restart();
    }
    Timer {
        id: grabRetry
        interval: 150; repeat: true
        property int n: 0
        onRunningChanged: if (running) n = 0
        onTriggered: { if (!pp.open || ++n > 5) { stop(); return; } if (!field.input.activeFocus) field.input.forceActiveFocus(); }
    }

    // A friendly line for the action (polkit's own message stays underneath)
    function plainAction(id) {
        if (!id) return "";
        if (id.indexOf("packagekit") >= 0 || id.indexOf("apt") >= 0) return "Install or update software";
        if (id.indexOf("NetworkManager") >= 0) return "Change network settings";
        if (id.indexOf("login1") >= 0) return "Change power or session settings";
        if (id.indexOf("systemd1") >= 0) return "Manage a system service";
        if (id.indexOf("udisks2") >= 0) return "Manage a drive";
        if (id.indexOf("cups") >= 0 || id.indexOf("printer") >= 0) return "Manage printers";
        if (id.indexOf("fwupd") >= 0) return "Update firmware";
        if (id.indexOf("obuntu") >= 0) return "Change an Obuntu system setting";
        if (id.indexOf("pkexec") >= 0) return "Run a program as administrator";
        return "Make a system change";
    }
    function identityName(i) { return i ? (i.displayName || ("User " + i.userId)) : ""; }

    // test + diagnostics readout (no secrets): open|asking|registered|deskOff|action
    function stateText() {
        return [open ? "open" : "closed", asking ? "asking" : "waiting", registered ? "registered" : "unregistered",
                deskOff ? "desk-off" : "desk-on", flow ? String(flow.actionId) : ""].join("|");
    }
    IpcHandler {
        target: "polkit"
        function state(): string { return pp.stateText(); }
        function cancel(): void { pp.cancel(); }
        // tests only (OBUNTU_QML_SMOKE=1): a stand-in request, typing, submitting, and what was submitted
        function demo(actionId: string, identities: int): void {
            if (!pp.testMode) return;
            const ids = [];
            for (let i = 0; i < Math.max(1, identities); i++) ids.push({ displayName: i === 0 ? "Alex Admin" : "Sam Admin", userId: 1000 + i });
            pp.testSubmits = 0; pp.testLastLength = -1;
            pp.testFlow = testFlowC.createObject(pp, { actionId: actionId, identities: ids, selectedIdentity: ids[0] });
        }
        function type(text: string): void { if (pp.testMode) field.text = text; }
        function press(): void { if (pp.testMode) pp.submit(); }
        function submitted(): string { return pp.testSubmits + "|" + pp.testLastLength + "|" + field.text.length + "|" + (pp.retryNote !== "" ? "retry" : "-"); }
    }
    Component {
        id: testFlowC
        QtObject {
            signal authenticationSucceeded()
            signal authenticationFailed()
            signal authenticationRequestCancelled()
            property string actionId: ""
            property string message: "Authentication is required to install software updates."
            property string inputPrompt: "Password: "
            property bool responseVisible: false
            property bool isResponseRequired: true
            property string supplementaryMessage: ""
            property bool supplementaryIsError: false
            property var identities: []
            property var selectedIdentity: null
            function submit(t) {
                pp.testSubmits += 1; pp.testLastLength = t.length;
                if (t === "correct horse") { authenticationSucceeded(); pp.testFlow = null; }
                else authenticationFailed();
            }
            function cancelAuthenticationRequest() { authenticationRequestCancelled(); pp.testFlow = null; }
        }
    }

    Rectangle {
        anchors.fill: parent
        color: Theme.scrim
        MouseArea { anchors.fill: parent; onClicked: {} }     // an outside click never answers or dismisses
    }

    Rectangle {
        id: card
        anchors.centerIn: parent
        width: Math.min(460, parent.width - 40)
        height: body.implicitHeight + 2 * Theme.space5
        radius: Theme.panelRadius(Theme.radiusLg)
        color: Theme.panelBg
        border.width: 1
        border.color: Theme.panelBorder
        GlassRim { shadow: true }
        MouseArea { anchors.fill: parent }
        Accessible.role: Accessible.Dialog
        Accessible.name: "Password needed"
        Accessible.description: pp.flow ? String(pp.flow.message) : ""
        Keys.onEscapePressed: pp.cancel()

        ColumnLayout {
            id: body
            anchors.fill: parent
            anchors.margins: Theme.space5
            spacing: Theme.space3

            RowLayout {
                Layout.fillWidth: true
                spacing: Theme.space3
                Rectangle {
                    width: 40; height: 40; radius: Theme.radius
                    color: Theme.alpha(Theme.c.accent, 0.16)
                    Text { anchors.centerIn: parent; text: "󰌾"; color: Theme.c.accent; font.family: Theme.mono; font.pixelSize: Theme.iconLg }
                }
                ColumnLayout {
                    Layout.fillWidth: true
                    spacing: 2
                    Text {
                        Layout.fillWidth: true
                        text: pp.plainAction(pp.flow ? String(pp.flow.actionId) : "")
                        color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textLg + 1; font.weight: Font.DemiBold
                        elide: Text.ElideRight; textFormat: Text.PlainText
                        Accessible.role: Accessible.Heading
                        Accessible.name: text
                    }
                    Text {
                        Layout.fillWidth: true
                        text: "Your password is needed to allow this."
                        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                    }
                }
            }

            Text {
                Layout.fillWidth: true
                text: pp.flow ? String(pp.flow.message) : ""
                visible: text !== ""
                wrapMode: Text.Wrap; textFormat: Text.PlainText
                color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.text
            }

            // Several admins can approve: pick whose password
            Flow {
                Layout.fillWidth: true
                spacing: Theme.space2
                visible: pp.identities.length > 1
                Repeater {
                    model: pp.identities
                    delegate: ObChip {
                        required property var modelData
                        clickable: true
                        selected: pp.flow && pp.flow.selectedIdentity === modelData
                        tone: "accent"
                        text: pp.identityName(modelData)
                        accessibleName: "Use the password of " + text
                        onClicked: if (pp.flow) pp.flow.selectedIdentity = modelData
                    }
                }
            }
            Text {
                Layout.fillWidth: true
                visible: pp.identities.length === 1
                text: "As " + pp.identityName(pp.identities[0])
                color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                textFormat: Text.PlainText; elide: Text.ElideRight
            }

            ObField {
                id: field
                Layout.fillWidth: true
                password: !(pp.flow && pp.flow.responseVisible)
                icon: "󰌋"
                placeholder: pp.flow && pp.flow.inputPrompt ? String(pp.flow.inputPrompt).replace(/:\s*$/, "") : "Password"
                accessibleName: placeholder
                enabled: pp.asking
                input.Keys.onReturnPressed: pp.submit()
                input.Keys.onEnterPressed: pp.submit()
                input.Keys.onEscapePressed: pp.cancel()
            }

            Text {
                Layout.fillWidth: true
                readonly property bool err: pp.retryNote !== "" || !!(pp.flow && pp.flow.supplementaryIsError)
                text: pp.retryNote !== "" ? pp.retryNote : (pp.flow && pp.flow.supplementaryMessage ? String(pp.flow.supplementaryMessage) : "")
                visible: text !== ""
                wrapMode: Text.Wrap; textFormat: Text.PlainText
                color: err ? Theme.redText : Theme.c.muted
                font.family: Theme.font; font.pixelSize: Theme.textSm
                Accessible.role: Accessible.AlertMessage
                Accessible.name: text
            }

            Text {
                Layout.fillWidth: true
                text: pp.flow ? String(pp.flow.actionId) : ""
                visible: text !== ""
                color: Theme.c.muted; font.family: Theme.mono; font.pixelSize: Theme.textSm - 1
                elide: Text.ElideMiddle; textFormat: Text.PlainText
                Accessible.name: "Action " + text
            }

            RowLayout {
                Layout.fillWidth: true
                spacing: Theme.space2
                Item { Layout.fillWidth: true }
                ObButton { text: "Cancel"; kind: "ghost"; onClicked: pp.cancel() }
                ObButton {
                    text: pp.asking ? "Allow" : "Checking…"
                    kind: "primary"
                    enabled_: pp.asking && field.text !== ""
                    accessibleName: "Allow with this password"
                    onClicked: pp.submit()
                }
            }
        }
    }
}
