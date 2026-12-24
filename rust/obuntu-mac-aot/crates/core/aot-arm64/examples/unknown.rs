//! Prints the instructions of arm64 programs that the translator does not know, one word a line.
use obuntu_aot_arm64::a64_decode::{decode, A64Insn};
use obuntu_macho::{fat::{select_slice, ArchPreference}, MachOImage};
fn main() {
    for p in std::env::args().skip(1) {
        let b = std::fs::read(&p).unwrap();
        let Ok(s) = select_slice(&b, ArchPreference::Arm64) else { continue };
        let s = &b[s.offset..s.offset + s.size];
        let Ok(img) = MachOImage::parse(s) else { continue };
        let Some(t) = img.section("__TEXT", "__text") else { continue };
        for w in s[t.offset as usize..][..t.size as usize].chunks_exact(4) {
            let w = u32::from_le_bytes(w.try_into().unwrap());
            if matches!(decode(w), A64Insn::Unknown(_)) && w != 0 { println!("{w:08x}"); }
        }
    }
}
