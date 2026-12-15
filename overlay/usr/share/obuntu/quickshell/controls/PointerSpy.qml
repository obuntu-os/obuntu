import QtQuick
import qs.theme

// Notes mouse/touch presses for the focus ring (Theme.pointed) without taking them:
// the press is passed on to whatever is underneath. Put one last in a window/card:
//   PointerSpy {}
MouseArea {
    anchors.fill: parent
    z: 100000
    acceptedButtons: Qt.AllButtons
    hoverEnabled: false
    onPressed: mouse => { Theme.pointed(); mouse.accepted = false; }
    Accessible.ignored: true
}
