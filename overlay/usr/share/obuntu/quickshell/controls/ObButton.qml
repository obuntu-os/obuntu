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

    implicitHeight: Theme.controlH
    implicitWidth: row.implicitWidth + 2 * Theme.space4 - 4
    radius: height / 2
    opacity: enabled_ ? 1 : Theme.disabledOpacity
    // idle > hover > pressed, the same three steps for every kind
    readonly property bool hot: ma.containsMouse && b.enabled_
    readonly property bool down: ma.pressed && b.enabled_
    function step(base) { return down ? Qt.darker(base, 1.18) : hot ? Qt.lighter(base, 1.12) : base; }
    color: kind === "primary" ? step(Theme.c.accent)
         : kind === "danger" ? step(Theme.c.red)
         : kind === "ghost" ? (down ? Theme.alpha(Theme.c.fg, Theme.pressAlpha) : hot ? Theme.c.surface : "transparent")
         : (down ? Qt.darker(Theme.c.surface, 1.25) : hot ? Qt.lighter(Theme.c.surface, 1.35) : Theme.c.surface)
    // text on a filled button follows the fill (dark text on a bright accent)
    readonly property color ink: kind === "primary" ? Theme.onColor(Theme.c.accent)
                               : kind === "danger" ? Theme.onColor(Theme.c.red) : Theme.c.fg
    border.width: kind === "secondary" ? 1 : 0
    border.color: Theme.c.border
    Behavior on color { ColorAnimation { duration: Theme.fast } }

    Row {
        id: row
        anchors.centerIn: parent
        spacing: Theme.space2 - 1
        Text {
            visible: b.icon !== ""
            text: b.icon
            anchors.verticalCenter: parent.verticalCenter
            color: b.ink
            font.family: Theme.mono
            font.pixelSize: Theme.text
        }
        Text {
            text: b.text
            anchors.verticalCenter: parent.verticalCenter
            color: b.ink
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
