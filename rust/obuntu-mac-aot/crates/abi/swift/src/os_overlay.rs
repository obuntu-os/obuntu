//! Apple `os` Swift overlay (`libswiftos`): `os.Logger`, `OSLog`, `os_log_type_t`,
//! `OSLogMessage`, `OSLogInterpolation`, `OSLogPrivacy`, `OSLogMetadata`,
//! `OSSignposter`, `OSSignpostID`, `OSSignpostError`, `OSSignpostIntervalState`,
//! and `OSAllocatedUnfairLock`.

use crate::metadata::{
    alloc_nominal_descriptor, intern_mangled_type, metadata_vwt, swift_getGenericMetadata,
    MetadataResponse, NominalTypeDescriptor, KIND_CLASS, KIND_ENUM, KIND_STRUCT,
};
use crate::stdlib::SwiftString;
use crate::swiftcc::SwiftFrame;
use obuntu_abi_darwin::sync::os_log_create;
use obuntu_abi_objc::runtime::{is_objc_instance, objc_retain};
use std::collections::HashMap;
use std::ffi::{c_void, CString};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

// --- OSLog Handle Helpers ---

static DEFAULT_OS_LOG: OnceLock<usize> = OnceLock::new();

pub fn default_os_log_handle() -> *mut c_void {
    *DEFAULT_OS_LOG.get_or_init(|| {
        let sub = CString::new("com.obuntu.default").unwrap();
        let cat = CString::new("default").unwrap();
        os_log_create(sub.as_ptr(), cat.as_ptr()) as usize
    }) as *mut c_void
}

pub fn create_os_log_handle(subsystem: &str, category: &str) -> *mut c_void {
    let sub = CString::new(subsystem.replace('\0', "")).unwrap_or_else(|_| CString::new("").unwrap());
    let cat = CString::new(category.replace('\0', "")).unwrap_or_else(|_| CString::new("").unwrap());
    os_log_create(sub.as_ptr(), cat.as_ptr())
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct SwiftOSLogger {
    pub log_handle: *mut c_void,
}

// --- Type Metadata & Nominal Descriptors ---

#[derive(Clone, Copy)]
pub struct OSTypeRecord {
    pub meta: *const c_void,
    pub desc: *const NominalTypeDescriptor,
}

unsafe impl Sync for OSTypeRecord {}
unsafe impl Send for OSTypeRecord {}

pub struct OSTypes {
    pub t_logger: OSTypeRecord,
    pub t_log_message: OSTypeRecord,
    pub t_log_interpolation: OSTypeRecord,
    pub t_log_privacy: OSTypeRecord,
    pub t_log_metadata: OSTypeRecord,
    pub t_signposter: OSTypeRecord,
    pub t_signpost_id: OSTypeRecord,
    pub t_signpost_error: OSTypeRecord,
    pub t_signpost_state: OSTypeRecord,
    pub t_unfair_lock: OSTypeRecord,
}

unsafe impl Sync for OSTypes {}
unsafe impl Send for OSTypes {}

fn make_os_type(
    mangled: &str,
    name: &'static str,
    kind: usize,
    size: usize,
    align: usize,
) -> OSTypeRecord {
    let flags = match kind {
        KIND_CLASS => 0x0000_0050,
        KIND_ENUM => 0x0000_0052,
        _ => 0x0000_0051,
    };
    let desc = alloc_nominal_descriptor(flags, name);
    let (meta, _) = intern_mangled_type(mangled, kind, size, align, desc as *const c_void);
    OSTypeRecord { meta, desc }
}

static OS_TYPES: OnceLock<OSTypes> = OnceLock::new();

pub fn os_types() -> &'static OSTypes {
    OS_TYPES.get_or_init(|| OSTypes {
        t_logger: make_os_type("2os6LoggerV", "Logger", KIND_STRUCT, 8, 8),
        t_log_message: make_os_type("2os12OSLogMessageV", "OSLogMessage", KIND_STRUCT, 16, 8),
        t_log_interpolation: make_os_type("2os18OSLogInterpolationV", "OSLogInterpolation", KIND_STRUCT, 24, 8),
        t_log_privacy: make_os_type("2os11OSLogPrivacyV", "OSLogPrivacy", KIND_STRUCT, 8, 8),
        t_log_metadata: make_os_type("2os13OSLogMetadataV", "OSLogMetadata", KIND_STRUCT, 16, 8),
        t_signposter: make_os_type("2os12OSSignposterV", "OSSignposter", KIND_STRUCT, 8, 8),
        t_signpost_id: make_os_type("2os12OSSignpostIDV", "OSSignpostID", KIND_STRUCT, 8, 8),
        t_signpost_error: make_os_type("2os15OSSignpostErrorO", "OSSignpostError", KIND_ENUM, 1, 1),
        t_signpost_state: make_os_type("2os23OSSignpostIntervalStateC", "OSSignpostIntervalState", KIND_CLASS, 32, 8),
        t_unfair_lock: make_os_type("2os21OSAllocatedUnfairLockV", "OSAllocatedUnfairLock", KIND_STRUCT, 8, 8),
    })
}

macro_rules! def_os_accessor {
    ($fn_name:ident, $field:ident) => {
        pub extern "C" fn $fn_name(_request: usize) -> MetadataResponse {
            MetadataResponse {
                value: os_types().$field.meta,
                state: 0,
            }
        }
    };
}

def_os_accessor!(ma_logger, t_logger);
def_os_accessor!(ma_log_message, t_log_message);
def_os_accessor!(ma_log_interpolation, t_log_interpolation);
def_os_accessor!(ma_log_privacy, t_log_privacy);
def_os_accessor!(ma_log_metadata, t_log_metadata);
def_os_accessor!(ma_signposter, t_signposter);
def_os_accessor!(ma_signpost_id, t_signpost_id);
def_os_accessor!(ma_signpost_error, t_signpost_error);
def_os_accessor!(ma_signpost_state, t_signpost_state);

pub extern "C" fn ma_unfair_lock(request: usize, state_meta: *const c_void) -> MetadataResponse {
    if state_meta.is_null() {
        return MetadataResponse {
            value: os_types().t_unfair_lock.meta,
            state: 0,
        };
    }
    let args = [state_meta, std::ptr::null()];
    swift_getGenericMetadata(
        request,
        args.as_ptr(),
        os_types().t_unfair_lock.desc as *const c_void,
    )
}

// --- Direct Rust-callable Helpers ---

pub extern "C" fn swift_os_logger_init_default() -> SwiftOSLogger {
    SwiftOSLogger {
        log_handle: default_os_log_handle(),
    }
}

pub extern "C" fn swift_os_logger_init(
    subsystem: SwiftString,
    category: SwiftString,
) -> SwiftOSLogger {
    SwiftOSLogger {
        log_handle: create_os_log_handle(&subsystem.to_utf8_string(), &category.to_utf8_string()),
    }
}

pub extern "C" fn swift_os_log_test_helper_flags() {}

// --- Darwin x86_64 `swiftcc` Entry Points ---

fn read_u64_slot(ptr: u64) -> u64 {
    let p = ptr as usize;
    if p >= 0x1000 && p < 0x0000_8000_0000_0000 && (p & 7) == 0 {
        unsafe { *(p as *const u64) }
    } else {
        0
    }
}

extern "C" fn body_logger_init_default(f: &mut SwiftFrame) {
    let h = default_os_log_handle() as u64;
    f.write_indirect_u64(h);
}

extern "C" fn body_logger_init_sub_cat(f: &mut SwiftFrame) {
    let sub = SwiftString {
        count_and_flags: f.arg(0),
        object: f.arg(1),
    }
    .to_utf8_string();
    let cat = SwiftString {
        count_and_flags: f.arg(2),
        object: f.arg(3),
    }
    .to_utf8_string();
    let h = create_os_log_handle(&sub, &cat) as u64;
    f.write_indirect_u64(h);
}

extern "C" fn body_logger_from_log(f: &mut SwiftFrame) {
    let h = if f.arg(0) != 0 {
        f.arg(0)
    } else {
        default_os_log_handle() as u64
    };
    f.write_indirect_u64(h);
}

extern "C" fn body_logger_object(f: &mut SwiftFrame) {
    let h = if f.self_ != 0 {
        read_u64_slot(f.self_)
    } else {
        f.arg(0)
    };
    let out = if h != 0 {
        if is_objc_instance(h as *const c_void) {
            objc_retain(h as *mut c_void);
        }
        h
    } else {
        default_os_log_handle() as u64
    };
    f.ret1(out);
}

extern "C" fn body_signposter_from_logger(f: &mut SwiftFrame) {
    let h = read_u64_slot(f.arg(0));
    let out = if h != 0 { h } else { default_os_log_handle() as u64 };
    f.write_indirect_u64(out);
}

extern "C" fn body_signpost_id_new(f: &mut SwiftFrame) {
    static NEXT_SIGNPOST_ID: AtomicU64 = AtomicU64::new(1);
    f.write_indirect_u64(NEXT_SIGNPOST_ID.fetch_add(1, Ordering::Relaxed));
}

extern "C" fn body_signpost_id_object(f: &mut SwiftFrame) {
    let id = if f.arg(1) != 0 { f.arg(1) } else { 1 };
    f.write_indirect_u64(id);
}

extern "C" fn body_signpost_id_raw(f: &mut SwiftFrame) {
    f.ret1(read_u64_slot(f.self_));
}

extern "C" fn body_signpost_id_exclusive(f: &mut SwiftFrame) {
    f.write_indirect_u64(0xeeee_b0b5_b2b2_eeee);
}

extern "C" fn body_signpost_state_init(f: &mut SwiftFrame) {
    let p = f.self_ as usize;
    if p >= 0x1000 && p < 0x0000_8000_0000_0000 && (p & 7) == 0 {
        let id = read_u64_slot(f.arg(0));
        unsafe {
            *((p + 16) as *mut u64) = id;
            *((p + 24) as *mut u32) = (f.arg(1) & 1) as u32;
        }
    }
    f.ret1(f.self_);
}

extern "C" fn body_signpost_state_id(f: &mut SwiftFrame) {
    let p = f.self_ as usize;
    let id = if p >= 0x1000 && p < 0x0000_8000_0000_0000 && (p & 7) == 0 {
        unsafe { *((p + 16) as *const u64) }
    } else {
        0
    };
    f.write_indirect_u64(id);
}

extern "C" fn body_signpost_consume(f: &mut SwiftFrame) {
    let p = f.arg(0) as usize;
    let mut double_end = 0u8;
    if p >= 0x1000 && p < 0x0000_8000_0000_0000 && (p & 7) == 0 {
        let was_open = unsafe { *((p + 24) as *const u32) } != 0;
        unsafe {
            *((p + 24) as *mut u32) = 0;
        }
        if !was_open {
            double_end = 1;
        }
    }
    let out = f.indirect as usize;
    if out >= 0x1000 && out < 0x0000_8000_0000_0000 {
        unsafe {
            *(out as *mut u8) = double_end;
        }
    }
    f.ret1(double_end as u64);
}

extern "C" fn body_os_log_noop(_f: &mut SwiftFrame) {}

extern "C" fn body_os_log_default(f: &mut SwiftFrame) {
    f.ret1(default_os_log_handle() as u64);
}

extern "C" fn body_os_log_create_objc(f: &mut SwiftFrame) {
    let sub = SwiftString {
        count_and_flags: f.arg(0),
        object: f.arg(1),
    }
    .to_utf8_string();
    let cat = SwiftString {
        count_and_flags: f.arg(2),
        object: f.arg(3),
    }
    .to_utf8_string();
    f.ret1(create_os_log_handle(&sub, &cat) as u64);
}

extern "C" fn body_const<const V: u64>(f: &mut SwiftFrame) {
    f.ret1(V);
}

extern "C" fn body_const_indirect<const V: u64>(f: &mut SwiftFrame) {
    f.write_indirect_u64(V);
}

extern "C" fn body_log_interp_init(f: &mut SwiftFrame) {
    let out = f.indirect as usize;
    if out >= 0x1000 && out < 0x0000_8000_0000_0000 && (out & 7) == 0 {
        unsafe {
            std::ptr::write_bytes(out as *mut u8, 0, 24);
        }
    }
    f.ret1(0);
}

extern "C" fn body_log_interp_append_literal(_f: &mut SwiftFrame) {}

extern "C" fn body_log_msg_init_interp(f: &mut SwiftFrame) {
    let out = f.indirect as usize;
    if out >= 0x1000 && out < 0x0000_8000_0000_0000 && (out & 7) == 0 {
        unsafe {
            std::ptr::write_bytes(out as *mut u8, 0, 16);
        }
    }
    f.ret1(0);
}

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_os_logger_init_default, body_logger_init_default);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_os_logger_init_sub_cat, body_logger_init_sub_cat);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_os_logger_from_log, body_logger_from_log);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_os_logger_object, body_logger_object);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_os_signposter_from_logger, body_signposter_from_logger);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_os_signpost_id_new, body_signpost_id_new);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_os_signpost_id_object, body_signpost_id_object);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_os_signpost_id_raw, body_signpost_id_raw);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_os_signpost_id_exclusive, body_signpost_id_exclusive);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_os_signpost_state_init, body_signpost_state_init);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_os_signpost_state_id, body_signpost_state_id);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_os_signpost_consume, body_signpost_consume);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_os_log_noop, body_os_log_noop);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_os_log_default, body_os_log_default);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_os_log_create_objc, body_os_log_create_objc);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_os_const_0, body_const::<0>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_os_const_1, body_const::<1>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_os_const_2, body_const::<2>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_os_const_16, body_const::<16>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_os_const_17, body_const::<17>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_os_privacy_auto, body_const_indirect::<0>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_os_privacy_public, body_const_indirect::<1>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_os_privacy_private, body_const_indirect::<2>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_os_log_interp_init, body_log_interp_init);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_os_log_interp_append, body_log_interp_append_literal);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_os_log_msg_init, body_log_msg_init_interp);

static SIGNPOST_ERR_NO_ERROR_TAG: u32 = 0;
static SIGNPOST_ERR_DOUBLE_END_TAG: u32 = 1;

fn register_os_triple(
    syms: &mut HashMap<&'static str, usize>,
    ma_sym: &'static str,
    mn_sym: &'static str,
    n_sym: &'static str,
    rec: OSTypeRecord,
    ma_addr: usize,
) {
    syms.insert(ma_sym, ma_addr);
    syms.insert(mn_sym, rec.desc as usize);
    syms.insert(n_sym, rec.meta as usize);
}

pub fn register_os_overlay_symbols(syms: &mut HashMap<&'static str, usize>) {
    let ot = os_types();

    // Type metadata (*Ma, *Mn, *N) & VWT (*WV / *_WV)
    register_os_triple(syms, "_$s2os6LoggerVMa", "_$s2os6LoggerVMn", "_$s2os6LoggerVN", ot.t_logger, ma_logger as *const () as usize);
    let logger_vwt = metadata_vwt(ot.t_logger.meta) as usize;
    syms.insert("_$s2os6LoggerVWV", logger_vwt);
    syms.insert("_$s2os6LoggerV_WV", logger_vwt);

    register_os_triple(syms, "_$s2os12OSLogMessageVMa", "_$s2os12OSLogMessageVMn", "_$s2os12OSLogMessageVN", ot.t_log_message, ma_log_message as *const () as usize);
    register_os_triple(syms, "_$s2os18OSLogInterpolationVMa", "_$s2os18OSLogInterpolationVMn", "_$s2os18OSLogInterpolationVN", ot.t_log_interpolation, ma_log_interpolation as *const () as usize);
    register_os_triple(syms, "_$s2os11OSLogPrivacyVMa", "_$s2os11OSLogPrivacyVMn", "_$s2os11OSLogPrivacyVN", ot.t_log_privacy, ma_log_privacy as *const () as usize);
    register_os_triple(syms, "_$s2os13OSLogMetadataVMa", "_$s2os13OSLogMetadataVMn", "_$s2os13OSLogMetadataVN", ot.t_log_metadata, ma_log_metadata as *const () as usize);
    register_os_triple(syms, "_$s2os12OSSignposterVMa", "_$s2os12OSSignposterVMn", "_$s2os12OSSignposterVN", ot.t_signposter, ma_signposter as *const () as usize);
    register_os_triple(syms, "_$s2os12OSSignpostIDVMa", "_$s2os12OSSignpostIDVMn", "_$s2os12OSSignpostIDVN", ot.t_signpost_id, ma_signpost_id as *const () as usize);
    register_os_triple(syms, "_$s2os15OSSignpostErrorOMa", "_$s2os15OSSignpostErrorOMn", "_$s2os15OSSignpostErrorON", ot.t_signpost_error, ma_signpost_error as *const () as usize);
    register_os_triple(syms, "_$s2os23OSSignpostIntervalStateCMa", "_$s2os23OSSignpostIntervalStateCMn", "_$s2os23OSSignpostIntervalStateCN", ot.t_signpost_state, ma_signpost_state as *const () as usize);
    register_os_triple(syms, "_$s2os21OSAllocatedUnfairLockVMa", "_$s2os21OSAllocatedUnfairLockVMn", "_$s2os21OSAllocatedUnfairLockVN", ot.t_unfair_lock, ma_unfair_lock as *const () as usize);

    // OSSignpostError enum case tags
    syms.insert("_$s2os15OSSignpostErrorO7noErroryA2CmFWC", (&SIGNPOST_ERR_NO_ERROR_TAG as *const u32) as usize);
    syms.insert("_$s2os15OSSignpostErrorO9doubleEndyA2CmFWC", (&SIGNPOST_ERR_DOUBLE_END_TAG as *const u32) as usize);

    // Misc helper
    syms.insert("_$s2os21_osLogTestHelperFlagsyyF", swift_os_log_test_helper_flags as *const () as usize);

    #[cfg(target_arch = "x86_64")]
    let entries: &[(&'static str, usize)] = &[
        // os.Logger
        ("_$s2os6LoggerVACycfC", crate::swift_entry_addr!(obuntu_aot_os_logger_init_default)),
        ("_$s2os6LoggerV9subsystem8categoryACSS_SStcfC", crate::swift_entry_addr!(obuntu_aot_os_logger_init_sub_cat)),
        ("_$s2os6LoggerVyACSo03OS_A4_logCcfC", crate::swift_entry_addr!(obuntu_aot_os_logger_from_log)),
        ("_$s2os6LoggerVyACSo03OS_a1_C0CcfC", crate::swift_entry_addr!(obuntu_aot_os_logger_from_log)),
        ("_$s2os6LoggerV9logObjectSo03OS_a1_C0Cvg", crate::swift_entry_addr!(obuntu_aot_os_logger_object)),
        ("_$s2os6LoggerV3logSo03OS_a1_C0Cvg", crate::swift_entry_addr!(obuntu_aot_os_logger_object)),
        // OSLogMessage / OSLogInterpolation / OSLogPrivacy
        ("_$s2os18OSLogInterpolationV15literalCapacity18interpolationCountACSi_SitcfC", crate::swift_entry_addr!(obuntu_aot_os_log_interp_init)),
        ("_$s2os18OSLogInterpolationV13appendLiteralyySSF", crate::swift_entry_addr!(obuntu_aot_os_log_interp_append)),
        ("_$s2os12OSLogMessageV19stringInterpolationAcA0B13InterpolationV_tcfC", crate::swift_entry_addr!(obuntu_aot_os_log_msg_init)),
        ("_$s2os11OSLogPrivacyV4autoACvgZ", crate::swift_entry_addr!(obuntu_aot_os_privacy_auto)),
        ("_$s2os11OSLogPrivacyV6publicACvgZ", crate::swift_entry_addr!(obuntu_aot_os_privacy_public)),
        ("_$s2os11OSLogPrivacyV7privateACvgZ", crate::swift_entry_addr!(obuntu_aot_os_privacy_private)),
        // OSSignposter / OSSignpostID / OSSignpostIntervalState
        ("_$s2os12OSSignposterV9subsystem8categoryACSS_SStcfC", crate::swift_entry_addr!(obuntu_aot_os_logger_init_sub_cat)),
        ("_$s2os12OSSignposterV9logHandleACSo03OS_a1_C0C_tcfC", crate::swift_entry_addr!(obuntu_aot_os_logger_from_log)),
        ("_$s2os12OSSignposterV9logHandleSo03OS_a1_C0Cvg", crate::swift_entry_addr!(obuntu_aot_os_logger_object)),
        ("_$s2os12OSSignposterV6loggerAcA6LoggerV_tcfC", crate::swift_entry_addr!(obuntu_aot_os_signposter_from_logger)),
        ("_$s2os12OSSignpostIDV3logACSo03OS_a1_D0C_tcfC", crate::swift_entry_addr!(obuntu_aot_os_signpost_id_new)),
        ("_$s2os12OSSignpostIDV3log6objectACSo03OS_a1_D0C_yXltcfC", crate::swift_entry_addr!(obuntu_aot_os_signpost_id_object)),
        ("_$s2os12OSSignpostIDV8rawValues6UInt64Vvg", crate::swift_entry_addr!(obuntu_aot_os_signpost_id_raw)),
        ("_$s2os12OSSignpostIDV9exclusiveACvgZ", crate::swift_entry_addr!(obuntu_aot_os_signpost_id_exclusive)),
        ("_$s2os23OSSignpostIntervalStateC2id6isOpenAcA0B2IDV_Sbtcfc", crate::swift_entry_addr!(obuntu_aot_os_signpost_state_init)),
        ("_$s2os23OSSignpostIntervalStateC10signpostIDAA0bF0Vvg", crate::swift_entry_addr!(obuntu_aot_os_signpost_state_id)),
        ("_$s2os28checkForErrorAndConsumeState5stateAA010OSSignpostD0OAA0i8IntervalG0C_tF", crate::swift_entry_addr!(obuntu_aot_os_signpost_consume)),
        // os_log / os_signpost functions
        ("_$s2os0A4_log_3dso0B04type_ys12StaticStringV_SVSgSo03OS_a1_B0CSo0a1_b1_D2_tas7CVarArg_pdtF", crate::swift_entry_addr!(obuntu_aot_os_log_noop)),
        ("_$s2os0A4_log_3dso0B0__ySo0a1_B7_type_ta_SVSo03OS_a1_B0Cs12StaticStringVs7CVarArg_pdtF", crate::swift_entry_addr!(obuntu_aot_os_log_noop)),
        ("_$s2os0A9_signpost_3dso3log4name0B2IDySo0a1_B7_type_ta_SVSo03OS_a1_D0Cs12StaticStringVAA010OSSignpostF0VtF", crate::swift_entry_addr!(obuntu_aot_os_log_noop)),
        ("_$s2os0A9_signpost_3dso3log4name0B2ID__ySo0a1_B7_type_ta_SVSo03OS_a1_D0Cs12StaticStringVAA010OSSignpostF0VALs7CVarArg_pdtF", crate::swift_entry_addr!(obuntu_aot_os_log_noop)),
        // OS_os_log & os_log_type_t Swift extensions
        ("_$sSo13os_log_type_ta0A0E7defaultABvgZ", crate::swift_entry_addr!(obuntu_aot_os_const_0)),
        ("_$sSo13os_log_type_ta0A0E4infoABvgZ", crate::swift_entry_addr!(obuntu_aot_os_const_1)),
        ("_$sSo13os_log_type_ta0A0E5debugABvgZ", crate::swift_entry_addr!(obuntu_aot_os_const_2)),
        ("_$sSo13os_log_type_ta0A0E5errorABvgZ", crate::swift_entry_addr!(obuntu_aot_os_const_16)),
        ("_$sSo13os_log_type_ta0A0E5faultABvgZ", crate::swift_entry_addr!(obuntu_aot_os_const_17)),
        ("_$sSo18os_signpost_type_ta0A0E5eventABvgZ", crate::swift_entry_addr!(obuntu_aot_os_const_0)),
        ("_$sSo18os_signpost_type_ta0A0E5beginABvgZ", crate::swift_entry_addr!(obuntu_aot_os_const_1)),
        ("_$sSo18os_signpost_type_ta0A0E3endABvgZ", crate::swift_entry_addr!(obuntu_aot_os_const_2)),
        ("_$sSo9OS_os_logC0B0E7defaultABvgZ", crate::swift_entry_addr!(obuntu_aot_os_log_default)),
        ("_$sSo9OS_os_logC0B0E9subsystem8categoryABSS_SStcfC", crate::swift_entry_addr!(obuntu_aot_os_log_create_objc)),
        ("_$sSo9OS_os_logC0B0E16signpostsEnabledSbvg", crate::swift_entry_addr!(obuntu_aot_os_const_0)),
    ];

    #[cfg(not(target_arch = "x86_64"))]
    let entries: &[(&'static str, usize)] = &[
        ("_$s2os6LoggerVACycfC", swift_os_logger_init_default as *const () as usize),
        ("_$s2os6LoggerV9subsystem8categoryACSS_SStcfC", swift_os_logger_init as *const () as usize),
        ("_$s2os6LoggerVyACSo03OS_A4_logCcfC", swift_os_logger_init_default as *const () as usize),
        ("_$s2os6LoggerVyACSo03OS_a1_C0CcfC", swift_os_logger_init_default as *const () as usize),
        ("_$s2os6LoggerV9logObjectSo03OS_a1_C0Cvg", swift_os_logger_init_default as *const () as usize),
        ("_$s2os6LoggerV3logSo03OS_a1_C0Cvg", swift_os_logger_init_default as *const () as usize),
    ];

    for &(k, v) in entries {
        syms.insert(k, v);
    }
}
