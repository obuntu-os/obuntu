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
    // A requirement that cannot throw leaves the error register alone: the caller may keep a
    // value of its own there. One that can was called with it already zero.
    if r.error != 0 {
        f.error = r.error;
    }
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
    64 => obuntu_aot_dispatch_64,
    65 => obuntu_aot_dispatch_65,
    66 => obuntu_aot_dispatch_66,
    67 => obuntu_aot_dispatch_67,
    68 => obuntu_aot_dispatch_68,
    69 => obuntu_aot_dispatch_69,
    70 => obuntu_aot_dispatch_70,
    71 => obuntu_aot_dispatch_71,
    72 => obuntu_aot_dispatch_72,
    73 => obuntu_aot_dispatch_73,
    74 => obuntu_aot_dispatch_74,
    75 => obuntu_aot_dispatch_75,
    76 => obuntu_aot_dispatch_76,
    77 => obuntu_aot_dispatch_77,
    78 => obuntu_aot_dispatch_78,
    79 => obuntu_aot_dispatch_79,
    80 => obuntu_aot_dispatch_80,
    81 => obuntu_aot_dispatch_81,
    82 => obuntu_aot_dispatch_82,
    83 => obuntu_aot_dispatch_83,
    84 => obuntu_aot_dispatch_84,
    85 => obuntu_aot_dispatch_85,
    86 => obuntu_aot_dispatch_86,
    87 => obuntu_aot_dispatch_87,
    88 => obuntu_aot_dispatch_88,
    89 => obuntu_aot_dispatch_89,
    90 => obuntu_aot_dispatch_90,
    91 => obuntu_aot_dispatch_91,
    92 => obuntu_aot_dispatch_92,
    93 => obuntu_aot_dispatch_93,
    94 => obuntu_aot_dispatch_94,
    95 => obuntu_aot_dispatch_95,
    96 => obuntu_aot_dispatch_96,
    97 => obuntu_aot_dispatch_97,
    98 => obuntu_aot_dispatch_98,
    99 => obuntu_aot_dispatch_99,
    100 => obuntu_aot_dispatch_100,
    101 => obuntu_aot_dispatch_101,
    102 => obuntu_aot_dispatch_102,
    103 => obuntu_aot_dispatch_103,
    104 => obuntu_aot_dispatch_104,
    105 => obuntu_aot_dispatch_105,
    106 => obuntu_aot_dispatch_106,
    107 => obuntu_aot_dispatch_107,
    108 => obuntu_aot_dispatch_108,
    109 => obuntu_aot_dispatch_109,
    110 => obuntu_aot_dispatch_110,
    111 => obuntu_aot_dispatch_111,
    112 => obuntu_aot_dispatch_112,
    113 => obuntu_aot_dispatch_113,
    114 => obuntu_aot_dispatch_114,
    115 => obuntu_aot_dispatch_115,
    116 => obuntu_aot_dispatch_116,
    117 => obuntu_aot_dispatch_117,
    118 => obuntu_aot_dispatch_118,
    119 => obuntu_aot_dispatch_119,
    120 => obuntu_aot_dispatch_120,
    121 => obuntu_aot_dispatch_121,
    122 => obuntu_aot_dispatch_122,
    123 => obuntu_aot_dispatch_123,
    124 => obuntu_aot_dispatch_124,
    125 => obuntu_aot_dispatch_125,
    126 => obuntu_aot_dispatch_126,
    127 => obuntu_aot_dispatch_127,
    128 => obuntu_aot_dispatch_128,
    129 => obuntu_aot_dispatch_129,
    130 => obuntu_aot_dispatch_130,
    131 => obuntu_aot_dispatch_131,
    132 => obuntu_aot_dispatch_132,
    133 => obuntu_aot_dispatch_133,
    134 => obuntu_aot_dispatch_134,
    135 => obuntu_aot_dispatch_135,
    136 => obuntu_aot_dispatch_136,
    137 => obuntu_aot_dispatch_137,
    138 => obuntu_aot_dispatch_138,
    139 => obuntu_aot_dispatch_139,
    140 => obuntu_aot_dispatch_140,
    141 => obuntu_aot_dispatch_141,
    142 => obuntu_aot_dispatch_142,
    143 => obuntu_aot_dispatch_143,
    144 => obuntu_aot_dispatch_144,
    145 => obuntu_aot_dispatch_145,
    146 => obuntu_aot_dispatch_146,
    147 => obuntu_aot_dispatch_147,
    148 => obuntu_aot_dispatch_148,
    149 => obuntu_aot_dispatch_149,
    150 => obuntu_aot_dispatch_150,
    151 => obuntu_aot_dispatch_151,
    152 => obuntu_aot_dispatch_152,
    153 => obuntu_aot_dispatch_153,
    154 => obuntu_aot_dispatch_154,
    155 => obuntu_aot_dispatch_155,
    156 => obuntu_aot_dispatch_156,
    157 => obuntu_aot_dispatch_157,
    158 => obuntu_aot_dispatch_158,
    159 => obuntu_aot_dispatch_159,
    160 => obuntu_aot_dispatch_160,
    161 => obuntu_aot_dispatch_161,
    162 => obuntu_aot_dispatch_162,
    163 => obuntu_aot_dispatch_163,
    164 => obuntu_aot_dispatch_164,
    165 => obuntu_aot_dispatch_165,
    166 => obuntu_aot_dispatch_166,
    167 => obuntu_aot_dispatch_167,
    168 => obuntu_aot_dispatch_168,
    169 => obuntu_aot_dispatch_169,
    170 => obuntu_aot_dispatch_170,
    171 => obuntu_aot_dispatch_171,
    172 => obuntu_aot_dispatch_172,
    173 => obuntu_aot_dispatch_173,
    174 => obuntu_aot_dispatch_174,
    175 => obuntu_aot_dispatch_175,
    176 => obuntu_aot_dispatch_176,
    177 => obuntu_aot_dispatch_177,
    178 => obuntu_aot_dispatch_178,
    179 => obuntu_aot_dispatch_179,
    180 => obuntu_aot_dispatch_180,
    181 => obuntu_aot_dispatch_181,
    182 => obuntu_aot_dispatch_182,
    183 => obuntu_aot_dispatch_183,
    184 => obuntu_aot_dispatch_184,
    185 => obuntu_aot_dispatch_185,
    186 => obuntu_aot_dispatch_186,
    187 => obuntu_aot_dispatch_187,
    188 => obuntu_aot_dispatch_188,
    189 => obuntu_aot_dispatch_189,
    190 => obuntu_aot_dispatch_190,
    191 => obuntu_aot_dispatch_191,
    192 => obuntu_aot_dispatch_192,
    193 => obuntu_aot_dispatch_193,
    194 => obuntu_aot_dispatch_194,
    195 => obuntu_aot_dispatch_195,
    196 => obuntu_aot_dispatch_196,
    197 => obuntu_aot_dispatch_197,
    198 => obuntu_aot_dispatch_198,
    199 => obuntu_aot_dispatch_199,
    200 => obuntu_aot_dispatch_200,
    201 => obuntu_aot_dispatch_201,
    202 => obuntu_aot_dispatch_202,
    203 => obuntu_aot_dispatch_203,
    204 => obuntu_aot_dispatch_204,
    205 => obuntu_aot_dispatch_205,
    206 => obuntu_aot_dispatch_206,
    207 => obuntu_aot_dispatch_207,
    208 => obuntu_aot_dispatch_208,
    209 => obuntu_aot_dispatch_209,
    210 => obuntu_aot_dispatch_210,
    211 => obuntu_aot_dispatch_211,
    212 => obuntu_aot_dispatch_212,
    213 => obuntu_aot_dispatch_213,
    214 => obuntu_aot_dispatch_214,
    215 => obuntu_aot_dispatch_215,
    216 => obuntu_aot_dispatch_216,
    217 => obuntu_aot_dispatch_217,
    218 => obuntu_aot_dispatch_218,
    219 => obuntu_aot_dispatch_219,
    220 => obuntu_aot_dispatch_220,
    221 => obuntu_aot_dispatch_221,
    222 => obuntu_aot_dispatch_222,
    223 => obuntu_aot_dispatch_223,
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
