//! Task ports for processes: `task_name_for_pid`, `task_for_pid`, `pid_for_task` and
//! `task_info` backed by `/proc/<pid>`.
//!
//! `mach_task_self()` is name 1. Other processes get task *name* ports (inspection only, as
//! macOS hands out to same-user callers) encoded as `TASK_NAME_BASE + pid`. `task_for_pid`
//! for another process needs the debugger entitlement on macOS and fails here as it does for
//! an unentitled app.

use std::collections::HashMap;
use std::ffi::c_int;

const KERN_SUCCESS: c_int = 0;
const KERN_INVALID_ARGUMENT: c_int = 4;
const KERN_FAILURE: c_int = 5;
const TASK_SELF: u32 = 1;
const TASK_NAME_BASE: u32 = 0x5000_0000;
const PID_LIMIT: u32 = 1 << 22; // Linux PID_MAX_LIMIT

// task_info flavors (<mach/task_info.h>)
const TASK_BASIC_INFO_32: u32 = 4;
const TASK_BASIC_INFO_64: u32 = 5;
const TASK_EVENTS_INFO: u32 = 2;
const TASK_THREAD_TIMES_INFO: u32 = 3;
const TASK_DYLD_INFO: u32 = 17;
const MACH_TASK_BASIC_INFO: u32 = 20;
const TASK_VM_INFO: u32 = 22;

const TASK_DYLD_ALL_IMAGE_INFO_64: u32 = 1;

/// Minimal valid 64-bit Mach-O dylinker header (`MH_MAGIC_64`, `MH_DYLINKER`, 0 load commands)
/// so crash reporters (e.g. Sentry) inspecting `dyld_all_image_infos.dyldImageLoadAddress`
/// read a real Mach-O header instead of dereferencing NULL.
#[repr(C, align(16))]
struct SyntheticDyldMachHeader {
    magic: u32,
    cputype: i32,
    cpusubtype: i32,
    filetype: u32,
    ncmds: u32,
    sizeofcmds: u32,
    flags: u32,
    reserved: u32,
}

static SYNTHETIC_DYLD_HEADER: SyntheticDyldMachHeader = SyntheticDyldMachHeader {
    magic: 0xfeed_facf, // MH_MAGIC_64
    cputype: 0x0100_000c, // CPU_TYPE_ARM64
    cpusubtype: 0,
    filetype: 7, // MH_DYLINKER
    ncmds: 0,
    sizeofcmds: 0,
    flags: 0,
    reserved: 0,
};

/// 64-bit Darwin `struct dyld_all_image_infos` prefix (`<mach-o/dyld_images.h>`), with
/// `dyldImageLoadAddress` at exact offset `+0x20`.
#[repr(C, align(8))]
struct DyldAllImageInfos {
    version: u32,
    info_array_count: u32,
    info_array: usize,
    notification: usize,
    process_detached_from_shared_region: u8,
    lib_system_initialized: u8,
    _pad: [u8; 6],
    dyld_image_load_address: usize,
    _rest: [usize; 32],
}

fn dyld_all_image_infos_ptr() -> (u64, u64) {
    static INFOS: std::sync::OnceLock<Box<DyldAllImageInfos>> = std::sync::OnceLock::new();
    let p = INFOS.get_or_init(|| {
        Box::new(DyldAllImageInfos {
            version: 15,
            info_array_count: 0,
            info_array: 0,
            notification: 0,
            process_detached_from_shared_region: 0,
            lib_system_initialized: 1,
            _pad: [0; 6],
            dyld_image_load_address: &raw const SYNTHETIC_DYLD_HEADER as usize,
            _rest: [0; 32],
        })
    });
    (p.as_ref() as *const DyldAllImageInfos as u64, std::mem::size_of::<DyldAllImageInfos>() as u64)
}

fn pid_of(task: u32) -> Option<u32> {
    match task {
        TASK_SELF => Some(std::process::id()),
        t if (TASK_NAME_BASE..TASK_NAME_BASE + PID_LIMIT).contains(&t) => Some(t - TASK_NAME_BASE),
        _ => None,
    }
}

fn same_user(pid: u32) -> bool {
    use std::os::unix::fs::MetadataExt;
    extern "C" {
        fn getuid() -> u32;
    }
    std::fs::metadata(format!("/proc/{pid}")).is_ok_and(|m| m.uid() == unsafe { getuid() })
}

pub extern "C" fn darwin_task_name_for_pid(_target: u32, pid: c_int, out: *mut u32) -> c_int {
    if out.is_null() || pid <= 0 || pid as u32 >= PID_LIMIT {
        return KERN_INVALID_ARGUMENT;
    }
    if pid as u32 == std::process::id() {
        unsafe { *out = TASK_SELF };
        return KERN_SUCCESS;
    }
    if !same_user(pid as u32) {
        return KERN_FAILURE;
    }
    unsafe { *out = TASK_NAME_BASE + pid as u32 };
    KERN_SUCCESS
}

pub extern "C" fn darwin_task_for_pid(_target: u32, pid: c_int, out: *mut u32) -> c_int {
    if out.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    if pid as u32 == std::process::id() {
        unsafe { *out = TASK_SELF };
        return KERN_SUCCESS;
    }
    KERN_FAILURE
}

pub extern "C" fn darwin_pid_for_task(task: u32, pid_out: *mut c_int) -> c_int {
    if pid_out.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    match pid_of(task) {
        Some(pid) => {
            unsafe { *pid_out = pid as c_int };
            KERN_SUCCESS
        }
        None => KERN_FAILURE,
    }
}

/// What `task_info` reports, read from procfs.
#[derive(Default, Debug)]
struct ProcStats {
    virtual_size: u64,
    resident: u64,
    resident_peak: u64,
    footprint: u64,
    user_us: u64,
    system_us: u64,
    minor_faults: u64,
    major_faults: u64,
    context_switches: u64,
}

fn proc_stats(pid: u32) -> Option<ProcStats> {
    extern "C" {
        fn sysconf(name: c_int) -> i64;
    }
    let page = 4096u64.max(unsafe { sysconf(30) } as u64); // _SC_PAGESIZE
    let ticks = (unsafe { sysconf(2) } as u64).max(1); // _SC_CLK_TCK
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let f: Vec<&str> = stat.rsplit_once(") ")?.1.split_whitespace().collect();
    let num = |i: usize| f.get(i).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
    let kb = |key: &str| {
        status
            .lines()
            .find_map(|l| l.strip_prefix(key))
            .and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())
            .unwrap_or(0)
            * 1024
    };
    let count = |key: &str| status.lines().find_map(|l| l.strip_prefix(key)).and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(0);
    let statm = std::fs::read_to_string(format!("/proc/{pid}/statm")).unwrap_or_default();
    let mut sm = statm.split_whitespace().map(|v| v.parse::<u64>().unwrap_or(0));
    let (size, resident) = (sm.next().unwrap_or(0) * page, sm.next().unwrap_or(0) * page);
    // stat fields after "(comm) ": state=0 ... minflt=7 majflt=9 utime=11 stime=12 num_threads=17
    Some(ProcStats {
        virtual_size: size,
        resident,
        resident_peak: kb("VmHWM:").max(resident),
        // Darwin's phys_footprint: private memory, compressed or swapped included.
        footprint: kb("RssAnon:") + kb("RssShmem:") + kb("VmSwap:"),
        user_us: num(11) * 1_000_000 / ticks,
        system_us: num(12) * 1_000_000 / ticks,
        minor_faults: num(7),
        major_faults: num(9),
        context_switches: count("voluntary_ctxt_switches:") + count("nonvoluntary_ctxt_switches:"),
    })
}

/// Writes 32-bit words into the caller's `natural_t` buffer, up to its capacity.
struct Out {
    buf: *mut u32,
    cap: usize,
    len: usize,
}

impl Out {
    fn u32(&mut self, v: u32) {
        if self.len < self.cap {
            unsafe { *self.buf.add(self.len) = v };
        }
        self.len += 1;
    }
    fn u64(&mut self, v: u64) {
        self.u32(v as u32);
        self.u32((v >> 32) as u32);
    }
    /// `time_value_t { integer_t seconds; integer_t microseconds; }`
    fn time(&mut self, us: u64) {
        self.u32((us / 1_000_000) as u32);
        self.u32((us % 1_000_000) as u32);
    }
}

pub extern "C" fn darwin_task_info(task: u32, flavor: u32, info_out: *mut u32, count_inout: *mut u32) -> c_int {
    if info_out.is_null() || count_inout.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    let Some(pid) = pid_of(task) else { return KERN_INVALID_ARGUMENT };
    let Some(st) = proc_stats(pid) else { return KERN_FAILURE };
    let cap = unsafe { *count_inout } as usize;
    let mut o = Out { buf: info_out, cap, len: 0 };
    const POLICY_TIMESHARE: u32 = 1;
    let needed = match flavor {
        MACH_TASK_BASIC_INFO => {
            o.u64(st.virtual_size);
            o.u64(st.resident);
            o.u64(st.resident_peak);
            o.time(st.user_us);
            o.time(st.system_us);
            o.u32(POLICY_TIMESHARE);
            o.u32(0); // suspend_count
            12
        }
        TASK_BASIC_INFO_64 => {
            // #pragma pack(4): suspend_count, virtual_size, resident_size, user/system time, policy
            o.u32(0);
            o.u64(st.virtual_size);
            o.u64(st.resident);
            o.time(st.user_us);
            o.time(st.system_us);
            o.u32(POLICY_TIMESHARE);
            10
        }
        TASK_BASIC_INFO_32 => {
            o.u32(0);
            o.u32(st.virtual_size.min(u32::MAX as u64) as u32);
            o.u32(st.resident.min(u32::MAX as u64) as u32);
            o.time(st.user_us);
            o.time(st.system_us);
            o.u32(POLICY_TIMESHARE);
            8
        }
        TASK_THREAD_TIMES_INFO => {
            o.time(st.user_us);
            o.time(st.system_us);
            4
        }
        TASK_EVENTS_INFO => {
            o.u32((st.minor_faults + st.major_faults) as u32); // faults
            o.u32(st.major_faults as u32); // pageins
            o.u32(0); // cow_faults: not counted by Linux
            o.u32(0); // messages_sent
            o.u32(0); // messages_received
            o.u32(0); // syscalls_mach
            o.u32(0); // syscalls_unix
            o.u32(st.context_switches as u32); // csw
            8
        }
        TASK_VM_INFO => {
            o.u64(st.virtual_size);
            o.u32(0); // region_count
            o.u32(4096); // page_size
            o.u64(st.resident);
            o.u64(st.resident_peak);
            for _ in 0..2 {
                o.u64(0); // device, device_peak
            }
            o.u64(st.footprint); // internal
            o.u64(st.footprint); // internal_peak
            o.u64(st.resident.saturating_sub(st.footprint)); // external
            o.u64(st.resident.saturating_sub(st.footprint)); // external_peak
            for _ in 0..8 {
                o.u64(0); // reusable(+peak), purgeable volatile x3, compressed(+peak, lifetime)
            }
            o.u64(st.footprint); // phys_footprint
            o.u64(0x1000); // min_address
            o.u64(0x7fff_ffff_f000); // max_address
            0
        }
        TASK_DYLD_INFO => {
            let (addr, size) = dyld_all_image_infos_ptr();
            o.u64(addr);
            o.u64(size);
            o.u32(TASK_DYLD_ALL_IMAGE_INFO_64);
            5
        }
        _ => return KERN_INVALID_ARGUMENT,
    };
    // Fixed-size flavors need the whole structure; TASK_VM_INFO is versioned by count.
    if cap < needed || cap == 0 {
        return KERN_INVALID_ARGUMENT;
    }
    unsafe { *count_inout = o.len.min(cap) as u32 };
    KERN_SUCCESS
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    let entries: &[(&'static str, usize)] = &[
        ("_task_name_for_pid", darwin_task_name_for_pid as *const () as usize),
        ("_task_for_pid", darwin_task_for_pid as *const () as usize),
        ("_pid_for_task", darwin_pid_for_task as *const () as usize),
        ("_task_info", darwin_task_info as *const () as usize),
    ];
    for &(name, addr) in entries {
        syms.insert(name, addr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_name_ports_and_task_info_report_real_processes() {
        let mut child = std::process::Command::new("sleep").arg("2").spawn().unwrap();
        let mut name = 0u32;
        assert_eq!(darwin_task_name_for_pid(1, child.id() as c_int, &mut name), KERN_SUCCESS);
        let mut pid = 0;
        assert_eq!(darwin_pid_for_task(name, &mut pid), KERN_SUCCESS);
        assert_eq!(pid as u32, child.id());
        assert_eq!(darwin_task_for_pid(1, child.id() as c_int, &mut name), KERN_FAILURE);
        assert_eq!(darwin_task_name_for_pid(1, 1, &mut name), KERN_FAILURE, "init belongs to root");

        let mut info = [0u32; 12];
        let mut count = 12u32;
        assert_eq!(darwin_task_info(TASK_SELF, MACH_TASK_BASIC_INFO, info.as_mut_ptr(), &mut count), KERN_SUCCESS);
        assert_eq!(count, 12);
        let resident = info[2] as u64 | (info[3] as u64) << 32;
        assert!(resident > 1 << 20, "resident size of the test process: {resident}");
        let mut vm = [0u32; 42];
        let mut count = 42u32;
        assert_eq!(darwin_task_info(TASK_SELF, TASK_VM_INFO, vm.as_mut_ptr(), &mut count), KERN_SUCCESS);
        let footprint = vm[36] as u64 | (vm[37] as u64) << 32;
        assert!(footprint > 0);
        let mut dyld = [0u32; 5];
        let mut dyld_count = 5u32;
        assert_eq!(darwin_task_info(TASK_SELF, TASK_DYLD_INFO, dyld.as_mut_ptr(), &mut dyld_count), KERN_SUCCESS);
        assert_eq!(dyld_count, 5);
        assert_eq!(dyld[4], TASK_DYLD_ALL_IMAGE_INFO_64);
        let all_infos_addr = dyld[0] as u64 | (dyld[1] as u64) << 32;
        let dyld_hdr_addr = unsafe { *((all_infos_addr + 0x20) as *const usize) };
        assert_eq!(unsafe { *(dyld_hdr_addr as *const u32) }, 0xfeed_facf);
        assert_eq!(darwin_task_info(TASK_SELF, 999, vm.as_mut_ptr(), &mut count), KERN_INVALID_ARGUMENT);
        child.kill().ok();
        child.wait().ok();
    }
}
