//! `NSTextInputContext`: what stands between a view that takes text and the keyboard. The
//! desktop gives finished characters, so nothing is ever marked as still being composed.

use obuntu_abi_foundation::attributed::NSRange;
use obuntu_abi_foundation::props::{self, Kind};
use obuntu_abi_foundation::support::*;
use obuntu_abi_objc::runtime::ObjcClass;

pub(crate) const NOWHERE: NSRange = NSRange { location: isize::MAX as usize, length: 0 };

/// Whether a responder takes text the way input methods give it.
fn takes_text(o: Id) -> bool {
    responds(o, "insertText:replacementRange:")
}
/// Gives text to whoever takes it.
pub(crate) fn insert(to: Id, text: Id) {
    if takes_text(to) {
        send(to, "insertText:replacementRange:", &[text as usize, NOWHERE.location, NOWHERE.length]);
    } else if responds(to, "insertText:") {
        send(to, "insertText:", &[text as usize]);
    }
}

/// The context of a view: always the same, and only for one that takes text.
extern "C-unwind" fn context_of(view: Id, _: Sel) -> Id {
    if !takes_text(view) {
        return NIL;
    }
    let had = props::load(view, "inputContext") as Id;
    if !had.is_null() {
        return had;
    }
    let made = objc_autorelease(send(send(class("NSTextInputContext"), "alloc", &[]), "initWithClient:", &[view as usize]));
    props::store(view, "inputContext", Kind::Strong, made as u64);
    made
}
extern "C-unwind" fn init(this: Id, _: Sel, client: Id) -> Id {
    // The view keeps its context, so the context does not keep the view.
    props::store(this, "client", Kind::Assign, client as u64);
    this
}
extern "C-unwind" fn client(this: Id, _: Sel) -> Id {
    props::load(this, "client") as Id
}
extern "C-unwind" fn current(_: Id, _: Sel) -> Id {
    let window = send(crate::app::shared_application(), "keyWindow", &[]);
    let first = if window.is_null() { NIL } else { send(window, "firstResponder", &[]) };
    if first.is_null() || !responds(first, "inputContext") { NIL } else { send(first, "inputContext", &[]) }
}
/// Whether the event became text or a command.
extern "C-unwind" fn handle(this: Id, _: Sel, event: Id) -> bool {
    const KEY_DOWN: usize = 10;
    const COMMAND: usize = 1 << 20;
    let client = client(this, std::ptr::null());
    if client.is_null() || send(event, "type", &[]) as usize != KEY_DOWN || send(event, "modifierFlags", &[]) as usize & COMMAND != 0 {
        return false;
    }
    send(client, "interpretKeyEvents:", &[array(vec![event]) as usize]);
    true
}
extern "C-unwind" fn nothing(_: Id, _: Sel) {
    // There is no text being composed that this could end, and no window of an input method to move.
}
extern "C-unwind" fn sources(_: Id, _: Sel) -> Id {
    array(crate::keyboard_layout::source_names().iter().map(|n| text(n)).collect())
}
extern "C-unwind" fn source(_: Id, _: Sel) -> Id {
    text(&crate::keyboard_layout::current_source_name())
}

pub fn register() {
    let c = class("NSTextInputContext");
    methods(c, &[
        ("initWithClient:", init as P),
        ("client", client as P),
        ("handleEvent:", handle as P),
        ("activate", nothing as P),
        ("deactivate", nothing as P),
        ("discardMarkedText", nothing as P),
        ("invalidateCharacterCoordinates", nothing as P),
        ("keyboardInputSources", sources as P),
        ("selectedKeyboardInputSource", source as P),
    ]);
    class_methods(c, &[("currentInputContext", current as P)]);
    let c = c as *mut ObjcClass;
    props::property(c, "acceptsGlyphInfo", Kind::Int, None, 0);
    props::property(c, "allowedInputSourceLocales", Kind::Copy, None, 0);
    methods(class("NSView"), &[("inputContext", context_of as P)]);
}
