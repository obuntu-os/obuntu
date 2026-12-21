//! Thin W^X native AOT ELF64 loader & execution host.
//!
//! Maps `.text` strictly `PROT_READ | PROT_EXEC` (never RWX!), binds `.got.oma` slots directly
//! to Obuntu's modular Linux-native ABI libraries, applies pre-flattened rebases, and executes
//! both AOT-translated ARM64 and pre-bound x86_64 binaries natively.

pub mod abi_host;
mod arm64_variadic;
pub mod diag;
pub mod linker;
pub mod unwind_mac;

pub use linker::{load_macho_program, LinkedProgram};

use obuntu_abi_darwin::xnu_syscall;
use obuntu_aot_arm64::context::{Arm64Context, OFF_GUEST_BASE, OFF_X};
use obuntu_aot_arm64::x64_asm::{Reg, X64Emitter};
use obuntu_aot_arm64::{OmaMetaHeader, ParsedAotElf, AOT_EXIT_SENTINEL};
use obuntu_macho::Arch;
use obuntu_telemetry::TelemetrySink;
use std::ffi::c_void;
use std::fs::File;
use std::os::unix::io::AsRawFd;
use std::path::Path;

extern "C" {
    fn mmap(addr: *mut u8, len: usize, prot: i32, flags: i32, fd: i32, off: i64) -> *mut u8;
    fn mprotect(addr: *mut u8, len: usize, prot: i32) -> i32;
    fn munmap(addr: *mut u8, len: usize) -> i32;
}

const PROT_READ: i32 = 1;
const PROT_WRITE: i32 = 2;
const PROT_EXEC: i32 = 4;
const MAP_PRIVATE: i32 = 0x02;
const MAP_PRIVATE_ANON: i32 = 0x22;

#[derive(Debug, Clone)]
pub struct LoadReport {
    pub arch: Arch,
    pub text_bytes: usize,
    pub rodata_bytes: usize,
    pub data_bytes: usize,
    pub got_slots_total: usize,
    pub imports_resolved: usize,
    pub imports_unresolved: usize,
    pub rebases_applied: usize,
    pub load_us: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct PcMapEntry {
    guest_va: u64,
    native_off: u32,
    _pad: u32,
}

/// Strictly W^X-mapped native AOT ELF64 image ready for direct execution.
pub struct LoadedAotImage {
    pub meta: OmaMetaHeader,
    pub report: LoadReport,
    text_ptr: *mut u8,
    text_len: usize,
    rodata_ptr: *mut u8,
    rodata_len: usize,
    data_ptr: *mut u8,
    data_len: usize,
    got: Vec<usize>,
    pcmap: Vec<PcMapEntry>,
}

unsafe impl Send for LoadedAotImage {}

impl Drop for LoadedAotImage {
    fn drop(&mut self) {
        unsafe {
            if !self.text_ptr.is_null() && self.text_len > 0 {
                munmap(self.text_ptr, self.text_len);
            }
            if !self.rodata_ptr.is_null() && self.rodata_len > 0 {
                munmap(self.rodata_ptr, self.rodata_len);
            }
            if !self.data_ptr.is_null() && self.data_len > 0 {
                munmap(self.data_ptr, self.data_len);
            }
        }
    }
}

fn page_align(n: usize) -> usize {
    (n.max(1) + 4095) & !4095
}

unsafe fn alloc_pages(len: usize) -> Result<*mut u8, String> {
    let p = unsafe { mmap(std::ptr::null_mut(), len, PROT_READ | PROT_WRITE, MAP_PRIVATE_ANON, -1, 0) };
    if p.is_null() || p as isize == -1 {
        return Err(format!("mmap({len}) failed"));
    }
    Ok(p)
}

impl LoadedAotImage {
    /// Zero-copy file-backed `mmap(MAP_PRIVATE)` loader directly onto the page-aligned `PT_LOAD`
    /// segments of a cached `.aot.elf` on disk — zero heap copies of `.text`/`.rodata`/`.data`,
    /// strict W^X (`PROT_READ|PROT_EXEC` on `.text`), and demand-paged COW `.data`.
    pub fn load_from_file(path: &Path, telemetry: &TelemetrySink) -> Result<Self, String> {
        let t_load = telemetry.start_phase("runtime", "mmap_aot_elf_file");
        let file = File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
        let file_len = file.metadata().map_err(|e| e.to_string())?.len() as usize;
        if file_len < 64 {
            return Err("ELF file too small".into());
        }
        let fd = file.as_raw_fd();

        // Map entire file read-only to parse section/program headers with zero copies.
        let file_map = unsafe { mmap(std::ptr::null_mut(), file_len, PROT_READ, MAP_PRIVATE, fd, 0) };
        if file_map.is_null() || file_map as isize == -1 {
            return Err("mmap(ro) of .aot.elf failed".into());
        }
        let elf_slice = unsafe { std::slice::from_raw_parts(file_map, file_len) };

        let result = (|| -> Result<Self, String> {
            let parsed = ParsedAotElf::parse(elf_slice)?;

            // Read the 3 page-aligned PT_LOAD program headers directly from Elf64_Phdr at offset 64.
            let ph_at = |idx: usize| -> (u64, u64) {
                let b = 64 + idx * 56;
                let off = u64::from_le_bytes(elf_slice[b + 8..b + 16].try_into().unwrap());
                let fsz = u64::from_le_bytes(elf_slice[b + 32..b + 40].try_into().unwrap());
                (off, fsz)
            };
            let (text_off, text_fsz) = ph_at(0);
            let (ro_off, ro_fsz) = ph_at(1);
            let (rw_off, rw_fsz) = ph_at(2);

            // 1. Zero-copy file-backed RX map for .text (W^X!)
            let text_len = page_align(text_fsz as usize);
            let text_ptr = unsafe {
                mmap(std::ptr::null_mut(), text_len, PROT_READ | PROT_EXEC, MAP_PRIVATE, fd, text_off as i64)
            };
            if text_ptr.is_null() || text_ptr as isize == -1 {
                return Err("file-backed mmap(RX) of .text failed".into());
            }

            // 2. Zero-copy file-backed R map for .rodata + .oma.*
            let rodata_len = if ro_fsz > 0 { page_align(ro_fsz as usize) } else { 0 };
            let rodata_ptr = if rodata_len > 0 {
                let p = unsafe { mmap(std::ptr::null_mut(), rodata_len, PROT_READ, MAP_PRIVATE, fd, ro_off as i64) };
                if p.is_null() || p as isize == -1 {
                    unsafe { munmap(text_ptr, text_len); }
                    return Err("file-backed mmap(R) of .rodata failed".into());
                }
                p
            } else {
                std::ptr::null_mut()
            };

            // 3. Zero-copy COW file-backed RW map for .data + .got.oma
            let data_len = if rw_fsz > 0 { page_align(rw_fsz as usize) } else { 0 };
            let data_ptr = if data_len > 0 {
                let p = unsafe {
                    mmap(std::ptr::null_mut(), data_len, PROT_READ | PROT_WRITE, MAP_PRIVATE, fd, rw_off as i64)
                };
                if p.is_null() || p as isize == -1 {
                    unsafe {
                        munmap(text_ptr, text_len);
                        if !rodata_ptr.is_null() { munmap(rodata_ptr, rodata_len); }
                    }
                    return Err("file-backed mmap(RW) of .data failed".into());
                }
                p
            } else {
                std::ptr::null_mut()
            };

            // 4. Bind .got.oma directly to modular Linux-native ABI symbols
            let mut got = vec![0usize; (parsed.meta.got_slot_count as usize).max(1)];
            let mut imports_resolved = 0usize;
            let mut imports_unresolved = 0usize;
            {
                let _t = telemetry.start_phase("runtime", "direct_got_bind");
                for imp in &parsed.imports {
                    if let Some(addr) = abi_host::resolve_symbol(&imp.symbol) {
                        let target = (addr as isize).wrapping_add(imp.addend as isize) as usize;
                        if let Some(slot) = got.get_mut(imp.got_slot as usize) {
                            *slot = target;
                        }
                        if !data_ptr.is_null() && imp.bind_va >= parsed.meta.data_guest_va {
                            let off = (imp.bind_va - parsed.meta.data_guest_va) as usize;
                            if off + 8 <= parsed.data.len() {
                                unsafe { *(data_ptr.add(off) as *mut usize) = target; }
                            }
                        }
                        telemetry.record_abi_hit(&imp.symbol);
                        imports_resolved += 1;
                    } else {
                        telemetry.record_abi_miss(&imp.symbol);
                        imports_unresolved += 1;
                    }
                }
            }

            // 5. Apply pre-flattened internal rebases (only touches pages containing pointers)
            let mut rebases_applied = 0usize;
            let guest_base_live = if !rodata_ptr.is_null() { rodata_ptr as u64 } else { text_ptr as u64 };
            let slide = guest_base_live.wrapping_sub(parsed.meta.preferred_base);
            if !data_ptr.is_null() && !parsed.rebases.is_empty() {
                let _t = telemetry.start_phase("runtime", "apply_rebases");
                for &(va, target_va) in &parsed.rebases {
                    if va >= parsed.meta.data_guest_va {
                        let off = (va - parsed.meta.data_guest_va) as usize;
                        if off + 8 <= parsed.data.len() {
                            unsafe { *(data_ptr.add(off) as *mut u64) = target_va.wrapping_add(slide); }
                            rebases_applied += 1;
                        }
                    }
                }
            }

            // 6. Copy compact sorted .oma.pcmap table
            let pcmap_len = parsed.pcmap_raw.len() / 16;
            let mut pcmap = Vec::with_capacity(pcmap_len);
            for i in 0..pcmap_len {
                let o = i * 16;
                let guest_va = u64::from_le_bytes(parsed.pcmap_raw[o..o + 8].try_into().unwrap());
                let native_off = u32::from_le_bytes(parsed.pcmap_raw[o + 8..o + 12].try_into().unwrap());
                pcmap.push(PcMapEntry { guest_va, native_off, _pad: 0 });
            }

            let report = LoadReport {
                arch: parsed.meta.arch(),
                text_bytes: parsed.text.len(),
                rodata_bytes: parsed.rodata.len(),
                data_bytes: parsed.data.len(),
                got_slots_total: got.len(),
                imports_resolved,
                imports_unresolved,
                rebases_applied,
                load_us: t_load.elapsed_ns() as f64 / 1_000.0,
            };

            Ok(Self {
                meta: parsed.meta,
                report,
                text_ptr,
                text_len,
                rodata_ptr,
                rodata_len,
                data_ptr,
                data_len,
                got,
                pcmap,
            })
        })();

        unsafe { munmap(file_map, file_len); }
        result
    }

    /// Load a cached `.aot.elf` image into strict W^X memory and bind all pre-indexed GOT slots.
    pub fn load_from_bytes(elf_bytes: &[u8], telemetry: &TelemetrySink) -> Result<Self, String> {
        let t_load = telemetry.start_phase("runtime", "load_aot_elf");
        let parsed = ParsedAotElf::parse(elf_bytes)?;

        // 1. Map .text -> copy -> lock down strictly PROT_READ | PROT_EXEC (W^X!)
        let text_len = page_align(parsed.text.len());
        let text_ptr = unsafe { alloc_pages(text_len)? };
        if !parsed.text.is_empty() {
            unsafe { std::ptr::copy_nonoverlapping(parsed.text.as_ptr(), text_ptr, parsed.text.len()); }
        }
        if unsafe { mprotect(text_ptr, text_len, PROT_READ | PROT_EXEC) } != 0 {
            unsafe { munmap(text_ptr, text_len); }
            return Err("mprotect(PROT_READ|PROT_EXEC) failed on .text".into());
        }

        // 2. Map .rodata -> copy -> lock down strictly PROT_READ
        let rodata_len = if parsed.rodata.is_empty() { 0 } else { page_align(parsed.rodata.len()) };
        let rodata_ptr = if rodata_len > 0 {
            let p = unsafe { alloc_pages(rodata_len)? };
            unsafe {
                std::ptr::copy_nonoverlapping(parsed.rodata.as_ptr(), p, parsed.rodata.len());
                mprotect(p, rodata_len, PROT_READ);
            }
            p
        } else {
            std::ptr::null_mut()
        };

        // 3. Map .data -> RW
        let data_len = if parsed.data.is_empty() { 0 } else { page_align(parsed.data.len()) };
        let data_ptr = if data_len > 0 {
            let p = unsafe { alloc_pages(data_len)? };
            unsafe { std::ptr::copy_nonoverlapping(parsed.data.as_ptr(), p, parsed.data.len()); }
            p
        } else {
            std::ptr::null_mut()
        };

        // 4. Bind .got.oma directly to Obuntu's modular Linux-native ABI symbols
        let mut got = vec![0usize; (parsed.meta.got_slot_count as *const () as usize).max(1)];
        let mut imports_resolved = 0usize;
        let mut imports_unresolved = 0usize;
        {
            let _t = telemetry.start_phase("runtime", "direct_got_bind");
            for imp in &parsed.imports {
                if let Some(addr) = abi_host::resolve_symbol(&imp.symbol) {
                    let target = (addr as isize).wrapping_add(imp.addend as isize) as usize;
                    if let Some(slot) = got.get_mut(imp.got_slot as usize) {
                        *slot = target;
                    }
                    // Also patch into mapped .data if bind_va falls inside writable segment
                    if !data_ptr.is_null() && imp.bind_va >= parsed.meta.data_guest_va {
                        let off = (imp.bind_va - parsed.meta.data_guest_va) as usize;
                        if off + 8 <= parsed.data.len() {
                            unsafe { *(data_ptr.add(off) as *mut usize) = target; }
                        }
                    }
                    telemetry.record_abi_hit(&imp.symbol);
                    imports_resolved += 1;
                } else {
                    telemetry.record_abi_miss(&imp.symbol);
                    imports_unresolved += 1;
                }
            }
        }

        // 5. Apply pre-flattened internal rebases
        let mut rebases_applied = 0usize;
        let guest_base_live = if !rodata_ptr.is_null() {
            rodata_ptr as u64
        } else {
            text_ptr as u64
        };
        let slide = guest_base_live.wrapping_sub(parsed.meta.preferred_base);
        if !data_ptr.is_null() && !parsed.rebases.is_empty() {
            let _t = telemetry.start_phase("runtime", "apply_rebases");
            for &(va, target_va) in &parsed.rebases {
                if va >= parsed.meta.data_guest_va {
                    let off = (va - parsed.meta.data_guest_va) as usize;
                    if off + 8 <= parsed.data.len() {
                        unsafe {
                            *(data_ptr.add(off) as *mut u64) = target_va.wrapping_add(slide);
                        }
                        rebases_applied += 1;
                    }
                }
            }
        }

        // 6. Copy sorted .oma.pcmap table for O(log N) indirect branch lookup
        let pcmap_len = parsed.pcmap_raw.len() / 16;
        let mut pcmap = Vec::with_capacity(pcmap_len);
        for i in 0..pcmap_len {
            let o = i * 16;
            let guest_va = u64::from_le_bytes(parsed.pcmap_raw[o..o + 8].try_into().unwrap());
            let native_off = u32::from_le_bytes(parsed.pcmap_raw[o + 8..o + 12].try_into().unwrap());
            pcmap.push(PcMapEntry { guest_va, native_off, _pad: 0 });
        }

        let report = LoadReport {
            arch: parsed.meta.arch(),
            text_bytes: parsed.text.len(),
            rodata_bytes: parsed.rodata.len(),
            data_bytes: parsed.data.len(),
            got_slots_total: got.len(),
            imports_resolved,
            imports_unresolved,
            rebases_applied,
            load_us: t_load.elapsed_ns() as f64 / 1_000.0,
        };

        Ok(Self {
            meta: parsed.meta,
            report,
            text_ptr,
            text_len,
            rodata_ptr,
            rodata_len,
            data_ptr,
            data_len,
            got,
            pcmap,
        })
    }

    /// Execute the entry point of a loaded ARM64 AOT image natively on x86_64.
    pub fn execute_arm64(&self, args: &[u64]) -> Result<u64, String> {
        if self.meta.arch() != Arch::Arm64 {
            return Err("execute_arm64 called on non-arm64 AOT ELF".into());
        }
        let mut guest_stack = vec![0u8; 256 * 1024];
        let sp = (guest_stack.as_mut_ptr() as u64 + guest_stack.len() as u64 - 64) & !15;

        let mut ctx = Arm64Context::default();
        ctx.x[31] = sp;
        for (i, &arg) in args.iter().take(8).enumerate() {
            ctx.x[i] = arg;
        }
        ctx.guest_base = if !self.rodata_ptr.is_null() {
            self.rodata_ptr as u64
        } else {
            self.meta.preferred_base
        };
        ctx.native_text = self.text_ptr as u64;
        ctx.pcmap_ptr = self.pcmap.as_ptr() as u64;
        ctx.pcmap_len = self.pcmap.len() as u64;
        ctx.got_ptr = self.got.as_ptr() as u64;
        ctx.svc_dispatch = xnu_syscall::dispatch_arm64_svc as *const () as usize as u64;
        ctx.abi_call = arm64_abi_call_bridge as *const () as usize as u64;
        ctx.ibr_dispatch = arm64_ibr_dispatch as *const () as usize as u64;
        ctx.simd_exec = obuntu_aot_arm64::simd_exec::obuntu_a64_simd_exec as *const () as usize as u64;

        let entry_ptr = unsafe { self.text_ptr.add(self.meta.entry_native_off as usize) };
        unsafe { invoke_aot_trampoline(&mut ctx, entry_ptr)?; }
        Ok(ctx.x[0])
    }

    /// Execute the entry point of a pre-bound native x86_64 image (`extern "C" fn(u64, u64) -> u64`).
    pub fn execute_x64(&self, arg0: u64, arg1: u64) -> Result<u64, String> {
        if self.meta.arch() != Arch::X86_64 {
            return Err("execute_x64 called on non-x86_64 ELF".into());
        }
        if (self.meta.flags & 1) != 0 {
            xnu_syscall::install_x64_xnu_seccomp_filter();
        }
        let entry_ptr = unsafe { self.text_ptr.add(self.meta.entry_native_off as usize) };
        let func: extern "C" fn(u64, u64) -> u64 = unsafe { std::mem::transmute(entry_ptr) };
        Ok(func(arg0, arg1))
    }
}

/// Fast ARM64 <-> System V x86_64 ABI bridge for direct external Darwin/ObjC/Swift calls.
extern "C" fn arm64_abi_call_bridge(ctx: *mut Arm64Context, import_idx: u32) {
    if ctx.is_null() {
        return;
    }
    let c = unsafe { &mut *ctx };
    let got_ptr = c.got_ptr as *const usize;
    if got_ptr.is_null() {
        c.x[0] = 0;
        return;
    }
    let fn_addr = unsafe { *got_ptr.add(import_idx as usize) };
    if fn_addr == 0 {
        c.x[0] = 0;
        return;
    }
    let func: extern "C" fn(u64, u64, u64, u64, u64, u64) -> u64 = unsafe { std::mem::transmute(fn_addr) };
    c.x[0] = func(c.x[0], c.x[1], c.x[2], c.x[3], c.x[4], c.x[5]);
}

/// O(log N) binary search over `.oma.pcmap` resolving a guest ARM64 VA to native x86_64 code address.
extern "C" fn arm64_ibr_dispatch(ctx: *mut Arm64Context, target_va: u64) -> *const c_void {
    if ctx.is_null() || target_va == 0 || target_va == AOT_EXIT_SENTINEL {
        return std::ptr::null();
    }
    let c = unsafe { &*ctx };
    let len = c.pcmap_len as usize;
    let ptr = c.pcmap_ptr as *const PcMapEntry;
    if ptr.is_null() || len == 0 {
        return std::ptr::null();
    }
    let table = unsafe { std::slice::from_raw_parts(ptr, len) };
    if let Ok(idx) = table.binary_search_by_key(&target_va, |e| e.guest_va) {
        let native_off = table[idx].native_off as usize;
        return unsafe { (c.native_text as *const u8).add(native_off) as *const c_void };
    }
    std::ptr::null()
}

/// Strict W^X entry trampoline calling into AOT-translated native x86_64 `.text`.
unsafe fn invoke_aot_trampoline(ctx: &mut Arm64Context, entry: *const u8) -> Result<(), String> {
    let mut asm = X64Emitter::with_capacity(64);
    asm.push(Reg::Rbx);
    asm.push(Reg::Rbp);
    asm.push(Reg::R12);
    asm.push(Reg::R13);
    asm.push(Reg::R14);
    asm.push(Reg::R15);
    asm.mov_rr(Reg::R15, Reg::Rdi);
    asm.mov_rm(Reg::R14, Reg::R15, OFF_GUEST_BASE);
    asm.mov_ri64(Reg::Rax, AOT_EXIT_SENTINEL);
    asm.mov_mr(Reg::R15, OFF_X + 30 * 8, Reg::Rax);
    asm.push(Reg::Rax);
    asm.call_r(Reg::Rsi);
    asm.add_ri(Reg::Rsp, 8, true);
    asm.pop(Reg::R15);
    asm.pop(Reg::R14);
    asm.pop(Reg::R13);
    asm.pop(Reg::R12);
    asm.pop(Reg::Rbp);
    asm.pop(Reg::Rbx);
    asm.ret();

    let tptr = unsafe { alloc_pages(4096)? };
    unsafe {
        std::ptr::copy_nonoverlapping(asm.bytes().as_ptr(), tptr, asm.bytes().len());
        if mprotect(tptr, 4096, PROT_READ | PROT_EXEC) != 0 {
            munmap(tptr, 4096);
            return Err("mprotect(RX) failed on entry trampoline".into());
        }
        let trampoline: extern "C" fn(*mut Arm64Context, *const u8) = std::mem::transmute(tptr);
        trampoline(ctx as *mut Arm64Context, entry);
        munmap(tptr, 4096);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use obuntu_aot_arm64::elf_emit::{emit_elf64, ElfBuildInput, OmaImportRecord, OmaMetaHeader, OMA_ELF_MAGIC, OMA_ELF_VERSION};
    use obuntu_aot_arm64::translate_arm64_text;
    use obuntu_macho::ObjcMetadataSections;
    use std::collections::HashMap;

    #[test]
    fn end_to_end_arm64_elf_calls_darwin_abi_malloc_and_svc_getpid() {
        // Real ARM64 program that:
        // 1. Calls external Darwin `_malloc(64)` via BL to stub VA 0x1000_1000 (GOT slot 0)
        // 2. Stores 0x12345678 into the allocated buffer, reads it back, calls `_free(ptr)` (slot 1)
        // 3. Invokes Darwin ARM64 `SVC #0x80` with x16 = 20 (SYS_getpid)
        // 4. Returns x0 = pid + 1000!
        let text_va = 0x1000_0000u64;
        let stub_malloc = text_va + 0x100;
        let stub_free = text_va + 0x104;
        let mut stubs = HashMap::new();
        stubs.insert(stub_malloc, 0u32);
        stubs.insert(stub_free, 1u32);

        let insns: [u32; 14] = [
            0xa9bf_7bfd, // 0x00: stp x29, x30, [sp, #-16]!
            0xd280_0800, // 0x04: movz x0, #64
            0x9400_003e, // 0x08: bl +0xf8 -> 0x100 (stub_malloc)
            0xaa00_03f3, // 0x0c: mov x19, x0 (save ptr)
            0xd280_2461, // 0x10: movz x1, #0x123
            0xf900_0261, // 0x14: str x1, [x19]
            0xf940_0274, // 0x18: ldr x20, [x19]
            0xaa13_03e0, // 0x1c: mov x0, x19
            0x9400_0039, // 0x20: bl +0xe4 -> 0x104 (stub_free)
            0xd280_0290, // 0x24: movz x16, #20 (Darwin SYS_getpid)
            0xd400_1001, // 0x28: svc #0x80
            0x8b14_0000, // 0x2c: add x0, x0, x20 (pid + 0x123)
            0xa8c1_7bfd, // 0x30: ldp x29, x30, [sp], #16
            0xd65f_03c0, // 0x34: ret
        ];
        let mut code = Vec::new();
        for w in insns {
            code.extend_from_slice(&w.to_le_bytes());
        }

        let aot = translate_arm64_text(&code, text_va, text_va, &stubs);
        assert_eq!(aot.stats.stub_calls_bound, 2);

        let imports = vec![
            OmaImportRecord { symbol: "_malloc".into(), dylib_ordinal: 1, bind_va: 0, addend: 0, got_slot: 0, weak: false },
            OmaImportRecord { symbol: "_free".into(), dylib_ordinal: 1, bind_va: 0, addend: 0, got_slot: 1, weak: false },
        ];
        let meta = OmaMetaHeader {
            magic: OMA_ELF_MAGIC,
            version: OMA_ELF_VERSION,
            source_arch: 0,
            flags: 0,
            preferred_base: text_va,
            entry_va: text_va,
            entry_native_off: 0,
            text_guest_va: text_va,
            text_guest_size: code.len() as u64,
            rodata_guest_va: text_va,
            data_guest_va: 0,
            got_slot_count: 2,
            pcmap_count: aot.pc_map.len() as u32,
            import_count: 2,
            rebase_count: 0,
        };
        let elf = emit_elf64(&ElfBuildInput {
            meta,
            text: aot.native_text,
            rodata: Vec::new(),
            data: Vec::new(),
            pc_map: aot.pc_map,
            imports,
            rebases: Vec::new(),
            objc: ObjcMetadataSections::default(),
        });

        let tel = TelemetrySink::new();
        let loaded = LoadedAotImage::load_from_bytes(&elf, &tel).expect("load elf");
        assert_eq!(loaded.report.imports_resolved, 2);
        assert_eq!(loaded.report.imports_unresolved, 0);

        let result = loaded.execute_arm64(&[]).expect("execute arm64 AOT ELF");
        let expected_pid = std::process::id() as u64;
        assert_eq!(result, expected_pid + 0x123);
    }
}
