import Quickshell.Io
import QtQuick
import QtQuick.Layouts
import qs.controls
import qs.theme

// Let AI fix it (obuntu-ai fix, lib/obuntu/ai/fixer.py), under an answer to "Ask AI". The steps are shown in full before
// anything runs; the computer checks whether it helped; what did not help is put back. The cause can then be sent to the
// project whose code is at fault, again only after reading exactly what would be public.
//   from: the id `obuntu-ai explain --send` gave ("fix"), or "" ; job: what `obuntu-ai fix show` answered
ColumnLayout {
    id: fix
    property string from: ""
    property string jobId: ""
    property var job: null
    property string problem: ""          // a refused button press, in the engine's own words
    property bool showPatch: false
    readonly property string stage: job ? job.stage : ""
    readonly property var up: job && job.upstream ? job.upstream : null
    readonly property bool working: ["planning", "applying", "checking", "undoing"].indexOf(stage) >= 0 || (!!up && ["getting", "writing", "posting"].indexOf(up.state) >= 0)
    visible: from !== "" || jobId !== ""
    spacing: Theme.space2

    function reset(id) { from = id || ""; jobId = ""; job = null; problem = ""; showPatch = false; }
    function follow(id) { if (/^[0-9a-f]{12}$/.test(id)) { from = ""; jobId = id; job = null; problem = ""; act(["show", id]); } }
    function act(args) {
        if (call.running) return false;
        call.command = ["obuntu-ai", "fix"].concat(args);
        call.running = true;
        return true;
    }
    function press(args) { problem = ""; if (!act(args)) again.args = args; }

    // One call at a time; a button pressed during a routine look runs right after it
    Process {
        id: call
        stdout: StdioCollector {
            onStreamFinished: {
                let r = null;
                try { r = JSON.parse(this.text.trim().split("\n").pop()); } catch (e) {}
                if (!r) { fix.problem = "The computer did not answer. Try again."; return; }
                if (r.error && !r.stage) { fix.problem = r.error; return; }
                fix.job = r; fix.jobId = r.id; fix.from = "";
            }
        }
        onExited: if (again.args) { const a = again.args; again.args = null; again.next = a; again.start(); }
    }
    Timer { id: again; property var args: null; property var next: null; interval: 10; onTriggered: { const a = next; next = null; if (a) fix.act(a); } }
    Timer { interval: 1500; repeat: true; running: fix.working && fix.visible; onTriggered: fix.act(["show", fix.jobId]) }

    component Say: Text {
        Layout.fillWidth: true
        visible: text !== ""
        wrapMode: Text.WordWrap
        textFormat: Text.PlainText
        color: Theme.c.fg
        font.family: Theme.font; font.pixelSize: Theme.textMd
        Accessible.role: Accessible.StaticText
        Accessible.name: text
    }
    component Code: Rectangle {
        property string text: ""
        property int cap: 0                    // 0 = as tall as it is
        Layout.fillWidth: true
        visible: text !== ""
        implicitHeight: cap > 0 ? Math.min(cap, codeText.implicitHeight + 12) : codeText.implicitHeight + 12
        radius: Theme.radiusSm; color: Theme.c.surface; border.width: 1; border.color: Theme.c.border; clip: true
        Flickable {
            anchors.fill: parent; anchors.margins: 6
            contentWidth: width; contentHeight: codeText.implicitHeight
            boundsBehavior: Flickable.StopAtBounds
            Text { id: codeText; width: parent.width; text: parent.parent.parent.text; textFormat: Text.PlainText; wrapMode: Text.WrapAnywhere; color: Theme.c.fg; font.family: Theme.mono; font.pixelSize: Theme.textXs
                   Accessible.role: Accessible.StaticText; Accessible.name: text }
        }
    }

    Rectangle { Layout.fillWidth: true; implicitHeight: 1; color: Theme.c.border }

    ObButton {
        visible: fix.from !== "" && !fix.job
        kind: "primary"; icon: "󰁨"; text: "Let AI fix it"; enabled_: !call.running
        description: "It shows you each step first. Nothing changes until you approve."
        onClicked: fix.press(["start", fix.from])
    }
    Say { visible: text !== ""; text: fix.problem; color: Theme.yellowText }

    RowLayout {
        visible: fix.working
        spacing: Theme.space2
        Text {
            text: "󰑓"; color: Theme.c.accent; font.family: Theme.mono; font.pixelSize: Theme.text
            RotationAnimation on rotation { from: 0; to: 360; duration: 1200; loops: Animation.Infinite; running: fix.working && fix.visible && !Theme.reduceMotion }
        }
        Say {
            text: fix.up && fix.up.state === "getting" ? "Downloading the source of " + fix.up.repo + "…"
                : fix.up && fix.up.state === "writing" ? "AI is writing a change for " + fix.up.repo + ". You can close this; it goes on in AI Threads."
                : fix.up && fix.up.state === "posting" ? "Opening the pull request…"
                : fix.stage === "planning" ? "Looking for a fix. This can take a few minutes; you can close this."
                : fix.stage === "applying" ? "Making the change…" : fix.stage === "checking" ? "Checking whether the problem is gone…" : "Putting it back…"
        }
    }

    // ---- the plan
    Say { visible: text !== "" && fix.stage !== "planning"; text: fix.job ? fix.job.cause : "" }
    Repeater {
        model: fix.stage === "plan" ? fix.job.steps : []
        delegate: ColumnLayout {
            id: st
            required property var modelData
            required property int index
            Layout.fillWidth: true
            spacing: Theme.space1
            Say { text: (st.index + 1) + ". " + st.modelData.title; font.weight: Font.DemiBold }
            Say { text: st.modelData.why; color: Theme.c.muted; font.pixelSize: Theme.textSm }
            Code { text: [st.modelData.note, st.modelData.command].filter(x => x).join("\n") }
            Say { text: (st.modelData.undo ? "Can be undone." : "Nothing to undo afterwards.") + (st.modelData.root ? " Asks for your password." : ""); color: Theme.c.muted; font.pixelSize: Theme.textSm }
        }
    }
    RowLayout {
        visible: fix.stage === "plan"
        spacing: Theme.space2
        ObButton { kind: "primary"; icon: "󰄬"; text: "Approve and fix"; enabled_: !again.args; onClicked: fix.press(["approve", fix.jobId, fix.job.hash]) }
        ObButton { kind: "ghost"; text: "No, leave it"; onClicked: fix.reset("") }
    }

    // ---- how it went
    Say { visible: fix.stage === "fixed"; text: fix.job && fix.job.checked ? "Fixed. The computer checked: the problem is gone." : "Fixed."; color: Theme.greenText; font.weight: Font.DemiBold }
    Say { visible: fix.stage === "undone"; text: "Put back as it was." }
    Say { visible: fix.stage === "advice"; text: fix.job ? fix.job.advice : "" }
    Say { visible: fix.stage === "not_fixed"; text: "That did not fix it."; color: Theme.yellowText; font.weight: Font.DemiBold }
    Say { text: fix.job ? fix.job.error : ""; color: Theme.yellowText }
    Say { visible: fix.stage === "ask"; text: "The change is made. The computer can't tell by itself: is the problem gone?"; font.weight: Font.DemiBold }
    Flow {
        Layout.fillWidth: true
        spacing: Theme.space2
        visible: !!fix.job && !fix.working && fix.stage !== "plan" && (!fix.up || fix.up.state !== "draft")
        ObButton { visible: fix.stage === "ask"; kind: "primary"; text: "Yes, it's gone"; onClicked: fix.press(["answer", fix.jobId, "gone"]) }
        ObButton { visible: fix.stage === "ask"; kind: "secondary"; text: "No, still there"; description: "Puts the change back"; onClicked: fix.press(["answer", fix.jobId, "still"]) }
        ObButton { visible: !!fix.job && fix.job.can_retry; kind: "primary"; icon: "󰑐"; text: "Try something else"; onClicked: fix.press(["retry", fix.jobId]) }
        ObButton { visible: !!fix.job && fix.job.can_undo && fix.stage !== "ask"; kind: "secondary"; icon: "󰕌"; text: "Undo"; onClicked: fix.press(["undo", fix.jobId]) }
        ObButton {
            visible: !!fix.job && fix.job.can_upstream && (!fix.up || fix.up.state !== "posted")
            kind: "secondary"; icon: "󰊤"; text: "Fix it for everyone"
            description: "AI writes a change for the project whose code is at fault. You read it before anything is public. Uses your coding AI."
            onClicked: fix.press(["upstream", fix.jobId])
        }
    }

    // ---- for everyone: read it, then post it
    Say { visible: !!fix.up && !!fix.up.error; text: fix.up && fix.up.error ? fix.up.error : ""; color: Theme.yellowText }
    ColumnLayout {
        visible: !!fix.up && fix.up.state === "draft"
        Layout.fillWidth: true
        spacing: Theme.space2
        Say { text: fix.up ? "This would be public on github.com/" + fix.up.repo + ", from your GitHub account, as a draft pull request:" : ""; color: Theme.yellowText }
        Say { text: fix.up && fix.up.title ? fix.up.title : ""; font.weight: Font.DemiBold }
        RichMessage { Layout.fillWidth: true; compact: true; textSize: Theme.textSm; text: fix.up && fix.up.body ? fix.up.body : "" }
        ObButton { kind: "ghost"; icon: fix.showPatch ? "󰅀" : "󰅂"; text: (fix.showPatch ? "Hide" : "Show") + " every changed line (" + (fix.up && fix.up.files ? fix.up.files.length : 0) + (fix.up && fix.up.files && fix.up.files.length === 1 ? " file)" : " files)")
                   onClicked: fix.showPatch = !fix.showPatch }
        Code { visible: fix.showPatch; cap: 260; text: fix.up && fix.up.patch ? fix.up.patch : "" }
        RowLayout {
            spacing: Theme.space2
            ObButton { kind: "primary"; icon: "󰒊"; text: "Post it"; onClicked: fix.press(["post", fix.jobId, fix.up.hash]) }
            ObButton { kind: "ghost"; text: "Not now"; onClicked: fix.reset("") }
        }
    }
    Say { visible: !!fix.up && fix.up.state === "posted"; text: fix.up && fix.up.url ? "Sent: " + fix.up.url : ""; color: Theme.greenText }
}
