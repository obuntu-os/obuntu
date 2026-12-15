import Quickshell
import Quickshell.Wayland
import Quickshell.Io
import QtQuick
import QtQuick.Layouts

// Right-click the empty desktop: theme, dark/light, display, dock, title bars,
// and quick launchers. A transparent surface on the Bottom layer (above the
// wallpaper, below every window), so it only sees clicks on the bare desktop.
PanelWindow {
    id: desk
    required property var panel                // QuickPanel, to open its sections

    anchors { top: true; bottom: true; left: true; right: true }
    color: "transparent"
    exclusionMode: ExclusionMode.Ignore
    WlrLayershell.layer: WlrLayer.Bottom
    WlrLayershell.namespace: "obuntu-desktop"
    WlrLayershell.keyboardFocus: WlrKeyboardFocus.None

    property bool light: false
    FileView {
        path: (Quickshell.env("XDG_CONFIG_HOME") || (Quickshell.env("HOME") + "/.config")) + "/obuntu/current/shell.json"
        watchChanges: true
        onFileChanged: reload()
        onLoaded: { try { desk.light = JSON.parse(text()).appearance === "light"; } catch (e) {} }
    }

    function openPanel(name) {
        menu.visible = false;
        desk.panel.toggle(name, desk.screen, menu.anchor.rect.x + 120);
    }
    function run(cmd) {
        menu.visible = false;
        Quickshell.execDetached(["bash", "-lc", cmd]);
    }

    MouseArea {
        anchors.fill: parent
        acceptedButtons: Qt.LeftButton | Qt.RightButton
        onPressed: m => {
            if (m.button === Qt.RightButton) {
                menu.anchor.rect.x = Math.min(m.x, desk.width - menu.implicitWidth - 8);
                menu.anchor.rect.y = Math.min(m.y, desk.height - menu.implicitHeight - 8);
                menu.visible = true;
            } else menu.visible = false;
        }
    }

    component Item_: Rectangle {
        id: it
        property string icon: ""
        property string text: ""
        property string hint: ""
        signal picked()
        Layout.fillWidth: true
        implicitHeight: 30
        radius: Theme.radiusSm
        color: ma.containsMouse ? Theme.c.surface : "transparent"
        RowLayout {
            anchors.fill: parent
            anchors.leftMargin: 10
            anchors.rightMargin: 10
            spacing: 10
            Text { text: it.icon; color: Theme.c.muted; font.family: Theme.mono; font.pixelSize: 14; Layout.preferredWidth: 16 }
            Text { Layout.fillWidth: true; text: it.text; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.text }
            Text { visible: it.hint !== ""; text: it.hint; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs }
        }
        MouseArea { id: ma; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: it.picked() }
    }
    component Line: Rectangle { Layout.fillWidth: true; Layout.topMargin: 3; Layout.bottomMargin: 3; implicitHeight: 1; color: Theme.c.border }

    PopupWindow {
        id: menu
        visible: false
        anchor.window: desk
        implicitWidth: 260
        implicitHeight: col.implicitHeight + 12
        color: "transparent"

        Rectangle {
            anchors.fill: parent
            radius: Theme.radius
            color: Theme.c.bg
            border.width: 1
            border.color: Theme.c.border

            ColumnLayout {
                id: col
                anchors.fill: parent
                anchors.margins: 6
                spacing: 1
                Item_ { icon: "󰏘"; text: "Change theme…"; onPicked: desk.openPanel("appearance") }
                Item_ { icon: desk.light ? "󰖔" : "󰖨"; text: desk.light ? "Switch to dark mode" : "Switch to light mode"; onPicked: desk.run("obuntu-theme-set --mode toggle") }
                Item_ { icon: "󰍹"; text: "Display & scaling…"; onPicked: desk.openPanel("display") }
                Item_ { icon: "󰘔"; text: "Dock size & auto-hide…"; onPicked: desk.openPanel("appearance") }
                Item_ { icon: "󰖯"; text: "Window title bars…"; onPicked: desk.openPanel("titlebars") }
                Line {}
                Item_ { icon: "󰍉"; text: "Search apps"; hint: "Super+Space"; onPicked: desk.run("obuntu-menu") }
                Item_ { icon: "󰆍"; text: "Open terminal"; hint: "Super+↵"; onPicked: desk.run("footclient || foot") }
                Item_ { icon: "󰉋"; text: "Files"; onPicked: desk.run("obuntu-launch files") }
                Item_ { icon: "󰄀"; text: "Screenshot…"; onPicked: desk.run("obuntu-menu trigger.capture") }
                Line {}
                Item_ { icon: "󰒓"; text: "All settings"; hint: "Super+Ctrl+S"; onPicked: desk.run("obuntu-menu setup") }
            }
        }
    }
}
