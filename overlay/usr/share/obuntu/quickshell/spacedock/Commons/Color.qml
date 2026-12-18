pragma Singleton
import QtQuick
import Quickshell
import Quickshell.Io

// Live qs.Commons.Color singleton synced to Obuntu's active theme
// (~/.config/obuntu/current/shell.json) so priard/spacedock live-reloads with
// all 25 Obuntu themes and dark/light mode changes while keeping crisp WCAG
// contrast for workspace numbers, borders and inactive labels over any window.
QtObject {
    id: colorRoot

    property color background: "#0b0f17"
    property color surface: "#161d2b"
    property color foreground: "#e6edf3"
    property color muted: "#9ca7b8"
    property color accent: "#38bdf8"
    property color warning: "#f59e0b"
    property color urgent: "#f43f5e"
    property color border: "#334155"

    function _luminance(col) {
        const q = typeof col === "string" ? Qt.color(col) : col;
        const f = v => v <= 0.03928 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4);
        return 0.2126 * f(q.r) + 0.7152 * f(q.g) + 0.0722 * f(q.b);
    }

    function _contrast(a, b) {
        const la = _luminance(a), lb = _luminance(b);
        return (Math.max(la, lb) + 0.05) / (Math.min(la, lb) + 0.05);
    }

    function _blend(a, b, t) {
        const ca = typeof a === "string" ? Qt.color(a) : a;
        const cb = typeof b === "string" ? Qt.color(b) : b;
        const k = Math.max(0, Math.min(1, Number(t)));
        return Qt.rgba(ca.r + (cb.r - ca.r) * k, ca.g + (cb.g - ca.g) * k, ca.b + (cb.b - ca.b) * k, 1.0);
    }

    // Nudge muted toward foreground until it meets at least 5.5:1 on both bg and
    // surface so dimmed workspace numbers (1-5) and secondary labels stay crisp.
    function _readableTone(col, fgCol, bgCol, sfCol, minRatio) {
        const start = typeof col === "string" ? Qt.color(col) : col;
        const fg = typeof fgCol === "string" ? Qt.color(fgCol) : fgCol;
        const bg = typeof bgCol === "string" ? Qt.color(bgCol) : bgCol;
        const sf = typeof sfCol === "string" ? Qt.color(sfCol) : sfCol;
        const worst = c => Math.min(_contrast(c, bg), _contrast(c, sf));
        if (worst(start) >= minRatio) return Qt.rgba(start.r, start.g, start.b, 1.0);
        let out = start;
        for (let k = 0.05; k <= 1.0001; k += 0.05) {
            out = _blend(start, fg, k);
            if (worst(out) >= minRatio) break;
        }
        return out;
    }

    readonly property QtObject bar: QtObject {
        readonly property color background: Qt.rgba(colorRoot.background.r, colorRoot.background.g, colorRoot.background.b, 1.0)
        readonly property color text: colorRoot.foreground
    }

    readonly property QtObject popups: QtObject {
        readonly property color background: Qt.rgba(colorRoot.surface.r, colorRoot.surface.g, colorRoot.surface.b, 1.0)
        readonly property color border: colorRoot.border
        readonly property color text: colorRoot.foreground
    }

    readonly property QtObject menu: QtObject {
        readonly property color background: Qt.rgba(colorRoot.surface.r, colorRoot.surface.g, colorRoot.surface.b, 1.0)
        readonly property color border: colorRoot.border
        readonly property color text: colorRoot.foreground
        readonly property color selectedBackground: Qt.rgba(colorRoot.accent.r, colorRoot.accent.g, colorRoot.accent.b, 0.24)
        readonly property color selectedText: colorRoot.foreground
    }

    readonly property QtObject tooltip: QtObject {
        readonly property color background: Qt.rgba(colorRoot.surface.r, colorRoot.surface.g, colorRoot.surface.b, 1.0)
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
                const bg = c.bg ? Qt.color(c.bg) : colorRoot.background;
                const sf = c.surface ? Qt.color(c.surface) : colorRoot.surface;
                const fg = c.fg ? Qt.color(c.fg) : colorRoot.foreground;
                colorRoot.background = Qt.rgba(bg.r, bg.g, bg.b, 1.0);
                colorRoot.surface = Qt.rgba(sf.r, sf.g, sf.b, 1.0);
                colorRoot.foreground = Qt.rgba(fg.r, fg.g, fg.b, 1.0);
                colorRoot.muted = colorRoot._readableTone(c.muted || colorRoot.muted, fg, bg, sf, 5.5);
                if (c.accent) colorRoot.accent = c.accent;
                if (c.yellow) colorRoot.warning = c.yellow;
                if (c.red) colorRoot.urgent = c.red;
                colorRoot.border = colorRoot._readableTone(c.border || colorRoot.border, fg, bg, sf, 1.8);
            } catch (e) {}
        }
    }
}
