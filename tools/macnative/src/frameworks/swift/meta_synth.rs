//! Deterministic Darwin Swift 5 ABI metadata, descriptor, conformance, and
//! metadata-accessor synthesizer for resilient Apple framework symbols
//! (`*Mn`, `*Ma`, `*N`, `*Mf`, `*WV`, `*Mp`, `*TL`, `*Tl`, `*Tn`, `*Tq`,
//! `*Mc`, `*WP`, `*QOMQ`, `*WC`, `*vpMV`).
//!
//! Only metadata/descriptor/conformance/accessor ABI records are synthesized
//! here — executable functions and methods are NEVER faked and continue to
//! require real implementations.

#![allow(non_snake_case, dead_code)]

use super::abi::{rd64, wr16, wr32, wr64, wr8};
use super::{arena, combine, conformance, desc, generic, heap, interop, metadata, sections, stdlib, swiftui, tipkit};
use crate::wx::WxChunk;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

// ---------------------------------------------------------------- W^X thunk allocator for *Ma accessors

struct ThunkPool {
    chunks: Vec<WxChunk>,
}

impl ThunkPool {
    fn new() -> Self {
        Self { chunks: Vec::new() }
    }

    fn alloc_ma_thunk(&mut self, entry_ptr: u64) -> u64 {
        // 22 bytes (padded to 24):
        //   49 b8 <entry_ptr: u64>   ; mov r8, entry_ptr
        //   48 b8 <dispatch: u64>    ; mov rax, ma_dispatch
        //   ff e0                    ; jmp rax
        const CODE_LEN: usize = 24;
        if self.chunks.is_empty() || self.chunks.last().unwrap().remaining() < CODE_LEN + 16 {
            let c = WxChunk::new(65536).expect("WxChunk for swift Ma thunks");
            self.chunks.push(c);
        }
        let chunk = self.chunks.last_mut().unwrap();
        let (_rx, off) = chunk.reserve(CODE_LEN, 16).unwrap();
        let dispatch = ma_dispatch as *const () as u64;
        let mut code = [0x90u8; CODE_LEN];
        code[0] = 0x49;
        code[1] = 0xb8;
        code[2..10].copy_from_slice(&entry_ptr.to_le_bytes());
        code[10] = 0x48;
        code[11] = 0xb8;
        code[12..20].copy_from_slice(&dispatch.to_le_bytes());
        code[20] = 0xff;
        code[21] = 0xe0;
        chunk.write_at(off, &code)
    }
}

fn thunk_pool() -> &'static Mutex<ThunkPool> {
    static P: OnceLock<Mutex<ThunkPool>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(ThunkPool::new()))
}

#[repr(C)]
struct SynthTypeEntry {
    desc: u64,
    singleton_md: u64,
    full_md: u64,
    vwt: u64,
    ma_thunk: u64,
    num_params: u16,
    is_class: bool,
}

/// Dispatcher invoked by every synthesized `*Ma` metadata accessor thunk.
/// SysV x86-64 ABI: `(req=rdi, a0=rsi, a1=rdx, a2=rcx, entry_ptr=r8) -> MetadataResponse(rax, rdx)`.
extern "C" fn ma_dispatch(req: u64, a0: u64, a1: u64, a2: u64, entry_ptr: u64) -> metadata::MetadataResponse {
    let e = unsafe { &*(entry_ptr as *const SynthTypeEntry) };
    if e.num_params == 0 {
        return metadata::MetadataResponse { value: e.singleton_md, state: metadata::STATE_COMPLETE };
    }
    if e.num_params <= 3 {
        // Distinguish direct `(req, t0, t1, t2)` from indirect `(req, &args_array)` in case a
        // resilient type has >3 key arguments (e.g. 2 type params + 2 protocol witness tables).
        let a0_looks_like_md = a0 != 0 && is_plausible_metadata(a0);
        if !a0_looks_like_md && a0 >= 0x10000 && a0 < 0x0000_8000_0000_0000 && (a0 & 7) == 0 {
            let first = rd64(a0);
            if first != 0 && is_plausible_metadata(first) {
                return generic::swift_getGenericMetadata(req, a0, e.desc);
            }
        }
        let args = [a0, a1, a2];
        generic::swift_getGenericMetadata(req, args.as_ptr() as u64, e.desc)
    } else {
        // ABI: >3 key arguments are passed via `const void * const *arguments` in arg 1 (`a0`).
        generic::swift_getGenericMetadata(req, a0, e.desc)
    }
}

fn is_plausible_metadata(addr: u64) -> bool {
    if addr < 0x10000 || addr >= 0x0000_8000_0000_0000 || (addr & 7) != 0 {
        return false;
    }
    let k = metadata::kind(addr);
    k == metadata::K_CLASS
        || k == metadata::K_STRUCT
        || k == metadata::K_ENUM
        || k == metadata::K_OPTIONAL
        || k == metadata::K_FOREIGN_CLASS
        || k == metadata::K_FOREIGN_REF
        || k == metadata::K_OPAQUE
        || k == metadata::K_TUPLE
        || k == metadata::K_FUNCTION
        || k == metadata::K_EXISTENTIAL
        || k == metadata::K_METATYPE
        || k == metadata::K_OBJC_WRAPPER
        || k == metadata::K_EXISTENTIAL_METATYPE
        || k > 0x10000
}

// ---------------------------------------------------------------- Arity prescan & tables

fn arity_hints() -> &'static Mutex<HashMap<String, u16>> {
    static M: OnceLock<Mutex<HashMap<String, u16>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Inspect any imported Swift symbol before bind resolution to learn exact
/// generic parameter counts from `*Mc` conformance descriptors (e.g.,
/// `_$s7Combine4JustVyxGAA9PublisherAAMc` -> `_$s7Combine4JustV` has 1 param).
pub fn prescan_symbol(name: &str) {
    if !name.starts_with("_$s") || !name.ends_with("Mc") {
        return;
    }
    // Look for `<stem>y...G` where stem ends with V, O, or C.
    let bytes = name.as_bytes();
    let mut i = 3;
    while i + 2 < bytes.len() {
        if matches!(bytes[i], b'V' | b'O' | b'C') && bytes[i + 1] == b'y' {
            // Find matching 'G' for generic arg list (ignoring nested y..G).
            let mut j = i + 2;
            let mut depth = 1usize;
            let mut params = 0u16;
            while j < bytes.len() && depth > 0 {
                match bytes[j] {
                    b'y' => depth += 1,
                    b'G' => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    b'x' if depth == 1 => params += 1,
                    b'q' if depth == 1 => {
                        params += 1;
                        j += 1;
                        while j < bytes.len() && (bytes[j].is_ascii_digit() || bytes[j] == b'd') {
                            j += 1;
                        }
                        // skip trailing '_'
                    }
                    _ => {}
                }
                j += 1;
            }
            if depth == 0 && params > 0 {
                let stem = &name[..=i];
                let mut m = arity_hints().lock().unwrap();
                let entry = m.entry(stem.to_string()).or_insert(0);
                if params > *entry {
                    *entry = params;
                }
                return;
            }
        }
        i += 1;
    }
}

fn known_generic_arity(stem: &str) -> Option<u16> {
    let n = match stem {
        // Combine
        "_$s7Combine4JustV" => 1,
        "_$s7Combine5EmptyV" => 2,
        "_$s7Combine4FailV" => 2,
        "_$s7Combine6FutureC" => 2,
        "_$s7Combine8DeferredV" => 1,
        "_$s7Combine6RecordV" => 2,
        "_$s7Combine12AnyPublisherV" => 2,
        "_$s7Combine12PublisherBoxC" => 1,
        "_$s7Combine13AnySubscriberV" => 2,
        "_$s7Combine9PublishedV" => 1,
        "_$s7Combine9PublishedV9PublisherV" => 1,
        "_$s7Combine19CurrentValueSubjectC" => 2,
        "_$s7Combine18PassthroughSubjectC" => 2,
        "_$s7Combine10PublishersO16RemoveDuplicatesV" => 1,
        "_$s7Combine10PublishersO10CompactMapV" => 2,
        "_$s7Combine10PublishersO3MapV" => 2,
        "_$s7Combine10PublishersO6FilterV" => 1,
        "_$s7Combine10PublishersO5ShareC" => 1,
        "_$s7Combine10PublishersO11AutoconnectC" => 1,
        "_$s7Combine10PublishersO6BufferV" => 1,
        "_$s7Combine10PublishersO17BufferingStrategyO" => 1,
        "_$s7Combine10PublishersO4DropV" => 1,
        "_$s7Combine10PublishersO9DropWhileV" => 1,
        "_$s7Combine10PublishersO6OutputV" => 1,
        "_$s7Combine10PublishersO5FirstV" => 1,
        "_$s7Combine10PublishersO10FirstWhereV" => 1,
        "_$s7Combine10PublishersO12HandleEventsV" => 1,
        "_$s7Combine10PublishersO9MergeManyV" => 1,
        "_$s7Combine10PublishersO14SwitchToLatestV" => 2,
        "_$s7Combine10PublishersO14SetFailureTypeV" => 2,
        "_$s7Combine10PublishersO10MapKeyPathV" => 2,
        "_$s7Combine10PublishersO7FlatMapV" => 2,
        "_$s7Combine10PublishersO5CatchV" => 2,
        "_$s7Combine10PublishersO4ScanV" => 2,
        "_$s7Combine10PublishersO5DelayV" => 2,
        "_$s7Combine10PublishersO7TimeoutV" => 2,
        "_$s7Combine10PublishersO8DebounceV" => 2,
        "_$s7Combine10PublishersO8ThrottleV" => 2,
        "_$s7Combine10PublishersO9ReceiveOnV" => 2,
        "_$s7Combine10PublishersO11SubscribeOnV" => 2,
        "_$s7Combine10PublishersO11ConcatenateV" => 2,
        "_$s7Combine10PublishersO5MergeV" => 2,
        "_$s7Combine10PublishersO6Merge3V" => 3,
        "_$s7Combine10PublishersO6Merge4V" => 4,
        "_$s7Combine10PublishersO6Merge5V" => 5,
        "_$s7Combine10PublishersO0A6LatestV" => 2,
        "_$s7Combine10PublishersO0A7Latest3V" => 3,
        "_$s7Combine10PublishersO0A7Latest4V" => 4,
        "_$s7Combine10PublishersO3ZipV" => 2,
        "_$s7Combine10PublishersO9MulticastV" => 2,
        "_$s7Combine10PublishersO8SequenceV" => 2,
        "_$s7Combine14AsyncPublisherV" => 1,
        "_$s7Combine22AsyncThrowingPublisherV" => 1,
        // SwiftUI
        "_$s7SwiftUI5StateV" => 1,
        "_$s7SwiftUI7BindingV" => 1,
        "_$s7SwiftUI11StateObjectV" => 1,
        "_$s7SwiftUI14ObservedObjectV" => 1,
        "_$s7SwiftUI14ObservedObjectV7WrapperV" => 1,
        "_$s7SwiftUI17EnvironmentObjectV" => 1,
        "_$s7SwiftUI11EnvironmentV" => 1,
        "_$s7SwiftUI10FocusStateV" => 1,
        "_$s7SwiftUI10FocusStateV7BindingV" => 1,
        "_$s7SwiftUI23AccessibilityFocusStateV" => 1,
        "_$s7SwiftUI23AccessibilityFocusStateV7BindingV" => 1,
        "_$s7SwiftUI12GestureStateV" => 1,
        "_$s7SwiftUI10AppStorageV" => 1,
        "_$s7SwiftUI12SceneStorageV" => 1,
        "_$s7SwiftUI19_ConditionalContentV" => 2,
        "_$s7SwiftUI19_ConditionalContentV7StorageO" => 2,
        "_$s7SwiftUI15ModifiedContentV" => 2,
        "_$s7SwiftUI16SubscriptionViewV" => 2,
        "_$s7SwiftUI16_OverlayModifierV" => 1,
        "_$s7SwiftUI19_BackgroundModifierV" => 1,
        "_$s7SwiftUI9TupleViewV" => 1,
        "_$s7SwiftUI7ForEachV" => 3,
        "_$s7SwiftUI10ScrollViewV" => 1,
        "_$s7SwiftUI6ButtonV" => 1,
        "_$s7SwiftUI6VStackV" => 1,
        "_$s7SwiftUI6HStackV" => 1,
        "_$s7SwiftUI6ZStackV" => 1,
        "_$s7SwiftUI10LazyVStackV" => 1,
        "_$s7SwiftUI10LazyHStackV" => 1,
        "_$s7SwiftUI5GroupV" => 1,
        "_$s7SwiftUI7SectionV" => 3,
        "_$s7SwiftUI4ListV" => 2,
        "_$s7SwiftUI4FormV" => 1,
        "_$s7SwiftUI14GeometryReaderV" => 1,
        "_$s7SwiftUI15NavigationStackV" => 2,
        "_$s7SwiftUI14NavigationLinkV" => 2,
        "_$s7SwiftUI12TimelineViewV" => 2,
        "_$s7SwiftUI26NSViewRepresentableContextV" => 1,
        "_$s7SwiftUI11WindowGroupV" => 1,
        "_$s7SwiftUI6WindowV" => 1,
        "_$s7SwiftUI8SettingsV" => 1,
        "_$s7SwiftUI10AsyncImageV" => 1,
        "_$s7SwiftUI14LabeledContentV" => 2,
        "_$s7SwiftUI15DisclosureGroupV" => 2,
        "_$s7SwiftUI6PickerV" => 3,
        "_$s7SwiftUI7StepperV" => 1,
        "_$s7SwiftUI6CanvasV" => 1,
        "_$s7SwiftUI4GridV" => 1,
        "_$s7SwiftUI7GridRowV" => 1,
        "_$s7SwiftUI9LazyVGridV" => 1,
        "_$s7SwiftUI8BindableV" => 1,
        "_$s7SwiftUI13_EndedGestureV" => 1,
        "_$s7SwiftUI15_ChangedGestureV" => 1,
        "_$s7SwiftUI13_StrokedShapeV" => 1,
        "_$s7SwiftUI15StrokeShapeViewV" => 3,
        "_$s7SwiftUI21StrokeBorderShapeViewV" => 3,
        "_$s7SwiftUI18_OpacityShapeStyleV" => 1,
        "_$s7SwiftUI18_AnimationModifierV" => 1,
        "_$s7SwiftUI21_ContentShapeModifierV" => 1,
        "_$s7SwiftUI21_TraitWritingModifierV" => 1,
        "_$s7SwiftUI24_TagTraitWritingModifierV" => 1,
        "_$s7SwiftUI21_ViewModifier_ContentV" => 1,
        "_$s7SwiftUI22PlaceholderContentViewV" => 1,
        "_$s7SwiftUI32_EnvironmentKeyTransformModifierV" => 1,
        // Stdlib / Concurrency
        "_$ss7KeyPathC" => 2,
        "_$ss15WritableKeyPathC" => 2,
        "_$ss24ReferenceWritableKeyPathC" => 2,
        "_$ss14PartialKeyPathC" => 1,
        "_$ss23_ContiguousArrayStorageC" => 1,
        "_$ss12_IteratorBoxC" => 1,
        "_$ss11AnyIteratorV" => 1,
        "_$ss11AnySequenceV" => 1,
        "_$ss13AnyCollectionV" => 1,
        "_$ss12Zip2SequenceV" => 2,
        "_$ss15ContiguousArrayV" => 1,
        "_$ss10ArraySliceV" => 1,
        "_$ss5SliceV" => 1,
        "_$ss6ResultO" => 2,
        "_$ss6ResultO7CombineE9PublisherV" => 2,
        "_$sScT" => 2,
        "_$sScS" => 1,
        "_$sScs" => 2,
        "_$sScC" => 2,
        // TipKit & Foundation.PredicateExpressions
        "_$s6TipKit4TipsO5EventV" => 1,
        "_$s6TipKit4TipsO9ParameterV" => 1,
        "_$s10Foundation20PredicateExpressionsO5EqualV" => 2,
        "_$s10Foundation20PredicateExpressionsO5ValueV" => 1,
        "_$s10Foundation20PredicateExpressionsO8VariableV" => 1,
        _ => return None,
    };
    Some(n)
}

// ---------------------------------------------------------------- Mangled stem parser (module + type name)

fn parse_mod_and_name(stem: &str) -> (String, String) {
    let s = stem.strip_prefix("_$s").unwrap_or(stem);
    let b = s.as_bytes();
    let mut pos = 0;
    let mod_name = if s.starts_with('s') && !s.starts_with("s0") {
        pos = 1;
        "Swift".to_string()
    } else if s.starts_with("Sc") {
        pos = 2;
        "_Concurrency".to_string()
    } else if s.starts_with("So") {
        pos = 2;
        "__C".to_string()
    } else if let Some((n, next)) = read_ident_at(b, pos) {
        pos = next;
        n
    } else {
        "Swift".to_string()
    };
    let mut parts = Vec::new();
    while pos < b.len() {
        if b[pos].is_ascii_digit() {
            if let Some((id, next)) = read_ident_at(b, pos) {
                parts.push(id);
                pos = next;
                continue;
            }
        }
        pos += 1;
    }
    let ty_name = if parts.is_empty() { s.to_string() } else { parts.join(".") };
    (mod_name, ty_name)
}

fn read_ident_at(b: &[u8], mut pos: usize) -> Option<(String, usize)> {
    let mut n = 0usize;
    let mut any = false;
    while pos < b.len() && b[pos].is_ascii_digit() {
        any = true;
        n = n.saturating_mul(10).saturating_add((b[pos] - b'0') as usize);
        pos += 1;
    }
    if !any || n == 0 || pos + n > b.len() {
        return None;
    }
    let id = String::from_utf8_lossy(&b[pos..pos + n]).into_owned();
    Some((id, pos + n))
}

// ---------------------------------------------------------------- Registries

fn type_registry() -> &'static Mutex<HashMap<String, u64>> {
    static R: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(HashMap::new()))
}

fn proto_registry() -> &'static Mutex<HashMap<String, u64>> {
    static R: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Look up `(proto_stem, assoc_ident)` for a synthesized protocol requirement slot address.
pub fn req_slot_info(addr: u64) -> Option<(String, String)> {
    super::protocols::requirement_names(addr)
}

fn symbol_cache() -> &'static Mutex<HashMap<String, u64>> {
    static R: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(HashMap::new()))
}

fn enum_case_counters() -> &'static Mutex<HashMap<String, u32>> {
    static R: OnceLock<Mutex<HashMap<String, u32>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(HashMap::new()))
}

fn resilient_struct_vwt() -> u64 {
    static V: OnceLock<u64> = OnceLock::new();
    *V.get_or_init(|| metadata::make_vwt(metadata::pod_spec(64, 7)))
}

/// Exact Darwin x86_64 `@frozen` struct `(size, align_mask)` for Apple framework
/// value types that guest binaries compile inline on the stack. Giving these the
/// 64-byte resilient fallback inflates composite `ModifiedContent` / `_ShapeView`
/// layouts and overflows caller stack frames during `initializeWithCopy`.
fn known_frozen_struct_layout(stem: &str) -> Option<(usize, usize)> {
    let layout = match stem {
        // Zero-sized @frozen SwiftUI shapes, styles, markers, and trait keys
        "_$s7SwiftUI6CircleV"
        | "_$s7SwiftUI9RectangleV"
        | "_$s7SwiftUI7EllipseV"
        | "_$s7SwiftUI19EmptyAnimatableDataV"
        | "_$s7SwiftUI15ForegroundStyleV"
        | "_$s7SwiftUI18_ColorInvertEffectV"
        | "_$s7SwiftUI23_CompositingGroupEffectV"
        | "_$s7SwiftUI16PlainButtonStyleV"
        | "_$s7SwiftUI19BorderedButtonStyleV"
        | "_$s7SwiftUI21BorderlessButtonStyleV"
        | "_$s7SwiftUI19PlainTextFieldStyleV"
        | "_$s7SwiftUI16GroupedFormStyleV"
        | "_$s7SwiftUI16SidebarListStyleV"
        | "_$s7SwiftUI15MenuPickerStyleV"
        | "_$s7SwiftUI25CircularProgressViewStyleV"
        | "_$s7SwiftUI20LocalCoordinateSpaceV"
        | "_$s7SwiftUI21GlobalCoordinateSpaceV"
        | "_$s7SwiftUI24EnabledTextSelectabilityV"
        | "_$s7SwiftUI14ZIndexTraitKeyV"
        | "_$s7SwiftUI16TagValueTraitKeyV"
        | "_$s7SwiftUI20ListItemTintTraitKeyV" => (0, 0),
        // 1-byte @frozen SwiftUI structs
        "_$s7SwiftUI7CapsuleV"
        | "_$s7SwiftUI16_BlendModeEffectV"
        | "_$s7SwiftUI25_AllowsHitTestingModifierV"
        | "_$s7SwiftUI23_SafeAreaIgnoringLayoutV" => (1, 0),
        // 2-byte @frozen SwiftUI structs
        "_$s7SwiftUI9FillStyleV" => (2, 0),
        // 4-byte @frozen SwiftUI structs
        "_$s7SwiftUI21PinnedScrollableViewsV" => (4, 3),
        // 8-byte @frozen SwiftUI structs
        "_$s7SwiftUI14_OpacityEffectV"
        | "_$s7SwiftUI15_ContrastEffectV"
        | "_$s7SwiftUI8GradientV"
        | "_$s7SwiftUI5AngleV"
        | "_$s7SwiftUI8MaterialV" => (8, 7),
        // 9-byte (stride 16) @frozen SwiftUI structs: (CGFloat, Bool)
        "_$s7SwiftUI11_BlurEffectV" => (9, 7),
        // 10-byte (stride 16) @frozen SwiftUI structs: (CGFloat?, ContentMode)
        "_$s7SwiftUI18_AspectRatioLayoutV" => (10, 7),
        // 16-byte @frozen SwiftUI structs
        "_$s7SwiftUI13_OffsetEffectV"
        | "_$s7SwiftUI15_PositionLayoutV"
        | "_$s7SwiftUI9UnitPointV"
        | "_$s7SwiftUI9AlignmentV"
        | "_$s7SwiftUI8GradientV4StopV" => (16, 7),
        // 24-byte @frozen SwiftUI structs
        "_$s7SwiftUI15_RotationEffectV" => (24, 7),
        // 32-byte @frozen SwiftUI structs
        "_$s7SwiftUI12_ScaleEffectV"
        | "_$s7SwiftUI13_ShadowEffectV"
        | "_$s7SwiftUI25_AppearanceActionModifierV"
        | "_$s7SwiftUI10EdgeInsetsV"
        | "_$s7SwiftUI16RoundedRectangleV6_InsetV" => (32, 7),
        // 40-byte @frozen SwiftUI gradients
        "_$s7SwiftUI14LinearGradientV"
        | "_$s7SwiftUI14RadialGradientV"
        | "_$s7SwiftUI15AngularGradientV" => (40, 7),
        _ => return None,
    };
    Some(layout)
}

fn pod_vwt_cached(size: usize, align_mask: usize) -> u64 {
    static CACHE: OnceLock<Mutex<HashMap<(usize, usize), u64>>> = OnceLock::new();
    let m = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = m.lock().unwrap();
    *guard
        .entry((size, align_mask))
        .or_insert_with(|| metadata::make_vwt(metadata::pod_spec(size, align_mask)))
}

extern "C" fn synth_enum_get_tag(val: u64, _md: u64) -> u32 {
    if val != 0 { super::abi::rd32(val + 28) } else { 0 }
}

extern "C" fn synth_enum_project(_val: u64, _md: u64) {}

extern "C" fn synth_enum_inject_tag(val: u64, tag: u32, _md: u64) {
    if val != 0 {
        wr32(val + 28, tag);
    }
}

extern "C" fn small_enum_get_tag(val: u64, _md: u64) -> u32 {
    if val != 0 { super::abi::rd8(val) as u32 } else { 0 }
}

extern "C" fn small_enum_inject_tag(val: u64, tag: u32, _md: u64) {
    if val != 0 {
        wr8(val, tag as u8);
    }
}

fn small_enum_vwt() -> u64 {
    static V: OnceLock<u64> = OnceLock::new();
    *V.get_or_init(|| {
        let v = arena::alloc(metadata::ENUM_VWT_SIZE, 16);
        let mut spec = metadata::pod_spec(1, 0);
        spec.flags_extra |= metadata::F_HAS_ENUM_WITNESSES;
        metadata::write_vwt(v, spec);
        wr64(v + metadata::VW_GET_ENUM_TAG, small_enum_get_tag as *const () as u64);
        wr64(v + metadata::VW_PROJECT_ENUM, synth_enum_project as *const () as u64);
        wr64(v + metadata::VW_INJECT_ENUM, small_enum_inject_tag as *const () as u64);
        v
    })
}

/// 1-byte `@frozen` / C-like Apple framework enums (no associated payloads).
fn is_known_small_enum(stem: &str) -> bool {
    matches!(
        stem,
        "_$s7SwiftUI13TextAlignmentO"
            | "_$s7SwiftUI11ColorSchemeO"
            | "_$s7SwiftUI11ControlSizeO"
            | "_$s7SwiftUI9BlendModeO"
            | "_$s7SwiftUI18RoundedCornerStyleO"
            | "_$s7SwiftUI18ColorRenderingModeO"
            | "_$s7SwiftUI4FontV6DesignO"
            | "_$s7SwiftUI4TextV14TruncationModeO"
            | "_$s7SwiftUI5ColorV13RGBColorSpaceO"
            | "_$s7SwiftUI5ImageV12ResizingModeO"
            | "_$s7SwiftUI5ImageV13InterpolationO"
            | "_$s7SwiftUI5ImageV21TemplateRenderingModeO"
            | "_$s7SwiftUI13DropOperationO"
            | "_$s7SwiftUI8KeyPressV6ResultO"
    )
}

fn resilient_enum_vwt() -> u64 {
    static V: OnceLock<u64> = OnceLock::new();
    *V.get_or_init(|| {
        let v = arena::alloc(metadata::ENUM_VWT_SIZE, 16);
        let mut spec = metadata::pod_spec(32, 7);
        spec.flags_extra |= metadata::F_HAS_ENUM_WITNESSES;
        metadata::write_vwt(v, spec);
        wr64(v + metadata::VW_GET_ENUM_TAG, synth_enum_get_tag as *const () as u64);
        wr64(v + metadata::VW_PROJECT_ENUM, synth_enum_project as *const () as u64);
        wr64(v + metadata::VW_INJECT_ENUM, synth_enum_inject_tag as *const () as u64);
        v
    })
}

extern "C" fn synth_class_destroy_body(f: &mut super::abi::Frame) {
    if f.self_ != 0 {
        heap::swift_deallocObject(f.self_, 64, 7);
    }
}
crate::swift_entry!(obuntu_synth_class_destroy, synth_class_destroy_body);

/// Nominal type descriptor this module synthesizes for a resilient framework type stem
/// (`_$s7Combine18PassthroughSubjectC`), shared with its `Ma` accessor and `N`/`Mf` metadata.
/// Whether `d` is a type descriptor made here for a type this runtime does not define, with a
/// layout that is only a safe upper bound.
pub fn is_synthesized(d: u64) -> bool {
    d != 0
        && type_registry().lock().unwrap().iter().any(|(stem, &p)| {
            unsafe { &*(p as *const SynthTypeEntry) }.desc == d && known_frozen_struct_layout(stem).is_none()
        })
}

pub fn synth_type_descriptor(stem: &str, kind_ch: u8) -> u64 {
    get_or_create_type(stem, kind_ch).desc
}

fn get_or_create_type(stem: &str, kind_ch: u8) -> &'static SynthTypeEntry {
    {
        let reg = type_registry().lock().unwrap();
        if let Some(&ptr) = reg.get(stem) {
            return unsafe { &*(ptr as *const SynthTypeEntry) };
        }
    }
    let (mod_name, ty_name) = parse_mod_and_name(stem);
    let num_params = known_generic_arity(stem)
        .or_else(|| arity_hints().lock().unwrap().get(stem).copied())
        .unwrap_or(0);
    let is_class = kind_ch == b'C';
    let is_enum = kind_ch == b'O';

    let (d, singleton_md, full_md, vwt) = if is_class {
        let m = stdlib::module_desc(&mod_name);
        let vwt = metadata::builtins().native;
        let full = arena::alloc(16 + 96, 16);
        wr64(full, crate::entry_addr!(obuntu_synth_class_destroy));
        wr64(full + 8, vwt);
        let md = full + 16;
        wr64(md, interop::swift_object_metaclass());
        wr64(md + 8, interop::swift_object_class());
        wr64(md + 32, 2);
        wr32(md + 40, metadata::CF_USES_SWIFT_REFCOUNTING);
        wr32(md + 48, 64);
        wr16(md + 52, 7);
        wr32(md + 56, 96);
        wr32(md + 60, 16);

        let d = if num_params > 0 {
            let pat = arena::alloc(32, 8);
            arena::set_rel(pat, 0);
            arena::set_rel(pat + 4, 0);
            wr32(pat + 8, 0);
            let cache = arena::alloc(128, 8);
            let param_bytes = ((num_params as usize) + 3) & !3;
            let d = arena::alloc(64 + param_bytes, 8);
            wr32(d, desc::CK_CLASS | 0x80 | 0x40);
            arena::set_rel(d + 4, m);
            arena::set_rel(d + 8, arena::cstr(&ty_name));
            wr32(d + 24, 2); // negative_size_in_words
            wr32(d + 28, 12); // positive_size_in_words
            wr32(d + 32, 0);
            wr32(d + 36, 0);
            wr32(d + 40, 0);
            // TypeGenericContextDescriptorHeader at d + 44
            arena::set_rel(d + 44, cache);
            arena::set_rel(d + 48, pat);
            wr16(d + 52, num_params);
            wr16(d + 54, 0);
            wr16(d + 56, num_params);
            wr16(d + 58, 0);
            for i in 0..num_params as u64 {
                wr8(d + 60 + i, desc::GP_HAS_KEY | desc::GP_KIND_TYPE);
            }
            sections::register_type_descriptor(d);
            d
        } else {
            let d = arena::alloc(64, 8);
            wr32(d, desc::CK_CLASS | 0x40);
            arena::set_rel(d + 4, m);
            arena::set_rel(d + 8, arena::cstr(&ty_name));
            wr32(d + 24, 2);
            wr32(d + 28, 12);
            sections::register_type_descriptor(d);
            d
        };
        wr64(md + 64, d);
        (d, md, full, vwt)
    } else {
        let vwt = if is_enum {
            if is_known_small_enum(stem) { small_enum_vwt() } else { resilient_enum_vwt() }
        } else if let Some((sz, am)) = known_frozen_struct_layout(stem) {
            pod_vwt_cached(sz, am)
        } else {
            resilient_struct_vwt()
        };
        let k = if is_enum { metadata::K_ENUM } else { metadata::K_STRUCT };
        if num_params > 0 {
            let d = stdlib::make_generic_value_desc(&mod_name, &ty_name, is_enum, num_params, vwt, 0);
            let full = arena::alloc(24, 16);
            wr64(full, vwt);
            let md = full + 8;
            wr64(md, k);
            wr64(md + 8, d);
            (d, md, full, vwt)
        } else {
            let m = stdlib::module_desc(&mod_name);
            let d = arena::alloc(40, 8);
            wr32(d, (if is_enum { desc::CK_ENUM } else { desc::CK_STRUCT }) | 0x40);
            arena::set_rel(d + 4, m);
            arena::set_rel(d + 8, arena::cstr(&ty_name));
            sections::register_type_descriptor(d);
            let full = arena::alloc(24, 16);
            wr64(full, vwt);
            let md = full + 8;
            wr64(md, k);
            wr64(md + 8, d);
            (d, md, full, vwt)
        }
    };

    if num_params == 0 {
        generic::register_descriptor_metadata(d, singleton_md);
    }
    let entry = Box::leak(Box::new(SynthTypeEntry {
        desc: d,
        singleton_md,
        full_md,
        vwt,
        ma_thunk: 0,
        num_params,
        is_class,
    }));
    let ptr = entry as *mut SynthTypeEntry as u64;
    let thunk = thunk_pool().lock().unwrap().alloc_ma_thunk(ptr);
    entry.ma_thunk = thunk;
    // Also wire the access_function relative pointer on non-generic descriptors!
    if num_params == 0 && !is_class {
        // Note: arena relative offsets are 32-bit, so leave access_function = 0 if out of +/-2GB range;
        // `demangle::instantiate_descriptor` falls back to `swift_getSingletonMetadata` / registry.
        let _ = thunk;
    }
    let mut reg = type_registry().lock().unwrap();
    let final_ptr = *reg.entry(stem.to_string()).or_insert(ptr);
    unsafe { &*(final_ptr as *const SynthTypeEntry) }
}

fn known_protocol_for_stem(stem: &str) -> Option<u64> {
    let p = match stem {
        "_$s7SwiftUI4View" => swiftui::proto_view(),
        "_$s7SwiftUI12ViewModifier" => swiftui::proto_view_modifier(),
        "_$s7SwiftUI5Shape" => swiftui::proto_shape(),
        "_$s6TipKit3Tip" | "_$s6TipKit0A0" => tipkit::proto_tip(),
        "_$s6TipKit9TipOption" | "_$s6TipKit0A6Option" => tipkit::proto_tip_option(),
        "_$s6TipKit12TipViewStyle" | "_$s6TipKit0A9ViewStyle" => tipkit::proto_tip_view_style(),
        "_$s7Combine9Publisher" => combine::proto_publisher(),
        "_$s7Combine11Cancellable" => combine::proto_cancellable(),
        "_$s7Combine9Scheduler" => combine::proto_scheduler(),
        "_$s7Combine16ObservableObject" => combine::proto_observable_object(),
        "_$s7Combine7Subject" => combine::proto_subject(),
        "_$s11Observation10Observable" => combine::proto_observable(),
        "_$sSQ" => stdlib::proto_equatable(),
        "_$sSH" => stdlib::proto_hashable(),
        "_$sSL" => stdlib::proto_comparable(),
        "_$ss5Error" => stdlib::proto_error(),
        "_$sST" => stdlib::proto_sequence(),
        "_$sSl" => stdlib::proto_collection(),
        "_$sSK" => stdlib::proto_bidirectional_collection(),
        "_$sSk" => stdlib::proto_random_access_collection(),
        "_$sSM" => stdlib::proto_mutable_collection(),
        "_$sSm" => stdlib::proto_range_replaceable_collection(),
        "_$sSt" => stdlib::proto_iterator(),
        "_$sSY" => stdlib::proto_raw_representable(),
        "_$sSy" => stdlib::proto_string_protocol(),
        "_$sSE" => stdlib::proto_encodable(),
        "_$sSe" => stdlib::proto_decodable(),
        "_$ss7Encoder" => stdlib::proto_encoder(),
        "_$ss7Decoder" => stdlib::proto_decoder(),
        "_$ss28SingleValueEncodingContainer" => stdlib::proto_single_value_encoding_container(),
        "_$ss28SingleValueDecodingContainer" => stdlib::proto_single_value_decoding_container(),
        "_$ss24UnkeyedEncodingContainer" => stdlib::proto_unkeyed_encoding_container(),
        "_$ss24UnkeyedDecodingContainer" => stdlib::proto_unkeyed_decoding_container(),
        "_$ss30KeyedEncodingContainerProtocol" => stdlib::proto_keyed_encoding_container_protocol(),
        "_$ss30KeyedDecodingContainerProtocol" => stdlib::proto_keyed_decoding_container_protocol(),
        "_$ss9CodingKey" => stdlib::proto_coding_key(),
        "_$ss8Sendable" => stdlib::proto_sendable(),
        "_$ss12Identifiable" => stdlib::proto_identifiable(),
        "_$ss7CVarArg" => stdlib::proto_cvararg(),
        "_$ss10SetAlgebra" => stdlib::proto_set_algebra(),
        "_$ss23CustomStringConvertible" => stdlib::proto_custom_string(),
        "_$ss28CustomDebugStringConvertible" => stdlib::proto_custom_debug_string(),
        "_$ss25LosslessStringConvertible" => stdlib::proto_lossless_string(),
        _ => return None,
    };
    Some(p)
}

/// Descriptor of the protocol with mangled stem `stem`.
pub fn protocol_for_stem(stem: &str) -> u64 {
    get_or_create_protocol(stem)
}

fn get_or_create_protocol(stem: &str) -> u64 {
    let canonical = super::protocols::canonical_stem(stem);
    let stem = canonical.as_deref().unwrap_or(stem);
    if let Some(p) = known_protocol_for_stem(stem) {
        return p;
    }
    let mut reg = proto_registry().lock().unwrap();
    if let Some(&p) = reg.get(stem) {
        return p;
    }
    let (mod_name, p_name) = parse_mod_and_name(stem);
    let p = stdlib::make_protocol(&mod_name, &p_name, 48, false, 0);
    reg.insert(stem.to_string(), p);
    p
}

/// Descriptor a requirement symbol (`Tl` / `Tn` / `Tq`) names: a slot of its protocol, or a
/// free-standing method descriptor for class methods.
fn alloc_protocol_req_slot(name: &str) -> u64 {
    if let Some(d) = super::protocols::requirement(name) {
        return d;
    }
    // Generic method / requirement descriptor in arena (16 bytes: flags + rel32 impl = 0).
    let d = arena::alloc(16, 8);
    wr32(d, 0);
    wr32(d + 4, 0);
    d
}

fn synth_opaque_type(name: &str) -> u64 {
    let is_swiftui = name.contains("7SwiftUI");
    let m = stdlib::module_desc(if is_swiftui { "SwiftUI" } else { "Swift" });
    let underlying = if is_swiftui {
        // Ensure SwiftUI.AnyView is registered in `sections` before `demangle` resolves it.
        let _ = swiftui::t_any_view();
        arena::cstr("7SwiftUI7AnyViewV")
    } else {
        arena::cstr("yp")
    };
    let conf = if is_swiftui {
        let (any_desc, _) = swiftui::t_any_view();
        stdlib::make_conformance_desc(swiftui::proto_view(), any_desc, &[0; 8])
    } else {
        0
    };
    let d = arena::alloc(32, 8);
    // flags = CK_OPAQUE_TYPE | 0x40 | (num_types=1 << 16)
    wr32(d, desc::CK_OPAQUE | 0x40 | (1u32 << 16));
    arena::set_rel(d + 4, m);
    arena::set_rel(d + 8, underlying);
    if conf != 0 {
        arena::set_rel(d + 12, conf);
        arena::set_rel(d + 16, conf);
        arena::set_rel(d + 20, conf);
    }
    d
}

/// Fallback resolver for Darwin Swift 5 ABI metadata/descriptor/conformance/accessor symbols.
/// Returns `None` for any executable function or non-Swift symbol.
pub fn resolve(name: &str) -> Option<u64> {
    if !name.starts_with("_$s") {
        return None;
    }
    {
        if let Some(&addr) = symbol_cache().lock().unwrap().get(name) {
            return Some(addr);
        }
    }

    let addr = resolve_uncached(name)?;
    symbol_cache().lock().unwrap().insert(name.to_string(), addr);
    Some(addr)
}

fn resolve_uncached(name: &str) -> Option<u64> {
    // 1. Nominal type metadata / descriptors / accessors: *VMn, *OMn, *CMn, *VMa, *OMa, *CMa, *VN, *ON, *CN, *VMf, *OMf, *CMf
    for (suf, field) in [
        ("VMn", (b'V', 0)),
        ("OMn", (b'O', 0)),
        ("CMn", (b'C', 0)),
        ("VMa", (b'V', 1)),
        ("OMa", (b'O', 1)),
        ("CMa", (b'C', 1)),
        ("VN", (b'V', 2)),
        ("ON", (b'O', 2)),
        ("CN", (b'C', 2)),
        ("VMf", (b'V', 3)),
        ("OMf", (b'O', 3)),
        ("CMf", (b'C', 3)),
    ] {
        if let Some(prefix) = name.strip_suffix(suf) {
            let stem = format!("{prefix}{}", field.0 as char);
            let e = get_or_create_type(&stem, field.0);
            return Some(match field.1 {
                0 => e.desc,
                1 => e.ma_thunk,
                2 => e.singleton_md,
                _ => e.full_md,
            });
        }
    }

    // 2. Value Witness Tables: *WV
    if let Some(prefix) = name.strip_suffix("WV") {
        if let Some(ch) = prefix.as_bytes().last().copied() {
            if matches!(ch, b'V' | b'O' | b'C') {
                let e = get_or_create_type(prefix, ch);
                return Some(e.vwt);
            }
        }
        return Some(resilient_struct_vwt());
    }

    // 3. Protocol Descriptors (*Mp) & Requirements Base Descriptors (*TL)
    if let Some(stem) = name.strip_suffix("Mp") {
        return Some(get_or_create_protocol(stem));
    }
    if let Some(stem) = name.strip_suffix("TL") {
        return Some(desc::protocol_requirements_base(get_or_create_protocol(stem)));
    }

    // 4. Protocol Associated Type (*Tl), Associated Conformance (*Tn), and Method/Witness Descriptors (*Tq)
    if name.ends_with("Tl") || name.ends_with("Tn") || name.ends_with("Tq") {
        return Some(alloc_protocol_req_slot(name));
    }

    // 5. Protocol Conformance Descriptors (*Mc) & Witness Tables (*WP)
    if name.ends_with("Mc") {
        if std::env::var_os("OBUNTU_MAC_DEBUG_SYNTH").is_some() {
            eprintln!("synth-conformance {name}");
        }
        // Parse conforming type stem if nominal (e.g. `_$s7Combine4JustV...Mc`) so `conformance.rs` matches!
        let ty_desc = extract_conforming_type_desc(name);
        let proto = extract_conforming_proto_desc(name);
        let witnesses = [0u64; 16];
        let cd = stdlib::make_conformance_desc(proto, ty_desc, &witnesses);
        return Some(cd);
    }
    if name.ends_with("WP") {
        if std::env::var_os("OBUNTU_MAC_DEBUG_SYNTH").is_some() {
            eprintln!("synth-conformance {name}");
        }
        let ty_desc = extract_conforming_type_desc(name);
        let proto = extract_conforming_proto_desc(name);
        let witnesses = [0u64; 16];
        let wt = stdlib::make_witness_table(proto, ty_desc, &witnesses);
        return Some(wt);
    }

    // 6. Opaque Type Descriptors (*QOMQ)
    if name.ends_with("QOMQ") {
        return Some(synth_opaque_type(name));
    }

    // 7. Resilient Enum Case Tags (*WC)
    if name.ends_with("WC") {
        let enum_key = name.find('O').map(|i| &name[..=i]).unwrap_or(name);
        let mut c = enum_case_counters().lock().unwrap();
        let tag = c.entry(enum_key.to_string()).or_insert(0);
        let v = *tag;
        *tag += 1;
        let cell = arena::alloc(8, 8);
        wr32(cell, v);
        return Some(cell);
    }

    // 8. Class Metadata Base Offset (*CMo)
    if name.ends_with("CMo") {
        let cell = arena::alloc(8, 8);
        wr64(cell, 80);
        return Some(cell);
    }

    // 9. KeyPath Property Descriptors (*vpMV, *mvpMV)
    if name.ends_with("MV") {
        let cell = arena::alloc(16, 8);
        wr32(cell, 0);
        return Some(cell);
    }

    None
}

/// Best-effort extraction of the conforming nominal type descriptor from a `*Mc` or `*WP` symbol.
fn extract_conforming_type_desc(name: &str) -> u64 {
    let bytes = name.as_bytes();
    let mut i = 3;
    // Find first V/O/C followed by `y`, digit, `A`, `S`, or `7`/`1` module start.
    while i + 2 < bytes.len() {
        if matches!(bytes[i], b'V' | b'O' | b'C') {
            let next = bytes[i + 1];
            if next == b'y' || next == b'A' || next == b'S' || next == b's' || next.is_ascii_digit() {
                let stem = &name[..=i];
                // Make sure we didn't stop at a nested enum like `PublishersO` before `CompactMapV`
                let rest = &name[i + 1..];
                if next.is_ascii_digit() {
                    // Could be nested type (e.g. `10PublishersO10CompactMapV...`) OR protocol module (e.g. `7SwiftUI4View...`)
                    // Peek ahead: if there's another V/O/C before `y` or `Mc`/`WP`, keep scanning.
                    if let Some(rel_y) = rest.find('y') {
                        if rel_y > 0 && matches!(rest.as_bytes()[rel_y - 1], b'V' | b'O' | b'C') {
                            i += 1;
                            continue;
                        }
                    }
                }
                return get_or_create_type(stem, bytes[i]).desc;
            }
        }
        i += 1;
    }
    0
}

fn extract_conforming_proto_desc(name: &str) -> u64 {
    if name.contains("9Publisher") {
        return combine::proto_publisher();
    }
    if name.contains("4View") && name.contains("7SwiftUI") {
        return swiftui::proto_view();
    }
    if name.contains("12ViewModifier") || name.contains("04ViewD0") || name.contains("04ViewE0") {
        return swiftui::proto_view_modifier();
    }
    if name.contains("SH") {
        return stdlib::proto_hashable();
    }
    if name.contains("SQ") {
        return stdlib::proto_equatable();
    }
    if name.contains("SL") {
        return stdlib::proto_comparable();
    }
    if name.contains("ST") {
        return stdlib::proto_sequence();
    }
    if name.contains("Sl") {
        return stdlib::proto_collection();
    }
    if name.contains("s5Error") {
        return stdlib::proto_error();
    }
    if name.contains("SEAA") || name.contains("SEs") || name.contains("SERz") {
        return stdlib::proto_encodable();
    }
    if name.contains("SeAA") || name.contains("Ses") || name.contains("SeRz") {
        return stdlib::proto_decodable();
    }
    0
}
