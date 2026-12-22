//! The Observation framework: `ObservationRegistrar` and `withObservationTracking`, a real
//! dependency tracker (every `(registrar, key path)` read while tracking arms the change
//! callback, which fires once on the first `willSet` of any of them).

#![allow(non_snake_case)]

use super::abi::{self, rd64, wr64};
use super::{metadata, stdlib};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

// ---------------------------------------------------------------- Observation framework (real dependency tracker)

struct TrackingScope {
    accessed: HashSet<(u64, u64)>, // (registrar_id, keypath_id)
}

thread_local! {
    static OBS_STACK: RefCell<Vec<TrackingScope>> = const { RefCell::new(Vec::new()) };
}

struct RegistrarState {
    watchers: HashMap<u64, Vec<Box<dyn FnOnce() + Send>>>,
}

fn registrars() -> &'static Mutex<HashMap<u64, RegistrarState>> {
    static M: OnceLock<Mutex<HashMap<u64, RegistrarState>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

static NEXT_REGISTRAR: AtomicU64 = AtomicU64::new(1);

pub fn observation_registrar_new() -> u64 {
    let id = NEXT_REGISTRAR.fetch_add(1, Ordering::Relaxed);
    registrars().lock().unwrap().insert(id, RegistrarState { watchers: HashMap::new() });
    id
}

pub fn observation_access(registrar_id: u64, keypath_id: u64) {
    OBS_STACK.with(|s| {
        if let Some(scope) = s.borrow_mut().last_mut() {
            scope.accessed.insert((registrar_id, keypath_id));
        }
    });
}

pub fn observation_will_set(registrar_id: u64, keypath_id: u64) {
    let callbacks = {
        let mut g = registrars().lock().unwrap();
        g.get_mut(&registrar_id)
            .and_then(|r| r.watchers.remove(&keypath_id))
            .unwrap_or_default()
    };
    for cb in callbacks {
        cb();
    }
    super::swiftui::schedule_recompute_all();
}

/// Real `withObservationTracking`: runs `apply()`, records every `(registrar, keyPath)`
/// accessed during `apply()`, and arms `on_change` to fire once on the first mutation
/// of any tracked property.
pub fn with_observation_tracking<R>(apply: impl FnOnce() -> R, on_change: impl FnOnce() + Send + 'static) -> R {
    OBS_STACK.with(|s| s.borrow_mut().push(TrackingScope { accessed: HashSet::new() }));
    let result = apply();
    let scope = OBS_STACK.with(|s| s.borrow_mut().pop()).unwrap();
    if !scope.accessed.is_empty() {
        let fired = Arc::new(AtomicBool::new(false));
        let cb: Arc<Mutex<Option<Box<dyn FnOnce() + Send>>>> = Arc::new(Mutex::new(Some(Box::new(on_change))));
        let mut g = registrars().lock().unwrap();
        for (reg_id, kp_id) in scope.accessed {
            let f_flag = fired.clone();
            let cb_ref = cb.clone();
            if let Some(reg) = g.get_mut(&reg_id) {
                reg.watchers.entry(kp_id).or_default().push(Box::new(move || {
                    if !f_flag.swap(true, Ordering::AcqRel) {
                        if let Some(f) = cb_ref.lock().unwrap().take() {
                            f();
                        }
                    }
                }));
            }
        }
    }
    result
}

pub fn proto_observable() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| stdlib::make_protocol("Observation", "Observable", 48, true, 0))
}
fn t_obs_registrar() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("Observation", "ObservationRegistrar", false, metadata::builtins().i64))
}

extern "C" fn ma_obs_registrar(_req: u64) -> metadata::MetadataResponse {
    metadata::MetadataResponse { value: t_obs_registrar().1, state: metadata::STATE_COMPLETE }
}

extern "C" fn body_obs_init(f: &mut abi::Frame) {
    let id = observation_registrar_new();
    if f.indirect != 0 {
        wr64(f.indirect, id);
    }
    f.ret1(id);
}
crate::swift_entry!(obuntu_obs_init, body_obs_init);

extern "C" fn body_obs_access(f: &mut abi::Frame) {
    let reg = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    let kp = super::keypath::identity(f.arg(1));
    observation_access(reg, kp);
}
crate::swift_entry!(obuntu_obs_access, body_obs_access);

extern "C" fn body_obs_willset(f: &mut abi::Frame) {
    let reg = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    let kp = super::keypath::identity(f.arg(1));
    observation_will_set(reg, kp);
}
crate::swift_entry!(obuntu_obs_willset, body_obs_willset);

/// `didSet`: `withObservationTracking` observers are armed on `willSet` (they fire before the
/// change, as in Observation); nothing registers for `didSet`, so there is nobody to tell.
extern "C" fn body_obs_didset(_f: &mut abi::Frame) {}
crate::swift_entry!(obuntu_obs_didset, body_obs_didset);

extern "C" fn body_obs_with_mutation(f: &mut abi::Frame) {
    let reg = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    let kp = super::keypath::identity(f.arg(1));
    observation_will_set(reg, kp);
    let fn_ptr = f.arg(2);
    let ctx = f.arg(3);
    if fn_ptr != 0 {
        let mut c = abi::SwiftCall {
            func: fn_ptr,
            self_: ctx,
            indirect: f.indirect,
            ..Default::default()
        };
        abi::invoke(&mut c);
        f.ret = c.ret;
        f.fret = c.fret;
        f.error = c.error;
    }
}
crate::swift_entry!(obuntu_obs_with_mutation, body_obs_with_mutation);


pub fn resolve(name: &str) -> Option<u64> {
    Some(match name {
        "_$s11Observation10ObservableMp" => proto_observable(),
        "_$s11Observation10ObservableTL" => super::desc::protocol_requirements_base(proto_observable()),
        "_$s11Observation0A9RegistrarVMa" => ma_obs_registrar as *const () as u64,
        "_$s11Observation0A9RegistrarVMn" => t_obs_registrar().0,
        "_$s11Observation0A9RegistrarVACycfC" => crate::entry_addr!(obuntu_obs_init),
        "_$s11Observation0A9RegistrarV6access_7keyPathyx_s03KeyE0Cyxq_GtAA10ObservableRzr0_lF" => crate::entry_addr!(obuntu_obs_access),
        "_$s11Observation0A9RegistrarV7willSet_7keyPathyx_s03KeyF0Cyxq_GtAA10ObservableRzr0_lF"
        | "_$s11Observation0A9RegistrarV7willSet_7keyPathyx_s03KeyE0Cyxq_GtAA10ObservableRzr0_lF" => crate::entry_addr!(obuntu_obs_willset),
        "_$s11Observation0A9RegistrarV6didSet_7keyPathyx_s03KeyF0Cyxq_GtAA10ObservableRzr0_lF"
        | "_$s11Observation0A9RegistrarV6didSet_7keyPathyx_s03KeyE0Cyxq_GtAA10ObservableRzr0_lF" => crate::entry_addr!(obuntu_obs_didset),
        "_$s11Observation0A9RegistrarV12withMutation2of7keyPath_q0_x_s03KeyG0Cyxq_Gq0_yKXEtKAA10ObservableRzr1_lF" => {
            crate::entry_addr!(obuntu_obs_with_mutation)
        }
        _ => return None,
    })
}
