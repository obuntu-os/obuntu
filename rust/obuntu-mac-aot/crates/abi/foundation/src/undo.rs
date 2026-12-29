//! `NSUndoManager`: changes that can be taken back, in groups.

use crate::support::*;
use obuntu_abi_objc::runtime::objc_msgSend;
use std::ffi::c_void;
use std::sync::Arc;

#[derive(Clone)]
enum Action {
    Message { target: Weak, selector: usize, argument: Held },
    Block { target: Weak, handler: Held },
    Invocation(Held),
    Function { target: Weak, run: Arc<dyn Fn(u64) + Send + Sync> },
    Group(Group),
}
impl Action {
    fn is_for(&self, o: Id) -> bool {
        match self {
            Action::Message { target, .. } | Action::Block { target, .. } | Action::Function { target, .. } => target.get() == o,
            Action::Invocation(i) => send(i.get(), "target", &[]) == o,
            Action::Group(_) => false,
        }
    }
    fn run(&self) {
        match self {
            Action::Message { target, selector, argument } => {
                let t = target.get();
                if !t.is_null() {
                    objc_msgSend(t, *selector as Sel, argument.get() as usize, 0, 0, 0);
                }
            }
            Action::Block { target, handler } => {
                let t = target.get();
                if !t.is_null() {
                    call(handler.get(), &[t as u64]);
                }
            }
            Action::Invocation(i) => {
                send(i.get(), "invoke", &[]);
            }
            Action::Function { target, run } => {
                let t = target.get();
                if !t.is_null() {
                    run(t as u64);
                }
            }
            Action::Group(g) => g.run(),
        }
    }
}
#[derive(Clone, Default)]
struct Group {
    actions: Vec<Action>,
    name: String,
    discardable: bool,
}
impl Group {
    fn run(&self) {
        self.actions.iter().rev().for_each(Action::run);
    }
    fn forget(&mut self, o: Id) {
        self.actions.retain(|a| !a.is_for(o));
        for a in &mut self.actions {
            if let Action::Group(g) = a {
                g.forget(o);
            }
        }
        self.actions.retain(|a| !matches!(a, Action::Group(g) if g.actions.is_empty()));
    }
}
#[derive(Clone, Copy, Default, PartialEq)]
enum Doing {
    #[default]
    Work,
    Undo,
    Redo,
}
#[derive(Default)]
struct Manager {
    open: Vec<Group>,
    undo: Vec<Group>,
    redo: Vec<Group>,
    doing: Doing,
    disabled: usize,
    levels: usize,
    not_by_event: bool,
    /// How many steps were made by work, not by undoing or redoing.
    made: usize,
    modes: Held,
}
fn state<R>(this: Id, f: impl FnOnce(&mut Manager) -> R) -> R {
    with::<Manager, _>(this, f)
}
/// How many steps of work an undo manager has taken in.
pub fn steps_made(this: Id) -> usize {
    state(this, |m| m.made)
}
fn note(this: Id, what: &str) {
    notify(&format!("NSUndoManager{what}Notification"), this, NIL);
}

fn open(this: Id) {
    note(this, "Checkpoint");
    state(this, |m| m.open.push(Group::default()));
    note(this, "DidOpenUndoGroup");
}
/// Closes the innermost group; the outermost becomes one step to undo or redo.
fn close(this: Id) {
    note(this, "Checkpoint");
    note(this, "WillCloseUndoGroup");
    let _old = state(this, |m| {
        let Some(g) = m.open.pop() else { return Vec::new() };
        if g.actions.is_empty() {
            return Vec::new();
        }
        if let Some(outer) = m.open.last_mut() {
            outer.discardable |= g.discardable;
            outer.actions.push(Action::Group(g));
            return Vec::new();
        }
        m.made += (m.doing == Doing::Work) as usize;
        let list = if m.doing == Doing::Undo { &mut m.redo } else { &mut m.undo };
        list.push(g);
        let extra = if m.levels == 0 { 0 } else { list.len().saturating_sub(m.levels) };
        list.drain(..extra).collect()
    });
    note(this, "DidCloseUndoGroup");
}
extern "C-unwind" fn u_open(this: Id, _: Sel) {
    open(this);
}
extern "C-unwind" fn u_close(this: Id, _: Sel) {
    if state(this, |m| m.open.is_empty()) {
        crate::extras::raise("NSInternalInconsistencyException", "endUndoGrouping called with no matching begin");
        return;
    }
    close(this);
}
/// Ends the group that was opened for this turn of the run loop.
extern "C-unwind" fn u_close_event(this: Id, _: Sel) {
    if state(this, |m| m.open.len() == 1 && m.doing == Doing::Work) {
        close(this);
    }
}

fn add(this: Id, action: Action) {
    let (disabled, idle, by_event) = state(this, |m| (m.disabled > 0, m.open.is_empty(), !m.not_by_event));
    if disabled {
        return;
    }
    if idle {
        if !by_event {
            crate::extras::raise("NSInternalInconsistencyException", "must begin a group before registering undo");
            return;
        }
        open(this);
        crate::nsobject_ext::perform_soon(this, "_obuntuCloseEventGroup");
    }
    let _redo = state(this, |m| {
        if let Some(g) = m.open.last_mut() {
            g.actions.push(action);
        }
        // New work leaves nothing to do again.
        if m.doing == Doing::Work { std::mem::take(&mut m.redo) } else { Vec::new() }
    });
}
extern "C-unwind" fn u_register(this: Id, _: Sel, target: Id, selector: Sel, argument: Id) {
    add(this, Action::Message { target: Weak::new(target), selector: selector as usize, argument: Held::new(argument) });
}
extern "C-unwind" fn u_register_block(this: Id, _: Sel, target: Id, handler: Id) {
    add(this, Action::Block { target: Weak::new(target), handler: keep_block(handler) });
}

/// Has `run` called with `target` to undo what is being done, for Swift.
pub fn register_undo(manager: *mut c_void, target: *mut c_void, run: Arc<dyn Fn(u64) + Send + Sync>) {
    add(manager, Action::Function { target: Weak::new(target), run });
}

/// Takes messages in place of an object, for the manager to send it later.
#[derive(Default)]
struct Recorder(Held, Held);
extern "C-unwind" fn u_prepare(this: Id, _: Sel, target: Id) -> Id {
    make(class("NSUndoManagerProxy"), Recorder(Held::new(this), Held::new(target)))
}
extern "C-unwind" fn r_signature(this: Id, _: Sel, selector: Sel) -> Id {
    let target = with::<Recorder, _>(this, |r| r.1.clone());
    send(target.get(), "methodSignatureForSelector:", &[selector as usize])
}
extern "C-unwind" fn r_forward(this: Id, _: Sel, invocation: Id) {
    let (manager, target) = with::<Recorder, _>(this, |r| (r.0.clone(), r.1.clone()));
    send(invocation, "setTarget:", &[target.get() as usize]);
    send(invocation, "retainArguments", &[]);
    add(manager.get(), Action::Invocation(Held::new(invocation)));
}

fn go(this: Id, doing: Doing) {
    let what = if doing == Doing::Undo { "Undo" } else { "Redo" };
    note(this, "Checkpoint");
    // Work under way keeps its groups; what this step registers goes to the other list.
    let taken = state(this, |m| {
        let g = if doing == Doing::Undo { m.undo.pop() } else { m.redo.pop() }?;
        Some((g, std::mem::take(&mut m.open), std::mem::replace(&mut m.doing, doing)))
    });
    let Some((group, open_groups, before)) = taken else { return };
    note(this, &format!("Will{what}Change"));
    open(this);
    state(this, |m| {
        if let Some(g) = m.open.last_mut() {
            g.name = group.name.clone();
        }
    });
    pooled(|| group.run());
    while state(this, |m| !m.open.is_empty()) {
        close(this);
    }
    state(this, |m| (m.open, m.doing) = (open_groups, before));
    note(this, &format!("Did{what}Change"));
}
extern "C-unwind" fn u_undo_nested(this: Id, _: Sel) {
    // Inside a group, its last closed part is what is undone.
    let part = state(this, |m| {
        let g = m.open.last_mut()?;
        let i = g.actions.iter().rposition(|a| matches!(a, Action::Group(_)))?;
        match g.actions.remove(i) {
            Action::Group(g) => Some(g),
            _ => None,
        }
    });
    if let Some(g) = part {
        state(this, |m| m.undo.push(g));
    }
    go(this, Doing::Undo);
}
extern "C-unwind" fn u_undo(this: Id, _: Sel) {
    match state(this, |m| m.open.len()) {
        0 => (),
        1 => close(this),
        _ => {
            crate::extras::raise("NSInternalInconsistencyException", "undo was called with too many nested undo groups");
            return;
        }
    }
    go(this, Doing::Undo);
}
extern "C-unwind" fn u_redo(this: Id, _: Sel) {
    go(this, Doing::Redo);
}
extern "C-unwind" fn u_can_undo(this: Id, _: Sel) -> bool {
    state(this, |m| !m.undo.is_empty() || m.open.iter().any(|g| !g.actions.is_empty()))
}
extern "C-unwind" fn u_can_redo(this: Id, _: Sel) -> bool {
    note(this, "Checkpoint");
    state(this, |m| !m.redo.is_empty())
}
extern "C-unwind" fn u_undoing(this: Id, _: Sel) -> bool {
    state(this, |m| m.doing == Doing::Undo)
}
extern "C-unwind" fn u_redoing(this: Id, _: Sel) -> bool {
    state(this, |m| m.doing == Doing::Redo)
}
extern "C-unwind" fn u_level(this: Id, _: Sel) -> isize {
    state(this, |m| m.open.len() as isize)
}
extern "C-unwind" fn u_disable(this: Id, _: Sel) {
    state(this, |m| m.disabled += 1);
}
extern "C-unwind" fn u_enable(this: Id, _: Sel) {
    if !state(this, |m| m.disabled.checked_sub(1).map(|n| m.disabled = n).is_some()) {
        crate::extras::raise("NSInternalInconsistencyException", "enableUndoRegistration without a matching disable");
    }
}
extern "C-unwind" fn u_enabled(this: Id, _: Sel) -> bool {
    state(this, |m| m.disabled == 0)
}
extern "C-unwind" fn u_by_event(this: Id, _: Sel) -> bool {
    state(this, |m| !m.not_by_event)
}
extern "C-unwind" fn u_set_by_event(this: Id, _: Sel, on: bool) {
    state(this, |m| m.not_by_event = !on);
}
extern "C-unwind" fn u_levels(this: Id, _: Sel) -> usize {
    state(this, |m| m.levels)
}
extern "C-unwind" fn u_set_levels(this: Id, _: Sel, n: usize) {
    let _old: Vec<Group> = state(this, |m| {
        m.levels = n;
        let mut old = Vec::new();
        for list in [&mut m.undo, &mut m.redo] {
            let extra = if n == 0 { 0 } else { list.len().saturating_sub(n) };
            old.extend(list.drain(..extra));
        }
        old
    });
}
extern "C-unwind" fn u_modes(this: Id, _: Sel) -> Id {
    let m = state(this, |m| m.modes.clone()).get();
    if m.is_null() { array(vec![text("kCFRunLoopDefaultMode")]) } else { m }
}
extern "C-unwind" fn u_set_modes(this: Id, _: Sel, modes: Id) {
    let modes = Held::new(modes);
    let _old = state(this, |m| std::mem::replace(&mut m.modes, modes));
}
extern "C-unwind" fn u_clear(this: Id, _: Sel) {
    let _old = state(this, |m| {
        m.disabled = 0;
        (std::mem::take(&mut m.open), std::mem::take(&mut m.undo), std::mem::take(&mut m.redo))
    });
}
extern "C-unwind" fn u_clear_target(this: Id, _: Sel, target: Id) {
    // Worked on outside the lock, as letting go of actions can run anything.
    let (mut open, mut undo, mut redo) = state(this, |m| (std::mem::take(&mut m.open), std::mem::take(&mut m.undo), std::mem::take(&mut m.redo)));
    for g in open.iter_mut().chain(&mut undo).chain(&mut redo) {
        g.forget(target);
    }
    undo.retain(|g| !g.actions.is_empty());
    redo.retain(|g| !g.actions.is_empty());
    state(this, |m| (m.open, m.undo, m.redo) = (open, undo, redo));
}

/// The step that naming applies to: the one being made, or the last made.
fn latest(m: &mut Manager) -> Option<&mut Group> {
    if m.open.is_empty() { m.undo.last_mut() } else { m.open.first_mut() }
}
extern "C-unwind" fn u_set_name(this: Id, _: Sel, name: Id) {
    let name = string(name).unwrap_or_default();
    state(this, |m| {
        if let Some(g) = latest(m) {
            g.name = name;
        }
    });
}
extern "C-unwind" fn u_set_discardable(this: Id, _: Sel, on: bool) {
    state(this, |m| {
        if let Some(g) = latest(m) {
            g.discardable = on;
        }
    });
}
extern "C-unwind" fn u_undo_discardable(this: Id, _: Sel) -> bool {
    state(this, |m| m.undo.last().is_some_and(|g| g.discardable))
}
extern "C-unwind" fn u_redo_discardable(this: Id, _: Sel) -> bool {
    state(this, |m| m.redo.last().is_some_and(|g| g.discardable))
}
extern "C-unwind" fn u_undo_name(this: Id, _: Sel) -> Id {
    text(&state(this, |m| {
        let open = m.open.first().filter(|g| m.doing == Doing::Work && !g.actions.is_empty());
        open.or(m.undo.last()).map_or(String::new(), |g| g.name.clone())
    }))
}
extern "C-unwind" fn u_redo_name(this: Id, _: Sel) -> Id {
    text(&state(this, |m| m.redo.last().map_or(String::new(), |g| g.name.clone())))
}
fn title(verb: &str, name: Id) -> Id {
    let name = string(name).unwrap_or_default();
    text(format!("{verb} {name}").trim_end())
}
extern "C-unwind" fn u_undo_title_for(_: Id, _: Sel, name: Id) -> Id {
    title("Undo", name)
}
extern "C-unwind" fn u_redo_title_for(_: Id, _: Sel, name: Id) -> Id {
    title("Redo", name)
}
extern "C-unwind" fn u_undo_title(this: Id, s: Sel) -> Id {
    send(this, "undoMenuTitleForUndoActionName:", &[u_undo_name(this, s) as usize])
}
extern "C-unwind" fn u_redo_title(this: Id, s: Sel) -> Id {
    send(this, "redoMenuTitleForUndoActionName:", &[u_redo_name(this, s) as usize])
}

pub fn register() {
    let c = define::<Manager>("NSUndoManager", "NSObject");
    methods(c, &[
        ("init", init::<Manager> as P),
        ("beginUndoGrouping", u_open as P),
        ("endUndoGrouping", u_close as P),
        ("_obuntuCloseEventGroup", u_close_event as P),
        ("groupingLevel", u_level as P),
        ("registerUndoWithTarget:selector:object:", u_register as P),
        ("registerUndoWithTarget:handler:", u_register_block as P),
        ("prepareWithInvocationTarget:", u_prepare as P),
        ("undo", u_undo as P),
        ("redo", u_redo as P),
        ("undoNestedGroup", u_undo_nested as P),
        ("canUndo", u_can_undo as P),
        ("canRedo", u_can_redo as P),
        ("isUndoing", u_undoing as P),
        ("isRedoing", u_redoing as P),
        ("disableUndoRegistration", u_disable as P),
        ("enableUndoRegistration", u_enable as P),
        ("isUndoRegistrationEnabled", u_enabled as P),
        ("groupsByEvent", u_by_event as P),
        ("setGroupsByEvent:", u_set_by_event as P),
        ("levelsOfUndo", u_levels as P),
        ("setLevelsOfUndo:", u_set_levels as P),
        ("runLoopModes", u_modes as P),
        ("setRunLoopModes:", u_set_modes as P),
        ("removeAllActions", u_clear as P),
        ("removeAllActionsWithTarget:", u_clear_target as P),
        ("setActionName:", u_set_name as P),
        ("undoActionName", u_undo_name as P),
        ("redoActionName", u_redo_name as P),
        ("setActionIsDiscardable:", u_set_discardable as P),
        ("undoActionIsDiscardable", u_undo_discardable as P),
        ("redoActionIsDiscardable", u_redo_discardable as P),
        ("undoMenuItemTitle", u_undo_title as P),
        ("redoMenuItemTitle", u_redo_title as P),
        ("undoMenuTitleForUndoActionName:", u_undo_title_for as P),
        ("redoMenuTitleForUndoActionName:", u_redo_title_for as P),
    ]);
    let r = define::<Recorder>("NSUndoManagerProxy", "NSProxy");
    methods(r, &[("methodSignatureForSelector:", r_signature as P), ("forwardInvocation:", r_forward as P)]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static VALUE: Mutex<i32> = Mutex::new(0);
    fn target(manager: Id) -> Id {
        extern "C-unwind" fn set(this: Id, _: Sel, n: Id) {
            change(this, send(n, "intValue", &[]) as i32);
        }
        extern "C-unwind" fn set_int(this: Id, _: Sel, n: i32) {
            let old = std::mem::replace(&mut *VALUE.lock().unwrap(), n);
            let m = with::<Held, _>(this, |m| m.clone());
            send(send(m.get(), "prepareWithInvocationTarget:", &[this as usize]), "setInt:", &[old as usize]);
        }
        let c = define::<Held>("UndoTestTarget", "NSObject");
        methods(c, &[("set:", set as P)]);
        obuntu_abi_objc::runtime::class_addMethod(c as *mut _, obuntu_abi_objc::selector::intern_sel("setInt:"), set_int as P, c"v@:i".as_ptr());
        make(c, Held::new(manager))
    }
    fn change(this: Id, n: i32) {
        let old = std::mem::replace(&mut *VALUE.lock().unwrap(), n);
        let m = with::<Held, _>(this, |m| m.clone());
        let old = objc_autorelease(crate::values::nsnumber_int(old as i64));
        send(m.get(), "registerUndoWithTarget:selector:object:", &[this as usize, obuntu_abi_objc::selector::intern_sel("set:") as usize, old as usize]);
    }

    #[test]
    fn changes_are_undone_and_done_again() {
        crate::init_foundation_classes();
        let m = objc_autorelease(obuntu_abi_objc::runtime::objc_alloc_init(crate::payload::get_class("NSUndoManager")));
        send(m, "setGroupsByEvent:", &[0]);
        let t = target(m);
        let value = || *VALUE.lock().unwrap();
        let step = |n: i32, name: &str| {
            send(m, "beginUndoGrouping", &[]);
            change(t, n);
            send(m, "setActionName:", &[text(name) as usize]);
            send(m, "endUndoGrouping", &[]);
        };
        step(1, "One");
        step(2, "Two");
        assert_eq!(string(send(m, "undoMenuItemTitle", &[])).unwrap(), "Undo Two");
        send(m, "undo", &[]);
        assert_eq!((value(), asks(m, "canRedo", &[])), (1, true));
        assert_eq!(string(send(m, "redoActionName", &[])).unwrap(), "Two");
        send(m, "undo", &[]);
        assert_eq!((value(), asks(m, "canUndo", &[])), (0, false));
        send(m, "redo", &[]);
        send(m, "redo", &[]);
        assert_eq!((value(), asks(m, "canRedo", &[])), (2, false));
        send(m, "undo", &[]);
        step(5, "Five");
        assert!(!asks(m, "canRedo", &[]), "new work ends redoing");
        // Two changes in one group go together, and so do groups within groups.
        send(m, "beginUndoGrouping", &[]);
        change(t, 6);
        step(7, "Seven");
        send(m, "endUndoGrouping", &[]);
        send(m, "undo", &[]);
        assert_eq!(value(), 5);

        send(m, "beginUndoGrouping", &[]);
        send(t, "setInt:", &[40]);
        send(m, "endUndoGrouping", &[]);
        assert_eq!(value(), 40);
        send(m, "undo", &[]);
        assert_eq!(value(), 5);
        send(m, "redo", &[]);
        assert_eq!(value(), 40);
        send(m, "removeAllActionsWithTarget:", &[t as usize]);
        assert!(!asks(m, "canUndo", &[]));
    }
}
