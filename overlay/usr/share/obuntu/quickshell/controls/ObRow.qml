import QtQuick
import QtQuick.Layouts
import qs.theme

// List row: icon (glyph or image), title, optional subtitle and trailing detail.
// Used by menus, panels, the AI Hub and the launcher.
// Keyboard: Tab reaches it; Enter/Space click it; Up/Down/Home/End move between
// the rows that share its parent (falling back to the Tab order).
// Set `focusable: false` where a parent already drives the rows from the keyboard.
Item {
    id: r
    readonly property bool _obRow: true
    property bool focusable: true
    property string icon: ""
    property string image: ""          // file/icon URL; wins over glyph when set
    property string label: ""
    property string sublabel: ""
    property string detail: ""
    property bool active: false        // persistent state (e.g. connected)
    property bool selected: false      // keyboard focus
    property bool chevron: false
    property color tint: Theme.c.fg
    property int height_: sublabel !== "" ? 46 : Theme.rowH
    signal clicked()
    signal hovered()

    activeFocusOnTab: r.focusable
    Accessible.role: Accessible.ListItem
    Accessible.name: r.label + (r.detail !== "" ? ", " + r.detail : "")
    Accessible.description: r.sublabel
    Accessible.focusable: r.focusable
    Accessible.selected: r.selected || r.active
    Accessible.onPressAction: r.clicked()

    function rowSiblings() {
        const out = [], kids = r.parent ? r.parent.children : [];
        for (let i = 0; i < kids.length; i++) {
            const k = kids[i];
            if (k && k._obRow === true && k.visible && k.focusable) out.push(k);
        }
        return out;
    }
    function focusRow(step) {               // step: -1 / +1, or "first" / "last"
        const rows = rowSiblings();
        const at = rows.indexOf(r);
        let next = null;
        if (step === "first") next = rows[0];
        else if (step === "last") next = rows[rows.length - 1];
        else if (at >= 0 && rows[at + step]) next = rows[at + step];
        else if (rows.length <= 1) next = r.nextItemInFocusChain(step > 0);
        if (next && next !== r) next.forceActiveFocus(step === -1 ? Qt.BacktabFocusReason : Qt.TabFocusReason);
    }
    Keys.onPressed: ev => {
        if (Theme.isActivate(ev)) { r.clicked(); ev.accepted = true; }
        else if (ev.key === Qt.Key_Down) { r.focusRow(1); ev.accepted = true; }
        else if (ev.key === Qt.Key_Up) { r.focusRow(-1); ev.accepted = true; }
        else if (ev.key === Qt.Key_Home) { r.focusRow("first"); ev.accepted = true; }
        else if (ev.key === Qt.Key_End) { r.focusRow("last"); ev.accepted = true; }
    }

    Layout.fillWidth: true
    implicitWidth: 280
    implicitHeight: height_

    readonly property real radius: Theme.radiusMd     // for the focus ring
    FocusRing { gap: -Theme.focusWidth }     // drawn on the row edge so list clipping never cuts it
    Rectangle {
        anchors.fill: parent
        radius: Theme.radiusMd
        color: r.active || r.selected ? Theme.alpha(Theme.c.accent, r.active ? 0.18 : 0.13)
             : ma.pressed ? Theme.alpha(Theme.c.fg, Theme.pressAlpha / 2)
             : (ma.containsMouse ? Theme.c.surface : "transparent")
        Behavior on color { ColorAnimation { duration: Theme.fast } }
    }
    RowLayout {
        anchors.fill: parent
        anchors.leftMargin: 10
        anchors.rightMargin: 10
        spacing: 12
        Item {
            Layout.preferredWidth: r.sublabel !== "" ? 28 : 20
            Layout.preferredHeight: Layout.preferredWidth
            visible: r.icon !== "" || r.image !== ""
            Image {
                anchors.fill: parent
                visible: r.image !== ""
                source: r.image
                sourceSize.width: 64
                sourceSize.height: 64
                fillMode: Image.PreserveAspectFit
                smooth: true
                asynchronous: true
            }
            Text {
                anchors.centerIn: parent
                visible: r.image === ""
                text: r.icon
                color: r.active || r.selected ? Theme.c.accent : r.tint
                font.family: Theme.mono
                font.pixelSize: r.sublabel !== "" ? 18 : 15
            }
        }
        ColumnLayout {
            Layout.fillWidth: true
            spacing: 1
            Text {
                Layout.fillWidth: true
                text: r.label
                color: r.active || r.selected ? Theme.c.fg : r.tint
                font.family: Theme.font
                font.pixelSize: Theme.text
                font.weight: r.active || r.selected ? Font.DemiBold : Font.Normal
                elide: Text.ElideRight
            }
            Text {
                Layout.fillWidth: true
                visible: r.sublabel !== ""
                text: r.sublabel
                color: Theme.c.muted
                font.family: Theme.font
                font.pixelSize: Theme.textSm
                elide: Text.ElideRight
            }
        }
        Text {
            visible: r.detail !== ""
            text: r.detail
            color: Theme.c.muted
            font.family: Theme.font
            font.pixelSize: Theme.textSm
        }
        Text {
            visible: r.chevron
            text: "󰅂"
            color: Theme.c.muted
            font.family: Theme.mono
            font.pixelSize: Theme.text
        }
    }
    MouseArea {
        id: ma
        anchors.fill: parent
        hoverEnabled: true
        cursorShape: Qt.PointingHandCursor
        onEntered: r.hovered()
        onClicked: r.clicked()
    }
}
