import QtQuick
import QtQuick.Layouts

Item {
    id: s
    property real value: 0          // 0..1
    signal moved(real v)
    Layout.fillWidth: true
    implicitWidth: 200
    implicitHeight: 22
    readonly property real v: Math.max(0, Math.min(1, value))
    Rectangle {
        anchors.verticalCenter: parent.verticalCenter
        width: parent.width
        height: 6
        radius: 3
        color: Theme.c.surface
        Rectangle { width: parent.width * s.v; height: parent.height; radius: 3; color: Theme.c.accent }
    }
    Rectangle {
        width: 16; height: 16; radius: 8
        anchors.verticalCenter: parent.verticalCenter
        x: (s.width - width) * s.v
        color: "#ffffff"
        border.color: Theme.alpha("#000000", 0.15)
        scale: sma.pressed ? 1.15 : 1
        Behavior on scale { NumberAnimation { duration: Theme.fast } }
    }
    MouseArea {
        id: sma
        anchors.fill: parent
        cursorShape: Qt.PointingHandCursor
        function setAt(mx) { s.moved(Math.max(0, Math.min(1, mx / width))); }
        onPressed: m => setAt(m.x)
        onPositionChanged: m => { if (pressed) setAt(m.x); }
        onWheel: w => s.moved(Math.max(0, Math.min(1, s.v + (w.angleDelta.y > 0 ? 0.05 : -0.05))))
    }
}
