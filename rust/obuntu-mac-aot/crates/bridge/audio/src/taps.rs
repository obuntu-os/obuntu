//! Additional CoreAudio / AudioToolbox entry points: `AudioHardwareUnload`,
//! `AudioComponentInstantiate`, and `AUEventListener*` / `AUListenerDispose` /
//! `AUParameterListenerNotify`.
//!
//! Note: `AudioHardwareCreateProcessTap` / `CATapDescription` are intentionally left
//! unresolved so apps weak-importing macOS 14.2+ Process Taps cleanly fall back to
//! normal PipeWire capture devices rather than getting a non-streaming handle.

use crate::types::OSStatus;
use obuntu_abi_objc::blocks::{block_copy, block_release};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};

pub unsafe extern "C" fn AudioHardwareUnload() -> OSStatus {
    0
}

pub unsafe extern "C" fn AudioComponentInstantiate(
    in_component: u64,
    _in_options: u32,
    in_completion_handler: *mut c_void,
) {
    let mut inst: u64 = 0;
    let st = crate::unit::AudioComponentInstanceNew(in_component, &mut inst);
    if !in_completion_handler.is_null() {
        let blk = block_copy(in_completion_handler);
        let invoke = *((blk as *const usize).add(2));
        if invoke >= 0x1000 {
            obuntu_abi_darwin::guest_call::call_c(invoke, &[blk as u64, inst, st as i64 as u64]);
        }
        block_release(blk);
    }
}

// --- AUEventListener / AUParameterListener ---

#[repr(C)]
#[derive(Clone, Copy)]
pub struct AudioUnitParameter {
    pub audio_unit: u64,
    pub parameter_id: u32,
    pub scope: u32,
    pub element: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct AudioUnitEvent {
    pub event_type: u32,
    pub _pad: u32,
    pub param: AudioUnitParameter,
}

struct EventListener {
    proc: usize,
    ref_con: usize,
    subscriptions: Vec<(usize, AudioUnitEvent)>,
}

static LISTENERS: OnceLock<Mutex<HashMap<usize, EventListener>>> = OnceLock::new();
fn listeners() -> &'static Mutex<HashMap<usize, EventListener>> {
    LISTENERS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub unsafe extern "C" fn AUEventListenerCreate(
    in_proc: *const c_void,
    in_ref_con: *mut c_void,
    _in_run_loop: *mut c_void,
    _in_run_loop_mode: *const c_void,
    _in_notification_interval: f32,
    _in_value_change_granularity: f32,
    out_listener: *mut *mut c_void,
) -> OSStatus {
    if in_proc.is_null() || out_listener.is_null() {
        return -50;
    }
    let handle = Box::into_raw(Box::new(0u8)) as usize;
    listeners().lock().unwrap().insert(
        handle,
        EventListener { proc: in_proc as usize, ref_con: in_ref_con as usize, subscriptions: Vec::new() },
    );
    *out_listener = handle as *mut c_void;
    0
}

pub unsafe extern "C" fn AUEventListenerAddEventType(
    in_listener: *mut c_void,
    in_object: *mut c_void,
    in_event: *const AudioUnitEvent,
) -> OSStatus {
    if in_listener.is_null() || in_event.is_null() {
        return -50;
    }
    let mut map = listeners().lock().unwrap();
    let Some(l) = map.get_mut(&(in_listener as usize)) else { return -50 };
    l.subscriptions.push((in_object as usize, *in_event));
    0
}

pub unsafe extern "C" fn AUListenerDispose(in_listener: *mut c_void) -> OSStatus {
    if in_listener.is_null() {
        return -50;
    }
    if listeners().lock().unwrap().remove(&(in_listener as usize)).is_some() {
        drop(Box::from_raw(in_listener as *mut u8));
        0
    } else {
        -50
    }
}

pub unsafe extern "C" fn AUParameterListenerNotify(
    in_sending_listener: *mut c_void,
    in_sending_object: *mut c_void,
    in_parameter: *const AudioUnitParameter,
) -> OSStatus {
    if in_parameter.is_null() {
        return -50;
    }
    let param = *in_parameter;
    let event = AudioUnitEvent { event_type: 0, _pad: 0, param };
    let targets: Vec<(usize, usize, usize)> = {
        let map = listeners().lock().unwrap();
        map.iter()
            .filter(|(&h, _)| h != in_sending_listener as usize)
            .flat_map(|(_, l)| {
                l.subscriptions
                    .iter()
                    .filter(|(obj, ev)| {
                        *obj != in_sending_object as usize
                            && ev.param.audio_unit == param.audio_unit
                            && ev.param.parameter_id == param.parameter_id
                    })
                    .map(|(obj, _)| (l.proc, l.ref_con, *obj))
            })
            .collect()
    };
    let mut val = 0.0f32;
    let _ = crate::unit::AudioUnitGetParameter(param.audio_unit, param.parameter_id, param.scope, param.element, &mut val);
    for (proc_fn, ref_con, obj) in targets {
        let cb: extern "C" fn(*mut c_void, *mut c_void, *const AudioUnitEvent, u64, f32) = std::mem::transmute(proc_fn);
        cb(ref_con as *mut c_void, obj as *mut c_void, &event, 0, val);
    }
    0
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    syms.insert("_AudioHardwareUnload", AudioHardwareUnload as *const () as usize);
    syms.insert("_AudioComponentInstantiate", AudioComponentInstantiate as *const () as usize);
    syms.insert("_AUEventListenerCreate", AUEventListenerCreate as *const () as usize);
    syms.insert("_AUEventListenerAddEventType", AUEventListenerAddEventType as *const () as usize);
    syms.insert("_AUListenerDispose", AUListenerDispose as *const () as usize);
    syms.insert("_AUParameterListenerNotify", AUParameterListenerNotify as *const () as usize);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NOTIFIED: AtomicUsize = AtomicUsize::new(0);
    extern "C" fn on_event(_ref: *mut c_void, _obj: *mut c_void, _ev: *const AudioUnitEvent, _ts: u64, _v: f32) {
        NOTIFIED.fetch_add(1, Ordering::Relaxed);
    }

    #[test]
    fn event_listener_receives_parameter_notification() {
        NOTIFIED.store(0, Ordering::Relaxed);
        unsafe {
            let mut listener = std::ptr::null_mut();
            assert_eq!(
                AUEventListenerCreate(on_event as *const c_void, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null(), 0.0, 0.0, &mut listener),
                0
            );
            let param = AudioUnitParameter { audio_unit: 0x1234, parameter_id: 7, scope: 0, element: 0 };
            let ev = AudioUnitEvent { event_type: 0, _pad: 0, param };
            assert_eq!(AUEventListenerAddEventType(listener, 0x10 as *mut c_void, &ev), 0);
            assert_eq!(AUParameterListenerNotify(std::ptr::null_mut(), std::ptr::null_mut(), &param), 0);
            assert_eq!(NOTIFIED.load(Ordering::Relaxed), 1);
            assert_eq!(AUListenerDispose(listener), 0);
        }
    }
}
