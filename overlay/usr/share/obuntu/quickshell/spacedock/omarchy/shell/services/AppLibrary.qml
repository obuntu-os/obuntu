import QtQuick
import Quickshell

// Minimal Omarchy AppLibrary bridge backed by Quickshell's DesktopEntries so
// priard/spacedock can resolve icons, search entries, launch and remove apps.
QtObject {
    id: lib

    signal appsChanged()
    signal removalNeedsTerminal()

    function entryName(entry) {
        return entry && entry.name ? String(entry.name) : "";
    }

    function iconSource(icon) {
        if (!icon) return "";
        const s = String(icon);
        if (s.startsWith("file://") || s.startsWith("image://")) return s;
        if (s.startsWith("/")) return "file://" + s;
        return Quickshell.iconPath(s, true) || "";
    }

    function sortedEntries(query) {
        const q = String(query || "").trim().toLowerCase();
        const all = DesktopEntries.applications.values || [];
        const rows = [];
        for (let i = 0; i < all.length; i++) {
            const e = all[i];
            if (!e || e.noDisplay) continue;
            const name = String(e.name || e.id || "");
            const hay = (name + " " + String(e.genericName || "") + " " + String(e.id || "")).toLowerCase();
            if (q && hay.indexOf(q) < 0) continue;
            rows.push({ entry: e, name: name });
        }
        rows.sort((a, b) => a.name.localeCompare(b.name));
        return rows;
    }

    function launch(id, name) {
        const e = DesktopEntries.byId(String(id || ""));
        if (e) {
            e.execute();
        } else if (id) {
            Quickshell.execDetached(["obuntu-launch", String(id)]);
        }
    }

    function remove(id, name) {
        const clean = String(id || "").replace(/\.desktop$/, "");
        if (!clean) return;
        Quickshell.execDetached(["obuntu-app", "uninstall", clean]);
    }

    function version(entry) { return ""; }
    function refreshVersions() {}
    function refreshIcons() { lib.appsChanged(); }
}
