import Quickshell
import Quickshell.Io
import QtQuick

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
        watchChanges: true
        onFileChanged: reload()
        onLoaded: {
            try {
                const parsed = JSON.parse(text());
                if (parsed && parsed.colors) root.theme = parsed.colors;
            } catch (e) {}
        }
    }

    FileView {
        id: diagFile
        path: "/run/obuntu/diagnostics.json"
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

    // Razor-thin 24px Obuntu top bar on every monitor
    Variants {
        model: Quickshell.screens
        TopBar {
            required property var modelData
            screen: modelData
            theme: root.theme
            diagState: root.diagState
            monState: root.monState
            trivyState: root.trivyState
        }
    }

    // Bottom dock with pinned apps on every monitor
    Variants {
        model: Quickshell.screens
        Dock {
            required property var modelData
            screen: modelData
            theme: root.theme
        }
    }

    // Native Obuntu Command Menu overlay (Super+Space; ? / ! hands off to AI)
    MenuOverlay {
        theme: root.theme
        onAskAiRequested: query => aiOverlay.openWithQuery(query)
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

    // Native AI-First Obsidian Ask, Safe Command & Computer Control Overlay (Super+A)
    AiOverlay {
        id: aiOverlay
        theme: root.theme
    }

    // Native AI Hub Dashboard (Super+Ctrl+X — Providers, Subscriptions, APIs, Routing & Usage)
    AiHubOverlay {
        id: aiHubOverlay
        theme: root.theme
    }

    // Transparent Click-Through Computer Control HUD on every monitor (0 CPU when idle)
    Variants {
        model: Quickshell.screens
        ComputerOverlay {
            required property var modelData
            screen: modelData
            theme: root.theme
        }
    }
}
