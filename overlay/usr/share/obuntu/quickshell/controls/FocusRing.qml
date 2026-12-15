import QtQuick
import qs.theme

// Keyboard focus ring: a 2px theme-accent outline drawn just outside its parent,
// following the parent's corner radius. The shell's custom controls only ever
// take focus from the keyboard (Tab, arrows, or a keyboard-opened panel focusing
// its first control); clicks go to MouseAreas, so mouse users never see it.
// Also scrolls the parent into view when it sits inside a Flickable.
//   SomeControl { activeFocusOnTab: true; FocusRing {} }
Rectangle {
    id: ring
    property Item target: parent
    property real gap: 2                              // space between control and ring
    readonly property real baseRadius: target && target.radius !== undefined ? target.radius : 3
    property bool suppressed: false                    // e.g. focus that came from a click
    readonly property bool keyboardFocus: !!target && target.activeFocus && !suppressed

    anchors.fill: target
    anchors.margins: -(gap + Theme.focusWidth)
    radius: baseRadius > 0 ? baseRadius + gap + Theme.focusWidth : 2
    color: "transparent"
    border.width: Theme.focusWidth
    border.color: Theme.focusRing
    visible: keyboardFocus && !Theme.ringHidden
    z: 1000
    Accessible.ignored: true

    onVisibleChanged: if (visible) ensureVisible()
    onKeyboardFocusChanged: if (keyboardFocus) Theme.focusMoved()
    function ensureVisible() {
        for (let p = target.parent; p; p = p.parent) {
            if (p.contentY === undefined || p.contentItem === undefined || p.flickableDirection === undefined) continue;
            const pos = target.mapToItem(p.contentItem, 0, 0);
            const pad = 6;
            let y = p.contentY;
            if (pos.y - pad < y) y = pos.y - pad;
            else if (pos.y + target.height + pad > y + p.height) y = pos.y + target.height + pad - p.height;
            const top = p.originY || 0;
            p.contentY = Math.max(top, Math.min(y, top + Math.max(0, p.contentHeight - p.height)));
            return;
        }
    }
}
