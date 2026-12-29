//! CoreMediaIO's device list: cameras for apps that enumerate them through object properties.

use super::camera::{self, Camera, Source};
use super::devices::camera_transport;
use super::util::*;
use obuntu_bridge_audio::cf;
use obuntu_bridge_audio::guest;
use std::collections::HashMap;
use std::sync::Mutex;

const SYSTEM: u32 = 1;
const FIRST_DEVICE: u32 = 0x2000;

const ERR_UNKNOWN_PROPERTY: i32 = code(b"who?");
const ERR_BAD_SIZE: i32 = code(b"!siz");
const ERR_BAD_OBJECT: i32 = code(b"!obj");
const ERR_ILLEGAL: i32 = code(b"nope");
const ERR_UNSUPPORTED: i32 = code(b"unop");
const DEVICES: u32 = code(b"dev#") as u32;
const GLOBAL: u32 = code(b"glob") as u32;
const WILDCARD: u32 = code(b"****") as u32;
const RUNNING_SOMEWHERE: u32 = code(b"gone") as u32;

const fn code(b: &[u8; 4]) -> i32 {
    i32::from_be_bytes(*b)
}

/// Identifiers stay with a camera while the app runs.
fn object_id(uid: &str) -> u32 {
    static IDS: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let mut ids = lock(&IDS);
    let i = ids.iter().position(|u| u == uid).unwrap_or_else(|| {
        ids.push(uid.to_string());
        ids.len() - 1
    });
    FIRST_DEVICE + i as u32
}

enum Value {
    Ints(Vec<u32>),
    Text(String),
}

fn property(object: u32, selector: u32) -> Result<Value, i32> {
    let cameras = camera::list();
    let int = |v: u32| Ok(Value::Ints(vec![v]));
    if object == SYSTEM {
        return match &selector.to_be_bytes() {
            b"dev#" => Ok(Value::Ints(cameras.iter().map(|c| object_id(&c.uid)).collect())),
            b"dIn " => int(cameras.first().map_or(0, |c| object_id(&c.uid))),
            b"clas" => int(code(b"asys") as u32),
            _ => Err(ERR_UNKNOWN_PROPERTY),
        };
    }
    let c = cameras.iter().find(|c| object_id(&c.uid) == object).ok_or(ERR_BAD_OBJECT)?;
    match &selector.to_be_bytes() {
        b"uid " => Ok(Value::Text(c.uid.clone())),
        b"lnam" => Ok(Value::Text(c.name.clone())),
        b"muid" => Ok(Value::Text(c.model.clone())),
        b"lmak" => Ok(Value::Text(c.maker.clone())),
        b"tran" => int(camera_transport(c)),
        // Only connected cameras are listed.
        b"livn" => int(1),
        b"gone" => int(running_somewhere(c) as u32),
        b"clas" => int(code(b"adev") as u32),
        _ => Err(ERR_UNKNOWN_PROPERTY),
    }
}
fn running_somewhere(c: &Camera) -> bool {
    super::capture::uses_camera(&c.uid) || (c.source != Source::Test && camera::in_use_by_another(c))
}

#[repr(C)]
#[derive(Clone, Copy, PartialEq)]
pub struct Address {
    selector: u32,
    scope: u32,
    element: u32,
}
impl Address {
    fn covers(&self, other: &Address) -> bool {
        let same = |a: u32, b: u32| a == b || a == WILDCARD;
        same(self.selector, other.selector) && same(self.scope, other.scope)
    }
}

unsafe extern "C" fn get_data(object: u32, a: *const Address, _qualifier_size: u32, _qualifier: u64, size: u32, used: *mut u32, data: *mut u8) -> i32 {
    if a.is_null() || data.is_null() {
        return ERR_ILLEGAL;
    }
    let bytes = match property(object, (*a).selector) {
        Err(e) => return e,
        Ok(Value::Ints(v)) => {
            // A short buffer receives as many whole items as fit.
            let n = v.len().min(size as usize / 4);
            if n == 0 && !v.is_empty() {
                return ERR_BAD_SIZE;
            }
            v[..n].iter().flat_map(|x| x.to_ne_bytes()).collect::<Vec<u8>>()
        }
        Ok(Value::Text(_)) if size < 8 => return ERR_BAD_SIZE,
        // The caller releases the string.
        Ok(Value::Text(t)) => (cf::str_new(&t) as u64).to_ne_bytes().to_vec(),
    };
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), data, bytes.len());
    if !used.is_null() {
        *used = bytes.len() as u32;
    }
    0
}
unsafe extern "C" fn get_size(object: u32, a: *const Address, _qualifier_size: u32, _qualifier: u64, out: *mut u32) -> i32 {
    if a.is_null() || out.is_null() {
        return ERR_ILLEGAL;
    }
    match property(object, (*a).selector) {
        Ok(Value::Ints(v)) => *out = v.len() as u32 * 4,
        Ok(Value::Text(_)) => *out = 8,
        Err(e) => return e,
    }
    0
}
unsafe extern "C" fn has_property(object: u32, a: *const Address) -> u8 {
    (!a.is_null() && property(object, (*a).selector).is_ok()) as u8
}
unsafe extern "C" fn is_settable(object: u32, a: *const Address, out: *mut u8) -> i32 {
    if a.is_null() || out.is_null() {
        return ERR_ILLEGAL;
    }
    *out = 0;
    property(object, (*a).selector).err().unwrap_or(0)
}
/// Every property here is read-only.
unsafe extern "C" fn set_data(object: u32, a: *const Address, _qualifier_size: u32, _qualifier: u64, _size: u32, _data: u64) -> i32 {
    if a.is_null() {
        return ERR_ILLEGAL;
    }
    property(object, (*a).selector).err().unwrap_or(ERR_ILLEGAL)
}

struct Listener {
    object: u32,
    address: Address,
    /// The app's function and its argument, or the block it passed (its own address).
    func: (u64, u64),
    block: Block,
    queue: u64,
}
static LISTENERS: Mutex<Vec<Listener>> = Mutex::new(Vec::new());

unsafe fn add(object: u32, a: *const Address, func: (u64, u64), block: u64, queue: u64) -> i32 {
    if a.is_null() || func.0 == 0 {
        return ERR_ILLEGAL;
    }
    let address = *a;
    if address.selector != WILDCARD {
        if let Err(e) = property(object, address.selector) {
            return e;
        }
        // Linux does not announce when another program starts using a camera.
        if address.selector == RUNNING_SOMEWHERE {
            return ERR_UNSUPPORTED;
        }
    }
    lock(&LISTENERS).push(Listener { object, address, func, block: Block::copy(block), queue });
    super::devices::watch();
    0
}
unsafe fn remove(object: u32, a: *const Address, func: (u64, u64)) -> i32 {
    if a.is_null() {
        return ERR_ILLEGAL;
    }
    let mut all = lock(&LISTENERS);
    let found = all.iter().position(|l| l.object == object && l.address == *a && l.func == func);
    let gone = found.map(|i| all.remove(i));
    drop(all);
    drop(gone);
    0
}
unsafe extern "C" fn add_listener(object: u32, a: *const Address, func: u64, client: u64) -> i32 {
    add(object, a, (func, client), 0, 0)
}
unsafe extern "C" fn remove_listener(object: u32, a: *const Address, func: u64, client: u64) -> i32 {
    remove(object, a, (func, client))
}
unsafe extern "C" fn add_listener_block(object: u32, a: *const Address, queue: u64, block: u64) -> i32 {
    add(object, a, (block, 0), block, queue)
}
unsafe extern "C" fn remove_listener_block(object: u32, a: *const Address, _queue: u64, block: u64) -> i32 {
    remove(object, a, (block, 0))
}

/// Tells listeners that cameras came or went.
pub fn devices_changed() {
    let address = Address { selector: DEVICES, scope: GLOBAL, element: 0 };
    let interested: Vec<((u64, u64), Block, u64)> = lock(&LISTENERS).iter().filter(|l| l.object == SYSTEM && l.address.covers(&address)).map(|l| (l.func, l.block.clone(), l.queue)).collect();
    for ((func, client), block, queue) in interested {
        run_on(queue, move || {
            let at = &address as *const Address as u64;
            if block.id() != 0 {
                block.call(&[1, at]);
            } else {
                guest::call(func, &[SYSTEM as u64, 1, at, client]);
            }
        });
    }
}

unsafe extern "C" fn show(object: u32) {
    match property(object, code(b"lnam") as u32) {
        Ok(Value::Text(name)) => eprintln!("CMIOObject {object:#x}: {name}"),
        _ => eprintln!("CMIOObject {object:#x}"),
    }
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let entries: &[(&'static str, *const ())] = &[
        ("_CMIOObjectGetPropertyData", get_data as *const ()),
        ("_CMIOObjectGetPropertyDataSize", get_size as *const ()),
        ("_CMIOObjectHasProperty", has_property as *const ()),
        ("_CMIOObjectIsPropertySettable", is_settable as *const ()),
        ("_CMIOObjectSetPropertyData", set_data as *const ()),
        ("_CMIOObjectAddPropertyListener", add_listener as *const ()),
        ("_CMIOObjectRemovePropertyListener", remove_listener as *const ()),
        ("_CMIOObjectAddPropertyListenerBlock", add_listener_block as *const ()),
        ("_CMIOObjectRemovePropertyListenerBlock", remove_listener_block as *const ()),
        ("_CMIOObjectShow", show as *const ()),
    ];
    syms.extend(entries.iter().map(|&(name, f)| (name, f as usize)));
}

/// The name of a camera as CoreMediaIO returns it.
#[cfg(test)]
fn text_property(object: u32, selector: &[u8; 4]) -> String {
    let (a, mut s, mut used) = (Address { selector: code(selector) as u32, scope: GLOBAL, element: 0 }, 0u64, 0);
    assert_eq!(unsafe { get_data(object, &a, 0, 0, 8, &mut used, &mut s as *mut u64 as *mut u8) }, 0);
    let t = text(s);
    cf::release(s as cf::CFTypeRef);
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    extern "C" fn changed(object: u32, n: u32, a: *const Address, client: u64) -> i32 {
        assert_eq!((object, n, unsafe { (*a).selector }), (SYSTEM, 1, DEVICES));
        let tx = unsafe { &*(client as *const std::sync::mpsc::Sender<()>) };
        tx.send(()).unwrap();
        0
    }

    #[test]
    fn cameras_are_objects_with_properties() {
        crate::tests::syms();
        std::env::set_var("OBUNTU_MAC_CAMERA", "test");
        let a = Address { selector: DEVICES, scope: GLOBAL, element: 0 };
        let (mut size, mut id, mut used) = (0, 0u32, 0);
        unsafe {
            assert_eq!(get_size(SYSTEM, &a, 0, 0, &mut size), 0);
            assert_eq!(size, 4);
            assert_eq!(get_data(SYSTEM, &a, 0, 0, 4, &mut used, &mut id as *mut u32 as *mut u8), 0);
            assert_eq!((text_property(id, b"uid "), text_property(id, b"lnam")), ("test:pattern".into(), "Obuntu test camera".into()));
            assert_eq!(has_property(id, &a), 0);
            assert_eq!(get_size(77, &a, 0, 0, &mut size), ERR_BAD_OBJECT);

            let (tx, rx) = std::sync::mpsc::channel::<()>();
            let client = &tx as *const _ as u64;
            assert_eq!(add_listener(SYSTEM, &a, changed as *const () as u64, client), 0);
            devices_changed();
            rx.recv_timeout(std::time::Duration::from_secs(3)).unwrap();
            assert_eq!(remove_listener(SYSTEM, &a, changed as *const () as u64, client), 0);
            devices_changed();
            assert!(rx.recv_timeout(std::time::Duration::from_millis(100)).is_err());
        }
    }
}
