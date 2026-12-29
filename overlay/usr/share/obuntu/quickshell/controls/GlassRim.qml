import QtQuick
import QtQuick.Shapes
import qs.theme

// Physical liquid-and-glass optical layers drawn on top of Hyprland's Kawase blur:
//   1. Soft outward floating shadow (when `shadow: true`, zero hard outer edge)
//   2. Convex overhead liquid meniscus reflection (bright glossy dome curving into clear glass)
//   3. Refracted bottom caustic light pool (light focused along the lower inner curve)
//   4. Recessed inner optical bevel (gives thick curved glass physical wall depth)
//   5. Prismatic Fresnel outer rim (icy-cyan top-left catchlight & warm-pearl bottom-right bounce)
//   6. Pointer-tracking liquid specular reflection (passive HoverHandler, zero idle GPU cost)
// Put first inside a surface's Rectangle. Inactive unless the theme has a [glass] table, so solid
// themes neither look different nor allocate any of these items.
Loader {
    id: rim
    property real radius: parent && parent.radius !== undefined ? parent.radius : 0
    property bool shadow: false
    anchors.fill: parent
    active: Theme.isGlass
    sourceComponent: Item {
        id: opt
        readonly property real r: Math.min(rim.radius, rim.width / 2, rim.height / 2)
        readonly property real e: Theme.isGlass ? Theme.glass.edge : 0

        // Passive pointer tracker: glides a luminous specular reflection across the glass when hovered,
        // without stealing clicks or running anything when the pointer is away.
        HoverHandler { id: hh }

        // 1. Floating ambient depth shadow (grows outward only so the translucent core stays clear)
        Repeater {
            model: rim.shadow ? 12 : 0
            Rectangle {
                required property int index
                readonly property int grow: 2 + index * 4
                x: -grow; y: -grow + 5
                width: rim.width + grow * 2; height: rim.height + grow * 2
                radius: opt.r + grow
                color: "transparent"
                border.width: grow
                border.color: Qt.rgba(0, 0, 0, Theme.glass.shadow * 0.015 * (12 - index))
            }
        }

        // 2. Convex overhead liquid meniscus + bottom refracted caustic pool
        Rectangle {
            anchors.fill: parent
            anchors.margins: 1
            radius: Math.max(0, opt.r - 1)
            gradient: Gradient {
                GradientStop { position: 0.00; color: Theme.glassLight(Theme.dark ? 0.24 : 0.42) }
                GradientStop { position: Math.min(0.18, 22 / Math.max(1, rim.height)); color: Theme.glassLight(Theme.dark ? 0.08 : 0.16) }
                GradientStop { position: Math.min(0.42, 56 / Math.max(1, rim.height)); color: "transparent" }
                GradientStop { position: Math.max(0.76, 1 - 40 / Math.max(1, rim.height)); color: "transparent" }
                // Bottom caustic bounce: refracted light pooling softly at the lower curve
                GradientStop { position: 1.00; color: Theme.dark ? Qt.rgba(0.68, 0.86, 1.0, Math.min(0.14, 0.14 * opt.e)) : Theme.glassLight(0.24) }
            }
        }

        // 3. Pointer-reactive liquid specular sheen (zero idle cost: invisible unless hovered)
        Item {
            anchors.fill: parent
            anchors.margins: 1
            clip: true
            visible: !Theme.reduceMotion
            opacity: hh.hovered ? 1.0 : 0.0
            Behavior on opacity { NumberAnimation { duration: Theme.normal; easing.type: Theme.easing } }

            Rectangle {
                readonly property real d: Math.min(260, Math.max(120, Math.min(rim.width, rim.height) * 0.9))
                width: d; height: d
                radius: d / 2
                x: hh.point.position.x - d / 2
                y: hh.point.position.y - d / 2
                Behavior on x { NumberAnimation { duration: Theme.fast; easing.type: Theme.easing } }
                Behavior on y { NumberAnimation { duration: Theme.fast; easing.type: Theme.easing } }
                gradient: Gradient {
                    orientation: Gradient.Horizontal
                    GradientStop { position: 0.0; color: "transparent" }
                    GradientStop { position: 0.5; color: Theme.glassLight(Theme.dark ? 0.13 : 0.22) }
                    GradientStop { position: 1.0; color: "transparent" }
                }
            }
        }

        // 4. Recessed inner optical wall (subtle 3D glass thickness bevel inside the outer lip)
        Rectangle {
            anchors.fill: parent
            anchors.margins: 2
            radius: Math.max(0, opt.r - 2)
            color: "transparent"
            border.width: 1
            border.color: Theme.dark
                ? Qt.rgba(0.62, 0.86, 1.0, Math.min(0.18, 0.18 * opt.e))
                : Qt.rgba(0.05, 0.10, 0.22, Math.min(0.09, 0.09 * opt.e))
        }

        // 5. Dual-tone prismatic Fresnel outer rim (bright catchlights + subtle cyan/lavender dispersion)
        Shape {
            anchors.fill: parent
            preferredRendererType: Shape.CurveRenderer
            ShapePath {
                strokeWidth: -1
                fillRule: ShapePath.OddEvenFill
                fillGradient: LinearGradient {
                    x1: 0; y1: 0
                    x2: Math.min(rim.width, rim.height * 1.5); y2: rim.height
                    GradientStop { position: 0.00; color: Qt.rgba(1.00, 1.00, 1.00, Math.min(1.0, opt.e * 1.15)) }
                    GradientStop { position: 0.24; color: Qt.rgba(0.66, 0.91, 1.00, Math.min(0.85, opt.e * 0.62)) }
                    GradientStop { position: 0.50; color: Qt.rgba(1.00, 1.00, 1.00, Math.min(0.40, opt.e * 0.20)) }
                    GradientStop { position: 0.76; color: Qt.rgba(0.90, 0.78, 1.00, Math.min(0.78, opt.e * 0.52)) }
                    GradientStop { position: 1.00; color: Qt.rgba(1.00, 1.00, 1.00, Math.min(1.0, opt.e * 0.98)) }
                }
                PathRectangle { width: rim.width; height: rim.height; radius: opt.r }
                PathRectangle {
                    x: 1.6; y: 1.6
                    width: Math.max(0, rim.width - 3.2); height: Math.max(0, rim.height - 3.2)
                    radius: Math.max(0, opt.r - 1.6)
                }
            }
        }
    }
}
