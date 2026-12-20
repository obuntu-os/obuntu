//! Per-app process identity: every Mac program runs as its own named Linux process.
//!
//! `obuntu-mac-aot exec <App>` re-executes itself once with `argv[0]` set to the Mach-O
//! executable's name (`Spotify`, `Spotify Helper (GPU)`, ...) and sets the kernel task name, so
//! `ps`, `top`/`btop`, `pgrep`, the system monitor, journald and coredumps list the app itself
//! rather than the runtime. Helper processes the app spawns go through the same path and get
//! their own names.

use std::ffi::CString;
use std::os::unix::process::CommandExt;
use std::path::Path;

/// Linux `TASK_COMM_LEN` minus the terminating NUL.
const TASK_COMM_MAX: usize = 15;
const PR_SET_NAME: i32 = 15;

extern "C" {
    fn prctl(option: i32, arg2: usize, arg3: usize, arg4: usize, arg5: usize) -> i32;
}

/// The process name for a Mach-O executable: its file name.
pub fn app_process_name(macho: &Path) -> Option<String> {
    macho.file_name().map(|n| n.to_string_lossy().into_owned()).filter(|n| !n.is_empty())
}

/// Truncates `name` to the kernel task-name limit on a UTF-8 character boundary.
pub fn task_comm(name: &str) -> &str {
    let mut end = name.len().min(TASK_COMM_MAX);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    &name[..end]
}

/// Makes this process carry the app's name. Re-execs at most once (when `argv[0]` is not yet
/// the app name); returns normally in the renamed process.
pub fn adopt(macho: &Path) {
    let Some(name) = app_process_name(macho) else { return };
    let mut args = std::env::args_os();
    let argv0 = args.next();
    if argv0.as_deref() != Some(std::ffi::OsStr::new(&name)) {
        if let Ok(exe) = std::env::current_exe() {
            // `exec` only returns on failure; fall through and keep running under the old name.
            let _ = std::process::Command::new(exe).arg0(&name).args(args).exec();
        }
    }
    if let Ok(comm) = CString::new(task_comm(&name)) {
        unsafe { prctl(PR_SET_NAME, comm.as_ptr() as usize, 0, 0, 0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_come_from_the_mach_o_executable() {
        let p = Path::new("/Apps/Spotify.app/Contents/Frameworks/Spotify Helper (GPU).app/Contents/MacOS/Spotify Helper (GPU)");
        assert_eq!(app_process_name(p).as_deref(), Some("Spotify Helper (GPU)"));
        assert_eq!(task_comm("Spotify Helper (GPU)"), "Spotify Helper ");
        // 8 × two-byte "Ä" = 16 bytes: byte 15 splits a character, so keep 7 characters.
        assert_eq!(task_comm("ÄÄÄÄÄÄÄÄ"), "ÄÄÄÄÄÄÄ");
        assert_eq!(task_comm("MSTeams"), "MSTeams");
    }
}
