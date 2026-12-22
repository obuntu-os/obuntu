//! Comprehensive differential & integration tests for Obuntu Rosetta:
//! compares JIT execution bit-for-bit against the reference A64 interpreter
//! across every instruction class, plus ABI bridge (both ways), SMC invalidation,
//! W^X enforcement, on-disk cache round-trip, and JIT vs interpreter speed.

use super::bridge;
use super::cache;
use super::cpu::*;
use super::interp;
use super::jit;
use super::*;
use std::ffi::{c_char, c_int, c_void, CStr};

const TEST_RET: u64 = 0x0000_7fff_e000_0001;

/// Run an A64 code buffer through the reference interpreter until `pc == TEST_RET`.
fn run_interp(code: &[u32], init: &Cpu) -> Cpu {
    let mut cpu = init.clone();
    let start = code.as_ptr() as u64;
    cpu.pc = start;
    cpu.x[30] = TEST_RET;
    let mut steps = 0usize;
    while cpu.pc != TEST_RET && steps < 1_000_000 {
        let f = interp::step(&mut cpu);
        assert!(!matches!(f, interp::Flow::Udf(_) | interp::Flow::Brk(_)), "interp hit {f:?} at pc={:#x}", cpu.pc);
        steps += 1;
    }
    assert_eq!(cpu.pc, TEST_RET, "interp did not reach return sentinel");
    cpu
}

/// Run an A64 code buffer through the JIT until `pc == TEST_RET`.
fn run_jit(code: &[u32], init: &Cpu) -> Cpu {
    let start = code.as_ptr() as u64;
    // Invalidate any stale block from a prior test reusing the same stack address!
    invalidate_range(start, (code.len() * 4) as u64);
    let mut cpu = init.clone();
    cpu.pc = start;
    cpu.x[30] = TEST_RET;
    jit::init_cpu_jit_fields(&mut cpu);
    let mut iters = 0usize;
    while cpu.pc != TEST_RET && iters < 100_000 {
        let prev_exit = cpu.exit;
        let prev_slot = cpu.exit_slot;
        let entry = {
            let mut eng = jit::engine().lock().unwrap();
            let e = eng.get_or_compile(cpu.pc);
            if prev_exit == jit::EXIT_CHAIN && prev_slot != 0 {
                eng.link_slot(prev_slot, e);
            }
            e
        };
        jit::run_native(&mut cpu, entry);
        assert!(
            matches!(cpu.exit, jit::EXIT_CHAIN | jit::EXIT_INDIRECT | jit::EXIT_IC_INVAL),
            "unexpected jit exit {} at pc={:#x}",
            cpu.exit,
            cpu.pc
        );
        iters += 1;
    }
    assert_eq!(cpu.pc, TEST_RET, "jit did not reach return sentinel");
    cpu
}

/// Assert bit-for-bit equality of all architected guest state between interpreter and JIT!
fn assert_jit_matches_interp(code: &[u32], init: &Cpu, label: &str) -> Cpu {
    let ref_cpu = run_interp(code, init);
    let jit_cpu = run_jit(code, init);
    for i in 0..32 {
        assert_eq!(
            jit_cpu.x[i], ref_cpu.x[i],
            "{label}: X{i} mismatch: jit={:#x} interp={:#x}",
            jit_cpu.x[i], ref_cpu.x[i]
        );
    }
    assert_eq!(
        jit_cpu.nzcv, ref_cpu.nzcv,
        "{label}: NZCV mismatch: jit={:#x} interp={:#x}",
        jit_cpu.nzcv, ref_cpu.nzcv
    );
    for i in 0..32 {
        assert_eq!(
            jit_cpu.v[i], ref_cpu.v[i],
            "{label}: V{i} mismatch: jit={:016x?} interp={:016x?}",
            jit_cpu.v[i], ref_cpu.v[i]
        );
    }
    jit_cpu
}

fn seed_cpu(stack: &mut [u64]) -> Cpu {
    let mut c = Cpu::default();
    c.x[0] = 0x1122_3344_5566_7788;
    c.x[1] = 0xffff_ffff_ffff_fff6; // -10
    c.x[2] = 0x0000_0000_0000_0007;
    c.x[3] = 0x8000_0000_0000_0000; // i64::MIN
    c.x[4] = 0xffff_ffff_ffff_ffff; // -1
    c.x[5] = 0xdead_beef_cafe_babe;
    c.x[6] = 0;
    c.x[7] = 42;
    c.x[31] = stack.as_mut_ptr() as u64 + ((stack.len() / 2) * 8) as u64;
    c.x[31] &= !15;
    c.v[0] = [1.5f64.to_bits(), (-2.25f64).to_bits()];
    c.v[1] = [3.75f64.to_bits(), 4.5f64.to_bits()];
    c.v[2] = [0x0102_0304_0506_0708, 0x090a_0b0c_0d0e_0f10];
    c.v[3] = [0xf0e0_d0c0_b0a0_9080, 0x7060_5040_3020_1000];
    c
}

#[test]
fn diff_alu_imm_and_reg() {
    let mut stack = [0u64; 128];
    let init = seed_cpu(&mut stack);
    let code: &[u32] = &[
        0x9100_4008, // add x8, x0, #16
        0xd100_8029, // sub x9, x1, #32
        0xb100_148a, // adds x10, x4, #5 (carry & overflow test)
        0xf100_280b, // subs x11, x0, #10
        0x3100_040c, // adds w12, w0, #1
        0x7100_28ed, // subs w13, w7, #10
        0xd28a_bce0, // movz x0, #0x55e7 -> wait: imm16=0x55e7
        0xf2a1_2340, // movk x0, #0x091a, lsl #16
        0x9280_00e1, // movn x1, #7
        0x8b02_0c22, // add x2, x1, x2, lsl #3
        0xcb42_0803, // sub x3, x0, x2, lsr #2
        0xeb01_0004, // subs x4, x0, x1
        0x8a02_0005, // and x5, x0, x2
        0xaa02_0006, // orr x6, x0, x2
        0xca02_0007, // eor x7, x0, x2
        0xea02_0008, // ands x8, x0, x2
        0x8a22_0009, // bic x9, x0, x2
        0xaa22_000a, // orn x10, x0, x2
        0xca22_000b, // eon x11, x0, x2
        0xd344_fc0c, // lsr x12, x0, #4
        0xd37c_ec0d, // lsl x13, x0, #4
        0x9344_fc2e, // asr x14, x1, #4
        0x93c2_1c0f, // extr x15, x0, x2, #7
        0x9b02_0c10, // madd x16, x0, x2, x3
        0x9b02_8c11, // msub x17, x0, x2, x3
        0x9b42_7c12, // smulh x18, x0, x2
        0x9bc2_7c13, // umulh x19, x0, x2
        0x9ac2_0814, // udiv x20, x0, x2
        0x9ac2_0c35, // sdiv x21, x1, x2
        0x9ac6_0816, // udiv x22, x0, x6 (or zero if x6==0; test div by 0 explicitly below)
        0xdac0_0c17, // rev x23, x0
        0xdac0_1018, // clz x24, x0
        0x5ac0_1019, // clz w25, w0
        0x1000_009a, // adr x26, .+16
        0x9000_003b, // adrp x27, .+4096
        0xd65f_03c0, // ret
    ];
    assert_jit_matches_interp(code, &init, "alu_imm_and_reg");
}

#[test]
fn diff_div_edge_cases_and_csel_ccmp_adc() {
    let mut stack = [0u64; 128];
    let init = seed_cpu(&mut stack);
    let code: &[u32] = &[
        // x3 = i64::MIN, x4 = -1, x6 = 0
        0x9ac6_0808, // udiv x8, x0, x6 (div by 0 -> 0)
        0x9ac6_0c69, // sdiv x9, x3, x6 (div by 0 -> 0)
        0x9ac4_0c6a, // sdiv x10, x3, x4 (INT_MIN / -1 -> INT_MIN, no #DE!)
        // ADDS + ADC + SUBS + SBC
        0xb100_049f, // cmn x4, #1 (sets C=1, Z=1)
        0x9a02_000b, // adc x11, x0, x2
        0xba02_000c, // adcs x12, x0, x2
        0xeb00_005f, // cmp x2, x0 (x2 < x0 -> C=0)
        0xda02_000d, // sbc x13, x0, x2
        0xfa02_000e, // sbcs x14, x0, x2
        // CSEL / CSINC / CSINV / CSNEG / CSET across lazy flags
        0xeb02_00ef, // cmp x7, x2 (42 vs 7 -> GT)
        0x9a82_c00f, // csel x15, x0, x2, gt
        0x9a82_d410, // csinc x16, x0, x2, le
        0xda82_8011, // csinv x17, x0, x2, hi
        0xda82_9412, // csneg x18, x0, x2, ls
        0x1a9f_27e8, // cset w8, lo (32-bit csinc wzr, wzr -> verifies lazy flag materialization doesn't clobber wzr!)
        0x1a9f_a7e9, // cset w9, lt
        // CCMP / CCMN
        0xfa42_c0e5, // ccmp x7, x2, #5, gt
        0x9a84_0013, // csel x19, x0, x4, eq
        0xfa42_082a, // ccmp x1, #2, #10, eq (false -> loads nzcv = 0xa)
        0x9a84_a014, // csel x20, x0, x4, ge
        // Variable shifts
        0x9ac2_2015, // lslv x21, x0, x2
        0x9ac2_2416, // lsrv x22, x0, x2
        0x9ac2_2837, // asrv x23, x1, x2
        0x9ac2_2c18, // rorv x24, x0, x2
        0xd65f_03c0, // ret
    ];
    assert_jit_matches_interp(code, &init, "div_csel_ccmp_adc");
}

#[test]
fn diff_branches_and_loops() {
    let mut stack = [0u64; 128];
    let mut init = seed_cpu(&mut stack);
    init.x[0] = 50; // loop counter
    init.x[1] = 0;  // accumulator
    let code: &[u32] = &[
        // 0: mov x20, x30 (save caller LR)
        0xaa1e_03f4,
        // 4: loop: add x1, x1, x0
        0x8b00_0021,
        // 8: subs x0, x0, #1
        0xf100_0400,
        // 12: b.gt loop (-8)
        0x54ff_ffcc,
        // 16: cbz x0, +8
        0xb400_0040,
        // 20: movz x2, #999 (skipped)
        0xd280_7ce2,
        // 24: tbnz x1, #0, +8 (1275 is odd -> taken!)
        0x3700_0041,
        // 28: movz x3, #888 (skipped)
        0xd280_6f03,
        // 32: bl subfunc (+8 -> offset 40)
        0x9400_0002,
        // 36: b done (+12 -> offset 48)
        0x1400_0003,
        // 40: subfunc: add x1, x1, #100
        0x9101_9021,
        // 44: ret (uses x30 -> returns to offset 36!)
        0xd65f_03c0,
        // 48: done: mov x0, x1
        0xaa01_03e0,
        // 52: mov x30, x20
        0xaa14_03fe,
        // 56: ret
        0xd65f_03c0,
    ];
    let res = assert_jit_matches_interp(code, &init, "branches_and_loops");
    assert_eq!(res.x[0], 50 * 51 / 2 + 100);
}

#[test]
fn diff_loads_stores_pairs_and_atomics() {
    let mut mem_interp = [0u64; 128];
    let mut mem_jit = [0u64; 128];
    for i in 0..128 {
        let v = (i as u64).wrapping_mul(0x0102_0304_0506_0708).wrapping_add(0x1357_9bdf);
        mem_interp[i] = v;
        mem_jit[i] = v;
    }

    let code: &[u32] = &[
        // STP pre-index & LDP post-index (prologue/epilogue pattern)
        0xa9bf_07e0, // stp x0, x1, [sp, #-16]!
        0xa901_0fe2, // stp x2, x3, [sp, #16]
        0xa8c1_13e4, // ldp x4, x5, [sp], #16
        0xa940_1be6, // ldp x6, x7, [sp]
        // Byte/half/word/dword signed & unsigned loads/stores
        0x3900_03e0, // strb w0, [sp]
        0x3940_03e8, // ldrb w8, [sp]
        0x3980_03e9, // ldrsb x9, [sp]
        0x7900_07e1, // strh w1, [sp, #2]
        0x7940_07ea, // ldrh w10, [sp, #2]
        0x7980_07eb, // ldrsh x11, [sp, #2]
        0xb900_0be2, // str w2, [sp, #8]
        0xb980_0bec, // ldrsw x12, [sp, #8]
        // Register-offset load with LSL #3: ldr x13, [x20, x21, lsl #3]
        0xf875_7a8d,
        // Pre/post index single load/store
        0xf800_8e80, // str x0, [x20, #8]!
        0xf840_868e, // ldr x14, [x20], #8
        // Acquire / release
        0xc89f_fc00 | (20 << 5) | 15, // stlr x15, [x20]
        0xc8df_fc00 | (20 << 5) | 16, // ldar x16, [x20]
        // LSE atomics: LDADDAL, SWPAL, CASAL
        0xf8e2_0291, // ldaddal x2, x17, [x20]
        0xf8e3_8292, // swpal x3, x18, [x20]
        0xc8e3_fe94, // casal x3, x20, [x20] (matches x3!)
        // SIMD pair store/load (Q regs)
        0xad02_07e0, // stp q0, q1, [sp, #64]
        0xad42_17e4, // ldp q4, q5, [sp, #64]
        // DC ZVA (zero 64-byte aligned block at x22)
        0xd50b_7436, // dc zva, x22
        0xd65f_03c0, // ret
    ];

    let mut init_i = seed_cpu(&mut mem_interp);
    init_i.x[20] = mem_interp.as_mut_ptr() as u64 + 64;
    init_i.x[21] = 3;
    init_i.x[22] = (mem_interp.as_mut_ptr() as u64 + 256) & !63;

    let mut init_j = seed_cpu(&mut mem_jit);
    init_j.x[20] = mem_jit.as_mut_ptr() as u64 + 64;
    init_j.x[21] = 3;
    init_j.x[22] = (mem_jit.as_mut_ptr() as u64 + 256) & !63;

    let ci = run_interp(code, &init_i);
    let cj = run_jit(code, &init_j);
    // Compare all non-pointer result registers & vectors
    for &r in &[4usize, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 18] {
        assert_eq!(cj.x[r], ci.x[r], "ldst/atomic X{r} mismatch: jit={:#x} interp={:#x}", cj.x[r], ci.x[r]);
    }
    assert_eq!(cj.v[4], ci.v[4]);
    assert_eq!(cj.v[5], ci.v[5]);
    // Verify DC ZVA zeroed all 64 bytes
    let z_off = ((init_j.x[22] - mem_jit.as_ptr() as u64) / 8) as usize;
    for k in 0..8 {
        assert_eq!(mem_jit[z_off + k], 0, "DC ZVA did not zero word {k}");
    }
}

#[test]
fn diff_fp_neon_and_crypto() {
    let mut stack = [0u64; 128];
    let mut init = seed_cpu(&mut stack);
    init.v[4] = [f64::NAN.to_bits(), 0];
    init.v[5] = [(-4.0f64).to_bits(), 0]; // sqrt(-4.0) -> NaN!
    let code: &[u32] = &[
        // Scalar FP: FADD, FSUB, FMUL, FDIV, FSQRT (finite + NaN!), FABS, FNEG, FMOV, SCVTF, FCMP, FCSEL
        0x1e61_2806, // fadd d6, d0, d1
        0x1e61_3807, // fsub d7, d0, d1
        0x1e61_0808, // fmul d8, d0, d1
        0x1e61_1809, // fdiv d9, d0, d1
        0x1e61_c02a, // fsqrt d10, d1
        0x1e61_c0ab, // fsqrt d11, d5 (NaN cold-path check!)
        0x1e61_288c, // fadd d12, d4, d1 (NaN propagation check!)
        0x1e60_c0ad, // fabs d13, d5
        0x1e61_400e, // fneg d14, d0
        0x9e62_00ef, // scvtf d15, x7
        0x9e66_00c8, // fmov x8, d6
        0x1e61_2000, // fcmp d0, d1
        0x1e61_bc10, // fcsel d16, d0, d1, lt
        // NEON vector: ADD.4S, SUB.16B, MUL.4S, ORR.16B, EOR.16B, AND.16B, BIC.16B, CMEQ.4S, CMGT.4S, FADD.2D
        0x4ea3_8451, // add v17.4s, v2.4s, v3.4s
        0x6e23_8452, // sub v18.16b, v2.16b, v3.16b
        0x4ea3_9c53, // mul v19.4s, v2.4s, v3.4s
        0x4ea3_1c54, // orr v20.16b, v2.16b, v3.16b
        0x6e23_1c55, // eor v21.16b, v2.16b, v3.16b
        0x4e23_1c56, // and v22.16b, v2.16b, v3.16b
        0x4e63_1c57, // bic v23.16b, v2.16b, v3.16b
        0x6ea3_8c58, // cmeq v24.4s, v2.4s, v3.4s
        0x4ea3_3459, // cmgt v25.4s, v2.4s, v3.4s
        0x4e61_d41a, // fadd v26.2d, v0.2d, v1.2d (interp fallback)
        // Crypto: CRC32X + AESE + PMULL
        0x9ac0_4c29, // crc32x w9, w1, x0
        0x4e28_485b, // aese v27.16b, v2.16b
        0x0e23_e05c, // pmull v28.8h, v2.8b, v3.8b
        0xd65f_03c0, // ret
    ];
    assert_jit_matches_interp(code, &init, "fp_neon_crypto");
}

#[test]
fn sysregs_tpidrro_and_smc_invalidation() {
    // 1. Test TPIDRRO_EL0 reads Obuntu's tsd.rs block
    let tsd_base = crate::frameworks::tsd::ensure() as u64;
    let mut stack = [0u64; 64];
    let mut init = seed_cpu(&mut stack);
    init.tpidrro = tsd_base;
    init.tpidr = 0x1234_5678_9abc_def0;
    let code: &[u32] = &[
        0xd53b_d060, // mrs x0, tpidrro_el0
        0xd53b_d041, // mrs x1, tpidr_el0
        0xd51b_d047, // msr tpidr_el0, x7
        0xd53b_d042, // mrs x2, tpidr_el0
        0xd53b_e003, // mrs x3, cntfrq_el0
        0xd53b_e044, // mrs x4, cntvct_el0
        0xd65f_03c0, // ret
    ];
    let res = run_jit(code, &init);
    assert_eq!(res.x[0], tsd_base);
    assert_eq!(res.x[1], 0x1234_5678_9abc_def0);
    assert_eq!(res.x[2], 42);
    assert_eq!(res.x[3], interp::CNTFRQ);
    assert!(res.x[4] > 0);

    // 2. Test SMC invalidation: execute, overwrite guest instruction, invalidate, re-execute
    let mut dyn_code: [u32; 2] = [
        0xd280_0160, // movz x0, #11
        0xd65f_03c0, // ret
    ];
    let r1 = run_jit(&dyn_code, &init);
    assert_eq!(r1.x[0], 11);

    dyn_code[0] = 0xd280_0c60; // movz x0, #99
    invalidate_range(dyn_code.as_ptr() as u64, 8);
    let r2 = run_jit(&dyn_code, &init);
    assert_eq!(r2.x[0], 99);
}

// ---- ABI bridge tests (both directions!)

extern "C" fn host_sum_8int_2fp(
    a0: i64, a1: i64, a2: i64, a3: i64, a4: i64, a5: i64, a6: i64, a7: i64, f0: f64, f1: f64,
) -> i64 {
    a0 + a1 + a2 + a3 + a4 + a5 + a6 + a7 + (f0 + f1) as i64
}

#[test]
fn abi_bridge_guest_to_host_and_variadics() {
    // 1. Standard 8 GP + 2 FP call from guest -> host
    let mut stack = [0u64; 64];
    let mut cpu = Cpu::default();
    cpu.x[0] = 1;
    cpu.x[1] = 2;
    cpu.x[2] = 3;
    cpu.x[3] = 4;
    cpu.x[4] = 5;
    cpu.x[5] = 6;
    cpu.x[6] = 7;
    cpu.x[7] = 8;
    cpu.v[0][0] = 10.0f64.to_bits();
    cpu.v[1][0] = 20.0f64.to_bits();
    cpu.x[30] = 0x1000;
    cpu.x[31] = stack.as_mut_ptr() as u64 + 256;
    let bounds = (stack.as_ptr() as u64, stack.as_ptr() as u64 + 512);
    bridge::dispatch_host_call(&mut cpu, host_sum_8int_2fp as *const () as u64, bounds);
    assert_eq!(cpu.x[0], 66);
    assert_eq!(cpu.pc, 0x1000);

    // 2. Apple arm64 stack-based variadic `snprintf(buf, 64, "%s=%d (%.2f)", s, n, d)`
    extern "C" {
        fn snprintf(buf: *mut c_char, n: usize, fmt: *const c_char, ...) -> c_int;
    }
    let sn_addr = snprintf as *const () as u64;
    bridge::register_host_symbol("_snprintf", sn_addr);
    let mut out_buf = [0u8; 64];
    let fmt = c"%s=%d (%.2f)";
    let word = c"Blender";
    // Apple arm64 puts ALL variadic args on the guest stack!
    let mut var_stack = [0u64; 16];
    var_stack[0] = word.as_ptr() as u64;
    var_stack[1] = 53;
    var_stack[2] = 3.25f64.to_bits();
    cpu = Cpu::default();
    cpu.x[0] = out_buf.as_mut_ptr() as u64;
    cpu.x[1] = out_buf.len() as u64;
    cpu.x[2] = fmt.as_ptr() as u64;
    cpu.x[31] = var_stack.as_ptr() as u64;
    cpu.x[30] = 0x2000;
    bridge::dispatch_host_call(&mut cpu, sn_addr, (var_stack.as_ptr() as u64, var_stack.as_ptr() as u64 + 128));
    let rendered = unsafe { CStr::from_ptr(out_buf.as_ptr() as *const c_char) }.to_str().unwrap();
    assert_eq!(rendered, "Blender=53 (3.25)");
    assert_eq!(cpu.x[0] as usize, rendered.len());
}

#[test]
fn abi_bridge_host_to_guest_callback_and_qsort() {
    // Arm64 comparator: `int cmp(const int *a, const int *b) { return *a - *b; }`
    //   ldr w2, [x0]
    //   ldr w3, [x1]
    //   sub w0, w2, w3
    //   ret
    static CMP_CODE: [u32; 4] = [
        0xb940_0002, // ldr w2, [x0]
        0xb940_0023, // ldr w3, [x1]
        0x4b03_0040, // sub w0, w2, w3
        0xd65f_03c0, // ret
    ];
    let lo = CMP_CODE.as_ptr() as u64;
    let hi = lo + 16;
    register_dynamic_exec_range(lo, hi);

    // Wrap guest comparator into a host-callable x86-64 thunk and pass to glibc qsort!
    let thunk = bridge::host_to_guest_thunk(lo);
    assert_eq!(bridge::unwrap_thunk(thunk), Some(lo));

    extern "C" {
        fn qsort(base: *mut c_void, nmemb: usize, size: usize, cmp: extern "C" fn(*const c_void, *const c_void) -> c_int);
    }
    let mut arr: [i32; 8] = [42, -7, 19, 0, 100, -50, 3, 19];
    let cmp_fn: extern "C" fn(*const c_void, *const c_void) -> c_int = unsafe { std::mem::transmute(thunk) };
    unsafe { qsort(arr.as_mut_ptr() as *mut c_void, arr.len(), 4, cmp_fn) };
    assert_eq!(arr, [-50, -7, 0, 3, 19, 19, 42, 100]);
}

#[test]
fn disk_cache_roundtrip_and_wx_check() {
    // 1. Test relocatable disk cache save & load
    let tmp_dir = std::env::temp_dir().join(format!("rosetta_cache_test_{}", std::process::id()));
    std::env::set_var("OBUNTU_MAC_ROSETTA_CACHE", &tmp_dir);

    static LOOP_CODE: [u32; 4] = [
        0x9100_0400, // add x0, x0, #1
        0xf100_0421, // subs x1, x1, #1
        0x54ff_ffc1, // b.ne -8
        0xd65f_03c0, // ret
    ];
    let base = LOOP_CODE.as_ptr() as u64;
    let fake_bytes: Vec<u8> = LOOP_CODE.iter().flat_map(|w| w.to_le_bytes()).collect();
    register_image("test_cache_img", base, 0, &fake_bytes, &[(base, base + 16)]);

    let r1 = call_guest_2(base, 10, 1000);
    assert_eq!(r1, 1010);
    flush_disk_cache();

    let fp = cache::fingerprint("test_cache_img", &fake_bytes);
    let loaded = cache::load_image_cache(fp);
    assert!(!loaded.is_empty(), "disk cache file was not saved/loaded");
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::env::remove_var("OBUNTU_MAC_ROSETTA_CACHE");

    // 2. Verify W^X: no RWX memory maps exist in /proc/self/maps for obuntu_rosetta_jit!
    if let Ok(maps) = std::fs::read_to_string("/proc/self/maps") {
        for line in maps.lines() {
            if line.contains("obuntu_rosetta_jit") {
                let perms = line.split_whitespace().nth(1).unwrap_or("");
                assert!(
                    !(perms.contains('w') && perms.contains('x')),
                    "W^X violation in JIT chunk: {line}"
                );
            }
        }
    }
}

#[test]
fn jit_faster_than_interp_benchmark() {
    // Sum 1..=200_000 in A64 loop
    static BENCH_CODE: [u32; 4] = [
        0x8b01_0000, // add x0, x0, x1
        0xf100_0421, // subs x1, x1, #1
        0x54ff_ffc1, // b.ne -8
        0xd65f_03c0, // ret
    ];
    let mut stack = [0u64; 64];
    let mut init = seed_cpu(&mut stack);
    init.x[0] = 0;
    init.x[1] = 50_000;

    let t0 = std::time::Instant::now();
    let ci = run_interp(&BENCH_CODE, &init);
    let dt_interp = t0.elapsed();

    // Warm up JIT once, then time
    let _ = run_jit(&BENCH_CODE, &init);
    let t1 = std::time::Instant::now();
    let cj = run_jit(&BENCH_CODE, &init);
    let dt_jit = t1.elapsed();

    assert_eq!(cj.x[0], ci.x[0]);
    assert_eq!(cj.x[0], 50_000 * 50_001 / 2);
    // JIT should easily beat interpreter (typically 20x-100x faster!)
    assert!(
        dt_jit < dt_interp,
        "expected JIT ({dt_jit:?}) to be faster than interpreter ({dt_interp:?})"
    );
}

#[repr(C)]
struct TestRect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

extern "C" fn host_rect_imp(_self: u64, _sel: u64, scale: f64) -> TestRect {
    TestRect { x: 1.0 * scale, y: 2.0 * scale, w: 100.0 * scale, h: 200.0 * scale }
}

#[test]
fn abi_bridge_objc_msgsend_hfa_and_guest_imp() {
    use crate::frameworks::objc;

    // Register a test class with (a) a host CGRect-returning method and (b) a guest arm64 IMP!
    static GUEST_IMP: [u32; 2] = [
        0x8b02_0040, // add x0, x2, x2  (returns arg0 * 2)
        0xd65f_03c0, // ret
    ];
    let guest_imp_pc = GUEST_IMP.as_ptr() as u64;
    register_dynamic_exec_range(guest_imp_pc, guest_imp_pc + 8);

    let cls = objc::define_class("RosettaTestObj", 0, 0);
    let sel_rect = objc::selector("testFrame:");
    let sel_dbl = objc::selector("doubleVal:");
    objc::add_method(cls, "testFrame:", host_rect_imp as *const () as u64, "{CGRect={CGPoint=dd}{CGSize=dd}}24@0:8d16", false);
    objc::add_method(cls, "doubleVal:", guest_imp_pc, "q24@0:8q16", false);

    let obj = objc::alloc_object(cls);
    let msgsend = objc::resolve("_objc_msgSend").unwrap();
    let mut stack = [0u64; 64];
    let bounds = (stack.as_ptr() as u64, stack.as_ptr() as u64 + 512);

    // 1. Guest calls objc_msgSend(obj, "testFrame:", 2.5) -> expects HFA in v0..v3 (d0..d3)!
    let mut cpu = Cpu::default();
    cpu.x[0] = obj;
    cpu.x[1] = sel_rect;
    cpu.v[0][0] = 2.5f64.to_bits();
    cpu.x[30] = TEST_RET;
    cpu.x[31] = bounds.1 - 64;
    bridge::dispatch_host_call(&mut cpu, msgsend, bounds);
    assert_eq!(f64::from_bits(cpu.v[0][0]), 2.5);
    assert_eq!(f64::from_bits(cpu.v[1][0]), 5.0);
    assert_eq!(f64::from_bits(cpu.v[2][0]), 250.0);
    assert_eq!(f64::from_bits(cpu.v[3][0]), 500.0);
    assert_eq!(cpu.pc, TEST_RET);

    // 2. Guest calls objc_msgSend(obj, "doubleVal:", 123) -> jumps directly to guest arm64 IMP!
    cpu = Cpu::default();
    cpu.x[0] = obj;
    cpu.x[1] = sel_dbl;
    cpu.x[2] = 123;
    cpu.x[30] = TEST_RET;
    cpu.x[31] = bounds.1 - 64;
    bridge::dispatch_host_call(&mut cpu, msgsend, bounds);
    assert_eq!(cpu.pc, guest_imp_pc);
    let res = call_guest_full(cpu.pc, &[obj, sel_dbl, 123, 0, 0, 0, 0, 0], &[[0; 2]; 8], &[]);
    assert_eq!(res.x0, 246);

    // 3. Host calls objc_msgSend(obj, "doubleVal:", 55) -> calls guest arm64 IMP via W^X thunk!
    let f: extern "C" fn(u64, u64, u64) -> u64 = unsafe { std::mem::transmute(msgsend) };
    assert_eq!(f(obj, sel_dbl, 55), 110);

    // 4. Nil receiver from guest zeros x0, x1, v0..v3
    cpu = Cpu::default();
    cpu.x[0] = 0;
    cpu.x[1] = sel_rect;
    cpu.v[0] = [1, 2];
    cpu.v[3] = [3, 4];
    cpu.x[30] = TEST_RET;
    bridge::dispatch_host_call(&mut cpu, msgsend, bounds);
    assert_eq!(cpu.x[0], 0);
    assert_eq!(cpu.v[0], [0, 0]);
    assert_eq!(cpu.v[3], [0, 0]);
    assert_eq!(cpu.pc, TEST_RET);
}
