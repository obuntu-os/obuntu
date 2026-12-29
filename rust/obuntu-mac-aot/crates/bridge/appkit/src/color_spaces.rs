//! `NSColorSpace` over `CGColorSpace`. Colours themselves are kept as sRGB.

use obuntu_abi_darwin::sysctl::{cf_release, cf_retain};
use obuntu_abi_foundation::payload::pin_immortal;
use obuntu_abi_foundation::support::*;
use obuntu_bridge_cg::cg_colorspace as cg;
use std::sync::Mutex;

#[derive(Default)]
struct Space(usize);

/// The spaces there is a method for, and what Core Graphics and people call them.
const NAMED: [(&str, &str, &str); 14] = [
    ("sRGBColorSpace", "kCGColorSpaceSRGB", "sRGB IEC61966-2.1"),
    ("extendedSRGBColorSpace", "kCGColorSpaceExtendedSRGB", "Extended sRGB"),
    ("deviceRGBColorSpace", "kCGColorSpaceSRGB", "Device RGB"),
    ("genericRGBColorSpace", "kCGColorSpaceGenericRGB", "Generic RGB Profile"),
    ("displayP3ColorSpace", "kCGColorSpaceDisplayP3", "Display P3"),
    ("adobeRGB1998ColorSpace", "kCGColorSpaceAdobeRGB1998", "Adobe RGB (1998)"),
    ("genericGrayColorSpace", "kCGColorSpaceGenericGray", "Generic Gray Profile"),
    ("deviceGrayColorSpace", "kCGColorSpaceGenericGrayGamma2_2", "Device Gray"),
    ("genericGamma22GrayColorSpace", "kCGColorSpaceGenericGrayGamma2_2", "Generic Gray Gamma 2.2 Profile"),
    ("extendedGenericGamma22GrayColorSpace", "kCGColorSpaceExtendedGray", "Extended Generic Gray"),
    ("deviceCMYKColorSpace", "kCGColorSpaceGenericCMYK", "Device CMYK"),
    ("genericCMYKColorSpace", "kCGColorSpaceGenericCMYK", "Generic CMYK Profile"),
    ("_displayP3", "kCGColorSpaceDisplayP3", "Display P3"),
    ("_linearSRGB", "kCGColorSpaceLinearSRGB", "Linear sRGB"),
];
fn of(o: Id) -> P {
    with::<Space, _>(o, |s| s.0) as P
}
extern "C-unwind" fn shared(c: Id, s: Sel) -> Id {
    static MADE: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());
    if let Some(m) = MADE.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|m| m.0 == s as usize) {
        return m.1 as Id;
    }
    let name = obuntu_abi_objc::selector::sel_getName(s);
    // SAFETY: a selector's name.
    let name = unsafe { std::ffi::CStr::from_ptr(name) }.to_string_lossy();
    let Some(n) = NAMED.iter().find(|n| n.0 == name) else { return NIL };
    let o = pin_immortal(send(send(c, "alloc", &[]), "init", &[]));
    with::<Space, _>(o, |s| s.0 = cg::cg_color_space_create_with_name(text(n.1)) as usize);
    let mut made = MADE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(m) = made.iter().find(|m| m.0 == s as usize) {
        return m.1 as Id;
    }
    made.push((s as usize, o as usize));
    o
}
extern "C-unwind" fn init_cg(o: Id, _: Sel, space: Id) -> Id {
    if space.is_null() {
        obuntu_abi_objc::runtime::objc_release(o);
        return NIL;
    }
    with::<Space, _>(o, |s| s.0 = cf_retain(space) as usize);
    o
}
extern "C-unwind" fn init_icc(o: Id, _: Sel, data: Id) -> Id {
    let space = if data.is_null() { NIL } else { cg::cg_color_space_create_with_icc_data(data) };
    if space.is_null() {
        obuntu_abi_objc::runtime::objc_release(o);
        return NIL;
    }
    with::<Space, _>(o, |s| s.0 = space as usize);
    o
}
extern "C-unwind" fn space(o: Id, _: Sel) -> P {
    of(o)
}
extern "C-unwind" fn profile(o: Id, _: Sel) -> Id {
    let d = cg::cg_color_space_copy_icc_data(of(o));
    if d.is_null() {
        return NIL;
    }
    let (at, n) = (obuntu_abi_darwin::sysctl::cf_data_get_byte_ptr(d), obuntu_abi_darwin::sysctl::cf_data_get_length(d));
    let data = send(class("NSData"), "dataWithBytes:length:", &[at as usize, n as usize]);
    cf_release(d);
    data
}
extern "C-unwind" fn components(o: Id, _: Sel) -> isize {
    cg::cg_color_space_get_number_of_components(of(o)) as isize
}
/// `NSColorSpaceModel` counts from where `CGColorSpaceModel` does.
extern "C-unwind" fn model(o: Id, _: Sel) -> isize {
    cg::cg_color_space_get_model(of(o)) as isize
}
extern "C-unwind" fn local_name(o: Id, _: Sel) -> Id {
    let n = cg::cg_color_space_copy_name(of(o));
    let s = string(n).unwrap_or_default();
    if !n.is_null() {
        cf_release(n);
    }
    text(NAMED.iter().find(|x| x.1 == s).map_or(s.as_str(), |x| x.2))
}
extern "C-unwind" fn equal(o: Id, _: Sel, other: Id) -> bool {
    o == other || is_a(other, "NSColorSpace") && string(local_name(o, std::ptr::null())) == string(local_name(other, std::ptr::null())) && model(o, std::ptr::null()) == model(other, std::ptr::null())
}
extern "C-unwind" fn hash(o: Id, _: Sel) -> usize {
    (model(o, std::ptr::null()) * 31 + components(o, std::ptr::null())) as usize
}

pub(crate) fn register() {
    let c = define::<Space>("NSColorSpace", "NSObject");
    NAMED.iter().filter(|n| !n.0.starts_with('_')).for_each(|n| class_methods(c, &[(n.0, shared as P)]));
    methods(
        c,
        &[
            ("init", init::<Space> as P),
            ("initWithCGColorSpace:", init_cg as P),
            ("initWithICCProfileData:", init_icc as P),
            ("CGColorSpace", space as P),
            ("ICCProfileData", profile as P),
            ("numberOfColorComponents", components as P),
            ("colorSpaceModel", model as P),
            ("localizedName", local_name as P),
            ("isEqual:", equal as P),
            ("hash", hash as P),
        ],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spaces_say_what_they_are() {
        crate::init_appkit_classes();
        pooled(|| {
            let g = |m: &str| send(class("NSColorSpace"), m, &[]);
            assert_eq!(g("sRGBColorSpace"), g("sRGBColorSpace"));
            assert_eq!((send(g("genericGrayColorSpace"), "colorSpaceModel", &[]) as usize, send(g("deviceCMYKColorSpace"), "numberOfColorComponents", &[]) as usize), (0, 4));
            assert_eq!(string(send(g("displayP3ColorSpace"), "localizedName", &[])).as_deref(), Some("Display P3"));
            let icc = send(g("sRGBColorSpace"), "ICCProfileData", &[]);
            assert!(send(icc, "length", &[]) as usize > 128);
            let back = objc_autorelease(send(send(class("NSColorSpace"), "alloc", &[]), "initWithICCProfileData:", &[icc as usize]));
            assert_eq!(send(back, "numberOfColorComponents", &[]) as usize, 3);
        });
    }
}
