//! Carbon's Pasteboard Manager over `NSPasteboard`. A `PasteboardRef` is the pasteboard object
//! itself. Carbon counts items from one, and the program that puts an item there names it.

use obuntu_abi_darwin::guest_call::call_c;
use obuntu_abi_foundation::support::*;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Mutex;

const DONE: i32 = 0;
const PARAM: i32 = -50;
const NO_SUCH_INDEX: i32 = -25131;
const NO_SUCH_ITEM: i32 = -25132;
const NO_SUCH_FLAVOUR: i32 = -25133;
const FLAVOUR_THERE: i32 = -25134;
const NO_KEEPER: i32 = -25136;

const MODIFIED: u32 = 1;
const OURS: u32 = 2;

const KEEPER: &str = "ObuntuPasteboardPromise";

#[derive(Default)]
struct Board {
    /// The change count when the program last looked, and when it last cleared it.
    seen: isize,
    cleared: Option<isize>,
    /// The program's name for each item it put there.
    names: Vec<(u64, usize)>,
    keeper: (usize, u64),
}
static BOARDS: Mutex<Option<HashMap<usize, Board>>> = Mutex::new(None);
fn board<R>(b: Id, f: impl FnOnce(&mut Board) -> R) -> R {
    f(BOARDS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().entry(b as usize).or_default())
}
fn count(b: Id) -> isize {
    send(b, "changeCount", &[]) as isize
}
fn items(b: Id) -> Vec<Id> {
    list(send(b, "pasteboardItems", &[]))
}
/// The item the program calls `name`: one it put there, or by its place.
fn item(b: Id, name: u64) -> Option<Id> {
    let put = board(b, |s| s.names.iter().find(|n| n.0 == name).map(|n| n.1 as Id));
    put.or_else(|| items(b).get((name as usize).checked_sub(1)?).copied())
}

extern "C" fn create(name: Id, out: *mut Id) -> i32 {
    if out.is_null() {
        return PARAM;
    }
    let c = class("NSPasteboard");
    let b = match string(name).as_deref() {
        None => send(c, "pasteboardWithUniqueName", &[]),
        Some("com.apple.pasteboard.clipboard") => send(c, "generalPasteboard", &[]),
        Some("com.apple.pasteboard.find") => send(c, "pasteboardWithName:", &[text("Apple CFPasteboard find") as usize]),
        Some(n) => send(c, "pasteboardWithName:", &[text(n) as usize]),
    };
    board(b, |s| s.seen = count(b));
    // SAFETY: the caller's variable.
    unsafe { *out = objc_retain(b) };
    DONE
}
extern "C" fn synchronize(b: Id) -> u32 {
    let now = count(b);
    board(b, |s| {
        let changed = std::mem::replace(&mut s.seen, now) != now;
        let ours = s.cleared == Some(now);
        if changed && !ours {
            s.names.clear();
        }
        (if changed && !ours { MODIFIED } else { 0 }) | (if ours { OURS } else { 0 })
    })
}
extern "C" fn clear(b: Id) -> i32 {
    send(b, "clearContents", &[]);
    let now = count(b);
    board(b, |s| (s.names, s.seen, s.cleared) = (Vec::new(), now, Some(now)));
    DONE
}
extern "C" fn item_count(b: Id, out: *mut usize) -> i32 {
    // SAFETY: the caller's variable.
    unsafe { *out = items(b).len() };
    DONE
}
extern "C" fn item_name(b: Id, index: isize, out: *mut u64) -> i32 {
    let Some(i) = usize::try_from(index - 1).ok().and_then(|i| items(b).get(i).copied()) else { return NO_SUCH_INDEX };
    let put = board(b, |s| s.names.iter().find(|n| n.1 == i as usize).map(|n| n.0));
    // SAFETY: the caller's variable.
    unsafe { *out = put.unwrap_or(index as u64) };
    DONE
}
extern "C" fn flavours(b: Id, name: u64, out: *mut Id) -> i32 {
    let Some(i) = item(b, name) else { return NO_SUCH_ITEM };
    // SAFETY: the caller's variable.
    unsafe { *out = objc_retain(send(i, "types", &[])) };
    DONE
}
fn has(i: Id, flavour: Id) -> bool {
    list(send(i, "types", &[])).into_iter().any(|t| string(t) == string(flavour))
}
extern "C" fn flavour_flags(b: Id, name: u64, flavour: Id, out: *mut u32) -> i32 {
    let Some(i) = item(b, name) else { return NO_SUCH_ITEM };
    if !has(i, flavour) {
        return NO_SUCH_FLAVOUR;
    }
    // SAFETY: the caller's variable.
    unsafe { *out = 0 };
    DONE
}
extern "C" fn flavour_data(b: Id, name: u64, flavour: Id, out: *mut Id) -> i32 {
    let Some(i) = item(b, name) else { return NO_SUCH_ITEM };
    let d = send(i, "dataForType:", &[flavour as usize]);
    if d.is_null() {
        return NO_SUCH_FLAVOUR;
    }
    // SAFETY: the caller's variable.
    unsafe { *out = objc_retain(d) };
    DONE
}
extern "C" fn set_keeper(b: Id, f: usize, context: u64) -> i32 {
    board(b, |s| s.keeper = (f, context));
    DONE
}

/// Gives what the program promised, when somebody wants it.
#[derive(Default)]
struct Promise {
    board: usize,
    name: u64,
}
extern "C-unwind" fn keep_promise(this: Id, _: Sel, _: Id, _: Id, flavour: Id) {
    let (b, name) = with::<Promise, _>(this, |p| (p.board as Id, p.name));
    let (f, context) = board(b, |s| s.keeper);
    if f != 0 {
        call_c(f, &[b as u64, name, flavour as u64, context]);
    }
}

extern "C" fn put(b: Id, name: u64, flavour: Id, data: Id, _flags: u32) -> i32 {
    if name == 0 {
        return NO_SUCH_ITEM;
    }
    let had = board(b, |s| s.names.iter().find(|n| n.0 == name).map(|n| n.1 as Id));
    let i = had.unwrap_or_else(|| send(send(class("NSPasteboardItem"), "alloc", &[]), "init", &[]));
    let waits = list(send(i, "types", &[])).into_iter().any(|t| string(t) == string(flavour));
    if data.is_null() {
        if waits {
            return FLAVOUR_THERE;
        }
        if board(b, |s| s.keeper.0) == 0 {
            return NO_KEEPER;
        }
        let who = make(class(KEEPER), Promise { board: b as usize, name });
        send(i, "setDataProvider:forTypes:", &[who as usize, array(vec![flavour]) as usize]);
    } else {
        send(i, "setData:forType:", &[data as usize, flavour as usize]);
    }
    if had.is_none() {
        board(b, |s| s.names.push((name, i as usize)));
        send(b, "writeObjects:", &[array(vec![i]) as usize]);
        obuntu_abi_objc::dispatch::objc_release(i);
    }
    let now = count(b);
    board(b, |s| (s.seen, s.cleared) = (now, Some(now)));
    DONE
}
extern "C" fn resolve(b: Id) -> i32 {
    for i in items(b) {
        for t in list(send(i, "types", &[])) {
            send(i, "dataForType:", &[t as usize]);
        }
    }
    DONE
}
extern "C" fn name_of(b: Id, out: *mut Id) -> i32 {
    // SAFETY: the caller's variable.
    unsafe { *out = objc_retain(send(b, "name", &[])) };
    DONE
}

pub fn symbols(syms: &mut HashMap<&'static str, usize>) {
    let c = define::<Promise>(KEEPER, "NSObject");
    methods(c, &[("pasteboard:item:provideDataForType:", keep_promise as *const c_void)]);
    let all: [(&'static str, P); 13] = [
        ("_PasteboardCreate", create as P),
        ("_PasteboardSynchronize", synchronize as P),
        ("_PasteboardClear", clear as P),
        ("_PasteboardGetItemCount", item_count as P),
        ("_PasteboardGetItemIdentifier", item_name as P),
        ("_PasteboardCopyItemFlavors", flavours as P),
        ("_PasteboardGetItemFlavorFlags", flavour_flags as P),
        ("_PasteboardCopyItemFlavorData", flavour_data as P),
        ("_PasteboardSetPromiseKeeper", set_keeper as P),
        ("_PasteboardPutItemFlavor", put as P),
        ("_PasteboardResolvePromises", resolve as P),
        ("_PasteboardCopyName", name_of as P),
        ("_PasteboardGetTypeID", type_id as P),
    ];
    syms.extend(all.map(|(n, f)| (n, f as usize)));
    obuntu_abi_foundation::toll_free::add_type("NSPasteboard", TYPE);
}
const TYPE: usize = 242;
extern "C" fn type_id() -> usize {
    TYPE
}
