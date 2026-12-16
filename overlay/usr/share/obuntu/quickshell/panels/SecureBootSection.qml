import Quickshell
import Quickshell.Io
import QtQuick
import QtQuick.Layouts
import qs.controls
import qs.theme

// Privacy & security > Secure Boot: one click, never a terminal.
//   Check → Prepare → Restart → Done, a status badge (Off / Working / Restart needed / On),
//   a checklist (Firmware, Machine key, NVIDIA driver, other DKMS drivers) and ONE action:
//   "Set up Secure Boot" (obuntu-secureboot setup: machine key, DKMS signing, signed
//   drivers, mokutil --import; one password prompt). The Restart step shows the one-time
//   code in big digits and how to use it; it offers Restart now / Later and never restarts
//   by itself. Once on: "Remove key" undoes it.
// OBUNTU_SECUREBOOT_DRY_RUN=1 in the shell's environment makes every action a dry run.
ColumnLayout {
    id: sbs
    required property var qp
    readonly property bool shown: qp.section === "secureboot"
    readonly property bool dry: Quickshell.env("OBUNTU_SECUREBOOT_DRY_RUN") === "1"
    Layout.fillWidth: true
    spacing: 8

    property var st: null
    property bool confirmRemove: false
    readonly property bool working: qp.taskState === "running" && /Secure Boot/.test(qp.taskTitle)
    readonly property string badge: sbs.working ? "Working" : !sbs.st ? "" : sbs.st.state === "on" ? "On"
        : sbs.st.state === "restart" ? "Restart needed" : "Off"
    readonly property var steps: ["Check", "Prepare", "Restart", "Done"]
    readonly property int stepAt: sbs.working ? 1 : !sbs.st ? 0
        : ({ check: 0, prepare: 1, restart: 2, done: 3 })[sbs.st.step] || 0

    // Set by "Secure Boot is off" in the Security popup: do the next step straight away
    property bool autoStart: false
    function refresh() { if (!statusProc.running) statusProc.running = true; }
    function autoGo() {
        if (!sbs.autoStart || !sbs.st || sbs.working) return;
        sbs.autoStart = false;
        if (sbs.st.action === "enable") sbs.run("Turning on Secure Boot", ["enable"]);
        else if (sbs.st.action === "setup") sbs.run("Setting up Secure Boot", ["setup"]);
    }
    onShownChanged: if (shown) { confirmRemove = false; refresh(); }
    Connections {
        target: sbs.qp
        function onTaskFinished(title, code) { if (/Secure Boot/.test(title)) sbs.refresh(); }
    }
    Process {
        id: statusProc
        command: ["obuntu-secureboot", "status", "--json"]
        stdout: StdioCollector { onStreamFinished: { try { sbs.st = JSON.parse(this.text); } catch (e) {} sbs.autoGo(); } }
    }
    function run(title, args) {
        sbs.qp.runTask(title, ["obuntu-secureboot"].concat(args).concat(sbs.dry && (args[0] === "setup" || args[0] === "remove" || args[0] === "enable") ? ["--dry-run"] : []),
                       { after: code => sbs.refresh() });
    }

    // ---------------- title + badge
    RowLayout {
        Layout.fillWidth: true
        Text {
            Layout.fillWidth: true
            text: "Secure Boot"
            color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textLg; font.weight: Font.DemiBold
        }
        Rectangle {
            visible: sbs.badge !== ""
            implicitWidth: badgeT.implicitWidth + 16; implicitHeight: 20; radius: 10
            readonly property color tone: sbs.badge === "On" ? Theme.c.green : sbs.badge === "Restart needed" ? Theme.c.yellow
                : sbs.badge === "Working" ? Theme.c.accent : Theme.c.muted
            color: Theme.alpha(tone, 0.16)
            border.width: 1; border.color: tone
            Accessible.role: Accessible.StaticText
            Accessible.name: "Secure Boot: " + sbs.badge
            Text { id: badgeT; anchors.centerIn: parent; text: sbs.badge; color: parent.tone; font.family: Theme.font; font.pixelSize: Theme.textSm; font.weight: Font.DemiBold }
        }
    }

    // ---------------- Check → Prepare → Restart → Done
    RowLayout {
        Layout.fillWidth: true
        spacing: 4
        Accessible.role: Accessible.ProgressBar
        Accessible.name: "Step " + (sbs.stepAt + 1) + " of 4: " + sbs.steps[sbs.stepAt]
        Repeater {
            model: sbs.steps
            delegate: RowLayout {
                required property string modelData
                required property int index
                readonly property bool past: index < sbs.stepAt || (sbs.st && sbs.st.state === "on")
                readonly property bool now: index === sbs.stepAt && !(sbs.st && sbs.st.state === "on")
                Layout.fillWidth: true
                spacing: 4
                Rectangle {
                    implicitWidth: 18; implicitHeight: 18; radius: 9
                    color: parent.past ? Theme.c.green : parent.now ? Theme.c.accent : "transparent"
                    border.width: parent.past || parent.now ? 0 : 1
                    border.color: Theme.c.border
                    Text {
                        anchors.centerIn: parent
                        text: parent.parent.past ? "󰄬" : (parent.parent.index + 1)
                        color: parent.parent.past ? Theme.c.bg : parent.parent.now ? "#ffffff" : Theme.c.muted
                        font.family: parent.parent.past ? Theme.mono : Theme.font; font.pixelSize: 10; font.weight: Font.DemiBold
                    }
                }
                Text {
                    text: parent.modelData
                    color: parent.now ? Theme.c.fg : Theme.c.muted
                    font.family: Theme.font; font.pixelSize: Theme.textSm; font.weight: parent.now ? Font.DemiBold : Font.Normal
                }
                Rectangle { visible: parent.index < 3; Layout.fillWidth: true; implicitHeight: 1; color: Theme.c.border }
            }
        }
    }

    Text {
        visible: !sbs.st
        text: "Checking this computer…"
        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
    }

    // ---------------- checklist
    Repeater {
        model: sbs.st ? sbs.st.checks : []
        delegate: RowLayout {
            required property var modelData
            Layout.fillWidth: true
            spacing: 10
            Accessible.role: Accessible.StaticText
            Accessible.name: modelData.label + ": " + ({ ok: "done", todo: "to do", restart: "after restart", fail: "problem", warn: "check", na: "not needed" })[modelData.status] + ". " + modelData.text
            Text {
                Layout.alignment: Qt.AlignTop
                Layout.preferredWidth: 16
                text: ({ ok: "󰄬", todo: "󰄰", restart: "󰜉", fail: "󰅖", warn: "󰀦", na: "󰍴" })[modelData.status] || "󰄰"
                color: ({ ok: Theme.c.green, restart: Theme.c.yellow, fail: Theme.c.red, warn: Theme.c.yellow })[modelData.status] || Theme.c.muted
                font.family: Theme.mono; font.pixelSize: 14
            }
            ColumnLayout {
                Layout.fillWidth: true
                spacing: 1
                Text { text: modelData.label; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.text }
                Text { Layout.fillWidth: true; text: modelData.text; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; wrapMode: Text.WordWrap }
            }
        }
    }

    Rectangle { visible: !!sbs.st; Layout.fillWidth: true; implicitHeight: 1; color: Theme.c.border }

    // ---------------- the one action when the firmware can be switched from Linux
    ColumnLayout {
        visible: !!sbs.st && sbs.st.action === "enable" && !sbs.working
        Layout.fillWidth: true
        spacing: 6
        ObButton {
            Layout.fillWidth: true
            kind: "primary"; icon: "󰒃"; text: "Turn on Secure Boot"
            description: "Switches Secure Boot on in this computer's firmware for you; it takes effect at the next restart"
            onClicked: sbs.run("Turning on Secure Boot", ["enable"])
        }
        Text {
            Layout.fillWidth: true
            text: "Every driver here is already signed, so nothing else is needed. Your password is asked once; nothing restarts by itself." + (sbs.dry ? " (Dry run: nothing is changed.)" : "")
            color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; wrapMode: Text.WordWrap
        }
    }

    // ---------------- the one action: Set up
    ColumnLayout {
        visible: !!sbs.st && sbs.st.action === "setup" && !sbs.working
        Layout.fillWidth: true
        spacing: 6
        ObButton {
            Layout.fillWidth: true
            kind: "primary"; icon: "󰒃"; text: "Set up Secure Boot"
            description: "Makes or reuses this computer's machine key, signs its drivers and gets the key ready to enrol at the next restart"
            onClicked: sbs.run("Setting up Secure Boot", ["setup"])
        }
        Text {
            Layout.fillWidth: true
            text: "Your password is asked once. Nothing restarts by itself." + (sbs.dry ? " (Dry run: nothing is changed.)" : "")
            color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; wrapMode: Text.WordWrap
        }
    }
    Text {
        visible: sbs.working
        Layout.fillWidth: true
        text: /Turning on/.test(sbs.qp.taskTitle) ? "Switching Secure Boot on in the firmware…" : "Preparing: making the key and signing drivers. Progress is in the top bar."
        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; wrapMode: Text.WordWrap
    }

    // ---------------- Restart: firmware switched on from Linux (no code needed)
    ColumnLayout {
        visible: !!sbs.st && sbs.st.state === "restart" && !!sbs.st.fw_pending
        Layout.fillWidth: true
        spacing: 8
        Text {
            Layout.fillWidth: true
            text: "Secure Boot is switched on. Restart to finish: nothing to type, the computer starts normally."
            color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.text; wrapMode: Text.WordWrap
        }
        RowLayout {
            spacing: 6
            ObButton { kind: "primary"; icon: "󰜉"; text: "Restart now"; onClicked: Quickshell.execDetached(["obuntu-secureboot", "restart"]) }
            ObButton { kind: "ghost"; text: "Later"; onClicked: sbs.qp.close() }
        }
    }

    // ---------------- Restart: the one-time code
    ColumnLayout {
        visible: !!sbs.st && sbs.st.state === "restart" && !sbs.st.fw_pending
        Layout.fillWidth: true
        spacing: 8
        Text {
            Layout.fillWidth: true
            text: "At the next start a blue screen asks for this one-time code:"
            color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.text; wrapMode: Text.WordWrap
        }
        Rectangle {
            Layout.fillWidth: true
            implicitHeight: 64
            radius: Theme.radius
            color: Theme.c.surface
            border.width: 1; border.color: Theme.c.border
            Text {
                anchors.centerIn: parent
                readonly property string c: sbs.st && sbs.st.code ? sbs.st.code : ""
                text: c !== "" ? c.replace(/(\d{4})(?=\d)/g, "$1 ") : "––––"
                color: Theme.c.fg
                font.family: Theme.mono; font.pixelSize: 34; font.weight: Font.Bold; font.letterSpacing: 4
                Accessible.role: Accessible.StaticText
                Accessible.name: c !== "" ? "One-time code: " + c.split("").join(" ") : "The one-time code isn't saved on this account"
            }
        }
        Text {
            Layout.fillWidth: true
            text: (sbs.st && sbs.st.removing ? "Delete MOK" : "Enroll MOK") + " › Continue › Yes › type the code › Reboot"
            color: Theme.c.fg; font.family: Theme.mono; font.pixelSize: Theme.textSm + 1
            wrapMode: Text.WordWrap
        }
        Text {
            visible: !!sbs.st && !sbs.st.code
            Layout.fillWidth: true
            text: "The code was made on another account or has been cleared: cancel and set up again to get a new one."
            color: Theme.c.yellow; font.family: Theme.font; font.pixelSize: Theme.textSm; wrapMode: Text.WordWrap
        }
        RowLayout {
            Layout.fillWidth: true
            spacing: 6
            ObButton { kind: "primary"; icon: "󰜉"; text: "Restart now"; onClicked: Quickshell.execDetached(["obuntu-secureboot", "restart"]) }
            ObButton { kind: "ghost"; text: "Later"; onClicked: sbs.qp.close() }
            Item { Layout.fillWidth: true }
            ObButton { kind: "ghost"; text: "Cancel this"; implicitHeight: 28; onClicked: sbs.run("Cancelling Secure Boot change", ["cancel"]) }
        }
    }

    // ---------------- Drivers ready, Secure Boot still off in the firmware
    ColumnLayout {
        visible: !!sbs.st && sbs.st.action === "firmware"
        Layout.fillWidth: true
        spacing: 8
        Text {
            Layout.fillWidth: true
            text: "Last step: switch Secure Boot on in the firmware settings (usually under Boot or Security), then save and exit."
            color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.text; wrapMode: Text.WordWrap
        }
        RowLayout {
            spacing: 6
            ObButton { kind: "primary"; icon: "󰜉"; text: "Restart to firmware settings"; onClicked: Quickshell.execDetached(["obuntu-secureboot", "firmware"]) }
            ObButton { kind: "ghost"; text: "Later"; onClicked: sbs.qp.close() }
        }
    }

    // ---------------- Done: On, with an undo
    ColumnLayout {
        visible: !!sbs.st && sbs.st.state === "on"
        Layout.fillWidth: true
        spacing: 6
        Text {
            Layout.fillWidth: true
            text: sbs.st && sbs.st.key === "enrolled" ? "Secure Boot is on. Drivers built on this computer are signed with your machine key."
                                                       : "Secure Boot is on, and every driver here is signed by Ubuntu."
            color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.text; wrapMode: Text.WordWrap
        }
        RowLayout {
            visible: !!sbs.st && sbs.st.action === "remove" && !sbs.confirmRemove
            ObButton { kind: "ghost"; icon: "󰆴"; text: "Remove key"; onClicked: sbs.confirmRemove = true }
        }
        ColumnLayout {
            visible: sbs.confirmRemove
            Layout.fillWidth: true
            spacing: 6
            Text {
                Layout.fillWidth: true
                text: "Remove the machine key? Drivers built here (such as NVIDIA from DKMS) stop loading while Secure Boot is on. A restart with a one-time code finishes it."
                color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textSm; wrapMode: Text.WordWrap
            }
            RowLayout {
                spacing: 6
                ObButton { kind: "danger"; text: "Remove key"; onClicked: { sbs.confirmRemove = false; sbs.run("Removing the Secure Boot key", ["remove"]); } }
                ObButton { kind: "ghost"; text: "Keep"; onClicked: sbs.confirmRemove = false }
            }
        }
    }
}
