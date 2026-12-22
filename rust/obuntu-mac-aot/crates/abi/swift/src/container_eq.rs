//! `Equatable` and `Hashable` of the standard library's containers, which hold when their
//! contents have them: `Optional`, `Array`, `Dictionary`, `Set`, `Range`, `ClosedRange` and
//! `Result`.
//!
//! Each gets a conformance descriptor (what apps import) whose condition checks the contents,
//! and witnesses that compare and hash through the contents' own witnesses.

use crate::rt::*;

/// `==` in an `Equatable` table.
const EQUALS: usize = 1;

/// Whether the values at `a` and `b` of type `ty` are equal, by its `Equatable` table.
pub fn equal(ty: u64, wt: u64, a: u64, b: u64) -> bool {
    let f = if wt == 0 { 0 } else { rd64(wt + 8 * EQUALS as u64) };
    if f == 0 {
        fatal(&format!("{} has no ==", type_name(ty)));
    }
    // A static method: self is the type.
    call(f, ty, 0, &[a, b, ty, wt]).ints[0] & 1 != 0
}
