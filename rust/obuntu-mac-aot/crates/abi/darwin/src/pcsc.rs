//! Smart cards (PC/SC), over the system's own service for them (`pcscd`). It is the same
//! interface, but a Mac's has shorter numbers and closer packed records.

use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_long, c_ulong, c_void};
use std::sync::OnceLock;

const NO_SERVICE: i32 = 0x8010_001d_u32 as i32;
const INVALID: i32 = 0x8010_0004_u32 as i32;
const ATR: usize = 33;

/// `SCARD_IO_REQUEST` as a Mac has it, and as it is here.
#[repr(C, packed)]
#[derive(Clone, Copy)]
struct Request {
    protocol: u32,
    size: u32,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct HostRequest {
    protocol: c_ulong,
    size: c_ulong,
}
/// `SCARD_READERSTATE`, likewise.
#[repr(C, packed)]
struct Reader {
    name: *const c_char,
    user: *mut c_void,
    known: u32,
    now: u32,
    atr_size: u32,
    atr: [u8; ATR],
}
#[repr(C)]
struct HostReader {
    name: *const c_char,
    user: *mut c_void,
    known: c_ulong,
    now: c_ulong,
    atr_size: c_ulong,
    atr: [u8; ATR],
}
static T0: Request = Request { protocol: 1, size: 8 };
static T1: Request = Request { protocol: 2, size: 8 };
static RAW: Request = Request { protocol: 4, size: 8 };

extern "C" {
    fn dlopen(name: *const c_char, how: c_int) -> *mut c_void;
    fn dlsym(library: *mut c_void, name: *const c_char) -> *mut c_void;
}
fn library() -> Option<usize> {
    static L: OnceLock<usize> = OnceLock::new();
    const NOW: c_int = 2;
    // SAFETY: the system's own library.
    let l = *L.get_or_init(|| [c"libpcsclite.so.1", c"libpcsclite_real.so.1"].iter().map(|n| unsafe { dlopen(n.as_ptr(), NOW) } as usize).find(|&l| l != 0).unwrap_or(0));
    (l != 0).then_some(l)
}
/// Calls a function of the service's library; all are given plain words.
macro_rules! ask {
    ($name:literal ( $($a:expr => $t:ty),* )) => {{
        // SAFETY: a function of that name and shape, given what the caller gave.
        match library().map(|l| unsafe { dlsym(l as *mut c_void, $name.as_ptr()) }).filter(|f| !f.is_null()) {
            Some(f) => unsafe { std::mem::transmute::<*mut c_void, unsafe extern "C" fn($($t),*) -> c_long>(f)($($a),*) as i32 },
            None => NO_SERVICE,
        }
    }};
}
/// A number the caller has, lent to a function that writes a longer one.
struct Lent(*mut u32, c_ulong);
impl Lent {
    fn new(p: *mut u32) -> Self {
        // SAFETY: the caller's variable. All ones is a wish for memory, at either length.
        let v = if p.is_null() { 0 } else { unsafe { *p } };
        Self(p, if v == u32::MAX { c_ulong::MAX } else { v as c_ulong })
    }
    fn at(&mut self) -> *mut c_ulong {
        if self.0.is_null() { std::ptr::null_mut() } else { &mut self.1 }
    }
}
impl Drop for Lent {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: as above.
            unsafe { *self.0 = self.1 as u32 };
        }
    }
}

extern "C" fn establish(scope: u32, _a: *const c_void, _b: *const c_void, out: *mut i32) -> i32 {
    if out.is_null() {
        return INVALID;
    }
    let mut c: c_long = 0;
    let r = ask!(c"SCardEstablishContext"(scope as c_ulong => c_ulong, std::ptr::null() => *const c_void, std::ptr::null() => *const c_void, &mut c => *mut c_long));
    // SAFETY: the caller's variable.
    unsafe { *out = c as i32 };
    r
}
/// A context or card, whose number is as long as it is here.
fn whole(n: i32) -> c_long {
    n as u32 as c_long
}
extern "C" fn end_context(c: i32) -> i32 {
    ask!(c"SCardReleaseContext"(whole(c) => c_long))
}
extern "C" fn is_context(c: i32) -> i32 {
    ask!(c"SCardIsValidContext"(whole(c) => c_long))
}
extern "C" fn cancel(c: i32) -> i32 {
    ask!(c"SCardCancel"(whole(c) => c_long))
}
extern "C" fn connect(c: i32, reader: *const c_char, share: u32, protocols: u32, card: *mut i32, active: *mut u32) -> i32 {
    if card.is_null() {
        return INVALID;
    }
    let (mut h, mut p): (c_long, _) = (0, Lent::new(active));
    let r = ask!(c"SCardConnect"(whole(c) => c_long, reader => *const c_char, share as c_ulong => c_ulong, protocols as c_ulong => c_ulong, &mut h => *mut c_long, p.at() => *mut c_ulong));
    // SAFETY: the caller's variable.
    unsafe { *card = h as i32 };
    r
}
extern "C" fn reconnect(card: i32, share: u32, protocols: u32, how: u32, active: *mut u32) -> i32 {
    let mut p = Lent::new(active);
    ask!(c"SCardReconnect"(whole(card) => c_long, share as c_ulong => c_ulong, protocols as c_ulong => c_ulong, how as c_ulong => c_ulong, p.at() => *mut c_ulong))
}
extern "C" fn disconnect(card: i32, how: u32) -> i32 {
    ask!(c"SCardDisconnect"(whole(card) => c_long, how as c_ulong => c_ulong))
}
extern "C" fn begin(card: i32) -> i32 {
    ask!(c"SCardBeginTransaction"(whole(card) => c_long))
}
extern "C" fn end(card: i32, how: u32) -> i32 {
    ask!(c"SCardEndTransaction"(whole(card) => c_long, how as c_ulong => c_ulong))
}
extern "C" fn status(card: i32, names: *mut c_char, names_size: *mut u32, state: *mut u32, protocol: *mut u32, atr: *mut u8, atr_size: *mut u32) -> i32 {
    let (mut n, mut s, mut p, mut a) = (Lent::new(names_size), Lent::new(state), Lent::new(protocol), Lent::new(atr_size));
    ask!(c"SCardStatus"(whole(card) => c_long, names => *mut c_char, n.at() => *mut c_ulong, s.at() => *mut c_ulong, p.at() => *mut c_ulong, atr => *mut u8, a.at() => *mut c_ulong))
}
#[allow(unused_unsafe)] // `ask` has its own.
extern "C" fn changes(c: i32, wait: u32, readers: *mut Reader, n: u32) -> i32 {
    if readers.is_null() && n > 0 {
        return INVALID;
    }
    // SAFETY: the caller's list of `n`; its records are packed, so each is read by the byte.
    unsafe {
        let mut host: Vec<HostReader> = (0..n as usize)
            .map(|i| {
                let r = readers.add(i).read_unaligned();
                HostReader { name: r.name, user: r.user, known: r.known as c_ulong, now: r.now as c_ulong, atr_size: r.atr_size as c_ulong, atr: r.atr }
            })
            .collect();
        let wait = if wait == u32::MAX { c_ulong::MAX } else { wait as c_ulong };
        let r = ask!(c"SCardGetStatusChange"(whole(c) => c_long, wait => c_ulong, host.as_mut_ptr() => *mut HostReader, n as c_ulong => c_ulong));
        for (i, h) in host.iter().enumerate() {
            readers.add(i).write_unaligned(Reader { name: h.name, user: h.user, known: h.known as u32, now: h.now as u32, atr_size: h.atr_size as u32, atr: h.atr });
        }
        r
    }
}
extern "C" fn control(card: i32, code: u32, give: *const c_void, give_size: u32, take: *mut c_void, take_size: u32, got: *mut u32) -> i32 {
    let mut g = Lent::new(got);
    ask!(c"SCardControl"(whole(card) => c_long, code as c_ulong => c_ulong, give => *const c_void, give_size as c_ulong => c_ulong, take => *mut c_void, take_size as c_ulong => c_ulong, g.at() => *mut c_ulong))
}
extern "C" fn attribute(card: i32, id: u32, to: *mut u8, size: *mut u32) -> i32 {
    let mut n = Lent::new(size);
    ask!(c"SCardGetAttrib"(whole(card) => c_long, id as c_ulong => c_ulong, to => *mut u8, n.at() => *mut c_ulong))
}
extern "C" fn set_attribute(card: i32, id: u32, from: *const u8, size: u32) -> i32 {
    ask!(c"SCardSetAttrib"(whole(card) => c_long, id as c_ulong => c_ulong, from => *const u8, size as c_ulong => c_ulong))
}
#[allow(unused_unsafe)] // `ask` has its own.
extern "C" fn transmit(card: i32, how: *const Request, give: *const u8, give_size: u32, back: *mut Request, take: *mut u8, take_size: *mut u32) -> i32 {
    if how.is_null() {
        return INVALID;
    }
    let host = |r: Request| HostRequest { protocol: r.protocol as c_ulong, size: std::mem::size_of::<HostRequest>() as c_ulong };
    // SAFETY: the caller's records.
    unsafe {
        let how = host(how.read_unaligned());
        let mut b = if back.is_null() { None } else { Some(host(back.read_unaligned())) };
        let mut n = Lent::new(take_size);
        let r = ask!(c"SCardTransmit"(whole(card) => c_long, &how => *const HostRequest, give => *const u8, give_size as c_ulong => c_ulong, b.as_mut().map_or(std::ptr::null_mut(), |b| b) => *mut HostRequest, take => *mut u8, n.at() => *mut c_ulong));
        if let Some(b) = b {
            back.write_unaligned(Request { protocol: b.protocol as u32, size: 8 });
        }
        r
    }
}
extern "C" fn readers(c: i32, groups: *const c_char, to: *mut c_char, size: *mut u32) -> i32 {
    let mut n = Lent::new(size);
    ask!(c"SCardListReaders"(whole(c) => c_long, groups => *const c_char, to => *mut c_char, n.at() => *mut c_ulong))
}
extern "C" fn groups(c: i32, to: *mut c_char, size: *mut u32) -> i32 {
    let mut n = Lent::new(size);
    ask!(c"SCardListReaderGroups"(whole(c) => c_long, to => *mut c_char, n.at() => *mut c_ulong))
}
extern "C" fn free(c: i32, p: *const c_void) -> i32 {
    ask!(c"SCardFreeMemory"(whole(c) => c_long, p => *const c_void))
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    type P = *const c_void;
    let all: [(&'static str, P); 21] = [
        ("_SCardEstablishContext", establish as P),
        ("_SCardReleaseContext", end_context as P),
        ("_SCardIsValidContext", is_context as P),
        ("_SCardCancel", cancel as P),
        ("_SCardConnect", connect as P),
        ("_SCardReconnect", reconnect as P),
        ("_SCardDisconnect", disconnect as P),
        ("_SCardBeginTransaction", begin as P),
        ("_SCardEndTransaction", end as P),
        ("_SCardStatus", status as P),
        ("_SCardGetStatusChange", changes as P),
        ("_SCardControl", control as P),
        ("_SCardControl132", control as P),
        ("_SCardGetAttrib", attribute as P),
        ("_SCardSetAttrib", set_attribute as P),
        ("_SCardTransmit", transmit as P),
        ("_SCardListReaders", readers as P),
        ("_SCardListReaderGroups", groups as P),
        ("_SCardFreeMemory", free as P),
        ("_g_rgSCardT0Pci", (&raw const T0).cast()),
        ("_g_rgSCardT1Pci", (&raw const T1).cast()),
    ];
    syms.extend(all.map(|(n, f)| (n, f as usize)));
    syms.insert("_g_rgSCardRawPci", &raw const RAW as usize);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_are_as_a_mac_packs_them() {
        assert_eq!((std::mem::size_of::<Request>(), std::mem::size_of::<Reader>()), (8, 61));
        // Whether or not the service runs, a context that was never made is none.
        assert_ne!(is_context(0x1234), 0);
        let mut c = 0;
        if establish(2, std::ptr::null(), std::ptr::null(), &mut c) == 0 {
            assert_eq!((is_context(c), end_context(c)), (0, 0));
        }
    }
}
