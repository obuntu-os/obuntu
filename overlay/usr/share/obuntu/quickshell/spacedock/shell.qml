//@ pragma AppId dev.obuntu.spacedock
import QtQuick
import Quickshell
import Quickshell.Io
import qs.Commons as Commons

// Obuntu Quickshell host for upstream priard/spacedock.
// Loads upstream Spacedock.qml from OBUNTU_SPACEDOCK_DIR, provides live-themed
// qs.Commons singletons, bridges Obuntu's app library/grid via omarchyPath, and
// attaches live per-app window previews (AppWindowPreview.qml) to every dock.
ShellRoot {
    id: host

    readonly property string upstreamDir: {
        const envDir = Quickshell.env("OBUNTU_SPACEDOCK_DIR");
        if (envDir) return envDir;
        const dataHome = Quickshell.env("XDG_DATA_HOME") || (Quickshell.env("HOME") + "/.local/share");
        return dataHome + "/obuntu/spacedock/upstream";
    }

    readonly property string omarchyPath: {
        const envDir = Quickshell.env("OBUNTU_SPACEDOCK_OMARCHY");
        if (envDir) return envDir;
        return decodeURIComponent(Qt.resolvedUrl("omarchy").toString().replace(/^file:\/\//, ""));
    }

    property var manifestObj: ({ id: "priard.spacedock", name: "Spacedock", version: "" })
    property string previewsMode: "on"
    // Eagerly touch Commons.Color so Obuntu's high-contrast theme watcher is active before Spacedock loads.
    readonly property var palette: Commons.Color

    FileView {
        id: manifestFile
        path: host.upstreamDir + "/manifest.json"
        printErrors: false
        onLoaded: {
            try {
                const j = JSON.parse(text());
                if (j) host.manifestObj = j;
            } catch (e) {}
        }
    }

    FileView {
        id: dockSettingsFile
        path: (Quickshell.env("XDG_CONFIG_HOME") || (Quickshell.env("HOME") + "/.config")) + "/obuntu/dock-settings.json"
        printErrors: false
        watchChanges: true
        onFileChanged: reload()
        onLoaded: {
            try {
                const j = JSON.parse(text());
                host.previewsMode = (j && j.previews === "off") ? "off" : "on";
            } catch (e) {}
        }
    }

    QtObject {
        id: shellBridge
        readonly property var appLibrary: null
    }

    Loader {
        id: spacedockLoader
        Component.onCompleted: {
            if (host.upstreamDir.length > 0) {
                setSource("file://" + host.upstreamDir + "/Spacedock.qml", {
                    shell: shellBridge,
                    omarchyPath: host.omarchyPath,
                    manifest: Qt.binding(function() { return host.manifestObj; })
                });
            }
        }
        onStatusChanged: {
            if (status === Loader.Error) {
                console.error("[obuntu-spacedock] Failed to load Spacedock.qml from " + host.upstreamDir);
            }
        }
    }

    // Attach Obuntu's live per-app window preview popup to every Spacedock DockWindow
    Variants {
        model: (spacedockLoader.item && spacedockLoader.item.dockWindows) ? spacedockLoader.item.dockWindows : []
        delegate: AppWindowPreview {
            required property var modelData
            dockWindow: modelData
            spacedock: spacedockLoader.item
            previewsMode: host.previewsMode
        }
    }
}
