pragma Singleton
import QtQuick
import Quickshell

// Minimal qs.Commons.Util singleton for priard/spacedock.
QtObject {
    function alpha(color, a) {
        const c = Qt.color(color);
        return Qt.rgba(c.r, c.g, c.b, Math.max(0, Math.min(1, Number(a))));
    }

    function execArgv(argv) {
        if (!argv || !argv.length) return;
        Quickshell.execDetached(Array.from(argv).map(x => String(x)));
    }
}
