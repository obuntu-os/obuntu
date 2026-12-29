import Quickshell
import Quickshell.Wayland
import Quickshell.Io
import Quickshell.Hyprland
import QtQuick
import QtQuick.Layouts
import qs.controls
import qs.theme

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

    // "Ask AI" about a problem (obuntu-ai explain): the card shows exactly what would be shared
    // and where it goes; nothing is sent before Send. explainPv = the card's data (JSON), null = none.
    property var explainPv: null
    property bool explainExpanded: false
    property bool explainEditing: false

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
            aiOverlay.explainCancel();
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
    WlrLayershell.keyboardFocus: dismiss.held ? WlrKeyboardFocus.OnDemand : WlrKeyboardFocus.None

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
                aiOverlay.answer = res.response || res.error || "";
                aiOverlay.proposedCmd = res.command || "";
                if (/^[0-9a-f]{12}$/.test(res.fix || "")) fixFlow.reset(res.fix);
                return;
            } catch (e) {
                aiOverlay.answer = outTxt;
                return;
            }
        }
        aiOverlay.answer = errTxt || ("No response from AI (exit " + aiOverlay.askExitCode + ").");
    }

    function openExplain(id) {
        if (!/^[0-9a-f]{12}$/.test(id || "")) return;
        explainProc.packId = id;
        explainProc.command = ["obuntu-ai", "explain", "--preview", id, "--json"];
        explainProc.running = true;
    }

    function explainCancel() {
        const pv = aiOverlay.explainPv;
        aiOverlay.explainPv = null;
        aiOverlay.explainExpanded = false;
        aiOverlay.explainEditing = false;
        if (pv && pv.id) Quickshell.execDetached(["obuntu-ai", "explain", "--cancel", pv.id]);
    }

    // Send: only now does anything leave this card. An edited text goes as it is (obuntu-ai redacts it again).
    function explainSend() {
        const pv = aiOverlay.explainPv;
        if (!pv || !pv.route || !pv.route.ok) return;
        const cmd = ["obuntu-ai", "explain", "--send", pv.id, "--json"].concat(aiOverlay.explainEditing ? ["--text", explainEditor.text] : []);
        aiOverlay.explainPv = null;
        aiOverlay.explainExpanded = false;
        aiOverlay.explainEditing = false;
        fixFlow.reset("");
        aiOverlay.mode = "ask";
        promptInput.text = "";
        aiOverlay.query = pv.title || "";
        aiOverlay.askGen++;
        aiOverlay.loading = true;
        aiOverlay.answer = "Thinking (PII redacted)...";
        aiOverlay.proposedCmd = "";
        aiOverlay.lastResponseBackend = "";
        if (askProc.running) { aiOverlay.pendingAskCmd = cmd; askProc.running = false; }
        else { aiOverlay.pendingAskCmd = null; aiOverlay.launchAsk(cmd); }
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

    // A fix that was started earlier (from its notification)
    function openFix(id) {
        if (!/^[0-9a-f]{12}$/.test(id || "")) return;
        aiOverlay.openWithQuery("");
        aiOverlay.answer = "**Let AI fix it**";
        fixFlow.follow(id);
    }

    function openWithQuery(initial) {
        aiOverlay.explainCancel();
        fixFlow.reset("");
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
            "obuntu-launch", "terminal", "--float", "--title", "Obuntu AI Command",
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
        printErrors: false   // optional file: a missing one is normal, not log spam
        watchChanges: true
        onFileChanged: reload()
        onLoaded: {
            try {
                const msg = JSON.parse(text());
                if (msg && msg.ts && Math.abs((Date.now() / 1000) - msg.ts) > 5) return;
                if (msg && msg.explain) { aiOverlay.openExplain(String(msg.explain)); return; }
                if (aiOverlay.open && (!msg.query || msg.query.length === 0)) {
                    aiOverlay.open = false;
                } else {
                    aiOverlay.openWithQuery(msg.query || "");
                }
            } catch (e) {}
        }
    }

    Process {
        id: explainProc
        property string packId: ""
        stdout: StdioCollector {
            onStreamFinished: {
                try {
                    const pv = JSON.parse(this.text.trim());
                    if (!pv || !pv.id || pv.id !== explainProc.packId) return;
                    aiOverlay.openWithQuery("");          // reset the card, then show the preview over it
                    aiOverlay.explainPv = pv;
                    aiOverlay.explainExpanded = false;
                    aiOverlay.explainEditing = false;
                    explainSendBtn.forceActiveFocus();
                } catch (e) {}
            }
        }
    }

    IpcHandler {
        target: "askai"
        function explain(id: string): void { aiOverlay.openExplain(id); }
        function expand(): void { aiOverlay.explainExpanded = !aiOverlay.explainExpanded; }
        function edit(): void { aiOverlay.explainEditing = true; aiOverlay.explainExpanded = true; }
        function send(): void { aiOverlay.explainSend(); }
        function cancel(): void { aiOverlay.open = false; }
        function fix(id: string): void { aiOverlay.openFix(id); }
        function fixpress(what: string): void {        // offscreen test: the buttons without a pointer
            if (what === "start") fixFlow.press(["start", fixFlow.from]);
            else if (what === "approve") fixFlow.press(["approve", fixFlow.jobId, fixFlow.job.hash]);
            else if (what === "post") fixFlow.press(["post", fixFlow.jobId, fixFlow.up.hash]);
            else fixFlow.press(what.split(" ").slice(0, 1).concat([fixFlow.jobId], what.split(" ").slice(1)));
        }
        function state(): string {
            const pv = aiOverlay.explainPv;
            return JSON.stringify({ open: aiOverlay.open, card: !!pv, expanded: aiOverlay.explainExpanded, editing: aiOverlay.explainEditing,
                                    title: pv ? pv.title : "", note: pv && pv.route ? pv.route.note : "", answer: aiOverlay.answer,
                                    fix: fixFlow.from !== "" ? "offered" : fixFlow.stage, upstream: fixFlow.up ? fixFlow.up.state : "", fixProblem: fixFlow.problem });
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
    // A click on another app or monitor closes it too (Hyprland focus grab)
    // Closes on Esc, a click on another monitor or app, another panel opening,
    // focus / workspace changes and password prompts (PopupDismiss).
    PopupDismiss {
        id: dismiss
        name: "AiOverlay"
        active: aiOverlay.open
        screen: aiOverlay.screen
        backdrop: false            // full-screen: its own scrim takes outside clicks
        windows: [aiOverlay]
        onDismissed: aiOverlay.open = false
    }

    // A click anywhere outside the card closes it (the card swallows its own clicks)
    MouseArea { anchors.fill: parent; acceptedButtons: Qt.AllButtons; onPressed: aiOverlay.open = false }

    Rectangle {
        id: card
        width: Math.min(640, Math.max(300, parent.width - 40))
        height: aiOverlay.answer.length > 0
            ? Math.max(108, Math.min(parent.height - 80, Math.min(fixFlow.visible ? 680 : 520, 152 + answerBody.implicitHeight + (aiOverlay.proposedCmd ? 26 : 0))))
            : 108
        visible: aiOverlay.explainPv === null
        anchors.centerIn: parent
        radius: Theme.panelRadius(2)
        color: Theme.panelBg
        border.color: aiOverlay.modeAccent
        border.width: 1
        GlassRim { shadow: true }
        MouseArea { anchors.fill: parent; acceptedButtons: Qt.AllButtons }
        Accessible.role: Accessible.Dialog
        Accessible.name: "Ask AI"
        // Escape closes from any control (keys bubble up here)
        Keys.onEscapePressed: aiOverlay.open = false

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
                    id: modeRep
                    model: [
                        { id: "ask",   label: "✦ Ask" },
                        { id: "pilot", label: "@ Pilot" },
                        { id: "guide", label: "◈ Guide" },
                        { id: "cmd",   label: "! Cmd" }
                    ]
                    // Modes are one radio group: Tab lands on the current mode,
                    // Left/Right/Home/End switch, Enter/Space go back to typing
                    delegate: Rectangle {
                        id: modeChip
                        required property var modelData
                        required property int index
                        readonly property bool selected: aiOverlay.mode === modelData.id
                        readonly property var order: ["ask", "pilot", "guide", "cmd"]
                        activeFocusOnTab: selected
                        Keys.onPressed: ev => {
                            const k = ev.key;
                            let i = -1;
                            if (k === Qt.Key_Right) i = (index + 1) % 4;
                            else if (k === Qt.Key_Left) i = (index + 3) % 4;
                            else if (k === Qt.Key_Home) i = 0;
                            else if (k === Qt.Key_End) i = 3;
                            else if (Theme.isActivate(ev)) { aiOverlay.setMode(modelData.id); ev.accepted = true; return; }
                            else return;
                            modeRep.itemAt(i).forceActiveFocus();
                            aiOverlay.mode = order[i];
                            aiOverlay.proposedCmd = "";
                            ev.accepted = true;
                        }
                        Accessible.role: Accessible.RadioButton
                        Accessible.name: ["Ask", "Pilot", "Guide", "Command"][index] + " mode"
                        Accessible.checkable: true
                        Accessible.checked: selected
                        Accessible.focusable: true
                        Accessible.onPressAction: aiOverlay.setMode(modelData.id)
                        FocusRing {}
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
                            font.family: Theme.mono
                            font.pixelSize: Theme.textXs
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
                    activeFocusOnTab: visible
                    Keys.onPressed: ev => { if (Theme.isActivate(ev)) { Quickshell.execDetached(["obuntu-computer-esc", "--stop"]); ev.accepted = true; } }
                    Accessible.role: Accessible.Button
                    Accessible.name: "Stop computer pilot"
                    Accessible.onPressAction: Quickshell.execDetached(["obuntu-computer-esc", "--stop"])
                    FocusRing {}
                    color: Theme.redText
                    font.family: Theme.mono
                    font.pixelSize: Theme.textXs
                    font.bold: true
                    MouseArea {
                        anchors.fill: parent
                        cursorShape: Qt.PointingHandCursor
                        onClicked: Quickshell.execDetached(["obuntu-computer-esc", "--stop"])
                    }
                }

                Text {
                    text: "⚙ Hub"
                    activeFocusOnTab: visible
                    Keys.onPressed: ev => { if (Theme.isActivate(ev)) { aiOverlay.openHub(); ev.accepted = true; } }
                    Accessible.role: Accessible.Button
                    Accessible.name: "Open AI Hub"
                    Accessible.onPressAction: aiOverlay.openHub()
                    FocusRing {}
                    color: hubBtnMa.containsMouse ? aiOverlay.theme.cyan : aiOverlay.theme.muted
                    font.family: Theme.mono
                    font.pixelSize: Theme.textXs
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
                    font.family: Theme.mono
                    font.pixelSize: Theme.textLg
                    font.bold: true
                }

                TextInput {
                    id: promptInput
                    Layout.fillWidth: true
                    focus: aiOverlay.open
                    activeFocusOnTab: true
                    Accessible.role: Accessible.EditableText
                    Accessible.name: aiOverlay.mode === "pilot" ? "Tell the computer pilot what to do"
                        : aiOverlay.mode === "guide" ? "Ask for a visual guide"
                        : aiOverlay.mode === "cmd" ? "Describe a shell command" : "Ask AI"
                    color: aiOverlay.theme.fg
                    font.family: Theme.mono
                    font.pixelSize: Theme.text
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
                        font.family: Theme.mono
                        font.pixelSize: Theme.textMd
                        elide: Text.ElideRight
                        visible: promptInput.text.length === 0
                    }
                }

                // Morphing primary button: Mic when empty -> Send arrow when typing
                Rectangle {
                    readonly property bool hasText: promptInput.text.trim().length > 0
                    activeFocusOnTab: true
                    Keys.onPressed: ev => {
                        if (!Theme.isActivate(ev)) return;
                        if (hasText) aiOverlay.submitQuery(); else aiOverlay.startVoice();
                        ev.accepted = true;
                    }
                    Accessible.role: Accessible.Button
                    Accessible.name: hasText ? "Send" : "Voice pilot"
                    FocusRing {}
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
                        font.family: Theme.mono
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
                id: answerFlick
                Layout.fillWidth: true
                Layout.fillHeight: true
                visible: aiOverlay.answer.length > 0
                contentHeight: answerBody.implicitHeight
                clip: true
                // Tab here to read / scroll the answer: Up/Down, Page Up/Down, Home/End
                activeFocusOnTab: true
                Keys.onPressed: ev => {
                    const max = Math.max(0, contentHeight - height), k = ev.key;
                    let y = contentY;
                    if (k === Qt.Key_Down) y += 40; else if (k === Qt.Key_Up) y -= 40;
                    else if (k === Qt.Key_PageDown) y += height * 0.9; else if (k === Qt.Key_PageUp) y -= height * 0.9;
                    else if (k === Qt.Key_Home) y = 0; else if (k === Qt.Key_End) y = max;
                    else return;
                    contentY = Math.max(0, Math.min(max, y));
                    ev.accepted = true;
                }
                Accessible.role: Accessible.StaticText
                Accessible.name: "Answer"
                Accessible.description: aiOverlay.answer
                Rectangle {
                    parent: answerFlick
                    anchors.fill: parent
                    color: "transparent"
                    border.width: Theme.focusWidth
                    border.color: Theme.focusRing
                    visible: answerFlick.activeFocus
                    radius: 2
                }

                ColumnLayout {
                    id: answerBody
                    width: answerFlick.width
                    spacing: Theme.space3
                    RichMessage {
                        id: answerRich
                        Layout.fillWidth: true
                        text: aiOverlay.answer
                        textColor: aiOverlay.theme.fg
                        textSize: Theme.textMd
                        compact: true
                    }
                    FixFlow { id: fixFlow; Layout.fillWidth: true }
                }
            }

            // Compact bottom identity & action strip (always visible — click model badge to switch in AI Hub)
            RowLayout {
                Layout.fillWidth: true
                spacing: 10

                Text {
                    text: "● " + aiOverlay.activeModelShown + " · " + aiOverlay.policyMode.toUpperCase()
                    activeFocusOnTab: visible
                    Keys.onPressed: ev => { if (Theme.isActivate(ev)) { aiOverlay.openHub(); ev.accepted = true; } }
                    Accessible.role: Accessible.Button
                    Accessible.name: "Model " + aiOverlay.activeModelShown + ", " + aiOverlay.policyMode + ". Open AI Hub"
                    Accessible.onPressAction: aiOverlay.openHub()
                    FocusRing {}
                    color: idMa.containsMouse ? aiOverlay.theme.cyan : (aiOverlay.policyMode === "local" ? Theme.greenText : Theme.yellowText)
                    font.family: Theme.mono
                    font.pixelSize: Theme.textXs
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
                    activeFocusOnTab: visible
                    Keys.onPressed: ev => { if (Theme.isActivate(ev)) { aiOverlay.runProposed(); ev.accepted = true; } }
                    Accessible.role: Accessible.Button
                    Accessible.name: "Run command in terminal: " + aiOverlay.proposedCmd
                    Accessible.onPressAction: aiOverlay.runProposed()
                    FocusRing {}
                    color: Theme.greenText
                    font.family: Theme.mono
                    font.pixelSize: Theme.textSm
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
                    activeFocusOnTab: visible
                    Keys.onPressed: ev => { if (Theme.isActivate(ev)) { aiOverlay.copyResult(); ev.accepted = true; } }
                    Accessible.role: Accessible.Button
                    Accessible.name: "Copy answer"
                    Accessible.onPressAction: aiOverlay.copyResult()
                    FocusRing {}
                    color: aiOverlay.theme.cyan
                    font.family: Theme.mono
                    font.pixelSize: Theme.textSm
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
                    font.family: Theme.mono
                    font.pixelSize: Theme.textXs
                }
            }
        }
    }

    // ----- What will be shared (Ask AI about a problem): Send / Edit / Cancel -----
    Rectangle {
        id: explainCard
        visible: aiOverlay.explainPv !== null
        width: Math.min(640, Math.max(300, parent.width - 40))
        height: Math.min(parent.height - 80, explainCol.implicitHeight + 24)
        anchors.centerIn: parent
        radius: Theme.panelRadius(2)
        color: Theme.panelBg
        border.color: aiOverlay.explainPv && aiOverlay.explainPv.route && aiOverlay.explainPv.route.local ? Theme.greenText : Theme.yellowText
        border.width: 1
        GlassRim { shadow: true }
        MouseArea { anchors.fill: parent; acceptedButtons: Qt.AllButtons }
        Accessible.role: Accessible.Dialog
        Accessible.name: "Ask AI: what will be shared"
        Keys.onEscapePressed: aiOverlay.open = false

        ColumnLayout {
            id: explainCol
            anchors { left: parent.left; right: parent.right; top: parent.top; margins: 12 }
            spacing: 8

            Text {
                Layout.fillWidth: true
                text: aiOverlay.explainPv ? aiOverlay.explainPv.title : ""
                textFormat: Text.PlainText
                color: aiOverlay.theme.fg
                font.family: Theme.font; font.pixelSize: Theme.textMd; font.bold: true
                elide: Text.ElideRight
            }
            // Where it goes: this computer, or which provider (the AI policy decides)
            Text {
                Layout.fillWidth: true
                text: aiOverlay.explainPv && aiOverlay.explainPv.route ? aiOverlay.explainPv.route.note : ""
                textFormat: Text.PlainText
                wrapMode: Text.WordWrap
                color: aiOverlay.explainPv && aiOverlay.explainPv.route && aiOverlay.explainPv.route.ok
                       ? (aiOverlay.explainPv.route.local ? Theme.greenText : Theme.yellowText) : Theme.redText
                font.family: Theme.font; font.pixelSize: Theme.textSm
            }
            Text {
                Layout.fillWidth: true
                text: aiOverlay.explainPv
                      ? "Shares: " + aiOverlay.explainPv.sections.join(", ").toLowerCase() + " (" + Math.max(1, Math.round(aiOverlay.explainPv.bytes / 100) / 10) + " KB"
                        + (aiOverlay.explainPv.truncated ? ", shortened" : "") + "). Names, addresses and keys are hidden."
                      : ""
                textFormat: Text.PlainText
                wrapMode: Text.WordWrap
                color: aiOverlay.theme.muted
                font.family: Theme.font; font.pixelSize: Theme.textSm
            }
            ObButton {
                kind: "ghost"
                icon: aiOverlay.explainExpanded ? "󰅀" : "󰅂"
                text: aiOverlay.explainExpanded ? "Hide what is shared" : "Show exactly what is shared"
                onClicked: aiOverlay.explainExpanded = !aiOverlay.explainExpanded
            }
            Rectangle {
                visible: aiOverlay.explainExpanded
                Layout.fillWidth: true
                implicitHeight: 190
                radius: Theme.radiusSm
                color: aiOverlay.theme.surface
                border.width: explainEditor.activeFocus ? Theme.focusWidth : 1
                border.color: explainEditor.activeFocus ? Theme.focusRing : aiOverlay.theme.border
                clip: true
                Flickable {
                    id: explainFlick
                    anchors.fill: parent
                    anchors.margins: 8
                    contentWidth: width
                    contentHeight: explainEditor.implicitHeight
                    boundsBehavior: Flickable.StopAtBounds
                    TextEdit {
                        id: explainEditor
                        width: explainFlick.width
                        readOnly: !aiOverlay.explainEditing
                        activeFocusOnTab: true
                        selectByMouse: true
                        wrapMode: TextEdit.Wrap
                        textFormat: TextEdit.PlainText
                        text: aiOverlay.explainPv ? aiOverlay.explainPv.text : ""
                        color: aiOverlay.theme.fg
                        font.family: Theme.mono; font.pixelSize: Theme.textXs
                        Accessible.role: Accessible.EditableText
                        Accessible.name: aiOverlay.explainEditing ? "What will be shared (editable)" : "What will be shared"
                        Accessible.readOnly: !aiOverlay.explainEditing
                    }
                }
            }
            RowLayout {
                Layout.fillWidth: true
                spacing: 8
                ObButton {
                    id: explainSendBtn
                    kind: "primary"; icon: "󰒊"; text: "Send"
                    enabled_: !!(aiOverlay.explainPv && aiOverlay.explainPv.route && aiOverlay.explainPv.route.ok)
                    accessibleName: aiOverlay.explainPv && aiOverlay.explainPv.route && !aiOverlay.explainPv.route.local ? "Send to the cloud AI" : "Send"
                    onClicked: aiOverlay.explainSend()
                }
                ObButton {
                    kind: "secondary"; icon: "󰏫"; text: "Edit"
                    visible: !aiOverlay.explainEditing
                    onClicked: { aiOverlay.explainEditing = true; aiOverlay.explainExpanded = true; explainEditor.forceActiveFocus(); }
                }
                ObButton {
                    kind: "ghost"; icon: "󰅖"; text: "Cancel"
                    onClicked: aiOverlay.open = false
                }
                Item { Layout.fillWidth: true }
                Text {
                    text: "Nothing is sent until you press Send"
                    color: aiOverlay.theme.muted
                    font.family: Theme.mono; font.pixelSize: Theme.textXs
                }
            }
        }
    }

    // Notes clicks so a panel opened with the mouse keeps its focus ring hidden
    PointerSpy {}
}
