//! Linux evdev keycodes to macOS virtual keycodes, plus a US layout for characters
//! when an xkb state is not available (tests, and before the keymap arrives).

/// NSEventModifierFlag* values.
pub const CAPS: u64 = 1 << 16;
pub const SHIFT: u64 = 1 << 17;
pub const CONTROL: u64 = 1 << 18;
pub const OPTION: u64 = 1 << 19;
pub const COMMAND: u64 = 1 << 20;
pub const NUMERIC: u64 = 1 << 21;
pub const FUNCTION: u64 = 1 << 23;

/// macOS virtual keycode for an evdev keycode (`KEY_*` from linux/input-event-codes.h).
pub fn mac_keycode(evdev: u32) -> u16 {
    let k = match evdev {
        30 => 0x00, // A
        31 => 0x01, // S
        32 => 0x02, // D
        33 => 0x03, // F
        35 => 0x04, // H
        34 => 0x05, // G
        44 => 0x06, // Z
        45 => 0x07, // X
        46 => 0x08, // C
        47 => 0x09, // V
        48 => 0x0B, // B
        16 => 0x0C, // Q
        17 => 0x0D, // W
        18 => 0x0E, // E
        19 => 0x0F, // R
        21 => 0x10, // Y
        20 => 0x11, // T
        2 => 0x12,  // 1
        3 => 0x13,  // 2
        4 => 0x14,  // 3
        5 => 0x15,  // 4
        7 => 0x16,  // 6
        6 => 0x17,  // 5
        13 => 0x18, // equal
        10 => 0x19, // 9
        8 => 0x1A,  // 7
        12 => 0x1B, // minus
        9 => 0x1C,  // 8
        11 => 0x1D, // 0
        27 => 0x1E, // ]
        24 => 0x1F, // O
        22 => 0x20, // U
        26 => 0x21, // [
        23 => 0x22, // I
        25 => 0x23, // P
        28 => 0x24, // enter
        38 => 0x25, // L
        36 => 0x26, // J
        40 => 0x27, // quote
        37 => 0x28, // K
        39 => 0x29, // semicolon
        43 => 0x2A, // backslash
        51 => 0x2B, // comma
        53 => 0x2C, // slash
        49 => 0x2D, // N
        50 => 0x2E, // M
        52 => 0x2F, // period
        15 => 0x30, // tab
        57 => 0x31, // space
        41 => 0x32, // grave
        14 => 0x33, // backspace (Delete)
        1 => 0x35,  // esc
        125 | 126 => 0x37, // super -> command
        42 => 0x38, // left shift
        58 => 0x39, // caps
        56 => 0x3A, // left alt -> option
        29 => 0x3B, // left ctrl
        54 => 0x3C, // right shift
        100 => 0x3D, // right alt
        97 => 0x3E, // right ctrl
        59 => 0x7A, // F1
        60 => 0x78, // F2
        61 => 0x63, // F3
        62 => 0x76, // F4
        63 => 0x60, // F5
        64 => 0x61, // F6
        65 => 0x62, // F7
        66 => 0x64, // F8
        67 => 0x65, // F9
        68 => 0x6D, // F10
        87 => 0x67, // F11
        88 => 0x6F, // F12
        102 => 0x73, // home
        104 => 0x74, // page up
        111 => 0x75, // forward delete
        107 => 0x77, // end
        109 => 0x79, // page down
        105 => 0x7B, // left
        106 => 0x7C, // right
        108 => 0x7D, // down
        103 => 0x7E, // up
        82 => 0x52, // kp 0
        79 => 0x53, // kp 1
        80 => 0x54, // kp 2
        81 => 0x55, // kp 3
        75 => 0x56, // kp 4
        76 => 0x57, // kp 5
        77 => 0x58, // kp 6
        71 => 0x59, // kp 7
        72 => 0x5B, // kp 8
        73 => 0x5C, // kp 9
        83 => 0x41, // kp dot
        55 => 0x43, // kp *
        78 => 0x45, // kp +
        74 => 0x4E, // kp -
        98 => 0x4B, // kp /
        96 => 0x4C, // kp enter
        113 => 0x4A, // mute
        114 => 0x49, // vol down
        115 => 0x48, // vol up
        _ => 0xFF,
    };
    k
}

/// US-layout characters for a macOS virtual keycode. Empty for keys that do not insert text.
pub fn chars_for_mac(code: u16, shift: bool) -> &'static str {
    let pair: (&str, &str) = match code {
        0x00 => ("a", "A"),
        0x01 => ("s", "S"),
        0x02 => ("d", "D"),
        0x03 => ("f", "F"),
        0x04 => ("h", "H"),
        0x05 => ("g", "G"),
        0x06 => ("z", "Z"),
        0x07 => ("x", "X"),
        0x08 => ("c", "C"),
        0x09 => ("v", "V"),
        0x0B => ("b", "B"),
        0x0C => ("q", "Q"),
        0x0D => ("w", "W"),
        0x0E => ("e", "E"),
        0x0F => ("r", "R"),
        0x10 => ("y", "Y"),
        0x11 => ("t", "T"),
        0x12 => ("1", "!"),
        0x13 => ("2", "@"),
        0x14 => ("3", "#"),
        0x15 => ("4", "$"),
        0x16 => ("6", "^"),
        0x17 => ("5", "%"),
        0x18 => ("=", "+"),
        0x19 => ("9", "("),
        0x1A => ("7", "&"),
        0x1B => ("-", "_"),
        0x1C => ("8", "*"),
        0x1D => ("0", ")"),
        0x1E => ("]", "}"),
        0x1F => ("o", "O"),
        0x20 => ("u", "U"),
        0x21 => ("[", "{"),
        0x22 => ("i", "I"),
        0x23 => ("p", "P"),
        0x24 => ("\r", "\r"),
        0x25 => ("l", "L"),
        0x26 => ("j", "J"),
        0x27 => ("'", "\""),
        0x28 => ("k", "K"),
        0x29 => (";", ":"),
        0x2A => ("\\", "|"),
        0x2B => (",", "<"),
        0x2C => ("/", "?"),
        0x2D => ("n", "N"),
        0x2E => ("m", "M"),
        0x2F => (".", ">"),
        0x30 => ("\t", "\t"),
        0x31 => (" ", " "),
        0x32 => ("`", "~"),
        0x33 => ("\u{7f}", "\u{7f}"),
        0x35 => ("\u{1b}", "\u{1b}"),
        _ => ("", ""),
    };
    if shift { pair.1 } else { pair.0 }
}

pub fn is_modifier_code(code: u16) -> bool {
    matches!(code, 0x37 | 0x38 | 0x39 | 0x3A | 0x3B | 0x3C | 0x3D | 0x3E | 0x3F)
}

/// Characters AppKit reports for non-text keys (NSUpArrowFunctionKey, …).
pub fn function_chars(code: u16) -> Option<char> {
    let c: u32 = match code {
        0x7E => 0xF700, // up
        0x7D => 0xF701, // down
        0x7B => 0xF702, // left
        0x7C => 0xF703, // right
        0x7A => 0xF704, // F1
        0x78 => 0xF705,
        0x63 => 0xF706,
        0x76 => 0xF707,
        0x60 => 0xF708,
        0x61 => 0xF709,
        0x62 => 0xF70A,
        0x64 => 0xF70B,
        0x65 => 0xF70C,
        0x6D => 0xF70D,
        0x67 => 0xF70E,
        0x6F => 0xF70F, // F12
        0x75 => 0xF728, // forward delete
        0x73 => 0xF729, // home
        0x77 => 0xF72B, // end
        0x74 => 0xF72C, // page up
        0x79 => 0xF72D, // page down
        0x4C => 0x03,   // keypad enter
        _ => return None,
    };
    char::from_u32(c)
}

/// Modifier flag carried by a modifier key's own keycode (for flagsChanged:).
pub fn modifier_flag(code: u16) -> u64 {
    match code {
        0x37 | 0x36 => COMMAND,
        0x38 | 0x3C => SHIFT,
        0x39 => CAPS,
        0x3A | 0x3D => OPTION,
        0x3B | 0x3E => CONTROL,
        0x3F => FUNCTION,
        _ => 0,
    }
}

/// Device-independent mask (NSEventModifierFlagDeviceIndependentFlagsMask).
pub const DEVICE_INDEPENDENT: u64 = 0xffff_0000;
