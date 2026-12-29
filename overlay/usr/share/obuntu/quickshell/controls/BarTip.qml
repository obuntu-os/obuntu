import Quickshell
import QtQuick
import qs.theme

// Plain-words tip under a top bar icon, for hover and keyboard focus. The bar shows icons; this says what they mean.
PopupWindow {
    id: tip
    property Item anchorItem: null
    property string text: ""
    property bool shown: false
    property bool ready: false
    Timer { interval: 350; running: tip.shown; onTriggered: tip.ready = true }
    onShownChanged: if (!shown) ready = false
    anchor.item: anchorItem
    anchor.rect.x: anchorItem ? anchorItem.width / 2 - implicitWidth / 2 : 0
    anchor.rect.y: anchorItem ? anchorItem.height + 8 : 0
    implicitWidth: Math.min(360, label.implicitWidth + 16)
    implicitHeight: label.implicitHeight + 10
    visible: shown && ready && text !== ""
    color: "transparent"
    Rectangle {
        anchors.fill: parent
        radius: Theme.menuRadius(Theme.radius)
        color: Theme.panelBg
        border.width: 1
        border.color: Theme.panelBorder
        GlassRim {}
        Text {
            id: label
            anchors.centerIn: parent
            text: tip.text
            color: Theme.c.fg
            font.family: Theme.font
            font.pixelSize: Theme.textSm
        }
    }
}
