import Quickshell
import Quickshell.Io
import QtQuick
import QtQuick.Layouts
import qs.controls
import qs.theme

// Obuntu Native Graphical Installer & Setup Customizer Wizard.
// Two modes:
//   - "install"   : 6-step ISO installer (Welcome & Profile, Desktop & Layout, Core Apps,
//                   Optional Modules, Disk & Account, Review & Install)
//   - "customize" : 5-step Post-Install Customizer (skips Disk & Account)
// Keyboard accessible: Tab / Shift+Tab, Enter / Space, Arrows on grouped chips, Esc to go back or close.
FloatingWindow {
    id: wiz

    property string mode: Quickshell.env("OBUNTU_SETUP_MODE") === "install" ? "install" : "customize"
    property bool dryRun: Quickshell.env("OBUNTU_SETUP_DRY_RUN") === "1"
    property string outputPath: Quickshell.env("OBUNTU_SETUP_OUTPUT") || ""
    property string backendBin: Quickshell.env("OBUNTU_SETUP_BIN") || "obuntu-setup-gui"
    property bool open: true
    property int stepIndex: 0

    // Declarative selection state
    property string profile: mode === "install" ? "bare" : "standard"
    property string appSet: mode === "install" ? "bare" : "standard"
    property string windowLayout: "freedom"
    property string themeName: "obuntu-obsidian"
    property string dockStyle: "obuntu"
    property string barStyle: "default"
    property string fileManager: "flea"
    property string browser: "zen"

    // Optional modules (ALL strictly off in Bare; Phone Companion opt-in only)
    property bool modPhone: false
    property bool modAndroid: false
    property bool modWindows: false
    property bool modLocalAi: false
    property bool modAiWindow: false
    property bool modDeveloper: false
    property bool modOffice: false
    property bool modMedia: false
    property bool modEnterprise: false
    property string modAntivirus: "off"

    // Install-only storage & account fields
    property string diskPath: ""
    // "erase" (whole drive) or "alongside" (free space only). Any change of drive goes back to
    // "erase", which still needs ERASE typed, so a stale "alongside" can't carry over.
    property string installMode: "erase"
    onDiskPathChanged: wiz.installMode = "erase"
    property bool encryptDisk: true
    property string filesystem: "ext4"
    property string realname: ""
    property string username: ""
    property string hostname: "obuntu"
    property string password: ""
    property string passwordConfirm: ""
    property string keyboardCode: "gb"
    property string keyboardVariant: ""
    property string timezone: "Europe/London"
    property string wifiIface: ""
    property string wifiSsid: ""
    property string wifiPassword: ""
    property string eraseConfirm: ""

    // Backend metadata (populated on startup by `obuntu-setup-gui --state`)
    property var installedMap: ({})
    property var themesList: []
    property var disksList: []
    property var wifiIfacesList: []
    property var keyboardsList: [
        { code: "gb", variant: "", name: "English (UK)" },
        { code: "us", variant: "", name: "English (US)" },
        { code: "de", variant: "", name: "German" },
        { code: "fr", variant: "", name: "French" },
        { code: "es", variant: "", name: "Spanish" }
    ]
    property var timezonesList: ["geoip", "Europe/London", "Europe/Berlin", "America/New_York", "America/Los_Angeles", "Asia/Tokyo", "UTC"]

    // Apply / submission status
    property bool busy: false
    property string statusKind: ""    // "" | "ok" | "error"
    property string statusText: ""
    property string lastResultJson: ""

    readonly property var installSteps: [
        { id: "welcome", title: "Welcome & Profile", icon: "󰌢" },
        { id: "layout", title: "Desktop & Layout", icon: "󰕰" },
        { id: "apps", title: "Core Apps", icon: "󰀻" },
        { id: "modules", title: "Optional Modules", icon: "󰏗" },
        { id: "disk", title: "Disk & Account", icon: "󰋊" },
        { id: "review", title: "Review & Install", icon: "󰄬" }
    ]
    readonly property var customizeSteps: [
        { id: "welcome", title: "Welcome & Profile", icon: "󰌢" },
        { id: "layout", title: "Desktop & Layout", icon: "󰕰" },
        { id: "apps", title: "Core Apps", icon: "󰀻" },
        { id: "modules", title: "Optional Modules", icon: "󰏗" },
        { id: "review", title: "Review & Apply", icon: "󰄬" }
    ]
    readonly property var steps: mode === "install" ? installSteps : customizeSteps
    readonly property string currentStepId: (stepIndex >= 0 && stepIndex < steps.length) ? steps[stepIndex].id : "welcome"

    readonly property var profilesModel: [
        { id: "bare", title: "Bare", badge: "Minimal", icon: "󰌢", appSet: "bare",
          summary: "Hyprland desktop, file manager, Ghostty terminal, settings & security baseline. Zero extra apps or optional modules." },
        { id: "standard", title: "Standard", badge: "Recommended", icon: "󰀻", appSet: "standard",
          summary: "Bare + everyday viewers (mpv video, imv images, Zathura PDF, archives). Optional modules stay opt-in." },
        { id: "developer", title: "Developer", badge: "Code", icon: "󰅩", appSet: "standard",
          summary: "Standard + Neovim, GitHub CLI, C/C++ compilers, rootless Podman containers & FFmpeg." },
        { id: "ai", title: "AI Workstation", badge: "Local AI", icon: "✦", appSet: "standard",
          summary: "Developer + Local AI coding assistants, offline voice models & Obuntu AI native window." },
        { id: "custom", title: "Custom", badge: "Full control", icon: "󰒓", appSet: "bare",
          summary: "Start clean and customize every layout, theme, app, and optional module yourself." }
    ]

    readonly property var layoutsModel: [
        { id: "freedom", title: "Freedom — Floating / Overlay", badge: "Familiar", icon: "󰖯",
          summary: "Floating windows with drag, snap, and overlay controls — effortless for macOS & Windows switchers." },
        { id: "stacked", title: "Stacked — Tabbed", badge: "Focused", icon: "󰓩",
          summary: "Clean tabbed window stacks that maximize screen area for focused single-task flow." },
        { id: "tiling", title: "Tiling — Splits", badge: "Dynamic", icon: "󰕰",
          summary: "Automatic keyboard-driven splits that fill your display edge-to-edge with zero overlap." },
        { id: "master", title: "Master + Stack", badge: "Balanced", icon: "󰯌",
          summary: "Primary workspace window alongside a tidy vertical stack of secondary windows." }
    ]

    readonly property var dockModel: [
        { id: "obuntu", label: "Obuntu Dock", hint: "Compact bottom dock with live previews" },
        { id: "spacedock", label: "SpaceDock", hint: "Floating workspace dock with live window previews, pin/unpin, auto-hide & Obuntu theme sync" },
        { id: "autohide", label: "Smart Auto-Hide", hint: "Hides when windows are open" },
        { id: "hidden", label: "Hidden", hint: "Launcher-first, dock tucked away" }
    ]

    readonly property var barModel: [
        { id: "default", label: "Standard Bar" },
        { id: "minimal", label: "Compact Bar" },
        { id: "autohide", label: "Auto-Hide Bar" },
        { id: "hidden", label: "Hidden" }
    ]

    readonly property var fileManagersModel: [
        { id: "flea", title: "Flea", badge: "Default", icon: "󰉋",
          summary: "Fast native Rust/GPUI file manager with Quick Look, SMB/SFTP, and Tailscale places." },
        { id: "thunar", title: "Thunar", badge: "Classic", icon: "󰝰",
          summary: "Classic lightweight GTK file manager with thumbnail and archive plugins." }
    ]

    readonly property var browsersModel: [
        { id: "zen", title: "Zen Browser", badge: "Default", icon: "󰖟", summary: "Firefox-based, privacy-first browser with vertical tabs." },
        { id: "ladybird", title: "Ladybird", badge: "Alpha", icon: "󰖟", summary: "Independent open-source browser engine from Ladybird's APT repository." },
        { id: "brave", title: "Brave", badge: "Privacy", icon: "󰖟", summary: "Chromium-based browser with built-in ad and tracker blocking." },
        { id: "firefox", title: "Firefox", badge: "APT", icon: "󰈹", summary: "Mozilla's official APT build (never the Ubuntu snap)." },
        { id: "chromium", title: "Chromium", badge: "Flathub", icon: "󰊯", summary: "Open-source upstream Chromium from Flathub." },
        { id: "chrome", title: "Google Chrome", badge: "Official", icon: "󰊯", summary: "Google's official desktop build (Intel/AMD 64-bit)." },
        { id: "none", title: "None", badge: "Lean", icon: "󰜺", summary: "Skip installing a browser; install your own anytime." }
    ]

    readonly property var modulesModel: [
        { id: "phone_companion", title: "Phone Companion", pkg: "obuntu-phone", icon: "󰄜",
          summary: "Pair your phone over encrypted LAN/Tailscale for status, quick actions & remote polkit approvals." },
        { id: "android_apps", title: "Android APK Support", pkg: "obuntu-android", icon: "󰀲",
          summary: "Install and run Android APK applications via Waydroid container integration." },
        { id: "windows_apps", title: "Windows Apps", pkg: "obuntu-winapp", icon: "󰖳",
          summary: "Run Windows .exe / .msi applications via Wine or an isolated Windows VM backend." },
        { id: "local_ai", title: "Local AI & Voice", pkg: "obuntu-ai", icon: "✦",
          summary: "AI coding assistant setup, offline speech dictation & hardware-tuned local LLM profiles." },
        { id: "developer", title: "Developer Tools", pkg: "dev", icon: "󰅩",
          summary: "Neovim, GitHub CLI (gh), GCC/build-essential, rootless Podman Compose & FFmpeg." },
        { id: "office", title: "Office Suite", pkg: "office", icon: "󰈙",
          summary: "LibreOffice Writer, Calc, and Impress with clean GTK integration." },
        { id: "media", title: "Media & Creative", pkg: "media", icon: "󰏘",
          summary: "GIMP, Inkscape, Audacity, and OBS Studio for graphics, audio & streaming." },
        { id: "enterprise", title: "Enterprise & Directory", pkg: "obuntu-security", icon: "󰒃",
          summary: "Active Directory / FreeIPA / Obuntu Directory join, fleet policy sync & compliance evidence." }
    ]

    readonly property var antivirusModel: [
        { id: "off", label: "Off (Default)", hint: "Nothing installed or running" },
        { id: "light", label: "Light", hint: "Scheduled idle scans on mains power" },
        { id: "full", label: "Full", hint: "Light + on-access Downloads & USB scanning (~1 GB RAM)" }
    ]

    // ---- window chrome ----
    title: mode === "install" ? "Install Obuntu" : "Customize Obuntu"
    visible: open
    color: Theme.c.bg
    implicitWidth: 960
    implicitHeight: 680
    minimumSize: Qt.size(720, 520)

    onVisibleChanged: {
        if (!visible && open) open = false;
        if (!visible && Quickshell.env("OBUNTU_SETUP_QUIT_ON_CLOSE") === "1") Qt.quit();
    }

    Component.onCompleted: {
        Theme.ringHidden = false;
        loadState();
    }

    // ---- helpers ----
    function applyProfile(id) {
        wiz.profile = id;
        if (id === "bare") {
            wiz.appSet = "bare";
            wiz.modPhone = false;
            wiz.modAndroid = false;
            wiz.modWindows = false;
            wiz.modLocalAi = false;
            wiz.modAiWindow = false;
            wiz.modDeveloper = false;
            wiz.modOffice = false;
            wiz.modMedia = false;
            wiz.modEnterprise = false;
            wiz.modAntivirus = "off";
        } else if (id === "standard") {
            wiz.appSet = "standard";
            wiz.modPhone = false;
            wiz.modAndroid = false;
            wiz.modWindows = false;
            wiz.modLocalAi = false;
            wiz.modAiWindow = false;
            wiz.modDeveloper = false;
            wiz.modOffice = false;
            wiz.modMedia = false;
            wiz.modEnterprise = false;
            wiz.modAntivirus = "off";
        } else if (id === "developer") {
            wiz.appSet = "standard";
            wiz.modPhone = false;
            wiz.modAndroid = false;
            wiz.modWindows = false;
            wiz.modLocalAi = false;
            wiz.modAiWindow = false;
            wiz.modDeveloper = true;
            wiz.modOffice = false;
            wiz.modMedia = false;
            wiz.modEnterprise = false;
            wiz.modAntivirus = "off";
        } else if (id === "ai") {
            wiz.appSet = "standard";
            wiz.modPhone = false;
            wiz.modAndroid = false;
            wiz.modWindows = false;
            wiz.modLocalAi = true;
            wiz.modAiWindow = true;
            wiz.modDeveloper = true;
            wiz.modOffice = false;
            wiz.modMedia = false;
            wiz.modEnterprise = false;
            wiz.modAntivirus = "off";
        }
        // "custom" preserves the user's current fine-grained toggles
    }

    function moduleValue(id) {
        if (id === "phone_companion") return wiz.modPhone;
        if (id === "android_apps") return wiz.modAndroid;
        if (id === "windows_apps") return wiz.modWindows;
        if (id === "local_ai") return wiz.modLocalAi;
        if (id === "developer") return wiz.modDeveloper;
        if (id === "office") return wiz.modOffice;
        if (id === "media") return wiz.modMedia;
        if (id === "enterprise") return wiz.modEnterprise;
        return false;
    }

    function setModuleValue(id, val) {
        const b = !!val;
        if (id === "phone_companion") wiz.modPhone = b;
        else if (id === "android_apps") wiz.modAndroid = b;
        else if (id === "windows_apps") wiz.modWindows = b;
        else if (id === "local_ai") wiz.modLocalAi = b;
        else if (id === "developer") wiz.modDeveloper = b;
        else if (id === "office") wiz.modOffice = b;
        else if (id === "media") wiz.modMedia = b;
        else if (id === "enterprise") wiz.modEnterprise = b;
    }

    function toggleModule(id) {
        setModuleValue(id, !moduleValue(id));
    }

    function enabledModuleLabels() {
        const out = [];
        for (const m of wiz.modulesModel) {
            if (wiz.moduleValue(m.id)) out.push(m.title);
        }
        if (wiz.modAntivirus === "light") out.push("Antivirus (Light)");
        else if (wiz.modAntivirus === "full") out.push("Antivirus (Full)");
        return out;
    }

    function layoutLabel() {
        for (const l of wiz.layoutsModel) if (l.id === wiz.windowLayout) return l.title;
        return wiz.windowLayout;
    }

    function fileManagerLabel() {
        for (const f of wiz.fileManagersModel) if (f.id === wiz.fileManager) return f.title;
        return wiz.fileManager;
    }

    function browserLabel() {
        for (const b of wiz.browsersModel) if (b.id === wiz.browser) return b.title;
        return wiz.browser;
    }

    function alongsideInfo() {
        for (const d of wiz.disksList) if (d.path === wiz.diskPath) return d.alongside || ({});
        return ({});
    }

    // What someone should know before erasing: Windows is here, or the drive couldn't be read.
    function eraseNote() {
        const a = alongsideInfo();
        if (a.unreadable === true)
            return "This drive could not be read, so the installer can't tell whether Windows or your files are on it.";
        if (a.windows === true)
            return a.available === true
                ? "Windows is on this drive. To keep it, go back and choose Install alongside."
                : "Windows is on this drive and can't be kept as things are. " + (a.reason || "");
        return "";
    }

    function setInstallMode(m) {
        if (m === "alongside" && alongsideInfo().available === true) {
            wiz.installMode = "alongside";
            wiz.filesystem = "ext4";   // Btrfs needs the whole drive
        } else {
            wiz.installMode = "erase";
        }
    }

    function installValidationErrors() {
        if (wiz.mode !== "install") return [];
        const errs = [];
        if (!wiz.diskPath.trim()) errs.push("Choose a target drive on the Disk & Account step.");
        if (!/^[a-z_][a-z0-9_-]{0,31}$/.test(wiz.username.trim())) errs.push("Enter a valid lowercase username.");
        if (!/^[a-zA-Z0-9]([a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?$/.test(wiz.hostname.trim())) errs.push("Enter a valid computer hostname.");
        if (wiz.password.length === 0) errs.push("Enter an account password.");
        else if (wiz.password !== wiz.passwordConfirm) errs.push("Account passwords do not match.");
        return errs;
    }

    // The install button sits where Next was, so the second click of a double-click on Next would start
    // the install before the review was seen. It wakes up a moment after the page opens.
    property bool stepSettled: false
    onStepIndexChanged: { wiz.stepSettled = false; settleTimer.restart(); }
    Timer { id: settleTimer; interval: 1200; running: true; onTriggered: wiz.stepSettled = true }

    function canSubmit() {
        if (wiz.busy) return false;
        if (wiz.mode === "install") {
            if (installValidationErrors().length > 0) return false;
            if (wiz.installMode !== "alongside" && !wiz.dryRun && wiz.outputPath === "" && wiz.eraseConfirm.trim() !== "ERASE") return false;
        }
        return true;
    }

    function buildChoicesObject() {
        const obj = {
            schema_version: 1,
            mode: wiz.mode,
            profile: wiz.profile,
            app_set: wiz.appSet,
            window_layout: wiz.windowLayout,
            theme: wiz.themeName,
            dock_style: wiz.dockStyle,
            bar_style: wiz.barStyle,
            file_manager: wiz.fileManager,
            browser: wiz.browser,
            modules: {
                phone_companion: wiz.modPhone,
                android_apps: wiz.modAndroid,
                windows_apps: wiz.modWindows,
                local_ai: wiz.modLocalAi,
                ai_window: wiz.modAiWindow,
                developer: wiz.modDeveloper,
                office: wiz.modOffice,
                media: wiz.modMedia,
                antivirus: wiz.modAntivirus,
                enterprise: wiz.modEnterprise
            }
        };
        if (wiz.mode === "install") {
            obj.install = {
                disk: wiz.diskPath.trim(),
                encrypt: wiz.encryptDisk,
                filesystem: wiz.filesystem,
                install_mode: wiz.installMode,
                realname: wiz.realname.trim(),
                username: wiz.username.trim(),
                hostname: wiz.hostname.trim(),
                password: wiz.password,
                keyboard: wiz.keyboardCode,
                keyboard_variant: wiz.keyboardVariant,
                timezone: wiz.timezone,
                wifi_iface: wiz.wifiIface.trim(),
                wifi_ssid: wiz.wifiSsid.trim(),
                wifi_password: wiz.wifiPassword
            };
        }
        return obj;
    }

    function goStep(idx) {
        if (idx >= 0 && idx < wiz.steps.length) {
            wiz.stepIndex = idx;
            wiz.statusKind = "";
            wiz.statusText = "";
            bodyFlick.contentY = 0;
        }
    }

    function stepNext() {
        if (wiz.stepIndex < wiz.steps.length - 1) goStep(wiz.stepIndex + 1);
    }

    function stepBack() {
        if (wiz.stepIndex > 0) goStep(wiz.stepIndex - 1);
    }

    function setMode(m) {
        wiz.mode = (m === "install") ? "install" : "customize";
        if (wiz.stepIndex >= wiz.steps.length) wiz.stepIndex = wiz.steps.length - 1;
        loadState();
    }

    // ---- backend communication ----
    function loadState() {
        stateProc.running = false;
        const cmd = [wiz.backendBin, "--state"];
        if (wiz.mode === "install") cmd.push("--install");
        if (wiz.dryRun) cmd.push("--dry-run");
        if (wiz.outputPath !== "") { cmd.push("--output"); cmd.push(wiz.outputPath); }
        stateProc.command = cmd;
        stateProc.running = true;
    }

    function submit() {
        if (!canSubmit()) {
            const errs = installValidationErrors();
            wiz.statusKind = "error";
            wiz.statusText = errs.length > 0 ? errs[0] : "Type ERASE to confirm wiping the target drive.";
            return;
        }
        const payload = buildChoicesObject();
        wiz.busy = true;
        wiz.statusKind = "";
        wiz.statusText = "";
        const cmd = [wiz.backendBin, "--apply", "-"];
        if (wiz.mode === "install") cmd.push("--install");
        if (wiz.dryRun) cmd.push("--dry-run");
        if (wiz.outputPath !== "") { cmd.push("--output"); cmd.push(wiz.outputPath); }
        applyProc.payloadText = JSON.stringify(payload);
        applyProc.command = cmd;
        applyProc.stdinEnabled = true;
        applyProc.running = true;
    }

    Process {
        id: stateProc
        stdout: StdioCollector {
            onStreamFinished: {
                try {
                    const d = JSON.parse(this.text.trim());
                    if (!d || typeof d !== "object") return;
                    if (Array.isArray(d.themes) && d.themes.length > 0) wiz.themesList = d.themes;
                    if (Array.isArray(d.disks)) wiz.disksList = d.disks;
                    if (Array.isArray(d.wifi_ifaces)) wiz.wifiIfacesList = d.wifi_ifaces;
                    if (Array.isArray(d.keyboards) && d.keyboards.length > 0) wiz.keyboardsList = d.keyboards;
                    if (Array.isArray(d.timezones) && d.timezones.length > 0) wiz.timezonesList = d.timezones;
                    if (d.installed && typeof d.installed === "object") wiz.installedMap = d.installed;
                    if (d.dry_run === true) wiz.dryRun = true;
                    if (d.output_path) wiz.outputPath = String(d.output_path);
                    const c = d.choices;
                    if (c && typeof c === "object") {
                        if (c.profile) wiz.profile = c.profile;
                        if (c.app_set) wiz.appSet = c.app_set;
                        if (c.window_layout) wiz.windowLayout = c.window_layout;
                        if (c.theme) wiz.themeName = c.theme;
                        if (c.dock_style) wiz.dockStyle = c.dock_style;
                        if (c.bar_style) wiz.barStyle = c.bar_style;
                        if (c.file_manager) wiz.fileManager = c.file_manager;
                        if (c.browser) wiz.browser = c.browser;
                        if (c.modules && typeof c.modules === "object") {
                            wiz.modPhone = !!c.modules.phone_companion;
                            wiz.modAndroid = !!c.modules.android_apps;
                            wiz.modWindows = !!c.modules.windows_apps;
                            wiz.modLocalAi = !!c.modules.local_ai;
                            wiz.modAiWindow = !!c.modules.ai_window;
                            wiz.modDeveloper = !!c.modules.developer;
                            wiz.modOffice = !!c.modules.office;
                            wiz.modMedia = !!c.modules.media;
                            wiz.modEnterprise = !!c.modules.enterprise;
                            wiz.modAntivirus = c.modules.antivirus || "off";
                        }
                        if (c.install && typeof c.install === "object") {
                            if (c.install.disk && !wiz.diskPath) wiz.diskPath = c.install.disk;
                            if (c.install.keyboard) wiz.keyboardCode = c.install.keyboard;
                            if (c.install.timezone) wiz.timezone = c.install.timezone;
                            if (c.install.hostname) wiz.hostname = c.install.hostname;
                            if (c.install.wifi_iface && !wiz.wifiIface) wiz.wifiIface = c.install.wifi_iface;
                        }
                    }
                    if (!wiz.diskPath && wiz.disksList.length > 0) wiz.diskPath = wiz.disksList[0].path;
                    if (!wiz.wifiIface && wiz.wifiIfacesList.length > 0) wiz.wifiIface = wiz.wifiIfacesList[0];
                } catch (e) {}
            }
        }
    }

    Process {
        id: applyProc
        property string payloadText: ""
        stdinEnabled: false
        onStarted: {
            if (payloadText !== "") {
                write(payloadText + "\n");
                payloadText = "";
            }
            stdinEnabled = false;
        }
        stdout: StdioCollector { id: applyOut }
        stderr: StdioCollector { id: applyErr }
        onExited: code => {
            wiz.busy = false;
            const raw = (applyOut.text || "").trim();
            wiz.lastResultJson = raw;
            try {
                const parsed = JSON.parse(raw);
                if (parsed && parsed.ok) {
                    wiz.statusKind = "ok";
                    if (parsed.action === "wrote_json") {
                        wiz.statusText = "Saved declarative setup choices to " + parsed.output;
                    } else if (parsed.action === "dry_run_customize") {
                        wiz.statusText = "Dry-run plan ready (" + (parsed.commands ? parsed.commands.length : 0) + " commands).";
                    } else if (wiz.mode === "install") {
                        wiz.statusText = "Install plan written cleanly. Starting Obuntu installation…";
                        if (parsed.action === "apply_install" && !wiz.dryRun && wiz.outputPath === "") {
                            autoCloseTimer.start();
                        }
                    } else {
                        wiz.statusText = "Obuntu customization applied.";
                    }
                    return;
                }
                if (parsed && Array.isArray(parsed.errors) && parsed.errors.length > 0) {
                    wiz.statusKind = "error";
                    wiz.statusText = parsed.errors.join(" ");
                    return;
                }
            } catch (e) {}
            wiz.statusKind = code === 0 ? "ok" : "error";
            wiz.statusText = code === 0
                ? "Completed."
                : ((applyErr.text || raw || "Apply failed.").trim());
        }
    }

    Timer {
        id: autoCloseTimer
        interval: 1200
        repeat: false
        onTriggered: wiz.open = false
    }

    Process {
        id: classicProc
        onExited: wiz.open = false
    }

    function chooseClassicInstaller() {
        if (wiz.busy) return;
        classicProc.command = [wiz.backendBin, "--classic"];
        classicProc.running = true;
    }

    // ---- main layout ----
    FocusScope {
        anchors.fill: parent
        focus: true
        Keys.onEscapePressed: {
            if (wiz.busy) return;
            if (wiz.stepIndex > 0) wiz.stepBack();
            else wiz.open = false;
        }

        RowLayout {
            anchors.fill: parent
            spacing: 0

            // Left sidebar: Obuntu brand + mode badge + step rail
            Rectangle {
                Layout.fillHeight: true
                Layout.preferredWidth: 248
                color: Theme.c.surface

                ColumnLayout {
                    anchors.fill: parent
                    anchors.margins: Theme.space4
                    spacing: Theme.space2

                    RowLayout {
                        Layout.fillWidth: true
                        spacing: Theme.space2
                        Rectangle {
                            width: 30
                            height: 30
                            radius: Theme.radiusMd
                            color: Theme.c.accent
                            Text {
                                anchors.centerIn: parent
                                text: "O"
                                color: Theme.onAccent
                                font.family: Theme.font
                                font.pixelSize: Theme.textLg
                                font.weight: Font.Bold
                            }
                        }
                        ColumnLayout {
                            Layout.fillWidth: true
                            spacing: 0
                            Text {
                                text: "Obuntu Setup"
                                color: Theme.c.fg
                                font.family: Theme.font
                                font.pixelSize: Theme.textLg
                                font.weight: Font.DemiBold
                                Accessible.role: Accessible.Heading
                                Accessible.name: text
                            }
                            Text {
                                text: wiz.mode === "install" ? "Graphical Installer" : "Setup Customizer"
                                color: Theme.c.muted
                                font.family: Theme.font
                                font.pixelSize: Theme.textSm
                            }
                        }
                    }

                    RowLayout {
                        Layout.fillWidth: true
                        Layout.topMargin: Theme.space1
                        Layout.bottomMargin: Theme.space2
                        spacing: Theme.space1
                        ObChip {
                            text: wiz.mode === "install" ? "ISO Install" : "Post-Install"
                            tone: "accent"
                            selected: true
                        }
                        ObChip {
                            visible: wiz.dryRun
                            text: "Dry Run"
                            tone: "warn"
                            selected: true
                        }
                    }

                    Repeater {
                        model: wiz.steps
                        delegate: ObRow {
                            required property var modelData
                            required property int index
                            icon: index < wiz.stepIndex ? "󰄬" : modelData.icon
                            label: modelData.title
                            detail: String(index + 1)
                            selected: index === wiz.stepIndex
                            active: index < wiz.stepIndex
                            onClicked: wiz.goStep(index)
                        }
                    }

                    Item { Layout.fillHeight: true }

                    Rectangle {
                        Layout.fillWidth: true
                        implicitHeight: tipCol.implicitHeight + 2 * Theme.space3
                        radius: Theme.radius
                        color: Theme.c.bg
                        border.width: 1
                        border.color: Theme.c.border
                        ColumnLayout {
                            id: tipCol
                            anchors.fill: parent
                            anchors.margins: Theme.space3
                            spacing: Theme.space1
                            Text {
                                text: "Lean by default"
                                color: Theme.c.fg
                                font.family: Theme.font
                                font.pixelSize: Theme.textSm
                                font.weight: Font.DemiBold
                            }
                            Text {
                                Layout.fillWidth: true
                                text: "Extras like Phone Companion, Android APK, Windows Apps, and Antivirus are strictly opt-in."
                                color: Theme.c.muted
                                font.family: Theme.font
                                font.pixelSize: Theme.textXs
                                wrapMode: Text.WordWrap
                            }
                        }
                    }
                }
            }

            // Vertical divider
            Rectangle {
                Layout.fillHeight: true
                Layout.preferredWidth: 1
                color: Theme.c.border
            }

            // Right side: header + scrollable step content + footer
            ColumnLayout {
                Layout.fillWidth: true
                Layout.fillHeight: true
                spacing: 0

                // Step header
                Rectangle {
                    Layout.fillWidth: true
                    Layout.preferredHeight: 68
                    color: Theme.c.bg
                    RowLayout {
                        anchors.fill: parent
                        anchors.leftMargin: Theme.space5
                        anchors.rightMargin: Theme.space5
                        ColumnLayout {
                            Layout.fillWidth: true
                            spacing: Theme.space1
                            Text {
                                text: wiz.steps[wiz.stepIndex] ? wiz.steps[wiz.stepIndex].title : ""
                                color: Theme.c.fg
                                font.family: Theme.font
                                font.pixelSize: Theme.textXl
                                font.weight: Font.DemiBold
                                Accessible.role: Accessible.Heading
                                Accessible.name: text
                            }
                            Text {
                                text: wiz.currentStepId === "welcome"
                                      ? "Pick a starting profile. You can customize every detail on the next screens."
                                      : wiz.currentStepId === "layout"
                                      ? "Choose how windows behave, pick your theme palette, and tune the dock & bar."
                                      : wiz.currentStepId === "apps"
                                      ? "Pick your default file manager and web browser."
                                      : wiz.currentStepId === "modules"
                                      ? "All modules below are optional and OFF in Bare. Toggle only what you want."
                                      : wiz.currentStepId === "disk"
                                      ? "Choose target drive, LUKS2 encryption, filesystem, account, and region."
                                      : "Review your choices before continuing."
                                color: Theme.c.muted
                                font.family: Theme.font
                                font.pixelSize: Theme.textMd
                                elide: Text.ElideRight
                                Layout.fillWidth: true
                            }
                        }
                    }
                }

                Rectangle { Layout.fillWidth: true; Layout.preferredHeight: 1; color: Theme.c.border }

                // Scrollable step canvas
                Flickable {
                    id: bodyFlick
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    clip: true
                    contentWidth: width
                    contentHeight: stepContent.implicitHeight + 2 * Theme.space5
                    boundsBehavior: Flickable.StopAtBounds

                    ColumnLayout {
                        id: stepContent
                        width: bodyFlick.width - 2 * Theme.space5
                        x: Theme.space5
                        y: Theme.space4
                        spacing: Theme.space3

                        // ==========================================
                        // STEP 1: WELCOME & PROFILE
                        // ==========================================
                        ColumnLayout {
                            visible: wiz.currentStepId === "welcome"
                            Layout.fillWidth: true
                            spacing: Theme.space2

                            ObSection { text: "Choose your starting profile" }

                            Repeater {
                                model: wiz.profilesModel
                                delegate: OptionCard {
                                    required property var modelData
                                    icon: modelData.icon
                                    title: modelData.title
                                    badge: modelData.badge
                                    badgeTone: modelData.id === "bare" ? "ok" : "neutral"
                                    summary: modelData.summary
                                    selected: wiz.profile === modelData.id
                                    onClicked: wiz.applyProfile(modelData.id)
                                }
                            }
                        }

                        // ==========================================
                        // STEP 2: DESKTOP FEEL & LAYOUT
                        // ==========================================
                        ColumnLayout {
                            visible: wiz.currentStepId === "layout"
                            Layout.fillWidth: true
                            spacing: Theme.space3

                            ObSection { text: "Window layout mode" }
                            GridLayout {
                                Layout.fillWidth: true
                                columns: 2
                                columnSpacing: Theme.space2
                                rowSpacing: Theme.space2
                                Repeater {
                                    model: wiz.layoutsModel
                                    delegate: OptionCard {
                                        required property var modelData
                                        icon: modelData.icon
                                        title: modelData.title
                                        badge: modelData.badge
                                        summary: modelData.summary
                                        selected: wiz.windowLayout === modelData.id
                                        onClicked: wiz.windowLayout = modelData.id
                                    }
                                }
                            }

                            ObSection { text: "Dock & top bar style" }
                            RowLayout {
                                Layout.fillWidth: true
                                spacing: Theme.space2
                                Text {
                                    text: "Dock:"
                                    color: Theme.c.muted
                                    font.family: Theme.font
                                    font.pixelSize: Theme.textSm
                                    Layout.preferredWidth: 52
                                }
                                Flow {
                                    Layout.fillWidth: true
                                    spacing: Theme.space2
                                    Repeater {
                                        model: wiz.dockModel
                                        delegate: ObChip {
                                            required property var modelData
                                            required property int index
                                            text: modelData.label
                                            clickable: true
                                            grouped: true
                                            tone: "accent"
                                            selected: wiz.dockStyle === modelData.id
                                            tabStop: wiz.dockStyle === modelData.id
                                            onClicked: wiz.dockStyle = modelData.id
                                            onStep: dir => {
                                                const next = (index + dir + wiz.dockModel.length) % wiz.dockModel.length;
                                                wiz.dockStyle = wiz.dockModel[next].id;
                                            }
                                            onJump: last => wiz.dockStyle = wiz.dockModel[last ? wiz.dockModel.length - 1 : 0].id
                                        }
                                    }
                                }
                            }
                            Text {
                                Layout.fillWidth: true
                                Layout.leftMargin: 60
                                text: {
                                    for (const d of wiz.dockModel) if (d.id === wiz.dockStyle) return d.hint;
                                    return "";
                                }
                                color: Theme.c.muted
                                font.family: Theme.font
                                font.pixelSize: Theme.textSm
                                wrapMode: Text.WordWrap
                            }
                            RowLayout {
                                Layout.fillWidth: true
                                spacing: Theme.space2
                                Text {
                                    text: "Bar:"
                                    color: Theme.c.muted
                                    font.family: Theme.font
                                    font.pixelSize: Theme.textSm
                                    Layout.preferredWidth: 52
                                }
                                Flow {
                                    Layout.fillWidth: true
                                    spacing: Theme.space2
                                    Repeater {
                                        model: wiz.barModel
                                        delegate: ObChip {
                                            required property var modelData
                                            required property int index
                                            text: modelData.label
                                            clickable: true
                                            grouped: true
                                            tone: "accent"
                                            selected: wiz.barStyle === modelData.id
                                            tabStop: wiz.barStyle === modelData.id
                                            onClicked: wiz.barStyle = modelData.id
                                            onStep: dir => {
                                                const next = (index + dir + wiz.barModel.length) % wiz.barModel.length;
                                                wiz.barStyle = wiz.barModel[next].id;
                                            }
                                            onJump: last => wiz.barStyle = wiz.barModel[last ? wiz.barModel.length - 1 : 0].id
                                        }
                                    }
                                }
                            }

                            ObSection { text: "Theme palette (" + wiz.themesList.length + " themes)" }
                            GridLayout {
                                Layout.fillWidth: true
                                columns: 3
                                columnSpacing: Theme.space2
                                rowSpacing: Theme.space2
                                Repeater {
                                    model: wiz.themesList
                                    delegate: ThemeSwatchCard {
                                        required property var modelData
                                        themeData: modelData
                                        selected: wiz.themeName === modelData.id
                                        onClicked: wiz.themeName = modelData.id
                                    }
                                }
                            }
                        }

                        // ==========================================
                        // STEP 3: CORE APPS
                        // ==========================================
                        ColumnLayout {
                            visible: wiz.currentStepId === "apps"
                            Layout.fillWidth: true
                            spacing: Theme.space3

                            ObSection { text: "File manager" }
                            GridLayout {
                                Layout.fillWidth: true
                                columns: 2
                                columnSpacing: Theme.space2
                                rowSpacing: Theme.space2
                                Repeater {
                                    model: wiz.fileManagersModel
                                    delegate: OptionCard {
                                        required property var modelData
                                        icon: modelData.icon
                                        title: modelData.title
                                        badge: modelData.badge
                                        summary: modelData.summary
                                        selected: wiz.fileManager === modelData.id
                                        onClicked: wiz.fileManager = modelData.id
                                    }
                                }
                            }

                            ObSection { text: "Default web browser" }
                            GridLayout {
                                Layout.fillWidth: true
                                columns: 2
                                columnSpacing: Theme.space2
                                rowSpacing: Theme.space2
                                Repeater {
                                    model: wiz.browsersModel
                                    delegate: OptionCard {
                                        required property var modelData
                                        icon: modelData.icon
                                        title: modelData.title
                                        badge: modelData.badge
                                        summary: modelData.summary
                                        selected: wiz.browser === modelData.id
                                        onClicked: wiz.browser = modelData.id
                                    }
                                }
                            }
                        }

                        // ==========================================
                        // STEP 4: OPTIONAL MODULES
                        // ==========================================
                        ColumnLayout {
                            visible: wiz.currentStepId === "modules"
                            Layout.fillWidth: true
                            spacing: Theme.space2

                            ObSection { text: "Optional modules (strictly opt-in)" }

                            Repeater {
                                model: wiz.modulesModel
                                delegate: ModuleToggleRow {
                                    required property var modelData
                                    icon: modelData.icon
                                    title: modelData.title
                                    pkgName: modelData.pkg
                                    summary: modelData.summary
                                    checked: wiz.moduleValue(modelData.id)
                                    installed: !!(wiz.installedMap && wiz.installedMap[modelData.id])
                                    onToggled: wiz.toggleModule(modelData.id)
                                }
                            }

                            ObSection { text: "Antivirus & malware protection (optional)" }
                            Rectangle {
                                Layout.fillWidth: true
                                implicitHeight: avCol.implicitHeight + 2 * Theme.space3
                                radius: Theme.radius
                                color: Theme.c.surface
                                border.width: 1
                                border.color: Theme.c.border
                                ColumnLayout {
                                    id: avCol
                                    anchors.fill: parent
                                    anchors.margins: Theme.space3
                                    spacing: Theme.space2
                                    RowLayout {
                                        Layout.fillWidth: true
                                        spacing: Theme.space2
                                        Repeater {
                                            model: wiz.antivirusModel
                                            delegate: ObChip {
                                                required property var modelData
                                                required property int index
                                                text: modelData.label
                                                clickable: true
                                                grouped: true
                                                tone: modelData.id === "full" ? "warn" : "accent"
                                                selected: wiz.modAntivirus === modelData.id
                                                tabStop: wiz.modAntivirus === modelData.id
                                                onClicked: wiz.modAntivirus = modelData.id
                                                onStep: dir => {
                                                    const next = (index + dir + wiz.antivirusModel.length) % wiz.antivirusModel.length;
                                                    wiz.modAntivirus = wiz.antivirusModel[next].id;
                                                }
                                                onJump: last => wiz.modAntivirus = wiz.antivirusModel[last ? wiz.antivirusModel.length - 1 : 0].id
                                            }
                                        }
                                        Item { Layout.fillWidth: true }
                                    }
                                    Text {
                                        Layout.fillWidth: true
                                        text: wiz.modAntivirus === "full"
                                              ? "Full: Scheduled scans + real-time on-access scanning of Downloads and USB drives (~1 GB RAM)."
                                              : wiz.modAntivirus === "light"
                                              ? "Light: Scheduled low-priority ClamAV + rkhunter scans on mains power when idle."
                                              : "Off: No antivirus packages installed or background scanners running (default)."
                                        color: Theme.c.muted
                                        font.family: Theme.font
                                        font.pixelSize: Theme.textSm
                                        wrapMode: Text.WordWrap
                                    }
                                }
                            }
                        }

                        // ==========================================
                        // STEP 5: DISK, ENCRYPTION & ACCOUNT (INSTALL ONLY)
                        // ==========================================
                        ColumnLayout {
                            visible: wiz.currentStepId === "disk"
                            Layout.fillWidth: true
                            spacing: Theme.space3

                            ObSection { text: "Target drive" }
                            Repeater {
                                model: wiz.disksList
                                delegate: OptionCard {
                                    required property var modelData
                                    icon: "󰋊"
                                    title: modelData.path
                                    summary: modelData.label
                                    selected: wiz.diskPath === modelData.path
                                    onClicked: wiz.diskPath = modelData.path
                                }
                            }
                            Text {
                                visible: wiz.disksList.length === 0
                                text: "No installable drives (>= 16 GB) detected. Enter a device path below for dry-run testing."
                                color: Theme.yellowText
                                font.family: Theme.font
                                font.pixelSize: Theme.textSm
                                wrapMode: Text.WordWrap
                                Layout.fillWidth: true
                            }
                            ObField {
                                visible: wiz.disksList.length === 0
                                placeholder: "/dev/nvme0n1"
                                accessibleName: "Target disk device path"
                                text: wiz.diskPath
                                onTextChanged: wiz.diskPath = text
                            }

                            ObSection { text: "How to use this drive" }
                            GridLayout {
                                Layout.fillWidth: true
                                columns: 2
                                columnSpacing: Theme.space2
                                OptionCard {
                                    icon: "󰋊"
                                    title: "Install alongside"
                                    badge: "Keeps Windows & files"
                                    summary: wiz.alongsideInfo().available === true
                                             ? "Uses the " + wiz.alongsideInfo().free_label + " of free space. Nothing on the drive is erased."
                                             : (wiz.alongsideInfo().reason || "Not available on this drive.")
                                    enabled_: wiz.alongsideInfo().available === true
                                    selected: wiz.installMode === "alongside"
                                    onClicked: wiz.setInstallMode("alongside")
                                }
                                OptionCard {
                                    icon: "󰆴"
                                    title: "Erase the whole drive"
                                    badge: "Deletes everything"
                                    badgeTone: "warn"
                                    summary: "Removes every file and operating system on it, including Windows."
                                    selected: wiz.installMode === "erase"
                                    onClicked: wiz.setInstallMode("erase")
                                }
                            }

                            ObSection { text: "Encryption & filesystem" }
                            Rectangle {
                                Layout.fillWidth: true
                                implicitHeight: encRow.implicitHeight + 2 * Theme.space3
                                radius: Theme.radius
                                color: Theme.c.surface
                                border.width: 1
                                border.color: Theme.c.border
                                RowLayout {
                                    id: encRow
                                    anchors.fill: parent
                                    anchors.margins: Theme.space3
                                    spacing: Theme.space3
                                    ColumnLayout {
                                        Layout.fillWidth: true
                                        spacing: Theme.space1
                                        Text {
                                            text: "LUKS2 encryption"
                                            color: Theme.c.fg
                                            font.family: Theme.font
                                            font.pixelSize: Theme.text
                                            font.weight: Font.DemiBold
                                        }
                                        Text {
                                            text: "Protects all files if your laptop is lost or stolen. Unlocks with your password at boot."
                                            color: Theme.c.muted
                                            font.family: Theme.font
                                            font.pixelSize: Theme.textSm
                                            wrapMode: Text.WordWrap
                                            Layout.fillWidth: true
                                        }
                                    }
                                    ObToggle {
                                        checked: wiz.encryptDisk
                                        label: "LUKS2 encryption"
                                        onToggled: wiz.encryptDisk = !wiz.encryptDisk
                                    }
                                }
                            }

                            GridLayout {
                                Layout.fillWidth: true
                                columns: 2
                                columnSpacing: Theme.space2
                                OptionCard {
                                    icon: "󰋊"
                                    title: "ext4 on LVM"
                                    badge: "Default"
                                    summary: "Fast, simple, rock-solid Ubuntu LVM layout."
                                    selected: wiz.filesystem === "ext4"
                                    onClicked: wiz.filesystem = "ext4"
                                }
                                OptionCard {
                                    icon: "󰁯"
                                    title: "Btrfs + Snapper"
                                    badge: "Snapshots"
                                    summary: wiz.installMode === "alongside"
                                             ? "Needs the whole drive, so it can't be used alongside."
                                             : "Bootable snapshots to roll back bad updates from GRUB."
                                    enabled_: wiz.installMode !== "alongside"
                                    selected: wiz.filesystem === "btrfs"
                                    onClicked: wiz.filesystem = "btrfs"
                                }
                            }

                            ObSection { text: "Your account & region" }
                            GridLayout {
                                Layout.fillWidth: true
                                columns: 2
                                columnSpacing: Theme.space3
                                rowSpacing: Theme.space2

                                ObField {
                                    placeholder: "Full name (e.g. Ada Lovelace)"
                                    accessibleName: "Full name"
                                    text: wiz.realname
                                    onTextChanged: wiz.realname = text
                                }
                                ObField {
                                    placeholder: "Username (lowercase, e.g. ada)"
                                    accessibleName: "Username"
                                    text: wiz.username
                                    onTextChanged: wiz.username = text
                                }
                                ObField {
                                    placeholder: "Computer hostname (e.g. obuntu)"
                                    accessibleName: "Hostname"
                                    text: wiz.hostname
                                    onTextChanged: wiz.hostname = text
                                }
                                ObField {
                                    placeholder: "Timezone (e.g. Europe/London)"
                                    accessibleName: "Timezone"
                                    text: wiz.timezone
                                    onTextChanged: wiz.timezone = text
                                }
                                ObField {
                                    placeholder: "Password"
                                    accessibleName: "Account password"
                                    password: true
                                    text: wiz.password
                                    onTextChanged: wiz.password = text
                                }
                                ObField {
                                    placeholder: "Confirm password"
                                    accessibleName: "Confirm account password"
                                    password: true
                                    text: wiz.passwordConfirm
                                    onTextChanged: wiz.passwordConfirm = text
                                }
                            }

                            RowLayout {
                                Layout.fillWidth: true
                                spacing: Theme.space2
                                Text {
                                    text: "Keyboard:"
                                    color: Theme.c.muted
                                    font.family: Theme.font
                                    font.pixelSize: Theme.textSm
                                }
                                Flow {
                                    Layout.fillWidth: true
                                    spacing: Theme.space1
                                    Repeater {
                                        model: wiz.keyboardsList.slice(0, 8)
                                        delegate: ObChip {
                                            required property var modelData
                                            text: modelData.name
                                            clickable: true
                                            tone: "accent"
                                            selected: wiz.keyboardCode === modelData.code && wiz.keyboardVariant === (modelData.variant || "")
                                            onClicked: {
                                                wiz.keyboardCode = modelData.code;
                                                wiz.keyboardVariant = modelData.variant || "";
                                            }
                                        }
                                    }
                                }
                            }

                            ObSection { text: "Wi-Fi (optional — leave blank for Ethernet or offline install)" }
                            GridLayout {
                                Layout.fillWidth: true
                                columns: 2
                                columnSpacing: Theme.space3
                                rowSpacing: Theme.space2

                                ObField {
                                    placeholder: "Wi-Fi network name (SSID)"
                                    accessibleName: "Wi-Fi network SSID"
                                    text: wiz.wifiSsid
                                    onTextChanged: wiz.wifiSsid = text
                                }
                                ObField {
                                    placeholder: "Wi-Fi password (optional)"
                                    accessibleName: "Wi-Fi password"
                                    password: true
                                    text: wiz.wifiPassword
                                    onTextChanged: wiz.wifiPassword = text
                                }
                            }
                        }

                        // ==========================================
                        // FINAL STEP: REVIEW & INSTALL / APPLY
                        // ==========================================
                        ColumnLayout {
                            visible: wiz.currentStepId === "review"
                            Layout.fillWidth: true
                            spacing: Theme.space3

                            ObSection { text: "Summary of your Obuntu setup" }

                            Rectangle {
                                Layout.fillWidth: true
                                implicitHeight: sumCol.implicitHeight + 2 * Theme.space4
                                radius: Theme.radius
                                color: Theme.c.surface
                                border.width: 1
                                border.color: Theme.c.border

                                ColumnLayout {
                                    id: sumCol
                                    anchors.fill: parent
                                    anchors.margins: Theme.space4
                                    spacing: Theme.space2

                                    Repeater {
                                        model: {
                                            const mods = wiz.enabledModuleLabels();
                                            const rows = [
                                                { k: "Profile", v: wiz.profile + " (" + wiz.appSet + " base)" },
                                                { k: "Window layout", v: wiz.layoutLabel() },
                                                { k: "Theme", v: wiz.themeName },
                                                { k: "Dock & bar", v: "Dock: " + wiz.dockStyle + "  •  Bar: " + wiz.barStyle },
                                                { k: "File manager", v: wiz.fileManagerLabel() },
                                                { k: "Web browser", v: wiz.browserLabel() },
                                                { k: "Optional modules", v: mods.length > 0 ? mods.join(", ") : "None (lean install)" }
                                            ];
                                            if (wiz.mode === "install") {
                                                rows.push({ k: "Target drive", v: wiz.diskPath || "(not selected)" });
                                                rows.push({ k: "Drive use", v: wiz.installMode === "alongside" ? "Alongside existing systems (free space only)" : "Erase the whole drive" });
                                                rows.push({ k: "Storage", v: (wiz.filesystem === "btrfs" ? "Btrfs + Snapper" : "ext4 on LVM") + " • " + (wiz.encryptDisk ? "LUKS2 encrypted" : "Unencrypted") });
                                                rows.push({ k: "Account", v: (wiz.username || "(unset)") + "@" + (wiz.hostname || "obuntu") });
                                                rows.push({ k: "Region", v: "Keyboard: " + wiz.keyboardCode + "  •  Timezone: " + wiz.timezone });
                                                if (wiz.wifiSsid.trim() !== "") {
                                                    rows.push({ k: "Wi-Fi", v: wiz.wifiSsid.trim() + (wiz.wifiIface ? " (" + wiz.wifiIface + ")" : "") });
                                                }
                                            }
                                            return rows;
                                        }
                                        delegate: RowLayout {
                                            required property var modelData
                                            Layout.fillWidth: true
                                            spacing: Theme.space3
                                            Text {
                                                Layout.preferredWidth: 140
                                                text: modelData.k
                                                color: Theme.c.muted
                                                font.family: Theme.font
                                                font.pixelSize: Theme.textSm
                                                font.weight: Font.DemiBold
                                            }
                                            Text {
                                                Layout.fillWidth: true
                                                text: modelData.v
                                                color: Theme.c.fg
                                                font.family: Theme.font
                                                font.pixelSize: Theme.text
                                                wrapMode: Text.WordWrap
                                            }
                                        }
                                    }
                                }
                            }

                            Text {
                                visible: wiz.mode === "install" && wiz.installMode === "alongside"
                                Layout.fillWidth: true
                                text: "Existing partitions on " + wiz.diskPath + " are kept. Before you continue: save Windows' BitLocker recovery key (aka.ms/myrecoverykey) if it has one. Windows may ask for it, possibly each time it's started from the boot menu. \"Restart into Windows\" in Obuntu's power menu avoids that. Also turn off Fast Startup in Windows and shut it down fully, or its drive isn't safe to use from Obuntu."
                                color: Theme.c.fg
                                font.family: Theme.font
                                font.pixelSize: Theme.text
                                wrapMode: Text.WordWrap
                                Accessible.role: Accessible.StaticText
                                Accessible.name: text
                            }

                            // Disk wipe warning in Install mode
                            Rectangle {
                                visible: wiz.mode === "install" && wiz.installMode !== "alongside"
                                Layout.fillWidth: true
                                implicitHeight: warnCol.implicitHeight + 2 * Theme.space3
                                radius: Theme.radius
                                color: Theme.alpha(Theme.c.red, Theme.selectedAlpha)
                                border.width: 1
                                border.color: Theme.c.red

                                ColumnLayout {
                                    id: warnCol
                                    anchors.fill: parent
                                    anchors.margins: Theme.space3
                                    spacing: Theme.space2
                                    Text {
                                        Layout.fillWidth: true
                                        text: "Warning: ALL DATA ON " + (wiz.diskPath || "THE SELECTED DRIVE") + (wiz.alongsideInfo().windows === true ? ", INCLUDING WINDOWS," : "") + " WILL BE PERMANENTLY ERASED."
                                        color: Theme.redText
                                        font.family: Theme.font
                                        font.pixelSize: Theme.text
                                        font.weight: Font.DemiBold
                                        wrapMode: Text.WordWrap
                                        Accessible.role: Accessible.AlertMessage
                                        Accessible.name: text
                                    }
                                    Text {
                                        visible: text !== ""
                                        Layout.fillWidth: true
                                        text: wiz.eraseNote()
                                        color: Theme.c.fg
                                        font.family: Theme.font
                                        font.pixelSize: Theme.text
                                        wrapMode: Text.WordWrap
                                        Accessible.role: Accessible.AlertMessage
                                        Accessible.name: text
                                    }
                                    ObField {
                                        placeholder: "Type ERASE to confirm disk wipe"
                                        accessibleName: "Type ERASE to confirm disk wipe"
                                        text: wiz.eraseConfirm
                                        onTextChanged: wiz.eraseConfirm = text
                                    }
                                }
                            }

                            // Status / result banner
                            Rectangle {
                                visible: wiz.statusText !== ""
                                Layout.fillWidth: true
                                implicitHeight: stTxt.implicitHeight + 2 * Theme.space3
                                radius: Theme.radiusMd
                                color: wiz.statusKind === "ok"
                                       ? Theme.alpha(Theme.c.green, Theme.selectedAlpha)
                                       : Theme.alpha(Theme.c.red, Theme.selectedAlpha)
                                border.width: 1
                                border.color: wiz.statusKind === "ok" ? Theme.c.green : Theme.c.red
                                Text {
                                    id: stTxt
                                    anchors.fill: parent
                                    anchors.margins: Theme.space3
                                    text: wiz.statusText
                                    color: wiz.statusKind === "ok" ? Theme.greenText : Theme.redText
                                    font.family: Theme.font
                                    font.pixelSize: Theme.textMd
                                    wrapMode: Text.WordWrap
                                }
                            }
                        }
                    }
                }

                Rectangle { Layout.fillWidth: true; Layout.preferredHeight: 1; color: Theme.c.border }

                // Footer action bar
                Rectangle {
                    Layout.fillWidth: true
                    Layout.preferredHeight: 60
                    color: Theme.c.surface

                    RowLayout {
                        anchors.fill: parent
                        anchors.leftMargin: Theme.space5
                        anchors.rightMargin: Theme.space5
                        spacing: Theme.space2

                        ObButton {
                            text: wiz.stepIndex > 0 ? "Back" : "Cancel"
                            kind: "ghost"
                            enabled_: !wiz.busy
                            onClicked: {
                                if (wiz.stepIndex > 0) wiz.stepBack();
                                else wiz.open = false;
                            }
                        }

                        ObButton {
                            visible: wiz.mode === "install" && wiz.stepIndex === 0
                            text: "Classic installer"
                            kind: "ghost"
                            enabled_: !wiz.busy
                            onClicked: wiz.chooseClassicInstaller()
                        }

                        Item { Layout.fillWidth: true }

                        Text {
                            text: "Step " + (wiz.stepIndex + 1) + " of " + wiz.steps.length
                            color: Theme.c.muted
                            font.family: Theme.font
                            font.pixelSize: Theme.textSm
                        }

                        Item { Layout.fillWidth: true }

                        ObButton {
                            visible: wiz.currentStepId !== "review"
                            text: "Next"
                            kind: "primary"
                            enabled_: !wiz.busy
                            onClicked: wiz.stepNext()
                        }

                        ObButton {
                            visible: wiz.currentStepId === "review"
                            text: wiz.busy
                                  ? "Working…"
                                  : (wiz.mode !== "install" ? "Apply Changes"
                                     : wiz.installMode === "alongside" ? "Install Alongside" : "Erase & Install Obuntu")
                            kind: wiz.mode === "install" && wiz.installMode !== "alongside" ? "danger" : "primary"
                            enabled_: wiz.stepSettled && wiz.canSubmit()
                            onClicked: wiz.submit()
                        }
                    }
                }
            }
        }
    }

    // ---- IPC for deterministic offscreen smoke testing and single-instance focus ----
    IpcHandler {
        target: "setup"
        function show(): void { wiz.open = true; }
        function close(): void { wiz.open = false; }
        function setMode(m: string): void { wiz.setMode(m); }
        function step(idx: int): void { wiz.goStep(idx); }
        function next(): void { wiz.stepNext(); }
        function back(): void { wiz.stepBack(); }
        function setProfile(p: string): void { wiz.applyProfile(p); }
        function setLayout(l: string): void { wiz.windowLayout = l; }
        function setTheme(t: string): void { wiz.themeName = t; }
        function setDock(d: string): void { wiz.dockStyle = d; }
        function setBar(b: string): void { wiz.barStyle = b; }
        function setFileManager(f: string): void { wiz.fileManager = f; }
        function setBrowser(b: string): void { wiz.browser = b; }
        function setModule(name: string, enabled: bool): void { wiz.setModuleValue(name, enabled); }
        function setAntivirus(level: string): void { wiz.modAntivirus = level; }
        function setInstallField(key: string, val: string): void {
            if (key === "disk") wiz.diskPath = val;
            else if (key === "encrypt") wiz.encryptDisk = (val === "true" || val === "1");
            else if (key === "filesystem") wiz.filesystem = val;
            else if (key === "install_mode") wiz.setInstallMode(val);
            else if (key === "realname") wiz.realname = val;
            else if (key === "username") wiz.username = val;
            else if (key === "hostname") wiz.hostname = val;
            else if (key === "password") { wiz.password = val; wiz.passwordConfirm = val; }
            else if (key === "keyboard") wiz.keyboardCode = val;
            else if (key === "timezone") wiz.timezone = val;
            else if (key === "wifi_iface") wiz.wifiIface = val;
            else if (key === "wifi_ssid") wiz.wifiSsid = val;
            else if (key === "wifi_password") wiz.wifiPassword = val;
        }
        function setEraseConfirm(v: string): void { wiz.eraseConfirm = v; }
        function choicesJson(): string { return JSON.stringify(wiz.buildChoicesObject()); }
        function apply(): void { wiz.submit(); }
        function state(): string {
            return JSON.stringify({
                open: wiz.open,
                mode: wiz.mode,
                stepIndex: wiz.stepIndex,
                stepId: wiz.currentStepId,
                stepCount: wiz.steps.length,
                profile: wiz.profile,
                appSet: wiz.appSet,
                windowLayout: wiz.windowLayout,
                theme: wiz.themeName,
                fileManager: wiz.fileManager,
                browser: wiz.browser,
                phoneCompanion: wiz.modPhone,
                androidApps: wiz.modAndroid,
                windowsApps: wiz.modWindows,
                antivirus: wiz.modAntivirus,
                themesCount: wiz.themesList.length,
                busy: wiz.busy,
                statusKind: wiz.statusKind,
                statusText: wiz.statusText,
                lastResultJson: wiz.lastResultJson
            });
        }
    }
}
