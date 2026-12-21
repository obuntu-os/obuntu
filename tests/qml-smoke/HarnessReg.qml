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
    // The window's own content item has no QML engine to grab with: move its children
    // into a plain Item for the grab (same size, same order), then put them back.
    function grab(prefix) {
        let i = 0;
        r.wins.forEach(w => {
            if (!w || !w.visible || !w.contentItem) return;
            const ci = w.contentItem;
            const kids = [];
            for (let k = 0; k < ci.children.length; k++) kids.push(ci.children[k]);
            if (!kids.length) return;
            const box = Qt.createQmlObject("import QtQuick; Item {}", ci);
            box.width = w.width; box.height = w.height;
            kids.forEach(k => k.parent = box);
            const n = prefix + "-" + (i++) + "-" + (w.stubName || "win") + ".png";
            box.grabToImage(res => {
                res.saveToFile(n);
                kids.forEach(k => k.parent = ci);
                box.destroy();
            });
        });
        return i;
    }
}
