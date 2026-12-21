import QtQuick
import qs.theme

// On/off switch. Keyboard: Tab to it, Space or Enter flips it.
// Set `label` so screen readers can name it (e.g. the text of its row).
Item {
    id: t
    property bool checked: false
    property string label: ""
    property string description: ""
    signal toggled()
    implicitWidth: 36
    implicitHeight: 20
    readonly property real radius: height / 2          // for the focus ring

    activeFocusOnTab: true
    Keys.onPressed: ev => { if (Theme.isActivate(ev)) { t.toggled(); ev.accepted = true; } }
    Accessible.role: Accessible.CheckBox
    Accessible.name: t.label
    Accessible.description: t.description
    Accessible.checkable: true
    Accessible.checked: t.checked
    Accessible.focusable: true
    Accessible.onPressAction: t.toggled()
    Accessible.onToggleAction: t.toggled()
    FocusRing {}

    Rectangle {
        anchors.fill: parent
        radius: height / 2
        color: t.checked ? Theme.c.accent : Theme.c.surface
        border.color: t.checked ? Theme.c.accent : Theme.c.muted     // off: a track outline that shows on light and dark
        Behavior on color { ColorAnimation { duration: Theme.fast } }
        Rectangle {
            width: 16; height: 16; radius: width / 2
            y: 2
            x: t.checked ? parent.width - width - 2 : 2
            // on: reads against the accent; off: the muted tone, never white-on-white
            color: t.checked ? Theme.onAccent : Theme.c.muted
            Behavior on x { NumberAnimation { duration: Theme.normal; easing.type: Theme.easing } }
            Behavior on color { ColorAnimation { duration: Theme.fast } }
        }
    }
    MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: t.toggled() }
}
