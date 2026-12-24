//! The Process Manager: running apps by the two numbers it gives each. Those of an app here are
//! 1 and its process number; 0 and 2 are the app that asks.

use crate::running_apps::{all_records, frontmost, Record};
use obuntu_abi_foundation::support::*;
use std::collections::HashMap;
use std::ffi::c_char;

type Numbers = [u32; 2];
const DONE: i16 = 0;
const NOT_FOUND: i16 = -600;
const BAD: i16 = -50;
const OWN: Numbers = [0, 2];

fn of(pid: u32) -> Numbers {
    [1, pid]
}
fn pid_of(p: *const Numbers) -> Option<u32> {
    match *unsafe { p.as_ref() }? {
        OWN => Some(std::process::id()),
        [1, pid] => Some(pid),
        _ => None,
    }
}
fn record(p: *const Numbers) -> Option<Record> {
    let pid = pid_of(p)?;
    all_records().into_iter().find(|r| r.pid == pid)
}
fn give(out: *mut Numbers, r: Option<u32>) -> i16 {
    let Some(out) = (unsafe { out.as_mut() }) else { return BAD };
    *out = r.map_or([0, 0], of);
    if r.is_some() { DONE } else { NOT_FOUND }
}
extern "C" fn current(out: *mut Numbers) -> i16 {
    give(out, Some(std::process::id()))
}
extern "C" fn front(out: *mut Numbers) -> i16 {
    give(out, frontmost().map(|r| r.pid))
}
extern "C" fn next(p: *mut Numbers) -> i16 {
    let all = all_records();
    // From the first, if the app has none yet.
    let at = match unsafe { p.as_ref() } {
        Some([0, 0]) => 0,
        _ => match all.iter().position(|r| Some(r.pid) == pid_of(p)) {
            Some(i) => i + 1,
            None => return BAD,
        },
    };
    give(p, all.get(at).map(|r| r.pid))
}
extern "C" fn for_pid(pid: i32, out: *mut Numbers) -> i32 {
    give(out, all_records().iter().map(|r| r.pid).find(|p| *p as i32 == pid)) as i32
}
extern "C" fn pid(p: *const Numbers, out: *mut i32) -> i32 {
    match (record(p), unsafe { out.as_mut() }) {
        (Some(r), Some(out)) => {
            *out = r.pid as i32;
            DONE as i32
        }
        (None, Some(_)) => NOT_FOUND as i32,
        _ => BAD as i32,
    }
}
extern "C" fn same(a: *const Numbers, b: *const Numbers, out: *mut u8) -> i16 {
    let (Some(a), Some(b), Some(out)) = (pid_of(a), pid_of(b), unsafe { out.as_mut() }) else { return BAD };
    *out = (a == b) as u8;
    DONE
}
fn app(p: *const Numbers) -> Option<Id> {
    let r = record(p)?;
    let a = send(class("NSRunningApplication"), "runningApplicationWithProcessIdentifier:", &[r.pid as usize]);
    (!a.is_null()).then_some(a)
}
fn own() -> Id {
    crate::app::application_if_any()
}
fn is_own(p: *const Numbers) -> bool {
    pid_of(p) == Some(std::process::id())
}
extern "C" fn to_front(p: *const Numbers) -> i16 {
    pooled(|| {
        if is_own(p) {
            send(own(), "activateIgnoringOtherApps:", &[1]);
            return DONE;
        }
        const ALL_WINDOWS: usize = 1;
        match app(p) {
            Some(a) if asks(a, "activateWithOptions:", &[ALL_WINDOWS]) => DONE,
            _ => NOT_FOUND,
        }
    })
}
extern "C" fn to_front_with(p: *const Numbers, _options: u32) -> i32 {
    to_front(p) as i32
}
extern "C" fn show(p: *const Numbers, yes: u8) -> i16 {
    pooled(|| {
        let how = if yes != 0 { "unhide" } else { "hide" };
        match app(p) {
            _ if is_own(p) => {
                send(own(), &format!("{how}:"), &[0]);
                DONE
            }
            Some(a) if asks(a, how, &[]) => DONE,
            _ => NOT_FOUND,
        }
    })
}
extern "C" fn is_shown(p: *const Numbers) -> u8 {
    pooled(|| app(p).is_some_and(|a| !asks(a, "isHidden", &[])) as u8)
}
extern "C" fn end(p: *const Numbers) -> i16 {
    extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    const AT_ONCE: i32 = 9;
    match record(p) {
        Some(r) if unsafe { kill(r.pid as i32, AT_ONCE) } == 0 => DONE,
        _ => NOT_FOUND,
    }
}
extern "C" fn transform(p: *const Numbers, kind: u32) -> i32 {
    const FOREGROUND: u32 = 1;
    const BACKGROUND: u32 = 2;
    const NO_DOCK: u32 = 4;
    // The order NSApplication has them in.
    let policy = match kind {
        FOREGROUND => 0,
        NO_DOCK => 1,
        BACKGROUND => 2,
        _ => return BAD as i32,
    };
    // Only an app itself says what it is.
    if !is_own(p) {
        return BAD as i32;
    }
    crate::app::set_policy(policy);
    DONE as i32
}
extern "C" fn copy_name(p: *const Numbers, out: *mut Id) -> i32 {
    match (record(p), unsafe { out.as_mut() }) {
        (Some(r), Some(out)) => {
            *out = objc_retain(text(&r.name));
            DONE as i32
        }
        (None, Some(_)) => NOT_FOUND as i32,
        _ => BAD as i32,
    }
}
extern "C" fn copy_info(p: *const Numbers, _which: u32) -> Id {
    let Some(r) = record(p) else { return NIL };
    pooled(|| {
        let d = send(class("NSMutableDictionary"), "dictionary", &[]);
        let number = send(class("NSNumber"), "numberWithInt:", &[r.pid as usize]);
        for (k, v) in [("CFBundleIdentifier", text(&r.bundle_id)), ("BundlePath", text(&r.bundle_path)), ("CFBundleExecutable", text(&r.executable)), ("CFBundleName", text(&r.name)), ("pid", number)] {
            send(d, "setObject:forKey:", &[v as usize, text(k) as usize]);
        }
        objc_retain(d)
    })
}
/// `ProcessInfoRec`, which has its parts at every second byte.
extern "C" fn info(p: *const Numbers, out: *mut u8) -> i16 {
    const SIZE: usize = 72;
    const NAME: usize = 4;
    const NUMBERS: usize = 12;
    const KIND: usize = 20;
    const DATE: usize = 56;
    let Some(r) = record(p) else { return NOT_FOUND };
    if out.is_null() || (unsafe { (out as *const u32).read_unaligned() } as usize) < DATE + 4 {
        return BAD;
    }
    unsafe {
        let name = (out.add(NAME) as *const *mut c_char).read_unaligned();
        if !name.is_null() {
            // Its length comes first.
            const MOST: usize = 31;
            let n: Vec<u8> = r.name.chars().scan(0, |n, c| { *n += c.len_utf8(); (*n <= MOST).then_some(c) }).collect::<String>().into_bytes();
            *name = n.len() as c_char;
            std::ptr::copy_nonoverlapping(n.as_ptr(), name.add(1).cast(), n.len());
        }
        std::ptr::write_bytes(out.add(NUMBERS), 0, ((out as *const u32).read_unaligned() as usize).min(SIZE) - NUMBERS);
        (out.add(NUMBERS) as *mut Numbers).write_unaligned(of(r.pid));
        (out.add(KIND) as *mut u32).write_unaligned(u32::from_be_bytes(*b"APPL"));
        // Seconds since 1904, as it counts.
        const EPOCH: f64 = 2_082_844_800.0;
        (out.add(DATE) as *mut u32).write_unaligned((r.launched + EPOCH) as u32);
    }
    DONE
}
extern "C" fn is_daemon(yes: u8) -> i32 {
    transform(&OWN, if yes != 0 { 2 } else { 1 })
}
/// Whether an app talks to the service that knows of all apps: there is none here, so an app
/// that wants nothing to do with it has that.
extern "C" fn no_connection(_status: u64, _info: Id) -> i32 {
    DONE as i32
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    let functions: &[(&'static str, P)] = &[
        ("_GetCurrentProcess", current as P),
        ("_GetFrontProcess", front as P),
        ("_GetNextProcess", next as P),
        ("_GetProcessForPID", for_pid as P),
        ("_GetProcessPID", pid as P),
        ("_SameProcess", same as P),
        ("_SetFrontProcess", to_front as P),
        ("_SetFrontProcessWithOptions", to_front_with as P),
        ("_WakeUpProcess", to_front as P),
        ("_ShowHideProcess", show as P),
        ("_IsProcessVisible", is_shown as P),
        ("_KillProcess", end as P),
        ("_TransformProcessType", transform as P),
        ("_CopyProcessName", copy_name as P),
        ("_ProcessInformationCopyDictionary", copy_info as P),
        ("_GetProcessInformation", info as P),
        ("__SetApplicationIsDaemon", is_daemon as P),
        ("_SetApplicationIsDaemon", is_daemon as P),
        ("__LSSetApplicationLaunchServicesServerConnectionStatus", no_connection as P),
    ];
    syms.extend(functions.iter().map(|&(n, f)| (n, f as usize)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_knows_itself_and_the_others() {
        obuntu_abi_foundation::init_foundation_classes();
        let (mut a, mut n, mut yes) = ([0, 0], 0, 0);
        assert_eq!((current(&mut a), pid(&a, &mut n), n as u32), (DONE, 0, std::process::id()));
        assert_eq!((same(&a, &OWN, &mut yes), yes, pid(&[1, 1], &mut n)), (DONE, 1, NOT_FOUND as i32));
        let mut all = [0, 0];
        let mut had = false;
        while next(&mut all) == DONE {
            had |= all == a;
        }
        assert!(had);
        let mut record = [0u8; 72];
        let mut name = [0 as c_char; 32];
        record[0] = 72;
        record[4..12].copy_from_slice(&(name.as_mut_ptr() as usize).to_ne_bytes());
        assert_eq!((info(&a, record.as_mut_ptr()), &record[12..20], &record[20..24]), (DONE, &[1u32.to_ne_bytes(), std::process::id().to_ne_bytes()].concat()[..], &b"LPPA"[..]));
        let before = crate::app::application_if_any();
        assert_eq!((is_daemon(1), is_daemon(0), crate::app::application_if_any()), (0, 0, before));
        assert_eq!((transform(&[1, 1], 1), transform(&a, 9)), (BAD as i32, BAD as i32));
    }
}
