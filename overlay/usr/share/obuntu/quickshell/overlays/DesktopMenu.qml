import Quickshell
import Quickshell.Wayland
import Quickshell.Io
import Quickshell.Hyprland
import QtQuick
import QtQuick.Layouts
import qs.controls
import qs.theme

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
    property string winLayout: "tiling"
    FileView {
        path: (Quickshell.env("XDG_CONFIG_HOME") || (Quickshell.env("HOME") + "/.config")) + "/obuntu/current/shell.json"
        printErrors: false   // optional file: a missing one is normal, not log spam
        watchChanges: true
        onFileChanged: reload()
        onLoaded: { try { desk.light = JSON.parse(text()).appearance === "light"; } catch (e) {} }
    }
    FileView {
        path: (Quickshell.env("XDG_CONFIG_HOME") || (Quickshell.env("HOME") + "/.config")) + "/obuntu/window-layout.conf"
        printErrors: false
        watchChanges: true
        onFileChanged: reload()
        onLoaded: {
            const m = String(text()).match(/^\s*#\s*obuntu-layout\s*:\s*([a-z]+)/m);
            if (m && m[1]) desk.winLayout = m[1];
        }
    }

    // Keyboard: `qs -p /usr/share/obuntu/quickshell/shell.qml ipc call shell desktopMenu` (see shell.qml) opens the menu in the
    // middle of this screen with a focus grab and the first item focused.
    // Up/Down/Home/End move, Enter/Space pick, Escape closes.
    property bool kbOpen: false
    function openFromKeyboard() {
        menu.visible = false;
        desk.kbOpen = true;
        menu.anchor.rect.x = Math.round((desk.width - menu.implicitWidth) / 2);
        menu.anchor.rect.y = Math.round((desk.height - menu.implicitHeight) / 3);
        menu.visible = true;
    }
    function menuItems() {
        const out = [];
        for (let i = 0; i < col.children.length; i++) {
            const k = col.children[i];
            if (k && k._menuItem === true && k.visible) out.push(k);
        }
        return out;
    }
    function focusItem(step, from) {       // step -1/+1 (wraps) or "first"/"last"
        const items = desk.menuItems();
        if (!items.length) return;
        let i = items.indexOf(from);
        if (step === "first") i = 0;
        else if (step === "last") i = items.length - 1;
        else i = (i + step + items.length) % items.length;
        items[i].forceActiveFocus(Qt.TabFocusReason);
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
                desk.kbOpen = false;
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
        readonly property bool _menuItem: true
        Layout.fillWidth: true
        implicitWidth: itemRow.implicitWidth + 20      // the menu is as wide as its longest row
        implicitHeight: 30
        radius: Theme.radiusSm
        color: ma.containsMouse ? Theme.c.surface : "transparent"
        activeFocusOnTab: true
        Keys.onPressed: ev => {
            if (Theme.isActivate(ev)) it.picked();
            else if (ev.key === Qt.Key_Down) desk.focusItem(1, it);
            else if (ev.key === Qt.Key_Up) desk.focusItem(-1, it);
            else if (ev.key === Qt.Key_Home) desk.focusItem("first", it);
            else if (ev.key === Qt.Key_End) desk.focusItem("last", it);
            else if (ev.key === Qt.Key_Escape) menu.visible = false;
            else return;
            ev.accepted = true;
        }
        Accessible.role: Accessible.MenuItem
        Accessible.name: it.text
        Accessible.description: it.hint
        Accessible.focusable: true
        Accessible.onPressAction: it.picked()
        FocusRing { gap: -Theme.focusWidth }
        RowLayout {
            id: itemRow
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

    // Closes on a click elsewhere (an app window, the bar, another monitor), Esc,
    // another panel opening and focus / workspace changes. The menu holds the xdg
    // popup grab (keys reach it, an outside click closes it), so no Hyprland grab
    // on top of it.
    PopupDismiss {
        id: dismiss
        name: "desktop-menu"
        active: menu.visible
        screen: desk.screen
        backdrop: false
        grab: false
        windows: [menu, desk]
        onDismissed: menu.visible = false
    }

    PopupWindow {
        id: menu
        visible: false
        anchor.window: desk
        // as wide as its longest row needs (font and font size are the user's choice)
        implicitWidth: Math.max(260, Math.ceil(col.implicitWidth) + 12)
        implicitHeight: col.implicitHeight + 12
        color: "transparent"
        // Always grab: a mouse-opened menu without the grab never got the keyboard,
        // so Esc and the arrow keys did nothing. Keyboard-opened ones also focus the
        // first item; mouse-opened ones wait for the first arrow key.
        grabFocus: true
        onVisibleChanged: {
            if (visible && desk.kbOpen) kbFocusTimer.restart();
            if (!visible) desk.kbOpen = false;
        }
        Timer { id: kbFocusTimer; interval: 30; onTriggered: desk.focusItem("first", null) }

        Rectangle {
            anchors.fill: parent
            radius: Theme.menuRadius(Theme.radius)
            color: Theme.panelBg
            border.width: 1
            border.color: Theme.panelBorder
            GlassRim {}
            Accessible.role: Accessible.PopupMenu
            Accessible.name: "Desktop"
            // Holds the keys of a mouse-opened menu until an item is focused
            focus: true
            Keys.onPressed: ev => {
                if (ev.key === Qt.Key_Escape) menu.visible = false;
                else if (ev.key === Qt.Key_Down || ev.key === Qt.Key_Home || ev.key === Qt.Key_Tab) desk.focusItem("first", null);
                else if (ev.key === Qt.Key_Up || ev.key === Qt.Key_End) desk.focusItem("last", null);
                else return;
                ev.accepted = true;
            }

            ColumnLayout {
                id: col
                anchors.fill: parent
                anchors.margins: 6
                spacing: 1
                Item_ { icon: "󰏘"; text: "Change theme…"; onPicked: desk.openPanel("appearance") }
                Item_ { icon: desk.light ? "󰖔" : "󰖨"; text: desk.light ? "Switch to dark mode" : "Switch to light mode"; onPicked: desk.run("obuntu-theme-set --mode toggle") }
                Item_ { icon: "󰍹"; text: "Display & scaling…"; onPicked: desk.openPanel("display") }
                Item_ { icon: "󰘔"; text: "Auto-hide dock on/off"; onPicked: desk.run("obuntu-dock set autohide toggle") }
                Item_ { icon: "󰘔"; text: "Switch dock (Obuntu / Spacedock)"; onPicked: desk.run("obuntu-dock set style toggle") }
                Item_ { icon: "󰘖"; text: "Auto-hide top bar on/off"; onPicked: desk.run("obuntu-bar set autohide toggle") }
                Item_ { icon: "󰘔"; text: "Dock size & more…"; onPicked: desk.openPanel("appearance") }
                Item_ { icon: "󰖯"; text: "Windows, layout & title bars…"; onPicked: desk.openPanel("titlebars") }
                Line {}
                Text {
                    Layout.fillWidth: true
                    Layout.leftMargin: 10
                    Layout.topMargin: 2
                    Layout.bottomMargin: 2
                    text: "Window layout"
                    color: Theme.c.muted
                    font.family: Theme.font
                    font.pixelSize: Theme.textXs
                }
                GridLayout {
                    Layout.fillWidth: true
                    Layout.leftMargin: 6
                    Layout.rightMargin: 6
                    Layout.bottomMargin: 4
                    columns: 2
                    columnSpacing: 6
                    rowSpacing: 6
                    Repeater {
                        model: [
                            { id: "freedom", label: "Freedom" },
                            { id: "stacked", label: "Stacked" },
                            { id: "tiling",  label: "Tiling" },
                            { id: "master",  label: "Master" }
                        ]
                        delegate: ObChip {
                            required property var modelData
                            Layout.fillWidth: true
                            text: modelData.label
                            clickable: true
                            tone: "accent"
                            selected: desk.winLayout === modelData.id
                            onClicked: {
                                desk.winLayout = modelData.id;
                                desk.run("obuntu-window layout " + modelData.id);
                            }
                        }
                    }
                }
                Line {}
                Item_ { icon: "󰍉"; text: "Search apps"; hint: "Super+Space"; onPicked: desk.run("obuntu-menu") }
                Item_ { icon: "󰆍"; text: "Open terminal"; hint: "Super+↵"; onPicked: desk.run("obuntu-launch terminal") }
                Item_ { icon: "󰉋"; text: "Files"; onPicked: desk.run("obuntu-launch files") }
                Item_ { icon: "󰄀"; text: "Screenshot…"; onPicked: desk.run("obuntu-menu trigger.capture") }
                Line {}
                Item_ { icon: "󰒓"; text: "All settings"; hint: "Super+Ctrl+S"; onPicked: desk.run("obuntu-menu setup") }
            }
        }
    }
}
