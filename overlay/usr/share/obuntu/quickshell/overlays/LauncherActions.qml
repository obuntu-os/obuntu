import Quickshell
import Quickshell.Io
import QtQuick

// What the options menu of Super+Space and the All apps screen can do, in one place so both
// agree: favourites, dock pins, copying, opening folders, assigning a keyboard shortcut,
// uninstalling. One instance lives in shell.qml and is handed to both windows.
//
// Favourites are keys in ~/.config/obuntu/launcher-favourites.json:
//   "app:<desktop entry id>"   "action:<menu item id>"   "file:<path>"
Item {
    id: la
    visible: false
    property var panel: null            // the quick panel: Uninstall runs as its task (progress chip in the bar)
    property var shortcuts: null        // the Keyboard Shortcuts panel (Super+K)

    // ---------- recently opened apps: desktop entry id -> { n: launches, t: last launch ms } ----------
    readonly property string recentPath: (Quickshell.env("XDG_STATE_HOME") || (Quickshell.env("HOME") + "/.local/state")) + "/obuntu/launcher-recent.json"
    property var recent: ({})
    FileView {
        path: la.recentPath
        printErrors: false   // optional file: a missing one is normal, not log spam
        watchChanges: true
        onFileChanged: reload()
        onLoaded: { try { la.recent = JSON.parse(text()) || {}; } catch (e) {} }
    }
    Process { id: recentWriter }
    function remember(id) {
        const r = Object.assign({}, la.recent);
        const e = r[id] || { n: 0, t: 0 };
        r[id] = { n: e.n + 1, t: Date.now() };
        la.recent = r;
        recentWriter.command = ["sh", "-c", "mkdir -p \"$(dirname \"$1\")\" && printf '%s' \"$2\" > \"$1\"", "_", la.recentPath, JSON.stringify(r)];
        recentWriter.running = true;
    }
    function forget(id) { const r = Object.assign({}, la.recent); delete r[id]; la.recent = r; }

    // ---------- favourites ----------
    readonly property string favPath: (Quickshell.env("XDG_CONFIG_HOME") || (Quickshell.env("HOME") + "/.config")) + "/obuntu/launcher-favourites.json"
    property var favs: []
    FileView {
        path: la.favPath
        printErrors: false   // optional file: a missing one is normal, not log spam
        watchChanges: true
        onFileChanged: reload()
        onLoaded: { try { const p = JSON.parse(text()); la.favs = Array.isArray(p) ? p.filter(x => typeof x === "string") : []; } catch (e) {} }
    }
    Process { id: favWriter }
    function favKey(r) {
        if (!r) return "";
        if (r.kind === "app" && r.app) return "app:" + r.app.id;
        if (r.kind === "action" && r.item && r.item.id) return "action:" + r.item.id;
        if (r.kind === "file" && r.filepath) return "file:" + r.filepath;
        return "";
    }
    function isFav(r) { const k = la.favKey(r); return k !== "" && la.favs.indexOf(k) >= 0; }
    function toggleFav(r) {
        const k = la.favKey(r);
        if (!k) return;
        const next = la.favs.indexOf(k) >= 0 ? la.favs.filter(x => x !== k) : la.favs.concat([k]);
        la.favs = next;
        favWriter.command = ["sh", "-c", "mkdir -p \"$(dirname \"$1\")\" && printf '%s' \"$2\" > \"$1\"", "_", la.favPath, JSON.stringify(next)];
        favWriter.running = true;
    }

    // ---------- dock pins ----------
    property var pinnedIds: []
    FileView {
        path: Quickshell.env("HOME") + "/.config/obuntu/dock.json"
        printErrors: false
        watchChanges: true
        onFileChanged: reload()
        onLoaded: { try { const p = JSON.parse(text()); la.pinnedIds = Array.isArray(p) ? p.map(x => x.entryId || "").filter(x => x) : []; } catch (e) {} }
    }
    Process { id: pinProc }
    function isPinned(r) { return !!(r && r.kind === "app" && r.app && la.pinnedIds.indexOf(r.app.id) >= 0); }
    function togglePin(r) {
        if (!r || r.kind !== "app" || !r.app) return;
        const was = la.isPinned(r);
        la.pinnedIds = was ? la.pinnedIds.filter(x => x !== r.app.id) : la.pinnedIds.concat([r.app.id]);
        pinProc.command = ["obuntu-dock", was ? "unpin" : "pin", r.app.id];
        pinProc.running = true;
    }

    // ---------- the command behind a menu row ----------
    function commandOf(r) {
        if (!r) return "";
        if (r.kind === "action" && r.item) {
            if (r.item.action) return r.item.action;
            if (Array.isArray(r.item.choices) && r.item.choices.length > 0) {
                const safe = r.item.choices.find(ch => ch && ch.cmd && ch.danger !== true) || r.item.choices[0];
                if (safe && safe.cmd) return safe.cmd;
            }
            if (r.item.submenu) return "obuntu-menu " + r.item.submenu;
            return "";
        }
        if (r.kind === "app" && r.app) return r.app.id ? "gtk-launch " + r.app.id : "";
        return "";
    }
    function isWebApp(r) { return !!(r && r.kind === "app" && r.app && String(r.app.id).indexOf("obuntu-webapp-") === 0); }

    // ---------- do things ----------
    function copy(text) { if (text) Quickshell.execDetached(["wl-copy", String(text)]); }
    function openPath(path) { if (path) Quickshell.execDetached(["xdg-open", path]); }
    // "Open with Windows app…" shows only once a Windows app has been added (its launcher entries are obuntu-winapp-<id>)
    readonly property bool hasWindowsApps: DesktopEntries.applications.values.some(a => /^obuntu-winapp-/.test(a.id) && !a.noDisplay)
    function openWithWindows(path) { if (path) Quickshell.execDetached(["obuntu-winapp", "open-with", path]); }
    function openFolder(path) {
        if (!path) return;
        const dir = path.replace(/\/+$/, "").replace(/\/[^\/]*$/, "") || "/";
        Quickshell.execDetached(["xdg-open", dir]);
    }
    function assignShortcut(r) {
        if (!la.shortcuts || !r) return;
        const cmd = la.commandOf(r);
        la.shortcuts.assign(r.label || cmd, cmd);
    }

    // Apps just uninstalled disappear at once (the desktop entries catch up a moment later)
    property var removedIds: []
    signal uninstalled(string id)
    Connections {
        target: DesktopEntries.applications
        function onValuesChanged() {
            const ids = DesktopEntries.applications.values.map(a => a.id);
            la.removedIds = la.removedIds.filter(id => ids.indexOf(id) >= 0);
        }
    }
    // Runs as a panel task (progress chip in the bar); beforeStart closes whatever window asked
    function uninstallApp(app, beforeStart) {
        if (!la.panel) return;
        const id = app.id;
        if (beforeStart) beforeStart();
        la.panel.runTask("Uninstalling " + app.name, ["obuntu-app", "uninstall", id], {
            after: code => {
                if (code !== 0) return;
                la.removedIds = la.removedIds.concat([id]);
                la.pinnedIds = la.pinnedIds.filter(x => x !== id);
                la.favs = la.favs.filter(x => x !== "app:" + id);
                la.forget(id);
                la.uninstalled(id);
            }
        });
    }
}
