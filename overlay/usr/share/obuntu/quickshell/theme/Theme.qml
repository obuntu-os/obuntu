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

    // ---- Accessibility -------------------------------------------------
    // WCAG relative luminance / contrast ratio of two colours.
    function luminance(col) {
        const q = typeof col === "string" ? Qt.color(col) : col;
        const f = v => v <= 0.03928 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4);
        return 0.2126 * f(q.r) + 0.7152 * f(q.g) + 0.0722 * f(q.b);
    }
    function contrast(a, b) {
        const la = luminance(a), lb = luminance(b);
        return (Math.max(la, lb) + 0.05) / (Math.min(la, lb) + 0.05);
    }
    // Some themes ship a muted grey under 4.5:1 on their background, which is
    // hard to read at the bar's 10-11px. Nudge it toward fg just far enough;
    // themes that already pass keep their exact colour.
    function readable(colors) {
        if (!colors || !colors.muted || !colors.bg || !colors.fg) return colors;
        if (contrast(colors.muted, colors.bg) >= 4.5) return colors;
        const m = Qt.color(String(colors.muted)), f = Qt.color(String(colors.fg));
        let out = colors.muted;
        for (let k = 0.05; k <= 1.0001; k += 0.05) {
            const c = Qt.rgba(m.r + (f.r - m.r) * k, m.g + (f.g - m.g) * k, m.b + (f.b - m.b) * k, 1);
            out = c.toString();
            if (contrast(c, colors.bg) >= 4.5) break;
        }
        const copy = Object.assign({}, colors);
        copy.muted = out;
        return copy;
    }
    // Keyboard focus ring: the accent, unless it is too faint on this theme's
    // background (needs 3:1 for a non-text indicator), then the text colour.
    // Panels opened with the mouse focus their first control but keep the ring hidden
    // until a key is pressed (like CSS :focus-visible), so mouse users see no outline.
    // Panels just set `ringHidden = true` on open; it only sticks when the open came
    // from a click (a PointerSpy saw a press in the last 3 s and no key since), so a
    // panel opened from the keyboard (bar Enter, a key binding, IPC) shows the ring.
    // Any key a control handles (isActivate, keyed) or any later focus move shows it.
    property bool ringHidden: false
    property real lastKeyAt: 0
    property real lastPointerAt: 0
    property real ringHiddenAt: 0
    function keyed() { t.lastKeyAt = Date.now(); if (t.ringHidden) t.ringHidden = false; }
    function pointed() { t.lastPointerAt = Date.now(); }
    function pointerOpen() {
        const now = Date.now();
        return t.lastPointerAt > 0 && now - t.lastPointerAt < 3000 && t.lastPointerAt >= t.lastKeyAt;
    }
    onRingHiddenChanged: {
        if (!t.ringHidden) return;
        if (!t.pointerOpen()) { t.ringHidden = false; return; }
        t.ringHiddenAt = Date.now();
    }
    // A FocusRing's control got focus. The panel's own first auto-focus (right after
    // it opens) and focus moved by a click keep the ring hidden; anything later is
    // keyboard navigation (Tab, arrows) and shows it.
    function focusMoved() {
        if (!t.ringHidden) return;
        const now = Date.now();
        if (now - t.ringHiddenAt > 400 && now - t.lastPointerAt > 600) t.ringHidden = false;
    }
    readonly property color focusRing: contrast(c.accent, c.bg) >= 3 ? c.accent : c.fg
    readonly property int focusWidth: 2
    // Enter / Return / Space with no modifiers: "activate this control"
    // (Also notes the key press: every control's key handler calls this first, so
    // any key a control handles shows the focus ring.)
    function isActivate(ev) {
        t.keyed();
        return (ev.key === Qt.Key_Return || ev.key === Qt.Key_Enter || ev.key === Qt.Key_Space)
            && !ev.isAutoRepeat && !(ev.modifiers & (Qt.ControlModifier | Qt.AltModifier | Qt.MetaModifier));
    }
    // Is `item` inside `ancestor`? (Item.isAncestorOf isn't callable from QML)
    function within(ancestor, item) {
        for (let p = item; p; p = p.parent) if (p === ancestor) return true;
        return false;
    }
    // First Tab stop inside `box` (or null)
    function firstFocusable(box) {
        const it = box ? box.nextItemInFocusChain(true) : null;
        return it && within(box, it) ? it : null;
    }
    // Shift+F10 or the Menu key: open a control's context menu
    function isMenuKey(ev) {
        return ev.key === Qt.Key_Menu || (ev.key === Qt.Key_F10 && (ev.modifiers & Qt.ShiftModifier));
    }

    FileView {
        path: (Quickshell.env("XDG_CONFIG_HOME") || (Quickshell.env("HOME") + "/.config")) + "/obuntu/appearance.json"
        printErrors: false   // optional file: a missing one is normal, not log spam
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
        printErrors: false   // optional file: a missing one is normal, not log spam
        watchChanges: true
        onFileChanged: reload()
        onLoaded: {
            try {
                const parsed = JSON.parse(text());
                if (parsed && parsed.colors) t.c = t.readable(parsed.colors);
                if (parsed && parsed.appearance) t.dark = parsed.appearance !== "light";
            } catch (e) {}
        }
    }
}
