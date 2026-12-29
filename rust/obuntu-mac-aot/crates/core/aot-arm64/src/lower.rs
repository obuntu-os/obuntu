//! ARM64 -> x86_64 AOT lowering pass: translates decoded AArch64 instructions into
//! direct, W^X-safe native x86_64 machine code with static branch resolution and RSB-paired calls.

use crate::a64_decode::{
    decode, A64Insn, AddrMode, AtomicOp, MemWidth, ShiftKind, VecArith,
};
use crate::context::{
    cond_truth_mask, NO_ADDRESS, OFF_ABI_CALL, OFF_EXCL_ADDR, OFF_EXCL_VAL, OFF_EXCL_VAL2, OFF_GUEST_BASE, OFF_HOST_BASE, OFF_IBR_DISPATCH, OFF_NZCV,
    OFF_PC, OFF_SIMD_EXEC, OFF_SVC_DISPATCH, OFF_TPIDR, OFF_TPIDRRO, OFF_V, OFF_X,
};
use crate::x64_asm::{Cc, Reg, X64Emitter, Xmm};
use std::collections::HashMap;

/// Sentinel stored in `x[30]` (LR) at top-level AOT entry so final `RET` exits cleanly.
pub const AOT_EXIT_SENTINEL: u64 = 0xDEAD_0000_0000_0000;

#[derive(Debug, Clone, Default)]
pub struct AotTranslationStats {
    pub total_insns: usize,
    pub decoded_insns: usize,
    pub unknown_insns: usize,
    pub direct_branches_patched: usize,
    pub stub_calls_bound: usize,
    pub emitted_bytes: usize,
}

#[derive(Debug, Clone)]
pub struct AotCodeOutput {
    pub native_text: Vec<u8>,
    /// Sorted `(guest_va, native_text_offset)` table for O(log N) indirect branch lookup.
    pub pc_map: Vec<(u64, u32)>,
    pub stats: AotTranslationStats,
}

struct PendingBranch {
    patch_off: usize,
    target_va: u64,
}

#[inline]
fn reads_nzcv(insn: A64Insn) -> bool {
    matches!(
        insn,
        A64Insn::BCond { .. }
            | A64Insn::CondSelect { .. }
            | A64Insn::CondCmp { .. }
            | A64Insn::Adc { .. }
            | A64Insn::Fcsel { .. }
            | A64Insn::Mrs { .. }
            | A64Insn::SimdExec(_)
            | A64Insn::Unknown(_)
    )
}

#[inline]
fn clobbers_nzcv_or_ends_block(insn: A64Insn) -> bool {
    matches!(
        insn,
        A64Insn::AddImm { set_flags: true, .. }
            | A64Insn::SubImm { set_flags: true, .. }
            | A64Insn::AddReg { set_flags: true, .. }
            | A64Insn::SubReg { set_flags: true, .. }
            | A64Insn::AddExt { set_flags: true, .. }
            | A64Insn::LogicImm { op: 3, .. }
            | A64Insn::LogicReg { op: 3, .. }
            | A64Insn::Fcmp { .. }
            | A64Insn::Bl { .. }
            | A64Insn::Blr { .. }
            | A64Insn::Ret { .. }
            | A64Insn::B { .. }
            | A64Insn::Br { .. }
            | A64Insn::Svc(_)
            | A64Insn::Brk(_)
            | A64Insn::Udf(_)
    )
}

/// Conservatively check whether NZCV could be read starting at instruction index `start_idx`.
fn nzcv_may_be_live(text_bytes: &[u8], insn_count: usize, start_idx: usize) -> bool {
    for k in 0..8 {
        let i = start_idx + k;
        if i >= insn_count {
            return false;
        }
        let off = i * 4;
        let w = u32::from_le_bytes([
            text_bytes[off],
            text_bytes[off + 1],
            text_bytes[off + 2],
            text_bytes[off + 3],
        ]);
        let insn = decode(w);
        if reads_nzcv(insn) {
            return true;
        }
        if clobbers_nzcv_or_ends_block(insn) {
            return false;
        }
    }
    true
}

#[inline]
fn sub_cond_to_x64_cc(cond: u8) -> Option<Cc> {
    Some(match cond {
        0 => Cc::E,
        1 => Cc::Ne,
        2 => Cc::Ae,
        3 => Cc::B,
        4 => Cc::S,
        5 => Cc::Ns,
        6 => Cc::O,
        7 => Cc::No,
        8 => Cc::A,
        9 => Cc::Be,
        10 => Cc::Ge,
        11 => Cc::L,
        12 => Cc::G,
        13 => Cc::Le,
        _ => return None,
    })
}

#[inline]
fn tst_cond_to_x64_cc(cond: u8) -> Option<Cc> {
    Some(match cond {
        0 => Cc::E,
        1 => Cc::Ne,
        4 => Cc::S,
        5 => Cc::Ns,
        _ => return None,
    })
}

#[inline]
fn add_cond_to_x64_cc(cond: u8) -> Option<Cc> {
    Some(match cond {
        0 => Cc::E,
        1 => Cc::Ne,
        2 => Cc::B,
        3 => Cc::Ae,
        4 => Cc::S,
        5 => Cc::Ns,
        6 => Cc::O,
        7 => Cc::No,
        10 => Cc::Ge,
        11 => Cc::L,
        12 => Cc::G,
        13 => Cc::Le,
        _ => return None,
    })
}

/// Mark every instruction index that is the target of an intra-section static branch so
/// peephole fusion never merges across a branch target boundary.
fn compute_branch_targets(text_bytes: &[u8], insn_count: usize) -> Vec<u64> {
    let mut bits = vec![0u64; insn_count.div_ceil(64)];
    let mut mark = |idx: i64| {
        if idx >= 0 && (idx as usize) < insn_count {
            let u = idx as usize;
            bits[u >> 6] |= 1u64 << (u & 63);
        }
    };
    for i in 0..insn_count {
        let off = i * 4;
        let w = u32::from_le_bytes([
            text_bytes[off],
            text_bytes[off + 1],
            text_bytes[off + 2],
            text_bytes[off + 3],
        ]);
        let top6 = w >> 26;
        if top6 == 0x05 || top6 == 0x25 {
            let mut imm = (w & 0x03ff_ffff) as i32;
            if (imm & 0x0200_0000) != 0 { imm |= !0x03ff_ffff; }
            mark(i as i64 + imm as i64);
        } else if (w & 0xff00_0010) == 0x5400_0000 {
            let mut imm = ((w >> 5) & 0x7ffff) as i32;
            if (imm & 0x40000) != 0 { imm |= !0x7ffff; }
            mark(i as i64 + imm as i64);
        } else if (w & 0x7e00_0000) == 0x3400_0000 {
            let mut imm = ((w >> 5) & 0x7ffff) as i32;
            if (imm & 0x40000) != 0 { imm |= !0x7ffff; }
            mark(i as i64 + imm as i64);
        } else if (w & 0x7e00_0000) == 0x3600_0000 {
            let mut imm = ((w >> 5) & 0x3fff) as i32;
            if (imm & 0x2000) != 0 { imm |= !0x3fff; }
            mark(i as i64 + imm as i64);
        }
    }
    bits
}

/// Translate an ARM64 `__TEXT,__text` byte slice into native x86_64 machine code.
///
/// - `text_va`: guest virtual address of the start of `text_bytes`.
/// - `image_base`: preferred guest image base (`__TEXT` vmaddr) so PC-relative addresses are slide-independent.
/// - `stub_targets`: map from `__TEXT,__stubs` guest VA -> flat import slot index in `.got.oma`.
pub fn translate_arm64_text(
    text_bytes: &[u8],
    text_va: u64,
    image_base: u64,
    stub_targets: &HashMap<u64, u32>,
) -> AotCodeOutput {
    let insn_count = text_bytes.len() / 4;
    let text_end_va = text_va.wrapping_add((insn_count as u64) * 4);
    let target_bits = compute_branch_targets(text_bytes, insn_count);
    let is_target = |i: usize| -> bool {
        i < insn_count && ((target_bits[i >> 6] >> (i & 63)) & 1) != 0
    };
    let mut asm = X64Emitter::with_capacity(insn_count.saturating_mul(12).max(256));
    let mut pc_map = Vec::<(u64, u32)>::with_capacity(insn_count);
    let mut pending = Vec::<PendingBranch>::with_capacity(insn_count / 6);
    let mut pending_slow_rets = Vec::<usize>::with_capacity(insn_count / 16);
    let mut stats = AotTranslationStats {
        total_insns: insn_count,
        ..Default::default()
    };

    let mut idx = 0usize;
    while idx < insn_count {
        let off = idx * 4;
        let word = u32::from_le_bytes([
            text_bytes[off],
            text_bytes[off + 1],
            text_bytes[off + 2],
            text_bytes[off + 3],
        ]);
        let guest_va = text_va + (off as u64);
        let native_off = asm.pos();
        pc_map.push((guest_va, native_off as u32));

        let insn = decode(word);
        if matches!(insn, A64Insn::Unknown(_)) {
            stats.unknown_insns += 1;
        } else {
            stats.decoded_insns += 1;
        }

        // Peephole fusion when the following instruction is not a branch target.
        if idx + 1 < insn_count && !is_target(idx + 1) {
            let off2 = (idx + 1) * 4;
            let word2 = u32::from_le_bytes([
                text_bytes[off2],
                text_bytes[off2 + 1],
                text_bytes[off2 + 2],
                text_bytes[off2 + 3],
            ]);
            let insn2 = decode(word2);

            // 1. Fuse `ADRP Xd, page` + `ADD Xd, Xd, #imm` -> single `lea + store` (~2.5x smaller)
            if let (
                A64Insn::Adrp { rd, imm: page_off },
                A64Insn::AddImm { is64: true, set_flags: false, rd: rd2, rn: rn2, imm: lo_off },
            ) = (insn, insn2)
            {
                if rd < 31 && rd2 == rd && rn2 == rd {
                    let page = (guest_va & !0xfff).wrapping_add(page_off as u64);
                    let full = page.wrapping_add(lo_off);
                    emit_guest_va(&mut asm, Reg::Rax, full, image_base);
                    store_xr(&mut asm, rd, Reg::Rax, true);
                    stats.decoded_insns += 1;
                    pc_map.push((guest_va + 4, asm.pos() as u32));
                    idx += 2;
                    continue;
                }
            }

            // 2. Fuse `CMP/CMN/TST` (`rd == 31, set_flags`) + `B.cc` directly to x86_64 `cmp/test + jcc`
            //    when NZCV is provably dead on both fallthrough and branch target (~6.7x smaller!).
            if let A64Insn::BCond { cond, imm: b_imm } = insn2 {
                if cond < 14 {
                    let b_va = guest_va + 4;
                    let b_target = b_va.wrapping_add(b_imm as u64);
                    let target_in_text = b_target >= text_va && b_target < text_end_va && ((b_target - text_va) & 3) == 0;
                    let target_live = if target_in_text {
                        nzcv_may_be_live(text_bytes, insn_count, ((b_target - text_va) >> 2) as usize)
                    } else {
                        true
                    };
                    if !target_live && !nzcv_may_be_live(text_bytes, insn_count, idx + 2) {
                        let fused_cc = match insn {
                            A64Insn::SubImm { is64, set_flags: true, rd: 31, rn, imm } => {
                                if let (Some(cc), Ok(i32_imm)) = (sub_cond_to_x64_cc(cond), i32::try_from(imm)) {
                                    load_xs(&mut asm, Reg::Rax, rn, is64);
                                    asm.cmp_ri(Reg::Rax, i32_imm, is64);
                                    Some(cc)
                                } else {
                                    None
                                }
                            }
                            A64Insn::SubReg { is64, set_flags: true, rd: 31, rn, rm, shift, amount } => {
                                if let Some(cc) = sub_cond_to_x64_cc(cond) {
                                    load_xr(&mut asm, Reg::Rax, rn, is64);
                                    load_xr(&mut asm, Reg::Rcx, rm, is64);
                                    apply_shift_imm(&mut asm, Reg::Rcx, shift, amount, is64);
                                    asm.cmp_rr(Reg::Rax, Reg::Rcx, is64);
                                    Some(cc)
                                } else {
                                    None
                                }
                            }
                            A64Insn::LogicImm { is64, op: 3, rd: 31, rn, imm } => {
                                if let Some(cc) = tst_cond_to_x64_cc(cond) {
                                    load_xr(&mut asm, Reg::Rax, rn, is64);
                                    asm.mov_ri64(Reg::Rcx, imm);
                                    asm.test_rr(Reg::Rax, Reg::Rcx, is64);
                                    Some(cc)
                                } else {
                                    None
                                }
                            }
                            A64Insn::LogicReg { is64, op: 3, invert: false, rd: 31, rn, rm, shift, amount } => {
                                if let Some(cc) = tst_cond_to_x64_cc(cond) {
                                    load_xr(&mut asm, Reg::Rax, rn, is64);
                                    load_xr(&mut asm, Reg::Rcx, rm, is64);
                                    apply_shift_imm(&mut asm, Reg::Rcx, shift, amount, is64);
                                    asm.test_rr(Reg::Rax, Reg::Rcx, is64);
                                    Some(cc)
                                } else {
                                    None
                                }
                            }
                            A64Insn::AddImm { is64, set_flags: true, rd: 31, rn, imm } => {
                                if let (Some(cc), Ok(i32_imm)) = (add_cond_to_x64_cc(cond), i32::try_from(imm)) {
                                    load_xs(&mut asm, Reg::Rax, rn, is64);
                                    asm.add_ri(Reg::Rax, i32_imm, is64);
                                    Some(cc)
                                } else {
                                    None
                                }
                            }
                            A64Insn::AddReg { is64, set_flags: true, rd: 31, rn, rm, shift, amount } => {
                                if let Some(cc) = add_cond_to_x64_cc(cond) {
                                    load_xr(&mut asm, Reg::Rax, rn, is64);
                                    load_xr(&mut asm, Reg::Rcx, rm, is64);
                                    apply_shift_imm(&mut asm, Reg::Rcx, shift, amount, is64);
                                    asm.add_rr(Reg::Rax, Reg::Rcx, is64);
                                    Some(cc)
                                } else {
                                    None
                                }
                            }
                            _ => None,
                        };
                        if let Some(cc) = fused_cc {
                            pc_map.push((b_va, asm.pos() as u32));
                            let patch = asm.jcc_rel32_placeholder(cc);
                            pending.push(PendingBranch { patch_off: patch, target_va: b_target });
                            stats.decoded_insns += 1;
                            idx += 2;
                            continue;
                        }
                    }
                }
            }
        }

        lower_insn(
            &mut asm,
            insn,
            word,
            guest_va,
            image_base,
            stub_targets,
            &mut pending,
            &mut pending_slow_rets,
            &mut stats,
        );
        idx += 1;
    }

    // Shared slow-return epilogue: expects target guest VA in `rsi`.
    // Resets host RSP to `host_base - 8`, exits cleanly on `AOT_EXIT_SENTINEL`, or dispatches
    // through `ibr_dispatch` (handling JIT/longjmp/exception/stack-switch returns cleanly).
    let slow_ret_off = asm.pos();
    asm.mov_rm(Reg::Rsp, Reg::R15, OFF_HOST_BASE);
    asm.sub_ri(Reg::Rsp, 8, true);
    asm.mov_ri64(Reg::Rdx, AOT_EXIT_SENTINEL);
    asm.cmp_rr(Reg::Rsi, Reg::Rdx, true);
    let not_exit = asm.jcc_rel32_placeholder(Cc::Ne);
    asm.ret();
    let dispatch_pos = asm.pos();
    asm.patch_rel32(not_exit, dispatch_pos);
    asm.mov_rr(Reg::Rdi, Reg::R15);
    asm.sub_ri(Reg::Rsp, 8, true);
    asm.call_m(Reg::R15, OFF_IBR_DISPATCH);
    asm.add_ri(Reg::Rsp, 8, true);
    asm.test_rr(Reg::Rax, Reg::Rax, true);
    let ret_done = asm.jcc_rel32_placeholder(Cc::E);
    asm.jmp_r(Reg::Rax);
    let end_slow = asm.pos();
    asm.patch_rel32(ret_done, end_slow);
    asm.ret();

    // Emit shared fallback trap/ibr tail if a branch leaves `__text`.
    let fallback_ibr_off = asm.pos();
    // Expects target guest VA in rsi; calls `ibr_dispatch(ctx: rdi=r15, target: rsi)` and jumps to result.
    asm.mov_rr(Reg::Rdi, Reg::R15);
    asm.sub_ri(Reg::Rsp, 8, true);
    asm.call_m(Reg::R15, OFF_IBR_DISPATCH);
    asm.add_ri(Reg::Rsp, 8, true);
    asm.test_rr(Reg::Rax, Reg::Rax, true);
    let zero_ret = asm.jcc_rel32_placeholder(Cc::E);
    asm.jmp_r(Reg::Rax);
    let ret_pos = asm.pos();
    asm.patch_rel32(zero_ret, ret_pos);
    emit_ret_reg(&mut asm, 30, &mut pending_slow_rets);

    for patch_off in pending_slow_rets {
        asm.patch_rel32(patch_off, slow_ret_off);
    }

    // Patch all static branches & calls (O(1) direct index into pc_map — no HashMap).
    for pb in pending {
        let target_off = if pb.target_va >= text_va && pb.target_va < text_end_va {
            let diff = pb.target_va - text_va;
            if (diff & 3) == 0 {
                pc_map.get((diff >> 2) as usize).map(|&(_, off)| off as usize)
            } else {
                None
            }
        } else {
            None
        };
        if let Some(target_off) = target_off {
            asm.patch_rel32(pb.patch_off, target_off);
            stats.direct_branches_patched += 1;
        } else {
            // Outside this code: look the target up when it is reached.
            let thunk = asm.pos();
            emit_guest_va(&mut asm, Reg::Rsi, pb.target_va, image_base);
            let to_lookup = asm.jmp_rel32_placeholder();
            asm.patch_rel32(to_lookup, fallback_ibr_off);
            asm.patch_rel32(pb.patch_off, thunk);
        }
    }

    stats.emitted_bytes = asm.pos();
    AotCodeOutput {
        native_text: asm.into_bytes(),
        pc_map,
        stats,
    }
}

/// The way in: `fn(ctx, native code)`. Keeps the registers a function must, and notes where the
/// stack was, for returns that do not match a call.
pub fn entry_trampoline() -> Vec<u8> {
    let mut asm = X64Emitter::with_capacity(96);
    let kept = [Reg::Rbx, Reg::Rbp, Reg::R12, Reg::R13, Reg::R14, Reg::R15];
    kept.iter().for_each(|&r| asm.push(r));
    asm.mov_rr(Reg::R15, Reg::Rdi);
    asm.mov_rm(Reg::R14, Reg::R15, OFF_GUEST_BASE);
    asm.mov_rm(Reg::Rax, Reg::R15, OFF_HOST_BASE);
    asm.push(Reg::Rax);
    asm.sub_ri(Reg::Rsp, 8, true);
    asm.mov_ri64(Reg::Rax, AOT_EXIT_SENTINEL);
    asm.mov_mr(Reg::R15, OFF_X + 30 * 8, Reg::Rax);
    asm.push(Reg::Rax);
    asm.mov_mr(Reg::R15, OFF_HOST_BASE, Reg::Rsp);
    asm.call_r(Reg::Rsi);
    asm.add_ri(Reg::Rsp, 16, true);
    asm.pop(Reg::Rax);
    asm.mov_mr(Reg::R15, OFF_HOST_BASE, Reg::Rax);
    kept.iter().rev().for_each(|&r| asm.pop(r));
    asm.ret();
    asm.into_bytes()
}

#[inline]
fn x_off(r: u8) -> i32 {
    OFF_X + (r as i32) * 8
}

#[inline]
fn v_off(r: u8) -> i32 {
    OFF_V + (r as i32) * 16
}

fn load_xr(asm: &mut X64Emitter, dst: Reg, r: u8, is64: bool) {
    if r == 31 {
        asm.xor32_rr(dst, dst);
    } else if is64 {
        asm.mov_rm(dst, Reg::R15, x_off(r));
    } else {
        asm.mov32_rm(dst, Reg::R15, x_off(r));
    }
}

fn load_xs(asm: &mut X64Emitter, dst: Reg, r: u8, is64: bool) {
    if is64 {
        asm.mov_rm(dst, Reg::R15, x_off(r));
    } else {
        asm.mov32_rm(dst, Reg::R15, x_off(r));
    }
}

fn store_xr(asm: &mut X64Emitter, r: u8, src: Reg, is64: bool) {
    if r == 31 {
        return;
    }
    if !is64 {
        asm.mov32_rr(src, src); // zero-extend 32-bit write into 64-bit register
    }
    asm.mov_mr(Reg::R15, x_off(r), src);
}

fn store_xs(asm: &mut X64Emitter, r: u8, src: Reg, is64: bool) {
    if !is64 {
        asm.mov32_rr(src, src);
    }
    asm.mov_mr(Reg::R15, x_off(r), src);
}

/// Capture x86_64 EFLAGS after an ADD/SUB/CMP/AND into ARM64 NZCV bits in `[r15 + OFF_NZCV]`.
/// Uses `r8..r11` as scratch (preserves `rax`). All `setcc` execute BEFORE any flag-clobbering op.
fn capture_nzcv(asm: &mut X64Emitter, invert_carry: bool, clear_cv: bool) {
    asm.mov32_ri(Reg::R8, 0);
    asm.mov32_ri(Reg::R9, 0);
    asm.setcc(Cc::S, Reg::R8); // N
    asm.setcc(Cc::E, Reg::R9); // Z
    if !clear_cv {
        asm.mov32_ri(Reg::R10, 0);
        asm.mov32_ri(Reg::R11, 0);
        asm.setcc(if invert_carry { Cc::Ae } else { Cc::B }, Reg::R10); // C
        asm.setcc(Cc::O, Reg::R11); // V
    }
    asm.shift_imm(4, Reg::R8, 31, true);
    asm.shift_imm(4, Reg::R9, 30, true);
    asm.or_rr(Reg::R8, Reg::R9, true);
    if !clear_cv {
        asm.shift_imm(4, Reg::R10, 29, true);
        asm.shift_imm(4, Reg::R11, 28, true);
        asm.or_rr(Reg::R8, Reg::R10, true);
        asm.or_rr(Reg::R8, Reg::R11, true);
    }
    asm.mov_mr(Reg::R15, OFF_NZCV, Reg::R8);
}

/// Test ARM64 condition `cond` against `[r15 + OFF_NZCV]`, setting x86_64 CF=1 if condition holds.
fn test_arm_cond_to_cf(asm: &mut X64Emitter, cond: u8) {
    let mask = cond_truth_mask(cond);
    asm.mov_rm(Reg::R8, Reg::R15, OFF_NZCV);
    asm.shift_imm(5, Reg::R8, 28, true); // r8 = nzcv >> 28 (0..15)
    asm.and_ri(Reg::R8, 0xf, true);
    asm.mov32_ri(Reg::R9, mask as u32);
    asm.bt_rr(Reg::R9, Reg::R8); // CF = (mask >> r8) & 1
}

/// Apply shift (`LSL`/`LSR`/`ASR`/`ROR`) to `reg` by constant `amount`.
fn apply_shift_imm(asm: &mut X64Emitter, reg: Reg, kind: ShiftKind, amount: u8, is64: bool) {
    let mask = if is64 { 63 } else { 31 };
    let amt = amount & mask;
    if amt == 0 {
        return;
    }
    let ext = match kind {
        ShiftKind::Lsl => 4,
        ShiftKind::Lsr => 5,
        ShiftKind::Asr => 7,
        ShiftKind::Ror => 1,
    };
    asm.shift_imm(ext, reg, amt, is64);
}

/// Apply ARM64 extended-register extension (`option` 0..7) and left shift (0..4) to `reg`.
fn apply_extend(asm: &mut X64Emitter, reg: Reg, option: u8, shift: u8) {
    match option {
        0 => asm.and_ri(reg, 0xff, true),               // UXTB
        1 => asm.and_ri(reg, 0xffff, true),             // UXTH
        2 => asm.mov32_rr(reg, reg),                    // UXTW
        3 => {}                                         // UXTX
        4 => {
            asm.shift_imm(4, reg, 56, true);
            asm.shift_imm(7, reg, 56, true);            // SXTB
        }
        5 => {
            asm.shift_imm(4, reg, 48, true);
            asm.shift_imm(7, reg, 48, true);            // SXTH
        }
        6 => asm.movsxd_rr(reg, reg),                   // SXTW
        _ => {}                                         // SXTX
    }
    if shift > 0 {
        asm.shift_imm(4, reg, shift & 7, true);
    }
}

/// Emit `dst = r14 + (target_va - image_base)` (slide-independent guest virtual address).
fn emit_guest_va(asm: &mut X64Emitter, dst: Reg, target_va: u64, image_base: u64) {
    let delta = target_va.wrapping_sub(image_base) as i64;
    if let Ok(d32) = i32::try_from(delta) {
        asm.lea(dst, Reg::R14, d32);
    } else {
        asm.mov_ri64(dst, delta as u64);
        asm.add_rr(dst, Reg::R14, true);
    }
}

/// Emit a compact RSB-checked ARM64 return to register `rn` (normally `x30`/LR).
/// Fast path checks whether `x[rn]` matches `[rsp + 8]` (pushed by `BL` / entry trampoline)
/// and executes `ret` in 4 instructions; mismatch jumps to the shared `slow_ret_off` stub so
/// tail calls after JIT/longjmp/exception/stack-switch (`arm64_nest::land`) return to `x[rn]`.
fn emit_ret_reg(asm: &mut X64Emitter, rn: u8, pending_slow_rets: &mut Vec<usize>) {
    load_xr(asm, Reg::Rsi, rn, true);
    asm.mov_rm(Reg::Rdx, Reg::Rsp, 8);
    asm.cmp_rr(Reg::Rsi, Reg::Rdx, true);
    let slow_ret = asm.jcc_rel32_placeholder(Cc::Ne);
    pending_slow_rets.push(slow_ret);
    asm.ret();
}

#[allow(clippy::too_many_arguments)]
fn lower_insn(
    asm: &mut X64Emitter,
    insn: A64Insn,
    word: u32,
    guest_va: u64,
    image_base: u64,
    stub_targets: &HashMap<u64, u32>,
    pending: &mut Vec<PendingBranch>,
    pending_slow_rets: &mut Vec<usize>,
    stats: &mut AotTranslationStats,
) {
    match insn {
        A64Insn::Nop | A64Insn::PacStrip => {}
        A64Insn::PacGa { rd, rn, rm } => {
            // Deterministic 32-bit authentication code in upper half of Xd (`(Xn ^ Xm_or_SP) << 32`).
            load_xr(asm, Reg::Rax, rn, true);
            load_xs(asm, Reg::Rcx, rm, true);
            asm.xor_rr(Reg::Rax, Reg::Rcx, true);
            asm.shift_imm(4, Reg::Rax, 32, true);
            store_xr(asm, rd, Reg::Rax, true);
        }
        A64Insn::Barrier => asm.mfence(),
        A64Insn::Clrex => {
            asm.mov_ri64(Reg::R9, NO_ADDRESS);
            asm.mov_mr(Reg::R15, OFF_EXCL_ADDR, Reg::R9);
        }
        A64Insn::Brk(_) => asm.ud2(),
        // An illegal instruction, as on a processor that does not have it.
        A64Insn::Udf(_) => asm.ud2(),
        A64Insn::Unknown(word) => call_simd_exec(asm, word),
        A64Insn::SimdExec(word) => call_simd_exec(asm, word),

        A64Insn::Svc(imm) => {
            emit_guest_va(asm, Reg::Rax, guest_va + 4, image_base);
            asm.mov_mr(Reg::R15, OFF_PC, Reg::Rax);
            asm.mov_rr(Reg::Rdi, Reg::R15);
            asm.mov32_ri(Reg::Rsi, imm as u32);
            asm.sub_ri(Reg::Rsp, 8, true);
            asm.call_m(Reg::R15, OFF_SVC_DISPATCH);
            asm.add_ri(Reg::Rsp, 8, true);
        }

        A64Insn::Mrs { rt, sysreg } => {
            match sysreg {
                // TPIDRRO_EL0 (op0=3, op1=3, CRn=13, CRm=0, op2=3 => 0x5e83)
                0x5e83 => asm.mov_rm(Reg::Rax, Reg::R15, OFF_TPIDRRO),
                // TPIDR_EL0 (0x5e82)
                0x5e82 => asm.mov_rm(Reg::Rax, Reg::R15, OFF_TPIDR),
                // NZCV (0x5a10)
                0x5a10 => asm.mov_rm(Reg::Rax, Reg::R15, OFF_NZCV),
                _ => asm.ud2(), // the decoder lets no other through
            }
            store_xr(asm, rt, Reg::Rax, true);
        }

        A64Insn::Msr { rt, sysreg } => {
            load_xr(asm, Reg::Rax, rt, true);
            match sysreg {
                0x5e82 => asm.mov_mr(Reg::R15, OFF_TPIDR, Reg::Rax),
                0x5a10 => asm.mov_mr(Reg::R15, OFF_NZCV, Reg::Rax),
                _ => {}
            }
        }

        A64Insn::Adr { rd, imm } => {
            let target = guest_va.wrapping_add(imm as u64);
            emit_guest_va(asm, Reg::Rax, target, image_base);
            store_xr(asm, rd, Reg::Rax, true);
        }

        A64Insn::Adrp { rd, imm } => {
            let page = (guest_va & !0xfff).wrapping_add(imm as u64);
            emit_guest_va(asm, Reg::Rax, page, image_base);
            store_xr(asm, rd, Reg::Rax, true);
        }

        // --- Branches & Calls ---
        A64Insn::B { imm } => {
            let target = guest_va.wrapping_add(imm as u64);
            if let Some(&import_idx) = stub_targets.get(&target) {
                // Tail call into external Darwin/ObjC/Swift ABI function
                stats.stub_calls_bound += 1;
                asm.mov_rr(Reg::Rdi, Reg::R15);
                asm.mov32_ri(Reg::Rsi, import_idx);
                asm.sub_ri(Reg::Rsp, 8, true);
                asm.call_m(Reg::R15, OFF_ABI_CALL);
                asm.add_ri(Reg::Rsp, 8, true);
                emit_ret_reg(asm, 30, pending_slow_rets);
            } else {
                let patch = asm.jmp_rel32_placeholder();
                pending.push(PendingBranch {
                    patch_off: patch,
                    target_va: target });
            }
        }

        A64Insn::Bl { imm } => {
            let target = guest_va.wrapping_add(imm as u64);
            let ret_va = guest_va + 4;
            emit_guest_va(asm, Reg::Rax, ret_va, image_base);
            asm.mov_mr(Reg::R15, x_off(30), Reg::Rax);

            if let Some(&import_idx) = stub_targets.get(&target) {
                stats.stub_calls_bound += 1;
                asm.mov_rr(Reg::Rdi, Reg::R15);
                asm.mov32_ri(Reg::Rsi, import_idx);
                asm.sub_ri(Reg::Rsp, 8, true);
                asm.call_m(Reg::R15, OFF_ABI_CALL);
                asm.add_ri(Reg::Rsp, 8, true);
            } else {
                // Push expected guest return PC (keeps host RSP 16-byte aligned before `call`)
                asm.push(Reg::Rax);
                let patch = asm.call_rel32_placeholder();
                pending.push(PendingBranch {
                    patch_off: patch,
                    target_va: target });
                asm.add_ri(Reg::Rsp, 8, true);
            }
        }

        A64Insn::BCond { cond, imm } => {
            let target = guest_va.wrapping_add(imm as u64);
            if cond == 14 || cond == 15 {
                let patch = asm.jmp_rel32_placeholder();
                pending.push(PendingBranch { patch_off: patch, target_va: target });
            } else {
                test_arm_cond_to_cf(asm, cond);
                let patch = asm.jcc_rel32_placeholder(Cc::B); // CF == 1
                pending.push(PendingBranch { patch_off: patch, target_va: target });
            }
        }

        A64Insn::Cbz { is64, rt, imm } => {
            let target = guest_va.wrapping_add(imm as u64);
            load_xr(asm, Reg::Rax, rt, is64);
            asm.test_rr(Reg::Rax, Reg::Rax, is64);
            let patch = asm.jcc_rel32_placeholder(Cc::E);
            pending.push(PendingBranch { patch_off: patch, target_va: target });
        }

        A64Insn::Cbnz { is64, rt, imm } => {
            let target = guest_va.wrapping_add(imm as u64);
            load_xr(asm, Reg::Rax, rt, is64);
            asm.test_rr(Reg::Rax, Reg::Rax, is64);
            let patch = asm.jcc_rel32_placeholder(Cc::Ne);
            pending.push(PendingBranch { patch_off: patch, target_va: target });
        }

        A64Insn::Tbz { rt, bit, imm } => {
            let target = guest_va.wrapping_add(imm as u64);
            load_xr(asm, Reg::Rax, rt, true);
            asm.bt_ri(Reg::Rax, bit & 63);
            let patch = asm.jcc_rel32_placeholder(Cc::Ae); // CF == 0
            pending.push(PendingBranch { patch_off: patch, target_va: target });
        }

        A64Insn::Tbnz { rt, bit, imm } => {
            let target = guest_va.wrapping_add(imm as u64);
            load_xr(asm, Reg::Rax, rt, true);
            asm.bt_ri(Reg::Rax, bit & 63);
            let patch = asm.jcc_rel32_placeholder(Cc::B); // CF == 1
            pending.push(PendingBranch { patch_off: patch, target_va: target });
        }

        A64Insn::Br { rn } => {
            load_xr(asm, Reg::Rsi, rn, true);
            asm.mov_rr(Reg::Rdi, Reg::R15);
            asm.sub_ri(Reg::Rsp, 8, true);
            asm.call_m(Reg::R15, OFF_IBR_DISPATCH);
            asm.add_ri(Reg::Rsp, 8, true);
            asm.test_rr(Reg::Rax, Reg::Rax, true);
            let done_jump = asm.jcc_rel32_placeholder(Cc::E);
            asm.jmp_r(Reg::Rax);
            let end = asm.pos();
            asm.patch_rel32(done_jump, end);
            emit_ret_reg(asm, 30, pending_slow_rets);
        }

        A64Insn::Blr { rn } => {
            let ret_va = guest_va + 4;
            load_xr(asm, Reg::Rsi, rn, true);
            emit_guest_va(asm, Reg::Rax, ret_va, image_base);
            asm.mov_mr(Reg::R15, x_off(30), Reg::Rax);
            asm.push(Reg::Rax); // expected guest return PC for callee's RSB-paired RET
            asm.mov_rr(Reg::Rdi, Reg::R15);
            // Note: RSP is 16n right after `push rax`, so `call_m` sees 16n -> callee gets 16n+8!
            asm.call_m(Reg::R15, OFF_IBR_DISPATCH);
            asm.test_rr(Reg::Rax, Reg::Rax, true);
            let skip_call = asm.jcc_rel32_placeholder(Cc::E);
            asm.call_r(Reg::Rax);
            let after = asm.pos();
            asm.patch_rel32(skip_call, after);
            asm.add_ri(Reg::Rsp, 8, true);
        }

        A64Insn::Ret { rn } => {
            emit_ret_reg(asm, rn, pending_slow_rets);
        }

        // --- Immediate ALU ---
        A64Insn::AddImm { is64, set_flags, rd, rn, imm } => {
            load_xs(asm, Reg::Rax, rn, is64);
            asm.mov_ri64(Reg::Rcx, imm);
            asm.add_rr(Reg::Rax, Reg::Rcx, is64);
            if set_flags {
                capture_nzcv(asm, false, false);
                store_xr(asm, rd, Reg::Rax, is64);
            } else {
                store_xs(asm, rd, Reg::Rax, is64);
            }
        }

        A64Insn::SubImm { is64, set_flags, rd, rn, imm } => {
            load_xs(asm, Reg::Rax, rn, is64);
            asm.mov_ri64(Reg::Rcx, imm);
            asm.sub_rr(Reg::Rax, Reg::Rcx, is64);
            if set_flags {
                capture_nzcv(asm, true, false);
                store_xr(asm, rd, Reg::Rax, is64);
            } else {
                store_xs(asm, rd, Reg::Rax, is64);
            }
        }

        A64Insn::LogicImm { is64, op, rd, rn, imm } => {
            load_xr(asm, Reg::Rax, rn, is64);
            asm.mov_ri64(Reg::Rcx, imm);
            match op {
                0 => asm.and_rr(Reg::Rax, Reg::Rcx, is64),
                1 => asm.or_rr(Reg::Rax, Reg::Rcx, is64),
                2 => asm.xor_rr(Reg::Rax, Reg::Rcx, is64),
                _ => {
                    asm.and_rr(Reg::Rax, Reg::Rcx, is64);
                    capture_nzcv(asm, false, true);
                }
            }
            if op == 3 {
                store_xr(asm, rd, Reg::Rax, is64);
            } else {
                store_xs(asm, rd, Reg::Rax, is64);
            }
        }

        A64Insn::MovWide { is64, op, rd, imm16, shift } => {
            let shifted = (imm16 as u64) << (shift as u32);
            match op {
                0 => {
                    // MOVN
                    let val = if is64 { !shifted } else { (!shifted) & 0xffff_ffff };
                    asm.mov_ri64(Reg::Rax, val);
                }
                2 => {
                    // MOVZ
                    asm.mov_ri64(Reg::Rax, shifted);
                }
                _ => {
                    // MOVK
                    load_xr(asm, Reg::Rax, rd, is64);
                    let mask = !(0xffffu64 << (shift as u32));
                    asm.mov_ri64(Reg::Rcx, mask);
                    asm.and_rr(Reg::Rax, Reg::Rcx, is64);
                    asm.mov_ri64(Reg::Rcx, shifted);
                    asm.or_rr(Reg::Rax, Reg::Rcx, is64);
                }
            }
            store_xr(asm, rd, Reg::Rax, is64);
        }

        A64Insn::Bitfield { is64, op, rd, rn, immr, imms } => {
            let bits = if is64 { 64u32 } else { 32u32 };
            load_xr(asm, Reg::Rax, rn, is64);
            if imms >= immr {
                // Extract/shift right: UBFX / SBFX / BFXIL
                let width = (imms - immr + 1) as u32;
                if op == 0 {
                    // SBFM: sign-extend bitfield
                    let lsh = bits - (imms as u32 + 1);
                    let rsh = bits - width;
                    if lsh > 0 {
                        asm.shift_imm(4, Reg::Rax, lsh as u8, is64);
                    }
                    if rsh > 0 {
                        asm.shift_imm(7, Reg::Rax, rsh as u8, is64);
                    }
                } else if op == 2 {
                    // UBFM: unsigned extract / LSR
                    if immr > 0 {
                        asm.shift_imm(5, Reg::Rax, immr, is64);
                    }
                    if width < bits {
                        let mask = (1u64 << width) - 1;
                        asm.mov_ri64(Reg::Rcx, mask);
                        asm.and_rr(Reg::Rax, Reg::Rcx, is64);
                    }
                } else {
                    // BFM (BFXIL)
                    if immr > 0 {
                        asm.shift_imm(5, Reg::Rax, immr, is64);
                    }
                    let mask = if width >= 64 { u64::MAX } else { (1u64 << width) - 1 };
                    asm.mov_ri64(Reg::Rcx, mask);
                    asm.and_rr(Reg::Rax, Reg::Rcx, is64);
                    load_xr(asm, Reg::Rdx, rd, is64);
                    asm.mov_ri64(Reg::Rcx, !mask);
                    asm.and_rr(Reg::Rdx, Reg::Rcx, is64);
                    asm.or_rr(Reg::Rax, Reg::Rdx, is64);
                }
            } else {
                // Left-shift / bitfield insert: LSL / UBFIZ / SBFIZ / BFI
                let lsb = bits.wrapping_sub((immr as u32) & (bits - 1)) & (bits - 1);
                let width = ((imms as u32) & (bits - 1)) + 1;
                let mask = if width >= 64 { u64::MAX } else { (1u64 << width) - 1 };
                if op == 2 {
                    // UBFIZ / LSL
                    asm.mov_ri64(Reg::Rcx, mask);
                    asm.and_rr(Reg::Rax, Reg::Rcx, is64);
                    if lsb > 0 {
                        asm.shift_imm(4, Reg::Rax, lsb as u8, is64);
                    }
                } else if op == 0 {
                    // SBFIZ
                    let top_sh = bits.saturating_sub(width);
                    if top_sh > 0 {
                        asm.shift_imm(4, Reg::Rax, top_sh as u8, is64);
                        let rsh = top_sh.saturating_sub(lsb);
                        if rsh > 0 {
                            asm.shift_imm(7, Reg::Rax, rsh as u8, is64);
                        }
                    }
                } else {
                    // BFI
                    asm.mov_ri64(Reg::Rcx, mask);
                    asm.and_rr(Reg::Rax, Reg::Rcx, is64);
                    if lsb > 0 {
                        asm.shift_imm(4, Reg::Rax, lsb as u8, is64);
                    }
                    load_xr(asm, Reg::Rdx, rd, is64);
                    asm.mov_ri64(Reg::Rcx, !(mask.wrapping_shl(lsb)));
                    asm.and_rr(Reg::Rdx, Reg::Rcx, is64);
                    asm.or_rr(Reg::Rax, Reg::Rdx, is64);
                }
            }
            store_xr(asm, rd, Reg::Rax, is64);
        }

        A64Insn::Extr { is64, rd, rn, rm, imms } => {
            let bits = if is64 { 64u8 } else { 32u8 };
            let sh = imms & (bits - 1);
            load_xr(asm, Reg::Rax, rm, is64);
            if sh > 0 {
                asm.shift_imm(5, Reg::Rax, sh, is64);
                load_xr(asm, Reg::Rcx, rn, is64);
                asm.shift_imm(4, Reg::Rcx, bits - sh, is64);
                asm.or_rr(Reg::Rax, Reg::Rcx, is64);
            }
            store_xr(asm, rd, Reg::Rax, is64);
        }

        // --- Register ALU ---
        A64Insn::AddReg { is64, set_flags, rd, rn, rm, shift, amount } => {
            load_xr(asm, Reg::Rax, rn, is64);
            load_xr(asm, Reg::Rcx, rm, is64);
            apply_shift_imm(asm, Reg::Rcx, shift, amount, is64);
            asm.add_rr(Reg::Rax, Reg::Rcx, is64);
            if set_flags {
                capture_nzcv(asm, false, false);
            }
            store_xr(asm, rd, Reg::Rax, is64);
        }

        A64Insn::SubReg { is64, set_flags, rd, rn, rm, shift, amount } => {
            load_xr(asm, Reg::Rax, rn, is64);
            load_xr(asm, Reg::Rcx, rm, is64);
            apply_shift_imm(asm, Reg::Rcx, shift, amount, is64);
            asm.sub_rr(Reg::Rax, Reg::Rcx, is64);
            if set_flags {
                capture_nzcv(asm, true, false);
            }
            store_xr(asm, rd, Reg::Rax, is64);
        }

        A64Insn::AddExt { is64, set_flags, sub, rd, rn, rm, option, shift } => {
            load_xs(asm, Reg::Rax, rn, is64);
            load_xr(asm, Reg::Rcx, rm, true);
            apply_extend(asm, Reg::Rcx, option, shift);
            if sub {
                asm.sub_rr(Reg::Rax, Reg::Rcx, is64);
                if set_flags {
                    capture_nzcv(asm, true, false);
                }
            } else {
                asm.add_rr(Reg::Rax, Reg::Rcx, is64);
                if set_flags {
                    capture_nzcv(asm, false, false);
                }
            }
            if set_flags {
                store_xr(asm, rd, Reg::Rax, is64);
            } else {
                store_xs(asm, rd, Reg::Rax, is64);
            }
        }

        A64Insn::LogicReg { is64, op, invert, rd, rn, rm, shift, amount } => {
            load_xr(asm, Reg::Rax, rn, is64);
            load_xr(asm, Reg::Rcx, rm, is64);
            apply_shift_imm(asm, Reg::Rcx, shift, amount, is64);
            if invert {
                asm.not_r(Reg::Rcx, is64);
            }
            match op {
                0 => asm.and_rr(Reg::Rax, Reg::Rcx, is64),
                1 => asm.or_rr(Reg::Rax, Reg::Rcx, is64),
                2 => asm.xor_rr(Reg::Rax, Reg::Rcx, is64),
                _ => {
                    asm.and_rr(Reg::Rax, Reg::Rcx, is64);
                    capture_nzcv(asm, false, true);
                }
            }
            store_xr(asm, rd, Reg::Rax, is64);
        }

        A64Insn::Adc { is64, set_flags, sub, rd, rn, rm } => {
            load_xr(asm, Reg::Rax, rn, is64);
            load_xr(asm, Reg::Rcx, rm, is64);
            // Put ARM64 C flag (bit 29) into x86_64 CF
            asm.mov_rm(Reg::Rdx, Reg::R15, OFF_NZCV);
            if sub {
                asm.not_r(Reg::Rdx, true); // ARM borrow = !C
            }
            asm.bt_ri(Reg::Rdx, 29);
            if sub {
                asm.sbb_rr(Reg::Rax, Reg::Rcx, is64);
                if set_flags {
                    capture_nzcv(asm, true, false);
                }
            } else {
                asm.adc_rr(Reg::Rax, Reg::Rcx, is64);
                if set_flags {
                    capture_nzcv(asm, false, false);
                }
            }
            store_xr(asm, rd, Reg::Rax, is64);
        }

        A64Insn::ShiftVar { is64, kind, rd, rn, rm } => {
            load_xr(asm, Reg::Rax, rn, is64);
            load_xr(asm, Reg::Rcx, rm, is64);
            let ext = match kind {
                ShiftKind::Lsl => 4,
                ShiftKind::Lsr => 5,
                ShiftKind::Asr => 7,
                ShiftKind::Ror => 1,
            };
            asm.shift_cl(ext, Reg::Rax, is64);
            store_xr(asm, rd, Reg::Rax, is64);
        }

        A64Insn::Madd { is64, sub, rd, rn, rm, ra } => {
            load_xr(asm, Reg::Rax, rn, is64);
            load_xr(asm, Reg::Rcx, rm, is64);
            asm.imul_rr(Reg::Rax, Reg::Rcx, is64);
            if ra != 31 || sub {
                load_xr(asm, Reg::Rdx, ra, is64);
                if sub {
                    asm.sub_rr(Reg::Rdx, Reg::Rax, is64);
                    asm.mov_rr(Reg::Rax, Reg::Rdx);
                } else {
                    asm.add_rr(Reg::Rax, Reg::Rdx, is64);
                }
            }
            store_xr(asm, rd, Reg::Rax, is64);
        }

        A64Insn::MulLong { signed, sub, rd, rn, rm, ra } => {
            load_xr(asm, Reg::Rax, rn, false);
            load_xr(asm, Reg::Rcx, rm, false);
            if signed {
                asm.movsxd_rr(Reg::Rax, Reg::Rax);
                asm.movsxd_rr(Reg::Rcx, Reg::Rcx);
            }
            asm.imul_rr(Reg::Rax, Reg::Rcx, true);
            if ra != 31 || sub {
                load_xr(asm, Reg::Rdx, ra, true);
                if sub {
                    asm.sub_rr(Reg::Rdx, Reg::Rax, true);
                    asm.mov_rr(Reg::Rax, Reg::Rdx);
                } else {
                    asm.add_rr(Reg::Rax, Reg::Rdx, true);
                }
            }
            store_xr(asm, rd, Reg::Rax, true);
        }

        A64Insn::MulHigh { signed, rd, rn, rm } => {
            load_xr(asm, Reg::Rax, rn, true);
            load_xr(asm, Reg::Rcx, rm, true);
            asm.mul_rax(Reg::Rcx, signed);
            store_xr(asm, rd, Reg::Rdx, true);
        }

        A64Insn::Div { is64, signed, rd, rn, rm } => {
            load_xr(asm, Reg::Rcx, rm, is64);
            asm.test_rr(Reg::Rcx, Reg::Rcx, is64);
            let div_zero = asm.jcc_rel32_placeholder(Cc::E);
            load_xr(asm, Reg::Rax, rn, is64);
            if signed {
                // Guard INT_MIN / -1 (ARM64 returns INT_MIN without trapping)
                asm.cmp_ri(Reg::Rcx, -1, is64);
                let not_neg1 = asm.jcc_rel32_placeholder(Cc::Ne);
                asm.neg_r(Reg::Rax, is64);
                let done_neg1 = asm.jmp_rel32_placeholder();
                let pos_not_neg1 = asm.pos();
                asm.patch_rel32(not_neg1, pos_not_neg1);
                if is64 { asm.cqo(); } else { asm.cdq(); }
                asm.div_rax(Reg::Rcx, is64, true);
                let after = asm.pos();
                asm.patch_rel32(done_neg1, after);
            } else {
                asm.xor32_rr(Reg::Rdx, Reg::Rdx);
                asm.div_rax(Reg::Rcx, is64, false);
            }
            let done = asm.jmp_rel32_placeholder();
            let zero_pos = asm.pos();
            asm.patch_rel32(div_zero, zero_pos);
            asm.xor32_rr(Reg::Rax, Reg::Rax);
            let end = asm.pos();
            asm.patch_rel32(done, end);
            store_xr(asm, rd, Reg::Rax, is64);
        }

        A64Insn::Unary { is64, op, rd, rn } => {
            load_xr(asm, Reg::Rax, rn, is64);
            match op {
                0 => {
                    // RBIT: reverse all 64 (or 32) bits via bswap + 3-stage SWAR bit swaps.
                    asm.bswap(Reg::Rax, is64);
                    for (mask, shift) in [
                        (0x0f0f_0f0f_0f0f_0f0fu64, 4u8),
                        (0x3333_3333_3333_3333u64, 2u8),
                        (0x5555_5555_5555_5555u64, 1u8),
                    ] {
                        asm.mov_rr(Reg::Rcx, Reg::Rax);
                        if is64 {
                            asm.mov_ri64(Reg::Rdx, mask);
                        } else {
                            asm.mov32_ri(Reg::Rdx, mask as u32);
                        }
                        asm.and_rr(Reg::Rax, Reg::Rdx, is64);
                        asm.shift_imm(4, Reg::Rax, shift, is64);
                        asm.shift_imm(5, Reg::Rcx, shift, is64);
                        asm.and_rr(Reg::Rcx, Reg::Rdx, is64);
                        asm.or_rr(Reg::Rax, Reg::Rcx, is64);
                    }
                }
                1 => {
                    // REV16: reverse bytes within each 16-bit halfword.
                    asm.mov_rr(Reg::Rcx, Reg::Rax);
                    if is64 {
                        asm.mov_ri64(Reg::Rdx, 0x00ff_00ff_00ff_00ff);
                    } else {
                        asm.mov32_ri(Reg::Rdx, 0x00ff_00ff);
                    }
                    asm.and_rr(Reg::Rax, Reg::Rdx, is64);
                    asm.shift_imm(4, Reg::Rax, 8, is64);
                    asm.shift_imm(5, Reg::Rcx, 8, is64);
                    asm.and_rr(Reg::Rcx, Reg::Rdx, is64);
                    asm.or_rr(Reg::Rax, Reg::Rcx, is64);
                }
                2 => {
                    // REV32: reverse bytes within each 32-bit word.
                    if is64 {
                        asm.bswap(Reg::Rax, true);
                        asm.shift_imm(1, Reg::Rax, 32, true); // ROR 32 restores word order
                    } else {
                        asm.bswap(Reg::Rax, false);
                    }
                }
                3 => asm.bswap(Reg::Rax, is64), // REV / REV64
                4 => {
                    // CLZ via BSR
                    asm.test_rr(Reg::Rax, Reg::Rax, is64);
                    let is_zero = asm.jcc_rel32_placeholder(Cc::E);
                    asm.bsr(Reg::Rcx, Reg::Rax, is64);
                    asm.mov32_ri(Reg::Rax, if is64 { 63 } else { 31 });
                    asm.sub_rr(Reg::Rax, Reg::Rcx, true);
                    let done = asm.jmp_rel32_placeholder();
                    let zpos = asm.pos();
                    asm.patch_rel32(is_zero, zpos);
                    asm.mov32_ri(Reg::Rax, if is64 { 64 } else { 32 });
                    let end = asm.pos();
                    asm.patch_rel32(done, end);
                }
                5 => {
                    // CLS: count leading sign bits = CLZ(x ^ (x >>s (N - 1))) - 1.
                    asm.mov_rr(Reg::Rcx, Reg::Rax);
                    asm.shift_imm(7, Reg::Rcx, if is64 { 63 } else { 31 }, is64);
                    asm.xor_rr(Reg::Rax, Reg::Rcx, is64);
                    asm.test_rr(Reg::Rax, Reg::Rax, is64);
                    let is_zero = asm.jcc_rel32_placeholder(Cc::E);
                    asm.bsr(Reg::Rcx, Reg::Rax, is64);
                    asm.mov32_ri(Reg::Rax, if is64 { 62 } else { 30 });
                    asm.sub_rr(Reg::Rax, Reg::Rcx, true);
                    let done = asm.jmp_rel32_placeholder();
                    let zpos = asm.pos();
                    asm.patch_rel32(is_zero, zpos);
                    asm.mov32_ri(Reg::Rax, if is64 { 63 } else { 31 });
                    let end = asm.pos();
                    asm.patch_rel32(done, end);
                }
                _ => {}
            }
            store_xr(asm, rd, Reg::Rax, is64);
        }

        A64Insn::CondSelect { is64, op, cond, rd, rn, rm } => {
            load_xr(asm, Reg::Rax, rn, is64);
            load_xr(asm, Reg::Rcx, rm, is64);
            match op {
                1 => asm.add_ri(Reg::Rcx, 1, is64),  // CSINC
                2 => asm.not_r(Reg::Rcx, is64),      // CSINV
                3 => asm.neg_r(Reg::Rcx, is64),      // CSNEG
                _ => {}                               // CSEL
            }
            test_arm_cond_to_cf(asm, cond);
            asm.cmovcc(Cc::Ae, Reg::Rax, Reg::Rcx); // if CF == 0 (cond false), pick rcx
            store_xr(asm, rd, Reg::Rax, is64);
        }

        A64Insn::CondCmp { is64, sub, is_imm, rn, rm_or_imm, cond, nzcv } => {
            test_arm_cond_to_cf(asm, cond);
            let cond_false = asm.jcc_rel32_placeholder(Cc::Ae);
            load_xr(asm, Reg::Rax, rn, is64);
            if is_imm {
                asm.mov32_ri(Reg::Rcx, rm_or_imm as u32);
            } else {
                load_xr(asm, Reg::Rcx, rm_or_imm, is64);
            }
            if sub {
                asm.sub_rr(Reg::Rax, Reg::Rcx, is64);
                capture_nzcv(asm, true, false);
            } else {
                asm.add_rr(Reg::Rax, Reg::Rcx, is64);
                capture_nzcv(asm, false, false);
            }
            let done = asm.jmp_rel32_placeholder();
            let fpos = asm.pos();
            asm.patch_rel32(cond_false, fpos);
            asm.mov32_ri(Reg::Rax, (nzcv as u32) << 28);
            asm.mov_mr(Reg::R15, OFF_NZCV, Reg::Rax);
            let end = asm.pos();
            asm.patch_rel32(done, end);
        }

        // --- Memory Loads & Stores ---
        A64Insn::LdrImm { width, mode, rt, rn, offset } => {
            load_xs(asm, Reg::Rdx, rn, true);
            if mode != AddrMode::PostIndex && offset != 0 {
                asm.add_ri(Reg::Rdx, offset as i32, true);
            }
            emit_mem_load(asm, Reg::Rax, Reg::Rdx, 0, width);
            if mode == AddrMode::PostIndex && offset != 0 {
                asm.add_ri(Reg::Rdx, offset as i32, true);
            }
            if mode != AddrMode::UnsignedOffset {
                store_xs(asm, rn, Reg::Rdx, true);
            }
            let is64 = matches!(width, MemWidth::X | MemWidth::Sb64 | MemWidth::Sh64 | MemWidth::Sw64);
            store_xr(asm, rt, Reg::Rax, is64);
        }

        A64Insn::StrImm { width, mode, rt, rn, offset } => {
            load_xs(asm, Reg::Rdx, rn, true);
            if mode != AddrMode::PostIndex && offset != 0 {
                asm.add_ri(Reg::Rdx, offset as i32, true);
            }
            load_xr(asm, Reg::Rax, rt, true);
            emit_mem_store(asm, Reg::Rdx, 0, Reg::Rax, width);
            if mode == AddrMode::PostIndex && offset != 0 {
                asm.add_ri(Reg::Rdx, offset as i32, true);
            }
            if mode != AddrMode::UnsignedOffset {
                store_xs(asm, rn, Reg::Rdx, true);
            }
        }

        A64Insn::LdrReg { width, rt, rn, rm, option, scale } => {
            load_xs(asm, Reg::Rdx, rn, true);
            load_xr(asm, Reg::Rcx, rm, true);
            apply_extend(asm, Reg::Rcx, option, scale);
            asm.add_rr(Reg::Rdx, Reg::Rcx, true);
            emit_mem_load(asm, Reg::Rax, Reg::Rdx, 0, width);
            let is64 = matches!(width, MemWidth::X | MemWidth::Sb64 | MemWidth::Sh64 | MemWidth::Sw64);
            store_xr(asm, rt, Reg::Rax, is64);
        }

        A64Insn::StrReg { width, rt, rn, rm, option, scale } => {
            load_xs(asm, Reg::Rdx, rn, true);
            load_xr(asm, Reg::Rcx, rm, true);
            apply_extend(asm, Reg::Rcx, option, scale);
            asm.add_rr(Reg::Rdx, Reg::Rcx, true);
            load_xr(asm, Reg::Rax, rt, true);
            emit_mem_store(asm, Reg::Rdx, 0, Reg::Rax, width);
        }

        A64Insn::LdrLit { is64, signed32, is_vec, size, rt, imm } => {
            let target = guest_va.wrapping_add(imm as u64);
            emit_guest_va(asm, Reg::Rdx, target, image_base);
            if is_vec {
                emit_vec_load(asm, rt, Reg::Rdx, 0, size);
            } else {
                let w = if is64 { MemWidth::X } else if signed32 { MemWidth::Sw64 } else { MemWidth::W };
                emit_mem_load(asm, Reg::Rax, Reg::Rdx, 0, w);
                store_xr(asm, rt, Reg::Rax, is64 || signed32);
            }
        }

        A64Insn::Ldp { is64, signed_w, mode, rt, rt2, rn, offset } => {
            load_xs(asm, Reg::Rdx, rn, true);
            if mode != AddrMode::PostIndex && offset != 0 {
                asm.add_ri(Reg::Rdx, offset as i32, true);
            }
            let w = if is64 { MemWidth::X } else if signed_w { MemWidth::Sw64 } else { MemWidth::W };
            let stride = if is64 { 8 } else { 4 };
            emit_mem_load(asm, Reg::Rax, Reg::Rdx, 0, w);
            emit_mem_load(asm, Reg::Rcx, Reg::Rdx, stride, w);
            if mode == AddrMode::PostIndex && offset != 0 {
                asm.add_ri(Reg::Rdx, offset as i32, true);
            }
            if mode != AddrMode::UnsignedOffset {
                store_xs(asm, rn, Reg::Rdx, true);
            }
            store_xr(asm, rt, Reg::Rax, is64 || signed_w);
            store_xr(asm, rt2, Reg::Rcx, is64 || signed_w);
        }

        A64Insn::Stp { is64, mode, rt, rt2, rn, offset } => {
            load_xs(asm, Reg::Rdx, rn, true);
            if mode != AddrMode::PostIndex && offset != 0 {
                asm.add_ri(Reg::Rdx, offset as i32, true);
            }
            let w = if is64 { MemWidth::X } else { MemWidth::W };
            let stride = if is64 { 8 } else { 4 };
            load_xr(asm, Reg::Rax, rt, is64);
            load_xr(asm, Reg::Rcx, rt2, is64);
            emit_mem_store(asm, Reg::Rdx, 0, Reg::Rax, w);
            emit_mem_store(asm, Reg::Rdx, stride, Reg::Rcx, w);
            if mode == AddrMode::PostIndex && offset != 0 {
                asm.add_ri(Reg::Rdx, offset as i32, true);
            }
            if mode != AddrMode::UnsignedOffset {
                store_xs(asm, rn, Reg::Rdx, true);
            }
        }

        A64Insn::Ldxr { is64, rt, rn } => {
            load_xs(asm, Reg::Rdx, rn, true);
            if is64 {
                asm.mov_rm(Reg::Rax, Reg::Rdx, 0);
            } else {
                asm.mov32_rm(Reg::Rax, Reg::Rdx, 0);
            }
            asm.mov_mr(Reg::R15, OFF_EXCL_ADDR, Reg::Rdx);
            asm.mov_mr(Reg::R15, OFF_EXCL_VAL, Reg::Rax);
            store_xr(asm, rt, Reg::Rax, is64);
        }

        A64Insn::Stxr { is64, rs, rt, rn } => {
            load_xs(asm, Reg::Rdx, rn, true);
            let lost = still_exclusive(asm, Reg::Rdx);
            asm.mov_rm(Reg::Rax, Reg::R15, OFF_EXCL_VAL);
            load_xr(asm, Reg::Rcx, rt, is64);
            asm.lock_cmpxchg(Reg::Rdx, 0, Reg::Rcx, is64);
            store_failed(asm, rs, lost);
        }

        A64Insn::LoadAcquire { width, rt, rn } => {
            load_xs(asm, Reg::Rdx, rn, true);
            emit_mem_load(asm, Reg::Rax, Reg::Rdx, 0, width);
            asm.lfence();
            store_xr(asm, rt, Reg::Rax, matches!(width, MemWidth::X));
        }

        A64Insn::StoreRelease { width, rt, rn, offset } => {
            load_xs(asm, Reg::Rdx, rn, true);
            load_xr(asm, Reg::Rax, rt, true);
            emit_mem_store(asm, Reg::Rdx, offset as i32, Reg::Rax, width);
            // Stores already keep their order. A later load-acquire must not pass this one.
            asm.mfence();
        }

        A64Insn::LdxrSmall { width, rt, rn } => {
            load_xs(asm, Reg::Rdx, rn, true);
            emit_mem_load(asm, Reg::Rax, Reg::Rdx, 0, small_width(width));
            asm.mov_mr(Reg::R15, OFF_EXCL_ADDR, Reg::Rdx);
            asm.mov_mr(Reg::R15, OFF_EXCL_VAL, Reg::Rax);
            store_xr(asm, rt, Reg::Rax, false);
        }

        A64Insn::StxrSmall { width, rs, rt, rn } => {
            load_xs(asm, Reg::Rdx, rn, true);
            let lost = still_exclusive(asm, Reg::Rdx);
            asm.mov_rm(Reg::Rax, Reg::R15, OFF_EXCL_VAL);
            load_xr(asm, Reg::Rcx, rt, false);
            asm.lock_cmpxchg_n(Reg::Rdx, Reg::Rcx, width);
            store_failed(asm, rs, lost);
        }

        A64Insn::Ldxp { is64, rt, rt2, rn } => {
            load_xs(asm, Reg::Rdx, rn, true);
            let (w, second) = if is64 { (MemWidth::X, 8) } else { (MemWidth::W, 4) };
            emit_mem_load(asm, Reg::Rax, Reg::Rdx, 0, w);
            emit_mem_load(asm, Reg::Rcx, Reg::Rdx, second, w);
            asm.mov_mr(Reg::R15, OFF_EXCL_ADDR, Reg::Rdx);
            asm.mov_mr(Reg::R15, OFF_EXCL_VAL, Reg::Rax);
            asm.mov_mr(Reg::R15, OFF_EXCL_VAL2, Reg::Rcx);
            store_xr(asm, rt, Reg::Rax, is64);
            store_xr(asm, rt2, Reg::Rcx, is64);
        }

        A64Insn::Stxp { is64, rs, rt, rt2, rn } => {
            load_xs(asm, Reg::R8, rn, true);
            let lost = still_exclusive(asm, Reg::R8);
            asm.mov_rm(Reg::Rax, Reg::R15, OFF_EXCL_VAL);
            asm.mov_rm(Reg::Rdx, Reg::R15, OFF_EXCL_VAL2);
            swap_pair(asm, is64, rt, rt2);
            store_failed(asm, rs, lost);
        }

        A64Insn::Casp { is64, rs, rt, rn } => {
            load_xs(asm, Reg::R8, rn, true);
            load_xr(asm, Reg::Rax, rs, is64);
            load_xr(asm, Reg::Rdx, rs + 1, is64);
            swap_pair(asm, is64, rt, rt + 1);
            if !is64 {
                asm.mov_rr(Reg::Rdx, Reg::Rax);
                asm.shift_imm(5, Reg::Rdx, 32, true);
            }
            store_xr(asm, rs, Reg::Rax, is64);
            store_xr(asm, rs + 1, Reg::Rdx, is64);
        }

        A64Insn::LseAtomic { width, op, rs, rt, rn } => {
            load_xs(asm, Reg::Rdx, rn, true);
            if width >= 4 {
                let is64 = width == 8;
                match op {
                    AtomicOp::Add => {
                        load_xr(asm, Reg::Rcx, rs, is64);
                        asm.lock_xadd(Reg::Rdx, 0, Reg::Rcx, is64);
                        store_xr(asm, rt, Reg::Rcx, is64);
                    }
                    AtomicOp::Swp => {
                        load_xr(asm, Reg::Rcx, rs, is64);
                        asm.xchg_mr(Reg::Rdx, 0, Reg::Rcx, is64);
                        store_xr(asm, rt, Reg::Rcx, is64);
                    }
                    AtomicOp::Cas => {
                        load_xr(asm, Reg::Rax, rs, is64);
                        load_xr(asm, Reg::Rcx, rt, is64);
                        asm.lock_cmpxchg(Reg::Rdx, 0, Reg::Rcx, is64);
                        store_xr(asm, rs, Reg::Rax, is64);
                    }
                    _ => atomic_loop(asm, width, op, rs, rt),
                }
            } else if op == AtomicOp::Cas {
                load_xr(asm, Reg::Rax, rs, false);
                asm.and_ri(Reg::Rax, if width == 1 { 0xff } else { 0xffff }, false);
                load_xr(asm, Reg::Rcx, rt, false);
                asm.lock_cmpxchg_n(Reg::Rdx, Reg::Rcx, width);
                store_xr(asm, rs, Reg::Rax, false);
            } else {
                atomic_loop(asm, width, op, rs, rt);
            }
        }

        // --- Scalar FP ---
        A64Insn::FmovReg { is64, rd, rn } => {
            if is64 {
                asm.mov_rm(Reg::Rax, Reg::R15, v_off(rn));
                asm.mov_mr(Reg::R15, v_off(rd), Reg::Rax);
            } else {
                asm.mov32_rm(Reg::Rax, Reg::R15, v_off(rn));
                asm.mov_mr(Reg::R15, v_off(rd), Reg::Rax);
            }
            asm.xor32_rr(Reg::Rcx, Reg::Rcx);
            asm.mov_mr(Reg::R15, v_off(rd) + 8, Reg::Rcx);
        }

        A64Insn::FmovGp { is64, to_fp, rd, rn } => {
            if to_fp {
                load_xr(asm, Reg::Rax, rn, is64);
                asm.mov_mr(Reg::R15, v_off(rd), Reg::Rax);
                asm.xor32_rr(Reg::Rcx, Reg::Rcx);
                asm.mov_mr(Reg::R15, v_off(rd) + 8, Reg::Rcx);
            } else {
                if is64 {
                    asm.mov_rm(Reg::Rax, Reg::R15, v_off(rn));
                } else {
                    asm.mov32_rm(Reg::Rax, Reg::R15, v_off(rn));
                }
                store_xr(asm, rd, Reg::Rax, is64);
            }
        }

        A64Insn::FpArith { is64, op, rd, rn, rm } => {
            let prefix = if is64 { Some(0xf2) } else { Some(0xf3) };
            let opcode = match op {
                0 => 0x59, // MUL
                1 => 0x5e, // DIV
                2 => 0x58, // ADD
                _ => 0x5c, // SUB
            };
            if is64 {
                asm.movsd_load(Xmm::Xmm0, Reg::R15, v_off(rn));
                asm.movsd_load(Xmm::Xmm1, Reg::R15, v_off(rm));
            } else {
                asm.movss_load(Xmm::Xmm0, Reg::R15, v_off(rn));
                asm.movss_load(Xmm::Xmm1, Reg::R15, v_off(rm));
            }
            asm.sse_binop(prefix, opcode, Xmm::Xmm0, Xmm::Xmm1);
            store_unless_nan(asm, word, rd, Xmm::Xmm0, is64);
        }

        A64Insn::FpUnary { is64, op, rd, rn } => match op {
            0 => {
                // FABS
                if is64 {
                    asm.mov_rm(Reg::Rax, Reg::R15, v_off(rn));
                    asm.mov_ri64(Reg::Rcx, 0x7fff_ffff_ffff_ffff);
                    asm.and_rr(Reg::Rax, Reg::Rcx, true);
                } else {
                    asm.mov32_rm(Reg::Rax, Reg::R15, v_off(rn));
                    asm.and_ri(Reg::Rax, 0x7fff_ffff, false);
                }
                asm.mov_mr(Reg::R15, v_off(rd), Reg::Rax);
                asm.xor32_rr(Reg::Rcx, Reg::Rcx);
                asm.mov_mr(Reg::R15, v_off(rd) + 8, Reg::Rcx);
            }
            1 => {
                // FNEG
                if is64 {
                    asm.mov_rm(Reg::Rax, Reg::R15, v_off(rn));
                    asm.mov_ri64(Reg::Rcx, 0x8000_0000_0000_0000);
                    asm.xor_rr(Reg::Rax, Reg::Rcx, true);
                } else {
                    asm.mov32_rm(Reg::Rax, Reg::R15, v_off(rn));
                    asm.mov32_ri(Reg::Rcx, 0x8000_0000);
                    asm.xor_rr(Reg::Rax, Reg::Rcx, false);
                }
                asm.mov_mr(Reg::R15, v_off(rd), Reg::Rax);
                asm.xor32_rr(Reg::Rcx, Reg::Rcx);
                asm.mov_mr(Reg::R15, v_off(rd) + 8, Reg::Rcx);
            }
            2 => {
                // FSQRT
                if is64 {
                    asm.movsd_load(Xmm::Xmm0, Reg::R15, v_off(rn));
                    asm.sse_binop(Some(0xf2), 0x51, Xmm::Xmm0, Xmm::Xmm0);
                } else {
                    asm.movss_load(Xmm::Xmm0, Reg::R15, v_off(rn));
                    asm.sse_binop(Some(0xf3), 0x51, Xmm::Xmm0, Xmm::Xmm0);
                }
                store_unless_nan(asm, word, rd, Xmm::Xmm0, is64);
            }
            3 => {
                // FCVT D, S (cvtss2sd)
                asm.movss_load(Xmm::Xmm0, Reg::R15, v_off(rn));
                asm.sse_binop(Some(0xf3), 0x5a, Xmm::Xmm0, Xmm::Xmm0);
                store_scalar_fp(asm, rd, Xmm::Xmm0, true);
            }
            _ => {
                // FCVT S, D (cvtsd2ss)
                asm.movsd_load(Xmm::Xmm0, Reg::R15, v_off(rn));
                asm.sse_binop(Some(0xf2), 0x5a, Xmm::Xmm0, Xmm::Xmm0);
                store_scalar_fp(asm, rd, Xmm::Xmm0, false);
            }
        },

        A64Insn::FpMadd { is64, neg, sub, rd, rn, rm, ra } => {
            if !std::arch::is_x86_feature_detected!("fma") {
                call_simd_exec(asm, word);
                return;
            }
            for (x, r) in [(Xmm::Xmm0, rn), (Xmm::Xmm1, rm), (Xmm::Xmm2, ra)] {
                if is64 { asm.movsd_load(x, Reg::R15, v_off(r)) } else { asm.movss_load(x, Reg::R15, v_off(r)) }
            }
            // vf[n]m{add,sub}231 xmm2, xmm0, xmm1
            let op = match (neg, sub) {
                (false, false) => 0xb9,
                (false, true) => 0xbd,
                (true, false) => 0xbf,
                (true, true) => 0xbb,
            };
            asm.emit_slice(&[0xc4, 0xe2, if is64 { 0xf9 } else { 0x79 }, op, 0xd1]);
            store_unless_nan(asm, word, rd, Xmm::Xmm2, is64);
        }

        A64Insn::Fcmp { is64, zero, rn, rm } => {
            if is64 {
                asm.movsd_load(Xmm::Xmm0, Reg::R15, v_off(rn));
                if zero {
                    asm.sse_binop(Some(0x66), 0xef, Xmm::Xmm1, Xmm::Xmm1); // pxor xmm1, xmm1
                } else {
                    asm.movsd_load(Xmm::Xmm1, Reg::R15, v_off(rm));
                }
                asm.ucomisd(Xmm::Xmm0, Xmm::Xmm1);
            } else {
                asm.movss_load(Xmm::Xmm0, Reg::R15, v_off(rn));
                if zero {
                    asm.sse_binop(Some(0x66), 0xef, Xmm::Xmm1, Xmm::Xmm1);
                } else {
                    asm.movss_load(Xmm::Xmm1, Reg::R15, v_off(rm));
                }
                asm.ucomiss(Xmm::Xmm0, Xmm::Xmm1);
            }
            // Translate x86 UCOMISD (ZF, PF, CF) -> ARM64 NZCV:
            // NaN (PF=1): C=1,V=1 (0x3<<28); EQ (ZF=1): Z=1,C=1 (0x6<<28); LT (CF=1): N=1 (0x8<<28); GT: C=1 (0x2<<28)
            asm.mov32_ri(Reg::R8, 0x2000_0000); // GT default: C=1
            let not_lt = asm.jcc_rel32_placeholder(Cc::Ae);
            asm.mov32_ri(Reg::R8, 0x8000_0000); // LT: N=1
            let p1 = asm.pos();
            asm.patch_rel32(not_lt, p1);
            let not_eq = asm.jcc_rel32_placeholder(Cc::Ne);
            asm.mov32_ri(Reg::R8, 0x6000_0000); // EQ: Z=1, C=1
            let p2 = asm.pos();
            asm.patch_rel32(not_eq, p2);
            let not_nan = asm.jcc_rel32_placeholder(Cc::Np);
            asm.mov32_ri(Reg::R8, 0x3000_0000); // Unordered/NaN: C=1, V=1
            let p3 = asm.pos();
            asm.patch_rel32(not_nan, p3);
            asm.mov_mr(Reg::R15, OFF_NZCV, Reg::R8);
        }

        A64Insn::Fcsel { is64, cond, rd, rn, rm } => {
            if is64 {
                asm.mov_rm(Reg::Rax, Reg::R15, v_off(rn));
                asm.mov_rm(Reg::Rcx, Reg::R15, v_off(rm));
            } else {
                asm.mov32_rm(Reg::Rax, Reg::R15, v_off(rn));
                asm.mov32_rm(Reg::Rcx, Reg::R15, v_off(rm));
            }
            test_arm_cond_to_cf(asm, cond);
            asm.cmovcc(Cc::Ae, Reg::Rax, Reg::Rcx);
            asm.mov_mr(Reg::R15, v_off(rd), Reg::Rax);
            asm.xor32_rr(Reg::Rcx, Reg::Rcx);
            asm.mov_mr(Reg::R15, v_off(rd) + 8, Reg::Rcx);
        }

        A64Insn::FpToInt { fp64, int64, unsigned, rd, rn } => {
            // The processor's own conversion, unless the number does not fit in what it makes.
            let wide = int64 || unsigned;
            if fp64 {
                asm.movsd_load(Xmm::Xmm0, Reg::R15, v_off(rn));
                asm.cvttsd2si(Reg::Rax, Xmm::Xmm0, wide);
            } else {
                asm.movss_load(Xmm::Xmm0, Reg::R15, v_off(rn));
                asm.cvttss2si(Reg::Rax, Xmm::Xmm0, wide);
            }
            let too_large = match (int64, unsigned) {
                (true, true) => {
                    asm.test_rr(Reg::Rax, Reg::Rax, true);
                    asm.jcc_rel32_placeholder(Cc::S)
                }
                (false, true) => {
                    asm.mov_rr(Reg::Rcx, Reg::Rax);
                    asm.shift_imm(5, Reg::Rcx, 32, true);
                    asm.jcc_rel32_placeholder(Cc::Ne)
                }
                (true, false) => {
                    asm.mov_ri64(Reg::Rcx, 1 << 63);
                    asm.cmp_rr(Reg::Rax, Reg::Rcx, true);
                    asm.jcc_rel32_placeholder(Cc::E)
                }
                (false, false) => {
                    asm.cmp_ri(Reg::Rax, i32::MIN, false);
                    asm.jcc_rel32_placeholder(Cc::E)
                }
            };
            store_xr(asm, rd, Reg::Rax, int64);
            or_simd_exec(asm, word, too_large);
        }

        A64Insn::IntToFp { fp64, int64, unsigned, rd, rn } => {
            load_xr(asm, Reg::Rax, rn, int64);
            let too_large = (int64 && unsigned).then(|| {
                asm.test_rr(Reg::Rax, Reg::Rax, true);
                asm.jcc_rel32_placeholder(Cc::S)
            });
            let wide = int64 || unsigned;
            // The conversion leaves the rest of the register as it was.
            asm.sse_binop(Some(0x66), 0xef, Xmm::Xmm0, Xmm::Xmm0);
            if fp64 {
                asm.cvtsi2sd(Xmm::Xmm0, Reg::Rax, wide);
            } else {
                asm.cvtsi2ss(Xmm::Xmm0, Reg::Rax, wide);
            }
            store_scalar_fp(asm, rd, Xmm::Xmm0, fp64);
            if let Some(too_large) = too_large {
                or_simd_exec(asm, word, too_large);
            }
        }

        // --- Vector / NEON ---
        A64Insn::LdrVec { bytes, mode, vt, rn, offset } => {
            load_xs(asm, Reg::Rdx, rn, true);
            if mode != AddrMode::PostIndex && offset != 0 {
                asm.add_ri(Reg::Rdx, offset as i32, true);
            }
            emit_vec_load(asm, vt, Reg::Rdx, 0, bytes);
            if mode == AddrMode::PostIndex && offset != 0 {
                asm.add_ri(Reg::Rdx, offset as i32, true);
            }
            if mode != AddrMode::UnsignedOffset {
                store_xs(asm, rn, Reg::Rdx, true);
            }
        }

        A64Insn::StrVec { bytes, mode, vt, rn, offset } => {
            load_xs(asm, Reg::Rdx, rn, true);
            if mode != AddrMode::PostIndex && offset != 0 {
                asm.add_ri(Reg::Rdx, offset as i32, true);
            }
            emit_vec_store(asm, Reg::Rdx, 0, vt, bytes);
            if mode == AddrMode::PostIndex && offset != 0 {
                asm.add_ri(Reg::Rdx, offset as i32, true);
            }
            if mode != AddrMode::UnsignedOffset {
                store_xs(asm, rn, Reg::Rdx, true);
            }
        }

        A64Insn::LdrVecReg { bytes, vt, rn, rm, option, scale } => {
            load_xs(asm, Reg::Rdx, rn, true);
            load_xr(asm, Reg::Rcx, rm, true);
            apply_extend(asm, Reg::Rcx, option, scale);
            asm.add_rr(Reg::Rdx, Reg::Rcx, true);
            emit_vec_load(asm, vt, Reg::Rdx, 0, bytes);
        }

        A64Insn::StrVecReg { bytes, vt, rn, rm, option, scale } => {
            load_xs(asm, Reg::Rdx, rn, true);
            load_xr(asm, Reg::Rcx, rm, true);
            apply_extend(asm, Reg::Rcx, option, scale);
            asm.add_rr(Reg::Rdx, Reg::Rcx, true);
            emit_vec_store(asm, Reg::Rdx, 0, vt, bytes);
        }

        A64Insn::VecMovi { vd, lo, hi } => {
            asm.mov_ri64(Reg::Rax, lo);
            asm.mov_mr(Reg::R15, v_off(vd), Reg::Rax);
            if hi == lo {
                asm.mov_mr(Reg::R15, v_off(vd) + 8, Reg::Rax);
            } else {
                asm.mov_ri64(Reg::Rcx, hi);
                asm.mov_mr(Reg::R15, v_off(vd) + 8, Reg::Rcx);
            }
        }

        A64Insn::LdpVec { bytes, mode, vt, vt2, rn, offset } => {
            load_xs(asm, Reg::Rdx, rn, true);
            if mode != AddrMode::PostIndex && offset != 0 {
                asm.add_ri(Reg::Rdx, offset as i32, true);
            }
            emit_vec_load(asm, vt, Reg::Rdx, 0, bytes);
            emit_vec_load(asm, vt2, Reg::Rdx, bytes as i32, bytes);
            if mode == AddrMode::PostIndex && offset != 0 {
                asm.add_ri(Reg::Rdx, offset as i32, true);
            }
            if mode != AddrMode::UnsignedOffset {
                store_xs(asm, rn, Reg::Rdx, true);
            }
        }

        A64Insn::StpVec { bytes, mode, vt, vt2, rn, offset } => {
            load_xs(asm, Reg::Rdx, rn, true);
            if mode != AddrMode::PostIndex && offset != 0 {
                asm.add_ri(Reg::Rdx, offset as i32, true);
            }
            emit_vec_store(asm, Reg::Rdx, 0, vt, bytes);
            emit_vec_store(asm, Reg::Rdx, bytes as i32, vt2, bytes);
            if mode == AddrMode::PostIndex && offset != 0 {
                asm.add_ri(Reg::Rdx, offset as i32, true);
            }
            if mode != AddrMode::UnsignedOffset {
                store_xs(asm, rn, Reg::Rdx, true);
            }
        }

        A64Insn::VecOp { q, size, op, vd, vn, vm } => {
            asm.movdqu_load(Xmm::Xmm0, Reg::R15, v_off(vn));
            asm.movdqu_load(Xmm::Xmm1, Reg::R15, v_off(vm));
            match op {
                VecArith::Add => {
                    let opcode = match size { 0 => 0xfc, 1 => 0xfd, 2 => 0xfe, _ => 0xd4 };
                    asm.sse_binop(Some(0x66), opcode, Xmm::Xmm0, Xmm::Xmm1);
                }
                VecArith::Sub => {
                    let opcode = match size { 0 => 0xf8, 1 => 0xf9, 2 => 0xfa, _ => 0xfb };
                    asm.sse_binop(Some(0x66), opcode, Xmm::Xmm0, Xmm::Xmm1);
                }
                VecArith::Mul => {
                    if size == 2 {
                        asm.sse41_binop(0x40, Xmm::Xmm0, Xmm::Xmm1); // pmulld
                    } else {
                        asm.sse_binop(Some(0x66), 0xd5, Xmm::Xmm0, Xmm::Xmm1); // pmullw
                    }
                }
                VecArith::And => asm.sse_binop(Some(0x66), 0xdb, Xmm::Xmm0, Xmm::Xmm1),
                VecArith::Orr => asm.sse_binop(Some(0x66), 0xeb, Xmm::Xmm0, Xmm::Xmm1),
                VecArith::Eor => asm.sse_binop(Some(0x66), 0xef, Xmm::Xmm0, Xmm::Xmm1),
                VecArith::Bic => {
                    asm.sse_binop(Some(0x66), 0xdf, Xmm::Xmm1, Xmm::Xmm0); // pandn xmm1, xmm0
                    asm.sse_binop(Some(0x66), 0x6f, Xmm::Xmm0, Xmm::Xmm1); // movdqa xmm0, xmm1
                }
                VecArith::Fadd => {
                    let p = if (size & 1) != 0 { Some(0x66) } else { None };
                    asm.sse_binop(p, 0x58, Xmm::Xmm0, Xmm::Xmm1);
                }
                VecArith::Fsub => {
                    let p = if (size & 1) != 0 { Some(0x66) } else { None };
                    asm.sse_binop(p, 0x5c, Xmm::Xmm0, Xmm::Xmm1);
                }
                VecArith::Fmul => {
                    let p = if (size & 1) != 0 { Some(0x66) } else { None };
                    asm.sse_binop(p, 0x59, Xmm::Xmm0, Xmm::Xmm1);
                }
                VecArith::Fdiv => {
                    let p = if (size & 1) != 0 { Some(0x66) } else { None };
                    asm.sse_binop(p, 0x5e, Xmm::Xmm0, Xmm::Xmm1);
                }
            }
            let float = matches!(op, VecArith::Fadd | VecArith::Fsub | VecArith::Fmul | VecArith::Fdiv);
            let found_nan = float.then(|| {
                let p = if (size & 1) != 0 { Some(0x66) } else { None };
                asm.sse_binop(Some(0x66), 0x6f, Xmm::Xmm2, Xmm::Xmm0);
                asm.sse_binop(p, 0xc2, Xmm::Xmm2, Xmm::Xmm2); // cmpunordp
                asm.emit(3);
                asm.sse_binop(p, 0x50, Xmm::Xmm0, Xmm::Xmm2); // movmskp eax
                asm.test_rr(Reg::Rax, Reg::Rax, false);
                asm.jcc_rel32_placeholder(Cc::Ne)
            });
            asm.movdqu_store(Reg::R15, v_off(vd), Xmm::Xmm0);
            if !q {
                asm.xor32_rr(Reg::Rcx, Reg::Rcx);
                asm.mov_mr(Reg::R15, v_off(vd) + 8, Reg::Rcx);
            }
            if let Some(found_nan) = found_nan {
                or_simd_exec(asm, word, found_nan);
            }
        }

        A64Insn::VecDup { q, size, vd, rn } => {
            load_xr(asm, Reg::Rax, rn, size == 3);
            match size {
                0 => {
                    asm.and_ri(Reg::Rax, 0xff, true);
                    asm.mov_ri64(Reg::Rcx, 0x0101_0101_0101_0101);
                    asm.imul_rr(Reg::Rax, Reg::Rcx, true);
                }
                1 => {
                    asm.and_ri(Reg::Rax, 0xffff, true);
                    asm.mov_ri64(Reg::Rcx, 0x0001_0001_0001_0001);
                    asm.imul_rr(Reg::Rax, Reg::Rcx, true);
                }
                2 => {
                    asm.mov32_rr(Reg::Rax, Reg::Rax);
                    asm.mov_rr(Reg::Rcx, Reg::Rax);
                    asm.shift_imm(4, Reg::Rcx, 32, true);
                    asm.or_rr(Reg::Rax, Reg::Rcx, true);
                }
                _ => {}
            }
            asm.mov_mr(Reg::R15, v_off(vd), Reg::Rax);
            if q {
                asm.mov_mr(Reg::R15, v_off(vd) + 8, Reg::Rax);
            } else {
                asm.xor32_rr(Reg::Rcx, Reg::Rcx);
                asm.mov_mr(Reg::R15, v_off(vd) + 8, Reg::Rcx);
            }
        }
    }
}

fn call_simd_exec(asm: &mut X64Emitter, word: u32) {
    asm.mov_rr(Reg::Rdi, Reg::R15);
    asm.mov32_ri(Reg::Rsi, word);
    asm.sub_ri(Reg::Rsp, 8, true);
    asm.call_m(Reg::R15, OFF_SIMD_EXEC);
    asm.add_ri(Reg::Rsp, 8, true);
}

/// End an instruction: what the quick code before it could not do, jumping here from `slow`, is
/// done by `simd_exec` instead.
fn or_simd_exec(asm: &mut X64Emitter, word: u32, slow: usize) {
    let done = asm.jmp_rel32_placeholder();
    let here = asm.pos();
    asm.patch_rel32(slow, here);
    call_simd_exec(asm, word);
    let end = asm.pos();
    asm.patch_rel32(done, end);
}

/// Store a result. Arm and Intel make different NaNs, so those are worked out again.
fn store_unless_nan(asm: &mut X64Emitter, word: u32, rd: u8, src: Xmm, is64: bool) {
    if is64 { asm.ucomisd(src, src) } else { asm.ucomiss(src, src) }
    let nan = asm.jcc_rel32_placeholder(Cc::P);
    store_scalar_fp(asm, rd, src, is64);
    or_simd_exec(asm, word, nan);
}

/// Before an exclusive store: goes to what is returned if this thread's last exclusive load was
/// of another address, or something came between, such as a signal.
fn still_exclusive(asm: &mut X64Emitter, at: Reg) -> usize {
    asm.mov_rm(Reg::R9, Reg::R15, OFF_EXCL_ADDR);
    asm.cmp_rr(at, Reg::R9, true);
    asm.jcc_rel32_placeholder(Cc::Ne)
}

/// After an exclusive store: 0 in `rs` if it happened, 1 if not, which is also where `lost` goes.
fn store_failed(asm: &mut X64Emitter, rs: u8, lost: usize) {
    let here = asm.pos();
    asm.patch_rel32(lost, here);
    asm.mov32_ri(Reg::Rax, 0);
    asm.setcc(Cc::Ne, Reg::Rax);
    asm.mov_ri64(Reg::R9, NO_ADDRESS);
    asm.mov_mr(Reg::R15, OFF_EXCL_ADDR, Reg::R9);
    store_xr(asm, rs, Reg::Rax, false);
}

/// Compare what is at `[r8]` with rax and rdx, and if equal store two registers there.
fn swap_pair(asm: &mut X64Emitter, is64: bool, rt: u8, rt2: u8) {
    if is64 {
        asm.push(Reg::Rbx);
        load_xr(asm, Reg::Rbx, rt, true);
        load_xr(asm, Reg::Rcx, rt2, true);
        asm.lock_cmpxchg16b_r8();
        asm.pop(Reg::Rbx);
        return;
    }
    asm.shift_imm(4, Reg::Rdx, 32, true);
    asm.or_rr(Reg::Rax, Reg::Rdx, true);
    load_xr(asm, Reg::Rcx, rt, false);
    load_xr(asm, Reg::R9, rt2, false);
    asm.shift_imm(4, Reg::R9, 32, true);
    asm.or_rr(Reg::Rcx, Reg::R9, true);
    asm.lock_cmpxchg_n(Reg::R8, Reg::Rcx, 8);
}

fn small_width(bytes: u8) -> MemWidth {
    match bytes { 1 => MemWidth::B, 2 => MemWidth::H, 4 => MemWidth::W, _ => MemWidth::X }
}

/// Change what is at `[rdx]` in one step, whatever other threads do; `rt` gets what was there.
fn atomic_loop(asm: &mut X64Emitter, width: u8, op: AtomicOp, rs: u8, rt: u8) {
    let retry = asm.pos();
    emit_mem_load(asm, Reg::Rax, Reg::Rdx, 0, small_width(width));
    load_xr(asm, Reg::R8, rs, true);
    match op {
        AtomicOp::Swp | AtomicOp::Cas => {}
        AtomicOp::Add => asm.add_rr(Reg::R8, Reg::Rax, true),
        AtomicOp::Eor => asm.xor_rr(Reg::R8, Reg::Rax, true),
        AtomicOp::Set => asm.or_rr(Reg::R8, Reg::Rax, true),
        AtomicOp::Clr => {
            asm.not_r(Reg::R8, true);
            asm.and_rr(Reg::R8, Reg::Rax, true);
        }
        AtomicOp::Smax | AtomicOp::Smin | AtomicOp::Umax | AtomicOp::Umin => {
            // Compared at the top of the registers, where every width has the same sign bit.
            let up = 64 - 8 * width;
            asm.mov_rr(Reg::R9, Reg::Rax);
            asm.mov_rr(Reg::R10, Reg::R8);
            if up != 0 {
                asm.shift_imm(4, Reg::R9, up, true);
                asm.shift_imm(4, Reg::R10, up, true);
            }
            asm.cmp_rr(Reg::R9, Reg::R10, true);
            let keep = match op {
                AtomicOp::Smax => Cc::Ge,
                AtomicOp::Smin => Cc::Le,
                AtomicOp::Umax => Cc::Ae,
                _ => Cc::Be,
            };
            asm.cmovcc(keep, Reg::R8, Reg::Rax);
        }
    }
    asm.lock_cmpxchg_n(Reg::Rdx, Reg::R8, width);
    let again = asm.jcc_rel32_placeholder(Cc::Ne);
    asm.patch_rel32(again, retry);
    store_xr(asm, rt, Reg::Rax, width == 8);
}

fn emit_mem_load(asm: &mut X64Emitter, dst: Reg, base: Reg, disp: i32, width: MemWidth) {
    match width {
        MemWidth::B => asm.movzx8_rm(dst, base, disp),
        MemWidth::H => asm.movzx16_rm(dst, base, disp),
        MemWidth::W => asm.mov32_rm(dst, base, disp),
        MemWidth::X => asm.mov_rm(dst, base, disp),
        MemWidth::Sb32 | MemWidth::Sb64 => asm.movsx8_rm(dst, base, disp),
        MemWidth::Sh32 | MemWidth::Sh64 => asm.movsx16_rm(dst, base, disp),
        MemWidth::Sw64 => asm.movsxd_rm(dst, base, disp),
    }
}

fn emit_mem_store(asm: &mut X64Emitter, base: Reg, disp: i32, src: Reg, width: MemWidth) {
    match width {
        MemWidth::B | MemWidth::Sb32 | MemWidth::Sb64 => asm.mov8_mr(base, disp, src),
        MemWidth::H | MemWidth::Sh32 | MemWidth::Sh64 => asm.mov16_mr(base, disp, src),
        MemWidth::W | MemWidth::Sw64 => asm.mov32_mr(base, disp, src),
        MemWidth::X => asm.mov_mr(base, disp, src),
    }
}

fn store_scalar_fp(asm: &mut X64Emitter, rd: u8, src: Xmm, is64: bool) {
    asm.xor32_rr(Reg::Rcx, Reg::Rcx);
    asm.mov_mr(Reg::R15, v_off(rd), Reg::Rcx);
    asm.mov_mr(Reg::R15, v_off(rd) + 8, Reg::Rcx);
    if is64 {
        asm.movsd_store(Reg::R15, v_off(rd), src);
    } else {
        asm.movss_store(Reg::R15, v_off(rd), src);
    }
}

fn emit_vec_load(asm: &mut X64Emitter, vt: u8, base: Reg, disp: i32, bytes: u8) {
    match bytes {
        16 => {
            asm.movdqu_load(Xmm::Xmm0, base, disp);
            asm.movdqu_store(Reg::R15, v_off(vt), Xmm::Xmm0);
        }
        8 => {
            asm.mov_rm(Reg::Rax, base, disp);
            asm.mov_mr(Reg::R15, v_off(vt), Reg::Rax);
            asm.xor32_rr(Reg::Rcx, Reg::Rcx);
            asm.mov_mr(Reg::R15, v_off(vt) + 8, Reg::Rcx);
        }
        4 => {
            asm.mov32_rm(Reg::Rax, base, disp);
            asm.mov_mr(Reg::R15, v_off(vt), Reg::Rax);
            asm.xor32_rr(Reg::Rcx, Reg::Rcx);
            asm.mov_mr(Reg::R15, v_off(vt) + 8, Reg::Rcx);
        }
        2 => {
            asm.movzx16_rm(Reg::Rax, base, disp);
            asm.mov_mr(Reg::R15, v_off(vt), Reg::Rax);
            asm.xor32_rr(Reg::Rcx, Reg::Rcx);
            asm.mov_mr(Reg::R15, v_off(vt) + 8, Reg::Rcx);
        }
        _ => {
            asm.movzx8_rm(Reg::Rax, base, disp);
            asm.mov_mr(Reg::R15, v_off(vt), Reg::Rax);
            asm.xor32_rr(Reg::Rcx, Reg::Rcx);
            asm.mov_mr(Reg::R15, v_off(vt) + 8, Reg::Rcx);
        }
    }
}

fn emit_vec_store(asm: &mut X64Emitter, base: Reg, disp: i32, vt: u8, bytes: u8) {
    match bytes {
        16 => {
            asm.movdqu_load(Xmm::Xmm0, Reg::R15, v_off(vt));
            asm.movdqu_store(base, disp, Xmm::Xmm0);
        }
        8 => {
            asm.mov_rm(Reg::Rax, Reg::R15, v_off(vt));
            asm.mov_mr(base, disp, Reg::Rax);
        }
        4 => {
            asm.mov32_rm(Reg::Rax, Reg::R15, v_off(vt));
            asm.mov32_mr(base, disp, Reg::Rax);
        }
        2 => {
            asm.mov32_rm(Reg::Rax, Reg::R15, v_off(vt));
            asm.mov16_mr(base, disp, Reg::Rax);
        }
        _ => {
            asm.mov32_rm(Reg::Rax, Reg::R15, v_off(vt));
            asm.mov8_mr(base, disp, Reg::Rax);
        }
    }
}
