import Quickshell
import Quickshell.Io
import QtQuick
import QtQuick.Layouts
import qs.controls
import qs.theme

// Privacy & security > Screen sharing: the apps you told Obuntu to share your screen with
// without asking ("Remember for <app>" in the share picker), each with a Forget button, and
// Forget all. Windows and regions are always asked again, so only whole screens are listed.
// Behind it: obuntu-share-picker (list --json, forget APP, forget-all).
ColumnLayout {
    id: ss
    required property var qp
    readonly property bool shown: qp.section === "screenshare"
    Layout.fillWidth: true
    spacing: Theme.space2

    property var apps: []
    property bool loaded: false
    property bool confirmAll: false

    function refresh() { if (!listProc.running) listProc.running = true; }
    onShownChanged: if (shown) { confirmAll = false; refresh(); }
    Process {
        id: listProc
        command: ["obuntu-share-picker", "list", "--json"]
        stdout: StdioCollector { onStreamFinished: { try { ss.apps = JSON.parse(this.text); } catch (e) { ss.apps = []; } ss.loaded = true; } }
    }
    Process { id: forgetProc; onRunningChanged: if (!running) ss.refresh() }
    function forget(app) { forgetProc.command = ["obuntu-share-picker", "forget", app]; forgetProc.running = true; }
    function forgetAll() { confirmAll = false; forgetProc.command = ["obuntu-share-picker", "forget-all"]; forgetProc.running = true; }

    function entryFor(app) {
        if (!app || app.startsWith("exe:")) return null;
        return DesktopEntries.byId(app) || DesktopEntries.heuristicLookup(app);
    }
    function nameOf(app) {
        const e = ss.entryFor(app);
        if (e) return e.name;
        const a = app.startsWith("exe:") ? app.slice(4) : app;
        return a.split(".").pop().replace(/[-_]/g, " ");
    }
    function iconUrl(app) {
        const e = ss.entryFor(app), n = e ? e.icon : "";
        if (!n) return "";
        return n.startsWith("/") ? "file://" + n : (Quickshell.iconPath(n, true) || "");
    }

    RowLayout {
        Layout.fillWidth: true
        Text {
            Layout.fillWidth: true
            text: "Screen sharing"
            color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textLg; font.weight: Font.DemiBold
            Accessible.role: Accessible.Heading
            Accessible.name: text
        }
        ObChip {
            visible: ss.loaded
            text: ss.apps.length === 0 ? "Always asks" : ss.apps.length + (ss.apps.length === 1 ? " app" : " apps")
            selected: true
            tone: ss.apps.length === 0 ? "ok" : "warn"
            accessibleName: "Screen sharing: " + text
        }
    }
    Text {
        Layout.fillWidth: true
        text: "When an app asks to share, you choose a screen, a window or a region. These apps were set to share their screen without asking again."
        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; wrapMode: Text.WordWrap
    }
    Text {
        visible: ss.loaded && ss.apps.length === 0
        Layout.fillWidth: true
        text: "No app may share your screen without asking."
        color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.text
    }
    ObSection { text: "Share without asking"; visible: ss.apps.length > 0 }
    Repeater {
        model: ss.apps
        delegate: RowLayout {
            id: row
            required property var modelData
            Layout.fillWidth: true
            spacing: Theme.space2
            Image {
                id: ic
                Layout.preferredWidth: 24; Layout.preferredHeight: 24
                sourceSize.width: 48; sourceSize.height: 48
                source: ss.iconUrl(row.modelData.app)
                asynchronous: true
                visible: status === Image.Ready
            }
            Text {
                visible: !ic.visible
                Layout.preferredWidth: 24
                horizontalAlignment: Text.AlignHCenter
                text: "󰹑"; color: Theme.c.muted; font.family: Theme.mono; font.pixelSize: Theme.icon
            }
            ColumnLayout {
                Layout.fillWidth: true
                spacing: 0
                Text {
                    Layout.fillWidth: true
                    text: ss.nameOf(row.modelData.app); elide: Text.ElideRight; textFormat: Text.PlainText
                    color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.text
                }
                Text {
                    Layout.fillWidth: true
                    text: "Screen " + row.modelData.screen + (row.modelData.since ? " · since " + row.modelData.since : "")
                    elide: Text.ElideRight; textFormat: Text.PlainText
                    color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs
                }
            }
            ObButton {
                kind: "ghost"; text: "Forget"
                accessibleName: "Forget " + ss.nameOf(row.modelData.app) + ": ask every time"
                onClicked: ss.forget(row.modelData.app)
            }
        }
    }
    RowLayout {
        visible: ss.apps.length > 1
        Layout.fillWidth: true
        Layout.topMargin: Theme.space2
        Item { Layout.fillWidth: true }
        ObButton {
            visible: !ss.confirmAll
            kind: "ghost"; text: "Forget all"
            accessibleName: "Forget all apps: ask every time"
            onClicked: ss.confirmAll = true
        }
        Text { visible: ss.confirmAll; text: "Ask every time for all apps?"; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm }
        ObButton { visible: ss.confirmAll; kind: "ghost"; text: "Cancel"; onClicked: ss.confirmAll = false }
        ObButton { visible: ss.confirmAll; kind: "primary"; text: "Forget all"; accessibleName: "Confirm: forget all apps"; onClicked: ss.forgetAll() }
    }
}
