import Quickshell
import Quickshell.Wayland
import Quickshell.Io
import QtQuick
import QtQuick.Layouts

// Native question/settings form for any Obuntu script: replaces `read -p` in a terminal.
//   obuntu-form '<json spec>'   (see /usr/local/bin/obuntu-form)
// Spec: { title, text, icon, ok, cancel, danger, result: "<path>",
//         fields: [{ id, type: text|password|number|choice|toggle|info, label, value,
//                    options: ["a", {value, label, hint}], placeholder, help }] }
// Writes {"ok": true, "values": {...}} or {"ok": false} to `result`.
PanelWindow {
    id: form

    property var spec: null
    property var values: ({})
    property string filter: ""
    readonly property bool open: spec !== null
    readonly property var fields: (spec && spec.fields) || []

    visible: open
    anchors { top: true; bottom: true; left: true; right: true }
    color: "transparent"
    exclusionMode: ExclusionMode.Ignore
    WlrLayershell.layer: WlrLayer.Overlay
    WlrLayershell.namespace: "obuntu-form"
    WlrLayershell.keyboardFocus: open ? WlrKeyboardFocus.Exclusive : WlrKeyboardFocus.None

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
        focusTimer.restart();
    }

    function setValue(id, val) {
        const v = Object.assign({}, form.values);
        v[id] = val;
        form.values = v;
    }

    function finish(ok) {
        if (!form.spec) return;
        const out = ok ? { ok: true, values: form.values } : { ok: false };
        const path = form.spec.result || "";
        form.spec = null;
        if (path) {
            writer.command = ["python3", "-c",
                "import os,sys\np=sys.argv[1]\nt=p+'.tmp'\nopen(t,'w').write(sys.argv[2])\nos.replace(t,p)", path, JSON.stringify(out)];
            writer.running = true;
        }
    }

    Process { id: writer }
    Timer { id: focusTimer; interval: 60; onTriggered: { const f = fieldCol.firstInput(); if (f) f.forceActiveFocus(); else keys.forceActiveFocus(); } }

    IpcHandler {
        target: "form"
        function ask(json: string): void { form.show(json); }
        function cancel(): void { form.finish(false); }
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
        MouseArea { anchors.fill: parent; onClicked: form.finish(false) }
    }

    Rectangle {
        id: card
        anchors.centerIn: parent
        width: Math.min(520, parent.width - 40)
        height: Math.min(body.implicitHeight + 40, parent.height - 80)
        radius: Theme.radiusLg
        color: Theme.c.bg
        border.width: 1
        border.color: Theme.c.border
        MouseArea { anchors.fill: parent }

        ColumnLayout {
            id: body
            anchors.fill: parent
            anchors.margins: 20
            spacing: 14

            RowLayout {
                Layout.fillWidth: true
                spacing: 12
                Rectangle {
                    visible: !!(form.spec && form.spec.icon)
                    width: 36; height: 36; radius: Theme.radius
                    color: Theme.alpha(form.spec && form.spec.danger ? Theme.c.red : Theme.c.accent, 0.16)
                    Text { anchors.centerIn: parent; text: (form.spec && form.spec.icon) || ""; color: form.spec && form.spec.danger ? Theme.c.red : Theme.c.accent; font.family: Theme.mono; font.pixelSize: 18 }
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
                Layout.fillWidth: true
                Layout.fillHeight: true
                Layout.preferredHeight: fieldCol.implicitHeight
                visible: form.fields.length > 0
                clip: true
                contentHeight: fieldCol.implicitHeight
                boundsBehavior: Flickable.StopAtBounds

                ColumnLayout {
                    id: fieldCol
                    width: parent.width
                    spacing: 14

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
                                text: form.values[fld.modelData.id] || ""
                                onTextChanged: if (visible && form.values[fld.modelData.id] !== text) form.setValue(fld.modelData.id, text)
                                input.inputMethodHints: fld.type === "number" ? Qt.ImhDigitsOnly : Qt.ImhNone
                                input.validator: fld.type === "number" ? numVal : null
                                Keys.onReturnPressed: form.finish(true)
                                input.Keys.onReturnPressed: form.finish(true)
                                input.Keys.onEscapePressed: form.finish(false)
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
                                    checked: !!form.values[fld.modelData.id]
                                    onToggled: form.setValue(fld.modelData.id, !form.values[fld.modelData.id])
                                }
                            }

                            // Choice: chips, with a filter when the list is long
                            ObField {
                                id: filt
                                visible: fld.type === "choice" && form.optsOf(fld.modelData).length > 10
                                icon: "󰍉"
                                placeholder: "Filter…"
                                onTextChanged: form.filter = text
                            }
                            Flow {
                                visible: fld.type === "choice"
                                Layout.fillWidth: true
                                spacing: 6
                                Repeater {
                                    model: fld.type === "choice"
                                        ? form.optsOf(fld.modelData).filter(o => !filt.visible || !form.filter || (o.label + " " + o.value).toLowerCase().indexOf(form.filter.toLowerCase()) >= 0).slice(0, 60)
                                        : []
                                    delegate: Rectangle {
                                        id: chip
                                        required property var modelData
                                        readonly property bool on: form.values[fld.modelData.id] === modelData.value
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
                                        MouseArea { id: cMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: form.setValue(fld.modelData.id, chip.modelData.value) }
                                    }
                                }
                            }

                            // Info block (read-only text, e.g. current status)
                            Rectangle {
                                visible: fld.type === "info"
                                Layout.fillWidth: true
                                implicitHeight: infoTxt.implicitHeight + 20
                                radius: Theme.radius
                                color: Theme.c.surface
                                Text {
                                    id: infoTxt
                                    anchors.fill: parent
                                    anchors.margins: 10
                                    text: String(fld.modelData.value || "")
                                    color: Theme.c.fg
                                    font.family: fld.modelData.mono ? Theme.mono : Theme.font
                                    font.pixelSize: Theme.textSm
                                    wrapMode: Text.WrapAnywhere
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
                Item { Layout.fillWidth: true }
                ObButton {
                    visible: !(form.spec && form.spec.cancel === "")
                    kind: "ghost"
                    text: (form.spec && form.spec.cancel) || "Cancel"
                    onClicked: form.finish(false)
                }
                ObButton {
                    kind: form.spec && form.spec.danger ? "danger" : "primary"
                    text: (form.spec && form.spec.ok) || "OK"
                    onClicked: form.finish(true)
                }
            }
        }
    }
}
