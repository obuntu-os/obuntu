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
            $( syms.insert($sym, obuntu_abi_swift::swift_entry_addr!($entry)); )*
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
pub mod misc;
pub mod model;
pub mod observed;
pub mod modifiers;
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
    if !sym.starts_with("_$s") || !sym.contains("7SwiftUI") {
        return None;
    }
    init();
    conformances::conformance_symbol(sym)
}
