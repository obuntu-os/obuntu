import QtQuick
import QtQuick.Shapes
import qs.theme

// The light on a glass surface: a bright rim that is strongest where light would catch it (top left and
// bottom right), a soft sheen under the top edge and, with `shadow`, a soft shadow around a card that sits
// on a full-screen overlay. Put it first inside the surface's Rectangle. Nothing is created unless the
// theme has a [glass] table, so other themes neither look different nor pay for it.
// This is light drawn on top of Hyprland's blur; it does not bend what is behind (no refraction).
Loader {
    id: rim
    property real radius: parent && parent.radius !== undefined ? parent.radius : 0
    property bool shadow: false
    anchors.fill: parent
    active: Theme.isGlass
    sourceComponent: Item {
        Repeater {
            // Rings that start at the card's edge and only grow outwards, so the see-through card itself isn't darkened
            model: rim.shadow ? 10 : 0
            Rectangle {
                required property int index
                readonly property int grow: 3 + index * 4
                x: -grow; y: -grow + 4
                width: rim.width + grow * 2; height: rim.height + grow * 2
                radius: rim.radius + grow
                color: "transparent"
                border.width: grow
                border.color: Qt.rgba(0, 0, 0, Theme.glass.shadow * 0.018 * (10 - index))      // the widest ring is the faintest: no visible edge
            }
        }
        Rectangle {
            anchors.fill: parent
            anchors.margins: 1
            radius: Math.max(0, rim.radius - 1)
            gradient: Gradient {
                GradientStop { position: 0; color: Theme.glassLight(0.14) }
                GradientStop { position: Math.min(0.45, 48 / Math.max(1, rim.height)); color: Theme.glassLight(0.03) }
                GradientStop { position: 1; color: "transparent" }
            }
        }
        Shape {
            anchors.fill: parent
            preferredRendererType: Shape.CurveRenderer
            ShapePath {
                strokeWidth: -1
                fillRule: ShapePath.OddEvenFill
                fillGradient: LinearGradient {
                    x1: 0; y1: 0
                    x2: Math.min(rim.width, rim.height * 1.6); y2: rim.height
                    GradientStop { position: 0; color: Theme.glassLight(1.5) }
                    GradientStop { position: 0.35; color: Theme.glassLight(0.45) }
                    GradientStop { position: 0.65; color: Theme.glassLight(0.25) }
                    GradientStop { position: 1; color: Theme.glassLight(1.0) }
                }
                PathRectangle { width: rim.width; height: rim.height; radius: Math.min(rim.radius, rim.width / 2, rim.height / 2) }
                PathRectangle {
                    x: 1.2; y: 1.2
                    width: Math.max(0, rim.width - 2.4); height: Math.max(0, rim.height - 2.4)
                    radius: Math.max(0, Math.min(rim.radius, rim.width / 2, rim.height / 2) - 1.2)
                }
            }
        }
    }
}
