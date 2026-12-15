import Quickshell
import Quickshell.Wayland
import Quickshell.Io
import QtQuick
import QtQuick.Layouts

// Top bar settings drop-down: show/hide, clock format, battery percentage, world clock,
// notification bell. Right-click an empty part of the bar, or:
//   qs ipc call barsettings toggle      (obuntu-bar settings)
// Settings live in ~/.config/obuntu/bar.json; TopBar.qml reloads them live.
Scope {
    id: bp

    property bool open: false
    property var targetScreen: null
    property var cfg: ({})

    function toggle(scr) {
        if (open && (!scr || targetScreen === scr)) { open = false; return; }
        targetScreen = scr || Quickshell.screens[0];
        open = true;
    }
    function setKey(k, v) {
        const c = Object.assign({}, bp.cfg); c[k] = v; bp.cfg = c;       // instant feedback
        Quickshell.execDetached(["obuntu-bar", "set", k, String(v)]);
    }

    IpcHandler {
        target: "barsettings"
        function toggle(): void { bp.toggle(bp.targetScreen || Quickshell.screens[0]); }
        function open(): void { bp.targetScreen = bp.targetScreen || Quickshell.screens[0]; bp.open = true; }
        function close(): void { bp.open = false; }
    }

    FileView {
        path: Quickshell.env("HOME") + "/.config/obuntu/bar.json"
        watchChanges: true
        onFileChanged: reload()
        onLoaded: { try { bp.cfg = JSON.parse(text()) || {}; } catch (e) {} }
        onLoadFailed: bp.cfg = ({})
    }
    readonly property bool shown: bp.cfg.visible !== false

    component Choice: RowLayout {
        id: ch
        property var options: []        // [{value, label}]
        property string value: ""
        signal picked(string v)
        Layout.fillWidth: true
        spacing: 6
        Repeater {
            model: ch.options
            delegate: Rectangle {
                required property var modelData
                readonly property bool on: ch.value === modelData.value
                Layout.fillWidth: true
                implicitHeight: 28
                radius: 8
                color: on ? Theme.alpha(Theme.c.accent, 0.18) : (chMa.containsMouse ? Theme.c.surface : "transparent")
                border.width: 1
                border.color: on ? Theme.c.accent : Theme.c.border
                Text {
                    anchors.centerIn: parent
                    text: modelData.label
                    color: on ? Theme.c.fg : Theme.c.muted
                    font.family: Theme.font; font.pixelSize: 11; font.bold: on
                }
                MouseArea { id: chMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: ch.picked(modelData.value) }
            }
        }
    }
    component SwitchRow: RowLayout {
        id: sr
        property string text: ""
        property string sub: ""
        property bool checked: false
        signal toggled()
        Layout.fillWidth: true
        Layout.topMargin: 4
        spacing: 10
        ColumnLayout {
            Layout.fillWidth: true
            spacing: 0
            Text { Layout.fillWidth: true; text: sr.text; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: 12 }
            Text { visible: sr.sub !== ""; Layout.fillWidth: true; text: sr.sub; wrapMode: Text.WordWrap; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: 10 }
        }
        ObToggle { checked: sr.checked; onToggled: sr.toggled() }
    }
    component Label: Text {
        color: Theme.c.muted
        font.family: Theme.font
        font.pixelSize: 11
        Layout.fillWidth: true
        Layout.topMargin: 6
    }
    component Sep: Rectangle { Layout.fillWidth: true; Layout.topMargin: 4; Layout.bottomMargin: 4; implicitHeight: 1; color: Theme.c.border }

    // Click anywhere else to close
    PanelWindow {
        visible: bp.open
        screen: bp.targetScreen
        color: "transparent"
        anchors { top: true; bottom: true; left: true; right: true }
        WlrLayershell.layer: WlrLayer.Top
        WlrLayershell.exclusionMode: ExclusionMode.Ignore
        WlrLayershell.namespace: "obuntu-panel-backdrop"
        MouseArea { anchors.fill: parent; onClicked: bp.open = false }
    }

    PanelWindow {
        visible: bp.open
        screen: bp.targetScreen
        color: "transparent"
        anchors { top: true; right: true }
        margins { top: 6; right: 8 }
        implicitWidth: 340
        implicitHeight: body.implicitHeight + 28
        WlrLayershell.layer: WlrLayer.Overlay
        WlrLayershell.namespace: "obuntu-panel"
        WlrLayershell.keyboardFocus: WlrKeyboardFocus.OnDemand

        Rectangle {
            anchors.fill: parent
            radius: 10
            color: Theme.c.bg
            border.color: Theme.c.border
            border.width: 1
            focus: true
            Keys.onEscapePressed: bp.open = false

            ColumnLayout {
                id: body
                anchors.left: parent.left
                anchors.right: parent.right
                anchors.top: parent.top
                anchors.margins: 14
                spacing: 4

                Text { text: "Top bar"; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: 14; font.bold: true; Layout.fillWidth: true }

                SwitchRow {
                    text: "Show the top bar"
                    sub: "Hidden bars free the space for windows. Bring it back here, from the menu, or with its shortcut."
                    checked: bp.shown
                    onToggled: bp.setKey("visible", !bp.shown)
                }
                Sep {}

                Label { text: "Clock" }
                Choice {
                    options: [{ value: "24h", label: "24-hour" }, { value: "12h", label: "12-hour" }]
                    value: bp.cfg.clock || "24h"
                    onPicked: v => bp.setKey("clock", v)
                }
                Label { text: "Date" }
                Choice {
                    options: [{ value: "long", label: "Mon 15 Dec" }, { value: "short", label: "Mon 15" }, { value: "off", label: "Hidden" }]
                    value: bp.cfg.date || "long"
                    onPicked: v => bp.setKey("date", v)
                }
                SwitchRow {
                    text: "Auto-hide the bar (shows when you touch the top edge)"
                    checked: bp.cfg.autohide === true
                    onToggled: bp.setKey("autohide", !(bp.cfg.autohide === true))
                }
                SwitchRow {
                    text: "Show seconds"
                    checked: bp.cfg.seconds === true
                    onToggled: bp.setKey("seconds", !(bp.cfg.seconds === true))
                }

                Label { text: "World clock" }
                RowLayout {
                    Layout.fillWidth: true
                    spacing: 8
                    Text {
                        Layout.fillWidth: true
                        text: bp.cfg.world_tz ? ((bp.cfg.world_label || bp.cfg.world_tz.split("/").pop().replace(/_/g, " ")) + "  ·  " + bp.cfg.world_tz) : "Off"
                        color: bp.cfg.world_tz ? Theme.c.fg : Theme.c.muted
                        elide: Text.ElideRight
                        font.family: Theme.font; font.pixelSize: 12
                    }
                    ObButton {
                        text: bp.cfg.world_tz ? "Change…" : "Add city…"
                        implicitHeight: 26
                        onClicked: { bp.open = false; Quickshell.execDetached(["obuntu-bar", "pick-timezone"]); }
                    }
                    ObButton {
                        visible: !!bp.cfg.world_tz
                        text: "Off"
                        kind: "ghost"
                        implicitHeight: 26
                        onClicked: bp.setKey("world_tz", "")
                    }
                }
                Sep {}

                SwitchRow {
                    text: "Battery percentage"
                    sub: "Next to the battery icon (laptops)"
                    checked: bp.cfg.battery_pct !== false
                    onToggled: bp.setKey("battery_pct", !(bp.cfg.battery_pct !== false))
                }
                SwitchRow {
                    text: "Notification bell"
                    sub: "Click for recent notifications, right-click for Do not disturb"
                    checked: bp.cfg.notifications !== false
                    onToggled: bp.setKey("notifications", !(bp.cfg.notifications !== false))
                }
            }
        }
    }
}
