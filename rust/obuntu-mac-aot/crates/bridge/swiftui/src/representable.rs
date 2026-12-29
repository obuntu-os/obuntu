//! `NSViewRepresentable` and `NSViewControllerRepresentable`: app-made AppKit views placed
//! in the SwiftUI tree as real `NSView`s.

use crate::boxes::{get, new_box};
use crate::model::Node;
use crate::protocols::protocols;
use crate::swift::Value;
use crate::types::{arg, define, generic, object_t, Layout};
use obuntu_abi_swift::metadata::{swift_conformsToProtocol, swift_getAssociatedTypeWitness};
use obuntu_abi_swift::swiftcc::SwiftFrame;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};

const VIEW_CONTEXT: &str = "7SwiftUI26NSViewRepresentableContextV";
const VC_CONTEXT: &str = "7SwiftUI36NSViewControllerRepresentableContextV";

pub fn define_types() {
    define(VIEW_CONTEXT, "NSViewRepresentableContext", Layout::Generic(1, |_| vec![object_t()]));
    define(VC_CONTEXT, "NSViewControllerRepresentableContext", Layout::Generic(1, |_| vec![object_t()]));
}

/// A representable's context: its coordinator.
struct ContextBox {
    coordinator: Value,
}

/// A representable instance kept for its position in a hosting view: the context object
/// and the view (or view controller) it made.
struct Instance {
    context: usize,
    made: usize,
}

fn instances() -> &'static Mutex<HashMap<(u64, Vec<u32>, usize), Instance>> {
    static M: OnceLock<Mutex<HashMap<(u64, Vec<u32>, usize), Instance>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

struct Kind {
    proto: &'static str,
    context: &'static str,
    make: &'static str,
    update: &'static str,
    coordinator: &'static str,
    coordinator_assoc: &'static str,
}

const KINDS: [Kind; 2] = [
    Kind {
        proto: "7SwiftUI19NSViewRepresentableP",
        context: VIEW_CONTEXT,
        make: "_$s7SwiftUI19NSViewRepresentableP04makeC07context0C4TypeQzAA0cD7ContextVyxG_tFTq",
        update: "_$s7SwiftUI19NSViewRepresentableP06updateC0_7contexty0C4TypeQz_AA0cD7ContextVyxGtFTq",
        coordinator: "_$s7SwiftUI19NSViewRepresentableP15makeCoordinator0F0QzyFTq",
        coordinator_assoc: "_$s11Coordinator7SwiftUI19NSViewRepresentablePTl",
    },
    Kind {
        proto: "7SwiftUI29NSViewControllerRepresentableP",
        context: VC_CONTEXT,
        make: "_$s7SwiftUI29NSViewControllerRepresentableP04makecD07context0cD4TypeQzAA0cdE7ContextVyxG_tFTq",
        update: "_$s7SwiftUI29NSViewControllerRepresentableP06updatecD0_7contexty0cD4TypeQz_AA0cdE7ContextVyxGtFTq",
        coordinator: "_$s7SwiftUI29NSViewControllerRepresentableP15makeCoordinator0G0QzyFTq",
        coordinator_assoc: "_$s11Coordinator7SwiftUI29NSViewControllerRepresentablePTl",
    },
];

/// The platform view for an app representable at `path`, made on first sight and updated
/// on every evaluation.
pub fn eval_representable(host: u64, path: &[u32], ptr: usize, meta: usize) -> Option<Node> {
    let p = protocols();
    for (k, kind) in KINDS.iter().enumerate() {
        let proto = p.get(kind.proto);
        let wt = swift_conformsToProtocol(meta as *const c_void, proto as *const c_void) as usize;
        if wt == 0 {
            continue;
        }
        let witness = |sym: &str| p.slot(sym).map(|s| unsafe { *((wt as *const usize).add(s)) }).unwrap_or(0);
        let key = (host, path.to_vec(), meta);
        let existing = instances().lock().unwrap().get(&key).map(|i| (i.context, i.made));
        let (context, made) = match existing {
            Some(e) => e,
            None => {
                let coord_type = swift_getAssociatedTypeWitness(
                    0,
                    wt as *const c_void,
                    meta as *const c_void,
                    p.base(proto) as *const c_void,
                    p.requirement(kind.coordinator_assoc) as *const c_void,
                )
                .value as usize;
                let make_coord = witness(kind.coordinator);
                let coordinator = Value::init_with(coord_type, |buf| {
                    crate::swift::call(make_coord, ptr, buf, &[meta as u64, wt as u64]);
                });
                let context = new_box(ContextBox { coordinator });
                let ctx_slot = [context as u64];
                let r = crate::swift::call(witness(kind.make), ptr, 0, &[ctx_slot.as_ptr() as u64, meta as u64, wt as u64]);
                let made = r.ints[0] as usize;
                instances().lock().unwrap().insert(key, Instance { context, made });
                (context, made)
            }
        };
        let ctx_slot = [context as u64];
        crate::swift::call(witness(kind.update), ptr, 0, &[made as u64, ctx_slot.as_ptr() as u64, meta as u64, wt as u64]);
        let view = if k == 0 {
            made
        } else {
            let sel = obuntu_abi_objc::selector::intern_sel("view");
            obuntu_abi_objc::runtime::objc_msgSend(made as *mut c_void, sel, 0, 0, 0, 0) as usize
        };
        let _ = generic(kind.context, &[meta]);
        return Some(Node::Platform(view));
    }
    None
}

/// `Context.coordinator` getter: indirect result, self (the context) in the context register.
extern "C" fn context_coordinator(f: &mut SwiftFrame) {
    let obj = unsafe { *(f.self_ as *const usize) };
    if let Some(c) = get::<ContextBox>(obj) {
        c.coordinator.copy_to(f.indirect as usize);
    }
}

pub fn coordinator_type(context_meta: usize) -> usize {
    arg(context_meta, 0)
}

/// `makeCoordinator()` of a representable that has no coordinator: `()`.
extern "C" fn no_coordinator(_: &mut SwiftFrame) {}
/// `dismantleNSView(_:coordinator:)` of one that has nothing to undo.
extern "C" fn nothing_to_dismantle(_: &mut SwiftFrame) {}
/// `sizeThatFits(_:nsView:context:)` of one that leaves its size to the view: nil.
extern "C" fn no_size(f: &mut SwiftFrame) {
    f.ret4(0, 0, 1, 0);
}

crate::swift_fns! {
    "_$s7SwiftUI19NSViewRepresentablePAAyt11CoordinatorRtzrlE04makeE0yyF" => obuntu_sui_rep_coordinator: no_coordinator,
    "_$s7SwiftUI29NSViewControllerRepresentablePAAyt11CoordinatorRtzrlE04makeF0yyF" => obuntu_sui_vc_rep_coordinator: no_coordinator,
    "_$s7SwiftUI19NSViewRepresentablePAAE09dismantleC0_11coordinatory0C4TypeQz_11CoordinatorQztFZ" => obuntu_sui_rep_dismantle: nothing_to_dismantle,
    "_$s7SwiftUI29NSViewControllerRepresentablePAAE09dismantlecD0_11coordinatory0cD4TypeQz_11CoordinatorQztFZ" => obuntu_sui_vc_rep_dismantle: nothing_to_dismantle,
    "_$s7SwiftUI19NSViewRepresentablePAAE12sizeThatFits_6nsView7contextSo6CGSizeVSgAA08ProposedI4SizeV_0C4TypeQzAA0cD7ContextVyxGtF" => obuntu_sui_rep_size: no_size,
    "_$s7SwiftUI26NSViewRepresentableContextV11coordinator11CoordinatorQzvg" => obuntu_sui_ctx_coordinator: context_coordinator,
    "_$s7SwiftUI36NSViewControllerRepresentableContextV11coordinator11CoordinatorQzvg" => obuntu_sui_vc_ctx_coordinator: context_coordinator,
}
