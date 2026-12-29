import Quickshell
import Quickshell.Wayland
import Quickshell.Hyprland
import Quickshell.Io
import QtQuick
import QtQuick.Layouts
import qs.controls
import qs.theme

// Pilot panel (Super+Alt+P / `obuntu-computer pilot panel` / `qs -p /usr/share/obuntu/quickshell/shell.qml ipc call pilot toggle`).
// A slim right-edge panel: the task, which AI drives and what it can see, a live step list with
// on-device thumbnails, Pause / Hand back / Stop, answers to Pilot's questions, and recent tasks.
// Reads $XDG_RUNTIME_DIR/obuntu/computer/{hud.json,tasks/index.json,tasks/<id>/steps.jsonl}.
// Approvals stay on the on-screen card (pointer-only), never here.
PanelWindow {
    id: pp
    required property var theme

    property bool open: false
    property string goal: ""
    property string mode: "do"          // do | guide | background (saved in ~/.config/obuntu/pilot.json)
    property string backendId: "auto"
    property bool planLong: true        // split long multi-step goals into a visible plan
    property bool showAdvanced: false   // power-user AI engine & macro drawer (collapsed by default)
    property var plan: null             // plan.json: {goal, state, steps:[{kind, app, text, state}], summary}
    readonly property bool planShown: !!pp.plan && (pp.plan.state === "planning" || pp.plan.state === "running"
                                       || (Date.now() / 1000 - (pp.plan.ts || 0)) < 1800)
    function setPref(key, val) { Quickshell.execDetached(["obuntu-computer", "pilot", "prefs", key, String(val)]); }
    function setMode(m) { pp.mode = m; pp.setPref("mode", m); }
    function setBackend(b) { pp.backendId = b; pp.setPref("backend", b); }
    property var backends: []
    property var readiness: ({ ready: true, headline: "", detail: "", actions: [], privacy: "", route: "" })
    property bool loadingBackends: false
    property var tasks: []
    property string viewTaskId: ""     // task whose steps are shown ("" = newest)
    property var steps: []
    property var hudState: ({})
    property string toast: ""
    property var control: null        // control.json: {owner, since, reason}
    // Voice live state & hands-free settings (obuntu-voice + dictate-hud.json)
    readonly property string voiceHudPath: (Quickshell.env("XDG_RUNTIME_DIR") || "/tmp") + "/obuntu/dictate-hud.json"
    property var voiceHud: ({ state: "idle" })
    property bool voiceHudWatchBroken: false
    property bool voiceHave: false
    property bool voiceAlwaysOn: false
    property bool voiceSpeakReplies: false
    property bool voiceSpeakInstalled: false
    property bool voiceDaemonListening: false
    readonly property bool voiceListening: (pp.voiceHud.state === "listening" || pp.voiceHud.state === "loading") || pp.voiceDaemonListening
    readonly property string controlLine: {
        const o = pp.control ? (pp.control.owner || "") : "";
        if (o === "") return "";
        if (o === "user") return "You're in control. Hand back when ready.";
        if (o === "pilot") return "Pilot is in control.";
        return "Waiting: " + o.replace(/-/g, " ") + " is in control.";
    }

    readonly property string runtimeDir: Quickshell.env("XDG_RUNTIME_DIR")
        ? (Quickshell.env("XDG_RUNTIME_DIR") + "/obuntu/computer")
        : ((Quickshell.env("XDG_STATE_HOME") || ((Quickshell.env("HOME") || "") + "/.local/state")) + "/obuntu/computer-run")
    readonly property var liveTask: {
        for (let i = 0; i < pp.tasks.length; i++) {
            const s = pp.tasks[i].status;
            if (s === "running" || s === "paused" || s === "needs_you" || s === "needs_foreground" || s === "handoff") return pp.tasks[i];
        }
        return null;
    }
    readonly property var shownTask: {
        if (pp.viewTaskId !== "") {
            for (let i = 0; i < pp.tasks.length; i++) if (pp.tasks[i].id === pp.viewTaskId) return pp.tasks[i];
        }
        return pp.liveTask || (pp.tasks.length ? pp.tasks[0] : null);
    }
    readonly property bool running: !!pp.liveTask
    readonly property var chosenBackend: {
        for (let i = 0; i < pp.backends.length; i++) if (pp.backends[i].id === pp.backendId) return pp.backends[i];
        return null;
    }
    readonly property string seesText: {
        if (pp.mode === "background") return "Works out of sight with the text-only planner. Nothing leaves this computer unless your AI route is in the cloud.";
        const b = pp.chosenBackend;
        if (!b) return pp.readiness.privacy || "";
        if (b.privacy === "screenshots to cloud") return "Screenshots of your screen go to " + b.label + ", except when Microsoft Teams, chat, mail or password-manager apps are visible: those are automatically excluded and Pilot uses text only.";
        if (b.privacy === "text to cloud") return "Only the window structure (no screenshots) goes to " + b.label + ".";
        return "Everything stays on this computer.";
    }
    // Plain-English engine summary for the collapsed Advanced bar (never raw route IDs)
    readonly property string engineSummary: {
        if (!pp.readiness.ready && pp.backendId === "auto") return "Needs a quick setup";
        if (pp.mode === "background") {
            return pp.readiness.mode === "local" ? "Private · Quiet mode (on this computer)" : "Quiet mode (text only)";
        }
        const b = pp.backendId === "auto" ? null : pp.chosenBackend;
        if (!b) {
            const planner = String(pp.readiness.planner || "");
            const mode = String(pp.readiness.mode || "");
            const isLocal = mode === "" || mode === "local" || planner.indexOf("ollama:") === 0 || planner.indexOf("local") === 0;
            if (isLocal) return "Private · Automatic (on this computer)";
            if (pp.readiness.cloud_screenshots) return "Automatic (cloud, private apps hidden)";
            return "Automatic (cloud text only)";
        }
        if (b.privacy === "on this computer") return "Private · " + b.label + " (on this computer)";
        if (b.privacy === "text to cloud") return b.label + " (cloud text only)";
        if (b.privacy === "screenshots to cloud") return b.label + " (cloud, private apps hidden)";
        return b.label;
    }
    readonly property string engineIcon: {
        if (pp.engineSummary.indexOf("Private") === 0) return "󰌾";
        if (pp.engineSummary.indexOf("text only") >= 0) return "󰅠";
        if (pp.engineSummary.indexOf("cloud") >= 0) return "󰅟";
        return "󰁔";
    }

    visible: open
    anchors {
        top: true
        right: true
    }
    margins.top: 30
    margins.bottom: 8
    margins.right: 8
    implicitWidth: Theme.panelWide
    // Sized to its content (no empty slab under a short panel); scrolls only when the
    // screen is shorter than the content
    implicitHeight: Math.min(col.implicitHeight + 2 * Theme.pad + 2,
                             (pp.screen ? pp.screen.height : 1080) - margins.top - margins.bottom)
    exclusionMode: ExclusionMode.Ignore
    color: "transparent"
    WlrLayershell.layer: WlrLayer.Top
    WlrLayershell.namespace: "obuntu-pilot-panel"
    WlrLayershell.keyboardFocus: dismiss.focusMode

    function focusedScreen() {
        const mon = Hyprland.focusedMonitor;
        const list = Quickshell.screens;
        for (let i = 0; i < list.length; i++) if (mon && list[i].name === mon.name) return list[i];
        return list.length ? list[0] : null;
    }
    function show() {
        const s = pp.focusedScreen();
        if (s) pp.screen = s;
        pp.open = true;
        pp.grabArmed = !pp.running;
        pp.toast = "";
        pp.viewTaskId = "";
        pp.refreshBackends();
        pp.refreshVoice();
        Quickshell.execDetached(["obuntu-computer", "pilot", "tasks"]);   // marks tasks whose Pilot has gone as stopped
        tasksFile.reload();
        voiceHudFile.reload();
        goalField.input.forceActiveFocus();
        focusTimer.restart();
    }
    // The window is not mapped yet in show(): assert focus again once it is (Esc must reach the card)
    Timer { id: focusTimer; interval: 80; onTriggered: if (pp.open) goalField.input.forceActiveFocus() }
    function hide() { pp.open = false; }
    // Clicking another app or monitor hides the panel (only hides: tasks keep running).
    // Off while a task runs (Pilot's own clicks must not hide it) and not re-armed when the
    // task ends, so the panel never pulls keyboard focus out of an app by itself.
    property bool grabArmed: false
    onRunningChanged: if (running) pp.grabArmed = false
    // Closes on Esc, a click on another monitor or app, another panel opening,
    // focus / workspace changes and password prompts (PopupDismiss).
    PopupDismiss {
        id: dismiss
        name: "PilotPanel"
        active: pp.open
        screen: pp.screen
        backdrop: false            // a side panel: Pilot must still click the apps
        windows: [pp]
        grab: pp.grabArmed && !pp.running
        closeOnFocusChange: !pp.running    // a running task moves focus itself
        onDismissed: pp.hide()
    }
    function toggle() { if (pp.open) pp.hide(); else pp.show(); }

    function refreshBackends() {
        pp.loadingBackends = true;
        backendsProc.running = false;
        backendsProc.running = true;
    }
    function refreshVoice() {
        voiceStateProc.running = false;
        voiceStateProc.running = true;
    }
    function voiceRun(argv) {
        if (voiceSetProc.running) {
            Quickshell.execDetached(argv);
            voiceRefreshTimer.restart();
            return;
        }
        voiceSetProc.command = argv;
        voiceSetProc.running = true;
    }
    function toggleSpeak() {
        Quickshell.execDetached(["obuntu-voice", "toggle"]);
        pp.toast = pp.voiceListening ? "Stopping…" : "Listening…";
        toastTimer.restart();
        voiceRefreshTimer.restart();
    }
    function run() {
        const g = pp.goal.trim();
        if (g === "" || pp.running) return;
        let argv;
        if (pp.mode === "guide") argv = ["obuntu-computer", "guide", "--json", "--", g];
        else if (pp.mode === "background") argv = ["obuntu-computer", "run", "--json", "--background", "--backend", "text", "--", g];
        else argv = ["obuntu-computer", "run", "--json", "--backend", pp.backendId, "--", g];
        Quickshell.execDetached(argv);
        goalField.text = "";
        pp.viewTaskId = "";
        pp.toast = "Starting…";
        toastTimer.restart();
    }
    function cli(args) { Quickshell.execDetached(["obuntu-computer", "pilot"].concat(args)); }
    function sendReply() {
        const t = replyField.text.trim();
        if (t === "" || !pp.liveTask) return;
        pp.cli(["reply", "--task", pp.liveTask.id, t]);
        replyField.text = "";
    }
    // Tokens a task used (counts only; "~" = estimated). Local-only tasks show nothing.
    function tokenWord(t) {
        if (!t || !(t.in || t.out)) return "";
        const n = (t.in || 0) + (t.out || 0);
        const f = n >= 1000000 ? (n / 1000000).toFixed(1) + "M" : (n >= 1000 ? (n / 1000).toFixed(1) + "k" : String(n));
        return (t.estimated ? "~" : "") + f + " tokens" + (t.cached ? " (" + Math.round(100 * t.cached / Math.max(1, t.in)) + "% cached)" : "");
    }
    function statusWord(s) {
        return ({ running: "Working", paused: "Paused", needs_you: "Needs your answer", handoff: "Needs you", needs_foreground: "Needs the foreground",
                  done: "Done", aborted: "Stopped", error: "Failed", offline: "No AI available", max_steps: "Out of steps",
                  needs_user: "Needs you", disabled: "Turned off" })[s] || s;
    }
    function since(ts) {
        const d = Math.max(0, Math.round(Date.now() / 1000 - (ts || 0)));
        if (d < 60) return d + " s ago";
        if (d < 3600) return Math.round(d / 60) + " min ago";
        return Math.round(d / 3600) + " h ago";
    }

    IpcHandler {
        target: "pilot"
        function toggle(): void { pp.toggle(); }
        function open(): void { pp.show(); }
        function close(): void { pp.hide(); }
    }

    // `obuntu-computer pilot panel` writes this file (no IPC path needed from scripts/bindings)
    FileView {
        path: pp.runtimeDir + "/panel.trigger"
        printErrors: false   // optional file: a missing one is normal, not log spam
        watchChanges: true
        onFileChanged: reload()
        onLoaded: {
            try {
                const m = JSON.parse(text());
                if (m && m.ts && Math.abs(Date.now() / 1000 - m.ts) > 5) return;
                pp.toggle();
            } catch (e) {}
        }
    }

    FileView {
        id: tasksFile
        path: pp.runtimeDir + "/tasks/index.json"
        printErrors: false   // optional file: a missing one is normal, not log spam
        watchChanges: true
        onFileChanged: reload()
        onLoaded: {
            try { const t = JSON.parse(text()); pp.tasks = Array.isArray(t) ? t : []; } catch (e) {}
        }
        onLoadFailed: pp.tasks = []
    }
    // index.json may not exist before the first run: re-attach the watch while open
    Timer {
        interval: 3000
        running: pp.open && pp.tasks.length === 0
        repeat: true
        onTriggered: tasksFile.reload()
    }

    FileView {
        id: stepsFile
        path: pp.shownTask ? (pp.runtimeDir + "/tasks/" + pp.shownTask.id + "/steps.jsonl") : ""
        printErrors: false   // optional file: a missing one is normal, not log spam
        watchChanges: true
        onFileChanged: reload()
        onLoaded: {
            const out = [];
            const lines = text().split("\n");
            for (let i = 0; i < lines.length; i++) {
                if (!lines[i].trim()) continue;
                try { out.push(JSON.parse(lines[i])); } catch (e) {}
            }
            pp.steps = out.reverse();
        }
        onLoadFailed: pp.steps = []
    }

    FileView {
        path: pp.runtimeDir + "/plan.json"
        printErrors: false   // optional file: a missing one is normal, not log spam
        watchChanges: true
        onFileChanged: reload()
        onLoaded: { try { pp.plan = JSON.parse(text()); } catch (e) {} }
        onLoadFailed: pp.plan = null
    }

    Process {
        id: prefsProc
        command: ["obuntu-computer", "pilot", "prefs", "--json"]
        stdout: StdioCollector {
            onStreamFinished: {
                try {
                    const p = JSON.parse(text);
                    if (["do", "guide", "background"].indexOf(p.mode) >= 0) pp.mode = p.mode;
                    if (p.backend) pp.backendId = p.backend;
                    pp.planLong = p.plan_long_tasks !== false;
                } catch (e) {}
            }
        }
    }
    Component.onCompleted: { prefsProc.running = true; pp.refreshVoice(); }

    FileView {
        id: voiceHudFile
        path: pp.voiceHudPath
        printErrors: false   // optional file: a missing one is normal, not log spam
        watchChanges: true
        onFileChanged: reload()
        onLoaded: {
            pp.voiceHudWatchBroken = false;
            try {
                const j = JSON.parse(text());
                if (j && j.state) {
                    pp.voiceHud = j;
                    if (j.state !== "listening" && j.state !== "loading") pp.voiceDaemonListening = false;
                }
            } catch (e) {}
        }
        onLoadFailed: { pp.voiceHud = ({ state: "idle" }); pp.voiceHudWatchBroken = true; }
    }
    Timer {
        interval: 2500
        running: pp.open && pp.voiceHudWatchBroken
        repeat: true
        onTriggered: voiceHudFile.reload()
    }
    Process {
        id: voiceStateProc
        command: ["bash", "-c", "obuntu-voice status --json 2>/dev/null | tr -d '\\n'; echo; obuntu-voice voices --json 2>/dev/null | tr -d '\\n'; echo; true"]
        stdout: StdioCollector {
            onStreamFinished: {
                const l = this.text.split("\n");
                try {
                    const d = JSON.parse(l[0]);
                    pp.voiceHave = d.always_on !== undefined;
                    pp.voiceAlwaysOn = d.always_on === true;
                    pp.voiceDaemonListening = !!(d.service && d.service.listening);
                } catch (e) { pp.voiceHave = false; }
                try {
                    const v = JSON.parse(l[1]);
                    pp.voiceSpeakReplies = v.speak_replies === true;
                    pp.voiceSpeakInstalled = v.installed === true;
                } catch (e) {}
            }
        }
    }
    Process { id: voiceSetProc; onExited: pp.refreshVoice() }
    Timer { id: voiceRefreshTimer; interval: 450; onTriggered: { voiceHudFile.reload(); pp.refreshVoice(); } }

    FileView {
        path: pp.runtimeDir + "/hud.json"
        printErrors: false   // optional file: a missing one is normal, not log spam
        watchChanges: true
        onFileChanged: reload()
        onLoaded: { try { pp.hudState = JSON.parse(text()) || {}; } catch (e) {} }
    }

    FileView {
        path: pp.runtimeDir + "/control.json"
        printErrors: false   // optional file: a missing one is normal, not log spam
        watchChanges: true
        onFileChanged: reload()
        onLoaded: { try { pp.control = JSON.parse(text()); } catch (e) { pp.control = null; } }
        onLoadFailed: pp.control = null
    }

    Process {
        id: backendsProc
        command: ["obuntu-computer", "pilot", "backends", "--json"]
        stdout: StdioCollector {
            onStreamFinished: {
                pp.loadingBackends = false;
                try {
                    const d = JSON.parse(this.text.trim());
                    pp.backends = d.backends || [];
                    if (d.readiness) pp.readiness = d.readiness;
                } catch (e) {}
            }
        }
    }

    Timer { id: toastTimer; interval: 2500; onTriggered: pp.toast = "" }

    Rectangle {
        id: card
        anchors.fill: parent
        radius: Theme.panelRadius(Theme.radiusLg)
        color: Theme.panelBg
        border.color: Theme.panelBorder
        border.width: 1
        GlassRim {}

        Keys.onPressed: ev => {
            if (ev.key === Qt.Key_Escape) { pp.hide(); ev.accepted = true; }
            else if ((ev.modifiers & Qt.AltModifier) && ev.key === Qt.Key_P && pp.running) { pp.cli([pp.liveTask.status === "running" ? "toggle" : "continue"]); ev.accepted = true; }
            else if ((ev.modifiers & Qt.AltModifier) && ev.key === Qt.Key_S && pp.running) { pp.cli(["stop"]); ev.accepted = true; }
        }

        Flickable {
            id: flick
            anchors.fill: parent
            anchors.margins: Theme.pad
            contentHeight: col.implicitHeight
            clip: true
            boundsBehavior: Flickable.StopAtBounds

            ColumnLayout {
                id: col
                width: flick.width
                spacing: 12

                // Header
                RowLayout {
                    Layout.fillWidth: true
                    spacing: Theme.space2
                    ColumnLayout {
                        Layout.fillWidth: true
                        spacing: 2
                        Text {
                            text: "Pilot"
                            color: Theme.c.fg
                            font.family: Theme.font
                            font.pixelSize: Theme.textXl
                            font.weight: Font.DemiBold
                        }
                        Text {
                            Layout.fillWidth: true
                            text: "Tell Obuntu what you need — speak or type."
                            color: Theme.c.muted
                            font.family: Theme.font
                            font.pixelSize: Theme.textSm
                            wrapMode: Text.Wrap
                        }
                    }
                    ObButton {
                        Layout.alignment: Qt.AlignTop
                        kind: "ghost"
                        icon: "󰅖"
                        text: ""
                        accessibleName: "Close Pilot panel"
                        implicitWidth: Theme.controlH
                        onClicked: pp.hide()
                    }
                }

                // Who is in control right now (sticky: only an explicit act changes it)
                RowLayout {
                    visible: pp.controlLine !== ""
                    Layout.fillWidth: true
                    spacing: 8
                    Rectangle {
                        width: 7; height: 7; radius: 3.5
                        Layout.alignment: Qt.AlignVCenter
                        color: pp.control && pp.control.owner === "pilot" ? Theme.c.fg : Theme.c.yellow
                    }
                    Text {
                        Layout.fillWidth: true
                        text: pp.controlLine
                        color: Theme.c.fg
                        font.family: Theme.font
                        font.pixelSize: Theme.textMd
                        wrapMode: Text.Wrap
                    }
                    ObButton {
                        visible: !!pp.control && pp.control.owner === "user"
                        kind: "primary"
                        implicitHeight: 28
                        text: "Hand back"
                        onClicked: pp.cli(["continue"])
                    }
                }

                // Not ready: say what to do, with one-click fixes
                Rectangle {
                    visible: !pp.readiness.ready && pp.readiness.headline !== ""
                    Layout.fillWidth: true
                    implicitHeight: setupCol.implicitHeight + 2 * 12
                    radius: Theme.radius
                    color: Theme.c.surface
                    border.color: Theme.c.yellow
                    border.width: 1
                    ColumnLayout {
                        id: setupCol
                        anchors.fill: parent
                        anchors.margins: 12
                        spacing: 8
                        Text {
                            Layout.fillWidth: true
                            text: pp.readiness.headline
                            color: Theme.c.fg
                            font.family: Theme.font
                            font.pixelSize: Theme.text
                            font.weight: Font.DemiBold
                            wrapMode: Text.Wrap
                        }
                        Text {
                            Layout.fillWidth: true
                            text: pp.readiness.detail
                            color: Theme.c.muted
                            font.family: Theme.font
                            font.pixelSize: Theme.textMd
                            wrapMode: Text.Wrap
                        }
                        Flow {
                            Layout.fillWidth: true
                            spacing: 8
                            Repeater {
                                model: pp.readiness.actions || []
                                ObButton {
                                    required property var modelData
                                    required property int index
                                    kind: index === 0 ? "primary" : "secondary"
                                    text: modelData.label
                                    onClicked: {
                                        Quickshell.execDetached(modelData.argv);
                                        pp.toast = "Opening " + modelData.label.toLowerCase() + "…";
                                        toastTimer.restart();
                                        recheck.restart();
                                    }
                                }
                            }
                        }
                    }
                    Timer { id: recheck; interval: 15000; onTriggered: if (pp.open) pp.refreshBackends() }
                }

                // Hero input + primary Speak & Start buttons
                ObField {
                    id: goalField
                    Layout.fillWidth: true
                    icon: "󰚩"
                    placeholder: pp.running ? "Pilot is busy with a task" : "Ask Obuntu to do something…"
                    accessibleName: "Ask Obuntu to do something"
                    onTextChanged: pp.goal = text
                    input.onAccepted: pp.run()
                }

                RowLayout {
                    Layout.fillWidth: true
                    spacing: Theme.space2
                    ObButton {
                        id: speakBtn
                        Layout.fillWidth: true
                        implicitHeight: Theme.rowH
                        kind: pp.voiceListening ? "danger" : "primary"
                        icon: pp.voiceListening ? "󰍭" : "󰍬"
                        text: pp.voiceListening ? "Listening…" : "Speak"
                        description: "Tap to talk to Obuntu, or press Alt+Space anytime"
                        onClicked: pp.toggleSpeak()
                    }
                    ObButton {
                        id: startBtn
                        Layout.fillWidth: true
                        implicitHeight: Theme.rowH
                        kind: pp.goal.trim() !== "" && !pp.running ? "primary" : "secondary"
                        icon: pp.mode === "guide" ? "󰋗" : "󰐊"
                        text: pp.mode === "guide" ? "Show me" : "Start"
                        enabled_: pp.goal.trim() !== "" && !pp.running
                        description: "Run what you typed"
                        onClicked: pp.run()
                    }
                }
                Text {
                    visible: pp.toast !== ""
                    Layout.fillWidth: true
                    text: pp.toast
                    color: Theme.c.muted
                    font.family: Theme.font
                    font.pixelSize: Theme.textSm
                }

                // One-tap starter examples (only while idle with an empty box)
                ColumnLayout {
                    visible: !pp.running && pp.goal.trim() === ""
                    Layout.fillWidth: true
                    spacing: Theme.space2 - 2
                    Text {
                        text: "Try asking"
                        color: Theme.c.muted
                        font.family: Theme.font
                        font.pixelSize: Theme.textSm
                    }
                    Flow {
                        Layout.fillWidth: true
                        spacing: Theme.space2 - 2
                        Repeater {
                            model: [
                                "Make text bigger",
                                "Connect to Wi-Fi",
                                "Open my browser",
                                "Tidy my windows",
                                "Check for updates"
                            ]
                            Rectangle {
                                id: starterChip
                                required property string modelData
                                activeFocusOnTab: true
                                Accessible.role: Accessible.Button
                                Accessible.name: starterChip.modelData
                                Accessible.description: "Fill this example into Pilot"
                                Accessible.focusable: true
                                Accessible.onPressAction: starterChip.pick()
                                Keys.onPressed: ev => {
                                    if (Theme.isActivate(ev)) { starterChip.pick(); ev.accepted = true; }
                                }
                                function pick() {
                                    goalField.text = starterChip.modelData;
                                    Qt.callLater(() => startBtn.forceActiveFocus());
                                }
                                implicitHeight: Theme.chipH + 4
                                implicitWidth: chipLabel.implicitWidth + Theme.space3 * 2
                                radius: height / 2
                                color: chipMa.pressed ? Theme.alpha(Theme.c.accent, Theme.pressAlpha)
                                     : (chipMa.containsMouse ? Theme.alpha(Theme.c.accent, Theme.hoverAlpha) : pp.theme.surface)
                                border.width: 1
                                border.color: chipMa.containsMouse ? Theme.c.accent : Theme.c.border
                                Behavior on color { ColorAnimation { duration: Theme.fast } }
                                Behavior on border.color { ColorAnimation { duration: Theme.fast } }
                                FocusRing {}
                                Text {
                                    id: chipLabel
                                    anchors.centerIn: parent
                                    text: starterChip.modelData
                                    color: Theme.c.fg
                                    font.family: Theme.font
                                    font.pixelSize: Theme.textSm
                                }
                                MouseArea {
                                    id: chipMa
                                    anchors.fill: parent
                                    hoverEnabled: true
                                    cursorShape: Qt.PointingHandCursor
                                    onClicked: starterChip.pick()
                                }
                            }
                        }
                    }
                }

                // Simple hands-free voice strip (always visible when idle, 1 tap)
                Rectangle {
                    visible: !pp.running
                    Layout.fillWidth: true
                    implicitHeight: voiceStripCol.implicitHeight + Theme.space3 * 2
                    radius: Theme.radius
                    color: pp.theme.surface
                    border.color: Theme.c.border
                    border.width: 1
                    ColumnLayout {
                        id: voiceStripCol
                        anchors.left: parent.left
                        anchors.right: parent.right
                        anchors.top: parent.top
                        anchors.margins: Theme.space3
                        spacing: Theme.space2
                        RowLayout {
                            Layout.fillWidth: true
                            spacing: Theme.space2
                            ColumnLayout {
                                Layout.fillWidth: true
                                spacing: 1
                                Text {
                                    text: "Hands-free (\"Hey Obuntu\")"
                                    color: Theme.c.fg
                                    font.family: Theme.font
                                    font.pixelSize: Theme.textMd
                                    font.weight: Font.Medium
                                }
                                Text {
                                    Layout.fillWidth: true
                                    text: pp.voiceAlwaysOn ? "On · listens quietly on this computer only" : "Say \"Hey Obuntu\" without touching the keyboard"
                                    color: Theme.c.muted
                                    font.family: Theme.font
                                    font.pixelSize: Theme.textXs
                                    wrapMode: Text.Wrap
                                }
                            }
                            ObToggle {
                                checked: pp.voiceAlwaysOn
                                label: "Hands-free (Hey Obuntu)"
                                onToggled: {
                                    pp.voiceAlwaysOn = !pp.voiceAlwaysOn;
                                    pp.voiceRun(["obuntu-voice", "always-on", pp.voiceAlwaysOn ? "on" : "off"]);
                                }
                            }
                        }
                        Rectangle { Layout.fillWidth: true; implicitHeight: 1; color: Theme.c.border }
                        RowLayout {
                            Layout.fillWidth: true
                            spacing: Theme.space2
                            ColumnLayout {
                                Layout.fillWidth: true
                                spacing: 1
                                Text {
                                    text: "Speak replies aloud"
                                    color: Theme.c.fg
                                    font.family: Theme.font
                                    font.pixelSize: Theme.textMd
                                    font.weight: Font.Medium
                                }
                                Text {
                                    Layout.fillWidth: true
                                    text: pp.voiceSpeakReplies
                                          ? (pp.voiceSpeakInstalled ? "On · reads answers aloud on this computer" : "On · install the voice model in Voice setup to hear replies")
                                          : "Have Obuntu read its answers out loud"
                                    color: Theme.c.muted
                                    font.family: Theme.font
                                    font.pixelSize: Theme.textXs
                                    wrapMode: Text.Wrap
                                }
                            }
                            ObToggle {
                                checked: pp.voiceSpeakReplies
                                label: "Speak replies aloud"
                                onToggled: {
                                    pp.voiceSpeakReplies = !pp.voiceSpeakReplies;
                                    pp.voiceRun(["obuntu-voice", "set", "speak_replies", pp.voiceSpeakReplies ? "on" : "off"]);
                                }
                            }
                        }
                    }
                }

                // Plain-English mode pills
                ColumnLayout {
                    Layout.fillWidth: true
                    spacing: Theme.space2 - 2
                    Text {
                        text: "How should Pilot help?"
                        color: Theme.c.muted
                        font.family: Theme.font
                        font.pixelSize: Theme.textSm
                    }
                    RowLayout {
                        Layout.fillWidth: true
                        spacing: Theme.space2 - 2
                        Repeater {
                            model: [
                                { id: "do", label: "Do it for me", desc: "Pilot clicks and types while you watch" },
                                { id: "guide", label: "Show me how", desc: "Highlights each step so you click" },
                                { id: "background", label: "Quietly", desc: "Works out of the way while you keep working" }
                            ]
                            ObButton {
                                required property var modelData
                                Layout.fillWidth: true
                                implicitHeight: Theme.controlH - 2
                                kind: pp.mode === modelData.id ? "primary" : "secondary"
                                text: modelData.label
                                description: modelData.desc
                                onClicked: pp.setMode(modelData.id)
                            }
                        }
                    }
                }

                // Collapsed-by-default AI Engine & Advanced drawer
                ColumnLayout {
                    Layout.fillWidth: true
                    spacing: Theme.space2
                    RowLayout {
                        Layout.fillWidth: true
                        spacing: Theme.space2 - 2
                        Text {
                            text: pp.engineIcon
                            color: Theme.c.muted
                            font.family: Theme.mono
                            font.pixelSize: Theme.textMd
                        }
                        Text {
                            Layout.fillWidth: true
                            text: pp.engineSummary
                            color: Theme.c.muted
                            font.family: Theme.font
                            font.pixelSize: Theme.textSm
                            elide: Text.ElideRight
                        }
                        ObButton {
                            kind: "ghost"
                            implicitHeight: Theme.chipH + 2
                            text: pp.showAdvanced ? "Options ▴" : "Options ▾"
                            accessibleName: pp.showAdvanced ? "Hide AI engine and advanced options" : "Show AI engine and advanced options"
                            onClicked: pp.showAdvanced = !pp.showAdvanced
                        }
                    }

                    Rectangle {
                        visible: pp.showAdvanced
                        Layout.fillWidth: true
                        implicitHeight: advCol.implicitHeight + Theme.space3 * 2
                        radius: Theme.radius
                        color: pp.theme.surface
                        border.color: Theme.c.border
                        border.width: 1
                        ColumnLayout {
                            id: advCol
                            anchors.left: parent.left
                            anchors.right: parent.right
                            anchors.top: parent.top
                            anchors.margins: Theme.space3
                            spacing: Theme.space2

                            // Full AI provider / backend list
                            ColumnLayout {
                                visible: pp.mode === "do"
                                Layout.fillWidth: true
                                spacing: 2
                                Text {
                                    text: "AI engine"
                                    color: Theme.c.muted
                                    font.family: Theme.font
                                    font.pixelSize: Theme.textSm
                                }
                                ObRow {
                                    icon: "󰁔"
                                    label: "Automatic"
                                    sublabel: pp.readiness.route ? ("Your AI Hub route: " + pp.readiness.route) : "Obuntu's planner on your default AI route"
                                    active: pp.backendId === "auto"
                                    onClicked: pp.setBackend("auto")
                                }
                                Repeater {
                                    model: pp.backends
                                    ObRow {
                                        required property var modelData
                                        icon: modelData.privacy === "screenshots to cloud" ? "󰅟" : (modelData.privacy === "text to cloud" ? "󰅠" : "󰍹")
                                        label: modelData.label
                                        sublabel: modelData.ready ? modelData.privacy : modelData.reason
                                        tint: modelData.ready ? Theme.c.fg : Theme.c.muted
                                        active: pp.backendId === modelData.id
                                        onClicked: pp.setBackend(modelData.id)
                                    }
                                }
                                Text {
                                    visible: pp.loadingBackends
                                    text: "Checking providers…"
                                    color: Theme.c.muted
                                    font.family: Theme.font
                                    font.pixelSize: Theme.textSm
                                }
                            }
                            Text {
                                Layout.fillWidth: true
                                text: pp.seesText
                                visible: text !== ""
                                color: Theme.c.muted
                                font.family: Theme.font
                                font.pixelSize: Theme.textSm
                                wrapMode: Text.Wrap
                            }

                            Rectangle { Layout.fillWidth: true; implicitHeight: 1; color: Theme.c.border }

                            // Plan long tasks into steps
                            RowLayout {
                                Layout.fillWidth: true
                                spacing: Theme.space2
                                ColumnLayout {
                                    Layout.fillWidth: true
                                    spacing: 1
                                    Text {
                                        text: "Plan long tasks into steps"
                                        color: Theme.c.fg
                                        font.family: Theme.font
                                        font.pixelSize: Theme.textMd
                                    }
                                    Text {
                                        Layout.fillWidth: true
                                        text: "Breaks multi-step requests into a visible checklist on screen."
                                        color: Theme.c.muted
                                        font.family: Theme.font
                                        font.pixelSize: Theme.textXs
                                        wrapMode: Text.Wrap
                                    }
                                }
                                ObToggle {
                                    checked: pp.planLong
                                    label: "Plan long tasks into steps"
                                    onToggled: { pp.planLong = !pp.planLong; pp.setPref("plan_long_tasks", pp.planLong ? "true" : "false"); }
                                }
                            }

                            Rectangle { Layout.fillWidth: true; implicitHeight: 1; color: Theme.c.border }

                            // Power-user tools
                            Flow {
                                Layout.fillWidth: true
                                spacing: Theme.space2
                                ObButton {
                                    kind: "secondary"
                                    implicitHeight: Theme.controlH - 2
                                    icon: "󰑋"
                                    text: "Record a macro"
                                    description: "Write down steps once; Pilot can replay them later"
                                    onClicked: { Quickshell.execDetached(["obuntu-computer", "macro", "record", "--gui"]); pp.hide(); }
                                }
                                ObButton {
                                    kind: "secondary"
                                    implicitHeight: Theme.controlH - 2
                                    icon: "󰀄"
                                    text: "Voice setup & profiles"
                                    description: "Manage voices and train Obuntu on your voice"
                                    onClicked: { Quickshell.execDetached(["obuntu-voice-profiles"]); pp.hide(); }
                                }
                            }
                        }
                    }
                }

                Rectangle {
                    visible: pp.planShown || !!pp.shownTask || pp.steps.length > 0 || pp.tasks.length > 0
                    Layout.fillWidth: true
                    implicitHeight: 1
                    color: Theme.c.border
                }

                // Plan: long goals split into steps, updated live
                ColumnLayout {
                    visible: pp.planShown
                    Layout.fillWidth: true
                    spacing: 4
                    RowLayout {
                        Layout.fillWidth: true
                        Text {
                            text: "Plan"
                            color: Theme.c.fg
                            font.family: Theme.font
                            font.pixelSize: Theme.textMd
                            font.weight: Font.DemiBold
                        }
                        Text {
                            Layout.fillWidth: true
                            text: !pp.plan ? "" : (pp.plan.state === "planning" ? "working out the steps…"
                                  : pp.plan.state === "running" ? (pp.plan.change && pp.plan.change.kind === "amend"
                                        ? ("changed: " + pp.plan.change.text)
                                        : pp.plan.source === "replan" ? "re-planned after a problem" : "")
                                  : pp.plan.state === "cancelled" ? "cancelled"
                                  : pp.plan.state === "done" ? "finished" : "stopped")
                            color: Theme.c.muted
                            font.family: Theme.font
                            font.pixelSize: Theme.textSm
                            elide: Text.ElideRight
                        }
                    }
                    Repeater {
                        model: pp.plan && pp.plan.steps ? pp.plan.steps : []
                        RowLayout {
                            required property var modelData
                            required property int index
                            Layout.fillWidth: true
                            spacing: 8
                            Text {
                                Layout.alignment: Qt.AlignTop
                                text: modelData.state === "done" ? "󰄬" : modelData.state === "running" ? "󰐊"
                                      : modelData.state === "holding" ? "󰏤" : modelData.state === "waiting" ? "󰄱" : "󰅖"
                                color: modelData.state === "running" ? Theme.c.accent
                                       : (modelData.state === "done" || modelData.state === "waiting" || modelData.state === "holding") ? Theme.c.muted : Theme.c.red
                                font.family: Theme.font
                                font.pixelSize: Theme.text
                            }
                            Text {
                                Layout.fillWidth: true
                                text: (index + 1) + ". " + modelData.text
                                      + (modelData.kind === "compose" ? "  · writing" : modelData.kind === "lookup" ? "  · looking up" : "")
                                      + (modelData.sensitive ? "  · asks you first" : "")
                                      + (modelData.state === "holding" ? "  · waiting until you finish talking" : "")
                                      + (modelData.state === "cancelled" ? "  · cancelled" : "")
                                color: modelData.state === "waiting" ? Theme.c.muted : Theme.c.fg
                                font.family: Theme.font
                                font.pixelSize: Theme.textMd
                                wrapMode: Text.Wrap
                                Accessible.name: "Step " + (index + 1) + ", " + modelData.state + ": " + modelData.text
                            }
                        }
                    }
                    Text {
                        Layout.fillWidth: true
                        visible: !!pp.plan && !!pp.plan.summary && pp.plan.state !== "running"
                        text: pp.plan && pp.plan.summary ? pp.plan.summary : ""
                        color: Theme.c.muted
                        font.family: Theme.font
                        font.pixelSize: Theme.textSm
                        wrapMode: Text.Wrap
                    }
                }

                // Now: the live (or most recent) task
                ColumnLayout {
                    visible: !!pp.shownTask
                    Layout.fillWidth: true
                    spacing: 8
                    RowLayout {
                        Layout.fillWidth: true
                        Rectangle {
                            width: 7; height: 7; radius: 3.5
                            Layout.alignment: Qt.AlignVCenter
                            color: !pp.shownTask ? Theme.c.muted
                                 : (pp.shownTask.status === "running" ? Theme.c.fg
                                 : (pp.shownTask.status === "done" ? Theme.c.muted
                                 : (["aborted", "error", "offline"].indexOf(pp.shownTask.status) >= 0 ? Theme.c.red : Theme.c.yellow)))
                        }
                        Text {
                            text: pp.shownTask ? pp.statusWord(pp.shownTask.status) : ""
                            color: Theme.c.fg
                            font.family: Theme.font
                            font.pixelSize: Theme.textMd
                            font.weight: Font.DemiBold
                        }
                        Text {
                            Layout.fillWidth: true
                            text: pp.shownTask ? ((pp.shownTask.step ? ("step " + pp.shownTask.step + " of " + pp.shownTask.max_steps + " · ") : "")
                                                  + (pp.shownTask.backend ? pp.shownTask.backend.label : "")
                                                  + (pp.tokenWord(pp.shownTask.tokens) ? " · " + pp.tokenWord(pp.shownTask.tokens) : "")) : ""
                            color: Theme.c.muted
                            font.family: Theme.font
                            font.pixelSize: Theme.textSm
                            elide: Text.ElideRight
                        }
                    }
                    Text {
                        Layout.fillWidth: true
                        text: pp.shownTask ? pp.shownTask.goal : ""
                        color: Theme.c.fg
                        font.family: Theme.font
                        font.pixelSize: Theme.text
                        wrapMode: Text.Wrap
                        maximumLineCount: 3
                        elide: Text.ElideRight
                    }
                    Text {
                        Layout.fillWidth: true
                        visible: text !== ""
                        text: !pp.shownTask ? "" : (pp.shownTask === pp.liveTask
                              ? (pp.hudState.status === "confirm" ? "Waiting for you to approve the step on screen."
                                 : (pp.shownTask.status === "handoff" ? ("Something needs you: " + (pp.shownTask.question || "") + " Pilot keeps its plan and touches nothing until you hand back.")
                                 : (pp.hudState.caption || pp.shownTask.caption || "")))
                              : (pp.shownTask.summary || ""))
                        color: Theme.c.muted
                        font.family: Theme.font
                        font.pixelSize: Theme.textMd
                        wrapMode: Text.Wrap
                    }
                    Text {
                        Layout.fillWidth: true
                        visible: !!pp.shownTask && !!pp.shownTask.note
                        text: pp.shownTask && pp.shownTask.note ? pp.shownTask.note : ""
                        color: Theme.c.muted
                        font.family: Theme.font
                        font.pixelSize: Theme.textSm
                        wrapMode: Text.Wrap
                    }
                    // Local-only thumbnail of what Pilot last looked at (only when a screenshot was taken anyway)
                    Rectangle {
                        visible: !!pp.shownTask && !!pp.shownTask.thumb
                        Layout.preferredWidth: 192
                        Layout.preferredHeight: 108
                        radius: Theme.radiusSm
                        color: Theme.c.surface
                        border.color: Theme.c.border
                        border.width: 1
                        clip: true
                        Image {
                            anchors.fill: parent
                            anchors.margins: 1
                            source: pp.shownTask && pp.shownTask.thumb ? ("file://" + pp.shownTask.thumb) : ""
                            cache: false
                            asynchronous: true
                            fillMode: Image.PreserveAspectFit
                        }
                    }

                    // Question from Pilot
                    ColumnLayout {
                        visible: !!pp.liveTask && pp.liveTask.status === "needs_you" && pp.shownTask === pp.liveTask
                        Layout.fillWidth: true
                        spacing: 6
                        Text {
                            Layout.fillWidth: true
                            text: pp.liveTask ? (pp.liveTask.question || "") : ""
                            color: Theme.c.fg
                            font.family: Theme.font
                            font.pixelSize: Theme.text
                            wrapMode: Text.Wrap
                        }
                        ObField {
                            id: replyField
                            Layout.fillWidth: true
                            placeholder: "Your answer"
                            input.onAccepted: pp.sendReply()
                        }
                    }

                    // Change of plan while it works ("no, Priya instead", "scrap that")
                    ObField {
                        id: changeField
                        visible: !!pp.liveTask && pp.shownTask === pp.liveTask && pp.liveTask.status !== "needs_you"
                        Layout.fillWidth: true
                        icon: "󰑓"
                        placeholder: "Change of plan? e.g. \"Priya instead\" or \"scrap that\""
                        accessibleName: "Change what Pilot is doing"
                        input.onAccepted: {
                            const t = changeField.text.trim();
                            if (t === "") return;
                            pp.cli(["amend", t]);
                            changeField.text = "";
                            pp.toast = "Changing plan…";
                            toastTimer.restart();
                        }
                    }

                    // Controls for the live task
                    Flow {
                        visible: !!pp.liveTask && pp.shownTask === pp.liveTask
                        Layout.fillWidth: true
                        spacing: 8
                        ObButton {
                            visible: !!pp.liveTask && pp.liveTask.status === "needs_foreground"
                            kind: "primary"
                            text: "Bring forward"
                            onClicked: Quickshell.execDetached(["sh", "-c", "hyprctl dispatch togglespecialworkspace pilot >/dev/null; obuntu-computer pilot handback"])
                        }
                        ObButton {
                            visible: !!pp.liveTask && pp.liveTask.status === "needs_you"
                            kind: "primary"
                            text: "Send answer"
                            onClicked: pp.sendReply()
                        }
                        ObButton {
                            visible: !!pp.liveTask && pp.liveTask.status === "handoff" && !(pp.hudState.handoff && pp.hudState.handoff.accepted)
                            kind: "primary"
                            text: "I'll handle it"
                            description: "You're in control. Pilot touches nothing until you hand back"
                            onClicked: pp.cli(["handle"])
                        }
                        ObButton {
                            visible: !!pp.liveTask && (pp.liveTask.status === "running" || pp.liveTask.status === "paused" || pp.liveTask.status === "handoff")
                            kind: pp.liveTask && pp.liveTask.status !== "running" ? "primary" : "secondary"
                            text: pp.liveTask && pp.liveTask.status !== "running" ? "Hand back" : "Take over"
                            description: pp.liveTask && pp.liveTask.status !== "running"
                                         ? "Pilot takes a fresh look and carries on where it left off (Alt+P)"
                                         : "You take control; Pilot touches nothing until you hand back (Alt+P)"
                            onClicked: pp.cli([pp.liveTask.status === "running" ? "toggle" : "continue"])
                        }
                        ObButton {
                            kind: "ghost"
                            text: "Stop"
                            description: "Stops the task (Alt+S; Esc Esc works anywhere)"
                            onClicked: pp.cli(["stop"])
                        }
                    }
                }

                // Steps
                ColumnLayout {
                    visible: pp.steps.length > 0
                    Layout.fillWidth: true
                    spacing: 2
                    Text {
                        text: "Steps"
                        color: Theme.c.muted
                        font.family: Theme.font
                        font.pixelSize: Theme.textSm
                    }
                    Repeater {
                        model: pp.steps.slice(0, 40)
                        ObRow {
                            required property var modelData
                            icon: modelData.ok ? "󰄬" : "󰅖"
                            tint: modelData.ok ? Theme.c.fg : Theme.redText
                            label: modelData.caption
                            sublabel: modelData.approval ? ("Approval: " + modelData.approval) : (modelData.ok ? "" : (modelData.detail || ""))
                            detail: pp.since(modelData.ts)
                        }
                    }
                }

                // Recent tasks
                ColumnLayout {
                    visible: pp.tasks.length > 0
                    Layout.fillWidth: true
                    spacing: 2
                    RowLayout {
                        Layout.fillWidth: true
                        Text {
                            text: "Recent tasks"
                            color: Theme.c.muted
                            font.family: Theme.font
                            font.pixelSize: Theme.textSm
                            Layout.fillWidth: true
                        }
                        ObButton {
                            kind: "ghost"
                            implicitHeight: 26
                            text: "Clear history"
                            description: "Deletes finished tasks, their steps and thumbnails"
                            onClicked: { pp.cli(["clear"]); pp.viewTaskId = ""; }
                        }
                    }
                    Repeater {
                        model: pp.tasks.slice(0, 12)
                        ObRow {
                            required property var modelData
                            icon: modelData.mode === "background" ? "󰘔" : "󰚩"
                            label: modelData.goal
                            sublabel: pp.statusWord(modelData.status) + " · " + pp.since(modelData.updated)
                                      + (pp.tokenWord(modelData.tokens) ? " · " + pp.tokenWord(modelData.tokens) : "")
                            selected: pp.shownTask && pp.shownTask.id === modelData.id
                            chevron: true
                            onClicked: pp.viewTaskId = modelData.id
                        }
                    }
                    ObButton {
                        visible: !!pp.shownTask && !pp.running
                        kind: "secondary"
                        implicitHeight: 28
                        text: "Run this again"
                        onClicked: { goalField.text = pp.shownTask.goal; pp.mode = pp.shownTask.mode === "background" ? "background" : "do"; goalField.input.forceActiveFocus(); }
                    }
                }

                ColumnLayout {
                    Layout.fillWidth: true
                    Layout.topMargin: Theme.space1
                    spacing: 2
                    Text {
                        Layout.fillWidth: true
                        text: "Move your mouse or press Esc twice anytime to take back control."
                        color: Theme.c.muted
                        font.family: Theme.font
                        font.pixelSize: Theme.textSm
                        wrapMode: Text.Wrap
                    }
                    Text {
                        Layout.fillWidth: true
                        text: "Alt+Space to speak · Esc to close"
                        color: Theme.c.muted
                        font.family: Theme.font
                        font.pixelSize: Theme.textXs
                        opacity: 0.8
                    }
                }
            }
        }
    }
}
