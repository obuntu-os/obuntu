import QtQuick
import Quickshell

// Bridges priard/spacedock's apps-grid button to Obuntu's native All apps grid.
Item {
    id: grid
    property var dock: null
    property var library: null

    function toggle() {
        Quickshell.execDetached(["obuntu-menu", "grid"]);
    }
}
