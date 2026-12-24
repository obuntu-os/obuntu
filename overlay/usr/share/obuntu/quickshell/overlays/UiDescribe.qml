import Quickshell
import Quickshell.Io
import Quickshell.Wayland   // without it w.WlrLayershell is undefined below: every window was "quickshell"
import QtQuick

// Obuntu's own UI, described for agents: `qs -p shell.qml ipc call ui describe` returns JSON listing every
// visible shell window (layer namespace, screen, size) and its controls (role, name, stable id,
// rect inside the window, state). Layer-shell surfaces give no usable accessibility tree, so
// computer/perception.py merges this as its first element source ("obuntu-ui"), placing each
// window with `hyprctl layers` (namespace + size).
//
// Never described: the Pilot HUD and approval card (an AI must never press Approve), script
// forms (they confirm what a script is about to do) and the screensaver. Password fields and key/token fields never carry their text.
Scope {
    id: ui

    readonly property var skipNamespaces: ["obuntu-computer-hud", "obuntu-screensaver", "obuntu-panel-backdrop", "obuntu-form"]
    readonly property int maxControls: 120

    // Accessible.Role -> short role names (the ones Obuntu's controls use)
    readonly property var roleNames: ({
        [Accessible.Button]: "button", [Accessible.CheckBox]: "check box", [Accessible.RadioButton]: "radio button",
        [Accessible.EditableText]: "entry", [Accessible.PageTab]: "page tab", [Accessible.PageTabList]: "tab list",
        [Accessible.MenuItem]: "menu item", [Accessible.PopupMenu]: "menu", [Accessible.ListItem]: "list item",
        [Accessible.List]: "list", [Accessible.Slider]: "slider", [Accessible.ComboBox]: "combo box",
        [Accessible.Link]: "link", [Accessible.SpinBox]: "spin button", [Accessible.ProgressBar]: "progress bar",
        [Accessible.StaticText]: "label", [Accessible.Heading]: "heading", [Accessible.AlertMessage]: "alert",
        [Accessible.Dialog]: "dialog", [Accessible.Grouping]: "group", [Accessible.Window]: "window"
    })
    readonly property var interactive: ["button", "check box", "radio button", "entry", "page tab", "menu item",
                                        "list item", "slider", "combo box", "link", "spin button"]

    function isWindow(o) {
        return !!o && o.contentItem !== undefined && o.visible !== undefined && o.implicitWidth !== undefined;
    }
    // shell.qml hands over its windows: PanelWindow roots, Scopes exposing `uiWindow`, Variants.
    property var roots: []
    property var variantRoots: []
    function windows() {
        const out = [];
        function take(o) {
            if (!o) return;
            if (ui.isWindow(o)) out.push(o);
            else if (o.uiWindow) out.push(o.uiWindow);
        }
        for (const r of ui.roots) take(r);
        for (const v of ui.variantRoots) {
            try { for (let i = 0; i < v.instances.length; i++) take(v.instances[i]); } catch (e) {}
        }
        return out;
    }
    function nsOf(w) {
        let ns = "";
        try { ns = w.WlrLayershell.namespace || ""; } catch (e) {}
        if (!ns && w.stubName !== undefined) ns = w.stubName;   // offscreen test stand-in
        return ns || "quickshell";
    }
    function firstText(it, depth) {
        if (!it || depth > 6 || !it.visible) return "";
        if (it.text !== undefined && typeof it.text === "string" && it.text.trim() && it.echoMode === undefined)
            return it.text.trim();
        for (let k = 0; k < (it.children || []).length; k++) {
            const t = ui.firstText(it.children[k], depth + 1);
            if (t) return t;
        }
        return "";
    }
    // icon-font glyphs (Nerd Font private-use code points) mean nothing to a model
    function clean(s) { return String(s || "").replace(/[\uE000-\uF8FF]|[\uDB80-\uDBFF][\uDC00-\uDFFF]/g, "").replace(/\s+/g, " ").replace(/[ ,]+$/, "").trim(); }
    function hasKeyboard(it) {
        try { return !!it.Window.active; } catch (e) { return false; }
    }
    function slug(s) { return String(s || "").toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "").slice(0, 40); }
    function secretish(name) { return /pass(word|phrase)|token|secret|api.?key|pre-?shared|\bpin\b|\bkey\b/i.test(name || ""); }

    function controlsOf(w, ns) {
        const out = [], ids = {};
        const W = w.width, H = w.height;
        function add(it, role, name, extra) {
            if (out.length >= ui.maxControls) return;
            const p = it.mapToItem(null, 0, 0);
            const x = Math.round(p.x), y = Math.round(p.y), cw = Math.round(it.width), ch = Math.round(it.height);
            if (cw < 4 || ch < 4 || x + cw <= 0 || y + ch <= 0 || x >= W || y >= H) return;   // scrolled away
            for (const c of out) if (c.x === x && c.y === y && c.w === cw && c.h === ch) return;  // same box
            let base = it.objectName || (ns.replace(/^obuntu-/, "") + "/" + role.replace(/ /g, "-") + "/" + ui.slug(ui.clean(name)));
            ids[base] = (ids[base] || 0) + 1;
            const id = ids[base] > 1 ? base + "#" + ids[base] : base;
            out.push(Object.assign({ id: id, role: role, name: ui.clean(name).slice(0, 80), x: x, y: y, w: cw, h: ch }, extra || {}));
        }
        function visible(it) { return it.visible && it.opacity > 0.01 && it.width > 0 && it.height > 0; }
        function walk(it, depth, covered) {
            if (!it || depth > 60 || !visible(it) || out.length >= ui.maxControls) return;
            let role = "", name = "";
            try {
                if (!it.Accessible.ignored) {
                    role = ui.roleNames[it.Accessible.role] || "";
                    name = it.Accessible.name || "";
                }
            } catch (e) {}
            let took = false;
            const extra = {};
            if (it.checked !== undefined && typeof it.checked === "boolean") extra.checked = it.checked;
            // what an agent reads instead of the accessible name, where that holds something personal (Wi-Fi name)
            if (typeof it.uiName === "string" && it.uiName) name = it.uiName;
            // a row's current state (launcher toggles: "On" / "Off"), set by the item as uiState
            if (typeof it.uiState === "string" && it.uiState.trim()) extra.state = ui.clean(it.uiState).slice(0, 40);
            // focused = this control gets the next key press: it has focus AND its layer holds the keyboard
            if (it.activeFocus && ui.hasKeyboard(it)) extra.focused = true;
            if (role && (ui.interactive.indexOf(role) >= 0 || (name && role !== "group" && role !== "window" && role !== "dialog" && role !== "list"))) {
                if (role === "entry") {
                    extra.editable = true;
                    let pw = false;
                    try { pw = it.Accessible.passwordEdit || it.echoMode === TextInput.Password; } catch (e) {}
                    if (pw || ui.secretish(name)) extra.sensitive = true;
                    else if (typeof it.text === "string" && it.text) extra.value = it.text.slice(0, 60);
                }
                if (ui.interactive.indexOf(role) >= 0 || role === "label" || role === "heading" || role === "alert") {
                    add(it, role, name || ui.firstText(it, 0), extra);
                    took = ui.interactive.indexOf(role) >= 0;
                }
            } else if (!covered && it.cursorPosition !== undefined && it.echoMode !== undefined && !it.readOnly) {
                // a text field without accessible info
                const pw = it.echoMode === TextInput.Password;
                add(it, "entry", "", Object.assign(extra, pw ? { editable: true, sensitive: true } : { editable: true }));
                took = true;
            } else if (!covered && it.acceptedButtons !== undefined && it.enabled && it.parent) {
                // a bare MouseArea: name it from what it covers (dock icons, bar items)
                const par = it.parent;
                let pn = "";
                try { pn = par.Accessible.name || ""; } catch (e) {}
                pn = pn || par.tooltip || par.toolTip || par.label || ui.firstText(par, 0) || par.objectName || "";
                // skip click-catchers (a backdrop or whole-row area) and icon-font-only names
                const big = it.width * it.height > 0.35 * W * H;
                if (pn && !big && /[A-Za-z0-9]/.test(ui.clean(pn))) { add(it, "button", pn, extra); took = true; }
            }
            for (let k = 0; k < (it.children || []).length; k++) walk(it.children[k], depth + 1, covered || took);
        }
        walk(w.contentItem, 0, false);
        return out;
    }

    function describe() {
        const wins = [];
        for (const w of ui.windows()) {
            if (!w.visible || w.width < 2 || w.height < 2) continue;
            const ns = ui.nsOf(w);
            if (ui.skipNamespaces.indexOf(ns) >= 0) continue;
            let screen = "";
            try { screen = w.screen ? w.screen.name : ""; } catch (e) {}
            const controls = ui.controlsOf(w, ns);
            if (!controls.length) continue;
            let kb = false;
            try { kb = !!w.contentItem.Window.active; } catch (e) {}
            wins.push({ ns: ns, screen: screen, w: Math.round(w.width), h: Math.round(w.height), keyboard: kb, controls: controls });
        }
        return { version: 1, ts: Date.now() / 1000, windows: wins };
    }

    IpcHandler {
        target: "ui"
        function describe(): string { return JSON.stringify(ui.describe()); }
    }
}
