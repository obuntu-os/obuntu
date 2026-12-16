pragma Singleton
import Quickshell
import QtQuick

// Offscreen harness registry: every stub window, for `qs ipc call harness ...`
Singleton {
    id: r
    property var wins: []
    function add(w) { r.wins = r.wins.concat([w]); }
    function visibleCount() { return r.wins.filter(w => w && w.visible).length; }
    function describe() {
        return r.wins.filter(w => w && w.visible).map(w => (w.stubName || "win") + " " + w.width + "x" + w.height + (w.implicitHeight !== w.height ? "(implicit " + w.implicitHeight + ")" : "")).join("; ");
    }
    function keyboard() {
        return r.wins.filter(w => w && w.visible && w.stubKeyboard).map(w => w.stubName || "win").join("; ");
    }
    // The window's own content item has no QML engine to grab with, so grab its
    // largest child (panels draw everything inside one root item)
    function grab(prefix) {
        let i = 0;
        r.wins.forEach(w => {
            if (!w || !w.visible || !w.contentItem) return;
            let best = null;
            const kids = w.contentItem.children;
            // (an empty full-size MouseArea loses to the item that holds the content)
            const score = it => it.width * it.height * (it.children.length > 0 ? 2 : 1);
            for (let k = 0; k < kids.length; k++)
                if (kids[k].visible && (!best || score(kids[k]) > score(best))) best = kids[k];
            if (!best || best.width < 1 || best.height < 1) return;
            const n = prefix + "-" + (i++) + "-" + (w.stubName || "win") + ".png";
            best.grabToImage(res => res.saveToFile(n));
        });
        return i;
    }
}
