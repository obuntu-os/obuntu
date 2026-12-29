//! Darwin/XNU syscall dispatcher for:
//! 1. ARM64 AOT `SVC #0x80` direct calls (zero kernel trap!),
//! 2. Raw x86_64 XNU `syscall` instructions (`0x0100_0000 <= rax < 0x0400_0000`) via a
//!    7-instruction Linux `seccomp-bpf` filter (`SECCOMP_RET_ALLOW` for all native Linux syscalls)
//!    paired with an `SA_SIGINFO` `SIGSYS` (`SYS_SECCOMP`) handler.
//!
//! Covers standard Darwin BSD (`0x0200_0000 + N`), Mach (`0x0100_0000 + N` / `-N`), local kernel
//! MIG RPCs (`host_info`, `task_info`, `thread_get_state`, `mach_vm_*`, exception ports), and
//! machine-dependent (`0x0300_0000 + N`) traps used by unmodified macOS binaries including
//! Chromium/CEF sandboxes and official Widevine CDM (`libwidevinecdm.dylib`).

use crate::{kqueue, mach_ipc, mach_sys, posix, sync, sysctl};
use crate::sysctl::linux_to_darwin_errno;
use obuntu_aot_arm64::context::{Arm64Context, NZCV_C};
use obuntu_telemetry::global as telemetry;
use std::ffi::{c_char, c_int, c_void};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

const DARWIN_ENOSYS: i64 = 78;
const DARWIN_EIO: i64 = 5;
const DARWIN_ETIMEDOUT: i64 = 60;

const KERN_SUCCESS: i32 = 0;
const KERN_INVALID_ARGUMENT: i32 = 4;
const KERN_FAILURE: i32 = 5;
const MACH_MSG_SUCCESS: i32 = 0;
const MACH_RCV_TOO_LARGE: i32 = 0x1000_4004;
const MACH_SEND_MSG: u32 = 1;
const MACH_RCV_MSG: u32 = 2;

// XNU syscall classes (bits 31..24 of RAX on x86_64).
#[cfg(target_arch = "x86_64")]
const SYSCALL_CLASS_MACH: u32 = 1;
#[cfg(target_arch = "x86_64")]
const SYSCALL_CLASS_UNIX: u32 = 2;
#[cfg(target_arch = "x86_64")]
const SYSCALL_CLASS_MDEP: u32 = 3;

// Linux x86_64 SIGSYS / ucontext_t / siginfo_t constants.
#[cfg(target_arch = "x86_64")]
const SIGSYS: c_int = 31;
#[cfg(target_arch = "x86_64")]
const SYS_SECCOMP: c_int = 1;
#[cfg(target_arch = "x86_64")]
const SA_SIGINFO: c_int = 4;
#[cfg(target_arch = "x86_64")]
const SI_CODE_OFF: usize = 8;
#[cfg(target_arch = "x86_64")]
const SI_SYSCALL_OFF: usize = 24;
#[cfg(target_arch = "x86_64")]
const GREGS_OFF: usize = 40;
#[cfg(target_arch = "x86_64")]
const REG_R8: usize = 0;
#[cfg(target_arch = "x86_64")]
const REG_R9: usize = 1;
#[cfg(target_arch = "x86_64")]
const REG_R10: usize = 2;
#[cfg(target_arch = "x86_64")]
const REG_R11: usize = 3;
#[cfg(target_arch = "x86_64")]
const REG_R12: usize = 4;
#[cfg(target_arch = "x86_64")]
const REG_R13: usize = 5;
#[cfg(target_arch = "x86_64")]
const REG_R14: usize = 6;
#[cfg(target_arch = "x86_64")]
const REG_R15: usize = 7;
#[cfg(target_arch = "x86_64")]
const REG_RDI: usize = 8;
#[cfg(target_arch = "x86_64")]
const REG_RSI: usize = 9;
#[cfg(target_arch = "x86_64")]
const REG_RBP: usize = 10;
#[cfg(target_arch = "x86_64")]
const REG_RBX: usize = 11;
#[cfg(target_arch = "x86_64")]
const REG_RDX: usize = 12;
#[cfg(target_arch = "x86_64")]
const REG_RAX: usize = 13;
#[cfg(target_arch = "x86_64")]
const REG_RCX: usize = 14;
#[cfg(target_arch = "x86_64")]
const REG_RSP: usize = 15;
#[cfg(target_arch = "x86_64")]
const REG_RIP: usize = 16;
#[cfg(target_arch = "x86_64")]
const REG_EFL: usize = 17;

const SYS_FUTEX: i64 = 202;
const SYS_GETTID: i64 = 186;
const FUTEX_WAIT_PRIVATE: i32 = 128;
const FUTEX_WAKE_PRIVATE: i32 = 129;

extern "C" {
    fn _exit(status: c_int) -> !;
    fn getpid() -> i32;
    fn getppid() -> i32;
    fn getuid() -> u32;
    fn geteuid() -> u32;
    fn getgid() -> u32;
    fn getegid() -> u32;
    fn access(path: *const c_char, mode: c_int) -> c_int;
    fn read(fd: c_int, buf: *mut c_void, count: usize) -> isize;
    fn write(fd: c_int, buf: *const c_void, count: usize) -> isize;
    fn pread(fd: c_int, buf: *mut c_void, count: usize, offset: i64) -> isize;
    fn pwrite(fd: c_int, buf: *const c_void, count: usize, offset: i64) -> isize;
    fn lseek(fd: c_int, offset: i64, whence: c_int) -> i64;
    fn close(fd: c_int) -> c_int;
    fn readlink(path: *const c_char, buf: *mut c_char, bufsiz: usize) -> isize;
    fn readlinkat(dirfd: c_int, path: *const c_char, buf: *mut c_char, bufsiz: usize) -> isize;
    fn munmap(addr: *mut c_void, len: usize) -> c_int;
    fn mprotect(addr: *mut c_void, len: usize, prot: c_int) -> c_int;
    fn gettimeofday(tv: *mut c_void, tz: *mut c_void) -> c_int;
    fn getrandom(buf: *mut c_void, len: usize, flags: u32) -> isize;
    fn clock_nanosleep(clockid: c_int, flags: c_int, req: *const [i64; 2], rem: *mut [i64; 2]) -> c_int;
    fn sched_yield() -> c_int;
    fn __errno_location() -> *mut c_int;
    #[cfg(target_arch = "x86_64")]
    fn prctl(option: c_int, a2: u64, a3: u64, a4: u64, a5: u64) -> c_int;
    #[cfg(target_arch = "x86_64")]
    pub(crate) fn sigaction(signum: c_int, act: *const LinuxSigaction, oldact: *mut LinuxSigaction) -> c_int;
    fn syscall(num: i64, ...) -> i64;
}

// Futex bucket table backing raw `psynch_*` syscalls cleanly without deadlocking.
const PSYNCH_BUCKETS_LEN: usize = 64;
static PSYNCH_BUCKETS: [AtomicU32; PSYNCH_BUCKETS_LEN] = [const { AtomicU32::new(0) }; PSYNCH_BUCKETS_LEN];

#[inline]
fn psynch_bucket(addr: u64) -> &'static AtomicU32 {
    &PSYNCH_BUCKETS[((addr as usize) >> 4) & (PSYNCH_BUCKETS_LEN - 1)]
}

#[inline]
fn last_darwin_errno() -> i64 {
    let e = unsafe { *__errno_location() };
    linux_to_darwin_errno(e).max(1) as i64
}

/// Dispatch a Darwin ARM64 `SVC #0x80` directly in userspace without kernel trapping.
/// Follows Apple ARM64 syscall ABI: `x16` = syscall number (positive = BSD, negative = Mach trap),
/// args in `x0..x5`, result in `x0`, carry flag `NZCV_C` set on error with Darwin errno in `x0`.
pub extern "C" fn dispatch_arm64_svc(ctx: *mut Arm64Context, _imm: u32) {
    if ctx.is_null() {
        return;
    }
    let c = unsafe { &mut *ctx };
    let nr_signed = c.x[16] as i64;
    let a = [c.x[0], c.x[1], c.x[2], c.x[3], c.x[4], c.x[5]];

    let (class, nr_u32, ret, is_err) = if nr_signed < 0 {
        let mach_nr = (-nr_signed) as u32;
        let r = dispatch_mach_trap(mach_nr, &a, 0, std::ptr::null());
        (1u8, mach_nr, r, false)
    } else {
        let bsd_nr = (nr_signed & 0x00ff_ffff) as u32;
        let (r, err) = dispatch_bsd_syscall(bsd_nr, &a, Some(c));
        (2u8, bsd_nr, r, err)
    };

    telemetry().record_syscall(class, nr_u32, c.pc, ret, is_err);
    c.x[0] = ret as u64;
    if is_err {
        c.nzcv |= NZCV_C;
    } else {
        c.nzcv &= !NZCV_C;
    }
}

/// Write a standard MIG simple reply directly into the caller's message buffer.
fn write_mig_reply(header: *mut u8, rcv_size: u32, req_id: u32, ret_code: i32, payload: &[u8]) -> i32 {
    let total = 36 + payload.len();
    if header.is_null() || (rcv_size as usize) < total {
        return MACH_RCV_TOO_LARGE;
    }
    unsafe {
        std::ptr::write_bytes(header, 0, total);
        // msgh_bits: MACH_MSGH_BITS(MACH_MSG_TYPE_MOVE_SEND_ONCE, 0) = 0x12
        (header as *mut u32).write_unaligned(0x12);
        (header.add(4) as *mut u32).write_unaligned(total as u32);
        (header.add(20) as *mut u32).write_unaligned(req_id.wrapping_add(100));
        // NDR_record at offset 24 (int_rep = 1 at offset 28)
        header.add(28).write(1);
        // RetCode at offset 32
        (header.add(32) as *mut i32).write_unaligned(ret_code);
        if !payload.is_empty() {
            std::ptr::copy_nonoverlapping(payload.as_ptr(), header.add(36), payload.len());
        }
    }
    MACH_MSG_SUCCESS
}

/// Handle in-process MIG RPCs sent via raw `mach_msg_trap` / `mach_msg2_trap` to local kernel
/// pseudo-ports (`TASK_SELF`, `HOST_SELF`, or thread port).
fn try_local_mig_rpc(
    header: *mut u8,
    option: u32,
    send_size: u32,
    rcv_size: u32,
    gregs: *const i64,
) -> Option<i32> {
    if header.is_null() || (option & MACH_SEND_MSG) == 0 || send_size < 24 {
        return None;
    }
    let remote = unsafe { (header.add(8) as *const u32).read_unaligned() };
    if mach_ipc::is_allocated_ipc_port(remote) {
        return None;
    }
    let is_task = remote == mach_ipc::mach_task_self();
    let is_host = remote == mach_ipc::mach_host_self();
    let is_thread = !is_task
        && !is_host
        && (remote == mach_ipc::mach_thread_self() || remote >= 0x100);
    if !is_task && !is_host && !is_thread {
        return None;
    }
    if (option & MACH_RCV_MSG) == 0 {
        return Some(MACH_MSG_SUCCESS);
    }
    let msg_id = unsafe { (header.add(20) as *const u32).read_unaligned() };

    match msg_id {
        // host_info(host, flavor, host_info_out, count) -> msgh_id 200
        200 if is_host && send_size >= 40 => {
            let flavor = unsafe { (header.add(32) as *const i32).read_unaligned() };
            let mut count = unsafe { (header.add(36) as *const u32).read_unaligned() }.min(32);
            let mut buf = [0u32; 32];
            let rc = mach_sys::darwin_host_info(remote, flavor, buf.as_mut_ptr(), &mut count);
            if rc != KERN_SUCCESS {
                return Some(write_mig_reply(header, rcv_size, msg_id, rc, &[]));
            }
            let bytes = (count as usize * 4).min(buf.len() * 4);
            let mut pl = Vec::with_capacity(4 + bytes);
            pl.extend_from_slice(&count.to_le_bytes());
            let raw = unsafe { std::slice::from_raw_parts(buf.as_ptr() as *const u8, bytes) };
            pl.extend_from_slice(raw);
            Some(write_mig_reply(header, rcv_size, msg_id, KERN_SUCCESS, &pl))
        }
        // host_get_clock_service -> msgh_id 206
        206 if is_host => {
            let total = 40usize;
            if (rcv_size as usize) < total {
                return Some(MACH_RCV_TOO_LARGE);
            }
            unsafe {
                std::ptr::write_bytes(header, 0, total);
                (header as *mut u32).write_unaligned(0x8000_0012);
                (header.add(4) as *mut u32).write_unaligned(total as u32);
                (header.add(20) as *mut u32).write_unaligned(msg_id + 100);
                (header.add(24) as *mut u32).write_unaligned(1);
                (header.add(28) as *mut u32).write_unaligned(1); // clock_serv = 1
                header.add(38).write(17); // MACH_MSG_TYPE_MOVE_SEND
            }
            Some(MACH_MSG_SUCCESS)
        }
        // task_info(task, flavor, task_info_out, count) -> msgh_id 3405
        3405 if is_task && send_size >= 40 => {
            let flavor = unsafe { (header.add(32) as *const u32).read_unaligned() };
            let mut count = unsafe { (header.add(36) as *const u32).read_unaligned() }.min(64);
            let mut buf = [0u32; 64];
            let rc = mach_sys::darwin_task_info(remote, flavor, buf.as_mut_ptr(), &mut count);
            if rc != KERN_SUCCESS {
                return Some(write_mig_reply(header, rcv_size, msg_id, rc, &[]));
            }
            let bytes = (count as usize * 4).min(buf.len() * 4);
            let mut pl = Vec::with_capacity(4 + bytes);
            pl.extend_from_slice(&count.to_le_bytes());
            let raw = unsafe { std::slice::from_raw_parts(buf.as_ptr() as *const u8, bytes) };
            pl.extend_from_slice(raw);
            Some(write_mig_reply(header, rcv_size, msg_id, KERN_SUCCESS, &pl))
        }
        // task_set_exception_ports (3413) / thread_set_exception_ports (3613)
        3413 | 3613 => Some(write_mig_reply(header, rcv_size, msg_id, KERN_SUCCESS, &[])),
        // task_get_exception_ports (3414) / thread_get_exception_ports (3614)
        // Exact Apple complex MIG reply (0 active exception ports):
        //   0x000..0x018: mach_msg_header_t (bits=0x8000_0012, size=424, id=req_id+100)
        //   0x018..0x01c: msgh_descriptor_count = 32
        //   0x01c..0x19c: mach_msg_port_descriptor_t old_handlers[32] (384 bytes)
        //   0x19c..0x1a4: NDR_record_t (int_rep = 1 at 0x1a0)
        //   0x1a4..0x1a8: masksCnt = 0
        3414 | 3614 => {
            let total = 424usize;
            if (rcv_size as usize) < total {
                return Some(MACH_RCV_TOO_LARGE);
            }
            unsafe {
                std::ptr::write_bytes(header, 0, total);
                (header as *mut u32).write_unaligned(0x8000_0012);
                (header.add(4) as *mut u32).write_unaligned(total as u32);
                (header.add(20) as *mut u32).write_unaligned(msg_id + 100);
                (header.add(24) as *mut u32).write_unaligned(32);
                header.add(0x1a0).write(1);
                (header.add(0x1a4) as *mut u32).write_unaligned(0);
            }
            Some(MACH_MSG_SUCCESS)
        }
        // thread_get_state (3603)
        3603 if is_thread && send_size >= 40 => {
            let flavor = unsafe { (header.add(32) as *const i32).read_unaligned() };
            let req_cnt = unsafe { (header.add(36) as *const u32).read_unaligned() }.min(614);
            let fill_ts64 = |dst: &mut [u8]| {
                #[cfg(target_arch = "x86_64")]
                if !gregs.is_null() && dst.len() >= 21 * 8 {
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
                            0x2b,
                            0,
                            0,
                        ]
                    };
                    for (i, v) in regs.iter().enumerate() {
                        dst[i * 8..(i + 1) * 8].copy_from_slice(&v.to_le_bytes());
                    }
                }
                #[cfg(not(target_arch = "x86_64"))]
                let _ = (dst, gregs);
            };
            let (out_cnt, mut pl) = match flavor {
                4 => {
                    let cnt = req_cnt.min(42);
                    let mut buf = vec![0u8; 4 + 42 * 4];
                    fill_ts64(&mut buf[4..]);
                    buf.truncate(4 + (cnt as usize) * 4);
                    (cnt, buf)
                }
                5 => {
                    let cnt = req_cnt.min(131);
                    (cnt, vec![0u8; 4 + (cnt as usize) * 4])
                }
                7 => {
                    let cnt = req_cnt.min(44);
                    let mut buf = vec![0u8; 4 + 44 * 4];
                    buf[4..8].copy_from_slice(&4i32.to_le_bytes());
                    buf[8..12].copy_from_slice(&42u32.to_le_bytes());
                    fill_ts64(&mut buf[12..]);
                    buf.truncate(4 + (cnt as usize) * 4);
                    (cnt, buf)
                }
                8 => {
                    let cnt = req_cnt.min(133);
                    let mut buf = vec![0u8; 4 + 133 * 4];
                    buf[4..8].copy_from_slice(&5i32.to_le_bytes());
                    buf[8..12].copy_from_slice(&131u32.to_le_bytes());
                    buf.truncate(4 + (cnt as usize) * 4);
                    (cnt, buf)
                }
                11 => {
                    let cnt = req_cnt.min(16);
                    (cnt, vec![0u8; 4 + (cnt as usize) * 4])
                }
                12 => {
                    let cnt = req_cnt.min(18);
                    let mut buf = vec![0u8; 4 + 18 * 4];
                    buf[4..8].copy_from_slice(&11i32.to_le_bytes());
                    buf[8..12].copy_from_slice(&16u32.to_le_bytes());
                    buf.truncate(4 + (cnt as usize) * 4);
                    (cnt, buf)
                }
                _ => (req_cnt, vec![0u8; 4 + (req_cnt as usize) * 4]),
            };
            pl[0..4].copy_from_slice(&out_cnt.to_le_bytes());
            Some(write_mig_reply(header, rcv_size, msg_id, KERN_SUCCESS, &pl))
        }
        // thread_info (3612)
        3612 if is_thread && send_size >= 40 => {
            let count = unsafe { (header.add(36) as *const u32).read_unaligned() }.min(64);
            let mut pl = vec![0u8; 4 + (count as usize) * 4];
            pl[0..4].copy_from_slice(&count.to_le_bytes());
            Some(write_mig_reply(header, rcv_size, msg_id, KERN_SUCCESS, &pl))
        }
        // mach_vm_allocate (4800)
        4800 if is_task && send_size >= 52 => {
            let mut addr = unsafe { (header.add(32) as *const u64).read_unaligned() };
            let size = unsafe { (header.add(40) as *const u64).read_unaligned() };
            let flags = unsafe { (header.add(48) as *const i32).read_unaligned() };
            let rc = mach_sys::darwin_mach_vm_allocate(remote, &mut addr, size, flags);
            Some(write_mig_reply(header, rcv_size, msg_id, rc, &addr.to_le_bytes()))
        }
        // mach_vm_deallocate (4801)
        4801 if is_task && send_size >= 48 => {
            let addr = unsafe { (header.add(32) as *const u64).read_unaligned() };
            let size = unsafe { (header.add(40) as *const u64).read_unaligned() };
            let rc = mach_sys::darwin_mach_vm_deallocate(remote, addr, size);
            Some(write_mig_reply(header, rcv_size, msg_id, rc, &[]))
        }
        // mach_vm_protect (4802)
        4802 if is_task && send_size >= 56 => {
            let addr = unsafe { (header.add(32) as *const u64).read_unaligned() };
            let size = unsafe { (header.add(40) as *const u64).read_unaligned() };
            let set_max = unsafe { (header.add(48) as *const i32).read_unaligned() };
            let new_prot = unsafe { (header.add(52) as *const i32).read_unaligned() };
            let rc = mach_sys::darwin_mach_vm_protect(remote, addr, size, set_max, new_prot);
            Some(write_mig_reply(header, rcv_size, msg_id, rc, &[]))
        }
        // mach_vm_region (4816)
        4816 if is_task && send_size >= 48 => {
            let mut addr = unsafe { (header.add(32) as *const u64).read_unaligned() };
            let flavor = unsafe { (header.add(40) as *const i32).read_unaligned() };
            let mut count = unsafe { (header.add(44) as *const u32).read_unaligned() }.min(16);
            let mut size = 0u64;
            let mut info = [0u32; 16];
            let mut obj = 0u32;
            let rc = mach_sys::darwin_mach_vm_region(
                remote,
                &mut addr,
                &mut size,
                flavor,
                info.as_mut_ptr(),
                &mut count,
                &mut obj,
            );
            if rc != KERN_SUCCESS {
                return Some(write_mig_reply(header, rcv_size, msg_id, rc, &[]));
            }
            let info_bytes = (count as usize * 4).min(info.len() * 4);
            let total = 24 + 4 + 12 + 8 + 4 + 8 + 8 + 4 + info_bytes;
            if (rcv_size as usize) < total {
                return Some(MACH_RCV_TOO_LARGE);
            }
            unsafe {
                std::ptr::write_bytes(header, 0, total);
                (header as *mut u32).write_unaligned(0x8000_0012);
                (header.add(4) as *mut u32).write_unaligned(total as u32);
                (header.add(20) as *mut u32).write_unaligned(msg_id + 100);
                (header.add(24) as *mut u32).write_unaligned(1);
                (header.add(28) as *mut u32).write_unaligned(obj);
                header.add(38).write(17);
                header.add(44).write(1);
                (header.add(48) as *mut i32).write_unaligned(KERN_SUCCESS);
                (header.add(52) as *mut u64).write_unaligned(addr);
                (header.add(60) as *mut u64).write_unaligned(size);
                (header.add(68) as *mut u32).write_unaligned(count);
                std::ptr::copy_nonoverlapping(info.as_ptr() as *const u8, header.add(72), info_bytes);
            }
            Some(MACH_MSG_SUCCESS)
        }
        // mach_vm_region_recurse (4817)
        4817 if is_task && send_size >= 48 => {
            let mut addr = unsafe { (header.add(32) as *const u64).read_unaligned() };
            let mut nest = unsafe { (header.add(40) as *const u32).read_unaligned() };
            let mut count = unsafe { (header.add(44) as *const u32).read_unaligned() }.min(16);
            let mut size = 0u64;
            let mut info = [0u32; 16];
            let rc = mach_sys::darwin_mach_vm_region_recurse(
                remote,
                &mut addr,
                &mut size,
                &mut nest,
                info.as_mut_ptr(),
                &mut count,
            );
            if rc != KERN_SUCCESS {
                return Some(write_mig_reply(header, rcv_size, msg_id, rc, &[]));
            }
            let info_bytes = (count as usize * 4).min(info.len() * 4);
            let mut pl = Vec::with_capacity(24 + info_bytes);
            pl.extend_from_slice(&addr.to_le_bytes());
            pl.extend_from_slice(&size.to_le_bytes());
            pl.extend_from_slice(&nest.to_le_bytes());
            pl.extend_from_slice(&count.to_le_bytes());
            let raw = unsafe { std::slice::from_raw_parts(info.as_ptr() as *const u8, info_bytes) };
            pl.extend_from_slice(raw);
            Some(write_mig_reply(header, rcv_size, msg_id, KERN_SUCCESS, &pl))
        }
        // mach_vm_read_overwrite (4818)
        4818 if is_task && send_size >= 56 => {
            let addr = unsafe { (header.add(32) as *const u64).read_unaligned() };
            let size = unsafe { (header.add(40) as *const u64).read_unaligned() };
            let data = unsafe { (header.add(48) as *const u64).read_unaligned() };
            let mut out_sz = 0u64;
            let rc = mach_sys::darwin_mach_vm_read_overwrite(remote, addr, size, data, &mut out_sz);
            Some(write_mig_reply(header, rcv_size, msg_id, rc, &out_sz.to_le_bytes()))
        }
        _ => Some(write_mig_reply(header, rcv_size, msg_id, KERN_FAILURE, &[])),
    }
}

fn dispatch_mach_trap(nr: u32, a: &[u64; 6], rsp: u64, gregs: *const i64) -> i64 {
    let r: i32 = match nr {
        // 10: _kernelrpc_mach_vm_allocate_trap(target, addr_ptr, size, flags)
        10 => mach_sys::darwin_mach_vm_allocate(a[0] as u32, a[1] as *mut u64, a[2], a[3] as c_int),
        // 12: _kernelrpc_mach_vm_deallocate_trap(target, addr, size)
        12 => mach_sys::darwin_mach_vm_deallocate(a[0] as u32, a[1], a[2]),
        // 14: _kernelrpc_mach_vm_protect_trap(target, addr, size, set_max, new_prot)
        14 => mach_sys::darwin_mach_vm_protect(a[0] as u32, a[1], a[2], a[3] as c_int, a[4] as c_int),
        // 15: _kernelrpc_mach_vm_map_trap(target, addr_ptr, size, mask, flags, cur_prot)
        15 => mach_sys::darwin_mach_vm_map(
            a[0] as u32,
            a[1] as *mut u64,
            a[2],
            a[3],
            a[4] as c_int,
            0,
            0,
            0,
            a[5] as c_int,
            a[5] as c_int,
            0,
        ),
        // 16: _kernelrpc_mach_port_allocate_trap(target, right, name_ptr)
        16 => mach_ipc::mach_port_allocate(a[0] as u32, a[1] as u32, a[2] as *mut u32),
        // 17: _kernelrpc_mach_port_destroy_trap
        17 => mach_ipc::mach_port_destroy(a[0] as u32, a[1] as u32),
        // 18: _kernelrpc_mach_port_deallocate_trap
        18 => mach_ipc::mach_port_deallocate(a[0] as u32, a[1] as u32),
        // 19: _kernelrpc_mach_port_mod_refs_trap(target, name, right, delta)
        19 => mach_ipc::mach_port_mod_refs(a[0] as u32, a[1] as u32, a[2] as u32, a[3] as i32),
        // 21: _kernelrpc_mach_port_insert_right_trap(target, name, poly, poly_poly)
        21 => mach_ipc::mach_port_insert_right(a[0] as u32, a[1] as u32, a[2] as u32, a[3] as u32),
        // 22: _kernelrpc_mach_port_insert_member_trap(target, name, pset)
        22 => mach_ipc::mach_port_insert_member(a[0] as u32, a[1] as u32, a[2] as u32),
        // 23: _kernelrpc_mach_port_extract_member_trap(target, name, pset)
        23 => mach_ipc::mach_port_extract_member(a[0] as u32, a[1] as u32, a[2] as u32),
        // 24: _kernelrpc_mach_port_construct_trap(target, options, context, name_ptr)
        24 => mach_ipc::mach_port_construct(a[0] as u32, a[1] as *const c_void, a[2], a[3] as *mut u32),
        // 25: _kernelrpc_mach_port_destruct_trap(target, name, srdelta, guard)
        25 => mach_ipc::mach_port_destruct(a[0] as u32, a[1] as u32, a[2] as i32, a[3]),
        // 26: mach_reply_port()
        26 => return mach_ipc::mach_reply_port() as i64,
        // 27: thread_self_trap()
        27 => return mach_ipc::mach_thread_self() as i64,
        // 28: task_self_trap()
        28 => return mach_ipc::mach_task_self() as i64,
        // 29: host_self_trap()
        29 => return mach_ipc::mach_host_self() as i64,
        // 31: mach_msg_trap / 32: mach_msg_overwrite_trap
        31 | 32 => {
            let header = a[0] as *mut u8;
            let option = a[1] as u32;
            let send_size = a[2] as u32;
            let rcv_size = a[3] as u32;
            let rcv_name = a[4] as u32;
            let timeout = a[5] as u32;
            let notify = if rsp >= 0x1000 {
                unsafe { ((rsp + 8) as *const u32).read_unaligned() }
            } else {
                0
            };
            if let Some(rc) = try_local_mig_rpc(header, option, send_size, rcv_size, gregs) {
                rc
            } else {
                mach_ipc::mach_msg(
                    header as *mut mach_ipc::MachMsgHeader,
                    option,
                    send_size,
                    rcv_size,
                    rcv_name,
                    timeout,
                    notify,
                )
            }
        }
        // 33: semaphore_signal_trap(signal_name)
        33 => mach_sys::darwin_semaphore_signal(a[0] as u32),
        // 34: semaphore_signal_all_trap(signal_name)
        34 => mach_sys::darwin_semaphore_signal_all(a[0] as u32),
        // 35: semaphore_signal_thread_trap(signal_name, thread)
        35 => mach_sys::darwin_semaphore_signal(a[0] as u32),
        // 36: semaphore_wait_trap(wait_name)
        36 => mach_sys::darwin_semaphore_wait(a[0] as u32),
        // 37: semaphore_wait_signal_trap(wait_name, signal_name)
        37 => {
            let _ = mach_sys::darwin_semaphore_signal(a[1] as u32);
            mach_sys::darwin_semaphore_wait(a[0] as u32)
        }
        // 38: semaphore_timedwait_trap(wait_name, wait_sec, wait_nsec)
        38 => mach_sys::darwin_semaphore_timedwait(a[0] as u32, a[1] as u32, a[2] as i32),
        // 39: semaphore_timedwait_signal_trap(wait_name, signal_name, wait_sec, wait_nsec)
        39 => {
            let _ = mach_sys::darwin_semaphore_signal(a[1] as u32);
            mach_sys::darwin_semaphore_timedwait(a[0] as u32, a[2] as u32, a[3] as i32)
        }
        // 45: task_for_pid(target, pid, out)
        45 => {
            let pid = a[1] as i32;
            let out = a[2] as *mut u32;
            if out.is_null() {
                KERN_INVALID_ARGUMENT
            } else if pid == unsafe { getpid() } {
                unsafe { *out = mach_ipc::mach_task_self(); }
                KERN_SUCCESS
            } else {
                KERN_FAILURE
            }
        }
        // 46: pid_for_task(task, pid_out)
        46 => mach_sys::darwin_pid_for_task(a[0] as u32, a[1] as *mut c_int),
        // 47: mach_msg2_trap(data, options64, bits_and_send, remote_and_local, voucher_and_id, desc_and_rcv_name, ...)
        47 => {
            let header = a[0] as *mut u8;
            if header.is_null() {
                return 0x1000_0002; // MACH_SEND_INVALID_DATA
            }
            let option = (a[1] & 0xffff_ffff) as u32;
            let msgh_bits = (a[2] & 0xffff_ffff) as u32;
            let send_size = (a[2] >> 32) as u32;
            let remote_port = (a[3] & 0xffff_ffff) as u32;
            let local_port = (a[3] >> 32) as u32;
            let voucher_port = (a[4] & 0xffff_ffff) as u32;
            let msg_id = (a[4] >> 32) as u32;
            let desc_count = (a[5] & 0xffff_ffff) as u32;
            let rcv_name = (a[5] >> 32) as u32;
            let (rcv_size, timeout) = if rsp >= 0x1000 {
                let w0 = unsafe { (rsp as *const u64).read_unaligned() };
                let w1 = unsafe { ((rsp + 8) as *const u64).read_unaligned() };
                let w2 = unsafe { ((rsp + 16) as *const u64).read_unaligned() };
                let r1 = (w1 & 0xffff_ffff) as u32;
                let r0 = (w0 & 0xffff_ffff) as u32;
                if (24..=65536).contains(&r1) {
                    (r1, (w2 & 0xffff_ffff) as u32)
                } else if (24..=65536).contains(&r0) {
                    (r0, (w1 & 0xffff_ffff) as u32)
                } else {
                    (4096, 0)
                }
            } else {
                (4096, 0)
            };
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
            if let Some(rc) = try_local_mig_rpc(header, option, send_size, rcv_size, gregs) {
                rc
            } else {
                mach_ipc::mach_msg(
                    header as *mut mach_ipc::MachMsgHeader,
                    option,
                    send_size,
                    rcv_size,
                    rcv_name,
                    timeout,
                    0,
                )
            }
        }
        // 59: swtch_pri / 60: swtch / 61: thread_switch
        59 | 60 | 61 => {
            unsafe { sched_yield(); }
            KERN_SUCCESS
        }
        // 89: mach_timebase_info_trap(info)
        89 => mach_ipc::mach_timebase_info(a[0] as *mut mach_ipc::MachTimebaseInfo),
        // 90: mach_wait_until_trap(deadline_ns)
        90 => {
            let now = mach_ipc::mach_absolute_time();
            if a[0] > now {
                let diff = a[0] - now;
                let ts = [(diff / 1_000_000_000) as i64, (diff % 1_000_000_000) as i64];
                unsafe { clock_nanosleep(1, 0, &ts, std::ptr::null_mut()); }
            }
            KERN_SUCCESS
        }
        // 91: mk_timer_create_trap
        91 => return mach_ipc::mach_reply_port() as i64,
        // 92..94: mk_timer_destroy / mk_timer_arm / mk_timer_cancel
        92 | 93 | 94 => KERN_SUCCESS,
        _ => KERN_FAILURE,
    };
    r as i64
}

fn check_i32(r: c_int) -> (i64, bool) {
    if r < 0 {
        (last_darwin_errno(), true)
    } else {
        (r as i64, false)
    }
}

fn check_isize(r: isize) -> (i64, bool) {
    if r < 0 {
        (last_darwin_errno(), true)
    } else {
        (r as i64, false)
    }
}

fn dispatch_bsd_syscall(nr: u32, a: &[u64; 6], arm_ctx: Option<&mut Arm64Context>) -> (i64, bool) {
    match nr {
        // 1: exit
        1 => {
            if let Some(ctx) = arm_ctx {
                ctx.exit_code = a[0];
                (a[0] as i64, false)
            } else {
                unsafe { _exit(a[0] as c_int) }
            }
        }
        // 3: read / 396: read_nocancel
        3 | 396 => check_isize(unsafe { read(a[0] as c_int, a[1] as *mut c_void, a[2] as usize) }),
        // 4: write / 397: write_nocancel
        4 | 397 => check_isize(unsafe { write(a[0] as c_int, a[1] as *const c_void, a[2] as usize) }),
        // 5: open / 398: open_nocancel
        5 | 398 => check_i32(posix::darwin_open(a[0] as *const c_char, a[1] as c_int, a[2] as u32)),
        // 6: close / 399: close_nocancel
        6 | 399 => {
            kqueue::on_fd_closed(a[0] as c_int);
            check_i32(unsafe { close(a[0] as c_int) })
        }
        // 20: getpid, 24: getuid, 25: geteuid, 39: getppid, 43: getegid, 47: getgid
        20 => (unsafe { getpid() } as i64, false),
        24 => (unsafe { getuid() } as i64, false),
        25 => (unsafe { geteuid() } as i64, false),
        // 26: ptrace (e.g. PT_DENY_ATTACH = 31)
        26 => (0, false),
        // 33: access
        33 => check_i32(unsafe { access(a[0] as *const c_char, a[1] as c_int) }),
        39 => (unsafe { getppid() } as i64, false),
        43 => (unsafe { getegid() } as i64, false),
        47 => (unsafe { getgid() } as i64, false),
        // 58: readlink
        58 => check_isize(unsafe { readlink(a[0] as *const c_char, a[1] as *mut c_char, a[2] as usize) }),
        // 73: munmap
        73 => check_i32(unsafe { munmap(a[0] as *mut c_void, a[1] as usize) }),
        // 74: mprotect
        74 => check_i32(unsafe { mprotect(a[0] as *mut c_void, a[1] as usize, a[2] as c_int) }),
        // 75: madvise
        75 => {
            check_i32(crate::libc_differs::madvise(a[0] as *mut c_void, a[1] as usize, a[2] as c_int))
        }
        // 92: fcntl / 406: fcntl_nocancel
        92 | 406 => check_i32(posix::darwin_fcntl(a[0] as c_int, a[1] as c_int, a[2] as isize)),
        // 116: gettimeofday
        116 => check_i32(unsafe { gettimeofday(a[0] as *mut c_void, a[1] as *mut c_void) }),
        // 153: pread / 414: pread_nocancel
        153 | 414 => check_isize(unsafe { pread(a[0] as c_int, a[1] as *mut c_void, a[2] as usize, a[3] as i64) }),
        // 154: pwrite / 415: pwrite_nocancel
        154 | 415 => check_isize(unsafe { pwrite(a[0] as c_int, a[1] as *const c_void, a[2] as usize, a[3] as i64) }),
        // 169: csops / 170: csops_audittoken
        169 | 170 => check_i32(posix::darwin_csops(
            a[0] as c_int,
            a[1] as u32,
            a[2] as *mut u32,
            a[3] as usize,
        )),
        // 197: mmap
        197 => {
            let p = posix::darwin_mmap(
                a[0] as *mut c_void,
                a[1] as usize,
                a[2] as c_int,
                a[3] as c_int,
                a[4] as c_int,
                a[5] as i64,
            );
            if p as isize == -1 {
                (last_darwin_errno(), true)
            } else {
                (p as usize as i64, false)
            }
        }
        // 199: lseek
        199 => {
            let r = unsafe { lseek(a[0] as c_int, a[1] as i64, a[2] as c_int) };
            if r < 0 { (last_darwin_errno(), true) } else { (r, false) }
        }
        // 202: __sysctl(name, namelen, oldp, oldlenp, newp, newlen)
        202 => check_i32(mach_sys::darwin_sysctl(
            a[0] as *const c_int,
            a[1] as u32,
            a[2] as *mut c_void,
            a[3] as *mut usize,
            a[4] as *mut c_void,
            a[5] as usize,
        )),
        // 234..=241: Darwin xattr syscalls (errno already translated to Darwin numbering by posix::darwin_*xattr)
        234 => {
            let r = posix::darwin_getxattr(
                a[0] as *const c_char,
                a[1] as *const c_char,
                a[2] as *mut c_void,
                a[3] as usize,
                a[4] as u32,
                a[5] as c_int,
            );
            if r < 0 { (unsafe { *__errno_location() as i64 }, true) } else { (r as i64, false) }
        }
        235 => {
            let r = posix::darwin_fgetxattr(
                a[0] as c_int,
                a[1] as *const c_char,
                a[2] as *mut c_void,
                a[3] as usize,
                a[4] as u32,
                a[5] as c_int,
            );
            if r < 0 { (unsafe { *__errno_location() as i64 }, true) } else { (r as i64, false) }
        }
        236 => {
            let r = posix::darwin_setxattr(
                a[0] as *const c_char,
                a[1] as *const c_char,
                a[2] as *const c_void,
                a[3] as usize,
                a[4] as u32,
                a[5] as c_int,
            );
            if r < 0 { (unsafe { *__errno_location() as i64 }, true) } else { (r as i64, false) }
        }
        237 => {
            let r = posix::darwin_fsetxattr(
                a[0] as c_int,
                a[1] as *const c_char,
                a[2] as *const c_void,
                a[3] as usize,
                a[4] as u32,
                a[5] as c_int,
            );
            if r < 0 { (unsafe { *__errno_location() as i64 }, true) } else { (r as i64, false) }
        }
        238 => {
            let r = posix::darwin_removexattr(a[0] as *const c_char, a[1] as *const c_char, a[2] as c_int);
            if r < 0 { (unsafe { *__errno_location() as i64 }, true) } else { (r as i64, false) }
        }
        239 => {
            let r = posix::darwin_fremovexattr(a[0] as c_int, a[1] as *const c_char, a[2] as c_int);
            if r < 0 { (unsafe { *__errno_location() as i64 }, true) } else { (r as i64, false) }
        }
        240 => {
            let r = posix::darwin_listxattr(a[0] as *const c_char, a[1] as *mut c_char, a[2] as usize, a[3] as c_int);
            if r < 0 { (unsafe { *__errno_location() as i64 }, true) } else { (r as i64, false) }
        }
        241 => {
            let r = posix::darwin_flistxattr(a[0] as c_int, a[1] as *mut c_char, a[2] as usize, a[3] as c_int);
            if r < 0 { (unsafe { *__errno_location() as i64 }, true) } else { (r as i64, false) }
        }
        // 274: __sysctlbyname(name, namelen, oldp, oldlenp, newp, newlen)
        274 => check_i32(sysctl::darwin_sysctlbyname(
            a[0] as *const c_char,
            a[2] as *mut c_void,
            a[3] as *mut usize,
            a[4] as *mut c_void,
            a[5] as usize,
        )),
        // 301: psynch_mutexwait(mutex, mgen, ugen, tid, flags)
        301 => {
            unsafe { sched_yield(); }
            (a[1] as u32 as i64, false)
        }
        // 302: psynch_mutexdrop(mutex, mgen, ugen, tid, flags)
        302 => {
            let b = psynch_bucket(a[0]);
            b.fetch_add(1, Ordering::Release);
            unsafe {
                syscall(SYS_FUTEX, b as *const AtomicU32 as usize, FUTEX_WAKE_PRIVATE as i64, 1i64, 0i64, 0i64, 0i64);
            }
            (0, false)
        }
        // 303: psynch_cvbroad / 304: psynch_cvsignal
        303 | 304 => {
            let b = psynch_bucket(a[0]);
            b.fetch_add(1, Ordering::Release);
            let count = if nr == 303 { i32::MAX as i64 } else { 1i64 };
            unsafe {
                syscall(SYS_FUTEX, b as *const AtomicU32 as usize, FUTEX_WAKE_PRIVATE as i64, count, 0i64, 0i64, 0i64);
            }
            (0, false)
        }
        // 305: psynch_cvwait
        305 => {
            let b = psynch_bucket(a[0]);
            let snap = b.load(Ordering::Acquire);
            #[repr(C)]
            struct Ts { sec: i64, nsec: i64 }
            let ts = Ts { sec: 0, nsec: 1_000_000 }; // 1ms bounded wait for spurious-wakeup safe cv loops
            let rc = unsafe {
                syscall(
                    SYS_FUTEX,
                    b as *const AtomicU32 as usize,
                    FUTEX_WAIT_PRIVATE as i64,
                    snap as i64,
                    &ts as *const Ts as usize,
                    0i64,
                    0i64,
                )
            };
            if rc == -1 && unsafe { *__errno_location() } == 110 {
                (0, false)
            } else {
                (0, false)
            }
        }
        // 306..309, 312: psynch_rw_* / psynch_cvclrprepost
        306 | 307 | 308 | 309 | 312 => (0, false),
        // 336: __proc_info(callnum, pid, flavor, arg, buffer, buffersize)
        336 => {
            let callnum = a[0] as u32;
            let pid = a[1] as c_int;
            let flavor = a[2] as u32;
            let arg = a[3];
            let buf = a[4] as *mut c_void;
            let size = a[5] as c_int;
            match (callnum, flavor) {
                (1, _) => check_i32(crate::system_more::proc_listpids(pid as u32, flavor, buf.cast(), size)),
                // PROC_INFO_CALL_PIDINFO (2) + PROC_PIDPATHINFO (11)
                (2, 11) => check_i32(posix::darwin_proc_pidpath(pid, buf as *mut c_char, size.max(0) as u32)),
                (2, _) => check_i32(posix::darwin_proc_pidinfo(pid, flavor as c_int, arg, buf, size)),
                _ => (0, false),
            }
        }
        // 338: stat64
        338 => check_i32(posix::darwin_stat64(a[0] as *const c_char, a[1] as *mut posix::DarwinStat64)),
        // 339: fstat64
        339 => check_i32(posix::darwin_fstat64(a[0] as c_int, a[1] as *mut posix::DarwinStat64)),
        // 340: lstat64
        340 => check_i32(posix::darwin_lstat64(a[0] as *const c_char, a[1] as *mut posix::DarwinStat64)),
        // 360: bsdthread_create, 361: bsdthread_terminate, 366: bsdthread_register, 478: bsdthread_ctl
        360 | 361 | 478 => (0, false),
        366 => (0x4000_0000, false),
        // 362: kqueue
        362 => check_i32(kqueue::darwin_kqueue()),
        // 363: kevent(kq, changelist, nchanges, eventlist, nevents, timeout)
        363 => check_i32(kqueue::darwin_kevent(
            a[0] as c_int,
            a[1] as *const kqueue::KEvent,
            a[2] as c_int,
            a[3] as *mut kqueue::KEvent,
            a[4] as c_int,
            a[5] as *const kqueue::Timespec,
        )),
        // 369: kevent64 / 374: kevent_qos
        369 | 374 => {
            let flags = a[5] as u32;
            let zero_ts = kqueue::Timespec { tv_sec: 0, tv_nsec: 0 };
            let timeout = if (flags & 1) != 0 {
                &zero_ts as *const kqueue::Timespec
            } else {
                std::ptr::null()
            };
            check_i32(kqueue::darwin_kevent64(
                a[0] as c_int,
                a[1] as *const kqueue::KEvent64,
                a[2] as c_int,
                a[3] as *mut kqueue::KEvent64,
                a[4] as c_int,
                flags,
                timeout,
            ))
        }
        // 372: thread_selfid
        372 => ((unsafe { syscall(SYS_GETTID) }).max(1) as u32 as i64, false),
        // 432: fileport_makeport(fd, port_out)
        432 => {
            let r = mach_ipc::fileport_makeport(a[0] as c_int, a[1] as *mut u32);
            if r < 0 { (unsafe { *__errno_location() as i64 }, true) } else { (0, false) }
        }
        // 433: fileport_makefd(port)
        433 => {
            let r = mach_ipc::fileport_makefd(a[0] as u32);
            if r < 0 { (unsafe { *__errno_location() as i64 }, true) } else { (r as i64, false) }
        }
        // 463: openat / 464: openat_nocancel
        463 | 464 => {
            let ldirfd = if (a[0] as c_int) == -2 { -100i64 } else { a[0] as c_int as i64 };
            let lf = darwin_to_linux_open_flags(a[2] as c_int);
            let r = unsafe { syscall(257, ldirfd, a[1] as *const c_char, lf as i64, a[3] as u32 as i64) };
            if r < 0 { (last_darwin_errno(), true) } else { (r, false) }
        }
        // 469: fstatat64
        469 => check_i32(posix::darwin_fstatat64(
            a[0] as c_int,
            a[1] as *const c_char,
            a[2] as *mut posix::DarwinStat64,
            a[3] as c_int,
        )),
        // 473: readlinkat
        473 => {
            let ldirfd = if (a[0] as c_int) == -2 { -100 } else { a[0] as c_int };
            check_isize(unsafe { readlinkat(ldirfd, a[1] as *const c_char, a[2] as *mut c_char, a[3] as usize) })
        }
        // 500: getentropy
        500 => {
            if a[1] > 256 {
                (DARWIN_EIO, true)
            } else if a[1] == 0 {
                (0, false)
            } else if a[0] < 0x1000 {
                (14, true) // EFAULT
            } else {
                let r = unsafe { getrandom(a[0] as *mut c_void, a[1] as usize, 0) };
                if r < 0 { (last_darwin_errno(), true) } else { (0, false) }
            }
        }
        // 515: ulock_wait / 516: ulock_wake
        515 => {
            let rc = sync::ulock_wait(a[0] as u32, a[1] as *const AtomicU32, a[2], a[3] as u32);
            if rc < 0 { (DARWIN_ETIMEDOUT, true) } else { (rc as i64, false) }
        }
        516 => {
            let rc = sync::ulock_wake(a[0] as u32, a[1] as *const AtomicU32, a[2]);
            if rc < 0 { (last_darwin_errno(), true) } else { (rc as i64, false) }
        }
        _ => (DARWIN_ENOSYS, true),
    }
}

pub(crate) fn darwin_to_linux_open_flags(df: c_int) -> c_int {
    let mut lf = df & 3; // O_RDONLY/O_WRONLY/O_RDWR
    if (df & 0x0004) != 0 { lf |= 0o4000; }          // O_NONBLOCK
    if (df & 0x0008) != 0 { lf |= 0o2000; }          // O_APPEND
    if (df & 0x0080) != 0 { lf |= 0o4010000; }       // O_SYNC
    if (df & 0x0100) != 0 { lf |= 0o400000; }        // O_NOFOLLOW
    if (df & 0x0200) != 0 { lf |= 0o100; }           // O_CREAT
    if (df & 0x0400) != 0 { lf |= 0o1000; }          // O_TRUNC
    if (df & 0x0800) != 0 { lf |= 0o200; }           // O_EXCL
    if (df & 0x0010_0000) != 0 { lf |= 0o200000; }   // O_DIRECTORY
    if (df & 0x0100_0000) != 0 { lf |= 0o2000000; }  // O_CLOEXEC
    lf
}

// --- 7-instruction Linux seccomp-bpf filter + SIGSYS handler for raw x86_64 XNU syscalls ---

#[cfg(target_arch = "x86_64")]
#[repr(C)]
pub(crate) struct LinuxSigaction {
    pub(crate) sa_handler: usize,
    pub(crate) sa_mask: [u64; 16],
    pub(crate) sa_flags: c_int,
    pub(crate) _pad: c_int,
    pub(crate) sa_restorer: usize,
}

#[cfg(target_arch = "x86_64")]
const _: () = assert!(std::mem::size_of::<LinuxSigaction>() == 152);

#[cfg(target_arch = "x86_64")]
#[repr(C)]
struct SockFilter {
    code: u16,
    jt: u8,
    jf: u8,
    k: u32,
}

#[cfg(target_arch = "x86_64")]
#[repr(C)]
struct SockFprog {
    len: u16,
    _pad: [u8; 6],
    filter: *const SockFilter,
}

static SECCOMP_INSTALLED: AtomicBool = AtomicBool::new(false);

#[cfg(target_arch = "x86_64")]
extern "C" fn sigsys_handler(_sig: c_int, info: *const u8, uctx: *mut u8) {
    if info.is_null() || uctx.is_null() {
        return;
    }
    let si_code = unsafe { (info.add(SI_CODE_OFF) as *const c_int).read_unaligned() };
    if si_code != SYS_SECCOMP {
        return;
    }
    let gregs = unsafe { uctx.add(GREGS_OFF) as *mut i64 };
    let si_nr = unsafe { (info.add(SI_SYSCALL_OFF) as *const c_int).read_unaligned() as u32 };
    let rax_nr = unsafe { *gregs.add(REG_RAX) as u32 };
    let full_nr = if (si_nr >> 24) != 0 { si_nr } else { rax_nr };
    let class = full_nr >> 24;
    let nr = full_nr & 0x00ff_ffff;

    let a = unsafe {
        [
            *gregs.add(REG_RDI) as u64,
            *gregs.add(REG_RSI) as u64,
            *gregs.add(REG_RDX) as u64,
            *gregs.add(REG_R10) as u64,
            *gregs.add(REG_R8) as u64,
            *gregs.add(REG_R9) as u64,
        ]
    };
    let rsp = unsafe { *gregs.add(REG_RSP) as u64 };
    let rip = unsafe { *gregs.add(REG_RIP) as u64 };

    match class {
        SYSCALL_CLASS_MACH => {
            let ret = dispatch_mach_trap(nr, &a, rsp, gregs as *const i64);
            telemetry().record_syscall(1, nr, rip, ret, false);
            unsafe { *gregs.add(REG_RAX) = ret; }
        }
        SYSCALL_CLASS_UNIX => {
            let (ret, err) = dispatch_bsd_syscall(nr, &a, None);
            telemetry().record_syscall(2, nr, rip, ret, err);
            unsafe {
                *gregs.add(REG_RAX) = ret;
                let efl = *gregs.add(REG_EFL);
                *gregs.add(REG_EFL) = if err { efl | 1 } else { efl & !1 };
            }
        }
        SYSCALL_CLASS_MDEP => {
            telemetry().record_syscall(3, nr, rip, 0, false);
            unsafe {
                *gregs.add(REG_RAX) = 0;
                let efl = *gregs.add(REG_EFL);
                *gregs.add(REG_EFL) = efl & !1;
            }
        }
        _ => {
            telemetry().record_syscall(class as u8, nr, rip, -DARWIN_ENOSYS, true);
            unsafe {
                *gregs.add(REG_RAX) = -DARWIN_ENOSYS;
                let efl = *gregs.add(REG_EFL);
                *gregs.add(REG_EFL) = efl | 1;
            }
        }
    }
}

/// Register the `SIGSYS` handler and install the 7-instruction `seccomp-bpf` filter trapping
/// only Darwin XNU syscalls (`0x0100_0000 <= nr < 0x0400_0000`), adding 0 ns overhead to all
/// native Linux syscalls. Idempotent across calls.
pub fn install_x64_xnu_seccomp_filter() -> bool {
    #[cfg(not(target_arch = "x86_64"))]
    {
        false
    }
    #[cfg(target_arch = "x86_64")]
    {
        if SECCOMP_INSTALLED.swap(true, Ordering::AcqRel) {
            return true;
        }
        // 1. Register SIGSYS handler with SA_SIGINFO before activating seccomp.
        let act = LinuxSigaction {
            sa_handler: sigsys_handler as *const () as usize,
            sa_mask: [0; 16],
            sa_flags: SA_SIGINFO,
            _pad: 0,
            sa_restorer: 0,
        };
        if unsafe { sigaction(SIGSYS, &act, std::ptr::null_mut()) } != 0 {
            SECCOMP_INSTALLED.store(false, Ordering::Release);
            return false;
        }

        // 2. Install the 7-instruction BPF filter.
        const BPF_LD: u16 = 0x00;
        const BPF_W: u16 = 0x00;
        const BPF_ABS: u16 = 0x20;
        const BPF_JMP: u16 = 0x05;
        const BPF_JGE: u16 = 0x30;
        const BPF_JEQ: u16 = 0x10;
        const BPF_K: u16 = 0x00;
        const BPF_RET: u16 = 0x06;
        const SECCOMP_RET_ALLOW: u32 = 0x7fff_0000;
        const SECCOMP_RET_TRAP: u32 = 0x0003_0000;
        const AUDIT_ARCH_X86_64: u32 = 0xc000_003e;

        static FILTER: [SockFilter; 7] = [
            SockFilter { code: BPF_LD | BPF_W | BPF_ABS, jt: 0, jf: 0, k: 4 },
            SockFilter { code: BPF_JMP | BPF_JEQ | BPF_K, jt: 0, jf: 4, k: AUDIT_ARCH_X86_64 },
            SockFilter { code: BPF_LD | BPF_W | BPF_ABS, jt: 0, jf: 0, k: 0 },
            SockFilter { code: BPF_JMP | BPF_JGE | BPF_K, jt: 0, jf: 2, k: 0x0100_0000 },
            SockFilter { code: BPF_JMP | BPF_JGE | BPF_K, jt: 1, jf: 0, k: 0x0400_0000 },
            SockFilter { code: BPF_RET | BPF_K, jt: 0, jf: 0, k: SECCOMP_RET_TRAP },
            SockFilter { code: BPF_RET | BPF_K, jt: 0, jf: 0, k: SECCOMP_RET_ALLOW },
        ];
        let prog = SockFprog {
            len: FILTER.len() as u16,
            _pad: [0; 6],
            filter: FILTER.as_ptr(),
        };
        let ok = unsafe {
            prctl(38, 1, 0, 0, 0); // PR_SET_NO_NEW_PRIVS
            syscall(317, 1u64, 0u64, &prog as *const SockFprog) == 0 // SYS_seccomp
        };
        if !ok {
            SECCOMP_INSTALLED.store(false, Ordering::Release);
        }
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;

    #[test]
    fn arm64_svc_dispatches_widevine_and_chromium_syscalls() {
        let mut ctx = Arm64Context::default();

        // Mach task_self_trap (-28)
        ctx.x[16] = (-28i64) as u64;
        dispatch_arm64_svc(&mut ctx, 0x80);
        assert_eq!(ctx.x[0], mach_ipc::mach_task_self() as u64);
        assert_eq!(ctx.nzcv & NZCV_C, 0);

        // Mach timebase_info_trap (-89)
        let mut tb = mach_ipc::MachTimebaseInfo { numer: 0, denom: 0 };
        ctx.x[16] = (-89i64) as u64;
        ctx.x[0] = &mut tb as *mut _ as u64;
        dispatch_arm64_svc(&mut ctx, 0x80);
        assert_eq!(ctx.x[0], 0);
        assert_eq!((tb.numer, tb.denom), (1, 1));

        // BSD csops (169) -> CS_VALID | CS_HARD | CS_KILL | CS_RUNTIME
        let mut cs_flags = 0u32;
        ctx.x[16] = 169;
        ctx.x[0] = 0;
        ctx.x[1] = 0; // CS_OPS_STATUS
        ctx.x[2] = &mut cs_flags as *mut u32 as u64;
        ctx.x[3] = 4;
        dispatch_arm64_svc(&mut ctx, 0x80);
        assert_eq!(ctx.x[0], 0);
        assert_eq!(ctx.nzcv & NZCV_C, 0);
        assert_eq!(cs_flags, 0x0001_0301);

        // BSD getentropy (500): >256 must fail with EIO (5) + carry set
        let mut ent = [0u8; 32];
        ctx.x[16] = 500;
        ctx.x[0] = ent.as_mut_ptr() as u64;
        ctx.x[1] = 257;
        dispatch_arm64_svc(&mut ctx, 0x80);
        assert_eq!(ctx.x[0], 5);
        assert_ne!(ctx.nzcv & NZCV_C, 0);

        // BSD getentropy (500): 32 bytes succeeds
        ctx.x[0] = ent.as_mut_ptr() as u64;
        ctx.x[1] = 32;
        dispatch_arm64_svc(&mut ctx, 0x80);
        assert_eq!(ctx.x[0], 0);
        assert_eq!(ctx.nzcv & NZCV_C, 0);

        // BSD kqueue (362) + close (6)
        ctx.x[16] = 362;
        dispatch_arm64_svc(&mut ctx, 0x80);
        assert_eq!(ctx.nzcv & NZCV_C, 0);
        let kq = ctx.x[0];
        assert!((kq as i64) >= 0);
        ctx.x[16] = 6;
        ctx.x[0] = kq;
        dispatch_arm64_svc(&mut ctx, 0x80);
        assert_eq!(ctx.x[0], 0);
        assert_eq!(ctx.nzcv & NZCV_C, 0);
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn seccomp_sigsys_traps_raw_xnu_bsd_mach_and_mig_syscalls() {
        use std::arch::asm;

        assert!(install_x64_xnu_seccomp_filter());
        // Idempotent second call must return true
        assert!(install_x64_xnu_seccomp_filter());

        // 1. Raw XNU task_self_trap (0x0100_001c), thread_self_trap (0x0100_001b), host_self_trap (0x0100_001d)
        let (task_port, thread_port, host_port): (u64, u64, u64);
        unsafe {
            asm!("syscall", in("rax") 0x0100_001cu64, lateout("rax") task_port, out("rcx") _, out("r11") _);
            asm!("syscall", in("rax") 0x0100_001bu64, lateout("rax") thread_port, out("rcx") _, out("r11") _);
            asm!("syscall", in("rax") 0x0100_001du64, lateout("rax") host_port, out("rcx") _, out("r11") _);
        }
        assert_eq!(task_port as u32, mach_ipc::mach_task_self());
        assert_eq!(thread_port as u32, mach_ipc::mach_thread_self());
        assert_eq!(host_port as u32, mach_ipc::mach_host_self());

        // 2. Raw XNU mach_timebase_info_trap (0x0100_0059)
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

        // 3. Raw XNU vm_allocate (0x0100_000a) + vm_protect (0x0100_000e) + vm_deallocate (0x0100_000c)
        let mut vm_addr = 0u64;
        let (alloc_rc, prot_rc, dealloc_rc): (i64, i64, i64);
        unsafe {
            asm!(
                "syscall",
                in("rax") 0x0100_000au64,
                in("rdi") task_port,
                in("rsi") &mut vm_addr as *mut u64,
                in("rdx") 4096u64,
                in("r10") 1u64, // VM_FLAGS_ANYWHERE
                lateout("rax") alloc_rc,
                out("rcx") _,
                out("r11") _,
            );
            asm!(
                "syscall",
                in("rax") 0x0100_000eu64,
                in("rdi") task_port,
                in("rsi") vm_addr,
                in("rdx") 4096u64,
                in("r10") 0u64,
                in("r8") 3u64, // VM_PROT_READ | VM_PROT_WRITE
                lateout("rax") prot_rc,
                out("rcx") _,
                out("r11") _,
            );
            asm!(
                "syscall",
                in("rax") 0x0100_000cu64,
                in("rdi") task_port,
                in("rsi") vm_addr,
                in("rdx") 4096u64,
                lateout("rax") dealloc_rc,
                out("rcx") _,
                out("r11") _,
            );
        }
        assert_eq!(alloc_rc, 0);
        assert_ne!(vm_addr, 0);
        assert_eq!(prot_rc, 0);
        assert_eq!(dealloc_rc, 0);

        // 4. Raw XNU mach_msg_trap (0x0100_001f) local MIG host_info (id=200) + mach_msg2_trap (0x0100_002f) task_info (id=3405)
        let mut msg = [0u8; 256];
        unsafe {
            (msg.as_mut_ptr() as *mut u32).write_unaligned(0x13);
            (msg.as_mut_ptr().add(4) as *mut u32).write_unaligned(40);
            (msg.as_mut_ptr().add(8) as *mut u32).write_unaligned(host_port as u32);
            (msg.as_mut_ptr().add(20) as *mut u32).write_unaligned(200); // host_info
            (msg.as_mut_ptr().add(32) as *mut i32).write_unaligned(1); // HOST_BASIC_INFO
            (msg.as_mut_ptr().add(36) as *mut u32).write_unaligned(12);
        }
        let mig_rc: i64;
        unsafe {
            asm!(
                "syscall",
                in("rax") 0x0100_001fu64,
                in("rdi") msg.as_mut_ptr(),
                in("rsi") 3u64, // MACH_SEND_MSG | MACH_RCV_MSG
                in("rdx") 40u64,
                in("r10") 256u64,
                in("r8") 0u64,
                in("r9") 0u64,
                lateout("rax") mig_rc,
                out("rcx") _,
                out("r11") _,
            );
        }
        assert_eq!(mig_rc, 0);
        let reply_id = unsafe { (msg.as_ptr().add(20) as *const u32).read_unaligned() };
        let ret_code = unsafe { (msg.as_ptr().add(32) as *const i32).read_unaligned() };
        let max_cpus = unsafe { (msg.as_ptr().add(40) as *const u32).read_unaligned() };
        assert_eq!(reply_id, 300);
        assert_eq!(ret_code, 0);
        assert!(max_cpus >= 1);

        // mach_msg2_trap (0x0100_002f) for task_info (3405)
        let mut msg2 = [0u8; 256];
        unsafe {
            (msg2.as_mut_ptr().add(32) as *mut u32).write_unaligned(20); // MACH_TASK_BASIC_INFO
            (msg2.as_mut_ptr().add(36) as *mut u32).write_unaligned(12);
        }
        let msg2_rc: i64;
        unsafe {
            asm!(
                "push 0",
                "push 256",
                "push 0",
                "syscall",
                "add rsp, 24",
                in("rax") 0x0100_002fu64,
                in("rdi") msg2.as_mut_ptr(),
                in("rsi") 3u64, // SEND | RCV
                in("rdx") (40u64 << 32) | 0x13u64,
                in("r10") task_port,
                in("r8") (3405u64 << 32),
                in("r9") 0u64,
                lateout("rax") msg2_rc,
                out("rcx") _,
                out("r11") _,
            );
        }
        assert_eq!(msg2_rc, 0);
        assert_eq!(unsafe { (msg2.as_ptr().add(20) as *const u32).read_unaligned() }, 3505);

        // 5. Raw XNU semaphore_signal_trap (33) + semaphore_wait_trap (36) + semaphore_timedwait_trap (38)
        let mut sem_id = 0u32;
        assert_eq!(mach_sys::darwin_semaphore_create(1, &mut sem_id, 0, 0), 0);
        let (sig_rc, wait_rc, tw_rc): (i64, i64, i64);
        unsafe {
            asm!("syscall", in("rax") 0x0100_0021u64, in("rdi") sem_id as u64, lateout("rax") sig_rc, out("rcx") _, out("r11") _);
            asm!("syscall", in("rax") 0x0100_0024u64, in("rdi") sem_id as u64, lateout("rax") wait_rc, out("rcx") _, out("r11") _);
            asm!(
                "syscall",
                in("rax") 0x0100_0026u64,
                in("rdi") sem_id as u64,
                in("rsi") 0u64,
                in("rdx") 5_000_000u64, // 5ms
                lateout("rax") tw_rc,
                out("rcx") _,
                out("r11") _,
            );
        }
        assert_eq!(sig_rc, 0);
        assert_eq!(wait_rc, 0);
        assert_eq!(tw_rc, 49); // KERN_OPERATION_TIMED_OUT
        assert_eq!(mach_sys::darwin_semaphore_destroy(1, sem_id), 0);

        // 6. Raw XNU BSD getpid (0x0200_0014), close(-1) error path (0x0200_0006 -> CF=1, EBADF=9)
        let (pid_ret, pid_carry, err_ret, err_carry): (u64, u8, u64, u8);
        unsafe {
            asm!(
                "syscall", "setc {c}",
                in("rax") 0x0200_0014u64,
                lateout("rax") pid_ret, c = out(reg_byte) pid_carry, out("rcx") _, out("r11") _,
            );
            asm!(
                "syscall", "setc {c}",
                in("rax") 0x0200_0006u64,
                in("rdi") (-1i64) as u64,
                lateout("rax") err_ret, c = out(reg_byte) err_carry, out("rcx") _, out("r11") _,
            );
        }
        assert_eq!(pid_carry, 0);
        assert_eq!(pid_ret as i32, unsafe { getpid() });
        assert_eq!(err_carry, 1);
        assert_eq!(err_ret, 9);

        // 7. Raw XNU BSD open_nocancel (398) + fstat64 (339) + close_nocancel (399) + stat64 (338) + csops_audittoken (170)
        let devnull = CString::new("/dev/null").unwrap();
        let (fd_ret, fd_carry, st_ret, st_carry, cl_ret, cl_carry): (i64, u8, i64, u8, i64, u8);
        let mut st = posix::DarwinStat64::default();
        unsafe {
            asm!(
                "syscall", "setc {c}",
                in("rax") 0x0200_018eu64, // open_nocancel (398)
                in("rdi") devnull.as_ptr(),
                in("rsi") 0u64,
                in("rdx") 0u64,
                lateout("rax") fd_ret, c = out(reg_byte) fd_carry, out("rcx") _, out("r11") _,
            );
            asm!(
                "syscall", "setc {c}",
                in("rax") 0x0200_0153u64, // fstat64 (339)
                in("rdi") fd_ret as u64,
                in("rsi") &mut st as *mut posix::DarwinStat64,
                lateout("rax") st_ret, c = out(reg_byte) st_carry, out("rcx") _, out("r11") _,
            );
            asm!(
                "syscall", "setc {c}",
                in("rax") 0x0200_018fu64, // close_nocancel (399)
                in("rdi") fd_ret as u64,
                lateout("rax") cl_ret, c = out(reg_byte) cl_carry, out("rcx") _, out("r11") _,
            );
        }
        assert_eq!((fd_carry, st_carry, cl_carry), (0, 0, 0));
        assert!(fd_ret >= 0 && st_ret == 0 && cl_ret == 0);
        assert_ne!(st.st_mode, 0);

        let mut cs_flags = 0u32;
        let (cs_ret, cs_carry): (i64, u8);
        unsafe {
            asm!(
                "syscall", "setc {c}",
                in("rax") 0x0200_00aau64, // csops_audittoken (170)
                in("rdi") 0u64,
                in("rsi") 0u64,
                in("rdx") &mut cs_flags as *mut u32,
                in("r10") 4u64,
                in("r8") 0u64,
                lateout("rax") cs_ret, c = out(reg_byte) cs_carry, out("rcx") _, out("r11") _,
            );
        }
        assert_eq!((cs_ret, cs_carry), (0, 0));
        assert_eq!(cs_flags, 0x0001_0301);

        // 8. Raw XNU BSD __sysctlbyname (274) + __proc_info PROC_PIDPATHINFO (336) + kqueue (362) + kevent64 (369)
        let key = CString::new("hw.ncpu").unwrap();
        let mut ncpu = 0u32;
        let mut ncpu_len = 4usize;
        let (sc_ret, sc_carry): (i64, u8);
        unsafe {
            asm!(
                "syscall", "setc {c}",
                in("rax") 0x0200_0112u64, // __sysctlbyname (274)
                in("rdi") key.as_ptr(),
                in("rsi") 7u64,
                in("rdx") &mut ncpu as *mut u32,
                in("r10") &mut ncpu_len as *mut usize,
                in("r8") 0u64,
                in("r9") 0u64,
                lateout("rax") sc_ret, c = out(reg_byte) sc_carry, out("rcx") _, out("r11") _,
            );
        }
        assert_eq!((sc_ret, sc_carry), (0, 0));
        assert!(ncpu >= 1);

        let mut path_buf = [0u8; 512];
        let (pi_ret, pi_carry): (i64, u8);
        unsafe {
            asm!(
                "syscall", "setc {c}",
                in("rax") 0x0200_0150u64, // __proc_info (336)
                in("rdi") 2u64, // PROC_INFO_CALL_PIDINFO
                in("rsi") 0u64, // self
                in("rdx") 11u64, // PROC_PIDPATHINFO
                in("r10") 0u64,
                in("r8") path_buf.as_mut_ptr(),
                in("r9") path_buf.len() as u64,
                lateout("rax") pi_ret, c = out(reg_byte) pi_carry, out("rcx") _, out("r11") _,
            );
        }
        assert_eq!(pi_carry, 0);
        assert!(pi_ret > 0);

        let (kq_ret, kq_carry, ke_ret, ke_carry): (i64, u8, i64, u8);
        unsafe {
            asm!(
                "syscall", "setc {c}",
                in("rax") 0x0200_016au64, // kqueue (362)
                lateout("rax") kq_ret, c = out(reg_byte) kq_carry, out("rcx") _, out("r11") _,
            );
            asm!(
                "syscall", "setc {c}",
                in("rax") 0x0200_0171u64, // kevent64 (369)
                in("rdi") kq_ret as u64,
                in("rsi") 0u64,
                in("rdx") 0u64,
                in("r10") 0u64,
                in("r8") 0u64,
                in("r9") 1u64, // KEVENT_FLAG_IMMEDIATE
                lateout("rax") ke_ret, c = out(reg_byte) ke_carry, out("rcx") _, out("r11") _,
            );
            close(kq_ret as c_int);
        }
        assert_eq!((kq_carry, ke_carry), (0, 0));
        assert!(kq_ret >= 0 && ke_ret == 0);

        // 9. Raw XNU BSD mmap (197) + mprotect (74) + munmap (73), stat64 (338) / lstat64 (340),
        //    getentropy (500), bsdthread_register (366) / bsdthread_ctl (478), psynch_* (301..304)
        let (map_ret, map_carry, mp_ret, mp_carry, unmap_ret, unmap_carry): (i64, u8, i64, u8, i64, u8);
        unsafe {
            asm!(
                "syscall", "setc {c}",
                in("rax") 0x0200_00c5u64, // mmap (197)
                in("rdi") 0u64,
                in("rsi") 4096u64,
                in("rdx") 3u64,      // PROT_READ | PROT_WRITE
                in("r10") 0x1002u64, // MAP_PRIVATE | Darwin MAP_ANON (0x1000)
                in("r8") (-1i64) as u64,
                in("r9") 0u64,
                lateout("rax") map_ret, c = out(reg_byte) map_carry, out("rcx") _, out("r11") _,
            );
            asm!(
                "syscall", "setc {c}",
                in("rax") 0x0200_004au64, // mprotect (74)
                in("rdi") map_ret as u64,
                in("rsi") 4096u64,
                in("rdx") 1u64, // PROT_READ
                lateout("rax") mp_ret, c = out(reg_byte) mp_carry, out("rcx") _, out("r11") _,
            );
            asm!(
                "syscall", "setc {c}",
                in("rax") 0x0200_0049u64, // munmap (73)
                in("rdi") map_ret as u64,
                in("rsi") 4096u64,
                lateout("rax") unmap_ret, c = out(reg_byte) unmap_carry, out("rcx") _, out("r11") _,
            );
        }
        assert_eq!((map_carry, mp_carry, unmap_carry), (0, 0, 0));
        assert!(map_ret > 0x1000 && mp_ret == 0 && unmap_ret == 0);

        let mut st_path = posix::DarwinStat64::default();
        let mut lst_path = posix::DarwinStat64::default();
        let mut ent = [0u8; 16];
        let (s64_rc, s64_c, ls64_rc, ls64_c, ent_rc, ent_c, bt_rc, bt_c, ps_rc, ps_c):
            (i64, u8, i64, u8, i64, u8, i64, u8, i64, u8);
        unsafe {
            asm!(
                "syscall", "setc {c}",
                in("rax") 0x0200_0152u64, // stat64 (338)
                in("rdi") devnull.as_ptr(),
                in("rsi") &mut st_path as *mut posix::DarwinStat64,
                lateout("rax") s64_rc, c = out(reg_byte) s64_c, out("rcx") _, out("r11") _,
            );
            asm!(
                "syscall", "setc {c}",
                in("rax") 0x0200_0154u64, // lstat64 (340)
                in("rdi") devnull.as_ptr(),
                in("rsi") &mut lst_path as *mut posix::DarwinStat64,
                lateout("rax") ls64_rc, c = out(reg_byte) ls64_c, out("rcx") _, out("r11") _,
            );
            asm!(
                "syscall", "setc {c}",
                in("rax") 0x0200_01f4u64, // getentropy (500)
                in("rdi") ent.as_mut_ptr(),
                in("rsi") ent.len() as u64,
                lateout("rax") ent_rc, c = out(reg_byte) ent_c, out("rcx") _, out("r11") _,
            );
            asm!(
                "syscall", "setc {c}",
                in("rax") 0x0200_016eu64, // bsdthread_register (366)
                lateout("rax") bt_rc, c = out(reg_byte) bt_c, out("rcx") _, out("r11") _,
            );
            asm!(
                "syscall", "setc {c}",
                in("rax") 0x0200_0130u64, // psynch_cvsignal (304)
                in("rdi") &ent as *const _ as u64,
                lateout("rax") ps_rc, c = out(reg_byte) ps_c, out("rcx") _, out("r11") _,
            );
        }
        assert_eq!((s64_rc, s64_c, ls64_rc, ls64_c, ent_rc, ent_c, bt_c, ps_rc, ps_c), (0, 0, 0, 0, 0, 0, 0, 0, 0));
        assert_ne!(st_path.st_mode, 0);
        assert_ne!(lst_path.st_mode, 0);
        assert_ne!(bt_rc, 0);

        // 10. Raw XNU local MIG thread_get_state (3603, x86_THREAD_STATE64) & mach_vm_region (4816)
        let mut tmsg = [0u8; 256];
        unsafe {
            (tmsg.as_mut_ptr() as *mut u32).write_unaligned(0x13);
            (tmsg.as_mut_ptr().add(4) as *mut u32).write_unaligned(40);
            (tmsg.as_mut_ptr().add(8) as *mut u32).write_unaligned(thread_port as u32);
            (tmsg.as_mut_ptr().add(20) as *mut u32).write_unaligned(3603);
            (tmsg.as_mut_ptr().add(32) as *mut i32).write_unaligned(4); // x86_THREAD_STATE64
            (tmsg.as_mut_ptr().add(36) as *mut u32).write_unaligned(42);
        }
        let ts_rc: i64;
        unsafe {
            asm!(
                "syscall",
                in("rax") 0x0100_001fu64,
                in("rdi") tmsg.as_mut_ptr(),
                in("rsi") 3u64,
                in("rdx") 40u64,
                in("r10") 256u64,
                in("r8") 0u64,
                in("r9") 0u64,
                lateout("rax") ts_rc,
                out("rcx") _,
                out("r11") _,
            );
        }
        assert_eq!(ts_rc, 0);
        assert_eq!(unsafe { (tmsg.as_ptr().add(20) as *const u32).read_unaligned() }, 3703);
        assert_eq!(unsafe { (tmsg.as_ptr().add(36) as *const u32).read_unaligned() }, 42);
    }
}
