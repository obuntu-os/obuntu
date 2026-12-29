//! In-memory `SwiftData` (`ModelContainer`, `ModelContext`, `FetchDescriptor`,
//! `ModelConfiguration`, `PersistentModel`, `BackingData`, `PersistentIdentifier`,
//! `Schema`), `Foundation.Predicate` / `PredicateExpressions`, and
//! `Foundation.AttributedString` / `AttributeContainer` / `AttributeScopes`.

use crate::conformance;
use crate::gtype;
use crate::hasher::SwiftHasher;
use crate::keypath;
use crate::metadata::{
    self, alloc_nominal_descriptor, alloc_protocol_with_requirements, intern_mangled_type,
    MetadataResponse, KIND_CLASS, KIND_ENUM, KIND_STRUCT, REQ_ASSOCIATED_CONFORMANCE,
    REQ_ASSOCIATED_TYPE, REQ_BASE_PROTOCOL, REQ_GETTER, REQ_INIT, REQ_INSTANCE,
    REQ_MODIFY_COROUTINE, REQ_SETTER,
};
use crate::rt::*;
use crate::stdlib::SwiftString;
use crate::stdlib_collections::slot;
use crate::swiftcc::SwiftFrame;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

// ============================================================================
// Stored typed Swift value (for BackingData and schema default values)
// ============================================================================

struct StoredVal {
    ty: u64,
    buf: u64,
}

unsafe impl Send for StoredVal {}
unsafe impl Sync for StoredVal {}

impl StoredVal {
    fn from_src(ty: u64, src: u64) -> Self {
        let sz = size_of(ty).max(1);
        let buf = alloc(sz, align_mask_of(ty));
        init_copy(ty, buf, src);
        Self { ty, buf }
    }

    fn from_object(ty: u64, obj: u64) -> Self {
        let buf = alloc(8, 7);
        if obj >= 0x1000 {
            retain(obj);
        }
        wr64(buf, obj);
        Self { ty, buf }
    }

    fn copy_to(&self, dst: u64) {
        init_copy(self.ty, dst, self.buf);
    }

    fn read_object(&self) -> u64 {
        let obj = rd64(self.buf);
        if obj >= 0x1000 {
            retain(obj);
        }
        obj
    }
}

impl Drop for StoredVal {
    fn drop(&mut self) {
        if self.buf != 0 {
            if self.ty != 0 {
                destroy(self.ty, self.buf);
            }
            dealloc(self.buf);
            self.buf = 0;
        }
    }
}

// ============================================================================
// SwiftData state: BackingState, ModelContext, ModelContainer, FetchDescriptor
// ============================================================================

static NEXT_PERSISTENT_ID: AtomicU64 = AtomicU64::new(1);

struct BackingState {
    id: u64,
    values: Mutex<HashMap<u64, StoredVal>>,
}

impl BackingState {
    fn new() -> Self {
        Self {
            id: NEXT_PERSISTENT_ID.fetch_add(1, Ordering::Relaxed),
            values: Mutex::new(HashMap::new()),
        }
    }
}

struct ContextState {
    /// Stored models keyed by concrete model metadata pointer.
    models: Mutex<HashMap<u64, Vec<u64>>>,
}

impl Drop for ContextState {
    fn drop(&mut self) {
        let map = self.models.lock().unwrap();
        for list in map.values() {
            for &obj in list {
                if obj >= 0x1000 {
                    release(obj);
                }
            }
        }
    }
}

struct ContainerState {
    main_context: u64, // retained ModelContext box pointer
}

impl Drop for ContainerState {
    fn drop(&mut self) {
        if self.main_context >= 0x1000 {
            release(self.main_context);
        }
    }
}

#[derive(Clone)]
struct FetchDescState {
    predicate: Option<Arc<PredNode>>,
}

// Schema default values recorded from `Schema.PropertyMetadata(name:keypath:defaultValue:metadata:)`.
fn schema_defaults() -> &'static Mutex<HashMap<u64, Arc<StoredVal>>> {
    static MAP: OnceLock<Mutex<HashMap<u64, Arc<StoredVal>>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

// Fallback per-model backing map in case a model's backing data is accessed without a PM witness.
fn fallback_backing_map() -> &'static Mutex<HashMap<u64, Arc<BackingState>>> {
    static MAP: OnceLock<Mutex<HashMap<u64, Arc<BackingState>>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

// ============================================================================
// Foundation.Predicate AST
// ============================================================================

#[derive(Clone)]
enum PredNode {
    Variable {
        ty: u64,
    },
    KeyPath {
        root: Arc<PredNode>,
        kp: u64,
        value_ty: u64,
    },
    NilLiteral {
        wrapped_ty: u64,
    },
    Equal {
        lhs: Arc<PredNode>,
        rhs: Arc<PredNode>,
        value_ty: u64,
        eq_wt: u64,
    },
    OptionalFlatMap {
        wrapped: Arc<PredNode>,
        rhs: Arc<PredNode>,
        wrapped_ty: u64,
        result_ty: u64,
    },
    True,
}

impl PredNode {
    /// Evaluate this predicate expression against `input_obj` (the model object), writing the
    /// result into a freshly allocated `StoredVal`.
    fn eval(&self, input_obj: u64, input_ty: u64, bound_opt: Option<&StoredVal>) -> Option<StoredVal> {
        match self {
            PredNode::True => {
                let b = alloc(1, 0);
                wr8(b, 1);
                Some(StoredVal { ty: known_type("Sb"), buf: b })
            }
            PredNode::Variable { ty } => {
                if let Some(b) = bound_opt {
                    if b.ty == *ty {
                        return Some(StoredVal::from_src(b.ty, b.buf));
                    }
                }
                if input_obj >= 0x1000 {
                    Some(StoredVal::from_object(if *ty != 0 { *ty } else { input_ty }, input_obj))
                } else {
                    None
                }
            }
            PredNode::KeyPath { root, kp, value_ty } => {
                let r = root.eval(input_obj, input_ty, bound_opt)?;
                let vt = if *value_ty != 0 { *value_ty } else { keypath::value_type(*kp) };
                if vt == 0 {
                    return None;
                }
                let sz = size_of(vt).max(1);
                let out = alloc(sz, align_mask_of(vt));
                keypath::get(out, r.buf, *kp);
                Some(StoredVal { ty: vt, buf: out })
            }
            PredNode::NilLiteral { wrapped_ty } => {
                let opt_ty = optional_of(*wrapped_ty);
                let sz = size_of(opt_ty).max(1);
                let out = alloc(sz, align_mask_of(opt_ty));
                store_nil(*wrapped_ty, out, true);
                Some(StoredVal { ty: opt_ty, buf: out })
            }
            PredNode::Equal { lhs, rhs, value_ty, eq_wt } => {
                let l = lhs.eval(input_obj, input_ty, bound_opt)?;
                let r = rhs.eval(input_obj, input_ty, bound_opt)?;
                let vt = if *value_ty != 0 { *value_ty } else { l.ty };
                let eq = if *eq_wt >= 0x1000 {
                    let eq_fn = rd64(*eq_wt + 8);
                    if eq_fn >= 0x1000 {
                        call(eq_fn, vt, 0, &[l.buf, r.buf, vt, *eq_wt]).ints[0] & 1 != 0
                    } else {
                        rd64(l.buf) == rd64(r.buf)
                    }
                } else {
                    let sz = size_of(vt);
                    if sz == 0 {
                        true
                    } else {
                        let ls = unsafe { std::slice::from_raw_parts(l.buf as *const u8, sz) };
                        let rs = unsafe { std::slice::from_raw_parts(r.buf as *const u8, sz) };
                        ls == rs
                    }
                };
                let b = alloc(1, 0);
                wr8(b, u8::from(eq));
                Some(StoredVal { ty: known_type("Sb"), buf: b })
            }
            PredNode::OptionalFlatMap { wrapped, rhs, wrapped_ty, result_ty } => {
                let w = wrapped.eval(input_obj, input_ty, bound_opt)?;
                if is_nil(*wrapped_ty, w.buf) {
                    let opt_res = optional_of(*result_ty);
                    let sz = size_of(opt_res).max(1);
                    let out = alloc(sz, align_mask_of(opt_res));
                    store_nil(*result_ty, out, true);
                    return Some(StoredVal { ty: opt_res, buf: out });
                }
                let inner = StoredVal::from_src(*wrapped_ty, w.buf);
                rhs.eval(input_obj, input_ty, Some(&inner))
            }
        }
    }

    fn eval_bool(&self, input_obj: u64, input_ty: u64) -> bool {
        self.eval(input_obj, input_ty, None)
            .map(|v| rd8(v.buf) != 0)
            .unwrap_or(true)
    }
}

// ============================================================================
// Foundation.AttributedString state
// ============================================================================

struct AttrStrState {
    text: String,
}

struct AttrSubState {
    _parent: u64,
    _start: usize,
    _end: usize,
}

// ============================================================================
// Type metadata, descriptors, protocols & conformances
// ============================================================================

#[allow(dead_code)]
struct SwiftDataTypes {
    // SwiftData protocols
    p_persistent_model: u64,
    pm_reqs: Vec<usize>,
    p_backing_data: u64,
    p_schema_property: u64,
    p_relationship_collection: u64,
    // SwiftData box classes & value types
    backing_box: BoxClass<Arc<BackingState>>,
    default_backing_desc: u64,
    default_backing_mc: u64,
    create_backing_qomq: u64,
    context_box: BoxClass<ContextState>,
    container_box: BoxClass<ContainerState>,
    fetch_desc_box: BoxClass<FetchDescState>,
    fetch_desc_desc: u64,
    model_config_desc: u64,
    model_config_meta: u64,
    cloudkit_db_desc: u64,
    cloudkit_db_meta: u64,
    persistent_id_desc: u64,
    persistent_id_meta: u64,
    persistent_id_sh_mc: u64,
    schema_prop_meta_desc: u64,
    schema_prop_meta_meta: u64,
    schema_rel_desc: u64,
    schema_rel_meta: u64,
    schema_rel_sp_mc: u64,
    delete_rule_desc: u64,
    delete_rule_meta: u64,
    array_rel_coll_mc: u64,
    // Predicate types & protocols
    pred_box: BoxClass<Arc<PredNode>>,
    p_pred_expr: u64,
    p_std_pred_expr: u64,
    pred_desc: u64,
    pe_var_desc: u64,
    pe_var_pe_mc: u64,
    pe_var_spe_mc: u64,
    pe_kp_desc: u64,
    pe_kp_pe_mc: u64,
    pe_kp_spe_mc: u64,
    pe_nil_desc: u64,
    pe_nil_pe_mc: u64,
    pe_nil_spe_mc: u64,
    pe_eq_desc: u64,
    pe_eq_spe_mc: u64,
    pe_flat_desc: u64,
    pe_flat_pe_mc: u64,
    pe_flat_spe_mc: u64,
    // AttributedString types & scopes
    attr_str_box: BoxClass<Mutex<AttrStrState>>,
    attr_str_desc: u64,
    attr_str_meta: u64,
    attr_str_sq_mc: u64,
    attr_str_sh_mc: u64,
    attr_str_proto_mc: u64,
    attr_idx_desc: u64,
    attr_idx_meta: u64,
    attr_idx_sq_mc: u64,
    attr_idx_sl_mc: u64,
    attr_fmt_opts_desc: u64,
    attr_fmt_opts_meta: u64,
    attr_container_box: BoxClass<u64>,
    attr_container_desc: u64,
    attr_container_meta: u64,
    attr_builder_desc: u64,
    attr_sub_box: BoxClass<AttrSubState>,
    attr_sub_desc: u64,
    attr_sub_meta: u64,
    attr_dynamic_lookup_desc: u64,
    attr_scope_fnd_desc: u64,
    attr_scope_appkit_desc: u64,
    attr_scope_swiftui_desc: u64,
    p_attr_str_key: u64,
    p_attr_str_proto: u64,
    scope_keys: Vec<(&'static str, &'static str, &'static str, u64, u64, u64)>,
}

static SD_TYPES: OnceLock<SwiftDataTypes> = OnceLock::new();

// Requirement indices in `PersistentModel` witness table (1-based: slot 0 is conformance desc):
const PM_REQ_PERSISTENT_BACKING_GET: usize = 5;

fn build_box_generic(desc: *const c_void, key: &[usize], box_md: u64) -> *const c_void {
    crate::tuple_meta::host_struct_metadata(desc, key, &[box_md as usize])
}

fn build_default_backing(desc: *const c_void, key: &[usize]) -> *const c_void {
    build_box_generic(desc, key, sd_types().backing_box.md)
}

fn build_fetch_desc(desc: *const c_void, key: &[usize]) -> *const c_void {
    build_box_generic(desc, key, sd_types().fetch_desc_box.md)
}

fn build_pred_generic(desc: *const c_void, key: &[usize]) -> *const c_void {
    build_box_generic(desc, key, sd_types().pred_box.md)
}

fn build_attr_builder(desc: *const c_void, key: &[usize]) -> *const c_void {
    build_box_generic(desc, key, sd_types().attr_container_box.md)
}

fn resolve_create_backing_opaque(_desc: usize, args: &[usize], index: usize) -> Option<usize> {
    let t = sd_types();
    let model_ty = args.get(1).or_else(|| args.first()).copied().filter(|&m| m >= 0x1000)?;
    let backing_md = gtype::access(t.default_backing_desc, [model_ty, 0, 0]).value as usize;
    if index == 0 {
        Some(backing_md)
    } else {
        Some(conforms(backing_md as u64, t.p_backing_data) as usize)
    }
}

fn sd_types() -> &'static SwiftDataTypes {
    SD_TYPES.get_or_init(|| {
        let sd_mod = gtype::module_descriptor("SwiftData");
        let fnd_mod = gtype::module_descriptor("Foundation");

        // --- PersistentModel protocol ---
        // Order matches: 3 base protocols, 1 assoc type, 1 assoc conformance,
        // 3 persistentBackingData accessors (get=5, set=6, modify=7), init(backingData:), schemaMetadata.get
        let pm_req_specs: &[(u32, usize)] = &[
            (REQ_BASE_PROTOCOL, 0),                    // 0: Observation.Observable
            (REQ_BASE_PROTOCOL, 0),                    // 1: Hashable
            (REQ_BASE_PROTOCOL, 0),                    // 2: Identifiable
            (REQ_ASSOCIATED_TYPE, 0),                  // 3: associatedtype Root
            (REQ_ASSOCIATED_CONFORMANCE, 0),           // 4: Root: PersistentModel
            (REQ_GETTER | REQ_INSTANCE, 0),            // 5: persistentBackingData.get
            (REQ_SETTER | REQ_INSTANCE, 0),            // 6: persistentBackingData.set
            (REQ_MODIFY_COROUTINE | REQ_INSTANCE, 0),  // 7: persistentBackingData.modify
            (REQ_INIT, 0),                             // 8: init(backingData:)
            (REQ_GETTER, 0),                           // 9: static schemaMetadata.get
        ];
        let (p_pm, pm_reqs) = alloc_protocol_with_requirements("PersistentModel", pm_req_specs, &[]);
        metadata::register_known_protocol("9SwiftData15PersistentModelP", p_pm);

        let (p_bd, _) = alloc_protocol_with_requirements("BackingData", &[], &[]);
        metadata::register_known_protocol("9SwiftData07BackingB0P", p_bd);

        let (p_sp, _) = alloc_protocol_with_requirements("SchemaProperty", &[], &[]);
        metadata::register_known_protocol("9SwiftData14SchemaPropertyP", p_sp);

        let (p_rc, _) = alloc_protocol_with_requirements("RelationshipCollection", &[], &[]);
        metadata::register_known_protocol("9SwiftData22RelationshipCollectionP", p_rc);

        // --- Box classes ---
        let backing_box = BoxClass::new("SwiftData.DefaultBackingDataBox");
        let context_box = BoxClass::new("SwiftData.ModelContext");
        let container_box = BoxClass::new("SwiftData.ModelContainer");
        let fetch_desc_box = BoxClass::new("SwiftData.FetchDescriptorBox");

        let default_backing_desc =
            gtype::struct_descriptor(sd_mod, "DefaultBackingData", 1, &[], 1, build_default_backing);
        let default_backing_mc =
            conformance::define(default_backing_desc, p_bd as u64, None, |_| Vec::new());

        // `createBackingData()` opaque return type descriptor (`QOMQ`)
        let create_backing_qomq = gtype::opaque_descriptor(2, b"\0");
        metadata::register_host_opaque_type(create_backing_qomq as usize, 2, resolve_create_backing_opaque);

        let fetch_desc_desc =
            gtype::struct_descriptor(sd_mod, "FetchDescriptor", 1, &[], 1, build_fetch_desc);

        // ModelConfiguration (16 bytes POD), CloudKitDatabase (8 bytes POD)
        let model_config_desc = alloc_nominal_descriptor(0x0000_0051, "ModelConfiguration") as u64;
        let (model_config_meta, _) = intern_mangled_type(
            "9SwiftData18ModelConfigurationV",
            KIND_STRUCT,
            16,
            8,
            model_config_desc as *const c_void,
        );
        let cloudkit_db_desc = alloc_nominal_descriptor(0x0000_0051, "CloudKitDatabase") as u64;
        let (cloudkit_db_meta, _) = intern_mangled_type(
            "9SwiftData18ModelConfigurationV16CloudKitDatabaseV",
            KIND_STRUCT,
            8,
            8,
            cloudkit_db_desc as *const c_void,
        );

        // PersistentIdentifier (8 bytes u64) + Equatable / Hashable
        let persistent_id_desc = alloc_nominal_descriptor(0x0000_0051, "PersistentIdentifier") as u64;
        let (persistent_id_meta, _) = intern_mangled_type(
            "9SwiftData20PersistentIdentifierV",
            KIND_STRUCT,
            8,
            8,
            persistent_id_desc as *const c_void,
        );
        let _pid_sq = conformance::define(persistent_id_desc, known_protocol("SQ"), None, |_| {
            vec![(slot("_$sSQ2eeoiySbx_xtFZTq"), crate::swift_entry_addr!(obuntu_aot_sd_pid_eq_w) as u64)]
        });
        let persistent_id_sh_mc = conformance::define(persistent_id_desc, known_protocol("SH"), None, |ty| {
            vec![
                (slot("_$sSHSQTb"), conforms(ty, known_protocol("SQ"))),
                (slot("_$sSH9hashValueSivgTq"), crate::swift_entry_addr!(obuntu_aot_sd_pid_hash_val) as u64),
                (slot("_$sSH4hash4intoys6HasherVz_tFTq"), crate::swift_entry_addr!(obuntu_aot_sd_pid_hash_into) as u64),
                (slot("_$sSH13_rawHashValue4seedS2i_tFTq"), crate::swift_entry_addr!(obuntu_aot_sd_pid_raw_hash) as u64),
            ]
        });

        // Schema.PropertyMetadata (24 bytes POD), Schema.Relationship (class), DeleteRule (1 byte enum)
        let schema_prop_meta_desc = alloc_nominal_descriptor(0x0000_0051, "PropertyMetadata") as u64;
        let (schema_prop_meta_meta, _) = intern_mangled_type(
            "9SwiftData6SchemaC16PropertyMetadataV",
            KIND_STRUCT,
            24,
            8,
            schema_prop_meta_desc as *const c_void,
        );
        let schema_rel_desc = alloc_nominal_descriptor(0x0000_0050, "Relationship") as u64;
        let (schema_rel_meta, _) = intern_mangled_type(
            "9SwiftData6SchemaC12RelationshipC",
            KIND_CLASS,
            24,
            8,
            schema_rel_desc as *const c_void,
        );
        let schema_rel_sp_mc =
            conformance::define(schema_rel_desc, p_sp as u64, None, |_| Vec::new());

        let delete_rule_desc = alloc_nominal_descriptor(0x0000_0052, "DeleteRule") as u64;
        let (delete_rule_meta, _) = intern_mangled_type(
            "9SwiftData6SchemaC12RelationshipC10DeleteRuleO",
            KIND_ENUM,
            1,
            1,
            delete_rule_desc as *const c_void,
        );

        // Array: RelationshipCollection
        let arr_desc = descriptor_of(crate::stdlib::stdlib_types().t_array.meta as u64);
        let array_rel_coll_mc =
            conformance::define(arr_desc, p_rc as u64, None, |_| Vec::new());

        // --- Foundation.Predicate & PredicateExpressions ---
        let pred_box = BoxClass::new("Foundation.PredicateBox");
        let (p_pred_expr, _) = alloc_protocol_with_requirements("PredicateExpression", &[], &[]);
        metadata::register_known_protocol("10Foundation19PredicateExpressionP", p_pred_expr);
        let (p_std_pred_expr, _) =
            alloc_protocol_with_requirements("StandardPredicateExpression", &[], &[]);
        metadata::register_known_protocol("10Foundation27StandardPredicateExpressionP", p_std_pred_expr);

        let pred_desc = gtype::struct_pack_descriptor(fnd_mod, "Predicate", 1, build_pred_generic);
        let pe_ns = gtype::plain_descriptor(fnd_mod, "PredicateExpressions", true);
        let pe_var_desc = gtype::struct_descriptor(pe_ns, "Variable", 1, &[], 1, build_pred_generic);
        let pe_kp_desc = gtype::struct_descriptor(pe_ns, "KeyPath", 2, &[], 1, build_pred_generic);
        let pe_nil_desc = gtype::struct_descriptor(pe_ns, "NilLiteral", 1, &[], 1, build_pred_generic);
        let pe_eq_desc = gtype::struct_descriptor(pe_ns, "Equal", 2, &[], 1, build_pred_generic);
        let pe_flat_desc = gtype::struct_descriptor(pe_ns, "OptionalFlatMap", 4, &[], 1, build_pred_generic);

        let pe_var_pe_mc = conformance::define(pe_var_desc, p_pred_expr as u64, None, |_| Vec::new());
        let pe_var_spe_mc = conformance::define(pe_var_desc, p_std_pred_expr as u64, None, |_| Vec::new());
        let pe_kp_pe_mc = conformance::define(pe_kp_desc, p_pred_expr as u64, None, |_| Vec::new());
        let pe_kp_spe_mc = conformance::define(pe_kp_desc, p_std_pred_expr as u64, None, |_| Vec::new());
        let pe_nil_pe_mc = conformance::define(pe_nil_desc, p_pred_expr as u64, None, |_| Vec::new());
        let pe_nil_spe_mc = conformance::define(pe_nil_desc, p_std_pred_expr as u64, None, |_| Vec::new());
        let pe_eq_spe_mc = conformance::define(pe_eq_desc, p_std_pred_expr as u64, None, |_| Vec::new());
        let pe_flat_pe_mc = conformance::define(pe_flat_desc, p_pred_expr as u64, None, |_| Vec::new());
        let pe_flat_spe_mc = conformance::define(pe_flat_desc, p_std_pred_expr as u64, None, |_| Vec::new());

        // --- Foundation.AttributedString & AttributeContainer & AttributeScopes ---
        let attr_str_box = BoxClass::new("Foundation.AttributedStringBox");
        let attr_str_desc = gtype::plain_descriptor(fnd_mod, "AttributedString", false);
        let attr_str_meta = crate::tuple_meta::host_struct_metadata(
            attr_str_desc as *const c_void,
            &[],
            &[attr_str_box.md as usize],
        ) as u64;
        metadata::register_mangled_type("10Foundation16AttributedStringV", attr_str_meta as *const c_void);

        let (p_attr_str_key, _) = alloc_protocol_with_requirements("AttributedStringKey", &[], &[]);
        let (p_attr_str_proto, _) = alloc_protocol_with_requirements("AttributedStringProtocol", &[], &[]);

        let attr_str_sq_mc = conformance::define(attr_str_desc, known_protocol("SQ"), None, |_| {
            vec![(slot("_$sSQ2eeoiySbx_xtFZTq"), crate::swift_entry_addr!(obuntu_aot_attr_str_eq) as u64)]
        });
        let attr_str_sh_mc = conformance::define(attr_str_desc, known_protocol("SH"), None, |ty| {
            vec![
                (slot("_$sSHSQTb"), conforms(ty, known_protocol("SQ"))),
                (slot("_$sSH9hashValueSivgTq"), crate::swift_entry_addr!(obuntu_aot_attr_str_hash_val) as u64),
                (slot("_$sSH4hash4intoys6HasherVz_tFTq"), crate::swift_entry_addr!(obuntu_aot_attr_str_hash_into) as u64),
                (slot("_$sSH13_rawHashValue4seedS2i_tFTq"), crate::swift_entry_addr!(obuntu_aot_attr_str_raw_hash) as u64),
            ]
        });
        let attr_str_proto_mc =
            conformance::define(attr_str_desc, p_attr_str_proto as u64, None, |_| Vec::new());

        let attr_idx_desc = alloc_nominal_descriptor(0x0000_0051, "Index") as u64;
        let (attr_idx_meta, _) = intern_mangled_type(
            "10Foundation16AttributedStringV5IndexV",
            KIND_STRUCT,
            8,
            8,
            attr_idx_desc as *const c_void,
        );
        let attr_idx_sq_mc = conformance::define(attr_idx_desc, known_protocol("SQ"), None, |_| {
            vec![(slot("_$sSQ2eeoiySbx_xtFZTq"), crate::swift_entry_addr!(obuntu_aot_sd_pid_eq_w) as u64)]
        });
        let attr_idx_sl_mc = conformance::define(attr_idx_desc, known_protocol("SL"), None, |ty| {
            vec![
                (slot("_$sSLSQTb"), conforms(ty, known_protocol("SQ"))),
                (slot("_$sSL1loiySbx_xtFZTq"), crate::swift_entry_addr!(obuntu_aot_attr_idx_lt) as u64),
                (slot("_$sSL2leoiySbx_xtFZTq"), crate::swift_entry_addr!(obuntu_aot_attr_idx_le) as u64),
                (slot("_$sSL2geoiySbx_xtFZTq"), crate::swift_entry_addr!(obuntu_aot_attr_idx_ge) as u64),
                (slot("_$sSL1goiySbx_xtFZTq"), crate::swift_entry_addr!(obuntu_aot_attr_idx_gt) as u64),
            ]
        });

        let attr_fmt_opts_desc = alloc_nominal_descriptor(0x0000_0051, "FormattingOptions") as u64;
        let (attr_fmt_opts_meta, _) = intern_mangled_type(
            "10Foundation16AttributedStringV17FormattingOptionsV",
            KIND_STRUCT,
            8,
            8,
            attr_fmt_opts_desc as *const c_void,
        );

        let attr_container_box = BoxClass::new("Foundation.AttributeContainerBox");
        let attr_container_desc = gtype::plain_descriptor(fnd_mod, "AttributeContainer", false);
        let attr_container_meta = crate::tuple_meta::host_struct_metadata(
            attr_container_desc as *const c_void,
            &[],
            &[attr_container_box.md as usize],
        ) as u64;
        metadata::register_mangled_type("10Foundation18AttributeContainerV", attr_container_meta as *const c_void);

        let attr_builder_desc = gtype::struct_descriptor(
            attr_container_desc,
            "Builder",
            1,
            &[(0, p_attr_str_key as u64)],
            1,
            build_attr_builder,
        );

        let attr_sub_box = BoxClass::new("Foundation.AttributedSubstringBox");
        let attr_sub_desc = gtype::plain_descriptor(fnd_mod, "AttributedSubstring", false);
        let attr_sub_meta = crate::tuple_meta::host_struct_metadata(
            attr_sub_desc as *const c_void,
            &[],
            &[attr_sub_box.md as usize],
        ) as u64;
        metadata::register_mangled_type("10Foundation19AttributedSubstringV", attr_sub_meta as *const c_void);

        let attr_dynamic_lookup_desc = gtype::plain_descriptor(fnd_mod, "AttributeDynamicLookup", true);
        let _ = intern_mangled_type(
            "10Foundation22AttributeDynamicLookupO",
            KIND_ENUM,
            0,
            1,
            attr_dynamic_lookup_desc as *const c_void,
        );
        let attr_scope_fnd_desc = gtype::plain_descriptor(fnd_mod, "FoundationAttributes", false);
        let _ = intern_mangled_type(
            "10Foundation15AttributeScopesO0A10AttributesV",
            KIND_STRUCT,
            0,
            1,
            attr_scope_fnd_desc as *const c_void,
        );
        let attr_scope_appkit_desc = gtype::plain_descriptor(fnd_mod, "AppKitAttributes", false);
        let _ = intern_mangled_type(
            "10Foundation15AttributeScopesO6AppKitE0dE10AttributesV",
            KIND_STRUCT,
            0,
            1,
            attr_scope_appkit_desc as *const c_void,
        );
        let attr_scope_swiftui_desc = gtype::plain_descriptor(fnd_mod, "SwiftUIAttributes", false);
        let _ = intern_mangled_type(
            "10Foundation15AttributeScopesO7SwiftUIE0D12UIAttributesV",
            KIND_STRUCT,
            0,
            1,
            attr_scope_swiftui_desc as *const c_void,
        );

        let scope_specs: &[(&'static str, &'static str, &'static str, &'static str)] = &[
            (
                "_$s10Foundation15AttributeScopesO0A10AttributesV024InlinePresentationIntentB0OMn",
                "_$s10Foundation15AttributeScopesO0A10AttributesV024InlinePresentationIntentB0ON",
                "_$s10Foundation15AttributeScopesO0A10AttributesV024InlinePresentationIntentB0OAA19AttributedStringKeyAAMc",
                "InlinePresentationIntentAttribute",
            ),
            (
                "_$s10Foundation15AttributeScopesO0A10AttributesV04LinkB0OMn",
                "_$s10Foundation15AttributeScopesO0A10AttributesV04LinkB0ON",
                "_$s10Foundation15AttributeScopesO0A10AttributesV04LinkB0OAA19AttributedStringKeyAAMc",
                "LinkAttribute",
            ),
            (
                "_$s10Foundation15AttributeScopesO0A10AttributesV09ByteCountB0OMn",
                "_$s10Foundation15AttributeScopesO0A10AttributesV09ByteCountB0ON",
                "_$s10Foundation15AttributeScopesO0A10AttributesV09ByteCountB0OAA19AttributedStringKeyAAMc",
                "ByteCountAttribute",
            ),
            (
                "_$s10Foundation15AttributeScopesO6AppKitE0dE10AttributesV015BackgroundColorB0OMn",
                "_$s10Foundation15AttributeScopesO6AppKitE0dE10AttributesV015BackgroundColorB0ON",
                "_$s10Foundation15AttributeScopesO6AppKitE0dE10AttributesV015BackgroundColorB0OAA19AttributedStringKeyADMc",
                "BackgroundColorAttribute",
            ),
            (
                "_$s10Foundation15AttributeScopesO6AppKitE0dE10AttributesV015ForegroundColorB0OMn",
                "_$s10Foundation15AttributeScopesO6AppKitE0dE10AttributesV015ForegroundColorB0ON",
                "_$s10Foundation15AttributeScopesO6AppKitE0dE10AttributesV015ForegroundColorB0OAA19AttributedStringKeyADMc",
                "ForegroundColorAttribute",
            ),
            (
                "_$s10Foundation15AttributeScopesO7SwiftUIE0D12UIAttributesV014UnderlineStyleB0OMn",
                "_$s10Foundation15AttributeScopesO7SwiftUIE0D12UIAttributesV014UnderlineStyleB0ON",
                "_$s10Foundation15AttributeScopesO7SwiftUIE0D12UIAttributesV014UnderlineStyleB0OAA19AttributedStringKeyADMc",
                "UnderlineStyleAttribute",
            ),
            (
                "_$s10Foundation15AttributeScopesO7SwiftUIE0D12UIAttributesV015BackgroundColorB0OMn",
                "_$s10Foundation15AttributeScopesO7SwiftUIE0D12UIAttributesV015BackgroundColorB0ON",
                "_$s10Foundation15AttributeScopesO7SwiftUIE0D12UIAttributesV015BackgroundColorB0OAA19AttributedStringKeyADMc",
                "BackgroundColorAttribute",
            ),
            (
                "_$s10Foundation15AttributeScopesO7SwiftUIE0D12UIAttributesV015ForegroundColorB0OMn",
                "_$s10Foundation15AttributeScopesO7SwiftUIE0D12UIAttributesV015ForegroundColorB0ON",
                "_$s10Foundation15AttributeScopesO7SwiftUIE0D12UIAttributesV015ForegroundColorB0OAA19AttributedStringKeyADMc",
                "ForegroundColorAttribute",
            ),
            (
                "_$s10Foundation15AttributeScopesO7SwiftUIE0D12UIAttributesV04FontB0OMn",
                "_$s10Foundation15AttributeScopesO7SwiftUIE0D12UIAttributesV04FontB0ON",
                "_$s10Foundation15AttributeScopesO7SwiftUIE0D12UIAttributesV04FontB0OAA19AttributedStringKeyADMc",
                "FontAttribute",
            ),
        ];
        let mut scope_keys = Vec::new();
        for &(mn_sym, n_sym, mc_sym, name) in scope_specs {
            let desc = alloc_nominal_descriptor(0x0000_0052, name) as u64;
            let mangled = n_sym.strip_prefix("_$s").unwrap().strip_suffix('N').unwrap();
            let (meta, _) = intern_mangled_type(mangled, KIND_ENUM, 0, 1, desc as *const c_void);
            let mc = conformance::define(desc, p_attr_str_key as u64, None, |_| Vec::new());
            scope_keys.push((mn_sym, n_sym, mc_sym, desc, meta as u64, mc));
        }

        SwiftDataTypes {
            p_persistent_model: p_pm as u64,
            pm_reqs,
            p_backing_data: p_bd as u64,
            p_schema_property: p_sp as u64,
            p_relationship_collection: p_rc as u64,
            backing_box,
            default_backing_desc,
            default_backing_mc,
            create_backing_qomq,
            context_box,
            container_box,
            fetch_desc_box,
            fetch_desc_desc,
            model_config_desc,
            model_config_meta: model_config_meta as u64,
            cloudkit_db_desc,
            cloudkit_db_meta: cloudkit_db_meta as u64,
            persistent_id_desc,
            persistent_id_meta: persistent_id_meta as u64,
            persistent_id_sh_mc,
            schema_prop_meta_desc,
            schema_prop_meta_meta: schema_prop_meta_meta as u64,
            schema_rel_desc,
            schema_rel_meta: schema_rel_meta as u64,
            schema_rel_sp_mc,
            delete_rule_desc,
            delete_rule_meta: delete_rule_meta as u64,
            array_rel_coll_mc,
            pred_box,
            p_pred_expr: p_pred_expr as u64,
            p_std_pred_expr: p_std_pred_expr as u64,
            pred_desc,
            pe_var_desc,
            pe_var_pe_mc,
            pe_var_spe_mc,
            pe_kp_desc,
            pe_kp_pe_mc,
            pe_kp_spe_mc,
            pe_nil_desc,
            pe_nil_pe_mc,
            pe_nil_spe_mc,
            pe_eq_desc,
            pe_eq_spe_mc,
            pe_flat_desc,
            pe_flat_pe_mc,
            pe_flat_spe_mc,
            attr_str_box,
            attr_str_desc,
            attr_str_meta,
            attr_str_sq_mc,
            attr_str_sh_mc,
            attr_str_proto_mc,
            attr_idx_desc,
            attr_idx_meta: attr_idx_meta as u64,
            attr_idx_sq_mc,
            attr_idx_sl_mc,
            attr_fmt_opts_desc,
            attr_fmt_opts_meta: attr_fmt_opts_meta as u64,
            attr_container_box,
            attr_container_desc,
            attr_container_meta,
            attr_builder_desc,
            attr_sub_box,
            attr_sub_desc,
            attr_sub_meta,
            attr_dynamic_lookup_desc,
            attr_scope_fnd_desc,
            attr_scope_appkit_desc,
            attr_scope_swiftui_desc,
            p_attr_str_key: p_attr_str_key as u64,
            p_attr_str_proto: p_attr_str_proto as u64,
            scope_keys,
        }
    })
}

// ============================================================================
// Helper: obtain BackingState for a PersistentModel instance
// ============================================================================

fn backing_for_model(model: u64, pm_wt: u64) -> Arc<BackingState> {
    let t = sd_types();
    if model >= 0x1000 && pm_wt >= 0x1000 {
        // Call the model's `persistentBackingData.getter` witness (slot 1 + PM_REQ_PERSISTENT_BACKING_GET)
        let getter = rd64(pm_wt + 8 * (1 + PM_REQ_PERSISTENT_BACKING_GET as u64));
        if getter >= 0x1000 {
            let mut ex = [0u64; 5]; // 40-byte `any BackingData<Model>` existential
            call(getter, model, ex.as_mut_ptr() as u64, &[rd64(model), pm_wt]);
            let box_obj = ex[0];
            let found = t.backing_box.get(box_obj).cloned();
            if box_obj >= 0x1000 {
                release(box_obj);
            }
            if let Some(st) = found {
                return st;
            }
        }
    }
    let mut map = fallback_backing_map().lock().unwrap();
    map.entry(model)
        .or_insert_with(|| Arc::new(BackingState::new()))
        .clone()
}

fn backing_from_self_ptr(backing_ptr: u64) -> Option<Arc<BackingState>> {
    if backing_ptr < 0x1000 {
        return None;
    }
    let box_obj = rd64(backing_ptr);
    sd_types().backing_box.get(box_obj).cloned()
}

fn write_default_for_type(ty: u64, dst: u64) {
    if dst < 0x1000 || ty < 0x1000 {
        return;
    }
    let sz = size_of(ty);
    if sz == 0 {
        return;
    }
    unsafe { std::ptr::write_bytes(dst as *mut u8, 0, sz) };
    // Optional<T>: store nil tag
    if kind(ty) == KIND_ENUM && descriptor_of(ty) == descriptor_of(optional_of(known_type("Si"))) {
        let inner = generic_arg(ty, 0);
        if inner >= 0x1000 {
            store_nil(inner, dst, true);
            return;
        }
    }
    // Swift String: empty small string (0, 0xE000_0000_0000_0000)
    if ty == known_type("SS") {
        let empty = SwiftString::from_bytes(b"");
        wr64(dst, empty.count_and_flags);
        wr64(dst + 8, empty.object);
        return;
    }
    // Swift Array: empty array storage
    if descriptor_of(ty) == descriptor_of(crate::stdlib::stdlib_types().t_array.meta as u64) {
        let empty = crate::stdlib::empty_array_storage_ptr() as u64;
        wr64(dst, empty);
    }
}

// ============================================================================
// SwiftData metadata accessors
// ============================================================================

extern "C" fn ma_model_container(_req: usize) -> MetadataResponse {
    MetadataResponse { value: sd_types().container_box.md as *const c_void, state: 0 }
}
extern "C" fn ma_model_config(_req: usize) -> MetadataResponse {
    MetadataResponse { value: sd_types().model_config_meta as *const c_void, state: 0 }
}
extern "C" fn ma_cloudkit_db(_req: usize) -> MetadataResponse {
    MetadataResponse { value: sd_types().cloudkit_db_meta as *const c_void, state: 0 }
}
extern "C" fn ma_persistent_id(_req: usize) -> MetadataResponse {
    MetadataResponse { value: sd_types().persistent_id_meta as *const c_void, state: 0 }
}
extern "C" fn ma_schema_prop_meta(_req: usize) -> MetadataResponse {
    MetadataResponse { value: sd_types().schema_prop_meta_meta as *const c_void, state: 0 }
}
extern "C" fn ma_schema_rel(_req: usize) -> MetadataResponse {
    MetadataResponse { value: sd_types().schema_rel_meta as *const c_void, state: 0 }
}
extern "C" fn ma_delete_rule(_req: usize) -> MetadataResponse {
    MetadataResponse { value: sd_types().delete_rule_meta as *const c_void, state: 0 }
}
extern "C" fn ma_attr_str(_req: usize) -> MetadataResponse {
    MetadataResponse { value: sd_types().attr_str_meta as *const c_void, state: 0 }
}
extern "C" fn ma_attr_idx(_req: usize) -> MetadataResponse {
    MetadataResponse { value: sd_types().attr_idx_meta as *const c_void, state: 0 }
}
extern "C" fn ma_attr_container(_req: usize) -> MetadataResponse {
    MetadataResponse { value: sd_types().attr_container_meta as *const c_void, state: 0 }
}

extern "C" fn ma_attr_fmt_opts(_req: usize) -> MetadataResponse {
    MetadataResponse { value: sd_types().attr_fmt_opts_meta as *const c_void, state: 0 }
}

extern "C" fn ma_attr_sub(_req: usize) -> MetadataResponse {
    MetadataResponse { value: sd_types().attr_sub_meta as *const c_void, state: 0 }
}

// ============================================================================
// SwiftData runtime entry points
// ============================================================================

// `PersistentModel.createBackingData<M: PersistentModel>() -> some BackingData<M>`
extern "C" fn body_create_backing_data(f: &mut SwiftFrame) {
    let st = Arc::new(BackingState::new());
    let boxed = sd_types().backing_box.make(st);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, boxed);
    } else {
        f.ret1(boxed);
    }
}
crate::swift_entry!(obuntu_aot_sd_create_backing, body_create_backing_data);

// `BackingData.setValue<V: Encodable / RelationshipCollection>(forKey: kp, to: &val)` (`FTj`)
extern "C" fn body_bd_set_value_indirect(f: &mut SwiftFrame) {
    let kp = f.arg(0);
    let val_ptr = f.arg(1);
    let val_ty = if f.arg(2) >= 0x1000 { f.arg(2) } else { keypath::value_type(kp) };
    if let Some(st) = backing_from_self_ptr(f.self_) {
        if kp >= 0x1000 && val_ptr >= 0x1000 && val_ty >= 0x1000 {
            let key = keypath::identity(kp);
            let stored = StoredVal::from_src(val_ty, val_ptr);
            st.values.lock().unwrap().insert(key, stored);
        }
    }
}
crate::swift_entry!(obuntu_aot_sd_bd_set_indirect, body_bd_set_value_indirect);

// `BackingData.setValue<V: PersistentModel>(forKey: kp, to: obj?)` (`FTj`)
extern "C" fn body_bd_set_value_model(f: &mut SwiftFrame) {
    let kp = f.arg(0);
    let obj = f.arg(1);
    let val_ty = if f.arg(2) >= 0x1000 { f.arg(2) } else { keypath::value_type(kp) };
    if let Some(st) = backing_from_self_ptr(f.self_) {
        if kp >= 0x1000 {
            let key = keypath::identity(kp);
            let stored = StoredVal::from_object(val_ty, obj);
            st.values.lock().unwrap().insert(key, stored);
        }
    }
}
crate::swift_entry!(obuntu_aot_sd_bd_set_model, body_bd_set_value_model);

// `PersistentModel.getValue<V: Decodable>(forKey: kp) -> V`
// Verified Maccy ABI: f.indirect = &out, f.self_ = model, arg0 = kp, arg1 = Self:PM wt, arg2 = V:Decodable wt
extern "C" fn body_pm_get_value_decodable(f: &mut SwiftFrame) {
    let kp = f.arg(0);
    let pm_wt = f.arg(1);
    let vt = if kp >= 0x1000 { keypath::value_type(kp) } else { 0 };
    let st = backing_for_model(f.self_, pm_wt);
    let key = if kp >= 0x1000 { keypath::identity(kp) } else { 0 };
    if let Some(v) = st.values.lock().unwrap().get(&key) {
        v.copy_to(f.indirect);
        return;
    }
    if let Some(def) = schema_defaults().lock().unwrap().get(&key).cloned() {
        def.copy_to(f.indirect);
        return;
    }
    write_default_for_type(vt, f.indirect);
}
crate::swift_entry!(obuntu_aot_sd_pm_get_decodable, body_pm_get_value_decodable);

// `PersistentModel.getValue<V: RelationshipCollection>(forKey: kp) -> V`
// Verified Maccy ABI: f.indirect = &out, f.self_ = model, arg0 = kp, arg1 = Element.Type, arg2 = Self:PM wt, arg3 = V:RC wt
extern "C" fn body_pm_get_value_rel_coll(f: &mut SwiftFrame) {
    let kp = f.arg(0);
    let pm_wt = f.arg(2);
    let vt = if kp >= 0x1000 { keypath::value_type(kp) } else { 0 };
    let st = backing_for_model(f.self_, pm_wt);
    let key = if kp >= 0x1000 { keypath::identity(kp) } else { 0 };
    if let Some(v) = st.values.lock().unwrap().get(&key) {
        v.copy_to(f.indirect);
        return;
    }
    write_default_for_type(vt, f.indirect);
}
crate::swift_entry!(obuntu_aot_sd_pm_get_rel_coll, body_pm_get_value_rel_coll);

// `PersistentModel.getValue<V: PersistentModel>(forKey: kp) -> V?`
// Verified Maccy ABI: f.self_ = model, arg0 = kp, arg1 = Self:PM wt, arg2 = V:PM wt; direct return in rax
extern "C" fn body_pm_get_value_model(f: &mut SwiftFrame) {
    let kp = f.arg(0);
    let pm_wt = f.arg(1);
    let st = backing_for_model(f.self_, pm_wt);
    let key = if kp >= 0x1000 { keypath::identity(kp) } else { 0 };
    let obj = st.values.lock().unwrap().get(&key).map(|v| v.read_object()).unwrap_or(0);
    f.ret1(obj);
}
crate::swift_entry!(obuntu_aot_sd_pm_get_model, body_pm_get_value_model);

// `PersistentModel.setValue<V: Encodable>(forKey: kp, to: &val)`
// Verified Maccy ABI: f.self_ = model, arg0 = kp, arg1 = &val, arg2 = Self:PM wt, arg3 = V:Encodable wt
extern "C" fn body_pm_set_value_encodable(f: &mut SwiftFrame) {
    let kp = f.arg(0);
    let val_ptr = f.arg(1);
    let pm_wt = f.arg(2);
    let vt = if kp >= 0x1000 { keypath::value_type(kp) } else { 0 };
    if kp >= 0x1000 && val_ptr >= 0x1000 && vt >= 0x1000 {
        let st = backing_for_model(f.self_, pm_wt);
        let key = keypath::identity(kp);
        let stored = StoredVal::from_src(vt, val_ptr);
        st.values.lock().unwrap().insert(key, stored);
    }
}
crate::swift_entry!(obuntu_aot_sd_pm_set_encodable, body_pm_set_value_encodable);

// `PersistentModel.setValue<V: RelationshipCollection>(forKey: kp, to: &val)`
extern "C" fn body_pm_set_value_rel_coll(f: &mut SwiftFrame) {
    let kp = f.arg(0);
    let val_ptr = f.arg(1);
    let pm_wt = f.arg(3);
    let vt = if kp >= 0x1000 { keypath::value_type(kp) } else { 0 };
    if kp >= 0x1000 && val_ptr >= 0x1000 && vt >= 0x1000 {
        let st = backing_for_model(f.self_, pm_wt);
        let key = keypath::identity(kp);
        let stored = StoredVal::from_src(vt, val_ptr);
        st.values.lock().unwrap().insert(key, stored);
    }
}
crate::swift_entry!(obuntu_aot_sd_pm_set_rel_coll, body_pm_set_value_rel_coll);

// `PersistentModel.setValue<V: PersistentModel>(forKey: kp, to: obj?)`
// Verified Maccy ABI: f.self_ = model, arg0 = kp, arg1 = obj?, arg2 = Self:PM wt, arg3 = V:PM wt
extern "C" fn body_pm_set_value_model(f: &mut SwiftFrame) {
    let kp = f.arg(0);
    let obj = f.arg(1);
    let pm_wt = f.arg(2);
    let vt = if kp >= 0x1000 { keypath::value_type(kp) } else { 0 };
    if kp >= 0x1000 {
        let st = backing_for_model(f.self_, pm_wt);
        let key = keypath::identity(kp);
        let stored = StoredVal::from_object(vt, obj);
        st.values.lock().unwrap().insert(key, stored);
    }
}
crate::swift_entry!(obuntu_aot_sd_pm_set_model, body_pm_set_value_model);

// `PersistentModel.id -> PersistentIdentifier`
extern "C" fn body_pm_id(f: &mut SwiftFrame) {
    let st = backing_for_model(f.self_, f.arg(0));
    if f.indirect >= 0x1000 {
        wr64(f.indirect, st.id);
    } else {
        f.ret1(st.id);
    }
}
crate::swift_entry!(obuntu_aot_sd_pm_id, body_pm_id);

// `PersistentModel.==`
extern "C" fn body_pm_eq(f: &mut SwiftFrame) {
    let a = f.arg(0);
    let b = f.arg(1);
    let eq = if a == b {
        true
    } else {
        let pm_wt = f.arg(3);
        backing_for_model(a, pm_wt).id == backing_for_model(b, pm_wt).id
    };
    f.ret1(u64::from(eq));
}
crate::swift_entry!(obuntu_aot_sd_pm_eq, body_pm_eq);

// `PersistentModel.hash(into:)`
extern "C" fn body_pm_hash_into(f: &mut SwiftFrame) {
    let hp = f.arg(0) as *mut SwiftHasher;
    if !hp.is_null() {
        let st = backing_for_model(f.self_, f.arg(1));
        unsafe { (*hp).u64(st.id) };
    }
}
crate::swift_entry!(obuntu_aot_sd_pm_hash_into, body_pm_hash_into);

// PersistentIdentifier equality & hashing
extern "C" fn body_pid_eq_direct(f: &mut SwiftFrame) {
    let a = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) } else { f.arg(0) };
    let b = if f.arg(1) >= 0x1000 { rd64(f.arg(1)) } else { f.arg(1) };
    f.ret1(u64::from(a == b));
}
crate::swift_entry!(obuntu_aot_sd_pid_eq_w, body_pid_eq_direct);

extern "C" fn body_pid_hash_val(f: &mut SwiftFrame) {
    let mut h = SwiftHasher::new(0);
    h.u64(rd64(f.self_));
    f.ret1(h.finish());
}
crate::swift_entry!(obuntu_aot_sd_pid_hash_val, body_pid_hash_val);

extern "C" fn body_pid_hash_into(f: &mut SwiftFrame) {
    let hp = f.arg(0) as *mut SwiftHasher;
    if !hp.is_null() {
        unsafe { (*hp).u64(rd64(f.self_)) };
    }
}
crate::swift_entry!(obuntu_aot_sd_pid_hash_into, body_pid_hash_into);

extern "C" fn body_pid_raw_hash(f: &mut SwiftFrame) {
    let mut h = SwiftHasher::new(f.arg(0));
    h.u64(rd64(f.self_));
    f.ret1(h.finish());
}
crate::swift_entry!(obuntu_aot_sd_pid_raw_hash, body_pid_raw_hash);

// ModelConfiguration.CloudKitDatabase.automatic
extern "C" fn body_cloudkit_automatic(f: &mut SwiftFrame) {
    if f.indirect >= 0x1000 {
        wr64(f.indirect, 0);
    } else {
        f.ret1(0);
    }
}
crate::swift_entry!(obuntu_aot_sd_cloudkit_auto, body_cloudkit_automatic);

// ModelConfiguration.init(_:schema:url:allowsSave:cloudKitDatabase:)
extern "C" fn body_model_config_init(f: &mut SwiftFrame) {
    if f.indirect >= 0x1000 {
        wr64(f.indirect, 0);
        wr64(f.indirect + 8, f.arg(4) & 1);
    }
}
crate::swift_entry!(obuntu_aot_sd_config_init, body_model_config_init);

// ModelContainer.init(for:migrationPlan:configurations:) throws
extern "C" fn body_model_container_init(f: &mut SwiftFrame) {
    let t = sd_types();
    let ctx = t.context_box.make(ContextState { models: Mutex::new(HashMap::new()) });
    let container = t.container_box.make(ContainerState { main_context: ctx });
    f.error = 0;
    f.ret1(container);
}
crate::swift_entry!(obuntu_aot_sd_container_init, body_model_container_init);

// ModelContainer.mainContext.getter
extern "C" fn body_model_container_main_ctx(f: &mut SwiftFrame) {
    let ctx = sd_types()
        .container_box
        .get(f.self_)
        .map(|c| {
            retain(c.main_context);
            c.main_context
        })
        .unwrap_or(0);
    f.ret1(ctx);
}
crate::swift_entry!(obuntu_aot_sd_container_main_ctx, body_model_container_main_ctx);

// FetchDescriptor.init(predicate:sortBy:)
// Verified Maccy ABI: f.indirect = &out, arg0 = &predicate?, arg1 = sortBy array, arg2 = T.Type, arg3 = T:PM wt
extern "C" fn body_fetch_desc_init(f: &mut SwiftFrame) {
    let t = sd_types();
    let pred_ptr = f.arg(0);
    let predicate = if pred_ptr >= 0x1000 {
        let w0 = rd64(pred_ptr);
        if w0 >= 0x1000 {
            t.pred_box.get(w0).cloned()
        } else {
            None
        }
    } else {
        None
    };
    let boxed = t.fetch_desc_box.make(FetchDescState { predicate });
    wr64(f.indirect, boxed);
}
crate::swift_entry!(obuntu_aot_sd_fetch_desc_init, body_fetch_desc_init);

// ModelContext.insert(_ model: T)
extern "C" fn body_ctx_insert(f: &mut SwiftFrame) {
    let model = f.arg(0);
    let model_ty = if f.arg(1) >= 0x1000 { f.arg(1) } else if model >= 0x1000 { rd64(model) } else { 0 };
    if let Some(ctx) = sd_types().context_box.get(f.self_) {
        if model >= 0x1000 && model_ty >= 0x1000 {
            let mut map = ctx.models.lock().unwrap();
            let list = map.entry(model_ty).or_default();
            if !list.contains(&model) {
                retain(model);
                list.push(model);
            }
        }
    }
}
crate::swift_entry!(obuntu_aot_sd_ctx_insert, body_ctx_insert);

// ModelContext.delete(_ model: T)
extern "C" fn body_ctx_delete_one(f: &mut SwiftFrame) {
    let model = f.arg(0);
    let model_ty = if f.arg(1) >= 0x1000 { f.arg(1) } else if model >= 0x1000 { rd64(model) } else { 0 };
    if let Some(ctx) = sd_types().context_box.get(f.self_) {
        if model >= 0x1000 {
            let mut map = ctx.models.lock().unwrap();
            if let Some(list) = map.get_mut(&model_ty) {
                if let Some(pos) = list.iter().position(|&m| m == model) {
                    let removed = list.remove(pos);
                    release(removed);
                }
            }
        }
    }
}
crate::swift_entry!(obuntu_aot_sd_ctx_delete_one, body_ctx_delete_one);

// ModelContext.delete(model: T.Type, where: Predicate<T>?, includeSubclasses: Bool) throws
extern "C" fn body_ctx_delete_where(f: &mut SwiftFrame) {
    let model_ty = f.arg(0);
    let pred_ptr = f.arg(1);
    let t = sd_types();
    let predicate = if pred_ptr >= 0x1000 {
        let w0 = rd64(pred_ptr);
        if w0 >= 0x1000 { t.pred_box.get(w0).cloned() } else { None }
    } else {
        None
    };
    if let Some(ctx) = t.context_box.get(f.self_) {
        let mut to_release = Vec::new();
        {
            let mut map = ctx.models.lock().unwrap();
            if let Some(list) = map.get_mut(&model_ty) {
                let mut kept = Vec::with_capacity(list.len());
                for &m in list.iter() {
                    let matches = predicate
                        .as_ref()
                        .map(|p| p.eval_bool(m, model_ty))
                        .unwrap_or(true);
                    if matches {
                        to_release.push(m);
                    } else {
                        kept.push(m);
                    }
                }
                *list = kept;
            }
        }
        for m in to_release {
            release(m);
        }
    }
    f.error = 0;
}
crate::swift_entry!(obuntu_aot_sd_ctx_delete_where, body_ctx_delete_where);

fn matching_models(ctx_obj: u64, desc_ptr: u64, model_ty: u64) -> Vec<u64> {
    let t = sd_types();
    let predicate = if desc_ptr >= 0x1000 {
        t.fetch_desc_box.get(rd64(desc_ptr)).and_then(|d| d.predicate.clone())
    } else {
        None
    };
    let snapshot: Vec<u64> = t
        .context_box
        .get(ctx_obj)
        .map(|ctx| {
            let map = ctx.models.lock().unwrap();
            let list = map.get(&model_ty).cloned().unwrap_or_default();
            for &m in &list {
                retain(m);
            }
            list
        })
        .unwrap_or_default();
    let mut out = Vec::new();
    for m in snapshot {
        let keep = predicate
            .as_ref()
            .map(|p| p.eval_bool(m, model_ty))
            .unwrap_or(true);
        if keep {
            out.push(m);
        } else {
            release(m);
        }
    }
    out
}

// ModelContext.fetch(_ descriptor: FetchDescriptor<T>) throws -> [T]
extern "C" fn body_ctx_fetch(f: &mut SwiftFrame) {
    let desc_ptr = f.arg(0);
    let model_ty = f.arg(1);
    let items = matching_models(f.self_, desc_ptr, model_ty);
    let arr = if items.is_empty() {
        crate::stdlib::empty_array_storage_ptr() as u64
    } else {
        let res = crate::stdlib::swift_allocate_uninitialized_array(items.len(), model_ty as *const c_void);
        let elem_ptr = res.elem_ptr as u64;
        for (i, obj) in items.into_iter().enumerate() {
            wr64(elem_ptr + 8 * i as u64, obj);
        }
        res.array_storage as u64
    };
    f.error = 0;
    f.ret1(arr);
}
crate::swift_entry!(obuntu_aot_sd_ctx_fetch, body_ctx_fetch);

// ModelContext.fetchCount(_ descriptor: FetchDescriptor<T>) throws -> Int
extern "C" fn body_ctx_fetch_count(f: &mut SwiftFrame) {
    let desc_ptr = f.arg(0);
    let model_ty = f.arg(1);
    let items = matching_models(f.self_, desc_ptr, model_ty);
    let count = items.len() as u64;
    for m in items {
        release(m);
    }
    f.error = 0;
    f.ret1(count);
}
crate::swift_entry!(obuntu_aot_sd_ctx_fetch_count, body_ctx_fetch_count);

// ModelContext.save() throws / processPendingChanges()
extern "C" fn body_ctx_noop_throws(f: &mut SwiftFrame) {
    f.error = 0;
}
crate::swift_entry!(obuntu_aot_sd_ctx_noop_throws, body_ctx_noop_throws);

// ModelContext.transaction(block: () throws -> Void) throws
extern "C" fn body_ctx_transaction(f: &mut SwiftFrame) {
    let fn_ptr = f.arg(0);
    let ctx_ptr = f.arg(1);
    if fn_ptr >= 0x1000 {
        f.error = call(fn_ptr, ctx_ptr, 0, &[]).error;
    } else {
        f.error = 0;
    }
}
crate::swift_entry!(obuntu_aot_sd_ctx_transaction, body_ctx_transaction);

// Schema.PropertyMetadata.init(name:keypath:defaultValue:metadata:)
// Verified Maccy ABI: f.indirect = &out, arg0/1 = name String, arg2 = kp, arg3 = &defaultValue (Any?), arg4 = &metadata
extern "C" fn body_schema_prop_meta_init(f: &mut SwiftFrame) {
    let kp = f.arg(2);
    let def_ptr = f.arg(3);
    if kp >= 0x1000 && def_ptr >= 0x1000 {
        let ty = rd64(def_ptr + 24);
        if ty >= 0x1000 {
            let src = if metadata::metadata_is_non_inline(ty as *const c_void) {
                let box_obj = rd64(def_ptr);
                if box_obj >= 0x1000 {
                    crate::stdlib::swift_projectBox(box_obj as *mut crate::heap::SwiftHeapObject) as u64
                } else {
                    0
                }
            } else {
                def_ptr
            };
            if src >= 0x1000 {
                let key = keypath::identity(kp);
                let val = Arc::new(StoredVal::from_src(ty, src));
                schema_defaults().lock().unwrap().insert(key, val);
            }
        }
    }
    if f.indirect >= 0x1000 {
        wr64(f.indirect, kp);
        wr64(f.indirect + 8, 0);
        wr64(f.indirect + 16, 0);
    }
}
crate::swift_entry!(obuntu_aot_sd_prop_meta_init, body_schema_prop_meta_init);

// Schema.Relationship.init(...)(cfc): returns self
extern "C" fn body_schema_rel_init(f: &mut SwiftFrame) {
    f.ret1(f.self_);
}
crate::swift_entry!(obuntu_aot_sd_rel_init, body_schema_rel_init);

static DELETE_RULE_CASCADE: u32 = 0;
static DELETE_RULE_NULLIFY: u32 = 1;

// ============================================================================
// Foundation.Predicate & PredicateExpressions entry points
// ============================================================================

fn read_pred_node(ptr: u64) -> Arc<PredNode> {
    if ptr >= 0x1000 {
        if let Some(n) = sd_types().pred_box.get(rd64(ptr)) {
            return n.clone();
        }
    }
    Arc::new(PredNode::True)
}

fn write_pred_node(dst: u64, node: PredNode) {
    let boxed = sd_types().pred_box.make(Arc::new(node));
    if dst >= 0x1000 {
        wr64(dst, boxed);
    }
}

// `Predicate.init(_ builder: (PredicateExpressions.Variable<Input>...) -> any StandardPredicateExpression<Bool>)`
// Verified Maccy ABI: f.indirect = &out, arg0 = builder_fn, arg1 = builder_ctx, arg2 = pack_count (1), arg3 = &pack_types
extern "C" fn body_predicate_init(f: &mut SwiftFrame) {
    let fn_ptr = f.arg(0);
    let ctx_ptr = f.arg(1);
    let pack_types = f.arg(3);
    let input_ty = if pack_types >= 0x1000 { rd64(pack_types) } else { 0 };
    let node = if fn_ptr >= 0x1000 {
        let mut var_slot = sd_types().pred_box.make(Arc::new(PredNode::Variable { ty: input_ty }));
        let mut var_ptr = &raw mut var_slot as u64;
        let mut ex = [0u64; 5];
        call(fn_ptr, ctx_ptr, ex.as_mut_ptr() as u64, &[&raw mut var_ptr as u64]);
        let res = read_pred_node(ex.as_ptr() as u64);
        if ex[0] >= 0x1000 {
            release(ex[0]);
        }
        release(var_slot);
        res
    } else {
        Arc::new(PredNode::True)
    };
    let boxed = sd_types().pred_box.make(node);
    wr64(f.indirect, boxed);
}
crate::swift_entry!(obuntu_aot_pred_init, body_predicate_init);

// `PredicateExpressions.build_Arg<T>(_ arg: T) -> T`
extern "C" fn body_pe_build_arg(f: &mut SwiftFrame) {
    let src = f.arg(0);
    let ty = f.arg(1);
    if ty >= 0x1000 && src >= 0x1000 && f.indirect >= 0x1000 {
        init_copy(ty, f.indirect, src);
    }
}
crate::swift_entry!(obuntu_aot_pe_build_arg, body_pe_build_arg);

// `PredicateExpressions.build_KeyPath(root:keyPath:)`
// Verified Maccy ABI: f.indirect = &out, arg0 = &root, arg1 = kp, arg2 = RootExpr.Type, arg3 = RootExpr:PE wt
extern "C" fn body_pe_build_kp(f: &mut SwiftFrame) {
    let root = read_pred_node(f.arg(0));
    let kp = f.arg(1);
    if kp >= 0x1000 {
        retain(kp);
    }
    let value_ty = if kp >= 0x1000 { keypath::value_type(kp) } else { 0 };
    write_pred_node(f.indirect, PredNode::KeyPath { root, kp, value_ty });
}
crate::swift_entry!(obuntu_aot_pe_build_kp, body_pe_build_kp);

// `PredicateExpressions.build_NilLiteral<T>() -> NilLiteral<T>`
extern "C" fn body_pe_build_nil(f: &mut SwiftFrame) {
    let wrapped_ty = f.arg(0);
    write_pred_node(f.indirect, PredNode::NilLiteral { wrapped_ty });
}
crate::swift_entry!(obuntu_aot_pe_build_nil, body_pe_build_nil);

// `PredicateExpressions.build_Equal(lhs:rhs:)`
// Verified Maccy ABI: f.indirect = &out, arg0 = &lhs, arg1 = &rhs, arg2 = LHS.Type, arg3 = RHS.Type, arg4 = LHS:PE, arg5 = RHS:PE, stack0 = Output:SQ
extern "C" fn body_pe_build_eq(f: &mut SwiftFrame) {
    let lhs = read_pred_node(f.arg(0));
    let rhs = read_pred_node(f.arg(1));
    let eq_wt = f.arg(6);
    write_pred_node(f.indirect, PredNode::Equal { lhs, rhs, value_ty: 0, eq_wt });
}
crate::swift_entry!(obuntu_aot_pe_build_eq, body_pe_build_eq);

// `PredicateExpressions.build_flatMap(wrapped:body:)`
extern "C" fn body_pe_build_flatmap(f: &mut SwiftFrame) {
    let wrapped = read_pred_node(f.arg(0));
    let fn_ptr = f.arg(1);
    let ctx_ptr = f.arg(2);
    let wrapped_ty = f.arg(4);
    let result_ty = f.arg(6);
    let rhs = if fn_ptr >= 0x1000 {
        let mut var_slot = sd_types().pred_box.make(Arc::new(PredNode::Variable { ty: wrapped_ty }));
        let mut out_slot = 0u64;
        call(fn_ptr, ctx_ptr, &raw mut out_slot as u64, &[&raw mut var_slot as u64]);
        let r = read_pred_node(&raw const out_slot as u64);
        if out_slot >= 0x1000 {
            release(out_slot);
        }
        release(var_slot);
        r
    } else {
        Arc::new(PredNode::True)
    };
    write_pred_node(
        f.indirect,
        PredNode::OptionalFlatMap { wrapped, rhs, wrapped_ty, result_ty },
    );
}
crate::swift_entry!(obuntu_aot_pe_build_flatmap, body_pe_build_flatmap);

// ============================================================================
// Foundation.AttributedString / AttributeContainer / AttributedSubstring
// ============================================================================

/// Public helper for SwiftUI `Text(_ attributedContent: AttributedString)`.
pub fn attributed_string_text(at: u64) -> String {
    attr_str_text(at)
}

fn attr_str_text(at: u64) -> String {
    if at < 0x1000 {
        return String::new();
    }
    sd_types()
        .attr_str_box
        .get(rd64(at))
        .map(|m| m.lock().unwrap().text.clone())
        .unwrap_or_default()
}

extern "C" fn body_attr_str_init(f: &mut SwiftFrame) {
    let s = SwiftString { count_and_flags: f.arg(0), object: f.arg(1) }.to_utf8_string();
    let boxed = sd_types().attr_str_box.make(Mutex::new(AttrStrState { text: s }));
    wr64(f.indirect, boxed);
}
crate::swift_entry!(obuntu_aot_attr_str_init, body_attr_str_init);

extern "C" fn body_attr_str_empty(f: &mut SwiftFrame) {
    let boxed = sd_types().attr_str_box.make(Mutex::new(AttrStrState { text: String::new() }));
    wr64(f.indirect, boxed);
}
crate::swift_entry!(obuntu_aot_attr_str_empty, body_attr_str_empty);

// `AttributedString(localized:options:table:bundle:locale:comment:)`
// arg(0) = &String.LocalizationValue, arg(1) = &FormattingOptions, arg(2..4) = table String?, arg(4) = bundle
extern "C" fn body_attr_str_localized(f: &mut SwiftFrame) {
    let table = if f.arg(2) == 0 && f.arg(3) == 0 {
        None
    } else {
        Some(SwiftString { count_and_flags: f.arg(2), object: f.arg(3) }.to_utf8_string())
    };
    let text = crate::localized::resolve_localization_value(f.arg(0), table.as_deref(), f.arg(4));
    let boxed = sd_types().attr_str_box.make(Mutex::new(AttrStrState { text }));
    wr64(f.indirect, boxed);
}
crate::swift_entry!(obuntu_aot_attr_str_localized, body_attr_str_localized);

extern "C" fn body_attr_str_concat(f: &mut SwiftFrame) {
    let mut text = attr_str_text(f.arg(0));
    text.push_str(&attr_str_text(f.arg(1)));
    let boxed = sd_types().attr_str_box.make(Mutex::new(AttrStrState { text }));
    wr64(f.indirect, boxed);
}
crate::swift_entry!(obuntu_aot_attr_str_concat, body_attr_str_concat);

extern "C" fn body_attr_str_append_op(f: &mut SwiftFrame) {
    let rhs = attr_str_text(f.arg(1));
    if f.arg(0) >= 0x1000 {
        if let Some(m) = sd_types().attr_str_box.get(rd64(f.arg(0))) {
            m.lock().unwrap().text.push_str(&rhs);
        }
    }
}
crate::swift_entry!(obuntu_aot_attr_str_append_op, body_attr_str_append_op);

extern "C" fn body_attr_str_append(f: &mut SwiftFrame) {
    let rhs = attr_str_text(f.arg(0));
    if f.self_ >= 0x1000 {
        if let Some(m) = sd_types().attr_str_box.get(rd64(f.self_)) {
            m.lock().unwrap().text.push_str(&rhs);
        }
    }
}
crate::swift_entry!(obuntu_aot_attr_str_append, body_attr_str_append);

extern "C" fn body_attr_str_setting_attrs(f: &mut SwiftFrame) {
    let text = attr_str_text(f.self_);
    let boxed = sd_types().attr_str_box.make(Mutex::new(AttrStrState { text }));
    wr64(f.indirect, boxed);
}
crate::swift_entry!(obuntu_aot_attr_str_setting_attrs, body_attr_str_setting_attrs);

extern "C" fn body_attr_str_start_index(f: &mut SwiftFrame) {
    if f.indirect >= 0x1000 {
        wr64(f.indirect, 0);
    } else {
        f.ret1(0);
    }
}
crate::swift_entry!(obuntu_aot_attr_str_start_index, body_attr_str_start_index);

extern "C" fn body_attr_str_eq(f: &mut SwiftFrame) {
    f.ret1(u64::from(attr_str_text(f.arg(0)) == attr_str_text(f.arg(1))));
}
crate::swift_entry!(obuntu_aot_attr_str_eq, body_attr_str_eq);

extern "C" fn body_attr_str_hash_val(f: &mut SwiftFrame) {
    let mut h = SwiftHasher::new(0);
    h.bytes(attr_str_text(f.self_).as_bytes());
    f.ret1(h.finish());
}
crate::swift_entry!(obuntu_aot_attr_str_hash_val, body_attr_str_hash_val);

extern "C" fn body_attr_str_hash_into(f: &mut SwiftFrame) {
    let hp = f.arg(0) as *mut SwiftHasher;
    if !hp.is_null() {
        unsafe { (*hp).bytes(attr_str_text(f.self_).as_bytes()) };
    }
}
crate::swift_entry!(obuntu_aot_attr_str_hash_into, body_attr_str_hash_into);

extern "C" fn body_attr_str_raw_hash(f: &mut SwiftFrame) {
    let mut h = SwiftHasher::new(f.arg(0));
    h.bytes(attr_str_text(f.self_).as_bytes());
    f.ret1(h.finish());
}
crate::swift_entry!(obuntu_aot_attr_str_raw_hash, body_attr_str_raw_hash);

extern "C" fn body_attr_idx_lt(f: &mut SwiftFrame) {
    f.ret1(u64::from(rd64(f.arg(0)) < rd64(f.arg(1))));
}
crate::swift_entry!(obuntu_aot_attr_idx_lt, body_attr_idx_lt);

extern "C" fn body_attr_idx_le(f: &mut SwiftFrame) {
    f.ret1(u64::from(rd64(f.arg(0)) <= rd64(f.arg(1))));
}
crate::swift_entry!(obuntu_aot_attr_idx_le, body_attr_idx_le);

extern "C" fn body_attr_idx_ge(f: &mut SwiftFrame) {
    f.ret1(u64::from(rd64(f.arg(0)) >= rd64(f.arg(1))));
}
crate::swift_entry!(obuntu_aot_attr_idx_ge, body_attr_idx_ge);

extern "C" fn body_attr_idx_gt(f: &mut SwiftFrame) {
    f.ret1(u64::from(rd64(f.arg(0)) > rd64(f.arg(1))));
}
crate::swift_entry!(obuntu_aot_attr_idx_gt, body_attr_idx_gt);

// `AttributedString.Index.init?(_ idx: String.Index, within: S)`
extern "C" fn body_attr_idx_init_within(f: &mut SwiftFrame) {
    let raw_idx = f.arg(0);
    // Swift `String.Index._rawBits` stores the UTF-8 byte offset in bits 16..64.
    let byte_off = raw_idx >> 16;
    if f.indirect >= 0x1000 {
        wr64(f.indirect, byte_off);
        store_nil(sd_types().attr_idx_meta, f.indirect, false);
    } else {
        f.ret2(byte_off, 0);
    }
}
crate::swift_entry!(obuntu_aot_attr_idx_init_within, body_attr_idx_init_within);

// `AttributeContainer.init()`
extern "C" fn body_attr_container_init(f: &mut SwiftFrame) {
    let boxed = sd_types().attr_container_box.make(0);
    wr64(f.indirect, boxed);
}
crate::swift_entry!(obuntu_aot_attr_container_init, body_attr_container_init);

// `AttributeContainer[dynamicMember:]` (instance) & `AttributeContainer.Builder.callAsFunction(_:)`
extern "C" fn body_attr_container_pass(f: &mut SwiftFrame) {
    let boxed = if f.self_ >= 0x1000 {
        let cur = rd64(f.self_);
        if cur >= 0x1000 {
            retain(cur);
            cur
        } else {
            sd_types().attr_container_box.make(0)
        }
    } else {
        sd_types().attr_container_box.make(0)
    };
    wr64(f.indirect, boxed);
}
crate::swift_entry!(obuntu_aot_attr_container_pass, body_attr_container_pass);

extern "C" fn body_attr_scope_noop(_f: &mut SwiftFrame) {}
crate::swift_entry!(obuntu_aot_attr_scope_noop, body_attr_scope_noop);

// Coroutine resume for `AttributedString.subscript<R>(_ range: R) -> AttributedSubstring { _modify }`
extern "C" fn attr_sub_modify_resume(buf: u64, _abort: u64) {
    if buf >= 0x1000 {
        let sub_box = rd64(buf);
        if sub_box >= 0x1000 {
            release(sub_box);
            wr64(buf, 0);
        }
    }
}

extern "C" fn body_attr_str_sub_modify(f: &mut SwiftFrame) {
    let buf = f.arg(0);
    let range_ptr = f.arg(1);
    let (start, end) = if range_ptr >= 0x1000 {
        (rd64(range_ptr) as usize, rd64(range_ptr + 8) as usize)
    } else {
        (0, 0)
    };
    let parent = if f.self_ >= 0x1000 { rd64(f.self_) } else { 0 };
    let sub_box = sd_types().attr_sub_box.make(AttrSubState { _parent: parent, _start: start, _end: end });
    if buf >= 0x1000 {
        wr64(buf, sub_box);
    }
    f.ret2(attr_sub_modify_resume as *const () as u64, buf);
}
crate::swift_entry!(obuntu_aot_attr_str_sub_modify, body_attr_str_sub_modify);

// `AttributedSubstring.subscript<K: AttributedStringKey>(_: K.Type) -> K.Value? { set }`
extern "C" fn body_attr_sub_key_set(_f: &mut SwiftFrame) {}
crate::swift_entry!(obuntu_aot_attr_sub_key_set, body_attr_sub_key_set);

// ============================================================================
// Registration
// ============================================================================

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    use crate::swift_entry_addr as addr;
    let t = sd_types();

    // PersistentModel protocol & requirements
    syms.insert("_$s9SwiftData15PersistentModelMp", t.p_persistent_model as usize);
    let pm_req_syms = [
        "_$s9SwiftData15PersistentModelP11Observation10ObservableTb",
        "_$s9SwiftData15PersistentModelPSHTb",
        "_$s9SwiftData15PersistentModelPs12IdentifiableTb",
        "_$s4Root9SwiftData15PersistentModelPTl",
        "_$s9SwiftData15PersistentModelP4RootAC_AaBTn",
        "_$s9SwiftData15PersistentModelP017persistentBackingB0AA0fB0_px0D0Rts_XPvgTq",
        "_$s9SwiftData15PersistentModelP017persistentBackingB0AA0fB0_px0D0Rts_XPvsTq",
        "_$s9SwiftData15PersistentModelP017persistentBackingB0AA0fB0_px0D0Rts_XPvMTq",
        "_$s9SwiftData15PersistentModelP07backingB0xAA07BackingB0_px0D0Rts_XP_tcfCTq",
        "_$s9SwiftData15PersistentModelP14schemaMetadataSayAA6SchemaC08PropertyF0VGvgZTq",
    ];
    for (&s, &a) in pm_req_syms.iter().zip(t.pm_reqs.iter()) {
        syms.insert(s, a);
    }

    // BackingData & RelationshipCollection
    syms.insert("_$s9SwiftData07BackingB0Mp", t.p_backing_data as usize);
    syms.insert("_$s9SwiftData07BackingB0P8setValue6forKey2toys0G4PathCy5ModelQzqd__G_qd__tAA22RelationshipCollectionRd__17PersistentElementQyd__Rsd_0_r0_lFTj", addr!(obuntu_aot_sd_bd_set_indirect));
    syms.insert("_$s9SwiftData07BackingB0P8setValue6forKey2toys0G4PathCy5ModelQzqd__G_qd__tSERd__lFTj", addr!(obuntu_aot_sd_bd_set_indirect));
    syms.insert("_$s9SwiftData07BackingB0P8setValue6forKey2toys0G4PathCy5ModelQzqd__SgG_AKtAA010PersistentJ0Rd__lFTj", addr!(obuntu_aot_sd_bd_set_model));
    syms.insert("_$sSayxG9SwiftData22RelationshipCollectionA2B15PersistentModelRzlMc", t.array_rel_coll_mc as usize);

    // PersistentModel extensions
    syms.insert("_$s9SwiftData15PersistentModelPAAE013createBackingB0QryAaBRd__lFZ", addr!(obuntu_aot_sd_create_backing));
    syms.insert("_$s9SwiftData15PersistentModelPAAE013createBackingB0QryAaBRd__lFZQOMQ", t.create_backing_qomq as usize);
    syms.insert("_$s9SwiftData15PersistentModelPAAE8getValue6forKeyqd__s0H4PathCyxqd__G_tSeRd__lF", addr!(obuntu_aot_sd_pm_get_decodable));
    syms.insert("_$s9SwiftData15PersistentModelPAAE8getValue6forKeyqd__s0H4PathCyxqd__G_tAA22RelationshipCollectionRd__0C7ElementQyd__Rsd_0_r0_lF", addr!(obuntu_aot_sd_pm_get_rel_coll));
    syms.insert("_$s9SwiftData15PersistentModelPAAE8getValue6forKeyqd__Sgs0H4PathCyxAFG_tAaBRd__lF", addr!(obuntu_aot_sd_pm_get_model));
    syms.insert("_$s9SwiftData15PersistentModelPAAE8setValue6forKey2toys0H4PathCyxqd__G_qd__tSERd__lF", addr!(obuntu_aot_sd_pm_set_encodable));
    syms.insert("_$s9SwiftData15PersistentModelPAAE8setValue6forKey2toys0H4PathCyxqd__G_qd__tAA22RelationshipCollectionRd__0C7ElementQyd__Rsd_0_r0_lF", addr!(obuntu_aot_sd_pm_set_rel_coll));
    syms.insert("_$s9SwiftData15PersistentModelPAAE8setValue6forKey2toys0H4PathCyxqd__SgG_AItAaBRd__lF", addr!(obuntu_aot_sd_pm_set_model));
    syms.insert("_$s9SwiftData15PersistentModelPAAE2idAA0C10IdentifierVvg", addr!(obuntu_aot_sd_pm_id));
    syms.insert("_$s9SwiftData15PersistentModelPAAE2eeoiySbx_xtFZ", addr!(obuntu_aot_sd_pm_eq));
    syms.insert("_$s9SwiftData15PersistentModelPAAE4hash4intoys6HasherVz_tF", addr!(obuntu_aot_sd_pm_hash_into));

    // PersistentIdentifier
    syms.insert("_$s9SwiftData20PersistentIdentifierVMa", ma_persistent_id as *const () as usize);
    syms.insert("_$s9SwiftData20PersistentIdentifierVMn", t.persistent_id_desc as usize);
    syms.insert("_$s9SwiftData20PersistentIdentifierVN", t.persistent_id_meta as usize);
    syms.insert("_$s9SwiftData20PersistentIdentifierV2eeoiySbAC_ACtFZ", addr!(obuntu_aot_sd_pid_eq_w));
    syms.insert("_$s9SwiftData20PersistentIdentifierVSHAAMc", t.persistent_id_sh_mc as usize);

    // ModelConfiguration & CloudKitDatabase
    syms.insert("_$s9SwiftData18ModelConfigurationVMa", ma_model_config as *const () as usize);
    syms.insert("_$s9SwiftData18ModelConfigurationVMn", t.model_config_desc as usize);
    syms.insert("_$s9SwiftData18ModelConfigurationVN", t.model_config_meta as usize);
    syms.insert("_$s9SwiftData18ModelConfigurationV_6schema3url10allowsSave16cloudKitDatabaseACSSSg_AA6SchemaCSg10Foundation3URLVSbAC05CloudjK0VtcfC", addr!(obuntu_aot_sd_config_init));
    syms.insert("_$s9SwiftData18ModelConfigurationV16CloudKitDatabaseVMa", ma_cloudkit_db as *const () as usize);
    syms.insert("_$s9SwiftData18ModelConfigurationV16CloudKitDatabaseVMn", t.cloudkit_db_desc as usize);
    syms.insert("_$s9SwiftData18ModelConfigurationV16CloudKitDatabaseV9automaticAEvgZ", addr!(obuntu_aot_sd_cloudkit_auto));

    // ModelContainer & ModelContext & FetchDescriptor
    syms.insert("_$s9SwiftData14ModelContainerCMa", ma_model_container as *const () as usize);
    syms.insert("_$s9SwiftData14ModelContainerCMn", descriptor_of(t.container_box.md) as usize);
    syms.insert("_$s9SwiftData14ModelContainerC3for13migrationPlan14configurationsAcA010PersistentC0_pXpd_AA015SchemaMigrationG0_pXpSgAA0C13ConfigurationVdtKcfC", addr!(obuntu_aot_sd_container_init));
    syms.insert("_$s9SwiftData14ModelContainerC11mainContextAA0cF0CvgTj", addr!(obuntu_aot_sd_container_main_ctx));

    syms.insert("_$s9SwiftData12ModelContextCMn", descriptor_of(t.context_box.md) as usize);
    syms.insert("_$s9SwiftData12ModelContextC6insertyyxAA010PersistentC0RzlFTj", addr!(obuntu_aot_sd_ctx_insert));
    syms.insert("_$s9SwiftData12ModelContextC6deleteyyxAA010PersistentC0RzlFTj", addr!(obuntu_aot_sd_ctx_delete_one));
    syms.insert("_$s9SwiftData12ModelContextC6delete5model5where17includeSubclassesyxm_10Foundation9PredicateVyx_QPGSgSbtKAA010PersistentC0RzlFTj", addr!(obuntu_aot_sd_ctx_delete_where));
    syms.insert("_$s9SwiftData12ModelContextC5fetchySayxGAA15FetchDescriptorVyxGKAA010PersistentC0RzlFTj", addr!(obuntu_aot_sd_ctx_fetch));
    syms.insert("_$s9SwiftData12ModelContextC10fetchCountySiAA15FetchDescriptorVyxGKAA010PersistentC0RzlFTj", addr!(obuntu_aot_sd_ctx_fetch_count));
    syms.insert("_$s9SwiftData12ModelContextC4saveyyKFTj", addr!(obuntu_aot_sd_ctx_noop_throws));
    syms.insert("_$s9SwiftData12ModelContextC21processPendingChangesyyFTj", addr!(obuntu_aot_sd_ctx_noop_throws));
    syms.insert("_$s9SwiftData12ModelContextC11transaction5blockyyyKXE_tKFTj", addr!(obuntu_aot_sd_ctx_transaction));

    syms.insert("_$s9SwiftData15FetchDescriptorVMn", t.fetch_desc_desc as usize);
    syms.insert("_$s9SwiftData15FetchDescriptorV9predicate6sortByACyxG10Foundation9PredicateVyx_QPGSg_SayAG04SortD0VyxGGtcfC", addr!(obuntu_aot_sd_fetch_desc_init));

    // Schema.PropertyMetadata & Schema.Relationship & DeleteRule
    syms.insert("_$s9SwiftData6SchemaC16PropertyMetadataVMa", ma_schema_prop_meta as *const () as usize);
    syms.insert("_$s9SwiftData6SchemaC16PropertyMetadataVMn", t.schema_prop_meta_desc as usize);
    syms.insert("_$s9SwiftData6SchemaC16PropertyMetadataV4name7keypath12defaultValue8metadataAESS_s10AnyKeyPathCypSgAA0cD0_pSgtcfC", addr!(obuntu_aot_sd_prop_meta_init));

    syms.insert("_$s9SwiftData6SchemaC12RelationshipCMa", ma_schema_rel as *const () as usize);
    syms.insert("_$s9SwiftData6SchemaC12RelationshipCMn", t.schema_rel_desc as usize);
    syms.insert("_$s9SwiftData6SchemaC12RelationshipCAA0C8PropertyAAMc", t.schema_rel_sp_mc as usize);
    syms.insert("_$s9SwiftData6SchemaC12RelationshipC_10deleteRule17minimumModelCount07maximumhI012originalName7inverse12hashModifierA2E6OptionVd_AE06DeleteF0OSiSgAPSSSgs10AnyKeyPathCSgAQtcfc", addr!(obuntu_aot_sd_rel_init));
    syms.insert("_$s9SwiftData6SchemaC12RelationshipC10DeleteRuleOMa", ma_delete_rule as *const () as usize);
    syms.insert("_$s9SwiftData6SchemaC12RelationshipC10DeleteRuleOMn", t.delete_rule_desc as usize);
    syms.insert("_$s9SwiftData6SchemaC12RelationshipC10DeleteRuleO7cascadeyA2GmFWC", (&raw const DELETE_RULE_CASCADE) as usize);
    syms.insert("_$s9SwiftData6SchemaC12RelationshipC10DeleteRuleO7nullifyyA2GmFWC", (&raw const DELETE_RULE_NULLIFY) as usize);

    // Foundation.Predicate & PredicateExpressions
    syms.insert("_$s10Foundation9PredicateVMn", t.pred_desc as usize);
    syms.insert("_$s10Foundation9PredicateVyACyxxQp_QPGAA08StandardB10Expression_pSb6OutputAA0bD0PRts_XPAA0B11ExpressionsO8VariableVy_xGxQpXEcfC", addr!(obuntu_aot_pred_init));
    syms.insert("_$s10Foundation20PredicateExpressionsO8VariableVMn", t.pe_var_desc as usize);
    syms.insert("_$s10Foundation20PredicateExpressionsO8VariableVy_xGAA0B10ExpressionAAMc", t.pe_var_pe_mc as usize);
    syms.insert("_$s10Foundation20PredicateExpressionsO8VariableVy_xGAA08StandardB10ExpressionAAMc", t.pe_var_spe_mc as usize);
    syms.insert("_$s10Foundation20PredicateExpressionsO7KeyPathVMn", t.pe_kp_desc as usize);
    syms.insert("_$s10Foundation20PredicateExpressionsO7KeyPathVy_xq_GAA0B10ExpressionAAMc", t.pe_kp_pe_mc as usize);
    syms.insert("_$s10Foundation20PredicateExpressionsO7KeyPathVy_xq_GAA08StandardB10ExpressionA2aGRzrlMc", t.pe_kp_spe_mc as usize);
    syms.insert("_$s10Foundation20PredicateExpressionsO10NilLiteralVMn", t.pe_nil_desc as usize);
    syms.insert("_$s10Foundation20PredicateExpressionsO10NilLiteralVy_xGAA0B10ExpressionAAMc", t.pe_nil_pe_mc as usize);
    syms.insert("_$s10Foundation20PredicateExpressionsO10NilLiteralVy_xGAA08StandardB10ExpressionAAMc", t.pe_nil_spe_mc as usize);
    syms.insert("_$s10Foundation20PredicateExpressionsO5EqualVMn", t.pe_eq_desc as usize);
    syms.insert("_$s10Foundation20PredicateExpressionsO5EqualVy_xq_GAA08StandardB10ExpressionA2aGRzAaGR_rlMc", t.pe_eq_spe_mc as usize);
    syms.insert("_$s10Foundation20PredicateExpressionsO15OptionalFlatMapVMn", t.pe_flat_desc as usize);
    syms.insert("_$s10Foundation20PredicateExpressionsO15OptionalFlatMapVy_xq_q0_q1_GAA0B10ExpressionAAMc", t.pe_flat_pe_mc as usize);
    syms.insert("_$s10Foundation20PredicateExpressionsO15OptionalFlatMapVy_xq_q0_q1_GAA08StandardB10ExpressionA2aGRzAaGR0_rlMc", t.pe_flat_spe_mc as usize);
    syms.insert("_$s10Foundation20PredicateExpressionsO9build_ArgyxxAA0B10ExpressionRzlFZ", addr!(obuntu_aot_pe_build_arg));
    syms.insert("_$s10Foundation20PredicateExpressionsO13build_KeyPath4root03keyF0AC0eF0Vy_xq_Gx_sAGCy6OutputQzq_GtAA0B10ExpressionRzr0_lFZ", addr!(obuntu_aot_pe_build_kp));
    syms.insert("_$s10Foundation20PredicateExpressionsO16build_NilLiteralAC0eF0Vy_xGylFZ", addr!(obuntu_aot_pe_build_nil));
    syms.insert("_$s10Foundation20PredicateExpressionsO11build_Equal3lhs3rhsAC0E0Vy_xq_Gx_q_tAA0B10ExpressionRzAaJR_SQ6OutputRpzAKQy_ALRSr0_lFZ", addr!(obuntu_aot_pe_build_eq));
    syms.insert("_$s10Foundation20PredicateExpressionsO13build_flatMapyAC012OptionalFlatF0Vy_xq0_q_q1_Gx_q_AC8VariableVy_q0_GXEtAA0B10ExpressionRzAaKR_q0_Sg6OutputRtzq1_SgAMRt_r2_lFZ", addr!(obuntu_aot_pe_build_flatmap));

    // Foundation.AttributedString / AttributeContainer / AttributedSubstring / AttributeScopes
    syms.insert("_$s10Foundation16AttributedStringVMa", ma_attr_str as *const () as usize);
    syms.insert("_$s10Foundation16AttributedStringVMn", t.attr_str_desc as usize);
    syms.insert("_$s10Foundation16AttributedStringVN", t.attr_str_meta as usize);
    syms.insert("_$s10Foundation16AttributedStringVSQAAMc", t.attr_str_sq_mc as usize);
    syms.insert("_$s10Foundation16AttributedStringVSHAAMc", t.attr_str_sh_mc as usize);
    syms.insert("_$s10Foundation16AttributedStringVAA0bC8ProtocolAAMc", t.attr_str_proto_mc as usize);
    syms.insert("_$s10Foundation16AttributedStringVACycfC", addr!(obuntu_aot_attr_str_empty));
    syms.insert("_$s10Foundation16AttributedStringV13stringLiteralACSS_tcfC", addr!(obuntu_aot_attr_str_init));
    syms.insert("_$s10Foundation16AttributedStringV_10attributesACSS_AA18AttributeContainerVtcfC", addr!(obuntu_aot_attr_str_init));
    syms.insert("_$s10Foundation16AttributedStringV9localized7options5table6bundle6locale7commentACSSAAE17LocalizationValueV_AC17FormattingOptionsVSSSgSo8NSBundleCSgAA6LocaleVSgs06StaticC0VSgtcfC", addr!(obuntu_aot_attr_str_localized));
    syms.insert("_$s10Foundation16AttributedStringV1poiyA2C_ACtFZ", addr!(obuntu_aot_attr_str_concat));
    syms.insert("_$s10Foundation16AttributedStringV2peoiyyACz_ACtFZ", addr!(obuntu_aot_attr_str_append_op));
    syms.insert("_$s10Foundation16AttributedStringV6appendyyxAA0bC8ProtocolRzlF", addr!(obuntu_aot_attr_str_append));
    syms.insert("_$s10Foundation16AttributedStringV10startIndexAC0E0Vvg", addr!(obuntu_aot_attr_str_start_index));
    syms.insert("_$s10Foundation16AttributedStringVy5ValueQzSgxmcAA0bC3KeyRzluis", addr!(obuntu_aot_attr_sub_key_set));
    syms.insert("_$s10Foundation16AttributedStringVyAA0B9SubstringVxcSXRzAC5IndexV5BoundRtzluiM", addr!(obuntu_aot_attr_str_sub_modify));
    syms.insert("_$s10Foundation24AttributedStringProtocolPAAE17settingAttributesyAA0bC0VAA18AttributeContainerVF", addr!(obuntu_aot_attr_str_setting_attrs));
    syms.insert("_$s10Foundation24AttributedStringProtocolPAAE19replacingAttributes_4withAA0bC0VAA18AttributeContainerV_AItF", addr!(obuntu_aot_attr_str_setting_attrs));
    syms.insert("_$s10Foundation16AttributedStringV5IndexVMa", ma_attr_idx as *const () as usize);
    syms.insert("_$s10Foundation16AttributedStringV5IndexVMn", t.attr_idx_desc as usize);
    syms.insert("_$s10Foundation16AttributedStringV5IndexVSQAAMc", t.attr_idx_sq_mc as usize);
    syms.insert("_$s10Foundation16AttributedStringV5IndexVSLAAMc", t.attr_idx_sl_mc as usize);
    syms.insert("_$s10Foundation16AttributedStringV5IndexV_6withinAESgSSADV_xtcAA0bC8ProtocolRzlufC", addr!(obuntu_aot_attr_idx_init_within));
    syms.insert("_$s10Foundation16AttributedStringV17FormattingOptionsVMa", ma_attr_fmt_opts as *const () as usize);
    syms.insert("_$s10Foundation16AttributedStringV17FormattingOptionsVMn", t.attr_fmt_opts_desc as usize);
    syms.insert("_$s10Foundation16AttributedStringV17FormattingOptionsVN", t.attr_fmt_opts_meta as usize);
    crate::set_algebra::register_option_set(syms, "10Foundation16AttributedStringV17FormattingOptionsV");
    syms.insert("_$s10Foundation18AttributeContainerVMa", ma_attr_container as *const () as usize);
    syms.insert("_$s10Foundation18AttributeContainerVMn", t.attr_container_desc as usize);
    syms.insert("_$s10Foundation18AttributeContainerVACycfC", addr!(obuntu_aot_attr_container_init));
    syms.insert("_$s10Foundation18AttributeContainerV7BuilderVMn", t.attr_builder_desc as usize);
    syms.insert("_$s10Foundation18AttributeContainerV13dynamicMemberAC7BuilderVy_xGs7KeyPathCyAA0B13DynamicLookupOxG_tcAA016AttributedStringG0RzluigZ", addr!(obuntu_aot_attr_container_init));
    syms.insert("_$s10Foundation18AttributeContainerV13dynamicMemberAC7BuilderVy_xGs7KeyPathCyAA0B13DynamicLookupOxG_tcAA016AttributedStringG0Rzluig", addr!(obuntu_aot_attr_container_pass));
    syms.insert("_$s10Foundation18AttributeContainerV7BuilderV14callAsFunctionyAC5ValueQzF", addr!(obuntu_aot_attr_container_pass));
    syms.insert("_$s10Foundation19AttributedSubstringVMa", ma_attr_sub as *const () as usize);
    syms.insert("_$s10Foundation19AttributedSubstringVMn", t.attr_sub_desc as usize);
    syms.insert("_$s10Foundation19AttributedSubstringVy5ValueQzSgxmcAA0B9StringKeyRzluis", addr!(obuntu_aot_attr_sub_key_set));
    syms.insert("_$s10Foundation22AttributeDynamicLookupOMn", t.attr_dynamic_lookup_desc as usize);
    syms.insert("_$s10Foundation15AttributeScopesO0A10AttributesVMn", t.attr_scope_fnd_desc as usize);
    syms.insert("_$s10Foundation15AttributeScopesO6AppKitE0dE10AttributesVMn", t.attr_scope_appkit_desc as usize);
    syms.insert("_$s10Foundation15AttributeScopesO7SwiftUIE0D12UIAttributesVMn", t.attr_scope_swiftui_desc as usize);
    let plain_prop = &crate::keypath::PLAIN_PROPERTY as *const u32 as usize;
    for sym in [
        "_$s10Foundation15AttributeScopesO0A10AttributesV24inlinePresentationIntentAE06InlinefgB0OvpMV",
        "_$s10Foundation15AttributeScopesO0A10AttributesV4linkAE04LinkB0OvpMV",
        "_$s10Foundation15AttributeScopesO0A10AttributesV9byteCountAE04BytefB0OvpMV",
        "_$s10Foundation15AttributeScopesO6AppKitE0dE10AttributesV15backgroundColorAF010BackgroundhB0OvpMV",
        "_$s10Foundation15AttributeScopesO6AppKitE0dE10AttributesV15foregroundColorAF010ForegroundhB0OvpMV",
        "_$s10Foundation15AttributeScopesO7SwiftUIE0D12UIAttributesV14underlineStyleAF09UnderlinehB0OvpMV",
        "_$s10Foundation15AttributeScopesO7SwiftUIE0D12UIAttributesV15foregroundColorAF010ForegroundhB0OvpMV",
        "_$s10Foundation15AttributeScopesO7SwiftUIE0D12UIAttributesV4fontAF04FontB0OvpMV",
        "_$s10Foundation22AttributeDynamicLookupO13dynamicMemberxs7KeyPathCyAA0B6ScopesO0A10AttributesVxG_tcAA016AttributedStringG0RzluipMV",
        "_$s10Foundation22AttributeDynamicLookupO6AppKitE13dynamicMemberxs7KeyPathCyAA0B6ScopesOADE0eF10AttributesVxG_tcAA016AttributedStringI0RzluipMV",
        "_$s10Foundation22AttributeDynamicLookupO7SwiftUIE13dynamicMemberxs7KeyPathCyAA0B6ScopesOADE0E12UIAttributesVxG_tcAA016AttributedStringI0RzluipMV",
    ] {
        syms.insert(sym, plain_prop);
    }
    for sym in [
        "_$s10Foundation15AttributeScopesO0A10AttributesV24inlinePresentationIntentAE06InlinefgB0Ovg",
        "_$s10Foundation15AttributeScopesO0A10AttributesV4linkAE04LinkB0Ovg",
        "_$s10Foundation15AttributeScopesO0A10AttributesV9byteCountAE04BytefB0Ovg",
        "_$s10Foundation15AttributeScopesO6AppKitE0dE10AttributesV15backgroundColorAF010BackgroundhB0Ovg",
        "_$s10Foundation15AttributeScopesO6AppKitE0dE10AttributesV15foregroundColorAF010ForegroundhB0Ovg",
        "_$s10Foundation15AttributeScopesO7SwiftUIE0D12UIAttributesV14underlineStyleAF09UnderlinehB0Ovg",
        "_$s10Foundation15AttributeScopesO7SwiftUIE0D12UIAttributesV15foregroundColorAF010ForegroundhB0Ovg",
        "_$s10Foundation15AttributeScopesO7SwiftUIE0D12UIAttributesV4fontAF04FontB0Ovg",
        "_$s10Foundation22AttributeDynamicLookupO13dynamicMemberxs7KeyPathCyAA0B6ScopesO0A10AttributesVxG_tcAA016AttributedStringG0Rzluig",
        "_$s10Foundation22AttributeDynamicLookupO6AppKitE13dynamicMemberxs7KeyPathCyAA0B6ScopesOADE0eF10AttributesVxG_tcAA016AttributedStringI0Rzluig",
        "_$s10Foundation22AttributeDynamicLookupO7SwiftUIE13dynamicMemberxs7KeyPathCyAA0B6ScopesOADE0E12UIAttributesVxG_tcAA016AttributedStringI0Rzluig",
    ] {
        syms.insert(sym, addr!(obuntu_aot_attr_scope_noop));
    }
    for &(mn_sym, n_sym, mc_sym, desc, meta, mc) in &t.scope_keys {
        syms.insert(mn_sym, desc as usize);
        syms.insert(n_sym, meta as usize);
        syms.insert(mc_sym, mc as usize);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swiftdata_container_context_insert_fetch_delete() {
        let mut syms = HashMap::new();
        crate::register_symbols(&mut syms);

        // Create ModelContainer and get mainContext
        let container = call(
            syms["_$s9SwiftData14ModelContainerC3for13migrationPlan14configurationsAcA010PersistentC0_pXpd_AA015SchemaMigrationG0_pXpSgAA0C13ConfigurationVdtKcfC"] as u64,
            0,
            0,
            &[0, 0, 0, 0],
        )
        .ints[0];
        assert!(container >= 0x1000);
        let ctx = call(
            syms["_$s9SwiftData14ModelContainerC11mainContextAA0cF0CvgTj"] as u64,
            container,
            0,
            &[],
        )
        .ints[0];
        assert!(ctx >= 0x1000);

        // Create a dummy model object and insert it
        let dummy_box = BoxClass::new("TestModel");
        let m1 = dummy_box.make(1u64);
        let m2 = dummy_box.make(2u64);
        call(syms["_$s9SwiftData12ModelContextC6insertyyxAA010PersistentC0RzlFTj"] as u64, ctx, 0, &[m1, dummy_box.md, 0]);
        call(syms["_$s9SwiftData12ModelContextC6insertyyxAA010PersistentC0RzlFTj"] as u64, ctx, 0, &[m2, dummy_box.md, 0]);

        // FetchDescriptor with nil predicate
        let mut desc_buf = 0u64;
        let nil_pred = 0u64;
        call(
            syms["_$s9SwiftData15FetchDescriptorV9predicate6sortByACyxG10Foundation9PredicateVyx_QPGSg_SayAG04SortD0VyxGGtcfC"] as u64,
            0,
            &raw mut desc_buf as u64,
            &[&raw const nil_pred as u64, 0, dummy_box.md, 0],
        );

        let count = call(
            syms["_$s9SwiftData12ModelContextC10fetchCountySiAA15FetchDescriptorVyxGKAA010PersistentC0RzlFTj"] as u64,
            ctx,
            0,
            &[&raw const desc_buf as u64, dummy_box.md, 0],
        )
        .ints[0];
        assert_eq!(count, 2);

        let arr = call(
            syms["_$s9SwiftData12ModelContextC5fetchySayxGAA15FetchDescriptorVyxGKAA010PersistentC0RzlFTj"] as u64,
            ctx,
            0,
            &[&raw const desc_buf as u64, dummy_box.md, 0],
        )
        .ints[0];
        assert_eq!(rd64(arr + 16), 2);
        assert_eq!(rd64(arr + 32), m1);
        assert_eq!(rd64(arr + 40), m2);
        release(m1);
        release(m2);

        // Delete one model and verify count drops to 1
        call(syms["_$s9SwiftData12ModelContextC6deleteyyxAA010PersistentC0RzlFTj"] as u64, ctx, 0, &[m1, dummy_box.md, 0]);
        let count2 = call(
            syms["_$s9SwiftData12ModelContextC10fetchCountySiAA15FetchDescriptorVyxGKAA010PersistentC0RzlFTj"] as u64,
            ctx,
            0,
            &[&raw const desc_buf as u64, dummy_box.md, 0],
        )
        .ints[0];
        assert_eq!(count2, 1);

        release(desc_buf);
        release(m1);
        release(m2);
        release(ctx);
        release(container);
    }

    #[test]
    fn attributed_string_init_and_equality() {
        let mut syms = HashMap::new();
        crate::register_symbols(&mut syms);

        let mut c = 0u64;
        call(syms["_$s10Foundation18AttributeContainerVACycfC"] as u64, 0, &raw mut c as u64, &[]);
        let s1 = SwiftString::from_bytes(b"Hello Maccy");
        let s2 = SwiftString::from_bytes(b"Hello Maccy");
        let mut a1 = 0u64;
        let mut a2 = 0u64;
        call(
            syms["_$s10Foundation16AttributedStringV_10attributesACSS_AA18AttributeContainerVtcfC"] as u64,
            0,
            &raw mut a1 as u64,
            &[s1.count_and_flags, s1.object, &raw const c as u64],
        );
        call(
            syms["_$s10Foundation16AttributedStringV_10attributesACSS_AA18AttributeContainerVtcfC"] as u64,
            0,
            &raw mut a2 as u64,
            &[s2.count_and_flags, s2.object, &raw const c as u64],
        );
        let eq = call(crate::swift_entry_addr!(obuntu_aot_attr_str_eq) as u64, 0, 0, &[&raw const a1 as u64, &raw const a2 as u64]).ints[0];
        assert_eq!(eq, 1);

        // Concatenate two AttributedStrings via `+` and verify resulting text.
        let mut sum = 0u64;
        call(
            syms["_$s10Foundation16AttributedStringV1poiyA2C_ACtFZ"] as u64,
            0,
            &raw mut sum as u64,
            &[&raw const a1 as u64, &raw const a2 as u64],
        );
        assert_eq!(attributed_string_text(&raw const sum as u64), "Hello MaccyHello Maccy");

        // AttributeScopes descriptors must have interned metadata for KeyPath demangling.
        for mangled in [
            "10Foundation22AttributeDynamicLookupO",
            "10Foundation15AttributeScopesO0A10AttributesV",
            "10Foundation15AttributeScopesO6AppKitE0dE10AttributesV",
            "10Foundation15AttributeScopesO7SwiftUIE0D12UIAttributesV",
        ] {
            let meta = crate::metadata::lookup_known_mangled_type(mangled);
            assert!(meta.is_some(), "missing interned metadata for {mangled}");
        }
        assert_ne!(syms["_$s10Foundation18AttributeContainerV7BuilderVMn"], 0);
        assert_ne!(syms["_$s10Foundation16AttributedStringV17FormattingOptionsVMa"], 0);

        release(sum);
        release(a1);
        release(a2);
        release(c);
    }
}
