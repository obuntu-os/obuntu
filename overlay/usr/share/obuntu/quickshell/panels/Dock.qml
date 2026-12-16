import Quickshell
import Quickshell.Wayland
import Quickshell.Hyprland
import Quickshell.Widgets
import Quickshell.Io
import QtQuick
import QtQuick.Shapes
import QtQuick.Layouts
import qs.controls
import qs.theme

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
    readonly property bool shown: autohide === "off" || hovering || menu.visible || kbActive
                                  || (autohide === "smart" && !busyDesk)

    // ---- Keyboard access ----------------------------------------------
    // `qs -p /usr/share/obuntu/quickshell/shell.qml ipc call shell dock` (shell.qml) focuses the dock on the focused monitor:
    // Left/Right/Home/End move, Enter/Space open or focus the app, Shift+F10 /
    // Menu key / Up opens its menu (Up/Down/Enter/Escape inside), Escape leaves.
    // The dock only holds the keyboard while in this mode, and lets go after
    // 20 s without a key so a stray call can never trap typing.
    property bool kbActive: false
    WlrLayershell.keyboardFocus: kbActive ? WlrKeyboardFocus.Exclusive : WlrKeyboardFocus.None
    function kbFocus() {
        if (!dock.visible) return;
        dock.kbActive = true;
        kbIdle.restart();
        kbFocusTimer.restart();
    }
    function kbRelease() {
        menu.visible = false;
        // Qt keeps the last focused tile focused: without this its ring and tooltip
        // came back on the next right-click (the menu activates the dock window).
        // Focus first: activeFocusOnTab can't turn off while a tile has the focus.
        kbSink.forceActiveFocus();
        dock.kbActive = false;
    }
    Timer { id: kbFocusTimer; interval: 40; onTriggered: menuBtn.forceActiveFocus(Qt.TabFocusReason) }
    Timer { id: kbIdle; interval: 20000; onTriggered: dock.kbRelease() }
    function tiles() {
        const out = [];
        for (let i = 0; i < row.children.length; i++) {
            const k = row.children[i];
            if (k && k._dockTile === true && k.visible) out.push(k);
        }
        return out;
    }
    function moveTile(from, step) {         // -1/+1 wraps, or "first"/"last"
        const t = dock.tiles();
        if (!t.length) return;
        let i = t.indexOf(from);
        if (step === "first") i = 0;
        else if (step === "last") i = t.length - 1;
        else i = (i + step + t.length) % t.length;
        t[i].forceActiveFocus(Qt.TabFocusReason);
    }
    // Shared key handling for every dock tile. `app` is null for the menu button.
    function tileKey(ev, tile, app, activate) {
        kbIdle.restart();
        const k = ev.key;
        if (menu.visible) {
            const items = dock.menuItems();
            if (k === Qt.Key_Down || k === Qt.Key_Tab) dock.menuSel((menu.kbIndex + 1) % Math.max(1, items.length));
            else if (k === Qt.Key_Up || k === Qt.Key_Backtab) dock.menuSel((menu.kbIndex - 1 + items.length) % Math.max(1, items.length));
            else if (k === Qt.Key_Home) dock.menuSel(0);
            else if (k === Qt.Key_End) dock.menuSel(items.length - 1);
            else if (Theme.isActivate(ev)) { const it = items[menu.kbIndex]; if (it) { it.picked(); if (!menu.visible) dock.kbRelease(); } }
            else if (k === Qt.Key_Escape || k === Qt.Key_Left || k === Qt.Key_Right) menu.visible = false;
            else return;
            ev.accepted = true;
            return;
        }
        if (Theme.isActivate(ev)) { activate(); dock.kbRelease(); }
        else if (k === Qt.Key_Right) dock.moveTile(tile, 1);
        else if (k === Qt.Key_Left) dock.moveTile(tile, -1);
        else if (k === Qt.Key_Home) dock.moveTile(tile, "first");
        else if (k === Qt.Key_End) dock.moveTile(tile, "last");
        else if (app && (Theme.isMenuKey(ev) || k === Qt.Key_Up)) { dock.openMenu(app, tile.tileRect); menu.kbIndex = -1; menuSelTimer.restart(); }
        else if (k === Qt.Key_Escape) dock.kbRelease();
        else return;
        ev.accepted = true;
    }
    function menuItems() {
        const out = [];
        for (let i = 0; i < menuCol.children.length; i++) {
            const k = menuCol.children[i];
            if (k && k._menuItem === true && k.visible) out.push(k);
        }
        return out;
    }
    function menuSel(i) {
        const items = dock.menuItems();
        menu.kbIndex = i;
        for (let j = 0; j < items.length; j++) items[j].kbOn = (j === i);
    }
    Timer { id: menuSelTimer; interval: 30; onTriggered: dock.menuSel(0) }

    // Not mapped until dock-settings.json has been read (or found missing): mapped
    // with the defaults first, an auto-hiding dock reserved 54 px that Hyprland kept
    // after the real setting loaded, so windows stopped short of the bottom and the
    // hidden dock's trigger strip sat above the screen edge (never revealed).
    property bool settingsLoaded: false
    visible: settingsLoaded && !hiddenByUser
    anchors.bottom: true
    margins.bottom: autohide === "off" ? 6 : 0
    exclusiveZone: (visible && autohide === "off") ? (implicitHeight + 6) : 0
    implicitWidth: Math.ceil((row.implicitWidth + 16) * k)
    // When hidden only a thin strip stays at the screen edge to catch the mouse
    implicitHeight: shown ? Math.ceil(36 * k) + (autohide === "off" ? 0 : 6) : 3

    FileView {
        path: Quickshell.env("HOME") + "/.config/obuntu/dock-settings.json"
        printErrors: false   // optional file: a missing one is normal, not log spam
        watchChanges: true
        onFileChanged: reload()
        onLoaded: {
            try {
                const j = JSON.parse(text());
                dock.dsize = j.size || "small";
                dock.autohide = j.autohide || "off";
            } catch (e) {}
            dock.settingsLoaded = true;
        }
        onLoadFailed: dock.settingsLoaded = true
    }
    color: "transparent"
    WlrLayershell.namespace: "obuntu-dock"

    FileView {
        path: Quickshell.env("HOME") + "/.config/obuntu/dock-hidden"
        printErrors: false   // optional file: a missing one is normal, not log spam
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
        { name: "Monitor",  hint: "Super+Shift+T", glyph: "monitor",  cmd: "obuntu-launch terminal --float btop", appIds: ["obuntu-float", "dev.obuntu.float"] },
        { name: "AI",       hint: "Super+Ctrl+X",  glyph: "ai",       cmd: "obuntu-ai panel",   appIds: ["obuntu-ai", "dev.obuntu.ai"] },
        { name: "Setup",    hint: "Super+Ctrl+Alt+S", glyph: "settings", cmd: "obuntu-menu setup", appIds: [] }
    ]

    FileView {
        path: Quickshell.env("HOME") + "/.config/obuntu/dock.json"
        printErrors: false   // optional file: a missing one is normal, not log spam
        watchChanges: true
        onFileChanged: reload()
        onLoaded: {
            try {
                const p = JSON.parse(text());
                if (Array.isArray(p) && p.length) dock.pins = p;
            } catch (e) {}
        }
    }

    // Default apps (obuntu-default-apps writes ~/.config/obuntu/defaults.json as
    // {"browser": "firefox.desktop", ...}). Pins that run `obuntu-launch browser|
    // terminal|files` take the chosen app's icon and window ids, so the dock shows
    // (and the running dots match) whatever you picked; the command stays the same.
    property var defaults: ({})
    FileView {
        path: (Quickshell.env("XDG_CONFIG_HOME") || (Quickshell.env("HOME") + "/.config")) + "/obuntu/defaults.json"
        printErrors: false   // optional file: a missing one is normal, not log spam
        watchChanges: true
        onFileChanged: reload()
        onLoaded: { try { const j = JSON.parse(text()); dock.defaults = (j && typeof j === "object") ? j : {}; } catch (e) { dock.defaults = {}; } }
        onLoadFailed: dock.defaults = ({})
    }
    // The system's own default browser, for when none was picked in Default apps
    // (or it was changed elsewhere, e.g. a browser's "make default"). `sync` also
    // copies such changes into defaults.json, which the FileView above picks up.
    property string sysBrowser: ""
    Process {
        id: sysBrowserProc
        command: ["sh", "-c", "obuntu-default-apps sync >/dev/null 2>&1; xdg-settings get default-web-browser 2>/dev/null"]
        stdout: StdioCollector { onStreamFinished: dock.sysBrowser = this.text.trim() }
    }
    function refreshSysBrowser() { if (!sysBrowserProc.running) sysBrowserProc.running = true; }
    Component.onCompleted: { refreshSysBrowser(); FocusGuard.addPassWindow(dock); }
    FileView {     // xdg-settings / xdg-mime write the default here
        path: (Quickshell.env("XDG_CONFIG_HOME") || (Quickshell.env("HOME") + "/.config")) + "/mimeapps.list"
        printErrors: false   // optional file: a missing one is normal, not log spam
        watchChanges: true
        onFileChanged: { reload(); dock.refreshSysBrowser(); }
    }
    Timer { interval: 300000; running: true; repeat: true; onTriggered: dock.refreshSysBrowser() }
    // The pin's default-app kind: from its command, or for the built-in pins (whose
    // saved dock.json may still carry an older command) from their glyph
    function defaultKind(pin) {
        const m = /^\s*obuntu-launch\s+(browser|terminal|files)\s*$/.exec(pin.cmd || "");
        if (m) return m[1];
        return ["browser", "terminal", "files"].indexOf(pin.glyph) >= 0 ? pin.glyph : "";
    }
    function resolvePin(pin) {
        // Older saved Monitor pins ran btop in foot: use the default terminal (Ghostty) like Super+Shift+T
        if (/^\s*footclient\b.*-e btop\b/.test(pin.cmd || ""))
            pin = Object.assign({}, pin, { cmd: "obuntu-launch terminal --float btop", appIds: ["obuntu-float", "dev.obuntu.float"] });
        const kind = dock.defaultKind(pin);
        // Built-in Terminal/Browser/Files pins always go through obuntu-launch (an older
        // saved dock.json may still say "footclient || foot")
        if (kind && pin.cmd !== "obuntu-launch " + kind) {
            const ids = (pin.appIds || []).slice();
            if (kind === "terminal" && ids.indexOf("com.mitchellh.ghostty") < 0) ids.unshift("com.mitchellh.ghostty");
            pin = Object.assign({}, pin, { cmd: "obuntu-launch " + kind, appIds: ids });
        }
        const desk = kind ? String(dock.defaults[kind] || (kind === "browser" ? dock.sysBrowser : "") || "") : "";
        if (!desk) return pin;
        const e = DesktopEntries.byId(desk.replace(/^.*\//, "").replace(/\.desktop$/, ""));
        if (!e) return pin;
        const ids = [e.id, e.startupClass];
        const exe = (e.command && e.command.length) ? String(e.command[0]).replace(/^.*\//, "") : "";
        if (exe) ids.push(exe);
        const appIds = [];
        for (const i of ids) {
            if (!i) continue;
            for (const v of [i, i.toLowerCase()]) if (appIds.indexOf(v) < 0) appIds.push(v);
        }
        // Keep the thin monochrome glyph (the dock's look); the default app only decides
        // which windows count as this pin and what gets launched
        return Object.assign({}, pin, { entryId: e.id, appIds: appIds, cmd: "obuntu-launch " + kind });
    }
    readonly property var shownPins: {
        DesktopEntries.applications.values.length;      // re-resolve once entries (re)load
        dock.defaults;
        dock.sysBrowser;
        return dock.pins.map(p => dock.resolvePin(p));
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
        const pinned = [].concat(...dock.shownPins.map(p => p.appIds || []));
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
        // Passive: stays hovered while the pointer is over the icons' own MouseAreas,
        // so an auto-hidden dock doesn't slide away while you're using it
        HoverHandler {
            id: dockHover
            onHoveredChanged: {
                if (hovered) { hideDelay.stop(); dock.hovering = true; }
                else hideDelay.restart();
            }
        }
        id: content
        width: row.implicitWidth + 16
        Item { id: kbSink }
        // Last child, on top: sees every press first, closes another open popup
        // (the dock is let through popups' focus grabs, see FocusGuard) and passes
        // the press on, so one click both closes the popup and opens the app
        MouseArea {
            z: 100
            anchors.fill: parent
            acceptedButtons: Qt.AllButtons
            onPressed: mouse => { FocusGuard.barPressed(dock); mouse.accepted = false; }
        }
        height: 36
        scale: dock.k
        transformOrigin: Item.TopLeft
        y: dock.shown ? 0 : dock.implicitHeight + 8
        opacity: dock.shown ? 1 : 0
        Behavior on y { NumberAnimation { duration: Theme.normal; easing.type: Theme.easing } }
        Behavior on opacity { NumberAnimation { duration: Theme.normal } }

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
                readonly property bool _dockTile: true
                implicitWidth: 34
                implicitHeight: 30
                readonly property real radius: 4
                activeFocusOnTab: dock.kbActive
                Keys.onPressed: ev => dock.tileKey(ev, menuBtn, null, () => Quickshell.execDetached(["obuntu-menu"]))
                Accessible.role: Accessible.Button
                Accessible.name: "Search apps, settings and files"
                Accessible.description: "Super+Space"
                Accessible.onPressAction: Quickshell.execDetached(["obuntu-menu"])
                FocusRing { gap: 0 }

                Rectangle {
                    anchors.fill: parent
                    radius: 4
                    color: menuMouse.containsMouse ? dock.theme.surface : "transparent"
                    scale: menuMouse.containsMouse ? 1.12 : 1.0
                    Behavior on scale { NumberAnimation { duration: Theme.fast; easing.type: Easing.OutBack } }
                    Behavior on color { ColorAnimation { duration: Theme.fast } }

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
                    visible: menuMouse.containsMouse || (menuBtn.activeFocus && dock.kbActive)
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
                            font.family: Theme.mono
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
                model: dock.shownPins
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
                    readonly property bool _dockTile: true
                    readonly property Item tileRect: tile
                    readonly property real radius: 4
                    activeFocusOnTab: dock.kbActive
                    Keys.onPressed: ev => dock.tileKey(ev, slot, slot.modelData, () => dock.focusOrLaunch(slot.modelData))
                    Accessible.role: Accessible.Button
                    Accessible.name: slot.modelData.name + (slot.isOpen ? ", running" : "")
                    Accessible.description: slot.modelData.hint || ""
                    Accessible.onPressAction: dock.focusOrLaunch(slot.modelData)
                    FocusRing { gap: 0 }

                    Rectangle {
                        id: tile
                        anchors.fill: parent
                        radius: 4
                        color: mouse.containsMouse ? dock.theme.surface : "transparent"
                        scale: mouse.containsMouse ? 1.12 : 1.0
                        Behavior on scale { NumberAnimation { duration: Theme.fast; easing.type: Easing.OutBack } }
                        Behavior on color { ColorAnimation { duration: Theme.fast } }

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
                                Behavior on width { NumberAnimation { duration: Theme.fast } }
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
                        visible: (mouse.containsMouse || (slot.activeFocus && dock.kbActive)) && !menu.visible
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
                                font.family: Theme.mono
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
                    readonly property bool _dockTile: true
                    readonly property Item tileRect: runTile
                    readonly property real radius: 4
                    activeFocusOnTab: dock.kbActive
                    Keys.onPressed: ev => dock.tileKey(ev, run, run.modelData, () => dock.focusOrLaunch(run.modelData))
                    Accessible.role: Accessible.Button
                    Accessible.name: run.modelData.name + ", " + run.wins.length + (run.wins.length === 1 ? " window" : " windows")
                    Accessible.onPressAction: dock.focusOrLaunch(run.modelData)
                    FocusRing { gap: 0 }

                    Rectangle {
                        id: runTile
                        anchors.fill: parent
                        radius: 4
                        color: runMouse.containsMouse ? dock.theme.surface : "transparent"
                        scale: runMouse.containsMouse ? 1.12 : 1.0
                        Behavior on scale { NumberAnimation { duration: Theme.fast; easing.type: Easing.OutBack } }
                        Behavior on color { ColorAnimation { duration: Theme.fast } }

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
                            Behavior on opacity { NumberAnimation { duration: Theme.fast } }
                        }
                        // No icon: initial letter in the dock's mono style
                        Text {
                            anchors.centerIn: parent
                            visible: !runIcon.visible
                            text: (run.modelData.name || "?").charAt(0).toUpperCase()
                            color: runMouse.containsMouse ? dock.theme.cyan : (run.isFocused ? dock.theme.accent : dock.theme.fg)
                            font.family: Theme.mono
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
                                Behavior on width { NumberAnimation { duration: Theme.fast } }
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
                        visible: (runMouse.containsMouse || (run.activeFocus && dock.kbActive)) && !menu.visible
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
                                font.family: Theme.mono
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
        interval: 1000
        onTriggered: dock.hovering = edge.containsMouse || dockHover.hovered
    }
    Connections {
        target: edge
        function onContainsMouseChanged() {
            if (edge.containsMouse) { hideDelay.stop(); dock.hovering = true; }
            else hideDelay.restart();
        }
    }

    // The menu closes on a click on an app window, the bar or another monitor (the dock
    // itself is allowed, so right-clicking the same icon still toggles), Esc, another
    // panel opening and focus / workspace changes. The menu holds the xdg popup grab
    // (an outside click closes it), never a Hyprland focus grab: that blocked the
    // pointer from the popup, so its items could not be clicked. In keyboard mode
    // keys stay with the dock, so no grab at all then.
    Component.onDestruction: FocusGuard.removePassWindow(dock)
    PopupDismiss {
        id: menuDismiss
        name: "dock-menu"
        active: menu.visible
        screen: dock.screen
        backdrop: false
        grab: false
        windows: [menu, dock]
        onDismissed: menu.visible = false
    }
    // Keyboard mode lets go when a password prompt opens or focus moves to an app
    Connections {
        target: FocusGuard
        function onAuthOpenChanged() { if (FocusGuard.authOpen && dock.kbActive) dock.kbRelease(); }
        function onFocusEpochChanged() { if (dock.kbActive) dock.kbRelease(); }
    }

    // Right-click menu: the app's windows, New window, Pin/Unpin, Close
    PopupWindow {
        id: menu
        visible: false
        grabFocus: !dock.kbActive
        anchor.item: dock.menuAnchor
        anchor.rect.x: dock.menuAnchor ? dock.menuAnchor.width / 2 - implicitWidth / 2 : 0
        anchor.rect.y: -implicitHeight - 6
        implicitWidth: 240
        implicitHeight: menuCol.implicitHeight + 10
        color: "transparent"
        readonly property var wins: { ToplevelManager.toplevels.values.length; return dock.menuApp ? dock.windowsOf(dock.menuApp.appIds) : []; }
        property int kbIndex: -1            // keyboard-highlighted item (keys stay with the dock window)
        onVisibleChanged: { if (visible) menuTimer.restart(); else dock.menuSel(-1); }
        Timer { id: menuTimer; interval: 5000; onTriggered: if (!menuHover.containsMouse && !dock.kbActive) menu.visible = false }

        Rectangle {
            anchors.fill: parent
            radius: 2
            color: dock.theme.bg
            border.width: 1
            border.color: dock.theme.border
            MouseArea { id: menuHover; anchors.fill: parent; hoverEnabled: true; onExited: menuTimer.restart() }
            // A mouse-opened menu holds the keyboard (xdg grab): Up/Down/Enter/Esc
            focus: true
            Keys.onPressed: ev => { if (!dock.kbActive) dock.tileKey(ev, null, null, null); }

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
        property bool kbOn: false
        readonly property bool _menuItem: true
        signal picked()
        Layout.fillWidth: true
        implicitHeight: 26
        Accessible.role: Accessible.MenuItem
        Accessible.name: mi.text.replace(/^[●○+\-×↑↓ ]+/, "")
        Accessible.selected: mi.kbOn
        Accessible.onPressAction: mi.picked()
        Rectangle {
            anchors.fill: parent; radius: 2
            color: miMa.containsMouse || mi.kbOn ? dock.theme.surface : "transparent"
            border.width: mi.kbOn ? Theme.focusWidth : 0
            border.color: Theme.focusRing
        }
        Text {
            anchors.verticalCenter: parent.verticalCenter
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.leftMargin: 8
            anchors.rightMargin: 8
            text: mi.text
            elide: Text.ElideRight
            color: mi.danger ? dock.theme.red : (miMa.containsMouse ? dock.theme.cyan : dock.theme.fg)
            font.family: Theme.mono
            font.pixelSize: 11
        }
        MouseArea { id: miMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: mi.picked() }
    }

}
