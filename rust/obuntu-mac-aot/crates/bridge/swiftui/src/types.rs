//! SwiftUI's types: descriptors, metadata and metadata accessors.
//!
//! Frozen types (`Text`, `ModifiedContent`, `TupleView`, the stacks, `_PaddingLayout`, ...)
//! are laid out exactly as Apple's SwiftUI declares them, because apps build and copy their
//! values inline. Resilient types (whose layout apps never see) are a single reference to a
//! runtime object holding the value's contents (see [`crate::boxes`]).

use obuntu_abi_swift::metadata::{
    alloc_nominal_descriptor, alloc_type_metadata_with_vwt, lookup_known_mangled_type, make_class_existential_vwt,
    make_optional_metadata, make_pod_vwt_with_xi, register_mangled_type, MetadataResponse,
    KIND_ENUM, KIND_STRUCT,
};
use obuntu_abi_swift::tuple_meta::{host_enum_metadata, host_struct_metadata};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};

/// How a type's values are laid out.
#[derive(Clone, Copy)]
pub enum Layout {
    /// Plain bytes: `size`, `align`, extra inhabitants.
    Pod(usize, usize, u32),
    /// One strong reference to a runtime object.
    Object,
    /// A struct with these stored property types (non-generic).
    Fields(fn() -> Vec<usize>),
    /// A generic struct: stored property types from the generic arguments.
    Generic(usize, fn(&[usize]) -> Vec<usize>),
    /// An enum with this many cases and no payloads (one tag byte).
    Cases(u32),
    /// A non-generic enum with payload cases plus empty cases.
    Enum(fn() -> Vec<usize>, u32),
    /// A generic enum: payload types from the generic arguments, plus empty cases.
    GenericEnum(usize, fn(&[usize]) -> Vec<usize>, u32),
    /// A generic Swift class with `n` type parameters.
    GenericClass(usize),
}

pub struct TypeEntry {
    pub mangled: &'static str,
    pub name: &'static str,
    pub desc: usize,
    /// Metadata of a non-generic type (0 for generic types until instantiated).
    pub meta: usize,
    pub layout: Layout,
}

struct Registry {
    entries: Vec<TypeEntry>,
    by_mangled: HashMap<&'static str, usize>,
    by_desc: HashMap<usize, usize>,
}

fn registry() -> &'static Mutex<Registry> {
    static R: OnceLock<Mutex<Registry>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(Registry { entries: Vec::new(), by_mangled: HashMap::new(), by_desc: HashMap::new() }))
}

/// The protocol requirements on a generic type's parameters, in signature order:
/// `(parameter index, protocol)`. Each contributes a witness table to the type's key
/// arguments, stored in its metadata after the type arguments (inlined frozen code reads
/// field offsets past them).
fn key_requirements(mangled: &str) -> &'static [(usize, &'static str)] {
    const VIEW: &str = "7SwiftUI4ViewP";
    const SHAPE: &str = "7SwiftUI5ShapeP";
    const STYLE: &str = "7SwiftUI10ShapeStyleP";
    const HASHABLE: &str = "SH";
    const EQUATABLE: &str = "SQ";
    const OBSERVABLE: &str = "7Combine16ObservableObjectP";
    match mangled {
        "7SwiftUI13_VariadicViewO4TreeV" => &[(0, "7SwiftUI18_VariadicView_RootP")],
        "7SwiftUI6VStackV"
        | "7SwiftUI6HStackV"
        | "7SwiftUI6ZStackV"
        | "7SwiftUI10LazyVStackV"
        | "7SwiftUI10LazyHStackV"
        | "7SwiftUI4GridV"
        | "7SwiftUI7GridRowV" => &[(0, VIEW)],
        "7SwiftUI21_ViewModifier_ContentV" => &[(0, "7SwiftUI12ViewModifierP")],
        "7SwiftUI19_BackgroundModifierV" | "7SwiftUI16_OverlayModifierV" | "7SwiftUI11_MaskEffectV" | "7SwiftUI20_MaskAlignmentEffectV" => {
            &[(0, VIEW)]
        }
        "7SwiftUI10_ShapeViewV" => &[(0, SHAPE), (1, STYLE)],
        "7SwiftUI13_StrokedShapeV" => &[(0, SHAPE)],
        "7SwiftUI13FillShapeViewV" | "7SwiftUI15StrokeShapeViewV" => &[(0, SHAPE), (1, STYLE), (2, VIEW)],
        "7SwiftUI21StrokeBorderShapeViewV" => &[(0, "7SwiftUI15InsettableShapeP"), (1, STYLE), (2, VIEW)],
        "7SwiftUI11_ClipEffectV" | "7SwiftUI21_ContentShapeModifierV" => &[(0, SHAPE)],
        "7SwiftUI24_BackgroundStyleModifierV" | "7SwiftUI24_ForegroundStyleModifierV" | "7SwiftUI18_OpacityShapeStyleV" => {
            &[(0, STYLE)]
        }
        "7SwiftUI18_AnimationModifierV"
        | "7SwiftUI20_ValueActionModifierV"
        | "7SwiftUI18_TaskValueModifierV"
        | "7SwiftUI23_GeometryActionModifierV"
        | "7SwiftUI19_TaskValueModifier2V" => &[(0, EQUATABLE)],
        "7SwiftUI14ObservedObjectV" | "7SwiftUI11StateObjectV" | "7SwiftUI11StateObjectV7StorageO" => &[(0, OBSERVABLE)],
        "7SwiftUI10FocusStateV"
        | "7SwiftUI10FocusStateV7BindingV"
        | "7SwiftUI23AccessibilityFocusStateV"
        | "7SwiftUI23AccessibilityFocusStateV7BindingV" => &[(0, HASHABLE)],
        "7SwiftUI12ScaledMetricV" => &[(0, "s19BinaryFloatingPointP")],
        "7SwiftUI26NSViewRepresentableContextV" => &[(0, "7SwiftUI19NSViewRepresentableP")],
        "7SwiftUI36NSViewControllerRepresentableContextV" => &[(0, "7SwiftUI29NSViewControllerRepresentableP")],
        "7SwiftUI6ButtonV" | "7SwiftUI6ToggleV" | "7SwiftUI9TextFieldV" | "7SwiftUI11SecureFieldV" | "7SwiftUI4LinkV" => &[(0, VIEW)],
        "7SwiftUI10ScrollViewV" | "7SwiftUI4FormV" | "7SwiftUI14GeometryReaderV" => &[(0, VIEW)],
        "7SwiftUI12ProgressViewV" | "7SwiftUI5LabelV" | "7SwiftUI15DisclosureGroupV" | "7SwiftUI4MenuV" => &[(0, VIEW), (1, VIEW)],
        "7SwiftUI4ListV" => &[(0, HASHABLE), (1, VIEW)],
        "7SwiftUI7ForEachV" => &[(0, "Sk"), (1, HASHABLE)],
        "7SwiftUI6PickerV" => &[(0, VIEW), (1, HASHABLE), (2, VIEW)],
        "7SwiftUI6IDViewV" => &[(0, VIEW), (1, HASHABLE)],
        "7SwiftUI21_TraitWritingModifierV" => &[(0, "7SwiftUI13_ViewTraitKeyP")],
        "7SwiftUI16SubscriptionViewV" => &[(0, "7Combine9PublisherP"), (1, VIEW)],
        _ => &[],
    }
}

/// A protocol descriptor by mangled name: SwiftUI's own, or a known runtime protocol.
fn protocol_descriptor(mangled: &str) -> usize {
    match crate::protocols::protocols().get(mangled) {
        0 => obuntu_abi_swift::metadata::lookup_known_protocol(mangled).unwrap_or(0),
        p => p,
    }
}

fn kind_flags(mangled: &str) -> u32 {
    match mangled.as_bytes().last() {
        Some(b'O') => 0x52,
        Some(b'C') => 0x50,
        _ => 0x51,
    }
}

fn instantiate(desc: *const c_void, args: &[usize]) -> *const c_void {
    let layout = {
        let r = registry().lock().unwrap();
        let Some(&i) = r.by_desc.get(&(desc as usize)) else { return std::ptr::null() };
        r.entries[i].layout
    };
    match layout {
        Layout::Generic(_, fields) => host_struct_metadata(desc, args, &fields(args)),
        Layout::GenericEnum(_, payloads, empty) => host_enum_metadata(desc, args, &payloads(args), empty),
        Layout::GenericClass(_) => {
            let ptrs: Vec<*const c_void> = args.iter().map(|&a| a as *const c_void).collect();
            obuntu_abi_swift::generic_class::allocate(desc as usize, ptrs.as_ptr(), ptrs.len(), 0, 0) as *const c_void
        }
        _ => std::ptr::null(),
    }
}

fn swiftui_module() -> u64 {
    static M: OnceLock<u64> = OnceLock::new();
    *M.get_or_init(|| obuntu_abi_swift::gtype::module_descriptor("SwiftUI"))
}

/// Defines a SwiftUI type. Returns its index in the registry.
pub fn define(mangled: &'static str, name: &'static str, layout: Layout) -> usize {
    if let Some(&i) = registry().lock().unwrap().by_mangled.get(mangled) {
        return i;
    }
    let desc = match layout {
        Layout::Generic(n, _) => {
            let reqs: Vec<(u16, u64)> = key_requirements(mangled)
                .iter()
                .map(|&(p, proto)| (p as u16, protocol_descriptor(proto) as u64))
                .collect();
            let d = obuntu_abi_swift::gtype::struct_descriptor(
                swiftui_module(),
                name,
                n as u16,
                &reqs,
                0,
                instantiate,
            ) as usize;
            obuntu_abi_swift::metadata::register_host_generic_name(mangled, d as *const c_void);
            d
        }
        Layout::GenericEnum(n, _, empty) => {
            let reqs: Vec<(u16, u64)> = key_requirements(mangled)
                .iter()
                .map(|&(p, proto)| (p as u16, protocol_descriptor(proto) as u64))
                .collect();
            let d = obuntu_abi_swift::gtype::enum_descriptor(
                swiftui_module(),
                name,
                n as u16,
                &reqs,
                [0, empty],
                instantiate,
            ) as usize;
            obuntu_abi_swift::metadata::register_host_generic_name(mangled, d as *const c_void);
            d
        }
        Layout::GenericClass(n) => {
            let reqs: Vec<(u16, u64)> = key_requirements(mangled)
                .iter()
                .map(|&(p, proto)| (p as u16, protocol_descriptor(proto) as u64))
                .collect();
            let d = obuntu_abi_swift::gtype::class_descriptor(
                swiftui_module(),
                name,
                n as u16,
                &reqs,
                instantiate,
            ) as usize;
            obuntu_abi_swift::metadata::register_host_generic_name(mangled, d as *const c_void);
            d
        }
        _ => alloc_nominal_descriptor(kind_flags(mangled), name) as usize,
    };
    let meta = match layout {
        Layout::Pod(size, align, xi) => {
            let kind = if mangled.ends_with('O') { KIND_ENUM } else { KIND_STRUCT };
            alloc_type_metadata_with_vwt(make_pod_vwt_with_xi(size, align, xi), kind, desc as *const c_void, 0, 0) as usize
        }
        Layout::Object => {
            alloc_type_metadata_with_vwt(make_class_existential_vwt(8), KIND_STRUCT, desc as *const c_void, 0, 0) as usize
        }
        Layout::Fields(fields) => host_struct_metadata(desc as *const c_void, &[], &fields()) as usize,
        Layout::Cases(n) => host_enum_metadata(desc as *const c_void, &[], &[], n) as usize,
        Layout::Enum(payloads, empty) => host_enum_metadata(desc as *const c_void, &[], &payloads(), empty) as usize,
        Layout::Generic(_, _) | Layout::GenericEnum(_, _, _) | Layout::GenericClass(_) => 0,
    };
    if meta != 0 {
        register_mangled_type(mangled, meta as *const c_void);
    }
    let mut r = registry().lock().unwrap();
    let i = r.entries.len();
    r.entries.push(TypeEntry { mangled, name, desc, meta, layout });
    r.by_mangled.insert(mangled, i);
    r.by_desc.insert(desc, i);
    i
}

/// Descriptor of a defined type.
pub fn desc(mangled: &str) -> usize {
    let r = registry().lock().unwrap();
    r.by_mangled.get(mangled).map(|&i| r.entries[i].desc).unwrap_or(0)
}

/// All defined `(mangled_name, type_descriptor)` pairs in the SwiftUI registry.
pub fn all_descriptors() -> Vec<(&'static str, usize)> {
    let r = registry().lock().unwrap();
    r.entries.iter().map(|e| (e.mangled, e.desc)).collect()
}

/// Metadata of a non-generic defined type.
pub fn meta(mangled: &str) -> usize {
    let r = registry().lock().unwrap();
    r.by_mangled.get(mangled).map(|&i| r.entries[i].meta).unwrap_or(0)
}

/// Metadata of a generic defined type with generic arguments `args`.
pub fn generic(mangled: &str, args: &[usize]) -> usize {
    let d = desc(mangled);
    if d == 0 {
        return 0;
    }
    let key = obuntu_abi_swift::metadata::host_generic_key_args(d as *const c_void, args).unwrap_or_else(|| args.to_vec());
    let ptrs: Vec<*const c_void> = key.iter().map(|&a| a as *const c_void).collect();
    obuntu_abi_swift::metadata::swift_getGenericMetadata(0, ptrs.as_ptr(), d as *const c_void).value as usize
}

/// The defined type a metadata belongs to, by mangled name.
pub fn type_of(meta: usize) -> Option<&'static str> {
    if meta < 0x1000 {
        return None;
    }
    let d = obuntu_abi_swift::metadata::swift_getTypeContextDescriptor(meta as *const c_void) as usize;
    let r = registry().lock().unwrap();
    r.by_desc.get(&d).map(|&i| r.entries[i].mangled)
}

/// How many types a type here is made with.
pub fn generic_count(meta: usize) -> usize {
    if meta < 0x1000 {
        return 0;
    }
    let d = obuntu_abi_swift::metadata::swift_getTypeContextDescriptor(meta as *const c_void) as usize;
    let r = registry().lock().unwrap();
    match r.by_desc.get(&d).map(|&i| &r.entries[i].layout) {
        Some(Layout::Generic(n, _) | Layout::GenericEnum(n, _, _) | Layout::GenericClass(n)) => *n,
        _ => 0,
    }
}

/// Generic argument `i` of a struct/enum metadata.
pub fn arg(meta: usize, i: usize) -> usize {
    unsafe { *((meta as *const usize).add(2 + i)) }
}

// --- Common field types ---

fn known(key: &str) -> usize {
    lookup_known_mangled_type(key).map(|m| m as usize).unwrap_or_else(|| panic!("missing metadata for {key}"))
}

pub fn cgfloat() -> usize {
    lookup_known_mangled_type("12CoreGraphics7CGFloatV").map(|m| m as usize).unwrap_or_else(|| known("Sd"))
}
pub fn opt_cgfloat() -> usize {
    make_optional_metadata(cgfloat() as *const c_void) as usize
}
pub fn bool_t() -> usize {
    known("Sb")
}
pub fn int_t() -> usize {
    known("Si")
}
pub fn string_t() -> usize {
    known("SS")
}
pub fn array_t() -> usize {
    known("Sa")
}
pub fn closure_t() -> usize {
    known("__thick_fn")
}
pub fn opt_closure_t() -> usize {
    make_optional_metadata(closure_t() as *const c_void) as usize
}
pub fn object_t() -> usize {
    obuntu_abi_swift::stdlib::stdlib_types().t_any_object_meta as usize
}
pub fn pod(size: usize, align: usize) -> usize {
    static CACHE: OnceLock<Mutex<HashMap<(usize, usize), usize>>> = OnceLock::new();
    let mut c = CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
    *c.entry((size, align)).or_insert_with(|| {
        alloc_type_metadata_with_vwt(make_pod_vwt_with_xi(size, align, 0), KIND_STRUCT, std::ptr::null(), 0, 0) as usize
    })
}

// --- Metadata accessors ---

type AccessorFn = extern "C" fn(usize, usize, usize, usize) -> MetadataResponse;

/// Accessor `I` serves the `I`-th defined type: the metadata of a non-generic type, or for
/// a generic type with `n` parameters the instantiation with the arguments passed directly
/// (`n <= 3`) or through a buffer.
extern "C" fn ma<const I: usize>(_request: usize, a0: usize, a1: usize, a2: usize) -> MetadataResponse {
    let (desc, meta, layout) = {
        let r = registry().lock().unwrap();
        match r.entries.get(I) {
            Some(e) => (e.desc, e.meta, e.layout),
            None => return MetadataResponse { value: std::ptr::null(), state: 0 },
        }
    };
    if meta != 0 {
        return MetadataResponse { value: meta as *const c_void, state: 0 };
    }
    let _ = layout;
    // Accessors receive the key arguments: up to three directly, more through a buffer.
    let n = obuntu_abi_swift::metadata::host_generic_key_count(desc as *const c_void).unwrap_or(0);
    let direct = [a0, a1, a2];
    let ptr: *const *const c_void =
        if n <= 3 { direct.as_ptr() as *const *const c_void } else { a0 as *const *const c_void };
    obuntu_abi_swift::metadata::swift_getGenericMetadata(0, ptr, desc as *const c_void)
}

static ACCESSORS: [AccessorFn; 384] = [ma::<0>, ma::<1>, ma::<2>, ma::<3>, ma::<4>, ma::<5>, ma::<6>, ma::<7>, ma::<8>, ma::<9>, ma::<10>, ma::<11>, ma::<12>, ma::<13>, ma::<14>, ma::<15>, ma::<16>, ma::<17>, ma::<18>, ma::<19>, ma::<20>, ma::<21>, ma::<22>, ma::<23>, ma::<24>, ma::<25>, ma::<26>, ma::<27>, ma::<28>, ma::<29>, ma::<30>, ma::<31>, ma::<32>, ma::<33>, ma::<34>, ma::<35>, ma::<36>, ma::<37>, ma::<38>, ma::<39>, ma::<40>, ma::<41>, ma::<42>, ma::<43>, ma::<44>, ma::<45>, ma::<46>, ma::<47>, ma::<48>, ma::<49>, ma::<50>, ma::<51>, ma::<52>, ma::<53>, ma::<54>, ma::<55>, ma::<56>, ma::<57>, ma::<58>, ma::<59>, ma::<60>, ma::<61>, ma::<62>, ma::<63>, ma::<64>, ma::<65>, ma::<66>, ma::<67>, ma::<68>, ma::<69>, ma::<70>, ma::<71>, ma::<72>, ma::<73>, ma::<74>, ma::<75>, ma::<76>, ma::<77>, ma::<78>, ma::<79>, ma::<80>, ma::<81>, ma::<82>, ma::<83>, ma::<84>, ma::<85>, ma::<86>, ma::<87>, ma::<88>, ma::<89>, ma::<90>, ma::<91>, ma::<92>, ma::<93>, ma::<94>, ma::<95>, ma::<96>, ma::<97>, ma::<98>, ma::<99>, ma::<100>, ma::<101>, ma::<102>, ma::<103>, ma::<104>, ma::<105>, ma::<106>, ma::<107>, ma::<108>, ma::<109>, ma::<110>, ma::<111>, ma::<112>, ma::<113>, ma::<114>, ma::<115>, ma::<116>, ma::<117>, ma::<118>, ma::<119>, ma::<120>, ma::<121>, ma::<122>, ma::<123>, ma::<124>, ma::<125>, ma::<126>, ma::<127>, ma::<128>, ma::<129>, ma::<130>, ma::<131>, ma::<132>, ma::<133>, ma::<134>, ma::<135>, ma::<136>, ma::<137>, ma::<138>, ma::<139>, ma::<140>, ma::<141>, ma::<142>, ma::<143>, ma::<144>, ma::<145>, ma::<146>, ma::<147>, ma::<148>, ma::<149>, ma::<150>, ma::<151>, ma::<152>, ma::<153>, ma::<154>, ma::<155>, ma::<156>, ma::<157>, ma::<158>, ma::<159>, ma::<160>, ma::<161>, ma::<162>, ma::<163>, ma::<164>, ma::<165>, ma::<166>, ma::<167>, ma::<168>, ma::<169>, ma::<170>, ma::<171>, ma::<172>, ma::<173>, ma::<174>, ma::<175>, ma::<176>, ma::<177>, ma::<178>, ma::<179>, ma::<180>, ma::<181>, ma::<182>, ma::<183>, ma::<184>, ma::<185>, ma::<186>, ma::<187>, ma::<188>, ma::<189>, ma::<190>, ma::<191>, ma::<192>, ma::<193>, ma::<194>, ma::<195>, ma::<196>, ma::<197>, ma::<198>, ma::<199>, ma::<200>, ma::<201>, ma::<202>, ma::<203>, ma::<204>, ma::<205>, ma::<206>, ma::<207>, ma::<208>, ma::<209>, ma::<210>, ma::<211>, ma::<212>, ma::<213>, ma::<214>, ma::<215>, ma::<216>, ma::<217>, ma::<218>, ma::<219>, ma::<220>, ma::<221>, ma::<222>, ma::<223>, ma::<224>, ma::<225>, ma::<226>, ma::<227>, ma::<228>, ma::<229>, ma::<230>, ma::<231>, ma::<232>, ma::<233>, ma::<234>, ma::<235>, ma::<236>, ma::<237>, ma::<238>, ma::<239>, ma::<240>, ma::<241>, ma::<242>, ma::<243>, ma::<244>, ma::<245>, ma::<246>, ma::<247>, ma::<248>, ma::<249>, ma::<250>, ma::<251>, ma::<252>, ma::<253>, ma::<254>, ma::<255>, ma::<256>, ma::<257>, ma::<258>, ma::<259>, ma::<260>, ma::<261>, ma::<262>, ma::<263>, ma::<264>, ma::<265>, ma::<266>, ma::<267>, ma::<268>, ma::<269>, ma::<270>, ma::<271>, ma::<272>, ma::<273>, ma::<274>, ma::<275>, ma::<276>, ma::<277>, ma::<278>, ma::<279>, ma::<280>, ma::<281>, ma::<282>, ma::<283>, ma::<284>, ma::<285>, ma::<286>, ma::<287>, ma::<288>, ma::<289>, ma::<290>, ma::<291>, ma::<292>, ma::<293>, ma::<294>, ma::<295>, ma::<296>, ma::<297>, ma::<298>, ma::<299>, ma::<300>, ma::<301>, ma::<302>, ma::<303>, ma::<304>, ma::<305>, ma::<306>, ma::<307>, ma::<308>, ma::<309>, ma::<310>, ma::<311>, ma::<312>, ma::<313>, ma::<314>, ma::<315>, ma::<316>, ma::<317>, ma::<318>, ma::<319>, ma::<320>, ma::<321>, ma::<322>, ma::<323>, ma::<324>, ma::<325>, ma::<326>, ma::<327>, ma::<328>, ma::<329>, ma::<330>, ma::<331>, ma::<332>, ma::<333>, ma::<334>, ma::<335>, ma::<336>, ma::<337>, ma::<338>, ma::<339>, ma::<340>, ma::<341>, ma::<342>, ma::<343>, ma::<344>, ma::<345>, ma::<346>, ma::<347>, ma::<348>, ma::<349>, ma::<350>, ma::<351>, ma::<352>, ma::<353>, ma::<354>, ma::<355>, ma::<356>, ma::<357>, ma::<358>, ma::<359>, ma::<360>, ma::<361>, ma::<362>, ma::<363>, ma::<364>, ma::<365>, ma::<366>, ma::<367>, ma::<368>, ma::<369>, ma::<370>, ma::<371>, ma::<372>, ma::<373>, ma::<374>, ma::<375>, ma::<376>, ma::<377>, ma::<378>, ma::<379>, ma::<380>, ma::<381>, ma::<382>, ma::<383>];

/// Registers `Mn`, `N` and `Ma` symbols for every defined type.
pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let r = registry().lock().unwrap();
    assert!(r.entries.len() <= ACCESSORS.len(), "too many SwiftUI types for the accessor table");
    for (i, e) in r.entries.iter().enumerate() {
        let mn: &'static str = Box::leak(format!("_$s{}Mn", e.mangled).into_boxed_str());
        let ma: &'static str = Box::leak(format!("_$s{}Ma", e.mangled).into_boxed_str());
        syms.insert(mn, e.desc);
        syms.insert(ma, ACCESSORS[i] as usize);
        if e.meta != 0 {
            let n: &'static str = Box::leak(format!("_$s{}N", e.mangled).into_boxed_str());
            syms.insert(n, e.meta);
        }
    }
}
