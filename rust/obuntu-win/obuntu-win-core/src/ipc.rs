//! Named-pipe JSON IPC protocol between `obuntu-win-wm`, `obuntu-win-shell`, and `obuntu-win`.

use crate::layout::LayoutMode;
use serde::{Deserialize, Serialize};

pub const WM_PIPE_NAME: &str = r"\\.\pipe\obuntu-win-wm";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkspaceInfo {
    pub id: u8,
    pub active: bool,
    pub window_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WindowInfo {
    pub hwnd: u64,
    pub title: String,
    pub workspace: u8,
    pub focused: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WmStateSnapshot {
    pub active_workspace: u8,
    pub layout: LayoutMode,
    pub focused_title: String,
    pub focused_hwnd: u64,
    pub managed_count: usize,
    pub theme_id: String,
    pub workspaces: Vec<WorkspaceInfo>,
    #[serde(default)]
    pub windows: Vec<WindowInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum WmCommand {
    GetState,
    FocusWorkspace { workspace: u8 },
    FocusWindow { hwnd: u64 },
    CycleLayout,
    ReloadTheme { theme_id: String },
    ToggleShowDesktop,
    Exit,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum WmResponse {
    Ok {
        #[serde(skip_serializing_if = "Option::is_none")]
        state: Option<WmStateSnapshot>,
    },
    Error {
        message: String,
    },
}

pub fn encode_line<T: Serialize>(msg: &T) -> Result<String, String> {
    let mut s = serde_json::to_string(msg).map_err(|e| format!("ipc encode: {e}"))?;
    s.push('\n');
    Ok(s)
}

pub fn decode_line<T: for<'de> Deserialize<'de>>(line: &str) -> Result<T, String> {
    serde_json::from_str(line.trim()).map_err(|e| format!("ipc decode: {e}"))
}
