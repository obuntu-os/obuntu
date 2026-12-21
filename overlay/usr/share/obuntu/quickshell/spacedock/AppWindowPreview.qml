import QtQuick
import Quickshell
import Quickshell.Hyprland
import Quickshell.Wayland
import qs.Commons as Commons

// Live per-app window previews for priard/spacedock.
//
// Spacedock's built-in Preview.qml previews inactive workspaces when hovering a
// folded section; AppWindowPreview adds Obuntu's live per-app window thumbnails
// (ScreencopyView) whenever you hover any running app icon on the active
// workspace or shelf:
//   - Live capture only while the popup is visible (zero idle CPU, never saved)
//   - Sensitive windows (Teams/chat/mail/password managers, polkit, pinentry, keyring) hidden
//   - Minimised windows shown dimmed and restored on click
//   - Hovering the preview keeps an auto-hidden Spacedock open until you leave
//   - Close (×) button per window card, workspace badge when on another WS,
//     middle-click to launch a new window, and keyboard navigation (Arrows/Enter/Delete/Esc)
PopupWindow {
    id: pv

    required property var dockWindow
    required property var spacedock
    property string previewsMode: "on"

    property Item activeIcon: null
    property Item pendingIcon: null
    property var trackedWindows: []
    property string appTitle: ""
    property string appKey: ""
    property bool open: false
    property int selectedIndex: -1

    readonly property bool over: bodyHover.hovered
    readonly property bool thumbs: previewsMode === "on"
    readonly property int cols: thumbs ? Math.max(1, Math.min(4, trackedWindows.length)) : 1
    readonly property int rows: Math.max(1, Math.ceil(Math.max(1, trackedWindows.length) / cols))
    readonly property int cardW: thumbs ? 184 : 236
    readonly property int cardH: thumbs ? 132 : 30
    readonly property int pad: Commons.Style.spacing.sm
    readonly property int gap: Commons.Style.spacing.xs

    readonly property int anchorX: {
        if (!activeIcon || !dockWindow) return 0;
        const p = activeIcon.mapToItem(null, activeIcon.width / 2, 0);
        return Math.round(p.x - implicitWidth / 2);
    }

    readonly property int anchorY: {
        if (!dockWindow) return -implicitHeight - 6;
        const dockTop = Math.round(dockWindow.height - dockWindow.dockExtent);
        return dockTop - implicitHeight - Commons.Style.spacing.sm;
    }

    color: "transparent"
    grabFocus: false
    anchor.window: dockWindow
    anchor.rect.x: anchorX
    anchor.rect.y: anchorY
    anchor.adjustment: PopupAdjustment.SlideX
    implicitWidth: cols * cardW + (cols - 1) * gap + pad * 2
    implicitHeight: rows * cardH + (rows - 1) * gap + pad * 2
    visible: open && trackedWindows.length > 0 && !dockWindow.obscured

    onAnchorXChanged: if (visible && anchor.updateAnchor) anchor.updateAnchor()
    onAnchorYChanged: if (visible && anchor.updateAnchor) anchor.updateAnchor()
    onImplicitWidthChanged: if (visible && anchor.updateAnchor) anchor.updateAnchor()
    onImplicitHeightChanged: if (visible && anchor.updateAnchor) anchor.updateAnchor()
    onOpenChanged: {
        if (!open) selectedIndex = -1;
    }
    onVisibleChanged: {
        if (visible) {
            if (selectedIndex < 0 && trackedWindows.length > 0) {
                const idx = trackedWindows.findIndex(w => w && w.focused);
                selectedIndex = idx >= 0 ? idx : 0;
            }
            popupBody.forceActiveFocus();
        } else {
            selectedIndex = -1;
        }
    }
    onTrackedWindowsChanged: {
        if (!trackedWindows.length) selectedIndex = -1;
        else if (selectedIndex >= trackedWindows.length) selectedIndex = trackedWindows.length - 1;
    }

    function isSensitive(win) {
        const cls = String((win && win.appId) || "").toLowerCase();
        const ttl = String((win && win.title) || "").toLowerCase();
        const sensitive = [
            "keepass", "keepassxc", "bitwarden", "1password", "protonpass", "proton-pass",
            "enpass", "lastpass", "dashlane", "seahorse", "keyring",
            "polkit", "pinentry", "gcr-prompter", "obuntu-secret", "obuntu-secure",
            "password", "passphrase", "vault",
            "teams", "teams-for-linux", "slack", "signal", "telegram", "whatsapp",
            "discord", "element", "thunderbird", "geary", "protonmail", "webmail",
            "gmail", "outlook"
        ];
        for (let i = 0; i < sensitive.length; i++) {
            if (cls.indexOf(sensitive[i]) >= 0 || ttl.indexOf(sensitive[i]) >= 0) return true;
        }
        return false;
    }

    function windowsForIcon(icon) {
        if (!icon || !icon.item || !spacedock) return [];
        const list = (icon.item.windows || []).slice();
        const seen = {};
        const out = [];
        for (let i = 0; i < list.length; i++) {
            const w = list[i];
            if (!w || !w.toplevel) continue;
            const addr = String(w.address || "");
            if (addr) seen[addr] = true;
            out.push({
                address: addr,
                ws: w.ws || 0,
                focused: !!w.focused,
                minimised: false,
                toplevel: w.toplevel,
                title: String(w.toplevel.title || spacedock.nameFor(icon.key) || icon.key),
                appId: String(w.toplevel.appId || icon.key),
                raw: w
            });
        }
        // Also include minimised windows on special:minimized matching this app key
        const all = Hyprland.toplevels.values || [];
        for (let i = 0; i < all.length; i++) {
            const t = all[i];
            if (!t || !t.wayland || !t.workspace) continue;
            const wsName = String(t.workspace.name || "");
            if (wsName.indexOf("special:minimized") !== 0) continue;
            const addr = String(t.address || "").toLowerCase();
            const normAddr = addr && addr.indexOf("0x") !== 0 ? ("0x" + addr) : addr;
            if (normAddr && seen[normAddr]) continue;
            const key = spacedock.windowKey ? spacedock.windowKey(t.wayland.appId) : String(t.wayland.appId || "").toLowerCase();
            if (key !== icon.key) continue;
            out.push({
                address: normAddr,
                ws: -1,
                focused: false,
                minimised: true,
                toplevel: t.wayland,
                title: String(t.wayland.title || spacedock.nameFor(icon.key) || icon.key),
                appId: String(t.wayland.appId || icon.key),
                raw: { address: normAddr, toplevel: t.wayland, ws: -1 }
            });
        }
        return out;
    }

    function canShowFor(icon) {
        if (!icon || !dockWindow || !spacedock) return false;
        if (typeof icon.key !== "string" || !icon.item) return false;
        if (dockWindow.obscured || dockWindow.previewOpen || dockWindow.menuOpen || dockWindow.folderOpen || dockWindow.dragging) return false;
        return windowsForIcon(icon).length > 0;
    }

    function openFor(icon) {
        if (!canShowFor(icon)) { closeNow(); return; }
        const wins = windowsForIcon(icon);
        if (!wins.length) { closeNow(); return; }
        const switching = open && activeIcon && activeIcon !== icon;
        activeIcon = icon;
        appKey = icon.key;
        appTitle = spacedock.nameFor ? spacedock.nameFor(icon.key) : icon.key;
        trackedWindows = wins;
        const focusedIdx = wins.findIndex(w => w && w.focused);
        selectedIndex = focusedIdx >= 0 ? focusedIdx : 0;
        closeTimer.stop();
        if (switching) {
            // Reopen cleanly so Wayland remaps above the newly hovered icon
            open = false;
            reopenTimer.restart();
        } else {
            open = true;
        }
    }

    function closeNow() {
        openTimer.stop();
        closeTimer.stop();
        reopenTimer.stop();
        open = false;
        activeIcon = null;
        pendingIcon = null;
        trackedWindows = [];
    }

    function activateWin(w) {
        if (!w) return;
        const addr = String(w.address || "");
        const validAddr = /^0x[0-9a-f]+$/i.test(addr);
        if (w.minimised && validAddr) {
            const ws = spacedock.activeWs > 0 ? spacedock.activeWs : 1;
            Hyprland.dispatch("movetoworkspace " + ws + ",address:" + addr);
            Hyprland.dispatch("focuswindow address:" + addr);
            Hyprland.dispatch("alterzorder top,address:" + addr);
        } else if (spacedock && spacedock.focusWindow && w.raw) {
            spacedock.focusWindow(w.raw);
            if (validAddr) {
                Hyprland.dispatch("focuswindow address:" + addr);
                Hyprland.dispatch("alterzorder top,address:" + addr);
            }
        } else if (validAddr) {
            Hyprland.dispatch("focuswindow address:" + addr);
            Hyprland.dispatch("alterzorder top,address:" + addr);
        } else if (w.toplevel) {
            w.toplevel.activate();
        }
        closeNow();
    }

    Timer {
        id: openTimer
        interval: 320
        onTriggered: if (pv.pendingIcon && pv.dockWindow && pv.dockWindow.hovered === pv.pendingIcon) pv.openFor(pv.pendingIcon)
    }

    Timer {
        id: reopenTimer
        interval: 1
        onTriggered: if (pv.activeIcon && pv.trackedWindows.length > 0) pv.open = true
    }

    Timer {
        id: closeTimer
        interval: 260
        onTriggered: if (!pv.over && !(pv.dockWindow && pv.dockWindow.hovered === pv.activeIcon)) pv.closeNow()
    }

    function moveSelection(delta) {
        if (!trackedWindows.length) return;
        const base = selectedIndex < 0 ? (delta > 0 ? -1 : 0) : selectedIndex;
        selectedIndex = (base + delta + trackedWindows.length) % trackedWindows.length;
    }

    function closeWin(w) {
        if (w && w.toplevel) w.toplevel.close();
    }

    function launchNewWindow(w) {
        const key = String(appKey || (w && w.appId) || "").trim();
        if (!key) return;
        if (spacedock && typeof spacedock.launchApp === "function") {
            spacedock.launchApp(key);
        } else {
            const entry = DesktopEntries.byId(key) || DesktopEntries.heuristicLookup(key);
            if (entry) {
                const acts = entry.actions || [];
                let launched = false;
                for (let i = 0; i < acts.length; i++) {
                    const label = String((acts[i].id || "") + " " + (acts[i].name || ""));
                    if (/new[-_ ]?window/i.test(label) && !/private|incognito/i.test(label)) {
                        acts[i].execute();
                        launched = true;
                        break;
                    }
                }
                if (!launched) entry.execute();
            } else {
                Quickshell.execDetached(["obuntu-launch", key]);
            }
        }
        closeNow();
    }

    function handleKey(ev) {
        if (!visible || !trackedWindows.length) {
            if (ev.key === Qt.Key_Escape && open) { closeNow(); return true; }
            return false;
        }
        const k = ev.key;
        if (k === Qt.Key_Right) moveSelection(1);
        else if (k === Qt.Key_Left) moveSelection(-1);
        else if (k === Qt.Key_Down) {
            if (selectedIndex >= 0 && selectedIndex + cols < trackedWindows.length) selectedIndex += cols;
            else moveSelection(1);
        } else if (k === Qt.Key_Up) {
            if (selectedIndex >= cols) selectedIndex -= cols;
            else moveSelection(-1);
        } else if (k === Qt.Key_Home) selectedIndex = 0;
        else if (k === Qt.Key_End) selectedIndex = trackedWindows.length - 1;
        else if (k === Qt.Key_Return || k === Qt.Key_Enter) {
            activateWin(trackedWindows[selectedIndex >= 0 ? selectedIndex : 0]);
        } else if (k === Qt.Key_Delete) {
            closeWin(trackedWindows[selectedIndex >= 0 ? selectedIndex : 0]);
        } else if (k === Qt.Key_Escape) {
            closeNow();
        } else {
            return false;
        }
        return true;
    }

    // Keep an auto-hidden Spacedock open while the pointer is over the preview popup
    onOverChanged: {
        if (over) {
            closeTimer.stop();
            if (dockWindow) dockWindow.revealed = true;
        } else if (open && (!dockWindow || dockWindow.hovered !== activeIcon)) {
            closeTimer.restart();
        }
    }

    Connections {
        target: dockWindow
        ignoreUnknownSignals: true
        function onHoveredChanged() {
            const h = dockWindow.hovered;
            if (h && pv.canShowFor(h)) {
                closeTimer.stop();
                pv.pendingIcon = h;
                if (pv.open) pv.openFor(h);
                else openTimer.restart();
            } else {
                openTimer.stop();
                pv.pendingIcon = null;
                if (pv.open && !pv.over) closeTimer.restart();
            }
        }
        function onPreviewOpenChanged() { if (dockWindow.previewOpen) pv.closeNow(); }
        function onMenuOpenChanged() { if (dockWindow.menuOpen) pv.closeNow(); }
        function onFolderOpenChanged() { if (dockWindow.folderOpen) pv.closeNow(); }
        function onDraggingChanged() { if (dockWindow.dragging) pv.closeNow(); }
        function onObscuredChanged() { if (dockWindow.obscured) pv.closeNow(); }
        function onRevealedChanged() {
            if (!dockWindow.revealed && pv.open && pv.over) dockWindow.revealed = true;
        }
    }

    Connections {
        target: spacedock
        ignoreUnknownSignals: true
        function onWindowsChanged() {
            if (!pv.open || !pv.activeIcon) return;
            const wins = pv.windowsForIcon(pv.activeIcon);
            if (!wins.length) pv.closeNow();
            else pv.trackedWindows = wins;
        }
    }

    Rectangle {
        id: popupBody
        anchors.fill: parent
        radius: Math.min(Commons.Style.cornerRadius, 9)
        color: Commons.Color.popups.background
        border.width: Commons.Style.normalBorderWidth
        border.color: Commons.Color.popups.border
        focus: pv.visible
        Keys.onPressed: ev => {
            if (pv.handleKey(ev)) ev.accepted = true;
        }

        HoverHandler { id: bodyHover }

        Grid {
            x: pv.pad
            y: pv.pad
            columns: pv.cols
            spacing: pv.gap

            Repeater {
                model: pv.trackedWindows
                delegate: Item {
                    id: card
                    required property var modelData
                    required property int index
                    readonly property var win: modelData
                    readonly property bool sensitive: pv.isSensitive(win)
                    readonly property bool hasShot: shotLoader.item ? !!shotLoader.item.hasContent : false
                    readonly property bool kbSelected: pv.selectedIndex === index
                    width: pv.cardW
                    height: pv.cardH

                    HoverHandler {
                        id: cardHover
                        onHoveredChanged: if (hovered) pv.selectedIndex = card.index
                    }

                    Rectangle {
                        anchors.fill: parent
                        radius: Math.min(Commons.Style.cornerRadius, 5)
                        color: (cardHover.hovered || card.kbSelected) ? Commons.Style.hoverFill : "transparent"
                        border.width: (card.kbSelected || win.focused) ? 1 : 0
                        border.color: Commons.Color.accent
                    }

                    // Live thumbnail surface (only active while visible & not sensitive)
                    Item {
                        id: thumb
                        visible: pv.thumbs
                        x: Commons.Style.spacing.sm
                        y: Commons.Style.spacing.sm
                        width: pv.cardW - Commons.Style.spacing.sm * 2
                        height: pv.cardH - 34
                        opacity: win.minimised ? 0.55 : 1.0

                        Rectangle {
                            anchors.fill: parent
                            radius: Math.min(Commons.Style.cornerRadius, 3)
                            color: Commons.Color.background
                            border.width: Commons.Style.normalBorderWidth
                            border.color: Commons.Color.popups.border
                            clip: true

                            Image {
                                anchors.centerIn: parent
                                width: 30
                                height: 30
                                sourceSize.width: 60
                                sourceSize.height: 60
                                source: pv.spacedock && pv.spacedock.iconFor ? pv.spacedock.iconFor(pv.appKey) : ""
                                visible: !card.hasShot || card.sensitive
                                opacity: 0.72
                                asynchronous: true
                            }

                            Loader {
                                id: shotLoader
                                anchors.fill: parent
                                active: pv.visible && pv.thumbs && !card.sensitive && !!win.toplevel
                                sourceComponent: ScreencopyView {
                                    captureSource: win.toplevel
                                    live: pv.visible && !card.sensitive
                                    constraintSize: Qt.size(thumb.width * 2, thumb.height * 2)
                                    anchors.centerIn: parent
                                    readonly property real scaleFit: (sourceSize.width > 0 && sourceSize.height > 0)
                                        ? Math.min(thumb.width / sourceSize.width, thumb.height / sourceSize.height) : 1
                                    width: sourceSize.width > 0 ? Math.round(sourceSize.width * scaleFit) : thumb.width
                                    height: sourceSize.height > 0 ? Math.round(sourceSize.height * scaleFit) : thumb.height
                                    opacity: hasContent ? 1 : 0
                                }
                            }

                            // Workspace / minimised badge in top-left corner of thumbnail
                            Rectangle {
                                visible: win.minimised || (win.ws > 0 && pv.spacedock && win.ws !== pv.spacedock.activeWs)
                                x: Commons.Style.spacing.xs
                                y: Commons.Style.spacing.xs
                                width: wsLabel.implicitWidth + Commons.Style.spacing.sm * 2
                                height: wsLabel.implicitHeight + Commons.Style.spacing.xxs * 2
                                radius: 3
                                color: Commons.Util.alpha(Commons.Color.background, 0.84)
                                border.width: 1
                                border.color: Commons.Color.popups.border
                                Text {
                                    id: wsLabel
                                    anchors.centerIn: parent
                                    text: win.minimised ? "Minimised" : ("WS " + win.ws)
                                    color: Commons.Color.popups.text
                                    font.family: Commons.Style.font.family
                                    font.pixelSize: Math.round(9 * Commons.Style.fontScale)
                                }
                            }
                        }
                    }

                    MouseArea {
                        anchors.fill: parent
                        acceptedButtons: Qt.LeftButton | Qt.MiddleButton
                        cursorShape: Qt.PointingHandCursor
                        onClicked: mouse => {
                            if (mouse.button === Qt.MiddleButton) pv.launchNewWindow(card.win);
                            else pv.activateWin(card.win);
                        }
                    }

                    // Bottom bar: window title + close button
                    Item {
                        x: Commons.Style.spacing.sm
                        y: pv.thumbs ? (pv.cardH - 25) : 3
                        width: pv.cardW - Commons.Style.spacing.sm * 2
                        height: 22

                        Text {
                            anchors.left: parent.left
                            anchors.right: closeBtn.left
                            anchors.rightMargin: Commons.Style.spacing.xs
                            anchors.verticalCenter: parent.verticalCenter
                            text: card.win.title
                            elide: Text.ElideRight
                            color: Commons.Color.popups.text
                            font.family: Commons.Style.font.family
                            font.pixelSize: Math.round(11 * Commons.Style.fontScale)
                        }

                        Rectangle {
                            id: closeBtn
                            anchors.right: parent.right
                            anchors.verticalCenter: parent.verticalCenter
                            width: 18
                            height: 18
                            radius: 3
                            color: closeMouse.containsMouse ? Commons.Color.urgent : "transparent"

                            Text {
                                anchors.centerIn: parent
                                text: "×"
                                color: closeMouse.containsMouse ? Commons.Color.background : Commons.Color.muted
                                font.pixelSize: Math.round(12 * Commons.Style.fontScale)
                            }

                            MouseArea {
                                id: closeMouse
                                anchors.fill: parent
                                hoverEnabled: true
                                cursorShape: Qt.PointingHandCursor
                                onClicked: {
                                    if (card.win.toplevel) card.win.toplevel.close();
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
