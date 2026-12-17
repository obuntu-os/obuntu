import QtQuick
import QtQuick.Layouts
import qs.controls
import qs.theme

// Optional module toggle row: clearly marked Optional (or Installed in Customizer mode).
Rectangle {
    id: row
    property string icon: ""
    property string title: ""
    property string summary: ""
    property string pkgName: ""
    property bool checked: false
    property bool installed: false
    signal toggled()

    Layout.fillWidth: true
    implicitHeight: Math.max(64, inner.implicitHeight + 2 * Theme.space3)
    radius: Theme.radius
    color: checked ? Theme.alpha(Theme.c.accent, Theme.selectedAlpha)
         : ma.containsMouse ? Theme.alpha(Theme.c.fg, Theme.hoverAlpha)
         : Theme.c.surface
    border.width: 1
    border.color: checked ? Theme.c.accent : Theme.c.border
    Behavior on color { ColorAnimation { duration: Theme.fast } }
    Behavior on border.color { ColorAnimation { duration: Theme.fast } }

    MouseArea {
        id: ma
        anchors.fill: parent
        hoverEnabled: true
        cursorShape: Qt.PointingHandCursor
        onClicked: row.toggled()
    }

    RowLayout {
        id: inner
        anchors.fill: parent
        anchors.margins: Theme.space3
        spacing: Theme.space3

        Rectangle {
            Layout.preferredWidth: 32
            Layout.preferredHeight: 32
            Layout.alignment: Qt.AlignTop
            radius: Theme.radiusMd
            color: row.checked ? Theme.alpha(Theme.c.accent, Theme.activeAlpha) : Theme.c.bg
            border.width: 1
            border.color: row.checked ? Theme.c.accent : Theme.c.border
            Text {
                anchors.centerIn: parent
                text: row.icon
                color: row.checked ? Theme.c.accent : Theme.c.muted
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
                    text: row.title
                    color: Theme.c.fg
                    font.family: Theme.font
                    font.pixelSize: Theme.text
                    font.weight: Font.DemiBold
                    elide: Text.ElideRight
                }
                ObChip {
                    text: row.installed ? "Installed" : "Optional"
                    tone: row.installed ? "ok" : "neutral"
                    selected: row.installed
                }
                Text {
                    visible: row.pkgName !== ""
                    text: row.pkgName
                    color: Theme.c.muted
                    font.family: Theme.mono
                    font.pixelSize: Theme.textXs
                }
                Item { Layout.fillWidth: true }
            }

            Text {
                Layout.fillWidth: true
                text: row.summary
                color: Theme.c.muted
                font.family: Theme.font
                font.pixelSize: Theme.textSm
                wrapMode: Text.WordWrap
                maximumLineCount: 2
            }
        }

        ObToggle {
            checked: row.checked
            label: row.title + " (optional)"
            description: row.summary
            onToggled: row.toggled()
        }
    }
}
