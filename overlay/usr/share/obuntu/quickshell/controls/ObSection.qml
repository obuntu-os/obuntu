import QtQuick
import QtQuick.Layouts
import qs.theme

// Section header: a small muted label that introduces a group of rows
// ("Output", "DNS provider", "Paired devices"), with an optional text action on
// the right ("Rescan", "Clear"). Sentence case, one size, one weight everywhere.
RowLayout {
    id: sh
    property string text: ""
    property string action: ""          // right-hand text button; empty = none
    signal activated()

    Layout.fillWidth: true
    Layout.topMargin: Theme.space2 - 2
    spacing: Theme.space2

    Text {
        Layout.fillWidth: true
        text: sh.text
        textFormat: Text.PlainText
        color: Theme.c.muted
        font.family: Theme.font
        font.pixelSize: Theme.textSm
        font.weight: Font.DemiBold
        elide: Text.ElideRight
        Accessible.role: Accessible.Heading
        Accessible.name: sh.text
    }
    Text {
        id: act
        visible: sh.action !== ""
        text: sh.action
        color: Theme.c.accent
        font.family: Theme.font
        font.pixelSize: Theme.textSm
        font.underline: am.containsMouse || activeFocus
        activeFocusOnTab: visible
        Keys.onPressed: ev => { if (Theme.isActivate(ev)) { sh.activated(); ev.accepted = true; } }
        Accessible.role: Accessible.Button
        Accessible.name: sh.action
        Accessible.onPressAction: sh.activated()
        FocusRing { gap: 1 }
        MouseArea {
            id: am
            anchors.fill: parent
            hoverEnabled: true
            cursorShape: Qt.PointingHandCursor
            onClicked: sh.activated()
        }
    }
}
