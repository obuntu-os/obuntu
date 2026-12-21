import QtQuick
import QtQuick.Layouts
import qs.controls
import qs.theme

// Selectable option card for profiles, window layouts, file managers, browsers, and filesystems.
// Keyboard: Tab to focus, Enter or Space to select.
Rectangle {
    id: card
    property string icon: ""
    property string title: ""
    property string summary: ""
    property string badge: ""
    property string badgeTone: "neutral"
    property bool selected: false
    property bool enabled_: true
    signal clicked()

    Layout.fillWidth: true
    implicitHeight: Math.max(66, bodyCol.implicitHeight + 2 * Theme.space3)
    radius: Theme.radius
    color: selected ? Theme.alpha(Theme.c.accent, Theme.selectedAlpha)
         : ma.pressed ? Theme.alpha(Theme.c.fg, Theme.pressAlpha / 2)
         : ma.containsMouse ? Theme.alpha(Theme.c.fg, Theme.hoverAlpha)
         : Theme.c.surface
    border.width: selected ? 2 : 1
    border.color: selected ? Theme.c.accent : Theme.c.border
    opacity: enabled_ ? 1 : Theme.disabledOpacity
    Behavior on color { ColorAnimation { duration: Theme.fast } }
    Behavior on border.color { ColorAnimation { duration: Theme.fast } }

    activeFocusOnTab: enabled_
    Keys.onPressed: ev => {
        if (Theme.isActivate(ev)) {
            if (card.enabled_) card.clicked();
            ev.accepted = true;
        }
    }
    Accessible.role: Accessible.RadioButton
    Accessible.name: card.title + (card.badge !== "" ? ", " + card.badge : "")
    Accessible.description: card.summary
    Accessible.checkable: true
    Accessible.checked: card.selected
    Accessible.focusable: card.enabled_
    Accessible.onPressAction: if (card.enabled_) card.clicked()
    FocusRing {}

    RowLayout {
        id: bodyCol
        anchors.fill: parent
        anchors.margins: Theme.space3
        spacing: Theme.space3

        Rectangle {
            visible: card.icon !== ""
            Layout.preferredWidth: 34
            Layout.preferredHeight: 34
            Layout.alignment: Qt.AlignTop
            radius: Theme.radiusMd
            color: card.selected ? Theme.alpha(Theme.c.accent, Theme.activeAlpha) : Theme.c.bg
            border.width: 1
            border.color: card.selected ? Theme.c.accent : Theme.c.border
            Text {
                anchors.centerIn: parent
                text: card.icon
                color: card.selected ? Theme.c.accent : Theme.c.fg
                font.family: Theme.mono
                font.pixelSize: Theme.icon
            }
        }

        ColumnLayout {
            Layout.fillWidth: true
            spacing: Theme.space1

            RowLayout {
                Layout.fillWidth: true
                spacing: Theme.space2
                Text {
                    Layout.fillWidth: true
                    text: card.title
                    color: Theme.c.fg
                    font.family: Theme.font
                    font.pixelSize: Theme.text
                    font.weight: Font.DemiBold
                    elide: Text.ElideRight
                }
                ObChip {
                    visible: card.badge !== ""
                    text: card.badge
                    tone: card.selected ? "accent" : card.badgeTone
                    selected: card.selected
                }
            }

            Text {
                Layout.fillWidth: true
                visible: card.summary !== ""
                text: card.summary
                color: Theme.c.muted
                font.family: Theme.font
                font.pixelSize: Theme.textSm
                wrapMode: Text.WordWrap
                maximumLineCount: 3
            }
        }

        Rectangle {
            Layout.preferredWidth: 18
            Layout.preferredHeight: 18
            Layout.alignment: Qt.AlignVCenter
            radius: 9
            color: card.selected ? Theme.c.accent : "transparent"
            border.width: 2
            border.color: card.selected ? Theme.c.accent : Theme.c.muted
            Rectangle {
                anchors.centerIn: parent
                visible: card.selected
                width: 6
                height: 6
                radius: 3
                color: Theme.onAccent
            }
        }
    }

    MouseArea {
        id: ma
        anchors.fill: parent
        hoverEnabled: true
        cursorShape: card.enabled_ ? Qt.PointingHandCursor : Qt.ArrowCursor
        onClicked: if (card.enabled_) card.clicked()
    }
}
