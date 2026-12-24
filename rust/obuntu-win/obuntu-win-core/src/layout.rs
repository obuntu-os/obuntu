//! Hyprland-parity Tiling Layout Engine (Dwindle + Master + Floating + 9 Workspaces)
//!
//! Pure geometry solver compiled & verified on Linux and driven live by Win32 HWNDs
//! in `obuntu-win-wm.exe`.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

pub const WORKSPACE_COUNT: u8 = 9;
pub const DEFAULT_TOP_BAR_HEIGHT: i32 = 24;
pub const DEFAULT_GAPS_IN: i32 = 4;
pub const DEFAULT_GAPS_OUT: i32 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub const fn center(&self) -> (i32, i32) {
        (self.x + self.width / 2, self.y + self.height / 2)
    }

    pub fn inset(&self, top: i32, right: i32, bottom: i32, left: i32) -> Self {
        Self {
            x: self.x + left,
            y: self.y + top,
            width: (self.width - left - right).max(1),
            height: (self.height - top - bottom).max(1),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LayoutMode {
    Dwindle,
    Master,
    Floating,
}

impl LayoutMode {
    pub fn next(self) -> Self {
        match self {
            Self::Dwindle => Self::Master,
            Self::Master => Self::Floating,
            Self::Floating => Self::Dwindle,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Dwindle => "Dwindle",
            Self::Master => "Master",
            Self::Floating => "Float",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LayoutConfig {
    pub gaps_in: i32,
    pub gaps_out: i32,
    pub top_bar_height: i32,
    /// Master split ratio in [0.25, 0.80] (default 0.55).
    pub master_ratio_pct: i32,
}

impl Default for LayoutConfig {
    fn default() -> Self {
        Self {
            gaps_in: DEFAULT_GAPS_IN,
            gaps_out: DEFAULT_GAPS_OUT,
            top_bar_height: DEFAULT_TOP_BAR_HEIGHT,
            master_ratio_pct: 55,
        }
    }
}

/// Computes Hyprland Dwindle (alternating horizontal/vertical spiral split) rectangles
/// for `windows` inside `work_area`.
pub fn solve_dwindle(windows: &[u64], work_area: Rect, cfg: LayoutConfig) -> Vec<(u64, Rect)> {
    if windows.is_empty() {
        return Vec::new();
    }
    let usable = work_area.inset(cfg.gaps_out, cfg.gaps_out, cfg.gaps_out, cfg.gaps_out);
    let mut out = Vec::with_capacity(windows.len());
    let mut rem = usable;

    for (idx, &wid) in windows.iter().enumerate() {
        let is_last = idx + 1 == windows.len();
        if is_last {
            out.push((wid, rem));
            break;
        }
        let split_horizontal = rem.width >= rem.height;
        if split_horizontal {
            let half = (rem.width - cfg.gaps_in) / 2;
            let left = Rect::new(rem.x, rem.y, half.max(1), rem.height);
            let next_x = rem.x + half + cfg.gaps_in;
            rem = Rect::new(next_x, rem.y, (rem.width - half - cfg.gaps_in).max(1), rem.height);
            out.push((wid, left));
        } else {
            let half = (rem.height - cfg.gaps_in) / 2;
            let top = Rect::new(rem.x, rem.y, rem.width, half.max(1));
            let next_y = rem.y + half + cfg.gaps_in;
            rem = Rect::new(rem.x, next_y, rem.width, (rem.height - half - cfg.gaps_in).max(1));
            out.push((wid, top));
        }
    }
    out
}

/// Computes Master-Stack tiling rectangles (1 primary master on left, stack on right).
pub fn solve_master(windows: &[u64], work_area: Rect, cfg: LayoutConfig) -> Vec<(u64, Rect)> {
    if windows.is_empty() {
        return Vec::new();
    }
    let usable = work_area.inset(cfg.gaps_out, cfg.gaps_out, cfg.gaps_out, cfg.gaps_out);
    if windows.len() == 1 {
        return vec![(windows[0], usable)];
    }

    let ratio = cfg.master_ratio_pct.clamp(25, 80);
    let master_w = ((usable.width - cfg.gaps_in) * ratio / 100).max(1);
    let stack_x = usable.x + master_w + cfg.gaps_in;
    let stack_w = (usable.width - master_w - cfg.gaps_in).max(1);

    let mut out = Vec::with_capacity(windows.len());
    out.push((windows[0], Rect::new(usable.x, usable.y, master_w, usable.height)));

    let stack = &windows[1..];
    let n = stack.len() as i32;
    let total_gap = cfg.gaps_in * (n - 1);
    let item_h = ((usable.height - total_gap) / n).max(1);

    for (i, &wid) in stack.iter().enumerate() {
        let y = usable.y + (i as i32) * (item_h + cfg.gaps_in);
        let h = if i + 1 == stack.len() {
            (usable.y + usable.height - y).max(1)
        } else {
            item_h
        };
        out.push((wid, Rect::new(stack_x, y, stack_w, h)));
    }
    out
}

/// Finds the nearest tiled neighbor in `direction` from `focused_id`.
pub fn find_neighbor(placements: &[(u64, Rect)], focused_id: u64, dir: Direction) -> Option<u64> {
    let (_, cur) = placements.iter().find(|(id, _)| *id == focused_id)?;
    let (cx, cy) = cur.center();

    let mut best: Option<(i64, u64)> = None;
    for &(id, r) in placements {
        if id == focused_id {
            continue;
        }
        let (rx, ry) = r.center();
        let dx = (rx - cx) as i64;
        let dy = (ry - cy) as i64;
        let valid = match dir {
            Direction::Left => dx < 0,
            Direction::Right => dx > 0,
            Direction::Up => dy < 0,
            Direction::Down => dy > 0,
        };
        if !valid {
            continue;
        }
        // Strongly prefer aligned windows along the primary axis
        let score = match dir {
            Direction::Left | Direction::Right => dx.abs() + dy.abs() * 3,
            Direction::Up | Direction::Down => dy.abs() + dx.abs() * 3,
        };
        if best.map_or(true, |(b_score, _)| score < b_score) {
            best = Some((score, id));
        }
    }
    best.map(|(_, id)| id)
}

/// Manages 9 virtual workspaces, scratchpad, floating/fullscreen flags, and layout state.
#[derive(Debug, Clone)]
pub struct WorkspaceManager {
    pub active_workspace: u8,
    pub layout: LayoutMode,
    pub config: LayoutConfig,
    pub workspaces: BTreeMap<u8, Vec<u64>>,
    pub scratchpad: Vec<u64>,
    pub scratchpad_visible: bool,
    pub floating: HashSet<u64>,
    pub fullscreen: Option<u64>,
    pub focused: Option<u64>,
    pub show_desktop: bool,
}

impl Default for WorkspaceManager {
    fn default() -> Self {
        let mut workspaces = BTreeMap::new();
        for ws in 1..=WORKSPACE_COUNT {
            workspaces.insert(ws, Vec::new());
        }
        Self {
            active_workspace: 1,
            layout: LayoutMode::Dwindle,
            config: LayoutConfig::default(),
            workspaces,
            scratchpad: Vec::new(),
            scratchpad_visible: false,
            floating: HashSet::new(),
            fullscreen: None,
            focused: None,
            show_desktop: false,
        }
    }
}

impl WorkspaceManager {
    pub fn add_window(&mut self, id: u64) {
        if self.find_window_workspace(id).is_some() {
            return;
        }
        if let Some(list) = self.workspaces.get_mut(&self.active_workspace) {
            list.push(id);
        }
        self.focused = Some(id);
    }

    pub fn remove_window(&mut self, id: u64) {
        for list in self.workspaces.values_mut() {
            list.retain(|&w| w != id);
        }
        self.scratchpad.retain(|&w| w != id);
        self.floating.remove(&id);
        if self.fullscreen == Some(id) {
            self.fullscreen = None;
        }
        if self.focused == Some(id) {
            self.focused = self
                .workspaces
                .get(&self.active_workspace)
                .and_then(|l| l.last().copied());
        }
    }

    pub fn send_to_scratchpad(&mut self, id: u64) {
        for list in self.workspaces.values_mut() {
            list.retain(|&w| w != id);
        }
        if !self.scratchpad.contains(&id) {
            self.scratchpad.push(id);
        }
        self.floating.insert(id);
        self.scratchpad_visible = false;
        if self.focused == Some(id) {
            self.focused = self
                .workspaces
                .get(&self.active_workspace)
                .and_then(|l| l.last().copied());
        }
    }

    pub fn toggle_scratchpad(&mut self) -> bool {
        if self.scratchpad.is_empty() {
            self.scratchpad_visible = false;
            return false;
        }
        self.scratchpad_visible = !self.scratchpad_visible;
        if self.scratchpad_visible {
            self.focused = self.scratchpad.last().copied();
        } else {
            self.focused = self
                .workspaces
                .get(&self.active_workspace)
                .and_then(|l| l.last().copied());
        }
        self.scratchpad_visible
    }

    pub fn resize_master(&mut self, delta_pct: i32) {
        self.config.master_ratio_pct = (self.config.master_ratio_pct + delta_pct).clamp(25, 80);
    }

    pub fn find_window_workspace(&self, id: u64) -> Option<u8> {
        for (&ws, list) in &self.workspaces {
            if list.contains(&id) {
                return Some(ws);
            }
        }
        None
    }

    pub fn switch_workspace(&mut self, target: u8) -> bool {
        if !(1..=WORKSPACE_COUNT).contains(&target) || target == self.active_workspace {
            return false;
        }
        self.active_workspace = target;
        self.fullscreen = None;
        self.show_desktop = false;
        self.focused = self
            .workspaces
            .get(&target)
            .and_then(|l| l.last().copied());
        true
    }

    pub fn move_window_to_workspace(&mut self, id: u64, target: u8) -> bool {
        if !(1..=WORKSPACE_COUNT).contains(&target) {
            return false;
        }
        if let Some(old_ws) = self.find_window_workspace(id) {
            if old_ws == target {
                return false;
            }
            if let Some(list) = self.workspaces.get_mut(&old_ws) {
                list.retain(|&w| w != id);
            }
        }
        if let Some(dst) = self.workspaces.get_mut(&target) {
            dst.push(id);
        }
        self.switch_workspace(target);
        self.focused = Some(id);
        true
    }

    pub fn toggle_floating(&mut self, id: u64) -> bool {
        if !self.floating.remove(&id) {
            self.floating.insert(id);
            true
        } else {
            false
        }
    }

    pub fn toggle_fullscreen(&mut self, id: u64) -> bool {
        if self.fullscreen == Some(id) {
            self.fullscreen = None;
            false
        } else {
            self.fullscreen = Some(id);
            true
        }
    }

    pub fn swap_windows(&mut self, a: u64, b: u64) -> bool {
        if let Some(list) = self.workspaces.get_mut(&self.active_workspace) {
            let pos_a = list.iter().position(|&w| w == a);
            let pos_b = list.iter().position(|&w| w == b);
            if let (Some(ia), Some(ib)) = (pos_a, pos_b) {
                list.swap(ia, ib);
                return true;
            }
        }
        false
    }

    pub fn active_tiled_windows(&self) -> Vec<u64> {
        self.workspaces
            .get(&self.active_workspace)
            .map(|list| {
                list.iter()
                    .copied()
                    .filter(|id| !self.floating.contains(id))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn solve_active(&self, work_area: Rect) -> Vec<(u64, Rect)> {
        if self.show_desktop {
            return Vec::new();
        }
        if let Some(fs_id) = self.fullscreen {
            if self.find_window_workspace(fs_id) == Some(self.active_workspace) {
                return vec![(fs_id, work_area)];
            }
        }
        let tiled = self.active_tiled_windows();
        match self.layout {
            LayoutMode::Dwindle => solve_dwindle(&tiled, work_area, self.config),
            LayoutMode::Master => solve_master(&tiled, work_area, self.config),
            LayoutMode::Floating => Vec::new(),
        }
    }

    pub fn active_workspace_windows(&self) -> Vec<u64> {
        let mut out = self
            .workspaces
            .get(&self.active_workspace)
            .cloned()
            .unwrap_or_default();
        if self.scratchpad_visible {
            out.extend(self.scratchpad.iter().copied());
        }
        out
    }

    pub fn hidden_workspace_windows(&self) -> Vec<u64> {
        let mut out = Vec::new();
        for (&ws, list) in &self.workspaces {
            if self.show_desktop || ws != self.active_workspace {
                out.extend(list.iter().copied());
            }
        }
        if self.show_desktop || !self.scratchpad_visible {
            out.extend(self.scratchpad.iter().copied());
        }
        out
    }
}
