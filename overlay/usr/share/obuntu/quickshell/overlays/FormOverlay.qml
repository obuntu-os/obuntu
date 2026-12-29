import Quickshell
import Quickshell.Wayland
import Quickshell.Io
import Quickshell.Hyprland
import QtQuick
import QtQuick.Layouts
import qs.controls
import qs.theme

// Native question/settings form for any Obuntu script: replaces `read -p` in a terminal.
//   obuntu-form '<json spec>'   (see /usr/local/bin/obuntu-form)
// Spec: { title, text, icon, ok, cancel, danger, result: "<path>",
//         fields: [{ id, type: text|password|number|choice|toggle|info, label, value,
//                    options: ["a", {value, label, hint}], placeholder, help }],
//         buttons: [{ id, label, kind }] }   // more answers, shown between Cancel and OK
// Writes {"ok": true, "button": "ok"|<id>, "values": {...}} or {"ok": false} to `result`.
PanelWindow {
    id: form

    property var spec: null
    property var values: ({})
    property string filter: ""
    readonly property bool open: spec !== null
    // Outside clicks close an untouched form; once anything was typed or changed they
    // only show a hint, so a stray click never throws the answers away.
    property string pristine: ""
    property bool discardHint: false
    property bool grabArm: true
    readonly property bool dirty: open && (filter !== "" || JSON.stringify(values) !== pristine)
    // A password form (or one that asks to stay) never closes on an outside click: clicking away to
    // check something must not throw away a polkit / sudo request (it would be refused as "dismissed").
    readonly property bool sticky: !!(spec && (spec.keep_open || (spec.fields || []).some(f => f && f.type === "password")))
    function outsideClick() {
        if (!form.dirty && !form.sticky) { form.finish(false); return; }
        form.discardHint = true;
        hintTimer.restart();
    }
    Timer { id: hintTimer; interval: 4000; onTriggered: form.discardHint = false }
    HyprlandFocusGrab {
        windows: [form]
        active: form.shown && form.grabArm
        onCleared: {
            form.outsideClick();
            if (form.open) { form.grabArm = false; Qt.callLater(() => form.grabArm = true); }   // still open: re-arm
        }
    }
    readonly property var fields: (spec && spec.fields) || []
    // spec.icon is a glyph, or one of these names (callers outside the shell can't type Nerd Font glyphs);
    // an unknown plain word is not drawn as text
    readonly property var iconNames: ({ lock: "󰌾", key: "󰌋", password: "󰌋", warning: "󰀦", info: "󰋼", question: "󰘥",
                                        phone: "󰏲", shield: "󰒃", usb: "󰕓", trash: "󰆴", download: "󰇚" })
    readonly property string iconGlyph: {
        const i = spec && spec.icon ? String(spec.icon) : "";
        if (i === "") return "";
        if (iconNames[i] !== undefined) return iconNames[i];
        return /^[A-Za-z0-9_-]+$/.test(i) ? "" : i;
    }
    // A form whose only question is one choice (e.g. "Add a VPN: pick a type")
    // commits on the first click / Enter / Space: no separate OK press.
    // Off for danger forms, or with "quick_pick": false in the spec.
    readonly property bool quickPick: {
        if (!spec || spec.danger || spec.quick_pick === false) return false;
        const live = fields.filter(f => f.type !== "info");
        return live.length === 1 && live[0].type === "choice";
    }
    function pick(id, value) {
        form.setValue(id, value);
        if (form.quickPick) form.finish(true);
    }

    // A password prompt (polkit, keyring, pinentry) always wins: the form hides and
    // lets go of the keyboard while it is up, then comes back with its answers intact.
    readonly property bool shown: open && !FocusGuard.authOpen
    readonly property bool exclusive: true         // other panels close when it shows
    onShownChanged: if (shown) { FocusGuard.popupOpened(form); focusRetry.step = 0; focusRetry.restart(); }
    visible: shown
    anchors { top: true; bottom: true; left: true; right: true }
    color: "transparent"
    exclusionMode: ExclusionMode.Ignore
    WlrLayershell.layer: WlrLayer.Overlay
    WlrLayershell.namespace: "obuntu-form"
    // Pending answers wait: the lock screen (and the moment after unlocking) is not interrupted
    WlrLayershell.keyboardFocus: (shown && !FocusGuard.keysBlocked) ? WlrKeyboardFocus.Exclusive : WlrKeyboardFocus.None

    function optsOf(f) {
        return (f.options || []).map(o => typeof o === "object" ? o : ({ value: String(o), label: String(o) }));
    }

    function show(json) {
        let s;
        // obuntu-form sends "b64:<base64 utf-8 JSON>" (qs's argument parser rejects raw JSON)
        try {
            const raw = json.startsWith("b64:") ? decodeURIComponent(escape(Qt.atob(json.slice(4)))) : json;
            s = JSON.parse(raw);
        } catch (e) { return; }
        if (form.spec) form.finish(false);          // one form at a time
        const v = {};
        for (const f of (s.fields || [])) {
            if (!f.id || f.type === "info") continue;
            if (f.type === "toggle") v[f.id] = !!f.value;
            else if (f.type === "choice") {
                const os = form.optsOf(f);
                v[f.id] = f.value !== undefined ? String(f.value) : (os.length ? os[0].value : "");
            } else v[f.id] = f.value !== undefined ? String(f.value) : "";
        }
        form.values = v;
        form.filter = "";
        form.spec = s;
        form.pristine = JSON.stringify(v);
        form.discardHint = false;
        focusTimer.restart();
        focusRetry.step = 0;
        focusRetry.restart();
    }

    // The layer's keyboard focus arrives a moment after it maps (the compositor grants it
    // asynchronously), so the first Esc could go nowhere. Re-assert focus on the form at
    // 50 / 150 / 350 ms, but only if nothing inside it holds focus: never steal it from
    // a text box (or button) the person already clicked or tabbed to.
    function reassertFocus() {
        if (!form.open) return;
        const cur = keys.Window.activeFocusItem;
        if (cur && cur !== keys && cur !== form.contentItem) return;   // a control already has focus
        const first = fieldCol.firstInput() || Theme.firstFocusable(card);
        if (first) first.forceActiveFocus(Qt.TabFocusReason); else keys.forceActiveFocus();
    }
    Timer {
        id: focusRetry
        property int step: 0
        readonly property var delays: [50, 100, 200]      // cumulative 50 / 150 / 350 ms
        interval: delays[Math.min(step, 2)]
        onTriggered: {
            form.reassertFocus();
            step += 1;
            if (step < delays.length && form.open) restart();
        }
    }

    function setValue(id, val) {
        const v = Object.assign({}, form.values);
        v[id] = val;
        form.values = v;
    }

    function finish(ok, button) {
        if (!form.spec) return;
        const out = ok ? { ok: true, button: button || "ok", values: form.values } : { ok: false };
        const path = form.spec.result || "";
        form.spec = null;
        if (path) {
            writer.command = ["python3", "-c",
                "import os,sys\np=sys.argv[1]\nt=p+'.tmp'\nopen(t,'w').write(sys.argv[2])\nos.replace(t,p)", path, JSON.stringify(out)];
            writer.running = true;
        }
    }

    Process { id: writer }
    // Open with the first text box focused; with none, the first control (toggle,
    // choice or OK) so Tab/Space/Enter work straight away.
    Timer {
        id: focusTimer; interval: 60
        onTriggered: {
            const f = fieldCol.firstInput();
            if (f) { f.forceActiveFocus(Qt.TabFocusReason); return; }
            const first = Theme.firstFocusable(card);
            if (first) first.forceActiveFocus(Qt.TabFocusReason);
            else keys.forceActiveFocus();
        }
    }

    IpcHandler {
        target: "form"
        function ask(json: string): void { form.show(json); }
        function cancel(): void { form.finish(false); }
        // The asker no longer needs its answer: close its card (known by its result file), never someone else's.
        function withdraw(result: string): void { if (form.spec && result !== "" && form.spec.result === result) form.finish(false); }
        // Answer with one of the spec's buttons ("ok" or a "buttons" id), as a click would.
        function press(id: string): void {
            if (!form.spec) return;
            const ids = ["ok"].concat((form.spec.buttons || []).map(b => String(b.id)));
            if (ids.indexOf(id) >= 0) form.finish(true, id);
        }
    }

    Item {
        id: keys
        focus: form.open
        Keys.onEscapePressed: form.finish(false)
        Keys.onReturnPressed: form.finish(true)
    }

    Rectangle {
        anchors.fill: parent
        color: Theme.scrim
        MouseArea { anchors.fill: parent; onClicked: form.outsideClick() }
    }

    Rectangle {
        id: card
        anchors.centerIn: parent
        anchors.verticalCenterOffset: -12
        width: Math.min(520, parent.width - 40)
        height: Math.min(body.implicitHeight + 40, parent.height - 136)
        radius: Theme.panelRadius(Theme.radiusLg)
        color: Theme.panelBg
        border.width: 1
        border.color: Theme.panelBorder
        GlassRim { shadow: true }
        MouseArea { anchors.fill: parent }
        Accessible.role: Accessible.Dialog
        Accessible.name: (form.spec && form.spec.title) || "Question"
        Accessible.description: (form.spec && form.spec.text) || ""
        // Keys bubble up here from whichever control has focus: Escape cancels
        // anywhere, Enter submits unless a button/toggle/chip used it first.
        Keys.onEscapePressed: form.finish(false)
        Keys.onReturnPressed: form.finish(true)
        Keys.onEnterPressed: form.finish(true)

        ColumnLayout {
            id: body
            anchors.fill: parent
            anchors.margins: 20
            spacing: 14

            RowLayout {
                Layout.fillWidth: true
                spacing: 12
                Rectangle {
                    visible: form.iconGlyph !== ""
                    width: 36; height: 36; radius: Theme.radius
                    color: Theme.alpha(form.spec && form.spec.danger ? Theme.c.red : Theme.c.accent, 0.16)
                    Text { anchors.centerIn: parent; text: form.iconGlyph; color: form.spec && form.spec.danger ? Theme.redText : Theme.c.accent; font.family: Theme.mono; font.pixelSize: 18 }
                }
                ColumnLayout {
                    Layout.fillWidth: true
                    spacing: 3
                    Text { Layout.fillWidth: true; text: (form.spec && form.spec.title) || ""; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textLg + 1; font.weight: Font.DemiBold; wrapMode: Text.WordWrap }
                    Text {
                        visible: !!(form.spec && form.spec.text)
                        Layout.fillWidth: true
                        text: (form.spec && form.spec.text) || ""
                        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.text
                        wrapMode: Text.WordWrap
                        textFormat: Text.PlainText
                    }
                }
            }

            Flickable {
                id: flick
                Layout.fillWidth: true
                Layout.fillHeight: true
                Layout.preferredHeight: fieldCol.implicitHeight
                visible: form.fields.length > 0
                clip: true
                contentHeight: fieldCol.implicitHeight
                boundsBehavior: Flickable.StopAtBounds
                // Tab / Enter into a field below the fold scrolls it into view
                function ensureVisible(item) {
                    if (!item) return;
                    const p = item.mapToItem(fieldCol, 0, 0);
                    const top = p.y - 8, bottom = p.y + item.height + 8;
                    if (top < contentY) contentY = Math.max(0, top);
                    else if (bottom > contentY + height)
                        contentY = Math.min(Math.max(0, contentHeight - height), bottom - height);
                }

                ColumnLayout {
                    id: fieldCol
                    width: parent.width
                    spacing: 14

                    // Enter in a text box: go to the next text box, or submit from the last one
                    function nextOrSubmit(cur) {
                        const ins = [];
                        for (let i = 0; i < rep.count; i++) {
                            const it = rep.itemAt(i);
                            if (it && it.input && it.visible) ins.push(it.input);
                        }
                        const at = ins.indexOf(cur);
                        if (at >= 0 && at < ins.length - 1) ins[at + 1].forceActiveFocus();
                        else form.finish(true);
                    }
                    function firstInput() {
                        for (let i = 0; i < rep.count; i++) {
                            const it = rep.itemAt(i);
                            if (it && it.input) return it.input;
                        }
                        return null;
                    }

                    Repeater {
                        id: rep
                        model: form.fields
                        delegate: ColumnLayout {
                            id: fld
                            required property var modelData
                            readonly property string type: modelData.type || "text"
                            property var input: (type === "text" || type === "password" || type === "number") ? tf.input : null
                            Layout.fillWidth: true
                            spacing: 6

                            RowLayout {
                                Layout.fillWidth: true
                                visible: fld.type !== "toggle" && !!fld.modelData.label
                                Text { text: fld.modelData.label || ""; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textSm; font.weight: Font.Medium }
                            }

                            // Text / password / number
                            ObField {
                                id: tf
                                visible: fld.type === "text" || fld.type === "password" || fld.type === "number"
                                password: fld.type === "password"
                                placeholder: fld.modelData.placeholder || ""
                                accessibleName: fld.modelData.label || fld.modelData.placeholder || ""
                                text: form.values[fld.modelData.id] || ""
                                onTextChanged: if (visible && form.values[fld.modelData.id] !== text) form.setValue(fld.modelData.id, text)
                                input.inputMethodHints: fld.type === "number" ? Qt.ImhDigitsOnly : Qt.ImhNone
                                input.validator: fld.type === "number" ? numVal : null
                                input.Keys.onReturnPressed: fieldCol.nextOrSubmit(tf.input)
                                input.Keys.onEnterPressed: fieldCol.nextOrSubmit(tf.input)
                                input.Keys.onEscapePressed: form.finish(false)
                                input.onActiveFocusChanged: if (tf.input.activeFocus) flick.ensureVisible(fld)
                                RegularExpressionValidator { id: numVal; regularExpression: /-?[0-9]*\.?[0-9]*/ }
                            }

                            // Toggle
                            RowLayout {
                                visible: fld.type === "toggle"
                                Layout.fillWidth: true
                                spacing: 12
                                ColumnLayout {
                                    Layout.fillWidth: true
                                    spacing: 1
                                    Text { text: fld.modelData.label || ""; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.text }
                                }
                                ObToggle {
                                    label: fld.modelData.label || ""
                                    description: fld.modelData.help || ""
                                    checked: !!form.values[fld.modelData.id]
                                    onToggled: form.setValue(fld.modelData.id, !form.values[fld.modelData.id])
                                    onActiveFocusChanged: if (activeFocus) flick.ensureVisible(fld)
                                }
                            }

                            // Choice: chips, with a filter when the list is long
                            ObField {
                                id: filt
                                visible: fld.type === "choice" && form.optsOf(fld.modelData).length > 10
                                icon: "󰍉"
                                placeholder: "Filter…"
                                accessibleName: "Filter " + (fld.modelData.label || "choices")
                                onTextChanged: form.filter = text
                                // Down from the filter jumps into the choices
                                input.Keys.onDownPressed: chips.focusChip(chips.selectedIndex())
                            }
                            // Choice chips act as one radio group: Tab lands on the chosen
                            // chip, arrows / Home / End move and pick, Space picks.
                            Flow {
                                id: chips
                                visible: fld.type === "choice"
                                Layout.fillWidth: true
                                spacing: 6
                                Accessible.role: Accessible.Grouping
                                Accessible.name: fld.modelData.label || ""
                                readonly property bool anyOn: (chipRep.model || []).some(o => o.value === form.values[fld.modelData.id])
                                function selectedIndex() {
                                    for (let i = 0; i < chipRep.count; i++) { const c = chipRep.itemAt(i); if (c && c.on) return i; }
                                    return 0;
                                }
                                function focusChip(i) {
                                    if (chipRep.count === 0) return;
                                    const c = chipRep.itemAt(Math.max(0, Math.min(chipRep.count - 1, i)));
                                    if (!c) return;
                                    c.forceActiveFocus(Qt.TabFocusReason);   // focus first: the old chip stops being a Tab stop
                                    form.setValue(fld.modelData.id, c.modelData.value);
                                }
                                // Type-ahead: letters typed within 0.8 s jump to the next option starting with them
                                property string typed: ""
                                Timer { id: typeReset; interval: 800; onTriggered: chips.typed = "" }
                                function typeAhead(from, ch) {
                                    const again = chips.typed === ch;          // same letter again: cycle
                                    chips.typed = again ? ch : chips.typed + ch;
                                    typeReset.restart();
                                    const n = chipRep.count, q = chips.typed.toLowerCase();
                                    for (let k = chips.typed.length === 1 ? 1 : 0; k <= n; k++) {   // a fresh letter starts after the current one
                                        const c = chipRep.itemAt((from + k) % n);
                                        if (c && String(c.modelData.label).toLowerCase().startsWith(q)) { chips.focusChip((from + k) % n); return true; }
                                    }
                                    return false;
                                }
                                Repeater {
                                    id: chipRep
                                    model: fld.type === "choice"
                                        ? form.optsOf(fld.modelData).filter(o => !filt.visible || !form.filter || (o.label + " " + o.value).toLowerCase().indexOf(form.filter.toLowerCase()) >= 0).slice(0, 60)
                                        : []
                                    delegate: Rectangle {
                                        id: chip
                                        required property var modelData
                                        required property int index
                                        readonly property bool on: form.values[fld.modelData.id] === modelData.value
                                        // Only one chip per group is a Tab stop (the chosen one, else the first)
                                        activeFocusOnTab: chip.on || (chip.index === 0 && !chips.anyOn)
                                        onActiveFocusChanged: if (activeFocus) flick.ensureVisible(chip)
                                        Keys.onPressed: ev => {
                                            const k = ev.key;
                                            if (Theme.isActivate(ev) && ev.key === Qt.Key_Space) form.pick(fld.modelData.id, chip.modelData.value);
                                            else if (Theme.isActivate(ev)) { form.setValue(fld.modelData.id, chip.modelData.value); form.finish(true); }
                                            else if (k === Qt.Key_Right || k === Qt.Key_Down) chips.focusChip(chip.index + 1);
                                            else if (k === Qt.Key_Left || k === Qt.Key_Up) {
                                                if (chip.index === 0 && filt.visible && k === Qt.Key_Up) filt.input.forceActiveFocus(Qt.BacktabFocusReason);
                                                else chips.focusChip(chip.index - 1);
                                            }
                                            else if (k === Qt.Key_Home) chips.focusChip(0);
                                            else if (k === Qt.Key_End) chips.focusChip(chipRep.count - 1);
                                            else if (ev.text && /^\S$/.test(ev.text) && !(ev.modifiers & (Qt.ControlModifier | Qt.AltModifier))) {
                                                if (!chips.typeAhead(chip.index, ev.text)) return;
                                            }
                                            else return;
                                            ev.accepted = true;
                                        }
                                        Accessible.role: Accessible.RadioButton
                                        Accessible.name: chip.modelData.label
                                        Accessible.description: chip.modelData.hint || ""
                                        Accessible.checkable: true
                                        Accessible.checked: chip.on
                                        Accessible.focusable: true
                                        Accessible.onPressAction: form.pick(fld.modelData.id, chip.modelData.value)
                                        FocusRing {}
                                        implicitWidth: Math.min(fieldCol.width, chipCol.implicitWidth + 24)
                                        implicitHeight: chipCol.implicitHeight + 12
                                        radius: Theme.radiusSm + 4
                                        color: on ? Theme.alpha(Theme.c.accent, 0.2) : (cMa.containsMouse ? Theme.c.surface : "transparent")
                                        border.width: 1
                                        border.color: on ? Theme.alpha(Theme.c.accent, 0.7) : Theme.c.border
                                        Column {
                                            id: chipCol
                                            anchors.centerIn: parent
                                            Text { text: chip.modelData.label; color: chip.on ? Theme.c.fg : Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textSm; font.weight: chip.on ? Font.DemiBold : Font.Normal }
                                            Text { visible: !!chip.modelData.hint; text: chip.modelData.hint || ""; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs }
                                        }
                                        MouseArea { id: cMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: form.pick(fld.modelData.id, chip.modelData.value) }
                                    }
                                }
                            }

                            // Info block (read-only text, e.g. current status)
                            Rectangle {
                                visible: fld.type === "info"
                                Layout.fillWidth: true
                                readonly property bool rich: fld.modelData.markdown === true       // an AI's answer
                                implicitHeight: (rich ? infoRich.implicitHeight : infoTxt.implicitHeight) + 20
                                radius: Theme.radius
                                color: Theme.c.surface
                                RichMessage {
                                    id: infoRich
                                    visible: parent.rich
                                    anchors.left: parent.left; anchors.right: parent.right; anchors.top: parent.top
                                    anchors.margins: 10
                                    text: visible ? String(fld.modelData.value || "") : ""
                                    textSize: Theme.textMd
                                    compact: true
                                }
                                Text {
                                    id: infoTxt
                                    visible: !parent.rich
                                    anchors.fill: parent
                                    anchors.margins: 10
                                    text: String(fld.modelData.value || "")
                                    color: Theme.c.fg
                                    font.family: fld.modelData.mono ? Theme.mono : Theme.font
                                    font.pixelSize: Theme.textSm
                                    wrapMode: Text.Wrap          // word boundaries; only breaks inside a word too long for the line
                                    textFormat: Text.PlainText
                                }
                            }

                            Text {
                                visible: !!fld.modelData.help
                                Layout.fillWidth: true
                                text: fld.modelData.help || ""
                                color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs
                                wrapMode: Text.WordWrap
                            }
                        }
                    }
                }
            }

            RowLayout {
                Layout.fillWidth: true
                spacing: 8
                Text { visible: form.discardHint; text: "Press Esc to discard"; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs }
                Item { Layout.fillWidth: true }
                ObButton {
                    visible: !(form.spec && form.spec.cancel === "")
                    kind: "ghost"
                    text: (form.spec && form.spec.cancel) || "Cancel"
                    onClicked: form.finish(false)
                }
                Repeater {
                    model: (form.spec && form.spec.buttons) || []
                    ObButton {
                        required property var modelData
                        kind: modelData.kind || "ghost"
                        text: modelData.label || modelData.id || ""
                        onClicked: form.finish(true, String(modelData.id))
                    }
                }
                ObButton {
                    kind: form.spec && form.spec.danger ? "danger" : "primary"
                    text: (form.spec && form.spec.ok) || "OK"
                    onClicked: form.finish(true, "ok")
                }
            }
        }
    }
}
