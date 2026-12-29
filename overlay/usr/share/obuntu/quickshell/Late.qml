import Quickshell
import Quickshell.Io
import Quickshell.Hyprland
import Quickshell.Services.UPower
import QtQuick
import qs.theme
import qs.controls
import qs.panels
import qs.overlays

// Panels and overlays loaded just after TopBar and Dock appear (via LazyLoader in shell.qml),
// so sign-in paints the bar and dock first while every panel is still warm before first click.
Scope {
    id: late

    property var shell: ({
        theme: Theme.c,
        diagState: ({}),
        monState: ({}),
        pilotState: ({}),
        barList: ({}),
        dockList: ({})
    })

    readonly property var quick: quickPanel
    readonly property var bar: barPanel
    readonly property var notify: notifyCenter
    readonly property var desktops: desks

    // Glass themes go solid in Power saver, however it was turned on, and come back after it. For any other
    // theme, or when it already matches, the command does nothing.
    readonly property bool powerSaver: PowerProfiles.profile === PowerProfile.PowerSaver
    onPowerSaverChanged: glassCheck.restart()
    Timer { id: glassCheck; interval: 1000; running: true; onTriggered: Quickshell.execDetached(["obuntu-theme-set", "--apply-glass"]) }

    // Top bar settings (right-click the bar; obuntu-bar settings)
    BarPanel { id: barPanel }

    // Notification history drop-down (bell in the bar; obuntu-notify-ctl center)
    NotifyCenter { id: notifyCenter }

    // Idle screensaver layer (hypridle -> obuntu-screensaver start)
    Screensaver {}

    // Drop-down Sound / Wi-Fi / Bluetooth / Power / System panels opened from the bar
    QuickPanel {
        id: quickPanel
        theme: late.shell.theme
        diagState: late.shell.diagState
        monState: late.shell.monState
    }

    // Right-click the empty desktop for theme, display and dock settings
    Variants {
        id: desks
        model: Quickshell.screens
        DesktopMenu {
            required property var modelData
            screen: modelData
            panel: quickPanel
        }
    }

    // Native Obuntu Command Menu overlay (Super+Space; ? / ! hands off to AI)
    // What the options menu of Super+Space and the All apps screen can do (favourites, pins, copy, shortcuts, uninstall)
    LauncherActions { id: launcherActions; panel: quickPanel; shortcuts: shortcutsPanel }

    MenuOverlay {
        id: menuOverlay
        theme: late.shell.theme
        actions: launcherActions
        onAskAiRequested: query => aiOverlay.openWithQuery(query)
    }

    // All apps: icon grid with search and categories (Super+Space > Apps > All apps, `obuntu-menu grid`)
    AppGrid { id: appGrid; theme: late.shell.theme; actions: launcherActions }

    // Native forms for scripts (obuntu-form): replaces terminal prompts
    FormOverlay { id: formOverlay }

    // Screen-share picker (obuntu-share-picker asks for it when an app wants to share): screens, windows, region
    SharePicker { id: sharePicker }

    // Root / permission password prompts (the session's polkit agent)
    PolkitPrompt { id: polkitPrompt }

    // Voice typing pill above the dock (Alt+Space / obuntu-dictate)
    DictateHud { id: dictateHud }
    Osd { id: osd }

    // Native AI-First Obsidian Ask, Safe Command & Computer Control Overlay (Super+A)
    AiOverlay {
        id: aiOverlay
        theme: late.shell.theme
        pilotState: late.shell.pilotState
    }

    // Native AI Hub Dashboard (Super+Ctrl+X — Providers, Subscriptions, APIs, Routing & Usage)
    AiHubOverlay {
        panel: quickPanel
        id: aiHubOverlay
        theme: late.shell.theme
    }

    // Pilot panel: tasks, live steps, take over / hand back (Super+Alt+P)
    PilotPanel {
        id: pilotPanel
        theme: late.shell.theme
    }

    // Keyboard shortcuts: see, search and change them (Super+K / obuntu-hotkeys)
    ShortcutsPanel { id: shortcutsPanel }

    // Native Exposé & Mission Control window overview (Super+E, Super+Alt+E, 4-finger swipe up, hot corners)
    ExposeOverlay {
        id: exposeOverlay
        theme: late.shell.theme
    }

    // macOS-style Hot Corners edge sensors (3x3 px invisible sensors for enabled corners only)
    HotCornersOverlay {
        id: hotCornersOverlay
        expose: exposeOverlay
    }

    IpcHandler {
        target: "expose"
        function toggle(): void { exposeOverlay.toggle(); }
        function all(): void { exposeOverlay.openMode("all"); }
        function app(): void { exposeOverlay.openMode("app"); }
        function close(): void { exposeOverlay.close(); }
        function status(): string { return exposeOverlay.statusJson(); }
        function reload(): void { exposeOverlay.reloadConfig(); }
    }

    // Native Clipboard History & Safe Taildrop Sharing Overlay (Super+Ctrl+V / `obuntu-clipboard pick`)
    ClipboardOverlay { id: clipboardOverlay }

    IpcHandler {
        target: "clipboard"
        function toggle(): void { if (!FocusGuard.locked) clipboardOverlay.toggle(); }
        function open(): void { if (!FocusGuard.locked) clipboardOverlay.show(); }
        function paste(address: string): void { if (!FocusGuard.locked) clipboardOverlay.showForPaste(address); }
        function close(): void { clipboardOverlay.close(); }
        function isOpen(): bool { return clipboardOverlay.open; }
    }

    // Native Screenshot Region Picker Overlay (Print / Super+Shift+S / `obuntu-capture`)
    CaptureOverlay {
        id: captureOverlay
        theme: late.shell.theme
    }

    IpcHandler {
        target: "capturePicker"
        function isReady(): bool { return captureOverlay.ready; }
        function open(reqPath: string): bool { return captureOverlay.openRequest(reqPath); }
        function cancel(): void { captureOverlay.cancel("ipc"); }
        function isOpen(): bool { return captureOverlay.open; }
        function status(): string { return captureOverlay.statusJson(); }
    }

    // Native Aero Snap live preview overlay (driven by `obuntu-window gestures` over IPC)
    SnapOverlay {
        id: snapOverlay
        theme: late.shell.theme
    }

    IpcHandler {
        target: "snapPreview"
        function show(x: int, y: int, w: int, h: int, label: string): void { snapOverlay.show(x, y, w, h, label); }
        function hide(): void { snapOverlay.hide(); }
        function isOpen(): bool { return snapOverlay.shown; }
    }

    // Voices: learn several people's voices, who may do what (AI Hub > Voice > Manage voices)
    VoiceProfiles { id: voiceProfiles }

    // Obuntu's own UI described for agents (qs -p shell.qml ipc call ui describe; merged by computer/perception.py)
    UiDescribe {
        roots: [barPanel, notifyCenter, quickPanel, menuOverlay, appGrid, exposeOverlay, clipboardOverlay, formOverlay, sharePicker, dictateHud, osd, aiOverlay,
                aiHubOverlay, pilotPanel, shortcutsPanel, voiceProfiles]
        variantRoots: [late.shell.barList, late.shell.dockList, desks]
    }

    // Transparent Click-Through Computer Control HUD on every monitor (0 CPU when idle)
    Variants {
        model: Quickshell.screens
        ComputerOverlay {
            required property var modelData
            screen: modelData
            theme: late.shell.theme
            panelOpen: pilotPanel.open && !!pilotPanel.screen && pilotPanel.screen.name === modelData.name
        }
    }
}
