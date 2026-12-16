import Quickshell
import Quickshell.Io
import QtQuick
import QtQuick.Layouts
import qs.controls
import qs.theme

// Options for one app in Super+Space: right-click it, or press the Menu key / Shift+F10
// on the picked row. Open, Open in new window (when the app has one), Pin to dock / Unpin,
// App info (source, version, size) and Uninstall…, which asks here first, names what will
// be removed and refuses core apps with a plain reason. The overlay owns the search box,
// so keys reach this through handleKey(); the actions go out as signals.
Rectangle {
    id: cm

    property var app: null              // the DesktopEntry
    property bool pinned: false
    property string mode: "menu"        // menu | info | confirm
    property int sel: 0                 // picked menu item
    property int btnSel: 0              // confirm: 0 Cancel, 1 Uninstall
    property bool kb: false             // keys were used: draw the focus ring
    property var info: null             // obuntu-app info, null while it is read
    property bool planned: false        // info includes what else apt would remove

    signal openApp(var app)
    signal newWindow(var action)
    signal togglePin(var app)
    signal uninstall(var app, var info)
    signal closed()

    readonly property string appName: app ? app.name : ""
    readonly property var newWindowAction: {
        const acts = cm.app && cm.app.actions ? cm.app.actions : [];
        for (let i = 0; i < acts.length; i++)
            if (/new[-_ ]?window/i.test(acts[i].id + " " + acts[i].name) && !/private|incognito/i.test(acts[i].id + " " + acts[i].name)) return acts[i];
        return null;
    }
    readonly property var shown: {
        const out = [{ id: "open", label: "Open", glyph: "󰐊" }];
        if (cm.newWindowAction) out.push({ id: "new", label: "Open in new window", glyph: "󰖲" });
        out.push({ id: "pin", label: cm.pinned ? "Unpin from dock" : "Pin to dock", glyph: "󰐃" });
        out.push({ id: "info", label: "App info", glyph: "󰋼" });
        out.push({ id: "uninstall", label: "Uninstall…", glyph: "󰆴", danger: true });
        return out;
    }
    // What the confirm step shows: why not, or what goes
    readonly property string confirmText: {
        if (!cm.info) return "Checking " + cm.appName + "…";
        if (!cm.info.removable) return cm.info.reason || (cm.appName + " can't be removed.");
        return "This removes " + (cm.info.what || cm.appName) + "."
            + (cm.info.also && cm.info.also.length ? "\nAlso removes: " + cm.info.also.slice(0, 6).join(", ") + (cm.info.also.length > 6 ? " and " + (cm.info.also.length - 6) + " more" : "") + "." : "")
            + (cm.info.needs_root ? "\nYou'll be asked for your password." : "");
    }
    readonly property bool canConfirm: !!cm.info && cm.info.removable === true && cm.planned

    visible: false
    width: 288
    implicitHeight: body.implicitHeight + 10
    height: implicitHeight
    radius: Theme.radiusMd
    color: Theme.c.bg
    border.width: 1
    border.color: Theme.c.border
    z: 20
    Accessible.role: Accessible.PopupMenu
    Accessible.name: "Options for " + cm.appName
    MouseArea { anchors.fill: parent }          // clicks inside never reach the list underneath

    // ---------- open / close ----------
    function openFor(app, pinned, keyboard) {
        cm.app = app;
        cm.pinned = pinned;
        cm.mode = "menu";
        cm.sel = 0;
        cm.kb = !!keyboard;
        cm.info = null;
        cm.planned = false;
        cm.visible = true;
        cm.fetch(false);
    }
    function close() {
        if (!cm.visible) return;
        cm.visible = false;
        cm.app = null;
        cm.info = null;
        cm.closed();
    }

    // ---------- source, version, size, and whether it may go (obuntu-app) ----------
    property var reqApp: null
    property bool reqPlan: false
    property bool wantPlan: false
    function fetch(plan) {
        if (!cm.app) return;
        if (infoProc.running) { cm.wantPlan = cm.wantPlan || plan; return; }
        cm.reqApp = cm.app;
        cm.reqPlan = plan;
        infoProc.command = ["obuntu-app", "info", cm.app.id].concat(plan ? ["--plan"] : []);
        infoProc.running = true;
    }
    Process {
        id: infoProc
        stdout: StdioCollector {
            onStreamFinished: {
                if (cm.reqApp !== cm.app) { if (cm.app) cm.fetch(cm.wantPlan); return; }
                let j = null;
                try { j = JSON.parse(this.text); } catch (e) {}
                cm.info = j || { removable: false, reason: "Could not check this app." };
                cm.planned = cm.reqPlan;
                if (cm.wantPlan && !cm.planned) { cm.wantPlan = false; cm.fetch(true); }
                else cm.wantPlan = false;
            }
        }
    }

    // ---------- actions ----------
    function pick(id) {
        const a = cm.app;
        if (!a) return;
        if (id === "open") { cm.openApp(a); cm.close(); }
        else if (id === "new") { cm.newWindow(cm.newWindowAction); cm.close(); }
        else if (id === "pin") { cm.togglePin(a); cm.close(); }
        else if (id === "info") { cm.mode = "info"; }
        else if (id === "uninstall") { cm.mode = "confirm"; cm.btnSel = 0; cm.planned = false; cm.fetch(true); }
    }
    function confirmPick(i) {
        if (i === 1 && cm.canConfirm) { const a = cm.app, inf = cm.info; cm.close(); cm.uninstall(a, inf); }
        else cm.mode = "menu";
    }
    // Plain-text view of what is shown (tests and screen-reader checks)
    function describe() {
        if (!cm.visible) return "closed";
        if (cm.mode === "menu") return "menu|" + cm.sel + "|" + cm.shown.map(i => i.label).join(";");
        if (cm.mode === "info") return "info|" + cm.infoRows().map(r => r[0] + ": " + r[1]).join(";");
        return "confirm|" + cm.btnSel + "|" + cm.confirmText.replace(/\n/g, " ");
    }
    function infoRows() {
        const i = cm.info;
        if (!i) return [["Source", "Checking…"]];
        const rows = [["Source", (i.source_label || "") + (i.scope === "system" ? " (system)" : "")]];
        if (i.package) rows.push(["Package", i.package]);
        if (i.version) rows.push(["Version", i.version]);
        if (i.size_text) rows.push(["Size", i.size_text]);
        rows.push(["Uninstall", i.removable ? "Allowed" : (i.reason || "Not allowed")]);
        return rows;
    }

    // Keys while the menu is up (the overlay forwards every key; all are consumed: the menu is modal)
    function handleKey(ev) {
        if (!cm.visible) return false;
        const k = ev.key;
        if (k === Qt.Key_Shift || k === Qt.Key_Control || k === Qt.Key_Alt || k === Qt.Key_Meta) return false;
        cm.kb = true;
        if (k === Qt.Key_Escape || Theme.isMenuKey(ev)) {
            if (cm.mode === "menu") cm.close(); else cm.mode = "menu";
        } else if (cm.mode === "menu") {
            const n = cm.shown.length;
            if (k === Qt.Key_Down || k === Qt.Key_Tab) cm.sel = (cm.sel + 1) % n;
            else if (k === Qt.Key_Up || k === Qt.Key_Backtab) cm.sel = (cm.sel - 1 + n) % n;
            else if (k === Qt.Key_Home) cm.sel = 0;
            else if (k === Qt.Key_End) cm.sel = n - 1;
            else if (k === Qt.Key_Left) cm.close();
            else if (Theme.isActivate(ev)) cm.pick(cm.shown[cm.sel].id);
        } else if (cm.mode === "info") {
            if (k === Qt.Key_Left || Theme.isActivate(ev)) cm.mode = "menu";
        } else {
            if (k === Qt.Key_Left || k === Qt.Key_Right || k === Qt.Key_Tab || k === Qt.Key_Backtab) cm.btnSel = cm.canConfirm ? 1 - cm.btnSel : 0;
            else if (Theme.isActivate(ev)) cm.confirmPick(cm.btnSel);
        }
        return true;
    }

    // ---------- look ----------
    ColumnLayout {
        id: body
        anchors.left: parent.left
        anchors.right: parent.right
        anchors.top: parent.top
        anchors.margins: 5
        spacing: 0

        // menu
        Repeater {
            model: cm.mode === "menu" ? cm.shown : []
            delegate: Item {
                id: it
                required property var modelData
                required property int index
                readonly property bool on: cm.sel === index
                Layout.fillWidth: true
                implicitHeight: 30
                Accessible.role: Accessible.MenuItem
                Accessible.name: modelData.label.replace(/…$/, "")
                Accessible.selected: it.on
                Accessible.onPressAction: cm.pick(modelData.id)
                Rectangle {
                    anchors.fill: parent
                    radius: Theme.radiusSm
                    color: it.on || ma.containsMouse ? Theme.alpha(modelData.danger ? Theme.c.red : Theme.c.accent, Theme.selectedAlpha) : "transparent"
                    border.width: it.on && cm.kb ? Theme.focusWidth : 0
                    border.color: Theme.focusRing
                }
                RowLayout {
                    anchors.fill: parent
                    anchors.leftMargin: Theme.space2
                    anchors.rightMargin: Theme.space2
                    spacing: Theme.space2
                    Text { text: modelData.glyph; color: modelData.danger ? Theme.redText : Theme.c.muted; font.family: Theme.mono; font.pixelSize: Theme.icon; Layout.preferredWidth: 20 }
                    Text { Layout.fillWidth: true; text: modelData.label; color: modelData.danger ? Theme.redText : Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.text; elide: Text.ElideRight }
                }
                MouseArea {
                    id: ma
                    anchors.fill: parent
                    hoverEnabled: true
                    cursorShape: Qt.PointingHandCursor
                    onPositionChanged: { cm.sel = index; cm.kb = false; }
                    onClicked: cm.pick(modelData.id)
                }
            }
        }

        // app info
        ColumnLayout {
            visible: cm.mode === "info"
            Layout.fillWidth: true
            Layout.margins: Theme.space2
            spacing: Theme.space2
            Text { text: cm.appName; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textLg; font.weight: Font.DemiBold; elide: Text.ElideRight; Layout.fillWidth: true }
            Repeater {
                model: cm.mode === "info" ? cm.infoRows() : []
                delegate: RowLayout {
                    required property var modelData
                    Layout.fillWidth: true
                    spacing: Theme.space2
                    Text { text: modelData[0]; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textMd; Layout.preferredWidth: 64; Layout.alignment: Qt.AlignTop }
                    Text { text: modelData[1]; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textMd; wrapMode: Text.Wrap; Layout.fillWidth: true }
                }
            }
            ObButton { text: "Back"; kind: "ghost"; Layout.alignment: Qt.AlignRight; onClicked: cm.mode = "menu" }
        }

        // uninstall: confirm here, never remove on the first click
        ColumnLayout {
            visible: cm.mode === "confirm"
            Layout.fillWidth: true
            Layout.margins: Theme.space2
            spacing: Theme.space2
            Text {
                Layout.fillWidth: true
                text: cm.info && !cm.info.removable ? "Can't uninstall " + cm.appName : "Uninstall " + cm.appName + "?"
                color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textLg; font.weight: Font.DemiBold
                wrapMode: Text.Wrap
            }
            Text {
                Layout.fillWidth: true
                text: cm.confirmText
                color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textMd
                wrapMode: Text.Wrap
                Accessible.role: Accessible.StaticText
                Accessible.name: text
            }
            RowLayout {
                Layout.alignment: Qt.AlignRight
                spacing: Theme.space2
                Item {
                    implicitWidth: cancelBtn.implicitWidth; implicitHeight: cancelBtn.implicitHeight
                    ObButton { id: cancelBtn; text: cm.info && !cm.info.removable ? "Back" : "Cancel"; kind: "ghost"; onClicked: cm.confirmPick(0) }
                    Rectangle { anchors.fill: parent; anchors.margins: -2; radius: height / 2; color: "transparent"; border.width: Theme.focusWidth; border.color: Theme.focusRing; visible: cm.kb && cm.btnSel === 0 }
                }
                Item {
                    visible: !cm.info || cm.info.removable
                    implicitWidth: goBtn.implicitWidth; implicitHeight: goBtn.implicitHeight
                    ObButton { id: goBtn; text: "Uninstall"; kind: "danger"; enabled_: cm.canConfirm; onClicked: cm.confirmPick(1) }
                    Rectangle { anchors.fill: parent; anchors.margins: -2; radius: height / 2; color: "transparent"; border.width: Theme.focusWidth; border.color: Theme.focusRing; visible: cm.kb && cm.btnSel === 1 }
                }
            }
        }
    }
}
