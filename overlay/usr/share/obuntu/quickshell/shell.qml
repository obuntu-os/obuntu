//@ pragma AppId dev.obuntu.ai
import Quickshell
import Quickshell.Io
import Quickshell.Hyprland
import QtQuick
import qs.theme
import qs.controls
import qs.panels
import qs.overlays

ShellRoot {
    id: root

    // Live theme state synced from ~/.config/obuntu/current/shell.json
    property var theme: ({
        bg: "#0b0f17",
        surface: "#161d2b",
        fg: "#e6edf3",
        muted: "#7d8590",
        accent: "#38bdf8",
        accent2: "#22c55e",
        border: "#263042",
        red: "#f43f5e",
        green: "#10b981",
        yellow: "#f59e0b",
        cyan: "#06b6d4"
    })

    // Live CE+ / Qualys / AI Diagnostics & Instant Update telemetry
    property var diagState: ({
        ce_status: "OK",
        pending_security: 0,
        dictating: false,
        ai_agents: 0,
        qualys_ready: true
    })

    FileView {
        id: themeFile
        path: Quickshell.env("HOME") + "/.config/obuntu/current/shell.json"
        printErrors: false   // optional file: a missing one is normal, not log spam
        watchChanges: true
        onFileChanged: reload()
        onLoaded: {
            try {
                const parsed = JSON.parse(text());
                if (parsed && parsed.colors) root.theme = Theme.readable(parsed.colors);
            } catch (e) {}
        }
    }

    FileView {
        id: diagFile
        path: "/run/obuntu/diagnostics.json"
        printErrors: false   // optional file: a missing one is normal, not log spam
        watchChanges: true
        onFileChanged: reload()
        onLoaded: {
            try {
                const parsed = JSON.parse(text());
                if (parsed) root.diagState = parsed;
            } catch (e) {}
        }
    }

    // Live background system, memory & AI monitor telemetry (/run/obuntu/monitor.json)
    property var monState: ({
        status: "OK",
        memory: { used_pct: 0, used_mb: 0, total_mb: 0 },
        system: { load_1m: 0, disk_root_pct: 0 },
        ai: { agents: [], loaded_models: [], active_count: 0, dgpu_state: "none" }
    })

    FileView {
        id: monFile
        path: "/run/obuntu/monitor.json"
        printErrors: false   // optional file: a missing one is normal, not log spam
        watchChanges: true
        onFileChanged: reload()
        onLoaded: {
            try {
                const parsed = JSON.parse(text());
                if (parsed && parsed.memory) root.monState = parsed;
            } catch (e) {}
        }
    }

    // Live Trivy CVE summary (/run/obuntu/trivy.json — 0 MB idle, silent until Critical/High CVEs exist)
    property var trivyState: ({
        installed: false,
        critical: 0,
        high: 0,
        medium: 0,
        low: 0,
        total: 0
    })

    FileView {
        id: trivyFile
        path: "/run/obuntu/trivy.json"
        printErrors: false   // optional file: a missing one is normal, not log spam
        watchChanges: true
        onFileChanged: reload()
        onLoaded: {
            try {
                const parsed = JSON.parse(text());
                if (parsed) root.trivyState = parsed;
            } catch (e) {}
        }
        onLoadFailed: root.trivyState = ({ installed: false, critical: 0, high: 0, medium: 0, low: 0, total: 0 })
    }

    // Shared event-driven Computer Pilot HUD state (single FileView across all monitors; 0 idle CPU)
    readonly property string pilotRuntimeDir: Quickshell.env("XDG_RUNTIME_DIR")
        ? (Quickshell.env("XDG_RUNTIME_DIR") + "/obuntu/computer")
        : ((Quickshell.env("XDG_STATE_HOME") || ((Quickshell.env("HOME") || "") + "/.local/state")) + "/obuntu/computer-run")
    property var pilotState: ({ active: false, status: "idle", step: 0, max_steps: 0 })
    property bool pilotWatchBroken: false

    FileView {
        id: pilotHudFile
        path: root.pilotRuntimeDir + "/hud.json"
        printErrors: false   // optional file: a missing one is normal, not log spam
        watchChanges: true
        onFileChanged: reload()
        onLoaded: {
            root.pilotWatchBroken = false;
            try {
                const s = JSON.parse(text());
                if (s) {
                    root.pilotState = {
                        active: !!s.active,
                        status: s.active ? (s.status || "active") : "idle",
                        step: s.step || 0,
                        max_steps: s.max_steps || 0
                    };
                }
            } catch (e) {}
        }
        onLoadFailed: {
            root.pilotState = ({ active: false, status: "idle", step: 0, max_steps: 0 });
            root.pilotWatchBroken = true;
        }
    }

    // Only runs when hud.json did not exist at startup so watch re-attaches once created
    Timer {
        interval: 5000
        running: root.pilotWatchBroken
        repeat: true
        onTriggered: pilotHudFile.reload()
    }

    // Keyboard way into the always-on surfaces (they never take focus otherwise):
    //   qs -p /usr/share/obuntu/quickshell/shell.qml ipc call shell bar | dock | desktopMenu | cycle
    // Each acts on the focused monitor; Escape (or 20 s idle) hands the keyboard back.
    function onFocusedScreen(variants) {
        const mon = Hyprland.focusedMonitor;
        const list = variants.instances || [];
        for (let i = 0; i < list.length; i++)
            if (list[i] && list[i].screen && mon && list[i].screen.name === mon.name) return list[i];
        return list.length ? list[0] : null;
    }
    IpcHandler {
        target: "shell"
        function bar(): void { const b = root.onFocusedScreen(bars); if (b) b.kbFocus(); }
        function ready(): bool { return !!later.item; }
        function dock(): void { const d = root.onFocusedScreen(docks); if (d) d.kbFocus(); }
        // Super+Alt+1..9: the nth dock app (again for its next window)
        function dockSlot(n: int): void { const d = root.onFocusedScreen(docks); if (d) d.slot(n); }
        function desktopMenu(): void {
            if (!later.item) later.loading = true;
            const d = root.onFocusedScreen(later.item ? later.item.desktops : ({}));
            if (d) d.openFromKeyboard();
        }
        // One key for both: bar first, pressed again moves to the dock, then lets go
        function cycle(): void {
            const b = root.onFocusedScreen(bars), d = root.onFocusedScreen(docks);
            if (b && b.kbActive) { b.kbRelease(); if (d) d.kbFocus(); }
            else if (d && d.kbActive) d.kbRelease();
            else if (b && b.visible) b.kbFocus();
            else if (d) d.kbFocus();
        }
    }

    // Razor-thin 24px Obuntu top bar on every monitor
    Variants {
        id: bars
        model: Quickshell.screens
        TopBar {
            required property var modelData
            screen: modelData
            theme: root.theme
            diagState: root.diagState
            monState: root.monState
            trivyState: root.trivyState
            pilotState: root.pilotState
            panel: later.item ? later.item.quick : null
            barPanel: later.item ? later.item.bar : null
            notifyPanel: later.item ? later.item.notify : null
        }
    }

    // Bottom dock with pinned apps on every monitor
    Variants {
        id: docks
        model: Quickshell.screens
        Dock {
            required property var modelData
            screen: modelData
            theme: root.theme
        }
    }

    // User plugins: ~/.config/quickshell/obuntu/plugins/<name>/shell.qml (from `obuntu-scaffold plugin`).
    // Scanned once per shell start (obuntu-shell-launcher reloads); `touch <plugin>/disabled` skips one.
    property var pluginPaths: []

    Process {
        running: true
        command: ["bash", "-c", "d=\"${XDG_CONFIG_HOME:-$HOME/.config}/quickshell/obuntu/plugins\"; for p in \"$d\"/*/shell.qml; do [ -f \"$p\" ] && [ ! -e \"${p%/shell.qml}/disabled\" ] && echo \"$p\"; done; true"]
        stdout: StdioCollector {
            onStreamFinished: root.pluginPaths = this.text.trim().split("\n").filter(s => s.length > 0)
        }
    }

    Variants {
        model: root.pluginPaths
        LazyLoader {
            required property var modelData
            source: "file://" + modelData
            active: true
        }
    }

    // Load panels, overlays and IPC targets right after TopBar and Dock paint their first frame.
    readonly property var barList: bars
    readonly property var dockList: docks
    readonly property int deferMs: {
        const v = parseInt(Quickshell.env("OBUNTU_SHELL_DEFER_MS"));
        return (!isNaN(v) && v >= 0) ? v : 16;
    }

    LazyLoader {
        id: later
        source: Qt.resolvedUrl("Late.qml")
        onItemChanged: if (item) item.shell = root
    }

    Timer {
        interval: root.deferMs
        running: true
        onTriggered: later.loading = true
    }
}
