import Quickshell
import Quickshell.Io
import QtQuick
import QtQuick.Layouts
import qs.controls
import qs.theme

// AI Hub > Threads: T3 Chat-inspired thread view with collapsible sidebar, centered
// readable conversation column (left for AI prose, right for user bubbles), rich
// Markdown & safe HTML rendering, and floating multiline composer.
// Talks only to `obuntu-ai threads ...` (docs/AI-THREADS-API.md).
RowLayout {
    id: tab
    required property var hub
    spacing: 0

    // ------------------------------------------------------------------ state
    property bool sidebarOpen: true
    property string searchQuery: ""
    property bool composerModelOpen: false
    property bool composerOptionsOpen: false
    property bool threadDetailsOpen: false
    property bool showSubThreadsPanel: false

    readonly property var starterPrompts: [
        { icon: "󰈙", title: "Explain this codebase", prompt: "Explain the structure of this project and where the main entry points live." },
        { icon: "󰃤", title: "Fix a failing test", prompt: "Run the test suite, diagnose any failing tests, and fix the root cause." },
        { icon: "󰦓", title: "Review my recent diff", prompt: "Review my uncommitted changes for bugs, edge cases, and clarity." },
        { icon: "󰜏", title: "Build an HTML summary", prompt: "Create a clean HTML status table summarizing recent commits and open TODOs." }
    ]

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
        return t.state === "running" ? Theme.c.accent : (t.state === "done" ? Theme.c.green : (t.state === "failed" ? Theme.c.red : Theme.c.muted));
    }
    function infoLine(t) {
        return [stateText(t), t.provider_label && t.provider ? t.provider_label : "", t.model || "", tokText(t, true)]
            .filter(x => x).join("  ·  ");
    }
    function sizeLabel(s) { return ({ off: "Best", auto: "Cheapest", local: "Local", small: "Small", medium: "Medium", large: "Large" })[s] || s; }
    function projectName(p) { return String(p || "").split("/").filter(x => x).pop() || String(p || ""); }
    function copyText(s) { if (s) Quickshell.execDetached(["wl-copy", "--", String(s)]); }

    function filteredThreads(list, q) {
        const needle = String(q || "").trim().toLowerCase();
        if (!needle) return list || [];
        return (list || []).filter(t => {
            const hay = [t.title, t.project, t.group, t.provider_label, t.model, tab.stateText(t)].join(" ").toLowerCase();
            return hay.indexOf(needle) >= 0;
        });
    }

    // The list: groups (yours, else the project folder) with sub-threads nested under their parent
    readonly property var rows: tab.buildRows(tab.filteredThreads(hub.threads, tab.searchQuery))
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
    readonly property var visibleEvents: (tab.cur.events || []).filter(
        e => e.kind !== "tool" && !(e.kind === "status" && !/^(Working in a sandbox|pinned|unpinned)/.test(e.text))
    ).slice(-60)

    readonly property string selectedProviderLabel: {
        if (hub.threadSel !== "" && !tab.importing) {
            const c = tab.cur;
            const base = c.provider_label || (c.provider ? hub.providerLabelFor(c.provider) : "Auto");
            return c.model ? (base + " · " + c.model) : base;
        }
        if (hub.newThreadProvider === "auto") {
            return "Auto" + (tab.newTier !== "off" ? (" · " + tab.sizeLabel(tab.newTier)) : "");
        }
        const pv = (hub.threadProviders || []).find(x => x.id === hub.newThreadProvider);
        return pv ? pv.label : hub.newThreadProvider;
    }

    // Auto-scroll conversation when switching threads or receiving new messages
    property int _lastEventSeq: -1
    property string _lastThreadId: ""
    Timer {
        id: scrollBottomTimer
        interval: 40
        onTriggered: {
            if (chatFlick.contentHeight > chatFlick.height) {
                chatFlick.contentY = chatFlick.contentHeight - chatFlick.height;
            }
        }
    }
    Connections {
        target: hub
        function onThreadDetailChanged() {
            const d = hub.threadDetail;
            if (!d) return;
            const seq = d.last_seq | 0;
            if (d.id !== tab._lastThreadId || seq > tab._lastEventSeq) {
                tab._lastThreadId = d.id;
                tab._lastEventSeq = seq;
                scrollBottomTimer.restart();
            }
        }
        function onThreadSelChanged() {
            tab.composerModelOpen = false;
            tab.composerOptionsOpen = false;
            tab.threadDetailsOpen = false;
            tab.showSubThreadsPanel = false;
            scrollBottomTimer.restart();
        }
    }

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
        const argv = p.provider === "openai" ? ["/usr/local/bin/obuntu-install-item", "codex-cli"] : ["obuntu-ai", "connect", p.provider];
        hub.runArgvInTerm("Set up " + p.label, argv);
    }

    // ------------------------------------------------------------------ new thread / reply / sub-thread
    property string newTier: "off"
    property bool newOrchestrate: false
    property string subTier: "auto"
    function startNew() {
        const p = String(composerInput.text || "").trim();
        if (!p) { hub.statusKind = "error"; hub.statusToast = "Type a message first."; return; }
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
        tab.composerModelOpen = false;
        tab.composerOptionsOpen = false;
        hub.threadAct(args, "Thread started", true);
    }
    function clearNew() { composerInput.text = ""; }
    function startSub() {
        const p = String(subPrompt.text || "").trim();
        if (!p) { hub.statusKind = "error"; hub.statusToast = "Describe the sub-task first."; return; }
        hub.threadAct(["delegate", hub.threadSel, "--prompt", p, "--tier", tab.subTier, "--json"], "Sub-thread started");
        subPrompt.text = "";
    }
    function sendReply(how) {
        const t = String(composerInput.text || "").trim();
        if (!t) return;
        hub.threadAct([how, hub.threadSel, "--prompt", t, "--json"],
                      how === "queue" ? "Queued: it is sent when the current run ends" : (how === "steer" ? "Steering" : "Sent"));
        composerInput.text = "";
    }
    function submitComposer() {
        if (hub.threadSel === "") {
            tab.startNew();
        } else {
            tab.sendReply(tab.cur.running ? "queue" : "send");
        }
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
        implicitWidth: chipTxt.implicitWidth + 20
        implicitHeight: Theme.chipH + 2
        radius: height / 2
        color: on ? Theme.alpha(tone, Theme.activeAlpha) : (chipMa.containsMouse ? Theme.c.surface : "transparent")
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
        border.color: on ? Theme.alpha(tone, 0.55) : Theme.c.border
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
        implicitHeight: 20
        radius: height / 2
        color: Theme.alpha(tone, 0.14)
        Text { id: tagTxt; anchors.centerIn: parent; text: parent.text; color: parent.tone; font.family: Theme.font; font.pixelSize: Theme.textXs; font.weight: Font.DemiBold }
    }

    component Heading: ColumnLayout {
        property string title: ""
        property string note: ""
        spacing: 2
        Layout.fillWidth: true
        Layout.topMargin: Theme.space1
        Text { text: parent.title; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.text; font.weight: Font.DemiBold }
        Text { visible: parent.note !== ""; Layout.fillWidth: true; wrapMode: Text.Wrap; text: parent.note; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm }
    }

    component StateDot: Rectangle {
        id: dot
        property var t: ({})
        property bool pulse: true
        width: 8; height: 8; radius: 4 // lint-ok: circle dot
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

    component IconPill: Rectangle {
        id: ip
        property string icon: ""
        property string label: ""
        property bool active: false
        property string accessibleName: ""
        signal clicked()
        implicitWidth: ipRow.implicitWidth + 16
        implicitHeight: 28
        radius: Theme.radiusMd
        color: ip.active ? Theme.alpha(Theme.c.accent, Theme.activeAlpha)
             : (ipMa.containsMouse ? Theme.alpha(Theme.c.fg, Theme.hoverAlpha) : "transparent")
        border.width: 1
        border.color: ip.active ? Theme.alpha(Theme.c.accent, 0.5) : Theme.c.border
        activeFocusOnTab: true
        Keys.onPressed: ev => { if (Theme.isActivate(ev)) { ip.clicked(); ev.accepted = true; } }
        Accessible.role: Accessible.Button
        Accessible.name: ip.accessibleName !== "" ? ip.accessibleName : ip.label
        Accessible.focusable: true
        Accessible.onPressAction: ip.clicked()
        FocusRing {}
        Row {
            id: ipRow
            anchors.centerIn: parent
            spacing: 5
            Text {
                visible: ip.icon !== ""
                text: ip.icon
                color: ip.active ? Theme.c.fg : Theme.c.muted
                font.family: Theme.mono
                font.pixelSize: Theme.textMd
                anchors.verticalCenter: parent.verticalCenter
            }
            Text {
                visible: ip.label !== ""
                text: ip.label
                color: ip.active ? Theme.c.fg : Theme.c.muted
                font.family: Theme.font
                font.pixelSize: Theme.textSm
                font.weight: Font.Medium
                anchors.verticalCenter: parent.verticalCenter
            }
        }
        MouseArea { id: ipMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: ip.clicked() }
    }

    // ------------------------------------------------------------------ collapsible left sidebar
    Rectangle {
        visible: tab.sidebarOpen
        Layout.preferredWidth: 264
        Layout.maximumWidth: 264
        Layout.minimumWidth: 224
        Layout.fillHeight: true
        color: Theme.alpha(Theme.c.surface, Theme.dark ? 0.52 : 0.72)
        radius: Theme.radius

        ColumnLayout {
            anchors.fill: parent
            anchors.margins: Theme.space2
            spacing: Theme.space2

            // Prominent + New chat + Import
            RowLayout {
                Layout.fillWidth: true
                spacing: 6
                ObButton {
                    Layout.fillWidth: true
                    kind: hub.threadSel === "" && !tab.importing ? "primary" : "secondary"
                    icon: "󰐕"
                    text: "New chat"
                    onClicked: {
                        tab.importing = false;
                        hub.threadSel = "";
                        hub.threadDetail = null;
                        composerInput.forceActiveFocus(Qt.TabFocusReason);
                    }
                }
                ObButton {
                    kind: tab.importing ? "primary" : "ghost"
                    icon: "󰋺"
                    text: "Import"
                    accessibleName: "Import threads from another AI tool"
                    description: "Claude Code, Codex, Gemini CLI, Grok or OpenCode: you choose what comes in"
                    onClicked: tab.openImport()
                }
            }

            // Instant search filter
            ObField {
                id: threadSearch
                icon: "󰍉"
                implicitHeight: 32
                fontSize: Theme.textSm
                placeholder: "Search threads…"
                accessibleName: "Search threads"
                onTextChanged: tab.searchQuery = text
            }

            // Grouped thread list
            Flickable {
                Layout.fillWidth: true
                Layout.fillHeight: true
                clip: true
                contentHeight: tList.implicitHeight + Theme.space2
                boundsBehavior: Flickable.StopAtBounds

                ColumnLayout {
                    id: tList
                    width: parent.width
                    spacing: 2

                    Text {
                        visible: (hub.threads || []).length === 0
                        Layout.fillWidth: true
                        Layout.margins: Theme.space2
                        wrapMode: Text.Wrap
                        text: "No threads yet. Start a new chat or import sessions from another AI tool."
                        color: Theme.c.muted
                        font.family: Theme.font
                        font.pixelSize: Theme.textSm
                    }

                    Text {
                        visible: (hub.threads || []).length > 0 && tab.rows.length === 0
                        Layout.fillWidth: true
                        Layout.margins: Theme.space2
                        wrapMode: Text.Wrap
                        text: "No threads match “" + tab.searchQuery + "”."
                        color: Theme.c.muted
                        font.family: Theme.font
                        font.pixelSize: Theme.textSm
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
                            implicitHeight: isGroup ? 24 : 44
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
                                anchors.left: parent.left; anchors.right: parent.right; anchors.bottom: parent.bottom
                                anchors.leftMargin: Theme.space1; anchors.bottomMargin: 2
                                text: modelData.icon + "  " + modelData.name + (modelData.running ? "  ·  " + modelData.running + " active" : "")
                                color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs; font.weight: Font.DemiBold
                                elide: Text.ElideMiddle
                            }

                            Rectangle {
                                visible: !row.isGroup
                                anchors.fill: parent
                                anchors.leftMargin: Math.min(3, modelData.depth || 0) * 12
                                radius: Theme.radiusMd
                                color: row.sel ? Theme.alpha(Theme.c.accent, Theme.selectedAlpha)
                                     : (trMa.containsMouse ? Theme.alpha(Theme.c.fg, Theme.hoverAlpha) : "transparent")
                                border.width: row.sel ? 1 : 0
                                border.color: Theme.alpha(Theme.c.accent, 0.35)
                                FocusRing { gap: -Theme.focusWidth; visible: row.activeFocus }

                                // Crisp active indicator bar
                                Rectangle {
                                    visible: row.sel
                                    width: 3
                                    height: parent.height - 14
                                    anchors.left: parent.left
                                    anchors.leftMargin: 2
                                    anchors.verticalCenter: parent.verticalCenter
                                    radius: 2
                                    color: Theme.c.accent
                                }

                                MouseArea {
                                    id: trMa
                                    anchors.fill: parent
                                    hoverEnabled: true
                                    cursorShape: Qt.PointingHandCursor
                                    onClicked: { tab.importing = false; hub.selectThread(row.t.id); }
                                }

                                RowLayout {
                                    anchors.fill: parent
                                    anchors.leftMargin: Theme.space2 + 2
                                    anchors.rightMargin: Theme.space2
                                    spacing: 7

                                    Text {
                                        visible: (modelData.depth || 0) > 0
                                        text: "󰘍"; color: Theme.c.muted; font.family: Theme.mono; font.pixelSize: Theme.textSm
                                        Accessible.ignored: true
                                    }
                                    StateDot { t: row.t; Layout.alignment: Qt.AlignVCenter }
                                    ColumnLayout {
                                        Layout.fillWidth: true
                                        Layout.minimumWidth: 0
                                        spacing: 1
                                        Text {
                                            Layout.fillWidth: true; elide: Text.ElideRight
                                            text: row.t.title || "Untitled"
                                            color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textMd
                                            font.weight: row.sel ? Font.DemiBold : Font.Medium
                                        }
                                        Text {
                                            Layout.fillWidth: true; elide: Text.ElideRight
                                            text: (row.t.needs_user ? "Needs you  ·  " : "") + tab.infoLine(row.t)
                                            color: row.t.needs_user ? Theme.yellowText : Theme.c.muted
                                            font.family: Theme.font; font.pixelSize: Theme.textXs
                                        }
                                    }

                                    // Subtle hover delete action (idle threads only), else timestamp
                                    Text {
                                        visible: !trMa.containsMouse || !!row.t.running
                                        text: hub.fmtAgo(row.t.updated_at)
                                        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs
                                        Accessible.ignored: true
                                    }
                                    Rectangle {
                                        visible: trMa.containsMouse && !row.t.running
                                        implicitWidth: 22; implicitHeight: 22; radius: Theme.radiusXs
                                        color: delMa.containsMouse ? Theme.alpha(Theme.c.red, 0.18) : "transparent"
                                        Text {
                                            anchors.centerIn: parent
                                            text: "󰆴"
                                            color: delMa.containsMouse ? Theme.redText : Theme.c.muted
                                            font.family: Theme.mono; font.pixelSize: Theme.textSm
                                        }
                                        MouseArea {
                                            id: delMa
                                            anchors.fill: parent
                                            hoverEnabled: true
                                            cursorShape: Qt.PointingHandCursor
                                            onClicked: {
                                                const id = row.t.id;
                                                if (hub.threadSel === id) hub.threadSel = "";
                                                hub.threadAct(["delete", id, "--json"], "Thread deleted");
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Sidebar footer
            Rectangle { Layout.fillWidth: true; height: 1; color: Theme.c.border }
            RowLayout {
                Layout.fillWidth: true
                spacing: 6
                TChip {
                    radio: false
                    text: "Archived"
                    on: hub.threadsShowArchived
                    onClicked: { hub.threadsShowArchived = !hub.threadsShowArchived; hub.refreshThreads(); }
                }
                Item { Layout.fillWidth: true }
                ObButton {
                    visible: hub.studioInstalled
                    kind: "ghost"; icon: "󰏌"; text: "Studio"
                    implicitHeight: Theme.chipH + 2
                    accessibleName: "Open in the Obuntu AI Studio app"
                    onClicked: Quickshell.execDetached(hub.threadSel ? ["obuntu-ai-studio", "--thread", hub.threadSel] : ["obuntu-ai-studio"])
                }
            }
        }
    }

    Item { visible: tab.sidebarOpen; Layout.preferredWidth: Theme.space3 }

    // ------------------------------------------------------------------ import view
    ColumnLayout {
        Layout.fillWidth: true
        Layout.fillHeight: true
        visible: tab.importing
        spacing: Theme.space2

        RowLayout {
            Layout.fillWidth: true
            spacing: Theme.space2
            IconPill {
                icon: tab.sidebarOpen ? "󰮳" : "󰍜"
                accessibleName: tab.sidebarOpen ? "Hide sidebar" : "Show sidebar"
                onClicked: tab.sidebarOpen = !tab.sidebarOpen
            }
            Heading {
                Layout.topMargin: 0
                title: "Import from another AI tool"
                note: "Pick what to bring in. Read-only: API keys and tokens are removed, and imported threads continue on any AI."
            }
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
                        radius: Theme.radiusMd
                        color: picked ? Theme.alpha(Theme.c.accent, Theme.selectedAlpha) : (iMa.containsMouse ? Theme.alpha(Theme.c.surface, 0.6) : "transparent")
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
                            anchors.leftMargin: Theme.space2 + 2; anchors.rightMargin: Theme.space2 + 2
                            spacing: Theme.space2 + 2
                            Rectangle {
                                width: 16; height: 16; radius: Theme.radiusXs
                                color: irow.picked ? Theme.c.accent : "transparent"
                                border.width: 1; border.color: irow.picked ? Theme.c.accent : Theme.c.border
                                Text { anchors.centerIn: parent; visible: irow.picked; text: "✓"; color: Theme.onAccent; font.pixelSize: Theme.textSm; font.weight: Font.Bold }
                                Accessible.ignored: true
                            }
                            ColumnLayout {
                                Layout.fillWidth: true
                                Layout.minimumWidth: 0
                                spacing: 1
                                Text { Layout.fillWidth: true; elide: Text.ElideRight; text: modelData.title || ""; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textMd; font.weight: Font.Medium }
                                Text {
                                    Layout.fillWidth: true; elide: Text.ElideMiddle
                                    text: [tab.projectName(modelData.project), hub.fmtAgo(modelData.updated) ? hub.fmtAgo(modelData.updated) + " ago" : "",
                                           (modelData.messages | 0) + " messages", modelData.model || ""].filter(x => x).join("  ·  ")
                                    color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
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

    // ------------------------------------------------------------------ main chat column (new chat + active thread)
    ColumnLayout {
        Layout.fillWidth: true
        Layout.fillHeight: true
        visible: !tab.importing
        spacing: Theme.space2

        // Top bar (compact T3 Chat header)
        RowLayout {
            Layout.fillWidth: true
            spacing: Theme.space2

            IconPill {
                icon: tab.sidebarOpen ? "󰮳" : "󰍜"
                accessibleName: tab.sidebarOpen ? "Hide sidebar" : "Show sidebar"
                onClicked: tab.sidebarOpen = !tab.sidebarOpen
            }

            // Active thread title + meta
            RowLayout {
                visible: hub.threadSel !== ""
                Layout.fillWidth: true
                spacing: Theme.space2

                ObButton {
                    visible: !!tab.curParent
                    kind: "ghost"; icon: "󰁍"; implicitHeight: 28
                    text: tab.curParent ? tab.curParent.title : ""
                    accessibleName: tab.curParent ? "Go to parent thread: " + tab.curParent.title : ""
                    onClicked: hub.selectThread(tab.curParent.id)
                }

                ColumnLayout {
                    Layout.fillWidth: true
                    Layout.minimumWidth: 0
                    spacing: 1
                    RowLayout {
                        Layout.fillWidth: true
                        spacing: 6
                        StateDot { t: tab.cur; Layout.alignment: Qt.AlignVCenter }
                        Text {
                            Layout.fillWidth: true
                            elide: Text.ElideRight
                            text: tab.cur.title || "Thread"
                            color: Theme.c.fg
                            font.family: Theme.font
                            font.pixelSize: Theme.textLg
                            font.weight: Font.DemiBold
                        }
                    }
                    Text {
                        Layout.fillWidth: true
                        elide: Text.ElideRight
                        text: [
                            tab.cur.provider_label || "",
                            tab.cur.model || "",
                            tab.cur.sandbox ? "sandbox" : "direct",
                            tab.cur.mode === "plan" ? "read-only" : "",
                            tab.cur.pinned ? "pinned" : "",
                            tab.tokText(tab.cur, false),
                            (tab.cur.children || []).length ? ((tab.cur.children || []).length + " sub-threads") : ""
                        ].filter(x => x).join("  ·  ")
                        color: Theme.c.muted
                        font.family: Theme.font
                        font.pixelSize: Theme.textXs
                    }
                }

                TTag { text: tab.stateText(tab.cur); tone: tab.dotColor(tab.cur) }

                ObButton {
                    visible: !!tab.cur.running
                    kind: "danger"; icon: "󰓛"; text: "Stop"; implicitHeight: 28
                    onClicked: hub.threadAct(["stop", hub.threadSel, "--json"], "Stopped")
                }
                IconPill {
                    icon: "󰉋"
                    label: "Folder"
                    accessibleName: "Open project folder"
                    onClicked: Quickshell.execDetached(["xdg-open", tab.cur.sandbox_path || tab.cur.project || ""])
                }
                IconPill {
                    icon: "󰘍"
                    label: tab.curKids.length ? ("Sub (" + tab.curKids.length + ")") : "Sub"
                    active: tab.showSubThreadsPanel
                    accessibleName: "Sub-threads"
                    onClicked: tab.showSubThreadsPanel = !tab.showSubThreadsPanel
                }
                IconPill {
                    icon: tab.threadDetailsOpen ? "󰅀" : "󰇘"
                    label: "Actions"
                    active: tab.threadDetailsOpen
                    accessibleName: "Thread actions and settings"
                    onClicked: tab.threadDetailsOpen = !tab.threadDetailsOpen
                }
            }

            // New chat header spacer
            Item { visible: hub.threadSel === ""; Layout.fillWidth: true }
            TTag {
                visible: hub.threadSel === ""
                text: hub.newThreadSandbox ? "Sandbox" : "Direct"
                tone: hub.newThreadSandbox ? Theme.c.green : Theme.c.yellow
            }
        }

        // Collapsible thread actions drawer (keeps chat clean while preserving every action)
        Rectangle {
            visible: hub.threadSel !== "" && tab.threadDetailsOpen
            Layout.fillWidth: true
            implicitHeight: detailsCol.implicitHeight + Theme.space3 * 2
            radius: Theme.radius
            color: Theme.c.surface
            border.width: 1
            border.color: Theme.c.border

            ColumnLayout {
                id: detailsCol
                anchors.left: parent.left; anchors.right: parent.right; anchors.top: parent.top
                anchors.margins: Theme.space3
                spacing: Theme.space2

                Flow {
                    Layout.fillWidth: true
                    spacing: 6
                    ObButton {
                        visible: !!tab.cur.running || tab.cur.status === "waiting" || tab.curKids.some(k => k.running)
                        kind: "ghost"; icon: "󰜺"; text: "Cancel all"; implicitHeight: 28
                        description: "Stop this thread and every sub-thread it started"
                        onClicked: hub.threadAct(["cancel", hub.threadSel, "--json"], "Cancelled")
                    }
                    ObButton {
                        implicitHeight: 28; icon: "󰑓"; text: "Switch AI"
                        description: "Move this thread to the next best AI, keeping its context"
                        onClicked: hub.threadAct(["switch", hub.threadSel, "--json"], "Switching to the next best AI")
                    }
                    ObButton {
                        implicitHeight: 28; icon: "󰐃"; text: tab.cur.pinned ? "Unpin" : "Pin"
                        description: tab.cur.pinned ? "Let Obuntu move it when quota runs low" : "Keep it on the current AI and account"
                        enabled_: !!tab.cur.pinned || !!tab.cur.provider
                        onClicked: hub.threadAct(tab.cur.pinned ? ["pin", hub.threadSel, "--unpin"] : ["pin", hub.threadSel, "--json"], tab.cur.pinned ? "Unpinned" : "Pinned")
                    }
                    ObButton {
                        visible: !tab.cur.running && (tab.cur.state === "failed" || tab.cur.status === "stopped" || tab.cur.state === "done") && !tab.cur.imported
                        implicitHeight: 28; icon: "󰁝"; text: "Retry bigger"
                        description: "Run it again on a larger model size"
                        onClicked: hub.threadAct(["retry", hub.threadSel, "--json"], "Retrying on a larger model")
                    }
                    ObButton {
                        visible: !tab.cur.running && tab.cur.status !== "waiting" && !tab.cur.archived
                        kind: "ghost"; implicitHeight: 28; icon: "󰄬"; text: "Settle"
                        description: "Archive this thread and its sub-threads and free their sandboxes"
                        onClicked: hub.threadAct(["settle", hub.threadSel, "--json"], "Settled and archived")
                    }
                    ObButton {
                        visible: !!tab.cur.archived
                        kind: "ghost"; implicitHeight: 28; icon: "󰁯"; text: "Unarchive"
                        onClicked: hub.threadAct(["unarchive", hub.threadSel, "--json"], "Back in the list")
                    }
                    ObButton {
                        visible: !tab.cur.running; kind: "danger"; implicitHeight: 28; icon: "󰆴"; text: "Delete"
                        description: "Delete the thread, its sub-threads and sandboxes (your folder is not touched)"
                        onClicked: { hub.threadAct(["delete", hub.threadSel, "--json"], "Thread deleted"); hub.threadSel = ""; }
                    }
                }

                RowLayout {
                    Layout.fillWidth: true
                    spacing: 6
                    ObField {
                        id: groupField
                        icon: "󰓩"
                        implicitHeight: 28
                        fontSize: Theme.textSm
                        placeholder: tab.cur.group ? "Group: " + tab.cur.group : "Put thread in a group…"
                        accessibleName: "Group name"
                        input.onAccepted: { hub.threadAct(["group", hub.threadSel, groupField.text.trim()], groupField.text.trim() ? "Added to the group" : "Removed from its group"); groupField.text = ""; }
                    }
                    ObButton {
                        implicitHeight: 28; kind: "secondary"; text: tab.cur.group && !groupField.text.trim() ? "Ungroup" : "Set group"
                        onClicked: { hub.threadAct(["group", hub.threadSel, groupField.text.trim()], groupField.text.trim() ? "Added to the group" : "Removed from its group"); groupField.text = ""; }
                    }
                }

                Flow {
                    Layout.fillWidth: true
                    spacing: 6
                    visible: (hub.threadProviders || []).some(p => p.ready && p.id !== tab.cur.key)
                    Text { text: "Move to:"; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; height: 26; verticalAlignment: Text.AlignVCenter }
                    Repeater {
                        model: (hub.threadProviders || []).filter(p => p.ready && p.id !== tab.cur.key)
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
            }
        }

        // Collapsible sub-threads drawer
        Rectangle {
            visible: hub.threadSel !== "" && tab.showSubThreadsPanel
            Layout.fillWidth: true
            implicitHeight: subCol.implicitHeight + Theme.space3 * 2
            radius: Theme.radius
            color: Theme.c.surface
            border.width: 1
            border.color: Theme.c.border

            ColumnLayout {
                id: subCol
                anchors.left: parent.left; anchors.right: parent.right; anchors.top: parent.top
                anchors.margins: Theme.space3
                spacing: 6

                Heading {
                    Layout.topMargin: 0
                    title: "Sub-threads"
                    note: tab.curKids.length ? "Reports come back into this conversation. Click any sub-thread to open it."
                                             : "Delegate a self-contained sub-task to another AI."
                }
                Repeater {
                    model: tab.curKids
                    delegate: Rectangle {
                        id: krow
                        required property var modelData
                        readonly property bool _hubRow: true
                        Layout.fillWidth: true
                        implicitHeight: 36
                        radius: Theme.radiusMd
                        color: kMa.containsMouse ? Theme.alpha(Theme.c.fg, Theme.hoverAlpha) : Theme.alpha(Theme.c.bg, 0.45)
                        activeFocusOnTab: true
                        Keys.onPressed: ev => hub.rowKeys(krow, ev, () => hub.selectThread(krow.modelData.id))
                        Accessible.role: Accessible.ListItem
                        Accessible.name: "Sub-thread " + (modelData.title || "") + ", " + tab.stateText(modelData)
                        Accessible.focusable: true
                        Accessible.onPressAction: hub.selectThread(krow.modelData.id)
                        FocusRing { gap: -Theme.focusWidth }
                        MouseArea { id: kMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: hub.selectThread(krow.modelData.id) }
                        RowLayout {
                            anchors.fill: parent
                            anchors.leftMargin: Theme.space2; anchors.rightMargin: Theme.space2
                            spacing: Theme.space2
                            StateDot { t: krow.modelData; Layout.alignment: Qt.AlignVCenter }
                            Text { Layout.fillWidth: true; elide: Text.ElideRight; text: krow.modelData.title || ""; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textMd }
                            Text { text: tab.infoLine(krow.modelData); color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs; elide: Text.ElideRight; Layout.maximumWidth: 240 }
                        }
                    }
                }
                RowLayout {
                    Layout.fillWidth: true
                    spacing: 6
                    ObField {
                        id: subPrompt
                        icon: "󰘍"
                        implicitHeight: 32
                        fontSize: Theme.textSm
                        placeholder: "Delegate a sub-task, e.g. update the changelog…"
                        accessibleName: "Sub-task for a new sub-thread"
                        input.onAccepted: tab.startSub()
                    }
                    ObButton { kind: "primary"; icon: "󰐊"; text: "Delegate"; implicitHeight: 32; onClicked: tab.startSub() }
                }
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
            }
        }

        // Scrollable center conversation canvas (new chat welcome OR active chat messages)
        Flickable {
            id: chatFlick
            Layout.fillWidth: true
            Layout.fillHeight: true
            clip: true
            contentHeight: (hub.threadSel === "" ? emptyWrap.implicitHeight : chatCol.implicitHeight) + Theme.space5
            boundsBehavior: Flickable.StopAtBounds

            // ---- Empty new chat screen (T3 Chat style) ----
            Item {
                id: emptyWrap
                visible: hub.threadSel === ""
                width: Math.min(chatFlick.width - Theme.space4, 780)
                anchors.horizontalCenter: parent.horizontalCenter
                implicitHeight: Math.max(chatFlick.height - Theme.space4, emptyCol.implicitHeight + Theme.space5)

                ColumnLayout {
                    id: emptyCol
                    width: parent.width
                    anchors.verticalCenter: parent.verticalCenter
                    spacing: Theme.space4

                    ColumnLayout {
                        Layout.alignment: Qt.AlignHCenter
                        spacing: 6
                        Rectangle {
                            Layout.alignment: Qt.AlignHCenter
                            width: 44; height: 44; radius: Theme.radiusLg
                            color: Theme.alpha(Theme.c.accent, Theme.selectedAlpha)
                            border.width: 1; border.color: Theme.alpha(Theme.c.accent, 0.35)
                            Text {
                                anchors.centerIn: parent
                                text: "✦"
                                color: Theme.c.accent
                                font.family: Theme.mono
                                font.pixelSize: Theme.textXl
                            }
                        }
                        Text {
                            Layout.alignment: Qt.AlignHCenter
                            text: "How can I help you today?"
                            color: Theme.c.fg
                            font.family: Theme.font
                            font.pixelSize: Theme.textXl
                            font.weight: Font.DemiBold
                        }
                        Text {
                            Layout.alignment: Qt.AlignHCenter
                            Layout.maximumWidth: 520
                            horizontalAlignment: Text.AlignHCenter
                            wrapMode: Text.Wrap
                            text: "Obuntu picks the best ready AI, renders Markdown & HTML cleanly, and isolates code changes in a sandbox."
                            color: Theme.c.muted
                            font.family: Theme.font
                            font.pixelSize: Theme.textMd
                        }
                    }

                    // Starter prompt chips (2x2 responsive grid)
                    GridLayout {
                        Layout.fillWidth: true
                        Layout.maximumWidth: 660
                        Layout.alignment: Qt.AlignHCenter
                        columns: chatFlick.width > 560 ? 2 : 1
                        columnSpacing: Theme.space2
                        rowSpacing: Theme.space2

                        Repeater {
                            model: tab.starterPrompts
                            delegate: Rectangle {
                                id: spCard
                                required property var modelData
                                Layout.fillWidth: true
                                implicitHeight: spRow.implicitHeight + Theme.space3 * 2
                                radius: Theme.radius
                                color: spMa.containsMouse ? Theme.alpha(Theme.c.accent, Theme.hoverAlpha) : Theme.c.surface
                                border.width: 1
                                border.color: spMa.containsMouse ? Theme.alpha(Theme.c.accent, 0.45) : Theme.c.border
                                activeFocusOnTab: true
                                Keys.onPressed: ev => {
                                    if (Theme.isActivate(ev)) {
                                        composerInput.text = spCard.modelData.prompt;
                                        composerInput.forceActiveFocus(Qt.TabFocusReason);
                                        ev.accepted = true;
                                    }
                                }
                                Accessible.role: Accessible.Button
                                Accessible.name: spCard.modelData.title
                                Accessible.focusable: true
                                FocusRing {}

                                RowLayout {
                                    id: spRow
                                    anchors.left: parent.left; anchors.right: parent.right; anchors.verticalCenter: parent.verticalCenter
                                    anchors.leftMargin: Theme.space3; anchors.rightMargin: Theme.space3
                                    spacing: Theme.space2
                                    Text {
                                        text: spCard.modelData.icon
                                        color: Theme.c.accent
                                        font.family: Theme.mono
                                        font.pixelSize: Theme.textLg
                                    }
                                    ColumnLayout {
                                        Layout.fillWidth: true
                                        spacing: 2
                                        Text {
                                            Layout.fillWidth: true; elide: Text.ElideRight
                                            text: spCard.modelData.title
                                            color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textMd; font.weight: Font.DemiBold
                                        }
                                        Text {
                                            Layout.fillWidth: true; elide: Text.ElideRight
                                            text: spCard.modelData.prompt
                                            color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs
                                        }
                                    }
                                }
                                MouseArea {
                                    id: spMa
                                    anchors.fill: parent
                                    hoverEnabled: true
                                    cursorShape: Qt.PointingHandCursor
                                    onClicked: {
                                        composerInput.text = spCard.modelData.prompt;
                                        composerInput.forceActiveFocus(Qt.TabFocusReason);
                                    }
                                }
                            }
                        }
                    }

                    // Warnings / install missing tools
                    Text {
                        visible: (hub.threadProviders || []).length > 0 && (hub.threadProviders || []).filter(p => p.ready).length === 0
                        Layout.alignment: Qt.AlignHCenter
                        Layout.maximumWidth: 560
                        horizontalAlignment: Text.AlignHCenter
                        wrapMode: Text.Wrap
                        text: "No AI tool is ready yet. Sign in on the Providers tab or install one below."
                        color: Theme.yellowText; font.family: Theme.font; font.pixelSize: Theme.textSm
                    }

                    Flow {
                        visible: tab.missingTools.length > 0
                        Layout.alignment: Qt.AlignHCenter
                        Layout.maximumWidth: 660
                        spacing: 6
                        Text { text: "Install:"; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; height: 28; verticalAlignment: Text.AlignVCenter }
                        Repeater {
                            model: tab.missingTools
                            delegate: ObButton {
                                required property var modelData
                                kind: "ghost"; icon: "󰇚"; implicitHeight: 28
                                text: "Install " + modelData.label
                                onClicked: tab.installTool(modelData)
                            }
                        }
                    }
                }
            }

            // ---- Active thread conversation (centered max-width ~800px column) ----
            ColumnLayout {
                id: chatCol
                visible: hub.threadSel !== ""
                width: Math.min(chatFlick.width - Theme.space4, 800)
                anchors.horizontalCenter: parent.horizontalCenter
                y: Theme.space2
                spacing: Theme.space3

                // Needs-you banner
                Rectangle {
                    Layout.fillWidth: true
                    visible: !!tab.cur.needs_user
                    implicitHeight: nyTxt.implicitHeight + Theme.space3
                    radius: Theme.radiusMd
                    color: Theme.alpha(Theme.c.yellow, 0.12)
                    border.width: 1; border.color: Theme.alpha(Theme.c.yellow, 0.5)
                    Accessible.role: Accessible.AlertMessage
                    Accessible.name: "Needs you: " + (tab.cur.needs_user || "")
                    Text {
                        id: nyTxt
                        anchors.fill: parent; anchors.margins: Theme.space2
                        wrapMode: Text.Wrap
                        text: "Needs you: " + (tab.cur.needs_user || "")
                        color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textSm; font.weight: Font.Medium
                    }
                }

                // Reason / Imported subtle banners
                Text {
                    Layout.fillWidth: true; wrapMode: Text.Wrap
                    visible: !!tab.cur.reason && !tab.cur.needs_user
                    horizontalAlignment: Text.AlignHCenter
                    text: tab.cur.reason || ""
                    color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                }
                Text {
                    Layout.fillWidth: true; wrapMode: Text.Wrap
                    visible: !!tab.cur.imported
                    horizontalAlignment: Text.AlignHCenter
                    text: "Imported from " + ((tab.cur.imported || {}).label || "another AI tool") + " (" + ((tab.cur.imported || {}).messages | 0) + " messages"
                          + (((tab.cur.imported || {}).redacted | 0) ? ", " + (tab.cur.imported || {}).redacted + " secrets removed" : "") + "). Reply to continue on any AI."
                    color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                }

                // Changes in sandbox card
                Rectangle {
                    Layout.fillWidth: true
                    visible: !!hub.threadDiff && (hub.threadDiff.files || []).length > 0 && !tab.cur.running
                    implicitHeight: diffCol.implicitHeight + Theme.space3 * 2
                    radius: Theme.radius
                    color: Theme.c.surface
                    border.width: 1; border.color: Theme.c.border
                    ColumnLayout {
                        id: diffCol
                        anchors.left: parent.left; anchors.right: parent.right; anchors.top: parent.top
                        anchors.margins: Theme.space3
                        spacing: 6
                        Heading {
                            Layout.topMargin: 0
                            title: "Sandbox changes (" + ((hub.threadDiff && hub.threadDiff.files) ? hub.threadDiff.files.length : 0) + " files)"
                            note: "Your folder stays untouched until you press Apply."
                        }
                        Repeater {
                            model: hub.threadDiff ? (hub.threadDiff.files || []).slice(0, 20) : []
                            delegate: Text {
                                required property var modelData
                                Layout.fillWidth: true; elide: Text.ElideMiddle
                                text: modelData.status.charAt(0).toUpperCase() + "  " + modelData.path
                                      + (modelData.add != null ? "   +" + modelData.add + " −" + modelData.del : "")
                                color: Theme.c.fg; font.family: Theme.mono; font.pixelSize: Theme.textSm
                            }
                        }
                        Rectangle {
                            Layout.fillWidth: true
                            implicitHeight: Math.min(200, patchTxt.implicitHeight + Theme.space3)
                            radius: Theme.radiusSm
                            color: Theme.c.bg
                            border.width: 1; border.color: Theme.c.border
                            clip: true
                            Text {
                                id: patchTxt
                                x: Theme.space2; y: Theme.space1 + 2; width: parent.width - Theme.space3
                                text: hub.threadDiff ? (hub.threadDiff.files || []).map(f => f.patch).join("").split("\n").slice(0, 50).join("\n") : ""
                                color: Theme.c.fg; font.family: Theme.mono; font.pixelSize: Theme.textXs
                                wrapMode: Text.NoWrap; elide: Text.ElideRight; textFormat: Text.PlainText
                                Accessible.ignored: true
                            }
                        }
                        RowLayout {
                            spacing: 6
                            ObButton { kind: "primary"; icon: "󰄬"; text: "Apply to my folder"; implicitHeight: 28; onClicked: hub.threadAct(["apply", hub.threadSel, "--json"], "Applied") }
                            ObButton { icon: "󰜺"; text: "Discard"; implicitHeight: 28; onClicked: hub.threadAct(["discard", hub.threadSel, "--json"], "Changes discarded") }
                            ObButton { kind: "ghost"; icon: "󰉋"; text: "Open sandbox"; implicitHeight: 28; onClicked: Quickshell.execDetached(["xdg-open", (hub.threadDiff && hub.threadDiff.path) || tab.cur.sandbox_path || ""]) }
                        }
                    }
                }

                // Conversation messages: RIGHT for You (compact tinted bubble), LEFT for AI (clean readable prose)
                Repeater {
                    model: tab.visibleEvents
                    delegate: Item {
                        id: msgWrap
                        required property var modelData
                        readonly property string kind: modelData.kind || ""
                        readonly property bool isUser: kind === "user"
                        readonly property bool isAssistant: kind === "assistant"
                        readonly property bool isChild: kind === "child"
                        property bool copied: false
                        Layout.fillWidth: true
                        implicitHeight: isUser ? userRow.implicitHeight
                                      : (isAssistant ? aiCol.implicitHeight
                                      : (isChild ? childCard.implicitHeight : sysRow.implicitHeight))

                        Timer { id: msgCopyReset; interval: 1600; onTriggered: msgWrap.copied = false }

                        // 1) USER MESSAGE: Right-aligned compact tinted bubble (max ~72% width)
                        RowLayout {
                            id: userRow
                            visible: msgWrap.isUser
                            width: parent.width
                            spacing: 0

                            Item { Layout.fillWidth: true }

                            ColumnLayout {
                                Layout.maximumWidth: Math.min(chatCol.width * 0.72, 560)
                                spacing: 3

                                RowLayout {
                                    Layout.alignment: Qt.AlignRight
                                    spacing: 6
                                    Text {
                                        visible: msgWrap.copied
                                        text: "Copied"
                                        color: Theme.greenText; font.family: Theme.font; font.pixelSize: Theme.textXs
                                    }
                                    Text {
                                        text: (msgWrap.modelData.data && msgWrap.modelData.data.queued) ? "You · queued" : "You"
                                        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs; font.weight: Font.Medium
                                    }
                                }

                                Rectangle {
                                    id: userBubble
                                    Layout.alignment: Qt.AlignRight
                                    Layout.maximumWidth: Math.min(chatCol.width * 0.72, 560)
                                    implicitWidth: Math.min(Math.max(userRich.implicitWidth, 48) + Theme.space3 * 2, Math.min(chatCol.width * 0.72, 560))
                                    implicitHeight: userRich.implicitHeight + Theme.space2 * 2 + 4
                                    radius: Theme.radiusLg
                                    color: Theme.alpha(Theme.c.accent, Theme.dark ? 0.20 : 0.13)
                                    border.width: 1
                                    border.color: Theme.alpha(Theme.c.accent, Theme.dark ? 0.36 : 0.28)

                                    RichMessage {
                                        id: userRich
                                        anchors.left: parent.left
                                        anchors.right: parent.right
                                        anchors.verticalCenter: parent.verticalCenter
                                        anchors.leftMargin: Theme.space3
                                        anchors.rightMargin: Theme.space3
                                        text: msgWrap.modelData.text || ""
                                        textColor: Theme.c.fg
                                        textSize: Theme.text
                                        compact: true
                                    }
                                }
                            }
                        }

                        // 2) AI ASSISTANT MESSAGE: Left-aligned clean T3 Chat prose layout (no boxy frame)
                        ColumnLayout {
                            id: aiCol
                            visible: msgWrap.isAssistant
                            width: parent.width
                            spacing: 6

                            RowLayout {
                                Layout.fillWidth: true
                                spacing: Theme.space2

                                Rectangle {
                                    width: 22; height: 22; radius: Theme.radiusSm
                                    color: Theme.alpha(Theme.c.accent, Theme.selectedAlpha)
                                    border.width: 1; border.color: Theme.alpha(Theme.c.accent, 0.35)
                                    Text {
                                        anchors.centerIn: parent
                                        text: hub.provGlyph((msgWrap.modelData.data && msgWrap.modelData.data.key) || tab.cur.provider || "")
                                        color: Theme.c.fg
                                        font.family: Theme.mono
                                        font.pixelSize: Theme.textSm
                                        font.weight: Font.DemiBold
                                    }
                                    Accessible.ignored: true
                                }

                                Text {
                                    text: (msgWrap.modelData.data && msgWrap.modelData.data.key)
                                          ? hub.providerLabelFor(msgWrap.modelData.data.key)
                                          : (tab.cur.provider_label || "AI")
                                    color: Theme.c.fg
                                    font.family: Theme.font
                                    font.pixelSize: Theme.textSm
                                    font.weight: Font.DemiBold
                                }

                                TTag {
                                    visible: !!(msgWrap.modelData.data && msgWrap.modelData.data.model)
                                    text: (msgWrap.modelData.data && msgWrap.modelData.data.model) || ""
                                    tone: Theme.c.muted
                                }

                                Item { Layout.fillWidth: true }

                                Rectangle {
                                    implicitWidth: cpRow.implicitWidth + 12
                                    implicitHeight: 22
                                    radius: Theme.radiusXs
                                    color: cpMa.containsMouse ? Theme.alpha(Theme.c.fg, Theme.hoverAlpha) : "transparent"
                                    activeFocusOnTab: true
                                    Keys.onPressed: ev => {
                                        if (Theme.isActivate(ev)) {
                                            tab.copyText(msgWrap.modelData.text || "");
                                            msgWrap.copied = true; msgCopyReset.restart();
                                            ev.accepted = true;
                                        }
                                    }
                                    Accessible.role: Accessible.Button
                                    Accessible.name: "Copy AI response"
                                    Accessible.focusable: true
                                    FocusRing {}
                                    Row {
                                        id: cpRow
                                        anchors.centerIn: parent
                                        spacing: Theme.space1
                                        Text {
                                            text: msgWrap.copied ? "󰄬" : "󰆏"
                                            color: msgWrap.copied ? Theme.greenText : Theme.c.muted
                                            font.family: Theme.mono; font.pixelSize: Theme.textXs
                                        }
                                        Text {
                                            text: msgWrap.copied ? "Copied" : "Copy"
                                            color: msgWrap.copied ? Theme.greenText : Theme.c.muted
                                            font.family: Theme.font; font.pixelSize: Theme.textXs
                                        }
                                    }
                                    MouseArea {
                                        id: cpMa
                                        anchors.fill: parent
                                        hoverEnabled: true
                                        cursorShape: Qt.PointingHandCursor
                                        onClicked: {
                                            tab.copyText(msgWrap.modelData.text || "");
                                            msgWrap.copied = true;
                                            msgCopyReset.restart();
                                        }
                                    }
                                }
                            }

                            RichMessage {
                                Layout.fillWidth: true
                                Layout.leftMargin: 30
                                text: msgWrap.modelData.text || ""
                                textColor: Theme.c.fg
                                textSize: Theme.text
                            }
                        }

                        // 3) SUB-THREAD REPORT: Left-aligned subtle accent card
                        Rectangle {
                            id: childCard
                            visible: msgWrap.isChild
                            width: parent.width
                            implicitHeight: childCol.implicitHeight + Theme.space3 * 2
                            radius: Theme.radius
                            color: Theme.alpha(Theme.c.accent, 0.08)
                            border.width: 1; border.color: Theme.alpha(Theme.c.accent, 0.35)

                            ColumnLayout {
                                id: childCol
                                anchors.left: parent.left; anchors.right: parent.right; anchors.top: parent.top
                                anchors.margins: Theme.space3
                                spacing: 6
                                RowLayout {
                                    spacing: 6
                                    Text { text: "󰘍"; color: Theme.c.accent; font.family: Theme.mono; font.pixelSize: Theme.textSm }
                                    Text { text: "Sub-thread report"; color: Theme.c.accent; font.family: Theme.font; font.pixelSize: Theme.textSm; font.weight: Font.DemiBold }
                                }
                                RichMessage {
                                    Layout.fillWidth: true
                                    text: msgWrap.modelData.text || ""
                                    textColor: Theme.c.fg
                                    textSize: Theme.textMd
                                }
                            }
                        }

                        // 4) SYSTEM / STATUS / ERROR / NEEDS_USER
                        RowLayout {
                            id: sysRow
                            visible: !msgWrap.isUser && !msgWrap.isAssistant && !msgWrap.isChild
                            width: parent.width
                            Item { Layout.fillWidth: true }
                            Rectangle {
                                Layout.maximumWidth: chatCol.width * 0.9
                                implicitWidth: sysTxt.implicitWidth + Theme.space3 * 2
                                implicitHeight: sysTxt.implicitHeight + Theme.space2
                                radius: Theme.radiusMd
                                color: msgWrap.kind === "error" ? Theme.alpha(Theme.c.red, 0.12)
                                     : (msgWrap.kind === "needs_user" ? Theme.alpha(Theme.c.yellow, 0.12) : Theme.alpha(Theme.c.surface, 0.7))
                                border.width: 1
                                border.color: msgWrap.kind === "error" ? Theme.alpha(Theme.c.red, 0.45)
                                            : (msgWrap.kind === "needs_user" ? Theme.alpha(Theme.c.yellow, 0.45) : Theme.c.border)
                                Text {
                                    id: sysTxt
                                    anchors.centerIn: parent
                                    width: Math.min(implicitWidth, chatCol.width * 0.85)
                                    wrapMode: Text.Wrap
                                    horizontalAlignment: Text.AlignHCenter
                                    textFormat: Text.PlainText
                                    text: msgWrap.modelData.text || ""
                                    color: msgWrap.kind === "error" ? Theme.redText
                                         : (msgWrap.kind === "needs_user" ? Theme.yellowText : Theme.c.muted)
                                    font.family: Theme.font
                                    font.pixelSize: Theme.textSm
                                }
                            }
                            Item { Layout.fillWidth: true }
                        }
                    }
                }

                // Live activity tail (left-aligned)
                Rectangle {
                    Layout.fillWidth: true
                    visible: !!tab.cur.running
                    implicitHeight: liveCol.implicitHeight + Theme.space3
                    radius: Theme.radiusMd
                    color: Theme.alpha(Theme.c.surface, 0.75)
                    border.width: 1; border.color: Theme.c.border
                    ColumnLayout {
                        id: liveCol
                        anchors.left: parent.left; anchors.right: parent.right; anchors.verticalCenter: parent.verticalCenter
                        anchors.leftMargin: Theme.space3; anchors.rightMargin: Theme.space3
                        spacing: Theme.space1
                        RowLayout {
                            spacing: 6
                            StateDot { t: tab.cur }
                            Text {
                                text: "Working…"
                                color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; font.weight: Font.Medium
                            }
                        }
                        Text {
                            visible: (tab.cur.tail || []).length > 0
                            Layout.fillWidth: true
                            text: (tab.cur.tail || []).slice(-6).join("\n")
                            color: Theme.c.muted; font.family: Theme.mono; font.pixelSize: Theme.textXs
                            wrapMode: Text.NoWrap; elide: Text.ElideRight; textFormat: Text.PlainText
                        }
                    }
                }
            }
        }

        // ---- Centered bottom floating-style composer card (shared for New Chat & Active Thread) ----
        Item {
            Layout.fillWidth: true
            implicitHeight: composerWrap.implicitHeight + Theme.space1

            ColumnLayout {
                id: composerWrap
                width: Math.min(parent.width - Theme.space2, 800)
                anchors.horizontalCenter: parent.horizontalCenter
                spacing: 6

                // Inline provider/model picker drawer (above composer)
                Rectangle {
                    visible: tab.composerModelOpen
                    Layout.fillWidth: true
                    implicitHeight: modelPickerCol.implicitHeight + Theme.space3 * 2
                    radius: Theme.radius
                    color: Theme.c.surface
                    border.width: 1; border.color: Theme.c.border

                    ColumnLayout {
                        id: modelPickerCol
                        anchors.left: parent.left; anchors.right: parent.right; anchors.top: parent.top
                        anchors.margins: Theme.space3
                        spacing: Theme.space2

                        RowLayout {
                            Layout.fillWidth: true
                            Text {
                                text: hub.threadSel === "" ? "Choose AI & model size" : "Switch thread AI"
                                color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textSm; font.weight: Font.DemiBold
                            }
                            Item { Layout.fillWidth: true }
                            ObButton { kind: "ghost"; text: "Done"; implicitHeight: 24; onClicked: tab.composerModelOpen = false }
                        }

                        Flow {
                            Layout.fillWidth: true
                            spacing: 6
                            TChip {
                                visible: hub.threadSel === ""
                                text: "Auto (recommended)"
                                on: hub.newThreadProvider === "auto"
                                onClicked: hub.newThreadProvider = "auto"
                            }
                            Repeater {
                                model: (hub.threadProviders || []).filter(p => p.ready)
                                delegate: TChip {
                                    required property var modelData
                                    radio: hub.threadSel === ""
                                    text: modelData.label + (modelData.limited ? " · limited" : (modelData.remaining_pct != null ? " · " + Math.round(modelData.remaining_pct) + "%" : ""))
                                    on: hub.threadSel === "" ? (hub.newThreadProvider === modelData.id) : (tab.cur.key === modelData.id)
                                    onClicked: {
                                        if (hub.threadSel === "") {
                                            hub.newThreadProvider = modelData.id;
                                        } else {
                                            const a = ["switch", hub.threadSel, "--provider", modelData.provider, "--json"];
                                            hub.threadAct(modelData.account ? a.concat(["--account", modelData.account]) : a, "Moving to " + modelData.label);
                                            tab.composerModelOpen = false;
                                        }
                                    }
                                }
                            }
                        }

                        TChip {
                            visible: hub.threadSel === "" && hub.newThreadProvider !== "auto"
                            radio: false
                            text: (hub.newThreadPin ? "󰐃 " : "") + "Pin to this AI (no automatic switching)"
                            on: hub.newThreadPin
                            onClicked: hub.newThreadPin = !hub.newThreadPin
                        }

                        Flow {
                            visible: hub.threadSel === "" && hub.newThreadProvider === "auto"
                            Layout.fillWidth: true
                            spacing: 6
                            Text { text: "Size:"; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; height: 26; verticalAlignment: Text.AlignVCenter }
                            TChip { text: "Best available"; on: tab.newTier === "off"; onClicked: tab.newTier = "off" }
                            TChip { text: "Cheapest capable"; on: tab.newTier === "auto"; onClicked: tab.newTier = "auto" }
                            TChip { text: "Small"; on: tab.newTier === "small"; onClicked: tab.newTier = "small" }
                            TChip { text: "Large"; on: tab.newTier === "large"; onClicked: tab.newTier = "large" }
                        }
                    }
                }

                // Inline workspace / options drawer (new chat)
                Rectangle {
                    visible: hub.threadSel === "" && tab.composerOptionsOpen
                    Layout.fillWidth: true
                    implicitHeight: optCol.implicitHeight + Theme.space3 * 2
                    radius: Theme.radius
                    color: Theme.c.surface
                    border.width: 1; border.color: Theme.c.border

                    ColumnLayout {
                        id: optCol
                        anchors.left: parent.left; anchors.right: parent.right; anchors.top: parent.top
                        anchors.margins: Theme.space3
                        spacing: Theme.space2

                        RowLayout {
                            Layout.fillWidth: true
                            spacing: 6
                            ObField {
                                id: newProject
                                icon: "󰉋"
                                implicitHeight: 32
                                fontSize: Theme.textSm
                                placeholder: "Project folder, e.g. ~/code/app (optional)"
                                accessibleName: "Project folder"
                            }
                            ObField {
                                id: newGroup
                                icon: "󰓩"
                                implicitHeight: 32
                                fontSize: Theme.textSm
                                placeholder: "Group (optional)"
                                accessibleName: "Group"
                            }
                        }

                        Flow {
                            Layout.fillWidth: true
                            spacing: 6
                            TChip { text: "Sandbox (recommended)"; on: hub.newThreadSandbox; onClicked: hub.newThreadSandbox = true }
                            TChip { text: "Direct in folder"; on: !hub.newThreadSandbox; onClicked: hub.newThreadSandbox = false }
                            TChip { text: "Can edit files"; on: !hub.newThreadReadOnly; onClicked: hub.newThreadReadOnly = false }
                            TChip { text: "Read-only"; on: hub.newThreadReadOnly; onClicked: hub.newThreadReadOnly = true }
                            TChip { radio: false; text: "Allow sub-threads"; on: tab.newOrchestrate; onClicked: tab.newOrchestrate = !tab.newOrchestrate }
                        }
                    }
                }

                // Floating rounded composer card
                Rectangle {
                    id: composerCard
                    Layout.fillWidth: true
                    implicitHeight: composerCol.implicitHeight + Theme.space2 * 2
                    radius: Theme.radiusLg
                    color: Theme.c.surface
                    border.width: composerInput.activeFocus ? Theme.focusWidth : 1
                    border.color: composerInput.activeFocus ? Theme.c.accent : Theme.c.border
                    Behavior on border.color { ColorAnimation { duration: Theme.fast } }

                    ColumnLayout {
                        id: composerCol
                        anchors.left: parent.left; anchors.right: parent.right; anchors.top: parent.top
                        anchors.margins: Theme.space2 + 2
                        spacing: Theme.space2

                        // Auto-growing multiline input (Enter sends, Shift+Enter newline)
                        Flickable {
                            id: compFlick
                            Layout.fillWidth: true
                            implicitHeight: Math.max(36, Math.min(150, composerInput.contentHeight + 6))
                            contentWidth: width
                            contentHeight: composerInput.contentHeight + 6
                            clip: true
                            boundsBehavior: Flickable.StopAtBounds

                            TextEdit {
                                id: composerInput
                                width: compFlick.width
                                color: Theme.c.fg
                                selectionColor: Theme.alpha(Theme.c.accent, 0.35)
                                selectedTextColor: Theme.c.fg
                                font.family: Theme.font
                                font.pixelSize: Theme.text
                                wrapMode: TextEdit.Wrap
                                activeFocusOnTab: true
                                Accessible.role: Accessible.EditableText
                                Accessible.name: hub.threadSel === "" ? "Message for new AI chat" : "Reply to thread"
                                Keys.onReturnPressed: ev => {
                                    if (ev.modifiers & Qt.ShiftModifier) {
                                        ev.accepted = false;
                                    } else {
                                        ev.accepted = true;
                                        tab.submitComposer();
                                    }
                                }
                                Keys.onEnterPressed: ev => {
                                    if (ev.modifiers & Qt.ShiftModifier) {
                                        ev.accepted = false;
                                    } else {
                                        ev.accepted = true;
                                        tab.submitComposer();
                                    }
                                }
                                Text {
                                    anchors.left: parent.left; anchors.right: parent.right; anchors.top: parent.top
                                    visible: composerInput.text.length === 0
                                    text: hub.threadSel === ""
                                          ? "Ask anything or describe a task…  (Enter to send, Shift+Enter for newline)"
                                          : (tab.cur.running ? "Thread is running — queue a follow-up or steer now…" : "Reply to continue this chat…")
                                    color: Theme.c.muted
                                    font: composerInput.font
                                    wrapMode: Text.Wrap
                                    Accessible.ignored: true
                                }
                            }
                        }

                        // Inline composer toolbar: Model pill, Workspace/context hint, Send/Stop/Steer
                        RowLayout {
                            Layout.fillWidth: true
                            spacing: 6

                            IconPill {
                                icon: "✦"
                                label: tab.selectedProviderLabel
                                active: tab.composerModelOpen
                                accessibleName: "Choose AI provider or model"
                                onClicked: { tab.composerModelOpen = !tab.composerModelOpen; if (tab.composerModelOpen) tab.composerOptionsOpen = false; }
                            }

                            IconPill {
                                visible: hub.threadSel === ""
                                icon: "󰉋"
                                label: newProject.text.trim() ? tab.projectName(newProject.text.trim()) : (hub.newThreadSandbox ? "Sandbox" : "Direct")
                                active: tab.composerOptionsOpen
                                accessibleName: "Workspace and thread options"
                                onClicked: { tab.composerOptionsOpen = !tab.composerOptionsOpen; if (tab.composerOptionsOpen) tab.composerModelOpen = false; }
                            }

                            Text {
                                visible: hub.threadSel !== "" && !!tab.cur.project
                                Layout.maximumWidth: 220
                                elide: Text.ElideMiddle
                                text: "󰉋 " + tab.projectName(tab.cur.project)
                                color: Theme.c.muted
                                font.family: Theme.font
                                font.pixelSize: Theme.textXs
                            }

                            Item { Layout.fillWidth: true }

                            ObButton {
                                visible: hub.threadSel !== "" && !!tab.cur.running
                                kind: "ghost"; icon: "󰜎"; text: "Steer"
                                implicitHeight: 30
                                description: "Interrupt the current run and continue with this message"
                                enabled_: composerInput.text.trim().length > 0
                                onClicked: tab.sendReply("steer")
                            }

                            ObButton {
                                visible: hub.threadSel !== "" && !!tab.cur.running && composerInput.text.trim().length === 0
                                kind: "danger"; icon: "󰓛"; text: "Stop"
                                implicitHeight: 30
                                onClicked: hub.threadAct(["stop", hub.threadSel, "--json"], "Stopped")
                            }

                            ObButton {
                                visible: !(hub.threadSel !== "" && !!tab.cur.running && composerInput.text.trim().length === 0)
                                kind: "primary"
                                icon: "󰒊"
                                text: hub.threadSel === "" ? "Send" : (tab.cur.running ? "Queue" : "Send")
                                implicitHeight: 30
                                enabled_: composerInput.text.trim().length > 0
                                onClicked: tab.submitComposer()
                            }
                        }
                    }
                }
            }
        }
    }
}
