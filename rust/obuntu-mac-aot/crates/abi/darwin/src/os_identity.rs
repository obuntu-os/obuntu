//! The macOS release this runtime presents to apps, defined once.
//!
//! Apps gate features on the OS version (`@available`, `NSProcessInfo.operatingSystemVersion`,
//! `uname`, `kern.osrelease`, `SystemVersion.plist`), so every layer must report the same one.

/// Marketing version (`ProductVersion`).
pub const MACOS_VERSION: (u32, u32, u32) = (15, 3, 0);
/// `ProductVersion` string.
pub const MACOS_VERSION_STRING: &str = "15.3";
/// `ProductBuildVersion` / `kern.osversion`.
pub const MACOS_BUILD: &str = "24D70";
/// XNU release (`uname -r`, `kern.osrelease`).
pub const DARWIN_RELEASE: &str = "24.3.0";
/// `kern.version` / `uname -v`.
pub const DARWIN_KERNEL_VERSION: &str =
    "Darwin Kernel Version 24.3.0: Mon Jan 13 2025; root:xnu-11215.81.4~3/RELEASE_X86_64";

/// Mac model identifier (`hw.model`) presented to Intel and Apple Silicon programs.
pub const MAC_MODEL_X86_64: &str = "MacBookPro16,1";
pub const MAC_MODEL_ARM64: &str = "MacBookPro18,1";
/// Board / target identifiers (`hw.target`) matching those models.
pub const MAC_BOARD_X86_64: &str = "Mac-E1008331FDC96864";
pub const MAC_BOARD_ARM64: &str = "J316sAP";

/// True when the presented macOS version is at least `major.minor.patch`.
pub fn is_at_least(major: u32, minor: u32, patch: u32) -> bool {
    MACOS_VERSION >= (major, minor, patch)
}

static GUEST_ARM64: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Records the architecture of the guest program (set once by the loader before `main`).
pub fn set_guest_arm64(is_arm64: bool) {
    GUEST_ARM64.store(is_arm64, std::sync::atomic::Ordering::Release);
}

/// True when the running Mach-O program is Apple Silicon (arm64) code.
pub fn guest_is_arm64() -> bool {
    GUEST_ARM64.load(std::sync::atomic::Ordering::Acquire)
}

#[cfg(test)]
mod tests {
    #[test]
    fn version_comparison_is_lexicographic() {
        assert!(super::is_at_least(15, 3, 0));
        assert!(super::is_at_least(14, 9, 9));
        assert!(!super::is_at_least(15, 3, 1));
        assert!(!super::is_at_least(16, 0, 0));
        assert!(super::DARWIN_KERNEL_VERSION.contains(super::DARWIN_RELEASE));
    }
}
