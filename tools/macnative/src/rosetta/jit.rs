//! A64 -> x86-64 dynamic binary translator (JIT) for Obuntu Rosetta.
//!
//! Translates A64 basic blocks / superblocks into native x86-64 machine code in
//! W^X code chunks (`crate::wx::WxChunk`), with:
//! - Local GP (X0-X30, SP -> 11 host GP regs) and SIMD/FP (V0-V31 -> 14 host XMM regs) register caching
//! - Lazy NZCV flags (native x86 EFLAGS on ADDS/SUBS/ANDS/CMP/TST)
//! - Lock-free block chaining through RW data slots (zero code-page modification)
//! - 64K-entry Indirect Branch Lookup (IBL) table for BR/BLR/RET
//! - Inline LSE atomics (LDADD/SWP/CAS) and acquire/release loads/stores
//! - Fast fallback to the reference interpreter (`interp.rs`/`simd.rs`/`fp.rs`) for rare instructions
//! - Precise signal/fault PC mapping and SMC / `mprotect` / `IC IVAU` invalidation
//! - Relocatable on-disk translation cache (`cache.rs`)

use super::cache::{self, CachedBlock};
use super::cpu::*;
use super::interp::{self, bit, bits, decode_bit_masks, sext, Flow};
use super::x64::{Asm, Cc, Label, Mem, Reg, Reloc, RelocKind, Xmm};
use crate::wx::WxChunk;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

pub const EXIT_CHAIN: u64 = 1;
pub const EXIT_INDIRECT: u64 = 2;
pub const EXIT_SVC: u64 = 3;
pub const EXIT_BRK: u64 = 4;
pub const EXIT_UDF: u64 = 5;
pub const EXIT_IC_INVAL: u64 = 6;

const MAX_BLOCK_INSNS: usize = 64;
const CHUNK_SIZE: usize = 4 * 1024 * 1024; // 4 MB W^X chunks
pub const IBL_BITS: usize = 16;
pub const IBL_ENTRIES: usize = 1 << IBL_BITS;
pub const IBL_MASK: u64 = (IBL_ENTRIES - 1) as u64;

// ------------------------------------------------------------------ host <-> JIT entry/exit

std::arch::global_asm!(
    ".text",
    ".balign 16",
    ".globl rosetta_enter_jit",
    ".globl rosetta_exit_jit",
    // extern "C" fn rosetta_enter_jit(cpu: *mut Cpu, entry: u64)
    "rosetta_enter_jit:",
    "    push rbp",
    "    push rbx",
    "    push r12",
    "    push r13",
    "    push r14",
    "    push r15",
    "    sub rsp, 8",              // 16-byte align rsp before entering translated code
    "    mov r15, rdi",
    "    mov [r15 + 864], rsp",    // OFF_HOST_RSP = 864
    "    jmp rsi",
    "rosetta_exit_jit:",
    "    mov rsp, [r15 + 864]",    // OFF_HOST_RSP = 864
    "    add rsp, 8",
    "    pop r15",
    "    pop r14",
    "    pop r13",
    "    pop r12",
    "    pop rbx",
    "    pop rbp",
    "    ret",
);

extern "C" {
    fn rosetta_enter_jit(cpu: *mut Cpu, entry: u64);
    fn rosetta_exit_jit();
}

// ------------------------------------------------------------------ JIT runtime helpers

/// Execute a single non-branch A64 instruction via the reference interpreter.
/// Returns 0 on Flow::Next, or sets cpu.exit/cpu.pc and returns 1 when the block must exit.
extern "C" fn helper_interp_insn(cpu: *mut Cpu, insn: u32, pc: u64) -> u64 {
    let c = unsafe { &mut *cpu };
    c.pc = pc;
    match interp::exec(c, insn) {
        Flow::Next => 0,
        Flow::Jump(t) => {
            c.pc = t;
            c.exit = EXIT_INDIRECT;
            1
        }
        Flow::Svc(imm) => {
            c.pc = pc + 4;
            c.scratch[0] = imm as u64;
            c.exit = EXIT_SVC;
            1
        }
        Flow::Brk(imm) => {
            c.pc = pc;
            c.scratch[0] = imm as u64;
            c.exit = EXIT_BRK;
            1
        }
        Flow::Udf(w) => {
            c.pc = pc;
            c.scratch[0] = w as u64;
            c.exit = EXIT_UDF;
            1
        }
        Flow::IcInval(addr) => {
            c.pc = pc + 4;
            c.scratch[0] = addr;
            c.exit = EXIT_IC_INVAL;
            1
        }
    }
}

extern "C" fn helper_cntvct() -> u64 {
    interp::cntvct()
}

extern "C" fn helper_apply_fpcr(fpcr: u64) {
    interp::apply_fpcr(fpcr);
}

extern "C" fn helper_read_fpsr(cpu: *const Cpu) -> u64 {
    interp::read_fpsr(unsafe { &*cpu })
}

extern "C" fn helper_write_fpsr(cpu: *mut Cpu, v: u64) {
    interp::write_fpsr(unsafe { &mut *cpu }, v);
}

#[repr(C, align(8))]
pub struct Helpers {
    pub exit_jit: u64,       // 0
    pub interp_insn: u64,    // 8
    pub cntvct: u64,         // 16
    pub apply_fpcr: u64,     // 24
    pub read_fpsr: u64,      // 32
    pub write_fpsr: u64,     // 40
}

pub fn helpers_ptr() -> u64 {
    static H: OnceLock<Helpers> = OnceLock::new();
    let h = H.get_or_init(|| Helpers {
        exit_jit: rosetta_exit_jit as *const () as u64,
        interp_insn: helper_interp_insn as *const () as u64,
        cntvct: helper_cntvct as *const () as u64,
        apply_fpcr: helper_apply_fpcr as *const () as u64,
        read_fpsr: helper_read_fpsr as *const () as u64,
        write_fpsr: helper_write_fpsr as *const () as u64,
    });
    h as *const Helpers as u64
}

// ------------------------------------------------------------------ code cache & metadata

#[derive(Clone, Debug)]
pub struct BlockMeta {
    pub guest_start: u64,
    pub guest_end: u64,
    pub native_start: u64,
    pub native_end: u64,
    pub insn_map: Vec<(u16, u16)>,
}

struct ImageCacheState {
    path: String,
    base: u64,
    fp: u64,
    exec_ranges: Vec<(u64, u64)>,
    loaded: HashMap<u64, CachedBlock>,
    dirty: bool,
}

/// Slot pool: leaked pages of AtomicU64 so slot addresses remain stable forever.
struct SlotPool {
    pages: Vec<Box<[AtomicU64]>>,
    cur_idx: usize,
    /// `(slot_addr, unlinked_code_addr)` for invalidation reset
    all_slots: Vec<(u64, u64)>,
}

impl SlotPool {
    fn new() -> Self {
        SlotPool { pages: Vec::new(), cur_idx: 0, all_slots: Vec::new() }
    }
    fn alloc(&mut self, unlinked_addr: u64) -> u64 {
        const PER_PAGE: usize = 4096;
        if self.pages.is_empty() || self.cur_idx >= PER_PAGE {
            let mut v = Vec::with_capacity(PER_PAGE);
            for _ in 0..PER_PAGE {
                v.push(AtomicU64::new(0));
            }
            self.pages.push(v.into_boxed_slice());
            self.cur_idx = 0;
        }
        let slot = &self.pages.last().unwrap()[self.cur_idx];
        self.cur_idx += 1;
        slot.store(unlinked_addr, Ordering::Relaxed);
        let addr = slot as *const AtomicU64 as u64;
        self.all_slots.push((addr, unlinked_addr));
        addr
    }
    fn reset_all(&self) {
        for &(slot_addr, unlinked) in &self.all_slots {
            unsafe {
                (*(slot_addr as *const AtomicU64)).store(unlinked, Ordering::Release);
            }
        }
    }
}

#[derive(Default, Clone, Debug)]
pub struct Stats {
    pub blocks_compiled: u64,
    pub disk_cache_hits: u64,
    pub chains_linked: u64,
    pub ibl_misses: u64,
    pub interp_fallbacks: u64,
    pub invalidations: u64,
}

pub struct JitEngine {
    chunks: Vec<WxChunk>,
    slots: SlotPool,
    blocks: HashMap<u64, BlockMeta>,
    native_index: Vec<BlockMeta>, // for fault lookup
    /// Shared IBL table: array of `[AtomicU64; 2]` = `(guest_pc, native_pc)`
    ibl: Box<[[AtomicU64; 2]]>,
    images: Vec<ImageCacheState>,
    pub stats: Stats,
}

unsafe impl Send for JitEngine {}

impl JitEngine {
    fn new() -> Self {
        let mut ibl = Vec::with_capacity(IBL_ENTRIES);
        for _ in 0..IBL_ENTRIES {
            ibl.push([AtomicU64::new(0), AtomicU64::new(0)]);
        }
        JitEngine {
            chunks: Vec::new(),
            slots: SlotPool::new(),
            blocks: HashMap::with_capacity(4096),
            native_index: Vec::with_capacity(4096),
            ibl: ibl.into_boxed_slice(),
            images: Vec::new(),
            stats: Stats::default(),
        }
    }

    pub fn ibl_ptr(&self) -> u64 {
        self.ibl.as_ptr() as u64
    }

    fn insert_ibl(&self, guest_pc: u64, native_pc: u64) {
        let idx = ((guest_pc >> 2) & IBL_MASK) as usize;
        // Write native_pc first, then guest_pc with Release so lock-free readers never see torn entry
        self.ibl[idx][1].store(native_pc, Ordering::Relaxed);
        self.ibl[idx][0].store(guest_pc, Ordering::Release);
    }

    fn clear_ibl(&self) {
        for e in self.ibl.iter() {
            e[0].store(0, Ordering::Release);
        }
    }

    pub fn register_image(&mut self, path: &str, base: u64, data: &[u8], exec_ranges: &[(u64, u64)]) {
        if self.images.iter().any(|i| i.base == base) {
            return;
        }
        let fp = cache::fingerprint(path, data);
        let loaded = cache::load_image_cache(fp);
        self.images.push(ImageCacheState {
            path: path.to_string(),
            base,
            fp,
            exec_ranges: exec_ranges.to_vec(),
            loaded,
            dirty: false,
        });
    }

    pub fn flush_disk_cache(&mut self) {
        for img in &mut self.images {
            if img.dirty {
                cache::save_image_cache(img.fp, &img.loaded);
                img.dirty = false;
            }
        }
    }

    fn image_idx_for(&self, guest_pc: u64) -> Option<usize> {
        self.images.iter().position(|img| img.exec_ranges.iter().any(|&(lo, hi)| guest_pc >= lo && guest_pc < hi))
    }

    fn alloc_code(&mut self, len: usize) -> (usize, u64, usize) {
        if let Some(ci) = self.chunks.len().checked_sub(1) {
            if let Some((rx, off)) = self.chunks[ci].reserve(len, 16) {
                return (ci, rx, off);
            }
        }
        let sz = CHUNK_SIZE.max((len + 0xfff) & !0xfff);
        let mut ch = WxChunk::new(sz).expect("Rosetta W^X code chunk allocation failed");
        let (rx, off) = ch.reserve(len, 16).unwrap();
        self.chunks.push(ch);
        (self.chunks.len() - 1, rx, off)
    }

    /// Look up or compile (or instantiate from disk cache) the block at `guest_pc`.
    pub fn get_or_compile(&mut self, guest_pc: u64) -> u64 {
        if let Some(m) = self.blocks.get(&guest_pc) {
            let entry = m.native_start;
            self.insert_ibl(guest_pc, entry);
            return entry;
        }

        // Check on-disk cache first
        let img_idx = self.image_idx_for(guest_pc);
        if let Some(ii) = img_idx {
            let base = self.images[ii].base;
            let rva = guest_pc.wrapping_sub(base);
            if let Some(cb) = self.images[ii].loaded.get(&rva).cloned() {
                let entry = self.instantiate_cached(guest_pc, base, &cb);
                self.stats.disk_cache_hits += 1;
                self.insert_ibl(guest_pc, entry);
                return entry;
            }
        }

        // Compile fresh block
        let image_base = img_idx.map(|ii| self.images[ii].base);
        let compiled = translate_block(guest_pc, image_base);
        self.stats.blocks_compiled += 1;
        self.stats.interp_fallbacks += compiled.interp_fallbacks;

        let base = image_base.unwrap_or(0);
        let cb = CachedBlock {
            guest_rva: guest_pc.wrapping_sub(base),
            guest_len: compiled.guest_len,
            code: compiled.code,
            relocs: compiled.relocs,
            exits: compiled.exits,
            insn_map: compiled.insn_map,
        };
        let entry = self.instantiate_cached(guest_pc, base, &cb);

        if let Some(ii) = img_idx {
            let img = &mut self.images[ii];
            img.loaded.insert(cb.guest_rva, cb);
            img.dirty = true;
        }

        self.insert_ibl(guest_pc, entry);
        entry
    }

    fn instantiate_cached(&mut self, guest_pc: u64, image_base: u64, cb: &CachedBlock) -> u64 {
        let mut code = cb.code.clone();
        let (ci, rx_addr, off) = self.alloc_code(code.len());

        // Allocate chaining slots for each exit
        let mut slot_addrs: Vec<u64> = Vec::with_capacity(cb.exits.len());
        for &(_idx, unlinked_off) in &cb.exits {
            let s = self.slots.alloc(rx_addr + unlinked_off as u64);
            slot_addrs.push(s);
        }

        // Apply relocations
        for r in &cb.relocs {
            let val = match r.kind {
                RelocKind::ImageBase => image_base.wrapping_add(r.addend as u64),
                RelocKind::ExitSlot => slot_addrs[r.addend as usize],
            };
            let o = r.code_off as usize;
            code[o..o + 8].copy_from_slice(&val.to_le_bytes());
        }

        let native_start = self.chunks[ci].write_at(off, &code);
        let meta = BlockMeta {
            guest_start: guest_pc,
            guest_end: guest_pc + cb.guest_len as u64,
            native_start,
            native_end: native_start + code.len() as u64,
            insn_map: cb.insn_map.clone(),
        };
        self.blocks.insert(guest_pc, meta.clone());
        self.native_index.push(meta);
        native_start
    }

    pub fn link_slot(&mut self, slot_addr: u64, target_native: u64) {
        if slot_addr != 0 {
            unsafe {
                (*(slot_addr as *const AtomicU64)).store(target_native, Ordering::Release);
            }
            self.stats.chains_linked += 1;
        }
    }

    pub fn invalidate_range(&mut self, start: u64, len: u64) {
        let end = start.saturating_add(len.max(4));
        let mut removed = false;
        self.blocks.retain(|_, m| {
            let overlaps = m.guest_start < end && m.guest_end > start;
            if overlaps {
                removed = true;
            }
            !overlaps
        });
        if removed {
            self.native_index.retain(|m| !(m.guest_start < end && m.guest_end > start));
            self.clear_ibl();
            self.slots.reset_all();
            self.stats.invalidations += 1;
            for img in &mut self.images {
                let base = img.base;
                img.loaded.retain(|&rva, cb| {
                    let gs = base.wrapping_add(rva);
                    let ge = gs + cb.guest_len as u64;
                    !(gs < end && ge > start)
                });
            }
        }
    }

    pub fn describe_fault(&self, rip: u64, gregs: *const u64) -> Option<String> {
        // Quick check: is rip inside any JIT chunk?
        if !self.chunks.iter().any(|c| c.contains_rx(rip)) {
            return None;
        }
        let m = self.native_index.iter().find(|b| rip >= b.native_start && rip < b.native_end)?;
        let noff = (rip - m.native_start) as u16;
        let mut goff = 0u16;
        for &(no, go) in &m.insn_map {
            if no <= noff {
                goff = go;
            } else {
                break;
            }
        }
        let gpc = m.guest_start + goff as u64;
        let insn = unsafe { (gpc as *const u32).read_unaligned() };
        // In Linux ucontext gregs: R15 is index 7! (R8=0,R9=1,R10=2,R11=3,R12=4,R13=5,R14=6,R15=7)
        let r15 = unsafe { *gregs.add(7) };
        let extra = if r15 >= 0x10000 && r15 < 0x0000_8000_0000_0000 && (r15 & 7) == 0 {
            let cpu = unsafe { &*(r15 as *const Cpu) };
            format!(
                " x0={:#x} x1={:#x} x2={:#x} x8={:#x} x20={:#x} x22={:#x} x24={:#x} x25={:#x} sp={:#x} lr={:#x}",
                cpu.x[0], cpu.x[1], cpu.x[2], cpu.x[8], cpu.x[20], cpu.x[22], cpu.x[24], cpu.x[25], cpu.x[31], cpu.x[30]
            )
        } else {
            String::new()
        };
        Some(format!(
            "rosetta guest {} (pc={:#x} insn={:#010x} host_rip={:#x}){extra}",
            crate::loader::describe_mac_only(gpc),
            gpc,
            insn,
            rip
        ))
    }
}

static ENGINE: OnceLock<Mutex<JitEngine>> = OnceLock::new();

pub fn engine() -> &'static Mutex<JitEngine> {
    ENGINE.get_or_init(|| Mutex::new(JitEngine::new()))
}

pub fn init_cpu_jit_fields(cpu: &mut Cpu) {
    let ibl = engine().lock().unwrap().ibl_ptr();
    cpu.ibl = ibl;
    cpu.ibl_mask = IBL_MASK;
    cpu.helpers = helpers_ptr();
}

/// Run one native JIT entry on `cpu` until it exits back to the dispatcher.
#[inline]
pub fn run_native(cpu: &mut Cpu, entry: u64) {
    cpu.exit = 0;
    cpu.exit_slot = 0;
    unsafe { rosetta_enter_jit(cpu as *mut Cpu, entry) };
}

// ------------------------------------------------------------------ A64 -> x86-64 block translator

struct CompiledBlock {
    guest_len: u32,
    code: Vec<u8>,
    relocs: Vec<Reloc>,
    exits: Vec<(u8, u32)>,
    insn_map: Vec<(u16, u16)>,
    interp_fallbacks: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FlagState {
    Materialized,
    HostAdd,
    HostSub,
    HostLogic,
}

const GP_POOL: [Reg; 11] = [
    Reg::Rbx,
    Reg::Rbp,
    Reg::Rsi,
    Reg::Rdi,
    Reg::R8,
    Reg::R9,
    Reg::R10,
    Reg::R11,
    Reg::R12,
    Reg::R13,
    Reg::R14,
];

const XMM_POOL: [Xmm; 14] = [
    Xmm::Xmm0,
    Xmm::Xmm1,
    Xmm::Xmm2,
    Xmm::Xmm3,
    Xmm::Xmm4,
    Xmm::Xmm5,
    Xmm::Xmm6,
    Xmm::Xmm7,
    Xmm::Xmm8,
    Xmm::Xmm9,
    Xmm::Xmm10,
    Xmm::Xmm11,
    Xmm::Xmm12,
    Xmm::Xmm13,
];

#[derive(Clone, Copy, Default)]
struct RegSlot {
    guest: Option<u8>,
    dirty: bool,
    pinned: bool,
    last_use: u32,
}

struct Translator {
    a: Asm,
    image_base: Option<u64>,
    gp: [RegSlot; 11],
    xmm: [RegSlot; 14],
    tick: u32,
    flags: FlagState,
    exits: Vec<(u8, u32)>,
    insn_map: Vec<(u16, u16)>,
    interp_fallbacks: u64,
    /// Deferred cold stubs (e.g., FP NaN slow path) emitted after the block
    cold_stubs: Vec<(Label, u64, u32, Label)>,
}

impl Translator {
    fn new(image_base: Option<u64>) -> Self {
        Translator {
            a: Asm::new(),
            image_base,
            gp: [RegSlot::default(); 11],
            xmm: [RegSlot::default(); 14],
            tick: 0,
            flags: FlagState::Materialized,
            exits: Vec::new(),
            insn_map: Vec::new(),
            interp_fallbacks: 0,
            cold_stubs: Vec::new(),
        }
    }

    // ---- GP register allocator (guest 0..=30 = X0..X30, 31 = SP)

    fn unpin_all(&mut self) {
        for s in &mut self.gp {
            s.pinned = false;
        }
        for s in &mut self.xmm {
            s.pinned = false;
        }
    }

    fn find_gp(&self, g: u8) -> Option<usize> {
        self.gp.iter().position(|s| s.guest == Some(g))
    }

    fn pick_gp_slot(&mut self) -> usize {
        if let Some(i) = self.gp.iter().position(|s| s.guest.is_none()) {
            return i;
        }
        let mut best = 0;
        let mut best_tick = u32::MAX;
        for (i, s) in self.gp.iter().enumerate() {
            if !s.pinned && s.last_use < best_tick {
                best_tick = s.last_use;
                best = i;
            }
        }
        if let Some(old_g) = self.gp[best].guest {
            if self.gp[best].dirty {
                self.a.mov_mr(true, Mem::disp(Reg::R15, OFF_X + old_g as i32 * 8), GP_POOL[best]);
            }
        }
        self.gp[best] = RegSlot::default();
        best
    }

    /// Read guest register `g` (0..=30 or 31=SP).
    fn gp_read(&mut self, g: u8) -> Reg {
        self.tick += 1;
        if let Some(i) = self.find_gp(g) {
            self.gp[i].pinned = true;
            self.gp[i].last_use = self.tick;
            return GP_POOL[i];
        }
        let i = self.pick_gp_slot();
        self.a.mov_rm(true, GP_POOL[i], Mem::disp(Reg::R15, OFF_X + g as i32 * 8));
        self.gp[i] = RegSlot { guest: Some(g), dirty: false, pinned: true, last_use: self.tick };
        GP_POOL[i]
    }

    /// Read guest register where 31 = XZR (loads 0 into `scratch` if g == 31).
    fn gp_read_zr(&mut self, g: u32, scratch: Reg) -> Reg {
        if g == 31 {
            self.a.mov_ri64(scratch, 0);
            scratch
        } else {
            self.gp_read(g as u8)
        }
    }

    /// Allocate host reg for writing guest register `g` (overwriting entire value).
    fn gp_write(&mut self, g: u8) -> Reg {
        self.tick += 1;
        if let Some(i) = self.find_gp(g) {
            self.gp[i].dirty = true;
            self.gp[i].pinned = true;
            self.gp[i].last_use = self.tick;
            return GP_POOL[i];
        }
        let i = self.pick_gp_slot();
        self.gp[i] = RegSlot { guest: Some(g), dirty: true, pinned: true, last_use: self.tick };
        GP_POOL[i]
    }

    /// Allocate host reg for read-modify-write of guest register `g`.
    fn gp_rw(&mut self, g: u8) -> Reg {
        let r = self.gp_read(g);
        let i = self.find_gp(g).unwrap();
        self.gp[i].dirty = true;
        r
    }

    // ---- XMM register allocator (guest 0..=31 = V0..V31)

    fn find_xmm(&self, g: u8) -> Option<usize> {
        self.xmm.iter().position(|s| s.guest == Some(g))
    }

    fn pick_xmm_slot(&mut self) -> usize {
        if let Some(i) = self.xmm.iter().position(|s| s.guest.is_none()) {
            return i;
        }
        let mut best = 0;
        let mut best_tick = u32::MAX;
        for (i, s) in self.xmm.iter().enumerate() {
            if !s.pinned && s.last_use < best_tick {
                best_tick = s.last_use;
                best = i;
            }
        }
        if let Some(old_g) = self.xmm[best].guest {
            if self.xmm[best].dirty {
                self.a.movdqa_mx(Mem::disp(Reg::R15, OFF_V + old_g as i32 * 16), XMM_POOL[best]);
            }
        }
        self.xmm[best] = RegSlot::default();
        best
    }

    fn xmm_read(&mut self, g: u8) -> Xmm {
        self.tick += 1;
        if let Some(i) = self.find_xmm(g) {
            self.xmm[i].pinned = true;
            self.xmm[i].last_use = self.tick;
            return XMM_POOL[i];
        }
        let i = self.pick_xmm_slot();
        self.a.movdqa_xm(XMM_POOL[i], Mem::disp(Reg::R15, OFF_V + g as i32 * 16));
        self.xmm[i] = RegSlot { guest: Some(g), dirty: false, pinned: true, last_use: self.tick };
        XMM_POOL[i]
    }

    fn xmm_write(&mut self, g: u8) -> Xmm {
        self.tick += 1;
        if let Some(i) = self.find_xmm(g) {
            self.xmm[i].dirty = true;
            self.xmm[i].pinned = true;
            self.xmm[i].last_use = self.tick;
            return XMM_POOL[i];
        }
        let i = self.pick_xmm_slot();
        self.xmm[i] = RegSlot { guest: Some(g), dirty: true, pinned: true, last_use: self.tick };
        XMM_POOL[i]
    }

    fn xmm_rw(&mut self, g: u8) -> Xmm {
        let r = self.xmm_read(g);
        let i = self.find_xmm(g).unwrap();
        self.xmm[i].dirty = true;
        r
    }

    /// Flush all dirty cached GP & XMM registers to Cpu without modifying EFLAGS.
    fn flush_regs_keep_flags(&mut self) {
        for i in 0..self.gp.len() {
            if let Some(g) = self.gp[i].guest {
                if self.gp[i].dirty {
                    self.a.mov_mr(true, Mem::disp(Reg::R15, OFF_X + g as i32 * 8), GP_POOL[i]);
                    self.gp[i].dirty = false;
                }
            }
        }
        for i in 0..self.xmm.len() {
            if let Some(g) = self.xmm[i].guest {
                if self.xmm[i].dirty {
                    self.a.movdqa_mx(Mem::disp(Reg::R15, OFF_V + g as i32 * 16), XMM_POOL[i]);
                    self.xmm[i].dirty = false;
                }
            }
        }
    }

    /// Flush and invalidate all cached regs (before helper call or block end).
    fn flush_and_invalidate(&mut self) {
        self.flush_regs_keep_flags();
        self.gp = [RegSlot::default(); 11];
        self.xmm = [RegSlot::default(); 14];
    }

    // ---- Lazy NZCV flags

    fn materialize_flags(&mut self) {
        match self.flags {
            FlagState::Materialized => return,
            FlagState::HostLogic => {
                self.a.lahf();
                self.a.movzx_rr16(Reg::Rax, Reg::Rax);
                self.a.and_ri(false, Reg::Rax, 0xc000);
                self.a.shl_ri(false, Reg::Rax, 16);
                self.a.mov_mr(true, Mem::disp(Reg::R15, OFF_NZCV), Reg::Rax);
            }
            FlagState::HostAdd | FlagState::HostSub => {
                let invert_c = self.flags == FlagState::HostSub;
                self.a.setcc(Cc::O, Reg::Rax);
                self.a.lahf();
                self.a.movzx_rr16(Reg::Rax, Reg::Rax);
                self.a.mov_rr(false, Reg::Rcx, Reg::Rax);
                self.a.and_ri(false, Reg::Rcx, 0xc000);
                self.a.shl_ri(false, Reg::Rcx, 16);
                self.a.mov_rr(false, Reg::Rdx, Reg::Rax);
                self.a.and_ri(false, Reg::Rdx, 0x0100);
                self.a.shl_ri(false, Reg::Rdx, 21);
                self.a.or_rr(false, Reg::Rcx, Reg::Rdx);
                self.a.and_ri(false, Reg::Rax, 1);
                self.a.shl_ri(false, Reg::Rax, 28);
                self.a.or_rr(false, Reg::Rcx, Reg::Rax);
                if invert_c {
                    self.a.xor_ri(false, Reg::Rcx, 0x2000_0000u32 as i32);
                }
                self.a.mov_mr(true, Mem::disp(Reg::R15, OFF_NZCV), Reg::Rcx);
            }
        }
        self.flags = FlagState::Materialized;
    }

    /// Test A64 condition `c` and return the x86 `Cc` that is true iff the condition holds.
    /// Does NOT clobber any cached GP/XMM registers.
    fn test_cond(&mut self, c: u32) -> Option<Cc> {
        if c == 14 || c == 15 {
            return None; // always true
        }
        match self.flags {
            FlagState::HostSub => {
                let cc = match c {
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
                    _ => Cc::Le,
                };
                return Some(cc);
            }
            FlagState::HostAdd => {
                let direct = match c {
                    0 => Some(Cc::E),
                    1 => Some(Cc::Ne),
                    2 => Some(Cc::B),  // CF=1
                    3 => Some(Cc::Ae), // CF=0
                    4 => Some(Cc::S),
                    5 => Some(Cc::Ns),
                    6 => Some(Cc::O),
                    7 => Some(Cc::No),
                    10 => Some(Cc::Ge),
                    11 => Some(Cc::L),
                    12 => Some(Cc::G),
                    13 => Some(Cc::Le),
                    _ => None,
                };
                if let Some(cc) = direct {
                    return Some(cc);
                }
                self.materialize_flags();
            }
            FlagState::HostLogic => {
                let direct = match c {
                    0 => Some(Cc::E),
                    1 => Some(Cc::Ne),
                    4 => Some(Cc::S),
                    5 => Some(Cc::Ns),
                    10 => Some(Cc::Ns), // N==V with V=0 => !N
                    11 => Some(Cc::S),  // N!=V with V=0 => N
                    12 => Some(Cc::G),
                    13 => Some(Cc::Le),
                    _ => None,
                };
                if let Some(cc) = direct {
                    return Some(cc);
                }
                self.materialize_flags();
            }
            FlagState::Materialized => {}
        }
        // Materialized path: test cond_mask(c) bit (nzcv >> 28) via `bt` -> CF=1 iff holds!
        let m = cond_mask(c) as u32;
        self.a.mov_rm(false, Reg::Rax, Mem::disp(Reg::R15, OFF_NZCV));
        self.a.shr_ri(false, Reg::Rax, 28);
        self.a.mov_ri32(Reg::Rdx, m);
        self.a.bt_rr(false, Reg::Rdx, Reg::Rax);
        Some(Cc::B) // CF=1
    }

    // ---- Relocatable constant emission

    fn emit_guest_addr(&mut self, dst: Reg, addr: u64) {
        if let Some(base) = self.image_base {
            let addend = addr.wrapping_sub(base) as i64;
            self.a.movabs_reloc(dst, addr, RelocKind::ImageBase, addend);
        } else {
            self.a.mov_ri64(dst, addr);
        }
    }

    fn emit_exit_to_dispatcher(&mut self) {
        self.a.mov_rm(true, Reg::Rax, Mem::disp(Reg::R15, OFF_HELPERS));
        self.a.jmp_m(Mem::base(Reg::Rax));
    }

    /// Emit a chainable direct exit to `target_pc` (flushes state first).
    fn emit_chain_exit(&mut self, target_pc: u64, retired: u32) {
        self.materialize_flags();
        self.flush_regs_keep_flags();
        if retired > 0 {
            self.a.add_mi(true, Mem::disp(Reg::R15, OFF_INSNS), retired as i32);
        }
        let slot_idx = self.exits.len() as u8;
        self.a.movabs_reloc(Reg::Rax, 0, RelocKind::ExitSlot, slot_idx as i64);
        self.a.jmp_m(Mem::base(Reg::Rax));

        // Unlinked trampoline directly following the indirect jump
        let unlinked_off = self.a.pos() as u32;
        self.exits.push((slot_idx, unlinked_off));
        self.emit_guest_addr(Reg::Rcx, target_pc);
        self.a.mov_mr(true, Mem::disp(Reg::R15, OFF_PC), Reg::Rcx);
        self.a.mov_mi32(true, Mem::disp(Reg::R15, OFF_EXIT), EXIT_CHAIN as i32);
        self.a.mov_mr(true, Mem::disp(Reg::R15, OFF_EXIT_SLOT), Reg::Rax);
        self.emit_exit_to_dispatcher();
    }

    /// Emit an indirect branch exit with fast inline IBL lookup (target PC in `Reg::Rax`).
    fn emit_indirect_exit(&mut self, retired: u32) {
        // Save target in Rax across flush (flush only touches GP_POOL/XMM_POOL, not Rax/Rcx/Rdx!)
        // Wait: materialize_flags clobbers Rax/Rcx/Rdx! So materialize BEFORE loading Rax or save to scratch!
        self.a.mov_mr(true, Mem::disp(Reg::R15, OFF_SCRATCH), Reg::Rax);
        self.materialize_flags();
        self.flush_regs_keep_flags();
        if retired > 0 {
            self.a.add_mi(true, Mem::disp(Reg::R15, OFF_INSNS), retired as i32);
        }
        self.a.mov_rm(true, Reg::Rax, Mem::disp(Reg::R15, OFF_SCRATCH));
        // Inline IBL lookup:
        // rdx = ((rax >> 2) & ibl_mask) << 4 + ibl
        self.a.mov_rr(true, Reg::Rdx, Reg::Rax);
        self.a.shr_ri(true, Reg::Rdx, 2);
        self.a.and_rm(true, Reg::Rdx, Mem::disp(Reg::R15, OFF_IBL_MASK));
        self.a.shl_ri(true, Reg::Rdx, 4);
        self.a.add_rm(true, Reg::Rdx, Mem::disp(Reg::R15, OFF_IBL));
        self.a.cmp_mr(true, Mem::base(Reg::Rdx), Reg::Rax);
        let miss = self.a.label();
        self.a.jcc(Cc::Ne, miss);
        self.a.jmp_m(Mem::disp(Reg::Rdx, 8));

        self.a.bind(miss);
        self.a.mov_mr(true, Mem::disp(Reg::R15, OFF_PC), Reg::Rax);
        self.a.mov_mi32(true, Mem::disp(Reg::R15, OFF_EXIT), EXIT_INDIRECT as i32);
        self.emit_exit_to_dispatcher();
    }

    /// Emit a fallback call to `helper_interp_insn(cpu, insn, pc)`.
    fn emit_interp_fallback(&mut self, pc: u64, insn: u32, retired: u32) {
        self.interp_fallbacks += 1;
        self.materialize_flags();
        self.flush_and_invalidate();
        self.a.mov_rr(true, Reg::Rdi, Reg::R15);
        self.a.mov_ri32(Reg::Rsi, insn);
        self.emit_guest_addr(Reg::Rdx, pc);
        self.a.mov_rm(true, Reg::Rax, Mem::disp(Reg::R15, OFF_HELPERS));
        self.a.call_m(Mem::disp(Reg::Rax, 8)); // Helpers::interp_insn
        self.a.test_rr(true, Reg::Rax, Reg::Rax);
        let cont = self.a.label();
        self.a.jcc(Cc::E, cont);
        if retired > 0 {
            self.a.add_mi(true, Mem::disp(Reg::R15, OFF_INSNS), retired as i32);
        }
        self.emit_exit_to_dispatcher();
        self.a.bind(cont);
    }

    fn emit_cold_stubs(&mut self) {
        let stubs = std::mem::take(&mut self.cold_stubs);
        for (entry, pc, insn, resume) in stubs {
            self.a.bind(entry);
            self.a.mov_rr(true, Reg::Rdi, Reg::R15);
            self.a.mov_ri32(Reg::Rsi, insn);
            self.emit_guest_addr(Reg::Rdx, pc);
            self.a.mov_rm(true, Reg::Rax, Mem::disp(Reg::R15, OFF_HELPERS));
            self.a.call_m(Mem::disp(Reg::Rax, 8));
            self.a.jmp(resume);
        }
    }

    // ------------------------------------------------------------------ A64 instruction translation

    /// Translate one instruction at `pc`. Returns `true` if the block ended.
    fn translate_insn(&mut self, pc: u64, i: u32, retired: u32) -> bool {
        self.unpin_all();
        let op0 = bits(i, 28, 25);
        match op0 {
            0b1000 | 0b1001 => {
                if !self.tr_dp_imm(pc, i) {
                    self.emit_interp_fallback(pc, i, retired);
                }
                false
            }
            0b1010 | 0b1011 => self.tr_branch_sys(pc, i, retired),
            0b0100 | 0b0110 | 0b1100 | 0b1110 => {
                if !self.tr_ldst(pc, i) {
                    self.emit_interp_fallback(pc, i, retired);
                }
                false
            }
            0b0101 | 0b1101 => {
                if !self.tr_dp_reg(i) {
                    self.emit_interp_fallback(pc, i, retired);
                }
                false
            }
            0b0111 | 0b1111 => {
                if !self.tr_fp_simd(pc, i) {
                    self.emit_interp_fallback(pc, i, retired);
                }
                false
            }
            _ => {
                self.emit_interp_fallback(pc, i, retired);
                false
            }
        }
    }

    // ---- Data processing (immediate)

    fn tr_dp_imm(&mut self, pc: u64, i: u32) -> bool {
        let sf = bit(i, 31) == 1;
        let rd = bits(i, 4, 0);
        let rn = bits(i, 9, 5);
        match bits(i, 25, 23) {
            0b000 | 0b001 => {
                // ADR / ADRP
                if rd == 31 {
                    return true;
                }
                let imm = sext(((bits(i, 23, 5) << 2) | bits(i, 30, 29)) as u64, 21);
                let v = if sf {
                    (pc & !0xfff).wrapping_add((imm << 12) as u64)
                } else {
                    pc.wrapping_add(imm as u64)
                };
                let dst = self.gp_write(rd as u8);
                self.emit_guest_addr(dst, v);
                true
            }
            0b010 => {
                // ADD / ADDS / SUB / SUBS (immediate)
                let sub = bit(i, 30) == 1;
                let s = bit(i, 29) == 1;
                let mut imm = bits(i, 21, 10) as i32;
                if bit(i, 22) == 1 {
                    imm <<= 12;
                }
                if !s {
                    // Non-flag-setting: can use LEA if sf && imm != 0 without even touching flags!
                    if sf && rn == rd && imm == 0 {
                        return true;
                    }
                    let src = self.gp_read(rn as u8);
                    let dst = self.gp_write(rd as u8);
                    if sf {
                        let d = if sub { -imm } else { imm };
                        self.a.lea(dst, Mem::disp(src, d));
                    } else {
                        self.materialize_flags();
                        self.a.mov_rr(false, dst, src);
                        if imm != 0 {
                            if sub {
                                self.a.sub_ri(false, dst, imm);
                            } else {
                                self.a.add_ri(false, dst, imm);
                            }
                        }
                    }
                    return true;
                }
                // Flag-setting: ADDS / SUBS (overwrites flags -> discard old lazy flags!)
                self.flags = FlagState::Materialized;
                let src = self.gp_read(rn as u8); // rn=31 is SP!
                if rd == 31 {
                    // CMP / CMN
                    if sub {
                        self.a.cmp_ri(sf, src, imm);
                        self.flags = FlagState::HostSub;
                    } else {
                        self.a.mov_rr(sf, Reg::Rax, src);
                        self.a.add_ri(sf, Reg::Rax, imm);
                        self.flags = FlagState::HostAdd;
                    }
                } else {
                    let dst = self.gp_write(rd as u8);
                    self.a.mov_rr(sf, dst, src);
                    if sub {
                        self.a.sub_ri(sf, dst, imm);
                        self.flags = FlagState::HostSub;
                    } else {
                        self.a.add_ri(sf, dst, imm);
                        self.flags = FlagState::HostAdd;
                    }
                }
                true
            }
            0b100 => {
                // Logical (immediate): AND / ORR / EOR / ANDS
                let opc = bits(i, 30, 29);
                let n = bit(i, 22);
                if !sf && n == 1 {
                    return false;
                }
                let Some((imm, _)) = decode_bit_masks(n, bits(i, 15, 10), bits(i, 21, 16), true, if sf { 64 } else { 32 }) else {
                    return false;
                };
                let sets_flags = opc == 3;
                if sets_flags {
                    self.flags = FlagState::Materialized;
                } else {
                    self.materialize_flags();
                }
                let src = self.gp_read_zr(rn, Reg::Rax);
                let dst = if sets_flags && rd == 31 {
                    Reg::Rcx
                } else if !sets_flags {
                    self.gp_write(rd as u8) // rd=31 is SP for AND/ORR/EOR imm!
                } else {
                    self.gp_write(rd as u8)
                };
                self.a.mov_rr(sf, dst, src);
                let fits_i32 = (imm as i64) >= i32::MIN as i64 && (imm as i64) <= i32::MAX as i64;
                if fits_i32 {
                    match opc {
                        0 | 3 => self.a.and_ri(sf, dst, imm as i32),
                        1 => self.a.or_ri(sf, dst, imm as i32),
                        _ => self.a.xor_ri(sf, dst, imm as i32),
                    }
                } else {
                    self.a.mov_ri64(Reg::Rdx, imm);
                    match opc {
                        0 | 3 => self.a.and_rr(sf, dst, Reg::Rdx),
                        1 => self.a.or_rr(sf, dst, Reg::Rdx),
                        _ => self.a.xor_rr(sf, dst, Reg::Rdx),
                    }
                }
                if sets_flags {
                    self.flags = FlagState::HostLogic;
                }
                true
            }
            0b101 => {
                // MOVN / MOVZ / MOVK
                let opc = bits(i, 30, 29);
                let hw = bits(i, 22, 21);
                if (!sf && hw > 1) || opc == 1 {
                    return false;
                }
                if rd == 31 {
                    return true;
                }
                let imm = (bits(i, 20, 5) as u64) << (hw * 16);
                match opc {
                    0 => {
                        let v = if sf { !imm } else { (!imm) & 0xffff_ffff };
                        let dst = self.gp_write(rd as u8);
                        self.a.mov_ri64(dst, v);
                    }
                    2 => {
                        let dst = self.gp_write(rd as u8);
                        self.a.mov_ri64(dst, imm);
                    }
                    3 => {
                        self.materialize_flags();
                        let dst = self.gp_rw(rd as u8);
                        let clr = !(0xffffu64 << (hw * 16));
                        if !sf {
                            self.a.and_ri(false, dst, clr as i32);
                            if imm != 0 {
                                self.a.or_ri(false, dst, imm as i32);
                            }
                        } else {
                            self.a.mov_ri64(Reg::Rax, clr);
                            self.a.and_rr(true, dst, Reg::Rax);
                            if imm != 0 {
                                self.a.mov_ri64(Reg::Rax, imm);
                                self.a.or_rr(true, dst, Reg::Rax);
                            }
                        }
                    }
                    _ => return false,
                }
                true
            }
            0b110 => {
                // SBFM / BFM / UBFM
                let opc = bits(i, 30, 29);
                let n = bit(i, 22);
                let size = if sf { 64 } else { 32 };
                if (sf as u32) != n || opc == 3 {
                    return false;
                }
                if rd == 31 {
                    return true;
                }
                let immr = bits(i, 21, 16);
                let imms = bits(i, 15, 10);
                let Some((wmask, tmask)) = decode_bit_masks(n, imms, immr, false, size) else {
                    return false;
                };
                self.materialize_flags();
                let src = self.gp_read_zr(rn, Reg::Rax);
                // Fast paths for the ultra-common aliases!
                if opc == 2 {
                    // UBFM
                    let dst = self.gp_write(rd as u8);
                    if imms == size - 1 {
                        // LSR #immr
                        self.a.mov_rr(sf, dst, src);
                        if immr > 0 {
                            self.a.shr_ri(sf, dst, immr as u8);
                        }
                        return true;
                    }
                    if imms + 1 == immr {
                        // LSL #(size - immr)
                        self.a.mov_rr(sf, dst, src);
                        self.a.shl_ri(sf, dst, (size - immr) as u8);
                        return true;
                    }
                    if immr == 0 && imms == 7 {
                        self.a.movzx_rr8(dst, src);
                        return true;
                    }
                    if immr == 0 && imms == 15 {
                        self.a.movzx_rr16(dst, src);
                        return true;
                    }
                    // General UBFM: ror(src, immr) & (wmask & tmask)
                    self.a.mov_rr(sf, dst, src);
                    if immr > 0 {
                        self.a.ror_ri(sf, dst, immr as u8);
                    }
                    let m = wmask & tmask;
                    self.a.mov_ri64(Reg::Rdx, m);
                    self.a.and_rr(sf, dst, Reg::Rdx);
                    return true;
                }
                if opc == 0 {
                    // SBFM
                    let dst = self.gp_write(rd as u8);
                    if imms == size - 1 {
                        // ASR #immr
                        self.a.mov_rr(sf, dst, src);
                        if immr > 0 {
                            self.a.sar_ri(sf, dst, immr as u8);
                        }
                        return true;
                    }
                    if immr == 0 && imms == 7 {
                        self.a.movsx_rr8(sf, dst, src);
                        return true;
                    }
                    if immr == 0 && imms == 15 {
                        self.a.movsx_rr16(sf, dst, src);
                        return true;
                    }
                    if sf && immr == 0 && imms == 31 {
                        self.a.movsx_rr32(dst, src);
                        return true;
                    }
                    if imms >= immr {
                        // SBFX: shl (size - 1 - imms), sar (size - 1 - imms + immr)
                        let left = (size - 1 - imms) as u8;
                        let right = (size - 1 - imms + immr) as u8;
                        self.a.mov_rr(sf, dst, src);
                        if left > 0 {
                            self.a.shl_ri(sf, dst, left);
                        }
                        if right > 0 {
                            self.a.sar_ri(sf, dst, right);
                        }
                        return true;
                    }
                    return false;
                }
                // BFM (opc == 1)
                let dst = self.gp_rw(rd as u8);
                self.a.mov_rr(sf, Reg::Rcx, src);
                if immr > 0 {
                    self.a.ror_ri(sf, Reg::Rcx, immr as u8);
                }
                let wt = wmask & tmask;
                self.a.mov_ri64(Reg::Rdx, wt);
                self.a.and_rr(sf, Reg::Rcx, Reg::Rdx);
                self.a.mov_ri64(Reg::Rdx, !wt);
                self.a.and_rr(sf, dst, Reg::Rdx);
                self.a.or_rr(sf, dst, Reg::Rcx);
                true
            }
            _ => {
                // EXTR
                let size = if sf { 64 } else { 32 };
                let rm = bits(i, 20, 16);
                let lsb = bits(i, 15, 10);
                if bits(i, 30, 29) != 0 || bit(i, 22) != sf as u32 || bit(i, 21) != 0 || lsb >= size {
                    return false;
                }
                if rd == 31 {
                    return true;
                }
                self.materialize_flags();
                if rn == rm {
                    let src = self.gp_read_zr(rn, Reg::Rax);
                    let dst = self.gp_write(rd as u8);
                    self.a.mov_rr(sf, dst, src);
                    if lsb > 0 {
                        self.a.ror_ri(sf, dst, lsb as u8);
                    }
                    return true;
                }
                let hi = self.gp_read_zr(rn, Reg::Rax);
                let lo = self.gp_read_zr(rm, Reg::Rcx);
                let dst = self.gp_write(rd as u8);
                if lsb == 0 {
                    self.a.mov_rr(sf, dst, lo);
                } else {
                    self.a.mov_rr(sf, Reg::Rdx, hi);
                    self.a.mov_rr(sf, dst, lo);
                    self.a.shrd_rri(sf, dst, Reg::Rdx, lsb as u8);
                }
                true
            }
        }
    }

    // ---- Branches & System

    fn tr_branch_sys(&mut self, pc: u64, i: u32, retired: u32) -> bool {
        if bits(i, 30, 26) == 0b00101 {
            // B / BL
            let off = sext(bits(i, 25, 0) as u64, 26) << 2;
            if bit(i, 31) == 1 {
                let lr = self.gp_write(30);
                self.emit_guest_addr(lr, pc + 4);
            }
            let target = pc.wrapping_add(off as u64);
            self.emit_chain_exit(target, retired);
            return true;
        }
        if bits(i, 31, 24) == 0b0101_0100 {
            // B.cond
            let off = sext(bits(i, 23, 5) as u64, 19) << 2;
            let target = pc.wrapping_add(off as u64);
            let c = bits(i, 3, 0);
            if c == 14 || c == 15 {
                self.emit_chain_exit(target, retired);
                return true;
            }
            // Flush cached regs WITHOUT clobbering EFLAGS before branching!
            self.flush_regs_keep_flags();
            if let Some(cc) = self.test_cond(c) {
                let taken = self.a.label();
                self.a.jcc(cc, taken);
                // Fallthrough path: materialize flags (if lazy!) and exit to pc+4
                let saved_flags = self.flags;
                self.emit_chain_exit(pc + 4, retired);
                // Taken path: restore same FlagState so materialize_flags emits identically!
                self.flags = saved_flags;
                self.a.bind(taken);
                self.emit_chain_exit(target, retired);
            } else {
                self.emit_chain_exit(target, retired);
            }
            return true;
        }
        if bits(i, 30, 25) == 0b011010 {
            // CBZ / CBNZ
            let sf = bit(i, 31) == 1;
            let nz = bit(i, 24) == 1;
            let rt = bits(i, 4, 0);
            let off = sext(bits(i, 23, 5) as u64, 19) << 2;
            let target = pc.wrapping_add(off as u64);
            self.materialize_flags();
            let reg = self.gp_read_zr(rt, Reg::Rax);
            self.flush_regs_keep_flags();
            self.a.test_rr(sf, reg, reg);
            let taken = self.a.label();
            self.a.jcc(if nz { Cc::Ne } else { Cc::E }, taken);
            self.emit_chain_exit(pc + 4, retired);
            self.a.bind(taken);
            self.emit_chain_exit(target, retired);
            return true;
        }
        if bits(i, 30, 25) == 0b011011 {
            // TBZ / TBNZ
            let b = (bit(i, 31) << 5) | bits(i, 23, 19);
            let nz = bit(i, 24) == 1;
            let rt = bits(i, 4, 0);
            let off = sext(bits(i, 18, 5) as u64, 14) << 2;
            let target = pc.wrapping_add(off as u64);
            self.materialize_flags();
            let reg = self.gp_read_zr(rt, Reg::Rax);
            self.flush_regs_keep_flags();
            self.a.bt_ri(true, reg, b as u8);
            let taken = self.a.label();
            self.a.jcc(if nz { Cc::B } else { Cc::Ae }, taken);
            self.emit_chain_exit(pc + 4, retired);
            self.a.bind(taken);
            self.emit_chain_exit(target, retired);
            return true;
        }
        if bits(i, 31, 25) == 0b1101011 {
            // BR / BLR / RET + PAC variants
            let opc = bits(i, 24, 21);
            let op2 = bits(i, 20, 16);
            let op3 = bits(i, 15, 10);
            let rn = bits(i, 9, 5);
            let op4 = bits(i, 4, 0);
            if op2 == 0b11111 {
                let (src_reg, is_link, strip) = match opc {
                    0 | 1 | 2 => match op3 {
                        0 if op4 == 0 => (rn, opc == 1, false),
                        0b000010 | 0b000011 if opc == 2 && rn == 31 && op4 == 31 => (30, false, true),
                        0b000010 | 0b000011 if op4 == 31 => (rn, opc == 1, true),
                        _ => {
                            self.emit_interp_fallback(pc, i, retired);
                            return true;
                        }
                    },
                    8 | 9 if op3 == 0b000010 || op3 == 0b000011 => (rn, opc == 9, true),
                    _ => {
                        self.emit_interp_fallback(pc, i, retired);
                        return true;
                    }
                };
                self.materialize_flags();
                let t = self.gp_read_zr(src_reg, Reg::Rax);
                self.a.mov_rr(true, Reg::Rax, t);
                if strip {
                    self.a.mov_ri64(Reg::Rdx, 0x0000_7fff_ffff_ffff);
                    self.a.and_rr(true, Reg::Rax, Reg::Rdx);
                }
                if is_link {
                    let lr = self.gp_write(30);
                    self.emit_guest_addr(lr, pc + 4);
                }
                self.emit_indirect_exit(retired);
                return true;
            }
        }
        if bits(i, 31, 22) == 0b1101_0101_00 {
            // System instructions
            let l = bit(i, 21);
            let op0 = bits(i, 20, 19);
            let op1 = bits(i, 18, 16);
            let crn = bits(i, 15, 12);
            let crm = bits(i, 11, 8);
            let op2 = bits(i, 7, 5);
            let rt = bits(i, 4, 0);
            if op0 == 0 && l == 0 && crn == 2 && rt == 31 {
                let h = (crm << 3) | op2;
                match h {
                    0b0001_000 | 0b0001_100 | 0b0001_110 => {
                        // PACIA1716 / AUTIA1716 / AUTIB1716
                        self.materialize_flags();
                        let r = self.gp_rw(17);
                        self.a.mov_ri64(Reg::Rax, 0x0000_7fff_ffff_ffff);
                        self.a.and_rr(true, r, Reg::Rax);
                    }
                    0b0000_111 | 0b0011_101 | 0b0011_111 | 0b0011_100 | 0b0011_110 => {
                        // XPACLRI / AUTIASP / AUTIBSP / AUTIAZ / AUTIBZ
                        self.materialize_flags();
                        let r = self.gp_rw(30);
                        self.a.mov_ri64(Reg::Rax, 0x0000_7fff_ffff_ffff);
                        self.a.and_rr(true, r, Reg::Rax);
                    }
                    0b0000_010 | 0b0000_011 => self.a.pause(),
                    0b0000_001 => self.a.pause(), // YIELD
                    _ => {}                        // NOP, PACIASP, PACIBSP, BTI, CSDB, SEV...
                }
                return false;
            }
            if op0 == 0 && l == 0 && crn == 3 && rt == 31 {
                match op2 {
                    2 => {
                        // CLREX
                        self.a.mov_ri64(Reg::Rax, u64::MAX);
                        self.a.mov_mr(true, Mem::disp(Reg::R15, OFF_EXCL_ADDR), Reg::Rax);
                    }
                    4 | 5 | 6 => self.a.mfence(), // DSB / DMB / ISB
                    _ => {}
                }
                return false;
            }
            if op0 >= 2 {
                // MRS / MSR
                let id = interp::sysreg_id(op0, op1, crn, crm, op2);
                if l == 1 {
                    match id {
                        interp::SR_TPIDRRO => {
                            if rt != 31 {
                                let dst = self.gp_write(rt as u8);
                                self.a.mov_rm(true, dst, Mem::disp(Reg::R15, OFF_TPIDRRO));
                            }
                            return false;
                        }
                        interp::SR_TPIDR => {
                            if rt != 31 {
                                let dst = self.gp_write(rt as u8);
                                self.a.mov_rm(true, dst, Mem::disp(Reg::R15, OFF_TPIDR));
                            }
                            return false;
                        }
                        interp::SR_NZCV => {
                            self.materialize_flags();
                            if rt != 31 {
                                let dst = self.gp_write(rt as u8);
                                self.a.mov_rm(true, dst, Mem::disp(Reg::R15, OFF_NZCV));
                            }
                            return false;
                        }
                        interp::SR_FPCR => {
                            if rt != 31 {
                                let dst = self.gp_write(rt as u8);
                                self.a.mov_rm(true, dst, Mem::disp(Reg::R15, OFF_FPCR));
                            }
                            return false;
                        }
                        interp::SR_CNTFRQ => {
                            if rt != 31 {
                                let dst = self.gp_write(rt as u8);
                                self.a.mov_ri64(dst, interp::CNTFRQ);
                            }
                            return false;
                        }
                        interp::SR_CNTVCT | interp::SR_CNTPCT | interp::SR_CNTVCTSS | interp::SR_CNTPCTSS => {
                            self.materialize_flags();
                            self.flush_and_invalidate();
                            self.a.mov_rm(true, Reg::Rax, Mem::disp(Reg::R15, OFF_HELPERS));
                            self.a.call_m(Mem::disp(Reg::Rax, 16)); // helper_cntvct
                            if rt != 31 {
                                let dst = self.gp_write(rt as u8);
                                self.a.mov_rr(true, dst, Reg::Rax);
                            }
                            return false;
                        }
                        interp::SR_DCZID => {
                            if rt != 31 {
                                let dst = self.gp_write(rt as u8);
                                self.a.mov_ri64(dst, 4);
                            }
                            return false;
                        }
                        interp::SR_CTR => {
                            if rt != 31 {
                                let dst = self.gp_write(rt as u8);
                                self.a.mov_ri64(dst, 0x8444_c004);
                            }
                            return false;
                        }
                        _ => {}
                    }
                } else {
                    match id {
                        interp::SR_TPIDR => {
                            let src = self.gp_read_zr(rt, Reg::Rax);
                            self.a.mov_mr(true, Mem::disp(Reg::R15, OFF_TPIDR), src);
                            return false;
                        }
                        interp::SR_NZCV => {
                            self.flags = FlagState::Materialized;
                            let src = self.gp_read_zr(rt, Reg::Rax);
                            self.a.mov_rr(true, Reg::Rcx, src);
                            self.a.and_ri(true, Reg::Rcx, 0xf000_0000u32 as i32);
                            self.a.mov_mr(true, Mem::disp(Reg::R15, OFF_NZCV), Reg::Rcx);
                            return false;
                        }
                        _ => {}
                    }
                }
            }
            if op0 == 1 && l == 0 && op1 == 3 && crn == 7 && crm == 4 && op2 == 1 {
                // DC ZVA: zero 64-byte aligned block inline!
                self.materialize_flags();
                let addr = self.gp_read_zr(rt, Reg::Rax);
                self.a.mov_rr(true, Reg::Rax, addr);
                self.a.and_ri(true, Reg::Rax, -64);
                self.a.pxor(Xmm::Xmm14, Xmm::Xmm14);
                self.a.movdqu_mx(Mem::disp(Reg::Rax, 0), Xmm::Xmm14);
                self.a.movdqu_mx(Mem::disp(Reg::Rax, 16), Xmm::Xmm14);
                self.a.movdqu_mx(Mem::disp(Reg::Rax, 32), Xmm::Xmm14);
                self.a.movdqu_mx(Mem::disp(Reg::Rax, 48), Xmm::Xmm14);
                return false;
            }
        }
        // Fallback (SVC, BRK, HLT, IC IVAU, rare sysregs, etc.)
        self.emit_interp_fallback(pc, i, retired);
        bits(i, 31, 24) == 0b1101_0100 // SVC/BRK/HLT end the block
    }

    // ---- Data processing (register)

    fn emit_shift_into(&mut self, dst: Reg, src: Reg, ty: u32, amt: u32, sf: bool) {
        self.a.mov_rr(sf, dst, src);
        let size = if sf { 64 } else { 32 };
        let amt = (amt % size) as u8;
        if amt == 0 {
            return;
        }
        match ty {
            0 => self.a.shl_ri(sf, dst, amt),
            1 => self.a.shr_ri(sf, dst, amt),
            2 => self.a.sar_ri(sf, dst, amt),
            _ => self.a.ror_ri(sf, dst, amt),
        }
    }

    fn emit_extend_into(&mut self, dst: Reg, src: Reg, option: u32, shift: u32) {
        match option {
            0 => self.a.movzx_rr8(dst, src),
            1 => self.a.movzx_rr16(dst, src),
            2 => self.a.mov_rr(false, dst, src),
            3 => self.a.mov_rr(true, dst, src),
            4 => self.a.movsx_rr8(true, dst, src),
            5 => self.a.movsx_rr16(true, dst, src),
            6 => self.a.movsx_rr32(dst, src),
            _ => self.a.mov_rr(true, dst, src),
        }
        if shift > 0 {
            self.a.shl_ri(true, dst, shift as u8);
        }
    }

    fn tr_dp_reg(&mut self, i: u32) -> bool {
        let sf = bit(i, 31) == 1;
        let rd = bits(i, 4, 0);
        let rn = bits(i, 9, 5);
        let rm = bits(i, 20, 16);
        let op1 = bit(i, 28);
        let op2 = bits(i, 24, 21);

        if op1 == 0 {
            if op2 & 0b1000 == 0 {
                // Logical (shifted register)
                let opc = bits(i, 30, 29);
                let sh = bits(i, 23, 22);
                let n = bit(i, 21) == 1;
                let imm6 = bits(i, 15, 10);
                if !sf && imm6 >= 32 {
                    return false;
                }
                let sets_flags = opc == 3;
                // Ultra-common fast path: MOV Rd, Rm (ORR Xd, XZR, Xm, LSL #0) — does NOT touch flags!
                if opc == 1 && !n && rn == 31 && imm6 == 0 {
                    if rd != 31 {
                        let src = self.gp_read_zr(rm, Reg::Rax);
                        let dst = self.gp_write(rd as u8);
                        self.a.mov_rr(sf, dst, src);
                    }
                    return true;
                }
                if sets_flags {
                    self.flags = FlagState::Materialized;
                } else {
                    self.materialize_flags();
                }
                let rhs = self.gp_read_zr(rm, Reg::Rcx);
                self.emit_shift_into(Reg::Rcx, rhs, sh, imm6, sf);
                if n {
                    self.a.not_r(sf, Reg::Rcx);
                }
                let lhs = self.gp_read_zr(rn, Reg::Rax);
                let dst = if rd == 31 { Reg::Rdx } else { self.gp_write(rd as u8) };
                self.a.mov_rr(sf, dst, lhs);
                match opc {
                    0 | 3 => self.a.and_rr(sf, dst, Reg::Rcx),
                    1 => self.a.or_rr(sf, dst, Reg::Rcx),
                    _ => self.a.xor_rr(sf, dst, Reg::Rcx),
                }
                if sets_flags {
                    self.flags = FlagState::HostLogic;
                }
                return true;
            }
            // Add/Sub (shifted or extended register)
            let sub = bit(i, 30) == 1;
            let s = bit(i, 29) == 1;
            let extended = op2 & 1 == 1;
            if s {
                self.flags = FlagState::Materialized;
            } else {
                self.materialize_flags();
            }
            if !extended {
                let sh = bits(i, 23, 22);
                let imm6 = bits(i, 15, 10);
                if sh == 3 || (!sf && imm6 >= 32) {
                    return false;
                }
                let rhs = self.gp_read_zr(rm, Reg::Rcx);
                self.emit_shift_into(Reg::Rcx, rhs, sh, imm6, sf);
                let lhs = self.gp_read_zr(rn, Reg::Rax);
                if s && rd == 31 {
                    if sub {
                        self.a.cmp_rr(sf, lhs, Reg::Rcx);
                        self.flags = FlagState::HostSub;
                    } else {
                        self.a.mov_rr(sf, Reg::Rdx, lhs);
                        self.a.add_rr(sf, Reg::Rdx, Reg::Rcx);
                        self.flags = FlagState::HostAdd;
                    }
                } else {
                    let dst = if rd == 31 { Reg::Rdx } else { self.gp_write(rd as u8) };
                    self.a.mov_rr(sf, dst, lhs);
                    if sub {
                        self.a.sub_rr(sf, dst, Reg::Rcx);
                    } else {
                        self.a.add_rr(sf, dst, Reg::Rcx);
                    }
                    if s {
                        self.flags = if sub { FlagState::HostSub } else { FlagState::HostAdd };
                    }
                }
                return true;
            } else {
                let imm3 = bits(i, 12, 10);
                if imm3 > 4 || bits(i, 23, 22) != 0 {
                    return false;
                }
                let opt = bits(i, 15, 13);
                let rhs = self.gp_read_zr(rm, Reg::Rcx);
                self.emit_extend_into(Reg::Rcx, rhs, opt, imm3);
                let lhs = self.gp_read(rn as u8); // rn=31 is SP
                if s && rd == 31 {
                    if sub {
                        self.a.cmp_rr(sf, lhs, Reg::Rcx);
                        self.flags = FlagState::HostSub;
                    } else {
                        self.a.mov_rr(sf, Reg::Rdx, lhs);
                        self.a.add_rr(sf, Reg::Rdx, Reg::Rcx);
                        self.flags = FlagState::HostAdd;
                    }
                } else {
                    let dst = if s && rd == 31 { Reg::Rdx } else { self.gp_write(rd as u8) };
                    self.a.mov_rr(sf, dst, lhs);
                    if sub {
                        self.a.sub_rr(sf, dst, Reg::Rcx);
                    } else {
                        self.a.add_rr(sf, dst, Reg::Rcx);
                    }
                    if s {
                        self.flags = if sub { FlagState::HostSub } else { FlagState::HostAdd };
                    }
                }
                return true;
            }
        }

        // op1 == 1
        match op2 {
            0b0000 => {
                // ADC / ADCS / SBC / SBCS
                if bits(i, 15, 10) != 0 {
                    return false;
                }
                let sub = bit(i, 30) == 1;
                let s = bit(i, 29) == 1;
                self.materialize_flags();
                let lhs = self.gp_read_zr(rn, Reg::Rax);
                let rhs = self.gp_read_zr(rm, Reg::Rcx);
                self.a.mov_rr(sf, Reg::Rdx, lhs);
                self.a.mov_rr(sf, Reg::Rcx, rhs);
                // Put ARM Carry into x86 CF:
                // For ADC: x86 CF = ARM C
                // For SBC: x86 CF (borrow) = !ARM C
                self.a.mov_rm(false, Reg::Rax, Mem::disp(Reg::R15, OFF_NZCV));
                self.a.bt_ri(false, Reg::Rax, 29); // CF = ARM C
                if sub {
                    self.a.cmc(); // CF = !ARM C
                    self.a.sbb_rr(sf, Reg::Rdx, Reg::Rcx);
                    if s {
                        self.flags = FlagState::HostSub;
                    }
                } else {
                    self.a.adc_rr(sf, Reg::Rdx, Reg::Rcx);
                    if s {
                        self.flags = FlagState::HostAdd;
                    }
                }
                if rd != 31 {
                    let dst = self.gp_write(rd as u8);
                    self.a.mov_rr(sf, dst, Reg::Rdx);
                }
                true
            }
            0b0010 => {
                // CCMP / CCMN (register & immediate)
                if bit(i, 10) != 0 || bit(i, 4) != 0 || bit(i, 29) == 0 {
                    return false;
                }
                let sub = bit(i, 30) == 1;
                let is_imm = bit(i, 11) == 1;
                let cond = bits(i, 15, 12);
                let nzcv_imm = (bits(i, 3, 0) as u32) << 28;
                let cc = self.test_cond(cond);
                let lhs = self.gp_read_zr(rn, Reg::Rax);
                let rhs_reg = if is_imm { Reg::Rcx } else { self.gp_read_zr(rm, Reg::Rcx) };
                if let Some(cc) = cc {
                    let do_else = self.a.label();
                    let done = self.a.label();
                    self.a.jcc(cc.invert(), do_else);
                    // Condition held: compare lhs and rhs
                    if is_imm {
                        if sub {
                            self.a.cmp_ri(sf, lhs, rm as i32);
                            self.flags = FlagState::HostSub;
                        } else {
                            self.a.mov_rr(sf, Reg::Rax, lhs);
                            self.a.add_ri(sf, Reg::Rax, rm as i32);
                            self.flags = FlagState::HostAdd;
                        }
                    } else if sub {
                        self.a.cmp_rr(sf, lhs, rhs_reg);
                        self.flags = FlagState::HostSub;
                    } else {
                        self.a.mov_rr(sf, Reg::Rax, lhs);
                        self.a.add_rr(sf, Reg::Rax, rhs_reg);
                        self.flags = FlagState::HostAdd;
                    }
                    self.materialize_flags();
                    self.a.jmp(done);
                    self.a.bind(do_else);
                    self.a.mov_ri32(Reg::Rax, nzcv_imm);
                    self.a.mov_mr(true, Mem::disp(Reg::R15, OFF_NZCV), Reg::Rax);
                    self.a.bind(done);
                } else {
                    if is_imm {
                        if sub {
                            self.a.cmp_ri(sf, lhs, rm as i32);
                            self.flags = FlagState::HostSub;
                        } else {
                            self.a.mov_rr(sf, Reg::Rax, lhs);
                            self.a.add_ri(sf, Reg::Rax, rm as i32);
                            self.flags = FlagState::HostAdd;
                        }
                    } else if sub {
                        self.a.cmp_rr(sf, lhs, rhs_reg);
                        self.flags = FlagState::HostSub;
                    } else {
                        self.a.mov_rr(sf, Reg::Rax, lhs);
                        self.a.add_rr(sf, Reg::Rax, rhs_reg);
                        self.flags = FlagState::HostAdd;
                    }
                }
                true
            }
            0b0100 => {
                // CSEL / CSINC / CSINV / CSNEG
                if bit(i, 29) != 0 || bit(i, 11) != 0 {
                    return false;
                }
                if rd == 31 {
                    return true;
                }
                let o = (bit(i, 30) << 1) | bit(i, 10);
                let cond = bits(i, 15, 12);
                // Only o == 3 (CSNEG) or 32-bit CSINC touches flags -> materialize first!
                // Also materialize before loading Rax/Rcx if test_cond would need to materialize (which clobbers Rax/Rcx).
                let test_needs_mat = match self.flags {
                    FlagState::HostAdd => cond == 8 || cond == 9,
                    FlagState::HostLogic => matches!(cond, 2 | 3 | 6 | 7 | 8 | 9),
                    _ => false,
                };
                if o == 3 || (o == 1 && !sf) || test_needs_mat {
                    self.materialize_flags();
                }
                let lhs = self.gp_read_zr(rn, Reg::Rax);
                let rhs = self.gp_read_zr(rm, Reg::Rcx);
                match o {
                    0 => self.a.mov_rr(sf, Reg::Rcx, rhs),
                    1 => {
                        if sf {
                            self.a.lea(Reg::Rcx, Mem::disp(rhs, 1));
                        } else {
                            self.a.mov_rr(false, Reg::Rcx, rhs);
                            self.a.inc_r(false, Reg::Rcx);
                        }
                    }
                    2 => {
                        self.a.mov_rr(sf, Reg::Rcx, rhs);
                        self.a.not_r(sf, Reg::Rcx);
                    }
                    _ => {
                        self.a.mov_rr(sf, Reg::Rcx, rhs);
                        self.a.neg_r(sf, Reg::Rcx);
                    }
                }
                // Note: if lhs was Rax (rn==31) and test_cond uses Rax (Materialized), preserve lhs in a safe way!
                // If rn == 31 and flags == Materialized, re-zero Rax or materialize into dst first!
                let dst = self.gp_write(rd as u8);
                if let Some(cc) = self.test_cond(cond) {
                    // test_cond may clobber Rax/Rdx (never Rcx or GP_POOL)!
                    let lhs_reg = if rn == 31 {
                        self.a.mov_ri64(Reg::Rax, 0);
                        Reg::Rax
                    } else {
                        lhs
                    };
                    if dst == lhs_reg {
                        // dst already has lhs; cmov if !cond -> rcx
                        if !sf {
                            self.a.mov_rr(false, dst, dst); // zero-extend upper 32 bits even when cond holds
                        }
                        self.a.cmovcc(sf, cc.invert(), dst, Reg::Rcx);
                    } else {
                        self.a.mov_rr(sf, dst, Reg::Rcx);
                        self.a.cmovcc(sf, cc, dst, lhs_reg);
                    }
                } else {
                    self.a.mov_rr(sf, dst, lhs);
                }
                true
            }
            0b0110 => {
                if bit(i, 30) == 1 {
                    self.tr_dp1(i)
                } else {
                    self.tr_dp2(i)
                }
            }
            _ if op2 & 0b1000 != 0 => self.tr_dp3(i),
            _ => false,
        }
    }

    fn tr_dp1(&mut self, i: u32) -> bool {
        let sf = bit(i, 31) == 1;
        let rd = bits(i, 4, 0);
        let rn = bits(i, 9, 5);
        let opcode2 = bits(i, 20, 16);
        let opcode = bits(i, 15, 10);
        if bit(i, 29) != 0 {
            return false;
        }
        if opcode2 == 1 {
            // PAC / AUT / XPAC
            if !sf {
                return false;
            }
            if rd == 31 {
                return true;
            }
            match opcode {
                0..=3 => return true, // PAC*: unsigned nop
                4..=17 => {
                    self.materialize_flags();
                    let r = self.gp_rw(rd as u8);
                    self.a.mov_ri64(Reg::Rax, 0x0000_7fff_ffff_ffff);
                    self.a.and_rr(true, r, Reg::Rax);
                    return true;
                }
                _ => return false,
            }
        }
        if opcode2 != 0 {
            return false;
        }
        if rd == 31 {
            return true;
        }
        match (opcode, sf) {
            (2, false) | (3, true) => {
                // REV (32 / 64)
                let src = self.gp_read_zr(rn, Reg::Rax);
                let dst = self.gp_write(rd as u8);
                self.a.mov_rr(sf, dst, src);
                self.a.bswap(sf, dst);
                true
            }
            (4, _) => {
                // CLZ (via BSR + zero guard; works on every x86_64 CPU)
                self.materialize_flags();
                let src = self.gp_read_zr(rn, Reg::Rax);
                let dst = self.gp_write(rd as u8);
                let is_zero = self.a.label();
                let done = self.a.label();
                self.a.test_rr(sf, src, src);
                self.a.jcc(Cc::E, is_zero);
                self.a.bsr(sf, Reg::Rcx, src);
                self.a.mov_ri32(dst, if sf { 63 } else { 31 });
                self.a.sub_rr(false, dst, Reg::Rcx);
                self.a.jmp(done);
                self.a.bind(is_zero);
                self.a.mov_ri32(dst, if sf { 64 } else { 32 });
                self.a.bind(done);
                true
            }
            _ => false, // RBIT, REV16, REV32(64), CLS -> fast interp fallback
        }
    }

    fn tr_dp2(&mut self, i: u32) -> bool {
        let sf = bit(i, 31) == 1;
        let rd = bits(i, 4, 0);
        let rn = bits(i, 9, 5);
        let rm = bits(i, 20, 16);
        let opcode = bits(i, 15, 10);
        if bit(i, 29) != 0 {
            return false;
        }
        if rd == 31 {
            return true;
        }
        match opcode {
            2 | 3 => {
                // UDIV / SDIV
                self.materialize_flags();
                let a = self.gp_read_zr(rn, Reg::Rax);
                let b = self.gp_read_zr(rm, Reg::Rcx);
                self.a.mov_rr(sf, Reg::Rax, a);
                self.a.mov_rr(sf, Reg::Rcx, b);
                let div_zero = self.a.label();
                let done = self.a.label();
                self.a.test_rr(sf, Reg::Rcx, Reg::Rcx);
                self.a.jcc(Cc::E, div_zero);
                if opcode == 2 {
                    self.a.xor_rr(false, Reg::Rdx, Reg::Rdx);
                    self.a.div_r(sf, Reg::Rcx);
                } else {
                    let neg1 = self.a.label();
                    self.a.cmp_ri(sf, Reg::Rcx, -1);
                    self.a.jcc(Cc::E, neg1);
                    if sf {
                        self.a.cqo();
                    } else {
                        self.a.cdq();
                    }
                    self.a.idiv_r(sf, Reg::Rcx);
                    self.a.jmp(done);
                    self.a.bind(neg1);
                    self.a.neg_r(sf, Reg::Rax);
                }
                self.a.jmp(done);
                self.a.bind(div_zero);
                self.a.xor_rr(false, Reg::Rax, Reg::Rax);
                self.a.bind(done);
                let dst = self.gp_write(rd as u8);
                self.a.mov_rr(sf, dst, Reg::Rax);
                true
            }
            8..=11 => {
                // LSLV / LSRV / ASRV / RORV
                self.materialize_flags();
                let a = self.gp_read_zr(rn, Reg::Rax);
                let b = self.gp_read_zr(rm, Reg::Rcx);
                self.a.mov_rr(false, Reg::Rcx, b); // x86 masks CL by 31/63 automatically — exact A64 match!
                let dst = self.gp_write(rd as u8);
                self.a.mov_rr(sf, dst, a);
                match opcode {
                    8 => self.a.shl_cl(sf, dst),
                    9 => self.a.shr_cl(sf, dst),
                    10 => self.a.sar_cl(sf, dst),
                    _ => self.a.ror_cl(sf, dst),
                }
                true
            }
            _ => false, // CRC32, PACGA -> interp fallback
        }
    }

    fn tr_dp3(&mut self, i: u32) -> bool {
        let sf = bit(i, 31) == 1;
        let rd = bits(i, 4, 0);
        let rn = bits(i, 9, 5);
        let rm = bits(i, 20, 16);
        let ra = bits(i, 14, 10);
        let o0 = bit(i, 15);
        let op31 = bits(i, 23, 21);
        if bits(i, 30, 29) != 0 {
            return false;
        }
        if rd == 31 {
            return true;
        }
        self.materialize_flags();
        let n = self.gp_read_zr(rn, Reg::Rax);
        let m = self.gp_read_zr(rm, Reg::Rcx);
        match (op31, sf) {
            (0, _) => {
                // MADD / MSUB (and MUL / MNEG when ra == 31)
                self.a.mov_rr(sf, Reg::Rdx, n);
                self.a.imul_rr(sf, Reg::Rdx, m);
                if ra == 31 {
                    let dst = self.gp_write(rd as u8);
                    self.a.mov_rr(sf, dst, Reg::Rdx);
                    if o0 == 1 {
                        self.a.neg_r(sf, dst);
                    }
                } else {
                    let acc = self.gp_read(ra as u8);
                    let dst = self.gp_write(rd as u8);
                    self.a.mov_rr(sf, dst, acc);
                    if o0 == 0 {
                        self.a.add_rr(sf, dst, Reg::Rdx);
                    } else {
                        self.a.sub_rr(sf, dst, Reg::Rdx);
                    }
                }
                true
            }
            (1, true) => {
                // SMADDL / SMSUBL
                self.a.movsx_rr32(Reg::Rdx, n);
                self.a.movsx_rr32(Reg::Rcx, m);
                self.a.imul_rr(true, Reg::Rdx, Reg::Rcx);
                let acc = self.gp_read_zr(ra, Reg::Rax);
                let dst = self.gp_write(rd as u8);
                self.a.mov_rr(true, dst, acc);
                if o0 == 0 {
                    self.a.add_rr(true, dst, Reg::Rdx);
                } else {
                    self.a.sub_rr(true, dst, Reg::Rdx);
                }
                true
            }
            (5, true) => {
                // UMADDL / UMSUBL
                self.a.mov_rr(false, Reg::Rdx, n);
                self.a.mov_rr(false, Reg::Rcx, m);
                self.a.imul_rr(true, Reg::Rdx, Reg::Rcx);
                let acc = self.gp_read_zr(ra, Reg::Rax);
                let dst = self.gp_write(rd as u8);
                self.a.mov_rr(true, dst, acc);
                if o0 == 0 {
                    self.a.add_rr(true, dst, Reg::Rdx);
                } else {
                    self.a.sub_rr(true, dst, Reg::Rdx);
                }
                true
            }
            (2, true) if o0 == 0 => {
                // SMULH
                self.a.mov_rr(true, Reg::Rax, n);
                self.a.imul_r(true, m);
                let dst = self.gp_write(rd as u8);
                self.a.mov_rr(true, dst, Reg::Rdx);
                true
            }
            (6, true) if o0 == 0 => {
                // UMULH
                self.a.mov_rr(true, Reg::Rax, n);
                self.a.mul_r(true, m);
                let dst = self.gp_write(rd as u8);
                self.a.mov_rr(true, dst, Reg::Rdx);
                true
            }
            _ => false,
        }
    }

    // ---- Loads and Stores

    fn tr_ldst(&mut self, pc: u64, i: u32) -> bool {
        let op0 = bits(i, 31, 28);
        let v = bit(i, 26);
        let op2 = bits(i, 24, 23);
        let op4 = bits(i, 11, 10);

        if op0 & 0b1011 == 0 && v == 1 {
            return false; // Advanced SIMD LD1-LD4/ST1-ST4 -> interp
        }
        if op0 & 0b0011 == 0 && v == 0 && op2 & 2 == 0 && bits(i, 29, 24) == 0b001000 {
            return self.tr_ldst_excl(i);
        }
        if bits(i, 29, 24) == 0b011001 && bit(i, 21) == 0 && op4 == 0 {
            return self.tr_ldapur(i);
        }
        if bits(i, 29, 27) == 0b011 && bits(i, 25, 24) == 0b00 {
            return self.tr_ld_literal(pc, i);
        }
        if bits(i, 29, 27) == 0b101 {
            return self.tr_ldst_pair(i);
        }
        if bits(i, 29, 27) == 0b111 {
            if bits(i, 25, 24) == 0b01 {
                let imm = bits(i, 21, 10) as i32;
                return self.tr_ldst_reg(i, LdMode::UImm(imm));
            }
            if bit(i, 21) == 0 {
                let imm9 = sext(bits(i, 20, 12) as u64, 9) as i32;
                return match op4 {
                    0 | 2 => self.tr_ldst_reg(i, LdMode::Unscaled(imm9)),
                    1 => self.tr_ldst_reg(i, LdMode::Post(imm9)),
                    _ => self.tr_ldst_reg(i, LdMode::Pre(imm9)),
                };
            }
            match op4 {
                0 if v == 0 => return self.tr_atomic(i),
                2 => return self.tr_ldst_reg(i, LdMode::RegOff),
                1 | 3 if v == 0 && bits(i, 31, 30) == 3 => {
                    // LDRAA / LDRAB
                    let s = bit(i, 22);
                    let imm = (sext(((s << 9) | bits(i, 20, 12)) as u64, 10) << 3) as i32;
                    let rn = bits(i, 9, 5);
                    let rt = bits(i, 4, 0);
                    self.materialize_flags();
                    let base = self.gp_read(rn as u8);
                    self.a.mov_rr(true, Reg::Rax, base);
                    self.a.mov_ri64(Reg::Rdx, 0x0000_7fff_ffff_ffff);
                    self.a.and_rr(true, Reg::Rax, Reg::Rdx);
                    if imm != 0 {
                        self.a.lea(Reg::Rax, Mem::disp(Reg::Rax, imm));
                    }
                    if bit(i, 11) == 1 {
                        let wb = self.gp_write(rn as u8);
                        self.a.mov_rr(true, wb, Reg::Rax);
                    }
                    if rt != 31 {
                        let dst = self.gp_write(rt as u8);
                        self.a.mov_rm(true, dst, Mem::base(Reg::Rax));
                    }
                    return true;
                }
                _ => {}
            }
        }
        false
    }

    fn emit_gp_load(&mut self, rt: u32, m: Mem, size: u32, opc: u32) -> bool {
        match opc {
            1 => {
                // Zero-extending load
                if rt == 31 {
                    self.a.mov_rm(false, Reg::Rax, m); // still fault if bad addr
                    return true;
                }
                let dst = self.gp_write(rt as u8);
                match size {
                    0 => self.a.movzx_rm8(dst, m),
                    1 => self.a.movzx_rm16(dst, m),
                    2 => self.a.mov_rm(false, dst, m),
                    _ => self.a.mov_rm(true, dst, m),
                }
                true
            }
            2 => {
                if size == 3 {
                    return true; // PRFM hint
                }
                if rt == 31 {
                    return true;
                }
                let dst = self.gp_write(rt as u8);
                match size {
                    0 => self.a.movsx_rm8(true, dst, m),
                    1 => self.a.movsx_rm16(true, dst, m),
                    _ => self.a.movsx_rm32(dst, m),
                }
                true
            }
            3 => {
                if size >= 2 {
                    return false;
                }
                if rt == 31 {
                    return true;
                }
                let dst = self.gp_write(rt as u8);
                match size {
                    0 => self.a.movsx_rm8(false, dst, m),
                    _ => self.a.movsx_rm16(false, dst, m),
                }
                true
            }
            _ => false,
        }
    }

    fn emit_gp_store(&mut self, rt: u32, m: Mem, size: u32) {
        let src = self.gp_read_zr(rt, Reg::Rcx);
        match size {
            0 => self.a.mov_mr8(m, src),
            1 => self.a.mov_mr16(m, src),
            2 => self.a.mov_mr(false, m, src),
            _ => self.a.mov_mr(true, m, src),
        }
    }

    fn emit_vec_load(&mut self, rt: u32, m: Mem, scale: u32) {
        let dst = self.xmm_write(rt as u8);
        match scale {
            0 => {
                self.a.movzx_rm8(Reg::Rcx, m);
                self.a.movq_xr(dst, Reg::Rcx);
            }
            1 => {
                self.a.movzx_rm16(Reg::Rcx, m);
                self.a.movq_xr(dst, Reg::Rcx);
            }
            2 => {
                self.a.mov_rm(false, Reg::Rcx, m);
                self.a.movq_xr(dst, Reg::Rcx);
            }
            3 => {
                self.a.mov_rm(true, Reg::Rcx, m);
                self.a.movq_xr(dst, Reg::Rcx);
            }
            _ => self.a.movdqu_xm(dst, m),
        }
    }

    fn emit_vec_store(&mut self, rt: u32, m: Mem, scale: u32) {
        let src = self.xmm_read(rt as u8);
        match scale {
            0 => {
                self.a.movq_rx(Reg::Rcx, src);
                self.a.mov_mr8(m, Reg::Rcx);
            }
            1 => {
                self.a.movq_rx(Reg::Rcx, src);
                self.a.mov_mr16(m, Reg::Rcx);
            }
            2 => self.a.movss_mx(m, src),
            3 => self.a.movsd_mx(m, src),
            _ => self.a.movdqu_mx(m, src),
        }
    }

    fn tr_ldst_reg(&mut self, i: u32, mode: LdMode) -> bool {
        let size = bits(i, 31, 30);
        let v = bit(i, 26) == 1;
        let opc = bits(i, 23, 22);
        let rn = bits(i, 9, 5);
        let rt = bits(i, 4, 0);
        let scale = if v && opc & 2 != 0 {
            if size != 0 {
                return false;
            }
            4
        } else {
            size
        };

        let base = self.gp_read(rn as u8);
        let (mem, wb_disp) = match mode {
            LdMode::UImm(imm) => (Mem::disp(base, imm << scale), None),
            LdMode::Unscaled(imm) => (Mem::disp(base, imm), None),
            LdMode::Pre(imm) => (Mem::disp(base, imm), Some(imm)),
            LdMode::Post(imm) => (Mem::base(base), Some(imm)),
            LdMode::RegOff => {
                let option = bits(i, 15, 13);
                if option & 2 == 0 {
                    return false;
                }
                let sh = if bit(i, 12) == 1 { scale } else { 0 };
                let rm = bits(i, 20, 16);
                let idx = self.gp_read_zr(rm, Reg::Rax);
                if option == 3 && sh <= 3 {
                    // UXTX/LSL with scale 1/2/4/8: single SIB operand, doesn't touch flags!
                    if idx != Reg::Rsp {
                        (Mem::sib(base, idx, 1u8 << sh, 0), None)
                    } else {
                        self.a.mov_rr(true, Reg::Rax, idx);
                        (Mem::sib(base, Reg::Rax, 1u8 << sh, 0), None)
                    }
                } else {
                    self.materialize_flags();
                    let idx = self.gp_read_zr(rm, Reg::Rax);
                    self.emit_extend_into(Reg::Rax, idx, option, sh);
                    self.a.add_rr(true, Reg::Rax, base);
                    (Mem::base(Reg::Rax), None)
                }
            }
        };

        // Note: if load destination == rn and writeback is present, save addr / handle carefully
        if let Some(d) = wb_disp {
            self.a.lea(Reg::Rdx, Mem::disp(base, d));
        }

        if v {
            if opc & 1 == 1 {
                self.emit_vec_load(rt, mem, scale);
            } else {
                self.emit_vec_store(rt, mem, scale);
            }
        } else if opc == 0 {
            self.emit_gp_store(rt, mem, size);
        } else if !self.emit_gp_load(rt, mem, size, opc) {
            return false;
        }

        if wb_disp.is_some() {
            let wb = self.gp_write(rn as u8);
            self.a.mov_rr(true, wb, Reg::Rdx);
        }
        true
    }

    fn tr_ld_literal(&mut self, pc: u64, i: u32) -> bool {
        let opc = bits(i, 31, 30);
        let v = bit(i, 26) == 1;
        let rt = bits(i, 4, 0);
        let addr = pc.wrapping_add((sext(bits(i, 23, 5) as u64, 19) << 2) as u64);
        self.emit_guest_addr(Reg::Rax, addr);
        let m = Mem::base(Reg::Rax);
        if v {
            if opc > 2 {
                return false;
            }
            self.emit_vec_load(rt, m, 2 + opc);
        } else {
            match opc {
                0 => {
                    if rt != 31 {
                        let d = self.gp_write(rt as u8);
                        self.a.mov_rm(false, d, m);
                    }
                }
                1 => {
                    if rt != 31 {
                        let d = self.gp_write(rt as u8);
                        self.a.mov_rm(true, d, m);
                    }
                }
                2 => {
                    if rt != 31 {
                        let d = self.gp_write(rt as u8);
                        self.a.movsx_rm32(d, m);
                    }
                }
                _ => {}
            }
        }
        true
    }

    fn tr_ldst_pair(&mut self, i: u32) -> bool {
        let opc = bits(i, 31, 30);
        let v = bit(i, 26) == 1;
        let mode = bits(i, 24, 23); // 0 no-alloc, 1 post, 2 offset, 3 pre
        let is_load = bit(i, 22) == 1;
        let rt2 = bits(i, 14, 10);
        let rn = bits(i, 9, 5);
        let rt = bits(i, 4, 0);
        let (scale, signed) = if v {
            if opc == 3 {
                return false;
            }
            (2 + opc, false)
        } else {
            match opc {
                0 => (2, false),
                1 if is_load => (2, true),
                2 => (3, false),
                _ => return false,
            }
        };
        let off = (sext(bits(i, 21, 15) as u64, 7) << scale) as i32;
        let n = 1i32 << scale;
        let base = self.gp_read(rn as u8);
        let disp0 = if mode == 1 { 0 } else { off };
        // Compute base address into Rax so loading into rn doesn't clobber the base for rt2!
        self.a.lea(Reg::Rax, Mem::disp(base, disp0));
        if mode == 1 || mode == 3 {
            self.a.lea(Reg::Rdx, Mem::disp(base, off));
        }
        let m0 = Mem::base(Reg::Rax);
        let m1 = Mem::disp(Reg::Rax, n);
        if v {
            if is_load {
                self.emit_vec_load(rt, m0, scale);
                self.emit_vec_load(rt2, m1, scale);
            } else {
                self.emit_vec_store(rt, m0, scale);
                self.emit_vec_store(rt2, m1, scale);
            }
        } else if is_load {
            let load_one = |tr: &mut Self, reg: u32, m: Mem| {
                if reg == 31 {
                    return;
                }
                let d = tr.gp_write(reg as u8);
                if signed {
                    tr.a.movsx_rm32(d, m);
                } else {
                    tr.a.mov_rm(scale == 3, d, m);
                }
            };
            load_one(self, rt, m0);
            load_one(self, rt2, m1);
        } else {
            self.emit_gp_store(rt, m0, scale);
            self.emit_gp_store(rt2, m1, scale);
        }
        if mode == 1 || mode == 3 {
            let wb = self.gp_write(rn as u8);
            self.a.mov_rr(true, wb, Reg::Rdx);
        }
        true
    }

    fn tr_ldapur(&mut self, i: u32) -> bool {
        let size = bits(i, 31, 30);
        let opc = bits(i, 23, 22);
        let rn = bits(i, 9, 5);
        let rt = bits(i, 4, 0);
        let off = sext(bits(i, 20, 12) as u64, 9) as i32;
        let base = self.gp_read(rn as u8);
        let m = Mem::disp(base, off);
        if opc == 0 {
            self.a.mfence();
            self.emit_gp_store(rt, m, size);
            true
        } else {
            self.emit_gp_load(rt, m, size, opc)
        }
    }

    fn tr_ldst_excl(&mut self, i: u32) -> bool {
        let size = bits(i, 31, 30);
        let o2 = bit(i, 23);
        let is_load = bit(i, 22) == 1;
        let o1 = bit(i, 21);
        let rs = bits(i, 20, 16);
        let rn = bits(i, 9, 5);
        let rt = bits(i, 4, 0);
        let n = 1u32 << size;
        match (o2, o1) {
            (1, 0) => {
                // LDAR / STLR
                let base = self.gp_read(rn as u8);
                let m = Mem::base(base);
                if is_load {
                    self.emit_gp_load(rt, m, size, 1)
                } else {
                    // x86 TSO store + mfence for full SC release-acquire ordering
                    self.emit_gp_store(rt, m, size);
                    self.a.mfence();
                    true
                }
            }
            (1, 1) => {
                // CAS / CASA / CASL / CASAL (+B/H)
                self.materialize_flags();
                let base = self.gp_read(rn as u8);
                let exp = self.gp_read_zr(rs, Reg::Rax);
                let new = self.gp_read_zr(rt, Reg::Rcx);
                self.a.mov_rr(true, Reg::Rax, exp);
                self.a.mov_rr(true, Reg::Rcx, new);
                self.a.lock_cmpxchg_mr(n, Mem::base(base), Reg::Rcx);
                if rs != 31 {
                    let dst = self.gp_write(rs as u8);
                    match size {
                        0 => self.a.movzx_rr8(dst, Reg::Rax),
                        1 => self.a.movzx_rr16(dst, Reg::Rax),
                        2 => self.a.mov_rr(false, dst, Reg::Rax),
                        _ => self.a.mov_rr(true, dst, Reg::Rax),
                    }
                }
                true
            }
            _ => false, // LDXR/STXR/LDXP/STXP/CASP -> interp helper (uses lock cmpxchg / cmpxchg16b)
        }
    }

    fn tr_atomic(&mut self, i: u32) -> bool {
        let size = bits(i, 31, 30);
        let rs = bits(i, 20, 16);
        let o3 = bit(i, 15);
        let opc = bits(i, 14, 12);
        let rn = bits(i, 9, 5);
        let rt = bits(i, 4, 0);
        let n = 1u32 << size;
        if o3 == 1 {
            if opc == 0b100 {
                // LDAPR
                let base = self.gp_read(rn as u8);
                return self.emit_gp_load(rt, Mem::base(base), size, 1);
            }
            if opc == 0 {
                // SWP
                let base = self.gp_read(rn as u8);
                let val = self.gp_read_zr(rs, Reg::Rax);
                self.a.mov_rr(true, Reg::Rax, val);
                self.a.xchg_mr(n, Mem::base(base), Reg::Rax);
                if rt != 31 {
                    let dst = self.gp_write(rt as u8);
                    match size {
                        0 => self.a.movzx_rr8(dst, Reg::Rax),
                        1 => self.a.movzx_rr16(dst, Reg::Rax),
                        2 => self.a.mov_rr(false, dst, Reg::Rax),
                        _ => self.a.mov_rr(true, dst, Reg::Rax),
                    }
                }
                return true;
            }
            return false;
        }
        if opc == 0 {
            // LDADD / STADD (via lock xadd)
            self.materialize_flags();
            let base = self.gp_read(rn as u8);
            let val = self.gp_read_zr(rs, Reg::Rax);
            self.a.mov_rr(true, Reg::Rax, val);
            self.a.lock_xadd_mr(n, Mem::base(base), Reg::Rax);
            if rt != 31 {
                let dst = self.gp_write(rt as u8);
                match size {
                    0 => self.a.movzx_rr8(dst, Reg::Rax),
                    1 => self.a.movzx_rr16(dst, Reg::Rax),
                    2 => self.a.mov_rr(false, dst, Reg::Rax),
                    _ => self.a.mov_rr(true, dst, Reg::Rax),
                }
            }
            return true;
        }
        false // LDCLR/LDEOR/LDSET/LDMAX/LDMIN -> interp atomic helper
    }

    // ---- Scalar Floating-Point & Hot NEON Vector Ops

    fn tr_fp_simd(&mut self, pc: u64, i: u32) -> bool {
        let b31 = bit(i, 31);
        let b30 = bit(i, 30);
        let b2824 = bits(i, 28, 24);
        // Scalar FP (single & double precision)
        if bit(i, 28) == 1 && b30 == 0 && b2824 == 0b11110 {
            return self.tr_fp_scalar(pc, i);
        }
        // Vector NEON hot ops
        if b31 == 0 && b2824 == 0b01110 {
            return self.tr_neon_vec(i);
        }
        false
    }

    fn tr_fp_scalar(&mut self, pc: u64, i: u32) -> bool {
        let sf = bit(i, 31) == 1;
        let ty = bits(i, 23, 22);
        if ty != 0 && ty != 1 {
            return false; // f16 -> interp
        }
        let is_f64 = ty == 1;
        let rn = bits(i, 9, 5);
        let rd = bits(i, 4, 0);
        let rm = bits(i, 20, 16);

        if bit(i, 21) == 0 {
            return false; // fixed-point conversions -> interp
        }
        // GP <-> FP FMOV & SCVTF/UCVTF
        if bits(i, 15, 10) == 0 {
            let rmode = bits(i, 20, 19);
            let op = bits(i, 18, 16);
            match (rmode, op) {
                (0, 6) => {
                    // FMOV Xd/Wd, Dn/Sn (FP -> GP)
                    if (is_f64 && !sf) || (!is_f64 && sf) {
                        return false;
                    }
                    if rd != 31 {
                        let s = self.xmm_read(rn as u8);
                        let d = self.gp_write(rd as u8);
                        if is_f64 {
                            self.a.movq_rx(d, s);
                        } else {
                            self.a.movd_rx(d, s);
                        }
                    }
                    return true;
                }
                (0, 7) => {
                    // FMOV Dd/Sd, Xn/Wn (GP -> FP)
                    if (is_f64 && !sf) || (!is_f64 && sf) {
                        return false;
                    }
                    let s = self.gp_read_zr(rn, Reg::Rax);
                    let d = self.xmm_write(rd as u8);
                    if is_f64 {
                        self.a.movq_xr(d, s);
                    } else {
                        self.a.movd_xr(d, s);
                    }
                    return true;
                }
                (0, 2) => {
                    // SCVTF Dd/Sd, Xn/Wn
                    let s = self.gp_read_zr(rn, Reg::Rax);
                    let d = self.xmm_write(rd as u8);
                    self.a.pxor(d, d);
                    if is_f64 {
                        self.a.cvtsi2sd(sf, d, s);
                    } else {
                        self.a.cvtsi2ss(sf, d, s);
                    }
                    return true;
                }
                _ => return false,
            }
        }
        // Scalar 1-source: FMOV, FABS, FNEG, FSQRT, FCVT
        if bits(i, 14, 10) == 0b10000 && bit(i, 31) == 0 && bit(i, 29) == 0 {
            let op = bits(i, 20, 15);
            match op {
                0 => {
                    // FMOV Dd/Sd, Dn/Sn (clears upper lanes)
                    let s = self.xmm_read(rn as u8);
                    let d = self.xmm_write(rd as u8);
                    if is_f64 {
                        self.a.movq_xx(d, s);
                    } else {
                        self.a.movd_rx(Reg::Rax, s);
                        self.a.movd_xr(d, Reg::Rax);
                    }
                    return true;
                }
                1 => {
                    // FABS
                    self.materialize_flags();
                    let s = self.xmm_read(rn as u8);
                    let d = self.xmm_write(rd as u8);
                    if is_f64 {
                        self.a.movq_rx(Reg::Rax, s);
                        self.a.mov_ri64(Reg::Rdx, 0x7fff_ffff_ffff_ffff);
                        self.a.and_rr(true, Reg::Rax, Reg::Rdx);
                        self.a.movq_xr(d, Reg::Rax);
                    } else {
                        self.a.movd_rx(Reg::Rax, s);
                        self.a.and_ri(false, Reg::Rax, 0x7fff_ffff);
                        self.a.movd_xr(d, Reg::Rax);
                    }
                    return true;
                }
                2 => {
                    // FNEG
                    self.materialize_flags();
                    let s = self.xmm_read(rn as u8);
                    let d = self.xmm_write(rd as u8);
                    if is_f64 {
                        self.a.movq_rx(Reg::Rax, s);
                        self.a.mov_ri64(Reg::Rdx, 0x8000_0000_0000_0000);
                        self.a.xor_rr(true, Reg::Rax, Reg::Rdx);
                        self.a.movq_xr(d, Reg::Rax);
                    } else {
                        self.a.movd_rx(Reg::Rax, s);
                        self.a.xor_ri(false, Reg::Rax, 0x8000_0000u32 as i32);
                        self.a.movd_xr(d, Reg::Rax);
                    }
                    return true;
                }
                3 => {
                    // FSQRT (with cold NaN fallback for exact ARM NaN/DN rules)
                    self.materialize_flags();
                    let s = self.xmm_read(rn as u8);
                    self.a.pxor(Xmm::Xmm14, Xmm::Xmm14);
                    if is_f64 {
                        self.a.sqrtsd(Xmm::Xmm14, s);
                        self.a.ucomisd(Xmm::Xmm14, Xmm::Xmm14);
                    } else {
                        self.a.sqrtss(Xmm::Xmm14, s);
                        self.a.ucomiss(Xmm::Xmm14, Xmm::Xmm14);
                    }
                    let nan_stub = self.a.label();
                    let resume = self.a.label();
                    self.a.jcc(Cc::P, nan_stub);
                    let d = self.xmm_write(rd as u8);
                    self.a.movdqa_xx(d, Xmm::Xmm14);
                    return self.finish_nan_stub(nan_stub, resume, pc, i, rn, None, rd);
                }
                _ => return false,
            }
        }
        // FCMP / FCMPE
        if bits(i, 15, 10) == 0b001000 && bit(i, 31) == 0 && bit(i, 29) == 0 && bits(i, 2, 0) == 0 {
            let with_zero = bit(i, 3) == 1;
            let signaling = bit(i, 4) == 1;
            if signaling {
                return false; // FCMPE sets FPSR.IOC on QNaN -> interp handles MXCSR/FPSR accurately
            }
            self.flags = FlagState::Materialized;
            let a = self.xmm_read(rn as u8);
            let b = if with_zero {
                self.a.pxor(Xmm::Xmm14, Xmm::Xmm14);
                Xmm::Xmm14
            } else {
                self.xmm_read(rm as u8)
            };
            if is_f64 {
                self.a.ucomisd(a, b);
            } else {
                self.a.ucomiss(a, b);
            }
            self.a.mov_ri32(Reg::Rax, 0x2000_0000); // > (C)
            self.a.mov_ri32(Reg::Rcx, 0x8000_0000); // < (N)
            self.a.cmovcc(false, Cc::B, Reg::Rax, Reg::Rcx);
            self.a.mov_ri32(Reg::Rcx, 0x6000_0000); // == (Z|C)
            self.a.cmovcc(false, Cc::E, Reg::Rax, Reg::Rcx);
            self.a.mov_ri32(Reg::Rcx, 0x3000_0000); // unordered (C|V)
            self.a.cmovcc(false, Cc::P, Reg::Rax, Reg::Rcx);
            self.a.mov_mr(true, Mem::disp(Reg::R15, OFF_NZCV), Reg::Rax);
            return true;
        }
        // FMOV immediate
        if bits(i, 12, 10) == 0b100 && bits(i, 9, 5) == 0 && bit(i, 31) == 0 && bit(i, 29) == 0 {
            let v = super::fp::expand_imm(if is_f64 { 64 } else { 32 }, bits(i, 20, 13));
            let d = self.xmm_write(rd as u8);
            self.a.mov_ri64(Reg::Rax, v);
            self.a.movq_xr(d, Reg::Rax);
            return true;
        }
        // Scalar 2-source: FMUL, FDIV, FADD, FSUB
        if bits(i, 11, 10) == 0b10 && bit(i, 31) == 0 && bit(i, 29) == 0 {
            let op = bits(i, 15, 12);
            if !matches!(op, 0 | 1 | 2 | 3) {
                return false;
            }
            self.materialize_flags();
            let a = self.xmm_read(rn as u8);
            let b = self.xmm_read(rm as u8);
            self.a.pxor(Xmm::Xmm14, Xmm::Xmm14);
            if is_f64 {
                self.a.movq_xx(Xmm::Xmm14, a);
                match op {
                    0 => self.a.mulsd(Xmm::Xmm14, b),
                    1 => self.a.divsd(Xmm::Xmm14, b),
                    2 => self.a.addsd(Xmm::Xmm14, b),
                    _ => self.a.subsd(Xmm::Xmm14, b),
                }
                self.a.ucomisd(Xmm::Xmm14, Xmm::Xmm14);
            } else {
                self.a.movd_rx(Reg::Rax, a);
                self.a.movd_xr(Xmm::Xmm14, Reg::Rax);
                match op {
                    0 => self.a.mulss(Xmm::Xmm14, b),
                    1 => self.a.divss(Xmm::Xmm14, b),
                    2 => self.a.addss(Xmm::Xmm14, b),
                    _ => self.a.subss(Xmm::Xmm14, b),
                }
                self.a.ucomiss(Xmm::Xmm14, Xmm::Xmm14);
            }
            let nan_stub = self.a.label();
            let resume = self.a.label();
            self.a.jcc(Cc::P, nan_stub);
            let d = self.xmm_write(rd as u8);
            self.a.movdqa_xx(d, Xmm::Xmm14);
            return self.finish_nan_stub(nan_stub, resume, pc, i, rn, Some(rm), rd);
        }
        // FCSEL
        if bits(i, 11, 10) == 0b11 && bit(i, 31) == 0 && bit(i, 29) == 0 {
            let cond = bits(i, 15, 12);
            let a = self.xmm_read(rn as u8);
            let b = self.xmm_read(rm as u8);
            let d = self.xmm_write(rd as u8);
            let cc = self.test_cond(cond);
            if let Some(cc) = cc {
                let take_a = self.a.label();
                let done = self.a.label();
                self.a.jcc(cc, take_a);
                if is_f64 {
                    self.a.movq_xx(d, b);
                } else {
                    self.a.movd_rx(Reg::Rax, b);
                    self.a.movd_xr(d, Reg::Rax);
                }
                self.a.jmp(done);
                self.a.bind(take_a);
                if is_f64 {
                    self.a.movq_xx(d, a);
                } else {
                    self.a.movd_rx(Reg::Rax, a);
                    self.a.movd_xr(d, Reg::Rax);
                }
                self.a.bind(done);
            } else if is_f64 {
                self.a.movq_xx(d, a);
            } else {
                self.a.movd_rx(Reg::Rax, a);
                self.a.movd_xr(d, Reg::Rax);
            }
            return true;
        }
        false
    }

    /// Completes a NaN cold-path check for a scalar FP op: only runs when result is NaN,
    /// flushing rn/rm to Cpu, calling `interp::exec`, and reloading rd!
    fn finish_nan_stub(&mut self, nan_stub: Label, resume: Label, pc: u64, insn: u32, rn: u32, rm: Option<u32>, rd: u32) -> bool {
        let skip = self.a.label();
        self.a.jmp(skip);
        self.a.bind(nan_stub);
        // Save rn (and rm) to Cpu so interp sees exact inputs; note d hasn't been written on this branch
        if let Some(si) = self.find_xmm(rn as u8) {
            self.a.movdqa_mx(Mem::disp(Reg::R15, OFF_V + rn as i32 * 16), XMM_POOL[si]);
        }
        if let Some(rm) = rm {
            if let Some(si) = self.find_xmm(rm as u8) {
                self.a.movdqa_mx(Mem::disp(Reg::R15, OFF_V + rm as i32 * 16), XMM_POOL[si]);
            }
        }
        // Save ALL cached regs that are caller-saved across the C call? Actually flush ALL dirty regs
        // and reload ALL live cached regs after the call — or simply flush_regs_keep_flags and reload!
        // Since this path ONLY runs on NaN, saving/restoring the live XMM/GP slots is fine!
        let gp_snap = self.gp;
        let xmm_snap = self.xmm;
        for idx in 0..gp_snap.len() {
            if let Some(g) = gp_snap[idx].guest {
                self.a.mov_mr(true, Mem::disp(Reg::R15, OFF_X + g as i32 * 8), GP_POOL[idx]);
            }
        }
        for idx in 0..xmm_snap.len() {
            if let Some(g) = xmm_snap[idx].guest {
                if g != rd as u8 {
                    self.a.movdqa_mx(Mem::disp(Reg::R15, OFF_V + g as i32 * 16), XMM_POOL[idx]);
                }
            }
        }
        self.a.mov_rr(true, Reg::Rdi, Reg::R15);
        self.a.mov_ri32(Reg::Rsi, insn);
        self.emit_guest_addr(Reg::Rdx, pc);
        self.a.mov_rm(true, Reg::Rax, Mem::disp(Reg::R15, OFF_HELPERS));
        self.a.call_m(Mem::disp(Reg::Rax, 8));
        // Reload all cached regs (including newly computed rd!)
        for idx in 0..gp_snap.len() {
            if let Some(g) = gp_snap[idx].guest {
                self.a.mov_rm(true, GP_POOL[idx], Mem::disp(Reg::R15, OFF_X + g as i32 * 8));
            }
        }
        for idx in 0..xmm_snap.len() {
            if let Some(g) = xmm_snap[idx].guest {
                self.a.movdqa_xm(XMM_POOL[idx], Mem::disp(Reg::R15, OFF_V + g as i32 * 16));
            }
        }
        self.a.bind(resume);
        self.a.bind(skip);
        true
    }

    /// Hot NEON vector instructions translated directly to SSE2/SSE4.1.
    fn tr_neon_vec(&mut self, i: u32) -> bool {
        let q = bit(i, 30);
        let u = bit(i, 29);
        let size = bits(i, 23, 22);
        let rm = bits(i, 20, 16);
        let opcode = bits(i, 15, 11);
        let rn = bits(i, 9, 5);
        let rd = bits(i, 4, 0);

        // 3-same vector ops: bit(21) == 1 && bit(10) == 1
        if bit(i, 21) == 1 && bit(i, 10) == 1 {
            // Bitwise: AND/BIC/ORR/ORN/EOR/BSL/BIT/BIF (opcode == 0b00011)
            if opcode == 0b00011 {
                let a = self.xmm_read(rn as u8);
                let b = self.xmm_read(rm as u8);
                if u == 0 {
                    // AND(0), BIC(1), ORR(2), ORN(3)
                    let d = self.xmm_write(rd as u8);
                    match size {
                        0 => {
                            self.a.movdqa_xx(Xmm::Xmm14, a);
                            self.a.pand(Xmm::Xmm14, b);
                            if q == 1 { self.a.movdqa_xx(d, Xmm::Xmm14); } else { self.a.movq_xx(d, Xmm::Xmm14); }
                        }
                        1 => {
                            // BIC: a & !b  => pandn(b, a) = !b & a
                            self.a.movdqa_xx(Xmm::Xmm14, b);
                            self.a.pandn(Xmm::Xmm14, a);
                            if q == 1 { self.a.movdqa_xx(d, Xmm::Xmm14); } else { self.a.movq_xx(d, Xmm::Xmm14); }
                        }
                        2 => {
                            // ORR (and MOV Vd.16B, Vn.16B when rn == rm!)
                            if rn == rm {
                                if q == 1 { self.a.movdqa_xx(d, a); } else { self.a.movq_xx(d, a); }
                            } else {
                                self.a.movdqa_xx(Xmm::Xmm14, a);
                                self.a.por(Xmm::Xmm14, b);
                                if q == 1 { self.a.movdqa_xx(d, Xmm::Xmm14); } else { self.a.movq_xx(d, Xmm::Xmm14); }
                            }
                        }
                        _ => return false,
                    }
                    return true;
                } else if size == 0 {
                    // EOR
                    let d = self.xmm_write(rd as u8);
                    if rn == rm {
                        self.a.pxor(d, d);
                    } else {
                        self.a.movdqa_xx(Xmm::Xmm14, a);
                        self.a.pxor(Xmm::Xmm14, b);
                        if q == 1 { self.a.movdqa_xx(d, Xmm::Xmm14); } else { self.a.movq_xx(d, Xmm::Xmm14); }
                    }
                    return true;
                }
                return false;
            }
            // Integer ADD / SUB (opcode == 0b10000)
            if opcode == 0b10000 {
                if size == 3 && q == 0 {
                    return false;
                }
                let a = self.xmm_read(rn as u8);
                let b = self.xmm_read(rm as u8);
                let d = self.xmm_write(rd as u8);
                self.a.movdqa_xx(Xmm::Xmm14, a);
                if u == 0 {
                    match size {
                        0 => self.a.paddb(Xmm::Xmm14, b),
                        1 => self.a.paddw(Xmm::Xmm14, b),
                        2 => self.a.paddd(Xmm::Xmm14, b),
                        _ => self.a.paddq(Xmm::Xmm14, b),
                    }
                } else {
                    match size {
                        0 => self.a.psubb(Xmm::Xmm14, b),
                        1 => self.a.psubw(Xmm::Xmm14, b),
                        2 => self.a.psubd(Xmm::Xmm14, b),
                        _ => self.a.psubq(Xmm::Xmm14, b),
                    }
                }
                if q == 1 { self.a.movdqa_xx(d, Xmm::Xmm14); } else { self.a.movq_xx(d, Xmm::Xmm14); }
                return true;
            }
            // Integer MUL (u == 0, opcode == 0b10011, size 1 or 2)
            if u == 0 && opcode == 0b10011 && (size == 1 || size == 2) {
                let a = self.xmm_read(rn as u8);
                let b = self.xmm_read(rm as u8);
                let d = self.xmm_write(rd as u8);
                self.a.movdqa_xx(Xmm::Xmm14, a);
                if size == 1 {
                    self.a.pmullw(Xmm::Xmm14, b);
                } else {
                    self.a.pmulld(Xmm::Xmm14, b);
                }
                if q == 1 { self.a.movdqa_xx(d, Xmm::Xmm14); } else { self.a.movq_xx(d, Xmm::Xmm14); }
                return true;
            }
            // Integer CMEQ (u == 1, opcode == 0b10001) & CMGT (u == 0, opcode == 0b00110)
            if (u == 1 && opcode == 0b10001) || (u == 0 && opcode == 0b00110) {
                if size == 3 && q == 0 {
                    return false;
                }
                let a = self.xmm_read(rn as u8);
                let b = self.xmm_read(rm as u8);
                let d = self.xmm_write(rd as u8);
                self.a.movdqa_xx(Xmm::Xmm14, a);
                if u == 1 {
                    match size {
                        0 => self.a.pcmpeqb(Xmm::Xmm14, b),
                        1 => self.a.pcmpeqw(Xmm::Xmm14, b),
                        2 => self.a.pcmpeqd(Xmm::Xmm14, b),
                        _ => self.a.pcmpeqq(Xmm::Xmm14, b),
                    }
                } else {
                    match size {
                        0 => self.a.pcmpgtb(Xmm::Xmm14, b),
                        1 => self.a.pcmpgtw(Xmm::Xmm14, b),
                        2 => self.a.pcmpgtd(Xmm::Xmm14, b),
                        _ => self.a.pcmpgtq(Xmm::Xmm14, b),
                    }
                }
                if q == 1 { self.a.movdqa_xx(d, Xmm::Xmm14); } else { self.a.movq_xx(d, Xmm::Xmm14); }
                return true;
            }
        }
        false
    }
}

enum LdMode {
    UImm(i32),
    Unscaled(i32),
    Pre(i32),
    Post(i32),
    RegOff,
}

fn translate_block(start_pc: u64, image_base: Option<u64>) -> CompiledBlock {
    let mut tr = Translator::new(image_base);
    let mut pc = start_pc;
    let mut count = 0u32;

    while (count as usize) < MAX_BLOCK_INSNS {
        let insn = unsafe { (pc as *const u32).read_unaligned() };
        let native_off = tr.a.pos();
        let guest_off = (pc - start_pc) as usize;
        if native_off <= u16::MAX as usize && guest_off <= u16::MAX as usize {
            tr.insn_map.push((native_off as u16, guest_off as u16));
        }
        count += 1;
        let ended = tr.translate_insn(pc, insn, count);
        pc += 4;
        if ended {
            tr.emit_cold_stubs();
            let (code, relocs) = tr.a.finish();
            return CompiledBlock {
                guest_len: (pc - start_pc) as u32,
                code,
                relocs,
                exits: tr.exits,
                insn_map: tr.insn_map,
                interp_fallbacks: tr.interp_fallbacks,
            };
        }
    }

    // Hit MAX_BLOCK_INSNS: emit chainable fallthrough exit
    tr.emit_chain_exit(pc, count);
    tr.emit_cold_stubs();
    let (code, relocs) = tr.a.finish();
    CompiledBlock {
        guest_len: (pc - start_pc) as u32,
        code,
        relocs,
        exits: tr.exits,
        insn_map: tr.insn_map,
        interp_fallbacks: tr.interp_fallbacks,
    }
}
