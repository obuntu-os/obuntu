//! ScreenCaptureKit and the older functions of Quartz that see the screen, on the desktop's own
//! dialog for sharing it: the person chooses what an app sees, and it sees only that.
//!
//! Not provided: the microphone with a picture, leaving windows out of
//! a screen (the desktop gives all of it), and the windows of other apps in a list.

mod compose;
mod kit;
mod portal;
mod quartz;
mod sound;
mod source;
#[cfg(test)]
mod tests;

use std::collections::HashMap;

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    kit::register(syms);
    quartz::register(syms);
}
