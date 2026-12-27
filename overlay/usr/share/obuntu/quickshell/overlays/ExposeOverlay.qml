import Quickshell
import Quickshell.Wayland
import Quickshell.Hyprland
import Quickshell.Io
import QtQuick
import QtQuick.Layouts
import qs.controls
import qs.theme

// Obuntu Exposé & Mission Control: native full-screen live window overview,
// workspace strip with drag-to-move, Quick Look, type-to-search, and App Windows mode.
//
// Controls:
//   Arrows / Home / End   select window card
//   Enter                 activate (or restore minimised) window
//   Space / Shift+Space   Quick Look enlarge (~75% viewport; Shift = slower animation)
//   Tab                   toggle All windows / Current workspace scope
//   1-9, 0                switch workspace (when search is empty)
//   Shift+Q / MiddleClick close selected / clicked window
//   Drag card -> WS tile  move window silently to that workspace (keeps Exposé open)
//   Type                  live filter by title, app class, or workspace
//   Esc                   close Quick Look -> clear search -> close Exposé
PanelWindow {
    id: expose
    required property var theme

    // ---- Config synced live from ~/.config/obuntu/expose.json ----
    property bool livePreviews: true
    property bool workspaceStrip: true
    property string defaultScope: "all"       // all | workspace
    property bool showCloseButton: true
    property int hotCornerDelayMs: 120
    property bool disableHotCornersInFullscreen: true
    property var hotCorners: ({
        topLeft: "all",
        topRight: "off",
        bottomLeft: "off",
        bottomRight: "off"
    })

    readonly property string configPath: (Quickshell.env("XDG_CONFIG_HOME") || (Quickshell.env("HOME") + "/.config")) + "/obuntu/expose.json"

    function applyConfigJson(raw) {
        try {
            const j = JSON.parse(raw);
            if (!j || typeof j !== "object") return;
            if (typeof j.livePreviews === "boolean") expose.livePreviews = j.livePreviews;
            if (typeof j.workspaceStrip === "boolean") expose.workspaceStrip = j.workspaceStrip;
            if (j.defaultScope === "all" || j.defaultScope === "workspace") expose.defaultScope = j.defaultScope;
            if (typeof j.showCloseButton === "boolean") expose.showCloseButton = j.showCloseButton;
            if (typeof j.hotCornerDelayMs === "number" && j.hotCornerDelayMs >= 0 && j.hotCornerDelayMs <= 1000)
                expose.hotCornerDelayMs = Math.round(j.hotCornerDelayMs);
            if (typeof j.disableHotCornersInFullscreen === "boolean")
                expose.disableHotCornersInFullscreen = j.disableHotCornersInFullscreen;
            if (j.hotCorners && typeof j.hotCorners === "object") {
                const valid = ["all", "app", "desktop", "apps", "notifications", "lock", "off"];
                const next = {
                    topLeft: valid.indexOf(j.hotCorners.topLeft) >= 0 ? j.hotCorners.topLeft : "all",
                    topRight: valid.indexOf(j.hotCorners.topRight) >= 0 ? j.hotCorners.topRight : "off",
                    bottomLeft: valid.indexOf(j.hotCorners.bottomLeft) >= 0 ? j.hotCorners.bottomLeft : "off",
                    bottomRight: valid.indexOf(j.hotCorners.bottomRight) >= 0 ? j.hotCorners.bottomRight : "off"
                };
                expose.hotCorners = next;
            }
        } catch (e) {}
    }

    function reloadConfig() { configFile.reload(); }

    FileView {
        id: configFile
        path: expose.configPath
        printErrors: false
        watchChanges: true
        onFileChanged: reload()
        onLoaded: expose.applyConfigJson(text())
    }

    // ---- Overlay state ----
    property bool open: false
    property string mode: "all"               // all | app
    property string scope: "all"              // all | workspace
    property string query: ""
    property string appFilterClass: ""
    property string appFilterLabel: ""
    property int sel: 0
    property bool kbSel: false
    property var quickLookWin: null
    property bool quickLookSlow: false
    property bool suppressFocusClose: false

    // Drag-and-drop state (window card -> workspace strip tile)
    property var dragWin: null
    property real dragX: 0
    property real dragY: 0
    property int dragTargetWs: -1

    // Live Hyprland client snapshot (supplements Hyprland.toplevels with floating/class/focusHistoryID)
    property var hyprClients: []
    property int activeWsId: 1
    property int refreshRev: 0

    // Offscreen test stand-in state (never active on a real desktop)
    property bool stubMode: false
    property var stubWindows: []
    property var stubWorkspaces: []
    property int stubActiveWs: 1
    property string stubActiveClass: ""
    property var stubLog: []

    visible: open
    anchors { top: true; bottom: true; left: true; right: true }
    color: "transparent"
    WlrLayershell.layer: WlrLayer.Overlay
    WlrLayershell.namespace: "obuntu-expose"
    WlrLayershell.exclusionMode: ExclusionMode.Ignore
    WlrLayershell.keyboardFocus: dismiss.focusMode

    // Lock screen, auth prompts, and external focus changes always release the keyboard cleanly.
    PopupDismiss {
        id: dismiss
        name: "ExposeOverlay"
        active: expose.open
        screen: expose.screen
        backdrop: false
        closeOnFocusChange: !expose.suppressFocusClose
        windows: [expose]
        onDismissed: expose.close()
    }

    Timer {
        id: suppressFocusTimer
        interval: 450
        onTriggered: expose.suppressFocusClose = false
    }
    function holdFocusClose() {
        expose.suppressFocusClose = true;
        suppressFocusTimer.restart();
    }

    // ---- Hyprland snapshot refresh ----
    Process {
        id: clientsProc
        command: ["hyprctl", "-j", "clients"]
        stdout: StdioCollector {
            onStreamFinished: {
                try {
                    const arr = JSON.parse(this.text || "[]");
                    if (Array.isArray(arr)) {
                        expose.hyprClients = arr;
                        expose.refreshRev += 1;
                    }
                } catch (e) {}
            }
        }
    }
    Process {
        id: activeWsProc
        command: ["hyprctl", "-j", "activeworkspace"]
        stdout: StdioCollector {
            onStreamFinished: {
                try {
                    const j = JSON.parse(this.text || "{}");
                    if (j && typeof j.id === "number" && j.id > 0) expose.activeWsId = j.id;
                } catch (e) {}
            }
        }
    }
    function refreshWindows() {
        if (expose.stubMode) { expose.refreshRev += 1; return; }
        try { Hyprland.refreshToplevels(); } catch (e) {}
        try { Hyprland.refreshWorkspaces(); } catch (e) {}
        if (!clientsProc.running) clientsProc.running = true;
        if (!activeWsProc.running) activeWsProc.running = true;
        const fws = Hyprland.focusedWorkspace;
        if (fws && fws.id > 0) expose.activeWsId = fws.id;
    }

    // ---- Helpers: addresses, apps, icons, CE+ sensitive-window check ----
    function normAddr(a) {
        if (!a) return "";
        return "0x" + String(a).toLowerCase().replace(/^0x/, "");
    }
    function entryFor(appId) {
        if (!appId) return null;
        const direct = DesktopEntries.byId(appId);
        if (direct) return direct;
        const low = String(appId).toLowerCase();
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
    function appDisplayName(cls) {
        if (!cls) return "Application";
        const e = expose.entryFor(cls);
        if (e && e.name) return e.name;
        const parts = String(cls).split(".");
        const tail = parts[parts.length - 1] || String(cls);
        return tail.charAt(0).toUpperCase() + tail.slice(1);
    }
    // CE+ Privacy Blur: matches Dock.qml's sensitive-window check + lock screen guard
    function isSensitive(w) {
        if (!w) return false;
        if (w.stub && w.sensitive) return true;
        const cls = String(w.appClass || w.appId || "");
        const ttl = String(w.title || "");
        return /keepass|bitwarden|1password|proton.?pass|enpass|lastpass|dashlane|seahorse|keyring|pinentry|password|hyprlock|hyprpolkitagent|polkit|obuntu-secure/i.test(cls)
            || /password|passphrase|keepass|bitwarden|1password|keyring|vault|authenticate/i.test(ttl);
    }
    function currentWsId() {
        if (expose.stubMode) return expose.stubActiveWs;
        const fws = Hyprland.focusedWorkspace;
        if (fws && fws.id > 0) return fws.id;
        return expose.activeWsId > 0 ? expose.activeWsId : 1;
    }

    // ---- Normalized window list ----
    readonly property var allWindows: {
        expose.refreshRev;
        if (expose.stubMode) {
            return (expose.stubWindows || []).map(s => {
                const cls = String(s.appClass || s.appId || "");
                const wsId = s.minimized ? -99 : (typeof s.workspaceId === "number" ? s.workspaceId : 1);
                const wsName = s.minimized ? "special:minimized" : (s.workspaceName || String(wsId));
                const e = expose.entryFor(cls);
                return {
                    stub: true,
                    address: expose.normAddr(s.address || ("0x" + s.title)),
                    title: String(s.title || cls || "Window"),
                    appClass: cls,
                    appName: s.appName || (e ? e.name : expose.appDisplayName(cls)),
                    icon: expose.iconUrl(s.icon || (e ? e.icon : "")),
                    workspaceId: wsId,
                    workspaceName: wsName,
                    minimized: !!s.minimized,
                    floating: !!s.floating,
                    activated: !!s.activated,
                    sensitive: !!s.sensitive || expose.isSensitive({ appClass: cls, title: s.title }),
                    focusHistoryID: typeof s.focusHistoryID === "number" ? s.focusHistoryID : 99,
                    wayland: null
                };
            });
        }

        // Real Hyprland desktop: correlate Hyprland.toplevels (for live ScreencopyView)
        // with hyprctl clients (for floating/class/focusHistoryID).
        const htops = Hyprland.toplevels.values;
        const waylandByAddr = {};
        const htopByAddr = {};
        for (let i = 0; i < htops.length; i++) {
            const h = htops[i];
            if (!h) continue;
            const a = expose.normAddr(h.address);
            if (!a) continue;
            htopByAddr[a] = h;
            if (h.wayland) waylandByAddr[a] = h.wayland;
        }

        const out = [];
        const seen = {};

        if (expose.hyprClients && expose.hyprClients.length > 0) {
            for (let i = 0; i < expose.hyprClients.length; i++) {
                const c = expose.hyprClients[i];
                if (!c || c.mapped === false) continue;
                const a = expose.normAddr(c.address);
                if (!a || seen[a]) continue;
                const cls = String(c["class"] || c.initialClass || "");
                if (/^quickshell$/i.test(cls) || /^org\.quickshell$/i.test(cls)) continue;
                seen[a] = true;
                const wsObj = c.workspace || {};
                const wsName = String(wsObj.name || "");
                const wsId = typeof wsObj.id === "number" ? wsObj.id : 1;
                const mini = wsName === "special:minimized";
                const h = htopByAddr[a];
                const wl = waylandByAddr[a] || null;
                const e = expose.entryFor(cls);
                const ttl = String(c.title || (wl ? wl.title : "") || cls || "Window");
                out.push({
                    stub: false,
                    address: a,
                    title: ttl,
                    appClass: cls,
                    appName: e ? e.name : expose.appDisplayName(cls),
                    icon: expose.iconUrl(e ? e.icon : ""),
                    workspaceId: wsId,
                    workspaceName: wsName || String(wsId),
                    minimized: mini,
                    floating: !!c.floating,
                    activated: (c.focusHistoryID === 0) || !!(h && h.activated) || !!(wl && wl.activated),
                    sensitive: expose.isSensitive({ appClass: cls, title: ttl }),
                    focusHistoryID: typeof c.focusHistoryID === "number" ? c.focusHistoryID : 999,
                    wayland: wl
                });
            }
        }

        // Also include any Hyprland.toplevels not yet in hyprClients (instant before subprocess finishes)
        for (let i = 0; i < htops.length; i++) {
            const h = htops[i];
            if (!h) continue;
            const a = expose.normAddr(h.address);
            if (!a || seen[a]) continue;
            const obj = h.lastIpcObject || {};
            const cls = String(obj["class"] || (h.wayland ? h.wayland.appId : "") || "");
            if (/^quickshell$/i.test(cls) || /^org\.quickshell$/i.test(cls)) continue;
            seen[a] = true;
            const wsName = h.workspace ? String(h.workspace.name || "") : "";
            const wsId = h.workspace ? h.workspace.id : 1;
            const mini = wsName === "special:minimized";
            const e = expose.entryFor(cls);
            const ttl = String(h.title || (h.wayland ? h.wayland.title : "") || cls || "Window");
            out.push({
                stub: false,
                address: a,
                title: ttl,
                appClass: cls,
                appName: e ? e.name : expose.appDisplayName(cls),
                icon: expose.iconUrl(e ? e.icon : ""),
                workspaceId: wsId,
                workspaceName: wsName || String(wsId),
                minimized: mini,
                floating: !!obj.floating,
                activated: !!h.activated || !!(h.wayland && h.wayland.activated),
                sensitive: expose.isSensitive({ appClass: cls, title: ttl }),
                focusHistoryID: typeof obj.focusHistoryID === "number" ? obj.focusHistoryID : 500 + i,
                wayland: h.wayland || null
            });
        }

        out.sort((x, y) => {
            if (x.minimized !== y.minimized) return x.minimized ? 1 : -1;
            return x.focusHistoryID - y.focusHistoryID;
        });
        return out;
    }

    // ---- Filtered windows ----
    readonly property var filteredWindows: {
        const curWs = expose.currentWsId();
        const q = expose.query.trim().toLowerCase();
        let list = expose.allWindows;

        if (expose.mode === "app" && expose.appFilterClass) {
            const target = expose.appFilterClass.toLowerCase();
            list = list.filter(w => String(w.appClass || "").toLowerCase() === target);
        } else if (expose.scope === "workspace") {
            list = list.filter(w => !w.minimized && w.workspaceId === curWs);
        }

        if (!q) return list;
        return list.filter(w => {
            const hay = (w.title + " " + w.appClass + " " + w.appName + " " + (w.minimized ? "minimized" : ("ws " + w.workspaceId))).toLowerCase();
            return hay.indexOf(q) >= 0;
        });
    }

    onFilteredWindowsChanged: {
        if (sel >= filteredWindows.length) sel = Math.max(0, filteredWindows.length - 1);
        if (quickLookWin) {
            const still = filteredWindows.find(w => w.address === quickLookWin.address);
            if (!still) quickLookWin = null;
            else quickLookWin = still;
        }
    }
    onQueryChanged: sel = 0
    onScopeChanged: sel = 0

    // ---- Workspace strip model ----
    readonly property var workspaceTiles: {
        expose.refreshRev;
        const cur = expose.currentWsId();
        const counts = {};
        const ids = {};
        ids[cur] = true;

        if (expose.stubMode) {
            for (const ws of (expose.stubWorkspaces || [])) {
                if (typeof ws === "number" && ws > 0) ids[ws] = true;
                else if (ws && ws.id > 0) ids[ws.id] = true;
            }
        } else {
            const hws = Hyprland.workspaces.values;
            for (let i = 0; i < hws.length; i++) {
                if (hws[i] && hws[i].id > 0) ids[hws[i].id] = true;
            }
        }
        for (const w of expose.allWindows) {
            if (!w.minimized && w.workspaceId > 0) {
                ids[w.workspaceId] = true;
                counts[w.workspaceId] = (counts[w.workspaceId] || 0) + 1;
            }
        }
        const sorted = Object.keys(ids).map(Number).filter(n => n > 0).sort((a, b) => a - b);
        return sorted.map(id => ({
            id: id,
            active: id === cur,
            count: counts[id] || 0
        }));
    }

    readonly property int nextEmptyWorkspaceId: {
        const used = {};
        for (const t of expose.workspaceTiles) used[t.id] = true;
        let id = 1;
        while (used[id]) id++;
        return id;
    }

    // ---- Responsive grid geometry ----
    readonly property int cols: {
        const n = Math.max(1, expose.filteredWindows.length);
        const maxCols = expose.width >= 2200 ? 5 : (expose.width >= 1100 ? 4 : (expose.width >= 760 ? 3 : 2));
        if (n === 1) return 1;
        if (n === 2) return 2;
        if (n <= 4) return Math.min(2, maxCols);
        if (n <= 9) return Math.min(3, maxCols);
        return maxCols;
    }

    // ---- Open / close / mode control ----
    function detectActiveAppClass() {
        if (expose.stubMode) return expose.stubActiveClass;
        const act = expose.allWindows.find(w => w.activated);
        if (act && act.appClass) return act.appClass;
        const top = Hyprland.activeToplevel;
        if (top && top.lastIpcObject && top.lastIpcObject["class"]) return String(top.lastIpcObject["class"]);
        if (top && top.wayland && top.wayland.appId) return String(top.wayland.appId);
        return expose.allWindows.length ? expose.allWindows[0].appClass : "";
    }

    function openMode(targetMode) {
        if (FocusGuard.locked || FocusGuard.authOpen) return;
        const m = (targetMode === "app") ? "app" : "all";
        expose.refreshWindows();
        expose.mode = m;
        expose.scope = (m === "app") ? "all" : expose.defaultScope;
        expose.query = "";
        expose.quickLookWin = null;
        expose.quickLookSlow = false;
        expose.dragWin = null;
        expose.dragTargetWs = -1;
        if (m === "app") {
            const cls = expose.detectActiveAppClass();
            expose.appFilterClass = cls;
            expose.appFilterLabel = expose.appDisplayName(cls);
        } else {
            expose.appFilterClass = "";
            expose.appFilterLabel = "";
        }
        const actIdx = expose.filteredWindows.findIndex(w => w.activated);
        expose.sel = actIdx >= 0 ? actIdx : 0;
        expose.kbSel = false;
        expose.open = true;
        focusSearchTimer.restart();
    }

    function toggle() {
        if (expose.open) expose.close();
        else expose.openMode("all");
    }

    function close() {
        expose.quickLookWin = null;
        expose.dragWin = null;
        expose.dragTargetWs = -1;
        expose.open = false;
    }

    function toggleScope() {
        if (expose.mode === "app") {
            expose.mode = "all";
            expose.appFilterClass = "";
            expose.appFilterLabel = "";
            expose.scope = "workspace";
        } else {
            expose.scope = expose.scope === "all" ? "workspace" : "all";
        }
    }

    function toggleQuickLook(slow) {
        if (expose.quickLookWin) {
            expose.quickLookWin = null;
            return;
        }
        const w = expose.filteredWindows[expose.sel];
        if (!w) return;
        expose.quickLookSlow = !!slow;
        expose.quickLookWin = w;
    }

    function closeQuickLook() {
        expose.quickLookWin = null;
    }

    Timer {
        id: focusSearchTimer
        interval: 30
        onTriggered: if (expose.open) searchInput.forceActiveFocus()
    }

    // ---- Window & Workspace Actions ----
    property var pendingActivate: null
    Timer {
        id: activateTimer
        interval: 60
        onTriggered: {
            const w = expose.pendingActivate;
            expose.pendingActivate = null;
            if (!w) return;
            if (w.minimized) {
                Quickshell.execDetached(["obuntu-window", "restore", w.address]);
                if (w.floating) Hyprland.dispatch("alterzorder top,address:" + w.address);
                return;
            }
            if (w.address) {
                Hyprland.dispatch("focuswindow address:" + w.address);
                if (w.floating) Hyprland.dispatch("alterzorder top,address:" + w.address);
            } else if (w.wayland) {
                w.wayland.activate();
            }
        }
    }

    function activateWindow(w) {
        if (!w) return;
        if (w.stub) {
            const action = w.minimized ? "restore" : "activate";
            expose.stubLog = expose.stubLog.concat([action + " " + w.address + (w.floating ? " top" : "")]);
            expose.stubWindows = expose.stubWindows.map(s => {
                const match = expose.normAddr(s.address || ("0x" + s.title)) === w.address;
                return Object.assign({}, s, {
                    activated: match,
                    minimized: match ? false : !!s.minimized,
                    workspaceId: match && s.minimized ? expose.stubActiveWs : s.workspaceId
                });
            });
            expose.close();
            return;
        }
        expose.pendingActivate = w;
        expose.close();
        activateTimer.restart();
    }

    function closeWindow(w) {
        if (!w) return;
        expose.holdFocusClose();
        if (w.stub) {
            expose.stubLog = expose.stubLog.concat(["close " + w.address]);
            expose.stubWindows = expose.stubWindows.filter(s => expose.normAddr(s.address || ("0x" + s.title)) !== w.address);
            if (expose.quickLookWin && expose.quickLookWin.address === w.address) expose.quickLookWin = null;
            return;
        }
        if (w.address) Hyprland.dispatch("closewindow address:" + w.address);
        else if (w.wayland) w.wayland.close();
        if (expose.quickLookWin && expose.quickLookWin.address === w.address) expose.quickLookWin = null;
        postActionRefresh.restart();
    }

    function moveWindowToWorkspace(w, wsId) {
        if (!w || !wsId || wsId < 1) return;
        expose.holdFocusClose();
        if (w.stub) {
            expose.stubLog = expose.stubLog.concat(["move " + w.address + " -> " + wsId]);
            expose.stubWindows = expose.stubWindows.map(s => {
                if (expose.normAddr(s.address || ("0x" + s.title)) !== w.address) return s;
                return Object.assign({}, s, { workspaceId: wsId, workspaceName: String(wsId), minimized: false });
            });
            return;
        }
        if (w.address) {
            Hyprland.dispatch("movetoworkspacesilent " + wsId + ",address:" + w.address);
        }
        postActionRefresh.restart();
    }

    function switchWorkspace(wsId) {
        if (!wsId || wsId < 1) return;
        if (expose.stubMode) {
            expose.stubActiveWs = wsId;
            expose.stubLog = expose.stubLog.concat(["workspace " + wsId]);
            expose.close();
            return;
        }
        expose.close();
        Hyprland.dispatch("workspace " + wsId);
    }

    Timer {
        id: postActionRefresh
        interval: 120
        onTriggered: if (expose.open) expose.refreshWindows()
    }

    // ---- Drag-and-drop hit-testing ----
    function beginDrag(w, gx, gy) {
        expose.dragWin = w;
        expose.dragX = gx;
        expose.dragY = gy;
        expose.dragTargetWs = expose.workspaceAtPoint(gx, gy);
    }
    function updateDrag(gx, gy) {
        if (!expose.dragWin) return;
        expose.dragX = gx;
        expose.dragY = gy;
        expose.dragTargetWs = expose.workspaceAtPoint(gx, gy);
    }
    function endDrag() {
        const w = expose.dragWin;
        const target = expose.dragTargetWs;
        expose.dragWin = null;
        expose.dragTargetWs = -1;
        if (w && target > 0) expose.moveWindowToWorkspace(w, target);
    }
    function workspaceAtPoint(gx, gy) {
        if (!expose.workspaceStrip || !wsStripRow.visible) return -1;
        for (let i = 0; i < wsStripRow.children.length; i++) {
            const child = wsStripRow.children[i];
            if (!child || child.wsDropId === undefined || !child.visible) continue;
            const p = child.mapToItem(rootContainer, 0, 0);
            if (gx >= p.x && gx <= p.x + child.width && gy >= p.y && gy <= p.y + child.height)
                return child.wsDropId;
        }
        return -1;
    }

    // ---- Keyboard Navigation ----
    function moveSelection(nextIdx) {
        const n = expose.filteredWindows.length;
        if (!n) return;
        expose.kbSel = true;
        expose.sel = Math.max(0, Math.min(n - 1, nextIdx));
        winGrid.positionViewAtIndex(expose.sel, GridView.Contain);
    }

    function handleKey(ev) {
        const k = ev.key;
        const shift = !!(ev.modifiers & Qt.ShiftModifier);
        const ctrl = !!(ev.modifiers & Qt.ControlModifier);
        const alt = !!(ev.modifiers & Qt.AltModifier);

        if (k === Qt.Key_Escape) {
            if (expose.quickLookWin) expose.closeQuickLook();
            else if (expose.query.length > 0) expose.query = "";
            else expose.close();
            ev.accepted = true;
            return true;
        }

        if (k === Qt.Key_Return || k === Qt.Key_Enter) {
            const target = expose.quickLookWin || expose.filteredWindows[expose.sel];
            if (target) expose.activateWindow(target);
            ev.accepted = true;
            return true;
        }

        if (k === Qt.Key_Space && (expose.quickLookWin || expose.query.length === 0)) {
            expose.toggleQuickLook(shift);
            ev.accepted = true;
            return true;
        }

        if (k === Qt.Key_Q && shift && !ctrl && !alt) {
            const target = expose.quickLookWin || expose.filteredWindows[expose.sel];
            if (target) expose.closeWindow(target);
            ev.accepted = true;
            return true;
        }

        if (k === Qt.Key_Tab || k === Qt.Key_Backtab) {
            if (!expose.quickLookWin) expose.toggleScope();
            ev.accepted = true;
            return true;
        }

        if (expose.quickLookWin) {
            ev.accepted = true;
            return true;
        }

        if (k === Qt.Key_Left) { expose.moveSelection(expose.sel - 1); ev.accepted = true; return true; }
        if (k === Qt.Key_Right) { expose.moveSelection(expose.sel + 1); ev.accepted = true; return true; }
        if (k === Qt.Key_Up) { expose.moveSelection(expose.sel - expose.cols >= 0 ? expose.sel - expose.cols : expose.sel); ev.accepted = true; return true; }
        if (k === Qt.Key_Down) { expose.moveSelection(expose.sel + expose.cols < expose.filteredWindows.length ? expose.sel + expose.cols : expose.sel); ev.accepted = true; return true; }
        if (k === Qt.Key_Home && expose.query.length === 0) { expose.moveSelection(0); ev.accepted = true; return true; }
        if (k === Qt.Key_End && expose.query.length === 0) { expose.moveSelection(expose.filteredWindows.length - 1); ev.accepted = true; return true; }

        // Number keys 1-9, 0 switch workspaces when search is empty
        if (expose.query.length === 0 && !ctrl && !alt && !shift && k >= Qt.Key_0 && k <= Qt.Key_9) {
            const wsId = (k === Qt.Key_0) ? 10 : (k - Qt.Key_0);
            expose.switchWorkspace(wsId);
            ev.accepted = true;
            return true;
        }

        return false;
    }

    // ---- Status & Test Helpers ----
    function statusJson() {
        return JSON.stringify({
            active: expose.open,
            mode: expose.open ? expose.mode : "closed",
            scope: expose.scope,
            query: expose.query,
            sel: expose.sel,
            quickLook: expose.quickLookWin ? expose.quickLookWin.address : "",
            quickLookSlow: expose.quickLookSlow,
            appFilter: expose.appFilterClass,
            livePreviews: expose.livePreviews,
            workspaceStrip: expose.workspaceStrip,
            showCloseButton: expose.showCloseButton,
            windowCount: expose.filteredWindows.length,
            windows: expose.filteredWindows.map(w => ({
                address: w.address,
                title: w.title,
                appClass: w.appClass,
                workspaceId: w.workspaceId,
                minimized: w.minimized,
                sensitive: w.sensitive
            })),
            workspaces: expose.workspaceTiles.map(t => t.id),
            nextEmptyWs: expose.nextEmptyWorkspaceId,
            stubLog: expose.stubLog
        });
    }

    function stubSet(jsonStr) {
        const spec = JSON.parse(jsonStr);
        expose.stubMode = true;
        expose.stubLog = [];
        expose.stubWindows = spec.windows || [];
        expose.stubWorkspaces = spec.workspaces || [];
        expose.stubActiveWs = spec.activeWorkspace || 1;
        expose.stubActiveClass = spec.activeClass || "";
        expose.refreshRev += 1;
    }

    function fakeKey(name) {
        const shift = name.indexOf("Shift+") === 0;
        const base = shift ? name.slice(6) : name;
        const map = {
            Left: Qt.Key_Left, Right: Qt.Key_Right, Up: Qt.Key_Up, Down: Qt.Key_Down,
            Enter: Qt.Key_Return, Esc: Qt.Key_Escape, Space: Qt.Key_Space, Tab: Qt.Key_Tab,
            Home: Qt.Key_Home, End: Qt.Key_End, Q: Qt.Key_Q,
            "0": Qt.Key_0, "1": Qt.Key_1, "2": Qt.Key_2, "3": Qt.Key_3, "4": Qt.Key_4,
            "5": Qt.Key_5, "6": Qt.Key_6, "7": Qt.Key_7, "8": Qt.Key_8, "9": Qt.Key_9
        };
        const ev = { key: map[base] || 0, modifiers: shift ? Qt.ShiftModifier : 0, isAutoRepeat: false, accepted: false };
        return expose.handleKey(ev);
    }

    function dropWindow(addr, wsId) {
        const norm = expose.normAddr(addr);
        const w = expose.allWindows.find(x => x.address === norm);
        if (!w) return false;
        expose.moveWindowToWorkspace(w, wsId);
        return true;
    }

    // ---- UI ----
    Item {
        id: rootContainer
        anchors.fill: parent
        opacity: expose.open ? 1 : 0
        Behavior on opacity { NumberAnimation { duration: Theme.fast; easing.type: Theme.easing } }

        // Full-screen dimmed backdrop; clicking empty space dismisses Exposé cleanly (no click-through)
        Rectangle {
            anchors.fill: parent
            color: Theme.alpha(expose.theme.bg, Theme.isGlass ? 0.55 : Theme.dark ? 0.80 : 0.72)
        }
        Rectangle {
            anchors.fill: parent
            color: Theme.scrim
        }
        MouseArea {
            anchors.fill: parent
            acceptedButtons: Qt.AllButtons
            onClicked: {
                if (expose.quickLookWin) expose.closeQuickLook();
                else expose.close();
            }
        }

        ColumnLayout {
            anchors.fill: parent
            anchors.leftMargin: Theme.space5
            anchors.rightMargin: Theme.space5
            anchors.topMargin: Theme.space4
            anchors.bottomMargin: Theme.space4
            spacing: Theme.space3

            // ---- Top Workspace Strip ----
            Item {
                id: wsStripBox
                Layout.fillWidth: true
                Layout.preferredHeight: expose.workspaceStrip ? 56 : 0
                visible: expose.workspaceStrip

                Row {
                    id: wsStripRow
                    anchors.centerIn: parent
                    spacing: Theme.space2

                    Repeater {
                        model: expose.workspaceTiles
                        delegate: Rectangle {
                            id: wsTile
                            required property var modelData
                            readonly property int wsDropId: modelData.id
                            readonly property bool dropHover: expose.dragWin !== null && expose.dragTargetWs === modelData.id
                            width: 112
                            height: 48
                            radius: Theme.radiusMd
                            color: dropHover ? Theme.alpha(expose.theme.accent, Theme.pressAlpha)
                                 : modelData.active ? Theme.alpha(expose.theme.accent, Theme.activeAlpha)
                                 : (wsMa.containsMouse ? Theme.alpha(expose.theme.fg, Theme.hoverAlpha) : expose.theme.surface)
                            border.width: (dropHover || modelData.active) ? Theme.focusWidth : 1
                            border.color: dropHover ? expose.theme.accent2
                                        : (modelData.active ? expose.theme.accent : expose.theme.border)
                            scale: dropHover ? 1.05 : 1.0
                            Behavior on scale { NumberAnimation { duration: Theme.fast; easing.type: Theme.easing } }

                            Accessible.role: Accessible.Button
                            Accessible.name: "Workspace " + modelData.id + (modelData.active ? ", active" : "") + ", " + modelData.count + " windows"
                            Accessible.onPressAction: expose.switchWorkspace(modelData.id)

                            ColumnLayout {
                                anchors.fill: parent
                                anchors.margins: Theme.space2
                                spacing: 2
                                RowLayout {
                                    Layout.fillWidth: true
                                    Text {
                                        text: "WS " + wsTile.modelData.id
                                        color: wsTile.modelData.active ? expose.theme.fg : expose.theme.muted
                                        font.family: Theme.font
                                        font.pixelSize: Theme.textMd
                                        font.weight: wsTile.modelData.active ? Font.DemiBold : Font.Medium
                                    }
                                    Item { Layout.fillWidth: true }
                                    Rectangle {
                                        visible: wsTile.modelData.count > 0
                                        implicitWidth: Math.max(18, wsCnt.implicitWidth + 8)
                                        implicitHeight: 16
                                        radius: Theme.radiusXs
                                        color: wsTile.modelData.active ? expose.theme.accent : expose.theme.border
                                        Text {
                                            id: wsCnt
                                            anchors.centerIn: parent
                                            text: String(wsTile.modelData.count)
                                            color: wsTile.modelData.active ? Theme.onAccent : expose.theme.fg
                                            font.family: Theme.mono
                                            font.pixelSize: Theme.textXs
                                        }
                                    }
                                }
                                // Subtle mini-dots showing window presence
                                Row {
                                    spacing: 3
                                    Repeater {
                                        model: Math.min(wsTile.modelData.count, 8)
                                        delegate: Rectangle {
                                            width: 6; height: 3; radius: 1
                                            color: wsTile.modelData.active ? expose.theme.accent : expose.theme.muted
                                            opacity: 0.85
                                        }
                                    }
                                }
                            }

                            MouseArea {
                                id: wsMa
                                anchors.fill: parent
                                hoverEnabled: true
                                cursorShape: Qt.PointingHandCursor
                                onClicked: expose.switchWorkspace(wsTile.modelData.id)
                            }
                        }
                    }

                    // "+" tile: create / jump to next empty workspace (also a valid drag-and-drop target)
                    Rectangle {
                        id: addWsTile
                        readonly property int wsDropId: expose.nextEmptyWorkspaceId
                        readonly property bool dropHover: expose.dragWin !== null && expose.dragTargetWs === expose.nextEmptyWorkspaceId
                        width: 56
                        height: 48
                        radius: Theme.radiusMd
                        color: dropHover ? Theme.alpha(expose.theme.accent2, Theme.pressAlpha)
                             : (addWsMa.containsMouse ? Theme.alpha(expose.theme.fg, Theme.hoverAlpha) : expose.theme.surface)
                        border.width: dropHover ? Theme.focusWidth : 1
                        border.color: dropHover ? expose.theme.accent2 : expose.theme.border
                        scale: dropHover ? 1.06 : 1.0
                        Behavior on scale { NumberAnimation { duration: Theme.fast; easing.type: Theme.easing } }

                        Accessible.role: Accessible.Button
                        Accessible.name: "New workspace " + expose.nextEmptyWorkspaceId
                        Accessible.onPressAction: expose.switchWorkspace(expose.nextEmptyWorkspaceId)

                        Text {
                            anchors.centerIn: parent
                            text: "+"
                            color: addWsTile.dropHover ? expose.theme.accent2 : expose.theme.fg
                            font.family: Theme.mono
                            font.pixelSize: Theme.textXl
                            font.weight: Font.Medium
                        }
                        MouseArea {
                            id: addWsMa
                            anchors.fill: parent
                            hoverEnabled: true
                            cursorShape: Qt.PointingHandCursor
                            onClicked: expose.switchWorkspace(expose.nextEmptyWorkspaceId)
                        }
                    }
                }
            }

            // ---- Top Search & Scope Header ----
            Item {
                Layout.fillWidth: true
                Layout.preferredHeight: 44

                RowLayout {
                    anchors.centerIn: parent
                    width: Math.min(760, parent.width)
                    height: 40
                    spacing: Theme.space2

                    // App Windows mode badge
                    Rectangle {
                        visible: expose.mode === "app"
                        implicitWidth: appBadgeText.implicitWidth + Theme.space4
                        implicitHeight: 34
                        radius: Theme.radiusMd
                        color: Theme.alpha(expose.theme.accent, Theme.activeAlpha)
                        border.width: 1
                        border.color: expose.theme.accent
                        Text {
                            id: appBadgeText
                            anchors.centerIn: parent
                            text: "App windows: " + (expose.appFilterLabel || "Active app")
                            color: expose.theme.fg
                            font.family: Theme.font
                            font.pixelSize: Theme.textMd
                            font.weight: Font.DemiBold
                        }
                    }

                    // Search box
                    Rectangle {
                        Layout.fillWidth: true
                        Layout.preferredHeight: 38
                        radius: Theme.radiusMd
                        color: expose.theme.surface
                        border.width: 1
                        border.color: searchInput.activeFocus ? expose.theme.accent : expose.theme.border

                        // Absorb clicks inside the search bar so they don't dismiss Exposé
                        MouseArea { anchors.fill: parent; onClicked: searchInput.forceActiveFocus() }

                        RowLayout {
                            anchors.fill: parent
                            anchors.leftMargin: Theme.space3
                            anchors.rightMargin: Theme.space3
                            spacing: Theme.space2

                            Text {
                                text: "󰍉"
                                color: expose.theme.muted
                                font.family: Theme.mono
                                font.pixelSize: Theme.icon
                            }
                            Item {
                                Layout.fillWidth: true
                                Layout.fillHeight: true
                                TextInput {
                                    id: searchInput
                                    anchors.fill: parent
                                    verticalAlignment: TextInput.AlignVCenter
                                    text: expose.query
                                    onTextChanged: expose.query = text
                                    color: expose.theme.fg
                                    selectionColor: expose.theme.accent
                                    font.family: Theme.font
                                    font.pixelSize: Theme.text
                                    focus: expose.open
                                    clip: true
                                    Accessible.role: Accessible.EditableText
                                    Accessible.name: "Filter open windows"
                                    Accessible.description: "Type to filter windows, arrows move, Enter focuses, Space Quick Looks, Tab toggles scope, Escape closes"
                                    Keys.onPressed: ev => { expose.handleKey(ev); }
                                }
                                Text {
                                    anchors.verticalCenter: parent.verticalCenter
                                    visible: expose.query.length === 0
                                    text: "Type to filter windows…"
                                    color: expose.theme.muted
                                    font.family: Theme.font
                                    font.pixelSize: Theme.text
                                }
                            }
                            Text {
                                text: expose.filteredWindows.length + (expose.filteredWindows.length === 1 ? " window" : " windows")
                                color: expose.theme.muted
                                font.family: Theme.font
                                font.pixelSize: Theme.textSm
                            }
                        }
                    }

                    // Scope pill (All windows / Current workspace)
                    Rectangle {
                        implicitWidth: scopeLabel.implicitWidth + Theme.space4
                        implicitHeight: 34
                        radius: Theme.radiusMd
                        color: scopeMa.containsMouse
                             ? Theme.alpha(expose.theme.accent, Theme.activeAlpha)
                             : expose.theme.surface
                        border.width: 1
                        border.color: expose.scope === "workspace" ? expose.theme.accent : expose.theme.border
                        Accessible.role: Accessible.Button
                        Accessible.name: expose.scope === "all" ? "Scope: All windows" : "Scope: Current workspace"
                        Accessible.onPressAction: expose.toggleScope()

                        Text {
                            id: scopeLabel
                            anchors.centerIn: parent
                            text: expose.scope === "all" ? "All windows" : ("Workspace " + expose.currentWsId())
                            color: expose.scope === "workspace" ? expose.theme.fg : expose.theme.muted
                            font.family: Theme.font
                            font.pixelSize: Theme.textMd
                            font.weight: Font.DemiBold
                        }
                        MouseArea {
                            id: scopeMa
                            anchors.fill: parent
                            hoverEnabled: true
                            cursorShape: Qt.PointingHandCursor
                            onClicked: expose.toggleScope()
                        }
                    }
                }
            }

            // ---- Responsive Grid of Window Preview Cards ----
            Item {
                id: gridHost
                Layout.fillWidth: true
                Layout.fillHeight: true

                readonly property real maxGridW: expose.cols === 1 ? Math.min(680, width) : width
                readonly property real cellW: Math.floor(maxGridW / expose.cols)
                readonly property real cellH: Math.min(Math.floor(height / Math.max(1, Math.ceil(expose.filteredWindows.length / expose.cols))),
                                                       Math.round(cellW * 0.68))

                GridView {
                    id: winGrid
                    width: gridHost.maxGridW
                    height: Math.min(gridHost.height, Math.max(gridHost.cellH, Math.ceil(expose.filteredWindows.length / expose.cols) * gridHost.cellH))
                    anchors.centerIn: parent
                    clip: true
                    boundsBehavior: Flickable.StopAtBounds
                    interactive: expose.dragWin === null && expose.quickLookWin === null
                    cellWidth: gridHost.cellW
                    cellHeight: Math.max(176, gridHost.cellH)
                    model: expose.filteredWindows
                    currentIndex: expose.sel
                    highlightFollowsCurrentItem: false
                    Accessible.role: Accessible.List
                    Accessible.name: "Open windows"

                    delegate: Item {
                        id: cardItem
                        required property var modelData
                        required property int index
                        readonly property var win: modelData
                        readonly property bool selected: index === expose.sel
                        readonly property bool hovered: cardHover.hovered
                        readonly property bool activeHighlight: selected || hovered
                        readonly property bool beingDragged: expose.dragWin && expose.dragWin.address === win.address
                        readonly property bool hasShot: shotLoader.item ? shotLoader.item.hasContent : false

                        width: winGrid.cellWidth
                        height: winGrid.cellHeight
                        opacity: beingDragged ? 0.35 : (win.minimized ? 0.78 : 1.0)

                        Accessible.role: Accessible.ListItem
                        Accessible.name: win.title + " (" + win.appName + ")" + (win.minimized ? ", minimized" : (", workspace " + win.workspaceId)) + (win.sensitive ? ", protected preview" : "")
                        Accessible.selected: selected
                        Accessible.onPressAction: expose.activateWindow(win)

                        HoverHandler {
                            id: cardHover
                            onHoveredChanged: {
                                if (hovered && !expose.dragWin && !expose.quickLookWin) {
                                    expose.kbSel = false;
                                    expose.sel = cardItem.index;
                                }
                            }
                        }

                        Rectangle {
                            id: cardFrame
                            anchors.fill: parent
                            anchors.margins: Theme.space2
                            radius: Theme.radius
                            color: expose.theme.surface
                            border.width: cardItem.selected ? Theme.focusWidth : 1
                            border.color: cardItem.selected ? Theme.focusRing
                                        : (cardItem.hovered ? expose.theme.accent : expose.theme.border)
                            scale: cardItem.hovered && !cardItem.beingDragged ? 1.015 : 1.0
                            Behavior on scale { NumberAnimation { duration: Theme.fast; easing.type: Theme.easing } }

                            ColumnLayout {
                                anchors.fill: parent
                                anchors.margins: Theme.space2
                                spacing: Theme.space2

                                // Live thumbnail / styled fallback
                                Item {
                                    id: previewBox
                                    Layout.fillWidth: true
                                    Layout.fillHeight: true
                                    clip: true

                                    Rectangle {
                                        anchors.fill: parent
                                        radius: Theme.radiusSm
                                        color: expose.theme.bg
                                        border.width: 1
                                        border.color: expose.theme.border
                                    }

                                    // Fallback styled icon + app name (shown when livePreviews=false or capture unavailable)
                                    Column {
                                        anchors.centerIn: parent
                                        spacing: Theme.space2
                                        visible: !cardItem.hasShot
                                        Image {
                                            id: fallbackIcon
                                            anchors.horizontalCenter: parent.horizontalCenter
                                            width: 44; height: 44
                                            source: cardItem.win.icon || ""
                                            sourceSize.width: 88; sourceSize.height: 88
                                            fillMode: Image.PreserveAspectFit
                                            asynchronous: true
                                            visible: status === Image.Ready
                                        }
                                        Rectangle {
                                            anchors.horizontalCenter: parent.horizontalCenter
                                            visible: !fallbackIcon.visible
                                            width: 44; height: 44
                                            radius: Theme.radiusMd
                                            color: Theme.alpha(expose.theme.accent, Theme.selectedAlpha)
                                            border.width: 1
                                            border.color: expose.theme.border
                                            Text {
                                                anchors.centerIn: parent
                                                text: (cardItem.win.appName || "?").charAt(0).toUpperCase()
                                                color: expose.theme.fg
                                                font.family: Theme.mono
                                                font.pixelSize: Theme.textXl
                                                font.weight: Font.DemiBold
                                            }
                                        }
                                        Text {
                                            anchors.horizontalCenter: parent.horizontalCenter
                                            text: cardItem.win.appName
                                            color: expose.theme.muted
                                            font.family: Theme.font
                                            font.pixelSize: Theme.textSm
                                            elide: Text.ElideRight
                                            width: Math.min(implicitWidth, previewBox.width - Theme.space4)
                                            horizontalAlignment: Text.AlignHCenter
                                        }
                                    }

                                    // Live ScreencopyView capture (active only when open + livePreviews + real Wayland window)
                                    Loader {
                                        id: shotLoader
                                        anchors.fill: parent
                                        anchors.margins: 2
                                        active: expose.open && expose.livePreviews && !cardItem.win.stub && !!cardItem.win.wayland
                                        sourceComponent: ScreencopyView {
                                            id: shot
                                            readonly property real fit: (implicitWidth > 0 && implicitHeight > 0)
                                                ? Math.min(previewBox.width / implicitWidth, previewBox.height / implicitHeight) : 0
                                            x: (previewBox.width - width) / 2
                                            y: (previewBox.height - height) / 2
                                            width: implicitWidth * fit
                                            height: implicitHeight * fit
                                            visible: hasContent
                                            live: !hasContent && !cardItem.win.minimized
                                            captureSource: cardItem.win.wayland
                                            // CE+ Privacy Blur: downscale to 10x6 texture so secrets are completely unreadable
                                            layer.enabled: cardItem.win.sensitive
                                            layer.smooth: true
                                            layer.textureSize: Qt.size(10, 6)
                                            opacity: cardItem.win.sensitive ? 0.55 : 1.0
                                            Timer {
                                                interval: 500
                                                repeat: true
                                                running: shot.hasContent && !cardItem.win.minimized && expose.quickLookWin === null
                                                onTriggered: shot.captureFrame()
                                            }
                                        }
                                    }

                                    // CE+ Privacy Shield badge overlay on sensitive windows
                                    Rectangle {
                                        visible: cardItem.win.sensitive
                                        anchors.centerIn: parent
                                        implicitWidth: shieldRow.implicitWidth + Theme.space3
                                        implicitHeight: 26
                                        radius: Theme.radiusSm
                                        color: Theme.alpha(expose.theme.bg, 0.88)
                                        border.width: 1
                                        border.color: expose.theme.yellow
                                        Row {
                                            id: shieldRow
                                            anchors.centerIn: parent
                                            spacing: Theme.space1
                                            Text { text: "󰒃"; color: Theme.yellowText; font.family: Theme.mono; font.pixelSize: Theme.iconSm }
                                            Text { text: "Protected preview"; color: expose.theme.fg; font.family: Theme.font; font.pixelSize: Theme.textSm; font.weight: Font.DemiBold }
                                        }
                                    }

                                    // Workspace / Minimized badge (top-left of preview)
                                    Rectangle {
                                        anchors.left: parent.left
                                        anchors.top: parent.top
                                        anchors.margins: Theme.space2
                                        implicitWidth: wsBadgeText.implicitWidth + Theme.space2
                                        implicitHeight: 20
                                        radius: Theme.radiusXs
                                        color: cardItem.win.minimized
                                             ? Theme.alpha(expose.theme.yellow, Theme.activeAlpha)
                                             : Theme.alpha(expose.theme.bg, 0.84)
                                        border.width: 1
                                        border.color: cardItem.win.minimized ? expose.theme.yellow : expose.theme.border
                                        Text {
                                            id: wsBadgeText
                                            anchors.centerIn: parent
                                            text: cardItem.win.minimized ? "Minimized" : ("WS " + cardItem.win.workspaceId)
                                            color: cardItem.win.minimized ? Theme.yellowText : expose.theme.fg
                                            font.family: Theme.mono
                                            font.pixelSize: Theme.textXs
                                            font.weight: Font.DemiBold
                                        }
                                    }
                                }

                                // Card title footer
                                RowLayout {
                                    Layout.fillWidth: true
                                    Layout.preferredHeight: 22
                                    spacing: Theme.space2

                                    Image {
                                        width: 16; height: 16
                                        source: cardItem.win.icon || ""
                                        sourceSize.width: 32; sourceSize.height: 32
                                        fillMode: Image.PreserveAspectFit
                                        asynchronous: true
                                        visible: status === Image.Ready
                                    }
                                    Rectangle {
                                        visible: cardItem.win.activated
                                        width: 6; height: 6; radius: 3
                                        color: expose.theme.accent
                                    }
                                    Text {
                                        Layout.fillWidth: true
                                        text: cardItem.win.title
                                        color: cardItem.activeHighlight ? expose.theme.fg : expose.theme.muted
                                        font.family: Theme.font
                                        font.pixelSize: Theme.textMd
                                        font.weight: cardItem.selected ? Font.DemiBold : Font.Normal
                                        elide: Text.ElideRight
                                    }
                                }
                            }

                            // Click, Middle-Click Close, and Drag-to-Workspace pointer handler
                            MouseArea {
                                id: cardMa
                                anchors.fill: parent
                                acceptedButtons: Qt.LeftButton | Qt.MiddleButton
                                cursorShape: expose.dragWin ? Qt.ClosedHandCursor : Qt.PointingHandCursor
                                property real pressX: 0
                                property real pressY: 0
                                property bool dragging: false

                                onPressed: m => {
                                    if (m.button === Qt.MiddleButton) {
                                        expose.closeWindow(cardItem.win);
                                        m.accepted = true;
                                        return;
                                    }
                                    pressX = m.x;
                                    pressY = m.y;
                                    dragging = false;
                                }
                                onPositionChanged: m => {
                                    if (!(m.buttons & Qt.LeftButton)) return;
                                    if (!dragging && (Math.abs(m.x - pressX) > 10 || Math.abs(m.y - pressY) > 10)) {
                                        dragging = true;
                                        const pt = cardMa.mapToItem(rootContainer, m.x, m.y);
                                        expose.beginDrag(cardItem.win, pt.x, pt.y);
                                    } else if (dragging) {
                                        const pt = cardMa.mapToItem(rootContainer, m.x, m.y);
                                        expose.updateDrag(pt.x, pt.y);
                                    }
                                }
                                onReleased: m => {
                                    if (m.button === Qt.MiddleButton) return;
                                    if (dragging) {
                                        dragging = false;
                                        expose.endDrag();
                                    } else {
                                        expose.activateWindow(cardItem.win);
                                    }
                                }
                                onCanceled: {
                                    if (dragging) {
                                        dragging = false;
                                        expose.dragWin = null;
                                        expose.dragTargetWs = -1;
                                    }
                                }
                            }

                            // Optional ✕ close button (top-right)
                            Rectangle {
                                id: closeBtn
                                visible: expose.showCloseButton && (cardItem.hovered || cardItem.selected) && !cardItem.beingDragged
                                anchors.right: parent.right
                                anchors.top: parent.top
                                anchors.margins: Theme.space2
                                width: 24; height: 24
                                radius: Theme.radiusSm
                                color: closeMa.containsMouse ? expose.theme.red : Theme.alpha(expose.theme.bg, 0.88)
                                border.width: 1
                                border.color: closeMa.containsMouse ? expose.theme.red : expose.theme.border
                                Accessible.role: Accessible.Button
                                Accessible.name: "Close " + cardItem.win.title
                                Accessible.onPressAction: expose.closeWindow(cardItem.win)

                                Text {
                                    anchors.centerIn: parent
                                    text: "✕"
                                    color: closeMa.containsMouse ? Theme.onRed : expose.theme.fg
                                    font.family: Theme.mono
                                    font.pixelSize: Theme.textSm
                                }
                                MouseArea {
                                    id: closeMa
                                    anchors.fill: parent
                                    hoverEnabled: true
                                    cursorShape: Qt.PointingHandCursor
                                    onClicked: expose.closeWindow(cardItem.win)
                                }
                            }
                        }
                    }
                }

                // Empty state
                Column {
                    anchors.centerIn: parent
                    spacing: Theme.space2
                    visible: expose.filteredWindows.length === 0
                    Text {
                        anchors.horizontalCenter: parent.horizontalCenter
                        text: expose.query ? ("No window matches “" + expose.query + "”")
                            : (expose.scope === "workspace" ? ("No windows on Workspace " + expose.currentWsId()) : "No open windows")
                        color: expose.theme.fg
                        font.family: Theme.font
                        font.pixelSize: Theme.textLg
                        font.weight: Font.Medium
                    }
                    Text {
                        anchors.horizontalCenter: parent.horizontalCenter
                        visible: expose.scope === "workspace" && !expose.query
                        text: "Press Tab to show windows from all workspaces"
                        color: expose.theme.muted
                        font.family: Theme.font
                        font.pixelSize: Theme.textMd
                    }
                }
            }

            // ---- Bottom Keybinding Hint Strip ----
            Row {
                Layout.alignment: Qt.AlignHCenter
                spacing: Theme.space4
                Repeater {
                    model: [
                        ["←↑↓→", "select"],
                        ["↵", "focus"],
                        ["Space", "Quick Look"],
                        ["Tab", "scope"],
                        ["Shift+Q", "close"],
                        ["1–9", "workspace"],
                        ["Esc", "dismiss"]
                    ]
                    delegate: Row {
                        required property var modelData
                        spacing: Theme.space1
                        Rectangle {
                            width: Math.max(20, keyHintT.implicitWidth + Theme.space2)
                            height: 20
                            radius: Theme.radiusXs
                            color: expose.theme.surface
                            border.width: 1
                            border.color: expose.theme.border
                            Text {
                                id: keyHintT
                                anchors.centerIn: parent
                                text: modelData[0]
                                color: expose.theme.fg
                                font.family: Theme.mono
                                font.pixelSize: Theme.textXs
                            }
                        }
                        Text {
                            anchors.verticalCenter: parent.verticalCenter
                            text: modelData[1]
                            color: expose.theme.muted
                            font.family: Theme.font
                            font.pixelSize: Theme.textSm
                        }
                    }
                }
            }
        }

        // ---- Quick Look Modal (~75% viewport preview) ----
        Item {
            id: quickLookLayer
            anchors.fill: parent
            z: 60
            visible: expose.quickLookWin !== null

            Rectangle {
                anchors.fill: parent
                color: Theme.alpha(expose.theme.bg, 0.72)
                MouseArea {
                    anchors.fill: parent
                    onClicked: expose.closeQuickLook()
                }
            }

            Rectangle {
                id: qlCard
                readonly property var win: expose.quickLookWin
                width: Math.round(rootContainer.width * 0.75)
                height: Math.round(rootContainer.height * 0.75)
                anchors.centerIn: parent
                radius: Theme.radiusLg
                color: expose.theme.surface
                border.width: Theme.focusWidth
                border.color: expose.theme.accent
                scale: quickLookLayer.visible ? 1.0 : 0.88
                opacity: quickLookLayer.visible ? 1.0 : 0.0
                Behavior on scale {
                    NumberAnimation {
                        duration: Theme.reduceMotion ? 0 : (expose.quickLookSlow ? 480 : Theme.normal)
                        easing.type: Theme.easing
                    }
                }
                Behavior on opacity {
                    NumberAnimation {
                        duration: Theme.reduceMotion ? 0 : (expose.quickLookSlow ? 420 : Theme.fast)
                        easing.type: Theme.easing
                    }
                }

                MouseArea { anchors.fill: parent; onClicked: if (qlCard.win) expose.activateWindow(qlCard.win) }

                ColumnLayout {
                    anchors.fill: parent
                    anchors.margins: Theme.space3
                    spacing: Theme.space2

                    RowLayout {
                        Layout.fillWidth: true
                        spacing: Theme.space2
                        Image {
                            width: 20; height: 20
                            source: qlCard.win ? (qlCard.win.icon || "") : ""
                            sourceSize.width: 40; sourceSize.height: 40
                            fillMode: Image.PreserveAspectFit
                            visible: status === Image.Ready
                        }
                        Text {
                            Layout.fillWidth: true
                            text: qlCard.win ? qlCard.win.title : ""
                            color: expose.theme.fg
                            font.family: Theme.font
                            font.pixelSize: Theme.textLg
                            font.weight: Font.DemiBold
                            elide: Text.ElideRight
                        }
                        Rectangle {
                            implicitWidth: qlWsText.implicitWidth + Theme.space3
                            implicitHeight: Theme.chipH
                            radius: Theme.radiusXs
                            color: expose.theme.bg
                            border.width: 1
                            border.color: expose.theme.border
                            Text {
                                id: qlWsText
                                anchors.centerIn: parent
                                text: qlCard.win ? (qlCard.win.minimized ? "Minimized" : ("WS " + qlCard.win.workspaceId)) : ""
                                color: expose.theme.muted
                                font.family: Theme.mono
                                font.pixelSize: Theme.textSm
                            }
                        }
                    }

                    Item {
                        id: qlPreviewBox
                        Layout.fillWidth: true
                        Layout.fillHeight: true
                        clip: true

                        Rectangle {
                            anchors.fill: parent
                            radius: Theme.radiusMd
                            color: expose.theme.bg
                            border.width: 1
                            border.color: expose.theme.border
                        }

                        Column {
                            anchors.centerIn: parent
                            spacing: Theme.space2
                            visible: !(qlShotLoader.item && qlShotLoader.item.hasContent)
                            Image {
                                anchors.horizontalCenter: parent.horizontalCenter
                                width: 64; height: 64
                                source: qlCard.win ? (qlCard.win.icon || "") : ""
                                sourceSize.width: 128; sourceSize.height: 128
                                fillMode: Image.PreserveAspectFit
                                visible: status === Image.Ready
                            }
                            Text {
                                anchors.horizontalCenter: parent.horizontalCenter
                                text: qlCard.win ? qlCard.win.appName : ""
                                color: expose.theme.muted
                                font.family: Theme.font
                                font.pixelSize: Theme.textLg
                            }
                        }

                        Loader {
                            id: qlShotLoader
                            anchors.fill: parent
                            anchors.margins: Theme.space1
                            active: expose.open && expose.livePreviews && !!qlCard.win && !qlCard.win.stub && !!qlCard.win.wayland
                            sourceComponent: ScreencopyView {
                                id: qlShot
                                readonly property real fit: (implicitWidth > 0 && implicitHeight > 0)
                                    ? Math.min(qlPreviewBox.width / implicitWidth, qlPreviewBox.height / implicitHeight) : 0
                                x: (qlPreviewBox.width - width) / 2
                                y: (qlPreviewBox.height - height) / 2
                                width: implicitWidth * fit
                                height: implicitHeight * fit
                                visible: hasContent
                                live: !!(qlCard.win && !qlCard.win.minimized)
                                captureSource: qlCard.win ? qlCard.win.wayland : null
                                layer.enabled: !!(qlCard.win && qlCard.win.sensitive)
                                layer.smooth: true
                                layer.textureSize: Qt.size(10, 6)
                                opacity: (qlCard.win && qlCard.win.sensitive) ? 0.55 : 1.0
                            }
                        }

                        Rectangle {
                            visible: !!(qlCard.win && qlCard.win.sensitive)
                            anchors.centerIn: parent
                            implicitWidth: qlShieldRow.implicitWidth + Theme.space4
                            implicitHeight: 32
                            radius: Theme.radiusMd
                            color: Theme.alpha(expose.theme.bg, 0.90)
                            border.width: 1
                            border.color: expose.theme.yellow
                            Row {
                                id: qlShieldRow
                                anchors.centerIn: parent
                                spacing: Theme.space2
                                Text { text: "󰒃"; color: Theme.yellowText; font.family: Theme.mono; font.pixelSize: Theme.icon }
                                Text { text: "Protected preview (CE+ privacy shield)"; color: expose.theme.fg; font.family: Theme.font; font.pixelSize: Theme.text; font.weight: Font.DemiBold }
                            }
                        }
                    }

                    Row {
                        Layout.alignment: Qt.AlignHCenter
                        spacing: Theme.space4
                        Text { text: "↵ Focus window"; color: expose.theme.muted; font.family: Theme.font; font.pixelSize: Theme.textSm }
                        Text { text: "Space / Esc Back"; color: expose.theme.muted; font.family: Theme.font; font.pixelSize: Theme.textSm }
                        Text { text: "Shift+Q Close window"; color: expose.theme.muted; font.family: Theme.font; font.pixelSize: Theme.textSm }
                    }
                }
            }
        }

        // ---- Drag Ghost Pill (follows pointer when dragging card -> workspace tile) ----
        Rectangle {
            visible: expose.dragWin !== null
            z: 90
            x: Math.max(Theme.space2, Math.min(rootContainer.width - width - Theme.space2, expose.dragX - width / 2))
            y: Math.max(Theme.space2, Math.min(rootContainer.height - height - Theme.space2, expose.dragY - height / 2))
            implicitWidth: Math.min(240, dragRow.implicitWidth + Theme.space4)
            implicitHeight: 38
            radius: Theme.radiusMd
            color: expose.theme.surface
            opacity: 0.94
            border.width: Theme.focusWidth
            border.color: expose.dragTargetWs > 0 ? expose.theme.accent2 : expose.theme.accent

            RowLayout {
                id: dragRow
                anchors.centerIn: parent
                spacing: Theme.space2
                Text {
                    text: expose.dragTargetWs > 0 ? ("→ WS " + expose.dragTargetWs) : "Drag to workspace"
                    color: expose.dragTargetWs > 0 ? Theme.greenText : expose.theme.accent
                    font.family: Theme.mono
                    font.pixelSize: Theme.textSm
                    font.weight: Font.DemiBold
                }
                Text {
                    text: expose.dragWin ? expose.dragWin.title : ""
                    color: expose.theme.fg
                    font.family: Theme.font
                    font.pixelSize: Theme.textSm
                    elide: Text.ElideRight
                    Layout.maximumWidth: 120
                }
            }
        }
    }
}
