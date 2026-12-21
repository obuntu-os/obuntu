pragma Singleton

import Quickshell
import Quickshell.Io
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
//   focusEpoch   bumps when another app window becomes active, a new app window
//                opens while a popup is up, or the workspace changes: open popups
//                close ("focus moved somewhere else"). A new window is then given
//                the keyboard (a popup holding it would otherwise leave the new
//                window unfocused, so typing went nowhere).
//   modalOpen    a shell form (FormOverlay) is asking something; drop-down panels
//                stop holding the keyboard so the form can have it.
//   locked       the lock screen (hyprlock) is up. The lock screen must ALWAYS get the keyboard:
//                every popup closes, and every layer that could take keys (cards, forms, pickers,
//                the screensaver, the bars) lets go of the keyboard. Cards keep their pending
//                state and ask again once unlocked, a moment after (keysBlocked, see below), so
//                the last keys of the password never land in them. Fed by obuntu-lockwatch.
//
// Hyprland window classes of the prompts; keep in sync with hypr/windowrules.conf.
Singleton {
    id: g

    readonly property var authPattern: /^(hyprpolkitagent|polkit-.*|org\.kde\.polkit-kde-authentication-agent-1|lxqt-policykit-agent|polkit-gnome-authentication-agent-1|xfce-polkit|mate-polkit|gcr-prompter|org\.gnome\.keyring\.(System)?Prompter|pinentry-.*|org\.gnupg\.pinentry-.*|ssh-askpass.*)$/i
    function isAuthClass(cls) { return g.authPattern.test(String(cls || "")); }

    // The lock screen. keysBlocked is also true for a moment after unlocking.
    property bool locked: false
    property bool settling: false
    readonly property bool keysBlocked: g.locked || g.settling
    signal screenLocked()
    signal screenUnlocked()
    function setLocked(v) {
        v = !!v;
        if (v === g.locked) return;
        g.locked = v;
        if (v) { settleTimer.stop(); g.settling = false; g.screenLocked(); }
        else { g.settling = true; settleTimer.restart(); g.screenUnlocked(); }
    }
    Timer { id: settleTimer; interval: 1200; onTriggered: g.settling = false }
    Process {
        id: lockWatch
        command: ["obuntu-lockwatch"]
        running: true
        stdout: SplitParser { onRead: line => { const t = String(line).trim(); if (t === "locked" || t === "unlocked") g.setLocked(t === "locked"); } }
        // Never leave the shell without the watcher (a crash, or a start before the tool existed)
        onExited: lockRestart.restart()
    }
    Timer { id: lockRestart; interval: 5000; onTriggered: lockWatch.running = true }

    property var authWindows: ({})                  // "0xaddr" -> class
    property bool shellAuth: false                  // Obuntu's own polkit prompt (overlays/PolkitPrompt.qml) is up
    readonly property bool authOpen: g.shellAuth || Object.keys(g.authWindows).length > 0
    property int focusEpoch: 0
    property int modalCount: 0
    readonly property bool modalOpen: g.modalCount > 0
    property string lastActive: ""                  // address of the active app window
    property int openPopups: 0                      // PopupDismiss instances now active
    signal authPrompt(string address, string cls)
    // A PopupDismiss became active: the others close (one panel at a time)
    signal popupOpened(var who)

    // The top bars and docks: clicks on them pass through every popup's focus grab
    // (Hyprland swallows the click that clears a grab), so a click on another bar
    // icon switches panels, and a dock icon opens its app, in one go. A press on a
    // dock, or on an empty part of a bar, still closes the open popup
    // (barPressed(window); popups that own that window ignore it).
    property var passWindows: []
    // Approval cards (Pilot / AI-agent consent and step cards, ComputerOverlay): while one is up
    // its window is part of every popup's focus grab, so taking the keyboard to answer it never
    // closes the panel that was open. cardClosed(): popups ask for the keyboard back.
    property var cardWindows: []
    signal cardClosed()
    function cardShown(w) { if (g.cardWindows.indexOf(w) < 0) g.cardWindows = g.cardWindows.concat([w]); }
    function cardHidden(w) {
        if (g.cardWindows.indexOf(w) < 0) return;
        g.cardWindows = g.cardWindows.filter(x => x !== w);
        if (!g.cardWindows.length) g.cardClosed();
    }
    signal barPressed(var win)
    function addPassWindow(w) { if (g.passWindows.indexOf(w) < 0) g.passWindows = g.passWindows.concat([w]); }
    function removePassWindow(w) { g.passWindows = g.passWindows.filter(x => x !== w); }

    // A screenshot is being taken (obuntu-capture): open popups stay on screen so they can
    // be captured, and stop catching clicks so the area drag reaches the picker.
    property bool capturing: false
    Timer { id: captureSafety; interval: 120000; onTriggered: g.capturing = false }   // never stuck
    IpcHandler {
        target: "capture"
        function begin(): void { g.capturing = true; captureSafety.restart(); }
        function end(): void { g.capturing = false; captureSafety.stop(); }
    }

    function modalBegin() { g.modalCount++; }
    function modalEnd() { g.modalCount = Math.max(0, g.modalCount - 1); }

    // Shared by the tests: what one Hyprland event means for the shell
    function classify(name, data) {
        if (name === "openwindow") {
            const p = String(data).split(",");
            const address = "0x" + p[0].replace(/^0x/, "");
            if (g.isAuthClass(p[2])) return { kind: "auth-open", address: address, cls: p[2] };
            // The shell's own windows (org.quickshell) are not "another app"
            if (/quickshell/i.test(p[2] || "")) return { kind: "none" };
            return { kind: "app-open", address: address, workspace: p[1] || "" };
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
        } else if (ev.kind === "app-open") {
            if (g.openPopups > 0) {
                g.focusEpoch++;
                const ws = Hyprland.focusedWorkspace;
                // only on the visible workspace: never pull the user to another one
                if (!ws || String(ws.name) === ev.workspace || String(ws.id) === ev.workspace) {
                    newFocus.address = ev.address;
                    newFocus.restart();
                }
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
        id: newFocus
        interval: 150
        property string address: ""
        onTriggered: if (!g.authOpen) Hyprland.dispatch("focuswindow address:" + address)
    }
    Timer {
        id: authFocus
        interval: 120
        property string address: ""
        onTriggered: if (g.authWindows[address] !== undefined) Hyprland.dispatch("focuswindow address:" + address)
    }
}
