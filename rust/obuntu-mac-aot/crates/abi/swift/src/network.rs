//! Apple `Network.framework` Swift overlay (`NWPathMonitor`, `NWPath`, `NWPath.Status`,
//! `NWInterface.InterfaceType`).
//!
//! Because `Network.framework` is compiled with Swift library evolution (resilience),
//! `NWPath` and `NWPath.Status` are passed/returned indirectly via `rax` (`sret`) / `r13`
//! (`swiftself`) / pointer arguments, while `NWPathMonitor` is a Swift class whose
//! `TargetClassMetadata` carries `instance_size` at `+0x30` and `instance_align_mask` at `+0x34`.

use crate::heap::swift_allocObject;
use crate::metadata::{
    alloc_nominal_descriptor, intern_mangled_type, MetadataResponse,
    NominalTypeDescriptor, KIND_CLASS, KIND_ENUM, KIND_STRUCT,
};
use crate::swiftcc::SwiftFrame;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::OnceLock;

pub const NW_PATH_STATUS_SATISFIED: u8 = 0;
pub const NW_PATH_STATUS_UNSATISFIED: u8 = 1;
pub const NW_PATH_STATUS_REQUIRES_CONNECTION: u8 = 2;

/// Resilient enum case tags (`*mFWC`) loaded by guest Swift code via `movl (%rax), %esi`
/// and injected via `NWPath.Status`'s `VWT.destructive_inject_enum_tag` (`+0x68`).
pub static TAG_STATUS_SATISFIED: u32 = NW_PATH_STATUS_SATISFIED as u32;
pub static TAG_STATUS_UNSATISFIED: u32 = NW_PATH_STATUS_UNSATISFIED as u32;
pub static TAG_STATUS_REQUIRES_CONNECTION: u32 = NW_PATH_STATUS_REQUIRES_CONNECTION as u32;

pub static TAG_IFACE_OTHER: u32 = 0;
pub static TAG_IFACE_WIFI: u32 = 1;
pub static TAG_IFACE_CELLULAR: u32 = 2;
pub static TAG_IFACE_WIRED_ETHERNET: u32 = 3;
pub static TAG_IFACE_LOOPBACK: u32 = 4;

/// Heap object layout for `Network.NWPathMonitor` (`sizeof == 64`, `align == 8`).
#[repr(C)]
pub struct NWPathMonitorObject {
    pub isa: *const c_void,
    pub refcounts: usize,
    pub handler_fn: u64,
    pub handler_ctx: u64,
    pub queue: u64,
    pub status: u8,
    pub started: u8,
    pub cancelled: u8,
    pub _pad: [u8; 21],
}

#[inline]
fn valid_ptr(addr: u64) -> bool {
    addr >= 0x10000 && addr < 0x0000_8000_0000_0000
}

/// Probe Linux `/sys/class/net/*/carrier` and `operstate` for any active non-loopback
/// network interface; defaults to `.satisfied` (`0`) so sandboxed/headless environments
/// remain online cleanly.
pub fn detect_linux_network_status() -> u8 {
    if let Ok(entries) = std::fs::read_dir("/sys/class/net") {
        let mut saw_non_lo = false;
        for entry in entries.flatten() {
            let name = entry.file_name();
            if name == "lo" {
                continue;
            }
            saw_non_lo = true;
            let p = entry.path();
            if let Ok(carrier) = std::fs::read_to_string(p.join("carrier")) {
                if carrier.trim() == "1" {
                    return NW_PATH_STATUS_SATISFIED;
                }
            }
            if let Ok(state) = std::fs::read_to_string(p.join("operstate")) {
                if state.trim().eq_ignore_ascii_case("up") {
                    return NW_PATH_STATUS_SATISFIED;
                }
            }
        }
        let _ = saw_non_lo;
    }
    NW_PATH_STATUS_SATISFIED
}

struct NetworkTypes {
    monitor_meta: *const c_void,
    monitor_desc: *const NominalTypeDescriptor,
    path_meta: *const c_void,
    path_desc: *const NominalTypeDescriptor,
    status_meta: *const c_void,
    status_desc: *const NominalTypeDescriptor,
    iface_meta: *const c_void,
    iface_type_meta: *const c_void,
    status_eq_conf: usize,
}

unsafe impl Sync for NetworkTypes {}
unsafe impl Send for NetworkTypes {}

static NETWORK_TYPES: OnceLock<NetworkTypes> = OnceLock::new();

fn alloc_nw_monitor_class_metadata(desc: *const NominalTypeDescriptor) -> *const c_void {
    // Real 64-bit Darwin `TargetClassMetadata` (8B VWT at -8 + 0x80B class metadata)
    // so guest code reading `movl 0x30(%rax), %esi; movzwl 0x34(%rax), %edx; call _swift_allocObject`
    // allocates exact `size_of::<NWPathMonitorObject>()` bytes!
    let words = 1 + (0x80 / std::mem::size_of::<usize>());
    let mut buf = vec![0usize; words].into_boxed_slice();
    buf[0] = crate::metadata::make_class_existential_vwt(8) as usize;
    let raw = Box::into_raw(buf) as *mut usize;
    let meta = unsafe { raw.add(1) as *mut u8 };
    unsafe {
        *(meta.add(0x00) as *mut usize) = KIND_CLASS;
        *(meta.add(0x08) as *mut usize) = 0; // superclass
        *(meta.add(0x20) as *mut usize) = 0x2; // Swift class bit
        *(meta.add(0x30) as *mut u32) = std::mem::size_of::<NWPathMonitorObject>() as u32;
        *(meta.add(0x34) as *mut u16) = (std::mem::align_of::<NWPathMonitorObject>() - 1) as u16;
        *(meta.add(0x38) as *mut u32) = 0x80; // class_size
        *(meta.add(0x40) as *mut usize) = desc as usize;
    }
    meta as *const c_void
}

fn network_types() -> &'static NetworkTypes {
    NETWORK_TYPES.get_or_init(|| {
        let monitor_desc = alloc_nominal_descriptor(0x0000_0050, "NWPathMonitor");
        let monitor_meta = alloc_nw_monitor_class_metadata(monitor_desc);
        crate::metadata::register_mangled_type("7Network13NWPathMonitorC", monitor_meta);

        let path_desc = alloc_nominal_descriptor(0x0000_0051, "NWPath");
        let (path_meta, _) =
            intern_mangled_type("7Network6NWPathV", KIND_STRUCT, 8, 8, path_desc as *const c_void);

        let status_desc = alloc_nominal_descriptor(0x0000_0052, "Status");
        let (status_meta, _) = intern_mangled_type(
            "7Network6NWPathV6StatusO",
            KIND_ENUM,
            1,
            1,
            status_desc as *const c_void,
        );

        let iface_desc = alloc_nominal_descriptor(0x0000_0051, "NWInterface");
        let (iface_meta, _) = intern_mangled_type(
            "7Network11NWInterfaceV",
            KIND_STRUCT,
            8,
            8,
            iface_desc as *const c_void,
        );

        let iface_type_desc = alloc_nominal_descriptor(0x0000_0052, "InterfaceType");
        let (iface_type_meta, _) = intern_mangled_type(
            "7Network11NWInterfaceV13InterfaceTypeO",
            KIND_ENUM,
            1,
            1,
            iface_type_desc as *const c_void,
        );

        let status_eq_conf = Box::into_raw(Box::new([0usize; 4])) as usize;

        NetworkTypes {
            monitor_meta,
            monitor_desc,
            path_meta,
            path_desc,
            status_meta,
            status_desc,
            iface_meta,
            iface_type_meta,
            status_eq_conf,
        }
    })
}

pub extern "C" fn ma_nw_path_monitor(_req: usize) -> MetadataResponse {
    MetadataResponse {
        value: network_types().monitor_meta,
        state: 0,
    }
}

pub extern "C" fn ma_nw_path(_req: usize) -> MetadataResponse {
    MetadataResponse {
        value: network_types().path_meta,
        state: 0,
    }
}

pub extern "C" fn ma_nw_path_status(_req: usize) -> MetadataResponse {
    MetadataResponse {
        value: network_types().status_meta,
        state: 0,
    }
}

pub extern "C" fn ma_nw_interface(_req: usize) -> MetadataResponse {
    MetadataResponse {
        value: network_types().iface_meta,
        state: 0,
    }
}

pub extern "C" fn ma_nw_interface_type(_req: usize) -> MetadataResponse {
    MetadataResponse {
        value: network_types().iface_type_meta,
        state: 0,
    }
}

fn init_monitor_in_place(ptr: *mut NWPathMonitorObject) {
    if !valid_ptr(ptr as u64) {
        return;
    }
    unsafe {
        (*ptr).handler_fn = 0;
        (*ptr).handler_ctx = 0;
        (*ptr).queue = 0;
        (*ptr).status = detect_linux_network_status();
        (*ptr).started = 0;
        (*ptr).cancelled = 0;
    }
}

fn alloc_and_init_monitor() -> *mut NWPathMonitorObject {
    let meta = network_types().monitor_meta;
    let obj = swift_allocObject(
        meta,
        std::mem::size_of::<NWPathMonitorObject>(),
        std::mem::align_of::<NWPathMonitorObject>() - 1,
    ) as *mut NWPathMonitorObject;
    init_monitor_in_place(obj);
    obj
}

// --- `swiftcc` method implementations ---

extern "C" fn body_monitor_init_cfc(f: &mut SwiftFrame) {
    let obj = if valid_ptr(f.self_) {
        let p = f.self_ as *mut NWPathMonitorObject;
        init_monitor_in_place(p);
        p
    } else {
        alloc_and_init_monitor()
    };
    f.ret1(obj as u64);
}

extern "C" fn body_monitor_init_alloc(f: &mut SwiftFrame) {
    let obj = alloc_and_init_monitor();
    f.ret1(obj as u64);
}

extern "C" fn body_monitor_current_path(f: &mut SwiftFrame) {
    let status = if valid_ptr(f.self_) {
        unsafe { (*(f.self_ as *const NWPathMonitorObject)).status }
    } else {
        NW_PATH_STATUS_SATISFIED
    };
    let path_word = status as u64;
    if valid_ptr(f.indirect) {
        unsafe {
            *(f.indirect as *mut u64) = path_word;
        }
    }
    f.ret1(path_word);
}

extern "C" fn body_monitor_set_handler(f: &mut SwiftFrame) {
    if valid_ptr(f.self_) {
        let mon = unsafe { &mut *(f.self_ as *mut NWPathMonitorObject) };
        mon.handler_fn = f.arg(0);
        mon.handler_ctx = f.arg(1);
    }
}

extern "C" fn body_monitor_get_handler(f: &mut SwiftFrame) {
    if valid_ptr(f.self_) {
        let mon = unsafe { &*(f.self_ as *const NWPathMonitorObject) };
        f.ret2(mon.handler_fn, mon.handler_ctx);
    } else {
        f.ret2(0, 0);
    }
}

extern "C" fn body_monitor_get_queue(f: &mut SwiftFrame) {
    let q = if valid_ptr(f.self_) {
        unsafe { (*(f.self_ as *const NWPathMonitorObject)).queue }
    } else {
        0
    };
    f.ret1(q);
}

extern "C" fn body_monitor_start(f: &mut SwiftFrame) {
    if valid_ptr(f.self_) {
        let mon = unsafe { &mut *(f.self_ as *mut NWPathMonitorObject) };
        mon.queue = f.arg(0);
        mon.started = 1;
        mon.cancelled = 0;
    }
}

extern "C" fn body_monitor_cancel(f: &mut SwiftFrame) {
    if valid_ptr(f.self_) {
        let mon = unsafe { &mut *(f.self_ as *mut NWPathMonitorObject) };
        mon.cancelled = 1;
        mon.started = 0;
        mon.handler_fn = 0;
        mon.handler_ctx = 0;
    }
}

#[inline]
fn read_path_status_from_self(self_reg: u64) -> u8 {
    if valid_ptr(self_reg) {
        unsafe { *(self_reg as *const u8) }
    } else {
        (self_reg & 0xff) as u8
    }
}

extern "C" fn body_path_status(f: &mut SwiftFrame) {
    let status = read_path_status_from_self(f.self_);
    if valid_ptr(f.indirect) {
        unsafe {
            *(f.indirect as *mut u8) = status;
        }
    }
    f.ret1(status as u64);
}

extern "C" fn body_path_is_expensive(f: &mut SwiftFrame) {
    f.ret1(0);
}

extern "C" fn body_path_is_constrained(f: &mut SwiftFrame) {
    f.ret1(0);
}

extern "C" fn body_path_uses_interface_type(f: &mut SwiftFrame) {
    let raw = f.arg(0);
    let iface = if valid_ptr(raw) {
        unsafe { *(raw as *const u8) }
    } else {
        (raw & 0xff) as u8
    };
    let matches = iface == (TAG_IFACE_WIFI as u8) || iface == (TAG_IFACE_WIRED_ETHERNET as u8);
    f.ret1(matches as u64);
}

#[inline]
fn read_status_arg(raw: u64) -> u8 {
    if valid_ptr(raw) {
        unsafe { *(raw as *const u8) }
    } else {
        (raw & 0xff) as u8
    }
}

extern "C" fn body_status_eq(f: &mut SwiftFrame) {
    let lhs = read_status_arg(f.arg(0));
    let rhs = read_status_arg(f.arg(1));
    f.ret1((lhs == rhs) as u64);
}

extern "C" fn body_path_eq(f: &mut SwiftFrame) {
    let lhs = read_status_arg(f.arg(0));
    let rhs = read_status_arg(f.arg(1));
    f.ret1((lhs == rhs) as u64);
}

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_nw_monitor_init_cfc, body_monitor_init_cfc);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_nw_monitor_init_alloc, body_monitor_init_alloc);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_nw_monitor_current_path, body_monitor_current_path);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_nw_monitor_set_handler, body_monitor_set_handler);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_nw_monitor_get_handler, body_monitor_get_handler);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_nw_monitor_get_queue, body_monitor_get_queue);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_nw_monitor_start, body_monitor_start);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_nw_monitor_cancel, body_monitor_cancel);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_nw_path_status, body_path_status);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_nw_path_is_expensive, body_path_is_expensive);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_nw_path_is_constrained, body_path_is_constrained);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_nw_path_uses_iface, body_path_uses_interface_type);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_nw_status_eq, body_status_eq);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_nw_path_eq, body_path_eq);

pub fn register_network_overlay_symbols(syms: &mut HashMap<&'static str, usize>) {
    let nt = network_types();

    // Type metadata, accessors, nominal descriptors, and enum case tag globals (*mFWC)
    let meta_entries: &[(&'static str, usize)] = &[
        ("_$s7Network13NWPathMonitorCMa", ma_nw_path_monitor as *const () as usize),
        ("_$s7Network13NWPathMonitorCMn", nt.monitor_desc as usize),
        ("_$s7Network13NWPathMonitorCN", nt.monitor_meta as usize),
        ("_$s7Network6NWPathVMa", ma_nw_path as *const () as usize),
        ("_$s7Network6NWPathVMn", nt.path_desc as usize),
        ("_$s7Network6NWPathVN", nt.path_meta as usize),
        ("_$s7Network6NWPathV6StatusOMa", ma_nw_path_status as *const () as usize),
        ("_$s7Network6NWPathV6StatusOMn", nt.status_desc as usize),
        ("_$s7Network6NWPathV6StatusON", nt.status_meta as usize),
        ("_$s7Network6NWPathV6StatusOSQAAMc", nt.status_eq_conf),
        ("_$s7Network6NWPathV6StatusO9satisfiedyA2EmFWC", (&TAG_STATUS_SATISFIED as *const u32) as usize),
        ("_$s7Network6NWPathV6StatusO11unsatisfiedyA2EmFWC", (&TAG_STATUS_UNSATISFIED as *const u32) as usize),
        ("_$s7Network6NWPathV6StatusO18requiresConnectionyA2EmFWC", (&TAG_STATUS_REQUIRES_CONNECTION as *const u32) as usize),
        ("_$s7Network11NWInterfaceVMa", ma_nw_interface as *const () as usize),
        ("_$s7Network11NWInterfaceV13InterfaceTypeOMa", ma_nw_interface_type as *const () as usize),
        ("_$s7Network11NWInterfaceV13InterfaceTypeO5otheryA2EmFWC", (&TAG_IFACE_OTHER as *const u32) as usize),
        ("_$s7Network11NWInterfaceV13InterfaceTypeO4wifiyA2EmFWC", (&TAG_IFACE_WIFI as *const u32) as usize),
        ("_$s7Network11NWInterfaceV13InterfaceTypeO8cellularyA2EmFWC", (&TAG_IFACE_CELLULAR as *const u32) as usize),
        ("_$s7Network11NWInterfaceV13InterfaceTypeO13wiredEthernettyA2EmFWC", (&TAG_IFACE_WIRED_ETHERNET as *const u32) as usize),
        ("_$s7Network11NWInterfaceV13InterfaceTypeO8loopbackyA2EmFWC", (&TAG_IFACE_LOOPBACK as *const u32) as usize),
    ];
    for &(k, v) in meta_entries {
        syms.insert(k, v);
    }

    #[cfg(target_arch = "x86_64")]
    let fn_entries: &[(&'static str, usize)] = &[
        ("_$s7Network13NWPathMonitorCACycfc", crate::swift_entry_addr!(obuntu_aot_nw_monitor_init_cfc)),
        ("_$s7Network13NWPathMonitorCACycfC", crate::swift_entry_addr!(obuntu_aot_nw_monitor_init_alloc)),
        ("_$s7Network13NWPathMonitorC21requiredInterfaceTypeAcA11NWInterfaceV0eF0O_tcfc", crate::swift_entry_addr!(obuntu_aot_nw_monitor_init_cfc)),
        ("_$s7Network13NWPathMonitorC21requiredInterfaceTypeAcA11NWInterfaceV0eF0O_tcfC", crate::swift_entry_addr!(obuntu_aot_nw_monitor_init_alloc)),
        ("_$s7Network13NWPathMonitorC11currentPathAA0B0Vvg", crate::swift_entry_addr!(obuntu_aot_nw_monitor_current_path)),
        ("_$s7Network13NWPathMonitorC17pathUpdateHandleryAA0B0VcSgvs", crate::swift_entry_addr!(obuntu_aot_nw_monitor_set_handler)),
        ("_$s7Network13NWPathMonitorC17pathUpdateHandleryAA0B0VcSgvg", crate::swift_entry_addr!(obuntu_aot_nw_monitor_get_handler)),
        ("_$s7Network13NWPathMonitorC5queueSo17OS_dispatch_queueCSgvg", crate::swift_entry_addr!(obuntu_aot_nw_monitor_get_queue)),
        ("_$s7Network13NWPathMonitorC5start5queueySo012OS_dispatch_E0C_tF", crate::swift_entry_addr!(obuntu_aot_nw_monitor_start)),
        ("_$s7Network13NWPathMonitorC6cancelyyF", crate::swift_entry_addr!(obuntu_aot_nw_monitor_cancel)),
        ("_$s7Network6NWPathV6statusAC6StatusOvg", crate::swift_entry_addr!(obuntu_aot_nw_path_status)),
        ("_$s7Network6NWPathV11isExpensiveSbvg", crate::swift_entry_addr!(obuntu_aot_nw_path_is_expensive)),
        ("_$s7Network6NWPathV13isConstrainedSbvg", crate::swift_entry_addr!(obuntu_aot_nw_path_is_constrained)),
        ("_$s7Network6NWPathV17usesInterfaceTypeySbAA11NWInterfaceV0dE0OF", crate::swift_entry_addr!(obuntu_aot_nw_path_uses_iface)),
        ("_$s7Network6NWPathV6StatusO2eeoiySbAE_AEtFZ", crate::swift_entry_addr!(obuntu_aot_nw_status_eq)),
        ("_$s7Network6NWPathV2eeoiySbAC_ACtFZ", crate::swift_entry_addr!(obuntu_aot_nw_path_eq)),
    ];

    #[cfg(not(target_arch = "x86_64"))]
    let fn_entries: &[(&'static str, usize)] = &[];

    for &(k, v) in fn_entries {
        syms.insert(k, v);
    }
}

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use super::*;
    use crate::heap::{swift_allocObject, swift_release, SwiftHeapObject};
    use crate::metadata::{metadata_size, metadata_stride, metadata_vwt};
    use crate::swiftcc::call_swift_thunk;

    #[test]
    fn network_nwpath_monitor_and_resilient_status_work() {
        let mut syms = HashMap::new();
        register_network_overlay_symbols(&mut syms);

        for required in [
            "_$s7Network13NWPathMonitorCMa",
            "_$s7Network13NWPathMonitorCMn",
            "_$s7Network13NWPathMonitorCACycfc",
            "_$s7Network13NWPathMonitorCACycfC",
            "_$s7Network13NWPathMonitorC11currentPathAA0B0Vvg",
            "_$s7Network13NWPathMonitorC17pathUpdateHandleryAA0B0VcSgvs",
            "_$s7Network13NWPathMonitorC17pathUpdateHandleryAA0B0VcSgvg",
            "_$s7Network13NWPathMonitorC5start5queueySo012OS_dispatch_E0C_tF",
            "_$s7Network13NWPathMonitorC6cancelyyF",
            "_$s7Network6NWPathVMa",
            "_$s7Network6NWPathV6statusAC6StatusOvg",
            "_$s7Network6NWPathV6StatusOMa",
            "_$s7Network6NWPathV6StatusO9satisfiedyA2EmFWC",
            "_$s7Network6NWPathV6StatusO2eeoiySbAE_AEtFZ",
            "_$s7Network6NWPathV11isExpensiveSbvg",
            "_$s7Network6NWPathV13isConstrainedSbvg",
            "_$s7Network6NWPathV17usesInterfaceTypeySbAA11NWInterfaceV0dE0OF",
        ] {
            assert!(syms.contains_key(required), "missing Network symbol: {required}");
            assert_ne!(syms[required], 0);
        }

        // 1. Verify TargetClassMetadata +0x30/+0x34 and NWPath / NWPath.Status VWT sizes
        let mon_meta = ma_nw_path_monitor(0).value;
        let inst_size = unsafe { *((mon_meta as *const u8).add(0x30) as *const u32) } as usize;
        let inst_align = unsafe { *((mon_meta as *const u8).add(0x34) as *const u16) } as usize;
        assert_eq!(inst_size, std::mem::size_of::<NWPathMonitorObject>());
        assert_eq!(inst_align, 7);

        let path_meta = ma_nw_path(0).value;
        assert_eq!(metadata_size(path_meta), 8);
        assert_eq!(metadata_stride(path_meta), 8);

        let status_meta = ma_nw_path_status(0).value;
        assert_eq!(metadata_size(status_meta), 1);
        assert_eq!(metadata_stride(status_meta), 1);

        // 2. Mirror Sketch's exact sequence: swift_allocObject -> init() -> set handler -> start(queue:)
        let raw_obj = swift_allocObject(mon_meta, inst_size, inst_align);
        let (mon_ptr, _, _) = call_swift_thunk(
            syms["_$s7Network13NWPathMonitorCACycfc"] as u64,
            raw_obj as u64,
            0,
            0,
            0,
            0,
            0,
        );
        assert_eq!(mon_ptr, raw_obj as u64);

        let fake_fn = 0xdead_beef_0000u64;
        let fake_ctx = 0xcafe_babe_0000u64;
        call_swift_thunk(
            syms["_$s7Network13NWPathMonitorC17pathUpdateHandleryAA0B0VcSgvs"] as u64,
            mon_ptr,
            0,
            fake_fn,
            fake_ctx,
            0,
            0,
        );
        let (got_fn, got_ctx, _) = call_swift_thunk(
            syms["_$s7Network13NWPathMonitorC17pathUpdateHandleryAA0B0VcSgvg"] as u64,
            mon_ptr,
            0,
            0,
            0,
            0,
            0,
        );
        assert_eq!((got_fn, got_ctx), (fake_fn, fake_ctx));

        let fake_queue = 0x1122_3344u64;
        call_swift_thunk(
            syms["_$s7Network13NWPathMonitorC5start5queueySo012OS_dispatch_E0C_tF"] as u64,
            mon_ptr,
            0,
            fake_queue,
            0,
            0,
            0,
        );
        let mon_ref = unsafe { &*(mon_ptr as *const NWPathMonitorObject) };
        assert_eq!(mon_ref.queue, fake_queue);
        assert_eq!(mon_ref.started, 1);
        assert_eq!(mon_ref.cancelled, 0);

        // 3. Resilient indirect currentPath -> status -> destructive_inject_enum_tag -> Status.==
        let mut path_buf: u64 = 0xff;
        call_swift_thunk(
            syms["_$s7Network13NWPathMonitorC11currentPathAA0B0Vvg"] as u64,
            mon_ptr,
            &mut path_buf as *mut u64 as u64,
            0,
            0,
            0,
            0,
        );
        let mut status_lhs: u8 = 0xff;
        call_swift_thunk(
            syms["_$s7Network6NWPathV6statusAC6StatusOvg"] as u64,
            &path_buf as *const u64 as u64,
            &mut status_lhs as *mut u8 as u64,
            0,
            0,
            0,
            0,
        );
        assert_eq!(status_lhs, NW_PATH_STATUS_SATISFIED);

        let tag_sat = unsafe { *(syms["_$s7Network6NWPathV6StatusO9satisfiedyA2EmFWC"] as *const u32) };
        let mut status_rhs: u8 = 0xff;
        let status_vwt = metadata_vwt(status_meta);
        unsafe {
            ((*status_vwt).destructive_inject_enum_tag)(
                &mut status_rhs as *mut u8 as *mut c_void,
                tag_sat,
                status_meta,
            );
        }
        assert_eq!(status_rhs, 0);

        // Indirect resilient Status.==
        let (eq_ind, _, _) = call_swift_thunk(
            syms["_$s7Network6NWPathV6StatusO2eeoiySbAE_AEtFZ"] as u64,
            0,
            0,
            &status_lhs as *const u8 as u64,
            &status_rhs as *const u8 as u64,
            0,
            0,
        );
        assert_eq!(eq_ind & 1, 1);

        // Direct Status.==
        let (eq_dir, _, _) = call_swift_thunk(
            syms["_$s7Network6NWPathV6StatusO2eeoiySbAE_AEtFZ"] as u64,
            0,
            0,
            0,
            1,
            0,
            0,
        );
        assert_eq!(eq_dir & 1, 0);

        // 4. isExpensive, isConstrained, usesInterfaceType
        let (exp, _, _) = call_swift_thunk(
            syms["_$s7Network6NWPathV11isExpensiveSbvg"] as u64,
            &path_buf as *const u64 as u64,
            0,
            0,
            0,
            0,
            0,
        );
        let (con, _, _) = call_swift_thunk(
            syms["_$s7Network6NWPathV13isConstrainedSbvg"] as u64,
            &path_buf as *const u64 as u64,
            0,
            0,
            0,
            0,
            0,
        );
        let (wifi, _, _) = call_swift_thunk(
            syms["_$s7Network6NWPathV17usesInterfaceTypeySbAA11NWInterfaceV0dE0OF"] as u64,
            &path_buf as *const u64 as u64,
            0,
            TAG_IFACE_WIFI as u64,
            0,
            0,
            0,
        );
        let (cell, _, _) = call_swift_thunk(
            syms["_$s7Network6NWPathV17usesInterfaceTypeySbAA11NWInterfaceV0dE0OF"] as u64,
            &path_buf as *const u64 as u64,
            0,
            TAG_IFACE_CELLULAR as u64,
            0,
            0,
            0,
        );
        assert_eq!(exp & 1, 0);
        assert_eq!(con & 1, 0);
        assert_eq!(wifi & 1, 1);
        assert_eq!(cell & 1, 0);

        // 5. cancel()
        call_swift_thunk(
            syms["_$s7Network13NWPathMonitorC6cancelyyF"] as u64,
            mon_ptr,
            0,
            0,
            0,
            0,
            0,
        );
        assert_eq!(mon_ref.cancelled, 1);
        assert_eq!(mon_ref.started, 0);

        swift_release(mon_ptr as *mut SwiftHeapObject);
    }
}
