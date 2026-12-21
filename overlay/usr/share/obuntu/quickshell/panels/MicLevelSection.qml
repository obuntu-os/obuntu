import Quickshell
import Quickshell.Io
import QtQuick
import QtQuick.Layouts
import qs.controls
import qs.theme

// Sound panel, under Microphone: "Keep my microphone level steady" (built-in laptop mics; on
// by default) and "Test my mic", a live level meter that turns red when the voice clips.
// Backend: obuntu-mic-level (status --json, on/off, test --json).
ColumnLayout {
    id: ml
    property bool shown: false
    property bool available: false
    property bool enabled_: true
    property string codec: ""
    property bool testing: false
    property real level: -120        // dBFS peak of the last 0.1 s
    property int clipped: 0
    property string verdict: ""
    Layout.fillWidth: true
    spacing: 4
    visible: ml.available

    onShownChanged: if (shown) statusProc.running = true
    Component.onCompleted: statusProc.running = true

    Process {
        id: statusProc
        command: ["obuntu-mic-level", "status", "--json"]
        stdout: StdioCollector {
            onStreamFinished: {
                try {
                    const s = JSON.parse(this.text);
                    ml.available = !!s.available;
                    ml.enabled_ = !!s.enabled;
                    ml.codec = (s.cards && s.cards.length) ? (s.cards[0].codec || s.cards[0].name || "") : "";
                } catch (e) {}
            }
        }
    }
    Process {
        id: setProc
        onExited: statusProc.running = true
    }
    Process {
        id: testProc
        command: ["obuntu-mic-level", "test", "--json", "--seconds", "5"]
        stdout: SplitParser {
            onRead: line => {
                try {
                    const j = JSON.parse(line);
                    if (j.level !== undefined) { ml.level = j.level; ml.clipped += j.clipped || 0; }
                    else if (j.text !== undefined) ml.verdict = j.text;
                } catch (e) {}
            }
        }
        onExited: ml.testing = false
    }

    RowLayout {
        Layout.fillWidth: true
        spacing: 10
        Text {
            Layout.fillWidth: true
            text: "Keep my microphone level steady"
            color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textSm
            elide: Text.ElideRight
        }
        ObToggle {
            label: "Keep my microphone level steady"
            description: "Apps can't turn the built-in microphone up until it distorts" + (ml.codec ? " (" + ml.codec + ")" : "")
            checked: ml.enabled_
            onToggled: {
                if (setProc.running) return;
                ml.enabled_ = !ml.enabled_;
                setProc.command = ["obuntu-mic-level", ml.enabled_ ? "on" : "off"];
                setProc.running = true;
            }
        }
    }

    RowLayout {
        Layout.fillWidth: true
        spacing: 10
        ObButton {
            text: ml.testing ? "Listening…" : "Test my mic"
            icon: "󰍬"
            kind: "ghost"
            implicitHeight: 28
            enabled_: !ml.testing
            description: "Records 5 seconds from the microphone and shows the level; nothing is saved"
            onClicked: {
                ml.level = -120; ml.clipped = 0; ml.verdict = ""; ml.testing = true;
                testProc.running = true;
            }
        }
        // Level meter: -60 dBFS .. 0 dBFS; red once anything clips
        Rectangle {
            Layout.fillWidth: true
            implicitHeight: 8
            radius: Theme.radiusXs
            color: Theme.c.surface
            border.color: Theme.c.border
            visible: ml.testing || ml.verdict !== ""
            Accessible.role: Accessible.ProgressBar
            Accessible.name: "Microphone level"
            Rectangle {
                height: parent.height
                radius: Theme.radiusXs
                width: parent.width * Math.max(0, Math.min(1, (ml.level + 60) / 60))
                color: (ml.clipped > 0 || ml.level >= -1) ? Theme.c.red : ml.level > -6 ? Theme.c.yellow : Theme.c.green
                Behavior on width { NumberAnimation { duration: Theme.fast } }
            }
        }
    }
    Text {
        visible: ml.verdict !== ""
        Layout.fillWidth: true
        wrapMode: Text.WordWrap
        text: ml.verdict
        color: ml.clipped > 0 ? Theme.redText : Theme.c.muted
        font.family: Theme.font; font.pixelSize: Theme.textSm
    }
}
