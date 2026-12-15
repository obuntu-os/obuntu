import Quickshell
import Quickshell.Wayland
import Quickshell.Hyprland
import Quickshell.Io
import QtQuick
import QtQuick.Layouts

// Voice typing pill: shown above the dock while obuntu-dictate's service is listening.
// Reads $XDG_RUNTIME_DIR/obuntu/dictate-hud.json (written by dictate_daemon.py).
// Never takes keyboard focus, so the words keep going into the app you were typing in.
PanelWindow {
    id: pill

    readonly property string hudPath: (Quickshell.env("XDG_RUNTIME_DIR") || "/tmp") + "/obuntu/dictate-hud.json"
    property var s: ({ state: "idle", level: 0, levels: [], seconds: 0, text: "", target: "", device: "", message: "" })
    property bool watchBroken: false
    readonly property bool shown: s.state !== "idle"
    readonly property bool live: s.state === "listening" || s.state === "loading"
    readonly property color tone: s.state === "error" ? Theme.c.red
                                : s.state === "done" ? Theme.c.green
                                : s.state === "listening" ? Theme.c.red
                                : Theme.c.accent

    screen: {
        const mon = Hyprland.focusedMonitor;
        if (mon)
            for (const sc of Quickshell.screens)
                if (sc.name === mon.name) return sc;
        return Quickshell.screens[0];
    }
    visible: shown
    anchors.bottom: true
    margins.bottom: 58
    implicitWidth: card.width
    implicitHeight: card.height
    exclusionMode: ExclusionMode.Ignore
    color: "transparent"
    WlrLayershell.layer: WlrLayer.Overlay
    WlrLayershell.namespace: "obuntu-dictate"
    WlrLayershell.keyboardFocus: WlrKeyboardFocus.None

    FileView {
        path: pill.hudPath
        watchChanges: true
        onFileChanged: reload()
        onLoaded: {
            pill.watchBroken = false;
            try { const j = JSON.parse(text()); if (j && j.state) pill.s = j; } catch (e) {}
        }
        onLoadFailed: pill.watchBroken = true
        id: hudFile
    }
    // The file appears only after the first dictation; re-attach the watch then
    Timer { interval: 3000; repeat: true; running: pill.watchBroken; onTriggered: hudFile.reload() }

    Process { id: ctl }
    function send(cmd) { ctl.command = ["obuntu-dictate", cmd]; ctl.running = true; }

    function clock(n) {
        const m = Math.floor(n / 60), sec = n % 60;
        return m + ":" + (sec < 10 ? "0" : "") + sec;
    }

    Rectangle {
        id: card
        width: Math.min(560, Math.max(340, row.implicitWidth + 28))
        height: 52
        radius: height / 2
        color: Theme.alpha(Theme.c.bg, 0.96)
        border.width: 1
        border.color: Theme.alpha(pill.tone, 0.55)
        opacity: pill.shown ? 1 : 0
        Behavior on opacity { NumberAnimation { duration: Theme.normal } }

        RowLayout {
            id: row
            anchors.fill: parent
            anchors.leftMargin: 16
            anchors.rightMargin: 8
            spacing: 12

            // Recording dot (pulses while listening, spinner-like while loading/finishing)
            Rectangle {
                Layout.alignment: Qt.AlignVCenter
                width: 10; height: 10; radius: 5
                color: pill.tone
                SequentialAnimation on opacity {
                    running: pill.s.state === "listening" || pill.s.state === "loading" || pill.s.state === "finishing"
                    loops: Animation.Infinite
                    NumberAnimation { to: 0.3; duration: 600 }
                    NumberAnimation { to: 1.0; duration: 600 }
                }
            }

            // Live level meter
            Row {
                visible: pill.s.state === "listening"
                Layout.alignment: Qt.AlignVCenter
                spacing: 2
                Repeater {
                    model: 20
                    Rectangle {
                        required property int index
                        readonly property var lv: pill.s.levels || []
                        readonly property real v: lv.length ? (lv[Math.max(0, lv.length - 20 + index)] || 0) : 0
                        width: 3
                        height: 4 + Math.min(1, v) * 22
                        radius: 1.5
                        anchors.verticalCenter: parent.verticalCenter
                        color: Theme.alpha(Theme.c.fg, 0.35 + Math.min(1, v) * 0.6)
                        Behavior on height { NumberAnimation { duration: 90 } }
                    }
                }
            }

            Text {
                visible: pill.s.state === "listening"
                text: pill.clock(pill.s.seconds || 0)
                color: Theme.c.muted
                font.family: Theme.mono
                font.pixelSize: Theme.textSm
                Layout.alignment: Qt.AlignVCenter
            }

            // Latest words, or the state message
            Text {
                Layout.fillWidth: true
                Layout.maximumWidth: 300
                Layout.alignment: Qt.AlignVCenter
                elide: Text.ElideLeft
                maximumLineCount: 1
                font.family: Theme.font
                font.pixelSize: Theme.text
                color: pill.s.text && pill.s.state !== "error" ? Theme.c.fg : Theme.c.muted
                text: {
                    const st = pill.s.state;
                    if (st === "error" || st === "done") return pill.s.message || (st === "done" ? "Done" : "Something went wrong");
                    if (pill.s.text) return pill.s.text.replace(/\n/g, " ⏎ ");
                    if (st === "loading") return "Listening… (loading speech model)";
                    if (st === "finishing") return "Finishing…";
                    return pill.s.target === "clipboard" ? "Listening… (no text box focused: will copy)" : "Listening…";
                }
            }

            ObButton {
                visible: pill.live
                Layout.alignment: Qt.AlignVCenter
                kind: "ghost"
                icon: "󰅖"
                text: "Cancel"
                onClicked: pill.send("cancel")
            }
            ObButton {
                visible: pill.live
                Layout.alignment: Qt.AlignVCenter
                kind: "primary"
                icon: "󰄬"
                text: "Done"
                onClicked: pill.send("stop")
            }
        }
    }
}
