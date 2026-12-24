import Quickshell
import Quickshell.Io
import QtQuick
import QtQuick.Layouts
import qs.controls
import qs.theme

// Problems (Obuntu Doctor): what went wrong on this computer (a crash, a failed service, an Obuntu error, a failed
// task), with known fixes first, an optional AI explanation, and a bug-report draft for you to read, edit and approve.
// Nothing changes and nothing is sent without a click here. Everything runs through `obuntu-doctor` (docs/OBUNTU-DOCTOR.md).
// Opened with `obuntu-doctor open`, the "Diagnose" button on its notification, or Security > Problems.
ColumnLayout {
    id: pr
    required property var qp
    readonly property bool shown: qp.section === "problems"
    Layout.fillWidth: true
    spacing: Theme.space2

    property var rows: []
    property string sel: ""             // the problem that is open
    property var detail: null           // obuntu-doctor show --json
    property var diag: null             // last diagnose result (fixes with their exact commands)
    property string confirm: ""         // "fix:<id>" | "send" | "forget" | "forgetall": one inline confirmation at a time
    property var ai: null               // { preview } while reading what would be shared, { answer } after
    property var draft: null            // the report draft being read / edited
    property string draftText: ""       // what the report box holds now (what would be sent)
    property string note: ""
    property bool busy: false
    property var st: ({ enabled: true, reporting_allowed: true })

    function ago(ts) {
        if (!ts) return "";
        const s = Math.max(0, Date.now() / 1000 - ts);
        if (s < 90) return "just now";
        if (s < 5400) return Math.round(s / 60) + " min ago";
        if (s < 129600) return Math.round(s / 3600) + " h ago";
        return Math.round(s / 86400) + " days ago";
    }
    function kindIcon(k) { return k === "crash" ? "󰚌" : k === "unit" ? "󰒓" : k === "task" ? "󰁨" : "󰀦"; }
    function statusText(r) {
        return ({ "new": "New", diagnosed: "Looked at", fixed: "Fixed", dismissed: "Dismissed", reported: "Reported" })[r.status] || r.status;
    }
    readonly property int open: rows.filter(r => r.status === "new" || r.status === "diagnosed").length
    readonly property bool obuntu: !!detail && !!detail.origin && detail.origin.origin === "obuntu"

    // ---------------- one command at a time, JSON back
    Component {
        id: cmdC
        Process {
            property var input: null
            property var done: null
            stdinEnabled: true
            stdout: StdioCollector { id: cmdOut }
            onStarted: { if (input !== null) write(typeof input === "string" ? input : JSON.stringify(input)); stdinEnabled = false; input = null; }
            onExited: code => {
                let res = null;
                try { res = JSON.parse(cmdOut.text.trim().split("\n").pop()); } catch (e) {}
                if (done) done(res, code, cmdOut.text);
                destroy();
            }
        }
    }
    function act(args, input, done) {
        const p = cmdC.createObject(pr, { command: ["obuntu-doctor"].concat(args), input: input === undefined ? null : input, done: done });
        p.running = true;
    }
    function refresh() {
        act(["list", "--json"], undefined, res => { pr.rows = res || []; });
        act(["status", "--json"], undefined, res => { if (res) pr.st = res; });
        if (pr.sel) loadDetail();
    }
    function loadDetail() { act(["show", pr.sel, "--json"], undefined, res => { pr.detail = res; }); }
    function select(id) {
        pr.sel = (pr.sel === id) ? "" : id;
        pr.diag = null; pr.ai = null; pr.draft = null; pr.confirm = ""; pr.note = ""; pr.detail = null;
        if (pr.sel) loadDetail();
    }
    onShownChanged: if (shown) { confirm = ""; note = ""; act(["focus"], undefined, (res, code, text) => { const f = (text || "").trim(); if (f && /^[0-9a-f]{4,12}$/.test(f)) { pr.sel = f; pr.loadDetail(); } }); refresh(); }
    Connections {
        target: pr.qp
        function onTaskFinished(title, code) { if (/^Doctor:/.test(title)) { pr.note = code === 0 ? "Done." : "That did not work. Details are in the top bar."; pr.refresh(); } }
    }

    function diagnose() {
        pr.busy = true; pr.note = "";
        act(["diagnose", pr.sel, "--json"], undefined, res => { pr.busy = false; pr.diag = res; pr.refresh(); });
    }
    function explain() {
        pr.busy = true; pr.note = "";
        act(["diagnose", pr.sel, "--preview", "--json"], undefined, res => { pr.busy = false; if (res) { pr.diag = res; pr.ai = { preview: res.ai_preview }; } });
    }
    function sendAi() {
        const pv = pr.ai && pr.ai.preview;
        if (!pv) return;
        pr.busy = true;
        act(["diagnose", pr.sel, "--ai", "--json"].concat(pv.route && !pv.route.local ? ["--allow-cloud"] : []), undefined, res => {
            pr.busy = false;
            const r = res && res.ai;
            pr.ai = r && r.ok ? { answer: r.answer, local: r.local } : { error: (r && r.error) || "The AI did not answer." };
            pr.refresh();
        });
    }
    function runFix(f) {
        pr.confirm = "";
        pr.qp.runTask("Doctor: " + f.title, ["obuntu-doctor", "fix", pr.sel, f.id, "--yes"], { doneHint: "Fix finished." });
    }
    function undoFix(id) { pr.qp.runTask("Doctor: undo", ["obuntu-doctor", "undo", pr.sel, id, "--yes"], { doneHint: "Put back." }); }
    function makeReport(withPr) {
        pr.busy = true; pr.note = "";
        act(["report", pr.sel, "--json"].concat(withPr ? ["--pr"] : []), undefined, res => {
            pr.busy = false;
            pr.draft = res;
            pr.confirm = "";
            pr.draftText = res ? res.title + "\n\n" + res.body : "";
        });
    }
    function sendReport() {
        const t = pr.draftText, i = t.indexOf("\n\n");
        pr.confirm = "";
        act(["report", pr.sel, "--send", "--stdin", "--yes", "--json"], JSON.stringify({ title: (i < 0 ? t : t.slice(0, i)).trim(), body: i < 0 ? "" : t.slice(i + 2) }), res => {
            pr.note = res && res.ok ? "Sent: " + res.url : ((res && res.error) || "It was not sent.");
            pr.refresh();
        });
    }
    function copyDeveloper() {
        Quickshell.execDetached(["bash", "-c", "obuntu-doctor report \"$1\" --bundle | wl-copy", "_", pr.sel]);
        pr.note = "Developer report copied (names, addresses and tokens are hidden).";
    }
    function saveDeveloper() {
        const dir = Quickshell.env("HOME") + "/Documents";
        Quickshell.execDetached(["bash", "-c", "mkdir -p \"$2\" && obuntu-doctor report \"$1\" --bundle --out \"$2/obuntu-problem-$1.md\"", "_", pr.sel, dir]);
        pr.note = "Saved to Documents as obuntu-problem-" + pr.sel + ".md";
    }
    function copyDraft() { Quickshell.execDetached(["wl-copy", "--", pr.draftText]); pr.note = "Copied."; }
    function forget(id) { pr.confirm = ""; pr.sel = ""; pr.detail = null; act(id ? ["forget", id] : ["forget", "--all"], undefined, () => pr.refresh()); }

    // What the section shows, and its buttons without a pointer (offscreen smoke test):
    //   qs -p shell.qml ipc call problems act state|refresh|select|diagnose|explain|sendai|fix|approve|report|send|approvesend|copy|forget|forgetyes|pause ARG
    IpcHandler {
        target: "problems"
        function act(op: string, arg: string): string {
            if (op === "refresh") { pr.refresh(); return "ok"; }
            if (op === "select") { pr.select(arg); return "ok"; }
            if (op === "diagnose") { pr.diagnose(); return "ok"; }
            if (op === "explain") { pr.explain(); return "ok"; }
            if (op === "sendai") { pr.sendAi(); return "ok"; }
            if (op === "fix") { pr.confirm = "fix:" + arg; return "ok"; }
            if (op === "approve") { const f = ((pr.diag && pr.diag.fixes) || []).find(x => x.id === arg); if (f) pr.runFix(f); return "ok"; }
            if (op === "report") { pr.makeReport(arg === "pr"); return "ok"; }
            if (op === "send") { pr.confirm = "send"; return "ok"; }
            if (op === "approvesend") { pr.sendReport(); return "ok"; }
            if (op === "copy") { pr.copyDeveloper(); return "ok"; }
            if (op === "forget") { pr.confirm = "forget"; return "ok"; }
            if (op === "forgetyes") { pr.forget(pr.sel); return "ok"; }
            if (op === "pause") { pr.act([pr.st.enabled ? "pause" : "resume"], undefined, () => pr.refresh()); return "ok"; }
            return JSON.stringify({ shown: pr.shown, rows: pr.rows.length, open: pr.open, sel: pr.sel, fixes: ((pr.diag && pr.diag.fixes) || []).length,
                                    confirm: pr.confirm, ai: pr.ai ? (pr.ai.answer ? "answer" : pr.ai.preview ? "preview" : "error") : "none",
                                    draft: pr.draft ? pr.draft.title : "", obuntu: pr.obuntu, note: pr.note });
        }
    }

    // ---------------- title + badge
    RowLayout {
        Layout.fillWidth: true
        Text {
            Layout.fillWidth: true
            text: "Problems"
            color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textLg; font.weight: Font.DemiBold
            Accessible.role: Accessible.Heading
            Accessible.name: text
        }
        ObChip {
            text: !pr.st.enabled ? "Paused" : pr.open > 0 ? pr.open + " open" : "All clear"
            selected: true
            tone: !pr.st.enabled ? "neutral" : pr.open > 0 ? "warn" : "ok"
            accessibleName: "Problems: " + text
        }
    }
    Text {
        Layout.fillWidth: true
        text: "Obuntu Doctor notices crashes, failed services and errors, and offers safe fixes. It stays on this computer: nothing changes and nothing is sent until you approve it here."
        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; wrapMode: Text.WordWrap
    }
    Text {
        visible: pr.note !== ""
        Layout.fillWidth: true
        text: pr.note
        color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textSm; wrapMode: Text.WordWrap
        Accessible.role: Accessible.StaticText
        Accessible.name: text
    }
    Text {
        visible: pr.rows.length === 0
        Layout.fillWidth: true
        text: pr.st.enabled ? "Nothing has gone wrong. Problems appear here when something does." : "Obuntu Doctor is paused, so new problems are not recorded."
        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; wrapMode: Text.WordWrap
    }

    // ---------------- the list
    Repeater {
        model: pr.rows
        delegate: ColumnLayout {
            id: item
            required property var modelData
            readonly property bool isSel: pr.sel === modelData.id
            Layout.fillWidth: true
            spacing: Theme.space2
            ObRow {
                Layout.fillWidth: true
                icon: pr.kindIcon(item.modelData.kind)
                tint: item.modelData.status === "fixed" || item.modelData.status === "reported" ? Theme.greenText : item.modelData.status === "new" ? Theme.yellowText : Theme.c.fg
                label: item.modelData.title
                sublabel: pr.statusText(item.modelData) + " · " + (item.modelData.origin === "obuntu" ? "Obuntu" : "another program") + " · "
                          + (item.modelData.count > 1 ? item.modelData.count + " times, last " : "") + pr.ago(item.modelData.last_seen)
                chevron: true
                active: item.isSel
                Accessible.name: item.modelData.title + ", " + pr.statusText(item.modelData) + (item.modelData.count > 1 ? ", " + item.modelData.count + " times" : "")
                onClicked: pr.select(item.modelData.id)
            }

            // ---- the open problem
            ColumnLayout {
                visible: item.isSel
                Layout.fillWidth: true
                Layout.leftMargin: Theme.space4
                spacing: Theme.space2

                RowLayout {
                    Layout.fillWidth: true
                    spacing: Theme.space2
                    ObButton { kind: pr.diag ? "secondary" : "primary"; icon: "󰋗"; text: pr.diag ? "Look again" : "Diagnose"; enabled_: !pr.busy
                               description: "Collect a redacted summary and check the known fixes. Changes nothing."; onClicked: pr.diagnose() }
                    ObButton { kind: "secondary"; icon: "󰧑"; text: "Explain with AI"; enabled_: !pr.busy
                               description: "Shows exactly what the AI would get, and where it goes, before anything is sent"; onClicked: pr.explain() }
                    ObButton { kind: "secondary"; icon: pr.obuntu ? "󰊤" : "󰏌"; text: pr.obuntu ? "Report to Obuntu" : "Report to its maker"; enabled_: !pr.busy
                               description: "Prepares a report you read and edit first. Nothing is sent without your OK."; onClicked: pr.makeReport(false) }
                }
                RowLayout {
                    Layout.fillWidth: true
                    spacing: Theme.space2
                    ObButton { kind: "ghost"; icon: "󰆏"; text: "Copy developer report"; description: "Everything a developer needs, with names, addresses and tokens hidden"; onClicked: pr.copyDeveloper() }
                    ObButton { kind: "ghost"; icon: "󰆓"; text: "Save"; accessibleName: "Save developer report to Documents"; onClicked: pr.saveDeveloper() }
                    Item { Layout.fillWidth: true }
                    ObButton { kind: "ghost"; icon: "󰆴"; text: "Forget"; accessibleName: "Forget this problem"; onClicked: pr.confirm = "forget" }
                }
                ColumnLayout {
                    visible: pr.confirm === "forget"
                    Layout.fillWidth: true
                    spacing: Theme.space2
                    Text { Layout.fillWidth: true; text: "Remove this problem and its drafts from the history?"; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textSm; wrapMode: Text.WordWrap }
                    RowLayout {
                        spacing: Theme.space2
                        ObButton { kind: "danger"; text: "Forget it"; onClicked: pr.forget(pr.sel) }
                        ObButton { kind: "ghost"; text: "Keep it"; onClicked: pr.confirm = "" }
                    }
                }

                ObButton { kind: "secondary"; icon: "󰁨"; text: "Let AI fix it"
                           description: "Shows what the AI would get, then each step it wants to take. Nothing changes until you approve it."
                           onClicked: pr.qp.askAi("task", "", item.modelData.title, "", item.modelData.component || item.modelData.subject || "", "") }

                // ---- what Doctor found: known fixes first
                Text { visible: !!pr.diag && (pr.diag.fixes || []).length === 0; Layout.fillWidth: true; text: "No known fix matches this one. You can ask the AI, or report it."
                       color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; wrapMode: Text.WordWrap }
                Repeater {
                    model: pr.diag ? (pr.diag.advice || []) : []
                    delegate: Text { required property string modelData; Layout.fillWidth: true; text: modelData; color: Theme.yellowText
                                     font.family: Theme.font; font.pixelSize: Theme.textSm; wrapMode: Text.WordWrap
                                     Accessible.role: Accessible.StaticText; Accessible.name: text }
                }
                Repeater {
                    model: pr.diag ? (pr.diag.fixes || []) : []
                    delegate: ColumnLayout {
                        id: fx
                        required property var modelData
                        Layout.fillWidth: true
                        spacing: Theme.space1
                        ObSection { text: "Known fix" }
                        Text { Layout.fillWidth: true; text: fx.modelData.title; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.text; font.weight: Font.DemiBold; wrapMode: Text.WordWrap }
                        Text { Layout.fillWidth: true; text: fx.modelData.why; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; wrapMode: Text.WordWrap }
                        Text { Layout.fillWidth: true; text: (fx.modelData.reversible ? "Can be undone. " : "") + (fx.modelData.root ? "Asks for your password. " : "") + (fx.modelData.risk === "medium" ? "Bigger change: use only if it is serious." : "")
                               visible: text !== ""; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; wrapMode: Text.WordWrap }
                        ObButton { visible: pr.confirm !== "fix:" + fx.modelData.id; kind: "primary"; icon: "󰁨"; text: "Fix this"; accessibleName: "Fix this: " + fx.modelData.title
                                   onClicked: pr.confirm = "fix:" + fx.modelData.id }
                        ColumnLayout {
                            visible: pr.confirm === "fix:" + fx.modelData.id
                            Layout.fillWidth: true
                            spacing: Theme.space2
                            Text { Layout.fillWidth: true; text: "This will run exactly:"; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textSm }
                            Text { Layout.fillWidth: true; text: fx.modelData.command; color: Theme.c.fg; font.family: Theme.mono; font.pixelSize: Theme.textXs; wrapMode: Text.WrapAnywhere
                                   Accessible.role: Accessible.StaticText; Accessible.name: "Command: " + text }
                            RowLayout {
                                spacing: Theme.space2
                                ObButton { kind: "primary"; text: "Approve and run"; onClicked: pr.runFix(fx.modelData) }
                                ObButton { kind: "ghost"; text: "Cancel"; onClicked: pr.confirm = "" }
                            }
                        }
                    }
                }

                // ---- fixes already tried
                Repeater {
                    model: pr.detail ? (pr.detail.fixes_applied || []) : []
                    delegate: RowLayout {
                        required property var modelData
                        Layout.fillWidth: true
                        spacing: Theme.space2
                        Text { Layout.fillWidth: true; text: "Tried: " + modelData.title + (modelData.ok ? " (worked)" : " (did not work)") + (modelData.undone ? ", put back" : "")
                               color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; wrapMode: Text.WordWrap }
                        ObButton { visible: !!modelData.undo && !modelData.undone; kind: "ghost"; text: "Undo"; accessibleName: "Undo: " + modelData.title; onClicked: pr.undoFix(modelData.fix) }
                    }
                }

                // ---- AI: preview first, then the answer
                ColumnLayout {
                    visible: !!pr.ai
                    Layout.fillWidth: true
                    spacing: Theme.space2
                    ObSection { text: pr.ai && pr.ai.answer ? "AI explanation" : "Ask the AI" }
                    Text { visible: !!(pr.ai && pr.ai.preview); Layout.fillWidth: true; wrapMode: Text.WordWrap
                           text: pr.ai && pr.ai.preview ? pr.ai.preview.route.note + " This is exactly what it would get:" : ""
                           color: pr.ai && pr.ai.preview && pr.ai.preview.route.local ? Theme.c.fg : Theme.yellowText; font.family: Theme.font; font.pixelSize: Theme.textSm }
                    Rectangle {
                        visible: !!(pr.ai && pr.ai.preview)
                        Layout.fillWidth: true
                        implicitHeight: 150
                        radius: Theme.radiusSm
                        color: Theme.c.surface
                        border.width: 1; border.color: Theme.c.border
                        clip: true
                        Flickable {
                            anchors.fill: parent; anchors.margins: Theme.space2
                            contentWidth: width; contentHeight: previewText.implicitHeight
                            boundsBehavior: Flickable.StopAtBounds
                            TextEdit {
                                id: previewText
                                width: parent.width
                                readOnly: true; selectByMouse: true; activeFocusOnTab: true
                                wrapMode: TextEdit.Wrap; textFormat: TextEdit.PlainText
                                text: pr.ai && pr.ai.preview ? pr.ai.preview.text : ""
                                color: Theme.c.fg; font.family: Theme.mono; font.pixelSize: Theme.textXs
                                Accessible.role: Accessible.EditableText; Accessible.name: "What the AI would receive"; Accessible.readOnly: true
                            }
                        }
                    }
                    RowLayout {
                        visible: !!(pr.ai && pr.ai.preview)
                        spacing: Theme.space2
                        ObButton { kind: "primary"; icon: "󰒊"; text: "Send"; enabled_: !!(pr.ai && pr.ai.preview && pr.ai.preview.route.ok) && !pr.busy
                                   accessibleName: pr.ai && pr.ai.preview && !pr.ai.preview.route.local ? "Send to the cloud AI" : "Ask the local AI"; onClicked: pr.sendAi() }
                        ObButton { kind: "ghost"; text: "Cancel"; onClicked: pr.ai = null }
                    }
                    RichMessage { visible: !!(pr.ai && pr.ai.answer); Layout.fillWidth: true; compact: true
                                  text: pr.ai ? (pr.ai.answer || "") : ""; textSize: Theme.textSm; monoSize: Theme.textXs }
                    Text { visible: !!(pr.ai && pr.ai.error && !pr.ai.answer); Layout.fillWidth: true; wrapMode: Text.WordWrap
                           text: pr.ai ? (pr.ai.error || "") : ""
                           color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textSm
                           Accessible.role: Accessible.StaticText; Accessible.name: text }
                    Text { visible: !!(pr.ai && pr.ai.answer); Layout.fillWidth: true; text: "An AI's guess, not a fix: nothing was run."
                           color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs }
                }

                // ---- the report draft: read it, edit it, approve it
                ColumnLayout {
                    visible: !!pr.draft
                    Layout.fillWidth: true
                    spacing: Theme.space2
                    ObSection { text: pr.draft && pr.draft.origin === "obuntu" ? "Report to Obuntu (a draft)" : "Report to its maker (a draft)" }
                    Text { Layout.fillWidth: true; wrapMode: Text.WordWrap; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                           text: !pr.draft ? "" : pr.draft.allowed === false ? pr.draft.why
                               : pr.draft.origin === "obuntu" ? "This is everything that would be posted publicly as an issue on github.com/" + pr.draft.repo + ". Edit it as you like."
                               : "File this with " + (pr.draft.target ? pr.draft.target.where + (pr.draft.target.url ? ": " + pr.draft.target.url : "") + ". " + pr.draft.target.how : "the app's maker.")
                           Accessible.role: Accessible.StaticText; Accessible.name: text }
                    Rectangle {
                        Layout.fillWidth: true
                        implicitHeight: 220
                        radius: Theme.radiusSm
                        color: Theme.c.surface
                        border.width: editor.activeFocus ? Theme.focusWidth : 1
                        border.color: editor.activeFocus ? Theme.focusRing : Theme.c.border
                        clip: true
                        Flickable {
                            anchors.fill: parent; anchors.margins: Theme.space2
                            contentWidth: width; contentHeight: editor.implicitHeight
                            boundsBehavior: Flickable.StopAtBounds
                            TextEdit {
                                id: editor
                                width: parent.width
                                activeFocusOnTab: true; selectByMouse: true
                                wrapMode: TextEdit.Wrap; textFormat: TextEdit.PlainText
                                color: Theme.c.fg; font.family: Theme.mono; font.pixelSize: Theme.textXs
                                Accessible.role: Accessible.EditableText; Accessible.name: "Report text (editable)"
                                text: pr.draftText
                                onTextChanged: if (text !== pr.draftText) pr.draftText = text
                                Connections { target: pr; function onDraftTextChanged() { if (editor.text !== pr.draftText) editor.text = pr.draftText; } }
                            }
                        }
                    }
                    RowLayout {
                        spacing: Theme.space2
                        ObButton { kind: "secondary"; icon: "󰆏"; text: "Copy"; accessibleName: "Copy report text"; onClicked: pr.copyDraft() }
                        ObButton { visible: !!pr.draft && pr.draft.origin === "obuntu" && pr.draft.allowed !== false && pr.confirm !== "send"; kind: "primary"; icon: "󰒊"
                                   text: "Send to GitHub…"; onClicked: pr.confirm = "send" }
                        ObButton { kind: "ghost"; text: "Close"; onClicked: { pr.draft = null; pr.confirm = ""; } }
                    }
                    ColumnLayout {
                        visible: pr.confirm === "send"
                        Layout.fillWidth: true
                        spacing: Theme.space2
                        Text { Layout.fillWidth: true; wrapMode: Text.WordWrap; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textSm
                               text: "This posts exactly the text above as a public issue using your signed-in GitHub account. It cannot be unsent." }
                        RowLayout {
                            spacing: Theme.space2
                            ObButton { kind: "primary"; text: "Post this issue"; onClicked: pr.sendReport() }
                            ObButton { kind: "ghost"; text: "Cancel"; onClicked: pr.confirm = "" }
                        }
                    }
                    Text { visible: !!(pr.draft && pr.draft.pr); Layout.fillWidth: true; wrapMode: Text.WordWrap; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                           text: "A small fix for this was drafted too. Use obuntu-doctor report " + pr.sel + " --pr to read and send it." }
                }
            }
        }
    }

    // ---------------- footer
    RowLayout {
        visible: pr.rows.length > 0
        Layout.fillWidth: true
        Layout.topMargin: Theme.space2
        spacing: Theme.space2
        ObButton { kind: "ghost"; icon: "󰆴"; text: "Forget all"; accessibleName: "Forget every problem in the history"; onClicked: pr.confirm = "forgetall" }
        Item { Layout.fillWidth: true }
    }
    ColumnLayout {
        visible: pr.confirm === "forgetall"
        Layout.fillWidth: true
        spacing: Theme.space2
        Text { Layout.fillWidth: true; text: "Delete the whole problem history and every report draft?"; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textSm; wrapMode: Text.WordWrap }
        RowLayout {
            spacing: Theme.space2
            ObButton { kind: "danger"; text: "Delete all"; onClicked: pr.forget("") }
            ObButton { kind: "ghost"; text: "Keep them"; onClicked: pr.confirm = "" }
        }
    }
    RowLayout {
        Layout.fillWidth: true
        spacing: Theme.space2
        ObButton { kind: "ghost"; icon: pr.st.enabled ? "󰏤" : "󰐊"; text: pr.st.enabled ? "Pause Doctor" : "Resume Doctor"
                   description: "Stops or starts recording new problems"
                   onClicked: pr.act([pr.st.enabled ? "pause" : "resume"], undefined, () => pr.refresh()) }
    }
}
