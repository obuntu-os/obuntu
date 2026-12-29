import Quickshell
import Quickshell.Wayland
import Quickshell.Hyprland
import Quickshell.Io
import QtQuick
import QtQuick.Layouts
import qs.controls
import qs.theme
import "../controls/RichTextRender.js" as RT

// Voice pill: shown above the dock while obuntu-dictate's service is listening.
// Reads $XDG_RUNTIME_DIR/obuntu/dictate-hud.json (written by dictate_daemon.py).
// Never takes keyboard focus, so the words keep going into the app you were typing in.
// Obuntu Voice (mode "voice") adds: what it decided (Typed / Command), the
// assistant's answer, and a one-click "I meant the other one" (obuntu-voice flip).
// Voice profiles add who is speaking ("Priya") and the owner's approval card (state
// "approval"): a guest or restricted voice asked for something sensitive. Approve is
// pointer-only and arms after 600 ms (no key or accessibility action approves); the owner
// can also say "approve" / "no".
//
// Corner indicator (setting corner_effect, default on): while Obuntu is listening, thinking or speaking, two thin
// monochrome lines hug the bottom-right corner of the screen in the theme's text colour: they follow your voice
// while listening, breathe while thinking and pulse while Obuntu speaks. It is click-through (never takes a
// click or a key), draws nothing when the screen is locked and disappears the moment the session ends.
PanelWindow {
    id: pill

    readonly property string hudPath: (Quickshell.env("XDG_RUNTIME_DIR") || "/tmp") + "/obuntu/dictate-hud.json"
    property var s: ({ state: "idle", level: 0, levels: [], seconds: 0, text: "", target: "", device: "", message: "",
                       mode: "", route: "", answer: "", can_flip: false, speaker: "", approval_token: "", approval_owner: "",
                       decision: "", label: "", can_undo: false, can_stop: false })
    property bool dismissed: false
    property bool watchBroken: false
    readonly property bool shown: s.state !== "idle" && !dismissed
    readonly property bool voice: s.mode === "voice"
    readonly property bool busy: s.state === "thinking" || s.state === "working" || s.state === "pending"
    readonly property bool asking: s.state === "approval" && !!s.approval_token
    readonly property bool live: s.state === "listening" || s.state === "loading"
    readonly property color tone: s.state === "approval" ? Theme.c.yellow
                                : s.state === "error" ? Theme.c.red
                                : s.state === "answer" ? Theme.c.accent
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
        printErrors: false   // optional file: a missing one is normal, not log spam
        watchChanges: true
        onFileChanged: reload()
        onLoaded: {
            pill.watchBroken = false;
            try {
                const j = JSON.parse(text());
                if (j && j.state) {
                    if (j.state !== pill.s.state || j.answer !== pill.s.answer) pill.dismissed = false;
                    pill.s = j;
                }
            } catch (e) {}
        }
        onLoadFailed: pill.watchBroken = true
        id: hudFile
    }
    // The file appears only after the first dictation; re-attach the watch then
    Timer { interval: 3000; repeat: true; running: pill.watchBroken; onTriggered: hudFile.reload() }

    Process { id: ctl }
    function send(cmd) { ctl.command = ["obuntu-dictate", cmd]; ctl.running = true; }
    function flip() { ctl.command = ["obuntu-voice", "flip"]; ctl.running = true; }
    // One key: Undo takes back typed text, Stop ends the Pilot task the words started
    function undoTyped() { ctl.command = ["obuntu-voice", "undo"]; ctl.running = true; }
    function stopAction() { ctl.command = ["obuntu-voice", "stop-action"]; ctl.running = true; }
    function decide(yes) { ctl.command = ["obuntu-voice", yes ? "approve" : "deny", pill.s.approval_token || ""]; ctl.running = true; }
    // Approve becomes clickable 600 ms after the card appears (no reflex approvals)
    property bool approveArmed: false
    onAskingChanged: { approveArmed = false; if (asking) approveArm.restart(); }
    Timer { id: approveArm; interval: 600; onTriggered: pill.approveArmed = true }

    // ---- corner indicator ----
    property bool cornerPref: true
    property bool locked: false
    property bool speakingNow: false
    readonly property bool cornerWanted: cornerPref && !locked && ((shown && s.state !== "approval") || speakingNow)
    readonly property string cornerMode: speakingNow ? "speaking" : s.state === "listening" ? "listening" : "thinking"
    FileView {
        path: (Quickshell.env("XDG_CONFIG_HOME") || (Quickshell.env("HOME") + "/.config")) + "/obuntu/voice.json"
        printErrors: false
        watchChanges: true
        onFileChanged: reload()
        onLoaded: { try { const j = JSON.parse(text()); pill.cornerPref = !(j && j.corner_effect === false); } catch (e) { pill.cornerPref = true; } }
    }
    FileView {
        path: (Quickshell.env("XDG_RUNTIME_DIR") || "/tmp") + "/obuntu/voice-speaking.json"
        printErrors: false
        watchChanges: true
        onFileChanged: reload()
        onLoaded: { try { pill.speakingNow = !!JSON.parse(text()).speaking; } catch (e) { pill.speakingNow = false; } }
        onLoadFailed: pill.speakingNow = false
    }
    // The lock screen is a separate program: look for it while the indicator would be showing (cheap, every 2 s)
    Process {
        id: lockProbe
        command: ["sh", "-c", "pgrep -x hyprlock >/dev/null 2>&1 && echo 1 || echo 0"]
        stdout: StdioCollector { onStreamFinished: pill.locked = text.trim() === "1" }
    }
    Timer { interval: 2000; repeat: true; triggeredOnStart: true; running: pill.cornerPref && (pill.shown || pill.speakingNow); onTriggered: lockProbe.running = true }
    LazyLoader {
        active: pill.cornerWanted
        PanelWindow {
            id: corner
            screen: pill.screen
            anchors.bottom: true
            anchors.right: true
            implicitWidth: 168
            implicitHeight: 168
            exclusionMode: ExclusionMode.Ignore
            color: "transparent"
            mask: Region {}                                  // click-through
            WlrLayershell.layer: WlrLayer.Overlay
            WlrLayershell.namespace: "obuntu-voice-corner"
            WlrLayershell.keyboardFocus: WlrKeyboardFocus.None
            // 0..1: how strong the line is now (voice level, or a slow wave while thinking / speaking)
            property real wave: 0
            readonly property real lvl: pill.cornerMode === "listening" ? Math.min(1, (pill.s.level || 0) * 1.6) : wave
            NumberAnimation on wave {
                running: !Theme.reduceMotion && pill.cornerMode !== "listening"
                loops: Animation.Infinite
                from: 0; to: 1; duration: pill.cornerMode === "speaking" ? 900 : 2200
                easing.type: Easing.InOutSine
            }
            readonly property real len: 28 + lvl * 120
            readonly property color ink: Theme.alpha(Theme.c.fg, pill.cornerMode === "speaking" ? 0.5 : 0.38)
            Rectangle {                                     // along the bottom edge
                anchors.right: parent.right; anchors.bottom: parent.bottom; anchors.rightMargin: 10; anchors.bottomMargin: 8
                height: 2; radius: 1; width: corner.len; color: corner.ink
                Behavior on width { NumberAnimation { duration: Theme.fast } }
            }
            Rectangle {                                     // along the right edge
                anchors.right: parent.right; anchors.bottom: parent.bottom; anchors.rightMargin: 8; anchors.bottomMargin: 10
                width: 2; radius: 1; height: corner.len * 0.6; color: corner.ink
                Behavior on height { NumberAnimation { duration: Theme.fast } }
            }
            Rectangle {                                     // a short second line, so it reads as a corner and not a scrollbar
                anchors.right: parent.right; anchors.bottom: parent.bottom; anchors.rightMargin: 10; anchors.bottomMargin: 13
                height: 1; radius: 0.5; width: corner.len * 0.5; color: Theme.alpha(corner.ink, 0.5)
                Behavior on width { NumberAnimation { duration: Theme.fast } }
            }
        }
    }

    function clock(n) {
        const m = Math.floor(n / 60), sec = n % 60;
        return m + ":" + (sec < 10 ? "0" : "") + sec;
    }

    Rectangle {
        id: card
        width: Math.min(pill.s.state === "answer" ? 640 : 560, Math.max(340, row.implicitWidth + 28))
        height: Math.max(52, msg.implicitHeight + 26)
        radius: height / 2
        color: Theme.isGlass ? Theme.panelBg : Theme.alpha(Theme.c.bg, 0.96)
        border.width: 1
        border.color: Theme.alpha(pill.tone, 0.55)
        GlassRim {}
        opacity: pill.shown ? 1 : 0
        scale: pill.shown ? 1 : 0.96      // settles in as it fades (no scale change with reduced motion)
        Behavior on opacity { NumberAnimation { duration: Theme.normal; easing.type: Theme.easing } }
        Behavior on scale { NumberAnimation { duration: Theme.normal; easing.type: Theme.easing } }

        RowLayout {
            id: row
            anchors.fill: parent
            anchors.leftMargin: 16
            anchors.rightMargin: 8
            spacing: 12

            // Recording dot (pulses while listening, spinner-like while loading/finishing)
            Rectangle {
                id: recDot
                Layout.alignment: Qt.AlignVCenter
                width: 10; height: 10; radius: width / 2
                color: pill.tone
                // Breathes while listening / working; steady (full opacity) with reduced motion
                SequentialAnimation on opacity {
                    running: !Theme.reduceMotion && (pill.s.state === "listening" || pill.s.state === "loading" || pill.s.state === "finishing" || pill.busy)
                    loops: Animation.Infinite
                    onStopped: recDot.opacity = 1
                    NumberAnimation { to: 0.3; duration: Theme.pulse / 2; easing.type: Easing.InOutSine }
                    NumberAnimation { to: 1.0; duration: Theme.pulse / 2; easing.type: Easing.InOutSine }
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
                        Behavior on height { NumberAnimation { duration: Theme.fast } }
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

            // Obuntu Voice: what the words were taken as
            Rectangle {
                visible: pill.voice && (!!pill.s.label || pill.s.route === "text" || pill.s.route === "command")
                Layout.alignment: Qt.AlignVCenter
                radius: height / 2
                implicitHeight: 22
                implicitWidth: chip.implicitWidth + 16
                color: Theme.alpha(pill.tone, 0.16)
                Text {
                    id: chip
                    anchors.centerIn: parent
                    // what the one key decided ("Typed", "Doing: opening firefox", "Asked Pilot", "Copied" ...)
                    text: pill.s.label ? pill.s.label : (pill.s.route === "command" ? "󰘳 Command" : "󰌌 Typed")
                    Accessible.role: Accessible.StaticText
                    Accessible.name: "Decided: " + text
                    color: Theme.c.fg
                    font.family: Theme.font
                    font.pixelSize: Theme.textSm
                }
            }

            // Who is speaking (voice profiles)
            Text {
                visible: !!pill.s.speaker && pill.voice
                Layout.alignment: Qt.AlignVCenter
                text: "󰀄 " + pill.s.speaker
                color: Theme.c.muted
                font.family: Theme.font
                font.pixelSize: Theme.textSm
                Accessible.name: "Speaking: " + pill.s.speaker
            }

            // Latest words, or the state message (or the assistant's answer)
            Text {
                id: msg
                readonly property bool isAnswer: pill.s.state === "answer"
                // Words you are dictating scroll (latest on the right); messages are read whole, so they wrap
                readonly property bool wraps: isAnswer || pill.s.state === "error" || pill.s.state === "approval"
                Layout.fillWidth: true
                Layout.maximumWidth: isAnswer ? 420 : wraps ? 360 : 300
                Layout.alignment: Qt.AlignVCenter
                elide: wraps ? Text.ElideRight : Text.ElideLeft
                wrapMode: wraps ? Text.WordWrap : Text.NoWrap
                maximumLineCount: isAnswer ? 5 : wraps ? 3 : 1
                font.family: Theme.font
                font.pixelSize: Theme.text
                color: pill.s.text && pill.s.state !== "error" ? Theme.c.fg : Theme.c.muted
                text: {
                    const st = pill.s.state;
                    if (st === "answer") return pill.s.answer ? RT.plainText(pill.s.answer) : pill.s.message;
                    if (st === "thinking" || st === "working" || st === "pending") return pill.s.message || "Thinking…";
                    if (st === "approval") return (pill.s.message || "This needs the owner's OK") + (pill.s.approval_owner ? " — " + pill.s.approval_owner + ", approve?" : "");
                    if (st === "error" || st === "done") return pill.s.message || (st === "done" ? "Done" : "Something went wrong");
                    if (pill.s.text) return pill.s.text.replace(/\n/g, " ⏎ ");
                    if (st === "loading") return "Listening… (loading speech model)";
                    if (st === "finishing") return "Finishing…";
                    if (pill.voice) return "Listening… say something to type, or ask Obuntu to do something";
                    return pill.s.target === "clipboard" ? "Listening… (no text box focused: will copy)" : "Listening…";
                }
            }

            // The owner's approval card: Decline (any way), Approve (pointer only, armed after 600 ms)
            ObButton {
                visible: pill.asking
                Layout.alignment: Qt.AlignVCenter
                kind: "ghost"
                icon: "󰅖"
                text: "Decline"
                onClicked: pill.decide(false)
            }
            Rectangle {
                id: approveBtn
                visible: pill.asking
                Layout.alignment: Qt.AlignVCenter
                implicitHeight: Theme.controlH
                implicitWidth: approveRow.implicitWidth + 28
                radius: height / 2
                opacity: pill.approveArmed ? 1 : 0.45
                color: approveMa.containsMouse && pill.approveArmed ? Qt.lighter(Theme.c.accent, 1.12) : Theme.c.accent
                Accessible.role: Accessible.StaticText          // not a pressable control for automation
                Accessible.name: "Approve: click with the mouse"
                Row {
                    id: approveRow
                    anchors.centerIn: parent
                    spacing: 7
                    Text { text: "󰄬"; color: Theme.onAccent; font.family: Theme.mono; font.pixelSize: Theme.text; anchors.verticalCenter: parent.verticalCenter }
                    Text { text: "Approve"; color: Theme.onAccent; font.family: Theme.font; font.pixelSize: Theme.textMd; font.weight: Font.DemiBold; anchors.verticalCenter: parent.verticalCenter }
                }
                MouseArea {
                    id: approveMa
                    anchors.fill: parent
                    hoverEnabled: true
                    cursorShape: pill.approveArmed ? Qt.PointingHandCursor : Qt.ArrowCursor
                    onClicked: if (pill.approveArmed) pill.decide(true)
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
            // "I meant the other one": undo the typing and run it, or type a command's words instead
            ObButton {
                visible: pill.voice && !!pill.s.can_flip && !pill.live
                Layout.alignment: Qt.AlignVCenter
                kind: "ghost"
                icon: pill.s.route === "command" ? "󰌌" : "󰘳"
                text: pill.s.route === "command" ? "Type it instead" : "Run as command"
                onClicked: pill.flip()
            }
            ObButton {
                visible: pill.voice && !!pill.s.can_undo && !pill.live
                Layout.alignment: Qt.AlignVCenter
                kind: "ghost"
                icon: "󰕌"
                text: "Undo"
                accessibleName: "Undo typed text"
                onClicked: pill.undoTyped()
            }
            ObButton {
                visible: pill.voice && !!pill.s.can_stop && !pill.live
                Layout.alignment: Qt.AlignVCenter
                kind: "ghost"
                icon: "󰓛"
                text: "Stop"
                accessibleName: "Stop the action"
                onClicked: pill.stopAction()
            }
            ObButton {
                visible: pill.s.state === "answer"
                Layout.alignment: Qt.AlignVCenter
                kind: "ghost"
                icon: "󰅖"
                text: ""
                accessibleName: "Dismiss answer"
                onClicked: pill.dismissed = true
            }
        }
    }
}
