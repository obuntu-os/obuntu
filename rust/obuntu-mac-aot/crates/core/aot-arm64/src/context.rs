//! Per-thread ARM64 guest CPU context with fixed `repr(C)` offsets accessed via `r15`
//! by AOT-emitted x86_64 machine code.

pub const OFF_X: i32 = 0; // x[0..32], x[31] = SP (256 bytes)
pub const OFF_SP: i32 = 31 * 8;
pub const OFF_PC: i32 = 256;
pub const OFF_NZCV: i32 = 264;
pub const OFF_V: i32 = 272; // v[0..32] x 16 bytes = 512 bytes (ends at 784)
pub const OFF_FPCR: i32 = 784;
pub const OFF_FPSR: i32 = 792;
pub const OFF_TPIDR: i32 = 800;
pub const OFF_TPIDRRO: i32 = 808;
pub const OFF_GUEST_BASE: i32 = 816;
pub const OFF_NATIVE_TEXT: i32 = 824;
pub const OFF_PCMAP_PTR: i32 = 832;
pub const OFF_PCMAP_LEN: i32 = 840;
pub const OFF_GOT_PTR: i32 = 848;
pub const OFF_SVC_DISPATCH: i32 = 856;
pub const OFF_ABI_CALL: i32 = 864;
pub const OFF_IBR_DISPATCH: i32 = 872;
pub const OFF_EXIT_CODE: i32 = 880;
pub const OFF_EXCL_ADDR: i32 = 888;
pub const OFF_EXCL_VAL: i32 = 896;
pub const OFF_SIMD_EXEC: i32 = 904;
pub const OFF_EXCL_VAL2: i32 = 912;
pub const OFF_HOST_BASE: i32 = 920;
pub const OFF_PCMAP_BASE_VA: i32 = 928;

/// `excl_addr` when no exclusive load is waiting for its store.
pub const NO_ADDRESS: u64 = u64::MAX;

pub const NZCV_N: u64 = 1 << 31;
pub const NZCV_Z: u64 = 1 << 30;
pub const NZCV_C: u64 = 1 << 29;
pub const NZCV_V: u64 = 1 << 28;

#[repr(C, align(64))]
#[derive(Clone)]
pub struct Arm64Context {
    pub x: [u64; 32],
    pub pc: u64,
    pub nzcv: u64,
    pub v: [[u64; 2]; 32],
    pub fpcr: u64,
    pub fpsr: u64,
    pub tpidr: u64,
    pub tpidrro: u64,
    pub guest_base: u64,
    pub native_text: u64,
    pub pcmap_ptr: u64,
    pub pcmap_len: u64,
    pub got_ptr: u64,
    pub svc_dispatch: u64,
    pub abi_call: u64,
    pub ibr_dispatch: u64,
    pub exit_code: u64,
    pub excl_addr: u64,
    pub excl_val: u64,
    pub simd_exec: u64,
    /// The second register of an exclusive pair.
    pub excl_val2: u64,
    /// The PC's stack pointer where this arm64 code was called from.
    pub host_base: u64,
    /// First live guest VA corresponding to `pcmap_ptr[0]` (4-byte instruction stride).
    pub pcmap_base_va: u64,
}

const _: () = {
    assert!(std::mem::offset_of!(Arm64Context, x) == OFF_X as usize);
    assert!(std::mem::offset_of!(Arm64Context, pc) == OFF_PC as usize);
    assert!(std::mem::offset_of!(Arm64Context, nzcv) == OFF_NZCV as usize);
    assert!(std::mem::offset_of!(Arm64Context, v) == OFF_V as usize);
    assert!(std::mem::offset_of!(Arm64Context, fpcr) == OFF_FPCR as usize);
    assert!(std::mem::offset_of!(Arm64Context, tpidrro) == OFF_TPIDRRO as usize);
    assert!(std::mem::offset_of!(Arm64Context, guest_base) == OFF_GUEST_BASE as usize);
    assert!(std::mem::offset_of!(Arm64Context, svc_dispatch) == OFF_SVC_DISPATCH as usize);
    assert!(std::mem::offset_of!(Arm64Context, abi_call) == OFF_ABI_CALL as usize);
    assert!(std::mem::offset_of!(Arm64Context, ibr_dispatch) == OFF_IBR_DISPATCH as usize);
    assert!(std::mem::offset_of!(Arm64Context, excl_val) == OFF_EXCL_VAL as usize);
    assert!(std::mem::offset_of!(Arm64Context, simd_exec) == OFF_SIMD_EXEC as usize);
    assert!(std::mem::offset_of!(Arm64Context, excl_val2) == OFF_EXCL_VAL2 as usize);
    assert!(std::mem::offset_of!(Arm64Context, host_base) == OFF_HOST_BASE as usize);
    assert!(std::mem::offset_of!(Arm64Context, pcmap_base_va) == OFF_PCMAP_BASE_VA as usize);
};

impl Default for Arm64Context {
    fn default() -> Self {
        Self {
            x: [0; 32],
            pc: 0,
            nzcv: 0,
            v: [[0; 2]; 32],
            fpcr: 0,
            fpsr: 0,
            tpidr: 0,
            tpidrro: 0,
            guest_base: 0,
            native_text: 0,
            pcmap_ptr: 0,
            pcmap_len: 0,
            got_ptr: 0,
            svc_dispatch: 0,
            abi_call: 0,
            ibr_dispatch: 0,
            exit_code: 0,
            excl_addr: NO_ADDRESS,
            excl_val: 0,
            simd_exec: 0,
            excl_val2: 0,
            host_base: 0,
            pcmap_base_va: 0,
        }
    }
}

/// Evaluate an AArch64 4-bit condition code against NZCV bits.
#[inline]
pub fn cond_holds(nzcv: u64, cond: u8) -> bool {
    let n = (nzcv & NZCV_N) != 0;
    let z = (nzcv & NZCV_Z) != 0;
    let c = (nzcv & NZCV_C) != 0;
    let v = (nzcv & NZCV_V) != 0;
    let base = match cond >> 1 {
        0 => z,
        1 => c,
        2 => n,
        3 => v,
        4 => c && !z,
        5 => n == v,
        6 => n == v && !z,
        _ => true,
    };
    if (cond & 1) == 1 && cond != 15 {
        !base
    } else {
        base
    }
}

/// Build a 16-bit truth-table mask indexed by `nzcv >> 28` for single-instruction `bt` branch testing.
#[inline]
pub const fn cond_truth_mask(cond: u8) -> u16 {
    let mut mask = 0u16;
    let mut i = 0u8;
    while i < 16 {
        let n = (i & 8) != 0;
        let z = (i & 4) != 0;
        let c = (i & 2) != 0;
        let v = (i & 1) != 0;
        let base = match cond >> 1 {
            0 => z,
            1 => c,
            2 => n,
            3 => v,
            4 => c && !z,
            5 => n == v,
            6 => n == v && !z,
            _ => true,
        };
        let holds = if (cond & 1) == 1 && cond != 15 { !base } else { base };
        if holds {
            mask |= 1u16 << i;
        }
        i += 1;
    }
    mask
}
