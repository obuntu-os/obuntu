import Quickshell
import Quickshell.Wayland
import Quickshell.Hyprland
import Quickshell.Io
import QtQuick
import QtQuick.Layouts

// Native Obuntu Live Computer-Control HUD Overlay (transparent & click-through!)
// Reads strict 0700 $XDG_RUNTIME_DIR/obuntu/computer/hud.json, uses cryptographic 128-bit
// confirmation nonces, hides itself automatically during screen captures (zero OCR bleed),
// excludes itself from AT-SPI (`Accessible.ignored: true`), and makes Approve pointer-only!
PanelWindow {
    id: hud
    required property var theme

    readonly property string runtimeDir: Quickshell.env("XDG_RUNTIME_DIR")
        ? (Quickshell.env("XDG_RUNTIME_DIR") + "/obuntu/computer")
        : ((Quickshell.env("XDG_STATE_HOME") || ((Quickshell.env("HOME") || "") + "/.local/state")) + "/obuntu/computer-run")
    readonly property bool isPrimary: !Hyprland.focusedMonitor || !hud.screen || Hyprland.focusedMonitor.name === hud.screen.name
    property bool active: false
    property bool capturing: false
    property string status: "idle" // idle | active | guide | paused | confirm | done | aborted
    property string modelName: ""
    property string caption: ""
    property int stepNum: 0
    property int maxSteps: 0
    property var targetBox: null
    property string targetLabel: ""
    property var ripplePos: null
    property var confirmObj: null

    readonly property bool isVisible: status !== "idle" && (active || status === "done" || status === "aborted")
    readonly property bool targetOnThisScreen: {
        if (!hud.targetBox) return false;
        const sx = hud.screen ? hud.screen.x : 0;
        const sy = hud.screen ? hud.screen.y : 0;
        const tx1 = hud.targetBox.x - sx;
        const ty1 = hud.targetBox.y - sy;
        const tx2 = tx1 + hud.targetBox.w;
        const ty2 = ty1 + hud.targetBox.h;
        return tx2 > 0 && tx1 < hud.width && ty2 > 0 && ty1 < hud.height;
    }
    readonly property color accentColor: {
        if (status === "confirm" || status === "paused") return hud.theme.yellow;
        if (status === "aborted") return hud.theme.red;
        if (status === "done" || status === "guide") return hud.theme.green;
        return hud.theme.cyan;
    }

    visible: isVisible
    anchors {
        top: true
        bottom: true
        left: true
        right: true
    }
    exclusionMode: ExclusionMode.Ignore
    color: "transparent"
    WlrLayershell.layer: WlrLayer.Overlay
    WlrLayershell.namespace: "obuntu-computer-hud"
    WlrLayershell.keyboardFocus: (confirmObj && isPrimary) ? WlrKeyboardFocus.Exclusive : WlrKeyboardFocus.None

    // Click-through everywhere except the compact top pill and optional confirmation dialog (primary screen only)
    mask: Region {
        Region { item: hud.isPrimary ? controlPill : null }
        Region { item: (hud.confirmObj && hud.isPrimary) ? confirmCard : null }
    }

    function sendDecision(dec) {
        if (!hud.confirmObj) return;
        const payload = JSON.stringify({ nonce: hud.confirmObj.nonce, decision: dec, ts: Date.now() / 1000 });
        const dst = hud.runtimeDir + "/confirm.resp.json";
        const tmp = dst + ".tmp";
        Quickshell.execDetached([
            "sh", "-c",
            "umask 077 && printf '%s\\n' \"$1\" > \"$2\" && mv -f \"$2\" \"$3\"",
            "_", payload, tmp, dst
        ]);
    }

    function togglePause() {
        const pf = hud.runtimeDir + "/pause";
        if (hud.status === "paused") {
            Quickshell.execDetached(["rm", "-f", pf]);
        } else {
            Quickshell.execDetached(["touch", pf]);
        }
    }

    function emergencyStop() {
        Quickshell.execDetached(["obuntu-computer-esc", "--stop"]);
    }

    FileView {
        id: hudFile
        path: hud.runtimeDir + "/hud.json"
        watchChanges: true
        onFileChanged: reload()
        onLoaded: {
            try {
                const s = JSON.parse(text());
                if (!s) return;
                hud.active = !!s.active;
                hud.capturing = !!s.capturing;
                hud.status = s.status || "idle";
                hud.modelName = s.model || "";
                hud.caption = s.caption || "";
                hud.stepNum = s.step || 0;
                hud.maxSteps = s.max_steps || 0;
                hud.targetBox = s.target || null;
                hud.targetLabel = s.target_label || "";
                hud.ripplePos = s.ripple || null;
                hud.confirmObj = s.confirm || null;
                if (hud.confirmObj && hud.isPrimary) {
                    confirmKeyCatcher.forceActiveFocus();
                }
            } catch (e) {}
        }
        onLoadFailed: {
            hud.active = false;
            hud.capturing = false;
            hud.status = "idle";
            hud.confirmObj = null;
        }
    }

    // Fail-closed: Escape aborts; Return intentionally does NOTHING (Approve is pointer-only!)
    Item {
        id: confirmKeyCatcher
        focus: !!hud.confirmObj && hud.isPrimary
        Keys.onEscapePressed: hud.sendDecision("abort")
    }

    Item {
        anchors.fill: parent
        opacity: hud.capturing ? 0.0 : 1.0
        Accessible.ignored: true

        // 1. Crisp static edge border (static to avoid GPU churn & dHash noise during captures)
        Rectangle {
            anchors.fill: parent
            color: "transparent"
            border.color: hud.accentColor
            border.width: 3
            opacity: 0.72
        }

        // 2. Animated Target Highlight Box + Viewport-Clamped Callout Label (click-through)
        Item {
            id: targetHighlight
            visible: hud.targetOnThisScreen
            x: hud.targetBox ? (hud.targetBox.x - (hud.screen ? hud.screen.x : 0) - 4) : 0
            y: hud.targetBox ? (hud.targetBox.y - (hud.screen ? hud.screen.y : 0) - 4) : 0
            width: hud.targetBox ? (hud.targetBox.w + 8) : 0
            height: hud.targetBox ? (hud.targetBox.h + 8) : 0

            Behavior on x { NumberAnimation { duration: 140; easing.type: Easing.OutCubic } }
            Behavior on y { NumberAnimation { duration: 140; easing.type: Easing.OutCubic } }
            Behavior on width { NumberAnimation { duration: 140 } }
            Behavior on height { NumberAnimation { duration: 140 } }

            Rectangle {
                anchors.fill: parent
                radius: 4
                color: Qt.rgba(hud.accentColor.r, hud.accentColor.g, hud.accentColor.b, 0.14)
                border.color: hud.accentColor
                border.width: 2
            }

            TextMetrics {
                id: tgtMetrics
                font: tgtTxt.font
                text: hud.targetLabel
            }

            Rectangle {
                id: targetBadge
                visible: hud.targetLabel.length > 0
                radius: 2
                color: hud.theme.bg
                border.color: hud.accentColor
                border.width: 1
                width: Math.min(Math.max(120, hud.width - 16), Math.ceil(tgtMetrics.width) + 14)
                height: 20
                // Clamp horizontally & vertically inside this monitor's viewport (flip below box if near top edge)
                x: Math.max(8 - targetHighlight.x, Math.min(0, hud.width - targetHighlight.x - width - 8))
                y: Math.max(4, Math.min(hud.height - height - 4, targetHighlight.y < 30 ? (targetHighlight.y + targetHighlight.height + 4) : (targetHighlight.y - height - 4))) - targetHighlight.y

                Text {
                    id: tgtTxt
                    anchors.centerIn: parent
                    width: parent.width - 10
                    horizontalAlignment: Text.AlignHCenter
                    elide: Text.ElideRight
                    text: hud.targetLabel
                    color: hud.accentColor
                    font.family: "JetBrains Mono"
                    font.pixelSize: 11
                    font.bold: true
                }
            }
        }

        // 3. Click Ripple Ring (click-through)
        Rectangle {
            visible: !!hud.ripplePos
            x: hud.ripplePos ? (hud.ripplePos.x - (hud.screen ? hud.screen.x : 0) - 16) : -100
            y: hud.ripplePos ? (hud.ripplePos.y - (hud.screen ? hud.screen.y : 0) - 16) : -100
            width: 32
            height: 32
            radius: 16
            color: "transparent"
            border.color: hud.accentColor
            border.width: 2
            opacity: 0.9
        }

        // 4. Compact Interactive Control Pill (auto-parks to bottom if target overlaps top-center!)
        Rectangle {
            id: controlPill
            visible: hud.isPrimary
            readonly property bool parkedBottom: {
                if (!hud.targetOnThisScreen || hud.confirmObj) return false;
                const sx = hud.screen ? hud.screen.x : 0;
                const sy = hud.screen ? hud.screen.y : 0;
                const tx1 = hud.targetBox.x - sx;
                const ty1 = hud.targetBox.y - sy;
                const tx2 = tx1 + hud.targetBox.w;
                const ty2 = ty1 + hud.targetBox.h;
                const px1 = (hud.width - width) / 2 - 14;
                const px2 = px1 + width + 28;
                return ty2 > 24 && ty1 < 86 && tx2 > px1 && tx1 < px2;
            }
            anchors.horizontalCenter: parent.horizontalCenter
            y: parkedBottom ? Math.max(32, parent.height - height - 52) : 32
            Behavior on y { NumberAnimation { duration: 120; easing.type: Easing.OutCubic } }
            radius: 3
            color: hud.theme.bg
            border.color: hud.accentColor
            border.width: 1
            implicitWidth: Math.min(parent.width - 40, pillRow.implicitWidth + 24)
            implicitHeight: 32

            RowLayout {
                id: pillRow
                anchors.centerIn: parent
                spacing: 10

                Text {
                    text: hud.status === "guide" ? "◈ GUIDE" : (hud.status === "confirm" ? "⚠ CONFIRM" : "✦ PILOT")
                    color: hud.accentColor
                    font.family: "JetBrains Mono"
                    font.pixelSize: 11
                    font.bold: true
                }

                Text {
                    visible: hud.modelName.length > 0
                    text: hud.modelName
                    color: hud.theme.muted
                    font.family: "JetBrains Mono"
                    font.pixelSize: 10
                }

                Text {
                    text: (hud.stepNum > 0 && hud.maxSteps > 0 ? ("[" + hud.stepNum + "/" + hud.maxSteps + "] ") : "") + (hud.caption || "Working...")
                    color: hud.theme.fg
                    font.family: "JetBrains Mono"
                    font.pixelSize: 11
                    elide: Text.ElideRight
                    Layout.maximumWidth: 420
                }

                Text {
                    visible: hud.active
                    text: hud.status === "paused" ? "[Resume]" : "[Pause]"
                    color: hud.theme.yellow
                    font.family: "JetBrains Mono"
                    font.pixelSize: 11
                    font.bold: true
                    MouseArea {
                        anchors.fill: parent
                        cursorShape: Qt.PointingHandCursor
                        onClicked: hud.togglePause()
                    }
                }

                Text {
                    visible: hud.active
                    text: "[Stop · Esc×2]"
                    color: hud.theme.red
                    font.family: "JetBrains Mono"
                    font.pixelSize: 11
                    font.bold: true
                    MouseArea {
                        anchors.fill: parent
                        cursorShape: Qt.PointingHandCursor
                        onClicked: hud.emergencyStop()
                    }
                }
            }
        }

        // 5. Sensitive-Action Confirmation Gate Card (primary screen only; pointer-only Approve; Esc=Abort!)
        Rectangle {
            id: confirmCard
            visible: !!hud.confirmObj && hud.isPrimary
            anchors.horizontalCenter: parent.horizontalCenter
            anchors.top: controlPill.bottom
            anchors.topMargin: 12
            width: visible ? 480 : 0
            height: visible ? (confirmCol.implicitHeight + 24) : 0
            radius: 3
            color: hud.theme.bg
            border.color: hud.theme.yellow
            border.width: 2
            Keys.onEscapePressed: hud.sendDecision("abort")     // also while Deny / Take Over has focus

            ColumnLayout {
                id: confirmCol
                anchors.fill: parent
                anchors.margins: 12
                spacing: 8

                Text {
                    text: "⚠ SENSITIVE ACTION CONFIRMATION"
                    color: hud.theme.yellow
                    font.family: "JetBrains Mono"
                    font.pixelSize: 12
                    font.bold: true
                }

                Text {
                    Layout.fillWidth: true
                    text: hud.confirmObj ? ("Reason: " + (hud.confirmObj.reason || "")) : ""
                    color: hud.theme.fg
                    font.family: "JetBrains Mono"
                    font.pixelSize: 11
                    wrapMode: Text.Wrap
                }

                Text {
                    Layout.fillWidth: true
                    text: hud.confirmObj ? ("Action: " + (hud.confirmObj.summary || "")) : ""
                    color: hud.theme.muted
                    font.family: "JetBrains Mono"
                    font.pixelSize: 11
                    wrapMode: Text.Wrap
                }

                RowLayout {
                    Layout.fillWidth: true
                    spacing: 14

                    Text {
                        text: "[Click to Approve Once]"
                        color: hud.theme.green
                        font.family: "JetBrains Mono"
                        font.pixelSize: 11
                        font.bold: true
                        MouseArea {
                            anchors.fill: parent
                            cursorShape: Qt.PointingHandCursor
                            onClicked: hud.sendDecision("approve")
                        }
                    }

                    // Keyboard: Tab reaches Deny and Take Over (Enter/Space press them).
                    // Approve deliberately stays pointer-only, so neither the pilot's
                    // synthetic keys nor a stray Enter can approve a sensitive action.
                    Text {
                        id: denyBtn
                        activeFocusOnTab: true
                        Keys.onPressed: ev => { if (Theme.isActivate(ev)) { hud.sendDecision("deny"); ev.accepted = true; } }
                        FocusRing {}
                        text: "[Deny]"
                        color: hud.theme.yellow
                        font.family: "JetBrains Mono"
                        font.pixelSize: 11
                        font.bold: true
                        MouseArea {
                            anchors.fill: parent
                            cursorShape: Qt.PointingHandCursor
                            onClicked: hud.sendDecision("deny")
                        }
                    }

                    Item { Layout.fillWidth: true }

                    Text {
                        activeFocusOnTab: true
                        Keys.onPressed: ev => { if (Theme.isActivate(ev)) { hud.sendDecision("abort"); ev.accepted = true; } }
                        FocusRing {}
                        text: "[Take Over · Esc]"
                        color: hud.theme.red
                        font.family: "JetBrains Mono"
                        font.pixelSize: 11
                        font.bold: true
                        MouseArea {
                            anchors.fill: parent
                            cursorShape: Qt.PointingHandCursor
                            onClicked: hud.sendDecision("abort")
                        }
                    }
                }
            }
        }
    }
}
