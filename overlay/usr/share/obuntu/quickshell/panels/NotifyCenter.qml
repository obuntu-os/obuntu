import Quickshell
import Quickshell.Wayland
import Quickshell.Io
import Quickshell.Hyprland
import QtQuick
import QtQuick.Layouts
import qs.controls
import qs.theme

// Notification history drop-down (mako keeps the history; obuntu-notify-ctl reads it).
// Bell in the top bar, or:  qs -p /usr/share/obuntu/quickshell/shell.qml ipc call notifications toggle   (obuntu-notify-ctl center)
Scope {
    id: nc
    readonly property var uiWindow: win   // for UiDescribe (qs -p shell.qml ipc call ui describe)

    property bool open: false
    property var targetScreen: null
    property real anchorX: -1
    property var items: []
    property bool dnd: false

    function toggle(scr, x) {
        if (dismiss.justClosed(scr)) return;   // that click already closed it
        if (open && (!scr || targetScreen === scr)) { open = false; return; }
        targetScreen = scr || Quickshell.screens[0];
        anchorX = (x === undefined || x === null) ? -1 : x;
        open = true;
    }
    function ctl(args) {
        ctlProc.command = ["obuntu-notify-ctl"].concat(args);
        ctlProc.running = true;
    }
    function setDnd(on) { nc.dnd = on; nc.ctl(["dnd", on ? "on" : "off"]); }
    function refresh() { if (!histProc.running) histProc.running = true; if (!dndProc.running) dndProc.running = true; }

    onOpenChanged: if (open) refresh()

    // Ask AI on any app's error: a critical pop-up, or one whose title or text names a failure
    // ("Zyxqa stopped", "terminating due to uncaught exception"). The words match ai/explain.py ERROR_RX.
    readonly property var errorRx: /\b(stopped|stops|crash(?:ed|es)?|failed|failure|fail|errors?|exceptions?|terminat(?:ing|ed)|aborted|segfault|segmentation fault|fatal|panic|not responding|couldn'?t|unable to)\b/i
    function isError(n) {
        if (!n) return false;
        if ((n.urgency || 1) >= 2) return true;
        return nc.errorRx.test((n.summary || "") + "\n" + (n.body || "").replace(/<[^>]*>/g, " "));
    }
    // The notification's own text goes along, so it works for any app and after the pop-up is gone
    // A click (or Enter) on a notification opens what it is about: an Obuntu Doctor problem in the Problems
    // window, the pop-up's own action, or the app that sent it (obuntu-notify-ctl open). The panel closes.
    function openItem(n) {
        if (!nc.opensSomething(n)) return;
        nc.ctl(["open", String(n.id)]);
        nc.open = false;
    }
    function opensSomething(n) { return !!n && (n.app === "Obuntu Doctor" || n.on_screen || (n.desktop_entry || "") !== ""); }
    // Swiped away: two fingers sideways on the touchpad. With a mouse: Clear, shown while pointing at it, or a middle click. Keyboard: Delete. Undo stays for a few seconds.
    property var undoItem: null
    property var gone: ({})                // removed here: a refresh that was already running must not bring one back
    function removeItem(n) {
        if (!n) return;
        nc.gone[n.id] = true;
        nc.items = nc.items.filter(x => x.id !== n.id);
        nc.undoItem = n;
        undoTimer.restart();
        Quickshell.execDetached(["obuntu-notify-ctl", "remove", String(n.id)]);
    }
    function undoRemove() {
        if (!nc.undoItem) return;
        Quickshell.execDetached(["obuntu-notify-ctl", "unremove", String(nc.undoItem.id)]);
        delete nc.gone[nc.undoItem.id];
        nc.items = nc.items.concat([Object.assign({}, nc.undoItem, { on_screen: false })]).sort((a, b) => b.id - a.id);
        nc.undoItem = null;
    }
    Timer { id: undoTimer; interval: 6000; onTriggered: nc.undoItem = null }
    function askAi(n) {
        Quickshell.execDetached(["obuntu-ai", "explain", "--from", "notification", "--id", String(n.id),
                                 "--title", n.summary || "", "--body", (n.body || "").replace(/<[^>]*>/g, " "),
                                 "--component", n.app || ""]);
        nc.open = false;
    }

    IpcHandler {
        target: "notifications"
        function askai(id: string): void { const n = nc.items.find(x => String(x.id) === id); if (n) nc.askAi(n); }
        function openitem(id: string): void { const n = nc.items.find(x => String(x.id) === id); if (n) nc.openItem(n); }
        function removeitem(id: string): void { nc.removeItem(nc.items.find(x => String(x.id) === id)); }
        function undoremove(): void { nc.undoRemove(); }
        function toggle(): void { nc.toggle(nc.targetScreen || Quickshell.screens[0], -1); }
        function open(): void { nc.targetScreen = nc.targetScreen || Quickshell.screens[0]; nc.anchorX = -1; nc.open = true; }
        function close(): void { nc.open = false; }
    }

    Process {
        id: histProc
        command: ["obuntu-notify-ctl", "history", "--json"]
        stdout: StdioCollector { onStreamFinished: { try { nc.items = (JSON.parse(this.text) || []).filter(x => !nc.gone[x.id]); } catch (e) { nc.items = []; } } }
    }
    Process {
        id: dndProc
        command: ["obuntu-notify-ctl", "dnd", "status"]
        stdout: StdioCollector { onStreamFinished: nc.dnd = this.text.trim() === "on" }
    }
    Process { id: ctlProc; onExited: refreshLater.restart() }
    Timer { id: refreshLater; interval: 300; onTriggered: nc.refresh() }
    // Live while open; Do-not-disturb state for the bell is checked slowly otherwise
    Timer { interval: nc.open ? 3000 : 20000; running: true; repeat: true; triggeredOnStart: true
            onTriggered: { if (nc.open) nc.refresh(); else if (!dndProc.running) dndProc.running = true; } }

    // Closes on a click outside (this monitor, other apps, the dock, other monitors),
    // Esc, another panel opening, focus or workspace changes and password prompts.
    PopupDismiss {
        id: dismiss
        name: "notifications"
        active: nc.open
        screen: nc.targetScreen
        windows: [win]
        onDismissed: nc.open = false
    }

    PanelWindow {
        id: win
        visible: nc.open
        screen: nc.targetScreen
        color: "transparent"
        readonly property int sw: nc.targetScreen ? nc.targetScreen.width : 1920
        anchors { top: true; left: true }
        margins {
            top: 6
            left: nc.anchorX < 0 ? win.sw - win.implicitWidth - 8
                : Math.max(8, Math.min(win.sw - win.implicitWidth - 8, Math.round(nc.anchorX - win.implicitWidth / 2)))
        }
        implicitWidth: Theme.panelW
        implicitHeight: body.implicitHeight + 28
        WlrLayershell.layer: WlrLayer.Overlay
        WlrLayershell.namespace: "obuntu-panel"
        // Keyboard while open (outside clicks close it); starts on the first control
        WlrLayershell.keyboardFocus: dismiss.focusMode
        onVisibleChanged: if (visible) ncFocus.restart()
        Timer { id: ncFocus; interval: 50; onTriggered: { const f = Theme.firstFocusable(ncCard); if (f) f.forceActiveFocus(); else ncCard.forceActiveFocus(); } }

        Rectangle {
            id: ncCard
            anchors.fill: parent
            radius: Theme.panelRadius(Theme.radius)
            color: Theme.panelBg
            border.color: Theme.panelBorder
            border.width: 1
            GlassRim {}
            focus: true
            Keys.onEscapePressed: nc.open = false
            Accessible.role: Accessible.Dialog
            Accessible.name: "Notifications"

            ColumnLayout {
                id: body
                anchors.left: parent.left
                anchors.right: parent.right
                anchors.top: parent.top
                anchors.margins: 14
                spacing: 6

                RowLayout {
                    Layout.fillWidth: true
                    spacing: 10
                    Text { Layout.fillWidth: true; text: "Notifications"; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: 14; font.bold: true }
                    Text { text: "Do not disturb"; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm }
                    ObToggle { checked: nc.dnd; label: "Do not disturb"; onToggled: nc.setDnd(!nc.dnd) }
                }

                ObState {
                    visible: nc.items.length === 0
                    kind: "empty"
                    icon: nc.dnd ? "󰂛" : "󰂜"
                    title: "Nothing new"
                    hint: nc.dnd ? "Pop-ups are paused." : ""
                    Layout.topMargin: Theme.space2
                    Layout.bottomMargin: Theme.space2
                }

                Flickable {
                    visible: nc.items.length > 0
                    Layout.fillWidth: true
                    Layout.preferredHeight: Math.min(list.implicitHeight, 420)
                    contentHeight: list.implicitHeight
                    clip: true
                    boundsBehavior: Flickable.StopAtBounds
                    ColumnLayout {
                        id: list
                        width: parent.width
                        spacing: 2
                        Repeater {
                            id: noteRep
                            model: nc.items
                            // Each notification is a Tab/arrow stop so the history can be read
                            // (and scrolled) from the keyboard or a screen reader
                            delegate: Rectangle {
                                id: note
                                required property var modelData
                                required property int index
                                Layout.fillWidth: true
                                implicitHeight: col.implicitHeight + 14
                                radius: Theme.radiusMd
                                activeFocusOnTab: true
                                Keys.onPressed: ev => {
                                    const k = ev.key, n = noteRep.count;
                                    let to = -1;
                                    if (k === Qt.Key_Down) to = index + 1;
                                    else if (k === Qt.Key_Up) to = index - 1;
                                    else if (k === Qt.Key_Home) to = 0;
                                    else if (k === Qt.Key_End) to = n - 1;
                                    else if (k === Qt.Key_Delete || k === Qt.Key_Backspace) {
                                        const next = Math.min(index, n - 2);
                                        nc.removeItem(modelData);
                                        Qt.callLater(() => { const it = noteRep.itemAt(next); if (it) it.forceActiveFocus(); });
                                        ev.accepted = true;
                                        return;
                                    }
                                    else if (k === Qt.Key_Return || k === Qt.Key_Enter || k === Qt.Key_Space) { nc.openItem(modelData); ev.accepted = true; return; }
                                    else return;
                                    const it = noteRep.itemAt(Math.max(0, Math.min(n - 1, to)));
                                    if (it) it.forceActiveFocus();
                                    ev.accepted = true;
                                }
                                Accessible.role: Accessible.ListItem
                                Accessible.name: (modelData.app || "Notification") + ": " + (modelData.summary || "")
                                Accessible.description: (modelData.body || "").replace(/<[^>]*>/g, "") + (nc.opensSomething(modelData) ? " Press Enter to open." : "") + " Press Delete to remove."
                                Accessible.focusable: true
                                FocusRing { gap: -Theme.focusWidth }
                                color: noteHover.hovered || swiped !== 0 ? Theme.c.surface : "transparent"
                                // How far it has been pushed sideways; past a third of its width it goes
                                property real swiped: 0
                                readonly property real goAt: width * 0.33
                                transform: Translate { x: note.swiped }
                                opacity: 1 - Math.min(0.7, Math.abs(swiped) / Math.max(1, width))
                                Behavior on swiped { enabled: !wheelRest.running && !Theme.reduceMotion; NumberAnimation { duration: Theme.fast; easing.type: Theme.easing } }
                                function letGo() {
                                    if (Math.abs(note.swiped) >= note.goAt) nc.removeItem(note.modelData);
                                    else note.swiped = 0;
                                }
                                WheelHandler {
                                    orientation: Qt.Horizontal
                                    acceptedDevices: PointerDevice.TouchPad | PointerDevice.Mouse
                                    onWheel: ev => {
                                        const dx = ev.pixelDelta.x !== 0 ? ev.pixelDelta.x : ev.angleDelta.x / 4;
                                        note.swiped += dx;
                                        wheelRest.restart();
                                        if (Math.abs(note.swiped) >= note.goAt) { wheelRest.stop(); note.letGo(); }
                                    }
                                }
                                Timer { id: wheelRest; interval: 180; onTriggered: note.letGo() }
                                MouseArea {
                                    id: itMa; anchors.fill: parent; hoverEnabled: true
                                    cursorShape: nc.opensSomething(modelData) ? Qt.PointingHandCursor : Qt.ArrowCursor
                                    acceptedButtons: Qt.LeftButton | Qt.MiddleButton
                                    onClicked: ev => {
                                        if (ev.button === Qt.MiddleButton) nc.removeItem(note.modelData);
                                        else if (nc.opensSomething(modelData)) nc.openItem(modelData);
                                    }
                                }
                                HoverHandler { id: noteHover }
                                ObButton {
                                    z: 1
                                    visible: noteHover.hovered || note.activeFocus || activeFocus
                                    anchors { right: parent.right; top: parent.top; rightMargin: 6; topMargin: 5 }
                                    kind: "ghost"; implicitHeight: 22
                                    text: "Clear"
                                    accessibleName: "Clear: " + (note.modelData.summary || "this notification")
                                    onClicked: nc.removeItem(note.modelData)
                                }
                                Rectangle {
                                    visible: modelData.urgency >= 2
                                    width: 2; radius: 1
                                    anchors { left: parent.left; top: parent.top; bottom: parent.bottom; topMargin: 6; bottomMargin: 6 }
                                    color: Theme.c.red
                                }
                                ColumnLayout {
                                    id: col
                                    anchors { left: parent.left; right: parent.right; verticalCenter: parent.verticalCenter; leftMargin: 10; rightMargin: 10 }
                                    spacing: 1
                                    Text {
                                        Layout.fillWidth: true
                                        text: (modelData.app || "Notification") + (modelData.on_screen ? "  ·  on screen" : "")
                                        textFormat: Text.PlainText
                                        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs
                                        elide: Text.ElideRight
                                    }
                                    Text {
                                        Layout.fillWidth: true
                                        text: modelData.summary + (noteHover.hovered && nc.opensSomething(modelData) ? "  ›" : "")
                                        textFormat: Text.PlainText
                                        color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textMd; font.weight: Font.DemiBold
                                        elide: Text.ElideRight
                                    }
                                    Text {
                                        visible: text !== ""
                                        Layout.fillWidth: true
                                        text: (modelData.body || "").replace(/<[^>]*>/g, "")
                                        textFormat: Text.PlainText
                                        wrapMode: Text.WordWrap
                                        maximumLineCount: 2
                                        elide: Text.ElideRight
                                        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                                    }
                                    // Errors (any app's critical or failure-looking notification) can be put to
                                    // the AI: it gets the details itself, after a card shows what would be shared
                                    ObButton {
                                        visible: nc.isError(modelData)
                                        Layout.topMargin: 2
                                        kind: "ghost"; icon: "󰧑"; text: "Ask AI"
                                        accessibleName: "Ask AI about: " + (modelData.summary || "this notification")
                                        onClicked: nc.askAi(modelData)
                                    }
                                }
                            }
                        }
                    }
                }

                Rectangle { Layout.fillWidth: true; implicitHeight: 1; color: Theme.c.border }
                RowLayout {
                    Layout.fillWidth: true
                    spacing: 6
                    ObButton { visible: nc.undoItem !== null; text: "Undo"; icon: "󰕌"; kind: "secondary"; implicitHeight: 28; accessibleName: "Put the removed notification back"; onClicked: nc.undoRemove() }
                    ObButton { visible: nc.undoItem === null; text: "Show last"; icon: "󰑐"; kind: "ghost"; implicitHeight: 28; onClicked: nc.ctl(["restore"]) }
                    ObButton { text: "Close pop-ups"; kind: "ghost"; implicitHeight: 28; onClicked: nc.ctl(["dismiss-all"]) }
                    Item { Layout.fillWidth: true }
                    ObButton { text: "Clear"; kind: "secondary"; implicitHeight: 28; enabled_: nc.items.length > 0; onClicked: { nc.items = []; nc.ctl(["clear"]); } }
                }
            }
        }
    }
}
