import Quickshell
import Quickshell.Wayland
import Quickshell.Io
import Quickshell.Hyprland
import QtQuick
import QtQuick.Layouts
import qs.controls
import qs.theme

// Native Obuntu Clipboard History & Safe Taildrop Sharing Overlay (Super+Ctrl+V / `obuntu-clipboard pick`).
// - RAM-only cliphist history with literal text preview (Text.PlainText) and image thumbnails
// - Automatic local CE+ secret/PII detection (text + offline OCR) with 45s auto-expiry & Privacy Shield
// - Inline Taildrop peer picker drawer (online peers first, offline labeled, explicit guard on sensitive items)
// - RAM-only incoming Taildrop clipboard recovery banner (masked when sensitive)
PanelWindow {
    id: overlay

    property bool open: false
    property string query: ""
    property var entries: []
    property int selectedIndex: 0
    property var inbox: []
    property string pasteInto: ""          // Super+V: window that gets the picked entry; "" = only copy
    property bool pasteWhenLoaded: false
    property int downBeforeLoad: 0         // Down pressed before the list is there: applied when it is

    // Current preview state
    property var currentPreview: null
    property bool previewLoading: false
    property string requestedPreviewId: ""
    property bool previewRevealed: false
    property int ttlElapsedSec: 0

    // Sub-views inside the right pane
    property bool peerDrawerOpen: false
    property var peers: []
    property bool peersLoading: false
    property string peersError: ""
    property int peerIndex: 0
    property bool redactBeforeSend: true
    property bool imageSendConfirmed: false
    property bool sendBusy: false

    property bool qrMode: false
    property bool qrLoading: false
    property string qrPath: ""
    property string qrError: ""
    property int qrSeq: 0

    // Transient status feedback inside the overlay
    property string statusMessage: ""
    property string statusTone: "ok"   // ok | warn | bad

    readonly property var filteredEntries: {
        const q = overlay.query.trim().toLowerCase();
        if (!q) return overlay.entries;
        return overlay.entries.filter(e =>
            String(e.summary || "").toLowerCase().indexOf(q) >= 0 ||
            String(e.mime || "").toLowerCase().indexOf(q) >= 0 ||
            String(e.size_hint || "").toLowerCase().indexOf(q) >= 0
        );
    }

    readonly property var selectedEntry: (overlay.selectedIndex >= 0 && overlay.selectedIndex < overlay.filteredEntries.length)
        ? overlay.filteredEntries[overlay.selectedIndex] : null
    readonly property string selectedId: overlay.selectedEntry ? String(overlay.selectedEntry.id || "") : ""
    readonly property bool selectedIsText: !!overlay.selectedEntry && overlay.selectedEntry.kind === "text"
    readonly property var secretMatches: (overlay.currentPreview && overlay.currentPreview.id === overlay.selectedId && overlay.currentPreview.secret_matches)
        ? overlay.currentPreview.secret_matches : []
    readonly property var detectedCategories: {
        const out = [];
        const addAll = arr => {
            if (!Array.isArray(arr)) return;
            for (let i = 0; i < arr.length; i++) {
                const v = String(arr[i] || "");
                if (v && out.indexOf(v) < 0) out.push(v);
            }
        };
        addAll(overlay.secretMatches);
        if (overlay.selectedEntry) addAll(overlay.selectedEntry.secret_categories);
        return out;
    }
    readonly property bool hasDetectedSecrets: overlay.detectedCategories.length > 0
        || (!!overlay.selectedEntry && !!overlay.selectedEntry.has_secrets)
        || (!!overlay.currentPreview && overlay.currentPreview.id === overlay.selectedId && !!overlay.currentPreview.has_secrets)
    readonly property string selectedSecretSource: {
        if (overlay.currentPreview && overlay.currentPreview.id === overlay.selectedId && overlay.currentPreview.secret_source)
            return String(overlay.currentPreview.secret_source);
        if (overlay.selectedEntry && overlay.selectedEntry.secret_source)
            return String(overlay.selectedEntry.secret_source);
        return "";
    }
    readonly property int selectedRemainingTtl: {
        const r = overlay.remainingTtl(overlay.selectedEntry);
        if (r >= 0) return r;
        if (overlay.currentPreview && overlay.currentPreview.id === overlay.selectedId
            && overlay.currentPreview.expires_in_sec !== null && overlay.currentPreview.expires_in_sec !== undefined) {
            return Math.max(0, Number(overlay.currentPreview.expires_in_sec) - overlay.ttlElapsedSec);
        }
        return -1;
    }
    readonly property bool hasExpiringEntries: {
        for (let i = 0; i < overlay.entries.length; i++) {
            const e = overlay.entries[i];
            if (e && e.expires_in_sec !== null && e.expires_in_sec !== undefined) return true;
        }
        return false;
    }
    readonly property bool previewShielded: overlay.hasDetectedSecrets && !overlay.previewRevealed
    readonly property bool selectedIsSensitiveImage: !overlay.selectedIsText && overlay.hasDetectedSecrets
    readonly property bool peerButtonsEnabled: !overlay.sendBusy && (!overlay.selectedIsSensitiveImage || overlay.imageSendConfirmed)

    visible: overlay.open
    anchors { top: true; bottom: true; left: true; right: true }
    color: "transparent"
    WlrLayershell.layer: WlrLayer.Overlay
    WlrLayershell.namespace: "obuntu-clipboard"
    WlrLayershell.exclusionMode: ExclusionMode.Ignore
    WlrLayershell.keyboardFocus: dismiss.focusMode

    // ---------- Public API (called by shell.qml IpcHandler) ----------
    function remainingTtl(entry) {
        if (!entry || entry.expires_in_sec === null || entry.expires_in_sec === undefined) return -1;
        return Math.max(0, Number(entry.expires_in_sec) - overlay.ttlElapsedSec);
    }

    function show() {
        if (FocusGuard.locked) return;
        if (dismiss.justClosed(overlay.screen)) return;
        overlay.query = "";
        overlay.selectedIndex = 0;
        overlay.currentPreview = null;
        overlay.previewRevealed = false;
        overlay.ttlElapsedSec = 0;
        overlay.peerDrawerOpen = false;
        overlay.imageSendConfirmed = false;
        overlay.qrMode = false;
        overlay.qrPath = "";
        overlay.qrError = "";
        overlay.statusMessage = "";
        overlay.open = true;
        overlay.pruneAndRefresh();
        focusTimer.restart();
    }

    // Super+V: pick an entry and it goes straight into the window you were typing in (`pasteInto` = its Hyprland address).
    // Pressed again while open, it pastes the selected entry, so Super+V twice pastes the newest one.
    function showForPaste(address) {
        if (overlay.open) {
            if (overlay.pasteInto) overlay.copySelected();
            else overlay.close();
            return;
        }
        overlay.entries = [];                  // never paste from the list of last time while the new one loads
        overlay.show();
        overlay.pasteInto = overlay.open ? String(address || "") : "";
        overlay.pasteWhenLoaded = false;
        overlay.downBeforeLoad = 0;
    }

    function close() {
        overlay.open = false;
        overlay.pasteInto = "";
        overlay.pasteWhenLoaded = false;
        overlay.previewRevealed = false;
        overlay.peerDrawerOpen = false;
        overlay.imageSendConfirmed = false;
        overlay.qrMode = false;
        overlay.statusMessage = "";
    }

    function toggle() {
        if (overlay.open) overlay.close();
        else overlay.show();
    }

    function flashStatus(msg, tone) {
        overlay.statusMessage = msg || "";
        overlay.statusTone = tone || "ok";
        if (msg) statusTimer.restart();
    }

    function formatBytes(n) {
        const b = Number(n || 0);
        if (b < 1024) return b + " B";
        if (b < 1048576) return (b / 1024).toFixed(1) + " KiB";
        return (b / 1048576).toFixed(1) + " MiB";
    }

    function pruneAndRefresh() {
        if (pruneProc.running) pruneProc.running = false;
        pruneProc.command = ["obuntu-clipboard", "prune", "--json"];
        pruneProc.running = true;
    }

    function refreshAll() {
        overlay.refreshHistory();
        overlay.refreshInbox();
    }

    function refreshHistory() {
        if (listProc.running) listProc.running = false;
        listProc.command = ["obuntu-clipboard", "list", "--json"];
        listProc.running = true;
    }

    function refreshInbox() {
        if (inboxProc.running) inboxProc.running = false;
        inboxProc.command = ["obuntu-clipboard", "inbox", "--json"];
        inboxProc.running = true;
    }

    function schedulePreview() {
        if (!overlay.open) return;
        const id = overlay.selectedId;
        if (!id) {
            overlay.currentPreview = null;
            overlay.previewLoading = false;
            return;
        }
        overlay.requestedPreviewId = id;
        previewDebounce.restart();
    }

    function runPreviewNow() {
        const id = overlay.requestedPreviewId;
        if (!overlay.open || !id) return;
        if (previewProc.running) return;
        overlay.previewLoading = true;
        previewProc.targetId = id;
        previewProc.command = ["obuntu-clipboard", "preview", id, "--json"];
        previewProc.running = true;
    }

    function copySelected() {
        if (!overlay.selectedId) {
            overlay.pasteWhenLoaded = overlay.pasteInto !== "" && overlay.entries.length === 0;   // Super+V twice, faster than the list
            return;
        }
        actionProc.mode = "copy";
        actionProc.command = ["obuntu-clipboard", "copy", overlay.selectedId, "--json"];
        actionProc.running = true;
    }

    function deleteSelected() {
        if (!overlay.selectedId) return;
        actionProc.mode = "delete";
        actionProc.command = ["obuntu-clipboard", "delete", overlay.selectedId, "--json"];
        actionProc.running = true;
    }

    function redactSelected() {
        if (!overlay.selectedId || !overlay.selectedIsText) return;
        actionProc.mode = "redact";
        actionProc.command = ["obuntu-clipboard", "redact-entry", overlay.selectedId, "--json"];
        actionProc.running = true;
    }

    function showQrSelected() {
        if (!overlay.selectedId || !overlay.selectedIsText) return;
        overlay.peerDrawerOpen = false;
        overlay.qrMode = true;
        overlay.qrLoading = true;
        overlay.qrError = "";
        qrProc.command = ["obuntu-clipboard", "qr", overlay.selectedId, "--json"];
        qrProc.running = true;
    }

    function wipeAll() {
        actionProc.mode = "wipe";
        actionProc.command = ["obuntu-clipboard", "wipe"];
        actionProc.running = true;
    }

    function openPeerDrawer() {
        if (!overlay.selectedId) return;
        overlay.qrMode = false;
        overlay.peerDrawerOpen = true;
        overlay.redactBeforeSend = overlay.hasDetectedSecrets;
        overlay.imageSendConfirmed = false;
        overlay.peerIndex = 0;
        overlay.peersLoading = true;
        overlay.peersError = "";
        if (targetsProc.running) targetsProc.running = false;
        targetsProc.command = ["obuntu-clipboard", "targets", "--json"];
        targetsProc.running = true;
    }

    function sendToPeer(peerObj) {
        if (!peerObj || !peerObj.address || !overlay.selectedId || !overlay.peerButtonsEnabled) return;
        overlay.sendBusy = true;
        const cmd = ["obuntu-clipboard", "send", "--id", overlay.selectedId, "--peer", String(peerObj.address), "--json"];
        if (overlay.selectedIsText && overlay.hasDetectedSecrets) {
            if (overlay.redactBeforeSend) cmd.push("--redact");
            else cmd.push("--allow-secrets");
        } else if (overlay.selectedIsSensitiveImage && overlay.imageSendConfirmed) {
            cmd.push("--allow-secrets");
        }
        sendProc.peerName = String(peerObj.name || peerObj.address);
        sendProc.command = cmd;
        sendProc.running = true;
    }

    function putInbox(name) {
        if (!name) return;
        inboxActionProc.mode = "put";
        inboxActionProc.command = ["obuntu-clipboard", "put", String(name), "--json"];
        inboxActionProc.running = true;
    }

    function dismissInbox(name) {
        if (!name) return;
        inboxActionProc.mode = "dismiss";
        inboxActionProc.command = ["obuntu-clipboard", "dismiss", String(name), "--json"];
        inboxActionProc.running = true;
    }

    function handleKey(ev, fromSearchInput) {
        const cleanMods = ev.modifiers & ~Qt.KeypadModifier;
        const isReturn = ev.key === Qt.Key_Return || ev.key === Qt.Key_Enter;

        if (ev.key === Qt.Key_Escape) {
            if (overlay.peerDrawerOpen) { overlay.peerDrawerOpen = false; focusTimer.restart(); }
            else if (overlay.qrMode) { overlay.qrMode = false; focusTimer.restart(); }
            else dismiss.dismiss("escape");
            ev.accepted = true;
            return;
        }
        if (ev.key === Qt.Key_Down) {
            if (overlay.peerDrawerOpen) {
                if (overlay.peers.length > 0) overlay.peerIndex = Math.min(overlay.peers.length - 1, overlay.peerIndex + 1);
            } else if (overlay.filteredEntries.length > 0) {
                overlay.selectedIndex = Math.min(overlay.filteredEntries.length - 1, overlay.selectedIndex + 1);
                historyList.positionViewAtIndex(overlay.selectedIndex, ListView.Contain);
            } else if (overlay.pasteInto && overlay.entries.length === 0) {
                overlay.downBeforeLoad += 1;
            }
            ev.accepted = true;
            return;
        }
        if (ev.key === Qt.Key_Up) {
            if (overlay.peerDrawerOpen) {
                if (overlay.peers.length > 0) overlay.peerIndex = Math.max(0, overlay.peerIndex - 1);
            } else if (overlay.filteredEntries.length > 0) {
                overlay.selectedIndex = Math.max(0, overlay.selectedIndex - 1);
                historyList.positionViewAtIndex(overlay.selectedIndex, ListView.Contain);
            }
            ev.accepted = true;
            return;
        }
        if (isReturn && cleanMods === Qt.ControlModifier) {
            if (overlay.peerDrawerOpen) {
                const p = overlay.peers[overlay.peerIndex];
                if (p && p.online && overlay.peerButtonsEnabled) overlay.sendToPeer(p);
            } else {
                overlay.openPeerDrawer();
            }
            ev.accepted = true;
            return;
        }
        if (isReturn && cleanMods === Qt.NoModifier) {
            if (overlay.peerDrawerOpen) {
                const p = overlay.peers[overlay.peerIndex];
                if (p && p.online && overlay.peerButtonsEnabled) overlay.sendToPeer(p);
            } else {
                overlay.copySelected();
            }
            ev.accepted = true;
            return;
        }
        if (cleanMods === Qt.ControlModifier && ev.key === Qt.Key_R) {
            overlay.redactSelected();
            ev.accepted = true;
            return;
        }
        if (cleanMods === Qt.ControlModifier && ev.key === Qt.Key_Q) {
            overlay.showQrSelected();
            ev.accepted = true;
            return;
        }
        if (cleanMods === (Qt.ControlModifier | Qt.ShiftModifier) && ev.key === Qt.Key_Delete) {
            overlay.wipeAll();
            ev.accepted = true;
            return;
        }
        if (cleanMods === Qt.NoModifier && ev.key === Qt.Key_Delete && (!fromSearchInput || overlay.query.length === 0)) {
            overlay.deleteSelected();
            ev.accepted = true;
            return;
        }
    }

    onQueryChanged: {
        overlay.selectedIndex = 0;
        overlay.previewRevealed = false;
        overlay.schedulePreview();
    }
    onSelectedIdChanged: {
        overlay.previewRevealed = false;
        overlay.imageSendConfirmed = false;
        overlay.qrMode = false;
        overlay.peerDrawerOpen = false;
        overlay.schedulePreview();
    }

    // ---------- Timers & Processes ----------
    Timer { id: focusTimer; interval: 40; onTriggered: if (overlay.open) searchField.input.forceActiveFocus() }
    Timer { id: previewDebounce; interval: 45; onTriggered: overlay.runPreviewNow() }
    Timer { id: statusTimer; interval: 2800; onTriggered: overlay.statusMessage = "" }
    Timer {
        id: ttlTimer
        interval: 1000
        repeat: true
        running: overlay.open && overlay.hasExpiringEntries
        onTriggered: {
            overlay.ttlElapsedSec += 1;
            for (let i = 0; i < overlay.entries.length; i++) {
                const e = overlay.entries[i];
                if (e && e.expires_in_sec !== null && e.expires_in_sec !== undefined) {
                    if (Number(e.expires_in_sec) - overlay.ttlElapsedSec <= 0) {
                        overlay.pruneAndRefresh();
                        return;
                    }
                }
            }
        }
    }

    Process {
        id: pruneProc
        onExited: if (overlay.open) overlay.refreshAll()
    }

    Process {
        id: listProc
        stdout: StdioCollector {
            onStreamFinished: {
                try {
                    const parsed = JSON.parse(this.text || "[]");
                    if (Array.isArray(parsed)) {
                        overlay.ttlElapsedSec = 0;
                        overlay.entries = parsed;
                        if (overlay.selectedIndex >= overlay.filteredEntries.length)
                            overlay.selectedIndex = Math.max(0, overlay.filteredEntries.length - 1);
                        if (overlay.downBeforeLoad > 0) {
                            overlay.selectedIndex = Math.max(0, Math.min(overlay.filteredEntries.length - 1, overlay.downBeforeLoad));
                            overlay.downBeforeLoad = 0;
                        }
                        overlay.schedulePreview();
                        if (overlay.pasteWhenLoaded) {
                            overlay.pasteWhenLoaded = false;
                            overlay.copySelected();
                        }
                    }
                } catch (e) {
                    overlay.entries = [];
                }
            }
        }
    }

    Process {
        id: inboxProc
        stdout: StdioCollector {
            onStreamFinished: {
                try {
                    const parsed = JSON.parse(this.text || "[]");
                    overlay.inbox = Array.isArray(parsed) ? parsed : [];
                } catch (e) {
                    overlay.inbox = [];
                }
            }
        }
    }

    Process {
        id: previewProc
        property string targetId: ""
        stdout: StdioCollector {
            onStreamFinished: {
                overlay.previewLoading = false;
                try {
                    const parsed = JSON.parse(this.text || "{}");
                    if (parsed && parsed.ok && String(parsed.id || "") === overlay.selectedId) {
                        overlay.currentPreview = parsed;
                        if (overlay.peerDrawerOpen && parsed.secret_matches && parsed.secret_matches.length > 0)
                            overlay.redactBeforeSend = true;
                    }
                } catch (e) {}
            }
        }
        onExited: {
            overlay.previewLoading = false;
            if (overlay.open && overlay.requestedPreviewId && overlay.requestedPreviewId !== previewProc.targetId) {
                overlay.runPreviewNow();
            }
        }
    }

    Process {
        id: targetsProc
        stdout: StdioCollector {
            onStreamFinished: {
                overlay.peersLoading = false;
                try {
                    const parsed = JSON.parse(this.text || "{}");
                    if (parsed && parsed.ok) {
                        overlay.peers = Array.isArray(parsed.peers) ? parsed.peers : [];
                        overlay.peersError = overlay.peers.length === 0 ? "No Taildrop peers found on your tailnet." : "";
                    } else {
                        overlay.peers = [];
                        overlay.peersError = (parsed && parsed.error) || "Tailscale is not connected.";
                    }
                } catch (e) {
                    overlay.peers = [];
                    overlay.peersError = "Could not query Taildrop targets.";
                }
            }
        }
        onExited: overlay.peersLoading = false
    }

    Process {
        id: sendProc
        property string peerName: ""
        stdout: StdioCollector {
            onStreamFinished: {
                overlay.sendBusy = false;
                try {
                    const parsed = JSON.parse(this.text || "{}");
                    if (parsed && parsed.ok) {
                        overlay.peerDrawerOpen = false;
                        const detail = parsed.redacted_count > 0
                            ? ("Sent redacted clipboard to " + sendProc.peerName)
                            : ("Sent to " + sendProc.peerName);
                        overlay.flashStatus(detail, "ok");
                    } else {
                        overlay.flashStatus((parsed && parsed.error) || "Taildrop send failed", "bad");
                    }
                } catch (e) {
                    overlay.flashStatus("Taildrop send failed", "bad");
                }
            }
        }
        onExited: overlay.sendBusy = false
    }

    Process {
        id: qrProc
        stdout: StdioCollector {
            onStreamFinished: {
                overlay.qrLoading = false;
                try {
                    const parsed = JSON.parse(this.text || "{}");
                    if (parsed && parsed.ok && parsed.path) {
                        overlay.qrSeq += 1;
                        overlay.qrPath = String(parsed.path);
                        overlay.qrError = "";
                    } else {
                        overlay.qrPath = "";
                        overlay.qrError = (parsed && parsed.error) || "Could not generate QR code.";
                    }
                } catch (e) {
                    overlay.qrPath = "";
                    overlay.qrError = "Could not generate QR code.";
                }
            }
        }
        onExited: overlay.qrLoading = false
    }

    Process { id: pasteProc }

    Process {
        id: actionProc
        property string mode: ""
        stdout: StdioCollector {
            onStreamFinished: {
                const m = actionProc.mode;
                if (m === "copy") {
                    const target = overlay.pasteInto;
                    let ok = true;
                    try { ok = JSON.parse(this.text || "{}").ok !== false; } catch (e) {}
                    overlay.close();
                    if (target && ok) {
                        pasteProc.command = ["obuntu-clipboard", "paste-into", target];
                        pasteProc.running = true;
                    }
                } else if (m === "delete") {
                    overlay.flashStatus("Removed entry", "ok");
                    overlay.refreshHistory();
                } else if (m === "redact") {
                    try {
                        const parsed = JSON.parse(this.text || "{}");
                        if (parsed && parsed.changed) overlay.flashStatus("Copied redacted text (" + parsed.count + " stripped)", "ok");
                        else overlay.flashStatus("No secrets found to redact", "warn");
                    } catch (e) {
                        overlay.flashStatus("Redaction complete", "ok");
                    }
                    overlay.refreshHistory();
                } else if (m === "wipe") {
                    overlay.entries = [];
                    overlay.inbox = [];
                    overlay.currentPreview = null;
                    overlay.flashStatus("Clipboard history and inbox wiped", "ok");
                }
            }
        }
    }

    Process {
        id: inboxActionProc
        property string mode: ""
        stdout: StdioCollector {
            onStreamFinished: {
                if (inboxActionProc.mode === "put") {
                    overlay.flashStatus("Copied incoming Taildrop to clipboard", "ok");
                } else {
                    overlay.flashStatus("Dismissed incoming Taildrop item", "ok");
                }
                overlay.refreshAll();
            }
        }
    }

    // ---------- Dismiss & Backdrop ----------
    MouseArea { anchors.fill: parent; onClicked: dismiss.dismiss("outside") }

    PopupDismiss {
        id: dismiss
        name: "ClipboardOverlay"
        active: overlay.open
        screen: overlay.screen
        backdrop: false
        windows: [overlay]
        onDismissed: overlay.close()
    }

    Rectangle { anchors.fill: parent; color: Theme.scrim }

    // ---------- Main Card ----------
    Rectangle {
        id: card
        width: Math.min(720, Math.max(480, overlay.width - Theme.space5 * 2))
        height: Math.min(480, Math.max(360, overlay.height - Theme.space5 * 2))
        anchors.centerIn: parent
        radius: Theme.panelRadius(Theme.radiusLg)
        color: Theme.panelBg
        border.width: 1
        border.color: Theme.panelBorder
        GlassRim { shadow: true }
        clip: true

        Keys.onPressed: ev => overlay.handleKey(ev, false)

        // Absorb clicks inside the card so they don't reach the backdrop MouseArea
        MouseArea { anchors.fill: parent }

        ColumnLayout {
            anchors.fill: parent
            anchors.margins: Theme.pad
            spacing: Theme.space2

            // ---- Top search bar ----
            RowLayout {
                Layout.fillWidth: true
                spacing: Theme.space2

                ObField {
                    id: searchField
                    Layout.fillWidth: true
                    icon: "󰍉"
                    placeholder: "Search clipboard history…"
                    accessibleName: "Search clipboard history"
                    text: overlay.query
                    onTextChanged: if (overlay.query !== text) overlay.query = text
                    input.Keys.onPressed: ev => overlay.handleKey(ev, true)
                }

                ObChip {
                    text: overlay.filteredEntries.length + (overlay.filteredEntries.length === 1 ? " item" : " items")
                    tone: "neutral"
                }
            }

            // ---- Optional Incoming Taildrop Recovery Banner ----
            Rectangle {
                id: inboxBanner
                visible: overlay.inbox.length > 0
                Layout.fillWidth: true
                implicitHeight: inboxRow.implicitHeight + Theme.space2 * 2
                radius: Theme.radiusMd
                color: Theme.alpha(Theme.c.accent, 0.12)
                border.width: 1
                border.color: Theme.alpha(Theme.c.accent, 0.4)

                readonly property var headItem: overlay.inbox.length > 0 ? overlay.inbox[0] : null

                RowLayout {
                    id: inboxRow
                    anchors.fill: parent
                    anchors.margins: Theme.space2
                    spacing: Theme.space2

                    Text {
                        text: inboxBanner.headItem && inboxBanner.headItem.kind === "image" ? "󰋩" : "󰅍"
                        color: Theme.c.accent
                        font.family: Theme.mono
                        font.pixelSize: Theme.icon
                    }

                    ColumnLayout {
                        Layout.fillWidth: true
                        spacing: 2

                        RowLayout {
                            Layout.fillWidth: true
                            spacing: Theme.space2
                            Text {
                                text: "Incoming Taildrop"
                                color: Theme.c.fg
                                font.family: Theme.font
                                font.pixelSize: Theme.textSm
                                font.weight: Font.DemiBold
                            }
                            Text {
                                text: inboxBanner.headItem ? String(inboxBanner.headItem.age_label || "") : ""
                                color: Theme.c.muted
                                font.family: Theme.font
                                font.pixelSize: Theme.textXs
                            }
                            ObChip {
                                visible: overlay.inbox.length > 1
                                text: "+" + (overlay.inbox.length - 1) + " more"
                                tone: "accent"
                            }
                        }

                        Text {
                            Layout.fillWidth: true
                            text: inboxBanner.headItem ? String(inboxBanner.headItem.preview || inboxBanner.headItem.name || "") : ""
                            textFormat: Text.PlainText
                            elide: Text.ElideRight
                            maximumLineCount: 1
                            color: Theme.c.fg
                            font.family: Theme.mono
                            font.pixelSize: Theme.textSm
                        }
                    }

                    ObButton {
                        text: "Put on clipboard"
                        kind: "primary"
                        onClicked: if (inboxBanner.headItem) overlay.putInbox(inboxBanner.headItem.name)
                    }

                    ObButton {
                        text: "Dismiss"
                        kind: "ghost"
                        onClicked: if (inboxBanner.headItem) overlay.dismissInbox(inboxBanner.headItem.name)
                    }
                }
            }

            // ---- Status Toast Strip (when active) ----
            Rectangle {
                visible: overlay.statusMessage.length > 0
                Layout.fillWidth: true
                implicitHeight: statusText.implicitHeight + Theme.space1 * 2
                radius: Theme.radiusSm
                color: overlay.statusTone === "bad" ? Theme.alpha(Theme.c.red, 0.16)
                     : overlay.statusTone === "warn" ? Theme.alpha(Theme.c.yellow, 0.16)
                     : Theme.alpha(Theme.c.green, 0.14)
                border.width: 1
                border.color: overlay.statusTone === "bad" ? Theme.c.red
                            : overlay.statusTone === "warn" ? Theme.c.yellow
                            : Theme.c.green

                Text {
                    id: statusText
                    anchors.fill: parent
                    anchors.leftMargin: Theme.space2
                    anchors.rightMargin: Theme.space2
                    verticalAlignment: Text.AlignVCenter
                    text: overlay.statusMessage
                    textFormat: Text.PlainText
                    elide: Text.ElideRight
                    color: overlay.statusTone === "bad" ? Theme.redText
                         : overlay.statusTone === "warn" ? Theme.yellowText
                         : Theme.greenText
                    font.family: Theme.font
                    font.pixelSize: Theme.textSm
                    font.weight: Font.Medium
                }
            }

            // ---- 2-Column Main Body ----
            RowLayout {
                Layout.fillWidth: true
                Layout.fillHeight: true
                spacing: Theme.space3

                // ---- Left Column: History List ----
                Rectangle {
                    Layout.preferredWidth: Math.round(card.width * 0.39)
                    Layout.fillHeight: true
                    radius: Theme.radius
                    color: Theme.c.surface
                    border.width: 1
                    border.color: Theme.c.border
                    clip: true

                    ListView {
                        id: historyList
                        anchors.fill: parent
                        anchors.margins: Theme.space1
                        spacing: 2
                        clip: true
                        model: overlay.filteredEntries
                        currentIndex: overlay.selectedIndex

                        delegate: Rectangle {
                            required property var modelData
                            required property int index
                            readonly property bool isSelected: index === overlay.selectedIndex

                            width: historyList.width
                            height: Theme.rowH
                            radius: Theme.radiusSm
                            color: isSelected ? Theme.alpha(Theme.c.accent, Theme.selectedAlpha)
                                 : rowMa.containsMouse ? Theme.alpha(Theme.c.fg, Theme.hoverAlpha)
                                 : "transparent"
                            border.width: isSelected ? 1 : 0
                            border.color: Theme.alpha(Theme.c.accent, 0.45)

                            Accessible.role: Accessible.ListItem
                            Accessible.name: modelData.has_secrets
                                ? String(modelData.summary || "Sensitive clipboard entry")
                                : String(modelData.summary || "")

                            RowLayout {
                                anchors.fill: parent
                                anchors.leftMargin: Theme.space2
                                anchors.rightMargin: Theme.space2
                                spacing: Theme.space2

                                Text {
                                    text: modelData.kind === "image" ? "󰋩" : "󰅍"
                                    color: isSelected ? Theme.c.accent : Theme.c.muted
                                    font.family: Theme.mono
                                    font.pixelSize: Theme.iconSm
                                }

                                Text {
                                    Layout.fillWidth: true
                                    text: String(modelData.summary || "").replace(/\s+/g, " ")
                                    textFormat: Text.PlainText
                                    elide: Text.ElideRight
                                    maximumLineCount: 1
                                    color: modelData.has_secrets ? Theme.yellowText : Theme.c.fg
                                    font.family: Theme.font
                                    font.pixelSize: Theme.textMd
                                    font.weight: isSelected ? Font.Medium : Font.Normal
                                }

                                // Live TTL countdown chip for expiring sensitive items
                                Rectangle {
                                    readonly property int remSec: overlay.remainingTtl(modelData)
                                    visible: !!modelData.has_secrets && remSec > 0
                                    implicitWidth: ttlRowLabel.implicitWidth + Theme.space2
                                    implicitHeight: 20
                                    radius: Theme.radiusXs
                                    color: Theme.alpha(Theme.c.yellow, 0.16)
                                    border.width: 1
                                    border.color: Theme.alpha(Theme.c.yellow, 0.4)
                                    Text {
                                        id: ttlRowLabel
                                        anchors.centerIn: parent
                                        text: parent.remSec + "s"
                                        textFormat: Text.PlainText
                                        color: Theme.yellowText
                                        font.family: Theme.mono
                                        font.pixelSize: Theme.textXs
                                        font.weight: Font.DemiBold
                                    }
                                }

                                // Subtle amber lock badge when secret/PII detected
                                Rectangle {
                                    visible: !!modelData.has_secrets
                                    implicitWidth: 20
                                    implicitHeight: 20
                                    radius: Theme.radiusXs
                                    color: Theme.alpha(Theme.c.yellow, 0.16)
                                    border.width: 1
                                    border.color: Theme.alpha(Theme.c.yellow, 0.4)
                                    Text {
                                        anchors.centerIn: parent
                                        text: "󰌾"
                                        color: Theme.yellowText
                                        font.family: Theme.mono
                                        font.pixelSize: Theme.textXs
                                    }
                                }
                            }

                            MouseArea {
                                id: rowMa
                                anchors.fill: parent
                                hoverEnabled: true
                                cursorShape: Qt.PointingHandCursor
                                onClicked: {
                                    overlay.selectedIndex = index;
                                    if (overlay.pasteInto) overlay.copySelected();
                                }
                                onDoubleClicked: {
                                    overlay.selectedIndex = index;
                                    overlay.copySelected();
                                }
                            }
                        }
                    }

                    // Empty history state
                    Column {
                        visible: overlay.filteredEntries.length === 0
                        anchors.centerIn: parent
                        spacing: Theme.space1
                        Text {
                            anchors.horizontalCenter: parent.horizontalCenter
                            text: "󰅍"
                            color: Theme.c.muted
                            font.family: Theme.mono
                            font.pixelSize: Theme.iconLg
                        }
                        Text {
                            anchors.horizontalCenter: parent.horizontalCenter
                            text: overlay.query.trim().length > 0 ? "No matching entries" : "Clipboard history is empty"
                            color: Theme.c.muted
                            font.family: Theme.font
                            font.pixelSize: Theme.textSm
                        }
                    }
                }

                // ---- Right Column: Preview / Inline Taildrop Peer Picker / QR View ----
                Rectangle {
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    radius: Theme.radius
                    color: Theme.c.surface
                    border.width: 1
                    border.color: Theme.c.border
                    clip: true

                    // ---- Mode 1: Inline Taildrop Peer Picker Drawer ----
                    ColumnLayout {
                        visible: overlay.peerDrawerOpen
                        anchors.fill: parent
                        anchors.margins: Theme.space3
                        spacing: Theme.space2

                        RowLayout {
                            Layout.fillWidth: true
                            Text {
                                Layout.fillWidth: true
                                text: "Send via Taildrop"
                                color: Theme.c.fg
                                font.family: Theme.font
                                font.pixelSize: Theme.textLg
                                font.weight: Font.DemiBold
                            }
                            ObButton {
                                text: "Back"
                                kind: "ghost"
                                onClicked: { overlay.peerDrawerOpen = false; focusTimer.restart(); }
                            }
                        }

                        // CE+ secret guard toggle above peer list when sensitive text detected
                        Rectangle {
                            visible: overlay.selectedIsText && overlay.hasDetectedSecrets
                            Layout.fillWidth: true
                            implicitHeight: secretGuardCol.implicitHeight + Theme.space2 * 2
                            radius: Theme.radiusMd
                            color: Theme.alpha(Theme.c.yellow, 0.14)
                            border.width: 1
                            border.color: Theme.alpha(Theme.c.yellow, 0.45)

                            ColumnLayout {
                                id: secretGuardCol
                                anchors.fill: parent
                                anchors.margins: Theme.space2
                                spacing: Theme.space1

                                RowLayout {
                                    Layout.fillWidth: true
                                    spacing: Theme.space2
                                    Text {
                                        text: "󰌾"
                                        color: Theme.yellowText
                                        font.family: Theme.mono
                                        font.pixelSize: Theme.iconSm
                                    }
                                    ColumnLayout {
                                        Layout.fillWidth: true
                                        spacing: 2
                                        Text {
                                            Layout.fillWidth: true
                                            text: "Redact secrets before sending"
                                            color: Theme.c.fg
                                            font.family: Theme.font
                                            font.pixelSize: Theme.textMd
                                            font.weight: Font.DemiBold
                                        }
                                        Text {
                                            Layout.fillWidth: true
                                            text: overlay.detectedCategories.length > 0
                                                ? ("Detected: " + overlay.detectedCategories.join(", "))
                                                : "Sensitive data detected in this entry"
                                            textFormat: Text.PlainText
                                            elide: Text.ElideRight
                                            color: Theme.yellowText
                                            font.family: Theme.font
                                            font.pixelSize: Theme.textXs
                                        }
                                    }
                                    ObToggle {
                                        checked: overlay.redactBeforeSend
                                        label: "Redact secrets before sending"
                                        onToggled: overlay.redactBeforeSend = !overlay.redactBeforeSend
                                    }
                                }
                            }
                        }

                        // CE+ explicit confirmation guard when OCR flagged secrets inside an image
                        Rectangle {
                            visible: overlay.selectedIsSensitiveImage
                            Layout.fillWidth: true
                            implicitHeight: imageGuardCol.implicitHeight + Theme.space2 * 2
                            radius: Theme.radiusMd
                            color: Theme.alpha(Theme.c.yellow, 0.14)
                            border.width: 1
                            border.color: Theme.alpha(Theme.c.yellow, 0.45)

                            ColumnLayout {
                                id: imageGuardCol
                                anchors.fill: parent
                                anchors.margins: Theme.space2
                                spacing: Theme.space1

                                RowLayout {
                                    Layout.fillWidth: true
                                    spacing: Theme.space2
                                    Text {
                                        text: "󰌾"
                                        color: Theme.yellowText
                                        font.family: Theme.mono
                                        font.pixelSize: Theme.iconSm
                                    }
                                    Text {
                                        Layout.fillWidth: true
                                        wrapMode: Text.WordWrap
                                        text: "OCR detected " + (overlay.detectedCategories.length > 0 ? overlay.detectedCategories.join(", ") : "sensitive data") + " inside this image"
                                        textFormat: Text.PlainText
                                        color: Theme.yellowText
                                        font.family: Theme.font
                                        font.pixelSize: Theme.textSm
                                        font.weight: Font.DemiBold
                                    }
                                }

                                RowLayout {
                                    Layout.fillWidth: true
                                    spacing: Theme.space2
                                    Text {
                                        Layout.fillWidth: true
                                        text: "I understand — send image anyway"
                                        textFormat: Text.PlainText
                                        color: Theme.c.fg
                                        font.family: Theme.font
                                        font.pixelSize: Theme.textSm
                                        MouseArea {
                                            anchors.fill: parent
                                            cursorShape: Qt.PointingHandCursor
                                            onClicked: overlay.imageSendConfirmed = !overlay.imageSendConfirmed
                                        }
                                    }
                                    ObToggle {
                                        checked: overlay.imageSendConfirmed
                                        label: "I understand — send image anyway"
                                        onToggled: overlay.imageSendConfirmed = !overlay.imageSendConfirmed
                                    }
                                }
                            }
                        }

                        // Loading or error state
                        Item {
                            visible: overlay.peersLoading || overlay.peersError.length > 0
                            Layout.fillWidth: true
                            Layout.fillHeight: true
                            Text {
                                anchors.centerIn: parent
                                width: parent.width - Theme.space4
                                horizontalAlignment: Text.AlignHCenter
                                wrapMode: Text.WordWrap
                                text: overlay.peersLoading ? "Looking for Taildrop peers…" : overlay.peersError
                                textFormat: Text.PlainText
                                color: overlay.peersLoading ? Theme.c.muted : Theme.yellowText
                                font.family: Theme.font
                                font.pixelSize: Theme.textMd
                            }
                        }

                        // Peer list
                        ListView {
                            id: peerList
                            visible: !overlay.peersLoading && overlay.peersError.length === 0
                            Layout.fillWidth: true
                            Layout.fillHeight: true
                            spacing: Theme.space1
                            clip: true
                            model: overlay.peers

                            delegate: Rectangle {
                                required property var modelData
                                required property int index
                                readonly property bool isOnline: !!modelData.online
                                readonly property bool canSend: isOnline && overlay.peerButtonsEnabled
                                readonly property bool isCur: index === overlay.peerIndex

                                width: peerList.width
                                height: Theme.rowH + Theme.space1
                                radius: Theme.radiusSm
                                opacity: canSend ? 1.0 : Theme.disabledOpacity
                                color: isCur && canSend ? Theme.alpha(Theme.c.accent, Theme.selectedAlpha)
                                     : peerMa.containsMouse && canSend ? Theme.alpha(Theme.c.fg, Theme.hoverAlpha)
                                     : Theme.c.bg
                                border.width: 1
                                border.color: isCur && canSend ? Theme.c.accent : Theme.c.border

                                RowLayout {
                                    anchors.fill: parent
                                    anchors.leftMargin: Theme.space2
                                    anchors.rightMargin: Theme.space2
                                    spacing: Theme.space2

                                    Rectangle {
                                        width: 8
                                        height: 8
                                        radius: width / 2
                                        color: isOnline ? Theme.c.green : Theme.c.muted
                                    }

                                    ColumnLayout {
                                        Layout.fillWidth: true
                                        spacing: 1
                                        Text {
                                            Layout.fillWidth: true
                                            text: String(modelData.name || modelData.address || "")
                                            textFormat: Text.PlainText
                                            elide: Text.ElideRight
                                            color: Theme.c.fg
                                            font.family: Theme.font
                                            font.pixelSize: Theme.textMd
                                            font.weight: Font.Medium
                                        }
                                        Text {
                                            Layout.fillWidth: true
                                            text: String(modelData.address || "")
                                            textFormat: Text.PlainText
                                            elide: Text.ElideRight
                                            color: Theme.c.muted
                                            font.family: Theme.mono
                                            font.pixelSize: Theme.textXs
                                        }
                                    }

                                    ObChip {
                                        text: isOnline ? "Online" : String(modelData.status || "Offline")
                                        tone: isOnline ? "ok" : "neutral"
                                    }
                                }

                                MouseArea {
                                    id: peerMa
                                    anchors.fill: parent
                                    enabled: canSend
                                    hoverEnabled: true
                                    cursorShape: canSend ? Qt.PointingHandCursor : Qt.ArrowCursor
                                    onClicked: {
                                        overlay.peerIndex = index;
                                        overlay.sendToPeer(modelData);
                                    }
                                }
                            }
                        }
                    }

                    // ---- Mode 2: Inline QR View ----
                    ColumnLayout {
                        visible: !overlay.peerDrawerOpen && overlay.qrMode
                        anchors.fill: parent
                        anchors.margins: Theme.space3
                        spacing: Theme.space2

                        RowLayout {
                            Layout.fillWidth: true
                            Text {
                                Layout.fillWidth: true
                                text: "QR Code"
                                color: Theme.c.fg
                                font.family: Theme.font
                                font.pixelSize: Theme.textLg
                                font.weight: Font.DemiBold
                            }
                            ObButton {
                                text: "Back"
                                kind: "ghost"
                                onClicked: { overlay.qrMode = false; focusTimer.restart(); }
                            }
                        }

                        Item {
                            Layout.fillWidth: true
                            Layout.fillHeight: true

                            Image {
                                visible: !overlay.qrLoading && overlay.qrPath.length > 0 && overlay.qrError.length === 0
                                anchors.centerIn: parent
                                width: Math.min(parent.width - Theme.space4, parent.height - Theme.space4, 240)
                                height: width
                                fillMode: Image.PreserveAspectFit
                                cache: false
                                source: overlay.qrPath ? ("file://" + overlay.qrPath + "?v=" + overlay.qrSeq) : ""
                            }

                            Text {
                                visible: overlay.qrLoading || overlay.qrError.length > 0
                                anchors.centerIn: parent
                                width: parent.width - Theme.space4
                                horizontalAlignment: Text.AlignHCenter
                                wrapMode: Text.WordWrap
                                text: overlay.qrLoading ? "Generating QR code…" : overlay.qrError
                                textFormat: Text.PlainText
                                color: overlay.qrLoading ? Theme.c.muted : Theme.redText
                                font.family: Theme.font
                                font.pixelSize: Theme.textMd
                            }
                        }
                    }

                    // ---- Mode 3: Default Entry Preview ----
                    ColumnLayout {
                        visible: !overlay.peerDrawerOpen && !overlay.qrMode
                        anchors.fill: parent
                        anchors.margins: Theme.space3
                        spacing: Theme.space2

                        // Amber secret warning strip on revealed preview
                        Rectangle {
                            visible: overlay.hasDetectedSecrets && !overlay.previewShielded
                            Layout.fillWidth: true
                            implicitHeight: warnRow.implicitHeight + Theme.space1 * 2
                            radius: Theme.radiusSm
                            color: Theme.alpha(Theme.c.yellow, 0.14)
                            border.width: 1
                            border.color: Theme.alpha(Theme.c.yellow, 0.4)

                            RowLayout {
                                id: warnRow
                                anchors.fill: parent
                                anchors.leftMargin: Theme.space2
                                anchors.rightMargin: Theme.space2
                                spacing: Theme.space2
                                Text {
                                    text: "󰌾"
                                    color: Theme.yellowText
                                    font.family: Theme.mono
                                    font.pixelSize: Theme.textSm
                                }
                                Text {
                                    Layout.fillWidth: true
                                    text: {
                                        const cats = overlay.detectedCategories.length > 0
                                            ? overlay.detectedCategories.join(", ")
                                            : "sensitive data";
                                        const ttl = overlay.selectedRemainingTtl;
                                        return ttl > 0
                                            ? ("Contains sensitive data: " + cats + " · auto-clears in " + ttl + "s")
                                            : ("Contains sensitive data: " + cats);
                                    }
                                    textFormat: Text.PlainText
                                    elide: Text.ElideRight
                                    color: Theme.yellowText
                                    font.family: Theme.font
                                    font.pixelSize: Theme.textSm
                                }
                            }
                        }

                        // CE+ Privacy Shield (hides sensitive text & OCR-flagged images until Reveal once)
                        Rectangle {
                            visible: !!overlay.currentPreview && overlay.previewShielded
                            Layout.fillWidth: true
                            Layout.fillHeight: true
                            radius: Theme.radiusMd
                            color: Theme.alpha(Theme.c.yellow, 0.08)
                            border.width: 1
                            border.color: Theme.alpha(Theme.c.yellow, 0.35)

                            ColumnLayout {
                                anchors.centerIn: parent
                                width: Math.min(parent.width - Theme.space4 * 2, 340)
                                spacing: Theme.space2

                                Text {
                                    Layout.alignment: Qt.AlignHCenter
                                    text: "󰌾"
                                    color: Theme.yellowText
                                    font.family: Theme.mono
                                    font.pixelSize: Theme.iconLg
                                }

                                Text {
                                    Layout.fillWidth: true
                                    horizontalAlignment: Text.AlignHCenter
                                    wrapMode: Text.WordWrap
                                    text: {
                                        const cats = overlay.detectedCategories.length > 0
                                            ? overlay.detectedCategories.join(", ")
                                            : "sensitive data";
                                        const ttl = overlay.selectedRemainingTtl;
                                        return ttl > 0
                                            ? ("Protected — " + cats + " detected · auto-clears in " + ttl + "s")
                                            : ("Protected — " + cats + " detected");
                                    }
                                    textFormat: Text.PlainText
                                    color: Theme.c.fg
                                    font.family: Theme.font
                                    font.pixelSize: Theme.textMd
                                    font.weight: Font.DemiBold
                                }

                                Text {
                                    Layout.fillWidth: true
                                    horizontalAlignment: Text.AlignHCenter
                                    wrapMode: Text.WordWrap
                                    text: overlay.selectedSecretSource === "ocr"
                                        ? "Local offline OCR detected sensitive text inside this image. Hidden by default (CE+)."
                                        : "Hidden by default to protect against shoulder-surfing and screen capture (CE+)."
                                    textFormat: Text.PlainText
                                    color: Theme.c.muted
                                    font.family: Theme.font
                                    font.pixelSize: Theme.textSm
                                }

                                ObButton {
                                    Layout.alignment: Qt.AlignHCenter
                                    text: "Reveal once"
                                    icon: "󰈈"
                                    kind: "secondary"
                                    onClicked: overlay.previewRevealed = true
                                }
                            }
                        }

                        // Text preview (GUARANTEED Text.PlainText — never interprets HTML! Empty while shielded!)
                        Flickable {
                            visible: !!overlay.currentPreview && overlay.currentPreview.kind === "text" && !overlay.previewShielded
                            Layout.fillWidth: true
                            Layout.fillHeight: true
                            contentWidth: width
                            contentHeight: previewText.implicitHeight
                            clip: true
                            flickableDirection: Flickable.VerticalFlick

                            Text {
                                id: previewText
                                width: parent.width
                                text: (!overlay.previewShielded && overlay.currentPreview && overlay.currentPreview.kind === "text")
                                    ? String(overlay.currentPreview.text || "") : ""
                                textFormat: Text.PlainText
                                wrapMode: Text.WrapAnywhere
                                color: Theme.c.fg
                                font.family: Theme.mono
                                font.pixelSize: Theme.textMd
                            }
                        }

                        // Image thumbnail preview (unloaded while shielded)
                        Item {
                            visible: !!overlay.currentPreview && overlay.currentPreview.kind === "image" && !overlay.previewShielded
                            Layout.fillWidth: true
                            Layout.fillHeight: true

                            Image {
                                anchors.fill: parent
                                fillMode: Image.PreserveAspectFit
                                cache: false
                                asynchronous: true
                                source: (!overlay.previewShielded && overlay.currentPreview && overlay.currentPreview.kind === "image" && overlay.currentPreview.path)
                                    ? ("file://" + overlay.currentPreview.path) : ""
                            }
                        }

                        // Empty / loading preview state
                        Item {
                            visible: !overlay.currentPreview
                            Layout.fillWidth: true
                            Layout.fillHeight: true

                            Text {
                                anchors.centerIn: parent
                                text: overlay.previewLoading ? "Loading preview…"
                                    : (overlay.filteredEntries.length === 0 ? "Copy something to build history" : "Select an entry to preview")
                                color: Theme.c.muted
                                font.family: Theme.font
                                font.pixelSize: Theme.textMd
                            }
                        }

                        // Preview metadata footer
                        RowLayout {
                            visible: !!overlay.currentPreview
                            Layout.fillWidth: true
                            spacing: Theme.space2

                            Text {
                                Layout.fillWidth: true
                                text: {
                                    const p = overlay.currentPreview;
                                    if (!p) return "";
                                    if (p.kind === "image") return (p.mime || "image") + " · " + overlay.formatBytes(p.byte_len);
                                    const base = (p.char_len || 0) + " chars · " + overlay.formatBytes(p.byte_len);
                                    return p.truncated ? (base + " (preview truncated)") : base;
                                }
                                textFormat: Text.PlainText
                                color: Theme.c.muted
                                font.family: Theme.mono
                                font.pixelSize: Theme.textXs
                            }
                        }
                    }
                }
            }

            // ---- Bottom Action Bar ----
            RowLayout {
                Layout.fillWidth: true
                spacing: Theme.space2

                ObButton {
                    text: overlay.pasteInto ? "Paste" : "Copy"
                    icon: "󰆏"
                    kind: "primary"
                    enabled_: overlay.selectedId.length > 0
                    description: "Enter"
                    onClicked: overlay.copySelected()
                }

                ObButton {
                    text: "Send to device"
                    icon: "󰒍"
                    kind: "secondary"
                    enabled_: overlay.selectedId.length > 0
                    description: "Ctrl+Enter"
                    onClicked: overlay.openPeerDrawer()
                }

                ObButton {
                    visible: overlay.selectedIsText
                    text: "Redact"
                    icon: "󰌾"
                    kind: "secondary"
                    enabled_: overlay.selectedId.length > 0
                    description: "Ctrl+R"
                    onClicked: overlay.redactSelected()
                }

                ObButton {
                    visible: overlay.selectedIsText
                    text: "QR"
                    icon: "󰐲"
                    kind: "secondary"
                    enabled_: overlay.selectedId.length > 0
                    description: "Ctrl+Q"
                    onClicked: overlay.showQrSelected()
                }

                ObButton {
                    text: "Delete"
                    kind: "ghost"
                    enabled_: overlay.selectedId.length > 0
                    description: "Del"
                    onClicked: overlay.deleteSelected()
                }

                Item { Layout.fillWidth: true }

                ObButton {
                    text: "Wipe all"
                    kind: "danger"
                    enabled_: overlay.entries.length > 0 || overlay.inbox.length > 0
                    description: "Ctrl+Shift+Del"
                    onClicked: overlay.wipeAll()
                }
            }

            // ---- Keyboard Hints Strip ----
            Text {
                Layout.fillWidth: true
                text: (overlay.pasteInto ? "Enter or Super+V Paste" : "Enter Copy") + " · Ctrl+Enter Send · Ctrl+R Redact · Ctrl+Q QR · Del Delete · Ctrl+Shift+Del Wipe · Esc Close"
                elide: Text.ElideRight
                color: Theme.c.muted
                font.family: Theme.font
                font.pixelSize: Theme.textXs
            }
        }
    }
}
