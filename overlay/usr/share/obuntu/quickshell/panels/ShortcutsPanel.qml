import Quickshell
import Quickshell.Wayland
import Quickshell.Hyprland
import Quickshell.Io
import QtQuick
import QtQuick.Layouts
import qs.controls
import qs.theme

// Keyboard Shortcuts panel (Super+K / `obuntu-hotkeys` / `qs -p /usr/share/obuntu/quickshell/shell.qml ipc call shortcuts toggle`).
// Lists the LIVE Hyprland binds (obuntu-hotkeys list --json: hyprctl binds -j + the
// "# @desc" words), grouped, searchable, with keycaps and clashes. Pick one and press
// Enter to record new keys; changes go to ~/.config/hypr/obuntu-keys.conf through the same
// CLI (set / disable / reset / add), which reloads Hyprland and rolls back on a config error.
// While recording, `obuntu-hotkeys capture-guard` puts Hyprland in an empty key mode so no
// other shortcut fires, and always switches back (done, Escape, panel closed, or 10 s).
PanelWindow {
    id: sp

    property bool open: false
    property var hk: ({ rows: [], conflicts: [], categories: [], live: true, keys_conf_sourced: true })
    property var offList: []
    property string query: ""
    property int sel: 0
    property bool kbSel: false
    property bool loading: false
    property string mode: "browse"          // browse | pick | capture | conflict | busy
    property var target: null               // row being changed, or { add: true, action }
    property var pending: null              // { combo, label } just recorded
    property var clash: null                // { combo, conflicts: [...] }
    property string toast: ""
    property bool toastBad: false
    property var actionsList: []
    property string pickQuery: ""
    property int pickSel: 0
    property int countdown: 10
    property bool guarded: false
    property string held: ""

    // AI features pinned on top, with one line on how to use each
    readonly property var quickDefs: [
        { title: "Computer use (Pilot)", hint: "Give the computer a task; watch each step and take over any time.", arg: "obuntu-computer pilot panel", tags: "computer use pilot agent" },
        { title: "Ask AI bar", hint: "Ask a question, start with ! for a command or @ to let Pilot do it.", arg: "obuntu-ai overlay", tags: "ask ai chat" },
        { title: "AI Hub", hint: "Providers, accounts, usage and routing in one place.", arg: "obuntu-ai panel", tags: "ai hub providers" },
        { title: "Voice", hint: "Tap to talk (or hold): types into the box, or does what you say.", arg: "obuntu-dictate key-down", tags: "voice dictation speak talk" },
        { title: "Obuntu AI threads", hint: "Several coding AIs at once, each in its own sandbox.", arg: "obuntu-ai threads open", tags: "threads obuntu ai coding" },
        { title: "Screenshot", hint: "Drag over a region; it is saved and copied.", arg: "obuntu-capture region", tags: "screenshot capture print screen" }
    ]

    visible: open
    anchors { top: true; bottom: true; left: true; right: true }
    color: "transparent"
    WlrLayershell.layer: WlrLayer.Overlay
    WlrLayershell.namespace: "obuntu-shortcuts"
    WlrLayershell.exclusionMode: ExclusionMode.Ignore
    WlrLayershell.keyboardFocus: dismiss.held ? WlrKeyboardFocus.OnDemand : WlrKeyboardFocus.None

    function focusedScreen() {
        const mon = Hyprland.focusedMonitor;
        const list = Quickshell.screens;
        for (let i = 0; i < list.length; i++) if (mon && list[i].name === mon.name) return list[i];
        return list.length ? list[0] : null;
    }
    function show() {
        const s = sp.focusedScreen();
        if (s) sp.screen = s;
        sp.query = "";
        sp.pendingAssign = false;
        sp.mode = "browse";
        sp.toast = "";
        sp.kbSel = false;
        sp.open = true;
        Theme.ringHidden = true;
        sp.reload();
        searchField.input.forceActiveFocus();
    }
    function hide() {
        if (sp.mode === "capture") sp.stopCapture();
        sp.open = false;
    }
    function toggle() { if (sp.open) sp.hide(); else sp.show(); }
    // "Assign keyboard shortcut…" in the launcher's options menu: the panel opens already asking for the
    // new keys for that action (command runs as an exec bind), same as Add a shortcut > pick an action.
    function assign(label, command) {
        if (!command) return;
        sp.show();
        sp.target = { add: true, action: { label: label || command, dispatcher: "exec", arg: command, category: "Your shortcuts" } };
        sp.startCapture();
        // The launcher is closing as we open (focus moves, the list reload lands): re-assert once things settle,
        // so the panel never sits in browse mode for a request that asked for key capture.
        sp.pendingAssign = true;
        assignSettle.restart();
    }
    property bool pendingAssign: false
    Timer {
        id: assignSettle
        interval: 250
        onTriggered: {
            if (!sp.pendingAssign) return;
            sp.pendingAssign = false;
            if (!sp.target || !sp.target.add || !sp.target.action) return;
            if (!sp.open) sp.show();
            if (sp.mode === "browse") sp.startCapture();
        }
    }

    IpcHandler {
        target: "shortcuts"
        function toggle(): void { sp.toggle(); }
        function open(): void { sp.show(); }
        function close(): void { sp.hide(); }
        function search(text: string): void { sp.show(); sp.query = text; searchField.text = text; }
        // Pre-filled "add a shortcut" for one launcher action: opens on the key-recording step
        function assign(label: string, command: string): void { sp.assign(label, command); }
        // For tests: "<open>|<mode>|<label>|<command>" of the shortcut being added
        function state(): string { return sp.open + "|" + sp.mode + "|" + (sp.target && sp.target.action ? sp.target.action.label + "|" + sp.target.action.arg : "|"); }
        // For tests: visible rows as "kind|label|combo"
        function rows(): string { return sp.results.map(r => r.kind + "|" + (r.label || "") + "|" + (r.combo || "")).join("\n"); }
    }

    // ---------- data ----------
    function reload() {
        sp.loading = true;
        listProc.running = false;
        listProc.running = true;
        offProc.running = false;
        offProc.running = true;
    }
    Process {
        id: listProc
        command: ["obuntu-hotkeys", "list", "--json"]
        stdout: StdioCollector {
            onStreamFinished: {
                sp.loading = false;
                try { const d = JSON.parse(this.text); if (d && d.rows) sp.hk = d; } catch (e) {}
            }
        }
    }
    Process {
        id: offProc
        command: ["obuntu-hotkeys", "disabled", "--json"]
        stdout: StdioCollector {
            onStreamFinished: { try { sp.offList = JSON.parse(this.text) || []; } catch (e) { sp.offList = []; } }
        }
    }
    Process {
        id: actProc
        command: ["obuntu-hotkeys", "actions", "--json"]
        stdout: StdioCollector {
            onStreamFinished: { try { sp.actionsList = JSON.parse(this.text) || []; } catch (e) {} }
        }
    }

    // One CLI change at a time; the exit code comes back as the last line
    property var onCliDone: null
    function cli(args, done) {
        sp.mode = "busy";
        sp.onCliDone = done;
        cliProc.command = ["sh", "-c", 'obuntu-hotkeys "$@" --json; echo "##rc=$?"', "_"].concat(args);
        cliProc.running = true;
    }
    Process {
        id: cliProc
        stdout: StdioCollector {
            onStreamFinished: {
                const t = this.text.trim();
                const m = t.match(/##rc=(\d+)\s*$/);
                const rc = m ? parseInt(m[1]) : 1;
                let res = {};
                try { res = JSON.parse(t.replace(/##rc=\d+\s*$/, "").trim().split("\n").pop()); } catch (e) {}
                const cb = sp.onCliDone;
                sp.onCliDone = null;
                if (cb) cb(rc, res || {});
            }
        }
    }
    function say(text, bad) { sp.toast = text; sp.toastBad = !!bad; toastTimer.restart(); }
    Timer { id: toastTimer; interval: 6000; onTriggered: sp.toast = "" }

    // After set / add / disable / reset
    function finished(rc, res, okText) {
        sp.mode = "browse";
        if (rc === 0 && res.ok !== false) {
            sp.say(okText + (res.sourced === false ? " (log out and in to use it)" : ""), false);
        } else if (rc === 5 || res.rolled_back) {
            sp.say("Hyprland didn't accept that, so nothing changed: " + ((res.errors || [])[0] || ""), true);
        } else {
            sp.say(res.error || "That didn't work.", true);
        }
        sp.reload();
        searchField.input.forceActiveFocus();
    }

    // ---------- list ----------
    function tagsFor(r) {
        const a = (r.arg || "") + " " + (r.dispatcher || "");
        let t = "";
        if (a.indexOf("obuntu-capture") >= 0) t += " screenshot screen capture record";
        if (a.indexOf("obuntu-computer") >= 0) t += " computer use pilot";
        if (/dictate|voice|openwhispr/.test(a)) t += " voice dictation speak";
        if (a.indexOf("obuntu-ai") >= 0) t += " ai";
        return t;
    }
    function matches(text, q) {
        if (!q) return true;
        const hay = text.toLowerCase();
        return q.split(/\s+/).every(w => hay.indexOf(w) >= 0);
    }
    function rowText(r) {
        return [r.desc, r.combo, (r.keys || []).join(" "), r.key, r.category, r.what, r.source, sp.tagsFor(r)].join(" ");
    }
    function findQuick(arg) {
        const rows = sp.hk.rows || [];
        for (let i = 0; i < rows.length; i++)
            if (!rows[i].release && rows[i].dispatcher === "exec" && rows[i].arg === arg) return rows[i];
        return null;
    }
    readonly property var results: {
        const q = sp.query.trim().toLowerCase();
        const out = [];
        const quick = [];
        for (const d of sp.quickDefs) {
            const r = sp.findQuick(d.arg);
            const text = d.title + " " + d.hint + " " + d.tags + (r ? " " + sp.rowText(r) : "");
            if (sp.matches(text, q))
                quick.push({ kind: "quick", label: d.title, sub: d.hint, row: r, def: d, combo: r ? r.combo : "", keys: r ? r.keys : [] });
        }
        if (quick.length) { out.push({ kind: "header", label: "Quick actions" }); for (const x of quick) out.push(x); }
        let cat = "";
        for (const r of (sp.hk.rows || [])) {
            if (r.release) continue;
            if (!sp.matches(sp.rowText(r), q)) continue;
            if (r.category !== cat) { cat = r.category; out.push({ kind: "header", label: cat }); }
            out.push({ kind: "bind", label: r.desc, sub: r.conflict ? "Clash: this key combo does more than one thing" : (r.changed ? "Changed by you" : (r.source_kind === "default" || r.source === "" ? "" : r.source)), row: r, combo: r.combo, keys: r.keys });
        }
        const off = sp.offList.filter(o => sp.matches(o.desc + " " + o.combo + " turned off", q));
        if (off.length) {
            out.push({ kind: "header", label: "Turned off" });
            for (const o of off) out.push({ kind: "off", label: o.desc, sub: "Turned off: Enter turns it back on", off: o, combo: o.combo, keys: o.keys });
        }
        if (!out.length) out.push({ kind: "hint", label: "No shortcut matches \"" + sp.query.trim() + "\"" });
        return out;
    }
    readonly property var current: sp.results[sp.sel] || null
    readonly property var currentRow: sp.current ? (sp.current.row || null) : null
    function selectable(i) { const r = sp.results[i]; return !!r && r.kind !== "header" && r.kind !== "hint"; }
    function firstSelectable() { for (let i = 0; i < (sp.results || []).length; i++) if (selectable(i)) return i; return 0; }
    function move(d) {
        sp.kbSel = true;
        Theme.keyed();
        let i = sp.sel;
        for (let n = 0; n < sp.results.length; n++) {
            i = Math.max(0, Math.min(sp.results.length - 1, i + d));
            if (selectable(i)) { sp.sel = i; break; }
        }
        list.positionViewAtIndex(sp.sel, ListView.Contain);
    }
    onQueryChanged: sel = firstSelectable()
    onHkChanged: if (!results || sel >= results.length || !selectable(sel)) sel = firstSelectable()

    // ---------- actions ----------
    function activate(it) {
        if (!it) return;
        if (it.kind === "off") {
            sp.cli(["enable", it.off.ident], (rc, res) => sp.finished(rc, res, "Turned back on: " + it.label));
            return;
        }
        if (it.kind === "quick" && !it.row) {
            sp.target = { add: true, action: { label: it.def.title, dispatcher: "exec", arg: it.def.arg, category: "AI & Computer use" } };
            sp.startCapture();
            return;
        }
        const r = it.row;
        if (!r) return;
        if (!r.editable) { sp.say(r.why_not || "This one can't be changed here.", true); return; }
        sp.target = r;
        sp.startCapture();
    }
    function disableCurrent() {
        const r = sp.currentRow;
        if (!r) return;
        if (!r.editable) { sp.say(r.why_not || "This one can't be changed here.", true); return; }
        sp.cli(["disable", r.id], (rc, res) => sp.finished(rc, res, "Turned off: " + r.desc));
    }
    function resetCurrent() {
        const r = sp.currentRow;
        if (!r || !r.changed) { sp.say("This shortcut already uses its default keys.", false); return; }
        sp.cli(["reset", r.id], (rc, res) => sp.finished(rc, res, "Back to the default keys: " + r.desc));
    }
    function startAdd() {
        sp.pickQuery = "";
        sp.pickSel = 0;
        sp.mode = "pick";
        if (!sp.actionsList.length) { actProc.running = false; actProc.running = true; }
        pickField.input.forceActiveFocus();
    }
    readonly property var pickResults: {
        const q = sp.pickQuery.trim().toLowerCase();
        return sp.actionsList.filter(a => sp.matches(a.label + " " + a.group + " " + a.arg, q)).slice(0, 80);
    }
    function pick(a) {
        if (!a) return;
        sp.target = { add: true, action: a };
        sp.startCapture();
    }

    // ---------- recording new keys ----------
    function startCapture() {
        sp.held = "";
        sp.countdown = 10;
        sp.guarded = false;
        sp.mode = "capture";
        sp.captureStarted = Date.now();
        Quickshell.execDetached(["obuntu-hotkeys", "capture-guard", "--timeout", "10"]);
        capTimer.restart();
        capturer.forceActiveFocus();
    }
    property double captureStarted: 0
    // The Return that chose "Assign keyboard shortcut…" in the launcher (its repeat, or its key-up arriving as a press at
    // this panel once focus moved) must never be taken as the new keys: that bound a bare Return and closed the panel.
    function strayConfirmKey(ev) {
        if (ev.isAutoRepeat) return true;
        const bare = ev.key === Qt.Key_Return || ev.key === Qt.Key_Enter;
        return bare && sp.modsOf(ev).length === 0 && Date.now() - sp.captureStarted < 600;
    }
    function stopCapture() {
        capTimer.stop();
        Quickshell.execDetached(["obuntu-hotkeys", "capture-end"]);
    }
    function cancelCapture(why) {
        if (sp.mode !== "capture") return;
        sp.stopCapture();
        sp.mode = "browse";
        if (why) sp.say(why, false);
        searchField.input.forceActiveFocus();
    }
    Timer {
        id: capTimer
        interval: 1000
        repeat: true
        onTriggered: { sp.countdown--; if (sp.countdown <= 0) sp.cancelCapture("Nothing pressed, so nothing changed."); }
    }
    // Hyprland tells us when the empty key mode starts / ends (Escape there leaves it)
    Connections {
        target: Hyprland
        function onRawEvent(event) {
            if (event.name !== "submap") return;
            if (event.data === "obuntu-keycapture") sp.guarded = true;
            else if (sp.mode === "capture" && sp.guarded) sp.cancelCapture("Cancelled.");
        }
    }
    onOpenChanged: if (!open && mode === "capture") stopCapture()
    Component.onDestruction: if (mode === "capture") stopCapture()

    function modsOf(ev) {
        const m = [];
        if (ev.modifiers & Qt.MetaModifier) m.push("SUPER");
        if (ev.modifiers & Qt.ControlModifier) m.push("CTRL");
        if (ev.modifiers & Qt.AltModifier) m.push("ALT");
        if (ev.modifiers & Qt.ShiftModifier) m.push("SHIFT");
        return m;
    }
    // xkb keycodes of the main block, for Shift+digit / Shift+punctuation (Qt reports the
    // shifted symbol, Hyprland binds the unshifted key)
    readonly property var scanNames: ({ 10: "1", 11: "2", 12: "3", 13: "4", 14: "5", 15: "6", 16: "7", 17: "8", 18: "9", 19: "0",
        20: "minus", 21: "equal", 34: "bracketleft", 35: "bracketright", 47: "semicolon", 48: "apostrophe", 49: "grave",
        51: "backslash", 59: "comma", 60: "period", 61: "slash", 94: "less" })
    function hyprKey(ev) {
        const k = ev.key;
        if (k >= Qt.Key_A && k <= Qt.Key_Z) return String.fromCharCode(k);
        if (k >= Qt.Key_F1 && k <= Qt.Key_F35) return "F" + (k - Qt.Key_F1 + 1);
        const named = {};
        named[Qt.Key_Space] = "Space"; named[Qt.Key_Return] = "Return"; named[Qt.Key_Enter] = "Return";
        named[Qt.Key_Tab] = "Tab"; named[Qt.Key_Backtab] = "Tab"; named[Qt.Key_Backspace] = "BackSpace";
        named[Qt.Key_Delete] = "Delete"; named[Qt.Key_Insert] = "Insert"; named[Qt.Key_Home] = "Home";
        named[Qt.Key_End] = "End"; named[Qt.Key_PageUp] = "Prior"; named[Qt.Key_PageDown] = "Next";
        named[Qt.Key_Left] = "Left"; named[Qt.Key_Right] = "Right"; named[Qt.Key_Up] = "Up"; named[Qt.Key_Down] = "Down";
        named[Qt.Key_Escape] = "Escape"; named[Qt.Key_Print] = "Print"; named[Qt.Key_Pause] = "Pause";
        named[Qt.Key_ScrollLock] = "Scroll_Lock"; named[Qt.Key_Menu] = "Menu";
        named[Qt.Key_VolumeUp] = "XF86AudioRaiseVolume"; named[Qt.Key_VolumeDown] = "XF86AudioLowerVolume";
        named[Qt.Key_VolumeMute] = "XF86AudioMute"; named[Qt.Key_MediaPlay] = "XF86AudioPlay";
        named[Qt.Key_MediaTogglePlayPause] = "XF86AudioPlay"; named[Qt.Key_MediaNext] = "XF86AudioNext";
        named[Qt.Key_MediaPrevious] = "XF86AudioPrev"; named[Qt.Key_MonBrightnessUp] = "XF86MonBrightnessUp";
        named[Qt.Key_MonBrightnessDown] = "XF86MonBrightnessDown"; named[Qt.Key_Calculator] = "XF86Calculator";
        if (named[k] !== undefined) return named[k];
        if (sp.scanNames[ev.nativeScanCode] !== undefined) return sp.scanNames[ev.nativeScanCode];
        if (k >= Qt.Key_0 && k <= Qt.Key_9) return String.fromCharCode(k);
        return ev.nativeScanCode > 0 ? "code:" + ev.nativeScanCode : "";
    }
    function isModifierKey(k) {
        return k === Qt.Key_Meta || k === Qt.Key_Super_L || k === Qt.Key_Super_R || k === Qt.Key_Control
            || k === Qt.Key_Alt || k === Qt.Key_Shift || k === Qt.Key_AltGr || k === Qt.Key_Hyper_L || k === Qt.Key_Hyper_R;
    }
    readonly property var modLabel: ({ SUPER: "Super", CTRL: "Ctrl", ALT: "Alt", SHIFT: "⇧ Shift" })
    function recorded(ev) {
        if (sp.mode !== "capture") return;
        const mods = sp.modsOf(ev);
        if (sp.isModifierKey(ev.key)) { sp.held = mods.map(m => sp.modLabel[m]).join(" + "); return; }
        if (ev.key === Qt.Key_Escape && mods.length === 0) { sp.cancelCapture("Cancelled."); return; }
        if (sp.strayConfirmKey(ev)) return;
        const key = sp.hyprKey(ev);
        if (!key) return;
        sp.stopCapture();
        const combo = mods.join(" ") + ", " + key;
        sp.pending = { combo: combo, label: mods.map(m => sp.modLabel[m]).concat([key]).join(" + ") };
        sp.save("");
    }
    function save(how) {
        const t = sp.target, p = sp.pending;
        if (!t || !p) { sp.mode = "browse"; return; }
        const args = t.add
            ? ["add", "--to", p.combo, "--dispatcher", t.action.dispatcher || "exec", "--arg", t.action.arg,
               "--desc", t.action.label, "--category", t.action.category || "Your shortcuts"]
            : ["set", t.id, "--to", p.combo];
        if (how) args.push("--" + how);
        const what = t.add ? t.action.label : t.desc;
        sp.cli(args, (rc, res) => {
            if (rc === 3) {
                sp.clash = { combo: res.combo || p.label, conflicts: res.conflicts || [] };
                sp.mode = "conflict";
                conflictBox.forceActiveFocus();
                return;
            }
            sp.finished(rc, res, what + ": " + p.label);
        });
    }
    readonly property bool clashLocked: !!sp.clash && sp.clash.conflicts.some(c => !c.editable)

    // Closes on Esc, a click on another monitor or app, another panel opening,
    // focus / workspace changes and password prompts (PopupDismiss).
    PopupDismiss {
        id: dismiss
        name: "ShortcutsPanel"
        active: sp.open
        screen: sp.screen
        backdrop: false            // full-screen: its own scrim takes outside clicks
        windows: [sp]
        grab: sp.mode !== "capture"
        closeOnFocusChange: sp.mode !== "capture"
        onDismissed: sp.hide()
    }

    // ---------- UI ----------
    MouseArea { anchors.fill: parent; onClicked: if (sp.mode !== "capture") sp.hide() }
    Rectangle { anchors.fill: parent; color: Theme.scrim }

    Rectangle {
        id: card
        width: Math.min(760, sp.width - 40)
        height: Math.min(sp.height - 80, 640)
        anchors.centerIn: parent
        radius: Theme.panelRadius(Theme.radiusLg)
        color: Theme.panelBg
        border.color: Theme.panelBorder
        border.width: 1
        GlassRim { shadow: true }
        MouseArea { anchors.fill: parent }
        Accessible.role: Accessible.Dialog
        Accessible.name: "Keyboard shortcuts"

        ColumnLayout {
            anchors.fill: parent
            anchors.margins: Theme.pad
            spacing: Theme.gap
            enabled: sp.mode === "browse"

            RowLayout {
                Layout.fillWidth: true
                spacing: Theme.gap
                Text { text: "Keyboard shortcuts"; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textLg; font.weight: Font.DemiBold }
                Text {
                    text: (sp.hk.rows || []).filter(r => !r.release).length + " shortcuts"
                        + ((sp.hk.conflicts || []).length ? " · " + sp.hk.conflicts.length + " clash" + (sp.hk.conflicts.length > 1 ? "es" : "") : "")
                        + (sp.hk.live === false ? " · from the config (Hyprland not reachable)" : "")
                    color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textMd
                }
                Item { Layout.fillWidth: true }
                ObButton { text: "Add shortcut…"; icon: "+"; kind: "ghost"; onClicked: sp.startAdd(); description: "Ctrl+N" }
            }
            ObField {
                id: searchField
                Layout.fillWidth: true
                icon: "󰍉"
                placeholder: "Search: computer use, screenshot, Print, Super+K…"
                accessibleName: "Search shortcuts"
                onTextChanged: sp.query = text
                input.Keys.onPressed: ev => {
                    const ctrl = ev.modifiers & Qt.ControlModifier;
                    if (ev.key === Qt.Key_Escape) { if (sp.query) searchField.text = ""; else sp.hide(); ev.accepted = true; }
                    else if (ev.key === Qt.Key_Down) { sp.move(1); ev.accepted = true; }
                    else if (ev.key === Qt.Key_Up) { sp.move(-1); ev.accepted = true; }
                    else if (ev.key === Qt.Key_PageDown) { sp.move(8); ev.accepted = true; }
                    else if (ev.key === Qt.Key_PageUp) { sp.move(-8); ev.accepted = true; }
                    else if (ev.key === Qt.Key_Return || ev.key === Qt.Key_Enter) { Theme.keyed(); sp.activate(sp.current); ev.accepted = true; }
                    else if (ctrl && ev.key === Qt.Key_D) { sp.disableCurrent(); ev.accepted = true; }
                    else if (ctrl && ev.key === Qt.Key_R) { sp.resetCurrent(); ev.accepted = true; }
                    else if (ctrl && ev.key === Qt.Key_N) { sp.startAdd(); ev.accepted = true; }
                }
            }
            Text {
                visible: sp.hk.keys_conf_sourced === false && (sp.hk.rows || []).length > 0
                Layout.fillWidth: true
                wrapMode: Text.WordWrap
                text: "Your first change also adds obuntu-keys.conf to hyprland.conf, so changes stick."
                color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.text
            }

            ListView {
                id: list
                Layout.fillWidth: true
                Layout.fillHeight: true
                clip: true
                boundsBehavior: Flickable.StopAtBounds
                model: sp.results
                Accessible.role: Accessible.List
                Accessible.name: "Shortcuts"
                delegate: Item {
                    id: rowItem
                    required property var modelData
                    required property int index
                    readonly property bool isHeader: modelData.kind === "header" || modelData.kind === "hint"
                    readonly property bool isSel: index === sp.sel
                    readonly property var r: modelData.row || null
                    width: ListView.view.width
                    height: isHeader ? 30 : (modelData.sub ? 46 : 36)
                    Accessible.role: isHeader ? Accessible.Heading : Accessible.ListItem
                    Accessible.name: (modelData.label || "") + (modelData.combo ? ", " + modelData.combo : "")
                    Accessible.description: modelData.sub || ""
                    Accessible.selected: isSel

                    Text {
                        visible: rowItem.isHeader
                        anchors.left: parent.left; anchors.leftMargin: 8
                        anchors.bottom: parent.bottom; anchors.bottomMargin: 6
                        text: modelData.label
                        color: Theme.c.muted
                        font.family: Theme.font; font.pixelSize: Theme.textMd; font.weight: Font.DemiBold
                    }
                    Rectangle {
                        visible: !rowItem.isHeader
                        anchors.fill: parent
                        radius: Theme.radiusSm
                        color: rowItem.isSel ? Theme.alpha(Theme.c.fg, 0.08) : (rowMa.containsMouse ? Theme.alpha(Theme.c.fg, 0.04) : "transparent")
                        border.width: rowItem.isSel && sp.kbSel && !Theme.ringHidden ? Theme.focusWidth : 0
                        border.color: Theme.focusRing
                    }
                    RowLayout {
                        visible: !rowItem.isHeader
                        anchors.fill: parent
                        anchors.leftMargin: 10
                        anchors.rightMargin: 10
                        spacing: 10
                        ColumnLayout {
                            Layout.fillWidth: true
                            spacing: 1
                            Text {
                                Layout.fillWidth: true
                                text: modelData.label || ""
                                color: modelData.kind === "off" ? Theme.c.muted : Theme.c.fg
                                font.family: Theme.font; font.pixelSize: Theme.text
                                font.weight: modelData.kind === "quick" ? Font.DemiBold : Font.Normal
                                font.strikeout: modelData.kind === "off"
                                elide: Text.ElideRight
                            }
                            Text {
                                Layout.fillWidth: true
                                visible: !!modelData.sub
                                text: modelData.sub || ""
                                color: rowItem.r && rowItem.r.conflict ? Theme.yellowText : Theme.c.muted
                                font.family: Theme.font; font.pixelSize: Theme.textMd
                                elide: Text.ElideRight
                            }
                        }
                        Text {
                            visible: modelData.kind === "quick" && !rowItem.r
                            text: "No shortcut yet: Enter to add one"
                            color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textMd
                        }
                        Row {
                            spacing: 4
                            Repeater {
                                model: modelData.keys || []
                                delegate: Rectangle {
                                    required property var modelData
                                    width: Math.max(22, capTxt.implicitWidth + 12)
                                    height: 22
                                    radius: 5
                                    color: Theme.c.surface
                                    border.color: rowItem.r && rowItem.r.conflict ? Theme.c.yellow : Theme.c.border
                                    border.width: 1
                                    Text {
                                        id: capTxt
                                        anchors.centerIn: parent
                                        text: parent.modelData
                                        color: Theme.c.fg
                                        font.family: Theme.font; font.pixelSize: Theme.textMd
                                    }
                                }
                            }
                        }
                    }
                    MouseArea {
                        id: rowMa
                        anchors.fill: parent
                        enabled: !rowItem.isHeader
                        hoverEnabled: true
                        cursorShape: Qt.PointingHandCursor
                        onClicked: { Theme.pointed(); sp.kbSel = false; sp.sel = rowItem.index; }
                        onDoubleClicked: sp.activate(rowItem.modelData)
                    }
                }
            }

            // Selected shortcut: what you can do with it
            Rectangle { Layout.fillWidth: true; implicitHeight: 1; color: Theme.c.border }
            RowLayout {
                Layout.fillWidth: true
                spacing: Theme.gap
                Text {
                    Layout.fillWidth: true
                    elide: Text.ElideRight
                    color: sp.toast ? (sp.toastBad ? Theme.redText : Theme.c.fg) : Theme.c.muted
                    font.family: Theme.font; font.pixelSize: Theme.textMd
                    text: sp.toast !== "" ? sp.toast
                        : sp.loading ? "Reading your shortcuts…"
                        : sp.currentRow && !sp.currentRow.editable ? sp.currentRow.why_not
                        : sp.currentRow ? (sp.currentRow.what + (sp.currentRow.source ? " · " + sp.currentRow.source : ""))
                        : "↑↓ pick · Enter change · Ctrl+D turn off · Ctrl+R reset · Ctrl+N add · Esc close"
                }
                ObButton {
                    text: sp.current && sp.current.kind === "off" ? "Turn on" : (sp.current && sp.current.kind === "quick" && !sp.currentRow ? "Add shortcut" : "Change shortcut")
                    kind: "primary"
                    enabled_: !!sp.current && (sp.current.kind === "off" || (sp.current.kind === "quick" && !sp.currentRow) || (!!sp.currentRow && sp.currentRow.editable))
                    description: "Enter"
                    onClicked: sp.activate(sp.current)
                }
                ObButton {
                    text: "Turn off"
                    enabled_: !!sp.currentRow && sp.currentRow.editable
                    description: "Ctrl+D"
                    onClicked: sp.disableCurrent()
                }
                ObButton {
                    text: "Reset to default"
                    enabled_: !!sp.currentRow && sp.currentRow.changed
                    description: "Ctrl+R"
                    onClicked: sp.resetCurrent()
                }
            }
        }

        // ---------- modal sheets over the list ----------
        Rectangle {
            anchors.fill: parent
            radius: card.radius
            visible: sp.mode !== "browse"
            color: Theme.alpha(Theme.c.bg, 0.94)
            MouseArea { anchors.fill: parent }
        }

        // Recording
        FocusScope {
            id: capturer
            anchors.centerIn: parent
            width: 460; height: 190
            visible: sp.mode === "capture"
            Keys.onPressed: ev => { ev.accepted = true; sp.recorded(ev); }
            Keys.onReleased: ev => { ev.accepted = true; if (sp.isModifierKey(ev.key)) sp.held = sp.modsOf(ev).map(m => sp.modLabel[m]).join(" + "); }
            Accessible.role: Accessible.Dialog
            Accessible.name: "Press the new keys"
            ColumnLayout {
                anchors.centerIn: parent
                spacing: 10
                Text {
                    Layout.alignment: Qt.AlignHCenter
                    text: sp.target ? (sp.target.add ? sp.target.action.label : sp.target.desc) : ""
                    color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.text
                }
                Text {
                    Layout.alignment: Qt.AlignHCenter
                    text: sp.held !== "" ? sp.held + " + …" : "Press the new keys…"
                    color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textXl; font.weight: Font.DemiBold
                }
                Text {
                    Layout.alignment: Qt.AlignHCenter
                    text: "Esc to cancel · " + sp.countdown + " s" + (sp.guarded ? "" : " · other shortcuts may still run")
                    color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textMd
                }
            }
        }

        // Clash: Swap / Replace / Cancel
        FocusScope {
            id: conflictBox
            anchors.centerIn: parent
            width: Math.min(520, card.width - 40); height: clashCol.implicitHeight + 20
            visible: sp.mode === "conflict"
            Keys.onEscapePressed: { sp.mode = "browse"; searchField.input.forceActiveFocus(); }
            onVisibleChanged: if (visible) swapBtn.forceActiveFocus()
            ColumnLayout {
                id: clashCol
                anchors.fill: parent
                spacing: 12
                Text {
                    Layout.fillWidth: true
                    wrapMode: Text.WordWrap
                    text: sp.clash ? sp.clash.combo + " is already used by " + sp.clash.conflicts.map(c => "“" + c.desc + "”").join(" and ") + "." : ""
                    color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textLg
                }
                Text {
                    Layout.fillWidth: true
                    wrapMode: Text.WordWrap
                    text: sp.clashLocked ? "That one is set in a file read after your changes, so pick other keys."
                        : (sp.target && sp.target.add ? "Replace turns the other one off." : "Swap gives it your old keys. Replace turns it off.")
                    color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.text
                }
                RowLayout {
                    spacing: Theme.gap
                    ObButton { id: swapBtn; text: "Swap"; kind: "primary"; visible: !sp.clashLocked && !(sp.target && sp.target.add); onClicked: sp.save("swap") }
                    ObButton { text: "Replace"; kind: "danger"; visible: !sp.clashLocked; onClicked: sp.save("replace") }
                    ObButton { text: "Try other keys"; visible: true; onClicked: sp.startCapture() }
                    ObButton { text: "Cancel"; kind: "ghost"; onClicked: { sp.mode = "browse"; searchField.input.forceActiveFocus(); } }
                }
            }
        }

        // Add shortcut for…: pick an action
        ColumnLayout {
            anchors.fill: parent
            anchors.margins: Theme.pad
            visible: sp.mode === "pick"
            spacing: Theme.gap
            Text { text: "Add a shortcut for…"; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textLg; font.weight: Font.DemiBold }
            ObField {
                id: pickField
                Layout.fillWidth: true
                icon: "󰍉"
                placeholder: "Search actions, menu items and apps"
                onTextChanged: { sp.pickQuery = text; sp.pickSel = 0; }
                input.Keys.onPressed: ev => {
                    Theme.keyed();
                    if (ev.key === Qt.Key_Escape) { sp.mode = "browse"; searchField.input.forceActiveFocus(); ev.accepted = true; }
                    else if (ev.key === Qt.Key_Down) { sp.pickSel = Math.min(sp.pickResults.length - 1, sp.pickSel + 1); pickList.positionViewAtIndex(sp.pickSel, ListView.Contain); ev.accepted = true; }
                    else if (ev.key === Qt.Key_Up) { sp.pickSel = Math.max(0, sp.pickSel - 1); pickList.positionViewAtIndex(sp.pickSel, ListView.Contain); ev.accepted = true; }
                    else if (ev.key === Qt.Key_Return || ev.key === Qt.Key_Enter) { sp.pick(sp.pickResults[sp.pickSel]); ev.accepted = true; }
                }
            }
            ListView {
                id: pickList
                Layout.fillWidth: true
                Layout.fillHeight: true
                clip: true
                model: sp.pickResults
                delegate: Rectangle {
                    required property var modelData
                    required property int index
                    width: ListView.view.width
                    height: 40
                    radius: Theme.radiusSm
                    color: index === sp.pickSel ? Theme.alpha(Theme.c.fg, 0.08) : "transparent"
                    ColumnLayout {
                        anchors.fill: parent
                        anchors.leftMargin: 10
                        spacing: 0
                        Text { text: modelData.label; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.text; elide: Text.ElideRight; Layout.fillWidth: true }
                        Text { text: modelData.group; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textMd }
                    }
                    MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: sp.pick(modelData) }
                }
            }
        }

        Text {
            anchors.centerIn: parent
            visible: sp.mode === "busy"
            text: "Saving and reloading Hyprland…"
            color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.text
        }
    }
}
