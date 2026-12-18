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
    function picker() { return HarnessReg.wins.find(w => w && w.stubName === "obuntu-share-picker") || null; }
    function exposeObj() { return HarnessReg.wins.find(w => w && w.stubName === "obuntu-expose") || null; }
    function captureObj() {
        const w = HarnessReg.wins.find(w => w && w.stubName === "obuntu-capture-picker");
        return w && w.controller ? w.controller : null;
    }
    function hotCornerObj() {
        const w = HarnessReg.wins.find(w => w && w.stubName && w.stubName.indexOf("obuntu-hotcorner-") === 0);
        return w && w.controller ? w.controller : null;
    }
    IpcHandler {
        target: "harness"
        // Obuntu Exposé & Mission Control (overlays/ExposeOverlay.qml + HotCornersOverlay.qml)
        function exposewins(json: string): bool { const e = h.exposeObj(); if (!e) return false; e.stubSet(json); return true; }
        function exposekey(name: string): bool { const e = h.exposeObj(); return e ? e.fakeKey(name) : false; }
        function exposesearch(text: string): bool { const e = h.exposeObj(); if (!e) return false; e.query = text; return true; }
        function exposedrop(addr: string, wsId: int): bool { const e = h.exposeObj(); return e ? e.dropWindow(addr, wsId) : false; }
        function exposecorners(): string {
            return HarnessReg.wins.filter(w => w && w.stubName && w.stubName.indexOf("obuntu-hotcorner-") === 0)
                .map(w => w.stubName).sort().join(",");
        }
        function hotcornervis(): string {
            return HarnessReg.wins.filter(w => w && w.visible && w.stubName && w.stubName.indexOf("obuntu-hotcorner-") === 0)
                .map(w => w.stubName).sort().join(",");
        }
        function hotcornersuppress(corner: string): bool {
            const hc = h.hotCornerObj();
            return hc ? hc.shouldSuppress(corner) : false;
        }
        // Native screenshot region picker (overlays/CaptureOverlay.qml)
        function captureptr(action: string, x: real, y: real, button: string): bool {
            const c = h.captureObj();
            return c ? c.simulatePointer(action, x, y, button) : false;
        }
        function capturedrag(x0: real, y0: real, x1: real, y1: real, button: string): bool {
            const c = h.captureObj();
            return c ? c.simulateDrag(x0, y0, x1, y1, button) : false;
        }
        function capturekey(name: string): bool {
            const c = h.captureObj();
            return c ? c.simulateKey(name) : false;
        }
        function capturefull(): bool {
            const c = h.captureObj();
            const w = c ? c.activeWindow() : null;
            return w ? w.captureFullMonitor() : false;
        }
        // Screen-share picker (overlays/SharePicker.qml): its state, keys and clicks
        // open|tab|selection|remember|who|ready ; the request itself comes through the real `sharepicker ask` IPC
        function sharestate(): string { const p = h.picker(); return p ? p.stateText() : "none"; }
        function sharekey(name: string): bool {
            const p = h.picker(); if (!p) return false;
            const k = { Left: Qt.Key_Left, Right: Qt.Key_Right, Up: Qt.Key_Up, Down: Qt.Key_Down, Enter: Qt.Key_Return, Esc: Qt.Key_Escape, Home: Qt.Key_Home, End: Qt.Key_End,
                        PageDown: Qt.Key_PageDown, PageUp: Qt.Key_PageUp, "1": Qt.Key_1, "2": Qt.Key_2, "3": Qt.Key_3 };
            const shift = name.startsWith("Shift+");
            return p.handleKey(k[shift ? name.slice(6) : name], shift);
        }
        function shareclick(what: string, arg: string): bool {
            const p = h.picker(); if (!p) return false;
            if (what === "tab") { p.setTab(arg); return true; }
            if (what === "remember") { p.remember = !p.remember; return true; }
            if (what === "share") { p.finish(true); return true; }
            if (what === "cancel") { p.finish(false); return true; }
            if (what === "screen") { p.regionScreen(arg); return true; }
            if (what === "cell") { const c = h.find(p.contentItem, it => it.isScreen !== undefined && it.name === arg); if (c) c.choose(); return !!c; }
            if (what === "drag") {   // "x0,y0,x1,y1" as fractions of the region frame: a real mouse drag on the frame
                const f = h.find(p.contentItem, it => it.objectName === "regionDrag"), v = arg.split(",").map(Number);
                if (!f) return false;
                const W = f.width, H = f.height;
                f.simulate(v[0] * W, v[1] * H, v[2] * W, v[3] * H);
                return true;
            }
            return false;
        }
        function sharecells(): string {
            const p = h.picker(); const out = [];
            if (p) h.find(p.contentItem, it => { if (it.isScreen !== undefined && it.name !== undefined && it.visible) out.push((it.on ? "*" : "") + it.name); return false; });
            return out.join(";");
        }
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
        function dockset(key: string, value: string): void { const d = h.dock0(); if (d) d[key] = (value === "true" ? true : value === "false" ? false : value); }
        function dockanchorx(): int { const d = h.dock0(); return (d && d.previewPopup) ? d.previewPopup.anchorX : -9999; }
        // Dock right-click context menu (panels/Dock.qml): open, keys, outside dismiss, state
        function dockmenu(name: string): bool { const d = h.dock0(), t = d ? d.tileNamed(name) : null; if (t) d.openMenu(t.modelData, t.tileRect); return !!t; }
        function dockmenukey(name: string): bool {
            const d = h.dock0(); if (!d) return false;
            const k = { Left: Qt.Key_Left, Right: Qt.Key_Right, Up: Qt.Key_Up, Down: Qt.Key_Down, Enter: Qt.Key_Return, Esc: Qt.Key_Escape, Home: Qt.Key_Home, End: Qt.Key_End, Tab: Qt.Key_Tab }[name];
            return d.menuKey({ key: k, modifiers: 0, text: "" });
        }
        function dockmenudismiss(): void { FocusGuard.barPressed(null); }
        function dockmenuanchorx(): int { const d = h.dock0(); return (d && d.contextMenu) ? d.contextMenu.anchorX : -9999; }
        // open|app|grabFocus|shown|height|kbIndex|items (semicolon-separated labels)
        function dockmenustate(): string {
            const d = h.dock0(); if (!d || !d.contextMenu) return "nodock";
            const m = d.contextMenu;
            const items = d.menuItems().map(it => it.text);
            return [m.visible ? "open" : "closed", d.menuApp ? d.menuApp.name : "-", m.grabFocus ? "grab" : "nograb", d.shown ? "shown" : "hidden", Math.round(m.implicitHeight), m.kbIndex, items.join(";")].join("|");
        }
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
