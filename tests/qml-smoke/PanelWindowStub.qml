import Quickshell
import QtQuick
import qs.theme

// Offscreen stand-in for PanelWindow: a plain window with the layer-shell
// properties accepted and ignored. Registers itself so the harness can grab it.
FloatingWindow {
    id: w
    property StubEdges anchors: StubEdges {}
    property StubMargins margins: StubMargins {}
    property int exclusiveZone: 0
    property var exclusionMode: null
    property bool aboveWindows: true
    property bool focusable: false
    property string stubName: ""
    property bool stubKeyboard: false
    // Stretch like a layer surface anchored to both edges (a 1280x800 test screen)
    implicitWidth: (anchors.left && anchors.right) ? 1280 : 100
    implicitHeight: (anchors.top && anchors.bottom) ? 800 : 100
    Component.onCompleted: HarnessReg.add(w)
}
