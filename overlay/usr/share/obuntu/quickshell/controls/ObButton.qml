import QtQuick
import qs.theme

// Pill button. kind: "primary" | "secondary" | "ghost" | "danger"
// Keyboard: Tab to it, Enter or Space to press. Screen readers get a Button
// named after `text` (set `accessibleName` for icon-only buttons).
Rectangle {
    id: b
    property string text: ""
    property string icon: ""
    property string kind: "secondary"
    property bool enabled_: true
    property string accessibleName: ""
    property string description: ""
    signal clicked()

    activeFocusOnTab: b.enabled_
    Keys.onPressed: ev => {
        if (Theme.isActivate(ev)) { if (b.enabled_) b.clicked(); ev.accepted = true; }
    }
    Accessible.role: Accessible.Button
    Accessible.name: b.accessibleName !== "" ? b.accessibleName : b.text
    Accessible.description: b.description
    Accessible.focusable: true
    Accessible.onPressAction: if (b.enabled_) b.clicked()
    FocusRing {}

    implicitHeight: 32
    implicitWidth: row.implicitWidth + 28
    radius: height / 2
    opacity: enabled_ ? 1 : 0.45
    color: kind === "primary" ? (ma.containsMouse ? Qt.lighter(Theme.c.accent, 1.12) : Theme.c.accent)
         : kind === "danger" ? (ma.containsMouse ? Qt.lighter(Theme.c.red, 1.1) : Theme.c.red)
         : kind === "ghost" ? (ma.containsMouse ? Theme.c.surface : "transparent")
         : (ma.containsMouse ? Qt.lighter(Theme.c.surface, 1.35) : Theme.c.surface)
    border.width: kind === "secondary" ? 1 : 0
    border.color: Theme.c.border
    Behavior on color { ColorAnimation { duration: Theme.fast } }

    Row {
        id: row
        anchors.centerIn: parent
        spacing: 7
        Text {
            visible: b.icon !== ""
            text: b.icon
            anchors.verticalCenter: parent.verticalCenter
            color: b.kind === "primary" || b.kind === "danger" ? "#ffffff" : Theme.c.fg
            font.family: Theme.mono
            font.pixelSize: 13
        }
        Text {
            text: b.text
            anchors.verticalCenter: parent.verticalCenter
            color: b.kind === "primary" || b.kind === "danger" ? "#ffffff" : Theme.c.fg
            font.family: Theme.font
            font.pixelSize: Theme.textSm + 1
            font.weight: Font.DemiBold
        }
    }
    MouseArea {
        id: ma
        anchors.fill: parent
        hoverEnabled: true
        cursorShape: b.enabled_ ? Qt.PointingHandCursor : Qt.ArrowCursor
        onClicked: if (b.enabled_) b.clicked()
    }
}
