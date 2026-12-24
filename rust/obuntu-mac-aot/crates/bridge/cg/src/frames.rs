//! The last picture a program's own renderer (Metal, OpenGL) made for a layer or a view, which is
//! what is there whenever that is drawn.

use crate::types::CGImage;
use obuntu_abi_foundation::support::{Id, Weak};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

static LAST: Mutex<Option<HashMap<usize, (Weak, Arc<CGImage>)>>> = Mutex::new(None);

/// Keeps a picture for a layer or view, for as long as that lives.
pub fn keep(owner: usize, picture: Arc<CGImage>) {
    let mut all = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let all = all.get_or_insert_default();
    match all.get_mut(&owner) {
        Some(k) if !k.0.get().is_null() => k.1 = picture,
        _ => {
            all.retain(|_, k| !k.0.get().is_null());
            all.insert(owner, (Weak::new(owner as Id), picture));
        }
    }
}
pub fn last(owner: usize) -> Option<Arc<CGImage>> {
    let all = LAST.lock().unwrap_or_else(|e| e.into_inner());
    all.as_ref()?.get(&owner).filter(|k| !k.0.get().is_null()).map(|k| k.1.clone())
}
