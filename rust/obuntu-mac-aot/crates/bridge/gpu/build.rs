//! Fingerprints the Metal shader compiler so cached SPIR-V from an older compiler is never reused.

fn main() {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for file in ["src/msl_parse.rs", "src/msl_spirv.rs", "src/spirv.rs", "src/metallib.rs"] {
        println!("cargo:rerun-if-changed={file}");
        for b in std::fs::read(file).unwrap_or_default() {
            hash ^= b as u64;
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    println!("cargo:rustc-env=OBUNTU_MSL_COMPILER_HASH={hash:016x}");
}
