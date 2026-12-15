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
    }

    function openHub() {
        hub.open = true;
        hub.statusToast = "";
        hub.statusKind = "info";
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
        if (a0 === "obuntu-ai" && a1 === "policy")
            return { argv: ["pkexec", "/usr/local/bin/obuntu-ai", "policy", a2], opts: { doneHint: "AI policy set to " + a2 + "." } };
        if (a0 === "obuntu-ai" && a1 === "connect") {
            if (!a2) return null;
            const p = (hub.providers || []).find(x => x.id === a2) || {};
            // CLI agents that install per-user: install with progress in the panel, then sign in
            if (p.kind === "subscription" && !p.installed && p.install_item && p.install_item !== "ollama" && ["antigravity", "opencode", "cursor-cli", "kiro-cli"].indexOf(p.install_item) >= 0)
                return { argv: ["/usr/local/bin/obuntu-install-item", p.install_item],
                         opts: { doneHint: "Installed. Click " + (p.label || a2) + " again to sign in." } };
            if (a2 === "ollama")
                return { argv: ["bash", "-c", "command -v ollama >/dev/null || pkexec /usr/local/bin/obuntu-install-item ollama; obuntu-ai connect ollama --non-interactive"] };
            if (p.kind === "api" && a2 !== "custom")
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

    function activeBadgeLabel(m) {
        const roles = m.active_roles || [];
        if (roles.length >= 2) return "[Active]";
        if (roles.indexOf("computer") >= 0) return "[Planner]";
        if (roles.indexOf("grounder") >= 0) return "[Grounder]";
        if (m.active) return "[Active]";
        if (m.engine === "ollama") return m.installed ? "[Use]" : "[Pull]";
        return "[Serve]";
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

    Item {
        id: keyCatcher
        focus: hub.open
        Keys.onEscapePressed: hub.open = false
    }

    MouseArea {
        anchors.fill: parent
        onClicked: hub.open = false
    }

    Rectangle {
        id: card
        width: Math.min(780, Math.max(480, parent.width - 40))
        height: Math.min(570, Math.max(380, parent.height - 60))
        anchors.centerIn: parent
        radius: 2
        color: hub.theme.bg
        border.color: hub.theme.accent
        border.width: 1

        MouseArea { anchors.fill: parent }

        ColumnLayout {
            anchors.fill: parent
            anchors.margins: 14
            spacing: 10

            // Header bar: Title + Policy badge + Rust core badge + Controls
            RowLayout {
                Layout.fillWidth: true
                spacing: 8

                Text {
                    text: "✦ OBUNTU AI HUB"
                    color: hub.theme.cyan
                    font.family: "JetBrains Mono"
                    font.pixelSize: 14
                    font.bold: true
                }

                Rectangle {
                    radius: 2
                    color: hub.theme.surface
                    border.color: hub.policy.mode === "local" ? hub.theme.green : hub.theme.yellow
                    border.width: 1
                    implicitWidth: polTxt.implicitWidth + 12
                    implicitHeight: 20
                    Text {
                        id: polTxt
                        anchors.centerIn: parent
                        text: "POLICY: " + (hub.policy.mode || "local").toUpperCase() + (hub.policy.redact_pii ? " · PII" : "")
                        color: hub.policy.mode === "local" ? hub.theme.green : hub.theme.yellow
                        font.family: "JetBrains Mono"
                        font.pixelSize: 10
                        font.bold: true
                    }
                    MouseArea {
                        anchors.fill: parent
                        cursorShape: Qt.PointingHandCursor
                        onClicked: {
                            const next = hub.policy.mode === "local" ? "hybrid" : "local";
                            hub.runArgvInTerm("Switch AI Policy", ["obuntu-ai", "policy", next]);
                        }
                    }
                }

                Rectangle {
                    radius: 2
                    color: hub.theme.surface
                    border.color: (hub.modelCatalog.tools && hub.modelCatalog.tools.waypilot_core) ? hub.theme.cyan : hub.theme.border
                    border.width: 1
                    implicitWidth: wpTxt.implicitWidth + 10
                    implicitHeight: 20
                    Text {
                        id: wpTxt
                        anchors.centerIn: parent
                        text: (hub.modelCatalog.tools && hub.modelCatalog.tools.waypilot_core) ? "⚡ RUST CORE" : "PY FALLBACK"
                        color: (hub.modelCatalog.tools && hub.modelCatalog.tools.waypilot_core) ? hub.theme.cyan : hub.theme.muted
                        font.family: "JetBrains Mono"
                        font.pixelSize: 10
                        font.bold: !!(hub.modelCatalog.tools && hub.modelCatalog.tools.waypilot_core)
                    }
                }

                Item { Layout.fillWidth: true }

                Text {
                    text: "[Refresh]"
                    color: hub.theme.muted
                    font.family: "JetBrains Mono"
                    font.pixelSize: 11
                    MouseArea {
                        anchors.fill: parent
                        cursorShape: Qt.PointingHandCursor
                        onClicked: hub.refresh()
                    }
                }

                Text {
                    text: "[×]"
                    color: hub.theme.muted
                    font.family: "JetBrains Mono"
                    font.pixelSize: 12
                    MouseArea {
                        anchors.fill: parent
                        cursorShape: Qt.PointingHandCursor
                        onClicked: hub.open = false
                    }
                }
            }

            // Tab bar (4 native tabs)
            RowLayout {
                Layout.fillWidth: true
                spacing: 14

                Repeater {
                    model: [
                        { id: "providers", label: "Providers & Subs" },
                        { id: "models",    label: (hub.modelCatalog.models && hub.modelCatalog.models.length > 0) ? ("GUI Models (" + hub.modelCatalog.models.length + ")") : "GUI Models" },
                        { id: "routes",    label: "Task Routing" },
                        { id: "usage",     label: "Usage & Tools" }
                    ]
                    delegate: Text {
                        required property var modelData
                        text: (hub.activeTab === modelData.id ? "▸ " : "  ") + modelData.label
                        color: hub.activeTab === modelData.id ? hub.theme.cyan : hub.theme.muted
                        font.family: "JetBrains Mono"
                        font.pixelSize: 12
                        font.bold: hub.activeTab === modelData.id
                        MouseArea {
                            anchors.fill: parent
                            cursorShape: Qt.PointingHandCursor
                            onClicked: hub.activeTab = modelData.id
                        }
                    }
                }
                Item { Layout.fillWidth: true }
            }

            Rectangle { Layout.fillWidth: true; height: 1; color: hub.theme.border }

            // TAB 1: Providers & Subscriptions
            ListView {
                Layout.fillWidth: true
                Layout.fillHeight: true
                visible: hub.activeTab === "providers"
                clip: true
                spacing: 4
                model: hub.providers

                delegate: Rectangle {
                    required property var modelData
                    width: ListView.view ? ListView.view.width : 0
                    height: 36
                    radius: 2
                    color: ma.containsMouse ? hub.theme.surface : "transparent"
                    border.color: modelData.ready ? hub.theme.border : "transparent"
                    border.width: 1

                    RowLayout {
                        anchors.fill: parent
                        anchors.leftMargin: 8
                        anchors.rightMargin: 8
                        spacing: 10

                        Text {
                            text: modelData.ready ? "●" : (modelData.configured ? "◐" : "○")
                            color: modelData.ready ? hub.theme.green : (modelData.configured ? hub.theme.yellow : hub.theme.muted)
                            font.family: "JetBrains Mono"
                            font.pixelSize: 12
                        }

                        Text {
                            Layout.preferredWidth: 120
                            text: modelData.id
                            color: hub.theme.fg
                            font.family: "JetBrains Mono"
                            font.pixelSize: 12
                            font.bold: modelData.ready
                            elide: Text.ElideRight
                        }

                        Text {
                            Layout.preferredWidth: 88
                            text: modelData.kind === "subscription" ? "SUBSCRIPTION" : (modelData.kind === "local" ? "LOCAL" : "API")
                            color: modelData.kind === "local" ? hub.theme.green : (modelData.kind === "subscription" ? hub.theme.cyan : hub.theme.accent)
                            font.family: "JetBrains Mono"
                            font.pixelSize: 10
                        }

                        Text {
                            Layout.fillWidth: true
                            text: modelData.detail || modelData.model || ""
                            color: hub.theme.muted
                            font.family: "JetBrains Mono"
                            font.pixelSize: 11
                            elide: Text.ElideRight
                        }

                        Text {
                            text: modelData.ready ? "[Test]" : "[Connect]"
                            color: modelData.ready ? hub.theme.cyan : hub.theme.accent
                            font.family: "JetBrains Mono"
                            font.pixelSize: 11
                            font.bold: true
                        }
                    }

                    MouseArea {
                        id: ma
                        anchors.fill: parent
                        hoverEnabled: true
                        cursorShape: Qt.PointingHandCursor
                        onClicked: {
                            if (modelData.ready) {
                                hub.runArgvInTerm("Test " + modelData.id, ["obuntu-ai", "test", modelData.id]);
                            } else {
                                hub.runArgvInTerm("Connect " + modelData.id, ["obuntu-ai", "connect", modelData.id]);
                            }
                        }
                    }
                }
            }

            // TAB 2: Native Open-Source Computer-Use & GUI-Grounding Models
            ColumnLayout {
                Layout.fillWidth: true
                Layout.fillHeight: true
                visible: hub.activeTab === "models"
                spacing: 8

                // Hardware fit & filter bar
                RowLayout {
                    Layout.fillWidth: true
                    spacing: 8

                    Text {
                        Layout.fillWidth: true
                        text: {
                            const hw = hub.modelCatalog.hardware || {};
                            return (hw.gpu_name || "CPU") + " (" + (hw.vram_gb || 0) + "G VRAM · " + (hw.ram_gb || 0) + "G RAM) · Tier: " + String(hw.recommended_tier || "light").toUpperCase();
                        }
                        color: hub.theme.muted
                        font.family: "JetBrains Mono"
                        font.pixelSize: 11
                        elide: Text.ElideRight
                    }

                    Repeater {
                        model: [
                            { id: "all",         label: "All" },
                            { id: "recommended", label: "Best Fit" },
                            { id: "ollama",      label: "Ollama" },
                            { id: "hf",          label: "HF GGUF" }
                        ]
                        delegate: Rectangle {
                            required property var modelData
                            radius: 2
                            color: hub.modelFilter === modelData.id ? hub.theme.surface : "transparent"
                            border.color: hub.modelFilter === modelData.id ? hub.theme.cyan : hub.theme.border
                            border.width: 1
                            implicitWidth: fTxt.implicitWidth + 12
                            implicitHeight: 22
                            Text {
                                id: fTxt
                                anchors.centerIn: parent
                                text: modelData.label
                                color: hub.modelFilter === modelData.id ? hub.theme.cyan : hub.theme.muted
                                font.family: "JetBrains Mono"
                                font.pixelSize: 10
                                font.bold: hub.modelFilter === modelData.id
                            }
                            MouseArea {
                                anchors.fill: parent
                                cursorShape: Qt.PointingHandCursor
                                onClicked: hub.modelFilter = modelData.id
                            }
                        }
                    }
                }

                // Inline activation feedback banner (info / ok / error)
                Text {
                    visible: hub.statusToast !== ""
                    Layout.fillWidth: true
                    text: (hub.statusKind === "ok" ? "✓ " : (hub.statusKind === "error" ? "✗ " : "◌ ")) + hub.statusToast
                    color: hub.statusKind === "ok" ? hub.theme.green : (hub.statusKind === "error" ? hub.theme.red : hub.theme.cyan)
                    font.family: "JetBrains Mono"
                    font.pixelSize: 11
                    elide: Text.ElideRight
                }

                Text {
                    visible: hub.filteredModels.length === 0
                    Layout.fillWidth: true
                    Layout.topMargin: 18
                    horizontalAlignment: Text.AlignHCenter
                    text: "No models match this filter — switch to All to browse all open-source options."
                    color: hub.theme.muted
                    font.family: "JetBrains Mono"
                    font.pixelSize: 11
                }

                ListView {
                    visible: hub.filteredModels.length > 0
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    clip: true
                    spacing: 4
                    model: hub.filteredModels

                    delegate: Rectangle {
                        required property var modelData
                        width: ListView.view ? ListView.view.width : 0
                        height: 46
                        radius: 2
                        color: mMa.containsMouse ? hub.theme.surface : "transparent"
                        border.color: modelData.active ? hub.theme.green : ((modelData.fit || "").indexOf("RECOMMENDED") >= 0 ? hub.theme.border : "transparent")
                        border.width: 1

                        RowLayout {
                            anchors.fill: parent
                            anchors.leftMargin: 8
                            anchors.rightMargin: 8
                            spacing: 8

                            Text {
                                text: modelData.active ? "●" : (modelData.installed ? "●" : ((modelData.fit || "").indexOf("RECOMMENDED") >= 0 ? "◐" : "○"))
                                color: modelData.active ? hub.theme.green : (modelData.installed ? hub.theme.cyan : ((modelData.fit || "").indexOf("RECOMMENDED") >= 0 ? hub.theme.accent : hub.theme.muted))
                                font.family: "JetBrains Mono"
                                font.pixelSize: 12
                            }

                            ColumnLayout {
                                Layout.fillWidth: true
                                Layout.minimumWidth: 0
                                spacing: 1

                                RowLayout {
                                    Layout.fillWidth: true
                                    Layout.minimumWidth: 0
                                    spacing: 8
                                    Text {
                                        Layout.fillWidth: true
                                        Layout.minimumWidth: 80
                                        Layout.maximumWidth: 270
                                        text: modelData.name
                                        color: hub.theme.fg
                                        font.family: "JetBrains Mono"
                                        font.pixelSize: 11
                                        font.bold: modelData.active || modelData.installed || ((modelData.fit || "").indexOf("RECOMMENDED") >= 0)
                                        elide: Text.ElideRight
                                    }
                                    Text {
                                        text: modelData.engine === "ollama" ? ("OLLAMA · " + modelData.pull) : ("HF GGUF · " + modelData.license)
                                        color: modelData.engine === "ollama" ? hub.theme.green : hub.theme.cyan
                                        font.family: "JetBrains Mono"
                                        font.pixelSize: 10
                                    }
                                    Text {
                                        text: modelData.size_gb + "GB · " + (modelData.vision ? "VISION" : "AT-SPI")
                                        color: hub.theme.muted
                                        font.family: "JetBrains Mono"
                                        font.pixelSize: 10
                                    }
                                    Item { Layout.fillWidth: true }
                                }

                                Text {
                                    Layout.fillWidth: true
                                    text: modelData.recommended_for || ""
                                    color: hub.theme.muted
                                    font.family: "JetBrains Mono"
                                    font.pixelSize: 10
                                    elide: Text.ElideRight
                                }
                            }

                            Text {
                                text: modelData.fit || ""
                                color: {
                                    const f = modelData.fit || "";
                                    if (f.indexOf("RECOMMENDED") >= 0) return hub.theme.green;
                                    if (f === "FITS GPU") return hub.theme.cyan;
                                    if (f.indexOf("HYBRID") >= 0 || f === "CPU ONLY") return hub.theme.yellow;
                                    return hub.theme.muted;
                                }
                                font.family: "JetBrains Mono"
                                font.pixelSize: 10
                                font.bold: (modelData.fit || "").indexOf("RECOMMENDED") >= 0
                            }

                            Text {
                                Layout.preferredWidth: 74
                                horizontalAlignment: Text.AlignRight
                                text: hub.activeBadgeLabel(modelData)
                                color: modelData.active ? hub.theme.green : (modelData.installed ? hub.theme.cyan : hub.theme.accent)
                                font.family: "JetBrains Mono"
                                font.pixelSize: 11
                                font.bold: true
                            }
                        }

                        MouseArea {
                            id: mMa
                            anchors.fill: parent
                            hoverEnabled: true
                            cursorShape: Qt.PointingHandCursor
                            onClicked: {
                                if (modelData.engine === "ollama") {
                                    if (modelData.installed) {
                                        hub.activateInstalledModel(modelData.id);
                                    } else {
                                        hub.runArgvInTerm("Pull " + modelData.pull, ["obuntu-computer", "models", "--pull", modelData.id]);
                                    }
                                } else {
                                    hub.runArgvInTerm("Serve " + modelData.id, ["obuntu-computer", "models", "--serve", modelData.id]);
                                }
                            }
                        }
                    }
                }
            }

            // TAB 3: Task Routing ("Best model for the job")
            ColumnLayout {
                Layout.fillWidth: true
                Layout.fillHeight: true
                visible: hub.activeTab === "routes"
                spacing: 8

                Text {
                    text: "Assign the best local, subscription, or API model to each task role:"
                    color: hub.theme.muted
                    font.family: "JetBrains Mono"
                    font.pixelSize: 11
                }

                Repeater {
                    model: [
                        { role: "default",  desc: "General assistant & Super+A overlay" },
                        { role: "fast",     desc: "Low-latency quick answers & shell commands" },
                        { role: "smart",    desc: "Complex reasoning & system triage" },
                        { role: "code",     desc: "Code refactoring & scaffolding" },
                        { role: "vision",   desc: "Screen understanding & visual extraction" },
                        { role: "computer", desc: "Desktop computer control planner (works with local text models!)" },
                        { role: "grounder", desc: "Optional local vision specialist for unlabeled icons/canvases" }
                    ]
                    delegate: Rectangle {
                        required property var modelData
                        Layout.fillWidth: true
                        height: 38
                        radius: 2
                        color: rMa.containsMouse ? hub.theme.surface : "transparent"
                        border.color: hub.theme.border
                        border.width: 1

                        RowLayout {
                            anchors.fill: parent
                            anchors.leftMargin: 10
                            anchors.rightMargin: 10
                            spacing: 10

                            Text {
                                Layout.preferredWidth: 85
                                text: modelData.role
                                color: hub.theme.cyan
                                font.family: "JetBrains Mono"
                                font.pixelSize: 12
                                font.bold: true
                            }
                            Text {
                                Layout.fillWidth: true
                                text: modelData.desc
                                color: hub.theme.muted
                                font.family: "JetBrains Mono"
                                font.pixelSize: 11
                                elide: Text.ElideRight
                            }
                            Text {
                                Layout.maximumWidth: 240
                                elide: Text.ElideRight
                                text: hub.routes[modelData.role] || "auto"
                                color: hub.theme.fg
                                font.family: "JetBrains Mono"
                                font.pixelSize: 11
                                font.bold: true
                            }
                        }

                        MouseArea {
                            id: rMa
                            anchors.fill: parent
                            hoverEnabled: true
                            cursorShape: Qt.PointingHandCursor
                            onClicked: hub.runArgvInTerm(
                                "Route " + modelData.role,
                                ["bash", "-lc", "obuntu-ai route; echo; read -rp \"Set route for $1 (e.g. ollama:qwen3-vl:8b, claude-sub, or auto): \" v; [[ -n \"$v\" ]] && obuntu-ai route -- \"$1\" \"$v\"", "_", modelData.role]
                            )
                        }
                    }
                }
                Item { Layout.fillHeight: true }
            }

            // TAB 4: Usage & Local Tools
            ColumnLayout {
                Layout.fillWidth: true
                Layout.fillHeight: true
                visible: hub.activeTab === "usage"
                spacing: 10

                RowLayout {
                    Layout.fillWidth: true
                    spacing: 10

                    Repeater {
                        model: [
                            { title: "24h AI Requests", val: String(hub.usage.requests_24h || 0), sub: "~" + (hub.usage.est_tokens_24h || 0) + " est. tokens" },
                            { title: "7d AI Requests",  val: String(hub.usage.requests_7d || 0),  sub: "~" + (hub.usage.est_tokens_7d || 0) + " est. tokens" },
                            { title: "24h Computer Ops", val: String(hub.usage.computer_actions_24h || 0), sub: "Audited desktop actions" }
                        ]
                        delegate: Rectangle {
                            required property var modelData
                            Layout.fillWidth: true
                            height: 66
                            radius: 2
                            color: hub.theme.surface
                            border.color: hub.theme.border
                            border.width: 1
                            ColumnLayout {
                                anchors.fill: parent
                                anchors.margins: 8
                                spacing: 2
                                Text { text: modelData.title; color: hub.theme.muted; font.family: "JetBrains Mono"; font.pixelSize: 10 }
                                Text { text: modelData.val; color: hub.theme.cyan; font.family: "JetBrains Mono"; font.pixelSize: 18; font.bold: true }
                                Text { text: modelData.sub; color: hub.theme.muted; font.family: "JetBrains Mono"; font.pixelSize: 10 }
                            }
                        }
                    }
                }

                Text {
                    text: "Quick Local & Agent Tools:"
                    color: hub.theme.fg
                    font.family: "JetBrains Mono"
                    font.pixelSize: 12
                    font.bold: true
                }

                GridLayout {
                    Layout.fillWidth: true
                    columns: 2
                    rowSpacing: 8
                    columnSpacing: 8

                    Repeater {
                        model: [
                            { label: "Score Computer Pilot Models",     argv: ["obuntu-computer", "bench", "--apply"], title: "Computer Pilot Benchmark" },
                            { label: "Voice Pilot (OpenWhisper)",       argv: ["obuntu-computer", "voice"],            title: "Voice Computer Pilot" },
                            { label: "Discover Latest Local Models",    argv: ["obuntu-ai", "discover"],               title: "Discover Local Models" },
                            { label: "Benchmark Local Hardware",        argv: ["obuntu-ai", "benchmark"],              title: "Benchmark Local Models" },
                            { label: "Optimize Local Assistant + Pilot", argv: ["obuntu-ai", "setup-local"],           title: "Setup Local AI & Pilot" },
                            { label: "Run Claude Code on Local Ollama", argv: ["obuntu-ai", "agents", "local", "claude"], title: "Local Claude Code (Ollama)" },
                            { label: "Sync MCP into All AI Agents",     argv: ["obuntu-ai", "agents", "sync-mcp"],     title: "Sync Obuntu MCP" },
                            { label: "Computer Control Self-Check",     argv: ["obuntu-computer", "doctor"],           title: "Obuntu Computer Doctor" }
                        ]
                        delegate: Rectangle {
                            required property var modelData
                            Layout.fillWidth: true
                            height: 36
                            radius: 2
                            color: toolMa.containsMouse ? hub.theme.surface : "transparent"
                            border.color: hub.theme.border
                            border.width: 1
                            Text {
                                anchors.centerIn: parent
                                text: modelData.label
                                color: toolMa.containsMouse ? hub.theme.cyan : hub.theme.fg
                                font.family: "JetBrains Mono"
                                font.pixelSize: 11
                            }
                            MouseArea {
                                id: toolMa
                                anchors.fill: parent
                                hoverEnabled: true
                                cursorShape: Qt.PointingHandCursor
                                onClicked: hub.runArgvInTerm(modelData.title, modelData.argv)
                            }
                        }
                    }
                }

                Item { Layout.fillHeight: true }
            }

            Rectangle { Layout.fillWidth: true; height: 1; color: hub.theme.border }

            // Footer action strip
            RowLayout {
                Layout.fillWidth: true
                spacing: 14

                Text {
                    text: "[+ Connect Provider]"
                    color: hub.theme.green
                    font.family: "JetBrains Mono"
                    font.pixelSize: 11
                    font.bold: true
                    MouseArea {
                        anchors.fill: parent
                        cursorShape: Qt.PointingHandCursor
                        onClicked: hub.runArgvInTerm("Connect AI Provider", ["obuntu-ai", "connect"])
                    }
                }

                Text {
                    text: "[Computer Pilot (@)]"
                    color: hub.theme.cyan
                    font.family: "JetBrains Mono"
                    font.pixelSize: 11
                    font.bold: true
                    MouseArea {
                        anchors.fill: parent
                        cursorShape: Qt.PointingHandCursor
                        onClicked: {
                            hub.open = false;
                            Quickshell.execDetached(["obuntu-ai", "overlay", "@ "]);
                        }
                    }
                }

                Text {
                    text: "[Voice Pilot]"
                    color: hub.theme.accent
                    font.family: "JetBrains Mono"
                    font.pixelSize: 11
                    font.bold: true
                    MouseArea {
                        anchors.fill: parent
                        cursorShape: Qt.PointingHandCursor
                        onClicked: {
                            hub.open = false;
                            Quickshell.execDetached(["obuntu-computer", "voice"]);
                        }
                    }
                }

                Text {
                    text: "[Terminal Hub]"
                    color: hub.theme.muted
                    font.family: "JetBrains Mono"
                    font.pixelSize: 11
                    MouseArea {
                        anchors.fill: parent
                        cursorShape: Qt.PointingHandCursor
                        onClicked: {
                            hub.open = false;
                            Quickshell.execDetached(["obuntu-ai", "panel", "--tui"]);
                        }
                    }
                }

                Item { Layout.fillWidth: true }

                Text {
                    text: "Super+Ctrl+X · Esc to close"
                    color: hub.theme.muted
                    font.family: "JetBrains Mono"
                    font.pixelSize: 10
                }
            }
        }
    }
}
