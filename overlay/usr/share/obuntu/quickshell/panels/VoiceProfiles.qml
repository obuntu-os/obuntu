import Quickshell
import Quickshell.Wayland
import Quickshell.Hyprland
import Quickshell.Io
import QtQuick
import QtQuick.Layouts
import qs.controls
import qs.theme

// Voices panel (AI Hub > Voice > "Manage voices" / `qs -p /usr/share/obuntu/quickshell/shell.qml ipc call voiceprofiles open`).
// Obuntu Voice learns several people's voices, recognises who is speaking and answers each
// person their way (name, reply style, language, what they may do without the owner's OK).
// Backend: `obuntu-voice profile ... --json` (list / add / record-prompt / skip / stop / more /
// finish / set / delete / tune / tune-status). Learning a voice = reading ~30 short prompts;
// each take is checked (too quiet / too loud / silence -> record again) and progress resumes.
// The live level comes from $XDG_RUNTIME_DIR/obuntu/voice-enrol.json. Everything stays on this
// computer. Keyboard: Tab / Shift+Tab, Enter or Space presses, Escape goes back / closes.
PanelWindow {
    id: vpp

    property bool open: false
    property string view: "list"          // list | add | enrol | edit
    property var vd: ({ profiles: [], backend: ({ available: false, reason: "" }), owner: "", speaker: null, active: false })
    property bool loaded: false
    property string selId: ""
    readonly property var sel: (vpp.vd.profiles || []).find(p => p.id === vpp.selId) || null
    property var prog: ({ total: 0, done: 0, good: 0, next: null, last_problem: [] })
    property var lastTake: null             // result of the latest recording
    property bool recording: false
    property bool busy: false
    property string toast: ""
    property bool toastBad: false
    property string addRole: "member"
    property bool confirmDelete: false
    property bool fetching: false
    property var tune: ({})
    property var level: ({ level: 0, levels: [] })

    readonly property var roleLabel: ({ owner: "Owner", member: "Family / team", guest: "Guest" })
    readonly property var roleHint: ({
        owner: "Can do everything, and approves what others ask for.",
        member: "Can use Pilot and change settings; sending, buying, posting or deleting needs the owner's OK.",
        guest: "Can use simple things (volume, apps, questions); everything else needs the owner's OK."
    })
    readonly property var styleLabel: ({ short: "Short", friendly: "Friendly", detailed: "Detailed" })

    visible: open
    anchors { top: true; bottom: true; left: true; right: true }
    color: "transparent"
    WlrLayershell.layer: WlrLayer.Overlay
    WlrLayershell.namespace: "obuntu-voice-profiles"
    WlrLayershell.exclusionMode: ExclusionMode.Ignore
    WlrLayershell.keyboardFocus: dismiss.held ? WlrKeyboardFocus.OnDemand : WlrKeyboardFocus.None

    function focusedScreen() {
        const mon = Hyprland.focusedMonitor;
        const list = Quickshell.screens;
        for (let i = 0; i < list.length; i++) if (mon && list[i].name === mon.name) return list[i];
        return list.length ? list[0] : null;
    }
    function show() {
        const s = vpp.focusedScreen();
        if (s) vpp.screen = s;
        vpp.view = "list";
        vpp.toast = "";
        vpp.confirmDelete = false;
        vpp.open = true;
        Theme.ringHidden = true;
        vpp.reload();
        focusLater.restart();
    }
    function hide() {
        if (vpp.recording) vpp.stopRec();
        vpp.open = false;
    }
    function back() {
        if (vpp.recording) { vpp.stopRec(); return; }
        if (vpp.view === "list") vpp.hide();
        else { vpp.view = "list"; vpp.confirmDelete = false; vpp.reload(); focusLater.restart(); }
    }
    IpcHandler {
        target: "voiceprofiles"
        function open(): void { vpp.show(); }
        function close(): void { vpp.hide(); }
        function toggle(): void { if (vpp.open) vpp.hide(); else vpp.show(); }
    }
    Timer {
        id: focusLater
        interval: 60
        onTriggered: {
            if (vpp.view === "add") nameField.input.forceActiveFocus();
            else if (vpp.view === "enrol") recBtn.forceActiveFocus();
            else if (vpp.view === "edit") editName.input.forceActiveFocus();
            else addBtn.forceActiveFocus();
        }
    }

    // ---------- backend ----------
    function say(t, bad) { vpp.toast = t; vpp.toastBad = !!bad; toastTimer.restart(); }
    Timer { id: toastTimer; interval: 7000; onTriggered: vpp.toast = "" }
    function parse(t) {
        const s = String(t || "").replace(/##rc=\d+\s*$/, "").trim();
        try { return JSON.parse(s); } catch (e) {}
        const lines = s.split("\n");
        try { return JSON.parse(lines[lines.length - 1]); } catch (e) { return null; }
    }
    function reload() { listProc.running = false; listProc.running = true; }
    Process {
        id: listProc
        command: ["sh", "-c", "command -v obuntu-voice >/dev/null || exit 127; exec obuntu-voice profile list --json"]
        stdout: StdioCollector {
            onStreamFinished: {
                const d = vpp.parse(this.text);
                vpp.loaded = true;
                if (d && d.profiles) {
                    vpp.vd = d;
                    if (vpp.sel && vpp.view === "enrol") vpp.prog = vpp.sel.progress || vpp.prog;
                }
            }
        }
    }
    // One change at a time; the exit code comes back on the last line
    property var onDone: null
    function cli(args, done) {
        vpp.busy = true;
        vpp.onDone = done;
        cliProc.running = false;
        cliProc.command = ["sh", "-c", 'command -v obuntu-voice >/dev/null || { echo "##rc=127"; exit 0; }; obuntu-voice profile "$@" --json; echo "##rc=$?"', "_"].concat(args);
        cliProc.running = true;
    }
    Process {
        id: cliProc
        stdout: StdioCollector {
            onStreamFinished: {
                const t = this.text.trim();
                const m = t.match(/##rc=(\d+)\s*$/);
                const rc = m ? parseInt(m[1]) : 1;
                const res = vpp.parse(t) || {};
                vpp.busy = false;
                const cb = vpp.onDone;
                vpp.onDone = null;
                if (rc === 127) { vpp.say("Voice profiles aren't available in this version of Obuntu Voice.", true); return; }
                if (cb) cb(rc, res);
                else if (rc !== 0) vpp.say(res.error || res.message || "That didn't work.", true);
                vpp.reload();
            }
        }
    }
    function setField(key, value, okText) {
        vpp.cli(["set", vpp.selId, key, String(value)], (rc, res) => {
            if (rc === 0) vpp.say(okText || "Saved.", false);
            else vpp.say(res.error || "That didn't work.", true);
        });
    }

    // ---------- adding & learning a voice ----------
    function startAdd() {
        vpp.view = "add";
        vpp.addRole = (vpp.vd.profiles || []).length ? "member" : "owner";
        nameField.text = "";
        focusLater.restart();
    }
    function create() {
        const name = nameField.text.trim();
        if (!name) { vpp.say("Type the person's name first.", true); return; }
        const args = ["add"].concat(name.split(/\s+/));
        if ((vpp.vd.profiles || []).length) args.push("--role", vpp.addRole);
        vpp.cli(args, (rc, res) => {
            if (rc !== 0 || !res.profile) { vpp.say(res.error || "Couldn't add that voice.", true); return; }
            vpp.selId = res.profile.id;
            vpp.prog = res.progress || vpp.prog;
            vpp.lastTake = null;
            vpp.view = "enrol";
            vpp.say("Added " + res.profile.display_name + ". Read each sentence aloud after pressing Record.", false);
            focusLater.restart();
        });
    }
    function learn(p) {
        vpp.selId = p.id;
        vpp.lastTake = null;
        vpp.view = "enrol";
        vpp.cli(["start", p.id], (rc, res) => { if (rc === 0 && res.progress) vpp.prog = res.progress; focusLater.restart(); });
    }
    function edit(p) {
        vpp.selId = p.id;
        vpp.confirmDelete = false;
        vpp.view = "edit";
        editName.text = p.display_name;
        addressField.text = p.respond.address_as || "";
        vocabField.text = (p.asr.vocab || []).join(", ");
        tuneStatus();
        focusLater.restart();
    }
    function record() {
        if (vpp.recording || !vpp.prog.next) return;
        vpp.recording = true;
        vpp.lastTake = null;
        recProc.running = false;
        recProc.command = ["sh", "-c", 'obuntu-voice profile record-prompt "$1" "$2" --json; echo "##rc=$?"', "_", vpp.selId, vpp.prog.next.id];
        recProc.running = true;
    }
    function stopRec() { Quickshell.execDetached(["obuntu-voice", "profile", "stop"]); }
    Process {
        id: recProc
        stdout: StdioCollector {
            onStreamFinished: {
                vpp.recording = false;
                const res = vpp.parse(this.text) || {};
                if (!res.status) { vpp.say(res.error || "Recording didn't work: check the microphone.", true); return; }
                vpp.lastTake = res;
                if (res.progress) vpp.prog = res.progress;
                if (res.status === "ok") {
                    if (!vpp.prog.next) vpp.finish();
                    else recBtn.forceActiveFocus();
                } else againBtn.forceActiveFocus();
            }
        }
    }
    function skip() {
        if (!vpp.prog.next) return;
        vpp.cli(["skip", vpp.selId, vpp.prog.next.id], (rc, res) => { if (res.progress) vpp.prog = res.progress; vpp.lastTake = null; });
    }
    function finish() {
        vpp.cli(["finish", vpp.selId], (rc, res) => {
            if (rc === 0 && res.ok) vpp.say("Learned this voice from " + res.count + " recordings. Obuntu will now know who's speaking.", false);
            else vpp.say(res.error || "Couldn't learn this voice yet.", true);
        });
    }
    function morePrompts() {
        vpp.cli(["more", vpp.selId], (rc, res) => { if (res.progress) vpp.prog = res.progress; vpp.view = "enrol"; focusLater.restart(); });
    }
    function tuneStatus() { vpp.cli(["tune-status", vpp.selId], (rc, res) => { vpp.tune = res || {}; }); }
    function startTune() {
        vpp.cli(["tune", vpp.selId], (rc, res) => { vpp.say(res.message || res.error || "", rc !== 0); vpp.tuneStatus(); });
    }
    function fetchModel() {
        vpp.fetching = true;
        fetchProc.running = false;
        fetchProc.running = true;
    }
    Process {
        id: fetchProc
        command: ["sh", "-c", "obuntu-model-fetch speaker 2>&1; echo \"##rc=$?\""]
        stdout: StdioCollector {
            onStreamFinished: {
                vpp.fetching = false;
                const ok = /##rc=0\s*$/.test(this.text.trim());
                vpp.say(ok ? "Speaker recognition is installed." : "The download didn't work. Check the internet connection and try again later.", !ok);
                vpp.reload();
            }
        }
    }
    FileView {
        path: (Quickshell.env("XDG_RUNTIME_DIR") || "/tmp") + "/obuntu/voice-enrol.json"
        printErrors: false   // optional file: a missing one is normal, not log spam
        watchChanges: vpp.recording
        onFileChanged: reload()
        onLoaded: { try { vpp.level = JSON.parse(text()); } catch (e) {} }
    }
    Timer { interval: 3000; repeat: true; running: vpp.open && vpp.view === "edit" && vpp.tune.state === "running"; onTriggered: vpp.tuneStatus() }

    // ---------- small pieces ----------
    component Chip: Rectangle {
        id: chip
        property string text: ""
        property bool on: false
        signal clicked()
        implicitWidth: chipTxt.implicitWidth + 22
        implicitHeight: 26
        radius: height / 2
        color: on ? Theme.alpha(Theme.c.accent, 0.18) : (chipMa.containsMouse ? Theme.c.surface : "transparent")
        border.width: 1
        border.color: on ? Theme.alpha(Theme.c.accent, 0.5) : Theme.c.border
        activeFocusOnTab: true
        Keys.onPressed: ev => { if (Theme.isActivate(ev)) { chip.clicked(); ev.accepted = true; } }
        Accessible.role: Accessible.RadioButton
        Accessible.name: chip.text
        Accessible.checkable: true
        Accessible.checked: chip.on
        Accessible.onPressAction: chip.clicked()
        FocusRing {}
        Text { id: chipTxt; anchors.centerIn: parent; text: chip.text; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textMd }
        MouseArea { id: chipMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: chip.clicked() }
    }
    component Tag: Rectangle {
        property string text: ""
        property color tone: Theme.c.muted
        implicitWidth: tagTxt.implicitWidth + 12
        implicitHeight: 18
        radius: 9
        color: Theme.alpha(tone, 0.14)
        Text { id: tagTxt; anchors.centerIn: parent; text: parent.text; color: parent.tone; font.family: Theme.font; font.pixelSize: Theme.textSm; font.weight: Font.DemiBold }
    }
    component Label: Text {
        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textMd
        Layout.preferredWidth: 130
    }
    component Note: Text {
        Layout.fillWidth: true; wrapMode: Text.WordWrap
        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.text
    }
    component PermRow: RowLayout {
        id: pr
        property string key: ""
        property string title: ""
        property string hint: ""
        Layout.fillWidth: true
        spacing: 10
        ObToggle {
            label: pr.title
            description: pr.hint
            checked: !!vpp.sel && !!vpp.sel.permissions[pr.key]
            opacity: vpp.sel && vpp.sel.role === "owner" ? 0.5 : 1
            onToggled: {
                if (!vpp.sel) return;
                if (vpp.sel.role === "owner") { vpp.say("The owner can always do everything.", false); return; }
                vpp.setField(pr.key, checked ? "off" : "on", "Saved.");
            }
        }
        ColumnLayout {
            Layout.fillWidth: true
            spacing: 0
            Text { text: pr.title; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.text }
            Text { Layout.fillWidth: true; wrapMode: Text.WordWrap; text: pr.hint; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textMd }
        }
    }

    // Closes on Esc, a click on another monitor or app, another panel opening,
    // focus / workspace changes and password prompts (PopupDismiss).
    PopupDismiss {
        id: dismiss
        name: "VoiceProfiles"
        active: vpp.open
        screen: vpp.screen
        backdrop: false            // full-screen: its own scrim takes outside clicks
        windows: [vpp]
        grab: !vpp.recording
        closeOnFocusChange: !vpp.recording
        onDismissed: vpp.hide()
    }

    // ---------- UI ----------
    MouseArea { anchors.fill: parent; onClicked: if (!vpp.recording) vpp.hide() }
    Rectangle { anchors.fill: parent; color: Theme.scrim }

    Rectangle {
        id: card
        width: Math.min(720, vpp.width - 40)
        height: Math.min(vpp.height - 80, 640)
        anchors.centerIn: parent
        radius: Theme.panelRadius(Theme.radiusLg)
        color: Theme.panelBg
        border.color: Theme.panelBorder
        border.width: 1
        GlassRim { shadow: true }
        MouseArea { anchors.fill: parent }
        Accessible.role: Accessible.Dialog
        Accessible.name: "Voices"
        Keys.onEscapePressed: vpp.back()

        ColumnLayout {
            anchors.fill: parent
            anchors.margins: Theme.pad
            spacing: Theme.gap
            Keys.onEscapePressed: vpp.back()

            // Header
            RowLayout {
                Layout.fillWidth: true
                spacing: Theme.gap
                ObButton {
                    visible: vpp.view !== "list"
                    kind: "ghost"; icon: "󰁍"; text: ""; accessibleName: "Back"
                    implicitWidth: 32
                    onClicked: vpp.back()
                }
                Text {
                    text: vpp.view === "add" ? "Add a voice"
                        : vpp.view === "enrol" ? "Learning " + (vpp.sel ? vpp.sel.display_name : "") + "'s voice"
                        : vpp.view === "edit" ? (vpp.sel ? vpp.sel.display_name : "Voice")
                        : "Voices"
                    color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textLg; font.weight: Font.DemiBold
                    Accessible.role: Accessible.Heading
                    Accessible.name: text
                }
                Item { Layout.fillWidth: true }
                ObButton { kind: "ghost"; icon: "󰅖"; text: ""; accessibleName: "Close"; implicitWidth: 32; onClicked: vpp.hide() }
            }
            Rectangle { Layout.fillWidth: true; height: 1; color: Theme.c.border }

            // ===== list =====
            Flickable {
                visible: vpp.view === "list"
                Layout.fillWidth: true
                Layout.fillHeight: true
                clip: true
                contentHeight: listCol.implicitHeight + 8
                boundsBehavior: Flickable.StopAtBounds
                ColumnLayout {
                    id: listCol
                    width: parent.width
                    spacing: 6
                    Note {
                        text: "Obuntu Voice can learn several people's voices, recognise who is speaking and answer each person their way. "
                            + "People it doesn't know are treated as guests. Recordings and voice data stay on this computer."
                    }
                    // Speaker recognition model
                    RowLayout {
                        visible: vpp.loaded && !vpp.vd.backend.available
                        Layout.fillWidth: true
                        spacing: 8
                        Rectangle { width: 7; height: 7; radius: width / 2; color: Theme.c.yellow }
                        Note {
                            text: "Speaker recognition isn't installed yet, so Obuntu can't tell voices apart. You can still add voices and record them now."
                        }
                        ObButton {
                            kind: "secondary"; icon: "󰇚"
                            text: vpp.fetching ? "Downloading…" : "Download (27 MB)"
                            enabled_: !vpp.fetching
                            onClicked: vpp.fetchModel()
                        }
                    }
                    Text {
                        visible: vpp.loaded && !!vpp.vd.speaker && !!vpp.vd.speaker.display_name
                        text: "Last heard: " + ((vpp.vd.speaker || {}).display_name || "")
                        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textMd
                    }
                    Repeater {
                        model: vpp.vd.profiles || []
                        delegate: Rectangle {
                            id: prow
                            required property var modelData
                            Layout.fillWidth: true
                            implicitHeight: 52
                            radius: Theme.radius
                            color: prMa.containsMouse ? Theme.c.surface : "transparent"
                            MouseArea { id: prMa; anchors.fill: parent; hoverEnabled: true; acceptedButtons: Qt.NoButton }
                            RowLayout {
                                anchors.fill: parent
                                anchors.leftMargin: 10; anchors.rightMargin: 6
                                spacing: 10
                                Rectangle { width: 7; height: 7; radius: width / 2; color: prow.modelData.recognised ? Theme.c.green : Theme.c.border }
                                ColumnLayout {
                                    Layout.fillWidth: true
                                    spacing: 1
                                    RowLayout {
                                        spacing: 6
                                        Text { text: prow.modelData.display_name; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.text; font.weight: Font.Medium }
                                        Tag { text: vpp.roleLabel[prow.modelData.role] || prow.modelData.role; tone: prow.modelData.role === "owner" ? Theme.c.accent : Theme.c.muted }
                                    }
                                    Text {
                                        Layout.fillWidth: true; elide: Text.ElideRight
                                        readonly property var pg: prow.modelData.progress || ({})
                                        text: prow.modelData.recognised
                                              ? "Voice learned from " + prow.modelData.samples + " recordings · replies " + (vpp.styleLabel[prow.modelData.respond.style] || "").toLowerCase()
                                                + (prow.modelData.asr.adapter ? " · speech recognition tuned" : "")
                                              : (pg.total ? "Not learned yet: " + pg.done + " of " + pg.total + " sentences recorded" : "Not learned yet")
                                        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textMd
                                    }
                                }
                                ObButton {
                                    implicitHeight: 28; kind: prow.modelData.recognised ? "ghost" : "secondary"
                                    text: prow.modelData.recognised ? "Record again" : ((prow.modelData.progress || {}).done ? "Continue" : "Start learning")
                                    accessibleName: text + ": " + prow.modelData.display_name
                                    onClicked: vpp.learn(prow.modelData)
                                }
                                ObButton {
                                    implicitHeight: 28; kind: "ghost"; icon: "󰒓"; text: "Settings"
                                    accessibleName: "Settings for " + prow.modelData.display_name
                                    onClicked: vpp.edit(prow.modelData)
                                }
                            }
                        }
                    }
                    Text {
                        visible: vpp.loaded && !(vpp.vd.profiles || []).length
                        text: "No voices yet. Add yours first: the first voice is the owner."
                        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.text
                    }
                    RowLayout {
                        Layout.fillWidth: true
                        Layout.topMargin: 6
                        ObButton { id: addBtn; kind: "primary"; icon: "󰐕"; text: "Add a voice"; onClicked: vpp.startAdd() }
                        Item { Layout.fillWidth: true }
                    }
                }
            }

            // ===== add =====
            ColumnLayout {
                visible: vpp.view === "add"
                Layout.fillWidth: true
                Layout.fillHeight: true
                spacing: 10
                RowLayout {
                    Layout.fillWidth: true
                    Label { text: "Name" }
                    ObField {
                        id: nameField
                        placeholder: "Their name, e.g. Priya"
                        accessibleName: "Name of the person"
                        Connections { target: nameField.input; function onAccepted() { vpp.create(); } }
                    }
                }
                RowLayout {
                    Layout.fillWidth: true
                    visible: (vpp.vd.profiles || []).length > 0
                    Label { text: "Who they are" }
                    Repeater {
                        model: ["member", "guest", "owner"]
                        delegate: Chip {
                            required property var modelData
                            text: vpp.roleLabel[modelData]
                            on: vpp.addRole === modelData
                            onClicked: vpp.addRole = modelData
                        }
                    }
                    Item { Layout.fillWidth: true }
                }
                Note {
                    text: (vpp.vd.profiles || []).length ? vpp.roleHint[vpp.addRole]
                        : "This first voice is the owner: they can do everything and approve what others ask for."
                    Layout.leftMargin: (vpp.vd.profiles || []).length ? 138 : 0
                }
                Note {
                    text: "Next you'll read about 30 short sentences aloud (about two minutes). You can stop and continue later."
                }
                Item { Layout.fillHeight: true }
                RowLayout {
                    Layout.fillWidth: true
                    Item { Layout.fillWidth: true }
                    ObButton { kind: "ghost"; text: "Cancel"; onClicked: vpp.back() }
                    ObButton { kind: "primary"; text: "Continue"; enabled_: !vpp.busy; onClicked: vpp.create() }
                }
            }

            // ===== enrol =====
            ColumnLayout {
                visible: vpp.view === "enrol"
                Layout.fillWidth: true
                Layout.fillHeight: true
                spacing: 10
                // progress
                RowLayout {
                    Layout.fillWidth: true
                    spacing: 10
                    Text {
                        text: vpp.prog.next ? "Sentence " + vpp.prog.next_index + " of " + vpp.prog.total : "All " + vpp.prog.total + " sentences done"
                        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textMd
                    }
                    Rectangle {
                        Layout.fillWidth: true
                        height: 4; radius: 2
                        color: Theme.alpha(Theme.c.fg, 0.08)
                        Accessible.role: Accessible.ProgressBar
                        Accessible.name: vpp.prog.done + " of " + vpp.prog.total + " sentences recorded"
                        Rectangle { width: parent.width * (vpp.prog.total ? vpp.prog.done / vpp.prog.total : 0); height: parent.height; radius: 2; color: Theme.c.fg }
                    }
                }
                Note {
                    text: vpp.prog.next ? "Press Record, then read the sentence in your normal voice. Recording stops by itself when you finish."
                        : "That's everything. Obuntu has learned this voice; you can close this or tune speech recognition in Settings."
                }
                // the prompt
                Rectangle {
                    Layout.fillWidth: true
                    Layout.preferredHeight: 120
                    radius: Theme.radius
                    color: Theme.c.surface
                    border.width: 1
                    border.color: vpp.recording ? Theme.alpha(Theme.c.red, 0.6) : Theme.c.border
                    Text {
                        anchors.fill: parent
                        anchors.margins: 16
                        horizontalAlignment: Text.AlignHCenter
                        verticalAlignment: Text.AlignVCenter
                        wrapMode: Text.WordWrap
                        text: vpp.prog.next ? "“" + vpp.prog.next.text + "”" : "Done"
                        color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textXl
                        Accessible.role: Accessible.StaticText
                        Accessible.name: vpp.prog.next ? "Read aloud: " + vpp.prog.next.text : "All sentences done"
                    }
                }
                // live level
                RowLayout {
                    Layout.fillWidth: true
                    spacing: 10
                    Row {
                        spacing: 2
                        Layout.preferredHeight: 28
                        Accessible.role: Accessible.ProgressBar
                        Accessible.name: "Microphone level"
                        Repeater {
                            model: 24
                            Rectangle {
                                required property int index
                                readonly property var lv: vpp.recording ? (vpp.level.levels || []) : []
                                readonly property real v: lv.length ? (lv[Math.max(0, lv.length - 24 + index)] || 0) : 0
                                width: 3
                                height: 4 + Math.min(1, v) * 22
                                radius: 1.5
                                anchors.verticalCenter: parent.verticalCenter
                                color: v > 0.92 ? Theme.c.yellow : Theme.alpha(Theme.c.fg, 0.3 + Math.min(1, v) * 0.6)
                                Behavior on height { NumberAnimation { duration: Theme.fast } }
                            }
                        }
                    }
                    Text {
                        Layout.fillWidth: true
                        wrapMode: Text.WordWrap
                        text: vpp.recording ? "Listening… read the sentence now"
                            : vpp.lastTake ? (vpp.lastTake.status === "ok" ? "Good take." : "Please record that one again: " + ((vpp.lastTake.quality || {}).problems || []).join("; ") + ".")
                            : ((vpp.prog.last_problem || []).length ? "Last try: " + vpp.prog.last_problem.join("; ") : "")
                        color: vpp.lastTake && vpp.lastTake.status !== "ok" ? Theme.yellowText : Theme.c.muted
                        font.family: Theme.font; font.pixelSize: Theme.textMd
                        Accessible.role: Accessible.StaticText
                        Accessible.name: text
                    }
                }
                Item { Layout.fillHeight: true }
                RowLayout {
                    Layout.fillWidth: true
                    spacing: 8
                    ObButton { kind: "ghost"; text: "Skip this one"; enabled_: !vpp.recording && !!vpp.prog.next && !vpp.busy; onClicked: vpp.skip() }
                    ObButton {
                        kind: "ghost"; text: "Finish now"
                        visible: !!vpp.prog.next && vpp.prog.good >= 5
                        description: "Learn the voice from the sentences recorded so far"
                        enabled_: !vpp.recording && !vpp.busy
                        onClicked: vpp.finish()
                    }
                    Item { Layout.fillWidth: true }
                    ObButton {
                        id: againBtn
                        visible: !!vpp.lastTake && vpp.lastTake.status !== "ok" && !vpp.recording
                        kind: "secondary"; icon: "󰑓"; text: "Record again"
                        onClicked: vpp.record()
                    }
                    ObButton {
                        id: recBtn
                        visible: !!vpp.prog.next && !(vpp.lastTake && vpp.lastTake.status !== "ok" && !vpp.recording)
                        kind: vpp.recording ? "danger" : "primary"
                        icon: vpp.recording ? "󰓛" : "󰍬"
                        text: vpp.recording ? "Stop" : "Record"
                        enabled_: !vpp.busy
                        onClicked: vpp.recording ? vpp.stopRec() : vpp.record()
                    }
                    ObButton {
                        visible: !vpp.prog.next
                        kind: "primary"; text: "Done"
                        onClicked: vpp.back()
                    }
                }
            }

            // ===== edit =====
            Flickable {
                visible: vpp.view === "edit" && !!vpp.sel
                Layout.fillWidth: true
                Layout.fillHeight: true
                clip: true
                contentHeight: editCol.implicitHeight + 8
                boundsBehavior: Flickable.StopAtBounds
                ColumnLayout {
                    id: editCol
                    width: parent.width - 4
                    x: 2
                    spacing: 8
                    RowLayout {
                        Layout.fillWidth: true
                        Label { text: "Name" }
                        ObField {
                            id: editName
                            placeholder: "Name"
                            accessibleName: "Name"
                            Connections { target: editName.input; function onAccepted() { if (editName.text.trim()) vpp.setField("name", editName.text.trim(), "Renamed."); } }
                        }
                        ObButton { kind: "secondary"; text: "Rename"; implicitHeight: 30; onClicked: if (editName.text.trim()) vpp.setField("name", editName.text.trim(), "Renamed.") }
                    }
                    RowLayout {
                        Layout.fillWidth: true
                        Label { text: "Call them" }
                        ObField {
                            id: addressField
                            placeholder: "What Obuntu calls them, e.g. Priya"
                            accessibleName: "What Obuntu calls them"
                            Connections { target: addressField.input; function onAccepted() { vpp.setField("address_as", addressField.text.trim(), "Saved."); } }
                        }
                        ObButton { kind: "secondary"; text: "Save"; implicitHeight: 30; onClicked: vpp.setField("address_as", addressField.text.trim(), "Saved.") }
                    }
                    RowLayout {
                        Layout.fillWidth: true
                        Label { text: "Who they are" }
                        Repeater {
                            model: ["owner", "member", "guest"]
                            delegate: Chip {
                                required property var modelData
                                text: vpp.roleLabel[modelData]
                                on: !!vpp.sel && vpp.sel.role === modelData
                                onClicked: if (!on) vpp.setField("role", modelData, "Now: " + vpp.roleLabel[modelData] + ".")
                            }
                        }
                        Item { Layout.fillWidth: true }
                    }
                    Note { Layout.leftMargin: 138; text: vpp.sel ? vpp.roleHint[vpp.sel.role] : "" }
                    RowLayout {
                        Layout.fillWidth: true
                        Label { text: "Replies" }
                        Repeater {
                            model: [{ id: "short", label: "Short" }, { id: "friendly", label: "Friendly" }, { id: "detailed", label: "Detailed" }]
                            delegate: Chip {
                                required property var modelData
                                text: modelData.label
                                on: !!vpp.sel && vpp.sel.respond.style === modelData.id
                                onClicked: if (!on) vpp.setField("style", modelData.id, "Replies: " + modelData.label.toLowerCase() + ".")
                            }
                        }
                        Item { Layout.fillWidth: true }
                    }
                    RowLayout {
                        Layout.fillWidth: true
                        Label { text: "Answer in" }
                        Repeater {
                            model: [{ id: "auto", label: "Same as asked" }, { id: "en", label: "English" }, { id: "de", label: "Deutsch" }, { id: "fr", label: "Français" },
                                    { id: "es", label: "Español" }, { id: "hi", label: "हिन्दी" }, { id: "pt", label: "Português" }]
                            delegate: Chip {
                                required property var modelData
                                text: modelData.label
                                on: !!vpp.sel && vpp.sel.respond.language === modelData.id
                                onClicked: if (!on) vpp.setField("language", modelData.id, "Saved.")
                            }
                        }
                        Item { Layout.fillWidth: true }
                    }
                    Text { Layout.topMargin: 6; text: "Without the owner's OK, this person may…"; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.text; font.weight: Font.DemiBold }
                    PermRow { key: "allow_sensitive"; title: "Send, buy, post or delete"; hint: "Messages, emails, orders, payments, posts and deleting things." }
                    PermRow { key: "allow_pilot"; title: "Give Pilot tasks"; hint: "Let Pilot work on the computer for them." }
                    PermRow { key: "allow_settings"; title: "Change settings"; hint: "Wi-Fi, Bluetooth, theme, Do not disturb and similar." }
                    Note { text: "Anything not allowed shows an approval card for the owner, who can click Approve or say \"approve\"." }

                    Text { Layout.topMargin: 6; text: "Their words"; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.text; font.weight: Font.DemiBold }
                    RowLayout {
                        Layout.fillWidth: true
                        ObField {
                            id: vocabField
                            placeholder: "Names and words they use, separated by commas"
                            accessibleName: "Their own words, separated by commas"
                            Connections { target: vocabField.input; function onAccepted() { vpp.setField("vocab", vocabField.text, "Saved their words."); } }
                        }
                        ObButton { kind: "secondary"; text: "Save"; implicitHeight: 30; onClicked: vpp.setField("vocab", vocabField.text, "Saved their words.") }
                    }

                    Text { Layout.topMargin: 6; text: "Their voice"; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.text; font.weight: Font.DemiBold }
                    Note {
                        text: !vpp.sel ? "" : vpp.sel.recognised ? "Learned from " + vpp.sel.samples + " recordings." : "Not learned yet: record the sentences first."
                    }
                    RowLayout {
                        Layout.fillWidth: true
                        spacing: 8
                        ObButton { kind: "secondary"; icon: "󰍬"; text: vpp.sel && vpp.sel.recognised ? "Record again" : "Record sentences"; onClicked: vpp.learn(vpp.sel) }
                        ObButton { kind: "ghost"; text: "Record 40 more"; description: "More recordings make speech recognition tuning possible"; onClicked: vpp.morePrompts() }
                        Item { Layout.fillWidth: true }
                    }
                    RowLayout {
                        Layout.fillWidth: true
                        spacing: 8
                        ObButton {
                            kind: "secondary"; icon: "󰑓"
                            text: vpp.tune.state === "running" ? "Tuning…" : "Tune speech recognition to this voice"
                            description: "Runs in the background; only kept if it makes fewer mistakes on sentences it has not heard"
                            enabled_: vpp.tune.state !== "running" && !vpp.busy
                            onClicked: vpp.startTune()
                        }
                        Item { Layout.fillWidth: true }
                    }
                    Note {
                        text: vpp.tune.message ? vpp.tune.message
                            + (vpp.tune.wer_before !== undefined && vpp.tune.wer_after !== undefined
                               ? " Mistakes on sentences it hadn't heard: " + Math.round(vpp.tune.wer_before * 100) + "% before, "
                                 + Math.round(vpp.tune.wer_after * 100) + "% after." : "")
                            : (vpp.tune.readiness && !vpp.tune.readiness.ready ? vpp.tune.readiness.message
                               : "Optional. Obuntu learns this person's words and way of saying them from these recordings (a full model copy too when PyTorch is installed), and keeps it only if it understands them better.")
                    }

                    Rectangle { Layout.fillWidth: true; Layout.topMargin: 8; height: 1; color: Theme.c.border }
                    RowLayout {
                        Layout.fillWidth: true
                        spacing: 8
                        ObButton {
                            visible: !vpp.confirmDelete
                            kind: "ghost"; icon: "󰆴"; text: "Delete this voice"
                            onClicked: vpp.confirmDelete = true
                        }
                        Note {
                            visible: vpp.confirmDelete
                            text: "Delete " + (vpp.sel ? vpp.sel.display_name : "") + "'s voice, recordings and settings from this computer?"
                        }
                        ObButton { visible: vpp.confirmDelete; kind: "ghost"; text: "Keep"; onClicked: vpp.confirmDelete = false }
                        ObButton {
                            visible: vpp.confirmDelete
                            kind: "danger"; text: "Delete"
                            onClicked: vpp.cli(["delete", vpp.selId], (rc, res) => {
                                vpp.confirmDelete = false;
                                vpp.say(rc === 0 ? "Deleted. Nothing of that voice is left on this computer." : (res.error || "Couldn't delete it."), rc !== 0);
                                if (rc === 0) { vpp.view = "list"; focusLater.restart(); }
                            })
                        }
                        Item { Layout.fillWidth: true }
                    }
                }
            }

            // toast
            Text {
                Layout.fillWidth: true
                visible: vpp.toast !== ""
                wrapMode: Text.WordWrap
                text: vpp.toast
                color: vpp.toastBad ? Theme.redText : Theme.c.fg
                font.family: Theme.font; font.pixelSize: Theme.textMd
                Accessible.role: Accessible.AlertMessage
                Accessible.name: text
            }
        }
    }
}
