//! Links QuickJS (Ubuntu package `libquickjs`: static library + headers, MIT) into obuntu-mac.
//! It is the engine behind the JavaScriptCore API (`src/frameworks/javascriptcore`).
//! `QUICKJS_DIR` overrides the library directory; default /usr/lib/x86_64-linux-gnu/quickjs.
//! Headers (`/usr/include/quickjs`) are not needed: the FFI is hand-written.
use std::path::Path;

/// A hash of the shader compiler's source, naming its on-disk cache: when the compiler
/// changes, shaders it compiled before are not reused.
fn shader_compiler_version() {
    let mut files = vec![std::path::PathBuf::from("src/frameworks/metal/abi.rs"), "src/frameworks/metal/spirv_builder.rs".into(), "src/frameworks/metal/spirv.rs".into()];
    for dir in ["src/frameworks/metal/msl", "src/frameworks/metal/air"] {
        println!("cargo:rerun-if-changed={dir}");
        files.extend(std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()));
    }
    files.sort();
    let mut h = 0xcbf2_9ce4_8422_2325u64; // FNV-1a
    for f in &files {
        println!("cargo:rerun-if-changed={}", f.display());
        for b in std::fs::read(f).unwrap() {
            h = (h ^ b as u64).wrapping_mul(0x100_0000_01b3);
        }
    }
    println!("cargo:rustc-env=OBUNTU_MAC_SHADER_COMPILER={h:016x}");
}

fn main() {
    shader_compiler_version();
    println!("cargo:rerun-if-env-changed=QUICKJS_DIR");
    println!("cargo:rerun-if-changed=build.rs");
    let mut dirs: Vec<String> = Vec::new();
    if let Ok(d) = std::env::var("QUICKJS_DIR") {
        dirs.push(d);
    }
    dirs.push("/usr/lib/x86_64-linux-gnu/quickjs".into());
    dirs.push("/usr/lib/quickjs".into());
    let found = dirs.iter().find(|d| Path::new(d.as_str()).join("libquickjs.a").exists());
    match found {
        Some(d) => {
            println!("cargo:rustc-link-search=native={d}");
            println!("cargo:rustc-link-lib=static=quickjs");
            println!("cargo:rustc-link-lib=m");
        }
        None => panic!(
            "libquickjs.a not found: install the Ubuntu package libquickjs (apt-get install libquickjs) or set QUICKJS_DIR to the directory holding it"
        ),
    }
}
