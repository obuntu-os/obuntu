import Quickshell
import Quickshell.Wayland
import Quickshell.Widgets
import Quickshell.Io
import QtQuick
import QtQuick.Shapes
import QtQuick.Layouts

// Razor-thin obsidian bottom command dock (36px, sharp 4px radius, monochrome glyphs, 2px active bar)
// Zero Ubuntu candy-coloured tiles or GNOME 9-dot grid.
// Hide/show live via `obuntu-toggle dock` (Appearance -> Dock Toggle).
// Custom pins live in ~/.config/obuntu/dock.json ([{name, glyph, hint, cmd, appIds}]).
PanelWindow {
    id: dock
    required property var theme
    property bool hiddenByUser: false

    visible: !hiddenByUser
    anchors.bottom: true
    margins.bottom: 6
    exclusiveZone: visible ? (implicitHeight + 6) : 0
    implicitWidth: row.implicitWidth + 16
    implicitHeight: 36
    color: "transparent"
    WlrLayershell.namespace: "obuntu-dock"

    FileView {
        path: Quickshell.env("HOME") + "/.config/obuntu/dock-hidden"
        watchChanges: true
        onFileChanged: reload()
        onLoaded: dock.hiddenByUser = (text().trim() === "1")
        onLoadFailed: dock.hiddenByUser = false
    }

    // Minimal 1.7px stroke monochrome SVG glyphs (matches TopBar & Go... aesthetic)
    readonly property var glyphs: ({
        terminal: "M4 17l6-5-6-5 M12 17h8",
        files:    "M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z",
        browser:  "M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18z M3 12h18 M12 3c3 3.5 3 14.5 0 18 M12 3c-3 3.5-3 14.5 0 18",
        monitor:  "M3 12h4l3-7 4 14 3-7h4",
        ai:       "M12 3l2.2 6.8L21 12l-6.8 2.2L12 21l-2.2-6.8L3 12l6.8-2.2z",
        settings: "M4 7h10 M18 7h2 M4 17h2 M10 17h10 M14 7a2 2 0 1 0 4 0a2 2 0 1 0-4 0 M6 17a2 2 0 1 0 4 0a2 2 0 1 0-4 0"
    })

    property var pins: [
        { name: "Terminal", hint: "Super+↵",       glyph: "terminal", cmd: "footclient || foot", appIds: ["foot", "footclient", "obuntu-welcome"] },
        { name: "Browser",  hint: "Super+Shift+B", glyph: "browser",  cmd: "obuntu-launch browser", appIds: ["brave-browser", "chromium", "firefox"] },
        { name: "Files",    hint: "Super+Shift+F", glyph: "files",    cmd: "obuntu-launch files", appIds: ["thunar", "Thunar"] },
        { name: "Monitor",  hint: "Super+Shift+T", glyph: "monitor",  cmd: "footclient --app-id=obuntu-float -e btop || foot --app-id=obuntu-float -e btop", appIds: ["obuntu-float"] },
        { name: "Ask AI",   hint: "Super+A",       glyph: "ai",       cmd: "obuntu-ai overlay", appIds: ["obuntu-ai"] },
        { name: "Setup",    hint: "Super+Ctrl+S",  glyph: "settings", cmd: "obuntu-menu setup", appIds: [] }
    ]

    FileView {
        path: Quickshell.env("HOME") + "/.config/obuntu/dock.json"
        watchChanges: true
        onFileChanged: reload()
        onLoaded: {
            try {
                const p = JSON.parse(text());
                if (Array.isArray(p) && p.length) dock.pins = p;
            } catch (e) {}
        }
    }

    function openWindow(appIds) {
        const all = ToplevelManager.toplevels.values;
        for (let i = 0; i < all.length; i++)
            if (appIds.indexOf(all[i].appId) >= 0) return all[i];
        return null;
    }

    // Crisp flat obsidian strip matching TopBar & Go... card
    Rectangle {
        anchors.fill: parent
        radius: 4
        color: dock.theme.bg
        opacity: 0.96
        border.width: 1
        border.color: dock.theme.border
    }

    RowLayout {
        id: row
        anchors.centerIn: parent
        spacing: 2

        // Obuntu mark launcher (left anchor, mirrors TopBar -> Go... Super+Space)
        Item {
            id: menuBtn
            implicitWidth: 34
            implicitHeight: 30

            Rectangle {
                anchors.fill: parent
                radius: 4
                color: menuMouse.containsMouse ? dock.theme.surface : "transparent"
                scale: menuMouse.containsMouse ? 1.12 : 1.0
                Behavior on scale { NumberAnimation { duration: 140; easing.type: Easing.OutBack } }
                Behavior on color { ColorAnimation { duration: 120 } }

                Shape {
                    anchors.centerIn: parent
                    width: 16
                    height: 16
                    preferredRendererType: Shape.CurveRenderer
                    ShapePath {
                        fillColor: "transparent"
                        strokeColor: menuMouse.containsMouse ? dock.theme.cyan : dock.theme.accent
                        strokeWidth: 2.2
                        capStyle: ShapePath.RoundCap
                        PathSvg { path: "M12.5 9.2A5.5 5.5 0 1 1 7.0 3.7" }
                    }
                    ShapePath {
                        fillColor: menuMouse.containsMouse ? dock.theme.accent2 : dock.theme.accent
                        strokeColor: "transparent"
                        PathSvg { path: "M10.2 1.2h4.2a1 1 0 0 1 1 1v4.2a1 1 0 0 1-1 1h-4.2a1 1 0 0 1-1-1V2.2a1 1 0 0 1 1-1z" }
                    }
                }
            }

            MouseArea {
                id: menuMouse
                anchors.fill: parent
                hoverEnabled: true
                cursorShape: Qt.PointingHandCursor
                onClicked: Quickshell.execDetached(["obuntu-menu"])
            }

            PopupWindow {
                anchor.item: menuBtn
                anchor.rect.x: menuBtn.width / 2 - implicitWidth / 2
                anchor.rect.y: -implicitHeight - 6
                implicitWidth: menuTip.implicitWidth + 14
                implicitHeight: menuTip.implicitHeight + 8
                visible: menuMouse.containsMouse
                color: "transparent"
                Rectangle {
                    anchors.fill: parent
                    radius: 2
                    color: dock.theme.bg
                    border.width: 1
                    border.color: dock.theme.border
                    Text {
                        id: menuTip
                        anchors.centerIn: parent
                        text: "Go...  Super+Space"
                        color: dock.theme.fg
                        font.family: "JetBrains Mono"
                        font.pixelSize: 11
                    }
                }
            }
        }

        // Hairline separator
        Rectangle {
            Layout.preferredWidth: 1
            Layout.preferredHeight: 16
            Layout.leftMargin: 3
            Layout.rightMargin: 3
            color: dock.theme.border
        }

        // Minimal monochrome app slots
        Repeater {
            model: dock.pins
            delegate: Item {
                id: slot
                required property var modelData
                readonly property var win: {
                    ToplevelManager.toplevels.values.length;
                    return dock.openWindow(modelData.appIds || []);
                }
                readonly property bool isOpen: slot.win !== null
                readonly property bool isFocused: slot.win !== null && slot.win.activated
                implicitWidth: 34
                implicitHeight: 30

                Rectangle {
                    id: tile
                    anchors.fill: parent
                    radius: 4
                    color: mouse.containsMouse ? dock.theme.surface : "transparent"
                    scale: mouse.containsMouse ? 1.12 : 1.0
                    Behavior on scale { NumberAnimation { duration: 140; easing.type: Easing.OutBack } }
                    Behavior on color { ColorAnimation { duration: 120 } }

                    Shape {
                        anchors.centerIn: parent
                        width: 18
                        height: 18
                        preferredRendererType: Shape.CurveRenderer
                        ShapePath {
                            strokeColor: mouse.containsMouse
                                ? dock.theme.cyan
                                : (slot.isFocused ? dock.theme.accent : (slot.isOpen ? dock.theme.fg : dock.theme.muted))
                            strokeWidth: 1.75
                            fillColor: "transparent"
                            capStyle: ShapePath.RoundCap
                            joinStyle: ShapePath.RoundJoin
                            PathSvg { path: dock.glyphs[slot.modelData.glyph] || "" }
                        }
                        transform: Scale { xScale: 0.75; yScale: 0.75 }
                    }
                }

                // Razor-thin 2px active bar (matches TopBar workspace underline)
                Rectangle {
                    anchors.horizontalCenter: parent.horizontalCenter
                    anchors.bottom: parent.bottom
                    width: slot.isFocused ? 14 : 6
                    height: 2
                    radius: 1
                    visible: slot.isOpen
                    color: slot.isFocused ? dock.theme.accent : dock.theme.muted
                    Behavior on width { NumberAnimation { duration: 100 } }
                }

                MouseArea {
                    id: mouse
                    anchors.fill: parent
                    hoverEnabled: true
                    cursorShape: Qt.PointingHandCursor
                    onClicked: {
                        if (slot.win) slot.win.activate();
                        else Quickshell.execDetached(["bash", "-lc", slot.modelData.cmd]);
                    }
                }

                PopupWindow {
                    anchor.item: tile
                    anchor.rect.x: tile.width / 2 - implicitWidth / 2
                    anchor.rect.y: -implicitHeight - 6
                    implicitWidth: label.implicitWidth + 14
                    implicitHeight: label.implicitHeight + 8
                    visible: mouse.containsMouse
                    color: "transparent"
                    Rectangle {
                        anchors.fill: parent
                        radius: 2
                        color: dock.theme.bg
                        border.width: 1
                        border.color: dock.theme.border
                        Text {
                            id: label
                            anchors.centerIn: parent
                            text: slot.modelData.hint
                                ? (slot.modelData.name + "  " + slot.modelData.hint)
                                : slot.modelData.name
                            color: dock.theme.fg
                            font.family: "JetBrains Mono"
                            font.pixelSize: 11
                        }
                    }
                }
            }
        }
    }
}
