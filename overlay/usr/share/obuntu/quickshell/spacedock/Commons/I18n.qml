pragma Singleton
import QtQuick
import Quickshell

// Minimal qs.Commons.I18n singleton for priard/spacedock.
QtObject {
    readonly property string language: {
        const lang = String(Quickshell.env("LC_MESSAGES") || Quickshell.env("LANG") || "en");
        const code = lang.split(/[._@]/)[0].toLowerCase();
        return code || "en";
    }

    function formatNumber(n) {
        const num = Number(n);
        if (!isFinite(num)) return String(n || "0");
        return Math.round(num).toLocaleString();
    }
}
