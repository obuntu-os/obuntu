//! Starting other programs: a Mac's own run with this engine, and a few that a Mac has are found
//! under other names here or done by what is here.

use std::ffi::{c_char, c_int, c_void, CStr, CString, OsStr};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

const NOT_FOUND: c_int = 2;
const BAD_ADDRESS: c_int = 14;

fn is_mac_program(path: &Path) -> bool {
    let mut head = [0u8; 4];
    let read = std::fs::File::open(path).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut head));
    read.is_ok() && matches!(u32::from_le_bytes(head), 0xfeed_facf | 0xfeed_face | 0xbeba_feca)
}
/// The command line that runs a Mac program with this engine, up to the program's own
/// arguments; `None` for a program that runs by itself.
pub fn engine_command(path: &str) -> Option<Vec<String>> {
    let engine = std::env::current_exe().ok().filter(|_| is_mac_program(Path::new(path)))?;
    Some([&engine.to_string_lossy(), "exec", path, "--arch", "auto", "--"].map(str::to_owned).into())
}

struct User {
    name: Vec<u8>,
    shell: Vec<u8>,
}
fn me() -> Option<User> {
    extern "C" {
        fn getuid() -> u32;
    }
    // SAFETY: always works.
    let id = unsafe { getuid() }.to_string();
    let all = std::fs::read("/etc/passwd").ok()?;
    let mut entry = all.split(|&c| c == b'\n').map(|l| l.split(|&c| c == b':').collect::<Vec<_>>()).find(|f| f.len() >= 7 && f[2] == id.as_bytes()).map(|f| User { name: f[0].into(), shell: f[6].into() })?;
    if entry.shell.is_empty() {
        entry.shell = b"/bin/sh".into();
    }
    Some(entry)
}

/// What to run for a program and its arguments, the first of which is its name for itself.
/// `None` when it is run as it is.
fn plan(path: &[u8], argv: &[Vec<u8>], user: &dyn Fn() -> Option<User>, there: &dyn Fn(&[u8]) -> bool) -> Option<(Vec<u8>, Vec<Vec<u8>>)> {
    match path {
        b"/usr/bin/login" => {
            // `login -flp user command…`: asks for no password when it is for who asks, and that
            // needs no more rights here. What it does else is for a terminal's first program.
            let mut rest = argv.iter().skip(1);
            let mut unasked = false;
            let mut name = None;
            while let Some(a) = rest.next() {
                if !a.starts_with(b"-") {
                    name = Some(a);
                    break;
                }
                unasked |= a.contains(&b'f');
                if a == b"-h" {
                    rest.next();
                }
            }
            let user = user()?;
            if !unasked || name.is_some_and(|n| *n != user.name) {
                return None;
            }
            let command: Vec<Vec<u8>> = rest.cloned().collect();
            if let Some(program) = command.first() {
                let program = program.clone();
                return Some(plan(&program, &command, &|| None, there).unwrap_or((program, command)));
            }
            // A shell knows by a dash before its name that it is the first.
            let base = user.shell.rsplit(|&c| c == b'/').next().unwrap_or(b"sh");
            let own = [b"-", base].concat();
            Some((user.shell, vec![own]))
        }
        // A Mac's usual shell, to run a line in. It leaves out its start-up files with `-f`,
        // which `bash` does for a line without being told.
        b"/bin/zsh" if !there(path) => {
            let line = argv.iter().position(|a| a.starts_with(b"-") && a.ends_with(b"c"))?;
            let plain: Vec<u8> = argv[line].iter().copied().filter(|c| !matches!(c, b'f')).collect();
            let mut argv = argv.to_vec();
            argv[line] = plain;
            Some((b"/bin/bash".into(), argv))
        }
        _ => None,
    }
}
/// The same with the engine before a Mac program.
fn whole_plan(path: &[u8], argv: &[Vec<u8>]) -> Option<(Vec<u8>, Vec<Vec<u8>>)> {
    let changed = plan(path, argv, &me, &|p| Path::new(OsStr::from_bytes(p)).exists());
    let (p, a) = changed.as_ref().map_or((path, argv), |(p, a)| (&p[..], &a[..]));
    if let Some(engine) = std::str::from_utf8(p).ok().and_then(engine_command) {
        let mut all: Vec<Vec<u8>> = engine.into_iter().map(String::into_bytes).collect();
        all.extend(a.iter().skip(1).cloned());
        return Some((all[0].clone(), all));
    }
    changed
}

/// Where a program named without a folder is.
fn in_path(name: &[u8]) -> Option<PathBuf> {
    let list = std::env::var_os("PATH").unwrap_or_else(|| "/usr/bin:/bin".into());
    std::env::split_paths(&list).map(|d| d.join(OsStr::from_bytes(name))).find(|p| {
        use std::os::unix::fs::PermissionsExt;
        p.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    })
}

/// A program and its arguments as C has them.
struct Line {
    path: CString,
    _args: Vec<CString>,
    argv: Vec<*const c_char>,
}
fn words(argv: *const *const c_char) -> Vec<Vec<u8>> {
    let mut all = Vec::new();
    if argv.is_null() {
        return all;
    }
    // SAFETY: a list that ends in null, of the caller's.
    unsafe {
        let mut p = argv;
        while !(*p).is_null() {
            all.push(CStr::from_ptr(*p).to_bytes().to_vec());
            p = p.add(1);
        }
    }
    all
}
/// What to run instead, if anything.
fn line(path: *const c_char, argv: *const *const c_char, look: bool) -> Option<Line> {
    // SAFETY: the caller's text.
    let given = unsafe { CStr::from_ptr(path) }.to_bytes();
    let found = if look && !given.contains(&b'/') { in_path(given)?.into_os_string().into_encoded_bytes() } else { given.to_vec() };
    let (path, args) = whole_plan(&found, &words(argv))?;
    let args: Vec<CString> = args.into_iter().filter_map(|a| CString::new(a).ok()).collect();
    let mut argv: Vec<*const c_char> = args.iter().map(|a| a.as_ptr()).collect();
    argv.push(std::ptr::null());
    Some(Line { path: CString::new(path).ok()?, _args: args, argv })
}

extern "C" {
    fn __errno_location() -> *mut c_int;
}
mod host {
    use super::*;
    extern "C" {
        pub fn execve(path: *const c_char, argv: *const *const c_char, env: *const *const c_char) -> c_int;
        pub fn execvp(file: *const c_char, argv: *const *const c_char) -> c_int;
        pub fn execv(path: *const c_char, argv: *const *const c_char) -> c_int;
        pub fn posix_spawn(pid: *mut c_int, path: *const c_char, files: *const c_void, how: *const c_void, argv: *const *const c_char, env: *const *const c_char) -> c_int;
        pub fn posix_spawnp(pid: *mut c_int, file: *const c_char, files: *const c_void, how: *const c_void, argv: *const *const c_char, env: *const *const c_char) -> c_int;
    }
}
fn no_path() -> c_int {
    // SAFETY: this thread's own.
    unsafe { *__errno_location() = BAD_ADDRESS };
    -1
}
extern "C" fn execve(path: *const c_char, argv: *const *const c_char, env: *const *const c_char) -> c_int {
    if path.is_null() {
        return no_path();
    }
    // SAFETY: the caller's lists, or ones made here that last until this returns, if it does.
    unsafe {
        match line(path, argv, false) {
            Some(l) => host::execve(l.path.as_ptr(), l.argv.as_ptr(), env),
            None => host::execve(path, argv, env),
        }
    }
}
extern "C" fn execv(path: *const c_char, argv: *const *const c_char) -> c_int {
    if path.is_null() {
        return no_path();
    }
    // SAFETY: as above.
    unsafe {
        match line(path, argv, false) {
            Some(l) => host::execv(l.path.as_ptr(), l.argv.as_ptr()),
            None => host::execv(path, argv),
        }
    }
}
extern "C" fn execvp(file: *const c_char, argv: *const *const c_char) -> c_int {
    if file.is_null() {
        return no_path();
    }
    // SAFETY: as above.
    unsafe {
        match line(file, argv, true) {
            Some(l) => host::execv(l.path.as_ptr(), l.argv.as_ptr()),
            None => host::execvp(file, argv),
        }
    }
}
pub extern "C" fn posix_spawn(pid: *mut c_int, path: *const c_char, files: *const c_void, how: *const c_void, argv: *const *const c_char, env: *const *const c_char) -> c_int {
    if path.is_null() {
        return NOT_FOUND;
    }
    let (files, how) = (crate::mach_sys::unwrap_spawn_handle(files), crate::mach_sys::unwrap_spawn_handle(how));
    // SAFETY: as above; the handles are the host's inside of ours.
    unsafe {
        match line(path, argv, false) {
            Some(l) => host::posix_spawn(pid, l.path.as_ptr(), files, how, l.argv.as_ptr(), env),
            None => host::posix_spawn(pid, path, files, how, argv, env),
        }
    }
}
pub extern "C" fn posix_spawnp(pid: *mut c_int, file: *const c_char, files: *const c_void, how: *const c_void, argv: *const *const c_char, env: *const *const c_char) -> c_int {
    if file.is_null() {
        return NOT_FOUND;
    }
    let (files, how) = (crate::mach_sys::unwrap_spawn_handle(files), crate::mach_sys::unwrap_spawn_handle(how));
    // SAFETY: as above.
    unsafe {
        match line(file, argv, true) {
            Some(l) => host::posix_spawn(pid, l.path.as_ptr(), files, how, l.argv.as_ptr(), env),
            None => host::posix_spawnp(pid, file, files, how, argv, env),
        }
    }
}

pub fn register(syms: &mut std::collections::HashMap<&'static str, usize>) {
    type P = *const c_void;
    let all: [(&'static str, P); 5] = [("_execve", execve as P), ("_execv", execv as P), ("_execvp", execvp as P), ("_posix_spawn", posix_spawn as P), ("_posix_spawnp", posix_spawnp as P)];
    syms.extend(all.map(|(n, f)| (n, f as usize)));
}
/// What to run for a program and its arguments, for those that start it themselves.
pub fn command_for(path: &str, args: &[String]) -> (String, Vec<String>) {
    let argv: Vec<Vec<u8>> = std::iter::once(path.as_bytes().to_vec()).chain(args.iter().map(|a| a.as_bytes().to_vec())).collect();
    let text = |b: Vec<u8>| String::from_utf8_lossy(&b).into_owned();
    match whole_plan(path.as_bytes(), &argv) {
        Some((p, a)) => (text(p), a.into_iter().skip(1).map(text).collect()),
        None => (path.into(), args.to_vec()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(path: &str, argv: &[&str], zsh: bool) -> Option<(String, Vec<String>)> {
        let argv: Vec<Vec<u8>> = argv.iter().map(|a| a.as_bytes().to_vec()).collect();
        let user = || Some(User { name: b"ann".into(), shell: b"/bin/bash".into() });
        let t = |b: Vec<u8>| String::from_utf8(b).unwrap();
        plan(path.as_bytes(), &argv, &user, &|_| zsh).map(|(p, a)| (t(p), a.into_iter().map(t).collect()))
    }
    fn is(p: &str, a: &[&str]) -> Option<(String, Vec<String>)> {
        Some((p.into(), a.iter().map(|a| a.to_string()).collect()))
    }
    #[test]
    fn a_terminals_login_runs_what_it_was_given() {
        let line = ["login", "-flp", "ann", "/bin/zsh", "-fc", "exec -a -bash /bin/bash"];
        assert_eq!(run("/usr/bin/login", &line, false), is("/bin/bash", &["/bin/zsh", "-c", "exec -a -bash /bin/bash"]));
        assert_eq!(run("/usr/bin/login", &line, true), is("/bin/zsh", &line[3..]));
        assert_eq!(run("/usr/bin/login", &["login", "-fp", "ann"], true), is("/bin/bash", &["-bash"]));
        // For someone else it is the real one that decides.
        assert_eq!(run("/usr/bin/login", &["login", "-fp", "bob"], true), None);
        assert_eq!(run("/usr/bin/login", &["login", "ann"], true), None);
        assert_eq!(run("/bin/ls", &["ls"], true), None);
    }
}
