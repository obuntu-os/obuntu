import Quickshell
import Quickshell.Wayland
import Quickshell.Io
import QtQuick
import QtQuick.Layouts

// Native Obuntu AI Hub Dashboard (Super+Ctrl+X / `obuntu-ai panel`)
// Displays Local Engines, Subscriptions (Claude/ChatGPT/Gemini/OpenCode/Copilot),
// Direct APIs (keyring-backed), Task Routing, Local Usage Stats & Computer Control.
// 0 MB extra daemon RAM; fetches state only when opened.
PanelWindow {
    id: hub
    required property var theme

    property bool open: false
    property string activeTab: "providers" // providers | routes | usage
    property var policy: ({ mode: "local", allow_cloud_providers: false, allow_subscriptions: false, redact_pii: true })
    property var providers: []
    property var routes: ({})
    property var usage: ({ requests_24h: 0, requests_7d: 0, est_tokens_24h: 0, est_tokens_7d: 0, computer_actions_24h: 0, by_provider: ({}) })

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

    function refresh() {
        provProc.running = true;
        usageProc.running = true;
    }

    function openHub() {
        hub.open = true;
        hub.refresh();
        keyCatcher.forceActiveFocus();
    }

    function runInTerm(title, cmd) {
        hub.open = false;
        Quickshell.execDetached([
            "footclient", "--app-id=obuntu-float", "--title=" + title,
            "--", "bash", "-lc", cmd + "; echo; read -rp 'Press Enter...'"
        ]);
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
        width: 720
        height: 540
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

            // Header bar: Title + Policy badge + Quick Policy Switch
            RowLayout {
                Layout.fillWidth: true
                spacing: 10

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
                    implicitWidth: polTxt.implicitWidth + 14
                    implicitHeight: 20
                    Text {
                        id: polTxt
                        anchors.centerIn: parent
                        text: "POLICY: " + (hub.policy.mode || "local").toUpperCase() + (hub.policy.redact_pii ? " · PII REDACT" : "")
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
                            hub.runInTerm("Switch AI Policy", "obuntu-ai policy " + next);
                        }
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

            // Tab bar
            RowLayout {
                Layout.fillWidth: true
                spacing: 14

                Repeater {
                    model: [
                        { id: "providers", label: "Providers & Subscriptions" },
                        { id: "routes", label: "Task Routing" },
                        { id: "usage", label: "Usage & Local Models" }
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
                    width: ListView.view.width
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
                            Layout.preferredWidth: 112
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
                                hub.runInTerm("Test " + modelData.id, "obuntu-ai test " + modelData.id);
                            } else {
                                hub.runInTerm("Connect " + modelData.id, "obuntu-ai connect " + modelData.id);
                            }
                        }
                    }
                }
            }

            // TAB 2: Task Routing ("Best model for the job")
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
                            onClicked: hub.runInTerm(
                                "Route " + modelData.role,
                                "obuntu-ai route; echo; read -rp 'Set route for " + modelData.role + " (e.g. ollama:qwen3:8b, claude-sub, anthropic:claude-sonnet-4-5, or auto): ' v; [[ -n \"$v\" ]] && obuntu-ai route " + modelData.role + " \"$v\""
                            )
                        }
                    }
                }
                Item { Layout.fillHeight: true }
            }

            // TAB 3: Usage & Local Models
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
                            { label: "Open-Source GUI Models (Ollama/HF)", cmd: "obuntu-computer models --pick", title: "Open-Source Computer-Use Models" },
                            { label: "Discover Latest Local Models", cmd: "obuntu-ai discover", title: "Discover Local Models" },
                            { label: "Benchmark Local Hardware", cmd: "obuntu-ai benchmark", title: "Benchmark Local Models" },
                            { label: "Score Computer Pilot Models", cmd: "obuntu-computer bench --apply", title: "Computer Pilot Benchmark" },
                            { label: "Optimize Local Assistant + Pilot", cmd: "obuntu-ai setup-local", title: "Setup Local AI & Pilot" },
                            { label: "Run Claude Code on Local Ollama", cmd: "obuntu-ai agents local claude", title: "Local Claude Code (Ollama)" },
                            { label: "Sync MCP into All AI Agents", cmd: "obuntu-ai agents sync-mcp", title: "Sync Obuntu MCP" },
                            { label: "Computer Control Self-Check", cmd: "obuntu-computer doctor", title: "Obuntu Computer Doctor" },
                            { label: "Voice Pilot (OpenWhisper)", cmd: "obuntu-computer voice", title: "Voice Computer Pilot" },
                            { label: "Launch CDP AI Browser", cmd: "obuntu-computer browser launch", title: "CDP AI Browser" }
                        ]
                        delegate: Rectangle {
                            required property var modelData
                            Layout.fillWidth: true
                            height: 32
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
                                onClicked: hub.runInTerm(modelData.title, modelData.cmd)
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
                        onClicked: hub.runInTerm("Connect AI Provider", "obuntu-ai connect")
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
