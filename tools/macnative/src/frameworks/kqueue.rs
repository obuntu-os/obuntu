//! `kqueue` / `kevent` on top of epoll, plus timerfd for `EVFILT_TIMER`.

use super::abi::fp;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Mutex;

extern "C" {
    fn epoll_create1(flags: i32) -> i32;
    fn epoll_ctl(ep: i32, op: i32, fd: i32, ev: *mut EpollEvent) -> i32;
    fn epoll_wait(ep: i32, ev: *mut EpollEvent, max: i32, timeout: i32) -> i32;
    fn timerfd_create(clock: i32, flags: i32) -> i32;
    fn timerfd_settime(fd: i32, flags: i32, new: *const Itimerspec, old: *mut Itimerspec) -> i32;
    fn eventfd(initval: u32, flags: i32) -> i32;
    fn clock_gettime(clk_id: i32, tp: *mut [i64; 2]) -> i32;
    fn close(fd: i32) -> i32;
    fn read(fd: i32, buf: *mut u8, n: usize) -> isize;
    fn write(fd: i32, buf: *const u8, n: usize) -> isize;
    fn ioctl(fd: i32, req: u64, ...) -> i32;
    fn syscall(num: i64, ...) -> i64;
}

unsafe fn libc_gettid() -> i64 {
    syscall(186) // SYS_gettid on Linux x86_64
}

const FIONREAD: u64 = 0x541B;
const RW_FD_TAG: u64 = 0x0001; // positive high-16-bit tag (Darwin filters are negative -> 0xFFxx)
const USER_WAKE_TAG: u64 = 0x0002;
const NOTE_SECONDS: u32 = 0x0000_0001;
const NOTE_USECONDS: u32 = 0x0000_0002;
const NOTE_NSECONDS: u32 = 0x0000_0004;
const NOTE_ABSOLUTE: u32 = 0x0000_0008;
const NOTE_MACH_CONTINUOUS_TIME: u32 = 0x0000_0080;
const NOTE_MACHTIME: u32 = 0x0000_0100;

/// Linux `struct epoll_event` is packed: the u64 data sits at offset 4.
#[repr(C, packed)]
struct EpollEvent {
    events: u32,
    data: u64,
}
#[repr(C)]
struct Itimerspec {
    it_interval: [i64; 2],
    it_value: [i64; 2],
}

const EV_ADD: u16 = 0x0001;
const EV_DELETE: u16 = 0x0002;
const EV_ENABLE: u16 = 0x0004;
const EV_DISABLE: u16 = 0x0008;
const EV_ONESHOT: u16 = 0x0010;
const EV_CLEAR: u16 = 0x0020;
const EV_RECEIPT: u16 = 0x0040;
const EV_ERROR: u16 = 0x4000;
const EV_EOF: u16 = 0x8000;

struct Reg {
    ident: u64,
    filter: i16,
    flags: u16,
    fflags: u32,
    udata: u64,
    ext0: u64,
    ext1: u64,
    fd: i32, // underlying fd, or -1 for user events
    triggered: bool,
}

struct Kq {
    ep: i32,
    wake_efd: i32,
    regs: HashMap<(i16, u64), Reg>,
    ep_fds: HashSet<i32>,
    pending: VecDeque<(u64, i16, u16, u32, i64, u64, u64, u64)>,
}

fn kqs() -> std::sync::MutexGuard<'static, HashMap<i32, Kq>> {
    static M: std::sync::OnceLock<Mutex<HashMap<i32, Kq>>> = std::sync::OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap_or_else(|e| e.into_inner())
}

fn read_kevent(p: *const u8, stride: usize) -> (u64, i16, u16, u32, i64, u64, u64, u64) {
    unsafe {
        let ident = (p as *const u64).read_unaligned();
        let filter = (p.add(8) as *const i16).read_unaligned();
        let flags = (p.add(10) as *const u16).read_unaligned();
        let fflags = (p.add(12) as *const u32).read_unaligned();
        let data = (p.add(16) as *const i64).read_unaligned();
        let udata = (p.add(24) as *const u64).read_unaligned();
        let (ext0, ext1) = if stride >= 48 {
            ((p.add(32) as *const u64).read_unaligned(), (p.add(40) as *const u64).read_unaligned())
        } else {
            (0, 0)
        };
        (ident, filter, flags, fflags, data, udata, ext0, ext1)
    }
}

fn write_kevent(p: *mut u8, stride: usize, ident: u64, filter: i16, flags: u16, fflags: u32, data: i64, udata: u64, ext0: u64, ext1: u64) {
    unsafe {
        (p as *mut u64).write_unaligned(ident);
        (p.add(8) as *mut i16).write_unaligned(filter);
        (p.add(10) as *mut u16).write_unaligned(flags);
        (p.add(12) as *mut u32).write_unaligned(fflags);
        (p.add(16) as *mut i64).write_unaligned(data);
        (p.add(24) as *mut u64).write_unaligned(udata);
        if stride >= 48 {
            (p.add(32) as *mut u64).write_unaligned(ext0);
            (p.add(40) as *mut u64).write_unaligned(ext1);
        }
    }
}

fn sync_fd_epoll(kq: &mut Kq, fd: i32) {
    let r = kq.regs.get(&(-1, fd as u64));
    let w = kq.regs.get(&(-2, fd as u64));
    let r_on = r.map(|reg| reg.flags & EV_DISABLE == 0).unwrap_or(false);
    let w_on = w.map(|reg| reg.flags & EV_DISABLE == 0).unwrap_or(false);
    let mut mask = 0u32;
    if r_on {
        mask |= 1 | 0x2000; // EPOLLIN | EPOLLRDHUP
    }
    if w_on {
        mask |= 4; // EPOLLOUT
    }
    // Only use edge-triggered mode if every enabled filter on this fd requested EV_CLEAR.
    let all_clear = (!r_on || r.map(|reg| reg.flags & EV_CLEAR != 0).unwrap_or(false))
        && (!w_on || w.map(|reg| reg.flags & EV_CLEAR != 0).unwrap_or(false));
    if (r_on || w_on) && all_clear {
        mask |= 1 << 31; // EPOLLET
    }
    let mut ev = EpollEvent {
        events: mask,
        data: (RW_FD_TAG << 48) | ((fd as u32) as u64),
    };
    if !r_on && !w_on {
        if kq.ep_fds.remove(&fd) {
            unsafe { epoll_ctl(kq.ep, 2, fd, &mut ev) };
        }
        return;
    }
    if kq.ep_fds.contains(&fd) {
        if unsafe { epoll_ctl(kq.ep, 3, fd, &mut ev) } < 0 {
            if unsafe { epoll_ctl(kq.ep, 1, fd, &mut ev) } < 0 {
                kq.ep_fds.remove(&fd);
            }
        }
    } else if unsafe { epoll_ctl(kq.ep, 1, fd, &mut ev) } == 0 {
        kq.ep_fds.insert(fd);
    } else if unsafe { epoll_ctl(kq.ep, 3, fd, &mut ev) } == 0 {
        kq.ep_fds.insert(fd);
    }
}

/// A Mach port also has a descriptor for messages from this process itself.
fn forget_local(ep: i32, filter: i16, ident: u64) {
    if filter == -8 {
        let mut ev = EpollEvent { events: 0, data: 0 };
        unsafe { epoll_ctl(ep, 2, super::ipc::local_of(ident as u32), &mut ev) };
    }
}

fn apply_one(kq: &mut Kq, ident: u64, filter: i16, flags: u16, fflags: u32, data: i64, udata: u64, ext0: u64, ext1: u64) -> i32 {
    let key = (filter, ident);
    if flags & (EV_DELETE | EV_DISABLE) != 0 {
        kq.pending.retain(|ev| !(ev.0 == ident && ev.1 == filter));
    }
    if flags & EV_DELETE != 0 {
        if let Some(reg) = kq.regs.remove(&key) {
            if filter == -1 || filter == -2 {
                sync_fd_epoll(kq, reg.fd);
            } else if reg.fd >= 0 && filter != -7 {
                let mut ev = EpollEvent { events: 0, data: 0 };
                unsafe { epoll_ctl(kq.ep, 2, reg.fd, &mut ev) };
                forget_local(kq.ep, filter, ident);
            }
            if filter == -7 && reg.fd >= 0 {
                unsafe { close(reg.fd) };
            }
            return 0;
        }
        return 2; // ENOENT
    }
    if filter == -10 {
        // EVFILT_USER
        let reg = kq.regs.entry(key).or_insert(Reg { ident, filter, flags, fflags, udata, ext0, ext1, fd: -1, triggered: false });
        reg.udata = udata;
        reg.flags = flags;
        if fflags & 0x0100_0000 != 0 {
            reg.triggered = true;
            if kq.wake_efd >= 0 {
                let one: u64 = 1;
                unsafe { write(kq.wake_efd, &one as *const u64 as *const u8, 8) };
            }
        }
        return 0;
    }
    if filter == -7 {
        let fd = if let Some(reg) = kq.regs.get(&key) { reg.fd } else { unsafe { timerfd_create(1, 0x80000) } };
        if fd < 0 {
            return 22;
        }
        let raw = if data < 0 { 0 } else { data as u64 };
        let val_ns = if fflags & NOTE_MACHTIME != 0 {
            raw // mach_absolute_time / mach_continuous_time is 1:1 nanoseconds on CLOCK_MONOTONIC
        } else if fflags & NOTE_NSECONDS != 0 {
            raw
        } else if fflags & NOTE_USECONDS != 0 {
            raw.saturating_mul(1_000)
        } else if fflags & NOTE_SECONDS != 0 {
            raw.saturating_mul(1_000_000_000)
        } else {
            raw.saturating_mul(1_000_000)
        };
        let mut spec = Itimerspec { it_interval: [0, 0], it_value: [0, 0] };
        if flags & EV_DISABLE == 0 {
            let rel_ns = if fflags & NOTE_ABSOLUTE != 0 {
                let clk = if (fflags & (NOTE_MACHTIME | NOTE_MACH_CONTINUOUS_TIME)) != 0 { 1 } else { 0 };
                let mut now_ts = [0i64; 2];
                unsafe { clock_gettime(clk, &mut now_ts) };
                let now_ns = (now_ts[0] as u64).saturating_mul(1_000_000_000).saturating_add(now_ts[1] as u64);
                val_ns.saturating_sub(now_ns)
            } else {
                val_ns
            };
            // timerfd disarms on [0, 0]; a 0ns or past-deadline timer must fire immediately (1ns).
            let fire_ns = rel_ns.max(1);
            spec.it_value = [(fire_ns / 1_000_000_000) as i64, (fire_ns % 1_000_000_000) as i64];
            if flags & EV_ONESHOT == 0 && (fflags & NOTE_ABSOLUTE) == 0 && rel_ns > 0 {
                spec.it_interval = spec.it_value;
            }
        }
        unsafe { timerfd_settime(fd, 0, &spec, std::ptr::null_mut()) };
        let mut ev = EpollEvent { events: 1 | if flags & EV_CLEAR != 0 { 1 << 31 } else { 0 }, data: ((filter as u16 as u64) << 48) | (ident & 0xffff_ffff_ffff) };
        if unsafe { epoll_ctl(kq.ep, 1, fd, &mut ev) } < 0 {
            unsafe { epoll_ctl(kq.ep, 3, fd, &mut ev) };
        }
        kq.regs.insert(key, Reg { ident, filter, flags, fflags, udata, ext0, ext1, fd, triggered: false });
        return 0;
    }
    if filter == -8 {
        // EVFILT_MACHPORT: ident is a receive right or a port set.
        let fd = super::ipc::notify_fd(ident as u32);
        if std::env::var_os("OBUNTU_MAC_IPC").is_some() {
            eprintln!("kqueue machport ident={ident} fd={fd} flags={flags:#x} fflags={fflags:#x} ext0={ext0:#x} ext1={ext1:#x}");
        }
        if fd < 0 {
            kq.regs.insert(key, Reg { ident, filter, flags, fflags, udata, ext0, ext1, fd: -1, triggered: false });
            return 0;
        }
        // Darwin EVFILT_MACHPORT is level-triggered while any message remains queued
        // in the port or port set; never use EPOLLET here, or back-to-back Mojo Mach
        // messages arriving before notify_fd drains will never re-trigger epoll_wait.
        let mask = if flags & EV_DISABLE != 0 { 0 } else { 1u32 }; // EPOLLIN
        let mut ev = EpollEvent { events: mask, data: ((filter as u16 as u64) << 48) | (ident & 0xffff_ffff_ffff) };
        let op = if kq.regs.contains_key(&key) { 3 } else { 1 };
        for fd in [fd, super::ipc::local_fd(ident as u32)] {
            if fd >= 0 && unsafe { epoll_ctl(kq.ep, op, fd, &mut ev) } < 0 {
                unsafe { epoll_ctl(kq.ep, if op == 3 { 1 } else { 3 }, fd, &mut ev) };
            }
        }
        kq.regs.insert(key, Reg { ident, filter, flags, fflags, udata, ext0, ext1, fd, triggered: false });
        return 0;
    }
    if filter == -1 || filter == -2 {
        let fd = ident as i32;
        if flags & EV_ADD != 0 {
            let mut stored_flags = flags & !EV_ADD;
            if flags & EV_ENABLE != 0 {
                stored_flags &= !EV_DISABLE;
            }
            kq.regs.insert(key, Reg { ident, filter, flags: stored_flags, fflags, udata, ext0, ext1, fd, triggered: false });
        } else if let Some(reg) = kq.regs.get_mut(&key) {
            if flags & EV_ENABLE != 0 {
                reg.flags &= !EV_DISABLE;
            }
            if flags & EV_DISABLE != 0 {
                reg.flags |= EV_DISABLE;
            }
            if flags & EV_CLEAR != 0 {
                reg.flags |= EV_CLEAR;
            }
            if flags & EV_ONESHOT != 0 {
                reg.flags |= EV_ONESHOT;
            }
            reg.udata = udata;
        } else {
            return 2; // ENOENT
        }
        sync_fd_epoll(kq, fd);
        return 0;
    }
    // PROC / SIGNAL / others: remember the registration so a later wait can report nothing.
    kq.regs.insert(key, Reg { ident, filter, flags, fflags, udata, ext0, ext1, fd: -1, triggered: false });
    0
}

extern "C" fn kqueue() -> i32 {
    let ep = unsafe { epoll_create1(0x80000) }; // CLOEXEC
    if ep < 0 {
        super::abi::capture_errno();
        return -1;
    }
    let wake_efd = unsafe { eventfd(0, 0x80800) }; // EFD_CLOEXEC | EFD_NONBLOCK
    if wake_efd >= 0 {
        let mut ev = EpollEvent { events: 1, data: USER_WAKE_TAG << 48 };
        unsafe { epoll_ctl(ep, 1, wake_efd, &mut ev) };
    }
    kqs().insert(ep, Kq { ep, wake_efd, regs: HashMap::new(), ep_fds: HashSet::new(), pending: VecDeque::new() });
    ep
}

extern "C" fn kevent(kq: i32, changes: *const u8, nchanges: i32, events: *mut u8, nevents: i32, timeout: *const i64) -> i32 {
    kevent_inner(kq, changes, nchanges, 32, events, nevents, 32, timeout)
}

const KEVENT_FLAG_IMMEDIATE: u32 = 0x0001;

extern "C" fn kevent64(kq: i32, changes: *const u8, nchanges: i32, events: *mut u8, nevents: i32, flags: u32, timeout: *const i64) -> i32 {
    let zero_ts: [i64; 2] = [0, 0];
    let eff_timeout = if flags & KEVENT_FLAG_IMMEDIATE != 0 {
        zero_ts.as_ptr()
    } else {
        timeout
    };
    kevent_inner(kq, changes, nchanges, 48, events, nevents, 48, eff_timeout)
}

fn kevent_inner(kqfd: i32, changes: *const u8, nchanges: i32, cstride: usize, events: *mut u8, nevents: i32, estride: usize, timeout: *const i64) -> i32 {
    let mut map = kqs();
    let Some(kq) = map.get_mut(&kqfd) else {
        super::abi::set_mac_errno(super::abi::MAC_EBADF);
        return -1;
    };
    let mut nout = 0i32;
    let trace_kq = std::env::var_os("OBUNTU_MAC_KQ").is_some();
    let trace_all = std::env::var("OBUNTU_MAC_KQ").ok().as_deref() == Some("2");
    if trace_all {
        let tid = unsafe { libc_gettid() };
        let comm = std::fs::read_to_string(format!("/proc/self/task/{tid}/comm")).unwrap_or_default();
        let comm = comm.trim();
        if comm.contains("IOThread") || comm.contains("DevTools") {
            eprintln!("kq[{kqfd}] ENTER {comm} nchg={nchanges} nev={nevents} to={}", !timeout.is_null());
        }
    }
    for i in 0..nchanges.max(0) as usize {
        let p = unsafe { changes.add(i * cstride) };
        let (ident, filter, flags, fflags, data, udata, ext0, ext1) = read_kevent(p, cstride);
        if trace_kq {
            eprintln!("kq[{kqfd}] chg filter={filter} ident={ident} flags={flags:#x} fflags={fflags:#x} data={data}");
        }
        let err = apply_one(kq, ident, filter, flags, fflags, data, udata, ext0, ext1);
        if flags & EV_RECEIPT != 0 && nout < nevents && !events.is_null() {
            let out = unsafe { events.add(nout as usize * estride) };
            // Darwin EV_RECEIPT always sets EV_ERROR with data = errno (0 on success).
            write_kevent(out, estride, ident, filter, EV_ERROR, 0, err as i64, udata, 0, 0);
            nout += 1;
        }
    }
    if nevents <= 0 || events.is_null() {
        return nout;
    }
    // Deliver any overflow events buffered from a previous epoll_wait call first.
    while nout < nevents {
        let Some((ident, filter, fl, ffl, data, udata, ext0, ext1)) = kq.pending.pop_front() else {
            break;
        };
        write_kevent(unsafe { events.add(nout as usize * estride) }, estride, ident, filter, fl, ffl, data, udata, ext0, ext1);
        nout += 1;
    }
    // user events
    let triggered: Vec<(i16, u64, u64)> = kq.regs.iter().filter(|(_, r)| r.triggered && r.filter == -10).map(|(_, r)| (r.filter, r.ident, r.udata)).collect();
    for (filter, ident, udata) in triggered {
        if nout >= nevents { break; }
        if let Some(reg) = kq.regs.get_mut(&(-10, ident)) {
            reg.triggered = false;
            if reg.flags & EV_ONESHOT != 0 || reg.flags & EV_CLEAR != 0 {
                reg.triggered = false;
            }
        }
        write_kevent(unsafe { events.add(nout as usize * estride) }, estride, ident, filter, 0, 0, 0, udata, 0, 0);
        nout += 1;
    }
    let deadline = if nout > 0 {
        Some(std::time::Instant::now())
    } else if timeout.is_null() {
        None
    } else {
        let sec = unsafe { *timeout }.max(0) as u64;
        let nsec = unsafe { *timeout.add(1) }.clamp(0, 999_999_999) as u32;
        Some(std::time::Instant::now() + std::time::Duration::new(sec, nsec))
    };
    if nout >= nevents {
        return nout;
    }
    let ep = kq.ep;
    drop(map);
    let mut evs = Vec::with_capacity((nevents - nout) as usize);
    loop {
        let ms = match deadline {
            None => -1,
            Some(dl) => {
                let now = std::time::Instant::now();
                if now >= dl {
                    0
                } else {
                    (dl - now).as_millis().min(i32::MAX as u128).max(1) as i32
                }
            }
        };
        evs.clear();
        evs.resize_with((nevents - nout) as usize, || EpollEvent { events: 0, data: 0 });
        let n = unsafe { epoll_wait(ep, evs.as_mut_ptr(), evs.len() as i32, ms) };
        if n < 0 {
            super::abi::capture_errno();
            return if nout > 0 { nout } else { -1 };
        }
        if n == 0 {
            break;
        }
        let mut map = kqs();
        let mut emit = |map: &mut HashMap<i32, Kq>, ident: u64, filter: i16, fl: u16, ffl: u32, data: i64, udata: u64, ext0: u64, ext1: u64| {
            if nout < nevents {
                write_kevent(unsafe { events.add(nout as usize * estride) }, estride, ident, filter, fl, ffl, data, udata, ext0, ext1);
                nout += 1;
            } else if let Some(kq) = map.get_mut(&kqfd) {
                kq.pending.push_back((ident, filter, fl, ffl, data, udata, ext0, ext1));
            }
        };
        let mut seen_ports = Vec::new();
        for ev in evs.iter().take(n.max(0) as usize) {
            let data = ev.data;
            let ep_events = ev.events;
            let tag = data >> 48;
            if tag == USER_WAKE_TAG {
                let wake_fd = map.get(&kqfd).map(|kq| kq.wake_efd).unwrap_or(-1);
                if wake_fd >= 0 {
                    let mut buf = [0u8; 8];
                    unsafe { read(wake_fd, buf.as_mut_ptr(), 8) };
                }
                let triggered: Vec<(i16, u64, u64)> = map
                    .get(&kqfd)
                    .map(|kq| {
                        kq.regs
                            .iter()
                            .filter(|(_, r)| r.triggered && r.filter == -10)
                            .map(|(_, r)| (r.filter, r.ident, r.udata))
                            .collect()
                    })
                    .unwrap_or_default();
                for (filter, ident, udata) in triggered {
                    if let Some(kq) = map.get_mut(&kqfd) {
                        if let Some(reg) = kq.regs.get_mut(&(-10, ident)) {
                            reg.triggered = false;
                            if reg.flags & EV_ONESHOT != 0 {
                                kq.regs.remove(&(-10, ident));
                            }
                        }
                    }
                    emit(&mut map, ident, filter, 0, 0, 0, udata, 0, 0);
                }
                continue;
            }
            if tag == RW_FD_TAG {
                let fd = (data & 0xffff_ffff) as i32;
                let ident = fd as u64;
                if trace_kq {
                    eprintln!("kq[{kqfd}] ev rw fd={fd} ep={ep_events:#x}");
                }
                let want_read = (ep_events & (1 | 8 | 16 | 0x2000)) != 0;
                let want_write = (ep_events & (4 | 8 | 16)) != 0;
                let mut fl = 0u16;
                if ep_events & 8 != 0 { fl |= EV_ERROR; }
                if ep_events & (16 | 0x2000) != 0 { fl |= EV_EOF; }
                if want_read {
                    let hit = map.get_mut(&kqfd).and_then(|kq| {
                        let reg = kq.regs.get(&(-1, ident))?;
                        if reg.flags & EV_DISABLE != 0 { return None; }
                        let udata = reg.udata;
                        let oneshot = reg.flags & EV_ONESHOT != 0;
                        if oneshot {
                            kq.regs.remove(&(-1, ident));
                            sync_fd_epoll(kq, fd);
                        }
                        Some(udata)
                    });
                    if let Some(udata) = hit {
                        let mut avail: i32 = 0;
                        let out_data = if unsafe { ioctl(fd, FIONREAD, &mut avail as *mut i32) } == 0 && avail > 0 {
                            avail as i64
                        } else if fl & EV_EOF != 0 {
                            0
                        } else {
                            1
                        };
                        emit(&mut map, ident, -1, fl, 0, out_data, udata, 0, 0);
                    }
                }
                if want_write {
                    let hit = map.get_mut(&kqfd).and_then(|kq| {
                        let reg = kq.regs.get(&(-2, ident))?;
                        if reg.flags & EV_DISABLE != 0 { return None; }
                        let udata = reg.udata;
                        let oneshot = reg.flags & EV_ONESHOT != 0;
                        if oneshot {
                            kq.regs.remove(&(-2, ident));
                            sync_fd_epoll(kq, fd);
                        }
                        Some(udata)
                    });
                    if let Some(udata) = hit {
                        emit(&mut map, ident, -2, fl, 0, 65536, udata, 0, 0);
                    }
                }
                continue;
            }
            let filter = (data >> 48) as u16 as i16;
            let ident = data & 0xffff_ffff_ffff;
            let (udata, r_fflags, r_ext0, r_ext1, r_fd, r_oneshot) = {
                let Some(kq) = map.get(&kqfd) else { break };
                let Some(reg) = kq.regs.get(&(filter, ident)) else { continue };
                if reg.flags & EV_DISABLE != 0 {
                    continue;
                }
                (reg.udata, reg.fflags, reg.ext0, reg.ext1, reg.fd, reg.flags & EV_ONESHOT != 0)
            };
            // Both of a port's descriptors can be readable at once: that is one event.
            if filter == -8 {
                if seen_ports.contains(&ident) {
                    continue;
                }
                seen_ports.push(ident);
            }
            let mut fl = 0u16;
            if ep_events & 8 != 0 { fl |= EV_ERROR; }
            if ep_events & 16 != 0 { fl |= EV_EOF; }
            if filter == -7 && r_fd >= 0 {
                let mut buf = [0u8; 8];
                unsafe { read(r_fd, buf.as_mut_ptr(), 8) };
            }
            let mut out_fflags = 0u32;
            let mut out_data = 1i64;
            let mut out_ext0 = 0u64;
            let mut out_ext1 = 0u64;
            if filter == -8 {
                if r_fflags & 0x2 != 0 && r_ext0 != 0 && r_ext1 != 0 {
                    // MACH_RCV_MSG with caller-supplied buffer ext[0] (size ext[1]): receive directly into it.
                    drop(map);
                    let dst = r_ext0 as *mut u8;
                    let dsz = r_ext1 as u32;
                    let rc = super::ipc::mach_msg(
                        dst,
                        (r_fflags as i32) | 0x100, // MACH_RCV_TIMEOUT (non-blocking)
                        0,
                        dsz,
                        ident as u32,
                        0,
                        0,
                    );
                    if rc == 0x1000_4003 {
                        map = kqs();
                        continue;
                    }
                    map = kqs();
                    out_fflags = rc as u32;
                    out_data = 0;
                    out_ext0 = r_ext0;
                    out_ext1 = if rc == 0 {
                        unsafe { (dst.add(4) as *const u32).read_unaligned() as u64 }
                    } else {
                        0
                    };
                } else {
                    // Notification-only (or MACH_RCV_MSG with zero-sized buffer, e.g. Chromium
                    // MessagePumpKqueue peeking with MACH_RCV_LARGE): NEVER dequeue into a scratch
                    // buffer, which would silently destroy small Mach/Mojo messages!
                    drop(map);
                    let (ready, _is_set) = super::ipc::ready_mach_port(ident as u32);
                    if ready == 0 {
                        map = kqs();
                        continue;
                    }
                    map = kqs();
                    out_data = ready as i64;
                    if r_fflags & 0x2 != 0 {
                        out_fflags = 0x1000_4004; // MACH_RCV_TOO_LARGE
                    }
                }
            }
            if r_oneshot {
                if let Some(kq) = map.get_mut(&kqfd) {
                    if let Some(reg) = kq.regs.remove(&(filter, ident)) {
                        if reg.fd >= 0 {
                            let mut del_ev = EpollEvent { events: 0, data: 0 };
                            unsafe { epoll_ctl(kq.ep, 2, reg.fd, &mut del_ev) };
                            forget_local(kq.ep, filter, ident);
                            if filter == -7 {
                                unsafe { close(reg.fd) };
                            }
                        }
                    }
                }
            }
            if std::env::var_os("OBUNTU_MAC_IPC").is_some() {
                eprintln!("kqueue event filter={filter} ident={ident} flags={fl} fflags={out_fflags:#x} data={out_data}");
            }
            emit(&mut map, ident, filter, fl, out_fflags, out_data, udata, out_ext0, out_ext1);
        }
        drop(map);
        if nout > 0 {
            break;
        }
        if let Some(dl) = deadline {
            if std::time::Instant::now() >= dl {
                break;
            }
        }
    }
    if trace_all {
        let tid = unsafe { libc_gettid() };
        let comm = std::fs::read_to_string(format!("/proc/self/task/{tid}/comm")).unwrap_or_default();
        let comm = comm.trim();
        if comm.contains("IOThread") || comm.contains("DevTools") {
            eprintln!("kq[{kqfd}] EXIT {comm} ret={nout}");
        }
    } else if trace_kq && nout > 0 {
        eprintln!("kq[{kqfd}] pid={} ret={nout}", std::process::id());
    }
    nout
}

pub fn resolve(name: &str) -> Option<u64> {
    Some(match name {
        "_kqueue" => fp(kqueue as *const ()),
        "_kevent" => fp(kevent as *const ()),
        "_kevent64" => fp(kevent64 as *const ()),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_port_wakes_once_for_its_own_and_other_messages() {
        use super::super::ipc;
        assert!(ipc::ensure());
        let port = ipc::allocate(1).expect("allocate receive right");
        assert_eq!(ipc::insert_right(port, port, 20), 0); // MACH_MSG_TYPE_MAKE_SEND
        let kq = kqueue();
        let mut change = [0u8; 48];
        write_kevent(change.as_mut_ptr(), 48, port as u64, -8, EV_ADD, 0, 0, 77, 0, 0);
        assert_eq!(kevent64(kq, change.as_ptr(), 1, std::ptr::null_mut(), 0, 0, std::ptr::null()), 0);
        let send = |id: u32, bits: u32, reply: u32| {
            let mut m = [0u8; 28];
            for (at, v) in [(0, bits), (4, 28), (8, port), (12, reply), (20, id)] {
                m[at..at + 4].copy_from_slice(&u32::to_le_bytes(v));
            }
            assert_eq!(ipc::mach_msg(m.as_mut_ptr(), 1, 28, 0, 0, 0, 0), 0);
        };
        let wait = || {
            let mut out = [0u8; 48 * 4];
            let n = kevent64(kq, std::ptr::null(), 0, out.as_mut_ptr(), 4, KEVENT_FLAG_IMMEDIATE, std::ptr::null());
            (n, u64::from_le_bytes(out[0..8].try_into().unwrap()))
        };
        let get = || {
            let mut m = [0u8; 256];
            assert_eq!(ipc::mach_msg(m.as_mut_ptr(), 0x102, 0, 256, port, 0, 0), 0);
            u32::from_le_bytes(m[20..24].try_into().unwrap())
        };
        assert_eq!(wait().0, 0);
        for id in 1..=100 {
            send(id, 19, 0);
            assert_eq!((wait(), get()), ((1, port as u64), id));
            assert_eq!(wait().0, 0, "nothing left, so no event");
        }
        // One through the broker as well, while a local one waits.
        send(1, 19, 0);
        send(2, 19 | 21 << 8, port);
        send(3, 19, 0);
        for id in 1..=3 {
            assert_eq!((wait(), get()), ((1, port as u64), id));
        }
        assert_eq!(wait().0, 0);
        unsafe { close(kq) };
    }

    #[test]
    fn machport_zero_buffer_peek_does_not_eat_small_message() {
        assert!(super::super::ipc::ensure());
        let port = super::super::ipc::allocate(1).expect("allocate receive right");
        assert_eq!(super::super::ipc::insert_right(port, port, 20), 0); // MACH_MSG_TYPE_MAKE_SEND

        // Send a 36-byte small Mach message (<= 56 bytes, matching Mojo's small IPC messages).
        let mut sbuf = [0u8; 36];
        sbuf[0..4].copy_from_slice(&19u32.to_le_bytes()); // MACH_MSG_TYPE_COPY_SEND
        sbuf[4..8].copy_from_slice(&36u32.to_le_bytes());
        sbuf[8..12].copy_from_slice(&port.to_le_bytes());
        sbuf[20..24].copy_from_slice(&0x1337u32.to_le_bytes()); // msgh_id
        sbuf[24..36].copy_from_slice(b"hello_mojo!!");
        assert_eq!(super::super::ipc::mach_msg(sbuf.as_mut_ptr(), 1, 36, 0, 0, 0, 0), 0);

        let kq = kqueue();
        assert!(kq >= 0);
        // kevent64_s is 48 bytes: ident(8), filter(2), flags(2), fflags(4), data(8), udata(8), ext0(8), ext1(8)
        let mut chg = [0u8; 48];
        chg[0..8].copy_from_slice(&(port as u64).to_le_bytes());
        chg[8..10].copy_from_slice(&(-8i16).to_le_bytes()); // EVFILT_MACHPORT
        chg[10..12].copy_from_slice(&(EV_ADD | EV_ENABLE).to_le_bytes());
        chg[12..16].copy_from_slice(&0x6u32.to_le_bytes()); // MACH_RCV_MSG | MACH_RCV_LARGE, ext0=0, ext1=0
        let mut ev = [0u8; 48];
        let ts = [0i64, 50_000_000i64]; // 50ms
        let n = kevent64(kq, chg.as_ptr(), 1, ev.as_mut_ptr(), 1, 0, ts.as_ptr());
        assert_eq!(n, 1);
        let out_fflags = u32::from_le_bytes(ev[12..16].try_into().unwrap());
        let out_data = i64::from_le_bytes(ev[16..24].try_into().unwrap());
        assert_eq!(out_fflags, 0x1000_4004, "zero-buffer MACH_RCV_MSG must report MACH_RCV_TOO_LARGE");
        assert_eq!(out_data as u32, port);

        // Message must STILL be queued and receivable intact!
        let mut rbuf = [0u8; 64];
        let rc = super::super::ipc::mach_msg(rbuf.as_mut_ptr(), 0x2 | 0x100, 0, 64, port, 0, 0);
        assert_eq!(rc, 0, "small Mach message must not have been consumed by kevent64 peek");
        assert_eq!(u32::from_le_bytes(rbuf[20..24].try_into().unwrap()), 0x1337);
        assert_eq!(&rbuf[24..36], b"hello_mojo!!");

        unsafe { close(kq) };
        super::super::ipc::mod_refs(port, super::super::ipc::MACH_PORT_RIGHT_RECEIVE, -1);
    }

    #[test]
    fn machport_burst_above_unix_skb_limit_delivers_all_messages() {
        assert!(super::super::ipc::ensure());
        let port = super::super::ipc::allocate(super::super::ipc::MACH_PORT_RIGHT_RECEIVE)
            .expect("allocate receive right");
        assert_eq!(super::super::ipc::set_qlimit(port, 1024), 0);
        assert_eq!(super::super::ipc::insert_right(port, port, 20), 0); // MACH_MSG_TYPE_MAKE_SEND
        // Verify mach_port_deallocate on an extra send right preserves the receive right's notify_fd.
        assert_eq!(super::super::ipc::insert_right(port, port, 19), 0); // MACH_MSG_TYPE_COPY_SEND
        assert_eq!(super::super::ipc::deallocate(port), 0);

        let kq = kqueue();
        assert!(kq >= 0);
        let mut chg = [0u8; 48];
        chg[0..8].copy_from_slice(&(port as u64).to_le_bytes());
        chg[8..10].copy_from_slice(&(-8i16).to_le_bytes()); // EVFILT_MACHPORT
        chg[10..12].copy_from_slice(&(EV_ADD | EV_ENABLE).to_le_bytes());
        assert_eq!(kevent64(kq, chg.as_ptr(), 1, std::ptr::null_mut(), 0, 0, std::ptr::null()), 0);

        // Enqueue 500 back-to-back Mojo-style Mach messages before polling kevent64.
        // Under the old AF_UNIX stream socketpair notify_fd, each 1-byte poke charged a
        // 768-byte kernel sk_buff against net.core.wmem_default (212,992 bytes = 278 pokes),
        // silently dropping wakeups 279..500 and stranding 222 queued messages when the
        // consumer drained one message per kevent64 wakeup (Chromium MessagePumpKqueue + ChannelMac).
        const BURST: u32 = 500;
        for seq in 0..BURST {
            let mut sbuf = [0u8; 40];
            sbuf[0..4].copy_from_slice(&19u32.to_le_bytes()); // MACH_MSG_TYPE_COPY_SEND
            sbuf[4..8].copy_from_slice(&40u32.to_le_bytes());
            sbuf[8..12].copy_from_slice(&port.to_le_bytes());
            sbuf[20..24].copy_from_slice(&0x4d4f_4a4fu32.to_le_bytes()); // 'MOJO'
            sbuf[24..28].copy_from_slice(&seq.to_le_bytes());
            assert_eq!(super::super::ipc::mach_msg(sbuf.as_mut_ptr(), 1, 40, 0, 0, 0, 0), 0);
        }

        let mut ev = [0u8; 48];
        let wait_ts = [0i64, 200_000_000i64]; // 200ms
        for expected in 0..BURST {
            let n = kevent64(kq, std::ptr::null(), 0, ev.as_mut_ptr(), 1, 0, wait_ts.as_ptr());
            assert_eq!(n, 1, "kevent64 stalled at message {expected}/{BURST}");
            let out_data = i64::from_le_bytes(ev[16..24].try_into().unwrap());
            assert_eq!(out_data as u32, port);

            let mut rbuf = [0u8; 64];
            let rc = super::super::ipc::mach_msg(rbuf.as_mut_ptr(), 0x2 | 0x100, 0, 64, port, 0, 0);
            assert_eq!(rc, 0, "mach_msg recv failed at {expected}");
            let got = u32::from_le_bytes(rbuf[24..28].try_into().unwrap());
            assert_eq!(got, expected);
        }

        // Once the queue is empty, notify_fd must be atomically de-asserted (zero spurious wakeups).
        let zero_ts = [0i64, 0i64];
        let n_after = kevent64(kq, std::ptr::null(), 0, ev.as_mut_ptr(), 1, 0, zero_ts.as_ptr());
        assert_eq!(n_after, 0, "notify_fd must not remain readable after draining final message");

        unsafe { close(kq) };
        super::super::ipc::deallocate(port);
        super::super::ipc::mod_refs(port, super::super::ipc::MACH_PORT_RIGHT_RECEIVE, -1);
    }

    #[test]
    fn machport_set_burst_delivers_all_member_messages() {
        assert!(super::super::ipc::ensure());
        let pset = super::super::ipc::allocate(super::super::ipc::MACH_PORT_RIGHT_PORT_SET)
            .expect("allocate port set");
        let p1 = super::super::ipc::allocate(super::super::ipc::MACH_PORT_RIGHT_RECEIVE)
            .expect("allocate p1");
        let p2 = super::super::ipc::allocate(super::super::ipc::MACH_PORT_RIGHT_RECEIVE)
            .expect("allocate p2");
        for p in [p1, p2] {
            assert_eq!(super::super::ipc::set_qlimit(p, 1024), 0);
            assert_eq!(super::super::ipc::insert_right(p, p, 20), 0);
            assert_eq!(super::super::ipc::insert_member(p, pset), 0);
        }

        let kq = kqueue();
        assert!(kq >= 0);
        let mut chg = [0u8; 48];
        chg[0..8].copy_from_slice(&(pset as u64).to_le_bytes());
        chg[8..10].copy_from_slice(&(-8i16).to_le_bytes());
        chg[10..12].copy_from_slice(&(EV_ADD | EV_ENABLE).to_le_bytes());
        assert_eq!(kevent64(kq, chg.as_ptr(), 1, std::ptr::null_mut(), 0, 0, std::ptr::null()), 0);

        const TOTAL: u32 = 400;
        for seq in 0..TOTAL {
            let dst = if seq % 2 == 0 { p1 } else { p2 };
            let mut sbuf = [0u8; 32];
            sbuf[0..4].copy_from_slice(&19u32.to_le_bytes());
            sbuf[4..8].copy_from_slice(&32u32.to_le_bytes());
            sbuf[8..12].copy_from_slice(&dst.to_le_bytes());
            sbuf[24..28].copy_from_slice(&seq.to_le_bytes());
            assert_eq!(super::super::ipc::mach_msg(sbuf.as_mut_ptr(), 1, 32, 0, 0, 0, 0), 0);
        }

        let mut ev = [0u8; 48];
        let wait_ts = [0i64, 200_000_000i64];
        let mut seen = vec![false; TOTAL as usize];
        for i in 0..TOTAL {
            let n = kevent64(kq, std::ptr::null(), 0, ev.as_mut_ptr(), 1, 0, wait_ts.as_ptr());
            assert_eq!(n, 1, "port set kevent64 stalled at {i}/{TOTAL}");
            let ready_member = i64::from_le_bytes(ev[16..24].try_into().unwrap()) as u32;
            assert!(ready_member == p1 || ready_member == p2);

            let mut rbuf = [0u8; 64];
            let rc = super::super::ipc::mach_msg(rbuf.as_mut_ptr(), 0x2 | 0x100, 0, 64, ready_member, 0, 0);
            assert_eq!(rc, 0);
            let seq = u32::from_le_bytes(rbuf[24..28].try_into().unwrap()) as usize;
            assert!(!seen[seq]);
            seen[seq] = true;
        }
        assert!(seen.into_iter().all(|x| x));

        let zero_ts = [0i64, 0i64];
        assert_eq!(kevent64(kq, std::ptr::null(), 0, ev.as_mut_ptr(), 1, 0, zero_ts.as_ptr()), 0);

        unsafe { close(kq) };
        for p in [p1, p2] {
            super::super::ipc::deallocate(p);
            super::super::ipc::mod_refs(p, super::super::ipc::MACH_PORT_RIGHT_RECEIVE, -1);
        }
        super::super::ipc::mod_refs(pset, super::super::ipc::MACH_PORT_RIGHT_PORT_SET, -1);
    }
}
