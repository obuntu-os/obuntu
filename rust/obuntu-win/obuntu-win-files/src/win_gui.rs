//! Native Win32 GUI for Obuntu Flea (`obuntu-win-files.exe`).
//! Left sidebar (Places + Windows Drives), central file list with fuzzy filter,
//! right Quick Look preview pane, Windows Recycle Bin delete (`SHFileOperationW`),
//! and live Obuntu 27-theme sync.

use crate::browser::{format_size, BrowserState};
use obuntu_win_core::theme::{default_state_root, hex_to_colorref, load_active_theme, on_color, Theme};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint, FillRect,
    InvalidateRect, SelectObject, SetBkMode, SetTextColor, DT_LEFT, DT_NOPREFIX, DT_RIGHT,
    DT_SINGLELINE, DT_VCENTER, FW_BOLD, FW_NORMAL, PAINTSTRUCT, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows_sys::Win32::UI::Shell::{
    SHFileOperationW, ShellExecuteW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FO_DELETE, SHFILEOPSTRUCTW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClientRect, GetMessageW, PostQuitMessage,
    RegisterClassW, SetWindowTextW, ShowWindow, TranslateMessage, MSG, SW_SHOW, WM_CHAR,
    WM_DESTROY, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_MOUSEWHEEL, WM_PAINT, WNDCLASSW,
    WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};

const SIDEBAR_W: i32 = 190;
const HEADER_H: i32 = 34;
const FOOTER_H: i32 = 24;
const ROW_H: i32 = 24;

struct GuiApp {
    browser: BrowserState,
    theme: Theme,
    yanked_path: Option<PathBuf>,
}

static APP: OnceLock<Mutex<GuiApp>> = OnceLock::new();

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

fn to_double_null_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain([0, 0]).collect()
}

fn make_font(height: i32, bold: bool, mono: bool) -> windows_sys::Win32::Graphics::Gdi::HFONT {
    let face = to_wide(if mono { "Consolas" } else { "Segoe UI" });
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

fn open_path_shell(path: &PathBuf) {
    let p_w = to_wide(&path.display().to_string());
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

fn send_to_recycle_bin(path: &PathBuf) -> bool {
    let from = to_double_null_wide(&path.display().to_string());
    let mut op: SHFILEOPSTRUCTW = unsafe { std::mem::zeroed() };
    op.wFunc = FO_DELETE;
    op.pFrom = from.as_ptr();
    op.fFlags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION) as u16;
    unsafe { SHFileOperationW(&mut op) == 0 }
}

fn is_image_ext(path: &PathBuf) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| {
            matches!(
                e.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "bmp" | "gif" | "tif" | "tiff" | "ico"
            )
        })
        .unwrap_or(false)
}

fn is_text_ext(path: &PathBuf) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| {
            matches!(
                e.to_ascii_lowercase().as_str(),
                "txt" | "md" | "toml" | "json" | "yaml" | "yml" | "ini" | "cfg" | "log" | "rs" | "py" | "ps1" | "sh" | "csv"
            )
        })
        .unwrap_or(false)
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

fn open_selected(app: &mut GuiApp, hwnd: HWND) {
    if let Some(entry) = app.browser.selected_entry().cloned() {
        if entry.is_dir {
            app.browser.navigate(entry.path);
            let title = to_wide(&format!("Flea — {}", app.browser.cwd.display()));
            unsafe { SetWindowTextW(hwnd, title.as_ptr()) };
        } else if is_image_ext(&entry.path) {
            if let Ok(cur) = std::env::current_exe() {
                let _ = Command::new(cur).arg("--view").arg(&entry.path).spawn();
            }
        } else if is_text_ext(&entry.path) {
            let _ = Command::new(sibling_exe("obuntu-win-shell.exe"))
                .arg("--notes")
                .arg(&entry.path)
                .spawn();
        } else {
            open_path_shell(&entry.path);
        }
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEWHEEL => {
            let delta = ((wparam >> 16) as u16) as i16;
            if let Some(lock) = APP.get() {
                if let Ok(mut app) = lock.lock() {
                    if delta < 0 && app.browser.selected + 1 < app.browser.filtered.len() {
                        app.browser.selected = (app.browser.selected + 3).min(app.browser.filtered.len() - 1);
                    } else if delta > 0 {
                        app.browser.selected = app.browser.selected.saturating_sub(3);
                    }
                    if app.browser.selected < app.browser.scroll {
                        app.browser.scroll = app.browser.selected;
                    }
                }
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            if let Some(lock) = APP.get() {
                if let Ok(mut app) = lock.lock() {
                    if x < SIDEBAR_W && y > HEADER_H {
                        let idx = ((y - HEADER_H - 8) / ROW_H) as usize;
                        if let Some(place) = app.browser.places.get(idx).cloned() {
                            app.browser.navigate(place.path);
                            let title = to_wide(&format!("Flea — {}", app.browser.cwd.display()));
                            SetWindowTextW(hwnd, title.as_ptr());
                        }
                    } else if x >= SIDEBAR_W && y > HEADER_H {
                        let row = ((y - HEADER_H - 6) / ROW_H) as usize + app.browser.scroll;
                        if row < app.browser.filtered.len() {
                            app.browser.selected = row;
                            if msg == WM_LBUTTONDBLCLK {
                                open_selected(&mut app, hwnd);
                            }
                        }
                    }
                }
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_KEYDOWN => {
            let vk = wparam as u32;
            if let Some(lock) = APP.get() {
                if let Ok(mut app) = lock.lock() {
                    if app.browser.filter_mode {
                        match vk {
                            0x1B => {
                                app.browser.filter_mode = false;
                                app.browser.filter.clear();
                                app.browser.apply_filter();
                            }
                            0x0D => {
                                app.browser.filter_mode = false;
                            }
                            0x08 => {
                                app.browser.filter.pop();
                                app.browser.apply_filter();
                            }
                            _ => {}
                        }
                    } else {
                        match vk {
                            0x26 | 0x4B => {
                                // Up / K
                                app.browser.selected = app.browser.selected.saturating_sub(1);
                                if app.browser.selected < app.browser.scroll {
                                    app.browser.scroll = app.browser.selected;
                                }
                            }
                            0x28 | 0x4A => {
                                // Down / J
                                if app.browser.selected + 1 < app.browser.filtered.len() {
                                    app.browser.selected += 1;
                                }
                            }
                            0x0D => open_selected(&mut app, hwnd),
                            0x08 => {
                                app.browser.go_parent();
                                let title = to_wide(&format!("Flea — {}", app.browser.cwd.display()));
                                SetWindowTextW(hwnd, title.as_ptr());
                            }
                            0x20 => {
                                app.browser.show_preview = !app.browser.show_preview;
                            }
                            0x48 => {
                                app.browser.show_hidden = !app.browser.show_hidden;
                                app.browser.reload();
                            }
                            0x52 => {
                                app.browser.reload();
                            }
                            0x4E => {
                                // N -> New Folder
                                if let Err(e) = app.browser.create_new_folder() {
                                    app.browser.status_msg = e;
                                }
                            }
                            0x43 => {
                                // C -> Yank selected file/dir for paste
                                if let Some(entry) = app.browser.selected_entry().cloned() {
                                    app.browser.status_msg = format!("Copied: {}", entry.name);
                                    app.yanked_path = Some(entry.path);
                                }
                            }
                            0x50 => {
                                // P -> Paste yanked item into current directory
                                if let Some(src) = app.yanked_path.clone() {
                                    if let Err(e) = app.browser.copy_item_to_cwd(&src) {
                                        app.browser.status_msg = e;
                                    }
                                }
                            }
                            0x54 => {
                                let cwd = app.browser.cwd.clone();
                                if Command::new("wt.exe").args(["-d", &cwd.display().to_string()]).spawn().is_err() {
                                    let _ = Command::new("powershell.exe").current_dir(&cwd).spawn();
                                }
                            }
                            0x2E => {
                                // Delete -> Windows Recycle Bin
                                if let Some(entry) = app.browser.selected_entry().cloned() {
                                    if send_to_recycle_bin(&entry.path) {
                                        app.browser.reload();
                                        app.browser.status_msg = format!("Recycled {}", entry.name);
                                    }
                                }
                            }
                            0xBF => {
                                // '/' starts instant filter
                                app.browser.filter_mode = true;
                                app.browser.filter.clear();
                            }
                            _ => {}
                        }
                    }
                }
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_CHAR => {
            if let Some(ch) = char::from_u32(wparam as u32) {
                if !ch.is_control() {
                    if let Some(lock) = APP.get() {
                        if let Ok(mut app) = lock.lock() {
                            if app.browser.filter_mode && ch != '/' {
                                app.browser.filter.push(ch);
                                app.browser.apply_filter();
                                InvalidateRect(hwnd, std::ptr::null(), 0);
                            }
                        }
                    }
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
                right: 1080,
                bottom: 680,
            };
            GetClientRect(hwnd, &mut rc);

            if let Some(lock) = APP.get() {
                if let Ok(mut app) = lock.lock() {
                    let c = app.theme.colors.clone();
                    let bg_brush = CreateSolidBrush(hex_to_colorref(&c.bg));
                    let surf_brush = CreateSolidBrush(hex_to_colorref(&c.surface));
                    let accent_brush = CreateSolidBrush(hex_to_colorref(&c.accent));
                    let border_brush = CreateSolidBrush(hex_to_colorref(&c.border));

                    FillRect(hdc, &rc, bg_brush);
                    SetBkMode(hdc, TRANSPARENT as i32);

                    let font_ui = make_font(13, false, false);
                    let font_bold = make_font(13, true, false);
                    let font_mono = make_font(12, false, true);

                    // Header bar (path + filter)
                    let header_rc = RECT {
                        left: 0,
                        top: 0,
                        right: rc.right,
                        bottom: HEADER_H,
                    };
                    FillRect(hdc, &header_rc, surf_brush);
                    SelectObject(hdc, font_bold as _);
                    SetTextColor(hdc, hex_to_colorref(&c.fg));
                    let header_text = if app.browser.filter_mode {
                        format!("{}   [Filter: {}_]", app.browser.cwd.display(), app.browser.filter)
                    } else if !app.browser.filter.is_empty() {
                        format!("{}   [Filtered: {}]", app.browser.cwd.display(), app.browser.filter)
                    } else {
                        app.browser.cwd.display().to_string()
                    };
                    let mut h_txt = RECT {
                        left: 12,
                        top: 0,
                        right: rc.right - 12,
                        bottom: HEADER_H,
                    };
                    let hw = to_wide(&header_text);
                    DrawTextW(hdc, hw.as_ptr(), -1, &mut h_txt, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);

                    // Sidebar (Places + Windows Drives)
                    let sb_rc = RECT {
                        left: 0,
                        top: HEADER_H,
                        right: SIDEBAR_W,
                        bottom: rc.bottom - FOOTER_H,
                    };
                    FillRect(hdc, &sb_rc, surf_brush);
                    let sb_div = RECT {
                        left: SIDEBAR_W,
                        top: HEADER_H,
                        right: SIDEBAR_W + 1,
                        bottom: rc.bottom - FOOTER_H,
                    };
                    FillRect(hdc, &sb_div, border_brush);

                    SelectObject(hdc, font_ui as _);
                    let mut sy = HEADER_H + 8;
                    for place in &app.browser.places {
                        let active = app.browser.cwd == place.path;
                        let prc = RECT {
                            left: 8,
                            top: sy,
                            right: SIDEBAR_W - 8,
                            bottom: sy + ROW_H - 2,
                        };
                        if active {
                            FillRect(hdc, &prc, accent_brush);
                            SetTextColor(hdc, hex_to_colorref(on_color(&c.accent)));
                        } else {
                            SetTextColor(hdc, hex_to_colorref(&c.fg));
                        }
                        let mut ptxt = RECT {
                            left: prc.left + 8,
                            top: prc.top,
                            right: prc.right - 4,
                            bottom: prc.bottom,
                        };
                        let pw = to_wide(&place.label);
                        DrawTextW(hdc, pw.as_ptr(), -1, &mut ptxt, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
                        sy += ROW_H;
                    }

                    // Main file list area
                    let preview_w = if app.browser.show_preview && rc.right > 760 { 320 } else { 0 };
                    let list_right = rc.right - preview_w;
                    let list_h = (rc.bottom - FOOTER_H - HEADER_H - 12).max(ROW_H);
                    let visible_rows = (list_h / ROW_H).max(1) as usize;
                    if app.browser.selected >= app.browser.scroll + visible_rows {
                        app.browser.scroll = app.browser.selected + 1 - visible_rows;
                    }

                    let mut ly = HEADER_H + 6;
                    for (offset, entry) in app
                        .browser
                        .filtered
                        .iter()
                        .skip(app.browser.scroll)
                        .take(visible_rows)
                        .enumerate()
                    {
                        let idx = app.browser.scroll + offset;
                        let sel = idx == app.browser.selected;
                        let rrc = RECT {
                            left: SIDEBAR_W + 8,
                            top: ly,
                            right: list_right - 8,
                            bottom: ly + ROW_H - 2,
                        };
                        if sel {
                            FillRect(hdc, &rrc, accent_brush);
                            SetTextColor(hdc, hex_to_colorref(on_color(&c.accent)));
                        } else if entry.is_dir {
                            SetTextColor(hdc, hex_to_colorref(&c.cyan));
                        } else {
                            SetTextColor(hdc, hex_to_colorref(&c.fg));
                        }

                        let label = if entry.is_dir {
                            format!("[DIR]  {}", entry.name)
                        } else {
                            format!("       {}", entry.name)
                        };
                        let mut nrc = RECT {
                            left: rrc.left + 8,
                            top: rrc.top,
                            right: rrc.right - 84,
                            bottom: rrc.bottom,
                        };
                        let nw = to_wide(&label);
                        DrawTextW(hdc, nw.as_ptr(), -1, &mut nrc, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);

                        if !entry.is_dir {
                            if !sel {
                                SetTextColor(hdc, hex_to_colorref(&c.muted));
                            }
                            let mut src = RECT {
                                left: rrc.right - 80,
                                top: rrc.top,
                                right: rrc.right - 8,
                                bottom: rrc.bottom,
                            };
                            let sw = to_wide(&format_size(entry.size_bytes));
                            DrawTextW(hdc, sw.as_ptr(), -1, &mut src, DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
                        }
                        ly += ROW_H;
                    }

                    // Right Quick Look preview pane
                    if preview_w > 0 {
                        let pdiv = RECT {
                            left: list_right,
                            top: HEADER_H,
                            right: list_right + 1,
                            bottom: rc.bottom - FOOTER_H,
                        };
                        FillRect(hdc, &pdiv, border_brush);

                        SelectObject(hdc, font_mono as _);
                        SetTextColor(hdc, hex_to_colorref(&c.muted));
                        let lines = app.browser.preview_lines(visible_rows);
                        let mut py = HEADER_H + 10;
                        for (i, line) in lines.iter().enumerate() {
                            if i < 2 {
                                SetTextColor(hdc, hex_to_colorref(&c.fg));
                            } else {
                                SetTextColor(hdc, hex_to_colorref(&c.muted));
                            }
                            let mut lrc = RECT {
                                left: list_right + 12,
                                top: py,
                                right: rc.right - 10,
                                bottom: py + 18,
                            };
                            let lw = to_wide(line);
                            DrawTextW(hdc, lw.as_ptr(), -1, &mut lrc, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
                            py += 18;
                        }
                    }

                    // Footer status & shortcut hint bar
                    let foot_rc = RECT {
                        left: 0,
                        top: rc.bottom - FOOTER_H,
                        right: rc.right,
                        bottom: rc.bottom,
                    };
                    FillRect(hdc, &foot_rc, surf_brush);
                    SelectObject(hdc, font_ui as _);
                    SetTextColor(hdc, hex_to_colorref(&c.muted));
                    let foot_text = format!(
                        " {}   |   Enter: Open · Bksp: Up · /: Filter · Space: Preview · N: NewDir · C/P: Copy/Paste · H: Hidden · T: Term · Del: Recycle",
                        app.browser.status_msg
                    );
                    let mut ftxt = foot_rc;
                    let fw = to_wide(&foot_text);
                    DrawTextW(hdc, fw.as_ptr(), -1, &mut ftxt, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);

                    DeleteObject(font_ui as _);
                    DeleteObject(font_bold as _);
                    DeleteObject(font_mono as _);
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

pub fn run(start_dir: PathBuf) -> Result<(), String> {
    unsafe {
        let _ = windows_sys::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        );
    }
    let cur_dir = default_state_root().join("current");
    let theme = load_active_theme(Some(&cur_dir));
    let browser = BrowserState::open(start_dir);
    let title = format!("Flea — {}", browser.cwd.display());

    let _ = APP.set(Mutex::new(GuiApp {
        browser,
        theme: theme.clone(),
        yanked_path: None,
    }));

    let class_name = to_wide("ObuntuWinFilesClass");
    let wc = WNDCLASSW {
        lpfnWndProc: Some(wnd_proc),
        lpszClassName: class_name.as_ptr(),
        style: 0x0008, // CS_DBLCLKS
        ..unsafe { std::mem::zeroed() }
    };
    unsafe { RegisterClassW(&wc) };

    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class_name.as_ptr(),
            to_wide(&title).as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            120,
            80,
            1080,
            680,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null(),
        )
    };
    if hwnd.is_null() {
        return Err("CreateWindowExW for obuntu-win-files failed".into());
    }

    let dark: BOOL = if theme.is_light() { 0 } else { 1 };
    let corner = DWMWCP_ROUND as u32;
    let border = hex_to_colorref(&theme.colors.accent);
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            &dark as *const BOOL as *const _,
            std::mem::size_of::<BOOL>() as u32,
        );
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
// Native Lightweight Win32/GDI+ Image Viewer (Replaces Windows Photos & Paint)
// ============================================================================

#[repr(C)]
struct GdiplusStartupInput {
    gdiplus_version: u32,
    debug_event_callback: usize,
    suppress_background_thread: i32,
    suppress_external_codecs: i32,
}

type FnGdiplusStartup =
    unsafe extern "system" fn(*mut usize, *const GdiplusStartupInput, *mut std::ffi::c_void) -> i32;
type FnGdiplusShutdown = unsafe extern "system" fn(usize);
type FnGdipCreateFromHDC = unsafe extern "system" fn(
    windows_sys::Win32::Graphics::Gdi::HDC,
    *mut *mut std::ffi::c_void,
) -> i32;
type FnGdipDeleteGraphics = unsafe extern "system" fn(*mut std::ffi::c_void) -> i32;
type FnGdipLoadImageFromFile =
    unsafe extern "system" fn(*const u16, *mut *mut std::ffi::c_void) -> i32;
type FnGdipDisposeImage = unsafe extern "system" fn(*mut std::ffi::c_void) -> i32;
type FnGdipGetImageWidth = unsafe extern "system" fn(*mut std::ffi::c_void, *mut u32) -> i32;
type FnGdipGetImageHeight = unsafe extern "system" fn(*mut std::ffi::c_void, *mut u32) -> i32;
type FnGdipDrawImageRectI =
    unsafe extern "system" fn(*mut std::ffi::c_void, *mut std::ffi::c_void, i32, i32, i32, i32) -> i32;

struct ImageViewerState {
    theme: Theme,
    path: PathBuf,
    image: *mut std::ffi::c_void,
    img_w: u32,
    img_h: u32,
    create_from_hdc: FnGdipCreateFromHDC,
    delete_graphics: FnGdipDeleteGraphics,
    draw_image_rect: FnGdipDrawImageRectI,
}

unsafe impl Send for ImageViewerState {}

static IMG_VIEWER: OnceLock<Mutex<ImageViewerState>> = OnceLock::new();

unsafe extern "system" fn viewer_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_KEYDOWN => {
            let vk = wparam as u32;
            if vk == 0x1B || vk == b'Q' as u32 {
                PostQuitMessage(0);
                return 0;
            }
            0
        }
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut rc = RECT { left: 0, top: 0, right: 800, bottom: 600 };
            GetClientRect(hwnd, &mut rc);
            if let Some(lock) = IMG_VIEWER.get() {
                if let Ok(st) = lock.lock() {
                    let bg = CreateSolidBrush(hex_to_colorref(&st.theme.colors.bg));
                    FillRect(hdc, &rc, bg);
                    DeleteObject(bg as _);

                    let avail_w = (rc.right - rc.left - 24).max(1);
                    let avail_h = (rc.bottom - rc.top - 48).max(1);
                    if !st.image.is_null() && st.img_w > 0 && st.img_h > 0 {
                        let scale = (avail_w as f64 / st.img_w as f64)
                            .min(avail_h as f64 / st.img_h as f64)
                            .min(1.0);
                        let dw = ((st.img_w as f64 * scale) as i32).max(1);
                        let dh = ((st.img_h as f64 * scale) as i32).max(1);
                        let dx = (rc.right - dw) / 2;
                        let dy = ((rc.bottom - 24) - dh) / 2;

                        let mut gfx: *mut std::ffi::c_void = std::ptr::null_mut();
                        if (st.create_from_hdc)(hdc, &mut gfx) == 0 && !gfx.is_null() {
                            (st.draw_image_rect)(gfx, st.image, dx, dy, dw, dh);
                            (st.delete_graphics)(gfx);
                        }
                    }

                    // Bottom info bar
                    let surf = CreateSolidBrush(hex_to_colorref(&st.theme.colors.surface));
                    let foot = RECT { left: 0, top: rc.bottom - 24, right: rc.right, bottom: rc.bottom };
                    FillRect(hdc, &foot, surf);
                    DeleteObject(surf as _);
                    let font = make_font(12, false, false);
                    SelectObject(hdc, font as _);
                    SetBkMode(hdc, TRANSPARENT as i32);
                    SetTextColor(hdc, hex_to_colorref(&st.theme.colors.muted));
                    let info = format!(
                        " {}  ({}x{})   |   Esc / Q: Close  —  Obuntu Flea Native Image Viewer",
                        st.path.file_name().and_then(|s| s.to_str()).unwrap_or("image"),
                        st.img_w,
                        st.img_h
                    );
                    let mut irc = foot;
                    let iw = to_wide(&info);
                    DrawTextW(hdc, iw.as_ptr(), -1, &mut irc, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
                    DeleteObject(font as _);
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

pub fn run_image_viewer(path: PathBuf) -> Result<(), String> {
    if !path.is_file() {
        return Err(format!("image not found: {}", path.display()));
    }
    let dll = unsafe { LoadLibraryW(to_wide("gdiplus.dll").as_ptr()) };
    if dll.is_null() {
        return Err("failed to load gdiplus.dll".into());
    }

    macro_rules! load_fn {
        ($name:expr, $ty:ty) => {{
            let sym = unsafe { GetProcAddress(dll, concat!($name, "\0").as_ptr()) };
            match sym {
                Some(f) => unsafe { std::mem::transmute::<_, $ty>(f) },
                None => return Err(format!("gdiplus missing {}", $name)),
            }
        }};
    }

    let startup = load_fn!("GdiplusStartup", FnGdiplusStartup);
    let shutdown = load_fn!("GdiplusShutdown", FnGdiplusShutdown);
    let create_from_hdc = load_fn!("GdipCreateFromHDC", FnGdipCreateFromHDC);
    let delete_graphics = load_fn!("GdipDeleteGraphics", FnGdipDeleteGraphics);
    let load_image = load_fn!("GdipLoadImageFromFile", FnGdipLoadImageFromFile);
    let dispose_image = load_fn!("GdipDisposeImage", FnGdipDisposeImage);
    let get_w = load_fn!("GdipGetImageWidth", FnGdipGetImageWidth);
    let get_h = load_fn!("GdipGetImageHeight", FnGdipGetImageHeight);
    let draw_rect = load_fn!("GdipDrawImageRectI", FnGdipDrawImageRectI);

    let mut token: usize = 0;
    let input = GdiplusStartupInput {
        gdiplus_version: 1,
        debug_event_callback: 0,
        suppress_background_thread: 0,
        suppress_external_codecs: 0,
    };
    if unsafe { startup(&mut token, &input, std::ptr::null_mut()) } != 0 {
        return Err("GdiplusStartup failed".into());
    }

    let mut image: *mut std::ffi::c_void = std::ptr::null_mut();
    let pw = to_wide(&path.display().to_string());
    if unsafe { load_image(pw.as_ptr(), &mut image) } != 0 || image.is_null() {
        unsafe { shutdown(token) };
        return Err(format!("failed to decode image: {}", path.display()));
    }

    let mut img_w = 0u32;
    let mut img_h = 0u32;
    unsafe {
        get_w(image, &mut img_w);
        get_h(image, &mut img_h);
    }

    let cur_dir = default_state_root().join("current");
    let theme = load_active_theme(Some(&cur_dir));
    let title = format!(
        "Obuntu View — {} ({}x{})",
        path.file_name().and_then(|s| s.to_str()).unwrap_or("image"),
        img_w,
        img_h
    );

    let _ = IMG_VIEWER.set(Mutex::new(ImageViewerState {
        theme: theme.clone(),
        path,
        image,
        img_w,
        img_h,
        create_from_hdc,
        delete_graphics,
        draw_image_rect: draw_rect,
    }));

    let class_name = to_wide("ObuntuWinImageViewerClass");
    let wc = WNDCLASSW {
        lpfnWndProc: Some(viewer_wnd_proc),
        lpszClassName: class_name.as_ptr(),
        ..unsafe { std::mem::zeroed() }
    };
    unsafe { RegisterClassW(&wc) };

    let win_w = (img_w as i32 + 48).clamp(480, 1280);
    let win_h = (img_h as i32 + 72).clamp(360, 860);
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class_name.as_ptr(),
            to_wide(&title).as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            140,
            90,
            win_w,
            win_h,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null(),
        )
    };
    if !hwnd.is_null() {
        let dark: BOOL = if theme.is_light() { 0 } else { 1 };
        let corner = DWMWCP_ROUND as u32;
        let border = hex_to_colorref(&theme.colors.accent);
        unsafe {
            DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE as u32, &dark as *const BOOL as *const _, std::mem::size_of::<BOOL>() as u32);
            DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE as u32, &corner as *const u32 as *const _, std::mem::size_of::<u32>() as u32);
            DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR as u32, &border as *const u32 as *const _, std::mem::size_of::<u32>() as u32);
            ShowWindow(hwnd, SW_SHOW);
        }
        let mut msg: MSG = unsafe { std::mem::zeroed() };
        while unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) } > 0 {
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    unsafe {
        dispose_image(image);
        shutdown(token);
    }
    Ok(())
}
