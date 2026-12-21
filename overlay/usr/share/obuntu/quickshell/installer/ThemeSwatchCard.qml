import QtQuick
import QtQuick.Layouts
import qs.controls
import qs.theme

// Compact visual theme swatch card populated dynamically from colors.toml metadata.
Rectangle {
    id: swatch
    property var themeData: ({})
    property bool selected: false
    signal clicked()

    readonly property color previewBg: themeData && themeData.bg ? themeData.bg : Theme.c.bg
    readonly property color previewSurface: themeData && themeData.surface ? themeData.surface : Theme.c.surface
    readonly property color previewAccent: themeData && themeData.accent ? themeData.accent : Theme.c.accent
    readonly property color previewAccent2: themeData && themeData.accent2 ? themeData.accent2 : Theme.c.accent2
    readonly property color previewFg: themeData && themeData.fg ? themeData.fg : Theme.c.fg
    readonly property color previewBorder: themeData && themeData.border ? themeData.border : Theme.c.border

    Layout.fillWidth: true
    implicitHeight: 82
    radius: Theme.radius
    color: selected ? Theme.alpha(Theme.c.accent, Theme.selectedAlpha)
         : ma.containsMouse ? Theme.alpha(Theme.c.fg, Theme.hoverAlpha)
         : Theme.c.surface
    border.width: selected ? 2 : 1
    border.color: selected ? Theme.c.accent : Theme.c.border
    Behavior on color { ColorAnimation { duration: Theme.fast } }
    Behavior on border.color { ColorAnimation { duration: Theme.fast } }

    activeFocusOnTab: true
    Keys.onPressed: ev => {
        if (Theme.isActivate(ev)) { swatch.clicked(); ev.accepted = true; }
    }
    Accessible.role: Accessible.RadioButton
    Accessible.name: (themeData && themeData.name ? themeData.name : "Theme") + " theme"
    Accessible.checkable: true
    Accessible.checked: swatch.selected
    Accessible.focusable: true
    Accessible.onPressAction: swatch.clicked()
    FocusRing {}

    ColumnLayout {
        anchors.fill: parent
        anchors.margins: Theme.space2
        spacing: Theme.space2

        // Mini palette preview strip using the theme's own live colours
        Rectangle {
            Layout.fillWidth: true
            Layout.preferredHeight: 34
            radius: Theme.radiusSm
            color: swatch.previewBg
            border.width: 1
            border.color: swatch.previewBorder

            RowLayout {
                anchors.fill: parent
                anchors.margins: Theme.space1
                spacing: Theme.space1

                Rectangle {
                    Layout.fillHeight: true
                    Layout.preferredWidth: 26
                    radius: Theme.radiusXs
                    color: swatch.previewSurface
                }
                Item { Layout.fillWidth: true }
                Repeater {
                    model: [swatch.previewAccent, swatch.previewAccent2, swatch.previewFg]
                    delegate: Rectangle {
                        required property color modelData
                        width: 12
                        height: 12
                        radius: width / 2
                        color: modelData
                        Layout.alignment: Qt.AlignVCenter
                    }
                }
            }
        }

        RowLayout {
            Layout.fillWidth: true
            spacing: Theme.space1
            Text {
                Layout.fillWidth: true
                text: swatch.themeData && swatch.themeData.name ? swatch.themeData.name : ""
                color: Theme.c.fg
                font.family: Theme.font
                font.pixelSize: Theme.textSm
                font.weight: swatch.selected ? Font.DemiBold : Font.Normal
                elide: Text.ElideRight
            }
            Text {
                text: swatch.themeData && swatch.themeData.appearance === "light" ? "Light" : "Dark"
                color: Theme.c.muted
                font.family: Theme.font
                font.pixelSize: Theme.textXs
            }
        }
    }

    MouseArea {
        id: ma
        anchors.fill: parent
        hoverEnabled: true
        cursorShape: Qt.PointingHandCursor
        onClicked: swatch.clicked()
    }
}
