//! Register one Mach-O image with the runtime: selector uniquing, class
//! realization (`class_ro_t`, relative and absolute method lists, non-fragile
//! ivar sliding), categories, protocols, then `+load`.

use super::abi::{self, read_u32, read_u64, write_i32};
use super::{ClassData, Runtime, FAST_DATA_MASK, RO_META};

const MAX_COUNT: u32 = 100_000;

pub fn map_image(rt: &mut Runtime, path: &str, lo: u64, hi: u64, sects: &[super::Section]) {
    if rt.images.iter().any(|i| i.path == path) {
        return;
    }
    let mut image = super::ImageRec { path: path.to_string(), class_loads: Vec::new(), cat_loads: Vec::new(), done: false };
    let find = |name: &str| sects.iter().find(|s| s.sect == name).map(|s| (s.addr, s.size));
    let info_flags = find("__objc_imageinfo")
        .map(|(a, _)| read_u32(a + 4))
        .unwrap_or(0);
    let cat_has_class_props = info_flags & (1 << 6) != 0;

    if let Some((a, n)) = find("__objc_selrefs") {
        fix_selrefs(rt, a, n, lo, hi);
    }
    let mut classes = Vec::new();
    if let Some((a, n)) = find("__objc_classlist") {
        each_ptr(a, n, |p| classes.push(p));
    }
    if let Some((a, n)) = find("__objc_nlclslist") {
        each_ptr(a, n, |p| {
            if !classes.contains(&p) {
                classes.push(p);
            }
        });
    }
    let mut stack = Vec::new();
    for c in &classes {
        realize(rt, *c, lo, hi, &mut stack);
    }
    if let Some((a, n)) = find("__objc_classrefs").or_else(|| find("__objc_superrefs")) {
        each_ptr(a, n, |p| realize(rt, p, lo, hi, &mut stack));
    }
    if let Some((a, n)) = find("__objc_superrefs") {
        each_ptr(a, n, |p| realize(rt, p, lo, hi, &mut stack));
    }
    if let Some((a, n)) = find("__objc_protolist") {
        each_ptr(a, n, |p| register_protocol(rt, p, lo, hi));
    }
    // Snapshot +load before categories so a category cannot hide the class method.
    if let Some((a, n)) = find("__objc_nlclslist") {
        each_ptr(a, n, |p| {
            let (meta, load_sel) = match rt.data.get(&p) {
                Some(d) => (d.meta, rt.sel_load),
                None => return,
            };
            let imp = method_imp(rt, meta, load_sel);
            if let Some(d) = rt.data.get_mut(&p) {
                d.load_imp = imp;
                image.class_loads.push(p);
            }
        });
    }
    if let Some((a, n)) = find("__objc_catlist") {
        each_ptr(a, n, |p| attach_category(rt, p, lo, hi, cat_has_class_props, false, &mut image));
    }
    if let Some((a, n)) = find("__objc_nlcatlist") {
        each_ptr(a, n, |p| attach_category(rt, p, lo, hi, cat_has_class_props, true, &mut image));
    }
    if std::env::var_os("OBUNTU_MAC_DEBUG").is_some() {
        eprintln!("obuntu-mac: objc image {path}: {} classes", classes.len());
    }
    rt.images.push(image);
}

/// Classes and categories that need `+load`, superclass first. The caller
/// invokes the implementations without holding the runtime lock, so `+load`
/// can `dlopen` another image.
pub fn plan_loads(rt: &mut Runtime, path: &str) -> Vec<(u64, u64)> {
    let idx = match rt.images.iter().position(|i| i.path == path) {
        Some(i) if !rt.images[i].done => i,
        _ => return Vec::new(),
    };
    let classes = rt.images[idx].class_loads.clone();
    let cats = rt.images[idx].cat_loads.clone();
    rt.images[idx].done = true;
    let mut out = Vec::new();
    for c in classes {
        plan_one(rt, c, &mut out);
    }
    for (cls, imp) in cats {
        if imp != 0 && cls != 0 {
            out.push((cls, imp));
        }
    }
    out
}

fn plan_one(rt: &mut Runtime, cls: u64, out: &mut Vec<(u64, u64)>) {
    let (super_c, imp, already) = match rt.data.get(&cls) {
        Some(d) => (d.superclass, d.load_imp, d.load_called),
        None => return,
    };
    if already {
        return;
    }
    if let Some(d) = rt.data.get_mut(&cls) {
        d.load_called = true;
    }
    if super_c != 0 {
        plan_one(rt, super_c, out);
    }
    if imp != 0 {
        out.push((cls, imp));
    }
}

fn method_imp(rt: &Runtime, cls: u64, sel: u64) -> u64 {
    let mut c = cls;
    let mut guard = 0;
    while c != 0 && guard < 64 {
        if let Some(d) = rt.data.get(&c) {
            if let Some(m) = d.methods.iter().rev().find(|m| m.name == sel) {
                return m.imp;
            }
            c = d.superclass;
        } else {
            break;
        }
        guard += 1;
    }
    0
}

fn each_ptr(addr: u64, size: u64, mut f: impl FnMut(u64)) {
    if addr == 0 || size < 8 {
        return;
    }
    let n = (size / 8).min(MAX_COUNT as u64);
    for i in 0..n {
        let p = read_u64(addr + i * 8);
        if p != 0 {
            f(p);
        }
    }
}

fn fix_selrefs(rt: &mut Runtime, addr: u64, size: u64, lo: u64, hi: u64) {
    let n = (size / 8).min(MAX_COUNT as u64);
    for i in 0..n {
        let slot = addr + i * 8;
        let p = read_u64(slot);
        if p == 0 {
            continue;
        }
        if let Some(name) = abi::cstr_in(p, lo, hi) {
            let sel = rt.intern_existing(&name, p);
            if sel != p {
                abi::write_u64(slot, sel);
            }
        }
    }
}

/// Realize `cls` if it points at an Objective-C class inside this image
/// (or is already a runtime class). Safe to call more than once.
pub fn realize(rt: &mut Runtime, cls: u64, lo: u64, hi: u64, stack: &mut Vec<u64>) {
    if cls == 0 || rt.data.contains_key(&cls) || stack.contains(&cls) {
        return;
    }
    if cls < lo || cls + 40 > hi {
        return;
    }
    let bits = read_u64(cls + 32);
    let ro = bits & FAST_DATA_MASK;
    if ro < lo || ro + 72 > hi {
        return;
    }
    let name_ptr = read_u64(ro + 24);
    let Some(name) = abi::cstr_in(name_ptr, lo, hi) else { return };
    stack.push(cls);
    let superclass = read_u64(cls + 8);
    let isa = read_u64(cls);
    if superclass != 0 {
        if rt.data.contains_key(&superclass) || (superclass >= lo && superclass < hi) {
            realize(rt, superclass, lo, hi, stack);
        }
    }
    let flags = read_u32(ro);
    let is_meta = flags & RO_META != 0;
    let istart = read_u32(ro + 4);
    let isize = read_u32(ro + 8);
    let super_size = rt.data.get(&superclass).map(|d| d.instance_size).unwrap_or(0);
    let (instance_start, instance_size) = slide_ivars(ro, lo, hi, istart, isize, super_size, is_meta);
    let methods_ptr = read_u64(ro + 32);
    let mut methods = parse_methods(rt, methods_ptr, lo, hi);
    let ivars = parse_ivars(ro, lo, hi);
    let protocols = parse_protocol_list(read_u64(ro + 40), lo, hi);
    for p in &protocols {
        register_protocol(rt, *p, lo, hi);
    }
    let properties = parse_properties(read_u64(ro + 64), lo, hi);
    let meta = if is_meta { isa } else { isa };
    let mut data = ClassData::blank(name.clone(), is_meta);
    data.superclass = if rt.data.contains_key(&superclass) { superclass } else { 0 };
    data.meta = meta;
    data.instance_start = instance_start;
    data.instance_size = instance_size.max(if is_meta { 40 } else { 8 });
    data.ro = ro;
    // RO_HAS_SWIFT_INITIALIZER (0x40): class_ro_t has a trailing swiftMetadataInitializer
    // (ro+72) that the ObjC runtime must run before the class is first used.
    if !is_meta && flags & 0x40 != 0 && ro + 80 <= hi {
        data.swift_init = read_u64(ro + 72);
    }
    data.methods.append(&mut methods);
    data.ivars = ivars;
    data.protocols = protocols;
    data.properties = properties;
    data.has_default_rr = !data.methods.iter().any(|m| rt.is_rr_selector(m.name));
    data.published = true;
    rt.install_empty_cache(cls);
    // A duplicate name keeps the first class for objc_getClass (a placeholder
    // created while binding, or an earlier image). This class object still
    // receives messages sent directly at it.
    if !is_meta {
        rt.classes.entry(name).or_insert(cls);
    }
    if is_meta {
        // Metaclasses are found through the class, not by name.
        if let Some(addr) = rt.classes.get(&data.name).copied() {
            if addr != 0 {
                if let Some(c) = rt.data.get_mut(&addr) {
                    if c.meta == 0 {
                        c.meta = cls;
                    }
                }
            }
        }
    }
    rt.data.insert(cls, data);
    if !is_meta && isa != 0 && isa != cls {
        realize(rt, isa, lo, hi, stack);
        if let Some(d) = rt.data.get_mut(&cls) {
            d.meta = isa;
            d.twin = isa;
        }
        if let Some(d) = rt.data.get_mut(&isa) {
            d.twin = cls;
        }
    }
    stack.pop();
}

fn slide_ivars(ro: u64, lo: u64, hi: u64, istart: u32, isize: u32, super_size: u32, is_meta: bool) -> (u32, u32) {
    let delta = if !is_meta && super_size > istart { super_size - istart } else { 0 };
    let list = read_u64(ro + 48);
    if list != 0 && list >= lo && list + 8 <= hi {
        let entsize = (read_u32(list) & !3).max(32);
        let count = read_u32(list + 4).min(MAX_COUNT);
        if entsize >= 8 && entsize < 256 {
            for i in 0..count {
                let ent = list + 8 + i as u64 * entsize as u64;
                if ent + 8 > hi {
                    break;
                }
                let off_ptr = read_u64(ent);
                if off_ptr >= lo && off_ptr + 4 <= hi {
                    let cur = read_u32(off_ptr) as i32;
                    write_i32(off_ptr, cur.wrapping_add(delta as i32));
                }
            }
        }
    }
    let start = istart + delta;
    let mut size = isize + delta;
    if size < super_size && !is_meta {
        size = super_size;
    }
    if size < start {
        size = start;
    }
    size = (size + 7) & !7;
    (start, size.max(8))
}

pub(super) fn parse_methods(rt: &mut Runtime, list: u64, lo: u64, hi: u64) -> Vec<Box<super::Method>> {
    let mut out = Vec::new();
    if list == 0 || list < lo || list + 8 > hi {
        return out;
    }
    let ef = read_u32(list);
    let count = read_u32(list + 4).min(MAX_COUNT);
    let relative = ef & 0x8000_0000 != 0;
    let direct_sel = ef & 0x4000_0000 != 0;
    let entsize = if relative {
        let e = ef & 0x3fff_fffc;
        if e == 0 { 12 } else { e }
    } else {
        let e = ef & !3;
        if e == 0 { 24 } else { e }
    };
    if entsize < 12 || entsize > 64 {
        return out;
    }
    for i in 0..count {
        let ent = list + 8 + i as u64 * entsize as u64;
        if ent + entsize as u64 > hi {
            break;
        }
        let (sel, types, imp) = if relative {
            let name_addr = (ent as i64 + abi::read_i32(ent) as i64) as u64;
            let types_addr = ((ent + 4) as i64 + abi::read_i32(ent + 4) as i64) as u64;
            let imp = ((ent + 8) as i64 + abi::read_i32(ent + 8) as i64) as u64;
            let sel = resolve_rel_sel(rt, name_addr, direct_sel, lo, hi);
            (sel, types_addr, imp)
        } else {
            let name = read_u64(ent);
            let types = read_u64(ent + 8);
            let imp = read_u64(ent + 16);
            (resolve_sel(rt, name, lo, hi), types, imp)
        };
        if sel == 0 || imp == 0 {
            continue;
        }
        out.push(Box::new(super::Method { name: sel, types, imp }));
    }
    out
}

/// Relative method lists normally point to a `__objc_selrefs` slot (`SEL *`); `fix_selrefs`
/// may already have replaced that slot with an interned selector pointer outside `[lo, hi]`.
/// When `direct` (flag 0x4000_0000) is set, `addr` points directly to the C-string.
fn resolve_rel_sel(rt: &mut Runtime, addr: u64, direct: bool, lo: u64, hi: u64) -> u64 {
    if direct {
        return resolve_sel(rt, addr, lo, hi);
    }
    if addr >= lo && addr + 8 <= hi {
        let p = read_u64(addr);
        if rt.is_known_sel(p) {
            return p;
        }
        if let Some(s) = abi::cstr_in(p, lo, hi) {
            return rt.intern_existing(&s, p);
        }
    }
    if let Some(s) = abi::cstr_in(addr, lo, hi) {
        return rt.intern_existing(&s, addr);
    }
    0
}

fn resolve_sel(rt: &mut Runtime, addr: u64, lo: u64, hi: u64) -> u64 {
    if rt.is_known_sel(addr) {
        return addr;
    }
    if let Some(s) = abi::cstr_in(addr, lo, hi) {
        return rt.intern_existing(&s, addr);
    }
    if addr >= lo && addr + 8 <= hi {
        let p = read_u64(addr);
        if rt.is_known_sel(p) {
            return p;
        }
        if let Some(s) = abi::cstr_in(p, lo, hi) {
            return rt.intern_existing(&s, p);
        }
    }
    0
}

fn parse_ivars(ro: u64, lo: u64, hi: u64) -> Vec<super::Ivar> {
    let mut out = Vec::new();
    let list = read_u64(ro + 48);
    if list == 0 || list < lo || list + 8 > hi {
        return out;
    }
    let entsize = (read_u32(list) & !3).max(32);
    let count = read_u32(list + 4).min(MAX_COUNT);
    if entsize < 32 || entsize > 128 {
        return out;
    }
    for i in 0..count {
        let ent = list + 8 + i as u64 * entsize as u64;
        if ent + 32 > hi {
            break;
        }
        let off_ptr = read_u64(ent);
        let offset = if off_ptr >= lo && off_ptr + 4 <= hi { read_u32(off_ptr) } else { 0 };
        out.push(super::Ivar {
            abi: ent,
            offset,
            name: read_u64(ent + 8),
            typ: read_u64(ent + 16),
            align: read_u32(ent + 24),
            size: read_u32(ent + 28),
        });
    }
    out
}

fn parse_properties(list: u64, lo: u64, hi: u64) -> Vec<(u64, u64)> {
    let mut out = Vec::new();
    if list == 0 || list < lo || list + 8 > hi {
        return out;
    }
    let entsize = (read_u32(list) & !3).max(16);
    let count = read_u32(list + 4).min(MAX_COUNT);
    if entsize < 16 || entsize > 64 {
        return out;
    }
    for i in 0..count {
        let ent = list + 8 + i as u64 * entsize as u64;
        if ent + 16 > hi {
            break;
        }
        out.push((read_u64(ent), read_u64(ent + 8)));
    }
    out
}

fn parse_protocol_list(list: u64, lo: u64, hi: u64) -> Vec<u64> {
    let mut out = Vec::new();
    if list == 0 || list < lo || list + 8 > hi {
        return out;
    }
    let count = read_u64(list).min(MAX_COUNT as u64);
    for i in 0..count {
        let ent = list + 8 + i * 8;
        if ent + 8 > hi {
            break;
        }
        let p = read_u64(ent);
        if p != 0 {
            out.push(p);
        }
    }
    out
}

fn register_protocol(rt: &mut Runtime, proto: u64, lo: u64, hi: u64) {
    if proto == 0 || proto < lo || proto + 16 > hi {
        return;
    }
    let name_ptr = read_u64(proto + 8);
    let Some(name) = abi::cstr_in(name_ptr, lo, hi) else { return };
    if !rt.protocol_methods.contains_key(&proto) {
        let mut methods = Vec::new();
        // required/optional instance and class methods
        for off in [24u64, 32, 40, 48] {
            if proto + off + 8 <= hi {
                methods.extend(parse_methods(rt, read_u64(proto + off), lo, hi));
            }
        }
        rt.protocol_methods.insert(proto, methods);
    }
    rt.protocols.entry(name).or_insert(proto);
}

fn attach_category(rt: &mut Runtime, cat: u64, lo: u64, hi: u64, class_props: bool, nonlazy: bool, image: &mut super::ImageRec) {
    if cat == 0 || cat < lo || cat + 48 > hi {
        return;
    }
    let cls = read_u64(cat + 8);
    if cls == 0 {
        return;
    }
    let mut stack = Vec::new();
    realize(rt, cls, lo, hi, &mut stack);
    if !rt.data.contains_key(&cls) {
        return;
    }
    let inst = parse_methods(rt, read_u64(cat + 16), lo, hi);
    let class_m = parse_methods(rt, read_u64(cat + 24), lo, hi);
    let protos = parse_protocol_list(read_u64(cat + 32), lo, hi);
    let props = parse_properties(read_u64(cat + 40), lo, hi);
    let load_imp = if nonlazy {
        class_m.iter().rev().find(|m| m.name == rt.sel_load).map(|m| m.imp).unwrap_or(0)
    } else {
        0
    };
    let overrides_rr = inst.iter().any(|m| rt.is_rr_selector(m.name));
    let meta = rt.data.get(&cls).map(|d| d.meta).unwrap_or(0);
    if let Some(d) = rt.data.get_mut(&cls) {
        for m in inst {
            d.methods.push(m);
        }
        d.protocols.extend(protos);
        d.properties.extend(props);
        if overrides_rr {
            d.has_default_rr = false;
        }
    }
    if meta != 0 {
        if let Some(d) = rt.data.get_mut(&meta) {
            for m in class_m {
                d.methods.push(m);
            }
        }
    }
    if class_props && cat + 56 <= hi {
        let cp = parse_properties(read_u64(cat + 48), lo, hi);
        if meta != 0 {
            if let Some(d) = rt.data.get_mut(&meta) {
                d.properties.extend(cp);
            }
        }
    }
    rt.flush_cache(cls);
    if meta != 0 {
        rt.flush_cache(meta);
    }
    if nonlazy && load_imp != 0 {
        image.cat_loads.push((cls, load_imp));
    }
}
