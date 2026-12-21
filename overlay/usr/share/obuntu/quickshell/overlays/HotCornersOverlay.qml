import Quickshell
import Quickshell.Wayland
import Quickshell.Hyprland
import QtQuick
import qs.controls

// macOS-style Hot Corners: lightweight 3x3 px invisible edge sensors on WlrLayer.Overlay.
// Only corners with an action other than "off" create a PanelWindow sensor (zero sensors for "off").
// Respects hotCornerDelayMs dwell timer, lock-screen state, and fullscreen suppression.
Scope {
    id: hc
    property var expose: null

    readonly property var corners: expose ? expose.hotCorners : ({
        topLeft: "all",
        topRight: "off",
        bottomLeft: "off",
        bottomRight: "off"
    })
    readonly property int delayMs: expose ? expose.hotCornerDelayMs : 120
    readonly property bool disableInFullscreen: expose ? expose.disableHotCornersInFullscreen : true
    readonly property bool overlayOpen: expose ? expose.open : false

    // Optional test hooks for offscreen smoke verification
    property bool stubFullscreen: false
    property string lastTriggered: ""

    function activeWindowFullscreen() {
        if (hc.stubFullscreen) return true;
        try {
            const top = Hyprland.activeToplevel;
            if (!top || !top.lastIpcObject) return false;
            return !!(top.lastIpcObject.fullscreen || top.lastIpcObject.fullscreenClient);
        } catch (e) {
            return false;
        }
    }

    function shouldSuppress(corner) {
        const action = hc.corners ? hc.corners[corner] : "off";
        if (!action || action === "off") return true;
        if (FocusGuard.locked || FocusGuard.authOpen || FocusGuard.capturing) return true;
        if (hc.overlayOpen) return true;
        if (hc.disableInFullscreen && hc.activeWindowFullscreen()) return true;
        return false;
    }

    function fireCorner(corner) {
        if (hc.shouldSuppress(corner)) return false;
        const action = hc.corners[corner];
        hc.lastTriggered = corner + ":" + action;
        if (hc.expose && hc.expose.stubMode) {
            if (action === "all") hc.expose.openMode("all");
            else if (action === "app") hc.expose.openMode("app");
            return true;
        }
        Quickshell.execDetached(["obuntu-expose", "trigger-corner", corner]);
        return true;
    }

    readonly property var sensorSpecs: {
        const c = hc.corners || {};
        const names = ["topLeft", "topRight", "bottomLeft", "bottomRight"];
        const screens = Quickshell.screens;
        const out = [];
        for (let s = 0; s < screens.length; s++) {
            for (let i = 0; i < names.length; i++) {
                const corner = names[i];
                const action = c[corner] || "off";
                if (action !== "off") {
                    out.push({
                        screen: screens[s],
                        corner: corner,
                        action: action
                    });
                }
            }
        }
        return out;
    }

    Variants {
        id: cornerSensors
        model: hc.sensorSpecs

        PanelWindow {
            id: sensor
            required property var modelData
            readonly property var controller: hc
            readonly property string cornerName: modelData.corner
            readonly property bool isTop: cornerName === "topLeft" || cornerName === "topRight"
            readonly property bool isLeft: cornerName === "topLeft" || cornerName === "bottomLeft"

            screen: modelData.screen
            visible: !FocusGuard.locked && !FocusGuard.authOpen && !FocusGuard.capturing && !hc.overlayOpen
            onVisibleChanged: if (!visible) dwellTimer.stop()
            color: "transparent"
            anchors {
                top: sensor.isTop
                bottom: !sensor.isTop
                left: sensor.isLeft
                right: !sensor.isLeft
            }
            implicitWidth: 3
            implicitHeight: 3
            exclusiveZone: 0
            WlrLayershell.layer: WlrLayer.Overlay
            WlrLayershell.exclusionMode: ExclusionMode.Ignore
            WlrLayershell.keyboardFocus: WlrKeyboardFocus.None
            WlrLayershell.namespace: "obuntu-hotcorner-" + sensor.cornerName

            property bool armed: true

            Timer {
                id: dwellTimer
                interval: Math.max(0, hc.delayMs)
                repeat: false
                onTriggered: {
                    if (!sensor.armed || !edgeMa.containsMouse) return;
                    sensor.armed = false;
                    cooldownTimer.restart();
                    hc.fireCorner(sensor.cornerName);
                }
            }

            Timer {
                id: cooldownTimer
                interval: 600
                repeat: false
                onTriggered: if (!edgeMa.containsMouse) sensor.armed = true
            }

            MouseArea {
                id: edgeMa
                anchors.fill: parent
                hoverEnabled: true
                acceptedButtons: Qt.NoButton
                onEntered: {
                    if (!sensor.armed) return;
                    if (hc.delayMs <= 0) {
                        sensor.armed = false;
                        cooldownTimer.restart();
                        hc.fireCorner(sensor.cornerName);
                    } else {
                        dwellTimer.restart();
                    }
                }
                onExited: {
                    dwellTimer.stop();
                    if (!cooldownTimer.running) sensor.armed = true;
                }
            }
        }
    }
}
