pragma Singleton

import Quickshell
import Quickshell.Hyprland
import QtQuick

// One place that knows when the shell has to get out of the way. Every panel, menu
// and overlay listens to it through PopupDismiss (or directly), so the rules are the
// same everywhere:
//
//   authOpen     a password prompt is on screen (polkit, pinentry, keyring). Panels
//                and menus close, forms and HUDs step aside and let go of the
//                keyboard, and the prompt is given the focus. Nothing the shell draws
//                may sit above it or hold the keyboard while it is open.
//   focusEpoch   bumps when another app window becomes active or the workspace
//                changes: open popups close ("focus moved somewhere else").
//   modalOpen    a shell form (FormOverlay) is asking something; drop-down panels
//                stop holding the keyboard so the form can have it.
//
// Hyprland window classes of the prompts; keep in sync with hypr/windowrules.conf.
Singleton {
    id: g

    readonly property var authPattern: /^(hyprpolkitagent|polkit-.*|org\.kde\.polkit-kde-authentication-agent-1|lxqt-policykit-agent|polkit-gnome-authentication-agent-1|xfce-polkit|mate-polkit|gcr-prompter|org\.gnome\.keyring\.(System)?Prompter|pinentry-.*|org\.gnupg\.pinentry-.*|ssh-askpass.*)$/i
    function isAuthClass(cls) { return g.authPattern.test(String(cls || "")); }

    property var authWindows: ({})                  // "0xaddr" -> class
    readonly property bool authOpen: Object.keys(g.authWindows).length > 0
    property int focusEpoch: 0
    property int modalCount: 0
    readonly property bool modalOpen: g.modalCount > 0
    property string lastActive: ""                  // address of the active app window
    signal authPrompt(string address, string cls)
    // A PopupDismiss became active: the others close (one panel at a time)
    signal popupOpened(var who)

    // The top bars and docks: clicks on them pass through every popup's focus grab
    // (Hyprland swallows the click that clears a grab), so a click on another bar
    // icon switches panels, and a dock icon opens its app, in one go. A press on a
    // dock, or on an empty part of a bar, still closes the open popup
    // (barPressed(window); popups that own that window ignore it).
    property var passWindows: []
    signal barPressed(var win)
    function addPassWindow(w) { if (g.passWindows.indexOf(w) < 0) g.passWindows = g.passWindows.concat([w]); }
    function removePassWindow(w) { g.passWindows = g.passWindows.filter(x => x !== w); }

    function modalBegin() { g.modalCount++; }
    function modalEnd() { g.modalCount = Math.max(0, g.modalCount - 1); }

    // Shared by the tests: what one Hyprland event means for the shell
    function classify(name, data) {
        if (name === "openwindow") {
            const p = String(data).split(",");
            return g.isAuthClass(p[2]) ? { kind: "auth-open", address: "0x" + p[0].replace(/^0x/, ""), cls: p[2] } : { kind: "none" };
        }
        if (name === "closewindow") return { kind: "close", address: "0x" + String(data).replace(/^0x/, "") };
        if (name === "activewindowv2") return { kind: "active", address: data ? "0x" + String(data).replace(/^0x/, "") : "" };
        if (name === "workspacev2" || name === "workspace") return { kind: "workspace" };
        return { kind: "none" };
    }

    function handle(name, data) {
        const ev = g.classify(name, data);
        if (ev.kind === "auth-open") {
            const w = Object.assign({}, g.authWindows); w[ev.address] = ev.cls; g.authWindows = w;
            g.authPrompt(ev.address, ev.cls);
            authFocus.address = ev.address;
            authFocus.restart();
        } else if (ev.kind === "close") {
            if (g.authWindows[ev.address] !== undefined) {
                const w = Object.assign({}, g.authWindows); delete w[ev.address]; g.authWindows = w;
            }
        } else if (ev.kind === "active") {
            // Only a real change to another app window counts (layer surfaces never
            // report here; an empty address means "no window", e.g. a panel took the keys)
            if (ev.address !== "" && ev.address !== g.lastActive) {
                const first = g.lastActive === "";
                g.lastActive = ev.address;
                if (!first) g.focusEpoch++;
            }
        } else if (ev.kind === "workspace") {
            g.focusEpoch++;
        }
    }

    Connections {
        target: Hyprland
        function onRawEvent(event) { g.handle(event.name, event.data); }
    }

    // Once the panels have let go, hand the keyboard to the prompt explicitly: an
    // exclusive layer that just closed would otherwise leave focus wherever it was.
    Timer {
        id: authFocus
        interval: 120
        property string address: ""
        onTriggered: if (g.authWindows[address] !== undefined) Hyprland.dispatch("focuswindow address:" + address)
    }
}
