//! Install-time Mach-O AOT compiler (Apple Silicon `arm64` -> native x86_64 ELF64,
//! and Intel `x86_64` pre-bound ELF64).

pub mod a64_decode;
pub mod context;
pub mod elf_emit;
pub mod lower;
pub mod prebind_x64;
pub mod simd_exec;
pub mod x64_asm;

pub use context::Arm64Context;
pub use elf_emit::{emit_elf64, OmaImportRecord, OmaMetaHeader, ParsedAotElf, OMA_ELF_MAGIC, OMA_ELF_VERSION};
pub use lower::{entry_trampoline, translate_arm64_text, AotCodeOutput, AotTranslationStats, AOT_EXIT_SENTINEL};
pub use prebind_x64::{analyze_x64_text, may_have_raw_syscalls, X64PrebindReport};

use obuntu_macho::fat::{select_slice, ArchPreference};
use obuntu_macho::fixups::analyze_fixups;
use obuntu_macho::{Arch, MachOImage};
use obuntu_telemetry::TelemetrySink;
use std::collections::HashMap;

#[derive(Debug, Clone)]
pub struct AotCompileSummary {
    pub source_arch: Arch,
    pub input_bytes: usize,
    pub output_elf_bytes: usize,
    pub insns_total: usize,
    pub insns_decoded: usize,
    pub insns_unknown: usize,
    pub direct_branches_patched: usize,
    pub stub_calls_bound: usize,
    pub imports_prebound: usize,
    pub rebases_flattened: usize,
    pub raw_x64_syscalls: usize,
    pub compile_ms: f64,
}

/// Compile a thin or Universal Mach-O binary at install time into a cached, page-aligned,
/// W^X-compliant Linux ELF64 (`.aot.elf`) artifact.
pub fn compile_macho_to_elf(
    macho_bytes: &[u8],
    pref: ArchPreference,
    telemetry: &TelemetrySink,
) -> Result<(Vec<u8>, AotCompileSummary), String> {
    let t_total = telemetry.start_phase("aot", "compile_macho_to_elf");

    let slice_info = select_slice(macho_bytes, pref).map_err(|e| e.to_string())?;
    let slice = &macho_bytes[slice_info.offset..slice_info.offset + slice_info.size];
    let img = MachOImage::parse(slice).map_err(|e| e.to_string())?;

    let fixups = {
        let _t = telemetry.start_phase("aot", "analyze_fixups");
        analyze_fixups(&img, slice).map_err(|e| e.to_string())?
    };

    // Build deduplicated import symbol -> GOT slot table
    let mut sym_to_slot = HashMap::<String, u32>::new();
    let mut imports = Vec::<OmaImportRecord>::with_capacity(fixups.binds.len());
    for b in &fixups.binds {
        let next_slot = sym_to_slot.len() as u32;
        let slot = *sym_to_slot.entry(b.symbol.clone()).or_insert(next_slot);
        imports.push(OmaImportRecord {
            symbol: b.symbol.clone(),
            dylib_ordinal: b.dylib_ordinal,
            bind_va: b.address,
            addend: b.addend,
            got_slot: slot,
            weak: b.weak_import,
        });
    }
    let mut stub_targets = HashMap::<u64, u32>::with_capacity(fixups.stubs.len());
    for st in &fixups.stubs {
        let next_slot = sym_to_slot.len() as u32;
        let slot = *sym_to_slot.entry(st.symbol.clone()).or_insert(next_slot);
        stub_targets.insert(st.stub_va, slot);
        if !imports.iter().any(|i| i.got_slot == slot) {
            imports.push(OmaImportRecord {
                symbol: st.symbol.clone(),
                dylib_ordinal: 0,
                bind_va: st.got_va.unwrap_or(st.stub_va),
                addend: 0,
                got_slot: slot,
                weak: false,
            });
        }
    }

    let text_sec = img.section("__TEXT", "__text");
    let (text_va, text_slice) = if let Some(sec) = text_sec {
        let start = sec.offset as usize;
        let end = start.saturating_add(sec.size as usize).min(slice.len());
        (sec.addr, &slice[start..end])
    } else {
        (img.preferred_base(), &[][..])
    };

    let preferred_base = img.preferred_base();
    let entry_va = img.entry_va.unwrap_or(text_va);

    let mut summary = AotCompileSummary {
        source_arch: img.arch,
        input_bytes: slice.len(),
        output_elf_bytes: 0,
        insns_total: 0,
        insns_decoded: 0,
        insns_unknown: 0,
        direct_branches_patched: 0,
        stub_calls_bound: 0,
        imports_prebound: imports.len(),
        rebases_flattened: fixups.rebases.len(),
        raw_x64_syscalls: 0,
        compile_ms: 0.0,
    };

    let (native_text, pc_map, entry_native_off, flags) = match img.arch {
        Arch::Arm64 => {
            let _t = telemetry.start_phase("aot", "translate_arm64");
            let out = translate_arm64_text(text_slice, text_va, preferred_base, &stub_targets);
            telemetry.record_aot_stats(out.stats.total_insns as u64, out.stats.emitted_bytes as u64);
            summary.insns_total = out.stats.total_insns;
            summary.insns_decoded = out.stats.decoded_insns;
            summary.insns_unknown = out.stats.unknown_insns;
            summary.direct_branches_patched = out.stats.direct_branches_patched;
            summary.stub_calls_bound = out.stats.stub_calls_bound;
            let entry_off = out
                .pc_map
                .binary_search_by_key(&entry_va, |&(va, _)| va)
                .map(|i| out.pc_map[i].1 as u64)
                .unwrap_or(0);
            (out.native_text, out.pc_map, entry_off, 0u32)
        }
        Arch::X86_64 => {
            let _t = telemetry.start_phase("aot", "prebind_x86_64");
            let rep = prebind_x64::analyze_x64_image(&img, slice, &fixups);
            summary.raw_x64_syscalls = rep.raw_syscall_sites.len();
            summary.stub_calls_bound = rep.stub_targets.len();
            let entry_off = entry_va.saturating_sub(text_va);
            let fl = (rep.has_raw_syscalls() as u32) | ((rep.has_gs_tls() as u32) << 1);
            (text_slice.to_vec(), Vec::new(), entry_off, fl)
        }
    };

    // Pack read-only (__TEXT remainder) and writable (__DATA_CONST + __DATA) payload snapshots.
    let (rodata_va, rodata_bytes) = img
        .segment("__TEXT")
        .map(|s| {
            let off = s.fileoff as usize;
            let end = off.saturating_add(s.filesize as usize).min(slice.len());
            (s.vmaddr, slice[off..end].to_vec())
        })
        .unwrap_or((preferred_base, Vec::new()));

    let (data_va, data_bytes) = collect_writable_segments(&img, slice);
    let rebases: Vec<(u64, u64)> = fixups
        .rebases
        .iter()
        .map(|r| (r.address, r.target_va))
        .collect();

    let meta = OmaMetaHeader {
        magic: OMA_ELF_MAGIC,
        version: OMA_ELF_VERSION,
        source_arch: if img.arch == Arch::Arm64 { 0 } else { 1 },
        flags,
        preferred_base,
        entry_va,
        entry_native_off,
        text_guest_va: text_va,
        text_guest_size: text_slice.len() as u64,
        rodata_guest_va: rodata_va,
        data_guest_va: data_va,
        got_slot_count: sym_to_slot.len() as u32,
        pcmap_count: pc_map.len() as u32,
        import_count: imports.len() as u32,
        rebase_count: rebases.len() as u32,
    };

    let elf_bytes = {
        let _t = telemetry.start_phase("aot", "emit_elf64");
        emit_elf64(&elf_emit::ElfBuildInput {
            meta,
            text: native_text,
            rodata: rodata_bytes,
            data: data_bytes,
            pc_map,
            imports,
            rebases,
            objc: img.objc.clone(),
        })
    };

    summary.output_elf_bytes = elf_bytes.len();
    summary.compile_ms = t_total.elapsed_ns() as f64 / 1_000_000.0;
    Ok((elf_bytes, summary))
}

fn collect_writable_segments(img: &MachOImage, slice: &[u8]) -> (u64, Vec<u8>) {
    let mut min_va = u64::MAX;
    let mut max_va = 0u64;
    for seg in &img.segments {
        if seg.name == "__DATA_CONST" || seg.name == "__DATA" {
            min_va = min_va.min(seg.vmaddr);
            max_va = max_va.max(seg.vmaddr.saturating_add(seg.vmsize));
        }
    }
    if min_va >= max_va || (max_va - min_va) > 256 * 1024 * 1024 {
        return (0, Vec::new());
    }
    let total = (max_va - min_va) as usize;
    let mut buf = vec![0u8; total];
    for seg in &img.segments {
        if seg.name == "__DATA_CONST" || seg.name == "__DATA" {
            let dst_off = (seg.vmaddr - min_va) as usize;
            let src_off = seg.fileoff as usize;
            let copy_len = (seg.filesize as usize)
                .min(slice.len().saturating_sub(src_off))
                .min(total.saturating_sub(dst_off));
            if copy_len > 0 {
                buf[dst_off..dst_off + copy_len].copy_from_slice(&slice[src_off..src_off + copy_len]);
            }
        }
    }
    (min_va, buf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    extern "C" {
        fn mmap(addr: *mut u8, len: usize, prot: i32, flags: i32, fd: i32, off: i64) -> *mut u8;
        fn mprotect(addr: *mut u8, len: usize, prot: i32) -> i32;
        fn munmap(addr: *mut u8, len: usize) -> i32;
    }

    /// Execute AOT-emitted native x86_64 code under strict W^X (`RW` write -> `RX` execute).
    unsafe fn run_aot_native(code: &[u8], ctx: &mut Arm64Context) {
        let len = (code.len() + 4095) & !4095;
        let ptr = unsafe { mmap(std::ptr::null_mut(), len, 3, 0x22, -1, 0) }; // PROT_RW | MAP_PRIVATE|ANON
        assert!(!ptr.is_null() && ptr as usize != usize::MAX);
        unsafe {
            std::ptr::copy_nonoverlapping(code.as_ptr(), ptr, code.len());
            assert_eq!(mprotect(ptr, len, 5), 0); // PROT_READ | PROT_EXEC (strict W^X!)
        }

        let tramp = entry_trampoline();
        let tlen = 4096;
        let tptr = unsafe { mmap(std::ptr::null_mut(), tlen, 3, 0x22, -1, 0) };
        unsafe {
            std::ptr::copy_nonoverlapping(tramp.as_ptr(), tptr, tramp.len());
            assert_eq!(mprotect(tptr, tlen, 5), 0);
            let entry: extern "C" fn(*mut Arm64Context, *const u8) = std::mem::transmute(tptr);
            entry(ctx as *mut Arm64Context, ptr);
            munmap(tptr, tlen);
            munmap(ptr, len);
        }
    }

    #[test]
    fn arm64_loop_and_recursive_call_executes_natively_on_x86_64() {
        // Real ARM64 machine code:
        // Compute sum(1..=10) in x0 using a counted loop + call a helper `double(x0)` via BL/RET!
        //   0x00: movz x1, #0            (0xd280_0001)  // acc = 0
        //   0x04: movz x2, #10           (0xd280_0142)  // i = 10
        // loop (0x08):
        //   0x08: add  x1, x1, x2        (0x8b02_0021)  // acc += i
        //   0x0c: subs x2, x2, #1        (0xf100_0442)  // i -= 1, set NZCV
        //   0x10: b.ne loop (-8 -> 0x08) (0x54ff_ffc1)  // if != 0 goto loop
        //   0x14: add  x0, x1, #0        (0x9100_0020)  // x0 = acc (55)
        //   0x18: stp  x29, x30, [sp, #-16]! (0xa9bf_7bfd)
        //   0x1c: bl   double (+16 -> 0x2c)  (0x9400_0004)
        //   0x20: ldp  x29, x30, [sp], #16   (0xa8c1_7bfd)
        //   0x24: ret                    (0xd65f_03c0)
        //   0x28: nop                    (0xd503_201f)
        // double (0x2c):
        //   0x2c: add  x0, x0, x0        (0x8b00_0000)  // x0 = x0 * 2 (110)
        //   0x30: ret                    (0xd65f_03c0)
        let insns: [u32; 13] = [
            0xd280_0001,
            0xd280_0142,
            0x8b02_0021,
            0xf100_0442,
            0x54ff_ffc1,
            0x9100_0020,
            0xa9bf_7bfd,
            0x9400_0004,
            0xa8c1_7bfd,
            0xd65f_03c0,
            0xd503_201f,
            0x8b00_0000,
            0xd65f_03c0,
        ];
        let mut bytes = Vec::new();
        for w in insns {
            bytes.extend_from_slice(&w.to_le_bytes());
        }

        let out = translate_arm64_text(&bytes, 0x1000_0000, 0x1000_0000, &HashMap::new());
        assert_eq!(out.stats.unknown_insns, 0);
        assert_eq!(out.stats.direct_branches_patched, 2);

        let mut stack = vec![0u8; 4096];
        let sp = (stack.as_mut_ptr() as u64 + 4096) & !15;
        let mut ctx = Arm64Context::default();
        ctx.x[31] = sp;
        ctx.guest_base = 0x1000_0000;

        unsafe { run_aot_native(&out.native_text, &mut ctx) };
        assert_eq!(ctx.x[0], 110, "sum(1..=10) * 2 must equal 110");
        assert_eq!(ctx.x[31], sp, "guest stack pointer must be balanced");
    }

    #[test]
    fn arm64_fp_and_simd_neon_execute_natively_on_x86_64() {
        // Test scalar f64 add/mul + 128-bit NEON vadd.4s!
        //   0x00: fadd d2, d0, d1  (0x1e61_2802)  -> 3.5 + 2.5 = 6.0
        //   0x04: fmul d3, d2, d1  (0x1e61_0843)  -> 6.0 * 2.5 = 15.0
        //   0x08: add v6.4s, v4.4s, v5.4s (0x4ea5_8486) -> [10+1, 20+2, 30+3, 40+4]
        //   0x0c: ret              (0xd65f_03c0)
        let insns: [u32; 4] = [0x1e61_2802, 0x1e61_0843, 0x4ea5_8486, 0xd65f_03c0];
        let mut bytes = Vec::new();
        for w in insns {
            bytes.extend_from_slice(&w.to_le_bytes());
        }
        let out = translate_arm64_text(&bytes, 0x1000_0000, 0x1000_0000, &HashMap::new());
        assert_eq!(out.stats.unknown_insns, 0);

        let mut ctx = Arm64Context::default();
        ctx.v[0][0] = 3.5f64.to_bits();
        ctx.v[1][0] = 2.5f64.to_bits();
        ctx.v[4] = [10u64 | (20u64 << 32), 30u64 | (40u64 << 32)];
        ctx.v[5] = [1u64 | (2u64 << 32), 3u64 | (4u64 << 32)];
        ctx.guest_base = 0x1000_0000;

        unsafe { run_aot_native(&out.native_text, &mut ctx) };
        assert_eq!(f64::from_bits(ctx.v[2][0]), 6.0);
        assert_eq!(f64::from_bits(ctx.v[3][0]), 15.0);
        assert_eq!(ctx.v[6], [11u64 | (22u64 << 32), 33u64 | (44u64 << 32)]);
    }

    #[test]
    fn arm64_unary_rbit_rev16_rev32_cls_execute_natively() {
        // Data-processing (1 source): sf=1: 0xdac0_0000 | (op << 10) | (rn << 5) | rd
        //   rbit  x1, x0  -> op=0: 0xdac0_0001
        //   clz   x2, x1  -> op=4: 0xdac0_1022  (trailingZeroBitCount(x0))
        //   rbit  w3, w0  -> op=0, sf=0: 0x5ac0_0003
        //   rev16 x4, x0  -> op=1: 0xdac0_0404
        //   rev32 x5, x0  -> op=2: 0xdac0_0805
        //   cls   x6, x7  -> op=5: 0xdac0_14e6
        //   cls   w8, w9  -> op=5, sf=0: 0x5ac0_1528
        //   rev   x10, x0 -> op=3: 0xdac0_0c0a
        //   ret           -> 0xd65f_03c0
        let insns: [u32; 9] = [
            0xdac0_0001,
            0xdac0_1022,
            0x5ac0_0003,
            0xdac0_0404,
            0xdac0_0805,
            0xdac0_14e6,
            0x5ac0_1528,
            0xdac0_0c0a,
            0xd65f_03c0,
        ];
        let mut bytes = Vec::new();
        for w in insns {
            bytes.extend_from_slice(&w.to_le_bytes());
        }
        let out = translate_arm64_text(&bytes, 0x1000_0000, 0x1000_0000, &HashMap::new());
        assert_eq!(out.stats.unknown_insns, 0);

        let mut ctx = Arm64Context::default();
        ctx.x[0] = 0x0102_0304_0506_0708;
        ctx.x[7] = 0xc000_0000_0000_0000; // CLS = 1
        ctx.x[9] = 0x0000_0001;           // 32-bit CLS = 30
        ctx.guest_base = 0x1000_0000;
        unsafe { run_aot_native(&out.native_text, &mut ctx) };

        assert_eq!(ctx.x[1], 0x0102_0304_0506_0708u64.reverse_bits());
        assert_eq!(ctx.x[2], 0x0102_0304_0506_0708u64.trailing_zeros() as u64);
        assert_eq!(ctx.x[3], (0x0506_0708u32.reverse_bits()) as u64);
        assert_eq!(ctx.x[4], 0x0201_0403_0605_0807);
        assert_eq!(ctx.x[5], 0x0403_0201_0807_0605);
        assert_eq!(ctx.x[6], 1);
        assert_eq!(ctx.x[8], 30);
        assert_eq!(ctx.x[10], 0x0807_0605_0403_0201);

        // Verify Swift Dictionary bitmap=0x3 -> trailingZeroBitCount == 0, and CLS(0) == 63 / CLS(-1) == 63
        ctx.x[0] = 0x3;
        ctx.x[7] = 0;
        ctx.x[9] = 0xffff_ffff;
        unsafe { run_aot_native(&out.native_text, &mut ctx) };
        assert_eq!(ctx.x[2], 0, "rbit+clz of bitmap 0x3 must yield bucket 0");
        assert_eq!(ctx.x[6], 63, "64-bit CLS(0) must be 63");
        assert_eq!(ctx.x[8], 31, "32-bit CLS(-1) must be 31");
    }

    #[test]
    fn arm64_peephole_adrp_add_and_cmp_bcc_fuse_and_execute() {
        // 0x1000_0000: adrp x1, +0x1000      (0x9000_0001 -> page = 0x1000_0000)
        // 0x1000_0004: add  x1, x1, #0x123   (0x9104_8c21 -> x1 = 0x1000_0123)
        // 0x1000_0008: cmp  x0, #42          (0xf100_a81f)
        // 0x1000_000c: b.ne +8 (to 0x14)     (0x5400_0041)
        // 0x1000_0010: movz x2, #1           (0xd280_0022)
        // 0x1000_0014: ret                   (0xd65f_03c0)
        let insns: [u32; 6] = [
            0x9000_0001,
            0x9104_8c21,
            0xf100_a81f,
            0x5400_0041,
            0xd280_0022,
            0xd65f_03c0,
        ];
        let mut bytes = Vec::new();
        for w in insns {
            bytes.extend_from_slice(&w.to_le_bytes());
        }
        let out = translate_arm64_text(&bytes, 0x1000_0000, 0x1000_0000, &HashMap::new());
        assert_eq!(out.stats.unknown_insns, 0);
        // Fused CMP+B.cc + ADRP+ADD must keep the 6-instruction block compact.
        assert!(out.native_text.len() < 200, "expected compact fused codegen, got {} bytes", out.native_text.len());

        let mut ctx = Arm64Context::default();
        ctx.guest_base = 0x1000_0000;
        ctx.x[0] = 42;
        ctx.x[2] = 0;
        unsafe { run_aot_native(&out.native_text, &mut ctx) };
        assert_eq!(ctx.x[1], 0x1000_0123);
        assert_eq!(ctx.x[2], 1, "b.ne must not be taken when x0 == 42");

        ctx.x[0] = 7;
        ctx.x[2] = 0;
        unsafe { run_aot_native(&out.native_text, &mut ctx) };
        assert_eq!(ctx.x[1], 0x1000_0123);
        assert_eq!(ctx.x[2], 0, "b.ne must be taken when x0 != 42");
    }
}
