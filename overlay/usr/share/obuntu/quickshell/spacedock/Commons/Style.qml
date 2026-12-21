pragma Singleton
import QtQuick
import Quickshell
import Quickshell.Io

// Live qs.Commons.Style singleton bridging Obuntu's typography, corner radius
// and reduced-motion preferences into priard/spacedock.
QtObject {
    id: styleRoot

    property real fontScale: 1.0
    property int cornerRadius: 8
    property bool reduceMotion: false
    property string fontFamily: "Inter"

    readonly property QtObject font: QtObject {
        readonly property string family: styleRoot.fontFamily
    }

    readonly property int normalBorderWidth: 1
    readonly property color normalBorderColor: Color.border
    readonly property color hoverFill: Qt.rgba(Color.foreground.r, Color.foreground.g, Color.foreground.b, 0.10)
    readonly property color selectedAccentFill: Qt.rgba(Color.accent.r, Color.accent.g, Color.accent.b, 0.22)

    readonly property QtObject spacing: QtObject {
        readonly property int xxs: 2
        readonly property int xs: 4
        readonly property int sm: 6
        readonly property int md: 8
        readonly property int lg: 12
        readonly property int xl: 16
        readonly property int xxl: 20
        readonly property int huge: 24
        readonly property int dropdownWidth: 220
        readonly property int popupRowHeight: 32
        readonly property int rowPaddingX: 10
    }

    function duration(ms) {
        return reduceMotion ? 0 : Math.max(0, Math.round(ms));
    }

    property var _cornersWatcher: FileView {
        path: (Quickshell.env("XDG_CONFIG_HOME") || (Quickshell.env("HOME") + "/.config")) + "/obuntu/corners.json"
        printErrors: false
        watchChanges: true
        onFileChanged: reload()
        onLoaded: {
            try {
                const j = JSON.parse(text());
                if (j && typeof j.radius === "number") styleRoot.cornerRadius = Math.max(0, Math.min(20, Math.round(j.radius)));
            } catch (e) {}
        }
    }

    property var _fontWatcher: FileView {
        path: (Quickshell.env("XDG_CONFIG_HOME") || (Quickshell.env("HOME") + "/.config")) + "/obuntu/font.json"
        printErrors: false
        watchChanges: true
        onFileChanged: reload()
        onLoaded: {
            try {
                const j = JSON.parse(text());
                if (j && j.ui) styleRoot.fontFamily = String(j.ui);
            } catch (e) {}
        }
    }

    property var _motionWatcher: FileView {
        path: (Quickshell.env("XDG_CONFIG_HOME") || (Quickshell.env("HOME") + "/.config")) + "/obuntu/motion.json"
        printErrors: false
        watchChanges: true
        onFileChanged: reload()
        onLoaded: {
            try {
                const j = JSON.parse(text());
                if (j && typeof j.reduced === "boolean") styleRoot.reduceMotion = j.reduced;
            } catch (e) {}
        }
    }
}
