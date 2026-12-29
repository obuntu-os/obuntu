//! Writing in a text field. As on a Mac, a field has no editing of its own: while it is the
//! one in use, a text view that the window keeps for this lies over its text, and tells the
//! field what happens.

use crate::controls::view;
use crate::state::{store, ViewKind, ViewState};
use crate::views::{mark_window_of_view_dirty, set_view_frame, view_add_subview, view_bounds_rect};
use obuntu_abi_foundation::props::{self, Kind};
use obuntu_abi_foundation::support::*;
use obuntu_abi_objc::selector::intern_sel;
use obuntu_bridge_cg::{CGPoint, CGRect, CGSize};

fn yes(o: Id, m: &str) -> bool {
    asks(o, m, &[])
}
fn number(o: Id, m: &str) -> usize {
    send(o, m, &[]) as usize
}

/// The text view a field is written in now, if it is.
pub(crate) fn of(field: Id) -> Id {
    props::load(field, "_obuntuFieldEditor") as Id
}
/// The window's own, or one the app's delegate has for this field.
fn for_window(win: Id, field: Id) -> Id {
    let d = send(win, "delegate", &[]);
    if responds(d, "windowWillReturnFieldEditor:toObject:") {
        let e = send(d, "windowWillReturnFieldEditor:toObject:", &[win as usize, field as usize]);
        if !e.is_null() {
            return e;
        }
    }
    send(win, "fieldEditor:forObject:", &[1, field as usize])
}
extern "C-unwind" fn w_editor(this: Id, _: Sel, make: bool, _: Id) -> Id {
    let there = props::load(this, "_obuntuFieldEditor") as Id;
    if !there.is_null() || !make {
        return there;
    }
    let e = objc_autorelease(send(send(class("NSTextView"), "alloc", &[]), "init", &[]));
    props::store(e, "fieldEditor", Kind::Int, 1);
    props::store(this, "_obuntuFieldEditor", Kind::Strong, e as u64);
    e
}
extern "C-unwind" fn w_end(this: Id, _: Sel, field: Id) {
    let e = props::load(this, "_obuntuFieldEditor") as Id;
    if !e.is_null() && (field.is_null() || of(field) == e) && send(this, "firstResponder", &[]) == e {
        send(this, "makeFirstResponder:", &[this as usize]);
    }
}

/// Lays the editor over a field's text, with all of it chosen, and gives it the keys.
pub(crate) fn begin(field: Id) -> bool {
    if !of(field).is_null() {
        return true;
    }
    let win = send(field, "window", &[]);
    if win.is_null() || !yes(field, "isEditable") && !yes(field, "isSelectable") || !view(field).is_some_and(|v| v.enabled) {
        return false;
    }
    let e = for_window(win, field);
    let old = props::load(e, "delegate") as Id;
    if is_a(old, "NSTextField") && old != field {
        finish(old);
    }
    let Some(v) = view(field) else { return false };
    let one = crate::controls::is_one_line(field);
    let secure = is_a(field, "NSSecureTextField");
    let room = crate::controls::text_room(field);
    // What is longer than the field moves along under its edges.
    let clip = objc_autorelease(send(send(class("NSClipView"), "alloc", &[]), "init", &[]));
    {
        let mut st = store().lock().unwrap();
        st.views.insert(clip as usize, ViewState { clips_to_bounds: true, ..ViewState::new(ViewKind::Plain, room) });
    }
    props::store(clip, "drawsBackground", Kind::Int, 0);
    for (k, on) in [("editable", yes(field, "isEditable")), ("selectable", true), ("richText", false), ("drawsBackground", false), ("horizontallyResizable", one), ("verticallyResizable", true), ("allowsUndo", true), ("secure", secure)] {
        props::store(e, k, Kind::Int, on as u64);
    }
    props::store(e, "delegate", Kind::Assign, 0);
    let c = send(e, "textContainer", &[]);
    props::store(c, "lineFragmentPadding", Kind::Real, 0);
    props::store(c, "widthTracksTextView", Kind::Int, !one as u64);
    props::store(c, "maximumNumberOfLines", Kind::Int, 0);
    if one {
        crate::text_system::resize(c, CGSize { width: 0.0, height: 0.0 });
    }
    crate::text_view::set_least(e, CGSize { width: room.size.width, height: 0.0 });
    set_view_frame(e, CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: room.size });
    let f = crate::views::font_object(field, &v);
    let ink = objc_autorelease(crate::color::make_color(v.text_color[0], v.text_color[1], v.text_color[2], v.text_color[3]));
    send(e, "setFont:", &[f as usize]);
    send(e, "setTextColor:", &[ink as usize]);
    send(e, "setAlignment:", &[if one { 4 } else { number(field, "alignment") }]);
    send(e, "setString:", &[text(&v.text) as usize]);
    props::store(clip, "documentView", Kind::Assign, e as u64);
    view_add_subview(clip, e);
    view_add_subview(field, clip);
    props::store(e, "delegate", Kind::Assign, field as u64);
    props::store(field, "_obuntuFieldEditor", Kind::Strong, e as u64);
    props::store(field, "editorClip", Kind::Strong, clip as u64);
    send(e, "selectAll:", &[0]);
    mark_window_of_view_dirty(field as usize);
    true
}
/// Takes the editor away; the field shows its own text again.
fn finish(field: Id) {
    let (e, clip) = (of(field), props::load(field, "editorClip") as Id);
    if e.is_null() {
        return;
    }
    let e = Held::new(e);
    props::store(field, "_obuntuFieldEditor", Kind::Strong, 0);
    if props::load(e.get(), "delegate") as Id == field {
        props::store(e.get(), "delegate", Kind::Assign, 0);
    }
    send(e.get(), "removeFromSuperview", &[]);
    send(clip, "removeFromSuperview", &[]);
    props::store(field, "editorClip", Kind::Strong, 0);
    mark_window_of_view_dirty(field as usize);
}
/// What the field says changes under the editor.
pub(crate) fn text_was_set(field: Id, t: &str) {
    let e = of(field);
    if !e.is_null() && string(send(e, "string", &[])).as_deref() != Some(t) {
        let d = props::load(e, "delegate");
        props::store(e, "delegate", Kind::Assign, 0);
        send(e, "setString:", &[text(t) as usize]);
        props::store(e, "delegate", Kind::Assign, d);
    }
}

/// Tells the field's delegate and whoever else listens, with the editor.
fn tell(field: Id, name: &str, message: &str) {
    let info = send(class("NSDictionary"), "dictionaryWithObject:forKey:", &[of(field) as usize, text("NSFieldEditor") as usize]);
    let d = send(field, "delegate", &[]);
    if responds(d, message) {
        let n = send(class("NSNotification"), "notificationWithName:object:userInfo:", &[text(name) as usize, field as usize, info as usize]);
        send(d, message, &[n as usize]);
    }
    notify(name, field, info);
}
fn take(field: Id) {
    let t = string(send(of(field), "string", &[])).unwrap_or_default();
    props::store(field, "attributed", Kind::Copy, 0);
    if let Some(v) = store().lock().unwrap().views.get_mut(&(field as usize)) {
        v.text = t;
    }
}
extern "C-unwind" fn tf_began(this: Id, _: Sel, _: Id) {
    tell(this, "NSControlTextDidBeginEditingNotification", "controlTextDidBeginEditing:");
}
extern "C-unwind" fn tf_changed(this: Id, _: Sel, _: Id) {
    take(this);
    tell(this, "NSControlTextDidChangeNotification", "controlTextDidChange:");
    crate::bindings::typed(this);
    crate::autolayout::may_have_changed();
    if is_a(this, "NSSearchField") && !yes(this, "sendsWholeSearchString") {
        act(this);
    }
}
extern "C-unwind" fn tf_ended(this: Id, _: Sel, _: Id) {
    crate::bindings::changed(this);
    tell(this, "NSControlTextDidEndEditingNotification", "controlTextDidEndEditing:");
}
extern "C-unwind" fn tf_may_begin(this: Id, _: Sel, e: Id) -> bool {
    let d = send(this, "delegate", &[]);
    !responds(d, "control:textShouldBeginEditing:") || asks(d, "control:textShouldBeginEditing:", &[this as usize, e as usize])
}
extern "C-unwind" fn tf_may_end(this: Id, _: Sel, e: Id) -> bool {
    let d = send(this, "delegate", &[]);
    !responds(d, "control:textShouldEndEditing:") || asks(d, "control:textShouldEndEditing:", &[this as usize, e as usize])
}
fn act(field: Id) {
    if let Some(v) = view(field) {
        crate::bindings::act(field, v.action_sel, v.target);
    }
}
/// Keys that mean something else in a field than in a page of text.
extern "C-unwind" fn tf_command(this: Id, _: Sel, e: Id, command: Sel) -> bool {
    let d = send(this, "delegate", &[]);
    if responds(d, "control:textView:doCommandBySelector:") && asks(d, "control:textView:doCommandBySelector:", &[this as usize, e as usize, command as usize]) {
        return true;
    }
    match unsafe { std::ffi::CStr::from_ptr(command) }.to_bytes() {
        b"insertNewline:" => {
            take(this);
            tell(this, "NSControlTextDidEndEditingNotification", "controlTextDidEndEditing:");
            act(this);
            if of(this) == e {
                send(e, "selectAll:", &[0]);
            }
            true
        }
        b"insertTab:" => {
            send(send(this, "window", &[]), "selectKeyViewFollowingView:", &[this as usize]);
            true
        }
        b"insertBacktab:" => {
            send(send(this, "window", &[]), "selectKeyViewPrecedingView:", &[this as usize]);
            true
        }
        b"cancelOperation:" if is_a(this, "NSSearchField") && !string(send(e, "string", &[])).unwrap_or_default().is_empty() => {
            send(e, "setString:", &[text("") as usize]);
            send(e, "didChangeText", &[]);
            true
        }
        b"cancelOperation:" => {
            // Escape is for the window or a button of it.
            let next = send(this, "nextResponder", &[]);
            if !next.is_null() {
                send(next, "doCommandBySelector:", &[command as usize]);
            }
            true
        }
        _ => false,
    }
}

extern "C-unwind" fn tf_focus(this: Id, _: Sel) -> bool {
    begin(this)
}
extern "C-unwind" fn tf_focusable(this: Id, _: Sel) -> bool {
    (yes(this, "isEditable") || yes(this, "isSelectable")) && !yes(this, "refusesFirstResponder") && view(this).is_some_and(|v| v.enabled)
}
extern "C-unwind" fn tf_editor(this: Id, _: Sel) -> Id {
    of(this)
}
extern "C-unwind" fn tf_select(this: Id, _: Sel, _: Id) {
    let e = of(this);
    if e.is_null() {
        send(send(this, "window", &[]), "makeFirstResponder:", &[this as usize]);
    } else {
        send(e, "selectAll:", &[0]);
    }
}
extern "C-unwind" fn tf_abort(this: Id, _: Sel) -> bool {
    let editing = !of(this).is_null();
    if editing {
        finish(this);
        send(send(this, "window", &[]), "makeFirstResponder:", &[0]);
    }
    editing
}
extern "C-unwind" fn tf_take(this: Id, _: Sel) {
    if !of(this).is_null() {
        take(this);
    }
}
/// The press that put the caret in the field goes on in the editor.
fn pass(this: Id, m: &str, event: Id) {
    let e = of(this);
    if !e.is_null() {
        send(e, m, &[event as usize]);
    } else {
        let next = send(this, "nextResponder", &[]);
        if !next.is_null() {
            send(next, m, &[event as usize]);
        }
    }
}
extern "C-unwind" fn tf_down(this: Id, _: Sel, event: Id) {
    pass(this, "mouseDown:", event);
}
extern "C-unwind" fn tf_drag(this: Id, _: Sel, event: Id) {
    pass(this, "mouseDragged:", event);
}
extern "C-unwind" fn tf_up(this: Id, _: Sel, event: Id) {
    pass(this, "mouseUp:", event);
}
extern "C-unwind" fn tf_layout(this: Id, _: Sel) {
    let clip = props::load(this, "editorClip") as Id;
    if !clip.is_null() {
        let r = crate::controls::text_room(this);
        crate::text_view::set_least(of(this), CGSize { width: r.size.width, height: 0.0 });
        set_view_frame(clip, r);
        crate::text_view::fit(of(this));
    }
}
/// The editor gave up the keys: its field has its text again.
pub(crate) fn left(e: Id) {
    let field = props::load(e, "delegate") as Id;
    if is_a(field, "NSTextField") && of(field) == e {
        take(field);
        finish(field);
    }
}

// ---------------------------------------------------------------- From field to field

/// The next view that takes the keys, in the order the window has or, without one, as they
/// come on the page.
fn neighbour(from: Id, on: bool) -> Id {
    let win = send(from, "window", &[]);
    let root = send(win, "contentView", &[]);
    let takes = |v: Id| responds(v, "acceptsFirstResponder") && yes(v, "acceptsFirstResponder") && !yes(v, "isHiddenOrHasHiddenAncestor") && !is_a(v, "NSClipView") && !yes_editor(v);
    if on {
        let mut v = view(from).map_or(0, |v| v.next_key_view) as Id;
        for _ in 0..200 {
            if v.is_null() || v == from {
                break;
            }
            if takes(v) {
                return v;
            }
            v = view(v).map_or(0, |v| v.next_key_view) as Id;
        }
    }
    let mut all: Vec<(CGRect, Id)> = crate::views::collect_view_subtree(root as usize)
        .into_iter()
        .map(|v| v as Id)
        .filter(|&v| v != root && takes(v))
        .map(|v| (crate::views::convert_rect(view_bounds_rect(v as usize), v as usize, 0), v))
        .collect();
    // From the top down, and along each row.
    all.sort_by(|(a, _), (b, _)| (b.origin.y + b.size.height).total_cmp(&(a.origin.y + a.size.height)).then(a.origin.x.total_cmp(&b.origin.x)));
    let n = all.len();
    let Some(i) = all.iter().position(|x| x.1 == from) else { return all.first().map_or(NIL, |x| x.1) };
    all[if on { (i + 1) % n } else { (i + n - 1) % n }].1
}
fn yes_editor(v: Id) -> bool {
    is_a(v, "NSTextView") && yes(v, "isFieldEditor")
}
extern "C-unwind" fn w_following(this: Id, _: Sel, v: Id) {
    let n = neighbour(v, true);
    if !n.is_null() {
        send(this, "makeFirstResponder:", &[n as usize]);
    }
}
extern "C-unwind" fn w_preceding(this: Id, _: Sel, v: Id) {
    let n = neighbour(v, false);
    if !n.is_null() {
        send(this, "makeFirstResponder:", &[n as usize]);
    }
}
fn in_use(win: Id) -> Id {
    let r = send(win, "firstResponder", &[]);
    let field = if yes_editor(r) { props::load(r, "delegate") as Id } else { NIL };
    if !field.is_null() { field } else if is_a(r, "NSView") { r } else { send(win, "contentView", &[]) }
}
extern "C-unwind" fn w_next(this: Id, s: Sel, _: Id) {
    w_following(this, s, in_use(this));
}
extern "C-unwind" fn w_previous(this: Id, s: Sel, _: Id) {
    w_preceding(this, s, in_use(this));
}

pub fn register() {
    use obuntu_abi_foundation::payload::override_method;
    let replace = |c: Id, list: &[(&str, P)]| list.iter().for_each(|&(s, f)| override_method(c as *mut _, s, f));
    replace(class("NSWindow"), &[
        ("fieldEditor:forObject:", w_editor as P),
        ("endEditingFor:", w_end as P),
        ("selectKeyViewFollowingView:", w_following as P),
        ("selectKeyViewPrecedingView:", w_preceding as P),
        ("selectNextKeyView:", w_next as P),
        ("selectPreviousKeyView:", w_previous as P),
    ]);
    replace(class("NSTextField"), &[
        ("acceptsFirstResponder", tf_focusable as P),
        ("becomeFirstResponder", tf_focus as P),
        ("currentEditor", tf_editor as P),
        ("selectText:", tf_select as P),
        ("abortEditing", tf_abort as P),
        ("validateEditing", tf_take as P),
        ("layout", tf_layout as P),
        ("mouseDown:", tf_down as P),
        ("mouseDragged:", tf_drag as P),
        ("mouseUp:", tf_up as P),
        ("textDidBeginEditing:", tf_began as P),
        ("textDidChange:", tf_changed as P),
        ("textDidEndEditing:", tf_ended as P),
        ("textShouldBeginEditing:", tf_may_begin as P),
        ("textShouldEndEditing:", tf_may_end as P),
        ("textView:doCommandBySelector:", tf_command as P),
    ]);
    let _ = intern_sel("fieldEditor");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::make_text_field;

    fn does(win: Id, commands: &[&str]) {
        for c in commands {
            let r = send(win, "firstResponder", &[]);
            match c.strip_prefix('=') {
                Some(t) => {
                    send(r, "insertText:", &[text(t) as usize]);
                }
                None => {
                    send(r, "doCommandBySelector:", &[intern_sel(c) as usize]);
                }
            }
        }
    }
    fn value(f: Id) -> String {
        string(send(f, "stringValue", &[])).unwrap()
    }

    #[test]
    fn fields_are_written_in_and_left() {
        crate::init_appkit_classes();
        let win = crate::window::create_window("fields", 300, 200);
        let content = send(win, "contentView", &[]);
        let (a, b) = (make_text_field("first", CGRect::new(10.0, 150.0, 100.0, 24.0)), make_text_field("", CGRect::new(10.0, 100.0, 60.0, 24.0)));
        for f in [a, b] {
            send(f, "setEditable:", &[1]);
            send(f, "setBezeled:", &[1]);
            view_add_subview(content, f);
        }
        send(win, "makeFirstResponder:", &[a as usize]);
        let e = send(a, "currentEditor", &[]);
        assert!(!e.is_null() && send(win, "firstResponder", &[]) == e);
        does(win, &["=new"]);
        assert_eq!(value(a), "new", "all of it was chosen, so it is replaced");
        does(win, &["moveToBeginningOfLine:", "=A ", "insertTab:"]);
        assert_eq!(value(a), "A new");
        assert!(send(a, "currentEditor", &[]).is_null() && send(b, "currentEditor", &[]) == e, "Tab goes to the field below, with the window's editor");
        does(win, &["=some words longer than the field"]);
        let clip = props::load(b, "editorClip") as Id;
        assert!(view_bounds_rect(clip as usize).origin.x > 20.0, "the end is in sight: {:?} of {:?}", view_bounds_rect(clip as usize), view(e).map(|v| v.frame));
        send(b, "setStringValue:", &[text("told") as usize]);
        assert_eq!(string(send(e, "string", &[])).as_deref(), Some("told"));
        does(win, &["insertBacktab:"]);
        assert!(send(a, "currentEditor", &[]) == e && value(b) == "told");
        send(win, "makeFirstResponder:", &[0]);
        assert!(send(a, "currentEditor", &[]).is_null() && value(a) == "A new");
    }

    #[test]
    fn is_field_editor_bool_does_not_collide_with_owner_slot() {
        let _key = crate::KEY_WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        crate::init_appkit_classes();
        let tv = send(send(class("NSTextView"), "alloc", &[]), "init", &[]);
        send(tv, "setFieldEditor:", &[1]);
        assert!(asks(tv, "isFieldEditor", &[]));
        // Must not treat the boolean `fieldEditor = 1` as an owner NSControl pointer.
        assert!(of(tv).is_null());
    }
}
