//! Compiles Metal source files to SPIR-V next to them: `msl2spv [index=value ...] file.metal ...`.
//! For checking the shader compiler's output with the Khronos tools.

fn main() {
    let mut constants = std::collections::HashMap::new();
    for arg in std::env::args().skip(1) {
        if let Some((k, v)) = arg.split_once('=') {
            constants.insert(k.parse().expect("constant index"), v.parse::<i64>().expect("constant value") as u64);
            continue;
        }
        let source = std::fs::read_to_string(&arg).expect("readable source");
        match obuntu_bridge_gpu::msl_spirv::compile_msl_library_with_consts(&source, &[], &constants) {
            Ok(shaders) => {
                for s in shaders {
                    let bytes: Vec<u8> = s.spirv.iter().flat_map(|w| w.to_le_bytes()).collect();
                    std::fs::write(format!("{arg}.{}.spv", s.name), bytes).expect("writable output");
                }
            }
            Err(e) => eprintln!("{arg}: {e}"),
        }
    }
}
