import QtQuick
import QtQuick.Layouts
import qs.theme

// 0..1 slider. Keyboard: Tab to it, Left/Right (or Up/Down) step 5%,
// Page Up/Down step 10%, Home/End jump to 0 / 100%.
Item {
    id: s
    property real value: 0          // 0..1
    property string label: ""       // screen-reader name, e.g. "Volume"
    property real step: 0.05
    signal moved(real v)
    Layout.fillWidth: true
    implicitWidth: 200
    implicitHeight: 22
    readonly property real v: Math.max(0, Math.min(1, value))
    readonly property real radius: height / 2         // for the focus ring

    activeFocusOnTab: true
    Accessible.role: Accessible.Slider
    Accessible.name: s.label
    Accessible.description: Math.round(s.v * 100) + "%"
    Accessible.focusable: true
    Accessible.onIncreaseAction: s.nudge(s.step)
    Accessible.onDecreaseAction: s.nudge(-s.step)
    function nudge(d) { s.moved(Math.max(0, Math.min(1, s.v + d))); }
    Keys.onPressed: ev => {
        Theme.keyed();
        const k = ev.key;
        if (k === Qt.Key_Right || k === Qt.Key_Up) s.nudge(s.step);
        else if (k === Qt.Key_Left || k === Qt.Key_Down) s.nudge(-s.step);
        else if (k === Qt.Key_PageUp) s.nudge(s.step * 2);
        else if (k === Qt.Key_PageDown) s.nudge(-s.step * 2);
        else if (k === Qt.Key_Home) s.moved(0);
        else if (k === Qt.Key_End) s.moved(1);
        else return;
        ev.accepted = true;
    }
    FocusRing { gap: 0 }

    Rectangle {
        anchors.verticalCenter: parent.verticalCenter
        width: parent.width
        height: 6
        radius: 3
        color: Theme.alpha(Theme.c.muted, 0.35)      // visible on light and dark, unlike the card colour
        Rectangle { width: parent.width * s.v; height: parent.height; radius: 3; color: Theme.c.accent }
    }
    Rectangle {
        width: 16; height: 16; radius: width / 2
        anchors.verticalCenter: parent.verticalCenter
        x: (s.width - width) * s.v
        color: Theme.c.fg                            // the text colour always contrasts the panel
        border.width: 2
        border.color: Theme.c.bg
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
