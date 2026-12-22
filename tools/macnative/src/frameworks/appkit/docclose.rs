//! NSDocument change tracking and closing: `updateChangeCount:`, the unsaved-changes prompt
//! (`canCloseDocumentWithDelegate:...`), and NSDocumentController's close-all / review-all.

use super::support::*;
use crate::frameworks::objc;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

/// Net unsaved changes per document. Undoing past the last save counts as a change too,
/// so only exactly zero means "nothing to save".
static CHANGES: LazyLock<Mutex<HashMap<u64, i64>>> = LazyLock::new(Default::default);

fn changes(doc: u64) -> i64 {
    CHANGES.lock().unwrap_or_else(|e| e.into_inner()).get(&doc).copied().unwrap_or(0)
}

pub fn forget(doc: u64) {
    CHANGES.lock().unwrap_or_else(|e| e.into_inner()).remove(&doc);
}

unsafe extern "C" fn update_change_count(this: u64, _: u64, change: u64) {
    let mut g = CHANGES.lock().unwrap_or_else(|e| e.into_inner());
    let n = g.entry(this).or_insert(0);
    // The low byte is the change; NSChangeDiscardable (256) marks one that needs no saving.
    match change & 0xff {
        _ if change & 0x100 != 0 => {}
        0 | 5 => *n += 1,        // NSChangeDone, NSChangeRedone
        1 => *n -= 1,            // NSChangeUndone
        2 => *n = 0,             // NSChangeCleared
        3 => *n = n.abs().max(1), // NSChangeReadOtherContents: differs from the file
        _ => {}                  // NSChangeAutosaved: still differs from the user's file
    }
}
unsafe extern "C" fn is_edited(this: u64, _: u64) -> u64 {
    (changes(this) != 0) as u64
}

fn edited(doc: u64) -> bool {
    unsafe { objc::msg_send(doc, "isDocumentEdited", &[]) & 0xff != 0 }
}

/// Ask what to do with a changed document. True when it may close.
fn ask_to_close(doc: u64) -> bool {
    const SAVE: &str = "saveDocumentWithDelegate:didSaveSelector:contextInfo:";
    let name = text(unsafe { objc::msg_send(doc, "displayName", &[]) });
    let can_save = responds(doc, SAVE);
    let alert = unsafe { objc::msg_send(objc::msg_send(class("NSAlert"), "alloc", &[]), "init", &[]) };
    let (title, info) = if can_save {
        (format!("Do you want to save the changes made to “{name}”?"), "Your changes will be lost if you don’t save them.")
    } else {
        (format!("Close “{name}” without saving?"), "Its unsaved changes will be lost.")
    };
    let buttons: &[&str] = if can_save { &["Save", "Cancel", "Don’t Save"] } else { &["Cancel", "Don’t Save"] };
    let picked = unsafe {
        objc::msg_send(alert, "setMessageText:", &[ns(&title)]);
        objc::msg_send(alert, "setInformativeText:", &[ns(info)]);
        for b in buttons {
            objc::msg_send(alert, "addButtonWithTitle:", &[ns(b)]);
        }
        let r = objc::msg_send(alert, "runModal", &[]) as i64 - 1000;
        objc::msg_send(alert, "release", &[]);
        r
    };
    match usize::try_from(picked).ok().and_then(|i| buttons.get(i)).copied() {
        Some("Save") => {
            unsafe { objc::msg_send(doc, SAVE, &[0, 0, 0]) };
            !edited(doc)
        }
        Some("Don’t Save") => true,
        _ => false,
    }
}

unsafe extern "C" fn can_close(this: u64, _: u64, delegate: u64, sel: u64, ctx: u64) {
    let ok = !edited(this) || ask_to_close(this);
    if delegate != 0 && sel != 0 {
        unsafe { objc::msg_send_sel(delegate, sel, &[this, ok as u64, ctx]) };
    }
}

/// One close-all or review-all in progress. Each document answers through
/// `_document:shouldClose:contextInfo:`, at once or later (sheets, app overrides).
struct Walk {
    controller: u64,
    left: Vec<u64>,
    close: bool,
    delegate: u64,
    sel: u64,
    ctx: u64,
}
static WALKS: LazyLock<Mutex<HashMap<u64, Walk>>> = LazyLock::new(Default::default);

fn start(controller: u64, docs: Vec<u64>, close: bool, delegate: u64, sel: u64, ctx: u64) {
    for d in &docs {
        retain_obj(*d);
    }
    retain_obj(delegate);
    let walker = unsafe { objc::msg_send(objc::msg_send(class("_ObuntuDocumentWalk"), "alloc", &[]), "init", &[]) };
    WALKS.lock().unwrap_or_else(|e| e.into_inner()).insert(walker, Walk { controller, left: docs, close, delegate, sel, ctx });
    step(walker);
}

fn step(walker: u64) {
    let next = WALKS.lock().unwrap_or_else(|e| e.into_inner()).get(&walker).map(|w| w.left.last().copied());
    match next {
        Some(Some(doc)) => {
            let sel = objc::selector("_document:shouldClose:contextInfo:");
            unsafe { objc::msg_send(doc, "canCloseDocumentWithDelegate:shouldCloseSelector:contextInfo:", &[walker, sel, 0]) };
        }
        Some(None) => finish(walker, true),
        None => {}
    }
}

fn finish(walker: u64, all: bool) {
    let Some(w) = WALKS.lock().unwrap_or_else(|e| e.into_inner()).remove(&walker) else { return };
    if w.delegate != 0 && w.sel != 0 {
        unsafe { objc::msg_send_sel(w.delegate, w.sel, &[w.controller, all as u64, w.ctx]) };
    }
    for d in w.left {
        release_obj(d);
    }
    release_obj(w.delegate);
    release_obj(walker);
}

unsafe extern "C" fn walk_answer(this: u64, _: u64, doc: u64, should_close: u64, _ctx: u64) {
    if should_close & 0xff == 0 {
        return finish(this, false);
    }
    let close = {
        let mut g = WALKS.lock().unwrap_or_else(|e| e.into_inner());
        let Some(w) = g.get_mut(&this) else { return };
        if w.left.last() != Some(&doc) {
            return;
        }
        w.left.pop();
        w.close
    };
    if close {
        unsafe { objc::msg_send(doc, "close", &[]) };
    }
    release_obj(doc);
    step(this);
}

fn documents(dc: u64) -> Vec<u64> {
    let arr = unsafe { objc::msg_send(dc, "documents", &[]) };
    let n = if arr == 0 { 0 } else { unsafe { objc::msg_send(arr, "count", &[]) } };
    (0..n).map(|i| unsafe { objc::msg_send(arr, "objectAtIndex:", &[i]) }).collect()
}
unsafe extern "C" fn dc_close_all(this: u64, _: u64, delegate: u64, sel: u64, ctx: u64) {
    start(this, documents(this), true, delegate, sel, ctx);
}
unsafe extern "C" fn dc_review(this: u64, _: u64, _title: u64, _cancellable: u64, delegate: u64, sel: u64, ctx: u64) {
    start(this, documents(this).into_iter().filter(|d| edited(*d)).collect(), false, delegate, sel, ctx);
}
unsafe extern "C" fn dc_has_edited(this: u64, _: u64) -> u64 {
    documents(this).into_iter().any(edited) as u64
}

/// Quitting asks about every changed document first. False when there is none to ask about.
pub fn review_before_quit(app: u64) -> bool {
    let dc = unsafe { objc::msg_send(class("NSDocumentController"), "sharedDocumentController", &[]) };
    let docs: Vec<u64> = documents(dc).into_iter().filter(|d| edited(*d)).collect();
    if docs.is_empty() {
        return false;
    }
    start(dc, docs, false, app, objc::selector("_documentController:didReviewAll:contextInfo:"), 0);
    true
}

pub fn register() {
    let _ = sub("_ObuntuDocumentWalk", "NSObject").inst("_document:shouldClose:contextInfo:", walk_answer as *const (), "v@:@B^v");
    let doc = class("NSDocument");
    let dc = class("NSDocumentController");
    let add = |c: u64, s: &str, f: *const (), t: &str| {
        objc::add_method(c, s, f as u64, t, false);
    };
    add(doc, "updateChangeCount:", update_change_count as *const (), "v@:Q");
    add(doc, "isDocumentEdited", is_edited as *const (), "B@:");
    add(doc, "hasUnautosavedChanges", is_edited as *const (), "B@:");
    add(doc, "canCloseDocumentWithDelegate:shouldCloseSelector:contextInfo:", can_close as *const (), "v@:@:^v");
    add(dc, "closeAllDocumentsWithDelegate:didCloseAllSelector:contextInfo:", dc_close_all as *const (), "v@:@:^v");
    add(dc, "reviewUnsavedDocumentsWithAlertTitle:cancellable:delegate:didReviewAllSelector:contextInfo:", dc_review as *const (), "v@:@B@:^v");
    add(dc, "hasEditedDocuments", dc_has_edited as *const (), "B@:");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering::SeqCst};

    static ANSWER: AtomicU64 = AtomicU64::new(9);
    unsafe extern "C" fn did_close_all(_: u64, _: u64, _dc: u64, all: u64, _ctx: u64) {
        ANSWER.store(all & 0xff, SeqCst);
    }
    /// A document whose app refuses to close it while it has changes.
    unsafe extern "C" fn refuse_if_edited(this: u64, _: u64, delegate: u64, sel: u64, ctx: u64) {
        unsafe { objc::msg_send_sel(delegate, sel, &[this, !edited(this) as u64, ctx]) };
    }

    #[test]
    fn closing_all_documents_respects_unsaved_changes() {
        crate::frameworks::appkit::ensure();
        let _ = sub("_TestCloseDelegate", "NSObject").inst("dc:didCloseAll:ctx:", did_close_all as *const (), "v@:@B^v");
        let _ = sub("_TestDoc", "NSDocument").inst("canCloseDocumentWithDelegate:shouldCloseSelector:contextInfo:", refuse_if_edited as *const (), "v@:@:^v");
        let new = |c: &str| unsafe { objc::msg_send(objc::msg_send(class(c), "alloc", &[]), "init", &[]) };
        let (dc, delegate) = (new("NSDocumentController"), new("_TestCloseDelegate"));
        let (a, b) = (new("_TestDoc"), new("_TestDoc"));
        let send = |o: u64, s: &str, args: &[u64]| unsafe { objc::msg_send(o, s, args) };
        send(dc, "addDocument:", &[a]);
        send(dc, "addDocument:", &[b]);
        assert!(!edited(a));
        send(a, "updateChangeCount:", &[0]);
        assert!(edited(a) && send(dc, "hasEditedDocuments", &[]) & 0xff == 1);
        let close_all = || send(dc, "closeAllDocumentsWithDelegate:didCloseAllSelector:contextInfo:", &[delegate, objc::selector("dc:didCloseAll:ctx:"), 0]);

        close_all();
        assert_eq!(ANSWER.load(SeqCst), 0, "a refused document stops the walk");
        assert_eq!(documents(dc), vec![a], "the unchanged one closed, the changed one stayed");

        send(a, "updateChangeCount:", &[1]); // undone: nothing left to save
        assert!(!edited(a));
        close_all();
        assert_eq!(ANSWER.load(SeqCst), 1);
        assert!(documents(dc).is_empty());
    }
}
