import Quickshell
import Quickshell.Wayland
import Quickshell.Hyprland
import QtQuick
import qs.theme
import qs.controls

// The dock's window previews: a small popover above a running app's icon with one
// card per window (live thumbnail, title, close ×). Opened by hovering the icon, or by
// clicking an app that has several windows (then it is a picker: arrows / Enter /
// Delete / Esc, and it holds the keyboard). Owned by Dock.qml, which drives it.
//
// Light by design: a thumbnail is captured (about 2 frames a second, one window at a
// time) only while the popover is on screen, never saved or sent anywhere. Windows that
// look sensitive (password managers, keyrings, password prompts) are blurred. Without
// screen capture in the compositor, or with "Window previews: Off" in the dock options,
// each card is the app icon and the title, or just the title.
PopupWindow {
    id: pv
    required property var dock
    readonly property var app: dock.pvApp
    readonly property bool picker: dock.pvPicker
    readonly property bool thumbs: dock.previews === "on"
    property int sel: -1                       // keyboard-highlighted card
    readonly property bool over: hover.hovered
    readonly property var wins: { dock.stubWins; ToplevelManager.toplevels.values.length; return app ? dock.windowsOf(app.appIds) : []; }
    readonly property int cols: thumbs ? Math.max(1, Math.min(4, wins.length)) : 1
    readonly property int rows: Math.max(1, Math.ceil(wins.length / cols))
    readonly property int cardW: thumbs ? 176 : 232
    readonly property int cardH: thumbs ? 128 : 28

    readonly property int anchorX: {
        dock.width; dock.k;
        return dock.pvAnchor
            ? Math.round(dock.pvAnchor.mapToItem(null, dock.pvAnchor.width / 2, 0).x - implicitWidth / 2)
            : 0;
    }

    color: "transparent"
    grabFocus: false                           // the dock holds the keyboard / focus grab for the picker
    anchor.window: dock
    anchor.rect.x: anchorX
    anchor.rect.y: -implicitHeight - 6
    anchor.adjustment: PopupAdjustment.SlideX
    implicitWidth: cols * cardW + (cols - 1) * 4 + 12
    implicitHeight: rows * cardH + (rows - 1) * 4 + 12
    onAnchorXChanged: if (visible && anchor.updateAnchor) anchor.updateAnchor()
    onImplicitHeightChanged: if (visible && anchor.updateAnchor) anchor.updateAnchor()

    // The dock owns "open"; the compositor may also close the popup (outside click)
    visible: false
    Connections {
        target: dock
        function onPvOpenChanged() { pv.visible = dock.pvOpen; }
    }
    onVisibleChanged: {
        if (visible) { sel = picker ? Math.max(0, wins.findIndex(w => w.activated)) : -1; }
        else dock.pvGone();
    }
    onWinsChanged: {
        if (visible && dock.pvOpen && wins.length === 0) dock.pvClose();
        if (sel >= wins.length) sel = wins.length - 1;
    }

    function move(d) { if (wins.length) sel = ((sel < 0 ? (d > 0 ? -1 : 0) : sel) + d + wins.length) % wins.length; }
    function pick(w) {
        if (!w) return;
        dock.pvPicked();
        if (dock.isMinimised(w)) dock.restore(w); else dock.activateSoon(w);
        dock.pvWasPicker = false;
    }
    // Keys for the picker; true when handled
    function key(ev) {
        const k = ev.key;
        if (!picker || !visible) return false;
        if (k === Qt.Key_Right) move(1);
        else if (k === Qt.Key_Left) move(-1);
        else if (k === Qt.Key_Down) { if (sel + cols < wins.length) sel += cols; else move(1); }
        else if (k === Qt.Key_Up) { if (sel >= cols) sel -= cols; else move(-1); }
        else if (k === Qt.Key_Tab) move(1);
        else if (k === Qt.Key_Backtab) move(-1);
        else if (k === Qt.Key_Home) sel = 0;
        else if (k === Qt.Key_End) sel = wins.length - 1;
        else if (Theme.isActivate(ev)) pick(wins[Math.max(0, sel)]);
        else if (k === Qt.Key_Delete || k === Qt.Key_Backspace) { if (wins[sel]) wins[sel].close(); }
        else if (k === Qt.Key_Escape) dock.pvClose();
        else return false;
        return true;
    }

    Rectangle {
        anchors.fill: parent
        radius: Theme.menuRadius(2)
        color: Theme.panelBg
        border.width: 1
        border.color: Theme.panelBorder
        GlassRim {}
        focus: pv.picker
        Keys.onPressed: ev => { if (pv.key(ev)) ev.accepted = true; }
        HoverHandler { id: hover }
        Accessible.role: Accessible.List
        Accessible.name: (pv.app ? pv.app.name : "") + ", " + pv.wins.length + (pv.wins.length === 1 ? " window" : " windows")

        Grid {
            x: 6; y: 6
            columns: pv.cols
            spacing: 4
            Repeater {
                model: pv.wins
                delegate: Item {
                    id: card
                    required property var modelData
                    required property int index
                    readonly property var win: modelData
                    readonly property bool mini: { Hyprland.toplevels.values.length; dock.stubWins; return dock.isMinimised(win); }
                    readonly property bool shown: shotLoader.item ? shotLoader.item.hasContent : false
                    readonly property bool sensitive: dock.isSensitive(win)
                    readonly property bool on: cardHover.hovered || pv.sel === index
                    readonly property string name: win.title || (pv.app ? pv.app.name : "")
                    width: pv.cardW
                    height: pv.cardH
                    HoverHandler { id: cardHover }
                    Accessible.role: Accessible.ListItem
                    Accessible.name: card.name + (card.mini ? ", minimised" : "") + (card.sensitive ? ", hidden preview" : "")
                    Accessible.selected: pv.sel === index
                    Accessible.onPressAction: pv.pick(card.win)

                    Rectangle {
                        anchors.fill: parent
                        radius: 2
                        color: card.on ? dock.theme.surface : "transparent"
                        border.width: pv.sel === card.index ? Theme.focusWidth : 0
                        border.color: Theme.focusRing
                    }

                    // Thumbnail (Previews On): live capture, icon when there is none
                    Item {
                        id: thumb
                        visible: pv.thumbs
                        x: 6; y: 6
                        width: pv.cardW - 12
                        height: pv.cardH - 36
                        opacity: card.mini ? Theme.disabledOpacity : 1
                        Rectangle { anchors.fill: parent; radius: 2; color: dock.theme.surface; border.width: 1; border.color: dock.theme.border }
                        Image {
                            id: appIcon
                            anchors.centerIn: parent
                            width: 28; height: 28
                            source: pv.app ? dock.iconUrl(pv.app.icon || (dock.entryFor(card.win.appId) || {}).icon) : ""
                            sourceSize.width: 56; sourceSize.height: 56
                            asynchronous: true
                            visible: status === Image.Ready && !card.shown
                            opacity: 0.6
                        }
                        Text {
                            anchors.centerIn: parent
                            visible: !appIcon.visible && !card.shown
                            text: (pv.app ? pv.app.name : "?").charAt(0).toUpperCase()
                            color: dock.theme.fg
                            font.family: Theme.mono
                            font.pixelSize: Theme.textLg
                        }
                        // Only for real windows, and only while the popover is on screen (so
                        // nothing is captured otherwise; the offscreen tests use stand-ins)
                        Loader {
                            id: shotLoader
                            anchors.fill: parent
                            active: pv.visible && pv.thumbs && !card.win.stub
                            sourceComponent: ScreencopyView {
                                id: shot
                                readonly property real fit: (implicitWidth > 0 && implicitHeight > 0)
                                    ? Math.min((thumb.width - 4) / implicitWidth, (thumb.height - 4) / implicitHeight) : 0
                                x: (thumb.width - width) / 2
                                y: (thumb.height - height) / 2
                                width: implicitWidth * fit
                                height: implicitHeight * fit
                                visible: hasContent
                                live: !hasContent && !card.mini   // until the first frame is in, then 2 per second by hand
                                captureSource: card.win
                                // Sensitive: drawn from a 10x6 texture, scaled up smoothly = an unreadable blur
                                layer.enabled: card.sensitive
                                layer.smooth: true
                                layer.textureSize: Qt.size(10, 6)
                                opacity: card.sensitive ? 0.6 : 1
                                // About 2 frames a second while visible, none for minimised windows
                                Timer {
                                    interval: 500
                                    repeat: true
                                    running: shot.hasContent && !card.mini
                                    onTriggered: shot.captureFrame()
                                }
                            }
                        }
                    }

                    Text {
                        id: title
                        x: pv.thumbs ? 8 : 10
                        y: pv.thumbs ? thumb.y + thumb.height + 5 : (card.height - height) / 2
                        width: card.width - (pv.thumbs ? 16 : 20) - (pv.thumbs ? 0 : 20)
                        text: (card.win.activated ? "● " : card.mini ? "○ " : "") + card.name
                        elide: Text.ElideRight
                        color: card.on ? dock.theme.cyan : dock.theme.fg
                        opacity: card.mini ? Theme.disabledOpacity + 0.2 : 1
                        font.family: Theme.mono
                        font.pixelSize: Theme.textSm
                    }

                    MouseArea {
                        id: cardMouse
                        anchors.fill: parent
                        cursorShape: Qt.PointingHandCursor
                        onClicked: pv.pick(card.win)
                    }

                    // Close this window only
                    Item {
                        id: closeBtn
                        readonly property bool shown: card.on
                        anchors.right: parent.right
                        anchors.top: parent.top
                        anchors.rightMargin: pv.thumbs ? 10 : 4
                        anchors.topMargin: pv.thumbs ? 10 : (card.height - 18) / 2
                        width: 18; height: 18
                        opacity: shown ? 1 : 0
                        enabled: shown
                        Accessible.role: Accessible.Button
                        Accessible.name: "Close " + card.name
                        Accessible.onPressAction: card.win.close()
                        Rectangle {
                            anchors.fill: parent
                            radius: 2
                            color: closeMouse.containsMouse ? dock.theme.red : dock.theme.bg
                            opacity: closeMouse.containsMouse ? 0.9 : 0.8
                            border.width: 1
                            border.color: dock.theme.border
                        }
                        Text {
                            anchors.centerIn: parent
                            text: "×"
                            color: closeMouse.containsMouse ? Theme.onRed : dock.theme.fg
                            font.family: Theme.mono
                            font.pixelSize: Theme.textMd
                        }
                        MouseArea {
                            id: closeMouse
                            anchors.fill: parent
                            hoverEnabled: true
                            cursorShape: Qt.PointingHandCursor
                            onClicked: card.win.close()
                        }
                    }
                }
            }
        }
    }
}
