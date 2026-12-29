//! Mach exception-port registrations: `{task,thread,host}_{get,set,swap}_exception_ports`.
//!
//! Each target (task, thread or host port) has one registration per exception type: the
//! handler port, behavior and thread-state flavor. `get` reports them the way XNU does:
//! exception types sharing an identical registration are folded into one entry with their
//! mask bits OR-ed, limited to the caller's array capacity. Crash reporters (Crashpad,
//! Breakpad, PLCrashReporter) install and read these back, and restore them on shutdown.

use std::collections::HashMap;
use std::ffi::c_int;
use std::sync::{Mutex, OnceLock};

const KERN_SUCCESS: c_int = 0;
const KERN_INVALID_ARGUMENT: c_int = 4;
/// `EXC_TYPES_COUNT`: exception types are 1..=14 (`EXC_BAD_ACCESS` .. `EXC_GUARD`/`EXC_CORPSE_NOTIFY`).
const EXC_TYPES_COUNT: u32 = 14;
const MACH_PORT_NULL: u32 = 0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Registration {
    port: u32,
    behavior: c_int,
    flavor: c_int,
}

const NONE: Registration = Registration { port: MACH_PORT_NULL, behavior: 0, flavor: 0 };

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Target {
    Task(u32),
    Thread(u32),
    Host(u32),
}

fn table() -> &'static Mutex<HashMap<Target, [Registration; EXC_TYPES_COUNT as usize + 1]>> {
    static T: OnceLock<Mutex<HashMap<Target, [Registration; EXC_TYPES_COUNT as usize + 1]>>> = OnceLock::new();
    T.get_or_init(|| Mutex::new(HashMap::new()))
}

fn valid_mask(mask: u32) -> bool {
    // Bit 0 is unused; bits above EXC_TYPES_COUNT are not exception types.
    mask & 1 == 0 && mask >> (EXC_TYPES_COUNT + 1) == 0
}

fn set(target: Target, mask: u32, port: u32, behavior: c_int, flavor: c_int) -> c_int {
    if !valid_mask(mask) {
        return KERN_INVALID_ARGUMENT;
    }
    let mut t = table().lock().unwrap();
    let regs = t.entry(target).or_insert([NONE; EXC_TYPES_COUNT as usize + 1]);
    for exc in 1..=EXC_TYPES_COUNT {
        if mask & (1 << exc) != 0 {
            regs[exc as usize] = Registration { port, behavior, flavor };
        }
    }
    KERN_SUCCESS
}

/// Writes the folded registrations for `mask` into the caller's arrays.
///
/// # Safety
/// The arrays must hold `*count` entries (`count` is in/out).
unsafe fn get(
    target: Target,
    mask: u32,
    masks: *mut u32,
    count: *mut u32,
    handlers: *mut u32,
    behaviors: *mut c_int,
    flavors: *mut c_int,
) -> c_int {
    if !valid_mask(mask) || count.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    let capacity = unsafe { *count } as usize;
    let regs = table().lock().unwrap().get(&target).copied().unwrap_or([NONE; EXC_TYPES_COUNT as usize + 1]);
    let mut out: Vec<(u32, Registration)> = Vec::new();
    for exc in 1..=EXC_TYPES_COUNT {
        if mask & (1 << exc) == 0 {
            continue;
        }
        let r = regs[exc as usize];
        if let Some(e) = out.iter_mut().find(|(_, reg)| *reg == r) {
            e.0 |= 1 << exc;
        } else if out.len() < capacity {
            out.push((1 << exc, r));
        }
    }
    for (i, (m, r)) in out.iter().enumerate() {
        unsafe {
            if !masks.is_null() {
                *masks.add(i) = *m;
            }
            if !handlers.is_null() {
                *handlers.add(i) = r.port;
            }
            if !behaviors.is_null() {
                *behaviors.add(i) = r.behavior;
            }
            if !flavors.is_null() {
                *flavors.add(i) = r.flavor;
            }
        }
    }
    unsafe { *count = out.len() as u32 };
    KERN_SUCCESS
}

macro_rules! exception_port_api {
    ($get:ident, $set:ident, $swap:ident, $variant:ident) => {
        pub extern "C" fn $set(target: u32, mask: u32, port: u32, behavior: c_int, flavor: c_int) -> c_int {
            set(Target::$variant(target), mask, port, behavior, flavor)
        }

        pub extern "C" fn $get(
            target: u32,
            mask: u32,
            masks: *mut u32,
            count: *mut u32,
            handlers: *mut u32,
            behaviors: *mut c_int,
            flavors: *mut c_int,
        ) -> c_int {
            unsafe { get(Target::$variant(target), mask, masks, count, handlers, behaviors, flavors) }
        }

        /// Atomically reports the previous registrations for `mask` and installs the new one.
        #[allow(clippy::too_many_arguments)]
        pub extern "C" fn $swap(
            target: u32,
            mask: u32,
            port: u32,
            behavior: c_int,
            flavor: c_int,
            masks: *mut u32,
            count: *mut u32,
            handlers: *mut u32,
            behaviors: *mut c_int,
            flavors: *mut c_int,
        ) -> c_int {
            let rc = unsafe { get(Target::$variant(target), mask, masks, count, handlers, behaviors, flavors) };
            if rc != KERN_SUCCESS {
                return rc;
            }
            set(Target::$variant(target), mask, port, behavior, flavor)
        }
    };
}

exception_port_api!(task_get_exception_ports, task_set_exception_ports, task_swap_exception_ports, Task);
exception_port_api!(thread_get_exception_ports, thread_set_exception_ports, thread_swap_exception_ports, Thread);
exception_port_api!(host_get_exception_ports, host_set_exception_ports, host_swap_exception_ports, Host);

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    let entries: &[(&'static str, usize)] = &[
        ("_task_get_exception_ports", task_get_exception_ports as *const () as usize),
        ("_task_set_exception_ports", task_set_exception_ports as *const () as usize),
        ("_task_swap_exception_ports", task_swap_exception_ports as *const () as usize),
        ("_thread_get_exception_ports", thread_get_exception_ports as *const () as usize),
        ("_thread_set_exception_ports", thread_set_exception_ports as *const () as usize),
        ("_thread_swap_exception_ports", thread_swap_exception_ports as *const () as usize),
        ("_host_get_exception_ports", host_get_exception_ports as *const () as usize),
        ("_host_set_exception_ports", host_set_exception_ports as *const () as usize),
        ("_host_swap_exception_ports", host_swap_exception_ports as *const () as usize),
    ];
    for &(name, addr) in entries {
        syms.insert(name, addr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXC_MASK_BAD_ACCESS: u32 = 1 << 1;
    const EXC_MASK_BAD_INSTRUCTION: u32 = 1 << 2;
    const EXC_MASK_CRASH: u32 = 1 << 10;

    #[test]
    fn registrations_are_folded_and_swapped_like_xnu() {
        let task = 0x7a5c;
        let mask = EXC_MASK_BAD_ACCESS | EXC_MASK_BAD_INSTRUCTION | EXC_MASK_CRASH;
        assert_eq!(task_set_exception_ports(task, EXC_MASK_BAD_ACCESS | EXC_MASK_BAD_INSTRUCTION, 77, 3, 7), 0);

        let (mut masks, mut handlers, mut behaviors, mut flavors) = ([0u32; 14], [0u32; 14], [0i32; 14], [0i32; 14]);
        let mut count = 14u32;
        let rc = task_get_exception_ports(task, mask, masks.as_mut_ptr(), &mut count, handlers.as_mut_ptr(), behaviors.as_mut_ptr(), flavors.as_mut_ptr());
        assert_eq!(rc, 0);
        assert_eq!(count, 2, "one shared registration plus the unset EXC_CRASH");
        assert_eq!((masks[0], handlers[0], behaviors[0], flavors[0]), (EXC_MASK_BAD_ACCESS | EXC_MASK_BAD_INSTRUCTION, 77, 3, 7));
        assert_eq!((masks[1], handlers[1]), (EXC_MASK_CRASH, 0));

        // Swap returns the old registrations and installs the new handler.
        let mut count = 14u32;
        let rc = task_swap_exception_ports(task, EXC_MASK_BAD_ACCESS, 99, 1, 0, masks.as_mut_ptr(), &mut count, handlers.as_mut_ptr(), behaviors.as_mut_ptr(), flavors.as_mut_ptr());
        assert_eq!((rc, count, handlers[0]), (0, 1, 77));
        let mut count = 1u32;
        task_get_exception_ports(task, EXC_MASK_BAD_ACCESS, masks.as_mut_ptr(), &mut count, handlers.as_mut_ptr(), behaviors.as_mut_ptr(), flavors.as_mut_ptr());
        assert_eq!((count, handlers[0]), (1, 99));

        // Targets are independent and bad masks are rejected.
        let mut count = 14u32;
        thread_get_exception_ports(task, EXC_MASK_BAD_ACCESS, masks.as_mut_ptr(), &mut count, handlers.as_mut_ptr(), behaviors.as_mut_ptr(), flavors.as_mut_ptr());
        assert_eq!((count, handlers[0]), (1, 0));
        assert_eq!(host_set_exception_ports(1, 1, 5, 1, 0), KERN_INVALID_ARGUMENT);
        assert_eq!(host_set_exception_ports(1, 1 << 20, 5, 1, 0), KERN_INVALID_ARGUMENT);
    }
}
