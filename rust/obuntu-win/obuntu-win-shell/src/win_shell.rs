//! Native Win32 GDI AppBar 24px Top Bar, Alt+Space Command Palette, and Explorer-Free Supervisor.
//! Zero WebView2, zero Chromium, zero .NET — ~4 MB idle RAM.

use obuntu_win_core::ai_control::{
    default_ai_dir, load_ai_policy, load_control_state, now_unix, render_mcp_client_config,
    save_ai_policy, save_control_state, AiControlState, AiPolicy,
};
use obuntu_win_core::browsers::resolve_preferred_browser;
use obuntu_win_core::ipc::{
    decode_line, encode_line, WindowInfo, WmCommand, WmResponse, WmStateSnapshot, WM_PIPE_NAME,
};
use obuntu_win_core::launcher::{
    builtin_palette_items, search_palette, PaletteAction, PaletteItem,
};
use obuntu_win_core::layout::{DEFAULT_TOP_BAR_HEIGHT, WORKSPACE_COUNT};
use obuntu_win_core::plugins::{
    default_plugins_dir, discover_plugins, parse_plugin_stdout, resolve_plugin_color,
};
use obuntu_win_core::redact::redact_secrets;
use obuntu_win_core::theme::{
    default_state_root, hex_to_colorref, load_active_theme, on_color, Theme, ThemeCatalog,
};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, FILETIME, HWND, INVALID_HANDLE_VALUE, LPARAM,
    LRESULT, RECT, SYSTEMTIME, WPARAM,
};
use windows_sys::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint, FillRect,
    InvalidateRect, SelectObject, SetBkMode, SetTextColor, DT_CENTER, DT_LEFT, DT_NOPREFIX,
    DT_RIGHT, DT_SINGLELINE, DT_VCENTER, FW_BOLD, FW_NORMAL, PAINTSTRUCT, TRANSPARENT,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_GENERIC_READ, FILE_GENERIC_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows_sys::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::Shutdown::LockWorkStation;
use windows_sys::Win32::System::SystemInformation::{
    GetLocalTime, GlobalMemoryStatusEx, MEMORYSTATUSEX,
};
use windows_sys::Win32::System::Threading::{
    CreateMutexW, GetSystemTimes, OpenProcess, TerminateProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_TERMINATE, PROCESS_VM_READ,
};
use windows_sys::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, keybd_event, KEYEVENTF_KEYUP, VK_CONTROL, VK_VOLUME_DOWN,
    VK_VOLUME_MUTE, VK_VOLUME_UP,
};
use windows_sys::Win32::UI::Shell::{
    SHAppBarMessage, ShellExecuteW, ABE_TOP, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS,
    APPBARDATA,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW,
    GetSystemMetrics, GetWindowTextLengthW, GetWindowTextW, KillTimer, LoadCursorW, MoveWindow,
    PostQuitMessage, RegisterClassW, SendMessageW, SetForegroundWindow, SetTimer, SetWindowPos,
    SetWindowTextW, ShowWindow, SystemParametersInfoW, TranslateMessage, HWND_TOPMOST, IDC_ARROW,
    MSG, SM_CXSCREEN, SM_CYSCREEN, SPIF_SENDCHANGE, SPI_SETWORKAREA, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_SHOWWINDOW, SW_SHOW, SW_SHOWNOACTIVATE, WM_CHAR, WM_CTLCOLOREDIT, WM_DESTROY,
    WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_PAINT, WM_SETFONT, WM_SIZE, WM_TIMER, WNDCLASSW,
    WS_CHILD, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_OVERLAPPEDWINDOW, WS_POPUP,
    WS_VISIBLE, WS_VSCROLL, WM_CLOSE, WM_SYSCOMMAND, SC_CLOSE,
};

const TIMER_REFRESH: usize = 1;
const CF_UNICODETEXT: u32 = 13;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn enable_dpi_awareness() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

fn reserve_os_workarea(screen_w: i32, screen_h: i32, top_h: i32, bottom_h: i32) {
    let mut rc = RECT {
        left: 0,
        top: top_h,
        right: screen_w,
        bottom: (screen_h - bottom_h).max(top_h + 200),
    };
    unsafe {
        SystemParametersInfoW(
            SPI_SETWORKAREA,
            0,
            &mut rc as *mut RECT as *mut _,
            SPIF_SENDCHANGE,
        );
    }
}

fn force_topmost_visible(hwnd: HWND, x: i32, y: i32, w: i32, h: i32) {
    unsafe {
        // Call ShowWindow twice so any inherited STARTUPINFO.wShowWindow=SW_HIDE is neutralized!
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            x,
            y,
            w,
            h,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        InvalidateRect(hwnd, std::ptr::null(), 1);
    }
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

fn sibling_exe(name: &str) -> PathBuf {
    if let Ok(cur) = std::env::current_exe() {
        if let Some(dir) = cur.parent() {
            let cand = dir.join(name);
            if cand.is_file() {
                return cand;
            }
        }
    }
    PathBuf::from(name)
}

fn send_wm_ipc(cmd: &WmCommand) -> Option<WmResponse> {
    let pipe_w = to_wide(WM_PIPE_NAME);
    let mut handle = INVALID_HANDLE_VALUE;
    for _ in 0..5 {
        handle = unsafe {
            CreateFileW(
                pipe_w.as_ptr(),
                FILE_GENERIC_READ | FILE_GENERIC_WRITE,
                0,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            )
        };
        if !handle.is_null() && handle != INVALID_HANDLE_VALUE {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return None;
    }
    let line = encode_line(cmd).ok()?;
    let mut written = 0u32;
    let ok_w = unsafe {
        WriteFile(
            handle,
            line.as_ptr(),
            line.len() as u32,
            &mut written,
            std::ptr::null_mut(),
        )
    };
    let mut resp = None;
    if ok_w != 0 {
        let mut buf = [0u8; 8192];
        let mut read_n = 0u32;
        let ok_r = unsafe {
            ReadFile(
                handle,
                buf.as_mut_ptr(),
                buf.len() as u32,
                &mut read_n,
                std::ptr::null_mut(),
            )
        };
        if ok_r != 0 && read_n > 0 {
            let s = String::from_utf8_lossy(&buf[..read_n as usize]);
            resp = decode_line::<WmResponse>(&s).ok();
        }
    }
    unsafe { CloseHandle(handle) };
    resp
}

fn query_memory_mb() -> (u64, u64, u32) {
    let mut mem: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    mem.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    if unsafe { GlobalMemoryStatusEx(&mut mem) } != 0 {
        let total = mem.ullTotalPhys / (1024 * 1024);
        let avail = mem.ullAvailPhys / (1024 * 1024);
        let used = total.saturating_sub(avail);
        return (used, total, mem.dwMemoryLoad);
    }
    (0, 0, 0)
}

fn format_clock() -> String {
    let mut st: SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut st) };
    let months = [
        "", "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let mon = months.get(st.wMonth as usize).copied().unwrap_or("");
    format!(
        "{:02}:{:02} · {} {}",
        st.wHour, st.wMinute, st.wDay, mon
    )
}

fn read_clipboard_text() -> String {
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return String::new();
        }
        let h = GetClipboardData(CF_UNICODETEXT);
        let mut out = String::new();
        if !h.is_null() {
            let ptr = GlobalLock(h) as *const u16;
            if !ptr.is_null() {
                let mut len = 0usize;
                while len < 65_536 && *ptr.add(len) != 0 {
                    len += 1;
                }
                let slice = std::slice::from_raw_parts(ptr, len);
                out = String::from_utf16_lossy(slice);
                GlobalUnlock(h);
            }
        }
        CloseClipboard();
        out
    }
}

fn wipe_clipboard() {
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) != 0 {
            EmptyClipboard();
            CloseClipboard();
        }
    }
}

fn send_volume_key(vk: u16) {
    unsafe {
        keybd_event(vk as u8, 0, 0, 0);
        keybd_event(vk as u8, 0, KEYEVENTF_KEYUP, 0);
    }
}

fn toggle_system_mute() {
    send_volume_key(VK_VOLUME_MUTE);
}

fn launch_chosen_browser() {
    let cur_dir = default_state_root().join("current");
    if let Some(b) = resolve_preferred_browser(&cur_dir) {
        let _ = Command::new(&b.exe_path).spawn();
    } else {
        let cli = sibling_exe("obuntu-win.exe");
        let _ = Command::new("powershell.exe")
            .args([
                "-NoExit",
                "-Command",
                &format!("& '{}' browser pick", cli.display()),
            ])
            .spawn();
    }
}

fn filetime_to_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}

fn sample_cpu_times() -> (u64, u64) {
    let mut idle: FILETIME = unsafe { std::mem::zeroed() };
    let mut kernel: FILETIME = unsafe { std::mem::zeroed() };
    let mut user: FILETIME = unsafe { std::mem::zeroed() };
    if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } != 0 {
        let i = filetime_to_u64(idle);
        let total = filetime_to_u64(kernel).saturating_add(filetime_to_u64(user));
        return (i, total);
    }
    (0, 0)
}

fn query_battery_label() -> Option<String> {
    let mut sps: SYSTEM_POWER_STATUS = unsafe { std::mem::zeroed() };
    if unsafe { GetSystemPowerStatus(&mut sps) } != 0 {
        if sps.BatteryLifePercent <= 100 && (sps.BatteryFlag & 128) == 0 {
            let chg = if sps.ACLineStatus == 1 { "+" } else { "" };
            return Some(format!("BAT {}%{}", sps.BatteryLifePercent, chg));
        }
    }
    None
}

fn copy_text_to_clipboard(text: &str) {
    let wide = to_wide(text);
    let bytes = wide.len() * 2;
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return;
        }
        EmptyClipboard();
        let hmem = GlobalAlloc(GMEM_MOVEABLE, bytes);
        if !hmem.is_null() {
            let ptr = GlobalLock(hmem) as *mut u16;
            if !ptr.is_null() {
                std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
                GlobalUnlock(hmem);
                SetClipboardData(CF_UNICODETEXT, hmem);
            }
        }
        CloseClipboard();
    }
}

fn make_font(height: i32, bold: bool) -> windows_sys::Win32::Graphics::Gdi::HFONT {
    let face = to_wide("Segoe UI");
    unsafe {
        CreateFontW(
            -height,
            0,
            0,
            0,
            if bold { FW_BOLD as i32 } else { FW_NORMAL as i32 },
            0,
            0,
            0,
            0,
            0,
            0,
            5, // CLEARTYPE_QUALITY
            0,
            face.as_ptr(),
        )
    }
}

// ============================================================================
// 1. 24px Native AppBar Top Bar
// ============================================================================

#[derive(Clone)]
struct PluginChip {
    id: String,
    slot: String,
    text: String,
    color_token: Option<String>,
    on_click: Option<String>,
    dir: PathBuf,
}

static PLUGIN_CHIPS: OnceLock<Mutex<Vec<PluginChip>>> = OnceLock::new();

fn spawn_plugin_worker() {
    let _ = PLUGIN_CHIPS.set(Mutex::new(Vec::new()));
    std::thread::spawn(|| {
        let mut last_run: HashMap<String, Instant> = HashMap::new();
        let mut cached: HashMap<String, PluginChip> = HashMap::new();
        loop {
            let dir = default_plugins_dir();
            let discovered = discover_plugins(&dir);
            let mut active_ids = Vec::new();
            for p in discovered {
                if !p.enabled {
                    continue;
                }
                let id = p.manifest.id.clone();
                active_ids.push(id.clone());
                let interval = p.manifest.effective_interval_ms();
                let due = match last_run.get(&id) {
                    None => true,
                    Some(prev) => interval > 0 && prev.elapsed() >= Duration::from_millis(interval),
                };
                if due {
                    last_run.insert(id.clone(), Instant::now());
                    let cmd_str = p.manifest.effective_command().trim().to_string();
                    let out = if cmd_str.is_empty() {
                        obuntu_win_core::plugins::PluginOutput {
                            text: p.manifest.name.clone(),
                            color: Some("muted".into()),
                            tooltip: None,
                            visible: true,
                            on_click: None,
                        }
                    } else {
                        Command::new("cmd.exe")
                            .args(["/C", &cmd_str])
                            .current_dir(&p.dir)
                            .creation_flags(CREATE_NO_WINDOW)
                            .stdin(std::process::Stdio::null())
                            .output()
                            .map(|o| parse_plugin_stdout(&String::from_utf8_lossy(&o.stdout)))
                            .unwrap_or(obuntu_win_core::plugins::PluginOutput {
                                text: String::new(),
                                color: None,
                                tooltip: None,
                                visible: false,
                                on_click: None,
                            })
                    };
                    if out.visible && !out.text.trim().is_empty() {
                        let click = out
                            .on_click
                            .or_else(|| p.manifest.effective_on_click().map(String::from));
                        cached.insert(
                            id.clone(),
                            PluginChip {
                                id,
                                slot: p.manifest.slot.clone(),
                                text: out.text.chars().take(28).collect(),
                                color_token: out.color,
                                on_click: click,
                                dir: p.dir.clone(),
                            },
                        );
                    } else {
                        cached.remove(&id);
                    }
                }
            }
            cached.retain(|k, _| active_ids.contains(k));
            let mut list: Vec<PluginChip> = cached.values().cloned().collect();
            list.sort_by(|a, b| a.id.cmp(&b.id));
            if let Some(lock) = PLUGIN_CHIPS.get() {
                if let Ok(mut guard) = lock.lock() {
                    *guard = list;
                }
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    });
}

struct BarState {
    theme: Theme,
    wm_state: Option<WmStateSnapshot>,
    cpu_pct: u32,
    prev_idle: u64,
    prev_total: u64,
    battery_label: Option<String>,
    used_ram_mb: u64,
    total_ram_mb: u64,
    ram_pct: u32,
    clock: String,
    ai_control: AiControlState,
    ws_hitboxes: Vec<(u8, RECT)>,
    plugin_hitboxes: Vec<(RECT, PathBuf, String)>,
    layout_box: RECT,
    menu_box: RECT,
    ai_box: RECT,
    perf_box: RECT,
    clip_box: RECT,
    shot_box: RECT,
    vol_box: RECT,
    vol_down_box: RECT,
    vol_up_box: RECT,
}

static BAR_STATE: OnceLock<Mutex<BarState>> = OnceLock::new();

fn refresh_bar_state() {
    let cur_dir = default_state_root().join("current");
    let theme = load_active_theme(Some(&cur_dir));
    let wm_state = match send_wm_ipc(&WmCommand::GetState) {
        Some(WmResponse::Ok { state }) => state,
        _ => None,
    };
    let (used, total, pct) = query_memory_mb();
    let (idle, tot) = sample_cpu_times();
    let bat = query_battery_label();
    let clock = format_clock();
    let ai_control = load_control_state(&default_ai_dir());
    if let Some(lock) = BAR_STATE.get() {
        if let Ok(mut st) = lock.lock() {
            let d_idle = idle.saturating_sub(st.prev_idle);
            let d_tot = tot.saturating_sub(st.prev_total);
            if d_tot > 0 {
                let busy = d_tot.saturating_sub(d_idle);
                st.cpu_pct = ((busy * 100) / d_tot).min(100) as u32;
            }
            st.prev_idle = idle;
            st.prev_total = tot;
            st.battery_label = bat;
            st.theme = theme;
            st.wm_state = wm_state;
            st.used_ram_mb = used;
            st.total_ram_mb = total;
            st.ram_pct = pct;
            st.clock = clock;
            st.ai_control = ai_control;
        }
    }
}

fn register_appbar(hwnd: HWND, width: i32, height: i32) {
    let mut abd: APPBARDATA = unsafe { std::mem::zeroed() };
    abd.cbSize = std::mem::size_of::<APPBARDATA>() as u32;
    abd.hWnd = hwnd;
    abd.uEdge = ABE_TOP;
    abd.rc = RECT {
        left: 0,
        top: 0,
        right: width,
        bottom: height,
    };
    unsafe {
        SHAppBarMessage(ABM_NEW, &mut abd);
        SHAppBarMessage(ABM_QUERYPOS, &mut abd);
        abd.rc.bottom = abd.rc.top + height;
        SHAppBarMessage(ABM_SETPOS, &mut abd);
    }
}

fn unregister_appbar(hwnd: HWND) {
    let mut abd: APPBARDATA = unsafe { std::mem::zeroed() };
    abd.cbSize = std::mem::size_of::<APPBARDATA>() as u32;
    abd.hWnd = hwnd;
    unsafe {
        SHAppBarMessage(ABM_REMOVE, &mut abd);
    }
}

fn point_in_rect(x: i32, y: i32, rc: &RECT) -> bool {
    x >= rc.left && x <= rc.right && y >= rc.top && y <= rc.bottom
}

unsafe extern "system" fn topbar_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_CLOSE => 0, // Protected shell surface: cannot be closed via Alt+F4 / WM_CLOSE
        WM_SYSCOMMAND if (wparam as u32 & 0xFFF0) == SC_CLOSE => 0,
        WM_TIMER => {
            refresh_bar_state();
            // Reinforce TOPMOST so fullscreen/Electron apps never bury our Top Bar
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_LBUTTONDOWN => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            let mut action = None;
            let mut plugin_click: Option<(PathBuf, String)> = None;
            let mut ai_active = false;
            if let Some(lock) = BAR_STATE.get() {
                if let Ok(st) = lock.lock() {
                    ai_active = st.ai_control.owner.is_some() && !st.ai_control.aborted;
                    if point_in_rect(x, y, &st.menu_box) {
                        action = Some(0u8);
                    } else if point_in_rect(x, y, &st.layout_box) {
                        action = Some(99u8);
                    } else if point_in_rect(x, y, &st.perf_box) {
                        action = Some(98u8);
                    } else if point_in_rect(x, y, &st.clip_box) {
                        action = Some(97u8);
                    } else if point_in_rect(x, y, &st.shot_box) {
                        action = Some(96u8);
                    } else if point_in_rect(x, y, &st.vol_box) {
                        action = Some(95u8);
                    } else if point_in_rect(x, y, &st.vol_down_box) {
                        action = Some(94u8);
                    } else if point_in_rect(x, y, &st.vol_up_box) {
                        action = Some(93u8);
                    } else if point_in_rect(x, y, &st.ai_box) {
                        action = Some(92u8);
                    } else {
                        for (rc, dir, cmd) in &st.plugin_hitboxes {
                            if point_in_rect(x, y, rc) {
                                plugin_click = Some((dir.clone(), cmd.clone()));
                                break;
                            }
                        }
                        if plugin_click.is_none() {
                            for (ws, rc) in &st.ws_hitboxes {
                                if point_in_rect(x, y, rc) {
                                    action = Some(*ws);
                                    break;
                                }
                            }
                        }
                    }
                }
            }
            if let Some((dir, cmd)) = plugin_click {
                let _ = Command::new("cmd.exe")
                    .args(["/C", &cmd])
                    .current_dir(dir)
                    .creation_flags(CREATE_NO_WINDOW)
                    .spawn();
                return 0;
            }
            match action {
                Some(0) => {
                    let _ = Command::new(sibling_exe("obuntu-win-shell.exe"))
                        .arg("--palette")
                        .spawn();
                }
                Some(92) => {
                    if ai_active {
                        // Instant one-click human Stop pill when an AI agent holds control!
                        let _ = Command::new(sibling_exe("obuntu-win.exe"))
                            .args(["ai", "stop"])
                            .creation_flags(CREATE_NO_WINDOW)
                            .spawn();
                    } else {
                        let _ = Command::new(sibling_exe("obuntu-win-shell.exe"))
                            .arg("--ai")
                            .spawn();
                    }
                }
                Some(93) => send_volume_key(VK_VOLUME_UP),
                Some(94) => send_volume_key(VK_VOLUME_DOWN),
                Some(95) => toggle_system_mute(),
                Some(96) => {
                    let _ = Command::new(sibling_exe("obuntu-win.exe"))
                        .arg("capture")
                        .spawn();
                }
                Some(97) => {
                    let _ = Command::new(sibling_exe("obuntu-win-shell.exe"))
                        .arg("--clipboard")
                        .spawn();
                }
                Some(98) => {
                    let _ = Command::new(sibling_exe("obuntu-win-shell.exe"))
                        .arg("--perf")
                        .spawn();
                }
                Some(99) => {
                    let _ = send_wm_ipc(&WmCommand::CycleLayout);
                    refresh_bar_state();
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
                Some(ws) => {
                    let _ = send_wm_ipc(&WmCommand::FocusWorkspace { workspace: ws });
                    refresh_bar_state();
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
                None => {}
            }
            0
        }
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut client = RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: DEFAULT_TOP_BAR_HEIGHT,
            };
            GetClientRect(hwnd, &mut client);

            if let Some(lock) = BAR_STATE.get() {
                if let Ok(mut st) = lock.lock() {
                    let c = st.theme.colors.clone();
                    let bg_brush = CreateSolidBrush(hex_to_colorref(&c.bg));
                    let surf_brush = CreateSolidBrush(hex_to_colorref(&c.surface));
                    let accent_brush = CreateSolidBrush(hex_to_colorref(&c.accent));
                    let border_brush = CreateSolidBrush(hex_to_colorref(&c.border));

                    FillRect(hdc, &client, bg_brush);
                    // 1px bottom border
                    let bottom_line = RECT {
                        left: 0,
                        top: client.bottom - 1,
                        right: client.right,
                        bottom: client.bottom,
                    };
                    FillRect(hdc, &bottom_line, border_brush);

                    SetBkMode(hdc, TRANSPARENT as i32);
                    let font_sm = make_font(12, false);
                    let font_bold = make_font(11, true);

                    // Left: OBUNTU button (opens command palette)
                    SelectObject(hdc, font_bold as _);
                    let menu_rc = RECT {
                        left: 8,
                        top: 3,
                        right: 70,
                        bottom: client.bottom - 3,
                    };
                    st.menu_box = menu_rc;
                    FillRect(hdc, &menu_rc, surf_brush);
                    SetTextColor(hdc, hex_to_colorref(&c.accent2));
                    let brand_w = to_wide("OBUNTU");
                    let mut menu_draw = menu_rc;
                    DrawTextW(
                        hdc,
                        brand_w.as_ptr(),
                        -1,
                        &mut menu_draw,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    );

                    // Workspace pills 1..9
                    st.ws_hitboxes.clear();
                    let active_ws = st.wm_state.as_ref().map_or(1, |w| w.active_workspace);
                    let mut x = 78;
                    for ws in 1..=WORKSPACE_COUNT {
                        let count = st
                            .wm_state
                            .as_ref()
                            .and_then(|w| w.workspaces.iter().find(|i| i.id == ws))
                            .map_or(0, |i| i.window_count);
                        if ws != active_ws && count == 0 && ws > 4 {
                            continue;
                        }
                        let pill = RECT {
                            left: x,
                            top: 3,
                            right: x + 22,
                            bottom: client.bottom - 3,
                        };
                        if ws == active_ws {
                            FillRect(hdc, &pill, accent_brush);
                            SetTextColor(hdc, hex_to_colorref(on_color(&c.accent)));
                        } else if count > 0 {
                            FillRect(hdc, &pill, surf_brush);
                            SetTextColor(hdc, hex_to_colorref(&c.fg));
                        } else {
                            SetTextColor(hdc, hex_to_colorref(&c.muted));
                        }
                        let label = to_wide(&ws.to_string());
                        let mut pdraw = pill;
                        DrawTextW(
                            hdc,
                            label.as_ptr(),
                            -1,
                            &mut pdraw,
                            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                        );
                        st.ws_hitboxes.push((ws, pill));
                        x += 26;
                    }

                    // Layout badge
                    let layout_label = st
                        .wm_state
                        .as_ref()
                        .map_or("Dwindle", |w| w.layout.label());
                    let layout_rc = RECT {
                        left: x + 4,
                        top: 3,
                        right: x + 64,
                        bottom: client.bottom - 3,
                    };
                    st.layout_box = layout_rc;
                    FillRect(hdc, &layout_rc, surf_brush);
                    SetTextColor(hdc, hex_to_colorref(&c.cyan));
                    let lw = to_wide(layout_label);
                    let mut ldraw = layout_rc;
                    DrawTextW(
                        hdc,
                        lw.as_ptr(),
                        -1,
                        &mut ldraw,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    );

                    // Center: focused window title
                    SelectObject(hdc, font_sm as _);
                    SetTextColor(hdc, hex_to_colorref(&c.muted));
                    let title = st
                        .wm_state
                        .as_ref()
                        .map_or("Desktop", |w| w.focused_title.as_str());
                    let center_rc = RECT {
                        left: client.right / 4,
                        top: 0,
                        right: (client.right * 3) / 4,
                        bottom: client.bottom - 1,
                    };
                    let title_w = to_wide(title);
                    let mut cdraw = center_rc;
                    DrawTextW(
                        hdc,
                        title_w.as_ptr(),
                        -1,
                        &mut cdraw,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    );

                    // Right: Quick chips [Shot] [Clip] [Perf] [Vol] + CPU/RAM/Battery + Clock
                    let mut rx = client.right - 8;
                    let clock_w = 104;
                    let clock_rc = RECT {
                        left: rx - clock_w,
                        top: 0,
                        right: rx,
                        bottom: client.bottom - 1,
                    };
                    SetTextColor(hdc, hex_to_colorref(&c.fg));
                    let cw = to_wide(&st.clock);
                    let mut c_draw = clock_rc;
                    DrawTextW(hdc, cw.as_ptr(), -1, &mut c_draw, DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
                    rx -= clock_w + 6;

                    if let Some(bat) = &st.battery_label {
                        let bw = 64;
                        let brc = RECT { left: rx - bw, top: 3, right: rx, bottom: client.bottom - 3 };
                        FillRect(hdc, &brc, surf_brush);
                        SetTextColor(hdc, hex_to_colorref(&c.green));
                        let b_w = to_wide(bat);
                        let mut b_d = brc;
                        DrawTextW(hdc, b_w.as_ptr(), -1, &mut b_d, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
                        rx -= bw + 4;
                    }

                    // Clickable CPU + RAM chip -> opens native Perf Overlay
                    let perf_label = format!("CPU {}% · RAM {}M", st.cpu_pct, st.used_ram_mb);
                    let perf_w = 136;
                    let perf_rc = RECT { left: rx - perf_w, top: 3, right: rx, bottom: client.bottom - 3 };
                    st.perf_box = perf_rc;
                    FillRect(hdc, &perf_rc, surf_brush);
                    SetTextColor(hdc, hex_to_colorref(&c.fg));
                    let pf_w = to_wide(&perf_label);
                    let mut pf_d = perf_rc;
                    DrawTextW(hdc, pf_w.as_ptr(), -1, &mut pf_d, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
                    rx -= perf_w + 4;

                    // Clickable [-] [Vol] [+] audio controls (replaces ShellExperienceHost volume flyout)
                    let vu_rc = RECT { left: rx - 18, top: 3, right: rx, bottom: client.bottom - 3 };
                    st.vol_up_box = vu_rc;
                    FillRect(hdc, &vu_rc, surf_brush);
                    SetTextColor(hdc, hex_to_colorref(&c.muted));
                    let vuw = to_wide("+");
                    let mut vud = vu_rc;
                    DrawTextW(hdc, vuw.as_ptr(), -1, &mut vud, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
                    rx -= 20;

                    let vol_rc = RECT { left: rx - 30, top: 3, right: rx, bottom: client.bottom - 3 };
                    st.vol_box = vol_rc;
                    FillRect(hdc, &vol_rc, surf_brush);
                    SetTextColor(hdc, hex_to_colorref(&c.muted));
                    let vw = to_wide("Vol");
                    let mut vd = vol_rc;
                    DrawTextW(hdc, vw.as_ptr(), -1, &mut vd, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
                    rx -= 32;

                    let vd_rc = RECT { left: rx - 18, top: 3, right: rx, bottom: client.bottom - 3 };
                    st.vol_down_box = vd_rc;
                    FillRect(hdc, &vd_rc, surf_brush);
                    SetTextColor(hdc, hex_to_colorref(&c.muted));
                    let vdw = to_wide("-");
                    let mut vdd = vd_rc;
                    DrawTextW(hdc, vdw.as_ptr(), -1, &mut vdd, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
                    rx -= 22;

                    // Clickable [Clip] privacy clipboard redactor
                    let clip_rc = RECT { left: rx - 38, top: 3, right: rx, bottom: client.bottom - 3 };
                    st.clip_box = clip_rc;
                    FillRect(hdc, &clip_rc, surf_brush);
                    SetTextColor(hdc, hex_to_colorref(&c.muted));
                    let clw = to_wide("Clip");
                    let mut cld = clip_rc;
                    DrawTextW(hdc, clw.as_ptr(), -1, &mut cld, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
                    rx -= 42;

                    // Clickable [Shot] RAM-only screenshot
                    let shot_rc = RECT { left: rx - 40, top: 3, right: rx, bottom: client.bottom - 3 };
                    st.shot_box = shot_rc;
                    FillRect(hdc, &shot_rc, surf_brush);
                    SetTextColor(hdc, hex_to_colorref(&c.muted));
                    let shw = to_wide("Shot");
                    let mut shd = shot_rc;
                    DrawTextW(hdc, shw.as_ptr(), -1, &mut shd, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
                    rx -= 44;

                    // Clickable [AI] or active [AI: <owner> | STOP] HUD pill
                    let ai_active = st.ai_control.owner.is_some() && !st.ai_control.aborted;
                    let ai_label = if ai_active {
                        let own = st.ai_control.owner.as_deref().unwrap_or("agent");
                        format!("AI: {} | STOP", own.chars().take(12).collect::<String>())
                    } else {
                        "AI".into()
                    };
                    let ai_w = if ai_active { 128 } else { 28 };
                    let ai_rc = RECT { left: rx - ai_w, top: 3, right: rx, bottom: client.bottom - 3 };
                    st.ai_box = ai_rc;
                    if ai_active {
                        FillRect(hdc, &ai_rc, accent_brush);
                        SetTextColor(hdc, hex_to_colorref(on_color(&c.accent)));
                    } else {
                        FillRect(hdc, &ai_rc, surf_brush);
                        SetTextColor(hdc, hex_to_colorref(&c.cyan));
                    }
                    let aiw = to_wide(&ai_label);
                    let mut aid = ai_rc;
                    DrawTextW(hdc, aiw.as_ptr(), -1, &mut aid, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
                    rx -= ai_w + 6;

                    // Portable Top Bar Plugins (auto-loaded from %LOCALAPPDATA%\Obuntu\plugins\)
                    st.plugin_hitboxes.clear();
                    let chips: Vec<PluginChip> = PLUGIN_CHIPS
                        .get()
                        .and_then(|l| l.lock().ok())
                        .map(|g| g.clone())
                        .unwrap_or_default();
                    let mut lx = layout_rc.right + 8;
                    for chip in chips {
                        let cw = ((chip.text.len() as i32) * 7 + 16).clamp(36, 180);
                        let chip_rc = if chip.slot == "left" {
                            if lx + cw > client.right / 2 - 40 {
                                continue;
                            }
                            let r = RECT { left: lx, top: 3, right: lx + cw, bottom: client.bottom - 3 };
                            lx += cw + 4;
                            r
                        } else {
                            if rx - cw < client.right / 2 + 40 {
                                continue;
                            }
                            let r = RECT { left: rx - cw, top: 3, right: rx, bottom: client.bottom - 3 };
                            rx -= cw + 4;
                            r
                        };
                        FillRect(hdc, &chip_rc, surf_brush);
                        let hex = resolve_plugin_color(chip.color_token.as_deref(), &c);
                        SetTextColor(hdc, hex_to_colorref(hex));
                        let pw = to_wide(&chip.text);
                        let mut pd = chip_rc;
                        DrawTextW(hdc, pw.as_ptr(), -1, &mut pd, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
                        if let Some(cmd) = chip.on_click {
                            st.plugin_hitboxes.push((chip_rc, chip.dir, cmd));
                        }
                    }

                    DeleteObject(font_sm as _);
                    DeleteObject(font_bold as _);
                    DeleteObject(bg_brush as _);
                    DeleteObject(surf_brush as _);
                    DeleteObject(accent_brush as _);
                    DeleteObject(border_brush as _);
                }
            }
            EndPaint(hwnd, &ps);
            0
        }
        WM_DESTROY => {
            KillTimer(hwnd, TIMER_REFRESH);
            unregister_appbar(hwnd);
            let sw = GetSystemMetrics(SM_CXSCREEN).max(800);
            let sh = GetSystemMetrics(SM_CYSCREEN).max(600);
            reserve_os_workarea(sw, sh, 0, 0);
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn run_topbar() -> Result<(), String> {
    let cur_dir = default_state_root().join("current");
    let theme = load_active_theme(Some(&cur_dir));
    let (used, total, pct) = query_memory_mb();
    let (idle0, tot0) = sample_cpu_times();
    let zero_rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    let _ = BAR_STATE.set(Mutex::new(BarState {
        theme,
        wm_state: None,
        cpu_pct: 0,
        prev_idle: idle0,
        prev_total: tot0,
        battery_label: query_battery_label(),
        used_ram_mb: used,
        total_ram_mb: total,
        ram_pct: pct,
        clock: format_clock(),
        ai_control: load_control_state(&default_ai_dir()),
        ws_hitboxes: Vec::new(),
        plugin_hitboxes: Vec::new(),
        layout_box: zero_rc,
        menu_box: zero_rc,
        ai_box: zero_rc,
        perf_box: zero_rc,
        clip_box: zero_rc,
        shot_box: zero_rc,
        vol_box: zero_rc,
        vol_down_box: zero_rc,
        vol_up_box: zero_rc,
    }));

    spawn_plugin_worker();

    let screen_w = unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(800);
    let screen_h = unsafe { GetSystemMetrics(SM_CYSCREEN) }.max(600);
    let bar_h = DEFAULT_TOP_BAR_HEIGHT.max(28);
    let hinst = unsafe { GetModuleHandleW(std::ptr::null()) };
    let class_name = to_wide("ObuntuTopBarClass");
    let wc = WNDCLASSW {
        lpfnWndProc: Some(topbar_wnd_proc),
        hInstance: hinst,
        hCursor: unsafe { LoadCursorW(std::ptr::null_mut(), IDC_ARROW) },
        lpszClassName: class_name.as_ptr(),
        ..unsafe { std::mem::zeroed() }
    };
    unsafe { RegisterClassW(&wc) };

    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name.as_ptr(),
            to_wide("Obuntu Top Bar").as_ptr(),
            WS_POPUP | WS_VISIBLE,
            0,
            0,
            screen_w,
            bar_h,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        )
    };
    if hwnd.is_null() {
        return Err("CreateWindowExW for top bar failed".into());
    }

    register_appbar(hwnd, screen_w, bar_h);
    // Directly reserve OS work area for both Top Bar & Bottom Dock even when explorer.exe is killed!
    reserve_os_workarea(screen_w, screen_h, bar_h, DOCK_HEIGHT + 4);
    refresh_bar_state();
    force_topmost_visible(hwnd, 0, 0, screen_w, bar_h);
    unsafe {
        SetTimer(hwnd, TIMER_REFRESH, 1000, None);
    }

    let mut msg: MSG = unsafe { std::mem::zeroed() };
    while unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) } > 0 {
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}


// ============================================================================
// 2. Native Alt+Space Command Palette (Fuzzy Apps + Actions + =Calc + Themes)
// ============================================================================

struct PaletteState {
    theme: Theme,
    query: String,
    all_items: Vec<PaletteItem>,
    filtered: Vec<PaletteItem>,
    selected: usize,
}

static PALETTE_STATE: OnceLock<Mutex<PaletteState>> = OnceLock::new();

fn scan_start_menu_shortcuts() -> Vec<PaletteItem> {
    let mut roots = Vec::new();
    if let Ok(pd) = std::env::var("ProgramData") {
        roots.push(PathBuf::from(pd).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    if let Ok(ad) = std::env::var("APPDATA") {
        roots.push(PathBuf::from(ad).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    let mut out = Vec::new();
    for root in roots {
        collect_lnk_recursive(&root, &mut out, 0);
    }
    out
}

fn collect_lnk_recursive(dir: &Path, out: &mut Vec<PaletteItem>, depth: usize) {
    if depth > 4 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_lnk_recursive(&path, out, depth + 1);
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .map_or(false, |e| e.eq_ignore_ascii_case("lnk"))
        {
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                if stem.to_ascii_lowercase().contains("uninstall") {
                    continue;
                }
                out.push(PaletteItem {
                    title: stem.to_string(),
                    subtitle: path.display().to_string(),
                    category: "App".into(),
                    action: PaletteAction::LaunchFile(path.display().to_string()),
                });
            }
        }
    }
}

fn execute_palette_action(action: &PaletteAction) {
    match action {
        PaletteAction::LaunchFile(path) => {
            let p_w = to_wide(path);
            let op_w = to_wide("open");
            unsafe {
                ShellExecuteW(
                    std::ptr::null_mut(),
                    op_w.as_ptr(),
                    p_w.as_ptr(),
                    std::ptr::null(),
                    std::ptr::null(),
                    SW_SHOW,
                );
            }
        }
        PaletteAction::SwitchTheme(id) => {
            if let Ok(cat) = ThemeCatalog::embedded() {
                if let Some(t) = cat.get(id) {
                    let cur = default_state_root().join("current");
                    let flea = std::env::var("APPDATA")
                        .ok()
                        .map(|a| PathBuf::from(a).join("flea"));
                    let _ = t.write_state_files(&cur, flea.as_deref());
                    let _ = send_wm_ipc(&WmCommand::ReloadTheme {
                        theme_id: id.clone(),
                    });
                }
            }
        }
        PaletteAction::CopyCalcResult(val) => {
            copy_text_to_clipboard(val);
        }
        PaletteAction::BuiltIn(cmd) => match cmd.as_str() {
            "browser" => {
                launch_chosen_browser();
            }
            "files" => {
                let _ = Command::new(sibling_exe("obuntu-win-files.exe")).spawn();
            }
            "notes" => {
                let _ = Command::new(sibling_exe("obuntu-win-shell.exe"))
                    .arg("--notes")
                    .spawn();
            }
            "terminal" => {
                if Command::new("wt.exe").spawn().is_err() {
                    let _ = Command::new("powershell.exe").arg("-NoLogo").spawn();
                }
            }
            "perf" | "taskmgr" => {
                let _ = Command::new(sibling_exe("obuntu-win-shell.exe"))
                    .arg("--perf")
                    .spawn();
            }
            "cheatsheet" => {
                let _ = Command::new(sibling_exe("obuntu-win-shell.exe"))
                    .arg("--cheatsheet")
                    .spawn();
            }
            "power" => {
                let _ = Command::new(sibling_exe("obuntu-win-shell.exe"))
                    .arg("--power")
                    .spawn();
            }
            "ai_control" => {
                let _ = Command::new(sibling_exe("obuntu-win-shell.exe"))
                    .arg("--ai")
                    .spawn();
            }
            "ai_diagnose" => {
                let cli = sibling_exe("obuntu-win.exe");
                let _ = Command::new("powershell.exe")
                    .args([
                        "-NoExit",
                        "-Command",
                        &format!("& '{}' ai diagnose", cli.display()),
                    ])
                    .spawn();
            }
            "purge_windows_ai" => {
                let cli = sibling_exe("obuntu-win.exe");
                let _ = Command::new("powershell.exe")
                    .args([
                        "-NoExit",
                        "-Command",
                        &format!("& '{}' ai purge-windows-ai", cli.display()),
                    ])
                    .spawn();
            }
            "plugins" => {
                let cli = sibling_exe("obuntu-win.exe");
                let _ = Command::new("powershell.exe")
                    .args([
                        "-NoExit",
                        "-Command",
                        &format!("& '{}' plugin list", cli.display()),
                    ])
                    .spawn();
            }
            "doctor" => {
                let cli = sibling_exe("obuntu-win.exe");
                let _ = Command::new("powershell.exe")
                    .args([
                        "-NoExit",
                        "-Command",
                        &format!("& '{}' doctor", cli.display()),
                    ])
                    .spawn();
            }
            "browser_pick" => {
                let cli = sibling_exe("obuntu-win.exe");
                let _ = Command::new("powershell.exe")
                    .args([
                        "-NoExit",
                        "-Command",
                        &format!("& '{}' browser pick", cli.display()),
                    ])
                    .spawn();
            }
            "clipboard" => {
                let _ = Command::new(sibling_exe("obuntu-win-shell.exe"))
                    .arg("--clipboard")
                    .spawn();
            }
            "capture" => {
                let _ = Command::new(sibling_exe("obuntu-win.exe"))
                    .arg("capture")
                    .spawn();
            }
            "switcher" => {
                let _ = Command::new(sibling_exe("obuntu-win-shell.exe"))
                    .arg("--switcher")
                    .spawn();
            }
            "trim_ram" => {
                let _ = Command::new(sibling_exe("obuntu-win.exe"))
                    .arg("trim-ram")
                    .spawn();
            }
            "purge_replaced" => {
                let cli = sibling_exe("obuntu-win.exe");
                let _ = Command::new("powershell.exe")
                    .args([
                        "-NoExit",
                        "-Command",
                        &format!("& '{}' purge-replaced", cli.display()),
                    ])
                    .spawn();
            }
            "audit" => {
                let cli = sibling_exe("obuntu-win.exe");
                let _ = Command::new("powershell.exe")
                    .args([
                        "-NoExit",
                        "-Command",
                        &format!("& '{}' audit", cli.display()),
                    ])
                    .spawn();
            }
            "cycle_layout" => {
                let _ = send_wm_ipc(&WmCommand::CycleLayout);
            }
            "restore_shell" => {
                let cli = sibling_exe("obuntu-win.exe");
                let _ = Command::new(cli).args(["shell", "restore"]).spawn();
            }
            "lock" => unsafe {
                LockWorkStation();
            },
            "logoff" => {
                let _ = Command::new("shutdown.exe").arg("/l").spawn();
            }
            "reboot" => {
                let _ = Command::new("shutdown.exe").args(["/r", "/t", "0"]).spawn();
            }
            "shutdown" => {
                let _ = Command::new("shutdown.exe").args(["/s", "/t", "0"]).spawn();
            }
            _ => {}
        },
    }
}

unsafe extern "system" fn palette_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_KILLFOCUS => {
            DestroyWindow(hwnd);
            0
        }
        WM_KEYDOWN => {
            let vk = wparam as u32;
            let mut should_close = false;
            let mut run_action = None;
            if let Some(lock) = PALETTE_STATE.get() {
                if let Ok(mut st) = lock.lock() {
                    match vk {
                        0x1B => should_close = true, // Escape
                        0x26 => st.selected = st.selected.saturating_sub(1), // Up
                        0x28 => {
                            if st.selected + 1 < st.filtered.len() {
                                st.selected += 1;
                            }
                        }
                        0x0D => {
                            if let Some(item) = st.filtered.get(st.selected) {
                                run_action = Some(item.action.clone());
                            }
                            should_close = true;
                        }
                        0x08 => {
                            st.query.pop();
                            st.filtered = search_palette(&st.query, &st.all_items, 9);
                            st.selected = 0;
                        }
                        _ => {}
                    }
                }
            }
            if let Some(act) = run_action {
                execute_palette_action(&act);
            }
            if should_close {
                DestroyWindow(hwnd);
            } else {
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            0
        }
        WM_CHAR => {
            if let Some(ch) = char::from_u32(wparam as u32) {
                if !ch.is_control() {
                    if let Some(lock) = PALETTE_STATE.get() {
                        if let Ok(mut st) = lock.lock() {
                            st.query.push(ch);
                            st.filtered = search_palette(&st.query, &st.all_items, 9);
                            st.selected = 0;
                        }
                    }
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
            }
            0
        }
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut rc = RECT {
                left: 0,
                top: 0,
                right: 620,
                bottom: 420,
            };
            GetClientRect(hwnd, &mut rc);

            if let Some(lock) = PALETTE_STATE.get() {
                if let Ok(st) = lock.lock() {
                    let c = &st.theme.colors;
                    let bg_brush = CreateSolidBrush(hex_to_colorref(&c.bg));
                    let surf_brush = CreateSolidBrush(hex_to_colorref(&c.surface));
                    let accent_brush = CreateSolidBrush(hex_to_colorref(&c.accent));
                    let border_brush = CreateSolidBrush(hex_to_colorref(&c.border));

                    FillRect(hdc, &rc, bg_brush);
                    SetBkMode(hdc, TRANSPARENT as i32);

                    let font_input = make_font(16, false);
                    let font_row = make_font(14, false);
                    let font_sub = make_font(11, false);

                    // Search bar
                    let search_rc = RECT {
                        left: 14,
                        top: 14,
                        right: rc.right - 14,
                        bottom: 50,
                    };
                    FillRect(hdc, &search_rc, surf_brush);
                    SelectObject(hdc, font_input as _);
                    let prompt = if st.query.is_empty() {
                        SetTextColor(hdc, hex_to_colorref(&c.muted));
                        "Search apps, themes, actions, or =calc..."
                    } else {
                        SetTextColor(hdc, hex_to_colorref(&c.fg));
                        st.query.as_str()
                    };
                    let mut p_rc = RECT {
                        left: search_rc.left + 12,
                        top: search_rc.top,
                        right: search_rc.right - 12,
                        bottom: search_rc.bottom,
                    };
                    let pw = to_wide(prompt);
                    DrawTextW(
                        hdc,
                        pw.as_ptr(),
                        -1,
                        &mut p_rc,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    );

                    // Divider
                    let div = RECT {
                        left: 14,
                        top: 58,
                        right: rc.right - 14,
                        bottom: 59,
                    };
                    FillRect(hdc, &div, border_brush);

                    // Result rows
                    let mut y = 66;
                    for (idx, item) in st.filtered.iter().enumerate() {
                        let row_rc = RECT {
                            left: 14,
                            top: y,
                            right: rc.right - 14,
                            bottom: y + 36,
                        };
                        let is_sel = idx == st.selected;
                        if is_sel {
                            FillRect(hdc, &row_rc, accent_brush);
                        }
                        SelectObject(hdc, font_row as _);
                        SetTextColor(
                            hdc,
                            hex_to_colorref(if is_sel {
                                on_color(&c.accent)
                            } else {
                                &c.fg
                            }),
                        );
                        let mut title_rc = RECT {
                            left: row_rc.left + 10,
                            top: row_rc.top,
                            right: row_rc.right - 90,
                            bottom: row_rc.bottom,
                        };
                        let tw = to_wide(&item.title);
                        DrawTextW(
                            hdc,
                            tw.as_ptr(),
                            -1,
                            &mut title_rc,
                            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                        );

                        SelectObject(hdc, font_sub as _);
                        SetTextColor(
                            hdc,
                            hex_to_colorref(if is_sel {
                                on_color(&c.accent)
                            } else {
                                &c.muted
                            }),
                        );
                        let mut cat_rc = RECT {
                            left: row_rc.right - 88,
                            top: row_rc.top,
                            right: row_rc.right - 10,
                            bottom: row_rc.bottom,
                        };
                        let cw = to_wide(&item.category);
                        DrawTextW(
                            hdc,
                            cw.as_ptr(),
                            -1,
                            &mut cat_rc,
                            DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                        );

                        y += 38;
                    }

                    DeleteObject(font_input as _);
                    DeleteObject(font_row as _);
                    DeleteObject(font_sub as _);
                    DeleteObject(bg_brush as _);
                    DeleteObject(surf_brush as _);
                    DeleteObject(accent_brush as _);
                    DeleteObject(border_brush as _);
                }
            }
            EndPaint(hwnd, &ps);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn run_palette() -> Result<(), String> {
    let cur_dir = default_state_root().join("current");
    let theme = load_active_theme(Some(&cur_dir));
    let mut all_items = builtin_palette_items();
    // Inject portable plugin palette actions from %LOCALAPPDATA%\Obuntu\plugins\
    for p in discover_plugins(&default_plugins_dir()) {
        if !p.enabled {
            continue;
        }
        for act in p.manifest.palette_actions {
            let cmd = act.effective_command().trim().to_string();
            if !cmd.is_empty() {
                all_items.push(PaletteItem {
                    title: act.title,
                    subtitle: if act.subtitle.is_empty() {
                        format!("Plugin '{}'", p.manifest.name)
                    } else {
                        act.subtitle
                    },
                    category: "Plugin".into(),
                    action: PaletteAction::LaunchFile(cmd),
                });
            }
        }
    }
    all_items.extend(scan_start_menu_shortcuts());
    let filtered = search_palette("", &all_items, 9);

    let _ = PALETTE_STATE.set(Mutex::new(PaletteState {
        theme: theme.clone(),
        query: String::new(),
        all_items,
        filtered,
        selected: 0,
    }));

    let screen_w = unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(800);
    let screen_h = unsafe { GetSystemMetrics(SM_CYSCREEN) }.max(600);
    let w = 620;
    let h = 420;
    let x = (screen_w - w) / 2;
    let y = (screen_h - h) / 3;

    let class_name = to_wide("ObuntuPaletteClass");
    let wc = WNDCLASSW {
        lpfnWndProc: Some(palette_wnd_proc),
        lpszClassName: class_name.as_ptr(),
        ..unsafe { std::mem::zeroed() }
    };
    unsafe { RegisterClassW(&wc) };

    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class_name.as_ptr(),
            to_wide("Obuntu Launcher").as_ptr(),
            WS_POPUP | WS_VISIBLE,
            x,
            y,
            w,
            h,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null(),
        )
    };
    if hwnd.is_null() {
        return Err("CreateWindowExW for command palette failed".into());
    }

    let corner = DWMWCP_ROUND as u32;
    let border = hex_to_colorref(&theme.colors.accent);
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            &corner as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR as u32,
            &border as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
    }

    let mut msg: MSG = unsafe { std::mem::zeroed() };
    while unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) } > 0 {
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}


// ============================================================================
// 3. Explorer-Free Shell Supervisor (HKCU\...\Winlogon\Shell)
// ============================================================================

pub fn run_supervisor() -> Result<(), String> {
    // Single-instance mutex so Winlogon + `obuntu-win apply` never spawn duplicate stacks
    let mutex_name = to_wide("Local\\ObuntuWinShellSupervisor");
    let _singleton = unsafe { CreateMutexW(std::ptr::null(), 1, mutex_name.as_ptr()) };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        return Ok(());
    }

    let wm_exe = sibling_exe("obuntu-win-wm.exe");
    let shell_exe = std::env::current_exe().unwrap_or_else(|_| sibling_exe("obuntu-win-shell.exe"));

    if !wm_exe.is_file() {
        let _ = Command::new("explorer.exe").spawn();
        return Err(format!("{} missing; fell back to explorer.exe", wm_exe.display()));
    }

    // Start the native Top Bar and Bottom Dock (monitored & auto-restarted below)
    let mut bar_child = Command::new(&shell_exe).spawn().ok();
    let mut dock_child = Command::new(&shell_exe).arg("--dock").spawn().ok();
    let mut crashes: Vec<Instant> = Vec::new();

    loop {
        let started_at = Instant::now();
        let mut wm_child = match Command::new(&wm_exe).spawn() {
            Ok(c) => c,
            Err(_) => {
                let _ = Command::new("explorer.exe").spawn();
                return Err("failed to spawn obuntu-win-wm.exe".into());
            }
        };

        let exit_status = loop {
            // Keep Top Bar & Bottom Dock alive even if one is accidentally closed
            if let Some(ref mut b) = bar_child {
                if matches!(b.try_wait(), Ok(Some(_))) {
                    bar_child = Command::new(&shell_exe).spawn().ok();
                }
            } else {
                bar_child = Command::new(&shell_exe).spawn().ok();
            }
            if let Some(ref mut d) = dock_child {
                if matches!(d.try_wait(), Ok(Some(_))) {
                    dock_child = Command::new(&shell_exe).arg("--dock").spawn().ok();
                }
            } else {
                dock_child = Command::new(&shell_exe).arg("--dock").spawn().ok();
            }

            match wm_child.try_wait() {
                Ok(Some(st)) => break Ok(st),
                Ok(None) => std::thread::sleep(Duration::from_millis(500)),
                Err(e) => break Err(e),
            }
        };

        // Code 42 = another WM instance already holds Local\ObuntuWinWmSingleton; keep bar/dock alive!
        if matches!(&exit_status, Ok(s) if s.code() == Some(42)) {
            std::thread::sleep(Duration::from_secs(2));
            continue;
        }
        let exit_ok = matches!(&exit_status, Ok(s) if s.success()) && started_at.elapsed() >= Duration::from_secs(2);
        if exit_ok {
            // Intentional WM exit (Alt+Shift+Q): cleanly launch explorer.exe so user isn't stranded
            if let Some(mut bar) = bar_child.take() {
                let _ = bar.kill();
            }
            if let Some(mut dock) = dock_child.take() {
                let _ = dock.kill();
            }
            let _ = Command::new("explorer.exe").spawn();
            return Ok(());
        }

        let now = Instant::now();
        crashes.retain(|t| now.duration_since(*t) < Duration::from_secs(30));
        crashes.push(now);
        if crashes.len() >= 3 {
            if let Some(mut bar) = bar_child.take() {
                let _ = bar.kill();
            }
            if let Some(mut dock) = dock_child.take() {
                let _ = dock.kill();
            }
            let _ = Command::new("explorer.exe").spawn();
            return Err("obuntu-win-wm crashed 3x in 30s; fell back to explorer.exe".into());
        }
        std::thread::sleep(Duration::from_millis(800));
    }
}

// ============================================================================
// 4. Native 36px Bottom Dock (Pinned Apps + Live Running Windows from WM IPC)
// ============================================================================

const DOCK_HEIGHT: i32 = 36;
const TIMER_DOCK_REFRESH: usize = 2;

enum DockClick {
    LaunchBrowser,
    LaunchTerminal,
    LaunchFiles,
    LaunchNotes,
    LaunchPalette,
    LaunchPerf,
    LaunchKeys,
    LaunchPower,
    FocusWindow(u64),
}

struct DockState {
    theme: Theme,
    wm_state: Option<WmStateSnapshot>,
    hitboxes: Vec<(RECT, DockClick)>,
}

static DOCK_STATE: OnceLock<Mutex<DockState>> = OnceLock::new();

fn refresh_dock_state() {
    let cur_dir = default_state_root().join("current");
    let theme = load_active_theme(Some(&cur_dir));
    let wm_state = match send_wm_ipc(&WmCommand::GetState) {
        Some(WmResponse::Ok { state }) => state,
        _ => None,
    };
    if let Some(lock) = DOCK_STATE.get() {
        if let Ok(mut st) = lock.lock() {
            st.theme = theme;
            st.wm_state = wm_state;
        }
    }
}

unsafe extern "system" fn dock_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_CLOSE => 0, // Protected shell surface: cannot be closed via Alt+F4 / WM_CLOSE
        WM_SYSCOMMAND if (wparam as u32 & 0xFFF0) == SC_CLOSE => 0,
        WM_TIMER => {
            refresh_dock_state();
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_LBUTTONDOWN => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            let mut action = None;
            if let Some(lock) = DOCK_STATE.get() {
                if let Ok(st) = lock.lock() {
                    for (rc, act) in &st.hitboxes {
                        if point_in_rect(x, y, rc) {
                            action = Some(match act {
                                DockClick::LaunchTerminal => 1u64,
                                DockClick::LaunchFiles => 2u64,
                                DockClick::LaunchPalette => 3u64,
                                DockClick::LaunchPerf => 4u64,
                                DockClick::LaunchBrowser => 5u64,
                                DockClick::LaunchNotes => 6u64,
                                DockClick::LaunchKeys => 7u64,
                                DockClick::LaunchPower => 8u64,
                                DockClick::FocusWindow(h) => 100 + *h,
                            });
                            break;
                        }
                    }
                }
            }
            match action {
                Some(1) => {
                    if Command::new("wt.exe").spawn().is_err() {
                        let _ = Command::new("powershell.exe").arg("-NoLogo").spawn();
                    }
                }
                Some(2) => {
                    let _ = Command::new(sibling_exe("obuntu-win-files.exe")).spawn();
                }
                Some(3) => {
                    let _ = Command::new(sibling_exe("obuntu-win-shell.exe"))
                        .arg("--palette")
                        .spawn();
                }
                Some(4) => {
                    let _ = Command::new(sibling_exe("obuntu-win-shell.exe"))
                        .arg("--perf")
                        .spawn();
                }
                Some(5) => {
                    launch_chosen_browser();
                }
                Some(6) => {
                    let _ = Command::new(sibling_exe("obuntu-win-shell.exe"))
                        .arg("--notes")
                        .spawn();
                }
                Some(7) => {
                    let _ = Command::new(sibling_exe("obuntu-win-shell.exe"))
                        .arg("--cheatsheet")
                        .spawn();
                }
                Some(8) => {
                    let _ = Command::new(sibling_exe("obuntu-win-shell.exe"))
                        .arg("--power")
                        .spawn();
                }
                Some(code) if code >= 100 => {
                    let _ = send_wm_ipc(&WmCommand::FocusWindow { hwnd: code - 100 });
                    refresh_dock_state();
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
                _ => {}
            }
            0
        }
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut rc = RECT {
                left: 0,
                top: 0,
                right: 640,
                bottom: DOCK_HEIGHT,
            };
            GetClientRect(hwnd, &mut rc);

            if let Some(lock) = DOCK_STATE.get() {
                if let Ok(mut st) = lock.lock() {
                    let c = st.theme.colors.clone();
                    let bg_brush = CreateSolidBrush(hex_to_colorref(&c.bg));
                    let surf_brush = CreateSolidBrush(hex_to_colorref(&c.surface));
                    let accent_brush = CreateSolidBrush(hex_to_colorref(&c.accent));
                    let border_brush = CreateSolidBrush(hex_to_colorref(&c.border));

                    FillRect(hdc, &rc, bg_brush);
                    // Top 1px border
                    let top_line = RECT {
                        left: 0,
                        top: 0,
                        right: rc.right,
                        bottom: 1,
                    };
                    FillRect(hdc, &top_line, border_brush);

                    SetBkMode(hdc, TRANSPARENT as i32);
                    let font = make_font(12, false);
                    let font_b = make_font(12, true);
                    st.hitboxes.clear();

                    let mut x = 10;
                    // Pinned launchers (100% native Obuntu Rust + user's chosen non-Edge browser)
                    for (label, click) in [
                        ("Menu", DockClick::LaunchPalette),
                        ("Web", DockClick::LaunchBrowser),
                        ("Files", DockClick::LaunchFiles),
                        ("Term", DockClick::LaunchTerminal),
                        ("Notes", DockClick::LaunchNotes),
                        ("Perf", DockClick::LaunchPerf),
                        ("Keys", DockClick::LaunchKeys),
                        ("Power", DockClick::LaunchPower),
                    ] {
                        let pill = RECT {
                            left: x,
                            top: 5,
                            right: x + 48,
                            bottom: DOCK_HEIGHT - 5,
                        };
                        FillRect(hdc, &pill, surf_brush);
                        SelectObject(hdc, font_b as _);
                        SetTextColor(hdc, hex_to_colorref(&c.accent2));
                        let lw = to_wide(label);
                        let mut pdraw = pill;
                        DrawTextW(
                            hdc,
                            lw.as_ptr(),
                            -1,
                            &mut pdraw,
                            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                        );
                        st.hitboxes.push((pill, click));
                        x += 53;
                    }

                    // Divider
                    let div = RECT {
                        left: x + 2,
                        top: 7,
                        right: x + 3,
                        bottom: DOCK_HEIGHT - 7,
                    };
                    FillRect(hdc, &div, border_brush);
                    x += 10;

                    // Running windows from WM IPC
                    SelectObject(hdc, font as _);
                    let wins = st
                        .wm_state
                        .as_ref()
                        .map(|w| w.windows.clone())
                        .unwrap_or_default();
                    for win in wins.into_iter().take(6) {
                        if x + 110 > rc.right - 8 {
                            break;
                        }
                        let pill = RECT {
                            left: x,
                            top: 5,
                            right: x + 108,
                            bottom: DOCK_HEIGHT - 5,
                        };
                        if win.focused {
                            FillRect(hdc, &pill, accent_brush);
                            SetTextColor(hdc, hex_to_colorref(on_color(&c.accent)));
                        } else {
                            FillRect(hdc, &pill, surf_brush);
                            SetTextColor(hdc, hex_to_colorref(&c.fg));
                        }
                        let short: String = win.title.chars().take(13).collect();
                        let label = format!("[{}] {}", win.workspace, short);
                        let lw = to_wide(&label);
                        let mut pdraw = RECT {
                            left: pill.left + 6,
                            top: pill.top,
                            right: pill.right - 4,
                            bottom: pill.bottom,
                        };
                        DrawTextW(
                            hdc,
                            lw.as_ptr(),
                            -1,
                            &mut pdraw,
                            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                        );
                        st.hitboxes.push((pill, DockClick::FocusWindow(win.hwnd)));
                        x += 114;
                    }

                    DeleteObject(font as _);
                    DeleteObject(font_b as _);
                    DeleteObject(bg_brush as _);
                    DeleteObject(surf_brush as _);
                    DeleteObject(accent_brush as _);
                    DeleteObject(border_brush as _);
                }
            }
            EndPaint(hwnd, &ps);
            0
        }
        WM_DESTROY => {
            KillTimer(hwnd, TIMER_DOCK_REFRESH);
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn run_dock() -> Result<(), String> {
    let cur_dir = default_state_root().join("current");
    let theme = load_active_theme(Some(&cur_dir));
    let _ = DOCK_STATE.set(Mutex::new(DockState {
        theme: theme.clone(),
        wm_state: None,
        hitboxes: Vec::new(),
    }));

    let screen_w = unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(800);
    let screen_h = unsafe { GetSystemMetrics(SM_CYSCREEN) }.max(600);
    let dock_w = (screen_w * 72 / 100).clamp(620, 1080);
    let dock_x = (screen_w - dock_w) / 2;
    let dock_y = screen_h - DOCK_HEIGHT - 4;
    let hinst = unsafe { GetModuleHandleW(std::ptr::null()) };

    let class_name = to_wide("ObuntuDockClass");
    let wc = WNDCLASSW {
        lpfnWndProc: Some(dock_wnd_proc),
        hInstance: hinst,
        hCursor: unsafe { LoadCursorW(std::ptr::null_mut(), IDC_ARROW) },
        lpszClassName: class_name.as_ptr(),
        ..unsafe { std::mem::zeroed() }
    };
    unsafe { RegisterClassW(&wc) };

    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name.as_ptr(),
            to_wide("Obuntu Dock").as_ptr(),
            WS_POPUP | WS_VISIBLE,
            dock_x,
            dock_y,
            dock_w,
            DOCK_HEIGHT,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        )
    };
    if hwnd.is_null() {
        return Err("CreateWindowExW for dock failed".into());
    }

    let corner = DWMWCP_ROUND as u32;
    let border = hex_to_colorref(&theme.colors.border);
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            &corner as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR as u32,
            &border as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );
        SetTimer(hwnd, TIMER_DOCK_REFRESH, 1000, None);
    }

    refresh_dock_state();
    force_topmost_visible(hwnd, dock_x, dock_y, dock_w, DOCK_HEIGHT);
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    while unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) } > 0 {
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}



// ============================================================================
// 5. Native Rust Performance & Process Killer Overlay (--perf, Alt+Shift+P)
// ============================================================================

struct ProcRow {
    pid: u32,
    name: String,
    ws_mb: u64,
}

struct PerfOverlayState {
    theme: Theme,
    rows: Vec<ProcRow>,
    selected: usize,
    status: String,
}

static PERF_STATE: OnceLock<Mutex<PerfOverlayState>> = OnceLock::new();

fn sample_top_processes(limit: usize) -> Vec<ProcRow> {
    let mut rows = Vec::new();
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap.is_null() || snap == INVALID_HANDLE_VALUE {
        return rows;
    }
    let mut pe: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    pe.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    if unsafe { Process32FirstW(snap, &mut pe) } != 0 {
        loop {
            let end = pe.szExeFile.iter().position(|&c| c == 0).unwrap_or(pe.szExeFile.len());
            let name = String::from_utf16_lossy(&pe.szExeFile[..end]);
            let h = unsafe {
                OpenProcess(
                    PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ,
                    0,
                    pe.th32ProcessID,
                )
            };
            let ws_mb = if !h.is_null() {
                let mut pmc: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
                pmc.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
                let mb = if unsafe { GetProcessMemoryInfo(h, &mut pmc, pmc.cb) } != 0 {
                    (pmc.WorkingSetSize as u64) / (1024 * 1024)
                } else {
                    0
                };
                unsafe { CloseHandle(h) };
                mb
            } else {
                0
            };
            if ws_mb > 0 {
                rows.push(ProcRow {
                    pid: pe.th32ProcessID,
                    name,
                    ws_mb,
                });
            }
            if unsafe { Process32NextW(snap, &mut pe) } == 0 {
                break;
            }
        }
    }
    unsafe { CloseHandle(snap) };
    rows.sort_by(|a, b| b.ws_mb.cmp(&a.ws_mb));
    rows.truncate(limit);
    rows
}

unsafe extern "system" fn perf_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_KILLFOCUS => {
            DestroyWindow(hwnd);
            0
        }
        WM_KEYDOWN => {
            let vk = wparam as u32;
            let mut close = false;
            if let Some(lock) = PERF_STATE.get() {
                if let Ok(mut st) = lock.lock() {
                    match vk {
                        0x1B => close = true,
                        0x26 => st.selected = st.selected.saturating_sub(1),
                        0x28 => {
                            if st.selected + 1 < st.rows.len() {
                                st.selected += 1;
                            }
                        }
                        0x4B | 0x2E => {
                            // K or Del -> terminate selected process
                            if let Some(row) = st.rows.get(st.selected) {
                                let pid = row.pid;
                                let name = row.name.clone();
                                let h = OpenProcess(PROCESS_TERMINATE, 0, pid);
                                if !h.is_null() {
                                    let ok = TerminateProcess(h, 0) != 0;
                                    CloseHandle(h);
                                    st.status = if ok {
                                        format!("Terminated {name} (PID {pid})")
                                    } else {
                                        format!("Access denied terminating {name}")
                                    };
                                }
                                st.rows = sample_top_processes(12);
                                st.selected = st.selected.min(st.rows.len().saturating_sub(1));
                            }
                        }
                        0x54 => {
                            // T -> trim RAM
                            let _ = Command::new(sibling_exe("obuntu-win.exe"))
                                .arg("trim-ram")
                                .output();
                            st.rows = sample_top_processes(12);
                            st.status = "Trimmed working sets (EmptyWorkingSet)".into();
                        }
                        0x52 => {
                            st.rows = sample_top_processes(12);
                            st.status = "Refreshed".into();
                        }
                        _ => {}
                    }
                }
            }
            if close {
                DestroyWindow(hwnd);
            } else {
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            0
        }
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut rc = RECT { left: 0, top: 0, right: 560, bottom: 420 };
            GetClientRect(hwnd, &mut rc);
            if let Some(lock) = PERF_STATE.get() {
                if let Ok(st) = lock.lock() {
                    let c = &st.theme.colors;
                    let bg = CreateSolidBrush(hex_to_colorref(&c.bg));
                    let surf = CreateSolidBrush(hex_to_colorref(&c.surface));
                    let acc = CreateSolidBrush(hex_to_colorref(&c.accent));
                    FillRect(hdc, &rc, bg);
                    SetBkMode(hdc, TRANSPARENT as i32);
                    let f_hdr = make_font(14, true);
                    let f_row = make_font(13, false);

                    let (used, total, pct) = query_memory_mb();
                    let hdr = format!("Obuntu Performance — RAM {used} / {total} MB ({pct}%)");
                    SelectObject(hdc, f_hdr as _);
                    SetTextColor(hdc, hex_to_colorref(&c.accent2));
                    let mut hrc = RECT { left: 14, top: 10, right: rc.right - 14, bottom: 34 };
                    let hw = to_wide(&hdr);
                    DrawTextW(hdc, hw.as_ptr(), -1, &mut hrc, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);

                    SelectObject(hdc, f_row as _);
                    let mut y = 42;
                    for (idx, row) in st.rows.iter().enumerate() {
                        let rrc = RECT { left: 14, top: y, right: rc.right - 14, bottom: y + 26 };
                        let sel = idx == st.selected;
                        FillRect(hdc, &rrc, if sel { acc } else { surf });
                        SetTextColor(hdc, hex_to_colorref(if sel { on_color(&c.accent) } else { &c.fg }));
                        let mut nrc = RECT { left: rrc.left + 8, top: rrc.top, right: rrc.right - 90, bottom: rrc.bottom };
                        let nw = to_wide(&format!("{} (PID {})", row.name, row.pid));
                        DrawTextW(hdc, nw.as_ptr(), -1, &mut nrc, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
                        let mut mrc = RECT { left: rrc.right - 88, top: rrc.top, right: rrc.right - 8, bottom: rrc.bottom };
                        let mw = to_wide(&format!("{} MB", row.ws_mb));
                        DrawTextW(hdc, mw.as_ptr(), -1, &mut mrc, DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
                        y += 28;
                    }

                    let mut frc = RECT { left: 14, top: rc.bottom - 28, right: rc.right - 14, bottom: rc.bottom - 6 };
                    SetTextColor(hdc, hex_to_colorref(&c.muted));
                    let fw = to_wide(&format!("{}  |  K/Del: Kill · T: Trim RAM · R: Refresh · Esc: Close", st.status));
                    DrawTextW(hdc, fw.as_ptr(), -1, &mut frc, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);

                    DeleteObject(f_hdr as _);
                    DeleteObject(f_row as _);
                    DeleteObject(bg as _);
                    DeleteObject(surf as _);
                    DeleteObject(acc as _);
                }
            }
            EndPaint(hwnd, &ps);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn run_perf_overlay() -> Result<(), String> {
    let cur_dir = default_state_root().join("current");
    let theme = load_active_theme(Some(&cur_dir));
    let _ = PERF_STATE.set(Mutex::new(PerfOverlayState {
        theme: theme.clone(),
        rows: sample_top_processes(12),
        selected: 0,
        status: "Top RAM processes".into(),
    }));
    run_centered_popup("ObuntuPerfClass", "Obuntu Performance", 560, 420, perf_wnd_proc, &theme)
}

// ============================================================================
// 6. Native RAM-Only Clipboard Privacy & Secret Redactor (--clipboard, Alt+Shift+V)
// ============================================================================

struct ClipState {
    theme: Theme,
    raw: String,
    redacted: String,
    secret_count: usize,
    status: String,
}

static CLIP_STATE: OnceLock<Mutex<ClipState>> = OnceLock::new();

unsafe extern "system" fn clip_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_KILLFOCUS => {
            DestroyWindow(hwnd);
            0
        }
        WM_KEYDOWN => {
            let vk = wparam as u32;
            let mut close = false;
            if let Some(lock) = CLIP_STATE.get() {
                if let Ok(mut st) = lock.lock() {
                    match vk {
                        0x1B => close = true,
                        0x52 => {
                            // R -> redact clipboard in-place
                            copy_text_to_clipboard(&st.redacted);
                            st.raw = st.redacted.clone();
                            st.secret_count = 0;
                            st.status = "Clipboard redacted in RAM".into();
                        }
                        0x57 => {
                            // W -> wipe clipboard
                            wipe_clipboard();
                            st.raw.clear();
                            st.redacted.clear();
                            st.secret_count = 0;
                            st.status = "Clipboard wiped".into();
                        }
                        _ => {}
                    }
                }
            }
            if close {
                DestroyWindow(hwnd);
            } else {
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            0
        }
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut rc = RECT { left: 0, top: 0, right: 560, bottom: 240 };
            GetClientRect(hwnd, &mut rc);
            if let Some(lock) = CLIP_STATE.get() {
                if let Ok(st) = lock.lock() {
                    let c = &st.theme.colors;
                    let bg = CreateSolidBrush(hex_to_colorref(&c.bg));
                    let surf = CreateSolidBrush(hex_to_colorref(&c.surface));
                    FillRect(hdc, &rc, bg);
                    SetBkMode(hdc, TRANSPARENT as i32);
                    let f_hdr = make_font(14, true);
                    let f_txt = make_font(13, false);

                    SelectObject(hdc, f_hdr as _);
                    SetTextColor(hdc, hex_to_colorref(if st.secret_count > 0 { &c.red } else { &c.accent2 }));
                    let hdr = if st.secret_count > 0 {
                        format!("Obuntu Clipboard (RAM-only) — {} secret(s) detected!", st.secret_count)
                    } else {
                        "Obuntu Clipboard (RAM-only, Cloud Sync OFF)".into()
                    };
                    let mut hrc = RECT { left: 14, top: 12, right: rc.right - 14, bottom: 36 };
                    let hw = to_wide(&hdr);
                    DrawTextW(hdc, hw.as_ptr(), -1, &mut hrc, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);

                    let box_rc = RECT { left: 14, top: 44, right: rc.right - 14, bottom: rc.bottom - 44 };
                    FillRect(hdc, &box_rc, surf);
                    SelectObject(hdc, f_txt as _);
                    SetTextColor(hdc, hex_to_colorref(&c.fg));
                    let preview: String = if st.redacted.is_empty() {
                        "(clipboard is empty or holds image data)".into()
                    } else {
                        st.redacted.chars().take(180).collect()
                    };
                    let mut prc = RECT { left: box_rc.left + 10, top: box_rc.top + 10, right: box_rc.right - 10, bottom: box_rc.bottom - 10 };
                    let pw = to_wide(&preview);
                    DrawTextW(hdc, pw.as_ptr(), -1, &mut prc, DT_LEFT | DT_NOPREFIX);

                    SetTextColor(hdc, hex_to_colorref(&c.muted));
                    let mut frc = RECT { left: 14, top: rc.bottom - 30, right: rc.right - 14, bottom: rc.bottom - 8 };
                    let fw = to_wide(&format!("{}  |  R: Redact Secrets · W: Wipe · Esc: Close", st.status));
                    DrawTextW(hdc, fw.as_ptr(), -1, &mut frc, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);

                    DeleteObject(f_hdr as _);
                    DeleteObject(f_txt as _);
                    DeleteObject(bg as _);
                    DeleteObject(surf as _);
                }
            }
            EndPaint(hwnd, &ps);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn run_clipboard_overlay() -> Result<(), String> {
    let cur_dir = default_state_root().join("current");
    let theme = load_active_theme(Some(&cur_dir));
    let raw = read_clipboard_text();
    let (redacted, count) = redact_secrets(&raw);
    let _ = CLIP_STATE.set(Mutex::new(ClipState {
        theme: theme.clone(),
        raw,
        redacted,
        secret_count: count,
        status: "Ready".into(),
    }));
    run_centered_popup("ObuntuClipClass", "Obuntu Clipboard", 560, 240, clip_wnd_proc, &theme)
}

// ============================================================================
// 7. Native Window Switcher Overlay across Workspaces 1-9 (--switcher, Alt+`)
// ============================================================================

struct SwitcherState {
    theme: Theme,
    windows: Vec<WindowInfo>,
    selected: usize,
}

static SWITCHER_STATE: OnceLock<Mutex<SwitcherState>> = OnceLock::new();

unsafe extern "system" fn switcher_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_KILLFOCUS => {
            DestroyWindow(hwnd);
            0
        }
        WM_KEYDOWN => {
            let vk = wparam as u32;
            let mut close = false;
            let mut focus_target = None;
            if let Some(lock) = SWITCHER_STATE.get() {
                if let Ok(mut st) = lock.lock() {
                    match vk {
                        0x1B => close = true,
                        0x26 => st.selected = st.selected.saturating_sub(1),
                        0x28 | 0x09 => {
                            if !st.windows.is_empty() {
                                st.selected = (st.selected + 1) % st.windows.len();
                            }
                        }
                        0x0D => {
                            focus_target = st.windows.get(st.selected).map(|w| w.hwnd);
                            close = true;
                        }
                        _ => {}
                    }
                }
            }
            if let Some(h) = focus_target {
                let _ = send_wm_ipc(&WmCommand::FocusWindow { hwnd: h });
            }
            if close {
                DestroyWindow(hwnd);
            } else {
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            0
        }
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut rc = RECT { left: 0, top: 0, right: 540, bottom: 360 };
            GetClientRect(hwnd, &mut rc);
            if let Some(lock) = SWITCHER_STATE.get() {
                if let Ok(st) = lock.lock() {
                    let c = &st.theme.colors;
                    let bg = CreateSolidBrush(hex_to_colorref(&c.bg));
                    let surf = CreateSolidBrush(hex_to_colorref(&c.surface));
                    let acc = CreateSolidBrush(hex_to_colorref(&c.accent));
                    FillRect(hdc, &rc, bg);
                    SetBkMode(hdc, TRANSPARENT as i32);
                    let f_hdr = make_font(14, true);
                    let f_row = make_font(13, false);

                    SelectObject(hdc, f_hdr as _);
                    SetTextColor(hdc, hex_to_colorref(&c.accent2));
                    let mut hrc = RECT { left: 14, top: 10, right: rc.right - 14, bottom: 34 };
                    let hw = to_wide("Obuntu Window Switcher (Workspaces 1-9)");
                    DrawTextW(hdc, hw.as_ptr(), -1, &mut hrc, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);

                    SelectObject(hdc, f_row as _);
                    let mut y = 42;
                    for (idx, w) in st.windows.iter().take(9).enumerate() {
                        let rrc = RECT { left: 14, top: y, right: rc.right - 14, bottom: y + 30 };
                        let sel = idx == st.selected;
                        FillRect(hdc, &rrc, if sel { acc } else { surf });
                        SetTextColor(hdc, hex_to_colorref(if sel { on_color(&c.accent) } else { &c.fg }));
                        let mut trc = RECT { left: rrc.left + 10, top: rrc.top, right: rrc.right - 10, bottom: rrc.bottom };
                        let tw = to_wide(&format!("[WS {}]  {}", w.workspace, w.title));
                        DrawTextW(hdc, tw.as_ptr(), -1, &mut trc, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
                        y += 32;
                    }

                    DeleteObject(f_hdr as _);
                    DeleteObject(f_row as _);
                    DeleteObject(bg as _);
                    DeleteObject(surf as _);
                    DeleteObject(acc as _);
                }
            }
            EndPaint(hwnd, &ps);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn run_switcher_overlay() -> Result<(), String> {
    let cur_dir = default_state_root().join("current");
    let theme = load_active_theme(Some(&cur_dir));
    let windows = match send_wm_ipc(&WmCommand::GetState) {
        Some(WmResponse::Ok { state: Some(s) }) => s.windows,
        _ => Vec::new(),
    };
    let _ = SWITCHER_STATE.set(Mutex::new(SwitcherState {
        theme: theme.clone(),
        windows,
        selected: 0,
    }));
    run_centered_popup("ObuntuSwitcherClass", "Obuntu Switcher", 540, 360, switcher_wnd_proc, &theme)
}

fn run_centered_popup(
    class_str: &str,
    title_str: &str,
    w: i32,
    h: i32,
    proc_fn: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
    theme: &Theme,
) -> Result<(), String> {
    let screen_w = unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(800);
    let screen_h = unsafe { GetSystemMetrics(SM_CYSCREEN) }.max(600);
    let x = (screen_w - w) / 2;
    let y = (screen_h - h) / 3;

    let class_name = to_wide(class_str);
    let wc = WNDCLASSW {
        lpfnWndProc: Some(proc_fn),
        lpszClassName: class_name.as_ptr(),
        ..unsafe { std::mem::zeroed() }
    };
    unsafe { RegisterClassW(&wc) };

    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class_name.as_ptr(),
            to_wide(title_str).as_ptr(),
            WS_POPUP | WS_VISIBLE,
            x,
            y,
            w,
            h,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null(),
        )
    };
    if hwnd.is_null() {
        return Err(format!("CreateWindowExW for {class_str} failed"));
    }

    let corner = DWMWCP_ROUND as u32;
    let border = hex_to_colorref(&theme.colors.accent);
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            &corner as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR as u32,
            &border as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
    }

    let mut msg: MSG = unsafe { std::mem::zeroed() };
    while unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) } > 0 {
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}

// ============================================================================
// 8. Native Notes & Scratchpad (Replaces Windows Notepad, Sticky Notes & WordPad)
// ============================================================================

struct NotesState {
    theme: Theme,
    path: PathBuf,
    edit_hwnd: HWND,
    bg_brush: windows_sys::Win32::Graphics::Gdi::HBRUSH,
    status: String,
}

unsafe impl Send for NotesState {}

static NOTES_STATE: OnceLock<Mutex<NotesState>> = OnceLock::new();

fn save_notes_now(hwnd: HWND) {
    let Some(lock) = NOTES_STATE.get() else { return };
    if let Ok(mut st) = lock.lock() {
        let len = unsafe { GetWindowTextLengthW(st.edit_hwnd) }.max(0) as usize;
        let mut buf = vec![0u16; len + 1];
        unsafe { GetWindowTextW(st.edit_hwnd, buf.as_mut_ptr(), (len + 1) as i32) };
        let text = String::from_utf16_lossy(&buf[..len]).replace("\r\n", "\n");
        if let Some(parent) = st.path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match std::fs::write(&st.path, text.as_bytes()) {
            Ok(_) => st.status = format!("Saved {} ({} bytes)", st.path.display(), text.len()),
            Err(e) => st.status = format!("Save failed: {e}"),
        }
        let title = to_wide(&format!("Obuntu Notes — {}", st.path.display()));
        unsafe { SetWindowTextW(hwnd, title.as_ptr()) };
        unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
    }
}

unsafe extern "system" fn notes_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_SIZE => {
            let w = (lparam & 0xFFFF) as i32;
            let h = ((lparam >> 16) & 0xFFFF) as i32;
            if let Some(lock) = NOTES_STATE.get() {
                if let Ok(st) = lock.lock() {
                    if !st.edit_hwnd.is_null() {
                        MoveWindow(st.edit_hwnd, 12, 12, (w - 24).max(100), (h - 46).max(60), 1);
                    }
                }
            }
            0
        }
        WM_CTLCOLOREDIT => {
            let hdc = wparam as windows_sys::Win32::Graphics::Gdi::HDC;
            if let Some(lock) = NOTES_STATE.get() {
                if let Ok(st) = lock.lock() {
                    SetTextColor(hdc, hex_to_colorref(&st.theme.colors.fg));
                    windows_sys::Win32::Graphics::Gdi::SetBkColor(
                        hdc,
                        hex_to_colorref(&st.theme.colors.surface),
                    );
                    return st.bg_brush as LRESULT;
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_KEYDOWN => {
            let vk = wparam as u32;
            let ctrl = (GetKeyState(VK_CONTROL as i32) as u16 & 0x8000) != 0;
            if ctrl && vk == b'S' as u32 {
                save_notes_now(hwnd);
                return 0;
            }
            if vk == 0x1B {
                save_notes_now(hwnd);
                DestroyWindow(hwnd);
                return 0;
            }
            0
        }
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut rc = RECT { left: 0, top: 0, right: 760, bottom: 520 };
            GetClientRect(hwnd, &mut rc);
            if let Some(lock) = NOTES_STATE.get() {
                if let Ok(st) = lock.lock() {
                    let bg = CreateSolidBrush(hex_to_colorref(&st.theme.colors.bg));
                    FillRect(hdc, &rc, bg);
                    DeleteObject(bg as _);
                    let f = make_font(12, false);
                    SelectObject(hdc, f as _);
                    SetBkMode(hdc, TRANSPARENT as i32);
                    SetTextColor(hdc, hex_to_colorref(&st.theme.colors.muted));
                    let mut bar = RECT {
                        left: 12,
                        top: rc.bottom - 26,
                        right: rc.right - 12,
                        bottom: rc.bottom - 4,
                    };
                    let msg_w = to_wide(&format!("{}   |   Ctrl+S: Save · Esc: Save & Close", st.status));
                    DrawTextW(hdc, msg_w.as_ptr(), -1, &mut bar, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
                    DeleteObject(f as _);
                }
            }
            EndPaint(hwnd, &ps);
            0
        }
        WM_DESTROY => {
            save_notes_now(hwnd);
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn run_notes_overlay(file: Option<PathBuf>) -> Result<(), String> {
    let cur_dir = default_state_root().join("current");
    let theme = load_active_theme(Some(&cur_dir));
    let path = file.unwrap_or_else(|| default_state_root().join("notes.md"));
    let initial = std::fs::read_to_string(&path)
        .unwrap_or_else(|_| "# Obuntu Scratchpad\n\nWrite quick notes here — auto-saved locally.\n".into())
        .replace('\n', "\r\n");

    let bg_brush = unsafe { CreateSolidBrush(hex_to_colorref(&theme.colors.surface)) };
    let _ = NOTES_STATE.set(Mutex::new(NotesState {
        theme: theme.clone(),
        path: path.clone(),
        edit_hwnd: std::ptr::null_mut(),
        bg_brush,
        status: format!("Editing {}", path.display()),
    }));

    let class_name = to_wide("ObuntuNotesClass");
    let wc = WNDCLASSW {
        lpfnWndProc: Some(notes_wnd_proc),
        lpszClassName: class_name.as_ptr(),
        ..unsafe { std::mem::zeroed() }
    };
    unsafe { RegisterClassW(&wc) };

    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class_name.as_ptr(),
            to_wide(&format!("Obuntu Notes — {}", path.display())).as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            180,
            100,
            760,
            520,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null(),
        )
    };
    if hwnd.is_null() {
        return Err("CreateWindowExW for notes failed".into());
    }

    const ES_MULTILINE: u32 = 0x0004;
    const ES_AUTOVSCROLL: u32 = 0x0040;
    const ES_WANTRETURN: u32 = 0x1000;
    let edit = unsafe {
        CreateWindowExW(
            0,
            to_wide("EDIT").as_ptr(),
            to_wide(&initial).as_ptr(),
            WS_CHILD | WS_VISIBLE | WS_VSCROLL | ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN,
            12,
            12,
            736,
            468,
            hwnd,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null(),
        )
    };
    let mono = unsafe {
        CreateFontW(
            -15,
            0,
            0,
            0,
            FW_NORMAL as i32,
            0,
            0,
            0,
            0,
            0,
            0,
            5,
            0,
            to_wide("Consolas").as_ptr(),
        )
    };
    unsafe {
        SendMessageW(edit, WM_SETFONT, mono as WPARAM, 1);
        SetFocus(edit);
    }
    if let Some(lock) = NOTES_STATE.get() {
        if let Ok(mut st) = lock.lock() {
            st.edit_hwnd = edit;
        }
    }

    let corner = DWMWCP_ROUND as u32;
    let border = hex_to_colorref(&theme.colors.accent);
    unsafe {
        DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE as u32, &corner as *const u32 as *const _, std::mem::size_of::<u32>() as u32);
        DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR as u32, &border as *const u32 as *const _, std::mem::size_of::<u32>() as u32);
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
    }

    let mut msg: MSG = unsafe { std::mem::zeroed() };
    while unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) } > 0 {
        // Intercept Ctrl+S / Esc even while EDIT control holds keyboard focus
        if msg.message == WM_KEYDOWN {
            let vk = msg.wParam as u32;
            let ctrl = unsafe { (GetKeyState(VK_CONTROL as i32) as u16 & 0x8000) != 0 };
            if ctrl && vk == b'S' as u32 {
                save_notes_now(hwnd);
                continue;
            }
            if vk == 0x1B {
                unsafe { DestroyWindow(hwnd) };
                continue;
            }
        }
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    unsafe {
        DeleteObject(mono as _);
        DeleteObject(bg_brush as _);
    }
    Ok(())
}

// ============================================================================
// 9. Native Shortcut Cheat Sheet (Alt+F1 — Replaces Windows Tips)
// ============================================================================

static CHEAT_THEME: OnceLock<Theme> = OnceLock::new();

const SHORTCUT_ROWS: &[(&str, &str)] = &[
    ("Alt + Space", "Command Palette, 27 Themes & =calc"),
    ("Alt + B", "Launch Chosen Web Browser (non-Edge)"),
    ("Alt + E", "Open Obuntu Flea File Manager & Image Viewer"),
    ("Alt + Enter", "Open Terminal"),
    ("Alt + Shift + N", "Obuntu Notes & Scratchpad (replaces Notepad)"),
    ("Alt + Shift + P", "Performance & Process Killer (replaces TaskMgr)"),
    ("Alt + Shift + V", "Clipboard Privacy & Offline Secret Redactor"),
    ("Alt + Shift + C", "RAM-Only Screenshot (replaces Snipping Tool)"),
    ("Alt + `", "Window Switcher across Workspaces 1–9"),
    ("Alt + 1..9 / Shift+1..9", "Switch Workspace / Move Window to Workspace"),
    ("Alt + H/J/K/L or Arrows", "Focus Window (Shift to Swap Tile)"),
    ("Alt + T / F / Shift+L", "Toggle Float / Fullscreen / Cycle Layout"),
    ("Alt + S / Shift + S", "Toggle Scratchpad / Send to Scratchpad"),
    ("Alt + - / =", "Shrink / Grow Master Split Ratio"),
    ("Alt + W / Q", "Close Focused Window"),
    ("Alt + Shift + E", "Power & Session Menu (Lock / Sleep / Restore)"),
];

unsafe extern "system" fn cheat_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_KILLFOCUS => {
            DestroyWindow(hwnd);
            0
        }
        WM_KEYDOWN => {
            if wparam as u32 == 0x1B || wparam as u32 == 0x0D || wparam as u32 == 0x20 {
                DestroyWindow(hwnd);
            }
            0
        }
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut rc = RECT { left: 0, top: 0, right: 640, bottom: 520 };
            GetClientRect(hwnd, &mut rc);
            if let Some(theme) = CHEAT_THEME.get() {
                let c = &theme.colors;
                let bg = CreateSolidBrush(hex_to_colorref(&c.bg));
                let surf = CreateSolidBrush(hex_to_colorref(&c.surface));
                FillRect(hdc, &rc, bg);
                SetBkMode(hdc, TRANSPARENT as i32);

                let f_hdr = make_font(15, true);
                let f_key = make_font(12, true);
                let f_desc = make_font(12, false);

                SelectObject(hdc, f_hdr as _);
                SetTextColor(hdc, hex_to_colorref(&c.accent2));
                let mut hrc = RECT { left: 18, top: 12, right: rc.right - 18, bottom: 38 };
                let hw = to_wide("Obuntu for Windows — Shortcut Cheat Sheet  (Esc to close)");
                DrawTextW(hdc, hw.as_ptr(), -1, &mut hrc, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);

                let mut y = 46;
                for (idx, (key, desc)) in SHORTCUT_ROWS.iter().enumerate() {
                    let row = RECT { left: 16, top: y, right: rc.right - 16, bottom: y + 26 };
                    if idx % 2 == 0 {
                        FillRect(hdc, &row, surf);
                    }
                    SelectObject(hdc, f_key as _);
                    SetTextColor(hdc, hex_to_colorref(&c.cyan));
                    let mut krc = RECT { left: row.left + 8, top: row.top, right: row.left + 210, bottom: row.bottom };
                    let kw = to_wide(key);
                    DrawTextW(hdc, kw.as_ptr(), -1, &mut krc, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);

                    SelectObject(hdc, f_desc as _);
                    SetTextColor(hdc, hex_to_colorref(&c.fg));
                    let mut drc = RECT { left: row.left + 214, top: row.top, right: row.right - 8, bottom: row.bottom };
                    let dw = to_wide(desc);
                    DrawTextW(hdc, dw.as_ptr(), -1, &mut drc, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
                    y += 28;
                }

                DeleteObject(f_hdr as _);
                DeleteObject(f_key as _);
                DeleteObject(f_desc as _);
                DeleteObject(bg as _);
                DeleteObject(surf as _);
            }
            EndPaint(hwnd, &ps);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn run_cheatsheet_overlay() -> Result<(), String> {
    let cur_dir = default_state_root().join("current");
    let theme = load_active_theme(Some(&cur_dir));
    let _ = CHEAT_THEME.set(theme.clone());
    run_centered_popup("ObuntuCheatClass", "Obuntu Shortcuts", 640, 512, cheat_wnd_proc, &theme)
}

// ============================================================================
// 10. Native Power & Session Menu (Alt+Shift+E — Replaces Start Power Flyout)
// ============================================================================

static POWER_THEME: OnceLock<Theme> = OnceLock::new();

fn run_power_choice(choice: char) {
    match choice {
        '1' => unsafe {
            LockWorkStation();
        },
        '2' => {
            let _ = Command::new("rundll32.exe")
                .args(["powrprof.dll,SetSuspendState", "0,1,0"])
                .spawn();
        }
        '3' => {
            let _ = Command::new("shutdown.exe").arg("/l").spawn();
        }
        '4' => {
            let _ = Command::new("shutdown.exe").args(["/r", "/t", "0"]).spawn();
        }
        '5' => {
            let _ = Command::new("shutdown.exe").args(["/s", "/t", "0"]).spawn();
        }
        'R' => {
            let _ = Command::new(sibling_exe("obuntu-win.exe"))
                .args(["shell", "restore"])
                .spawn();
        }
        _ => {}
    }
}

unsafe extern "system" fn power_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_KILLFOCUS => {
            DestroyWindow(hwnd);
            0
        }
        WM_KEYDOWN => {
            let vk = wparam as u32;
            match vk {
                0x1B => {
                    DestroyWindow(hwnd);
                }
                0x31 => {
                    run_power_choice('1');
                    DestroyWindow(hwnd);
                }
                0x32 => {
                    run_power_choice('2');
                    DestroyWindow(hwnd);
                }
                0x33 => {
                    run_power_choice('3');
                    DestroyWindow(hwnd);
                }
                0x34 => {
                    run_power_choice('4');
                    DestroyWindow(hwnd);
                }
                0x35 => {
                    run_power_choice('5');
                    DestroyWindow(hwnd);
                }
                0x52 => {
                    run_power_choice('R');
                    DestroyWindow(hwnd);
                }
                _ => {}
            }
            0
        }
        WM_LBUTTONDOWN => {
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            if y >= 50 {
                let idx = (y - 50) / 36;
                let keys = ['1', '2', '3', '4', '5', 'R'];
                if let Some(&k) = keys.get(idx as usize) {
                    run_power_choice(k);
                    DestroyWindow(hwnd);
                }
            }
            0
        }
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut rc = RECT { left: 0, top: 0, right: 420, bottom: 280 };
            GetClientRect(hwnd, &mut rc);
            if let Some(theme) = POWER_THEME.get() {
                let c = &theme.colors;
                let bg = CreateSolidBrush(hex_to_colorref(&c.bg));
                let surf = CreateSolidBrush(hex_to_colorref(&c.surface));
                FillRect(hdc, &rc, bg);
                SetBkMode(hdc, TRANSPARENT as i32);

                let f_hdr = make_font(15, true);
                let f_row = make_font(13, false);

                SelectObject(hdc, f_hdr as _);
                SetTextColor(hdc, hex_to_colorref(&c.accent2));
                let mut hrc = RECT { left: 16, top: 12, right: rc.right - 16, bottom: 40 };
                let hw = to_wide("Obuntu Session & Power  (1–5, R, Esc)");
                DrawTextW(hdc, hw.as_ptr(), -1, &mut hrc, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);

                let rows = [
                    "[1]  Lock Workstation",
                    "[2]  Sleep / Suspend",
                    "[3]  Sign Out",
                    "[4]  Restart Windows",
                    "[5]  Shut Down",
                    "[R]  Restore Windows Explorer Shell (Instant Fallback)",
                ];
                SelectObject(hdc, f_row as _);
                let mut y = 50;
                for (i, label) in rows.iter().enumerate() {
                    let row = RECT { left: 14, top: y, right: rc.right - 14, bottom: y + 32 };
                    FillRect(hdc, &row, surf);
                    SetTextColor(
                        hdc,
                        if i == 5 {
                            hex_to_colorref(&c.green)
                        } else {
                            hex_to_colorref(&c.fg)
                        },
                    );
                    let mut trc = RECT { left: row.left + 12, top: row.top, right: row.right - 12, bottom: row.bottom };
                    let lw = to_wide(label);
                    DrawTextW(hdc, lw.as_ptr(), -1, &mut trc, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
                    y += 36;
                }

                DeleteObject(f_hdr as _);
                DeleteObject(f_row as _);
                DeleteObject(bg as _);
                DeleteObject(surf as _);
            }
            EndPaint(hwnd, &ps);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn run_power_overlay() -> Result<(), String> {
    let cur_dir = default_state_root().join("current");
    let theme = load_active_theme(Some(&cur_dir));
    let _ = POWER_THEME.set(theme.clone());
    run_centered_popup("ObuntuPowerClass", "Obuntu Power", 420, 280, power_wnd_proc, &theme)
}

// ============================================================================
// 11. Native Obuntu AI Control & MCP Panel (Alt+Shift+A / --ai)
// ============================================================================

struct AiPanelState {
    theme: Theme,
    policy: AiPolicy,
    control: AiControlState,
    status_line: String,
}

static AI_PANEL_STATE: OnceLock<Mutex<AiPanelState>> = OnceLock::new();

fn refresh_ai_panel() {
    let ai_dir = default_ai_dir();
    if let Some(lock) = AI_PANEL_STATE.get() {
        if let Ok(mut st) = lock.lock() {
            st.policy = load_ai_policy(&ai_dir);
            st.control = load_control_state(&ai_dir);
        }
    }
}

unsafe extern "system" fn ai_panel_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_KILLFOCUS => {
            DestroyWindow(hwnd);
            0
        }
        WM_KEYDOWN => {
            let vk = wparam as u32;
            let ai_dir = default_ai_dir();
            if vk == 0x1B {
                DestroyWindow(hwnd);
                return 0;
            }
            if let Some(lock) = AI_PANEL_STATE.get() {
                if let Ok(mut st) = lock.lock() {
                    match vk {
                        0x31 => {
                            st.policy.enabled = !st.policy.enabled;
                            let _ = save_ai_policy(&ai_dir, &st.policy);
                            st.status_line = format!("AI Computer Control = {}", st.policy.enabled);
                        }
                        0x32 => {
                            st.policy.allow_mcp_control = !st.policy.allow_mcp_control;
                            if st.policy.allow_mcp_control {
                                st.policy.enabled = true;
                            }
                            let _ = save_ai_policy(&ai_dir, &st.policy);
                            st.status_line = format!("MCP Computer Control = {}", st.policy.allow_mcp_control);
                        }
                        0x33 => {
                            st.policy.allow_clipboard_read = !st.policy.allow_clipboard_read;
                            let _ = save_ai_policy(&ai_dir, &st.policy);
                            st.status_line = format!("Clipboard Read = {}", st.policy.allow_clipboard_read);
                        }
                        0x50 => {
                            st.control.paused = !st.control.paused;
                            st.control.aborted = false;
                            st.control.updated_unix = now_unix();
                            let _ = save_control_state(&ai_dir, &st.control);
                            st.status_line = if st.control.paused {
                                "Agent PAUSED".into()
                            } else {
                                "Agent RESUMED".into()
                            };
                        }
                        0x53 => {
                            st.control.owner = None;
                            st.control.aborted = true;
                            st.control.paused = false;
                            st.control.updated_unix = now_unix();
                            let _ = save_control_state(&ai_dir, &st.control);
                            st.status_line = "Emergency STOP sent — human owns desktop".into();
                        }
                        0x57 => {
                            let _ = Command::new(sibling_exe("obuntu-win.exe"))
                                .args(["ai", "purge-windows-ai"])
                                .creation_flags(CREATE_NO_WINDOW)
                                .spawn();
                            st.status_line = "Purging Windows built-in AI (Copilot/Recall/ClickToDo)...".into();
                        }
                        0x4D => {
                            let cli = sibling_exe("obuntu-win.exe");
                            let cfg = render_mcp_client_config(&cli.display().to_string(), true);
                            copy_text_to_clipboard(&cfg);
                            st.status_line = "Copied MCP client JSON config to clipboard!".into();
                        }
                        0x4C => {
                            let log = ai_dir.join("audit.jsonl");
                            let _ = Command::new(sibling_exe("obuntu-win-shell.exe"))
                                .arg("--notes")
                                .arg(&log)
                                .spawn();
                            DestroyWindow(hwnd);
                            return 0;
                        }
                        0x44 => {
                            let cli = sibling_exe("obuntu-win.exe");
                            let _ = Command::new("powershell.exe")
                                .args([
                                    "-NoExit",
                                    "-Command",
                                    &format!("& '{}' ai diagnose", cli.display()),
                                ])
                                .spawn();
                            DestroyWindow(hwnd);
                            return 0;
                        }
                        _ => {}
                    }
                }
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut rc = RECT { left: 0, top: 0, right: 560, bottom: 390 };
            GetClientRect(hwnd, &mut rc);
            if let Some(lock) = AI_PANEL_STATE.get() {
                if let Ok(st) = lock.lock() {
                    let c = &st.theme.colors;
                    let bg = CreateSolidBrush(hex_to_colorref(&c.bg));
                    let surf = CreateSolidBrush(hex_to_colorref(&c.surface));
                    FillRect(hdc, &rc, bg);
                    SetBkMode(hdc, TRANSPARENT as i32);

                    let f_hdr = make_font(15, true);
                    let f_row = make_font(13, false);
                    let f_sub = make_font(11, false);

                    SelectObject(hdc, f_hdr as _);
                    SetTextColor(hdc, hex_to_colorref(&c.accent2));
                    let mut hrc = RECT { left: 16, top: 12, right: rc.right - 16, bottom: 38 };
                    let hw = to_wide("Obuntu AI Control & Local MCP  (Alt+Shift+Esc = Emergency Stop)");
                    DrawTextW(hdc, hw.as_ptr(), -1, &mut hrc, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);

                    let rows = [
                        format!("[1]  AI Computer Control:      {}", if st.policy.enabled { "ENABLED" } else { "OFF (opt-in)" }),
                        format!("[2]  MCP Computer Control:     {}", if st.policy.allow_mcp_control { "ENABLED" } else { "OFF (read-only MCP)" }),
                        format!("[3]  Allow Clipboard Read:     {}", if st.policy.allow_clipboard_read { "ON" } else { "BLOCKED (privacy shield)" }),
                        format!("[P]  Active Agent State:       {:?} (paused={})", st.control.owner.as_deref().unwrap_or("none"), st.control.paused),
                        "[S]  Emergency Stop Agent      (release control & clear HUD)".to_string(),
                        "[W]  Purge Windows Built-in AI (Copilot, Recall, ClickToDo, AIFabric)".to_string(),
                        "[M]  Copy MCP Client Config    (JSON for Claude/Codex/T3/Cursor)".to_string(),
                        "[D]  AI Crash & Health Diag    (redacted Event Log + Shell + RAM)".to_string(),
                        "[L]  View AI Audit Trail       (redacted ai\\audit.jsonl)".to_string(),
                    ];
                    SelectObject(hdc, f_row as _);
                    let mut y = 48;
                    for (i, label) in rows.iter().enumerate() {
                        let row = RECT { left: 14, top: y, right: rc.right - 14, bottom: y + 32 };
                        FillRect(hdc, &row, surf);
                        SetTextColor(
                            hdc,
                            if i == 4 {
                                hex_to_colorref(&c.red)
                            } else if i == 5 {
                                hex_to_colorref(&c.yellow)
                            } else {
                                hex_to_colorref(&c.fg)
                            },
                        );
                        let mut trc = RECT { left: row.left + 12, top: row.top, right: row.right - 12, bottom: row.bottom };
                        let lw = to_wide(label);
                        DrawTextW(hdc, lw.as_ptr(), -1, &mut trc, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
                        y += 36;
                    }

                    SelectObject(hdc, f_sub as _);
                    SetTextColor(hdc, hex_to_colorref(&c.cyan));
                    let mut src = RECT { left: 16, top: rc.bottom - 28, right: rc.right - 16, bottom: rc.bottom - 6 };
                    let sw = to_wide(&st.status_line);
                    DrawTextW(hdc, sw.as_ptr(), -1, &mut src, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);

                    DeleteObject(f_hdr as _);
                    DeleteObject(f_row as _);
                    DeleteObject(f_sub as _);
                    DeleteObject(bg as _);
                    DeleteObject(surf as _);
                }
            }
            EndPaint(hwnd, &ps);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn run_ai_overlay() -> Result<(), String> {
    let cur_dir = default_state_root().join("current");
    let theme = load_active_theme(Some(&cur_dir));
    let ai_dir = default_ai_dir();
    let _ = AI_PANEL_STATE.set(Mutex::new(AiPanelState {
        theme: theme.clone(),
        policy: load_ai_policy(&ai_dir),
        control: load_control_state(&ai_dir),
        status_line: "Press 1/2/3/P/S/W/M/L or Esc to close".into(),
    }));
    refresh_ai_panel();
    run_centered_popup("ObuntuAiPanelClass", "Obuntu AI Control", 560, 424, ai_panel_wnd_proc, &theme)
}
