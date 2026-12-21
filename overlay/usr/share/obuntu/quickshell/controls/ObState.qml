import QtQuick
import QtQuick.Layouts
import qs.theme

// One look for "nothing here", "working on it" and "that failed", so every panel
// handles the three the same way.
//   ObState { kind: "empty";   title: "Nothing new" }
//   ObState { kind: "loading"; title: "Loading your VPNs" }
//   ObState { kind: "error";   title: "Could not reach the router"; hint: "Check the cable."; action: "Retry"; onActivated: ... }
// Loading breathes gently (steady with reduced motion). Errors are announced to screen readers.
ColumnLayout {
    id: st
    property string kind: "empty"          // "empty" | "loading" | "error"
    property string title: ""
    property string hint: ""
    property string icon: ""               // glyph; a sensible default per kind
    property string action: ""             // button text; empty = no button
    signal activated()

    Layout.fillWidth: true
    spacing: Theme.space1
    readonly property color tone: kind === "error" ? Theme.c.red : Theme.c.muted

    Accessible.role: kind === "error" ? Accessible.AlertMessage : Accessible.StaticText
    Accessible.name: title + (hint !== "" ? ". " + hint : "")

    Text {
        Layout.alignment: Qt.AlignHCenter
        Layout.topMargin: Theme.space2
        text: st.icon !== "" ? st.icon : (st.kind === "error" ? "󰀦" : st.kind === "loading" ? "󰔟" : "󰇘")
        color: st.tone
        font.family: Theme.mono
        font.pixelSize: Theme.iconLg
        SequentialAnimation on opacity {
            running: st.kind === "loading" && st.visible && !Theme.reduceMotion
            loops: Animation.Infinite
            NumberAnimation { to: 0.35; duration: Theme.pulse / 2; easing.type: Easing.InOutSine }
            NumberAnimation { to: 1; duration: Theme.pulse / 2; easing.type: Easing.InOutSine }
        }
    }
    Text {
        Layout.fillWidth: true
        horizontalAlignment: Text.AlignHCenter
        text: st.title
        textFormat: Text.PlainText
        wrapMode: Text.WordWrap
        color: st.kind === "error" ? Theme.redText : Theme.c.fg
        font.family: Theme.font
        font.pixelSize: Theme.text
        font.weight: Font.DemiBold
    }
    Text {
        Layout.fillWidth: true
        visible: st.hint !== ""
        horizontalAlignment: Text.AlignHCenter
        text: st.hint
        textFormat: Text.PlainText
        wrapMode: Text.WordWrap
        color: Theme.c.muted
        font.family: Theme.font
        font.pixelSize: Theme.textSm
    }
    ObButton {
        Layout.alignment: Qt.AlignHCenter
        Layout.topMargin: Theme.space2
        visible: st.action !== ""
        text: st.action
        kind: st.kind === "error" ? "secondary" : "ghost"
        onClicked: st.activated()
    }
}
