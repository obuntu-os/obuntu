#[test]
fn zz_probe_unresolved() {
    let Ok(p) = std::env::var("PROBE_SYMS") else { return };
    let out = std::env::var("PROBE_OUT").unwrap();
    let names = std::fs::read_to_string(p).unwrap();
    let mut miss = String::new();
    for n in names.lines() {
        if crate::frameworks::resolve(n).is_none() {
            miss.push_str(n);
            miss.push('\n');
        }
    }
    std::fs::write(out, miss).unwrap();
}
