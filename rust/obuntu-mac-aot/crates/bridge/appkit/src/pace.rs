//! How long the app's loop may sleep. What it waits for wakes it: the desktop, ports, timers and
//! new pictures of its helpers. While something moves it goes at the pace of a screen.

use crate::window::windows;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

const FRAME: i32 = 8;
/// While something was going on just now.
const LIVELY: i32 = 16;
/// Nothing is: this is for what tells nobody.
const STILL: i32 = 100;
const JUST_NOW: u64 = 300;

fn now() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64 + JUST_NOW
}
static LAST: AtomicU64 = AtomicU64::new(0);
/// Something happened: input, or a window that was drawn.
pub(crate) fn lively() {
    LAST.store(now(), Ordering::Release);
}
/// How many milliseconds there may be until the loop goes round again.
pub(crate) fn rest() -> i32 {
    let moves = crate::animation::is_moving() || obuntu_bridge_cg::ca_show::is_moving() || crate::input::is_key_held();
    if moves || windows().lock().is_ok_and(|w| w.values().any(|w| w.live_resize)) {
        FRAME
    } else if now() - LAST.load(Ordering::Acquire) < JUST_NOW {
        LIVELY
    } else {
        STILL
    }
}
/// What ends its sleep besides the run loop's own sources.
fn descriptors() -> Vec<i32> {
    let own = windows().lock().map(|all| all.values().filter_map(|w| Some(w.wayland.as_ref()?.descriptor())).collect::<Vec<_>>());
    own.unwrap_or_default().into_iter().chain(obuntu_bridge_cg::ca_context::new_pictures()).collect()
}
pub(crate) fn begin() {
    obuntu_abi_darwin::runloop::wait_also_for(descriptors);
}

#[cfg(test)]
mod tests {
    #[test]
    fn it_sleeps_longer_when_nothing_happens() {
        let _l = crate::KEY_WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        super::lively();
        assert!(super::rest() <= super::LIVELY);
        std::thread::sleep(std::time::Duration::from_millis(super::JUST_NOW + 50));
        // Another test may be moving something.
        assert!(super::rest() == super::STILL || crate::animation::is_moving() || obuntu_bridge_cg::ca_show::is_moving());
    }
}
