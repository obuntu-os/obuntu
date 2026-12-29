//! Linux-native AppKit (`NSApplication`, `NSWindow`, `NSView`, controls, menus, colors, fonts)
//! backed by `obuntu-bridge-wayland` and `obuntu-bridge-cg`.

pub mod app;
pub mod appearance;
pub mod appkit_ext;
mod appkit_more;
pub mod color;
pub mod constants;
pub mod cursor;
mod autolayout;
mod cells;
mod choices;
mod controls;
mod field_editor;
mod file_panel;
pub mod focus;
mod pace;
mod panes;
mod pasteboard;
mod rich;
mod scrolling;
/// Held by tests in which windows become key: the app has only one such window.
#[cfg(test)]
pub(crate) static KEY_WINDOW: std::sync::Mutex<()> = std::sync::Mutex::new(());
mod sheets;
mod solver;
mod spell_checker;
pub mod drawing;
pub mod effects;
pub mod events;
pub mod extra_classes;
pub mod extra_controls;
pub mod font;
pub mod image;
pub mod indicators;
pub mod input;
pub mod keyboard_layout;
mod carbon_pasteboard;
mod color_spaces;
mod combo_button;
mod frames;
mod gestures;
pub mod opengl;
mod text_input;
pub mod menus;
mod nib;
mod nib_load;
mod bindings;
mod more_calls;
mod small_calls;
mod temporary;
pub mod documents;
mod cell_objects;
mod carbon_more;
mod chooser_panels;
mod colors_fonts;
mod processes;
pub mod running_apps;
pub mod state;
pub mod storyboard;
mod table;
mod text_system;
mod text_view;
pub mod symbols;
mod animation;
mod collection;
mod dragging;
mod panels;
mod collection_layout;
pub mod toolbar;
pub mod views;
pub mod window;
mod window_order;
mod workspace;

use obuntu_abi_objc::runtime::{objc_getClass, object_getClass, ObjcClass};
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CString};
use std::sync::OnceLock;

pub use app::{ns_application_main, shared_application, NS_APP};
pub use views::{make_box, make_button, make_color, make_font, make_text_field, set_view_frame, view_add_subview};
pub use window::{
    attach_and_present_wayland, composite_window, create_window, pump_all_windows,
    save_window_screenshot, window_metal_device, window_rgba_snapshot,
};

pub struct AppKitClasses {
    pub ns_application: *const ObjcClass,
    pub ns_window: *const ObjcClass,
    pub ns_responder: *const ObjcClass,
    pub ns_view: *const ObjcClass,
    pub ns_control: *const ObjcClass,
    pub ns_text_field: *const ObjcClass,
    pub ns_button: *const ObjcClass,
    pub ns_box: *const ObjcClass,
    pub ns_scroll_view: *const ObjcClass,
    pub ns_menu: *const ObjcClass,
    pub ns_menu_item: *const ObjcClass,
    pub ns_color: *const ObjcClass,
    pub ns_font: *const ObjcClass,
    pub ns_image: *const ObjcClass,
}

unsafe impl Send for AppKitClasses {}
unsafe impl Sync for AppKitClasses {}

static APPKIT_CLASSES: OnceLock<AppKitClasses> = OnceLock::new();

/// Initialize and register all AppKit Objective-C classes once per process.
pub fn init_appkit_classes() -> &'static AppKitClasses {
    APPKIT_CLASSES.get_or_init(|| {
        obuntu_abi_foundation::init_foundation_classes();
        let vc = views::register_view_classes();
        let ns_window = window::register_window_class(vc.responder);
        let ns_application = app::register_application_class(vc.responder);
        let _ = extra_classes::register_extra_classes(vc.responder, ns_window, vc.view);
        let _ = extra_controls::register_extra_control_classes(
            vc.view,
            vc.control,
            vc.button,
            vc.text_field,
        );
        nib::register_nib_classes();
        storyboard::register_storyboard_classes();
        events::register(objc_getClass(c"NSEvent".as_ptr()) as *mut ObjcClass);
        appkit_ext::register();
        input::register();
        drawing::register();
        pasteboard::register();
        rich::register();
        controls::register();
        indicators::register();
        choices::register();
        menus::register();
        scrolling::register();
        text_system::register();
        text_view::register();
        temporary::register();
        field_editor::register();
        bindings::register();
        more_calls::register();
        cell_objects::register();
        color_spaces::register();
        opengl::register();
        combo_button::register();
        colors_fonts::register();
        table::register();
        panes::register();
        effects::register();
        symbols::register();
        obuntu_bridge_cg::init_quartzcore_classes();
        animation::register();
        collection::register();
        dragging::register();
        toolbar::register();
        panels::register();
        autolayout::register();
        sheets::register();
        chooser_panels::register();
        file_panel::register();
        spell_checker::register();
        appkit_more::register_classes();
        gestures::register();
        small_calls::register();
        documents::register();
        appearance::register_owners();
        constants::init_string_constants();
        obuntu_bridge_gpu::register_present_callback(frames::metal);
        obuntu_bridge_cg::event_taps::set_poster(events::post_quartz);
        AppKitClasses {
            ns_application,
            ns_window,
            ns_responder: vc.responder,
            ns_view: vc.view,
            ns_control: vc.control,
            ns_text_field: vc.text_field,
            ns_button: vc.button,
            ns_box: vc.ns_box,
            ns_scroll_view: vc.scroll_view,
            ns_menu: vc.menu,
            ns_menu_item: vc.menu_item,
            ns_color: vc.color,
            ns_font: vc.font,
            ns_image: vc.image,
        }
    })
}

/// `NSBeep()`: the system alert sound.
pub extern "C" fn ns_beep() {
    extra_classes::beep();
}

const APPKIT_CLASS_SYMBOLS: &[(&str, &str, &str)] = &[
    ("NSApplication", "_OBJC_CLASS_$_NSApplication", "_OBJC_METACLASS_$_NSApplication"),
    ("NSWindow", "_OBJC_CLASS_$_NSWindow", "_OBJC_METACLASS_$_NSWindow"),
    ("NSResponder", "_OBJC_CLASS_$_NSResponder", "_OBJC_METACLASS_$_NSResponder"),
    ("NSView", "_OBJC_CLASS_$_NSView", "_OBJC_METACLASS_$_NSView"),
    ("NSControl", "_OBJC_CLASS_$_NSControl", "_OBJC_METACLASS_$_NSControl"),
    ("NSTextField", "_OBJC_CLASS_$_NSTextField", "_OBJC_METACLASS_$_NSTextField"),
    ("NSButton", "_OBJC_CLASS_$_NSButton", "_OBJC_METACLASS_$_NSButton"),
    ("NSBox", "_OBJC_CLASS_$_NSBox", "_OBJC_METACLASS_$_NSBox"),
    ("NSScrollView", "_OBJC_CLASS_$_NSScrollView", "_OBJC_METACLASS_$_NSScrollView"),
    ("NSMenu", "_OBJC_CLASS_$_NSMenu", "_OBJC_METACLASS_$_NSMenu"),
    ("NSMenuItem", "_OBJC_CLASS_$_NSMenuItem", "_OBJC_METACLASS_$_NSMenuItem"),
    ("NSColor", "_OBJC_CLASS_$_NSColor", "_OBJC_METACLASS_$_NSColor"),
    ("NSFont", "_OBJC_CLASS_$_NSFont", "_OBJC_METACLASS_$_NSFont"),
    ("NSFontDescriptor", "_OBJC_CLASS_$_NSFontDescriptor", "_OBJC_METACLASS_$_NSFontDescriptor"),
    ("NSFontManager", "_OBJC_CLASS_$_NSFontManager", "_OBJC_METACLASS_$_NSFontManager"),
    ("NSImage", "_OBJC_CLASS_$_NSImage", "_OBJC_METACLASS_$_NSImage"),
    ("NSImageRep", "_OBJC_CLASS_$_NSImageRep", "_OBJC_METACLASS_$_NSImageRep"),
    ("NSBitmapImageRep", "_OBJC_CLASS_$_NSBitmapImageRep", "_OBJC_METACLASS_$_NSBitmapImageRep"),
    ("NSSpellChecker", "_OBJC_CLASS_$_NSSpellChecker", "_OBJC_METACLASS_$_NSSpellChecker"),
    ("NSViewController", "_OBJC_CLASS_$_NSViewController", "_OBJC_METACLASS_$_NSViewController"),
    ("NSWindowController", "_OBJC_CLASS_$_NSWindowController", "_OBJC_METACLASS_$_NSWindowController"),
    ("NSScreen", "_OBJC_CLASS_$_NSScreen", "_OBJC_METACLASS_$_NSScreen"),
    ("NSEvent", "_OBJC_CLASS_$_NSEvent", "_OBJC_METACLASS_$_NSEvent"),
    ("NSPasteboard", "_OBJC_CLASS_$_NSPasteboard", "_OBJC_METACLASS_$_NSPasteboard"),
    ("NSWorkspace", "_OBJC_CLASS_$_NSWorkspace", "_OBJC_METACLASS_$_NSWorkspace"),
    ("NSAppearance", "_OBJC_CLASS_$_NSAppearance", "_OBJC_METACLASS_$_NSAppearance"),
    ("NSPanel", "_OBJC_CLASS_$_NSPanel", "_OBJC_METACLASS_$_NSPanel"),
    ("NSAlert", "_OBJC_CLASS_$_NSAlert", "_OBJC_METACLASS_$_NSAlert"),
    ("NSOpenPanel", "_OBJC_CLASS_$_NSOpenPanel", "_OBJC_METACLASS_$_NSOpenPanel"),
    ("NSDocument", "_OBJC_CLASS_$_NSDocument", "_OBJC_METACLASS_$_NSDocument"),
    ("NSDocumentController", "_OBJC_CLASS_$_NSDocumentController", "_OBJC_METACLASS_$_NSDocumentController"),
    ("NSSavePanel", "_OBJC_CLASS_$_NSSavePanel", "_OBJC_METACLASS_$_NSSavePanel"),
    ("NSOpenGLContext", "_OBJC_CLASS_$_NSOpenGLContext", "_OBJC_METACLASS_$_NSOpenGLContext"),
    ("NSOpenGLPixelFormat", "_OBJC_CLASS_$_NSOpenGLPixelFormat", "_OBJC_METACLASS_$_NSOpenGLPixelFormat"),
    ("NSOpenGLView", "_OBJC_CLASS_$_NSOpenGLView", "_OBJC_METACLASS_$_NSOpenGLView"),
    ("NSTrackingArea", "_OBJC_CLASS_$_NSTrackingArea", "_OBJC_METACLASS_$_NSTrackingArea"),
    ("NSCursor", "_OBJC_CLASS_$_NSCursor", "_OBJC_METACLASS_$_NSCursor"),
    ("NSGradient", "_OBJC_CLASS_$_NSGradient", "_OBJC_METACLASS_$_NSGradient"),
    ("NSShadow", "_OBJC_CLASS_$_NSShadow", "_OBJC_METACLASS_$_NSShadow"),
    ("NSBezierPath", "_OBJC_CLASS_$_NSBezierPath", "_OBJC_METACLASS_$_NSBezierPath"),
    ("NSAffineTransform", "_OBJC_CLASS_$_NSAffineTransform", "_OBJC_METACLASS_$_NSAffineTransform"),
    ("NSGraphicsContext", "_OBJC_CLASS_$_NSGraphicsContext", "_OBJC_METACLASS_$_NSGraphicsContext"),
    ("NSAttributedString", "_OBJC_CLASS_$_NSAttributedString", "_OBJC_METACLASS_$_NSAttributedString"),
    ("NSMutableAttributedString", "_OBJC_CLASS_$_NSMutableAttributedString", "_OBJC_METACLASS_$_NSMutableAttributedString"),
    ("NSTableView", "_OBJC_CLASS_$_NSTableView", "_OBJC_METACLASS_$_NSTableView"),
    ("NSOutlineView", "_OBJC_CLASS_$_NSOutlineView", "_OBJC_METACLASS_$_NSOutlineView"),
    ("NSCollectionView", "_OBJC_CLASS_$_NSCollectionView", "_OBJC_METACLASS_$_NSCollectionView"),
    ("NSVisualEffectView", "_OBJC_CLASS_$_NSVisualEffectView", "_OBJC_METACLASS_$_NSVisualEffectView"),
    ("NSSplitView", "_OBJC_CLASS_$_NSSplitView", "_OBJC_METACLASS_$_NSSplitView"),
    ("NSTabView", "_OBJC_CLASS_$_NSTabView", "_OBJC_METACLASS_$_NSTabView"),
    ("NSProgressIndicator", "_OBJC_CLASS_$_NSProgressIndicator", "_OBJC_METACLASS_$_NSProgressIndicator"),
    ("NSSlider", "_OBJC_CLASS_$_NSSlider", "_OBJC_METACLASS_$_NSSlider"),
    ("NSPopUpButton", "_OBJC_CLASS_$_NSPopUpButton", "_OBJC_METACLASS_$_NSPopUpButton"),
    ("NSComboBox", "_OBJC_CLASS_$_NSComboBox", "_OBJC_METACLASS_$_NSComboBox"),
    ("NSSegmentedControl", "_OBJC_CLASS_$_NSSegmentedControl", "_OBJC_METACLASS_$_NSSegmentedControl"),
    ("NSTextView", "_OBJC_CLASS_$_NSTextView", "_OBJC_METACLASS_$_NSTextView"),
    ("NSPopover", "_OBJC_CLASS_$_NSPopover", "_OBJC_METACLASS_$_NSPopover"),
    ("NSStatusBar", "_OBJC_CLASS_$_NSStatusBar", "_OBJC_METACLASS_$_NSStatusBar"),
    ("NSStatusItem", "_OBJC_CLASS_$_NSStatusItem", "_OBJC_METACLASS_$_NSStatusItem"),
    ("NSImageView", "_OBJC_CLASS_$_NSImageView", "_OBJC_METACLASS_$_NSImageView"),
    ("NSClipView", "_OBJC_CLASS_$_NSClipView", "_OBJC_METACLASS_$_NSClipView"),
    ("NSScroller", "_OBJC_CLASS_$_NSScroller", "_OBJC_METACLASS_$_NSScroller"),
    ("NSTextTab", "_OBJC_CLASS_$_NSTextTab", "_OBJC_METACLASS_$_NSTextTab"),
    ("NSTextAttachment", "_OBJC_CLASS_$_NSTextAttachment", "_OBJC_METACLASS_$_NSTextAttachment"),
    ("NSText", "_OBJC_CLASS_$_NSText", "_OBJC_METACLASS_$_NSText"),
    ("NSTextStorage", "_OBJC_CLASS_$_NSTextStorage", "_OBJC_METACLASS_$_NSTextStorage"),
    ("NSLayoutManager", "_OBJC_CLASS_$_NSLayoutManager", "_OBJC_METACLASS_$_NSLayoutManager"),
    ("NSTextContainer", "_OBJC_CLASS_$_NSTextContainer", "_OBJC_METACLASS_$_NSTextContainer"),
    ("NSPasteboardItem", "_OBJC_CLASS_$_NSPasteboardItem", "_OBJC_METACLASS_$_NSPasteboardItem"),
    ("NSTableColumn", "_OBJC_CLASS_$_NSTableColumn", "_OBJC_METACLASS_$_NSTableColumn"),
    ("NSTableHeaderCell", "_OBJC_CLASS_$_NSTableHeaderCell", "_OBJC_METACLASS_$_NSTableHeaderCell"),
    ("NSTableRowView", "_OBJC_CLASS_$_NSTableRowView", "_OBJC_METACLASS_$_NSTableRowView"),
    ("NSTableCellView", "_OBJC_CLASS_$_NSTableCellView", "_OBJC_METACLASS_$_NSTableCellView"),
    ("NSTableHeaderView", "_OBJC_CLASS_$_NSTableHeaderView", "_OBJC_METACLASS_$_NSTableHeaderView"),
    ("NSTabViewItem", "_OBJC_CLASS_$_NSTabViewItem", "_OBJC_METACLASS_$_NSTabViewItem"),
    ("NSToolbarItemGroup", "_OBJC_CLASS_$_NSToolbarItemGroup", "_OBJC_METACLASS_$_NSToolbarItemGroup"),
    ("NSMenuToolbarItem", "_OBJC_CLASS_$_NSMenuToolbarItem", "_OBJC_METACLASS_$_NSMenuToolbarItem"),
    ("NSSearchToolbarItem", "_OBJC_CLASS_$_NSSearchToolbarItem", "_OBJC_METACLASS_$_NSSearchToolbarItem"),
    ("NSTrackingSeparatorToolbarItem", "_OBJC_CLASS_$_NSTrackingSeparatorToolbarItem", "_OBJC_METACLASS_$_NSTrackingSeparatorToolbarItem"),
    ("NSSearchField", "_OBJC_CLASS_$_NSSearchField", "_OBJC_METACLASS_$_NSSearchField"),
    ("NSSecureTextField", "_OBJC_CLASS_$_NSSecureTextField", "_OBJC_METACLASS_$_NSSecureTextField"),
    ("NSStepper", "_OBJC_CLASS_$_NSStepper", "_OBJC_METACLASS_$_NSStepper"),
    ("NSSwitch", "_OBJC_CLASS_$_NSSwitch", "_OBJC_METACLASS_$_NSSwitch"),
    ("NSLayoutAnchor", "_OBJC_CLASS_$_NSLayoutAnchor", "_OBJC_METACLASS_$_NSLayoutAnchor"),
    ("NSLayoutXAxisAnchor", "_OBJC_CLASS_$_NSLayoutXAxisAnchor", "_OBJC_METACLASS_$_NSLayoutXAxisAnchor"),
    ("NSLayoutYAxisAnchor", "_OBJC_CLASS_$_NSLayoutYAxisAnchor", "_OBJC_METACLASS_$_NSLayoutYAxisAnchor"),
    ("NSLayoutDimension", "_OBJC_CLASS_$_NSLayoutDimension", "_OBJC_METACLASS_$_NSLayoutDimension"),
    ("NSLayoutGuide", "_OBJC_CLASS_$_NSLayoutGuide", "_OBJC_METACLASS_$_NSLayoutGuide"),
    ("NSStackView", "_OBJC_CLASS_$_NSStackView", "_OBJC_METACLASS_$_NSStackView"),
    ("NSLayoutConstraint", "_OBJC_CLASS_$_NSLayoutConstraint", "_OBJC_METACLASS_$_NSLayoutConstraint"),
    ("NSParagraphStyle", "_OBJC_CLASS_$_NSParagraphStyle", "_OBJC_METACLASS_$_NSParagraphStyle"),
    ("NSMutableParagraphStyle", "_OBJC_CLASS_$_NSMutableParagraphStyle", "_OBJC_METACLASS_$_NSMutableParagraphStyle"),
    ("NSRunningApplication", "_OBJC_CLASS_$_NSRunningApplication", "_OBJC_METACLASS_$_NSRunningApplication"),
    ("NSDockTile", "_OBJC_CLASS_$_NSDockTile", "_OBJC_METACLASS_$_NSDockTile"),
    ("NSNib", "_OBJC_CLASS_$_NSNib", "_OBJC_METACLASS_$_NSNib"),
    ("NSStoryboard", "_OBJC_CLASS_$_NSStoryboard", "_OBJC_METACLASS_$_NSStoryboard"),
    ("NSStoryboardSegue", "_OBJC_CLASS_$_NSStoryboardSegue", "_OBJC_METACLASS_$_NSStoryboardSegue"),
    ("NSSplitViewController", "_OBJC_CLASS_$_NSSplitViewController", "_OBJC_METACLASS_$_NSSplitViewController"),
    ("NSSplitViewItem", "_OBJC_CLASS_$_NSSplitViewItem", "_OBJC_METACLASS_$_NSSplitViewItem"),
    ("NSTabViewController", "_OBJC_CLASS_$_NSTabViewController", "_OBJC_METACLASS_$_NSTabViewController"),
    ("NSToolbar", "_OBJC_CLASS_$_NSToolbar", "_OBJC_METACLASS_$_NSToolbar"),
    ("NSToolbarItem", "_OBJC_CLASS_$_NSToolbarItem", "_OBJC_METACLASS_$_NSToolbarItem"),
    ("NSGestureRecognizer", "_OBJC_CLASS_$_NSGestureRecognizer", "_OBJC_METACLASS_$_NSGestureRecognizer"),
    ("NSClickGestureRecognizer", "_OBJC_CLASS_$_NSClickGestureRecognizer", "_OBJC_METACLASS_$_NSClickGestureRecognizer"),
    ("NSGridView", "_OBJC_CLASS_$_NSGridView", "_OBJC_METACLASS_$_NSGridView"),
    ("NSGridRow", "_OBJC_CLASS_$_NSGridRow", "_OBJC_METACLASS_$_NSGridRow"),
    ("NSGridColumn", "_OBJC_CLASS_$_NSGridColumn", "_OBJC_METACLASS_$_NSGridColumn"),
    ("NSGridCell", "_OBJC_CLASS_$_NSGridCell", "_OBJC_METACLASS_$_NSGridCell"),
    ("NSPanGestureRecognizer", "_OBJC_CLASS_$_NSPanGestureRecognizer", "_OBJC_METACLASS_$_NSPanGestureRecognizer"),
    ("NSPressGestureRecognizer", "_OBJC_CLASS_$_NSPressGestureRecognizer", "_OBJC_METACLASS_$_NSPressGestureRecognizer"),
    ("NSTextFieldCell", "_OBJC_CLASS_$_NSTextFieldCell", "_OBJC_METACLASS_$_NSTextFieldCell"),
    ("NSColorPanel", "_OBJC_CLASS_$_NSColorPanel", "_OBJC_METACLASS_$_NSColorPanel"),
    ("NSColorWell", "_OBJC_CLASS_$_NSColorWell", "_OBJC_METACLASS_$_NSColorWell"),
];

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let _ = init_appkit_classes();
    syms.insert("_NSApplicationMain", ns_application_main as *const () as usize);
    syms.insert("_NSApp", (&NS_APP as *const std::sync::atomic::AtomicUsize) as usize);
    syms.insert("_NSBeep", ns_beep as *const () as usize);
    drawing::register_symbols(syms);
    processes::register(syms);
    syms.insert("_CGSSetWindowAlpha", effects::cgs_set_alpha as *const () as usize);
    carbon_more::symbols(syms);
    appkit_more::register_symbols(syms);
    for &(name, cls_sym, meta_sym) in APPKIT_CLASS_SYMBOLS {
        let cname = CString::new(name).unwrap();
        let cls = objc_getClass(cname.as_ptr() as *const c_char);
        if !cls.is_null() {
            syms.insert(cls_sym, cls as usize);
            let meta = object_getClass(cls as *const c_void);
            if !meta.is_null() {
                syms.insert(meta_sym, meta as usize);
            }
        }
    }
    constants::register_constant_symbols(syms);
    text_input::register();
    opengl::symbols(syms);
    carbon_pasteboard::symbols(syms);
    workspace::symbols(syms);
    bindings::symbols(syms);
    more_calls::symbols(syms);
}

#[cfg(test)]
mod tests {
    /// Real macOS bundles used as optional integration fixtures (tests skip when absent):
    /// `$OBUNTU_MAC_TEST_APPS`, else `$HOME/Applications/Mac`.
    fn mac_test_apps_dir() -> std::path::PathBuf {
        std::env::var_os("OBUNTU_MAC_TEST_APPS")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Applications/Mac")
            })
    }

    use super::*;
    use obuntu_abi_objc::runtime::objc_msgSend;
    use obuntu_abi_objc::selector::intern_sel;
    use obuntu_bridge_cg::CGRect;
    use std::ffi::CString;

    #[test]
    fn appkit_window_composites_views_button_and_freetype_text_into_rgba() {
        let _key = crate::KEY_WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        let mut syms = HashMap::new();
        register_symbols(&mut syms);
        assert!(syms.contains_key("_NSApplicationMain"));
        assert!(syms.contains_key("_OBJC_CLASS_$_NSWindow"));
        assert!(syms.contains_key("_OBJC_CLASS_$_NSButton"));

        let app = shared_application();
        assert!(!app.is_null());
        objc_msgSend(app, intern_sel("setActivationPolicy:"), 0, 0, 0, 0);
        objc_msgSend(app, intern_sel("activateIgnoringOtherApps:"), 1, 0, 0, 0);

        let win = create_window("Obuntu Native AppKit Test", 420, 240);
        let content = objc_msgSend(win, intern_sel("contentView"), 0, 0, 0, 0);
        assert!(!content.is_null());

        let panel = make_box("Obuntu Mac AOT", CGRect::new(20.0, 20.0, 380.0, 200.0));
        let label = make_text_field("Native FreeType + HarfBuzz UI", CGRect::new(20.0, 56.0, 340.0, 36.0));
        let font = make_font("SF Pro", 20.0);
        objc_msgSend(label, intern_sel("setFont:"), font as usize, 0, 0, 0);
        let btn = make_button("Launch App", CGRect::new(20.0, 120.0, 160.0, 42.0));
        // Return presses it, which is what makes a button the coloured one.
        objc_msgSend(btn, intern_sel("setKeyEquivalent:"), obuntu_abi_foundation::strings::nsstring_from_str("\r") as usize, 0, 0, 0);

        // Also verify ObjC title update via CString
        let new_title = CString::new("Obuntu AppKit Rendered").unwrap();
        objc_msgSend(win, intern_sel("setTitle:"), new_title.as_ptr() as usize, 0, 0, 0);

        view_add_subview(panel, label);
        view_add_subview(panel, btn);
        view_add_subview(content, panel);
        objc_msgSend(win, intern_sel("makeKeyAndOrderFront:"), 0, 0, 0, 0);

        let (w, h, rgba) = window_rgba_snapshot(win as usize).expect("window snapshot");
        let scale = obuntu_bridge_wayland::window_scale();
        assert_eq!((w, h), (420 * scale, 240 * scale));
        assert_eq!(rgba.len(), (w * h * 4) as usize);

        // Verify distinct pixel colors: dark background, blue button accent, and bright text glyphs
        let blue_button_pixels = rgba
            .chunks_exact(4)
            .filter(|px| px[2] > 200 && px[0] < 100)
            .count();
        let bright_text_pixels = rgba
            .chunks_exact(4)
            .filter(|px| px[0] > 210 && px[1] > 210 && px[2] > 210)
            .count();
        assert!(blue_button_pixels > 2000, "NSButton must render blue accent pixels, got {blue_button_pixels}");
        assert!(bright_text_pixels > 200, "NSTextField/NSButton must render crisp FreeType text pixels, got {bright_text_pixels}");

        let ppm = std::env::temp_dir().join("obuntu_appkit_render_test.ppm");
        save_window_screenshot(win as usize, &ppm).expect("save PPM screenshot");
        let ppm_data = std::fs::read(&ppm).unwrap();
        assert!(ppm_data.starts_with(format!("P6\n{w} {h}\n255\n").as_bytes()));
        let _ = std::fs::remove_file(&ppm);

        objc_msgSend(win, intern_sel("close"), 0, 0, 0, 0);
    }

    #[test]
    fn appkit_button_action_menu_and_metal_device_work() {
        use obuntu_abi_objc::runtime::{
            class_addMethod, objc_allocateClassPair, objc_alloc_init, objc_registerClassPair,
        };
        use std::ffi::{c_char, c_void};
        use std::sync::atomic::{AtomicUsize, Ordering};

        static CLICKS: AtomicUsize = AtomicUsize::new(0);
        extern "C-unwind" fn on_click(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
            CLICKS.fetch_add(1, Ordering::Relaxed);
            std::ptr::null_mut()
        }

        let mut syms = HashMap::new();
        register_symbols(&mut syms);
        assert!(syms.len() >= 131);
        assert!(!window_metal_device().is_null());

        let cname = CString::new("ObuntuClickTarget").unwrap();
        let tcls = objc_allocateClassPair(std::ptr::null(), cname.as_ptr(), 0);
        let act = intern_sel("handleClick:");
        class_addMethod(tcls, act, on_click as *const c_void, std::ptr::null());
        objc_registerClassPair(tcls);
        let target = objc_alloc_init(tcls);
        assert!(!target.is_null(), "target alloc_init failed");

        let btn_title = CString::new("Click Me").unwrap();
        let btn_cls = init_appkit_classes().ns_button as *mut c_void;
        let btn = objc_msgSend(
            btn_cls,
            intern_sel("buttonWithTitle:target:action:"),
            btn_title.as_ptr() as usize,
            target as usize,
            act as usize,
            0,
        );
        assert!(!btn.is_null(), "buttonWithTitle returned null");
        objc_msgSend(btn, intern_sel("performClick:"), 0, 0, 0, 0);
        assert_eq!(CLICKS.load(Ordering::Relaxed), 1);

        let menu = objc_alloc_init(init_appkit_classes().ns_menu);
        let item_t = CString::new("Quit").unwrap();
        let item_k = CString::new("q").unwrap();
        let item = objc_msgSend(
            menu,
            intern_sel("addItemWithTitle:action:keyEquivalent:"),
            item_t.as_ptr() as usize,
            intern_sel("terminate:") as usize,
            item_k.as_ptr() as usize,
            0,
        );
        assert!(!item.is_null());
    }

    #[test]
    fn appkit_constants_geometry_helpers_and_extra_classes_work() {
        use obuntu_abi_foundation::strings::{nsstring_from_str, nsstring_to_string};
        use obuntu_abi_objc::runtime::{class_getMethodImplementation, objc_alloc_init};
        use obuntu_bridge_cg::CGContext;

        let mut syms = HashMap::new();
        register_symbols(&mut syms);

        // Verify all required constants & helper symbols
        for sym in [
            "_NSZeroPoint", "_NSZeroRect", "_NSZeroSize", "_NSInsetRect", "_NSRectFill",
            "_NSDefaultRunLoopMode", "_NSRunLoopCommonModes",
            "_NSDeviceRGBColorSpace", "_NSDeviceWhiteColorSpace", "_NSCalibratedRGBColorSpace",
            "_NSAppearanceNameAqua", "_NSAppearanceNameDarkAqua",
            "_NSAppearanceNameVibrantDark", "_NSAppearanceNameVibrantLight",
            "_NSPasteboardTypeString", "_NSPasteboardTypePNG", "_NSPasteboardTypeTIFF",
            "_NSPasteboardTypeFileURL", "_NSFilenamesPboardType",
            "_NSWindowWillCloseNotification", "_NSApplicationDidBecomeActiveNotification",
            "_NSApplicationDidResignActiveNotification", "_NSApplicationWillResignActiveNotification",
            "_NSApplicationWillTerminateNotification",
            "_NSSearchPathForDirectoriesInDomains", "_NSSelectorFromString",
            "_NSStringFromSelector", "_NSClassFromString", "_NSStringFromClass",
            "_NSRectFromString",
        ] {
            assert!(syms.contains_key(sym), "missing AppKit symbol {sym}");
        }

        // Verify string constant slot dereferences to a valid NSString
        let mode_slot = syms["_NSDefaultRunLoopMode"] as *const *const c_void;
        let mode_str = unsafe { *mode_slot };
        assert_eq!(nsstring_to_string(mode_str).as_deref(), Some("kCFRunLoopDefaultMode"));

        // Geometry helpers
        let r = constants::ns_inset_rect(CGRect::new(10.0, 20.0, 100.0, 60.0), 5.0, 10.0);
        assert_eq!(r, CGRect::new(15.0, 30.0, 90.0, 40.0));
        let parsed = constants::ns_rect_from_string(nsstring_from_str("{{12.5, 25}, {320, 240}}"));
        assert_eq!(parsed, CGRect::new(12.5, 25.0, 320.0, 240.0));

        // Selector/Class/SearchPath helpers
        let sel = constants::ns_selector_from_string(nsstring_from_str("performClick:"));
        assert_eq!(nsstring_to_string(constants::ns_string_from_selector(sel)).as_deref(), Some("performClick:"));
        let scr_cls = constants::ns_class_from_string(nsstring_from_str("NSScreen"));
        assert!(!scr_cls.is_null());
        assert_eq!(nsstring_to_string(constants::ns_string_from_class(scr_cls)).as_deref(), Some("NSScreen"));
        let dirs = constants::ns_search_path_for_directories_in_domains(13, 1, 1);
        assert_eq!(objc_msgSend(dirs, intern_sel("count"), 0, 0, 0, 0) as usize, 1);

        // NSScreen
        let main_scr = objc_msgSend(scr_cls as *mut c_void, intern_sel("mainScreen"), 0, 0, 0, 0);
        assert!(!main_scr.is_null());
        let screens = objc_msgSend(scr_cls as *mut c_void, intern_sel("screens"), 0, 0, 0, 0);
        assert_eq!(objc_msgSend(screens, intern_sel("count"), 0, 0, 0, 0) as usize, obuntu_bridge_wayland::displays().len());
        let scale_imp: extern "C-unwind" fn(*mut c_void, *const c_char) -> f64 = unsafe {
            std::mem::transmute(class_getMethodImplementation(scr_cls, intern_sel("backingScaleFactor")))
        };
        assert!(scale_imp(main_scr, intern_sel("backingScaleFactor")) >= 1.0);
        let frame_imp: extern "C-unwind" fn(*mut c_void, *const c_char) -> CGRect = unsafe {
            std::mem::transmute(class_getMethodImplementation(scr_cls, intern_sel("frame")))
        };
        assert_eq!(frame_imp(main_scr, intern_sel("frame")).size.width, obuntu_bridge_wayland::main_display().width as f64);

        // NSPasteboard round-trip
        let pb_cls = syms["_OBJC_CLASS_$_NSPasteboard"] as *mut c_void;
        let pb = objc_msgSend(pb_cls, intern_sel("generalPasteboard"), 0, 0, 0, 0);
        objc_msgSend(pb, intern_sel("clearContents"), 0, 0, 0, 0);
        let pb_ty = unsafe { *(syms["_NSPasteboardTypeString"] as *const usize) };
        let val = nsstring_from_str("hello clipboard");
        objc_msgSend(pb, intern_sel("setString:forType:"), val as usize, pb_ty, 0, 0);
        let got = objc_msgSend(pb, intern_sel("stringForType:"), pb_ty, 0, 0, 0);
        assert_eq!(nsstring_to_string(got).as_deref(), Some("hello clipboard"));

        // NSWorkspace & NSAppearance
        let ws = objc_msgSend(syms["_OBJC_CLASS_$_NSWorkspace"] as *mut c_void, intern_sel("sharedWorkspace"), 0, 0, 0, 0);
        assert!(!ws.is_null());
        let ap_cls = syms["_OBJC_CLASS_$_NSAppearance"] as *mut c_void;
        let dark_name = unsafe { *(syms["_NSAppearanceNameDarkAqua"] as *const usize) };
        let ap = objc_msgSend(ap_cls, intern_sel("appearanceNamed:"), dark_name, 0, 0, 0);
        assert_eq!(nsstring_to_string(objc_msgSend(ap, intern_sel("name"), 0, 0, 0, 0)).as_deref(), Some("NSAppearanceNameDarkAqua"));
        assert!(!objc_msgSend(ap_cls, intern_sel("currentAppearance"), 0, 0, 0, 0).is_null());

        // NSGraphicsContext + NSRectFill
        let mut cg = CGContext::new(32, 32);
        cg.set_rgb_fill_color(1.0, 0.0, 0.0, 1.0);
        let gfx_cls = syms["_OBJC_CLASS_$_NSGraphicsContext"] as *mut c_void;
        let gctx = objc_msgSend(gfx_cls, intern_sel("graphicsContextWithCGContext:flipped:"), &mut cg as *mut CGContext as usize, 0, 0, 0);
        objc_msgSend(gfx_cls, intern_sel("setCurrentContext:"), gctx as usize, 0, 0, 0);
        drawing::rect_fill(CGRect::new(0.0, 0.0, 16.0, 16.0));
        objc_msgSend(gfx_cls, intern_sel("setCurrentContext:"), 0, 0, 0, 0);
        assert_eq!(cg.pixels()[0], 255);

        // NSMutableAttributedString & NSPopUpButton
        let mas = objc_alloc_init(syms["_OBJC_CLASS_$_NSMutableAttributedString"] as *const ObjcClass);
        let s1 = nsstring_from_str("Hello ");
        let s2 = nsstring_from_str("World");
        objc_msgSend(mas, intern_sel("initWithString:"), s1 as usize, 0, 0, 0);
        let as2 = objc_alloc_init(syms["_OBJC_CLASS_$_NSAttributedString"] as *const ObjcClass);
        objc_msgSend(as2, intern_sel("initWithString:"), s2 as usize, 0, 0, 0);
        objc_msgSend(mas, intern_sel("appendAttributedString:"), as2 as usize, 0, 0, 0);
        assert_eq!(nsstring_to_string(objc_msgSend(mas, intern_sel("string"), 0, 0, 0, 0)).as_deref(), Some("Hello World"));

        let pop = objc_alloc_init(syms["_OBJC_CLASS_$_NSPopUpButton"] as *const ObjcClass);
        objc_msgSend(pop, intern_sel("addItemWithTitle:"), nsstring_from_str("First") as usize, 0, 0, 0);
        objc_msgSend(pop, intern_sel("addItemWithTitle:"), nsstring_from_str("Second") as usize, 0, 0, 0);
        objc_msgSend(pop, intern_sel("selectItemAtIndex:"), 1, 0, 0, 0);
        assert_eq!(nsstring_to_string(objc_msgSend(pop, intern_sel("titleOfSelectedItem"), 0, 0, 0, 0)).as_deref(), Some("Second"));

        // Verify both CLASS and METACLASS for every extra class
        for &(name, cls_sym, meta_sym) in APPKIT_CLASS_SYMBOLS {
            assert!(syms.contains_key(cls_sym), "missing {cls_sym} for {name}");
            assert!(syms.contains_key(meta_sym), "missing {meta_sym} for {name}");
        }
    }

    #[test]
    fn appkit_font_weights_system_designs_image_view_and_accessibility_work() {
        use obuntu_abi_foundation::collections::nsarray_from_vec;
        use obuntu_abi_foundation::strings::nsstring_to_string;
        use obuntu_abi_objc::runtime::{class_getSuperclass, objc_alloc_init};

        let mut syms = HashMap::new();
        register_symbols(&mut syms);

        // Verify all 9 Apple font weights as exact f64 globals
        let expected_weights: [(&str, f64); 9] = [
            ("_NSFontWeightUltraLight", -0.8),
            ("_NSFontWeightThin", -0.6),
            ("_NSFontWeightLight", -0.4),
            ("_NSFontWeightRegular", 0.0),
            ("_NSFontWeightMedium", 0.23),
            ("_NSFontWeightSemibold", 0.3),
            ("_NSFontWeightBold", 0.4),
            ("_NSFontWeightHeavy", 0.56),
            ("_NSFontWeightBlack", 0.62),
        ];
        for (sym, val) in expected_weights {
            let addr = *syms.get(sym).unwrap_or_else(|| panic!("missing font weight {sym}"));
            let got = unsafe { *(addr as *const f64) };
            assert!((got - val).abs() < 1e-12, "{sym}: expected {val}, got {got}");
        }

        // Verify all 4 NSFontDescriptorSystemDesign* string constants
        for (sym, expected) in [
            ("_NSFontDescriptorSystemDesignDefault", "NSFontDescriptorSystemDesignDefault"),
            ("_NSFontDescriptorSystemDesignMonospaced", "NSFontDescriptorSystemDesignMonospaced"),
            ("_NSFontDescriptorSystemDesignRounded", "NSFontDescriptorSystemDesignRounded"),
            ("_NSFontDescriptorSystemDesignSerif", "NSFontDescriptorSystemDesignSerif"),
        ] {
            let slot = *syms.get(sym).unwrap_or_else(|| panic!("missing design constant {sym}")) as *const *const c_void;
            let obj = unsafe { *slot };
            assert_eq!(nsstring_to_string(obj).as_deref(), Some(expected));
        }

        // Verify NSImageView is a subclass of NSView with image/scaling/alignment accessors
        let iv_cls = syms["_OBJC_CLASS_$_NSImageView"] as *const ObjcClass;
        let view_cls = syms["_OBJC_CLASS_$_NSView"] as *const ObjcClass;
        assert_eq!(class_getSuperclass(iv_cls), view_cls);

        let img = objc_alloc_init(syms["_OBJC_CLASS_$_NSImage"] as *const ObjcClass);
        let iv = objc_alloc_init(iv_cls);
        assert!(objc_msgSend(iv, intern_sel("image"), 0, 0, 0, 0).is_null());
        objc_msgSend(iv, intern_sel("setImage:"), img as usize, 0, 0, 0);
        assert_eq!(objc_msgSend(iv, intern_sel("image"), 0, 0, 0, 0), img);
        objc_msgSend(iv, intern_sel("setImageScaling:"), 2, 0, 0, 0);
        assert_eq!(objc_msgSend(iv, intern_sel("imageScaling"), 0, 0, 0, 0) as usize, 2);
        objc_msgSend(iv, intern_sel("setImageAlignment:"), 3, 0, 0, 0);
        assert_eq!(objc_msgSend(iv, intern_sel("imageAlignment"), 0, 0, 0, 0) as usize, 3);

        // Verify NSAccessibility C functions
        for sym in [
            "_NSAccessibilityPostNotification",
            "_NSAccessibilityPostNotificationWithUserInfo",
            "_NSAccessibilityUnignoredAncestor",
            "_NSAccessibilityUnignoredChildren",
        ] {
            assert!(syms.contains_key(sym), "missing accessibility symbol {sym}");
        }
        constants::ns_accessibility_post_notification(iv, std::ptr::null());
        constants::ns_accessibility_post_notification_with_user_info(iv, std::ptr::null(), std::ptr::null());
        assert_eq!(constants::ns_accessibility_unignored_ancestor(iv), iv);
        assert!(constants::ns_accessibility_unignored_ancestor(std::ptr::null_mut()).is_null());

        let children = nsarray_from_vec(vec![iv]);
        assert_eq!(constants::ns_accessibility_unignored_children(children), children);
        let empty = constants::ns_accessibility_unignored_children(std::ptr::null_mut());
        assert!(!empty.is_null());
        assert_eq!(objc_msgSend(empty, intern_sel("count"), 0, 0, 0, 0) as usize, 0);
    }

    #[test]
    fn appkit_nsfont_metrics_descriptor_and_window_screen_coords_work() {
        use obuntu_abi_foundation::collections::nsdict_from_pairs;
        use obuntu_abi_foundation::strings::{nsstring_from_str, nsstring_to_string};
        use obuntu_abi_foundation::values::{nsnumber_double, nsnumber_to_val, NumberVal};
        use obuntu_abi_objc::runtime::{class_getMethodImplementation, object_getClass};
        use obuntu_bridge_cg::{CGPoint, CGSize};

        let mut syms = HashMap::new();
        register_symbols(&mut syms);

        let font_cls = syms["_OBJC_CLASS_$_NSFont"] as *mut c_void;
        let font_meta = object_getClass(font_cls as *const c_void);
        let desc_cls = syms["_OBJC_CLASS_$_NSFontDescriptor"] as *mut c_void;
        let desc_meta = object_getClass(desc_cls as *const c_void);

        // Class size accessors returning f64 in xmm0
        let get_cls_f64 = |sel_name: &str| -> f64 {
            let sel = intern_sel(sel_name);
            let imp: extern "C-unwind" fn(*mut c_void, *const c_char) -> f64 =
                unsafe { std::mem::transmute(class_getMethodImplementation(font_meta, sel)) };
            imp(font_cls, sel)
        };
        assert_eq!(get_cls_f64("systemFontSize"), 13.0);
        assert_eq!(get_cls_f64("smallSystemFontSize"), 11.0);
        assert_eq!(get_cls_f64("labelFontSize"), 10.0);

        // [NSFont systemFontOfSize:weight:] with exact xmm0/xmm1 ABI
        let sys_wt_sel = intern_sel("systemFontOfSize:weight:");
        let sys_wt_imp: extern "C-unwind" fn(*mut c_void, *const c_char, f64, f64) -> *mut c_void =
            unsafe { std::mem::transmute(class_getMethodImplementation(font_meta, sys_wt_sel)) };
        let f = sys_wt_imp(font_cls, sys_wt_sel, 16.0, 0.4);
        assert!(!f.is_null());

        let font_inst_cls = object_getClass(f as *const c_void);
        let get_inst_f64 = |obj: *mut c_void, sel_name: &str| -> f64 {
            let sel = intern_sel(sel_name);
            let imp: extern "C-unwind" fn(*mut c_void, *const c_char) -> f64 =
                unsafe { std::mem::transmute(class_getMethodImplementation(font_inst_cls, sel)) };
            imp(obj, sel)
        };
        assert_eq!(get_inst_f64(f, "pointSize"), 16.0);
        assert!((get_inst_f64(f, "ascender") - 16.0 * 0.95).abs() < 1e-12);
        assert!((get_inst_f64(f, "descender") - (-16.0 * 0.24)).abs() < 1e-12);
        assert!((get_inst_f64(f, "capHeight") - 16.0 * 0.72).abs() < 1e-12);
        assert!((get_inst_f64(f, "xHeight") - 16.0 * 0.53).abs() < 1e-12);
        assert_eq!(get_inst_f64(f, "leading"), 0.0);
        assert_eq!(get_inst_f64(f, "italicAngle"), 0.0);
        assert_eq!(get_inst_f64(f, "underlinePosition"), -1.5);
        assert_eq!(get_inst_f64(f, "underlineThickness"), 1.0);

        // maximumAdvancement -> CGSize { width: size, height: 0.0 }
        let max_adv_sel = intern_sel("maximumAdvancement");
        let max_adv_imp: extern "C-unwind" fn(*mut c_void, *const c_char) -> CGSize =
            unsafe { std::mem::transmute(class_getMethodImplementation(font_inst_cls, max_adv_sel)) };
        let adv = max_adv_imp(f, max_adv_sel);
        assert_eq!(adv, CGSize { width: 16.0, height: 0.0 });

        assert_eq!(nsstring_to_string(objc_msgSend(f, intern_sel("familyName"), 0, 0, 0, 0)).as_deref(), Some(".AppleSystemUIFont"));
        assert_eq!(nsstring_to_string(objc_msgSend(f, intern_sel("fontName"), 0, 0, 0, 0)).as_deref(), Some(".AppleSystemUIFontBold"));
        assert!(!objc_msgSend(f, intern_sel("displayName"), 0, 0, 0, 0).is_null());
        assert_eq!(objc_msgSend(f, intern_sel("isFixedPitch"), 0, 0, 0, 0) as usize, 0);

        // Monospaced & all factory selectors
        let mono_sel = intern_sel("monospacedSystemFontOfSize:weight:");
        let mono_imp: extern "C-unwind" fn(*mut c_void, *const c_char, f64, f64) -> *mut c_void =
            unsafe { std::mem::transmute(class_getMethodImplementation(font_meta, mono_sel)) };
        let mf = mono_imp(font_cls, mono_sel, 14.0, 0.0);
        assert!(!mf.is_null());
        assert_eq!(objc_msgSend(mf, intern_sel("isFixedPitch"), 0, 0, 0, 0) as usize, 1);

        for factory_sel in [
            "systemFontOfSize:",
            "boldSystemFontOfSize:",
            "userFontOfSize:",
            "userFixedPitchFontOfSize:",
            "labelFontOfSize:",
            "menuFontOfSize:",
            "titleBarFontOfSize:",
            "controlContentFontOfSize:",
            "messageFontOfSize:",
        ] {
            let sel = intern_sel(factory_sel);
            let imp: extern "C-unwind" fn(*mut c_void, *const c_char, f64) -> *mut c_void =
                unsafe { std::mem::transmute(class_getMethodImplementation(font_meta, sel)) };
            let inst = imp(font_cls, sel, 15.0);
            assert!(!inst.is_null(), "{factory_sel} returned nil");
            assert_eq!(get_inst_f64(inst, "pointSize"), 15.0);
        }

        // [NSFont fontWithName:size:]
        let fwn_sel = intern_sel("fontWithName:size:");
        let fwn_imp: extern "C-unwind" fn(*mut c_void, *const c_char, *const c_void, f64) -> *mut c_void =
            unsafe { std::mem::transmute(class_getMethodImplementation(font_meta, fwn_sel)) };
        let menlo = fwn_imp(font_cls, fwn_sel, nsstring_from_str("Menlo"), 12.0);
        assert_eq!(nsstring_to_string(objc_msgSend(menlo, intern_sel("familyName"), 0, 0, 0, 0)).as_deref(), Some("Menlo"));
        assert_eq!(objc_msgSend(menlo, intern_sel("isFixedPitch"), 0, 0, 0, 0) as usize, 1);

        // NSFontDescriptor lifecycle & [NSFont fontWithDescriptor:size:]
        let fd = objc_msgSend(f, intern_sel("fontDescriptor"), 0, 0, 0, 0);
        assert!(!fd.is_null());
        let fd_cls_obj = object_getClass(fd as *const c_void);
        let fd_size_imp: extern "C-unwind" fn(*mut c_void, *const c_char) -> f64 =
            unsafe { std::mem::transmute(class_getMethodImplementation(fd_cls_obj, intern_sel("pointSize"))) };
        assert_eq!(fd_size_imp(fd, intern_sel("pointSize")), 16.0);
        let fd_traits_imp: extern "C-unwind" fn(*mut c_void, *const c_char) -> u32 =
            unsafe { std::mem::transmute(class_getMethodImplementation(fd_cls_obj, intern_sel("symbolicTraits"))) };
        assert_ne!(fd_traits_imp(fd, intern_sel("symbolicTraits")) & font::NS_FONT_TRAIT_BOLD, 0);

        let dwn_sel = intern_sel("fontDescriptorWithName:size:");
        let dwn_imp: extern "C-unwind" fn(*mut c_void, *const c_char, *const c_void, f64) -> *mut c_void =
            unsafe { std::mem::transmute(class_getMethodImplementation(desc_meta, dwn_sel)) };
        let fd2 = dwn_imp(desc_cls, dwn_sel, nsstring_from_str("Helvetica"), 18.0);
        assert_eq!(nsstring_to_string(objc_msgSend(fd2, intern_sel("postscriptName"), 0, 0, 0, 0)).as_deref(), Some("Helvetica"));
        let fd3 = objc_msgSend(fd2, intern_sel("fontDescriptorWithFamily:"), nsstring_from_str("Inter") as usize, 0, 0, 0);
        let fd_ws_sel = intern_sel("fontDescriptorWithSize:");
        let fd_ws_imp: extern "C-unwind" fn(*mut c_void, *const c_char, f64) -> *mut c_void =
            unsafe { std::mem::transmute(class_getMethodImplementation(fd_cls_obj, fd_ws_sel)) };
        let fd4 = fd_ws_imp(fd3, fd_ws_sel, 22.0);
        let fd5 = objc_msgSend(fd4, intern_sel("fontDescriptorWithSymbolicTraits:"), (font::NS_FONT_TRAIT_BOLD | font::NS_FONT_TRAIT_ITALIC) as usize, 0, 0, 0);
        assert_eq!(fd_traits_imp(fd5, intern_sel("symbolicTraits")), font::NS_FONT_TRAIT_BOLD | font::NS_FONT_TRAIT_ITALIC);

        let extra_attrs = nsdict_from_pairs(vec![(nsstring_from_str("NSFontSizeAttribute"), nsnumber_double(24.0))]);
        let fd6 = objc_msgSend(fd5, intern_sel("fontDescriptorByAddingAttributes:"), extra_attrs as usize, 0, 0, 0);
        let sz_obj = objc_msgSend(fd6, intern_sel("objectForKey:"), nsstring_from_str("NSFontSizeAttribute") as usize, 0, 0, 0);
        assert!(matches!(nsnumber_to_val(sz_obj), Some(NumberVal::Double(v)) if (v - 24.0).abs() < 1e-12));
        assert!(!objc_msgSend(fd6, intern_sel("fontAttributes"), 0, 0, 0, 0).is_null());

        let fwd_sel = intern_sel("fontWithDescriptor:size:");
        let fwd_imp: extern "C-unwind" fn(*mut c_void, *const c_char, *const c_void, f64) -> *mut c_void =
            unsafe { std::mem::transmute(class_getMethodImplementation(font_meta, fwd_sel)) };
        let from_desc = fwd_imp(font_cls, fwd_sel, fd6, 0.0);
        assert_eq!(get_inst_f64(from_desc, "pointSize"), 24.0);
        assert_eq!(nsstring_to_string(objc_msgSend(from_desc, intern_sel("familyName"), 0, 0, 0, 0)).as_deref(), Some("Inter"));

        // NSFontManager singleton & conversions
        let fm_cls = syms["_OBJC_CLASS_$_NSFontManager"] as *mut c_void;
        let fm1 = objc_msgSend(fm_cls, intern_sel("sharedFontManager"), 0, 0, 0, 0);
        let fm2 = objc_msgSend(fm_cls, intern_sel("sharedFontManager"), 0, 0, 0, 0);
        assert!(!fm1.is_null() && fm1 == fm2);

        let reg_font = sys_wt_imp(font_cls, sys_wt_sel, 13.0, 0.0);
        assert_eq!(objc_msgSend(fm1, intern_sel("weightOfFont:"), reg_font as usize, 0, 0, 0) as isize, 5);
        assert_eq!(objc_msgSend(fm1, intern_sel("traitsOfFont:"), reg_font as usize, 0, 0, 0) as usize, 0);

        let bold_italic = objc_msgSend(
            fm1,
            intern_sel("convertFont:toHaveTrait:"),
            reg_font as usize,
            (font::NS_FONT_TRAIT_BOLD | font::NS_FONT_TRAIT_ITALIC) as usize,
            0,
            0,
        );
        assert!(!bold_italic.is_null());
        assert_eq!(
            objc_msgSend(fm1, intern_sel("traitsOfFont:"), bold_italic as usize, 0, 0, 0) as usize,
            (font::NS_FONT_TRAIT_BOLD | font::NS_FONT_TRAIT_ITALIC) as usize
        );
        assert_eq!(objc_msgSend(fm1, intern_sel("weightOfFont:"), bold_italic as usize, 0, 0, 0) as isize, 9);

        let unbold = objc_msgSend(
            fm1,
            intern_sel("convertFont:toHaveTrait:"),
            bold_italic as usize,
            font::NS_FONT_TRAIT_UNBOLD as usize,
            0,
            0,
        );
        assert_eq!(
            objc_msgSend(fm1, intern_sel("traitsOfFont:"), unbold as usize, 0, 0, 0) as usize,
            font::NS_FONT_TRAIT_ITALIC as usize
        );
        assert_eq!(objc_msgSend(fm1, intern_sel("weightOfFont:"), unbold as usize, 0, 0, 0) as isize, 5);

        let plain_again = objc_msgSend(
            fm1,
            intern_sel("convertFont:toNotHaveTrait:"),
            unbold as usize,
            font::NS_FONT_TRAIT_ITALIC as usize,
            0,
            0,
        );
        assert_eq!(objc_msgSend(fm1, intern_sel("traitsOfFont:"), plain_again as usize, 0, 0, 0) as usize, 0);

        let fm_inst_cls = object_getClass(fm1 as *const c_void);
        let conv_sz_sel = intern_sel("convertFont:toSize:");
        let conv_sz_imp: extern "C-unwind" fn(*mut c_void, *const c_char, *mut c_void, f64) -> *mut c_void =
            unsafe { std::mem::transmute(class_getMethodImplementation(fm_inst_cls, conv_sz_sel)) };
        let resized = conv_sz_imp(fm1, conv_sz_sel, bold_italic, 20.0);
        assert_eq!(get_inst_f64(resized, "pointSize"), 20.0);

        let refam = objc_msgSend(
            fm1,
            intern_sel("convertFont:toFamily:"),
            resized as usize,
            nsstring_from_str("Helvetica") as usize,
            0,
            0,
        );
        assert_eq!(nsstring_to_string(objc_msgSend(refam, intern_sel("familyName"), 0, 0, 0, 0)).as_deref(), Some("Helvetica"));

        let reface = objc_msgSend(
            fm1,
            intern_sel("convertFont:toFace:"),
            refam as usize,
            nsstring_from_str("Helvetica-Bold") as usize,
            0,
            0,
        );
        assert_eq!(nsstring_to_string(objc_msgSend(reface, intern_sel("fontName"), 0, 0, 0, 0)).as_deref(), Some("Helvetica-Bold"));

        let fwftws_sel = intern_sel("fontWithFamily:traits:weight:size:");
        let fwftws_imp: extern "C-unwind" fn(*mut c_void, *const c_char, *const c_void, usize, isize, f64) -> *mut c_void =
            unsafe { std::mem::transmute(class_getMethodImplementation(fm_inst_cls, fwftws_sel)) };
        let custom_f = fwftws_imp(fm1, fwftws_sel, nsstring_from_str("Menlo"), font::NS_FONT_TRAIT_MONOSPACE as usize, 9, 15.0);
        assert_eq!(get_inst_f64(custom_f, "pointSize"), 15.0);
        assert_eq!(objc_msgSend(fm1, intern_sel("weightOfFont:"), custom_f as usize, 0, 0, 0) as isize, 9);
        assert_eq!(objc_msgSend(custom_f, intern_sel("isFixedPitch"), 0, 0, 0, 0) as usize, 1);

        let fams = objc_msgSend(fm1, intern_sel("availableFontFamilies"), 0, 0, 0, 0);
        assert!(objc_msgSend(fams, intern_sel("count"), 0, 0, 0, 0) as usize >= 5);
        let avail_fonts = objc_msgSend(fm1, intern_sel("availableFonts"), 0, 0, 0, 0);
        assert!(objc_msgSend(avail_fonts, intern_sel("count"), 0, 0, 0, 0) as usize >= 5);

        // NSWindow convertPointFromScreen: / convertPointToScreen: / convertRectFromScreen: / convertRectToScreen:
        let win = create_window("Coord Test", 640, 480);
        let win_cls = object_getClass(win as *const c_void);
        let from_pt_sel = intern_sel("convertPointFromScreen:");
        let to_pt_sel = intern_sel("convertPointToScreen:");
        let from_pt_imp: extern "C-unwind" fn(*mut c_void, *const c_char, f64, f64) -> CGPoint =
            unsafe { std::mem::transmute(class_getMethodImplementation(win_cls, from_pt_sel)) };
        let to_pt_imp: extern "C-unwind" fn(*mut c_void, *const c_char, f64, f64) -> CGPoint =
            unsafe { std::mem::transmute(class_getMethodImplementation(win_cls, to_pt_sel)) };
        assert_eq!(from_pt_imp(win, from_pt_sel, 120.0, 80.0), CGPoint { x: 120.0, y: 80.0 });
        assert_eq!(to_pt_imp(win, to_pt_sel, 120.0, 80.0), CGPoint { x: 120.0, y: 80.0 });

        window::set_frame(win as usize, CGRect::new(100.0, 50.0, 640.0, 480.0));
        let convert = |m: &str, r: CGRect| {
            let f: extern "C-unwind" fn(*mut c_void, *const c_char, CGRect) -> CGRect =
                unsafe { std::mem::transmute(class_getMethodImplementation(win_cls, intern_sel(m))) };
            f(win, intern_sel(m), r)
        };
        let inside = CGRect::new(10.0, 20.0, 30.0, 40.0);
        let outside = convert("convertRectToScreen:", inside);
        assert_eq!(outside, CGRect::new(110.0, 70.0, 30.0, 40.0));
        assert_eq!(convert("convertRectFromScreen:", outside), inside);
        objc_msgSend(win, intern_sel("close"), 0, 0, 0, 0);
    }

    #[test]
    fn appkit_nsimage_and_bitmap_image_rep_work() {
        use obuntu_abi_foundation::strings::nsstring_from_str;
        use obuntu_abi_foundation::values::{nsdata_from_bytes, nsdata_to_vec};
        use obuntu_abi_objc::runtime::{
            class_createInstance, class_getMethodImplementation, object_getClass,
        };
        use obuntu_bridge_cg::{cg_image_get_height, cg_image_get_width, CGSize};

        let mut syms = HashMap::new();
        register_symbols(&mut syms);

        for sym in [
            "_OBJC_CLASS_$_NSImage",
            "_OBJC_METACLASS_$_NSImage",
            "_OBJC_CLASS_$_NSImageRep",
            "_OBJC_METACLASS_$_NSImageRep",
            "_OBJC_CLASS_$_NSBitmapImageRep",
            "_OBJC_METACLASS_$_NSBitmapImageRep",
        ] {
            assert!(syms.contains_key(sym), "missing image symbol {sym}");
        }

        // Build minimal PNG header (signature + IHDR chunk with 48x32 dimensions)
        let png = obuntu_bridge_cg::image_decode::encode_png(48, 32, &vec![90u8; 48 * 32 * 4]);
        let png_data = nsdata_from_bytes(&png);

        let img_cls = syms["_OBJC_CLASS_$_NSImage"] as *const ObjcClass;
        let raw_img = class_createInstance(img_cls, 0);
        let img = objc_msgSend(raw_img, intern_sel("initWithData:"), png_data as usize, 0, 0, 0);
        assert!(!img.is_null(), "[[NSImage alloc] initWithData:png] must not return nil");
        assert_eq!(objc_msgSend(img, intern_sel("isValid"), 0, 0, 0, 0) as usize, 1);

        let inst_cls = object_getClass(img as *const c_void);
        let size_imp: extern "C-unwind" fn(*mut c_void, *const c_char) -> CGSize =
            unsafe { std::mem::transmute(class_getMethodImplementation(inst_cls, intern_sel("size"))) };
        assert_eq!(size_imp(img, intern_sel("size")), CGSize { width: 48.0, height: 32.0 });

        // Template flag & setSize:
        objc_msgSend(img, intern_sel("setTemplate:"), 1, 0, 0, 0);
        assert_eq!(objc_msgSend(img, intern_sel("isTemplate"), 0, 0, 0, 0) as usize, 1);

        // Representations array & NSBitmapImageRep checks
        let reps = objc_msgSend(img, intern_sel("representations"), 0, 0, 0, 0);
        assert!(!reps.is_null());
        assert_eq!(objc_msgSend(reps, intern_sel("count"), 0, 0, 0, 0) as usize, 1);
        let rep = objc_msgSend(reps, intern_sel("objectAtIndex:"), 0, 0, 0, 0);
        assert!(!rep.is_null());
        assert_eq!(objc_msgSend(rep, intern_sel("pixelsWide"), 0, 0, 0, 0) as isize, 48);
        assert_eq!(objc_msgSend(rep, intern_sel("pixelsHigh"), 0, 0, 0, 0) as isize, 32);
        assert_eq!(objc_msgSend(rep, intern_sel("bytesPerRow"), 0, 0, 0, 0) as isize, 48 * 4);
        assert_eq!(objc_msgSend(rep, intern_sel("bitsPerPixel"), 0, 0, 0, 0) as isize, 32);
        assert_eq!(objc_msgSend(rep, intern_sel("hasAlpha"), 0, 0, 0, 0) as usize, 1);
        assert!(!objc_msgSend(rep, intern_sel("bitmapData"), 0, 0, 0, 0).is_null());

        let rep_cls = object_getClass(rep as *const c_void);
        let rep_size_imp: extern "C-unwind" fn(*mut c_void, *const c_char) -> CGSize =
            unsafe { std::mem::transmute(class_getMethodImplementation(rep_cls, intern_sel("size"))) };
        assert_eq!(rep_size_imp(rep, intern_sel("size")), CGSize { width: 48.0, height: 32.0 });

        // CGImageForProposedRect:context:hints:
        let mut proposed = CGRect::new(0.0, 0.0, 0.0, 0.0);
        let cg_img = objc_msgSend(
            img,
            intern_sel("CGImageForProposedRect:context:hints:"),
            &mut proposed as *mut CGRect as usize,
            0,
            0,
            0,
        );
        assert!(!cg_img.is_null());
        assert_eq!(cg_image_get_width(cg_img), 48);
        assert_eq!(cg_image_get_height(cg_img), 32);
        assert_eq!((proposed.size.width, proposed.size.height), (48.0, 32.0));

        // TIFFRepresentation returns valid TIFF NSData
        let tiff = objc_msgSend(img, intern_sel("TIFFRepresentation"), 0, 0, 0, 0);
        let tiff_bytes = nsdata_to_vec(tiff).expect("valid TIFF NSData");
        assert!(tiff_bytes.starts_with(b"II\x2a\x00"));
        assert_eq!(image::parse_image_dimensions(&tiff_bytes), (48, 32));

        // NSImage imageNamed: returns valid fallback icon
        let named = objc_msgSend(
            img_cls as *mut c_void,
            intern_sel("imageNamed:"),
            nsstring_from_str("NSApplicationIcon") as usize,
            0,
            0,
            0,
        );
        assert!(!named.is_null());
        assert_eq!(objc_msgSend(named, intern_sel("isValid"), 0, 0, 0, 0) as usize, 1);

        // initWithSize: + setSize: via x86_64 xmm0/xmm1 ABI
        let sized_raw = class_createInstance(img_cls, 0);
        let init_sz_imp: extern "C-unwind" fn(*mut c_void, *const c_char, f64, f64) -> *mut c_void =
            unsafe { std::mem::transmute(class_getMethodImplementation(inst_cls, intern_sel("initWithSize:"))) };
        let sized = init_sz_imp(sized_raw, intern_sel("initWithSize:"), 64.0, 40.0);
        assert_eq!(size_imp(sized, intern_sel("size")), CGSize { width: 64.0, height: 40.0 });
        let set_sz_imp: extern "C-unwind" fn(*mut c_void, *const c_char, f64, f64) =
            unsafe { std::mem::transmute(class_getMethodImplementation(inst_cls, intern_sel("setSize:"))) };
        set_sz_imp(sized, intern_sel("setSize:"), 96.0, 80.0);
        assert_eq!(size_imp(sized, intern_sel("size")), CGSize { width: 96.0, height: 80.0 });

        // Header parsers for GIF, BMP, unknown fallback
        assert_eq!(image::parse_image_dimensions(b"GIF89a\x20\x00\x18\x00"), (32, 24));
        assert_eq!(image::parse_image_dimensions(b"unknown bytes"), (16, 16));
    }

    #[test]
    fn appkit_occlusion_view_hierarchy_callbacks_and_notifications_work() {
        let _key = crate::KEY_WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        use obuntu_abi_foundation::strings::nsstring_from_str;
        use obuntu_abi_objc::runtime::{
            class_addMethod, class_getMethodImplementation, objc_alloc_init,
            objc_allocateClassPair, objc_registerClassPair, object_getClass,
        };
        use std::sync::{Mutex, OnceLock};

        let mut syms = HashMap::new();
        register_symbols(&mut syms);

        // Verify all required notification name constants are exported
        for sym in [
            "_NSWindowDidChangeOcclusionStateNotification",
            "_NSWindowDidBecomeKeyNotification",
            "_NSWindowDidBecomeMainNotification",
            "_NSWindowDidResizeNotification",
            "_NSWindowDidExposeNotification",
            "_NSApplicationDidBecomeActiveNotification",
            "_NSApplicationDidFinishLaunchingNotification",
            "_NSApplicationWillFinishLaunchingNotification",
            "_NSViewFrameDidChangeNotification",
            "_NSViewBoundsDidChangeNotification",
        ] {
            assert!(syms.contains_key(sym), "missing notification constant {sym}");
        }

        // Event recorder for view lifecycle, notifications, and delegate callbacks
        static EVENTS: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
        fn rec(s: &str) {
            EVENTS.get_or_init(|| Mutex::new(Vec::new())).lock().unwrap().push(s.to_owned());
        }
        fn take_events() -> Vec<String> {
            let mut g = EVENTS.get_or_init(|| Mutex::new(Vec::new())).lock().unwrap();
            std::mem::take(&mut *g)
        }

        extern "C-unwind" fn on_will_move_sv(_: *mut c_void, _: *const c_char, sv: usize) {
            rec(if sv != 0 { "willMoveToSuperview:nonnil" } else { "willMoveToSuperview:nil" });
        }
        extern "C-unwind" fn on_will_move_win(_: *mut c_void, _: *const c_char, w: usize) {
            rec(if w != 0 { "willMoveToWindow:nonnil" } else { "willMoveToWindow:nil" });
        }
        extern "C-unwind" fn on_did_move_sv(_: *mut c_void, _: *const c_char) {
            rec("didMoveToSuperview");
        }
        extern "C-unwind" fn on_did_move_win(obj: *mut c_void, _: *const c_char) {
            let w = objc_msgSend(obj, intern_sel("window"), 0, 0, 0, 0);
            rec(if !w.is_null() { "didMoveToWindow:nonnil" } else { "didMoveToWindow:nil" });
        }
        extern "C-unwind" fn on_did_add_sub(_: *mut c_void, _: *const c_char, _sub: usize) {
            rec("didAddSubview");
        }
        extern "C-unwind" fn on_resize_subs(_: *mut c_void, _: *const c_char, _w: f64, _h: f64) {
            rec("resizeSubviewsWithOldSize");
        }
        extern "C-unwind" fn on_layout(_: *mut c_void, _: *const c_char) {
            rec("layout");
        }
        extern "C-unwind" fn on_notif_occ(_: *mut c_void, _: *const c_char, _n: usize) {
            rec("notif:occlusion");
        }
        extern "C-unwind" fn on_notif_key(_: *mut c_void, _: *const c_char, _n: usize) {
            rec("notif:becomeKey");
        }
        extern "C-unwind" fn on_notif_frame(_: *mut c_void, _: *const c_char, _n: usize) {
            rec("notif:frameDidChange");
        }
        extern "C-unwind" fn on_del_occ(_: *mut c_void, _: *const c_char, _n: usize) {
            rec("delegate:windowDidChangeOcclusionState");
        }
        extern "C-unwind" fn on_del_key(_: *mut c_void, _: *const c_char, _n: usize) {
            rec("delegate:windowDidBecomeKey");
        }

        let ns_view_cls = syms["_OBJC_CLASS_$_NSView"] as *const ObjcClass;
        let sub_cname = CString::new("ObuntuTrackedView").unwrap();
        let sub_cls = objc_allocateClassPair(ns_view_cls, sub_cname.as_ptr(), 0);
        class_addMethod(sub_cls, intern_sel("viewWillMoveToSuperview:"), on_will_move_sv as *const c_void, std::ptr::null());
        class_addMethod(sub_cls, intern_sel("viewWillMoveToWindow:"), on_will_move_win as *const c_void, std::ptr::null());
        class_addMethod(sub_cls, intern_sel("viewDidMoveToSuperview"), on_did_move_sv as *const c_void, std::ptr::null());
        class_addMethod(sub_cls, intern_sel("viewDidMoveToWindow"), on_did_move_win as *const c_void, std::ptr::null());
        class_addMethod(sub_cls, intern_sel("didAddSubview:"), on_did_add_sub as *const c_void, std::ptr::null());
        class_addMethod(sub_cls, intern_sel("resizeSubviewsWithOldSize:"), on_resize_subs as *const c_void, std::ptr::null());
        class_addMethod(sub_cls, intern_sel("layout"), on_layout as *const c_void, std::ptr::null());
        objc_registerClassPair(sub_cls);

        let obs_cname = CString::new("ObuntuNotifObserver").unwrap();
        let obs_cls = objc_allocateClassPair(std::ptr::null(), obs_cname.as_ptr(), 0);
        class_addMethod(obs_cls, intern_sel("onOcc:"), on_notif_occ as *const c_void, std::ptr::null());
        class_addMethod(obs_cls, intern_sel("onKey:"), on_notif_key as *const c_void, std::ptr::null());
        class_addMethod(obs_cls, intern_sel("onFrame:"), on_notif_frame as *const c_void, std::ptr::null());
        class_addMethod(obs_cls, intern_sel("windowDidChangeOcclusionState:"), on_del_occ as *const c_void, std::ptr::null());
        class_addMethod(obs_cls, intern_sel("windowDidBecomeKey:"), on_del_key as *const c_void, std::ptr::null());
        objc_registerClassPair(obs_cls);
        let observer = objc_alloc_init(obs_cls);

        // Register NSNotificationCenter observers
        let nc_cls = obuntu_abi_objc::runtime::objc_getClass(b"NSNotificationCenter\0".as_ptr() as *const c_char);
        let nc = objc_msgSend(nc_cls as *mut c_void, intern_sel("defaultCenter"), 0, 0, 0, 0);
        let add_obs = intern_sel("addObserver:selector:name:object:");

        let win = create_window("Occlusion & Lifecycle Test", 800, 600);
        objc_msgSend(win, intern_sel("setDelegate:"), observer as usize, 0, 0, 0);
        objc_msgSend(nc, add_obs, observer as usize, intern_sel("onOcc:") as usize, nsstring_from_str("NSWindowDidChangeOcclusionStateNotification") as usize, win as usize);
        objc_msgSend(nc, add_obs, observer as usize, intern_sel("onKey:") as usize, nsstring_from_str("NSWindowDidBecomeKeyNotification") as usize, win as usize);

        // Initially not visible -> occlusionState == 0
        assert_eq!(objc_msgSend(win, intern_sel("occlusionState"), 0, 0, 0, 0) as usize, 0);
        assert_eq!(objc_msgSend(win, intern_sel("isMiniaturized"), 0, 0, 0, 0) as usize, 0);
        assert_eq!(objc_msgSend(win, intern_sel("isOnActiveSpace"), 0, 0, 0, 0) as usize, 1);
        assert!(!objc_msgSend(win, intern_sel("screen"), 0, 0, 0, 0).is_null());
        assert!(!objc_msgSend(win, intern_sel("colorSpace"), 0, 0, 0, 0).is_null());

        // setContentView: triggers viewWillMoveToWindow: -> viewDidMoveToWindow
        take_events();
        let content = objc_alloc_init(sub_cls);
        objc_msgSend(win, intern_sel("setContentView:"), content as usize, 0, 0, 0);
        assert_eq!(objc_msgSend(content, intern_sel("window"), 0, 0, 0, 0), win);
        let content_ev = take_events();
        // The view takes the window's size before it is told it has arrived.
        assert_eq!(content_ev, vec!["willMoveToWindow:nonnil", "resizeSubviewsWithOldSize", "layout", "didMoveToWindow:nonnil"]);

        // addSubview: triggers exact Apple callback order
        let child = objc_alloc_init(sub_cls);
        objc_msgSend(content, intern_sel("addSubview:"), child as usize, 0, 0, 0);
        assert_eq!(objc_msgSend(child, intern_sel("window"), 0, 0, 0, 0), win);
        assert_eq!(objc_msgSend(child, intern_sel("superview"), 0, 0, 0, 0), content);
        assert_eq!(objc_msgSend(child, intern_sel("isHiddenOrHasHiddenAncestor"), 0, 0, 0, 0) as usize, 0);
        let sub_ev = take_events();
        assert_eq!(
            sub_ev,
            vec![
                "willMoveToSuperview:nonnil",
                "willMoveToWindow:nonnil",
                "didMoveToSuperview",
                "didMoveToWindow:nonnil",
                "didAddSubview",
            ]
        );

        // setFrameSize: posts NSViewFrameDidChangeNotification + resizeSubviewsWithOldSize: + layout
        objc_msgSend(nc, add_obs, observer as usize, intern_sel("onFrame:") as usize, nsstring_from_str("NSViewFrameDidChangeNotification") as usize, child as usize);
        let set_sz_sel = intern_sel("setFrameSize:");
        let set_sz_imp: extern "C-unwind" fn(*mut c_void, *const c_char, f64, f64) =
            unsafe { std::mem::transmute(class_getMethodImplementation(object_getClass(child as *const c_void), set_sz_sel)) };
        set_sz_imp(child, set_sz_sel, 320.0, 240.0);
        let resize_ev = take_events();
        assert!(resize_ev.contains(&"notif:frameDidChange".to_owned()));
        assert!(resize_ev.contains(&"resizeSubviewsWithOldSize".to_owned()));
        assert!(resize_ev.contains(&"layout".to_owned()));

        // removeFromSuperview triggers viewWillMoveToWindow:nil -> viewDidMoveToWindow
        objc_msgSend(child, intern_sel("removeFromSuperview"), 0, 0, 0, 0);
        assert!(objc_msgSend(child, intern_sel("window"), 0, 0, 0, 0).is_null());
        let rem_ev = take_events();
        assert!(rem_ev.contains(&"willMoveToWindow:nil".to_owned()));
        assert!(rem_ev.contains(&"didMoveToWindow:nil".to_owned()));

        // makeKeyAndOrderFront: sets occlusionState is visible and posts occlusion + becomeKey notifications & delegate callbacks
        objc_msgSend(win, intern_sel("makeKeyAndOrderFront:"), 0, 0, 0, 0);
        assert_eq!(objc_msgSend(win, intern_sel("occlusionState"), 0, 0, 0, 0) as usize & 2, 2);
        assert_eq!(objc_msgSend(win, intern_sel("isKeyWindow"), 0, 0, 0, 0) as usize, 1);
        assert_eq!(objc_msgSend(win, intern_sel("isMainWindow"), 0, 0, 0, 0) as usize, 1);
        let show_ev = take_events();
        assert!(show_ev.contains(&"notif:occlusion".to_owned()), "missing occlusion notif: {show_ev:?}");
        assert!(show_ev.contains(&"notif:becomeKey".to_owned()), "missing becomeKey notif: {show_ev:?}");
        assert!(show_ev.contains(&"delegate:windowDidChangeOcclusionState".to_owned()), "missing delegate occlusion: {show_ev:?}");
        assert!(show_ev.contains(&"delegate:windowDidBecomeKey".to_owned()), "missing delegate becomeKey: {show_ev:?}");

        // NSApplication occlusionState is visible + windows/keyWindow/mainWindow
        let app = shared_application();
        objc_msgSend(app, intern_sel("activateIgnoringOtherApps:"), 1, 0, 0, 0);
        assert_eq!(objc_msgSend(app, intern_sel("occlusionState"), 0, 0, 0, 0) as usize & 2, 2);
        assert_eq!(objc_msgSend(app, intern_sel("isActive"), 0, 0, 0, 0) as usize, 1);
        let wins_arr = objc_msgSend(app, intern_sel("windows"), 0, 0, 0, 0);
        assert!(objc_msgSend(wins_arr, intern_sel("count"), 0, 0, 0, 0) as usize >= 1);
        let ord_arr = objc_msgSend(app, intern_sel("orderedWindows"), 0, 0, 0, 0);
        assert!(objc_msgSend(ord_arr, intern_sel("count"), 0, 0, 0, 0) as usize >= 1);

        // miniaturize: -> occlusionState == 0, deminiaturize: -> occlusionState is visible
        objc_msgSend(win, intern_sel("miniaturize:"), 0, 0, 0, 0);
        assert_eq!(objc_msgSend(win, intern_sel("occlusionState"), 0, 0, 0, 0) as usize, 0);
        assert_eq!(objc_msgSend(win, intern_sel("isMiniaturized"), 0, 0, 0, 0) as usize, 1);
        objc_msgSend(win, intern_sel("deminiaturize:"), 0, 0, 0, 0);
        assert_eq!(objc_msgSend(win, intern_sel("occlusionState"), 0, 0, 0, 0) as usize & 2, 2);

        objc_msgSend(nc, intern_sel("removeObserver:"), observer as usize, 0, 0, 0);
        objc_msgSend(win, intern_sel("close"), 0, 0, 0, 0);
    }

    #[test]
    fn appkit_screen_device_description_appearance_block_and_workspace_accessibility_work() {
        use obuntu_abi_foundation::strings::{nsstring_from_str, nsstring_to_string};
        use obuntu_abi_foundation::values::{nsnumber_to_val, NumberVal};
        use obuntu_abi_objc::runtime::{class_getMethodImplementation, object_getClass};
        use std::sync::atomic::{AtomicUsize, Ordering};

        let mut syms = HashMap::new();
        register_symbols(&mut syms);

        // 1. NSScreen deviceDescription, colorSpace, refresh intervals, FPS, EDR, localizedName
        let scr_cls = syms["_OBJC_CLASS_$_NSScreen"] as *mut c_void;
        let main_scr = objc_msgSend(scr_cls, intern_sel("mainScreen"), 0, 0, 0, 0);
        assert!(!main_scr.is_null());

        let desc = objc_msgSend(main_scr, intern_sel("deviceDescription"), 0, 0, 0, 0);
        assert!(!desc.is_null());
        let scr_num = objc_msgSend(
            desc,
            intern_sel("objectForKey:"),
            nsstring_from_str("NSScreenNumber") as usize,
            0, 0, 0,
        );
        assert!(matches!(nsnumber_to_val(scr_num), Some(NumberVal::Int(1))));
        let cs_name = objc_msgSend(
            desc,
            intern_sel("objectForKey:"),
            nsstring_from_str("NSDeviceColorSpaceName") as usize,
            0, 0, 0,
        );
        assert_eq!(nsstring_to_string(cs_name).as_deref(), Some("NSCalibratedRGBColorSpace"));
        let bps = objc_msgSend(
            desc,
            intern_sel("objectForKey:"),
            nsstring_from_str("NSDeviceBitsPerSample") as usize,
            0, 0, 0,
        );
        assert!(matches!(nsnumber_to_val(bps), Some(NumberVal::Int(8))));
        let is_scr = objc_msgSend(
            desc,
            intern_sel("objectForKey:"),
            nsstring_from_str("NSDeviceIsScreen") as usize,
            0, 0, 0,
        );
        assert_eq!(nsstring_to_string(is_scr).as_deref(), Some("YES"));

        assert!(!objc_msgSend(main_scr, intern_sel("colorSpace"), 0, 0, 0, 0).is_null());
        assert_eq!(objc_msgSend(main_scr, intern_sel("maximumFramesPerSecond"), 0, 0, 0, 0) as isize, 60);
        let main = obuntu_bridge_wayland::main_display();
        let screen_name = if main.is_built_in() { "Built-in Display".to_string() } else { main.description };
        assert_eq!(
            nsstring_to_string(objc_msgSend(main_scr, intern_sel("localizedName"), 0, 0, 0, 0)).as_deref(),
            Some(screen_name.as_str())
        );

        let scr_inst_cls = object_getClass(main_scr as *const c_void);
        let get_scr_f64 = |sel_name: &str| -> f64 {
            let sel = intern_sel(sel_name);
            let imp: extern "C-unwind" fn(*mut c_void, *const c_char) -> f64 =
                unsafe { std::mem::transmute(class_getMethodImplementation(scr_inst_cls, sel)) };
            imp(main_scr, sel)
        };
        assert!(get_scr_f64("minimumRefreshInterval") > 0.0);
        assert!((get_scr_f64("maximumRefreshInterval") - (1.0 / 60.0)).abs() < 1e-4);
        assert!((get_scr_f64("displayUpdateGranularity") - (1.0 / 60.0)).abs() < 1e-4);
        assert_eq!(get_scr_f64("maximumPotentialExtendedDynamicRangeColorComponentValue"), 1.0);
        assert_eq!(get_scr_f64("maximumExtendedDynamicRangeColorComponentValue"), 1.0);
        assert_eq!(get_scr_f64("maximumReferenceExtendedDynamicRangeColorComponentValue"), 1.0);

        // 2. NSAppearance performAsCurrentDrawingAppearance: invokes Apple Block & restores appearance
        #[repr(C)]
        struct TestBlock {
            isa: *const c_void,
            flags: i32,
            reserved: i32,
            invoke: extern "C" fn(*mut c_void),
        }
        static BLOCK_CALLS: AtomicUsize = AtomicUsize::new(0);
        static SEEN_INSIDE: AtomicUsize = AtomicUsize::new(0);
        extern "C" fn test_block_invoke(_blk: *mut c_void) {
            BLOCK_CALLS.fetch_add(1, Ordering::Relaxed);
            let cls = obuntu_abi_objc::runtime::objc_getClass(b"NSAppearance\0".as_ptr() as *const c_char);
            let cur = objc_msgSend(cls as *mut c_void, intern_sel("currentAppearance"), 0, 0, 0, 0);
            SEEN_INSIDE.store(cur as usize, Ordering::Release);
        }

        let ap_cls = syms["_OBJC_CLASS_$_NSAppearance"] as *mut c_void;
        let before = objc_msgSend(ap_cls, intern_sel("currentAppearance"), 0, 0, 0, 0);
        let aqua = objc_msgSend(ap_cls, intern_sel("appearanceNamed:"), nsstring_from_str("NSAppearanceNameAqua") as usize, 0, 0, 0);
        let mut blk = TestBlock {
            isa: std::ptr::null(),
            flags: 0,
            reserved: 0,
            invoke: test_block_invoke,
        };
        objc_msgSend(
            aqua,
            intern_sel("performAsCurrentDrawingAppearance:"),
            &mut blk as *mut TestBlock as usize,
            0, 0, 0,
        );
        assert_eq!(BLOCK_CALLS.load(Ordering::Relaxed), 1);
        assert_eq!(SEEN_INSIDE.load(Ordering::Acquire), aqua as usize);
        assert_eq!(objc_msgSend(ap_cls, intern_sel("currentAppearance"), 0, 0, 0, 0), before);

        // effectiveAppearance on NSApplication, NSWindow, NSView + setAppearance:/appearance on NSApplication
        let app = shared_application();
        assert!(!objc_msgSend(app, intern_sel("effectiveAppearance"), 0, 0, 0, 0).is_null());
        objc_msgSend(app, intern_sel("setAppearance:"), aqua as usize, 0, 0, 0);
        assert_eq!(objc_msgSend(app, intern_sel("appearance"), 0, 0, 0, 0), aqua);
        assert_eq!(objc_msgSend(app, intern_sel("effectiveAppearance"), 0, 0, 0, 0), aqua);
        objc_msgSend(app, intern_sel("setAppearance:"), 0, 0, 0, 0);

        let win = create_window("Appearance Test", 320, 240);
        assert!(!objc_msgSend(win, intern_sel("effectiveAppearance"), 0, 0, 0, 0).is_null());
        let content = objc_msgSend(win, intern_sel("contentView"), 0, 0, 0, 0);
        assert!(!objc_msgSend(content, intern_sel("effectiveAppearance"), 0, 0, 0, 0).is_null());
        objc_msgSend(win, intern_sel("close"), 0, 0, 0, 0);

        // 3. NSWorkspace says what this person needs of the screen: nothing, in a test
        let ws = objc_msgSend(syms["_OBJC_CLASS_$_NSWorkspace"] as *mut c_void, intern_sel("sharedWorkspace"), 0, 0, 0, 0);
        for sel in [
            "accessibilityDisplayShouldIncreaseContrast",
            "accessibilityDisplayShouldReduceTransparency",
            "accessibilityDisplayShouldInvertColors",
            "accessibilityDisplayShouldDifferentiateWithoutColor",
            "accessibilityDisplayShouldReduceMotion",
        ] {
            assert_eq!(objc_msgSend(ws, intern_sel(sel), 0, 0, 0, 0) as usize & 0xff, 0, "{sel}");
        }
    }

    #[test]
    fn appkit_semantic_colors_menu_items_window_props_monitors_and_bitmap_context_work() {
        use obuntu_abi_foundation::strings::{nsstring_from_str, nsstring_to_string};
        use obuntu_abi_objc::runtime::{
            class_createInstance, class_getMethodImplementation, objc_alloc_init, object_getClass,
        };

        let mut syms = HashMap::new();
        register_symbols(&mut syms);

        // 1. All semantic & system NSColor getters return non-nil valid colors
        let col_cls = syms["_OBJC_CLASS_$_NSColor"] as *mut c_void;
        for sel in [
            "disabledControlTextColor", "controlTextColor", "selectedControlTextColor",
            "selectedTextColor", "selectedTextBackgroundColor", "selectedContentBackgroundColor",
            "unemphasizedSelectedContentBackgroundColor", "unemphasizedSelectedTextBackgroundColor",
            "unemphasizedSelectedTextColor", "controlAccentColor", "controlBackgroundColor",
            "controlColor", "selectedControlColor", "windowBackgroundColor", "windowFrameTextColor",
            "underPageBackgroundColor", "textBackgroundColor", "textColor", "placeholderTextColor",
            "labelColor", "secondaryLabelColor", "tertiaryLabelColor", "quaternaryLabelColor",
            "linkColor", "separatorColor", "gridColor", "headerTextColor", "headerColor",
            "findHighlightColor", "selectedMenuItemTextColor", "selectedMenuItemColor",
            "scrollBarColor", "knobColor", "selectedKnobColor", "shadowColor", "highlightColor",
            "scrubberTexturedBackgroundColor",
            "systemRedColor", "systemGreenColor", "systemBlueColor", "systemOrangeColor",
            "systemYellowColor", "systemBrownColor", "systemPinkColor", "systemPurpleColor",
            "systemTealColor", "systemIndigoColor", "systemMintColor", "systemCyanColor",
            "systemGrayColor",
        ] {
            let c = objc_msgSend(col_cls, intern_sel(sel), 0, 0, 0, 0);
            assert!(!c.is_null(), "[NSColor {sel}] returned nil");
        }
        let alt = objc_msgSend(col_cls, intern_sel("alternatingContentBackgroundColors"), 0, 0, 0, 0);
        assert_eq!(objc_msgSend(alt, intern_sel("count"), 0, 0, 0, 0) as usize, 2);
        let cat = objc_msgSend(
            col_cls,
            intern_sel("colorWithCatalogName:colorName:"),
            nsstring_from_str("System") as usize,
            nsstring_from_str("disabledControlTextColor") as usize,
            0, 0,
        );
        assert!(!cat.is_null());

        // NSColor component accessors & blending (f64 in xmm0)
        let c1 = make_color(0.2, 0.4, 0.6, 0.8);
        let c_inst_cls = object_getClass(c1 as *const c_void);
        let get_f64 = |obj: *mut c_void, sel_name: &str| -> f64 {
            let sel = intern_sel(sel_name);
            let imp: extern "C-unwind" fn(*mut c_void, *const c_char) -> f64 =
                unsafe { std::mem::transmute(class_getMethodImplementation(c_inst_cls, sel)) };
            imp(obj, sel)
        };
        assert!((get_f64(c1, "redComponent") - 0.2).abs() < 1e-5);
        assert!((get_f64(c1, "greenComponent") - 0.4).abs() < 1e-5);
        assert!((get_f64(c1, "blueComponent") - 0.6).abs() < 1e-5);
        assert!((get_f64(c1, "alphaComponent") - 0.8).abs() < 1e-5);

        let with_alpha_sel = intern_sel("colorWithAlphaComponent:");
        let with_alpha_imp: extern "C-unwind" fn(*mut c_void, *const c_char, f64) -> *mut c_void =
            unsafe { std::mem::transmute(class_getMethodImplementation(c_inst_cls, with_alpha_sel)) };
        let c_half = with_alpha_imp(c1, with_alpha_sel, 0.5);
        assert!((get_f64(c_half, "alphaComponent") - 0.5).abs() < 1e-5);

        let c2 = make_color(1.0, 1.0, 1.0, 1.0);
        let blend_sel = intern_sel("blendedColorWithFraction:ofColor:");
        let blend_imp: extern "C-unwind" fn(*mut c_void, *const c_char, f64, *mut c_void) -> *mut c_void =
            unsafe { std::mem::transmute(class_getMethodImplementation(c_inst_cls, blend_sel)) };
        let mid = blend_imp(c1, blend_sel, 0.5, c2);
        assert!((get_f64(mid, "redComponent") - 0.6).abs() < 1e-5);
        assert!(!objc_msgSend(c1, intern_sel("colorSpace"), 0, 0, 0, 0).is_null());
        assert_eq!(
            nsstring_to_string(objc_msgSend(c1, intern_sel("colorSpaceName"), 0, 0, 0, 0)).as_deref(),
            Some("NSCalibratedRGBColorSpace")
        );
        assert_eq!(objc_msgSend(c1, intern_sel("colorUsingType:"), 0, 0, 0, 0), c1);
        assert!(!objc_msgSend(c1, intern_sel("CGColor"), 0, 0, 0, 0).is_null());

        // 2. NSMenu & NSMenuItem
        let menu = objc_alloc_init(syms["_OBJC_CLASS_$_NSMenu"] as *const ObjcClass);
        objc_msgSend(menu, intern_sel("setDelegate:"), menu as usize, 0, 0, 0);
        assert_eq!(objc_msgSend(menu, intern_sel("delegate"), 0, 0, 0, 0), menu);

        let mi_cls = syms["_OBJC_CLASS_$_NSMenuItem"] as *mut c_void;
        let sep = objc_msgSend(mi_cls, intern_sel("separatorItem"), 0, 0, 0, 0);
        assert_eq!(objc_msgSend(sep, intern_sel("isSeparatorItem"), 0, 0, 0, 0) as usize, 1);
        let hdr = objc_msgSend(mi_cls, intern_sel("sectionHeaderWithTitle:"), nsstring_from_str("Section") as usize, 0, 0, 0);
        assert_eq!(nsstring_to_string(objc_msgSend(hdr, intern_sel("title"), 0, 0, 0, 0)).as_deref(), Some("Section"));

        let raw_mi = class_createInstance(mi_cls as *const ObjcClass, 0);
        let act_sel = intern_sel("doThing:");
        let mi = objc_msgSend(
            raw_mi,
            intern_sel("initWithTitle:action:keyEquivalent:"),
            nsstring_from_str("Open") as usize,
            act_sel as usize,
            nsstring_from_str("o") as usize,
            0,
        );
        assert_eq!(nsstring_to_string(objc_msgSend(mi, intern_sel("title"), 0, 0, 0, 0)).as_deref(), Some("Open"));
        assert_eq!(objc_msgSend(mi, intern_sel("action"), 0, 0, 0, 0) as usize, act_sel as usize);
        assert_eq!(nsstring_to_string(objc_msgSend(mi, intern_sel("keyEquivalent"), 0, 0, 0, 0)).as_deref(), Some("o"));
        objc_msgSend(mi, intern_sel("setEnabled:"), 0, 0, 0, 0);
        assert_eq!(objc_msgSend(mi, intern_sel("isEnabled"), 0, 0, 0, 0) as usize, 0);
        objc_msgSend(mi, intern_sel("setState:"), 1, 0, 0, 0);
        assert_eq!(objc_msgSend(mi, intern_sel("state"), 0, 0, 0, 0) as isize, 1);
        objc_msgSend(mi, intern_sel("setTag:"), 42, 0, 0, 0);
        assert_eq!(objc_msgSend(mi, intern_sel("tag"), 0, 0, 0, 0) as isize, 42);
        objc_msgSend(mi, intern_sel("setSubmenu:"), menu as usize, 0, 0, 0);
        assert_eq!(objc_msgSend(mi, intern_sel("submenu"), 0, 0, 0, 0), menu);
        objc_msgSend(mi, intern_sel("setTarget:"), menu as usize, 0, 0, 0);
        assert_eq!(objc_msgSend(mi, intern_sel("target"), 0, 0, 0, 0), menu);
        objc_msgSend(mi, intern_sel("setRepresentedObject:"), menu as usize, 0, 0, 0);
        assert_eq!(objc_msgSend(mi, intern_sel("representedObject"), 0, 0, 0, 0), menu);
        objc_msgSend(mi, intern_sel("setKeyEquivalentModifierMask:"), 0x180000, 0, 0, 0);
        assert_eq!(objc_msgSend(mi, intern_sel("keyEquivalentModifierMask"), 0, 0, 0, 0) as usize, 0x180000);

        // 3. NSWindow properties
        let win = create_window("Props Test", 400, 300);
        objc_msgSend(win, intern_sel("setTabbingMode:"), 2, 0, 0, 0);
        assert_eq!(objc_msgSend(win, intern_sel("tabbingMode"), 0, 0, 0, 0) as isize, 2);
        objc_msgSend(win, intern_sel("disableSnapshotRestoration"), 0, 0, 0, 0);
        assert_eq!(objc_msgSend(win, intern_sel("isRestorable"), 0, 0, 0, 0) as usize, 0);
        objc_msgSend(win, intern_sel("setReleasedWhenClosed:"), 1, 0, 0, 0);
        assert_eq!(objc_msgSend(win, intern_sel("isReleasedWhenClosed"), 0, 0, 0, 0) as usize, 1);
        objc_msgSend(win, intern_sel("setMovable:"), 0, 0, 0, 0);
        assert_eq!(objc_msgSend(win, intern_sel("isMovable"), 0, 0, 0, 0) as usize, 0);
        objc_msgSend(win, intern_sel("close"), 0, 0, 0, 0);

        // 4. NSWorkspace URL lookup + NSEvent monitor + NSGraphicsContext bitmap rep + getPixel:atX:y:
        let ws = objc_msgSend(syms["_OBJC_CLASS_$_NSWorkspace"] as *mut c_void, intern_sel("sharedWorkspace"), 0, 0, 0, 0);
        assert!(objc_msgSend(ws, intern_sel("URLForApplicationWithBundleIdentifier:"), nsstring_from_str("com.unknown.app") as usize, 0, 0, 0).is_null());
        assert!(objc_msgSend(ws, intern_sel("URLForApplicationToOpenURL:"), 0, 0, 0, 0).is_null());

        let ev_cls = syms["_OBJC_CLASS_$_NSEvent"] as *mut c_void;
        let handler = obuntu_abi_objc::blocks::host_block(1, |_| {});
        let tok = objc_msgSend(ev_cls, intern_sel("addLocalMonitorForEventsMatchingMask:handler:"), 0xff, handler as usize, 0, 0);
        obuntu_abi_objc::blocks::block_release(handler);
        assert!(!tok.is_null());
        objc_msgSend(ev_cls, intern_sel("removeMonitor:"), tok as usize, 0, 0, 0);

        let rep_cls = syms["_OBJC_CLASS_$_NSBitmapImageRep"] as *const ObjcClass;
        let rep = objc_alloc_init(rep_cls);
        let mut px = [0usize; 4];
        objc_msgSend(rep, intern_sel("getPixel:atX:y:"), px.as_mut_ptr() as usize, 0, 0, 0);
        assert_eq!(px, [0, 0, 0, 0]);
        let gfx_cls = syms["_OBJC_CLASS_$_NSGraphicsContext"] as *mut c_void;
        let bctx = objc_msgSend(gfx_cls, intern_sel("graphicsContextWithBitmapImageRep:"), rep as usize, 0, 0, 0);
        assert!(!bctx.is_null());
        assert!(!objc_msgSend(bctx, intern_sel("CGContext"), 0, 0, 0, 0).is_null());
    }

    #[test]
    fn appkit_view_geometry_convert_sort_autoresizing_window_buttons_and_dock_tile_work() {
        use obuntu_abi_foundation::collections::nsarray_from_vec;
        use obuntu_abi_foundation::strings::{nsstring_from_str, nsstring_to_string};
        use obuntu_abi_objc::runtime::{class_getMethodImplementation, objc_alloc_init, object_getClass};
        use obuntu_bridge_cg::{CGPoint, CGSize};

        let mut syms = HashMap::new();
        register_symbols(&mut syms);

        // 1. Nested view geometry: convertRect:toView:, convertRect:fromView:, convertPoint:toView:/fromView:
        let win = create_window("Geom Test", 800, 600);
        let content = objc_msgSend(win, intern_sel("contentView"), 0, 0, 0, 0);
        let view_cls = syms["_OBJC_CLASS_$_NSView"] as *const ObjcClass;
        let parent = objc_alloc_init(view_cls);
        set_view_frame(parent, CGRect::new(50.0, 40.0, 300.0, 200.0));
        view_add_subview(content, parent);

        let child = objc_alloc_init(view_cls);
        set_view_frame(child, CGRect::new(10.0, 20.0, 120.0, 80.0));
        // NSViewWidthSizable (2) | NSViewHeightSizable (16)
        objc_msgSend(child, intern_sel("setAutoresizingMask:"), 2 | 16, 0, 0, 0);
        assert_eq!(objc_msgSend(child, intern_sel("autoresizingMask"), 0, 0, 0, 0) as usize, 18);
        view_add_subview(parent, child);

        let v_inst_cls = object_getClass(child as *const c_void);
        let conv_to_sel = intern_sel("convertRect:toView:");
        let conv_from_sel = intern_sel("convertRect:fromView:");
        let conv_to_imp: extern "C-unwind" fn(*mut c_void, *const c_char, CGRect, *mut c_void) -> CGRect =
            unsafe { std::mem::transmute(class_getMethodImplementation(v_inst_cls, conv_to_sel)) };
        let conv_from_imp: extern "C-unwind" fn(*mut c_void, *const c_char, CGRect, *mut c_void) -> CGRect =
            unsafe { std::mem::transmute(class_getMethodImplementation(v_inst_cls, conv_from_sel)) };

        let win_rect = conv_to_imp(child, conv_to_sel, CGRect::new(0.0, 0.0, 120.0, 80.0), std::ptr::null_mut());
        assert_eq!(win_rect, CGRect::new(60.0, 60.0, 120.0, 80.0));
        let rel_rect = conv_to_imp(child, conv_to_sel, CGRect::new(0.0, 0.0, 120.0, 80.0), parent);
        assert_eq!(rel_rect, CGRect::new(10.0, 20.0, 120.0, 80.0));
        let back_rect = conv_from_imp(child, conv_from_sel, win_rect, std::ptr::null_mut());
        assert_eq!(back_rect, CGRect::new(0.0, 0.0, 120.0, 80.0));

        let pt_to_sel = intern_sel("convertPoint:toView:");
        let pt_from_sel = intern_sel("convertPoint:fromView:");
        let pt_to_imp: extern "C-unwind" fn(*mut c_void, *const c_char, CGPoint, *mut c_void) -> CGPoint =
            unsafe { std::mem::transmute(class_getMethodImplementation(v_inst_cls, pt_to_sel)) };
        let pt_from_imp: extern "C-unwind" fn(*mut c_void, *const c_char, CGPoint, *mut c_void) -> CGPoint =
            unsafe { std::mem::transmute(class_getMethodImplementation(v_inst_cls, pt_from_sel)) };
        let win_pt = pt_to_imp(child, pt_to_sel, CGPoint { x: 5.0, y: 7.0 }, std::ptr::null_mut());
        assert_eq!(win_pt, CGPoint { x: 65.0, y: 67.0 });
        assert_eq!(pt_from_imp(child, pt_from_sel, win_pt, std::ptr::null_mut()), CGPoint { x: 5.0, y: 7.0 });

        // Autoresizing mask propagation when parent resizes
        set_view_frame(parent, CGRect::new(50.0, 40.0, 400.0, 250.0));
        let mut child_frame = CGRect::new(0.0, 0.0, 0.0, 0.0);
        obuntu_abi_objc::dispatch::objc_msgSend_stret(
            &mut child_frame as *mut CGRect as *mut c_void,
            child,
            intern_sel("frame"),
            0, 0, 0,
        );
        assert_eq!((child_frame.size.width, child_frame.size.height), (220.0, 130.0));

        // sortSubviewsUsingFunction:context: (must not deadlock even when comparator queries view state)
        let child2 = objc_alloc_init(view_cls);
        set_view_frame(child2, CGRect::new(0.0, 0.0, 50.0, 50.0));
        view_add_subview(parent, child2);
        extern "C" fn cmp_by_ptr_desc(a: *mut c_void, b: *mut c_void, _ctx: *mut c_void) -> isize {
            // Query view state inside comparator to verify store() lock is NOT held!
            let _ = objc_msgSend(a, intern_sel("isHidden"), 0, 0, 0, 0);
            if (a as usize) > (b as usize) { -1 } else if (a as usize) < (b as usize) { 1 } else { 0 }
        }
        objc_msgSend(
            parent,
            intern_sel("sortSubviewsUsingFunction:context:"),
            cmp_by_ptr_desc as *const () as usize,
            0, 0, 0,
        );
        let sorted = objc_msgSend(parent, intern_sel("subviews"), 0, 0, 0, 0);
        assert_eq!(objc_msgSend(sorted, intern_sel("count"), 0, 0, 0, 0) as usize, 2);
        let first = objc_msgSend(sorted, intern_sel("objectAtIndex:"), 0, 0, 0, 0) as usize;
        let second = objc_msgSend(sorted, intern_sel("objectAtIndex:"), 1, 0, 0, 0) as usize;
        assert!(first >= second);

        // Tracking areas, clipsToBounds, dragged types, nextKeyView, allowedTouchTypes
        objc_msgSend(parent, intern_sel("setClipsToBounds:"), 1, 0, 0, 0);
        assert_eq!(objc_msgSend(parent, intern_sel("clipsToBounds"), 0, 0, 0, 0) as usize, 1);
        let ta = objc_alloc_init(syms["_OBJC_CLASS_$_NSTrackingArea"] as *const ObjcClass);
        objc_msgSend(parent, intern_sel("addTrackingArea:"), ta as usize, 0, 0, 0);
        assert_eq!(objc_msgSend(objc_msgSend(parent, intern_sel("trackingAreas"), 0, 0, 0, 0), intern_sel("count"), 0, 0, 0, 0) as usize, 1);
        objc_msgSend(parent, intern_sel("removeTrackingArea:"), ta as usize, 0, 0, 0);
        assert_eq!(objc_msgSend(objc_msgSend(parent, intern_sel("trackingAreas"), 0, 0, 0, 0), intern_sel("count"), 0, 0, 0, 0) as usize, 0);
        let drag_types = nsarray_from_vec(vec![nsstring_from_str("public.file-url")]);
        objc_msgSend(parent, intern_sel("registerForDraggedTypes:"), drag_types as usize, 0, 0, 0);
        objc_msgSend(parent, intern_sel("unregisterDraggedTypes"), 0, 0, 0, 0);
        objc_msgSend(parent, intern_sel("setNextKeyView:"), child as usize, 0, 0, 0);
        assert_eq!(objc_msgSend(parent, intern_sel("nextKeyView"), 0, 0, 0, 0), child);
        objc_msgSend(parent, intern_sel("setAllowedTouchTypes:"), 3, 0, 0, 0);
        assert_eq!(objc_msgSend(parent, intern_sel("allowedTouchTypes"), 0, 0, 0, 0) as usize, 3);

        // 2. NSWindow firstResponder, standardWindowButton:, min/max size, titlebar, level
        assert_eq!(objc_msgSend(win, intern_sel("makeFirstResponder:"), child as usize, 0, 0, 0) as usize, 1);
        assert_eq!(objc_msgSend(win, intern_sel("firstResponder"), 0, 0, 0, 0), child);
        let close_btn = objc_msgSend(win, intern_sel("standardWindowButton:"), 0, 0, 0, 0);
        assert!(!close_btn.is_null());
        assert_eq!(objc_msgSend(win, intern_sel("standardWindowButton:"), 0, 0, 0, 0), close_btn);

        let w_cls = object_getClass(win as *const c_void);
        let set_min_imp: extern "C-unwind" fn(*mut c_void, *const c_char, f64, f64) =
            unsafe { std::mem::transmute(class_getMethodImplementation(w_cls, intern_sel("setContentMinSize:"))) };
        let get_min_imp: extern "C-unwind" fn(*mut c_void, *const c_char) -> CGSize =
            unsafe { std::mem::transmute(class_getMethodImplementation(w_cls, intern_sel("contentMinSize"))) };
        set_min_imp(win, intern_sel("setContentMinSize:"), 320.0, 240.0);
        assert_eq!(get_min_imp(win, intern_sel("contentMinSize")), CGSize { width: 320.0, height: 240.0 });
        assert_eq!(objc_msgSend(win, intern_sel("isZoomed"), 0, 0, 0, 0) as usize, 0);
        objc_msgSend(win, intern_sel("setTitlebarAppearsTransparent:"), 1, 0, 0, 0);
        assert_eq!(objc_msgSend(win, intern_sel("titlebarAppearsTransparent"), 0, 0, 0, 0) as usize, 1);
        objc_msgSend(win, intern_sel("setTitleVisibility:"), 1, 0, 0, 0);
        assert_eq!(objc_msgSend(win, intern_sel("titleVisibility"), 0, 0, 0, 0) as isize, 1);
        objc_msgSend(win, intern_sel("setExcludedFromWindowsMenu:"), 1, 0, 0, 0);
        assert_eq!(objc_msgSend(win, intern_sel("isExcludedFromWindowsMenu"), 0, 0, 0, 0) as usize, 1);
        assert!(objc_msgSend(win, intern_sel("parentWindow"), 0, 0, 0, 0).is_null());
        objc_msgSend(win, intern_sel("setLevel:"), 3, 0, 0, 0);
        assert_eq!(objc_msgSend(win, intern_sel("level"), 0, 0, 0, 0) as isize, 3);
        objc_msgSend(win, intern_sel("close"), 0, 0, 0, 0);

        // 3. NSApplication dockTile & touchBar
        let app = shared_application();
        let dt = objc_msgSend(app, intern_sel("dockTile"), 0, 0, 0, 0);
        assert!(!dt.is_null());
        objc_msgSend(dt, intern_sel("setBadgeLabel:"), nsstring_from_str("5") as usize, 0, 0, 0);
        assert_eq!(nsstring_to_string(objc_msgSend(dt, intern_sel("badgeLabel"), 0, 0, 0, 0)).as_deref(), Some("5"));
        objc_msgSend(dt, intern_sel("display"), 0, 0, 0, 0);
        objc_msgSend(app, intern_sel("setTouchBar:"), dt as usize, 0, 0, 0);
        assert_eq!(objc_msgSend(app, intern_sel("touchBar"), 0, 0, 0, 0), dt);

        // 4. NSFont toolTipsFontOfSize: & NSBitmapImageRep colorSpace / drawInRect:...
        let font_cls = syms["_OBJC_CLASS_$_NSFont"] as *mut c_void;
        let font_meta = object_getClass(font_cls as *const c_void);
        let tt_sel = intern_sel("toolTipsFontOfSize:");
        let tt_imp: extern "C-unwind" fn(*mut c_void, *const c_char, f64) -> *mut c_void =
            unsafe { std::mem::transmute(class_getMethodImplementation(font_meta, tt_sel)) };
        assert!(!tt_imp(font_cls, tt_sel, 11.0).is_null());

        let rep = objc_alloc_init(syms["_OBJC_CLASS_$_NSBitmapImageRep"] as *const ObjcClass);
        assert!(!objc_msgSend(rep, intern_sel("colorSpace"), 0, 0, 0, 0).is_null());
        let rep_draw_sel = intern_sel("drawInRect:fromRect:operation:fraction:respectFlipped:hints:");
        let rep_draw_imp: extern "C-unwind" fn(*mut c_void, *const c_char, CGRect, CGRect, usize, f64, bool, *mut c_void) -> bool =
            unsafe { std::mem::transmute(class_getMethodImplementation(object_getClass(rep), rep_draw_sel)) };
        let mut ctx = obuntu_bridge_cg::CGContext::new(16, 16);
        let gfx_cls = syms["_OBJC_CLASS_$_NSGraphicsContext"] as *mut c_void;
        let gctx = objc_msgSend(
            gfx_cls,
            intern_sel("graphicsContextWithCGContext:flipped:"),
            &mut ctx as *mut obuntu_bridge_cg::CGContext as usize,
            0,
            0,
            0,
        );
        objc_msgSend(gfx_cls, intern_sel("setCurrentContext:"), gctx as usize, 0, 0, 0);
        assert!(rep_draw_imp(
            rep,
            rep_draw_sel,
            CGRect::new(0.0, 0.0, 16.0, 16.0),
            CGRect::default(),
            2,
            1.0,
            false,
            std::ptr::null_mut(),
        ));
        objc_msgSend(gfx_cls, intern_sel("setCurrentContext:"), 0, 0, 0, 0);
    }

    #[test]
    fn appkit_display_link_and_windows_menu_work() {
        use obuntu_abi_objc::runtime::{class_addMethod, objc_alloc_init, objc_allocateClassPair, objc_registerClassPair};
        use std::sync::atomic::{AtomicUsize, Ordering};

        let mut syms = HashMap::new();
        register_symbols(&mut syms);

        static TICKS: AtomicUsize = AtomicUsize::new(0);
        extern "C-unwind" fn on_vsync(_: *mut c_void, _: *const c_char, _dl: usize, _: usize, _: usize, _: usize) -> *mut c_void {
            TICKS.fetch_add(1, Ordering::Relaxed);
            std::ptr::null_mut()
        }

        let tname = CString::new("ObuntuVSyncTarget").unwrap();
        let tcls = objc_allocateClassPair(std::ptr::null(), tname.as_ptr(), 0);
        let tick_sel = intern_sel("onVSync:");
        class_addMethod(tcls, tick_sel, on_vsync as *const c_void, std::ptr::null());
        objc_registerClassPair(tcls);
        let target = objc_alloc_init(tcls);

        let dl_sel = intern_sel("displayLinkWithTarget:selector:");
        let main_scr = objc_msgSend(syms["_OBJC_CLASS_$_NSScreen"] as *mut c_void, intern_sel("mainScreen"), 0, 0, 0, 0);
        let dl_scr = objc_msgSend(main_scr, dl_sel, target as usize, tick_sel as usize, 0, 0);
        assert!(!dl_scr.is_null(), "[NSScreen.mainScreen displayLinkWithTarget:selector:] returned nil");

        let win = create_window("VSync Test", 400, 300);
        let dl_win = objc_msgSend(win, dl_sel, target as usize, tick_sel as usize, 0, 0);
        assert!(!dl_win.is_null(), "[NSWindow displayLinkWithTarget:selector:] returned nil");

        let content = objc_msgSend(win, intern_sel("contentView"), 0, 0, 0, 0);
        let dl_view = objc_msgSend(content, dl_sel, target as usize, tick_sel as usize, 0, 0);
        assert!(!dl_view.is_null(), "[NSView displayLinkWithTarget:selector:] returned nil");

        // Verify returned CADisplayLink is live and dispatches our target/selector
        assert!(obuntu_bridge_cg::cv_display::cadisplaylink_fire_frame(dl_scr));
        assert_eq!(TICKS.load(Ordering::Relaxed), 1);

        objc_msgSend(dl_scr, intern_sel("invalidate"), 0, 0, 0, 0);
        objc_msgSend(dl_win, intern_sel("invalidate"), 0, 0, 0, 0);
        objc_msgSend(dl_view, intern_sel("invalidate"), 0, 0, 0, 0);
        objc_msgSend(win, intern_sel("close"), 0, 0, 0, 0);

        // NSApplication setWindowsMenu: / windowsMenu
        let app = shared_application();
        let menu = objc_alloc_init(syms["_OBJC_CLASS_$_NSMenu"] as *const ObjcClass);
        objc_msgSend(app, intern_sel("setWindowsMenu:"), menu as usize, 0, 0, 0);
        assert_eq!(objc_msgSend(app, intern_sel("windowsMenu"), 0, 0, 0, 0), menu);
    }

    /// Build a minimal valid binary `NIBArchive` containing a main menu, submenu, items,
    /// control action connector, and outlet connector for deterministic unit testing.
    fn build_synthetic_menu_nib_archive() -> Vec<u8> {
        fn push_varint(buf: &mut Vec<u8>, mut v: usize) {
            loop {
                let b = (v & 0x7f) as u8;
                v >>= 7;
                if v == 0 {
                    buf.push(b | 0x80);
                    break;
                }
                buf.push(b);
            }
        }

        let keys = [
            "NS.bytes",
            "NSTitle",
            "NSName",
            "NSMenuItems",
            "UINibEncoderEmptyKey",
            "NSSubmenu",
            "NSKeyEquiv",
            "NSKeyEquivModMask",
            "NSTag",
            "NSSource",
            "NSLabel",
        ];
        let classes = [
            "NSString",
            "NSMutableArray",
            "NSMenu",
            "NSMenuItem",
            "NSNibControlConnector",
        ];
        // Object layout:
        // 0: NSString("MainMenu")
        // 1: NSString("_NSMainMenu")
        // 2: NSString("File")
        // 3: NSString("Close")
        // 4: NSString("w")
        // 5: NSString("performClose:")
        // 6: NSString("Help")
        // 7: NSString("_NSHelpMenu")
        // 8: NSMenuItem(title="Close", key="w", modMask=1<<20, tag=42)
        // 9: NSMutableArray([8])
        // 10: NSMenu(title="File", items=9)
        // 11: NSMenuItem(title="File", submenu=10)
        // 12: NSMutableArray([])
        // 13: NSMenu(title="Help", name="_NSHelpMenu", items=12)
        // 14: NSMenuItem(title="Help", submenu=13)
        // 15: NSMutableArray([11, 14])
        // 16: NSMenu(title="MainMenu", name="_NSMainMenu", items=15)
        // 17: NSNibControlConnector(source=8, label=5)
        enum EncVal {
            Data(&'static [u8]),
            Int32(i32),
            Obj(u32),
        }
        let mut all_vals: Vec<(usize, EncVal)> = Vec::new();
        let mut all_objs: Vec<(usize, usize, usize)> = Vec::new();
        let mut add_obj = |cls_idx: usize, fields: &[(&str, EncVal)]| {
            let first = all_vals.len();
            for (k, v) in fields {
                let ki = keys.iter().position(|x| x == k).unwrap();
                let cloned = match v {
                    EncVal::Data(b) => EncVal::Data(b),
                    EncVal::Int32(n) => EncVal::Int32(*n),
                    EncVal::Obj(o) => EncVal::Obj(*o),
                };
                all_vals.push((ki, cloned));
            }
            all_objs.push((cls_idx, first, fields.len()));
        };

        add_obj(0, &[("NS.bytes", EncVal::Data(b"MainMenu"))]); // 0
        add_obj(0, &[("NS.bytes", EncVal::Data(b"_NSMainMenu"))]); // 1
        add_obj(0, &[("NS.bytes", EncVal::Data(b"File"))]); // 2
        add_obj(0, &[("NS.bytes", EncVal::Data(b"Close"))]); // 3
        add_obj(0, &[("NS.bytes", EncVal::Data(b"w"))]); // 4
        add_obj(0, &[("NS.bytes", EncVal::Data(b"performClose:"))]); // 5
        add_obj(0, &[("NS.bytes", EncVal::Data(b"Help"))]); // 6
        add_obj(0, &[("NS.bytes", EncVal::Data(b"_NSHelpMenu"))]); // 7
        add_obj(3, &[
            ("NSTitle", EncVal::Obj(3)),
            ("NSKeyEquiv", EncVal::Obj(4)),
            ("NSKeyEquivModMask", EncVal::Int32(1 << 20)),
            ("NSTag", EncVal::Int32(42)),
        ]); // 8
        add_obj(1, &[("UINibEncoderEmptyKey", EncVal::Obj(8))]); // 9
        add_obj(2, &[("NSTitle", EncVal::Obj(2)), ("NSMenuItems", EncVal::Obj(9))]); // 10
        add_obj(3, &[("NSTitle", EncVal::Obj(2)), ("NSSubmenu", EncVal::Obj(10))]); // 11
        add_obj(1, &[]); // 12
        add_obj(2, &[
            ("NSTitle", EncVal::Obj(6)),
            ("NSName", EncVal::Obj(7)),
            ("NSMenuItems", EncVal::Obj(12)),
        ]); // 13
        add_obj(3, &[("NSTitle", EncVal::Obj(6)), ("NSSubmenu", EncVal::Obj(13))]); // 14
        add_obj(1, &[
            ("UINibEncoderEmptyKey", EncVal::Obj(11)),
            ("UINibEncoderEmptyKey", EncVal::Obj(14)),
        ]); // 15
        add_obj(2, &[
            ("NSTitle", EncVal::Obj(0)),
            ("NSName", EncVal::Obj(1)),
            ("NSMenuItems", EncVal::Obj(15)),
        ]); // 16
        add_obj(4, &[("NSSource", EncVal::Obj(8)), ("NSLabel", EncVal::Obj(5))]); // 17

        let mut out = vec![0u8; 50];
        out[0..10].copy_from_slice(b"NIBArchive");
        let obj_off = out.len() as u32;
        for &(ci, fv, vc) in &all_objs {
            push_varint(&mut out, ci);
            push_varint(&mut out, fv);
            push_varint(&mut out, vc);
        }
        let key_off = out.len() as u32;
        for k in &keys {
            push_varint(&mut out, k.len());
            out.extend_from_slice(k.as_bytes());
        }
        let val_off = out.len() as u32;
        for (ki, v) in &all_vals {
            push_varint(&mut out, *ki);
            match v {
                EncVal::Int32(n) => {
                    out.push(2);
                    out.extend_from_slice(&n.to_le_bytes());
                }
                EncVal::Data(b) => {
                    out.push(8);
                    push_varint(&mut out, b.len());
                    out.extend_from_slice(b);
                }
                EncVal::Obj(idx) => {
                    out.push(10);
                    out.extend_from_slice(&idx.to_le_bytes());
                }
            }
        }
        let cls_off = out.len() as u32;
        for c in &classes {
            push_varint(&mut out, c.len() + 1);
            push_varint(&mut out, 0);
            out.extend_from_slice(c.as_bytes());
            out.push(0);
        }

        let header: [u32; 10] = [
            1,
            10,
            all_objs.len() as u32,
            obj_off,
            keys.len() as u32,
            key_off,
            all_vals.len() as u32,
            val_off,
            classes.len() as u32,
            cls_off,
        ];
        for (i, word) in header.iter().enumerate() {
            let o = 10 + i * 4;
            out[o..o + 4].copy_from_slice(&word.to_le_bytes());
        }
        out
    }

    #[test]
    fn appkit_nib_main_menu_and_sketch_nib_and_controls() {
        use obuntu_abi_foundation::strings::{nsstring_from_str, nsstring_to_string};
        use obuntu_abi_foundation::values::nsdata_from_bytes;
        use obuntu_abi_objc::runtime::{class_createInstance, objc_alloc_init};

        let mut syms = HashMap::new();
        register_symbols(&mut syms);
        assert!(syms.contains_key("_OBJC_CLASS_$_NSNib"));

        // 1. Decode synthetic NIBArchive via NSNib initWithNibData:bundle:
        let nib_bytes = build_synthetic_menu_nib_archive();
        let app = shared_application();
        let ns_data = nsdata_from_bytes(&nib_bytes);
        let nib_obj = class_createInstance(syms["_OBJC_CLASS_$_NSNib"] as *const ObjcClass, 0);
        let nib_obj = objc_msgSend(nib_obj, intern_sel("initWithNibData:bundle:"), ns_data as usize, 0, 0, 0);
        assert!(!nib_obj.is_null());
        let mut tlo: *mut c_void = std::ptr::null_mut();
        let ok = objc_msgSend(
            nib_obj,
            intern_sel("instantiateWithOwner:topLevelObjects:"),
            app as usize,
            (&mut tlo as *mut *mut c_void) as usize,
            0,
            0,
        );
        assert_eq!(ok as usize, 1);
        assert!(!tlo.is_null());

        let main_menu = objc_msgSend(app, intern_sel("mainMenu"), 0, 0, 0, 0);
        assert!(!main_menu.is_null());
        assert_eq!(objc_msgSend(main_menu, intern_sel("numberOfItems"), 0, 0, 0, 0) as usize, 2);
        let help_menu = objc_msgSend(app, intern_sel("helpMenu"), 0, 0, 0, 0);
        assert!(!help_menu.is_null());
        let file_item = objc_msgSend(main_menu, intern_sel("itemWithTitle:"), nsstring_from_str("File") as usize, 0, 0, 0);
        assert!(!file_item.is_null());
        assert_eq!(objc_msgSend(file_item, intern_sel("hasSubmenu"), 0, 0, 0, 0) as usize, 1);
        let file_menu = objc_msgSend(file_item, intern_sel("submenu"), 0, 0, 0, 0);
        assert!(!file_menu.is_null());
        let close_item = objc_msgSend(file_menu, intern_sel("itemWithTag:"), 42, 0, 0, 0);
        assert!(!close_item.is_null());
        assert_eq!(nsstring_to_string(objc_msgSend(close_item, intern_sel("title"), 0, 0, 0, 0)).as_deref(), Some("Close"));
        assert_eq!(nsstring_to_string(objc_msgSend(close_item, intern_sel("keyEquivalent"), 0, 0, 0, 0)).as_deref(), Some("w"));
        assert_eq!(objc_msgSend(close_item, intern_sel("keyEquivalentModifierMask"), 0, 0, 0, 0) as usize, 1 << 20);
        assert_eq!(objc_msgSend(close_item, intern_sel("action"), 0, 0, 0, 0), intern_sel("performClose:") as *mut c_void);

        // 2. Test against real Sketch.app MainMenu.nib if present on disk
        let sketch_nib_buf = mac_test_apps_dir().join("Sketch.app/Contents/Resources/Base.lproj/MainMenu.nib");
        let sketch_nib = sketch_nib_buf.as_path();
        if sketch_nib.exists() {
            let loaded = nib::load_nib_from_path(sketch_nib, app)
                .expect("Sketch MainMenu.nib must parse cleanly");
            assert!(!loaded.main_menu.is_null(), "Sketch mainMenu must be decoded");
            let top_arr = objc_msgSend(loaded.main_menu, intern_sel("itemArray"), 0, 0, 0, 0);
            let top_count = objc_msgSend(top_arr, intern_sel("count"), 0, 0, 0, 0) as usize;
            assert!(top_count >= 8, "expected Sketch top-level menus, got {top_count}");
            assert!(!loaded.services_menu.is_null());

            // Walk submenus recursively and verify 1/2/3/4 Cmd shortcuts + actions exist
            fn collect_shortcuts(menu: *mut c_void, cmd_1234: &mut usize, bare_z: &mut usize, actions: &mut usize) {
                let arr = objc_msgSend(menu, intern_sel("itemArray"), 0, 0, 0, 0);
                let count = objc_msgSend(arr, intern_sel("count"), 0, 0, 0, 0) as usize;
                for i in 0..count {
                    let it = objc_msgSend(arr, intern_sel("objectAtIndex:"), i, 0, 0, 0);
                    let ke = obuntu_abi_foundation::strings::nsstring_to_string(
                        objc_msgSend(it, intern_sel("keyEquivalent"), 0, 0, 0, 0),
                    )
                    .unwrap_or_default();
                    let mask = objc_msgSend(it, intern_sel("keyEquivalentModifierMask"), 0, 0, 0, 0) as usize;
                    let act = objc_msgSend(it, intern_sel("action"), 0, 0, 0, 0);
                    if !act.is_null() {
                        *actions += 1;
                    }
                    if matches!(ke.as_str(), "1" | "2" | "3" | "4") && mask == (1 << 20) {
                        *cmd_1234 += 1;
                    }
                    if ke == "z" && mask == 0 {
                        *bare_z += 1;
                    }
                    let sub = objc_msgSend(it, intern_sel("submenu"), 0, 0, 0, 0);
                    if !sub.is_null() {
                        collect_shortcuts(sub, cmd_1234, bare_z, actions);
                    }
                }
            }
            let (mut cmd_1234, mut bare_z, mut actions) = (0, 0, 0);
            collect_shortcuts(loaded.main_menu, &mut cmd_1234, &mut bare_z, &mut actions);
            assert!(cmd_1234 >= 4, "expected >=4 Cmd+1..4 shortcuts in Sketch MainMenu.nib, got {cmd_1234}");
            assert!(bare_z >= 1, "expected bare 'z' shortcut (mask=0) in Sketch MainMenu.nib");
            assert!(actions >= 100, "expected >=100 wired menu actions in Sketch MainMenu.nib, got {actions}");
        }

        // 3. Test new NSMenu selectors
        let m = objc_alloc_init(syms["_OBJC_CLASS_$_NSMenu"] as *const ObjcClass);
        let sub_m = objc_alloc_init(syms["_OBJC_CLASS_$_NSMenu"] as *const ObjcClass);
        let mi1 = objc_msgSend(
            class_createInstance(syms["_OBJC_CLASS_$_NSMenuItem"] as *const ObjcClass, 0),
            intern_sel("initWithTitle:action:keyEquivalent:"),
            nsstring_from_str("Alpha") as usize,
            intern_sel("doAlpha:") as usize,
            nsstring_from_str("a") as usize,
            0,
        );
        objc_msgSend(mi1, intern_sel("setTag:"), 101, 0, 0, 0);
        objc_msgSend(mi1, intern_sel("setTarget:"), app as usize, 0, 0, 0);
        let mi2 = objc_msgSend(
            class_createInstance(syms["_OBJC_CLASS_$_NSMenuItem"] as *const ObjcClass, 0),
            intern_sel("initWithTitle:action:keyEquivalent:"),
            nsstring_from_str("Beta") as usize,
            intern_sel("doBeta:") as usize,
            nsstring_from_str("b") as usize,
            0,
        );
        objc_msgSend(mi2, intern_sel("setSubmenu:"), sub_m as usize, 0, 0, 0);
        objc_msgSend(m, intern_sel("addItem:"), mi2 as usize, 0, 0, 0);
        objc_msgSend(m, intern_sel("insertItem:atIndex:"), mi1 as usize, 0, 0, 0);
        assert_eq!(objc_msgSend(m, intern_sel("indexOfItem:"), mi1 as usize, 0, 0, 0) as isize, 0);
        assert_eq!(objc_msgSend(m, intern_sel("indexOfItemWithTag:"), 101, 0, 0, 0) as isize, 0);
        assert_eq!(objc_msgSend(m, intern_sel("indexOfItemWithTag:"), 999, 0, 0, 0) as isize, -1);
        assert_eq!(objc_msgSend(m, intern_sel("indexOfItemWithTitle:"), nsstring_from_str("Beta") as usize, 0, 0, 0) as isize, 1);
        assert_eq!(
            objc_msgSend(m, intern_sel("indexOfItemWithTarget:andAction:"), app as usize, intern_sel("doAlpha:") as usize, 0, 0) as isize,
            0
        );
        assert_eq!(objc_msgSend(m, intern_sel("indexOfItemWithSubmenu:"), sub_m as usize, 0, 0, 0) as isize, 1);
        assert_eq!(objc_msgSend(m, intern_sel("itemWithTag:"), 101, 0, 0, 0), mi1);
        objc_msgSend(m, intern_sel("removeItemAtIndex:"), 0, 0, 0, 0);
        assert_eq!(objc_msgSend(m, intern_sel("numberOfItems"), 0, 0, 0, 0) as usize, 1);
        objc_msgSend(m, intern_sel("removeItem:"), mi2 as usize, 0, 0, 0);
        assert_eq!(objc_msgSend(m, intern_sel("numberOfItems"), 0, 0, 0, 0) as usize, 0);
        objc_msgSend(m, intern_sel("addItem:"), mi1 as usize, 0, 0, 0);
        objc_msgSend(m, intern_sel("removeAllItems"), 0, 0, 0, 0);
        assert_eq!(objc_msgSend(m, intern_sel("numberOfItems"), 0, 0, 0, 0) as usize, 0);

        // 4. Test NSButton / NSControl selectors
        let btn = objc_alloc_init(syms["_OBJC_CLASS_$_NSButton"] as *const ObjcClass);
        assert_eq!(objc_msgSend(btn, intern_sel("isEnabled"), 0, 0, 0, 0) as usize, 1);
        objc_msgSend(btn, intern_sel("setEnabled:"), 0, 0, 0, 0);
        assert_eq!(objc_msgSend(btn, intern_sel("isEnabled"), 0, 0, 0, 0) as usize, 0);
        objc_msgSend(btn, intern_sel("setTitle:"), nsstring_from_str("Apply") as usize, 0, 0, 0);
        assert_eq!(nsstring_to_string(objc_msgSend(btn, intern_sel("title"), 0, 0, 0, 0)).as_deref(), Some("Apply"));
        objc_msgSend(btn, intern_sel("setState:"), 1, 0, 0, 0);
        assert_eq!(objc_msgSend(btn, intern_sel("state"), 0, 0, 0, 0) as isize, 1);
        objc_msgSend(btn, intern_sel("setTarget:"), app as usize, 0, 0, 0);
        assert_eq!(objc_msgSend(btn, intern_sel("target"), 0, 0, 0, 0), app);
        objc_msgSend(btn, intern_sel("setAction:"), intern_sel("apply:") as usize, 0, 0, 0);
        assert_eq!(objc_msgSend(btn, intern_sel("action"), 0, 0, 0, 0), intern_sel("apply:") as *mut c_void);
        objc_msgSend(btn, intern_sel("setButtonType:"), 3, 0, 0, 0);
        objc_msgSend(btn, intern_sel("setBezelStyle:"), 4, 0, 0, 0);
        assert_eq!(objc_msgSend(btn, intern_sel("bezelStyle"), 0, 0, 0, 0) as usize, 4);

        // 5. Test new NSApplication selectors
        let docs = objc_msgSend(app, intern_sel("orderedDocuments"), 0, 0, 0, 0);
        assert!(!docs.is_null());
        assert_eq!(objc_msgSend(docs, intern_sel("count"), 0, 0, 0, 0) as usize, 0);
        objc_msgSend(app, intern_sel("documentWindowRestored"), 0, 0, 0, 0);
        objc_msgSend(app, intern_sel("registerUserInterfaceItemSearchHandler:"), btn as usize, 0, 0, 0);
        objc_msgSend(app, intern_sel("unregisterUserInterfaceItemSearchHandler:"), btn as usize, 0, 0, 0);
        objc_msgSend(app, intern_sel("setHelpMenu:"), m as usize, 0, 0, 0);
        assert_eq!(objc_msgSend(app, intern_sel("helpMenu"), 0, 0, 0, 0), m);
        objc_msgSend(app, intern_sel("setServicesMenu:"), sub_m as usize, 0, 0, 0);
        assert_eq!(objc_msgSend(app, intern_sel("servicesMenu"), 0, 0, 0, 0), sub_m);
    }

    #[test]
    fn appkit_storyboard_controllers_objc_layer_and_arc_ownership_work() {
        let _key = crate::KEY_WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        use obuntu_abi_foundation::strings::{nsstring_from_str, nsstring_to_string};
        use obuntu_abi_objc::runtime::{
            class_addMethod, is_objc_object, objc_alloc_init, objc_allocateClassPair,
            objc_registerClassPair, objc_release, object_getClass,
        };
        use std::sync::atomic::{AtomicUsize, Ordering};

        let mut syms = HashMap::new();
        register_symbols(&mut syms);
        assert!(syms.contains_key("_OBJC_CLASS_$_NSStoryboard"));
        assert!(syms.contains_key("_OBJC_CLASS_$_NSSplitViewController"));
        assert!(syms.contains_key("_OBJC_CLASS_$_NSToolbar"));

        // 1. Real Sketch MSAuthenticationWindow.storyboardc test (with mock guest Swift WC subclass)
        static AUTH_CODER_INIT: AtomicUsize = AtomicUsize::new(0);
        static AUTH_AWAKE: AtomicUsize = AtomicUsize::new(0);
        static AUTH_WIN_DID_LOAD: AtomicUsize = AtomicUsize::new(0);

        extern "C-unwind" fn auth_init_coder(obj: *mut c_void, _: *const c_char, coder: usize, _: usize, _: usize, _: usize) -> *mut c_void {
            AUTH_CODER_INIT.fetch_add(1, Ordering::Relaxed);
            assert_ne!(coder, 0, "initWithCoder: must receive a real NSCoder");
            assert_eq!(objc_msgSend(coder as *mut c_void, intern_sel("allowsKeyedCoding"), 0, 0, 0, 0) as usize, 1);
            obj
        }
        extern "C-unwind" fn auth_awake(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
            AUTH_AWAKE.fetch_add(1, Ordering::Relaxed);
            std::ptr::null_mut()
        }
        extern "C-unwind" fn auth_win_did_load(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
            AUTH_WIN_DID_LOAD.fetch_add(1, Ordering::Relaxed);
            std::ptr::null_mut()
        }

        let wc_super = syms["_OBJC_CLASS_$_NSWindowController"] as *const ObjcClass;
        let mock_wc_name = CString::new("_TtC6Sketch32MSAuthenticationWindowController").unwrap();
        let mock_wc_cls = if objc_getClass(mock_wc_name.as_ptr()).is_null() {
            let c = objc_allocateClassPair(wc_super, mock_wc_name.as_ptr(), 0);
            class_addMethod(c, intern_sel("initWithCoder:"), auth_init_coder as *const c_void, std::ptr::null());
            class_addMethod(c, intern_sel("awakeFromNib"), auth_awake as *const c_void, std::ptr::null());
            class_addMethod(c, intern_sel("windowDidLoad"), auth_win_did_load as *const c_void, std::ptr::null());
            objc_registerClassPair(c);
            c as *const ObjcClass
        } else {
            objc_getClass(mock_wc_name.as_ptr())
        };

        let sketch_app_buf = mac_test_apps_dir().join("Sketch.app");
        let sketch_app = sketch_app_buf.as_path();
        let auth_sb_dir = sketch_app.join("Contents/Resources/Base.lproj/MSAuthenticationWindow.storyboardc");
        if auth_sb_dir.is_dir() {
            let bundle_cls = objc_getClass(b"NSBundle\0".as_ptr() as *const c_char);
            let sketch_bundle = objc_msgSend(
                bundle_cls as *mut c_void,
                intern_sel("bundleWithPath:"),
                nsstring_from_str(&sketch_app.to_string_lossy()) as usize,
                0,
                0,
                0,
            );
            assert!(!sketch_bundle.is_null());

            let sb_cls = syms["_OBJC_CLASS_$_NSStoryboard"] as *mut c_void;
            let sb = objc_msgSend(
                sb_cls,
                intern_sel("storyboardWithName:bundle:"),
                nsstring_from_str("MSAuthenticationWindow") as usize,
                sketch_bundle as usize,
                0,
                0,
            );
            assert!(!sb.is_null(), "MSAuthenticationWindow.storyboardc must load");

            // instantiateControllerWithIdentifier:
            let ctrl = objc_msgSend(
                sb,
                intern_sel("instantiateControllerWithIdentifier:"),
                nsstring_from_str("MSRegistrationWindowController") as usize,
                0,
                0,
                0,
            );
            assert!(!ctrl.is_null(), "MSRegistrationWindowController must instantiate");
            assert_eq!(object_getClass(ctrl as *const c_void), mock_wc_cls, "must instantiate exact guest subclass");
            assert!(AUTH_CODER_INIT.load(Ordering::Relaxed) >= 1);
            assert!(AUTH_AWAKE.load(Ordering::Relaxed) >= 1);
            assert!(AUTH_WIN_DID_LOAD.load(Ordering::Relaxed) >= 1);
            assert_eq!(objc_msgSend(ctrl, intern_sel("storyboard"), 0, 0, 0, 0), sb);

            let win = objc_msgSend(ctrl, intern_sel("window"), 0, 0, 0, 0);
            assert!(!win.is_null(), "storyboard WC must have wired NSWindow");
            assert_eq!(objc_msgSend(win, intern_sel("delegate"), 0, 0, 0, 0), ctrl);
            assert_eq!(objc_msgSend(win, intern_sel("windowController"), 0, 0, 0, 0), ctrl);
            assert_eq!(objc_msgSend(win, intern_sel("titlebarAppearsTransparent"), 0, 0, 0, 0) as usize, 1);
            assert_eq!(objc_msgSend(win, intern_sel("titleVisibility"), 0, 0, 0, 0) as isize, 1);

            let cvc = objc_msgSend(win, intern_sel("contentViewController"), 0, 0, 0, 0);
            assert!(!cvc.is_null(), "storyboard window must have contentViewController");
            assert_eq!(objc_msgSend(ctrl, intern_sel("contentViewController"), 0, 0, 0, 0), cvc);
            assert_eq!(objc_msgSend(cvc, intern_sel("storyboard"), 0, 0, 0, 0), sb);
            let vc_view = objc_msgSend(cvc, intern_sel("view"), 0, 0, 0, 0);
            assert!(!vc_view.is_null());
            assert_eq!(objc_msgSend(win, intern_sel("contentView"), 0, 0, 0, 0), vc_view);

            // instantiateInitialController & creator block variant
            static CREATOR_CALLED: AtomicUsize = AtomicUsize::new(0);
            extern "C" fn creator_invoke(_block: *mut c_void, coder: *mut c_void) -> *mut c_void {
                CREATOR_CALLED.fetch_add(1, Ordering::Relaxed);
                assert!(!coder.is_null());
                let cls = objc_getClass(b"_TtC6Sketch32MSAuthenticationWindowController\0".as_ptr() as *const c_char);
                let raw = objc_msgSend(cls as *mut c_void, intern_sel("alloc"), 0, 0, 0, 0);
                objc_msgSend(raw, intern_sel("initWithCoder:"), coder as usize, 0, 0, 0)
            }
            #[repr(C)]
            struct TestCreatorBlock {
                isa: *const c_void,
                flags: i32,
                reserved: i32,
                invoke: *const c_void,
            }
            let mut blk = TestCreatorBlock {
                isa: std::ptr::null(),
                flags: 0,
                reserved: 0,
                invoke: creator_invoke as *const c_void,
            };
            let ctrl2 = objc_msgSend(
                sb,
                intern_sel("instantiateInitialControllerWithCreator:"),
                (&mut blk as *mut TestCreatorBlock) as usize,
                0,
                0,
                0,
            );
            assert!(!ctrl2.is_null());
            assert_eq!(CREATOR_CALLED.load(Ordering::Relaxed), 1);
            assert_eq!(object_getClass(ctrl2 as *const c_void), mock_wc_cls);

            objc_msgSend(ctrl, intern_sel("close"), 0, 0, 0, 0);
            objc_msgSend(ctrl2, intern_sel("close"), 0, 0, 0, 0);
        }

        // 2. NSWindowController & NSViewController lifecycle
        static VC_LOADED: AtomicUsize = AtomicUsize::new(0);
        static VC_WILL_APPEAR: AtomicUsize = AtomicUsize::new(0);
        static VC_DID_APPEAR: AtomicUsize = AtomicUsize::new(0);
        extern "C-unwind" fn test_vc_did_load(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
            VC_LOADED.fetch_add(1, Ordering::Relaxed);
            std::ptr::null_mut()
        }
        extern "C-unwind" fn test_vc_will_appear(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
            VC_WILL_APPEAR.fetch_add(1, Ordering::Relaxed);
            std::ptr::null_mut()
        }
        extern "C-unwind" fn test_vc_did_appear(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
            VC_DID_APPEAR.fetch_add(1, Ordering::Relaxed);
            std::ptr::null_mut()
        }
        let vc_sub_name = CString::new("ObuntuTestViewController").unwrap();
        let vc_sub_cls = objc_allocateClassPair(syms["_OBJC_CLASS_$_NSViewController"] as *const ObjcClass, vc_sub_name.as_ptr(), 0);
        class_addMethod(vc_sub_cls, intern_sel("viewDidLoad"), test_vc_did_load as *const c_void, std::ptr::null());
        class_addMethod(vc_sub_cls, intern_sel("viewWillAppear"), test_vc_will_appear as *const c_void, std::ptr::null());
        class_addMethod(vc_sub_cls, intern_sel("viewDidAppear"), test_vc_did_appear as *const c_void, std::ptr::null());
        objc_registerClassPair(vc_sub_cls);

        let vc = objc_msgSend(
            objc_msgSend(vc_sub_cls as *mut c_void, intern_sel("alloc"), 0, 0, 0, 0),
            intern_sel("initWithNibName:bundle:"),
            nsstring_from_str("MissingNib") as usize,
            0,
            0,
            0,
        );
        assert_eq!(objc_msgSend(vc, intern_sel("isViewLoaded"), 0, 0, 0, 0) as usize, 0);
        let loaded_v = objc_msgSend(vc, intern_sel("view"), 0, 0, 0, 0);
        assert!(!loaded_v.is_null());
        assert_eq!(objc_msgSend(vc, intern_sel("isViewLoaded"), 0, 0, 0, 0) as usize, 1);
        assert_eq!(VC_LOADED.load(Ordering::Relaxed), 1);

        let wc = objc_msgSend(
            objc_msgSend(syms["_OBJC_CLASS_$_NSWindowController"] as *mut c_void, intern_sel("alloc"), 0, 0, 0, 0),
            intern_sel("initWithWindowNibName:"),
            nsstring_from_str("NoSuchWinNib") as usize,
            0,
            0,
            0,
        );
        assert_eq!(
            nsstring_to_string(objc_msgSend(wc, intern_sel("windowNibName"), 0, 0, 0, 0)).as_deref(),
            Some("NoSuchWinNib")
        );
        objc_msgSend(wc, intern_sel("setContentViewController:"), vc as usize, 0, 0, 0);
        objc_msgSend(wc, intern_sel("showWindow:"), 0, 0, 0, 0);
        assert!(!objc_msgSend(wc, intern_sel("window"), 0, 0, 0, 0).is_null());
        assert_eq!(VC_WILL_APPEAR.load(Ordering::Relaxed), 1);
        assert_eq!(VC_DID_APPEAR.load(Ordering::Relaxed), 1);
        objc_msgSend(wc, intern_sel("close"), 0, 0, 0, 0);

        // 3. ARC ownership: objects retained by AppKit containers survive caller objc_release
        let app = shared_application();
        let owned_menu = objc_alloc_init(syms["_OBJC_CLASS_$_NSMenu"] as *const ObjcClass);
        let owned_sub = objc_alloc_init(syms["_OBJC_CLASS_$_NSMenu"] as *const ObjcClass);
        let owned_item = objc_alloc_init(syms["_OBJC_CLASS_$_NSMenuItem"] as *const ObjcClass);
        objc_msgSend(owned_item, intern_sel("setTitle:"), nsstring_from_str("KeepAlive") as usize, 0, 0, 0);
        objc_msgSend(owned_item, intern_sel("setSubmenu:"), owned_sub as usize, 0, 0, 0);
        objc_msgSend(owned_menu, intern_sel("addItem:"), owned_item as usize, 0, 0, 0);
        objc_msgSend(app, intern_sel("setMainMenu:"), owned_menu as usize, 0, 0, 0);
        // Simulate ARC releasing caller's local references
        objc_release(owned_sub);
        objc_release(owned_item);
        objc_release(owned_menu);
        // Must still be valid live ObjC objects owned by NSApp / NSMenu / NSMenuItem!
        let mm = objc_msgSend(app, intern_sel("mainMenu"), 0, 0, 0, 0);
        assert_eq!(mm, owned_menu);
        assert!(is_objc_object(mm));
        let fetched_item = objc_msgSend(mm, intern_sel("itemAtIndex:"), 0, 0, 0, 0);
        assert_eq!(fetched_item, owned_item);
        assert!(is_objc_object(fetched_item));
        assert_eq!(nsstring_to_string(objc_msgSend(fetched_item, intern_sel("title"), 0, 0, 0, 0)).as_deref(), Some("KeepAlive"));
        let fetched_sub = objc_msgSend(fetched_item, intern_sel("submenu"), 0, 0, 0, 0);
        assert_eq!(fetched_sub, owned_sub);
        assert!(is_objc_object(fetched_sub));

        // Same for NSWindow contentView + NSView subview + setLayer:
        obuntu_bridge_cg::register_symbols(&mut syms);
        let win = create_window("ARC & CALayer Test", 200, 120);
        let root_v = objc_alloc_init(syms["_OBJC_CLASS_$_NSView"] as *const ObjcClass);
        let child_v = objc_alloc_init(syms["_OBJC_CLASS_$_NSView"] as *const ObjcClass);
        set_view_frame(child_v, CGRect::new(10.0, 10.0, 80.0, 60.0));
        let ca_layer_cls = objc_getClass(b"CALayer\0".as_ptr() as *const c_char);
        assert!(!ca_layer_cls.is_null());
        let layer = objc_alloc_init(ca_layer_cls);
        objc_msgSend(child_v, intern_sel("setLayer:"), layer as usize, 0, 0, 0);
        objc_msgSend(root_v, intern_sel("addSubview:"), child_v as usize, 0, 0, 0);
        objc_msgSend(win, intern_sel("setContentView:"), root_v as usize, 0, 0, 0);
        objc_release(layer);
        objc_release(child_v);
        objc_release(root_v);
        assert!(is_objc_object(objc_msgSend(win, intern_sel("contentView"), 0, 0, 0, 0)));
        assert_eq!(objc_msgSend(child_v, intern_sel("layer"), 0, 0, 0, 0), layer);
        assert!(is_objc_object(layer));

        // 4. Verify render_view_tree composites v.objc_layer cleanly (no crash & valid snapshot)
        let snap = window_rgba_snapshot(win as usize);
        assert!(snap.is_some());
        objc_msgSend(win, intern_sel("close"), 0, 0, 0, 0);

        // 5. Verify EVERY standard semantic & system NSColor getter returns a valid color with RGBA
        let color_cls = syms["_OBJC_CLASS_$_NSColor"] as *mut c_void;
        let cs_cls = objc_getClass(b"NSColorSpace\0".as_ptr() as *const c_char);
        let dev_rgb = objc_msgSend(cs_cls as *mut c_void, intern_sel("deviceRGBColorSpace"), 0, 0, 0, 0);
        assert!(!dev_rgb.is_null());
        for sel_name in [
            "alternateSelectedControlTextColor",
            "alternateSelectedControlColor",
            "selectedControlTextColor",
            "selectedControlColor",
            "selectedContentBackgroundColor",
            "unemphasizedSelectedContentBackgroundColor",
            "unemphasizedSelectedTextColor",
            "unemphasizedSelectedTextBackgroundColor",
            "selectedTextColor",
            "selectedTextBackgroundColor",
            "selectedMenuItemTextColor",
            "keyboardFocusIndicatorColor",
            "findHighlightColor",
            "headerTextColor",
            "headerColor",
            "gridColor",
            "linkColor",
            "placeholderTextColor",
            "labelColor",
            "secondaryLabelColor",
            "tertiaryLabelColor",
            "quaternaryLabelColor",
            "quinaryLabelColor",
            "textColor",
            "textBackgroundColor",
            "textInsertionPointColor",
            "controlTextColor",
            "disabledControlTextColor",
            "controlColor",
            "controlBackgroundColor",
            "controlAccentColor",
            "controlShadowColor",
            "controlDarkShadowColor",
            "controlLightHighlightColor",
            "controlHighlightColor",
            "windowBackgroundColor",
            "windowFrameColor",
            "windowFrameTextColor",
            "underPageBackgroundColor",
            "separatorColor",
            "scrollBarColor",
            "knobColor",
            "selectedKnobColor",
            "shadowColor",
            "highlightColor",
            "scrubberTexturedBackgroundColor",
            "systemFillColor",
            "secondarySystemFillColor",
            "tertiarySystemFillColor",
            "quaternarySystemFillColor",
            "quinarySystemFillColor",
            "systemRedColor",
            "systemGreenColor",
            "systemBlueColor",
            "systemOrangeColor",
            "systemYellowColor",
            "systemBrownColor",
            "systemPinkColor",
            "systemPurpleColor",
            "systemIndigoColor",
            "systemTealColor",
            "systemCyanColor",
            "systemMintColor",
            "systemGrayColor",
        ] {
            let c = objc_msgSend(color_cls, intern_sel(sel_name), 0, 0, 0, 0);
            assert!(!c.is_null(), "[NSColor {sel_name}] returned nil");
            let conv = objc_msgSend(c, intern_sel("colorUsingColorSpace:"), dev_rgb as usize, 0, 0, 0);
            assert!(!conv.is_null(), "[NSColor {sel_name}] colorUsingColorSpace: returned nil");
            let (mut r, mut g, mut b, mut a) = (-1.0f64, -1.0f64, -1.0f64, -1.0f64);
            objc_msgSend(
                conv,
                intern_sel("getRed:green:blue:alpha:"),
                (&mut r as *mut f64) as usize,
                (&mut g as *mut f64) as usize,
                (&mut b as *mut f64) as usize,
                (&mut a as *mut f64) as usize,
            );
            assert!((0.0..=1.0).contains(&r) && (0.0..=1.0).contains(&g) && (0.0..=1.0).contains(&b) && (0.0..=1.0).contains(&a));
        }
        for arr_sel in ["alternatingContentBackgroundColors", "controlAlternatingRowBackgroundColors"] {
            let arr = objc_msgSend(color_cls, intern_sel(arr_sel), 0, 0, 0, 0);
            assert!(!arr.is_null(), "[NSColor {arr_sel}] returned nil");
            assert_eq!(objc_msgSend(arr, intern_sel("count"), 0, 0, 0, 0) as usize, 2);
        }
    }
}
