import Quickshell
import Quickshell.Wayland
import Quickshell.Io
import QtQuick
import QtQuick.Layouts

// Native Obuntu AI Hub Dashboard (Super+Ctrl+X / `obuntu-ai panel`)
// Displays Local Engines, Subscriptions (Antigravity/Claude/ChatGPT/Gemini/OpenCode/Cursor/Kiro/Pi/Copilot),
// Direct APIs (keyring-backed), Open-Source GUI Models (Ollama + HuggingFace GGUF), Task Routing & Usage.
// 0 MB extra daemon RAM; fetches state only when opened.
PanelWindow {
    id: hub
    required property var theme

    property bool open: false
    property string activeTab: "providers" // providers | models | routes | usage
    property string modelFilter: "all"     // all | recommended | ollama | hf
    property string statusToast: ""
    property string statusKind: "info"     // info | ok | error
    property var policy: ({ mode: "local", allow_cloud_providers: false, allow_subscriptions: false, redact_pii: true })
    property var providers: []
    property var routes: ({})
    property var usage: ({ requests_24h: 0, requests_7d: 0, est_tokens_24h: 0, est_tokens_7d: 0, computer_actions_24h: 0, by_provider: ({}) })
    property var modelCatalog: ({ hardware: { gpu_name: "Detecting...", vram_gb: 0, ram_gb: 0, recommended_tier: "light" }, tools: { ollama: false, llama_server: false, waypilot_core: false }, routes: { computer: "auto", grounder: "auto" }, models: [] })

    readonly property var filteredModels: {
        const list = (hub.modelCatalog && hub.modelCatalog.models) ? hub.modelCatalog.models : [];
        if (hub.modelFilter === "recommended") {
            return list.filter(m => (m.fit || "").indexOf("RECOMMENDED") >= 0 || m.installed || m.active);
        }
        if (hub.modelFilter === "ollama") {
            return list.filter(m => m.engine === "ollama");
        }
        if (hub.modelFilter === "hf") {
            return list.filter(m => m.engine === "hf-gguf");
        }
        return list;
    }

    visible: open
    anchors {
        top: true
        bottom: true
        left: true
        right: true
    }
    color: "transparent"
    WlrLayershell.layer: WlrLayer.Overlay
    WlrLayershell.keyboardFocus: open ? WlrKeyboardFocus.Exclusive : WlrKeyboardFocus.None

    function restartProc(proc) {
        proc.running = false;
        proc.running = true;
    }

    function refresh() {
        hub.restartProc(provProc);
        hub.restartProc(usageProc);
        hub.restartProc(modelsProc);
        hub.restartProc(routeOptsProc);
    }

    function openHub() {
        hub.open = true;
        hub.statusToast = "";
        hub.statusKind = "info";
        hub.statusFix = null;
        hub.refresh();
        keyCatcher.forceActiveFocus();
    }

    // Drop-down panel (QuickPanel) used to run actions with live progress
    property var panel: null

    // Route an action: GUI launchers start directly, non-interactive jobs run in
    // the panel with progress (API keys asked for in a password field, root
    // steps via pkexec's graphical prompt). Only genuinely interactive CLIs
    // (subscription logins, terminal agents, free-text prompts) use a terminal.
    function panelPlan(argv) {
        const a0 = argv[0], a1 = argv[1] || "", a2 = argv[2] || "";
        if (a0 === "obuntu-computer" && a1 === "voice") return { direct: true };
        if (a0 === "/usr/local/bin/obuntu-ai-setup") return { direct: true };
        if (a0 === "obuntu-ai" && a1 === "pull")
            return { argv: argv, opts: { doneHint: a2 ? "Downloaded. Open the AI Hub to pick it for a job." : "Local AI is ready." } };
        if (a0 === "obuntu-ai" && a1 === "policy")
            return { argv: ["pkexec", "/usr/local/bin/obuntu-ai", "policy", a2], opts: { doneHint: "AI policy set to " + a2 + "." } };
        if (a0 === "obuntu-ai" && a1 === "connect") {
            if (!a2) return null;
            const p = (hub.providers || []).find(x => x.id === a2) || {};
            // Subscription CLIs: one click installs, opens the browser to sign in and connects
            const tool = a2.replace(/-sub$/, "");
            if (p.kind === "subscription" && ["claude", "codex", "gemini", "copilot", "cursor", "opencode", "antigravity", "kiro"].indexOf(tool) >= 0) {
                Quickshell.execDetached(["/usr/local/bin/obuntu-ai-setup", tool]);
                return { direct: true, skip: true };
            }
            if (a2 === "ollama")
                return { argv: ["bash", "-c", "command -v ollama >/dev/null || pkexec /usr/local/bin/obuntu-install-item ollama; obuntu-ai connect ollama --non-interactive"] };
            if (p.kind === "cloud" && a2 !== "custom")
                return {
                    argv: ["obuntu-ai", "connect", a2, "--api-key-env", "OBUNTU_AI_KEY", "--non-interactive"],
                    opts: { secretLabel: "API key for " + (p.label || a2) + " (stored in your keyring)", secretEnv: "OBUNTU_AI_KEY",
                            doneHint: hub.policy && hub.policy.mode === "local" ? "Connected. Cloud AI is still blocked: switch the policy to hybrid in the AI Hub to use it." : "Connected." }
                };
            return null;   // subscriptions & custom endpoints sign in interactively
        }
        if (a0 === "obuntu-ai" && a1 === "agents" && a2 === "local") return null;
        if (a0 === "bash") return null;
        return { argv: argv };
    }

    function runArgvInTerm(title, argv) {
        const plan = hub.panel ? hub.panelPlan(argv) : null;
        if (plan) {
            hub.open = false;
            if (plan.skip) return;
            if (plan.direct) Quickshell.execDetached(argv);
            else hub.panel.runTask(title, plan.argv, plan.opts || {});
            return;
        }
        hub.open = false;
        const full = [
            "footclient", "--app-id=obuntu-float", "--title=" + title,
            "--", "bash", "-lc", "\"$@\"; echo; read -rp 'Press Enter...'", "_"
        ].concat(argv);
        Quickshell.execDetached(full);
    }

    function activateInstalledModel(modelId) {
        hub.statusKind = "info";
        hub.statusToast = "Activating " + modelId + "...";
        useModelProc.running = false;
        useModelProc.command = ["obuntu-computer", "models", "--use", modelId];
        useModelProc.running = true;
    }


    FileView {
        id: hubTrigger
        path: "/tmp/obuntu-qs-ai-hub.trigger"
        watchChanges: true
        onFileChanged: reload()
        onLoaded: {
            try {
                const msg = JSON.parse(text());
                if (msg && msg.ts && Math.abs((Date.now() / 1000) - msg.ts) > 5) return;
                if (msg && msg.toggle && hub.open) {
                    hub.open = false;
                } else {
                    hub.openHub();
                }
            } catch (e) {}
        }
    }

    Process {
        id: provProc
        command: ["obuntu-ai", "providers", "--json"]
        stdout: StdioCollector {
            onStreamFinished: {
                try {
                    const data = JSON.parse(this.text.trim());
                    if (data.policy) hub.policy = data.policy;
                    if (data.providers) hub.providers = data.providers;
                    if (data.routes) hub.routes = data.routes;
                } catch (e) {}
            }
        }
    }

    Process {
        id: usageProc
        command: ["obuntu-ai", "usage", "--json"]
        stdout: StdioCollector {
            onStreamFinished: {
                try {
                    const data = JSON.parse(this.text.trim());
                    if (data) hub.usage = data;
                } catch (e) {}
            }
        }
    }

    Process {
        id: modelsProc
        command: ["obuntu-computer", "models", "--json"]
        stdout: StdioCollector {
            onStreamFinished: {
                try {
                    const data = JSON.parse(this.text.trim());
                    if (data && data.models) hub.modelCatalog = data;
                } catch (e) {}
            }
        }
    }

    Process {
        id: useModelProc
        stdout: StdioCollector { id: useOut }
        stderr: StdioCollector { id: useErr }
        onExited: (code, status) => {
            const msg = (useOut.text || "").trim() || (useErr.text || "").trim();
            hub.statusKind = (code === 0) ? "ok" : "error";
            hub.statusToast = msg || (code === 0 ? "Model route updated." : ("Activation failed (exit " + code + ")"));
            hub.refresh();
        }
    }

    // ---- Who does what: pick a working model per job ----
    // `obuntu-ai route-options --json` lists only models that can run (or the one click
    // that makes them run), validates on save and explains failures in plain words.
    property string routeEditing: ""
    property var routeOpts: ({ policy: "local", roles: ({}), options: [], setup: [] })
    property var testResults: ({})      // role -> { state: running|ok|fail, message, fix }
    property string testingRole: ""
    property var statusFix: null        // one-click fix shown next to an error toast
    property string routeRole: ""

    function roleInfo(role) { return (hub.routeOpts.roles || {})[role] || ({}); }
    // Working models for a job (best first), then up to 4 that need one click of setup.
    function readyFor(role) {
        return (hub.routeOpts.options || []).filter(o => o.ok && o.roles.indexOf(role) >= 0)
            .sort((a, b) => (b.score[role] || 0) - (a.score[role] || 0));
    }
    function setupFor(role) {
        const seen = {}, out = [];
        const list = (hub.routeOpts.options || []).filter(o => !o.ok && o.roles.indexOf(role) >= 0 && (o.score[role] || 0) > 0)
            .sort((a, b) => (b.score[role] || 0) - (a.score[role] || 0));
        for (const o of list) {
            const key = o.status === "download" ? o.spec : o.provider;
            if (seen[key]) continue;
            seen[key] = true;
            out.push(o);
            if (out.length >= 4) break;
        }
        return out;
    }
    function runFix(fix, title) {
        if (!fix || !fix.argv) return;
        hub.statusFix = null;
        hub.runArgvInTerm(title || fix.label, fix.argv);
    }
    function setRoute(role, value) {
        hub.statusKind = "info";
        hub.statusFix = null;
        hub.statusToast = "Checking " + value + "…";
        routeProc.running = false;
        hub.routeRole = role;
        routeProc.command = ["obuntu-ai", "route", "--json", "--", role, value];
        routeProc.running = true;
    }
    function testRole(role) {
        if (testProc.running) return;
        const t = Object.assign({}, hub.testResults);
        t[role] = { state: "running", message: "Sending a tiny test prompt…", fix: null };
        hub.testResults = t;
        hub.testingRole = role;
        testProc.command = ["obuntu-ai", "test", "--role", role, "--json"];
        testProc.running = true;
    }
    Process {
        id: routeOptsProc
        command: ["obuntu-ai", "route-options", "--json"]
        stdout: StdioCollector {
            onStreamFinished: {
                try {
                    const d = JSON.parse(this.text.trim());
                    if (d && d.roles) hub.routeOpts = d;
                } catch (e) {}
            }
        }
    }
    Process {
        id: routeProc
        stdout: StdioCollector { id: routeOut }
        stderr: StdioCollector { id: routeErr }
        onExited: code => {
            let r = null;
            try { r = JSON.parse((routeOut.text || "").trim()); } catch (e) {}
            const ok = code === 0 && (!r || r.ok);
            hub.statusKind = ok ? "ok" : "error";
            hub.statusToast = (r && r.message) || ((routeErr.text || "").trim().split("\n").pop()) || (ok ? "Saved." : "Couldn't use that model.");
            hub.statusFix = (!ok && r && r.fix) ? r.fix : null;
            const t = Object.assign({}, hub.testResults);
            if (ok) delete t[hub.routeRole];
            else t[hub.routeRole] = { state: "fail", message: hub.statusToast, fix: hub.statusFix };
            hub.testResults = t;
            if (ok) hub.routeEditing = "";
            hub.restartProc(routeOptsProc);
            hub.restartProc(provProc);
        }
    }
    Process {
        id: testProc
        stdout: StdioCollector { id: testOut }
        onExited: code => {
            let r = null;
            try { r = JSON.parse((testOut.text || "").trim()); } catch (e) {}
            const t = Object.assign({}, hub.testResults);
            t[hub.testingRole] = r ? { state: r.ok ? "ok" : "fail", message: r.message, fix: r.fix || null }
                                   : { state: code === 0 ? "ok" : "fail", message: code === 0 ? "Works." : "The test didn't run.", fix: null };
            hub.testResults = t;
            hub.testingRole = "";
        }
    }

    // Friendly names: "Claude Pro / Max (via Claude Code CLI)" -> "Claude Pro / Max"
    function shortLabel(p) { return String(p.label || p.id).replace(/\s*\(.*\)\s*$/, ""); }
    function viaLabel(p) { const m = String(p.label || "").match(/\(([^)]*)\)/); return m ? m[1] : ""; }
    function provState(p) {
        if (p.ready) return { text: "Ready", tone: Theme.c.green, action: "Test", kind: "secondary" };
        if (p.kind === "subscription" && !p.installed) return { text: "Not installed", tone: Theme.c.muted, action: "Install", kind: "primary" };
        if (p.kind === "subscription") return { text: p.configured ? "Blocked by policy" : "Signed out", tone: Theme.c.yellow, action: "Sign in", kind: "primary" };
        if (p.id === "ollama") return { text: p.installed ? "No models yet" : "Not installed", tone: Theme.c.muted, action: p.installed ? "Set up" : "Install", kind: "primary" };
        if (p.kind === "local") return { text: "No server running", tone: Theme.c.muted, action: "Connect", kind: "secondary" };
        return { text: p.configured ? "Blocked by policy" : "No key", tone: p.configured ? Theme.c.yellow : Theme.c.muted, action: "Add key", kind: "secondary" };
    }
    readonly property var provGroups: [
        { kind: "local", title: "On this computer", note: "Private: nothing leaves the machine" },
        { kind: "subscription", title: "Subscriptions", note: "Use the plans you already pay for" },
        { kind: "cloud", title: "API keys", note: "Pay per use; keys live in your keyring" }
    ]

    component Chip: Rectangle {
        id: chip
        property string text: ""
        property bool on: false
        property color tone: Theme.c.accent
        signal clicked()
        implicitWidth: chipTxt.implicitWidth + 22
        implicitHeight: 26
        radius: height / 2
        color: on ? Theme.alpha(tone, 0.18) : (chipMa.containsMouse ? Theme.c.surface : "transparent")
        border.width: 1
        border.color: on ? Theme.alpha(tone, 0.6) : Theme.c.border
        Text {
            id: chipTxt
            anchors.centerIn: parent
            text: chip.text
            color: chip.on ? Theme.c.fg : Theme.c.muted
            font.family: Theme.font
            font.pixelSize: Theme.textSm
            font.weight: chip.on ? Font.DemiBold : Font.Normal
        }
        MouseArea { id: chipMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: chip.clicked() }
    }

    component Tag: Rectangle {
        property string text: ""
        property color tone: Theme.c.muted
        implicitWidth: tagTxt.implicitWidth + 12
        implicitHeight: 18
        radius: 9
        color: Theme.alpha(tone, 0.14)
        Text { id: tagTxt; anchors.centerIn: parent; text: parent.text; color: parent.tone; font.family: Theme.font; font.pixelSize: Theme.textXs; font.weight: Font.DemiBold }
    }

    component OptRow: Rectangle {
        id: orow
        property var opt: ({})
        property bool isCurrent: false
        property bool isRec: false
        property string role: ""
        Layout.fillWidth: true
        implicitHeight: 38
        radius: Theme.radius - 2
        color: isCurrent ? Theme.alpha(Theme.c.accent, 0.12) : (oMa.containsMouse ? Theme.alpha(Theme.c.bg, 0.6) : "transparent")
        MouseArea { id: oMa; anchors.fill: parent; hoverEnabled: true; acceptedButtons: Qt.NoButton }
        RowLayout {
            anchors.fill: parent
            anchors.leftMargin: 10
            anchors.rightMargin: 6
            spacing: 8
            Rectangle { width: 6; height: 6; radius: 3; color: orow.opt.ok ? Theme.c.green : Theme.c.border; Layout.alignment: Qt.AlignVCenter }
            Text { text: orow.opt.label || ""; color: orow.opt.ok ? Theme.c.fg : Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm + 1; font.weight: Font.Medium; Layout.maximumWidth: 220; elide: Text.ElideRight }
            Tag { visible: orow.isRec; text: "Recommended"; tone: Theme.c.green }
            Tag { visible: !!orow.opt.vision && orow.role !== "vision" && orow.role !== "grounder"; text: "Vision"; tone: Theme.c.cyan }
            Text { Layout.fillWidth: true; elide: Text.ElideRight; text: orow.opt.ok ? (orow.opt.note || "") : (orow.opt.status_text + (orow.opt.note ? " · " + orow.opt.note : "")); color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs + 1 }
            ObButton {
                Layout.alignment: Qt.AlignVCenter
                implicitHeight: 26
                kind: orow.opt.ok && orow.isCurrent ? "ghost" : "secondary"
                enabled_: !(orow.opt.ok && orow.isCurrent)
                text: orow.opt.ok ? (orow.isCurrent ? "In use" : "Use") : (orow.opt.fix ? orow.opt.fix.label : "Set up")
                onClicked: {
                    if (orow.opt.ok) hub.setRoute(orow.role, orow.opt.spec);
                    else if (orow.opt.fix) {
                        const f = orow.opt.fix;
                        // Downloads also put the model on this job when they finish
                        const argv = (f.kind === "download" && f.argv.length === 3) ? f.argv.concat(["--role", orow.role]) : f.argv;
                        hub.runFix({ label: f.label, argv: argv, kind: f.kind }, f.label + " " + orow.opt.label);
                    }
                }
            }
        }
    }

    component SectionTitle: ColumnLayout {
        property string title: ""
        property string note: ""
        spacing: 1
        Layout.fillWidth: true
        Layout.topMargin: 6
        Text { text: parent.title; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.text; font.weight: Font.DemiBold }
        Text { visible: parent.note !== ""; text: parent.note; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm }
    }

    Item {
        id: keyCatcher
        focus: hub.open
        Keys.onEscapePressed: hub.open = false
    }

    Rectangle {
        anchors.fill: parent
        color: Theme.scrim
        MouseArea { anchors.fill: parent; onClicked: hub.open = false }
    }

    Rectangle {
        id: card
        width: Math.min(840, Math.max(520, parent.width - 40))
        height: Math.min(620, Math.max(400, parent.height - 60))
        anchors.centerIn: parent
        radius: Theme.radiusLg
        color: Theme.c.bg
        border.color: Theme.c.border
        border.width: 1

        MouseArea { anchors.fill: parent }

        ColumnLayout {
            anchors.fill: parent
            anchors.margins: 20
            spacing: 14

            // Header
            RowLayout {
                Layout.fillWidth: true
                Layout.fillHeight: false
                spacing: 12

                Rectangle {
                    width: 38; height: 38; radius: Theme.radius
                    color: Theme.alpha(Theme.c.accent, 0.16)
                    Text { anchors.centerIn: parent; text: "󰚩"; color: Theme.c.accent; font.family: Theme.mono; font.pixelSize: 20 }
                }
                ColumnLayout {
                    spacing: 1
                    Text { text: "AI Hub"; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textXl; font.weight: Font.DemiBold }
                    Text {
                        text: {
                            const n = (hub.providers || []).filter(p => p.ready).length;
                            return n === 0 ? "Connect a model to get started" : (n + " connected · choose which model does each job");
                        }
                        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                    }
                }
                Item { Layout.fillWidth: true }

                // Privacy policy switch: Local only <-> Hybrid
                Rectangle {
                    implicitWidth: polRow.implicitWidth + 4
                    implicitHeight: 30
                    radius: 15
                    color: Theme.c.surface
                    border.width: 1
                    border.color: Theme.c.border
                    Row {
                        id: polRow
                        anchors.centerIn: parent
                        spacing: 2
                        Repeater {
                            model: [{ id: "local", label: "󰌾  Local only" }, { id: "hybrid", label: "󰖟  Cloud allowed" }]
                            delegate: Rectangle {
                                required property var modelData
                                readonly property bool on: (hub.policy.mode || "local") === modelData.id
                                width: pTxt.implicitWidth + 20; height: 26; radius: 13
                                color: on ? (modelData.id === "local" ? Theme.alpha(Theme.c.green, 0.2) : Theme.alpha(Theme.c.yellow, 0.2)) : "transparent"
                                Text { id: pTxt; anchors.centerIn: parent; text: modelData.label; color: parent.on ? Theme.c.fg : Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm }
                                MouseArea {
                                    anchors.fill: parent
                                    cursorShape: Qt.PointingHandCursor
                                    onClicked: if (!parent.on) hub.runArgvInTerm("Switch AI policy", ["obuntu-ai", "policy", modelData.id])
                                }
                            }
                        }
                    }
                }
                ObButton { kind: "ghost"; icon: "󰑐"; text: ""; implicitWidth: 32; onClicked: hub.refresh() }
                ObButton { kind: "ghost"; icon: "󰅖"; text: ""; implicitWidth: 32; onClicked: hub.open = false }
            }

            // Tabs
            RowLayout {
                Layout.fillWidth: true
                Layout.fillHeight: false
                spacing: 6
                Repeater {
                    model: [
                        { id: "providers", label: "Providers" },
                        { id: "models",    label: "Local models" },
                        { id: "routes",    label: "Who does what" },
                        { id: "usage",     label: "Usage & tools" }
                    ]
                    delegate: Rectangle {
                        required property var modelData
                        readonly property bool on: hub.activeTab === modelData.id
                        implicitWidth: tTxt.implicitWidth + 26
                        implicitHeight: 30
                        radius: 15
                        color: on ? Theme.c.surface : (tMa.containsMouse ? Theme.alpha(Theme.c.surface, 0.5) : "transparent")
                        border.width: on ? 1 : 0
                        border.color: Theme.c.border
                        Text { id: tTxt; anchors.centerIn: parent; text: modelData.label; color: parent.on ? Theme.c.fg : Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.text; font.weight: parent.on ? Font.DemiBold : Font.Normal }
                        MouseArea { id: tMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: hub.activeTab = modelData.id }
                    }
                }
                Item { Layout.fillWidth: true }
                Text {
                    visible: hub.statusToast !== ""
                    Layout.fillWidth: true
                    Layout.minimumWidth: 0
                    Layout.maximumWidth: 380
                    horizontalAlignment: Text.AlignRight
                    elide: Text.ElideRight
                    text: hub.statusToast
                    color: hub.statusKind === "ok" ? Theme.c.green : (hub.statusKind === "error" ? Theme.c.red : Theme.c.muted)
                    font.family: Theme.font
                    font.pixelSize: Theme.textSm
                }
                ObButton {
                    visible: !!hub.statusFix && hub.statusKind === "error"
                    implicitHeight: 26
                    kind: "primary"
                    text: hub.statusFix ? hub.statusFix.label : ""
                    onClicked: hub.runFix(hub.statusFix)
                }
            }

            // ---------- Providers ----------
            Flickable {
                Layout.fillWidth: true
                Layout.fillHeight: true
                visible: hub.activeTab === "providers"
                clip: true
                contentHeight: provCol.implicitHeight
                boundsBehavior: Flickable.StopAtBounds
                ColumnLayout {
                    id: provCol
                    width: parent.width
                    spacing: 2
                    Repeater {
                        model: hub.provGroups
                        delegate: ColumnLayout {
                            id: grp
                            required property var modelData
                            Layout.fillWidth: true
                            spacing: 2
                            SectionTitle { title: grp.modelData.title; note: grp.modelData.note }
                            Item { implicitHeight: 4 }
                            Repeater {
                                model: (hub.providers || []).filter(p => p.kind === grp.modelData.kind)
                                delegate: Rectangle {
                                    id: prow
                                    required property var modelData
                                    readonly property var st: hub.provState(modelData)
                                    Layout.fillWidth: true
                                    implicitHeight: 50
                                    radius: Theme.radius
                                    color: pMa.containsMouse ? Theme.c.surface : "transparent"
                                    MouseArea { id: pMa; anchors.fill: parent; hoverEnabled: true; acceptedButtons: Qt.NoButton }
                                    RowLayout {
                                        anchors.fill: parent
                                        anchors.leftMargin: 12
                                        anchors.rightMargin: 10
                                        spacing: 12
                                        Rectangle { width: 8; height: 8; radius: 4; color: prow.st.tone; Layout.alignment: Qt.AlignVCenter }
                                        ColumnLayout {
                                            Layout.fillWidth: true
                                            spacing: 1
                                            Text { Layout.fillWidth: true; elide: Text.ElideRight; text: hub.shortLabel(prow.modelData); color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.text; font.weight: Font.Medium }
                                            Text {
                                                Layout.fillWidth: true; elide: Text.ElideRight
                                                text: [hub.viaLabel(prow.modelData), prow.modelData.ready && prow.modelData.model && prow.modelData.model !== "auto" ? prow.modelData.model : ""].filter(s => s).join(" · ") || prow.modelData.id
                                                color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                                            }
                                        }
                                        Tag { text: prow.st.text; tone: prow.st.tone; Layout.alignment: Qt.AlignVCenter }
                                        ObButton {
                                            Layout.alignment: Qt.AlignVCenter
                                            implicitHeight: 28
                                            kind: prow.st.kind
                                            text: prow.st.action
                                            onClicked: prow.modelData.ready
                                                ? hub.runArgvInTerm("Test " + hub.shortLabel(prow.modelData), ["obuntu-ai", "test", prow.modelData.id])
                                                : hub.runArgvInTerm("Connect " + hub.shortLabel(prow.modelData), ["obuntu-ai", "connect", prow.modelData.id])
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // ---------- Local models ----------
            ColumnLayout {
                Layout.fillWidth: true
                Layout.fillHeight: true
                visible: hub.activeTab === "models"
                spacing: 10

                RowLayout {
                    Layout.fillWidth: true
                    Layout.fillHeight: false
                    spacing: 6
                    Text {
                        Layout.fillWidth: true
                        elide: Text.ElideRight
                        text: {
                            const hw = hub.modelCatalog.hardware || {};
                            return (hw.gpu_name || "CPU only") + " · " + (hw.vram_gb || 0) + " GB VRAM · " + (hw.ram_gb || 0) + " GB RAM";
                        }
                        color: Theme.c.muted
                        font.family: Theme.font
                        font.pixelSize: Theme.textSm
                    }
                    Repeater {
                        model: [{ id: "all", label: "All" }, { id: "recommended", label: "Best fit" }, { id: "ollama", label: "Ollama" }, { id: "hf", label: "GGUF" }]
                        delegate: Chip {
                            required property var modelData
                            text: modelData.label
                            on: hub.modelFilter === modelData.id
                            onClicked: hub.modelFilter = modelData.id
                        }
                    }
                }

                Text {
                    visible: hub.filteredModels.length === 0
                    Layout.fillWidth: true
                    Layout.topMargin: 30
                    horizontalAlignment: Text.AlignHCenter
                    text: "No models match this filter."
                    color: Theme.c.muted
                    font.family: Theme.font
                    font.pixelSize: Theme.text
                }

                ListView {
                    visible: hub.filteredModels.length > 0
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    clip: true
                    spacing: 2
                    boundsBehavior: Flickable.StopAtBounds
                    model: hub.filteredModels
                    delegate: Rectangle {
                        id: mrow
                        required property var modelData
                        readonly property bool best: (modelData.fit || "").indexOf("RECOMMENDED") >= 0
                        width: ListView.view ? ListView.view.width : 0
                        height: 54
                        radius: Theme.radius
                        color: mMa.containsMouse ? Theme.c.surface : (modelData.active ? Theme.alpha(Theme.c.green, 0.08) : "transparent")
                        MouseArea { id: mMa; anchors.fill: parent; hoverEnabled: true; acceptedButtons: Qt.NoButton }
                        RowLayout {
                            anchors.fill: parent
                            anchors.leftMargin: 12
                            anchors.rightMargin: 10
                            spacing: 12
                            Rectangle {
                                width: 8; height: 8; radius: 4; Layout.alignment: Qt.AlignVCenter
                                color: mrow.modelData.active ? Theme.c.green : (mrow.modelData.installed ? Theme.c.accent : Theme.c.border)
                            }
                            ColumnLayout {
                                Layout.fillWidth: true
                                Layout.minimumWidth: 0
                                spacing: 3
                                RowLayout {
                                    spacing: 6
                                    Text { Layout.maximumWidth: 300; elide: Text.ElideRight; text: mrow.modelData.name; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.text; font.weight: Font.Medium }
                                    Tag { visible: mrow.best; text: "Best fit"; tone: Theme.c.green }
                                    Tag { visible: !!mrow.modelData.vision; text: "Vision"; tone: Theme.c.cyan }
                                    Tag { text: mrow.modelData.size_gb + " GB"; tone: Theme.c.muted }
                                }
                                Text {
                                    Layout.fillWidth: true
                                    elide: Text.ElideRight
                                    text: [mrow.modelData.recommended_for || "", (mrow.best ? "" : (mrow.modelData.fit || "").toLowerCase())].filter(s => s).join(" · ")
                                    color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                                }
                            }
                            ObButton {
                                Layout.alignment: Qt.AlignVCenter
                                implicitHeight: 28
                                kind: mrow.modelData.active ? "secondary" : (mrow.modelData.installed ? "primary" : "secondary")
                                enabled_: !mrow.modelData.active || (mrow.modelData.active_roles || []).length < 2
                                text: {
                                    const m = mrow.modelData, roles = m.active_roles || [];
                                    if (roles.length >= 2) return "In use";
                                    if (roles.indexOf("computer") >= 0) return "Planner";
                                    if (roles.indexOf("grounder") >= 0) return "Grounder";
                                    if (m.active) return "In use";
                                    if (m.engine === "ollama") return m.installed ? "Use" : "Download";
                                    return "Serve";
                                }
                                onClicked: {
                                    const m = mrow.modelData;
                                    if (m.engine === "ollama") {
                                        if (m.installed) hub.activateInstalledModel(m.id);
                                        else hub.runArgvInTerm("Download " + m.name, ["obuntu-computer", "models", "--pull", m.id]);
                                    } else hub.runArgvInTerm("Serve " + m.name, ["obuntu-computer", "models", "--serve", m.id]);
                                }
                            }
                        }
                    }
                }
            }

            // ---------- Who does what (task routing) ----------
            Flickable {
                Layout.fillWidth: true
                Layout.fillHeight: true
                visible: hub.activeTab === "routes"
                clip: true
                contentHeight: routeCol.implicitHeight
                boundsBehavior: Flickable.StopAtBounds
                ColumnLayout {
                    id: routeCol
                    width: parent.width
                    spacing: 2

                    SectionTitle { title: "Pick the model for each job"; note: "Only models that work right now can be picked. Test sends one tiny prompt." }
                    Item { implicitHeight: 4 }
                    Repeater {
                        model: [
                            { role: "default",  icon: "󰭹", name: "Everyday assistant", desc: "Super+A and quick questions" },
                            { role: "fast",     icon: "󱐋", name: "Fast answers",       desc: "Low-latency replies and shell help" },
                            { role: "smart",    icon: "󰧑", name: "Deep thinking",      desc: "Hard problems and system triage" },
                            { role: "code",     icon: "󰅩", name: "Coding",             desc: "Refactoring and scaffolding" },
                            { role: "vision",   icon: "󰈈", name: "Seeing the screen",  desc: "Screenshots and visual extraction" },
                            { role: "computer", icon: "󰍹", name: "Computer control",   desc: "Plans clicks and typing for Computer Pilot" },
                            { role: "grounder", icon: "󰆾", name: "Finding things",     desc: "Optional vision helper for unlabelled icons" }
                        ]
                        delegate: Rectangle {
                            id: rrow
                            required property var modelData
                            readonly property string role: modelData.role
                            readonly property bool editing: hub.routeEditing === role
                            readonly property var info: hub.roleInfo(role)
                            readonly property string current: info.current || hub.routes[role] || "auto"
                            readonly property bool broken: info.current_ok === false
                            readonly property var test: hub.testResults[role] || null
                            readonly property var ready: editing ? hub.readyFor(role) : []
                            readonly property var needs: editing ? hub.setupFor(role) : []
                            Layout.fillWidth: true
                            implicitHeight: rcol.implicitHeight + 8
                            radius: Theme.radius
                            color: editing ? Theme.c.surface : (rMa.containsMouse ? Theme.alpha(Theme.c.surface, 0.7) : "transparent")
                            MouseArea { id: rMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: hub.routeEditing = rrow.editing ? "" : rrow.role }
                            ColumnLayout {
                                id: rcol
                                x: 12; y: 4
                                width: parent.width - 22
                                spacing: 4
                                RowLayout {
                                    Layout.fillWidth: true
                                    Layout.preferredHeight: 44
                                    spacing: 12
                                    Text { text: rrow.modelData.icon; color: Theme.c.accent; font.family: Theme.mono; font.pixelSize: 16; Layout.preferredWidth: 20 }
                                    ColumnLayout {
                                        Layout.fillWidth: true
                                        spacing: 1
                                        Text { text: rrow.modelData.name; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.text; font.weight: Font.Medium }
                                        Text {
                                            Layout.fillWidth: true; elide: Text.ElideRight
                                            text: rrow.broken ? rrow.info.problem
                                                : (rrow.current === "auto"
                                                    ? (rrow.info.active ? "Automatic: using " + rrow.info.active_label : (hub.routeOpts.hw_tier ? "Automatic: nothing can do this yet" : rrow.modelData.desc))
                                                    : rrow.modelData.desc)
                                            color: rrow.broken ? Theme.c.yellow : Theme.c.muted
                                            font.family: Theme.font; font.pixelSize: Theme.textSm
                                        }
                                    }
                                    Rectangle {
                                        width: 7; height: 7; radius: 4; Layout.alignment: Qt.AlignVCenter
                                        color: rrow.broken ? Theme.c.yellow : (rrow.info.active ? Theme.c.green : Theme.c.border)
                                    }
                                    Text {
                                        Layout.maximumWidth: 200
                                        elide: Text.ElideRight
                                        text: rrow.current === "auto" ? "Automatic" : (rrow.info.current_label || rrow.current)
                                        color: rrow.current === "auto" ? Theme.c.muted : Theme.c.fg
                                        font.family: Theme.font
                                        font.pixelSize: Theme.textSm
                                    }
                                    ObButton {
                                        Layout.alignment: Qt.AlignVCenter
                                        implicitHeight: 26
                                        kind: "ghost"
                                        enabled_: !testProc.running
                                        text: rrow.test && rrow.test.state === "running" ? "Testing…" : "Test"
                                        onClicked: hub.testRole(rrow.role)
                                    }
                                    Text { text: rrow.editing ? "󰅃" : "󰅀"; color: Theme.c.muted; font.family: Theme.mono; font.pixelSize: 12 }
                                }

                                // Test result / problem with its one-click fix
                                RowLayout {
                                    visible: (!!rrow.test && rrow.test.state !== "running") || (rrow.broken && !!rrow.info.fix)
                                    Layout.fillWidth: true
                                    Layout.leftMargin: 32
                                    spacing: 8
                                    Text {
                                        Layout.fillWidth: true
                                        wrapMode: Text.WordWrap
                                        text: rrow.test && rrow.test.state !== "running" ? ((rrow.test.state === "ok" ? "󰄬  " : "󰅖  ") + rrow.test.message) : ""
                                        color: rrow.test && rrow.test.state === "ok" ? Theme.c.green : Theme.c.red
                                        font.family: Theme.font; font.pixelSize: Theme.textSm
                                    }
                                    ObButton {
                                        readonly property var fx: (rrow.test && rrow.test.state === "fail" && rrow.test.fix) ? rrow.test.fix : (rrow.broken ? rrow.info.fix : null)
                                        visible: !!fx
                                        implicitHeight: 26
                                        kind: "primary"
                                        text: fx ? fx.label : ""
                                        onClicked: hub.runFix(fx, rrow.modelData.name)
                                    }
                                }

                                // Chooser
                                ColumnLayout {
                                    visible: rrow.editing
                                    Layout.fillWidth: true
                                    Layout.leftMargin: 32
                                    Layout.bottomMargin: 6
                                    spacing: 2

                                    OptRow {
                                        role: rrow.role
                                        opt: ({ spec: "auto", label: "Automatic", ok: true, note: rrow.info.active ? "Best ready model, now " + rrow.info.active_label : "Best ready model (local first while Local only)" })
                                        isCurrent: rrow.current === "auto"
                                    }
                                    Repeater {
                                        model: rrow.ready
                                        delegate: OptRow {
                                            required property var modelData
                                            role: rrow.role
                                            opt: modelData
                                            isCurrent: rrow.current === modelData.spec
                                            isRec: rrow.info.recommended === modelData.spec
                                        }
                                    }
                                    Text {
                                        visible: rrow.needs.length > 0
                                        Layout.topMargin: 6
                                        text: rrow.ready.length > 0 ? "More options (one click to set up)" : "Nothing can do this job yet. Set one of these up:"
                                        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs + 1; font.weight: Font.DemiBold
                                    }
                                    Repeater {
                                        model: rrow.needs
                                        delegate: OptRow {
                                            required property var modelData
                                            role: rrow.role
                                            opt: modelData
                                            isRec: rrow.info.recommended === modelData.spec
                                        }
                                    }
                                    Text {
                                        visible: rrow.ready.length === 0 && rrow.needs.length === 0
                                        text: "Nothing connected can do this job. Connect a provider in the Providers tab."
                                        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                                    }
                                }
                            }
                        }
                    }
                    SectionTitle {
                        visible: (hub.routeOpts.setup || []).length > 0
                        Layout.topMargin: 12
                        title: "Get more models"
                        note: "One click each; come back here to pick them"
                    }
                    Item { implicitHeight: 4; visible: (hub.routeOpts.setup || []).length > 0 }
                    // More models: one click each (cloud switched off, CLIs signed out, no local engine)
                    Repeater {
                        model: hub.routeOpts.setup || []
                        delegate: Rectangle {
                            id: srow
                            required property var modelData
                            Layout.fillWidth: true
                            implicitHeight: 44
                            radius: Theme.radius
                            color: Theme.alpha(Theme.c.yellow, 0.07)
                            border.width: 1
                            border.color: Theme.alpha(Theme.c.yellow, 0.25)
                            RowLayout {
                                anchors.fill: parent
                                anchors.leftMargin: 12
                                anchors.rightMargin: 8
                                spacing: 10
                                Rectangle { width: 7; height: 7; radius: 4; color: Theme.c.yellow; Layout.alignment: Qt.AlignVCenter }
                                ColumnLayout {
                                    Layout.fillWidth: true
                                    spacing: 0
                                    Text { Layout.fillWidth: true; elide: Text.ElideRight; text: srow.modelData.title; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textSm + 1; font.weight: Font.Medium }
                                    Text { Layout.fillWidth: true; elide: Text.ElideRight; text: srow.modelData.note; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs + 1 }
                                }
                                ObButton {
                                    visible: !!srow.modelData.fix
                                    Layout.alignment: Qt.AlignVCenter
                                    implicitHeight: 26
                                    kind: "secondary"
                                    text: srow.modelData.fix ? srow.modelData.fix.label : ""
                                    onClicked: hub.runFix(srow.modelData.fix, srow.modelData.title)
                                }
                            }
                        }
                    }

                }
            }

            // ---------- Usage & tools ----------
            ColumnLayout {
                Layout.fillWidth: true
                Layout.fillHeight: true
                visible: hub.activeTab === "usage"
                spacing: 12

                RowLayout {
                    Layout.fillWidth: true
                    Layout.fillHeight: false
                    spacing: 10
                    Repeater {
                        model: [
                            { title: "Requests today",  val: String(hub.usage.requests_24h || 0), sub: "≈ " + (hub.usage.est_tokens_24h || 0) + " tokens" },
                            { title: "Requests this week", val: String(hub.usage.requests_7d || 0), sub: "≈ " + (hub.usage.est_tokens_7d || 0) + " tokens" },
                            { title: "Computer actions today", val: String(hub.usage.computer_actions_24h || 0), sub: "Every action is logged" }
                        ]
                        delegate: Rectangle {
                            required property var modelData
                            Layout.fillWidth: true
                            implicitHeight: 76
                            radius: Theme.radius
                            color: Theme.c.surface
                            ColumnLayout {
                                anchors.fill: parent
                                anchors.margins: 12
                                spacing: 2
                                Text { text: modelData.title; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm }
                                Text { text: modelData.val; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: 22; font.weight: Font.DemiBold }
                                Text { text: modelData.sub; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs }
                            }
                        }
                    }
                }

                SectionTitle { title: "Tools"; note: "Each runs in the panel with progress" }

                GridLayout {
                    Layout.fillWidth: true
                    columns: 2
                    rowSpacing: 4
                    columnSpacing: 8
                    Repeater {
                        model: [
                            { icon: "󰓅", label: "Score Computer Pilot models", argv: ["obuntu-computer", "bench", "--apply"], title: "Computer Pilot benchmark" },
                            { icon: "󰍬", label: "Voice Pilot",                 argv: ["obuntu-computer", "voice"],            title: "Voice Pilot" },
                            { icon: "󰍉", label: "Find newer local models",      argv: ["obuntu-ai", "discover"],               title: "Discover local models" },
                            { icon: "󰾆", label: "Benchmark this hardware",      argv: ["obuntu-ai", "benchmark"],              title: "Benchmark local models" },
                            { icon: "󰒓", label: "Set up local AI",              argv: ["obuntu-ai", "setup-local"],            title: "Set up local AI" },
                            { icon: "󰚩", label: "Claude Code on local models",  argv: ["obuntu-ai", "agents", "local", "claude"], title: "Claude Code (Ollama)" },
                            { icon: "󰒍", label: "Share Obuntu tools with agents", argv: ["obuntu-ai", "agents", "sync-mcp"],   title: "Sync Obuntu MCP" },
                            { icon: "󰄬", label: "Computer control self-check",  argv: ["obuntu-computer", "doctor"],           title: "Computer control check" }
                        ]
                        delegate: ObRow {
                            required property var modelData
                            Layout.fillWidth: true
                            icon: modelData.icon
                            label: modelData.label
                            chevron: true
                            onClicked: hub.runArgvInTerm(modelData.title, modelData.argv)
                        }
                    }
                }
                Item { Layout.fillHeight: true }
            }

            // Footer
            RowLayout {
                Layout.fillWidth: true
                Layout.fillHeight: false
                spacing: 8
                ObButton {
                    kind: "secondary"; icon: "󰍹"; text: "Computer Pilot"
                    onClicked: { hub.open = false; Quickshell.execDetached(["obuntu-ai", "overlay", "@ "]); }
                }
                ObButton {
                    kind: "secondary"; icon: "󰍬"; text: "Voice Pilot"
                    onClicked: { hub.open = false; Quickshell.execDetached(["obuntu-computer", "voice"]); }
                }
                Item { Layout.fillWidth: true }
                Text {
                    text: "Super+Ctrl+X  ·  Esc to close"
                    color: Theme.c.muted
                    font.family: Theme.font
                    font.pixelSize: Theme.textXs
                }
            }
        }
    }
}
