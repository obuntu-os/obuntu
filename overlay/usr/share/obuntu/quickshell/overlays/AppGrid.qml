import Quickshell
import Quickshell.Wayland
import Quickshell.Io
import Quickshell.Hyprland
import QtQuick
import QtQuick.Layouts
import qs.controls
import qs.theme

// All apps: an icon grid of every installed app, with search, categories, one-click app
// management actions and the same options menu as Super+Space (right-click a tile, or the
// Menu key / Shift+F10 on the picked one).
// Open it from Super+Space > Apps, Super+Alt+Space, the dock's 9-dot button, or `obuntu-menu grid`.
//   Arrows move, Enter opens, Menu / Shift+F10 options, Tab / Shift+Tab next / previous category,
//   typing searches, Esc closes (the options menu first).
PanelWindow {
    id: grid
    required property var theme
    property var actions: null          // LauncherActions (shared with Super+Space)
    property bool hasMenuHost: false
    signal openMenuRequested(string menuId)

    readonly property var quickActions: [
        { id: "get",     icon: "󰏓", label: "Get apps",     menu: "apps.get",     cmd: "obuntu-menu apps.get" },
        { id: "remove",  icon: "󰆴", label: "Remove apps",  menu: "apps.remove",  cmd: "obuntu-menu apps.remove" },
        { id: "default", icon: "󰘔", label: "Default apps", menu: "",             cmd: "obuntu-default-apps" },
        { id: "windows", icon: "󰖳", label: "Windows",      menu: "apps.windows", cmd: "obuntu-menu apps.windows" },
        { id: "android", icon: "󰀲", label: "Android",      menu: "apps.android", cmd: "obuntu-menu apps.android" },
        { id: "more",    icon: "󰇘", label: "More…",        menu: "apps.menu",    cmd: "obuntu-menu apps.menu" }
    ]

    function runQuickAction(qa) {
        if (!qa) return;
        grid.open = false;
        if (qa.menu && grid.hasMenuHost) {
            grid.openMenuRequested(qa.menu);
        } else if (qa.cmd) {
            Quickshell.execDetached(["bash", "-lc", qa.cmd]);
        }
    }

    property bool open: false
    property string query: ""
    property string category: "All"
    property int sel: 0
    property bool kbSel: false          // selection last moved by the keyboard: draw the focus ring

    visible: open
    anchors { top: true; bottom: true; left: true; right: true }
    color: "transparent"
    WlrLayershell.layer: WlrLayer.Overlay
    WlrLayershell.namespace: "obuntu-appgrid"
    WlrLayershell.exclusionMode: ExclusionMode.Ignore
    WlrLayershell.keyboardFocus: dismiss.held ? WlrKeyboardFocus.OnDemand : WlrKeyboardFocus.None

    function show() {
        query = "";
        category = "All";
        sel = 0;
        kbSel = false;
        lastMouse = Qt.point(-1, -1);
        open = true;
        searchInput.forceActiveFocus();
    }
    function toggle() { if (grid.open) grid.open = false; else grid.show(); }

    // qs -p /usr/share/obuntu/quickshell/shell.qml ipc call appgrid open
    IpcHandler {
        target: "appgrid"
        function open(): void { grid.show(); }
        function toggle(): void { grid.toggle(); }
        function close(): void { grid.open = false; }
        function search(text: string): void { grid.show(); grid.query = text; }
        function category(name: string): void { grid.show(); grid.category = name; }
        // For tests and scripts: the visible tiles as "app|name|group" lines; the chips; the options menu on the
        // first tile whose name contains `text`; what it shows; a key sent to it; a pointer click on a tile
        // For tests: "<grid height>|<card height>|<tile rows visible>" (the grid must fill the card body)
        function layout(): string { return Math.round(gv.height) + "|" + Math.round(card.height) + "|" + gv.count; }
        function rows(): string { return grid.tiles.map(r => "app|" + r.label + "|" + r.group).join("\n"); }
        function chips(): string { return grid.categories.join(";"); }
        function context(text: string): void { grid.show(); grid.query = text; ctxTimer.restart(); }
        function ctx(): string { return appMenu.describe(); }
        function ctxkey(name: string): void { grid.fakeKey(name); }
        function clicktile(button: string, label: string): string { return grid.clickTile(button, label) ? "ok" : "no tile"; }
        function clickelsewhere(button: string): void { grid.pointerAt(button, Qt.point(grid.cardW - 30, 30), -1); }
        function quickactions(): string { return grid.quickActions.map(q => q.id + ":" + q.label).join(";"); }
        function runquick(id: string): string {
            const qa = grid.quickActions.find(q => q.id === id || q.label === id);
            if (!qa) return "no action";
            grid.runQuickAction(qa);
            return "ok";
        }
        function state(): string { return grid.open + "|" + grid.category + "|" + grid.query + "|" + grid.sel; }
    }

    // ---------- data ----------
    readonly property var removedIds: grid.actions ? grid.actions.removedIds : []
    readonly property var allApps: {
        const list = DesktopEntries.applications.values.filter(a => !a.noDisplay && grid.removedIds.indexOf(a.id) < 0);
        list.sort((a, b) => a.name.localeCompare(b.name));
        return list;
    }
    function groupOf(a) {
        const c = a.categories || [];
        const has = (...n) => n.some(x => c.indexOf(x) >= 0);
        if (has("WebBrowser", "Network", "Email", "Chat", "InstantMessaging", "P2P")) return "Internet";
        if (has("Game")) return "Games";
        if (has("Development", "IDE", "Debugger")) return "Development";
        if (has("Office", "Spreadsheet", "WordProcessor", "Presentation", "Calendar", "ProjectManagement")) return "Office";
        if (has("AudioVideo", "Audio", "Video", "Graphics", "Photography", "Player", "Recorder")) return "Media";
        if (has("Settings", "System", "Security", "PackageManager", "Monitor", "TerminalEmulator")) return "System";
        return "Utilities";
    }
    function iconFor(name) {
        if (!name) return "";
        if (name.startsWith("/")) return "file://" + name;
        return Quickshell.iconPath(name, true) || "";
    }
    function rowOf(a) { return { kind: "app", app: a, label: a.name, sub: a.genericName || a.comment || "", image: iconFor(a.icon), group: groupOf(a) }; }
    readonly property var allRows: grid.allApps.map(a => grid.rowOf(a))
    // Chips: All, Favourites (when there are any), then the groups that have apps
    readonly property var categories: {
        const order = ["Internet", "Office", "Media", "Development", "Games", "System", "Utilities"];
        const have = {};
        for (const r of grid.allRows) have[r.group] = true;
        const favs = grid.actions ? grid.actions.favs.filter(k => k.indexOf("app:") === 0) : [];
        return ["All"].concat(favs.length ? ["Favourites"] : []).concat(order.filter(g => have[g]));
    }
    function matchScore(r, q) {
        const a = r.app, n = a.name.toLowerCase();
        if (n.startsWith(q)) return 3;
        if (n.indexOf(q) >= 0) return 2;
        if ((a.genericName || "").toLowerCase().indexOf(q) >= 0 || (a.keywords || []).some(k => String(k).toLowerCase().indexOf(q) >= 0)) return 1;
        return 0;
    }
    readonly property var tiles: {
        const q = grid.query.trim().toLowerCase();
        let rows = grid.allRows;
        if (grid.category === "Favourites") {
            const favs = grid.actions ? grid.actions.favs : [];
            rows = rows.filter(r => favs.indexOf("app:" + r.app.id) >= 0);
        } else if (grid.category !== "All") rows = rows.filter(r => r.group === grid.category);
        if (!q) return rows;
        return rows.map(r => ({ r, s: grid.matchScore(r, q) })).filter(x => x.s > 0).sort((x, y) => y.s - x.s).map(x => x.r);
    }
    onTilesChanged: sel = Math.min(sel, Math.max(0, tiles.length - 1))
    onQueryChanged: sel = 0
    onCategoryChanged: sel = 0

    // ---------- keys and selection ----------
    readonly property int cols: Math.max(3, Math.floor(gv.width / 124))
    function moveTo(i) {
        if (!grid.tiles.length) return;
        grid.kbSel = true;
        grid.sel = Math.max(0, Math.min(grid.tiles.length - 1, i));
        gv.positionViewAtIndex(grid.sel, GridView.Contain);
    }
    function cycleCategory(d) {
        const n = grid.categories.length, i = Math.max(0, grid.categories.indexOf(grid.category));
        grid.category = grid.categories[(i + d + n) % n];
    }
    function launch(r) {
        if (!r || !r.app) return;
        if (grid.actions) grid.actions.remember(r.app.id);
        grid.open = false;
        r.app.execute();
    }
    function gridKey(ev) {
        if (appMenu.handleKey(ev)) { ev.accepted = true; return true; }
        const k = ev.key;
        if (Theme.isMenuKey(ev)) { ev.accepted = true; grid.openContextForSelected(); return true; }
        if (k === Qt.Key_Left) grid.moveTo(grid.sel - 1);
        else if (k === Qt.Key_Right) grid.moveTo(grid.sel + 1);
        else if (k === Qt.Key_Up) grid.moveTo(grid.sel - grid.cols >= 0 ? grid.sel - grid.cols : grid.sel);
        else if (k === Qt.Key_Down) grid.moveTo(grid.sel + grid.cols < grid.tiles.length ? grid.sel + grid.cols : grid.sel);
        else if (k === Qt.Key_PageDown) grid.moveTo(grid.sel + grid.cols * 3);
        else if (k === Qt.Key_PageUp) grid.moveTo(grid.sel - grid.cols * 3);
        else if ((k === Qt.Key_Home || k === Qt.Key_End) && (grid.query.length === 0 || (ev.modifiers & Qt.ControlModifier))) grid.moveTo(k === Qt.Key_Home ? 0 : grid.tiles.length - 1);
        else if (k === Qt.Key_Tab) grid.cycleCategory(1);
        else if (k === Qt.Key_Backtab) grid.cycleCategory(-1);
        else if (k === Qt.Key_Return || k === Qt.Key_Enter) grid.launch(grid.tiles[grid.sel]);
        else if (k === Qt.Key_Escape) grid.open = false;
        else return false;
        ev.accepted = true;
        return true;
    }
    function fakeKey(name) {
        const keys = { down: Qt.Key_Down, up: Qt.Key_Up, left: Qt.Key_Left, right: Qt.Key_Right, enter: Qt.Key_Return, esc: Qt.Key_Escape, menu: Qt.Key_Menu, home: Qt.Key_Home, end: Qt.Key_End, tab: Qt.Key_Tab };
        gridKey({ key: keys[name] || 0, modifiers: 0, isAutoRepeat: false, accepted: false });
    }

    // ---------- options menu ----------
    function openContext(r, pt, keyboard) {
        if (!r) return;
        const i = grid.tiles.indexOf(r);
        if (i >= 0) grid.sel = i;
        appMenu.openFor(r, !!grid.actions && grid.actions.isPinned(r), !!grid.actions && grid.actions.isFav(r), !!keyboard);
        appMenu.x = Math.max(8, Math.min(pt.x, card.width - appMenu.width - 8));
        appMenu.y = Math.max(8, Math.min(pt.y, card.height - appMenu.height - 8));
    }
    function openContextForSelected() {
        const r = grid.tiles[grid.sel];
        if (!r) return false;
        const item = gv.itemAtIndex(grid.sel);
        const p = item ? item.mapToItem(card, item.width * 0.7, item.height * 0.6) : Qt.point(card.width / 2, 160);
        grid.openContext(r, p, true);
        return true;
    }
    Timer { id: ctxTimer; interval: 150; onTriggered: grid.openContextForSelected() }
    function menuChosen(id, r) {
        const a = grid.actions;
        if (id === "open") grid.launch(r);
        else if (id === "new") { const act = appMenu.newWindowAction; if (act) { a.remember(r.app.id); grid.open = false; act.execute(); } }
        else if (id === "fav") a.toggleFav(r);
        else if (id === "pin") a.togglePin(r);
    }

    // ---------- pointer (same rules as Super+Space) ----------
    property point lastMouse: Qt.point(-1, -1)
    function hoverPick(area, m, i) {
        if (appMenu.visible) return;                   // hover is ignored while the options menu is up
        const p = area.mapToItem(null, m.x, m.y);
        if (Math.abs(p.x - lastMouse.x) < 1 && Math.abs(p.y - lastMouse.y) < 1) return;
        const first = lastMouse.x < 0;
        lastMouse = p;
        if (first) return;                             // the opening position is not a move
        grid.kbSel = false;
        grid.sel = i;
    }
    function tileIndexAt(pt) {
        const lp = card.mapToItem(gv, pt.x, pt.y);
        if (lp.x < 0 || lp.y < 0 || lp.x > gv.width || lp.y > gv.height) return -1;
        const it = gv.itemAt(lp.x + gv.contentX, lp.y + gv.contentY);
        return it && it.index !== undefined ? it.index : -1;
    }
    property real cardW: card.width
    function pointerAt(button, pt, i) {
        if (appMenu.visible) { grid.menuCatch(button, pt); return; }
        if (i < 0) return;
        if (button === "right") grid.openContext(grid.tiles[i], pt, false);
        else grid.launch(grid.tiles[i]);
    }
    // While the options menu is up a click anywhere else only dismisses it (a right-click on another tile
    // opens that tile's menu); nothing underneath launches
    function menuCatch(button, pt) {
        appMenu.close();
        if (button === "right") { const i = grid.tileIndexAt(pt); if (i >= 0) grid.openContext(grid.tiles[i], pt, false); }
    }
    function clickTile(button, label) {
        const i = grid.tiles.findIndex(r => r.label.indexOf(label) >= 0);
        if (i < 0) return false;
        gv.positionViewAtIndex(i, GridView.Contain);
        const item = gv.itemAtIndex(i);
        if (!item) return false;
        grid.pointerAt(button, item.mapToItem(card, item.width / 2, item.height / 2), i);
        return true;
    }
    function uninstallApp(app) {
        if (grid.actions) grid.actions.uninstallApp(app, () => { grid.open = false; });
    }
    onOpenChanged: if (!open) appMenu.close()

    // ---------- UI ----------
    MouseArea { anchors.fill: parent; onClicked: grid.open = false }
    // Closes on Esc, a click on another monitor or app, another panel opening,
    // focus / workspace changes and password prompts (PopupDismiss).
    PopupDismiss {
        id: dismiss
        name: "AppGrid"
        active: grid.open
        screen: grid.screen
        backdrop: false            // full-screen: its own scrim takes outside clicks
        windows: [grid]
        onDismissed: grid.open = false
    }
    Rectangle { anchors.fill: parent; color: Qt.rgba(0, 0, 0, 0.35) }

    Rectangle {
        id: card
        width: Math.min(900, grid.width - 40)
        height: Math.min(660, grid.height - 60)
        anchors.centerIn: parent
        radius: 16
        color: grid.theme.bg
        border.color: grid.theme.border
        border.width: 1
        MouseArea { anchors.fill: parent }

        ColumnLayout {
            anchors.fill: parent
            spacing: 0

            RowLayout {
                Layout.fillWidth: true
                Layout.fillHeight: false
                Layout.preferredHeight: 60
                Layout.leftMargin: 18
                Layout.rightMargin: 14
                spacing: 12
                Text { text: "󰍉"; color: grid.theme.muted; font.family: Theme.mono; font.pixelSize: Theme.textXl }
                Item {
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    TextInput {
                        id: searchInput
                        anchors.fill: parent
                        verticalAlignment: TextInput.AlignVCenter
                        text: grid.query
                        onTextChanged: grid.query = text
                        color: grid.theme.fg
                        selectionColor: grid.theme.accent
                        font.family: Theme.font; font.pixelSize: 17
                        focus: grid.open
                        clip: true
                        Accessible.role: Accessible.EditableText
                        Accessible.name: "Search all apps"
                        Accessible.description: "Arrow keys pick an app, Enter opens it, Tab changes category, Menu key shows options, Escape closes"
                        Keys.onPressed: event => { grid.gridKey(event); }
                    }
                    Text {
                        anchors.verticalCenter: parent.verticalCenter
                        visible: grid.query.length === 0
                        text: "Search all apps…"
                        color: grid.theme.muted
                        font.family: Theme.font; font.pixelSize: 17
                    }
                }
                Text { text: grid.tiles.length + (grid.tiles.length === 1 ? " app" : " apps"); color: grid.theme.muted; font.family: Theme.font; font.pixelSize: Theme.textSm }
            }
            Rectangle { Layout.fillWidth: true; implicitHeight: 1; color: grid.theme.border }

            // Categories
            Flow {
                Layout.fillWidth: true
                Layout.margins: 10
                spacing: 6
                Repeater {
                    model: grid.categories
                    delegate: Rectangle {
                        required property string modelData
                        readonly property bool on: grid.category === modelData
                        implicitWidth: chipT.implicitWidth + 22
                        implicitHeight: 26
                        radius: 13
                        color: on ? Qt.rgba(Qt.color(grid.theme.accent).r, Qt.color(grid.theme.accent).g, Qt.color(grid.theme.accent).b, 0.2) : (chipMa.containsMouse && !appMenu.visible ? grid.theme.border : grid.theme.surface)
                        border.width: 1
                        border.color: on ? grid.theme.accent : "transparent"
                        Accessible.role: Accessible.Button
                        Accessible.name: modelData
                        Accessible.checked: on
                        Accessible.onPressAction: grid.category = modelData
                        Text { id: chipT; anchors.centerIn: parent; text: modelData; color: parent.on ? grid.theme.fg : grid.theme.muted; font.family: Theme.font; font.pixelSize: Theme.textMd; font.weight: Font.DemiBold }
                        MouseArea { id: chipMa; anchors.fill: parent; hoverEnabled: !appMenu.visible; cursorShape: Qt.PointingHandCursor; onClicked: grid.category = modelData }
                    }
                }
            }

            GridView {
                id: gv
                Layout.fillWidth: true
                Layout.fillHeight: true
                Layout.leftMargin: 10
                Layout.rightMargin: 10
                Layout.bottomMargin: 6
                clip: true
                boundsBehavior: Flickable.StopAtBounds
                interactive: !appMenu.visible          // no scrolling or dragging the grid under an open options menu
                cellWidth: Math.floor(width / grid.cols)
                cellHeight: 100
                model: grid.tiles
                currentIndex: grid.sel
                highlightFollowsCurrentItem: false
                Accessible.role: Accessible.List
                Accessible.name: "All apps"

                delegate: Item {
                    id: tile
                    required property var modelData
                    required property int index
                    readonly property bool sel: index === grid.sel
                    width: gv.cellWidth
                    height: gv.cellHeight
                    Accessible.role: Accessible.ListItem
                    Accessible.name: modelData.label
                    Accessible.description: modelData.sub || ""
                    Accessible.selected: sel
                    Accessible.onPressAction: grid.launch(modelData)

                    Rectangle {
                        anchors.fill: parent
                        anchors.margins: 3
                        radius: Theme.radius
                        color: tile.sel ? Qt.rgba(Qt.color(grid.theme.accent).r, Qt.color(grid.theme.accent).g, Qt.color(grid.theme.accent).b, 0.16)
                             : (tileMa.containsMouse ? grid.theme.surface : "transparent")
                        border.width: tile.sel && grid.kbSel ? Theme.focusWidth : 0
                        border.color: Theme.focusRing
                    }
                    ColumnLayout {
                        anchors.fill: parent
                        anchors.margins: 8
                        spacing: 6
                        Item {
                            Layout.alignment: Qt.AlignHCenter
                            Layout.preferredWidth: 48
                            Layout.preferredHeight: 48
                            Image {
                                id: img
                                anchors.fill: parent
                                visible: !!modelData.image && status === Image.Ready
                                source: modelData.image || ""
                                sourceSize.width: 96; sourceSize.height: 96
                                fillMode: Image.PreserveAspectFit
                                asynchronous: true
                                smooth: true
                            }
                            Text { anchors.centerIn: parent; visible: !img.visible; text: "󰣆"; color: grid.theme.fg; font.family: Theme.mono; font.pixelSize: 30 }
                        }
                        Text {
                            Layout.fillWidth: true
                            Layout.fillHeight: true
                            text: modelData.label
                            color: grid.theme.fg
                            font.family: Theme.font; font.pixelSize: Theme.textMd
                            font.weight: tile.sel ? Font.DemiBold : Font.Normal
                            horizontalAlignment: Text.AlignHCenter
                            wrapMode: Text.Wrap
                            maximumLineCount: 2
                            elide: Text.ElideRight
                        }
                    }
                    MouseArea {
                        id: tileMa
                        anchors.fill: parent
                        hoverEnabled: !appMenu.visible
                        acceptedButtons: Qt.LeftButton | Qt.RightButton
                        cursorShape: Qt.PointingHandCursor
                        // Only a real mouse move picks the tile: tiles scrolling under a resting pointer must not steal the selection
                        onPositionChanged: m => grid.hoverPick(tileMa, m, index)
                        // While the options menu is up its catcher gets the clicks, so this only sees real ones
                        onClicked: m => grid.pointerAt(m.button === Qt.RightButton ? "right" : "left", tileMa.mapToItem(card, m.x, m.y), index)
                    }
                }

                Text {
                    anchors.centerIn: parent
                    visible: grid.tiles.length === 0
                    text: grid.query ? "No app matches “" + grid.query + "”" : "No apps here yet"
                    color: grid.theme.muted
                    font.family: Theme.font; font.pixelSize: Theme.textLg
                }
            }

            // Quick app-management actions (1 click away without losing the icon grid)
            Rectangle { Layout.fillWidth: true; implicitHeight: 1; color: grid.theme.border }
            RowLayout {
                Layout.fillWidth: true
                Layout.fillHeight: false
                Layout.preferredHeight: 38
                Layout.leftMargin: 14
                Layout.rightMargin: 14
                spacing: 6
                Repeater {
                    model: grid.quickActions
                    delegate: Rectangle {
                        id: qaPill
                        required property var modelData
                        readonly property bool hovered: qaMa.containsMouse && !appMenu.visible
                        implicitWidth: qaRow.implicitWidth + 16
                        implicitHeight: Theme.chipH
                        radius: Theme.radiusSm
                        color: hovered ? Theme.alpha(grid.theme.accent, Theme.selectedAlpha) : grid.theme.surface
                        border.width: 1
                        border.color: hovered ? grid.theme.accent : grid.theme.border
                        Behavior on color { ColorAnimation { duration: Theme.fast } }
                        Behavior on border.color { ColorAnimation { duration: Theme.fast } }
                        Accessible.role: Accessible.Button
                        Accessible.name: modelData.label
                        Accessible.onPressAction: grid.runQuickAction(modelData)
                        Row {
                            id: qaRow
                            anchors.centerIn: parent
                            spacing: 5
                            Text {
                                text: modelData.icon
                                color: qaPill.hovered ? grid.theme.accent : grid.theme.muted
                                font.family: Theme.mono
                                font.pixelSize: Theme.textSm
                                anchors.verticalCenter: parent.verticalCenter
                            }
                            Text {
                                text: modelData.label
                                color: qaPill.hovered ? grid.theme.fg : grid.theme.muted
                                font.family: Theme.font
                                font.pixelSize: Theme.textSm
                                font.weight: Font.DemiBold
                                anchors.verticalCenter: parent.verticalCenter
                            }
                        }
                        MouseArea {
                            id: qaMa
                            anchors.fill: parent
                            hoverEnabled: !appMenu.visible
                            cursorShape: Qt.PointingHandCursor
                            onClicked: grid.runQuickAction(modelData)
                        }
                    }
                }
                Item { Layout.fillWidth: true }
            }

            Rectangle { Layout.fillWidth: true; implicitHeight: 1; color: grid.theme.border }
            RowLayout {
                Layout.fillWidth: true
                Layout.fillHeight: false
                Layout.preferredHeight: 34
                Layout.leftMargin: 16
                Layout.rightMargin: 16
                spacing: 16
                Repeater {
                    model: [["←↑↓→", "move"], ["↵", "open"], ["Menu", "options"], ["Tab", "category"], ["Esc", "close"]]
                    delegate: Row {
                        required property var modelData
                        spacing: 5
                        Rectangle {
                            width: Math.max(18, k.implicitWidth + 8); height: 18; radius: Theme.radiusXs
                            color: grid.theme.surface; border.color: grid.theme.border
                            Text { id: k; anchors.centerIn: parent; text: modelData[0]; color: grid.theme.fg; font.family: Theme.font; font.pixelSize: Theme.textXs }
                        }
                        Text { text: modelData[1]; color: grid.theme.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; anchors.verticalCenter: parent.verticalCenter }
                    }
                }
                Item { Layout.fillWidth: true }
            }
        }

        // While the options menu is up this catches every click and wheel turn outside it: a click only dismisses it
        // (a right-click on another tile opens that tile's menu); nothing underneath launches or scrolls
        MouseArea {
            anchors.fill: parent
            z: 19
            enabled: appMenu.visible
            acceptedButtons: Qt.AllButtons
            onClicked: m => grid.menuCatch(m.button === Qt.RightButton ? "right" : "left", Qt.point(m.x, m.y))
            onWheel: w => w.accepted = true
        }
        AppContextMenu {
            id: appMenu
            onChosen: (id, row) => grid.menuChosen(id, row)
            onUninstall: (app, inf) => grid.uninstallApp(app)
        }
    }
}
