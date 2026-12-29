import Quickshell
import Quickshell.Io
import QtQuick
import QtQuick.Layouts
import qs.controls
import qs.theme

// Security Center: every security area of this computer in plain words. What is fine, what Obuntu is handling in the
// background, what needs you, and for each fix exactly what it will change before you approve it.
// Its own app and process (security-center.qml, `obuntu-security center open [AREA]`): closing the window ends it,
// so it uses no memory while closed. Data: `obuntu-security center --json` (security/center.py). Fixes run
// `obuntu-security fix-all --only ID` (or all of them), which asks for the admin password through Obuntu's own card.
FloatingWindow {
    id: sc

    property bool open: Quickshell.env("OBUNTU_SECURITY_AREA") !== ""
    property string area: Quickshell.env("OBUNTU_SECURITY_AREA") || "overview"
    property var rep: null
    property bool loading: false
    property string error: ""
    property string expanded: ""          // the finding id whose details are open
    property var pending: null            // { ids: [..], title, changes: [..], commands: [..], step: confirm|running|done, out, code }
    property bool showCommands: false

    title: "Security Center"
    visible: open
    color: Theme.windowBg
    surfaceFormat.opaque: !Theme.isGlass
    implicitWidth: 1000
    implicitHeight: 700
    minimumSize: Qt.size(680, 480)
    onVisibleChanged: {
        if (!visible && open) open = false;
        if (!visible && Quickshell.env("OBUNTU_SECURITY_QUIT_ON_CLOSE") === "1") Qt.quit();
    }
    onOpenChanged: if (open) sc.reload(false)

    readonly property var areaList: sc.rep ? sc.rep.areas : []
    readonly property var current: sc.areaList.find(a => a.id === sc.area) || null
    readonly property var order: ["action", "auto", "info", "ok"]
    // The overview starts with what needs you and what Obuntu is handling, from every area, before the area tiles
    readonly property var overviewItems: {
        const out = [];
        for (const a of sc.areaList) for (const f of a.findings) if (f.state === "action" || f.state === "auto") out.push(f);
        return out.sort((x, y) => sc.order.indexOf(x.state) - sc.order.indexOf(y.state));
    }
    readonly property var shownFindings: sc.area === "overview" ? sc.overviewItems
        : (sc.current ? sc.current.findings.slice().sort((a, b) => sc.order.indexOf(a.state) - sc.order.indexOf(b.state)) : [])
    function stateColor(s) { return s === "action" ? Theme.c.yellow : s === "auto" ? Theme.c.accent : s === "info" ? Theme.c.muted : Theme.c.green; }
    function stateText(s) { return s === "action" ? Theme.yellowText : s === "auto" ? Theme.c.accent : s === "info" ? Theme.c.muted : Theme.greenText; }
    function stateIcon(s) { return s === "action" ? "󰀦" : s === "auto" ? "󰑐" : s === "info" ? "󰋼" : "󰄬"; }
    function stateWord(s) { return s === "action" ? "Needs you" : s === "auto" ? "Obuntu is on it" : s === "info" ? "Note" : "All good"; }

    function show(a) { sc.area = a && a !== "" ? a : sc.area; if (sc.open) sc.reload(true); else sc.open = true; }
    property int serial: 0
    property bool checking: false          // a fresh system check runs behind what is shown
    // Opening shows the last background check at once (--cached, well under a second), then checks again behind it.
    // "Check again" skips straight to the fresh check (~6 s), keeping the current report on screen meanwhile.
    function reload(fresh) {
        sc.serial++;
        loader.running = false;
        loader.forSerial = sc.serial;
        loader.fresh = !!fresh;
        sc.loading = !sc.rep;
        sc.checking = loader.fresh;
        sc.error = "";
        loader.command = ["obuntu-security", "center", "--json"].concat(loader.fresh ? [] : ["--cached"]);
        loader.running = true;
    }
    Process {
        id: loader
        property int forSerial: 0
        property bool fresh: false
        stdout: StdioCollector {
            onStreamFinished: {
                if (loader.forSerial !== sc.serial) return;          // an older check that was replaced
                sc.loading = false;
                let ok = false;
                try { const d = JSON.parse(text); if (d && d.areas) { sc.rep = d; ok = true; } } catch (e) {}
                if (!ok && !sc.rep) sc.error = "The security report could not be read.";
                if (!loader.fresh) Qt.callLater(() => sc.reload(true));   // now the fresh check, behind the shown one
                else sc.checking = false;
            }
        }
        onExited: code => {
            if (code !== 0 && loader.forSerial === sc.serial) {
                sc.loading = false; sc.checking = false;
                if (!sc.rep) sc.error = "The security report could not be read.";
            }
        }
    }

    // ---- fixes: confirm (what will change) -> run -> done
    function allFixes() {
        const out = [];
        for (const a of sc.areaList) for (const f of a.findings) if (f.state === "action" && f.fix) out.push(f);
        return out;
    }
    function askFix(list, title) {
        if (!list.length) return;
        let changes = [], commands = [];
        for (const f of list) { changes = changes.concat(f.fix.changes); commands = commands.concat(f.fix.commands); }
        sc.pending = { ids: list.map(f => f.fix.id), title: title, changes: changes, commands: commands, step: "confirm", out: "", code: 0 };
        sc.showCommands = false;
    }
    function runFix() {
        const p = sc.pending;
        let argv = ["obuntu-security", "fix-all"];
        for (const id of p.ids) argv = argv.concat(["--only", id]);
        p.step = "running"; p.out = "";
        sc.pending = Object.assign({}, p);
        runner.command = argv;
        runner.running = true;
    }
    Process {
        id: runner
        stdout: SplitParser { onRead: line => { if (sc.pending) { sc.pending.out = (sc.pending.out + line + "\n").slice(-3000); sc.pending = Object.assign({}, sc.pending); } } }
        stderr: SplitParser { onRead: line => { if (sc.pending) { sc.pending.out = (sc.pending.out + line + "\n").slice(-3000); sc.pending = Object.assign({}, sc.pending); } } }
        onExited: code => { if (sc.pending) { sc.pending.step = "done"; sc.pending.code = code; sc.pending = Object.assign({}, sc.pending); } }
    }
    function closePending() {
        if (sc.pending && sc.pending.step === "running") return;
        const refresh = sc.pending && sc.pending.step === "done";
        sc.pending = null;
        if (refresh) sc.reload(true);
    }

    RowLayout {
        anchors.fill: parent
        spacing: 0

        // ---- areas
        Rectangle {
            Layout.fillHeight: true
            Layout.preferredWidth: 248
            color: Theme.c.surface
            ColumnLayout {
                anchors.fill: parent
                anchors.margins: Theme.space3
                spacing: Theme.space1
                Text {
                    text: "Security Center"
                    color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textLg; font.weight: Font.DemiBold
                    Layout.bottomMargin: Theme.space2
                    Accessible.role: Accessible.Heading; Accessible.name: text
                }
                ObRow {
                    icon: "󰒃"
                    label: "Overview"
                    sublabel: sc.rep ? sc.rep.headline : ""
                    selected: sc.area === "overview"
                    onClicked: { sc.area = "overview"; sc.expanded = ""; }
                }
                Repeater {
                    model: sc.areaList
                    delegate: ObRow {
                        required property var modelData
                        icon: modelData.icon
                        label: modelData.title
                        sublabel: modelData.summary
                        tint: modelData.state === "action" ? Theme.yellowText : Theme.c.fg
                        selected: sc.area === modelData.id
                        onClicked: { sc.area = modelData.id; sc.expanded = ""; }
                    }
                }
                Item { Layout.fillHeight: true }
                Text {
                    Layout.fillWidth: true
                    visible: !!sc.rep
                    wrapMode: Text.WordWrap
                    text: sc.rep ? (sc.rep.background.updates_auto
                                    ? "Automatic security updates are on" + (sc.rep.background.next_run_text ? " · next check " + sc.rep.background.next_run_text : "")
                                    : "Automatic security updates are off")
                                 : ""
                    color: sc.rep && sc.rep.background.updates_auto ? Theme.c.muted : Theme.yellowText
                    font.family: Theme.font; font.pixelSize: Theme.textSm
                    Accessible.role: Accessible.StaticText; Accessible.name: text
                }
            }
        }

        // ---- content
        Item {
            Layout.fillWidth: true
            Layout.fillHeight: true

            ColumnLayout {
                anchors.fill: parent
                anchors.margins: Theme.space4
                spacing: Theme.space3

                RowLayout {
                    Layout.fillWidth: true
                    spacing: Theme.space2
                    ColumnLayout {
                        Layout.fillWidth: true
                        spacing: 2
                        Text {
                            text: sc.area === "overview" ? (sc.rep ? sc.rep.headline : "Security") : (sc.current ? sc.current.title : "")
                            color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textXl; font.weight: Font.DemiBold
                            Accessible.role: Accessible.Heading; Accessible.name: text
                        }
                        Text {
                            Layout.fillWidth: true
                            text: sc.area === "overview" ? (sc.rep ? sc.rep.subline : "") : (sc.current ? sc.current.summary : "")
                            color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.text; wrapMode: Text.WordWrap
                            Accessible.role: Accessible.StaticText; Accessible.name: text
                        }
                    }
                    ObButton {
                        visible: sc.allFixes().length > 1 && sc.area === "overview"      // with one, its own Fix button is right below
                        text: "Fix all " + sc.allFixes().length
                        icon: "󰁨"
                        kind: "primary"
                        onClicked: sc.askFix(sc.allFixes(), "Fix everything that can be fixed")
                    }
                    ObButton { text: sc.checking ? "Checking…" : "Check again"; icon: "󰑐"; kind: "ghost"; enabled_: !sc.checking; onClicked: sc.reload(true) }
                }

                // restart banner
                Rectangle {
                    Layout.fillWidth: true
                    visible: !!sc.rep && sc.rep.reboot.required
                    implicitHeight: rbRow.implicitHeight + 2 * Theme.space3
                    radius: Theme.radiusMd
                    color: Theme.alpha(Theme.c.yellow, 0.12)
                    border.width: 1; border.color: Theme.alpha(Theme.c.yellow, 0.5)
                    RowLayout {
                        id: rbRow
                        anchors.fill: parent; anchors.margins: Theme.space3
                        spacing: Theme.space3
                        Text { text: "󰜉"; color: Theme.yellowText; font.family: Theme.mono; font.pixelSize: Theme.icon }
                        Text {
                            Layout.fillWidth: true
                            wrapMode: Text.WordWrap
                            text: "Restart to finish installing updates" + (sc.rep && sc.rep.reboot.packages.length ? " (" + sc.rep.reboot.packages.slice(0, 4).join(", ") + ")" : "") + ". Save your work first."
                            color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.text
                            Accessible.role: Accessible.StaticText; Accessible.name: text
                        }
                    }
                }

                ObState { visible: sc.loading && !sc.rep; kind: "loading"; title: "Checking this computer" }
                ObState { visible: !sc.loading && sc.error !== ""; kind: "error"; title: sc.error; action: "Try again"; onActivated: sc.reload(true) }

                Flickable {
                    id: scroller
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    visible: !!sc.rep
                    clip: true
                    contentHeight: body.implicitHeight
                    boundsBehavior: Flickable.StopAtBounds
                    ColumnLayout {
                        id: body
                        width: scroller.width
                        spacing: Theme.space2

                        Text {
                            visible: sc.area === "overview" && sc.overviewItems.length === 0
                            Layout.fillWidth: true
                            text: "Nothing needs you, and nothing is waiting. Every area is checked below."
                            color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.text; wrapMode: Text.WordWrap
                            Accessible.role: Accessible.StaticText; Accessible.name: text
                        }
                        // The findings: an area's, or (overview) what needs you and what Obuntu is handling everywhere
                        Repeater {
                            model: sc.shownFindings
                            delegate: Rectangle {
                                id: card
                                required property var modelData
                                readonly property bool isOpen: sc.expanded === modelData.id + modelData.title
                                Layout.fillWidth: true
                                implicitHeight: cardCol.implicitHeight + 2 * Theme.space3
                                radius: Theme.radiusMd
                                color: Theme.c.surface
                                border.width: 1
                                border.color: modelData.state === "action" ? Theme.alpha(Theme.c.yellow, 0.6) : Theme.c.border
                                Accessible.role: Accessible.ListItem
                                Accessible.name: sc.stateWord(modelData.state) + ": " + modelData.title + (modelData.text ? ". " + modelData.text : "")
                                ColumnLayout {
                                    id: cardCol
                                    anchors.left: parent.left; anchors.right: parent.right; anchors.top: parent.top
                                    anchors.margins: Theme.space3
                                    spacing: Theme.space2
                                    RowLayout {
                                        Layout.fillWidth: true
                                        spacing: Theme.space3
                                        Text { Layout.alignment: Qt.AlignTop; Layout.preferredWidth: Theme.icon + 4; horizontalAlignment: Text.AlignHCenter; text: sc.stateIcon(card.modelData.state); color: sc.stateText(card.modelData.state); font.family: Theme.mono; font.pixelSize: Theme.icon }
                                        ColumnLayout {
                                            Layout.fillWidth: true
                                            spacing: 2
                                            Text { Layout.fillWidth: true; text: card.modelData.title; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.text; font.weight: Font.DemiBold; wrapMode: Text.WordWrap }
                                            Text {
                                                Layout.fillWidth: true
                                                text: card.modelData.text !== "" ? card.modelData.text : sc.stateWord(card.modelData.state)
                                                color: card.modelData.state === "ok" ? Theme.c.muted : sc.stateText(card.modelData.state)
                                                font.family: Theme.font; font.pixelSize: Theme.textSm; wrapMode: Text.WordWrap
                                                Accessible.role: Accessible.StaticText; Accessible.name: text
                                            }
                                        }
                                        ObButton {
                                            visible: card.modelData.state === "action" && !!card.modelData.fix
                                            text: "Fix"
                                            kind: "primary"
                                            onClicked: sc.askFix([card.modelData], card.modelData.fix ? card.modelData.fix.label : "")
                                        }
                                        ObButton {
                                            visible: card.modelData.state === "auto" && !!card.modelData.fix
                                            text: "Do it now"
                                            kind: "secondary"
                                            onClicked: sc.askFix([card.modelData], card.modelData.fix ? card.modelData.fix.label : "")
                                        }
                                        ObButton {
                                            text: card.isOpen ? "Less" : "Details"
                                            kind: "ghost"
                                            onClicked: sc.expanded = card.isOpen ? "" : card.modelData.id + card.modelData.title
                                        }
                                    }
                                    // details: why it matters, what was seen, what the fix changes, what to do by hand
                                    ColumnLayout {
                                        visible: card.isOpen
                                        Layout.fillWidth: true
                                        Layout.leftMargin: Theme.icon + Theme.space3
                                        spacing: Theme.space2
                                        Text { visible: card.modelData.why !== ""; Layout.fillWidth: true; text: card.modelData.why; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textSm; wrapMode: Text.WordWrap }
                                        Text {
                                            visible: card.modelData.detail !== ""
                                            Layout.fillWidth: true
                                            text: card.modelData.detail
                                            color: Theme.c.muted; font.family: Theme.mono; font.pixelSize: Theme.textXs; wrapMode: Text.Wrap
                                        }
                                        Text { visible: !!card.modelData.fix; text: "What the fix changes"; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textSm; font.weight: Font.DemiBold }
                                        Repeater {
                                            model: card.modelData.fix ? card.modelData.fix.changes : []
                                            delegate: Text { required property var modelData; Layout.fillWidth: true; text: "•  " + modelData; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textSm; wrapMode: Text.WordWrap }
                                        }
                                        Text {
                                            visible: card.modelData.manual !== ""
                                            Layout.fillWidth: true
                                            text: "What you can do: " + card.modelData.manual
                                            color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textSm; wrapMode: Text.WordWrap
                                        }
                                    }
                                }
                            }
                        }
                        // Overview: one tile per area, after what needs you
                        Text {
                            visible: sc.area === "overview"
                            Layout.topMargin: Theme.space2
                            text: "Every area"
                            color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; font.weight: Font.DemiBold
                        }
                        GridLayout {
                            visible: sc.area === "overview"
                            Layout.fillWidth: true
                            columns: Math.max(1, Math.floor(scroller.width / 300))
                            columnSpacing: Theme.space2; rowSpacing: Theme.space2
                            Repeater {
                                model: sc.area === "overview" ? sc.areaList : []
                                delegate: Rectangle {
                                    id: tile
                                    required property var modelData
                                    Layout.fillWidth: true
                                    implicitHeight: 76
                                    radius: Theme.radiusMd
                                    color: tileMa.containsMouse ? Theme.alpha(Theme.c.accent, 0.08) : Theme.c.surface
                                    border.width: 1
                                    border.color: modelData.state === "action" ? Theme.alpha(Theme.c.yellow, 0.6) : Theme.c.border
                                    Accessible.role: Accessible.Button
                                    Accessible.name: modelData.title + ": " + modelData.summary
                                    RowLayout {
                                        anchors.fill: parent; anchors.margins: Theme.space3
                                        spacing: Theme.space3
                                        Item {
                                            Layout.preferredWidth: 32; Layout.preferredHeight: 32
                                            Text { anchors.centerIn: parent; text: tile.modelData.icon; color: sc.stateText(tile.modelData.state); font.family: Theme.mono; font.pixelSize: 22 }
                                        }
                                        ColumnLayout {
                                            Layout.fillWidth: true
                                            spacing: 2
                                            Text { Layout.fillWidth: true; text: modelData.title; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.text; font.weight: Font.DemiBold; elide: Text.ElideRight }
                                            Text { Layout.fillWidth: true; text: modelData.summary; color: sc.stateText(modelData.state); font.family: Theme.font; font.pixelSize: Theme.textSm; elide: Text.ElideRight }
                                        }
                                    }
                                    MouseArea { id: tileMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: sc.area = tile.modelData.id }
                                }
                            }
                        }

                        Item { Layout.preferredHeight: Theme.space4 }
                    }
                }
            }

            // ---- confirm / running / done, over the content
            Rectangle {
                anchors.fill: parent
                visible: sc.pending !== null
                color: Theme.scrim
                MouseArea { anchors.fill: parent; hoverEnabled: true; onClicked: sc.closePending() }
                Rectangle {
                    anchors.centerIn: parent
                    width: Math.min(parent.width - 2 * Theme.space4, 560)
                    implicitHeight: pCol.implicitHeight + 2 * Theme.space4
                    radius: Theme.radiusLg
                    color: Theme.c.bg
                    border.width: 1; border.color: Theme.c.border
                    MouseArea { anchors.fill: parent }
                    ColumnLayout {
                        id: pCol
                        anchors.left: parent.left; anchors.right: parent.right; anchors.top: parent.top
                        anchors.margins: Theme.space4
                        spacing: Theme.space2
                        Text {
                            Layout.fillWidth: true
                            text: !sc.pending ? "" : sc.pending.step === "confirm" ? sc.pending.title
                                  : sc.pending.step === "running" ? "Fixing…" : sc.pending.code === 0 ? "Done" : "Not everything worked"
                            color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textLg; font.weight: Font.DemiBold; wrapMode: Text.WordWrap
                            Accessible.role: Accessible.Heading; Accessible.name: text
                        }
                        Text {
                            visible: !!sc.pending && sc.pending.step === "confirm"
                            text: "This will:"
                            color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                        }
                        Repeater {
                            model: sc.pending && sc.pending.step === "confirm" ? sc.pending.changes : []
                            delegate: Text { required property var modelData; Layout.fillWidth: true; text: "•  " + modelData; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.text; wrapMode: Text.WordWrap
                                             Accessible.role: Accessible.StaticText; Accessible.name: modelData }
                        }
                        Text {
                            visible: !!sc.pending && sc.pending.step === "confirm"
                            Layout.fillWidth: true
                            text: "Obuntu asks for your admin password first."
                            color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; wrapMode: Text.WordWrap
                        }
                        ObButton {
                            visible: !!sc.pending && sc.pending.step === "confirm"
                            text: sc.showCommands ? "Hide the commands" : "Show the commands"
                            kind: "ghost"
                            onClicked: sc.showCommands = !sc.showCommands
                        }
                        Text {
                            visible: !!sc.pending && (sc.pending.step === "confirm" && sc.showCommands)
                            Layout.fillWidth: true
                            text: sc.pending ? sc.pending.commands.join("\n") : ""
                            color: Theme.c.muted; font.family: Theme.mono; font.pixelSize: Theme.textXs; wrapMode: Text.WrapAnywhere
                        }
                        Text {
                            visible: !!sc.pending && sc.pending.step !== "confirm"
                            Layout.fillWidth: true
                            Layout.maximumHeight: 220
                            clip: true
                            text: sc.pending ? sc.pending.out.split("\n").slice(-12).join("\n") : ""
                            color: Theme.c.muted; font.family: Theme.mono; font.pixelSize: Theme.textXs; wrapMode: Text.WrapAnywhere
                        }
                        RowLayout {
                            Layout.fillWidth: true
                            Layout.topMargin: Theme.space2
                            spacing: Theme.space2
                            Item { Layout.fillWidth: true }
                            ObButton {
                                visible: !!sc.pending && sc.pending.step === "confirm"
                                text: "Cancel"; kind: "ghost"
                                onClicked: sc.closePending()
                            }
                            ObButton {
                                visible: !!sc.pending && sc.pending.step === "confirm"
                                text: "Fix now"; kind: "primary"
                                onClicked: sc.runFix()
                            }
                            ObButton {
                                visible: !!sc.pending && sc.pending.step === "done"
                                text: "Close"; kind: "primary"
                                onClicked: sc.closePending()
                            }
                        }
                    }
                }
            }
        }
    }

    Shortcut { sequences: ["Escape"]; onActivated: { if (sc.pending) sc.closePending(); else sc.open = false; } }

    IpcHandler {
        target: "security"
        function open(area: string): void { sc.show(area); }
        function close(): void { sc.open = false; }
        function area(): string { return sc.open ? sc.area : ""; }
        function fixall(): void { sc.askFix(sc.allFixes(), "Fix everything that can be fixed"); }
        function cancel(): void { sc.closePending(); }
        function confirm(): void { if (sc.pending && sc.pending.step === "confirm") sc.runFix(); }
        // "<open>|<area>|<loading>|<areas>|<pending step>"
        function state(): string {
            return [sc.open, sc.area, sc.loading, sc.areaList.length, sc.pending ? sc.pending.step : ""].join("|");
        }
    }
}
