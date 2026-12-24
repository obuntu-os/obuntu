//! Native Win32 GDI AppBar 24px Top Bar, Alt+Space Command Palette, and Explorer-Free Supervisor.
//! Zero WebView2, zero Chromium, zero .NET — ~4 MB idle RAM.

use obuntu_win_core::ipc::{
    decode_line, encode_line, WmCommand, WmResponse, WmStateSnapshot, WM_PIPE_NAME,
};
use obuntu_win_core::launcher::{
    builtin_palette_items, search_palette, PaletteAction, PaletteItem,
};
use obuntu_win_core::layout::{DEFAULT_TOP_BAR_HEIGHT, WORKSPACE_COUNT};
use obuntu_win_core::theme::{
    default_state_root, hex_to_colorref, load_active_theme, on_color, Theme, ThemeCatalog,
};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    CloseHandle, HWND, INVALID_HANDLE_VALUE, LPARAM, LRESULT, RECT, SYSTEMTIME, WPARAM,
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
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows_sys::Win32::System::Shutdown::LockWorkStation;
use windows_sys::Win32::System::SystemInformation::{
    GetLocalTime, GlobalMemoryStatusEx, MEMORYSTATUSEX,
};
use windows_sys::Win32::UI::Shell::{
    SHAppBarMessage, ShellExecuteW, ABE_TOP, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS,
    APPBARDATA,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW,
    GetSystemMetrics, KillTimer, PostQuitMessage, RegisterClassW, SetForegroundWindow, SetTimer,
    ShowWindow, TranslateMessage, MSG, SM_CXSCREEN, SM_CYSCREEN, SW_SHOW, WM_CHAR, WM_DESTROY,
    WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_PAINT, WM_TIMER, WNDCLASSW, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};

const TIMER_REFRESH: usize = 1;
const CF_UNICODETEXT: u32 = 13;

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

struct BarState {
    theme: Theme,
    wm_state: Option<WmStateSnapshot>,
    used_ram_mb: u64,
    total_ram_mb: u64,
    ram_pct: u32,
    clock: String,
    ws_hitboxes: Vec<(u8, RECT)>,
    layout_box: RECT,
    menu_box: RECT,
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
    let clock = format_clock();
    if let Some(lock) = BAR_STATE.get() {
        if let Ok(mut st) = lock.lock() {
            st.theme = theme;
            st.wm_state = wm_state;
            st.used_ram_mb = used;
            st.total_ram_mb = total;
            st.ram_pct = pct;
            st.clock = clock;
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
        WM_TIMER => {
            refresh_bar_state();
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_LBUTTONDOWN => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            let mut action = None;
            if let Some(lock) = BAR_STATE.get() {
                if let Ok(st) = lock.lock() {
                    if point_in_rect(x, y, &st.menu_box) {
                        action = Some(0u8);
                    } else if point_in_rect(x, y, &st.layout_box) {
                        action = Some(99u8);
                    } else {
                        for (ws, rc) in &st.ws_hitboxes {
                            if point_in_rect(x, y, rc) {
                                action = Some(*ws);
                                break;
                            }
                        }
                    }
                }
            }
            match action {
                Some(0) => {
                    let _ = Command::new(sibling_exe("obuntu-win-shell.exe"))
                        .arg("--palette")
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

                    // Right: RAM usage + Clock
                    let right_text = format!(
                        "RAM {} / {} MB ({}%)   {}",
                        st.used_ram_mb, st.total_ram_mb, st.ram_pct, st.clock
                    );
                    SetTextColor(hdc, hex_to_colorref(&c.fg));
                    let right_rc = RECT {
                        left: (client.right * 2) / 3,
                        top: 0,
                        right: client.right - 10,
                        bottom: client.bottom - 1,
                    };
                    let rw = to_wide(&right_text);
                    let mut rdraw = right_rc;
                    DrawTextW(
                        hdc,
                        rw.as_ptr(),
                        -1,
                        &mut rdraw,
                        DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    );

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
    let _ = BAR_STATE.set(Mutex::new(BarState {
        theme,
        wm_state: None,
        used_ram_mb: used,
        total_ram_mb: total,
        ram_pct: pct,
        clock: format_clock(),
        ws_hitboxes: Vec::new(),
        layout_box: RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        },
        menu_box: RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        },
    }));

    let screen_w = unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(800);
    let class_name = to_wide("ObuntuTopBarClass");
    let wc = WNDCLASSW {
        lpfnWndProc: Some(topbar_wnd_proc),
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
            DEFAULT_TOP_BAR_HEIGHT,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null(),
        )
    };
    if hwnd.is_null() {
        return Err("CreateWindowExW for top bar failed".into());
    }

    register_appbar(hwnd, screen_w, DEFAULT_TOP_BAR_HEIGHT);
    refresh_bar_state();
    unsafe {
        ShowWindow(hwnd, SW_SHOW);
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
            "files" => {
                let _ = Command::new(sibling_exe("obuntu-win-files.exe")).spawn();
            }
            "terminal" => {
                if Command::new("wt.exe").spawn().is_err() {
                    let _ = Command::new("powershell.exe").arg("-NoLogo").spawn();
                }
            }
            "taskmgr" => {
                let _ = Command::new("taskmgr.exe").spawn();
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
    let wm_exe = sibling_exe("obuntu-win-wm.exe");
    let shell_exe = std::env::current_exe().unwrap_or_else(|_| sibling_exe("obuntu-win-shell.exe"));

    if !wm_exe.is_file() {
        let _ = Command::new("explorer.exe").spawn();
        return Err(format!("{} missing; fell back to explorer.exe", wm_exe.display()));
    }

    // Start the 24px native top bar and 36px native bottom dock
    let mut bar_child = Command::new(&shell_exe).spawn().ok();
    let mut dock_child = Command::new(&shell_exe).arg("--dock").spawn().ok();
    let mut crashes: Vec<Instant> = Vec::new();

    loop {
        let status = Command::new(&wm_exe).status();
        let exit_ok = matches!(status, Ok(s) if s.success());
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
    LaunchTerminal,
    LaunchFiles,
    LaunchPalette,
    LaunchTaskMgr,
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
        WM_TIMER => {
            refresh_dock_state();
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
                                DockClick::LaunchTaskMgr => 4u64,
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
                    let _ = Command::new("taskmgr.exe").spawn();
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
                    // Pinned launchers
                    for (label, click) in [
                        ("Menu", DockClick::LaunchPalette),
                        ("Term", DockClick::LaunchTerminal),
                        ("Files", DockClick::LaunchFiles),
                        ("Tasks", DockClick::LaunchTaskMgr),
                    ] {
                        let pill = RECT {
                            left: x,
                            top: 5,
                            right: x + 56,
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
                        x += 62;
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
    let dock_w = (screen_w * 72 / 100).clamp(520, 960);
    let dock_x = (screen_w - dock_w) / 2;
    let dock_y = screen_h - DOCK_HEIGHT - 4;

    let class_name = to_wide("ObuntuDockClass");
    let wc = WNDCLASSW {
        lpfnWndProc: Some(dock_wnd_proc),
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
            std::ptr::null_mut(),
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
        ShowWindow(hwnd, SW_SHOW);
        SetTimer(hwnd, TIMER_DOCK_REFRESH, 1000, None);
    }

    refresh_dock_state();
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    while unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) } > 0 {
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}
