import QtQuick
import QtQuick.Layouts

// List row: icon (glyph or image), title, optional subtitle and trailing detail.
// Used by menus, panels, the AI Hub and the launcher.
Item {
    id: r
    property string icon: ""
    property string image: ""          // file/icon URL; wins over glyph when set
    property string label: ""
    property string sublabel: ""
    property string detail: ""
    property bool active: false        // persistent state (e.g. connected)
    property bool selected: false      // keyboard focus
    property bool chevron: false
    property color tint: Theme.c.fg
    property int height_: sublabel !== "" ? 46 : Theme.rowH
    signal clicked()
    signal hovered()

    Layout.fillWidth: true
    implicitWidth: 280
    implicitHeight: height_

    Rectangle {
        anchors.fill: parent
        radius: Theme.radiusSm + 2
        color: r.active || r.selected ? Theme.alpha(Theme.c.accent, r.active ? 0.18 : 0.13)
             : (ma.containsMouse ? Theme.c.surface : "transparent")
        Behavior on color { ColorAnimation { duration: Theme.fast } }
    }
    RowLayout {
        anchors.fill: parent
        anchors.leftMargin: 10
        anchors.rightMargin: 10
        spacing: 12
        Item {
            Layout.preferredWidth: r.sublabel !== "" ? 28 : 20
            Layout.preferredHeight: Layout.preferredWidth
            visible: r.icon !== "" || r.image !== ""
            Image {
                anchors.fill: parent
                visible: r.image !== ""
                source: r.image
                sourceSize.width: 64
                sourceSize.height: 64
                fillMode: Image.PreserveAspectFit
                smooth: true
                asynchronous: true
            }
            Text {
                anchors.centerIn: parent
                visible: r.image === ""
                text: r.icon
                color: r.active || r.selected ? Theme.c.accent : r.tint
                font.family: Theme.mono
                font.pixelSize: r.sublabel !== "" ? 18 : 15
            }
        }
        ColumnLayout {
            Layout.fillWidth: true
            spacing: 1
            Text {
                Layout.fillWidth: true
                text: r.label
                color: r.active || r.selected ? Theme.c.fg : r.tint
                font.family: Theme.font
                font.pixelSize: Theme.text
                font.weight: r.active || r.selected ? Font.DemiBold : Font.Normal
                elide: Text.ElideRight
            }
            Text {
                Layout.fillWidth: true
                visible: r.sublabel !== ""
                text: r.sublabel
                color: Theme.c.muted
                font.family: Theme.font
                font.pixelSize: Theme.textSm
                elide: Text.ElideRight
            }
        }
        Text {
            visible: r.detail !== ""
            text: r.detail
            color: Theme.c.muted
            font.family: Theme.font
            font.pixelSize: Theme.textSm
        }
        Text {
            visible: r.chevron
            text: "󰅂"
            color: Theme.c.muted
            font.family: Theme.mono
            font.pixelSize: 13
        }
    }
    MouseArea {
        id: ma
        anchors.fill: parent
        hoverEnabled: true
        cursorShape: Qt.PointingHandCursor
        onEntered: r.hovered()
        onClicked: r.clicked()
    }
}
