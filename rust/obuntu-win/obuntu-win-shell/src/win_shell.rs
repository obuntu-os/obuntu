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
use obuntu_win_core::obuntu_config::{
    ensure_default_obuntu_configs, load_dock_pins, obuntu_config_dir, AppearanceConfig, BarConfig,
    DockPin, DockSettings,
};
use obuntu_win_core::plugins::{
    discover_all_plugins, parse_plugin_stdout, resolve_plugin_color,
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
    LRESULT, POINT, RECT, SYSTEMTIME, WPARAM,
};
use windows_sys::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows_sys::Win32::Graphics::Gdi::{
    Arc, BeginPaint, BitBlt, ClientToScreen, CreateCompatibleBitmap, CreateCompatibleDC,
    CreateFontW, CreatePen, CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, Ellipse, EndPaint,
    FillRect, InvalidateRect, LineTo, MoveToEx, RoundRect, SelectObject, SetBkMode, SetTextColor,
    DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER,
    FW_BOLD, FW_NORMAL, HDC, HFONT, PAINTSTRUCT, PS_SOLID, SRCCOPY, TRANSPARENT,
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
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetClientRect, GetMessageW, GetSystemMetrics, GetWindowTextLengthW,
    GetWindowTextW, KillTimer, LoadCursorW, MoveWindow, PostQuitMessage, RegisterClassW,
    SendMessageW, SetForegroundWindow, SetTimer, SetWindowPos, SetWindowTextW, ShowWindow,
    SystemParametersInfoW, TrackPopupMenu, TranslateMessage, HWND_TOPMOST, IDC_ARROW,
    MF_SEPARATOR, MF_STRING, MSG, SC_CLOSE, SM_CXSCREEN, SM_CYSCREEN, SPIF_SENDCHANGE,
    SPI_SETWORKAREA, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE, SW_SHOW,
    SW_SHOWNOACTIVATE, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_TOPALIGN, WM_CHAR, WM_CLOSE,
    WM_CTLCOLOREDIT, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDOWN,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_RBUTTONDOWN, WM_SETFONT, WM_SIZE, WM_SYSCOMMAND,
    WM_TIMER, WNDCLASSW, WS_CHILD, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_OVERLAPPEDWINDOW, WS_POPUP, WS_VISIBLE, WS_VSCROLL,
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

fn format_clock_with_cfg(cfg: &BarConfig) -> String {
    let mut st: SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut st) };
    let days = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    let months = [
        "", "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let dow = days.get(st.wDayOfWeek as usize).copied().unwrap_or("");
    let mon = months.get(st.wMonth as usize).copied().unwrap_or("");
    let time_part = if cfg.clock.eq_ignore_ascii_case("12h") {
        let (h12, ap) = match st.wHour {
            0 => (12, "AM"),
            1..=11 => (st.wHour, "AM"),
            12 => (12, "PM"),
            h => (h - 12, "PM"),
        };
        if cfg.seconds {
            format!("{}:{:02}:{:02} {}", h12, st.wMinute, st.wSecond, ap)
        } else {
            format!("{}:{:02} {}", h12, st.wMinute, ap)
        }
    } else if cfg.seconds {
        format!("{:02}:{:02}:{:02}", st.wHour, st.wMinute, st.wSecond)
    } else {
        format!("{:02}:{:02}", st.wHour, st.wMinute)
    };
    match cfg.date.trim().to_ascii_lowercase().as_str() {
        "off" => time_part,
        "short" => format!("{dow} {}  {time_part}", st.wDay),
        _ => format!("{dow} {:02} {mon}  {time_part}", st.wDay),
    }
}

fn query_battery_info() -> Option<(u8, bool)> {
    let mut sps: SYSTEM_POWER_STATUS = unsafe { std::mem::zeroed() };
    if unsafe { GetSystemPowerStatus(&mut sps) } != 0 {
        if sps.BatteryLifePercent <= 100 && (sps.BatteryFlag & 128) == 0 {
            return Some((sps.BatteryLifePercent, sps.ACLineStatus == 1));
        }
    }
    None
}

fn make_font_face(height: i32, bold: bool, face_name: &str) -> HFONT {
    let face = to_wide(face_name);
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
            5,
            0,
            face.as_ptr(),
        )
    }
}

fn fill_round_rect_shell(hdc: HDC, rc: &RECT, r: i32, fill_hex: &str, border_hex: Option<&str>) {
    unsafe {
        let br = CreateSolidBrush(hex_to_colorref(fill_hex));
        let pen = CreatePen(
            PS_SOLID as i32,
            1,
            hex_to_colorref(border_hex.unwrap_or(fill_hex)),
        );
        let ob = SelectObject(hdc, br as _);
        let op = SelectObject(hdc, pen as _);
        RoundRect(hdc, rc.left, rc.top, rc.right, rc.bottom, r, r);
        SelectObject(hdc, ob);
        SelectObject(hdc, op);
        DeleteObject(br as _);
        DeleteObject(pen as _);
    }
}

fn stroke_line(hdc: HDC, x1: i32, y1: i32, x2: i32, y2: i32, col: u32, w: i32) {
    unsafe {
        let pen = CreatePen(PS_SOLID as i32, w, col);
        let op = SelectObject(hdc, pen as _);
        MoveToEx(hdc, x1, y1, std::ptr::null_mut());
        LineTo(hdc, x2, y2);
        SelectObject(hdc, op);
        DeleteObject(pen as _);
    }
}

/// Exact Obuntu vector logo mark (3/4 ring arc + top-right rounded tiled square)
/// matching `TopBar.qml` (`logoMark`) and `Dock.qml` (`menuBtn`).
fn draw_obuntu_logo_mark(hdc: HDC, x: i32, y: i32, sz: i32, ring_hex: &str, tile_hex: &str) {
    let ring_col = hex_to_colorref(ring_hex);
    let cx = x + (sz * 46) / 100;
    let cy = y + (sz * 55) / 100;
    let r = ((sz * 34) / 100).max(4);
    unsafe {
        let pen = CreatePen(PS_SOLID as i32, 2, ring_col);
        let op = SelectObject(hdc, pen as _);
        // 270-degree open arc leaving top-right quadrant open for the floating tile
        Arc(
            hdc,
            cx - r,
            cy - r,
            cx + r,
            cy + r,
            cx,
            cy - r,
            cx + r,
            cy,
        );
        SelectObject(hdc, op);
        DeleteObject(pen as _);
    }
    let tx = x + (sz * 56) / 100;
    let ty = y + (sz * 10) / 100;
    let tw = ((sz * 34) / 100).max(4);
    let trc = RECT {
        left: tx,
        top: ty,
        right: tx + tw,
        bottom: ty + tw,
    };
    fill_round_rect_shell(hdc, &trc, 2, tile_hex, Some(tile_hex));
}

/// Draws the exact 6 minimal 1.75px-stroke monochrome vector icons from Obuntu `Dock.qml`.
fn draw_dock_vector_glyph(hdc: HDC, cx: i32, cy: i32, glyph: &str, stroke_hex: &str, bg_hex: &str) {
    let col = hex_to_colorref(stroke_hex);
    match glyph {
        "terminal" => {
            // `>_` prompt matching `M4 17l6-5-6-5 M12 17h8`
            stroke_line(hdc, cx - 6, cy - 4, cx - 1, cy, col, 2);
            stroke_line(hdc, cx - 1, cy, cx - 6, cy + 4, col, 2);
            stroke_line(hdc, cx + 1, cy + 4, cx + 7, cy + 4, col, 2);
        }
        "browser" => {
            // Globe outline + equator + meridian matching `Dock.qml`
            unsafe {
                let pen = CreatePen(PS_SOLID as i32, 1, col);
                let br = CreateSolidBrush(hex_to_colorref(bg_hex));
                let op = SelectObject(hdc, pen as _);
                let ob = SelectObject(hdc, br as _);
                Ellipse(hdc, cx - 7, cy - 7, cx + 8, cy + 8);
                Ellipse(hdc, cx - 3, cy - 7, cx + 4, cy + 8);
                SelectObject(hdc, ob);
                SelectObject(hdc, op);
                DeleteObject(br as _);
                DeleteObject(pen as _);
            }
            stroke_line(hdc, cx - 7, cy, cx + 7, cy, col, 1);
        }
        "files" => {
            // Clean folder outline matching `M3 7a2 2...`
            let body = RECT {
                left: cx - 7,
                top: cy - 3,
                right: cx + 7,
                bottom: cy + 6,
            };
            fill_round_rect_shell(hdc, &body, 3, bg_hex, Some(stroke_hex));
            let tab = RECT {
                left: cx - 7,
                top: cy - 6,
                right: cx - 1,
                bottom: cy - 2,
            };
            fill_round_rect_shell(hdc, &tab, 2, stroke_hex, Some(stroke_hex));
        }
        "monitor" => {
            // Clean pulse waveform matching `M3 12h4l3-7 4 14 3-7h4`
            stroke_line(hdc, cx - 8, cy, cx - 4, cy, col, 2);
            stroke_line(hdc, cx - 4, cy, cx - 2, cy - 6, col, 2);
            stroke_line(hdc, cx - 2, cy - 6, cx + 2, cy + 6, col, 2);
            stroke_line(hdc, cx + 2, cy + 6, cx + 4, cy, col, 2);
            stroke_line(hdc, cx + 4, cy, cx + 8, cy, col, 2);
        }
        "ai" => {
            // 4-point sparkle star matching `M12 3l2.2 6.8L21 12...`
            stroke_line(hdc, cx, cy - 7, cx + 2, cy - 2, col, 2);
            stroke_line(hdc, cx + 2, cy - 2, cx + 7, cy, col, 2);
            stroke_line(hdc, cx + 7, cy, cx + 2, cy + 2, col, 2);
            stroke_line(hdc, cx + 2, cy + 2, cx, cy + 7, col, 2);
            stroke_line(hdc, cx, cy + 7, cx - 2, cy + 2, col, 2);
            stroke_line(hdc, cx - 2, cy + 2, cx - 7, cy, col, 2);
            stroke_line(hdc, cx - 7, cy, cx - 2, cy - 2, col, 2);
            stroke_line(hdc, cx - 2, cy - 2, cx, cy - 7, col, 2);
        }
        "settings" => {
            // Two slider tracks + knobs matching `Dock.qml`
            stroke_line(hdc, cx - 7, cy - 3, cx + 7, cy - 3, col, 1);
            stroke_line(hdc, cx - 7, cy + 3, cx + 7, cy + 3, col, 1);
            let k1 = RECT { left: cx + 1, top: cy - 5, right: cx + 5, bottom: cy - 1 };
            let k2 = RECT { left: cx - 5, top: cy + 1, right: cx - 1, bottom: cy + 5 };
            fill_round_rect_shell(hdc, &k1, 4, bg_hex, Some(stroke_hex));
            fill_round_rect_shell(hdc, &k2, 4, bg_hex, Some(stroke_hex));
        }
        _ => {
            let dot = RECT { left: cx - 3, top: cy - 3, right: cx + 4, bottom: cy + 4 };
            fill_round_rect_shell(hdc, &dot, 4, stroke_hex, Some(stroke_hex));
        }
    }
}

/// Clean vector speaker glyph for TopBar (scroll wheel adjusts volume, click toggles mute).
fn draw_volume_icon(hdc: HDC, x: i32, cy: i32, col_hex: &str) {
    let col = hex_to_colorref(col_hex);
    let body = RECT { left: x, top: cy - 2, right: x + 4, bottom: cy + 3 };
    fill_round_rect_shell(hdc, &body, 1, col_hex, Some(col_hex));
    stroke_line(hdc, x + 3, cy - 2, x + 7, cy - 5, col, 1);
    stroke_line(hdc, x + 7, cy - 5, x + 7, cy + 5, col, 1);
    stroke_line(hdc, x + 7, cy + 5, x + 3, cy + 2, col, 1);
    stroke_line(hdc, x + 10, cy - 3, x + 11, cy, col, 1);
    stroke_line(hdc, x + 11, cy, x + 10, cy + 3, col, 1);
}

/// Clean vector power icon (open ring + top stem) matching `TopBar.qml`.
fn draw_power_icon(hdc: HDC, cx: i32, cy: i32, col_hex: &str) {
    let col = hex_to_colorref(col_hex);
    unsafe {
        let pen = CreatePen(PS_SOLID as i32, 1, col);
        let op = SelectObject(hdc, pen as _);
        Arc(hdc, cx - 5, cy - 5, cx + 6, cy + 6, cx - 2, cy - 5, cx + 3, cy - 5);
        SelectObject(hdc, op);
        DeleteObject(pen as _);
    }
    stroke_line(hdc, cx, cy - 6, cx, cy, col, 2);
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
            let discovered = discover_all_plugins();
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
    bar_cfg: BarConfig,
    mono_font: String,
    wm_state: Option<WmStateSnapshot>,
    cpu_pct: u32,
    prev_idle: u64,
    prev_total: u64,
    battery_info: Option<(u8, bool)>,
    used_ram_mb: u64,
    total_ram_mb: u64,
    ram_pct: u32,
    clock: String,
    ai_control: AiControlState,
    hover_x: i32,
    hover_y: i32,
    ws_hitboxes: Vec<(u8, RECT)>,
    plugin_hitboxes: Vec<(RECT, PathBuf, String)>,
    menu_box: RECT,
    close_win_box: RECT,
    pilot_box: RECT,
    ai_box: RECT,
    perf_box: RECT,
    vol_box: RECT,
    bat_box: RECT,
    power_box: RECT,
}

static BAR_STATE: OnceLock<Mutex<BarState>> = OnceLock::new();

fn refresh_bar_state() {
    let cur_dir = default_state_root().join("current");
    let theme = load_active_theme(Some(&cur_dir));
    let bar_cfg = BarConfig::load();
    let appear = AppearanceConfig::load();
    let wm_state = match send_wm_ipc(&WmCommand::GetState) {
        Some(WmResponse::Ok { state }) => state,
        _ => None,
    };
    let (used, total, pct) = query_memory_mb();
    let (idle, tot) = sample_cpu_times();
    let bat = query_battery_info();
    let clock = format_clock_with_cfg(&bar_cfg);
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
            st.battery_info = bat;
            st.theme = theme;
            st.bar_cfg = bar_cfg;
            st.mono_font = if appear.mono_font.is_empty() {
                "Consolas".into()
            } else {
                appear.mono_font
            };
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

fn show_bar_settings_menu(hwnd: HWND, cx: i32, cy: i32) {
    let mut pt = POINT { x: cx, y: cy };
    unsafe {
        ClientToScreen(hwnd, &mut pt);
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        let add = |id: usize, txt: &str| {
            let w = to_wide(txt);
            AppendMenuW(menu, MF_STRING, id, w.as_ptr());
        };
        add(1, "Toggle 12h / 24h Clock");
        add(2, "Toggle Seconds in Clock");
        add(3, "Cycle Date Format (Long / Short / Off)");
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        add(4, "Edit ~/.config/obuntu/bar.json");
        add(5, "Edit ~/.config/hypr/user.conf");
        add(6, "Reload Config & Theme");
        let pick = TrackPopupMenu(
            menu,
            TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD,
            pt.x,
            pt.y,
            0,
            hwnd,
            std::ptr::null(),
        ) as usize;
        DestroyMenu(menu);
        match pick {
            1..=3 => {
                let mut cfg = BarConfig::load();
                match pick {
                    1 => cfg.clock = if cfg.clock == "12h" { "24h".into() } else { "12h".into() },
                    2 => cfg.seconds = !cfg.seconds,
                    3 => {
                        cfg.date = match cfg.date.as_str() {
                            "long" => "short".into(),
                            "short" => "off".into(),
                            _ => "long".into(),
                        };
                    }
                    _ => {}
                }
                let dir = obuntu_config_dir();
                let _ = std::fs::create_dir_all(&dir);
                if let Ok(j) = serde_json::to_string_pretty(&cfg) {
                    let _ = std::fs::write(dir.join("bar.json"), j);
                }
                refresh_bar_state();
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            4 => {
                let p = obuntu_config_dir().join("bar.json");
                let _ = Command::new(sibling_exe("obuntu-win-shell.exe"))
                    .args(["--notes", &p.display().to_string()])
                    .spawn();
            }
            5 => {
                let p = obuntu_win_core::obuntu_config::hypr_config_dir().join("user.conf");
                let _ = Command::new(sibling_exe("obuntu-win-shell.exe"))
                    .args(["--notes", &p.display().to_string()])
                    .spawn();
            }
            6 => {
                let tid = load_active_theme(Some(&default_state_root().join("current"))).id;
                let _ = send_wm_ipc(&WmCommand::ReloadTheme { theme_id: tid });
                refresh_bar_state();
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            _ => {}
        }
    }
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
        WM_ERASEBKGND => 1,
        WM_MOUSEMOVE => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            if let Some(lock) = BAR_STATE.get() {
                if let Ok(mut st) = lock.lock() {
                    st.hover_x = x;
                    st.hover_y = y;
                }
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_MOUSEWHEEL => {
            // Scroll wheel over volume icon adjusts volume +-5% (exact TopBar.qml UX)
            let delta = ((wparam >> 16) as u16) as i16;
            if delta > 0 {
                send_volume_key(VK_VOLUME_UP);
            } else if delta < 0 {
                send_volume_key(VK_VOLUME_DOWN);
            }
            0
        }
        WM_RBUTTONDOWN => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            show_bar_settings_menu(hwnd, x, y);
            0
        }
        WM_TIMER => {
            refresh_bar_state();
            let visible = BAR_STATE
                .get()
                .and_then(|l| l.lock().ok())
                .map(|s| s.bar_cfg.visible)
                .unwrap_or(true);
            if visible {
                SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            } else {
                ShowWindow(hwnd, SW_HIDE);
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_LBUTTONDOWN => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            let mut action = None;
            let mut plugin_click: Option<(PathBuf, String)> = None;
            if let Some(lock) = BAR_STATE.get() {
                if let Ok(st) = lock.lock() {
                    if point_in_rect(x, y, &st.menu_box) {
                        action = Some(0u8);
                    } else if point_in_rect(x, y, &st.close_win_box) {
                        action = Some(91u8);
                    } else if point_in_rect(x, y, &st.pilot_box) {
                        action = Some(92u8);
                    } else if point_in_rect(x, y, &st.ai_box) {
                        action = Some(93u8);
                    } else if point_in_rect(x, y, &st.perf_box) {
                        action = Some(94u8);
                    } else if point_in_rect(x, y, &st.vol_box) {
                        action = Some(95u8);
                    } else if point_in_rect(x, y, &st.bat_box) || point_in_rect(x, y, &st.power_box) {
                        action = Some(96u8);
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
                Some(91) => {
                    // × close focused window (matches TopBar.qml killactive)
                    if let Some(hwnd_id) = BAR_STATE
                        .get()
                        .and_then(|l| l.lock().ok())
                        .and_then(|s| s.wm_state.as_ref().and_then(|w| w.windows.iter().find(|i| i.focused).map(|i| i.hwnd)))
                    {
                        windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(
                            hwnd_id as usize as HWND,
                            WM_CLOSE,
                            0,
                            0,
                        );
                    }
                }
                Some(92) => {
                    // Instant one-click human STOP PILOT pill
                    let _ = Command::new(sibling_exe("obuntu-win.exe"))
                        .args(["ai", "stop"])
                        .creation_flags(CREATE_NO_WINDOW)
                        .spawn();
                }
                Some(93) => {
                    let _ = Command::new(sibling_exe("obuntu-win-shell.exe"))
                        .arg("--ai")
                        .spawn();
                }
                Some(94) => {
                    let _ = Command::new(sibling_exe("obuntu-win-shell.exe"))
                        .arg("--perf")
                        .spawn();
                }
                Some(95) => toggle_system_mute(),
                Some(96) => {
                    let _ = Command::new(sibling_exe("obuntu-win-shell.exe"))
                        .arg("--power")
                        .spawn();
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
            let real_hdc = BeginPaint(hwnd, &mut ps);
            let mut client = RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: DEFAULT_TOP_BAR_HEIGHT,
            };
            GetClientRect(hwnd, &mut client);
            let w = (client.right - client.left).max(1);
            let h = (client.bottom - client.top).max(1);

            let hdc = CreateCompatibleDC(real_hdc);
            let bmp = CreateCompatibleBitmap(real_hdc, w, h);
            let old_bmp = SelectObject(hdc, bmp as _);

            if let Some(lock) = BAR_STATE.get() {
                if let Ok(mut st) = lock.lock() {
                    let c = st.theme.colors.clone();
                    let bg_brush = CreateSolidBrush(hex_to_colorref(&c.bg));
                    let accent_brush = CreateSolidBrush(hex_to_colorref(&c.accent));
                    let border_brush = CreateSolidBrush(hex_to_colorref(&c.border));

                    // Flush razor-thin 24px obsidian background + 1px bottom hairline (ZERO pill boxes!)
                    FillRect(hdc, &client, bg_brush);
                    let bottom_line = RECT { left: 0, top: h - 1, right: w, bottom: h };
                    FillRect(hdc, &bottom_line, border_brush);

                    SetBkMode(hdc, TRANSPARENT as i32);
                    let font_mono = make_font_face(11, false, &st.mono_font);
                    let font_mono_b = make_font_face(11, true, &st.mono_font);

                    // ---- LEFT: Obuntu vector logo mark + Workspaces 1..5 + × Focused Title + Silent PILOT ----
                    let logo_rc = RECT { left: 10, top: 4, right: 25, bottom: 19 };
                    st.menu_box = RECT { left: 6, top: 0, right: 30, bottom: h };
                    let logo_hov = point_in_rect(st.hover_x, st.hover_y, &st.menu_box);
                    let mark_col = if logo_hov { &c.cyan } else { &c.accent };
                    draw_obuntu_logo_mark(hdc, logo_rc.left, logo_rc.top, 15, mark_col, mark_col);

                    // Workspaces (exact TopBar.qml: 1..5 + active, 18px wide, NO boxes, 2px bottom accent underline!)
                    st.ws_hitboxes.clear();
                    let active_ws = st.wm_state.as_ref().map_or(1, |wm| wm.active_workspace);
                    let mut x = 38;
                    for ws in 1..=WORKSPACE_COUNT {
                        let is_focused = ws == active_ws;
                        let count = st
                            .wm_state
                            .as_ref()
                            .and_then(|wm| wm.workspaces.iter().find(|i| i.id == ws))
                            .map_or(0, |i| i.window_count);
                        if ws > 5 && !is_focused && count == 0 {
                            continue;
                        }
                        let slot = RECT { left: x, top: 0, right: x + 18, bottom: h - 1 };
                        SelectObject(hdc, if is_focused { font_mono_b } else { font_mono } as _);
                        SetTextColor(
                            hdc,
                            hex_to_colorref(if is_focused { &c.fg } else { &c.muted }),
                        );
                        let lbl = to_wide(&ws.to_string());
                        let mut d = slot;
                        DrawTextW(hdc, lbl.as_ptr(), -1, &mut d, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                        if is_focused {
                            let ul = RECT { left: x + 3, top: h - 3, right: x + 15, bottom: h - 1 };
                            FillRect(hdc, &ul, accent_brush);
                        }
                        st.ws_hitboxes.push((ws, slot));
                        x += 20;
                    }

                    // Active window `×` close + elided muted title (exact TopBar.qml)
                    x += 10;
                    let focused_title = st
                        .wm_state
                        .as_ref()
                        .map(|wm| wm.focused_title.clone())
                        .unwrap_or_default();
                    if !focused_title.is_empty() && focused_title != "Desktop" {
                        let x_rc = RECT { left: x, top: 0, right: x + 18, bottom: h - 1 };
                        st.close_win_box = x_rc;
                        let x_hov = point_in_rect(st.hover_x, st.hover_y, &x_rc);
                        SelectObject(hdc, font_mono_b as _);
                        SetTextColor(hdc, hex_to_colorref(if x_hov { &c.red } else { &c.muted }));
                        let xw = to_wide("×");
                        let mut xd = x_rc;
                        DrawTextW(hdc, xw.as_ptr(), -1, &mut xd, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                        x += 20;

                        let max_title_r = (w / 2 - 110).min(x + 320).max(x);
                        if max_title_r > x + 20 {
                            SelectObject(hdc, font_mono as _);
                            SetTextColor(hdc, hex_to_colorref(&c.muted));
                            let mut trc = RECT { left: x, top: 0, right: max_title_r, bottom: h - 1 };
                            let tw = to_wide(&focused_title);
                            DrawTextW(
                                hdc,
                                tw.as_ptr(),
                                -1,
                                &mut trc,
                                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                            );
                            x = max_title_r + 10;
                        }
                    } else {
                        st.close_win_box = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                    }

                    // Silent-until-active Computer Pilot indicator (`● PILOT` / `× STOP PILOT`)
                    let ai_active = st.ai_control.owner.is_some() && !st.ai_control.aborted;
                    if ai_active {
                        let prc = RECT { left: x, top: 0, right: x + 98, bottom: h - 1 };
                        st.pilot_box = prc;
                        let phov = point_in_rect(st.hover_x, st.hover_y, &prc);
                        SelectObject(hdc, font_mono_b as _);
                        SetTextColor(hdc, hex_to_colorref(if phov { &c.red } else { &c.cyan }));
                        let ptxt = if phov { "× STOP PILOT" } else { "● PILOT" };
                        let pw = to_wide(ptxt);
                        let mut pd = prc;
                        DrawTextW(hdc, pw.as_ptr(), -1, &mut pd, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
                    } else {
                        st.pilot_box = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                    }

                    // ---- CENTER: True screen-centered crisp bold mono clock (exact TopBar.qml) ----
                    SelectObject(hdc, font_mono_b as _);
                    SetTextColor(hdc, hex_to_colorref(&c.fg));
                    let clk_w = 180;
                    let mut clk_rc = RECT {
                        left: (w - clk_w) / 2,
                        top: 0,
                        right: (w + clk_w) / 2,
                        bottom: h - 1,
                    };
                    let cw = to_wide(&st.clock);
                    DrawTextW(hdc, cw.as_ptr(), -1, &mut clk_rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);

                    // ---- RIGHT: Flush monochrome icons & silent-until-needed indicators (ZERO pill boxes!) ----
                    let mut rx = w - 10;

                    // 1. Power glyph (rightmost, matching TopBar.qml)
                    let pwr_rc = RECT { left: rx - 16, top: 0, right: rx, bottom: h - 1 };
                    st.power_box = pwr_rc;
                    let pwr_hov = point_in_rect(st.hover_x, st.hover_y, &pwr_rc);
                    draw_power_icon(hdc, rx - 8, h / 2, if pwr_hov { &c.red } else { &c.muted });
                    rx -= 26;

                    // 2. Horizontal vector battery shell + proportional fill + % (laptops only, exact TopBar.qml)
                    if let Some((pct, charging)) = st.battery_info {
                        let show_pct = st.bar_cfg.battery_pct;
                        let pct_w = if show_pct { 34 } else { 0 };
                        let total_bw = 22 + pct_w;
                        let brc = RECT { left: rx - total_bw, top: 0, right: rx, bottom: h - 1 };
                        st.bat_box = brc;
                        let col_hex = if pct <= 15 && !charging {
                            &c.red
                        } else if pct <= 25 && !charging {
                            &c.yellow
                        } else if charging {
                            &c.green
                        } else {
                            &c.fg
                        };
                        let shell_l = brc.left;
                        let shell_t = (h - 10) / 2;
                        let shell_rc = RECT { left: shell_l, top: shell_t, right: shell_l + 18, bottom: shell_t + 10 };
                        fill_round_rect_shell(hdc, &shell_rc, 2, &c.bg, Some(col_hex));
                        let nub_rc = RECT { left: shell_l + 18, top: shell_t + 3, right: shell_l + 20, bottom: shell_t + 7 };
                        fill_round_rect_shell(hdc, &nub_rc, 1, col_hex, Some(col_hex));
                        let fill_w = ((14 * pct as i32) / 100).clamp(if pct > 0 { 1 } else { 0 }, 14);
                        if fill_w > 0 {
                            let frc = RECT { left: shell_l + 2, top: shell_t + 2, right: shell_l + 2 + fill_w, bottom: shell_t + 8 };
                            fill_round_rect_shell(hdc, &frc, 1, col_hex, Some(col_hex));
                        }
                        if show_pct {
                            SelectObject(hdc, font_mono as _);
                            SetTextColor(hdc, hex_to_colorref(col_hex));
                            let mut prc = RECT { left: shell_l + 23, top: 0, right: rx, bottom: h - 1 };
                            let bw = to_wide(&format!("{pct}%"));
                            DrawTextW(hdc, bw.as_ptr(), -1, &mut prc, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
                        }
                        rx -= total_bw + 12;
                    } else {
                        st.bat_box = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                    }

                    // 3. Volume icon (click = mute, wheel = +-5%)
                    let vol_rc = RECT { left: rx - 16, top: 0, right: rx, bottom: h - 1 };
                    st.vol_box = vol_rc;
                    let vhov = point_in_rect(st.hover_x, st.hover_y, &vol_rc);
                    draw_volume_icon(hdc, rx - 14, h / 2, if vhov { &c.cyan } else { &c.fg });
                    rx -= 26;

                    // 4. Performance: single clean CPU% (or RAM% in red when >= 85%, exact TopBar.qml)
                    let mem_tight = st.ram_pct >= 85;
                    let cpu_tight = st.cpu_pct >= 90;
                    let perf_txt = if mem_tight {
                        format!("RAM {}%", st.ram_pct)
                    } else {
                        format!("CPU {}%", st.cpu_pct)
                    };
                    let perf_w = (perf_txt.len() as i32 * 7 + 4).max(46);
                    let perf_rc = RECT { left: rx - perf_w, top: 0, right: rx, bottom: h - 1 };
                    st.perf_box = perf_rc;
                    SelectObject(hdc, font_mono as _);
                    SetTextColor(
                        hdc,
                        hex_to_colorref(if mem_tight || cpu_tight { &c.red } else { &c.muted }),
                    );
                    let pfw = to_wide(&perf_txt);
                    let mut pfd = perf_rc;
                    DrawTextW(hdc, pfw.as_ptr(), -1, &mut pfd, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
                    rx -= perf_w + 12;

                    // 5. AI Sparkle `✦` (muted when idle, cyan when active — exact TopBar.qml)
                    let ai_rc = RECT { left: rx - 16, top: 0, right: rx, bottom: h - 1 };
                    st.ai_box = ai_rc;
                    let aihov = point_in_rect(st.hover_x, st.hover_y, &ai_rc);
                    SelectObject(hdc, if ai_active { font_mono_b } else { font_mono } as _);
                    SetTextColor(
                        hdc,
                        hex_to_colorref(if ai_active || aihov { &c.cyan } else { &c.muted }),
                    );
                    let aiw = to_wide("✦");
                    let mut aid = ai_rc;
                    DrawTextW(hdc, aiw.as_ptr(), -1, &mut aid, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                    rx -= 26;

                    // 6. Portable Plugins (flush monochrome text, ZERO pill boxes!)
                    st.plugin_hitboxes.clear();
                    let chips: Vec<PluginChip> = PLUGIN_CHIPS
                        .get()
                        .and_then(|l| l.lock().ok())
                        .map(|g| g.clone())
                        .unwrap_or_default();
                    for chip in chips {
                        let cw = ((chip.text.len() as i32) * 7 + 6).clamp(24, 160);
                        if rx - cw < (w / 2) + 100 {
                            continue;
                        }
                        let chip_rc = RECT { left: rx - cw, top: 0, right: rx, bottom: h - 1 };
                        let hex = resolve_plugin_color(chip.color_token.as_deref(), &c);
                        SelectObject(hdc, font_mono as _);
                        SetTextColor(hdc, hex_to_colorref(hex));
                        let pw = to_wide(&chip.text);
                        let mut pd = chip_rc;
                        DrawTextW(hdc, pw.as_ptr(), -1, &mut pd, DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
                        if let Some(cmd) = chip.on_click {
                            st.plugin_hitboxes.push((chip_rc, chip.dir, cmd));
                        }
                        rx -= cw + 12;
                    }

                    DeleteObject(font_mono as _);
                    DeleteObject(font_mono_b as _);
                    DeleteObject(bg_brush as _);
                    DeleteObject(accent_brush as _);
                    DeleteObject(border_brush as _);
                }
            }

            BitBlt(real_hdc, 0, 0, w, h, hdc, 0, 0, SRCCOPY);
            SelectObject(hdc, old_bmp);
            DeleteObject(bmp as _);
            DeleteDC(hdc);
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
    ensure_default_obuntu_configs();
    let cur_dir = default_state_root().join("current");
    let theme = load_active_theme(Some(&cur_dir));
    let bar_cfg = BarConfig::load();
    let appear = AppearanceConfig::load();
    let (used, total, pct) = query_memory_mb();
    let (idle0, tot0) = sample_cpu_times();
    let zero_rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    let _ = BAR_STATE.set(Mutex::new(BarState {
        theme,
        bar_cfg: bar_cfg.clone(),
        mono_font: if appear.mono_font.is_empty() {
            "Consolas".into()
        } else {
            appear.mono_font
        },
        wm_state: None,
        cpu_pct: 0,
        prev_idle: idle0,
        prev_total: tot0,
        battery_info: query_battery_info(),
        used_ram_mb: used,
        total_ram_mb: total,
        ram_pct: pct,
        clock: format_clock_with_cfg(&bar_cfg),
        ai_control: load_control_state(&default_ai_dir()),
        hover_x: -1,
        hover_y: -1,
        ws_hitboxes: Vec::new(),
        plugin_hitboxes: Vec::new(),
        menu_box: zero_rc,
        close_win_box: zero_rc,
        pilot_box: zero_rc,
        ai_box: zero_rc,
        perf_box: zero_rc,
        vol_box: zero_rc,
        bat_box: zero_rc,
        power_box: zero_rc,
    }));

    spawn_plugin_worker();

    let screen_w = unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(800);
    let screen_h = unsafe { GetSystemMetrics(SM_CYSCREEN) }.max(600);
    // Exact 24px flush TopBar.qml height!
    let bar_h = DEFAULT_TOP_BAR_HEIGHT;
    let dock_cfg = DockSettings::load();
    let dock_reserve = if !DockSettings::is_hidden() && dock_cfg.autohide.eq_ignore_ascii_case("off") {
        dock_cfg.pixel_height() + 10
    } else {
        0
    };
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
    reserve_os_workarea(screen_w, screen_h, if bar_cfg.visible { bar_h } else { 0 }, dock_reserve);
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
    for p in discover_all_plugins() {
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
// 4. Razor-Thin Obsidian Bottom Command Dock (Exact Obuntu `Dock.qml` Parity)
// ============================================================================

const DOCK_HEIGHT: i32 = 36;
const TIMER_DOCK_REFRESH: usize = 2;

#[derive(Clone)]
enum DockClick {
    Menu,
    Pin(DockPin),
    FocusWindow(u64),
}

struct DockState {
    theme: Theme,
    settings: DockSettings,
    pins: Vec<DockPin>,
    hidden_by_user: bool,
    mono_font: String,
    wm_state: Option<WmStateSnapshot>,
    hover_x: i32,
    hover_y: i32,
    hitboxes: Vec<(RECT, DockClick)>,
    last_w: i32,
    last_h: i32,
}

static DOCK_STATE: OnceLock<Mutex<DockState>> = OnceLock::new();

fn pin_matches_window(pin: &DockPin, win: &WindowInfo) -> bool {
    let tl = win.title.to_ascii_lowercase();
    pin.app_ids.iter().any(|id| {
        let low = id.to_ascii_lowercase();
        !low.is_empty() && tl.contains(&low)
    })
}

fn launch_dock_pin(pin: &DockPin) {
    let cmd = pin.cmd.trim().to_ascii_lowercase();
    if cmd.contains("browser") || pin.glyph == "browser" {
        launch_chosen_browser();
    } else if cmd.contains("files") || pin.glyph == "files" {
        let _ = Command::new(sibling_exe("obuntu-win-files.exe")).spawn();
    } else if cmd.contains("terminal") || pin.glyph == "terminal" {
        if Command::new("wt.exe").spawn().is_err() {
            let _ = Command::new("powershell.exe").arg("-NoLogo").spawn();
        }
    } else if cmd.contains("monitor") || cmd.contains("btop") || pin.glyph == "monitor" {
        let _ = Command::new(sibling_exe("obuntu-win-shell.exe"))
            .arg("--perf")
            .spawn();
    } else if cmd.contains("obuntu-ai") || pin.glyph == "ai" {
        let _ = Command::new(sibling_exe("obuntu-win-shell.exe"))
            .arg("--ai")
            .spawn();
    } else if cmd.contains("setup") || pin.glyph == "settings" {
        let _ = Command::new(sibling_exe("obuntu-win-shell.exe"))
            .arg("--cheatsheet")
            .spawn();
    } else if !pin.cmd.trim().is_empty() {
        let _ = Command::new("cmd.exe")
            .args(["/C", &pin.cmd])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }
}

fn unpinned_running_windows(pins: &[DockPin], wm_state: Option<&WmStateSnapshot>) -> Vec<WindowInfo> {
    let Some(wm) = wm_state else {
        return Vec::new();
    };
    wm.windows
        .iter()
        .filter(|w| !pins.iter().any(|p| pin_matches_window(p, w)))
        .take(8)
        .cloned()
        .collect()
}

fn compute_dock_size(pins: &[DockPin], others_count: usize, settings: &DockSettings) -> (i32, i32) {
    let k = settings.scale_factor();
    let tile_w = (34.0 * k).round() as i32;
    let gap = (2.0 * k).round() as i32;
    let sep = (8.0 * k).round() as i32;
    let pad = (16.0 * k).round() as i32;
    let mut w = pad + tile_w + sep + (pins.len() as i32) * (tile_w + gap);
    if others_count > 0 {
        w += sep + (others_count as i32) * (tile_w + gap);
    }
    let h = settings.pixel_height().clamp(32, 60);
    (w.clamp(180, 960), h)
}

fn refresh_dock_state(hwnd: HWND) {
    let cur_dir = default_state_root().join("current");
    let theme = load_active_theme(Some(&cur_dir));
    let settings = DockSettings::load();
    let pins = load_dock_pins();
    let hidden = DockSettings::is_hidden();
    let appear = AppearanceConfig::load();
    let wm_state = match send_wm_ipc(&WmCommand::GetState) {
        Some(WmResponse::Ok { state }) => state,
        _ => None,
    };
    let others = unpinned_running_windows(&pins, wm_state.as_ref());
    let (want_w, want_h) = compute_dock_size(&pins, others.len(), &settings);
    let mut need_move = false;
    if let Some(lock) = DOCK_STATE.get() {
        if let Ok(mut st) = lock.lock() {
            st.theme = theme;
            st.settings = settings;
            st.pins = pins;
            st.hidden_by_user = hidden;
            st.mono_font = if appear.mono_font.is_empty() {
                "Consolas".into()
            } else {
                appear.mono_font
            };
            st.wm_state = wm_state;
            if st.last_w != want_w || st.last_h != want_h {
                st.last_w = want_w;
                st.last_h = want_h;
                need_move = true;
            }
        }
    }
    let sw = unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(800);
    let sh = unsafe { GetSystemMetrics(SM_CYSCREEN) }.max(600);
    let x = (sw - want_w) / 2;
    let y = sh - want_h - 6;
    if hidden {
        unsafe { ShowWindow(hwnd, SW_HIDE) };
    } else if need_move {
        unsafe {
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                x,
                y,
                want_w,
                want_h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    } else {
        unsafe {
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }
}

fn show_dock_context_menu(hwnd: HWND, cx: i32, cy: i32, target: Option<DockClick>) {
    let mut pt = POINT { x: cx, y: cy };
    unsafe {
        ClientToScreen(hwnd, &mut pt);
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        let add = |id: usize, txt: &str| {
            let w = to_wide(txt);
            AppendMenuW(menu, MF_STRING, id, w.as_ptr());
        };
        if let Some(DockClick::Pin(ref p)) = target {
            add(1, &format!("New {} Window", p.name));
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        } else if let Some(DockClick::FocusWindow(_)) = target {
            add(2, "Focus Window");
            add(3, "Close Window");
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        }
        add(10, "Dock Size: Small (36px)");
        add(11, "Dock Size: Medium (45px)");
        add(12, "Dock Size: Large (56px)");
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        add(20, "Edit ~/.config/obuntu/dock.json");
        add(21, "Edit ~/.config/obuntu/dock-settings.json");

        let pick = TrackPopupMenu(
            menu,
            TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD,
            pt.x,
            pt.y,
            0,
            hwnd,
            std::ptr::null(),
        ) as usize;
        DestroyMenu(menu);
        match pick {
            1 => {
                if let Some(DockClick::Pin(p)) = target {
                    launch_dock_pin(&p);
                }
            }
            2 => {
                if let Some(DockClick::FocusWindow(h)) = target {
                    let _ = send_wm_ipc(&WmCommand::FocusWindow { hwnd: h });
                }
            }
            3 => {
                if let Some(DockClick::FocusWindow(h)) = target {
                    windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(
                        h as usize as HWND,
                        WM_CLOSE,
                        0,
                        0,
                    );
                }
            }
            10..=12 => {
                let mut cfg = DockSettings::load();
                cfg.size = match pick {
                    11 => "medium".into(),
                    12 => "large".into(),
                    _ => "small".into(),
                };
                let dir = obuntu_config_dir();
                let _ = std::fs::create_dir_all(&dir);
                if let Ok(j) = serde_json::to_string_pretty(&cfg) {
                    let _ = std::fs::write(dir.join("dock-settings.json"), j);
                }
                refresh_dock_state(hwnd);
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            20 => {
                let p = obuntu_config_dir().join("dock.json");
                let _ = Command::new(sibling_exe("obuntu-win-shell.exe"))
                    .args(["--notes", &p.display().to_string()])
                    .spawn();
            }
            21 => {
                let p = obuntu_config_dir().join("dock-settings.json");
                let _ = Command::new(sibling_exe("obuntu-win-shell.exe"))
                    .args(["--notes", &p.display().to_string()])
                    .spawn();
            }
            _ => {}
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
        WM_ERASEBKGND => 1,
        WM_MOUSEMOVE => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            if let Some(lock) = DOCK_STATE.get() {
                if let Ok(mut st) = lock.lock() {
                    st.hover_x = x;
                    st.hover_y = y;
                }
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_RBUTTONDOWN => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            let target = DOCK_STATE
                .get()
                .and_then(|l| l.lock().ok())
                .and_then(|st| {
                    st.hitboxes
                        .iter()
                        .find(|(rc, _)| point_in_rect(x, y, rc))
                        .map(|(_, act)| act.clone())
                });
            show_dock_context_menu(hwnd, x, y, target);
            0
        }
        WM_TIMER => {
            refresh_dock_state(hwnd);
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_LBUTTONDOWN => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            let mut chosen: Option<DockClick> = None;
            let mut wm_snap: Option<WmStateSnapshot> = None;
            if let Some(lock) = DOCK_STATE.get() {
                if let Ok(st) = lock.lock() {
                    wm_snap = st.wm_state.clone();
                    for (rc, act) in &st.hitboxes {
                        if point_in_rect(x, y, rc) {
                            chosen = Some(act.clone());
                            break;
                        }
                    }
                }
            }
            match chosen {
                Some(DockClick::Menu) => {
                    let _ = Command::new(sibling_exe("obuntu-win-shell.exe"))
                        .arg("--palette")
                        .spawn();
                }
                Some(DockClick::Pin(pin)) => {
                    // Focus existing running window for this pin, or launch if not open (exact Dock.qml!)
                    let matching: Vec<u64> = wm_snap
                        .as_ref()
                        .map(|wm| {
                            wm.windows
                                .iter()
                                .filter(|w| pin_matches_window(&pin, w))
                                .map(|w| w.hwnd)
                                .collect()
                        })
                        .unwrap_or_default();
                    if let Some(&first_h) = matching.first() {
                        let _ = send_wm_ipc(&WmCommand::FocusWindow { hwnd: first_h });
                    } else {
                        launch_dock_pin(&pin);
                    }
                }
                Some(DockClick::FocusWindow(h)) => {
                    let _ = send_wm_ipc(&WmCommand::FocusWindow { hwnd: h });
                    refresh_dock_state(hwnd);
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
                None => {}
            }
            0
        }
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let real_hdc = BeginPaint(hwnd, &mut ps);
            let mut rc = RECT { left: 0, top: 0, right: 300, bottom: DOCK_HEIGHT };
            GetClientRect(hwnd, &mut rc);
            let w = (rc.right - rc.left).max(1);
            let h = (rc.bottom - rc.top).max(1);

            let hdc = CreateCompatibleDC(real_hdc);
            let bmp = CreateCompatibleBitmap(real_hdc, w, h);
            let old_bmp = SelectObject(hdc, bmp as _);

            if let Some(lock) = DOCK_STATE.get() {
                if let Ok(mut st) = lock.lock() {
                    let c = st.theme.colors.clone();
                    let k = st.settings.scale_factor();
                    let tile_w = (34.0 * k).round() as i32;
                    let tile_h = (h - 6).max(24);
                    let gap = (2.0 * k).round() as i32;
                    let sep = (8.0 * k).round() as i32;

                    // Crisp flat obsidian strip matching Dock.qml (`radius: 4`, `1px theme.border`)
                    let bg_brush = CreateSolidBrush(hex_to_colorref(&c.bg));
                    let border_brush = CreateSolidBrush(hex_to_colorref(&c.border));
                    let accent_brush = CreateSolidBrush(hex_to_colorref(&c.accent));
                    let muted_brush = CreateSolidBrush(hex_to_colorref(&c.muted));
                    FillRect(hdc, &rc, bg_brush);
                    fill_round_rect_shell(hdc, &rc, 4, &c.bg, Some(&c.border));

                    SetBkMode(hdc, TRANSPARENT as i32);
                    let font_mono_b = make_font_face((13.0 * k).round() as i32, true, &st.mono_font);
                    st.hitboxes.clear();

                    let mut x = (8.0 * k).round() as i32;
                    let ty = (h - tile_h) / 2;

                    // 1. Obuntu vector logo mark launcher (left anchor, exact Dock.qml)
                    let menu_tile = RECT { left: x, top: ty, right: x + tile_w, bottom: ty + tile_h };
                    let m_hov = point_in_rect(st.hover_x, st.hover_y, &menu_tile);
                    if m_hov {
                        fill_round_rect_shell(hdc, &menu_tile, 4, &c.surface, None);
                    }
                    let logo_sz = (16.0 * k).round() as i32;
                    draw_obuntu_logo_mark(
                        hdc,
                        menu_tile.left + (tile_w - logo_sz) / 2,
                        menu_tile.top + (tile_h - logo_sz) / 2,
                        logo_sz,
                        if m_hov { &c.cyan } else { &c.accent },
                        if m_hov { &c.accent2 } else { &c.accent },
                    );
                    st.hitboxes.push((menu_tile, DockClick::Menu));
                    x += tile_w + gap;

                    // 1px × 16px vertical hairline separator
                    let sep_x = x + (sep / 2) - 1;
                    let sep_rc = RECT { left: sep_x, top: (h - 16) / 2, right: sep_x + 1, bottom: (h + 16) / 2 };
                    FillRect(hdc, &sep_rc, border_brush);
                    x += sep;

                    // 2. Pinned monochrome vector app tiles from `~/.config/obuntu/dock.json`
                    let pins = st.pins.clone();
                    let wm_snap = st.wm_state.clone();
                    for pin in &pins {
                        let tile = RECT { left: x, top: ty, right: x + tile_w, bottom: ty + tile_h };
                        let hov = point_in_rect(st.hover_x, st.hover_y, &tile);
                        let matching: Vec<&WindowInfo> = wm_snap
                            .as_ref()
                            .map(|wm| wm.windows.iter().filter(|w| pin_matches_window(pin, w)).collect())
                            .unwrap_or_default();
                        let is_open = !matching.is_empty();
                        let is_focused = matching.iter().any(|w| w.focused);
                        let tile_bg = if hov {
                            fill_round_rect_shell(hdc, &tile, 4, &c.surface, None);
                            c.surface.as_str()
                        } else {
                            c.bg.as_str()
                        };
                        let stroke_hex = if hov {
                            &c.cyan
                        } else if is_focused {
                            &c.accent
                        } else if is_open {
                            &c.fg
                        } else {
                            &c.muted
                        };
                        draw_dock_vector_glyph(
                            hdc,
                            tile.left + tile_w / 2,
                            tile.top + tile_h / 2 - 1,
                            &pin.glyph,
                            stroke_hex,
                            tile_bg,
                        );
                        // Razor-thin 2px active bar / window dots (exact Dock.qml!)
                        if is_open {
                            let dot_count = matching.len().min(3);
                            let total_dw = (if is_focused { 10 } else { 4 })
                                + ((dot_count.saturating_sub(1)) as i32) * 6;
                            let mut dx = tile.left + (tile_w - total_dw) / 2;
                            for i in 0..dot_count {
                                let dw = if is_focused && i == 0 { 10 } else { 4 };
                                let drc = RECT { left: dx, top: h - 3, right: dx + dw, bottom: h - 1 };
                                FillRect(hdc, &drc, if is_focused { accent_brush } else { muted_brush });
                                dx += dw + 2;
                            }
                        }
                        st.hitboxes.push((tile, DockClick::Pin(pin.clone())));
                        x += tile_w + gap;
                    }

                    // 3. Hairline + unpinned running apps (mono initial + running dots, exact Dock.qml!)
                    let others = unpinned_running_windows(&pins, wm_snap.as_ref());
                    if !others.is_empty() {
                        let sep2_x = x + (sep / 2) - 1;
                        let sep2_rc = RECT { left: sep2_x, top: (h - 16) / 2, right: sep2_x + 1, bottom: (h + 16) / 2 };
                        FillRect(hdc, &sep2_rc, border_brush);
                        x += sep;

                        SelectObject(hdc, font_mono_b as _);
                        for win in others {
                            if x + tile_w > w - 4 {
                                break;
                            }
                            let tile = RECT { left: x, top: ty, right: x + tile_w, bottom: ty + tile_h };
                            let hov = point_in_rect(st.hover_x, st.hover_y, &tile);
                            if hov {
                                fill_round_rect_shell(hdc, &tile, 4, &c.surface, None);
                            }
                            let initial = win
                                .title
                                .chars()
                                .find(|ch| ch.is_alphanumeric())
                                .unwrap_or('?')
                                .to_ascii_uppercase()
                                .to_string();
                            SetTextColor(
                                hdc,
                                hex_to_colorref(if hov {
                                    &c.cyan
                                } else if win.focused {
                                    &c.accent
                                } else {
                                    &c.fg
                                }),
                            );
                            let iw = to_wide(&initial);
                            let mut id = tile;
                            DrawTextW(hdc, iw.as_ptr(), -1, &mut id, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                            let dw = if win.focused { 10 } else { 4 };
                            let drc = RECT {
                                left: tile.left + (tile_w - dw) / 2,
                                top: h - 3,
                                right: tile.left + (tile_w + dw) / 2,
                                bottom: h - 1,
                            };
                            FillRect(hdc, &drc, if win.focused { accent_brush } else { muted_brush });
                            st.hitboxes.push((tile, DockClick::FocusWindow(win.hwnd)));
                            x += tile_w + gap;
                        }
                    }

                    DeleteObject(font_mono_b as _);
                    DeleteObject(bg_brush as _);
                    DeleteObject(border_brush as _);
                    DeleteObject(accent_brush as _);
                    DeleteObject(muted_brush as _);
                }
            }

            BitBlt(real_hdc, 0, 0, w, h, hdc, 0, 0, SRCCOPY);
            SelectObject(hdc, old_bmp);
            DeleteObject(bmp as _);
            DeleteDC(hdc);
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
    ensure_default_obuntu_configs();
    let cur_dir = default_state_root().join("current");
    let theme = load_active_theme(Some(&cur_dir));
    let settings = DockSettings::load();
    let pins = load_dock_pins();
    let appear = AppearanceConfig::load();
    let (dock_w, dock_h) = compute_dock_size(&pins, 0, &settings);

    let _ = DOCK_STATE.set(Mutex::new(DockState {
        theme: theme.clone(),
        settings,
        pins,
        hidden_by_user: DockSettings::is_hidden(),
        mono_font: if appear.mono_font.is_empty() {
            "Consolas".into()
        } else {
            appear.mono_font
        },
        wm_state: None,
        hover_x: -1,
        hover_y: -1,
        hitboxes: Vec::new(),
        last_w: dock_w,
        last_h: dock_h,
    }));

    let screen_w = unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(800);
    let screen_h = unsafe { GetSystemMetrics(SM_CYSCREEN) }.max(600);
    let dock_x = (screen_w - dock_w) / 2;
    let dock_y = screen_h - dock_h - 6;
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
            dock_h,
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

    refresh_dock_state(hwnd);
    if !DockSettings::is_hidden() {
        force_topmost_visible(hwnd, dock_x, dock_y, dock_w, dock_h);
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
