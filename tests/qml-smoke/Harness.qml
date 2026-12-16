import Quickshell
import Quickshell.Io
import QtQuick
import qs.controls
import qs.theme

Scope {
    id: h
    property var docks: null          // shell.qml's dock Variants (set where Harness is added)
    function dock0() { const l = h.docks ? h.docks.instances : []; return l.length ? l[0] : null; }
    function hud() { const w = HarnessReg.wins.find(w => w && w.visible && w.stubName === "obuntu-computer-hud"); return w ? w.contentItem : null; }
    function find(it, pred) {
        if (!it) return null;
        if (pred(it)) return it;
        const ks = it.children || [];
        for (let i = 0; i < ks.length; i++) { const r = h.find(ks[i], pred); if (r) return r; }
        return null;
    }
    IpcHandler {
        target: "harness"
        function count(): int { return HarnessReg.visibleCount(); }
        function describe(): string { return HarnessReg.describe(); }
        function grab(prefix: string): int { return HarnessReg.grab(prefix); }
        // Feed a fake Hyprland event (no compositor here): e.g. openwindow "a1,1,hyprpolkitagent,Auth"
        function event(name: string, data: string): void { FocusGuard.handle(name, data); }
        function auth(): bool { return FocusGuard.authOpen; }
        // Names of the visible windows that take the keyboard (stubs record keyboardFocus)
        function keyboard(): string { return HarnessReg.keyboard(); }
        // The private password card (ComputerOverlay): type into its masked field, press a button
        // Dock window previews (panels/DockPreview.qml): stand-in windows, hover / click / keys
        function dockwins(json: string): void { const d = h.dock0(); if (d) d.stubSet(json); }
        function dockhover(name: string): bool { const d = h.dock0(), t = d ? d.tileNamed(name) : null; if (t) { d.pvOver = name; d.pvHover(t.modelData, t.tileRect); } return !!t; }
        function dockleave(name: string): void { const d = h.dock0(); if (d) { d.pvOver = ""; d.pvLeave(d.pvApp); } }
        function dockclick(name: string): bool { const d = h.dock0(), t = d ? d.tileNamed(name) : null; if (t) d.tileClick(t.modelData, t.tileRect); return !!t; }
        function dockmiddle(name: string): bool { const d = h.dock0(), t = d ? d.tileNamed(name) : null; if (t) d.newWindow(t.modelData); return !!t; }
        function dockkey(name: string): bool {
            const d = h.dock0(); if (!d) return false;
            const k = { Left: Qt.Key_Left, Right: Qt.Key_Right, Up: Qt.Key_Up, Down: Qt.Key_Down, Enter: Qt.Key_Return, Esc: Qt.Key_Escape, Delete: Qt.Key_Delete, Home: Qt.Key_Home, End: Qt.Key_End }[name];
            return d.previewPopup.key({ key: k, modifiers: 0, text: "" });
        }
        function dockslot(n: int): void { const d = h.dock0(); if (d) d.slot(n); }
        function dockset(key: string, value: string): void { const d = h.dock0(); if (d) d[key] = value; }
        // open|picker|app|selected|cards (title, flags: * focused, ~ minimised, # blurred)|thumbnails|log
        function dockstate(): string {
            const d = h.dock0(); if (!d) return "nodock";
            const pv = d.previewPopup, cards = [];
            h.find(pv.contentItem, it => { if (it.win !== undefined && it.mini !== undefined) cards.push((it.win.activated ? "*" : "") + (it.mini ? "~" : "") + (it.sensitive ? "#" : "") + it.name); return false; });
            return [pv.visible ? "open" : "closed", d.pvPicker ? "picker" : "hover", d.pvApp ? d.pvApp.name : "-", pv.sel, cards.join(";"), pv.thumbs ? "thumbs" : "titles", d.stubLog.join(";")].join("|");
        }
        function cardfield(): string {
            const f = h.find(h.hud(), it => it.echoMode === TextInput.Password);
            return f ? ("masked|" + (f.visible ? "visible" : "hidden") + "|" + f.text.length) : "none";
        }
        function cardtype(text: string): void { const f = h.find(h.hud(), it => it.echoMode === TextInput.Password); if (f) f.text = text; }
        function cardpress(label: string): bool {
            const b = h.find(h.hud(), it => it.visible && it.text === label && typeof it.clicked === "function");
            if (b) b.clicked();
            return !!b;
        }
        function cardtext(): string {
            const out = [];
            h.find(h.hud(), it => { if (it.visible && typeof it.text === "string" && it.text && it.echoMode === undefined && it.placeholder === undefined) out.push(it.text); return false; });
            return out.join(" | ");
        }
    }
}
