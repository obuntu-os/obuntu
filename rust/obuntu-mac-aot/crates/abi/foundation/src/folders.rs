//! `NSDirectoryEnumerator`: goes through a folder and all in it, reading each folder when it
//! comes to it.

use crate::support::*;
use crate::uttypes::is_package;
use std::path::{Path, PathBuf};

const NOT_DEEPER: usize = 1;
const NOT_INTO_PACKAGES: usize = 2;
const NOT_HIDDEN: usize = 4;
const FOLDERS_AFTER: usize = 8;
const FROM_THE_ROOT: usize = 16;

/// One step on the way: a folder's names yet to come, or a folder told of after what is in it.
enum Step {
    Names { folder: PathBuf, left: std::vec::IntoIter<std::ffi::OsString>, level: usize },
    After(PathBuf, usize),
}
#[derive(Default)]
struct Walk {
    root: PathBuf,
    options: usize,
    /// It gives names from the root on, and not addresses.
    names: bool,
    steps: Vec<Step>,
    /// The last that was given, and how deep it is.
    last: Option<(PathBuf, usize)>,
    is_after: bool,
    /// The last one's folder is not gone into yet, as the app may not want that.
    enters: bool,
    handler: Held,
}
const NAME: &str = "NSDirectoryEnumerator";

fn read(folder: &Path) -> std::io::Result<Vec<std::ffi::OsString>> {
    let mut all: Vec<_> = std::fs::read_dir(folder)?.flatten().map(|e| e.file_name()).collect();
    all.sort();
    Ok(all)
}
/// What went wrong with a folder, and whether the app wants to go on.
type Trouble = (PathBuf, std::io::Error);
impl Walk {
    fn enter(&mut self, folder: PathBuf, level: usize) -> Result<(), Trouble> {
        match read(&folder) {
            Ok(all) => {
                self.steps.push(Step::Names { folder, left: all.into_iter(), level });
                Ok(())
            }
            Err(e) => Err((folder, e)),
        }
    }
    fn next(&mut self) -> Result<Option<PathBuf>, Trouble> {
        if std::mem::take(&mut self.enters) {
            if let Some((p, level)) = self.last.clone() {
                self.enter(p, level + 1)?;
            }
        }
        loop {
            let (path, level) = match self.steps.last_mut() {
                None => return Ok(None),
                Some(Step::After(..)) => {
                    let Some(Step::After(p, level)) = self.steps.pop() else { continue };
                    (self.last, self.is_after) = (Some((p.clone(), level)), true);
                    return Ok(Some(p));
                }
                Some(Step::Names { folder, left, level }) => match left.next() {
                    Some(n) => (folder.join(n), *level),
                    None => {
                        self.steps.pop();
                        continue;
                    }
                },
            };
            let hidden = path.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.'));
            if self.options & NOT_HIDDEN != 0 && hidden {
                continue;
            }
            // What only points to a folder is not gone into.
            let deeper = std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir()) && self.options & NOT_DEEPER == 0 && !(self.options & NOT_INTO_PACKAGES != 0 && is_package(&path));
            if deeper && self.options & FOLDERS_AFTER != 0 {
                self.steps.push(Step::After(path.clone(), level));
                self.enter(path, level + 1)?;
                continue;
            }
            (self.last, self.is_after, self.enters) = (Some((path.clone(), level)), false, deeper);
            return Ok(Some(path));
        }
    }
    fn shown(&self, p: &Path) -> Id {
        let own = p.strip_prefix(&self.root).unwrap_or(p);
        if self.names {
            return text(&own.to_string_lossy());
        }
        let is_folder = p.is_dir();
        if self.options & FROM_THE_ROOT != 0 {
            let base = send(class("NSURL"), "fileURLWithPath:isDirectory:", &[text(&self.root.to_string_lossy()) as usize, 1]);
            return send(class("NSURL"), "fileURLWithPath:isDirectory:relativeToURL:", &[text(&own.to_string_lossy()) as usize, is_folder as usize, base as usize]);
        }
        send(class("NSURL"), "fileURLWithPath:isDirectory:", &[text(&p.to_string_lossy()) as usize, is_folder as usize])
    }
}
fn begin(root: PathBuf, names: bool, options: usize, handler: Held) -> Id {
    let mut w = Walk { root: root.clone(), options, names, handler, ..Default::default() };
    let first = w.enter(root, 1);
    if names && first.is_err() {
        // There is nothing to go through where there is no folder.
        return NIL;
    }
    let e = make(class(NAME), w);
    if let Err(t) = first {
        goes_on(e, &t);
    }
    e
}
/// Tells the app what could not be read; false ends it.
fn goes_on(this: Id, (path, error): &Trouble) -> bool {
    let handler = with::<Walk, _>(this, |w| w.handler.clone());
    if handler.get().is_null() {
        return true;
    }
    const NO_PERMISSION: isize = 257;
    const NOT_THERE: isize = 260;
    let code = if error.kind() == std::io::ErrorKind::PermissionDenied { NO_PERMISSION } else { NOT_THERE };
    let url = send(class("NSURL"), "fileURLWithPath:", &[text(&path.to_string_lossy()) as usize]);
    let info = send(class("NSDictionary"), "dictionaryWithObject:forKey:", &[text(&error.to_string()) as usize, text("NSLocalizedDescription") as usize]);
    let e = send(class("NSError"), "errorWithDomain:code:userInfo:", &[text("NSCocoaErrorDomain") as usize, code as usize, info as usize]);
    call(handler.get(), &[url as u64, e as u64]) & 0xff != 0
}
extern "C-unwind" fn next(this: Id, _: Sel) -> Id {
    loop {
        match with::<Walk, _>(this, Walk::next) {
            Ok(None) => return NIL,
            // The app's own code is not in the way of what it asks here.
            Ok(Some(p)) => return with::<Walk, _>(this, |w| w.shown(&p)),
            Err(t) => {
                if !goes_on(this, &t) {
                    with::<Walk, _>(this, |w| w.steps.clear());
                    return NIL;
                }
            }
        }
    }
}
extern "C-unwind" fn rest(this: Id, s: Sel) -> Id {
    let all = std::iter::from_fn(|| Some(next(this, s)).filter(|o| !o.is_null()));
    array(all.collect())
}
extern "C-unwind" fn fast(this: Id, s: Sel, state: *mut crate::collections::NSFastEnumerationState, room: *mut Id, n: usize) -> usize {
    let (Some(st), false) = (unsafe { state.as_mut() }, room.is_null()) else { return 0 };
    static SAME: usize = 0;
    st.state = 1;
    st.items_ptr = room;
    st.mutations_ptr = &SAME;
    // One at a time, as the app may skip what is in it.
    let o = if n == 0 { NIL } else { next(this, s) };
    if o.is_null() {
        return 0;
    }
    unsafe { *room = o };
    1
}
extern "C-unwind" fn skip(this: Id, _: Sel) {
    with::<Walk, _>(this, |w| {
        if std::mem::take(&mut w.enters) {
            return;
        }
        // It was in one already: the rest of that is left out.
        if let (Some((_, level)), false) = (&w.last, w.is_after) {
            let level = *level;
            while matches!(w.steps.last(), Some(Step::Names { level: l, .. }) if *l >= level) {
                w.steps.pop();
            }
        }
    });
}
extern "C-unwind" fn level(this: Id, _: Sel) -> usize {
    with::<Walk, _>(this, |w| w.last.as_ref().map_or(0, |l| l.1))
}
extern "C-unwind" fn is_after(this: Id, _: Sel) -> bool {
    with::<Walk, _>(this, |w| w.is_after)
}
fn attributes(p: &Path) -> Id {
    let m = send(class("NSFileManager"), "defaultManager", &[]);
    send(m, "attributesOfItemAtPath:error:", &[text(&p.to_string_lossy()) as usize, 0])
}
extern "C-unwind" fn of_last(this: Id, _: Sel) -> Id {
    with::<Walk, _>(this, |w| w.last.as_ref().map(|l| l.0.clone())).map_or(NIL, |p| attributes(&p))
}
extern "C-unwind" fn of_root(this: Id, _: Sel) -> Id {
    let p = with::<Walk, _>(this, |w| w.root.clone());
    attributes(&p)
}
extern "C-unwind" fn at_path(_: Id, _: Sel, p: Id) -> Id {
    string(p).filter(|p| !p.is_empty()).map_or(NIL, |p| begin(p.into(), true, 0, Held::default()))
}
extern "C-unwind" fn at_url(_: Id, _: Sel, url: Id, _keys: Id, options: usize, handler: Id) -> Id {
    let Some(p) = crate::url_date::nsurl_to_path(url) else { return NIL };
    begin(p.trim_end_matches('/').to_owned().into(), false, options, keep_block(handler))
}

pub fn register() {
    define::<Walk>(NAME, "NSEnumerator");
    for (s, f) in [
        ("nextObject", next as P),
        ("allObjects", rest as P),
        ("countByEnumeratingWithState:objects:count:", fast as P),
        ("skipDescendants", skip as P),
        ("skipDescendents", skip as P),
        ("level", level as P),
        ("isEnumeratingDirectoryPostOrder", is_after as P),
        ("fileAttributes", of_last as P),
        ("directoryAttributes", of_root as P),
    ] {
        crate::payload::override_method(class(NAME) as *mut _, s, f);
    }
    for (s, f) in [("enumeratorAtPath:", at_path as P), ("enumeratorAtURL:includingPropertiesForKeys:options:errorHandler:", at_url as P)] {
        crate::payload::override_method(class("NSFileManager") as *mut _, s, f);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_gone_through_and_parts_are_left_out() {
        crate::init_foundation_classes();
        let d = std::env::temp_dir().join(format!("walk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for p in ["a/deep/x", "b", ".h", "P.app/in"] {
            std::fs::create_dir_all(d.join(p).parent().unwrap()).unwrap();
            std::fs::write(d.join(p), b"1").unwrap();
        }
        pooled(|| {
            let m = send(class("NSFileManager"), "defaultManager", &[]);
            let root = text(&d.to_string_lossy());
            let of = |e: Id| list(send(e, "allObjects", &[]));
            let e = send(m, "enumeratorAtPath:", &[root as usize]);
            assert_eq!(of(e).into_iter().filter_map(string).collect::<Vec<_>>(), [".h", "P.app", "P.app/in", "a", "a/deep", "a/deep/x", "b"]);
            let e = send(m, "enumeratorAtPath:", &[root as usize]);
            let mut seen = Vec::new();
            loop {
                let n = send(e, "nextObject", &[]);
                let Some(s) = string(n) else { break };
                assert_eq!(send(e, "level", &[]) as usize, s.split('/').count());
                if s == "a" || s == "P.app" {
                    send(e, "skipDescendants", &[]);
                }
                seen.push(s);
            }
            assert_eq!(seen, [".h", "P.app", "a", "b"]);
            let url = send(class("NSURL"), "fileURLWithPath:", &[root as usize]);
            let last = |o: Id| string(send(o, "lastPathComponent", &[])).unwrap();
            let at = |options: usize| of(send(m, "enumeratorAtURL:includingPropertiesForKeys:options:errorHandler:", &[url as usize, 0, options, 0])).into_iter().map(last).collect::<Vec<_>>();
            assert_eq!(at(NOT_HIDDEN | NOT_INTO_PACKAGES), ["P.app", "a", "deep", "x", "b"]);
            assert_eq!(at(NOT_HIDDEN | FOLDERS_AFTER | NOT_INTO_PACKAGES), ["P.app", "x", "deep", "a", "b"]);
            assert_eq!(at(NOT_DEEPER | NOT_HIDDEN), ["P.app", "a", "b"]);
            assert!(send(m, "enumeratorAtPath:", &[text("/no/where") as usize]).is_null());
        });
        std::fs::remove_dir_all(&d).unwrap();
    }
}
