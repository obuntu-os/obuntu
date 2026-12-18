//! A small Mach layer: absolute time, ports, task/host info, and vm_allocate.
//! Enough for programs that ask the kernel about this process, not a full IPC server.

use super::abi::fp;
use std::cell::Cell;
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

extern "C" {
    fn mmap(addr: *mut u8, len: usize, prot: i32, flags: i32, fd: i32, off: i64) -> *mut u8;
    fn munmap(addr: *mut u8, len: usize) -> i32;
    fn clock_gettime(clk: i32, ts: *mut i64) -> i32;
    fn getpid() -> i32;
    fn memfd_create(name: *const i8, flags: u32) -> i32;
    fn ftruncate(fd: i32, length: i64) -> i32;
    fn dup(oldfd: i32) -> i32;
    fn close(fd: i32) -> i32;
}

const KERN_SUCCESS: i32 = 0;
const KERN_INVALID_ADDRESS: i32 = 1;
const KERN_PROTECTION_FAILURE: i32 = 2;
const KERN_INVALID_ARGUMENT: i32 = 4;
const KERN_FAILURE: i32 = 5;
const KERN_INVALID_RIGHT: i32 = 17;
const MACH_SEND_INVALID_DEST: i32 = 0x1000_0003;
const MACH_RCV_TIMED_OUT: i32 = 0x1000_4003;
const MAP_MEM_NAMED_CREATE: i32 = 0x02_0000;

struct MemEntry {
    fd: i32,
    size: u64,
    max_prot: i32, // VM_PROT_READ=1, VM_PROT_WRITE=2, VM_PROT_EXECUTE=4
}

fn mem_entries() -> std::sync::MutexGuard<'static, HashMap<u32, MemEntry>> {
    static M: std::sync::OnceLock<Mutex<HashMap<u32, MemEntry>>> = std::sync::OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn mapped_memfds() -> std::sync::MutexGuard<'static, Vec<(u64, u64, i32)>> {
    static V: std::sync::OnceLock<Mutex<Vec<(u64, u64, i32)>>> = std::sync::OnceLock::new();
    V.get_or_init(|| Mutex::new(Vec::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

pub const TASK_SELF: u32 = 0x103;
const HOST_SELF: u32 = 0x207;

static NEXT_PORT: AtomicU32 = AtomicU32::new(0x1000);

struct Port {
    kind: u8, // 1 task, 2 thread, 3 host, 4 clock, 5 fd, 6 mem
    fd: i32,
    refs: i32,
}

fn ports() -> std::sync::MutexGuard<'static, HashMap<u32, Port>> {
    static P: std::sync::OnceLock<Mutex<HashMap<u32, Port>>> = std::sync::OnceLock::new();
    P.get_or_init(|| {
        let mut m = HashMap::new();
        m.insert(TASK_SELF, Port { kind: 1, fd: -1, refs: 1 });
        m.insert(HOST_SELF, Port { kind: 3, fd: -1, refs: 1 });
        Mutex::new(m)
    })
    .lock()
    .unwrap_or_else(|e| e.into_inner())
}

fn alloc_port(kind: u8, fd: i32) -> u32 {
    let name = NEXT_PORT.fetch_add(1, Ordering::Relaxed);
    ports().insert(name, Port { kind, fd, refs: 1 });
    name
}

pub fn absolute_time() -> u64 {
    let mut ts = [0i64; 2];
    unsafe { clock_gettime(1, ts.as_mut_ptr()) };
    (ts[0] as u64).saturating_mul(1_000_000_000).saturating_add(ts[1] as u64)
}

pub fn continuous_time() -> u64 {
    // Linux CLOCK_BOOTTIME (7) advances across suspend, matching Darwin mach_continuous_time()
    // in our 1:1 nanosecond mach_timebase_info.
    let mut ts = [0i64; 2];
    if unsafe { clock_gettime(7, ts.as_mut_ptr()) } != 0 {
        unsafe { clock_gettime(1, ts.as_mut_ptr()) };
    }
    (ts[0] as u64).saturating_mul(1_000_000_000).saturating_add(ts[1] as u64)
}

extern "C" fn mach_absolute_time() -> u64 {
    absolute_time()
}
extern "C" fn mach_continuous_time() -> u64 {
    continuous_time()
}

pub(crate) extern "C" fn mach_timebase_info(info: *mut u32) -> i32 {
    if info.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    unsafe {
        *info = 1;
        *info.add(1) = 1;
    }
    KERN_SUCCESS
}

pub(crate) extern "C" fn mach_host_self() -> u32 {
    HOST_SELF
}
pub(crate) extern "C" fn mach_thread_self() -> u32 {
    thread_local! { static PORT: Cell<u32> = const { Cell::new(0) }; }
    PORT.with(|c| {
        if c.get() == 0 {
            c.set(alloc_port(2, unsafe { getpid() }));
        }
        c.get()
    })
}

extern "C" fn host_get_clock_service(_host: u32, clock_id: i32, out: *mut u32) -> i32 {
    if out.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    unsafe { *out = alloc_port(4, clock_id) };
    KERN_SUCCESS
}

extern "C" fn clock_get_time(clock: u32, out: *mut u32) -> i32 {
    if out.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    let cal = ports().get(&clock).map(|p| p.fd == 1).unwrap_or(false);
    let mut ts = [0i64; 2];
    unsafe { clock_gettime(if cal { 0 } else { 1 }, ts.as_mut_ptr()) };
    unsafe {
        *out = ts[0] as u32;
        *out.add(1) = ts[1] as u32;
    }
    KERN_SUCCESS
}

fn ncpu() -> i32 {
    std::thread::available_parallelism().map(|n| n.get() as i32).unwrap_or(1)
}

fn meminfo() -> (u64, u64) {
    let text = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let mut total = 0u64;
    let mut avail = 0u64;
    for line in text.lines() {
        let mut it = line.split_whitespace();
        let key = it.next().unwrap_or("");
        let val = it.next().unwrap_or("0").parse::<u64>().unwrap_or(0) * 1024;
        if key.starts_with("MemTotal") { total = val; }
        if key.starts_with("MemAvailable") { avail = val; }
    }
    (total, avail)
}

fn self_mem() -> (u64, u64) {
    let text = std::fs::read_to_string("/proc/self/statm").unwrap_or_default();
    let mut it = text.split_whitespace();
    let virt = it.next().unwrap_or("0").parse::<u64>().unwrap_or(0) * 4096;
    let res = it.next().unwrap_or("0").parse::<u64>().unwrap_or(0) * 4096;
    (virt, res)
}

fn write_count(buf: *mut u8, count: *mut u32, bytes: &[u8]) -> i32 {
    if count.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    let have = unsafe { *count } as usize * 4;
    let n = bytes.len().min(have);
    if !buf.is_null() && n > 0 {
        unsafe { std::ptr::write_bytes(buf, 0, have.min(4096)) };
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), buf, n) };
    }
    unsafe { *count = (n / 4) as u32 };
    KERN_SUCCESS
}

fn put_u32(v: &mut Vec<u8>, x: u32) { v.extend_from_slice(&x.to_le_bytes()); }
fn put_u64(v: &mut Vec<u8>, x: u64) { v.extend_from_slice(&x.to_le_bytes()); }

extern "C" fn host_page_size(_h: u32, out: *mut usize) -> i32 {
    if out.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    unsafe { *out = 4096 };
    KERN_SUCCESS
}

pub(crate) extern "C" fn host_info(_h: u32, flavor: i32, info: *mut u8, count: *mut u32) -> i32 {
    let (total, avail) = meminfo();
    let cpus = ncpu();
    let mut b = Vec::new();
    match flavor {
        1 => {
            // host_basic_info
            for x in [cpus as u32, cpus as u32, (total / 4096) as u32, 0x0100_0007, 3, 0, cpus as u32, cpus as u32, cpus as u32, cpus as u32] {
                put_u32(&mut b, x);
            }
            put_u64(&mut b, total);
        }
        _ => {
            put_u32(&mut b, cpus as u32);
            put_u64(&mut b, total);
            put_u64(&mut b, avail);
        }
    }
    write_count(info, count, &b)
}

extern "C" fn host_statistics(_h: u32, flavor: i32, info: *mut u8, count: *mut u32) -> i32 {
    host_statistics64(_h, flavor, info, count)
}

extern "C" fn host_statistics64(_h: u32, _flavor: i32, info: *mut u8, count: *mut u32) -> i32 {
    let (total, avail) = meminfo();
    let pages = |b: u64| (b / 4096) as u32;
    let mut b = Vec::new();
    put_u32(&mut b, pages(avail)); // free
    put_u32(&mut b, pages(total.saturating_sub(avail)) / 2); // active
    put_u32(&mut b, pages(total.saturating_sub(avail)) / 2); // inactive
    put_u32(&mut b, pages(total / 20)); // wired
    for _ in 0..12 {
        put_u32(&mut b, 0);
    }
    write_count(info, count, &b)
}

extern "C" fn host_processor_info(_h: u32, _flavor: i32, out_count: *mut u32, arr: *mut *mut u32, cpu_count: *mut u32) -> i32 {
    let n = ncpu().max(1) as u32;
    let bytes = (n as usize) * 16;
    let mem = unsafe { mmap(std::ptr::null_mut(), bytes.max(4096), 3, 0x22, -1, 0) };
    if mem as isize == -1 {
        return KERN_FAILURE;
    }
    if !out_count.is_null() { unsafe { *out_count = n } };
    if !cpu_count.is_null() { unsafe { *cpu_count = n } };
    if !arr.is_null() { unsafe { *arr = mem as *mut u32 } };
    KERN_SUCCESS
}

fn task_vm(info: *mut u8, count: *mut u32) -> i32 {
    let (virt, res) = self_mem();
    let mut b = vec![0u8; 256];
    b[0..8].copy_from_slice(&virt.to_le_bytes());
    b[12..16].copy_from_slice(&4096u32.to_le_bytes());
    b[16..24].copy_from_slice(&res.to_le_bytes());
    b[144..152].copy_from_slice(&res.to_le_bytes()); // phys_footprint
    write_count(info, count, &b)
}

#[repr(C)]
struct DyldImageInfo {
    image_load_address: u64,
    image_file_path: u64,
    image_file_mod_date: usize,
}

#[repr(C)]
struct DyldAllImageInfos {
    version: u32,
    info_array_count: u32,
    info_array: u64,
    notification: u64,
    process_detached_from_shared_region: u8,
    lib_system_initialized: u8,
    _pad: [u8; 6],
    dyld_image_load_address: u64,
    jit_info: u64,
    dyld_version: u64,
    error_message: u64,
    termination_flags: u64,
    core_symbolication_shm_page: u64,
    system_order_flag: u64,
    uuid_array_count: u64,
    uuid_array: u64,
    dyld_all_image_infos_address: u64,
    initial_image_count: u64,
    error_kind: u64,
    error_client_of_dylib_path: u64,
    error_target_dylib_path: u64,
    error_symbol: u64,
    shared_cache_slide: u64,
    shared_cache_uuid: [u8; 16],
    shared_cache_base_address: u64,
    info_array_change_timestamp: u64,
    dyld_path: u64,
    notify_ports: [u32; 8],
    reserved: [u64; 7],
    shared_cache_fs_id: u64,
    shared_cache_fs_obj_id: u64,
    compact_dyld_image_info_addr: u64,
    compact_dyld_image_info_size: usize,
    platform: u32,
    aot_info_count: u32,
    aot_info_array: u64,
    aot_info_array_change_timestamp: u64,
    aot_shared_cache_base_address: u64,
    aot_shared_cache_uuid: [u8; 16],
}

#[repr(C)]
struct DyldMachHeader64 {
    magic: u32,
    cputype: u32,
    cpusubtype: u32,
    filetype: u32,
    ncmds: u32,
    sizeofcmds: u32,
    flags: u32,
    reserved: u32,
}

static DYLD_HEADER_ARM64: DyldMachHeader64 = DyldMachHeader64 {
    magic: 0xfeed_facf,
    cputype: 0x0100_000c, // CPU_TYPE_ARM64
    cpusubtype: 0,
    filetype: 7, // MH_DYLINKER
    ncmds: 0,
    sizeofcmds: 0,
    flags: 0,
    reserved: 0,
};

static DYLD_HEADER_X86_64: DyldMachHeader64 = DyldMachHeader64 {
    magic: 0xfeed_facf,
    cputype: 0x0100_0007, // CPU_TYPE_X86_64
    cpusubtype: 3,
    filetype: 7, // MH_DYLINKER
    ncmds: 0,
    sizeofcmds: 0,
    flags: 0,
    reserved: 0,
};

fn dyld_all_image_infos_ptr() -> (u64, u64) {
    static LOCK: std::sync::Mutex<Option<(Box<DyldAllImageInfos>, usize)>> = std::sync::Mutex::new(None);
    let mut guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let n = crate::loader::dyld_count();
    let dyld_hdr = if crate::loader::is_arm64() {
        &DYLD_HEADER_ARM64 as *const DyldMachHeader64 as u64
    } else {
        &DYLD_HEADER_X86_64 as *const DyldMachHeader64 as u64
    };
    let entry = guard.get_or_insert_with(|| {
        let mut b = Box::new(DyldAllImageInfos {
            version: 17,
            info_array_count: 0,
            info_array: 0,
            notification: 0,
            process_detached_from_shared_region: 1,
            lib_system_initialized: 1,
            _pad: [0; 6],
            dyld_image_load_address: dyld_hdr,
            jit_info: 0,
            dyld_version: c"1165.3".as_ptr() as u64,
            error_message: 0,
            termination_flags: 0,
            core_symbolication_shm_page: 0,
            system_order_flag: 0,
            uuid_array_count: 0,
            uuid_array: 0,
            dyld_all_image_infos_address: 0,
            initial_image_count: 0,
            error_kind: 0,
            error_client_of_dylib_path: 0,
            error_target_dylib_path: 0,
            error_symbol: 0,
            shared_cache_slide: 0,
            shared_cache_uuid: [0; 16],
            shared_cache_base_address: 0,
            info_array_change_timestamp: 0,
            dyld_path: c"/usr/lib/dyld".as_ptr() as u64,
            notify_ports: [0; 8],
            reserved: [0; 7],
            shared_cache_fs_id: 0,
            shared_cache_fs_obj_id: 0,
            compact_dyld_image_info_addr: 0,
            compact_dyld_image_info_size: 0,
            platform: 1, // PLATFORM_MACOS
            aot_info_count: 0,
            aot_info_array: 0,
            aot_info_array_change_timestamp: 0,
            aot_shared_cache_base_address: 0,
            aot_shared_cache_uuid: [0; 16],
        });
        let self_ptr = &*b as *const DyldAllImageInfos as u64;
        b.dyld_all_image_infos_address = self_ptr;
        (b, usize::MAX)
    });
    if entry.1 != n as usize {
        let mut arr = Vec::with_capacity(n as usize);
        for i in 0..n {
            arr.push(DyldImageInfo {
                image_load_address: crate::loader::dyld_header(i),
                image_file_path: crate::loader::dyld_name(i) as u64,
                image_file_mod_date: 0,
            });
        }
        // Keep previous snapshots alive so concurrent readers walking info_array never UAF.
        let arr_ptr = if arr.is_empty() {
            0
        } else {
            Box::leak(arr.into_boxed_slice()).as_ptr() as u64
        };
        entry.1 = n as usize;
        entry.0.info_array = arr_ptr;
        entry.0.info_array_count = n;
        entry.0.initial_image_count = n as u64;
        entry.0.info_array_change_timestamp = absolute_time();
    }
    let ptr = &*entry.0 as *const DyldAllImageInfos as u64;
    (ptr, std::mem::size_of::<DyldAllImageInfos>() as u64)
}

pub(crate) extern "C" fn task_info(_t: u32, flavor: i32, info: *mut u8, count: *mut u32) -> i32 {
    match flavor {
        17 => {
            // TASK_DYLD_INFO
            let (addr, size) = dyld_all_image_infos_ptr();
            let mut b = Vec::with_capacity(20);
            put_u64(&mut b, addr);
            put_u64(&mut b, size);
            b.extend_from_slice(&1i32.to_le_bytes()); // TASK_DYLD_ALL_IMAGE_INFO_64
            write_count(info, count, &b)
        }
        19 => {
            // TASK_EXTMOD_INFO (64 bytes = 16 natural_t):
            //   unsigned char task_uuid[16];
            //   vm_extmod_statistics_data_t extmod_statistics (6 x i64 = 48 bytes, all 0 = no external tampering).
            let mut b = [0u8; 64];
            let pid = unsafe { getpid() } as u64;
            b[0..8].copy_from_slice(&0x4f42_554e_5455_4d41u64.to_le_bytes());
            b[8..16].copy_from_slice(&(pid ^ 0x9e37_79b9_7f4a_7c15u64).to_le_bytes());
            write_count(info, count, &b)
        }
        20 | 5 | 6 | 22 | 23 => task_vm(info, count),
        _ => {
            let (virt, res) = self_mem();
            let mut b = Vec::new();
            put_u64(&mut b, virt);
            put_u64(&mut b, res);
            write_count(info, count, &b)
        }
    }
}

extern "C" fn task_threads(_t: u32, thr: *mut *mut u32, count: *mut u32) -> i32 {
    let mem = unsafe { mmap(std::ptr::null_mut(), 4096, 3, 0x22, -1, 0) } as *mut u32;
    if mem as isize == -1 {
        return KERN_FAILURE;
    }
    unsafe {
        *mem = mach_thread_self();
        if !thr.is_null() { *thr = mem; }
        if !count.is_null() { *count = 1; }
    }
    KERN_SUCCESS
}

extern "C" fn thread_info(_t: u32, _flavor: i32, info: *mut u8, count: *mut u32) -> i32 {
    let mut b = vec![0u8; 64];
    b[20..24].copy_from_slice(&1u32.to_le_bytes()); // running
    write_count(info, count, &b)
}

static STATE_CAPTURE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
static STATE_CAPTURE_DONE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static mut STATE_CAPTURE_BUF: [u64; 21] = [0; 21];

extern "C" fn capture_state_handler(_sig: i32, _info: *const u8, ctx: *const u8) {
    if !ctx.is_null() {
        unsafe {
            let g = ctx.add(40) as *const u64;
            let buf = std::ptr::addr_of_mut!(STATE_CAPTURE_BUF) as *mut u64;
            // Darwin x86_thread_state64_t order: rax, rbx, rcx, rdx, rdi, rsi, rbp, rsp, r8..r15, rip, rflags, cs, fs, gs
            *buf.add(0) = *g.add(13); // rax
            *buf.add(1) = *g.add(11); // rbx
            *buf.add(2) = *g.add(14); // rcx
            *buf.add(3) = *g.add(12); // rdx
            *buf.add(4) = *g.add(8);  // rdi
            *buf.add(5) = *g.add(9);  // rsi
            *buf.add(6) = *g.add(10); // rbp
            *buf.add(7) = *g.add(15); // rsp
            for i in 0..8 {
                *buf.add(8 + i) = *g.add(i); // r8..r15
            }
            *buf.add(16) = *g.add(16); // rip
            *buf.add(17) = *g.add(17); // rflags
            let csgsfs = *g.add(18);
            *buf.add(18) = csgsfs & 0xffff; // cs
            *buf.add(19) = (csgsfs >> 32) & 0xffff; // fs
            *buf.add(20) = (csgsfs >> 16) & 0xffff; // gs
        }
    }
    STATE_CAPTURE_DONE.store(1, std::sync::atomic::Ordering::Release);
}

fn ensure_capture_handler() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        extern "C" {
            fn sigaction(sig: i32, act: *const u8, old: *mut u8) -> i32;
        }
        let mut act = [0u8; 152];
        act[..8].copy_from_slice(&(capture_state_handler as usize as u64).to_le_bytes());
        let flags: u32 = 0x4 | 0x1000_0000; // SA_SIGINFO | SA_RESTART
        act[136..140].copy_from_slice(&flags.to_le_bytes());
        unsafe { sigaction(38, act.as_ptr(), std::ptr::null_mut()) }; // SIGRTMIN + 4
    });
}

extern "C" fn thread_get_state(t: u32, flavor: i32, state: *mut u8, count: *mut u32) -> i32 {
    if count.is_null() || state.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    // x86_THREAD_STATE64 = 4 (42 u32s = 168 bytes)
    if flavor != 4 {
        return KERN_FAILURE;
    }
    let avail = unsafe { *count } as usize;
    if avail < 42 {
        return KERN_INVALID_ARGUMENT;
    }
    let me = mach_thread_self();
    let mut regs = [0u64; 21];
    if t == me {
        let (rsp, rbp, rip): (u64, u64, u64);
        unsafe {
            std::arch::asm!(
                "mov {rsp_o}, rsp",
                "mov {rbp_o}, rbp",
                "lea {rip_o}, [rip]",
                rsp_o = out(reg) rsp,
                rbp_o = out(reg) rbp,
                rip_o = out(reg) rip,
            );
        }
        regs[6] = rbp;
        regs[7] = rsp;
        regs[16] = rip;
    } else {
        if t == 0 {
            return KERN_INVALID_ARGUMENT;
        }
        ensure_capture_handler();
        let _guard = STATE_CAPTURE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        STATE_CAPTURE_DONE.store(0, std::sync::atomic::Ordering::Release);
        extern "C" { fn syscall(n: i64, ...) -> i64; }
        let pid = unsafe { syscall(39) } as i32; // SYS_getpid
        // SYS_tgkill = 234, signal 38 (SIGRTMIN + 4)
        let rc = unsafe { syscall(234, pid as i64, t as i64, 38i64) };
        if rc < 0 {
            return KERN_FAILURE;
        }
        let mut ok = false;
        for _ in 0..500 {
            if STATE_CAPTURE_DONE.load(std::sync::atomic::Ordering::Acquire) != 0 {
                ok = true;
                break;
            }
            std::thread::yield_now();
        }
        if !ok {
            return KERN_FAILURE;
        }
        unsafe {
            let buf = std::ptr::addr_of!(STATE_CAPTURE_BUF) as *const u64;
            std::ptr::copy_nonoverlapping(buf, regs.as_mut_ptr(), 21);
        }
    }
    unsafe {
        std::ptr::copy_nonoverlapping(regs.as_ptr() as *const u8, state, 168);
        *count = 42;
    }
    KERN_SUCCESS
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ExceptionPort {
    pub mask: u32,
    pub port: u32,
    pub behavior: u32,
    pub flavor: i32,
}

fn exc_ports() -> std::sync::MutexGuard<'static, Vec<ExceptionPort>> {
    static E: std::sync::OnceLock<Mutex<Vec<ExceptionPort>>> = std::sync::OnceLock::new();
    E.get_or_init(|| {
        // On macOS, Crashpad / launchd / ReportCrash installs an exception port covering
        // crash & hardware exception masks so task_get_exception_ports returns >= 1 entry
        // and matches raw XNU mach_msg2_trap (MIG 3414/3614).
        let default_port = super::ipc::allocate(1).unwrap_or_else(|_| alloc_port(1, -1));
        // EXC_MASK_BAD_ACCESS (2) | EXC_MASK_BAD_INSTRUCTION (4) | EXC_MASK_ARITHMETIC (8) |
        // EXC_MASK_SOFTWARE (32) | EXC_MASK_BREAKPOINT (64) | EXC_MASK_CRASH (1024)
        let default_mask = 0x046eu32;
        Mutex::new(vec![ExceptionPort {
            mask: default_mask,
            port: default_port,
            behavior: 0x8000_0003, // EXCEPTION_STATE_IDENTITY | MACH_EXCEPTION_CODES
            flavor: 4,             // x86_THREAD_STATE64
        }])
    })
    .lock()
    .unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn get_exception_ports(mask: u32) -> Vec<ExceptionPort> {
    let g = exc_ports();
    let mut out = Vec::new();
    for ep in g.iter() {
        let overlap = ep.mask & mask;
        if overlap != 0 && ep.port != 0 {
            out.push(ExceptionPort { mask: overlap, ..*ep });
        }
    }
    out
}

fn set_exception_ports_inner(mask: u32, new_port: u32, behavior: u32, flavor: i32) {
    let mut g = exc_ports();
    // Clear overlapping bits from existing entries.
    for ep in g.iter_mut() {
        ep.mask &= !mask;
    }
    g.retain(|ep| ep.mask != 0 && ep.port != 0);
    if mask != 0 && new_port != 0 {
        // Coalesce with an existing entry that shares (port, behavior, flavor), as XNU does.
        if let Some(existing) = g.iter_mut().find(|e| e.port == new_port && e.behavior == behavior && e.flavor == flavor) {
            existing.mask |= mask;
        } else if g.len() < 32 {
            g.push(ExceptionPort { mask, port: new_port, behavior, flavor });
        }
    }
}

extern "C" fn task_get_exception_ports(
    _task: u32,
    mask: u32,
    masks: *mut u32,
    count: *mut u32,
    handlers: *mut u32,
    behaviors: *mut u32,
    flavors: *mut i32,
) -> i32 {
    if count.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    let cap = unsafe { *count } as usize;
    let eps = get_exception_ports(mask);
    let n = eps.len().min(cap).min(32);
    unsafe {
        for (i, ep) in eps.iter().take(n).enumerate() {
            if !masks.is_null() { *masks.add(i) = ep.mask; }
            if !handlers.is_null() { *handlers.add(i) = ep.port; }
            if !behaviors.is_null() { *behaviors.add(i) = ep.behavior; }
            if !flavors.is_null() { *flavors.add(i) = ep.flavor; }
        }
        *count = n as u32;
    }
    KERN_SUCCESS
}

extern "C" fn task_set_exception_ports(
    _task: u32,
    mask: u32,
    new_port: u32,
    behavior: u32,
    flavor: i32,
) -> i32 {
    set_exception_ports_inner(mask, new_port, behavior, flavor);
    KERN_SUCCESS
}

extern "C" fn task_swap_exception_ports(
    task: u32,
    mask: u32,
    new_port: u32,
    behavior: u32,
    flavor: i32,
    masks: *mut u32,
    count: *mut u32,
    handlers: *mut u32,
    behaviors: *mut u32,
    flavors: *mut i32,
) -> i32 {
    let rc = task_get_exception_ports(task, mask, masks, count, handlers, behaviors, flavors);
    if rc == KERN_SUCCESS {
        set_exception_ports_inner(mask, new_port, behavior, flavor);
    }
    rc
}

pub(crate) extern "C" fn mach_port_allocate(_task: u32, right: i32, name: *mut u32) -> i32 {
    if name.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    match super::ipc::allocate(right) {
        Ok(n) => {
            unsafe { *name = n };
            KERN_SUCCESS
        }
        Err(e) => e,
    }
}

const MPO_QLIMIT: u32 = 0x02;
const MPO_INSERT_SEND_RIGHT: u32 = 0x10;
const MACH_MSG_TYPE_MAKE_SEND: u32 = 20;

pub(crate) extern "C" fn mach_port_construct(t: u32, opts: *const u8, _ctx: u64, name: *mut u32) -> i32 {
    let kr = mach_port_allocate(t, 1, name);
    if kr != KERN_SUCCESS {
        return kr;
    }
    if !opts.is_null() {
        let flags = unsafe { *(opts as *const u32) };
        let n = unsafe { *name };
        if flags & MPO_QLIMIT != 0 {
            let qlim = unsafe { *(opts.add(4) as *const u32) };
            if qlim > 0 {
                let _ = super::ipc::set_qlimit(n, qlim);
            }
        }
        if flags & MPO_INSERT_SEND_RIGHT != 0 {
            let r = super::ipc::insert_right(n, n, MACH_MSG_TYPE_MAKE_SEND);
            if r != KERN_SUCCESS {
                let _ = super::ipc::deallocate(n);
                return r;
            }
        }
    }
    KERN_SUCCESS
}

pub(crate) extern "C" fn mach_port_destruct(_t: u32, name: u32, srdelta: i32, _guard: u64) -> i32 {
    if super::ipc::is_ipc_name(name) {
        if srdelta != 0 {
            let r = super::ipc::mod_refs(name, super::ipc::MACH_PORT_RIGHT_SEND, srdelta);
            if r != KERN_SUCCESS {
                return r;
            }
        }
        return super::ipc::mod_refs(name, super::ipc::MACH_PORT_RIGHT_RECEIVE, -1);
    }
    mach_port_deallocate(_t, name)
}

pub(crate) extern "C" fn mach_port_deallocate(_t: u32, name: u32) -> i32 {
    if super::ipc::is_ipc_name(name) {
        return super::ipc::deallocate(name);
    }
    let mut p = ports();
    if let Some(port) = p.get_mut(&name) {
        port.refs -= 1;
        if port.refs <= 0 && name != TASK_SELF && name != HOST_SELF {
            if port.kind == 5 && port.fd >= 0 {
                unsafe { close(port.fd) };
            }
            if port.kind == 6 {
                if let Some(me) = mem_entries().remove(&name) {
                    if me.fd >= 0 {
                        unsafe { close(me.fd) };
                    }
                }
            }
            p.remove(&name);
        }
    }
    KERN_SUCCESS
}

pub(crate) extern "C" fn mach_port_mod_refs(_t: u32, name: u32, right: i32, delta: i32) -> i32 {
    if super::ipc::is_ipc_name(name) {
        return super::ipc::mod_refs(name, right, delta);
    }
    if let Some(port) = ports().get_mut(&name) {
        port.refs += delta;
    }
    KERN_SUCCESS
}

pub(crate) extern "C" fn mach_port_insert_right(_t: u32, name: u32, poly: u32, disp: u32) -> i32 {
    if super::ipc::is_ipc_name(name) || super::ipc::is_ipc_name(poly) {
        super::ipc::insert_right(name, poly, disp)
    } else {
        15
    }
}
pub(crate) extern "C" fn mach_port_insert_member(_t: u32, name: u32, set: u32) -> i32 {
    super::ipc::insert_member(name, set)
}
pub(crate) extern "C" fn mach_port_extract_member(_t: u32, name: u32, set: u32) -> i32 {
    super::ipc::extract_member(name, set)
}
extern "C" fn mach_port_move_member(_t: u32, name: u32, after: u32) -> i32 {
    if after == 0 {
        0
    } else {
        super::ipc::insert_member(name, after)
    }
}
extern "C" fn mach_port_get_refs(_t: u32, name: u32, right: i32, refs: *mut u32) -> i32 {
    if refs.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    match super::ipc::get_refs(name, right) {
        Ok(n) => {
            unsafe { *refs = n };
            KERN_SUCCESS
        }
        Err(e) => e,
    }
}
extern "C" fn mach_port_extract_right(_t: u32, name: u32, right: i32, out: *mut u32, typ: *mut u32) -> i32 {
    if super::ipc::is_ipc_name(name) {
        return match super::ipc::extract_right(name, right as u32) {
            Ok((n, ty)) => {
                if !out.is_null() { unsafe { *out = n } };
                if !typ.is_null() { unsafe { *typ = ty } };
                KERN_SUCCESS
            }
            Err(e) => e,
        };
    }
    if !out.is_null() { unsafe { *out = name } };
    if !typ.is_null() { unsafe { *typ = 17 } };
    KERN_SUCCESS
}
extern "C" fn mach_port_request_notification(_t: u32, name: u32, id: i32, sync: u32, notify: u32, poly: u32, prev: *mut u32) -> i32 {
    if !prev.is_null() {
        unsafe { *prev = 0 };
    }
    if !super::ipc::is_ipc_name(name) && name != 0 {
        return KERN_SUCCESS;
    }
    super::ipc::request_notification(name, id, sync, notify, poly)
}
extern "C" fn mach_port_set_attributes(_t: u32, n: u32, flavor: i32, info: *const u32, count: u32) -> i32 {
    if flavor == 1 && !info.is_null() && count >= 1 && super::ipc::is_ipc_name(n) {
        let qlim = unsafe { *info };
        if qlim > 0 {
            return super::ipc::set_qlimit(n, qlim);
        }
    }
    KERN_SUCCESS
}
extern "C" fn mach_port_peek(_t: u32, name: u32, _tr: *mut u32, count: *mut u32, msg_size: *mut u32, msg_id: *mut u32) -> i32 {
    match super::ipc::peek(name) {
        Ok((n, id, sz)) => {
            if !count.is_null() { unsafe { *count = n } };
            if !msg_size.is_null() { unsafe { *msg_size = sz } };
            if !msg_id.is_null() { unsafe { *msg_id = id as u32 } };
            KERN_SUCCESS
        }
        Err(e) => e,
    }
}

extern "C" fn mach_msg(header: *mut u8, option: i32, send: u32, rcv: u32, rcv_name: u32, timeout: u32, notify: u32) -> i32 {
    super::ipc::mach_msg(header, option, send, rcv, rcv_name, timeout, notify)
}
extern "C" fn mach_msg_send(header: *mut u8) -> i32 { mach_msg(header, 1, 0, 0, 0, 0, 0) }
extern "C" fn mach_msg_destroy(h: *mut u8) { super::ipc::mach_msg_destroy(h); }
extern "C" fn voucher_mach_msg_set(_h: *mut u8) -> i32 { 0 }

extern "C" fn mach_error_string(code: i32) -> *const u8 {
    let s: &'static [u8] = if code == 0 { b"success\0" } else { b"mach error\0" };
    s.as_ptr()
}

const MAP_FIXED: i32 = 0x10;
const MAP_FIXED_NOREPLACE: i32 = 0x10_0000;
const VM_FLAGS_ANYWHERE: i32 = 0x0001;
const VM_FLAGS_OVERWRITE: i32 = 0x4000;
const KERN_NO_SPACE: i32 = 3;

const MADV_DONTDUMP: i32 = 16;

fn maybe_mark_dontdump(p: *mut u8, size: usize, prot: i32) {
    // Large anonymous/guard reservations (Chromium PartitionAlloc, V8 pointer cages)
    // can be 16+ GB virtual; mark MADV_DONTDUMP so any crash produces a fast, compact coredump.
    if !p.is_null() && p as isize != -1 && (prot == 0 || size >= (64 << 20)) {
        extern "C" { fn madvise(addr: *mut std::ffi::c_void, len: usize, advice: i32) -> i32; }
        unsafe { madvise(p as *mut std::ffi::c_void, size, MADV_DONTDUMP) };
    }
}

fn map_anon_flags(size: usize, hint: *mut u8, vm_flags: i32) -> *mut u8 {
    let fixed_bit = if hint.is_null() {
        0
    } else if (vm_flags & VM_FLAGS_OVERWRITE) != 0 {
        MAP_FIXED
    } else {
        MAP_FIXED_NOREPLACE
    };
    let p = unsafe { mmap(hint, size, 3, 0x22 | fixed_bit, -1, 0) }; // macOS vm_allocate: read/write, never execute
    maybe_mark_dontdump(p, size, 3);
    p
}

fn map_anon(size: usize, fixed: *mut u8) -> *mut u8 {
    map_anon_flags(size, fixed, 0)
}

extern "C" fn vm_allocate(_t: u32, addr: *mut u64, size: u64, flags: i32) -> i32 {
    if addr.is_null() || size == 0 {
        return KERN_INVALID_ARGUMENT;
    }
    let hint = if (flags & VM_FLAGS_ANYWHERE) == 0 { unsafe { *addr } } else { 0u64 };
    let p = map_anon_flags(size as usize, hint as *mut u8, flags);
    if p as isize == -1 {
        return if hint != 0 { KERN_NO_SPACE } else { KERN_FAILURE };
    }
    unsafe { *addr = p as u64 };
    KERN_SUCCESS
}

extern "C" fn vm_deallocate(_t: u32, addr: u64, size: u64) -> i32 {
    if addr == 0 || size == 0 {
        return KERN_SUCCESS;
    }
    // Never unmap a loaded Mach-O image segment via stray vm_deallocate.
    if crate::loader::segment_prot(addr).is_some() {
        return KERN_SUCCESS;
    }
    mapped_memfds().retain(|&(a, _, _)| a != addr);
    unsafe { munmap(addr as *mut u8, size as usize) };
    KERN_SUCCESS
}

extern "C" fn vm_map(_t: u32, addr: *mut u64, size: u64, _mask: u64, flags: i32, obj: u32, off: u64, copy: i32, cur: i32, max: i32, _inh: i32) -> i32 {
    if addr.is_null() || size == 0 {
        return KERN_INVALID_ARGUMENT;
    }
    let hint = if (flags & VM_FLAGS_ANYWHERE) == 0 { unsafe { *addr as *mut u8 } } else { std::ptr::null_mut() };
    let fixed_bit = if hint.is_null() {
        0
    } else if (flags & VM_FLAGS_OVERWRITE) != 0 && crate::loader::segment_prot(hint as u64).is_none() {
        MAP_FIXED
    } else {
        MAP_FIXED_NOREPLACE
    };
    if obj != 0 {
        let mut entry = {
            let m = mem_entries();
            m.get(&obj).map(|e| (e.fd, e.size, e.max_prot))
        };
        if entry.is_none() && super::ipc::is_ipc_name(obj) {
            if let Ok((fd, esize, max_prot)) = super::ipc::get_mem_entry(obj) {
                mem_entries().insert(obj, MemEntry { fd, size: esize, max_prot });
                entry = Some((fd, esize, max_prot));
            }
        }
        if let Some((fd, esize, max_prot)) = entry {
            let req_cur = cur & 7;
            let req_max = max & 7;
            if (req_cur & !max_prot) != 0 || (req_max & !max_prot) != 0 {
                return KERN_INVALID_RIGHT;
            }
            let _ = esize;
            let linux_prot = (req_cur & 3).max(1); // never PROT_EXEC (W^X)
            let mflags = (if copy != 0 { 0x02 } else { 0x01 }) | fixed_bit; // MAP_PRIVATE / MAP_SHARED
            let p = unsafe { mmap(hint, size as usize, linux_prot, mflags, fd, off as i64) };
            if p as isize == -1 {
                return if !hint.is_null() { KERN_NO_SPACE } else { KERN_FAILURE };
            }
            if copy == 0 {
                let mut mv = mapped_memfds();
                if mv.len() > 4096 { mv.drain(..2048); }
                mv.push((p as u64, size, fd));
            }
            unsafe { *addr = p as u64 };
            return KERN_SUCCESS;
        }
    }
    let linux_prot = if cur == 0 { 3 } else { cur & 3 };
    let mflags = 0x22 | fixed_bit;
    let p = unsafe { mmap(hint, size as usize, linux_prot, mflags, -1, 0) };
    if p as isize == -1 {
        return if !hint.is_null() { KERN_NO_SPACE } else { KERN_FAILURE };
    }
    maybe_mark_dontdump(p, size as usize, linux_prot);
    unsafe { *addr = p as u64 };
    KERN_SUCCESS
}

pub(crate) extern "C" fn mach_vm_allocate(t: u32, addr: *mut u64, size: u64, flags: i32) -> i32 {
    vm_allocate(t, addr, size, flags)
}
pub(crate) extern "C" fn mach_vm_deallocate(t: u32, addr: u64, size: u64) -> i32 {
    vm_deallocate(t, addr, size)
}
pub(crate) extern "C" fn mach_vm_protect(_t: u32, addr: u64, size: u64, set_max: i32, new_prot: i32) -> i32 {
    if set_max != 0 {
        return KERN_SUCCESS;
    }
    extern "C" { fn mprotect(addr: *mut std::ffi::c_void, len: usize, prot: i32) -> i32; }
    let mut lp = 0;
    if new_prot & 1 != 0 { lp |= 1; }
    if new_prot & 2 != 0 { lp |= 2; }
    if new_prot & 4 != 0 { lp |= 4; }
    let page = addr & !4095;
    let len = (((addr + size).saturating_sub(page) + 4095) & !4095) as usize;
    if std::env::var_os("OBUNTU_MAC_DEBUG").is_some() {
        eprintln!("obuntu-mac: mach_vm_protect({addr:#x}, {size:#x}, prot={new_prot:#x}) -> {lp:#x}");
    }
    if unsafe { mprotect(page as *mut std::ffi::c_void, len, lp) } == 0 {
        KERN_SUCCESS
    } else {
        KERN_INVALID_ADDRESS
    }
}
extern "C" fn mach_vm_copy(t: u32, src: u64, count: u64, dst: u64) -> i32 {
    let mut out = 0u64;
    mach_vm_read_overwrite(t, src, count, dst, &mut out)
}
extern "C" fn mach_vm_inherit(_t: u32, _addr: u64, _size: u64, _inh: u32) -> i32 { KERN_SUCCESS }
extern "C" fn mach_vm_behavior_set(_t: u32, _addr: u64, _size: u64, _beh: i32) -> i32 { KERN_SUCCESS }

pub(crate) extern "C" fn mach_vm_map(t: u32, addr: *mut u64, size: u64, mask: u64, flags: i32, obj: u32, off: u64, copy: i32, cur: i32, max: i32, inh: i32) -> i32 {
    vm_map(t, addr, size, mask, flags, obj, off, copy, cur, max, inh)
}

extern "C" fn mach_vm_read_overwrite(_t: u32, addr: u64, size: u64, data: u64, outsize: *mut u64) -> i32 {
    if size == 0 {
        if !outsize.is_null() {
            unsafe { *outsize = 0 };
        }
        return KERN_SUCCESS;
    }
    if size > 64 << 20 || data == 0 {
        return KERN_INVALID_ARGUMENT;
    }
    #[repr(C)]
    struct IoVec {
        base: *mut std::ffi::c_void,
        len: usize,
    }
    extern "C" {
        fn getpid() -> i32;
        fn process_vm_readv(pid: i32, local: *const IoVec, liovcnt: usize, remote: *const IoVec, riovcnt: usize, flags: usize) -> isize;
    }
    let local = IoVec { base: data as *mut std::ffi::c_void, len: size as usize };
    let remote = IoVec { base: addr as *mut std::ffi::c_void, len: size as usize };
    let n = unsafe { process_vm_readv(getpid(), &local, 1, &remote, 1, 0) };
    if n < 0 {
        if !outsize.is_null() {
            unsafe { *outsize = 0 };
        }
        return KERN_INVALID_ADDRESS;
    }
    if !outsize.is_null() {
        unsafe { *outsize = n as u64 };
    }
    KERN_SUCCESS
}

extern "C" fn vm_read_overwrite_32(t: u32, addr: u64, size: u64, data: u64, outsize: *mut u64) -> i32 {
    mach_vm_read_overwrite(t, addr, size, data, outsize)
}

extern "C" fn mach_vm_read(_t: u32, addr: u64, size: u64, data: *mut u64, count: *mut u32) -> i32 {
    if size > 64 << 20 {
        return KERN_INVALID_ARGUMENT;
    }
    let mem = map_anon(size as usize, std::ptr::null_mut());
    if mem as isize == -1 {
        return KERN_FAILURE;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(addr as *const u8, mem, size as usize);
        if !data.is_null() { *data = mem as u64; }
        if !count.is_null() { *count = size as u32; }
    }
    KERN_SUCCESS
}

/// Walk `/proc/self/maps` the way `vm_region_64` walks a task's address space.
/// The first region that ends after `*addr` is reported. Past the last mapping
/// the call returns `KERN_INVALID_ADDRESS`, which is how a walk finishes.
pub fn region_at(addr: *mut u64, size: *mut u64, info: *mut u8, count: *mut u32, obj: *mut u32) -> i32 {
    if addr.is_null() || size.is_null() {
        return KERN_INVALID_ADDRESS;
    }
    let want = unsafe { *addr };
    let text = std::fs::read_to_string("/proc/self/maps").unwrap_or_default();
    for line in text.lines() {
        let mut it = line.split_whitespace();
        let Some(range) = it.next() else { continue };
        let Some((a, b)) = range.split_once('-') else { continue };
        let Ok(start) = u64::from_str_radix(a, 16) else { continue };
        let Ok(end) = u64::from_str_radix(b, 16) else { continue };
        if end <= want || end <= start {
            continue;
        }
        let perm = it.next().unwrap_or("");
        let mut prot = 0i32;
        if perm.contains('r') { prot |= 1; }
        if perm.contains('w') { prot |= 2; }
        if perm.contains('x') { prot |= 4; }
        let mut raw = [0u8; 40];
        raw[0..4].copy_from_slice(&prot.to_le_bytes());
        raw[4..8].copy_from_slice(&prot.to_le_bytes());
        unsafe {
            *addr = start;
            *size = end - start;
            if !obj.is_null() { *obj = 0; }
            if !info.is_null() && !count.is_null() && *count > 0 {
                let n = (*count as usize * 4).min(raw.len());
                std::ptr::copy_nonoverlapping(raw.as_ptr(), info, n);
                *count = (n / 4) as u32;
            }
        }
        return KERN_SUCCESS;
    }
    KERN_INVALID_ADDRESS
}

pub(crate) extern "C" fn mach_vm_region(_t: u32, addr: *mut u64, size: *mut u64, _flavor: i32, info: *mut u8, count: *mut u32, obj: *mut u32) -> i32 {
    region_at(addr, size, info, count, obj)
}
pub(crate) extern "C" fn mach_vm_region_recurse(t: u32, addr: *mut u64, size: *mut u64, _nest: *mut u32, info: *mut u8, count: *mut u32) -> i32 {
    mach_vm_region(t, addr, size, 0, info, count, std::ptr::null_mut())
}
extern "C" fn mach_vm_remap(_t: u32, addr: *mut u64, size: u64, _mask: u64, flags: i32, _src: u32, saddr: u64, _copy: i32, cur: *mut i32, max: *mut i32, _inh: i32) -> i32 {
    let kr = vm_allocate(_t, addr, size, flags);
    if kr != KERN_SUCCESS { return kr; }
    if saddr != 0 && !addr.is_null() {
        unsafe { std::ptr::copy_nonoverlapping(saddr as *const u8, *addr as *mut u8, size as usize) };
    }
    if !cur.is_null() { unsafe { *cur = 3 }; }
    if !max.is_null() { unsafe { *max = 3 }; }
    KERN_SUCCESS
}
extern "C" fn mach_vm_purgable_control(_t: u32, _a: u64, _c: i32, _s: *mut i32) -> i32 { KERN_SUCCESS }
extern "C" fn mach_make_memory_entry_64(_t: u32, size: *mut u64, off: u64, perm: i32, out: *mut u32, parent: u32) -> i32 {
    if out.is_null() || size.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    let req_size = unsafe { *size };
    let aligned_size = ((req_size.max(4096) + 4095) & !4095) as u64;
    let req_prot = perm & 7;
    let max_prot = if req_prot == 0 { 3 } else { req_prot };
    let fd = if parent != 0 {
        let mut p_info = mem_entries().get(&parent).map(|e| (e.fd, e.max_prot));
        if p_info.is_none() && super::ipc::is_ipc_name(parent) {
            if let Ok((pfd, esz, pprot)) = super::ipc::get_mem_entry(parent) {
                mem_entries().insert(parent, MemEntry { fd: pfd, size: esz, max_prot: pprot });
                p_info = Some((pfd, pprot));
            }
        }
        match p_info {
            Some((pfd, pprot)) => {
                if (max_prot & !pprot) != 0 {
                    return KERN_PROTECTION_FAILURE;
                }
                let nfd = unsafe { dup(pfd) };
                if nfd < 0 { return KERN_FAILURE; }
                nfd
            }
            None => return KERN_INVALID_RIGHT,
        }
    } else {
        let existing_fd = if (perm & MAP_MEM_NAMED_CREATE) == 0 && off != 0 {
            mapped_memfds().iter().rev().find(|&&(a, sz, _)| off >= a && off < a.saturating_add(sz)).map(|&(_, _, fd)| fd)
        } else {
            None
        };
        if let Some(efd) = existing_fd {
            let nfd = unsafe { dup(efd) };
            if nfd < 0 { return KERN_FAILURE; }
            nfd
        } else {
            let nfd = unsafe { memfd_create(c"obuntu-mach-shm".as_ptr(), 1 /* MFD_CLOEXEC */) };
            if nfd < 0 { return KERN_FAILURE; }
            if unsafe { ftruncate(nfd, aligned_size as i64) } != 0 {
                unsafe { close(nfd) };
                return KERN_FAILURE;
            }
            // If creating from an existing anonymous mapping with non-zero source address:
            if (perm & MAP_MEM_NAMED_CREATE) == 0 && off != 0 {
                let tmp = unsafe { mmap(std::ptr::null_mut(), aligned_size as usize, 3, 0x01 /* MAP_SHARED */, nfd, 0) };
                if tmp as isize != -1 {
                    unsafe {
                        std::ptr::copy_nonoverlapping(off as *const u8, tmp, req_size as usize);
                        munmap(tmp, aligned_size as usize);
                    }
                    // Only remap caller's existing mapping as shared RW when it's a writable anonymous
                    // buffer (not read-only and never a loaded Mach-O image segment like __TEXT!).
                    if (off & 4095) == 0 && (perm & 2) != 0 && crate::loader::segment_prot(off).is_none() {
                        let _ = unsafe { mmap(off as *mut u8, aligned_size as usize, 3 /* PROT_READ|PROT_WRITE */, 0x11 /* MAP_SHARED|MAP_FIXED */, nfd, 0) };
                    }
                }
            }
            nfd
        }
    };
    unsafe { *size = aligned_size };
    // Register with bootstrapd so the memory-entry port can cross process boundaries via mach_msg!
    let port = match super::ipc::create_mem_entry(fd, aligned_size, max_prot) {
        Ok(p) => p,
        Err(_) => alloc_port(6, fd),
    };
    mem_entries().insert(port, MemEntry { fd, size: aligned_size, max_prot });
    unsafe { *out = port };
    KERN_SUCCESS
}

pub(crate) extern "C" fn pid_for_task(task: u32, pid: *mut i32) -> i32 {
    if pid.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    let p = if task == TASK_SELF {
        unsafe { getpid() }
    } else if super::ipc::is_ipc_name(task) {
        super::ipc::task_pid(task).unwrap_or(-1)
    } else {
        ports().get(&task).map(|x| x.fd).unwrap_or(-1)
    };
    unsafe { *pid = if p > 0 { p } else { unsafe { getpid() } } };
    KERN_SUCCESS
}

pub(crate) extern "C" fn task_name_for_pid(_target: u32, pid: i32, out: *mut u32) -> i32 {
    if out.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    if pid == unsafe { getpid() } {
        unsafe { *out = TASK_SELF };
        KERN_SUCCESS
    } else {
        unsafe { *out = 0 };
        KERN_FAILURE
    }
}

extern "C" fn task_policy_get(_t: u32, _f: i32, _i: *mut i32, _c: *mut u32, _g: *mut i32) -> i32 { KERN_SUCCESS }
extern "C" fn task_policy_set(_t: u32, _f: i32, _i: *const i32, _c: u32) -> i32 { KERN_SUCCESS }
extern "C" fn task_resume(_t: u32) -> i32 { KERN_SUCCESS }
extern "C" fn task_suspend(_t: u32) -> i32 { KERN_SUCCESS }
extern "C" fn thread_policy_get(_t: u32, _f: i32, _i: *mut i32, _c: *mut u32, _g: *mut i32) -> i32 { KERN_SUCCESS }
extern "C" fn thread_policy_set(_t: u32, _f: i32, _i: *const i32, _c: u32) -> i32 { KERN_SUCCESS }
extern "C" fn thread_switch(_t: u32, _o: i32, _tms: u32) -> i32 {
    std::thread::yield_now();
    KERN_SUCCESS
}
extern "C" fn task_create_identity_token(_t: u32, token: *mut u32) -> i32 {
    if token.is_null() { return KERN_INVALID_ARGUMENT; }
    let _ = super::ipc::ensure();
    unsafe { *token = TASK_SELF };
    KERN_SUCCESS
}
extern "C" fn task_identity_token_get_task_port(token: u32, _flavor: i32, port: *mut u32) -> i32 {
    if port.is_null() { return KERN_INVALID_ARGUMENT; }
    let out = if super::ipc::is_ipc_name(token) { token } else { TASK_SELF };
    unsafe { *port = out };
    KERN_SUCCESS
}

thread_local! { static REPLY: Cell<u32> = const { Cell::new(0) }; }
extern "C" fn mig_get_reply_port() -> u32 {
    REPLY.with(|c| {
        if c.get() == 0 {
            c.set(super::ipc::allocate(super::ipc::MACH_PORT_RIGHT_RECEIVE).unwrap_or(0));
        }
        c.get()
    })
}
extern "C" fn mig_put_reply_port(p: u32) { REPLY.with(|c| c.set(p)); }
extern "C" fn mig_dealloc_reply_port(_p: u32) { REPLY.with(|c| c.set(0)); }

extern "C" fn fileport_makeport(fd: i32, port: *mut u32) -> i32 {
    if port.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    match super::ipc::allocate(super::ipc::MACH_PORT_RIGHT_RECEIVE) {
        Ok(name) => {
            let rc = super::ipc::insert_right(name, name, super::ipc::MACH_MSG_TYPE_MAKE_SEND);
            if rc != 0 {
                return rc;
            }
            if super::ipc::attach_file(name, fd) != 0 {
                return KERN_FAILURE;
            }
            unsafe { *port = name };
            0
        }
        Err(e) => e,
    }
}
extern "C" fn fileport_makefd(port: u32) -> i32 {
    let n = super::ipc::take_file(port);
    if n < 0 {
        super::abi::set_mac_errno(super::abi::MAC_EBADF);
        return -1;
    }
    n
}

fn c_str(p: *const u8) -> String {
    if p.is_null() {
        return String::new();
    }
    unsafe { std::ffi::CStr::from_ptr(p as *const i8) }.to_string_lossy().into_owned()
}

extern "C" fn bootstrap_check_in(_bp: u32, name: *const u8, port: *mut u32) -> i32 {
    if port.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    match super::ipc::check_in(&c_str(name)) {
        Ok(n) => {
            unsafe { *port = n };
            0
        }
        Err(e) => e,
    }
}
extern "C" fn bootstrap_look_up(_bp: u32, name: *const u8, port: *mut u32) -> i32 {
    if port.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    match super::ipc::look_up(&c_str(name)) {
        Ok(n) => {
            unsafe { *port = n };
            0
        }
        Err(e) => e,
    }
}
extern "C" fn bootstrap_register(_bp: u32, name: *const u8, port: u32) -> i32 {
    super::ipc::register_service(&c_str(name), port)
}
extern "C" fn bootstrap_create_service(_bp: u32, name: *const u8, port: *mut u32) -> i32 {
    if port.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    match super::ipc::create_service(&c_str(name)) {
        Ok(n) => {
            unsafe { *port = n };
            0
        }
        Err(e) => e,
    }
}
extern "C" fn bootstrap_strerror(e: i32) -> *const u8 {
    super::ipc::strerror_bootstrap(e).as_ptr()
}
extern "C" fn task_get_special_port(_task: u32, which: i32, port: *mut u32) -> i32 {
    if port.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    let name = if which == super::ipc::TASK_BOOTSTRAP_PORT {
        super::ipc::bootstrap_port()
    } else if which == 1 || which == 2 {
        if which == 2 { HOST_SELF } else { TASK_SELF }
    } else {
        match super::ipc::get_special(which) {
            Ok(n) => n,
            Err(e) => return e,
        }
    };
    unsafe { *port = name };
    KERN_SUCCESS
}
extern "C" fn task_set_special_port(_task: u32, which: i32, port: u32) -> i32 {
    super::ipc::set_special(which, port)
}

static BOOTSTRAP_PORT: AtomicU32 = AtomicU32::new(0);
static NDR: [u8; 8] = [0, 0, 0, 0, 1, 0, 0, 0];
static VM_PAGE_SIZE: u64 = 4096;
static VM_PAGE_MASK: u64 = 4095;
static VM_PAGE_SHIFT: i32 = 12;

#[repr(C)]
#[derive(Clone, Copy)]
struct AuditToken {
    val: [u32; 8],
}

extern "C" fn audit_token_to_pid(token: AuditToken) -> i32 {
    // audit_token_t.val[5] is the pid on macOS (passed by value, 32 bytes).
    let pid = token.val[5] as i32;
    if std::env::var_os("OBUNTU_MAC_IPC").is_some() {
        eprintln!("obuntu-mac mach: audit_token_to_pid val={:?} -> {pid}", token.val);
    }
    if pid > 0 { pid } else { unsafe { getpid() } }
}
extern "C" fn mac_syscall(_n: *const u8, _a: i32) -> i32 {
    super::abi::set_mac_errno(super::abi::MAC_ENOSYS);
    -1
}

pub fn resolve(name: &str) -> Option<u64> {
    Some(match name {
        "_audit_token_to_pid" => fp(audit_token_to_pid as *const ()),
        "_mach_absolute_time" => fp(mach_absolute_time as *const ()),
        "_mach_approximate_time" => fp(mach_absolute_time as *const ()),
        "_mach_continuous_time" => fp(mach_continuous_time as *const ()),
        "_mach_continuous_approximate_time" => fp(mach_continuous_time as *const ()),
        "_mach_timebase_info" => fp(mach_timebase_info as *const ()),
        "_mach_host_self" => fp(mach_host_self as *const ()),
        "_mach_thread_self" => fp(mach_thread_self as *const ()),
        "_host_get_clock_service" => fp(host_get_clock_service as *const ()),
        "_clock_get_time" => fp(clock_get_time as *const ()),
        "_clock_gettime_nsec_np" => fp(clock_gettime_nsec as *const ()),
        "_host_info" => fp(host_info as *const ()),
        "_host_page_size" => fp(host_page_size as *const ()),
        "_host_statistics" => fp(host_statistics as *const ()),
        "_host_statistics64" => fp(host_statistics64 as *const ()),
        "_host_processor_info" => fp(host_processor_info as *const ()),
        "_host_get_exception_ports" => fp(task_get_exception_ports as *const ()),
        "_host_set_exception_ports" => fp(task_set_exception_ports as *const ()),
        "_host_swap_exception_ports" => fp(task_swap_exception_ports as *const ()),
        "_task_info" => fp(task_info as *const ()),
        "_task_threads" => fp(task_threads as *const ()),
        "_task_get_exception_ports" => fp(task_get_exception_ports as *const ()),
        "_task_set_exception_ports" => fp(task_set_exception_ports as *const ()),
        "_task_swap_exception_ports" => fp(task_swap_exception_ports as *const ()),
        "_thread_info" => fp(thread_info as *const ()),
        "_thread_get_state" => fp(thread_get_state as *const ()),
        "_thread_get_exception_ports" => fp(task_get_exception_ports as *const ()),
        "_thread_set_exception_ports" => fp(task_set_exception_ports as *const ()),
        "_thread_swap_exception_ports" => fp(task_swap_exception_ports as *const ()),
        "_mach_port_allocate" => fp(mach_port_allocate as *const ()),
        "_mach_port_construct" => fp(mach_port_construct as *const ()),
        "_mach_port_destruct" => fp(mach_port_destruct as *const ()),
        "_mach_port_deallocate" => fp(mach_port_deallocate as *const ()),
        "_mach_port_mod_refs" => fp(mach_port_mod_refs as *const ()),
        "_mach_port_insert_right" => fp(mach_port_insert_right as *const ()),
        "_mach_port_insert_member" => fp(mach_port_insert_member as *const ()),
        "_mach_port_extract_member" => fp(mach_port_extract_member as *const ()),
        "_mach_port_move_member" => fp(mach_port_move_member as *const ()),
        "_mach_port_get_refs" => fp(mach_port_get_refs as *const ()),
        "_mach_port_extract_right" => fp(mach_port_extract_right as *const ()),
        "_mach_port_request_notification" => fp(mach_port_request_notification as *const ()),
        "_mach_port_set_attributes" => fp(mach_port_set_attributes as *const ()),
        "_mach_port_peek" => fp(mach_port_peek as *const ()),
        "_mach_msg" => fp(mach_msg as *const ()),
        "_mach_msg_send" => fp(mach_msg_send as *const ()),
        "_mach_msg_destroy" => fp(mach_msg_destroy as *const ()),
        "_mach_error_string" => fp(mach_error_string as *const ()),
        "_voucher_mach_msg_set" => fp(voucher_mach_msg_set as *const ()),
        "_vm_allocate" => fp(vm_allocate as *const ()),
        "_vm_deallocate" => fp(vm_deallocate as *const ()),
        "_vm_map" => fp(vm_map as *const ()),
        "_mach_vm_allocate" => fp(mach_vm_allocate as *const ()),
        "_mach_vm_deallocate" => fp(mach_vm_deallocate as *const ()),
        "_mach_vm_protect" => fp(mach_vm_protect as *const ()),
        "_mach_vm_copy" => fp(mach_vm_copy as *const ()),
        "_mach_vm_inherit" => fp(mach_vm_inherit as *const ()),
        "_mach_vm_behavior_set" => fp(mach_vm_behavior_set as *const ()),
        "_mach_vm_map" => fp(mach_vm_map as *const ()),
        "_mach_vm_read" => fp(mach_vm_read as *const ()),
        "_mach_vm_read_overwrite" => fp(mach_vm_read_overwrite as *const ()),
        "_vm_read_overwrite" => fp(vm_read_overwrite_32 as *const ()),
        "_mach_vm_region" => fp(mach_vm_region as *const ()),
        "_mach_vm_region_recurse" => fp(mach_vm_region_recurse as *const ()),
        "_mach_vm_remap" => fp(mach_vm_remap as *const ()),
        "_mach_vm_purgable_control" => fp(mach_vm_purgable_control as *const ()),
        "_mach_make_memory_entry_64" => fp(mach_make_memory_entry_64 as *const ()),
        "_pid_for_task" => fp(pid_for_task as *const ()),
        "_task_name_for_pid" => fp(task_name_for_pid as *const ()),
        "_task_for_pid" => fp(task_name_for_pid as *const ()),
        "_task_policy_get" => fp(task_policy_get as *const ()),
        "_task_policy_set" => fp(task_policy_set as *const ()),
        "_task_resume" => fp(task_resume as *const ()),
        "_task_suspend" => fp(task_suspend as *const ()),
        "_thread_policy_get" => fp(thread_policy_get as *const ()),
        "_thread_policy_set" => fp(thread_policy_set as *const ()),
        "_thread_switch" => fp(thread_switch as *const ()),
        "_task_create_identity_token" => fp(task_create_identity_token as *const ()),
        "_task_identity_token_get_task_port" => fp(task_identity_token_get_task_port as *const ()),
        "_mig_get_reply_port" => fp(mig_get_reply_port as *const ()),
        "_mig_put_reply_port" => fp(mig_put_reply_port as *const ()),
        "_mig_dealloc_reply_port" => fp(mig_dealloc_reply_port as *const ()),
        "_fileport_makeport" => fp(fileport_makeport as *const ()),
        "_fileport_makefd" => fp(fileport_makefd as *const ()),
        "_bootstrap_check_in" => fp(bootstrap_check_in as *const ()),
        "_bootstrap_look_up" => fp(bootstrap_look_up as *const ()),
        "_bootstrap_register" => fp(bootstrap_register as *const ()),
        "_bootstrap_create_service" => fp(bootstrap_create_service as *const ()),
        "_bootstrap_strerror" => fp(bootstrap_strerror as *const ()),
        "_bootstrap_port" => {
            BOOTSTRAP_PORT.store(super::ipc::bootstrap_port(), Ordering::Relaxed);
            &BOOTSTRAP_PORT as *const AtomicU32 as u64
        }
        "_task_get_special_port" => fp(task_get_special_port as *const ()),
        "_task_set_special_port" => fp(task_set_special_port as *const ()),
        "_NDR_record" => NDR.as_ptr() as u64,
        "_vm_page_size" => &VM_PAGE_SIZE as *const u64 as u64,
        "_vm_page_mask" => &VM_PAGE_MASK as *const u64 as u64,
        "_vm_page_shift" => &VM_PAGE_SHIFT as *const i32 as u64,
        "___mac_syscall" => fp(mac_syscall as *const ()),
        _ => return None,
    })
}

extern "C" fn clock_gettime_nsec(id: i32) -> u64 {
    let mut ts = [0i64; 2];
    let clk = super::abi::mac_clock_to_linux(id);
    unsafe { clock_gettime(clk, ts.as_mut_ptr()) };
    (ts[0] as u64).saturating_mul(1_000_000_000).saturating_add(ts[1].max(0) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timebase_is_nanoseconds() {
        let mut info = [0u32; 2];
        assert_eq!(mach_timebase_info(info.as_mut_ptr()), 0);
        assert_eq!(info, [1, 1]);
        let a = absolute_time();
        std::thread::sleep(std::time::Duration::from_millis(2));
        let b = absolute_time();
        assert!(b > a);
        assert!(b - a < 5_000_000_000);
    }

    #[test]
    fn region_walk_covers_this_mapping() {
        let mut addr = 0u64;
        let mut size = 0u64;
        let mut info = [0u8; 40];
        let mut count = 10u32;
        let mut obj = 0u32;
        let rc = region_at(&mut addr, &mut size, info.as_mut_ptr(), &mut count, &mut obj);
        assert_eq!(rc, 0);
        assert!(size > 0);
        let prot = i32::from_le_bytes(info[0..4].try_into().unwrap());
        let mut saw_readable = prot & 1 != 0;
        let mut next = addr.saturating_add(size);
        let mut guard = 0;
        loop {
            let rc = region_at(&mut next, &mut size, info.as_mut_ptr(), &mut count, &mut obj);
            if rc != 0 {
                break;
            }
            if i32::from_le_bytes(info[0..4].try_into().unwrap()) & 1 != 0 {
                saw_readable = true;
            }
            guard += 1;
            assert!(guard < 100_000);
            next = next.saturating_add(size);
        }
        assert!(saw_readable, "process mappings should include readable regions");
        assert_eq!(region_at(&mut next, &mut size, info.as_mut_ptr(), &mut count, &mut obj), 1);
    }

    #[test]
    fn default_task_exception_port_is_inherited_and_consistent() {
        let eps = get_exception_ports(0xffff_ffff);
        assert!(!eps.is_empty(), "macOS tasks inherit at least one system exception port");
        assert_ne!(eps[0].port, 0);
        let mut masks = [0u32; 8];
        let mut ports = [0u32; 8];
        let mut behs = [0u32; 8];
        let mut flvs = [0i32; 8];
        let mut cnt = 8u32;
        let rc = task_get_exception_ports(
            TASK_SELF,
            0xffff_ffff,
            masks.as_mut_ptr(),
            &mut cnt,
            ports.as_mut_ptr(),
            behs.as_mut_ptr(),
            flvs.as_mut_ptr(),
        );
        assert_eq!(rc, KERN_SUCCESS);
        assert_eq!(cnt as usize, eps.len());
        assert_eq!(ports[0], eps[0].port);
        assert_eq!(masks[0], eps[0].mask);
    }

    #[test]
    fn mach_port_construct_and_destruct_respect_srdelta() {
        let mut opts = [0u32; 6];
        opts[0] = MPO_QLIMIT | MPO_INSERT_SEND_RIGHT;
        opts[1] = 1;
        let mut name = 0u32;
        assert_eq!(mach_port_construct(TASK_SELF, opts.as_ptr() as *const u8, 0, &mut name), KERN_SUCCESS);
        assert_ne!(name, 0);
        // Destruct with srdelta = -1 removes both the send and receive rights cleanly.
        assert_eq!(mach_port_destruct(TASK_SELF, name, -1, 0), KERN_SUCCESS);
        // A second destruct must report invalid right (receive right is gone).
        assert_ne!(mach_port_destruct(TASK_SELF, name, 0, 0), KERN_SUCCESS);
    }
}
