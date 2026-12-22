//! Key-path projection: reading and writing a value through a `KeyPath` object.
//!
//! A key path object keeps its compiler-emitted pattern and generic arguments
//! (`swift_getKeyPath`). The pattern is a header — a pointer-sized cache slot, then root
//! and leaf type references and the KVC string, each a 32-bit relative pointer — then a
//! buffer header at `+20` (`u32` size and flags) and components from `+24`. Between components a 32-bit relative reference names
//! the intermediate type. Component headers keep a discriminator in bits 24..30:
//! external (0), struct stored (1), computed (2), class stored (3), optional (4).

use crate::cast::SwiftKeyPathObject;
use crate::metadata::{metadata_size, value_copy};
use std::ffi::c_void;

const EXTERNAL: u32 = 0;
const STRUCT: u32 = 1;
const COMPUTED: u32 = 2;
const CLASS: u32 = 3;
const OPTIONAL: u32 = 4;

/// The payload of a stored property, below the flag for mutable ones.
const STORED_OFFSET_MASK: u32 = 0x007f_ffff;
/// The offset is the next word.
const OFFSET_OUT_OF_LINE: u32 = 0x007f_ffff;
/// The next word is where in the base type's metadata the offset is.
const OFFSET_IN_METADATA: u32 = 0x007f_fffe;
/// The next word refers to a variable holding the offset (resolved when the class loads).
const OFFSET_IN_VARIABLE: u32 = 0x007f_fffd;
/// `_SwiftKeyPathComponentHeader_ComputedSettableFlag` (`0x0080_0000` is the mutating flag).
const COMPUTED_SETTABLE: u32 = 0x0040_0000;
const COMPUTED_HAS_ARGUMENTS: u32 = 0x0008_0000;

fn rel(slot: usize) -> usize {
    let r = unsafe { std::ptr::read_unaligned(slot as *const i32) };
    slot.wrapping_add_signed(r as isize)
}

/// A 32-bit relative reference that, with its low bit set, goes through a pointer.
fn rel_indirectable(slot: usize) -> usize {
    let r = unsafe { std::ptr::read_unaligned(slot as *const i32) };
    let target = slot.wrapping_add_signed((r & !1) as isize);
    if r & 1 != 0 { unsafe { *(target as *const usize) } } else { target }
}

/// The type a reference in a key path pattern stands for: with its low bit set a mangled
/// name, otherwise a function returning the metadata for the pattern's generic arguments.
fn type_at(slot: usize, args: usize) -> usize {
    let r = unsafe { std::ptr::read_unaligned(slot as *const i32) };
    let target = slot.wrapping_add_signed((r & !1) as isize);
    if r & 1 == 0 {
        return crate::swiftcc::call_swift_closure(target as u64, 0, 0, args as u64).0 as usize;
    }
    let len = crate::type_names::mangled_name_len(target as *const u8);
    crate::type_names::resolve_type_name(target as *const u8, len, 0, args as *const *const c_void).unwrap_or(0)
}

/// The type of the value a key path leads to.
pub fn leaf_type(kp: usize) -> Option<usize> {
    let (pattern, args) = pattern_of(kp)?;
    Some(type_at(pattern + 12, args)).filter(|&t| t != 0)
}

/// Where the stored property a key path leads to is, from the root at `root`. `None` if
/// the key path has computed or optional steps.
pub fn stored_address(kp: usize, root: usize) -> Option<usize> {
    let p = parse(kp, 0)?;
    p.steps.iter().try_fold(root, |base, &(step, _)| match step {
        Step::Stored { offset, class: true } => Some(unsafe { *(base as *const usize) } + offset),
        Step::Stored { offset, class: false } => Some(base + offset),
        _ => None,
    })
}

/// One step of a key path.
#[derive(Debug, Clone, Copy)]
enum Step {
    Stored { offset: usize, class: bool },
    Computed { getter: usize, setter: usize },
    OptionalChain,
    OptionalForce,
}

struct Parsed {
    steps: Vec<(Step, usize)>,
    /// Generic arguments of the key path's context.
    args: usize,
}

/// The pattern and generic arguments of a key path object.
fn pattern_of(kp: usize) -> Option<(usize, usize)> {
    if kp < 0x1000 {
        return None;
    }
    // Key path objects made by `swift_getKeyPath` keep their pattern as both the object's
    // metadata and its first field.
    if !crate::heap::is_swift_allocated_object(kp as *const c_void) {
        if std::env::var_os("OBUNTU_MAC_TRACE_TYPES").is_some() {
            eprintln!("[types] key path {kp:#x} is not a key path object");
        }
        return None;
    }
    let obj = unsafe { &*(kp as *const SwiftKeyPathObject) };
    let pattern = obj.pattern as usize;
    let args = obj.args as usize;
    if pattern < 0x1000 || pattern & 3 != 0 || obj.header.metadata as usize != pattern {
        return None;
    }
    Some((pattern, args))
}

/// Parses a key path pattern into steps, each with the metadata of the value it yields.
fn parse(kp: usize, leaf_type: usize) -> Option<Parsed> {
    let (pattern, args) = pattern_of(kp)?;
    let mut base_type = None;
    let buffer = unsafe { *((pattern + 20) as *const u32) };
    let size = (buffer & 0x00ff_ffff) as usize;
    let mut pos = pattern + 24;
    let end = pos + size;
    let mut steps = Vec::new();
    while pos < end {
        let header = unsafe { *(pos as *const u32) };
        let kind = (header >> 24) & 0x7f;
        let payload = header & 0x00ff_ffff;
        pos += 4;
        let step = match kind {
            EXTERNAL => {
                // The property descriptor and its generic arguments; the local
                // implementation follows as the next component.
                pos += 4 + 4 * payload as usize;
                continue;
            }
            STRUCT | CLASS => {
                let payload = payload & STORED_OFFSET_MASK;
                let word = pos;
                if payload >= OFFSET_IN_VARIABLE {
                    pos += 4;
                }
                let offset = match payload {
                    OFFSET_OUT_OF_LINE => unsafe { *(word as *const u32) as usize },
                    OFFSET_IN_VARIABLE => unsafe { *(rel_indirectable(word) as *const usize) },
                    OFFSET_IN_METADATA => {
                        let base = base_type.unwrap_or_else(|| type_at(pattern + 8, args));
                        if base == 0 {
                            return None;
                        }
                        let at = base + unsafe { *(word as *const u32) } as usize;
                        // Classes keep word-sized field offsets, structures 32-bit ones.
                        if kind == CLASS { unsafe { *(at as *const usize) } } else { unsafe { *(at as *const u32) as usize } }
                    }
                    offset => offset as usize,
                };
                Step::Stored { offset, class: kind == CLASS }
            }
            COMPUTED => {
                pos += 4; // id
                let getter = rel(pos);
                pos += 4;
                let setter = if payload & COMPUTED_SETTABLE != 0 {
                    let s = rel(pos);
                    pos += 4;
                    s
                } else {
                    0
                };
                if payload & COMPUTED_HAS_ARGUMENTS != 0 {
                    return None;
                }
                Step::Computed { getter, setter }
            }
            OPTIONAL => match payload {
                0 => Step::OptionalChain,
                2 => Step::OptionalForce,
                _ => continue,
            },
            _ => return None,
        };
        // A reference to the type this step yields precedes the next component.
        let ty = if pos + 4 <= end && pos < end {
            pos += 4;
            type_at(pos - 4, args)
        } else {
            leaf_type
        };
        base_type = Some(ty);
        steps.push((step, if pos >= end { leaf_type } else { ty }));
    }
    if let Some(last) = steps.last_mut() {
        last.1 = leaf_type;
    }
    Some(Parsed { steps, args })
}

/// Reads the value at `kp` from the root at `root` into uninitialized `dst`.
pub fn read(kp: usize, root: usize, root_is_object: bool, dst: usize, leaf_type: usize) -> bool {
    let Some(p) = parse(kp, leaf_type) else { return false };
    let mut base = root;
    let _ = root_is_object;
    let mut temps: Vec<Vec<u128>> = Vec::new();
    let n = p.steps.len();
    for (i, &(step, ty)) in p.steps.iter().enumerate() {
        let last = i + 1 == n;
        match step {
            Step::Stored { offset, class } => {
                let addr = if class { (unsafe { *(base as *const usize) }) + offset } else { base + offset };
                if last {
                    value_copy(ty as *const c_void, dst as *mut u8, addr as *const u8);
                    return true;
                }
                base = addr;
            }
            Step::Computed { getter, .. } => {
                let out = if last {
                    dst
                } else {
                    temps.push(vec![0u128; metadata_size(ty as *const c_void).div_ceil(16).max(1)]);
                    temps.last_mut().unwrap().as_mut_ptr() as usize
                };
                crate::swiftcc::swift_call(&crate::swiftcc::SwiftCall {
                    func: getter as u64,
                    indirect: out as u64,
                    ints: [base as u64, p.args as u64, 0, 0, 0, 0],
                    ..Default::default()
                });
                if last {
                    return true;
                }
                base = out;
            }
            Step::OptionalChain | Step::OptionalForce => {}
        }
    }
    false
}

/// Writes the value at `src` through a writable key path into the root at `root`. The
/// value is consumed when the write succeeds (it stays the caller's otherwise).
pub fn write(kp: usize, root: usize, root_is_object: bool, src: usize, leaf_type: usize) -> bool {
    let Some(p) = parse(kp, leaf_type) else { return false };
    let mut base = root;
    let _ = root_is_object;
    let n = p.steps.len();
    for (i, &(step, ty)) in p.steps.iter().enumerate() {
        let last = i + 1 == n;
        match step {
            Step::Stored { offset, class } => {
                let addr = if class { (unsafe { *(base as *const usize) }) + offset } else { base + offset };
                if last {
                    crate::metadata::value_destroy(ty as *const c_void, addr as *mut u8);
                    crate::metadata::value_take(ty as *const c_void, addr as *mut u8, src as *mut u8);
                    return true;
                }
                base = addr;
            }
            Step::Computed { setter, .. } if last && setter != 0 => {
                crate::swiftcc::swift_call(&crate::swiftcc::SwiftCall {
                    func: setter as u64,
                    ints: [src as u64, base as u64, p.args as u64, 0, 0, 0],
                    ..Default::default()
                });
                return true;
            }
            _ => return false,
        }
    }
    false
}

/// `swift_getAtKeyPath(root, keyPath) -> Value`: indirect result, root address, key path,
/// `Root`, `Value`.
extern "C" fn get_at_key_path(f: &mut crate::swiftcc::SwiftFrame) {
    let (root, kp, root_type, value_type) = (f.arg(0) as usize, f.arg(1) as usize, f.arg(2) as usize, f.arg(3) as usize);
    let is_object = crate::metadata::metadata_kind(root_type as *const c_void) == crate::metadata::KIND_CLASS;
    if !read(kp, root, is_object, f.indirect as usize, value_type) {
        unsafe { std::ptr::write_bytes(f.indirect as *mut u8, 0, metadata_size(value_type as *const c_void)) };
    }
}

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_get_at_key_path, get_at_key_path);

pub fn register_symbols(syms: &mut std::collections::HashMap<&'static str, usize>) {
    #[cfg(target_arch = "x86_64")]
    syms.insert("_swift_getAtKeyPath", crate::swift_entry_addr!(obuntu_aot_get_at_key_path));
}
