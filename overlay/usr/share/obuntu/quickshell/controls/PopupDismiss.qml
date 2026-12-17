import Quickshell
import Quickshell.Wayland
import Quickshell.Hyprland
import QtQuick

// The one way every Obuntu panel, menu and overlay closes. Put one inside the
// Scope (or window) that owns the popup:
//
//   PopupDismiss {
//       id: dismiss
//       active: thing.open
//       screen: thing.targetScreen
//       windows: [thingWin]              // the popup's own window(s)
//       onDismissed: why => thing.open = false
//   }
//   function toggle(scr) { if (dismiss.justClosed(scr)) return; ... }
//
// It closes the popup when:
//   - the user clicks anywhere else: a transparent catcher on the popup's monitor
//     (backdrop: true; it leaves the bar's and dock's strips free), plus a Hyprland
//     focus grab for other apps, the dock and other monitors. The top bars are let
//     through the grab (FocusGuard.passWindows) so another bar icon opens its panel
//     in one click; an empty part of a bar closes the popup (FocusGuard.barPressed);
//   - another app window takes focus or the workspace changes (FocusGuard.focusEpoch);
//   - a password prompt opens (FocusGuard.authOpen), so the prompt gets the keyboard;
//   - the screen locks (FocusGuard.locked): the lock screen always gets the keyboard, so everything closes
//     and nothing here holds keys or catches clicks while it is up;
//     (an approval card is NOT a focus change: the popup stays and gets the keyboard back);
//   - another panel opens (exclusive: true; only one panel at a time);
//   - dismiss() is called (Escape handlers call it, or set open = false directly).
// The catcher and the grab exist only while active, so a closed popup never leaves
// an invisible layer behind that eats clicks or keys.
//
// The popup's own layer must ask for the keyboard with
//   WlrLayershell.keyboardFocus: dismiss.held ? WlrKeyboardFocus.OnDemand : WlrKeyboardFocus.None
// (or, to also take the keyboard when opened by IPC, `keyboardFocus: dismiss.focusMode`), never a lasting Exclusive: while an Exclusive layer is mapped Hyprland sends the pointer
// only to that layer, so the catcher, the bar and app windows never see the
// outside click and the popup can't be clicked away. OnDemand still gets the
// keyboard as soon as the popup opens.
Scope {
    id: d

    property bool active: false
    property var screen: null
    property var windows: []
    property bool backdrop: true          // false for full-screen overlays and xdg popups
    property bool grab: true              // false while the popup must not hold the pointer
    property bool closeOnFocusChange: true
    property bool closeOnAuth: true
    property bool exclusive: true         // closes when another exclusive popup opens
    property string name: ""
    signal dismissed(string why)

    // up: the catcher and focus grab exist. held: the popup asks for the keyboard (bind
    // keyboardFocus to it); it drops for a moment after an approval card closes so the
    // layer shell hands the keyboard back to this popup.
    readonly property bool up: d.active && !FocusGuard.authOpen && !FocusGuard.locked
    property bool regrab: false
    readonly property bool held: d.up && !d.regrab
    Timer { id: regrabTimer; interval: 60; onTriggered: d.regrab = false }

    // Bind keyboardFocus to `focusMode` (see the header). A popup opened without a click (IPC,
    // keyboard shortcut) is not handed the keyboard by an OnDemand layer while an app window
    // has focus, so Esc went to the app (VM batch 4). The first moments ask for Exclusive
    // (claims the keyboard like a dialog), then settle on OnDemand so outside clicks still
    // reach the catcher, the bar and other apps; the surface keeps the keyboard.
    property bool claiming: false
    readonly property int focusMode: !d.held ? WlrKeyboardFocus.None
        : (d.claiming ? WlrKeyboardFocus.Exclusive : WlrKeyboardFocus.OnDemand)
    Timer { id: claimTimer; interval: 250; onTriggered: d.claiming = false }
    onHeldChanged: { if (d.held) { d.claiming = true; claimTimer.restart(); } else d.claiming = false; }

    function dismiss(why) {
        if (!d.active) return;
        shut.screen = d.screen;
        shut.restart();
        d.dismissed(why || "close");
    }
    // True right after an outside click closed us: the same click landing on the
    // button that opens this popup must not reopen it.
    function justClosed(scr) { return shut.running && (!scr || !shut.screen || shut.screen === scr); }

    Timer { id: shut; interval: 400; property var screen: null }

    // FocusGuard.openPopups: a new app window opening while any popup is up takes the focus
    property bool counted: false
    function recount() {
        if (d.active === d.counted) return;
        d.counted = d.active;
        FocusGuard.openPopups = Math.max(0, FocusGuard.openPopups + (d.active ? 1 : -1));
    }
    Component.onDestruction: { d.active = false; d.recount(); }
    onActiveChanged: {
        d.recount();
        if (d.active && d.exclusive) FocusGuard.popupOpened(d);
        // Nothing opens over the lock screen (an IPC call or a script can still ask)
        if (d.active && FocusGuard.locked) Qt.callLater(() => d.dismiss("locked"));
    }
    Connections {
        target: FocusGuard
        function onPopupOpened(who) { if (who !== d && d.active && d.exclusive && who.exclusive) d.dismiss("other"); }
        function onFocusEpochChanged() { if (d.active && d.closeOnFocusChange && !FocusGuard.capturing) d.dismiss("focus"); }
        // After a screenshot, take the grab again (the picker's surface briefly had focus)
        function onCapturingChanged() { if (!FocusGuard.capturing && d.up) { d.regrab = true; regrabTimer.restart(); } }
        function onAuthOpenChanged() { if (FocusGuard.authOpen && d.active && d.closeOnAuth) d.dismiss("auth"); }
        // The lock screen takes the keyboard: every popup closes (never closeOnAuth-style opt-outs)
        function onScreenLocked() { if (d.active) d.dismiss("locked"); }
        function onCardClosed() { if (d.up) { d.regrab = true; regrabTimer.restart(); } }
        function onBarPressed(win) { if (d.active && d.grab && (d.windows || []).indexOf(win) < 0) d.dismiss("outside"); }
    }

    PanelWindow {
        id: catcher
        visible: d.up && d.backdrop && !FocusGuard.capturing
        screen: d.screen
        color: "transparent"
        anchors { top: true; bottom: true; left: true; right: true }
        WlrLayershell.layer: WlrLayer.Top
        // Normal (not Ignore): stay out of the bar's and dock's reserved strips, so a
        // click on another bar icon reaches the bar and switches panels in one click
        // (the focus grab still closes this popup); with nothing reserved (auto-hide)
        // it covers the whole screen.
        WlrLayershell.exclusionMode: ExclusionMode.Normal
        exclusiveZone: 0
        WlrLayershell.keyboardFocus: WlrKeyboardFocus.None
        WlrLayershell.namespace: "obuntu-panel-backdrop"
        MouseArea {
            anchors.fill: parent
            acceptedButtons: Qt.AllButtons
            onPressed: d.dismiss("outside")
        }
    }

    HyprlandFocusGrab {
        windows: (d.backdrop ? [catcher] : []).concat(d.windows || []).concat(FocusGuard.passWindows)
                 .concat(FocusGuard.cardWindows)
        active: d.up && d.grab && !FocusGuard.capturing
        onCleared: if (!FocusGuard.capturing) d.dismiss("outside")
    }
}
