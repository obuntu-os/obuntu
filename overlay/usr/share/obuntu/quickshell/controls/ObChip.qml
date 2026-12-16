import QtQuick
import qs.theme

// Small pill: a status tag ("Connected", "Experimental") or, with `clickable`,
// one choice in a row of options (DNS provider, size, filters).
// tone: "neutral" | "accent" | "ok" | "warn" | "bad". `selected` fills it with the tone.
// Keyboard: clickable chips are Tab stops; Enter or Space picks.
Rectangle {
    id: c
    property string text: ""
    property string tone: "neutral"
    property bool selected: false
    property bool clickable: false
    property string accessibleName: ""
    signal clicked()

    readonly property color toneColor: tone === "accent" ? Theme.c.accent
        : tone === "ok" ? Theme.c.green : tone === "warn" ? Theme.c.yellow
        : tone === "bad" ? Theme.c.red : Theme.c.muted
    implicitHeight: Theme.chipH
    implicitWidth: label.implicitWidth + 2 * Theme.space3
    radius: height / 2
    color: selected ? Theme.alpha(toneColor, Theme.activeAlpha)
         : ma.pressed ? Theme.alpha(Theme.c.fg, Theme.pressAlpha / 2)
         : ma.containsMouse ? Theme.c.surface : "transparent"
    border.width: 1
    border.color: selected ? toneColor : Theme.c.border
    Behavior on color { ColorAnimation { duration: Theme.fast } }

    activeFocusOnTab: clickable
    Keys.onPressed: ev => { if (c.clickable && Theme.isActivate(ev)) { c.clicked(); ev.accepted = true; } }
    Accessible.role: clickable ? Accessible.RadioButton : Accessible.StaticText
    Accessible.name: accessibleName !== "" ? accessibleName : text
    Accessible.checkable: clickable
    Accessible.checked: selected
    Accessible.focusable: clickable
    Accessible.onPressAction: if (c.clickable) c.clicked()
    FocusRing {}

    Text {
        id: label
        anchors.centerIn: parent
        text: c.text
        textFormat: Text.PlainText
        color: c.selected || !c.clickable ? Theme.c.fg : Theme.c.muted
        font.family: Theme.font
        font.pixelSize: Theme.textSm
        font.weight: c.selected ? Font.DemiBold : Font.Normal
    }
    MouseArea {
        id: ma
        anchors.fill: parent
        enabled: c.clickable
        hoverEnabled: true
        cursorShape: Qt.PointingHandCursor
        onClicked: c.clicked()
    }
}
