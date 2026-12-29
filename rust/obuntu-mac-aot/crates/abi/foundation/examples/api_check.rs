//! Lists the methods of a class, from a file of `Class: selector +classSelector ...` lines,
//! that nothing here answers. Run with the file's path.
use obuntu_abi_objc::runtime::{class_getMethodImplementation, objc_getClass, object_getClass};
use obuntu_abi_objc::selector::intern_sel;

fn main() {
    let path = std::env::args().nth(1).expect("a file of methods");
    obuntu_abi_foundation::init_foundation_classes();
    for line in std::fs::read_to_string(path).expect("the file").lines() {
        let Some((class, all)) = line.split_once(": ") else { continue };
        let c = objc_getClass(std::ffi::CString::new(class).unwrap().as_ptr());
        if c.is_null() {
            println!("{class}: NO SUCH CLASS");
            continue;
        }
        let missing: Vec<&str> = all
            .split_whitespace()
            .filter(|s| {
                let (of, sel) = s.strip_prefix('+').map_or((c, *s), |s| (object_getClass(c.cast()), s));
                class_getMethodImplementation(of, intern_sel(sel)).is_null()
            })
            .collect();
        if !missing.is_empty() {
            println!("{class}: {}", missing.join(" "));
        }
    }
}
