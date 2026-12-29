//! The terminal's library: `termcap`, `terminfo`, `curses` and its panels. A Mac's is the same as
//! Linux's, older by some versions, so programs use the one that is here. It is only looked for by
//! name, as most apps have no use for it and would have it in memory.
//!
//! Left out are those that share structures that have since grown (`setcchar`, `wadd_wch`, the
//! mouse) or files of the C library (`getwin`, `putwin`).

use std::ffi::{c_char, c_int, c_void, CString};
use std::sync::OnceLock;

const TERMINFO: &str = "BC COLS LINES PC TABSIZE UP acs_map baudrate cbreak curs_set def_prog_mode def_shell_mode delay_output erasechar flushinp halfdelay has_ic has_il has_key idcok idlok intrflush keyname keypad killchar longname meta napms newscr nocbreak nodelay noqiflush noraw notimeout ospeed putp qiflush raw reset_prog_mode reset_shell_mode resetty savetty set_tabsize setupterm stdscr termname tgetent tgetflag tgetnum tgetstr tgoto tigetflag tigetnum tigetstr tparm tputs typeahead unctrl use_env wtimeout cur_term ttytype del_curterm set_curterm restartterm";
const CURSES: &str = "COLORS COLOR_PAIRS ESCDELAY beep can_change_color clearok color_content copywin delwin derwin doupdate echo endwin filter flash getattrs getbegx getbegy getbkgd getcurx getcury getmaxx getmaxy getparx getpary has_colors immedok init_color init_pair initscr is_leaveok is_linetouched is_pad is_term_resized is_wintouched isendwin leaveok mvderwin mvwin newpad newwin nl noecho nonl overlay overwrite pair_content pechochar pnoutrefresh prefresh redrawwin resize_term resizeterm scrollok set_escdelay start_color subpad subwin syncok termattrs unget_wch ungetch use_default_colors waddch waddnstr waddnwstr wattr_off wattr_on wattrset wbkgd wbkgdset wborder wchgat wclear wclrtobot wclrtoeol wcursyncup wdelch wechochar wenclose werase wget_wch wgetch wgetnstr whline winch winnstr wins_nwstr winsch winsdelln winsnstr wmove wnoutrefresh wredrawln wrefresh wresize wscrl wsetscrreg wsyncdown wsyncup wtouchln wvline printw wprintw mvprintw mvwprintw curscr newterm set_term delscreen dupwin touchwin untouchwin";
const PANELS: &str = "bottom_panel del_panel hide_panel move_panel new_panel panel_above panel_below panel_hidden panel_userptr replace_panel set_panel_userptr show_panel top_panel update_panels panel_window";

fn library(at: &'static OnceLock<usize>, name: &std::ffi::CStr) -> *mut c_void {
    extern "C" {
        fn dlopen(name: *const c_char, how: c_int) -> *mut c_void;
    }
    const LAZY: c_int = 1;
    *at.get_or_init(|| unsafe { dlopen(name.as_ptr(), LAZY) } as usize) as *mut c_void
}
/// A function or variable of these, by its name in C.
pub(crate) fn find(name: &str) -> Option<usize> {
    extern "C" {
        fn dlsym(of: *mut c_void, name: *const c_char) -> *mut c_void;
    }
    // What a program for another processor gives to be called back cannot be called from there.
    if crate::arm64_nest::any_image() {
        return None;
    }
    static ALL: [OnceLock<usize>; 3] = [const { OnceLock::new() }; 3];
    let kinds = [(TERMINFO, c"libtinfo.so.6"), (CURSES, c"libncursesw.so.6"), (PANELS, c"libpanelw.so.6")];
    let i = kinds.iter().position(|k| k.0.split(' ').any(|n| n == name))?;
    let l = library(&ALL[i], kinds[i].1);
    let c = CString::new(name).ok()?;
    let p = if l.is_null() { std::ptr::null_mut() } else { unsafe { dlsym(l, c.as_ptr()) } };
    (!p.is_null()).then_some(p as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_terminal_can_do_is_known() {
        let Some(open) = find("tgetent") else {
            eprintln!("libtinfo is not here; skipping");
            return;
        };
        let open: extern "C" fn(*mut c_char, *const c_char) -> c_int = unsafe { std::mem::transmute(open) };
        assert_eq!(open(std::ptr::null_mut(), c"xterm".as_ptr()), 1);
        let number: extern "C" fn(*const c_char) -> c_int = unsafe { std::mem::transmute(find("tgetnum").unwrap()) };
        assert_eq!(number(c"co".as_ptr()), 80);
        assert!(find("stdscr").is_some() && find("setcchar").is_none() && find("strlen").is_none());
    }
}
