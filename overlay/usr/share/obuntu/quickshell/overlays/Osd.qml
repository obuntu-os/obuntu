import Quickshell
import Quickshell.Wayland
import Quickshell.Hyprland
import Quickshell.Io
import QtQuick
import qs.theme
import qs.controls

// On-screen display for volume / mic / brightness / keyboard backlight.
// Replaces the notification pop-ups: never takes keyboard focus and lets every
// click through (empty input mask), so holding or repeating a key never fights
// with what you are doing. Driven by `obuntu-osd` over IPC:
//   qs -p /usr/share/obuntu/quickshell/shell.qml ipc call osd pop <kind> <percent|-1> <text>
PanelWindow {
    id: osd

    property string kind: "brightness"
    property int pct: -1
    property string label: ""
    property bool shown: false

    readonly property var glyphs: ({
        brightness: "󰃠", kbd: "󰌌", volume: "󰕾", mute: "󰝟",
        headphones: "󰋋", headphones_mute: "󰟎",
        mic: "󰍬", micmute: "󰍭"
    })

    function show(k, p, t) {
        osd.kind = k || "brightness";
        osd.pct = p;
        osd.label = t || "";
        osd.shown = true;
        hideTimer.restart();
    }

    IpcHandler {
        target: "osd"
        function pop(kind: string, percent: int, text: string): void { osd.show(kind, percent, text); }
    }

    Timer { id: hideTimer; interval: 1300; onTriggered: osd.shown = false }

    screen: {
        const mon = Hyprland.focusedMonitor;
        if (mon)
            for (const sc of Quickshell.screens)
                if (sc.name === mon.name) return sc;
        return Quickshell.screens[0];
    }
    visible: shown || fade.running
    anchors.bottom: true
    margins.bottom: 96
    implicitWidth: 260
    implicitHeight: 44
    exclusionMode: ExclusionMode.Ignore
    color: "transparent"
    mask: Region {}                       // click-through
    WlrLayershell.layer: WlrLayer.Overlay
    WlrLayershell.namespace: "obuntu-osd"
    WlrLayershell.keyboardFocus: WlrKeyboardFocus.None

    Rectangle {
        id: card
        anchors.fill: parent
        radius: Theme.panelRadius(Theme.radius)
        color: Theme.panelBg
        border.width: 1
        border.color: Theme.panelBorder
        GlassRim {}
        opacity: osd.shown ? 0.96 : 0
        Behavior on opacity { NumberAnimation { id: fade; duration: Theme.normal } }

        Row {
            anchors.fill: parent
            anchors.leftMargin: 14
            anchors.rightMargin: 14
            spacing: 12

            Text {
                anchors.verticalCenter: parent.verticalCenter
                text: osd.glyphs[osd.kind] || "󰃠"
                color: Theme.c.fg
                font.family: "Symbols Nerd Font"
                font.pixelSize: 16
            }
            Item {
                anchors.verticalCenter: parent.verticalCenter
                width: parent.width - 16 - 12 - 12 - valueText.width
                height: 4
                visible: osd.pct >= 0
                Rectangle { anchors.fill: parent; radius: 2; color: Theme.c.border }
                Rectangle {
                    width: parent.width * Math.max(0, Math.min(100, osd.pct)) / 100
                    height: parent.height
                    radius: 2
                    color: Theme.c.accent
                    Behavior on width { NumberAnimation { duration: Theme.fast } }
                }
            }
            Text {
                id: valueText
                anchors.verticalCenter: parent.verticalCenter
                text: osd.pct >= 0 ? osd.pct + "%" : osd.label
                color: Theme.c.muted
                font.pixelSize: Theme.textMd
                width: osd.pct >= 0 ? 34 : Math.min(200, implicitWidth)
                horizontalAlignment: Text.AlignRight
                elide: Text.ElideRight
            }
        }
    }
}
