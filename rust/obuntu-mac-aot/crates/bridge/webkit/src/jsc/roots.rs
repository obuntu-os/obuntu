//! Which `JSValueRef`s does the app still hold?
//!
//! JavaScriptCore keeps a value alive while it is protected, reachable from other values, or
//! *on a thread's stack*: apps rely on the last rule all the time (`JSEvaluateScript` and then
//! `JSValueToStringCopy` on the result, no protection in between). QuickJS counts references
//! instead, so the group owns one counted reference per value it handed out and drops it when
//! this scan no longer finds the value in the registers or on the stack.
//!
//! Apple-chip programs run translated: their registers sit in an `Arm64Context` on the host stack
//! (covered by the host scan) and their stack is separate memory that the context's `sp` points
//! into. Those contexts are recognised by their layout and their stacks are scanned as well, up
//! to the outermost frame record: Apple's arm64 ABI requires a valid frame-pointer chain, and it
//! starts at zero for every call from the host. (Such a stack is ordinary heap memory, so
//! scanning on to the end of its mapping would find every reference there is.)

use obuntu_aot_arm64::context::{
    Arm64Context, OFF_ABI_CALL, OFF_GUEST_BASE, OFF_NATIVE_TEXT, OFF_PCMAP_LEN, OFF_PCMAP_PTR, OFF_SP,
};
use std::cell::Cell;
use std::ffi::{c_int, c_void};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

extern "C" {
    fn pthread_self() -> usize;
    fn pthread_getattr_np(thread: usize, attr: *mut c_void) -> c_int;
    fn pthread_attr_getstack(attr: *const c_void, addr: *mut *mut c_void, size: *mut usize) -> c_int;
    fn pthread_attr_destroy(attr: *mut c_void) -> c_int;
}

/// The largest guest stack there is (the main thread's is 2 MiB).
const MAX_GUEST_STACK: usize = 8 << 20;
const OFF_FP: i32 = 29 * 8;

/// This thread, as the groups know it: `alive` turns false when the thread ends, after which
/// nothing can be on its stack.
pub struct ThreadInfo {
    pub id: u64,
    pub alive: Arc<AtomicBool>,
    stack: Cell<(usize, usize)>,
}

impl Drop for ThreadInfo {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Release);
    }
}

thread_local! {
    static THREAD: ThreadInfo = ThreadInfo {
        id: { static NEXT: AtomicU64 = AtomicU64::new(1); NEXT.fetch_add(1, Ordering::Relaxed) },
        alive: Arc::new(AtomicBool::new(true)),
        stack: Cell::new(pthread_stack()),
    };
}

/// Runs `f` with this thread's record. Late in thread exit (thread-local destructors releasing
/// JavaScript objects) the record is gone and a temporary, already dead one stands in.
pub fn with_thread<R>(f: impl Fn(&ThreadInfo) -> R) -> R {
    THREAD.try_with(&f).unwrap_or_else(|_| {
        let id = (1 << 63) | unsafe { pthread_self() } as u64;
        f(&ThreadInfo { id, alive: Arc::new(AtomicBool::new(false)), stack: Cell::new(pthread_stack()) })
    })
}

fn pthread_stack() -> (usize, usize) {
    let mut attr = [0u64; 16]; // pthread_attr_t is 56 bytes
    let (mut lo, mut size) = (std::ptr::null_mut(), 0usize);
    unsafe {
        let a = attr.as_mut_ptr() as *mut c_void;
        if pthread_getattr_np(pthread_self(), a) != 0 {
            return (0, 0);
        }
        pthread_attr_getstack(a, &mut lo, &mut size);
        pthread_attr_destroy(a);
    }
    (lo as usize, lo as usize + size)
}

/// Bytes left on the current stack, or `None` when running on a stack of the app's own making.
pub fn stack_left() -> Option<usize> {
    let here = 0u8;
    let sp = std::hint::black_box(&here) as *const u8 as usize;
    let (lo, hi) = with_thread(|t| t.stack.get());
    (sp > lo && sp < hi).then(|| sp - lo)
}

/// Readable+writable mappings of this process.
fn writable_mappings() -> Vec<(usize, usize)> {
    let maps = std::fs::read_to_string("/proc/self/maps").unwrap_or_default();
    maps.lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            let (lo, hi) = f.next()?.split_once('-')?;
            let r = (usize::from_str_radix(lo, 16).ok()?, usize::from_str_radix(hi, 16).ok()?);
            f.next()?.starts_with("rw").then_some(r)
        })
        .collect()
}

/// The end of the outermost frame of a guest stack, following the frame records `{fp, lr}`
/// from `fp`. A chain that breaks off ends the stack at its last good record.
unsafe fn guest_stack_top(maps: &[(usize, usize)], sp: usize, mut fp: usize) -> usize {
    let limit = mapping_end(maps, sp).unwrap_or(sp).min(sp + MAX_GUEST_STACK);
    let mut top = sp;
    while fp & 7 == 0 && fp >= top && fp + 16 <= limit {
        top = fp + 16;
        fp = unsafe { std::ptr::read_volatile(fp as *const usize) };
    }
    top
}

fn mapping_end(maps: &[(usize, usize)], addr: usize) -> Option<usize> {
    maps.iter().find(|(lo, hi)| addr >= *lo && addr < *hi).map(|m| m.1)
}

unsafe fn scan_range(lo: usize, hi: usize, visit: &mut dyn FnMut(usize)) {
    let mut p = (lo + 7) & !7;
    while p + 8 <= hi {
        visit(unsafe { std::ptr::read_volatile(p as *const usize) });
        p += 8;
    }
}

fn in_program_text(addr: usize) -> bool {
    // Everything in this program is linked into one image, far below 1 GiB.
    addr != 0 && addr.abs_diff(scan_current_thread as *const () as usize) < 1 << 30
}

/// Does an `Arm64Context` start at `a`? A false match only makes the scan look at more memory.
unsafe fn looks_like_guest_context(a: usize) -> bool {
    let at = |off: i32| unsafe { std::ptr::read_volatile((a + off as usize) as *const usize) };
    in_program_text(at(OFF_ABI_CALL))
        && at(OFF_GUEST_BASE) != 0
        && at(OFF_NATIVE_TEXT) != 0
        && at(OFF_PCMAP_PTR) != 0
        && (1..1 << 32).contains(&at(OFF_PCMAP_LEN))
        && at(OFF_SP) > 0x1000
        && at(OFF_SP) & 15 == 0
}

/// Calls `visit` for every word in this thread's callee-saved registers and stack, and in the
/// stacks of the translated Apple-chip frames on it.
#[inline(never)]
pub fn scan_current_thread(visit: &mut dyn FnMut(usize)) {
    let mut regs = [0usize; 6];
    #[cfg(target_arch = "x86_64")]
    unsafe {
        std::arch::asm!(
            "mov [{0}], rbx", "mov [{0} + 8], rbp", "mov [{0} + 16], r12",
            "mov [{0} + 24], r13", "mov [{0} + 32], r14", "mov [{0} + 40], r15",
            in(reg) regs.as_mut_ptr(), options(nostack, preserves_flags)
        );
    }
    std::hint::black_box(&regs).iter().for_each(|&r| visit(r));
    let sp = regs.as_ptr() as usize;
    let (lo, hi) = with_thread(|t| t.stack.get());
    let mut maps = Vec::new();
    let mut ranges = Vec::new();
    if sp > lo && sp < hi {
        ranges.push((sp, hi));
    } else {
        // A coroutine or signal stack: scan that and what is mapped of the thread's own stack.
        maps = writable_mappings();
        if let Some(end) = mapping_end(&maps, sp) {
            ranges.push((sp, end));
        }
        if let Some(m) = maps.iter().find(|m| hi > m.0 && hi <= m.1) {
            ranges.push((m.0.max(lo), hi));
        }
    }
    let mut guest_frames = Vec::new();
    for &(from, to) in &ranges {
        unsafe { scan_range(from, to, visit) };
        let mut a = (from + 63) & !63;
        while a + std::mem::size_of::<Arm64Context>() <= to {
            if unsafe { looks_like_guest_context(a) } {
                let reg = |off: i32| unsafe { std::ptr::read_volatile((a + off as usize) as *const usize) };
                guest_frames.push((reg(OFF_SP), reg(OFF_FP)));
            }
            a += 64;
        }
    }
    if guest_frames.is_empty() {
        return;
    }
    if maps.is_empty() {
        maps = writable_mappings();
    }
    guest_frames.sort_unstable();
    guest_frames.dedup();
    for (sp, fp) in guest_frames {
        unsafe { scan_range(sp, guest_stack_top(&maps, sp, fp), visit) };
    }
}
