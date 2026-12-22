//! Swift heap objects: allocation, strong / unowned / weak reference counting,
//! boxes, BridgeObject and "unknown object" (Swift or Objective-C) entry points.
//!
//! Object header (Darwin x86_64): `{ metadata/isa: *const Metadata, refCounts: u64 }`.
//! Inline reference-count word, as the Darwin ABI lays it out:
//!   bit 0       pure-Swift-dealloc
//!   bits 1..31  unowned reference count (the strong references together hold +1)
//!   bit 32      is-deiniting
//!   bits 33..62 strong *extra* reference count (count - 1)
//!   bit 62+63   side-table form: bit 63 UseSlowRC, bit 62 side-table mark,
//!               bits 0..61 = side table address >> 3
//!   immortal:   bit 63 set and bits 0..31 all ones (statically emitted objects)
//! Weak references need a side table (`SideTable`), which then owns the counts.

#![allow(non_snake_case)]

use super::abi::{self, fatal, rd64, wr64};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

pub const PURE_SWIFT_DEALLOC: u64 = 1;
pub const UNOWNED_ONE: u64 = 1 << 1;
pub const UNOWNED_MASK: u64 = 0x7fff_ffff << 1;
pub const DEINITING: u64 = 1 << 32;
pub const STRONG_SHIFT: u32 = 33;
pub const STRONG_ONE: u64 = 1 << STRONG_SHIFT;
pub const STRONG_MASK: u64 = 0x1fff_ffff << STRONG_SHIFT;
pub const USE_SLOW_RC: u64 = 1 << 63;
pub const SIDE_TABLE_MARK: u64 = 1 << 62;
pub const IMMORTAL_LOW: u64 = 0xffff_ffff;
/// Initial count of a fresh object: strong 1 (extra 0), unowned 1, pure Swift dealloc.
pub const INITIAL: u64 = UNOWNED_ONE | PURE_SWIFT_DEALLOC;
/// Value the runtime writes into immortal objects.
pub const IMMORTAL: u64 = USE_SLOW_RC | IMMORTAL_LOW | STRONG_MASK;

/// Side table: the object, a count word in the inline layout (never itself in
/// side-table form), and the weak count (+1 held collectively by unowned refs).
#[repr(C)]
pub struct SideTable {
    pub object: AtomicU64,
    pub bits: AtomicU64,
    pub weak: AtomicU32,
}

extern "C" {
    fn malloc(n: usize) -> *mut u8;
    fn free(p: *mut u8);
    fn posix_memalign(out: *mut *mut u8, align: usize, size: usize) -> i32;
}

#[inline]
fn is_immortal(bits: u64) -> bool {
    (bits & USE_SLOW_RC != 0 && bits & SIDE_TABLE_MARK == 0)
        || ((bits & IMMORTAL_LOW) == IMMORTAL_LOW && bits & SIDE_TABLE_MARK == 0)
        || bits <= PURE_SWIFT_DEALLOC
}
#[inline]
fn has_side_table(bits: u64) -> bool {
    bits & (USE_SLOW_RC | SIDE_TABLE_MARK) == (USE_SLOW_RC | SIDE_TABLE_MARK)
}
#[inline]
fn side_table_of(bits: u64) -> &'static SideTable {
    unsafe { &*(((bits & !(USE_SLOW_RC | SIDE_TABLE_MARK)) << 3) as *const SideTable) }
}
#[inline]
fn rc_word(obj: u64) -> &'static AtomicU64 {
    abi::atomic64(obj + 8)
}
/// The atomic word that currently holds `obj`'s strong/unowned counts.
fn counts(obj: u64) -> Option<&'static AtomicU64> {
    // Every real Swift/ObjC heap object has an `isa`/class-metadata pointer (>= 0x1000) at `[obj+0]`.
    // Value-type metadata records (`K_STRUCT=0x200`, `K_ENUM=0x201`, etc.) have `kind < 0x1000`
    // at `[md+0]` and a descriptor pointer at `[md+8]`, so they must never be refcounted.
    if rd64(obj) < 0x1000 {
        return None;
    }
    let w = rc_word(obj);
    let b = w.load(Ordering::Relaxed);
    if has_side_table(b) {
        let st_addr = (b & !(USE_SLOW_RC | SIDE_TABLE_MARK)) << 3;
        if st_addr < 4096 || st_addr >= 0x0000_7fff_ffff_0000 {
            if std::env::var_os("OBUNTU_MAC_SWIFT_TRACE").is_some() {
                let isa = rd64(obj);
                eprintln!("obuntu-mac swift: BOGUS side_table obj={obj:#x} isa={isa:#x} bits={b:#x} st={st_addr:#x}");
            }
            return None;
        }
        return Some(&side_table_of(b).bits);
    }
    if is_immortal(b) {
        return None;
    }
    Some(w)
}

#[inline]
fn valid(obj: u64) -> bool {
    obj >= 4096
        && obj < 0x0000_7fff_ffff_0000
        && obj & 0x8000_0000_0000_0007 == 0
        && !super::arena::contains(obj)
}

// ---------------------------------------------------------------- allocation

static SWIFT_GUARD_MAP: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<u64, (usize, u64)>>> =
    std::sync::OnceLock::new();
fn swift_guard_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("OBUNTU_MAC_SWIFT_GUARD").is_some())
}
const GUARD_MAGIC: u64 = 0x5A5A_CAFE_BABE_1337;

/// With `OBUNTU_MAC_SWIFT_GUARD`, the size requested for a block `swift_slowAlloc` returned:
/// `malloc_size` must report that rather than the block's real size, which includes the guard
/// words, or Swift arrays (which size their capacity by `malloc_size`) would write over them.
pub fn guarded_size(p: u64) -> Option<usize> {
    if !swift_guard_enabled() {
        return None;
    }
    SWIFT_GUARD_MAP.get()?.lock().ok()?.get(&p).map(|e| e.0)
}

pub extern "C" fn swift_slowAlloc(size: usize, align_mask: usize) -> u64 {
    let guard = swift_guard_enabled();
    let req = if guard { size.max(1).saturating_add(16) } else { size.max(1) };
    let p = if align_mask == usize::MAX || align_mask <= 15 {
        unsafe { malloc(req) }
    } else {
        let align = align_mask.saturating_add(1).next_power_of_two().max(std::mem::size_of::<usize>());
        let mut p = std::ptr::null_mut();
        unsafe { posix_memalign(&mut p, align, req) };
        p
    };
    if p.is_null() {
        fatal("swift_slowAlloc: out of memory");
    }
    let addr = p as u64;
    if guard {
        unsafe {
            ((addr + size.max(1) as u64) as *mut u64).write_unaligned(GUARD_MAGIC);
            ((addr + size.max(1) as u64 + 8) as *mut u64).write_unaligned(GUARD_MAGIC ^ 0xFFFF_FFFF);
        }
        SWIFT_GUARD_MAP
            .get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
            .lock()
            .unwrap()
            .insert(addr, (size.max(1), 0));
    }
    addr
}

fn check_guard_tail(p: u64, ctx: &str) {
    if !swift_guard_enabled() {
        return;
    }
    if let Some((sz, md)) = SWIFT_GUARD_MAP
        .get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
        .lock()
        .unwrap()
        .remove(&p)
    {
        let m0 = unsafe { ((p + sz as u64) as *const u64).read_unaligned() };
        let m1 = unsafe { ((p + sz as u64 + 8) as *const u64).read_unaligned() };
        if m0 != GUARD_MAGIC || m1 != (GUARD_MAGIC ^ 0xFFFF_FFFF) {
            let tn = if md != 0 { super::generic::type_name(md, true) } else { "slowAlloc".into() };
            let g0 = if md >= 0x1000 && super::metadata::is_swift_class(md) { rd64(md + 80) } else { 0 };
            let g1 = if md >= 0x1000 && super::metadata::is_swift_class(md) { rd64(md + 88) } else { 0 };
            let g0n = if g0 >= 0x1000 { super::generic::type_name(g0, true) } else { format!("{g0:#x}") };
            let g1n = if g1 >= 0x1000 { super::generic::type_name(g1, true) } else { format!("{g1:#x}") };
            let s0 = if g0 >= 0x1000 { super::metadata::stride_of(g0) } else { 0 };
            let s1 = if g1 >= 0x1000 { super::metadata::stride_of(g1) } else { 0 };
            let f16 = if sz >= 24 { rd64(p + 16) } else { 0 };
            let f24 = if sz >= 32 { rd64(p + 24) } else { 0 };
            let f32 = if sz >= 40 { rd64(p + 32) } else { 0 };
            eprintln!("!!! SWIFT HEAP OVERFLOW ({ctx}) p={p:#x} sz={sz} md={md:#x} ({tn}) g0={g0n}(s={s0}) g1={g1n}(s={s1}) +16={f16:#x} +24={f24:#x} +32={f32:#x} tail=[{m0:#x}, {m1:#x}] !!!");
            eprintln!("{}", std::backtrace::Backtrace::force_capture());
        }
    } else {
        let lr = crate::rosetta::current_guest_lr();
        let caller = if lr != 0 { crate::loader::describe(lr) } else { "host code".to_string() };
        eprintln!("!!! SWIFT HEAP: {ctx} of {p:#x}, which swift_slowAlloc never returned (caller {caller}) !!!");
    }
}

pub extern "C" fn swift_slowDealloc(p: u64, size: usize, align_mask: usize) {
    if p != 0 {
        if p < 0x10000 || p >= 0x0000_8000_0000_0000 || (p & 7) != 0 {
            if swift_guard_enabled() {
                let lr = crate::rosetta::current_guest_lr();
                let caller = if lr != 0 { crate::loader::describe(lr) } else { "host".to_string() };
                eprintln!("!!! swift_slowDealloc INVALID PTR p={p:#x} sz={size} am={align_mask:#x} guest_lr={caller} !!!");
            }
            return;
        }
        check_guard_tail(p, "slowDealloc");
        unsafe { free(p as *mut u8) }
    }
}

/// swift_allocObject(metadata, requiredSize, requiredAlignmentMask)
pub extern "C" fn swift_allocObject(metadata: u64, size: usize, align_mask: usize) -> u64 {
    if size < 16 {
        fatal(&format!("swift_allocObject: {} has no room for an object header ({size} bytes)", super::generic::type_name(metadata, true)));
    }
    let p = swift_slowAlloc(size, align_mask);
    if swift_guard_enabled() {
        if let Some(e) = SWIFT_GUARD_MAP
            .get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
            .lock()
            .unwrap()
            .get_mut(&p)
        {
            e.1 = metadata;
        }
    }
    if size > 16 {
        unsafe { std::ptr::write_bytes((p + 16) as *mut u8, 0, size - 16) };
    }
    wr64(p, metadata);
    wr64(p + 8, INITIAL);
    if std::env::var_os("OBUNTU_MAC_SWIFT_TRACE").is_some() {
        let tn = super::generic::type_name(metadata, true);
        if tn.contains("Scope") || tn.contains("Factory") || tn.contains("DictionaryStorage") {
            eprintln!("swift_allocObject p={p:#x} sz={size} md={metadata:#x} ({tn})");
        }
    }
    p
}

/// swift_initStackObject(metadata, object): a stack-promoted object.
/// Sets unowned count = 2 (`INITIAL + UNOWNED_ONE`) matching Swift's
/// `initForNotDeallocating()` so `deinit` runs when strong count hits 0,
/// while `swift_deallocObject` decrements unowned 2->1 without calling `free()`.
pub extern "C" fn swift_initStackObject(metadata: u64, obj: u64) -> u64 {
    wr64(obj, metadata);
    wr64(obj + 8, INITIAL + UNOWNED_ONE);
    obj
}

/// swift_initStaticObject(metadata, object): statically emitted object
/// (global array literals); made immortal, metadata written once.
pub extern "C" fn swift_initStaticObject(metadata: u64, obj: u64) -> u64 {
    // The compiler guards this with swift_once; still be idempotent.
    abi::atomic64(obj + 8).store(IMMORTAL, Ordering::Relaxed);
    abi::atomic64(obj).store(metadata, Ordering::Release);
    obj
}

pub extern "C" fn swift_verifyEndOfLifetime(obj: u64) {
    if valid(obj) {
        if let Some(w) = counts(obj) {
            let b = w.load(Ordering::Relaxed);
            if b & STRONG_MASK != 0 {
                fatal("Fatal error: Object was retained by an escaping closure");
            }
        }
    }
}

// ---------------------------------------------------------------- strong counts

pub extern "C" fn swift_retain(obj: u64) -> u64 {
    if valid(obj) {
        retain_n(obj, 1);
    }
    obj
}

pub extern "C" fn swift_retain_n(obj: u64, n: u32) -> u64 {
    if valid(obj) {
        retain_n(obj, n);
    }
    obj
}

pub extern "C" fn swift_nonatomic_retain(obj: u64) -> u64 {
    swift_retain(obj)
}
pub extern "C" fn swift_nonatomic_retain_n(obj: u64, n: u32) -> u64 {
    swift_retain_n(obj, n)
}

fn retain_n(obj: u64, n: u32) {
    let Some(w) = counts(obj) else { return };
    let add = (n as u64) << STRONG_SHIFT;
    let mut cur = w.load(Ordering::Relaxed);
    loop {
        if is_immortal(cur) && !has_side_table(cur) && w as *const _ as u64 == obj + 8 {
            return;
        }
        let strong = (cur & STRONG_MASK) >> STRONG_SHIFT;
        if strong + n as u64 > 0x1fff_ffff {
            fatal("Object was retained too many times");
        }
        match w.compare_exchange_weak(cur, cur + add, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return,
            Err(v) => cur = v,
        }
    }
}

/// swift_tryRetain: retain unless the object is already deiniting.
pub extern "C" fn swift_tryRetain(obj: u64) -> u64 {
    if !valid(obj) {
        return 0;
    }
    let Some(w) = counts(obj) else { return obj };
    let mut cur = w.load(Ordering::Relaxed);
    loop {
        if cur & DEINITING != 0 {
            return 0;
        }
        match w.compare_exchange_weak(cur, cur + STRONG_ONE, Ordering::Acquire, Ordering::Relaxed) {
            Ok(_) => return obj,
            Err(v) => cur = v,
        }
    }
}

pub extern "C" fn swift_release(obj: u64) {
    if valid(obj) {
        release_n(obj, 1);
    }
}
pub extern "C" fn swift_release_n(obj: u64, n: u32) {
    if valid(obj) && n > 0 {
        release_n(obj, n);
    }
}
pub extern "C" fn swift_nonatomic_release(obj: u64) {
    swift_release(obj)
}
pub extern "C" fn swift_nonatomic_release_n(obj: u64, n: u32) {
    swift_release_n(obj, n)
}

fn release_n(obj: u64, n: u32) {
    let Some(w) = counts(obj) else { return };
    let mut cur = w.load(Ordering::Relaxed);
    loop {
        if is_immortal(cur) && w as *const _ as u64 == obj + 8 {
            return;
        }
        let strong = (cur & STRONG_MASK) >> STRONG_SHIFT; // extra count
        if strong >= n as u64 {
            let new = cur - ((n as u64) << STRONG_SHIFT);
            match w.compare_exchange_weak(cur, new, Ordering::Release, Ordering::Relaxed) {
                Ok(_) => return,
                Err(v) => {
                    cur = v;
                    continue;
                }
            }
        }
        if strong + 1 != n as u64 {
            fatal("Object was released too many times");
        }
        if cur & DEINITING != 0 {
            fatal("Object was released while deiniting");
        }
        // last strong reference: mark deiniting (strong extra 0) and destroy
        let new = (cur & !STRONG_MASK) | DEINITING;
        match w.compare_exchange_weak(cur, new, Ordering::Acquire, Ordering::Relaxed) {
            Ok(_) => {
                std::sync::atomic::fence(Ordering::Acquire);
                dealloc_object(obj);
                return;
            }
            Err(v) => cur = v,
        }
    }
}

/// Run the class's heap destroyer (`[-2]` of the full metadata, swiftcc with the
/// object in r13). It ends in swift_deallocObject / swift_deallocClassInstance.
fn dealloc_object(obj: u64) {
    let md = rd64(obj);
    if md < 4096 || md >= 0x0000_7fff_ffff_0000 {
        if std::env::var_os("OBUNTU_MAC_SWIFT_TRACE").is_some() {
            eprintln!("swift dealloc_object BOGUS md={md:#x} obj={obj:#x}");
        }
        return;
    }
    if std::env::var_os("OBUNTU_MAC_SWIFT_TRACE").is_some() {
        let tn = super::generic::type_name(md, true);
        if tn.contains("Scope") || tn.contains("Factory") {
            eprintln!("swift dealloc_object obj={obj:#x} md={md:#x} ({tn})");
        }
    }
    let destroy = match abi::try_rd64(md.wrapping_sub(16)) {
        Some(d) => d,
        None => return,
    };
    if destroy < 0x10000 || destroy >= 0x0000_7fff_ffff_0000 {
        if std::env::var_os("OBUNTU_MAC_SWIFT_TRACE").is_some() {
            eprintln!("swift dealloc_object: invalid heap destroyer {destroy:#x} for obj={obj:#x} md={md:#x}");
        }
        return;
    }
    // Verify the destroyer pointer is actually mapped executable (Mach-O __TEXT or host binary / JIT)
    // so corrupted/non-Swift metadata can never branch into an unmapped data word like 0xe000000f8.
    let exec_ok = match crate::loader::segment_prot(destroy) {
        Some(p) => (p & 4) != 0,
        None => {
            #[repr(C)]
            struct DlInfo {
                fname: *const i8,
                fbase: *mut u8,
                sname: *const i8,
                saddr: *mut u8,
            }
            extern "C" {
                fn dladdr(addr: u64, info: *mut DlInfo) -> i32;
            }
            let mut info = DlInfo {
                fname: std::ptr::null(),
                fbase: std::ptr::null_mut(),
                sname: std::ptr::null(),
                saddr: std::ptr::null_mut(),
            };
            unsafe { dladdr(destroy, &mut info) != 0 }
        }
    };
    if !exec_ok {
        crate::telemetry::record_event(
            "swift_bad_deinit",
            "warn",
            &format!("skipped unmapped destroyer={destroy:#x} obj={obj:#x} md={md:#x}"),
        );
        return;
    }
    abi::call_self(destroy, obj, &[]);
}

/// swift_setDeallocating(object): mark deiniting without destroying (used by
/// inlined deinit paths).
pub extern "C" fn swift_setDeallocating(obj: u64) {
    if !valid(obj) {
        return;
    }
    if let Some(w) = counts(obj) {
        w.fetch_or(DEINITING, Ordering::Relaxed);
    }
}

pub extern "C" fn swift_retainCount(obj: u64) -> usize {
    if !valid(obj) {
        return 0;
    }
    match counts(obj) {
        None => usize::MAX >> 1,
        Some(w) => (((w.load(Ordering::Relaxed) & STRONG_MASK) >> STRONG_SHIFT) + 1) as usize,
    }
}
pub extern "C" fn swift_unownedRetainCount(obj: u64) -> usize {
    if !valid(obj) {
        return 0;
    }
    match counts(obj) {
        None => usize::MAX >> 1,
        Some(w) => ((w.load(Ordering::Relaxed) & UNOWNED_MASK) >> 1) as usize,
    }
}
pub extern "C" fn swift_weakRetainCount(obj: u64) -> usize {
    if !valid(obj) {
        return 0;
    }
    let b = rc_word(obj).load(Ordering::Relaxed);
    if has_side_table(b) {
        side_table_of(b).weak.load(Ordering::Relaxed) as usize
    } else {
        1
    }
}

pub fn is_deiniting(obj: u64) -> bool {
    match counts(obj) {
        None => false,
        Some(w) => w.load(Ordering::Relaxed) & DEINITING != 0,
    }
}

/// Exactly one strong reference.
pub fn is_unique_native(obj: u64) -> bool {
    match counts(obj) {
        None => false,
        Some(w) => w.load(Ordering::Acquire) & STRONG_MASK == 0,
    }
}

// ---------------------------------------------------------------- deallocation

/// swift_deallocObject(object, allocatedSize, allocatedAlignMask): called by a
/// destroyer after deinit. Frees now if no unowned references remain, else the
/// memory stays (a zombie) until the last unowned release.
pub extern "C" fn swift_deallocObject(obj: u64, _size: usize, _align: usize) {
    if !valid(obj) {
        return;
    }
    super::interop::will_free_native(obj);
    let w = rc_word(obj);
    let b = w.load(Ordering::Acquire);
    if has_side_table(b) {
        let st = side_table_of(b);
        st.object.store(0, Ordering::Release);
        unowned_release_on(obj, &st.bits, true);
        return;
    }
    if b & UNOWNED_MASK == UNOWNED_ONE {
        free_object(obj);
    } else {
        unowned_release_on(obj, w, false);
    }
}

pub extern "C" fn swift_deallocUninitializedObject(obj: u64, size: usize, align: usize) {
    swift_deallocObject(obj, size, align)
}

/// swift_deallocClassInstance(object, size, alignMask): Swift classes with an
/// Objective-C ancestor that does not use Swift refcounting go through
/// objc_destructInstance first (associated objects, ObjC weak references).
pub extern "C" fn swift_deallocClassInstance(obj: u64, size: usize, align: usize) {
    if !valid(obj) {
        return;
    }
    let md = rd64(obj);
    if !super::metadata::class_uses_swift_refcounting(md) {
        super::interop::objc_destruct_and_free(obj);
        return;
    }
    swift_deallocObject(obj, size, align)
}

/// swift_deallocPartialClassInstance(object, metadata, size, alignMask): an
/// initializer failed after the object was allocated; destroy the ivars of the
/// classes from the most derived down to (excluding) `metadata`'s superclass chain
/// that were initialized, then deallocate.
pub extern "C" fn swift_deallocPartialClassInstance(obj: u64, md: u64, size: usize, align: usize) {
    if !valid(obj) {
        return;
    }
    let orig_cls = rd64(obj);
    let mut cls = orig_cls;
    // destroy ivars of subclasses of `md` (their initializers ran up to the failure point
    // only for classes above md); Swift destroys ivars of classes *below* md.
    while cls != 0 && cls != md {
        if super::metadata::is_swift_class(cls) {
            let ivd = rd64(cls + 72);
            if ivd != 0 {
                abi::call_self(ivd, obj, &[]);
            }
        }
        cls = rd64(cls + 8);
    }
    if super::metadata::class_uses_swift_refcounting(orig_cls) {
        let w = rc_word(obj);
        // object never escaped: mark deiniting and free
        w.fetch_or(DEINITING, Ordering::Relaxed);
        swift_deallocObject(obj, size, align);
    } else {
        // ObjC-refcounted class: obj+8 is the first ivar, not a Swift refcount word!
        // Also `md`'s init failed before `super.init`, so `.cxx_destruct` must not
        // run for `md` or its uninitialized superclasses. Reset isa to NSObject so
        // side tables and associated objects are cleaned up and the allocation freed.
        wr64(obj, crate::frameworks::objc::nsobject());
        super::interop::objc_destruct_and_free(obj);
    }
}

fn free_object(obj: u64) {
    check_guard_tail(obj, "free_object");
    unsafe { free(obj as *mut u8) }
}

// ---------------------------------------------------------------- unowned

pub extern "C" fn swift_unownedRetain(obj: u64) -> u64 {
    if !valid(obj) {
        return obj;
    }
    if let Some(w) = counts(obj) {
        let old = w.fetch_add(UNOWNED_ONE, Ordering::Relaxed);
        if old & UNOWNED_MASK == UNOWNED_MASK {
            fatal("Object's unowned reference was retained too many times");
        }
    }
    obj
}
pub extern "C" fn swift_unownedRetain_n(obj: u64, n: u32) -> u64 {
    for _ in 0..n {
        swift_unownedRetain(obj);
    }
    obj
}
pub extern "C" fn swift_nonatomic_unownedRetain(obj: u64) -> u64 {
    swift_unownedRetain(obj)
}

pub extern "C" fn swift_unownedRelease(obj: u64) {
    if !valid(obj) {
        return;
    }
    let w = rc_word(obj);
    let b = w.load(Ordering::Acquire);
    if has_side_table(b) {
        unowned_release_on(obj, &side_table_of(b).bits, true);
    } else if !is_immortal(b) {
        unowned_release_on(obj, w, false);
    }
}
pub extern "C" fn swift_unownedRelease_n(obj: u64, n: u32) {
    for _ in 0..n {
        swift_unownedRelease(obj);
    }
}
pub extern "C" fn swift_nonatomic_unownedRelease(obj: u64) {
    swift_unownedRelease(obj)
}

fn unowned_release_on(obj: u64, w: &AtomicU64, side: bool) {
    let old = w.fetch_sub(UNOWNED_ONE, Ordering::AcqRel);
    if old & UNOWNED_MASK == 0 {
        fatal("Object's unowned reference was released too many times");
    }
    if old & UNOWNED_MASK == UNOWNED_ONE {
        // last unowned reference: the object is already deinited
        if side {
            let b = rc_word(obj).load(Ordering::Relaxed);
            let st = side_table_of(b);
            free_object(obj);
            side_weak_release(st);
        } else {
            free_object(obj);
        }
    }
}

/// swift_unownedRetainStrong: load an unowned reference as a strong one; traps if the
/// object was already deinited.
pub extern "C" fn swift_unownedRetainStrong(obj: u64) -> u64 {
    if !valid(obj) {
        return obj;
    }
    if swift_tryRetain(obj) == 0 {
        fatal("Attempted to read an unowned reference but object was already deallocated");
    }
    obj
}
pub extern "C" fn swift_nonatomic_unownedRetainStrong(obj: u64) -> u64 {
    swift_unownedRetainStrong(obj)
}
pub extern "C" fn swift_unownedRetainStrongAndRelease(obj: u64) -> u64 {
    let r = swift_unownedRetainStrong(obj);
    swift_unownedRelease(obj);
    r
}
pub extern "C" fn swift_unownedCheck(obj: u64) {
    if valid(obj) && is_deiniting(obj) {
        fatal("Attempted to read an unowned reference but object was already deallocated");
    }
}

// Unowned reference slots (`UnownedReference` = one word holding the object).
pub extern "C" fn swift_unownedInit(slot: u64, obj: u64) -> u64 {
    wr64(slot, obj);
    swift_unownedRetain(obj);
    slot
}
pub extern "C" fn swift_unownedAssign(slot: u64, obj: u64) -> u64 {
    let old = rd64(slot);
    if old != obj {
        swift_unownedRetain(obj);
        wr64(slot, obj);
        swift_unownedRelease(old);
    }
    slot
}
pub extern "C" fn swift_unownedLoadStrong(slot: u64) -> u64 {
    swift_unownedRetainStrong(rd64(slot))
}
pub extern "C" fn swift_unownedTakeStrong(slot: u64) -> u64 {
    let o = rd64(slot);
    let r = swift_unownedRetainStrong(o);
    swift_unownedRelease(o);
    r
}
pub extern "C" fn swift_unownedDestroy(slot: u64) {
    swift_unownedRelease(rd64(slot));
}
pub extern "C" fn swift_unownedCopyInit(dst: u64, src: u64) -> u64 {
    let o = rd64(src);
    wr64(dst, o);
    swift_unownedRetain(o);
    dst
}
pub extern "C" fn swift_unownedTakeInit(dst: u64, src: u64) -> u64 {
    wr64(dst, rd64(src));
    dst
}
pub extern "C" fn swift_unownedCopyAssign(dst: u64, src: u64) -> u64 {
    if dst != src {
        let n = rd64(src);
        swift_unownedRetain(n);
        let old = rd64(dst);
        wr64(dst, n);
        swift_unownedRelease(old);
    }
    dst
}
pub extern "C" fn swift_unownedTakeAssign(dst: u64, src: u64) -> u64 {
    if dst != src {
        let old = rd64(dst);
        wr64(dst, rd64(src));
        swift_unownedRelease(old);
    }
    dst
}

// ---------------------------------------------------------------- weak (native)
//
// A native weak slot holds `side_table | 2` (bit 1 marks native; ObjC weak slots
// hold an object or tagged pointer, never with bit 1 set alone for 8-aligned
// objects... tagged pointers have bit 0 set, so the native marker is bit 1 with
// bit 0 clear).

pub const WEAK_NATIVE: u64 = 2;

/// Get or create the side table of `obj` (moving the inline counts into it).
pub fn side_table(obj: u64) -> Option<&'static SideTable> {
    let w = rc_word(obj);
    let mut cur = w.load(Ordering::Acquire);
    let mut made: Option<*mut SideTable> = None;
    loop {
        if has_side_table(cur) {
            if let Some(m) = made {
                unsafe { drop(Box::from_raw(m)) };
            }
            return Some(side_table_of(cur));
        }
        if is_immortal(cur) {
            return None;
        }
        if cur & DEINITING != 0 {
            if let Some(m) = made {
                unsafe { drop(Box::from_raw(m)) };
            }
            return None;
        }
        let st = match made {
            Some(m) => m,
            None => {
                let b = Box::new(SideTable { object: AtomicU64::new(obj), bits: AtomicU64::new(0), weak: AtomicU32::new(1) });
                let p = Box::into_raw(b);
                made = Some(p);
                p
            }
        };
        unsafe { (*st).bits.store(cur, Ordering::Relaxed) };
        let new = USE_SLOW_RC | SIDE_TABLE_MARK | ((st as u64) >> 3);
        match w.compare_exchange_weak(cur, new, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return Some(unsafe { &*st }),
            Err(v) => cur = v,
        }
    }
}

fn side_weak_retain(st: &SideTable) {
    st.weak.fetch_add(1, Ordering::Relaxed);
}
fn side_weak_release(st: &SideTable) {
    if st.weak.fetch_sub(1, Ordering::AcqRel) == 1 {
        unsafe { drop(Box::from_raw(st as *const SideTable as *mut SideTable)) };
    }
}

fn weak_form(obj: u64) -> u64 {
    if !valid(obj) {
        return 0;
    }
    match side_table(obj) {
        Some(st) => {
            side_weak_retain(st);
            (st as *const SideTable as u64) | WEAK_NATIVE
        }
        None => {
            // immortal objects never die: store them directly (bit 1 clear, an
            // 8-aligned pointer), loads just return them.
            if is_immortal(rc_word(obj).load(Ordering::Relaxed)) {
                obj
            } else {
                0
            }
        }
    }
}

fn weak_drop(v: u64) {
    if v & 3 == WEAK_NATIVE {
        side_weak_release(unsafe { &*((v & !3) as *const SideTable) });
    }
}

fn weak_load(v: u64) -> u64 {
    if v == 0 {
        return 0;
    }
    if v & 3 != WEAK_NATIVE {
        return v; // immortal object stored directly
    }
    let st = unsafe { &*((v & !3) as *const SideTable) };
    let obj = st.object.load(Ordering::Acquire);
    if obj == 0 {
        return 0;
    }
    // try to retain through the side-table counts
    let mut cur = st.bits.load(Ordering::Relaxed);
    loop {
        if cur & DEINITING != 0 {
            return 0;
        }
        match st.bits.compare_exchange_weak(cur, cur + STRONG_ONE, Ordering::Acquire, Ordering::Relaxed) {
            Ok(_) => return obj,
            Err(x) => cur = x,
        }
    }
}

pub extern "C" fn swift_weakInit(slot: u64, obj: u64) -> u64 {
    wr64(slot, weak_form(obj));
    slot
}
pub extern "C" fn swift_weakAssign(slot: u64, obj: u64) -> u64 {
    let n = weak_form(obj);
    let old = rd64(slot);
    wr64(slot, n);
    weak_drop(old);
    slot
}
pub extern "C" fn swift_weakLoadStrong(slot: u64) -> u64 {
    weak_load(rd64(slot))
}
pub extern "C" fn swift_weakTakeStrong(slot: u64) -> u64 {
    let v = rd64(slot);
    let r = weak_load(v);
    weak_drop(v);
    wr64(slot, 0);
    r
}
pub extern "C" fn swift_weakDestroy(slot: u64) {
    let v = rd64(slot);
    wr64(slot, 0);
    weak_drop(v);
}
pub extern "C" fn swift_weakCopyInit(dst: u64, src: u64) -> u64 {
    let v = rd64(src);
    if v & 3 == WEAK_NATIVE {
        let st = unsafe { &*((v & !3) as *const SideTable) };
        if st.object.load(Ordering::Acquire) == 0 {
            wr64(dst, 0);
            return dst;
        }
        side_weak_retain(st);
    }
    wr64(dst, v);
    dst
}
pub extern "C" fn swift_weakTakeInit(dst: u64, src: u64) -> u64 {
    wr64(dst, rd64(src));
    dst
}
pub extern "C" fn swift_weakCopyAssign(dst: u64, src: u64) -> u64 {
    if dst != src {
        let old = rd64(dst);
        swift_weakCopyInit(dst, src);
        weak_drop(old);
    }
    dst
}
pub extern "C" fn swift_weakTakeAssign(dst: u64, src: u64) -> u64 {
    if dst != src {
        let old = rd64(dst);
        wr64(dst, rd64(src));
        weak_drop(old);
    }
    dst
}

/// True when a weak slot holds a native (side-table) reference rather than an ObjC weak.
pub fn weak_slot_is_native(v: u64) -> bool {
    v & 3 == WEAK_NATIVE || (v != 0 && v & 7 == 0 && super::interop::is_native_object(v))
}

// ---------------------------------------------------------------- uniqueness

pub extern "C" fn swift_isUniquelyReferenced_native(obj: u64) -> bool {
    valid(obj) && is_unique_native(obj)
}
pub extern "C" fn swift_isUniquelyReferenced_nonNull_native(obj: u64) -> bool {
    is_unique_native(obj)
}
pub extern "C" fn swift_isUniquelyReferenced(obj: u64) -> bool {
    if !valid(obj) {
        return false;
    }
    swift_isUniquelyReferenced_nonNull(obj)
}
/// Unknown object (Swift or ObjC): ObjC objects are never treated as unique.
pub extern "C" fn swift_isUniquelyReferenced_nonNull(obj: u64) -> bool {
    if obj & 0x8000_0000_0000_0001 != 0 {
        return false;
    }
    if super::interop::is_native_object(obj) {
        is_unique_native(obj)
    } else {
        false
    }
}
pub extern "C" fn swift_isUniquelyReferencedNonObjC(obj: u64) -> bool {
    valid(obj) && swift_isUniquelyReferencedNonObjC_nonNull(obj)
}
pub extern "C" fn swift_isUniquelyReferencedNonObjC_nonNull(obj: u64) -> bool {
    super::interop::is_native_object(obj) && is_unique_native(obj)
}
pub extern "C" fn swift_isUniquelyReferenced_nonNull_bridgeObject(b: u64) -> bool {
    if bridge_is_tagged(b) {
        return false;
    }
    let p = bridge_pointer(b);
    if bridge_is_objc(b) {
        return false;
    }
    is_unique_native(p)
}
pub extern "C" fn swift_isUniquelyReferencedNonObjC_nonNull_bridgeObject(b: u64) -> bool {
    swift_isUniquelyReferenced_nonNull_bridgeObject(b)
}
pub extern "C" fn swift_isUniquelyReferencedOrPinned_nonNull_native(obj: u64) -> bool {
    is_unique_native(obj)
}
pub extern "C" fn swift_isEscapingClosureAtFileLocation(obj: u64, file: u64, file_len: i32, line: i32, col: i32, verification: u32) -> bool {
    if !valid(obj) {
        return false;
    }
    let escaped = !is_unique_native(obj);
    if escaped {
        let f = String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(file as *const u8, file_len.max(0) as usize) }).into_owned();
        let what = if verification == 0 { "closure" } else { "block" };
        fatal(&format!("{what} argument was escaped in withoutActuallyEscaping block: file {f}, line {line}, column {col}"));
    }
    false
}

// ---------------------------------------------------------------- BridgeObject

pub const OBJC_TAG_BITS: u64 = 0x8000_0000_0000_0001;
pub const SPARE_BITS: u64 = 0x7f00_0000_0000_0006;
pub const IS_OBJC_BIT: u64 = 0x4000_0000_0000_0000;

#[inline]
pub fn bridge_is_tagged(b: u64) -> bool {
    b & OBJC_TAG_BITS != 0
}
#[inline]
pub fn bridge_pointer(b: u64) -> u64 {
    b & !SPARE_BITS
}
#[inline]
pub fn bridge_is_objc(b: u64) -> bool {
    b & IS_OBJC_BIT != 0
}

pub extern "C" fn swift_bridgeObjectRetain(b: u64) -> u64 {
    swift_bridgeObjectRetain_n(b, 1)
}
pub extern "C" fn swift_nonatomic_bridgeObjectRetain(b: u64) -> u64 {
    swift_bridgeObjectRetain_n(b, 1)
}
pub extern "C" fn swift_bridgeObjectRetain_n(b: u64, n: u32) -> u64 {
    if b == 0 || bridge_is_tagged(b) {
        return b;
    }
    let p = bridge_pointer(b);
    if bridge_is_objc(b) {
        for _ in 0..n {
            super::interop::objc_retain(p);
        }
    } else {
        swift_retain_n(p, n);
    }
    b
}
pub extern "C" fn swift_bridgeObjectRelease(b: u64) {
    swift_bridgeObjectRelease_n(b, 1)
}
pub extern "C" fn swift_nonatomic_bridgeObjectRelease(b: u64) {
    swift_bridgeObjectRelease_n(b, 1)
}
pub extern "C" fn swift_bridgeObjectRelease_n(b: u64, n: u32) {
    if b == 0 || bridge_is_tagged(b) {
        return;
    }
    let p = bridge_pointer(b);
    if bridge_is_objc(b) {
        for _ in 0..n {
            super::interop::objc_release(p);
        }
    } else {
        swift_release_n(p, n);
    }
}

// ---------------------------------------------------------------- unknown objects (Swift or ObjC)

#[inline]
fn unknown_skip(obj: u64) -> bool {
    obj == 0 || obj & OBJC_TAG_BITS != 0
}

pub extern "C" fn swift_unknownObjectRetain(obj: u64) -> u64 {
    swift_unknownObjectRetain_n(obj, 1)
}
pub extern "C" fn swift_nonatomic_unknownObjectRetain(obj: u64) -> u64 {
    swift_unknownObjectRetain_n(obj, 1)
}
pub extern "C" fn swift_unknownObjectRetain_n(obj: u64, n: u32) -> u64 {
    if unknown_skip(obj) {
        return obj;
    }
    if super::interop::is_native_object(obj) {
        swift_retain_n(obj, n);
    } else {
        for _ in 0..n {
            super::interop::objc_retain(obj);
        }
    }
    obj
}
pub extern "C" fn swift_unknownObjectRelease(obj: u64) {
    swift_unknownObjectRelease_n(obj, 1)
}
pub extern "C" fn swift_nonatomic_unknownObjectRelease(obj: u64) {
    swift_unknownObjectRelease_n(obj, 1)
}
pub extern "C" fn swift_unknownObjectRelease_n(obj: u64, n: u32) {
    if unknown_skip(obj) {
        return;
    }
    if super::interop::is_native_object(obj) {
        swift_release_n(obj, n);
    } else {
        for _ in 0..n {
            super::interop::objc_release(obj);
        }
    }
}

// Unknown-object weak references: native objects use side tables, ObjC objects the
// Objective-C weak registry (slot address registered, so not bitwise-takable).
pub extern "C" fn swift_unknownObjectWeakInit(slot: u64, obj: u64) -> u64 {
    if unknown_skip(obj) || super::interop::is_native_object(obj) {
        if obj & OBJC_TAG_BITS != 0 {
            wr64(slot, obj);
            return slot;
        }
        return swift_weakInit(slot, obj);
    }
    wr64(slot, 0);
    super::interop::objc_init_weak(slot, obj);
    slot
}
pub extern "C" fn swift_unknownObjectWeakAssign(slot: u64, obj: u64) -> u64 {
    swift_unknownObjectWeakDestroy(slot);
    swift_unknownObjectWeakInit(slot, obj)
}
pub extern "C" fn swift_unknownObjectWeakLoadStrong(slot: u64) -> u64 {
    let v = rd64(slot);
    if v == 0 {
        return 0;
    }
    if v & 3 == WEAK_NATIVE {
        return weak_load(v);
    }
    if v & OBJC_TAG_BITS != 0 {
        return v;
    }
    if super::interop::is_native_object(v) {
        return weak_load(v); // immortal native stored directly
    }
    super::interop::objc_load_weak_retained(slot)
}
pub extern "C" fn swift_unknownObjectWeakTakeStrong(slot: u64) -> u64 {
    let r = swift_unknownObjectWeakLoadStrong(slot);
    swift_unknownObjectWeakDestroy(slot);
    r
}
pub extern "C" fn swift_unknownObjectWeakDestroy(slot: u64) {
    let v = rd64(slot);
    if v == 0 {
        return;
    }
    if v & 3 == WEAK_NATIVE || v & OBJC_TAG_BITS != 0 || super::interop::is_native_object(v) {
        weak_drop(v);
        wr64(slot, 0);
    } else {
        super::interop::objc_destroy_weak(slot);
    }
}
pub extern "C" fn swift_unknownObjectWeakCopyInit(dst: u64, src: u64) -> u64 {
    let v = rd64(src);
    if v == 0 || v & 3 == WEAK_NATIVE || v & OBJC_TAG_BITS != 0 {
        return swift_weakCopyInit(dst, src);
    }
    if super::interop::is_native_object(v) {
        wr64(dst, v);
        return dst;
    }
    wr64(dst, 0);
    super::interop::objc_copy_weak(dst, src);
    dst
}
pub extern "C" fn swift_unknownObjectWeakTakeInit(dst: u64, src: u64) -> u64 {
    let v = rd64(src);
    if v == 0 || v & 3 == WEAK_NATIVE || v & OBJC_TAG_BITS != 0 || super::interop::is_native_object(v) {
        wr64(dst, v);
        wr64(src, 0);
        return dst;
    }
    wr64(dst, 0);
    super::interop::objc_move_weak(dst, src);
    dst
}
pub extern "C" fn swift_unknownObjectWeakCopyAssign(dst: u64, src: u64) -> u64 {
    if dst != src {
        swift_unknownObjectWeakDestroy(dst);
        swift_unknownObjectWeakCopyInit(dst, src);
    }
    dst
}
pub extern "C" fn swift_unknownObjectWeakTakeAssign(dst: u64, src: u64) -> u64 {
    if dst != src {
        swift_unknownObjectWeakDestroy(dst);
        swift_unknownObjectWeakTakeInit(dst, src);
    }
    dst
}

// Unknown-object unowned references: native = unowned count; ObjC = an ObjC weak
// reference in the slot (loading a cleared one traps like a dead unowned ref).
pub extern "C" fn swift_unknownObjectUnownedInit(slot: u64, obj: u64) -> u64 {
    if unknown_skip(obj) || super::interop::is_native_object(obj) {
        return swift_unownedInit(slot, obj);
    }
    wr64(slot, 0);
    super::interop::objc_init_weak(slot, obj);
    slot
}
pub extern "C" fn swift_unknownObjectUnownedAssign(slot: u64, obj: u64) -> u64 {
    swift_unknownObjectUnownedDestroy(slot);
    swift_unknownObjectUnownedInit(slot, obj)
}
fn unowned_slot_native(v: u64) -> bool {
    unknown_skip(v) || super::interop::is_native_object(v)
}
pub extern "C" fn swift_unknownObjectUnownedLoadStrong(slot: u64) -> u64 {
    let v = rd64(slot);
    if v == 0 {
        return 0;
    }
    if v & OBJC_TAG_BITS != 0 {
        return v;
    }
    if unowned_slot_native(v) {
        return swift_unownedRetainStrong(v);
    }
    let r = super::interop::objc_load_weak_retained(slot);
    if r == 0 {
        fatal("Attempted to read an unowned reference but object was already deallocated");
    }
    r
}
pub extern "C" fn swift_unknownObjectUnownedTakeStrong(slot: u64) -> u64 {
    let r = swift_unknownObjectUnownedLoadStrong(slot);
    swift_unknownObjectUnownedDestroy(slot);
    r
}
pub extern "C" fn swift_unknownObjectUnownedDestroy(slot: u64) {
    let v = rd64(slot);
    if v == 0 {
        return;
    }
    if unowned_slot_native(v) {
        swift_unownedRelease(v);
    } else {
        super::interop::objc_destroy_weak(slot);
    }
    wr64(slot, 0);
}
pub extern "C" fn swift_unknownObjectUnownedCopyInit(dst: u64, src: u64) -> u64 {
    let v = rd64(src);
    if unowned_slot_native(v) {
        return swift_unownedCopyInit(dst, src);
    }
    wr64(dst, 0);
    super::interop::objc_copy_weak(dst, src);
    dst
}
pub extern "C" fn swift_unknownObjectUnownedTakeInit(dst: u64, src: u64) -> u64 {
    let v = rd64(src);
    if unowned_slot_native(v) {
        wr64(dst, v);
        return dst;
    }
    wr64(dst, 0);
    super::interop::objc_move_weak(dst, src);
    dst
}
pub extern "C" fn swift_unknownObjectUnownedCopyAssign(dst: u64, src: u64) -> u64 {
    if dst != src {
        swift_unknownObjectUnownedDestroy(dst);
        swift_unknownObjectUnownedCopyInit(dst, src);
    }
    dst
}
pub extern "C" fn swift_unknownObjectUnownedTakeAssign(dst: u64, src: u64) -> u64 {
    if dst != src {
        swift_unknownObjectUnownedDestroy(dst);
        swift_unknownObjectUnownedTakeInit(dst, src);
    }
    dst
}

// ---------------------------------------------------------------- boxes

/// Box for a captured variable: a heap object (kind HeapLocalVariable) whose
/// metadata records the value type; returns (box, pointer to the value).
#[repr(C)]
pub struct BoxPair {
    pub object: u64,
    pub buffer: u64,
}

pub extern "C" fn swift_allocBox(ty: u64) -> BoxPair {
    let bm = super::metadata::box_metadata_for(ty);
    let vwt = super::metadata::vwt_of(ty);
    let size = super::metadata::vwt_size(vwt);
    let align_mask = super::metadata::vwt_align_mask(vwt);
    let offset = (16 + align_mask) & !align_mask;
    let obj = swift_allocObject(bm, offset + size, align_mask.max(7));
    BoxPair { object: obj, buffer: obj + offset as u64 }
}

pub extern "C" fn swift_makeBoxUnique(buffer: u64, ty: u64, align_mask: usize) -> BoxPair {
    // `buffer` holds a box reference (existential/opaque storage).
    let boxed = rd64(buffer);
    let offset = ((16 + align_mask) & !align_mask) as u64;
    if is_unique_native(boxed) {
        return BoxPair { object: boxed, buffer: boxed + offset };
    }
    let fresh = swift_allocBox(ty);
    super::metadata::vwt_init_with_copy(ty, fresh.buffer, boxed + offset);
    swift_release(boxed);
    wr64(buffer, fresh.object);
    fresh
}

pub extern "C" fn swift_deallocBox(obj: u64) {
    // the value was already destroyed (or never initialized): free storage only
    let bm = rd64(obj);
    let _ = bm;
    swift_deallocObject(obj, 0, 0);
}

pub extern "C" fn swift_projectBox(obj: u64) -> u64 {
    if obj == 0 || obj == empty_box() {
        return obj;
    }
    let bm = rd64(obj);
    obj + super::metadata::box_offset(bm)
}

/// The shared empty box (`swift_allocEmptyBox`): immortal, zero-sized payload.
pub fn empty_box() -> u64 {
    use std::sync::OnceLock;
    static B: OnceLock<u64> = OnceLock::new();
    *B.get_or_init(|| {
        let p = abi::alloc_permanent(32, 16);
        wr64(p, super::metadata::box_metadata_for(super::metadata::empty_tuple()));
        wr64(p + 8, IMMORTAL);
        p
    })
}
pub extern "C" fn swift_allocEmptyBox() -> u64 {
    empty_box()
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strong_and_unowned_counts() {
        let md = super::super::metadata::test_class_metadata();
        let o = swift_allocObject(md, 32, 7);
        assert_eq!(swift_retainCount(o), 1);
        assert!(swift_isUniquelyReferenced_native(o));
        swift_retain(o);
        swift_retain_n(o, 3);
        assert_eq!(swift_retainCount(o), 5);
        assert!(!swift_isUniquelyReferenced_native(o));
        swift_release_n(o, 4);
        assert_eq!(swift_retainCount(o), 1);
        swift_unownedRetain(o);
        assert_eq!(swift_unownedRetainCount(o), 2);
        let s = swift_unownedRetainStrong(o);
        assert_eq!(s, o);
        assert_eq!(swift_retainCount(o), 2);
        swift_release(o);
        swift_unownedRelease(o);
        // weak reference through a side table
        let mut slot = 0u64;
        swift_weakInit(&mut slot as *mut u64 as u64, o);
        assert_eq!(slot & 3, WEAK_NATIVE);
        let l = swift_weakLoadStrong(&mut slot as *mut u64 as u64);
        assert_eq!(l, o);
        assert_eq!(swift_retainCount(o), 2);
        swift_release(l);
        // last release runs the destroyer, which deallocates; weak now loads nil
        super::super::metadata::TEST_DESTROYED.store(0, Ordering::SeqCst);
        swift_release(o);
        assert_eq!(super::super::metadata::TEST_DESTROYED.load(Ordering::SeqCst), o);
        assert_eq!(swift_weakLoadStrong(&mut slot as *mut u64 as u64), 0);
        swift_weakDestroy(&mut slot as *mut u64 as u64);
    }

    #[test]
    fn immortal_and_bridge() {
        let md = super::super::metadata::test_class_metadata();
        let mut storage = [0u64; 4];
        let o = storage.as_mut_ptr() as u64;
        swift_initStaticObject(md, o);
        swift_retain(o);
        swift_release(o);
        swift_release(o);
        assert_eq!(rd64(o + 8), IMMORTAL);
        // bridge objects with the immortal/tag bits are not touched
        assert_eq!(swift_bridgeObjectRetain(0xE000_0000_0000_0000), 0xE000_0000_0000_0000);
        let n = swift_allocObject(md, 16, 7);
        swift_bridgeObjectRetain(n | 0x1000_0000_0000_0000);
        assert_eq!(swift_retainCount(n), 2);
        swift_bridgeObjectRelease(n | 0x1000_0000_0000_0000);
        assert_eq!(swift_retainCount(n), 1);
    }

    #[test]
    fn dealloc_partial_objc_class_preserves_ivar_and_skips_cxx_destruct() {
        use std::sync::atomic::AtomicUsize;
        static CXX_DESTRUCT_CALLS: AtomicUsize = AtomicUsize::new(0);
        static SAW_CORRUPT_IVAR: AtomicUsize = AtomicUsize::new(0);

        extern "C" fn cxx_destruct(this: u64, _cmd: u64) {
            CXX_DESTRUCT_CALLS.fetch_add(1, Ordering::SeqCst);
            if rd64(this + 8) != 0 {
                SAW_CORRUPT_IVAR.fetch_add(1, Ordering::SeqCst);
            }
        }

        let ns = crate::frameworks::objc::nsobject();
        let cls = crate::frameworks::objc::define_class("ObuntuSwiftTestPartialObjC", ns, 8);
        crate::frameworks::objc::replace_method(
            cls,
            ".cxx_destruct",
            cxx_destruct as *const () as u64,
            "v@:",
            false,
        );
        let obj = unsafe { crate::frameworks::objc::msg_send(cls, "alloc", &[]) };
        assert_ne!(obj, 0);
        assert_eq!(rd64(obj + 8), 0);
        CXX_DESTRUCT_CALLS.store(0, Ordering::SeqCst);
        SAW_CORRUPT_IVAR.store(0, Ordering::SeqCst);

        // Failing init calls swift_deallocPartialClassInstance(obj, cls, 16, 7).
        // Must NOT write DEINITING (1 << 32) into obj+8 and must NOT invoke cls's .cxx_destruct.
        swift_deallocPartialClassInstance(obj, cls, 16, 7);
        assert_eq!(CXX_DESTRUCT_CALLS.load(Ordering::SeqCst), 0);
        assert_eq!(SAW_CORRUPT_IVAR.load(Ordering::SeqCst), 0);

        // Pure Swift class partial dealloc still frees cleanly.
        let md = super::super::metadata::test_class_metadata();
        let s = swift_allocObject(md, 32, 7);
        swift_deallocPartialClassInstance(s, md, 32, 7);
    }
}
