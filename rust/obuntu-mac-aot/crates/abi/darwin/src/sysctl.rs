//! Real host-backed Darwin `sysctl` / `sysctlbyname`, Linux->Darwin errno mapping,
//! and core refcounted `CoreFoundation` types (`CFString`, `CFData`, `CFAllocator`).

use std::ffi::{c_char, c_int, c_void, CStr};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Translate a Linux `errno` value into Darwin's BSD `errno` numbering.
pub fn linux_to_darwin_errno(e: i32) -> i32 {
    match e {
        11 => 35,  // EAGAIN / EWOULDBLOCK -> Darwin EAGAIN (35)
        35 => 11,  // EDEADLK -> Darwin EDEADLK (11)
        36 => 63,  // ENAMETOOLONG
        37 => 77,  // ENOLCK
        38 => 78,  // ENOSYS
        39 => 66,  // ENOTEMPTY
        40 => 62,  // ELOOP
        61 => 93,  // ENODATA -> Darwin ENOATTR (93)
        75 => 84,  // EOVERFLOW
        84 => 92,  // EILSEQ
        88 => 38,  // ENOTSOCK
        89 => 39,  // EDESTADDRREQ
        90 => 40,  // EMSGSIZE
        91 => 41,  // EPROTOTYPE
        92 => 42,  // ENOPROTOOPT
        93 => 43,  // EPROTONOSUPPORT
        94 => 44,  // ESOCKTNOSUPPORT
        95 => 45,  // EOPNOTSUPP -> Darwin ENOTSUP (45)
        96 => 46,  // EPFNOSUPPORT
        97 => 47,  // EAFNOSUPPORT
        98 => 48,  // EADDRINUSE
        99 => 49,  // EADDRNOTAVAIL
        100 => 50, // ENETDOWN
        101 => 51, // ENETUNREACH
        102 => 52, // ENETRESET
        103 => 53, // ECONNABORTED
        104 => 54, // ECONNRESET
        105 => 55, // ENOBUFS
        106 => 56, // EISCONN
        107 => 57, // ENOTCONN
        108 => 58, // ESHUTDOWN
        110 => 60, // ETIMEDOUT
        111 => 61, // ECONNREFUSED
        112 => 64, // EHOSTDOWN
        113 => 65, // EHOSTUNREACH
        114 => 37, // EALREADY
        115 => 36, // EINPROGRESS
        116 => 70, // ESTALE
        122 => 69, // EDQUOT
        125 => 89, // ECANCELED
        other => other,
    }
}

/// Translate a Darwin BSD `errno` value back into Linux `errno` numbering (for `strerror`).
pub fn darwin_to_linux_errno(e: i32) -> i32 {
    match e {
        11 => 35,  // Darwin EDEADLK -> Linux EDEADLK
        35 => 11,  // Darwin EAGAIN -> Linux EAGAIN
        36 => 115, // Darwin EINPROGRESS -> Linux EINPROGRESS
        37 => 114, // Darwin EALREADY
        38 => 88,  // Darwin ENOTSOCK
        39 => 89,  // Darwin EDESTADDRREQ
        40 => 90,  // Darwin EMSGSIZE
        41 => 91,  // Darwin EPROTOTYPE
        42 => 92,  // Darwin ENOPROTOOPT
        43 => 93,  // Darwin EPROTONOSUPPORT
        44 => 94,  // Darwin ESOCKTNOSUPPORT
        45 => 95,  // Darwin ENOTSUP / EOPNOTSUPP -> Linux EOPNOTSUPP
        46 => 96,  // Darwin EPFNOSUPPORT
        47 => 97,  // Darwin EAFNOSUPPORT
        48 => 98,  // Darwin EADDRINUSE
        49 => 99,  // Darwin EADDRNOTAVAIL
        50 => 100, // Darwin ENETDOWN
        51 => 101, // Darwin ENETUNREACH
        52 => 102, // Darwin ENETRESET
        53 => 103, // Darwin ECONNABORTED
        54 => 104, // Darwin ECONNRESET
        55 => 105, // Darwin ENOBUFS
        56 => 106, // Darwin EISCONN
        57 => 107, // Darwin ENOTCONN
        58 => 108, // Darwin ESHUTDOWN
        60 => 110, // Darwin ETIMEDOUT
        61 => 111, // Darwin ECONNREFUSED
        62 => 40,  // Darwin ELOOP
        63 => 36,  // Darwin ENAMETOOLONG
        64 => 112, // Darwin EHOSTDOWN
        65 => 113, // Darwin EHOSTUNREACH
        66 => 39,  // Darwin ENOTEMPTY
        69 => 122, // Darwin EDQUOT
        70 => 116, // Darwin ESTALE
        77 => 37,  // Darwin ENOLCK
        78 => 38,  // Darwin ENOSYS
        84 => 75,  // Darwin EOVERFLOW
        89 => 125, // Darwin ECANCELED
        92 => 84,  // Darwin EILSEQ
        93 => 61,  // Darwin ENOATTR -> Linux ENODATA
        other => other,
    }
}

fn host_memsize() -> u64 {
    if let Ok(text) = std::fs::read_to_string("/proc/meminfo") {
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("MemTotal:") {
                if let Some(kib) = rest.split_whitespace().next().and_then(|s| s.parse::<u64>().ok()) {
                    return kib * 1024;
                }
            }
        }
    }
    16 * 1024 * 1024 * 1024
}

fn host_cpu_brand() -> String {
    if let Ok(text) = std::fs::read_to_string("/proc/cpuinfo") {
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("model name") {
                if let Some((_, val)) = rest.split_once(':') {
                    return val.trim().to_owned();
                }
            }
        }
    }
    "Obuntu x86_64 CPU".to_owned()
}

fn write_sysctl_bytes(oldp: *mut c_void, oldlenp: *mut usize, src: &[u8]) -> c_int {
    if oldlenp.is_null() {
        return -1;
    }
    let avail = unsafe { *oldlenp };
    unsafe { *oldlenp = src.len(); }
    if oldp.is_null() {
        return 0;
    }
    let n = avail.min(src.len());
    unsafe { std::ptr::copy_nonoverlapping(src.as_ptr(), oldp as *mut u8, n); }
    0
}

pub extern "C" fn darwin_sysctlbyname(
    name: *const c_char,
    oldp: *mut c_void,
    oldlenp: *mut usize,
    _newp: *mut c_void,
    _newlen: usize,
) -> c_int {
    if name.is_null() {
        return -1;
    }
    let key = unsafe { CStr::from_ptr(name).to_string_lossy() };
    let ncpu = std::thread::available_parallelism().map(|n| n.get() as u32).unwrap_or(4);
    match key.as_ref() {
        "hw.ncpu" | "hw.logicalcpu" | "hw.physicalcpu" | "hw.activecpu"
        | "hw.logicalcpu_max" | "hw.physicalcpu_max"
        | "hw.perflevel0.logicalcpu" | "hw.perflevel0.physicalcpu"
        | "hw.perflevel0.logicalcpu_max" | "hw.perflevel0.physicalcpu_max"
        | "machdep.cpu.core_count" | "machdep.cpu.thread_count" => {
            write_sysctl_bytes(oldp, oldlenp, &ncpu.to_le_bytes())
        }
        "hw.packages" | "hw.nperflevels" | "hw.cputhreadtype" => {
            write_sysctl_bytes(oldp, oldlenp, &1u32.to_le_bytes())
        }
        "hw.byteorder" => write_sysctl_bytes(oldp, oldlenp, &1234u32.to_le_bytes()),
        "hw.l3cachesize" => write_sysctl_bytes(oldp, oldlenp, &(24u64 * 1024 * 1024).to_le_bytes()),
        "hw.busfrequency" => write_sysctl_bytes(oldp, oldlenp, &100_000_000u64.to_le_bytes()),
        "hw.memsize" => write_sysctl_bytes(oldp, oldlenp, &host_memsize().to_le_bytes()),
        "hw.pagesize" | "vm.pagesize" => write_sysctl_bytes(oldp, oldlenp, &4096u32.to_le_bytes()),
        "hw.cachelinesize" => write_sysctl_bytes(oldp, oldlenp, &64u64.to_le_bytes()),
        "hw.l1icachesize" | "hw.l1dcachesize" => write_sysctl_bytes(oldp, oldlenp, &32768u64.to_le_bytes()),
        "hw.l2cachesize" => write_sysctl_bytes(oldp, oldlenp, &262_144u64.to_le_bytes()),
        "hw.cputype" => write_sysctl_bytes(oldp, oldlenp, &0x0100_0007u32.to_le_bytes()),
        "hw.cpusubtype" => write_sysctl_bytes(oldp, oldlenp, &3u32.to_le_bytes()),
        "hw.cpufamily" => write_sysctl_bytes(oldp, oldlenp, &0x1cf8_a03eu32.to_le_bytes()),
        "hw.cpu64bit_capable" => write_sysctl_bytes(oldp, oldlenp, &1u32.to_le_bytes()),
        "hw.optional.arm64" | "sysctl.proc_translated" | "kern.hv_vmm_present" | "kern.hv_support" => {
            write_sysctl_bytes(oldp, oldlenp, &0u32.to_le_bytes())
        }
        "hw.cpufrequency" | "hw.cpufrequency_max" | "hw.tbfrequency" => {
            write_sysctl_bytes(oldp, oldlenp, &3_200_000_000u64.to_le_bytes())
        }
        "hw.machine" => write_sysctl_bytes(oldp, oldlenp, b"x86_64\0"),
        "hw.model" => write_sysctl_bytes(oldp, oldlenp, b"MacBookPro18,1\0"),
        "kern.ostype" => write_sysctl_bytes(oldp, oldlenp, b"Darwin\0"),
        "kern.osrelease" => write_sysctl_bytes(oldp, oldlenp, b"24.3.0\0"),
        "kern.osversion" => write_sysctl_bytes(oldp, oldlenp, b"24D70\0"),
        "kern.version" => write_sysctl_bytes(oldp, oldlenp, b"Darwin Kernel Version 24.3.0\0"),
        "kern.osproductversion" => write_sysctl_bytes(oldp, oldlenp, b"15.3\0"),
        "kern.hostname" => write_sysctl_bytes(oldp, oldlenp, b"obuntu\0"),
        "kern.boottime" => {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(1_700_000_000);
            let up = std::fs::read_to_string("/proc/uptime")
                .ok()
                .and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok())
                .unwrap_or(60.0) as i64;
            let tv: [i64; 2] = [now.saturating_sub(up), 0];
            let bytes = unsafe { std::slice::from_raw_parts(tv.as_ptr() as *const u8, 16) };
            write_sysctl_bytes(oldp, oldlenp, bytes)
        }
        "kern.maxproc" | "kern.maxfiles" | "kern.maxfilesperproc" => {
            write_sysctl_bytes(oldp, oldlenp, &65536u32.to_le_bytes())
        }
        "hw.physmem" | "hw.usermem" => {
            let m = (host_memsize().min(u32::MAX as u64)) as u32;
            write_sysctl_bytes(oldp, oldlenp, &m.to_le_bytes())
        }
        "vm.swapusage" => {
            // Exact 32-byte Darwin `struct xsw_usage { u64 total, avail, used; u32 pagesize; bool encrypted; }`
            let mut swap_total = 0u64;
            let mut swap_free = 0u64;
            if let Ok(s) = std::fs::read_to_string("/proc/meminfo") {
                for line in s.lines() {
                    if let Some(rest) = line.strip_prefix("SwapTotal:") {
                        swap_total = rest.split_whitespace().next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0) * 1024;
                    } else if let Some(rest) = line.strip_prefix("SwapFree:") {
                        swap_free = rest.split_whitespace().next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0) * 1024;
                    }
                }
            }
            let swap_used = swap_total.saturating_sub(swap_free);
            let mut buf = [0u8; 32];
            buf[0..8].copy_from_slice(&swap_total.to_le_bytes());
            buf[8..16].copy_from_slice(&swap_free.to_le_bytes());
            buf[16..24].copy_from_slice(&swap_used.to_le_bytes());
            buf[24..28].copy_from_slice(&4096u32.to_le_bytes());
            write_sysctl_bytes(oldp, oldlenp, &buf)
        }
        "machdep.cpu.vendor" => write_sysctl_bytes(oldp, oldlenp, b"GenuineIntel\0"),
        "machdep.cpu.features" => write_sysctl_bytes(oldp, oldlenp, b"FPU VME SSE SSE2 SSE3 SSSE3 SSE4.1 SSE4.2 AVX1.0 AES\0"),
        "machdep.cpu.brand_string" => {
            let mut s = host_cpu_brand().into_bytes();
            s.push(0);
            write_sysctl_bytes(oldp, oldlenp, &s)
        }
        other => {
            if std::env::var_os("OBUNTU_MAC_TRACE_SYSCTL").is_some() {
                eprintln!("[sysctlbyname] unknown key: {other:?}");
            }
            -1
        }
    }
}

// --- CoreFoundation Core Objects ---

pub(crate) const CF_MAGIC: u64 = 0x4346_4f42_4a30_3031;

#[repr(u32)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CfTypeId {
    String = 7,
    Data = 20,
}

#[repr(C)]
pub struct CfObject {
    pub(crate) magic: u64,
    pub(crate) type_id: CfTypeId,
    pub(crate) refcount: AtomicUsize,
    pub(crate) bytes: Vec<u8>,
}

#[inline]
pub(crate) fn is_valid_ptr(p: *const c_void) -> bool {
    let addr = p as usize;
    addr >= 0x1000 && (addr & 7) == 0
}

pub extern "C" fn cf_allocator_get_default() -> *const c_void {
    std::ptr::null()
}

pub extern "C" fn cf_string_create_with_cstr(
    _alloc: *const c_void,
    cstr: *const c_char,
    _encoding: u32,
) -> *mut c_void {
    let mut bytes = if cstr.is_null() {
        Vec::new()
    } else {
        unsafe { CStr::from_ptr(cstr).to_bytes().to_vec() }
    };
    bytes.push(0);
    Box::into_raw(Box::new(CfObject {
        magic: CF_MAGIC,
        type_id: CfTypeId::String,
        refcount: AtomicUsize::new(1),
        bytes,
    })) as *mut c_void
}

pub extern "C" fn cf_string_get_cstr_ptr(s: *const c_void, _enc: u32) -> *const c_char {
    if !is_valid_ptr(s) { return std::ptr::null(); }
    let obj = unsafe { &*(s as *const CfObject) };
    if obj.magic == CF_MAGIC && obj.type_id == CfTypeId::String {
        return obj.bytes.as_ptr() as *const c_char;
    }
    crate::cf_extra::const_string_cstr_ptr(s)
}

pub extern "C" fn cf_string_get_length(s: *const c_void) -> isize {
    if !is_valid_ptr(s) { return 0; }
    let obj = unsafe { &*(s as *const CfObject) };
    if obj.magic == CF_MAGIC && obj.type_id == CfTypeId::String {
        return obj.bytes.len().saturating_sub(1) as isize;
    }
    crate::cf_extra::const_string_length(s)
}

pub extern "C" fn cf_data_create(_alloc: *const c_void, bytes: *const u8, len: isize) -> *mut c_void {
    let data = if bytes.is_null() || len <= 0 {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(bytes, len as usize).to_vec() }
    };
    Box::into_raw(Box::new(CfObject {
        magic: CF_MAGIC,
        type_id: CfTypeId::Data,
        refcount: AtomicUsize::new(1),
        bytes: data,
    })) as *mut c_void
}

pub extern "C" fn cf_data_create_with_bytes_no_copy(
    alloc: *const c_void,
    bytes: *const u8,
    len: isize,
    _bytes_deallocator: *const c_void,
) -> *mut c_void {
    cf_data_create(alloc, bytes, len)
}

pub extern "C" fn cf_data_create_mutable(_alloc: *const c_void, capacity: isize) -> *mut c_void {
    let cap = capacity.max(0) as usize;
    Box::into_raw(Box::new(CfObject {
        magic: CF_MAGIC,
        type_id: CfTypeId::Data,
        refcount: AtomicUsize::new(1),
        bytes: Vec::with_capacity(cap),
    })) as *mut c_void
}

pub extern "C" fn cf_data_get_byte_ptr(d: *const c_void) -> *const u8 {
    if !is_valid_ptr(d) { return std::ptr::null(); }
    let obj = unsafe { &*(d as *const CfObject) };
    if obj.magic != CF_MAGIC || obj.type_id != CfTypeId::Data { return std::ptr::null(); }
    obj.bytes.as_ptr()
}

pub extern "C" fn cf_data_get_mutable_byte_ptr(d: *mut c_void) -> *mut u8 {
    if !is_valid_ptr(d) { return std::ptr::null_mut(); }
    let obj = unsafe { &mut *(d as *mut CfObject) };
    if obj.magic != CF_MAGIC || obj.type_id != CfTypeId::Data { return std::ptr::null_mut(); }
    obj.bytes.as_mut_ptr()
}

pub extern "C" fn cf_data_get_length(d: *const c_void) -> isize {
    if !is_valid_ptr(d) { return 0; }
    let obj = unsafe { &*(d as *const CfObject) };
    if obj.magic != CF_MAGIC || obj.type_id != CfTypeId::Data { return 0; }
    obj.bytes.len() as isize
}

pub extern "C" fn cf_data_increase_length(d: *mut c_void, extra_len: isize) {
    if !is_valid_ptr(d) || extra_len <= 0 { return; }
    let obj = unsafe { &mut *(d as *mut CfObject) };
    if obj.magic != CF_MAGIC || obj.type_id != CfTypeId::Data { return; }
    let new_len = obj.bytes.len().saturating_add(extra_len as usize);
    obj.bytes.resize(new_len, 0);
}

pub extern "C" fn cf_data_append_bytes(d: *mut c_void, bytes: *const u8, len: isize) {
    if !is_valid_ptr(d) || bytes.is_null() || len <= 0 { return; }
    let obj = unsafe { &mut *(d as *mut CfObject) };
    if obj.magic != CF_MAGIC || obj.type_id != CfTypeId::Data { return; }
    let slice = unsafe { std::slice::from_raw_parts(bytes, len as usize) };
    obj.bytes.extend_from_slice(slice);
}

pub extern "C" fn cf_string_append(s: *mut c_void, appended: *const c_void) {
    if !is_valid_ptr(s) { return; }
    let obj = unsafe { &mut *(s as *mut CfObject) };
    if obj.magic != CF_MAGIC || obj.type_id != CfTypeId::String { return; }
    let Some(extra) = crate::cf_extra::cf_string_to_rust(appended) else { return; };
    if obj.bytes.last() == Some(&0) {
        obj.bytes.pop();
    }
    obj.bytes.extend_from_slice(extra.as_bytes());
    obj.bytes.push(0);
}

pub extern "C" fn cf_data_get_bytes(d: *const c_void, range: crate::cf_extra::CfRange, buf: *mut u8) {
    if !is_valid_ptr(d) || buf.is_null() || range.location < 0 || range.length <= 0 {
        return;
    }
    let obj = unsafe { &*(d as *const CfObject) };
    if obj.magic != CF_MAGIC || obj.type_id != CfTypeId::Data {
        return;
    }
    let start = range.location as usize;
    if start >= obj.bytes.len() {
        return;
    }
    let count = (range.length as usize).min(obj.bytes.len() - start);
    if count > 0 {
        unsafe {
            std::ptr::copy_nonoverlapping(obj.bytes.as_ptr().add(start), buf, count);
        }
    }
}

pub extern "C" fn cf_retain(cf: *mut c_void) -> *mut c_void {
    if is_valid_ptr(cf) {
        let magic = unsafe { *(cf as *const u64) };
        if magic == CF_MAGIC {
            let obj = unsafe { &*(cf as *const CfObject) };
            obj.refcount.fetch_add(1, Ordering::Relaxed);
        } else if magic == crate::cf::CF_EXT_MAGIC {
            crate::cf::ext_retain(cf);
        }
    }
    cf
}

pub extern "C" fn cf_release(cf: *mut c_void) {
    if is_valid_ptr(cf) {
        let magic = unsafe { *(cf as *const u64) };
        if magic == CF_MAGIC {
            let obj = unsafe { &*(cf as *const CfObject) };
            if obj.refcount.fetch_sub(1, Ordering::Release) == 1 {
                std::sync::atomic::fence(Ordering::Acquire);
                unsafe { drop(Box::from_raw(cf as *mut CfObject)); }
            }
        } else if magic == crate::cf::CF_EXT_MAGIC {
            crate::cf::ext_release(cf);
        }
    }
}

pub extern "C" fn cf_get_retain_count(cf: *const c_void) -> isize {
    if !is_valid_ptr(cf) { return 0; }
    let magic = unsafe { *(cf as *const u64) };
    if magic == CF_MAGIC {
        let obj = unsafe { &*(cf as *const CfObject) };
        obj.refcount.load(Ordering::Relaxed) as isize
    } else if magic == crate::cf::CF_EXT_MAGIC {
        crate::cf::ext_get_retain_count(cf)
    } else if crate::cf_extra::is_const_cfstring(cf) {
        isize::MAX
    } else {
        1
    }
}
