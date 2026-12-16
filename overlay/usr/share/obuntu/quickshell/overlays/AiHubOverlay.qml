import Quickshell
import Quickshell.Wayland
import Quickshell.Io
import Quickshell.Hyprland
import QtQuick
import QtQuick.Layouts
import qs.controls
import qs.theme

// Native Obuntu AI Hub Dashboard (Super+Ctrl+X / `obuntu-ai panel`) -- a normal window (xdg toplevel, app id
// dev.obuntu.ai, set by the AppId pragma in shell.qml): it shows in the dock with a running dot, can be
// minimised, maximised, moved, tiled and closed like any app. Closing it stops no thread (they run in their
// own helper processes). It remembers its size and last tab.
// Displays Local Engines, Subscriptions (Antigravity/Claude/ChatGPT/Gemini/OpenCode/Cursor/Kiro/Pi/Copilot),
// a search over every known model (local library, CLIs, API keys, voice), Voice (OpenWhispr + obuntu-voice-models),
// Direct APIs (keyring-backed), Open-Source GUI Models (Ollama + HuggingFace GGUF), Task Routing & Usage.
// 0 MB extra daemon RAM; fetches state only when opened.
FloatingWindow {
    id: hub
    required property var theme

    property bool open: false
    onOpenChanged: Theme.ringHidden = open
    property string activeTab: "providers" // providers | threads | search | models | routes | voice | usage
    property string modelFilter: "all"     // all | recommended | ollama | hf
    property string statusToast: ""
    property string statusKind: "info"     // info | ok | error
    property var policy: ({ mode: "local", allow_cloud_providers: false, allow_subscriptions: false, redact_pii: true })
    // Organisation-managed AI settings (/etc/obuntu/managed/ai.json via obuntu-ai providers --json)
    function managedBy(key) {
        const m = hub.policy ? hub.policy.managed : null;
        return m && (m.keys || []).indexOf(key) >= 0 ? ("Set by " + (m.org || "your organisation")) : "";
    }
    property var providers: []
    property var routes: ({})
    property var usage: ({ requests_24h: 0, requests_7d: 0, est_tokens_24h: 0, est_tokens_7d: 0, computer_actions_24h: 0, by_provider: ({}) })
    property var modelCatalog: ({ hardware: { gpu_name: "Detecting...", vram_gb: 0, ram_gb: 0, recommended_tier: "light" }, tools: { ollama: false, llama_server: false, waypilot_core: false }, routes: { computer: "auto", grounder: "auto" }, models: [] })

    readonly property var filteredModels: {
        const list = (hub.modelCatalog && hub.modelCatalog.models) ? hub.modelCatalog.models : [];
        if (hub.modelFilter === "recommended") {
            return list.filter(m => (m.fit || "").indexOf("RECOMMENDED") >= 0 || m.installed || m.active);
        }
        if (hub.modelFilter === "ollama") {
            return list.filter(m => m.engine === "ollama");
        }
        if (hub.modelFilter === "hf") {
            return list.filter(m => m.engine === "hf-gguf");
        }
        return list;
    }

    // ---- window: one instance, closable and minimisable, remembers its size and tab ----
    readonly property bool windowed: true       // false = old behaviour: panels close the Hub while they run
    title: "Obuntu AI"
    visible: open
    color: Theme.c.bg
    implicitWidth: hub.savedW
    implicitHeight: hub.savedH
    minimumSize: Qt.size(560, 420)
    property int savedW: 980
    property int savedH: 700
    // the window's close button (or Super+W) hides it: keep `open` in step
    onVisibleChanged: if (!visible && open) open = false
    function stepAside() { if (!hub.windowed) hub.open = false; }
    // Open, or bring the existing window to the front (restoring it when it was minimised)
    function focusWindow() {
        const ts = Hyprland.toplevels.values || [];
        for (let i = 0; i < ts.length; i++) {
            const li = ts[i].lastIpcObject || {};
            if (li.class !== "dev.obuntu.ai") continue;
            const addr = "0x" + String(ts[i].address).replace(/^0x/, "");
            if (li.workspace && li.workspace.name === "special:minimized") Quickshell.execDetached(["obuntu-window", "restore", addr]);
            Hyprland.dispatch("focuswindow address:" + addr);
            return;
        }
    }
    FileView {
        id: winState
        path: Quickshell.env("HOME") + "/.local/state/obuntu/ai-hub-window.json"
        printErrors: false
        onLoaded: {
            try {
                const d = JSON.parse(text());
                if (d.w >= 560 && d.w <= 4000) hub.savedW = d.w;
                if (d.h >= 420 && d.h <= 3000) hub.savedH = d.h;
                if (d.tab && hub.validTab(d.tab) && !hub.open) hub.activeTab = d.tab;
            } catch (e) {}
        }
    }
    Timer {
        id: winSave
        interval: 800
        onTriggered: if (hub.visible && hub.width > 0) winState.setText(JSON.stringify({ w: Math.round(hub.width), h: Math.round(hub.height), tab: hub.activeTab }) + "\n")
    }
    onWidthChanged: winSave.restart()
    onHeightChanged: winSave.restart()
    Connections { target: hub; function onActiveTabChanged() { winSave.restart(); } }

    function restartProc(proc) {
        proc.running = false;
        proc.running = true;
    }

    function refresh() {
        hub.restartProc(provProc);
        hub.restartProc(usageProc);
        hub.restartProc(modelsProc);
        hub.restartProc(routeOptsProc);
        hub.restartProc(catProc);
        hub.restartProc(voiceProc);
        hub.restartProc(limitsProc);
        if (hub.activeTab === "voice") hub.refreshVoice();
    }

    // Keyboard: on open, focus the current tab so Tab / arrows work at once
    Timer { id: focusLater; interval: 400; onTriggered: hub.focusWindow() }
    Timer {
        id: hubFocus
        interval: 50
        onTriggered: {
            for (let i = 0; i < tabRep.count; i++) {
                const t = tabRep.itemAt(i);
                if (t && t.tabId === hub.activeTab) { t.forceActiveFocus(Qt.TabFocusReason); return; }
            }
            keyCatcher.forceActiveFocus();
        }
    }
    // Up/Down/Home/End between list rows that share a parent (rows mark themselves _hubRow)
    function rowNav(row, step) {
        const kids = row.parent ? row.parent.children : [];
        const rows = [];
        for (let i = 0; i < kids.length; i++) if (kids[i] && kids[i]._hubRow === true && kids[i].visible) rows.push(kids[i]);
        rows.sort((a, b) => a.y - b.y);
        const at = rows.indexOf(row);
        const next = step === "first" ? rows[0] : step === "last" ? rows[rows.length - 1] : rows[at + step];
        if (next && next !== row) next.forceActiveFocus(step === -1 ? Qt.BacktabFocusReason : Qt.TabFocusReason);
    }
    function rowKeys(row, ev, act) {
        const k = ev.key;
        if (Theme.isActivate(ev)) act();
        else if (k === Qt.Key_Down) hub.rowNav(row, 1);
        else if (k === Qt.Key_Up) hub.rowNav(row, -1);
        else if (k === Qt.Key_Home) hub.rowNav(row, "first");
        else if (k === Qt.Key_End) hub.rowNav(row, "last");
        else return;
        ev.accepted = true;
    }
    function fmtDur(s) {
        s = Math.max(0, s | 0);
        const d = Math.floor(s / 86400), h = Math.floor(s % 86400 / 3600), m = Math.floor(s % 3600 / 60);
        return d ? d + "d " + h + "h" : (h ? h + "h " + m + "m" : m + "m");
    }

    function openHub() {
        hub.open = true;
        hub.statusToast = "";
        hub.statusKind = "info";
        hub.statusFix = null;
        hub.refresh();
        keyCatcher.forceActiveFocus();
        hubFocus.restart();
        focusLater.restart();        // already open: bring the window to the front
    }

    // Drop-down panel (QuickPanel) used to run actions with live progress
    property var panel: null

    // Route an action: GUI launchers start directly, non-interactive jobs run in
    // the panel with progress (API keys asked for in a password field, root
    // steps via pkexec's graphical prompt). Subscription sign-ins go through
    // obuntu-ai-setup, which shows them in the panel (link, code, status) and opens
    // the default browser. Only terminal agents and free-text prompts use a terminal.
    function panelPlan(argv) {
        const a0 = argv[0], a1 = argv[1] || "", a2 = argv[2] || "";
        if (a0 === "obuntu-computer" && a1 === "voice") return { direct: true };
        if (a0 === "/usr/local/bin/obuntu-ai-setup") return { direct: true };
        // GUI apps / panels open directly (OpenWhispr, Antigravity app, Voice panel)
        if (a0 === "/opt/OpenWhispr/open-whispr" || a0 === "obuntu-dictate" || a0.indexOf("antigravity") >= 0
            || a0 === "agy-app" || a0 === "agy-ide" || (a0 === "obuntu-voice-models" && !a1)) return { direct: true };
        if (a0 === "obuntu-voice-models" && a1 === "setup")
            return { argv: argv, opts: { doneHint: "Voice models are set up. Open the AI Hub's Voice tab to see them." } };
        if (a0 === "obuntu-voice-models" && a1 === "download")
            return { argv: argv, opts: { doneHint: "Downloaded. Pick it in the AI Hub's Voice tab." } };
        if (a0 === "obuntu-ai" && a1 === "pull")
            return { argv: argv, opts: { doneHint: a2 ? "Downloaded. Open the AI Hub to pick it for a job." : "Local AI is ready." } };
        if (a0 === "obuntu-ai" && a1 === "policy")
            return { argv: ["pkexec", "/usr/local/bin/obuntu-ai", "policy", a2], opts: { doneHint: "AI policy set to " + a2 + "." } };
        if (a0 === "obuntu-ai" && a1 === "connect") {
            if (!a2) return null;
            const p = (hub.providers || []).find(x => x.id === a2) || {};
            // Subscription CLIs: one click installs, opens the browser to sign in and connects
            const tool = a2.replace(/-sub$/, "");
            if (p.kind === "subscription" && ["claude", "codex", "gemini", "grok", "copilot", "cursor", "opencode", "antigravity", "kiro"].indexOf(tool) >= 0) {
                Quickshell.execDetached(["/usr/local/bin/obuntu-ai-setup", tool]);
                return { direct: true, skip: true };
            }
            if (a2 === "ollama")
                return { argv: ["bash", "-c", "command -v ollama >/dev/null || pkexec /usr/local/bin/obuntu-install-item ollama; obuntu-ai connect ollama --non-interactive"] };
            if (p.kind === "cloud" && a2 !== "custom")
                return {
                    argv: ["obuntu-ai", "connect", a2, "--api-key-env", "OBUNTU_AI_KEY", "--non-interactive"],
                    opts: { secretLabel: "API key for " + (p.label || a2) + " (stored in your keyring)", secretEnv: "OBUNTU_AI_KEY",
                            doneHint: hub.policy && hub.policy.mode === "local" ? "Connected. Cloud AI is still blocked: switch the policy to hybrid in the AI Hub to use it." : "Connected." }
                };
            // Custom endpoint: obuntu-ai asks for the address, key and model in native forms
            if (a2 === "custom") return { direct: true };
            return null;
        }
        if (a0 === "obuntu-ai" && a1 === "agents" && a2 === "local") return null;
        if (a0 === "bash") return null;
        return { argv: argv };
    }

    function runArgvInTerm(title, argv) {
        const plan = hub.panel ? hub.panelPlan(argv) : null;
        if (plan) {
            hub.stepAside();
            if (plan.skip) return;
            if (plan.direct) Quickshell.execDetached(argv);
            else hub.panel.runTask(title, plan.argv, plan.opts || {});
            return;
        }
        hub.stepAside();
        // Obuntu's terminal (Ghostty, via obuntu-launch), floating and centred
        const full = [
            "obuntu-launch", "terminal", "--float", "--title", title,
            "--", "bash", "-lc", "\"$@\"; echo; read -rp 'Press Enter...'", "_"
        ].concat(argv);
        Quickshell.execDetached(full);
    }

    function activateInstalledModel(modelId) {
        hub.statusKind = "info";
        hub.statusToast = "Activating " + modelId + "...";
        useModelProc.running = false;
        useModelProc.command = ["obuntu-computer", "models", "--use", modelId];
        useModelProc.running = true;
    }


    // Scriptable for agents and voice: qs -p /usr/share/obuntu/quickshell/shell.qml ipc call aihub open usage | toggle threads | close | tab | thread ID | selected
    // (tabs: providers threads search models routes voice usage) · aihub importFrom claude|codex|gemini|grok|opencode
    IpcHandler {
        target: "aihub"
        function open(tab: string): void { if (hub.validTab(tab)) hub.activeTab = tab; hub.openHub(); }
        function toggle(tab: string): void {
            if (hub.open && (!tab || tab === hub.activeTab)) { hub.open = false; return; }
            if (hub.validTab(tab)) hub.activeTab = tab;
            hub.openHub();
        }
        function close(): void { hub.open = false; }
        function tab(): string { return hub.open ? hub.activeTab : ""; }
        // Phone companion (smoke tests): what the section shows, and its buttons without a pointer
        function phone(op: string, arg: string): string {
            if (op === "pair") { hub.phoneStartPair(); return "ok"; }
            if (op === "cancel") { hub.phoneEndPair(); return "ok"; }
            if (op === "refresh") { phoneProc.running = false; phoneProc.running = true; return "ok"; }
            if (op === "toggle") { hub.phoneCmd([hub.phoneInfo.enabled ? "off" : "on"]); return "ok"; }
            if (op === "remove") { hub.phoneCmd(["remove", arg]); return "ok"; }
            return JSON.stringify({ enabled: !!hub.phoneInfo.enabled, allowed: !!hub.phoneInfo.allowed, pairing: !!hub.phonePair,
                                    qr: hub.phonePair ? hub.phonePair.qr.length : 0, left: hub.phonePairLeft, why: hub.phoneInfo.why_not || "", devices: (hub.phoneInfo.devices || []).map(d => d.name) });
        }
        // Threads: open one by id ("" = the New thread form); which one is open now.
        function thread(id: string): void { hub.activeTab = "threads"; hub.selectThread(id || ""); hub.openHub(); }
        function selected(): string { return hub.threadSel; }
        // Import from another AI tool: "claude" | "codex" | "gemini" | "grok" | "opencode" (preview list first)
        function importFrom(src: string): void { hub.activeTab = "threads"; hub.openHub(); threadsView.openImport(); threadsView.pickSource(src || "claude"); }
    }
    function validTab(t) { return ["providers", "threads", "search", "models", "routes", "voice", "usage"].indexOf(t) >= 0; }

    FileView {
        id: hubTrigger
        path: "/tmp/obuntu-qs-ai-hub.trigger"
        printErrors: false   // optional file: a missing one is normal, not log spam
        watchChanges: true
        onFileChanged: reload()
        onLoaded: {
            try {
                const msg = JSON.parse(text());
                if (msg && msg.ts && Math.abs((Date.now() / 1000) - msg.ts) > 5) return;
                if (msg && msg.tab) hub.activeTab = msg.tab;
                if (msg && msg.toggle && hub.open) {
                    hub.focusWindow();           // single instance: bring it to the front
                } else {
                    hub.openHub();
                }
            } catch (e) {}
        }
    }

    Process {
        id: provProc
        command: ["obuntu-ai", "providers", "--json"]
        stdout: StdioCollector {
            onStreamFinished: {
                try {
                    const data = JSON.parse(this.text.trim());
                    if (data.policy) hub.policy = data.policy;
                    if (data.providers) hub.providers = data.providers;
                    if (data.routes) hub.routes = data.routes;
                } catch (e) {}
            }
        }
    }

    Process {
        id: usageProc
        command: ["obuntu-ai", "usage", "--json"]
        stdout: StdioCollector {
            onStreamFinished: {
                try {
                    const data = JSON.parse(this.text.trim());
                    if (data) hub.usage = data;
                } catch (e) {}
            }
        }
    }

    // Quota left per subscription (obuntu-ai-usage; reads local logs only)
    property var limits: ({ providers: [], worst: null })
    Process {
        id: limitsProc
        command: ["obuntu-ai-usage", "--json", "--fresh"]
        stdout: StdioCollector {
            onStreamFinished: { try { const d = JSON.parse(this.text.trim()); if (d) { hub.limits = d; hub.usageAt = Date.now(); } } catch (e) {} }
        }
    }
    // Privacy: opt-in "Help train Obuntu's model" (computer/trainrec.py; obuntu-computer training)
    property var trainStatus: ({ enabled: false, episodes: 0, steps: 0, recent: [] })
    property bool trainDeleteArmed: false
    Process {
        id: trainStatusProc
        command: ["obuntu-computer", "training", "status", "--json"]
        running: hub.visible && hub.activeTab === "usage"
        stdout: StdioCollector { onStreamFinished: { try { const d = JSON.parse(this.text.trim()); if (d) hub.trainStatus = d; } catch (e) {} } }
    }
    Process {
        id: trainActProc
        onExited: (code, status) => { trainStatusProc.running = false; trainStatusProc.running = true; }
    }
    function trainCmd(argv) {
        if (trainActProc.running) return;
        trainActProc.command = ["obuntu-computer", "training"].concat(argv);
        trainActProc.running = true;
    }
    Timer { id: trainDeleteReset; interval: 5000; onTriggered: hub.trainDeleteArmed = false }

    // Apps allowed to control the computer (obuntu-computer grants; computer/grants.py)
    property var grantsInfo: ({ always_ask: false, remembering: true, why_not: "", grants: [] })
    Process {
        id: grantsProc
        command: ["obuntu-computer", "grants", "list", "--json"]
        running: hub.visible && hub.activeTab === "usage"
        stdout: StdioCollector { onStreamFinished: { try { const d = JSON.parse(this.text.trim()); if (d) hub.grantsInfo = d; } catch (e) {} } }
    }
    Process {
        id: grantsActProc
        onExited: (code, status) => { grantsProc.running = false; grantsProc.running = true; }
    }
    function grantsCmd(argv) {
        if (grantsActProc.running) return;
        grantsActProc.command = ["obuntu-computer", "grants"].concat(argv);
        grantsActProc.running = true;
    }
    function scopeWords(ids) {
        const m = hub.grantsInfo.scopes || {};
        return (ids || []).map(i => m[i] || i).join(", ");
    }

    // Phone companion (obuntu-phone; optional, off by default): see notifications and answer approval and password
    // cards from a paired phone. The pairing QR holds a one-time code (2 minutes): it lives only in memory here,
    // is never logged, and is dropped when it expires, on Cancel, when a phone pairs, or when the Hub closes.
    property var phoneInfo: ({ enabled: false, allowed: true, why_not: "", running: false, urls: [], interfaces: [], devices: [], pairing_seconds: 0 })
    property var phonePair: null
    property real phonePairEnds: 0
    property int phonePairLeft: 0
    property int phonePairDevices: 0
    Process {
        id: phoneProc
        command: ["obuntu-phone", "status", "--json"]
        running: hub.visible && hub.activeTab === "usage"
        stdout: StdioCollector {
            onStreamFinished: {
                try {
                    const d = JSON.parse(this.text.trim());
                    if (!d) return;
                    hub.phoneInfo = d;
                    if (hub.phonePair && (d.devices || []).length > hub.phonePairDevices) {
                        hub.phoneEndPair();
                        hub.statusKind = "ok"; hub.statusToast = "Phone paired.";
                    }
                } catch (e) {}
            }
        }
    }
    Process {
        id: phoneActProc
        onExited: (code, status) => {
            if (code !== 0) { hub.statusKind = "error"; hub.statusToast = "That didn't work. Check obuntu-phone status."; }
            phoneProc.running = false; phoneProc.running = true;
        }
    }
    function phoneCmd(argv) {
        if (phoneActProc.running) return;
        phoneActProc.command = ["obuntu-phone"].concat(argv);
        phoneActProc.running = true;
    }
    Process {
        id: phonePairProc
        command: ["obuntu-phone", "pair", "--json"]
        stdout: StdioCollector {
            onStreamFinished: {
                try {
                    const d = JSON.parse(this.text.trim());
                    if (d && d.url && d.qr && d.qr.length) {
                        hub.phonePairDevices = (hub.phoneInfo.devices || []).length;
                        hub.phonePairEnds = Date.now() + d.expires_in * 1000;
                        hub.phonePairLeft = d.expires_in;
                        hub.phonePair = d;
                    }
                } catch (e) {}
            }
        }
        onExited: (code, status) => {
            if (code !== 0 || !hub.phonePair) { hub.statusKind = "error"; hub.statusToast = "Couldn't make a pairing code. Is Tailscale connected, or a network chosen?"; }
        }
    }
    function phoneStartPair() { if (!phonePairProc.running) { phonePairProc.running = true; } }
    function phoneEndPair() {
        if (hub.phonePair) Quickshell.execDetached(["obuntu-phone", "pair-cancel"]);
        hub.phonePair = null; hub.phonePairLeft = 0;
    }
    Timer {
        interval: 1000; repeat: true
        running: !!hub.phonePair
        property int ticks: 0
        onTriggered: {
            hub.phonePairLeft = Math.max(0, Math.round((hub.phonePairEnds - Date.now()) / 1000));
            if (hub.phonePairLeft <= 0 || !hub.visible) { hub.phoneEndPair(); return; }
            if (++ticks % 2 === 0 && !phoneProc.running) phoneProc.running = true;     // notice the phone pairing
        }
    }

    // Agent layer (obuntu-agent-layer on|off; off by default)
    property var agentLayer: ({ on: false, blocked_by_policy: null })
    Process {
        id: layerStatusProc
        command: ["obuntu-agent-layer", "status", "--json"]
        running: hub.visible && hub.activeTab === "usage"
        stdout: StdioCollector { onStreamFinished: { try { const d = JSON.parse(this.text.trim()); if (d) hub.agentLayer = d; } catch (e) {} } }
    }
    Process {
        id: layerActProc
        onExited: (code, status) => {
            if (code !== 0) { hub.statusKind = "error"; hub.statusToast = "The agent layer didn't switch. Check obuntu-agent-layer status."; }
            layerStatusProc.running = false; layerStatusProc.running = true;
        }
    }

    // Usage tab actions: sign in (panel, no terminal), add / rename / remove accounts.
    // The sign-in shows in the top-bar panel, so the Hub steps aside and comes back on
    // the Usage tab with fresh figures as soon as the sign-in finishes.
    property string usageSigninPid: ""
    property string usageRenaming: ""      // account id whose name is being edited
    property string usageRemoving: ""      // account id waiting for "Remove?" confirmation
    Process {
        id: usageSigninProc
        onExited: (code, status) => {
            hub.usageSigninPid = "";
            if (code === 0) { hub.activeTab = "usage"; if (!hub.open) hub.openHub(); }
            limitsProc.running = false; limitsProc.running = true;
        }
    }
    Process {
        id: usageAcctProc
        onExited: (code, status) => { limitsProc.running = false; limitsProc.running = true; }
    }
    Timer { id: usageRemoveReset; interval: 5000; onTriggered: hub.usageRemoving = "" }
    function usageSignIn(p, addAccount) {
        const acct = p.account || null;
        let argv = null;
        if (addAccount && acct) argv = ["obuntu-ai-accounts", "add", acct.provider, "--signin"];
        else if (acct && !acct.default) argv = ["obuntu-ai-accounts", "signin", acct.id];
        else if (p.signin_tool) argv = ["/usr/local/bin/obuntu-ai-setup", p.signin_tool];
        if (!argv || usageSigninProc.running) return;
        hub.usageSigninPid = p.id;
        hub.stepAside();
        usageSigninProc.command = argv;
        usageSigninProc.running = true;
    }
    function usageAccount(argv) {
        if (usageAcctProc.running) return;
        usageAcctProc.command = ["obuntu-ai-accounts"].concat(argv);
        usageAcctProc.running = true;
    }

    // Live while the Usage tab is open: both reads are local files (~0.15 s), so poll every 3 s
    property double usageAt: 0
    property double nowMs: Date.now()
    Timer {
        interval: 3000; repeat: true; triggeredOnStart: true
        running: hub.visible && hub.activeTab === "usage"
        onTriggered: {
            hub.nowMs = Date.now();
            if (!limitsProc.running) limitsProc.running = true;
            if (!usageProc.running) usageProc.running = true;
        }
    }

    // ---------- Obuntu AI threads (obuntu-ai threads …; contract: docs/AI-THREADS-API.md) ----------
    // Several AI coding threads at once, each routed across your providers and accounts and
    // sandboxed until you press Apply. Polls only while the Threads tab is open.
    property var threads: []
    property var threadProviders: []
    property string threadSel: ""            // selected thread id; "" = the New thread form
    property var threadDetail: null
    property var threadDiff: null
    property string newThreadProvider: "auto"
    property bool newThreadSandbox: true
    property bool newThreadReadOnly: false
    property bool newThreadPin: false
    property bool studioInstalled: false
    property bool threadsShowArchived: false
    property int threadTick: 0
    readonly property var threadGroups: {
        const groups = [], at = {};
        for (const t of hub.threads || []) {
            const p = String(t.project || "");
            if (at[p] === undefined) { at[p] = groups.length; groups.push({ project: p, name: p.split("/").filter(x => x).pop() || p, items: [] }); }
            groups[at[p]].items.push(t);
        }
        return groups;
    }
    readonly property int threadsNeedingYou: (hub.threads || []).filter(t => !!t.needs_user).length
    function threadStatusText(t) {
        const s = t.status || "";
        return ({ queued: "Waiting", waiting: "Waiting for sub-threads", preparing: "Making sandbox", starting: "Starting",
                  running: "Working", handing_off: "Switching AI", done: "Done", failed: "Failed", stopped: "Stopped",
                  limited: "Out of quota" })[s] || s;
    }
    function threadTone(t) {
        if (t.needs_user) return Theme.c.yellow;
        if (t.status === "failed" || t.status === "limited") return Theme.c.red;
        if (t.running) return Theme.c.fg;
        return Theme.c.muted;
    }
    function fmtAgo(iso) {
        const ms = Date.parse(iso || "");
        if (!ms) return "";
        const s = Math.max(0, (hub.nowMs - ms) / 1000);
        return s < 60 ? "now" : (s < 3600 ? Math.floor(s / 60) + "m" : (s < 86400 ? Math.floor(s / 3600) + "h" : Math.floor(s / 86400) + "d"));
    }
    function providerLabelFor(key) {
        const p = (hub.threadProviders || []).find(x => x.id === key);
        return p ? p.label : String(key || "").replace(/-sub(@|$)/, "$1");
    }
    function threadAct(args, note, selectNew) {
        threadActProc.note = note || "";
        threadActProc.selectNew = !!selectNew;
        threadActProc.running = false;
        threadActProc.command = ["obuntu-ai", "threads"].concat(args);
        threadActProc.running = true;
    }
    function selectThread(id) {
        hub.threadSel = id;
        hub.threadDetail = null;
        hub.threadDiff = null;
        hub.refreshThreads();
    }
    function refreshThreads() {
        hub.nowMs = Date.now();
        if (!threadsProc.running) threadsProc.running = true;
        if (hub.threadSel !== "") {
            threadShowProc.command = ["obuntu-ai", "threads", "show", hub.threadSel, "--json"];
            if (!threadShowProc.running) threadShowProc.running = true;
        }
        if (hub.threadTick % 8 === 0 && !threadProvProc.running) threadProvProc.running = true;
        hub.threadTick++;
    }
    Timer {
        interval: 2000; repeat: true; triggeredOnStart: true
        running: hub.visible && hub.activeTab === "threads"
        onTriggered: hub.refreshThreads()
    }
    Process {
        id: threadsProc
        command: ["obuntu-ai", "threads", "list", "--json"].concat(hub.threadsShowArchived ? ["--all"] : [])
        stdout: StdioCollector { onStreamFinished: { const d = hub.parseJson(this.text); if (Array.isArray(d)) { hub.threads = d; hub.dropGoneThread(d); } } }
    }
    // The open thread was deleted, cleaned up or belongs to an old session: never keep showing a
    // remembered copy (with Stop) that `obuntu-ai threads list` no longer has. Two misses in a row,
    // so a list read just before a new thread was saved doesn't close it.
    property int threadMisses: 0
    function dropGoneThread(list) {
        if (hub.threadSel === "" || (list || []).some(x => x.id === hub.threadSel)) { hub.threadMisses = 0; return; }
        if (threadActProc.running || ++hub.threadMisses < 2) return;
        hub.threadMisses = 0;
        hub.threadSel = "";
        hub.threadDetail = null;
        hub.threadDiff = null;
    }
    Process {
        id: threadProvProc
        command: ["obuntu-ai", "threads", "providers", "--json"]
        stdout: StdioCollector { onStreamFinished: { const d = hub.parseJson(this.text); if (Array.isArray(d)) hub.threadProviders = d; } }
    }
    Process {
        id: threadShowProc
        stdout: StdioCollector {
            onStreamFinished: {
                const d = hub.parseJson(this.text);
                if (d && d.error && hub.threadSel !== "") { hub.dropGoneThread(hub.threads); return; }
                if (!d || d.error || d.id !== hub.threadSel) return;
                const fresh = !hub.threadDetail || hub.threadDetail.last_seq !== d.last_seq;
                hub.threadDetail = d;
                // changes in the sandbox: only re-read when something happened and the AI isn't mid-run
                if (fresh && d.sandbox && !d.running && !threadDiffProc.running) {
                    threadDiffProc.command = ["obuntu-ai", "threads", "diff", d.id, "--json"];
                    threadDiffProc.running = true;
                }
            }
        }
    }
    Process {
        id: threadDiffProc
        stdout: StdioCollector { onStreamFinished: { const d = hub.parseJson(this.text); if (d && !d.error) hub.threadDiff = d; } }
    }
    Process {
        id: threadActProc
        property string note: ""
        property bool selectNew: false
        stdout: StdioCollector { id: threadActOut }
        stderr: StdioCollector { id: threadActErr }
        onExited: (code, status) => {
            const d = hub.parseJson(threadActOut.text) || {};
            if (code === 0 && !d.error) {
                hub.statusKind = "ok";
                hub.statusToast = d.applied ? ("Applied " + d.applied + " file" + (d.applied === 1 ? "" : "s") + " to your folder") : threadActProc.note;
                if (threadActProc.selectNew && d.id) { hub.threadSel = d.id; hub.threadDetail = null; threadsView.clearNew(); }
            } else {
                hub.statusKind = "error";
                hub.statusToast = d.error || String(threadActErr.text || "").trim().split("\n").pop() || "That didn't work.";
            }
            threadActProc.selectNew = false;
            hub.threadDetail = hub.threadDetail ? Object.assign({}, hub.threadDetail, { last_seq: -1 }) : null;
            hub.refreshThreads();
        }
    }
    Process {
        id: studioCheck
        command: ["test", "-x", "/usr/bin/obuntu-ai-studio"]
        running: hub.visible && hub.activeTab === "threads"
        onExited: code => hub.studioInstalled = code === 0
    }

    Process {
        id: modelsProc
        command: ["obuntu-computer", "models", "--json"]
        stdout: StdioCollector {
            onStreamFinished: {
                try {
                    const data = JSON.parse(this.text.trim());
                    if (data && data.models) hub.modelCatalog = data;
                } catch (e) {}
            }
        }
    }

    Process {
        id: useModelProc
        stdout: StdioCollector { id: useOut }
        stderr: StdioCollector { id: useErr }
        onExited: (code, status) => {
            const msg = (useOut.text || "").trim() || (useErr.text || "").trim();
            hub.statusKind = (code === 0) ? "ok" : "error";
            hub.statusToast = msg || (code === 0 ? "Model route updated." : ("Activation failed (exit " + code + ")"));
            hub.refresh();
        }
    }

    // ---- Who does what: pick a working model per job ----
    // `obuntu-ai route-options --json` lists only models that can run (or the one click
    // that makes them run), validates on save and explains failures in plain words.
    property string routeEditing: ""
    property var routeOpts: ({ policy: "local", roles: ({}), options: [], setup: [] })
    property var testResults: ({})      // role -> { state: running|ok|fail, message, fix }
    property string testingRole: ""
    property var statusFix: null        // one-click fix shown next to an error toast
    property string routeRole: ""

    function roleInfo(role) { return (hub.routeOpts.roles || {})[role] || ({}); }
    // Working models for a job (best first), then up to 4 that need one click of setup.
    function readyFor(role) {
        return (hub.routeOpts.options || []).filter(o => o.ok && o.roles.indexOf(role) >= 0)
            .sort((a, b) => (b.score[role] || 0) - (a.score[role] || 0));
    }
    function setupFor(role) {
        const seen = {}, out = [];
        const list = (hub.routeOpts.options || []).filter(o => !o.ok && o.roles.indexOf(role) >= 0 && (o.score[role] || 0) > 0)
            .sort((a, b) => (b.score[role] || 0) - (a.score[role] || 0));
        for (const o of list) {
            const key = o.status === "download" ? o.spec : o.provider;
            if (seen[key]) continue;
            seen[key] = true;
            out.push(o);
            if (out.length >= 4) break;
        }
        return out;
    }
    function runFix(fix, title) {
        if (!fix || !fix.argv) return;
        hub.statusFix = null;
        hub.runArgvInTerm(title || fix.label, fix.argv);
    }
    function setRoute(role, value) {
        hub.statusKind = "info";
        hub.statusFix = null;
        hub.statusToast = "Checking " + value + "…";
        routeProc.running = false;
        hub.routeRole = role;
        routeProc.command = ["obuntu-ai", "route", "--json", "--", role, value];
        routeProc.running = true;
    }
    function testRole(role) {
        if (testProc.running) return;
        const t = Object.assign({}, hub.testResults);
        t[role] = { state: "running", message: "Sending a tiny test prompt…", fix: null };
        hub.testResults = t;
        hub.testingRole = role;
        testProc.command = ["obuntu-ai", "test", "--role", role, "--json"];
        testProc.running = true;
    }
    Process {
        id: routeOptsProc
        command: ["obuntu-ai", "route-options", "--json"]
        stdout: StdioCollector {
            onStreamFinished: {
                try {
                    const d = JSON.parse(this.text.trim());
                    if (d && d.roles) hub.routeOpts = d;
                } catch (e) {}
            }
        }
    }
    Process {
        id: routeProc
        stdout: StdioCollector { id: routeOut }
        stderr: StdioCollector { id: routeErr }
        onExited: code => {
            let r = null;
            try { r = JSON.parse((routeOut.text || "").trim()); } catch (e) {}
            const ok = code === 0 && (!r || r.ok);
            hub.statusKind = ok ? "ok" : "error";
            hub.statusToast = (r && r.message) || ((routeErr.text || "").trim().split("\n").pop()) || (ok ? "Saved." : "Couldn't use that model.");
            hub.statusFix = (!ok && r && r.fix) ? r.fix : null;
            const t = Object.assign({}, hub.testResults);
            if (ok) delete t[hub.routeRole];
            else t[hub.routeRole] = { state: "fail", message: hub.statusToast, fix: hub.statusFix };
            hub.testResults = t;
            if (ok) hub.routeEditing = "";
            hub.restartProc(routeOptsProc);
            hub.restartProc(provProc);
        }
    }
    Process {
        id: testProc
        stdout: StdioCollector { id: testOut }
        onExited: code => {
            let r = null;
            try { r = JSON.parse((testOut.text || "").trim()); } catch (e) {}
            const t = Object.assign({}, hub.testResults);
            t[hub.testingRole] = r ? { state: r.ok ? "ok" : "fail", message: r.message, fix: r.fix || null }
                                   : { state: code === 0 ? "ok" : "fail", message: code === 0 ? "Works." : "The test didn't run.", fix: null };
            hub.testResults = t;
            hub.testingRole = "";
        }
    }

    // ---- Model search (every known model: local library, CLIs, API keys, voice) ----
    // `obuntu-ai models --json` lists each model with status and its one-click action;
    // filtering happens here so typing is instant.
    property var catalog: ({ models: [], voice: ({}), hardware: ({}) })
    property var voiceInfo: ({ openwhispr: ({ installed: false, models: [] }), obuntu: null })
    property string modelQuery: ""
    property string searchKind: "all"     // all | local | subscription | cloud | voice
    property string searchRole: "default" // job that "Use for…" assigns in the Models view
    property string routeQuery: ""        // per-job search while a job is open
    onRouteEditingChanged: hub.routeQuery = ""
    readonly property var jobShort: ({ default: "Everyday", fast: "Fast", smart: "Deep thinking", code: "Coding",
                                       vision: "Vision", computer: "Computer", grounder: "Finding",
                                       dictation: "Dictation", cleanup: "Cleanup", assistant: "Voice assistant" })
    readonly property var searchSyn: ({ image: "vision", images: "vision", see: "vision", screen: "vision", picture: "vision",
                                        code: "coding", coder: "coding", programming: "coding", quick: "fast", small: "fast",
                                        offline: "local", private: "local", think: "reasoning", thinking: "reasoning",
                                        smart: "reasoning", speech: "dictation", transcribe: "dictation", stt: "dictation",
                                        google: "gemini antigravity", chatgpt: "codex openai", anthropic: "claude",
                                        gpt: "codex openai gpt", agy: "antigravity" })
    readonly property var statusRank: ({ in_use: 0, ready: 0, sign_in: 1, download: 1, blocked: 1, setup: 1, install: 2, add_key: 2, too_big: 3 })
    readonly property var taskRoles: ["default", "fast", "smart", "code", "vision", "computer", "grounder"]

    function searchModels(text, role, kind) {
        let q = String(text || "").toLowerCase().trim();
        let maxGb = -1;
        const sm = q.match(/(?:<|under|below|max)?\s*(\d+(?:\.\d+)?)\s*gb\b/);
        if (sm) { maxGb = parseFloat(sm[1]); q = (q.slice(0, sm.index) + " " + q.slice(sm.index + sm[0].length)).trim(); }
        const words = q.split(/\s+/).filter(w => w);
        const isTask = hub.taskRoles.indexOf(role) >= 0;
        const out = (hub.catalog.models || []).filter(e => {
            if (kind && kind !== "all" && e.kind !== kind) return false;
            if (role) {
                if ((e.roles || []).indexOf(role) < 0) return false;
                if (isTask && e.score && Object.keys(e.score).length && !((e.score[role] || 0) > 0)) return false;
            }
            if (maxGb >= 0 && !(e.size_gb && e.size_gb <= maxGb)) return false;
            if (!words.length) return true;
            const hay = [e.label, e.model, e.provider, e.provider_name, e.note, e.kind, e.status_text, (e.tags || []).join(" "),
                         (e.roles || []).filter(r => hub.taskRoles.indexOf(r) < 0).join(" ")].join(" ").toLowerCase();
            return words.every(w => hay.indexOf(w) >= 0 || String(hub.searchSyn[w] || "").split(" ").some(x => x && hay.indexOf(x) >= 0));
        });
        const key = role || "default";
        out.sort((a, b) => ((hub.statusRank[a.status] ?? 4) - (hub.statusRank[b.status] ?? 4))
                           || (((b.score || {})[key] || 0) - ((a.score || {})[key] || 0))
                           || ((a.size_gb || 0) - (b.size_gb || 0))
                           || String(a.label).localeCompare(String(b.label)));
        return out;
    }
    // What the button on a model row does for `role`
    function catButton(e, role) {
        const isTask = hub.taskRoles.indexOf(role) >= 0;
        if (e.status === "in_use") return { text: "In use", kind: "ghost", on: false };
        if (e.ok && e.spec && isTask) {
            if ((e.roles || []).indexOf(role) < 0 || !(((e.score || {})[role] || 0) > 0) && Object.keys(e.score || {}).length)
                return { text: "Can't do " + (hub.jobShort[role] || role).toLowerCase(), kind: "ghost", on: false };
            const cur = (hub.roleInfo(role).current || hub.routes[role] || "auto");
            return cur === e.spec ? { text: "In use", kind: "ghost", on: false } : { text: "Use for " + (hub.jobShort[role] || role).toLowerCase(), kind: "secondary", on: true };
        }
        if (e.action) return { text: e.action.label, kind: e.status === "too_big" ? "ghost" : "secondary", on: true };
        return { text: e.ok ? "Ready" : "—", kind: "ghost", on: false };
    }
    function runCat(e, role) {
        const isTask = hub.taskRoles.indexOf(role) >= 0;
        if (e.ok && e.spec && isTask) { hub.setRoute(role, e.spec); return; }
        const f = e.action;
        if (!f) return;
        if (f.kind === "voice") { hub.runInline(f.argv, f.label + "…"); return; }
        // Downloads also put the model on the job when they finish
        const argv = (f.kind === "download" && f.argv[0] === "obuntu-ai" && isTask) ? f.argv.concat(["--role", role]) : f.argv;
        hub.runFix({ label: f.label, argv: argv, kind: f.kind }, f.label + " " + e.label);
    }
    // Quick actions that don't need the panel: run here, show the result as a toast
    function runInline(argv, note) {
        hub.statusKind = "info";
        hub.statusFix = null;
        hub.statusToast = note || "Working…";
        inlineProc.running = false;
        inlineProc.command = argv;
        inlineProc.running = true;
    }
    Process {
        id: inlineProc
        stdout: StdioCollector { id: inlineOut }
        stderr: StdioCollector { id: inlineErr }
        onExited: code => {
            const out = ((inlineOut.text || "").trim() || (inlineErr.text || "").trim()).split("\n").pop();
            hub.statusKind = code === 0 ? "ok" : "error";
            hub.statusToast = out || (code === 0 ? "Done." : "That didn't work.");
            hub.restartProc(catProc);
            hub.restartProc(voiceProc);
        }
    }
    Process {
        id: catProc
        command: ["obuntu-ai", "models", "--json"]
        stdout: StdioCollector {
            onStreamFinished: {
                try {
                    const d = JSON.parse(this.text.trim());
                    if (d && d.models) hub.catalog = d;
                } catch (e) {}
            }
        }
    }
    Process {
        id: voiceProc
        command: ["obuntu-ai", "voice", "--json"]
        stdout: StdioCollector {
            onStreamFinished: {
                try {
                    const d = JSON.parse(this.text.trim());
                    if (d && d.openwhispr) hub.voiceInfo = d;
                } catch (e) {}
            }
        }
    }

    // ---- Voice tab: the same controls as the OpenWhispr app, backed by `obuntu-voice` ----
    // Every endpoint is optional: a missing command or bad output marks that part
    // "not available yet" instead of breaking the tab.
    property var vSettings: null          // obuntu-voice settings --json
    property var vMics: []                // obuntu-voice mics --json
    property var vHistory: []             // obuntu-voice history --json [--search Q]
    property var vDict: []                // obuntu-voice dictionary list --json
    property var vAvail: ({ settings: false, mics: false, history: false, dict: false })
    property string vHistQuery: ""
    property real vMicLevel: -1           // 0..1 from mic-test, -1 = not tested
    property string vMicMsg: ""
    property int vMicRuns: 0
    property bool vEditHotkey: false
    onActiveTabChanged: if (activeTab === "voice") hub.refreshVoice()

    function refreshVoice() {
        hub.restartProc(voiceProc);
        hub.restartProc(vSettingsProc);
        hub.restartProc(vMicsProc);
        hub.restartProc(vDictProc);
        hub.loadHistory();
    }
    function loadHistory() {
        vHistProc.running = false;
        vHistProc.command = ["obuntu-voice", "history", "--json"].concat(hub.vHistQuery.trim() ? ["--search", hub.vHistQuery.trim()] : []);
        vHistProc.running = true;
    }
    function setAvail(k, v) { const a = Object.assign({}, hub.vAvail); a[k] = v; hub.vAvail = a; }
    function parseJson(t) { try { return JSON.parse(String(t || "").trim()); } catch (e) { return undefined; } }
    // Settings may come flat or under "settings"; accept a few key spellings
    function vsObj() {
        const s0 = hub.vSettings || {}; const s = s0.settings && typeof s0.settings === "object" ? s0.settings : s0;
        // obuntu-voice settings --json gives {key: {value, choices, labels, …}}; unwrap to plain values
        const o = {};
        for (const k in s) { const v = s[k]; o[k] = (v && typeof v === "object" && !Array.isArray(v) && "value" in v) ? v.value : v; }
        return o;
    }
    function vkey(names) { const o = hub.vsObj(); for (const n of names) if (o[n] !== undefined) return n; return names[0]; }
    function vs(names, def) { const o = hub.vsObj(); for (const n of names) if (o[n] !== undefined && o[n] !== null) return o[n]; return def; }
    readonly property var vFriendly: ({ "auto": "Tap or hold", "toggle": "Press to start, press to stop", "hold": "Hold to talk" })
    function vopts(names, def) {
        const o = (hub.vSettings || {}).options || {};
        for (const n of names) if (Array.isArray(o[n]) && o[n].length) return o[n].map(x => typeof x === "object" ? x : ({ id: String(x), label: String(x).charAt(0).toUpperCase() + String(x).slice(1).replace(/[-_]/g, " ") }));
        const s0 = hub.vSettings || {}; const s = s0.settings && typeof s0.settings === "object" ? s0.settings : s0;
        for (const n of names) {
            const e = s[n];
            if (e && typeof e === "object" && Array.isArray(e.choices) && e.choices.length)
                return e.choices.map(x => ({ id: String(x), label: (e.labels && e.labels[x]) || hub.vFriendly[String(x)] || (String(x).charAt(0).toUpperCase() + String(x).slice(1).replace(/[-_]/g, " ")) }));
        }
        return def;
    }
    function vset(names, value, note) {
        hub.voiceCmd(["obuntu-voice", "set", hub.vkey(names), String(value)], note || "Saving…");
    }
    function voiceCmd(argv, note) {
        hub.statusKind = "info";
        hub.statusFix = null;
        hub.statusToast = note || "Working…";
        vCmdProc.running = false;
        vCmdProc.command = hub.guarded(argv);
        vCmdProc.running = true;
    }
    // A missing command exits 127 (and so reports "not available yet") instead of never finishing
    function guarded(argv) { return ["sh", "-c", "command -v \"$1\" >/dev/null 2>&1 || exit 127; exec \"$@\"", "_"].concat(argv); }
    function micTest() {
        hub.vMicRuns = 6;      // a few short samples make a live-ish meter
        hub.vMicMsg = "Speak now…";
        vMicTestProc.running = false;
        vMicTestProc.running = true;
    }
    function histText(h) { return String(h.cleaned || h.text || h.final || h.raw || ""); }
    function histTime(h) {
        let t = h.ts !== undefined ? h.ts : (h.time !== undefined ? h.time : (h.created_at !== undefined ? h.created_at : h.timestamp));
        if (t === undefined || t === null || t === "") return "";
        const d = typeof t === "number" ? new Date(t < 1e12 ? t * 1000 : t) : new Date(t);
        return isNaN(d.getTime()) ? String(t) : Qt.formatDateTime(d, "d MMM, HH:mm");
    }

    Process {
        id: vSettingsProc
        command: ["obuntu-voice", "settings", "--json"]
        stdout: StdioCollector { id: vSetOut }
        onExited: code => {
            const d = hub.parseJson(vSetOut.text);
            const ok = code === 0 && d && typeof d === "object";
            hub.setAvail("settings", ok);
            hub.vSettings = ok ? d : null;
        }
    }
    Process {
        id: vMicsProc
        command: ["obuntu-voice", "mics", "--json"]
        stdout: StdioCollector { id: vMicsOut }
        onExited: code => {
            const d = hub.parseJson(vMicsOut.text);
            const list = Array.isArray(d) ? d : (d && Array.isArray(d.mics) ? d.mics : (d && Array.isArray(d.devices) ? d.devices : null));
            hub.setAvail("mics", code === 0 && !!list);
            hub.vMics = list || [];
        }
    }
    Process {
        id: vDictProc
        command: ["obuntu-voice", "dictionary", "list", "--json"]
        stdout: StdioCollector { id: vDictOut }
        onExited: code => {
            let d = hub.parseJson(vDictOut.text);
            if (d === undefined && code === 0) d = String(vDictOut.text || "").split("\n").map(x => x.trim()).filter(x => x);
            const list = Array.isArray(d) ? d : (d && Array.isArray(d.words) ? d.words : (d && Array.isArray(d.dictionary) ? d.dictionary : null));
            hub.setAvail("dict", code === 0 && !!list);
            hub.vDict = (list || []).map(w => typeof w === "object" ? String(w.word || w.text || w.id || "") : String(w)).filter(w => w);
        }
    }
    Process {
        id: vHistProc
        stdout: StdioCollector { id: vHistOut }
        onExited: code => {
            const d = hub.parseJson(vHistOut.text);
            const list = Array.isArray(d) ? d : (d && Array.isArray(d.items) ? d.items : (d && Array.isArray(d.history) ? d.history : null));
            hub.setAvail("history", code === 0 && !!list);
            hub.vHistory = list || [];
        }
    }
    Timer { id: vHistDebounce; interval: 300; onTriggered: hub.loadHistory() }
    Process {
        id: vMicTestProc
        command: hub.guarded(["obuntu-voice", "mic-test", "--json"])
        stdout: StdioCollector { id: vMicOut }
        onExited: code => {
            const d = hub.parseJson(vMicOut.text);
            if (code !== 0 || !d || typeof d !== "object") {
                hub.vMicRuns = 0;
                hub.vMicLevel = -1;
                hub.vMicMsg = "Microphone test isn't available yet.";
                return;
            }
            let lv = d.level !== undefined ? d.level : (d.peak !== undefined ? d.peak : (d.rms !== undefined ? d.rms : d.db));
            lv = Number(lv);
            if (isNaN(lv)) lv = 0;
            else if (lv < 0) lv = (lv + 60) / 60;      // dBFS
            else if (lv > 1) lv = lv / 100;            // percent
            hub.vMicLevel = Math.max(0, Math.min(1, lv));
            hub.vMicMsg = d.message || (d.ok === false ? "No sound: check the microphone." : (hub.vMicLevel < 0.05 ? "Very quiet: speak up or pick another microphone." : "Hearing you."));
            hub.vMicRuns = Math.max(0, hub.vMicRuns - 1);
            if (hub.vMicRuns > 0 && hub.open && hub.activeTab === "voice") { vMicTestProc.running = false; vMicTestProc.running = true; }
        }
    }
    Process {
        id: vCmdProc
        stdout: StdioCollector { id: vCmdOut }
        stderr: StdioCollector { id: vCmdErr }
        onExited: code => {
            const out = ((vCmdOut.text || "").trim() || (vCmdErr.text || "").trim()).split("\n").pop();
            hub.statusKind = code === 0 ? "ok" : "error";
            hub.statusToast = code === 0 ? (out || "Saved.")
                : ((/usage|invalid choice|unrecognized|not found|no such/i.test(out) || code === 127) ? "That isn't available yet in this version of Obuntu Voice." : (out || "That didn't work."));
            hub.refreshVoice();
        }
    }

    // Monochrome provider marks (logos where the icon font has one)
    function provGlyph(id) {
        const g = { "claude-sub": "✳", "anthropic": "✳", "antigravity-sub": "✦",
                    "gemini-sub": "󰊭", "gemini": "󰊭", "copilot-sub": "󰊤",
                    "ollama": "󰍹", "local-openai": "󰍹", "openwhispr": "󰍬", "obuntu-voice": "󰍬" };
        if (g[id]) return g[id];
        const n = String(id || "?").replace(/-sub$/, "");
        return n.charAt(0).toUpperCase();
    }

    // Friendly names: "Claude Pro / Max (via Claude Code CLI)" -> "Claude Pro / Max"
    function shortLabel(p) { return String(p.label || p.id).replace(/\s*\(.*\)\s*$/, ""); }
    function viaLabel(p) { const m = String(p.label || "").match(/\(([^)]*)\)/); return m ? m[1] : ""; }
    function provState(p) {
        if (p.ready) return { text: "Ready", tone: Theme.c.green, action: "Test", kind: "secondary" };
        if (p.kind === "subscription" && !p.installed) return { text: "Not installed", tone: Theme.c.muted, action: "Install", kind: "primary" };
        if (p.kind === "subscription") return { text: p.configured ? "Blocked by policy" : "Signed out", tone: Theme.c.yellow, action: "Sign in", kind: "primary" };
        if (p.id === "ollama") return { text: p.installed ? "No models yet" : "Not installed", tone: Theme.c.muted, action: p.installed ? "Set up" : "Install", kind: "primary" };
        if (p.kind === "local") return { text: "No server running", tone: Theme.c.muted, action: "Connect", kind: "secondary" };
        return { text: p.configured ? "Blocked by policy" : "No key", tone: p.configured ? Theme.c.yellow : Theme.c.muted, action: "Add key", kind: "secondary" };
    }
    readonly property var provGroups: [
        { kind: "local", title: "On this computer", note: "Private: nothing leaves the machine" },
        { kind: "subscription", title: "Subscriptions", note: "Use the plans you already pay for" },
        { kind: "cloud", title: "API keys", note: "Pay per use; keys live in your keyring" }
    ]

    // Chips that share a parent form one radio group: Tab lands on the chosen one,
    // Left/Right/Home/End pick and move, Enter/Space pick. `radio: false` makes a
    // chip a plain button (each one a Tab stop), e.g. "word ✕" remove chips.
    component Chip: Rectangle {
        id: chip
        readonly property bool _chip: true
        property string text: ""
        property bool on: false
        property bool radio: true
        property color tone: Theme.c.accent
        signal clicked()
        implicitWidth: chipTxt.implicitWidth + 22
        implicitHeight: 26
        radius: height / 2
        color: on ? Theme.alpha(tone, 0.18) : (chipMa.containsMouse ? Theme.c.surface : "transparent")
        function group() {
            const out = [], kids = chip.parent ? chip.parent.children : [];
            for (let i = 0; i < kids.length; i++) if (kids[i] && kids[i]._chip === true && kids[i].radio && kids[i].visible) out.push(kids[i]);
            return out;
        }
        function pickAt(g, i) {
            const c = g[Math.max(0, Math.min(g.length - 1, i))];
            if (!c) return;
            c.forceActiveFocus(Qt.TabFocusReason);     // focus first, then pick
            if (!c.on) c.clicked();
        }
        activeFocusOnTab: !chip.radio || chip.on || chip.activeFocus || (chip.group().indexOf(chip) === 0 && !chip.group().some(c => c.on))
        Keys.onPressed: ev => {
            const k = ev.key;
            if (Theme.isActivate(ev)) chip.clicked();
            else if (chip.radio && (k === Qt.Key_Right || k === Qt.Key_Left || k === Qt.Key_Home || k === Qt.Key_End)) {
                const g = chip.group(), at = g.indexOf(chip);
                chip.pickAt(g, k === Qt.Key_Right ? at + 1 : k === Qt.Key_Left ? at - 1 : k === Qt.Key_Home ? 0 : g.length - 1);
            } else return;
            ev.accepted = true;
        }
        Accessible.role: chip.radio ? Accessible.RadioButton : Accessible.Button
        Accessible.name: chip.text
        Accessible.checkable: chip.radio
        Accessible.checked: chip.on
        Accessible.focusable: true
        Accessible.onPressAction: chip.clicked()
        FocusRing {}
        border.width: 1
        border.color: on ? Theme.alpha(tone, 0.6) : Theme.c.border
        Text {
            id: chipTxt
            anchors.centerIn: parent
            text: chip.text
            color: chip.on ? Theme.c.fg : Theme.c.muted
            font.family: Theme.font
            font.pixelSize: Theme.textSm
            font.weight: chip.on ? Font.DemiBold : Font.Normal
        }
        MouseArea { id: chipMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: chip.clicked() }
    }

    component Tag: Rectangle {
        property string text: ""
        property color tone: Theme.c.muted
        implicitWidth: tagTxt.implicitWidth + 12
        implicitHeight: 18
        radius: 9
        color: Theme.alpha(tone, 0.14)
        Text { id: tagTxt; anchors.centerIn: parent; text: parent.text; color: parent.tone; font.family: Theme.font; font.pixelSize: Theme.textXs; font.weight: Font.DemiBold }
    }

    component OptRow: Rectangle {
        id: orow
        readonly property bool _hubRow: true
        property var opt: ({})
        property bool isCurrent: false
        property bool isRec: false
        property string role: ""
        Layout.fillWidth: true
        implicitHeight: 38
        radius: Theme.radius - 2
        color: isCurrent ? Theme.alpha(Theme.c.accent, 0.12) : (oMa.containsMouse ? Theme.alpha(Theme.c.bg, 0.6) : "transparent")
        // One Tab stop per row: Enter/Space presses its button, Up/Down move between rows
        function act() {
            if (orow.opt.ok && orow.isCurrent) return;
            if (orow.opt.ok) hub.setRoute(orow.role, orow.opt.spec);
            else if (orow.opt.fix) {
                const f = orow.opt.fix;
                // Downloads also put the model on this job when they finish
                const argv = (f.kind === "download" && f.argv.length === 3) ? f.argv.concat(["--role", orow.role]) : f.argv;
                hub.runFix({ label: f.label, argv: argv, kind: f.kind }, f.label + " " + orow.opt.label);
            }
        }
        activeFocusOnTab: true
        Keys.onPressed: ev => hub.rowKeys(orow, ev, orow.act)
        Accessible.role: Accessible.ListItem
        Accessible.name: (orow.opt.label || "") + (orow.isCurrent ? ", in use" : "") + (orow.isRec ? ", recommended" : "")
        Accessible.description: (orow.opt.ok ? (orow.opt.note || "") : (orow.opt.status_text || "")) + ". Enter: " + oBtn.text
        Accessible.selected: orow.isCurrent
        Accessible.focusable: true
        Accessible.onPressAction: orow.act()
        FocusRing { gap: -Theme.focusWidth }
        MouseArea { id: oMa; anchors.fill: parent; hoverEnabled: true; acceptedButtons: Qt.NoButton }
        RowLayout {
            anchors.fill: parent
            anchors.leftMargin: 10
            anchors.rightMargin: 6
            spacing: 8
            Rectangle { width: 6; height: 6; radius: 3; color: orow.opt.ok ? Theme.c.green : Theme.c.border; Layout.alignment: Qt.AlignVCenter }
            Text { text: orow.opt.label || ""; color: orow.opt.ok ? Theme.c.fg : Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textMd; font.weight: Font.Medium; Layout.maximumWidth: 220; elide: Text.ElideRight }
            Tag { visible: orow.isRec; text: "Recommended"; tone: Theme.c.green }
            Tag { visible: !!orow.opt.vision && orow.role !== "vision" && orow.role !== "grounder"; text: "Vision"; tone: Theme.c.cyan }
            Text { Layout.fillWidth: true; elide: Text.ElideRight; text: orow.opt.ok ? (orow.opt.note || "") : (orow.opt.status_text + (orow.opt.note ? " · " + orow.opt.note : "")); color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm }
            ObButton {
                id: oBtn
                Layout.alignment: Qt.AlignVCenter
                implicitHeight: 26
                activeFocusOnTab: false       // the row is the Tab stop
                kind: orow.opt.ok && orow.isCurrent ? "ghost" : "secondary"
                enabled_: !(orow.opt.ok && orow.isCurrent)
                text: orow.opt.ok ? (orow.isCurrent ? "In use" : "Use") : (orow.opt.fix ? orow.opt.fix.label : "Set up")
                onClicked: orow.act()
            }
        }
    }

    component ProvBadge: Rectangle {
        property string pid: ""
        Accessible.ignored: true
        width: 26; height: 26; radius: 7
        color: Theme.alpha(Theme.c.fg, 0.06)
        border.width: 1
        border.color: Theme.c.border
        Text { anchors.centerIn: parent; text: hub.provGlyph(parent.pid); color: Theme.c.fg; font.family: Theme.mono; font.pixelSize: Theme.text; font.weight: Font.DemiBold }
    }

    // One model in search results: status, tags and its one-click action for `role`
    component CatRow: Rectangle {
        id: crow
        readonly property bool _hubRow: true
        property var e: ({})
        property string role: ""
        readonly property var btn: hub.catButton(e, role)
        Layout.fillWidth: true
        implicitHeight: 46
        radius: Theme.radius - 2
        color: cMa.containsMouse ? Theme.alpha(Theme.c.surface, 0.8) : "transparent"
        // One Tab stop per row: Enter/Space presses its button, Up/Down move between rows
        activeFocusOnTab: true
        Keys.onPressed: ev => hub.rowKeys(crow, ev, () => { if (crow.btn.on) hub.runCat(crow.e, crow.role); })
        Accessible.role: Accessible.ListItem
        Accessible.name: (crow.e.label || "") + ((crow.e.current_for || []).length ? ", in use" : "")
        Accessible.description: [crow.e.provider_name, crow.e.status_text, crow.e.note].filter(x => x).join(", ") + (crow.btn.on ? ". Enter: " + crow.btn.text : "")
        Accessible.focusable: true
        Accessible.onPressAction: if (crow.btn.on) hub.runCat(crow.e, crow.role)
        FocusRing { gap: -Theme.focusWidth }
        MouseArea { id: cMa; anchors.fill: parent; hoverEnabled: true; acceptedButtons: Qt.NoButton }
        RowLayout {
            anchors.fill: parent
            anchors.leftMargin: 8
            anchors.rightMargin: 6
            spacing: 10
            ProvBadge { pid: crow.e.provider || ""; Layout.alignment: Qt.AlignVCenter }
            ColumnLayout {
                Layout.fillWidth: true
                Layout.minimumWidth: 0
                spacing: 1
                RowLayout {
                    spacing: 6
                    Layout.fillWidth: true
                    Text { Layout.maximumWidth: 280; elide: Text.ElideRight; text: crow.e.label || ""; color: crow.e.ok ? Theme.c.fg : Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textMd; font.weight: Font.Medium }
                    Tag { visible: !!crow.e.size_gb; text: (crow.e.size_gb || 0) + " GB"; tone: Theme.c.muted }
                    Tag { visible: (crow.e.tags || []).indexOf("vision") >= 0; text: "Vision"; tone: Theme.c.cyan }
                    Tag { visible: crow.e.kind === "voice"; text: hub.jobShort[(crow.e.roles || [])[0]] || "Voice"; tone: Theme.c.accent }
                    Tag { visible: (crow.e.current_for || []).length > 0; text: "In use: " + (crow.e.current_for || []).map(r => hub.jobShort[r] || r).join(", "); tone: Theme.c.green }
                    Item { Layout.fillWidth: true }
                }
                Text {
                    Layout.fillWidth: true; elide: Text.ElideRight
                    text: [crow.e.provider_name, crow.e.status_text, crow.e.note].filter(x => x).join(" · ")
                    color: crow.e.status === "too_big" ? Theme.yellowText : Theme.c.muted
                    font.family: Theme.font; font.pixelSize: Theme.textSm
                }
            }
            Rectangle { width: 6; height: 6; radius: 3; Layout.alignment: Qt.AlignVCenter
                        color: crow.e.ok ? Theme.c.green : (crow.e.status === "too_big" ? Theme.c.yellow : Theme.c.border) }
            ObButton {
                Layout.alignment: Qt.AlignVCenter
                implicitHeight: 26
                activeFocusOnTab: false       // the row is the Tab stop
                kind: crow.btn.kind
                enabled_: crow.btn.on
                text: crow.btn.text
                onClicked: hub.runCat(crow.e, crow.role)
            }
        }
    }

    component SectionTitle: ColumnLayout {
        property string title: ""
        property string note: ""
        spacing: 1
        Layout.fillWidth: true
        Layout.topMargin: 6
        Text { text: parent.title; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.text; font.weight: Font.DemiBold }
        Text { visible: parent.note !== ""; text: parent.note; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm }
    }

    Item {
        id: keyCatcher
        focus: hub.open
    }

    Rectangle {
        id: card
        anchors.fill: parent
        color: Theme.c.bg
        // Any key shows the focus ring (it stays hidden after a mouse open)
        Keys.onPressed: ev => { Theme.ringHidden = false; ev.accepted = false; }

        MouseArea { anchors.fill: parent }

        ColumnLayout {
            anchors.fill: parent
            anchors.margins: 20
            spacing: 14

            // Header
            RowLayout {
                Layout.fillWidth: true
                Layout.fillHeight: false
                spacing: 12

                Rectangle {
                    width: 38; height: 38; radius: Theme.radius
                    color: Theme.alpha(Theme.c.accent, 0.16)
                    Text { anchors.centerIn: parent; text: "󰚩"; color: Theme.c.accent; font.family: Theme.mono; font.pixelSize: Theme.textXl }
                }
                ColumnLayout {
                    spacing: 1
                    Text { text: "AI Hub"; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textXl; font.weight: Font.DemiBold }
                    Text {
                        text: {
                            const n = (hub.providers || []).filter(p => p.ready).length;
                            return n === 0 ? "Connect a model to get started" : (n + " connected · choose which model does each job");
                        }
                        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                    }
                }
                Item { Layout.fillWidth: true }

                Text {
                    visible: hub.managedBy("ai.mode") !== ""
                    text: "󰒃  " + hub.managedBy("ai.mode")
                    color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs
                    Accessible.role: Accessible.StaticText
                    Accessible.name: hub.managedBy("ai.mode")
                }
                // Privacy policy switch: Local only <-> Hybrid (greyed out, never hidden, when managed)
                Rectangle {
                    opacity: hub.managedBy("ai.mode") !== "" ? 0.55 : 1
                    implicitWidth: polRow.implicitWidth + 4
                    implicitHeight: 30
                    radius: 15
                    color: Theme.c.surface
                    border.width: 1
                    border.color: Theme.c.border
                    Row {
                        id: polRow
                        anchors.centerIn: parent
                        spacing: 2
                        Repeater {
                            model: [{ id: "local", label: "󰌾  Local only" }, { id: "hybrid", label: "󰖟  Cloud allowed" }]
                            delegate: Rectangle {
                                id: polBtn
                                required property var modelData
                                readonly property bool on: (hub.policy.mode || "local") === modelData.id
                                width: pTxt.implicitWidth + 20; height: 26; radius: 13
                                activeFocusOnTab: true
                                Keys.onPressed: ev => { if (Theme.isActivate(ev)) { if (!polBtn.on && hub.managedBy("ai.mode") === "") hub.runArgvInTerm("Switch AI policy", ["obuntu-ai", "policy", polBtn.modelData.id]); ev.accepted = true; } }
                                Accessible.role: Accessible.RadioButton
                                Accessible.name: polBtn.modelData.id === "local" ? "Local only" : "Cloud allowed"
                                Accessible.checkable: true
                                Accessible.checked: polBtn.on
                                Accessible.focusable: true
                                Accessible.description: hub.managedBy("ai.mode")
                                FocusRing {}
                                color: on ? (modelData.id === "local" ? Theme.alpha(Theme.c.green, 0.2) : Theme.alpha(Theme.c.yellow, 0.2)) : "transparent"
                                Text { id: pTxt; anchors.centerIn: parent; text: modelData.label; color: parent.on ? Theme.c.fg : Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm }
                                MouseArea {
                                    anchors.fill: parent
                                    cursorShape: Qt.PointingHandCursor
                                    enabled: hub.managedBy("ai.mode") === ""
                                    onClicked: if (!parent.on) hub.runArgvInTerm("Switch AI policy", ["obuntu-ai", "policy", modelData.id])
                                }
                            }
                        }
                    }
                }
                ObButton { kind: "ghost"; icon: "󰑐"; text: ""; accessibleName: "Refresh"; implicitWidth: 32; onClicked: hub.refresh() }
                ObButton { kind: "ghost"; icon: "󰅖"; text: ""; accessibleName: "Close"; implicitWidth: 32; onClicked: hub.open = false }
            }

            // Tabs
            RowLayout {
                Layout.fillWidth: true
                Layout.fillHeight: false
                spacing: 6
                Repeater {
                    id: tabRep
                    model: [
                        { id: "providers", label: "Providers" },
                        { id: "threads",   label: "Threads" },
                        { id: "search",    label: "Models" },
                        { id: "models",    label: "Local engines" },
                        { id: "routes",    label: "Who does what" },
                        { id: "voice",     label: "Voice" },
                        { id: "usage",     label: "Usage & tools" }
                    ]
                    delegate: Rectangle {
                        required property var modelData
                        required property int index
                        readonly property bool on: hub.activeTab === modelData.id
                        implicitWidth: tTxt.implicitWidth + 26
                        implicitHeight: 30
                        radius: 15
                        color: on ? Theme.c.surface : (tMa.containsMouse ? Theme.alpha(Theme.c.surface, 0.5) : "transparent")
                        border.width: on ? 1 : 0
                        border.color: Theme.c.border
                        Text { id: tTxt; anchors.centerIn: parent; text: modelData.label; color: parent.on ? Theme.c.fg : Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.text; font.weight: parent.on ? Font.DemiBold : Font.Normal }
                        MouseArea { id: tMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: hub.activeTab = modelData.id }
                        // Keyboard: the current tab is the Tab stop; Left/Right/Home/End switch tabs
                        id: tabBtn
                        activeFocusOnTab: on || activeFocus      // keeps a focused tab valid while a click switches tabs
                        Accessible.role: Accessible.PageTab
                        Accessible.name: modelData.label
                        Accessible.checkable: true
                        Accessible.checked: on
                        Accessible.focusable: true
                        Accessible.onPressAction: hub.activeTab = modelData.id
                        function pickTab(i) {
                            const t = tabRep.itemAt(Math.max(0, Math.min(tabRep.count - 1, i)));
                            if (!t) return;
                            t.forceActiveFocus(Qt.TabFocusReason);     // focus first, then switch
                            hub.activeTab = t.tabId;
                        }
                        Keys.onPressed: ev => {
                            const k = ev.key;
                            if (Theme.isActivate(ev)) hub.activeTab = modelData.id;
                            else if (k === Qt.Key_Right) tabBtn.pickTab(index + 1);
                            else if (k === Qt.Key_Left) tabBtn.pickTab(index - 1);
                            else if (k === Qt.Key_Home) tabBtn.pickTab(0);
                            else if (k === Qt.Key_End) tabBtn.pickTab(tabRep.count - 1);
                            else return;
                            ev.accepted = true;
                        }
                        readonly property string tabId: modelData.id
                        FocusRing {}
                    }
                }
                Item { Layout.fillWidth: true }
                Text {
                    visible: hub.statusToast !== ""
                    Layout.fillWidth: true
                    Layout.minimumWidth: 0
                    Layout.maximumWidth: 380
                    horizontalAlignment: Text.AlignRight
                    elide: Text.ElideRight
                    text: hub.statusToast
                    color: hub.statusKind === "ok" ? Theme.greenText : (hub.statusKind === "error" ? Theme.redText : Theme.c.muted)
                    font.family: Theme.font
                    font.pixelSize: Theme.textSm
                }
                ObButton {
                    visible: !!hub.statusFix && hub.statusKind === "error"
                    implicitHeight: 26
                    kind: "primary"
                    text: hub.statusFix ? hub.statusFix.label : ""
                    onClicked: hub.runFix(hub.statusFix)
                }
            }

            // ---------- Providers ----------
            Flickable {
                Layout.fillWidth: true
                Layout.fillHeight: true
                visible: hub.activeTab === "providers"
                clip: true
                contentHeight: provCol.implicitHeight
                boundsBehavior: Flickable.StopAtBounds
                ColumnLayout {
                    id: provCol
                    width: parent.width
                    spacing: 2
                    Repeater {
                        model: hub.provGroups
                        delegate: ColumnLayout {
                            id: grp
                            required property var modelData
                            Layout.fillWidth: true
                            spacing: 2
                            SectionTitle { title: grp.modelData.title; note: grp.modelData.note }
                            Item { implicitHeight: 4 }
                            Repeater {
                                model: (hub.providers || []).filter(p => p.kind === grp.modelData.kind)
                                delegate: Rectangle {
                                    id: prow
                                    required property var modelData
                                    readonly property var st: hub.provState(modelData)
                                    Layout.fillWidth: true
                                    implicitHeight: 50
                                    radius: Theme.radius
                                    color: pMa.containsMouse ? Theme.c.surface : "transparent"
                                    MouseArea { id: pMa; anchors.fill: parent; hoverEnabled: true; acceptedButtons: Qt.NoButton }
                                    RowLayout {
                                        anchors.fill: parent
                                        anchors.leftMargin: 12
                                        anchors.rightMargin: 10
                                        spacing: 12
                                        ProvBadge { pid: prow.modelData.id; Layout.alignment: Qt.AlignVCenter }
                                        Rectangle { width: 8; height: 8; radius: width / 2; color: prow.st.tone; Layout.alignment: Qt.AlignVCenter }
                                        ColumnLayout {
                                            Layout.fillWidth: true
                                            spacing: 1
                                            Text { Layout.fillWidth: true; elide: Text.ElideRight; text: hub.shortLabel(prow.modelData); color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.text; font.weight: Font.Medium }
                                            Text {
                                                Layout.fillWidth: true; elide: Text.ElideRight
                                                text: prow.modelData.id === "antigravity-sub"
                                                    ? "agy CLI · answers prompts in plan mode (no file edits) · Gemini & Claude models on your Google plan"
                                                    : ([hub.viaLabel(prow.modelData), prow.modelData.ready && prow.modelData.model && prow.modelData.model !== "auto" ? prow.modelData.model : ""].filter(s => s).join(" · ") || prow.modelData.id)
                                                color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                                            }
                                        }
                                        Tag { text: prow.st.text; tone: prow.st.tone; Layout.alignment: Qt.AlignVCenter }
                                        ObButton {
                                            visible: !!prow.modelData.app
                                            Layout.alignment: Qt.AlignVCenter
                                            implicitHeight: 28
                                            kind: "ghost"
                                            text: "Open app"
                                            onClicked: { hub.stepAside(); Quickshell.execDetached([prow.modelData.app]); }
                                        }
                                        ObButton {
                                            Layout.alignment: Qt.AlignVCenter
                                            implicitHeight: 28
                                            kind: prow.st.kind
                                            text: prow.st.action
                                            onClicked: prow.modelData.ready
                                                ? hub.runArgvInTerm("Test " + hub.shortLabel(prow.modelData), ["obuntu-ai", "test", prow.modelData.id])
                                                : hub.runArgvInTerm("Connect " + hub.shortLabel(prow.modelData), ["obuntu-ai", "connect", prow.modelData.id])
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // ---------- Models: search everything ----------
            ColumnLayout {
                id: searchView
                Layout.fillWidth: true
                Layout.fillHeight: true
                visible: hub.activeTab === "search"
                spacing: 8
                readonly property var results: visible ? hub.searchModels(hub.modelQuery, "", hub.searchKind) : []

                RowLayout {
                    Layout.fillWidth: true
                    Layout.fillHeight: false
                    spacing: 6
                    ObField {
                        id: modelSearch
                        Layout.fillWidth: true
                        icon: "󰍉"
                        placeholder: "Search models: name, provider, vision, coding, fast, local, under 5 GB…"
                        onTextChanged: hub.modelQuery = text
                    }
                    Repeater {
                        model: [{ id: "all", label: "All" }, { id: "local", label: "Local" }, { id: "subscription", label: "Plans" },
                                { id: "cloud", label: "API" }, { id: "voice", label: "Voice" }]
                        delegate: Chip {
                            required property var modelData
                            text: modelData.label
                            on: hub.searchKind === modelData.id
                            onClicked: hub.searchKind = modelData.id
                        }
                    }
                }
                RowLayout {
                    Layout.fillWidth: true
                    Layout.fillHeight: false
                    visible: hub.searchKind !== "voice"
                    spacing: 4
                    Text { text: "Use for"; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; Layout.rightMargin: 4 }
                    Repeater {
                        model: hub.taskRoles
                        delegate: Chip {
                            required property var modelData
                            text: hub.jobShort[modelData]
                            on: hub.searchRole === modelData
                            onClicked: hub.searchRole = modelData
                        }
                    }
                    Item { Layout.fillWidth: true }
                }
                Text {
                    Layout.fillWidth: true
                    elide: Text.ElideRight
                    text: (hub.catalog.models || []).length === 0 ? "Looking for models…"
                        : searchView.results.length + " of " + (hub.catalog.models || []).length + " models"
                          + (hub.catalog.hardware && hub.catalog.hardware.ram_gb ? " · this PC: " + (hub.catalog.hardware.vram_gb || 0) + " GB GPU, " + hub.catalog.hardware.ram_gb + " GB memory" : "")
                    color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                }
                ListView {
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    clip: true
                    spacing: 1
                    boundsBehavior: Flickable.StopAtBounds
                    model: searchView.results.slice(0, 200)
                    delegate: CatRow {
                        required property var modelData
                        width: ListView.view ? ListView.view.width : 0
                        e: modelData
                        role: modelData.kind === "voice" ? ((modelData.roles || [])[0] || "") : hub.searchRole
                    }
                }
                Text {
                    visible: searchView.results.length === 0 && (hub.catalog.models || []).length > 0
                    Layout.fillWidth: true
                    horizontalAlignment: Text.AlignHCenter
                    text: "No models match. Try fewer words, or a tag like vision, coding, fast or local."
                    color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.text
                }
            }

            // ---------- Local models ----------
            ColumnLayout {
                Layout.fillWidth: true
                Layout.fillHeight: true
                visible: hub.activeTab === "models"
                spacing: 10

                RowLayout {
                    Layout.fillWidth: true
                    Layout.fillHeight: false
                    spacing: 6
                    Text {
                        Layout.fillWidth: true
                        elide: Text.ElideRight
                        text: {
                            const hw = hub.modelCatalog.hardware || {};
                            return (hw.gpu_name || "CPU only") + " · " + (hw.vram_gb || 0) + " GB VRAM · " + (hw.ram_gb || 0) + " GB RAM";
                        }
                        color: Theme.c.muted
                        font.family: Theme.font
                        font.pixelSize: Theme.textSm
                    }
                    Repeater {
                        model: [{ id: "all", label: "All" }, { id: "recommended", label: "Best fit" }, { id: "ollama", label: "Ollama" }, { id: "hf", label: "GGUF" }]
                        delegate: Chip {
                            required property var modelData
                            text: modelData.label
                            on: hub.modelFilter === modelData.id
                            onClicked: hub.modelFilter = modelData.id
                        }
                    }
                }

                Text {
                    visible: hub.filteredModels.length === 0
                    Layout.fillWidth: true
                    Layout.topMargin: 30
                    horizontalAlignment: Text.AlignHCenter
                    text: "No models match this filter."
                    color: Theme.c.muted
                    font.family: Theme.font
                    font.pixelSize: Theme.text
                }

                ListView {
                    visible: hub.filteredModels.length > 0
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    clip: true
                    spacing: 2
                    boundsBehavior: Flickable.StopAtBounds
                    model: hub.filteredModels
                    delegate: Rectangle {
                        id: mrow
                        required property var modelData
                        readonly property bool best: (modelData.fit || "").indexOf("RECOMMENDED") >= 0
                        width: ListView.view ? ListView.view.width : 0
                        height: 54
                        radius: Theme.radius
                        color: mMa.containsMouse ? Theme.c.surface : (modelData.active ? Theme.alpha(Theme.c.green, 0.08) : "transparent")
                        MouseArea { id: mMa; anchors.fill: parent; hoverEnabled: true; acceptedButtons: Qt.NoButton }
                        RowLayout {
                            anchors.fill: parent
                            anchors.leftMargin: 12
                            anchors.rightMargin: 10
                            spacing: 12
                            Rectangle {
                                width: 8; height: 8; radius: width / 2; Layout.alignment: Qt.AlignVCenter
                                color: mrow.modelData.active ? Theme.c.green : (mrow.modelData.installed ? Theme.c.accent : Theme.c.border)
                            }
                            ColumnLayout {
                                Layout.fillWidth: true
                                Layout.minimumWidth: 0
                                spacing: 3
                                RowLayout {
                                    spacing: 6
                                    Text { Layout.maximumWidth: 300; elide: Text.ElideRight; text: mrow.modelData.name; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.text; font.weight: Font.Medium }
                                    Tag { visible: mrow.best; text: "Best fit"; tone: Theme.c.green }
                                    Tag { visible: !!mrow.modelData.vision; text: "Vision"; tone: Theme.c.cyan }
                                    Tag { text: mrow.modelData.size_gb + " GB"; tone: Theme.c.muted }
                                }
                                Text {
                                    Layout.fillWidth: true
                                    elide: Text.ElideRight
                                    text: [mrow.modelData.recommended_for || "", (mrow.best ? "" : (mrow.modelData.fit || "").toLowerCase())].filter(s => s).join(" · ")
                                    color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                                }
                            }
                            ObButton {
                                Layout.alignment: Qt.AlignVCenter
                                implicitHeight: 28
                                kind: mrow.modelData.active ? "secondary" : (mrow.modelData.installed ? "primary" : "secondary")
                                enabled_: !mrow.modelData.active || (mrow.modelData.active_roles || []).length < 2
                                text: {
                                    const m = mrow.modelData, roles = m.active_roles || [];
                                    if (roles.length >= 2) return "In use";
                                    if (roles.indexOf("computer") >= 0) return "Planner";
                                    if (roles.indexOf("grounder") >= 0) return "Grounder";
                                    if (m.active) return "In use";
                                    if (m.engine === "ollama") return m.installed ? "Use" : "Download";
                                    return "Serve";
                                }
                                onClicked: {
                                    const m = mrow.modelData;
                                    if (m.engine === "ollama") {
                                        if (m.installed) hub.activateInstalledModel(m.id);
                                        else hub.runArgvInTerm("Download " + m.name, ["obuntu-computer", "models", "--pull", m.id]);
                                    } else hub.runArgvInTerm("Serve " + m.name, ["obuntu-computer", "models", "--serve", m.id]);
                                }
                            }
                        }
                    }
                }
            }

            // ---------- Who does what (task routing) ----------
            Flickable {
                Layout.fillWidth: true
                Layout.fillHeight: true
                visible: hub.activeTab === "routes"
                clip: true
                contentHeight: routeCol.implicitHeight
                boundsBehavior: Flickable.StopAtBounds
                ColumnLayout {
                    id: routeCol
                    width: parent.width
                    spacing: 2

                    SectionTitle { title: "Pick the model for each job"; note: "Only models that work right now can be picked. Test sends one tiny prompt." }
                    Item { implicitHeight: 4 }
                    Repeater {
                        model: [
                            { role: "default",  icon: "󰭹", name: "Everyday assistant", desc: "Super+A and quick questions" },
                            { role: "fast",     icon: "󱐋", name: "Fast answers",       desc: "Low-latency replies and shell help" },
                            { role: "smart",    icon: "󰧑", name: "Deep thinking",      desc: "Hard problems and system triage" },
                            { role: "code",     icon: "󰅩", name: "Coding",             desc: "Refactoring and scaffolding" },
                            { role: "vision",   icon: "󰈈", name: "Seeing the screen",  desc: "Screenshots and visual extraction" },
                            { role: "computer", icon: "󰍹", name: "Computer control",   desc: "Plans clicks and typing for Computer Pilot" },
                            { role: "grounder", icon: "󰆾", name: "Finding things",     desc: "Optional vision helper for unlabelled icons" }
                        ]
                        delegate: Rectangle {
                            id: rrow
                            readonly property bool _hubRow: true
                            required property var modelData
                            readonly property string role: modelData.role
                            readonly property bool editing: hub.routeEditing === role
                            readonly property var info: hub.roleInfo(role)
                            readonly property string current: info.current || hub.routes[role] || "auto"
                            readonly property bool broken: info.current_ok === false
                            readonly property var test: hub.testResults[role] || null
                            readonly property bool searching: editing && hub.routeQuery.trim() !== ""
                            readonly property var ready: editing && !searching ? hub.readyFor(role) : []
                            readonly property var needs: editing && !searching ? hub.setupFor(role) : []
                            readonly property var found: searching ? hub.searchModels(hub.routeQuery, role, "all").slice(0, 30) : []
                            Layout.fillWidth: true
                            implicitHeight: rcol.implicitHeight + 8
                            radius: Theme.radius
                            color: editing ? Theme.c.surface : (rMa.containsMouse ? Theme.alpha(Theme.c.surface, 0.7) : "transparent")
                            MouseArea { id: rMa; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: hub.routeEditing = rrow.editing ? "" : rrow.role }
                            // Enter/Space opens or closes the chooser, Up/Down move between jobs
                            activeFocusOnTab: true
                            Keys.onPressed: ev => hub.rowKeys(rrow, ev, () => hub.routeEditing = rrow.editing ? "" : rrow.role)
                            Accessible.role: Accessible.ListItem
                            Accessible.name: rrow.modelData.name + ", " + (rrow.current === "auto" ? "Automatic" : (rrow.info.current_label || rrow.current))
                            Accessible.description: (rrow.broken ? rrow.info.problem : rrow.modelData.desc) + (rrow.editing ? ". Choices shown" : ". Enter shows the choices")
                            Accessible.focusable: true
                            Accessible.onPressAction: hub.routeEditing = rrow.editing ? "" : rrow.role
                            FocusRing { gap: -Theme.focusWidth }
                            ColumnLayout {
                                id: rcol
                                x: 12; y: 4
                                width: parent.width - 22
                                spacing: 4
                                RowLayout {
                                    Layout.fillWidth: true
                                    Layout.preferredHeight: 44
                                    spacing: 12
                                    Text { text: rrow.modelData.icon; color: Theme.c.accent; font.family: Theme.mono; font.pixelSize: 16; Layout.preferredWidth: 20 }
                                    ColumnLayout {
                                        Layout.fillWidth: true
                                        spacing: 1
                                        Text { text: rrow.modelData.name; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.text; font.weight: Font.Medium }
                                        Text {
                                            Layout.fillWidth: true; elide: Text.ElideRight
                                            text: rrow.broken ? rrow.info.problem
                                                : (rrow.current === "auto"
                                                    ? (rrow.info.active ? "Automatic: using " + rrow.info.active_label : (hub.routeOpts.hw_tier ? "Automatic: nothing can do this yet" : rrow.modelData.desc))
                                                    : rrow.modelData.desc)
                                            color: rrow.broken ? Theme.yellowText : Theme.c.muted
                                            font.family: Theme.font; font.pixelSize: Theme.textSm
                                        }
                                    }
                                    Rectangle {
                                        width: 7; height: 7; radius: width / 2; Layout.alignment: Qt.AlignVCenter
                                        color: rrow.broken ? Theme.c.yellow : (rrow.info.active ? Theme.c.green : Theme.c.border)
                                    }
                                    Text {
                                        Layout.maximumWidth: 200
                                        elide: Text.ElideRight
                                        text: rrow.current === "auto" ? "Automatic" : (rrow.info.current_label || rrow.current)
                                        color: rrow.current === "auto" ? Theme.c.muted : Theme.c.fg
                                        font.family: Theme.font
                                        font.pixelSize: Theme.textSm
                                    }
                                    ObButton {
                                        Layout.alignment: Qt.AlignVCenter
                                        implicitHeight: 26
                                        kind: "ghost"
                                        enabled_: !testProc.running
                                        text: rrow.test && rrow.test.state === "running" ? "Testing…" : "Test"
                                        onClicked: hub.testRole(rrow.role)
                                    }
                                    Text { text: rrow.editing ? "󰅃" : "󰅀"; color: Theme.c.muted; font.family: Theme.mono; font.pixelSize: Theme.textMd }
                                }

                                // Test result / problem with its one-click fix
                                RowLayout {
                                    visible: (!!rrow.test && rrow.test.state !== "running") || (rrow.broken && !!rrow.info.fix)
                                    Layout.fillWidth: true
                                    Layout.leftMargin: 32
                                    spacing: 8
                                    Text {
                                        Layout.fillWidth: true
                                        wrapMode: Text.WordWrap
                                        text: rrow.test && rrow.test.state !== "running" ? ((rrow.test.state === "ok" ? "󰄬  " : "󰅖  ") + rrow.test.message) : ""
                                        color: rrow.test && rrow.test.state === "ok" ? Theme.greenText : Theme.redText
                                        font.family: Theme.font; font.pixelSize: Theme.textSm
                                    }
                                    ObButton {
                                        readonly property var fx: (rrow.test && rrow.test.state === "fail" && rrow.test.fix) ? rrow.test.fix : (rrow.broken ? rrow.info.fix : null)
                                        visible: !!fx
                                        implicitHeight: 26
                                        kind: "primary"
                                        text: fx ? fx.label : ""
                                        onClicked: hub.runFix(fx, rrow.modelData.name)
                                    }
                                }

                                // Chooser
                                ColumnLayout {
                                    visible: rrow.editing
                                    Layout.fillWidth: true
                                    Layout.leftMargin: 32
                                    Layout.bottomMargin: 6
                                    spacing: 2

                                    // Search every model that can do this job (all providers, incl. not set up yet)
                                    ObField {
                                        Layout.fillWidth: true
                                        Layout.bottomMargin: 4
                                        implicitHeight: 32
                                        icon: "󰍉"
                                        placeholder: "Search models for " + rrow.modelData.name.toLowerCase() + ": name, provider, local, fast, under 5 GB…"
                                        onTextChanged: if (rrow.editing) hub.routeQuery = text
                                        onVisibleChanged: if (!visible) text = ""
                                    }
                                    Repeater {
                                        model: rrow.found
                                        delegate: CatRow {
                                            required property var modelData
                                            e: modelData
                                            role: rrow.role
                                        }
                                    }
                                    Text {
                                        visible: rrow.searching && rrow.found.length === 0
                                        text: (hub.catalog.models || []).length ? "No model for this job matches “" + hub.routeQuery.trim() + "”." : "Looking for models…"
                                        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                                    }

                                    OptRow {
                                        visible: !rrow.searching
                                        role: rrow.role
                                        opt: ({ spec: "auto", label: "Automatic", ok: true, note: rrow.info.active ? "Best ready model, now " + rrow.info.active_label : "Best ready model (local first while Local only)" })
                                        isCurrent: rrow.current === "auto"
                                    }
                                    Repeater {
                                        model: rrow.ready
                                        delegate: OptRow {
                                            required property var modelData
                                            role: rrow.role
                                            opt: modelData
                                            isCurrent: rrow.current === modelData.spec
                                            isRec: rrow.info.recommended === modelData.spec
                                        }
                                    }
                                    Text {
                                        visible: rrow.needs.length > 0
                                        Layout.topMargin: 6
                                        text: rrow.ready.length > 0 ? "More options (one click to set up)" : "Nothing can do this job yet. Set one of these up:"
                                        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; font.weight: Font.DemiBold
                                    }
                                    Repeater {
                                        model: rrow.needs
                                        delegate: OptRow {
                                            required property var modelData
                                            role: rrow.role
                                            opt: modelData
                                            isRec: rrow.info.recommended === modelData.spec
                                        }
                                    }
                                    Text {
                                        visible: !rrow.searching && rrow.ready.length === 0 && rrow.needs.length === 0
                                        text: "Nothing connected can do this job. Search above, or connect a provider in the Providers tab."
                                        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                                    }
                                }
                            }
                        }
                    }
                    SectionTitle {
                        visible: (hub.routeOpts.setup || []).length > 0
                        Layout.topMargin: 12
                        title: "Get more models"
                        note: "One click each; come back here to pick them"
                    }
                    Item { implicitHeight: 4; visible: (hub.routeOpts.setup || []).length > 0 }
                    // More models: one click each (cloud switched off, CLIs signed out, no local engine)
                    Repeater {
                        model: hub.routeOpts.setup || []
                        delegate: Rectangle {
                            id: srow
                            required property var modelData
                            Layout.fillWidth: true
                            implicitHeight: 44
                            radius: Theme.radius
                            color: Theme.alpha(Theme.c.yellow, 0.07)
                            border.width: 1
                            border.color: Theme.alpha(Theme.c.yellow, 0.25)
                            RowLayout {
                                anchors.fill: parent
                                anchors.leftMargin: 12
                                anchors.rightMargin: 8
                                spacing: 10
                                Rectangle { width: 7; height: 7; radius: width / 2; color: Theme.c.yellow; Layout.alignment: Qt.AlignVCenter }
                                ColumnLayout {
                                    Layout.fillWidth: true
                                    spacing: 0
                                    Text { Layout.fillWidth: true; elide: Text.ElideRight; text: srow.modelData.title; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textMd; font.weight: Font.Medium }
                                    Text { Layout.fillWidth: true; elide: Text.ElideRight; text: srow.modelData.note; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm }
                                }
                                ObButton {
                                    visible: !!srow.modelData.fix
                                    Layout.alignment: Qt.AlignVCenter
                                    implicitHeight: 26
                                    kind: "secondary"
                                    text: srow.modelData.fix ? srow.modelData.fix.label : ""
                                    onClicked: hub.runFix(srow.modelData.fix, srow.modelData.title)
                                }
                            }
                        }
                    }

                }
            }

            // ---------- Voice: everything the OpenWhispr app offers, in the Hub ----------
            Flickable {
                id: voiceView
                Layout.fillWidth: true
                Layout.fillHeight: true
                visible: hub.activeTab === "voice"
                clip: true
                contentHeight: voiceCol.implicitHeight + 8
                boundsBehavior: Flickable.StopAtBounds
                readonly property var ow: hub.voiceInfo.openwhispr || ({})
                readonly property var ob: hub.voiceInfo.obuntu || null
                // What Alt+Space really runs (obuntu-dictate backend): voice | openwhispr | builtin
                readonly property string engine: hub.voiceInfo.engine || ow.dictation_engine || (ow.installed && ow.is_dictation_engine ? "openwhispr" : "voice")
                readonly property bool sOk: !!hub.vAvail.settings
                ColumnLayout {
                    id: voiceCol
                    width: parent.width - 4
                    x: 2
                    spacing: 4

                    // --- Engine & models ---
                    SectionTitle { title: "Speech engine & models"; note: "Which engine " + hub.vs(["hotkey"], "Alt+Space") + " uses, and the models it runs on this computer" }
                    RowLayout {
                        Layout.fillWidth: true
                        spacing: 6
                        Text { text: "Engine"; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; Layout.preferredWidth: 110 }
                        Chip { text: "Obuntu Voice"; on: voiceView.engine === "voice"; onClicked: if (!on) hub.voiceCmd(["obuntu-dictate", "backend", "voice"], "Switching to Obuntu Voice…") }
                        Chip { visible: !!voiceView.ow.installed; text: "OpenWhispr app"; on: voiceView.engine === "openwhispr"; onClicked: if (!on) hub.voiceCmd(["obuntu-dictate", "backend", "openwhispr"], "Switching to OpenWhispr…") }
                        Chip { visible: voiceView.engine === "builtin"; text: "Classic Whisper"; on: true }
                        Item { Layout.fillWidth: true }
                    }
                    Text {
                        visible: !voiceView.ob
                        text: "Voice models aren't available yet (obuntu-voice-models is missing)."
                        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                    }
                    Repeater {
                        model: voiceView.ob ? ["dictation", "cleanup", "assistant"] : []
                        delegate: Rectangle {
                            id: vrow
                            required property var modelData
                            readonly property var r: ((voiceView.ob || {}).roles || {})[modelData] || ({})
                            readonly property var dl: ((voiceView.ob || {}).downloading || {})[r.recommended || ""]
                            Layout.fillWidth: true
                            implicitHeight: 42
                            radius: Theme.radius
                            color: vMa.containsMouse ? Theme.c.surface : "transparent"
                            MouseArea { id: vMa; anchors.fill: parent; hoverEnabled: true; acceptedButtons: Qt.NoButton }
                            RowLayout {
                                anchors.fill: parent
                                anchors.leftMargin: 10; anchors.rightMargin: 6
                                spacing: 10
                                Rectangle { width: 7; height: 7; radius: width / 2; color: vrow.r.installed ? Theme.c.green : Theme.c.border }
                                ColumnLayout {
                                    Layout.fillWidth: true
                                    spacing: 0
                                    Text { text: hub.jobShort[vrow.modelData] + (vrow.modelData === "dictation" ? " model" : " model (optional)"); color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textMd; font.weight: Font.Medium }
                                    Text {
                                        Layout.fillWidth: true; elide: Text.ElideRight
                                        text: (vrow.r.id ? (vrow.r.name || vrow.r.id) + (vrow.r.accel ? " · runs on " + vrow.r.accel : "") : "None chosen")
                                              + (vrow.r.recommended && vrow.r.recommended !== vrow.r.id ? " · recommended: " + vrow.r.recommended : "")
                                              + (vrow.dl !== undefined ? " · downloading " + vrow.dl + "%" : "")
                                        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                                    }
                                }
                                ObButton {
                                    implicitHeight: 26; kind: "ghost"; text: "Change"
                                    onClicked: { hub.searchKind = "voice"; modelSearch.text = vrow.modelData; hub.activeTab = "search"; }
                                }
                            }
                        }
                    }
                    RowLayout {
                        visible: !!voiceView.ob
                        Layout.fillWidth: true
                        spacing: 8
                        ObButton { kind: "secondary"; icon: "󰇚"; text: "Set up recommended"; onClicked: hub.runArgvInTerm("Set up voice models", ["obuntu-voice-models", "setup"]) }
                        ObButton { kind: "ghost"; text: "All voice models"; onClicked: { hub.searchKind = "voice"; modelSearch.text = ""; hub.activeTab = "search"; } }
                        Item { Layout.fillWidth: true }
                        ObButton { kind: "ghost"; icon: "󰍬"; text: "Voice panel"; onClicked: hub.runArgvInTerm("Voice", ["obuntu-voice-models"]) }
                    }

                    // --- Dictation: hotkey, mode, microphone, language ---
                    SectionTitle { Layout.topMargin: 12; title: "Dictation"; note: "How you start talking and what Obuntu listens with" }
                    Text {
                        visible: !voiceView.sOk
                        Layout.fillWidth: true; wrapMode: Text.WordWrap
                        text: "These settings aren't available yet: this version of Obuntu Voice has no settings command."
                        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                    }
                    RowLayout {
                        visible: voiceView.sOk
                        Layout.fillWidth: true
                        spacing: 6
                        Text { text: "Shortcut"; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; Layout.preferredWidth: 110 }
                        Tag { visible: !hub.vEditHotkey; text: hub.vs(["hotkey", "shortcut"], "Alt+Space"); tone: Theme.c.fg }
                        ObField {
                            id: hotkeyField
                            visible: hub.vEditHotkey
                            Layout.preferredWidth: 200
                            implicitHeight: 30
                            placeholder: "e.g. Alt+Space, Super+D"
                            Connections {
                                target: hotkeyField.input
                                function onAccepted() { const t = hotkeyField.text.trim(); hub.vEditHotkey = false; if (t) hub.vset(["hotkey", "shortcut"], t, "Changing the shortcut…"); }
                            }
                        }
                        ObButton {
                            // Only when obuntu-voice can change the key itself; otherwise it lives in Keybindings
                            visible: hub.vsObj().hotkey !== undefined || hub.vsObj().shortcut !== undefined
                            implicitHeight: 26; kind: "ghost"; text: hub.vEditHotkey ? "Cancel" : "Change"
                            onClicked: {
                                hub.vEditHotkey = !hub.vEditHotkey;
                                if (hub.vEditHotkey) { hotkeyField.text = hub.vs(["hotkey", "shortcut"], "Alt+Space"); hotkeyField.input.forceActiveFocus(); hotkeyField.input.selectAll(); }
                            }
                        }
                        Item { Layout.fillWidth: true }
                    }
                    RowLayout {
                        visible: voiceView.sOk
                        Layout.fillWidth: true
                        spacing: 6
                        Text { text: "Mode"; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; Layout.preferredWidth: 110 }
                        Repeater {
                            model: hub.vopts(["mode", "hotkey_mode"], [{ id: "toggle", label: "Press to start, press to stop" }, { id: "push-to-talk", label: "Hold to talk" }])
                            delegate: Chip {
                                required property var modelData
                                text: modelData.label
                                on: String(hub.vs(["mode", "hotkey_mode"], "toggle")) === modelData.id
                                onClicked: if (!on) hub.vset(["mode", "hotkey_mode"], modelData.id)
                            }
                        }
                        Item { Layout.fillWidth: true }
                    }
                    RowLayout {
                        visible: voiceView.sOk
                        Layout.fillWidth: true
                        spacing: 6
                        Text { text: "Microphone"; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; Layout.preferredWidth: 110; Layout.alignment: Qt.AlignTop; Layout.topMargin: 5 }
                        Flow {
                            Layout.fillWidth: true
                            spacing: 6
                            Chip {
                                text: "System default"
                                on: ["", "default"].indexOf(String(hub.vs(["mic", "microphone", "input_device"], "default"))) >= 0
                                onClicked: if (!on) hub.vset(["mic", "microphone", "input_device"], "default")
                            }
                            Repeater {
                                model: hub.vMics.filter(m => String(m.id || m.name) !== "default")
                                delegate: Chip {
                                    required property var modelData
                                    text: String(modelData.label || modelData.description || modelData.name || modelData.id).slice(0, 40)
                                    on: String(hub.vs(["mic", "microphone", "input_device"], "")) === String(modelData.id || modelData.name)
                                    onClicked: if (!on) hub.vset(["mic", "microphone", "input_device"], modelData.id || modelData.name)
                                }
                            }
                            Text {
                                visible: !hub.vAvail.mics
                                text: "Microphone list isn't available yet."
                                color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                                height: 26; verticalAlignment: Text.AlignVCenter
                            }
                        }
                    }
                    RowLayout {
                        visible: voiceView.sOk
                        Layout.fillWidth: true
                        spacing: 8
                        Item { Layout.preferredWidth: 110 }
                        ObButton { implicitHeight: 26; kind: "secondary"; text: vMicTestProc.running ? "Listening…" : "Test microphone"; enabled_: !vMicTestProc.running; onClicked: hub.micTest() }
                        // Level meter
                        Rectangle {
                            Layout.preferredWidth: 160
                            height: 6; radius: 3
                            color: Theme.alpha(Theme.c.fg, 0.08)
                            visible: hub.vMicLevel >= 0
                            Accessible.role: Accessible.ProgressBar
                            Accessible.name: "Microphone level " + Math.round(hub.vMicLevel * 100) + "%"
                            Rectangle {
                                width: parent.width * Math.max(0, hub.vMicLevel); height: parent.height; radius: 3
                                color: hub.vMicLevel > 0.9 ? Theme.c.yellow : Theme.c.fg
                                Behavior on width { NumberAnimation { duration: Theme.fast } }
                            }
                        }
                        Text { Layout.fillWidth: true; elide: Text.ElideRight; text: hub.vMicMsg; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm }
                    }
                    RowLayout {
                        visible: voiceView.sOk
                        Layout.fillWidth: true
                        spacing: 6
                        Text { text: "Language"; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; Layout.preferredWidth: 110 }
                        Repeater {
                            model: hub.vopts(["language", "languages"], [{ id: "auto", label: "Detect" }, { id: "en", label: "English" }, { id: "de", label: "Deutsch" },
                                     { id: "fr", label: "Français" }, { id: "es", label: "Español" }, { id: "it", label: "Italiano" }, { id: "nl", label: "Nederlands" }, { id: "pt", label: "Português" }])
                            delegate: Chip {
                                required property var modelData
                                text: modelData.label
                                on: String(hub.vs(["language", "dictation_language"], "auto")).split("-")[0] === modelData.id
                                onClicked: if (!on) hub.vset(["language", "dictation_language"], modelData.id)
                            }
                        }
                        Item { Layout.fillWidth: true }
                    }

                    // --- Cleanup & assistant ---
                    SectionTitle { Layout.topMargin: 12; title: "Cleanup & assistant"; note: "Optional local AI that tidies your words or acts on requests" }
                    RowLayout {
                        visible: voiceView.sOk
                        Layout.fillWidth: true
                        spacing: 10
                        ObToggle {
                            Accessible.name: "Clean up dictation"
                            checked: !!hub.vs(["cleanup", "cleanup_enabled"], true)
                            onToggled: hub.vset(["cleanup", "cleanup_enabled"], checked ? "off" : "on", checked ? "Turning cleanup off…" : "Turning cleanup on…")
                        }
                        ColumnLayout {
                            Layout.fillWidth: true
                            spacing: 0
                            Text { text: "Clean up dictation"; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textMd }
                            Text { Layout.fillWidth: true; elide: Text.ElideRight; text: "Removes ums and false starts, fixes punctuation. Your words, not new ones."; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm }
                        }
                    }
                    RowLayout {
                        visible: voiceView.sOk && !!hub.vs(["cleanup", "cleanup_enabled"], true)
                        Layout.fillWidth: true
                        Layout.leftMargin: 46
                        spacing: 6
                        Text { text: "Style"; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm }
                        Repeater {
                            model: hub.vopts(["cleanup_preset", "preset", "cleanup_presets"], [{ id: "light", label: "Light" }, { id: "standard", label: "Standard" }, { id: "formal", label: "Formal" }])
                            delegate: Chip {
                                required property var modelData
                                text: modelData.label
                                on: String(hub.vs(["cleanup_preset", "preset"], "standard")) === modelData.id
                                onClicked: if (!on) hub.vset(["cleanup_preset", "preset"], modelData.id)
                            }
                        }
                        Item { Layout.fillWidth: true }
                    }
                    RowLayout {
                        visible: voiceView.sOk
                        Layout.fillWidth: true
                        spacing: 10
                        ObToggle {
                            Accessible.name: "Command mode"
                            checked: !!hub.vs(["assistant", "command_mode", "assistant_enabled"], true)
                            onToggled: hub.vset(["assistant", "command_mode", "assistant_enabled"], checked ? "off" : "on")
                        }
                        ColumnLayout {
                            Layout.fillWidth: true
                            spacing: 0
                            Text { text: "Command mode"; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textMd }
                            Text { Layout.fillWidth: true; elide: Text.ElideRight; text: "“Open Firefox”, “turn on dark mode”: requests are done instead of typed. Say “type …” to force typing."; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm }
                        }
                    }
                    RowLayout {
                        visible: voiceView.sOk
                        Layout.fillWidth: true
                        spacing: 10
                        ObToggle {
                            Accessible.name: "Always listening for the wake word"
                            checked: !!hub.vs(["always_on"], false)
                            onToggled: hub.voiceCmd(["obuntu-voice", "always-on", checked ? "off" : "on"], checked ? "Turning hands-free off…" : "Turning hands-free on…")
                        }
                        ColumnLayout {
                            Layout.fillWidth: true
                            spacing: 0
                            Text { text: "Hands-free (wake word)"; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textMd }
                            Text {
                                Layout.fillWidth: true; elide: Text.ElideRight
                                text: "Say “Hey " + [].concat(hub.vs(["wake_words", "wake_word"], ["Obuntu"]))[0] + "” and your request. Listens on this computer only."
                                color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                            }
                        }
                    }

                    // --- Talking with it: finishing your sentence, talking over it, media, its own voice (all optional) ---
                    SectionTitle { Layout.topMargin: 12; title: "Talking with it"; note: "Optional extras for the voice assistant. Everything runs on this computer" }
                    RowLayout {
                        visible: voiceView.sOk
                        Layout.fillWidth: true
                        spacing: 10
                        ObToggle {
                            Accessible.name: "Know when I have finished speaking"
                            checked: String(hub.vs(["turn_detection"], "auto")) !== "off"
                            onToggled: hub.vset(["turn_detection"], checked ? "off" : "auto", checked ? "Using a fixed pause…" : "Waiting for the end of your sentence…")
                        }
                        ColumnLayout {
                            Layout.fillWidth: true
                            spacing: 0
                            Text { text: "Know when I have finished speaking"; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textMd }
                            Text { Layout.fillWidth: true; wrapMode: Text.WordWrap; text: "Waits through a pause in the middle of a sentence and answers quickly when you are really done. Needs a small download (11 MB); without it a fixed pause is used."; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm }
                        }
                        ObButton { implicitHeight: 26; kind: "ghost"; text: "Get it"; onClicked: hub.voiceCmd(["obuntu-model-fetch", "turn"], "Downloading the end-of-sentence models…") }
                    }
                    RowLayout {
                        visible: voiceView.sOk
                        Layout.fillWidth: true
                        spacing: 10
                        ObToggle {
                            Accessible.name: "Talk over the assistant"
                            checked: !!hub.vs(["talk_over"], false)
                            onToggled: hub.voiceCmd(["obuntu-voice-duplex", checked ? "off" : "on"], checked ? "Turning talk-over off…" : "Turning talk-over on…")
                        }
                        ColumnLayout {
                            Layout.fillWidth: true
                            spacing: 0
                            Text { text: "Talk over the assistant"; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textMd }
                            Text { Layout.fillWidth: true; wrapMode: Text.WordWrap; text: "Cancels the computer's own sound from the microphone, so you can interrupt a spoken reply. Adds one extra microphone; your own microphone and its level are left alone."; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm }
                        }
                    }
                    RowLayout {
                        visible: voiceView.sOk
                        Layout.fillWidth: true
                        spacing: 10
                        ObToggle {
                            Accessible.name: "Turn other sound down while I talk"
                            checked: !!hub.vs(["duck_media"], false)
                            onToggled: hub.vset(["duck_media"], checked ? "off" : "on", checked ? "Leaving other sound alone…" : "Turning other sound down while listening…")
                        }
                        ColumnLayout {
                            Layout.fillWidth: true
                            spacing: 0
                            Text { text: "Turn other sound down while I talk"; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textMd }
                            Text { Layout.fillWidth: true; wrapMode: Text.WordWrap; text: "Music and videos go quieter while Obuntu listens or speaks, then come back exactly as they were."; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm }
                        }
                    }
                    RowLayout {
                        visible: voiceView.sOk
                        Layout.fillWidth: true
                        spacing: 10
                        ObToggle {
                            Accessible.name: "Speak the replies"
                            checked: !!hub.vs(["speak_replies"], false)
                            onToggled: hub.vset(["speak_replies"], checked ? "off" : "on", checked ? "Replies stay on screen only…" : "Replies will be spoken…")
                        }
                        ColumnLayout {
                            Layout.fillWidth: true
                            spacing: 0
                            Text { text: "Speak the replies"; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textMd }
                            Text { Layout.fillWidth: true; wrapMode: Text.WordWrap; text: "Answers are read aloud with a voice made on this computer, starting while the answer is still being written. Needs the voice (132 MB). Experimental: slow on a busy processor."; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm }
                        }
                        ObButton { implicitHeight: 26; kind: "ghost"; text: "Get the voice"; onClicked: hub.voiceCmd(["obuntu-voice-models", "download", "kokoro-v1.0-int8"], "Downloading the voice…") }
                    }
                    Flow {
                        visible: voiceView.sOk && !!hub.vs(["speak_replies"], false)
                        Layout.fillWidth: true
                        spacing: 6
                        Repeater {
                            model: [["af_heart", "Heart"], ["af_bella", "Bella"], ["af_nicole", "Nicole"], ["bf_emma", "Emma (UK)"], ["bf_alice", "Alice (UK)"],
                                    ["am_michael", "Michael"], ["am_adam", "Adam"], ["bm_george", "George (UK)"], ["bm_daniel", "Daniel (UK)"]]
                            delegate: Chip {
                                required property var modelData
                                text: modelData[1]
                                on: String(hub.vs(["speak_voice"], "") || "af_heart") === modelData[0]
                                onClicked: if (!on) hub.vset(["speak_voice"], modelData[0], "Voice: " + modelData[1])
                            }
                        }
                    }

                    // --- Voices (voice profiles): who is speaking, answered their way ---
                    SectionTitle { Layout.topMargin: 12; title: "Voices"; note: "Several people: Obuntu learns each voice, knows who is speaking and answers them their way" }
                    RowLayout {
                        visible: voiceView.sOk
                        Layout.fillWidth: true
                        spacing: 10
                        ObToggle {
                            label: "Recognise who is speaking"
                            checked: hub.vs(["speaker_id"], true) !== false
                            onToggled: hub.vset(["speaker_id"], checked ? "off" : "on", checked ? "Turning voice recognition off…" : "Turning voice recognition on…")
                        }
                        ColumnLayout {
                            Layout.fillWidth: true
                            spacing: 0
                            Text { text: "Recognise who is speaking"; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textMd }
                            Text {
                                Layout.fillWidth: true; wrapMode: Text.WordWrap
                                text: "Uses the voices you add below. People it doesn't know are treated as guests: sending, buying, posting, deleting and Pilot tasks need the owner's OK."
                                color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                            }
                        }
                    }
                    RowLayout {
                        Layout.fillWidth: true
                        spacing: 8
                        ObButton {
                            kind: "secondary"; icon: "󰀄"; text: "Manage voices"
                            description: "Add a voice, record it, and choose what each person may do"
                            onClicked: {
                                hub.stepAside();
                                Quickshell.execDetached(["qs", "-p", "/usr/share/obuntu/quickshell/shell.qml", "ipc", "call", "voiceprofiles", "open"]);
                            }
                        }
                        Item { Layout.fillWidth: true }
                    }

                    // --- Custom dictionary ---
                    SectionTitle { Layout.topMargin: 12; title: "Custom dictionary"; note: "Names and words Obuntu should always spell your way" }
                    Text {
                        visible: !hub.vAvail.dict
                        text: "The dictionary isn't available yet in this version of Obuntu Voice."
                        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                    }
                    RowLayout {
                        visible: !!hub.vAvail.dict
                        Layout.fillWidth: true
                        spacing: 6
                        ObField {
                            id: dictField
                            Layout.preferredWidth: 260
                            implicitHeight: 30
                            icon: "󰌌"
                            placeholder: "Add a word, then press Enter"
                            Connections {
                                target: dictField.input
                                function onAccepted() { const w = dictField.text.trim(); if (w) { hub.voiceCmd(["obuntu-voice", "dictionary", "add", w], "Adding " + w + "…"); dictField.text = ""; } }
                            }
                        }
                        ObButton {
                            implicitHeight: 28; kind: "secondary"; text: "Add"
                            onClicked: { const w = dictField.text.trim(); if (w) { hub.voiceCmd(["obuntu-voice", "dictionary", "add", w], "Adding " + w + "…"); dictField.text = ""; } }
                        }
                        Item { Layout.fillWidth: true }
                    }
                    Flow {
                        visible: !!hub.vAvail.dict
                        Layout.fillWidth: true
                        spacing: 6
                        Repeater {
                            model: hub.vDict
                            delegate: Chip {
                                required property var modelData
                                text: modelData + "  ✕"
                                radio: false
                                Accessible.name: "Remove " + modelData
                                onClicked: hub.voiceCmd(["obuntu-voice", "dictionary", "remove", modelData], "Removing " + modelData + "…")
                            }
                        }
                        Text {
                            visible: hub.vDict.length === 0
                            text: "No words yet."
                            color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                        }
                    }

                    // --- History ---
                    SectionTitle { Layout.topMargin: 12; title: "History"; note: "What you dictated, kept only on this computer" }
                    Text {
                        visible: !hub.vAvail.history
                        text: "History isn't available yet in this version of Obuntu Voice."
                        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                    }
                    RowLayout {
                        visible: !!hub.vAvail.history || hub.vHistQuery !== ""
                        Layout.fillWidth: true
                        spacing: 6
                        ObField {
                            Layout.fillWidth: true
                            implicitHeight: 30
                            icon: "󰍉"
                            placeholder: "Search history"
                            onTextChanged: { hub.vHistQuery = text; vHistDebounce.restart(); }
                        }
                    }
                    RowLayout {
                        visible: voiceView.sOk
                        Layout.fillWidth: true
                        spacing: 6
                        Text { text: "Keep history"; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; Layout.preferredWidth: 110 }
                        Repeater {
                            model: hub.vopts(["history_days", "retention_days", "history_retention_days", "retention"], [{ id: "0", label: "Don't keep" }, { id: "7", label: "7 days" },
                                     { id: "30", label: "30 days" }, { id: "90", label: "90 days" }, { id: "-1", label: "Forever" }])
                            delegate: Chip {
                                required property var modelData
                                text: modelData.label
                                on: String(hub.vs(["history_days", "retention_days", "history_retention_days", "retention"], "30")) === modelData.id
                                onClicked: if (!on) hub.vset(["history_days", "retention_days", "history_retention_days", "retention"], modelData.id)
                            }
                        }
                        Item { Layout.fillWidth: true }
                    }
                    Repeater {
                        model: hub.vHistory.slice(0, 100)
                        delegate: Rectangle {
                            id: hrow
                            required property var modelData
                            readonly property string txt: hub.histText(modelData)
                            readonly property string hid: String(modelData.id !== undefined ? modelData.id : "")
                            Layout.fillWidth: true
                            implicitHeight: hcol.implicitHeight + 12
                            radius: Theme.radius - 2
                            color: hMa.containsMouse ? Theme.c.surface : "transparent"
                            MouseArea { id: hMa; anchors.fill: parent; hoverEnabled: true; acceptedButtons: Qt.NoButton }
                            RowLayout {
                                anchors.fill: parent
                                anchors.leftMargin: 10; anchors.rightMargin: 6
                                spacing: 8
                                ColumnLayout {
                                    id: hcol
                                    Layout.fillWidth: true
                                    spacing: 1
                                    Text { Layout.fillWidth: true; wrapMode: Text.WordWrap; maximumLineCount: 3; elide: Text.ElideRight; text: hrow.txt; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textSm }
                                    Text {
                                        Layout.fillWidth: true; elide: Text.ElideRight
                                        text: [hub.histTime(hrow.modelData), hrow.modelData.app || "", hrow.modelData.kind || hrow.modelData.route || "",
                                               hrow.modelData.raw && hrow.modelData.raw !== hrow.txt ? "cleaned up" : ""].filter(x => x).join(" · ")
                                        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs
                                    }
                                }
                                ObButton { implicitHeight: 24; kind: "ghost"; text: "Copy"; onClicked: { Quickshell.execDetached(["wl-copy", "--", hrow.txt]); hub.statusKind = "ok"; hub.statusToast = "Copied."; } }
                                ObButton { visible: hrow.hid !== ""; implicitHeight: 24; kind: "ghost"; text: "Clean up again"; onClicked: hub.voiceCmd(["obuntu-voice", "history", "recleanup", hrow.hid], "Cleaning up again…") }
                                ObButton { visible: hrow.hid !== ""; implicitHeight: 24; kind: "ghost"; text: "Delete"; onClicked: hub.voiceCmd(["obuntu-voice", "history", "delete", hrow.hid], "Deleting…") }
                            }
                        }
                    }
                    Text {
                        visible: !!hub.vAvail.history && hub.vHistory.length === 0
                        text: hub.vHistQuery.trim() ? "Nothing in your history matches." : "Nothing dictated yet."
                        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                    }

                    // --- OpenWhispr app ---
                    SectionTitle { Layout.topMargin: 14; title: "OpenWhispr app"; note: "Optional desktop dictation app; Obuntu detects its setup and models" }
                    Rectangle {
                        Layout.fillWidth: true
                        implicitHeight: owRow.implicitHeight + 16
                        radius: Theme.radius
                        color: Theme.c.surface
                        RowLayout {
                            id: owRow
                            anchors.left: parent.left; anchors.right: parent.right; anchors.verticalCenter: parent.verticalCenter
                            anchors.leftMargin: 12; anchors.rightMargin: 10
                            spacing: 10
                            ProvBadge { pid: "openwhispr" }
                            ColumnLayout {
                                Layout.fillWidth: true
                                spacing: 3
                                Flow {
                                    Layout.fillWidth: true
                                    spacing: 6
                                    Tag { text: voiceView.ow.installed ? "Installed" : "Not installed"; tone: voiceView.ow.installed ? Theme.c.green : Theme.c.muted }
                                    Tag { visible: !!voiceView.ow.installed; text: voiceView.ow.running ? "Running" : "Not running"; tone: voiceView.ow.running ? Theme.c.green : Theme.c.muted }
                                    Tag { visible: !!voiceView.ow.installed; text: voiceView.ow.set_up ? "Setup finished" : "Setup not finished"; tone: voiceView.ow.set_up ? Theme.c.green : Theme.c.yellow }
                                    Tag { visible: !!voiceView.ow.installed; text: voiceView.ow.is_dictation_engine ? "Dictation engine" : "Not the dictation engine"; tone: voiceView.ow.is_dictation_engine ? Theme.c.green : Theme.c.muted }
                                }
                                Text {
                                    Layout.fillWidth: true; elide: Text.ElideRight
                                    text: !voiceView.ow.installed ? "Not installed. Obuntu Voice (above) works without it."
                                        : !voiceView.ow.set_up ? "Finish OpenWhispr's first-run setup (pick a speech model, allow the microphone) or its dictation does nothing."
                                        : ((voiceView.ow.models || []).filter(m => m.downloaded).length + " model(s) downloaded"
                                           + (voiceView.ow.transcription ? " · speech engine: " + voiceView.ow.transcription : "")
                                           + (voiceView.ow.language ? " · " + voiceView.ow.language : ""))
                                    color: voiceView.ow.installed && !voiceView.ow.set_up ? Theme.yellowText : Theme.c.muted
                                    font.family: Theme.font; font.pixelSize: Theme.textSm
                                }
                            }
                            ObButton {
                                visible: !voiceView.ow.installed
                                implicitHeight: 28; kind: "secondary"; text: "Install"
                                onClicked: hub.runArgvInTerm("Install OpenWhispr", ["pkexec", "/usr/local/bin/obuntu-install-item", "openwhispr", "--inline"])
                            }
                            ObButton {
                                visible: !!voiceView.ow.installed
                                implicitHeight: 28; kind: voiceView.ow.set_up ? "ghost" : "primary"
                                text: voiceView.ow.set_up ? "Open" : "Open OpenWhispr setup"
                                onClicked: hub.runArgvInTerm("OpenWhispr", ["/opt/OpenWhispr/open-whispr"])
                            }
                            ObButton {
                                visible: !!voiceView.ow.installed && !voiceView.ow.is_dictation_engine
                                implicitHeight: 28; kind: "secondary"; text: "Use as dictation engine"
                                onClicked: hub.voiceCmd(["obuntu-dictate", "backend", "openwhispr"], "Switching dictation to OpenWhispr…")
                            }
                        }
                    }
                    Repeater {
                        model: voiceView.ow.models || []
                        delegate: RowLayout {
                            required property var modelData
                            Layout.fillWidth: true
                            Layout.leftMargin: 48
                            Layout.rightMargin: 10
                            spacing: 8
                            Rectangle { width: 6; height: 6; radius: 3; color: modelData.in_use.length ? Theme.c.green : (modelData.downloaded ? Theme.c.fg : Theme.c.border) }
                            Text { text: modelData.name; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textSm; Layout.maximumWidth: 240; elide: Text.ElideRight }
                            Tag { text: hub.jobShort[modelData.role] || modelData.role; tone: Theme.c.muted }
                            Tag { visible: modelData.size_gb > 0; text: modelData.size_gb + " GB"; tone: Theme.c.muted }
                            Text {
                                Layout.fillWidth: true; elide: Text.ElideRight
                                text: [modelData.runtime, modelData.in_use.length ? "in use" : (modelData.downloaded ? "downloaded" : "not downloaded")].join(" · ")
                                color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                            }
                        }
                    }
                }
            }

            // ---------- Threads ----------
            AiThreads {
                id: threadsView
                hub: hub
                Layout.fillWidth: true
                Layout.fillHeight: true
                visible: hub.activeTab === "threads"
            }

            // ---------- Usage & tools ----------
            Flickable {
                Layout.fillWidth: true
                Layout.fillHeight: true
                visible: hub.activeTab === "usage"
                clip: true
                contentHeight: usageCol.implicitHeight + 8
                boundsBehavior: Flickable.StopAtBounds
            ColumnLayout {
                id: usageCol
                width: parent.width - 4
                x: 2
                spacing: 12

                // Every paid AI on this machine: subscriptions (one row per account) and API keys.
                // Local engines run on this machine with no quota, so they're not listed here.
                // Thin monochrome bars, coloured only when low. Signed-out rows get a Sign in button.
                SectionTitle {
                    visible: limitsRep.count > 0
                    Layout.topMargin: 0
                    title: "Limits"
                    note: "What's left on each subscription, live. est. = estimated"
                        + (hub.usageAt > 0 ? " · updated " + Math.max(0, Math.round((hub.nowMs - hub.usageAt) / 1000)) + " s ago" : "")
                }
                Repeater {
                    id: limitsRep
                    model: (hub.limits.providers || []).filter(p => p.paid !== false && p.kind !== "local" && !p.unlimited
                                                                  && (p.installed || p.api_key || p.obuntu || (p.windows || []).length))
                    delegate: ColumnLayout {
                        id: lim
                        required property var modelData
                        readonly property var acct: modelData.account || null
                        readonly property bool signedOut: modelData.signed_in === false
                        readonly property bool canSignIn: !!(modelData.signin_tool || (acct && !acct.default))
                        Layout.fillWidth: true
                        spacing: 4
                        RowLayout {
                            Layout.fillWidth: true
                            spacing: 6
                            Text {
                                visible: hub.usageRenaming === "" || !lim.acct || hub.usageRenaming !== lim.acct.id
                                Layout.fillWidth: true
                                elide: Text.ElideRight
                                text: lim.modelData.short
                                      + (lim.signedOut ? "" : lim.modelData.plan_label && lim.modelData.short.indexOf(lim.modelData.plan_label) < 0
                                         ? "  ·  " + lim.modelData.plan_label
                                         : (!lim.modelData.plan_label && lim.modelData.plan ? "  ·  " + lim.modelData.plan : ""))
                                      + (lim.modelData.rate_limited ? "  ·  rate-limited" : "")
                                      + (lim.modelData.api_key ? "  ·  API key" : "")
                                color: lim.modelData.rate_limited ? Theme.redText : (lim.signedOut ? Theme.c.muted : Theme.c.fg)
                                font.family: Theme.font; font.pixelSize: Theme.textSm; font.weight: Font.DemiBold
                            }
                            ObField {
                                id: renameField
                                visible: !!lim.acct && hub.usageRenaming === lim.acct.id
                                Layout.fillWidth: true
                                implicitHeight: 26
                                fontSize: Theme.textSm
                                placeholder: "Account name (e.g. Work, Personal)"
                                onVisibleChanged: if (visible) { text = lim.acct.label === "Default" ? "" : (lim.acct.label || ""); input.forceActiveFocus(); }
                                Keys.onEscapePressed: hub.usageRenaming = ""
                                Connections {
                                    target: renameField.input
                                    function onAccepted() { hub.usageAccount(["rename", lim.acct.id, renameField.text]); hub.usageRenaming = ""; }
                                }
                            }
                            ObButton {
                                visible: lim.signedOut && lim.canSignIn
                                kind: "primary"; text: hub.usageSigninPid === lim.modelData.id ? "Signing in…" : "Sign in"
                                implicitHeight: 24
                                accessibleName: "Sign in to " + lim.modelData.short
                                onClicked: hub.usageSignIn(lim.modelData, false)
                            }
                            ObButton {
                                visible: !!lim.acct && lim.acct.default && !lim.signedOut
                                kind: "ghost"; icon: "+"; text: "Add account"
                                implicitHeight: 24
                                accessibleName: "Add another " + lim.modelData.short + " account"
                                description: "Signs in to another subscription in its own profile"
                                onClicked: hub.usageSignIn(lim.modelData, true)
                            }
                            ObButton {
                                visible: !!lim.acct && (!lim.signedOut || !lim.acct.default) && hub.usageRenaming !== lim.acct.id
                                kind: "ghost"; text: "Rename"
                                implicitHeight: 24
                                accessibleName: "Rename " + lim.modelData.short
                                onClicked: hub.usageRenaming = lim.acct.id
                            }
                            ObButton {
                                visible: !!lim.acct && hub.usageRenaming === lim.acct.id
                                kind: "ghost"; text: "Save"
                                implicitHeight: 24
                                onClicked: { hub.usageAccount(["rename", lim.acct.id, renameField.text]); hub.usageRenaming = ""; }
                            }
                            ObButton {
                                visible: !!lim.acct && !lim.acct.default
                                kind: hub.usageRemoving === (lim.acct ? lim.acct.id : "") ? "danger" : "ghost"
                                text: hub.usageRemoving === (lim.acct ? lim.acct.id : "") ? "Remove? Click again" : "Remove"
                                implicitHeight: 24
                                accessibleName: "Remove " + lim.modelData.short
                                description: "Deletes only Obuntu's profile for this account (its sign-in and history)"
                                onClicked: {
                                    if (hub.usageRemoving === lim.acct.id) {
                                        hub.usageRemoving = "";
                                        hub.usageAccount(["remove", lim.acct.id, "--yes"]);
                                    } else {
                                        hub.usageRemoving = lim.acct.id;
                                        usageRemoveReset.restart();
                                    }
                                }
                            }
                        }
                        Text {
                            visible: lim.signedOut
                            text: "Not signed in" + (lim.canSignIn ? ": sign in to see its limits" : "")
                            color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                        }
                        Repeater {
                            model: lim.modelData.windows || []
                            delegate: RowLayout {
                                id: win
                                required property var modelData
                                readonly property real leftPct: Math.min(modelData.remaining_pct ?? 0, modelData.remaining_now_est ?? 100)
                                readonly property bool est: !modelData.exact || modelData.remaining_now_est !== undefined
                                Layout.fillWidth: true
                                spacing: 8
                                Accessible.role: Accessible.ProgressBar
                                Accessible.name: lim.modelData.short + " " + modelData.label + ": " + Math.round(leftPct) + "% left"
                                                 + (modelData.resets_in != null ? ", resets in " + hub.fmtDur(modelData.resets_in) : "")
                                Text { text: win.modelData.label; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; Layout.preferredWidth: 130; elide: Text.ElideRight }
                                Rectangle {
                                    Layout.fillWidth: true; implicitHeight: 4; radius: 2; color: Theme.c.border
                                    Rectangle {
                                        width: parent.width * Math.max(0, Math.min(1, win.leftPct / 100)); height: parent.height; radius: 2
                                        color: win.leftPct < 10 ? Theme.c.red : (win.leftPct < 25 ? Theme.c.yellow : Theme.c.fg)
                                    }
                                }
                                Text {
                                    text: Math.round(win.leftPct) + "% left" + (win.est ? " est." : "")
                                    color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textSm; Layout.preferredWidth: 80
                                }
                                Text {
                                    text: win.modelData.resets_in != null ? "resets " + hub.fmtDur(win.modelData.resets_in) : ""
                                    color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm; Layout.preferredWidth: 90
                                }
                            }
                        }
                        Text {   // token counts from the CLI's own logs (or Obuntu's), when there are any
                            readonly property var today: (lim.modelData.tokens || {}).today || {}
                            visible: !lim.signedOut && (today.total || 0) > 0
                            text: "Today: " + (today.total >= 1000 ? (today.total / 1000).toFixed(today.total >= 100000 ? 0 : 1) + "k" : today.total)
                                  + " tokens" + (today.requests ? " · " + today.requests + " requests" : "")
                            color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs
                        }
                        Repeater {   // notes: staleness, plan source, "no live quota from …"
                            model: lim.signedOut ? [] : (lim.modelData.notes || []).filter(n => !/^plan /.test(n)).slice(0, 2)
                            delegate: Text {
                                required property var modelData
                                text: modelData; color: Theme.c.muted; wrapMode: Text.Wrap
                                Layout.fillWidth: true; font.family: Theme.font; font.pixelSize: Theme.textXs
                            }
                        }
                    }
                }

                RowLayout {
                    Layout.fillWidth: true
                    Layout.fillHeight: false
                    spacing: 10
                    Repeater {
                        model: [
                            { title: "Requests today",  val: String(hub.usage.requests_24h || 0), sub: "≈ " + (hub.usage.est_tokens_24h || 0) + " tokens" },
                            { title: "Requests this week", val: String(hub.usage.requests_7d || 0), sub: "≈ " + (hub.usage.est_tokens_7d || 0) + " tokens" },
                            { title: "Computer actions today", val: String(hub.usage.computer_actions_24h || 0), sub: "Every action is logged" }
                        ]
                        delegate: Rectangle {
                            required property var modelData
                            Layout.fillWidth: true
                            implicitHeight: 76
                            radius: Theme.radius
                            color: Theme.c.surface
                            ColumnLayout {
                                anchors.fill: parent
                                anchors.margins: 12
                                spacing: 2
                                Text { text: modelData.title; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm }
                                Text { text: modelData.val; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: 22; font.weight: Font.DemiBold }
                                Text { text: modelData.sub; color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs }
                            }
                        }
                    }
                }

                SectionTitle { title: "Privacy"; note: "Stays on this computer, never uploaded" }
                RowLayout {
                    Layout.fillWidth: true
                    spacing: 10
                    ObToggle {
                        Accessible.name: "Help train Obuntu's model"
                        checked: !!hub.trainStatus.enabled
                        onToggled: hub.trainCmd([checked ? "off" : "on"])
                    }
                    ColumnLayout {
                        Layout.fillWidth: true
                        spacing: 0
                        Text { text: "Help train Obuntu's model"; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textMd }
                        Text {
                            Layout.fillWidth: true; wrapMode: Text.Wrap
                            text: "Keeps what Pilot and AI agents do on Obuntu's own panels, bar and dock: which control, and whether it worked. No screenshots, other apps, window titles or clipboard."
                            color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                        }
                        Text {
                            text: (hub.trainStatus.episodes || 0) + " sessions · " + (hub.trainStatus.steps || 0) + " steps kept"
                            color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs
                        }
                    }
                    ObButton {
                        visible: (hub.trainStatus.episodes || 0) > 0
                        kind: hub.trainDeleteArmed ? "danger" : "secondary"
                        implicitHeight: 28
                        text: hub.trainDeleteArmed ? "Delete all?" : "Delete all"
                        onClicked: {
                            if (!hub.trainDeleteArmed) { hub.trainDeleteArmed = true; trainDeleteReset.restart(); return; }
                            hub.trainDeleteArmed = false;
                            hub.trainCmd(["delete"]);
                        }
                    }
                }
                RowLayout {
                    Layout.fillWidth: true
                    spacing: 10
                    ObToggle {
                        Accessible.name: "Agent layer"
                        enabled: !hub.agentLayer.blocked_by_policy && !layerActProc.running
                        checked: !!hub.agentLayer.on
                        onToggled: { layerActProc.command = ["obuntu-agent-layer", checked ? "off" : "on"]; layerActProc.running = true; }
                    }
                    ColumnLayout {
                        Layout.fillWidth: true
                        spacing: 0
                        Text { text: "Agent layer" + (hub.agentLayer.on ? " · on" : " · off"); color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textMd }
                        Text {
                            Layout.fillWidth: true; wrapMode: Text.Wrap
                            text: hub.agentLayer.blocked_by_policy ? String(hub.agentLayer.blocked_by_policy)
                                  : "Keeps a live, private map of your windows and their buttons so Pilot and AI agents read the screen faster and more reliably. Turns on app accessibility. Off by default."
                            color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                        }
                    }
                }
                // Phone companion: off by default; Tailscale or a private network you choose; pair by QR
                ColumnLayout {
                    id: phoneBox
                    Layout.fillWidth: true
                    spacing: 6
                    RowLayout {
                        Layout.fillWidth: true
                        spacing: 10
                        ObToggle {
                            Accessible.name: "Phone companion"
                            enabled: !!hub.phoneInfo.allowed && !phoneActProc.running
                            checked: !!hub.phoneInfo.enabled
                            onToggled: { if (checked) hub.phoneEndPair(); hub.phoneCmd([checked ? "off" : "on"]); }
                        }
                        ColumnLayout {
                            Layout.fillWidth: true
                            spacing: 0
                            Text { text: "Phone companion" + (hub.phoneInfo.enabled ? " · on" : " · off"); color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textMd }
                            Text {
                                Layout.fillWidth: true; wrapMode: Text.Wrap
                                text: !hub.phoneInfo.allowed ? String(hub.phoneInfo.why_not)
                                      : "See Obuntu's notifications and answer its approval and password cards from your phone, over Tailscale or a private network you choose. Each phone is paired once by QR code and signs every request. Off by default."
                                color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                            }
                        }
                    }
                    ColumnLayout {
                        visible: !!hub.phoneInfo.enabled
                        Layout.fillWidth: true
                        spacing: 6
                        ColumnLayout {
                            id: pairCard
                            visible: !!hub.phonePair
                            Layout.fillWidth: true
                            spacing: 6
                            Rectangle {
                                Layout.alignment: Qt.AlignHCenter
                                Layout.preferredWidth: 224; Layout.preferredHeight: 224
                                radius: Theme.radiusSm
                                color: "white"   // lint-ok: a QR code is always black on white
                                Canvas {
                                    id: qrCanvas
                                    anchors.fill: parent; anchors.margins: 8
                                    property var modules: hub.phonePair ? hub.phonePair.qr : []
                                    Accessible.role: Accessible.Graphic
                                    Accessible.name: "Pairing QR code"
                                    onModulesChanged: requestPaint()
                                    onPaint: {
                                        const ctx = getContext("2d");
                                        ctx.fillStyle = "white"; ctx.fillRect(0, 0, width, height);   // lint-ok: QR colours
                                        const m = modules || [], n = m.length;
                                        if (!n) return;
                                        const sz = Math.floor(Math.min(width, height) / n), off = Math.floor((width - sz * n) / 2);
                                        ctx.fillStyle = "black";   // lint-ok: QR colours
                                        for (let y = 0; y < n; y++) for (let x = 0; x < n; x++) if (m[y][x]) ctx.fillRect(off + x * sz, off + y * sz, sz, sz);
                                    }
                                }
                            }
                            Text {
                                Layout.fillWidth: true; wrapMode: Text.Wrap; horizontalAlignment: Text.AlignHCenter
                                text: "Scan with the phone's camera. The code works once, for " + hub.phonePairLeft + " more seconds."
                                color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textSm
                            }
                            Text {
                                Layout.fillWidth: true; wrapMode: Text.Wrap; horizontalAlignment: Text.AlignHCenter
                                text: "The phone may warn about the certificate once: that is expected, it checks this computer's identity itself."
                                color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs
                            }
                            ObButton {
                                Layout.alignment: Qt.AlignHCenter
                                kind: "secondary"
                                implicitHeight: 28
                                text: "Cancel"
                                onClicked: hub.phoneEndPair()
                            }
                        }
                        Text {
                            Layout.fillWidth: true; wrapMode: Text.Wrap
                            text: (hub.phoneInfo.urls || []).length > 0
                                  ? "Listening on " + (hub.phoneInfo.urls || []).map(u => u.iface).join(", ") + " only."
                                  : "Not listening yet: connect Tailscale, or choose a private network below."
                            color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                        }
                        Repeater {
                            model: (hub.phoneInfo.interfaces || []).filter(i => i.usable)
                            delegate: RowLayout {
                                required property var modelData
                                Layout.fillWidth: true
                                spacing: 10
                                ObToggle {
                                    Accessible.name: "Listen on " + modelData.name
                                    checked: modelData.chosen || (modelData.name === hub.phoneInfo.default_interface && !(hub.phoneInfo.interfaces || []).some(i => i.chosen))
                                    onToggled: hub.phoneCmd(["interface", checked ? "remove" : "add", modelData.name])
                                }
                                Text {
                                    Layout.fillWidth: true; elide: Text.ElideRight
                                    text: modelData.name + " · " + (modelData.kind === "tailscale" ? "Tailscale" : modelData.kind === "vpn" ? "VPN" : "local network")
                                    color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textSm
                                }
                                ObButton {
                                    visible: modelData.chosen && modelData.kind !== "tailscale"
                                    kind: "secondary"
                                    implicitHeight: 24
                                    text: "Allow in firewall"
                                    description: "Obuntu's firewall blocks incoming connections; this lets your phone reach it on " + modelData.name + " (asks for your password)"
                                    onClicked: hub.phoneCmd(["firewall", "allow", modelData.name])
                                }
                            }
                        }
                        ObButton {
                            visible: !hub.phonePair
                            kind: "secondary"
                            implicitHeight: 28
                            text: "Pair a phone"
                            description: "Shows a QR code to scan with the phone's camera"
                            enabled: (hub.phoneInfo.urls || []).length > 0 && !phonePairProc.running
                            onClicked: hub.phoneStartPair()
                        }
                        Text {
                            visible: (hub.phoneInfo.devices || []).length === 0
                            Layout.fillWidth: true; wrapMode: Text.Wrap
                            text: "No phone is paired."
                            color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                        }
                        Repeater {
                            model: hub.phoneInfo.devices || []
                            delegate: RowLayout {
                                required property var modelData
                                Layout.fillWidth: true
                                spacing: 10
                                ColumnLayout {
                                    Layout.fillWidth: true
                                    spacing: 0
                                    Text { text: modelData.name; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textMd; elide: Text.ElideRight; Layout.fillWidth: true }
                                    Text {
                                        text: "Paired " + String(modelData.added || "").slice(0, 10) + " · " + (modelData.last_seen ? "last seen " + String(modelData.last_seen).slice(0, 16).replace("T", " ") : "never connected")
                                        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                                    }
                                }
                                ObButton {
                                    kind: "secondary"
                                    implicitHeight: 28
                                    text: "Remove"
                                    description: "Unpair " + modelData.name + ": it stops working at once"
                                    onClicked: hub.phoneCmd(["remove", modelData.id])
                                }
                            }
                        }
                    }
                }
                // Apps allowed to control the computer (asked once, remembered per app; risky steps still ask)
                ColumnLayout {
                    id: grantsBox
                    Layout.fillWidth: true
                    spacing: 6
                    Text { text: "Apps allowed to control the computer"; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textMd; font.weight: Font.DemiBold; Layout.topMargin: 6 }
                    RowLayout {
                        Layout.fillWidth: true
                        spacing: 10
                        ObToggle {
                            label: "Always ask"
                            enabled: hub.grantsInfo.remembering || hub.grantsInfo.always_ask
                            checked: !!hub.grantsInfo.always_ask || !hub.grantsInfo.remembering
                            onToggled: hub.grantsCmd(["always-ask", checked ? "off" : "on"])
                        }
                        ColumnLayout {
                            Layout.fillWidth: true
                            spacing: 0
                            Text { text: "Always ask"; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textMd }
                            Text {
                                Layout.fillWidth: true; wrapMode: Text.Wrap
                                text: hub.grantsInfo.why_not && !hub.grantsInfo.always_ask ? String(hub.grantsInfo.why_not)
                                      : "Ask every time an AI agent starts, and never remember a choice. Risky steps (send, buy, post, delete, sign in) always ask either way."
                                color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                            }
                        }
                    }
                    Text {
                        visible: (hub.grantsInfo.grants || []).length === 0
                        Layout.fillWidth: true; wrapMode: Text.Wrap
                        text: "No app is allowed to control the computer without asking."
                        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                    }
                    Repeater {
                        model: hub.grantsInfo.grants || []
                        delegate: RowLayout {
                            required property var modelData
                            Layout.fillWidth: true
                            spacing: 10
                            ColumnLayout {
                                Layout.fillWidth: true
                                spacing: 0
                                Text { text: modelData.name; color: Theme.c.fg; font.family: Theme.font; font.pixelSize: Theme.textMd; elide: Text.ElideRight; Layout.fillWidth: true }
                                Text {
                                    Layout.fillWidth: true; wrapMode: Text.Wrap
                                    text: hub.scopeWords(modelData.scopes) + " · since " + String(modelData.granted || "").slice(0, 10)
                                          + (modelData.expires ? " · until " + String(modelData.expires).slice(0, 10) : "")
                                    color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textSm
                                }
                            }
                            ObButton {
                                kind: "secondary"
                                implicitHeight: 28
                                text: "Remove"
                                description: "This app asks again next time"
                                onClicked: hub.grantsCmd(["revoke", modelData.key])
                            }
                        }
                    }
                }
                Repeater {
                    model: (hub.trainStatus.recent || []).slice(0, 4)
                    delegate: Text {
                        required property var modelData
                        Layout.fillWidth: true
                        Layout.leftMargin: 46
                        elide: Text.ElideRight
                        text: String(modelData.recorded || "").replace("T", " ") + "  ·  " + (modelData.source === "real-mcp" ? "AI agent" : "Pilot")
                              + "  ·  " + modelData.steps + " steps: " + (modelData.actions || []).join(", ")
                        color: Theme.c.muted; font.family: Theme.font; font.pixelSize: Theme.textXs
                        Accessible.role: Accessible.StaticText
                        Accessible.name: text
                    }
                }

                SectionTitle { title: "Tools"; note: "Each runs in the panel with progress" }

                GridLayout {
                    Layout.fillWidth: true
                    columns: 2
                    rowSpacing: 4
                    columnSpacing: 8
                    Repeater {
                        model: [
                            { icon: "󰓅", label: "Score Computer Pilot models", argv: ["obuntu-computer", "bench", "--apply"], title: "Computer Pilot benchmark" },
                            { icon: "󰍬", label: "Voice Pilot",                 argv: ["obuntu-computer", "voice"],            title: "Voice Pilot" },
                            { icon: "󰍉", label: "Find newer local models",      argv: ["obuntu-ai", "discover"],               title: "Discover local models" },
                            { icon: "󰾆", label: "Benchmark this hardware",      argv: ["obuntu-ai", "benchmark"],              title: "Benchmark local models" },
                            { icon: "󰒓", label: "Set up local AI",              argv: ["obuntu-ai", "setup-local"],            title: "Set up local AI" },
                            { icon: "󰚩", label: "Claude Code on local models",  argv: ["obuntu-ai", "agents", "local", "claude"], title: "Claude Code (Ollama)" },
                            { icon: "󰒍", label: "Share Obuntu tools with agents", argv: ["obuntu-ai", "agents", "sync-mcp"],   title: "Sync Obuntu MCP" },
                            { icon: "󰄬", label: "Computer control self-check",  argv: ["obuntu-computer", "doctor"],           title: "Computer control check" }
                        ]
                        delegate: ObRow {
                            required property var modelData
                            Layout.fillWidth: true
                            icon: modelData.icon
                            label: modelData.label
                            chevron: true
                            onClicked: hub.runArgvInTerm(modelData.title, modelData.argv)
                        }
                    }
                }
            }
            }

            // Footer
            RowLayout {
                Layout.fillWidth: true
                Layout.fillHeight: false
                spacing: 8
                ObButton {
                    kind: "secondary"; icon: "󰍹"; text: "Computer Pilot"
                    onClicked: { hub.stepAside(); Quickshell.execDetached(["obuntu-ai", "overlay", "@ "]); }
                }
                ObButton {
                    kind: "secondary"; icon: "󰍬"; text: "Voice Pilot"
                    onClicked: { hub.stepAside(); Quickshell.execDetached(["obuntu-computer", "voice"]); }
                }
                Item { Layout.fillWidth: true }
                Text {
                    text: "Super+Ctrl+X  ·  Super+W to close"
                    color: Theme.c.muted
                    font.family: Theme.font
                    font.pixelSize: Theme.textXs
                }
            }
        }
    }
}
