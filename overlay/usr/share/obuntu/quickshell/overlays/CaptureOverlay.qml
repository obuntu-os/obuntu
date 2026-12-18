import Quickshell
import Quickshell.Wayland
import Quickshell.Io
import QtQuick
import QtQuick.Layouts
import qs.controls
import qs.theme

// Native Quickshell Screenshot Region Picker (`obuntu-capture`):
// Renders across all monitors on WlrLayer.Overlay with optional instant RAM-only screen freeze,
// 4-rect sharp cutout dimming, hovered window outlines, floating top-center toolbar pill, and
// touchpad-safe ergonomics (right-click / middle-click / accidental tiny slips NEVER cancel).
Scope {
    id: cap

    property var theme: Theme.c
    property bool stubMode: false

    // ---- Active request state ----
    property bool open: false
    readonly property bool ready: true
    property string reqId: ""
    property string reqMode: "region"          // region | record | ocr | qr
    property bool freeze: false
    property string resultDir: ""
    property var monitors: ({})                // { "<name>": { x, y, w, h, scale, freezePath } }
    property var boxes: []                     // [ { x, y, w, h, label } ]
    property string pickTool: "region"         // region | window
    property string activeScreenName: ""
    property string statusHint: ""
    property var lastResult: null
    property string pendingReqPath: ""
    property int openSeq: 0

    readonly property string defaultCaptureDir: (Quickshell.env("XDG_RUNTIME_DIR") || "/tmp") + "/obuntu-capture"

    Timer {
        id: hintTimer
        interval: 4000
        repeat: false
        onTriggered: cap.statusHint = ""
    }

    function showHint(msg) {
        cap.statusHint = String(msg || "");
        if (cap.statusHint.length > 0) hintTimer.restart();
        else hintTimer.stop();
    }

    function clearHint() {
        hintTimer.stop();
        cap.statusHint = "";
    }

    // ---- Lock-screen & safety guards ----
    Connections {
        target: FocusGuard
        function onLockedChanged() {
            if (FocusGuard.locked && cap.open) cap.cancel("locked");
        }
        function onScreenLocked() {
            if (cap.open) cap.cancel("locked");
        }
    }

    // ---- Request loading (pick-req.json) ----
    FileView {
        id: reqFile
        path: ""
        printErrors: false
        watchChanges: false
        onLoaded: {
            if (!cap.pendingReqPath) return;
            const loadedFrom = cap.pendingReqPath;
            cap.pendingReqPath = "";
            try {
                const parsed = JSON.parse(text());
                const slash = loadedFrom.lastIndexOf("/");
                const dir = (parsed && parsed.resultDir) ? String(parsed.resultDir)
                          : (slash > 0 ? loadedFrom.slice(0, slash) : cap.defaultCaptureDir);
                cap.applyRequest(parsed, dir);
            } catch (e) {}
        }
        onLoadFailed: {
            cap.pendingReqPath = "";
        }
    }

    function openRequest(reqPath) {
        const raw = String(reqPath || "").trim();
        const p = raw.length > 0 ? raw : (cap.defaultCaptureDir + "/pick-req.json");
        cap.pendingReqPath = p;
        if (reqFile.path === p) reqFile.reload();
        else reqFile.path = p;
        return true;
    }

    function openSpec(specObj, resDir) {
        if (typeof specObj === "string") {
            try { specObj = JSON.parse(specObj); } catch (e) { return false; }
        }
        return cap.applyRequest(specObj, resDir || (specObj && specObj.resultDir) || cap.defaultCaptureDir);
    }

    function applyRequest(parsed, resDir) {
        if (!parsed || !parsed.id) return false;
        const idStr = String(parsed.id);
        const dirStr = String(resDir || cap.defaultCaptureDir);
        if (FocusGuard.locked) {
            cap.writeResult(dirStr, idStr, { status: "cancelled", reason: "locked" });
            return false;
        }
        if (cap.open && cap.reqId !== "" && cap.reqId !== idStr) {
            cap.writeResult(cap.resultDir || dirStr, cap.reqId, { status: "cancelled", reason: "superseded" });
        }
        cap.reqId = idStr;
        cap.reqMode = String(parsed.mode || "region");
        cap.freeze = !!parsed.freeze;
        cap.resultDir = dirStr;
        cap.monitors = (parsed.monitors && typeof parsed.monitors === "object") ? parsed.monitors : ({});
        cap.boxes = Array.isArray(parsed.boxes) ? parsed.boxes : [];
        cap.pickTool = "region";
        cap.activeScreenName = "";
        cap.clearHint();
        cap.openSeq++;
        cap.clearAllDrags();
        cap.open = true;
        cap.focusAllWindows();
        return true;
    }

    function writeResult(dir, id, payload) {
        cap.lastResult = payload;
        if (!id) return;
        const outPath = String(dir || cap.defaultCaptureDir) + "/pick-res-" + String(id) + ".json";
        Quickshell.execDetached([
            "python3", "-c",
            "import os,sys\n" +
            "p=sys.argv[1]\n" +
            "d=os.path.dirname(p)\n" +
            "if d: os.makedirs(d, mode=0o700, exist_ok=True)\n" +
            "t=p+'.tmp.'+str(os.getpid())\n" +
            "fd=os.open(t, os.O_WRONLY|os.O_CREAT|os.O_TRUNC, 0o600)\n" +
            "os.write(fd, sys.argv[2].encode('utf-8'))\n" +
            "os.close(fd)\n" +
            "os.replace(t, p)\n",
            outPath,
            JSON.stringify(payload)
        ]);
    }

    function clearAllDrags() {
        const list = pickerWindows.instances || [];
        for (let i = 0; i < list.length; i++) {
            if (list[i] && typeof list[i].resetInteraction === "function") {
                list[i].resetInteraction();
            }
        }
    }

    function focusAllWindows() {
        Qt.callLater(() => {
            if (!cap.open) return;
            const list = pickerWindows.instances || [];
            for (let i = 0; i < list.length; i++) {
                if (list[i] && typeof list[i].grabKeys === "function") list[i].grabKeys();
            }
        });
    }

    function monitorForScreen(scr, winW, winH) {
        const sname = (scr && scr.name) ? String(scr.name) : "";
        const mons = cap.monitors || {};
        if (sname && mons[sname]) {
            const m = mons[sname];
            return {
                name: sname,
                x: Number(m.x || 0),
                y: Number(m.y || 0),
                w: Math.max(1, Math.round(Number(m.w || winW || 1280))),
                h: Math.max(1, Math.round(Number(m.h || winH || 800))),
                scale: Number(m.scale || 1.0),
                freezePath: String(m.freezePath || "")
            };
        }
        const keys = Object.keys(mons);
        if (keys.length === 1 && (Quickshell.screens.length <= 1 || cap.stubMode)) {
            const k = keys[0];
            const m = mons[k];
            return {
                name: k,
                x: Number(m.x || 0),
                y: Number(m.y || 0),
                w: Math.max(1, Math.round(Number(m.w || winW || 1280))),
                h: Math.max(1, Math.round(Number(m.h || winH || 800))),
                scale: Number(m.scale || 1.0),
                freezePath: String(m.freezePath || "")
            };
        }
        return {
            name: sname || "screen",
            x: Number((scr && scr.x) ? scr.x : 0),
            y: Number((scr && scr.y) ? scr.y : 0),
            w: Math.max(1, Math.round(winW || (scr ? scr.width : 1280))),
            h: Math.max(1, Math.round(winH || (scr ? scr.height : 800))),
            scale: 1.0,
            freezePath: ""
        };
    }

    function findWindowBoxAt(gx, gy, monW, monH) {
        const list = cap.boxes || [];
        let best = null;
        let bestArea = 0;
        for (let i = 0; i < list.length; i++) {
            const b = list[i];
            if (!b) continue;
            const bx = Number(b.x || 0);
            const by = Number(b.y || 0);
            const bw = Number(b.w || 0);
            const bh = Number(b.h || 0);
            if (bw < 8 || bh < 8) continue;
            // Ignore full-monitor boxes so a click on empty desktop never snap-captures the screen.
            if (bw >= monW - 2 && bh >= monH - 2) continue;
            if (gx >= bx && gx < bx + bw && gy >= by && gy < by + bh) {
                const area = bw * bh;
                if (!best || area < bestArea) {
                    best = { x: bx, y: by, w: bw, h: bh, label: String(b.label || "") };
                    bestArea = area;
                }
            }
        }
        return best;
    }

    function confirmSelection(monInfo, lx, ly, lw, lh, pickMode) {
        if (!cap.open) return false;
        const mw = Math.max(1, Math.round(monInfo.w));
        const mh = Math.max(1, Math.round(monInfo.h));
        const cx = Math.max(0, Math.min(mw - 1, Math.round(lx)));
        const cy = Math.max(0, Math.min(mh - 1, Math.round(ly)));
        const cw = Math.max(1, Math.min(mw - cx, Math.round(lw)));
        const ch = Math.max(1, Math.min(mh - cy, Math.round(lh)));
        const gx = Math.round(monInfo.x) + cx;
        const gy = Math.round(monInfo.y) + cy;
        const payload = {
            status: "ok",
            geom: gx + "," + gy + " " + cw + "x" + ch,
            monitor: String(monInfo.name || ""),
            localX: cx,
            localY: cy,
            localW: cw,
            localH: ch,
            mode: String(pickMode || "region")
        };
        const id = cap.reqId;
        const dir = cap.resultDir;
        cap.open = false;
        cap.reqId = "";
        cap.clearHint();
        cap.clearAllDrags();
        cap.writeResult(dir, id, payload);
        return true;
    }

    function cancel(reason) {
        if (!cap.open) return false;
        const id = cap.reqId;
        const dir = cap.resultDir;
        cap.open = false;
        cap.reqId = "";
        cap.clearHint();
        cap.clearAllDrags();
        const payload = reason ? { status: "cancelled", reason: String(reason) } : { status: "cancelled" };
        cap.writeResult(dir, id, payload);
        return true;
    }

    // ---- Test / IPC inspection helpers ----
    function activeWindow() {
        const list = pickerWindows.instances || [];
        if (cap.activeScreenName) {
            for (let i = 0; i < list.length; i++) {
                if (list[i] && list[i].monInfo.name === cap.activeScreenName) return list[i];
            }
        }
        return list.length > 0 ? list[0] : null;
    }

    function simulatePointer(action, x, y, button) {
        const w = cap.activeWindow();
        if (!w) return false;
        const btn = button === "right" ? Qt.RightButton
                  : button === "middle" ? Qt.MiddleButton
                  : Qt.LeftButton;
        if (action === "move") { w.handleMove(x, y); return true; }
        if (action === "press") { w.handlePress(x, y, btn); return true; }
        if (action === "release") { w.handleRelease(x, y, btn); return true; }
        if (action === "click") {
            w.handleMove(x, y);
            w.handlePress(x, y, btn);
            w.handleRelease(x, y, btn);
            return true;
        }
        return false;
    }

    function simulateDrag(x0, y0, x1, y1, button) {
        const w = cap.activeWindow();
        if (!w) return false;
        const btn = button === "right" ? Qt.RightButton
                  : button === "middle" ? Qt.MiddleButton
                  : Qt.LeftButton;
        w.handleMove(x0, y0);
        w.handlePress(x0, y0, btn);
        w.handleMove(x1, y1);
        w.handleRelease(x1, y1, btn);
        return true;
    }

    function simulateKey(name) {
        const w = cap.activeWindow();
        if (!w) return false;
        const map = {
            Esc: Qt.Key_Escape,
            Escape: Qt.Key_Escape,
            Return: Qt.Key_Return,
            Enter: Qt.Key_Return,
            Space: Qt.Key_Space,
            F: Qt.Key_F,
            f: Qt.Key_F
        };
        const k = map[name];
        if (k === undefined) return false;
        return w.handleKey(k);
    }

    function statusJson() {
        const w = cap.activeWindow();
        return JSON.stringify({
            open: cap.open,
            id: cap.reqId,
            mode: cap.reqMode,
            freeze: cap.freeze,
            pickTool: cap.pickTool,
            dragging: w ? w.dragging : false,
            hint: cap.statusHint,
            monitorCount: Object.keys(cap.monitors || {}).length,
            boxCount: (cap.boxes || []).length,
            lastResult: cap.lastResult
        });
    }

    Variants {
        id: pickerWindows
        model: Quickshell.screens

        PanelWindow {
            id: win
            required property var modelData
            readonly property var controller: cap

            screen: modelData
            visible: cap.open && !FocusGuard.locked && !FocusGuard.authOpen
            color: "transparent"
            anchors { top: true; bottom: true; left: true; right: true }
            exclusiveZone: 0
            WlrLayershell.layer: WlrLayer.Overlay
            WlrLayershell.exclusionMode: ExclusionMode.Ignore
            WlrLayershell.keyboardFocus: (cap.open && !FocusGuard.keysBlocked && !FocusGuard.authOpen)
                ? WlrKeyboardFocus.Exclusive
                : WlrKeyboardFocus.None
            WlrLayershell.namespace: "obuntu-capture-picker"

            readonly property var monInfo: cap.monitorForScreen(win.screen, win.width, win.height)
            readonly property real monX: monInfo.x
            readonly property real monY: monInfo.y
            readonly property real monW: win.width > 0 ? win.width : monInfo.w
            readonly property real monH: win.height > 0 ? win.height : monInfo.h
            readonly property string freezePath: monInfo.freezePath

            // ---- Pointer & drag state ----
            property bool dragging: false
            property real dragStartX: 0
            property real dragStartY: 0
            property real dragCurX: 0
            property real dragCurY: 0
            property real cursorX: 0
            property real cursorY: 0
            property bool hasCursor: false
            property var hoveredBox: null

            readonly property real dragX: Math.min(dragStartX, dragCurX)
            readonly property real dragY: Math.min(dragStartY, dragCurY)
            readonly property real dragW: Math.abs(dragCurX - dragStartX)
            readonly property real dragH: Math.abs(dragCurY - dragStartY)

            // Active cutout rectangle in local window coordinates (either active drag or hovered window box)
            readonly property bool hasDragCutout: win.dragging && win.dragW >= 2 && win.dragH >= 2
            readonly property bool hasHoverCutout: !win.dragging && win.hoveredBox !== null
            readonly property bool hasCutout: hasDragCutout || hasHoverCutout

            readonly property real cutX: hasDragCutout
                ? win.dragX
                : (hasHoverCutout ? Math.max(0, Math.min(win.monW, win.hoveredBox.x - win.monX)) : 0)
            readonly property real cutY: hasDragCutout
                ? win.dragY
                : (hasHoverCutout ? Math.max(0, Math.min(win.monH, win.hoveredBox.y - win.monY)) : 0)
            readonly property real cutW: hasDragCutout
                ? win.dragW
                : (hasHoverCutout ? Math.max(0, Math.min(win.monW - cutX, (win.hoveredBox.x + win.hoveredBox.w) - (win.monX + cutX))) : 0)
            readonly property real cutH: hasDragCutout
                ? win.dragH
                : (hasHoverCutout ? Math.max(0, Math.min(win.monH - cutY, (win.hoveredBox.y + win.hoveredBox.h) - (win.monY + cutY))) : 0)

            function resetInteraction() {
                win.dragging = false;
                win.dragStartX = 0;
                win.dragStartY = 0;
                win.dragCurX = 0;
                win.dragCurY = 0;
                win.hasCursor = false;
                win.hoveredBox = null;
            }

            function grabKeys() {
                if (win.visible) {
                    keyCatcher.forceActiveFocus();
                    focusRetry.restart();
                }
            }

            onVisibleChanged: {
                if (visible) win.grabKeys();
                else win.resetInteraction();
            }

            Timer {
                id: focusRetry
                interval: 120
                repeat: true
                property int tries: 0
                onRunningChanged: if (running) tries = 0
                onTriggered: {
                    if (!win.visible || ++tries > 4) { stop(); return; }
                    keyCatcher.forceActiveFocus();
                }
            }

            function clampX(v) { return Math.max(0, Math.min(win.monW, Number(v || 0))); }
            function clampY(v) { return Math.max(0, Math.min(win.monH, Number(v || 0))); }

            function handleMove(x, y) {
                const px = win.clampX(x);
                const py = win.clampY(y);
                cap.activeScreenName = win.monInfo.name;
                win.cursorX = px;
                win.cursorY = py;
                win.hasCursor = true;
                if (win.dragging) {
                    win.dragCurX = px;
                    win.dragCurY = py;
                } else {
                    win.hoveredBox = cap.findWindowBoxAt(win.monX + px, win.monY + py, win.monW, win.monH);
                }
            }

            function handlePress(x, y, button) {
                if (!cap.open) return;
                cap.activeScreenName = win.monInfo.name;
                // Right-click or middle-click NEVER cancels the screenshot session.
                // If actively dragging, right/middle click cancels ONLY the in-progress drag box.
                if (button === Qt.RightButton || button === Qt.MiddleButton) {
                    if (win.dragging) {
                        win.dragging = false;
                        win.dragStartX = 0;
                        win.dragStartY = 0;
                        win.dragCurX = 0;
                        win.dragCurY = 0;
                        cap.showHint("Selection cleared · Drag again or press Esc to cancel");
                    }
                    return;
                }
                if (button !== Qt.LeftButton) return;
                cap.clearHint();
                const px = win.clampX(x);
                const py = win.clampY(y);
                win.cursorX = px;
                win.cursorY = py;
                win.hasCursor = true;
                win.dragging = true;
                win.dragStartX = px;
                win.dragStartY = py;
                win.dragCurX = px;
                win.dragCurY = py;
            }

            function handleRelease(x, y, button) {
                if (!cap.open) return;
                if (button !== Qt.LeftButton) return;
                if (!win.dragging) return;
                const px = win.clampX(x);
                const py = win.clampY(y);
                win.dragCurX = px;
                win.dragCurY = py;
                const rx = Math.round(Math.min(win.dragStartX, win.dragCurX));
                const ry = Math.round(Math.min(win.dragStartY, win.dragCurY));
                const rw = Math.round(Math.abs(win.dragCurX - win.dragStartX));
                const rh = Math.round(Math.abs(win.dragCurY - win.dragStartY));
                win.dragging = false;

                if (rw >= 8 && rh >= 8) {
                    cap.confirmSelection(win.monInfo, rx, ry, rw, rh, "region");
                    return;
                }

                // Tiny slip / click (< 8x8): snap-capture hovered window/popup if cleanly inside one.
                const box = cap.findWindowBoxAt(win.monX + px, win.monY + py, win.monW, win.monH);
                if (box) {
                    const lx = Math.max(0, Math.round(box.x - win.monX));
                    const ly = Math.max(0, Math.round(box.y - win.monY));
                    const lw = Math.max(1, Math.min(Math.round(win.monW) - lx, Math.round((box.x + box.w) - (win.monX + lx))));
                    const lh = Math.max(1, Math.min(Math.round(win.monH) - ly, Math.round((box.y + box.h) - (win.monY + ly))));
                    if (lw >= 8 && lh >= 8) {
                        cap.confirmSelection(win.monInfo, lx, ly, lw, lh, "window");
                        return;
                    }
                }

                // Empty desktop or accidental touchpad tap/slip: DO NOT cancel — stay open!
                cap.showHint("Drag an area to select, or click Full screen · Esc to cancel");
            }

            function captureFullMonitor() {
                return cap.confirmSelection(win.monInfo, 0, 0, Math.round(win.monW), Math.round(win.monH), "monitor");
            }

            function handleKey(key) {
                if (!cap.open) return false;
                if (key === Qt.Key_Escape) {
                    cap.cancel("esc");
                    return true;
                }
                if (key === Qt.Key_F) {
                    win.captureFullMonitor();
                    return true;
                }
                if (key === Qt.Key_Return || key === Qt.Key_Enter || key === Qt.Key_Space) {
                    if (win.dragging && win.dragW >= 8 && win.dragH >= 8) {
                        const rx = Math.round(win.dragX);
                        const ry = Math.round(win.dragY);
                        const rw = Math.round(win.dragW);
                        const rh = Math.round(win.dragH);
                        win.dragging = false;
                        cap.confirmSelection(win.monInfo, rx, ry, rw, rh, "region");
                        return true;
                    }
                    if (win.hoveredBox) {
                        const b = win.hoveredBox;
                        const lx = Math.max(0, Math.round(b.x - win.monX));
                        const ly = Math.max(0, Math.round(b.y - win.monY));
                        const lw = Math.max(1, Math.min(Math.round(win.monW) - lx, Math.round((b.x + b.w) - (win.monX + lx))));
                        const lh = Math.max(1, Math.min(Math.round(win.monH) - ly, Math.round((b.y + b.h) - (win.monY + ly))));
                        cap.confirmSelection(win.monInfo, lx, ly, lw, lh, "window");
                        return true;
                    }
                    win.captureFullMonitor();
                    return true;
                }
                return false;
            }

            Shortcut {
                sequence: "Escape"
                enabled: win.visible
                onActivated: cap.cancel("esc")
            }
            Shortcut {
                sequence: "F"
                enabled: win.visible
                onActivated: win.captureFullMonitor()
            }
            Shortcut {
                sequence: "Return"
                enabled: win.visible
                onActivated: win.handleKey(Qt.Key_Return)
            }
            Shortcut {
                sequence: "Space"
                enabled: win.visible
                onActivated: win.handleKey(Qt.Key_Space)
            }

            FocusScope {
                id: keyCatcher
                anchors.fill: parent
                focus: win.visible

                Keys.onPressed: ev => {
                    if (win.handleKey(ev.key)) ev.accepted = true;
                }

                // 1. Frozen monitor frame (RAM-only PNG captured by obuntu-capture before opening)
                Image {
                    id: freezeImage
                    anchors.fill: parent
                    visible: cap.freeze && win.freezePath !== "" && win.visible
                    source: visible ? ("file://" + win.freezePath) : ""
                    cache: false
                    asynchronous: false
                    fillMode: Image.Stretch
                    smooth: false
                }

                // 2. Dimming scrim: full screen when no cutout; 4 surrounding rects around cutout
                // so the selected region / hovered window stays 100% crisp and un-dimmed.
                Rectangle {
                    anchors.fill: parent
                    visible: !win.hasCutout
                    color: Theme.scrim
                }

                Rectangle {
                    visible: win.hasCutout
                    x: 0
                    y: 0
                    width: parent.width
                    height: Math.max(0, win.cutY)
                    color: Theme.scrim
                }
                Rectangle {
                    visible: win.hasCutout
                    x: 0
                    y: win.cutY + win.cutH
                    width: parent.width
                    height: Math.max(0, parent.height - (win.cutY + win.cutH))
                    color: Theme.scrim
                }
                Rectangle {
                    visible: win.hasCutout
                    x: 0
                    y: win.cutY
                    width: Math.max(0, win.cutX)
                    height: Math.max(0, win.cutH)
                    color: Theme.scrim
                }
                Rectangle {
                    visible: win.hasCutout
                    x: win.cutX + win.cutW
                    y: win.cutY
                    width: Math.max(0, parent.width - (win.cutX + win.cutW))
                    height: Math.max(0, win.cutH)
                    color: Theme.scrim
                }

                // 3. Subtle crosshair guide lines before dragging
                Rectangle {
                    visible: !win.dragging && win.hasCursor && cap.pickTool === "region"
                    x: Math.round(win.cursorX)
                    y: 0
                    width: 1
                    height: parent.height
                    color: Theme.alpha(Theme.c.accent, 0.35)
                }
                Rectangle {
                    visible: !win.dragging && win.hasCursor && cap.pickTool === "region"
                    x: 0
                    y: Math.round(win.cursorY)
                    width: parent.width
                    height: 1
                    color: Theme.alpha(Theme.c.accent, 0.35)
                }

                // 4. Crisp 2px accent border around the active drag or hovered window cutout
                Rectangle {
                    visible: win.hasCutout && win.cutW >= 2 && win.cutH >= 2
                    x: win.cutX
                    y: win.cutY
                    width: win.cutW
                    height: win.cutH
                    color: "transparent"
                    border.width: 2
                    border.color: win.dragging ? Theme.c.accent : Theme.alpha(Theme.c.accent, 0.85)
                }

                // 5. Live W × H pill badge near the selection corner
                Rectangle {
                    id: dimBadge
                    visible: win.hasCutout && win.cutW >= 4 && win.cutH >= 4
                    readonly property string dimText: Math.round(win.cutW) + " × " + Math.round(win.cutH)
                    readonly property string labelText: (!win.dragging && win.hoveredBox && win.hoveredBox.label)
                        ? (" · " + win.hoveredBox.label) : ""
                    implicitWidth: dimLabel.implicitWidth + Theme.space3 * 2
                    implicitHeight: Theme.chipH
                    radius: height / 2
                    color: Theme.alpha(Theme.c.bg, 0.92)
                    border.width: 1
                    border.color: Theme.c.border
                    x: Math.max(Theme.space2, Math.min(parent.width - width - Theme.space2, win.cutX))
                    y: (win.cutY >= height + Theme.space2)
                        ? (win.cutY - height - Theme.space2)
                        : Math.min(parent.height - height - Theme.space2, win.cutY + Theme.space2)

                    Text {
                        id: dimLabel
                        anchors.centerIn: parent
                        text: dimBadge.dimText + dimBadge.labelText
                        color: Theme.c.fg
                        font.family: Theme.mono
                        font.pixelSize: Theme.textSm
                        font.weight: Font.Medium
                        elide: Text.ElideRight
                        maximumLineCount: 1
                    }
                }

                // 6. Full-screen pointer catcher (handles all drags, clicks, right-clicks seamlessly)
                MouseArea {
                    id: canvasMa
                    anchors.fill: parent
                    hoverEnabled: true
                    acceptedButtons: Qt.LeftButton | Qt.RightButton | Qt.MiddleButton
                    cursorShape: cap.pickTool === "window" ? Qt.PointingHandCursor : Qt.CrossCursor
                    onPositionChanged: mouse => win.handleMove(mouse.x, mouse.y)
                    onExited: {
                        if (!win.dragging) {
                            win.hasCursor = false;
                            win.hoveredBox = null;
                        }
                    }
                    onPressed: mouse => win.handlePress(mouse.x, mouse.y, mouse.button)
                    onReleased: mouse => win.handleRelease(mouse.x, mouse.y, mouse.button)
                    onCanceled: {
                        // Never cancel the capture session on a transient grab cancel
                        win.dragging = false;
                    }
                }

                // 7. Compact floating top-center toolbar pill (auto-fades to 0.15 and passes through while dragging)
                Column {
                    id: topHud
                    anchors.horizontalCenter: parent.horizontalCenter
                    y: Theme.space4
                    spacing: Theme.space2
                    opacity: win.dragging ? 0.15 : 1.0
                    enabled: !win.dragging

                    Behavior on opacity {
                        NumberAnimation { duration: Theme.fast; easing.type: Theme.easing }
                    }

                    Rectangle {
                        id: toolbarPill
                        anchors.horizontalCenter: parent.horizontalCenter
                        implicitWidth: toolbarRow.implicitWidth + Theme.space3 * 2
                        implicitHeight: toolbarRow.implicitHeight + Theme.space2 * 2
                        radius: height / 2
                        color: Theme.alpha(Theme.c.surface, 0.94)
                        border.width: 1
                        border.color: Theme.c.border

                        Row {
                            id: toolbarRow
                            anchors.centerIn: parent
                            spacing: Theme.space2

                            // Region mode pill button
                            Rectangle {
                                id: btnRegion
                                readonly property bool active: cap.pickTool === "region"
                                implicitWidth: txtRegion.implicitWidth + Theme.space3 * 2
                                implicitHeight: Theme.chipH + Theme.space1
                                radius: height / 2
                                color: active ? Theme.c.accent
                                     : (maRegion.containsMouse ? Theme.alpha(Theme.c.fg, Theme.hoverAlpha) : "transparent")

                                Text {
                                    id: txtRegion
                                    anchors.centerIn: parent
                                    text: "Region"
                                    color: btnRegion.active ? Theme.onAccent : Theme.c.fg
                                    font.family: Theme.font
                                    font.pixelSize: Theme.textSm
                                    font.weight: btnRegion.active ? Font.DemiBold : Font.Medium
                                }
                                MouseArea {
                                    id: maRegion
                                    anchors.fill: parent
                                    hoverEnabled: true
                                    cursorShape: Qt.PointingHandCursor
                                    onClicked: cap.pickTool = "region"
                                }
                            }

                            // Window mode pill button
                            Rectangle {
                                id: btnWindow
                                readonly property bool active: cap.pickTool === "window"
                                implicitWidth: txtWindow.implicitWidth + Theme.space3 * 2
                                implicitHeight: Theme.chipH + Theme.space1
                                radius: height / 2
                                color: active ? Theme.c.accent
                                     : (maWindow.containsMouse ? Theme.alpha(Theme.c.fg, Theme.hoverAlpha) : "transparent")

                                Text {
                                    id: txtWindow
                                    anchors.centerIn: parent
                                    text: "Window"
                                    color: btnWindow.active ? Theme.onAccent : Theme.c.fg
                                    font.family: Theme.font
                                    font.pixelSize: Theme.textSm
                                    font.weight: btnWindow.active ? Font.DemiBold : Font.Medium
                                }
                                MouseArea {
                                    id: maWindow
                                    anchors.fill: parent
                                    hoverEnabled: true
                                    cursorShape: Qt.PointingHandCursor
                                    onClicked: cap.pickTool = "window"
                                }
                            }

                            // Full screen immediate capture button
                            Rectangle {
                                id: btnFull
                                implicitWidth: txtFull.implicitWidth + Theme.space3 * 2
                                implicitHeight: Theme.chipH + Theme.space1
                                radius: height / 2
                                color: maFull.containsMouse ? Theme.alpha(Theme.c.fg, Theme.hoverAlpha) : "transparent"

                                Text {
                                    id: txtFull
                                    anchors.centerIn: parent
                                    text: "Full screen"
                                    color: Theme.c.fg
                                    font.family: Theme.font
                                    font.pixelSize: Theme.textSm
                                    font.weight: Font.Medium
                                }
                                MouseArea {
                                    id: maFull
                                    anchors.fill: parent
                                    hoverEnabled: true
                                    cursorShape: Qt.PointingHandCursor
                                    onClicked: win.captureFullMonitor()
                                }
                            }

                            // Subtle divider
                            Rectangle {
                                anchors.verticalCenter: parent.verticalCenter
                                width: 1
                                height: Theme.space4
                                color: Theme.c.border
                            }

                            // Cancel (Esc) button
                            Rectangle {
                                id: btnCancel
                                implicitWidth: txtCancel.implicitWidth + Theme.space3 * 2
                                implicitHeight: Theme.chipH + Theme.space1
                                radius: height / 2
                                color: maCancel.containsMouse ? Theme.alpha(Theme.c.red, Theme.activeAlpha) : "transparent"

                                Text {
                                    id: txtCancel
                                    anchors.centerIn: parent
                                    text: "Cancel (Esc)"
                                    color: maCancel.containsMouse ? Theme.redText : Theme.c.muted
                                    font.family: Theme.font
                                    font.pixelSize: Theme.textSm
                                    font.weight: Font.Medium
                                }
                                MouseArea {
                                    id: maCancel
                                    anchors.fill: parent
                                    hoverEnabled: true
                                    cursorShape: Qt.PointingHandCursor
                                    onClicked: cap.cancel("button")
                                }
                            }
                        }
                    }

                    // Hint pill below toolbar
                    Rectangle {
                        anchors.horizontalCenter: parent.horizontalCenter
                        implicitWidth: hintText.implicitWidth + Theme.space3 * 2
                        implicitHeight: Theme.chipH
                        radius: height / 2
                        color: Theme.alpha(Theme.c.bg, 0.86)
                        border.width: 1
                        border.color: cap.statusHint.length > 0 ? Theme.c.accent : Theme.c.border

                        Text {
                            id: hintText
                            anchors.centerIn: parent
                            text: cap.statusHint.length > 0
                                ? cap.statusHint
                                : "Drag to select · Click a window · Esc cancel"
                            color: cap.statusHint.length > 0 ? Theme.c.fg : Theme.c.muted
                            font.family: Theme.font
                            font.pixelSize: Theme.textSm
                        }
                    }
                }
            }
        }
    }
}
