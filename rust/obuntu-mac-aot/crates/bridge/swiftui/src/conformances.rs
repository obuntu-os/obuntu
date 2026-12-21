//! Conformances of SwiftUI's own types to SwiftUI protocols (`Text: View`,
//! `_PaddingLayout: ViewModifier`, `ModifiedContent: View`, ...).
//!
//! Apps pass these witness tables along with values of SwiftUI types into generic code.
//! SwiftUI's types are primitives here — the engine reads their values directly — so their
//! tables carry what generic code may ask of them: associated types (`Body` is `Never`)
//! and associated conformances.

use crate::protocols::protocols;
use obuntu_abi_swift::metadata::{lookup_known_mangled_type, REQ_ASSOCIATED_CONFORMANCE, REQ_ASSOCIATED_TYPE};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};

/// Witness tables by (protocol, conforming type).
fn tables() -> &'static Mutex<HashMap<(usize, usize), usize>> {
    static M: OnceLock<Mutex<HashMap<(usize, usize), usize>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Protocol of each conformance descriptor made here.
fn descriptors() -> &'static Mutex<HashMap<usize, usize>> {
    static M: OnceLock<Mutex<HashMap<usize, usize>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn never_t() -> usize {
    lookup_known_mangled_type("s5NeverO").map(|m| m as usize).unwrap_or(0)
}

/// The witness table of a SwiftUI type `meta` for protocol `proto`.
pub fn witness_table(proto: usize, meta: usize) -> usize {
    if let Some(&wt) = tables().lock().unwrap().get(&(proto, meta)) {
        return wt;
    }
    let reqs = protocols().requirements_of(proto);
    let wt: &'static mut [usize] = Box::leak(vec![0usize; reqs.len() + 1].into_boxed_slice());
    let desc = Box::leak(Box::new([proto, obuntu_abi_swift::metadata::swift_getTypeContextDescriptor(meta as *const c_void) as usize]));
    wt[0] = desc.as_ptr() as usize;
    let addr = wt.as_ptr() as usize;
    for (i, &req) in reqs.iter().enumerate() {
        match unsafe { *(req as *const u32) } & 0x0f {
            REQ_ASSOCIATED_TYPE => wt[1 + i] = never_t(),
            REQ_ASSOCIATED_CONFORMANCE => wt[1 + i] = addr,
            _ => {}
        }
    }
    *tables().lock().unwrap().entry((proto, meta)).or_insert(addr)
}

const MODIFIER_TYPES: &[&str] = &[
    crate::core_types::PADDING,
    crate::core_types::FRAME,
    crate::core_types::FLEX_FRAME,
    crate::core_types::OPACITY,
    crate::core_types::OFFSET,
    crate::core_types::SCALE,
    crate::core_types::ROTATION,
    crate::core_types::SHADOW,
    crate::core_types::BLUR,
    crate::core_types::POSITION,
    crate::core_types::FIXED_SIZE,
    crate::core_types::ASPECT_RATIO,
    crate::core_types::HIDDEN,
    crate::core_types::HIT_TESTING,
    crate::core_types::APPEARANCE_ACTION,
    crate::core_types::BACKGROUND,
    crate::core_types::OVERLAY,
    crate::core_types::CLIP,
    crate::core_types::ENV_WRITER,
    crate::core_types::ENV_TRANSFORM,
    crate::core_types::OB_MODIFIER,
    crate::core_types::BACKGROUND_STYLE,
    crate::core_types::FOREGROUND_STYLE,
    crate::core_types::CONTENT_SHAPE,
    crate::core_types::MASK,
    crate::core_types::MASK_ALIGNMENT,
    crate::core_types::BLEND_MODE,
    crate::core_types::CONTRAST,
    crate::core_types::BRIGHTNESS,
    crate::core_types::SATURATION,
    crate::core_types::GRAYSCALE,
    crate::core_types::HUE_ROTATION,
    crate::core_types::COLOR_INVERT,
    crate::core_types::COLOR_MULTIPLY,
    crate::core_types::HOVER_REGION,
    crate::core_types::ANIMATION_MODIFIER,
    crate::core_types::VALUE_ACTION,
    "7SwiftUI13_TaskModifierV",
    "7SwiftUI14_TaskModifier2V",
    "7SwiftUI31AccessibilityAttachmentModifierV",
];

/// `swift_conformsToProtocol` for SwiftUI's own types: modifiers conform to
/// `ViewModifier`, every other SwiftUI type the engine evaluates to `View`.
fn lookup(meta: usize, proto: usize) -> Option<usize> {
    let ty = crate::types::type_of(meta)?;
    let is_modifier = MODIFIER_TYPES.contains(&ty);
    let wanted = if is_modifier { protocols().get("7SwiftUI12ViewModifierP") } else { crate::protocols::view_protocol() };
    (proto == wanted).then(|| witness_table(proto, meta))
}

fn conformance_witness(conf: usize, meta: usize) -> Option<usize> {
    let proto = *descriptors().lock().unwrap().get(&conf)?;
    Some(witness_table(proto, meta))
}

/// Resolves a `…Mc` (conformance descriptor) or `…WP` (witness table) symbol of SwiftUI.
pub fn conformance_symbol(sym: &str) -> Option<usize> {
    let (body, is_table) = if let Some(b) = sym.strip_suffix("Mc") {
        (b, false)
    } else if let Some(b) = sym.strip_suffix("WP") {
        (b, true)
    } else {
        return None;
    };
    let (ty, proto_name) = obuntu_abi_swift::type_names::parse_conformance_symbol(body.as_bytes())?;
    let proto = protocols().get(&format!("7SwiftUI{}{}P", proto_name.len(), proto_name));
    if proto == 0 {
        return None;
    }
    if is_table {
        let key = obuntu_abi_swift::type_names::nominal_key(&ty)?;
        let meta = lookup_known_mangled_type(&key)? as usize;
        return Some(witness_table(proto, meta));
    }
    let desc = Box::leak(Box::new([proto, 0usize])).as_ptr() as usize;
    descriptors().lock().unwrap().insert(desc, proto);
    obuntu_abi_swift::metadata::register_host_conformance(desc, conformance_witness);
    Some(desc)
}

pub fn register() {
    obuntu_abi_swift::metadata::register_host_conformance_lookup(lookup);
}
