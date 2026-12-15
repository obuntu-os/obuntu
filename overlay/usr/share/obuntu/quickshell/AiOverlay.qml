import Quickshell
import Quickshell.Wayland
import Quickshell.Io
import QtQuick
import QtQuick.Layouts

// Obuntu Unified 1-Bar AI, Safe Command, Voice & Computer Control Overlay (Super+A)
// Bolts directly onto Obuntu's existing AI Hub (`Super+Ctrl+X`) & Computer HUD — 0 extra daemon RAM.
PanelWindow {
    id: aiOverlay
    required property var theme
    property var pilotState: ({ active: false, status: "idle", step: 0, max_steps: 0 })

    property bool open: false
    property bool loading: false
    property string mode: "ask" // ask | pilot | guide | cmd
    property string query: ""
    property string answer: ""
    property string proposedCmd: ""
    property string backendLabel: "local"
    property string lastResponseBackend: ""
    property string policyMode: "local"
    property string activeAskModel: "auto"
    property string activePilotModel: "auto"

    property int askGen: 0
    property int activeAskGen: 0
    property var pendingAskCmd: null
    property bool askExited: false
    property bool askOutDone: false
    property bool askErrDone: false
    property int askExitCode: 0
    property string askOutBuf: ""
    property string askErrBuf: ""

    readonly property bool pilotActive: !!(aiOverlay.pilotState && aiOverlay.pilotState.active)
    readonly property color modeAccent: {
        if (aiOverlay.mode === "guide") return aiOverlay.theme.green;
        if (aiOverlay.mode === "cmd") return aiOverlay.theme.yellow;
        return aiOverlay.theme.cyan;
    }
    readonly property string activeModelShown: (aiOverlay.mode === "pilot" || aiOverlay.mode === "guide")
        ? (aiOverlay.activePilotModel || aiOverlay.backendLabel)
        : (aiOverlay.lastResponseBackend || aiOverlay.activeAskModel || aiOverlay.backendLabel)

    onOpenChanged: {
        if (!open) {
            aiOverlay.askGen++;
            aiOverlay.pendingAskCmd = null;
            if (askProc.running) askProc.running = false;
            aiOverlay.loading = false;
        }
    }

    visible: open
    anchors {
        top: true
        bottom: true
        left: true
        right: true
    }
    color: "transparent"
    WlrLayershell.layer: WlrLayer.Overlay
    WlrLayershell.keyboardFocus: open ? WlrKeyboardFocus.Exclusive : WlrKeyboardFocus.None

    function refreshIdentity() {
        if (!statusProc.running) {
            statusProc.running = true;
        }
    }

    function launchAsk(cmd) {
        aiOverlay.activeAskGen = aiOverlay.askGen;
        aiOverlay.askExited = false;
        aiOverlay.askOutDone = false;
        aiOverlay.askErrDone = false;
        aiOverlay.askExitCode = 0;
        aiOverlay.askOutBuf = "";
        aiOverlay.askErrBuf = "";
        askProc.command = cmd;
        askProc.running = true;
    }

    function maybeFinalizeAsk() {
        if (!aiOverlay.askExited || !aiOverlay.askOutDone || !aiOverlay.askErrDone) return;
        aiOverlay.loading = false;
        const outTxt = (aiOverlay.askOutBuf || "").trim();
        const errTxt = (aiOverlay.askErrBuf || "").trim();
        if (outTxt) {
            try {
                const res = JSON.parse(outTxt);
                const resolvedBackend = res.backend ? String(res.backend) : "";
                if (resolvedBackend) {
                    aiOverlay.lastResponseBackend = resolvedBackend;
                    aiOverlay.backendLabel = resolvedBackend;
                }
                aiOverlay.answer = res.response || "";
                aiOverlay.proposedCmd = res.command || "";
                return;
            } catch (e) {
                aiOverlay.answer = outTxt;
                return;
            }
        }
        aiOverlay.answer = errTxt || ("No response from AI (exit " + aiOverlay.askExitCode + ").");
    }

    function setMode(nextMode) {
        aiOverlay.mode = nextMode;
        aiOverlay.proposedCmd = "";
        const stripped = promptInput.text.replace(/^(?:@@|@|!|\?)\s*/, "");
        if (promptInput.text !== stripped) {
            promptInput.text = stripped;
        }
        promptInput.forceActiveFocus();
    }

    function openWithQuery(initial) {
        const raw = initial || "";
        const q = raw.trim();
        aiOverlay.answer = "";
        aiOverlay.proposedCmd = "";
        aiOverlay.lastResponseBackend = "";
        aiOverlay.loading = false;
        aiOverlay.query = q;
        let stripped = raw;
        if (q.startsWith("@@")) {
            aiOverlay.mode = "guide";
            stripped = raw.replace(/^\s*@@\s*/, "");
        } else if (q.startsWith("@")) {
            aiOverlay.mode = "pilot";
            stripped = raw.replace(/^\s*@\s*/, "");
        } else if (q.startsWith("!")) {
            aiOverlay.mode = "cmd";
            stripped = raw.replace(/^\s*!\s*/, "");
        } else {
            aiOverlay.mode = "ask";
            stripped = raw.replace(/^\s*\?\s*/, "");
        }
        const autoDispatchPilot = (aiOverlay.mode === "pilot" || aiOverlay.mode === "guide") && stripped.trim().length > 0;
        aiOverlay.open = true;
        if (!autoDispatchPilot) {
            aiOverlay.refreshIdentity();
        }
        promptInput.text = stripped;
        promptInput.forceActiveFocus();
        if (stripped.trim().length > 0) {
            submitQuery();
        }
    }

    function submitQuery() {
        let raw = promptInput.text.trim();
        if (!raw) return;

        let activeMode = aiOverlay.mode;
        if (raw.startsWith("@@")) {
            activeMode = "guide";
            raw = raw.slice(2).trim();
        } else if (raw.startsWith("@")) {
            activeMode = "pilot";
            raw = raw.slice(1).trim();
        } else if (raw.startsWith("!")) {
            activeMode = "cmd";
            raw = raw.slice(1).trim();
        } else if (raw.startsWith("?")) {
            activeMode = "ask";
            raw = raw.slice(1).trim();
        }
        if (!raw) return;
        aiOverlay.mode = activeMode;
        aiOverlay.query = raw;

        if (activeMode === "pilot" || activeMode === "guide") {
            const subcmd = activeMode === "guide" ? "guide" : "run";
            aiOverlay.open = false;
            Quickshell.execDetached(["obuntu-computer", subcmd, "--", raw]);
            return;
        }

        const cmd = activeMode === "cmd"
            ? ["obuntu-ai", "ask", "--cmd", "--json", "--", raw]
            : ["obuntu-ai", "ask", "--json", "--", raw];

        aiOverlay.askGen++;
        aiOverlay.loading = true;
        aiOverlay.answer = "Thinking (PII redacted)...";
        aiOverlay.proposedCmd = "";
        aiOverlay.lastResponseBackend = "";
        if (askProc.running) {
            aiOverlay.pendingAskCmd = cmd;
            askProc.running = false;
        } else {
            aiOverlay.pendingAskCmd = null;
            aiOverlay.launchAsk(cmd);
        }
    }

    function runProposed() {
        if (!aiOverlay.proposedCmd) return;
        const c = aiOverlay.proposedCmd;
        aiOverlay.open = false;
        Quickshell.execDetached([
            "footclient", "--app-id=obuntu-float", "--title=Obuntu AI Command",
            "--", "bash", "-lc", "printf '$ %s\\n\\n' \"$1\"; eval \"$1\"; echo; read -rp 'Press Enter...'", "_", c
        ]);
    }

    function copyResult() {
        const txt = aiOverlay.proposedCmd || aiOverlay.answer;
        if (!txt) return;
        Quickshell.execDetached(["wl-copy", "--", txt]);
    }

    function openHub() {
        aiOverlay.open = false;
        Quickshell.execDetached(["obuntu-ai", "panel"]);
    }

    function startVoice() {
        aiOverlay.open = false;
        Quickshell.execDetached(["obuntu-computer", "voice"]);
    }

    FileView {
        id: aiTrigger
        path: "/tmp/obuntu-qs-ai.trigger"
        watchChanges: true
        onFileChanged: reload()
        onLoaded: {
            try {
                const msg = JSON.parse(text());
                if (msg && msg.ts && Math.abs((Date.now() / 1000) - msg.ts) > 5) return;
                if (aiOverlay.open && (!msg.query || msg.query.length === 0)) {
                    aiOverlay.open = false;
                } else {
                    aiOverlay.openWithQuery(msg.query || "");
                }
            } catch (e) {}
        }
    }

    Process {
        id: statusProc
        command: ["obuntu-ai", "status", "--json"]
        stdout: StdioCollector {
            onStreamFinished: {
                try {
                    const s = JSON.parse(this.text.trim());
                    if (!s) return;
                    if (s.mode) aiOverlay.policyMode = String(s.mode);
                    aiOverlay.activeAskModel = s.active_model ? String(s.active_model) : "offline";
                    aiOverlay.backendLabel = aiOverlay.activeAskModel;
                    aiOverlay.activePilotModel = s.computer_model ? String(s.computer_model) : "none";
                } catch (e) {}
            }
        }
    }

    Process {
        id: askProc
        stdout: StdioCollector {
            id: askOut
            onStreamFinished: {
                if (aiOverlay.activeAskGen !== aiOverlay.askGen) return;
                aiOverlay.askOutBuf = this.text || "";
                aiOverlay.askOutDone = true;
                aiOverlay.maybeFinalizeAsk();
            }
        }
        stderr: StdioCollector {
            id: askErr
            onStreamFinished: {
                if (aiOverlay.activeAskGen !== aiOverlay.askGen) return;
                aiOverlay.askErrBuf = this.text || "";
                aiOverlay.askErrDone = true;
                aiOverlay.maybeFinalizeAsk();
            }
        }
        onExited: (code, status) => {
            if (aiOverlay.pendingAskCmd) {
                const nextCmd = aiOverlay.pendingAskCmd;
                aiOverlay.pendingAskCmd = null;
                aiOverlay.launchAsk(nextCmd);
                return;
            }
            if (aiOverlay.activeAskGen !== aiOverlay.askGen) return;
            aiOverlay.askExitCode = code;
            aiOverlay.askExited = true;
            aiOverlay.maybeFinalizeAsk();
        }
    }

    // Backdrop click closes overlay
    MouseArea {
        anchors.fill: parent
        onClicked: aiOverlay.open = false
    }

    Rectangle {
        id: card
        width: Math.min(640, Math.max(300, parent.width - 40))
        height: aiOverlay.answer.length > 0
            ? Math.max(108, Math.min(parent.height - 80, Math.min(480, 152 + answerText.implicitHeight + (aiOverlay.proposedCmd ? 26 : 0))))
            : 108
        anchors.centerIn: parent
        radius: 2
        color: aiOverlay.theme.bg
        border.color: aiOverlay.modeAccent
        border.width: 1

        MouseArea { anchors.fill: parent }

        ColumnLayout {
            anchors.fill: parent
            anchors.margins: 12
            spacing: 8

            // Mode strip (clickable pills + instant Hub & Stop controls)
            RowLayout {
                Layout.fillWidth: true
                spacing: 6

                Repeater {
                    model: [
                        { id: "ask",   label: "✦ Ask" },
                        { id: "pilot", label: "@ Pilot" },
                        { id: "guide", label: "◈ Guide" },
                        { id: "cmd",   label: "! Cmd" }
                    ]
                    delegate: Rectangle {
                        required property var modelData
                        readonly property bool selected: aiOverlay.mode === modelData.id
                        radius: 2
                        color: selected ? aiOverlay.theme.surface : "transparent"
                        border.color: selected ? aiOverlay.modeAccent : aiOverlay.theme.border
                        border.width: 1
                        implicitWidth: mpTxt.implicitWidth + 12
                        implicitHeight: 20

                        Text {
                            id: mpTxt
                            anchors.centerIn: parent
                            text: modelData.label
                            color: selected ? aiOverlay.modeAccent : aiOverlay.theme.muted
                            font.family: "JetBrains Mono"
                            font.pixelSize: 10
                            font.bold: selected
                        }
                        MouseArea {
                            anchors.fill: parent
                            cursorShape: Qt.PointingHandCursor
                            onClicked: aiOverlay.setMode(modelData.id)
                        }
                    }
                }

                Item { Layout.fillWidth: true }

                Text {
                    visible: aiOverlay.pilotActive
                    text: "[⏹ Stop]"
                    color: aiOverlay.theme.red
                    font.family: "JetBrains Mono"
                    font.pixelSize: 10
                    font.bold: true
                    MouseArea {
                        anchors.fill: parent
                        cursorShape: Qt.PointingHandCursor
                        onClicked: Quickshell.execDetached(["obuntu-computer-esc", "--stop"])
                    }
                }

                Text {
                    text: "⚙ Hub"
                    color: hubBtnMa.containsMouse ? aiOverlay.theme.cyan : aiOverlay.theme.muted
                    font.family: "JetBrains Mono"
                    font.pixelSize: 10
                    MouseArea {
                        id: hubBtnMa
                        anchors.fill: parent
                        hoverEnabled: true
                        cursorShape: Qt.PointingHandCursor
                        onClicked: aiOverlay.openHub()
                    }
                }
            }

            // Input bar with morphing Mic / Send button
            RowLayout {
                Layout.fillWidth: true
                spacing: 8

                Text {
                    text: aiOverlay.loading ? "◌" : (aiOverlay.mode === "guide" ? "◈" : (aiOverlay.mode === "pilot" ? "@" : (aiOverlay.mode === "cmd" ? "!" : "✦")))
                    color: aiOverlay.modeAccent
                    font.family: "JetBrains Mono"
                    font.pixelSize: 15
                    font.bold: true
                }

                TextInput {
                    id: promptInput
                    Layout.fillWidth: true
                    focus: aiOverlay.open
                    color: aiOverlay.theme.fg
                    font.family: "JetBrains Mono"
                    font.pixelSize: 13
                    clip: true
                    onTextChanged: {
                        const t = text;
                        if (t.startsWith("@@ ")) {
                            aiOverlay.mode = "guide";
                            aiOverlay.proposedCmd = "";
                            text = t.slice(3);
                        } else if (t.startsWith("@ ")) {
                            aiOverlay.mode = "pilot";
                            aiOverlay.proposedCmd = "";
                            text = t.slice(2);
                        } else if (t.startsWith("! ")) {
                            aiOverlay.mode = "cmd";
                            aiOverlay.proposedCmd = "";
                            text = t.slice(2);
                        } else if (t.startsWith("? ")) {
                            aiOverlay.mode = "ask";
                            aiOverlay.proposedCmd = "";
                            text = t.slice(2);
                        }
                    }
                    function handleSubmitKey() {
                        if (aiOverlay.mode === "cmd" && aiOverlay.proposedCmd && !aiOverlay.loading && text.trim() === aiOverlay.query) {
                            aiOverlay.runProposed();
                        } else if (text.trim().length > 0) {
                            aiOverlay.submitQuery();
                        }
                    }
                    Keys.onEscapePressed: aiOverlay.open = false
                    Keys.onReturnPressed: handleSubmitKey()
                    Keys.onEnterPressed: handleSubmitKey()

                    Text {
                        anchors.fill: parent
                        verticalAlignment: Text.AlignVCenter
                        text: {
                            if (aiOverlay.mode === "pilot") return "Control desktop... (scroll down · open brave · point to mute)";
                            if (aiOverlay.mode === "guide") return "Visual guide (highlights only, never clicks)...";
                            if (aiOverlay.mode === "cmd") return "Safe shell command (confirms before running)...";
                            return "Ask AI...  (or click 🎙 for local Voice Pilot)";
                        }
                        color: aiOverlay.theme.muted
                        font.family: "JetBrains Mono"
                        font.pixelSize: 12
                        elide: Text.ElideRight
                        visible: promptInput.text.length === 0
                    }
                }

                // Morphing primary button: Mic when empty -> Send arrow when typing
                Rectangle {
                    readonly property bool hasText: promptInput.text.trim().length > 0
                    radius: 2
                    color: actBtnMa.containsMouse ? aiOverlay.theme.surface : "transparent"
                    border.color: hasText ? aiOverlay.modeAccent : aiOverlay.theme.border
                    border.width: 1
                    implicitWidth: 28
                    implicitHeight: 24

                    Text {
                        anchors.centerIn: parent
                        text: parent.hasText ? "↑" : "🎙"
                        color: parent.hasText ? aiOverlay.modeAccent : (actBtnMa.containsMouse ? aiOverlay.theme.cyan : aiOverlay.theme.muted)
                        font.family: "JetBrains Mono"
                        font.pixelSize: parent.hasText ? 13 : 12
                        font.bold: true
                    }
                    MouseArea {
                        id: actBtnMa
                        anchors.fill: parent
                        hoverEnabled: true
                        cursorShape: Qt.PointingHandCursor
                        onClicked: {
                            if (promptInput.text.trim().length > 0) aiOverlay.submitQuery();
                            else aiOverlay.startVoice();
                        }
                    }
                }
            }

            Rectangle {
                Layout.fillWidth: true
                height: 1
                color: aiOverlay.theme.border
                visible: aiOverlay.answer.length > 0
            }

            // Response body
            Flickable {
                Layout.fillWidth: true
                Layout.fillHeight: true
                visible: aiOverlay.answer.length > 0
                contentHeight: answerText.implicitHeight
                clip: true

                Text {
                    id: answerText
                    width: parent.width
                    text: aiOverlay.answer
                    color: aiOverlay.theme.fg
                    font.family: "JetBrains Mono"
                    font.pixelSize: 12
                    wrapMode: Text.Wrap
                }
            }

            // Compact bottom identity & action strip (always visible — click model badge to switch in AI Hub)
            RowLayout {
                Layout.fillWidth: true
                spacing: 10

                Text {
                    text: "● " + aiOverlay.activeModelShown + " · " + aiOverlay.policyMode.toUpperCase()
                    color: idMa.containsMouse ? aiOverlay.theme.cyan : (aiOverlay.policyMode === "local" ? aiOverlay.theme.green : aiOverlay.theme.yellow)
                    font.family: "JetBrains Mono"
                    font.pixelSize: 10
                    elide: Text.ElideRight
                    Layout.maximumWidth: 260
                    MouseArea {
                        id: idMa
                        anchors.fill: parent
                        hoverEnabled: true
                        cursorShape: Qt.PointingHandCursor
                        onClicked: aiOverlay.openHub()
                    }
                }

                Text {
                    visible: aiOverlay.proposedCmd.length > 0 && !aiOverlay.loading
                    text: "[Run in Foot]"
                    color: aiOverlay.theme.green
                    font.family: "JetBrains Mono"
                    font.pixelSize: 11
                    font.bold: true
                    MouseArea {
                        anchors.fill: parent
                        cursorShape: Qt.PointingHandCursor
                        onClicked: aiOverlay.runProposed()
                    }
                }

                Text {
                    visible: aiOverlay.answer.length > 0 && !aiOverlay.loading
                    text: "[Copy]"
                    color: aiOverlay.theme.cyan
                    font.family: "JetBrains Mono"
                    font.pixelSize: 11
                    MouseArea {
                        anchors.fill: parent
                        cursorShape: Qt.PointingHandCursor
                        onClicked: aiOverlay.copyResult()
                    }
                }

                Item { Layout.fillWidth: true }

                Text {
                    text: "Esc to close"
                    color: aiOverlay.theme.muted
                    font.family: "JetBrains Mono"
                    font.pixelSize: 10
                }
            }
        }
    }
}
