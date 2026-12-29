//! Spec-accurate Darwin `kqueue` / `kevent` / `kevent64` backed by Linux `epoll`,
//! `timerfd`, `eventfd`, and cross-process Mach IPC notifications.

use crate::fast::HashMap;
use std::collections::VecDeque;
use std::ffi::{c_int, c_void};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

// Darwin kqueue filters
pub const EVFILT_READ: i16 = -1;
pub const EVFILT_WRITE: i16 = -2;
pub const EVFILT_TIMER: i16 = -7;
pub const EVFILT_MACHPORT: i16 = -8;
pub const EVFILT_USER: i16 = -10;
pub const EVFILT_PROC: i16 = -5;
/// `NOTE_EXIT`: the process exited. `NOTE_EXITSTATUS`: put its wait status in `data`.
const NOTE_EXIT: u32 = 0x8000_0000;
const NOTE_EXITSTATUS: u32 = 0x0400_0000;
const DARWIN_ENOTSUP: i32 = 45;

// Darwin kevent flags
pub const EV_ADD: u16 = 0x0001;
pub const EV_DELETE: u16 = 0x0002;
pub const EV_ENABLE: u16 = 0x0004;
pub const EV_DISABLE: u16 = 0x0008;
pub const EV_ONESHOT: u16 = 0x0010;
pub const EV_CLEAR: u16 = 0x0020;
pub const EV_RECEIPT: u16 = 0x0040;
pub const EV_DISPATCH: u16 = 0x0080;
pub const EV_ERROR: u16 = 0x4000;
pub const EV_EOF: u16 = 0x8000;

// Darwin EVFILT_TIMER fflags
pub const NOTE_SECONDS: u32 = 0x0000_0001;
pub const NOTE_USECONDS: u32 = 0x0000_0002;
pub const NOTE_NSECONDS: u32 = 0x0000_0004;
pub const NOTE_ABSOLUTE: u32 = 0x0000_0008;
pub const NOTE_MACH_CONTINUOUS_TIME: u32 = 0x0000_0080;
pub const NOTE_MACHTIME: u32 = 0x0000_0100;

// Darwin EVFILT_USER fflags
pub const NOTE_FFNOP: u32 = 0x0000_0000;
pub const NOTE_FFAND: u32 = 0x4000_0000;
pub const NOTE_FFOR: u32 = 0x8000_0000;
pub const NOTE_FFCOPY: u32 = 0xc000_0000;
pub const NOTE_FFCTRLMASK: u32 = 0xc000_0000;
pub const NOTE_FFLAGSMASK: u32 = 0x00ff_ffff;
pub const NOTE_TRIGGER: u32 = 0x0100_0000;

// Darwin kevent64 flags
pub const KEVENT_FLAG_IMMEDIATE: u32 = 0x0001;
pub const KEVENT_FLAG_ERROR_EVENTS: u32 = 0x0002;

// Mach message constants used by EVFILT_MACHPORT
const MACH_RCV_MSG: u32 = 0x0000_0002;
const MACH_RCV_TIMEOUT: u32 = 0x0000_0100;
const MACH_RCV_TIMED_OUT: i32 = 0x1000_4003;
const MACH_RCV_TOO_LARGE: i32 = 0x1000_4004;

// Linux epoll / timerfd / eventfd / ioctl constants
const EPOLL_CTL_ADD: c_int = 1;
const EPOLL_CTL_DEL: c_int = 2;
const EPOLL_CTL_MOD: c_int = 3;
const EPOLLIN: u32 = 0x001;
const EPOLLOUT: u32 = 0x004;
const EPOLLERR: u32 = 0x008;
const EPOLLHUP: u32 = 0x010;
const EPOLLRDHUP: u32 = 0x2000;
const EPOLLET: u32 = 1 << 31;
const EPOLL_CLOEXEC: c_int = 0o2000000;
const TFD_NONBLOCK_CLOEXEC: c_int = 0o2004000;
const EFD_NONBLOCK_CLOEXEC: c_int = 0o2004000;
const CLOCK_REALTIME: c_int = 0;
const CLOCK_MONOTONIC: c_int = 1;
const FIONREAD: u64 = 0x541B;

// Darwin errno codes returned in EV_ERROR data or errno
const DARWIN_ENOENT: i32 = 2;
const DARWIN_EBADF: i32 = 9;
const DARWIN_EINVAL: i32 = 22;
const LINUX_EPERM: i32 = 1;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct KEvent {
    pub ident: usize,
    pub filter: i16,
    pub flags: u16,
    pub fflags: u32,
    pub data: isize,
    pub udata: usize,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct KEvent64 {
    pub ident: u64,
    pub filter: i16,
    pub flags: u16,
    pub fflags: u32,
    pub data: i64,
    pub udata: u64,
    pub ext: [u64; 2],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Timespec {
    pub tv_sec: i64,
    pub tv_nsec: i64,
}

#[repr(C, packed)]
#[derive(Clone, Copy, Default)]
pub(crate) struct EpollEvent {
    pub(crate) events: u32,
    pub(crate) data: u64,
}

#[repr(C)]
struct Itimerspec {
    it_interval: Timespec,
    it_value: Timespec,
}

unsafe extern "C" {
    pub(crate) fn epoll_create1(flags: c_int) -> c_int;
    pub(crate) fn epoll_ctl(epfd: c_int, op: c_int, fd: c_int, event: *mut EpollEvent) -> c_int;
    pub(crate) fn epoll_wait(epfd: c_int, events: *mut EpollEvent, maxevents: c_int, timeout: c_int) -> c_int;
    fn timerfd_create(clockid: c_int, flags: c_int) -> c_int;
    fn timerfd_settime(fd: c_int, flags: c_int, new_val: *const Itimerspec, old_val: *mut Itimerspec) -> c_int;
    fn eventfd(initval: u32, flags: c_int) -> c_int;
    fn clock_gettime(clk_id: c_int, tp: *mut c_void) -> c_int;
    fn read(fd: c_int, buf: *mut c_void, count: usize) -> isize;
    fn write(fd: c_int, buf: *const c_void, count: usize) -> isize;
    fn close(fd: c_int) -> c_int;
    fn ioctl(fd: c_int, req: u64, ...) -> c_int;
}

#[derive(Clone, Copy)]
struct WatchEntry {
    udata: u64,
    flags: u16,
    disabled: bool,
}

struct FdWatch {
    token: u64,
    read: Option<WatchEntry>,
    write: Option<WatchEntry>,
    in_epoll: bool,
}

struct TimerWatch {
    token: u64,
    tfd: c_int,
    udata: u64,
    flags: u16,
    fflags: u32,
    data: i64,
    disabled: bool,
}

struct UserWatch {
    token: u64,
    efd: c_int,
    udata: u64,
    flags: u16,
    fflags: u32,
    disabled: bool,
    triggered: bool,
}

/// `EVFILT_PROC` on a pid: a Linux pidfd, readable once the process has exited.
struct ProcWatch {
    token: u64,
    pidfd: c_int,
    udata: u64,
    fflags: u32,
    disabled: bool,
}

struct MachPortWatch {
    token: u64,
    evfd: c_int,
    udata: u64,
    flags: u16,
    fflags: u32,
    ext: [u64; 2],
    disabled: bool,
    in_epoll: bool,
}

#[derive(Clone, Copy)]
enum EpollTarget {
    Proc(u64),
    Fd(c_int),
    MachPort(u64),
    Timer(u64),
    User(u64),
}

struct Kq {
    ep: c_int,
    next_token: u64,
    tokens: HashMap<u64, EpollTarget>,
    fds: HashMap<c_int, FdWatch>,
    timers: HashMap<u64, TimerWatch>,
    users: HashMap<u64, UserWatch>,
    machports: HashMap<u64, MachPortWatch>,
    procs: HashMap<u64, ProcWatch>,
    pending: VecDeque<KEvent64>,
}

impl Kq {
    fn new(ep: c_int) -> Self {
        Self {
            ep,
            next_token: 1,
            tokens: HashMap::default(),
            fds: HashMap::default(),
            timers: HashMap::default(),
            users: HashMap::default(),
            machports: HashMap::default(),
            procs: HashMap::default(),
            pending: VecDeque::new(),
        }
    }

    fn alloc_token(&mut self, target: EpollTarget) -> u64 {
        let tok = self.next_token;
        self.next_token = self.next_token.wrapping_add(1).max(1);
        self.tokens.insert(tok, target);
        tok
    }

    fn close_owned_fds(&mut self) {
        for (_, tw) in self.timers.drain() {
            if tw.tfd >= 0 {
                unsafe { close(tw.tfd); }
            }
        }
        for (_, uw) in self.users.drain() {
            if uw.efd >= 0 {
                unsafe { close(uw.efd); }
            }
        }
        for (_, pw) in self.procs.drain() {
            unsafe { close(pw.pidfd); }
        }
        self.fds.clear();
        self.machports.clear();
        self.tokens.clear();
        self.pending.clear();
    }
}

static KQ_STATE: OnceLock<Mutex<HashMap<c_int, Kq>>> = OnceLock::new();

fn kqs() -> &'static Mutex<HashMap<c_int, Kq>> {
    KQ_STATE.get_or_init(|| Mutex::new(HashMap::default()))
}

#[inline]
fn raw_errno() -> i32 {
    unsafe { *crate::darwin_error() }
}

#[inline]
fn set_darwin_errno(err: i32) {
    unsafe { *crate::darwin_error() = err; }
}

fn clock_now_ns(clk_id: c_int) -> u64 {
    let mut ts = Timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { clock_gettime(clk_id, &mut ts as *mut Timespec as *mut c_void) };
    (ts.tv_sec.max(0) as u64)
        .saturating_mul(1_000_000_000)
        .saturating_add(ts.tv_nsec.max(0) as u64)
}

fn sync_fd_epoll(kq: &mut Kq, fd: c_int) -> i32 {
    let Some(fw) = kq.fds.get_mut(&fd) else {
        return 0;
    };
    let r_on = fw.read.is_some_and(|w| !w.disabled);
    let w_on = fw.write.is_some_and(|w| !w.disabled);

    if !r_on && !w_on {
        if fw.in_epoll {
            unsafe { epoll_ctl(kq.ep, EPOLL_CTL_DEL, fd, std::ptr::null_mut()) };
            fw.in_epoll = false;
        }
        if fw.read.is_none() && fw.write.is_none() {
            let tok = fw.token;
            kq.fds.remove(&fd);
            kq.tokens.remove(&tok);
        }
        return 0;
    }

    let mut mask = 0u32;
    if r_on {
        mask |= EPOLLIN | EPOLLRDHUP;
    }
    if w_on {
        mask |= EPOLLOUT;
    }
    // Only enable edge-triggered epoll when EVERY active filter on this fd wants EV_CLEAR.
    let all_clear = (!r_on || fw.read.is_some_and(|w| (w.flags & EV_CLEAR) != 0))
        && (!w_on || fw.write.is_some_and(|w| (w.flags & EV_CLEAR) != 0));
    if all_clear {
        mask |= EPOLLET;
    }

    let mut ev = EpollEvent { events: mask, data: fw.token };
    let rc = if fw.in_epoll {
        let r = unsafe { epoll_ctl(kq.ep, EPOLL_CTL_MOD, fd, &mut ev) };
        if r == 0 {
            0
        } else {
            unsafe { epoll_ctl(kq.ep, EPOLL_CTL_ADD, fd, &mut ev) }
        }
    } else {
        let r = unsafe { epoll_ctl(kq.ep, EPOLL_CTL_ADD, fd, &mut ev) };
        if r == 0 {
            fw.in_epoll = true;
            0
        } else if unsafe { epoll_ctl(kq.ep, EPOLL_CTL_MOD, fd, &mut ev) } == 0 {
            fw.in_epoll = true;
            0
        } else {
            -1
        }
    };

    if rc < 0 {
        let le = raw_errno();
        if le == LINUX_EPERM {
            // Regular files cannot be added to Linux epoll; accept gracefully.
            return 0;
        }
        return crate::sysctl::linux_to_darwin_errno(le);
    }
    0
}

fn arm_timerfd(tfd: c_int, flags: u16, fflags: u32, data: i64, disabled: bool) {
    let mut spec = Itimerspec {
        it_interval: Timespec { tv_sec: 0, tv_nsec: 0 },
        it_value: Timespec { tv_sec: 0, tv_nsec: 0 },
    };
    if !disabled {
        let raw = data.max(0) as u64;
        let val_ns = if (fflags & (NOTE_MACHTIME | NOTE_NSECONDS)) != 0 {
            raw
        } else if (fflags & NOTE_USECONDS) != 0 {
            raw.saturating_mul(1_000)
        } else if (fflags & NOTE_SECONDS) != 0 {
            raw.saturating_mul(1_000_000_000)
        } else {
            raw.saturating_mul(1_000_000)
        };

        let is_abs = (fflags & NOTE_ABSOLUTE) != 0;
        let rel_ns = if is_abs {
            let clk = if (fflags & (NOTE_MACHTIME | NOTE_MACH_CONTINUOUS_TIME)) != 0 {
                CLOCK_MONOTONIC
            } else {
                CLOCK_REALTIME
            };
            val_ns.saturating_sub(clock_now_ns(clk))
        } else {
            val_ns
        };

        // timerfd_settime disarms on {0, 0}; past or 0ns deadlines must fire immediately (1ns).
        let fire_ns = rel_ns.max(1);
        spec.it_value = Timespec {
            tv_sec: (fire_ns / 1_000_000_000) as i64,
            tv_nsec: (fire_ns % 1_000_000_000) as i64,
        };
        if !is_abs && (flags & EV_ONESHOT) == 0 && val_ns > 0 {
            spec.it_interval = spec.it_value;
        }
    }
    unsafe { timerfd_settime(tfd, 0, &spec, std::ptr::null_mut()) };
}

fn sync_machport_epoll(kq: &mut Kq, ident: u64) -> i32 {
    let Some(mw) = kq.machports.get_mut(&ident) else {
        return 0;
    };
    if mw.evfd < 0 {
        return 0;
    }
    // Darwin EVFILT_MACHPORT is level-triggered while any message remains queued;
    // never set EPOLLET here so back-to-back Mojo Mach messages never stall.
    let mask = if mw.disabled { 0 } else { EPOLLIN };
    let mut ev = EpollEvent { events: mask, data: mw.token };
    let rc = if mw.in_epoll {
        let r = unsafe { epoll_ctl(kq.ep, EPOLL_CTL_MOD, mw.evfd, &mut ev) };
        if r == 0 {
            0
        } else {
            unsafe { epoll_ctl(kq.ep, EPOLL_CTL_ADD, mw.evfd, &mut ev) }
        }
    } else {
        let r = unsafe { epoll_ctl(kq.ep, EPOLL_CTL_ADD, mw.evfd, &mut ev) };
        if r == 0 {
            mw.in_epoll = true;
            0
        } else if unsafe { epoll_ctl(kq.ep, EPOLL_CTL_MOD, mw.evfd, &mut ev) } == 0 {
            mw.in_epoll = true;
            0
        } else {
            -1
        }
    };
    if rc < 0 {
        return crate::sysctl::linux_to_darwin_errno(raw_errno());
    }
    0
}

fn sync_user_epoll(kq: &mut Kq, ident: u64) {
    let Some(uw) = kq.users.get(&ident) else {
        return;
    };
    if uw.efd < 0 {
        return;
    }
    let mask = if uw.disabled { 0 } else { EPOLLIN };
    let mut ev = EpollEvent { events: mask, data: uw.token };
    if unsafe { epoll_ctl(kq.ep, EPOLL_CTL_MOD, uw.efd, &mut ev) } < 0 {
        unsafe { epoll_ctl(kq.ep, EPOLL_CTL_ADD, uw.efd, &mut ev) };
    }
}

fn remove_proc_watch(kq: &mut Kq, pid: u64) -> bool {
    let Some(pw) = kq.procs.remove(&pid) else { return false };
    kq.tokens.remove(&pw.token);
    unsafe {
        epoll_ctl(kq.ep, EPOLL_CTL_DEL, pw.pidfd, std::ptr::null_mut());
        close(pw.pidfd);
    }
    true
}

fn sync_proc_epoll(kq: &mut Kq, pid: u64) {
    let Some(pw) = kq.procs.get(&pid) else { return };
    let mut ev = EpollEvent { events: if pw.disabled { 0 } else { EPOLLIN }, data: pw.token };
    unsafe { epoll_ctl(kq.ep, EPOLL_CTL_MOD, pw.pidfd, &mut ev) };
}

/// `EVFILT_PROC`: exit notification (`NOTE_EXIT`, optionally `NOTE_EXITSTATUS`) through a
/// pidfd. Linux offers no fork/exec notifications per process, so registrations that do not
/// ask for `NOTE_EXIT` are refused with `ENOTSUP`.
fn apply_proc_change(kq: &mut Kq, ch: &KEvent64) -> i32 {
    let pid = ch.ident;
    let flags = ch.flags;
    if (flags & EV_DELETE) != 0 {
        return if remove_proc_watch(kq, pid) { 0 } else { DARWIN_ENOENT };
    }
    if (flags & EV_ADD) != 0 {
        if ch.fflags & NOTE_EXIT == 0 {
            return DARWIN_ENOTSUP;
        }
        let disabled = (flags & EV_DISABLE) != 0 && (flags & EV_ENABLE) == 0;
        if let Some(pw) = kq.procs.get_mut(&pid) {
            pw.udata = ch.udata;
            pw.fflags = ch.fflags;
            pw.disabled = disabled;
            sync_proc_epoll(kq, pid);
            return 0;
        }
        const SYS_PIDFD_OPEN: i64 = 434;
        extern "C" {
            fn syscall(n: i64, ...) -> i64;
        }
        let pidfd = unsafe { syscall(SYS_PIDFD_OPEN, pid as i64, 0i64) } as c_int;
        if pidfd < 0 {
            return crate::sysctl::linux_to_darwin_errno(raw_errno());
        }
        let token = kq.alloc_token(EpollTarget::Proc(pid));
        let mut ev = EpollEvent { events: if disabled { 0 } else { EPOLLIN }, data: token };
        if unsafe { epoll_ctl(kq.ep, EPOLL_CTL_ADD, pidfd, &mut ev) } < 0 {
            let err = crate::sysctl::linux_to_darwin_errno(raw_errno());
            kq.tokens.remove(&token);
            unsafe { close(pidfd) };
            return err;
        }
        kq.procs.insert(pid, ProcWatch { token, pidfd, udata: ch.udata, fflags: ch.fflags, disabled });
        return 0;
    }
    let Some(pw) = kq.procs.get_mut(&pid) else { return DARWIN_ENOENT };
    if (flags & EV_ENABLE) != 0 {
        pw.disabled = false;
    }
    if (flags & EV_DISABLE) != 0 {
        pw.disabled = true;
    }
    sync_proc_epoll(kq, pid);
    0
}

/// The Darwin wait status of an exited process behind `pidfd`, without reaping it (the
/// program's own `waitpid` still gets it). `0` when it is not our child.
fn exit_status_of(pidfd: c_int) -> i64 {
    const P_PIDFD: c_int = 3;
    const WEXITED: c_int = 4;
    const WNOHANG: c_int = 1;
    const WNOWAIT: c_int = 0x0100_0000;
    extern "C" {
        fn waitid(idtype: c_int, id: u32, info: *mut u8, options: c_int) -> c_int;
    }
    let mut info = [0u8; 128];
    if unsafe { waitid(P_PIDFD, pidfd as u32, info.as_mut_ptr(), WEXITED | WNOHANG | WNOWAIT) } != 0 {
        return 0;
    }
    let field = |off: usize| i32::from_ne_bytes(info[off..off + 4].try_into().unwrap());
    let (code, status) = (field(8), field(24));
    match code {
        1 => ((status & 0xff) << 8) as i64,                                          // CLD_EXITED
        2 => crate::dir_sig::linux_to_darwin_sig(status) as i64,                     // CLD_KILLED
        3 => (crate::dir_sig::linux_to_darwin_sig(status) | 0x80) as i64,            // CLD_DUMPED
        _ => 0,
    }
}

fn apply_change(kq: &mut Kq, ch: &KEvent64) -> i32 {
    let ident = ch.ident;
    let filter = ch.filter;
    let flags = ch.flags;

    if (flags & (EV_DELETE | EV_DISABLE)) != 0 {
        kq.pending.retain(|ev| !(ev.ident == ident && ev.filter == filter));
    }

    match filter {
        EVFILT_READ | EVFILT_WRITE => {
            let fd = ident as c_int;
            if fd < 0 {
                return DARWIN_EBADF;
            }
            if (flags & EV_DELETE) != 0 {
                let removed = if let Some(fw) = kq.fds.get_mut(&fd) {
                    let slot = if filter == EVFILT_READ { &mut fw.read } else { &mut fw.write };
                    slot.take().is_some()
                } else {
                    false
                };
                if !removed {
                    return DARWIN_ENOENT;
                }
                return sync_fd_epoll(kq, fd);
            }

            if (flags & EV_ADD) != 0 {
                let disabled = (flags & EV_DISABLE) != 0 && (flags & EV_ENABLE) == 0;
                let stored_flags = flags & (EV_ONESHOT | EV_CLEAR | EV_DISPATCH);
                let entry = WatchEntry { udata: ch.udata, flags: stored_flags, disabled };
                if !kq.fds.contains_key(&fd) {
                    let token = kq.alloc_token(EpollTarget::Fd(fd));
                    kq.fds.insert(
                        fd,
                        FdWatch { token, read: None, write: None, in_epoll: false },
                    );
                }
                let fw = kq.fds.get_mut(&fd).unwrap();
                if filter == EVFILT_READ {
                    fw.read = Some(entry);
                } else {
                    fw.write = Some(entry);
                }
                return sync_fd_epoll(kq, fd);
            }

            let Some(fw) = kq.fds.get_mut(&fd) else {
                return DARWIN_ENOENT;
            };
            let slot = if filter == EVFILT_READ { &mut fw.read } else { &mut fw.write };
            let Some(entry) = slot.as_mut() else {
                return DARWIN_ENOENT;
            };
            if (flags & EV_ENABLE) != 0 {
                entry.disabled = false;
            }
            if (flags & EV_DISABLE) != 0 {
                entry.disabled = true;
            }
            if (flags & EV_CLEAR) != 0 {
                entry.flags |= EV_CLEAR;
            }
            if (flags & EV_ONESHOT) != 0 {
                entry.flags |= EV_ONESHOT;
            }
            if (flags & EV_DISPATCH) != 0 {
                entry.flags |= EV_DISPATCH;
            }
            entry.udata = ch.udata;
            sync_fd_epoll(kq, fd)
        }

        EVFILT_TIMER => {
            if (flags & EV_DELETE) != 0 {
                let Some(tw) = kq.timers.remove(&ident) else {
                    return DARWIN_ENOENT;
                };
                kq.tokens.remove(&tw.token);
                if tw.tfd >= 0 {
                    unsafe {
                        epoll_ctl(kq.ep, EPOLL_CTL_DEL, tw.tfd, std::ptr::null_mut());
                        close(tw.tfd);
                    }
                }
                return 0;
            }

            if (flags & EV_ADD) != 0 {
                let disabled = (flags & EV_DISABLE) != 0 && (flags & EV_ENABLE) == 0;
                let stored_flags = flags & (EV_ONESHOT | EV_CLEAR | EV_DISPATCH);
                if let Some(tw) = kq.timers.get_mut(&ident) {
                    tw.udata = ch.udata;
                    tw.flags = stored_flags;
                    tw.fflags = ch.fflags;
                    tw.data = ch.data;
                    tw.disabled = disabled;
                    arm_timerfd(tw.tfd, tw.flags, tw.fflags, tw.data, tw.disabled);
                    let mut ev = EpollEvent {
                        events: if tw.disabled { 0 } else { EPOLLIN },
                        data: tw.token,
                    };
                    if unsafe { epoll_ctl(kq.ep, EPOLL_CTL_MOD, tw.tfd, &mut ev) } < 0 {
                        unsafe { epoll_ctl(kq.ep, EPOLL_CTL_ADD, tw.tfd, &mut ev) };
                    }
                    return 0;
                }
                let tfd = unsafe { timerfd_create(CLOCK_MONOTONIC, TFD_NONBLOCK_CLOEXEC) };
                if tfd < 0 {
                    return crate::sysctl::linux_to_darwin_errno(raw_errno());
                }
                let token = kq.alloc_token(EpollTarget::Timer(ident));
                arm_timerfd(tfd, stored_flags, ch.fflags, ch.data, disabled);
                let mut ev = EpollEvent {
                    events: if disabled { 0 } else { EPOLLIN },
                    data: token,
                };
                if unsafe { epoll_ctl(kq.ep, EPOLL_CTL_ADD, tfd, &mut ev) } < 0 {
                    let err = crate::sysctl::linux_to_darwin_errno(raw_errno());
                    unsafe { close(tfd); }
                    kq.tokens.remove(&token);
                    return err;
                }
                kq.timers.insert(
                    ident,
                    TimerWatch {
                        token,
                        tfd,
                        udata: ch.udata,
                        flags: stored_flags,
                        fflags: ch.fflags,
                        data: ch.data,
                        disabled,
                    },
                );
                return 0;
            }

            let Some(tw) = kq.timers.get_mut(&ident) else {
                return DARWIN_ENOENT;
            };
            if (flags & EV_ENABLE) != 0 {
                tw.disabled = false;
                arm_timerfd(tw.tfd, tw.flags, tw.fflags, tw.data, false);
            }
            if (flags & EV_DISABLE) != 0 {
                tw.disabled = true;
                arm_timerfd(tw.tfd, tw.flags, tw.fflags, tw.data, true);
            }
            tw.udata = ch.udata;
            let mut ev = EpollEvent {
                events: if tw.disabled { 0 } else { EPOLLIN },
                data: tw.token,
            };
            unsafe { epoll_ctl(kq.ep, EPOLL_CTL_MOD, tw.tfd, &mut ev) };
            0
        }

        EVFILT_USER => {
            if (flags & EV_DELETE) != 0 {
                let Some(uw) = kq.users.remove(&ident) else {
                    return DARWIN_ENOENT;
                };
                kq.tokens.remove(&uw.token);
                if uw.efd >= 0 {
                    unsafe {
                        epoll_ctl(kq.ep, EPOLL_CTL_DEL, uw.efd, std::ptr::null_mut());
                        close(uw.efd);
                    }
                }
                return 0;
            }

            if (flags & EV_ADD) != 0 && !kq.users.contains_key(&ident) {
                let efd = unsafe { eventfd(0, EFD_NONBLOCK_CLOEXEC) };
                if efd < 0 {
                    return crate::sysctl::linux_to_darwin_errno(raw_errno());
                }
                let token = kq.alloc_token(EpollTarget::User(ident));
                let disabled = (flags & EV_DISABLE) != 0 && (flags & EV_ENABLE) == 0;
                let mut ev = EpollEvent {
                    events: if disabled { 0 } else { EPOLLIN },
                    data: token,
                };
                if unsafe { epoll_ctl(kq.ep, EPOLL_CTL_ADD, efd, &mut ev) } < 0 {
                    let err = crate::sysctl::linux_to_darwin_errno(raw_errno());
                    unsafe { close(efd); }
                    kq.tokens.remove(&token);
                    return err;
                }
                kq.users.insert(
                    ident,
                    UserWatch {
                        token,
                        efd,
                        udata: ch.udata,
                        flags: flags & (EV_ONESHOT | EV_CLEAR | EV_DISPATCH),
                        fflags: 0,
                        disabled,
                        triggered: false,
                    },
                );
            }

            let Some(uw) = kq.users.get_mut(&ident) else {
                return DARWIN_ENOENT;
            };
            if (flags & EV_ADD) != 0 {
                uw.flags = flags & (EV_ONESHOT | EV_CLEAR | EV_DISPATCH);
                if (flags & EV_DISABLE) != 0 && (flags & EV_ENABLE) == 0 {
                    uw.disabled = true;
                } else {
                    uw.disabled = false;
                }
                uw.udata = ch.udata;
            } else {
                if (flags & EV_ENABLE) != 0 {
                    uw.disabled = false;
                }
                if (flags & EV_DISABLE) != 0 {
                    uw.disabled = true;
                }
                if (flags & EV_CLEAR) != 0 {
                    uw.flags |= EV_CLEAR;
                }
                if (flags & EV_ONESHOT) != 0 {
                    uw.flags |= EV_ONESHOT;
                }
                if (flags & EV_DISPATCH) != 0 {
                    uw.flags |= EV_DISPATCH;
                }
                if ch.udata != 0 {
                    uw.udata = ch.udata;
                }
            }

            let ctrl = ch.fflags & NOTE_FFCTRLMASK;
            let in_ff = ch.fflags & NOTE_FFLAGSMASK;
            match ctrl {
                NOTE_FFAND => uw.fflags &= in_ff,
                NOTE_FFOR => uw.fflags |= in_ff,
                NOTE_FFCOPY => uw.fflags = in_ff,
                NOTE_FFNOP | _ => {}
            }

            if (ch.fflags & NOTE_TRIGGER) != 0 {
                uw.triggered = true;
                let one: u64 = 1;
                unsafe { write(uw.efd, &one as *const u64 as *const c_void, 8) };
            }
            sync_user_epoll(kq, ident);
            0
        }

        EVFILT_MACHPORT => {
            if (flags & EV_DELETE) != 0 {
                let Some(mw) = kq.machports.remove(&ident) else {
                    return DARWIN_ENOENT;
                };
                kq.tokens.remove(&mw.token);
                if mw.in_epoll && mw.evfd >= 0 {
                    unsafe { epoll_ctl(kq.ep, EPOLL_CTL_DEL, mw.evfd, std::ptr::null_mut()) };
                }
                return 0;
            }

            if (flags & EV_ADD) != 0 {
                let disabled = (flags & EV_DISABLE) != 0 && (flags & EV_ENABLE) == 0;
                let stored_flags = flags & (EV_ONESHOT | EV_CLEAR | EV_DISPATCH);
                let evfd = crate::mach_ipc::mach_port_evfd(ident as u32).unwrap_or(-1);
                if let Some(mw) = kq.machports.get_mut(&ident) {
                    if mw.in_epoll && mw.evfd >= 0 && mw.evfd != evfd {
                        unsafe { epoll_ctl(kq.ep, EPOLL_CTL_DEL, mw.evfd, std::ptr::null_mut()) };
                        mw.in_epoll = false;
                    }
                    mw.evfd = evfd;
                    mw.udata = ch.udata;
                    mw.flags = stored_flags;
                    mw.fflags = ch.fflags;
                    mw.ext = ch.ext;
                    mw.disabled = disabled;
                    return sync_machport_epoll(kq, ident);
                }
                let token = kq.alloc_token(EpollTarget::MachPort(ident));
                kq.machports.insert(
                    ident,
                    MachPortWatch {
                        token,
                        evfd,
                        udata: ch.udata,
                        flags: stored_flags,
                        fflags: ch.fflags,
                        ext: ch.ext,
                        disabled,
                        in_epoll: false,
                    },
                );
                return sync_machport_epoll(kq, ident);
            }

            let Some(mw) = kq.machports.get_mut(&ident) else {
                return DARWIN_ENOENT;
            };
            if (flags & EV_ENABLE) != 0 {
                mw.disabled = false;
            }
            if (flags & EV_DISABLE) != 0 {
                mw.disabled = true;
            }
            if (flags & EV_ONESHOT) != 0 {
                mw.flags |= EV_ONESHOT;
            }
            if (flags & EV_DISPATCH) != 0 {
                mw.flags |= EV_DISPATCH;
            }
            mw.udata = ch.udata;
            if ch.fflags != 0 {
                mw.fflags = ch.fflags;
            }
            if ch.ext[0] != 0 || ch.ext[1] != 0 {
                mw.ext = ch.ext;
            }
            sync_machport_epoll(kq, ident)
        }

        EVFILT_PROC => apply_proc_change(kq, ch),

        // Unsupported/benign Darwin filters (e.g. EVFILT_SIGNAL / EVFILT_VNODE):
        // acknowledge cleanly so callers don't abort on registration.
        _ => 0,
    }
}

/// Clean up any `kqueue` state when `fd` is closed (either a kqueue fd itself or a watched fd).
pub fn on_fd_closed(fd: c_int) {
    if fd < 0 {
        return;
    }
    let Ok(mut map) = kqs().lock() else {
        return;
    };
    if let Some(mut kq) = map.remove(&fd) {
        kq.close_owned_fds();
    }
    for kq in map.values_mut() {
        if let Some(fw) = kq.fds.remove(&fd) {
            kq.tokens.remove(&fw.token);
            kq.pending
                .retain(|ev| !(ev.ident == fd as u64 && (ev.filter == EVFILT_READ || ev.filter == EVFILT_WRITE)));
        }
    }
}

pub extern "C" fn darwin_kqueue() -> c_int {
    let ep = unsafe { epoll_create1(EPOLL_CLOEXEC) };
    if ep < 0 {
        set_darwin_errno(crate::sysctl::linux_to_darwin_errno(raw_errno()));
        return -1;
    }
    if let Ok(mut map) = kqs().lock() {
        if let Some(mut stale) = map.insert(ep, Kq::new(ep)) {
            stale.close_owned_fds();
        }
    }
    ep
}

fn kevent_impl(
    kqfd: c_int,
    changes: &[KEvent64],
    nevents: c_int,
    kflags: u32,
    timeout: *const Timespec,
) -> Result<Vec<KEvent64>, i32> {
    let mut out = Vec::with_capacity(nevents.max(0) as usize);
    let max_out = nevents.max(0) as usize;

    {
        let mut map = kqs().lock().unwrap_or_else(|e| e.into_inner());
        let Some(kq) = map.get_mut(&kqfd) else {
            return Err(DARWIN_EBADF);
        };

        let mut had_receipt = false;
        for ch in changes {
            let err = apply_change(kq, ch);
            let want_receipt = (ch.flags & EV_RECEIPT) != 0
                || (kflags & KEVENT_FLAG_ERROR_EVENTS) != 0
                || err != 0;
            if want_receipt {
                if out.len() < max_out {
                    out.push(KEvent64 {
                        ident: ch.ident,
                        filter: ch.filter,
                        flags: ch.flags | EV_ERROR,
                        fflags: 0,
                        data: err as i64,
                        udata: ch.udata,
                        ext: [0, 0],
                    });
                    had_receipt = true;
                } else if err != 0 && max_out == 0 {
                    return Err(err);
                }
            }
        }

        if had_receipt || max_out == 0 {
            return Ok(out);
        }

        // Drain any overflow events queued from a prior epoll_wait batch first.
        while out.len() < max_out {
            let Some(ev) = kq.pending.pop_front() else {
                break;
            };
            out.push(ev);
        }
        if !out.is_empty() {
            return Ok(out);
        }
    }

    let deadline = if (kflags & KEVENT_FLAG_IMMEDIATE) != 0 {
        Some(Instant::now())
    } else if timeout.is_null() {
        None
    } else {
        let ts = unsafe { *timeout };
        if ts.tv_sec < 0 || ts.tv_nsec < 0 {
            return Err(DARWIN_EINVAL);
        }
        let dur = Duration::new(ts.tv_sec as u64, ts.tv_nsec.clamp(0, 999_999_999) as u32);
        Some(Instant::now() + dur)
    };

    let mut ep_events = vec![EpollEvent::default(); max_out.max(1)];
    loop {
        let wait_ms: c_int = match deadline {
            None => -1,
            Some(dl) => {
                let now = Instant::now();
                if now >= dl {
                    0
                } else {
                    (dl - now).as_millis().min(i32::MAX as u128).max(1) as c_int
                }
            }
        };

        let n = unsafe { epoll_wait(kqfd, ep_events.as_mut_ptr(), ep_events.len() as c_int, wait_ms) };
        if n < 0 {
            let err = crate::sysctl::linux_to_darwin_errno(raw_errno());
            if !out.is_empty() {
                return Ok(out);
            }
            return Err(err);
        }
        if n == 0 {
            break;
        }

        let mut map = kqs().lock().unwrap_or_else(|e| e.into_inner());
        let mut emit = |map: &mut HashMap<c_int, Kq>, ev: KEvent64| {
            if out.len() < max_out {
                out.push(ev);
            } else if let Some(kq) = map.get_mut(&kqfd) {
                kq.pending.push_back(ev);
            }
        };

        for ep_ev in ep_events.iter().take(n as usize) {
            let tok = ep_ev.data;
            let ev_bits = ep_ev.events;
            let Some(target) = map.get(&kqfd).and_then(|kq| kq.tokens.get(&tok).copied()) else {
                continue;
            };

            match target {
                EpollTarget::Fd(fd) => {
                    let want_read = (ev_bits & (EPOLLIN | EPOLLERR | EPOLLHUP | EPOLLRDHUP)) != 0;
                    let want_write = (ev_bits & (EPOLLOUT | EPOLLERR | EPOLLHUP)) != 0;

                    if want_read {
                        let hit = map.get_mut(&kqfd).and_then(|kq| {
                            let fw = kq.fds.get_mut(&fd)?;
                            let w = fw.read?;
                            if w.disabled {
                                return None;
                            }
                            let mut changed = false;
                            if (w.flags & EV_ONESHOT) != 0 {
                                fw.read = None;
                                changed = true;
                            } else if (w.flags & EV_DISPATCH) != 0 {
                                if let Some(r) = fw.read.as_mut() {
                                    r.disabled = true;
                                }
                                changed = true;
                            }
                            if changed {
                                sync_fd_epoll(kq, fd);
                            }
                            Some(w.udata)
                        });
                        if let Some(udata) = hit {
                            let mut fl = 0u16;
                            if (ev_bits & EPOLLERR) != 0 {
                                fl |= EV_ERROR;
                            }
                            if (ev_bits & (EPOLLHUP | EPOLLRDHUP)) != 0 {
                                fl |= EV_EOF;
                            }
                            let mut avail: c_int = 0;
                            let data = if unsafe { ioctl(fd, FIONREAD, &mut avail as *mut c_int) } == 0
                                && avail > 0
                            {
                                avail as i64
                            } else if (fl & EV_EOF) != 0 {
                                0
                            } else {
                                1
                            };
                            emit(
                                &mut map,
                                KEvent64 {
                                    ident: fd as u64,
                                    filter: EVFILT_READ,
                                    flags: fl,
                                    fflags: 0,
                                    data,
                                    udata,
                                    ext: [0, 0],
                                },
                            );
                        }
                    }

                    if want_write {
                        let hit = map.get_mut(&kqfd).and_then(|kq| {
                            let fw = kq.fds.get_mut(&fd)?;
                            let w = fw.write?;
                            if w.disabled {
                                return None;
                            }
                            let mut changed = false;
                            if (w.flags & EV_ONESHOT) != 0 {
                                fw.write = None;
                                changed = true;
                            } else if (w.flags & EV_DISPATCH) != 0 {
                                if let Some(wr) = fw.write.as_mut() {
                                    wr.disabled = true;
                                }
                                changed = true;
                            }
                            if changed {
                                sync_fd_epoll(kq, fd);
                            }
                            Some(w.udata)
                        });
                        if let Some(udata) = hit {
                            let mut fl = 0u16;
                            if (ev_bits & EPOLLERR) != 0 {
                                fl |= EV_ERROR;
                            }
                            if (ev_bits & EPOLLHUP) != 0 {
                                fl |= EV_EOF;
                            }
                            emit(
                                &mut map,
                                KEvent64 {
                                    ident: fd as u64,
                                    filter: EVFILT_WRITE,
                                    flags: fl,
                                    fflags: 0,
                                    data: 65536,
                                    udata,
                                    ext: [0, 0],
                                },
                            );
                        }
                    }
                }

                EpollTarget::Timer(ident) => {
                    let info = map.get(&kqfd).and_then(|kq| {
                        let tw = kq.timers.get(&ident)?;
                        if tw.disabled {
                            return None;
                        }
                        Some((tw.tfd, tw.udata, tw.flags))
                    });
                    let Some((tfd, udata, tflags)) = info else {
                        continue;
                    };
                    let mut exp: u64 = 0;
                    let r = unsafe { read(tfd, &mut exp as *mut u64 as *mut c_void, 8) };
                    if r != 8 || exp == 0 {
                        continue;
                    }
                    if let Some(kq) = map.get_mut(&kqfd) {
                        if (tflags & EV_ONESHOT) != 0 {
                            if let Some(tw) = kq.timers.remove(&ident) {
                                kq.tokens.remove(&tw.token);
                                unsafe {
                                    epoll_ctl(kq.ep, EPOLL_CTL_DEL, tw.tfd, std::ptr::null_mut());
                                    close(tw.tfd);
                                }
                            }
                        } else if (tflags & EV_DISPATCH) != 0 {
                            if let Some(tw) = kq.timers.get_mut(&ident) {
                                tw.disabled = true;
                                arm_timerfd(tw.tfd, tw.flags, tw.fflags, tw.data, true);
                                let mut ev = EpollEvent { events: 0, data: tw.token };
                                unsafe { epoll_ctl(kq.ep, EPOLL_CTL_MOD, tw.tfd, &mut ev) };
                            }
                        }
                    }
                    emit(
                        &mut map,
                        KEvent64 {
                            ident,
                            filter: EVFILT_TIMER,
                            flags: 0,
                            fflags: 0,
                            data: exp as i64,
                            udata,
                            ext: [0, 0],
                        },
                    );
                }

                EpollTarget::Proc(pid) => {
                    // XNU delivers NOTE_EXIT with EV_EOF | EV_ONESHOT and drops the knote.
                    let Some(kq) = map.get_mut(&kqfd) else { continue };
                    let Some(pw) = kq.procs.get(&pid) else { continue };
                    if pw.disabled {
                        continue;
                    }
                    let (udata, want) = (pw.udata, pw.fflags);
                    let data = if want & NOTE_EXITSTATUS != 0 { exit_status_of(pw.pidfd) } else { 0 };
                    remove_proc_watch(kq, pid);
                    emit(
                        &mut map,
                        KEvent64 {
                            ident: pid,
                            filter: EVFILT_PROC,
                            flags: EV_EOF | EV_ONESHOT,
                            fflags: NOTE_EXIT | (want & NOTE_EXITSTATUS),
                            data,
                            udata,
                            ext: [0, 0],
                        },
                    );
                }

                EpollTarget::User(ident) => {
                    let info = map.get_mut(&kqfd).and_then(|kq| {
                        let uw = kq.users.get_mut(&ident)?;
                        if uw.disabled {
                            return None;
                        }
                        let mut cnt: u64 = 0;
                        let r = unsafe { read(uw.efd, &mut cnt as *mut u64 as *mut c_void, 8) };
                        if r != 8 && !uw.triggered {
                            return None;
                        }
                        uw.triggered = false;
                        let out_fflags = uw.fflags & NOTE_FFLAGSMASK;
                        let udata = uw.udata;
                        let uflags = uw.flags;
                        if (uflags & EV_CLEAR) != 0 {
                            uw.fflags = 0;
                        }
                        Some((udata, out_fflags, uflags))
                    });
                    let Some((udata, out_fflags, uflags)) = info else {
                        continue;
                    };
                    if let Some(kq) = map.get_mut(&kqfd) {
                        if (uflags & EV_ONESHOT) != 0 {
                            if let Some(uw) = kq.users.remove(&ident) {
                                kq.tokens.remove(&uw.token);
                                unsafe {
                                    epoll_ctl(kq.ep, EPOLL_CTL_DEL, uw.efd, std::ptr::null_mut());
                                    close(uw.efd);
                                }
                            }
                        } else if (uflags & EV_DISPATCH) != 0 {
                            if let Some(uw) = kq.users.get_mut(&ident) {
                                uw.disabled = true;
                            }
                            sync_user_epoll(kq, ident);
                        }
                    }
                    emit(
                        &mut map,
                        KEvent64 {
                            ident,
                            filter: EVFILT_USER,
                            flags: 0,
                            fflags: out_fflags,
                            data: 0,
                            udata,
                            ext: [0, 0],
                        },
                    );
                }

                EpollTarget::MachPort(ident) => {
                    let info = map.get(&kqfd).and_then(|kq| {
                        let mw = kq.machports.get(&ident)?;
                        if mw.disabled {
                            return None;
                        }
                        Some((mw.udata, mw.flags, mw.fflags, mw.ext))
                    });
                    let Some((udata, mflags, mfflags, mext)) = info else {
                        continue;
                    };

                    // Release KQS lock while interacting with the Mach IPC broker to avoid
                    // lock ordering / re-entrancy deadlocks with concurrent kevent callers.
                    drop(map);
                    let delivered = if (mfflags & MACH_RCV_MSG) != 0 && mext[0] != 0 && mext[1] > 0 {
                        let dst = mext[0] as *mut crate::mach_ipc::MachMsgHeader;
                        let dsz = mext[1].min(u32::MAX as u64) as u32;
                        let rc = crate::mach_ipc::mach_msg(
                            dst,
                            mfflags | MACH_RCV_TIMEOUT,
                            0,
                            dsz,
                            ident as u32,
                            0,
                            0,
                        );
                        if rc == MACH_RCV_TIMED_OUT {
                            None
                        } else {
                            let rx_len = if rc == 0 {
                                unsafe { (*dst).msgh_size as u64 }
                            } else {
                                0
                            };
                            Some((rc as u32, 0i64, [mext[0], rx_len]))
                        }
                    } else {
                        // Notification-only or zero-buffer peek: NEVER dequeue into a scratch
                        // buffer (would destroy small Mach/Mojo messages!).
                        let ready = crate::mach_ipc::mach_port_ready_name(ident as u32);
                        if ready == 0 {
                            None
                        } else {
                            let ffl = if (mfflags & MACH_RCV_MSG) != 0 {
                                MACH_RCV_TOO_LARGE as u32
                            } else {
                                0
                            };
                            Some((ffl, ready as i64, [0, 0]))
                        }
                    };
                    map = kqs().lock().unwrap_or_else(|e| e.into_inner());

                    let Some((out_fflags, out_data, out_ext)) = delivered else {
                        continue;
                    };

                    if let Some(kq) = map.get_mut(&kqfd) {
                        if (mflags & EV_ONESHOT) != 0 {
                            if let Some(mw) = kq.machports.remove(&ident) {
                                kq.tokens.remove(&mw.token);
                                if mw.in_epoll && mw.evfd >= 0 {
                                    unsafe {
                                        epoll_ctl(kq.ep, EPOLL_CTL_DEL, mw.evfd, std::ptr::null_mut());
                                    }
                                }
                            }
                        } else if (mflags & EV_DISPATCH) != 0 {
                            if let Some(mw) = kq.machports.get_mut(&ident) {
                                mw.disabled = true;
                            }
                            sync_machport_epoll(kq, ident);
                        }
                    }

                    emit(
                        &mut map,
                        KEvent64 {
                            ident,
                            filter: EVFILT_MACHPORT,
                            flags: 0,
                            fflags: out_fflags,
                            data: out_data,
                            udata,
                            ext: out_ext,
                        },
                    );
                }
            }
        }
        drop(map);

        if !out.is_empty() {
            break;
        }
        if let Some(dl) = deadline {
            if Instant::now() >= dl {
                break;
            }
        }
    }

    Ok(out)
}

pub extern "C" fn darwin_kevent(
    kq: c_int,
    changelist: *const KEvent,
    nchanges: c_int,
    eventlist: *mut KEvent,
    nevents: c_int,
    timeout: *const Timespec,
) -> c_int {
    // Copy changelist first so overlapping changelist == eventlist never aliases in Rust.
    let mut changes = Vec::new();
    if !changelist.is_null() && nchanges > 0 {
        changes.reserve(nchanges as usize);
        for i in 0..nchanges as usize {
            let ch = unsafe { std::ptr::read(changelist.add(i)) };
            changes.push(KEvent64 {
                ident: ch.ident as u64,
                filter: ch.filter,
                flags: ch.flags,
                fflags: ch.fflags,
                data: ch.data as i64,
                udata: ch.udata as u64,
                ext: [0, 0],
            });
        }
    }

    let eff_nevents = if eventlist.is_null() || nevents <= 0 { 0 } else { nevents };
    match kevent_impl(kq, &changes, eff_nevents, 0, timeout) {
        Ok(evs) => {
            for (i, ev) in evs.iter().enumerate() {
                unsafe {
                    std::ptr::write(
                        eventlist.add(i),
                        KEvent {
                            ident: ev.ident as usize,
                            filter: ev.filter,
                            flags: ev.flags,
                            fflags: ev.fflags,
                            data: ev.data as isize,
                            udata: ev.udata as usize,
                        },
                    );
                }
            }
            evs.len() as c_int
        }
        Err(err) => {
            set_darwin_errno(err);
            -1
        }
    }
}

pub extern "C" fn darwin_kevent64(
    kq: c_int,
    changelist: *const KEvent64,
    nchanges: c_int,
    eventlist: *mut KEvent64,
    nevents: c_int,
    flags: u32,
    timeout: *const Timespec,
) -> c_int {
    // Copy changelist first so overlapping changelist == eventlist (standard Chromium pattern!)
    // never creates aliasing references.
    let mut changes = Vec::new();
    if !changelist.is_null() && nchanges > 0 {
        changes.reserve(nchanges as usize);
        for i in 0..nchanges as usize {
            changes.push(unsafe { std::ptr::read(changelist.add(i)) });
        }
    }

    let eff_nevents = if eventlist.is_null() || nevents <= 0 { 0 } else { nevents };
    match kevent_impl(kq, &changes, eff_nevents, flags, timeout) {
        Ok(evs) => {
            for (i, ev) in evs.iter().enumerate() {
                unsafe { std::ptr::write(eventlist.add(i), *ev); }
            }
            evs.len() as c_int
        }
        Err(err) => {
            set_darwin_errno(err);
            -1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evfilt_proc_reports_child_exit_with_status_without_reaping() {
        let mut child = std::process::Command::new("sh").args(["-c", "sleep 0.2; exit 3"]).spawn().unwrap();
        let pid = child.id() as u64;
        let kq = darwin_kqueue();
        let ch = KEvent64 {
            ident: pid,
            filter: EVFILT_PROC,
            flags: EV_ADD,
            fflags: NOTE_EXIT | NOTE_EXITSTATUS,
            data: 0,
            udata: 0xfeed,
            ext: [0, 0],
        };
        assert_eq!(darwin_kevent64(kq, &ch, 1, std::ptr::null_mut(), 0, 0, std::ptr::null()), 0);
        // fork/exec notifications cannot be honoured on Linux: refused, not silently ignored.
        let fork_only = KEvent64 { fflags: 0x4000_0000, ..ch };
        let mut err = [KEvent64::default(); 1];
        assert_eq!(darwin_kevent64(kq, &fork_only, 1, err.as_mut_ptr(), 1, 0, std::ptr::null()), 1);
        assert_eq!((err[0].flags & EV_ERROR, err[0].data), (EV_ERROR, DARWIN_ENOTSUP as i64));

        let mut evs = [KEvent64::default(); 2];
        let ts = Timespec { tv_sec: 5, tv_nsec: 0 };
        let n = darwin_kevent64(kq, std::ptr::null(), 0, evs.as_mut_ptr(), 2, 0, &ts);
        assert_eq!(n, 1);
        let ev = evs[0];
        assert_eq!((ev.ident, ev.filter, ev.udata), (pid, EVFILT_PROC, 0xfeed));
        assert_eq!(ev.fflags, NOTE_EXIT | NOTE_EXITSTATUS);
        assert_eq!(ev.flags & (EV_EOF | EV_ONESHOT), EV_EOF | EV_ONESHOT);
        assert_eq!(ev.data, 3 << 8, "Darwin wait status for exit(3)");
        // Still reapable by the program, and the one-shot registration is gone.
        assert_eq!(child.wait().unwrap().code(), Some(3));
        let del = KEvent64 { flags: EV_DELETE, ..ch };
        assert_eq!(darwin_kevent64(kq, &del, 1, err.as_mut_ptr(), 1, 0, std::ptr::null()), 1);
        assert_eq!(err[0].data, DARWIN_ENOENT as i64);
        crate::posix::darwin_close(kq);
    }

    #[test]
    fn simultaneous_read_write_delete_write_keeps_read_alive() {
        let mut sv = [-1 as c_int; 2];
        assert_eq!(crate::socket::darwin_socketpair(1 /* AF_UNIX */, 1 /* SOCK_STREAM */, 0, sv.as_mut_ptr()), 0);
        let kq = darwin_kqueue();
        assert!(kq >= 0);

        // Register BOTH EVFILT_READ and EVFILT_WRITE on sv[0] with distinct udata
        let ch = [
            KEvent64 {
                ident: sv[0] as u64,
                filter: EVFILT_READ,
                flags: EV_ADD | EV_ENABLE,
                fflags: 0,
                data: 0,
                udata: 0x1111_AAAA,
                ext: [0, 0],
            },
            KEvent64 {
                ident: sv[0] as u64,
                filter: EVFILT_WRITE,
                flags: EV_ADD | EV_ENABLE,
                fflags: 0,
                data: 0,
                udata: 0x2222_BBBB,
                ext: [0, 0],
            },
        ];
        assert_eq!(darwin_kevent64(kq, ch.as_ptr(), 2, std::ptr::null_mut(), 0, 0, std::ptr::null()), 0);

        // Write 5 bytes to sv[1] so sv[0] is BOTH readable and writable
        let msg = b"hello";
        assert_eq!(unsafe { write(sv[1], msg.as_ptr() as *const c_void, msg.len()) }, 5);

        let mut evs = [KEvent64::default(); 4];
        let ts = Timespec { tv_sec: 1, tv_nsec: 0 };
        let n = darwin_kevent64(kq, std::ptr::null(), 0, evs.as_mut_ptr(), 4, 0, &ts);
        assert_eq!(n, 2, "must deliver BOTH EVFILT_READ and EVFILT_WRITE");

        let r_ev = evs[..2].iter().find(|e| e.filter == EVFILT_READ).expect("EVFILT_READ");
        let w_ev = evs[..2].iter().find(|e| e.filter == EVFILT_WRITE).expect("EVFILT_WRITE");
        assert_eq!(r_ev.udata, 0x1111_AAAA);
        assert_eq!(r_ev.data, 5);
        assert_eq!(w_ev.udata, 0x2222_BBBB);
        assert_eq!(w_ev.data, 65536);

        // Drain the 5 bytes, then EV_DELETE only EVFILT_WRITE -> EVFILT_READ MUST stay active!
        let mut buf = [0u8; 16];
        assert_eq!(unsafe { read(sv[0], buf.as_mut_ptr() as *mut c_void, 5) }, 5);

        let del_w = KEvent64 {
            ident: sv[0] as u64,
            filter: EVFILT_WRITE,
            flags: EV_DELETE,
            ..Default::default()
        };
        assert_eq!(darwin_kevent64(kq, &del_w, 1, std::ptr::null_mut(), 0, 0, std::ptr::null()), 0);

        // Should NOT fire writable now (0 events on immediate poll)
        let zero = Timespec { tv_sec: 0, tv_nsec: 0 };
        assert_eq!(darwin_kevent64(kq, std::ptr::null(), 0, evs.as_mut_ptr(), 4, 0, &zero), 0);

        // Write 3 more bytes -> EVFILT_READ fires with original udata 0x1111_AAAA!
        assert_eq!(unsafe { write(sv[1], b"abc".as_ptr() as *const c_void, 3) }, 3);
        let n2 = darwin_kevent64(kq, std::ptr::null(), 0, evs.as_mut_ptr(), 4, 0, &ts);
        assert_eq!(n2, 1);
        assert_eq!(evs[0].filter, EVFILT_READ);
        assert_eq!(evs[0].udata, 0x1111_AAAA);
        assert_eq!(evs[0].data, 3);

        // Re-add EVFILT_WRITE with EV_ONESHOT -> fires once and removes ONLY write, keeping read!
        let oneshot_w = KEvent64 {
            ident: sv[0] as u64,
            filter: EVFILT_WRITE,
            flags: EV_ADD | EV_ONESHOT,
            udata: 0x3333_CCCC,
            ..Default::default()
        };
        assert_eq!(darwin_kevent64(kq, &oneshot_w, 1, std::ptr::null_mut(), 0, 0, std::ptr::null()), 0);
        let n3 = darwin_kevent64(kq, std::ptr::null(), 0, evs.as_mut_ptr(), 4, 0, &ts);
        assert_eq!(n3, 2);
        let n4 = darwin_kevent64(kq, std::ptr::null(), 0, evs.as_mut_ptr(), 4, 0, &zero);
        assert_eq!(n4, 1);
        assert_eq!(evs[0].filter, EVFILT_READ);

        crate::posix::darwin_close(kq);
        crate::posix::darwin_close(sv[0]);
        crate::posix::darwin_close(sv[1]);
    }

    #[test]
    fn ev_receipt_returns_immediately_even_with_null_timeout_and_in_place_buffer() {
        let kq = darwin_kqueue();
        assert!(kq >= 0);

        // Chromium passes the SAME array for changelist & eventlist with EV_RECEIPT and timeout = NULL!
        let mut buf = [
            KEvent64 {
                ident: 42,
                filter: EVFILT_USER,
                flags: EV_ADD | EV_RECEIPT,
                fflags: 0,
                data: 0,
                udata: 0xCAFE,
                ext: [0, 0],
            },
            KEvent64 {
                ident: 9999,
                filter: EVFILT_USER,
                flags: EV_DELETE | EV_RECEIPT,
                fflags: 0,
                data: 0,
                udata: 0xBEEF,
                ext: [0, 0],
            },
        ];
        let t0 = Instant::now();
        let n = darwin_kevent64(kq, buf.as_ptr(), 2, buf.as_mut_ptr(), 2, 0, std::ptr::null());
        assert!(t0.elapsed() < Duration::from_millis(200), "EV_RECEIPT must never block");
        assert_eq!(n, 2);
        assert_eq!(buf[0].flags & EV_ERROR, EV_ERROR);
        assert_eq!(buf[0].data, 0);
        assert_eq!(buf[0].udata, 0xCAFE);
        assert_eq!(buf[1].flags & EV_ERROR, EV_ERROR);
        assert_eq!(buf[1].data, DARWIN_ENOENT as i64);
        assert_eq!(buf[1].udata, 0xBEEF);

        crate::posix::darwin_close(kq);
    }

    #[test]
    fn evfilt_timer_absolute_nseconds_and_mach_continuous_time_fire_promptly() {
        let kq = darwin_kqueue();
        assert!(kq >= 0);

        // 1. Chromium MessagePumpKqueue pattern: NOTE_MACH_CONTINUOUS_TIME | NOTE_ABSOLUTE | NOTE_NSECONDS
        let deadline_ns = crate::mach_ipc::mach_absolute_time() + 10_000_000; // +10ms
        let ch = KEvent64 {
            ident: 1,
            filter: EVFILT_TIMER,
            flags: EV_ADD | EV_ENABLE,
            fflags: NOTE_MACH_CONTINUOUS_TIME | NOTE_ABSOLUTE | NOTE_NSECONDS,
            data: deadline_ns as i64,
            udata: 0x7777,
            ext: [0, 0],
        };
        let t0 = Instant::now();
        let mut ev = KEvent64::default();
        let ts = Timespec { tv_sec: 1, tv_nsec: 0 };
        let n = darwin_kevent64(kq, &ch, 1, &mut ev, 1, 0, &ts);
        let elapsed = t0.elapsed();
        assert_eq!(n, 1);
        assert_eq!(ev.filter, EVFILT_TIMER);
        assert_eq!(ev.ident, 1);
        assert_eq!(ev.udata, 0x7777);
        assert!(ev.data >= 1);
        assert!(
            elapsed < Duration::from_millis(250),
            "absolute ns timer took too long: {elapsed:?}"
        );

        // Timerfd must be drained (immediate poll returns 0, never busy-loops!)
        let zero = Timespec { tv_sec: 0, tv_nsec: 0 };
        assert_eq!(darwin_kevent64(kq, std::ptr::null(), 0, &mut ev, 1, 0, &zero), 0);

        // 2. Updating the SAME ident with NOTE_ABSOLUTE | NOTE_NSECONDS (wall-clock, +8ms)
        //    reuses the timerfd and fires within ~250ms; past deadline fires immediately!
        let rt_deadline = clock_now_ns(CLOCK_REALTIME) + 8_000_000;
        let ch2 = KEvent64 {
            ident: 1,
            filter: EVFILT_TIMER,
            flags: EV_ADD | EV_ENABLE,
            fflags: NOTE_ABSOLUTE | NOTE_NSECONDS,
            data: rt_deadline as i64,
            udata: 0x8888,
            ext: [0, 0],
        };
        let t1 = Instant::now();
        let n2 = darwin_kevent64(kq, &ch2, 1, &mut ev, 1, 0, &ts);
        assert_eq!(n2, 1);
        assert_eq!(ev.udata, 0x8888);
        assert!(t1.elapsed() < Duration::from_millis(250));

        // 3. Past deadline (<= now) fires immediately!
        let past_ch = KEvent64 {
            ident: 1,
            filter: EVFILT_TIMER,
            flags: EV_ADD | EV_ONESHOT,
            fflags: NOTE_MACH_CONTINUOUS_TIME | NOTE_ABSOLUTE | NOTE_NSECONDS,
            data: 1,
            udata: 0x9999,
            ext: [0, 0],
        };
        let t2 = Instant::now();
        let n3 = darwin_kevent64(kq, &past_ch, 1, &mut ev, 1, 0, &ts);
        assert_eq!(n3, 1);
        assert_eq!(ev.udata, 0x9999);
        assert!(t2.elapsed() < Duration::from_millis(100));

        crate::posix::darwin_close(kq);
    }

    #[test]
    fn evfilt_user_note_trigger_wakes_blocked_kevent64_and_tokens_do_not_collide() {
        let mut sv = [-1 as c_int; 2];
        assert_eq!(crate::socket::darwin_socketpair(1, 1, 0, sv.as_mut_ptr()), 0);
        let kq = darwin_kqueue();
        assert!(kq >= 0);

        // Register EVFILT_READ, EVFILT_TIMER, and EVFILT_USER all using the EXACT SAME numeric ident = sv[0]!
        let same_id = sv[0] as u64;
        let setup = [
            KEvent64 {
                ident: same_id,
                filter: EVFILT_READ,
                flags: EV_ADD | EV_ENABLE,
                udata: 0xA001,
                ..Default::default()
            },
            KEvent64 {
                ident: same_id,
                filter: EVFILT_TIMER,
                flags: EV_ADD | EV_DISABLE,
                data: 1000,
                udata: 0xA002,
                ..Default::default()
            },
            KEvent64 {
                ident: same_id,
                filter: EVFILT_USER,
                flags: EV_ADD | EV_CLEAR,
                udata: 0xA003,
                ..Default::default()
            },
        ];
        assert_eq!(darwin_kevent64(kq, setup.as_ptr(), 3, std::ptr::null_mut(), 0, 0, std::ptr::null()), 0);

        // Trigger EVFILT_USER from another thread while main thread blocks in kevent64
        let trig_thread = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(15));
            let trig = KEvent64 {
                ident: same_id,
                filter: EVFILT_USER,
                flags: 0,
                fflags: NOTE_TRIGGER | NOTE_FFCOPY | 0x42,
                ..Default::default()
            };
            assert_eq!(darwin_kevent64(kq, &trig, 1, std::ptr::null_mut(), 0, 0, std::ptr::null()), 0);
        });

        let mut ev = KEvent64::default();
        let ts = Timespec { tv_sec: 2, tv_nsec: 0 };
        let n = darwin_kevent64(kq, std::ptr::null(), 0, &mut ev, 1, 0, &ts);
        trig_thread.join().unwrap();
        assert_eq!(n, 1);
        assert_eq!(ev.filter, EVFILT_USER);
        assert_eq!(ev.ident, same_id);
        assert_eq!(ev.udata, 0xA003);
        assert_eq!(ev.fflags, 0x42);

        // Ensure eventfd was drained (non-blocking poll returns 0)
        assert_eq!(darwin_kevent64(kq, std::ptr::null(), 0, &mut ev, 1, KEVENT_FLAG_IMMEDIATE, std::ptr::null()), 0);

        crate::posix::darwin_close(kq);
        crate::posix::darwin_close(sv[0]);
        crate::posix::darwin_close(sv[1]);
    }

    #[test]
    fn evfilt_machport_peek_and_direct_recv_and_loopback_tcp_sockaddr() {
        // 1. EVFILT_MACHPORT zero-buffer peek must NOT eat small Mach messages, AND direct ext[] recv works!
        let mut port = 0u32;
        assert_eq!(crate::mach_ipc::mach_port_allocate(1, 1 /* RECEIVE */, &mut port), 0);
        assert_eq!(crate::mach_ipc::mach_port_insert_right(1, port, port, 20 /* MAKE_SEND */), 0);

        let mut tx = [0u8; 32];
        tx[0..4].copy_from_slice(&19u32.to_le_bytes()); // COPY_SEND
        tx[4..8].copy_from_slice(&32u32.to_le_bytes());
        tx[8..12].copy_from_slice(&port.to_le_bytes());
        tx[20..24].copy_from_slice(&0x1337u32.to_le_bytes());
        tx[24..32].copy_from_slice(b"kqmacht!");
        assert_eq!(
            crate::mach_ipc::mach_msg(tx.as_mut_ptr() as *mut crate::mach_ipc::MachMsgHeader, 1, 32, 0, 0, 0, 0),
            0
        );

        let kq = darwin_kqueue();
        assert!(kq >= 0);
        let peek_ch = KEvent64 {
            ident: port as u64,
            filter: EVFILT_MACHPORT,
            flags: EV_ADD | EV_ENABLE,
            fflags: MACH_RCV_MSG | 0x4, // MACH_RCV_LARGE, ext = [0, 0]
            data: 0,
            udata: 0x5555,
            ext: [0, 0],
        };
        let mut ev = KEvent64::default();
        let ts = Timespec { tv_sec: 1, tv_nsec: 0 };
        assert_eq!(darwin_kevent64(kq, &peek_ch, 1, &mut ev, 1, 0, &ts), 1);
        assert_eq!(ev.filter, EVFILT_MACHPORT);
        assert_eq!(ev.ident, port as u64);
        assert_eq!(ev.data, port as i64);
        assert_eq!(ev.fflags, MACH_RCV_TOO_LARGE as u32);
        assert_eq!(ev.udata, 0x5555);

        // Now update registration with a real receive buffer in ext[0]/ext[1] -> kevent64 receives directly!
        let mut rx_buf = [0u8; 64];
        let recv_ch = KEvent64 {
            ident: port as u64,
            filter: EVFILT_MACHPORT,
            flags: EV_ADD | EV_ENABLE,
            fflags: MACH_RCV_MSG,
            data: 0,
            udata: 0x6666,
            ext: [rx_buf.as_mut_ptr() as u64, rx_buf.len() as u64],
        };
        assert_eq!(darwin_kevent64(kq, &recv_ch, 1, &mut ev, 1, 0, &ts), 1);
        assert_eq!(ev.fflags, 0); // MACH_MSG_SUCCESS
        assert_eq!(ev.ext[1], 32);
        assert_eq!(&rx_buf[24..32], b"kqmacht!");
        crate::posix::darwin_close(kq);
        assert_eq!(crate::mach_ipc::mach_port_destroy(1, port), 0);

        // 2. Verify Darwin loopback 127.0.0.1 bind/listen/getsockname/connect/accept/getpeername
        unsafe extern "C" {
            fn listen(fd: c_int, backlog: c_int) -> c_int;
        }
        let srv = crate::socket::darwin_socket(2 /* AF_INET */, 1 /* SOCK_STREAM */, 0);
        assert!(srv >= 0);
        let mut sin = [0u8; 16];
        sin[0] = 16; // sin_len
        sin[1] = 2;  // AF_INET
        sin[4..8].copy_from_slice(&[127, 0, 0, 1]);
        assert_eq!(crate::socket::darwin_bind(srv, sin.as_ptr(), 16), 0);
        assert_eq!(unsafe { listen(srv, 4) }, 0);

        let mut bound = [0u8; 16];
        let mut blen = 16u32;
        assert_eq!(crate::socket::darwin_getsockname(srv, bound.as_mut_ptr(), &mut blen), 0);
        assert_eq!(blen, 16);
        assert_eq!(bound[0], 16);
        assert_eq!(bound[1], 2); // AF_INET
        assert_eq!(&bound[4..8], &[127, 0, 0, 1]);

        let cli = crate::socket::darwin_socket(2, 1, 0);
        assert!(cli >= 0);
        assert_eq!(crate::socket::darwin_connect(cli, bound.as_ptr(), 16), 0);

        let mut peer = [0u8; 16];
        let mut plen = 16u32;
        let acc = crate::socket::darwin_accept(srv, peer.as_mut_ptr(), &mut plen);
        assert!(acc >= 0);
        assert_eq!(plen, 16);
        assert_eq!(peer[0], 16);
        assert_eq!(peer[1], 2);
        assert_eq!(&peer[4..8], &[127, 0, 0, 1]);

        let mut cli_peer = [0u8; 16];
        let mut cplen = 16u32;
        assert_eq!(crate::socket::darwin_getpeername(cli, cli_peer.as_mut_ptr(), &mut cplen), 0);
        assert_eq!(cli_peer[0], 16);
        assert_eq!(cli_peer[1], 2);
        assert_eq!(&cli_peer[2..8], &bound[2..8]);

        crate::posix::darwin_close(acc);
        crate::posix::darwin_close(cli);
        crate::posix::darwin_close(srv);
    }
}
