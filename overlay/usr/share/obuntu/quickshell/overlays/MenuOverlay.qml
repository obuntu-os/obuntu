import Quickshell
import Quickshell.Wayland
import Quickshell.Io
import Quickshell.Hyprland
import QtQuick
import QtQuick.Layouts
import qs.controls
import qs.theme
import "SpotlightHelpers.js" as Spot

// Obuntu Unified Spotlight + Grouped Command Palette (Super+Space, Super+Alt+Space for apps).
// One search box at the top searches everything at once: installed apps, open
// windows, every setting/action in every submenu, files, maths, unit conversions,
// world time, URLs and the AI. Inside a submenu the search filters that submenu
// first, then shows matches elsewhere.
// Prefixes still work:  ? ask AI   ! AI shell command   @ computer pilot
//                       = calculator   / files in ~
PanelWindow {
    id: overlay
    required property var theme
    property var actions: null          // LauncherActions: favourites, pins, copy, shortcuts, uninstall (shared with the All apps screen)
    signal askAiRequested(string query)

    property bool open: false
    property string currentMenuId: "root"
    property var menuHistory: []
    property string query: ""
    property int selectedIndex: 0
    property int selectedChoiceIndex: -1
    property string appCategory: "All"
    property int gridIndex: 0
    property bool kbSel: false          // selection last moved by the keyboard: draw the focus ring
    property var menuData: ({})
    property var fileResults: []
    property var autoFileResults: []
    property string autoFileQuery: ""
    property string fileSearchKind: ""
    property string fileSearchTerm: ""
    property int fileSearchSeq: 0
    property var openWindows: []
    property string lastResultKey: ""
    readonly property string launcherConfigPath: (Quickshell.env("XDG_CONFIG_HOME") || (Quickshell.env("HOME") + "/.config")) + "/obuntu/launcher.json"
    property bool compactMode: false
    property bool browseExpanded: false
    readonly property var recent: overlay.actions ? overlay.actions.recent : ({})     // desktop entry id -> { n: launches, t: last launch ms }
    property var lastTriggerTs: null
    property bool triggerPrimed: false

    readonly property string trimmedQuery: query.trim()
    readonly property bool aiPrefixActive: /^[?!@]/.test(trimmedQuery)
    readonly property bool filePrefixActive: trimmedQuery.startsWith("/")
    readonly property bool specialPrefixActive: /^[?!@=/]/.test(trimmedQuery)
    readonly property bool appsGridActive: overlay.currentMenuId === "apps" && overlay.trimmedQuery === ""
    readonly property bool compactCollapsed: compactMode && !browseExpanded && trimmedQuery.length === 0 && currentMenuId === "root"
    readonly property var results: buildResults()

    visible: open
    anchors { top: true; bottom: true; left: true; right: true }
    color: "transparent"
    WlrLayershell.layer: WlrLayer.Overlay
    WlrLayershell.namespace: "obuntu-launcher"
    WlrLayershell.exclusionMode: ExclusionMode.Ignore
    WlrLayershell.keyboardFocus: dismiss.held ? WlrKeyboardFocus.OnDemand : WlrKeyboardFocus.None

    // Old menu ids (key bindings, scripts) open the group that took their place
    property var menuAliases: ({})
    function resolve(id) { return (id && !overlay.menuData[id] && overlay.menuAliases[id]) ? overlay.menuAliases[id] : id; }
    function show(menuId) {
        menuId = overlay.resolve(menuId);
        // Re-read the menu every time it opens: the file watch can be lost when a
        // reinstall replaces the file (inotify "Permission denied"), and then new
        // items would never show up. A menu id the old data lacks opens once loaded.
        pendingMenuId = (menuId === "apps" || menuData[menuId]) ? "" : (menuId || "");
        menuFile.reload();
        launcherConfigFile.reload();
        currentMenuId = (menuId === "apps" || menuData[menuId]) ? menuId : "root";
        menuHistory = [];
        query = "";
        fileResults = [];
        autoFileResults = [];
        autoFileQuery = "";
        browseExpanded = false;
        lastResultKey = "";
        selectedIndex = 0;
        selectedChoiceIndex = -1;
        appCategory = "All";
        gridIndex = 0;
        kbSel = false;
        lastMouse = Qt.point(-1, -1);
        open = true;
        searchInput.forceActiveFocus();
        snapshotWindows();
        checkConditions();
        checkStates();
    }

    // One-shot live Hyprland window snapshot when the launcher opens (zero polling)
    function snapshotWindows() {
        if (windowSnapshotProc.running) return;
        windowSnapshotProc.command = ["sh", "-c", "command -v hyprctl >/dev/null 2>&1 && hyprctl -j clients 2>/dev/null || echo '[]'"];
        windowSnapshotProc.running = true;
    }
    Process {
        id: windowSnapshotProc
        stdout: StdioCollector {
            onStreamFinished: {
                try {
                    const raw = JSON.parse(this.text || "[]");
                    if (!Array.isArray(raw)) { overlay.openWindows = []; return; }
                    const out = [];
                    for (let i = 0; i < raw.length; i++) {
                        const c = raw[i];
                        if (!c || !c.address || c.mapped === false) continue;
                        const cls = String(c["class"] || "");
                        if (cls === "org.quickshell" || cls === "obuntu-launcher") continue;
                        const ws = c.workspace || {};
                        const wsName = String(ws.name || "");
                        const wsId = Number(ws.id || 0);
                        const minimized = wsName.indexOf("special:minimized") === 0;
                        out.push({
                            address: String(c.address),
                            title: String(c.title || ""),
                            cls: cls,
                            initialTitle: String(c.initialTitle || ""),
                            wsId: wsId,
                            wsName: wsName,
                            minimized: minimized,
                            focusHistoryID: typeof c.focusHistoryID === "number" ? c.focusHistoryID : 999
                        });
                    }
                    out.sort((a, b) => a.focusHistoryID - b.focusHistoryID);
                    overlay.openWindows = out;
                } catch (e) {
                    overlay.openWindows = [];
                }
            }
        }
    }

    // Toggles carry "state": "<command printing on/off>": shown on the right of the row
    // ("On" / "Off" / "Dark"...), read each time the menu opens.
    property var states: ({})
    property var rawStates: ({})
    function stateText(raw) {
        const v = String(raw || "").trim().toLowerCase();
        if (!v) return "";
        if (["on", "true", "yes", "enabled", "1"].indexOf(v) >= 0) return "On";
        if (["off", "false", "no", "disabled", "0"].indexOf(v) >= 0) return "Off";
        return v.charAt(0).toUpperCase() + v.slice(1);
    }
    function checkStates() {
        const cmds = [];
        for (const id in overlay.menuData)
            for (const it of (overlay.menuData[id].items || []))
                if (it.state && cmds.indexOf(it.state) < 0) cmds.push(it.state);
        if (!cmds.length || stateCheck.running) return;
        // one line per command: its first word, or "?" when it fails
        stateCheck.command = ["sh", "-c", 'for c; do v=$(timeout 2 sh -c "$c" 2>/dev/null | head -n1 | cut -d" " -f1); printf "%s\\n" "${v:-?}"; done', "_"].concat(cmds);
        stateCheck.cmds = cmds;
        stateCheck.running = true;
    }
    Process {
        id: stateCheck
        property var cmds: []
        stdout: StdioCollector {
            onStreamFinished: {
                const out = {}, rawOut = {}, lines = this.text.split("\n");
                stateCheck.cmds.forEach((c, i) => {
                    const v = String(lines[i] || "?").trim();
                    if (v && v !== "?") {
                        rawOut[c] = v.toLowerCase();
                        out[c] = overlay.stateText(v);
                    }
                });
                overlay.rawStates = rawOut;
                overlay.states = out;
            }
        }
    }
    Timer {
        id: stateRefreshTimer
        interval: 350
        onTriggered: if (overlay.open) overlay.checkStates()
    }
    Timer {
        id: stateRefreshFollowup
        interval: 1200
        onTriggered: if (overlay.open) overlay.checkStates()
    }

    // Items with "when": "<command>" show only while that command succeeds
    // (e.g. Hibernate only once it is set up). Checked each time the menu opens.
    property var whenOk: ({})
    function shown(it) { return !it.when || overlay.whenOk[it.when] === true; }
    function checkConditions() {
        const cmds = [];
        for (const id in overlay.menuData)
            for (const it of (overlay.menuData[id].items || []))
                if (it.when && cmds.indexOf(it.when) < 0) cmds.push(it.when);
        if (!cmds.length || whenCheck.running) return;
        whenCheck.command = ["sh", "-c", 'for c; do timeout 2 sh -c "$c" >/dev/null 2>&1 && printf "%s\\n" "$c"; done', "_"].concat(cmds);
        whenCheck.running = true;
    }
    Process {
        id: whenCheck
        stdout: StdioCollector {
            onStreamFinished: {
                const ok = {};
                for (const line of this.text.split("\n")) if (line) ok[line] = true;
                overlay.whenOk = ok;
            }
        }
    }

    // qs -p /usr/share/obuntu/quickshell/shell.qml ipc call launcher open <menu-id|apps|root>
    // qs -p /usr/share/obuntu/quickshell/shell.qml ipc call launcher search "<text>"     open with the search box filled in
    IpcHandler {
        target: "launcher"
        function open(menu: string): void { overlay.show(menu || "root"); }
        function search(text: string): void { overlay.show("root"); overlay.query = text; searchInput.cursorPosition = searchInput.text.length; }
        function setquery(text: string): void { overlay.query = text; searchInput.cursorPosition = searchInput.text.length; }
        function close(): void { overlay.open = false; }
        // For tests and scripts: the options menu (right-click / Menu key / Shift+F10) on the
        // first app row of a search; what it shows; and a key sent to it as to the search box
        function context(text: string): void { overlay.show("root"); overlay.query = text; overlay.ctxKind = "app"; overlay.ctxLabel = ""; ctxTimer.restart(); }
        // The same on the first row of a kind (app, action, file, calc, ai, files) whose label contains `label`;
        // menu: the menu id to open first ("root" for the top level)
        function contextrow(menu: string, text: string, kind: string, label: string): void {
            overlay.show(menu || "root"); overlay.query = text; overlay.ctxKind = kind; overlay.ctxLabel = label; ctxTimer.restart();
        }
        // The same on the rows already showing (after a file search, say): the first row of that kind
        function contextnow(kind: string, label: string): void { overlay.ctxKind = kind; overlay.ctxLabel = label; ctxTimer.restart(); }
        function state(): string { return overlay.open + "|" + overlay.currentMenuId + "|" + overlay.query; }
        function compact(): string { return overlay.compactMode + "|" + overlay.browseExpanded + "|" + overlay.compactCollapsed; }
        function sel(): string { return String(overlay.selectedIndex); }
        // The favourites as stored, and a click as the real pointer would send it: "<button>|<row label>" on the row with that label
        function favs(): string { return overlay.actions ? overlay.actions.favs.join(";") : ""; }
        function clickrow(button: string, label: string): string { return overlay.clickRow(button, label) ? "ok" : "no row"; }
        function clickelsewhere(button: string): void { overlay.clickElsewhere(button); }
        function ctx(): string { return appMenu.describe(); }
        function ctxkey(name: string): void { overlay.fakeKey(name); }
        // For tests and scripts: the visible rows as "kind|label|sub" lines
        function rows(): string { return overlay.results.map(r => r.kind + "|" + (r.label || "") + "|" + (r.sub || "")).join("\n"); }
        // For tests: inspect or click choice pills on a row
        function choices(): string {
            const r = overlay.results[overlay.selectedIndex];
            if (!r || !r.choices) return "";
            const raw = r.item && r.item.state ? String((overlay.rawStates && overlay.rawStates[r.item.state]) || overlay.states[r.item.state] || "").trim().toLowerCase() : "";
            return "active=" + raw + "|sel=" + overlay.selectedChoiceIndex + "|" + r.choices.map(c => (c.value || "") + ":" + (c.label || "")).join(";");
        }
        function clickchoice(rowLabel: string, choiceLabel: string): string {
            const i = overlay.results.findIndex(r => r.kind === "action" && r.choices && (r.label || "").indexOf(rowLabel) >= 0);
            if (i < 0) return "no row";
            const r = overlay.results[i];
            const ci = r.choices.findIndex(c => (c.label || "") === choiceLabel || (c.value || "") === choiceLabel);
            if (ci < 0) return "no choice";
            overlay.selectedIndex = i;
            overlay.selectedChoiceIndex = ci;
            overlay.runChoice(r.item, r.choices[ci]);
            return "ok";
        }
        // For tests: integrated visual App Icon Grid inside MenuOverlay ("apps" with empty query)
        function gridstate(): string {
            return [overlay.appsGridActive, overlay.appCategory, overlay.gridIndex, overlay.appGridTiles.length, overlay.menuHistory.join(",")].join("|");
        }
        function gridlayout(): string { return Math.round(appGridView.height) + "|" + Math.round(card.height) + "|" + appGridView.count; }
        function gridchips(): string { return overlay.appCategories.join(";"); }
        function gridtiles(): string { return overlay.appGridTiles.map(r => "app|" + r.label + "|" + r.group).join("\n"); }
        function gridcategory(name: string): void { overlay.appCategory = name; }
        function gridclicktile(button: string, label: string): string { return overlay.clickTile(button, label) ? "ok" : "no tile"; }
        function gridquickactions(): string { return overlay.appQuickActions.map(q => q.id + ":" + q.label).join(";"); }
        function gridrunquick(id: string): string {
            const qa = overlay.appQuickActions.find(q => q.id === id);
            if (!qa) return "no action";
            overlay.runAppQuickAction(qa);
            return "ok";
        }
    }

    // ---------- data ----------
    property string pendingMenuId: ""
    FileView {
        id: menuFile
        path: "/usr/share/obuntu/menu/obuntu-menu.json"
        watchChanges: true
        onFileChanged: reload()
        onLoaded: {
            try {
                const raw = text();
                if (raw === overlay.menuRaw) return;      // unchanged: keep the current data
                const parsed = JSON.parse(raw);
                if (parsed && parsed.menus) {
                    overlay.menuRaw = raw;
                    overlay.menuData = parsed.menus;
                    overlay.menuAliases = parsed.aliases || {};
                    const want = overlay.resolve(overlay.pendingMenuId);
                    if (overlay.open && want && parsed.menus[want])
                        overlay.currentMenuId = want;
                    if (overlay.open) { overlay.checkConditions(); overlay.checkStates(); }
                }
            } catch (e) {}
            overlay.pendingMenuId = "";
        }
    }
    property string menuRaw: ""

    // Optional Spotlight launcher preferences (~/.config/obuntu/launcher.json)
    FileView {
        id: launcherConfigFile
        path: overlay.launcherConfigPath
        printErrors: false   // optional file: a missing one is normal, not log spam
        watchChanges: true
        onFileChanged: reload()
        onLoadFailed: overlay.compactMode = false
        onLoaded: {
            try {
                const cfg = JSON.parse(text());
                overlay.compactMode = !!(cfg && cfg.compact === true);
            } catch (e) {
                overlay.compactMode = false;
            }
        }
    }

    // obuntu-menu writes {"menu": "<id>"} here to open/toggle us
    FileView {
        path: "/tmp/obuntu-qs-menu.trigger"
        printErrors: false   // optional file: a missing one is normal, not log spam
        watchChanges: true
        onFileChanged: reload()
        onLoadFailed: overlay.triggerPrimed = true
        onLoaded: {
            try {
                const msg = JSON.parse(text());
                if (!msg || !msg.menu) return;
                // A write can fire twice; act once per request
                if (msg.ts !== undefined && msg.ts === overlay.lastTriggerTs) return;
                const first = !overlay.triggerPrimed;
                overlay.triggerPrimed = true;
                overlay.lastTriggerTs = msg.ts;
                // The file outlives a shell restart: an old request must not pop the menu open
                if (first) return;
                if (overlay.open && overlay.currentMenuId === overlay.resolve(msg.menu)) overlay.open = false;
                else overlay.show(msg.menu);
            } catch (e) {}
        }
    }

    function remember(id) { if (overlay.actions) overlay.actions.remember(id); }

    // Apps just uninstalled disappear at once (the desktop entries catch up a moment later)
    readonly property var removedIds: overlay.actions ? overlay.actions.removedIds : []
    readonly property var apps: {
        const list = DesktopEntries.applications.values.filter(a => !a.noDisplay && overlay.removedIds.indexOf(a.id) < 0);
        list.sort((a, b) => a.name.localeCompare(b.name));
        return list;
    }
    function appScore(a) {
        const r = overlay.recent[a.id];
        if (!r) return 0;
        const days = (Date.now() - r.t) / 86400000;
        return r.n / (1 + days);
    }
    function iconFor(name) {
        if (!name) return "";
        if (name.startsWith("/")) return "file://" + name;
        return Quickshell.iconPath(name, true) || "";
    }

    // Every menu item with its breadcrumb ("Setup › Security"), for global search
    readonly property var allActions: {
        const out = [];
        const seen = {};
        const walk = (id, trail) => {
            const m = overlay.menuData[id];
            if (!m || seen[id]) return;
            seen[id] = true;
            for (const it of (m.items || [])) {
                if (!overlay.shown(it)) continue;
                if (it.submenu) walk(it.submenu, trail.concat([it.label]));
                else if (it.action || (Array.isArray(it.choices) && it.choices.length > 0) || it.id === "apps")
                    out.push(Object.assign({ path: trail.join(" › "), menu: id }, it));
            }
        };
        walk("root", []);
        for (const id in overlay.menuData) walk(id, [overlay.menuData[id].title || id]);
        return out;
    }

    // ---------- search ----------
    // fuzzy: also match word initials; names only
    function score(text, q, fuzzy) {
        if (!text) return 0;
        const t = text.toLowerCase();
        const flat = t.replace(/[^a-z0-9]/g, ""), qf = q.replace(/[^a-z0-9]/g, "");
        if (t === q || (qf && flat === qf)) return 100;
        if (t.startsWith(q) || (qf.length > 1 && flat.startsWith(qf))) return 80;
        const words = t.split(/[\s\-_./()]+/);
        if (words.some(w => w.startsWith(q))) return 60;
        // plurals and endings: "files" finds "File Manager", "browsers" "Web Browser"
        if (q.length >= 4 && words.some(w => w.length >= 3 && q.startsWith(w) && q.length - w.length <= 2)) return 50;
        if (t.indexOf(q) >= 0 || (qf.length > 2 && flat.indexOf(qf) >= 0)) return 40;
        if (!fuzzy || qf.length < 2) return 0;
        // initials: "vsc" -> "Visual Studio Code"
        const initials = t.split(/[\s\-_./()]+/).filter(w => w).map(w => w[0]).join("");
        return initials.startsWith(qf) ? 30 : 0;
    }
    function matchApp(a, q) {
        return Math.max(score(a.name, q, true),
                        score(a.genericName, q) * 0.7,
                        (a.keywords || []).reduce((m, k) => Math.max(m, score(k, q) >= 50 ? score(k, q) * 0.6 : 0), 0),
                        score(a.comment, q) >= 60 ? 15 : 0);
    }

    function safeCalc(expr) {
        const clean = expr.replace(/\s+/g, "");
        if (!clean || !/^[0-9+\-*/().%^]+$/.test(clean) || !/[0-9]/.test(clean)) return "";
        try {
            const val = Function('"use strict"; return (' + clean.replace(/\^/g, "**") + ');')();
            if (typeof val === "number" && isFinite(val))
                return Number.isInteger(val) ? String(val) : String(Number(val.toFixed(6)));
        } catch (e) {}
        return "";
    }

    function isDestructiveAction(it) {
        if (!it) return false;
        if (it.menu === "apps.remove" || it.danger === true) return true;
        if (Array.isArray(it.choices) && it.choices.length > 0 && it.choices.every(ch => ch && ch.danger === true)) return true;
        return /^(remove|uninstall|delete|wipe|reset|purge)\b/i.test(String(it.label || "").trim());
    }
    function hasDestructiveIntent(ql) {
        return /\b(remove|uninstall|delete|wipe|reset|purge)\b/i.test(String(ql || ""));
    }

    function appRow(a) {
        return { kind: "app", app: a, label: a.name, sub: a.genericName || a.comment || "", image: iconFor(a.icon), icon: "󰣆" };
    }
    // Visual App Icon Grid categories & quick actions (shown inside MenuOverlay when currentMenuId === "apps" && trimmedQuery === "")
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
    readonly property var appGridAllRows: overlay.apps.map(a => Object.assign(overlay.appRow(a), { group: overlay.groupOf(a) }))
    readonly property var appCategories: {
        const order = ["Internet", "Office", "Media", "Development", "Games", "System", "Utilities"];
        const have = {};
        for (const r of overlay.appGridAllRows) have[r.group] = true;
        const favs = overlay.actions ? overlay.actions.favs.filter(k => k.indexOf("app:") === 0) : [];
        return ["All"].concat(favs.length ? ["Favourites"] : []).concat(order.filter(g => have[g]));
    }
    readonly property var appGridTiles: {
        let rows = overlay.appGridAllRows;
        if (overlay.appCategory === "Favourites") {
            const favs = overlay.actions ? overlay.actions.favs : [];
            rows = rows.filter(r => favs.indexOf("app:" + r.app.id) >= 0);
        } else if (overlay.appCategory !== "All") {
            rows = rows.filter(r => r.group === overlay.appCategory);
        }
        return rows;
    }
    readonly property var appQuickActions: [
        { id: "get",     icon: "󰏓", label: "Get apps",     menu: "apps.get" },
        { id: "remove",  icon: "󰆴", label: "Remove apps",  menu: "apps.remove" },
        { id: "default", icon: "󰘔", label: "Default apps", cmd: "obuntu-default-apps" },
        { id: "windows", icon: "󰖳", label: "Windows",      menu: "apps.windows" },
        { id: "android", icon: "󰀲", label: "Android",      menu: "apps.android" },
        { id: "more",    icon: "󰇘", label: "More…",        menu: "apps.menu" }
    ]
    function runAppQuickAction(qa) {
        if (!qa) return;
        if (qa.menu) { overlay.navigateTo(qa.menu); return; }
        if (qa.cmd) { overlay.open = false; Quickshell.execDetached(["bash", "-lc", qa.cmd]); }
    }
    onAppCategoryChanged: gridIndex = 0
    onAppGridTilesChanged: gridIndex = Math.min(gridIndex, Math.max(0, appGridTiles.length - 1))
    onAppCategoriesChanged: { if (appCategories.indexOf(appCategory) < 0) appCategory = "All"; }
    readonly property int appGridCols: Math.max(3, Math.floor(appGridView.width / 124))
    function gridMoveTo(i) {
        if (!overlay.appGridTiles.length) return;
        overlay.kbSel = true;
        overlay.gridIndex = Math.max(0, Math.min(overlay.appGridTiles.length - 1, i));
        appGridView.positionViewAtIndex(overlay.gridIndex, GridView.Contain);
    }
    function cycleAppCategory(d) {
        const n = overlay.appCategories.length;
        if (!n) return;
        const i = Math.max(0, overlay.appCategories.indexOf(overlay.appCategory));
        overlay.appCategory = overlay.appCategories[(i + d + n) % n];
    }
    function iconForWindow(w) {
        if (!w) return "";
        const cls = (w.cls || "").toLowerCase();
        const initT = (w.initialTitle || "").toLowerCase();
        if (cls || initT) {
            const hit = overlay.apps.find(a => {
                const id = String(a.id || "").toLowerCase();
                const sc = String(a.startupClass || "").toLowerCase();
                const nm = String(a.name || "").toLowerCase();
                return (cls && (sc === cls || id === cls || id.endsWith("." + cls) || nm === cls))
                    || (initT && nm === initT);
            });
            if (hit && hit.icon) return iconFor(hit.icon);
        }
        return cls ? iconFor(cls) : "";
    }
    function matchWindow(w, q) {
        return Math.max(score(w.title, q, true),
                        score(w.cls, q, true) * 0.9,
                        score(w.initialTitle, q, true) * 0.85);
    }
    function windowRow(w) {
        const title = w.title || w.initialTitle || w.cls || "Window";
        const sub = (w.cls && w.cls.toLowerCase() !== title.toLowerCase()) ? w.cls
                  : (w.initialTitle && w.initialTitle !== title ? w.initialTitle : "");
        const badge = w.minimized ? "Minimized" : (w.wsId > 0 ? "WS " + w.wsId : (w.wsName || ""));
        return { kind: "window", win: w, label: title, sub: sub, badge: badge, minimized: w.minimized,
                 image: iconForWindow(w), icon: "󰖯" };
    }
    function actionRow(it) {
        const choices = Array.isArray(it.choices) && it.choices.length > 0 ? it.choices : null;
        return { kind: "action", item: it, label: it.label, sub: it.path || "", icon: it.icon || "•", chevron: !!it.submenu,
                 hint: it.hint || "", choices: choices };
    }

    // Any menu item (a group, a setting, a toggle) by id, the way search shows it
    function findItem(id) {
        for (const m in overlay.menuData)
            for (const it of (overlay.menuData[m].items || []))
                if (it.id === id && overlay.shown(it)) return Object.assign({ path: overlay.menuData[m].title || m, menu: m }, it);
        return null;
    }
    // Favourites (from the options menu), as the same rows the lists use; one that is gone is skipped
    function favouriteRows() {
        const out = [];
        for (const k of (overlay.actions ? overlay.actions.favs : [])) {
            const i = k.indexOf(":"), kind = k.slice(0, i), id = k.slice(i + 1);
            if (kind === "app") { const a = overlay.apps.find(x => x.id === id); if (a) out.push(appRow(a)); }
            else if (kind === "action") { const it = overlay.findItem(id); if (it) out.push(actionRow(it)); }
            else if (kind === "file") {
                const name = id.replace(/\/$/, "").split("/").pop(), home = Quickshell.env("HOME") || "";
                out.push({ kind: "file", icon: id.endsWith("/") ? "󰉋" : "󰈙", label: name, sub: id.slice(0, id.length - name.length).replace(home, "~"), filepath: id });
            }
        }
        return out.slice(0, 8);
    }

    function buildResults() {
        const q = overlay.trimmedQuery;
        const ql = q.toLowerCase();
        const rows = [];
        const header = t => rows.push({ kind: "header", label: t });

        if (/^[?!@]/.test(q)) {
            const guide = q.startsWith("@@"), pilot = q.startsWith("@") && !guide;
            const rest = q.replace(/^([?!]|@@?)/, "").trim();
            rows.push({ kind: "ai", icon: guide ? "◈" : pilot ? "󰚩" : q.startsWith("!") ? "" : "✦",
                        label: rest || "Type your request…",
                        sub: guide ? "Visual guide" : pilot ? "Computer Pilot will do it" : q.startsWith("!") ? "AI writes a shell command for you to approve" : "Ask AI" });
            return rows;
        }
        if (q.startsWith("=")) {
            const res = safeCalc(q.slice(1));
            rows.push({ kind: "calc", icon: "󰃬", value: res, label: res ? res : "Type a sum, e.g. = 240 * 1.2",
                        sub: res ? q.slice(1).trim() + "  ·  Enter copies" : "" });
            return rows;
        }
        if (q.startsWith("/")) {
            const term = q.slice(1).trim();
            if (term.length < 2) rows.push({ kind: "hint", icon: "󰍉", label: "Type 2+ letters to search your files" });
            else if (overlay.fileResults.length === 0) rows.push({ kind: "hint", icon: "󰍉", label: "No matching files" });
            else for (const f of overlay.fileResults) rows.push(f);
            return rows;
        }

        const inApps = overlay.currentMenuId === "apps";
        const node = overlay.menuData[overlay.currentMenuId];

        // ----- nothing typed: show the current place -----
        if (!ql) {
            if (inApps) {
                const favs = overlay.favouriteRows().filter(r => r.kind === "app");
                if (favs.length) { header("Favourites"); favs.forEach(r => rows.push(r)); }
                const rec = overlay.apps.filter(a => overlay.recent[a.id]).sort((a, b) => appScore(b) - appScore(a)).slice(0, 5);
                if (rec.length) { header("Recent"); rec.forEach(a => rows.push(appRow(a))); header("All apps"); }
                overlay.apps.forEach(a => rows.push(appRow(a)));
                return rows;
            }
            if (overlay.currentMenuId === "root") {
                const favs = overlay.favouriteRows();
                if (favs.length) { header("Favourites"); favs.forEach(r => rows.push(r)); }
                const rec = overlay.apps.filter(a => overlay.recent[a.id]).sort((a, b) => appScore(b) - appScore(a)).slice(0, 4);
                if (rec.length) { header("Recent apps"); rec.forEach(a => rows.push(appRow(a))); }
                if (rec.length || favs.length) header("Menu");
            }
            for (const it of ((node && node.items) || [])) if (overlay.shown(it)) rows.push(actionRow(it));
            return rows;
        }

        // ----- searching -----
        const spot = (typeof Spot !== "undefined") ? Spot : null;
        const calc = safeCalc(q);
        if (calc) rows.push({ kind: "calc", icon: "󰃬", value: calc, label: calc, sub: q + "  ·  Enter copies" });

        const conv = (!calc && spot) ? spot.convertUnit(q) : null;
        if (conv) rows.push({ kind: "calc", icon: "󰑡", value: conv.value, label: conv.value, sub: conv.summary + "  ·  Enter copies" });

        const wt = (!calc && !conv && spot) ? spot.worldTime(q) : null;
        if (wt) rows.push({ kind: "calc", icon: "󰥔", value: wt.value, label: wt.value, sub: wt.summary + "  ·  Enter copies" });

        const urlHit = (!calc && !conv && !wt && spot) ? spot.detectUrl(q) : null;
        if (urlHit) rows.push({ kind: "url", icon: "󰖟", url: urlHit.url, label: "Open in browser: " + urlHit.display, sub: urlHit.url + "  ·  Enter opens" });

        // Only apps that match; how often you use one only breaks ties (adding it before
        // the filter let every recently used app match every query)
        const appHits = overlay.apps.map(a => ({ a, m: matchApp(a, ql) }))
            .filter(x => x.m > 0).map(x => ({ a: x.a, s: x.m + Math.min(10, appScore(x.a) * 2) }))
            .sort((x, y) => y.s - x.s).map(x => x.a);
        const winHits = (overlay.openWindows || [])
            .map(w => ({ w, s: matchWindow(w, ql) }))
            .filter(x => x.s > 0)
            .sort((x, y) => (y.s - x.s) || (x.w.focusHistoryID - y.w.focusHistoryID))
            .slice(0, 4)
            .map(x => x.w);
        const autoFiles = (overlay.autoFileQuery === q && Array.isArray(overlay.autoFileResults) && overlay.autoFileResults.length > 0)
            ? overlay.autoFileResults.slice(0, 5) : [];
        const inRemoveMenu = overlay.currentMenuId === "apps.remove";
        const allowDestructive = inRemoveMenu || hasDestructiveIntent(ql);
        const actHits = overlay.allActions
            .filter(it => allowDestructive || !isDestructiveAction(it))
            .map(it => {
                let s = Math.max(score(it.label, ql, true), score(it.path, ql) * 0.4);
                const kwStr = it.keywords ? (Array.isArray(it.keywords) ? it.keywords.join(" ") : String(it.keywords)) : "";
                if (kwStr) s = Math.max(s, score(kwStr, ql) * 0.75);
                let choiceText = "";
                if (Array.isArray(it.choices)) {
                    for (const ch of it.choices) {
                        if (!ch || (!allowDestructive && ch.danger === true)) continue;
                        if (ch.label) {
                            s = Math.max(s, score(ch.label, ql, true) * 0.85);
                            choiceText += " " + ch.label;
                        }
                        if (ch.keywords) {
                            const ckw = Array.isArray(ch.keywords) ? ch.keywords.join(" ") : String(ch.keywords);
                            s = Math.max(s, score(ckw, ql) * 0.75);
                            choiceText += " " + ckw;
                        }
                    }
                }
                if (s === 0 && ql.indexOf(" ") > 0) {
                    const toks = ql.split(/\s+/).filter(w => w.length > 0);
                    const hay = [it.label || "", kwStr, choiceText, it.path || ""].join(" ");
                    if (toks.length > 1 && toks.every(tok => score(hay, tok) >= 40)) s = 45;
                }
                return { it, d: isDestructiveAction(it) ? 1 : 0, s };
            })
            .filter(x => x.s > 0)
            .sort((x, y) => (x.d - y.d) || (y.s - x.s))
            .map(x => x.it);

        // Inside a submenu, its own items come first (destructive items still stay below apps & safe actions unless inside apps.remove)
        if (!inApps && overlay.currentMenuId !== "root" && node) {
            const isHere = it => it.menu === overlay.currentMenuId || (it.path || "").indexOf(node.title || "\u0000") >= 0;
            const here = actHits.filter(it => isHere(it) && (inRemoveMenu || !isDestructiveAction(it)));
            if (here.length) { header("In " + (node.title || "this menu")); here.slice(0, 8).forEach(it => rows.push(actionRow(it))); }
            const others = actHits.filter(it => here.indexOf(it) < 0);
            if (appHits.length) { header("Apps"); appHits.slice(0, 5).forEach(a => rows.push(appRow(a))); }
            if (winHits.length) { header("Open windows"); winHits.forEach(w => rows.push(windowRow(w))); }
            if (others.length) { header("Elsewhere"); others.slice(0, 6).forEach(it => rows.push(actionRow(it))); }
            if (autoFiles.length) { header("Files"); autoFiles.forEach(f => rows.push(f)); }
        } else {
            if (appHits.length) { header("Apps"); appHits.slice(0, inApps ? 12 : 6).forEach(a => rows.push(appRow(a))); }
            if (winHits.length) { header("Open windows"); winHits.forEach(w => rows.push(windowRow(w))); }
            if (actHits.length) { header("Settings & actions"); actHits.slice(0, 8).forEach(it => rows.push(actionRow(it))); }
            if (autoFiles.length) { header("Files"); autoFiles.forEach(f => rows.push(f)); }
        }
        rows.push({ kind: "ai", icon: "✦", label: "Ask AI: " + q, sub: "Or start with ? to go straight to AI" });
        rows.push({ kind: "files", icon: "󰈞", label: "Search files for “" + q + "”" });
        return rows;
    }

    // Header rows can't be selected
    function selectable(i) { const r = overlay.results[i]; return !!r && r.kind !== "header" && r.kind !== "hint"; }
    function firstSelectable() { for (let i = 0; i < overlay.results.length; i++) if (selectable(i)) return i; return 0; }
    property point lastMouse: Qt.point(-1, -1)
    function hoverPick(area, m, i) {
        if (appMenu.visible) return;                 // hover is ignored while the options menu is up
        const p = area.mapToItem(null, m.x, m.y);
        if (Math.abs(p.x - lastMouse.x) < 1 && Math.abs(p.y - lastMouse.y) < 1) return;
        const first = lastMouse.x < 0;
        lastMouse = p;
        if (first || !selectable(i)) return;       // the opening position is not a move
        kbSel = false;
        selectedIndex = i;
    }
    function lastSelectable() { for (let i = overlay.results.length - 1; i >= 0; i--) if (selectable(i)) return i; return 0; }
    function moveTo(i) {
        overlay.kbSel = true;
        overlay.selectedIndex = i;
        list.positionViewAtIndex(i, ListView.Contain);
    }
    function move(d) {
        overlay.kbSel = true;
        let i = overlay.selectedIndex;
        for (let n = 0; n < overlay.results.length; n++) {
            i = Math.max(0, Math.min(overlay.results.length - 1, i + d));
            if (selectable(i)) { overlay.selectedIndex = i; break; }
        }
        list.positionViewAtIndex(overlay.selectedIndex, ListView.Contain);
    }
    onSelectedIndexChanged: selectedChoiceIndex = -1
    onResultsChanged: {
        const key = currentMenuId + "\0" + trimmedQuery + "\0" + (compactCollapsed ? "1" : "0");
        if (key !== lastResultKey || !selectable(selectedIndex)) {
            lastResultKey = key;
            selectedIndex = firstSelectable();
            selectedChoiceIndex = -1;
        }
    }

    // ---------- actions ----------
    // Pin apps to the dock from search (button on the row, or Ctrl+P)
    function isPinned(r) { return !!overlay.actions && overlay.actions.isPinned(r); }
    function togglePin(r) { if (overlay.actions) overlay.actions.togglePin(r); }

    // ---------- options menu (right-click, Menu key, Shift+F10): every row has one ----------
    property string ctxKind: "app"       // for the test hooks: which kind of row ctxTimer opens
    property string ctxLabel: ""
    function menuKind(r) { return !!r && ["app", "action", "file", "calc", "ai", "files", "window", "url"].indexOf(r.kind) >= 0; }
    function openContext(r, pt, keyboard) {
        if (!overlay.menuKind(r)) return;
        if (overlay.appsGridActive) {
            const gi = overlay.appGridTiles.indexOf(r);
            if (gi >= 0) overlay.gridIndex = gi;
        } else {
            const i = overlay.results.indexOf(r);
            if (i >= 0) overlay.selectedIndex = i;
        }
        const cmd = overlay.actions ? overlay.actions.commandOf(r) : "";
        appMenu.canShortcut = r.kind !== "action" || !!cmd;
        appMenu.canWindows = r.kind === "file" && !!overlay.actions && overlay.actions.hasWindowsApps;
        appMenu.openFor(r, overlay.isPinned(r), !!overlay.actions && overlay.actions.isFav(r), !!keyboard);
        appMenu.x = Math.max(8, Math.min(pt.x, card.width - appMenu.width - 8));
        appMenu.y = Math.max(8, Math.min(pt.y, card.height - appMenu.height - 8));
    }
    function openContextForSelected() {
        if (overlay.appsGridActive) {
            const r = overlay.appGridTiles[overlay.gridIndex];
            if (!overlay.menuKind(r)) return false;
            const item = appGridView.itemAtIndex(overlay.gridIndex);
            const p = item ? item.mapToItem(card, item.width * 0.7, item.height * 0.6) : Qt.point(card.width / 2, 160);
            overlay.openContext(r, p, true);
            return true;
        }
        const r = overlay.results[overlay.selectedIndex];
        if (!overlay.menuKind(r)) return false;
        const item = list.itemAtIndex(overlay.selectedIndex);
        const p = item ? item.mapToItem(card, item.width - 80, item.height / 2) : Qt.point(card.width / 2, 120);
        overlay.openContext(r, p, true);
        return true;
    }
    Timer {
        id: ctxTimer
        interval: 150
        onTriggered: {
            if (overlay.appsGridActive && overlay.ctxKind === "app") {
                const gr = overlay.appGridTiles.find(x => !overlay.ctxLabel || (x.label || "").indexOf(overlay.ctxLabel) >= 0);
                const gi = overlay.appGridTiles.indexOf(gr);
                if (gi >= 0) overlay.gridIndex = gi;
                if (!overlay.openContextForSelected()) overlay.openContext(gr, Qt.point(card.width / 2, 160), true);
                return;
            }
            const r = overlay.results.find(x => x.kind === overlay.ctxKind && (!overlay.ctxLabel || (x.label || "").indexOf(overlay.ctxLabel) >= 0));
            const i = overlay.results.indexOf(r);
            if (i >= 0) overlay.selectedIndex = i;
            if (!overlay.openContextForSelected()) overlay.openContext(r, Qt.point(card.width / 2, 120), true);
        }
    }
    // Pointer: the row or grid tile under a point of the card (null on a header or off the list/grid)
    function rowIndexAt(pt) {
        const lp = card.mapToItem(list, pt.x, pt.y);
        if (lp.x < 0 || lp.y < 0 || lp.x > list.width || lp.y > list.height) return -1;
        const it = list.itemAt(lp.x + list.contentX, lp.y + list.contentY);
        return it && it.index !== undefined && overlay.menuKind(overlay.results[it.index]) ? it.index : -1;
    }
    function tileIndexAt(pt) {
        if (!overlay.appsGridActive) return -1;
        const lp = card.mapToItem(appGridView, pt.x, pt.y);
        if (lp.x < 0 || lp.y < 0 || lp.x > appGridView.width || lp.y > appGridView.height) return -1;
        const it = appGridView.itemAt(lp.x + appGridView.contentX, lp.y + appGridView.contentY);
        return it && it.index !== undefined ? it.index : -1;
    }
    function gridHoverPick(area, m, i) {
        if (appMenu.visible) return;
        const p = area.mapToItem(null, m.x, m.y);
        if (Math.abs(p.x - lastMouse.x) < 1 && Math.abs(p.y - lastMouse.y) < 1) return;
        const first = lastMouse.x < 0;
        lastMouse = p;
        if (first) return;
        overlay.kbSel = false;
        overlay.gridIndex = i;
    }
    function gridPointerAt(button, pt, i) {
        if (appMenu.visible) { overlay.menuCatch(button, pt); return; }
        if (i < 0 || i >= overlay.appGridTiles.length) return;
        if (button === "right") overlay.openContext(overlay.appGridTiles[i], pt, false);
        else overlay.activate(overlay.appGridTiles[i]);
    }
    function clickTile(button, label) {
        const i = overlay.appGridTiles.findIndex(r => (r.label || "").indexOf(label) >= 0);
        if (i < 0) return false;
        appGridView.positionViewAtIndex(i, GridView.Contain);
        const item = appGridView.itemAtIndex(i);
        if (!item) return false;
        overlay.gridPointerAt(button, item.mapToItem(card, item.width / 2, item.height / 2), i);
        return true;
    }
    // For tests: what the real pointer does on the row with this label ("left" activates it, "right" opens its options menu),
    // honouring the same rules as a click: while the options menu is up the click goes to the catcher instead.
    function clickRow(button, label) {
        const i = overlay.results.findIndex(r => r.kind !== "header" && (r.label || "").indexOf(label) >= 0);
        if (i < 0) return false;
        list.positionViewAtIndex(i, ListView.Contain);
        const item = list.itemAtIndex(i);
        if (!item) return false;
        const pt = item.mapToItem(card, item.width / 3, item.height / 2);
        overlay.pointerAt(button, pt, i);
        return true;
    }
    function clickElsewhere(button) { overlay.pointerAt(button, Qt.point(card.width - 30, 30), -1); }
    function pointerAt(button, pt, i) {
        if (appMenu.visible) { overlay.menuCatch(button, pt); return; }
        if (i < 0) return;
        if (button === "right") overlay.openContext(overlay.results[i], pt, false);
        else overlay.activate(overlay.results[i]);
    }
    // A click anywhere on the card while the options menu is open only dismisses it (a right-click on
    // another row/tile then opens that item's menu): nothing underneath is launched.
    function menuCatch(button, pt) {
        appMenu.close();
        if (button === "right") {
            if (overlay.appsGridActive) {
                const i = overlay.tileIndexAt(pt);
                if (i >= 0) overlay.openContext(overlay.appGridTiles[i], pt, false);
            } else {
                const i = overlay.rowIndexAt(pt);
                if (i >= 0) overlay.openContext(overlay.results[i], pt, false);
            }
        }
    }
    // Keys in the search box. The menu is modal while it is up; Menu / Shift+F10 open it for the picked row/tile.
    function currentChoices() {
        const r = overlay.results[overlay.selectedIndex];
        return (r && r.kind === "action" && Array.isArray(r.choices) && r.choices.length > 0) ? r.choices : null;
    }
    function escapeKey(ev) {
        ev.accepted = true;
        if (appMenu.handleKey(ev)) return true;
        if (overlay.trimmedQuery === "" && overlay.currentMenuId !== "root") {
            overlay.goBack();
            return true;
        }
        overlay.open = false;
        return true;
    }
    function horizKey(ev) {
        if (appMenu.handleKey(ev)) { ev.accepted = true; return true; }
        const k = ev.key;
        if (overlay.appsGridActive) {
            if (k === Qt.Key_Right) {
                overlay.gridMoveTo(overlay.gridIndex + 1);
                ev.accepted = true;
                return true;
            }
            if (k === Qt.Key_Left) {
                if (overlay.gridIndex <= 0) overlay.goBack();
                else overlay.gridMoveTo(overlay.gridIndex - 1);
                ev.accepted = true;
                return true;
            }
            return false;
        }
        const choices = overlay.currentChoices();
        if (k === Qt.Key_Right) {
            if (choices && (overlay.query.length === 0 || overlay.kbSel || overlay.selectedChoiceIndex >= 0 || searchInput.cursorPosition >= searchInput.text.length)) {
                overlay.kbSel = true;
                if (overlay.selectedChoiceIndex < 0) overlay.selectedChoiceIndex = 0;
                else if (overlay.selectedChoiceIndex < choices.length - 1) overlay.selectedChoiceIndex += 1;
                ev.accepted = true;
                return true;
            }
            return false;
        }
        if (k === Qt.Key_Left) {
            if (choices && overlay.selectedChoiceIndex > 0) {
                overlay.kbSel = true;
                overlay.selectedChoiceIndex -= 1;
                ev.accepted = true;
                return true;
            }
            if (choices && overlay.selectedChoiceIndex === 0) {
                overlay.kbSel = true;
                overlay.selectedChoiceIndex = -1;
                ev.accepted = true;
                return true;
            }
            if (overlay.query.length === 0) {
                overlay.goBack();
                ev.accepted = true;
                return true;
            }
            return false;
        }
        return false;
    }
    function searchKey(ev) {
        if (appMenu.handleKey(ev)) { ev.accepted = true; return true; }
        if (Theme.isMenuKey(ev)) { ev.accepted = true; overlay.openContextForSelected(); return true; }
        return false;
    }
    // Up / Down / Tab / Enter: the options menu when it is up, else the app grid or result list
    function navKey(ev) {
        ev.accepted = true;
        if (appMenu.handleKey(ev)) return;
        const k = ev.key;
        if (overlay.appsGridActive) {
            if (k === Qt.Key_Down) overlay.gridMoveTo(overlay.gridIndex + overlay.appGridCols < overlay.appGridTiles.length ? overlay.gridIndex + overlay.appGridCols : overlay.gridIndex);
            else if (k === Qt.Key_Up) overlay.gridMoveTo(overlay.gridIndex - overlay.appGridCols >= 0 ? overlay.gridIndex - overlay.appGridCols : overlay.gridIndex);
            else if (k === Qt.Key_Tab) overlay.cycleAppCategory(1);
            else if (k === Qt.Key_Backtab) overlay.cycleAppCategory(-1);
            else overlay.activate(overlay.appGridTiles[overlay.gridIndex]);
            return;
        }
        if (overlay.compactCollapsed) {
            if (k === Qt.Key_Down || k === Qt.Key_Tab) {
                overlay.browseExpanded = true;
                overlay.kbSel = true;
                overlay.selectedIndex = overlay.firstSelectable();
            }
            return;
        }
        if (k === Qt.Key_Down || k === Qt.Key_Tab) overlay.move(1);
        else if (k === Qt.Key_Up || k === Qt.Key_Backtab) overlay.move(-1);
        else overlay.activate(overlay.results[overlay.selectedIndex]);
    }
    function fakeKey(name) {
        const keys = {
            down: Qt.Key_Down, up: Qt.Key_Up, left: Qt.Key_Left, right: Qt.Key_Right,
            enter: Qt.Key_Return, esc: Qt.Key_Escape, menu: Qt.Key_Menu,
            home: Qt.Key_Home, end: Qt.Key_End, tab: Qt.Key_Tab, backtab: Qt.Key_Backtab,
            backspace: Qt.Key_Backspace, ctrlp: Qt.Key_P
        };
        const mods = (name === "ctrlp") ? Qt.ControlModifier : 0;
        const ev = { key: keys[name] || 0, modifiers: mods, isAutoRepeat: false, accepted: false };
        if (ev.key === Qt.Key_Escape) overlay.escapeKey(ev);
        else if ([Qt.Key_Down, Qt.Key_Up, Qt.Key_Tab, Qt.Key_Backtab, Qt.Key_Return].indexOf(ev.key) >= 0) overlay.navKey(ev);   // the same route as the real keys
        else if (ev.key === Qt.Key_Left || ev.key === Qt.Key_Right) overlay.horizKey(ev);
        else if (ev.key === Qt.Key_Backspace) { if (!overlay.searchKey(ev) && overlay.query.length === 0) overlay.goBack(); }
        else if (ev.key === Qt.Key_P && (mods & Qt.ControlModifier)) {
            overlay.togglePin(overlay.appsGridActive ? overlay.appGridTiles[overlay.gridIndex] : overlay.results[overlay.selectedIndex]);
        } else searchKey(ev);
    }
    function uninstallApp(app) {
        if (overlay.actions) overlay.actions.uninstallApp(app, () => { overlay.open = false; });
    }
    // What a choice in the options menu does
    function menuChosen(id, r) {
        const a = overlay.actions;
        if (id === "open") overlay.activate(r);
        else if (id === "new") { const act = appMenu.newWindowAction; if (act) { overlay.remember(r.app.id); overlay.open = false; act.execute(); } }
        else if (id === "fav") { if (a) a.toggleFav(r); }
        else if (id === "pin") overlay.togglePin(r);
        else if (id === "shortcut") { if (a) { overlay.open = false; a.assignShortcut(r); } }
        else if (id === "copy") {
            if (a) a.copy(r.kind === "file" ? r.filepath : r.kind === "calc" ? r.value : r.kind === "url" ? r.url : r.kind === "window" ? r.label : r.kind === "action" ? a.commandOf(r) : overlay.trimmedQuery);
        }
        else if (id === "folder") { overlay.open = false; if (a) a.openFolder(r.filepath); }
        else if (id === "openwith") { overlay.open = false; Quickshell.execDetached(["obuntu-open", "--choose", r.filepath]); }
        else if (id === "winapp") { overlay.open = false; if (a) a.openWithWindows(r.filepath); }
    }
    onOpenChanged: if (!open) appMenu.close()

    function runChoice(it, ch) {
        if (!it || !ch || !ch.cmd) return;
        const shouldClose = ch.close !== undefined ? !!ch.close : !it.state;
        if (it.state && !shouldClose && ch.value !== undefined) {
            const v = String(ch.value).trim().toLowerCase();
            const nextRaw = Object.assign({}, overlay.rawStates);
            nextRaw[it.state] = v;
            overlay.rawStates = nextRaw;
            const nextStates = Object.assign({}, overlay.states);
            nextStates[it.state] = ch.label || overlay.stateText(v);
            overlay.states = nextStates;
        }
        if (shouldClose) overlay.open = false;
        if (ch.terminal) Quickshell.execDetached(["obuntu-launch", "terminal", "--float", "--", "bash", "-lc", ch.cmd]);
        else Quickshell.execDetached(["bash", "-lc", ch.cmd]);
        if (!shouldClose && it.state) {
            stateRefreshTimer.restart();
            stateRefreshFollowup.restart();
        }
    }

    function activate(r) {
        if (!r) return;
        switch (r.kind) {
        case "app":
            overlay.remember(r.app.id);
            overlay.open = false;
            r.app.execute();
            return;
        case "ai":
            overlay.open = false;
            overlay.askAiRequested(/^[?!@]/.test(overlay.trimmedQuery) ? overlay.trimmedQuery : "? " + overlay.trimmedQuery);
            return;
        case "calc":
            if (!r.value) return;
            Quickshell.execDetached(["wl-copy", r.value]);
            overlay.open = false;
            return;
        case "url":
            if (!r.url) return;
            overlay.open = false;
            Quickshell.execDetached(["xdg-open", r.url]);
            return;
        case "window": {
            const w = r.win;
            if (!w || !w.address || !/^0x[0-9a-f]+$/i.test(w.address)) return;
            overlay.open = false;
            if (w.minimized) {
                const ws = (Hyprland.focusedWorkspace && Hyprland.focusedWorkspace.id > 0)
                    ? String(Hyprland.focusedWorkspace.id) : "+0";
                Quickshell.execDetached(["sh", "-c",
                    'hyprctl dispatch movetoworkspace "$1,address:$2" >/dev/null 2>&1; ' +
                    'hyprctl dispatch focuswindow "address:$2" >/dev/null 2>&1; ' +
                    'hyprctl dispatch alterzorder "top,address:$2" >/dev/null 2>&1',
                    "_", ws, w.address]);
            } else {
                Quickshell.execDetached(["sh", "-c",
                    'hyprctl dispatch focuswindow "address:$1" >/dev/null 2>&1; ' +
                    'hyprctl dispatch alterzorder "top,address:$1" >/dev/null 2>&1',
                    "_", w.address]);
            }
            return;
        }
        case "files":
            overlay.query = "/ " + overlay.trimmedQuery;
            return;
        case "file":
            overlay.open = false;
            Quickshell.execDetached(["obuntu-open", r.filepath]);
            return;
        case "action": {
            const it = r.item;
            if (it.id === "apps") { overlay.navigateTo("apps"); return; }
            if (it.submenu && overlay.menuData[it.submenu]) { overlay.navigateTo(it.submenu); return; }
            if (Array.isArray(it.choices) && it.choices.length > 0) {
                if (overlay.selectedChoiceIndex >= 0 && overlay.selectedChoiceIndex < it.choices.length) {
                    overlay.runChoice(it, it.choices[overlay.selectedChoiceIndex]);
                    return;
                }
                const safe = it.choices.filter(ch => ch && ch.danger !== true);
                if (!safe.length) return;
                if (it.state) {
                    const cur = String((overlay.rawStates && overlay.rawStates[it.state]) || overlay.states[it.state] || "").trim().toLowerCase();
                    const idx = safe.findIndex(ch => String(ch.value || "").trim().toLowerCase() === cur);
                    overlay.runChoice(it, safe[(idx + 1) % safe.length]);
                } else {
                    overlay.runChoice(it, safe[0]);
                }
                return;
            }
            if (it.action) { overlay.open = false; Quickshell.execDetached(["bash", "-lc", it.action]); }
            return;
        }
        }
    }
    function navigateTo(id) {
        id = overlay.resolve(id);
        if (!id || (id !== "apps" && !overlay.menuData[id])) return;
        if (overlay.currentMenuId !== id) {
            const existing = overlay.menuHistory.indexOf(id);
            if (existing >= 0) overlay.menuHistory = overlay.menuHistory.slice(0, existing);
            else overlay.menuHistory = overlay.menuHistory.concat([overlay.currentMenuId]);
            overlay.currentMenuId = id;
            if (id === "apps") {
                overlay.appCategory = "All";
                overlay.gridIndex = 0;
            }
        }
        overlay.query = "";
        overlay.selectedChoiceIndex = -1;
    }
    function goBack() {
        if (overlay.query.length > 0) { overlay.query = ""; return; }
        if (overlay.menuHistory.length > 0) {
            const prev = overlay.menuHistory[overlay.menuHistory.length - 1];
            overlay.menuHistory = overlay.menuHistory.slice(0, -1);
            overlay.currentMenuId = prev;
            return;
        }
        const node = overlay.menuData[overlay.currentMenuId];
        if (overlay.currentMenuId === "apps") overlay.currentMenuId = "root";
        else if (node && node.parent) overlay.currentMenuId = node.parent;
        else overlay.open = false;
    }
    readonly property string placeTitle: currentMenuId === "apps" ? "Apps"
        : currentMenuId === "root" ? "" : ((menuData[currentMenuId] || {}).title || "").replace(/\.\.\.$|…$/, "")

    // ---------- file search (explicit "/ term" and automatic Spotlight search for 3+ chars) ----------
    // (reads the query itself: a pasted "/ term" must not race the filePrefixActive binding)
    onTrimmedQueryChanged: {
        const q = trimmedQuery;
        if (q.startsWith("/")) {
            autoFileSearchDebounce.stop();
            autoFileResults = [];
            autoFileQuery = "";
            fileSearchDebounce.restart();
        } else if (q.length >= 3 && !/^[?!@=]/.test(q)) {
            fileSearchDebounce.stop();
            fileResults = [];
            autoFileSearchDebounce.restart();
        } else {
            fileSearchDebounce.stop();
            autoFileSearchDebounce.stop();
            fileResults = [];
            autoFileResults = [];
            autoFileQuery = "";
        }
    }
    Timer {
        id: fileSearchDebounce
        interval: 150
        onTriggered: {
            const term = overlay.trimmedQuery.slice(1).trim();
            if (term.length < 2) { overlay.fileResults = []; return; }
            if (fileSearchProc.running) fileSearchProc.running = false;
            const seq = ++overlay.fileSearchSeq;
            overlay.fileSearchKind = "explicit";
            overlay.fileSearchTerm = term;
            fileSearchProc.seq = seq;
            fileSearchProc.command = ["bash", "-c",
                "if command -v fdfind >/dev/null; then fdfind --max-depth 6 --max-results 12 --ignore-case -- \"$1\" \"$HOME\"; " +
                "else find \"$HOME\" -maxdepth 4 -iname \"*$1*\" 2>/dev/null | head -n 12; fi", "_", term];
            fileSearchProc.running = true;
        }
    }
    Timer {
        id: autoFileSearchDebounce
        interval: 180
        onTriggered: {
            const term = overlay.trimmedQuery;
            if (term.length < 3 || /^[?!@=/]/.test(term)) {
                overlay.autoFileResults = [];
                overlay.autoFileQuery = "";
                return;
            }
            if (fileSearchProc.running) fileSearchProc.running = false;
            const seq = ++overlay.fileSearchSeq;
            overlay.fileSearchKind = "auto";
            overlay.fileSearchTerm = term;
            fileSearchProc.seq = seq;
            fileSearchProc.command = ["bash", "-c",
                "if command -v fdfind >/dev/null; then " +
                "fdfind --max-depth 5 --max-results 5 --ignore-case --exclude .git --exclude node_modules --exclude target -- \"$1\" \"$HOME\"; " +
                "else find \"$HOME\" -maxdepth 4 \\( ! -path \"$HOME\" \\( -name '.*' -o -name node_modules -o -name target \\) -prune \\) -o \\( ! -path \"$HOME\" -iname \"*$1*\" -print \\) 2>/dev/null | head -n 5; fi",
                "_", term];
            fileSearchProc.running = true;
        }
    }
    Process {
        id: fileSearchProc
        property int seq: 0
        stdout: StdioCollector {
            onStreamFinished: {
                if (fileSearchProc.seq !== overlay.fileSearchSeq) return;
                const home = Quickshell.env("HOME") || "";
                const rows = this.text.trim().split("\n").filter(s => s).map(p => {
                    const name = p.replace(/\/$/, "").split("/").pop();
                    const dir = p.slice(0, p.length - name.length).replace(home, "~");
                    return { kind: "file", icon: p.endsWith("/") ? "󰉋" : "󰈙", label: name, sub: dir, filepath: p };
                });
                if (overlay.fileSearchKind === "explicit") {
                    if (overlay.trimmedQuery.startsWith("/") && overlay.trimmedQuery.slice(1).trim() === overlay.fileSearchTerm)
                        overlay.fileResults = rows;
                } else if (overlay.fileSearchKind === "auto") {
                    if (!overlay.specialPrefixActive && overlay.trimmedQuery === overlay.fileSearchTerm) {
                        overlay.autoFileResults = rows.slice(0, 5);
                        overlay.autoFileQuery = overlay.fileSearchTerm;
                    }
                }
            }
        }
    }

    // ---------- UI ----------
    MouseArea { anchors.fill: parent; onClicked: overlay.open = false }
    // Closes on Esc, a click on another monitor or app, another panel opening,
    // focus / workspace changes and password prompts (PopupDismiss).
    PopupDismiss {
        id: dismiss
        name: "MenuOverlay"
        active: overlay.open
        screen: overlay.screen
        backdrop: false            // full-screen: its own scrim takes outside clicks
        windows: [overlay]
        onDismissed: overlay.open = false
    }
    Rectangle { anchors.fill: parent; color: Qt.rgba(0, 0, 0, Theme.isGlass ? 0.2 : 0.35) }

    Rectangle {
        id: card
        width: overlay.appsGridActive ? Math.min(820, overlay.width - 40) : Math.min(640, overlay.width - 40)
        height: overlay.compactCollapsed
            ? (60 + 1 + 36)
            : overlay.appsGridActive
                ? Math.min(640, overlay.height - 80)
                : (60 + 1 + Math.min(overlay.height * 0.62, Math.max(40, list.contentHeight)) + 16 + 1 + 34)
        anchors.horizontalCenter: parent.horizontalCenter
        y: overlay.appsGridActive ? Math.max(30, Math.round((overlay.height - height) / 2)) : Math.round(overlay.height * 0.16)
        radius: Theme.panelRadius(16)
        color: Theme.panelBg
        border.color: overlay.aiPrefixActive ? overlay.theme.cyan : Theme.panelBorder
        border.width: 1
        GlassRim { shadow: true }
        Behavior on width { NumberAnimation { duration: Theme.fast; easing.type: Theme.easing } }
        Behavior on height { NumberAnimation { duration: Theme.fast; easing.type: Theme.easing } }
        Behavior on y { NumberAnimation { duration: Theme.fast; easing.type: Theme.easing } }
        MouseArea { anchors.fill: parent }

        ColumnLayout {
            anchors.fill: parent
            spacing: 0

            // Search
            RowLayout {
                Layout.fillWidth: true
                Layout.fillHeight: false
                Layout.preferredHeight: 60
                Layout.leftMargin: 18
                Layout.rightMargin: 14
                spacing: 12
                Text {
                    text: overlay.aiPrefixActive ? "✦" : "󰍉"
                    color: overlay.aiPrefixActive ? overlay.theme.cyan : overlay.theme.muted
                    font.family: Theme.mono; font.pixelSize: Theme.textXl
                }
                // Where we are (click or Backspace to go up)
                Rectangle {
                    visible: overlay.placeTitle !== ""
                    implicitWidth: placeRow.implicitWidth + 16
                    implicitHeight: 26
                    radius: 13
                    color: placeMa.containsMouse ? overlay.theme.border : overlay.theme.surface
                    Accessible.role: Accessible.Button
                    Accessible.name: "Back from " + overlay.placeTitle
                    Accessible.onPressAction: { overlay.query = ""; overlay.goBack(); }
                    Row {
                        id: placeRow
                        anchors.centerIn: parent
                        spacing: 4
                        Text { text: "󰁍"; color: overlay.theme.muted; font.family: Theme.mono; font.pixelSize: Theme.textMd; anchors.verticalCenter: parent.verticalCenter }
                        Text { text: overlay.placeTitle; color: overlay.theme.fg; font.family: Theme.font; font.pixelSize: Theme.textMd; font.weight: Font.DemiBold; anchors.verticalCenter: parent.verticalCenter }
                    }
                    MouseArea { id: placeMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: { overlay.query = ""; overlay.goBack(); } }
                }
                Item {
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    TextInput {
                        id: searchInput
                        anchors.fill: parent
                        verticalAlignment: TextInput.AlignVCenter
                        text: overlay.query
                        onTextChanged: { overlay.query = text; overlay.selectedChoiceIndex = -1; }
                        color: overlay.theme.fg
                        selectionColor: overlay.theme.accent
                        font.family: Theme.font; font.pixelSize: 17
                        focus: overlay.open
                        clip: true
                        Accessible.role: Accessible.EditableText
                        Accessible.name: "Search apps, windows, files and settings"
                        Accessible.description: overlay.appsGridActive
                            ? "Arrow keys pick an app, Enter opens it, Tab changes category, Backspace or Escape goes back, typing searches everything"
                            : "Up and Down pick a result, Enter opens it, Backspace goes back, Escape closes"
                        Keys.onEscapePressed: event => overlay.escapeKey(event)
                        // Qt runs a key's own handler (onDownPressed...) before onPressed and accepts the key,
                        // so these go through navKey: the options menu, when up, gets them first
                        Keys.onUpPressed: event => overlay.navKey(event)
                        Keys.onDownPressed: event => overlay.navKey(event)
                        Keys.onLeftPressed: event => overlay.horizKey(event)
                        Keys.onRightPressed: event => overlay.horizKey(event)
                        Keys.onTabPressed: event => overlay.navKey(event)
                        Keys.onBacktabPressed: event => overlay.navKey(event)
                        Keys.onReturnPressed: event => overlay.navKey(event)
                        Keys.onEnterPressed: event => overlay.navKey(event)
                        Keys.onPressed: event => {
                            if (overlay.searchKey(event)) return;
                            if (event.key === Qt.Key_Backspace && overlay.query.length === 0) { overlay.goBack(); event.accepted = true; }
                            else if (event.key === Qt.Key_PageDown) {
                                if (overlay.appsGridActive) overlay.gridMoveTo(overlay.gridIndex + overlay.appGridCols * 3);
                                else overlay.move(8);
                                event.accepted = true;
                            }
                            else if (event.key === Qt.Key_P && (event.modifiers & Qt.ControlModifier)) {
                                overlay.togglePin(overlay.appsGridActive ? overlay.appGridTiles[overlay.gridIndex] : overlay.results[overlay.selectedIndex]);
                                event.accepted = true;
                            }
                            else if (event.key === Qt.Key_PageUp) {
                                if (overlay.appsGridActive) overlay.gridMoveTo(overlay.gridIndex - overlay.appGridCols * 3);
                                else overlay.move(-8);
                                event.accepted = true;
                            }
                            // Home/End pick the first/last result while the box is empty (or with Ctrl);
                            // otherwise they keep moving the text cursor as usual
                            else if ((event.key === Qt.Key_Home || event.key === Qt.Key_End)
                                     && (overlay.query.length === 0 || (event.modifiers & Qt.ControlModifier))) {
                                if (overlay.appsGridActive) overlay.gridMoveTo(event.key === Qt.Key_Home ? 0 : overlay.appGridTiles.length - 1);
                                else overlay.moveTo(event.key === Qt.Key_Home ? overlay.firstSelectable() : overlay.lastSelectable());
                                event.accepted = true;
                            }
                        }
                    }
                    Text {
                        anchors.verticalCenter: parent.verticalCenter
                        visible: overlay.query.length === 0
                        text: (overlay.currentMenuId === "root" || overlay.currentMenuId === "apps")
                            ? "Search apps, windows, files, settings…"
                            : "Search " + overlay.placeTitle.toLowerCase() + " and everything else…"
                        color: overlay.theme.muted
                        font.family: Theme.font; font.pixelSize: 17
                        width: parent.width; elide: Text.ElideRight      // a long place name must not run out of the box
                    }
                }
                Text {
                    visible: overlay.appsGridActive
                    text: overlay.appGridTiles.length + (overlay.appGridTiles.length === 1 ? " app" : " apps")
                    color: overlay.theme.muted
                    font.family: Theme.font; font.pixelSize: Theme.textSm
                }
            }
            Rectangle { Layout.fillWidth: true; implicitHeight: 1; color: overlay.theme.border }

            // Compact Spotlight bar hint (shown only when compact mode is active & root is collapsed)
            RowLayout {
                visible: overlay.compactCollapsed
                Layout.fillWidth: true
                Layout.fillHeight: false
                Layout.preferredHeight: 36
                Layout.leftMargin: 18
                Layout.rightMargin: 14
                spacing: 8
                Text {
                    Layout.fillWidth: true
                    text: "Type to search apps, windows, files, settings, math & units"
                    color: overlay.theme.muted
                    font.family: Theme.font
                    font.pixelSize: Theme.textSm
                    elide: Text.ElideRight
                }
                Rectangle {
                    implicitWidth: browseLbl.implicitWidth + 16
                    implicitHeight: Theme.chipH
                    radius: Theme.radiusSm
                    color: browseMa.containsMouse ? overlay.theme.surface : "transparent"
                    border.width: 1
                    border.color: overlay.theme.border
                    Accessible.role: Accessible.Button
                    Accessible.name: "Browse menu"
                    Accessible.onPressAction: { overlay.browseExpanded = true; overlay.kbSel = false; }
                    Text {
                        id: browseLbl
                        anchors.centerIn: parent
                        text: "↓ Browse menu"
                        color: browseMa.containsMouse ? overlay.theme.fg : overlay.theme.muted
                        font.family: Theme.font
                        font.pixelSize: Theme.textSm
                    }
                    MouseArea {
                        id: browseMa
                        anchors.fill: parent
                        hoverEnabled: true
                        cursorShape: Qt.PointingHandCursor
                        onClicked: { overlay.browseExpanded = true; overlay.kbSel = false; }
                    }
                }
            }

            // Visual App Icon Grid (active inside Apps when search box is empty; typing immediately hands over to Unified Spotlight)
            Flow {
                visible: overlay.appsGridActive
                Layout.fillWidth: true
                Layout.fillHeight: false
                Layout.leftMargin: 12
                Layout.rightMargin: 12
                Layout.topMargin: 10
                Layout.bottomMargin: 6
                spacing: 6
                Repeater {
                    model: overlay.appCategories
                    delegate: Rectangle {
                        required property string modelData
                        readonly property bool on: overlay.appCategory === modelData
                        implicitWidth: appChipLbl.implicitWidth + 20
                        implicitHeight: Theme.chipH + 2
                        radius: 13
                        color: on ? Theme.alpha(overlay.theme.accent, 0.2)
                             : (appChipMa.containsMouse && !appMenu.visible ? overlay.theme.border : overlay.theme.surface)
                        border.width: 1
                        border.color: on ? overlay.theme.accent : "transparent"
                        Accessible.role: Accessible.Button
                        Accessible.name: modelData
                        Accessible.checked: on
                        Accessible.onPressAction: overlay.appCategory = modelData
                        Text {
                            id: appChipLbl
                            anchors.centerIn: parent
                            text: modelData
                            color: parent.on ? overlay.theme.fg : overlay.theme.muted
                            font.family: Theme.font; font.pixelSize: Theme.textMd; font.weight: Font.DemiBold
                        }
                        MouseArea {
                            id: appChipMa
                            anchors.fill: parent
                            hoverEnabled: !appMenu.visible
                            cursorShape: Qt.PointingHandCursor
                            onClicked: overlay.appCategory = modelData
                        }
                    }
                }
            }

            GridView {
                id: appGridView
                visible: overlay.appsGridActive
                Layout.fillWidth: true
                Layout.fillHeight: true
                Layout.leftMargin: 10
                Layout.rightMargin: 10
                Layout.bottomMargin: 4
                clip: true
                boundsBehavior: Flickable.StopAtBounds
                interactive: !appMenu.visible
                cellWidth: Math.floor(width / overlay.appGridCols)
                cellHeight: 98
                model: overlay.appsGridActive ? overlay.appGridTiles : []
                currentIndex: overlay.gridIndex
                highlightFollowsCurrentItem: false
                Accessible.role: Accessible.List
                Accessible.name: "Apps grid"

                delegate: Item {
                    id: appTile
                    required property var modelData
                    required property int index
                    readonly property bool sel: index === overlay.gridIndex
                    width: appGridView.cellWidth
                    height: appGridView.cellHeight
                    Accessible.role: Accessible.ListItem
                    Accessible.name: modelData.label || ""
                    Accessible.description: modelData.sub || ""
                    Accessible.selected: sel
                    Accessible.onPressAction: overlay.activate(modelData)

                    Rectangle {
                        anchors.fill: parent
                        anchors.margins: 3
                        radius: Theme.radius
                        color: appTile.sel ? Theme.alpha(overlay.theme.accent, 0.16)
                             : (appTileMa.containsMouse && !appMenu.visible ? overlay.theme.surface : "transparent")
                        border.width: appTile.sel && overlay.kbSel ? Theme.focusWidth : 0
                        border.color: Theme.focusRing
                    }
                    ColumnLayout {
                        anchors.fill: parent
                        anchors.margins: 8
                        spacing: 6
                        Item {
                            Layout.alignment: Qt.AlignHCenter
                            Layout.preferredWidth: 46
                            Layout.preferredHeight: 46
                            Image {
                                id: appTileImg
                                anchors.fill: parent
                                visible: !!modelData.image && status === Image.Ready
                                source: modelData.image || ""
                                sourceSize.width: 96; sourceSize.height: 96
                                fillMode: Image.PreserveAspectFit
                                asynchronous: true
                                smooth: true
                            }
                            Text {
                                anchors.centerIn: parent
                                visible: !appTileImg.visible
                                text: "󰣆"
                                color: overlay.theme.fg
                                font.family: Theme.mono; font.pixelSize: 30
                            }
                        }
                        Text {
                            Layout.fillWidth: true
                            Layout.fillHeight: true
                            text: modelData.label || ""
                            color: overlay.theme.fg
                            font.family: Theme.font; font.pixelSize: Theme.textMd
                            font.weight: appTile.sel ? Font.DemiBold : Font.Normal
                            horizontalAlignment: Text.AlignHCenter
                            wrapMode: Text.Wrap
                            maximumLineCount: 2
                            elide: Text.ElideRight
                        }
                    }
                    MouseArea {
                        id: appTileMa
                        anchors.fill: parent
                        hoverEnabled: !appMenu.visible
                        acceptedButtons: Qt.LeftButton | Qt.RightButton
                        cursorShape: Qt.PointingHandCursor
                        onPositionChanged: m => overlay.gridHoverPick(appTileMa, m, index)
                        onClicked: m => overlay.gridPointerAt(m.button === Qt.RightButton ? "right" : "left", appTileMa.mapToItem(card, m.x, m.y), index)
                    }
                }

                Text {
                    anchors.centerIn: parent
                    visible: overlay.appsGridActive && overlay.appGridTiles.length === 0
                    text: "No apps in " + overlay.appCategory
                    color: overlay.theme.muted
                    font.family: Theme.font; font.pixelSize: Theme.textLg
                }
            }

            // Quick-action footer strip for Apps management right inside MenuOverlay
            Rectangle { visible: overlay.appsGridActive; Layout.fillWidth: true; implicitHeight: 1; color: overlay.theme.border }
            RowLayout {
                visible: overlay.appsGridActive
                Layout.fillWidth: true
                Layout.fillHeight: false
                Layout.preferredHeight: 38
                Layout.leftMargin: 12
                Layout.rightMargin: 12
                spacing: 6
                Repeater {
                    model: overlay.appQuickActions
                    delegate: Rectangle {
                        required property var modelData
                        implicitWidth: qaRow.implicitWidth + 16
                        implicitHeight: Theme.chipH + 2
                        radius: Theme.radiusMd
                        color: qaMa.containsMouse && !appMenu.visible ? overlay.theme.surface : "transparent"
                        border.width: 1
                        border.color: qaMa.containsMouse && !appMenu.visible ? overlay.theme.accent : overlay.theme.border
                        Accessible.role: Accessible.Button
                        Accessible.name: modelData.label
                        Accessible.onPressAction: overlay.runAppQuickAction(modelData)
                        Row {
                            id: qaRow
                            anchors.centerIn: parent
                            spacing: 5
                            Text {
                                text: modelData.icon
                                color: qaMa.containsMouse ? overlay.theme.accent : overlay.theme.muted
                                font.family: Theme.mono; font.pixelSize: Theme.textMd
                                anchors.verticalCenter: parent.verticalCenter
                            }
                            Text {
                                text: modelData.label
                                color: qaMa.containsMouse ? overlay.theme.fg : overlay.theme.muted
                                font.family: Theme.font; font.pixelSize: Theme.textSm; font.weight: Font.Medium
                                anchors.verticalCenter: parent.verticalCenter
                            }
                        }
                        MouseArea {
                            id: qaMa
                            anchors.fill: parent
                            hoverEnabled: !appMenu.visible
                            cursorShape: Qt.PointingHandCursor
                            onClicked: overlay.runAppQuickAction(modelData)
                        }
                    }
                }
                Item { Layout.fillWidth: true }
            }

            ListView {
                id: list
                visible: !overlay.compactCollapsed && !overlay.appsGridActive
                Layout.fillWidth: true
                Layout.fillHeight: true
                Layout.margins: 8
                clip: true
                boundsBehavior: Flickable.StopAtBounds
                interactive: !appMenu.visible          // no scrolling or dragging the list under an open options menu
                model: overlay.results
                currentIndex: overlay.selectedIndex
                highlightFollowsCurrentItem: false
                Accessible.role: Accessible.List
                Accessible.name: "Results"

                delegate: Item {
                    id: rowItem
                    required property var modelData
                    required property int index
                    readonly property bool isHeader: modelData.kind === "header"
                    readonly property bool sel: index === overlay.selectedIndex
                    readonly property bool hasChoices: !!modelData.choices && modelData.choices.length > 0
                    readonly property string stateCmd: (modelData.item && modelData.item.state) ? modelData.item.state : ""
                    readonly property string rowStateRaw: stateCmd ? String((overlay.rawStates && overlay.rawStates[stateCmd]) || overlay.states[stateCmd] || "").trim().toLowerCase() : ""
                    readonly property string rowState: {
                        if (!stateCmd) return "";
                        if (hasChoices && rowStateRaw) {
                            const hit = modelData.choices.find(ch => String(ch.value || "").trim().toLowerCase() === rowStateRaw);
                            if (hit && hit.label) return hit.label;
                        }
                        return overlay.states[stateCmd] || "";
                    }
                    // A toggle's current state ("On" / "Off"), for UiDescribe: the row's "state" control field
                    readonly property string uiState: rowState
                    width: ListView.view.width
                    height: isHeader ? 28 : (modelData.sub ? 46 : 38)
                    Accessible.role: isHeader ? Accessible.Heading : Accessible.ListItem
                    Accessible.name: modelData.label || ""
                    Accessible.description: [rowState ? "currently " + rowState : "", modelData.hint ? "shortcut " + modelData.hint : "", modelData.sub || ""].filter(x => x).join(", ")
                    Accessible.selected: sel
                    Accessible.onPressAction: if (!isHeader) overlay.activate(modelData)

                    Text {
                        visible: rowItem.isHeader
                        anchors.left: parent.left; anchors.leftMargin: 12
                        anchors.bottom: parent.bottom; anchors.bottomMargin: 5
                        text: modelData.label
                        color: overlay.theme.muted
                        font.family: Theme.font; font.pixelSize: Theme.textSm; font.weight: Font.DemiBold
                    }
                    Rectangle {
                        visible: !rowItem.isHeader
                        anchors.fill: parent
                        radius: Theme.radius
                        color: rowItem.sel ? Theme.alpha(overlay.theme.accent, 0.16)
                             : (rowMa.containsMouse && !appMenu.visible ? overlay.theme.surface : "transparent")
                        // Keyboard focus ring on the picked row (only after arrow keys, never for the mouse;
                        // when a choice pill itself holds focus, let the pill draw the focus ring)
                        border.width: rowItem.sel && overlay.kbSel && !(rowItem.hasChoices && overlay.selectedChoiceIndex >= 0) ? Theme.focusWidth : 0
                        border.color: Theme.focusRing
                    }
                    MouseArea {
                        id: rowMa
                        anchors.fill: parent
                        enabled: !rowItem.isHeader
                        hoverEnabled: !appMenu.visible
                        acceptedButtons: Qt.LeftButton | Qt.RightButton
                        cursorShape: Qt.PointingHandCursor
                        // Only a real mouse move picks the row: rows scrolling under a resting
                        // pointer must not steal the keyboard selection
                        onPositionChanged: m => overlay.hoverPick(rowMa, m, index)
                        // While the options menu is up its catcher gets the clicks, so this only sees real ones
                        onClicked: m => overlay.pointerAt(m.button === Qt.RightButton ? "right" : "left", rowMa.mapToItem(card, m.x, m.y), index)
                    }
                    RowLayout {
                        visible: !rowItem.isHeader
                        anchors.fill: parent
                        anchors.leftMargin: 12
                        anchors.rightMargin: 12
                        spacing: 12
                        Item {
                            Layout.preferredWidth: 28
                            Layout.preferredHeight: 28
                            Image {
                                id: img
                                anchors.fill: parent
                                visible: !!modelData.image && status === Image.Ready
                                source: modelData.image || ""
                                sourceSize.width: 64; sourceSize.height: 64
                                fillMode: Image.PreserveAspectFit
                                asynchronous: true
                                smooth: true
                            }
                            Text {
                                anchors.centerIn: parent
                                visible: !img.visible
                                text: modelData.icon || "•"
                                color: rowItem.sel ? overlay.theme.accent : overlay.theme.fg
                                font.family: Theme.mono; font.pixelSize: 17
                            }
                        }
                        ColumnLayout {
                            Layout.fillWidth: true
                            Layout.minimumWidth: 96
                            Layout.rightMargin: pinChip.visible ? pinChip.width + 8 : 0     // a long description ends before the pin button
                            spacing: 1
                            Text {
                                Layout.fillWidth: true
                                text: modelData.label || ""
                                color: overlay.theme.fg
                                font.family: Theme.font; font.pixelSize: 14
                                font.weight: rowItem.sel ? Font.DemiBold : Font.Normal
                                elide: Text.ElideRight
                            }
                            Text {
                                Layout.fillWidth: true
                                visible: !!modelData.sub
                                text: modelData.sub || ""
                                color: overlay.theme.muted
                                font.family: Theme.font; font.pixelSize: Theme.textSm
                                elide: Text.ElideRight
                            }
                        }
                        // Inline segmented choice pills for grouped multi-option rows
                        Rectangle {
                            visible: rowItem.hasChoices
                            Layout.alignment: Qt.AlignVCenter
                            Layout.maximumWidth: Math.max(180, rowItem.width * 0.62)
                            implicitWidth: Math.min(choiceRow.implicitWidth + 6, Layout.maximumWidth)
                            implicitHeight: Theme.chipH + 4
                            radius: Theme.radiusMd
                            color: overlay.theme.surface
                            border.width: 1
                            border.color: overlay.theme.border
                            clip: true
                            Row {
                                id: choiceRow
                                anchors.centerIn: parent
                                spacing: 2
                                Repeater {
                                    model: rowItem.hasChoices ? modelData.choices : []
                                    delegate: Rectangle {
                                        id: pill
                                        required property var modelData
                                        required property int index
                                        readonly property bool isStateBacked: rowItem.stateCmd !== ""
                                        readonly property bool isActive: isStateBacked && rowItem.rowStateRaw !== ""
                                                                         && String(modelData.value || "").trim().toLowerCase() === rowItem.rowStateRaw
                                        readonly property bool isDanger: modelData.danger === true
                                        readonly property bool kbFocused: rowItem.sel && overlay.kbSel && overlay.selectedChoiceIndex === index
                                        readonly property bool hovered: pillMa.containsMouse && !appMenu.visible
                                        implicitWidth: pillLbl.implicitWidth + 16
                                        implicitHeight: Theme.chipH
                                        radius: Theme.radiusSm
                                        color: isActive ? overlay.theme.accent
                                             : (isDanger && (hovered || kbFocused)) ? Theme.alpha(overlay.theme.red, 0.22)
                                             : hovered ? Theme.alpha(overlay.theme.fg, Theme.hoverAlpha)
                                             : kbFocused ? Theme.alpha(overlay.theme.accent, Theme.selectedAlpha)
                                             : "transparent"
                                        border.width: kbFocused ? Theme.focusWidth : 0
                                        border.color: isDanger ? overlay.theme.red : Theme.focusRing
                                        Accessible.role: isStateBacked ? Accessible.RadioButton : Accessible.Button
                                        Accessible.name: modelData.label || ""
                                        Accessible.checked: isActive
                                        Accessible.onPressAction: overlay.runChoice(rowItem.modelData.item, modelData)
                                        Text {
                                            id: pillLbl
                                            anchors.centerIn: parent
                                            text: modelData.label || ""
                                            color: pill.isActive ? Theme.onAccent
                                                 : (pill.isDanger && (pill.hovered || pill.kbFocused)) ? Theme.redText
                                                 : pill.isDanger ? overlay.theme.muted
                                                 : (pill.hovered || pill.kbFocused || !pill.isStateBacked) ? overlay.theme.fg
                                                 : overlay.theme.muted
                                            font.family: Theme.font
                                            font.pixelSize: Theme.textMd
                                            font.weight: pill.isActive ? Font.DemiBold : Font.Normal
                                        }
                                        MouseArea {
                                            id: pillMa
                                            anchors.fill: parent
                                            hoverEnabled: !appMenu.visible
                                            acceptedButtons: Qt.LeftButton | Qt.RightButton
                                            cursorShape: Qt.PointingHandCursor
                                            onPositionChanged: m => overlay.hoverPick(pillMa, m, rowItem.index)
                                            onClicked: m => {
                                                if (appMenu.visible) {
                                                    overlay.menuCatch(m.button === Qt.RightButton ? "right" : "left", pillMa.mapToItem(card, m.x, m.y));
                                                    return;
                                                }
                                                if (m.button === Qt.RightButton) {
                                                    overlay.pointerAt("right", pillMa.mapToItem(card, m.x, m.y), rowItem.index);
                                                } else {
                                                    overlay.kbSel = false;
                                                    overlay.selectedIndex = rowItem.index;
                                                    overlay.runChoice(rowItem.modelData.item, pill.modelData);
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        // Workspace badge for already-open windows ("WS 2" or "Minimized")
                        Rectangle {
                            visible: modelData.kind === "window" && !!modelData.badge
                            implicitWidth: wsBadgeT.implicitWidth + 14; implicitHeight: 18; radius: Theme.radiusXs
                            color: modelData.minimized ? "transparent" : Theme.alpha(overlay.theme.accent, 0.14)
                            border.width: 1
                            border.color: modelData.minimized ? overlay.theme.border : Theme.alpha(overlay.theme.accent, 0.4)
                            Text {
                                id: wsBadgeT
                                anchors.centerIn: parent
                                text: modelData.badge || ""
                                color: modelData.minimized ? overlay.theme.muted : overlay.theme.fg
                                font.family: Theme.mono; font.pixelSize: Theme.textXs; font.weight: Font.DemiBold
                            }
                        }
                        // A toggle's current state, then the keyboard shortcut, right-aligned
                        Rectangle {
                            visible: !!rowItem.rowState && !rowItem.hasChoices
                            implicitWidth: stT.implicitWidth + 14; implicitHeight: 18; radius: 9
                            readonly property bool on: rowItem.rowState === "On"
                            color: on ? Theme.alpha(overlay.theme.accent, 0.2) : "transparent"
                            border.width: 1
                            border.color: on ? overlay.theme.accent : overlay.theme.border
                            Text { id: stT; anchors.centerIn: parent; text: rowItem.rowState; color: parent.on ? overlay.theme.fg : overlay.theme.muted; font.family: Theme.font; font.pixelSize: Theme.textXs; font.weight: Font.DemiBold }
                        }
                        Text {
                            visible: !!modelData.hint && !rowItem.hasChoices
                            text: modelData.hint || ""
                            color: overlay.theme.muted
                            font.family: Theme.mono; font.pixelSize: Theme.textSm
                        }
                        Text {
                            visible: !!modelData.chevron || modelData.kind === "app" && rowItem.sel
                            text: modelData.chevron ? "󰅂" : "↵"
                            color: overlay.theme.muted
                            font.family: modelData.chevron ? Theme.mono : Theme.font; font.pixelSize: Theme.text
                        }
                    }
                    // Pin / unpin this app in the dock
                    Rectangle {
                        id: pinChip
                        readonly property bool pinned: overlay.isPinned(modelData)
                        visible: modelData.kind === "app" && !appMenu.visible && (rowMa.containsMouse || pinMa.containsMouse || overlay.selectedIndex === index)
                        anchors.right: parent.right
                        anchors.rightMargin: 34
                        anchors.verticalCenter: parent.verticalCenter
                        implicitWidth: pinTxt.implicitWidth + 16
                        implicitHeight: 24
                        radius: 12
                        color: pinMa.containsMouse ? overlay.theme.surface : "transparent"
                        border.width: 1
                        border.color: overlay.theme.border
                        Text {
                            id: pinTxt
                            anchors.centerIn: parent
                            text: parent.pinned ? "󰐃  In dock" : "󰐃  Pin to dock"
                            color: parent.pinned ? overlay.theme.accent : overlay.theme.muted
                            font.family: Theme.font; font.pixelSize: Theme.textSm
                        }
                        MouseArea { id: pinMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: overlay.togglePin(modelData) }
                    }
                }
            }

            // Footer hints
            Rectangle { visible: !overlay.compactCollapsed; Layout.fillWidth: true; implicitHeight: 1; color: overlay.theme.border }
            RowLayout {
                visible: !overlay.compactCollapsed
                Layout.fillWidth: true
                Layout.fillHeight: false
                Layout.preferredHeight: 34
                Layout.leftMargin: 16
                Layout.rightMargin: 16
                spacing: 16
                Repeater {
                    model: overlay.appsGridActive
                        ? [["←↑↓→", "move"], ["↵", "open"], ["Tab", "category"], ["Ctrl+P", "pin"], ["Menu", "options"], ["⌫", "back"]]
                        : [["↑↓", "move"], ["↵", "open"], ["Ctrl+P", "pin"], ["Menu", "options"], ["⌫", "back"], ["?", "ask AI"], ["=", "calculate"], ["/", "files"]]
                    delegate: Row {
                        required property var modelData
                        spacing: 5
                        Rectangle {
                            width: Math.max(18, k.implicitWidth + 8); height: 18; radius: Theme.radiusXs
                            color: overlay.theme.surface; border.color: overlay.theme.border
                            Text { id: k; anchors.centerIn: parent; text: modelData[0]; color: overlay.theme.fg; font.family: Theme.font; font.pixelSize: Theme.textXs }
                        }
                        Text { text: modelData[1]; color: overlay.theme.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; anchors.verticalCenter: parent.verticalCenter }
                    }
                }
                Item { Layout.fillWidth: true }
            }
        }

        // While the options menu is up this catches every click and wheel turn on the card outside the menu: a click
        // only dismisses it (a right-click on another row opens that row's menu), nothing underneath launches or scrolls
        // (outside the card the overlay closes)
        MouseArea {
            anchors.fill: parent
            z: 19
            enabled: appMenu.visible
            acceptedButtons: Qt.AllButtons
            onClicked: m => overlay.menuCatch(m.button === Qt.RightButton ? "right" : "left", Qt.point(m.x, m.y))
            onWheel: w => w.accepted = true
        }
        AppContextMenu {
            id: appMenu
            onChosen: (id, row) => overlay.menuChosen(id, row)
            onUninstall: (app, inf) => overlay.uninstallApp(app)
        }
    }
}
