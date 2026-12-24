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
/// Every item here has a working Rust replacement AND never touches Windows Update,
/// Defender, Firewall, BitLocker, Secure Boot, or Win32 `IFileDialog`.
pub const REPLACED_COMPONENTS: &[ReplacedComponent] = &[
    ReplacedComponent {
        id: "explorer-shell",
        windows_component: "Windows Explorer Desktop & Taskbar (explorer.exe)",
        obuntu_replacement: "obuntu-win-shell.exe (24px Top Bar + 36px Dock + Supervisor) + obuntu-win-wm.exe",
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
        id: "windows-search",
        windows_component: "Windows Search Indexer, SearchHost & Bing Search",
        obuntu_replacement: "obuntu-win-shell.exe --palette + obuntu-win-files.exe fuzzy filter",
        kill_processes: &["SearchHost", "SearchApp", "SearchIndexer"],
        remove_appx: &["Microsoft.BingSearch"],
        remove_capabilities: &[],
        disable_services: &["WSearch"],
    },
    ReplacedComponent {
        id: "windows-widgets",
        windows_component: "Windows Widgets & WebView2 News Feed",
        obuntu_replacement: "obuntu-win-shell.exe native 24px GDI Top Bar (CPU/RAM/Battery/Clock)",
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
        obuntu_replacement: "obuntu-win-shell.exe --clipboard (RAM-only + secret redactor)",
        kill_processes: &["TextInputHost"],
        remove_appx: &[],
        remove_capabilities: &[],
        disable_services: &[],
    },
    ReplacedComponent {
        id: "windows-snipping-tool",
        windows_component: "Snipping Tool & ScreenClippingHost",
        obuntu_replacement: "obuntu-win.exe capture (RAM-only Win32 BitBlt clipboard capture)",
        kill_processes: &["ScreenClippingHost", "SnippingTool"],
        remove_appx: &["Microsoft.ScreenSketch"],
        remove_capabilities: &[],
        disable_services: &[],
    },
    ReplacedComponent {
        id: "windows-legacy-fods",
        windows_component: "Legacy Windows Optional Capabilities (IE, StepsRecorder, QuickAssist, WordPad, MathRecognizer, Legacy WMP)",
        obuntu_replacement: "Obuntu native workflow + modern browser/editor choices",
        kill_processes: &["QuickAssist", "psr"],
        remove_appx: &["MicrosoftCorporationII.QuickAssist", "Microsoft.ZuneMusic", "Microsoft.ZuneVideo"],
        remove_capabilities: &[
            "Browser.InternetExplorer~~~~0.0.11.0",
            "MathRecognizer~~~~0.0.1.0",
            "App.StepsRecorder~~~~0.0.1.0",
            "App.Support.QuickAssist~~~~0.0.1.0",
            "Microsoft.Windows.WordPad~~~~0.0.1.0",
            "Media.WindowsMediaPlayer~~~~0.0.12.0",
        ],
        disable_services: &[],
    },
    ReplacedComponent {
        id: "windows-consumer-bloat",
        windows_component: "Copilot, Recall, PhoneLink, CrossDevice, OneDrive consumer, Clipchamp, Consumer Teams, Xbox overlays",
        obuntu_replacement: "Obuntu local-first privacy & dev stack",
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
            "Microsoft.StartExperiencesApp",
            "Microsoft.Windows.DevHome",
            "Microsoft.Windows.PeopleExperienceHost",
            "Microsoft.YourPhone",
            "MicrosoftWindows.CrossDevice",
            "Clipchamp.Clipchamp",
            "MicrosoftTeams",
            "MSTeams",
            "Microsoft.GetHelp",
            "Microsoft.Getstarted",
            "Microsoft.WindowsFeedbackHub",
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
            "Microsoft.MicrosoftStickyNotes",
            "Microsoft.WindowsSoundRecorder",
            "Microsoft.WindowsAlarms",
        ],
        remove_capabilities: &[],
        disable_services: &["DiagTrack", "dmwappushservice", "MapsBroker", "RetailDemo", "SysMain", "CDPSvc", "PcaSvc"],
    },
];

/// Returns all unique AppX package names across `REPLACED_COMPONENTS`.
pub fn all_replaced_appx() -> Vec<&'static str> {
    let mut out = Vec::new();
    for c in REPLACED_COMPONENTS {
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
