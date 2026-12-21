//! Swift dynamic casting (`swift_dynamicCast` and specialized class, ObjC,
//! protocol, and metatype cast entry points).
//!
//! Handles exact matches, class hierarchy casts (Swift + ObjC), existential
//! unwrapping/boxing (opaque, class, and Error existentials), Optional
//! unwrapping/wrapping, metatype casts, tuple casts, and Foundation ObjC
//! bridging (`String <-> NSString`, `Array <-> NSArray`, `Dictionary <-> NSDictionary`,
//! `Data <-> NSData`, `Int/Double/Bool <-> NSNumber`).

#![allow(non_snake_case, dead_code)]

use super::abi::{fatal, rd64, wr64};
use super::{conformance, errors, generic, heap, interop, metadata, overlays, stdlib};
use crate::frameworks::objc;

pub const DCF_UNCONDITIONAL: usize = 0x1;
pub const DCF_TAKE_ON_SUCCESS: usize = 0x2;
pub const DCF_DESTROY_ON_FAILURE: usize = 0x4;

fn finish_copy_or_take(ty: u64, dst: u64, src: u64, take: bool) {
    if take {
        metadata::vwt_init_with_take(ty, dst, src);
    } else {
        metadata::vwt_init_with_copy(ty, dst, src);
    }
}

fn check_protocols(ty: u64, ex_md: u64) -> Option<Vec<u64>> {
    let sup = metadata::existential_superclass(ex_md);
    if sup != 0 {
        let cls = metadata::class_object_of(ty);
        if cls == 0 || !interop::is_subclass_of(cls, sup) {
            return None;
        }
    }
    let mut wts = Vec::new();
    for p in metadata::existential_protocols(ex_md) {
        if p & 1 != 0 || conformance::protocol_is_objc(p) {
            let op = p & !1;
            let cls = metadata::class_object_of(ty);
            if cls == 0 || !objc::class_conforms_to_protocol(cls, op) {
                return None;
            }
        } else {
            let wt = conformance::swift_conformsToProtocol2(ty, p);
            if wt == 0 {
                return None;
            }
            wts.push(wt);
        }
    }
    Some(wts)
}

/// Core recursive dynamic cast (does not trap or destroy `src` on failure — the
/// outer `swift_dynamicCast` applies `DCF_UNCONDITIONAL` / `DCF_DESTROY_ON_FAILURE`).
fn cast_inner(dst: u64, src: u64, src_ty: u64, dst_ty: u64, take: bool) -> bool {
    if src_ty == 0 || dst_ty == 0 {
        return false;
    }
    // 1. Exact type match
    if src_ty == dst_ty {
        finish_copy_or_take(src_ty, dst, src, take);
        return true;
    }

    // 1b. Source is AnyHashable -> unwrap concrete value & recurse
    if src_ty == stdlib::md_any_hashable() {
        let (dyn_ty, val_ptr, _) = stdlib::any_hashable_project(src);
        if dyn_ty == 0 || val_ptr == 0 {
            return false;
        }
        let ok = cast_inner(dst, val_ptr, dyn_ty, dst_ty, false);
        if ok && take {
            metadata::vwt_destroy(src_ty, src);
        }
        return ok;
    }

    let sk = metadata::kind(src_ty);
    let dk = metadata::kind(dst_ty);

    // 1c. Target is AnyHashable (and source is not existential — existentials unwrap in step 2 first)
    if dst_ty == stdlib::md_any_hashable() && sk != metadata::K_EXISTENTIAL {
        let wt = conformance::swift_conformsToProtocol2(src_ty, stdlib::proto_hashable());
        stdlib::any_hashable_init(dst, src, src_ty, wt, take);
        return true;
    }

    // 2. Source is existential -> unwrap concrete value & recurse
    if sk == metadata::K_EXISTENTIAL {
        match metadata::existential_repr(src_ty) {
            metadata::ExRepr::Opaque => {
                let (dyn_ty, val_ptr) = metadata::opaque_existential_project(src);
                if dyn_ty == 0 {
                    return false;
                }
                // Copy/take from projected value; if `take` and boxed, destroy outer container after.
                let ok = cast_inner(dst, val_ptr, dyn_ty, dst_ty, false);
                if ok && take {
                    metadata::vwt_destroy(src_ty, src);
                }
                return ok;
            }
            metadata::ExRepr::Class => {
                let obj = rd64(src);
                if obj == 0 {
                    return false;
                }
                let dyn_ty = interop::swift_getObjectType(obj);
                let mut tmp = obj;
                let ok = cast_inner(dst, &mut tmp as *mut u64 as u64, dyn_ty, dst_ty, false);
                if ok && take {
                    heap::swift_unknownObjectRelease(obj);
                }
                return ok;
            }
            metadata::ExRepr::Error => {
                let err = rd64(src);
                if err == 0 {
                    return false;
                }
                if dk == metadata::K_EXISTENTIAL && metadata::existential_is_error(dst_ty) {
                    if !take {
                        errors::swift_errorRetain(err);
                    }
                    wr64(dst, err);
                    return true;
                }
                // Cast `any Error` -> `NSError`
                let ns_err = objc::class_by_name("NSError");
                if ns_err != 0 && metadata::class_object_of(dst_ty) == ns_err {
                    if !take {
                        errors::swift_errorRetain(err);
                    }
                    wr64(dst, err);
                    return true;
                }
                if errors::is_native_error_box(err) {
                    let ety = errors::box_type(err);
                    let eptr = errors::box_value_ptr(err);
                    let ok = cast_inner(dst, eptr, ety, dst_ty, false);
                    if ok && take {
                        errors::swift_errorRelease(err);
                    }
                    return ok;
                }
                let dyn_ty = interop::swift_getObjectType(err);
                let mut tmp = err;
                let ok = cast_inner(dst, &mut tmp as *mut u64 as u64, dyn_ty, dst_ty, false);
                if ok && take {
                    errors::swift_errorRelease(err);
                }
                return ok;
            }
        }
    }

    // 2b. Source is an existential metatype (`any P.Type`) -> unwrap the dynamic metatype & recurse
    if sk == metadata::K_EXISTENTIAL_METATYPE && dk != metadata::K_EXISTENTIAL_METATYPE {
        let mut v = rd64(src);
        if v == 0 {
            return false;
        }
        let dyn_ty = metadata::metatype_metadata(v);
        return cast_inner(dst, &mut v as *mut u64 as u64, dyn_ty, dst_ty, false);
    }

    // 2c. Target is an existential metatype (`AnyClass`, `any P.Type`): the source metatype's
    // instance type must satisfy the existential's constraints; store `{ metadata, wtables... }`.
    if dk == metadata::K_EXISTENTIAL_METATYPE {
        let v = match sk {
            metadata::K_METATYPE | metadata::K_EXISTENTIAL_METATYPE => rd64(src),
            _ => return false,
        };
        if v == 0 {
            return false;
        }
        let inst = rd64(dst_ty + 8);
        match metadata::kind(inst) {
            metadata::K_EXISTENTIAL => {
                if metadata::existential_is_class_bound(inst) && metadata::class_object_of(v) == 0 {
                    return false;
                }
                if let Some(wts) = check_protocols(v, inst) {
                    wr64(dst, v);
                    for (i, w) in wts.iter().enumerate() {
                        wr64(dst + 8 + 8 * i as u64, *w);
                    }
                    return true;
                }
                return false;
            }
            metadata::K_EXISTENTIAL_METATYPE => {
                // `any P.Type.Type`: the source value is itself a metatype
                if metadata::kind(v) != metadata::K_METATYPE {
                    return false;
                }
                let mut inner = rd64(v + 8);
                let mut tmp = [0u64; 8];
                if cast_inner(tmp.as_mut_ptr() as u64, &mut inner as *mut u64 as u64, v, inst, false) {
                    wr64(dst, v);
                    let nwt = metadata::existential_metatype_num_wt(dst_ty);
                    for i in 0..nwt {
                        wr64(dst + 8 + 8 * i as u64, tmp[1 + i]);
                    }
                    return true;
                }
                return false;
            }
            _ => return false,
        }
    }

    // 3. Target is existential -> box value into existential container
    if dk == metadata::K_EXISTENTIAL {
        match metadata::existential_repr(dst_ty) {
            metadata::ExRepr::Error => {
                let wt = conformance::swift_conformsToProtocol2(src_ty, stdlib::proto_error());
                if wt != 0 {
                    let pair = errors::swift_allocError(src_ty, wt, src, take as u8);
                    wr64(dst, pair.error);
                    return true;
                }
                // NSError directly into `any Error`
                if let Some(obj) = extract_class_object(src, src_ty) {
                    let ns_err = objc::class_by_name("NSError");
                    if ns_err != 0 && interop::is_subclass_of(objc::object_get_class(obj), ns_err) {
                        if !take {
                            interop::objc_retain(obj);
                        }
                        wr64(dst, obj);
                        return true;
                    }
                }
                return false;
            }
            metadata::ExRepr::Class => {
                // Target is AnyObject or class-bound protocol existential
                if let Some(obj) = extract_class_object(src, src_ty) {
                    let dyn_ty = interop::swift_getObjectType(obj);
                    if let Some(wts) = check_protocols(dyn_ty, dst_ty) {
                        if !take {
                            heap::swift_unknownObjectRetain(obj);
                        }
                        wr64(dst, obj);
                        for (i, w) in wts.iter().enumerate() {
                            wr64(dst + 8 + 8 * i as u64, *w);
                        }
                        return true;
                    }
                }
                // ObjC/Swift class metatype (e.g. `NSURLProtocol.Type`) casts to `AnyObject` on Darwin!
                if sk == metadata::K_METATYPE && metadata::existential_num_protocols(dst_ty) == 0 && metadata::existential_superclass(dst_ty) == 0 {
                    let meta_val = rd64(src);
                    let cls = metadata::class_object_of(meta_val);
                    if cls != 0 {
                        wr64(dst, cls);
                        return true;
                    }
                }
                // Bridge value types (String, Array, Dictionary, Int, Double, Bool, Data) to AnyObject!
                if metadata::existential_num_protocols(dst_ty) == 0 && metadata::existential_superclass(dst_ty) == 0 {
                    let bridged = super::swift_value::bridge_any(src, src_ty);
                    if take {
                        metadata::vwt_destroy(src_ty, src);
                    }
                    wr64(dst, bridged);
                    return true;
                }
                return false;
            }
            metadata::ExRepr::Opaque => {
                if let Some(wts) = check_protocols(src_ty, dst_ty) {
                    let buf = metadata::allocate_buffer(src_ty, dst);
                    finish_copy_or_take(src_ty, buf, src, take);
                    wr64(dst + 24, src_ty);
                    for (i, w) in wts.iter().enumerate() {
                        wr64(dst + 32 + 8 * i as u64, *w);
                    }
                    return true;
                }
                return false;
            }
        }
    }

    // 4. Optional handling
    if sk == metadata::K_OPTIONAL {
        let payload_src = rd64(generic::generic_args_ptr(src_ty));
        let tag = metadata::vwt_get_tag_sp(payload_src, src, 1);
        if dk == metadata::K_OPTIONAL {
            let payload_dst = rd64(generic::generic_args_ptr(dst_ty));
            if tag != 0 {
                // nil -> nil
                metadata::vwt_store_tag_sp(payload_dst, dst, 1, 1);
                return true;
            }
            if cast_inner(dst, src, payload_src, payload_dst, take) {
                metadata::vwt_store_tag_sp(payload_dst, dst, 0, 1);
                return true;
            }
            return false;
        }
        if tag != 0 {
            return false; // nil cannot cast to non-optional
        }
        return cast_inner(dst, src, payload_src, dst_ty, take);
    }
    if dk == metadata::K_OPTIONAL {
        let payload_dst = rd64(generic::generic_args_ptr(dst_ty));
        if cast_inner(dst, src, src_ty, payload_dst, take) {
            metadata::vwt_store_tag_sp(payload_dst, dst, 0, 1);
            return true;
        }
        return false;
    }

    // 5. Class / ObjC class casts
    if matches!(sk, metadata::K_CLASS | metadata::K_OBJC_WRAPPER)
        && matches!(dk, metadata::K_CLASS | metadata::K_OBJC_WRAPPER)
    {
        let obj = rd64(src);
        let dst_cls = metadata::class_object_of(dst_ty);
        if obj != 0 && dst_cls != 0 {
            let dyn_cls = objc::object_get_class(obj);
            if interop::is_subclass_of(dyn_cls, dst_cls) {
                if !take {
                    heap::swift_unknownObjectRetain(obj);
                }
                wr64(dst, obj);
                return true;
            }
        }
        return false;
    }

    // 6. Metatype casts
    if sk == metadata::K_METATYPE && dk == metadata::K_METATYPE {
        let val_md = rd64(src);
        let dst_inst = rd64(dst_ty + 8);
        let res = swift_dynamicCastMetatype(val_md, dst_inst);
        if res != 0 {
            wr64(dst, res);
            return true;
        }
        return false;
    }

    // 7. Value <-> Objective-C bridging (NSString <-> String, NSArray <-> Array,
    // NSDictionary <-> Dictionary, NSData <-> Data, NSNumber <-> Int/Double/Bool)
    if matches!(sk, metadata::K_CLASS | metadata::K_OBJC_WRAPPER) {
        let obj = rd64(src);
        // a boxed Swift value casts like the value inside
        if let Some((p, boxed)) = super::swift_value::unbox(obj) {
            let ok = cast_inner(dst, p, boxed, dst_ty, false);
            if ok && take {
                heap::swift_unknownObjectRelease(obj);
            }
            return ok;
        }
        if obj != 0 && overlays::bridge_objc_to_value(obj, dst, dst_ty) {
            if take {
                heap::swift_unknownObjectRelease(obj);
            }
            return true;
        }
    }
    if matches!(dk, metadata::K_CLASS | metadata::K_OBJC_WRAPPER) {
        if let Some(bridged) = overlays::bridge_value_to_objc(src, src_ty) {
            let dst_cls = metadata::class_object_of(dst_ty);
            if dst_cls != 0 && interop::is_subclass_of(objc::object_get_class(bridged), dst_cls) {
                if take {
                    metadata::vwt_destroy(src_ty, src);
                }
                wr64(dst, bridged);
                return true;
            }
            interop::objc_release(bridged);
        }
    }

    // 8. Tuple element-wise cast
    if sk == metadata::K_TUPLE && dk == metadata::K_TUPLE {
        let n = metadata::tuple_count(src_ty);
        if n == metadata::tuple_count(dst_ty) {
            for i in 0..n {
                let (st, so) = metadata::tuple_elt(src_ty, i);
                let (dt, doff) = metadata::tuple_elt(dst_ty, i);
                if !cast_inner(dst + doff as u64, src + so as u64, st, dt, false) {
                    for j in 0..i {
                        let (dt2, doff2) = metadata::tuple_elt(dst_ty, j);
                        metadata::vwt_destroy(dt2, dst + doff2 as u64);
                    }
                    return false;
                }
            }
            if take {
                metadata::vwt_destroy(src_ty, src);
            }
            return true;
        }
    }

    // 9. Covariant collection casts: Array<S> -> Array<D>, Dictionary<KS, VS> -> Dictionary<KD, VD>, Set<S> -> Set<D>
    if sk == metadata::K_STRUCT && dk == metadata::K_STRUCT {
        let sd = generic::descriptor_of(src_ty);
        let dd = generic::descriptor_of(dst_ty);
        if sd != 0 && sd == dd {
            if sd == stdlib::desc_array() {
                if cast_array(dst, src, src_ty, dst_ty, take) {
                    return true;
                }
            } else if sd == stdlib::desc_dictionary() {
                if cast_dictionary(dst, src, src_ty, dst_ty, take) {
                    return true;
                }
            } else if sd == stdlib::desc_set() {
                if cast_set(dst, src, src_ty, dst_ty, take) {
                    return true;
                }
            }
        }
    }

    false
}

fn cast_array(dst: u64, src: u64, src_ty: u64, dst_ty: u64, take: bool) -> bool {
    let s_elem = rd64(generic::generic_args_ptr(src_ty));
    let d_elem = rd64(generic::generic_args_ptr(dst_ty));
    if s_elem == 0 || d_elem == 0 {
        return false;
    }
    let raw = rd64(src);
    let storage = heap::bridge_pointer(raw);
    if storage < 0x1000 || storage == stdlib::empty_array_storage() {
        wr64(dst, stdlib::empty_array_storage());
        if take {
            metadata::vwt_destroy(src_ty, src);
        }
        return true;
    }
    // Bridged NSArray -> unwrap via overlays
    if heap::bridge_is_objc(raw) || !interop::is_native_object(storage) {
        if overlays::bridge_objc_to_value(storage, dst, dst_ty) {
            if take {
                metadata::vwt_destroy(src_ty, src);
            }
            return true;
        }
        return false;
    }
    let count = stdlib::array_count_of(storage);
    if count == 0 {
        wr64(dst, stdlib::empty_array_storage());
        if take {
            metadata::vwt_destroy(src_ty, src);
        }
        return true;
    }
    let s_base = stdlib::array_storage_elems(storage, s_elem);
    let s_stride = metadata::stride_of(s_elem).max(1) as u64;
    let d_stride = metadata::stride_of(d_elem).max(1) as u64;
    let (dst_storage, d_base) = stdlib::alloc_array_storage(d_elem, count, count);
    for i in 0..count {
        let sp = s_base + (i as u64) * s_stride;
        let dp = d_base + (i as u64) * d_stride;
        if !cast_inner(dp, sp, s_elem, d_elem, false) {
            for j in 0..i {
                metadata::vwt_destroy(d_elem, d_base + (j as u64) * d_stride);
            }
            wr64(dst_storage + 16, 0);
            heap::swift_release(dst_storage);
            return false;
        }
    }
    if take {
        metadata::vwt_destroy(src_ty, src);
    }
    wr64(dst, dst_storage);
    true
}

fn cast_dictionary(dst: u64, src: u64, src_ty: u64, dst_ty: u64, take: bool) -> bool {
    let s_ga = generic::generic_args_ptr(src_ty);
    let d_ga = generic::generic_args_ptr(dst_ty);
    if s_ga == 0 || d_ga == 0 {
        return false;
    }
    let (ks, vs) = (rd64(s_ga), rd64(s_ga + 8));
    let (kd, vd) = (rd64(d_ga), rd64(d_ga + 8));
    if ks == 0 || vs == 0 || kd == 0 || vd == 0 {
        return false;
    }
    let raw = rd64(src);
    let mut storage = heap::bridge_pointer(raw);
    let mut temp_converted = 0u64;
    if storage < 0x1000 || storage == stdlib::empty_dict_singleton() {
        wr64(dst, stdlib::empty_dict_singleton());
        if take {
            metadata::vwt_destroy(src_ty, src);
        }
        return true;
    }
    if heap::bridge_is_objc(raw) || !interop::is_native_object(storage) {
        temp_converted = overlays::bridge_nsdict_to_dict(storage, ks, vs);
        storage = temp_converted;
    }
    let entries = stdlib::dict_occupied_entries(storage, ks, vs, false);
    if entries.is_empty() {
        if temp_converted != 0 && temp_converted != stdlib::empty_dict_singleton() {
            heap::swift_release(temp_converted);
        }
        wr64(dst, stdlib::empty_dict_singleton());
        if take {
            metadata::vwt_destroy(src_ty, src);
        }
        return true;
    }
    let dst_storage = stdlib::alloc_dict_storage_ex(kd, vd, entries.len(), false);
    let kd_wt = conformance::swift_conformsToProtocol2(kd, stdlib::proto_hashable());
    let kd_sz = metadata::size_of(kd).max(1);
    let vd_sz = metadata::size_of(vd).max(1);
    let mut kbuf = vec![0u8; kd_sz];
    let mut vbuf = vec![0u8; vd_sz];
    for (kp, vp) in entries {
        if !cast_inner(kbuf.as_mut_ptr() as u64, kp, ks, kd, false) {
            heap::swift_release(dst_storage);
            if temp_converted != 0 && temp_converted != stdlib::empty_dict_singleton() {
                heap::swift_release(temp_converted);
            }
            return false;
        }
        if !cast_inner(vbuf.as_mut_ptr() as u64, vp, vs, vd, false) {
            metadata::vwt_destroy(kd, kbuf.as_mut_ptr() as u64);
            heap::swift_release(dst_storage);
            if temp_converted != 0 && temp_converted != stdlib::empty_dict_singleton() {
                heap::swift_release(temp_converted);
            }
            return false;
        }
        stdlib::dict_insert_take(
            dst_storage,
            kd,
            vd,
            kd_wt,
            kbuf.as_mut_ptr() as u64,
            vbuf.as_mut_ptr() as u64,
            false,
        );
    }
    if temp_converted != 0 && temp_converted != stdlib::empty_dict_singleton() {
        heap::swift_release(temp_converted);
    }
    if take {
        metadata::vwt_destroy(src_ty, src);
    }
    wr64(dst, dst_storage);
    true
}

fn cast_set(dst: u64, src: u64, src_ty: u64, dst_ty: u64, take: bool) -> bool {
    let s_elem = rd64(generic::generic_args_ptr(src_ty));
    let d_elem = rd64(generic::generic_args_ptr(dst_ty));
    if s_elem == 0 || d_elem == 0 {
        return false;
    }
    let raw = rd64(src);
    let storage = heap::bridge_pointer(raw);
    if storage < 0x1000 || storage == stdlib::empty_set_singleton() {
        wr64(dst, stdlib::empty_set_singleton());
        if take {
            metadata::vwt_destroy(src_ty, src);
        }
        return true;
    }
    let entries = stdlib::dict_occupied_entries(storage, s_elem, 0, true);
    if entries.is_empty() {
        wr64(dst, stdlib::empty_set_singleton());
        if take {
            metadata::vwt_destroy(src_ty, src);
        }
        return true;
    }
    let dst_storage = stdlib::alloc_dict_storage_ex(d_elem, 0, entries.len(), true);
    let d_wt = conformance::swift_conformsToProtocol2(d_elem, stdlib::proto_hashable());
    let d_sz = metadata::size_of(d_elem).max(1);
    let mut ebuf = vec![0u8; d_sz];
    for (kp, _) in entries {
        if !cast_inner(ebuf.as_mut_ptr() as u64, kp, s_elem, d_elem, false) {
            heap::swift_release(dst_storage);
            return false;
        }
        stdlib::dict_insert_take(dst_storage, d_elem, 0, d_wt, ebuf.as_mut_ptr() as u64, 0, true);
    }
    if take {
        metadata::vwt_destroy(src_ty, src);
    }
    wr64(dst, dst_storage);
    true
}

fn extract_class_object(src: u64, src_ty: u64) -> Option<u64> {
    if matches!(metadata::kind(src_ty), metadata::K_CLASS | metadata::K_OBJC_WRAPPER) {
        let obj = rd64(src);
        if obj != 0 { Some(obj) } else { None }
    } else {
        None
    }
}

// ---------------------------------------------------------------- Public runtime entry points

pub extern "C" fn swift_dynamicCast(dst: u64, src: u64, src_ty: u64, dst_ty: u64, flags: usize) -> bool {
    let take = flags & DCF_TAKE_ON_SUCCESS != 0;
    let ok = cast_inner(dst, src, src_ty, dst_ty, take);
    if std::env::var_os("OBUNTU_MAC_DEBUG_CASTS").is_some() {
        eprintln!("cast {} -> {}: {ok}", generic::type_name(src_ty, true), generic::type_name(dst_ty, true));
    }
    if ok {
        return true;
    }
    if flags & DCF_DESTROY_ON_FAILURE != 0 {
        metadata::vwt_destroy(src_ty, src);
    }
    if flags & DCF_UNCONDITIONAL != 0 {
        let sn = generic::type_name(src_ty, true);
        let dn = generic::type_name(dst_ty, true);
        if std::env::var_os("OBUNTU_MAC_SWIFT_GUARD").is_some() {
            let td = generic::descriptor_of(src_ty);
            let ga = if td != 0 { generic::generic_args_ptr(src_ty) } else { 0 };
            let nparams = if td != 0 { super::desc::num_generic_params(td) } else { 0 };
            let mut gnames = Vec::new();
            for i in 0..nparams.min(4) {
                let a = rd64(ga + (i as u64) * 8);
                gnames.push(format!("{:#x}({})", a, if a != 0 { generic::type_name(a, true) } else { "0".into() }));
            }
            eprintln!(
                "  [dynamicCast FAIL] src={src_ty:#x}({sn}) td={td:#x} gargs=[{}] dst={dst_ty:#x}({dn}) dk={:#x}",
                gnames.join(", "),
                metadata::kind(dst_ty)
            );
            if metadata::kind(dst_ty) == metadata::K_EXISTENTIAL {
                for p in metadata::existential_protocols(dst_ty) {
                    let cds = super::sections::conformances_for_protocol(p);
                    eprintln!(
                        "    dst proto={p:#x}({}) conformances_count={}",
                        super::desc::qualified_name(p),
                        cds.len()
                    );
                }
            }
        }
        fatal(&format!("Could not cast value of type '{sn}' to '{dn}'"));
    }
    false
}

pub extern "C" fn swift_dynamicCastClass(obj: u64, target_type: u64) -> u64 {
    if obj == 0 || target_type == 0 {
        return 0;
    }
    let dyn_cls = objc::object_get_class(obj);
    let dst_cls = metadata::class_object_of(target_type);
    if interop::is_subclass_of(dyn_cls, dst_cls) { obj } else { 0 }
}

pub extern "C" fn swift_dynamicCastClassUnconditional(obj: u64, target_type: u64, _file: u64, _line: u32, _col: u32) -> u64 {
    let r = swift_dynamicCastClass(obj, target_type);
    if r == 0 {
        fatal(&format!("Could not cast class instance to '{}'", generic::type_name(target_type, true)));
    }
    r
}

pub extern "C" fn swift_dynamicCastUnknownClass(obj: u64, target_type: u64) -> u64 {
    swift_dynamicCastClass(obj, target_type)
}

pub extern "C" fn swift_dynamicCastUnknownClassUnconditional(obj: u64, target_type: u64, file: u64, line: u32, col: u32) -> u64 {
    swift_dynamicCastClassUnconditional(obj, target_type, file, line, col)
}

pub extern "C" fn swift_dynamicCastObjCClass(obj: u64, target_cls: u64) -> u64 {
    if obj == 0 || target_cls == 0 {
        return 0;
    }
    let dyn_cls = objc::object_get_class(obj);
    if interop::is_subclass_of(dyn_cls, target_cls) { obj } else { 0 }
}

pub extern "C" fn swift_dynamicCastObjCClassUnconditional(obj: u64, target_cls: u64, _file: u64, _line: u32, _col: u32) -> u64 {
    let r = swift_dynamicCastObjCClass(obj, target_cls);
    if r == 0 {
        fatal(&format!("Could not cast ObjC instance to '{}'", objc::class_name_of_class(target_cls)));
    }
    r
}

pub extern "C" fn swift_dynamicCastMetatype(src_md: u64, dst_md: u64) -> u64 {
    if src_md == 0 || dst_md == 0 {
        return 0;
    }
    if src_md == dst_md {
        return src_md;
    }
    let sc = metadata::class_object_of(src_md);
    let dc = metadata::class_object_of(dst_md);
    if sc != 0 && dc != 0 && interop::is_subclass_of(sc, dc) {
        return src_md;
    }
    0
}

pub extern "C" fn swift_dynamicCastMetatypeUnconditional(src_md: u64, dst_md: u64, _file: u64, _line: u32, _col: u32) -> u64 {
    let r = swift_dynamicCastMetatype(src_md, dst_md);
    if r == 0 {
        fatal("Could not cast metatype");
    }
    r
}

pub extern "C" fn swift_dynamicCastObjCClassMetatype(src_cls: u64, dst_cls: u64) -> u64 {
    if src_cls != 0 && dst_cls != 0 && interop::is_subclass_of(src_cls, dst_cls) { src_cls } else { 0 }
}

pub extern "C" fn swift_dynamicCastObjCClassMetatypeUnconditional(src_cls: u64, dst_cls: u64, _file: u64, _line: u32, _col: u32) -> u64 {
    let r = swift_dynamicCastObjCClassMetatype(src_cls, dst_cls);
    if r == 0 {
        fatal("Could not cast ObjC class metatype");
    }
    r
}

pub extern "C" fn swift_dynamicCastObjCProtocolConditional(obj: u64, num_protos: usize, protos: u64) -> u64 {
    if obj == 0 {
        return 0;
    }
    let cls = objc::object_get_class(obj);
    for i in 0..num_protos {
        let p = rd64(protos + 8 * i as u64);
        if p != 0 && !objc::class_conforms_to_protocol(cls, p) {
            return 0;
        }
    }
    obj
}

pub extern "C" fn swift_dynamicCastObjCProtocolUnconditional(obj: u64, num_protos: usize, protos: u64, _file: u64, _line: u32, _col: u32) -> u64 {
    let r = swift_dynamicCastObjCProtocolConditional(obj, num_protos, protos);
    if r == 0 {
        fatal("Could not cast value to Objective-C protocol");
    }
    r
}

pub extern "C" fn swift_dynamicCastTypeToObjCProtocolConditional(ty: u64, num_protos: usize, protos: u64) -> u64 {
    let cls = metadata::class_object_of(ty);
    if cls == 0 {
        return 0;
    }
    for i in 0..num_protos {
        let p = rd64(protos + 8 * i as u64);
        if p != 0 && !objc::class_conforms_to_protocol(cls, p) {
            return 0;
        }
    }
    ty
}

pub extern "C" fn swift_dynamicCastTypeToObjCProtocolUnconditional(ty: u64, num_protos: usize, protos: u64, _file: u64, _line: u32, _col: u32) -> u64 {
    let r = swift_dynamicCastTypeToObjCProtocolConditional(ty, num_protos, protos);
    if r == 0 {
        fatal("Could not cast type to Objective-C protocol");
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn covariant_array_and_dictionary_dynamic_cast() {
        super::super::ensure();
        let any_md = metadata::any_metadata();
        let int_md = stdlib::md_int();
        let str_md = stdlib::md_string();

        // Array<Int> -> Array<Any>
        let arr_int_md = generic::swift_getGenericMetadata(0, &int_md as *const u64 as u64, stdlib::desc_array()).value;
        let arr_any_md = generic::swift_getGenericMetadata(0, &any_md as *const u64 as u64, stdlib::desc_array()).value;
        let (mut src_arr, base) = stdlib::alloc_array_storage(int_md, 2, 2);
        wr64(base, 42);
        wr64(base + 8, 99);

        let mut dst_arr: u64 = 0;
        let ok = swift_dynamicCast(
            &mut dst_arr as *mut u64 as u64,
            &mut src_arr as *mut u64 as u64,
            arr_int_md,
            arr_any_md,
            0,
        );
        assert!(ok);
        assert_eq!(stdlib::array_count_of(dst_arr), 2);
        let dbase = stdlib::array_storage_elems(dst_arr, any_md);
        assert_eq!(rd64(dbase), 42);
        assert_eq!(rd64(dbase + 24), int_md);
        assert_eq!(rd64(dbase + 32), 99);
        assert_eq!(rd64(dbase + 32 + 24), int_md);
        heap::swift_release(dst_arr);
        heap::swift_release(src_arr);

        // Dictionary<String, Int> -> Dictionary<String, Any>
        let str_wt = conformance::swift_conformsToProtocol2(str_md, stdlib::proto_hashable());
        let d_si_args = [str_md, int_md, str_wt];
        let d_sa_args = [str_md, any_md, str_wt];
        let dict_si_md = generic::swift_getGenericMetadata(0, d_si_args.as_ptr() as u64, stdlib::desc_dictionary()).value;
        let dict_sa_md = generic::swift_getGenericMetadata(0, d_sa_args.as_ptr() as u64, stdlib::desc_dictionary()).value;
        let mut src_dict = stdlib::alloc_dict_storage_ex(str_md, int_md, 2, false);
        let (kw0, kw1) = stdlib::rust_to_string("k1");
        let mut kbuf = [kw0, kw1];
        let mut vbuf: u64 = 123;
        assert!(stdlib::dict_insert_take(
            src_dict,
            str_md,
            int_md,
            str_wt,
            kbuf.as_mut_ptr() as u64,
            &mut vbuf as *mut u64 as u64,
            false,
        ));
        let mut dst_dict: u64 = 0;
        let ok = swift_dynamicCast(
            &mut dst_dict as *mut u64 as u64,
            &mut src_dict as *mut u64 as u64,
            dict_si_md,
            dict_sa_md,
            0,
        );
        assert!(ok);
        let entries = stdlib::dict_occupied_entries(dst_dict, str_md, any_md, false);
        assert_eq!(entries.len(), 1);
        assert_eq!(stdlib::string_to_rust(rd64(entries[0].0), rd64(entries[0].0 + 8)), "k1");
        assert_eq!(rd64(entries[0].1), 123);
        assert_eq!(rd64(entries[0].1 + 24), int_md);
        heap::swift_release(dst_dict);
        heap::swift_release(src_dict);
    }
}
