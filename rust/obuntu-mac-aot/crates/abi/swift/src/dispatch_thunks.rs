//! Dispatch thunks of runtime-defined protocols.
//!
//! Code outside a protocol's module calls a requirement through its thunk (`…Tj`), which
//! loads the witness from the conformance's table and calls it with the caller's registers.

use crate::swiftcc::{swift_call, SwiftCall, SwiftFrame};
use std::sync::Mutex;

/// The argument word holding the witness table, and the requirement's slot in it, of each
/// thunk handed out.
static THUNKS: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());

extern "C" fn dispatch<const I: usize>(f: &mut SwiftFrame) {
    let (argument, slot) = THUNKS.lock().unwrap()[I];
    let table = f.arg(argument) as usize;
    let witness = if table < 0x1000 { 0 } else { unsafe { *(table as *const u64).add(slot) } };
    if witness < 0x1000 {
        crate::rt::fatal(&format!("witness table {table:#x} has no implementation of requirement {slot}"));
    }
    let mut c = SwiftCall { func: witness, self_: f.self_, indirect: f.indirect, ..Default::default() };
    c.ints = std::array::from_fn(|i| f.arg(i));
    // Only as many stack words as the call has can be read.
    for i in 6..=argument {
        c.more[i - 6] = f.arg(i);
    }
    c.fps = std::array::from_fn(|i| f.f64_arg(i));
    let r = swift_call(&c);
    f.ret4(r.ints[0], r.ints[1], r.ints[2], r.ints[3]);
    f.ret_f64(&r.fps);
    f.error = r.error;
}

macro_rules! entries {
    ($($i:literal => $label:ident),* $(,)?) => {
        $( crate::swift_entry!($label, dispatch::<$i>); )*
        fn entry(i: usize) -> usize {
            match i {
                $( $i => crate::swift_entry_addr!($label), )*
                _ => crate::rt::fatal("the runtime has more protocol requirements than dispatch thunks"),
            }
        }
    };
}

entries! {
    0 => obuntu_aot_dispatch_0,
    1 => obuntu_aot_dispatch_1,
    2 => obuntu_aot_dispatch_2,
    3 => obuntu_aot_dispatch_3,
    4 => obuntu_aot_dispatch_4,
    5 => obuntu_aot_dispatch_5,
    6 => obuntu_aot_dispatch_6,
    7 => obuntu_aot_dispatch_7,
    8 => obuntu_aot_dispatch_8,
    9 => obuntu_aot_dispatch_9,
    10 => obuntu_aot_dispatch_10,
    11 => obuntu_aot_dispatch_11,
    12 => obuntu_aot_dispatch_12,
    13 => obuntu_aot_dispatch_13,
    14 => obuntu_aot_dispatch_14,
    15 => obuntu_aot_dispatch_15,
    16 => obuntu_aot_dispatch_16,
    17 => obuntu_aot_dispatch_17,
    18 => obuntu_aot_dispatch_18,
    19 => obuntu_aot_dispatch_19,
    20 => obuntu_aot_dispatch_20,
    21 => obuntu_aot_dispatch_21,
    22 => obuntu_aot_dispatch_22,
    23 => obuntu_aot_dispatch_23,
    24 => obuntu_aot_dispatch_24,
    25 => obuntu_aot_dispatch_25,
    26 => obuntu_aot_dispatch_26,
    27 => obuntu_aot_dispatch_27,
    28 => obuntu_aot_dispatch_28,
    29 => obuntu_aot_dispatch_29,
    30 => obuntu_aot_dispatch_30,
    31 => obuntu_aot_dispatch_31,
    32 => obuntu_aot_dispatch_32,
    33 => obuntu_aot_dispatch_33,
    34 => obuntu_aot_dispatch_34,
    35 => obuntu_aot_dispatch_35,
    36 => obuntu_aot_dispatch_36,
    37 => obuntu_aot_dispatch_37,
    38 => obuntu_aot_dispatch_38,
    39 => obuntu_aot_dispatch_39,
    40 => obuntu_aot_dispatch_40,
    41 => obuntu_aot_dispatch_41,
    42 => obuntu_aot_dispatch_42,
    43 => obuntu_aot_dispatch_43,
    44 => obuntu_aot_dispatch_44,
    45 => obuntu_aot_dispatch_45,
    46 => obuntu_aot_dispatch_46,
    47 => obuntu_aot_dispatch_47,
    48 => obuntu_aot_dispatch_48,
    49 => obuntu_aot_dispatch_49,
    50 => obuntu_aot_dispatch_50,
    51 => obuntu_aot_dispatch_51,
    52 => obuntu_aot_dispatch_52,
    53 => obuntu_aot_dispatch_53,
    54 => obuntu_aot_dispatch_54,
    55 => obuntu_aot_dispatch_55,
    56 => obuntu_aot_dispatch_56,
    57 => obuntu_aot_dispatch_57,
    58 => obuntu_aot_dispatch_58,
    59 => obuntu_aot_dispatch_59,
    60 => obuntu_aot_dispatch_60,
    61 => obuntu_aot_dispatch_61,
    62 => obuntu_aot_dispatch_62,
    63 => obuntu_aot_dispatch_63,
}

/// The thunk that calls requirement `slot` of the witness table in argument word `argument`.
pub fn thunk(argument: usize, slot: usize) -> usize {
    let mut t = THUNKS.lock().unwrap();
    let i = t.iter().position(|&x| x == (argument, slot)).unwrap_or_else(|| {
        t.push((argument, slot));
        t.len() - 1
    });
    entry(i)
}
