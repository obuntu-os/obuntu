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
// Includes an optional monochrome 3x3 All apps launcher button (toggleable via `obuntu-dock set apps-button on|off`).
// Hide/show live via `obuntu-toggle dock` (Appearance -> Dock Toggle).
// Custom pins live in ~/.config/obuntu/dock.json ([{name, glyph, hint, cmd, appIds}]).
// Running apps that aren't pinned follow after a hairline, with their own icons.
//   click: open / focus (again: next window)   middle-click: new window
//   right-click: that app's windows, New window, Minimise/Restore, Pin/Unpin, Close
// Minimised windows (Super+M or the title bar's yellow dot) live on the hidden
// special:minimized workspace; clicking the app brings them back here.
// Window previews (DockPreview.qml): hover a running app for ~0.4 s for a live thumbnail
// per window; with several windows the first click opens the same popover as a picker
// (arrows / Enter / Delete / Esc), a second click on the icon cycles. "Window previews:
// Off" in the dock options shows titles only.
PanelWindow {
    id: dock
    required property var theme
    property var gridOverlay: null
    property bool hiddenByUser: false

    // Size and auto-hide: ~/.config/obuntu/dock-settings.json (Appearance panel / obuntu-dock)
    property string dsize: "small"            // small | medium | large
    property string autohide: "off"           // off | on | smart (hide when windows are open)
    property bool hovering: false
    property string previews: "on"            // on | off (off = titles only in the popover)
    property string dockStyle: "obuntu"       // obuntu | spacedock (hides built-in dock when spacedock is active)
    property bool appsButton: true            // optional monochrome 3x3 All apps grid button
    property bool _appGridWasOpen: false
    readonly property Item appGridButton: appGridBtn
    function toggleAppGrid() {
        dock.closeMenu();
        dock.pvClose();
        if (dock.gridOverlay) dock.gridOverlay.toggle();
        else Quickshell.execDetached(["obuntu-menu", "grid"]);
    }
    readonly property real k: dsize === "large" ? 1.55 : dsize === "medium" ? 1.25 : 1.0
    readonly property bool busyDesk: {
        const ws = Hyprland.focusedWorkspace;
        if (!ws) return false;
        Hyprland.toplevels.values.length;
        return Hyprland.toplevels.values.some(t => t.workspace && t.workspace.id === ws.id);
    }
    readonly property bool shown: autohide === "off" || hovering || menu.visible || menuReopen.running || menu.over || pvOpen || pvReopen.running || pvPop.over || kbActive
                                  || (autohide === "smart" && !busyDesk)

    // ---- Keyboard access ----------------------------------------------
    // `qs -p /usr/share/obuntu/quickshell/shell.qml ipc call shell dock` (shell.qml) focuses the dock on the focused monitor:
    // Left/Right/Home/End move, Enter/Space open or focus the app, Shift+F10 /
    // Menu key / Up opens its menu (Up/Down/Enter/Escape inside), Escape leaves.
    // The dock only holds the keyboard while in this mode, and lets go after
    // 20 s without a key so a stray call can never trap typing.
    property bool kbActive: false
    WlrLayershell.keyboardFocus: (kbActive && !FocusGuard.locked) ? WlrKeyboardFocus.Exclusive : WlrKeyboardFocus.None
    function kbFocus() {
        if (!dock.visible) return;
        dock.kbActive = true;
        kbIdle.restart();
        kbFocusTimer.restart();
    }
    function kbRelease() {
        dock.closeMenu();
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
    function menuKey(ev) {
        if (!menu.visible) return false;
        const k = ev.key;
        const items = dock.menuItems();
        if (k === Qt.Key_Down || k === Qt.Key_Tab) {
            if (items.length) dock.menuSel((menu.kbIndex + 1) % items.length);
        } else if (k === Qt.Key_Up || k === Qt.Key_Backtab) {
            if (items.length) dock.menuSel(menu.kbIndex <= 0 ? items.length - 1 : menu.kbIndex - 1);
        } else if (k === Qt.Key_Home) {
            if (items.length) dock.menuSel(0);
        } else if (k === Qt.Key_End) {
            if (items.length) dock.menuSel(items.length - 1);
        } else if (Theme.isActivate(ev)) {
            const it = items[menu.kbIndex];
            if (it) { it.picked(); if (!dock.menuOpen && dock.kbActive) dock.kbRelease(); }
        } else if (k === Qt.Key_Escape || k === Qt.Key_Left || k === Qt.Key_Right) {
            dock.closeMenu();
        } else {
            return false;
        }
        return true;
    }
    // Shared key handling for every dock tile. `app` is null for the menu button.
    function tileKey(ev, tile, app, activate) {
        kbIdle.restart();
        const k = ev.key;
        if (dock.pvOpen && dock.pvPicker && pvPop.key(ev)) { ev.accepted = true; return; }
        if (dock.menuKey(ev)) { ev.accepted = true; return; }
        if (Theme.isActivate(ev)) { activate(); if (!dock.pvOpen) dock.kbRelease(); }
        else if (k === Qt.Key_Right) dock.moveTile(tile, 1);
        else if (k === Qt.Key_Left) dock.moveTile(tile, -1);
        else if (k === Qt.Key_Home) dock.moveTile(tile, "first");
        else if (k === Qt.Key_End) dock.moveTile(tile, "last");
        else if (k === Qt.Key_Escape && dock.pvOpen) dock.pvClose();
        else if (app && (Theme.isMenuKey(ev) || k === Qt.Key_Up)) { dock.openMenu(app, tile.tileRect); menu.kbIndex = -1; }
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
    visible: settingsLoaded && !hiddenByUser && dockStyle !== "spacedock"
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
                dock.previews = j.previews === "off" ? "off" : "on";
                dock.dockStyle = j.style === "spacedock" ? "spacedock" : "obuntu";
                dock.appsButton = j.apps_button !== "off";
            } catch (e) {}
            dock.settingsLoaded = true;
        }
        onLoadFailed: {
            dock.appsButton = true;
            dock.settingsLoaded = true;
        }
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
        { name: "Files",    hint: "Super+Shift+F", glyph: "files",    cmd: "obuntu-launch files", appIds: ["com.thisisgm.flea", "flea", "flea-gui", "thunar", "Thunar"] },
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
            if (kind === "files" && ids.indexOf("com.thisisgm.flea") < 0) ids.unshift("com.thisisgm.flea", "flea", "flea-gui");
            pin = Object.assign({}, pin, { cmd: "obuntu-launch " + kind, appIds: ids });
        }
        const desk = kind ? String(dock.defaults[kind] || (kind === "browser" ? dock.sysBrowser : "") || "") : "";
        if (!desk) return pin;
        const e = DesktopEntries.byId(desk.replace(/^.*\//, "").replace(/\.desktop$/, ""));
        if (!e) return pin;
        const aliases = {
            "com.mitchellh.ghostty": ["com.mitchellh.ghostty", "ghostty"],
            "ghostty": ["com.mitchellh.ghostty", "ghostty"],
            "foot": ["foot", "footclient"],
            "footclient": ["foot", "footclient"],
            "zen": ["zen", "zen-alpha", "zen-browser", "app.zen_browser.zen"],
            "zen-browser": ["zen", "zen-alpha", "zen-browser", "app.zen_browser.zen"],
            "app.zen_browser.zen": ["zen", "zen-alpha", "zen-browser", "app.zen_browser.zen"],
            "com.thisisgm.flea": ["com.thisisgm.flea", "flea", "flea-gui"],
            "flea": ["com.thisisgm.flea", "flea", "flea-gui"],
            "flea-gui": ["com.thisisgm.flea", "flea", "flea-gui"],
            "thunar": ["thunar", "org.xfce.thunar"],
            "org.xfce.thunar": ["thunar", "org.xfce.thunar"],
            "brave-browser": ["brave-browser", "brave"],
            "chromium": ["chromium", "chromium-browser", "org.chromium.chromium"],
            "chromium-browser": ["chromium", "chromium-browser", "org.chromium.chromium"],
            "google-chrome": ["google-chrome", "google-chrome-stable"],
            "firefox": ["firefox", "org.mozilla.firefox"]
        };
        const ids = [e.id, e.startupClass];
        const exe = (e.command && e.command.length) ? String(e.command[0]).replace(/^.*\//, "") : "";
        if (exe) ids.push(exe);
        const appIds = [];
        for (const i of ids) {
            if (!i) continue;
            const low = String(i).toLowerCase();
            const group = aliases[low] ? [i, low].concat(aliases[low]) : [i, low];
            for (const v of group) if (appIds.indexOf(v) < 0) appIds.push(v);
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

    // The windows the dock shows. Tests (tests/qml-smoke/dock-previews.*) put stand-in
    // windows here through Harness.qml; on a real desktop it is always the toplevel list.
    property var stubWins: []
    property var stubLog: []
    function allWindows() { return dock.stubWins.length ? dock.stubWins : ToplevelManager.toplevels.values; }
    function stubSet(specs) {
        dock.stubLog = [];
        dock.stubWins = JSON.parse(specs).w.map(s => ({
            stub: true, appId: s.appId, title: s.title || "", activated: !!s.focused, minimised: !!s.min, sensitive: !!s.sensitive,
            activate: function() { dock.stubDo("activate", this); },
            close: function() { dock.stubDo("close", this); }
        }));
    }
    function stubDo(what, w) {
        dock.stubLog = dock.stubLog.concat([what + " " + w.title]);
        if (what === "close") dock.stubWins = dock.stubWins.filter(x => x !== w);
        if (what === "activate" || what === "restore") {
            dock.stubWins.forEach(x => { x.activated = (x === w); });
            w.minimised = false;
            dock.stubWins = dock.stubWins.slice();
        }
    }
    function hasAppId(appIds, appId) {
        if (!appId || !appIds || !appIds.length) return false;
        const low = String(appId).toLowerCase();
        for (let i = 0; i < appIds.length; i++)
            if (String(appIds[i]).toLowerCase() === low) return true;
        return false;
    }
    function openWindow(appIds) {
        const all = dock.allWindows();
        for (let i = 0; i < all.length; i++)
            if (dock.hasAppId(appIds, all[i].appId)) return all[i];
        return null;
    }
    function windowsOf(appIds) {
        return dock.allWindows().filter(w => dock.hasAppId(appIds, w.appId));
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
        const wins = dock.allWindows();
        const pinned = [].concat(...dock.shownPins.map(p => (p.appIds || []).map(a => String(a).toLowerCase())));
        const byKey = {}, out = [];
        for (const w of wins) {
            if (!w.appId || pinned.indexOf(String(w.appId).toLowerCase()) >= 0) continue;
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
        if (w.stub) return null;
        const hs = Hyprland.toplevels.values;
        for (let i = 0; i < hs.length; i++) if (hs[i].wayland === w) return hs[i];
        return null;
    }
    function isMinimised(w) {
        if (w.stub) return !!w.minimised;
        const h = hyprOf(w);
        return !!(h && h.workspace && h.workspace.name === "special:minimized");
    }
    function addr(h) { return "address:0x" + String(h.address).replace(/^0x/, ""); }
    // Via obuntu-window: it never restores into (or leaves open) the hidden
    // minimised workspace, which made minimise look broken.
    function restore(w) {
        if (w.stub) { dock.stubDo("restore", w); return; }
        const h = hyprOf(w);
        if (h) Quickshell.execDetached(["obuntu-window", "restore", "0x" + String(h.address).replace(/^0x/, "")]);
        else w.activate();
    }
    function minimise(w) {
        if (w.stub) { w.minimised = true; dock.stubWins = dock.stubWins.slice(); return; }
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
        // While the picker holds the keyboard no toplevel is "activated": fall back to the one that was
        // focused when it opened, or "next" would always be the first window (the one already focused)
        let i = visible.findIndex(w => w.activated);
        if (i < 0 && dock.pvFocused) i = visible.indexOf(dock.pvFocused);
        dock.activateSoon(visible[i < 0 ? 0 : (i + 1) % visible.length]);
    }
    // The picker's keyboard layer unmaps right after a choice and Hyprland then re-focuses whatever it
    // thinks should have focus (the window under the pointer), undoing an activate sent in the same
    // breath. So activate once the layer has gone. Stand-in windows (tests) act at once.
    property var pvFocused: null              // the app window that had focus when the picker opened
    property var pvActWin: null
    Timer { id: pvActTimer; interval: 150; onTriggered: { const w = dock.pvActWin; dock.pvActWin = null; if (w) w.activate(); } }
    function activateSoon(w) {
        if (!w) return;
        if (w.stub || !dock.pvWasPicker) { w.activate(); return; }
        dock.pvActWin = w; pvActTimer.restart();
    }
    property bool pvWasPicker: false

    // ---- Window previews -------------------------------------------------
    // Hover popover (no keyboard, never takes focus) -> picker on a click when the app has
    // several windows (holds the keyboard). pvOver = tile under the pointer.
    property var pvApp: null
    property Item pvAnchor: null
    property bool pvOpen: false
    property bool pvPicker: false
    property string pvOver: ""
    property var pvPending: null
    property Item pvPendingItem: null
    property var pvLast: null                 // picker the compositor just closed (outside click)
    readonly property var previewPopup: pvPop
    Timer { id: pvHoverTimer; interval: 400; onTriggered: if (dock.pvPending) dock.pvShow(dock.pvPending, dock.pvPendingItem, false) }
    Timer { id: pvGrace; interval: 350; onTriggered: if ((dock.pvOver === "" || (dock.pvApp && dock.pvOver !== dock.pvApp.name)) && !pvPop.over) dock.pvClose() }
    Timer { id: pvReopen; interval: 40; onTriggered: dock.pvOpen = true }   // grab / anchor changes remap cleanly while hidden
    function pvShow(app, item, picker) {
        pvHoverTimer.stop(); pvGrace.stop(); pvReopen.stop();
        if (dock.menuOpen || menuReopen.running || menu.visible) dock.closeMenu();
        const was = dock.pvOpen, mode = dock.pvPicker, prevAnchor = dock.pvAnchor;
        if (picker && !(was && mode)) dock.pvFocused = dock.allWindows().find(w => w.activated) || null;
        dock.pvApp = app; dock.pvAnchor = item; dock.pvLast = null;
        if (was && (mode !== picker || prevAnchor !== item)) { dock.pvOpen = false; dock.pvPicker = picker; pvReopen.restart(); }
        else { dock.pvPicker = picker; dock.pvOpen = true; }
    }
    function pvClose() {
        dock.pvWasPicker = dock.pvPicker || dock.pvWasPicker;
        pvHoverTimer.stop(); pvGrace.stop(); pvReopen.stop();
        dock.pvPending = null; dock.pvLast = null;
        dock.pvOpen = false; dock.pvPicker = false;
        if (dock.hovering && !edge.containsMouse && !dockHover.hovered && !pvPop.over) hideDelay.restart();
    }
    function pvGone() {           // the popup went away (or the compositor closed it)
        if (!dock.pvOpen) return;
        dock.pvLast = { name: dock.pvApp ? dock.pvApp.name : "", picker: dock.pvPicker, t: Date.now() };
        dock.pvOpen = false; dock.pvPicker = false;
        if (dock.hovering && !edge.containsMouse && !dockHover.hovered && !pvPop.over) hideDelay.restart();
    }
    function pvPicked() { dock.pvClose(); if (dock.kbActive) dock.kbRelease(); }
    function pvHover(app, item) {                 // the pointer is on an app's tile
        if (dock.kbActive || menu.visible || menuReopen.running) return;
        if (!dock.windowsOf(app.appIds).length) {
            pvHoverTimer.stop();
            dock.pvPending = null;
            if (dock.pvOpen && !dock.pvPicker) pvGrace.restart();
            return;
        }
        pvGrace.stop();
        if (dock.pvOpen) {
            if (!(dock.pvPicker && dock.pvApp && dock.pvApp.name === app.name)) dock.pvShow(app, item, false);
            return;
        }
        dock.pvPending = app; dock.pvPendingItem = item; pvHoverTimer.restart();
    }
    function pvLeave(app) {                       // off a tile or off the popover
        if (app && dock.pvPending && dock.pvPending.name === app.name) pvHoverTimer.stop();
        if (pvReopen.running && !dock.pvPicker && !dock.kbActive) { pvReopen.stop(); return; }
        if (dock.pvOpen && !dock.kbActive) pvGrace.restart();
    }
    // Click or Enter on an app: one window focuses it; several open the picker, and a
    // second click (picker open, or just closed by this very click) cycles the windows
    function tileClick(app, item) {
        dock.closeMenu();
        const n = dock.windowsOf(app.appIds).length;
        const l = dock.pvLast;
        const again = (dock.pvOpen && dock.pvPicker && dock.pvApp && dock.pvApp.name === app.name)
                      || (l && l.picker && l.name === app.name && Date.now() - l.t < 600);
        if (n < 2) { dock.pvClose(); dock.pvWasPicker = false; dock.focusOrLaunch(app); return; }
        if (again) { dock.pvClose(); dock.focusOrLaunch(app); dock.pvWasPicker = false; return; }
        dock.pvShow(app, item, true);
    }
    // Middle click: a new window (the app's own "New window" action, else just run it)
    function newWindow(app) {
        dock.closeMenu();
        dock.pvClose();
        const e = app.entry || (app.entryId ? DesktopEntries.byId(app.entryId) : null) || dock.entryFor((app.appIds || [])[0]);
        const acts = e && e.actions ? e.actions : [];
        for (let i = 0; i < acts.length; i++)
            if (/new[-_ ]?window/i.test(acts[i].id + " " + acts[i].name) && !/private|incognito/i.test(acts[i].id + " " + acts[i].name)) { acts[i].execute(); return; }
        dock.launch(app);
    }
    // Windows that must not show on screen as a picture (password managers, keyrings, prompts)
    function isSensitive(w) {
        if (w.stub && w.sensitive) return true;
        return /keepass|bitwarden|1password|proton.?pass|enpass|lastpass|dashlane|seahorse|keyring|pinentry|password|obuntu-secure/i.test(w.appId || "")
            || /password|passphrase|keepass|bitwarden|1password|keyring|vault/i.test(w.title || "");
    }
    function appTiles() { return dock.tiles().filter(t => t.modelData); }
    function tileNamed(name) { return dock.appTiles().find(t => t.modelData.name === name) || null; }
    // Super+Alt+number: focus the nth app in the dock, again for its next window
    function slot(n) { const t = dock.appTiles()[n - 1]; if (t) { dock.closeMenu(); dock.pvClose(); dock.focusOrLaunch(t.modelData); } }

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
    property bool menuOpen: false
    readonly property var contextMenu: menu
    Timer {
        id: menuReopen
        interval: 20
        onTriggered: {
            if (dock.menuApp && !FocusGuard.locked && !FocusGuard.authOpen) dock.menuOpen = true;
        }
    }
    function openMenu(app, item) {
        dock.pvClose();
        if ((dock.menuOpen || menuReopen.running) && dock.menuApp && dock.menuApp.name === app.name) {
            dock.closeMenu();
            return;
        }
        menuReopen.restart();
        dock.menuOpen = false;
        dock.menuApp = app;
        dock.menuAnchor = item;
    }
    function closeMenu() {
        menuReopen.stop();
        menuSelTimer.stop();
        dock.menuOpen = false;
        if (menu.visible) menu.visible = false;
        if (dock.hovering && !edge.containsMouse && !dockHover.hovered && !pvPop.over && !menu.over) hideDelay.restart();
    }
    function menuGone() {
        if (!dock.menuOpen) return;
        dock.menuOpen = false;
        if (dock.hovering && !edge.containsMouse && !dockHover.hovered && !pvPop.over && !menu.over) hideDelay.restart();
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
            onPressed: mouse => {
                dock._appGridWasOpen = !!(dock.gridOverlay && dock.gridOverlay.open);
                FocusGuard.barPressed(dock);
                mouse.accepted = false;
            }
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
                    onClicked: { dock.closeMenu(); Quickshell.execDetached(["obuntu-menu"]); }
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

            // Optional monochrome 3x3 All apps grid launcher (toggleable in Dock & top bar)
            Item {
                id: appGridBtn
                readonly property bool _dockTile: true
                visible: dock.appsButton
                implicitWidth: 34
                implicitHeight: 30
                readonly property real radius: 4
                activeFocusOnTab: dock.kbActive
                Keys.onPressed: ev => dock.tileKey(ev, appGridBtn, null, () => dock.toggleAppGrid())
                Accessible.role: Accessible.Button
                Accessible.name: "All apps"
                Accessible.description: "Super+Alt+Space"
                Accessible.onPressAction: dock.toggleAppGrid()
                FocusRing { gap: 0 }

                Rectangle {
                    anchors.fill: parent
                    radius: 4
                    color: appGridMouse.containsMouse ? dock.theme.surface : "transparent"
                    scale: appGridMouse.containsMouse ? 1.12 : 1.0
                    Behavior on scale { NumberAnimation { duration: Theme.fast; easing.type: Easing.OutBack } }
                    Behavior on color { ColorAnimation { duration: Theme.fast } }

                    Grid {
                        anchors.centerIn: parent
                        columns: 3
                        spacing: 3
                        Repeater {
                            model: 9
                            Rectangle {
                                width: 3
                                height: 3
                                radius: 1
                                color: appGridMouse.containsMouse ? dock.theme.cyan : dock.theme.fg
                                opacity: appGridMouse.containsMouse ? 1.0 : 0.85
                                Behavior on color { ColorAnimation { duration: Theme.fast } }
                            }
                        }
                    }
                }

                MouseArea {
                    id: appGridMouse
                    anchors.fill: parent
                    hoverEnabled: true
                    cursorShape: Qt.PointingHandCursor
                    onClicked: {
                        if (dock._appGridWasOpen) {
                            dock._appGridWasOpen = false;
                            dock.closeMenu();
                            dock.pvClose();
                            return;
                        }
                        dock.toggleAppGrid();
                    }
                }

                PopupWindow {
                    anchor.item: appGridBtn
                    anchor.rect.x: appGridBtn.width / 2 - implicitWidth / 2
                    anchor.rect.y: -implicitHeight - 6
                    implicitWidth: appGridTip.implicitWidth + 14
                    implicitHeight: appGridTip.implicitHeight + 8
                    visible: appGridBtn.visible && (appGridMouse.containsMouse || (appGridBtn.activeFocus && dock.kbActive))
                    color: "transparent"
                    Rectangle {
                        anchors.fill: parent
                        radius: 2
                        color: dock.theme.bg
                        border.width: 1
                        border.color: dock.theme.border
                        Text {
                            id: appGridTip
                            anchors.centerIn: parent
                            text: "All apps"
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
                    Keys.onPressed: ev => dock.tileKey(ev, slot, slot.modelData, () => dock.tileClick(slot.modelData, tile))
                    Accessible.role: Accessible.Button
                    Accessible.name: slot.modelData.name + (slot.isOpen ? ", running" : "")
                    Accessible.description: slot.modelData.hint || ""
                    Accessible.onPressAction: dock.tileClick(slot.modelData, tile)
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
                            else if (m.button === Qt.MiddleButton) dock.newWindow(slot.modelData);
                            else dock.tileClick(slot.modelData, tile);
                        }
                        onContainsMouseChanged: {
                            if (containsMouse) { dock.pvOver = slot.modelData.name; dock.pvHover(slot.modelData, tile); }
                            else { if (dock.pvOver === slot.modelData.name) dock.pvOver = ""; dock.pvLeave(slot.modelData); }
                        }
                    }

                    PopupWindow {
                        anchor.item: tile
                        anchor.rect.x: tile.width / 2 - implicitWidth / 2
                        anchor.rect.y: -implicitHeight - 6
                        implicitWidth: label.implicitWidth + 14
                        implicitHeight: label.implicitHeight + 8
                        visible: (mouse.containsMouse || (slot.activeFocus && dock.kbActive)) && !menu.visible && !menuReopen.running
                                 && !((dock.pvOpen || pvReopen.running) && dock.pvApp && dock.pvApp.name === slot.modelData.name)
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
                    Keys.onPressed: ev => dock.tileKey(ev, run, run.modelData, () => dock.tileClick(run.modelData, runTile))
                    Accessible.role: Accessible.Button
                    Accessible.name: run.modelData.name + ", " + run.wins.length + (run.wins.length === 1 ? " window" : " windows")
                    Accessible.onPressAction: dock.tileClick(run.modelData, runTile)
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
                            else if (m.button === Qt.MiddleButton) dock.newWindow(run.modelData);
                            else dock.tileClick(run.modelData, runTile);
                        }
                        onContainsMouseChanged: {
                            if (containsMouse) { dock.pvOver = run.modelData.name; dock.pvHover(run.modelData, runTile); }
                            else { if (dock.pvOver === run.modelData.name) dock.pvOver = ""; dock.pvLeave(run.modelData); }
                        }
                    }

                    PopupWindow {
                        anchor.item: runTile
                        anchor.rect.x: runTile.width / 2 - implicitWidth / 2
                        anchor.rect.y: -implicitHeight - 6
                        implicitWidth: runLabel.implicitWidth + 14
                        implicitHeight: runLabel.implicitHeight + 8
                        visible: (runMouse.containsMouse || (run.activeFocus && dock.kbActive)) && !menu.visible && !menuReopen.running
                                 && !((dock.pvOpen || pvReopen.running) && dock.pvApp && dock.pvApp.name === run.modelData.name)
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
        onTriggered: dock.hovering = edge.containsMouse || dockHover.hovered || pvPop.over || menu.over
    }
    Connections {
        target: edge
        function onContainsMouseChanged() {
            if (edge.containsMouse) { hideDelay.stop(); dock.hovering = true; }
            else hideDelay.restart();
        }
    }
    Connections {
        target: pvPop
        function onOverChanged() {
            if (pvPop.over) { hideDelay.stop(); dock.hovering = true; }
            else hideDelay.restart();
        }
    }
    Connections {
        target: menu
        function onOverChanged() {
            if (menu.over) { hideDelay.stop(); dock.hovering = true; }
            else hideDelay.restart();
        }
    }

    // The menu closes on a click outside the menu/dock, Esc, another panel opening,
    // auth prompt or screen lock. Implemented as a PanelWindow (WlrLayer.Overlay)
    // rather than an xdg PopupWindow so Hyprland 0.53 neither dismisses xdg_popup grabs
    // on WlrKeyboardFocus.None docks nor blocks pointer clicks under HyprlandFocusGrab.
    Component.onDestruction: FocusGuard.removePassWindow(dock)
    PopupDismiss {
        id: menuDismiss
        name: "dock-menu"
        active: menu.visible
        screen: dock.screen
        backdrop: false
        grab: !dock.kbActive
        closeOnFocusChange: false
        windows: [menu, dock]
        onDismissed: dock.closeMenu()
    }
    // Window previews: a hover popover holds nothing; the picker (opened by a click) holds
    // the keyboard, so it closes like the menu does: outside click, Esc, another panel
    DockPreview { id: pvPop; dock: dock }
    // The picker's keys (arrows / Enter / Delete / Esc): a 1 px transparent layer that exists only while the
    // picker is open and asks for the keyboard like any panel (OnDemand: Hyprland hands it over as it maps,
    // and the app gets it back when it goes). Never Exclusive: that would stop the pointer reaching the apps.
    Scope {
        PanelWindow {
            id: pvKeyWin
            screen: dock.screen
            visible: dock.pvOpen && dock.pvPicker && !dock.kbActive && !FocusGuard.locked
            color: "transparent"
            anchors.bottom: true
            anchors.left: true
            implicitWidth: 1
            implicitHeight: 1
            exclusiveZone: 0
            WlrLayershell.layer: WlrLayer.Top
            WlrLayershell.exclusionMode: ExclusionMode.Ignore
            WlrLayershell.keyboardFocus: WlrKeyboardFocus.OnDemand
            WlrLayershell.namespace: "obuntu-dock-keys"
            Item {
                focus: true
                Keys.onPressed: ev => { if (pvPop.key(ev)) ev.accepted = true; }
            }
        }
    }
    PopupDismiss {
        id: pvDismiss
        name: "dock-previews"
        active: dock.pvOpen && dock.pvPicker
        screen: dock.screen
        backdrop: false
        grab: !dock.kbActive          // Hyprland focus grab: an outside click closes it, the dock and popover stay usable
        closeOnFocusChange: false     // the dock asking for the keyboard is itself a focus change
        windows: [pvPop, dock, pvKeyWin]
        onDismissed: dock.pvClose()
    }
    Connections {
        target: pvPop
        function onOverChanged() { if (pvPop.over) pvGrace.stop(); else dock.pvLeave(null); }
    }
    Connections {
        target: FocusGuard
        function onFocusEpochChanged() { if (dock.pvOpen && !dock.pvPicker) dock.pvClose(); }
    }
    // Keyboard mode lets go when a password prompt opens or focus moves to an app
    Connections {
        target: FocusGuard
        function onAuthOpenChanged() { if (FocusGuard.authOpen) { if (dock.kbActive) dock.kbRelease(); if (dock.menuOpen || menuReopen.running) dock.closeMenu(); } }
        function onFocusEpochChanged() { if (dock.kbActive) dock.kbRelease(); }
        function onScreenLocked() { if (dock.kbActive) dock.kbRelease(); if (dock.pvOpen) dock.pvClose(); if (dock.menuOpen || menuReopen.running) dock.closeMenu(); }   // the lock screen always gets the keyboard
    }

    // Right-click menu: the app's windows, New window, Pin/Unpin, Close.
    // Layer-shell PanelWindow (not xdg PopupWindow) so HyprlandFocusGrab lets pointer
    // clicks reach every item while still closing cleanly on outside clicks & Esc.
    Scope {
    PanelWindow {
        id: menu
        screen: dock.screen
        visible: false
        readonly property bool grabFocus: false
        readonly property bool over: menuHover.hovered
        readonly property int anchorX: {
            dock.width; dock.k;
            const sw = (dock.screen && dock.screen.width > 0) ? dock.screen.width : 1920;
            const dockLeft = Math.round((sw - dock.implicitWidth) / 2);
            const tileCenter = dock.menuAnchor
                ? dock.menuAnchor.mapToItem(null, dock.menuAnchor.width / 2, 0).x
                : dock.implicitWidth / 2;
            return Math.max(8, Math.min(sw - implicitWidth - 8, Math.round(dockLeft + tileCenter - implicitWidth / 2)));
        }
        anchors.bottom: true
        anchors.left: true
        margins.left: anchorX
        margins.bottom: (dock.autohide === "off" ? 6 : 0) + Math.ceil(36 * dock.k) + 6
        exclusiveZone: 0
        WlrLayershell.layer: WlrLayer.Overlay
        WlrLayershell.exclusionMode: ExclusionMode.Ignore
        WlrLayershell.namespace: "obuntu-dock-menu"
        WlrLayershell.keyboardFocus: (!dock.kbActive && menuDismiss.held) ? WlrKeyboardFocus.OnDemand : WlrKeyboardFocus.None
        implicitWidth: 240
        implicitHeight: Math.max(36, menuCol.implicitHeight + 10)
        color: "transparent"
        readonly property var wins: { dock.stubWins; ToplevelManager.toplevels.values.length; return dock.menuApp ? dock.windowsOf(dock.menuApp.appIds) : []; }
        property int kbIndex: -1            // keyboard-highlighted item
        Connections {
            target: dock
            function onMenuOpenChanged() { menu.visible = dock.menuOpen; }
        }
        onVisibleChanged: {
            if (visible) {
                if (dock.kbActive) menuSelTimer.restart();
            } else {
                menuSelTimer.stop();
                dock.menuSel(-1);
                dock.menuGone();
            }
        }

        Rectangle {
            anchors.fill: parent
            radius: 2
            color: dock.theme.bg
            border.width: 1
            border.color: dock.theme.border
            HoverHandler { id: menuHover }
            focus: true
            Keys.onPressed: ev => { if (!dock.kbActive && dock.menuKey(ev)) ev.accepted = true; }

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
                        readonly property bool mini: { Hyprland.toplevels.values.length; dock.stubWins; return dock.isMinimised(modelData); }
                        text: (modelData.activated ? "● " : mini ? "○ " : "  ") + (modelData.title || (dock.menuApp ? dock.menuApp.name : ""))
                        onPicked: {
                            const w = modelData, wasMini = mini;
                            dock.closeMenu();
                            if (wasMini) dock.restore(w);
                            else if (w.stub) w.activate();
                            else { dock.pvActWin = w; pvActTimer.restart(); }
                        }
                    }
                }
                Rectangle { visible: menu.wins.length > 0; Layout.fillWidth: true; implicitHeight: 1; color: dock.theme.border; Layout.topMargin: 3; Layout.bottomMargin: 3 }
                MenuItem {
                    text: menu.wins.length ? "+ New window" : "+ Open"
                    onPicked: { const a = dock.menuApp; dock.closeMenu(); if (a) dock.launch(a); }
                }
                MenuItem {
                    readonly property bool allMin: { Hyprland.toplevels.values.length; dock.stubWins; return dock.menuApp ? dock.allMinimised(dock.menuApp) : false; }
                    visible: menu.wins.length > 0
                    text: allMin ? "↑ Restore" : "↓ Minimise" + (menu.wins.length > 1 ? " all" : "")
                    onPicked: {
                        const ws = menu.wins.slice(), doRestore = allMin;
                        dock.closeMenu();
                        ws.forEach(w => doRestore ? dock.restore(w) : dock.minimise(w));
                    }
                }
                MenuItem {
                    text: dock.menuApp && dock.isPinned(dock.menuApp) ? "- Unpin from dock" : "+ Pin to dock"
                    onPicked: { const a = dock.menuApp; dock.closeMenu(); if (a) dock.togglePin(a); }
                }
                MenuItem {
                    visible: menu.wins.length > 0
                    danger: true
                    text: menu.wins.length > 1 ? "× Close all " + menu.wins.length + " windows" : "× Close"
                    onPicked: { const ws = menu.wins.slice(); dock.closeMenu(); ws.forEach(w => w.close()); }
                }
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
