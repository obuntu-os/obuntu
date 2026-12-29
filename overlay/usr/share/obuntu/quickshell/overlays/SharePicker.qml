import Quickshell
import Quickshell.Wayland
import Quickshell.Io
import Quickshell.Hyprland
import QtQuick
import QtQuick.Layouts
import qs.controls
import qs.theme

// Screen-share picker: shown whenever an app asks to share and you haven't told Obuntu to
// remember it (/usr/local/bin/obuntu-share-picker, run by the Hyprland desktop portal, asks
// for it with `qs -p /usr/share/obuntu/quickshell/shell.qml ipc call sharepicker ask b64:<json>` and waits for the answer file).
// Three tabs: Screens (live thumbnail of each monitor), Windows (icon, title, live thumbnail)
// and Region (drag a rectangle on a monitor's thumbnail). "Remember for <app>" skips this
// picker for that app next time (whole screens only); Share / Cancel; keyboard all the way.
//
// Spec: { nonce, result: "<path>", app, appLabel, remember, rememberable, tab, stub,
//         screens: [{name, desc, w, h, x, y, focused}],      (logical size: what a region is in)
//         windows: [{handle, class, title, addr}] }          (addr = Hyprland window address, hex)
// Answer: { nonce, ok, kind: "screen"|"window"|"region", screen, handle, region: {screen,x,y,w,h}, remember }
// Privacy: a thumbnail is captured only while this window is open (stand-ins when spec.stub),
// kept in memory, never saved or sent anywhere.
PanelWindow {
    id: sp

    property var spec: null
    property string tab: "screens"            // screens | windows | region
    property string selScreen: ""
    property int selWindow: 0                 // portal handle
    property var reg: ({ screen: "", x: 0, y: 0, w: 0, h: 0 })
    property bool remember: false
    readonly property bool open: spec !== null
    readonly property string nonce: spec ? String(spec.nonce || "") : ""
    readonly property bool stub: !!(spec && spec.stub)

    readonly property bool shown: open && !FocusGuard.authOpen
    readonly property bool exclusive: true         // other panels close when it shows
    onShownChanged: { if (shown) { FocusGuard.popupOpened(sp); sp.grabKeys(); } }
    visible: shown
    anchors { top: true; bottom: true; left: true; right: true }
    color: "transparent"
    exclusionMode: ExclusionMode.Ignore
    WlrLayershell.layer: WlrLayer.Overlay
    WlrLayershell.namespace: "obuntu-share-picker"
    // A pending request waits: the lock screen (and the moment after unlocking) is not interrupted
    WlrLayershell.keyboardFocus: (shown && !FocusGuard.keysBlocked) ? WlrKeyboardFocus.Exclusive : WlrKeyboardFocus.None

    // ---- what the portal asked for
    readonly property string appId: spec ? String(spec.app || "") : ""
    readonly property var appEntry: {
        if (!appId || appId.startsWith("exe:")) return null;
        return DesktopEntries.byId(appId) || DesktopEntries.heuristicLookup(appId);
    }
    readonly property string appName: appEntry ? appEntry.name : (spec && spec.appLabel ? String(spec.appLabel) : "")
    readonly property string who: appName !== "" ? appName : "An app"
    readonly property var screens: {
        const given = spec && spec.screens ? spec.screens : [];
        if (given.length) return given;
        return Quickshell.screens.map(s => ({ name: s.name, desc: s.model || "", w: s.width, h: s.height, x: s.x, y: s.y, focused: false }));
    }
    readonly property var windows: spec && spec.windows ? spec.windows : []
    readonly property var tabs: [
        { id: "screens", label: "Screens", n: screens.length },
        { id: "windows", label: "Windows", n: windows.length },
        { id: "region", label: "Region", n: screens.length }
    ]

    function screenNamed(n) { for (const s of screens) if (s.name === n) return s; return null; }
    function iconUrl(name) {
        if (!name) return "";
        if (name.startsWith("/")) return "file://" + name;
        return Quickshell.iconPath(name, true) || "";
    }
    function entryFor(cls) {
        if (!cls) return null;
        return DesktopEntries.byId(cls) || DesktopEntries.heuristicLookup(cls);
    }
    function toplevelFor(addr) {
        if (!addr) return null;
        const l = Hyprland.toplevels.values;
        for (let i = 0; i < l.length; i++) if (String(l[i].address).toLowerCase().replace(/^0x/, "") === addr) return l[i].wayland;
        return null;
    }
    function screenObj(name) {
        const l = Quickshell.screens;
        for (let i = 0; i < l.length; i++) if (l[i].name === name) return l[i];
        return null;
    }

    // ---- state
    function defaultRegion(name) {
        const s = screenNamed(name) || screens[0];
        if (!s) return { screen: "", x: 0, y: 0, w: 0, h: 0 };
        const w = Math.round(s.w / 2), h = Math.round(s.h / 2);
        return { screen: s.name, x: Math.round((s.w - w) / 2), y: Math.round((s.h - h) / 2), w: w, h: h };
    }
    function show(json) {
        let s;
        // obuntu-share-picker sends "b64:<base64 utf-8 JSON>" (qs's argument parser rejects raw JSON)
        try {
            const raw = json.startsWith("b64:") ? decodeURIComponent(escape(Qt.atob(json.slice(4)))) : json;
            s = JSON.parse(raw);
        } catch (e) { return; }
        if (!s || !s.nonce) return;
        if (sp.spec) sp.finish(false);               // one request at a time: the old one is cancelled
        sp.spec = s;
        const ss = sp.screens;
        const first = ss.find(x => x.focused) || ss[0];
        sp.selScreen = first ? first.name : "";
        sp.selWindow = sp.windows.length ? sp.windows[0].handle : 0;
        sp.reg = sp.defaultRegion(sp.selScreen);
        sp.remember = !!s.remember && !!s.rememberable;
        sp.tab = s.tab && ["screens", "windows", "region"].indexOf(s.tab) >= 0 ? s.tab : "screens";
        sp.grabKeys();
    }
    // The key catcher must hold the focus whenever the picker is up. The compositor maps the layer a moment
    // after the request arrives and Qt restores the window's *previous* focus item (the Share button of the
    // last request) when it does, so asking once is not enough: ask again right after it has mapped.
    function grabKeys() {
        Qt.callLater(() => { if (sp.open) keys.forceActiveFocus(); });
        grabRetry.restart();
    }
    Timer {
        id: grabRetry
        interval: 150
        repeat: true
        property int n: 0
        onRunningChanged: if (running) n = 0
        onTriggered: {
            if (!sp.open || ++n > 5) { stop(); return; }      // only the first ~0.75 s: after that a Tab-focused control is the person's choice
            keys.forceActiveFocus();
        }
    }

    readonly property bool canShare: tab === "screens" ? selScreen !== ""
        : tab === "windows" ? selWindow > 0 : (reg.screen !== "" && reg.w >= 8 && reg.h >= 8)
    function answer() {
        if (tab === "screens") return { kind: "screen", screen: selScreen };
        if (tab === "windows") return { kind: "window", handle: selWindow };
        return { kind: "region", screen: reg.screen, region: { screen: reg.screen, x: Math.round(reg.x), y: Math.round(reg.y), w: Math.round(reg.w), h: Math.round(reg.h) } };
    }
    function finish(ok) {
        if (!sp.spec) return;
        const out = ok && sp.canShare ? Object.assign({ nonce: sp.nonce, ok: true, remember: sp.remember && sp.spec.rememberable !== false }, sp.answer())
                                      : { nonce: sp.nonce, ok: false };
        const path = sp.spec.result || "";
        sp.spec = null;                               // closing the window ends every capture
        if (path) {
            writer.command = ["python3", "-c",
                "import os,sys\np=sys.argv[1]\nt=p+'.tmp'\nfd=os.open(t,os.O_WRONLY|os.O_CREAT|os.O_TRUNC,0o600)\nos.write(fd,sys.argv[2].encode())\nos.close(fd)\nos.replace(t,p)",
                path, JSON.stringify(out)];
            writer.running = true;
        }
    }
    Process { id: writer }

    function setTab(t) { if (sp.tab !== t) sp.tab = t; }
    readonly property int cols: Math.max(1, Math.floor((card.width - 2 * Theme.space5 + Theme.space3) / (cellW + Theme.space3)))
    readonly property int cellW: 200
    function list() { return tab === "screens" ? screens.map(s => s.name) : windows.map(w => w.handle); }
    function selIndex() { const l = list(); return l.indexOf(tab === "screens" ? selScreen : selWindow); }
    function selectIndex(i) {
        const l = list();
        if (!l.length) return;
        i = Math.max(0, Math.min(l.length - 1, i));
        if (tab === "screens") { selScreen = l[i]; reg = defaultRegion(selScreen); }
        else selWindow = l[i];
    }
    function regionScreen(name) { sp.selScreen = name; sp.reg = sp.defaultRegion(name); }
    function nudge(dx, dy, resize) {
        const s = screenNamed(reg.screen);
        if (!s) return;
        const r = Object.assign({}, reg);
        if (resize) { r.w = Math.max(16, Math.min(s.w - r.x, r.w + dx)); r.h = Math.max(16, Math.min(s.h - r.y, r.h + dy)); }
        else { r.x = Math.max(0, Math.min(s.w - r.w, r.x + dx)); r.y = Math.max(0, Math.min(s.h - r.h, r.y + dy)); }
        reg = r;
    }

    // One key handler for everything: also what the offscreen tests press.
    function handleKey(k, shift) {
        if (!open) return false;
        const step = 24;
        if (k === Qt.Key_Escape) { finish(false); return true; }
        if (k === Qt.Key_Return || k === Qt.Key_Enter) { if (canShare) finish(true); return true; }
        if (k === Qt.Key_PageDown || k === Qt.Key_1 || k === Qt.Key_2 || k === Qt.Key_3) {
            const ids = ["screens", "windows", "region"];
            const at = k === Qt.Key_1 ? 0 : k === Qt.Key_2 ? 1 : k === Qt.Key_3 ? 2 : (ids.indexOf(tab) + 1) % 3;
            setTab(ids[at]);
            return true;
        }
        if (k === Qt.Key_PageUp) { const ids = ["screens", "windows", "region"]; setTab(ids[(ids.indexOf(tab) + 2) % 3]); return true; }
        if (tab === "region") {
            const d = k === Qt.Key_Left ? [-step, 0] : k === Qt.Key_Right ? [step, 0] : k === Qt.Key_Up ? [0, -step] : k === Qt.Key_Down ? [0, step] : null;
            if (!d) return false;
            nudge(d[0], d[1], shift);
            return true;
        }
        const at = selIndex();
        if (k === Qt.Key_Left) selectIndex(at - 1);
        else if (k === Qt.Key_Right) selectIndex(at + 1);
        else if (k === Qt.Key_Up) selectIndex(at - cols);
        else if (k === Qt.Key_Down) selectIndex(at + cols);
        else if (k === Qt.Key_Home) selectIndex(0);
        else if (k === Qt.Key_End) selectIndex(1e6);
        else return false;
        return true;
    }

    // test + diagnostics readout: open|tab|selection|remember|who
    function stateText() {
        const sel = tab === "screens" ? selScreen : tab === "windows" ? selWindow : (reg.screen + "@" + Math.round(reg.x) + "," + Math.round(reg.y) + "," + Math.round(reg.w) + "," + Math.round(reg.h));
        return [open ? "open" : "closed", tab, sel, remember ? "remember" : "once", who, canShare ? "ready" : "empty"].join("|");
    }

    IpcHandler {
        target: "sharepicker"
        function ask(json: string): void { sp.show(json); }
        function cancel(nonce: string): void { if (sp.open && (nonce === "" || nonce === sp.nonce)) sp.finish(false); }
        function active(): string { return sp.nonce; }
    }

    Rectangle {
        anchors.fill: parent
        color: Theme.scrim
        MouseArea { anchors.fill: parent; onClicked: {} }     // outside clicks never share or dismiss by accident
    }

    Item {
        id: keys
        focus: sp.open
        Keys.onPressed: ev => { if (sp.handleKey(ev.key, !!(ev.modifiers & Qt.ShiftModifier))) ev.accepted = true; }
    }

    Rectangle {
        id: card
        anchors.centerIn: parent
        width: Math.min(780, parent.width - 40)
        height: Math.min(body.implicitHeight + 2 * Theme.space5, parent.height - 80)
        radius: Theme.panelRadius(Theme.radiusLg)
        color: Theme.panelBg
        border.width: 1
        border.color: Theme.panelBorder
        GlassRim { shadow: true }
        MouseArea { anchors.fill: parent }
        Accessible.role: Accessible.Dialog
        Accessible.name: "Choose what to share"
        Accessible.description: sp.who + " wants to share your screen. Nothing is shared until you press Share."
        // Keys bubble up from whichever control has focus (buttons keep Enter/Space for themselves)
        Keys.onPressed: ev => { if (sp.handleKey(ev.key, !!(ev.modifiers & Qt.ShiftModifier))) ev.accepted = true; }

        ColumnLayout {
            id: body
            anchors.fill: parent
            anchors.margins: Theme.space5
            spacing: Theme.space3

            // ---- who is asking
            RowLayout {
                Layout.fillWidth: true
                spacing: Theme.space3
                Rectangle {
                    width: 40; height: 40; radius: Theme.radius
                    color: Theme.alpha(Theme.c.accent, 0.16)
                    Image {
                        id: askerIcon
                        anchors.centerIn: parent
                        width: 26; height: 26
                        sourceSize.width: 52; sourceSize.height: 52
                        source: sp.appEntry ? sp.iconUrl(sp.appEntry.icon) : ""
                        asynchronous: true
                        visible: status === Image.Ready
                    }
                    Text {
                        anchors.centerIn: parent
                        visible: !askerIcon.visible
                        text: "󰹑"; color: Theme.c.accent; font.family: Theme.mono; font.pixelSize: Theme.iconLg
                    }
                }
                ColumnLayout {
                    Layout.fillWidth: true
                    spacing: 2
                    Text {
                        Layout.fillWidth: true
                        text: "Choose what to share with " + sp.who
                        color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textLg + 1; font.weight: Font.DemiBold
                        elide: Text.ElideRight; textFormat: Text.PlainText
                        Accessible.role: Accessible.Heading
                        Accessible.name: text
                    }
                    Text {
                        Layout.fillWidth: true
                        text: "Nothing is shared until you press Share."
                        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                    }
                }
                Row {
                    spacing: Theme.space2
                    Repeater {
                        model: sp.tabs
                        delegate: ObChip {
                            required property var modelData
                            required property int index
                            clickable: true
                            grouped: true
                            tabStop: sp.tab === modelData.id
                            selected: sp.tab === modelData.id
                            tone: "accent"
                            text: modelData.label
                            accessibleName: modelData.label + (modelData.id === "windows" ? ", " + modelData.n + " open" : "")
                            onClicked: sp.setTab(modelData.id)
                            onStep: dir => { const ids = ["screens", "windows", "region"]; sp.setTab(ids[(index + dir + 3) % 3]); }
                            onJump: last => sp.setTab(last ? "region" : "screens")
                        }
                    }
                }
            }

            // ---- Screens + Windows: a grid of thumbnails
            Flickable {
                id: flick
                visible: sp.tab !== "region"
                Layout.fillWidth: true
                Layout.preferredHeight: Math.max(168, Math.min(292, grid.height))
                clip: true
                contentHeight: grid.height
                boundsBehavior: Flickable.StopAtBounds
                function ensure(item) {
                    if (!item) return;
                    const top = item.y - 4, bottom = item.y + item.height + 4;
                    if (top < contentY) contentY = Math.max(0, top);
                    else if (bottom > contentY + height) contentY = Math.min(Math.max(0, contentHeight - height), bottom - height);
                }
                Flow {
                    id: grid
                    width: flick.width
                    spacing: Theme.space3
                    Repeater {
                        model: sp.tab === "screens" ? sp.screens : sp.tab === "windows" ? sp.windows : []
                        delegate: Rectangle {
                            id: cell
                            required property var modelData
                            readonly property bool isScreen: sp.tab === "screens"
                            readonly property bool on: isScreen ? sp.selScreen === modelData.name : sp.selWindow === modelData.handle
                            readonly property var entry: isScreen ? null : sp.entryFor(modelData["class"])
                            readonly property string name: isScreen ? modelData.name : (modelData.title || "(untitled)")
                            readonly property string sub: isScreen ? ((modelData.desc ? modelData.desc + " · " : "") + modelData.w + "×" + modelData.h)
                                                                    : (entry ? entry.name : modelData["class"])
                            width: sp.cellW
                            height: 168
                            radius: Theme.radius
                            color: on ? Theme.alpha(Theme.c.accent, Theme.selectedAlpha) : (cma.containsMouse ? Theme.c.surface : "transparent")
                            border.width: on ? 2 : 1
                            border.color: on ? Theme.c.accent : Theme.c.border
                            onOnChanged: if (on) flick.ensure(cell)
                            Accessible.role: Accessible.RadioButton
                            Accessible.name: (isScreen ? "Screen " : "Window ") + name
                            Accessible.description: sub
                            Accessible.checkable: true
                            Accessible.checked: on
                            Accessible.onPressAction: cell.choose()
                            function choose() { if (isScreen) { sp.selScreen = modelData.name; sp.reg = sp.defaultRegion(modelData.name); } else sp.selWindow = modelData.handle; }

                            Rectangle {
                                id: thumb
                                x: 6; y: 6
                                width: parent.width - 12; height: 112
                                radius: Theme.radiusSm
                                color: Theme.c.surface
                                border.width: 1; border.color: Theme.c.border
                                clip: true
                                Thumb {
                                    anchors.fill: parent
                                    stub: sp.stub
                                    label: cell.isScreen ? modelData.name : ""
                                    source: sp.stub ? null : (cell.isScreen ? sp.screenObj(modelData.name) : sp.toplevelFor(modelData.addr || ""))
                                    active: sp.shown && sp.tab === (cell.isScreen ? "screens" : "windows")
                                }
                                // App icon badge on window thumbnails
                                Rectangle {
                                    visible: !cell.isScreen
                                    x: 6; y: parent.height - height - 6
                                    width: 24; height: 24; radius: Theme.radiusXs
                                    color: Theme.c.bg; border.width: 1; border.color: Theme.c.border
                                    Image {
                                        id: wIcon
                                        anchors.centerIn: parent
                                        width: 18; height: 18
                                        sourceSize.width: 36; sourceSize.height: 36
                                        source: cell.entry ? sp.iconUrl(cell.entry.icon) : ""
                                        asynchronous: true
                                        visible: status === Image.Ready
                                    }
                                    Text {
                                        anchors.centerIn: parent; visible: !wIcon.visible
                                        text: (cell.sub || "?").charAt(0).toUpperCase(); color: Theme.c.fg
                                        font.family: Theme.mono; font.pixelSize: Theme.textSm
                                    }
                                }
                            }
                            Text {
                                x: 10; y: thumb.y + thumb.height + 6
                                width: parent.width - 20
                                text: cell.name; elide: Text.ElideRight; textFormat: Text.PlainText
                                color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textSm; font.weight: Font.Medium
                            }
                            Text {
                                x: 10; y: thumb.y + thumb.height + 22
                                width: parent.width - 20
                                text: cell.sub; elide: Text.ElideRight; textFormat: Text.PlainText
                                color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs
                            }
                            MouseArea {
                                id: cma
                                anchors.fill: parent
                                hoverEnabled: true
                                cursorShape: Qt.PointingHandCursor
                                onClicked: cell.choose()
                                onDoubleClicked: { cell.choose(); sp.finish(true); }
                            }
                        }
                    }
                }
                Text {
                    visible: sp.tab === "windows" && sp.windows.length === 0
                    anchors.centerIn: parent
                    width: parent.width - 40
                    horizontalAlignment: Text.AlignHCenter
                    wrapMode: Text.WordWrap
                    text: "No windows are open to share."
                    color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.text
                }
            }

            // ---- Region: drag a rectangle on a screen's thumbnail
            ColumnLayout {
                visible: sp.tab === "region"
                Layout.fillWidth: true
                Layout.preferredHeight: 292
                spacing: Theme.space2
                Row {
                    visible: sp.screens.length > 1
                    spacing: Theme.space2
                    Repeater {
                        model: sp.screens
                        delegate: ObChip {
                            required property var modelData
                            clickable: true; grouped: true
                            tabStop: sp.reg.screen === modelData.name
                            selected: sp.reg.screen === modelData.name
                            text: modelData.name
                            accessibleName: "Screen " + modelData.name
                            onClicked: sp.regionScreen(modelData.name)
                        }
                    }
                }
                Item {
                    id: regionArea
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    readonly property var scr: sp.screenNamed(sp.reg.screen)
                    readonly property real ratio: scr && scr.h > 0 ? scr.w / scr.h : 16 / 9
                    readonly property real fitW: Math.min(width, height * ratio)
                    Rectangle {
                        id: frame
                        anchors.centerIn: parent
                        width: regionArea.fitW; height: regionArea.fitW / regionArea.ratio
                        radius: Theme.radiusSm
                        color: Theme.c.surface; border.width: 1; border.color: Theme.c.border
                        clip: true
                        Accessible.role: Accessible.Pane
                        Accessible.name: "Region on " + sp.reg.screen + ": drag to choose an area, arrow keys move it, Shift and arrows resize it"
                        Thumb {
                            anchors.fill: parent
                            stub: sp.stub
                            label: sp.reg.screen
                            source: sp.stub ? null : sp.screenObj(sp.reg.screen)
                            active: sp.shown && sp.tab === "region"
                        }
                        // Dim everything but the chosen area
                        readonly property real k: regionArea.scr && regionArea.scr.w > 0 ? width / regionArea.scr.w : 1
                        Rectangle { x: 0; y: 0; width: parent.width; height: sp.reg.y * frame.k; color: Qt.rgba(0, 0, 0, 0.5) }
                        Rectangle { x: 0; y: (sp.reg.y + sp.reg.h) * frame.k; width: parent.width; height: parent.height - y; color: Qt.rgba(0, 0, 0, 0.5) }
                        Rectangle { x: 0; y: sp.reg.y * frame.k; width: sp.reg.x * frame.k; height: sp.reg.h * frame.k; color: Qt.rgba(0, 0, 0, 0.5) }
                        Rectangle { x: (sp.reg.x + sp.reg.w) * frame.k; y: sp.reg.y * frame.k; width: parent.width - x; height: sp.reg.h * frame.k; color: Qt.rgba(0, 0, 0, 0.5) }
                        Rectangle {
                            x: sp.reg.x * frame.k; y: sp.reg.y * frame.k
                            width: sp.reg.w * frame.k; height: sp.reg.h * frame.k
                            color: "transparent"; border.width: 2; border.color: Theme.c.accent
                        }
                        MouseArea {
                            id: drag
                            objectName: "regionDrag"
                            anchors.fill: parent
                            cursorShape: Qt.CrossCursor
                            property real ax: 0
                            property real ay: 0
                            function put(mx, my) {
                                const s = regionArea.scr;
                                if (!s) return;
                                const px = Math.max(0, Math.min(s.w, mx / frame.k)), py = Math.max(0, Math.min(s.h, my / frame.k));
                                sp.reg = { screen: s.name, x: Math.round(Math.min(ax, px)), y: Math.round(Math.min(ay, py)),
                                           w: Math.round(Math.abs(px - ax)), h: Math.round(Math.abs(py - ay)) };
                            }
                            function simulate(x0, y0, x1, y1) { ax = x0 / frame.k; ay = y0 / frame.k; put(x1, y1); }   // what a drag does (tests)
                            onPressed: mouse => { ax = Math.max(0, mouse.x / frame.k); ay = Math.max(0, mouse.y / frame.k); put(mouse.x, mouse.y); }
                            onPositionChanged: mouse => { if (pressed) put(mouse.x, mouse.y); }
                        }
                    }
                }
                Text {
                    Layout.fillWidth: true
                    horizontalAlignment: Text.AlignHCenter
                    text: sp.reg.w >= 8 && sp.reg.h >= 8
                        ? Math.round(sp.reg.w) + " × " + Math.round(sp.reg.h) + " px at " + Math.round(sp.reg.x) + ", " + Math.round(sp.reg.y) + "   ·   drag to choose a new area · arrows move · Shift + arrows resize"
                        : "Drag on the screen to choose an area (at least 8 × 8)."
                    color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                }
            }

            // ---- remember + buttons
            RowLayout {
                Layout.fillWidth: true
                spacing: Theme.space3
                ObToggle {
                    id: remToggle
                    visible: sp.spec ? sp.spec.rememberable !== false : false
                    checked: sp.remember
                    label: "Remember for " + sp.who
                    description: "Next time, " + sp.who + " gets the same whole screen without asking. Windows and regions are always asked again. You can forget it in Privacy & security."
                    onToggled: sp.remember = !sp.remember
                }
                ColumnLayout {
                    visible: remToggle.visible
                    Layout.fillWidth: true
                    spacing: 1
                    Text {
                        Layout.fillWidth: true
                        text: "Remember for " + sp.who; textFormat: Text.PlainText; elide: Text.ElideRight
                        color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.text
                    }
                    Text {
                        Layout.fillWidth: true
                        text: sp.tab === "screens" ? "Skips this picker for the screen you choose" : "Only a whole screen is skipped next time"
                        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs
                    }
                }
                Item { Layout.fillWidth: !remToggle.visible }
                ObButton { text: "Cancel"; kind: "ghost"; accessibleName: "Cancel: share nothing"; onClicked: sp.finish(false) }
                ObButton {
                    text: "Share"; kind: "primary"; icon: "󰹑"
                    enabled_: sp.canShare
                    accessibleName: "Share " + (sp.tab === "screens" ? "screen " + sp.selScreen : sp.tab === "windows" ? "the selected window" : "the selected region")
                    onClicked: sp.finish(true)
                }
            }
            Text {
                Layout.fillWidth: true
                text: "Previews are live only while this window is open, and are never saved. Keys: arrows choose · 1 2 3 or Page Up / Down switch tabs · Enter shares · Esc cancels."
                color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs
                wrapMode: Text.WordWrap
            }
        }
    }

    // A thumbnail: a live capture of a screen or a window while the picker is open; a stand-in tile
    // for the offscreen tests. Without a capture (no compositor support yet) it shows what it is.
    component Thumb: Item {
        id: th
        property bool stub: false
        property bool active: false
        property string label: ""
        property var source: null          // a ShellScreen or a Toplevel to capture
        Rectangle {
            anchors.fill: parent
            visible: th.stub || !cap.item || !cap.item.hasContent
            color: th.stub ? Theme.alpha(Theme.c.accent, 0.10) : "transparent"
            Text {
                anchors.centerIn: parent
                text: th.stub ? (th.label || "window") : ""
                color: Theme.c.muted; font.family: Theme.mono; font.pixelSize: Theme.textSm
            }
        }
        Loader {
            id: cap
            anchors.fill: parent
            active: th.active && !th.stub && th.source !== null
            sourceComponent: ScreencopyView {
                readonly property real fit: (implicitWidth > 0 && implicitHeight > 0) ? Math.min(th.width / implicitWidth, th.height / implicitHeight) : 0
                x: (th.width - width) / 2
                y: (th.height - height) / 2
                width: implicitWidth * fit
                height: implicitHeight * fit
                visible: hasContent
                live: !hasContent
                captureSource: th.source
                // about 2 frames a second while the picker is up, none after
                Timer { interval: 500; repeat: true; running: parent.hasContent; onTriggered: parent.captureFrame() }
            }
        }
    }
}
