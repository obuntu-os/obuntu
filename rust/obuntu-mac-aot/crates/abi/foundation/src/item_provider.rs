//! `NSItemProvider`: something to be dragged, pasted or shared, in every form it can be had,
//! each made only when it is wanted.

use crate::support::*;
use crate::{extras::nserror_new, uttypes};
use obuntu_abi_darwin::queues;
use obuntu_abi_objc::blocks::{block_release, host_block};
use obuntu_abi_objc::runtime::object_getClass;
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::PathBuf;

const ERRORS: &str = "NSItemProviderErrorDomain";
const NOT_AVAILABLE: isize = -1000;
const UNEXPECTED: isize = -1100;

#[derive(Clone)]
enum How {
    /// A block given another for the data.
    Data(Held),
    /// The same for a file, and whether it may be used where it is.
    File(Held),
    /// The same for an object of any kind: a coded one, text, a file's address.
    Item(Held),
    /// It is there.
    There(Held),
    /// An object that writes itself as data.
    Writes(Held),
}
#[derive(Default)]
struct Provider {
    forms: Vec<(String, How)>,
    name: Option<String>,
}

fn data_of(b: &[u8]) -> Id {
    send(class("NSData"), "dataWithBytes:length:", &[b.as_ptr() as usize, b.len()])
}
fn bytes_of(d: Id) -> Vec<u8> {
    let (at, n) = (send(d, "bytes", &[]) as *const u8, send(d, "length", &[]) as usize);
    if at.is_null() { Vec::new() } else { unsafe { std::slice::from_raw_parts(at, n) }.to_vec() }
}
fn error(code: isize, what: &str) -> Id {
    objc_autorelease(nserror_new(ERRORS, code, what))
}
fn progress() -> Id {
    send(class("NSProgress"), "progressWithTotalUnitCount:", &[1])
}
fn path_of(url: Id) -> Option<PathBuf> {
    if is_a(url, "NSURL") && asks(url, "isFileURL", &[]) { string(send(url, "path", &[])).map(Into::into) } else { None }
}
fn put(this: Id, kind: String, how: How) {
    with::<Provider, _>(this, |p| match p.forms.iter_mut().find(|f| f.0 == kind) {
        Some(f) => f.1 = how,
        None => p.forms.push((kind, how)),
    });
}

// ---------------------------------------------------------------- What it has

extern "C-unwind" fn init_object(this: Id, _: Sel, o: Id) -> Id {
    register_object(this, std::ptr::null(), o, 0);
    this
}
extern "C-unwind" fn register_object(this: Id, _: Sel, o: Id, _who: isize) {
    if o.is_null() {
        return;
    }
    // Those that write themselves say as what; a class may say it for all of its kind.
    let from = [o, object_getClass(o) as Id].into_iter().find(|x| responds(*x, "writableTypeIdentifiersForItemProvider"));
    for t in from.map_or(Vec::new(), |f| list(send(f, "writableTypeIdentifiersForItemProvider", &[]))).into_iter().filter_map(string) {
        put(this, t, How::Writes(Held::new(o)));
    }
}
extern "C-unwind" fn init_item(this: Id, _: Sel, item: Id, kind: Id) -> Id {
    if let Some(k) = string(kind) {
        put(this, k, How::There(Held::new(item)));
    }
    this
}
extern "C-unwind" fn init_file(this: Id, _: Sel, url: Id) -> Id {
    let Some(p) = path_of(url).filter(|p| p.exists()) else { return NIL };
    if let Some(k) = uttypes::of_file(&p) {
        put(this, k, How::There(Held::new(url)));
    }
    let name = p.file_name().map(|n| n.to_string_lossy().into_owned());
    with::<Provider, _>(this, |p| p.name = name);
    this
}
fn kind_of(k: Id) -> Option<String> {
    uttypes::id_of(k).or_else(|| string(k))
}
extern "C-unwind" fn register_data(this: Id, _: Sel, kind: Id, _who: isize, block: Id) {
    if let Some(k) = kind_of(kind) {
        put(this, k, How::Data(keep_block(block)));
    }
}
extern "C-unwind" fn register_file(this: Id, _: Sel, kind: Id, _options: isize, _who: isize, block: Id) {
    if let Some(k) = kind_of(kind) {
        put(this, k, How::File(keep_block(block)));
    }
}
extern "C-unwind" fn register_file_kind(this: Id, _: Sel, kind: Id, _who: isize, _in_place: bool, block: Id) {
    if let Some(k) = kind_of(kind) {
        put(this, k, How::File(keep_block(block)));
    }
}
extern "C-unwind" fn register_item(this: Id, _: Sel, kind: Id, block: Id) {
    if let Some(k) = kind_of(kind) {
        put(this, k, How::Item(keep_block(block)));
    }
}
fn kinds(this: Id) -> Vec<String> {
    with::<Provider, _>(this, |p| p.forms.iter().map(|f| f.0.clone()).collect())
}
extern "C-unwind" fn all_kinds(this: Id, _: Sel) -> Id {
    array(kinds(this).iter().map(|k| text(k)).collect())
}
extern "C-unwind" fn all_kinds_with(this: Id, s: Sel, _options: isize) -> Id {
    all_kinds(this, s)
}
extern "C-unwind" fn all_types(this: Id, _: Sel) -> Id {
    array(kinds(this).iter().map(|k| uttypes::uttype(k)).filter(|t| !t.is_null()).collect())
}
/// The form for a kind: that kind itself, or else the first of a kind of it.
fn find(this: Id, kind: &str) -> Option<(String, How)> {
    let all = with::<Provider, _>(this, |p| p.forms.clone());
    all.iter().find(|f| f.0 == kind).or_else(|| all.iter().find(|f| uttypes::conforms(&f.0, kind))).cloned()
}
extern "C-unwind" fn has(this: Id, _: Sel, kind: Id) -> bool {
    kind_of(kind).is_some_and(|k| find(this, &k).is_some())
}
extern "C-unwind" fn has_with(this: Id, s: Sel, kind: Id, _options: isize) -> bool {
    has(this, s, kind)
}
extern "C-unwind" fn name(this: Id, _: Sel) -> Id {
    with::<Provider, _>(this, |p| p.name.clone()).map_or(NIL, |n| text(&n))
}
extern "C-unwind" fn set_name(this: Id, _: Sel, n: Id) {
    let n = string(n);
    with::<Provider, _>(this, |p| p.name = n);
}
extern "C-unwind" fn copied(this: Id, _: Sel, _: usize) -> Id {
    let (forms, name) = with::<Provider, _>(this, |p| (p.forms.clone(), p.name.clone()));
    objc_retain(make(class("NSItemProvider"), Provider { forms, name }))
}

// ---------------------------------------------------------------- Having it

type Then<T> = Box<dyn FnOnce(Result<T, Held>) + Send>;
/// Calls an app's block with one of ours, which goes on to `then` with what it is given: the
/// thing itself and, as its last argument, what went wrong.
fn ask(block: &Held, before: &[u64], n: usize, then: impl FnOnce(&[u64], Option<Held>) + Send + 'static) {
    let then = std::sync::Mutex::new(Some(then));
    let b = host_block(n, move |a| {
        // Apps may say it twice; once is enough.
        let f = then.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(f) = f {
            let e = a[n - 1] as Id;
            f(a, (!e.is_null()).then(|| Held::new(e)));
        }
    });
    let all: Vec<u64> = std::iter::once(b as u64).chain(before.iter().copied()).collect();
    call(block.get(), &all);
    block_release(b);
}
/// An object as the data of a kind, if it can be.
fn as_data(o: Id) -> Option<Vec<u8>> {
    if o.is_null() {
        return None;
    }
    if is_a(o, "NSData") {
        return Some(bytes_of(o));
    }
    if let Some(p) = path_of(o) {
        return std::fs::read(p).ok();
    }
    if is_a(o, "NSURL") {
        return string(send(o, "absoluteString", &[])).map(String::into_bytes);
    }
    if is_a(o, "NSString") {
        return string(o).map(String::into_bytes);
    }
    let d = send(class("NSKeyedArchiver"), "archivedDataWithRootObject:requiringSecureCoding:error:", &[o as usize, 0, 0]);
    (!d.is_null()).then(|| bytes_of(d))
}
/// Finds the data of a form.
fn get_data(kind: String, how: How, then: Then<Vec<u8>>) {
    let none = || Held::new(error(UNEXPECTED, "There is no data in this form."));
    match how {
        How::Data(b) => ask(&b, &[], 2, move |a, e| then(match e {
            Some(e) => Err(e),
            None if a[0] == 0 => Err(none()),
            None => Ok(bytes_of(a[0] as Id)),
        })),
        // The file may go when this returns.
        How::File(b) => ask(&b, &[], 3, move |a, e| then(match e {
            Some(e) => Err(e),
            None => path_of(a[0] as Id).and_then(|p| std::fs::read(p).ok()).ok_or_else(none),
        })),
        How::Item(b) => ask(&b, &[0, 0], 2, move |a, e| then(match e {
            Some(e) => Err(e),
            None => as_data(a[0] as Id).ok_or_else(none),
        })),
        How::There(o) => then(as_data(o.get()).ok_or_else(none)),
        How::Writes(o) => {
            let (k, then) = (Held::new(text(&kind)), std::sync::Mutex::new(Some(then)));
            let b = host_block(2, move |a| {
                let f = then.lock().unwrap_or_else(|e| e.into_inner()).take();
                if let Some(f) = f {
                    f(if a[0] == 0 { Err(if a[1] == 0 { none() } else { Held::new(a[1] as Id) }) } else { Ok(bytes_of(a[0] as Id)) });
                }
            });
            send(o.get(), "loadDataWithTypeIdentifier:forItemProviderCompletionHandler:", &[k.get() as usize, b as usize]);
            block_release(b);
        }
    }
}
/// Away from whoever asks: what an app does for it may take its time.
fn beside(f: impl FnOnce() + Send + 'static) {
    type Job = Box<dyn FnOnce() + Send>;
    extern "C" fn go(job: *mut c_void) {
        let job = unsafe { Box::from_raw(job as *mut Job) };
        pooled(job);
    }
    let job: Job = Box::new(f);
    queues::dispatch_async_f(queues::dispatch_get_global_queue(0, 0), Box::into_raw(Box::new(job)) as *mut c_void, go);
}
fn missing(kind: &str) -> Held {
    Held::new(error(NOT_AVAILABLE, &format!("Cannot load representation of type {kind}")))
}
extern "C-unwind" fn load_data(this: Id, _: Sel, kind: Id, block: Id) -> Id {
    let (p, block, this, kind) = (Held::new(progress()), keep_block(block), Held::new(this), kind_of(kind).unwrap_or_default());
    let own = p.clone();
    beside(move || {
        let then: Then<Vec<u8>> = Box::new(move |r| {
            send(own.get(), "setCompletedUnitCount:", &[1]);
            match r {
                Ok(b) => call(block.get(), &[data_of(&b) as u64, 0]),
                Err(e) => call(block.get(), &[0, e.get() as u64]),
            };
        });
        match find(this.get(), &kind) {
            Some((k, how)) => get_data(k, how, then),
            None => then(Err(missing(&kind))),
        }
    });
    objc_autorelease(objc_retain(p.get()))
}
/// A file with something in it, that is there until `f` is done.
fn in_a_file(name: Option<String>, kind: &str, b: &[u8], f: impl FnOnce(Id)) -> std::io::Result<()> {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("item-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let ending = uttypes::tags(kind, uttypes::EXTENSION).into_iter().next();
    // A name, not a way out of the folder.
    let name = name.and_then(|n| Some(std::path::Path::new(&n).file_name()?.to_string_lossy().into_owned())).unwrap_or_else(|| kind.to_owned());
    let name = match ending {
        Some(e) if !name.to_lowercase().ends_with(&format!(".{}", e.to_lowercase())) => format!("{name}.{e}"),
        _ => name,
    };
    let path = dir.join(name);
    let r = std::fs::write(&path, b);
    if r.is_ok() {
        f(send(class("NSURL"), "fileURLWithPath:", &[text(&path.to_string_lossy()) as usize]));
    }
    let _ = std::fs::remove_dir_all(&dir);
    r
}
fn load_a_file(this: Id, kind: Id, block: Id, in_place: bool) -> Id {
    let (p, block, this, kind) = (Held::new(progress()), keep_block(block), Held::new(this), kind_of(kind).unwrap_or_default());
    let own = p.clone();
    beside(move || {
        let tell = move |url: Id, there: bool, e: Id| {
            send(own.get(), "setCompletedUnitCount:", &[1]);
            if in_place { call(block.get(), &[url as u64, there as u64, e as u64]) } else { call(block.get(), &[url as u64, e as u64]) };
        };
        let Some((k, how)) = find(this.get(), &kind) else { return tell(NIL, false, missing(&kind).get()) };
        // One that is a file already is given as it is, if that will do.
        if let (true, How::There(o)) = (in_place, &how) {
            if path_of(o.get()).is_some() {
                return tell(o.get(), true, NIL);
            }
        }
        let name = with::<Provider, _>(this.get(), |p| p.name.clone());
        let made = k.clone();
        get_data(k, how, Box::new(move |r| match r {
            Ok(b) => {
                let tell = std::cell::RefCell::new(Some(tell));
                let done = in_a_file(name, &made, &b, |url| {
                    if let Some(t) = tell.borrow_mut().take() {
                        t(url, false, NIL)
                    }
                });
                if let (Err(e), Some(t)) = (done, tell.into_inner()) {
                    t(NIL, false, error(UNEXPECTED, &e.to_string()));
                }
            }
            Err(e) => tell(NIL, false, e.get()),
        }));
    });
    objc_autorelease(objc_retain(p.get()))
}
extern "C-unwind" fn load_file(this: Id, _: Sel, kind: Id, block: Id) -> Id {
    load_a_file(this, kind, block, false)
}
extern "C-unwind" fn load_in_place(this: Id, _: Sel, kind: Id, block: Id) -> Id {
    load_a_file(this, kind, block, true)
}
extern "C-unwind" fn load_file_kind(this: Id, _: Sel, kind: Id, in_place: bool, block: Id) -> Id {
    // Its block has all three either way.
    let _ = in_place;
    load_a_file(this, kind, block, true)
}
/// What an object of a class can be made of here, by its own order.
fn readable(this: Id, class: Id) -> Option<(String, How)> {
    if class.is_null() || !responds(class, "readableTypeIdentifiersForItemProvider") {
        return None;
    }
    list(send(class, "readableTypeIdentifiersForItemProvider", &[])).into_iter().filter_map(string).find_map(|k| find(this, &k))
}
extern "C-unwind" fn can_load(this: Id, _: Sel, class: Id) -> bool {
    readable(this, class).is_some()
}
extern "C-unwind" fn load_object(this: Id, _: Sel, class: Id, block: Id) -> Id {
    let (p, block, this, class) = (Held::new(progress()), keep_block(block), Held::new(this), class as usize);
    let own = p.clone();
    beside(move || {
        let tell = move |o: Id, e: Id| {
            send(own.get(), "setCompletedUnitCount:", &[1]);
            call(block.get(), &[o as u64, e as u64]);
        };
        let Some((k, how)) = readable(this.get(), class as Id) else { return tell(NIL, missing("the class").get()) };
        let kind = Held::new(text(&k));
        get_data(k, how, Box::new(move |r| match r {
            Ok(b) => {
                let mut e = NIL;
                let o = send(class as Id, "objectWithItemProviderData:typeIdentifier:error:", &[data_of(&b) as usize, kind.get() as usize, &mut e as *mut Id as usize]);
                tell(o, if o.is_null() && e.is_null() { error(UNEXPECTED, "It could not be read.") } else { e });
            }
            Err(e) => tell(NIL, e.get()),
        }));
    });
    objc_autorelease(objc_retain(p.get()))
}
extern "C-unwind" fn load_item(this: Id, _: Sel, kind: Id, _options: Id, block: Id) {
    let (block, this, kind) = (keep_block(block), Held::new(this), kind_of(kind).unwrap_or_default());
    beside(move || {
        let Some((k, how)) = find(this.get(), &kind) else {
            call(block.get(), &[0, missing(&kind).get() as u64]);
            return;
        };
        match how {
            How::There(o) => {
                call(block.get(), &[o.get() as u64, 0]);
            }
            How::Item(b) => ask(&b, &[0, 0], 2, move |a, e| {
                call(block.get(), &[a[0], e.map_or(0, |e| e.get() as u64)]);
            }),
            how => get_data(k, how, Box::new(move |r| {
                match r {
                    Ok(b) => call(block.get(), &[data_of(&b) as u64, 0]),
                    Err(e) => call(block.get(), &[0, e.get() as u64]),
                };
            })),
        }
    });
}

// ---------------------------------------------------------------- Objects that do it themselves

const WORDS: &str = "public.utf8-plain-text";
const LINK: &str = "public.url";
const FILE: &str = "public.file-url";
extern "C-unwind" fn text_kinds(_: Id, _: Sel) -> Id {
    array(vec![text(WORDS)])
}
extern "C-unwind" fn text_reads(_: Id, _: Sel) -> Id {
    array(vec![text(WORDS), text("public.plain-text"), text("public.text")])
}
extern "C-unwind" fn text_write(this: Id, _: Sel, _kind: Id, block: Id) -> Id {
    let d = data_of(string(this).unwrap_or_default().as_bytes());
    call(block, &[d as u64, 0]);
    NIL
}
extern "C-unwind" fn text_read(this: Id, _: Sel, d: Id, _kind: Id, _error: *mut Id) -> Id {
    let t = text(&String::from_utf8_lossy(&bytes_of(d)));
    // The class that was asked may be one of the app's.
    if this == class("NSString") { t } else { objc_autorelease(send(send(this, "alloc", &[]), "initWithString:", &[t as usize])) }
}
extern "C-unwind" fn url_kinds(_: Id, _: Sel) -> Id {
    array(vec![text(LINK), text(FILE)])
}
extern "C-unwind" fn url_own_kinds(this: Id, _: Sel) -> Id {
    array(if path_of(this).is_some() { vec![text(FILE), text(LINK)] } else { vec![text(LINK)] })
}
extern "C-unwind" fn url_write(this: Id, _: Sel, _kind: Id, block: Id) -> Id {
    let d = data_of(string(send(this, "absoluteString", &[])).unwrap_or_default().as_bytes());
    call(block, &[d as u64, 0]);
    NIL
}
extern "C-unwind" fn url_read(this: Id, _: Sel, d: Id, _kind: Id, _error: *mut Id) -> Id {
    send(this, "URLWithString:", &[text(String::from_utf8_lossy(&bytes_of(d)).trim()) as usize])
}

pub fn register() {
    let c = define::<Provider>("NSItemProvider", "NSObject");
    methods(c, &[
        ("init", init::<Provider> as P),
        ("initWithObject:", init_object as P),
        ("initWithItem:typeIdentifier:", init_item as P),
        ("initWithContentsOfURL:", init_file as P),
        ("registerObject:visibility:", register_object as P),
        ("registerDataRepresentationForTypeIdentifier:visibility:loadHandler:", register_data as P),
        ("registerDataRepresentationForContentType:visibility:loadHandler:", register_data as P),
        ("registerFileRepresentationForTypeIdentifier:fileOptions:visibility:loadHandler:", register_file as P),
        ("registerFileRepresentationForContentType:visibility:openInPlace:loadHandler:", register_file_kind as P),
        ("registerItemForTypeIdentifier:loadHandler:", register_item as P),
        ("registeredTypeIdentifiers", all_kinds as P),
        ("registeredTypeIdentifiersWithFileOptions:", all_kinds_with as P),
        ("registeredContentTypes", all_types as P),
        ("hasItemConformingToTypeIdentifier:", has as P),
        ("hasRepresentationConformingToTypeIdentifier:fileOptions:", has_with as P),
        ("suggestedName", name as P),
        ("setSuggestedName:", set_name as P),
        ("loadDataRepresentationForTypeIdentifier:completionHandler:", load_data as P),
        ("loadDataRepresentationForContentType:completionHandler:", load_data as P),
        ("loadFileRepresentationForTypeIdentifier:completionHandler:", load_file as P),
        ("loadInPlaceFileRepresentationForTypeIdentifier:completionHandler:", load_in_place as P),
        ("loadFileRepresentationForContentType:openInPlace:completionHandler:", load_file_kind as P),
        ("canLoadObjectOfClass:", can_load as P),
        ("loadObjectOfClass:completionHandler:", load_object as P),
        ("loadItemForTypeIdentifier:options:completionHandler:", load_item as P),
        ("copyWithZone:", copied as P),
    ]);
    let s = class("NSString");
    class_methods(s, &[("writableTypeIdentifiersForItemProvider", text_kinds as P), ("readableTypeIdentifiersForItemProvider", text_reads as P), ("objectWithItemProviderData:typeIdentifier:error:", text_read as P)]);
    methods(s, &[("loadDataWithTypeIdentifier:forItemProviderCompletionHandler:", text_write as P)]);
    let u = class("NSURL");
    class_methods(u, &[("writableTypeIdentifiersForItemProvider", url_kinds as P), ("readableTypeIdentifiersForItemProvider", url_kinds as P), ("objectWithItemProviderData:typeIdentifier:error:", url_read as P)]);
    methods(u, &[("writableTypeIdentifiersForItemProvider", url_own_kinds as P), ("loadDataWithTypeIdentifier:forItemProviderCompletionHandler:", url_write as P)]);
}
pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let c = class("NSItemProvider");
    syms.insert("_OBJC_CLASS_$_NSItemProvider", c as usize);
    syms.insert("_OBJC_METACLASS_$_NSItemProvider", object_getClass(c) as usize);
    let place: &'static usize = Box::leak(Box::new(crate::strings::nsstring_from_str(ERRORS) as usize));
    syms.insert("_NSItemProviderErrorDomain", place as *const usize as usize);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    /// Calls a method with a block for `n` things and gives what comes.
    fn answer(n: usize, f: impl FnOnce(Id)) -> Vec<Held> {
        let (tell, hear) = mpsc::channel();
        let b = host_block(n, move |a| {
            // A file is only there while it is told of.
            let first = a[0] as Id;
            let first = if is_a(first, "NSURL") && path_of(first).is_some() { data_of(&std::fs::read(path_of(first).unwrap()).unwrap()) } else { first };
            let all = std::iter::once(first).chain(a[1..n].iter().map(|x| *x as Id)).map(Held::new).collect::<Vec<_>>();
            tell.send(all).unwrap();
        });
        f(b);
        hear.recv_timeout(Duration::from_secs(10)).unwrap()
    }
    fn load(p: Id, how: &str, kind: &str) -> (Vec<u8>, bool) {
        let a = answer(2, |b| {
            send(p, how, &[text(kind) as usize, b as usize]);
        });
        (if a[0].get().is_null() { Vec::new() } else { bytes_of(a[0].get()) }, a[1].get().is_null())
    }
    const DATA: &str = "loadDataRepresentationForTypeIdentifier:completionHandler:";
    const AS_FILE: &str = "loadFileRepresentationForTypeIdentifier:completionHandler:";

    #[test]
    fn what_is_dragged_is_had_in_the_form_that_is_wanted() {
        crate::init_foundation_classes();
        let new = |m: &str, a: &[usize]| send(send(class("NSItemProvider"), "alloc", &[]), m, a);
        let p = new("initWithObject:", &[text("héllo") as usize]);
        assert!(asks(p, "hasItemConformingToTypeIdentifier:", &[text("public.text") as usize]) && !asks(p, "hasItemConformingToTypeIdentifier:", &[text("public.image") as usize]));
        assert_eq!(load(p, DATA, "public.text"), ("héllo".as_bytes().to_vec(), true));
        send(p, "setSuggestedName:", &[text("../../greeting") as usize]);
        assert_eq!(load(p, AS_FILE, "public.utf8-plain-text"), ("héllo".as_bytes().to_vec(), true));
        assert_eq!(load(p, DATA, "public.image"), (Vec::new(), false));
        let read = answer(2, |b| {
            send(p, "loadObjectOfClass:completionHandler:", &[class("NSString") as usize, b as usize]);
        });
        assert_eq!(string(read[0].get()).as_deref(), Some("héllo"));
        assert!(!asks(p, "canLoadObjectOfClass:", &[class("NSURL") as usize]));

        // One that is only made when it is asked for, and says it twice.
        extern "C" fn give(_: Id, done: Id) -> Id {
            call(done, &[data_of(b"made") as u64, 0]);
            call(done, &[0, 0]);
            NIL
        }
        let about = Box::leak(Box::new([0usize, 32]));
        let b = Box::leak(Box::new([obuntu_abi_objc::blocks::_NSConcreteGlobalBlock.as_ptr() as usize, 1 << 28, give as *const () as usize, about.as_ptr() as usize]));
        let p = new("init", &[]);
        send(p, "registerDataRepresentationForTypeIdentifier:visibility:loadHandler:", &[text("public.png") as usize, 0, b.as_ptr() as usize]);
        assert_eq!(load(p, DATA, "public.image"), (b"made".to_vec(), true));
        assert_eq!(string(send(send(p, "registeredTypeIdentifiers", &[]), "firstObject", &[])).as_deref(), Some("public.png"));

        // A link, and a thing that is there.
        let p = new("initWithObject:", &[send(class("NSURL"), "URLWithString:", &[text("https://example.org/a") as usize]) as usize]);
        assert_eq!(load(p, DATA, "public.url"), (b"https://example.org/a".to_vec(), true));
        let item = answer(2, |b| {
            send(new("initWithItem:typeIdentifier:", &[text("x") as usize, text("public.text") as usize]), "loadItemForTypeIdentifier:options:completionHandler:", &[text("public.text") as usize, 0, b as usize]);
        });
        assert_eq!(string(item[0].get()).as_deref(), Some("x"));
    }
}
