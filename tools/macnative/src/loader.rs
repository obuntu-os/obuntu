//! Native Mach-O loader: maps an x86_64 macOS binary into this process, applies its
//! rebases and binds (classic dyld info and chained fixups), wires its imports to
//! Obuntu's own macOS layer (`libsystem`), runs its initialisers and calls main().
//! The Mac code runs directly on the CPU: no emulation, no VM, no Wine.

use crate::libsystem;
use crate::macho::{self, le32, le64, MachO};
use std::ffi::{c_void, CString};
use std::os::unix::io::AsRawFd;

extern "C" {
    fn mmap(addr: *mut c_void, len: usize, prot: i32, flags: i32, fd: i32, off: i64) -> *mut c_void;
    fn munmap(addr: *mut c_void, len: usize) -> i32;
    fn mprotect(addr: *mut c_void, len: usize, prot: i32) -> i32;
}
const PROT_NONE: i32 = 0;
const PROT_READ: i32 = 1;
const PROT_RW: i32 = 3;
const MAP_PRIVATE: i32 = 0x02;
const MAP_FIXED: i32 = 0x10;
const MAP_PRIVATE_ANON: i32 = 0x02 | 0x20;
const MAP_FIXED_NOREPLACE: i32 = 0x10_0000;

/// Zero-copy read-only `mmap` view of a Mach-O slice inside a binary on disk.
/// Backed by the Linux kernel page cache so multiple helper processes (e.g.
/// Chromium Browser/GPU/Renderer) share the file pages instead of copying
/// hundreds of megabytes per process.
pub struct MappedSlice {
    base: *mut u8,
    map_len: usize,
    off: usize,
    len: usize,
}
unsafe impl Send for MappedSlice {}
unsafe impl Sync for MappedSlice {}
impl std::ops::Deref for MappedSlice {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        if self.base.is_null() || self.len == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(self.base.add(self.off), self.len) }
        }
    }
}
impl Drop for MappedSlice {
    fn drop(&mut self) {
        if !self.base.is_null() && self.map_len > 0 {
            unsafe { munmap(self.base as *mut c_void, self.map_len) };
        }
    }
}

pub struct Image {
    pub path: String,
    pub m: MachO,
    pub data: MappedSlice,
    pub slide: u64,
    pub base: u64,
}

fn uleb(d: &[u8], p: &mut usize) -> u64 {
    let (mut v, mut s) = (0u64, 0);
    loop {
        let b = d[*p];
        *p += 1;
        v |= ((b & 0x7f) as u64) << s;
        s += 7;
        if b & 0x80 == 0 || s >= 64 {
            return v;
        }
    }
}
fn sleb(d: &[u8], p: &mut usize) -> i64 {
    let (mut v, mut s) = (0i64, 0);
    loop {
        let b = d[*p];
        *p += 1;
        v |= ((b & 0x7f) as i64) << s;
        s += 7;
        if b & 0x80 == 0 {
            if s < 64 && b & 0x40 != 0 {
                v |= -1i64 << s;
            }
            return v;
        }
    }
}
fn cstr_at(d: &[u8], o: usize) -> String {
    let n = d[o..].iter().position(|&c| c == 0).unwrap_or(0);
    String::from_utf8_lossy(&d[o..o + n]).to_string()
}

static ARM64_MODE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn is_arm64() -> bool {
    ARM64_MODE.load(std::sync::atomic::Ordering::Relaxed)
}

fn want_arm64() -> bool {
    if is_arm64() {
        return true;
    }
    matches!(std::env::var("OBUNTU_MAC_ARCH").ok().as_deref(), Some("arm64" | "arm64e" | "aarch64"))
}

fn pick_arm64(sl: &[(u32, u32, usize, usize)]) -> Option<(u32, usize, usize)> {
    sl.iter()
        .find(|s| s.0 == macho::CPU_ARM64 && (s.1 & 0x00ff_ffff) == macho::CPU_SUBTYPE_ARM64_ALL)
        .or_else(|| sl.iter().find(|s| s.0 == macho::CPU_ARM64))
        .map(|&(c, _, o, s)| (c, o, s))
}

impl Image {
    pub fn load(path: &str) -> Result<Image, String> {
        let f = std::fs::File::open(path).map_err(|e| format!("{path}: {e}"))?;
        let file_len = f.metadata().map_err(|e| format!("{path}: {e}"))?.len() as usize;
        if file_len == 0 {
            return Err(format!("{path}: empty file"));
        }
        let fd = f.as_raw_fd();
        let file_map = unsafe { mmap(std::ptr::null_mut(), file_len, PROT_READ, MAP_PRIVATE, fd, 0) };
        if file_map as isize == -1 {
            return Err(format!("{path}: mmap file failed"));
        }
        let whole = unsafe { std::slice::from_raw_parts(file_map as *const u8, file_len) };
        let sl = macho::slices_with_subtype(whole);
        let picked = if want_arm64() {
            pick_arm64(&sl).ok_or_else(|| {
                if sl.is_empty() {
                    format!("{path}: not a Mac program")
                } else {
                    format!("{path}: no arm64 slice (OBUNTU_MAC_ARCH=arm64)")
                }
            })
        } else if let Some(&(c, _, o, s)) = sl.iter().find(|s| s.0 == macho::CPU_X86_64) {
            Ok((c, o, s))
        } else if let Some(arm) = pick_arm64(&sl) {
            ARM64_MODE.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(arm)
        } else {
            Err(format!("{path}: not a Mac program"))
        };
        let (_, off, size) = match picked {
            Ok(v) => v,
            Err(e) => {
                unsafe { munmap(file_map, file_len) };
                return Err(e);
            }
        };
        if want_arm64() {
            ARM64_MODE.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        let data = MappedSlice { base: file_map as *mut u8, map_len: file_len, off, len: size };
        let m = macho::parse(&data)?;
        let segs: Vec<_> = m.segments.iter().filter(|s| s.vmsize > 0 && s.name != "__PAGEZERO").collect();
        let lo = segs.iter().map(|s| s.vmaddr).min().ok_or("no segments")?;
        let hi = segs.iter().map(|s| s.vmaddr + s.vmsize).max().unwrap();
        let len = (hi - lo) as usize;
        // Reserve the contiguous virtual address range (prefer linked address; otherwise slide).
        let mut got = unsafe { mmap(lo as *mut c_void, len, PROT_RW, MAP_PRIVATE_ANON | MAP_FIXED_NOREPLACE, -1, 0) };
        if got as isize == -1 || got as u64 != lo {
            got = unsafe { mmap(std::ptr::null_mut(), len, PROT_RW, MAP_PRIVATE_ANON, -1, 0) };
            if got as isize == -1 {
                return Err("mmap failed".into());
            }
        }
        let slide = (got as u64).wrapping_sub(lo);
        const PAGE: usize = 4096;
        for s in &segs {
            let n = s.filesize.min(s.vmsize) as usize;
            if n == 0 {
                continue;
            }
            let dst_addr = (s.vmaddr + slide) as usize;
            let file_pos = off + s.fileoff as usize;
            if (dst_addr & (PAGE - 1)) == 0 && (file_pos & (PAGE - 1)) == 0 {
                // Zero-copy demand-paged file mapping directly from the Mach-O fd!
                // __TEXT stays clean shared page-cache across all processes; writable
                // segments CoW only the pages actually touched by rebases/binds.
                let map_n = (n + PAGE - 1) & !(PAGE - 1);
                let init_prot = if (s.prot & 2) == 0 {
                    // Read-only segment (__TEXT, __LINKEDIT): map with final prot (or R for arm64)
                    // directly so mprotect + CoW are avoided when possible.
                    if m.cpu == macho::CPU_ARM64 {
                        PROT_READ
                    } else {
                        ((s.prot & 7) as i32).max(PROT_READ)
                    }
                } else {
                    PROT_RW
                };
                let r = unsafe { mmap(dst_addr as *mut c_void, map_n, init_prot, MAP_PRIVATE | MAP_FIXED, fd, file_pos as i64) };
                if r as isize != -1 {
                    // If the segment has .bss starting mid-page inside the final file-backed page,
                    // zero the trailing bytes beyond filesize (CoW on at most that 1 page).
                    if n < map_n && (s.prot & 2) != 0 {
                        unsafe { std::ptr::write_bytes((dst_addr + n) as *mut u8, 0, map_n - n) };
                    }
                    continue;
                }
            }
            // Fallback for unaligned fat/segment offsets.
            let src = &data[s.fileoff as usize..s.fileoff as usize + n];
            unsafe { std::ptr::copy_nonoverlapping(src.as_ptr(), dst_addr as *mut u8, n) };
        }
        let base = m.segments.iter().find(|s| s.name == "__TEXT").map(|s| s.vmaddr).unwrap_or(lo) + slide;
        Ok(Image { path: path.to_string(), m, data, slide, base })
    }

    fn seg_addr(&self, i: usize) -> u64 {
        self.m.segments[i].vmaddr + self.slide
    }

    unsafe fn put(&self, addr: u64, v: u64) {
        (addr as *mut u64).write_unaligned(v);
    }

    pub fn fixup(&self, resolve: &mut dyn FnMut(i64, &str, bool) -> u64) -> Result<(), String> {
        if let Some((off, _)) = self.m.chained_fixups {
            return self.chained(off as usize, resolve);
        }
        let Some(di) = self.m.dyld_info else { return Ok(()) };
        let d = &self.data;
        // rebases
        let (mut p, end) = (di[0] as usize, (di[0] + di[1]) as usize);
        let (mut seg, mut off) = (0usize, 0u64);
        while p < end {
            let b = d[p];
            p += 1;
            let (op, imm) = (b & 0xf0, (b & 0x0f) as u64);
            let mut rebase = |seg: usize, off: u64| unsafe {
                let a = self.seg_addr(seg) + off;
                self.put(a, (a as *const u64).read_unaligned().wrapping_add(self.slide));
            };
            match op {
                0x00 => break,
                0x10 => {}
                0x20 => {
                    seg = imm as usize;
                    off = uleb(d, &mut p);
                }
                0x30 => off = off.wrapping_add(uleb(d, &mut p)),
                0x40 => off += imm * 8,
                0x50 => {
                    for _ in 0..imm {
                        rebase(seg, off);
                        off += 8;
                    }
                }
                0x60 => {
                    for _ in 0..uleb(d, &mut p) {
                        rebase(seg, off);
                        off += 8;
                    }
                }
                0x70 => {
                    rebase(seg, off);
                    off = off.wrapping_add(uleb(d, &mut p) + 8);
                }
                0x80 => {
                    let (n, skip) = (uleb(d, &mut p), uleb(d, &mut p));
                    for _ in 0..n {
                        rebase(seg, off);
                        off += skip + 8;
                    }
                }
                _ => return Err(format!("bad rebase opcode {b:#x}")),
            }
        }
        // binds: regular then lazy (bound eagerly, so dyld_stub_binder is never needed)
        // regular, lazy (bound eagerly) and weak binds; weak binds look the symbol up across
        // all images (C++ weak definitions are coalesced, like dyld does)
        for (start, size, forced) in [(di[2], di[3], None), (di[6], di[7], None), (di[4], di[5], Some(-3i64))] {
            let (mut p, end) = (start as usize, (start + size) as usize);
            let (mut seg, mut off, mut addend, mut name, mut weak, mut ord) = (0usize, 0u64, 0i64, String::new(), false, forced.unwrap_or(0i64));
            let mut cached_sym: Option<u64> = None;
            while p < end {
                let b = d[p];
                p += 1;
                let (op, imm) = (b & 0xf0, (b & 0x0f) as u64);
                let o = forced.unwrap_or(ord);
                let mut bind = |seg: usize, off: u64, name: &str, weak: bool, addend: i64, cached: &mut Option<u64>| unsafe {
                    let v = match *cached {
                        Some(v) => v,
                        None => {
                            let v = resolve(o, name, weak);
                            *cached = Some(v);
                            v
                        }
                    };
                    if v == 0 {
                        note_null_bind(self.seg_addr(seg) + off, name);
                    }
                    self.put(self.seg_addr(seg) + off, (v as i64).wrapping_add(addend) as u64);
                };
                match op {
                    0x00 => {}
                    0x10 => {
                        ord = imm as i64;
                        cached_sym = None;
                    }
                    0x30 => {
                        ord = if imm == 0 { 0 } else { (0xf0 | imm as u8) as i8 as i64 };
                        cached_sym = None;
                    }
                    0x20 => {
                        ord = uleb(d, &mut p) as i64;
                        cached_sym = None;
                    }
                    0x40 => {
                        name = cstr_at(d, p);
                        p += name.len() + 1;
                        weak = imm & 1 != 0;
                        cached_sym = None;
                    }
                    0x50 => {}
                    0x60 => addend = sleb(d, &mut p),
                    0x70 => {
                        seg = imm as usize;
                        off = uleb(d, &mut p);
                    }
                    0x80 => off = off.wrapping_add(uleb(d, &mut p)),
                    0x90 => {
                        bind(seg, off, &name, weak, addend, &mut cached_sym);
                        off += 8;
                    }
                    0xa0 => {
                        bind(seg, off, &name, weak, addend, &mut cached_sym);
                        off = off.wrapping_add(uleb(d, &mut p).wrapping_add(8));
                    }
                    0xb0 => {
                        bind(seg, off, &name, weak, addend, &mut cached_sym);
                        off = off.wrapping_add(imm.wrapping_mul(8).wrapping_add(8));
                    }
                    0xc0 => {
                        let (n, skip) = (uleb(d, &mut p), uleb(d, &mut p));
                        for _ in 0..n {
                            bind(seg, off, &name, weak, addend, &mut cached_sym);
                            off = off.wrapping_add(skip.wrapping_add(8));
                        }
                    }
                    _ => return Err(format!("bad bind opcode {b:#x}")),
                }
            }
        }
        Ok(())
    }

    fn chained(&self, hoff: usize, resolve: &mut dyn FnMut(i64, &str, bool) -> u64) -> Result<(), String> {
        let d = &self.data;
        let h = &d[hoff..];
        let (starts, imports_off, symbols_off, count, fmt) =
            (le32(h, 4) as usize, le32(h, 8) as usize, le32(h, 12) as usize, le32(h, 16) as usize, le32(h, 20));
        let mut targets = Vec::with_capacity(count);
        let mut target_names: Vec<String> = Vec::with_capacity(count);
        let mut parsed_imports: Vec<(i64, String, bool, i64)> = Vec::with_capacity(count);
        for i in 0..count {
            let ord8 = |v: u32| { let o = (v & 0xff) as i64; if o > 0xf0 { o - 256 } else { o } };
            let (name_off, weak, addend, ord) = match fmt {
                1 => {
                    let v = le32(h, imports_off + 4 * i);
                    (v >> 9, v & 0x100 != 0, 0i64, ord8(v))
                }
                2 => {
                    let v = le32(h, imports_off + 8 * i);
                    (v >> 9, v & 0x100 != 0, le32(h, imports_off + 8 * i + 4) as i32 as i64, ord8(v))
                }
                3 => {
                    let v = le64(h, imports_off + 16 * i);
                    let o = (v & 0xffff) as i64;
                    ((v >> 32) as u32, v & 0x1_0000 != 0, le64(h, imports_off + 16 * i + 8) as i64, if o > 0xfff0 { o - 65536 } else { o })
                }
                f => return Err(format!("chained imports format {f}")),
            };
            let name = cstr_at(h, symbols_off + name_off as usize);
            crate::frameworks::swift::meta_synth::prescan_symbol(&name);
            parsed_imports.push((ord, name, weak, addend));
        }
        for (ord, name, weak, addend) in parsed_imports {
            targets.push((resolve(ord, &name, weak) as i64).wrapping_add(addend) as u64);
            target_names.push(name);
        }
        let img = &h[starts..];
        let nseg = le32(img, 0) as usize;
        for s in 0..nseg {
            let so = le32(img, 4 + 4 * s) as usize;
            if so == 0 {
                continue;
            }
            let ss = &img[so..];
            let (page_size, ptr_fmt, seg_off, pages) = (ss[4] as u64 | (ss[5] as u64) << 8, ss[6] as u16 | (ss[7] as u16) << 8, le64(ss, 8), ss[20] as usize | (ss[21] as usize) << 8);
            if !matches!(ptr_fmt, 1 | 2 | 6 | 7 | 8 | 9 | 10 | 12) {
                return Err(format!("chained pointer format {ptr_fmt} not supported"));
            }
            let apply_chain = |mut a: u64| -> Result<(), String> {
                loop {
                    let v = unsafe { (a as *const u64).read_unaligned() };
                    let (next, stride, nv) = match ptr_fmt {
                        2 | 6 => {
                            let next = (v >> 51) & 0xfff;
                            let nv = if v >> 63 == 1 {
                                let ord = (v & 0xff_ffff) as usize;
                                let add = (v >> 24) & 0xff;
                                let t = targets.get(ord).ok_or("chained bind ordinal out of range")?.wrapping_add(add);
                                if t == 0 {
                                    note_null_bind(a, &target_names[ord]);
                                }
                                t
                            } else {
                                let target = v & 0xf_ffff_ffff;
                                let high8 = (v >> 36) & 0xff;
                                let t = if ptr_fmt == 6 { self.base.wrapping_add(target) } else { target.wrapping_add(self.slide) };
                                t | (high8 << 56)
                            };
                            (next, 4u64, nv)
                        }
                        8 => {
                            // DYLD_CHAINED_PTR_64_KERNEL_CACHE
                            let next = (v >> 51) & 0xfff;
                            let target = v & 0x3fff_ffff;
                            (next, 4u64, self.base.wrapping_add(target))
                        }
                        1 | 7 | 9 | 10 | 12 => {
                            // ARM64E family (PAC stripped: Obuntu runs unsigned)
                            let auth = (v >> 63) & 1 != 0;
                            let bind = (v >> 62) & 1 != 0;
                            let next = (v >> 51) & 0x7ff;
                            let stride = if ptr_fmt == 7 || ptr_fmt == 10 { 4u64 } else { 8u64 };
                            let ord_mask: u64 = if ptr_fmt == 12 { 0xff_ffff } else { 0xffff };
                            let unauth_is_offset = matches!(ptr_fmt, 7 | 9 | 12);
                            let nv = if auth {
                                if bind {
                                    let ord = (v & ord_mask) as usize;
                                    let t = *targets.get(ord).ok_or("chained auth bind ordinal out of range")?;
                                    if t == 0 {
                                        note_null_bind(a, &target_names[ord]);
                                    }
                                    t
                                } else {
                                    let target = v & 0xffff_ffff;
                                    self.base.wrapping_add(target)
                                }
                            } else if bind {
                                let ord = (v & ord_mask) as usize;
                                let add19 = ((((v >> 32) & 0x7ffff) << 45) as i64) >> 45;
                                let t = targets.get(ord).ok_or("chained bind ordinal out of range")?.wrapping_add(add19 as u64);
                                if t == 0 {
                                    note_null_bind(a, &target_names[ord]);
                                }
                                t
                            } else {
                                let target = v & 0x7ff_ffff_ffff;
                                let high8 = (v >> 43) & 0xff;
                                let base_t = if unauth_is_offset {
                                    self.base.wrapping_add(target)
                                } else {
                                    target.wrapping_add(self.slide)
                                };
                                base_t | (high8 << 56)
                            };
                            (next, stride, nv)
                        }
                        _ => unreachable!(),
                    };
                    unsafe { self.put(a, nv) };
                    if next == 0 {
                        break;
                    }
                    a += next * stride;
                }
                Ok(())
            };
            for pg in 0..pages {
                let start = ss[22 + 2 * pg] as u64 | (ss[23 + 2 * pg] as u64) << 8;
                if start == 0xffff {
                    continue;
                }
                let page_base = self.base + seg_off + pg as u64 * page_size;
                if start & 0x8000 != 0 {
                    // DYLD_CHAINED_PTR_START_MULTI: list of starts in overflow table
                    let mut idx = (start & 0x7fff) as usize;
                    loop {
                        let off = 22 + 2 * idx;
                        if off + 2 > ss.len() {
                            break;
                        }
                        let entry = ss[off] as u64 | (ss[off + 1] as u64) << 8;
                        let done = entry & 0x8000 != 0;
                        apply_chain(page_base + (entry & 0x7fff))?;
                        if done {
                            break;
                        }
                        idx += 1;
                    }
                } else {
                    apply_chain(page_base + start)?;
                }
            }
        }
        Ok(())
    }

    pub fn protect(&self) {
        let is_arm = self.m.cpu == macho::CPU_ARM64;
        for s in self.m.segments.iter().filter(|s| s.vmsize > 0 && s.name != "__PAGEZERO") {
            let mut prot = (s.prot & 7) as i32;
            if is_arm {
                prot &= !4; // arm64 machine code is translated by Rosetta, never executed directly on x86_64
            }
            unsafe { mprotect((s.vmaddr + self.slide) as *mut c_void, s.vmsize as usize, if prot == 0 { 1 } else { prot }) };
        }
    }

    /// Thread-local variables: point each descriptor's thunk at Obuntu's TLV handler.
    pub fn setup_tlv(&self) {
        let secs: Vec<_> = self.m.segments.iter().flat_map(|s| s.sections.iter()).collect();
        let tdata: Vec<_> = secs.iter().filter(|s| matches!(s.flags & 0xff, 0x11 | 0x12)).collect();
        if tdata.is_empty() {
            return;
        }
        let start = tdata.iter().map(|s| s.addr).min().unwrap();
        let end = tdata.iter().map(|s| s.addr + s.size).max().unwrap();
        let init: Vec<_> = tdata.iter().filter(|s| s.flags & 0xff == 0x11).collect();
        let init_len = init.iter().map(|s| s.addr + s.size).max().unwrap_or(start) - start;
        let key = libsystem::tlv_register(start + self.slide, init_len as usize, (end - start) as usize);
        for s in secs.iter().filter(|s| s.flags & 0xff == 0x13) {
            for i in 0..(s.size / 24) {
                let d = s.addr + self.slide + i * 24;
                unsafe {
                    self.put(d, libsystem::tlv_thunk_addr());
                    self.put(d + 8, key);
                }
            }
        }
    }

    pub fn initializers(&self) -> Vec<u64> {
        let mut out = Vec::new();
        for s in self.m.segments.iter().flat_map(|s| s.sections.iter()) {
            match s.flags & 0xff {
                0x09 => {
                    for i in 0..s.size / 8 {
                        out.push(unsafe { ((s.addr + self.slide + i * 8) as *const u64).read_unaligned() });
                    }
                }
                0x16 => {
                    for i in 0..s.size / 4 {
                        let o = unsafe { ((s.addr + self.slide + i * 4) as *const u32).read_unaligned() };
                        out.push(self.base + o as u64);
                    }
                }
                _ => {}
            }
        }
        out
    }

    /// Address range actually mapped for this image (excludes `__PAGEZERO`).
    pub fn mapped_range(&self) -> (u64, u64) {
        let mut lo = u64::MAX;
        let mut hi = 0u64;
        for s in &self.m.segments {
            if s.name == "__PAGEZERO" || s.vmsize == 0 {
                continue;
            }
            lo = lo.min(s.vmaddr + self.slide);
            hi = hi.max(s.vmaddr + s.vmsize + self.slide);
        }
        if lo == u64::MAX { (0, 0) } else { (lo, hi) }
    }

    pub fn objc_sections(&self) -> Vec<crate::frameworks::objc::Section> {
        let mut out = Vec::new();
        for seg in &self.m.segments {
            for s in &seg.sections {
                out.push(crate::frameworks::objc::Section {
                    seg: seg.name.clone(),
                    sect: s.sectname.clone(),
                    addr: s.addr + self.slide,
                    size: s.size,
                });
            }
        }
        out
    }
}

// ------------------------------------------------------------------ image registry (dyld)

#[derive(Clone, Copy, Debug)]
pub enum Dep {
    Image(usize),
    System, // provided by Obuntu's macOS layer
    Missing,
}

pub struct Loaded {
    pub img: Image,
    pub deps: std::sync::OnceLock<Vec<(Dep, String)>>,
    pub ready: std::sync::atomic::AtomicBool,
    pub init_tid: std::sync::atomic::AtomicU64,
}

static IMAGES: std::sync::RwLock<Vec<&'static Loaded>> = std::sync::RwLock::new(Vec::new());
static LOAD_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
static INIT_WAIT: std::sync::LazyLock<(std::sync::Mutex<()>, std::sync::Condvar)> =
    std::sync::LazyLock::new(|| (std::sync::Mutex::new(()), std::sync::Condvar::new()));

fn current_tid_u64() -> u64 {
    unsafe extern "C" { fn syscall(n: i64, ...) -> i64; }
    unsafe { syscall(186) as u64 } // SYS_gettid on Linux x86_64
}
static MAIN_DIR: std::sync::OnceLock<String> = std::sync::OnceLock::new();
static MISSING: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

fn image(i: usize) -> &'static Loaded {
    IMAGES.read().unwrap()[i]
}

pub fn is_system_path(p: &str) -> bool {
    p.starts_with("/System/") || p.starts_with("/usr/lib/")
}

fn dir_of(p: &str) -> String {
    std::path::Path::new(p).parent().map(|d| d.display().to_string()).unwrap_or(".".into())
}

/// Expand @executable_path / @loader_path / @rpath the way dyld does.
fn expand(dep: &str, loader: &str, rpaths: &[String]) -> Option<String> {
    let exe = MAIN_DIR.get().cloned().unwrap_or_default();
    let sub = |s: &str| s.replace("@executable_path", &exe).replace("@loader_path", &dir_of(loader));
    if let Some(rest) = dep.strip_prefix("@rpath/") {
        for r in rpaths {
            let c = format!("{}/{}", sub(r), rest);
            if std::path::Path::new(&c).exists() {
                return Some(c);
            }
        }
        return None;
    }
    let c = sub(dep);
    std::path::Path::new(&c).exists().then_some(c)
}

fn canon(p: &str) -> String {
    std::fs::canonicalize(p).map(|x| x.display().to_string()).unwrap_or(p.to_string())
}

/// Load an image and everything it links (not yet bound). Returns its index and
/// the indexes newly loaded, dependencies before dependents.
fn load_tree(path: &str, rpath_stack: &[String], new: &mut Vec<usize>) -> Result<usize, String> {
    let c = canon(path);
    if let Some(i) = IMAGES.read().unwrap().iter().position(|l| l.img.path == c) {
        return Ok(i);
    }
    let mut img = Image::load(&c)?;
    img.path = c.clone();
    let rp: Vec<String> = img.m.rpaths.iter().cloned().map(|r| r.replace("@loader_path", &dir_of(&c))).chain(rpath_stack.iter().cloned()).collect();
    let dylibs = img.m.dylibs.clone();
    let l: &'static Loaded = Box::leak(Box::new(Loaded {
        img,
        deps: Default::default(),
        ready: Default::default(),
        init_tid: Default::default(),
    }));
    let idx = {
        let mut w = IMAGES.write().unwrap();
        w.push(l);
        w.len() - 1
    };
    let mut deps = Vec::new();
    for d in &dylibs {
        let dep = if is_system_path(d) {
            Dep::System
        } else {
            match expand(d, &c, &rp) {
                Some(p) => Dep::Image(load_tree(&p, &rp, new)?),
                None => Dep::Missing,
            }
        };
        deps.push((dep, d.clone()));
    }
    let _ = l.deps.set(deps);
    new.push(idx);
    Ok(idx)
}

fn read_uleb(d: &[u8], p: &mut usize) -> u64 {
    uleb(d, p)
}

/// Look a symbol up in an image's export trie (and its re-exported libraries).
thread_local! {
    /// Whether the export lookup that just succeeded found a weak definition.
    static LAST_EXPORT_WEAK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// dyld's weak-definition coalescing: the first image (load order) with a strong
/// definition wins, else the first weak definition, else the system library.
fn coalesced(name: &str) -> Option<u64> {
    let n = IMAGES.read().unwrap().len();
    let mut first_weak = None;
    for j in 0..n {
        if let Some(a) = lookup_export(j, name, 0) {
            if !LAST_EXPORT_WEAK.with(|c| c.get()) {
                return Some(a);
            }
            first_weak.get_or_insert(a);
        }
    }
    first_weak
}

pub fn lookup_export(i: usize, name: &str, depth: u32) -> Option<u64> {
    if depth > 16 {
        return None;
    }
    let l = image(i);
    let m = &l.img.m;
    let (off, size) = m.exports_trie.or(m.dyld_info.map(|d| (d[8], d[9])))?;
    let d = &l.img.data[off as usize..(off + size) as usize];
    let mut node = 0usize;
    let mut rest = name.as_bytes();
    loop {
        let mut p = node;
        let term = read_uleb(d, &mut p) as usize;
        if rest.is_empty() {
            if term == 0 {
                break;
            }
            let flags = read_uleb(d, &mut p);
            if flags & 0x08 != 0 {
                let ord = read_uleb(d, &mut p) as usize;
                let n = d[p..].iter().position(|&c| c == 0).unwrap_or(0);
                let imp = String::from_utf8_lossy(&d[p..p + n]).to_string();
                let imp = if imp.is_empty() { name.to_string() } else { imp };
                return match l.deps.get()?.get(ord.wrapping_sub(1))?.0 {
                    Dep::Image(j) => lookup_export(j, &imp, depth + 1),
                    Dep::System => Some(libsystem::resolve(&imp, false, &mut MISSING.lock().unwrap())),
                    Dep::Missing => None,
                };
            }
            let addr = read_uleb(d, &mut p);
            LAST_EXPORT_WEAK.with(|c| c.set(flags & 0x04 != 0));
            if flags & 0x03 == 2 {
                return Some(addr); // absolute
            }
            if flags & 0x10 != 0 {
                let resolver = read_uleb(d, &mut p);
                let target = l.img.base + resolver;
                if l.img.m.cpu == macho::CPU_ARM64 {
                    return Some(crate::rosetta::call_guest_0(target));
                }
                let f: extern "C" fn() -> u64 = unsafe { std::mem::transmute(target) };
                return Some(f());
            }
            return Some(l.img.base + addr);
        }
        p = node;
        let t = read_uleb(d, &mut p) as usize;
        p += t;
        let nchild = d[p];
        p += 1;
        let mut next = None;
        for _ in 0..nchild {
            let n = d[p..].iter().position(|&c| c == 0).unwrap_or(0);
            let edge = &d[p..p + n];
            p += n + 1;
            let child = read_uleb(d, &mut p) as usize;
            if rest.starts_with(edge) {
                next = Some((child, edge.len()));
                break;
            }
        }
        match next {
            Some((c, n)) => {
                node = c;
                rest = &rest[n..];
            }
            None => break,
        }
    }
    // not exported here: try libraries this one re-exports
    for (k, (dep, _)) in l.deps.get()?.iter().enumerate() {
        if m.reexport.get(k) == Some(&true) {
            if let Dep::Image(j) = dep {
                if let Some(a) = lookup_export(*j, name, depth + 1) {
                    return Some(a);
                }
            }
        }
    }
    None
}

fn lookup_export_in(imgs: &[&'static Loaded], i: usize, name: &str, depth: u32) -> Option<(u64, bool)> {
    if depth > 16 {
        return None;
    }
    let l = imgs[i];
    let m = &l.img.m;
    let (off, size) = m.exports_trie.or(m.dyld_info.map(|d| (d[8], d[9])))?;
    let d = &l.img.data[off as usize..(off + size) as usize];
    let mut node = 0usize;
    let mut rest = name.as_bytes();
    loop {
        let mut p = node;
        let term = read_uleb(d, &mut p) as usize;
        if rest.is_empty() {
            if term == 0 {
                break;
            }
            let flags = read_uleb(d, &mut p);
            if flags & 0x08 != 0 {
                let ord = read_uleb(d, &mut p) as usize;
                let n = d[p..].iter().position(|&c| c == 0).unwrap_or(0);
                let imp = if n == 0 { name } else { std::str::from_utf8(&d[p..p + n]).unwrap_or(name) };
                return match l.deps.get()?.get(ord.wrapping_sub(1))?.0 {
                    Dep::Image(j) => lookup_export_in(imgs, j, imp, depth + 1),
                    Dep::System => Some((libsystem::resolve(imp, false, &mut MISSING.lock().unwrap()), false)),
                    Dep::Missing => None,
                };
            }
            let addr = read_uleb(d, &mut p);
            let is_weak = flags & 0x04 != 0;
            if flags & 0x03 == 2 {
                return Some((addr, is_weak)); // absolute
            }
            if flags & 0x10 != 0 {
                let resolver = read_uleb(d, &mut p);
                let target = l.img.base + resolver;
                if l.img.m.cpu == macho::CPU_ARM64 {
                    return Some((crate::rosetta::call_guest_0(target), is_weak));
                }
                let f: extern "C" fn() -> u64 = unsafe { std::mem::transmute(target) };
                return Some((f(), is_weak));
            }
            return Some((l.img.base + addr, is_weak));
        }
        p += term;
        let nchild = d[p];
        p += 1;
        let first = rest[0];
        let mut next = None;
        for _ in 0..nchild {
            let b0 = d[p];
            let mut q = p;
            while d[q] != 0 {
                q += 1;
            }
            let edge = &d[p..q];
            p = q + 1;
            let child = read_uleb(d, &mut p) as usize;
            if b0 == first && rest.starts_with(edge) {
                next = Some((child, edge.len()));
                break;
            }
        }
        match next {
            Some((c, n)) => {
                node = c;
                rest = &rest[n..];
            }
            None => break,
        }
    }
    for (k, (dep, _)) in l.deps.get()?.iter().enumerate() {
        if m.reexport.get(k) == Some(&true) {
            if let Dep::Image(j) = dep {
                if let Some(a) = lookup_export_in(imgs, *j, name, depth + 1) {
                    return Some(a);
                }
            }
        }
    }
    None
}

struct ResolveCache {
    imgs: Vec<&'static Loaded>,
    sys_strong: std::collections::HashMap<String, u64>,
    sys_weak: std::collections::HashMap<String, u64>,
    coalesced: std::collections::HashMap<String, Option<u64>>,
    exports: Vec<std::collections::HashMap<String, Option<u64>>>,
}

impl ResolveCache {
    fn new() -> Self {
        let imgs = IMAGES.read().unwrap().clone();
        let exports = (0..imgs.len()).map(|_| std::collections::HashMap::new()).collect();
        Self {
            imgs,
            sys_strong: std::collections::HashMap::with_capacity(2048),
            sys_weak: std::collections::HashMap::with_capacity(256),
            coalesced: std::collections::HashMap::with_capacity(4096),
            exports,
        }
    }
    fn sys_resolve(&mut self, name: &str, weak: bool) -> u64 {
        let map = if weak { &mut self.sys_weak } else { &mut self.sys_strong };
        if let Some(&v) = map.get(name) {
            return v;
        }
        let v = libsystem::resolve(name, weak, &mut MISSING.lock().unwrap());
        map.insert(name.to_string(), v);
        v
    }
    fn coalesced_resolve(&mut self, name: &str) -> Option<u64> {
        if let Some(&v) = self.coalesced.get(name) {
            return v;
        }
        let mut first_weak = None;
        for j in 0..self.imgs.len() {
            if let Some((a, is_weak)) = lookup_export_in(&self.imgs, j, name, 0) {
                if !is_weak {
                    self.coalesced.insert(name.to_string(), Some(a));
                    return Some(a);
                }
                first_weak.get_or_insert(a);
            }
        }
        self.coalesced.insert(name.to_string(), first_weak);
        first_weak
    }
    fn export_resolve(&mut self, j: usize, name: &str) -> Option<u64> {
        if let Some(&v) = self.exports[j].get(name) {
            return v;
        }
        let v = lookup_export_in(&self.imgs, j, name, 0).map(|(a, _)| a);
        self.exports[j].insert(name.to_string(), v);
        v
    }
}

fn resolve_for(i: usize, ord: i64, name: &str, weak: bool, cache: &mut ResolveCache) -> u64 {
    let v = resolve_for_inner(i, ord, name, weak, cache);
    let wrapped = crate::trace::wrap(name, v);
    if cache.imgs[i].img.m.cpu == macho::CPU_ARM64 && wrapped != 0 {
        crate::rosetta::bridge::register_host_symbol(name, wrapped);
    }
    wrapped
}

fn resolve_for_inner(i: usize, ord: i64, name: &str, weak: bool, cache: &mut ResolveCache) -> u64 {
    match ord {
        0 => cache.export_resolve(i, name).unwrap_or_else(|| cache.sys_resolve(name, weak)),
        -1 => cache.export_resolve(0, name).unwrap_or_else(|| cache.sys_resolve(name, weak)),
        o if o < 0 => cache.coalesced_resolve(name).unwrap_or_else(|| cache.sys_resolve(name, weak)),
        o => match cache.imgs[i].deps.get().and_then(|d| d.get(o as usize - 1)).map(|d| d.0) {
            Some(Dep::Image(j)) => cache.export_resolve(j, name).unwrap_or_else(|| cache.sys_resolve(name, weak)),
            Some(Dep::Missing) if weak => 0,
            _ => cache.sys_resolve(name, weak),
        },
    }
}

/// Bind, protect and initialise newly loaded images (dependencies first).
/// Objective-C classes are realized after fixups (so selectors and superclass
/// pointers are real) and `+load` runs after the text is executable, before
/// C/C++ initialisers — the same order dyld uses.
/// Split finish into two phases so `LOAD_LOCK` stays held through `fixup` + `protect`
/// (preventing a concurrent `dlopen_mac` from seeing an unbound image in `IMAGES` and
/// calling null GOT slots), then dropped before `+load` / C++ initializers run (which may
/// recursively call `dlopen_mac` on the same thread).
fn finish_bind(new: &[usize]) -> Result<(), String> {
    let prof = std::env::var_os("OBUNTU_MAC_PROFILE_STARTUP").is_some();
    let t0 = std::time::Instant::now();
    for &i in new {
        let l = image(i);
        if l.img.m.cpu == macho::CPU_ARM64 {
            let exec_ranges: Vec<(u64, u64)> = l
                .img
                .m
                .segments
                .iter()
                .filter(|s| s.vmsize > 0 && s.name != "__PAGEZERO" && (s.prot & 4 != 0))
                .map(|s| (s.vmaddr.wrapping_add(l.img.slide), s.vmaddr.wrapping_add(l.img.slide).wrapping_add(s.vmsize)))
                .collect();
            crate::rosetta::register_image(&l.img.path, l.img.base, l.img.slide, &l.img.data, &exec_ranges);
        }
    }
    let mut cache = ResolveCache::new();
    let mut t_fixup = std::time::Duration::ZERO;
    let mut t_objc = std::time::Duration::ZERO;
    let mut t_swift = std::time::Duration::ZERO;
    for &i in new {
        let l = image(i);
        let tf = std::time::Instant::now();
        l.img.fixup(&mut |ord, name, weak| resolve_for(i, ord, name, weak, &mut cache))?;
        l.img.setup_tlv();
        if prof {
            t_fixup += tf.elapsed();
        }
        let (lo, hi) = l.img.mapped_range();
        let sects = l.img.objc_sections();
        let to = std::time::Instant::now();
        crate::frameworks::objc::map_image(&l.img.path, lo, hi, &sects);
        if prof {
            t_objc += to.elapsed();
        }
        let ts = std::time::Instant::now();
        crate::frameworks::swift::map_image(&l.img.path, &sects);
        if prof {
            t_swift += ts.elapsed();
        }
    }
    let t_prot0 = std::time::Instant::now();
    for &i in new {
        let l = image(i);
        l.img.protect();
        crate::unwind_mac::register_image(&l.img);
    }
    let t_prot = t_prot0.elapsed();
    if prof {
        eprintln!(
            "obuntu-mac [startup-profile]: finish_bind({} imgs) total={:.1}ms fixup={:.1}ms objc={:.1}ms swift={:.1}ms prot={:.1}ms (sys_cache={} coal_cache={} exp_cache={})",
            new.len(),
            t0.elapsed().as_secs_f64() * 1000.0,
            t_fixup.as_secs_f64() * 1000.0,
            t_objc.as_secs_f64() * 1000.0,
            t_swift.as_secs_f64() * 1000.0,
            t_prot.as_secs_f64() * 1000.0,
            cache.sys_strong.len() + cache.sys_weak.len(),
            cache.coalesced.len(),
            cache.exports.iter().map(|m| m.len()).sum::<usize>(),
        );
    }
    Ok(())
}

fn finish_init(new: &[usize]) -> Result<(), String> {
    let prof = std::env::var_os("OBUNTU_MAC_PROFILE_STARTUP").is_some();
    let t_init0 = std::time::Instant::now();
    // dyld notifies add-image callbacks once an image is bound, before its initialisers
    let cbs: Vec<u64> = ADD_IMAGE_CBS.lock().unwrap().clone();
    for &i in new {
        let l = image(i);
        for &cb in &cbs {
            if crate::rosetta::is_guest_code(cb) {
                crate::rosetta::call_guest_2(cb, l.img.base, l.img.slide);
            } else {
                let f: extern "C" fn(u64, i64) = unsafe { std::mem::transmute(cb) };
                f(l.img.base, l.img.slide as i64);
            }
        }
    }
    if let Some(f) = std::env::var_os("OBUNTU_MAC_MISSING") {
        let m = MISSING.lock().unwrap();
        let _ = std::fs::write(f, m.join("\n"));
        eprintln!("obuntu-mac: {} images loaded, {} macOS calls not implemented yet", IMAGES.read().unwrap().len(), m.len());
    }
    type Init = unsafe extern "C" fn(i32, *const *const i8, *const *const i8, *const *const i8, *const c_void);
    let (argc, argv, envp, apple) = libsystem::init_args();
    let tid = current_tid_u64();
    for &i in new {
        let l = image(i);
        l.init_tid.store(tid, std::sync::atomic::Ordering::SeqCst);
        crate::frameworks::objc::call_image_loads(&l.img.path);
        if l.img.m.filetype == 2 {
            l.init_tid.store(0, std::sync::atomic::Ordering::SeqCst);
            continue; // the executable's own initialisers run last, from run()
        }
        for f in l.img.initializers() {
            if l.img.m.cpu == macho::CPU_ARM64 || crate::rosetta::is_guest_code(f) {
                crate::rosetta::call_guest_init(f, argc, argv as u64, envp as u64, apple as u64, libsystem::program_vars() as u64);
            } else {
                let f: Init = unsafe { std::mem::transmute(f) };
                unsafe { f(argc, argv, envp, apple, libsystem::program_vars()) };
            }
        }
        if l.img.m.cpu == macho::CPU_ARM64 {
            crate::rosetta::flush_disk_cache_quiet();
        }
        let _lk = INIT_WAIT.0.lock().unwrap_or_else(|e| e.into_inner());
        l.ready.store(true, std::sync::atomic::Ordering::SeqCst);
        l.init_tid.store(0, std::sync::atomic::Ordering::SeqCst);
        INIT_WAIT.1.notify_all();
    }
    if crate::rosetta::is_active() {
        crate::rosetta::flush_disk_cache();
    }
    if prof {
        eprintln!(
            "obuntu-mac [startup-profile]: finish_init({} imgs) dylib_init={:.1}ms",
            new.len(),
            t_init0.elapsed().as_secs_f64() * 1000.0,
        );
    }
    Ok(())
}

fn finish(new: &[usize]) -> Result<(), String> {
    finish_bind(new)?;
    finish_init(new)
}

const HANDLE_TAG: u64 = 0x0b0b_0000_0000_0000;

/// dlopen() of a Mac library: returns an opaque handle.
pub fn dlopen_mac(path: &str) -> Result<u64, String> {
    let _g = LOAD_LOCK.lock().unwrap();
    let mut new = Vec::new();
    let rp: Vec<String> = IMAGES.read().unwrap().first().map(|l| l.img.m.rpaths.clone()).unwrap_or_default();
    let i = load_tree(path, &rp, &mut new)?;
    finish_bind(&new)?;
    drop(_g);
    finish_init(&new)?;
    // If another thread loaded `i` and is still running its static initializers,
    // wait until `ready` is set before returning the handle (avoiding re-entrant deadlock).
    let l = image(i);
    if l.img.m.filetype != 2 && !l.ready.load(std::sync::atomic::Ordering::Acquire) {
        let me = current_tid_u64();
        let mut lk = INIT_WAIT.0.lock().unwrap_or_else(|e| e.into_inner());
        while !l.ready.load(std::sync::atomic::Ordering::Acquire) {
            let owner = l.init_tid.load(std::sync::atomic::Ordering::Acquire);
            if owner == me {
                break;
            }
            let (next, _) = INIT_WAIT.1.wait_timeout(lk, std::time::Duration::from_millis(50)).unwrap_or_else(|e| e.into_inner());
            lk = next;
        }
    }
    Ok(HANDLE_TAG | i as u64)
}

pub fn is_mac_handle(h: u64) -> bool {
    h & 0xffff_0000_0000_0000 == HANDLE_TAG
}

pub fn dlsym_mac(h: u64, name: &str) -> Option<u64> {
    lookup_export((h & 0xffff_ffff) as usize, &format!("_{name}"), 0)
}

/// Load and run a Mac executable natively. Returns its exit code.
pub fn run(path: &str, args: &[String]) -> Result<i32, String> {
    let abs = canon(path);
    install_crash_report();
    crate::frameworks::ipc::raise_nofile_limit();
    crate::xnu_syscall::install();
    crate::frameworks::tsd::ensure(); // %gs -> macOS thread-specific data for the main thread
    let _ = MAIN_DIR.set(dir_of(&abs));
    libsystem::set_executable_path(&abs);
    libsystem::set_args(&abs, args);
    per_app_ipc_dir();
    crate::telemetry::ensure_started();
    crate::frameworks::dispatch::mark_main_thread();
    let prof = std::env::var_os("OBUNTU_MAC_PROFILE_STARTUP").is_some();
    let t_run = std::time::Instant::now();
    let mut new = Vec::new();
    let i = load_tree(&abs, &[], &mut new)?;
    let t_load = t_run.elapsed();
    let exe = image(i);
    if exe.img.m.filetype != 2 {
        return Err(format!("{path}: not an executable (Mach-O type {})", exe.img.m.filetype));
    }
    let entry = exe.img.m.entryoff.ok_or("no LC_MAIN entry point (very old binary)")?;
    if std::env::var_os("OBUNTU_MAC_DEBUG").is_some() {
        for &j in &new {
            let l = image(j);
            eprintln!("obuntu-mac: image {} at {:#x}", l.img.path, l.img.base);
        }
    }
    finish(&new)?;
    let t_fin = t_run.elapsed();
    if std::env::var_os("OBUNTU_MAC_DEBUG").is_some() {
        let m = MISSING.lock().unwrap();
        eprintln!("obuntu-mac: {} images, {} macOS calls not implemented yet", new.len(), m.len());
    }
    let (argc, argv, envp, apple) = libsystem::init_args();
    if exe.img.m.cpu == macho::CPU_ARM64 {
        for f in exe.img.initializers() {
            crate::rosetta::call_guest_init(f, argc, argv as u64, envp as u64, apple as u64, libsystem::program_vars() as u64);
        }
        crate::rosetta::flush_disk_cache();
        if prof {
            eprintln!(
                "obuntu-mac [startup-profile]: load_tree={:.1}ms finish_cum={:.1}ms exe_init_cum={:.1}ms",
                t_load.as_secs_f64() * 1000.0,
                t_fin.as_secs_f64() * 1000.0,
                t_run.elapsed().as_secs_f64() * 1000.0,
            );
        }
        let rc = crate::rosetta::call_guest_main(exe.img.base + entry, argc, argv as u64, envp as u64, apple as u64);
        crate::rosetta::flush_disk_cache();
        return Ok(rc);
    }
    type Init = unsafe extern "C" fn(i32, *const *const i8, *const *const i8, *const *const i8, *const c_void);
    for f in exe.img.initializers() {
        let f: Init = unsafe { std::mem::transmute(f) };
        unsafe { f(argc, argv, envp, apple, libsystem::program_vars()) };
    }
    if prof {
        eprintln!(
            "obuntu-mac [startup-profile]: load_tree={:.1}ms finish_cum={:.1}ms exe_init_cum={:.1}ms",
            t_load.as_secs_f64() * 1000.0,
            t_fin.as_secs_f64() * 1000.0,
            t_run.elapsed().as_secs_f64() * 1000.0,
        );
    }
    type Main = unsafe extern "C" fn(i32, *const *const i8, *const *const i8, *const *const i8) -> i32;
    let main: Main = unsafe { std::mem::transmute(exe.img.base + entry) };
    Ok(unsafe { main(argc, argv, envp, apple) })
}

/// Images currently mapped, in dyld order (the main executable is index 0).
pub fn dyld_count() -> u32 {
    IMAGES.read().unwrap().len() as u32
}
pub fn dyld_header(i: u32) -> u64 {
    let g = IMAGES.read().unwrap();
    g.get(i as usize).map(|l| l.img.base).unwrap_or(0)
}
pub fn dyld_slide(i: u32) -> u64 {
    let g = IMAGES.read().unwrap();
    g.get(i as usize).map(|l| l.img.slide).unwrap_or(0)
}
pub fn dyld_name(i: u32) -> *const i8 {
    static NAMES: std::sync::Mutex<Vec<std::ffi::CString>> = std::sync::Mutex::new(Vec::new());
    let g = IMAGES.read().unwrap();
    let Some(l) = g.get(i as usize) else { return std::ptr::null() };
    let mut names = NAMES.lock().unwrap();
    if names.len() <= i as usize {
        names.resize_with(i as usize + 1, || std::ffi::CString::new("").unwrap());
    }
    if names[i as usize].as_bytes().is_empty() {
        names[i as usize] = std::ffi::CString::new(l.img.path.clone()).unwrap_or_default();
    }
    names[i as usize].as_ptr()
}
pub fn section_data(header: u64, seg: &str, sect: &str) -> Option<(u64, u64)> {
    let g = IMAGES.read().unwrap();
    for l in g.iter() {
        if l.img.base == header {
            for s in &l.img.m.segments {
                if s.name == seg {
                    for c in &s.sections {
                        if c.sectname == sect {
                            return Some((c.addr + l.img.slide, c.size));
                        }
                    }
                }
            }
        }
    }
    None
}

/// Current protection (VM_PROT bits) of the Mac image segment containing `addr`,
/// or None when the address is not inside a loaded Mac image.
pub fn segment_prot(addr: u64) -> Option<i32> {
    let imgs = IMAGES.read().ok()?;
    for l in imgs.iter() {
        for s in l.img.m.segments.iter().filter(|s| s.vmsize > 0 && s.name != "__PAGEZERO") {
            let lo = s.vmaddr.wrapping_add(l.img.slide);
            if addr >= lo && addr < lo + s.vmsize {
                let p = (s.prot & 7) as i32;
                return Some(if p == 0 { 1 } else { p });
            }
        }
    }
    None
}

/// "image+offset" for an address inside a loaded Mac image (no dladdr; signal-safe lookup).
pub fn describe_mac_only(addr: u64) -> String {
    if let Ok(imgs) = IMAGES.try_read() {
        for l in imgs.iter() {
            for s in l.img.m.segments.iter().filter(|s| s.vmsize > 0 && s.name != "__PAGEZERO") {
                let lo = s.vmaddr.wrapping_add(l.img.slide);
                if addr >= lo && addr < lo + s.vmsize {
                    let name = l.img.path.rsplit('/').next().unwrap_or(&l.img.path);
                    return format!("{name}+{:#x} ({})", addr - l.img.base, s.name);
                }
            }
        }
    }
    format!("{addr:#x}")
}

/// Return the full path of the loaded Mach-O image containing `addr`, if any.
pub fn image_path_for_addr(addr: u64) -> Option<String> {
    if addr == 0 {
        return None;
    }
    if let Ok(imgs) = IMAGES.try_read() {
        for l in imgs.iter() {
            for s in l.img.m.segments.iter().filter(|s| s.vmsize > 0 && s.name != "__PAGEZERO") {
                let lo = s.vmaddr.wrapping_add(l.img.slide);
                if addr >= lo && addr < lo.saturating_add(s.vmsize) {
                    return Some(l.img.path.clone());
                }
            }
        }
    }
    None
}

/// Return paths of all currently loaded Mach-O images (executable + frameworks/dylibs).
pub fn loaded_image_paths() -> Vec<String> {
    if let Ok(imgs) = IMAGES.try_read() {
        return imgs.iter().map(|l| l.img.path.clone()).collect();
    }
    Vec::new()
}

/// `file+0xoffset` of a Linux-side address (offsets into obuntu-mac symbolize with `nm`).
pub fn host_offset(addr: u64) -> String {
    #[repr(C)]
    struct DlInfo { fname: *const i8, fbase: u64, sname: *const i8, saddr: u64 }
    extern "C" { fn dladdr(a: u64, i: *mut DlInfo) -> i32; }
    let mut i = DlInfo { fname: std::ptr::null(), fbase: 0, sname: std::ptr::null(), saddr: 0 };
    if addr == 0 || unsafe { dladdr(addr, &mut i) } == 0 || i.fname.is_null() {
        return format!("{addr:#x}");
    }
    let f = unsafe { std::ffi::CStr::from_ptr(i.fname) }.to_string_lossy().rsplit('/').next().unwrap_or("").to_string();
    format!("{f}+{:#x}", addr - i.fbase)
}

/// "image+offset" for an address inside a loaded Mac image (for crash reports).
pub fn describe(addr: u64) -> String {
    if let Ok(imgs) = IMAGES.try_read() {
        for l in imgs.iter() {
            for s in l.img.m.segments.iter().filter(|s| s.vmsize > 0 && s.name != "__PAGEZERO") {
                let lo = s.vmaddr.wrapping_add(l.img.slide);
                if addr >= lo && addr < lo + s.vmsize {
                    let name = l.img.path.rsplit('/').next().unwrap_or(&l.img.path);
                    return format!("{name}+{:#x} ({})", addr - l.img.base, s.name);
                }
            }
        }
    }
    // Linux side (Obuntu's macOS layer, glibc, libc++...): name it with dladdr
    #[repr(C)]
    struct DlInfo { fname: *const i8, fbase: u64, sname: *const i8, saddr: u64 }
    extern "C" { fn dladdr(a: u64, i: *mut DlInfo) -> i32; }
    let mut i = DlInfo { fname: std::ptr::null(), fbase: 0, sname: std::ptr::null(), saddr: 0 };
    if unsafe { dladdr(addr, &mut i) } != 0 {
        let f = if i.fname.is_null() { String::new() } else { unsafe { std::ffi::CStr::from_ptr(i.fname) }.to_string_lossy().rsplit('/').next().unwrap_or("").to_string() };
        if !i.sname.is_null() {
            let n = unsafe { std::ffi::CStr::from_ptr(i.sname) }.to_string_lossy().to_string();
            return format!("{f}!{n}+{:#x}", addr - i.saddr);
        }
        return format!("{f}+{:#x}", addr - i.fbase);
    }
    format!("{addr:#x} (not in a Mac image)")
}

fn write_raw_crash_banner(sig: i32, rip: u64, fault: u64, rsp: u64, r15: u64, rdi: u64, rsi: u64) {
    extern "C" { fn write(fd: i32, buf: *const u8, n: usize) -> isize; }
    let mut buf = [0u8; 512];
    let mut n = 0usize;
    let push_s = |b: &mut [u8], n: &mut usize, s: &[u8]| {
        let k = s.len().min(b.len() - *n);
        b[*n..*n + k].copy_from_slice(&s[..k]);
        *n += k;
    };
    let push_hex = |b: &mut [u8], n: &mut usize, mut v: u64| {
        const H: &[u8; 16] = b"0123456789abcdef";
        let mut tmp = [0u8; 18];
        tmp[0] = b'0';
        tmp[1] = b'x';
        let mut i = 18;
        if v == 0 {
            i -= 1;
            tmp[i] = b'0';
        } else {
            while v != 0 && i > 2 {
                i -= 1;
                tmp[i] = H[(v & 0xf) as usize];
                v >>= 4;
            }
        }
        tmp[i - 2] = b'0';
        tmp[i - 1] = b'x';
        push_s(b, n, &tmp[i - 2..]);
    };
    push_s(&mut buf, &mut n, b"obuntu-mac: [raw-sig] sig=");
    push_hex(&mut buf, &mut n, sig as u64);
    push_s(&mut buf, &mut n, b" rip=");
    push_hex(&mut buf, &mut n, rip);
    push_s(&mut buf, &mut n, b" fault=");
    push_hex(&mut buf, &mut n, fault);
    push_s(&mut buf, &mut n, b" rsp=");
    push_hex(&mut buf, &mut n, rsp);
    push_s(&mut buf, &mut n, b" rdi=");
    push_hex(&mut buf, &mut n, rdi);
    push_s(&mut buf, &mut n, b" rsi=");
    push_hex(&mut buf, &mut n, rsi);
    push_s(&mut buf, &mut n, b" r15=");
    push_hex(&mut buf, &mut n, r15);
    if rsp >= 0x10000 && (rsp & 7) == 0 && rsp.abs_diff(fault) >= 4096 {
        let ret = unsafe { *(rsp as *const u64) };
        push_s(&mut buf, &mut n, b" [rsp]=");
        push_hex(&mut buf, &mut n, ret);
    }
    // Name the Mac image holding rip (no allocation: try_read + borrowed path bytes).
    if let Ok(imgs) = IMAGES.try_read() {
        for l in imgs.iter() {
            let (lo, hi) = l.img.mapped_range();
            if rip >= lo && rip < hi {
                let p = l.img.path.as_bytes();
                let base = p.iter().rposition(|&c| c == b'/').map(|i| &p[i + 1..]).unwrap_or(p);
                push_s(&mut buf, &mut n, b" in ");
                push_s(&mut buf, &mut n, base);
                push_s(&mut buf, &mut n, b"+");
                push_hex(&mut buf, &mut n, rip - l.img.base);
                break;
            }
        }
    }
    push_s(&mut buf, &mut n, b"\n");
    unsafe { write(2, buf.as_ptr(), n); }
}

/// A fatal signal is about to go to the app's own handler (e.g. Chromium's crashpad),
/// which replaces Obuntu's: write Obuntu's report first (image+offset, instruction
/// bytes) so every crash names where it happened. At most 3 per process, because some
/// engines raise SIGSEGV on purpose (V8/WebAssembly guard pages) and recover.
pub fn note_fatal_signal(sig: i32, info: *const u8, ctx: *const u8) {
    static SEEN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    if info.is_null() || ctx.is_null() || SEEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed) >= 3 {
        return;
    }
    unsafe {
        let fault = *(info.add(16) as *const u64);
        let gregs = ctx.add(40) as *const u64;
        let (r15, rdi, rsi, rsp, rip) = (*gregs.add(7), *gregs.add(8), *gregs.add(9), *gregs.add(15), *gregs.add(16));
        extern "C" {
            fn write(fd: i32, buf: *const u8, n: usize) -> isize;
        }
        let hdr = b"obuntu-mac: [fatal signal, passed to the app's own handler]\n";
        write(2, hdr.as_ptr(), hdr.len());
        write_raw_crash_banner(sig, rip, fault, rsp, r15, rdi, rsi);
    }
}

extern "C" fn crash_handler(sig: i32, info: *const u8, ctx: *const u8) {
    unsafe {
        let fault = *(info.add(16) as *const u64);
        let gregs = ctx.add(40) as *const u64;
        let r15 = *gregs.add(7);
        let rdi = *gregs.add(8);
        let rsi = *gregs.add(9);
        let rbp = *gregs.add(10);
        let rdx = *gregs.add(12);
        let rax = *gregs.add(13);
        let rcx = *gregs.add(14);
        let rsp = *gregs.add(15);
        let rip = *gregs.add(16);
        write_raw_crash_banner(sig, rip, fault, rsp, r15, rdi, rsi);
        if sig == 6 {
            // Async-signal-safe path: SIGABRT may fire while glibc holds its malloc lock,
            // so never allocate (no eprintln!/format!) — dump backtrace + Rosetta PC via raw fd 2.
            extern "C" {
                fn backtrace(buf: *mut *mut std::ffi::c_void, size: i32) -> i32;
                fn backtrace_symbols_fd(buf: *const *mut std::ffi::c_void, size: i32, fd: i32);
                fn _exit(status: i32) -> !;
                fn write(fd: i32, buf: *const u8, n: usize) -> isize;
            }
            if let Some((gpc, glr, gx0, gx1)) = crate::rosetta::last_guest_regs() {
                write_raw_crash_banner(sig, gpc, glr, gx0, gx1, 0, 0);
            }
            let mut addrs = [std::ptr::null_mut(); 32];
            let cnt = backtrace(addrs.as_mut_ptr(), 32);
            let hdr = b"obuntu-mac: [sigabrt backtrace]\n";
            write(2, hdr.as_ptr(), hdr.len());
            if cnt > 0 {
                backtrace_symbols_fd(addrs.as_ptr(), cnt, 2);
            }
            _exit(134);
        }
        if let Some(report) = crate::rosetta::describe_fault(rip, gregs) {
            eprintln!("obuntu-mac: crash (signal {sig}) touching {fault:#x}; {report}");
            signal(sig, 0);
            return;
        }
        eprintln!(
            "obuntu-mac: crash (signal {sig}) at {} touching {fault:#x} (rsp={rsp:#x} rbp={rbp:#x} rax={rax:#x} rdi={rdi:#x} rsi={rsi:#x} rdx={rdx:#x} rcx={rcx:#x})",
            describe(rip),
        );
        let stack_fault = rsp.abs_diff(fault) < 8192;
        if !stack_fault && rsp >= 0x10000 && (rsp & 7) == 0 {
            let ret = *(rsp as *const u64);
            eprintln!("obuntu-mac:   [rsp] = {}", describe(ret));
            if rip == 0 {
                if let Some(n) = null_call_name(ret) {
                    eprintln!("obuntu-mac: the program called {n} (a weak import Obuntu does not provide yet)");
                }
            }
        }
        let mut fp = rbp;
        let stack_hi = rsp.saturating_add(4 * 1024 * 1024);
        let mut printed_frames = 0usize;
        for i in 0..16 {
            if fp < rsp || fp >= stack_hi || (fp & 7) != 0 || fp.abs_diff(fault) < 64 {
                break;
            }
            let next_fp = *(fp as *const u64);
            let ra = *((fp + 8) as *const u64);
            eprintln!("obuntu-mac:   #{i}: {}", describe(ra));
            printed_frames += 1;
            if next_fp <= fp {
                break;
            }
            fp = next_fp;
        }
        if (printed_frames <= 1 || rip == 0) && rsp >= 0x10000 && (rsp & 7) == 0 {
            extern "C" {
                fn backtrace(buf: *mut *mut std::ffi::c_void, size: i32) -> i32;
                fn backtrace_symbols_fd(buf: *const *mut std::ffi::c_void, size: i32, fd: i32);
            }
            let mut addrs = [std::ptr::null_mut(); 24];
            let cnt = backtrace(addrs.as_mut_ptr(), 24);
            if cnt > 0 {
                eprintln!("obuntu-mac:   [native backtrace]");
                backtrace_symbols_fd(addrs.as_ptr(), cnt, 2);
            }
            for off in 0..48usize {
                let v = *((rsp as *const u64).add(off));
                if v >= 0x10000 {
                    let d = describe(v);
                    if !d.ends_with("(not in a Mac image)") {
                        eprintln!("obuntu-mac:   stack[+{:#x}]: {}", off * 8, d);
                    }
                }
            }
        }
        if segment_prot(rip).is_some() {
            let code = std::slice::from_raw_parts(rip as *const u8, 8);
            eprintln!("obuntu-mac:   code {:02x?}", code);
        }
        if let Ok(maps) = std::fs::read_to_string("/proc/self/maps") {
            for line in maps.lines() {
                if let Some((range, _)) = line.split_once(' ') {
                    if let Some((a, b)) = range.split_once('-') {
                        if let (Ok(lo), Ok(hi)) = (u64::from_str_radix(a, 16), u64::from_str_radix(b, 16)) {
                            if rip >= lo && rip < hi {
                                eprintln!("obuntu-mac:   vma: {line}");
                                break;
                            }
                        }
                    }
                }
            }
        }
        // restore the default action and let the signal kill the process normally
        signal(sig, 0);
    }
}

extern "C" {
    fn signal(sig: i32, h: usize) -> usize;
    fn sigaction(sig: i32, act: *const u8, old: *mut u8) -> i32;
    fn sigaltstack(ss: *const u8, old_ss: *mut u8) -> i32;
}

/// Report crashes inside Mac code (Mac apps may install their own handlers later).
pub fn install_crash_report() {
    static mut ALT_STACK: [u8; 65536] = [0; 65536];
    let mut ss = [0u8; 24];
    unsafe {
        // glibc's backtrace() loads its unwinder on first use, which allocates; do that now,
        // so the SIGABRT report (raised with the malloc lock held) can call it safely.
        extern "C" {
            fn backtrace(buf: *mut *mut std::ffi::c_void, size: i32) -> i32;
        }
        let mut warm = [std::ptr::null_mut(); 4];
        backtrace(warm.as_mut_ptr(), 4);
        let ptr = std::ptr::addr_of_mut!(ALT_STACK) as u64;
        ss[0..8].copy_from_slice(&ptr.to_le_bytes());
        ss[8..12].copy_from_slice(&0i32.to_le_bytes()); // ss_flags = 0
        ss[16..24].copy_from_slice(&(65536usize as u64).to_le_bytes());
        sigaltstack(ss.as_ptr(), std::ptr::null_mut());
    }
    // struct sigaction (glibc x86_64): handler(8), mask(128), flags(4), pad, restorer(8)
    let mut act = [0u8; 152];
    act[..8].copy_from_slice(&(crash_handler as usize as u64).to_le_bytes());
    let flags: u32 = 0x4 | 0x0800_0000 | 0x8000_0000; // SA_SIGINFO | SA_ONSTACK | SA_RESETHAND
    act[136..140].copy_from_slice(&flags.to_le_bytes());
    for sig in [11, 7, 4, 8, 5, 6] {
        unsafe { sigaction(sig, act.as_ptr(), std::ptr::null_mut()) };
    }
}

/// Import slots that were bound to 0 (weak imports Obuntu does not provide yet), so a
/// crash at address 0 can say which macOS function the program tried to call.
static NULL_BINDS: std::sync::Mutex<Vec<(u64, String)>> = std::sync::Mutex::new(Vec::new());
fn note_null_bind(slot: u64, name: &str) {
    if let Ok(mut v) = NULL_BINDS.lock() {
        v.push((slot, name.to_string()));
    }
}
/// For a crash at address 0: decode the `call [rip+disp32]` (ff 15) just before the
/// return address and name the import whose slot was empty.
pub fn null_call_name(ret: u64) -> Option<String> {
    let addr = ret.checked_sub(6)?;
    if segment_prot(addr).is_none() {
        return None;
    }
    let p = addr as *const u8;
    let b = unsafe { std::slice::from_raw_parts(p, 6) };
    if b[0] != 0xff || b[1] != 0x15 {
        return None;
    }
    let disp = i32::from_le_bytes([b[2], b[3], b[4], b[5]]) as i64;
    let slot = (ret as i64 + disp) as u64;
    NULL_BINDS.try_lock().ok()?.iter().find(|(s, _)| *s == slot).map(|(_, n)| n.clone())
}

// ---- dyld's public image-notification API

static ADD_IMAGE_CBS: std::sync::Mutex<Vec<u64>> = std::sync::Mutex::new(Vec::new());
static REMOVE_IMAGE_CBS: std::sync::Mutex<Vec<u64>> = std::sync::Mutex::new(Vec::new());

/// _dyld_register_func_for_add_image: called at once for every image already
/// loaded, then for each image loaded later (dyld semantics).
pub extern "C" fn dyld_register_add_image(cb: u64) {
    if cb == 0 {
        return;
    }
    ADD_IMAGE_CBS.lock().unwrap().push(cb);
    let imgs: Vec<(u64, u64)> = IMAGES.read().unwrap().iter().map(|l| (l.img.base, l.img.slide)).collect();
    if crate::rosetta::is_guest_code(cb) {
        for (base, slide) in imgs {
            crate::rosetta::call_guest_2(cb, base, slide);
        }
    } else {
        let f: extern "C" fn(u64, i64) = unsafe { std::mem::transmute(cb) };
        for (base, slide) in imgs {
            f(base, slide as i64);
        }
    }
}
/// _dyld_register_func_for_remove_image: Mac images are never unloaded by Obuntu
/// (dlclose keeps them mapped, as dyld does for images with Objective-C metadata),
/// so the callback is stored and only runs if an image is ever removed.
pub extern "C" fn dyld_register_remove_image(cb: u64) {
    if cb != 0 {
        REMOVE_IMAGE_CBS.lock().unwrap().push(cb);
    }
}
/// The Mach-O header of the image containing `addr`, or NULL.
pub extern "C" fn dyld_image_header_containing_address(addr: u64) -> u64 {
    let imgs = IMAGES.read().unwrap();
    for l in imgs.iter() {
        let (lo, hi) = l.img.mapped_range();
        if addr >= lo && addr < hi {
            return l.img.base;
        }
    }
    0
}
/// Path of the image containing `addr` (a C string that lives as long as the image).
pub extern "C" fn dyld_image_path_containing_address(addr: u64) -> *const i8 {
    let mh = dyld_image_header_containing_address(addr);
    if mh == 0 {
        return std::ptr::null();
    }
    let n = IMAGES.read().unwrap().iter().position(|l| l.img.base == mh);
    match n {
        Some(i) => crate::loader::dyld_name(i as u32),
        None => std::ptr::null(),
    }
}
/// _NSGetMachExecuteHeader: the main executable's Mach-O header.
pub extern "C" fn ns_get_mach_execute_header() -> u64 {
    IMAGES.read().unwrap().iter().find(|l| l.img.m.filetype == 2).map(|l| l.img.base).unwrap_or(0)
}
/// macOS versions packed as 0xMMMMmmpp.
fn packed_version(v: &str) -> u32 {
    let mut it = v.split('.').map(|x| x.parse::<u32>().unwrap_or(0));
    let (a, b, c) = (it.next().unwrap_or(0), it.next().unwrap_or(0), it.next().unwrap_or(0));
    (a << 16) | (b << 8) | c
}
fn image_versions(mh: u64) -> Option<(u32, u32)> {
    let imgs = IMAGES.read().unwrap();
    let l = imgs.iter().find(|l| l.img.base == mh)?;
    let d = &l.img.data;
    let ncmds = macho::le32(d, 16) as usize;
    let mut p = 32;
    for _ in 0..ncmds {
        let (cmd, size) = (macho::le32(d, p), macho::le32(d, p + 4) as usize);
        match cmd {
            0x32 => return Some((macho::le32(d, p + 12), macho::le32(d, p + 16))), // LC_BUILD_VERSION: minos, sdk
            0x24 => return Some((macho::le32(d, p + 8), macho::le32(d, p + 12))),  // LC_VERSION_MIN_MACOSX
            _ => {}
        }
        p += size;
    }
    None
}
/// dyld_get_sdk_version(mh) / dyld_get_min_os_version(mh): from the image's load commands.
pub extern "C" fn dyld_get_sdk_version(mh: u64) -> u32 {
    image_versions(mh).map(|v| v.1).unwrap_or(0)
}
pub extern "C" fn dyld_get_min_os_version(mh: u64) -> u32 {
    image_versions(mh).map(|v| v.0).unwrap_or(0)
}
pub extern "C" fn dyld_get_program_sdk_version() -> u32 {
    dyld_get_sdk_version(ns_get_mach_execute_header())
}
pub extern "C" fn dyld_get_program_min_os_version() -> u32 {
    dyld_get_min_os_version(ns_get_mach_execute_header())
}
/// The macOS version Obuntu reports, packed (used by availability checks).
pub fn running_os_packed() -> u32 {
    packed_version(crate::frameworks::macos_version::PRODUCT)
}
/// _dyld_is_memory_immutable: true only for read-only, non-writable image segments.
pub extern "C" fn dyld_is_memory_immutable(addr: u64, len: usize) -> bool {
    let imgs = IMAGES.read().unwrap();
    for l in imgs.iter() {
        for s in l.img.m.segments.iter().filter(|s| s.vmsize > 0 && s.name != "__PAGEZERO") {
            let lo = s.vmaddr.wrapping_add(l.img.slide);
            if addr >= lo && addr + len as u64 <= lo + s.vmsize {
                return s.prot & 2 == 0;
            }
        }
    }
    false
}

/// Each Mac app gets its own Mach broker (bootstrap namespace), in a runtime dir named
/// after its bundle id, so no other app, test run or broker failure can disturb it.
/// The app's own helper processes inherit the setting (environment), so they share
/// it with their parent; a second launch of the same app finds the first copy there.
fn per_app_ipc_dir() {
    if std::env::var_os("OBUNTU_MAC_IPC_RUNTIME_DIR").is_some() {
        return; // inherited from the parent app, or set explicitly
    }
    // Read the identifier straight from Info.plist. Building the main CFBundle here would
    // create its CF objects before the Objective-C classes they bridge to exist, and the app
    // would then see an Info dictionary whose arrays and strings fail `isKindOfClass:`.
    let exe = std::path::PathBuf::from(crate::libsystem::executable_path());
    let id = exe
        .ancestors()
        .find(|a| a.extension().is_some_and(|e| e == "app"))
        .and_then(|app| std::fs::read(app.join("Contents/Info.plist")).ok())
        .and_then(|data| crate::frameworks::corefoundation::cf::plist_top_string(&data, "CFBundleIdentifier"))
        .unwrap_or_else(|| {
            std::path::Path::new(&crate::libsystem::executable_path())
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "unknown".into())
        });
    let safe: String = id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' { c } else { '_' }).collect();
    let uid = unsafe { libc_getuid() };
    let base = std::env::var("XDG_RUNTIME_DIR").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| format!("/run/user/{uid}"));
    let dir = format!("{base}/obuntu-mac/apps/{safe}");
    if std::fs::create_dir_all(&dir).is_ok() {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(format!("{base}/obuntu-mac"), std::fs::Permissions::from_mode(0o700));
        let _ = std::fs::set_permissions(format!("{base}/obuntu-mac/apps"), std::fs::Permissions::from_mode(0o700));
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        std::env::set_var("OBUNTU_MAC_IPC_RUNTIME_DIR", &dir);
    }
}
extern "C" {
    #[link_name = "getuid"]
    fn libc_getuid() -> u32;
}
