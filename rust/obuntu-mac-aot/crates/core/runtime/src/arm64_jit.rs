//! arm64 code that a program writes while it runs, as JavaScript engines do. It is translated
//! where it is first run, a function or so at a time, and again after the program has said that
//! it changed it (`sys_icache_invalidate`), which arm64 processors need to be told as well.

use obuntu_aot_arm64::context::Arm64Context;
use obuntu_aot_arm64::translate_arm64_text;
use std::collections::{BTreeMap, HashMap};
use std::ffi::{c_char, c_int, c_void};
use std::sync::{Mutex, OnceLock};

/// Stands for the number of an image in code of this kind.
pub const IMAGE: usize = usize::MAX;
/// Room for translated code, taken up only as it is used.
const ARENA: usize = 1 << 30;
/// Most instructions translated at once.
const MOST: usize = 1 << 14;

struct Chunk {
    end: u64,
    native: u64,
    native_end: u64,
    /// Each instruction's place in the arena.
    map: Vec<(u64, u32)>,
}

#[derive(Default)]
struct State {
    /// Executable memory of the program: start to end.
    regions: BTreeMap<u64, u64>,
    /// Translated stretches, by where they start.
    chunks: BTreeMap<u64, Chunk>,
    /// Where each instruction's translation is.
    native: HashMap<u64, u64>,
    /// The arena, to write to and to run.
    write: usize,
    run: usize,
    used: usize,
}

fn state() -> &'static Mutex<State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(Default::default)
}

fn page(at: u64) -> u64 {
    at & !4095
}

impl State {
    fn region(&self, at: u64) -> Option<(u64, u64)> {
        self.regions.range(..=at).next_back().map(|(&s, &e)| (s, e)).filter(|r| at < r.1)
    }

    fn add(&mut self, mut start: u64, mut end: u64) {
        // Join what touches it.
        while let Some((s, e)) = self.regions.range(..=end).next_back().map(|(&s, &e)| (s, e)).filter(|r| r.1 >= start) {
            self.regions.remove(&s);
            (start, end) = (start.min(s), end.max(e));
        }
        self.regions.insert(start, end);
    }

    fn remove(&mut self, start: u64, end: u64) {
        while let Some((s, e)) = self.regions.range(..end).next_back().map(|(&s, &e)| (s, e)).filter(|r| r.1 > start) {
            self.regions.remove(&s);
            if s < start {
                self.regions.insert(s, start);
            }
            if e > end {
                self.regions.insert(end, e);
            }
        }
        self.forget(start, end);
    }

    /// Drops the translations of anything in a range. Their code stays: a thread may be in it.
    fn forget(&mut self, start: u64, end: u64) {
        let old: Vec<u64> = self.chunks.range(start.saturating_sub(4 * MOST as u64)..end).filter(|(_, c)| c.end > start).map(|c| *c.0).collect();
        for at in old {
            let Some(c) = self.chunks.remove(&at) else { continue };
            for (va, off) in &c.map {
                if self.native.get(va) == Some(&(self.run as u64 + *off as u64)) {
                    self.native.remove(va);
                }
            }
        }
    }

    fn arena(&mut self) -> Option<()> {
        if self.run != 0 {
            return Some(());
        }
        extern "C" {
            fn memfd_create(name: *const c_char, flags: u32) -> c_int;
            fn ftruncate(fd: c_int, len: i64) -> c_int;
            fn mmap(at: *mut u8, len: usize, prot: c_int, flags: c_int, fd: c_int, off: i64) -> *mut u8;
            fn close(fd: c_int) -> c_int;
        }
        const CLOEXEC: u32 = 1;
        const SHARED: c_int = 1;
        // The same memory twice, so that no page is ever writable and executable at once.
        // SAFETY: new mappings of a new file.
        unsafe {
            let fd = memfd_create(c"arm64-code".as_ptr(), CLOEXEC);
            if fd < 0 || ftruncate(fd, ARENA as i64) != 0 {
                return None;
            }
            let (w, r) = (mmap(std::ptr::null_mut(), ARENA, 3, SHARED, fd, 0), mmap(std::ptr::null_mut(), ARENA, 5, SHARED, fd, 0));
            close(fd);
            if w as isize == -1 || r as isize == -1 {
                return None;
            }
            (self.write, self.run) = (w as usize, r as usize);
        }
        Some(())
    }

    /// Translates from `at` to where the code there cannot go on.
    fn translate(&mut self, at: u64) -> Option<u64> {
        let (start, end) = self.region(at)?;
        self.arena()?;
        let most = (((end - at) / 4) as usize).min(MOST);
        // SAFETY: executable memory of the program, which it says holds code.
        let words = unsafe { std::slice::from_raw_parts(at as *const u32, most) };
        let mut n = 0;
        let mut furthest = 0usize;
        while n < most {
            let w = words[n];
            let forward = |bits: u32, low: u32| {
                let v = ((w >> low) << (32 - bits)) as i32 >> (32 - bits);
                (v > 0).then(|| n + v as usize)
            };
            let to = if w & 0xff00_0010 == 0x5400_0000 || w & 0x7e00_0000 == 0x3400_0000 {
                forward(19, 5)
            } else if w & 0x7e00_0000 == 0x3600_0000 {
                forward(14, 5)
            } else {
                None
            };
            furthest = furthest.max(to.unwrap_or(0));
            n += 1;
            let is_end = w & 0xfc00_0000 == 0x1400_0000 // b
                || w & 0xfe1f_0000 == 0xd61f_0000 && w >> 21 & 3 != 1 // br, ret
                || w & 0xffe0_001f == 0xd420_0000 // brk
                || w >> 16 == 0;
            if is_end && furthest < n {
                break;
            }
        }
        // SAFETY: as above.
        let bytes = unsafe { std::slice::from_raw_parts(at as *const u8, n * 4) };
        let out = translate_arm64_text(bytes, at, start, &HashMap::new());
        let from = self.used.next_multiple_of(16);
        if from + out.native_text.len() > ARENA {
            eprintln!("[obuntu-mac-aot] no more room for code the program makes");
            return None;
        }
        // SAFETY: a part of the arena that nothing uses yet.
        unsafe { std::ptr::copy_nonoverlapping(out.native_text.as_ptr(), (self.write + from) as *mut u8, out.native_text.len()) };
        self.used = from + out.native_text.len();
        let map: Vec<(u64, u32)> = out.pc_map.iter().map(|&(va, off)| (va, from as u32 + off)).collect();
        for &(va, off) in &map {
            // What is translated already, and may be running, stays as it is.
            self.native.entry(va).or_insert(self.run as u64 + off as u64);
        }
        let native = self.run as u64 + from as u64;
        self.native.insert(at, native);
        self.chunks.insert(at, Chunk { end: at + n as u64 * 4, native, native_end: self.run as u64 + self.used as u64, map });
        Some(native)
    }

    fn find(&mut self, at: u64) -> Option<u64> {
        match self.native.get(&at) {
            Some(&n) => Some(n),
            None => self.translate(at),
        }
    }
}

fn lock() -> std::sync::MutexGuard<'static, State> {
    state().lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether the program may run what is at this address, outside its images.
pub fn is_code(at: u64) -> bool {
    lock().region(at).is_some()
}

/// The translation of what is at `at`, for code of the same region.
pub fn same_region(c: &Arm64Context, at: u64) -> Option<u64> {
    let mut s = lock();
    if s.region(at)?.0 != c.guest_base {
        return None;
    }
    s.find(at)
}

/// Makes this what `c` runs; gives back the translation.
pub fn select(c: &mut Arm64Context, at: u64) -> Option<u64> {
    let mut s = lock();
    let (start, _) = s.region(at)?;
    let native = s.find(at)?;
    c.guest_base = start;
    (c.native_text, c.pcmap_ptr, c.pcmap_len) = (0, 0, 0);
    c.got_ptr = IMAGE as u64;
    Some(native)
}

/// Which instruction translated code is at, and whether at its start.
pub fn pc(native: u64) -> Option<(u64, bool)> {
    let s = state().try_lock().ok()?;
    let c = s.chunks.values().find(|c| (c.native..c.native_end).contains(&native))?;
    let off = (native - s.run as u64) as u32;
    let i = c.map.partition_point(|e| e.1 <= off).checked_sub(1)?;
    Some((c.map[i].0, c.map[i].1 == off))
}

/// The program's memory from `start` on may be run from now on, or not any more.
fn executable(start: usize, len: usize, yes: bool) {
    let (start, end) = (page(start as u64), page((start + len) as u64 + 4095));
    let mut s = lock();
    if yes {
        s.add(start, end);
        crate::arm64_nest::add_image(start, end);
    } else {
        s.remove(start, end);
    }
}

fn changed(start: usize, len: usize) {
    lock().forget(start as u64, (start + len) as u64);
}

extern "C" fn sys_icache_invalidate(at: *const c_void, len: usize) {
    changed(at as usize, len);
}
/// `__clear_cache`, the compiler's name for the same, from one address to another.
extern "C" fn clear_cache(from: usize, to: usize) {
    changed(from, to.saturating_sub(from));
}
extern "C" fn sys_dcache_flush(_: *const c_void, _: usize) {
    // Every processor here sees what any of them writes.
}
/// Which of writing and running a thread may do with such memory. It is never run itself, so it
/// can stay writable; what this must keep is that it can be written when it is off.
extern "C" fn pthread_jit_write_protect_np(_on: c_int) {}
extern "C" fn pthread_jit_write_protect_supported_np() -> c_int {
    1
}

pub fn symbol(name: &str) -> Option<usize> {
    Some(match name {
        "___clear_cache" => clear_cache as *const () as usize,
        "_sys_icache_invalidate" => sys_icache_invalidate as *const () as usize,
        "_sys_dcache_flush" => sys_dcache_flush as *const () as usize,
        "_pthread_jit_write_protect_np" => pthread_jit_write_protect_np as *const () as usize,
        "_pthread_jit_write_protect_supported_np" => pthread_jit_write_protect_supported_np as *const () as usize,
        _ => return None,
    })
}

pub fn watch() {
    obuntu_abi_darwin::posix::set_arm64_memory(executable);
    obuntu_aot_arm64::simd_exec::set_code_changed(changed);
}
