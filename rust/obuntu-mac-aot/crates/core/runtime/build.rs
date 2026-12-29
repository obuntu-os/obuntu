//! Reads the signatures of the engine's own functions out of its source, for the bridge that
//! calls them from arm64 code: which arguments are numbers with a fraction, which are
//! structures, and how wide the rest are. A method goes by its selector and a C or Swift
//! function by its symbol. A type that is not known here stops the build.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

/// How each type is passed; `src/arm64_bridge.rs` says what the letters mean.
fn kind(t: &str) -> Option<&'static str> {
    let t = t.trim();
    if matches!(t, "" | "()" | "!") {
        return Some("v");
    }
    if t.starts_with(['*', '&']) || t.starts_with("Option<") || t.contains("fn(") {
        return Some("p");
    }
    Some(match t.rsplit("::").next()? {
        "Id" | "Sel" | "P" | "B" | "S" | "Block" | "Function" | "usize" | "u64" | "isize" | "i64" | "c_long" | "c_ulong" | "CFTypeRef" | "CFRef" | "Ref" | "Window" | "Ptr" | "JSMarkFunc"
        | "Stride" | "Length" | "Dimensions" | "SwiftOSLogger" | "CfIndex" | "CFIndex" => "p",
        "i32" | "c_int" | "OSStatus" | "CVReturn" | "VImageError" => "w",
        "u32" | "c_uint" | "JSAtom" => "W",
        "bool" | "u8" | "Bool" => "b",
        "i8" | "c_char" => "c",
        "i16" => "h",
        "u16" => "H",
        "f32" => "f",
        "f64" | "CGFloat" | "SwiftDate" => "d",
        "CGPoint" | "CGSize" | "NSPoint" | "NSSize" | "Two" | "Size" | "SinCos" => "2",
        "CGRect" | "NSRect" | "GuestRect" | "NSEdgeInsets" | "Insets" | "Rect" | "Four" | "Quad" => "4",
        "NSRange" | "CfRange" | "SwiftString" | "MetadataResponse" | "SwiftData" | "SwiftUUID" | "CfUuidBytes" | "ExecutorWords" | "TaskAndContext" | "Yield" | "BoxPair" | "ErrorPair"
        | "SwiftArrayAllocResult" | "MethodDescription" | "StreamError" | "CVTime" | "JSValue" | "SizeAndAlign" | "HashEntry" => "Q",
        "SinCosF" => "T",
        "CAFrameRateRange" => "U",
        "NSDecimal" => "L020",
        "MtlSize" | "MtlSizeRet" | "MtlOrigin" | "CMTime" | "NSOperatingSystemVersion" => "L024",
        "AuditToken" | "MtlScissorRect" => "L032",
        "CGAffineTransform" | "MtlRegion" | "MtlViewport" | "CMTimeRange" => "L048",
        "MStats" => "L040",
        "CATransform3D" => "L128",
        "DarwinFpos" | "MacPlace" => "L136",
        _ => return None,
    })
}

fn is_name(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}
/// The source without its comments and without its tests.
fn bare(s: &str) -> String {
    let mut out = String::new();
    let mut lines = s.lines().peekable();
    while let Some(l) = lines.next() {
        if l.starts_with("#[cfg(") && l.contains("test") {
            while lines.next_if(|n| n.starts_with("#[")).is_some() {}
            if !lines.peek().is_some_and(|n| n.starts_with("mod ")) {
                continue;
            }
            // A module of its own file is one line; the others end with a bracket at the edge.
            if !lines.next().is_some_and(|n| n.ends_with(';')) {
                lines.by_ref().find(|l| *l == "}");
            }
        } else if !l.trim_start().starts_with("//") {
            out.push_str(l.split(" // ").next().unwrap_or(l));
            out.push('\n');
        }
    }
    out
}
/// What is between a bracket that is open and the one that closes it.
fn within(s: &str) -> usize {
    let mut depth = 1;
    s.bytes()
        .position(|c| {
            depth += matches!(c, b'(') as i32 - matches!(c, b')') as i32;
            depth == 0
        })
        .unwrap_or(s.len())
}
fn split_args(s: &str) -> Vec<&str> {
    let (mut out, mut depth, mut from, mut before) = (Vec::new(), 0, 0, b' ');
    for (i, c) in s.bytes().enumerate() {
        match c {
            b'(' | b'<' | b'[' => depth += 1,
            b')' | b']' => depth -= 1,
            b'>' if before != b'-' => depth -= 1,
            b',' if depth == 0 => {
                out.push(&s[from..i]);
                from = i + 1;
            }
            _ => {}
        }
        before = c;
    }
    out.push(&s[from..]);
    out.into_iter().map(str::trim).filter(|a| !a.is_empty()).collect()
}

type Functions = HashMap<String, Vec<(PathBuf, String)>>;
fn functions(p: &Path, s: &str, all: &mut Functions) {
    for (at, _) in s.match_indices("extern \"C") {
        let Some(rest) = s[at..].strip_prefix("extern \"C\" fn ").or_else(|| s[at..].strip_prefix("extern \"C-unwind\" fn ")) else { continue };
        let end = rest.bytes().position(|c| !is_name(c)).unwrap_or(0);
        let (name, rest) = rest.split_at(end);
        let Some(open) = rest.find('(').filter(|_| !name.is_empty()) else { continue };
        let rest = &rest[open + 1..];
        let close = within(rest);
        let after = rest[close..].trim_start_matches(')').trim_start();
        let ret = after.strip_prefix("->").map_or("", |r| r.split(['{', ';']).next().unwrap_or("").split(" where").next().unwrap_or(""));
        let args = split_args(&rest[..close]);
        let types = std::iter::once(ret).chain(args.iter().map(|a| a.split_once(':').map_or(*a, |x| x.1)));
        let mut shape = String::new();
        for t in types {
            match kind(t) {
                Some(k) => shape.push_str(k),
                None => panic!("{}: {name} takes or gives `{}`; say in {} how it is passed", p.display(), t.trim(), file!()),
            }
        }
        all.entry(name.into()).or_default().push((p.into(), shape));
    }
}
/// The names that functions are known by: `"name", function as …` and `"name" => function,`.
fn names<'a>(s: &'a str) -> Vec<(&'a str, &'a str)> {
    let mut out = Vec::new();
    let mut quotes = s.match_indices('"').map(|q| q.0).peekable();
    while let Some(open) = quotes.next() {
        let Some(&close) = quotes.peek() else { break };
        let name = &s[open + 1..close];
        if name.is_empty() || name.contains(char::is_whitespace) || name.contains(['(', ')', ',']) {
            continue;
        }
        let rest = s[close + 1..].trim_start_matches(|c: char| c == ')' || c.is_whitespace());
        let (rest, arrow) = match (rest.strip_prefix(','), rest.strip_prefix("=>")) {
            (Some(r), _) => (r.trim_start(), false),
            (_, Some(r)) => (r.trim_start(), true),
            _ => continue,
        };
        let end = rest.bytes().position(|c| !is_name(c) && c != b':').unwrap_or(rest.len());
        let (path, mut rest) = rest.split_at(end);
        if path.is_empty() {
            continue;
        }
        if path.ends_with("::") {
            rest = rest.find('>').map_or(rest, |i| &rest[i + 1..]);
        }
        let rest = rest.trim_start();
        let cast = rest.strip_prefix("as ").map(str::trim_start);
        if cast.is_some_and(|t| t.starts_with("P)") || t.starts_with("P,") || t.starts_with('*') || t.starts_with("_)")) || arrow && rest.starts_with(',') {
            out.push((name, path.trim_end_matches("::")));
        }
    }
    out
}

/// What is right for every function that goes by a name. Older handlers take their arguments
/// from the message itself and are declared with plain ones; they do with any.
fn settle(name: &str, shapes: &BTreeSet<String>) -> String {
    let weight = |s: &str| s.bytes().map(|c| match c {
        b'2' | b'4' | b'L' | b'Q' | b'T' | b'U' => 100,
        b'b' | b'c' | b'h' | b'H' | b'f' | b'd' => 1,
        _ => 0,
    }).sum::<u32>();
    let best = shapes.iter().max_by_key(|s| weight(s)).cloned().unwrap_or_default();
    let structs = |s: &str| s.replace("dd", "2").chars().filter(|c| "24LQTU".contains(*c)).collect::<String>();
    for s in shapes.iter().filter(|s| weight(s) >= 100) {
        assert!(structs(s) == structs(&best), "{name} is declared in ways that do not fit together: {shapes:?}");
    }
    // A method with a structure has no more arguments than its selector has colons; one that has
    // others in between would have them read from the wrong places.
    let whole = |s: &str| s.replace("L024", "L").replace("L032", "L").replace("L048", "L").replace("L128", "L").replace("L020", "L");
    let colons = name.matches(':').count();
    if best.contains('L') && colons > 0 && !name.starts_with(['_', '$']) {
        assert!(whole(&best).len() - 3 <= colons, "{name} takes {colons} arguments and is declared as {best}");
    }
    best
}
/// Whether the plain way of calling, all registers as they are, is not enough.
fn is_special(s: &str) -> bool {
    let args = &s.as_bytes()[1..];
    s.contains(['2', '4', 'L', 'Q', 'T', 'U']) || s.starts_with(['b', 'c', 'h', 'H']) || args.len() > 8 && args.iter().any(|c| *c != b'p')
}

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut all: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
    all.sort();
    for p in all {
        if p.is_dir() {
            if !p.ends_with("tests") && !p.ends_with("target") {
                sources(&p, out);
            }
        } else if p.extension().is_some_and(|e| e == "rs") && !p.ends_with("tests.rs") && p.components().any(|c| c.as_os_str() == "src") {
            out.push(p);
        }
    }
}

fn main() {
    let crates = Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../..").canonicalize().unwrap();
    let mut files = Vec::new();
    for part in ["abi", "bridge", "core/runtime"] {
        println!("cargo:rerun-if-changed={}", crates.join(part).display());
        sources(&crates.join(part), &mut files);
    }
    println!("cargo:rerun-if-changed=build.rs");
    let text: Vec<(PathBuf, String)> = files.into_iter().map(|p| (p.clone(), bare(&std::fs::read_to_string(p).unwrap()))).collect();
    let mut all = Functions::new();
    text.iter().for_each(|(p, s)| functions(p, s, &mut all));
    let mut known: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    for (p, s) in &text {
        for (name, path) in names(s) {
            let mut parts = path.rsplit("::");
            let Some(found) = parts.next().and_then(|f| all.get(f)) else { continue };
            let module = parts.next().unwrap_or("");
            let here: Vec<_> = found.iter().filter(|f| f.0 == *p).collect();
            let there: Vec<_> = found.iter().filter(|f| f.0.file_stem().is_some_and(|s| s == module) || f.0.parent().is_some_and(|d| d.ends_with(module))).collect();
            let which = if !module.is_empty() && !there.is_empty() { there } else if !here.is_empty() { here } else { found.iter().collect() };
            known.entry(name).or_default().extend(which.into_iter().map(|f| f.1.clone()));
        }
    }
    // Lists of functions that go by their own names.
    let own: Vec<(String, String)> = all.iter().filter(|(_, d)| d.len() == 1).map(|(n, d)| (format!("_{n}"), d[0].1.clone())).collect();
    for (n, s) in &own {
        known.entry(n).or_insert_with(|| BTreeSet::from([s.clone()]));
    }
    let rows: String = known.iter().map(|(n, s)| (n, settle(n, s))).filter(|(_, s)| is_special(s)).map(|(n, s)| format!("    ({n:?}, {s:?}),\n")).collect();
    let out = Path::new(&std::env::var("OUT_DIR").unwrap()).join("shapes.rs");
    std::fs::write(out, format!("/// By name, in order.\nstatic SHAPES: &[(&str, &str)] = &[\n{rows}];\n")).unwrap();
}
