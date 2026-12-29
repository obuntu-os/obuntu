import Quickshell
import Quickshell.Io
import QtQuick
import QtQuick.Layouts
import qs.controls
import qs.theme

// Options for any row in Super+Space and the All apps screen: right-click it, or press the Menu
// key / Shift+F10 on the picked row. What it offers depends on the kind of row:
//   app      Open, Open in new window (if it has one), Add to favourites, Pin to dock, App info, Uninstall…
//   webapp   Open, Add to favourites, Pin to dock, Remove web app…
//   action   (menu groups, settings, toggles) Open, Pin to favourites, Assign keyboard shortcut…, Copy command
//   file     Open, Open with…, Open with Windows app… (once one is added), Open containing folder, Copy path
//   calc / ai / files   Copy result, Ask AI / Search files, Copy text
// Uninstall asks here first, names what will be removed and refuses core apps with a plain reason.
// The window owns the search box, so keys reach this through handleKey(); everything except
// App info and Uninstall goes out as the chosen(id, row) signal.
Rectangle {
    id: cm

    property var row: null              // the result row the menu is for
    readonly property var app: cm.row && cm.row.kind === "app" ? cm.row.app : null     // its DesktopEntry
    readonly property string kind: !cm.row ? "" : (cm.row.kind === "app" && String(cm.row.app && cm.row.app.id).indexOf("obuntu-webapp-") === 0) ? "webapp" : cm.row.kind
    property bool pinned: false
    property bool fav: false            // already a favourite
    property string mode: "menu"        // menu | info | confirm
    property point lastPtr: Qt.point(-1, -1)   // last pointer position over the menu (-1: none since it opened)
    property int sel: 0                 // picked menu item
    property int btnSel: 0              // confirm: 0 Cancel, 1 Uninstall
    property bool kb: false             // keys were used: draw the focus ring
    property var info: null             // obuntu-app info, null while it is read
    property bool planned: false        // info includes what else apt would remove

    signal chosen(string id, var row)   // open, openwith, new, fav, pin, shortcut, copy, folder, winapp, ask, search
    signal uninstall(var app, var info)
    signal closed()

    readonly property string appName: app ? app.name : (cm.row ? (cm.row.label || "") : "")
    readonly property bool isApp: cm.kind === "app" || cm.kind === "webapp"
    readonly property var newWindowAction: {
        const acts = cm.app && cm.app.actions ? cm.app.actions : [];
        for (let i = 0; i < acts.length; i++)
            if (/new[-_ ]?window/i.test(acts[i].id + " " + acts[i].name) && !/private|incognito/i.test(acts[i].id + " " + acts[i].name)) return acts[i];
        return null;
    }
    readonly property var shown: {
        const k = cm.kind;
        const favItem = (k === "app" || k === "webapp")
            ? { id: "fav", label: cm.fav ? "Remove from favourites" : "Add to favourites", glyph: "󰓎" }
            : { id: "fav", label: cm.fav ? "Unpin from favourites" : "Pin to favourites", glyph: "󰓎" };
        const out = [];
        if (k === "app" || k === "webapp") {
            out.push({ id: "open", label: "Open", glyph: "󰐊" });
            if (cm.newWindowAction) out.push({ id: "new", label: "Open in new window", glyph: "󰖲" });
            out.push(favItem);
            out.push({ id: "pin", label: cm.pinned ? "Unpin from dock" : "Pin to dock", glyph: "󰐃" });
            if (k === "app") {
                out.push({ id: "info", label: "App info", glyph: "󰋼" });
                out.push({ id: "uninstall", label: "Uninstall…", glyph: "󰆴", danger: true });
            } else out.push({ id: "uninstall", label: "Remove web app…", glyph: "󰆴", danger: true });
        } else if (k === "action") {
            out.push({ id: "open", label: "Open", glyph: "󰐊" });
            out.push(favItem);
            if (cm.canShortcut) out.push({ id: "shortcut", label: "Assign keyboard shortcut…", glyph: "󰌌" });
            if (cm.canShortcut) out.push({ id: "copy", label: "Copy command", glyph: "󰆏" });
        } else if (k === "file") {
            out.push({ id: "open", label: "Open", glyph: "󰐊" });
            out.push({ id: "openwith", label: "Open with…", glyph: "󰀻" });
            if (cm.canWindows) out.push({ id: "winapp", label: "Open with Windows app…", glyph: "󰖳" });
            out.push({ id: "folder", label: "Open containing folder", glyph: "󰉋" });
            out.push({ id: "copy", label: "Copy path", glyph: "󰆏" });
        } else if (k === "calc") {
            out.push({ id: "copy", label: "Copy result", glyph: "󰆏" });
        } else if (k === "window") {
            out.push({ id: "open", label: "Focus window", glyph: "󰖯" });
            out.push({ id: "copy", label: "Copy title", glyph: "󰆏" });
        } else if (k === "url") {
            out.push({ id: "open", label: "Open in browser", glyph: "󰖟" });
            out.push({ id: "copy", label: "Copy URL", glyph: "󰆏" });
        } else if (k === "ai") {
            out.push({ id: "open", label: "Ask AI", glyph: "✦" });
            out.push({ id: "copy", label: "Copy text", glyph: "󰆏" });
        } else if (k === "files") {
            out.push({ id: "open", label: "Search files", glyph: "󰈞" });
            out.push({ id: "copy", label: "Copy text", glyph: "󰆏" });
        }
        return out;
    }
    property bool canShortcut: true     // an action with a command behind it
    property bool canWindows: false     // a file row, and the person has added a Windows app (obuntu-winapp)
    // What the confirm step shows: why not, or what goes
    readonly property string removeVerb: cm.kind === "webapp" ? "Remove" : "Uninstall"
    readonly property string confirmText: {
        if (!cm.info) return "Checking " + cm.appName + "…";
        if (!cm.info.removable) return cm.info.reason || (cm.appName + " can't be removed.");
        return "This removes " + (cm.info.what || cm.appName) + "."
            + (cm.info.also && cm.info.also.length ? "\nAlso removes: " + cm.info.also.slice(0, 6).join(", ") + (cm.info.also.length > 6 ? " and " + (cm.info.also.length - 6) + " more" : "") + "." : "")
            + "\n" + (cm.info.data_note || "Your personal files, settings, and project folders are kept.")
            + (cm.info.needs_root ? "\nYou'll be asked for your password." : "");
    }
    readonly property bool canConfirm: !!cm.info && cm.info.removable === true && cm.planned

    visible: false
    width: 288
    implicitHeight: body.implicitHeight + 10
    height: implicitHeight
    radius: Theme.menuRadius(Theme.radiusMd)
    color: Theme.sheetBg
    border.width: 1
    border.color: Theme.c.border
    z: 20
    Accessible.role: Accessible.PopupMenu
    Accessible.name: "Options for " + cm.appName
    // Every click, press and wheel turn on the menu's padding stays here: none reaches the list underneath
    MouseArea {
        anchors.fill: parent
        acceptedButtons: Qt.AllButtons
        onPressed: m => m.accepted = true
        onWheel: w => w.accepted = true
    }

    // ---------- open / close ----------
    function openFor(row, pinned, fav, keyboard) {
        cm.row = row;
        cm.pinned = pinned;
        cm.fav = fav;
        cm.mode = "menu";
        cm.sel = 0;
        cm.lastPtr = Qt.point(-1, -1);
        cm.kb = !!keyboard;
        cm.info = null;
        cm.planned = false;
        cm.visible = true;
        if (cm.kind === "app") cm.fetch(false);
    }
    function close() {
        if (!cm.visible) return;
        cm.visible = false;
        cm.row = null;
        cm.info = null;
        cm.closed();
    }

    // ---------- source, version, size, and whether it may go (obuntu-app) ----------
    property var reqApp: null
    property bool reqPlan: false
    property bool wantPlan: false
    function fetch(plan) {
        if (!cm.app || !cm.isApp) return;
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
        const r = cm.row;
        if (!r) return;
        if (id === "info") cm.mode = "info";
        else if (id === "uninstall") { cm.mode = "confirm"; cm.btnSel = 0; cm.planned = false; cm.fetch(true); }
        else { cm.chosen(id, r); cm.close(); }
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
                    // Only a pointer that really moved picks a row: a menu that opens under a resting pointer makes Qt send a
                    // synthetic position, which would yank the keyboard choice to the hovered row (the first event is just noted).
                    onPositionChanged: m => {
                        const p = ma.mapToItem(null, m.x, m.y);
                        const first = cm.lastPtr.x < -0.5;
                        const moved = Math.abs(p.x - cm.lastPtr.x) + Math.abs(p.y - cm.lastPtr.y) >= 1;
                        cm.lastPtr = p;
                        if (!first && moved) { cm.sel = index; cm.kb = false; }
                    }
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
                text: cm.info && !cm.info.removable ? "Can't " + cm.removeVerb.toLowerCase() + " " + cm.appName : cm.removeVerb + " " + cm.appName + "?"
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
                    ObButton { id: goBtn; text: cm.removeVerb; kind: "danger"; enabled_: cm.canConfirm; onClicked: cm.confirmPick(1) }
                    Rectangle { anchors.fill: parent; anchors.margins: -2; radius: height / 2; color: "transparent"; border.width: Theme.focusWidth; border.color: Theme.focusRing; visible: cm.kb && cm.btnSel === 1 }
                }
            }
        }
    }
}
