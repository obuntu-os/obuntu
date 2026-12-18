import Quickshell
import Quickshell.Wayland
import Quickshell.Hyprland
import Quickshell.Io
import QtQuick
import QtQuick.Layouts
import qs.controls
import qs.theme

// Pilot on-screen HUD (transparent and click-through).
// Reads the 0700 $XDG_RUNTIME_DIR/obuntu/computer/hud.json, answers approval cards with a 128-bit
// nonce, hides itself during screen captures, and stays out of AT-SPI (Accessible.ignored) so the
// pilot can never find or press its own buttons. Approve is pointer-only and arms after 600 ms:
// no key, no synthetic Enter and no accessibility action can approve a step.
PanelWindow {
    id: hud
    required property var theme
    // True when the Pilot panel is open on this monitor: the panel shows the same controls.
    property bool panelOpen: false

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
    // The card is not "focus moved elsewhere": open Obuntu panels stay open (FocusGuard.cardWindows)
    // An access card (an outside AI agent asking for scopes, like an OAuth consent): the person ticks
    // what to allow and chooses once / always. Only the pointer can allow (same rule as Approve).
    readonly property bool isAccess: !!confirmObj && confirmObj.kind === "access"
    // A private card: an agent needs a password. The person types it into the masked field; it goes straight
    // to `obuntu-secret submit` on that process's stdin and is never put in hud.json, confirm.resp.json,
    // argv or a log. The agent only ever gets an opaque one-use reference.
    readonly property bool isSecret: !!confirmObj && confirmObj.kind === "secret"
    readonly property bool isPlain: !!confirmObj && !isAccess && !isSecret
    property bool secretBusy: false
    function sendSecret() {
        if (!hud.isSecret || hud.secretBusy || secretField.text === "") return;
        hud.secretBusy = true;
        secretSubmit.command = ["obuntu-secret", "submit", String(hud.confirmObj.secret_nonce || "")];
        secretSubmit.running = true;
    }
    property var accessTicked: ({})
    property bool accessMonth: false
    function resetAccess() {
        const t = {};
        if (hud.confirmObj && hud.confirmObj.scopes) for (const s of hud.confirmObj.scopes) t[s.id] = !!s.checked;
        hud.accessTicked = t;
        hud.accessMonth = false;
    }
    readonly property int accessCount: Object.keys(hud.accessTicked).filter(k => hud.accessTicked[k]).length
    function sendAccess(remember) {
        const ids = Object.keys(hud.accessTicked).filter(k => hud.accessTicked[k]);
        hud.sendDecision("approve", { scopes: ids, remember: remember === "always" && hud.accessMonth ? "30d" : remember });
    }
    onConfirmObjChanged: { hud.resetAccess(); secretField.text = ""; hud.secretBusy = false; if (hud.confirmObj && hud.isPrimary) FocusGuard.cardShown(hud); else FocusGuard.cardHidden(hud); }
    Component.onDestruction: FocusGuard.cardHidden(hud)
    property string pausedReason: ""   // takeover | user | needs_foreground | question | handoff
    property var handoff: null         // {kind, reason, accepted}: something only the person can do
    property string controlOwner: ""   // pilot | user | <tool>: who is in control right now
    property string hudOwner: "pilot"  // who writes the HUD: "pilot" or an outside agent ("mcp")
    property string hudOwnerLabel: ""
    property bool mouseFree: false     // Co-Pilot mode: casual mouse movement does not pause the agent
    property int hudPid: 0
    property real hudTs: 0
    property var backendInfo: null     // {id,label,model,privacy}

    readonly property bool isVisible: status !== "idle" && (active || status === "done" || status === "aborted")
    readonly property string ownerName: (hud.hudOwner && hud.hudOwner !== "pilot") ? (hud.hudOwnerLabel || "An AI agent") : "Pilot"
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
    // Unmistakable state colour: amber = confirm/paused, red = stopped, cyan = external MCP agent, accent = Pilot.
    readonly property color accentColor: {
        if (status === "confirm" || status === "paused") return Theme.c.yellow;
        if (status === "aborted") return Theme.c.red;
        if (hud.hudOwner && hud.hudOwner !== "pilot") return Theme.c.cyan;
        return Theme.c.accent;
    }
    readonly property bool showPill: hud.isPrimary && !hud.panelOpen && !hud.showHandoff
    // "Something needs you" card: until the person says "I'll handle it" (then it steps aside to the pill)
    readonly property bool showHandoff: hud.isPrimary && hud.active && hud.pausedReason === "handoff"
                                        && !!hud.handoff && !hud.handoff.accepted && !hud.confirmObj
    readonly property bool yourTurn: hud.pausedReason === "handoff" || hud.pausedReason === "takeover" || hud.pausedReason === "user"
    readonly property string statusWord: {
        if (status === "confirm") return hud.ownerName + " needs your OK";
        if (status === "paused") {
            if (pausedReason === "locked") return "Paused";          // the screen is locked: it resumes by itself after unlock
            if (hud.hudOwner === "pilot" && controlOwner !== "" && controlOwner !== "user" && controlOwner !== "pilot") return "Waiting";
            if (pausedReason === "handoff" && hud.handoff && !hud.handoff.accepted) return "Needs you";
            if (pausedReason === "needs_foreground") return "Needs the foreground";
            if (pausedReason === "question") return "Question";
            return "Paused — You have control";
        }
        if (status === "guide") return "Guide";
        if (status === "done") return "Done";
        if (status === "aborted") return "Stopped";
        return hud.ownerName + " is driving";
    }
    readonly property string privacyGlyph: {
        const p = hud.backendInfo && hud.backendInfo.privacy ? hud.backendInfo.privacy : "";
        if (p.indexOf("screenshots") === 0) return "󰅟";   // cloud: screenshots leave the computer
        if (p.indexOf("text") === 0) return "󰅠";          // cloud: text only
        return p ? "󰍹" : "";                               // on this computer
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
    // Approval: exclusive (Esc stops). Paused: on demand only, so a click on the pill/card lets Enter
    // hand back, but the person's password prompt elsewhere keeps the keyboard.
    // A password prompt always gets the keyboard first (FocusGuard.authOpen)
    // The lock screen always gets it first (cards keep their pending state and take it back a moment after unlocking)
    WlrLayershell.keyboardFocus: (FocusGuard.authOpen || FocusGuard.keysBlocked) ? WlrKeyboardFocus.None
                                : (confirmObj && isPrimary) ? WlrKeyboardFocus.Exclusive
                                : ((status === "paused" && isPrimary) ? WlrKeyboardFocus.OnDemand : WlrKeyboardFocus.None)

    // Click-through everywhere except the pill and the approval card (primary screen only)
    mask: Region {
        Region { item: hud.showPill ? controlPill : null }
        Region { item: (hud.confirmObj && hud.isPrimary) ? confirmCard : null }
        Region { item: hud.showHandoff ? handoffCard : null }
    }

    function sendDecision(dec, extra) {
        if (!hud.confirmObj) return;
        const payload = JSON.stringify(Object.assign({ nonce: hud.confirmObj.nonce, decision: dec, ts: Date.now() / 1000 }, extra || {}));
        const dst = hud.runtimeDir + "/confirm.resp.json";
        const tmp = dst + ".tmp";
        Quickshell.execDetached([
            "sh", "-c",
            "umask 077 && printf '%s\\n' \"$1\" > \"$2\" && mv -f \"$2\" \"$3\"",
            "_", payload, tmp, dst
        ]);
    }

    function togglePause() {
        if (hud.status === "paused") Quickshell.execDetached(["obuntu-computer", "pilot", "continue"]);
        else Quickshell.execDetached(["obuntu-computer", "pilot", "toggle"]);
    }
    function handleIt() { Quickshell.execDetached(["obuntu-computer", "pilot", "handle"]); }
    function typePrivately() { Quickshell.execDetached(["obuntu-computer", "pilot", "private-password"]); }

    function bringForward() {
        Quickshell.execDetached(["sh", "-c", "hyprctl dispatch togglespecialworkspace pilot >/dev/null; obuntu-computer pilot handback"]);
    }

    function emergencyStop() {
        Quickshell.execDetached(["obuntu-computer-esc", "--stop"]);
    }

    FileView {
        id: hudFile
        path: hud.runtimeDir + "/hud.json"
        printErrors: false   // optional file: a missing one is normal, not log spam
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
                hud.pausedReason = s.paused_reason || "";
                hud.handoff = s.handoff || null;
                hud.controlOwner = s.control || "";
                hud.hudOwner = s.owner || "pilot";
                hud.hudOwnerLabel = s.owner_label || "";
                hud.mouseFree = !!s.mouse_free;
                hud.hudPid = s.pid || 0;
                hud.hudTs = s.ts || 0;
                hud.backendInfo = s.backend || null;
                const prevNonce = hud.confirmObj ? hud.confirmObj.nonce : "";
                const nextConfirm = hud.cardLive(s.confirm) ? s.confirm : null;
                const nextNonce = nextConfirm ? nextConfirm.nonce : "";
                if (nextNonce !== prevNonce) {
                    hud.confirmObj = nextConfirm;
                    if (nextConfirm) approveArm.restart();
                }
                if (hud.confirmObj && hud.isPrimary) (hud.isSecret ? secretField.input : confirmKeyCatcher).forceActiveFocus();
            } catch (e) {}
        }
        onLoadFailed: {
            hud.active = false;
            hud.capturing = false;
            hud.status = "idle";
            hud.mouseFree = false;
            hud.confirmObj = null;
        }
    }

    // A card must always be answerable: hide it when its time is up or the process that asked
    // has gone (a crashed session or a finished test would otherwise leave a dead Approve button).
    function cardLive(c) {
        if (!c || !c.nonce || !c.deadline || !c.pid) return false;
        return Date.now() / 1000 <= c.deadline;
    }
    Timer {
        interval: 1000; repeat: true
        running: !!hud.confirmObj
        onTriggered: {
            if (!hud.cardLive(hud.confirmObj)) { hud.confirmObj = null; return; }
            if (!cardPidCheck.running) { cardPidCheck.command = ["test", "-d", "/proc/" + hud.confirmObj.pid]; cardPidCheck.running = true; }
        }
    }
    Process {
        id: secretSubmit
        stdinEnabled: true
        onStarted: { secretSubmit.write(secretField.text + "\n"); secretField.text = ""; }
        onExited: (code, status) => { hud.secretBusy = false; hud.sendDecision(code === 0 ? "approve" : "deny"); }
    }
    Process {
        id: cardPidCheck
        onExited: (code, status) => { if (code !== 0 && hud.confirmObj) { hud.confirmObj = null; Quickshell.execDetached(["obuntu-computer", "clear-stale-card"]); } }
    }

    // An "in control" pill must never outlive its owner: no pid, a dead pid, or (agents other than
    // Pilot) no update for 60 s means idle. obuntu-computer then rewrites hud.json to match.
    function goIdle() {
        hud.active = false;
        hud.status = "idle";
        hud.mouseFree = false;
        hud.confirmObj = null;
        Quickshell.execDetached(["obuntu-computer", "clear-stale-card"]);
    }
    Timer {
        interval: 5000; repeat: true
        running: hud.active && hud.isPrimary
        onTriggered: {
            if (hud.hudPid <= 0) { hud.goIdle(); return; }
            if (hud.hudOwner !== "pilot" && Date.now() / 1000 - hud.hudTs > 60) { hud.goIdle(); return; }
            if (!ownerPidCheck.running) { ownerPidCheck.command = ["test", "-d", "/proc/" + hud.hudPid]; ownerPidCheck.running = true; }
        }
    }
    Process {
        id: ownerPidCheck
        onExited: (code, status) => { if (code !== 0 && hud.active) hud.goIdle(); }
    }

    // A pointer-only allow button (armed 600 ms after the card appears; never keyboard or accessibility)
    component AllowButton: Rectangle {
        id: ab
        property string label: ""
        signal activated()
        implicitHeight: 32
        implicitWidth: abTxt.implicitWidth + 28
        radius: height / 2
        opacity: (hud.approveArmed && ab.enabled) ? 1 : 0.45
        color: abMa.containsMouse && hud.approveArmed && ab.enabled ? Qt.lighter(Theme.c.accent, 1.12) : Theme.c.accent
        Accessible.ignored: true
        Text {
            id: abTxt
            anchors.centerIn: parent
            text: ab.label
            color: Theme.onAccent
            font.family: Theme.font
            font.pixelSize: Theme.textMd
            font.weight: Font.DemiBold
        }
        MouseArea {
            id: abMa
            anchors.fill: parent
            hoverEnabled: true
            cursorShape: (hud.approveArmed && ab.enabled) ? Qt.PointingHandCursor : Qt.ArrowCursor
            onClicked: if (hud.approveArmed && ab.enabled) ab.activated()
        }
    }

    // Approve only becomes clickable 600 ms after the card appears (no reflex approvals)
    property bool approveArmed: false
    Timer {
        id: approveArm
        interval: 600
        onTriggered: hud.approveArmed = true
        onRunningChanged: if (running) hud.approveArmed = false
    }

    // Fail-closed keys: Escape stops the task; Enter does nothing (Approve is pointer-only)
    // Paused: Enter (after clicking the pill or card) hands control back.
    Item {
        id: handbackKeys
        focus: hud.status === "paused" && !hud.confirmObj && hud.isPrimary
        Keys.onReturnPressed: hud.togglePause()
        Keys.onEnterPressed: hud.togglePause()
    }

    Item {
        id: confirmKeyCatcher
        focus: !!hud.confirmObj && hud.isPrimary
        Keys.onEscapePressed: hud.sendDecision(hud.isSecret ? "deny" : "abort")
    }

    Item {
        anchors.fill: parent
        opacity: hud.capturing ? 0.0 : 1.0
        Accessible.ignored: true

        // 1. Unmistakable static active border + sleek top-edge bar (static: zero GPU churn, hidden during captures)
        Rectangle {
            anchors.fill: parent
            color: "transparent"
            border.color: hud.accentColor
            border.width: 3
            opacity: hud.status === "guide" ? 0.55 : 0.82
        }
        Rectangle {
            anchors.top: parent.top
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.topMargin: 3
            anchors.leftMargin: 3
            anchors.rightMargin: 3
            height: 2
            color: hud.accentColor
            opacity: hud.status === "guide" ? 0.45 : 0.72
        }

        // 2. Target outline + label, clamped to this monitor
        Item {
            id: targetHighlight
            visible: hud.targetOnThisScreen
            x: hud.targetBox ? (hud.targetBox.x - (hud.screen ? hud.screen.x : 0) - 4) : 0
            y: hud.targetBox ? (hud.targetBox.y - (hud.screen ? hud.screen.y : 0) - 4) : 0
            width: hud.targetBox ? (hud.targetBox.w + 8) : 0
            height: hud.targetBox ? (hud.targetBox.h + 8) : 0

            Behavior on x { NumberAnimation { duration: Theme.fast; easing.type: Theme.easing } }
            Behavior on y { NumberAnimation { duration: Theme.fast; easing.type: Theme.easing } }
            Behavior on width { NumberAnimation { duration: Theme.fast } }
            Behavior on height { NumberAnimation { duration: Theme.fast } }

            Rectangle {
                anchors.fill: parent
                radius: Theme.radiusSm
                color: Theme.alpha(hud.accentColor, 0.12)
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
                radius: 9
                color: Theme.c.bg
                border.color: hud.accentColor
                border.width: 1
                width: Math.min(Math.max(80, hud.width - 16), Math.ceil(tgtMetrics.width) + 18)
                height: 18
                x: Math.max(8 - targetHighlight.x, Math.min(0, hud.width - targetHighlight.x - width - 8))
                y: Math.max(4, Math.min(hud.height - height - 4, targetHighlight.y < 30 ? (targetHighlight.y + targetHighlight.height + 4) : (targetHighlight.y - height - 4))) - targetHighlight.y

                Text {
                    id: tgtTxt
                    anchors.centerIn: parent
                    width: parent.width - 12
                    horizontalAlignment: Text.AlignHCenter
                    elide: Text.ElideRight
                    text: hud.targetLabel
                    color: Theme.c.fg
                    font.family: Theme.font
                    font.pixelSize: Theme.textSm
                }
            }
        }

        // 3. Click ripple
        Rectangle {
            visible: !!hud.ripplePos
            x: hud.ripplePos ? (hud.ripplePos.x - (hud.screen ? hud.screen.x : 0) - 14) : -100
            y: hud.ripplePos ? (hud.ripplePos.y - (hud.screen ? hud.screen.y : 0) - 14) : -100
            width: 28
            height: 28
            radius: Theme.radiusLg
            color: "transparent"
            border.color: hud.accentColor
            border.width: 2
            opacity: 0.9
        }

        // 4. Prominent top-center agent control banner (parks at the bottom when the target sits under it)
        Rectangle {
            id: controlPill
            visible: hud.showPill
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
                return ty2 > 24 && ty1 < 90 && tx2 > px1 && tx1 < px2;
            }
            anchors.horizontalCenter: parent.horizontalCenter
            y: parkedBottom ? Math.max(32, parent.height - height - 52) : 32
            Behavior on y { NumberAnimation { duration: Theme.fast; easing.type: Theme.easing } }
            radius: height / 2
            color: Theme.c.bg
            border.color: hud.accentColor
            border.width: 2
            implicitWidth: Math.min(parent.width - 40, pillRow.implicitWidth + 24)
            implicitHeight: 40

            Rectangle {
                anchors.fill: parent
                anchors.margins: 2
                radius: Math.max(0, parent.radius - 2)
                color: Theme.alpha(hud.accentColor, 0.12)
            }

            RowLayout {
                id: pillRow
                anchors.centerIn: parent
                spacing: 10

                Item {
                    width: 12; height: 12
                    Layout.alignment: Qt.AlignVCenter
                    Rectangle {
                        anchors.centerIn: parent
                        width: 12; height: 12; radius: height / 2
                        color: Theme.alpha(hud.accentColor, 0.30)
                    }
                    Rectangle {
                        anchors.centerIn: parent
                        width: 8; height: 8; radius: height / 2
                        color: hud.accentColor
                    }
                }
                Text {
                    text: hud.statusWord
                    color: Theme.c.fg
                    font.family: Theme.font
                    font.pixelSize: Theme.textMd
                    font.weight: Font.Bold
                }
                Text {
                    visible: hud.privacyGlyph !== ""
                    text: hud.privacyGlyph
                    color: Theme.c.muted
                    font.family: Theme.mono
                    font.pixelSize: Theme.text
                }
                Text {
                    visible: (hud.caption || "") !== "" || hud.status === "active"
                    text: hud.caption || "Working"
                    color: Theme.c.fg
                    font.family: Theme.font
                    font.pixelSize: Theme.textMd
                    elide: Text.ElideRight
                    Layout.maximumWidth: 360
                }
                Rectangle {
                    visible: hud.active && hud.status === "active" && hud.mouseFree && hud.hudOwner !== "pilot"
                    radius: height / 2
                    implicitHeight: Theme.chipH - 2
                    implicitWidth: coPilotTxt.implicitWidth + Theme.space3
                    color: Theme.alpha(hud.accentColor, 0.16)
                    border.color: Theme.alpha(hud.accentColor, 0.42)
                    border.width: 1
                    Layout.alignment: Qt.AlignVCenter
                    Text {
                        id: coPilotTxt
                        anchors.centerIn: parent
                        text: "Mouse free · Esc×2 stop"
                        color: Theme.c.fg
                        font.family: Theme.font
                        font.pixelSize: Theme.textXs
                        font.weight: Font.Medium
                    }
                }
                Text {
                    visible: hud.stepNum > 0 && hud.maxSteps > 0
                    text: "step " + hud.stepNum + " of " + hud.maxSteps
                    color: Theme.c.muted
                    font.family: Theme.font
                    font.pixelSize: Theme.textSm
                }
                ObButton {
                    visible: hud.active && hud.pausedReason === "needs_foreground"
                    implicitHeight: 26
                    kind: "primary"
                    text: "Bring forward"
                    onClicked: hud.bringForward()
                }
                ObButton {
                    visible: hud.active && hud.status !== "confirm" && hud.pausedReason !== "needs_foreground" && hud.pausedReason !== "question" && hud.pausedReason !== "locked"
                    implicitHeight: 26
                    kind: hud.status === "paused" ? "primary" : "secondary"
                    text: hud.status === "paused" ? "Resume" : "Pause"
                    description: hud.status === "paused"
                                 ? "Hand control back to the agent (Enter or Super+Alt+Enter)"
                                 : "Pause the agent so you have control until you click Resume (Super+Alt+Enter)"
                    onClicked: hud.togglePause()
                }
                Rectangle {
                    id: stopPillBtn
                    visible: hud.active
                    implicitHeight: 26
                    implicitWidth: stopPillTxt.implicitWidth + 20
                    radius: height / 2
                    color: stopPillMa.pressed ? Theme.alpha(Theme.c.red, 0.40)
                         : stopPillMa.containsMouse ? Theme.alpha(Theme.c.red, 0.26)
                         : Theme.alpha(Theme.c.red, 0.10)
                    border.color: Theme.alpha(Theme.c.red, stopPillMa.containsMouse ? 0.78 : 0.42)
                    border.width: 1
                    Behavior on color { ColorAnimation { duration: Theme.fast } }
                    Accessible.ignored: true
                    Text {
                        id: stopPillTxt
                        anchors.centerIn: parent
                        text: "Stop"
                        color: Theme.c.fg
                        font.family: Theme.font
                        font.pixelSize: Theme.textMd
                        font.weight: Font.DemiBold
                    }
                    MouseArea {
                        id: stopPillMa
                        anchors.fill: parent
                        hoverEnabled: true
                        cursorShape: Qt.PointingHandCursor
                        onClicked: hud.emergencyStop()
                    }
                }
            }
        }

        // 5. Approval card (primary screen only). Approve: pointer only, armed after 600 ms.
        Rectangle {
            id: confirmCard
            visible: !!hud.confirmObj && hud.isPrimary
            anchors.horizontalCenter: parent.horizontalCenter
            y: controlPill.visible ? controlPill.y + controlPill.height + 12 : 32
            width: visible ? 460 : 0
            height: visible ? (confirmCol.implicitHeight + 2 * Theme.pad) : 0
            radius: Theme.radiusLg
            color: Theme.c.bg
            border.color: Theme.c.yellow
            border.width: 1
            Keys.onEscapePressed: hud.sendDecision(hud.isSecret ? "deny" : "abort")     // also while Skip / Stop has focus

            ColumnLayout {
                id: confirmCol
                anchors.fill: parent
                anchors.margins: Theme.pad
                spacing: 10

                RowLayout {
                    spacing: 8
                    Rectangle { width: 7; height: 7; radius: 3.5; color: Theme.c.yellow; Layout.alignment: Qt.AlignVCenter }
                    Text {
                        text: hud.isSecret ? ((hud.confirmObj.client || "An AI agent") + " needs a " + (hud.confirmObj.secret_kind === "code" ? "code" : "password") + " from you")
                            : hud.isAccess ? ((hud.confirmObj.client || "An AI agent") + " wants to use your computer") : "Approve this step?"
                        color: Theme.c.fg
                        font.family: Theme.font
                        font.pixelSize: Theme.textLg
                        font.weight: Font.DemiBold
                    }
                }
                Text {
                    Layout.fillWidth: true
                    visible: hud.isPlain
                    text: hud.confirmObj ? (hud.confirmObj.summary || "") : ""
                    color: Theme.c.fg
                    font.family: Theme.font
                    font.pixelSize: Theme.text
                    wrapMode: Text.Wrap
                }
                Text {
                    Layout.fillWidth: true
                    visible: hud.isPlain
                    text: hud.confirmObj ? ("Why Pilot is asking: " + (hud.confirmObj.reason || "")) : ""
                    color: Theme.c.muted
                    font.family: Theme.font
                    font.pixelSize: Theme.textMd
                    wrapMode: Text.Wrap
                }

                // ---- private card: a masked field; the AI never sees what is typed ----
                Text {
                    Layout.fillWidth: true
                    visible: hud.isSecret
                    text: hud.isSecret ? ((hud.confirmObj.agent_reason || "") + (hud.confirmObj.label ? "  For: " + hud.confirmObj.label : "")) : ""
                    color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.text; wrapMode: Text.Wrap
                }
                ObField {
                    id: secretField
                    visible: hud.isSecret
                    password: true
                    placeholder: (hud.isSecret && hud.confirmObj.secret_kind === "code") ? "Code" : "Password"
                    accessibleName: "Private password"
                    input.onAccepted: hud.sendSecret()
                    input.Keys.onEscapePressed: hud.sendDecision("deny")
                }
                RowLayout {
                    Layout.fillWidth: true
                    visible: hud.isSecret
                    spacing: 8
                    ObButton { kind: "primary"; text: "Send privately"; enabled_: secretField.text !== "" && !hud.secretBusy
                               description: "Only the app you type it into gets it. The AI never sees it"; onClicked: hud.sendSecret() }
                    ObButton { kind: "secondary"; text: "Cancel"; description: "The agent is told you said no. Esc also cancels"; onClicked: hud.sendDecision("deny") }
                }
                Text {
                    Layout.fillWidth: true
                    visible: hud.isSecret
                    text: "Used once, within two minutes, then forgotten. Not saved, not logged, not shown to the AI."
                    color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; wrapMode: Text.Wrap
                }

                // ---- access card: what it asks for, one tick box per scope ----
                Text {
                    Layout.fillWidth: true
                    visible: hud.isAccess
                    text: (hud.confirmObj && hud.confirmObj.agent_reason) ? hud.confirmObj.agent_reason : "It asks to be allowed to:"
                    color: Theme.c.fg
                    font.family: Theme.font
                    font.pixelSize: Theme.text
                    wrapMode: Text.Wrap
                }
                Repeater {
                    model: hud.isAccess ? (hud.confirmObj.scopes || []) : []
                    delegate: RowLayout {
                        required property var modelData
                        Layout.fillWidth: true
                        spacing: 10
                        ObToggle {
                            label: modelData.label
                            checked: !!hud.accessTicked[modelData.id]
                            onToggled: { const t = Object.assign({}, hud.accessTicked); t[modelData.id] = !t[modelData.id]; hud.accessTicked = t; }
                        }
                        ColumnLayout {
                            Layout.fillWidth: true
                            spacing: 0
                            Text { text: modelData.label; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textMd }
                            Text { Layout.fillWidth: true; text: modelData.detail; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; wrapMode: Text.Wrap }
                        }
                    }
                }
                RowLayout {
                    Layout.fillWidth: true
                    visible: hud.isAccess && !!hud.confirmObj.can_remember
                    spacing: 10
                    ObToggle { label: "Only for 30 days"; checked: hud.accessMonth; onToggled: hud.accessMonth = !hud.accessMonth }
                    Text { text: "If you choose Always allow, only for 30 days"; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm }
                }
                Text {
                    Layout.fillWidth: true
                    visible: hud.isAccess && !hud.confirmObj.can_remember && !!hud.confirmObj.remember_note
                    text: hud.isAccess ? (hud.confirmObj.remember_note || "") : ""
                    color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; wrapMode: Text.Wrap
                }
                RowLayout {
                    id: accessButtons
                    Layout.fillWidth: true
                    visible: hud.isAccess
                    spacing: 8
                    // Pointer-only like Approve: not focusable, no key handler, no accessible action.
                    AllowButton { id: allowOnce; label: "Allow this session"; enabled: hud.accessCount > 0; onActivated: hud.sendAccess("once") }
                    AllowButton { id: allowAlways; visible: !!hud.confirmObj && !!hud.confirmObj.can_remember; label: "Always allow"; enabled: hud.accessCount > 0; onActivated: hud.sendAccess("always") }
                    ObButton { kind: "secondary"; text: "Deny"; description: "The agent is told you said no"; onClicked: hud.sendDecision("deny") }
                    Item { Layout.fillWidth: true }
                    ObButton { kind: "ghost"; text: "Stop"; description: "Esc also stops"; onClicked: hud.sendDecision("abort") }
                }
                Text {
                    Layout.fillWidth: true
                    visible: hud.isAccess
                    text: "Risky steps (send, buy, post, delete, sign in) still ask every time. You can remove an app later in AI Hub, Usage & tools, Privacy."
                    color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; wrapMode: Text.Wrap
                }

                RowLayout {
                    Layout.fillWidth: true
                    Layout.topMargin: 4
                    visible: hud.isPlain
                    spacing: 8

                    // Pointer-only on purpose: not focusable, no key handler, no accessible action.
                    Rectangle {
                        id: approveBtn
                        implicitHeight: 32
                        implicitWidth: approveTxt.implicitWidth + 28
                        radius: height / 2
                        opacity: hud.approveArmed ? 1 : 0.45
                        color: approveMa.containsMouse && hud.approveArmed ? Qt.lighter(Theme.c.accent, 1.12) : Theme.c.accent
                        Accessible.ignored: true
                        Text {
                            id: approveTxt
                            anchors.centerIn: parent
                            text: "Approve"
                            color: Theme.onAccent
                            font.family: Theme.font
                            font.pixelSize: Theme.textMd
                            font.weight: Font.DemiBold
                        }
                        MouseArea {
                            id: approveMa
                            anchors.fill: parent
                            hoverEnabled: true
                            cursorShape: hud.approveArmed ? Qt.PointingHandCursor : Qt.ArrowCursor
                            onClicked: if (hud.approveArmed) hud.sendDecision("approve")
                        }
                    }
                    ObButton {
                        kind: "secondary"
                        text: "Skip this step"
                        description: "Pilot is told you said no and tries another way"
                        onClicked: hud.sendDecision("deny")
                    }
                    Item { Layout.fillWidth: true }
                    ObButton {
                        kind: "ghost"
                        text: "Stop task"
                        description: "Esc also stops the task"
                        onClicked: hud.sendDecision("abort")
                    }
                }
                Text {
                    Layout.fillWidth: true
                    visible: !hud.isAccess
                    text: "Approve with the mouse. Tab reaches Skip and Stop; Esc stops."
                    color: Theme.c.muted
                    font.family: Theme.font
                    font.pixelSize: Theme.textSm
                }
            }
        }

        // 6. "Something needs you": a password prompt, CAPTCHA, sign-in or code page, or Pilot got stuck.
        //    Not keyboard-grabbing on purpose: the person may be about to type a password elsewhere.
        Rectangle {
            id: handoffCard
            visible: hud.showHandoff
            anchors.horizontalCenter: parent.horizontalCenter
            y: 32
            width: visible ? 460 : 0
            height: visible ? (handoffCol.implicitHeight + 2 * Theme.pad) : 0
            radius: Theme.radiusLg
            color: Theme.c.bg
            border.color: Theme.c.yellow
            border.width: 1

            ColumnLayout {
                id: handoffCol
                anchors.fill: parent
                anchors.margins: Theme.pad
                spacing: 10

                RowLayout {
                    spacing: 8
                    Rectangle { width: 7; height: 7; radius: 3.5; color: Theme.c.yellow; Layout.alignment: Qt.AlignVCenter }
                    Text {
                        text: "Something needs you"
                        color: Theme.c.fg
                        font.family: Theme.font
                        font.pixelSize: Theme.textLg
                        font.weight: Font.DemiBold
                    }
                }
                Text {
                    Layout.fillWidth: true
                    text: hud.handoff ? (hud.handoff.reason || "") : ""
                    color: Theme.c.fg
                    font.family: Theme.font
                    font.pixelSize: Theme.text
                    wrapMode: Text.Wrap
                }
                ObButton {
                    visible: !!hud.handoff && !!hud.handoff.secret_offer && !hud.handoff.accepted
                    kind: "primary"
                    implicitHeight: 36
                    text: "Type your password privately"
                    description: "A private card asks you; Pilot types it into the password field and never sees it"
                    onClicked: hud.typePrivately()
                }
                RowLayout {
                    Layout.fillWidth: true
                    Layout.topMargin: 4
                    spacing: 8
                    ObButton {
                        kind: (!!hud.handoff && !!hud.handoff.secret_offer && !hud.handoff.accepted) ? "secondary" : "primary"
                        implicitHeight: 36
                        text: "I'll handle it"
                        description: "You're in control. Pilot touches nothing until you hand back"
                        onClicked: hud.handleIt()
                    }
                    ObButton {
                        kind: "secondary"
                        text: "Hand back"
                        description: "Already sorted: Pilot takes a fresh look and carries on"
                        onClicked: hud.togglePause()
                    }
                    Item { Layout.fillWidth: true }
                    ObButton {
                        kind: "ghost"
                        text: "Stop task"
                        onClicked: hud.emergencyStop()
                    }
                }
                Text {
                    Layout.fillWidth: true
                    text: "Pilot is paused and keeps its plan. Nothing resumes on its own: hand back when you're done (Enter or Super+Alt+Enter)."
                    color: Theme.c.muted
                    font.family: Theme.font
                    font.pixelSize: Theme.textSm
                    wrapMode: Text.Wrap
                }
            }
        }
    }
}
