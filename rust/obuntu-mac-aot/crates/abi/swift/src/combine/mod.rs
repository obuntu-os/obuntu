//! Apple's `Combine` framework.
//!
//! A real reactive engine (`core`): subscriptions with demand, values, one completion
//! (finished or failure), cancellation, and Combine's ordering rules. Every publisher type is
//! a Swift type with real metadata and a `Publisher` conformance; operators keep their
//! upstream in their value like Combine's own structs, so app-defined publishers, subscribers
//! and schedulers mix freely with ours (they are driven through their witness tables).
//! Timing operators run on the scheduler they were given: dispatch queues, run loops,
//! operation queues, or an app's own scheduler.

pub mod async_pub;
pub mod classes;
pub mod core;
pub mod kvo;
pub mod multi;
pub mod ops;
pub mod protocols;
pub mod published;
pub mod relay;
pub mod sources;
pub mod subject;
pub mod subscribers;
pub mod time;
pub mod types;

#[cfg(test)]
pub(crate) mod tests;

pub use published::{notify_change_observer, set_published_change_observer};
use std::collections::HashMap;

/// Every generic publisher and subscriber struct.
fn all_specs() -> impl Iterator<Item = &'static types::Spec> {
    [ops::SPECS, multi::SPECS, time::SPECS, sources::SPECS, kvo::SPECS, subscribers::SPECS, classes::SPECS, published::SPECS]
        .into_iter()
        .flatten()
        .copied()
}

pub fn register_combine_symbols(syms: &mut HashMap<&'static str, usize>) {
    protocols::register_symbols(syms);
    types::register_symbols(syms);
    ops::register_symbols(syms);
    multi::register_symbols(syms);
    time::register_symbols(syms);
    sources::register_symbols(syms);
    kvo::register_symbols(syms);
    classes::register_symbols(syms);
    published::register_symbols(syms);
    subscribers::register_symbols(syms);
    async_pub::register_symbols(syms);
}
