//! WebKit for Mac apps, on the user's own browser.
//!
//! - `browser` / `bidi` / `driver`: the browser process and the WebDriver BiDi connection to it;
//! - `config` / `data`: configuration, user scripts, message handlers, data stores;
//! - `view`: `WKWebView`; `page`: injected scripts and evaluation; `navigation`: loading and
//!   the navigation delegate; `ui`: dialogs, new windows and script messages; `render`: what the
//!   view shows and the input it takes;
//! - `auth`: `ASWebAuthenticationSession`.
//!
//! Delegate callbacks and completion handlers run on the app's main queue, as in WebKit.

mod auth;
mod bidi;
mod browser;
mod config;
mod data;
mod driver;
mod navigation;
mod page;
mod render;
#[cfg(test)]
mod tests;
mod ui;
mod values;
mod view;

use crate::objc::*;
use obuntu_abi_darwin::guest_call::call_c;
use obuntu_abi_darwin::sync::{dispatch_async_f, dispatch_get_main_queue};
use obuntu_abi_objc::blocks::{block_copy, block_release, host_block, BlockLiteral};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Mutex;

/// An Objective-C pointer used by closures that run on other threads.
#[derive(Clone, Copy, PartialEq)]
pub struct Obj(pub Id);
unsafe impl Send for Obj {}
unsafe impl Sync for Obj {}
impl Obj {
    /// (A method, so that closures capture the `Send` wrapper and not the pointer in it.)
    fn id(self) -> Id {
        self.0
    }
}

/// Runs `f` on the main queue inside an autorelease pool.
fn post_main(f: impl FnOnce() + Send + 'static) {
    type Job = Box<dyn FnOnce() + Send>;
    extern "C" fn run(job: *mut c_void) {
        let job = unsafe { Box::from_raw(job as *mut Job) };
        pooled(job);
    }
    let job: Box<Job> = Box::new(Box::new(f));
    dispatch_async_f(dispatch_get_main_queue(), Box::into_raw(job) as *mut c_void, run);
}

fn keep_block(b: Id) -> Id {
    if b.is_null() { b } else { block_copy(b) }
}

/// Calls a block kept with `keep_block` and lets go of it.
fn call_block(b: Obj, args: &[u64]) {
    let b = b.id();
    if b.is_null() {
        return;
    }
    let mut all = vec![b as u64];
    all.extend_from_slice(args);
    call_c(unsafe { (*(b as *const BlockLiteral)).invoke } as usize, &all);
    block_release(b);
}

/// An autoreleased block for a delegate to answer with: `f` runs for the first call only.
/// If the app drops the block without calling it, `f` runs with `default`.
fn answer_block(arity: usize, default: &'static [u64], f: impl FnOnce(&[u64]) + Send + 'static) -> Id {
    struct Answer {
        f: Mutex<Option<Box<dyn FnOnce(&[u64]) + Send>>>,
        default: &'static [u64],
    }
    impl Answer {
        fn give(&self, a: &[u64]) {
            let f = self.f.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some(f) = f {
                f(a);
            }
        }
    }
    impl Drop for Answer {
        fn drop(&mut self) {
            self.give(self.default);
        }
    }
    let a = Answer { f: Mutex::new(Some(Box::new(f))), default };
    auto(host_block(arity, move |args| a.give(args)))
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) -> Vec<&'static str> {
    data::register_symbols(syms);
    let constant = |s: &str| Box::leak(Box::new(crate::jsobjc::convert::constant_string(s) as usize)) as *const usize as usize;
    syms.insert("_WKErrorDomain", constant("WKErrorDomain"));
    syms.insert("_ASWebAuthenticationSessionErrorDomain", constant(auth::ERROR_DOMAIN));
    [data::register(), config::register(), view::register(), auth::register()].concat()
}
