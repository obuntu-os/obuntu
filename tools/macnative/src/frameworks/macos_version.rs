//! The single macOS version Obuntu reports to Mac apps (uname, sysctl, NSProcessInfo,
//! dyld availability checks). Keep these in step: Darwin 24.x is macOS 15
//! (15.5 = build 24F74, xnu Darwin 24.5.0).
pub const PRODUCT: &str = "15.5";
pub const MAJOR: i64 = 15;
pub const MINOR: i64 = 5;
pub const PATCH: i64 = 0;
pub const BUILD: &str = "24F74";
pub const DARWIN_RELEASE: &str = "24.5.0";
pub const DARWIN_VERSION: &str = "Darwin Kernel Version 24.5.0: Obuntu";

#[cfg(test)]
mod tests {
    use super::*;

    /// uname, sysctl and NSProcessInfo must all describe the same release.
    #[test]
    fn versions_agree() {
        // PRODUCT == MAJOR.MINOR[.PATCH]
        let want = if PATCH == 0 { format!("{MAJOR}.{MINOR}") } else { format!("{MAJOR}.{MINOR}.{PATCH}") };
        assert_eq!(PRODUCT, want);
        // Darwin major = macOS major + 9 (Darwin 24 = macOS 15), Darwin minor = macOS minor.
        let mut d = DARWIN_RELEASE.split('.').map(|x| x.parse::<i64>().unwrap());
        assert_eq!(d.next().unwrap(), MAJOR + 9);
        assert_eq!(d.next().unwrap(), MINOR);
        assert!(DARWIN_VERSION.contains(DARWIN_RELEASE));
        // Build: <darwin major><letter = 'A' + minor><number>
        assert!(BUILD.starts_with(&(MAJOR + 9).to_string()));
        assert_eq!(BUILD.as_bytes()[2], b'A' + MINOR as u8);
        // sysctl answers
        let sysctlbyname: extern "C" fn(*const u8, *mut u8, *mut usize, *mut u8, usize) -> i32 =
            unsafe { std::mem::transmute(crate::frameworks::sysctl::resolve("_sysctlbyname").unwrap()) };
        let s = |name: &str| {
            let n = format!("{name}\0");
            let mut buf = [0u8; 256];
            let mut len = buf.len();
            assert_eq!(sysctlbyname(n.as_ptr(), buf.as_mut_ptr(), &mut len, std::ptr::null_mut(), 0), 0);
            String::from_utf8_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap()]).into_owned()
        };
        assert_eq!(s("kern.osrelease"), DARWIN_RELEASE);
        assert_eq!(s("kern.osproductversion"), PRODUCT);
        assert_eq!(s("kern.osversion"), BUILD);
        assert_eq!(s("kern.version"), DARWIN_VERSION);
        // uname: struct utsname is five 256-byte fields on macOS
        let uname: extern "C" fn(*mut u8) -> i32 =
            unsafe { std::mem::transmute(crate::frameworks::libc_shim::resolve("_uname").unwrap()) };
        let mut u = vec![0u8; 5 * 256];
        assert_eq!(uname(u.as_mut_ptr()), 0);
        let field = |i: usize| {
            let f = &u[i * 256..(i + 1) * 256];
            String::from_utf8_lossy(&f[..f.iter().position(|&c| c == 0).unwrap()]).into_owned()
        };
        assert_eq!(field(0), "Darwin");
        assert_eq!(field(2), DARWIN_RELEASE);
        assert_eq!(field(3), DARWIN_VERSION);
        // NSProcessInfo.operatingSystemVersion and dyld's packed version
        let mut v = [0i64; 3];
        unsafe { crate::frameworks::foundation::files::proc_os_version(v.as_mut_ptr(), 0, 0) };
        assert_eq!(v, [MAJOR, MINOR, PATCH]);
        assert_eq!(crate::loader::running_os_packed(), ((MAJOR as u32) << 16) | ((MINOR as u32) << 8) | PATCH as u32);
    }
}
