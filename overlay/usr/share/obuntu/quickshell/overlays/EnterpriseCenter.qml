import Quickshell
import Quickshell.Io
import QtQuick
import QtQuick.Layouts
import qs.controls
import qs.theme

// Enterprise Center (`obuntu-enterprise center [section]`): everything about being managed by an organisation,
// for people and for IT, in one window. A normal window (xdg toplevel, app id dev.obuntu.enterprise from center.qml):
// it shows in the dock with its own icon, can be minimised, moved, tiled and closed like any app.
// It only draws what `obuntu-enterprise center data SECTION [--admin] --json` returns and runs the actions that
// document lists. Changes go through pkexec, so the system's approval card asks (this window never sees a password).
// Standard view: your own state. Admin view: the same sections plus the controls for IT (policy plan/apply/rollback,
// directory users, devices, certificate authorities). Scriptable: qs -p center.qml ipc call center open|section|admin|state|act|confirm|answer|cancel|close
FloatingWindow {
    id: ec

    property bool open: Quickshell.env("OBUNTU_CENTER_SECTION") !== ""
    property string section: Quickshell.env("OBUNTU_CENTER_SECTION") || "overview"
    property bool adminView: false
    property var doc: null              // the current section's document
    property bool loading: false
    property string error: ""
    property int serial: 0
    property var pending: null          // an action in progress: { action, step: ask|confirm|run|done, arg, out, code }
    property bool isAdminUser: false

    readonly property var sections: [
        { id: "overview", title: "Overview", icon: "󰕮" },
        { id: "join", title: "Join or leave", icon: "󰌘" },
        { id: "policy", title: "Policy and permissions", icon: "󰒃" },
        { id: "compliance", title: "Compliance", icon: "󰄬" },
        { id: "devices", title: "Devices", icon: "󰟀" },
        { id: "users", title: "Users and groups", icon: "󰡉" },
        { id: "updates", title: "Updates", icon: "󰚰" },
        { id: "network", title: "Network and access", icon: "󰛳" },
        { id: "remote", title: "Remote support", icon: "󰢹" },
        { id: "apps", title: "Apps", icon: "󰀻" },
        { id: "diagnostics", title: "Diagnostics", icon: "󰱽" }
    ]
    function validSection(s) { return ec.sections.some(x => x.id === s); }
    function toneColor(state) {
        return state === "ok" ? Theme.c.green : state === "warn" ? Theme.c.yellow : state === "bad" ? Theme.c.red : Theme.c.muted;
    }
    function toneText(state) {
        return state === "ok" ? Theme.greenText : state === "warn" ? Theme.yellowText : state === "bad" ? Theme.redText : Theme.c.muted;
    }

    // ---- window ----
    title: "Enterprise Center"
    visible: open
    color: Theme.windowBg
    surfaceFormat.opaque: !Theme.isGlass
    implicitWidth: 1000
    implicitHeight: 700
    minimumSize: Qt.size(640, 460)
    onVisibleChanged: {
        if (!visible && open) open = false;
        if (!visible && Quickshell.env("OBUNTU_CENTER_QUIT_ON_CLOSE") === "1") Qt.quit();     // closing the window ends the process: 0 MB idle
    }
    onOpenChanged: { Theme.ringHidden = open; if (open) ec.reload(); }

    function show(s) {
        if (ec.validSection(s)) ec.section = s;
        ec.pending = null;
        ec.open = true;
        ec.reload();
        sideTimer.restart();
    }
    function setSection(s) { if (ec.validSection(s) && s !== ec.section) { ec.section = s; ec.pending = null; ec.reload(); } }
    function setAdmin(on) { if (on !== ec.adminView) { ec.adminView = on; ec.pending = null; ec.reload(); } }
    function reload() {
        ec.serial++;
        loader.running = false;
        ec.loading = true;
        ec.error = "";
        loader.forSerial = ec.serial;
        loader.command = ["obuntu-enterprise", "center", "data", ec.section].concat(ec.adminView ? ["--admin"] : []).concat(["--json"]);
        loader.running = true;
    }
    Timer { id: sideTimer; interval: 120; onTriggered: sideRep.focusCurrent() }

    Process {
        id: loader
        property int forSerial: 0
        stdout: StdioCollector {
            onStreamFinished: {
                if (loader.forSerial !== ec.serial) return;
                ec.loading = false;
                try {
                    const d = JSON.parse(text);
                    if (d && d.groups) { ec.doc = d; ec.isAdminUser = !!d.is_admin; return; }
                } catch (e) {}
                ec.doc = null;
                ec.error = "This section could not be read.";
            }
        }
        onExited: code => { if (code !== 0 && loader.forSerial === ec.serial && ec.loading) { ec.loading = false; ec.doc = null; ec.error = "This section could not be read. Is obuntu-enterprise installed?"; } }
    }

    // ---- actions: ask (one typed argument) -> confirm (the exact command) -> run -> result ----
    function start(a) {
        if (!a) return;
        if (a.admin && !ec.adminView) return;
        ec.pending = { action: a, step: a.ask ? "ask" : (a.confirm ? "confirm" : "run"), arg: "", out: "", code: 0 };
        if (ec.pending.step === "run") ec.runPending();
    }
    function findAction(id) {
        const d = ec.doc;
        if (!d) return null;
        for (const a of d.actions || []) if (a.id === id) return a;
        for (const g of d.groups || []) for (const r of g.rows || []) for (const a of r.actions || []) if (a.id === id) return a;
        return null;
    }
    function argvOf(p) { return p.action.argv.concat(p.arg !== "" ? [p.arg] : []); }
    function commandText(p) { return ec.argvOf(p).join(" "); }
    function advance() {
        const p = ec.pending;
        if (!p) return;
        if (p.step === "ask") {
            const v = (p.arg || "").trim();
            if (v === "" || v.charAt(0) === "-") return;
            p.arg = v;
            p.step = p.action.confirm ? "confirm" : "run";
            ec.pending = p;
            if (p.step === "run") ec.runPending();
        } else if (p.step === "confirm") {
            p.step = "run";
            ec.runPending();
        }
    }
    function runPending() {
        const p = ec.pending;
        const argv = ec.argvOf(p);
        if (p.action.show === "none") { Quickshell.execDetached(argv); ec.pending = null; return; }
        p.step = "running";
        p.out = "";
        ec.pending = p;
        runner.command = argv;
        runner.running = true;
    }
    function cancel() { if (ec.pending && ec.pending.step !== "running") ec.pending = null; }
    function finish() {
        const refresh = ec.pending && ec.pending.code === 0;
        ec.pending = null;
        if (refresh) ec.reload();
    }
    Process {
        id: runner
        stdout: StdioCollector { id: so }
        stderr: StdioCollector { id: se }
        onExited: code => {
            const p = ec.pending;
            if (!p) return;
            const t = (so.text + (se.text ? "\n" + se.text : "")).trim();
            p.out = t.length > 3000 ? "…" + t.slice(-3000) : t;
            p.code = code;
            p.step = "done";
            ec.pending = p;
            doneFocus.restart();
        }
    }
    Timer { id: doneFocus; interval: 60; onTriggered: card.focusFirst() }

    // ---- the window ----
    RowLayout {
        anchors.fill: parent
        spacing: 0

        // Sections
        Rectangle {
            Layout.fillHeight: true
            Layout.preferredWidth: 236
            color: Theme.c.surface
            ColumnLayout {
                anchors.fill: parent
                anchors.margins: Theme.space3
                spacing: Theme.space1
                Text {
                    text: "Enterprise Center"
                    color: Theme.c.fg
                    font.family: Theme.font
                    font.pixelSize: Theme.textLg
                    font.weight: Font.DemiBold
                    Accessible.role: Accessible.Heading
                    Accessible.name: text
                }
                Text {
                    text: ec.adminView ? "Admin view" : "Standard view"
                    color: ec.adminView ? Theme.yellowText : Theme.c.muted
                    font.family: Theme.font
                    font.pixelSize: Theme.textSm
                    Layout.bottomMargin: Theme.space2
                }
                Repeater {
                    id: sideRep
                    model: ec.sections
                    function focusCurrent() {
                        for (let i = 0; i < count; i++) { const it = itemAt(i); if (it && it.modelData.id === ec.section) { it.forceActiveFocus(Qt.TabFocusReason); return; } }
                    }
                    delegate: ObRow {
                        required property var modelData
                        icon: modelData.icon
                        label: modelData.title
                        selected: modelData.id === ec.section
                        enabled: ec.pending === null
                        onClicked: ec.setSection(modelData.id)
                    }
                }
                Item { Layout.fillHeight: true }
                Text {
                    text: "View"
                    color: Theme.c.muted
                    font.family: Theme.font
                    font.pixelSize: Theme.textSm
                    font.weight: Font.DemiBold
                }
                RowLayout {
                    spacing: Theme.space2
                    ObChip { text: "Standard"; clickable: true; grouped: true; selected: !ec.adminView; tabStop: !ec.adminView; accessibleName: "Standard view"; onClicked: ec.setAdmin(false); onStep: ec.setAdmin(true); onJump: ec.setAdmin(last) }
                    ObChip { text: "Admin"; clickable: true; grouped: true; selected: ec.adminView; tabStop: ec.adminView; tone: "warn"; accessibleName: "Admin view"; onClicked: ec.setAdmin(true); onStep: ec.setAdmin(false); onJump: ec.setAdmin(last) }
                }
                Text {
                    Layout.fillWidth: true
                    visible: ec.adminView
                    wrapMode: Text.WordWrap
                    text: ec.isAdminUser ? "Changes ask for your approval first." : "This account is not an administrator: changes ask for an administrator's approval."
                    color: Theme.c.muted
                    font.family: Theme.font
                    font.pixelSize: Theme.textSm
                }
            }
        }

        // Content
        Item {
            Layout.fillWidth: true
            Layout.fillHeight: true

            ColumnLayout {
                anchors.fill: parent
                anchors.margins: Theme.space4
                spacing: Theme.space3
                enabled: ec.pending === null

                RowLayout {
                    Layout.fillWidth: true
                    spacing: Theme.space2
                    ColumnLayout {
                        Layout.fillWidth: true
                        spacing: 2
                        Text {
                            text: ec.doc ? ec.doc.title : ""
                            color: Theme.c.fg
                            font.family: Theme.font
                            font.pixelSize: Theme.textXl
                            font.weight: Font.DemiBold
                            Accessible.role: Accessible.Heading
                            Accessible.name: text
                        }
                        Text {
                            Layout.fillWidth: true
                            text: ec.doc ? ec.doc.summary : ""
                            color: Theme.c.muted
                            font.family: Theme.font
                            font.pixelSize: Theme.text
                            elide: Text.ElideRight
                        }
                    }
                    ObChip {
                        visible: !!ec.doc && ec.doc.state !== ""
                        text: ec.doc ? (ec.doc.state === "ok" ? "All good" : ec.doc.state === "warn" ? "Needs a look" : ec.doc.state === "bad" ? "Problem" : "Info") : ""
                        tone: ec.doc ? (ec.doc.state === "ok" ? "ok" : ec.doc.state === "warn" ? "warn" : ec.doc.state === "bad" ? "bad" : "neutral") : "neutral"
                    }
                    ObButton { text: "Refresh"; icon: "󰑐"; kind: "ghost"; onClicked: ec.reload() }
                }

                ObState { visible: ec.loading; kind: "loading"; title: "Reading this section" }
                ObState { visible: !ec.loading && ec.error !== ""; kind: "error"; title: ec.error; action: "Try again"; onActivated: ec.reload() }
                ObState {
                    visible: !ec.loading && !!ec.doc && ec.doc.needs !== ""
                    kind: "empty"
                    title: ec.doc ? ec.doc.needs : ""
                    hint: "Update Obuntu, then open this section again."
                }

                Flickable {
                    id: scroller
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    visible: !ec.loading && !!ec.doc
                    clip: true
                    contentHeight: body.implicitHeight
                    boundsBehavior: Flickable.StopAtBounds
                    ColumnLayout {
                        id: body
                        width: scroller.width
                        spacing: Theme.space1

                        // Section-level buttons
                        Flow {
                            Layout.fillWidth: true
                            spacing: Theme.space2
                            visible: ec.doc && (ec.doc.actions || []).length > 0
                            Repeater {
                                model: ec.doc ? ec.doc.actions : []
                                delegate: ObButton {
                                    required property var modelData
                                    text: modelData.label
                                    kind: modelData.kind
                                    onClicked: ec.start(modelData)
                                }
                            }
                        }
                        Text {
                            Layout.fillWidth: true
                            visible: !!ec.doc && ec.doc.hidden_admin > 0
                            wrapMode: Text.WordWrap
                            text: "More options for IT are in the Admin view."
                            color: Theme.c.muted
                            font.family: Theme.font
                            font.pixelSize: Theme.textSm
                        }

                        Repeater {
                            model: ec.doc ? ec.doc.groups : []
                            delegate: ColumnLayout {
                                id: grp
                                required property var modelData
                                Layout.fillWidth: true
                                spacing: 2
                                ObSection { text: grp.modelData.title + (grp.modelData.admin ? "  ·  Admin" : "") }
                                Repeater {
                                    model: grp.modelData.rows
                                    delegate: Rectangle {
                                        id: line
                                        required property var modelData
                                        Layout.fillWidth: true
                                        implicitHeight: Math.max(Theme.rowH, lineRow.implicitHeight + Theme.space3)
                                        radius: Theme.radiusMd
                                        color: Theme.c.surface
                                        Accessible.role: Accessible.ListItem
                                        Accessible.name: line.modelData.label + (line.modelData.value !== "" ? ", " + line.modelData.value : "")
                                        Accessible.description: line.modelData.detail
                                        RowLayout {
                                            id: lineRow
                                            anchors.fill: parent
                                            anchors.leftMargin: Theme.space3
                                            anchors.rightMargin: Theme.space3
                                            spacing: Theme.space3
                                            Rectangle {
                                                visible: line.modelData.state !== ""
                                                Layout.preferredWidth: Theme.space2
                                                Layout.preferredHeight: Theme.space2
                                                radius: Theme.space1
                                                color: ec.toneColor(line.modelData.state)
                                                Accessible.ignored: true
                                            }
                                            ColumnLayout {
                                                Layout.fillWidth: true
                                                Layout.topMargin: Theme.space1
                                                Layout.bottomMargin: Theme.space1
                                                spacing: 1
                                                Text {
                                                    Layout.fillWidth: true
                                                    text: line.modelData.label
                                                    color: Theme.c.fg
                                                    font.family: Theme.font
                                                    font.pixelSize: Theme.text
                                                    wrapMode: Text.WordWrap
                                                    textFormat: Text.PlainText
                                                }
                                                Text {
                                                    Layout.fillWidth: true
                                                    visible: line.modelData.detail !== ""
                                                    text: line.modelData.detail
                                                    color: Theme.c.muted
                                                    font.family: Theme.font
                                                    font.pixelSize: Theme.textSm
                                                    wrapMode: Text.WordWrap
                                                    textFormat: Text.PlainText
                                                }
                                            }
                                            Text {
                                                Layout.maximumWidth: Math.round(line.width * 0.45)
                                                visible: line.modelData.value !== ""
                                                text: line.modelData.value
                                                color: ec.toneText(line.modelData.state === "" ? "info" : line.modelData.state)
                                                font.family: Theme.font
                                                font.pixelSize: Theme.text
                                                horizontalAlignment: Text.AlignRight
                                                wrapMode: Text.WordWrap
                                                textFormat: Text.PlainText
                                            }
                                            Repeater {
                                                model: line.modelData.actions
                                                delegate: ObButton {
                                                    required property var modelData
                                                    text: modelData.label
                                                    kind: modelData.kind
                                                    onClicked: ec.start(modelData)
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        Item { Layout.preferredHeight: Theme.space4 }
                    }
                }
            }

            // Ask / confirm / result card over the content
            Rectangle {
                anchors.fill: parent
                visible: ec.pending !== null
                color: Theme.scrim
                MouseArea { anchors.fill: parent; hoverEnabled: true; onClicked: ec.cancel() }
                Rectangle {
                    id: card
                    anchors.centerIn: parent
                    width: Math.min(parent.width - 2 * Theme.space5, 520)
                    implicitHeight: cardCol.implicitHeight + 2 * Theme.pad
                    height: implicitHeight
                    radius: Theme.radius
                    color: Theme.c.surface
                    border.width: 1
                    border.color: Theme.c.border
                    Accessible.role: Accessible.Dialog
                    Accessible.name: ec.pending ? ec.pending.action.label : ""
                    function focusFirst() {
                        if (!ec.pending) return;
                        if (ec.pending.step === "ask") askField.input.forceActiveFocus();
                        else okBtn.forceActiveFocus(Qt.TabFocusReason);
                    }
                    onVisibleChanged: if (visible) focusFirst()
                    Keys.onEscapePressed: ec.cancel()
                    MouseArea { anchors.fill: parent }
                    ColumnLayout {
                        id: cardCol
                        anchors.fill: parent
                        anchors.margins: Theme.pad
                        spacing: Theme.space3
                        Text {
                            Layout.fillWidth: true
                            text: !ec.pending ? "" : ec.pending.step === "done" ? (ec.pending.code === 0 ? "Done" : ec.pending.code === 4 ? "Changes found" : "That did not work") : ec.pending.step === "running" ? "Working…" : ec.pending.action.label.replace("…", "")
                            color: ec.pending && ec.pending.step === "done" ? (ec.pending.code === 0 ? Theme.c.fg : ec.pending.code === 4 ? Theme.yellowText : Theme.redText) : Theme.c.fg
                            font.family: Theme.font
                            font.pixelSize: Theme.textLg
                            font.weight: Font.DemiBold
                            Accessible.role: Accessible.Heading
                            Accessible.name: text
                        }
                        ObField {
                            id: askField
                            visible: !!ec.pending && ec.pending.step === "ask"
                            placeholder: ec.pending ? ec.pending.action.ask : ""
                            onTextChanged: if (ec.pending && ec.pending.step === "ask") ec.pending.arg = text
                            input.onAccepted: ec.advance()
                            Connections { target: ec; function onPendingChanged() { if (!ec.pending || ec.pending.step !== "ask") askField.text = ""; } }
                        }
                        Text {
                            Layout.fillWidth: true
                            visible: !!ec.pending && ec.pending.step === "confirm"
                            text: ec.pending ? ec.pending.action.confirm : ""
                            color: Theme.c.fg
                            font.family: Theme.font
                            font.pixelSize: Theme.text
                            wrapMode: Text.WordWrap
                            textFormat: Text.PlainText
                        }
                        Text {
                            Layout.fillWidth: true
                            visible: !!ec.pending && (ec.pending.step === "confirm" || ec.pending.step === "ask")
                            text: ec.pending ? "Command: " + ec.commandText(ec.pending) : ""
                            color: Theme.c.muted
                            font.family: Theme.mono
                            font.pixelSize: Theme.textSm
                            wrapMode: Text.WrapAnywhere
                            textFormat: Text.PlainText
                        }
                        Text {
                            Layout.fillWidth: true
                            visible: !!ec.pending && ec.pending.step === "confirm" && ec.pending.action.admin
                            text: "The system will ask you to approve this."
                            color: Theme.c.muted
                            font.family: Theme.font
                            font.pixelSize: Theme.textSm
                        }
                        Flickable {
                            Layout.fillWidth: true
                            Layout.preferredHeight: Math.min(outText.implicitHeight, 200)
                            visible: !!ec.pending && ec.pending.step === "done" && ec.pending.out !== ""
                            clip: true
                            contentHeight: outText.implicitHeight
                            boundsBehavior: Flickable.StopAtBounds
                            Text {
                                id: outText
                                width: parent.width
                                text: ec.pending ? ec.pending.out : ""
                                color: Theme.c.fg
                                font.family: Theme.mono
                                font.pixelSize: Theme.textSm
                                wrapMode: Text.WrapAnywhere
                                textFormat: Text.PlainText
                            }
                        }
                        RowLayout {
                            Layout.fillWidth: true
                            spacing: Theme.space2
                            Item { Layout.fillWidth: true }
                            ObButton {
                                visible: !!ec.pending && (ec.pending.step === "ask" || ec.pending.step === "confirm")
                                text: "Cancel"
                                kind: "ghost"
                                onClicked: ec.cancel()
                            }
                            ObButton {
                                id: okBtn
                                visible: !!ec.pending && ec.pending.step !== "running"
                                text: !ec.pending ? "" : ec.pending.step === "done" ? "Close" : ec.pending.step === "ask" ? "Next" : (ec.pending.action.kind === "danger" ? "Yes, do it" : "Do it")
                                kind: ec.pending && ec.pending.step !== "done" && ec.pending.action.kind === "danger" ? "danger" : "primary"
                                onClicked: ec.pending && ec.pending.step === "done" ? ec.finish() : ec.advance()
                            }
                        }
                    }
                }
            }
        }
    }

    // Window keys: Ctrl+R reload, Ctrl+1..9 / Ctrl+PageUp/Down move between sections
    Shortcut { sequence: "Ctrl+R"; onActivated: ec.reload() }
    Shortcut { sequence: "Ctrl+PgDown"; onActivated: ec.setSection(ec.sections[Math.min(ec.sections.length - 1, ec.sections.findIndex(s => s.id === ec.section) + 1)].id) }
    Shortcut { sequence: "Ctrl+PgUp"; onActivated: ec.setSection(ec.sections[Math.max(0, ec.sections.findIndex(s => s.id === ec.section) - 1)].id) }

    IpcHandler {
        target: "center"
        function open(section: string): void { ec.show(section); }
        function close(): void { ec.open = false; }
        function section(): string { return ec.open ? ec.section : ""; }
        function admin(on: bool): void { ec.setAdmin(on); }
        // "<open>|<section>|<admin view>|<loading>|<groups>|<rows>|<needs>|<pending step>" and the document as JSON
        function state(): string {
            let rows = 0;
            for (const g of (ec.doc ? ec.doc.groups : [])) rows += g.rows.length;
            return JSON.stringify({ open: ec.open, section: ec.section, admin: ec.adminView, loading: ec.loading, error: ec.error,
                                    groups: ec.doc ? ec.doc.groups.map(g => g.title) : [], rows: rows, needs: ec.doc ? ec.doc.needs : "",
                                    hidden: ec.doc ? ec.doc.hidden_admin : 0, summary: ec.doc ? ec.doc.summary : "",
                                    step: ec.pending ? ec.pending.step : "", out: ec.pending ? ec.pending.out : "", code: ec.pending ? ec.pending.code : 0,
                                    command: ec.pending ? ec.commandText(ec.pending) : "" });
        }
        function act(id: string): bool { const a = ec.findAction(id); if (a) ec.start(a); return !!a; }
        function answer(text: string): void { if (ec.pending) { ec.pending.arg = text; ec.advance(); } }
        function confirm(): void { ec.advance(); }
        function cancel(): void { ec.cancel(); }
        function finish(): void { ec.finish(); }
    }
}
