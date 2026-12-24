//! Obuntu AI Control, Local MCP Protocol Types, Safety Gates, Audit Log,
//! and Complete Windows Built-In AI Removal Catalog.
//!
//! Mirrors Obuntu Linux's `obuntu-mcp` + `obuntu-computer` security-first design:
//! - Strictly opt-in (`policy.json`: `enabled`, `allow_mcp_control`, `allow_clipboard_read`)
//! - Single-owner control lock (`control.json`) with live Top Bar HUD indicator
//! - Instant human override (physical mouse yank, Esc, Alt+Shift+Escape, Top Bar `[Stop]` pill)
//! - Lock-screen safety guard (never types into a lock screen)
//! - Automatic PII/secret redaction on all MCP outputs & audit logs
//! - Complete removal of Windows built-in AI (Copilot, Recall, Click to Do, Paint Cocreator,
//!   Notepad AI Rewrite, Edge Copilot, AI Fabric/AugLoop/CoreAI/WorkloadManager/Cortana)
//!   while keeping Defender, Windows Update, Firewall, BitLocker & UAC 100% intact.

use crate::redact::redact_secrets;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AiPolicy {
    pub enabled: bool,
    pub allow_mcp_control: bool,
    pub allow_clipboard_read: bool,
    pub mouse_yank_override: bool,
    pub require_confirm_sensitive: bool,
    pub default_provider: String,
}

impl Default for AiPolicy {
    fn default() -> Self {
        Self {
            enabled: false,
            allow_mcp_control: false,
            allow_clipboard_read: false,
            mouse_yank_override: true,
            require_confirm_sensitive: true,
            default_provider: "auto".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct AiControlState {
    pub owner: Option<String>,
    pub pid: Option<u32>,
    pub paused: bool,
    pub aborted: bool,
    pub caption: String,
    pub last_cursor_x: Option<i32>,
    pub last_cursor_y: Option<i32>,
    pub updated_unix: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct WindowsAiRegPolicy {
    pub path: &'static str,
    pub name: &'static str,
    pub value: u32,
    pub description: &'static str,
}

/// Complete registry policy sweep disabling every built-in Windows AI feature
/// (Copilot, Recall, Click to Do, Paint Cocreator/GenerativeFill, Notepad AI,
/// Edge Copilot/Sidebar, Cortana, Bing/Semantic search, Input AI harvesting).
/// Zero security or Windows Update keys are touched.
pub const WINDOWS_AI_POLICIES: &[WindowsAiRegPolicy] = &[
    WindowsAiRegPolicy {
        path: r"HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsCopilot",
        name: "TurnOffWindowsCopilot",
        value: 1,
        description: "Disable Windows Copilot machine-wide",
    },
    WindowsAiRegPolicy {
        path: r"HKCU\Software\Policies\Microsoft\Windows\WindowsCopilot",
        name: "TurnOffWindowsCopilot",
        value: 1,
        description: "Disable Windows Copilot for current user",
    },
    WindowsAiRegPolicy {
        path: r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
        name: "ShowCopilotButton",
        value: 0,
        description: "Hide Copilot taskbar trigger",
    },
    WindowsAiRegPolicy {
        path: r"HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsAI",
        name: "DisableAIDataAnalysis",
        value: 1,
        description: "Disable Windows Recall AI snapshots machine-wide",
    },
    WindowsAiRegPolicy {
        path: r"HKCU\Software\Policies\Microsoft\Windows\WindowsAI",
        name: "DisableAIDataAnalysis",
        value: 1,
        description: "Disable Windows Recall AI snapshots per-user",
    },
    WindowsAiRegPolicy {
        path: r"HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsAI",
        name: "AllowRecallEnablement",
        value: 0,
        description: "Block Windows Recall feature enablement",
    },
    WindowsAiRegPolicy {
        path: r"HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsAI",
        name: "DisableClickToDo",
        value: 1,
        description: "Disable Windows Click to Do screen AI overlay",
    },
    WindowsAiRegPolicy {
        path: r"HKCU\Software\Policies\Microsoft\Windows\WindowsAI",
        name: "DisableClickToDo",
        value: 1,
        description: "Disable Windows Click to Do per-user",
    },
    WindowsAiRegPolicy {
        path: r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\Paint",
        name: "DisableCocreator",
        value: 1,
        description: "Disable Paint AI Cocreator",
    },
    WindowsAiRegPolicy {
        path: r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\Paint",
        name: "DisableGenerativeFill",
        value: 1,
        description: "Disable Paint AI Generative Fill",
    },
    WindowsAiRegPolicy {
        path: r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\Paint",
        name: "DisableImageCreator",
        value: 1,
        description: "Disable Paint AI Image Creator",
    },
    WindowsAiRegPolicy {
        path: r"HKLM\SOFTWARE\Policies\WindowsNotepad",
        name: "DisableAIFeatures",
        value: 1,
        description: "Disable Notepad AI Rewrite",
    },
    WindowsAiRegPolicy {
        path: r"HKCU\Software\Policies\WindowsNotepad",
        name: "DisableAIFeatures",
        value: 1,
        description: "Disable Notepad AI Rewrite per-user",
    },
    WindowsAiRegPolicy {
        path: r"HKLM\SOFTWARE\Policies\Microsoft\Edge",
        name: "HubsSidebarEnabled",
        value: 0,
        description: "Disable Edge Copilot sidebar",
    },
    WindowsAiRegPolicy {
        path: r"HKLM\SOFTWARE\Policies\Microsoft\Edge",
        name: "CopilotCDPPageContext",
        value: 0,
        description: "Stop Edge Copilot reading browser pages",
    },
    WindowsAiRegPolicy {
        path: r"HKLM\SOFTWARE\Policies\Microsoft\Edge",
        name: "CopilotPageContext",
        value: 0,
        description: "Disable Edge Copilot page context",
    },
    WindowsAiRegPolicy {
        path: r"HKLM\SOFTWARE\Policies\Microsoft\Edge",
        name: "DiscoverPageContextEnabled",
        value: 0,
        description: "Disable Edge Discover/AI page context",
    },
    WindowsAiRegPolicy {
        path: r"HKLM\SOFTWARE\Policies\Microsoft\Windows\Windows Search",
        name: "AllowCortana",
        value: 0,
        description: "Disable Cortana machine-wide",
    },
    WindowsAiRegPolicy {
        path: r"HKLM\SOFTWARE\Policies\Microsoft\Windows\Windows Search",
        name: "DisableWebSearch",
        value: 1,
        description: "Disable Bing/AI web search in Windows Search",
    },
    WindowsAiRegPolicy {
        path: r"HKCU\Software\Policies\Microsoft\InputPersonalization",
        name: "RestrictImplicitInkCollection",
        value: 1,
        description: "Stop implicit ink AI training collection",
    },
    WindowsAiRegPolicy {
        path: r"HKCU\Software\Policies\Microsoft\InputPersonalization",
        name: "RestrictImplicitTextCollection",
        value: 1,
        description: "Stop implicit typing AI training collection",
    },
    WindowsAiRegPolicy {
        path: r"HKCU\Software\Microsoft\InputPersonalization\TrainedDataStore",
        name: "HarvestContacts",
        value: 0,
        description: "Stop harvesting contacts for Microsoft AI",
    },
];

/// Every Windows built-in AI AppX / CBS package to remove when purging Microsoft's built-in AI.
pub const WINDOWS_AI_APPX_PACKAGES: &[&str] = &[
    "Microsoft.Copilot",
    "Microsoft.Windows.Ai.Copilot.Provider",
    "Microsoft.Windows.AugLoop.CBS",
    "Microsoft.AIFabric.CBS.1.6",
    "Microsoft.AIFabric.CBS",
    "MicrosoftWindows.Client.CoreAI",
    "MicrosoftWindows.Client.AIX",
    "Microsoft.Windows.WorkloadManager",
    "Microsoft.Windows.ShellAI",
    "Microsoft.549981C3F5F10", // Cortana
    "Microsoft.BingChat",
];

pub const WINDOWS_AI_PROCESSES: &[&str] = &[
    "Copilot",
    "Cortana",
    "ClickToDo",
    "WorkloadsSessionHost",
    "AIHost",
];

pub fn default_ai_dir() -> PathBuf {
    crate::theme::default_state_root().join("ai")
}

pub fn load_ai_policy(ai_dir: &Path) -> AiPolicy {
    let p = ai_dir.join("policy.json");
    std::fs::read_to_string(p)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_ai_policy(ai_dir: &Path, policy: &AiPolicy) -> Result<(), String> {
    std::fs::create_dir_all(ai_dir).map_err(|e| format!("mkdir {}: {e}", ai_dir.display()))?;
    let json = serde_json::to_string_pretty(policy).map_err(|e| e.to_string())?;
    std::fs::write(ai_dir.join("policy.json"), json).map_err(|e| e.to_string())
}

pub fn load_control_state(ai_dir: &Path) -> AiControlState {
    let p = ai_dir.join("control.json");
    std::fs::read_to_string(p)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_control_state(ai_dir: &Path, state: &AiControlState) -> Result<(), String> {
    std::fs::create_dir_all(ai_dir).map_err(|e| format!("mkdir {}: {e}", ai_dir.display()))?;
    let json = serde_json::to_string_pretty(state).map_err(|e| e.to_string())?;
    std::fs::write(ai_dir.join("control.json"), json).map_err(|e| e.to_string())
}

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Checks whether a computer-control action or typed string touches a sensitive surface
/// (passwords, destructive commands, payments, system boot/registry deletion).
pub fn detect_sensitive_action(action: &str, payload: &str) -> Option<&'static str> {
    let low = format!("{action} {payload}").to_ascii_lowercase();
    for (needle, reason) in [
        ("rm -rf", "destructive recursive delete"),
        ("remove-item -recurse", "destructive PowerShell recursive delete"),
        ("del /f", "forced file deletion"),
        ("format c:", "disk formatting"),
        ("bcdedit", "boot configuration modification"),
        ("reg delete", "registry key deletion"),
        ("net user", "account modification"),
        ("password", "password/credential entry"),
        ("passphrase", "passphrase entry"),
        ("credit card", "payment credential"),
        ("checkout", "payment/checkout submission"),
    ] {
        if low.contains(needle) {
            return Some(reason);
        }
    }
    None
}

/// Appends a PII/secret-redacted audit entry to `<ai_dir>/audit.jsonl`.
pub fn append_audit_entry(ai_dir: &Path, tool: &str, status: &str, detail: &str) {
    let _ = std::fs::create_dir_all(ai_dir);
    let (redacted_detail, _) = redact_secrets(detail);
    let entry = json!({
        "ts": now_unix(),
        "tool": tool,
        "status": status,
        "detail": redacted_detail,
    });
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(ai_dir.join("audit.jsonl"))
    {
        let _ = writeln!(f, "{}", entry);
    }
}

/// Canonical Obuntu MCP tool schemas (mirrors `overlay/usr/local/bin/obuntu-mcp`!).
pub fn mcp_tools_list(include_computer: bool) -> Vec<Value> {
    let mut tools = vec![
        json!({
            "name": "obuntu_system_health",
            "description": "Read-only Windows system health: RAM, CPU/process count, Explorer-free status, disk free GB, and Windows AI purge state.",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}
        }),
        json!({
            "name": "obuntu_security_audit",
            "description": "Read-only Cyber Essentials Plus, Windows Update, Defender, Firewall, UAC, and telemetry posture (PII-redacted).",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}
        }),
        json!({
            "name": "obuntu_hardware_info",
            "description": "Read-only hardware profile: OS build, RAM, logical CPUs, drives, and active Obuntu theme/browser.",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}
        }),
        json!({
            "name": "obuntu_snapshots_list",
            "description": "Read-only list of reversible Obuntu for Windows rollback snapshots.",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}
        }),
        json!({
            "name": "obuntu_ai_models",
            "description": "Read-only inventory of local & CLI AI providers/models (Ollama, Claude, Codex, Gemini, OpenCode) plus Windows built-in AI removal status.",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}
        }),
        json!({
            "name": "obuntu_state",
            "description": "Read-only Obuntu desktop state (active theme, workspace, layout, chosen browser, AI control policy & lock state).",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}
        }),
        json!({
            "name": "obuntu_plugins_list",
            "description": "Read-only list of portable Obuntu Top Bar & Palette plugins installed on this machine.",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}
        }),
        json!({
            "name": "obuntu_diagnose",
            "description": "Read-only AI crash & system diagnostic: checks Obuntu Top Bar/Dock/WM/watchdog health, recent redacted Windows Event Log errors, top RAM processes, security integrity, and Windows AI purge status.",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}
        }),
    ];

    if include_computer {
        tools.extend([
            json!({
                "name": "computer_observe",
                "description": "Observe the live Windows desktop semantically: returns screen size, active window, open windows, and numbered interactive Win32 controls (e1, e2, ...) with bounding boxes (PII-redacted).",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "include_clipboard": {"type": "boolean", "default": false}
                    },
                    "additionalProperties": false
                }
            }),
            json!({
                "name": "computer_click",
                "description": "Click a UI element by ID ('e4'), visible label, or 'x,y'. Respects policy gate, lock-screen guard, mouse-yank override & Top Bar Stop HUD.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "target": {"type": "string"},
                        "double": {"type": "boolean", "default": false},
                        "right": {"type": "boolean", "default": false},
                        "caption": {"type": "string"}
                    },
                    "required": ["target"],
                    "additionalProperties": false
                }
            }),
            json!({
                "name": "computer_hover",
                "description": "Move the cursor onto a UI element or 'x,y' without clicking.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "target": {"type": "string"},
                        "caption": {"type": "string"}
                    },
                    "required": ["target"],
                    "additionalProperties": false
                }
            }),
            json!({
                "name": "computer_drag",
                "description": "Drag from one target/coordinate to another.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "from_target": {"type": "string"},
                        "to_target": {"type": "string"},
                        "caption": {"type": "string"}
                    },
                    "required": ["from_target", "to_target"],
                    "additionalProperties": false
                }
            }),
            json!({
                "name": "computer_type",
                "description": "Type Unicode-safe text (optionally focusing target first and pressing Enter). Gates passwords and destructive commands.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "text": {"type": "string"},
                        "target": {"type": "string"},
                        "submit": {"type": "boolean", "default": false},
                        "caption": {"type": "string"}
                    },
                    "required": ["text"],
                    "additionalProperties": false
                }
            }),
            json!({
                "name": "computer_key",
                "description": "Send a keyboard chord such as 'Ctrl+L', 'Ctrl+S', 'Alt+Tab', 'Enter', 'Escape'.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "combo": {"type": "string"},
                        "caption": {"type": "string"}
                    },
                    "required": ["combo"],
                    "additionalProperties": false
                }
            }),
            json!({
                "name": "computer_scroll",
                "description": "Scroll vertically (up or down) by `amount` wheel steps.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "direction": {"type": "string", "enum": ["up", "down"]},
                        "amount": {"type": "integer", "minimum": 1, "maximum": 20, "default": 4}
                    },
                    "required": ["direction"],
                    "additionalProperties": false
                }
            }),
            json!({
                "name": "computer_focus_window",
                "description": "Focus a running window matching `query` via Obuntu WM or Win32.",
                "inputSchema": {
                    "type": "object",
                    "properties": {"query": {"type": "string"}},
                    "required": ["query"],
                    "additionalProperties": false
                }
            }),
            json!({
                "name": "computer_open_app",
                "description": "Launch a lightweight Obuntu or installed Windows app (e.g. 'files', 'notes', 'terminal', 'browser').",
                "inputSchema": {
                    "type": "object",
                    "properties": {"name": {"type": "string"}},
                    "required": ["name"],
                    "additionalProperties": false
                }
            }),
            json!({
                "name": "computer_open_url",
                "description": "Open an http/https URL in the user's chosen non-Edge Obuntu browser.",
                "inputSchema": {
                    "type": "object",
                    "properties": {"url": {"type": "string"}},
                    "required": ["url"],
                    "additionalProperties": false
                }
            }),
            json!({
                "name": "computer_stop",
                "description": "Release AI control and clear the Top Bar HUD indicator cleanly.",
                "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}
            }),
        ]);
    }
    tools
}

/// Generates ready-to-paste MCP client JSON configuration for Claude Code, Codex, T3 Code, Cursor, etc.
pub fn render_mcp_client_config(exe_path: &str, include_computer: bool) -> String {
    let server_name = if include_computer {
        "obuntu-computer"
    } else {
        "obuntu-local"
    };
    let args: Vec<&str> = if include_computer {
        vec!["mcp", "--computer"]
    } else {
        vec!["mcp"]
    };
    let cfg = json!({
        "mcpServers": {
            server_name: {
                "command": exe_path,
                "args": args
            }
        }
    });
    serde_json::to_string_pretty(&cfg).unwrap_or_else(|_| "{}".into())
}
