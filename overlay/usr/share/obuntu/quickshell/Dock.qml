import Quickshell
import Quickshell.Wayland
import Quickshell.Hyprland
import Quickshell.Widgets
import Quickshell.Io
import QtQuick
import QtQuick.Shapes
import QtQuick.Layouts

// Razor-thin obsidian bottom command dock (36px, sharp 4px radius, monochrome glyphs, 2px active bar)
// Zero Ubuntu candy-coloured tiles or GNOME 9-dot grid.
// Hide/show live via `obuntu-toggle dock` (Appearance -> Dock Toggle).
// Custom pins live in ~/.config/obuntu/dock.json ([{name, glyph, hint, cmd, appIds}]).
// Running apps that aren't pinned follow after a hairline, with their own icons.
//   click: open / focus (again: next window)   middle-click: new window
//   right-click: that app's windows, New window, Minimise/Restore, Pin/Unpin, Close
// Minimised windows (Super+M or the title bar's yellow dot) live on the hidden
// special:minimized workspace; clicking the app brings them back here.
PanelWindow {
    id: dock
    required property var theme
    property bool hiddenByUser: false

    // Size and auto-hide: ~/.config/obuntu/dock-settings.json (Appearance panel / obuntu-dock)
    property string dsize: "small"            // small | medium | large
    property string autohide: "off"           // off | on | smart (hide when windows are open)
    property bool hovering: false
    readonly property real k: dsize === "large" ? 1.55 : dsize === "medium" ? 1.25 : 1.0
    readonly property bool busyDesk: {
        const ws = Hyprland.focusedWorkspace;
        if (!ws) return false;
        Hyprland.toplevels.values.length;
        return Hyprland.toplevels.values.some(t => t.workspace && t.workspace.id === ws.id);
    }
    readonly property bool shown: autohide === "off" || hovering || menu.visible
                                  || (autohide === "smart" && !busyDesk)

    visible: !hiddenByUser
    anchors.bottom: true
    margins.bottom: autohide === "off" ? 6 : 0
    exclusiveZone: (visible && autohide === "off") ? (implicitHeight + 6) : 0
    implicitWidth: Math.ceil((row.implicitWidth + 16) * k)
    // When hidden only a thin strip stays at the screen edge to catch the mouse
    implicitHeight: shown ? Math.ceil(36 * k) + (autohide === "off" ? 0 : 6) : 3

    FileView {
        path: Quickshell.env("HOME") + "/.config/obuntu/dock-settings.json"
        watchChanges: true
        onFileChanged: reload()
        onLoaded: {
            try {
                const j = JSON.parse(text());
                dock.dsize = j.size || "small";
                dock.autohide = j.autohide || "off";
            } catch (e) {}
        }
    }
    color: "transparent"
    WlrLayershell.namespace: "obuntu-dock"

    FileView {
        path: Quickshell.env("HOME") + "/.config/obuntu/dock-hidden"
        watchChanges: true
        onFileChanged: reload()
        onLoaded: dock.hiddenByUser = (text().trim() === "1")
        onLoadFailed: dock.hiddenByUser = false
    }

    // Minimal 1.7px stroke monochrome SVG glyphs (matches TopBar & Go... aesthetic)
    readonly property var glyphs: ({
        terminal: "M4 17l6-5-6-5 M12 17h8",
        files:    "M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z",
        browser:  "M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18z M3 12h18 M12 3c3 3.5 3 14.5 0 18 M12 3c-3 3.5-3 14.5 0 18",
        monitor:  "M3 12h4l3-7 4 14 3-7h4",
        ai:       "M12 3l2.2 6.8L21 12l-6.8 2.2L12 21l-2.2-6.8L3 12l6.8-2.2z",
        settings: "M4 7h10 M18 7h2 M4 17h2 M10 17h10 M14 7a2 2 0 1 0 4 0a2 2 0 1 0-4 0 M6 17a2 2 0 1 0 4 0a2 2 0 1 0-4 0"
    })

    property var pins: [
        { name: "Terminal", hint: "Super+↵",       glyph: "terminal", cmd: "obuntu-launch terminal", appIds: ["com.mitchellh.ghostty", "foot", "footclient", "obuntu-welcome"] },
        { name: "Browser",  hint: "Super+Shift+B", glyph: "browser",  cmd: "obuntu-launch browser", appIds: ["zen", "brave-browser", "chromium", "org.chromium.Chromium", "google-chrome", "firefox"] },
        { name: "Files",    hint: "Super+Shift+F", glyph: "files",    cmd: "obuntu-launch files", appIds: ["thunar", "Thunar"] },
        { name: "Monitor",  hint: "Super+Shift+T", glyph: "monitor",  cmd: "footclient --app-id=obuntu-float -e btop || foot --app-id=obuntu-float -e btop", appIds: ["obuntu-float"] },
        { name: "Ask AI",   hint: "Super+A",       glyph: "ai",       cmd: "obuntu-ai overlay", appIds: ["obuntu-ai"] },
        { name: "Setup",    hint: "Super+Ctrl+Alt+S", glyph: "settings", cmd: "obuntu-menu setup", appIds: [] }
    ]

    FileView {
        path: Quickshell.env("HOME") + "/.config/obuntu/dock.json"
        watchChanges: true
        onFileChanged: reload()
        onLoaded: {
            try {
                const p = JSON.parse(text());
                if (Array.isArray(p) && p.length) dock.pins = p;
            } catch (e) {}
        }
    }

    function openWindow(appIds) {
        const all = ToplevelManager.toplevels.values;
        for (let i = 0; i < all.length; i++)
            if (appIds.indexOf(all[i].appId) >= 0) return all[i];
        return null;
    }
    function windowsOf(appIds) {
        return ToplevelManager.toplevels.values.filter(w => (appIds || []).indexOf(w.appId) >= 0);
    }

    // Window app id -> desktop entry: id, then StartupWMClass, then Quickshell's heuristic
    function entryFor(appId) {
        if (!appId) return null;
        const direct = DesktopEntries.byId(appId);
        if (direct) return direct;
        const low = appId.toLowerCase();
        const apps = DesktopEntries.applications.values;
        for (let i = 0; i < apps.length; i++)
            if (apps[i].startupClass && apps[i].startupClass.toLowerCase() === low) return apps[i];
        return DesktopEntries.heuristicLookup(appId);
    }
    function iconUrl(name) {
        if (!name) return "";
        if (name.startsWith("/")) return "file://" + name;
        return Quickshell.iconPath(name, true) || "";
    }

    // Running apps not covered by a pin, one entry per app
    readonly property var others: {
        const wins = ToplevelManager.toplevels.values;
        const pinned = [].concat(...dock.pins.map(p => p.appIds || []));
        const byKey = {}, out = [];
        for (const w of wins) {
            if (!w.appId || pinned.indexOf(w.appId) >= 0) continue;
            const e = dock.entryFor(w.appId);
            const key = e ? e.id : w.appId;
            if (!byKey[key]) {
                byKey[key] = { name: e ? e.name : (w.title || w.appId), entry: e, icon: e ? e.icon : "", appIds: [] };
                out.push(byKey[key]);
            }
            if (byKey[key].appIds.indexOf(w.appId) < 0) byKey[key].appIds.push(w.appId);
        }
        return out;
    }

    function launch(app) {
        if (app.cmd) Quickshell.execDetached(["bash", "-lc", app.cmd]);
        else if (app.entry) app.entry.execute();
        else if (app.entryId && DesktopEntries.byId(app.entryId)) DesktopEntries.byId(app.entryId).execute();
    }
    // Minimise support: Hyprland side of a Wayland window
    function hyprOf(w) {
        const hs = Hyprland.toplevels.values;
        for (let i = 0; i < hs.length; i++) if (hs[i].wayland === w) return hs[i];
        return null;
    }
    function isMinimised(w) {
        const h = hyprOf(w);
        return !!(h && h.workspace && h.workspace.name === "special:minimized");
    }
    function addr(h) { return "address:0x" + String(h.address).replace(/^0x/, ""); }
    // Via obuntu-window: it never restores into (or leaves open) the hidden
    // minimised workspace, which made minimise look broken.
    function restore(w) {
        const h = hyprOf(w);
        if (h) Quickshell.execDetached(["obuntu-window", "restore", "0x" + String(h.address).replace(/^0x/, "")]);
        else w.activate();
    }
    function minimise(w) {
        const h = hyprOf(w);
        if (h) Quickshell.execDetached(["obuntu-window", "minimise", "0x" + String(h.address).replace(/^0x/, "")]);
    }
    function anyMinimised(app) { return windowsOf(app.appIds).some(w => isMinimised(w)); }
    function allMinimised(app) { const ws = windowsOf(app.appIds); return ws.length > 0 && ws.every(w => isMinimised(w)); }

    // Focus the app (restoring minimised windows); when it's already focused, move to its next window
    function focusOrLaunch(app) {
        const ws = windowsOf(app.appIds);
        if (!ws.length) { launch(app); return; }
        const visible = ws.filter(w => !isMinimised(w));
        if (!visible.length) { ws.forEach(w => restore(w)); return; }
        const i = visible.findIndex(w => w.activated);
        visible[i < 0 ? 0 : (i + 1) % visible.length].activate();
    }

    Process { id: pinWriter }
    function savePins(list) {
        dock.pins = list;
        const dir = Quickshell.env("HOME") + "/.config/obuntu";
        pinWriter.command = ["sh", "-c", "mkdir -p \"$1\" && printf '%s\\n' \"$2\" > \"$1/dock.json\"", "_", dir, JSON.stringify(list, null, 2)];
        pinWriter.running = true;
    }
    function isPinned(app) { return dock.pins.some(p => p.name === app.name); }
    function togglePin(app) {
        if (isPinned(app)) { savePins(dock.pins.filter(p => p.name !== app.name)); return; }
        savePins(dock.pins.concat([{ name: app.name, icon: app.icon || "", entryId: app.entry ? app.entry.id : "", appIds: app.appIds, cmd: "" }]));
    }

    // One shared right-click menu
    property var menuApp: null
    property Item menuAnchor: null
    function openMenu(app, item) {
        if (menu.visible && dock.menuApp && dock.menuApp.name === app.name) { menu.visible = false; return; }
        dock.menuApp = app;
        dock.menuAnchor = item;
        menu.visible = true;
    }

    // Everything is laid out at the base (Small) size and scaled, so Medium and
    // Large keep the same thin look. Auto-hide slides it below the screen edge.
    Item {
        id: content
        width: row.implicitWidth + 16
        height: 36
        scale: dock.k
        transformOrigin: Item.TopLeft
        y: dock.shown ? 0 : dock.implicitHeight + 8
        opacity: dock.shown ? 1 : 0
        Behavior on y { NumberAnimation { duration: 180; easing.type: Easing.OutCubic } }
        Behavior on opacity { NumberAnimation { duration: 160 } }

        // Crisp flat obsidian strip matching TopBar & Go... card
        Rectangle {
            anchors.fill: parent
            radius: 4
            color: dock.theme.bg
            opacity: 0.96
            border.width: 1
            border.color: dock.theme.border
        }

        RowLayout {
            id: row
            anchors.centerIn: parent
            spacing: 2

            // Obuntu mark launcher (left anchor, mirrors TopBar -> Go... Super+Space)
            Item {
                id: menuBtn
                implicitWidth: 34
                implicitHeight: 30

                Rectangle {
                    anchors.fill: parent
                    radius: 4
                    color: menuMouse.containsMouse ? dock.theme.surface : "transparent"
                    scale: menuMouse.containsMouse ? 1.12 : 1.0
                    Behavior on scale { NumberAnimation { duration: 140; easing.type: Easing.OutBack } }
                    Behavior on color { ColorAnimation { duration: 120 } }

                    Shape {
                        anchors.centerIn: parent
                        width: 16
                        height: 16
                        preferredRendererType: Shape.CurveRenderer
                        ShapePath {
                            fillColor: "transparent"
                            strokeColor: menuMouse.containsMouse ? dock.theme.cyan : dock.theme.accent
                            strokeWidth: 2.2
                            capStyle: ShapePath.RoundCap
                            PathSvg { path: "M12.5 9.2A5.5 5.5 0 1 1 7.0 3.7" }
                        }
                        ShapePath {
                            fillColor: menuMouse.containsMouse ? dock.theme.accent2 : dock.theme.accent
                            strokeColor: "transparent"
                            PathSvg { path: "M10.2 1.2h4.2a1 1 0 0 1 1 1v4.2a1 1 0 0 1-1 1h-4.2a1 1 0 0 1-1-1V2.2a1 1 0 0 1 1-1z" }
                        }
                    }
                }

                MouseArea {
                    id: menuMouse
                    anchors.fill: parent
                    hoverEnabled: true
                    cursorShape: Qt.PointingHandCursor
                    onClicked: Quickshell.execDetached(["obuntu-menu"])
                }

                PopupWindow {
                    anchor.item: menuBtn
                    anchor.rect.x: menuBtn.width / 2 - implicitWidth / 2
                    anchor.rect.y: -implicitHeight - 6
                    implicitWidth: menuTip.implicitWidth + 14
                    implicitHeight: menuTip.implicitHeight + 8
                    visible: menuMouse.containsMouse
                    color: "transparent"
                    Rectangle {
                        anchors.fill: parent
                        radius: 2
                        color: dock.theme.bg
                        border.width: 1
                        border.color: dock.theme.border
                        Text {
                            id: menuTip
                            anchors.centerIn: parent
                            text: "Go...  Super+Space"
                            color: dock.theme.fg
                            font.family: "JetBrains Mono"
                            font.pixelSize: 11
                        }
                    }
                }
            }

            // Hairline separator
            Rectangle {
                Layout.preferredWidth: 1
                Layout.preferredHeight: 16
                Layout.leftMargin: 3
                Layout.rightMargin: 3
                color: dock.theme.border
            }

            // Minimal monochrome app slots
            Repeater {
                model: dock.pins
                delegate: Item {
                    id: slot
                    required property var modelData
                    readonly property var win: {
                        ToplevelManager.toplevels.values.length;
                        return dock.openWindow(modelData.appIds || []);
                    }
                    readonly property bool isOpen: slot.win !== null
                    readonly property bool isFocused: slot.win !== null && slot.win.activated
                    implicitWidth: 34
                    implicitHeight: 30

                    Rectangle {
                        id: tile
                        anchors.fill: parent
                        radius: 4
                        color: mouse.containsMouse ? dock.theme.surface : "transparent"
                        scale: mouse.containsMouse ? 1.12 : 1.0
                        Behavior on scale { NumberAnimation { duration: 140; easing.type: Easing.OutBack } }
                        Behavior on color { ColorAnimation { duration: 120 } }

                        Shape {
                            anchors.centerIn: parent
                            width: 18
                            height: 18
                            preferredRendererType: Shape.CurveRenderer
                            ShapePath {
                                strokeColor: mouse.containsMouse
                                    ? dock.theme.cyan
                                    : (slot.isFocused ? dock.theme.accent : (slot.isOpen ? dock.theme.fg : dock.theme.muted))
                                strokeWidth: 1.75
                                fillColor: "transparent"
                                capStyle: ShapePath.RoundCap
                                joinStyle: ShapePath.RoundJoin
                                PathSvg { path: dock.glyphs[slot.modelData.glyph] || "" }
                            }
                            transform: Scale { xScale: 0.75; yScale: 0.75 }
                            visible: !!slot.modelData.glyph
                        }
                        Image {
                            anchors.centerIn: parent
                            visible: !slot.modelData.glyph
                            width: 18; height: 18
                            source: dock.iconUrl(slot.modelData.icon)
                            sourceSize.width: 36; sourceSize.height: 36
                            smooth: true
                            asynchronous: true
                            opacity: mouse.containsMouse || slot.isFocused ? 1 : 0.6
                        }
                    }

                    // Razor-thin 2px active bar (matches TopBar workspace underline);
                    // a hollow outline when all its windows are minimised
                    // One thin dot per open window (up to 3); accent when focused,
                    // hollow when all of them are minimised
                    Row {
                        readonly property bool hidden: { Hyprland.toplevels.values.length; return dock.allMinimised(slot.modelData); }
                        readonly property int count: { ToplevelManager.toplevels.values.length; return Math.min(3, dock.windowsOf(slot.modelData.appIds).length); }
                        anchors.horizontalCenter: parent.horizontalCenter
                        anchors.bottom: parent.bottom
                        spacing: 2
                        visible: slot.isOpen && count > 0
                        Repeater {
                            model: parent.count
                            Rectangle {
                                width: slot.isFocused && index === 0 ? 10 : 4
                                height: parent.hidden ? 3 : 2
                                radius: 1
                                color: parent.hidden ? "transparent" : (slot.isFocused ? dock.theme.accent : dock.theme.muted)
                                border.width: parent.hidden ? 1 : 0
                                border.color: dock.theme.muted
                                Behavior on width { NumberAnimation { duration: 100 } }
                            }
                        }
                    }

                    MouseArea {
                        id: mouse
                        anchors.fill: parent
                        hoverEnabled: true
                        acceptedButtons: Qt.LeftButton | Qt.MiddleButton | Qt.RightButton
                        cursorShape: Qt.PointingHandCursor
                        onClicked: m => {
                            if (m.button === Qt.RightButton) dock.openMenu(slot.modelData, tile);
                            else if (m.button === Qt.MiddleButton) dock.launch(slot.modelData);
                            else dock.focusOrLaunch(slot.modelData);
                        }
                    }

                    PopupWindow {
                        anchor.item: tile
                        anchor.rect.x: tile.width / 2 - implicitWidth / 2
                        anchor.rect.y: -implicitHeight - 6
                        implicitWidth: label.implicitWidth + 14
                        implicitHeight: label.implicitHeight + 8
                        visible: mouse.containsMouse && !menu.visible
                        color: "transparent"
                        Rectangle {
                            anchors.fill: parent
                            radius: 2
                            color: dock.theme.bg
                            border.width: 1
                            border.color: dock.theme.border
                            Text {
                                id: label
                                anchors.centerIn: parent
                                text: slot.modelData.hint
                                    ? (slot.modelData.name + "  " + slot.modelData.hint)
                                    : slot.modelData.name
                                color: dock.theme.fg
                                font.family: "JetBrains Mono"
                                font.pixelSize: 11
                            }
                        }
                    }
                }
            }

            // Hairline between pinned and other running apps
            Rectangle {
                visible: dock.others.length > 0
                Layout.preferredWidth: 1
                Layout.preferredHeight: 16
                Layout.leftMargin: 3
                Layout.rightMargin: 3
                color: dock.theme.border
            }

            Repeater {
                model: dock.others
                delegate: Item {
                    id: run
                    required property var modelData
                    readonly property var wins: { ToplevelManager.toplevels.values.length; return dock.windowsOf(modelData.appIds); }
                    readonly property bool isFocused: wins.some(w => w.activated)
                    implicitWidth: 34
                    implicitHeight: 30

                    Rectangle {
                        id: runTile
                        anchors.fill: parent
                        radius: 4
                        color: runMouse.containsMouse ? dock.theme.surface : "transparent"
                        scale: runMouse.containsMouse ? 1.12 : 1.0
                        Behavior on scale { NumberAnimation { duration: 140; easing.type: Easing.OutBack } }
                        Behavior on color { ColorAnimation { duration: 120 } }

                        Image {
                            id: runIcon
                            anchors.centerIn: parent
                            width: 18; height: 18
                            source: dock.iconUrl(run.modelData.icon)
                            sourceSize.width: 36; sourceSize.height: 36
                            smooth: true
                            asynchronous: true
                            visible: status === Image.Ready
                            opacity: runMouse.containsMouse || run.isFocused ? 1 : 0.6
                            Behavior on opacity { NumberAnimation { duration: 120 } }
                        }
                        // No icon: initial letter in the dock's mono style
                        Text {
                            anchors.centerIn: parent
                            visible: !runIcon.visible
                            text: (run.modelData.name || "?").charAt(0).toUpperCase()
                            color: runMouse.containsMouse ? dock.theme.cyan : (run.isFocused ? dock.theme.accent : dock.theme.fg)
                            font.family: "JetBrains Mono"
                            font.pixelSize: 13
                            font.bold: true
                        }
                    }

                    // One thin dot per open window (up to 3); accent when focused,
                    // hollow when all of them are minimised
                    Row {
                        readonly property bool hidden: { Hyprland.toplevels.values.length; return dock.allMinimised(run.modelData); }
                        readonly property int count: { ToplevelManager.toplevels.values.length; return Math.min(3, dock.windowsOf(run.modelData.appIds).length); }
                        anchors.horizontalCenter: parent.horizontalCenter
                        anchors.bottom: parent.bottom
                        spacing: 2
                        visible: count > 0
                        Repeater {
                            model: parent.count
                            Rectangle {
                                width: run.isFocused && index === 0 ? 10 : 4
                                height: parent.hidden ? 3 : 2
                                radius: 1
                                color: parent.hidden ? "transparent" : (run.isFocused ? dock.theme.accent : dock.theme.muted)
                                border.width: parent.hidden ? 1 : 0
                                border.color: dock.theme.muted
                                Behavior on width { NumberAnimation { duration: 100 } }
                            }
                        }
                    }

                    MouseArea {
                        id: runMouse
                        anchors.fill: parent
                        hoverEnabled: true
                        acceptedButtons: Qt.LeftButton | Qt.MiddleButton | Qt.RightButton
                        cursorShape: Qt.PointingHandCursor
                        onClicked: m => {
                            if (m.button === Qt.RightButton) dock.openMenu(run.modelData, runTile);
                            else if (m.button === Qt.MiddleButton) dock.launch(run.modelData);
                            else dock.focusOrLaunch(run.modelData);
                        }
                    }

                    PopupWindow {
                        anchor.item: runTile
                        anchor.rect.x: runTile.width / 2 - implicitWidth / 2
                        anchor.rect.y: -implicitHeight - 6
                        implicitWidth: runLabel.implicitWidth + 14
                        implicitHeight: runLabel.implicitHeight + 8
                        visible: runMouse.containsMouse && !menu.visible
                        color: "transparent"
                        Rectangle {
                            anchors.fill: parent
                            radius: 2
                            color: dock.theme.bg
                            border.width: 1
                            border.color: dock.theme.border
                            Text {
                                id: runLabel
                                anchors.centerIn: parent
                                text: run.modelData.name + (run.wins.length > 1 ? "  ×" + run.wins.length : "")
                                color: dock.theme.fg
                                font.family: "JetBrains Mono"
                                font.pixelSize: 11
                            }
                        }
                    }
                }
            }
        }
    }

    // Auto-hide: hovering the bottom edge (or the dock itself) shows it
    MouseArea {
        id: edge
        anchors.fill: parent
        hoverEnabled: true
        acceptedButtons: Qt.NoButton
        propagateComposedEvents: true
        z: -1
    }
    Timer {
        id: hideDelay
        interval: 700
        onTriggered: dock.hovering = edge.containsMouse
    }
    Connections {
        target: edge
        function onContainsMouseChanged() {
            if (edge.containsMouse) { hideDelay.stop(); dock.hovering = true; }
            else hideDelay.restart();
        }
    }

    // Right-click menu: the app's windows, New window, Pin/Unpin, Close
    PopupWindow {
        id: menu
        visible: false
        anchor.item: dock.menuAnchor
        anchor.rect.x: dock.menuAnchor ? dock.menuAnchor.width / 2 - implicitWidth / 2 : 0
        anchor.rect.y: -implicitHeight - 6
        implicitWidth: 240
        implicitHeight: menuCol.implicitHeight + 10
        color: "transparent"
        readonly property var wins: { ToplevelManager.toplevels.values.length; return dock.menuApp ? dock.windowsOf(dock.menuApp.appIds) : []; }
        onVisibleChanged: if (visible) menuTimer.restart()
        Timer { id: menuTimer; interval: 5000; onTriggered: if (!menuHover.containsMouse) menu.visible = false }

        Rectangle {
            anchors.fill: parent
            radius: 2
            color: dock.theme.bg
            border.width: 1
            border.color: dock.theme.border
            MouseArea { id: menuHover; anchors.fill: parent; hoverEnabled: true; onExited: menuTimer.restart() }

            ColumnLayout {
                id: menuCol
                anchors.left: parent.left
                anchors.right: parent.right
                anchors.top: parent.top
                anchors.margins: 5
                spacing: 0
                Repeater {
                    model: menu.wins
                    delegate: MenuItem {
                        required property var modelData
                        readonly property bool mini: { Hyprland.toplevels.values.length; return dock.isMinimised(modelData); }
                        text: (modelData.activated ? "● " : mini ? "○ " : "  ") + (modelData.title || (dock.menuApp ? dock.menuApp.name : ""))
                        onPicked: { if (mini) dock.restore(modelData); else modelData.activate(); menu.visible = false; }
                    }
                }
                Rectangle { visible: menu.wins.length > 0; Layout.fillWidth: true; implicitHeight: 1; color: dock.theme.border; Layout.topMargin: 3; Layout.bottomMargin: 3 }
                MenuItem {
                    text: menu.wins.length ? "+ New window" : "+ Open"
                    onPicked: { dock.launch(dock.menuApp); menu.visible = false; }
                }
                MenuItem {
                    readonly property bool allMin: { Hyprland.toplevels.values.length; return dock.menuApp ? dock.allMinimised(dock.menuApp) : false; }
                    visible: menu.wins.length > 0
                    text: allMin ? "↑ Restore" : "↓ Minimise" + (menu.wins.length > 1 ? " all" : "")
                    onPicked: {
                        menu.wins.forEach(w => allMin ? dock.restore(w) : dock.minimise(w));
                        menu.visible = false;
                    }
                }
                MenuItem {
                    text: dock.menuApp && dock.isPinned(dock.menuApp) ? "- Unpin from dock" : "+ Pin to dock"
                    onPicked: { dock.togglePin(dock.menuApp); menu.visible = false; }
                }
                MenuItem {
                    visible: menu.wins.length > 0
                    danger: true
                    text: menu.wins.length > 1 ? "× Close all " + menu.wins.length + " windows" : "× Close"
                    onPicked: { menu.wins.slice().forEach(w => w.close()); menu.visible = false; }
                }
            }
        }
    }

    component MenuItem: Item {
        id: mi
        property string text: ""
        property bool danger: false
        signal picked()
        Layout.fillWidth: true
        implicitHeight: 26
        Rectangle { anchors.fill: parent; radius: 2; color: miMa.containsMouse ? dock.theme.surface : "transparent" }
        Text {
            anchors.verticalCenter: parent.verticalCenter
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.leftMargin: 8
            anchors.rightMargin: 8
            text: mi.text
            elide: Text.ElideRight
            color: mi.danger ? dock.theme.red : (miMa.containsMouse ? dock.theme.cyan : dock.theme.fg)
            font.family: "JetBrains Mono"
            font.pixelSize: 11
        }
        MouseArea { id: miMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: mi.picked() }
    }
}
