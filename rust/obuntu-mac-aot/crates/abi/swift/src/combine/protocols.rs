//! Combine's protocols: their requirements in witness-table order (base protocols first,
//! since compiled code reads those tables by position), associated conformances and dispatch
//! thunks.

use crate::metadata::*;
use crate::rt::*;
use std::collections::HashMap;
use std::sync::OnceLock;

/// `(descriptor symbol, kind, the thunk's witness table argument or -1)`.
type Requirement = (&'static str, u32, i32);
const BASE: u32 = REQ_BASE_PROTOCOL;
const TYPE: u32 = REQ_ASSOCIATED_TYPE;
const CONFORMS: u32 = REQ_ASSOCIATED_CONFORMANCE;
const METHOD: u32 = REQ_METHOD | REQ_INSTANCE;
const STATIC: u32 = REQ_METHOD;
const GETTER: u32 = REQ_GETTER | REQ_INSTANCE;

struct Protocol {
    name: &'static str,
    /// Mangled name without the `_$s` prefix and `P` suffix.
    stem: &'static str,
    class_bound: bool,
    associated: &'static [&'static str],
    requirements: &'static [Requirement],
}

pub const PUB_OUTPUT: &str = "_$s6Output7Combine9PublisherPTl";
pub const PUB_FAILURE: &str = "_$s7Failure7Combine9PublisherPTl";
pub const PUB_FAILURE_ERROR: &str = "_$s7Combine9PublisherP7FailureAC_s5ErrorTn";
pub const PUB_RECEIVE: &str = "_$s7Combine9PublisherP7receive10subscriberyqd___tAA10SubscriberRd__7FailureQyd__AGRtz5InputQyd__6OutputRtzlFTq";
pub const SUB_INPUT: &str = "_$s5Input7Combine10SubscriberPTl";
pub const SUB_FAILURE: &str = "_$s7Failure7Combine10SubscriberPTl";
pub const SUB_FAILURE_ERROR: &str = "_$s7Combine10SubscriberP7FailureAC_s5ErrorTn";
pub const SUB_BASE_ID: &str = "_$s7Combine10SubscriberPAA06CustomA21IdentifierConvertibleTb";
pub const SUB_RECEIVE_SUBSCRIPTION: &str = "_$s7Combine10SubscriberP7receive12subscriptionyAA12Subscription_p_tFTq";
pub const SUB_RECEIVE: &str = "_$s7Combine10SubscriberP7receiveyAA11SubscribersO6DemandV5InputQzFTq";
pub const SUB_RECEIVE_COMPLETION: &str = "_$s7Combine10SubscriberP7receive10completionyAA11SubscribersO10CompletionOy_7FailureQzG_tFTq";
pub const SUBSCRIPTION_BASE_CANCELLABLE: &str = "_$s7Combine12SubscriptionPAA11CancellableTb";
pub const SUBSCRIPTION_BASE_ID: &str = "_$s7Combine12SubscriptionPAA06CustomA21IdentifierConvertibleTb";
pub const SUBSCRIPTION_REQUEST: &str = "_$s7Combine12SubscriptionP7requestyyAA11SubscribersO6DemandVFTq";
pub const CANCELLABLE_CANCEL: &str = "_$s7Combine11CancellableP6cancelyyFTq";
pub const ID_GET: &str = "_$s7Combine06CustomA21IdentifierConvertibleP07combineC0AA0aC0VvgTq";
pub const SUBJECT_BASE_PUBLISHER: &str = "_$s7Combine7SubjectPAA9PublisherTb";
pub const SUBJECT_SEND: &str = "_$s7Combine7SubjectP4sendyy6OutputQzFTq";
pub const SUBJECT_SEND_COMPLETION: &str = "_$s7Combine7SubjectP4send10completionyAA11SubscribersO10CompletionOy_7FailureQzG_tFTq";
pub const SUBJECT_SEND_SUBSCRIPTION: &str = "_$s7Combine7SubjectP4send12subscriptionyAA12Subscription_p_tFTq";
pub const CONNECTABLE_BASE_PUBLISHER: &str = "_$s7Combine20ConnectablePublisherPAA0C0Tb";
pub const CONNECT: &str = "_$s7Combine20ConnectablePublisherP7connectAA11Cancellable_pyFTq";
pub const SCHED_TIME: &str = "_$s17SchedulerTimeType7Combine0A0PTl";
pub const SCHED_OPTIONS: &str = "_$s16SchedulerOptions7Combine0A0PTl";
pub const SCHED_TIME_STRIDEABLE: &str = "_$s7Combine9SchedulerP0B8TimeTypeAC_SxTn";
pub const SCHED_STRIDE_CONVERTIBLE: &str = "_$s7Combine9SchedulerP0B8TimeTypeAC_6StrideSxAA0bC19IntervalConvertibleTn";
pub const SCHED_NOW: &str = "_$s7Combine9SchedulerP3now0B8TimeTypeQzvgTq";
pub const SCHED_MIN_TOLERANCE: &str = "_$s7Combine9SchedulerP16minimumTolerance0B8TimeType_6StrideQZvgTq";
pub const SCHED_RUN: &str = "_$s7Combine9SchedulerP8schedule7options_y0B7OptionsQzSg_yyctFTq";
pub const SCHED_AFTER: &str = "_$s7Combine9SchedulerP8schedule5after9tolerance7options_y0B8TimeTypeQz_AH_6StrideQZ0B7OptionsQzSgyyctFTq";
pub const SCHED_REPEAT: &str = "_$s7Combine9SchedulerP8schedule5after8interval9tolerance7options_AA11Cancellable_p0B8TimeTypeQz_AJ_6StrideQZAM0B7OptionsQzSgyyctFTq";
pub const INTERVAL_SECONDS: &str = "_$s7Combine32SchedulerTimeIntervalConvertibleP7secondsyxSdFZTq";
pub const WILL_CHANGE_TYPE: &str = "_$s25ObjectWillChangePublisher7Combine010ObservableA0PTl";
pub const WILL_CHANGE_CONFORMS: &str = "_$s7Combine16ObservableObjectP0C19WillChangePublisherAC_AA0F0Tn";
pub const WILL_CHANGE_GET: &str = "_$s7Combine16ObservableObjectP16objectWillChange0ceF9PublisherQzvgTq";

static PROTOCOLS: &[Protocol] = &[
    Protocol {
        name: "Publisher",
        stem: "7Combine9Publisher",
        class_bound: false,
        associated: &["Output", "Failure"],
        requirements: &[(PUB_OUTPUT, TYPE, -1), (PUB_FAILURE, TYPE, -1), (PUB_FAILURE_ERROR, CONFORMS, -1), (PUB_RECEIVE, METHOD, 4)],
    },
    Protocol {
        name: "Subscriber",
        stem: "7Combine10Subscriber",
        class_bound: false,
        associated: &["Input", "Failure"],
        requirements: &[
            (SUB_BASE_ID, BASE, -1),
            (SUB_INPUT, TYPE, -1),
            (SUB_FAILURE, TYPE, -1),
            (SUB_FAILURE_ERROR, CONFORMS, -1),
            (SUB_RECEIVE_SUBSCRIPTION, METHOD, 2),
            (SUB_RECEIVE, METHOD, 2),
            (SUB_RECEIVE_COMPLETION, METHOD, 2),
        ],
    },
    Protocol {
        name: "Subscription",
        stem: "7Combine12Subscription",
        class_bound: false,
        associated: &[],
        requirements: &[(SUBSCRIPTION_BASE_CANCELLABLE, BASE, -1), (SUBSCRIPTION_BASE_ID, BASE, -1), (SUBSCRIPTION_REQUEST, METHOD, 2)],
    },
    Protocol {
        name: "Cancellable",
        stem: "7Combine11Cancellable",
        class_bound: false,
        associated: &[],
        requirements: &[(CANCELLABLE_CANCEL, METHOD, 1)],
    },
    Protocol {
        name: "CustomCombineIdentifierConvertible",
        stem: "7Combine06CustomA21IdentifierConvertible",
        class_bound: false,
        associated: &[],
        requirements: &[(ID_GET, GETTER, 1)],
    },
    Protocol {
        name: "Subject",
        stem: "7Combine7Subject",
        class_bound: true,
        associated: &[],
        requirements: &[
            (SUBJECT_BASE_PUBLISHER, BASE, -1),
            (SUBJECT_SEND, METHOD, 2),
            (SUBJECT_SEND_COMPLETION, METHOD, 2),
            (SUBJECT_SEND_SUBSCRIPTION, METHOD, 2),
        ],
    },
    Protocol {
        name: "ConnectablePublisher",
        stem: "7Combine20ConnectablePublisher",
        class_bound: false,
        associated: &[],
        requirements: &[(CONNECTABLE_BASE_PUBLISHER, BASE, -1), (CONNECT, METHOD, 1)],
    },
    Protocol {
        name: "Scheduler",
        stem: "7Combine9Scheduler",
        class_bound: false,
        associated: &["SchedulerTimeType", "SchedulerOptions"],
        requirements: &[
            (SCHED_TIME, TYPE, -1),
            (SCHED_OPTIONS, TYPE, -1),
            (SCHED_TIME_STRIDEABLE, CONFORMS, -1),
            (SCHED_STRIDE_CONVERTIBLE, CONFORMS, -1),
            (SCHED_NOW, GETTER, 1),
            (SCHED_MIN_TOLERANCE, GETTER, 1),
            (SCHED_RUN, METHOD, 4),
            (SCHED_AFTER, METHOD, 6),
            (SCHED_REPEAT, METHOD, 7),
        ],
    },
    Protocol {
        name: "SchedulerTimeIntervalConvertible",
        stem: "7Combine32SchedulerTimeIntervalConvertible",
        class_bound: false,
        associated: &[],
        requirements: &[
            ("_$s7Combine32SchedulerTimeIntervalConvertibleP7secondsyxSiFZTq", STATIC, 2),
            (INTERVAL_SECONDS, STATIC, 1),
            ("_$s7Combine32SchedulerTimeIntervalConvertibleP12millisecondsyxSiFZTq", STATIC, 2),
            ("_$s7Combine32SchedulerTimeIntervalConvertibleP12microsecondsyxSiFZTq", STATIC, 2),
            ("_$s7Combine32SchedulerTimeIntervalConvertibleP11nanosecondsyxSiFZTq", STATIC, 2),
        ],
    },
    Protocol {
        name: "ObservableObject",
        stem: "7Combine16ObservableObject",
        class_bound: true,
        associated: &["ObjectWillChangePublisher"],
        requirements: &[(WILL_CHANGE_TYPE, TYPE, -1), (WILL_CHANGE_CONFORMS, CONFORMS, -1), (WILL_CHANGE_GET, GETTER, 1)],
    },
    Protocol {
        name: "TopLevelEncoder",
        stem: "7Combine15TopLevelEncoder",
        class_bound: false,
        associated: &["Output"],
        requirements: &[
            ("_$s6Output7Combine15TopLevelEncoderPTl", TYPE, -1),
            ("_$s7Combine15TopLevelEncoderP6encodey6OutputQzqd__KSERd__lFTq", METHOD, 4),
        ],
    },
    Protocol {
        name: "TopLevelDecoder",
        stem: "7Combine15TopLevelDecoder",
        class_bound: false,
        associated: &["Input"],
        requirements: &[
            ("_$s5Input7Combine15TopLevelDecoderPTl", TYPE, -1),
            ("_$s7Combine15TopLevelDecoderP6decode_4fromqd__qd__m_5InputQztKSeRd__lFTq", METHOD, 5),
        ],
    },
];

struct Table {
    protocols: HashMap<&'static str, u64>,
    /// Requirement symbol → (its descriptor, protocol, slot).
    requirements: HashMap<&'static str, (u64, u64, usize)>,
}

fn table() -> &'static Table {
    static T: OnceLock<Table> = OnceLock::new();
    T.get_or_init(|| {
        let mut t = Table { protocols: HashMap::new(), requirements: HashMap::new() };
        for p in PROTOCOLS {
            let reqs: Vec<(u32, usize)> = p.requirements.iter().map(|r| (r.1, 0)).collect();
            let (proto, addresses) = alloc_protocol_with_requirements(p.name, &reqs, p.associated);
            if p.class_bound {
                wr32(proto as u64, rd32(proto as u64) & !(1 << 16));
            }
            // Names in type manglings are spelled without word substitutions.
            let key = format!("7Combine{}{}P", p.name.len(), p.name);
            register_known_protocol(&key, proto);
            t.protocols.insert(p.name, proto as u64);
            for (i, (r, &a)) in p.requirements.iter().zip(&addresses).enumerate() {
                t.requirements.insert(r.0, (a as u64, proto as u64, i + 1));
            }
        }
        for (sym, target) in [
            (PUB_FAILURE_ERROR, known_protocol("s5ErrorP")),
            (SUB_FAILURE_ERROR, known_protocol("s5ErrorP")),
            (SCHED_TIME_STRIDEABLE, known_protocol("Sx")),
            (SCHED_STRIDE_CONVERTIBLE, t.protocols["SchedulerTimeIntervalConvertible"]),
            (WILL_CHANGE_CONFORMS, t.protocols["Publisher"]),
        ] {
            set_associated_conformance_protocol(t.requirements[sym].0 as usize, target as *const ProtocolDescriptor);
        }
        t
    })
}

pub fn proto(name: &str) -> u64 {
    table().protocols[name]
}
pub fn proto_publisher() -> u64 {
    proto("Publisher")
}
pub fn proto_subscriber() -> u64 {
    proto("Subscriber")
}
pub fn proto_subscription() -> u64 {
    proto("Subscription")
}
pub fn proto_cancellable() -> u64 {
    proto("Cancellable")
}
pub fn proto_scheduler() -> u64 {
    proto("Scheduler")
}

/// Slot of requirement `sym` in its protocol's witness tables.
pub fn slot(sym: &str) -> usize {
    table().requirements[sym].2
}

/// The witness for requirement `sym` in table `wt`.
pub fn witness(wt: u64, sym: &str) -> u64 {
    let w = if wt == 0 { 0 } else { rd64(wt + 8 * slot(sym) as u64) };
    if w < 0x1000 {
        fatal(&format!("witness table {wt:#x} does not implement {sym}"));
    }
    w
}

/// Associated type `sym` of `ty`, whose conformance is `wt`; `requirement` and its protocol
/// may be any the runtime defines.
fn associated_type(ty: u64, wt: u64, requirement: u64, first: u64) -> u64 {
    if ty == 0 || wt == 0 {
        return 0;
    }
    swift_getAssociatedTypeWitness(0, wt as _, ty as _, (first - 8) as _, requirement as _).value as u64
}
pub fn assoc(ty: u64, wt: u64, sym: &str) -> u64 {
    let (requirement, _, slot) = table().requirements[sym];
    associated_type(ty, wt, requirement, requirement - 8 * (slot as u64 - 1))
}
/// Witness table of the associated conformance `sym`, for its associated type `of`.
pub fn assoc_conformance(ty: u64, wt: u64, of: u64, sym: &str) -> u64 {
    let (requirement, _, slot) = table().requirements[sym];
    let base = requirement - 8 * slot as u64;
    swift_getAssociatedConformanceWitness(wt as _, ty as _, of as _, base as _, requirement as _) as u64
}

pub fn publisher_wt(ty: u64) -> u64 {
    match conforms(ty, proto_publisher()) {
        0 => fatal(&format!("{} is not a Publisher", type_name(ty))),
        wt => wt,
    }
}
pub fn output_of(ty: u64) -> u64 {
    assoc(ty, publisher_wt(ty), PUB_OUTPUT)
}
pub fn failure_of(ty: u64) -> u64 {
    assoc(ty, publisher_wt(ty), PUB_FAILURE)
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let t = table();
    let mut add = |name: String, v: u64| {
        syms.insert(Box::leak(name.into_boxed_str()), v as usize);
    };
    for p in PROTOCOLS {
        add(format!("_$s{}Mp", p.stem), t.protocols[p.name]);
        add(format!("_$s{}TL", p.stem), t.requirements[p.requirements[0].0].0 - 8);
        for &(sym, _, argument) in p.requirements {
            let (descriptor, _, slot) = t.requirements[sym];
            add(sym.to_owned(), descriptor);
            if argument >= 0 {
                let thunk = crate::dispatch_thunks::thunk(argument as usize, slot);
                add(format!("{}Tj", sym.strip_suffix("Tq").unwrap()), thunk as u64);
            }
        }
    }
}
