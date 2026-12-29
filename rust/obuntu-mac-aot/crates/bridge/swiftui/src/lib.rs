//! Linux-native SwiftUI.
//!
//! App view values are evaluated into a resolved tree ([`model::Node`]): SwiftUI's own
//! views and modifiers are read from their values, and app views by calling their `body`
//! witnesses. The tree is laid out with SwiftUI's proposal/response layout and drawn by the
//! CoreGraphics bridge into the hosting `NSView`, so it reaches the screen through the
//! same Wayland surfaces, fonts and theme as every other window; interactive controls are
//! the AppKit bridge's native controls.

/// Defines `swiftcc` entry points (`symbol => asm label: body`) and a
/// `register_swift_fns` function inserting them into a symbol table.
#[macro_export]
macro_rules! swift_fns {
    ($( $sym:literal => $entry:ident : $body:path ),* $(,)?) => {
        $( obuntu_abi_swift::swift_entry!($entry, $body); )*
        pub fn register_swift_fns(syms: &mut std::collections::HashMap<&'static str, usize>) {
            $(
                let prev = syms.insert($sym, obuntu_abi_swift::swift_entry_addr!($entry));
                debug_assert!(prev.is_none(), "duplicate SwiftUI symbol registered: {}", $sym);
            )*
        }
    };
}

pub mod alignment;
pub mod app;
pub mod boxes;
pub mod cg_overlay;
pub mod conformances;
pub mod control_styles;
pub mod core_types;
pub mod env_values;
pub mod environment;
pub mod eval;
pub mod format;
pub mod frozen_inits;
pub mod host;
pub mod layout;
pub mod lifetimes;
pub mod misc;
pub mod model;
pub mod observed;
pub mod modifiers;
pub mod present;
pub mod protocols;
pub mod reflect;
pub mod render;
pub mod representable;
pub mod state;
pub mod styles;
pub mod swift;
pub mod types;
pub mod values;
pub mod views;

use std::collections::HashMap;
use std::sync::Once;

fn init() {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        protocols::protocols();
        core_types::define_all();
        state::define_types();
        observed::define_types();
        env_values::define_types();
        misc::define_types();
        app::define_types();
        representable::define_types();
        modifiers::define_types();
        control_styles::define_types();
        conformances::register();
    });
}

#[cfg(test)]
pub(crate) fn init_for_tests() {
    obuntu_abi_swift::register_symbols(&mut HashMap::new());
    init();
}

/// Whether `OBUNTU_MAC_TRACE_SWIFTUI` is set.
pub fn trace() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("OBUNTU_MAC_TRACE_SWIFTUI").is_some())
}

/// Resolve dynamically synthesized SwiftUI symbols (such as macOS 14/15/26 `View` modifier
/// opaque return type descriptors `...QOMQ`) on demand during Mach-O linking.
pub fn resolve_dynamic_symbol(sym: &str) -> Option<usize> {
    modifiers::resolve_dynamic_qomq(sym)
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    init();
    obuntu_bridge_appkit::appearance::on_change(host::invalidate_all);
    obuntu_bridge_appkit::input::on_flags_changed(host::keys_changed);
    protocols::protocols().register_symbols(syms);
    types::register_symbols(syms);
    values::register(syms);
    state::register_swift_fns(syms);
    observed::register_swift_fns(syms);
    env_values::register(syms);
    frozen_inits::register_swift_fns(syms);
    misc::register(syms);
    app::register(syms);
    representable::register_swift_fns(syms);
    views::register(syms);
    modifiers::register(syms);
    control_styles::register(syms);
    host::register(syms);
    cg_overlay::register(syms);
    alignment::register_swift_fns(syms);
    obuntu_abi_swift::set_algebra::register_option_set(syms, "7SwiftUI21PinnedScrollableViewsV");
    obuntu_abi_swift::set_algebra::register_option_set(syms, "7SwiftUI19AccessibilityTraitsV");
    obuntu_abi_swift::set_algebra::register_option_set(syms, "7SwiftUI8KeyPressV6PhasesV");
}

/// Resolves SwiftUI symbols made on demand: conformance descriptors and witness tables.
pub fn resolve_symbol(sym: &str) -> Option<usize> {
    if !sym.starts_with("_$s") || (!sym.contains("7SwiftUI") && !sym.contains("16CoreTransferable")) {
        return None;
    }
    init();
    conformances::conformance_symbol(sym)
}

#[cfg(test)]
mod registration_tests {
    use super::*;

    #[test]
    fn no_duplicate_swiftui_symbols() {
        init_for_tests();
        let mut syms = HashMap::new();
        register_symbols(&mut syms);
        assert!(syms.contains_key("_$s7SwiftUI4ViewPAAE5sheet4item9onDismiss7contentQrAA7BindingVyqd__SgG_yycSgqd_0_qd__cts12IdentifiableRd__AaBRd_0_r0_lF"));
    }

    /// `sheet(item:onDismiss:content:)` takes `&Binding<Item?>` (1 word), `onDismiss` (2),
    /// `content` (2), so `Self.Type` is `arg(5)` and `Content.Type` is `arg(7)`.
    /// Reading `arg(7)` instead of `arg(5)` reads past a 0-byte `_ViewModifier_Content`.
    #[test]
    fn sheet_item_reads_self_meta_from_arg5() {
        init_for_tests();
        let mut syms = HashMap::new();
        modifiers::register(&mut syms);
        let sheet_fn = syms["_$s7SwiftUI4ViewPAAE5sheet4item9onDismiss7contentQrAA7BindingVyqd__SgG_yycSgqd_0_qd__cts12IdentifiableRd__AaBRd_0_r0_lF"];
        let empty = types::meta(core_types::EMPTY_VIEW);
        let text = types::meta(core_types::TEXT);
        // Result of `EmptyView.sheet(item:...)` is `ModifiedContent<EmptyView, _OBModifier>` (8 bytes).
        let mut out = [0x55u64; 4];
        // An unmapped non-null `self_` sentinel: copying `EmptyView` (0 bytes) must not dereference
        // it, whereas misreading `arg(7)` (`Text`, 32 bytes) would segfault immediately.
        let body = obuntu_abi_swift::swiftcc::swift_entry_body(sheet_fn).expect("swift_entry body");
        let mut frame = obuntu_abi_swift::swiftcc::SwiftFrame {
            gpr: [0, 0, 0, 0, 0, empty as u64],
            gpr_ext: [empty as u64, text as u64],
            indirect: out.as_mut_ptr() as u64,
            self_: 0x1000,
            arch: 1,
            ..Default::default()
        };
        body(&mut frame);
        assert_ne!(out[0], 0);
        assert_ne!(out[0], 0x55);
        assert_eq!(out[1], 0x55, "sheet(item:) must not write past ModifiedContent<EmptyView, _OBModifier>");
        let result_ty = types::generic(core_types::MODIFIED, &[empty, types::meta(core_types::OB_MODIFIER)]);
        obuntu_abi_swift::metadata::value_destroy(result_ty as *const std::ffi::c_void, out.as_mut_ptr().cast());
    }

    /// `clipped(antialiased:)` and `allowsHitTesting(_:)` must keep their real frozen layouts
    /// (2 bytes / 1 byte) rather than being overwritten by 8-byte `inert*` modifiers.
    #[test]
    fn clipped_and_hit_testing_keep_frozen_layouts() {
        init_for_tests();
        let mut syms = HashMap::new();
        register_symbols(&mut syms);
        let empty = types::meta(core_types::EMPTY_VIEW);

        let clipped_fn = syms["_$s7SwiftUI4ViewPAAE7clipped11antialiasedQrSb_tF"];
        let mut buf = [0xaau8; 16];
        let body = obuntu_abi_swift::swiftcc::swift_entry_body(clipped_fn).expect("clipped body");
        let mut frame = obuntu_abi_swift::swiftcc::SwiftFrame {
            gpr: [1, empty as u64, 0, 0, 0, 0],
            indirect: buf.as_mut_ptr() as u64,
            self_: 0x1000,
            ..Default::default()
        };
        body(&mut frame);
        assert_eq!(&buf[..2], &[0, 1]);
        assert_eq!(&buf[2..], &[0xaa; 14], "clipped(antialiased:) overflowed _ClipEffect<Rectangle>");

        let hit_fn = syms["_$s7SwiftUI4ViewPAAE16allowsHitTestingyQrSbF"];
        let mut buf = [0xbbu8; 16];
        let body = obuntu_abi_swift::swiftcc::swift_entry_body(hit_fn).expect("allowsHitTesting body");
        let mut frame = obuntu_abi_swift::swiftcc::SwiftFrame {
            gpr: [1, empty as u64, 0, 0, 0, 0],
            indirect: buf.as_mut_ptr() as u64,
            self_: 0x1000,
            ..Default::default()
        };
        body(&mut frame);
        assert_eq!(buf[0], 1);
        assert_eq!(&buf[1..], &[0xbb; 15], "allowsHitTesting(_:) overflowed _AllowsHitTestingModifier");
    }

    /// Swift omits generic `V.Type` when `V` is carried by a `KeyPath`/`WritableKeyPath`
    /// argument: `View.environment(_:_:)`, `View.transformEnvironment(_:_:)`, and
    /// `Environment.init(_:)` must recover `V` from the key path object rather than
    /// treating the `Self: View` witness table or an unset register as metadata.
    #[test]
    fn environment_keypath_omits_value_type_argument() {
        init_for_tests();
        let mut syms = HashMap::new();
        register_symbols(&mut syms);

        // Build a minimal valid host KeyPath<Int, Bool> pattern (1 stored struct component at offset 0).
        let root_name = Box::leak(b"Si\0".to_vec().into_boxed_slice());
        let val_name = Box::leak(b"Sb\0".to_vec().into_boxed_slice());
        let pat = Box::leak(vec![0u32; 7].into_boxed_slice());
        let pat_addr = pat.as_mut_ptr() as usize;
        let set_rel = |off: usize, target: usize| {
            let slot = pat_addr + off;
            let rel = target.wrapping_sub(slot) as i32;
            unsafe { std::ptr::write_unaligned(slot as *mut i32, rel) };
        };
        set_rel(8, (root_name.as_ptr() as usize) | 1);
        set_rel(12, (val_name.as_ptr() as usize) | 1);
        pat[5] = 4; // 1 component word
        pat[6] = (1u32 << 24) | 0x0080_0000; // TAG_STRUCT | STORED_MUTABLE | offset 0
        let kp = obuntu_abi_swift::metadata::swift_getKeyPath(
            pat.as_ptr() as *const std::ffi::c_void,
            std::ptr::null(),
        ) as usize;
        assert_eq!(obuntu_abi_swift::keypath::leaf_type(kp), Some(types::bool_t()));

        let empty = types::meta(core_types::EMPTY_VIEW);
        let bogus_witness_table = 0xdead_beef_cafe_0001u64;

        // 1. View.environment(_:_:) with V = Bool (1 byte): must copy exactly 1 byte, not crash on arg(3).
        let env_fn = syms["_$s7SwiftUI4ViewPAAE11environmentyQrs15WritableKeyPathCyAA17EnvironmentValuesVqd__G_qd__tlF"];
        let body = obuntu_abi_swift::swiftcc::swift_entry_body(env_fn).expect("environment body");
        let val: u8 = 1;
        let mut buf = [0xaau8; 24];
        let mut frame = obuntu_abi_swift::swiftcc::SwiftFrame {
            gpr: [kp as u64, (&val as *const u8) as u64, empty as u64, bogus_witness_table, 0, 0],
            indirect: buf.as_mut_ptr() as u64,
            self_: 0x1000,
            ..Default::default()
        };
        body(&mut frame);
        let stored_kp = u64::from_ne_bytes(buf[0..8].try_into().unwrap()) as usize;
        assert_eq!(stored_kp, kp);
        assert_eq!(buf[8], 1);
        assert_eq!(&buf[9..], &[0xaa; 15], "environment(_:_:) overwrote bytes past 1-byte Bool");

        // 2. View.transformEnvironment(_:_:): arg(4) is Self: View witness table, not V.Type.
        let tr_fn = syms["_$s7SwiftUI4ViewPAAE20transformEnvironment_0D0Qrs15WritableKeyPathCyAA0E6ValuesVqd__G_yqd__zctlF"];
        let body = obuntu_abi_swift::swiftcc::swift_entry_body(tr_fn).expect("transformEnvironment body");
        let mut buf = [0xbbu8; 32];
        let mut frame = obuntu_abi_swift::swiftcc::SwiftFrame {
            gpr: [kp as u64, 0x1234, 0, empty as u64, bogus_witness_table, 0],
            indirect: buf.as_mut_ptr() as u64,
            self_: 0x1000,
            ..Default::default()
        };
        body(&mut frame);
        assert_eq!(u64::from_ne_bytes(buf[0..8].try_into().unwrap()) as usize, kp);
        assert_eq!(u64::from_ne_bytes(buf[8..16].try_into().unwrap()), 0x1234);
        assert_eq!(u64::from_ne_bytes(buf[16..24].try_into().unwrap()), 0);
        assert_eq!(&buf[24..], &[0xbb; 8]);

        // 3. Environment.init(_ keyPath:): arg(1) is unset garbage, not Value.Type.
        let init_fn = syms["_$s7SwiftUI11EnvironmentVyACyxGs7KeyPathCyAA0C6ValuesVxGcfC"];
        let body = obuntu_abi_swift::swiftcc::swift_entry_body(init_fn).expect("Environment.init body");
        let mut buf = [0xccu8; 24];
        let mut frame = obuntu_abi_swift::swiftcc::SwiftFrame {
            gpr: [kp as u64, bogus_witness_table, 0, 0, 0, 0],
            indirect: buf.as_mut_ptr() as u64,
            self_: 0,
            ..Default::default()
        };
        body(&mut frame);
        assert_eq!(u64::from_ne_bytes(buf[0..8].try_into().unwrap()) as usize, kp);
        assert_eq!(buf[8], 0, "Environment<Bool> tag byte should be 0 (.keyPath)");
        assert_eq!(&buf[9..], &[0xcc; 15], "Environment.init(_:) wrote outside Environment<Bool>");
    }

    /// Resilient `Bindable[dynamicMember:]` passes `&Bindable<Value>` in `f.self_` and
    /// `Value.Type` in `f.arg(1)` (unlike `@frozen ObservedObject.Wrapper`, which passes
    /// the object in `f.arg(1)`). Reading `f.arg(1)` as the object corrupted metadata and
    /// read past the end of `Value.Type` on property access.
    #[test]
    fn bindable_dynamic_member_reads_object_from_self() {
        init_for_tests();
        let mut syms = HashMap::new();
        register_symbols(&mut syms);

        // Allocate a real Swift heap object (`isa`, `refcounts`, `flag: Bool` at +16).
        let obj = obuntu_abi_swift::heap::swift_allocObject(std::ptr::null(), 24, 7) as usize;
        unsafe { *((obj + 16) as *mut u8) = 1 };

        // Build a ReferenceWritableKeyPath (class stored mutable field at offset +16, value Bool).
        let root_name = Box::leak(b"Si\0".to_vec().into_boxed_slice());
        let val_name = Box::leak(b"Sb\0".to_vec().into_boxed_slice());
        let pat = Box::leak(vec![0u32; 7].into_boxed_slice());
        let pat_addr = pat.as_mut_ptr() as usize;
        let set_rel = |off: usize, target: usize| {
            let slot = pat_addr + off;
            let rel = target.wrapping_sub(slot) as i32;
            unsafe { std::ptr::write_unaligned(slot as *mut i32, rel) };
        };
        set_rel(8, (root_name.as_ptr() as usize) | 1);
        set_rel(12, (val_name.as_ptr() as usize) | 1);
        pat[5] = 4;
        // TAG_CLASS (3) | STORED_MUTABLE (0x0080_0000) | offset 16
        pat[6] = (3u32 << 24) | 0x0080_0000 | 16;
        let kp = obuntu_abi_swift::metadata::swift_getKeyPath(
            pat.as_ptr() as *const std::ffi::c_void,
            std::ptr::null(),
        ) as usize;

        let bindable_slot = [obj as u64];
        let bogus_value_type = 0xdead_beef_cafe_0004u64;
        let member_fn = syms["_$s7SwiftUI8BindableVAARlzClE13dynamicMemberAA7BindingVyqd__Gs24ReferenceWritableKeyPathCyxqd__G_tcluig"];
        let body = obuntu_abi_swift::swiftcc::swift_entry_body(member_fn).expect("Bindable dynamicMember body");
        let mut binding_buf = [0u8; 32];
        let mut frame = obuntu_abi_swift::swiftcc::SwiftFrame {
            gpr: [kp as u64, bogus_value_type, 0, 0, 0, 0],
            indirect: binding_buf.as_mut_ptr() as u64,
            self_: bindable_slot.as_ptr() as u64,
            ..Default::default()
        };
        body(&mut frame);

        let mut read_out = 0u8;
        state::binding_read(binding_buf.as_ptr() as usize, types::bool_t(), (&mut read_out as *mut u8) as usize);
        assert_eq!(read_out, 1, "Bindable[dynamicMember:] must read through *f.self_, not f.arg(1)");
    }
}
