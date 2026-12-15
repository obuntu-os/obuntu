import QtQuick

Item {
    id: t
    property bool checked: false
    signal toggled()
    implicitWidth: 36
    implicitHeight: 20
    Rectangle {
        anchors.fill: parent
        radius: height / 2
        color: t.checked ? Theme.c.accent : Theme.c.surface
        border.color: t.checked ? Theme.c.accent : Theme.c.border
        Behavior on color { ColorAnimation { duration: Theme.fast } }
        Rectangle {
            width: 16; height: 16; radius: 8
            y: 2
            x: t.checked ? parent.width - width - 2 : 2
            color: "#ffffff"
            Behavior on x { NumberAnimation { duration: Theme.normal; easing.type: Easing.OutCubic } }
        }
    }
    MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: t.toggled() }
}
