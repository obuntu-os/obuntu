//! Where in a document coding is: a chain of keys and positions.

use super::protocols;
use crate::rt::*;
use crate::stdlib::{self, SwiftString};
use crate::swiftcc::SwiftFrame;
use std::ffi::c_void;
use std::sync::{Arc, OnceLock};

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub text: String,
    pub int: Option<i64>,
}

impl Item {
    pub fn index(i: usize) -> Item {
        Item { text: format!("Index {i}"), int: Some(i as i64) }
    }
    pub fn named(text: &str) -> Item {
        Item { text: text.to_owned(), int: None }
    }
    /// What the app's key at `key` says it is called.
    pub fn of_key(key: u64, ty: u64, coding_key: u64) -> Item {
        let p = protocols::coding_key();
        let s = call(p.witness(coding_key, protocols::KEY_STRING), key, 0, &[ty, coding_key]).ints;
        let i = call(p.witness(coding_key, protocols::KEY_INT), key, 0, &[ty, coding_key]).ints;
        let s = SwiftString { count_and_flags: s[0], object: s[1] };
        let text = s.to_utf8_string();
        crate::heap::swift_bridgeObjectRelease(s.object as *mut c_void);
        Item { text, int: (i[1] & 1 == 0).then_some(i[0] as i64) }
    }
}

/// The items from the document's root to a place in it.
#[derive(Clone, Default)]
pub struct Path(Option<Arc<(Path, Item)>>);

impl Path {
    pub fn then(&self, item: Item) -> Path {
        Path(Some(Arc::new((self.clone(), item))))
    }
    fn items(&self) -> Vec<Item> {
        let (mut out, mut at) = (Vec::new(), self);
        while let Some(link) = &at.0 {
            out.push(link.1.clone());
            at = &link.0;
        }
        out.reverse();
        out
    }
    /// A Swift `[any CodingKey]` (+1).
    pub fn to_swift(&self) -> u64 {
        let items = self.items();
        let a = stdlib::swift_allocate_uninitialized_array(items.len(), protocols::any_coding_key() as *const c_void);
        let (md, table) = key_type();
        for (i, item) in items.into_iter().enumerate() {
            let p = a.elem_ptr as u64 + 40 * i as u64;
            wr64(p, key_class().make(item));
            wr64(p + 24, md);
            wr64(p + 32, table);
        }
        a.array_storage as u64
    }
}

fn key_class() -> &'static BoxClass<Item> {
    static C: OnceLock<BoxClass<Item>> = OnceLock::new();
    C.get_or_init(|| BoxClass::new("_CodingPathItem"))
}

/// The runtime's own `CodingKey` type, a reference to an [`Item`], and its witness table.
fn key_type() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| {
        let p = protocols::coding_key();
        let proto = p.current_descriptor();
        let md = protocols::reference_struct("_CodingKey", "10Foundation12_CodingKeyRTV");
        let c = crate::conformance::define(descriptor_of(md), proto, None, |_| {
            let p = protocols::coding_key();
            vec![
                (p.slot(protocols::KEY_STRING), crate::swift_entry_addr!(obuntu_aot_codable_key_string) as u64),
                (p.slot(protocols::KEY_FROM_STRING), crate::swift_entry_addr!(obuntu_aot_codable_key_from_string) as u64),
                (p.slot(protocols::KEY_INT), crate::swift_entry_addr!(obuntu_aot_codable_key_int) as u64),
                (p.slot(protocols::KEY_FROM_INT), crate::swift_entry_addr!(obuntu_aot_codable_key_from_int) as u64),
            ]
        });
        debug_assert!(c != 0);
        (md, conforms(md, proto))
    })
}

fn own(f: &SwiftFrame) -> &'static Item {
    key_class().get(rd64(f.self_)).unwrap_or_else(|| fatal("a coding path item lost its contents"))
}
extern "C" fn key_string(f: &mut SwiftFrame) {
    let s = SwiftString::from_bytes(own(f).text.as_bytes());
    f.ret2(s.count_and_flags, s.object);
}
extern "C" fn key_int(f: &mut SwiftFrame) {
    match own(f).int {
        Some(i) => f.ret2(i as u64, 0),
        None => f.ret2(0, 1),
    }
}
extern "C" fn key_from_string(f: &mut SwiftFrame) {
    let s = SwiftString { count_and_flags: f.arg(0), object: f.arg(1) };
    wr64(f.indirect, key_class().make(Item::named(&s.to_utf8_string())));
    crate::heap::swift_bridgeObjectRelease(s.object as *mut c_void);
}
extern "C" fn key_from_int(f: &mut SwiftFrame) {
    wr64(f.indirect, key_class().make(Item { text: (f.arg(0) as i64).to_string(), int: Some(f.arg(0) as i64) }));
}
crate::swift_entry!(obuntu_aot_codable_key_string, key_string);
crate::swift_entry!(obuntu_aot_codable_key_int, key_int);
crate::swift_entry!(obuntu_aot_codable_key_from_string, key_from_string);
crate::swift_entry!(obuntu_aot_codable_key_from_int, key_from_int);
