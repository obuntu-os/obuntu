pragma Singleton

import Quickshell
import Quickshell.Io
import QtQuick

// Obuntu design tokens: one source of truth for every shell surface.
// Colours hot-reload from ~/.config/obuntu/current/shell.json (obuntu-theme-set).
Singleton {
    id: t

    property var c: ({
        bg: "#0b0e14",
        surface: "#141a24",
        fg: "#edf2f7",
        muted: "#8b98ad",
        accent: "#3b6dff",
        accent2: "#c8f560",
        border: "#263145",
        red: "#f43f5e",
        green: "#c8f560",
        yellow: "#f59e0b",
        cyan: "#22d3ee"
    })
    property bool dark: true

    // Typography: UI text in Inter, glyph icons and code in JetBrains Mono (Nerd Font).
    // Your picks from Appearance > Fonts (obuntu-font) override them.
    property string font: "Inter"
    property string mono: "JetBrains Mono"
    readonly property int textXs: 10
    readonly property int textSm: 11
    readonly property int text: 13
    readonly property int textLg: 15
    readonly property int textXl: 20

    // Shape & spacing
    readonly property int radiusSm: 6
    readonly property int radius: 10
    readonly property int radiusLg: 14
    readonly property int gap: 8
    readonly property int pad: 14
    readonly property int rowH: 36

    // Motion
    readonly property int fast: 110
    readonly property int normal: 180

    // Overlay backdrop dim
    readonly property color scrim: Qt.rgba(0, 0, 0, t.dark ? 0.45 : 0.25)

    function alpha(col, a) {
        const q = Qt.color(col);
        return Qt.rgba(q.r, q.g, q.b, a);
    }

    FileView {
        path: (Quickshell.env("XDG_CONFIG_HOME") || (Quickshell.env("HOME") + "/.config")) + "/obuntu/appearance.json"
        watchChanges: true
        onFileChanged: reload()
        onLoaded: {
            try {
                const p = JSON.parse(text());
                t.font = (p && p.ui_font) || "Inter";
                t.mono = (p && p.mono_font) || "JetBrains Mono";
            } catch (e) {}
        }
        onLoadFailed: { t.font = "Inter"; t.mono = "JetBrains Mono"; }
    }

    FileView {
        path: (Quickshell.env("XDG_CONFIG_HOME") || (Quickshell.env("HOME") + "/.config")) + "/obuntu/current/shell.json"
        watchChanges: true
        onFileChanged: reload()
        onLoaded: {
            try {
                const parsed = JSON.parse(text());
                if (parsed && parsed.colors) t.c = parsed.colors;
                if (parsed && parsed.appearance) t.dark = parsed.appearance !== "light";
            } catch (e) {}
        }
    }
}
