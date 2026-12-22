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
        function dock(): void { const d = root.onFocusedScreen(docks); if (d) d.kbFocus(); }
        // Super+Alt+1..9: the nth dock app (again for its next window)
        function dockSlot(n: int): void { const d = root.onFocusedScreen(docks); if (d) d.slot(n); }
        function desktopMenu(): void { const d = root.onFocusedScreen(desks); if (d) d.openFromKeyboard(); }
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
            panel: quickPanel
            barPanel: barPanel
            notifyPanel: notifyCenter
        }
    }

    // Top bar settings (right-click the bar; obuntu-bar settings)
    BarPanel { id: barPanel }

    // Notification history drop-down (bell in the bar; obuntu-notify-ctl center)
    NotifyCenter { id: notifyCenter }

    // Idle screensaver layer (hypridle -> obuntu-screensaver start)
    Screensaver {}

    // Drop-down Sound / Wi-Fi / Bluetooth / Power / System panels opened from the bar
    QuickPanel {
        id: quickPanel
        theme: root.theme
        diagState: root.diagState
        monState: root.monState
    }

    // Right-click the empty desktop for theme, display and dock settings
    Variants {
        id: desks
        model: Quickshell.screens
        DesktopMenu {
            required property var modelData
            screen: modelData
            panel: quickPanel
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

    // Native Obuntu Command Menu overlay (Super+Space; ? / ! hands off to AI)
    // What the options menu of Super+Space and the All apps screen can do (favourites, pins, copy, shortcuts, uninstall)
    LauncherActions { id: launcherActions; panel: quickPanel; shortcuts: shortcutsPanel }

    MenuOverlay {
        id: menuOverlay
        theme: root.theme
        actions: launcherActions
        onAskAiRequested: query => aiOverlay.openWithQuery(query)
    }

    // All apps: icon grid with search and categories (Super+Space > Apps > All apps, `obuntu-menu grid`)
    AppGrid { id: appGrid; theme: root.theme; actions: launcherActions }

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

    // Native forms for scripts (obuntu-form): replaces terminal prompts
    FormOverlay { id: formOverlay }

    // Screen-share picker (obuntu-share-picker asks for it when an app wants to share): screens, windows, region
    SharePicker { id: sharePicker }

    // Root / permission password prompts (the session's polkit agent)
    PolkitPrompt { id: polkitPrompt }

    // Voice typing pill above the dock (Alt+Space / obuntu-dictate)
    DictateHud { id: dictateHud }
    Osd { id: osd }

    // Native AI-First Obsidian Ask, Safe Command & Computer Control Overlay (Super+A)
    AiOverlay {
        id: aiOverlay
        theme: root.theme
        pilotState: root.pilotState
    }

    // Native AI Hub Dashboard (Super+Ctrl+X — Providers, Subscriptions, APIs, Routing & Usage)
    AiHubOverlay {
        panel: quickPanel
        id: aiHubOverlay
        theme: root.theme
    }

    // Pilot panel: tasks, live steps, take over / hand back (Super+Alt+P)
    PilotPanel {
        id: pilotPanel
        theme: root.theme
    }

    // Keyboard shortcuts: see, search and change them (Super+K / obuntu-hotkeys)
    ShortcutsPanel { id: shortcutsPanel }

    // Native Exposé & Mission Control window overview (Super+E, Super+Alt+E, 4-finger swipe up, hot corners)
    ExposeOverlay {
        id: exposeOverlay
        theme: root.theme
    }

    // macOS-style Hot Corners edge sensors (3x3 px invisible sensors for enabled corners only)
    HotCornersOverlay {
        id: hotCornersOverlay
        expose: exposeOverlay
    }

    IpcHandler {
        target: "expose"
        function toggle(): void { exposeOverlay.toggle(); }
        function all(): void { exposeOverlay.openMode("all"); }
        function app(): void { exposeOverlay.openMode("app"); }
        function close(): void { exposeOverlay.close(); }
        function status(): string { return exposeOverlay.statusJson(); }
        function reload(): void { exposeOverlay.reloadConfig(); }
    }

    // Native Clipboard History & Safe Taildrop Sharing Overlay (Super+Ctrl+V / `obuntu-clipboard pick`)
    ClipboardOverlay { id: clipboardOverlay }

    IpcHandler {
        target: "clipboard"
        function toggle(): void { if (!FocusGuard.locked) clipboardOverlay.toggle(); }
        function open(): void { if (!FocusGuard.locked) clipboardOverlay.show(); }
        function paste(address: string): void { if (!FocusGuard.locked) clipboardOverlay.showForPaste(address); }
        function close(): void { clipboardOverlay.close(); }
        function isOpen(): bool { return clipboardOverlay.open; }
    }

    // Native Screenshot Region Picker Overlay (Print / Super+Shift+S / `obuntu-capture`)
    CaptureOverlay {
        id: captureOverlay
        theme: root.theme
    }

    IpcHandler {
        target: "capturePicker"
        function isReady(): bool { return captureOverlay.ready; }
        function open(reqPath: string): bool { return captureOverlay.openRequest(reqPath); }
        function cancel(): void { captureOverlay.cancel("ipc"); }
        function isOpen(): bool { return captureOverlay.open; }
        function status(): string { return captureOverlay.statusJson(); }
    }

    // Native Aero Snap live preview overlay (driven by `obuntu-window gestures` over IPC)
    SnapOverlay {
        id: snapOverlay
        theme: root.theme
    }

    IpcHandler {
        target: "snapPreview"
        function show(x: int, y: int, w: int, h: int, label: string): void { snapOverlay.show(x, y, w, h, label); }
        function hide(): void { snapOverlay.hide(); }
        function isOpen(): bool { return snapOverlay.shown; }
    }

    // Voices: learn several people's voices, who may do what (AI Hub > Voice > Manage voices)
    VoiceProfiles { id: voiceProfiles }

    // Obuntu's own UI described for agents (qs -p shell.qml ipc call ui describe; merged by computer/perception.py)
    UiDescribe {
        roots: [barPanel, notifyCenter, quickPanel, menuOverlay, appGrid, exposeOverlay, clipboardOverlay, formOverlay, sharePicker, dictateHud, osd, aiOverlay,
                aiHubOverlay, pilotPanel, shortcutsPanel, voiceProfiles]
        variantRoots: [bars, docks, desks]
    }

    // Transparent Click-Through Computer Control HUD on every monitor (0 CPU when idle)
    Variants {
        model: Quickshell.screens
        ComputerOverlay {
            required property var modelData
            screen: modelData
            theme: root.theme
            panelOpen: pilotPanel.open && !!pilotPanel.screen && pilotPanel.screen.name === modelData.name
        }
    }
}
