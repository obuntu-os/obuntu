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

    // Glass surfaces: a theme's optional [glass] table (obuntu-theme-set cleans it and leaves it out in Quiet
    // power mode or with Reduce transparency). null = solid surfaces, and every token below is then exactly
    // the plain colour, radius or border the surfaces always had.
    property var glass: null
    readonly property bool isGlass: !!t.glass
    readonly property color panelBg: t.isGlass ? t.alpha(c.bg, t.glass.panel_opacity) : c.bg     // panels, dialogs, menus
    readonly property color barBg: t.isGlass ? t.alpha(c.bg, t.glass.bar_opacity) : c.bg         // top bar, dock
    readonly property color windowBg: t.isGlass ? t.alpha(c.bg, t.glass.window_opacity) : c.bg   // Obuntu's own windows
    // Something that opens over other text in the same window: the blur can't reach that text, so nearly solid
    readonly property color sheetBg: t.isGlass ? t.alpha(c.bg, 0.97) : c.bg
    readonly property color panelBorder: t.isGlass ? t.glassLight(0.2) : c.border                // GlassRim draws the bright part
    // Radius of a panel / of a menu or strip whose plain radius is n
    function panelRadius(n) { return t.isGlass ? t.glass.radius : n; }
    function menuRadius(n) { return t.isGlass ? Math.round(t.glass.radius * 0.64) : n; }
    // White light at a share of the theme's edge strength
    function glassLight(share) { return Qt.rgba(1, 1, 1, t.isGlass ? Math.min(1, t.glass.edge * share) : 0); }
    // The hardest thing a glass panel can end up on: white behind a dark theme (dimmed by the blur's
    // brightness), black behind a light one. Text colours are checked against it.
    function glassWorst(colors, glass, isDark) {
        const q = Qt.color(String(colors.bg)), a = Math.min(glass.panel_opacity, glass.bar_opacity);
        const w = isDark ? Math.min(1, glass.blur_brightness) * (1 - a) : 0;
        return Qt.rgba(q.r * a + w, q.g * a + w, q.b * a + w, 1);
    }
    // shell.json -> the palette the shell uses. On glass, cards and hairlines are see-through too.
    function palette(parsed) {
        const g = parsed.glass, isDark = parsed.appearance !== "light";
        if (!g) return t.readable(parsed.colors);
        const out = Object.assign({}, t.readable(parsed.colors, t.glassWorst(parsed.colors, g, isDark)));
        out.surface = t.alpha(out.surface, g.card_opacity).toString();
        out.border = t.alpha(out.fg, 0.16).toString();
        return out;
    }

    // Typography: UI text in Inter, glyph icons and code in JetBrains Mono (Nerd Font).
    // Your picks from Appearance > Fonts (obuntu-font) override them.
    property string font: "Inter"
    property string mono: "JetBrains Mono"
    readonly property int textXs: 10       // captions, key hints
    readonly property int textSm: 11       // secondary lines, chips, section labels
    readonly property int textMd: 12       // compact body (dense lists, tables)
    readonly property int text: 13         // body
    readonly property int textLg: 15       // panel titles
    readonly property int textXl: 20       // big numbers
    readonly property int textDisplay: 26  // hero numbers (battery, score)
    // Glyph (icon font) sizes
    readonly property int iconSm: 13
    readonly property int icon: 16
    readonly property int iconLg: 20

    // Spacing scale (4 px grid). `gap` / `pad` below are the common picks.
    readonly property int space1: 4
    readonly property int space2: 8
    readonly property int space3: 12
    readonly property int space4: 16
    readonly property int space5: 24

    // Shape & spacing
    readonly property int radiusXs: 4      // chips, tags, small bars
    readonly property int radiusSm: 6      // buttons' inner pieces, inputs, rows
    readonly property int radiusMd: 8      // rows, buttons, inputs
    readonly property int radius: 10       // cards
    readonly property int radiusLg: 14     // panels, windows
    readonly property int gap: 8
    readonly property int pad: 14
    readonly property int rowH: 36
    readonly property int controlH: 32     // buttons, inputs
    readonly property int chipH: 24        // pills and tags
    // Panel widths: three only. Narrow = a calendar-sized popup, default = most panels, wide = lists with two columns or long rows.
    readonly property int panelNarrow: 300
    readonly property int panelW: 340
    readonly property int panelWide: 400

    // Motion. Reduced motion (appearance.json "reduce_motion": true, set by
    // `obuntu-toggle animations` or OBUNTU_REDUCE_MOTION=1) makes every duration 0,
    // so anything bound to these snaps instead of animating. Loading spinners and
    // the listening indicator use `slow` / `pulse` and stop when it is on.
    property bool reduceMotion: false
    readonly property int fast: reduceMotion ? 0 : 110      // hover, press, colour changes
    readonly property int normal: reduceMotion ? 0 : 180    // toggles, open/close fades
    readonly property int slow: reduceMotion ? 0 : 280      // panel slide, larger moves
    readonly property int pulse: reduceMotion ? 0 : 1400    // one breathing cycle (live indicators)
    readonly property int easing: Easing.OutCubic           // the one curve for everything

    // Interactive states, one vocabulary for every control: hover and the keyboard
    // cursor share a fill, selected is the accent tint, pressed is a step deeper.
    readonly property real hoverAlpha: 0.08
    readonly property real selectedAlpha: 0.13
    readonly property real activeAlpha: 0.18
    readonly property real pressAlpha: 0.22
    readonly property real disabledOpacity: 0.45

    // Text colour for a filled colour (accent button, danger button, chip): white or
    // near-black, whichever reads better. Bright accents (acid green) get dark text.
    function onColor(fill) {
        const w = "#ffffff", k = "#0b0e14";
        return contrast(w, fill) >= contrast(k, fill) ? w : k;
    }
    readonly property color onAccent: onColor(c.accent)
    readonly property color onRed: onColor(c.red)

    // Overlay backdrop dim
    readonly property color scrim: Qt.rgba(0, 0, 0, t.isGlass ? 0.2 : t.dark ? 0.45 : 0.25)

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
    // hard to read at the bar's 10-11px. Panels and cards sit on `surface`, so the
    // check is against the lower of bg and surface. Nudge muted toward fg just far
    // enough; themes that already pass keep their exact colour.
    // `behind` (optional) is one more background to check against.
    function readable(colors, behind) {
        if (!colors || !colors.muted || !colors.bg || !colors.fg) return colors;
        const worst = m => Math.min(contrast(m, colors.bg), colors.surface ? contrast(m, colors.surface) : 99, behind ? contrast(m, behind) : 99);
        if (worst(colors.muted) >= 4.5) return colors;
        const m = Qt.color(String(colors.muted)), f = Qt.color(String(colors.fg));
        let out = colors.muted;
        for (let k = 0.05; k <= 1.0001; k += 0.05) {
            const c = Qt.rgba(m.r + (f.r - m.r) * k, m.g + (f.g - m.g) * k, m.b + (f.b - m.b) * k, 1);
            out = c.toString();
            if (worst(c) >= 4.5) break;
        }
        const copy = Object.assign({}, colors);
        copy.muted = out;
        return copy;
    }
    // A status colour (red / yellow / green) as TEXT: bright yellow or green that works on a
    // dark card is unreadable on a light one. Shades the colour until
    // it reaches 4.5:1 on both bg and surface (shaded, so green stays green); colours that already pass stay as themed.
    // Use these for words and glyphs; keep Theme.c.* for dots, bars and fills.
    function textTone(col) {
        const bg = c.bg, sf = c.surface || c.bg;
        const gw = t.isGlass ? t.glassWorst(c, t.glass, t.dark) : bg;
        const worst = x => Math.min(contrast(x, bg), contrast(x, sf), contrast(x, gw));
        const m = Qt.color(String(col));
        if (worst(m) >= 4.5) return m;
        // shade toward black on a light theme, white on a dark one: the hue stays recognisable
        const e = luminance(bg) > 0.4 ? 0 : 1;
        let out = m;
        for (let k = 0.04; k <= 1.0001; k += 0.04) {
            out = Qt.rgba(m.r + (e - m.r) * k, m.g + (e - m.g) * k, m.b + (e - m.b) * k, 1);
            if (worst(out) >= 4.5) break;
        }
        return out;
    }
    readonly property color redText: textTone(c.red)
    readonly property color yellowText: textTone(c.yellow)
    readonly property color greenText: textTone(c.green)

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
    // First Tab stop inside `box` (or null). A control with `notFirst: true` is passed over: an Enter meant
    // for something else must not reach it the moment a panel opens. Tab still gets there.
    function firstFocusable(box) {
        let it = box ? box.nextItemInFocusChain(true) : null;
        const start = it;
        while (it && it.notFirst === true && within(box, it)) {
            it = it.nextItemInFocusChain(true);
            if (it === start) return null;
        }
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
                t.reduceMotion = !!(p && p.reduce_motion) || Quickshell.env("OBUNTU_REDUCE_MOTION") === "1";
            } catch (e) {}
        }
        onLoadFailed: { t.font = "Inter"; t.mono = "JetBrains Mono"; t.reduceMotion = Quickshell.env("OBUNTU_REDUCE_MOTION") === "1"; }
    }

    FileView {
        path: (Quickshell.env("XDG_CONFIG_HOME") || (Quickshell.env("HOME") + "/.config")) + "/obuntu/current/shell.json"
        printErrors: false   // optional file: a missing one is normal, not log spam
        watchChanges: true
        onFileChanged: reload()
        onLoaded: {
            try {
                const parsed = JSON.parse(text());
                if (parsed && parsed.appearance) t.dark = parsed.appearance !== "light";
                if (parsed && parsed.colors) { t.glass = parsed.glass || null; t.c = t.palette(parsed); }
            } catch (e) {}
        }
    }
}
