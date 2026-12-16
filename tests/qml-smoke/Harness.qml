import Quickshell
import Quickshell.Io
import QtQuick
import qs.controls
import qs.theme

Scope {
    id: h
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
