pragma Singleton
import QtQuick
import Quickshell
import Quickshell.Io

// Live qs.Commons.Color singleton synced to Obuntu's active theme
// (~/.config/obuntu/current/shell.json) so priard/spacedock live-reloads with
// all 25 Obuntu themes and dark/light mode changes.
QtObject {
    id: colorRoot

    property color background: "#0b0f17"
    property color surface: "#161d2b"
    property color foreground: "#e6edf3"
    property color muted: "#7d8590"
    property color accent: "#38bdf8"
    property color warning: "#f59e0b"
    property color urgent: "#f43f5e"
    property color border: "#263042"

    readonly property QtObject bar: QtObject {
        readonly property color background: colorRoot.background
        readonly property color text: colorRoot.foreground
    }

    readonly property QtObject popups: QtObject {
        readonly property color background: colorRoot.surface
        readonly property color border: colorRoot.border
        readonly property color text: colorRoot.foreground
    }

    readonly property QtObject menu: QtObject {
        readonly property color background: colorRoot.surface
        readonly property color border: colorRoot.border
        readonly property color text: colorRoot.foreground
        readonly property color selectedBackground: Qt.rgba(colorRoot.accent.r, colorRoot.accent.g, colorRoot.accent.b, 0.22)
        readonly property color selectedText: colorRoot.foreground
    }

    readonly property QtObject tooltip: QtObject {
        readonly property color background: colorRoot.surface
        readonly property color border: colorRoot.border
        readonly property color text: colorRoot.foreground
    }

    property var _themeWatcher: FileView {
        path: (Quickshell.env("XDG_CONFIG_HOME") || (Quickshell.env("HOME") + "/.config")) + "/obuntu/current/shell.json"
        printErrors: false
        watchChanges: true
        onFileChanged: reload()
        onLoaded: {
            try {
                const parsed = JSON.parse(text());
                const c = parsed && parsed.colors ? parsed.colors : null;
                if (!c) return;
                if (c.bg) colorRoot.background = c.bg;
                if (c.surface) colorRoot.surface = c.surface;
                if (c.fg) colorRoot.foreground = c.fg;
                if (c.muted) colorRoot.muted = c.muted;
                if (c.accent) colorRoot.accent = c.accent;
                if (c.yellow) colorRoot.warning = c.yellow;
                if (c.red) colorRoot.urgent = c.red;
                if (c.border) colorRoot.border = c.border;
            } catch (e) {}
        }
    }
}
