import Quickshell
import Quickshell.Wayland
import Quickshell.Io
import QtQuick
import qs.controls
import qs.theme

// Idle screensaver: a full-screen layer with slow drifting colour glows and a
// wandering clock in the theme's colours. Any key, click or mouse move closes it.
// Started by hypridle before the lock (obuntu-screensaver), or:
//   qs -p /usr/share/obuntu/quickshell/shell.qml ipc call screensaver start | stop | isActive
Scope {
    id: ss

    property bool active: false
    // A password prompt ends the screensaver so the prompt can be seen and typed into
    Connections {
        target: FocusGuard
        function onAuthOpenChanged() { if (FocusGuard.authOpen) ss.active = false; }
        // The lock screen takes over: the screensaver ends, and never starts over a locked screen
        function onScreenLocked() { ss.active = false; }
    }

    IpcHandler {
        target: "screensaver"
        function start(): void { if (!FocusGuard.locked) ss.active = true; }
        function stop(): void { ss.active = false; }
        function isActive(): bool { return ss.active; }
    }

    Variants {
        model: Quickshell.screens

        PanelWindow {
            id: win
            required property var modelData
            screen: modelData
            visible: ss.active || fade.opacity > 0.01
            color: "transparent"
            anchors { top: true; bottom: true; left: true; right: true }
            exclusionMode: ExclusionMode.Ignore
            WlrLayershell.layer: WlrLayer.Overlay
            WlrLayershell.namespace: "obuntu-screensaver"
            WlrLayershell.keyboardFocus: ss.active ? WlrKeyboardFocus.Exclusive : WlrKeyboardFocus.None

            // Ignore input for a moment so the event that ended "idle" can't race the start
            property bool armed: false
            property real sx: -1
            property real sy: -1
            Timer { id: arm; interval: 800; onTriggered: win.armed = true }
            Connections {
                target: ss
                function onActiveChanged() {
                    win.armed = false; win.sx = -1; win.sy = -1;
                    if (ss.active) { arm.restart(); focusTimer.restart(); }
                }
            }
            Component.onCompleted: if (ss.active) { arm.restart(); focusTimer.restart(); }
            Timer { id: focusTimer; interval: 50; onTriggered: keys.forceActiveFocus() }
            function wake() { if (win.armed) ss.active = false; }

            Rectangle {
                id: fade
                anchors.fill: parent
                color: Theme.c.bg
                opacity: ss.active ? 1 : 0
                Behavior on opacity { NumberAnimation { duration: ss.active ? 1400 : 250; easing.type: Easing.InOutQuad } }
                clip: true

                // Three soft glows that wander to a new spot every few seconds
                Repeater {
                    model: [Theme.c.accent, Theme.c.accent2, Theme.c.cyan]
                    delegate: Rectangle {
                        id: glow
                        required property var modelData
                        required property int index
                        readonly property real d: Math.min(win.width, win.height) * (0.55 + index * 0.12)
                        width: d; height: d; radius: d / 2
                        color: "transparent"
                        opacity: 0.0
                        // Radial falloff: concentric translucent discs (no shaders, no images)
                        Repeater {
                            model: 6
                            delegate: Rectangle {
                                required property int index
                                readonly property real s: glow.d * (1 - index * 0.15)
                                anchors.centerIn: parent
                                width: s; height: s; radius: s / 2
                                color: Theme.alpha(glow.modelData, 0.035)
                            }
                        }
                        function move() {
                            x = Math.random() * (win.width - d * 0.4) - d * 0.3;
                            y = Math.random() * (win.height - d * 0.4) - d * 0.3;
                        }
                        Behavior on x { NumberAnimation { duration: 14000; easing.type: Easing.InOutSine } }
                        Behavior on y { NumberAnimation { duration: 14000; easing.type: Easing.InOutSine } }
                        Timer {
                            interval: 13000 + glow.index * 1700
                            running: ss.active
                            repeat: true
                            triggeredOnStart: true
                            onTriggered: glow.move()
                        }
                        SequentialAnimation on opacity {
                            running: ss.active
                            loops: Animation.Infinite
                            NumberAnimation { to: 1.0; duration: 6000 + glow.index * 1500; easing.type: Easing.InOutSine }
                            NumberAnimation { to: 0.45; duration: 6000 + glow.index * 1500; easing.type: Easing.InOutSine }
                        }
                    }
                }

                // Clock drifts slowly so nothing sits still on the panel
                Column {
                    id: clock
                    spacing: 4
                    property date now: new Date()
                    Timer { interval: 1000; running: ss.active; repeat: true; triggeredOnStart: true; onTriggered: clock.now = new Date() }
                    function move() {
                        x = win.width * 0.15 + Math.random() * Math.max(0, win.width * 0.7 - width);
                        y = win.height * 0.2 + Math.random() * Math.max(0, win.height * 0.6 - height);
                    }
                    x: (win.width - width) / 2
                    y: (win.height - height) / 2
                    Behavior on x { NumberAnimation { duration: 9000; easing.type: Easing.InOutSine } }
                    Behavior on y { NumberAnimation { duration: 9000; easing.type: Easing.InOutSine } }
                    Timer { interval: 20000; running: ss.active; repeat: true; onTriggered: clock.move() }
                    Text {
                        anchors.horizontalCenter: parent.horizontalCenter
                        text: Qt.formatTime(clock.now, "HH:mm")
                        color: Theme.alpha(Theme.c.fg, 0.75)
                        font.family: Theme.font
                        font.pixelSize: Math.round(Math.min(win.width, win.height) * 0.11)
                        font.weight: Font.Light
                    }
                    Text {
                        anchors.horizontalCenter: parent.horizontalCenter
                        text: Qt.formatDate(clock.now, "dddd d MMMM")
                        color: Theme.alpha(Theme.c.muted, 0.8)
                        font.family: Theme.font
                        font.pixelSize: Math.round(Math.min(win.width, win.height) * 0.022)
                    }
                }
            }

            Item {
                id: keys
                anchors.fill: parent
                focus: true
                Keys.onPressed: ev => { ev.accepted = true; win.wake(); }
                Accessible.role: Accessible.Window
                Accessible.name: "Screensaver"
                Accessible.description: "Press any key or move the mouse to return"
            }
            MouseArea {
                anchors.fill: parent
                hoverEnabled: true
                cursorShape: ss.active ? Qt.BlankCursor : Qt.ArrowCursor
                acceptedButtons: Qt.AllButtons
                onPressed: win.wake()
                onWheel: win.wake()
                // Motion while still arming just records where the pointer rests. Once armed, any
                // real movement wakes: a lone jump (hyprctl movecursor, a warp) is a single event,
                // so it must not be swallowed as the baseline.
                onPositionChanged: m => {
                    if (!win.armed) { win.sx = m.x; win.sy = m.y; return; }
                    if (win.sx < 0 || Math.abs(m.x - win.sx) + Math.abs(m.y - win.sy) > 12) win.wake();
                }
            }
        }
    }
}
