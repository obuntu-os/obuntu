//! `OBUNTU_MAC_CHECK_MEMORY=1`: finds who writes past the end of what Swift code was given. Each
//! block gets a mark after its end, which is looked at when the block goes and now and then before.

use crate::fast::HashMap;
use std::cell::Cell;
use std::sync::{Mutex, OnceLock};

const MARK: [u8; 16] = [0xa5, 0x5a, 0xc3, 0x3c, 0x96, 0x69, 0xf0, 0x0f, 0xa5, 0x5a, 0xc3, 0x3c, 0x96, 0x69, 0xf0, 0x0f];
/// How much more a block takes with its mark.
pub const EXTRA: usize = MARK.len();

struct Block {
    size: usize,
    what: &'static str,
    /// The app's code that asked for it, if that is known.
    by: u64,
    told: bool,
}
static BLOCKS: Mutex<Option<HashMap<usize, Block>>> = Mutex::new(None);
thread_local! {
    static CALLER: Cell<u64> = const { Cell::new(0) };
}

pub fn is_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var_os("OBUNTU_MAC_CHECK_MEMORY").is_some();
        if on {
            let _ = std::thread::Builder::new().name("marks".into()).spawn(|| loop {
                std::thread::sleep(std::time::Duration::from_millis(20));
                sweep();
            });
        }
        on
    })
}
/// The app's code that calls now, for what it asks for next.
pub fn caller(at: u64) {
    CALLER.with(|c| c.set(at));
}
/// Room for a block of `size` with its mark.
pub fn room(size: usize) -> usize {
    if is_on() { size + EXTRA } else { size }
}
pub fn put(p: usize, size: usize, what: &'static str) {
    if p == 0 || !is_on() {
        return;
    }
    // SAFETY: there is room for it.
    unsafe { ((p + size) as *mut [u8; EXTRA]).write_unaligned(MARK) };
    let mut all = BLOCKS.lock().unwrap_or_else(|e| e.into_inner());
    all.get_or_insert_with(HashMap::default).insert(p, Block { size, what, by: CALLER.with(Cell::get), told: false });
}
/// What was asked for, of a block that has a mark.
pub fn size_of(p: usize) -> Option<usize> {
    if !is_on() {
        return None;
    }
    BLOCKS.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.get(&p).map(|b| b.size)
}
/// Before a block goes.
pub fn take(p: usize) {
    if p == 0 || !is_on() {
        return;
    }
    let gone = BLOCKS.lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|a| a.remove(&p));
    if let Some(mut b) = gone {
        look(p, &mut b, "when it went");
    }
}
fn sweep() {
    let mut all = BLOCKS.lock().unwrap_or_else(|e| e.into_inner());
    // It is not freed meanwhile: that waits for the same lock.
    all.iter_mut().flatten().for_each(|(p, b)| look(*p, b, "while it was in use"));
}
fn look(p: usize, b: &mut Block, when: &str) {
    // SAFETY: the block is there.
    let now = unsafe { ((p + b.size) as *const [u8; EXTRA]).read_unaligned() };
    if now != MARK && !std::mem::replace(&mut b.told, true) {
        let words: Vec<String> = (0..(b.size / 8 + 2).min(10)).map(|i| format!("{:x}", unsafe { ((p + i * 8) as *const u64).read_unaligned() })).collect();
        eprintln!("[marks] {} of {} bytes at {p:#x}, asked for by {}, was written past its end, found {when}: after it {now:02x?}; it starts with {}", b.what, b.size, place(b.by), words.join(" "));
    }
}
/// The file an address is in, and where in it.
fn place(at: u64) -> String {
    let maps = std::fs::read_to_string("/proc/self/maps").unwrap_or_default();
    let of = |l: &str| {
        let f: Vec<&str> = l.split_whitespace().collect();
        let (lo, hi) = f.first()?.split_once('-')?;
        let (lo, hi, offset) = (u64::from_str_radix(lo, 16).ok()?, u64::from_str_radix(hi, 16).ok()?, u64::from_str_radix(f.get(2)?, 16).ok()?);
        (lo..hi).contains(&at).then(|| format!("{} + {:#x}", f.get(5).map_or("?", |p| p.rsplit('/').next().unwrap_or(p)), at - lo + offset))
    };
    maps.lines().find_map(of).unwrap_or_else(|| format!("{at:#x}"))
}
