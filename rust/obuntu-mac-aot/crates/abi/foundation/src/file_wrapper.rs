//! `NSFileWrapper`: a file, a folder of others, or a link, held in memory. Documents that are
//! folders are read and written with it.

use crate::support::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

#[derive(Default, Clone)]
enum What {
    /// The bytes, or where they are until someone asks for them.
    File(Held, Option<PathBuf>),
    #[default]
    Nothing,
    Folder(Vec<(String, Held)>),
    Link(PathBuf),
}
#[derive(Default)]
struct Wrapper {
    what: What,
    /// The name it was read or written under, and the one it would rather have.
    name: Option<String>,
    preferred: Option<String>,
    attributes: Held,
}
fn state<R>(o: Id, f: impl FnOnce(&mut Wrapper) -> R) -> R {
    with::<Wrapper, _>(o, f)
}
fn what(o: Id) -> What {
    state(o, |w| w.what.clone())
}
fn path_of(url: Id) -> Option<PathBuf> {
    string(send(url, "path", &[])).map(PathBuf::from)
}
/// Gives the caller the error of the system, in the words of Cocoa.
fn fail(out: *mut Id, e: &std::io::Error, path: &Path, reading: bool) {
    if !out.is_null() {
        // SAFETY: the caller's place for an error.
        unsafe { *out = crate::files::problem(e, Some(&path.to_string_lossy()), !reading) };
    }
}
fn data_at(path: &Path, error: *mut Id) -> Id {
    send(class("NSData"), "dataWithContentsOfFile:options:error:", &[text(&path.to_string_lossy()) as usize, 0, error as usize])
}

const AT_ONCE: usize = 1;
/// Reads what is at a path. What is in the files of a folder is read when it is asked for.
fn read(o: Id, path: &Path, options: usize, inside: bool, error: *mut Id) -> bool {
    let what = (|| -> std::io::Result<Option<What>> {
        let meta = fs::symlink_metadata(path)?;
        if meta.is_symlink() {
            return Ok(Some(What::Link(fs::read_link(path)?)));
        }
        if meta.is_dir() {
            let mut all = Vec::new();
            for e in fs::read_dir(path)? {
                let e = e?;
                let one = Held::owned(send(send(send(o, "class", &[]), "alloc", &[]), "init", &[]));
                if !read(one.get(), &e.path(), options, true, error) {
                    return Ok(None);
                }
                all.push((e.file_name().to_string_lossy().into_owned(), one));
            }
            all.sort_by(|a, b| a.0.cmp(&b.0));
            return Ok(Some(What::Folder(all)));
        }
        if inside && options & AT_ONCE == 0 {
            return Ok(Some(What::File(Held::default(), Some(path.to_owned()))));
        }
        let d = data_at(path, error);
        Ok(if d.is_null() { None } else { Some(What::File(Held::new(d), None)) })
    })();
    match what {
        Ok(Some(what)) => {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
            let facts = send(send(class("NSFileManager"), "defaultManager", &[]), "attributesOfItemAtPath:error:", &[text(&path.to_string_lossy()) as usize, 0]);
            let facts = Held::new(facts);
            let _old = state(o, |w| {
                if w.preferred.is_none() {
                    w.preferred = name.clone();
                }
                w.name = name;
                (std::mem::replace(&mut w.what, what), std::mem::replace(&mut w.attributes, facts))
            });
            true
        }
        Ok(None) => false,
        Err(e) => {
            fail(error, &e, path, true);
            false
        }
    }
}
/// The bytes of a file, read now if they were not yet.
fn contents(o: Id, error: *mut Id) -> Id {
    match what(o) {
        What::File(d, None) => d.get(),
        What::File(_, Some(path)) => {
            let d = data_at(&path, error);
            if !d.is_null() {
                let held = Held::new(d);
                let _old = state(o, |w| std::mem::replace(&mut w.what, What::File(held, None)));
            }
            d
        }
        _ => NIL,
    }
}
/// Writes it at a path where nothing is. `before` is where it was, whose unread files are copied.
fn write(o: Id, path: &Path, keep_names: bool, error: *mut Id) -> bool {
    let done = (|| -> std::io::Result<bool> {
        match what(o) {
            What::File(_, Some(from)) => {
                fs::copy(&from, path)?;
            }
            What::File(d, None) => {
                let bytes = crate::values::nsdata_to_vec(d.get()).unwrap_or_default();
                fs::write(path, bytes)?;
            }
            What::Folder(all) => {
                fs::create_dir(path)?;
                for (key, one) in all {
                    if !write(one.get(), &path.join(&key), keep_names, error) {
                        return Ok(false);
                    }
                }
            }
            What::Link(to) => std::os::unix::fs::symlink(to, path)?,
            What::Nothing => return Err(std::io::ErrorKind::InvalidInput.into()),
        }
        let mode = send(state(o, |w| w.attributes.clone()).get(), "objectForKey:", &[text("NSFilePosixPermissions") as usize]);
        if !mode.is_null() && !fs::symlink_metadata(path)?.is_symlink() {
            fs::set_permissions(path, fs::Permissions::from_mode(send(mode, "integerValue", &[]) as u32 & 0o7777))?;
        }
        Ok(true)
    })();
    if keep_names && matches!(done, Ok(true)) {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
        state(o, |w| w.name = name);
    }
    done.unwrap_or_else(|e| {
        fail(error, &e, path, false);
        false
    })
}

// ---------------------------------------------------------------- The class

extern "C-unwind" fn init_folder(this: Id, _: Sel, all: Id) -> Id {
    let mut list_of = Vec::new();
    for k in list(send(all, "allKeys", &[])) {
        let one = send(all, "objectForKey:", &[k as usize]);
        let key = string(k).unwrap_or_default();
        state(one, |w| {
            if w.preferred.is_none() {
                w.preferred = Some(key.clone());
            }
        });
        list_of.push((key, Held::new(one)));
    }
    list_of.sort_by(|a, b| a.0.cmp(&b.0));
    state(this, |w| w.what = What::Folder(list_of));
    this
}
extern "C-unwind" fn init_file(this: Id, _: Sel, data: Id) -> Id {
    let d = Held::owned(send(data, "copy", &[]));
    state(this, |w| w.what = What::File(d, None));
    this
}
extern "C-unwind" fn init_link(this: Id, _: Sel, url: Id) -> Id {
    let to = path_of(url).unwrap_or_default();
    state(this, |w| w.what = What::Link(to));
    this
}
extern "C-unwind" fn init_url(this: Id, _: Sel, url: Id, options: usize, error: *mut Id) -> Id {
    if read(this, &path_of(url).unwrap_or_default(), options, false, error) {
        return this;
    }
    obuntu_abi_objc::runtime::objc_release(this);
    NIL
}
extern "C-unwind" fn read_url(this: Id, _: Sel, url: Id, options: usize, error: *mut Id) -> bool {
    read(this, &path_of(url).unwrap_or_default(), options, false, error)
}
extern "C-unwind" fn write_url(this: Id, _: Sel, url: Id, options: usize, _before: Id, error: *mut Id) -> bool {
    const AT_ONCE: usize = 1;
    const KEEP_NAMES: usize = 2;
    let path = path_of(url).unwrap_or_default();
    // A folder is never written into one that is there: it takes its place once it is whole.
    let aside = options & AT_ONCE != 0 || path.symlink_metadata().is_ok();
    if !aside {
        return write(this, &path, options & KEEP_NAMES != 0, error);
    }
    let own = |what: &str| path.with_file_name(format!(".{}.{what}{}", path.file_name().unwrap_or_default().to_string_lossy(), std::process::id()));
    let new = own("new");
    let gone = |p: &Path| if p.is_dir() && !p.is_symlink() { fs::remove_dir_all(p) } else { fs::remove_file(p) };
    let _ = gone(&new);
    if !write(this, &new, false, error) {
        let _ = gone(&new);
        return false;
    }
    if let Err(e) = take_place(&new, &path) {
        fail(error, &e, &path, false);
        let _ = gone(&new);
        return false;
    }
    if options & KEEP_NAMES != 0 {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
        state(this, |w| w.name = name);
    }
    true
}
/// Puts one file or folder in the place of another in one step, and deletes the other.
pub fn take_place(new: &Path, old: &Path) -> std::io::Result<()> {
    if old.symlink_metadata().is_err() || new.is_file() && old.is_file() {
        return fs::rename(new, old);
    }
    unsafe extern "C" {
        fn renameat2(from_dir: i32, from: *const std::ffi::c_char, to_dir: i32, to: *const std::ffi::c_char, flags: u32) -> i32;
    }
    use std::os::unix::ffi::OsStrExt;
    let c = |p: &Path| std::ffi::CString::new(p.as_os_str().as_bytes()).map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput));
    const HERE: i32 = -100;
    const EXCHANGE: u32 = 2;
    let (from, to) = (c(new)?, c(old)?);
    // SAFETY: two paths that end in nothing but their zero.
    if unsafe { renameat2(HERE, from.as_ptr(), HERE, to.as_ptr(), EXCHANGE) } != 0 {
        // Not every file system can change two over.
        let aside = new.with_extension("old");
        fs::rename(old, &aside)?;
        if let Err(e) = fs::rename(new, old) {
            let _ = fs::rename(&aside, old);
            return Err(e);
        }
        return if aside.is_dir() { fs::remove_dir_all(aside) } else { fs::remove_file(aside) };
    }
    if new.is_dir() && !new.is_symlink() { fs::remove_dir_all(new) } else { fs::remove_file(new) }
}
extern "C-unwind" fn is_folder(this: Id, _: Sel) -> bool {
    matches!(what(this), What::Folder(_))
}
extern "C-unwind" fn is_file(this: Id, _: Sel) -> bool {
    matches!(what(this), What::File(..))
}
extern "C-unwind" fn is_link(this: Id, _: Sel) -> bool {
    matches!(what(this), What::Link(_))
}
extern "C-unwind" fn bytes(this: Id, _: Sel) -> Id {
    contents(this, std::ptr::null_mut())
}
extern "C-unwind" fn link(this: Id, _: Sel) -> Id {
    match what(this) {
        What::Link(to) => send(class("NSURL"), "fileURLWithPath:", &[text(&to.to_string_lossy()) as usize]),
        _ => NIL,
    }
}
fn told(name: Option<String>) -> Id {
    name.map_or(NIL, |n| text(&n))
}
extern "C-unwind" fn name(this: Id, _: Sel) -> Id {
    told(state(this, |w| w.name.clone()))
}
extern "C-unwind" fn set_name(this: Id, _: Sel, n: Id) {
    let n = string(n);
    state(this, |w| w.name = n);
}
extern "C-unwind" fn preferred(this: Id, _: Sel) -> Id {
    told(state(this, |w| w.preferred.clone()))
}
extern "C-unwind" fn set_preferred(this: Id, _: Sel, n: Id) {
    let n = string(n);
    state(this, |w| w.preferred = n);
}
extern "C-unwind" fn attributes(this: Id, _: Sel) -> Id {
    let a = state(this, |w| w.attributes.clone()).get();
    if a.is_null() { send(class("NSDictionary"), "dictionary", &[]) } else { a }
}
extern "C-unwind" fn set_attributes(this: Id, _: Sel, a: Id) {
    let a = Held::owned(send(a, "copy", &[]));
    let _old = state(this, |w| std::mem::replace(&mut w.attributes, a));
}
extern "C-unwind" fn inside(this: Id, _: Sel) -> Id {
    let What::Folder(all) = what(this) else { return NIL };
    let d = send(class("NSMutableDictionary"), "dictionary", &[]);
    for (k, one) in &all {
        send(d, "setObject:forKey:", &[one.get() as usize, text(k) as usize]);
    }
    d
}
/// Puts one in a folder under the name it would rather have, or one like it that is free.
extern "C-unwind" fn add(this: Id, _: Sel, one: Id) -> Id {
    let wanted = state(one, |w| w.preferred.clone()).unwrap_or_default();
    if wanted.is_empty() {
        crate::extras::raise("NSInvalidArgumentException", "A file wrapper needs a preferred filename to be added to a folder.");
        return NIL;
    }
    let one = Held::new(one);
    let key = state(this, |w| {
        let What::Folder(all) = &mut w.what else { return None };
        let taken = |n: &str| all.iter().any(|a| a.0 == n);
        let (stem, ending) = wanted.rsplit_once('.').map_or((wanted.as_str(), String::new()), |(s, e)| (s, format!(".{e}")));
        let key = std::iter::once(wanted.clone()).chain((2..).map(|i| format!("{stem} {i}{ending}"))).find(|n| !taken(n))?;
        all.push((key.clone(), one));
        Some(key)
    });
    if key.is_none() {
        crate::extras::raise("NSInternalInconsistencyException", "Only a folder's file wrapper holds others.");
    }
    told(key)
}
extern "C-unwind" fn add_file(this: Id, s: Sel, data: Id, preferred: Id) -> Id {
    let one = Held::owned(send(send(class("NSFileWrapper"), "alloc", &[]), "initRegularFileWithContents:", &[data as usize]));
    send(one.get(), "setPreferredFilename:", &[preferred as usize]);
    add(this, s, one.get())
}
extern "C-unwind" fn remove(this: Id, _: Sel, one: Id) {
    let _old = state(this, |w| {
        let What::Folder(all) = &mut w.what else { return None };
        all.iter().position(|a| a.1.get() == one).map(|i| all.remove(i))
    });
}
extern "C-unwind" fn key_for(this: Id, _: Sel, one: Id) -> Id {
    let What::Folder(all) = what(this) else { return NIL };
    all.iter().find(|a| a.1.get() == one).map_or(NIL, |a| text(&a.0))
}
/// Whether what is at a place is what this was read from: as many files, none newer.
extern "C-unwind" fn matches_url(this: Id, _: Sel, url: Id) -> bool {
    let path = path_of(url).unwrap_or_default();
    let date = |facts: Id| asks_real(send(facts, "objectForKey:", &[text("NSFileModificationDate") as usize]), "timeIntervalSinceReferenceDate");
    fn same(o: Id, path: &Path, date: &dyn Fn(Id) -> f64) -> bool {
        let there = send(send(class("NSFileManager"), "defaultManager", &[]), "attributesOfItemAtPath:error:", &[text(&path.to_string_lossy()) as usize, 0]);
        let own = state(o, |w| w.attributes.clone());
        if there.is_null() || own.get().is_null() || (date(there) - date(own.get())).abs() > 1e-3 {
            return false;
        }
        match what(o) {
            What::Folder(all) => fs::read_dir(path).is_ok_and(|d| d.count() == all.len()) && all.iter().all(|(k, one)| same(one.get(), &path.join(k), date)),
            _ => true,
        }
    }
    same(this, &path, &date)
}

pub fn register() {
    let c = define::<Wrapper>("NSFileWrapper", "NSObject");
    methods(c, &[
        ("initDirectoryWithFileWrappers:", init_folder as P), ("initRegularFileWithContents:", init_file as P), ("initSymbolicLinkWithDestinationURL:", init_link as P), ("initWithURL:options:error:", init_url as P),
        ("readFromURL:options:error:", read_url as P), ("writeToURL:options:originalContentsURL:error:", write_url as P), ("matchesContentsOfURL:", matches_url as P),
        ("isDirectory", is_folder as P), ("isRegularFile", is_file as P), ("isSymbolicLink", is_link as P), ("regularFileContents", bytes as P), ("symbolicLinkDestinationURL", link as P),
        ("filename", name as P), ("setFilename:", set_name as P), ("preferredFilename", preferred as P), ("setPreferredFilename:", set_preferred as P), ("fileAttributes", attributes as P), ("setFileAttributes:", set_attributes as P),
        ("fileWrappers", inside as P), ("addFileWrapper:", add as P), ("addRegularFileWithContents:preferredFilename:", add_file as P), ("removeFileWrapper:", remove as P), ("keyForFileWrapper:", key_for as P),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(p: &Path) -> usize {
        send(class("NSURL"), "fileURLWithPath:", &[text(&p.to_string_lossy()) as usize]) as usize
    }
    fn new(m: &str, a: usize) -> Id {
        objc_autorelease(send(send(class("NSFileWrapper"), "alloc", &[]), m, &[a]))
    }
    fn data(s: &str) -> usize {
        objc_autorelease(crate::values::nsdata_from_bytes(s.as_bytes())) as usize
    }

    #[test]
    fn a_folder_is_written_read_changed_and_written_over() {
        crate::init_foundation_classes();
        let dir = std::env::temp_dir().join(format!("obuntu-wrapper-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let at = dir.join("one.pack");
        let folder = new("initDirectoryWithFileWrappers:", send(class("NSDictionary"), "dictionary", &[]) as usize);
        for body in ["first", "second"] {
            send(folder, "addRegularFileWithContents:preferredFilename:", &[data(body), text("a.txt") as usize]);
        }
        let mut error = NIL;
        let save = |o: Id, error: &mut Id| {
            write_url(o, std::ptr::null(), url(&at) as Id, 2, NIL, error)
        };
        assert!(save(folder, &mut error));
        assert_eq!(fs::read_to_string(at.join("a.txt")).unwrap(), "first");
        assert_eq!(fs::read_to_string(at.join("a 2.txt")).unwrap(), "second");

        let again = objc_autorelease(send(send(class("NSFileWrapper"), "alloc", &[]), "initWithURL:options:error:", &[url(&at), 0, &mut error as *mut Id as usize]));
        assert!(asks(again, "isDirectory", &[]) && asks(again, "matchesContentsOfURL:", &[url(&at)]));
        let inside = send(again, "fileWrappers", &[]);
        let two = send(inside, "objectForKey:", &[text("a 2.txt") as usize]);
        send(again, "removeFileWrapper:", &[two as usize]);
        // What was never read is copied from where it is, before that goes.
        assert!(save(again, &mut error));
        assert_eq!(fs::read_to_string(at.join("a.txt")).unwrap(), "first");
        assert_eq!(fs::read_dir(&at).unwrap().count(), 1);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "nothing is left beside it");

        let none = send(send(class("NSFileWrapper"), "alloc", &[]), "initWithURL:options:error:", &[url(&dir.join("nothing")), 0, &mut error as *mut Id as usize]);
        assert!(none.is_null() && send(error, "code", &[]) as usize == 260);
        fs::remove_dir_all(&dir).unwrap();
    }
}
