//! SwiftUI presentations: `.sheet(isPresented:)`, `.sheet(item:)`, `.popover(isPresented:)`,
//! `.popover(item:)`, and `.alert(...)`.
//!
//! Each modifier records a [`PresentationSpec`] during view evaluation; [`settle`] opens,
//! updates, or dismisses the corresponding AppKit sheet, `NSPopover`, or `NSAlert` when
//! the driving binding transitions.

use crate::model::Node;
use crate::swift::{Closure, Value};
use obuntu_abi_objc::runtime::{objc_getClass, objc_msgSend, objc_release, objc_retain};
use obuntu_abi_objc::selector::intern_sel;
use obuntu_abi_swift::metadata::{
    make_optional_metadata, value_enum_tag_single_payload, value_store_enum_tag_single_payload,
};
use obuntu_bridge_cg::{CGPoint, CGRect, CGSize};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;
use std::rc::Rc;

/// Specification of one presentation modifier on a view.
pub enum PresentationSpec {
    /// `.sheet(isPresented:onDismiss:content:)`
    SheetBool {
        is_presented: Value,
        on_dismiss: Option<Rc<Closure>>,
        content: Rc<Closure>,
        content_ty: usize,
    },
    /// `.sheet(item:onDismiss:content:)`
    SheetItem {
        item: Value,
        item_ty: usize,
        on_dismiss: Option<Rc<Closure>>,
        content: Rc<Closure>,
        content_ty: usize,
    },
    /// `.popover(isPresented:attachmentAnchor:arrowEdge:content:)`
    PopoverBool {
        is_presented: Value,
        arrow_edge: u8,
        content: Rc<Closure>,
        content_ty: usize,
    },
    /// `.popover(item:attachmentAnchor:arrowEdge:content:)`
    PopoverItem {
        item: Value,
        item_ty: usize,
        arrow_edge: u8,
        content: Rc<Closure>,
        content_ty: usize,
    },
    /// `.alert(_:isPresented:actions:message:)`
    Alert {
        active: bool,
        title: String,
        message: Option<Value>,
        actions: Option<Value>,
        is_presented: Value,
    },
}

enum ActiveKind {
    Sheet { parent: usize, sheet: usize, dismiss_token: u64 },
    Popover { popover: usize, dismiss_token: u64 },
    Alert { parent: usize, alert_win: usize, callback_token: u64 },
}

/// An active presentation owned by a hosting view at one view-tree path.
pub struct Presented {
    kind: ActiveKind,
    dismissed: Rc<Cell<bool>>,
    on_dismiss: Option<Rc<Closure>>,
}

impl Drop for Presented {
    fn drop(&mut self) {
        if self.dismissed.replace(true) {
            return;
        }
        match self.kind {
            ActiveKind::Sheet { parent, sheet, dismiss_token } => {
                crate::host::unregister_dismiss(dismiss_token);
                close_sheet(parent, sheet);
                if let Some(cb) = self.on_dismiss.as_ref() {
                    cb.call0();
                }
            }
            ActiveKind::Popover { popover, dismiss_token } => {
                crate::host::unregister_dismiss(dismiss_token);
                if popover >= 0x1000 {
                    objc_msgSend(popover as *mut c_void, intern_sel("close"), 0, 0, 0, 0);
                    objc_release(popover as *mut c_void);
                }
            }
            ActiveKind::Alert { parent, alert_win, callback_token } => {
                ALERT_CALLBACKS.with(|m| {
                    m.borrow_mut().remove(&callback_token);
                });
                close_sheet(parent, alert_win);
            }
        }
    }
}

struct AlertCallback {
    dismissed: Rc<Cell<bool>>,
    is_presented: Value,
    buttons: Vec<(String, Option<Rc<Closure>>)>,
    host_view: usize,
}

thread_local! {
    static NEXT_ALERT_TOKEN: Cell<u64> = const { Cell::new(1) };
    static ALERT_CALLBACKS: RefCell<HashMap<u64, AlertCallback>> = RefCell::new(HashMap::new());
}

fn finish_alert(token: u64, response_code: isize) {
    let Some(cb) = ALERT_CALLBACKS.with(|m| m.borrow_mut().remove(&token)) else {
        return;
    };
    cb.dismissed.set(true);
    write_bool_value(&cb.is_presented, false);
    if response_code >= 1000 {
        let idx = (response_code - 1000) as usize;
        if let Some((_, Some(action))) = cb.buttons.get(idx) {
            action.call0();
        }
    }
    crate::host::schedule_update(cb.host_view as u64);
}

fn close_sheet(parent: usize, sheet: usize) {
    if parent >= 0x1000 && sheet >= 0x1000 {
        objc_msgSend(parent as *mut c_void, intern_sel("endSheet:"), sheet, 0, 0, 0);
    } else if sheet >= 0x1000 {
        objc_msgSend(sheet as *mut c_void, intern_sel("orderOut:"), 0, 0, 0, 0);
    }
}

pub(crate) fn read_bool_value(b: &Value) -> bool {
    let mut out = [0u8; 16];
    crate::state::binding_read(b.addr(), b.meta, out.as_mut_ptr() as usize);
    out[0] & 1 != 0
}

pub(crate) fn write_bool_value(b: &Value, v: bool) {
    let val = [v as u8; 16];
    crate::state::binding_write(b.addr(), b.meta, val.as_ptr() as usize);
}

fn read_optional_item(b: &Value, item_ty: usize) -> Option<Value> {
    if item_ty < 0x1000 {
        return None;
    }
    let opt_ty = make_optional_metadata(item_ty as *const c_void) as usize;
    if opt_ty < 0x1000 {
        return None;
    }
    let opt = Value::init_with(opt_ty, |dst| {
        crate::state::binding_read(b.addr(), b.meta, dst);
    });
    if value_enum_tag_single_payload(item_ty as *const c_void, opt.addr() as *const u8, 1) == 0 {
        Some(Value::copy_from(item_ty, opt.addr()))
    } else {
        None
    }
}

fn clear_optional_item(b: &Value, item_ty: usize) {
    if item_ty < 0x1000 {
        return;
    }
    let opt_ty = make_optional_metadata(item_ty as *const c_void) as usize;
    if opt_ty < 0x1000 {
        return;
    }
    let nil = Value::init_with(opt_ty, |dst| {
        value_store_enum_tag_single_payload(item_ty as *const c_void, dst as *mut u8, 1, 1);
    });
    crate::state::binding_write(b.addr(), b.meta, nil.addr());
}

fn host_window(host_view: usize) -> usize {
    if host_view < 0x1000 {
        return 0;
    }
    objc_msgSend(host_view as *mut c_void, intern_sel("window"), 0, 0, 0, 0) as usize
}

/// Maps SwiftUI `Edge` (top=0, leading=1, bottom=2, trailing=3) to AppKit `NSRectEdge`
/// (minX=0, minY=1, maxX=2, maxY=3).
fn swiftui_edge_to_nsrect_edge(edge: u8) -> usize {
    match edge {
        0 => 1, // top -> minY
        1 => 0, // leading -> minX
        2 => 3, // bottom -> maxY
        3 => 2, // trailing -> maxX
        _ => 3, // default -> maxY
    }
}

fn collect_text(node: &Node, out: &mut Vec<String>) {
    match node {
        Node::Text(runs) => {
            let s: String = runs.iter().map(|r| r.text.as_str()).collect();
            if !s.is_empty() {
                out.push(s);
            }
        }
        Node::Stack { children, .. } | Node::List(children) => {
            for c in children {
                collect_text(c, out);
            }
        }
        Node::Scroll { content, .. } | Node::Modified(content, _) => collect_text(content, out),
        _ => {}
    }
}

fn collect_buttons(node: &Node, out: &mut Vec<(String, Option<Rc<Closure>>)>) {
    match node {
        Node::Button { label, action, .. } => {
            let mut parts = Vec::new();
            collect_text(label, &mut parts);
            let title = if parts.is_empty() { "OK".to_owned() } else { parts.join(" ") };
            out.push((title, action.clone()));
        }
        Node::Stack { children, .. } | Node::List(children) => {
            for c in children {
                collect_buttons(c, out);
            }
        }
        Node::Scroll { content, .. } | Node::Modified(content, _) => collect_buttons(content, out),
        _ => {}
    }
}

fn open_sheet_window(
    host_view: usize,
    root: Value,
    on_dismiss: Option<Rc<Closure>>,
    reset: Box<dyn FnOnce()>,
) -> Option<Presented> {
    let hv = crate::host::make_hosting_view(root);
    if hv.is_null() {
        return None;
    }
    let (w, h) = crate::host::fitting_size(hv as usize)
        .map(|(w, h)| (w.max(240.0), h.max(100.0)))
        .unwrap_or((360.0, 180.0));
    let ns_win = objc_getClass(c"NSWindow".as_ptr()) as *mut c_void;
    let raw = objc_msgSend(ns_win, intern_sel("alloc"), 0, 0, 0, 0);
    let win = objc_msgSend(raw, intern_sel("init"), 0, 0, 0, 0);
    if win.is_null() {
        return None;
    }
    obuntu_bridge_appkit::views::set_view_frame(hv, CGRect::new(0.0, 0.0, w, h));
    objc_msgSend(win, intern_sel("setContentView:"), hv as usize, 0, 0, 0);
    if let Some(ws) = obuntu_bridge_appkit::window::windows().lock().unwrap().get_mut(&(win as usize)) {
        ws.frame.size.width = w;
        ws.frame.size.height = h;
    }
    let parent = host_window(host_view);
    let sheet = win as usize;
    if parent >= 0x1000 {
        objc_msgSend(parent as *mut c_void, intern_sel("beginSheet:completionHandler:"), sheet, 0, 0, 0);
    } else {
        objc_msgSend(win, intern_sel("makeKeyAndOrderFront:"), 0, 0, 0, 0);
    }
    let dismissed = Rc::new(Cell::new(false));
    let d_flag = dismissed.clone();
    let cb_dismiss = on_dismiss.clone();
    let dismiss_token = crate::host::register_dismiss(Box::new(move || {
        if d_flag.replace(true) {
            return;
        }
        close_sheet(parent, sheet);
        reset();
        if let Some(cb) = cb_dismiss {
            cb.call0();
        }
        crate::host::schedule_update(host_view as u64);
    }));
    Some(Presented {
        kind: ActiveKind::Sheet { parent, sheet, dismiss_token },
        dismissed,
        on_dismiss,
    })
}

fn open_popover(
    host_view: usize,
    root: Value,
    arrow_edge: u8,
    reset: Box<dyn FnOnce()>,
) -> Option<Presented> {
    let hv = crate::host::make_hosting_view(root);
    if hv.is_null() {
        return None;
    }
    let (w, h) = crate::host::fitting_size(hv as usize)
        .map(|(w, h)| (w.max(160.0), h.max(80.0)))
        .unwrap_or((260.0, 140.0));
    obuntu_bridge_appkit::views::set_view_frame(hv, CGRect::new(0.0, 0.0, w, h));
    let vc_cls = objc_getClass(c"NSViewController".as_ptr()) as *mut c_void;
    let vc = objc_msgSend(objc_msgSend(vc_cls, intern_sel("alloc"), 0, 0, 0, 0), intern_sel("init"), 0, 0, 0, 0);
    if vc.is_null() {
        return None;
    }
    objc_msgSend(vc, intern_sel("setView:"), hv as usize, 0, 0, 0);
    let po_cls = objc_getClass(c"NSPopover".as_ptr()) as *mut c_void;
    let po = objc_msgSend(objc_msgSend(po_cls, intern_sel("alloc"), 0, 0, 0, 0), intern_sel("init"), 0, 0, 0, 0);
    if po.is_null() {
        return None;
    }
    objc_retain(po);
    objc_msgSend(po, intern_sel("setContentViewController:"), vc as usize, 0, 0, 0);
    objc_msgSend(po, intern_sel("setBehavior:"), 1, 0, 0, 0); // transient
    let set_size_sel = intern_sel("setContentSize:");
    let set_size_imp = obuntu_abi_objc::runtime::class_getMethodImplementation(
        obuntu_abi_objc::runtime::object_getClass(po as *const c_void),
        set_size_sel,
    );
    if !set_size_imp.is_null() {
        let f: extern "C-unwind" fn(*mut c_void, *const std::ffi::c_char, CGSize) =
            unsafe { std::mem::transmute(set_size_imp) };
        f(po, set_size_sel, CGSize { width: w, height: h });
    }
    let show_sel = intern_sel("showRelativeToRect:ofView:preferredEdge:");
    let show_imp = obuntu_abi_objc::runtime::class_getMethodImplementation(
        obuntu_abi_objc::runtime::object_getClass(po as *const c_void),
        show_sel,
    );
    if !show_imp.is_null() && host_view >= 0x1000 {
        let f: extern "C-unwind" fn(*mut c_void, *const std::ffi::c_char, CGRect, *mut c_void, usize) =
            unsafe { std::mem::transmute(show_imp) };
        let anchor = CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 40.0, height: 24.0 } };
        f(po, show_sel, anchor, host_view as *mut c_void, swiftui_edge_to_nsrect_edge(arrow_edge));
    }
    let popover = po as usize;
    let dismissed = Rc::new(Cell::new(false));
    let d_flag = dismissed.clone();
    let dismiss_token = crate::host::register_dismiss(Box::new(move || {
        if d_flag.replace(true) {
            return;
        }
        objc_msgSend(popover as *mut c_void, intern_sel("close"), 0, 0, 0, 0);
        objc_release(popover as *mut c_void);
        reset();
        crate::host::schedule_update(host_view as u64);
    }));
    Some(Presented {
        kind: ActiveKind::Popover { popover, dismiss_token },
        dismissed,
        on_dismiss: None,
    })
}

fn open_alert(
    host_view: usize,
    title: &str,
    message: Option<&Value>,
    actions: Option<&Value>,
    is_presented: &Value,
) -> Option<Presented> {
    let msg_text = message
        .map(|v| {
            let mut ev = crate::eval::Evaluator::new(host_view as u64);
            let node = ev.eval(v.addr(), v.meta);
            let mut parts = Vec::new();
            collect_text(&node, &mut parts);
            parts.join("\n")
        })
        .unwrap_or_default();
    let mut buttons = Vec::new();
    if let Some(v) = actions {
        let mut ev = crate::eval::Evaluator::new(host_view as u64);
        let node = ev.eval(v.addr(), v.meta);
        collect_buttons(&node, &mut buttons);
    }
    let alert_cls = objc_getClass(c"NSAlert".as_ptr()) as *mut c_void;
    let alert = objc_msgSend(objc_msgSend(alert_cls, intern_sel("alloc"), 0, 0, 0, 0), intern_sel("init"), 0, 0, 0, 0);
    if alert.is_null() {
        return None;
    }
    let title_ns = obuntu_abi_foundation::strings::nsstring_from_str(title);
    objc_msgSend(alert, intern_sel("setMessageText:"), title_ns as usize, 0, 0, 0);
    if !msg_text.is_empty() {
        let info_ns = obuntu_abi_foundation::strings::nsstring_from_str(&msg_text);
        objc_msgSend(alert, intern_sel("setInformativeText:"), info_ns as usize, 0, 0, 0);
    }
    if buttons.is_empty() {
        let ok = obuntu_abi_foundation::strings::nsstring_from_str("OK");
        objc_msgSend(alert, intern_sel("addButtonWithTitle:"), ok as usize, 0, 0, 0);
    } else {
        for (label, _) in &buttons {
            let ns = obuntu_abi_foundation::strings::nsstring_from_str(label);
            objc_msgSend(alert, intern_sel("addButtonWithTitle:"), ns as usize, 0, 0, 0);
        }
    }
    let parent = host_window(host_view);
    let dismissed = Rc::new(Cell::new(false));
    let callback_token = NEXT_ALERT_TOKEN.with(|n| {
        let v = n.get();
        n.set(v + 1);
        v
    });
    ALERT_CALLBACKS.with(|m| {
        m.borrow_mut().insert(
            callback_token,
            AlertCallback {
                dismissed: dismissed.clone(),
                is_presented: is_presented.clone(),
                buttons,
                host_view,
            },
        );
    });
    let alert_win = objc_msgSend(alert, intern_sel("window"), 0, 0, 0, 0) as usize;
    if parent >= 0x1000 {
        let blk = obuntu_abi_objc::blocks::host_block(1, move |args| {
            finish_alert(callback_token, args[0] as isize);
        });
        objc_msgSend(
            alert,
            intern_sel("beginSheetModalForWindow:completionHandler:"),
            parent,
            blk as usize,
            0,
            0,
        );
        obuntu_abi_objc::blocks::block_release(blk);
    } else {
        objc_msgSend(alert, intern_sel("layout"), 0, 0, 0, 0);
        if alert_win >= 0x1000 {
            objc_msgSend(alert_win as *mut c_void, intern_sel("makeKeyAndOrderFront:"), 0, 0, 0, 0);
        }
    }
    Some(Presented {
        kind: ActiveKind::Alert { parent, alert_win, callback_token },
        dismissed,
        on_dismiss: None,
    })
}

fn is_active(spec: &PresentationSpec) -> bool {
    match spec {
        PresentationSpec::SheetBool { is_presented, .. }
        | PresentationSpec::PopoverBool { is_presented, .. } => read_bool_value(is_presented),
        PresentationSpec::SheetItem { item, item_ty, .. }
        | PresentationSpec::PopoverItem { item, item_ty, .. } => read_optional_item(item, *item_ty).is_some(),
        PresentationSpec::Alert { active, .. } => *active,
    }
}

fn open(host_view: usize, spec: &PresentationSpec) -> Option<Presented> {
    match spec {
        PresentationSpec::SheetBool { is_presented, on_dismiss, content, content_ty } => {
            if *content_ty < 0x1000 {
                return None;
            }
            let root = Value::init_with(*content_ty, |buf| {
                content.call(buf, &[], &[]);
            });
            let binding = is_presented.clone();
            open_sheet_window(host_view, root, on_dismiss.clone(), Box::new(move || write_bool_value(&binding, false)))
        }
        PresentationSpec::SheetItem { item, item_ty, on_dismiss, content, content_ty } => {
            if *content_ty < 0x1000 {
                return None;
            }
            let val = read_optional_item(item, *item_ty)?;
            let root = Value::init_with(*content_ty, |buf| {
                content.call(buf, &[val.addr() as u64], &[]);
            });
            let binding = item.clone();
            let ty = *item_ty;
            open_sheet_window(host_view, root, on_dismiss.clone(), Box::new(move || clear_optional_item(&binding, ty)))
        }
        PresentationSpec::PopoverBool { is_presented, arrow_edge, content, content_ty } => {
            if *content_ty < 0x1000 {
                return None;
            }
            let root = Value::init_with(*content_ty, |buf| {
                content.call(buf, &[], &[]);
            });
            let binding = is_presented.clone();
            open_popover(host_view, root, *arrow_edge, Box::new(move || write_bool_value(&binding, false)))
        }
        PresentationSpec::PopoverItem { item, item_ty, arrow_edge, content, content_ty } => {
            if *content_ty < 0x1000 {
                return None;
            }
            let val = read_optional_item(item, *item_ty)?;
            let root = Value::init_with(*content_ty, |buf| {
                content.call(buf, &[val.addr() as u64], &[]);
            });
            let binding = item.clone();
            let ty = *item_ty;
            open_popover(host_view, root, *arrow_edge, Box::new(move || clear_optional_item(&binding, ty)))
        }
        PresentationSpec::Alert { active, title, message, actions, is_presented } => {
            if !*active {
                return None;
            }
            open_alert(host_view, title, message.as_ref(), actions.as_ref(), is_presented)
        }
    }
}

/// Reconciles active presentations for `host_view` after an evaluation pass: keeps
/// presentations whose binding is still active, opens newly active ones, and dismisses
/// presentations whose binding became inactive or whose view left the tree.
pub fn settle(
    host_view: usize,
    mut before: HashMap<Vec<u32>, Presented>,
    wanted: Vec<(Vec<u32>, Rc<PresentationSpec>)>,
) -> HashMap<Vec<u32>, Presented> {
    let mut now = HashMap::new();
    for (path, spec) in wanted {
        if !is_active(&spec) {
            // Dropping any prior entry in `before` dismisses it.
            continue;
        }
        if let Some(existing) = before.remove(&path) {
            if !existing.dismissed.get() {
                now.insert(path, existing);
                continue;
            }
        }
        if let Some(presented) = open(host_view, &spec) {
            now.insert(path, presented);
        }
    }
    now
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    static FLAG_STATE: AtomicBool = AtomicBool::new(false);
    static DISMISS_COUNT: AtomicUsize = AtomicUsize::new(0);

    extern "C" fn get_flag(f: &mut obuntu_abi_swift::swiftcc::SwiftFrame) {
        let v = FLAG_STATE.load(Ordering::SeqCst) as u8;
        if f.indirect >= 0x1000 {
            unsafe { *(f.indirect as *mut u8) = v };
        }
        f.ret1(v as u64);
    }
    extern "C" fn set_flag(f: &mut obuntu_abi_swift::swiftcc::SwiftFrame) {
        let v = if f.arg(0) >= 0x1000 {
            unsafe { *(f.arg(0) as *const u8) & 1 != 0 }
        } else {
            f.arg(0) & 1 != 0
        };
        FLAG_STATE.store(v, Ordering::SeqCst);
    }
    extern "C" fn on_dismiss_cb(_f: &mut obuntu_abi_swift::swiftcc::SwiftFrame) {
        DISMISS_COUNT.fetch_add(1, Ordering::SeqCst);
    }
    extern "C" fn make_empty_view(_f: &mut obuntu_abi_swift::swiftcc::SwiftFrame) {}

    obuntu_abi_swift::swift_entry!(obuntu_test_pres_get, get_flag);
    obuntu_abi_swift::swift_entry!(obuntu_test_pres_set, set_flag);
    obuntu_abi_swift::swift_entry!(obuntu_test_pres_dismiss, on_dismiss_cb);
    obuntu_abi_swift::swift_entry!(obuntu_test_pres_content, make_empty_view);

    fn make_bool_binding() -> Value {
        let mut syms = HashMap::new();
        crate::state::register_swift_fns(&mut syms);
        let init_addr = *syms
            .get("_$s7SwiftUI7BindingV3get3setACyxGxyc_yxctcfC")
            .expect("Binding.init(get:set:)");
        let get_fn = obuntu_abi_swift::swift_entry_addr!(obuntu_test_pres_get) as u64;
        let set_fn = obuntu_abi_swift::swift_entry_addr!(obuntu_test_pres_set) as u64;
        let bool_ty = crate::types::bool_t();
        let binding_ty = crate::types::generic(crate::state::BINDING, &[bool_ty]);
        Value::init_with(binding_ty, |buf| {
            crate::swift::call(init_addr, 0, buf, &[get_fn, 0, set_fn, 0, bool_ty as u64]);
        })
    }

    #[test]
    fn sheet_settle_opens_and_dismiss_current_resets_binding() {
        obuntu_bridge_appkit::init_appkit_classes();
        crate::init();
        FLAG_STATE.store(false, Ordering::SeqCst);
        DISMISS_COUNT.store(0, Ordering::SeqCst);

        let win = obuntu_bridge_appkit::window::create_window("host", 400, 300);
        let empty_ty = crate::types::meta(crate::core_types::EMPTY_VIEW);
        let root = Value::init_with(empty_ty, |_| {});
        let hv = crate::host::make_hosting_view(root);
        objc_msgSend(win, intern_sel("setContentView:"), hv as usize, 0, 0, 0);

        let binding = make_bool_binding();
        let spec = Rc::new(PresentationSpec::SheetBool {
            is_presented: binding,
            on_dismiss: Some(Rc::new(Closure::new(
                obuntu_abi_swift::swift_entry_addr!(obuntu_test_pres_dismiss),
                0,
            ))),
            content: Rc::new(Closure::new(
                obuntu_abi_swift::swift_entry_addr!(obuntu_test_pres_content),
                0,
            )),
            content_ty: empty_ty,
        });

        // Initially false: nothing presented.
        let active = settle(hv as usize, HashMap::new(), vec![(vec![0], spec.clone())]);
        assert!(active.is_empty());

        // Flip to true: sheet attaches to host window.
        FLAG_STATE.store(true, Ordering::SeqCst);
        let active = settle(hv as usize, active, vec![(vec![0], spec.clone())]);
        assert_eq!(active.len(), 1);
        let attached = objc_msgSend(win, intern_sel("attachedSheet"), 0, 0, 0, 0);
        assert!(!attached.is_null(), "sheet should attach to parent window");

        // @Environment(\.dismiss) closes sheet, resets binding to false, and invokes onDismiss.
        crate::host::dismiss_current();
        assert!(!FLAG_STATE.load(Ordering::SeqCst));
        assert_eq!(DISMISS_COUNT.load(Ordering::SeqCst), 1);
        assert!(objc_msgSend(win, intern_sel("attachedSheet"), 0, 0, 0, 0).is_null());

        // Dropping active map after dismiss must not double-fire onDismiss.
        drop(active);
        assert_eq!(DISMISS_COUNT.load(Ordering::SeqCst), 1);
    }
}
