//! <mach-o/arch.h>: NXArchInfo tables (NXGetLocalArchInfo, NXGetArchInfoFromName,
//! NXGetArchInfoFromCpuType, NXGetAllArchInfos, NXFindBestFatArch).

use std::ffi::{c_char, CStr};

#[repr(C)]
pub struct NXArchInfo {
    name: *const c_char,
    cputype: i32,
    cpusubtype: i32,
    byteorder: i32, // NX_LittleEndian = 1
    description: *const c_char,
}
unsafe impl Sync for NXArchInfo {}

const CPU_X86_64: i32 = 0x0100_0007;
const CPU_I386: i32 = 7;
const CPU_ARM64: i32 = 0x0100_000c;
const CPU_ARM: i32 = 12;

static ARCHS: [NXArchInfo; 7] = [
    NXArchInfo { name: c"x86_64".as_ptr(), cputype: CPU_X86_64, cpusubtype: 3, byteorder: 1, description: c"Intel x86-64".as_ptr() },
    NXArchInfo { name: c"x86_64h".as_ptr(), cputype: CPU_X86_64, cpusubtype: 8, byteorder: 1, description: c"Intel x86-64h Haswell".as_ptr() },
    NXArchInfo { name: c"i386".as_ptr(), cputype: CPU_I386, cpusubtype: 3, byteorder: 1, description: c"Intel 80x86".as_ptr() },
    NXArchInfo { name: c"arm64".as_ptr(), cputype: CPU_ARM64, cpusubtype: 0, byteorder: 1, description: c"ARM64".as_ptr() },
    NXArchInfo { name: c"arm64e".as_ptr(), cputype: CPU_ARM64, cpusubtype: 2, byteorder: 1, description: c"arm64e".as_ptr() },
    NXArchInfo { name: c"armv7".as_ptr(), cputype: CPU_ARM, cpusubtype: 9, byteorder: 1, description: c"arm v7".as_ptr() },
    NXArchInfo { name: std::ptr::null(), cputype: 0, cpusubtype: 0, byteorder: 0, description: std::ptr::null() },
];

/// The architecture Obuntu runs Mac code on (the host CPU).
pub extern "C" fn nx_get_local_arch_info() -> *const NXArchInfo {
    if cfg!(target_arch = "aarch64") { &ARCHS[3] } else { &ARCHS[0] }
}
pub extern "C" fn nx_get_all_arch_infos() -> *const NXArchInfo {
    ARCHS.as_ptr()
}
pub extern "C" fn nx_get_arch_info_from_name(name: *const c_char) -> *const NXArchInfo {
    if name.is_null() {
        return std::ptr::null();
    }
    let n = unsafe { CStr::from_ptr(name) };
    ARCHS.iter().take(6).find(|a| unsafe { CStr::from_ptr(a.name) } == n).map(|a| a as *const _).unwrap_or(std::ptr::null())
}
pub extern "C" fn nx_get_arch_info_from_cpu_type(cpu: i32, sub: i32) -> *const NXArchInfo {
    let any = sub == -1; // CPU_SUBTYPE_MULTIPLE
    ARCHS.iter().take(6)
        .find(|a| a.cputype == cpu && (any || a.cpusubtype == (sub & 0x00ff_ffff)))
        .or_else(|| ARCHS.iter().take(6).find(|a| a.cputype == cpu))
        .map(|a| a as *const _).unwrap_or(std::ptr::null())
}
/// struct fat_arch { cputype, cpusubtype, offset, size, align } (all u32)
pub extern "C" fn nx_find_best_fat_arch(cpu: i32, _sub: i32, archs: *const [i32; 5], n: u32) -> *const [i32; 5] {
    for i in 0..n as usize {
        let a = unsafe { archs.add(i) };
        if unsafe { (*a)[0] } == cpu {
            return a;
        }
    }
    std::ptr::null()
}

pub fn resolve(name: &str) -> Option<u64> {
    let f: *const () = match name {
        "_NXGetLocalArchInfo" => nx_get_local_arch_info as *const (),
        "_NXGetAllArchInfos" => nx_get_all_arch_infos as *const (),
        "_NXGetArchInfoFromName" => nx_get_arch_info_from_name as *const (),
        "_NXGetArchInfoFromCpuType" => nx_get_arch_info_from_cpu_type as *const (),
        "_NXFindBestFatArch" => nx_find_best_fat_arch as *const (),
        _ => return None,
    };
    Some(f as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_arch_is_x86_64() {
        let a = nx_get_local_arch_info();
        assert_eq!(unsafe { CStr::from_ptr((*a).name) }.to_str().unwrap(), "x86_64");
        assert_eq!(nx_get_arch_info_from_name(c"arm64".as_ptr()), &ARCHS[3] as *const _);
        assert_eq!(nx_get_arch_info_from_cpu_type(CPU_X86_64, -1), &ARCHS[0] as *const _);
    }
}
