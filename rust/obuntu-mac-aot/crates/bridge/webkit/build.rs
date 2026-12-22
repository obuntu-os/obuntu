//! Links QuickJS (Ubuntu package `libquickjs`: static library, MIT), the engine behind the
//! JavaScriptCore API (`src/jsc`). `QUICKJS_DIR` overrides the library directory; the default is
//! `/usr/lib/x86_64-linux-gnu/quickjs`. The headers are not needed: the FFI is hand-written.
use std::path::Path;

fn main() {
    println!("cargo:rerun-if-env-changed=QUICKJS_DIR");
    println!("cargo:rerun-if-changed=build.rs");
    let mut dirs: Vec<String> = std::env::var("QUICKJS_DIR").into_iter().collect();
    dirs.push("/usr/lib/x86_64-linux-gnu/quickjs".into());
    dirs.push("/usr/lib/quickjs".into());
    match dirs.iter().find(|d| Path::new(d.as_str()).join("libquickjs.a").exists()) {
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
