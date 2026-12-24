//! Registry of Windows components that Obuntu for Windows natively replaces in Rust,
//! along with the exact AppX packages, Optional Capabilities (FODs), services,
//! processes, and disk caches to purge when removing what we replaced.

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct ReplacedComponent {
    pub id: &'static str,
    pub windows_component: &'static str,
    pub obuntu_replacement: &'static str,
    pub kill_processes: &'static [&'static str],
    pub remove_appx: &'static [&'static str],
    pub remove_capabilities: &'static [&'static str],
    pub disable_services: &'static [&'static str],
}

/// Complete catalog of Windows waste components that Obuntu replaces natively in Rust.
/// Every item here has a working lightweight Rust replacement (or user-selected browser)
/// AND never touches Windows Update, Defender, Firewall, BitLocker, Secure Boot, or Win32 `IFileDialog`.
pub const REPLACED_COMPONENTS: &[ReplacedComponent] = &[
    ReplacedComponent {
        id: "explorer-shell",
        windows_component: "Windows Explorer Desktop, Taskbar & Start Power Flyout (explorer.exe)",
        obuntu_replacement: "obuntu-win-shell.exe (24px Top Bar + 36px Dock + Alt+K Keys + Alt+Shift+E Power + Supervisor) + obuntu-win-wm.exe",
        kill_processes: &["explorer", "StartMenuExperienceHost", "ShellExperienceHost"],
        remove_appx: &[],
        remove_capabilities: &[],
        disable_services: &[],
    },
    ReplacedComponent {
        id: "explorer-files",
        windows_component: "Windows File Explorer & Thumbnail Cache",
        obuntu_replacement: "obuntu-win-files.exe (Native Rust Flea port)",
        kill_processes: &[],
        remove_appx: &[],
        remove_capabilities: &[],
        disable_services: &[],
    },
    ReplacedComponent {
        id: "windows-edge-browser",
        windows_component: "Microsoft Edge, EdgeUpdate, WebView2 bloat & legacy Internet Explorer",
        obuntu_replacement: "obuntu-win.exe browser (user-selected Zen / Brave / Firefox / LibreWolf / Chromium / Vivaldi; Edge purged once alternative is present)",
        kill_processes: &["msedge", "msedgewebview2", "MicrosoftEdgeUpdate"],
        remove_appx: &["Microsoft.MicrosoftEdge.Stable", "Microsoft.MicrosoftEdgeDevToolsClient"],
        remove_capabilities: &["Browser.InternetExplorer~~~~0.0.11.0"],
        disable_services: &["edgeupdate", "edgeupdatem", "MicrosoftEdgeElevationService"],
    },
    ReplacedComponent {
        id: "windows-search",
        windows_component: "Windows Search Indexer, SearchHost & Bing Search",
        obuntu_replacement: "obuntu-win-shell.exe --palette (Alt+Space) + obuntu-win-files.exe fuzzy filter",
        kill_processes: &["SearchHost", "SearchApp", "SearchIndexer"],
        remove_appx: &["Microsoft.BingSearch"],
        remove_capabilities: &[],
        disable_services: &["WSearch"],
    },
    ReplacedComponent {
        id: "windows-calculator",
        windows_component: "Windows Calculator UWP (Microsoft.WindowsCalculator)",
        obuntu_replacement: "obuntu-win-shell.exe --palette built-in =expr calculator",
        kill_processes: &["CalculatorApp"],
        remove_appx: &["Microsoft.WindowsCalculator"],
        remove_capabilities: &[],
        disable_services: &[],
    },
    ReplacedComponent {
        id: "windows-notes-editor",
        windows_component: "Windows Notepad UWP, Sticky Notes & WordPad",
        obuntu_replacement: "obuntu-win-shell.exe --notes (Alt+Shift+N lightweight Win32 editor & scratchpad)",
        kill_processes: &["Notepad"],
        remove_appx: &["Microsoft.WindowsNotepad", "Microsoft.MicrosoftStickyNotes"],
        remove_capabilities: &["Microsoft.Windows.WordPad~~~~0.0.1.0"],
        disable_services: &[],
    },
    ReplacedComponent {
        id: "windows-photos-paint",
        windows_component: "Windows Photos UWP & Paint UWP",
        obuntu_replacement: "obuntu-win-files.exe --view (lightweight native Win32/GDI+ image viewer)",
        kill_processes: &["PhotosApp", "PhotosService", "mspaint"],
        remove_appx: &["Microsoft.Windows.Photos", "Microsoft.Paint"],
        remove_capabilities: &[],
        disable_services: &[],
    },
    ReplacedComponent {
        id: "windows-widgets",
        windows_component: "Windows Widgets & WebView2 News Feed",
        obuntu_replacement: "obuntu-win-shell.exe native 24px GDI Top Bar (CPU/RAM/Battery/Volume/Clock)",
        kill_processes: &["Widgets", "WidgetService", "msedgewebview2"],
        remove_appx: &[
            "MicrosoftWindows.Client.WebExperience",
            "Microsoft.WidgetsPlatformRuntime",
            "Microsoft.BingNews",
            "Microsoft.BingWeather",
            "Microsoft.BingFinance",
            "Microsoft.BingSports",
        ],
        remove_capabilities: &[],
        disable_services: &[],
    },
    ReplacedComponent {
        id: "windows-clipboard-cloud",
        windows_component: "Windows Cloud Clipboard & TextInputHost",
        obuntu_replacement: "obuntu-win-shell.exe --clipboard (Alt+Shift+V RAM-only + offline secret redactor)",
        kill_processes: &["TextInputHost"],
        remove_appx: &[],
        remove_capabilities: &[],
        disable_services: &[],
    },
    ReplacedComponent {
        id: "windows-snipping-tool",
        windows_component: "Snipping Tool, CapturePicker & ScreenClippingHost",
        obuntu_replacement: "obuntu-win.exe capture (Alt+Shift+C RAM-only Win32 BitBlt clipboard capture)",
        kill_processes: &["ScreenClippingHost", "SnippingTool"],
        remove_appx: &["Microsoft.ScreenSketch", "Microsoft.Windows.CapturePicker"],
        remove_capabilities: &[],
        disable_services: &[],
    },
    ReplacedComponent {
        id: "windows-help-diagnostics",
        windows_component: "Windows Get Help, Feedback Hub, Tips, Quick Assist & Steps Recorder",
        obuntu_replacement: "obuntu-win.exe doctor + obuntu-win-shell.exe --cheatsheet (Alt+K)",
        kill_processes: &["QuickAssist", "psr"],
        remove_appx: &[
            "Microsoft.GetHelp",
            "Microsoft.Getstarted",
            "Microsoft.WindowsFeedbackHub",
            "MicrosoftCorporationII.QuickAssist",
            "Microsoft.Windows.NarratorQuickStart",
        ],
        remove_capabilities: &[
            "App.StepsRecorder~~~~0.0.1.0",
            "App.Support.QuickAssist~~~~0.0.1.0",
            "MathRecognizer~~~~0.0.1.0",
            "Media.WindowsMediaPlayer~~~~0.0.12.0",
        ],
        disable_services: &[],
    },
    ReplacedComponent {
        id: "windows-consumer-bloat",
        windows_component: "Copilot, AI Fabric, Recall, PhoneLink, CrossDevice, OneDrive consumer, Clipchamp, Consumer Teams, Ads/Spotlight, Media bloat",
        obuntu_replacement: "Obuntu local-first privacy & dev stack (security/update/Defender kept 100% intact)",
        kill_processes: &[
            "Copilot",
            "Cortana",
            "PhoneExperienceHost",
            "CrossDeviceService",
            "OneDrive",
            "GameBar",
            "GameBarFTServer",
        ],
        remove_appx: &[
            "Microsoft.Copilot",
            "Microsoft.Windows.Ai.Copilot.Provider",
            "Microsoft.Windows.AugLoop.CBS",
            "Microsoft.AIFabric.CBS.1.6",
            "MicrosoftWindows.Client.CoreAI",
            "Microsoft.StartExperiencesApp",
            "Microsoft.Windows.DevHome",
            "Microsoft.Windows.PeopleExperienceHost",
            "Microsoft.Windows.ContentDeliveryManager",
            "Microsoft.Windows.ParentalControls",
            "Microsoft.YourPhone",
            "MicrosoftWindows.CrossDevice",
            "Clipchamp.Clipchamp",
            "MicrosoftTeams",
            "MSTeams",
            "Microsoft.MicrosoftSolitaireCollection",
            "Microsoft.OutlookForWindows",
            "microsoft.windowscommunicationsapps",
            "Microsoft.MicrosoftOfficeHub",
            "Microsoft.DevHome",
            "Microsoft.People",
            "Microsoft.Todos",
            "Microsoft.WindowsMaps",
            "Microsoft.PowerAutomateDesktop",
            "MicrosoftCorporationII.MicrosoftFamily",
            "Microsoft.WindowsSoundRecorder",
            "Microsoft.WindowsAlarms",
            "Microsoft.ZuneMusic",
            "Microsoft.ZuneVideo",
        ],
        remove_capabilities: &[],
        disable_services: &[
            "DiagTrack",
            "dmwappushservice",
            "MapsBroker",
            "RetailDemo",
            "SysMain",
            "CDPSvc",
            "PcaSvc",
        ],
    },
];

/// Returns all unique AppX package names across `REPLACED_COMPONENTS` (excluding Edge,
/// which is gated by `purge-edge` verifying an alternative browser is installed).
pub fn all_replaced_appx() -> Vec<&'static str> {
    let mut out = Vec::new();
    for c in REPLACED_COMPONENTS {
        if c.id == "windows-edge-browser" {
            continue;
        }
        for &p in c.remove_appx {
            if !out.contains(&p) {
                out.push(p);
            }
        }
    }
    out
}

/// Returns all unique Windows Optional Capabilities across `REPLACED_COMPONENTS`.
pub fn all_replaced_capabilities() -> Vec<&'static str> {
    let mut out = Vec::new();
    for c in REPLACED_COMPONENTS {
        for &cap in c.remove_capabilities {
            if !out.contains(&cap) {
                out.push(cap);
            }
        }
    }
    out
}
