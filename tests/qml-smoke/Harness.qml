import Quickshell
import Quickshell.Io
import QtQuick
import qs.controls
import qs.theme

Scope {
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
    }
}
