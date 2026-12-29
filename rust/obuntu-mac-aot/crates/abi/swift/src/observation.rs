//! Observation: `ObservationRegistrar` and `withObservationTracking`.
//!
//! An `@Observable` object reports every read and change of a property to its registrar.
//! While `withObservationTracking` runs its first closure, the reads on that thread are
//! collected; the second closure then runs once, before the first change to any of them.

use crate::combine::core::{lock, Closure};
use crate::metadata::{self, MetadataResponse};
use crate::rt::*;
use crate::swiftcc::SwiftFrame;
use crate::{gtype, keypath};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::sync::{Arc, Mutex, OnceLock, Weak};

/// One `withObservationTracking` waiting for its change.
struct Tracking {
    /// Gone once it has been told.
    on_change: Mutex<Option<Closure>>,
    registrars: Vec<Weak<Registrar>>,
}
/// Who waits for a change of each property, by key path identity.
#[derive(Default)]
struct Registrar {
    waiting: Mutex<HashMap<u64, Vec<Arc<Tracking>>>>,
}

/// The properties read of each registrar, by the registrar's address.
type Reads = HashMap<usize, (Arc<Registrar>, HashSet<u64>)>;

thread_local! {
    /// The reads of each `withObservationTracking` running on this thread, innermost last.
    static SCOPES: RefCell<Vec<Reads>> = const { RefCell::new(Vec::new()) };
}

fn note(reads: &mut Reads, registrar: &Arc<Registrar>, properties: impl IntoIterator<Item = u64>) {
    let entry = reads.entry(Arc::as_ptr(registrar) as usize);
    entry.or_insert_with(|| (registrar.clone(), HashSet::new())).1.extend(properties);
}

impl Registrar {
    fn will_set(&self, property: u64) {
        let waiting = lock(&self.waiting).get(&property).cloned().unwrap_or_default();
        for tracking in waiting {
            // It is told once, about whichever change comes first.
            let Some(on_change) = lock(&tracking.on_change).take() else { continue };
            for registrar in tracking.registrars.iter().filter_map(Weak::upgrade) {
                lock(&registrar.waiting).retain(|_, all| {
                    all.retain(|t| !Arc::ptr_eq(t, &tracking));
                    !all.is_empty()
                });
            }
            // No lock is held: it may read, change or track anything.
            let _ = on_change.call(&[], 0);
        }
    }
}

/// `ObservationRegistrar { extent }`: one reference to its state.
struct Types {
    descriptor: u64,
    metadata: u64,
    extent: BoxClass<Arc<Registrar>>,
}
fn types() -> &'static Types {
    static T: OnceLock<Types> = OnceLock::new();
    T.get_or_init(|| {
        let extent = BoxClass::new("ObservationRegistrar.Extent");
        let descriptor = gtype::plain_descriptor(gtype::module_descriptor("Observation"), "ObservationRegistrar", false);
        let md = crate::tuple_meta::host_struct_metadata(descriptor as *const c_void, &[], &[extent.md as usize]);
        metadata::register_mangled_type("11Observation0A9RegistrarV", md);
        Types { descriptor, metadata: md as u64, extent }
    })
}
fn registrar<'a>(at: u64) -> &'a Arc<Registrar> {
    types().extent.get(rd64(at)).unwrap_or_else(|| fatal("an ObservationRegistrar was used before it was initialized"))
}
/// `protocol Observable`, which requires nothing.
fn observable() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| {
        let (p, _) = metadata::alloc_protocol_with_requirements("Observable", &[], &[]);
        metadata::register_known_protocol("11Observation10ObservableP", p);
        p as u64
    })
}

extern "C" fn registrar_accessor(_request: usize) -> MetadataResponse {
    MetadataResponse { value: types().metadata as *const c_void, state: 0 }
}
// ObservationRegistrar(): the type is resilient, so its result is indirect
extern "C" fn body_init(f: &mut SwiftFrame) {
    wr64(f.indirect, types().extent.make(Arc::default()));
}
crate::swift_entry!(obuntu_aot_obs_init, body_init);
// access(_:keyPath:): self = &registrar, arg0 = &subject, arg1 = key path
extern "C" fn body_access(f: &mut SwiftFrame) {
    SCOPES.with_borrow_mut(|scopes| {
        if let Some(reads) = scopes.last_mut() {
            note(reads, registrar(f.self_), [keypath::identity(f.arg(1))]);
        }
    });
}
crate::swift_entry!(obuntu_aot_obs_access, body_access);
// willSet(_:keyPath:): like access
extern "C" fn body_will_set(f: &mut SwiftFrame) {
    registrar(f.self_).clone().will_set(keypath::identity(f.arg(1)));
}
crate::swift_entry!(obuntu_aot_obs_will_set, body_will_set);
// didSet(_:keyPath:): trackings were told before the change; interfaces that show the
// property read it again after it
extern "C" fn body_did_set(_f: &mut SwiftFrame) {
    crate::combine::notify_change_observer();
}
crate::swift_entry!(obuntu_aot_obs_did_set, body_did_set);
// withMutation(of:keyPath:_:): self = &registrar, arg0 = &subject, arg1 = key path,
// arg2/3 = () throws -> T, arg4 = T; indirect result
extern "C" fn body_with_mutation(f: &mut SwiftFrame) {
    // The change may let go of the object that holds the registrar.
    let registrar = registrar(f.self_).clone();
    registrar.will_set(keypath::identity(f.arg(1)));
    f.error = call(f.arg(2), f.arg(3), f.indirect, &[]).error;
    crate::combine::notify_change_observer();
}
crate::swift_entry!(obuntu_aot_obs_with_mutation, body_with_mutation);
// withObservationTracking(_:onChange:): arg0/1 = () -> T, arg2/3 = the autoclosure that
// makes the `() -> Void` to call, arg4 = T; indirect result
extern "C" fn body_with_tracking(f: &mut SwiftFrame) {
    SCOPES.with_borrow_mut(|scopes| scopes.push(Reads::new()));
    call(f.arg(0), f.arg(1), f.indirect, &[]);
    let reads = SCOPES.with_borrow_mut(|scopes| {
        let reads = scopes.pop().unwrap_or_default();
        // What an inner tracking read, the outer one read too.
        if let Some(outer) = scopes.last_mut() {
            for (registrar, properties) in reads.values() {
                note(outer, registrar, properties.iter().copied());
            }
        }
        reads
    });
    if reads.is_empty() {
        return;
    }
    let made = call(f.arg(2), f.arg(3), 0, &[]);
    let tracking = Arc::new(Tracking {
        on_change: Mutex::new(Some(Closure::owned(made.ints[0], made.ints[1]))),
        registrars: reads.values().map(|(r, _)| Arc::downgrade(r)).collect(),
    });
    for (registrar, properties) in reads.values() {
        let mut waiting = lock(&registrar.waiting);
        for &p in properties {
            waiting.entry(p).or_default().push(tracking.clone());
        }
    }
}
crate::swift_entry!(obuntu_aot_obs_with_tracking, body_with_tracking);

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    use crate::swift_entry_addr as addr;
    syms.extend([
        ("_$s11Observation10ObservableMp", observable() as usize),
        ("_$s11Observation0A9RegistrarVMa", registrar_accessor as *const () as usize),
        ("_$s11Observation0A9RegistrarVMn", types().descriptor as usize),
        ("_$s11Observation0A9RegistrarVACycfC", addr!(obuntu_aot_obs_init)),
        ("_$s11Observation0A9RegistrarV6access_7keyPathyx_s03KeyE0Cyxq_GtAA10ObservableRzr0_lF", addr!(obuntu_aot_obs_access)),
        ("_$s11Observation0A9RegistrarV7willSet_7keyPathyx_s03KeyF0Cyxq_GtAA10ObservableRzr0_lF", addr!(obuntu_aot_obs_will_set)),
        ("_$s11Observation0A9RegistrarV6didSet_7keyPathyx_s03KeyF0Cyxq_GtAA10ObservableRzr0_lF", addr!(obuntu_aot_obs_did_set)),
        (
            "_$s11Observation0A9RegistrarV12withMutation2of7keyPath_q0_x_s03KeyG0Cyxq_Gq0_yKXEtKAA10ObservableRzr1_lF",
            addr!(obuntu_aot_obs_with_mutation),
        ),
        ("_$s11Observation04withA8Tracking_8onChangexxyXE_yyYbcyXKtlF", addr!(obuntu_aot_obs_with_tracking)),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::combine::tests::{sym, Arch, BOTH};
    use crate::combine::types::swift_closure;
    use std::sync::atomic::{AtomicU64, Ordering::SeqCst};

    const TRACK: &str = "_$s11Observation04withA8Tracking_8onChangexxyXE_yyYbcyXKtlF";
    const ACCESS: &str = "_$s11Observation0A9RegistrarV6access_7keyPathyx_s03KeyE0Cyxq_GtAA10ObservableRzr0_lF";
    const MUTATE: &str = "_$s11Observation0A9RegistrarV12withMutation2of7keyPath_q0_x_s03KeyG0Cyxq_Gq0_yKXEtKAA10ObservableRzr1_lF";
    const WILL_SET: &str = "_$s11Observation0A9RegistrarV7willSet_7keyPathyx_s03KeyF0Cyxq_GtAA10ObservableRzr0_lF";

    /// Key path to the `Int` at `offset`, as each use of it in an app makes its own.
    fn path(offset: u32) -> u64 {
        let pattern = keypath::tests::pattern("10Foundation4DateV", "Si", &[Ok(3 << 24 | 0x80_0000 | offset)]);
        keypath::swift_getKeyPath(pattern, std::ptr::null()) as u64
    }
    fn new_registrar(arch: Arch) -> [u64; 1] {
        let mut r = [0];
        arch.call("_$s11Observation0A9RegistrarVACycfC", 0, r.as_mut_ptr() as u64, &[]);
        r
    }
    /// Tracks what `body` reads; the result is `body`'s and changes are counted in `told`.
    fn track(arch: Arch, told: &Arc<AtomicU64>, body: impl Fn() -> u64 + Send + Sync + 'static) -> u64 {
        let (apply, apply_ctx) = swift_closure(move |f| wr64(f.indirect, body()));
        let told = told.clone();
        let (make, make_ctx) = swift_closure(move |f| {
            let told = told.clone();
            let (g, ctx) = swift_closure(move |_| {
                told.fetch_add(1, SeqCst);
            });
            f.ret2(g, ctx);
        });
        let mut out = 0u64;
        arch.call(TRACK, 0, &raw mut out as u64, &[apply, apply_ctx, make, make_ctx, known_type("Si")]);
        release(apply_ctx);
        release(make_ctx);
        out
    }

    #[test]
    fn the_first_change_to_anything_read_is_told_once_and_before_it_happens() {
        sym(TRACK);
        for arch in BOTH {
            let (a, b) = (new_registrar(arch), new_registrar(arch));
            let (pa, pb) = (a.as_ptr() as u64, b.as_ptr() as u64);
            let told = Arc::new(AtomicU64::new(0));
            let result = track(arch, &told, move || {
                arch.call(ACCESS, pa, 0, &[0, path(16), 0]);
                arch.call(ACCESS, pb, 0, &[0, path(24), 0]);
                77
            });
            assert_eq!(result, 77, "{arch:?}");
            // Nobody read these.
            arch.call(WILL_SET, pa, 0, &[0, path(24), 0]);
            arch.call(WILL_SET, pb, 0, &[0, path(16), 0]);
            assert_eq!(told.load(SeqCst), 0);
            let seen = told.clone();
            let (change, ctx) = swift_closure(move |f| wr64(f.indirect, 100 + seen.load(SeqCst)));
            let mut out = 0u64;
            arch.call(MUTATE, pb, &raw mut out as u64, &[0, path(24), change, ctx, known_type("Si"), 0]);
            assert_eq!(out, 101, "told before the change, and its result is passed on");
            for (r, p) in [(pa, 16), (pb, 24)] {
                arch.call(WILL_SET, r, 0, &[0, path(p), 0]);
            }
            assert_eq!(told.load(SeqCst), 1, "only once");
            assert!(registrar(pa).waiting.lock().unwrap().is_empty(), "and nothing is left waiting");
            release(ctx);
            destroy(types().metadata, pa);
            destroy(types().metadata, pb);
        }
    }

    #[test]
    fn an_outer_tracking_also_waits_for_what_an_inner_one_read() {
        sym(TRACK);
        for arch in BOTH {
            let r = new_registrar(arch);
            let p = r.as_ptr() as u64;
            let (outer, inner) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
            let within = inner.clone();
            track(arch, &outer, move || {
                track(arch, &within, move || {
                    arch.call(ACCESS, p, 0, &[0, path(16), 0]);
                    1
                })
            });
            arch.call(WILL_SET, p, 0, &[0, path(16), 0]);
            assert_eq!((outer.load(SeqCst), inner.load(SeqCst)), (1, 1), "{arch:?}");
        }
    }

    #[test]
    fn a_failed_change_passes_its_error_on() {
        sym(TRACK);
        for arch in BOTH {
            let r = new_registrar(arch);
            let (change, ctx) = swift_closure(|f| f.error = 0x1230);
            let mut out = 0u64;
            let done = arch.call(MUTATE, r.as_ptr() as u64, &raw mut out as u64, &[0, path(16), change, ctx, known_type("Si"), 0]);
            assert_eq!(done.error, 0x1230, "{arch:?}");
        }
    }
}
