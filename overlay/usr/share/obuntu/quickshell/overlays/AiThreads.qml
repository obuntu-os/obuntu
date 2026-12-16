import Quickshell
import Quickshell.Io
import QtQuick
import QtQuick.Layouts
import qs.controls
import qs.theme

// AI Hub > Threads: several AI threads at once, sub-threads nested under the thread that started
// them, groups, a state dot and model + token count on every row, and "Import from…" for sessions
// you already have in Claude Code, Codex, Gemini CLI, Grok or OpenCode (read-only, you choose).
// Talks only to `obuntu-ai threads …` (docs/AI-THREADS-API.md). The Hub (`hub`) keeps the polling
// and the shared state (threads, selection, diff); this file is the view and the new actions.
RowLayout {
    id: tab
    required property var hub
    spacing: 14

    // ------------------------------------------------------------------ helpers
    function fmtTok(n) {
        n = n | 0;
        return n >= 1000000 ? (n / 1000000).toFixed(1) + "M" : (n >= 1000 ? (n / 1000).toFixed(n >= 10000 ? 0 : 1) + "k" : String(n));
    }
    function tokText(t, total) {
        const k = (total ? t.tokens_total : t.tokens) || t.tokens || {};
        const n = (k["in"] | 0) + (k.out | 0);
        return n > 0 ? ((k.estimated ? "~" : "") + fmtTok(n) + " tokens") : "";
    }
    function stateText(t) {
        if (t.archived) return "Archived";
        if (t.status === "waiting") return "Waiting for sub-threads";
        if (t.cancelled) return "Cancelled";
        if (t.state === "waiting" && t.status === "queued") return (t.queued > 0 && t.reason && /^waiting:/.test(t.reason)) ? "Queued" : "Waiting";
        return hub.threadStatusText(t);
    }
    function dotColor(t) {
        if (t.needs_user) return Theme.c.yellow;
        return t.state === "running" ? Theme.c.fg : (t.state === "done" ? Theme.c.green : (t.state === "failed" ? Theme.c.red : Theme.c.muted));
    }
    function infoLine(t) {
        return [stateText(t), t.provider_label && t.provider ? t.provider_label : "", t.model || "", tokText(t, true)]
            .filter(x => x).join("  ·  ");
    }
    function sizeLabel(s) { return ({ auto: "Auto", local: "Local", small: "Small", medium: "Medium", large: "Large" })[s] || s; }
    function projectName(p) { return String(p || "").split("/").filter(x => x).pop() || String(p || ""); }

    // The list: groups (yours, else the project folder) with sub-threads nested under their parent
    readonly property var rows: tab.buildRows(hub.threads)
    function buildRows(list) {
        const byId = {}, kids = {};
        for (const t of list || []) byId[t.id] = t;
        for (const t of list || []) if (t.parent && byId[t.parent]) (kids[t.parent] = kids[t.parent] || []).push(t);
        const groups = [], at = {};
        for (const t of list || []) {
            if (t.parent && byId[t.parent]) continue;
            const key = t.group ? "g:" + t.group : "p:" + (t.project || "");
            if (at[key] === undefined) {
                at[key] = groups.length;
                groups.push({ name: t.group ? t.group : (tab.projectName(t.project) || "Other"), icon: t.group ? "󰓩" : "󰉋", items: [] });
            }
            groups[at[key]].items.push(t);
        }
        const out = [];
        const walk = (t, d, g) => {
            out.push({ kind: "thread", t: t, depth: d });
            g.n++; if (t.state === "running") g.running++;
            for (const c of kids[t.id] || []) walk(c, d + 1, g);
        };
        for (const g of groups) {
            const head = { kind: "group", name: g.name, icon: g.icon, n: 0, running: 0 };
            out.push(head);
            for (const t of g.items) walk(t, 0, head);
        }
        return out;
    }
    readonly property var cur: (hub.threadDetail && hub.threadDetail.id === hub.threadSel ? hub.threadDetail : null)
                               || (hub.threads || []).find(x => x.id === hub.threadSel) || ({})
    readonly property var curKids: (hub.threads || []).filter(x => x.parent === hub.threadSel)
    readonly property var curParent: cur.parent ? (hub.threads || []).find(x => x.id === cur.parent) || null : null

    // ------------------------------------------------------------------ import
    property bool importing: false
    property string importSrc: ""
    property var importRows: []
    property var importPick: ({})
    property string importNote: ""
    readonly property var importSources: [
        { id: "claude", label: "Claude Code" }, { id: "codex", label: "OpenAI Codex" },
        { id: "gemini", label: "Gemini CLI" }, { id: "grok", label: "Grok" }, { id: "opencode", label: "OpenCode" }]
    readonly property int importCount: Object.keys(tab.importPick).filter(k => tab.importPick[k]).length
    function openImport() { tab.importing = true; hub.threadSel = ""; hub.threadDetail = null; if (!tab.importSrc) tab.pickSource("claude"); }
    function pickSource(id) {
        tab.importSrc = id; tab.importRows = []; tab.importPick = ({}); tab.importNote = "Looking…";
        importListProc.running = false;
        importListProc.command = ["obuntu-ai", "threads", "import", "--from", id, "--list", "--limit", "100"];
        importListProc.running = true;
    }
    function togglePick(id) { const p = Object.assign({}, tab.importPick); p[id] = !p[id]; tab.importPick = p; }
    function pickAll(on) {
        const p = {};
        for (const r of tab.importRows) if (!r.imported) p[r.id] = on;
        tab.importPick = p;
    }
    function runImport() {
        const ids = Object.keys(tab.importPick).filter(k => tab.importPick[k]);
        if (!ids.length || importRunProc.running) return;
        let a = ["obuntu-ai", "threads", "import", "--from", tab.importSrc];
        for (const i of ids) a = a.concat(["--id", i]);
        importRunProc.command = a;
        importRunProc.running = true;
    }
    Process {
        id: importListProc
        stdout: StdioCollector {
            onStreamFinished: {
                const d = hub.parseJson(this.text);
                if (!d || d.error) { tab.importRows = []; tab.importNote = (d && d.error) || "Couldn't look."; return; }
                tab.importRows = d.sessions || [];
                tab.importNote = tab.importRows.length ? "" : (d.found ? "No sessions found." : "Not installed here, or no sessions yet.");
            }
        }
    }
    Process {
        id: importRunProc
        stdout: StdioCollector { id: importOut }
        onExited: (code, status) => {
            const d = hub.parseJson(importOut.text) || {};
            if (code === 0 && !d.error) {
                const n = (d.imported || []).length, f = (d.failed || []).length, red = (d.imported || []).reduce((a, x) => a + (x.redacted | 0), 0);
                hub.statusKind = f ? "error" : "ok";
                hub.statusToast = "Imported " + n + " thread" + (n === 1 ? "" : "s") + (red ? " (" + red + " secret" + (red === 1 ? "" : "s") + " removed)" : "")
                                  + (f ? "; " + f + " could not be imported: " + d.failed[0].error : "");
                tab.importing = false;
                tab.importPick = ({});
                if (n) hub.threadSel = d.imported[0].id;
            } else {
                hub.statusKind = "error";
                hub.statusToast = d.error || "Import didn't work.";
            }
            hub.refreshThreads();
        }
    }

    // ------------------------------------------------------------------ install a missing AI tool
    readonly property var missingTools: {
        const seen = {}, out = [];
        for (const p of hub.threadProviders || []) {
            if (p.ready || !/not installed/.test(p.why || "") || seen[p.provider]) continue;
            seen[p.provider] = true;
            out.push(p);
        }
        return out;
    }
    function installTool(p) {
        // OpenAI (API key) only needs the Codex CLI; the others install and sign in through obuntu-ai-setup
        const argv = p.provider === "openai" ? ["/usr/local/bin/obuntu-install-item", "codex-cli"] : ["obuntu-ai", "connect", p.provider];
        hub.runArgvInTerm("Set up " + p.label, argv);
    }

    // ------------------------------------------------------------------ new thread / sub-thread
    property string newTier: "off"            // off = best available | auto = cheapest capable | small | large
    property bool newOrchestrate: false
    property string subTier: "auto"
    function startNew() {
        const p = String(newPrompt.text || "").trim();
        if (!p) { hub.statusKind = "error"; hub.statusToast = "Describe what the AI should do first."; return; }
        let args = ["new", "--prompt", p, "--json", hub.newThreadSandbox ? "--sandbox" : "--direct",
                    "--mode", hub.newThreadReadOnly ? "plan" : "edit", "--tier", tab.newTier];
        const proj = String(newProject.text || "").trim();
        if (proj) args = args.concat(["--project", proj]);
        const grp = String(newGroup.text || "").trim();
        if (grp) args = args.concat(["--group", grp]);
        if (tab.newOrchestrate) args.push("--orchestrate");
        if (hub.newThreadProvider !== "auto") {
            const pv = (hub.threadProviders || []).find(x => x.id === hub.newThreadProvider);
            args = args.concat(["--provider", pv ? pv.provider : hub.newThreadProvider]);
            if (pv && pv.account) args = args.concat(["--account", pv.account]);
            if (hub.newThreadPin) args.push("--pin");
        }
        hub.threadAct(args, "Thread started", true);
    }
    function clearNew() { newPrompt.text = ""; }
    function startSub() {
        const p = String(subPrompt.text || "").trim();
        if (!p) { hub.statusKind = "error"; hub.statusToast = "Describe the sub-task first."; return; }
        hub.threadAct(["delegate", hub.threadSel, "--prompt", p, "--tier", tab.subTier, "--json"], "Sub-thread started");
        subPrompt.text = "";
    }
    function sendReply(how) {
        const t = String(replyField.text || "").trim();
        if (!t) return;
        hub.threadAct([how, hub.threadSel, "--prompt", t, "--json"],
                      how === "queue" ? "Queued: it is sent when the current run ends" : (how === "steer" ? "Steering" : "Sent"));
        replyField.text = "";
    }

    // ------------------------------------------------------------------ small pieces
    component TChip: Rectangle {
        id: chip
        readonly property bool _chip: true
        property string text: ""
        property bool on: false
        property bool radio: true
        property color tone: Theme.c.accent
        signal clicked()
        implicitWidth: chipTxt.implicitWidth + 22
        implicitHeight: 26
        radius: height / 2
        color: on ? Theme.alpha(tone, 0.18) : (chipMa.containsMouse ? Theme.c.surface : "transparent")
        function group() {
            const out = [], kids = chip.parent ? chip.parent.children : [];
            for (let i = 0; i < kids.length; i++) if (kids[i] && kids[i]._chip === true && kids[i].radio && kids[i].visible) out.push(kids[i]);
            return out;
        }
        function pickAt(g, i) {
            const c = g[Math.max(0, Math.min(g.length - 1, i))];
            if (!c) return;
            c.forceActiveFocus(Qt.TabFocusReason);
            if (!c.on) c.clicked();
        }
        activeFocusOnTab: !chip.radio || chip.on || chip.activeFocus || (chip.group().indexOf(chip) === 0 && !chip.group().some(c => c.on))
        Keys.onPressed: ev => {
            const k = ev.key;
            if (Theme.isActivate(ev)) chip.clicked();
            else if (chip.radio && (k === Qt.Key_Right || k === Qt.Key_Left || k === Qt.Key_Home || k === Qt.Key_End)) {
                const g = chip.group(), at = g.indexOf(chip);
                chip.pickAt(g, k === Qt.Key_Right ? at + 1 : k === Qt.Key_Left ? at - 1 : k === Qt.Key_Home ? 0 : g.length - 1);
            } else return;
            ev.accepted = true;
        }
        Accessible.role: chip.radio ? Accessible.RadioButton : Accessible.Button
        Accessible.name: chip.text
        Accessible.checkable: chip.radio
        Accessible.checked: chip.on
        Accessible.focusable: true
        Accessible.onPressAction: chip.clicked()
        FocusRing {}
        border.width: 1
        border.color: on ? Theme.alpha(tone, 0.6) : Theme.c.border
        Text {
            id: chipTxt
            anchors.centerIn: parent
            text: chip.text
            color: chip.on ? Theme.c.fg : Theme.c.muted
            font.family: Theme.font; font.pixelSize: Theme.textSm; font.weight: chip.on ? Font.DemiBold : Font.Normal
        }
        MouseArea { id: chipMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: chip.clicked() }
    }
    component TTag: Rectangle {
        property string text: ""
        property color tone: Theme.c.muted
        implicitWidth: tagTxt.implicitWidth + 12
        implicitHeight: 18
        radius: 9
        color: Theme.alpha(tone, 0.14)
        Text { id: tagTxt; anchors.centerIn: parent; text: parent.text; color: parent.tone; font.family: Theme.font; font.pixelSize: Theme.textXs; font.weight: Font.DemiBold }
    }
    component Heading: ColumnLayout {
        property string title: ""
        property string note: ""
        spacing: 1
        Layout.fillWidth: true
        Layout.topMargin: 6
        Text { text: parent.title; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.text; font.weight: Font.DemiBold }
        Text { visible: parent.note !== ""; Layout.fillWidth: true; wrapMode: Text.Wrap; text: parent.note; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm }
    }
    // The state dot: running pulses, waiting is hollow, done green, failed red, needs you yellow
    component StateDot: Rectangle {
        id: dot
        property var t: ({})
        property bool pulse: true
        width: 9; height: 9; radius: 5
        readonly property bool hollow: !t.needs_user && t.state === "waiting"
        color: hollow ? "transparent" : tab.dotColor(t)
        border.width: hollow ? 1.5 : 0
        border.color: Theme.c.muted
        Accessible.ignored: true
        SequentialAnimation on opacity {
            running: dot.t.state === "running" && dot.pulse && tab.hub.visible && !Theme.reduceMotion; loops: Animation.Infinite
            NumberAnimation { to: 0.25; duration: Theme.pulse / 2 } NumberAnimation { to: 1; duration: Theme.pulse / 2 }
        }
    }

    // ------------------------------------------------------------------ list column
    ColumnLayout {
        Layout.preferredWidth: 280
        Layout.maximumWidth: 280
        Layout.minimumWidth: 230
        Layout.fillWidth: false
        Layout.fillHeight: true
        spacing: 6
        RowLayout {
            Layout.fillWidth: true
            spacing: 6
            ObButton {
                Layout.fillWidth: true
                kind: hub.threadSel === "" && !tab.importing ? "primary" : "secondary"
                icon: "󰐕"; text: "New thread"
                onClicked: { tab.importing = false; hub.threadSel = ""; hub.threadDetail = null; newPrompt.input.forceActiveFocus(Qt.TabFocusReason); }
            }
            ObButton {
                kind: tab.importing ? "primary" : "secondary"
                icon: "󰋺"; text: "Import…"
                accessibleName: "Import threads from another AI tool"
                description: "Claude Code, Codex, Gemini CLI, Grok or OpenCode: you choose what comes in"
                onClicked: tab.openImport()
            }
        }
        RowLayout {
            Layout.fillWidth: true
            spacing: 6
            TChip {
                radio: false
                text: "Show archived"
                on: hub.threadsShowArchived
                onClicked: { hub.threadsShowArchived = !hub.threadsShowArchived; hub.refreshThreads(); }
            }
            Item { Layout.fillWidth: true }
            ObButton {
                visible: hub.studioInstalled
                kind: "ghost"; icon: "󰏌"; text: "Studio"
                implicitHeight: 26
                accessibleName: "Open in the Obuntu AI Studio app"
                onClicked: Quickshell.execDetached(hub.threadSel ? ["obuntu-ai-studio", "--thread", hub.threadSel] : ["obuntu-ai-studio"])
            }
        }
        Flickable {
            Layout.fillWidth: true
            Layout.fillHeight: true
            clip: true
            contentHeight: tList.implicitHeight
            boundsBehavior: Flickable.StopAtBounds
            ColumnLayout {
                id: tList
                width: parent.width
                spacing: 2
                Text {
                    visible: (hub.threads || []).length === 0
                    Layout.fillWidth: true; wrapMode: Text.Wrap
                    text: "No threads yet. Each thread is one job for an AI in one project folder; several can run at once, and a thread can start sub-threads. Import: bring in what you already did in another AI tool."
                    color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                }
                Repeater {
                    model: tab.rows
                    delegate: Item {
                        id: row
                        required property var modelData
                        readonly property bool isGroup: modelData.kind === "group"
                        readonly property var t: modelData.t || ({})
                        readonly property bool _hubRow: !isGroup
                        readonly property bool sel: !isGroup && hub.threadSel === t.id
                        Layout.fillWidth: true
                        implicitHeight: isGroup ? 26 : 46
                        activeFocusOnTab: !isGroup
                        Keys.onPressed: ev => { if (!row.isGroup) hub.rowKeys(row, ev, () => { tab.importing = false; hub.selectThread(row.t.id); }); }
                        Accessible.role: row.isGroup ? Accessible.StaticText : Accessible.ListItem
                        Accessible.name: row.isGroup ? ("Group " + modelData.name + ", " + modelData.n + " threads" + (modelData.running ? ", " + modelData.running + " running" : ""))
                                         : ((row.t.parent ? "Sub-thread: " : "") + (row.t.title || "") + ", " + tab.stateText(row.t)
                                            + (row.t.needs_user ? ", needs you" : "") + (row.t.model ? ", " + row.t.model : "")
                                            + (tab.tokText(row.t, true) ? ", " + tab.tokText(row.t, true) : ""))
                        Accessible.description: row.isGroup ? "" : (row.t.provider_label || "")
                        Accessible.focusable: !row.isGroup
                        Accessible.selected: row.sel
                        Accessible.onPressAction: if (!row.isGroup) hub.selectThread(row.t.id)
                        Text {
                            visible: row.isGroup
                            anchors.left: parent.left; anchors.right: parent.right; anchors.bottom: parent.bottom; anchors.bottomMargin: 2
                            text: modelData.icon + "  " + modelData.name + (modelData.running ? "   " + modelData.running + " running" : "")
                            color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs + 1; font.weight: Font.DemiBold
                            elide: Text.ElideMiddle
                        }
                        Rectangle {
                            visible: !row.isGroup
                            anchors.fill: parent
                            anchors.leftMargin: Math.min(3, modelData.depth || 0) * 14
                            radius: Theme.radius - 2
                            color: row.sel ? Theme.c.surface : (trMa.containsMouse ? Theme.alpha(Theme.c.surface, 0.5) : "transparent")
                            border.width: row.sel ? 1 : 0
                            border.color: Theme.c.border
                            FocusRing { gap: -Theme.focusWidth; visible: row.activeFocus }
                            MouseArea { id: trMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: { tab.importing = false; hub.selectThread(row.t.id); } }
                            RowLayout {
                                anchors.fill: parent
                                anchors.leftMargin: 8; anchors.rightMargin: 8
                                spacing: 8
                                Text {
                                    visible: (modelData.depth || 0) > 0
                                    text: "󰘍"; color: Theme.c.muted; font.family: Theme.mono; font.pixelSize: Theme.textMd
                                    Accessible.ignored: true
                                }
                                StateDot { t: row.t; Layout.alignment: Qt.AlignVCenter }
                                ColumnLayout {
                                    Layout.fillWidth: true
                                    Layout.minimumWidth: 0
                                    spacing: 1
                                    Text { Layout.fillWidth: true; elide: Text.ElideRight; text: row.t.title || ""; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textSm + 1; font.weight: Font.Medium }
                                    Text {
                                        Layout.fillWidth: true; elide: Text.ElideRight
                                        text: (row.t.needs_user ? "Needs you  ·  " : "") + tab.infoLine(row.t)
                                        color: row.t.needs_user ? Theme.yellowText : Theme.c.muted
                                        font.family: Theme.font; font.pixelSize: Theme.textXs + 1
                                    }
                                }
                                Text { text: hub.fmtAgo(row.t.updated_at); color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs; Accessible.ignored: true }
                            }
                        }
                    }
                }
            }
        }
    }

    Rectangle { Layout.fillHeight: true; implicitWidth: 1; color: Theme.c.border }

    // ------------------------------------------------------------------ import view
    ColumnLayout {
        Layout.fillWidth: true
        Layout.fillHeight: true
        visible: tab.importing
        spacing: 8
        Heading {
            Layout.topMargin: 0
            title: "Import from another AI tool"
            note: "Pick what to bring in. Nothing is changed in those tools' folders (read-only), API keys and tokens are removed, and tool output is left out. An imported thread continues on any AI you choose."
        }
        Flow {
            Layout.fillWidth: true
            spacing: 6
            Repeater {
                model: tab.importSources
                delegate: TChip {
                    required property var modelData
                    text: modelData.label
                    on: tab.importSrc === modelData.id
                    onClicked: tab.pickSource(modelData.id)
                }
            }
        }
        Text {
            visible: tab.importNote !== ""
            Layout.fillWidth: true; wrapMode: Text.Wrap
            text: tab.importNote
            color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
        }
        RowLayout {
            visible: tab.importRows.length > 0
            spacing: 6
            ObButton { kind: "ghost"; text: "Select all new"; implicitHeight: 26; onClicked: tab.pickAll(true) }
            ObButton { kind: "ghost"; text: "Select none"; implicitHeight: 26; onClicked: tab.pickAll(false) }
            Item { Layout.fillWidth: true }
        }
        Flickable {
            Layout.fillWidth: true
            Layout.fillHeight: true
            clip: true
            contentHeight: impList.implicitHeight
            boundsBehavior: Flickable.StopAtBounds
            ColumnLayout {
                id: impList
                width: parent.width
                spacing: 2
                Repeater {
                    model: tab.importRows
                    delegate: Rectangle {
                        id: irow
                        required property var modelData
                        readonly property bool _hubRow: true
                        readonly property bool picked: !!tab.importPick[modelData.id]
                        Layout.fillWidth: true
                        implicitHeight: 46
                        radius: Theme.radius - 2
                        color: picked ? Theme.alpha(Theme.c.accent, 0.12) : (iMa.containsMouse ? Theme.alpha(Theme.c.surface, 0.6) : "transparent")
                        opacity: modelData.imported ? 0.55 : 1
                        activeFocusOnTab: !modelData.imported
                        function act() { if (!irow.modelData.imported) tab.togglePick(irow.modelData.id); }
                        Keys.onPressed: ev => hub.rowKeys(irow, ev, irow.act)
                        Accessible.role: Accessible.CheckBox
                        Accessible.name: (modelData.title || "") + ", " + (modelData.messages | 0) + " messages"
                                         + (modelData.imported ? ", already imported" : "")
                        Accessible.description: modelData.project || ""
                        Accessible.checkable: true
                        Accessible.checked: irow.picked
                        Accessible.focusable: true
                        Accessible.onPressAction: irow.act()
                        FocusRing { gap: -Theme.focusWidth }
                        MouseArea { id: iMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: irow.act() }
                        RowLayout {
                            anchors.fill: parent
                            anchors.leftMargin: 10; anchors.rightMargin: 10
                            spacing: 10
                            Rectangle {
                                width: 16; height: 16; radius: Theme.radiusXs
                                color: irow.picked ? Theme.c.accent : "transparent"
                                border.width: 1; border.color: irow.picked ? Theme.c.accent : Theme.c.border
                                Text { anchors.centerIn: parent; visible: irow.picked; text: "✓"; color: Theme.c.bg; font.pixelSize: Theme.textSm; font.weight: Font.Bold }
                                Accessible.ignored: true
                            }
                            ColumnLayout {
                                Layout.fillWidth: true
                                Layout.minimumWidth: 0
                                spacing: 1
                                Text { Layout.fillWidth: true; elide: Text.ElideRight; text: modelData.title || ""; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textSm + 1; font.weight: Font.Medium }
                                Text {
                                    Layout.fillWidth: true; elide: Text.ElideMiddle
                                    text: [tab.projectName(modelData.project), hub.fmtAgo(modelData.updated) ? hub.fmtAgo(modelData.updated) + " ago" : "",
                                           (modelData.messages | 0) + " messages", modelData.model || ""].filter(x => x).join("  ·  ")
                                    color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs + 1
                                }
                            }
                            TTag { visible: modelData.imported; text: "Already imported"; tone: Theme.c.green }
                        }
                    }
                }
            }
        }
        RowLayout {
            spacing: 6
            ObButton {
                kind: "primary"; icon: "󰋺"
                text: importRunProc.running ? "Importing…" : (tab.importCount ? "Import " + tab.importCount + (tab.importCount === 1 ? " thread" : " threads") : "Import")
                enabled_: tab.importCount > 0 && !importRunProc.running
                onClicked: tab.runImport()
            }
            ObButton { kind: "ghost"; text: "Cancel"; onClicked: tab.importing = false }
            Item { Layout.fillWidth: true }
        }
    }

    // ------------------------------------------------------------------ new thread form
    Flickable {
        Layout.fillWidth: true
        Layout.fillHeight: true
        visible: hub.threadSel === "" && !tab.importing
        clip: true
        contentHeight: newCol.implicitHeight + 8
        boundsBehavior: Flickable.StopAtBounds
        ColumnLayout {
            id: newCol
            width: parent.width - 4
            x: 2
            spacing: 10
            Heading {
                Layout.topMargin: 0
                title: "New thread"
                note: "Obuntu picks the AI with room for the job and moves on when one runs low."
            }
            ObField {
                id: newPrompt
                icon: "󰚩"
                placeholder: "What should the AI do? e.g. fix the failing test"
                accessibleName: "Task for the AI"
                input.onAccepted: tab.startNew()
            }
            ObField {
                id: newProject
                icon: "󰉋"
                placeholder: "Project folder, e.g. ~/code/app (empty: a new folder)"
                accessibleName: "Project folder"
                input.onAccepted: tab.startNew()
            }
            ObField {
                id: newGroup
                icon: "󰓩"
                placeholder: "Group (optional), e.g. Release 2"
                accessibleName: "Group"
                input.onAccepted: tab.startNew()
            }
            Text { text: "Where it works"; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm }
            Flow {
                Layout.fillWidth: true
                spacing: 6
                TChip { text: "Sandbox (recommended)"; on: hub.newThreadSandbox; onClicked: hub.newThreadSandbox = true }
                TChip { text: "Work directly in folder"; on: !hub.newThreadSandbox; onClicked: hub.newThreadSandbox = false }
            }
            Text {
                Layout.fillWidth: true; wrapMode: Text.Wrap
                text: hub.newThreadSandbox ? "Works on a copy (a git worktree for git projects). Your folder changes only when you press Apply."
                                           : "Changes land in your folder as the AI works."
                color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs + 1
            }
            Flow {
                Layout.fillWidth: true
                spacing: 6
                TChip { text: "Can change files"; on: !hub.newThreadReadOnly; onClicked: hub.newThreadReadOnly = false }
                TChip { text: "Read-only (plan, review)"; on: hub.newThreadReadOnly; onClicked: hub.newThreadReadOnly = true }
            }
            Text { text: "Which AI"; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm }
            Flow {
                Layout.fillWidth: true
                spacing: 6
                TChip { text: "Auto (recommended)"; on: hub.newThreadProvider === "auto"; onClicked: hub.newThreadProvider = "auto" }
                Repeater {
                    model: (hub.threadProviders || []).filter(p => p.ready)
                    delegate: TChip {
                        required property var modelData
                        text: modelData.label + (modelData.limited ? " · limited" : (modelData.remaining_pct != null ? " · " + Math.round(modelData.remaining_pct) + "%" : ""))
                        on: hub.newThreadProvider === modelData.id
                        onClicked: hub.newThreadProvider = modelData.id
                    }
                }
            }
            TChip {
                visible: hub.newThreadProvider !== "auto"
                radio: false
                text: (hub.newThreadPin ? "󰐃 " : "") + "Keep it on this AI (no automatic switching)"
                on: hub.newThreadPin
                onClicked: hub.newThreadPin = !hub.newThreadPin
            }
            Text { visible: hub.newThreadProvider === "auto"; text: "Model size"; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm }
            Flow {
                visible: hub.newThreadProvider === "auto"
                Layout.fillWidth: true
                spacing: 6
                TChip { text: "Best available"; on: tab.newTier === "off"; onClicked: tab.newTier = "off" }
                TChip { text: "Cheapest that can do it"; on: tab.newTier === "auto"; onClicked: tab.newTier = "auto" }
                TChip { text: "Small"; on: tab.newTier === "small"; onClicked: tab.newTier = "small" }
                TChip { text: "Large"; on: tab.newTier === "large"; onClicked: tab.newTier = "large" }
            }
            TChip {
                radio: false
                text: "Can start sub-threads"
                on: tab.newOrchestrate
                onClicked: tab.newOrchestrate = !tab.newOrchestrate
            }
            Text {
                Layout.fillWidth: true; wrapMode: Text.Wrap
                text: tab.newOrchestrate ? "The AI may hand a self-contained sub-task to a cheaper helper thread; its report comes back to this thread."
                                         : "You can always start a sub-thread yourself from the thread's page."
                color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs + 1
            }
            Text {
                visible: (hub.threadProviders || []).length > 0 && (hub.threadProviders || []).filter(p => p.ready).length === 0
                Layout.fillWidth: true; wrapMode: Text.Wrap
                text: "No AI coding tool is ready yet. Sign in to one on the Providers tab."
                color: Theme.yellowText; font.family: Theme.font; font.pixelSize: Theme.textSm
            }
            // AI tools that aren't installed here: one click installs and signs in (in the top-bar panel, no terminal)
            Flow {
                Layout.fillWidth: true
                spacing: 6
                visible: tab.missingTools.length > 0
                Text { text: "Not installed:"; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; height: 28; verticalAlignment: Text.AlignVCenter }
                Repeater {
                    model: tab.missingTools
                    delegate: ObButton {
                        required property var modelData
                        kind: "ghost"; icon: "󰇚"; implicitHeight: 28
                        text: "Install " + modelData.label
                        description: modelData.provider === "openai" ? "Installs the Codex CLI that runs OpenAI with your API key"
                                                                      : "Installs it, then signs in with your browser"
                        onClicked: tab.installTool(modelData)
                    }
                }
            }
            RowLayout {
                ObButton { kind: "primary"; icon: "󰐊"; text: "Start"; onClicked: tab.startNew() }
                Item { Layout.fillWidth: true }
            }
        }
    }

    // ------------------------------------------------------------------ one thread
    Flickable {
        id: tFlick
        Layout.fillWidth: true
        Layout.fillHeight: true
        visible: hub.threadSel !== "" && !tab.importing
        clip: true
        contentHeight: tCol.implicitHeight + 8
        boundsBehavior: Flickable.StopAtBounds
        readonly property var t: tab.cur
        ColumnLayout {
            id: tCol
            width: parent.width - 4
            x: 2
            spacing: 8
            ObButton {
                visible: !!tab.curParent
                kind: "ghost"; icon: "󰁍"; implicitHeight: 26
                text: tab.curParent ? "Sub-thread of “" + tab.curParent.title + "”" : ""
                accessibleName: tab.curParent ? "Go to the thread that started this sub-thread: " + tab.curParent.title : ""
                onClicked: hub.selectThread(tab.curParent.id)
            }
            RowLayout {
                Layout.fillWidth: true
                spacing: 8
                Rectangle {
                    Accessible.ignored: true
                    width: 26; height: 26; radius: 7
                    color: Theme.alpha(Theme.c.fg, 0.06); border.width: 1; border.color: Theme.c.border
                    Text { anchors.centerIn: parent; text: hub.provGlyph(tFlick.t.provider || ""); color: Theme.c.fg; font.family: Theme.mono; font.pixelSize: Theme.text; font.weight: Font.DemiBold }
                }
                ColumnLayout {
                    Layout.fillWidth: true
                    Layout.minimumWidth: 0
                    spacing: 1
                    Text { Layout.fillWidth: true; elide: Text.ElideRight; text: tFlick.t.title || ""; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.text + 1; font.weight: Font.DemiBold }
                    Text {
                        Layout.fillWidth: true; elide: Text.ElideRight
                        text: [tFlick.t.provider_label, tFlick.t.model, tFlick.t.sandbox ? "sandbox" : "in folder",
                               tFlick.t.mode === "plan" ? "read-only" : "", tFlick.t.pinned ? "pinned" : "",
                               tFlick.t.tier && tFlick.t.tier !== "off" ? "size: " + tab.sizeLabel(tFlick.t.tier) : "",
                               tab.tokText(tFlick.t, false), (tFlick.t.children || []).length ? "with sub-threads " + tab.tokText(tFlick.t, true) : ""].filter(x => x).join("  ·  ")
                        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs + 1
                    }
                }
                StateDot { t: tFlick.t; Layout.alignment: Qt.AlignVCenter }
                TTag { text: tab.stateText(tFlick.t); tone: tab.dotColor(tFlick.t); Layout.alignment: Qt.AlignVCenter }
            }
            Text {
                Layout.fillWidth: true; wrapMode: Text.Wrap
                visible: !!tFlick.t.reason && !tFlick.t.needs_user
                text: tFlick.t.reason || ""
                color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs + 1
            }
            Text {
                Layout.fillWidth: true; wrapMode: Text.Wrap
                visible: !!tFlick.t.imported
                text: "Imported from " + ((tFlick.t.imported || {}).label || "another AI tool") + " (" + ((tFlick.t.imported || {}).messages | 0) + " messages"
                      + (((tFlick.t.imported || {}).redacted | 0) ? ", " + (tFlick.t.imported || {}).redacted + " secrets removed" : "") + "). Reply to continue it on any AI."
                color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs + 1
            }
            Rectangle {   // "Something needs you" banner
                Layout.fillWidth: true
                visible: !!tFlick.t.needs_user
                implicitHeight: nyTxt.implicitHeight + 14
                radius: Theme.radius - 2
                color: Theme.alpha(Theme.c.yellow, 0.10)
                border.width: 1; border.color: Theme.alpha(Theme.c.yellow, 0.5)
                Accessible.role: Accessible.AlertMessage
                Accessible.name: "Needs you: " + (tFlick.t.needs_user || "")
                Text { id: nyTxt; anchors.fill: parent; anchors.margins: 7; wrapMode: Text.Wrap; text: "Needs you: " + (tFlick.t.needs_user || ""); color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textSm }
            }
            Flow {
                Layout.fillWidth: true
                spacing: 6
                ObButton { visible: !!tFlick.t.running; kind: "danger"; icon: "󰓛"; text: "Stop"; implicitHeight: 28; onClicked: hub.threadAct(["stop", hub.threadSel, "--json"], "Stopped") }
                ObButton {
                    visible: !!tFlick.t.running || tFlick.t.status === "waiting" || tab.curKids.some(k => k.running)
                    kind: "ghost"; icon: "󰜺"; text: "Cancel all"; implicitHeight: 28
                    description: "Stop this thread and every sub-thread it started"
                    onClicked: hub.threadAct(["cancel", hub.threadSel, "--json"], "Cancelled")
                }
                ObButton { implicitHeight: 28; icon: "󰑓"; text: "Switch AI"; description: "Move this thread to the next best AI, keeping its context"
                           onClicked: hub.threadAct(["switch", hub.threadSel, "--json"], "Switching to the next best AI") }
                ObButton { implicitHeight: 28; icon: "󰐃"; text: tFlick.t.pinned ? "Unpin" : "Pin"
                           description: tFlick.t.pinned ? "Let Obuntu move it when quota runs low" : "Keep it on the current AI and account"
                           enabled_: !!tFlick.t.pinned || !!tFlick.t.provider
                           onClicked: hub.threadAct(tFlick.t.pinned ? ["pin", hub.threadSel, "--unpin"] : ["pin", hub.threadSel, "--json"], tFlick.t.pinned ? "Unpinned" : "Pinned") }
                ObButton {
                    visible: !tFlick.t.running && (tFlick.t.state === "failed" || tFlick.t.status === "stopped" || tFlick.t.state === "done") && !tFlick.t.imported
                    implicitHeight: 28; icon: "󰁝"; text: "Retry bigger"
                    description: "Run it again on a larger model size"
                    onClicked: hub.threadAct(["retry", hub.threadSel, "--json"], "Retrying on a larger model")
                }
                ObButton { implicitHeight: 28; icon: "󰉋"; text: "Open folder"
                           onClicked: Quickshell.execDetached(["xdg-open", tFlick.t.sandbox_path || tFlick.t.project || ""]) }
                ObButton {
                    visible: !tFlick.t.running && tFlick.t.status !== "waiting" && !tFlick.t.archived
                    kind: "ghost"; implicitHeight: 28; icon: "󰄬"; text: "Settle"
                    description: "Archive this thread and its sub-threads and free their sandboxes (asks you to apply or discard changes first)"
                    onClicked: { hub.threadAct(["settle", hub.threadSel, "--json"], "Settled and archived"); }
                }
                ObButton {
                    visible: !!tFlick.t.archived
                    kind: "ghost"; implicitHeight: 28; icon: "󰁯"; text: "Unarchive"
                    onClicked: hub.threadAct(["unarchive", hub.threadSel, "--json"], "Back in the list")
                }
                ObButton { visible: !tFlick.t.running; kind: "ghost"; implicitHeight: 28; icon: "󰆴"; text: "Delete"
                           description: "Delete the thread, its sub-threads and sandboxes (your folder is not touched)"
                           onClicked: { hub.threadAct(["delete", hub.threadSel, "--json"], "Thread deleted"); hub.threadSel = ""; } }
            }
            RowLayout {   // group
                Layout.fillWidth: true
                spacing: 6
                ObField {
                    id: groupField
                    icon: "󰓩"
                    implicitHeight: 28
                    fontSize: Theme.textSm
                    placeholder: tFlick.t.group ? "Group: " + tFlick.t.group : "Put it in a group (also its sub-threads)"
                    accessibleName: "Group name"
                    input.onAccepted: { hub.threadAct(["group", hub.threadSel, groupField.text.trim()], groupField.text.trim() ? "Added to the group" : "Removed from its group"); groupField.text = ""; }
                }
                ObButton {
                    implicitHeight: 28; kind: "ghost"; text: tFlick.t.group && !groupField.text.trim() ? "Ungroup" : "Set group"
                    onClicked: { hub.threadAct(["group", hub.threadSel, groupField.text.trim()], groupField.text.trim() ? "Added to the group" : "Removed from its group"); groupField.text = ""; }
                }
            }
            Flow {   // move to a specific AI / account
                Layout.fillWidth: true
                spacing: 6
                Text { text: "Move to:"; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; height: 26; verticalAlignment: Text.AlignVCenter }
                Repeater {
                    model: (hub.threadProviders || []).filter(p => p.ready && p.id !== tFlick.t.key)
                    delegate: TChip {
                        required property var modelData
                        radio: false
                        text: modelData.label
                        onClicked: {
                            const a = ["switch", hub.threadSel, "--provider", modelData.provider, "--json"];
                            hub.threadAct(modelData.account ? a.concat(["--account", modelData.account]) : a, "Moving to " + modelData.label);
                        }
                    }
                }
            }

            // Sub-threads
            ColumnLayout {
                Layout.fillWidth: true
                spacing: 4
                visible: !tFlick.t.imported || tab.curKids.length > 0
                Heading {
                    title: "Sub-threads"
                    note: tab.curKids.length ? "Their reports come back to this thread. Open one to see its work."
                                              : "Hand a self-contained sub-task to another AI. It starts on the cheapest model that can do it."
                }
                Repeater {
                    model: tab.curKids
                    delegate: Rectangle {
                        id: krow
                        required property var modelData
                        readonly property bool _hubRow: true
                        Layout.fillWidth: true
                        implicitHeight: 38
                        radius: Theme.radius - 2
                        color: kMa.containsMouse ? Theme.alpha(Theme.c.surface, 0.6) : Theme.alpha(Theme.c.surface, 0.3)
                        activeFocusOnTab: true
                        Keys.onPressed: ev => hub.rowKeys(krow, ev, () => hub.selectThread(krow.modelData.id))
                        Accessible.role: Accessible.ListItem
                        Accessible.name: "Sub-thread " + (modelData.title || "") + ", " + tab.stateText(modelData) + (modelData.model ? ", " + modelData.model : "")
                        Accessible.focusable: true
                        Accessible.onPressAction: hub.selectThread(krow.modelData.id)
                        FocusRing { gap: -Theme.focusWidth }
                        MouseArea { id: kMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: hub.selectThread(krow.modelData.id) }
                        RowLayout {
                            anchors.fill: parent
                            anchors.leftMargin: 10; anchors.rightMargin: 10
                            spacing: 8
                            StateDot { t: krow.modelData; Layout.alignment: Qt.AlignVCenter }
                            Text { Layout.fillWidth: true; elide: Text.ElideRight; text: krow.modelData.title || ""; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textSm + 1 }
                            Text { text: tab.infoLine(krow.modelData); color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs + 1; elide: Text.ElideRight; Layout.maximumWidth: 260 }
                        }
                    }
                }
                ObField {
                    id: subPrompt
                    icon: "󰘍"
                    placeholder: "A sub-task, e.g. update the changelog for these changes"
                    accessibleName: "Sub-task for a new sub-thread"
                    input.onAccepted: tab.startSub()
                }
                RowLayout {
                    Layout.fillWidth: true
                    spacing: 6
                    Flow {
                        Layout.fillWidth: true
                        spacing: 6
                        Repeater {
                            model: ["auto", "local", "small", "medium", "large"]
                            delegate: TChip {
                                required property string modelData
                                text: tab.sizeLabel(modelData)
                                on: tab.subTier === modelData
                                onClicked: tab.subTier = modelData
                            }
                        }
                    }
                    ObButton { kind: "primary"; icon: "󰐊"; text: "Start sub-thread"; implicitHeight: 28; onClicked: tab.startSub() }
                }
            }

            // Changes in the sandbox
            ColumnLayout {
                Layout.fillWidth: true
                visible: !!hub.threadDiff && (hub.threadDiff.files || []).length > 0 && !tFlick.t.running
                spacing: 4
                Heading { title: "Changes"; note: "In the sandbox. Your folder is untouched until you press Apply." }
                Repeater {
                    model: hub.threadDiff ? (hub.threadDiff.files || []).slice(0, 30) : []
                    delegate: Text {
                        required property var modelData
                        Layout.fillWidth: true; elide: Text.ElideMiddle
                        text: modelData.status.charAt(0).toUpperCase() + "  " + modelData.path
                              + (modelData.add != null ? "   +" + modelData.add + " −" + modelData.del : "")
                        color: Theme.c.fg; font.family: Theme.mono; font.pixelSize: Theme.textXs + 1
                    }
                }
                Rectangle {
                    Layout.fillWidth: true
                    implicitHeight: Math.min(220, patchTxt.implicitHeight + 12)
                    radius: Theme.radius - 2
                    color: Theme.c.surface
                    clip: true
                    Text {
                        id: patchTxt
                        x: 6; y: 6; width: parent.width - 12
                        text: hub.threadDiff ? (hub.threadDiff.files || []).map(f => f.patch).join("").split("\n").slice(0, 60).join("\n") : ""
                        color: Theme.c.fg; font.family: Theme.mono; font.pixelSize: Theme.textXs
                        wrapMode: Text.NoWrap; elide: Text.ElideRight; textFormat: Text.PlainText
                        Accessible.ignored: true
                    }
                }
                RowLayout {
                    spacing: 6
                    ObButton { kind: "primary"; icon: "󰄬"; text: "Apply to my folder"; implicitHeight: 28; onClicked: hub.threadAct(["apply", hub.threadSel, "--json"], "Applied") }
                    ObButton { icon: "󰜺"; text: "Discard"; implicitHeight: 28; onClicked: hub.threadAct(["discard", hub.threadSel, "--json"], "Changes discarded") }
                    ObButton { kind: "ghost"; icon: "󰉋"; text: "Open sandbox"; implicitHeight: 28; onClicked: Quickshell.execDetached(["xdg-open", (hub.threadDiff && hub.threadDiff.path) || tFlick.t.sandbox_path || ""]) }
                }
            }

            // Conversation (tool lines are shown as live activity below)
            Repeater {
                model: (tFlick.t.events || []).filter(e => e.kind !== "tool" && !(e.kind === "status" && !/^(Working in a sandbox|pinned|unpinned)/.test(e.text))).slice(-40)
                delegate: ColumnLayout {
                    id: ev
                    required property var modelData
                    readonly property bool turn: modelData.kind === "user" || modelData.kind === "assistant"
                    readonly property bool child: modelData.kind === "child"
                    Layout.fillWidth: true
                    spacing: 1
                    Text {
                        visible: ev.turn || ev.child
                        text: ev.child ? "Sub-thread report" : (ev.modelData.kind === "user" ? (ev.modelData.data && ev.modelData.data.queued ? "You (queued)" : "You")
                              : ((ev.modelData.data && ev.modelData.data.key) ? hub.providerLabelFor(ev.modelData.data.key) : "AI"))
                        color: ev.child ? Theme.c.accent : Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs + 1; font.weight: Font.DemiBold
                    }
                    Rectangle {
                        Layout.fillWidth: true
                        implicitHeight: evTxt.implicitHeight + (ev.child ? 12 : 0)
                        radius: Theme.radius - 2
                        color: ev.child ? Theme.alpha(Theme.c.accent, 0.08) : "transparent"
                        border.width: ev.child ? 1 : 0
                        border.color: Theme.alpha(Theme.c.accent, 0.35)
                        Text {
                            id: evTxt
                            x: ev.child ? 6 : 0; y: ev.child ? 6 : 0; width: parent.width - (ev.child ? 12 : 0)
                            wrapMode: Text.Wrap; textFormat: Text.PlainText
                            text: (ev.turn || ev.child) ? ev.modelData.text : ("— " + ev.modelData.text)
                            color: (ev.turn || ev.child) ? Theme.c.fg : (ev.modelData.kind === "error" ? Theme.redText : (ev.modelData.kind === "needs_user" ? Theme.yellowText : Theme.c.muted))
                            font.family: Theme.font; font.pixelSize: (ev.turn || ev.child) ? Theme.textSm + 1 : Theme.textXs + 1
                            font.italic: !(ev.turn || ev.child)
                        }
                    }
                }
            }
            Rectangle {   // live activity
                Layout.fillWidth: true
                visible: !!tFlick.t.running && (tFlick.t.tail || []).length > 0
                implicitHeight: actTxt.implicitHeight + 12
                radius: Theme.radius - 2
                color: Theme.c.surface
                Text {
                    id: actTxt
                    x: 6; y: 6; width: parent.width - 12
                    text: (tFlick.t.tail || []).slice(-8).join("\n")
                    color: Theme.c.muted; font.family: Theme.mono; font.pixelSize: Theme.textXs
                    wrapMode: Text.NoWrap; elide: Text.ElideRight; textFormat: Text.PlainText
                }
            }
            RowLayout {   // reply: while it works, queue (after this run) or steer (now)
                Layout.fillWidth: true
                spacing: 6
                ObField {
                    id: replyField
                    icon: "󰍩"
                    placeholder: tFlick.t.running ? "It's working: queue a message, or steer it now" : "Reply to continue this thread"
                    accessibleName: "Reply"
                    input.onAccepted: tab.sendReply(tFlick.t.running ? "queue" : "send")
                }
                ObButton {
                    visible: !tFlick.t.running
                    kind: "primary"; icon: "󰒊"; text: "Send"
                    onClicked: tab.sendReply("send")
                }
                ObButton {
                    visible: !!tFlick.t.running
                    kind: "primary"; icon: "󰒊"; text: "Queue"
                    description: "Sent when the current run ends"
                    onClicked: tab.sendReply("queue")
                }
                ObButton {
                    visible: !!tFlick.t.running
                    icon: "󰜎"; text: "Steer now"
                    description: "Interrupt the current run and continue with this message"
                    onClicked: tab.sendReply("steer")
                }
            }
        }
    }
}
