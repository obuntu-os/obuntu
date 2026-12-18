import Quickshell
import Quickshell.Wayland
import Quickshell.Hyprland
import QtQuick
import qs.controls
import qs.theme

// Click-through magnetic Aero Snap preview overlay for floating windows.
// Driven by `obuntu-window gestures` over IPC (`snapPreview show/hide/isOpen`).
// Uses an empty input mask and WlrKeyboardFocus.None so it never intercepts
// pointer drags or keyboard input, and self-clears via a 4 s safety timer.
PanelWindow {
    id: snap

    property var theme: Theme.c
    property bool shown: false
    property bool animateGeometry: false
    property int previewX: 0
    property int previewY: 0
    property int previewW: 0
    property int previewH: 0
    property string zoneLabel: ""
    property var targetScreen: null

    readonly property color accentCol: (snap.theme && snap.theme.accent) ? snap.theme.accent : Theme.c.accent
    readonly property color surfaceCol: (snap.theme && snap.theme.surface) ? snap.theme.surface : Theme.c.surface
    readonly property color fgCol: (snap.theme && snap.theme.fg) ? snap.theme.fg : Theme.c.fg

    function findScreenForRect(rx, ry, rw, rh) {
        const cx = rx + rw / 2;
        const cy = ry + rh / 2;
        const screens = Quickshell.screens;
        for (let i = 0; i < screens.length; i++) {
            const sc = screens[i];
            if (sc && cx >= sc.x && cx < sc.x + sc.width && cy >= sc.y && cy < sc.y + sc.height)
                return sc;
        }
        const mon = Hyprland.focusedMonitor;
        if (mon) {
            for (let i = 0; i < screens.length; i++)
                if (screens[i] && screens[i].name === mon.name) return screens[i];
        }
        return screens.length ? screens[0] : null;
    }

    function show(x, y, w, h, label) {
        if (FocusGuard.locked) {
            snap.hide();
            return;
        }
        const wasShown = snap.shown;
        const sc = snap.findScreenForRect(x, y, w, h);
        const sx = (sc && typeof sc.x === "number") ? sc.x : 0;
        const sy = (sc && typeof sc.y === "number") ? sc.y : 0;
        snap.targetScreen = sc;
        if (!wasShown) snap.animateGeometry = false;
        snap.previewX = x - sx;
        snap.previewY = y - sy;
        snap.previewW = Math.max(0, w);
        snap.previewH = Math.max(0, h);
        snap.zoneLabel = label || "";
        snap.shown = true;
        safetyTimer.restart();
        if (!wasShown) {
            Qt.callLater(() => {
                if (snap.shown) snap.animateGeometry = true;
            });
        }
    }

    function hide() {
        safetyTimer.stop();
        snap.shown = false;
        snap.animateGeometry = false;
    }

    // Safety guard: preview can never stay stuck on screen if the daemon exits mid-drag
    Timer {
        id: safetyTimer
        interval: 4000
        repeat: false
        onTriggered: snap.hide()
    }

    screen: {
        if (snap.targetScreen) return snap.targetScreen;
        const mon = Hyprland.focusedMonitor;
        if (mon) {
            for (const sc of Quickshell.screens)
                if (sc.name === mon.name) return sc;
        }
        return Quickshell.screens.length ? Quickshell.screens[0] : null;
    }

    visible: snap.shown || fadeAnim.running
    anchors {
        top: true
        bottom: true
        left: true
        right: true
    }
    exclusionMode: ExclusionMode.Ignore
    color: "transparent"
    mask: Region {}
    WlrLayershell.layer: WlrLayer.Overlay
    WlrLayershell.namespace: "obuntu-snap-preview"
    WlrLayershell.keyboardFocus: WlrKeyboardFocus.None

    Rectangle {
        id: previewBox
        Accessible.ignored: true

        x: snap.previewX
        y: snap.previewY
        width: snap.previewW
        height: snap.previewH
        radius: Theme.radiusLg
        color: Theme.alpha(snap.accentCol, Theme.activeAlpha)
        border.width: Theme.focusWidth
        border.color: Theme.alpha(snap.accentCol, 0.85)
        opacity: snap.shown ? 1 : 0

        Behavior on x {
            enabled: snap.animateGeometry
            NumberAnimation { duration: Theme.fast; easing.type: Theme.easing }
        }
        Behavior on y {
            enabled: snap.animateGeometry
            NumberAnimation { duration: Theme.fast; easing.type: Theme.easing }
        }
        Behavior on width {
            enabled: snap.animateGeometry
            NumberAnimation { duration: Theme.fast; easing.type: Theme.easing }
        }
        Behavior on height {
            enabled: snap.animateGeometry
            NumberAnimation { duration: Theme.fast; easing.type: Theme.easing }
        }
        Behavior on opacity {
            NumberAnimation { id: fadeAnim; duration: Theme.fast; easing.type: Theme.easing }
        }

        // Subtle inner highlight frame
        Rectangle {
            anchors.fill: parent
            anchors.margins: Theme.space1
            radius: Theme.radius
            color: "transparent"
            border.width: 1
            border.color: Theme.alpha(snap.surfaceCol, 0.35)
        }

        // Centered translucent pill badge displaying the snap zone label
        Rectangle {
            id: labelPill
            visible: snap.zoneLabel.length > 0 && previewBox.width >= implicitWidth + Theme.space4 && previewBox.height >= implicitHeight + Theme.space4
            anchors.centerIn: parent
            implicitWidth: badgeText.implicitWidth + Theme.space4 * 2
            implicitHeight: Math.max(Theme.controlH, badgeText.implicitHeight + Theme.space2 * 2)
            radius: height / 2
            color: Theme.alpha(snap.surfaceCol, 0.90)
            border.width: 1
            border.color: Theme.alpha(snap.accentCol, 0.70)

            Text {
                id: badgeText
                anchors.centerIn: parent
                text: snap.zoneLabel
                color: snap.fgCol
                font.family: Theme.font
                font.pixelSize: Theme.text
                font.weight: Font.DemiBold
            }
        }
    }
}
