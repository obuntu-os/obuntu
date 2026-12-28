//! Memory that was let go of goes back to the system. The C library keeps it for the next time,
//! and an app that has started needs little of what starting took.

use std::ffi::c_int;
use std::time::Duration;

unsafe extern "C" {
    fn mallopt(what: c_int, value: c_int) -> c_int;
    fn malloc_trim(keep: usize) -> c_int;
}

/// From before the program runs until it ends.
pub fn begin() {
    const TRIM_THRESHOLD: c_int = -1;
    const MMAP_THRESHOLD: c_int = -3;
    // Left alone, the second grows with each large block that is freed, up to 32 MB, and what is
    // smaller then leaves holes when it goes.
    const LARGE: c_int = 256 << 10;
    // SAFETY: settings of the C library.
    unsafe {
        mallopt(MMAP_THRESHOLD, LARGE);
        mallopt(TRIM_THRESHOLD, LARGE);
    }
    let _ = crate::gs_tls::spawn_named("tidy", || {
        // Soon after the start, when it has settled, and now and then.
        const FIRST: [u64; 2] = [15, 45];
        const LATER: u64 = 300;
        for wait in FIRST.into_iter().chain(std::iter::repeat(LATER)) {
            std::thread::sleep(Duration::from_secs(wait));
            // SAFETY: only what nobody has is given back.
            unsafe { malloc_trim(0) };
        }
    });
}
