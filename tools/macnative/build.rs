//! Links QuickJS (Ubuntu package `libquickjs`: static library + headers, MIT) into obuntu-mac.
//! It is the engine behind the JavaScriptCore API (`src/frameworks/javascriptcore`).
//! `QUICKJS_DIR` overrides the library directory; default /usr/lib/x86_64-linux-gnu/quickjs.
//! Headers (`/usr/include/quickjs`) are not needed: the FFI is hand-written.
use std::path::Path;

fn main() {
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
