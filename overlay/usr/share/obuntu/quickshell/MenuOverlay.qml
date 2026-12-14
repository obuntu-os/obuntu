import Quickshell
import Quickshell.Wayland
import Quickshell.Io
import QtQuick
import QtQuick.Layouts

// Native Obuntu Command Palette Overlay (Go... / <- Setup... / <- Install...)
// Inline prefixes (0 MB extra daemon RAM):
//   ? <question>   -> Instant Local AI (AiOverlay)
//   ! <task>       -> Safe AI Shell Command (AiOverlay)
//   = <expr>       -> Instant Calculator (Enter copies result)
//   / <name>       -> Quick File Search in $HOME (Enter opens file)
PanelWindow {
    id: overlay
    required property var theme
    signal askAiRequested(string query)

    property bool open: false
    property string currentMenuId: "root"
    property string query: ""
    property int selectedIndex: 0
    property var menuData: ({})
    property var fileResults: []

    readonly property string trimmedQuery: overlay.query.trim()
    readonly property bool aiPrefixActive: trimmedQuery.startsWith("?") || trimmedQuery.startsWith("!") || trimmedQuery.startsWith("@")
    readonly property bool calcPrefixActive: trimmedQuery.startsWith("=")
    readonly property bool filePrefixActive: trimmedQuery.startsWith("/")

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

    FileView {
        id: menuJsonFile
        path: "/usr/share/obuntu/menu/obuntu-menu.json"
        watchChanges: true
        onFileChanged: reload()
        onLoaded: {
            try {
                const parsed = JSON.parse(text());
                if (parsed && parsed.menus) overlay.menuData = parsed.menus;
            } catch (e) {}
        }
    }

    FileView {
        id: triggerFile
        path: "/tmp/obuntu-qs-menu.trigger"
        watchChanges: true
        onFileChanged: reload()
        onLoaded: {
            try {
                const msg = JSON.parse(text());
                if (msg && msg.menu) {
                    if (overlay.open && overlay.currentMenuId === msg.menu) {
                        overlay.open = false;
                    } else {
                        overlay.currentMenuId = overlay.menuData[msg.menu] ? msg.menu : "root";
                        overlay.query = "";
                        overlay.fileResults = [];
                        overlay.selectedIndex = 0;
                        overlay.open = true;
                        searchInput.forceActiveFocus();
                    }
                }
            } catch (e) {}
        }
    }

    // On-demand home file search (only runs while typing "/ <term>")
    Timer {
        id: fileSearchDebounce
        interval: 150
        repeat: false
        onTriggered: {
            const term = overlay.trimmedQuery.slice(1).trim();
            if (term.length < 2) {
                overlay.fileResults = [];
                return;
            }
            fileSearchProc.command = [
                "bash", "-lc",
                "if command -v fdfind >/dev/null 2>&1; then fdfind --max-depth 5 --max-results 10 --ignore-case -- " +
                JSON.stringify(term) + " \"$HOME\" 2>/dev/null; else find \"$HOME\" -maxdepth 4 -iname " +
                JSON.stringify("*" + term + "*") + " 2>/dev/null | head -n 10; fi"
            ];
            fileSearchProc.running = true;
        }
    }

    Process {
        id: fileSearchProc
        stdout: StdioCollector {
            onStreamFinished: {
                const lines = this.text.trim().split("\n").filter(s => s.length > 0);
                const home = Quickshell.env("HOME") || "";
                overlay.fileResults = lines.map(p => ({
                    id: "__file__",
                    icon: "󰈙",
                    label: home && p.startsWith(home) ? ("~" + p.slice(home.length)) : p,
                    filepath: p
                }));
                overlay.selectedIndex = 0;
            }
        }
    }

    function safeCalc(expr) {
        // Strict arithmetic-only evaluator (digits, operators, parens, decimals, spaces)
        const clean = expr.replace(/\s+/g, "");
        if (!clean || !/^[0-9+\-*/().%^]+$/.test(clean)) return "";
        try {
            const jsExpr = clean.replace(/\^/g, "**");
            const val = Function('"use strict"; return (' + jsExpr + ');')();
            if (typeof val === "number" && isFinite(val)) {
                return Number.isInteger(val) ? String(val) : String(Number(val.toFixed(6)));
            }
        } catch (e) {}
        return "";
    }

    function currentNode() {
        return overlay.menuData[overlay.currentMenuId] || { title: "Go...", items: [] };
    }

    function filteredItems() {
        const q = overlay.trimmedQuery;
        if (q.startsWith("?") || q.startsWith("!") || q.startsWith("@")) {
            const isGuide = q.startsWith("@@");
            const isPilot = q.startsWith("@") && !isGuide;
            const icon = isGuide ? "◈" : (isPilot ? "@" : (q.startsWith("!") ? "!" : "✦"));
            const prefix = isGuide ? "Visual Guide: " : (isPilot ? "Computer Pilot: " : (q.startsWith("!") ? "AI Command: " : "Ask AI: "));
            return [{
                id: "__ai__",
                icon: icon,
                label: prefix + (q.replace(/^([?!]|@@?)/, "").trim() || "...")
            }];
        }
        if (q.startsWith("=")) {
            const expr = q.slice(1).trim();
            const res = safeCalc(expr);
            return [{
                id: "__calc__",
                icon: "󰃬",
                label: res ? (expr + " = " + res + "   (Enter to copy)") : "Type maths e.g. = 240 * 1.2",
                value: res
            }];
        }
        if (q.startsWith("/")) {
            if (q.slice(1).trim().length < 2) {
                return [{ id: "__hint__", icon: "󰍉", label: "Type 2+ chars to search files in ~..." }];
            }
            return overlay.fileResults.length > 0
                ? overlay.fileResults
                : [{ id: "__hint__", icon: "󰍉", label: "No matching files..." }];
        }

        const node = currentNode();
        const items = node.items || [];
        const ql = q.toLowerCase();
        if (!ql) return items;
        const matches = [];
        for (const key in overlay.menuData) {
            const m = overlay.menuData[key];
            for (const it of (m.items || [])) {
                if ((it.label || "").toLowerCase().indexOf(ql) >= 0) {
                    matches.push(it);
                }
            }
        }
        return matches;
    }

    function activateItem(it) {
        if (overlay.aiPrefixActive || (it && it.id === "__ai__")) {
            const q = overlay.trimmedQuery;
            overlay.open = false;
            overlay.askAiRequested(q);
            return;
        }
        if (it && it.id === "__calc__") {
            if (it.value) {
                Quickshell.execDetached(["bash", "-lc", "printf %s " + JSON.stringify(it.value) + " | wl-copy && notify-send -a Obuntu 'Calculator' " + JSON.stringify("Copied: " + it.value)]);
                overlay.open = false;
            }
            return;
        }
        if (it && it.id === "__file__" && it.filepath) {
            overlay.open = false;
            Quickshell.execDetached(["xdg-open", it.filepath]);
            return;
        }
        if (!it || it.id === "__hint__") return;
        if (it.submenu && overlay.menuData[it.submenu]) {
            overlay.currentMenuId = it.submenu;
            overlay.query = "";
            overlay.selectedIndex = 0;
        } else if (it.action) {
            overlay.open = false;
            Quickshell.execDetached(["bash", "-lc", it.action]);
        }
    }

    function goBack() {
        const node = currentNode();
        if (overlay.query.length > 0) {
            overlay.query = "";
            overlay.fileResults = [];
            overlay.selectedIndex = 0;
        } else if (node.parent) {
            overlay.currentMenuId = node.parent;
            overlay.selectedIndex = 0;
        } else {
            overlay.open = false;
        }
    }

    MouseArea {
        anchors.fill: parent
        onClicked: overlay.open = false
    }

    // Crisp obsidian command card (thin 1px border, sharp 2px radius)
    Rectangle {
        id: card
        width: overlay.filePrefixActive ? 460 : 350
        height: Math.min(540, 88 + Math.max(1, filteredItems().length) * 40)
        anchors.centerIn: parent
        radius: 2
        color: overlay.theme.bg
        border.color: overlay.aiPrefixActive ? overlay.theme.cyan : (overlay.calcPrefixActive ? overlay.theme.green : overlay.theme.border)
        border.width: 1

        MouseArea { anchors.fill: parent }

        ColumnLayout {
            anchors.fill: parent
            anchors.margins: 12
            spacing: 6

            RowLayout {
                Layout.fillWidth: true
                spacing: 6

                Text {
                    visible: !!overlay.currentNode().parent
                    text: "←"
                    color: overlay.theme.muted
                    font.pixelSize: 13
                    MouseArea {
                        anchors.fill: parent
                        onClicked: overlay.goBack()
                    }
                }

                TextInput {
                    id: searchInput
                    Layout.fillWidth: true
                    text: overlay.query
                    color: overlay.theme.fg
                    font.family: "JetBrains Mono"
                    font.pixelSize: 14
                    clip: true
                    onTextChanged: {
                        overlay.query = text;
                        overlay.selectedIndex = 0;
                        if (text.trim().startsWith("/")) {
                            fileSearchDebounce.restart();
                        }
                    }
                    Keys.onEscapePressed: overlay.open = false
                    // Keys has no backspacePressed signal; catch it in onPressed.
                    Keys.onPressed: event => {
                        if (event.key === Qt.Key_Backspace && text.length === 0) {
                            overlay.goBack();
                            event.accepted = true;
                        }
                    }
                    Keys.onUpPressed: {
                        const n = overlay.filteredItems().length;
                        if (n > 0) overlay.selectedIndex = (overlay.selectedIndex - 1 + n) % n;
                    }
                    Keys.onDownPressed: {
                        const n = overlay.filteredItems().length;
                        if (n > 0) overlay.selectedIndex = (overlay.selectedIndex + 1) % n;
                    }
                    Keys.onReturnPressed: overlay.activateItem(overlay.filteredItems()[overlay.selectedIndex])
                    Keys.onRightPressed: {
                        const it = overlay.filteredItems()[overlay.selectedIndex];
                        if (it && it.submenu) overlay.activateItem(it);
                    }
                    Keys.onLeftPressed: {
                        if (text.length === 0) overlay.goBack();
                    }

                    Text {
                        anchors.fill: parent
                        verticalAlignment: Text.AlignVCenter
                        text: overlay.currentNode().title || "Go..."
                        color: overlay.theme.muted
                        font.family: "JetBrains Mono"
                        font.pixelSize: 14
                        visible: searchInput.text.length === 0
                    }
                }
            }

            ListView {
                id: listView
                Layout.fillWidth: true
                Layout.fillHeight: true
                clip: true
                spacing: 2
                model: overlay.filteredItems()
                currentIndex: overlay.selectedIndex

                delegate: Rectangle {
                    required property var modelData
                    required property int index
                    readonly property bool isSelected: index === overlay.selectedIndex

                    width: listView.width
                    height: 36
                    radius: 2
                    color: isSelected ? overlay.theme.surface : "transparent"

                    RowLayout {
                        anchors.fill: parent
                        anchors.leftMargin: 10
                        anchors.rightMargin: 10
                        spacing: 10

                        Text {
                            text: modelData.icon || "•"
                            color: isSelected ? overlay.theme.cyan : overlay.theme.fg
                            font.family: "JetBrains Mono"
                            font.pixelSize: 14
                        }

                        Text {
                            Layout.fillWidth: true
                            text: modelData.label || ""
                            color: isSelected ? overlay.theme.cyan : overlay.theme.fg
                            font.family: "JetBrains Mono"
                            font.pixelSize: 14
                            elide: Text.ElideRight
                        }

                        Text {
                            visible: !!modelData.submenu
                            text: "›"
                            color: isSelected ? overlay.theme.cyan : overlay.theme.muted
                            font.pixelSize: 15
                        }
                    }

                    MouseArea {
                        anchors.fill: parent
                        hoverEnabled: true
                        onEntered: overlay.selectedIndex = index
                        onClicked: overlay.activateItem(modelData)
                    }
                }
            }

            // Ultra-subtle footer hint for inline tools
            Text {
                Layout.fillWidth: true
                text: "? ai   ! cmd   @ pilot   = calc   / files"
                color: overlay.theme.muted
                font.family: "JetBrains Mono"
                font.pixelSize: 10
                horizontalAlignment: Text.AlignRight
            }
        }
    }
}
