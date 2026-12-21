pragma Singleton
import QtQuick
import Quickshell

// Minimal qs.Commons.Util singleton for priard/spacedock.
QtObject {
    function alpha(color, a) {
        const c = Qt.color(color);
        const n = Number(a);
        return Qt.rgba(c.r, c.g, c.b, Math.max(0, Math.min(1, isNaN(n) ? 1 : n)));
    }

    function blend(a, b, t) {
        const ca = Qt.color(a);
        const cb = Qt.color(b);
        const k = Math.max(0, Math.min(1, Number(t)));
        return Qt.rgba(ca.r + (cb.r - ca.r) * k, ca.g + (cb.g - ca.g) * k, ca.b + (cb.b - ca.b) * k, 1.0);
    }

    function execArgv(argv) {
        if (!argv || !argv.length) return;
        Quickshell.execDetached(Array.from(argv).map(x => String(x)));
    }
}
