import QtQuick
import QtQuick.Layouts

// Text field with leading icon and placeholder. Exposes `input` for focus/keys.
Rectangle {
    id: f
    property alias text: inp.text
    property alias input: inp
    property string placeholder: ""
    property string icon: ""
    property bool password: false
    property int fontSize: Theme.text
    Layout.fillWidth: true
    implicitWidth: 240
    implicitHeight: 36
    radius: Theme.radiusSm + 2
    color: Theme.c.surface
    border.width: 1
    border.color: inp.activeFocus ? Theme.c.accent : Theme.c.border
    Behavior on border.color { ColorAnimation { duration: Theme.fast } }
    RowLayout {
        anchors.fill: parent
        anchors.leftMargin: 12
        anchors.rightMargin: 12
        spacing: 10
        Text {
            visible: f.icon !== ""
            text: f.icon
            color: Theme.c.muted
            font.family: Theme.mono
            font.pixelSize: f.fontSize + 2
        }
        TextInput {
            id: inp
            Layout.fillWidth: true
            verticalAlignment: TextInput.AlignVCenter
            color: Theme.c.fg
            selectionColor: Theme.alpha(Theme.c.accent, 0.4)
            selectedTextColor: Theme.c.fg
            echoMode: f.password ? TextInput.Password : TextInput.Normal
            font.family: Theme.font
            font.pixelSize: f.fontSize
            clip: true
            Text {
                anchors.fill: parent
                verticalAlignment: Text.AlignVCenter
                visible: inp.text.length === 0
                text: f.placeholder
                color: Theme.c.muted
                font: inp.font
                elide: Text.ElideRight
            }
        }
    }
}
