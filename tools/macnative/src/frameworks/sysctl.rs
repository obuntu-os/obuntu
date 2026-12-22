//! `sysctl` / `sysctlbyname` for the hw.* and kern.* names programs ask about.

use super::abi::{self, fp};
use std::ffi::{c_char, CStr};

fn cstr_out(s: &str, oldp: *mut u8, oldlenp: *mut usize) -> i32 {
    let bytes = s.as_bytes();
    let need = bytes.len() + 1;
    if !oldlenp.is_null() && oldp.is_null() {
        unsafe { *oldlenp = need };
        return 0;
    }
    if oldp.is_null() || oldlenp.is_null() {
        return 0;
    }
    let cap = unsafe { *oldlenp };
    if cap < need {
        unsafe { *oldlenp = need };
        abi::set_mac_errno(abi::MAC_ENOMEM);
        return -1;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), oldp, bytes.len());
        *oldp.add(bytes.len()) = 0;
        *oldlenp = need;
    }
    0
}

fn int_out(v: u64, wide: bool, oldp: *mut u8, oldlenp: *mut usize) -> i32 {
    let n = if wide { 8 } else { 4 };
    if !oldlenp.is_null() && oldp.is_null() {
        unsafe { *oldlenp = n };
        return 0;
    }
    if oldp.is_null() || oldlenp.is_null() {
        return 0;
    }
    if unsafe { *oldlenp } < n {
        abi::set_mac_errno(abi::MAC_ENOMEM);
        return -1;
    }
    unsafe {
        if wide {
            std::ptr::copy_nonoverlapping(v.to_le_bytes().as_ptr(), oldp, 8);
        } else {
            std::ptr::copy_nonoverlapping((v as u32).to_le_bytes().as_ptr(), oldp, 4);
        }
        *oldlenp = n;
    }
    0
}

fn ncpu() -> u64 {
    std::thread::available_parallelism().map(|n| n.get() as u64).unwrap_or(1)
}

fn mem_bytes() -> u64 {
    let text = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            let kb: u64 = rest.split_whitespace().next().unwrap_or("0").parse().unwrap_or(0);
            return kb * 1024;
        }
    }
    0
}

fn hostname() -> String {
    let mut buf = [0u8; 256];
    unsafe extern "C" { fn gethostname(b: *mut u8, n: usize) -> i32; }
    unsafe { gethostname(buf.as_mut_ptr(), buf.len()) };
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..n]).into_owned()
}

fn answer(name: &str, oldp: *mut u8, oldlenp: *mut usize) -> i32 {
    let cpus = ncpu();
    let mem = mem_bytes();
    match name {
        "hw.machine" | "hw.machine_arch" => cstr_out("x86_64", oldp, oldlenp),
        "hw.model" => cstr_out("MacPro7,1", oldp, oldlenp),
        "hw.ncpu" | "hw.logicalcpu" | "hw.logicalcpu_max" | "hw.activecpu" | "hw.availcpu" => int_out(cpus, false, oldp, oldlenp),
        "hw.physicalcpu" | "hw.physicalcpu_max" => int_out(hw::topology().0, false, oldp, oldlenp),
        "hw.packages" => int_out(hw::topology().1, false, oldp, oldlenp),
        "hw.byteorder" => int_out(1234, false, oldp, oldlenp),
        "hw.pagesize" | "hw.pagesize32" => int_out(4096, false, oldp, oldlenp),
        "hw.memsize" | "hw.memsize_physical" => int_out(mem, true, oldp, oldlenp),
        "hw.physmem" | "hw.usermem" => int_out(mem.min(u32::MAX as u64), false, oldp, oldlenp),
        "hw.cachelinesize" => int_out(hw::cache_line(), true, oldp, oldlenp),
        "hw.l1icachesize" => int_out(hw::cache(1, "Instruction"), true, oldp, oldlenp),
        "hw.l1dcachesize" => int_out(hw::cache(1, "Data"), true, oldp, oldlenp),
        "hw.l2cachesize" => int_out(hw::cache(2, "Unified"), true, oldp, oldlenp),
        "hw.l3cachesize" => match hw::cache(3, "Unified") {
            0 => {
                abi::set_mac_errno(abi::MAC_ENOENT);
                -1
            }
            v => int_out(v, true, oldp, oldlenp),
        },
        "hw.cpufrequency" | "hw.cpufrequency_max" => int_out(hw::freq_hz("cpuinfo_max_freq"), true, oldp, oldlenp),
        "hw.cpufrequency_min" => int_out(hw::freq_hz("cpuinfo_min_freq"), true, oldp, oldlenp),
        "hw.tbfrequency" => int_out(1_000_000_000, true, oldp, oldlenp), // mach_absolute_time is in ns
        _ if name.starts_with("hw.optional.") => match hw::optional(&name["hw.optional.".len()..]) {
            Some(v) => int_out(v as u64, false, oldp, oldlenp),
            None => {
                abi::set_mac_errno(abi::MAC_ENOENT);
                -1
            }
        },
        "machdep.cpu.brand_string" => cstr_out(&hw::cpuinfo("model name"), oldp, oldlenp),
        "machdep.cpu.vendor" => cstr_out(&hw::cpuinfo("vendor_id"), oldp, oldlenp),
        "machdep.cpu.family" => int_out(hw::cpuinfo("cpu family").parse().unwrap_or(0), false, oldp, oldlenp),
        "machdep.cpu.model" => int_out(hw::cpuinfo("model").parse().unwrap_or(0), false, oldp, oldlenp),
        "machdep.cpu.stepping" => int_out(hw::cpuinfo("stepping").parse().unwrap_or(0), false, oldp, oldlenp),
        "machdep.cpu.core_count" | "machdep.cpu.cores_per_package" => int_out(hw::topology().0, false, oldp, oldlenp),
        "machdep.cpu.thread_count" | "machdep.cpu.logical_per_package" => int_out(cpus, false, oldp, oldlenp),
        "machdep.cpu.cache.linesize" => int_out(hw::cache_line(), false, oldp, oldlenp),
        "machdep.cpu.cache.size" => int_out(hw::cache(2, "Unified") / 1024, false, oldp, oldlenp),
        "machdep.cpu.features" => cstr_out(&hw::feature_string(), oldp, oldlenp),
        "hw.cpu64bit_capable" => int_out(1, false, oldp, oldlenp),
        "hw.cpufamily" => int_out(0x5aeb9835, false, oldp, oldlenp), // a recent Intel family id
        "kern.ostype" => cstr_out("Darwin", oldp, oldlenp),
        "kern.osrelease" => cstr_out(super::macos_version::DARWIN_RELEASE, oldp, oldlenp),
        "kern.osproductversion" => cstr_out(super::macos_version::PRODUCT, oldp, oldlenp),
        "kern.osversion" => cstr_out(super::macos_version::BUILD, oldp, oldlenp),
        "kern.version" => cstr_out(super::macos_version::DARWIN_VERSION, oldp, oldlenp),
        "kern.hostname" => {
            let h = hostname();
            cstr_out(&h, oldp, oldlenp)
        }
        "kern.osrev" | "kern.osrevision" => int_out(((super::macos_version::MAJOR as u64 + 9) << 16) | ((super::macos_version::MINOR as u64) << 8), false, oldp, oldlenp),
        "kern.maxproc" => int_out(4096, false, oldp, oldlenp),
        "kern.maxfiles" | "kern.maxfilesperproc" => int_out(10240, false, oldp, oldlenp),
        "kern.argmax" => int_out(256 * 1024, false, oldp, oldlenp),
        "kern.hv_vmm_present" | "kern.hv_support" => int_out(0, false, oldp, oldlenp),
        "kern.secure_kernel" => int_out(0, false, oldp, oldlenp),
        "sysctl.proc_translated" => int_out(0, false, oldp, oldlenp),
        "vm.swapusage" => {
            // macOS struct xsw_usage { uint64_t total, avail, used; uint32_t pagesize; uint32_t encrypted; } (32 bytes)
            let mut total: u64 = 0;
            let mut avail: u64 = 0;
            if let Ok(mem) = std::fs::read_to_string("/proc/meminfo") {
                for line in mem.lines() {
                    if let Some(rest) = line.strip_prefix("SwapTotal:") {
                        if let Some(kb) = rest.split_whitespace().next().and_then(|s| s.parse::<u64>().ok()) {
                            total = kb * 1024;
                        }
                    } else if let Some(rest) = line.strip_prefix("SwapFree:") {
                        if let Some(kb) = rest.split_whitespace().next().and_then(|s| s.parse::<u64>().ok()) {
                            avail = kb * 1024;
                        }
                    }
                }
            }
            let used = total.saturating_sub(avail);
            let mut out = [0u8; 32];
            out[0..8].copy_from_slice(&total.to_le_bytes());
            out[8..16].copy_from_slice(&avail.to_le_bytes());
            out[16..24].copy_from_slice(&used.to_le_bytes());
            out[24..28].copy_from_slice(&4096u32.to_le_bytes());
            out[28..32].copy_from_slice(&0u32.to_le_bytes());
            if !oldlenp.is_null() && oldp.is_null() {
                unsafe { *oldlenp = 32 };
                return 0;
            }
            if !oldp.is_null() && !oldlenp.is_null() && unsafe { *oldlenp } >= 32 {
                unsafe {
                    std::ptr::copy_nonoverlapping(out.as_ptr(), oldp, 32);
                    *oldlenp = 32;
                }
                return 0;
            }
            return -1;
        }
        "kern.boottime" => {
            // timeval, both zero is acceptable; fill from /proc/uptime roughly as now - uptime
            let mut v = [0u8; 16];
            if let Ok(up) = std::fs::read_to_string("/proc/uptime") {
                let sec = up.split_whitespace().next().unwrap_or("0").parse::<f64>().unwrap_or(0.0) as i64;
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
                let boot = now.saturating_sub(sec);
                v[..8].copy_from_slice(&boot.to_le_bytes());
            }
            if !oldlenp.is_null() && oldp.is_null() {
                unsafe { *oldlenp = 16 };
                return 0;
            }
            if !oldp.is_null() && !oldlenp.is_null() && unsafe { *oldlenp } >= 16 {
                unsafe {
                    std::ptr::copy_nonoverlapping(v.as_ptr(), oldp, 16);
                    *oldlenp = 16;
                }
                0
            } else {
                0
            }
        }
        "sysctl.proc_cputype" => int_out(0x0100_0007, false, oldp, oldlenp),
        _ => {
            abi::set_mac_errno(abi::MAC_ENOENT);
            -1
        }
    }
}

fn dynamic_mib_table() -> &'static std::sync::Mutex<Vec<String>> {
    static TAB: std::sync::OnceLock<std::sync::Mutex<Vec<String>>> = std::sync::OnceLock::new();
    TAB.get_or_init(|| std::sync::Mutex::new(Vec::new()))
}

fn mib_name(name: *const i32, len: u32) -> Option<String> {
    if name.is_null() || len == 0 {
        return None;
    }
    let n = unsafe { std::slice::from_raw_parts(name, len as usize) };
    let (a, b) = (n.first().copied().unwrap_or(0), n.get(1).copied().unwrap_or(0));
    if a == 99 && b >= 0 {
        let g = dynamic_mib_table().lock().unwrap_or_else(|e| e.into_inner());
        return g.get(b as usize).cloned();
    }
    Some(match (a, b) {
        (6, 1) => "hw.machine".into(),
        (6, 2) => "hw.model".into(),
        (6, 3) => "hw.ncpu".into(),
        (6, 4) => "hw.byteorder".into(),
        (6, 5) => "hw.physmem".into(),
        (6, 6) => "hw.usermem".into(),
        (6, 7) => "hw.pagesize".into(),
        (6, 24) => "hw.memsize".into(),
        (6, 25) => "hw.activecpu".into(),
        (1, 1) => "kern.ostype".into(),
        (1, 2) => "kern.osrelease".into(),
        (1, 3) => "kern.osrev".into(),
        (1, 4) => "kern.version".into(),
        (1, 10) => "kern.hostname".into(),
        (1, 21) => "kern.boottime".into(),
        (1, 65) => "kern.osversion".into(),
        (1, 72) => "kern.osproductversion".into(),
        _ => return None,
    })
}

pub(crate) extern "C" fn sysctlnametomib(name: *const c_char, mibp: *mut i32, sizep: *mut usize) -> i32 {
    if name.is_null() || sizep.is_null() {
        abi::set_mac_errno(abi::MAC_EINVAL);
        return -1;
    }
    let s = unsafe { CStr::from_ptr(name) }.to_string_lossy();
    let pair: [i32; 2] = match s.as_ref() {
        "hw.machine" => [6, 1],
        "hw.model" => [6, 2],
        "hw.ncpu" => [6, 3],
        "hw.byteorder" => [6, 4],
        "hw.physmem" => [6, 5],
        "hw.usermem" => [6, 6],
        "hw.pagesize" => [6, 7],
        "hw.memsize" => [6, 24],
        "hw.activecpu" => [6, 25],
        "kern.ostype" => [1, 1],
        "kern.osrelease" => [1, 2],
        "kern.osrev" => [1, 3],
        "kern.version" => [1, 4],
        "kern.hostname" => [1, 10],
        "kern.boottime" => [1, 21],
        "kern.osversion" => [1, 65],
        "kern.osproductversion" => [1, 72],
        other => {
            // Verify `answer` knows this key before assigning a dynamic MIB.
            let mut probe_len = 0usize;
            if answer(other, std::ptr::null_mut(), &mut probe_len) != 0 {
                return -1;
            }
            let mut g = dynamic_mib_table().lock().unwrap_or_else(|e| e.into_inner());
            let idx = if let Some(pos) = g.iter().position(|x| x == other) {
                pos
            } else {
                g.push(other.to_string());
                g.len() - 1
            };
            [99, idx as i32]
        }
    };
    let cap = unsafe { *sizep };
    if cap < 2 {
        unsafe { *sizep = 2 };
        abi::set_mac_errno(abi::MAC_ENOMEM);
        return -1;
    }
    if !mibp.is_null() {
        unsafe {
            *mibp = pair[0];
            *mibp.add(1) = pair[1];
        }
    }
    unsafe { *sizep = 2 };
    0
}

pub(crate) extern "C" fn sysctlbyname(name: *const c_char, oldp: *mut u8, oldlenp: *mut usize, _newp: *mut u8, _newlen: usize) -> i32 {
    if name.is_null() {
        abi::set_mac_errno(abi::MAC_EINVAL);
        return -1;
    }
    let s = unsafe { CStr::from_ptr(name) }.to_string_lossy();
    answer(&s, oldp, oldlenp)
}

fn fill_kinfo_proc(pid: i32, oldp: *mut u8, oldlenp: *mut usize) -> i32 {
    // Darwin x86_64 `struct kinfo_proc` is 648 bytes:
    //   kp_proc.p_flag @ 32 (i32: P_LP64 = 0x4; P_TRACED = 0x800 omitted)
    //   kp_proc.p_stat @ 36 (u8: SRUN = 2)
    //   kp_proc.p_pid  @ 40 (i32)
    //   kp_proc.p_comm @ 243 ([u8; 17])
    //   kp_eproc.e_pcred.p_ruid @ 344 (u32), p_svuid @ 348 (u32)
    //   kp_eproc.e_ucred.cr_uid @ 388 (u32)
    //   kp_eproc.e_ppid @ 560 (i32)
    const KINFO_PROC_SIZE: usize = 648;
    if !oldlenp.is_null() && oldp.is_null() {
        unsafe { *oldlenp = KINFO_PROC_SIZE };
        return 0;
    }
    if oldp.is_null() || oldlenp.is_null() {
        return 0;
    }
    if unsafe { *oldlenp } < KINFO_PROC_SIZE {
        unsafe { *oldlenp = KINFO_PROC_SIZE };
        abi::set_mac_errno(abi::MAC_ENOMEM);
        return -1;
    }
    let mut buf = [0u8; KINFO_PROC_SIZE];
    unsafe extern "C" {
        fn getpid() -> i32;
        fn getppid() -> i32;
        fn getuid() -> u32;
        fn geteuid() -> u32;
    }
    let target_pid = if pid > 0 { pid } else { unsafe { getpid() } };
    let ppid = if target_pid == unsafe { getpid() } {
        unsafe { getppid() }
    } else {
        std::fs::read_to_string(format!("/proc/{target_pid}/stat"))
            .ok()
            .and_then(|s| {
                s.rsplit_once(')')
                    .and_then(|(_, r)| r.split_whitespace().nth(1))
                    .and_then(|p| p.parse::<i32>().ok())
            })
            .unwrap_or(1)
    };
    let uid = unsafe { getuid() };
    let euid = unsafe { geteuid() };
    buf[32..36].copy_from_slice(&4i32.to_le_bytes()); // P_LP64
    buf[36] = 2; // SRUN
    buf[40..44].copy_from_slice(&target_pid.to_le_bytes());
    if let Ok(comm) = std::fs::read_to_string(format!("/proc/{target_pid}/comm")) {
        let bytes = comm.trim().as_bytes();
        let n = bytes.len().min(16);
        buf[243..243 + n].copy_from_slice(&bytes[..n]);
    }
    buf[344..348].copy_from_slice(&uid.to_le_bytes());
    buf[348..352].copy_from_slice(&euid.to_le_bytes());
    buf[388..392].copy_from_slice(&euid.to_le_bytes());
    buf[560..564].copy_from_slice(&ppid.to_le_bytes());
    unsafe {
        std::ptr::copy_nonoverlapping(buf.as_ptr(), oldp, KINFO_PROC_SIZE);
        *oldlenp = KINFO_PROC_SIZE;
    }
    0
}

/// Darwin `CTL_NET (4), PF_ROUTE (17), 0, AF, NET_RT_IFLIST (3) / NET_RT_IFLIST2 (6), ifindex`:
/// emits Darwin `struct if_msghdr` (112 bytes) + `struct sockaddr_dl` records from `/sys/class/net/*`.
fn fill_net_iflist(ifindex_filter: i32, oldp: *mut u8, oldlenp: *mut usize) -> i32 {
    const RTM_VERSION: u8 = 5;
    const RTM_IFINFO: u8 = 0x0e;
    const RTA_IFP: i32 = 0x10;
    const AF_LINK: u8 = 18;
    const IFT_ETHER: u8 = 6;
    const IFT_LOOP: u8 = 24;
    const IF_MSGHDR_SIZE: usize = 112;

    let mut blob = Vec::new();
    let mut entries: Vec<(u16, String, Vec<u8>, bool)> = Vec::new();
    if let Ok(rd) = std::fs::read_dir("/sys/class/net") {
        for ent in rd.flatten() {
            let name = ent.file_name().to_string_lossy().into_owned();
            let dir = ent.path();
            let idx = std::fs::read_to_string(dir.join("ifindex"))
                .ok()
                .and_then(|s| s.trim().parse::<u16>().ok())
                .unwrap_or(0);
            if idx == 0 || (ifindex_filter > 0 && idx as i32 != ifindex_filter) {
                continue;
            }
            let mac: Vec<u8> = std::fs::read_to_string(dir.join("address"))
                .ok()
                .map(|s| {
                    s.trim()
                        .split(':')
                        .filter_map(|h| u8::from_str_radix(h, 16).ok())
                        .collect()
                })
                .unwrap_or_default();
            let is_lo = name == "lo";
            entries.push((idx, name, mac, is_lo));
        }
    }
    entries.sort_by_key(|(idx, ..)| *idx);

    for (idx, name, mac, is_lo) in entries {
        let nbytes = name.as_bytes();
        let nlen = nbytes.len().min(255);
        let alen = mac.len().min(64);
        let sdl_raw = 8 + nlen + alen;
        let sdl_len = ((sdl_raw + 3) & !3).max(20);
        let msg_len = IF_MSGHDR_SIZE + sdl_len;
        let mut rec = vec![0u8; msg_len];
        // struct if_msghdr: ifm_msglen (u16@0), ifm_version (u8@2), ifm_type (u8@3),
        // ifm_addrs (i32@4), ifm_flags (i32@8), ifm_index (u16@12), ifm_data.ifi_type (u8@16)
        rec[0..2].copy_from_slice(&(msg_len as u16).to_le_bytes());
        rec[2] = RTM_VERSION;
        rec[3] = RTM_IFINFO;
        rec[4..8].copy_from_slice(&RTA_IFP.to_le_bytes());
        let flags: i32 = if is_lo { 0x8049 } else { 0x8863 }; // UP|RUNNING|...
        rec[8..12].copy_from_slice(&flags.to_le_bytes());
        rec[12..14].copy_from_slice(&idx.to_le_bytes());
        rec[16] = if is_lo { IFT_LOOP } else { IFT_ETHER };
        // struct sockaddr_dl at offset IF_MSGHDR_SIZE:
        // sdl_len (u8@0), sdl_family (u8@1), sdl_index (u16@2), sdl_type (u8@4),
        // sdl_nlen (u8@5), sdl_alen (u8@6), sdl_slen (u8@7), sdl_data (@8)
        let sdl = &mut rec[IF_MSGHDR_SIZE..];
        sdl[0] = sdl_len as u8;
        sdl[1] = AF_LINK;
        sdl[2..4].copy_from_slice(&idx.to_le_bytes());
        sdl[4] = if is_lo { IFT_LOOP } else { IFT_ETHER };
        sdl[5] = nlen as u8;
        sdl[6] = alen as u8;
        sdl[7] = 0;
        sdl[8..8 + nlen].copy_from_slice(&nbytes[..nlen]);
        sdl[8 + nlen..8 + nlen + alen].copy_from_slice(&mac[..alen]);
        blob.extend_from_slice(&rec);
    }

    if !oldlenp.is_null() && oldp.is_null() {
        unsafe { *oldlenp = blob.len() };
        return 0;
    }
    if oldp.is_null() || oldlenp.is_null() {
        return 0;
    }
    if unsafe { *oldlenp } < blob.len() {
        unsafe { *oldlenp = blob.len() };
        abi::set_mac_errno(abi::MAC_ENOMEM);
        return -1;
    }
    if !blob.is_empty() {
        unsafe { std::ptr::copy_nonoverlapping(blob.as_ptr(), oldp, blob.len()) };
    }
    unsafe { *oldlenp = blob.len() };
    0
}

pub(crate) extern "C" fn sysctl(name: *const i32, namelen: u32, oldp: *mut u8, oldlenp: *mut usize, newp: *mut u8, newlen: usize) -> i32 {
    if !name.is_null() && namelen >= 3 {
        let n = unsafe { std::slice::from_raw_parts(name, namelen as usize) };
        // CTL_KERN (1), KERN_PROC (14), KERN_PROC_PID (1), pid
        if n[0] == 1 && n[1] == 14 && n[2] == 1 {
            let pid = n.get(3).copied().unwrap_or(0);
            return fill_kinfo_proc(pid, oldp, oldlenp);
        }
        // CTL_NET (4), PF_ROUTE (17), 0, af, op, [arg]
        if n[0] == 4 && n[1] == 17 && namelen >= 5 {
            match n[4] {
                // NET_RT_IFLIST (3) | NET_RT_IFLIST2 (6)
                3 | 6 => {
                    let ifidx = n.get(5).copied().unwrap_or(0);
                    return fill_net_iflist(ifidx, oldp, oldlenp);
                }
                // NET_RT_DUMP (1) | NET_RT_FLAGS (2) | NET_RT_DUMP2 (7): minimal Darwin rt_msghdr (92 bytes)
                1 | 2 | 7 => {
                    const RT_MSGHDR_LEN: usize = 92;
                    if oldlenp.is_null() {
                        abi::set_mac_errno(abi::MAC_EINVAL);
                        return -1;
                    }
                    if oldp.is_null() {
                        unsafe { *oldlenp = RT_MSGHDR_LEN };
                        return 0;
                    }
                    let cap = unsafe { *oldlenp };
                    if cap < RT_MSGHDR_LEN {
                        unsafe { *oldlenp = RT_MSGHDR_LEN };
                        abi::set_mac_errno(abi::MAC_ENOMEM);
                        return -1;
                    }
                    let mut hdr = [0u8; RT_MSGHDR_LEN];
                    hdr[0..2].copy_from_slice(&(RT_MSGHDR_LEN as u16).to_le_bytes()); // rtm_msglen
                    hdr[2] = 5; // RTM_VERSION
                    hdr[3] = 4; // RTM_GET
                    unsafe {
                        std::ptr::copy_nonoverlapping(hdr.as_ptr(), oldp, RT_MSGHDR_LEN);
                        *oldlenp = RT_MSGHDR_LEN;
                    }
                    return 0;
                }
                _ => {}
            }
        }
    }
    match mib_name(name, namelen) {
        Some(n) => {
            let c = std::ffi::CString::new(n).unwrap();
            sysctlbyname(c.as_ptr(), oldp, oldlenp, newp, newlen)
        }
        None => {
            abi::set_mac_errno(abi::MAC_ENOENT);
            -1
        }
    }
}

pub fn resolve(name: &str) -> Option<u64> {
    Some(match name {
        "_sysctl" => fp(sysctl as *const ()),
        "_sysctlbyname" => fp(sysctlbyname as *const ()),
        "_sysctlnametomib" => fp(sysctlnametomib as *const ()),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hw_ncpu_and_machine() {
        let mut n = 0u32;
        let mut len = 4usize;
        let c = c"hw.ncpu";
        assert_eq!(sysctlbyname(c.as_ptr(), &mut n as *mut u32 as *mut u8, &mut len, std::ptr::null_mut(), 0), 0);
        assert!(n >= 1);
        let mut buf = [0u8; 32];
        let mut len = buf.len();
        assert_eq!(sysctlbyname(c"hw.machine".as_ptr(), buf.as_mut_ptr(), &mut len, std::ptr::null_mut(), 0), 0);
        assert!(buf.starts_with(b"x86_64"));
        let mut mib = [6, 3];
        let mut n2 = 0u32;
        let mut len = 4usize;
        assert_eq!(sysctl(mib.as_ptr(), 2, &mut n2 as *mut u32 as *mut u8, &mut len, std::ptr::null_mut(), 0), 0);
        assert_eq!(n, n2);
    }

    #[test]
    fn kern_proc_pid_returns_darwin_kinfo_proc() {
        let pid = std::process::id() as i32;
        let mib = [1i32, 14, 1, pid];
        let mut need = 0usize;
        assert_eq!(sysctl(mib.as_ptr(), 4, std::ptr::null_mut(), &mut need, std::ptr::null_mut(), 0), 0);
        assert_eq!(need, 648);
        let mut buf = [0u8; 648];
        let mut len = buf.len();
        assert_eq!(sysctl(mib.as_ptr(), 4, buf.as_mut_ptr(), &mut len, std::ptr::null_mut(), 0), 0);
        assert_eq!(len, 648);
        let p_flag = i32::from_le_bytes(buf[32..36].try_into().unwrap());
        let p_pid = i32::from_le_bytes(buf[40..44].try_into().unwrap());
        assert_eq!(p_pid, pid);
        assert_eq!(p_flag & 0x800, 0, "P_TRACED should not be set");
    }

    #[test]
    fn pf_route_iflist_and_flags_return_valid_darwin_headers() {
        // NET_RT_IFLIST (3)
        let mib_if = [4i32, 17, 0, 0, 3, 0];
        let mut need = 0usize;
        assert_eq!(sysctl(mib_if.as_ptr(), 6, std::ptr::null_mut(), &mut need, std::ptr::null_mut(), 0), 0);
        assert!(need >= 112, "expected at least one if_msghdr, got {need}");
        let mut buf = vec![0u8; need];
        let mut len = buf.len();
        assert_eq!(sysctl(mib_if.as_ptr(), 6, buf.as_mut_ptr(), &mut len, std::ptr::null_mut(), 0), 0);
        assert_eq!(len, need);
        assert_eq!(buf[2], 5, "RTM_VERSION");
        assert_eq!(buf[3], 0x0e, "RTM_IFINFO");

        // NET_RT_FLAGS (2)
        let mib_fl = [4i32, 17, 0, 2, 2, 0];
        let mut need_rt = 0usize;
        assert_eq!(sysctl(mib_fl.as_ptr(), 6, std::ptr::null_mut(), &mut need_rt, std::ptr::null_mut(), 0), 0);
        assert_eq!(need_rt, 92);
        let mut rt = vec![0u8; need_rt];
        let mut rt_len = rt.len();
        assert_eq!(sysctl(mib_fl.as_ptr(), 6, rt.as_mut_ptr(), &mut rt_len, std::ptr::null_mut(), 0), 0);
        assert_eq!(rt_len, 92);
        assert_eq!(u16::from_le_bytes([rt[0], rt[1]]), 92);
        assert_eq!(rt[2], 5);
    }
}

/// Real hardware facts for sysctl (from /sys, /proc and CPUID).
mod hw {
    use std::collections::BTreeSet;

    fn read(p: &str) -> String {
        std::fs::read_to_string(p).unwrap_or_default().trim().to_string()
    }
    /// (physical cores, packages)
    pub fn topology() -> (u64, u64) {
        let mut cores = BTreeSet::new();
        let mut pkgs = BTreeSet::new();
        if let Ok(rd) = std::fs::read_dir("/sys/devices/system/cpu") {
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().to_string();
                if !n.starts_with("cpu") || !n[3..].chars().all(|c| c.is_ascii_digit()) || n.len() == 3 {
                    continue;
                }
                let t = e.path().join("topology");
                let pkg = read(&t.join("physical_package_id").to_string_lossy());
                let core = read(&t.join("core_id").to_string_lossy());
                let die = read(&t.join("die_id").to_string_lossy());
                if !core.is_empty() {
                    cores.insert((pkg.clone(), die, core));
                    pkgs.insert(pkg);
                }
            }
        }
        let c = cores.len().max(1) as u64;
        (c, pkgs.len().max(1) as u64)
    }
    pub fn cache_line() -> u64 {
        read("/sys/devices/system/cpu/cpu0/cache/index0/coherency_line_size").parse().unwrap_or(64)
    }
    /// Cache size in bytes for cpu0's cache of `level` and `kind`, 0 if absent.
    pub fn cache(level: u32, kind: &str) -> u64 {
        for i in 0..8 {
            let b = format!("/sys/devices/system/cpu/cpu0/cache/index{i}");
            if read(&format!("{b}/level")) == level.to_string() && read(&format!("{b}/type")) == kind {
                let s = read(&format!("{b}/size"));
                let (num, mul) = if let Some(k) = s.strip_suffix('K') { (k, 1024) } else if let Some(m) = s.strip_suffix('M') { (m, 1024 * 1024) } else { (s.as_str(), 1) };
                return num.parse::<u64>().unwrap_or(0) * mul;
            }
        }
        0
    }
    pub fn freq_hz(file: &str) -> u64 {
        read(&format!("/sys/devices/system/cpu/cpu0/cpufreq/{file}")).parse::<u64>().unwrap_or(0) * 1000
    }
    pub fn cpuinfo(key: &str) -> String {
        let t = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
        for l in t.lines() {
            if let Some((k, v)) = l.split_once(':') {
                if k.trim() == key {
                    return v.trim().to_string();
                }
            }
        }
        String::new()
    }
    #[cfg(target_arch = "x86_64")]
    fn bits() -> (u32, u32, u32, u32, u32) {
        use std::arch::x86_64::{__cpuid, __cpuid_count};
        let l1 = unsafe { __cpuid(1) };
        let l7 = unsafe { __cpuid_count(7, 0) };
        let e1 = unsafe { __cpuid(0x8000_0001) };
        (l1.ecx, l1.edx, l7.ebx, l7.ecx, e1.ecx)
    }
    #[cfg(not(target_arch = "x86_64"))]
    fn bits() -> (u32, u32, u32, u32, u32) {
        (0, 0, 0, 0, 0)
    }
    /// macOS hw.optional.<name> for Intel: Some(0/1) for names macOS knows, None otherwise.
    pub fn optional(name: &str) -> Option<u32> {
        let (c1, d1, b7, c7, e1) = bits();
        let os_avx = {
            // AVX state enabled by the OS (OSXSAVE + XCR0 bits 1,2)
            #[cfg(target_arch = "x86_64")]
            {
                c1 & (1 << 27) != 0 && unsafe { std::arch::x86_64::_xgetbv(0) } & 6 == 6
            }
            #[cfg(not(target_arch = "x86_64"))]
            {
                false
            }
        };
        let b = |v: u32, n: u32| (v >> n) & 1;
        let v = match name {
            "mmx" => b(d1, 23),
            "sse" => b(d1, 25),
            "sse2" => b(d1, 26),
            "sse3" => b(c1, 0),
            "supplementalsse3" => b(c1, 9),
            "sse4_1" => b(c1, 19),
            "sse4_2" => b(c1, 20),
            "x86_64" => 1,
            "aes" => b(c1, 25),
            "avx1_0" => b(c1, 28) & os_avx as u32,
            "rdrand" => b(c1, 30),
            "f16c" => b(c1, 29),
            "fma" => b(c1, 12) & os_avx as u32,
            "movbe" => b(c1, 22),
            "popcnt" => b(c1, 23),
            "avx2_0" => b(b7, 5) & os_avx as u32,
            "bmi1" => b(b7, 3),
            "bmi2" => b(b7, 8),
            "rtm" => b(b7, 11),
            "hle" => b(b7, 4),
            "adx" => b(b7, 19),
            "mpx" => b(b7, 14),
            "sgx" => b(b7, 2),
            "avx512f" => b(b7, 16) & os_avx as u32,
            "avx512cd" => b(b7, 28) & os_avx as u32,
            "avx512dq" => b(b7, 17) & os_avx as u32,
            "avx512bw" => b(b7, 30) & os_avx as u32,
            "avx512vl" => b(b7, 31) & os_avx as u32,
            "avx512ifma" => b(b7, 21) & os_avx as u32,
            "avx512vbmi" => b(c7, 1) & os_avx as u32,
            "lzcnt" | "abm" => b(e1, 5),
            "enfstrg" => b(b7, 9),
            _ => return None,
        };
        Some(v)
    }
    /// machdep.cpu.features: the macOS-style upper-case feature list.
    pub fn feature_string() -> String {
        let names = [("FPU", "mmx"), ("MMX", "mmx"), ("SSE", "sse"), ("SSE2", "sse2"), ("SSE3", "sse3"), ("SSSE3", "supplementalsse3"),
            ("FMA", "fma"), ("SSE4.1", "sse4_1"), ("SSE4.2", "sse4_2"), ("MOVBE", "movbe"), ("POPCNT", "popcnt"), ("AES", "aes"),
            ("AVX1.0", "avx1_0"), ("RDRAND", "rdrand"), ("F16C", "f16c")];
        names.iter().filter(|(_, k)| optional(k) == Some(1)).map(|(n, _)| *n).collect::<Vec<_>>().join(" ")
    }
}
