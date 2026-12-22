//! Objective-C 2 runtime for x86_64 Mac code.
//!
//! Mac machine code calls this the way it calls Apple's `libobjc.A.dylib`.
//! Classes loaded from an image use the documented 64-bit ABI (`class_ro_t`,
//! relative method lists, non-fragile ivar offsets). `NSObject` itself is
//! implemented here, because that is where it lives on macOS.
//!
//! A later Foundation layer defines further classes with [`define_class`],
//! [`add_method`] and [`msg_send`], and claims tagged-pointer slots with
//! [`set_tagged_pointer_class`].

#![allow(non_snake_case)]

mod abi;
mod eh;
mod image;
mod mem;
mod msg;

use abi::fn_addr;
use std::cell::Cell;
use std::collections::HashMap;
use std::ffi::{CStr, c_char, c_int};
use std::sync::{Mutex, MutexGuard, OnceLock};

/// `class_ro_t` / class `bits` pointer mask on x86_64. Low bits hold flags.
const FAST_DATA_MASK: u64 = 0x0000_7fff_ffff_fff8;
const RO_META: u32 = 1;

#[repr(C)]
struct CacheBucket {
    sel: u64,
    imp: u64,
}
/// Empty cache block with an immutable `mask = 0` header at offset `-8` before `bucket`,
/// matching `alloc_buckets()` so `objc_msgSend` reads `(buckets, mask)` atomically from
/// a single `r10 = cls->buckets` load with zero grow/flush race.
#[repr(C, align(16))]
struct EmptyCacheBlock {
    _pad: u64,
    mask: u64,
    bucket: CacheBucket,
}
static EMPTY_CACHE: EmptyCacheBlock = EmptyCacheBlock {
    _pad: 0,
    mask: 0,
    bucket: CacheBucket { sel: 0, imp: 0 },
};

extern "C" {
    fn calloc(n: usize, s: usize) -> *mut u8;
    fn malloc(n: usize) -> *mut u8;
    fn free(p: *mut u8);
}

/// One Mach-O section, already slid by the loader.
pub struct Section {
    pub seg: String,
    pub sect: String,
    pub addr: u64,
    pub size: u64,
}

#[repr(C)]
pub struct Method {
    pub name: u64,
    pub types: u64,
    pub imp: u64,
}

#[repr(C)]
struct MethodDescription {
    name: u64,
    types: u64,
}

pub struct Ivar {
    pub abi: u64,
    pub offset: u32,
    pub name: u64,
    pub typ: u64,
    pub align: u32,
    pub size: u32,
}

pub struct ClassData {
    pub name: String,
    pub name_ptr: u64,
    pub is_meta: bool,
    pub meta: u64,
    pub twin: u64,
    pub superclass: u64,
    pub instance_start: u32,
    pub instance_size: u32,
    pub ro: u64,
    pub methods: Vec<Box<Method>>,
    pub ivars: Vec<Ivar>,
    pub protocols: Vec<u64>,
    pub properties: Vec<(u64, u64)>,
    pub has_default_rr: bool,
    pub published: bool,
    /// Created to satisfy a class symbol bind; [`define_class`] may still set
    /// the real superclass and instance size.
    pub shell: bool,
    pub load_imp: u64,
    pub load_called: bool,
    pub initializing: u64,
    pub initialized: bool,
    /// `class_ro_t->swiftMetadataInitializer` (ro+72, present when RO_HAS_SWIFT_INITIALIZER);
    /// cleared once run. Computes Swift ivar offsets + instance size at first use.
    pub swift_init: u64,
}

impl ClassData {
    pub fn blank(name: String, is_meta: bool) -> Self {
        let name_ptr = leak_str(&name);
        Self {
            name,
            name_ptr,
            is_meta,
            meta: 0,
            twin: 0,
            superclass: 0,
            instance_start: 0,
            instance_size: 8,
            ro: 0,
            methods: Vec::new(),
            ivars: Vec::new(),
            protocols: Vec::new(),
            properties: Vec::new(),
            has_default_rr: true,
            published: false,
            shell: false,
            load_imp: 0,
            load_called: false,
            initializing: 0,
            initialized: false,
            swift_init: 0,
        }
    }
}

pub struct ImageRec {
    pub path: String,
    pub class_loads: Vec<u64>,
    pub cat_loads: Vec<(u64, u64)>,
    pub done: bool,
}

struct Runtime {
    sels: HashMap<String, u64>,
    sel_ptrs: std::collections::HashSet<u64>,
    classes: HashMap<String, u64>,
    data: HashMap<u64, ClassData>,
    protocols: HashMap<String, u64>,
    protocol_methods: HashMap<u64, Vec<Box<Method>>>,
    protocol_protocols: HashMap<u64, Vec<u64>>,
    protocol_properties: HashMap<u64, Vec<(u64, u64)>>,
    images: Vec<ImageRec>,
    tags: [u64; 8],
    nsobject: u64,
    nsobject_meta: u64,
    empty: u64,
    malloc_block: u64,
    global_block: u64,
    stack_block: u64,
    sel_load: u64,
    sel_initialize: u64,
    sel_dealloc: u64,
    sel_forward: u64,
    sel_resolve_inst: u64,
    sel_resolve_class: u64,
    rr: Vec<u64>,
    next_thread: std::sync::atomic::AtomicU64,
}

fn leak_str(s: &str) -> u64 {
    let mut v = s.as_bytes().to_vec();
    v.push(0);
    let p = v.as_mut_ptr() as u64;
    std::mem::forget(v);
    p
}

fn align8(n: usize) -> usize {
    (n + 7) & !7
}

fn c_string(p: *const c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(p).to_string_lossy().into_owned() }
}

impl Runtime {
    fn boot() -> Self {
        let mut rt = Self {
            sels: HashMap::new(),
            sel_ptrs: std::collections::HashSet::new(),
            classes: HashMap::new(),
            data: HashMap::new(),
            protocols: HashMap::new(),
            protocol_methods: HashMap::new(),
            protocol_protocols: HashMap::new(),
            protocol_properties: HashMap::new(),
            images: Vec::new(),
            tags: [0; 8],
            nsobject: 0,
            nsobject_meta: 0,
            empty: &EMPTY_CACHE.bucket as *const CacheBucket as u64,
            malloc_block: 0,
            global_block: 0,
            stack_block: 0,
            sel_load: 0,
            sel_initialize: 0,
            sel_dealloc: 0,
            sel_forward: 0,
            sel_resolve_inst: 0,
            sel_resolve_class: 0,
            rr: Vec::new(),
            next_thread: std::sync::atomic::AtomicU64::new(1),
        };
        rt.sel_load = rt.intern_new("load");
        rt.sel_initialize = rt.intern_new("initialize");
        rt.sel_dealloc = rt.intern_new("dealloc");
        rt.sel_forward = rt.intern_new("forwardingTargetForSelector:");
        rt.sel_resolve_inst = rt.intern_new("resolveInstanceMethod:");
        rt.sel_resolve_class = rt.intern_new("resolveClassMethod:");
        let rr_names = ["retain", "release", "autorelease", "_tryRetain", "_isDeallocating"];
        let mut rr = Vec::new();
        for n in rr_names {
            rr.push(rt.intern_new(n));
        }
        rt.rr = rr;
        let ns = rt.create_pair("NSObject", 0, 0, false);
        rt.install_nsobject(ns);
        if let Some(d) = rt.data.get_mut(&ns) {
            d.initialized = true;
        }
        rt.global_block = rt.create_pair("__NSGlobalBlock__", ns, 0, false);
        rt.stack_block = rt.create_pair("__NSStackBlock__", ns, 0, false);
        rt.malloc_block = rt.create_pair("__NSMallocBlock__", ns, 0, false);
        for blk_cls in [rt.global_block, rt.stack_block, rt.malloc_block] {
            let s_copy = rt.intern_new("copy");
            let s_copyz = rt.intern_new("copyWithZone:");
            let s_ret = rt.intern_new("retain");
            let s_rel = rt.intern_new("release");
            let s_auto = rt.intern_new("autorelease");
            if let Some(d) = rt.data.get_mut(&blk_cls) {
                d.methods.push(Box::new(Method { name: s_copy, types: leak_str("@@:"), imp: blk_copy as usize as u64 }));
                d.methods.push(Box::new(Method { name: s_copyz, types: leak_str("@@:^v"), imp: blk_copy_zone as usize as u64 }));
                d.methods.push(Box::new(Method { name: s_ret, types: leak_str("@@:"), imp: blk_retain as usize as u64 }));
                d.methods.push(Box::new(Method { name: s_rel, types: leak_str("v@:"), imp: blk_release as usize as u64 }));
                d.methods.push(Box::new(Method { name: s_auto, types: leak_str("@@:"), imp: blk_autorelease as usize as u64 }));
                d.has_default_rr = false;
            }
        }
        let generic = rt.create_pair("__NSTaggedPointer", ns, 0, false);
        let str_ = rt.create_pair("NSTaggedString", ns, 0, false);
        let num = rt.create_pair("NSTaggedNumber", ns, 0, false);
        let date = rt.create_pair("NSTaggedDate", ns, 0, false);
        // x86_64 tag index is bits 1..3. 2 = NSString, 3 = NSNumber, 6 = NSDate.
        rt.tags = [generic, generic, str_, num, generic, generic, date, generic];
        rt
    }

    fn intern_new(&mut self, name: &str) -> u64 {
        if let Some(&p) = self.sels.get(name) {
            return p;
        }
        let p = leak_str(name);
        self.sels.insert(name.to_string(), p);
        self.sel_ptrs.insert(p);
        p
    }

    pub fn intern_existing(&mut self, name: &str, ptr: u64) -> u64 {
        if let Some(&p) = self.sels.get(name) {
            return p;
        }
        self.sels.insert(name.to_string(), ptr);
        self.sel_ptrs.insert(ptr);
        ptr
    }

    pub fn is_known_sel(&self, ptr: u64) -> bool {
        self.sel_ptrs.contains(&ptr)
    }

    pub fn is_rr_selector(&self, sel: u64) -> bool {
        self.rr.contains(&sel)
    }

    fn alloc_class_obj(&self) -> u64 {
        unsafe { calloc(1, 40) as u64 }
    }

    pub fn install_empty_cache(&self, cls: u64) {
        abi::write_u32(cls + 24, 0);
        std::sync::atomic::fence(std::sync::atomic::Ordering::Release);
        abi::write_u64(cls + 16, self.empty);
        abi::write_u32(cls + 28, 0);
    }

    pub fn flush_cache(&self, cls: u64) {
        self.install_empty_cache(cls);
    }

    fn flush_all(&self) {
        for &cls in self.data.keys() {
            self.flush_cache(cls);
        }
    }

    fn alloc_buckets(&self, n: usize) -> u64 {
        let mut v = vec![0u64; n * 2 + 2];
        // Immutable mask header at byte offset -8 before &v[2] (16-byte aligned).
        v[1] = (n - 1) as u64;
        let p = unsafe { v.as_ptr().add(2) } as u64;
        std::mem::forget(v);
        p
    }

    fn prepare_cache(&self, cls: u64) {
        let buckets = abi::read_u64(cls + 16);
        let mask = abi::read_u32(cls + 24);
        if buckets == 0 || buckets == self.empty || mask == 0 {
            let p = self.alloc_buckets(16);
            abi::write_u64(cls + 16, p);
            std::sync::atomic::fence(std::sync::atomic::Ordering::Release);
            abi::write_u32(cls + 24, 15);
            abi::write_u32(cls + 28, 0);
        }
    }

    fn grow_cache(&self, cls: u64) {
        let old_b = abi::read_u64(cls + 16);
        let old_m = abi::read_u32(cls + 24) as usize;
        let n = (old_m + 1).max(16) * 2;
        let p = self.alloc_buckets(n);
        let mask = (n - 1) as u64;
        let mut occ = 0u32;
        if old_b != 0 && old_b != self.empty && old_m > 0 {
            for i in 0..=old_m {
                let b = old_b + i as u64 * 16;
                let sel = abi::read_u64(b);
                let imp = abi::read_u64(b + 8);
                if sel != 0 && imp != 0 {
                    let mut idx = (sel >> 4) & mask;
                    for _ in 0..=mask {
                        let nb = p + idx * 16;
                        if abi::read_u64(nb) == 0 {
                            abi::publish_bucket(nb, sel, imp);
                            occ += 1;
                            break;
                        }
                        idx = idx.wrapping_sub(1) & mask;
                    }
                }
            }
        }
        abi::write_u64(cls + 16, p);
        std::sync::atomic::fence(std::sync::atomic::Ordering::Release);
        abi::write_u32(cls + 24, mask as u32);
        abi::write_u32(cls + 28, occ);
    }

    /// Hash must match the assembly trampoline: `(selector >> 4) & mask`.
    /// Always keeps at least one empty sentinel slot (`sel == 0`) so `.Lprobe` in
    /// `objc_msgSend` never spins forever on a cache miss.
    pub fn cache_fill(&self, cls: u64, sel: u64, imp: u64) {
        if cls == 0 || sel == 0 || imp == 0 {
            return;
        }
        self.prepare_cache(cls);
        let mut mask = abi::read_u32(cls + 24) as u64;
        let mut occ = abi::read_u32(cls + 28) as u64;
        if (occ + 1) * 4 >= (mask + 1) * 3 && mask < 16383 {
            self.grow_cache(cls);
            mask = abi::read_u32(cls + 24) as u64;
            occ = abi::read_u32(cls + 28) as u64;
        }
        let buckets = abi::read_u64(cls + 16);
        if buckets == 0 || mask == 0 {
            return;
        }
        let mut idx = (sel >> 4) & mask;
        for _ in 0..=mask {
            let b = buckets + idx * 16;
            let s = abi::read_u64(b);
            if s == sel {
                abi::publish_bucket(b, sel, imp);
                return;
            }
            if s == 0 {
                if occ + 1 >= mask + 1 {
                    return;
                }
                abi::publish_bucket(b, sel, imp);
                abi::write_u32(cls + 28, (occ + 1) as u32);
                return;
            }
            idx = idx.wrapping_sub(1) & mask;
        }
    }

    pub fn find_imp(&self, cls: u64, sel: u64) -> Option<u64> {
        let mut c = cls;
        for _ in 0..64 {
            if c == 0 {
                return None;
            }
            let Some(d) = self.data.get(&c) else { return None };
            if let Some(m) = d.methods.iter().rev().find(|m| m.name == sel) {
                return Some(m.imp);
            }
            c = d.superclass;
        }
        None
    }

    fn find_method(&self, cls: u64, sel: u64) -> Option<u64> {
        let mut c = cls;
        for _ in 0..64 {
            if c == 0 {
                return None;
            }
            let Some(d) = self.data.get(&c) else { return None };
            if let Some(m) = d.methods.iter().rev().find(|m| m.name == sel) {
                return Some(&**m as *const Method as u64);
            }
            c = d.superclass;
        }
        None
    }

    fn create_pair(&mut self, name: &str, superclass: u64, extra: usize, shell: bool) -> u64 {
        let is_root = self.nsobject == 0;
        let sup = if is_root {
            0
        } else if superclass == 0 {
            self.nsobject
        } else {
            superclass
        };
        let super_size = if is_root { 0 } else { self.data.get(&sup).map(|d| d.instance_size).unwrap_or(8) };
        let super_meta = if is_root { 0 } else { self.data.get(&sup).map(|d| d.meta).unwrap_or(0) };
        let cls = self.alloc_class_obj();
        let meta = self.alloc_class_obj();
        let root_meta = if is_root { meta } else { self.nsobject_meta };
        abi::write_u64(cls, meta);
        abi::write_u64(cls + 8, sup);
        self.install_empty_cache(cls);
        abi::write_u64(meta, root_meta);
        abi::write_u64(meta + 8, if is_root { cls } else { super_meta });
        self.install_empty_cache(meta);
        let size = if is_root { 8 } else { align8(super_size as usize + extra).max(super_size as usize) as u32 };
        let mut cd = ClassData::blank(name.to_string(), false);
        cd.meta = meta;
        cd.twin = meta;
        cd.superclass = sup;
        cd.instance_start = if is_root { 8 } else { super_size };
        cd.instance_size = size;
        cd.published = true;
        cd.shell = shell;
        self.data.insert(cls, cd);
        let mut md = ClassData::blank(name.to_string(), true);
        md.meta = root_meta;
        md.twin = cls;
        md.superclass = if is_root { cls } else { super_meta };
        md.instance_start = 40;
        md.instance_size = 40;
        md.published = true;
        md.initialized = true;
        self.data.insert(meta, md);
        self.classes.insert(name.to_string(), cls);
        if is_root {
            self.nsobject = cls;
            self.nsobject_meta = meta;
        }
        cls
    }

    fn retarget(&mut self, cls: u64, superclass: u64, extra: usize) {
        let sup = if superclass == 0 { self.nsobject } else { superclass };
        let super_size = self.data.get(&sup).map(|d| d.instance_size).unwrap_or(8);
        let super_meta = self.data.get(&sup).map(|d| d.meta).unwrap_or(0);
        let size = align8(super_size as usize + extra).max(super_size as usize) as u32;
        let meta = self.data.get(&cls).map(|d| d.meta).unwrap_or(0);
        if let Some(d) = self.data.get_mut(&cls) {
            d.superclass = sup;
            d.instance_start = super_size;
            d.instance_size = size;
            d.shell = false;
        }
        abi::write_u64(cls + 8, sup);
        if meta != 0 && super_meta != 0 {
            abi::write_u64(meta + 8, super_meta);
            if let Some(d) = self.data.get_mut(&meta) {
                d.superclass = super_meta;
            }
        }
        self.flush_cache(cls);
        if meta != 0 {
            self.flush_cache(meta);
        }
    }

    fn add_own(&mut self, cls: u64, sel: &str, imp: u64, types: &str) {
        let name = self.intern_new(sel);
        let types = leak_str(types);
        if let Some(d) = self.data.get_mut(&cls) {
            d.methods.push(Box::new(Method { name, types, imp }));
        }
    }

    fn install_nsobject(&mut self, cls: u64) {
        let meta = self.data.get(&cls).map(|d| d.meta).unwrap_or(0);
        let inst: &[(&str, u64, &str)] = &[
            ("init", fn_addr(ns_init as *const ()), "@@:"),
            ("initWithCoder:", fn_addr(ns_init_coder as *const ()), "@@:@"),
            ("encodeWithCoder:", fn_addr(ns_nop1 as *const ()), "v@:@"),
            ("awakeFromNib", fn_addr(ns_nop0 as *const ()), "v@:"),
            ("retain", fn_addr(ns_retain as *const ()), "@@:"),
            ("release", fn_addr(ns_release as *const ()), "v@:"),
            ("autorelease", fn_addr(ns_autorelease as *const ()), "@@:"),
            ("dealloc", fn_addr(ns_dealloc as *const ()), "v@:"),
            ("class", fn_addr(ns_class as *const ()), "#@:"),
            ("superclass", fn_addr(ns_superclass as *const ()), "#@:"),
            ("self", fn_addr(ns_self as *const ()), "@@:"),
            ("copy", fn_addr(ns_copy as *const ()), "@@:"),
            ("mutableCopy", fn_addr(ns_mutable_copy as *const ()), "@@:"),
            ("isEqual:", fn_addr(ns_is_equal as *const ()), "B@:@"),
            ("isEqualTo:", fn_addr(ns_is_equal_to as *const ()), "B@:@"),
            ("isNotEqualTo:", fn_addr(ns_is_not_equal_to as *const ()), "B@:@"),
            ("isLessThan:", fn_addr(ns_is_less_than as *const ()), "B@:@"),
            ("isLessThanOrEqualTo:", fn_addr(ns_is_less_or_eq as *const ()), "B@:@"),
            ("isGreaterThan:", fn_addr(ns_is_greater_than as *const ()), "B@:@"),
            ("isGreaterThanOrEqualTo:", fn_addr(ns_is_greater_or_eq as *const ()), "B@:@"),
            ("hash", fn_addr(ns_hash as *const ()), "Q@:"),
            ("respondsToSelector:", fn_addr(ns_responds as *const ()), "B@::"),
            ("isKindOfClass:", fn_addr(ns_is_kind as *const ()), "B@:#"),
            ("isMemberOfClass:", fn_addr(ns_is_member as *const ()), "B@:#"),
            ("conformsToProtocol:", fn_addr(ns_conforms as *const ()), "B@:@"),
            ("description", fn_addr(ns_description as *const ()), "@@:"),
            ("debugDescription", fn_addr(ns_description as *const ()), "@@:"),
            ("performSelector:", fn_addr(ns_perform as *const ()), "@@::"),
            ("performSelector:withObject:", fn_addr(ns_perform1 as *const ()), "@@::@"),
            ("performSelector:withObject:withObject:", fn_addr(ns_perform2 as *const ()), "@@::@@"),
            ("methodForSelector:", fn_addr(ns_method_for_sel as *const ()), "^?@::"),
            ("zone", fn_addr(ns_zero as *const ()), "^@:"),
            ("retainCount", fn_addr(ns_retain_count as *const ()), "Q@:"),
            ("forwardingTargetForSelector:", fn_addr(ns_zero as *const ()), "@@::"),
            ("doesNotRecognizeSelector:", fn_addr(ns_dnr as *const ()), "v@::"),
            ("methodSignatureForSelector:", fn_addr(ns_zero as *const ()), "@@::"),
            ("isProxy", fn_addr(ns_zero as *const ()), "B@:"),
        ];
        for (n, imp, ty) in inst {
            self.add_own(cls, n, *imp, ty);
        }
        let class_m: &[(&str, u64, &str)] = &[
            ("alloc", fn_addr(ns_alloc as *const ()), "@@:"),
            ("allocWithZone:", fn_addr(ns_alloc_zone as *const ()), "@@:^@"),
            ("new", fn_addr(ns_new as *const ()), "@@:"),
            ("initialize", fn_addr(ns_void as *const ()), "v@:"),
            ("load", fn_addr(ns_void as *const ()), "v@:"),
            ("class", fn_addr(ns_self as *const ()), "#@:"),
            ("copyWithZone:", fn_addr(ns_self_1 as *const ()), "@@:^v"),
            ("mutableCopyWithZone:", fn_addr(ns_self_1 as *const ()), "@@:^v"),
            ("superclass", fn_addr(ns_class_super as *const ()), "#@:"),
            ("isSubclassOfClass:", fn_addr(ns_is_subclass as *const ()), "B@:#"),
            ("isKindOfClass:", fn_addr(ns_class_kind as *const ()), "B@:#"),
            ("isMemberOfClass:", fn_addr(ns_class_member as *const ()), "B@:#"),
            ("instancesRespondToSelector:", fn_addr(ns_instances_respond as *const ()), "B@::"),
            ("instanceMethodForSelector:", fn_addr(ns_inst_method_for_sel as *const ()), "^?@::"),
            ("conformsToProtocol:", fn_addr(ns_conforms as *const ()), "B@:@"),
            ("resolveInstanceMethod:", fn_addr(ns_no as *const ()), "B@::"),
            ("resolveClassMethod:", fn_addr(ns_no as *const ()), "B@::"),
        ];
        for (n, imp, ty) in class_m {
            self.add_own(meta, n, *imp, ty);
        }
    }

    fn thread_token(&self) -> u64 {
        THREAD.with(|c| {
            if c.get() == 0 {
                c.set(self.next_thread.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
            }
            c.get()
        })
    }
}

thread_local! {
    static THREAD: Cell<u64> = const { Cell::new(0) };
    static RESOLVING: Cell<bool> = const { Cell::new(false) };
}

fn runtime() -> &'static Mutex<Runtime> {
    static RT: OnceLock<Mutex<Runtime>> = OnceLock::new();
    RT.get_or_init(|| Mutex::new(Runtime::boot()))
}
fn rt() -> MutexGuard<'static, Runtime> {
    runtime().lock().unwrap()
}

fn superclass_of(cls: u64) -> u64 {
    rt().data.get(&cls).map(|d| d.superclass).unwrap_or(0)
}
fn is_meta(cls: u64) -> bool {
    rt().data.get(&cls).map(|d| d.is_meta).unwrap_or(false)
}
fn metaclass_of(cls: u64) -> u64 {
    rt().data.get(&cls).map(|d| d.meta).unwrap_or(0)
}

pub fn class_has_default_rr(cls: u64) -> bool {
    if cls == 0 {
        return true;
    }
    let g = rt();
    let mut c = cls;
    for _ in 0..64 {
        let Some(d) = g.data.get(&c) else { break };
        if !d.has_default_rr {
            return false;
        }
        c = d.superclass;
        if c == 0 {
            break;
        }
    }
    true
}

pub fn object_get_class(obj: u64) -> u64 {
    if obj == 0 {
        return 0;
    }
    if obj & 1 == 1 {
        return tagged_class(obj);
    }
    abi::read_u64(obj)
}

extern "C" fn c_object_get_class(obj: u64) -> u64 {
    object_get_class(obj)
}

fn tagged_class(obj: u64) -> u64 {
    let tag = ((obj >> 1) & 7) as usize;
    rt().tags[tag]
}

fn class_known(cls: u64) -> bool {
    rt().data.contains_key(&cls)
}

pub fn class_name_of_object(obj: u64) -> String {
    if obj == 0 {
        return "nil".into();
    }
    let g = rt();
    if obj & 1 == 1 {
        let tag = ((obj >> 1) & 7) as usize;
        let cls = g.tags[tag];
        return g.data.get(&cls).map(|d| d.name.clone()).unwrap_or_else(|| "tagged".into());
    }
    if let Some(d) = g.data.get(&obj) {
        return d.name.clone();
    }
    let isa = abi::read_u64(obj);
    g.data.get(&isa).map(|d| d.name.clone()).unwrap_or_else(|| "unknown".into())
}

pub fn unrecognized_text(obj: u64, sel: u64) -> String {
    let sel_name = if sel == 0 { "(null)".into() } else { abi::cstr_unchecked(sel) };
    let g = rt();
    let (kind, name) = if obj & 1 == 1 {
        let tag = ((obj >> 1) & 7) as usize;
        let cls = g.tags[tag];
        ("instance", g.data.get(&cls).map(|d| d.name.clone()).unwrap_or_else(|| "tagged".into()))
    } else if let Some(d) = g.data.get(&obj) {
        (if d.is_meta { "metaclass" } else { "class" }, d.name.clone())
    } else {
        let isa = if obj == 0 { 0 } else { abi::read_u64(obj) };
        ("instance", g.data.get(&isa).map(|d| d.name.clone()).unwrap_or_else(|| "unknown".into()))
    };
    if kind == "instance" && (name == "NSString" || name == "NSMutableString" || name == "__NSCFString") {
        if let Some(s) = crate::frameworks::corefoundation::cf::bridge::str_text(obj as *const std::ffi::c_void) {
            return format!("unrecognized selector sent to {kind} {name} (\"{s}\"): {sel_name}");
        }
    }
    format!("unrecognized selector sent to {kind} {name}: {sel_name}")
}

pub fn malloc_block_isa() -> u64 {
    rt().malloc_block
}

pub fn call_copy(obj: u64) -> Option<u64> {
    if obj == 0 {
        return None;
    }
    let sel = selector("copy");
    let cls = object_get_class(obj);
    let imp = rt().find_imp(cls, sel)?;
    Some(unsafe { call(imp, obj, sel, &[]) })
}

pub fn invoke_dealloc(obj: u64) {
    let sel = {
        let g = rt();
        g.sel_dealloc
    };
    let cls = object_get_class(obj);
    let imp = rt().find_imp(cls, sel).unwrap_or(fn_addr(ns_dealloc as *const ()));
    let imp = crate::rosetta::bridge::ensure_host_callable(imp);
    let f: extern "C" fn(u64, u64) = unsafe { std::mem::transmute(imp) };
    f(obj, sel);
}

/// objc4 `realizeClassMaybeSwift`: run `ro->swiftMetadataInitializer(cls, NULL)` once, before the
/// first allocation / message. For Swift `@objc` classes with non-fixed layout this runs the
/// metadata completion that fills the ivar-offset variables and the real instance size.
fn ensure_swift_initialized(cls: u64) {
    if cls == 0 {
        return;
    }
    let imp = {
        let mut g = rt();
        match g.data.get_mut(&cls) {
            Some(d) if !d.is_meta && d.swift_init != 0 => std::mem::take(&mut d.swift_init),
            _ => return,
        }
    };
    let host = crate::rosetta::bridge::ensure_host_callable(imp);
    let f: extern "C" fn(u64, u64) -> u64 = unsafe { std::mem::transmute(host) };
    let _ = f(cls, 0);
}

fn ensure_initialized(cls: u64) {
    if cls == 0 || !class_known(cls) {
        return;
    }
    ensure_swift_initialized(cls);
    let target = {
        let g = rt();
        match g.data.get(&cls) {
            Some(d) if d.is_meta => d.twin,
            Some(_) => cls,
            None => return,
        }
    };
    if target == 0 {
        return;
    }
    let sup = superclass_of(target);
    if sup != 0 {
        ensure_initialized(sup);
    }
    let tid = rt().thread_token();
    let imp = {
        let mut g = rt();
        let (initialized, initializing, meta) = match g.data.get(&target) {
            Some(d) => (d.initialized, d.initializing, d.meta),
            None => return,
        };
        if initialized {
            return;
        }
        if initializing == tid {
            return;
        }
        if initializing != 0 {
            drop(g);
            loop {
                let done = rt().data.get(&target).map(|d| d.initialized).unwrap_or(true);
                if done {
                    return;
                }
                std::thread::yield_now();
            }
        }
        if let Some(d) = g.data.get_mut(&target) {
            d.initializing = tid;
        }
        g.find_imp(meta, g.sel_initialize)
    };
    if let Some(imp) = imp {
        let sel = rt().sel_initialize;
        let imp = crate::rosetta::bridge::ensure_host_callable(imp);
        let f: extern "C" fn(u64, u64) = unsafe { std::mem::transmute(imp) };
        f(target, sel);
    }
    if let Some(d) = rt().data.get_mut(&target) {
        d.initialized = true;
        d.initializing = 0;
    }
}

fn try_resolve(cls: u64, sel: u64) -> bool {
    if RESOLVING.with(|c| c.get()) {
        return false;
    }
    let (class, rsel, imp) = {
        let g = rt();
        let Some(d) = g.data.get(&cls) else { return false };
        let class = if d.is_meta { d.twin } else { cls };
        if class == 0 {
            return false;
        }
        let meta = g.data.get(&class).map(|c| c.meta).unwrap_or(0);
        let rsel = if d.is_meta { g.sel_resolve_class } else { g.sel_resolve_inst };
        let imp = g.find_imp(meta, rsel).unwrap_or(0);
        (class, rsel, imp)
    };
    let stock = fn_addr(ns_no as *const ());
    if imp == 0 || imp == stock {
        return false;
    }
    RESOLVING.with(|c| c.set(true));
    let imp = crate::rosetta::bridge::ensure_host_callable(imp);
    let f: extern "C" fn(u64, u64, u64) -> u64 = unsafe { std::mem::transmute(imp) };
    let r = f(class, rsel, sel);
    RESOLVING.with(|c| c.set(false));
    r != 0
}

fn lookup_imp(cls: u64, sel: u64) -> u64 {
    if cls == 0 || !class_known(cls) {
        return fn_addr(objc_msgForward as *const ());
    }
    let init_sel = rt().sel_initialize;
    if sel == init_sel {
        ensure_initialized(cls);
        return fn_addr(ns_void as *const ());
    }
    ensure_initialized(cls);
    if let Some(imp) = {
        let g = rt();
        let imp = g.find_imp(cls, sel).map(crate::rosetta::bridge::ensure_host_callable);
        if let Some(imp) = imp {
            g.cache_fill(cls, sel, imp);
        }
        imp
    } {
        return imp;
    }
    if try_resolve(cls, sel) {
        if let Some(imp) = {
            let g = rt();
            let imp = g.find_imp(cls, sel).map(crate::rosetta::bridge::ensure_host_callable);
            if let Some(imp) = imp {
                g.cache_fill(cls, sel, imp);
            }
            imp
        } {
            return imp;
        }
    }
    let fwd = fn_addr(objc_msgForward as *const ());
    rt().cache_fill(cls, sel, fwd);
    fwd
}

#[no_mangle]
pub unsafe extern "C" fn obuntu_objc_lookup(cls: u64, sel: u64) -> u64 {
    lookup_imp(cls, sel)
}

/// Look up an IMP and its ObjC type encoding string (used by Rosetta's arm64 objc_msgSend bridge).
pub fn lookup_imp_and_types(cls: u64, sel: u64) -> (u64, Option<String>) {
    let imp = lookup_imp(cls, sel);
    let types = {
        let g = rt();
        let mut c = cls;
        let mut found = None;
        for _ in 0..64 {
            if c == 0 {
                break;
            }
            let Some(d) = g.data.get(&c) else { break };
            if let Some(m) = d.methods.iter().rev().find(|m| m.name == sel) {
                if m.types != 0 {
                    found = Some(abi::cstr_unchecked(m.types));
                }
                break;
            }
            c = d.superclass;
        }
        found
    };
    (imp, types)
}

#[no_mangle]
pub unsafe extern "C" fn obuntu_objc_tagged_class(obj: u64) -> u64 {
    if obj & 1 == 0 {
        return 0;
    }
    tagged_class(obj)
}

unsafe fn call(imp: u64, recv: u64, sel: u64, args: &[u64]) -> u64 {
    match args.len() {
        0 => std::mem::transmute::<u64, extern "C" fn(u64, u64) -> u64>(imp)(recv, sel),
        1 => std::mem::transmute::<u64, extern "C" fn(u64, u64, u64) -> u64>(imp)(recv, sel, args[0]),
        2 => std::mem::transmute::<u64, extern "C" fn(u64, u64, u64, u64) -> u64>(imp)(recv, sel, args[0], args[1]),
        3 => std::mem::transmute::<u64, extern "C" fn(u64, u64, u64, u64, u64) -> u64>(imp)(recv, sel, args[0], args[1], args[2]),
        4 => std::mem::transmute::<u64, extern "C" fn(u64, u64, u64, u64, u64, u64) -> u64>(imp)(recv, sel, args[0], args[1], args[2], args[3]),
        5 => std::mem::transmute::<u64, extern "C" fn(u64, u64, u64, u64, u64, u64, u64) -> u64>(imp)(
            recv, sel, args[0], args[1], args[2], args[3], args[4],
        ),
        6 => std::mem::transmute::<u64, extern "C" fn(u64, u64, u64, u64, u64, u64, u64, u64) -> u64>(imp)(
            recv, sel, args[0], args[1], args[2], args[3], args[4], args[5],
        ),
        7 => std::mem::transmute::<u64, extern "C" fn(u64, u64, u64, u64, u64, u64, u64, u64, u64) -> u64>(imp)(
            recv, sel, args[0], args[1], args[2], args[3], args[4], args[5], args[6],
        ),
        8 => std::mem::transmute::<u64, extern "C" fn(u64, u64, u64, u64, u64, u64, u64, u64, u64, u64) -> u64>(imp)(
            recv, sel, args[0], args[1], args[2], args[3], args[4], args[5], args[6], args[7],
        ),
        _ => {
            let a = |i: usize| args.get(i).copied().unwrap_or(0);
            std::mem::transmute::<
                u64,
                extern "C" fn(u64, u64, u64, u64, u64, u64, u64, u64, u64, u64, u64, u64) -> u64,
            >(imp)(
                recv, sel, a(0), a(1), a(2), a(3), a(4), a(5), a(6), a(7), a(8), a(9),
            )
        }
    }
}

fn collect_direct_method_chain(cls: u64, sel: u64, super_first: bool) -> Vec<u64> {
    let g = rt();
    let mut chain = Vec::new();
    let mut c = cls;
    for _ in 0..64 {
        if c == 0 {
            break;
        }
        let Some(d) = g.data.get(&c) else { break };
        if let Some(m) = d.methods.iter().rev().find(|m| m.name == sel) {
            if m.imp != 0 {
                chain.push(m.imp);
            }
        }
        c = d.superclass;
    }
    if super_first {
        chain.reverse();
    }
    chain
}

pub(super) fn run_cxx_construct(obj: u64, cls: u64) -> u64 {
    if obj == 0 || cls == 0 {
        return obj;
    }
    let sel = selector(".cxx_construct");
    let imps = collect_direct_method_chain(cls, sel, true);
    for imp in imps {
        let host = crate::rosetta::bridge::ensure_host_callable(imp);
        let f: unsafe extern "C" fn(u64, u64) -> u64 = unsafe { std::mem::transmute(host) };
        let r = unsafe { f(obj, sel) };
        if r == 0 {
            return 0;
        }
    }
    obj
}

pub(super) fn run_cxx_destruct(obj: u64) {
    if obj == 0 {
        return;
    }
    let cls = object_get_class(obj);
    if cls == 0 {
        return;
    }
    let sel = selector(".cxx_destruct");
    let imps = collect_direct_method_chain(cls, sel, false);
    for imp in imps {
        let host = crate::rosetta::bridge::ensure_host_callable(imp);
        let f: unsafe extern "C" fn(u64, u64) = unsafe { std::mem::transmute(host) };
        unsafe { f(obj, sel) };
    }
}

fn alloc_instance(cls: u64, extra: usize) -> u64 {
    if cls == 0 || !class_known(cls) {
        return 0;
    }
    ensure_swift_initialized(cls);
    let size = align8(rt().data.get(&cls).map(|d| d.instance_size as usize).unwrap_or(8) + extra).max(8);
    let p = unsafe { calloc(1, size) as u64 };
    if p == 0 {
        return 0;
    }
    abi::write_u64(p, cls);
    mem::note_alloc(p);
    run_cxx_construct(p, cls)
}

fn add_to_class(cls: u64, sel: u64, imp: u64, types: u64) -> bool {
    if cls == 0 || sel == 0 || imp == 0 {
        return false;
    }
    let mut g = rt();
    let Some(d) = g.data.get_mut(&cls) else { return false };
    if d.methods.iter().any(|m| m.name == sel) {
        return false;
    }
    d.methods.push(Box::new(Method { name: sel, types, imp }));
    if g.is_rr_selector(sel) {
        if let Some(d) = g.data.get_mut(&cls) {
            d.has_default_rr = false;
        }
    }
    g.flush_cache(cls);
    true
}

fn replace_on_class(cls: u64, sel: u64, imp: u64, types: u64) -> u64 {
    let mut g = rt();
    let old = g.find_imp(cls, sel).unwrap_or(0);
    if let Some(d) = g.data.get_mut(&cls) {
        if let Some(m) = d.methods.iter_mut().rev().find(|m| m.name == sel) {
            let prev = m.imp;
            m.imp = imp;
            if types != 0 {
                m.types = types;
            }
            g.flush_cache(cls);
            return prev;
        }
        d.methods.push(Box::new(Method { name: sel, types, imp }));
        if g.is_rr_selector(sel) {
            if let Some(d) = g.data.get_mut(&cls) {
                d.has_default_rr = false;
            }
        }
    }
    g.flush_cache(cls);
    let _ = old;
    0
}

fn conforms(cls: u64, proto: u64) -> bool {
    if cls == 0 || proto == 0 {
        return false;
    }
    let g = rt();
    let mut c = cls;
    for _ in 0..64 {
        if c == 0 {
            return false;
        }
        let Some(d) = g.data.get(&c) else { return false };
        if d.protocols.contains(&proto) {
            return true;
        }
        c = d.superclass;
    }
    false
}

fn responds(cls: u64, sel: u64) -> bool {
    rt().find_imp(cls, sel).is_some()
}

// ---------------------------------------------------------------- NSObject

extern "C" fn ns_init(this: u64, _: u64) -> u64 {
    this
}
extern "C" fn ns_init_coder(this: u64, _: u64, _coder: u64) -> u64 {
    unsafe { msg_send(this, "init", &[]) }
}
extern "C" fn ns_nop0(_: u64, _: u64) {}
extern "C" fn ns_nop1(_: u64, _: u64, _: u64) {}
extern "C" fn ns_retain(this: u64, _: u64) -> u64 {
    mem::root_retain(this)
}
extern "C" fn ns_release(this: u64, _: u64) {
    mem::root_release(this);
}
extern "C" fn ns_autorelease(this: u64, _: u64) -> u64 {
    mem::root_autorelease(this)
}
extern "C" fn ns_dealloc(this: u64, _: u64) {
    mem::root_dealloc(this);
}
extern "C" fn ns_class(this: u64, _: u64) -> u64 {
    object_get_class(this)
}
extern "C" fn ns_superclass(this: u64, _: u64) -> u64 {
    superclass_of(object_get_class(this))
}
extern "C" fn ns_class_super(this: u64, _: u64) -> u64 {
    superclass_of(this)
}
extern "C" fn ns_self(this: u64, _: u64) -> u64 {
    this
}
extern "C" fn ns_self_1(this: u64, _: u64, _: u64) -> u64 {
    this
}
extern "C" fn ns_copy(this: u64, _: u64) -> u64 {
    unsafe { msg_send(this, "copyWithZone:", &[0]) }
}
extern "C" fn ns_mutable_copy(this: u64, _: u64) -> u64 {
    unsafe { msg_send(this, "mutableCopyWithZone:", &[0]) }
}
extern "C" fn ns_is_equal(this: u64, _: u64, other: u64) -> u64 {
    (this == other) as u64
}
extern "C" fn ns_is_equal_to(this: u64, _: u64, other: u64) -> u64 {
    unsafe { msg_send(this, "isEqual:", &[other]) }
}
extern "C" fn ns_is_not_equal_to(this: u64, _: u64, other: u64) -> u64 {
    (unsafe { msg_send(this, "isEqual:", &[other]) } == 0) as u64
}
extern "C" fn ns_is_less_than(this: u64, _: u64, other: u64) -> u64 {
    (unsafe { msg_send(this, "compare:", &[other]) as i64 } < 0) as u64
}
extern "C" fn ns_is_less_or_eq(this: u64, _: u64, other: u64) -> u64 {
    (unsafe { msg_send(this, "compare:", &[other]) as i64 } <= 0) as u64
}
extern "C" fn ns_is_greater_than(this: u64, _: u64, other: u64) -> u64 {
    (unsafe { msg_send(this, "compare:", &[other]) as i64 } > 0) as u64
}
extern "C" fn ns_is_greater_or_eq(this: u64, _: u64, other: u64) -> u64 {
    (unsafe { msg_send(this, "compare:", &[other]) as i64 } >= 0) as u64
}
extern "C" fn ns_hash(this: u64, _: u64) -> u64 {
    this
}
extern "C" fn ns_responds(this: u64, _: u64, sel: u64) -> u64 {
    responds(object_get_class(this), sel) as u64
}
extern "C" fn ns_instances_respond(cls: u64, _: u64, sel: u64) -> u64 {
    responds(cls, sel) as u64
}
extern "C" fn ns_is_kind(this: u64, _: u64, cls: u64) -> u64 {
    let mut c = object_get_class(this);
    for _ in 0..64 {
        if c == 0 {
            return 0;
        }
        if c == cls {
            return 1;
        }
        c = superclass_of(c);
    }
    0
}
extern "C" fn ns_class_kind(this: u64, _: u64, cls: u64) -> u64 {
    let mut c = this;
    for _ in 0..64 {
        if c == 0 {
            return 0;
        }
        if c == cls {
            return 1;
        }
        c = superclass_of(c);
    }
    0
}
extern "C" fn ns_is_member(this: u64, _: u64, cls: u64) -> u64 {
    (object_get_class(this) == cls) as u64
}
extern "C" fn ns_class_member(this: u64, _: u64, cls: u64) -> u64 {
    (this == cls) as u64
}
extern "C" fn ns_conforms(this: u64, _: u64, proto: u64) -> u64 {
    // Read the runtime one lock at a time: std Mutex is not re-entrant, and a guard
    // taken inside an `&&` chain lives until the whole condition is evaluated.
    let known = class_known(this);
    let this_is_meta = known && is_meta(this);
    let cls = if known && !this_is_meta && abi::read_u64(this) == metaclass_of(this) {
        this
    } else if known {
        // class object: isa is the metaclass
        if is_meta(object_get_class(this)) {
            this
        } else {
            object_get_class(this)
        }
    } else {
        object_get_class(this)
    };
    conforms(cls, proto) as u64
}
extern "C" fn ns_description(_: u64, _: u64) -> u64 {
    0
}
extern "C" fn ns_perform(this: u64, _: u64, sel: u64) -> u64 {
    unsafe { msg_send_sel(this, sel, &[]) }
}
extern "C" fn ns_perform1(this: u64, _: u64, sel: u64, a: u64) -> u64 {
    unsafe { msg_send_sel(this, sel, &[a]) }
}
extern "C" fn ns_perform2(this: u64, _: u64, sel: u64, a: u64, b: u64) -> u64 {
    unsafe { msg_send_sel(this, sel, &[a, b]) }
}
extern "C" fn ns_is_subclass(this: u64, _: u64, cls: u64) -> u64 {
    if this == 0 || cls == 0 {
        return 0;
    }
    let mut c = this;
    for _ in 0..64 {
        if c == 0 {
            return 0;
        }
        if c == cls {
            return 1;
        }
        c = superclass_of(c);
    }
    0
}
extern "C" fn ns_method_for_sel(this: u64, _: u64, sel: u64) -> u64 {
    find_method_imp(this, sel)
}
extern "C" fn ns_inst_method_for_sel(cls: u64, _: u64, sel: u64) -> u64 {
    rt().find_imp(cls, sel).unwrap_or(0)
}
extern "C" fn ns_zero(_: u64, _: u64) -> u64 {
    0
}
extern "C" fn ns_no(_: u64, _: u64, _: u64) -> u64 {
    0
}
extern "C" fn ns_void(_: u64, _: u64) {}
extern "C" fn ns_retain_count(this: u64, _: u64) -> u64 {
    mem::retain_count(this)
}
extern "C" fn ns_dnr(this: u64, _: u64, sel: u64) -> u64 {
    mem::raise_unrecognized(this, sel);
}
extern "C" fn ns_alloc(cls: u64, _: u64) -> u64 {
    alloc_instance(cls, 0)
}
extern "C" fn ns_alloc_zone(cls: u64, _: u64, _: u64) -> u64 {
    alloc_instance(cls, 0)
}
extern "C" fn ns_new(cls: u64, _sel: u64) -> u64 {
    let alloc = selector("alloc");
    let obj = unsafe { msg_send_sel(cls, alloc, &[]) };
    if obj == 0 {
        return 0;
    }
    let init = selector("init");
    unsafe { msg_send_sel(obj, init, &[]) }
}

extern "C" fn objc_msgForward(obj: u64, cmd: u64, a: u64, b: u64, c: u64, d: u64) -> u64 {
    let cls = object_get_class(obj);
    if std::env::var_os("OBUNTU_MAC_TRACE_FWD").is_some() {
        let isa = if obj > 4096 && obj & 1 == 0 { abi::read_u64(obj) } else { 0 };
        let w1 = if obj > 4096 && obj & 1 == 0 { abi::read_u64(obj + 8) } else { 0 };
        let w2 = if obj > 4096 && obj & 1 == 0 { abi::read_u64(obj + 16) } else { 0 };
        let w3 = if obj > 4096 && obj & 1 == 0 { abi::read_u64(obj + 24) } else { 0 };
        let lr = crate::rosetta::current_guest_lr();
        let lr_str = if lr != 0 { format!(" lr={}", crate::loader::describe_mac_only(lr)) } else { String::new() };
        let isa_desc = if isa > 4096 { crate::loader::describe_mac_only(isa) } else { String::new() };
        eprintln!(
            "obuntu-mac: [msgForward] obj={:#x} isa={:#x} ({}) w1={:#x} w2={:#x} w3={:#x} cls={:#x}{} {}",
            obj,
            isa,
            isa_desc,
            w1,
            w2,
            w3,
            cls,
            lr_str,
            unrecognized_text(obj, cmd)
        );
    }
    let ft = selector("forwardingTargetForSelector:");
    let ft_imp = { rt().find_imp(cls, ft) };
    if let Some(imp) = ft_imp {
        let imp = crate::rosetta::bridge::ensure_host_callable(imp);
        let f: extern "C" fn(u64, u64, u64) -> u64 = unsafe { std::mem::transmute(imp) };
        let t = f(obj, ft, cmd);
        if t != 0 && t != obj {
            return unsafe { msg_send_sel(t, cmd, &[a, b, c, d]) };
        }
    }
    let fi = selector("forwardInvocation:");
    let fi_imp = { rt().find_imp(cls, fi) };
    if let Some(imp) = fi_imp {
        let inv = crate::frameworks::foundation::make_forward_invocation(obj, cmd, &[a, b, c, d]);
        if inv != 0 {
            let imp = crate::rosetta::bridge::ensure_host_callable(imp);
            let f: extern "C" fn(u64, u64, u64) -> u64 = unsafe { std::mem::transmute(imp) };
            let _ = f(obj, fi, inv);
            return crate::frameworks::foundation::invocation_return(inv);
        }
    }
    mem::raise_unrecognized(obj, cmd)
}
extern "C" fn objc_msgForward_stret(_sret: u64, obj: u64, cmd: u64) -> u64 {
    mem::raise_unrecognized(obj, cmd)
}

static PROP_LOCK: Mutex<()> = Mutex::new(());

unsafe fn ivar_slot(obj: u64, offset: isize) -> *mut u64 {
    (obj as *mut u8).offset(offset) as *mut u64
}

extern "C" fn objc_get_property(obj: u64, _cmd: u64, offset: isize, atomic: u8) -> u64 {
    if obj == 0 {
        return 0;
    }
    let v = {
        let _g = (atomic != 0).then(|| PROP_LOCK.lock().unwrap_or_else(|e| e.into_inner()));
        let v = unsafe { *ivar_slot(obj, offset) };
        if atomic != 0 && v != 0 {
            mem::objc_retain(v)
        } else {
            v
        }
    };
    if atomic != 0 && v != 0 { mem::objc_autorelease(v) } else { v }
}

fn set_prop(obj: u64, offset: isize, newv: u64, atomic: bool, copy: bool) {
    if obj == 0 {
        return;
    }
    let next = if newv == 0 {
        0
    } else if copy {
        unsafe { msg_send(newv, "copy", &[]) }
    } else {
        mem::objc_retain(newv)
    };
    let old = {
        let _g = atomic.then(|| PROP_LOCK.lock().unwrap_or_else(|e| e.into_inner()));
        let slot = unsafe { ivar_slot(obj, offset) };
        let old = unsafe { *slot };
        unsafe { *slot = next };
        old
    };
    if old != 0 {
        mem::objc_release(old);
    }
}

extern "C" fn objc_set_property(obj: u64, _cmd: u64, offset: isize, newv: u64, atomic: u8, should_copy: i8) {
    set_prop(obj, offset, newv, atomic != 0, should_copy != 0);
}
extern "C" fn objc_set_property_atomic(obj: u64, _cmd: u64, newv: u64, offset: isize) {
    set_prop(obj, offset, newv, true, false);
}
extern "C" fn objc_set_property_nonatomic(obj: u64, _cmd: u64, newv: u64, offset: isize) {
    set_prop(obj, offset, newv, false, false);
}
extern "C" fn objc_set_property_atomic_copy(obj: u64, _cmd: u64, newv: u64, offset: isize) {
    set_prop(obj, offset, newv, true, true);
}
extern "C" fn objc_set_property_nonatomic_copy(obj: u64, _cmd: u64, newv: u64, offset: isize) {
    set_prop(obj, offset, newv, false, true);
}
extern "C" fn objc_copy_struct(dest: *mut u8, src: *const u8, size: isize, _atomic: u8, _strong: u8) {
    if dest.is_null() || src.is_null() || size <= 0 {
        return;
    }
    let n = size as usize;
    if n > (1 << 20) {
        return;
    }
    unsafe { std::ptr::copy(src, dest, n) };
}

extern "C" fn objc_copy_cpp_object_atomic(
    dest: *mut std::ffi::c_void,
    src: *const std::ffi::c_void,
    copy_helper: Option<unsafe extern "C" fn(*mut std::ffi::c_void, *const std::ffi::c_void)>,
) {
    let _g = PROP_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(helper) = copy_helper {
        unsafe { helper(dest, src) };
    }
}

fn prop_handle(name: u64, attrs: u64) -> u64 {
    static HANDLES: OnceLock<Mutex<HashMap<(u64, u64), u64>>> = OnceLock::new();
    let m = HANDLES.get_or_init(|| Mutex::new(HashMap::new()));
    let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
    *g.entry((name, attrs)).or_insert_with(|| {
        let boxed: &'static mut [u64; 2] = Box::leak(Box::new([name, attrs]));
        boxed.as_mut_ptr() as u64
    })
}

extern "C" fn class_getProperty(cls: u64, name: *const c_char) -> u64 {
    if cls == 0 || name.is_null() {
        return 0;
    }
    let want = c_string(name);
    let found = {
        let g = rt();
        let mut c = cls;
        let mut hit = None;
        for _ in 0..64 {
            if c == 0 {
                break;
            }
            let Some(d) = g.data.get(&c) else { break };
            if let Some(&(n, a)) = d.properties.iter().rev().find(|&&(n, _)| n != 0 && abi::cstr_unchecked(n) == want) {
                hit = Some((n, a));
                break;
            }
            c = d.superclass;
        }
        hit
    };
    let res = found.map(|(n, a)| prop_handle(n, a)).unwrap_or(0);
    if std::env::var_os("OBUNTU_MAC_CA").is_some() {
        let cname = rt().data.get(&cls).map(|d| d.name.clone()).unwrap_or_default();
        if cname.starts_with("CA") {
            eprintln!("class_getProperty({cname}, {want:?}) pid={} -> {res:#x}", std::process::id());
        }
    }
    res
}

extern "C" fn class_copyPropertyList(cls: u64, out_count: *mut u32) -> *mut u64 {
    let pairs: Vec<(u64, u64)> = rt().data.get(&cls).map(|d| d.properties.clone()).unwrap_or_default();
    if !out_count.is_null() {
        unsafe { out_count.write(pairs.len() as u32) };
    }
    if pairs.is_empty() {
        return std::ptr::null_mut();
    }
    let mem = unsafe { malloc(pairs.len() * 8) } as *mut u64;
    if mem.is_null() {
        return std::ptr::null_mut();
    }
    for (i, (n, a)) in pairs.into_iter().enumerate() {
        unsafe { mem.add(i).write(prop_handle(n, a)) };
    }
    mem
}

extern "C" fn property_getName(prop: u64) -> *const c_char {
    if prop == 0 {
        std::ptr::null()
    } else {
        abi::read_u64(prop) as *const c_char
    }
}

extern "C" fn property_getAttributes(prop: u64) -> *const c_char {
    if prop == 0 {
        std::ptr::null()
    } else {
        abi::read_u64(prop + 8) as *const c_char
    }
}

#[repr(C)]
struct PropertyAttribute {
    name: *const c_char,
    value: *const c_char,
}

fn parse_prop_attrs(attrs_c: *const c_char) -> Vec<(String, String)> {
    if attrs_c.is_null() { return Vec::new(); }
    let s = c_string(attrs_c);
    let mut out = Vec::new();
    for part in s.split(',') {
        if part.is_empty() { continue; }
        let mut ch = part.chars();
        if let Some(first) = ch.next() {
            out.push((first.to_string(), ch.as_str().to_string()));
        }
    }
    out
}

extern "C" fn property_copyAttributeList(prop: u64, out_count: *mut u32) -> *mut PropertyAttribute {
    let pairs = parse_prop_attrs(property_getAttributes(prop));
    if !out_count.is_null() { unsafe { out_count.write(pairs.len() as u32) }; }
    if pairs.is_empty() { return std::ptr::null_mut(); }
    let mem = unsafe { malloc(pairs.len() * std::mem::size_of::<PropertyAttribute>()) } as *mut PropertyAttribute;
    if mem.is_null() { return std::ptr::null_mut(); }
    for (i, (k, v)) in pairs.into_iter().enumerate() {
        unsafe {
            mem.add(i).write(PropertyAttribute {
                name: leak_str(&k) as *const c_char,
                value: leak_str(&v) as *const c_char,
            });
        }
    }
    mem
}

extern "C" fn property_copyAttributeValue(prop: u64, name: *const c_char) -> *mut c_char {
    if name.is_null() { return std::ptr::null_mut(); }
    let want = c_string(name);
    for (k, v) in parse_prop_attrs(property_getAttributes(prop)) {
        if k == want {
            let b = v.as_bytes();
            let buf = unsafe { malloc(b.len() + 1) };
            if buf.is_null() { return std::ptr::null_mut(); }
            unsafe {
                std::ptr::copy_nonoverlapping(b.as_ptr(), buf, b.len());
                *buf.add(b.len()) = 0;
            }
            return buf as *mut c_char;
        }
    }
    std::ptr::null_mut()
}

extern "C" fn class_addIvar(cls: u64, name: *const c_char, size: usize, alignment: u8, types: *const c_char) -> u8 {
    if cls == 0 || name.is_null() { return 0; }
    let n = c_string(name);
    let t = if types.is_null() { String::new() } else { c_string(types) };
    let align = (1u32 << (alignment as u32).min(12)).max(1);
    let mut g = rt();
    let Some(d) = g.data.get_mut(&cls) else { return 0 };
    if d.ivars.iter().any(|iv| abi::cstr_unchecked(iv.name) == n) {
        return 0;
    }
    let off = (d.instance_size + align - 1) & !(align - 1);
    d.instance_size = off.saturating_add(size as u32);
    let name_ptr = leak_str(&n);
    let typ_ptr = leak_str(&t);
    let off_box = Box::into_raw(Box::new(off)) as u64;
    let abi_rec = unsafe { calloc(1, 32) } as u64;
    abi::write_u64(abi_rec, off_box);
    abi::write_u64(abi_rec + 8, name_ptr);
    abi::write_u64(abi_rec + 16, typ_ptr);
    abi::write_u32(abi_rec + 24, alignment as u32);
    abi::write_u32(abi_rec + 28, size as u32);
    d.ivars.push(Ivar { abi: abi_rec, offset: off, name: name_ptr, typ: typ_ptr, align, size: size as u32 });
    1
}

extern "C" fn class_addProperty(cls: u64, name: *const c_char, attrs: *const PropertyAttribute, count: u32) -> u8 {
    if cls == 0 || name.is_null() { return 0; }
    let n = c_string(name);
    let mut parts = Vec::new();
    if !attrs.is_null() {
        for i in 0..count as usize {
            let a = unsafe { &*attrs.add(i) };
            let k = if a.name.is_null() { String::new() } else { c_string(a.name) };
            let v = if a.value.is_null() { String::new() } else { c_string(a.value) };
            parts.push(format!("{k}{v}"));
        }
    }
    let attr_str = parts.join(",");
    let n_ptr = leak_str(&n);
    let a_ptr = leak_str(&attr_str);
    let mut g = rt();
    let Some(d) = g.data.get_mut(&cls) else { return 0 };
    d.properties.push((n_ptr, a_ptr));
    1
}

extern "C" fn class_addProtocol(cls: u64, proto: u64) -> u8 {
    if cls == 0 || proto == 0 { return 0; }
    let mut g = rt();
    let Some(d) = g.data.get_mut(&cls) else { return 0 };
    if !d.protocols.contains(&proto) {
        d.protocols.push(proto);
    }
    1
}

extern "C" fn class_copyProtocolList(cls: u64, out_count: *mut u32) -> *mut u64 {
    let list: Vec<u64> = rt().data.get(&cls).map(|d| d.protocols.clone()).unwrap_or_default();
    if !out_count.is_null() { unsafe { out_count.write(list.len() as u32) }; }
    if list.is_empty() { return std::ptr::null_mut(); }
    let mem = unsafe { malloc(list.len() * 8) } as *mut u64;
    if mem.is_null() { return std::ptr::null_mut(); }
    for (i, p) in list.into_iter().enumerate() {
        unsafe { mem.add(i).write(p) };
    }
    mem
}

static EXC_PREPROCESSOR: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

extern "C" fn objc_setExceptionPreprocessor(f: u64) -> u64 {
    EXC_PREPROCESSOR.swap(f, std::sync::atomic::Ordering::AcqRel)
}

// ---------------------------------------------------------------- C API

extern "C" fn sel_registerName(name: *const c_char) -> u64 {
    let s = c_string(name);
    if s.is_empty() {
        return 0;
    }
    selector(&s)
}
extern "C" fn sel_getName(sel: u64) -> *const c_char {
    if sel == 0 {
        return b"\0".as_ptr() as *const c_char;
    }
    sel as *const c_char
}
extern "C" fn sel_isEqual(a: u64, b: u64) -> u8 {
    (a == b) as u8
}
extern "C" fn objc_getClass(name: *const c_char) -> u64 {
    class_by_name(&c_string(name))
}
extern "C" fn objc_getRequiredClass(name: *const c_char) -> u64 {
    let s = c_string(name);
    let c = class_by_name(&s);
    if c == 0 {
        eprintln!("obuntu-mac: objc_getRequiredClass: class {s} not found");
        unsafe { libc_exit(127) }
    }
    c
}
extern "C" fn objc_getMetaClass(name: *const c_char) -> u64 {
    metaclass_of(class_by_name(&c_string(name)))
}
extern "C" fn objc_getClassList(buf: *mut u64, max: c_int) -> c_int {
    let g = rt();
    let all: Vec<u64> = g.classes.values().copied().filter(|c| g.data.get(c).map(|d| d.published).unwrap_or(false)).collect();
    if !buf.is_null() && max > 0 {
        for (i, c) in all.iter().take(max as usize).enumerate() {
            unsafe { buf.add(i).write(*c) }
        }
    }
    all.len() as c_int
}
extern "C" fn objc_copyClassList(out_count: *mut u32) -> *mut u64 {
    let g = rt();
    let all: Vec<u64> = g.classes.values().copied().filter(|c| g.data.get(c).map(|d| d.published && !d.is_meta).unwrap_or(false)).collect();
    if !out_count.is_null() {
        unsafe { out_count.write(all.len() as u32) }
    }
    if all.is_empty() {
        return std::ptr::null_mut();
    }
    let mem = unsafe { malloc(all.len() * 8) } as *mut u64;
    if mem.is_null() {
        return std::ptr::null_mut();
    }
    for (i, c) in all.iter().enumerate() {
        unsafe { mem.add(i).write(*c) }
    }
    mem
}
extern "C" fn class_getName(cls: u64) -> *const c_char {
    rt().data.get(&cls).map(|d| d.name_ptr as *const c_char).unwrap_or(c"".as_ptr())
}
extern "C" fn class_getSuperclass(cls: u64) -> u64 {
    superclass_of(cls)
}
extern "C" fn class_isMetaClass(cls: u64) -> u8 {
    rt().data.get(&cls).map(|d| d.is_meta as u8).unwrap_or(0)
}
extern "C" fn class_getInstanceSize(cls: u64) -> u64 {
    rt().data.get(&cls).map(|d| d.instance_size as u64).unwrap_or(0)
}
extern "C" fn class_respondsToSelector(cls: u64, sel: u64) -> u8 {
    responds(cls, sel) as u8
}
extern "C" fn class_conformsToProtocol(cls: u64, proto: u64) -> u8 {
    conforms(cls, proto) as u8
}
extern "C" fn class_getInstanceMethod(cls: u64, sel: u64) -> u64 {
    rt().find_method(cls, sel).unwrap_or(0)
}
extern "C" fn class_getClassMethod(cls: u64, sel: u64) -> u64 {
    let meta = metaclass_of(cls); // separate statement: rt() is not re-entrant
    rt().find_method(meta, sel).unwrap_or(0)
}
extern "C" fn class_addMethod(cls: u64, sel: u64, imp: u64, types: *const c_char) -> u8 {
    let t = if types.is_null() { 0 } else { types as u64 };
    add_to_class(cls, sel, imp, t) as u8
}
extern "C" fn class_replaceMethod(cls: u64, sel: u64, imp: u64, types: *const c_char) -> u64 {
    let t = if types.is_null() { 0 } else { types as u64 };
    replace_on_class(cls, sel, imp, t)
}
extern "C" fn class_getMethodImplementation(cls: u64, sel: u64) -> u64 {
    lookup_imp(cls, sel)
}
extern "C" fn class_copyMethodList(cls: u64, out_count: *mut u32) -> *mut u64 {
    let g = rt();
    let Some(d) = g.data.get(&cls) else {
        if !out_count.is_null() {
            unsafe { out_count.write(0) }
        }
        return std::ptr::null_mut();
    };
    let ptrs: Vec<u64> = d.methods.iter().map(|m| &**m as *const Method as u64).collect();
    if !out_count.is_null() {
        unsafe { out_count.write(ptrs.len() as u32) }
    }
    if ptrs.is_empty() {
        return std::ptr::null_mut();
    }
    let mem = unsafe { malloc(ptrs.len() * 8) } as *mut u64;
    for (i, p) in ptrs.iter().enumerate() {
        unsafe { mem.add(i).write(*p) }
    }
    mem
}
extern "C" fn class_getInstanceVariable(cls: u64, name: *const c_char) -> u64 {
    let want = c_string(name);
    let g = rt();
    let mut c = cls;
    for _ in 0..64 {
        if c == 0 {
            return 0;
        }
        let Some(d) = g.data.get(&c) else { return 0 };
        for iv in &d.ivars {
            if abi::cstr_unchecked(iv.name) == want {
                return iv.abi;
            }
        }
        c = d.superclass;
    }
    0
}
extern "C" fn class_copyIvarList(cls: u64, out_count: *mut u32) -> *mut u64 {
    let g = rt();
    let ptrs: Vec<u64> = g.data.get(&cls).map(|d| d.ivars.iter().map(|i| i.abi).collect()).unwrap_or_default();
    if !out_count.is_null() {
        unsafe { out_count.write(ptrs.len() as u32) }
    }
    if ptrs.is_empty() {
        return std::ptr::null_mut();
    }
    let mem = unsafe { malloc(ptrs.len() * 8) } as *mut u64;
    for (i, p) in ptrs.iter().enumerate() {
        unsafe { mem.add(i).write(*p) }
    }
    mem
}
extern "C" fn method_getName(m: u64) -> u64 {
    if m == 0 {
        return 0;
    }
    unsafe { (m as *const Method).read().name }
}
extern "C" fn method_getImplementation(m: u64) -> u64 {
    if m == 0 {
        return 0;
    }
    unsafe { (m as *const Method).read().imp }
}
extern "C" fn method_getTypeEncoding(m: u64) -> *const c_char {
    if m == 0 {
        return std::ptr::null();
    }
    unsafe { (m as *const Method).read().types as *const c_char }
}

/// Split an ObjC method type encoding (e.g. `v24@0:8@16`, `{CGRect=dddd}16@0:8`) into
/// `[return_type, arg0, arg1, ...]` with frame/offset digits stripped.
fn parse_method_types(enc: &str) -> Vec<&str> {
    let b = enc.as_bytes();
    let mut i = 0usize;
    let mut out = Vec::new();
    while i < b.len() {
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i >= b.len() {
            break;
        }
        let start = i;
        // Skip ObjC type qualifiers (r n N o O R V) and pointer prefixes (^)
        while i < b.len() && matches!(b[i], b'r' | b'n' | b'N' | b'o' | b'O' | b'R' | b'V' | b'^') {
            i += 1;
        }
        if i >= b.len() {
            out.push(&enc[start..i]);
            break;
        }
        match b[i] {
            b'{' | b'(' | b'[' => {
                let (open, close) = match b[i] {
                    b'{' => (b'{', b'}'),
                    b'(' => (b'(', b')'),
                    _ => (b'[', b']'),
                };
                let mut depth = 0usize;
                while i < b.len() {
                    if b[i] == open {
                        depth += 1;
                    } else if b[i] == close {
                        depth -= 1;
                        if depth == 0 {
                            i += 1;
                            break;
                        }
                    }
                    i += 1;
                }
            }
            b'@' => {
                i += 1;
                if i < b.len() && b[i] == b'?' {
                    i += 1;
                } else if i < b.len() && b[i] == b'"' {
                    i += 1;
                    while i < b.len() && b[i] != b'"' {
                        i += 1;
                    }
                    if i < b.len() {
                        i += 1;
                    }
                }
            }
            b'b' => {
                i += 1;
                while i < b.len() && b[i].is_ascii_digit() {
                    i += 1;
                }
            }
            _ => {
                i += 1;
            }
        }
        out.push(&enc[start..i]);
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
    }
    out
}

fn copy_c_str_malloc(s: &str) -> *mut c_char {
    let n = s.len();
    let ptr = unsafe { malloc(n + 1) as *mut u8 };
    if ptr.is_null() {
        return std::ptr::null_mut();
    }
    unsafe {
        std::ptr::copy_nonoverlapping(s.as_ptr(), ptr, n);
        *ptr.add(n) = 0;
    }
    ptr as *mut c_char
}

fn write_c_str_buf(s: &str, dst: *mut c_char, dst_len: usize) {
    if dst.is_null() || dst_len == 0 {
        return;
    }
    let n = s.len().min(dst_len - 1);
    unsafe {
        std::ptr::copy_nonoverlapping(s.as_ptr(), dst as *mut u8, n);
        *(dst as *mut u8).add(n) = 0;
    }
}

fn method_type_part(m: u64, slot: usize) -> Option<String> {
    let p = method_getTypeEncoding(m);
    if p.is_null() {
        return None;
    }
    let enc = unsafe { CStr::from_ptr(p) }.to_str().ok()?;
    let parts = parse_method_types(enc);
    parts.get(slot).map(|s| (*s).to_string())
}

extern "C" fn method_copyReturnType(m: u64) -> *mut c_char {
    match method_type_part(m, 0) {
        Some(s) => copy_c_str_malloc(&s),
        None => copy_c_str_malloc(""),
    }
}
extern "C" fn method_getReturnType(m: u64, dst: *mut c_char, dst_len: usize) {
    let s = method_type_part(m, 0).unwrap_or_default();
    write_c_str_buf(&s, dst, dst_len);
}
extern "C" fn method_getNumberOfArguments(m: u64) -> u32 {
    let p = method_getTypeEncoding(m);
    if p.is_null() {
        return 0;
    }
    let Ok(enc) = (unsafe { CStr::from_ptr(p) }).to_str() else { return 0 };
    parse_method_types(enc).len().saturating_sub(1) as u32
}
extern "C" fn method_copyArgumentType(m: u64, index: u32) -> *mut c_char {
    match method_type_part(m, index as usize + 1) {
        Some(s) => copy_c_str_malloc(&s),
        None => std::ptr::null_mut(),
    }
}
extern "C" fn method_getArgumentType(m: u64, index: u32, dst: *mut c_char, dst_len: usize) {
    let s = method_type_part(m, index as usize + 1).unwrap_or_default();
    write_c_str_buf(&s, dst, dst_len);
}
extern "C" fn method_getDescription(m: u64) -> *const MethodDescription {
    if m == 0 {
        std::ptr::null()
    } else {
        // Method begins with { name: u64, types: u64 }, matching MethodDescription layout.
        m as *const MethodDescription
    }
}
extern "C" fn method_setImplementation(m: u64, imp: u64) -> u64 {
    if m == 0 {
        return 0;
    }
    let slot = unsafe { &mut *(m as *mut Method) };
    let old = slot.imp;
    slot.imp = imp;
    rt().flush_all();
    old
}
extern "C" fn method_exchangeImplementations(a: u64, b: u64) {
    if a == 0 || b == 0 {
        return;
    }
    unsafe {
        let ai = &mut *(a as *mut Method);
        let bi = &mut *(b as *mut Method);
        std::mem::swap(&mut ai.imp, &mut bi.imp);
    }
    rt().flush_all();
}
extern "C" fn ivar_getName(iv: u64) -> *const c_char {
    if iv == 0 {
        return std::ptr::null();
    }
    abi::read_u64(iv + 8) as *const c_char
}
extern "C" fn ivar_getTypeEncoding(iv: u64) -> *const c_char {
    if iv == 0 {
        return std::ptr::null();
    }
    abi::read_u64(iv + 16) as *const c_char
}
extern "C" fn ivar_getOffset(iv: u64) -> isize {
    if iv == 0 {
        return 0;
    }
    let p = abi::read_u64(iv);
    if p == 0 {
        return 0;
    }
    abi::read_i32(p) as isize
}
extern "C" fn object_getIvar(obj: u64, iv: u64) -> u64 {
    if obj == 0 || iv == 0 {
        return 0;
    }
    let off = ivar_getOffset(iv) as u64;
    abi::read_u64(obj.wrapping_add(off))
}
extern "C" fn object_setIvar(obj: u64, iv: u64, value: u64) {
    if obj == 0 || iv == 0 {
        return;
    }
    let off = ivar_getOffset(iv) as u64;
    abi::write_u64(obj.wrapping_add(off), value);
}
extern "C" fn object_getClassName(obj: u64) -> *const c_char {
    let cls = if class_known(obj) { obj } else { object_get_class(obj) };
    class_getName(cls)
}
extern "C" fn object_setClass(obj: u64, cls: u64) -> u64 {
    if obj == 0 {
        return 0;
    }
    let old = abi::read_u64(obj);
    abi::write_u64(obj, cls);
    old
}
extern "C" fn object_isClass(obj: u64) -> u8 {
    let g = rt();
    if let Some(d) = g.data.get(&obj) {
        return (!d.is_meta) as u8;
    }
    0
}
extern "C" fn object_cxxConstructFromClass(obj: u64, cls: u64) -> u64 {
    run_cxx_construct(obj, cls)
}
extern "C" fn object_cxxDestructFromClass(obj: u64, cls: u64) {
    if obj == 0 || cls == 0 {
        return;
    }
    let sel = selector(".cxx_destruct");
    let imps = collect_direct_method_chain(cls, sel, false);
    for imp in imps {
        let host = crate::rosetta::bridge::ensure_host_callable(imp);
        let f: unsafe extern "C" fn(u64, u64) = unsafe { std::mem::transmute(host) };
        unsafe { f(obj, sel) };
    }
}
extern "C" fn objc_constructInstance(cls: u64, bytes: u64) -> u64 {
    if cls == 0 || bytes == 0 || !class_known(cls) {
        return 0;
    }
    let size = align8(rt().data.get(&cls).map(|d| d.instance_size as usize).unwrap_or(8)).max(8);
    unsafe { std::ptr::write_bytes(bytes as *mut u8, 0, size) };
    abi::write_u64(bytes, cls);
    run_cxx_construct(bytes, cls)
}
extern "C" fn objc_destructInstance(obj: u64) -> u64 {
    mem::destruct_instance(obj);
    obj
}
extern "C" fn object_dispose(obj: u64) -> u64 {
    mem::root_dealloc(obj);
    0
}
extern "C" fn objc_getProtocol(name: *const c_char) -> u64 {
    rt().protocols.get(&c_string(name)).copied().unwrap_or(0)
}
extern "C" fn objc_copyProtocolList(out_count: *mut u32) -> *mut u64 {
    let g = rt();
    let all: Vec<u64> = g.protocols.values().copied().collect();
    if !out_count.is_null() {
        unsafe { out_count.write(all.len() as u32) }
    }
    if all.is_empty() {
        return std::ptr::null_mut();
    }
    let mem = unsafe { malloc(all.len() * 8) } as *mut u64;
    for (i, p) in all.iter().enumerate() {
        unsafe { mem.add(i).write(*p) }
    }
    mem
}
extern "C" fn protocol_getName(proto: u64) -> *const c_char {
    if proto == 0 {
        return std::ptr::null();
    }
    abi::read_u64(proto + 8) as *const c_char
}
extern "C" fn protocol_isEqual(a: u64, b: u64) -> u8 {
    if a == b {
        return 1;
    }
    if a == 0 || b == 0 {
        return 0;
    }
    (abi::cstr_unchecked(abi::read_u64(a + 8)) == abi::cstr_unchecked(abi::read_u64(b + 8))) as u8
}
extern "C" fn protocol_conformsToProtocol(proto: u64, other: u64) -> u8 {
    if proto == 0 || other == 0 {
        return 0;
    }
    if protocol_isEqual(proto, other) == 1 {
        return 1;
    }
    let list = abi::read_u64(proto + 16);
    if list == 0 {
        return 0;
    }
    let n = abi::read_u64(list).min(64);
    for i in 0..n {
        let p = abi::read_u64(list + 8 + i * 8);
        if p != 0 && protocol_conformsToProtocol(p, other) == 1 {
            return 1;
        }
    }
    0
}
extern "C" fn protocol_getMethodDescription(proto: u64, sel: u64, _req: u8, _inst: u8) -> MethodDescription {
    let g = rt();
    if let Some(ms) = g.protocol_methods.get(&proto) {
        if let Some(m) = ms.iter().find(|m| m.name == sel) {
            return MethodDescription { name: m.name, types: m.types };
        }
    }
    MethodDescription { name: 0, types: 0 }
}

extern "C" fn objc_allocateProtocol(name: *const c_char) -> u64 {
    if name.is_null() { return 0; }
    let s = c_string(name);
    let mut g = rt();
    if g.protocols.contains_key(&s) {
        return 0;
    }
    let p = unsafe { calloc(1, 96) } as u64;
    let np = leak_str(&s);
    abi::write_u64(p + 8, np);
    g.protocols.insert(s, p);
    p
}
extern "C" fn protocol_addMethodDescription(proto: u64, sel: u64, types: *const c_char, _req: u8, _inst: u8) {
    if proto == 0 || sel == 0 { return; }
    let tp = if types.is_null() { leak_str("v@:") } else { leak_str(&c_string(types)) };
    rt().protocol_methods.entry(proto).or_default().push(Box::new(Method { name: sel, types: tp, imp: 0 }));
}
extern "C" fn protocol_addProperty(proto: u64, name: *const c_char, attrs: *const PropertyAttribute, count: u32, _req: u8, _inst: u8) {
    if proto == 0 || name.is_null() { return; }
    let n = c_string(name);
    let mut parts = Vec::new();
    if !attrs.is_null() {
        for i in 0..count as usize {
            let a = unsafe { &*attrs.add(i) };
            let k = if a.name.is_null() { String::new() } else { c_string(a.name) };
            let v = if a.value.is_null() { String::new() } else { c_string(a.value) };
            parts.push(format!("{k}{v}"));
        }
    }
    let np = leak_str(&n);
    let ap = leak_str(&parts.join(","));
    rt().protocol_properties.entry(proto).or_default().push((np, ap));
}
extern "C" fn protocol_addProtocol(proto: u64, addition: u64) {
    if proto == 0 || addition == 0 { return; }
    let mut g = rt();
    let e = g.protocol_protocols.entry(proto).or_default();
    if !e.contains(&addition) { e.push(addition); }
}
extern "C" fn protocol_copyMethodDescriptionList(proto: u64, _req: u8, _inst: u8, out_count: *mut u32) -> *mut MethodDescription {
    let list: Vec<(u64, u64)> = rt().protocol_methods.get(&proto)
        .map(|v| v.iter().map(|m| (m.name, m.types)).collect())
        .unwrap_or_default();
    if !out_count.is_null() { unsafe { out_count.write(list.len() as u32) }; }
    if list.is_empty() { return std::ptr::null_mut(); }
    let mem = unsafe { malloc(list.len() * std::mem::size_of::<MethodDescription>()) } as *mut MethodDescription;
    if mem.is_null() { return std::ptr::null_mut(); }
    for (i, (name, types)) in list.into_iter().enumerate() {
        unsafe { mem.add(i).write(MethodDescription { name, types }) };
    }
    mem
}
extern "C" fn protocol_copyPropertyList(proto: u64, out_count: *mut u32) -> *mut u64 {
    let pairs: Vec<(u64, u64)> = rt().protocol_properties.get(&proto).cloned().unwrap_or_default();
    if !out_count.is_null() { unsafe { out_count.write(pairs.len() as u32) }; }
    if pairs.is_empty() { return std::ptr::null_mut(); }
    let mem = unsafe { malloc(pairs.len() * 8) } as *mut u64;
    if mem.is_null() { return std::ptr::null_mut(); }
    for (i, (n, a)) in pairs.into_iter().enumerate() {
        unsafe { mem.add(i).write(prop_handle(n, a)) };
    }
    mem
}
extern "C" fn protocol_copyProtocolList(proto: u64, out_count: *mut u32) -> *mut u64 {
    let list: Vec<u64> = rt().protocol_protocols.get(&proto).cloned().unwrap_or_default();
    if !out_count.is_null() { unsafe { out_count.write(list.len() as u32) }; }
    if list.is_empty() { return std::ptr::null_mut(); }
    let mem = unsafe { malloc(list.len() * 8) } as *mut u64;
    if mem.is_null() { return std::ptr::null_mut(); }
    for (i, p) in list.into_iter().enumerate() {
        unsafe { mem.add(i).write(p) };
    }
    mem
}
extern "C" fn objc_allocateClassPair(sup: u64, name: *const c_char, extra: usize) -> u64 {
    define_class(&c_string(name), sup, extra)
}
extern "C" fn objc_registerClassPair(cls: u64) {
    if let Some(d) = rt().data.get_mut(&cls) {
        d.published = true;
        d.shell = false;
    }
}
extern "C" fn objc_disposeClassPair(_cls: u64) {}

extern "C" fn objc_alloc(cls: u64) -> u64 {
    if cls == 0 {
        return 0;
    }
    let meta = object_get_class(cls);
    let sel = selector("alloc");
    let imp = rt().find_imp(meta, sel).unwrap_or(0);
    if imp != 0 && imp != (ns_alloc as *const () as u64) {
        return unsafe { msg_send_sel(cls, sel, &[]) };
    }
    alloc_instance(cls, 0)
}
extern "C" fn objc_allocWithZone(cls: u64) -> u64 {
    if cls == 0 {
        return 0;
    }
    let meta = object_get_class(cls);
    let sel = selector("allocWithZone:");
    let imp = rt().find_imp(meta, sel).unwrap_or(0);
    if imp != 0 && imp != (ns_alloc_zone as *const () as u64) {
        return unsafe { msg_send_sel(cls, sel, &[0]) };
    }
    objc_alloc(cls)
}
extern "C" fn objc_alloc_init(cls: u64) -> u64 {
    let obj = objc_alloc(cls);
    if obj == 0 {
        return 0;
    }
    unsafe { msg_send_sel(obj, selector("init"), &[]) }
}
extern "C" fn objc_opt_new(cls: u64) -> u64 {
    objc_alloc_init(cls)
}
extern "C" fn objc_opt_self(obj: u64) -> u64 {
    obj
}
extern "C" fn objc_opt_class(obj: u64) -> u64 {
    if obj == 0 {
        return 0;
    }
    let isa = object_get_class(obj);
    if rt().data.get(&isa).map(|d| d.is_meta).unwrap_or(false) {
        obj
    } else {
        isa
    }
}
extern "C" fn objc_opt_isKindOfClass(obj: u64, cls: u64) -> u8 {
    if obj == 0 {
        return 0;
    }
    ns_is_kind(obj, 0, cls) as u8
}
extern "C" fn objc_opt_respondsToSelector(obj: u64, sel: u64) -> u8 {
    if obj == 0 {
        return 0;
    }
    responds(object_get_class(obj), sel) as u8
}
extern "C" fn class_createInstance(cls: u64, extra: usize) -> u64 {
    alloc_instance(cls, extra)
}
extern "C" fn objc_retain(obj: u64) -> u64 {
    mem::objc_retain(obj)
}
extern "C" fn objc_release(obj: u64) {
    mem::objc_release(obj);
}
extern "C" fn objc_autorelease(obj: u64) -> u64 {
    mem::objc_autorelease(obj)
}
extern "C" fn objc_retainAutoreleasedReturnValue(obj: u64) -> u64 {
    mem::objc_retain(obj)
}
extern "C" fn objc_unsafeClaimAutoreleasedReturnValue(obj: u64) -> u64 {
    obj
}
extern "C" fn objc_autoreleaseReturnValue(obj: u64) -> u64 {
    mem::objc_autorelease(obj)
}
extern "C" fn objc_retainAutorelease(obj: u64) -> u64 {
    mem::retain_autorelease(obj)
}
extern "C" fn objc_retainAutoreleaseReturnValue(obj: u64) -> u64 {
    mem::retain_autorelease(obj)
}
extern "C" fn objc_storeStrong(loc: *mut u64, val: u64) {
    if loc.is_null() {
        return;
    }
    unsafe {
        let old = loc.read();
        if old == val {
            return;
        }
        mem::objc_retain(val);
        loc.write(val);
        mem::objc_release(old);
    }
}
extern "C" fn objc_storeWeak(loc: *mut u64, val: u64) -> u64 {
    unsafe { mem::store_weak(loc, val) }
}
extern "C" fn objc_storeWeakOrNil(loc: *mut u64, val: u64) -> u64 {
    unsafe { mem::store_weak(loc, val) }
}
extern "C" fn objc_loadWeakRetained(loc: *mut u64) -> u64 {
    unsafe { mem::load_weak_retained(loc) }
}
extern "C" fn objc_loadWeak(loc: *mut u64) -> u64 {
    let obj = unsafe { mem::load_weak_retained(loc) };
    mem::objc_autorelease(obj)
}
extern "C" fn objc_initWeak(loc: *mut u64, val: u64) -> u64 {
    unsafe { mem::init_weak(loc, val) }
}
extern "C" fn objc_initWeakOrNil(loc: *mut u64, val: u64) -> u64 {
    unsafe { mem::init_weak(loc, val) }
}
extern "C" fn objc_destroyWeak(loc: *mut u64) {
    unsafe { mem::destroy_weak(loc) }
}
extern "C" fn objc_copyWeak(dst: *mut u64, src: *mut u64) {
    unsafe { mem::copy_weak(dst, src) }
}
extern "C" fn objc_moveWeak(dst: *mut u64, src: *mut u64) {
    unsafe { mem::move_weak(dst, src) }
}
extern "C" fn objc_retainBlock(block: u64) -> u64 {
    mem::retain_block(block)
}
const IMP_BLK_TRAMP_SIZE: u64 = 32;
const IMP_BLK_TRAMP_MAX: u64 = 4096;
static IMP_BLK_AREA: crate::wx::CodeArea = crate::wx::CodeArea::new((IMP_BLK_TRAMP_SIZE * IMP_BLK_TRAMP_MAX) as usize);

struct ImpBlockState {
    next_idx: u64,
    imp_to_block: HashMap<u64, u64>,
}

fn imp_blocks() -> &'static Mutex<ImpBlockState> {
    static S: OnceLock<Mutex<ImpBlockState>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(ImpBlockState { next_idx: 0, imp_to_block: HashMap::new() }))
}

/// Real `imp_implementationWithBlock`: copies `block`, emits a W^X tail-call trampoline
/// that drops `_cmd` (`rsi`), shifts `self` (`rdi -> rsi`), loads `copied_block` into `rdi`,
/// and tail-calls `ensure_host_callable(block->invoke)`.
extern "C" fn imp_implementationWithBlock(block: u64) -> u64 {
    if block == 0 {
        return 0;
    }
    let copied = crate::frameworks::blocks::copy(block as *const u8) as u64;
    if copied == 0 {
        return 0;
    }
    let invoke = crate::frameworks::blocks::invoke_ptr(copied as *const u8);
    if invoke == 0 {
        return 0;
    }
    let mut st = imp_blocks().lock().unwrap();
    let idx = st.next_idx;
    if idx >= IMP_BLK_TRAMP_MAX {
        return 0;
    }
    st.next_idx += 1;
    // x86-64 tail-call trampoline (25 bytes):
    //   48 89 fe              mov rsi, rdi
    //   48 bf <copied:8>      movabs rdi, copied
    //   48 b8 <invoke:8>      movabs rax, invoke
    //   ff e0                 jmp rax
    let mut code = Vec::with_capacity(25);
    code.extend([0x48, 0x89, 0xfe]);
    code.extend([0x48, 0xbf]);
    code.extend(copied.to_le_bytes());
    code.extend([0x48, 0xb8]);
    code.extend(invoke.to_le_bytes());
    code.extend([0xff, 0xe0]);
    let imp = IMP_BLK_AREA.write(idx * IMP_BLK_TRAMP_SIZE, &code);
    st.imp_to_block.insert(imp, copied);
    imp
}

extern "C" fn imp_getBlock(imp: u64) -> u64 {
    imp_blocks().lock().unwrap().imp_to_block.get(&imp).copied().unwrap_or(0)
}

extern "C" fn imp_removeBlock(imp: u64) -> u8 {
    let removed = imp_blocks().lock().unwrap().imp_to_block.remove(&imp);
    if let Some(blk) = removed {
        crate::frameworks::blocks::release(blk as *mut u8);
        1
    } else {
        0
    }
}

extern "C" fn class_getImageName(cls: u64) -> *const i8 {
    if cls == 0 {
        return std::ptr::null();
    }
    // Check if class struct resides in a loaded Mac image
    let n = crate::loader::dyld_count();
    for i in 0..n {
        let hdr = crate::loader::dyld_header(i);
        if hdr != 0 && cls >= hdr && cls < hdr.saturating_add(256 << 20) {
            return crate::loader::dyld_name(i);
        }
    }
    c"/System/Library/Frameworks/Foundation.framework/Versions/C/Foundation".as_ptr()
}

extern "C" fn objc_copyClassNamesForImage(_image: *const i8, out_count: *mut u32) -> *mut *const i8 {
    if !out_count.is_null() {
        unsafe { *out_count = 0 };
    }
    std::ptr::null_mut()
}

extern "C" fn objc_autoreleasePoolPush() -> u64 {
    mem::pool_push()
}
extern "C" fn objc_autoreleasePoolPop(token: u64) {
    mem::pool_pop(token);
}
extern "C" fn objc_setAssociatedObject(obj: u64, key: u64, value: u64, policy: usize) {
    mem::set_assoc(obj, key, value, policy);
}
extern "C" fn objc_getAssociatedObject(obj: u64, key: u64) -> u64 {
    mem::get_assoc(obj, key)
}
extern "C" fn objc_removeAssociatedObjects(obj: u64) {
    mem::forget_assocs(obj);
}
extern "C" fn objc_sync_enter(obj: u64) -> c_int {
    mem::sync_enter(obj)
}
extern "C" fn objc_sync_exit(obj: u64) -> c_int {
    mem::sync_exit(obj)
}
extern "C" fn objc_enumerationMutation(obj: u64) -> ! {
    mem::enumeration_mutation(obj)
}
extern "C" fn objc_terminate() -> ! {
    unsafe { libc_exit(127) }
}
extern "C" fn objc_flush_caches(cls: u64) {
    if cls == 0 {
        rt().flush_all();
    } else {
        rt().flush_cache(cls);
    }
}

extern "C" {
    fn _exit(c: i32) -> !;
}
fn libc_exit(c: i32) -> ! {
    unsafe { _exit(c) }
}

/// Register classes in one image. Called by the loader after fixups.
pub fn map_image(path: &str, lo: u64, hi: u64, sects: &[Section]) {
    eh::install();
    eh::bind_exception_types(sects);
    let mut g = rt();
    image::map_image(&mut g, path, lo, hi, sects);
}

/// Run `+load` for an image. The runtime lock is not held across the calls.
pub fn call_image_loads(path: &str) {
    let sel = rt().sel_load;
    let plan = {
        let mut g = rt();
        image::plan_loads(&mut g, path)
    };
    for (cls, imp) in plan {
        let imp = crate::rosetta::bridge::ensure_host_callable(imp);
        let f: extern "C" fn(u64, u64) = unsafe { std::mem::transmute(imp) };
        f(cls, sel);
    }
}

// ---------------------------------------------------------------- Rust API

/// Intern a selector. The returned value is the unique C string pointer.
pub fn selector(name: &str) -> u64 {
    let mut g = rt();
    g.intern_new(name)
}

/// The `NSObject` class.
pub fn nsobject() -> u64 {
    rt().nsobject
}

/// The `NSObject` metaclass.
pub fn nsobject_meta() -> u64 {
    rt().nsobject_meta
}

/// Look up a published class by name. Returns 0 when it has not been defined.
pub fn class_by_name(name: &str) -> u64 {
    let g = rt();
    match g.classes.get(name).copied() {
        Some(c) if g.data.get(&c).map(|d| d.published).unwrap_or(false) => c,
        _ => 0,
    }
}

/// Define a class. `superclass` 0 means `NSObject`. If the name is already a
/// shell created for a Mach-O class symbol, its superclass and size are updated.
pub fn alloc_object(cls: u64) -> u64 {
    alloc_instance(cls, 0)
}
pub fn root_retain(obj: u64) -> u64 { mem::root_retain(obj) }
pub fn root_release(obj: u64) { mem::root_release(obj); }
pub fn root_autorelease(obj: u64) -> u64 { mem::root_autorelease(obj) }
pub fn retain_object(obj: u64) -> u64 { mem::objc_retain(obj) }
pub fn release_object(obj: u64) { mem::objc_release(obj); }
pub fn autorelease_object(obj: u64) -> u64 { mem::objc_autorelease(obj) }
pub unsafe fn init_weak_slot(slot: *mut u64, obj: u64) { mem::init_weak(slot, obj); }
pub unsafe fn load_weak_retained_slot(slot: *mut u64) -> u64 { mem::load_weak_retained(slot) }
pub unsafe fn destroy_weak_slot(slot: *mut u64) { mem::destroy_weak(slot); }
pub unsafe fn copy_weak_slot(dst: *mut u64, src: *mut u64) { mem::copy_weak(dst, src); }
pub unsafe fn move_weak_slot(dst: *mut u64, src: *mut u64) { mem::move_weak(dst, src); }
pub fn remove_associated_objects(obj: u64) { mem::forget_assocs(obj); }
pub fn destruct_and_free_object(obj: u64) { mem::root_dealloc(obj); }

pub fn alias_class_name(name: &str, cls: u64) {
    if !name.is_empty() && cls != 0 {
        rt().classes.insert(name.to_string(), cls);
    }
}

pub fn class_is_registered(cls: u64) -> bool {
    cls != 0 && rt().data.contains_key(&cls)
}

pub fn class_name_of_class(cls: u64) -> String {
    if cls == 0 {
        return String::new();
    }
    rt().data.get(&cls).map(|d| d.name.clone()).unwrap_or_default()
}

pub fn protocol_by_name(name: &str) -> u64 {
    rt().protocols.get(name).copied().unwrap_or(0)
}

pub fn protocol_name_of(proto: u64) -> String {
    if proto == 0 {
        return String::new();
    }
    c_string(abi::read_u64(proto + 8) as *const c_char)
}

pub fn class_conforms_to_protocol(cls: u64, proto: u64) -> bool {
    conforms(cls, proto)
}

/// Parse `class_ro_t->baseMethods` (offset +32) and attach its ObjC methods to `cls` (or its metaclass).
/// Used when Swift realizes generic/resilient `@objc` classes via `swift_allocateGenericClassMetadata`
/// or `swift_initClassMetadata2`.
pub fn attach_ro_methods(cls: u64, ro: u64, is_meta: bool) {
    if cls == 0 || ro < 0x10000 || ro >= 0x0000_7fff_ffff_0000 || (ro & 7) != 0 {
        return;
    }
    let name_ptr = abi::read_u64(ro + 24);
    if name_ptr != 0 && (name_ptr < 0x10000 || crate::loader::segment_prot(name_ptr).is_none()) {
        return;
    }
    let methods_ptr = abi::read_u64(ro + 32);
    if methods_ptr < 0x10000 || (methods_ptr & 3) != 0 || crate::loader::segment_prot(methods_ptr).is_none() {
        return;
    }
    let mut g = rt();
    let target = if is_meta {
        g.data.get(&cls).map(|d| d.meta).unwrap_or(0)
    } else {
        cls
    };
    if target == 0 || !g.data.contains_key(&target) {
        return;
    }
    let methods = image::parse_methods(&mut g, methods_ptr, 0x10000, 0x0000_7fff_ffff_0000);
    if methods.is_empty() {
        return;
    }
    let has_custom_rr = methods.iter().any(|m| g.is_rr_selector(m.name));
    if let Some(d) = g.data.get_mut(&target) {
        for m in methods {
            if !d.methods.iter().any(|ex| ex.name == m.name) {
                d.methods.push(m);
            }
        }
        if has_custom_rr {
            d.has_default_rr = false;
        }
        d.ro = ro;
    }
}

pub fn register_external_class(cls: u64, meta: u64, superclass: u64, name: &str, instance_size: u32, has_default_rr: bool) {
    if cls == 0 {
        return;
    }
    let mut g = rt();
    if let Some(d) = g.data.get_mut(&cls) {
        d.superclass = superclass;
        d.instance_size = instance_size.max(8);
        d.has_default_rr = has_default_rr;
        return;
    }
    let mut cd = ClassData::blank(name.to_string(), false);
    cd.superclass = superclass;
    cd.meta = meta;
    cd.twin = meta;
    cd.instance_size = instance_size.max(8);
    cd.has_default_rr = has_default_rr;
    cd.published = true;
    cd.initialized = true;
    g.install_empty_cache(cls);
    g.data.insert(cls, cd);
    if !name.is_empty() {
        g.classes.entry(name.to_string()).or_insert(cls);
    }
    if meta != 0 && !g.data.contains_key(&meta) {
        let mut md = ClassData::blank(name.to_string(), true);
        md.superclass = g.data.get(&superclass).map(|d| d.meta).unwrap_or(g.nsobject_meta);
        md.meta = g.nsobject_meta;
        md.twin = cls;
        md.instance_size = 40;
        md.published = true;
        md.initialized = true;
        g.install_empty_cache(meta);
        g.data.insert(meta, md);
    }
}

pub fn define_class(name: &str, superclass: u64, extra_bytes: usize) -> u64 {
    if name.is_empty() {
        return 0;
    }
    let mut g = rt();
    if let Some(&existing) = g.classes.get(name) {
        let shell = g.data.get(&existing).map(|d| d.shell).unwrap_or(false);
        if shell {
            g.retarget(existing, superclass, extra_bytes);
        } else if extra_bytes > 0 {
            let sup = if superclass == 0 { g.nsobject } else { superclass };
            let super_size = g.data.get(&sup).map(|d| d.instance_size).unwrap_or(8);
            let needed = align8(super_size as usize + extra_bytes).max(super_size as usize) as u32;
            if let Some(d) = g.data.get_mut(&existing) {
                if d.instance_size < needed {
                    d.instance_size = needed;
                }
            }
        }
        return existing;
    }
    g.create_pair(name, superclass, extra_bytes, false)
}

/// Change a class's superclass. Used when a shell was bound before Foundation
/// could describe the real hierarchy. Safe before instances exist.
pub fn set_superclass(cls: u64, superclass: u64) {
    rt().retarget(cls, superclass, 0);
}

/// Add or replace a method on this class (a superclass implementation does not block it).
pub fn replace_method(cls: u64, name: &str, imp: u64, types: &str, class_method: bool) {
    let sel = selector(name);
    let target = if class_method { metaclass_of(cls) } else { cls };
    replace_on_class(target, sel, imp, leak_str(types));
}

/// Add a method. `class_method` selects the metaclass. Returns false if this
/// class already implements `selector` (a superclass implementation does not count).
pub fn add_method(cls: u64, name: &str, imp: u64, types: &str, class_method: bool) -> bool {
    let sel = selector(name);
    let target = if class_method { metaclass_of(cls) } else { cls };
    add_to_class(target, sel, imp, leak_str(types))
}

pub fn add_property(cls: u64, name: &str, attrs: &str) {
    if cls == 0 {
        return;
    }
    let name_ptr = leak_str(name);
    let attrs_ptr = leak_str(attrs);
    let mut g = rt();
    if let Some(d) = g.data.get_mut(&cls) {
        d.properties.push((name_ptr, attrs_ptr));
    }
}

pub fn malloc_block_class() -> u64 {
    rt().malloc_block
}

extern "C" fn blk_copy(this: u64, _cmd: u64) -> u64 {
    crate::frameworks::blocks::copy(this as *const u8) as u64
}
extern "C" fn blk_copy_zone(this: u64, _cmd: u64, _zone: u64) -> u64 {
    crate::frameworks::blocks::copy(this as *const u8) as u64
}
extern "C" fn blk_retain(this: u64, _cmd: u64) -> u64 {
    if this == 0 {
        return 0;
    }
    let flags = unsafe { ((this as *const u8).add(8) as *const i32).read_unaligned() };
    if flags & (1 << 24) != 0 {
        crate::frameworks::blocks::copy(this as *const u8) as u64
    } else {
        this
    }
}
extern "C" fn blk_release(this: u64, _cmd: u64) {
    crate::frameworks::blocks::release(this as *mut u8);
}
extern "C" fn blk_autorelease(this: u64, _cmd: u64) -> u64 {
    mem::root_autorelease(this)
}

/// Implementation address of `sel` for `obj`'s class (0 when it has none): lets Rust call methods whose
/// arguments or result do not fit msg_send (struct returns, doubles).
pub fn find_method_imp(obj: u64, sel: u64) -> u64 {
    if obj == 0 {
        return 0;
    }
    let cls = object_get_class(obj);
    rt().find_imp(cls, sel).unwrap_or(0)
}

/// Implementation address and ObjC type encoding of `sel` for `obj`'s class.
pub fn find_method_info(obj: u64, sel: u64) -> Option<(u64, String)> {
    if obj == 0 {
        return None;
    }
    find_instance_method_info(object_get_class(obj), sel)
}

/// Implementation address and ObjC type encoding of instance method `sel` on `cls`.
pub fn find_instance_method_info(cls: u64, sel: u64) -> Option<(u64, String)> {
    if cls == 0 || sel == 0 {
        return None;
    }
    let m = rt().find_method(cls, sel)? as *const Method;
    unsafe {
        let imp = (*m).imp;
        let types = if (*m).types != 0 {
            CStr::from_ptr((*m).types as *const c_char).to_string_lossy().into_owned()
        } else {
            String::new()
        };
        Some((imp, types))
    }
}

/// Send a message with up to four integer/pointer arguments, through the
/// x86_64 `objc_msgSend` trampoline. Nil receivers return 0.
pub unsafe fn msg_send(recv: u64, name: &str, args: &[u64]) -> u64 {
    if recv == 0 {
        return 0;
    }
    msg_send_sel(recv, selector(name), args)
}

pub unsafe fn msg_send_sel(recv: u64, sel: u64, args: &[u64]) -> u64 {
    if recv == 0 {
        return 0;
    }
    call(msg::addr_msg_send(), recv, sel, args)
}

/// `msg_sel` is what ARC uses when a class overrides retain/release.
pub fn msg_sel(recv: u64, name: &str, args: &[u64]) -> u64 {
    unsafe { msg_send(recv, name, args) }
}

/// x86_64 tagged pointer slots. `tag` is the 3-bit index (bit 0 of the pointer
/// is the tag flag). Slots 2, 3 and 6 start as string, number and date.
pub fn set_tagged_pointer_class(tag: u8, cls: u64) {
    if (tag as usize) < 8 {
        rt().tags[tag as usize] = cls;
    }
}

pub fn instance_size(cls: u64) -> u32 {
    rt().data.get(&cls).map(|d| d.instance_size).unwrap_or(0)
}

/// Push `obj` onto the current thread's autorelease pool without sending `-autorelease`.
pub fn push_autorelease(obj: u64) -> u64 {
    mem::root_autorelease(obj)
}

pub fn pool_push_token() -> u64 {
    mem::pool_push()
}

pub fn pool_pop_token(token: u64) {
    mem::pool_pop(token);
}

/// Metaclass of a class, or 0.
pub fn class_metaclass(cls: u64) -> u64 {
    metaclass_of(cls)
}

/// The `-dealloc` to run after `mine`, going up from `obj`'s class: the first one above the
/// classes that use `mine`. Starting from the object's own class instead would find `mine`
/// again for a subclass (ours or the app's), and never end.
fn dealloc_after(obj: u64, mine: u64) -> u64 {
    let sel = selector("dealloc");
    let mut found_mine = false;
    let mut cls = object_get_class(obj);
    while cls != 0 {
        match rt().find_imp(cls, sel) {
            Some(imp) if imp == mine => found_mine = true,
            Some(imp) if found_mine => return imp,
            _ => {}
        }
        cls = superclass_of(cls);
    }
    fn_addr(ns_dealloc as *const ())
}

/// Called by a `-dealloc` written here (`mine`): run the superclass's, which frees the instance.
pub fn call_super_dealloc(obj: u64, mine: *const ()) {
    let imp = crate::rosetta::bridge::ensure_host_callable(dealloc_after(obj, mine as u64));
    let f: extern "C" fn(u64, u64) = unsafe { std::mem::transmute(imp) };
    f(obj, selector("dealloc"));
}

/// `@throw obj`: unwinds to the nearest matching `@catch`. Rust frames on the way are skipped
/// without running their destructors, so do not hold a lock across this call. An exception
/// nothing catches is reported and stops the process.
pub fn throw_exception(obj: u64) -> ! {
    unsafe { eh::obuntu_objc_exception_throw(obj) }
}

fn bind_class(name: &str) -> u64 {
    if name.is_empty() {
        return 0;
    }
    let mut g = rt();
    if let Some(&c) = g.classes.get(name) {
        return c;
    }
    g.create_pair(name, 0, 0, true)
}

fn empty_cache_addr() -> u64 {
    rt().empty
}

/// Address of an implemented libobjc symbol, Mach-O spelling (leading `_`).
pub fn resolve(name: &str) -> Option<u64> {
    let _ = runtime();
    let hit = match name {
        "_objc_msgSend" => msg::addr_msg_send(),
        "_objc_msgSend_fpret" => msg::addr_msg_send_fpret(),
        "_objc_msgSend_fp2ret" => msg::addr_msg_send_fp2ret(),
        "_objc_msgSendSuper" => msg::addr_msg_send_super(),
        "_objc_msgSendSuper2" => msg::addr_msg_send_super2(),
        "_objc_msgSend_stret" => msg::addr_msg_send_stret(),
        "_objc_msgSendSuper_stret" => msg::addr_msg_send_super_stret(),
        "_objc_msgSendSuper2_stret" => msg::addr_msg_send_super2_stret(),
        "_objc_msgForward" => fn_addr(objc_msgForward as *const ()),
        "_objc_msgForward_stret" => fn_addr(objc_msgForward_stret as *const ()),
        "_objc_alloc" => fn_addr(objc_alloc as *const ()),
        "_objc_allocWithZone" => fn_addr(objc_allocWithZone as *const ()),
        "_objc_alloc_init" => fn_addr(objc_alloc_init as *const ()),
        "_objc_opt_new" => fn_addr(objc_opt_new as *const ()),
        "_objc_opt_self" => fn_addr(objc_opt_self as *const ()),
        "_objc_opt_class" => fn_addr(objc_opt_class as *const ()),
        "_objc_opt_isKindOfClass" => fn_addr(objc_opt_isKindOfClass as *const ()),
        "_objc_opt_respondsToSelector" => fn_addr(objc_opt_respondsToSelector as *const ()),
        "_class_createInstance" => fn_addr(class_createInstance as *const ()),
        "_object_getClass" => fn_addr(c_object_get_class as *const ()),
        "_object_setClass" => fn_addr(object_setClass as *const ()),
        "_object_getClassName" => fn_addr(object_getClassName as *const ()),
        "_object_isClass" => fn_addr(object_isClass as *const ()),
        "_object_dispose" => fn_addr(object_dispose as *const ()),
        "_objc_constructInstance" => fn_addr(objc_constructInstance as *const ()),
        "_objc_destructInstance" => fn_addr(objc_destructInstance as *const ()),
        "_object_cxxConstructFromClass" => fn_addr(object_cxxConstructFromClass as *const ()),
        "_object_cxxDestructFromClass" => fn_addr(object_cxxDestructFromClass as *const ()),
        "_object_getIvar" => fn_addr(object_getIvar as *const ()),
        "_object_setIvar" => fn_addr(object_setIvar as *const ()),
        "_objc_retain" => fn_addr(objc_retain as *const ()),
        "_objc_release" => fn_addr(objc_release as *const ()),
        "_objc_autorelease" => fn_addr(objc_autorelease as *const ()),
        "_objc_retainAutoreleasedReturnValue" | "_objc_claimAutoreleasedReturnValue" => fn_addr(objc_retainAutoreleasedReturnValue as *const ()),
        "_objc_unsafeClaimAutoreleasedReturnValue" => fn_addr(objc_unsafeClaimAutoreleasedReturnValue as *const ()),
        "_objc_autoreleaseReturnValue" => fn_addr(objc_autoreleaseReturnValue as *const ()),
        "_objc_retainAutorelease" => fn_addr(objc_retainAutorelease as *const ()),
        "_objc_retainAutoreleaseReturnValue" => fn_addr(objc_retainAutoreleaseReturnValue as *const ()),
        "_objc_storeStrong" => fn_addr(objc_storeStrong as *const ()),
        "_objc_storeWeak" => fn_addr(objc_storeWeak as *const ()),
        "_objc_storeWeakOrNil" => fn_addr(objc_storeWeakOrNil as *const ()),
        "_objc_loadWeakRetained" => fn_addr(objc_loadWeakRetained as *const ()),
        "_objc_loadWeak" => fn_addr(objc_loadWeak as *const ()),
        "_objc_initWeak" => fn_addr(objc_initWeak as *const ()),
        "_objc_initWeakOrNil" => fn_addr(objc_initWeakOrNil as *const ()),
        "_objc_destroyWeak" => fn_addr(objc_destroyWeak as *const ()),
        "_objc_copyWeak" => fn_addr(objc_copyWeak as *const ()),
        "_objc_moveWeak" => fn_addr(objc_moveWeak as *const ()),
        "_objc_retainBlock" => fn_addr(objc_retainBlock as *const ()),
        "_objc_autoreleasePoolPush" | "__objc_autoreleasePoolPush" => fn_addr(objc_autoreleasePoolPush as *const ()),
        "_objc_autoreleasePoolPop" | "__objc_autoreleasePoolPop" => fn_addr(objc_autoreleasePoolPop as *const ()),
        "_imp_implementationWithBlock" => fn_addr(imp_implementationWithBlock as *const ()),
        "_imp_getBlock" => fn_addr(imp_getBlock as *const ()),
        "_imp_removeBlock" => fn_addr(imp_removeBlock as *const ()),
        "_class_getImageName" => fn_addr(class_getImageName as *const ()),
        "_objc_copyClassNamesForImage" => fn_addr(objc_copyClassNamesForImage as *const ()),
        "_sel_registerName" | "_sel_getUid" => fn_addr(sel_registerName as *const ()),
        "_sel_getName" => fn_addr(sel_getName as *const ()),
        "_sel_isEqual" => fn_addr(sel_isEqual as *const ()),
        "_objc_getClass" | "_objc_lookUpClass" => fn_addr(objc_getClass as *const ()),
        "_objc_getRequiredClass" => fn_addr(objc_getRequiredClass as *const ()),
        "_objc_getMetaClass" => fn_addr(objc_getMetaClass as *const ()),
        "_objc_getClassList" => fn_addr(objc_getClassList as *const ()),
        "_objc_copyClassList" => fn_addr(objc_copyClassList as *const ()),
        "_objc_allocateClassPair" => fn_addr(objc_allocateClassPair as *const ()),
        "_objc_registerClassPair" => fn_addr(objc_registerClassPair as *const ()),
        "_objc_disposeClassPair" => fn_addr(objc_disposeClassPair as *const ()),
        "_class_getName" => fn_addr(class_getName as *const ()),
        "_class_getSuperclass" => fn_addr(class_getSuperclass as *const ()),
        "_class_isMetaClass" => fn_addr(class_isMetaClass as *const ()),
        "_class_getInstanceSize" => fn_addr(class_getInstanceSize as *const ()),
        "_class_respondsToSelector" => fn_addr(class_respondsToSelector as *const ()),
        "_class_conformsToProtocol" => fn_addr(class_conformsToProtocol as *const ()),
        "_class_getInstanceMethod" => fn_addr(class_getInstanceMethod as *const ()),
        "_class_getClassMethod" => fn_addr(class_getClassMethod as *const ()),
        "_class_addMethod" => fn_addr(class_addMethod as *const ()),
        "_class_replaceMethod" => fn_addr(class_replaceMethod as *const ()),
        "_class_getMethodImplementation" => fn_addr(class_getMethodImplementation as *const ()),
        "_class_copyMethodList" => fn_addr(class_copyMethodList as *const ()),
        "_class_getInstanceVariable" | "_class_getClassVariable" => fn_addr(class_getInstanceVariable as *const ()),
        "_class_copyIvarList" => fn_addr(class_copyIvarList as *const ()),
        "_method_getName" => fn_addr(method_getName as *const ()),
        "_method_getImplementation" => fn_addr(method_getImplementation as *const ()),
        "_method_getTypeEncoding" => fn_addr(method_getTypeEncoding as *const ()),
        "_method_copyReturnType" => fn_addr(method_copyReturnType as *const ()),
        "_method_getReturnType" => fn_addr(method_getReturnType as *const ()),
        "_method_getNumberOfArguments" => fn_addr(method_getNumberOfArguments as *const ()),
        "_method_copyArgumentType" => fn_addr(method_copyArgumentType as *const ()),
        "_method_getArgumentType" => fn_addr(method_getArgumentType as *const ()),
        "_method_getDescription" => fn_addr(method_getDescription as *const ()),
        "_method_setImplementation" => fn_addr(method_setImplementation as *const ()),
        "_method_exchangeImplementations" => fn_addr(method_exchangeImplementations as *const ()),
        "_ivar_getName" => fn_addr(ivar_getName as *const ()),
        "_ivar_getTypeEncoding" => fn_addr(ivar_getTypeEncoding as *const ()),
        "_ivar_getOffset" => fn_addr(ivar_getOffset as *const ()),
        "_objc_getProtocol" => fn_addr(objc_getProtocol as *const ()),
        "_objc_copyProtocolList" => fn_addr(objc_copyProtocolList as *const ()),
        "_protocol_getName" => fn_addr(protocol_getName as *const ()),
        "_protocol_isEqual" => fn_addr(protocol_isEqual as *const ()),
        "_protocol_conformsToProtocol" => fn_addr(protocol_conformsToProtocol as *const ()),
        "_protocol_getMethodDescription" => fn_addr(protocol_getMethodDescription as *const ()),
        "_objc_setAssociatedObject" => fn_addr(objc_setAssociatedObject as *const ()),
        "_objc_getAssociatedObject" => fn_addr(objc_getAssociatedObject as *const ()),
        "_objc_removeAssociatedObjects" => fn_addr(objc_removeAssociatedObjects as *const ()),
        "_objc_sync_enter" => fn_addr(objc_sync_enter as *const ()),
        "_objc_sync_exit" => fn_addr(objc_sync_exit as *const ()),
        "_objc_enumerationMutation" => fn_addr(objc_enumerationMutation as *const ()),
        "_objc_exception_throw" => fn_addr(eh::obuntu_objc_exception_throw as *const ()),
        "_objc_begin_catch" => fn_addr(eh::objc_begin_catch as *const ()),
        "_objc_end_catch" => fn_addr(eh::objc_end_catch as *const ()),
        "_objc_exception_rethrow" => fn_addr(eh::obuntu_objc_exception_rethrow as *const ()),
        "_objc_terminate" => fn_addr(objc_terminate as *const ()),
        "___objc_personality_v0" | "__objc_personality_v0" => fn_addr(eh::obuntu_objc_personality_v0 as *const ()),
        "_objc_flush_caches" => fn_addr(objc_flush_caches as *const ()),
        "_objc_empty_cache" | "__objc_empty_cache" => return Some(empty_cache_addr()),
        "_objc_getProperty" => fn_addr(objc_get_property as *const ()),
        "_objc_setProperty" => fn_addr(objc_set_property as *const ()),
        "_objc_setProperty_atomic" => fn_addr(objc_set_property_atomic as *const ()),
        "_objc_setProperty_nonatomic" => fn_addr(objc_set_property_nonatomic as *const ()),
        "_objc_setProperty_atomic_copy" => fn_addr(objc_set_property_atomic_copy as *const ()),
        "_objc_setProperty_nonatomic_copy" => fn_addr(objc_set_property_nonatomic_copy as *const ()),
        "_objc_copyStruct" => fn_addr(objc_copy_struct as *const ()),
        "_objc_copyCppObjectAtomic" => fn_addr(objc_copy_cpp_object_atomic as *const ()),
        "_class_getProperty" => fn_addr(class_getProperty as *const ()),
        "_class_copyPropertyList" => fn_addr(class_copyPropertyList as *const ()),
        "_class_addIvar" => fn_addr(class_addIvar as *const ()),
        "_class_addProperty" => fn_addr(class_addProperty as *const ()),
        "_class_addProtocol" => fn_addr(class_addProtocol as *const ()),
        "_class_copyProtocolList" => fn_addr(class_copyProtocolList as *const ()),
        "_property_getName" => fn_addr(property_getName as *const ()),
        "_property_getAttributes" => fn_addr(property_getAttributes as *const ()),
        "_property_copyAttributeList" => fn_addr(property_copyAttributeList as *const ()),
        "_property_copyAttributeValue" => fn_addr(property_copyAttributeValue as *const ()),
        "_objc_allocateProtocol" => fn_addr(objc_allocateProtocol as *const ()),
        "_protocol_addMethodDescription" => fn_addr(protocol_addMethodDescription as *const ()),
        "_protocol_addProperty" => fn_addr(protocol_addProperty as *const ()),
        "_protocol_addProtocol" => fn_addr(protocol_addProtocol as *const ()),
        "_protocol_copyMethodDescriptionList" => fn_addr(protocol_copyMethodDescriptionList as *const ()),
        "_protocol_copyPropertyList" => fn_addr(protocol_copyPropertyList as *const ()),
        "_protocol_copyProtocolList" => fn_addr(protocol_copyProtocolList as *const ()),
        "_objc_setExceptionPreprocessor" => fn_addr(objc_setExceptionPreprocessor as *const ()),
        "_objc_destructInstance" => fn_addr(objc_destructInstance as *const ()),
        "_OBJC_EHTYPE_id" => return Some(eh::ehtype_id()),
        "_objc_ehtype_vtable" => return Some(eh::ehtype_vtable()),
        "_OBJC_CLASS_$_NSObject" => return Some(nsobject()),
        "_OBJC_METACLASS_$_NSObject" => return Some(nsobject_meta()),
        "__NSConcreteGlobalBlock" | "_NSConcreteGlobalBlock" => return Some(rt().global_block),
        "__NSConcreteStackBlock" | "_NSConcreteStackBlock" => return Some(rt().stack_block),
        "__NSConcreteMallocBlock" | "_NSConcreteMallocBlock" => return Some(rt().malloc_block),
        other => return class_symbol(other),
    };
    Some(hit)
}

fn class_symbol(name: &str) -> Option<u64> {
    if let Some(n) = name.strip_prefix("_OBJC_CLASS_$_") {
        return Some(bind_class(n));
    }
    if let Some(n) = name.strip_prefix("_OBJC_METACLASS_$_") {
        return Some(metaclass_of(bind_class(n)));
    }
    if let Some(n) = name.strip_prefix("_OBJC_EHTYPE_$_") {
        return Some(eh::ehtype_for_class(n));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    extern "C" fn add_imp(_: u64, _: u64, a: u64, b: u64) -> u64 {
        a.wrapping_add(b)
    }
    extern "C" fn value_imp(_: u64, _: u64) -> u64 {
        7
    }

    #[test]
    fn selectors_are_unique() {
        let a = selector("init");
        let b = selector("init");
        let c = selector("description");
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_eq!(unsafe { CStr::from_ptr(a as *const c_char) }.to_str().unwrap(), "init");
    }

    #[test]
    fn alloc_retain_release_and_kind() {
        static DEAD: AtomicBool = AtomicBool::new(false);
        extern "C" fn die(this: u64, cmd: u64) {
            DEAD.store(true, Ordering::SeqCst);
            let imp = class_getMethodImplementation(nsobject(), selector("dealloc"));
            let f: extern "C" fn(u64, u64) = unsafe { std::mem::transmute(imp) };
            f(this, cmd);
        }
        let cls = define_class("ObuntuDead", nsobject(), 0);
        assert!(add_method(cls, "dealloc", die as *const () as u64, "v@:", false));
        let obj = unsafe { objc_alloc(cls) };
        assert_ne!(obj, 0);
        assert_eq!(mem::retain_count(obj), 1);
        assert_eq!(object_get_class(obj), cls);
        assert_eq!(unsafe { msg_send(obj, "isKindOfClass:", &[nsobject()]) }, 1);
        assert_eq!(unsafe { msg_send(obj, "isMemberOfClass:", &[cls]) }, 1);
        assert_eq!(unsafe { msg_send(obj, "respondsToSelector:", &[selector("init")]) }, 1);
        assert_eq!(unsafe { msg_send(0, "init", &[]) }, 0);
        objc_release(obj);
        assert!(DEAD.load(Ordering::SeqCst));
    }

    #[test]
    fn message_send_adds_through_the_trampoline() {
        let cls = define_class("ObuntuAdd", 0, 0);
        add_method(cls, "sum:with:", add_imp as *const () as u64, "q@:qq", false);
        let obj = unsafe { objc_alloc_init(cls) };
        assert_eq!(unsafe { msg_send(obj, "sum:with:", &[3, 4]) }, 7);
        assert_eq!(unsafe { msg_send(obj, "sum:with:", &[3, 4]) }, 7);
        objc_release(obj);
    }

    #[test]
    fn autorelease_pool_releases() {
        static DEAD: AtomicBool = AtomicBool::new(false);
        extern "C" fn die(_: u64, _: u64) {
            DEAD.store(true, Ordering::SeqCst);
        }
        let cls = define_class("ObuntuPool", nsobject(), 0);
        add_method(cls, "dealloc", die as *const () as u64, "v@:", false);
        let token = objc_autoreleasePoolPush();
        let obj = unsafe { objc_alloc(cls) };
        objc_autorelease(obj);
        assert!(!DEAD.load(Ordering::SeqCst));
        objc_autoreleasePoolPop(token);
        assert!(DEAD.load(Ordering::SeqCst));
    }

    #[test]
    fn weak_cleared_and_assoc_released() {
        static DEAD: AtomicBool = AtomicBool::new(false);
        extern "C" fn die(this: u64, cmd: u64) {
            DEAD.store(true, Ordering::SeqCst);
            let imp = class_getMethodImplementation(nsobject(), selector("dealloc"));
            let f: extern "C" fn(u64, u64) = unsafe { std::mem::transmute(imp) };
            f(this, cmd);
        }
        let cls = define_class("ObuntuWeak", nsobject(), 0);
        add_method(cls, "dealloc", die as *const () as u64, "v@:", false);
        let obj = unsafe { objc_alloc(cls) };
        let mut slot = 0u64;
        unsafe { objc_initWeak(&mut slot, obj) };
        assert_eq!(slot, obj);
        let key = leak_str("assoc-key");
        let val = unsafe { objc_alloc(cls) };
        objc_setAssociatedObject(obj, key, val, 0o1401);
        assert_eq!(objc_getAssociatedObject(obj, key), val);
        assert!(mem::retain_count(val) >= 2);
        objc_release(obj);
        assert_eq!(slot, 0);
        assert!(DEAD.load(Ordering::SeqCst));
        assert_eq!(mem::retain_count(val), 1);
        objc_release(val);
    }

    #[test]
    fn sync_is_recursive() {
        let obj = unsafe { objc_alloc(nsobject()) };
        assert_eq!(objc_sync_enter(obj), 0);
        assert_eq!(objc_sync_enter(obj), 0);
        assert_eq!(objc_sync_exit(obj), 0);
        assert_eq!(objc_sync_exit(obj), 0);
        objc_release(obj);
    }

    #[test]
    fn tagged_pointer_dispatches() {
        let cls = define_class("ObuntuTag", nsobject(), 0);
        add_method(cls, "value", value_imp as *const () as u64, "q@:", false);
        set_tagged_pointer_class(3, cls);
        let obj = (0x42u64 << 4) | (3 << 1) | 1;
        assert_eq!(unsafe { msg_send(obj, "value", &[]) }, 7);
        assert_eq!(unsafe { msg_send(obj, "class", &[]) }, cls);
    }

    #[test]
    fn exchange_and_unrecognized_text() {
        extern "C" fn one(_: u64, _: u64) -> u64 {
            1
        }
        extern "C" fn two(_: u64, _: u64) -> u64 {
            2
        }
        let cls = define_class("ObuntuSwap", nsobject(), 0);
        add_method(cls, "a", one as *const () as u64, "q@:", false);
        add_method(cls, "b", two as *const () as u64, "q@:", false);
        let ma = class_getInstanceMethod(cls, selector("a"));
        let mb = class_getInstanceMethod(cls, selector("b"));
        method_exchangeImplementations(ma, mb);
        let obj = unsafe { objc_alloc(cls) };
        assert_eq!(unsafe { msg_send(obj, "a", &[]) }, 2);
        assert_eq!(unsafe { msg_send(obj, "b", &[]) }, 1);
        let text = unrecognized_text(obj, selector("nope"));
        assert!(text.contains("ObuntuSwap"), "{text}");
        assert!(text.contains("nope"), "{text}");
        objc_release(obj);
    }

    #[test]
    fn realize_relative_methods_and_ivar_slide() {
        let ns = nsobject();
        let nsmeta = nsobject_meta();
        let base = abi::map_rwx(0x1000);
        assert!(base > 0x1000 && base < u64::MAX - 0x1000, "mmap failed");
        let blob = unsafe { std::slice::from_raw_parts_mut(base as *mut u8, 0x1000) };
        let len = blob.len();
        fn put64(base: u64, off: usize, v: u64) {
            unsafe { std::ptr::copy_nonoverlapping(v.to_le_bytes().as_ptr(), (base + off as u64) as *mut u8, 8) }
        }
        fn put32(base: u64, off: usize, v: u32) {
            unsafe { std::ptr::copy_nonoverlapping(v.to_le_bytes().as_ptr(), (base + off as u64) as *mut u8, 4) }
        }
        fn puti32(base: u64, off: usize, v: i32) {
            unsafe { std::ptr::copy_nonoverlapping(v.to_le_bytes().as_ptr(), (base + off as u64) as *mut u8, 4) }
        }
        blob[0x300..0x306].copy_from_slice(&[0xb8, 42, 0, 0, 0, 0xc3]);
        blob[0x320..0x325].copy_from_slice(b"ping\0");
        blob[0x330..0x334].copy_from_slice(b"v@:\0");
        blob[0x340..0x34c].copy_from_slice(b"ObuntuSlide\0");
        blob[0x360..0x365].copy_from_slice(b"slot\0");
        blob[0x370..0x372].copy_from_slice(b"i\0");
        puti32(base, 0x380, 4);
        put64(base, 0x00, base + 0x40);
        put64(base, 0x08, ns);
        put64(base, 0x20, base + 0x80);
        put64(base, 0x40, nsmeta);
        put64(base, 0x48, nsmeta);
        put64(base, 0x60, base + 0x100);
        put32(base, 0x80, 0);
        put32(base, 0x84, 0);
        put32(base, 0x88, 8);
        put64(base, 0x80 + 24, base + 0x340);
        put64(base, 0x80 + 32, base + 0x180);
        put64(base, 0x80 + 48, base + 0x1c0);
        put32(base, 0x100, RO_META);
        put32(base, 0x104, 0);
        put32(base, 0x108, 40);
        put64(base, 0x100 + 24, base + 0x340);
        // relative method list
        put32(base, 0x180, 0x8000_000c);
        put32(base, 0x184, 1);
        puti32(base, 0x188, (0x320i64 - 0x188) as i32);
        puti32(base, 0x18c, (0x330i64 - 0x18c) as i32);
        puti32(base, 0x190, (0x300i64 - 0x190) as i32);
        put32(base, 0x1c0, 32);
        put32(base, 0x1c4, 1);
        put64(base, 0x1c8, base + 0x380);
        put64(base, 0x1d0, base + 0x360);
        put64(base, 0x1d8, base + 0x370);
        put32(base, 0x1e0, 2);
        put32(base, 0x1e4, 4);
        let cls = base;
        {
            let mut g = rt();
            let mut stack = Vec::new();
            image::realize(&mut g, cls, base, base + len as u64, &mut stack);
        }
        let off = i32::from_le_bytes(blob[0x380..0x384].try_into().unwrap());
        assert_eq!(off, 12, "ivar should slide by NSObject's 8 bytes");
        let obj = alloc_instance(cls, 0);
        assert_eq!(unsafe { msg_send(obj, "ping", &[]) }, 42);
        objc_release(obj);
    }

    #[test]
    fn category_attaches_to_a_class() {
        extern "C" fn ping(_: u64, _: u64) -> u64 {
            9
        }
        let cls = define_class("ObuntuCat", nsobject(), 0);
        let mut blob = vec![0u8; 0x200];
        let base = blob.as_mut_ptr() as u64;
        blob[0x80..0x88].copy_from_slice(b"catPing\0");
        blob[0x90..0x94].copy_from_slice(b"q@:\0");
        fn put64(base: u64, off: usize, v: u64) {
            unsafe { std::ptr::copy_nonoverlapping(v.to_le_bytes().as_ptr(), (base + off as u64) as *mut u8, 8) }
        }
        fn put32(base: u64, off: usize, v: u32) {
            unsafe { std::ptr::copy_nonoverlapping(v.to_le_bytes().as_ptr(), (base + off as u64) as *mut u8, 4) }
        }
        put32(base, 0x40, 24);
        put32(base, 0x44, 1);
        put64(base, 0x48, base + 0x80);
        put64(base, 0x50, base + 0x90);
        put64(base, 0x58, ping as *const () as u64);
        put64(base, 0x00, base + 0x80);
        put64(base, 0x08, cls);
        put64(base, 0x10, base + 0x40);
        put64(base, 0x100, base);
        let sects = vec![Section {
            seg: "__DATA".into(),
            sect: "__objc_catlist".into(),
            addr: base + 0x100,
            size: 8,
        }];
        map_image("obuntu-test-cat", base, base + blob.len() as u64, &sects);
        let obj = unsafe { objc_alloc(cls) };
        assert_eq!(unsafe { msg_send(obj, "catPing", &[]) }, 9);
        objc_release(obj);
    }

    #[test]
    fn method_type_introspection_parses_return_and_arguments() {
        extern "C" fn dummy(_: u64, _: u64) -> u64 { 0 }
        let cls = define_class("ObuntuMethodIntrospect", nsobject(), 0);
        let sel = selector("rectWithArg:block:");
        add_method(cls, "rectWithArg:block:", dummy as *const () as u64, "{CGRect=dddd}32@0:8@\"NSString\"16@?24", false);
        let m = class_getInstanceMethod(cls, sel);
        assert_ne!(m, 0);
        assert_eq!(method_getNumberOfArguments(m), 4);
        let ret = method_copyReturnType(m);
        assert!(!ret.is_null());
        assert_eq!(unsafe { CStr::from_ptr(ret) }.to_str().unwrap(), "{CGRect=dddd}");
        unsafe { free(ret as *mut u8) };
        let a2 = method_copyArgumentType(m, 2);
        assert!(!a2.is_null());
        assert_eq!(unsafe { CStr::from_ptr(a2) }.to_str().unwrap(), "@\"NSString\"");
        unsafe { free(a2 as *mut u8) };
        let a3 = method_copyArgumentType(m, 3);
        assert!(!a3.is_null());
        assert_eq!(unsafe { CStr::from_ptr(a3) }.to_str().unwrap(), "@?");
        unsafe { free(a3 as *mut u8) };
        let mut buf = [0i8; 32];
        method_getReturnType(m, buf.as_mut_ptr(), buf.len());
        assert_eq!(unsafe { CStr::from_ptr(buf.as_ptr()) }.to_str().unwrap(), "{CGRect=dddd}");
        assert!(method_copyArgumentType(m, 9).is_null());
        let desc = method_getDescription(m);
        assert!(!desc.is_null());
        assert_eq!(unsafe { (*desc).name }, sel);
    }
}
