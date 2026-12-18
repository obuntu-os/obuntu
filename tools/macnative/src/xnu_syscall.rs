//! Intercept raw x86_64 XNU `syscall` instructions emitted directly by macOS binaries
//! (e.g. `libwidevinecdm.dylib` DRM modules that bypass `libSystem.B.dylib` stubs).
//!
//! Uses a 7-instruction Linux `seccomp-bpf` filter (`SECCOMP_RET_TRAP` for
//! `0x0100_0000 <= nr < 0x0400_0000`, `SECCOMP_RET_ALLOW` for every normal Linux
//! syscall) so Linux/glibc/Vulkan/PipeWire/Wayland syscalls pay zero trap overhead,
//! while raw Darwin Mach traps (`0x0100_0000 | n`) and BSD syscalls
//! (`0x0200_0000 | n`) deliver `SIGSYS` (`SYS_SECCOMP`) and are translated directly
//! into Obuntu's existing Mach/IPC/BSD shims.

use crate::frameworks::{abi, ipc, libc_shim, mach, sysctl};
use std::ffi::{c_char, c_void};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

const XNU_RING_LEN: usize = 32;
#[derive(Clone, Copy)]
struct XnuRec {
    rip: u64,
    full_nr: u32,
    err: u8,
    a0: u64,
    a1: u64,
    a2: u64,
    ret: i64,
}
static mut XNU_RING: [XnuRec; XNU_RING_LEN] = [XnuRec { rip: 0, full_nr: 0, err: 0, a0: 0, a1: 0, a2: 0, ret: 0 }; XNU_RING_LEN];
static XNU_RING_IDX: AtomicUsize = AtomicUsize::new(0);

fn record_xnu(rip: u64, full_nr: u32, a0: u64, a1: u64, a2: u64, ret: i64, err: bool) {
    let idx = XNU_RING_IDX.fetch_add(1, Ordering::Relaxed) % XNU_RING_LEN;
    unsafe {
        XNU_RING[idx] = XnuRec { rip, full_nr, err: err as u8, a0, a1, a2, ret };
    }
}

/// JSON dump of the last 32 raw XNU syscalls executed by this process (for `obuntu-mac diag xnu <pid>`).
pub fn recent_xnu_json() -> String {
    let total = XNU_RING_IDX.load(Ordering::Relaxed);
    let count = total.min(XNU_RING_LEN);
    let start = total.saturating_sub(count);
    let mut out = String::from("[");
    for i in 0..count {
        if i > 0 {
            out.push(',');
        }
        let rec = unsafe { XNU_RING[(start + i) % XNU_RING_LEN] };
        let sym = crate::loader::describe(rec.rip);
        let class = rec.full_nr >> 24;
        let nr = rec.full_nr & 0x00ff_ffff;
        out.push_str(&format!(
            "{{\"seq\":{},\"class\":{class},\"nr\":{nr},\"full\":\"{:#x}\",\"rip\":\"{}\",\"a0\":\"{:#x}\",\"a1\":\"{:#x}\",\"a2\":\"{:#x}\",\"ret\":{},\"err\":{}}}",
            start + i,
            rec.full_nr,
            crate::telemetry::json_escape(&sym),
            rec.a0,
            rec.a1,
            rec.a2,
            rec.ret,
            rec.err != 0,
        ));
    }
    out.push(']');
    out
}

const SIGSYS: i32 = 31;
const SYS_SECCOMP: i32 = 1;
const SA_SIGINFO: i32 = 4;

// Linux x86_64 ucontext_t -> uc_mcontext.gregs (verified against <sys/ucontext.h>).
const GREGS_OFF: usize = 40;
const REG_R8: usize = 0;
const REG_R9: usize = 1;
const REG_R10: usize = 2;
const REG_R11: usize = 3;
const REG_R12: usize = 4;
const REG_R13: usize = 5;
const REG_R14: usize = 6;
const REG_R15: usize = 7;
const REG_RDI: usize = 8;
const REG_RSI: usize = 9;
const REG_RBP: usize = 10;
const REG_RBX: usize = 11;
const REG_RDX: usize = 12;
const REG_RAX: usize = 13;
const REG_RCX: usize = 14;
const REG_RSP: usize = 15;
const REG_RIP: usize = 16;
const REG_EFL: usize = 17;

// siginfo_t offsets on Linux x86_64.
const SI_CODE_OFF: usize = 8;
const SI_SYSCALL_OFF: usize = 24;

// Linux prctl / seccomp constants.
const PR_SET_NO_NEW_PRIVS: i32 = 38;
const SYS_SECCOMP_NR: i64 = 317;
const SECCOMP_SET_MODE_FILTER: u64 = 1;
const SECCOMP_RET_ALLOW: u32 = 0x7fff_0000;
const SECCOMP_RET_TRAP: u32 = 0x0003_0000;
const AUDIT_ARCH_X86_64: u32 = 0xc000_003e;

// XNU syscall classes (bits 31..24 of RAX).
const SYSCALL_CLASS_MACH: u32 = 1;
const SYSCALL_CLASS_UNIX: u32 = 2;
const SYSCALL_CLASS_MDEP: u32 = 3;

// XNU Mach message flags & error codes.
const MACH_SEND_MSG: i32 = 1;
const MACH_RCV_MSG: i32 = 2;
const MACH_MSG_SUCCESS: i32 = 0;
const KERN_SUCCESS: i32 = 0;
const KERN_FAILURE: i32 = 5;
const KERN_INVALID_ARGUMENT: i32 = 4;

#[repr(C)]
struct SockFilter {
    code: u16,
    jt: u8,
    jf: u8,
    k: u32,
}

#[repr(C)]
struct SockFprog {
    len: u16,
    _pad: [u8; 6],
    filter: *const SockFilter,
}

extern "C" {
    fn prctl(option: i32, arg2: u64, arg3: u64, arg4: u64, arg5: u64) -> i32;
    fn syscall(num: i64, ...) -> i64;
    fn sigaction(sig: i32, act: *const u8, old: *mut u8) -> i32;
    fn getpid() -> i32;
    fn getppid() -> i32;
    fn getuid() -> u32;
    fn geteuid() -> u32;
    fn getgid() -> u32;
    fn getegid() -> u32;
    fn gettid() -> i32;
    fn access(path: *const c_char, mode: i32) -> i32;
    fn madvise(addr: *mut c_void, len: usize, advice: i32) -> i32;
    fn getrandom(buf: *mut c_void, len: usize, flags: u32) -> isize;
    fn clock_nanosleep(clockid: i32, flags: i32, req: *const [i64; 2], rem: *mut [i64; 2]) -> i32;
    fn _exit(status: i32) -> !;
}

static INSTALLED: AtomicBool = AtomicBool::new(false);

fn trace_enabled() -> bool {
    crate::telemetry::trace_xnu()
}

/// Install the `SIGSYS` handler and `seccomp-bpf` filter (idempotent).
/// Only traps raw x86_64 XNU syscalls (`0x0100_0000..0x0400_0000`).
pub fn install() {
    #[cfg(not(target_arch = "x86_64"))]
    {
        return;
    }
    #[cfg(target_arch = "x86_64")]
    {
        if std::env::var_os("OBUNTU_MAC_TRACE_XNU").is_some() {
            crate::telemetry::set_trace_flag("xnu", true);
        }
        if INSTALLED.swap(true, Ordering::SeqCst) {
            return;
        }
        // 1. Register SIGSYS handler with SA_SIGINFO before activating seccomp.
        let mut act = [0u8; 152];
        act[0..8].copy_from_slice(&(sigsys_handler as usize as u64).to_le_bytes());
        // Linux x86_64 struct sigaction: sa_flags is at offset 136 (after sa_handler[8] + sa_mask[128]).
        act[136..140].copy_from_slice(&SA_SIGINFO.to_le_bytes());
        let rc = unsafe { sigaction(SIGSYS, act.as_ptr(), std::ptr::null_mut()) };
        if rc != 0 {
            eprintln!("obuntu-mac: xnu_syscall sigaction(SIGSYS) failed");
            return;
        }

        // 2. Allow unprivileged seccomp filter installation.
        let _ = unsafe { prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) };

        // 3. Install BPF filter: trap only x86_64 syscalls with 0x0100_0000 <= nr < 0x0400_0000.
        static FILTER: [SockFilter; 7] = [
            // A = seccomp_data.arch (offset 4)
            SockFilter { code: 0x20, jt: 0, jf: 0, k: 4 },
            // if A == AUDIT_ARCH_X86_64 -> [2] else -> [6] (ALLOW)
            SockFilter { code: 0x15, jt: 0, jf: 4, k: AUDIT_ARCH_X86_64 },
            // A = seccomp_data.nr (offset 0)
            SockFilter { code: 0x20, jt: 0, jf: 0, k: 0 },
            // if A >= 0x0100_0000 -> [4] else -> [6] (ALLOW)
            SockFilter { code: 0x35, jt: 0, jf: 2, k: 0x0100_0000 },
            // if A >= 0x0400_0000 -> [6] (ALLOW) else -> [5] (TRAP)
            SockFilter { code: 0x35, jt: 1, jf: 0, k: 0x0400_0000 },
            // return SECCOMP_RET_TRAP
            SockFilter { code: 0x06, jt: 0, jf: 0, k: SECCOMP_RET_TRAP },
            // return SECCOMP_RET_ALLOW
            SockFilter { code: 0x06, jt: 0, jf: 0, k: SECCOMP_RET_ALLOW },
        ];
        let prog = SockFprog {
            len: FILTER.len() as u16,
            _pad: [0; 6],
            filter: FILTER.as_ptr(),
        };
        let r = unsafe { syscall(SYS_SECCOMP_NR, SECCOMP_SET_MODE_FILTER, 0u64, &prog as *const SockFprog) };
        if r != 0 {
            eprintln!("obuntu-mac: xnu_syscall seccomp filter failed (rc={r})");
        }
    }
}

/// Write a standard MIG error/simple reply directly into the caller's message buffer.
fn write_mig_reply(header: *mut u8, rcv_size: u32, req_id: u32, ret_code: i32, payload: &[u8]) -> i32 {
    let total = 36 + payload.len();
    if header.is_null() || (rcv_size as usize) < total {
        return 0x1000_4004; // MACH_RCV_TOO_LARGE
    }
    unsafe {
        std::ptr::write_bytes(header, 0, total);
        // msgh_bits: MACH_MSGH_BITS(MACH_MSG_TYPE_MOVE_SEND_ONCE, 0) = 0x12
        (header as *mut u32).write_unaligned(0x12);
        // msgh_size
        (header.add(4) as *mut u32).write_unaligned(total as u32);
        // msgh_remote_port = 0, msgh_local_port = 0, msgh_voucher_port = 0
        // msgh_id = req_id + 100
        (header.add(20) as *mut u32).write_unaligned(req_id.wrapping_add(100));
        // NDR_record at offset 24 (8 bytes: 0, 0, 0, 0, 1, 0, 0, 0)
        header.add(28).write(1);
        // RetCode at offset 32
        (header.add(32) as *mut i32).write_unaligned(ret_code);
        if !payload.is_empty() {
            std::ptr::copy_nonoverlapping(payload.as_ptr(), header.add(36), payload.len());
        }
    }
    MACH_MSG_SUCCESS
}

/// Handle in-process MIG RPCs sent via raw `mach_msg_trap` to local kernel pseudo-ports
/// (`TASK_SELF`, `HOST_SELF`, or thread port) so Widevine / Apple frameworks don't hit
/// `MACH_SEND_INVALID_DEST` against `bootstrapd`.
fn try_local_mig_rpc(header: *mut u8, option: i32, send_size: u32, rcv_size: u32, gregs: *const i64) -> Option<i32> {
    if header.is_null() || (option & MACH_SEND_MSG) == 0 || send_size < 24 {
        return None;
    }
    let remote = unsafe { (header.add(8) as *const u32).read_unaligned() };
    if ipc::is_ipc_name(remote) {
        return None;
    }
    let msg_id = unsafe { (header.add(20) as *const u32).read_unaligned() };
    let is_task = remote == mach::TASK_SELF;
    let is_host = remote == mach::mach_host_self();
    let is_thread = !is_task && !is_host && remote >= 0x1000 && !ipc::is_ipc_name(remote);
    if trace_enabled() {
        eprintln!(
            "xnu_syscall: local MIG mach_msg remote={remote:#x} (task={is_task} host={is_host} thread={is_thread}) id={msg_id} send={send_size} rcv={rcv_size} opt={option:#x}"
        );
    }
    if (option & MACH_RCV_MSG) == 0 {
        return Some(MACH_MSG_SUCCESS);
    }
    // Common XNU kernel MIG routines:
    match msg_id {
        // host_info(host, flavor, host_info_out, count) -> msgh_id 200
        200 if is_host && send_size >= 40 => {
            let flavor = unsafe { (header.add(32) as *const i32).read_unaligned() };
            let mut count = unsafe { (header.add(36) as *const u32).read_unaligned() }.min(64);
            let mut buf = [0u8; 256];
            let rc = mach::host_info(remote, flavor, buf.as_mut_ptr(), &mut count);
            if rc != KERN_SUCCESS {
                return Some(write_mig_reply(header, rcv_size, msg_id, rc, &[]));
            }
            let bytes = (count as usize * 4).min(buf.len());
            let mut pl = Vec::with_capacity(4 + bytes);
            pl.extend_from_slice(&count.to_le_bytes());
            pl.extend_from_slice(&buf[..bytes]);
            Some(write_mig_reply(header, rcv_size, msg_id, KERN_SUCCESS, &pl))
        }
        // task_info(task, flavor, task_info_out, count) -> msgh_id 3405
        3405 if is_task && send_size >= 40 => {
            let flavor = unsafe { (header.add(32) as *const i32).read_unaligned() };
            let mut count = unsafe { (header.add(36) as *const u32).read_unaligned() }.min(64);
            if trace_enabled() {
                eprintln!("xnu_syscall: task_info(3405) flavor={flavor} req_count={count}");
            }
            let mut buf = [0u8; 256];
            let rc = mach::task_info(remote, flavor, buf.as_mut_ptr(), &mut count);
            if rc != KERN_SUCCESS {
                return Some(write_mig_reply(header, rcv_size, msg_id, rc, &[]));
            }
            let bytes = (count as usize * 4).min(buf.len());
            let mut pl = Vec::with_capacity(4 + bytes);
            pl.extend_from_slice(&count.to_le_bytes());
            pl.extend_from_slice(&buf[..bytes]);
            Some(write_mig_reply(header, rcv_size, msg_id, KERN_SUCCESS, &pl))
        }
        // mach_vm_region(target, address, flavor, info_cnt) -> msgh_id 4816
        4816 if is_task && send_size >= 48 => {
            let mut addr = unsafe { (header.add(32) as *const u64).read_unaligned() };
            let flavor = unsafe { (header.add(40) as *const i32).read_unaligned() };
            let mut count = unsafe { (header.add(44) as *const u32).read_unaligned() }.min(32);
            let mut size = 0u64;
            let mut info = [0u8; 128];
            let mut obj = 0u32;
            let rc = mach::mach_vm_region(remote, &mut addr, &mut size, flavor, info.as_mut_ptr(), &mut count, &mut obj);
            if rc != KERN_SUCCESS {
                return Some(write_mig_reply(header, rcv_size, msg_id, rc, &[]));
            }
            // Reply for mach_vm_region is complex (has object_name port descriptor at offset 28..40)
            // Layout: header(24) + msgh_body(4: count=1) + port_desc(12) + NDR(8) + RetCode(4) + address(8) + size(8) + infoCnt(4) + info[...]
            let info_bytes = (count as usize * 4).min(info.len());
            let total = 24 + 4 + 12 + 8 + 4 + 8 + 8 + 4 + info_bytes;
            if (rcv_size as usize) < total {
                return Some(0x1000_4004);
            }
            unsafe {
                std::ptr::write_bytes(header, 0, total);
                // MACH_MSGH_BITS_COMPLEX | MACH_MSGH_BITS(MOVE_SEND_ONCE, 0)
                (header as *mut u32).write_unaligned(0x8000_0012);
                (header.add(4) as *mut u32).write_unaligned(total as u32);
                (header.add(20) as *mut u32).write_unaligned(msg_id + 100);
                // msgh_descriptor_count = 1
                (header.add(24) as *mut u32).write_unaligned(1);
                // port descriptor: name=obj, pad=0, disp=17(MOVE_SEND), type=0(PORT_DESCRIPTOR)
                (header.add(28) as *mut u32).write_unaligned(obj);
                header.add(38).write(17);
                // NDR at 40
                header.add(44).write(1);
                // RetCode at 48
                (header.add(48) as *mut i32).write_unaligned(KERN_SUCCESS);
                // address at 52, size at 60, infoCnt at 68, info at 72
                (header.add(52) as *mut u64).write_unaligned(addr);
                (header.add(60) as *mut u64).write_unaligned(size);
                (header.add(68) as *mut u32).write_unaligned(count);
                std::ptr::copy_nonoverlapping(info.as_ptr(), header.add(72), info_bytes);
            }
            Some(MACH_MSG_SUCCESS)
        }
        // mach_vm_region_recurse(target, address, nesting_depth, info_cnt) -> msgh_id 4817
        4817 if is_task && send_size >= 48 => {
            let mut addr = unsafe { (header.add(32) as *const u64).read_unaligned() };
            let mut nest = unsafe { (header.add(40) as *const u32).read_unaligned() };
            let mut count = unsafe { (header.add(44) as *const u32).read_unaligned() }.min(32);
            let mut size = 0u64;
            let mut info = [0u8; 128];
            let rc = mach::mach_vm_region_recurse(remote, &mut addr, &mut size, &mut nest, info.as_mut_ptr(), &mut count);
            if rc != KERN_SUCCESS {
                return Some(write_mig_reply(header, rcv_size, msg_id, rc, &[]));
            }
            let info_bytes = (count as usize * 4).min(info.len());
            let mut pl = Vec::with_capacity(24 + info_bytes);
            pl.extend_from_slice(&addr.to_le_bytes());
            pl.extend_from_slice(&size.to_le_bytes());
            pl.extend_from_slice(&nest.to_le_bytes());
            pl.extend_from_slice(&count.to_le_bytes());
            pl.extend_from_slice(&info[..info_bytes]);
            Some(write_mig_reply(header, rcv_size, msg_id, KERN_SUCCESS, &pl))
        }
        // mach_vm_allocate -> msgh_id 4800
        4800 if is_task && send_size >= 52 => {
            let mut addr = unsafe { (header.add(32) as *const u64).read_unaligned() };
            let size = unsafe { (header.add(40) as *const u64).read_unaligned() };
            let flags = unsafe { (header.add(48) as *const i32).read_unaligned() };
            let rc = mach::mach_vm_allocate(remote, &mut addr, size, flags);
            Some(write_mig_reply(header, rcv_size, msg_id, rc, &addr.to_le_bytes()))
        }
        // mach_vm_deallocate -> msgh_id 4801
        4801 if is_task && send_size >= 48 => {
            let addr = unsafe { (header.add(32) as *const u64).read_unaligned() };
            let size = unsafe { (header.add(40) as *const u64).read_unaligned() };
            let rc = mach::mach_vm_deallocate(remote, addr, size);
            Some(write_mig_reply(header, rcv_size, msg_id, rc, &[]))
        }
        // mach_vm_protect -> msgh_id 4802
        4802 if is_task && send_size >= 56 => {
            let addr = unsafe { (header.add(32) as *const u64).read_unaligned() };
            let size = unsafe { (header.add(40) as *const u64).read_unaligned() };
            let set_max = unsafe { (header.add(48) as *const i32).read_unaligned() };
            let new_prot = unsafe { (header.add(52) as *const i32).read_unaligned() };
            let rc = mach::mach_vm_protect(remote, addr, size, set_max, new_prot);
            Some(write_mig_reply(header, rcv_size, msg_id, rc, &[]))
        }
        // task_get_exception_ports (3414) / thread_get_exception_ports (3614)
        // Exact Apple MIG complex reply matching mach.rs's live exception port table:
        //   0x000..0x018: mach_msg_header_t (bits=0x8000_0012, size=424+12*n, id=req_id+100)
        //   0x018..0x01c: msgh_descriptor_count = 32
        //   0x01c..0x19c: mach_msg_port_descriptor_t old_handlers[32] (384 bytes)
        //   0x19c..0x1a4: NDR_record_t (int_rep = 1 at 0x1a0)
        //   0x1a4..0x1a8: masksCnt = n
        //   0x1a8..:      masks[n], old_behaviors[n], old_flavors[n]
        3414 | 3614 => {
            let req_mask = if send_size >= 36 {
                unsafe { (header.add(32) as *const u32).read_unaligned() }
            } else {
                0xffff_ffff
            };
            let eps = mach::get_exception_ports(req_mask);
            let n = eps.len().min(32);
            let total = 424 + n * 12;
            if header.is_null() || (rcv_size as usize) < total {
                return Some(0x1000_4004);
            }
            unsafe {
                std::ptr::write_bytes(header, 0, total);
                (header as *mut u32).write_unaligned(0x8000_0012);
                (header.add(4) as *mut u32).write_unaligned(total as u32);
                (header.add(20) as *mut u32).write_unaligned(msg_id + 100);
                (header.add(24) as *mut u32).write_unaligned(32);
                for (i, ep) in eps.iter().take(n).enumerate() {
                    let desc = header.add(28 + i * 12);
                    (desc as *mut u32).write_unaligned(ep.port);
                    desc.add(10).write(17); // MACH_MSG_TYPE_MOVE_SEND
                }
                header.add(0x1a0).write(1);
                (header.add(0x1a4) as *mut u32).write_unaligned(n as u32);
                let masks_off = 0x1a8;
                let beh_off = masks_off + n * 4;
                let flv_off = beh_off + n * 4;
                for (i, ep) in eps.iter().take(n).enumerate() {
                    (header.add(masks_off + i * 4) as *mut u32).write_unaligned(ep.mask);
                    (header.add(beh_off + i * 4) as *mut u32).write_unaligned(ep.behavior);
                    (header.add(flv_off + i * 4) as *mut i32).write_unaligned(ep.flavor);
                }
            }
            Some(MACH_MSG_SUCCESS)
        }
        // task_set_exception_ports (3413) / thread_set_exception_ports (3613)
        3413 | 3613 => Some(write_mig_reply(header, rcv_size, msg_id, KERN_SUCCESS, &[])),
        // thread_get_state (3603): populate real x86_thread_state64_t from ucontext gregs
        // for x86_THREAD_STATE64 (4) / x86_THREAD_STATE (7), and zeroed debug regs for x86_DEBUG_STATE64 (11).
        3603 if is_thread && send_size >= 40 => {
            let flavor = unsafe { (header.add(32) as *const i32).read_unaligned() };
            let req_cnt = unsafe { (header.add(36) as *const u32).read_unaligned() }.min(614);
            if trace_enabled() {
                eprintln!("xnu_syscall: thread_get_state(3603) flavor={flavor} req_cnt={req_cnt}");
            }
            let fill_ts64 = |dst: &mut [u8]| {
                if gregs.is_null() || dst.len() < 21 * 8 {
                    return;
                }
                let regs: [u64; 21] = unsafe {
                    [
                        *gregs.add(REG_RAX) as u64,
                        *gregs.add(REG_RBX) as u64,
                        *gregs.add(REG_RCX) as u64,
                        *gregs.add(REG_RDX) as u64,
                        *gregs.add(REG_RDI) as u64,
                        *gregs.add(REG_RSI) as u64,
                        *gregs.add(REG_RBP) as u64,
                        *gregs.add(REG_RSP) as u64,
                        *gregs.add(REG_R8) as u64,
                        *gregs.add(REG_R9) as u64,
                        *gregs.add(REG_R10) as u64,
                        *gregs.add(REG_R11) as u64,
                        *gregs.add(REG_R12) as u64,
                        *gregs.add(REG_R13) as u64,
                        *gregs.add(REG_R14) as u64,
                        *gregs.add(REG_R15) as u64,
                        *gregs.add(REG_RIP) as u64,
                        *gregs.add(REG_EFL) as u64,
                        0x2b, // __cs
                        0,    // __fs
                        0,    // __gs
                    ]
                };
                for (i, v) in regs.iter().enumerate() {
                    dst[i * 8..(i + 1) * 8].copy_from_slice(&v.to_le_bytes());
                }
            };
            let (out_cnt, mut pl) = match flavor {
                // x86_THREAD_STATE64 = 4 (42 natural_t = 168 bytes)
                4 => {
                    let cnt = req_cnt.min(42);
                    let mut buf = vec![0u8; 4 + 42 * 4];
                    fill_ts64(&mut buf[4..]);
                    buf.truncate(4 + (cnt as usize) * 4);
                    (cnt, buf)
                }
                // x86_FLOAT_STATE64 = 5 (131 natural_t = 524 bytes)
                5 => {
                    let cnt = req_cnt.min(131);
                    (cnt, vec![0u8; 4 + (cnt as usize) * 4])
                }
                // x86_THREAD_STATE = 7 (header{flavor=4, count=42} + x86_thread_state64_t = 44 natural_t)
                7 => {
                    let cnt = req_cnt.min(44);
                    let mut buf = vec![0u8; 4 + 44 * 4];
                    buf[4..8].copy_from_slice(&4i32.to_le_bytes());
                    buf[8..12].copy_from_slice(&42u32.to_le_bytes());
                    fill_ts64(&mut buf[12..]);
                    buf.truncate(4 + (cnt as usize) * 4);
                    (cnt, buf)
                }
                // x86_FLOAT_STATE = 8 (header{flavor=5, count=131} + x86_float_state64_t = 133 natural_t)
                8 => {
                    let cnt = req_cnt.min(133);
                    let mut buf = vec![0u8; 4 + 133 * 4];
                    buf[4..8].copy_from_slice(&5i32.to_le_bytes());
                    buf[8..12].copy_from_slice(&131u32.to_le_bytes());
                    buf.truncate(4 + (cnt as usize) * 4);
                    (cnt, buf)
                }
                // x86_DEBUG_STATE64 = 11 (16 natural_t = 64 bytes: dr0..dr7, zeroed = no hw breakpoints)
                11 => {
                    let cnt = req_cnt.min(16);
                    (cnt, vec![0u8; 4 + (cnt as usize) * 4])
                }
                // x86_DEBUG_STATE = 12 (header{flavor=11, count=16} + x86_debug_state64_t = 18 natural_t)
                12 => {
                    let cnt = req_cnt.min(18);
                    let mut buf = vec![0u8; 4 + 18 * 4];
                    buf[4..8].copy_from_slice(&11i32.to_le_bytes());
                    buf[8..12].copy_from_slice(&16u32.to_le_bytes());
                    buf.truncate(4 + (cnt as usize) * 4);
                    (cnt, buf)
                }
                // Other flavors: return zeroed buffer of requested count
                _ => (req_cnt, vec![0u8; 4 + (req_cnt as usize) * 4]),
            };
            pl[0..4].copy_from_slice(&out_cnt.to_le_bytes());
            Some(write_mig_reply(header, rcv_size, msg_id, KERN_SUCCESS, &pl))
        }
        // thread_info (3612): return zeroed info of requested count
        3612 if is_thread && send_size >= 40 => {
            let count = unsafe { (header.add(36) as *const u32).read_unaligned() }.min(64);
            let mut pl = vec![0u8; 4 + (count as usize) * 4];
            pl[0..4].copy_from_slice(&count.to_le_bytes());
            Some(write_mig_reply(header, rcv_size, msg_id, KERN_SUCCESS, &pl))
        }
        // Any other local pseudo-port MIG call: return MIG_BAD_ID (-303) / KERN_FAILURE cleanly
        _ => {
            if trace_enabled() {
                eprintln!("xnu_syscall: unhandled local MIG id={msg_id} remote={remote:#x}");
            }
            Some(write_mig_reply(header, rcv_size, msg_id, KERN_FAILURE, &[]))
        }
    }
}

fn dispatch_mach_trap(nr: u32, a0: u64, a1: u64, a2: u64, a3: u64, a4: u64, a5: u64, rsp: u64, gregs: *const i64) -> i64 {
    let r: i32 = match nr {
        // 10: _kernelrpc_mach_vm_allocate_trap(target, addr_ptr, size, flags)
        10 => mach::mach_vm_allocate(a0 as u32, a1 as *mut u64, a2, a3 as i32),
        // 12: _kernelrpc_mach_vm_deallocate_trap(target, addr, size)
        12 => mach::mach_vm_deallocate(a0 as u32, a1, a2),
        // 14: _kernelrpc_mach_vm_protect_trap(target, addr, size, set_max, new_prot)
        14 => mach::mach_vm_protect(a0 as u32, a1, a2, a3 as i32, a4 as i32),
        // 15: _kernelrpc_mach_vm_map_trap(target, addr_ptr, size, mask, flags, cur_prot)
        15 => mach::mach_vm_map(a0 as u32, a1 as *mut u64, a2, a3, a4 as i32, 0, 0, 0, a5 as i32, a5 as i32, 0),
        // 16: _kernelrpc_mach_port_allocate_trap(target, right, name_ptr)
        16 => mach::mach_port_allocate(a0 as u32, a1 as i32, a2 as *mut u32),
        // 17: _kernelrpc_mach_port_destroy_trap(target, name)
        17 => mach::mach_port_deallocate(a0 as u32, a1 as u32),
        // 18: _kernelrpc_mach_port_deallocate_trap(target, name)
        18 => mach::mach_port_deallocate(a0 as u32, a1 as u32),
        // 19: _kernelrpc_mach_port_mod_refs_trap(target, name, right, delta)
        19 => mach::mach_port_mod_refs(a0 as u32, a1 as u32, a2 as i32, a3 as i32),
        // 21: _kernelrpc_mach_port_insert_right_trap(target, name, poly, poly_poly)
        21 => mach::mach_port_insert_right(a0 as u32, a1 as u32, a2 as u32, a3 as u32),
        // 22: _kernelrpc_mach_port_insert_member_trap(target, name, pset)
        22 => mach::mach_port_insert_member(a0 as u32, a1 as u32, a2 as u32),
        // 23: _kernelrpc_mach_port_extract_member_trap(target, name, pset)
        23 => mach::mach_port_extract_member(a0 as u32, a1 as u32, a2 as u32),
        // 24: _kernelrpc_mach_port_construct_trap(target, options, context, name_ptr)
        24 => mach::mach_port_construct(a0 as u32, a1 as *const u8, a2, a3 as *mut u32),
        // 25: _kernelrpc_mach_port_destruct_trap(target, name, srdelta, guard)
        25 => mach::mach_port_destruct(a0 as u32, a1 as u32, a2 as i32, a3),
        // 26: mach_reply_port()
        26 => return ipc::allocate(ipc::MACH_PORT_RIGHT_RECEIVE).unwrap_or(0) as i64,
        // 27: thread_self_trap()
        27 => return mach::mach_thread_self() as i64,
        // 28: task_self_trap()
        28 => return mach::TASK_SELF as i64,
        // 29: host_self_trap()
        29 => return mach::mach_host_self() as i64,
        // 31: mach_msg_trap / 32: mach_msg_overwrite_trap
        31 | 32 => {
            let header = a0 as *mut u8;
            let option = a1 as i32;
            let send_size = a2 as u32;
            let rcv_size = a3 as u32;
            let rcv_name = a4 as u32;
            let timeout = a5 as u32;
            let notify = if rsp >= 0x1000 {
                unsafe { ((rsp + 8) as *const u32).read_unaligned() }
            } else {
                0
            };
            if let Some(rc) = try_local_mig_rpc(header, option, send_size, rcv_size, gregs) {
                rc
            } else {
                ipc::mach_msg(header, option, send_size, rcv_size, rcv_name, timeout, notify)
            }
        }
        // 45: task_for_pid(target, pid, out)
        45 => {
            let pid = a1 as i32;
            let out = a2 as *mut u32;
            if out.is_null() {
                KERN_INVALID_ARGUMENT
            } else if pid == unsafe { getpid() } {
                unsafe { *out = mach::TASK_SELF };
                KERN_SUCCESS
            } else {
                KERN_FAILURE
            }
        }
        // 46: pid_for_task(task, pid_out)
        46 => mach::pid_for_task(a0 as u32, a1 as *mut i32),
        // 47: mach_msg2_trap(data, options64, bits_and_send_size, remote_and_local, voucher_and_id, desc_and_rcv_name, [rsp+8]=rcv_size_and_prio, [rsp+16]=timeout)
        47 => {
            let header = a0 as *mut u8;
            if header.is_null() {
                return 0x1000_0002; // MACH_SEND_INVALID_DATA
            }
            let option = (a1 & 0xffff_ffff) as i32;
            let msgh_bits = (a2 & 0xffff_ffff) as u32;
            let send_size = (a2 >> 32) as u32;
            let remote_port = (a3 & 0xffff_ffff) as u32;
            let local_port = (a3 >> 32) as u32;
            let voucher_port = (a4 & 0xffff_ffff) as u32;
            let msg_id = (a4 >> 32) as u32;
            let desc_count = (a5 & 0xffff_ffff) as u32;
            let rcv_name = (a5 >> 32) as u32;
            let (rcv_size, timeout) = if rsp >= 0x1000 {
                // Standard stub call pushes return address at [rsp], so 7th/8th args live at [rsp+8]/[rsp+16].
                // If inlined without call, [rsp] holds rcv_size_and_priority directly.
                let w0 = unsafe { (rsp as *const u64).read_unaligned() };
                let w1 = unsafe { ((rsp + 8) as *const u64).read_unaligned() };
                let w2 = unsafe { ((rsp + 16) as *const u64).read_unaligned() };
                let r1 = (w1 & 0xffff_ffff) as u32;
                let r0 = (w0 & 0xffff_ffff) as u32;
                if r1 >= 24 && r1 <= 65536 {
                    (r1, (w2 & 0xffff_ffff) as u32)
                } else if r0 >= 24 && r0 <= 65536 {
                    (r0, (w1 & 0xffff_ffff) as u32)
                } else {
                    (4096, 0)
                }
            } else {
                (4096, 0)
            };
            // Populate the 24-byte mach_msg_header_t in `data` from the packed registers.
            if (option & MACH_SEND_MSG) != 0 && send_size >= 24 {
                unsafe {
                    (header as *mut u32).write_unaligned(msgh_bits);
                    (header.add(4) as *mut u32).write_unaligned(send_size);
                    (header.add(8) as *mut u32).write_unaligned(remote_port);
                    (header.add(12) as *mut u32).write_unaligned(local_port);
                    (header.add(16) as *mut u32).write_unaligned(voucher_port);
                    (header.add(20) as *mut u32).write_unaligned(msg_id);
                    if (msgh_bits & 0x8000_0000) != 0 && send_size >= 28 {
                        (header.add(24) as *mut u32).write_unaligned(desc_count);
                    }
                }
            }
            if trace_enabled() {
                eprintln!(
                    "xnu_syscall: mach_msg2_trap opt={a1:#x} bits={msgh_bits:#x} send={send_size} remote={remote_port:#x} local={local_port:#x} id={msg_id} rcv_name={rcv_name:#x} rcv_size={rcv_size}"
                );
            }
            if let Some(rc) = try_local_mig_rpc(header, option, send_size, rcv_size, gregs) {
                rc
            } else {
                ipc::mach_msg(header, option, send_size, rcv_size, rcv_name, timeout, 0)
            }
        }
        // 89: mach_timebase_info_trap(info)
        89 => mach::mach_timebase_info(a0 as *mut u32),
        // 90: mach_wait_until_trap(deadline_ns)
        90 => {
            let now = mach::absolute_time();
            if a0 > now {
                let diff = a0 - now;
                let ts = [(diff / 1_000_000_000) as i64, (diff % 1_000_000_000) as i64];
                unsafe { clock_nanosleep(1, 0, &ts, std::ptr::null_mut()) };
            }
            KERN_SUCCESS
        }
        _ => {
            let msg = format!("unhandled raw XNU mach trap {nr} (a0={a0:#x} a1={a1:#x} a2={a2:#x})");
            eprintln!("obuntu-mac: {msg}");
            crate::telemetry::record_event("unhandled_xnu", "warn", &msg);
            KERN_FAILURE
        }
    };
    r as i64
}

fn dispatch_bsd_syscall(nr: u32, a0: u64, a1: u64, a2: u64, a3: u64, a4: u64, a5: u64) -> (i64, bool) {
    // Helper to convert -1 + mac_errno into Darwin's (errno, carry=true) convention.
    let check_i32 = |r: i32| -> (i64, bool) {
        if r < 0 {
            (abi::mac_errno().max(1) as i64, true)
        } else {
            (r as i64, false)
        }
    };
    let check_isize = |r: isize| -> (i64, bool) {
        if r < 0 {
            (abi::mac_errno().max(1) as i64, true)
        } else {
            (r as i64, false)
        }
    };
    match nr {
        // 1: exit
        1 => unsafe { _exit(a0 as i32) },
        // 3: read / 396: read_nocancel
        3 | 396 => check_isize(libc_shim::w_read(a0 as i32, a1 as *mut u8, a2 as usize)),
        // 4: write / 397: write_nocancel
        4 | 397 => check_isize(libc_shim::w_write(a0 as i32, a1 as *const u8, a2 as usize)),
        // 5: open / 398: open_nocancel
        5 | 398 => check_i32(libc_shim::w_open(a0 as *const c_char, a1 as i32, a2 as u32)),
        // 6: close / 399: close_nocancel
        6 | 399 => check_i32(libc_shim::w_close(a0 as i32)),
        // 20: getpid
        20 => (unsafe { getpid() } as i64, false),
        // 24: getuid
        24 => (unsafe { getuid() } as i64, false),
        // 25: geteuid
        25 => (unsafe { geteuid() } as i64, false),
        // 26: ptrace (e.g. PT_DENY_ATTACH = 31)
        26 => (0, false),
        // 33: access
        33 => {
            let r = unsafe { access(a0 as *const c_char, a1 as i32) };
            if r < 0 {
                abi::capture_errno();
                (abi::mac_errno().max(1) as i64, true)
            } else {
                (0, false)
            }
        }
        // 39: getppid
        39 => (unsafe { getppid() } as i64, false),
        // 43: getegid
        43 => (unsafe { getegid() } as i64, false),
        // 47: getgid
        47 => (unsafe { getgid() } as i64, false),
        // 58: readlink
        58 => check_isize(libc_shim::w_readlink(a0 as *const c_char, a1 as *mut c_char, a2 as usize)),
        // 73: munmap
        73 => check_i32(libc_shim::w_munmap(a0 as *mut c_void, a1 as usize)),
        // 74: mprotect
        74 => check_i32(libc_shim::w_mprotect(a0 as *mut c_void, a1 as usize, a2 as i32)),
        // 75: madvise
        75 => {
            let _ = unsafe { madvise(a0 as *mut c_void, a1 as usize, a2 as i32) };
            (0, false)
        }
        // 92: fcntl / 406: fcntl_nocancel
        92 | 406 => check_i32(libc_shim::w_fcntl(a0 as i32, a1 as i32, a2 as usize)),
        // 116: gettimeofday
        116 => check_i32(libc_shim::w_gettimeofday(a0 as *mut i64, a1 as *mut c_void)),
        // 153: pread / 414: pread_nocancel
        153 | 414 => check_isize(libc_shim::w_pread(a0 as i32, a1 as *mut u8, a2 as usize, a3 as i64)),
        // 154: pwrite / 415: pwrite_nocancel
        154 | 415 => check_isize(libc_shim::w_pwrite(a0 as i32, a1 as *const u8, a2 as usize, a3 as i64)),
        // 169: csops / 170: csops_audittoken
        169 | 170 => check_i32(libc_shim::w_csops(a0 as i32, a1 as u32, a2 as *mut u8, a3 as usize)),
        // 197: mmap
        197 => {
            let p = libc_shim::w_mmap(a0 as *mut c_void, a1 as usize, a2 as i32, a3 as i32, a4 as i32, a5 as i64);
            if p as isize == -1 {
                (abi::mac_errno().max(1) as i64, true)
            } else {
                (p as usize as i64, false)
            }
        }
        // 199: lseek
        199 => {
            let r = libc_shim::w_lseek(a0 as i32, a1 as i64, a2 as i32);
            if r < 0 {
                (abi::mac_errno().max(1) as i64, true)
            } else {
                (r, false)
            }
        }
        // 202: __sysctl(name, namelen, oldp, oldlenp, newp, newlen)
        202 => {
            let r = sysctl::sysctl(a0 as *const i32, a1 as u32, a2 as *mut u8, a3 as *mut usize, a4 as *mut u8, a5 as usize);
            if trace_enabled() && !((a0 as *const i32).is_null()) {
                let n = (a1 as usize).min(6);
                let mib = unsafe { std::slice::from_raw_parts(a0 as *const i32, n) };
                let out_len = if a3 != 0 { unsafe { *(a3 as *const usize) } } else { 0 };
                eprintln!("xnu_syscall: __sysctl mib={mib:?} rc={r} out_len={out_len}");
            }
            check_i32(r)
        }
        // 274: __sysctlbyname(name, namelen, oldp, oldlenp, newp, newlen)
        274 => check_i32(sysctl::sysctlbyname(a0 as *const c_char, a2 as *mut u8, a3 as *mut usize, a4 as *mut u8, a5 as usize)),
        // 336: __proc_info(callnum, pid, flavor, arg, buffer, buffersize)
        336 => {
            let callnum = a0 as u32;
            let pid = a1 as i32;
            let flavor = a2 as u32;
            let arg = a3;
            let buf = a4 as *mut u8;
            let size = a5 as i32;
            match (callnum, flavor) {
                (1, _) => check_i32(libc_shim::w_proc_listpids(pid as u32, flavor, buf as *mut i32, size)),
                // PROC_INFO_CALL_PIDINFO (2) + PROC_PIDPATHINFO (11)
                (2, 11) => check_i32(libc_shim::w_proc_pidpath(pid, buf as *mut c_char, size.max(0) as u32)),
                (2, _) => check_i32(libc_shim::w_proc_pidinfo(pid, flavor as i32, arg, buf, size)),
                _ => (0, false),
            }
        }
        // 338: stat64
        338 => check_i32(libc_shim::w_stat(a0 as *const c_char, a1 as *mut u8)),
        // 339: fstat64
        339 => check_i32(libc_shim::w_fstat(a0 as i32, a1 as *mut u8)),
        // 340: lstat64
        340 => check_i32(libc_shim::w_lstat(a0 as *const c_char, a1 as *mut u8)),
        // 372: thread_selfid
        372 => (unsafe { gettid() } as u32 as i64, false),
        // 463: openat / 464: openat_nocancel
        463 | 464 => check_i32(libc_shim::w_openat(a0 as i32, a1 as *const c_char, a2 as i32, a3 as u32)),
        // 469: fstatat64
        469 => check_i32(libc_shim::w_fstatat(a0 as i32, a1 as *const c_char, a2 as *mut u8, a3 as i32)),
        // 473: readlinkat
        473 => check_isize(libc_shim::w_readlinkat(a0 as i32, a1 as *const c_char, a2 as *mut c_char, a3 as usize)),
        // 500: getentropy
        500 => {
            if a1 > 256 {
                (5, true) // EIO
            } else {
                let r = unsafe { getrandom(a0 as *mut c_void, a1 as usize, 0) };
                if r < 0 {
                    abi::capture_errno();
                    (abi::mac_errno().max(1) as i64, true)
                } else {
                    (0, false)
                }
            }
        }
        _ => {
            let msg = format!("unhandled raw XNU bsd syscall {nr} (a0={a0:#x} a1={a1:#x} a2={a2:#x})");
            eprintln!("obuntu-mac: {msg}");
            crate::telemetry::record_event("unhandled_xnu", "warn", &msg);
            (abi::MAC_ENOSYS as i64, true)
        }
    }
}

extern "C" fn sigsys_handler(_sig: i32, info: *const u8, uctx: *mut u8) {
    if info.is_null() || uctx.is_null() {
        return;
    }
    let si_code = unsafe { (info.add(SI_CODE_OFF) as *const i32).read_unaligned() };
    if si_code != SYS_SECCOMP {
        return;
    }
    crate::telemetry::inc_xnu_syscall();
    let gregs = unsafe { uctx.add(GREGS_OFF) as *mut i64 };
    let si_nr = unsafe { (info.add(SI_SYSCALL_OFF) as *const i32).read_unaligned() as u32 };
    let rax_nr = unsafe { *gregs.add(REG_RAX) as u32 };
    let full_nr = if (si_nr >> 24) != 0 { si_nr } else { rax_nr };
    let class = full_nr >> 24;
    let nr = full_nr & 0x00ff_ffff;

    let a0 = unsafe { *gregs.add(REG_RDI) as u64 };
    let a1 = unsafe { *gregs.add(REG_RSI) as u64 };
    let a2 = unsafe { *gregs.add(REG_RDX) as u64 };
    let a3 = unsafe { *gregs.add(REG_R10) as u64 };
    let a4 = unsafe { *gregs.add(REG_R8) as u64 };
    let a5 = unsafe { *gregs.add(REG_R9) as u64 };
    let rsp = unsafe { *gregs.add(REG_RSP) as u64 };
    let rip = unsafe { *gregs.add(REG_RIP) as u64 };

    if trace_enabled() {
        eprintln!(
            "xnu_syscall: rip={rip:#x} class={class} nr={nr} ({full_nr:#x}) a0={a0:#x} a1={a1:#x} a2={a2:#x} a3={a3:#x}"
        );
    }

    match class {
        SYSCALL_CLASS_MACH => {
            let ret = dispatch_mach_trap(nr, a0, a1, a2, a3, a4, a5, rsp, gregs);
            record_xnu(rip, full_nr, a0, a1, a2, ret, false);
            unsafe { *gregs.add(REG_RAX) = ret };
        }
        SYSCALL_CLASS_UNIX => {
            let (ret, err) = dispatch_bsd_syscall(nr, a0, a1, a2, a3, a4, a5);
            record_xnu(rip, full_nr, a0, a1, a2, ret, err);
            unsafe {
                *gregs.add(REG_RAX) = ret;
                let efl = *gregs.add(REG_EFL);
                *gregs.add(REG_EFL) = if err { efl | 1 } else { efl & !1 };
            }
        }
        SYSCALL_CLASS_MDEP => {
            // Class 3 (e.g. thread_fast_set_cthread_self) — return success
            record_xnu(rip, full_nr, a0, a1, a2, 0, false);
            unsafe { *gregs.add(REG_RAX) = 0 };
        }
        _ => {
            record_xnu(rip, full_nr, a0, a1, a2, -(abi::MAC_ENOSYS as i64), true);
            unsafe {
                *gregs.add(REG_RAX) = -(abi::MAC_ENOSYS as i64);
            }
        }
    }
}

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use super::*;
    use std::arch::asm;

    #[test]
    fn traps_raw_xnu_mach_and_bsd_syscalls() {
        install();

        // 1. Raw XNU task_self_trap (0x0100_001c)
        let task_port: u64;
        unsafe {
            asm!(
                "syscall",
                in("rax") 0x0100_001cu64,
                lateout("rax") task_port,
                out("rcx") _,
                out("r11") _,
            );
        }
        assert_eq!(task_port as u32, mach::TASK_SELF);

        // 2. Raw XNU getpid (0x0200_0014) -> carry must be 0
        let pid_ret: u64;
        let carry: u8;
        unsafe {
            asm!(
                "syscall",
                "setc {c}",
                in("rax") 0x0200_0014u64,
                lateout("rax") pid_ret,
                c = out(reg_byte) carry,
                out("rcx") _,
                out("r11") _,
            );
        }
        assert_eq!(carry, 0);
        assert_eq!(pid_ret as i32, unsafe { getpid() });

        // 3. Raw XNU BSD error path: close(-1) (0x0200_0006) -> carry=1, rax=EBADF(9)
        let err_ret: u64;
        let err_carry: u8;
        unsafe {
            asm!(
                "syscall",
                "setc {c}",
                in("rax") 0x0200_0006u64,
                in("rdi") (-1i64) as u64,
                lateout("rax") err_ret,
                c = out(reg_byte) err_carry,
                out("rcx") _,
                out("r11") _,
            );
        }
        assert_eq!(err_carry, 1);
        assert_eq!(err_ret, 9);

        // 4. Raw XNU mach_timebase_info_trap (0x0100_0059)
        let mut tb = [0u32; 2];
        let tb_rc: i64;
        unsafe {
            asm!(
                "syscall",
                in("rax") 0x0100_0059u64,
                in("rdi") tb.as_mut_ptr(),
                lateout("rax") tb_rc,
                out("rcx") _,
                out("r11") _,
            );
        }
        assert_eq!(tb_rc, 0);
        assert_eq!(tb, [1, 1]);
    }
}
