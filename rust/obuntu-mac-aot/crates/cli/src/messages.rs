//! `audit --messages`: the messages that apps send and nothing answers: neither a class of the
//! engine nor one of the app has a method of that name.

use obuntu_macho::fat::{select_slice, ArchPreference};
use obuntu_macho::fixups::analyze_fixups;
use obuntu_macho::MachOImage;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::CStr;
use std::path::PathBuf;

/// Every message that a class of the engine answers.
fn answered() -> HashSet<String> {
    use obuntu_abi_objc::runtime::ObjcClass;
    let mut n = 0u32;
    let all = obuntu_abi_objc::method::objc_copyClassList(&mut n);
    let mut names = HashSet::new();
    for i in 0..n as usize {
        // SAFETY: the list just made, of classes that stay.
        let class = unsafe { &**all.add(i) };
        // SAFETY: a class's own.
        let meta: Option<&ObjcClass> = unsafe { class.isa.as_ref() };
        for c in [Some(class), meta].into_iter().flatten() {
            // SAFETY: selectors are strings that stay.
            names.extend(c.methods.read().unwrap().keys().map(|&s| unsafe { CStr::from_ptr(s as *const _) }.to_string_lossy().into_owned()));
        }
    }
    names
}

struct Messages {
    sent: HashSet<String>,
    own: HashSet<String>,
}

fn read(path: &PathBuf, pref: ArchPreference) -> Option<Messages> {
    let raw = std::fs::read(path).ok()?;
    let sel = select_slice(&raw, pref).ok()?;
    let b = &raw[sel.offset..sel.offset + sel.size];
    let img = MachOImage::parse(b).ok()?;
    let to: HashMap<u64, u64> = analyze_fixups(&img, b).ok()?.rebases.iter().map(|r| (r.address, r.target_va)).collect();
    let sections: Vec<_> = img.segments.iter().flat_map(|s| &s.sections).collect();
    let bytes = |va: u64| {
        let s = sections.iter().find(|s| (s.addr..s.addr + s.size).contains(&va))?;
        b.get(s.offset as usize + (va - s.addr) as usize..)
    };
    let name = |va: u64| {
        let t = bytes(va)?;
        let end = t.iter().position(|&c| c == 0)?;
        let t = std::str::from_utf8(&t[..end]).ok()?;
        (!t.is_empty() && t.len() < 300).then(|| t.to_owned())
    };
    let named = |n: &'static str| sections.iter().filter(move |s| s.sectname == n);
    let slots = |n: &'static str| named(n).flat_map(|s| (s.addr..s.addr + s.size).step_by(8));
    let is_code = |va: u64| named("__text").any(|s| (s.addr..s.addr + s.size).contains(&va));
    let sent = slots("__objc_selrefs").filter_map(|a| name(*to.get(&a)?)).collect();
    // A method is its name, its types and its code: as addresses, or as distances from here.
    let mut own: HashSet<String> = ["__objc_const", "__objc_data", "__data"].into_iter().flat_map(slots).filter_map(|a| {
        let code = *to.get(&(a + 16))?;
        (is_code(code)).then(|| name(*to.get(&a)?))?
    }).collect();
    for s in named("__objc_methlist") {
        for a in (s.addr..(s.addr + s.size).saturating_sub(12)).step_by(4) {
            let far = |at: u64| Some(at.wrapping_add_signed(i32::from_le_bytes(bytes(at)?.get(..4)?.try_into().ok()?) as i64));
            let (Some(slot), Some(code)) = (far(a), far(a + 8)) else { continue };
            if is_code(code) {
                own.extend(to.get(&slot).and_then(|&n| name(n)));
            }
        }
    }
    Some(Messages { sent, own })
}

pub fn report(targets: &[(String, Vec<PathBuf>)], pref: ArchPreference) {
    let engine = answered();
    let mut missing: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for (app, paths) in targets {
        let all: Vec<Messages> = paths.iter().filter_map(|p| read(p, pref)).collect();
        let own: HashSet<&String> = all.iter().flat_map(|m| &m.own).collect();
        let sent: HashSet<&String> = all.iter().flat_map(|m| &m.sent).collect();
        for s in sent {
            if !engine.contains(s) && !own.contains(s) {
                missing.entry(s.clone()).or_default().push(app);
            }
        }
    }
    let mut missing: Vec<_> = missing.into_iter().collect();
    missing.sort_by_key(|m| std::cmp::Reverse(m.1.len()));
    println!("{} messages that nothing answers:", missing.len());
    for (name, apps) in missing {
        println!("  {}x  {name}  ({})", apps.len(), apps.join(", "));
    }
}
