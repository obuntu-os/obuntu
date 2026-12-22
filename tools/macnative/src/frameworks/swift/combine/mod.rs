//! Apple's `Combine` framework.
//!
//! A real reactive engine (`core`): subscriptions with demand, values, one completion
//! (finished or failure), cancellation, and Combine's ordering rules. Every publisher type the
//! apps use is a Swift type with real metadata and a `Publisher` conformance; operators keep
//! their upstream in their value like Combine's own structs, so app-defined publishers,
//! subscribers and schedulers mix freely with ours (they are driven through their witness
//! tables). Timing operators run on the scheduler they were given: dispatch queues, run loops,
//! operation queues, or an app's own scheduler.

pub mod classes;
pub mod core;
pub mod multi;
pub mod ops;
pub mod relay;
pub mod sources;
pub mod subscribers;
pub mod time;
pub mod types;

use super::desc;
use std::cell::Cell;

pub use classes::{desc_publisher_box, publisher_box_metadata_for};

pub fn proto_publisher() -> u64 {
    core::proto_publisher()
}
pub fn proto_cancellable() -> u64 {
    core::proto_cancellable()
}
pub fn proto_scheduler() -> u64 {
    core::proto("Scheduler")
}
pub fn proto_observable_object() -> u64 {
    core::proto("ObservableObject")
}
pub fn proto_subject() -> u64 {
    core::proto("Subject")
}
pub fn proto_observable() -> u64 {
    super::observation::proto_observable()
}

thread_local! {
    static RESOLVING: Cell<u32> = const { Cell::new(0) };
}

/// `Output` / `Failure` of a publisher type, through its conformance (0 when unknown).
pub fn resolve_publisher_assoc(ty: u64, assoc: &str) -> u64 {
    if ty == 0 || RESOLVING.with(|r| r.get()) > 4 {
        return 0;
    }
    RESOLVING.with(|r| r.set(r.get() + 1));
    let wt = core::publisher_wt(ty);
    let v = if wt == 0 {
        0
    } else if assoc == "Output" {
        core::output_of(ty, wt)
    } else if assoc == "Failure" {
        core::failure_of(ty, wt)
    } else {
        0
    };
    RESOLVING.with(|r| r.set(r.get() - 1));
    v
}

/// Registers every Combine type descriptor up front, so mangled names find them.
pub fn ensure() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        for spec in ops::all_specs() {
            types::descriptor(spec);
        }
    });
}

const PROTOCOLS: &[(&str, &str)] = &[
    ("_$s7Combine9Publisher", "Publisher"),
    ("_$s7Combine10Subscriber", "Subscriber"),
    ("_$s7Combine12Subscription", "Subscription"),
    ("_$s7Combine11Cancellable", "Cancellable"),
    ("_$s7Combine9Scheduler", "Scheduler"),
    ("_$s7Combine16ObservableObject", "ObservableObject"),
    ("_$s7Combine7Subject", "Subject"),
    ("_$s7Combine20ConnectablePublisher", "ConnectablePublisher"),
    ("_$s7Combine06CustomA21IdentifierConvertible", "CustomCombineIdentifierConvertible"),
    ("_$s7Combine32SchedulerTimeIntervalConvertible", "SchedulerTimeIntervalConvertible"),
    ("_$s7Combine15TopLevelEncoder", "TopLevelEncoder"),
    ("_$s7Combine15TopLevelDecoder", "TopLevelDecoder"),
];

pub fn resolve(name: &str) -> Option<u64> {
    for (stem, proto) in PROTOCOLS {
        if let Some(rest) = name.strip_prefix(stem) {
            match rest {
                "Mp" => return Some(core::proto(proto)),
                "TL" => return Some(desc::protocol_requirements_base(core::proto(proto))),
                _ => {}
            }
        }
    }
    types::resolve(name)
        .or_else(|| ops::resolve(name))
        .or_else(|| multi::resolve(name))
        .or_else(|| time::resolve(name))
        .or_else(|| sources::resolve(name))
        .or_else(|| classes::resolve(name))
        .or_else(|| subscribers::resolve(name))
        .or_else(|| super::observation::resolve(name))
}


#[cfg(test)]
mod layout_tests {
    use super::super::{metadata, stdlib};

    #[test]
    fn optional_any_tuple_layout_matches_swift() {
        let any = metadata::any_metadata();
        assert_eq!(metadata::size_of(any), 32);
        let opt_any = stdlib::md_optional(any);
        assert_eq!(metadata::size_of(opt_any), 32, "Optional<Any> uses the type word's spare values");
        let t = metadata::tuple_metadata(&[opt_any, any], 0);
        assert_eq!(metadata::size_of(t), 64);
        let opt_t = stdlib::md_optional(t);
        assert_eq!(metadata::size_of(opt_t), 64);
    }
}
