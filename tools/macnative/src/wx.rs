//! W^X code pages for generated trampolines: memory is never writable and
//! executable at the same time. Pages are written while read/write, then
//! switched to read/execute.

use std::sync::Mutex;

extern "C" {
    fn mmap(addr: *mut u8, len: usize, prot: i32, flags: i32, fd: i32, off: i64) -> *mut u8;
    fn munmap(addr: *mut u8, len: usize) -> i32;
    fn mprotect(addr: *mut u8, len: usize, prot: i32) -> i32;
    fn memfd_create(name: *const i8, flags: u32) -> i32;
    fn ftruncate(fd: i32, len: i64) -> i32;
    fn close(fd: i32) -> i32;
}

pub struct CodeArea {
    state: Mutex<(u64, u64)>, // (rx_base, rw_base); rw_base == 0 means mprotect fallback
    size: usize,
}

impl CodeArea {
    pub const fn new(size: usize) -> Self {
        CodeArea { state: Mutex::new((0, 0)), size }
    }
    /// Copy `code` to `rx_base + off` using a dual-mapped memfd (never strips PROT_EXEC
    /// from live executing threads), falling back to mprotect RW->RX toggling only if memfd fails.
    pub fn write(&self, off: u64, code: &[u8]) -> u64 {
        let mut st = self.state.lock().unwrap();
        if st.0 == 0 {
            let sz = (self.size + 0xfff) & !0xfff;
            let fd = unsafe { memfd_create(c"obuntu_code_area".as_ptr(), 1 /* MFD_CLOEXEC */) };
            let mut ok = false;
            if fd >= 0 {
                if unsafe { ftruncate(fd, sz as i64) } == 0 {
                    let rw = unsafe { mmap(std::ptr::null_mut(), sz, 1 | 2, 0x01 /* MAP_SHARED */, fd, 0) };
                    let rx = unsafe { mmap(std::ptr::null_mut(), sz, 1 | 4, 0x01 /* MAP_SHARED */, fd, 0) };
                    if rw as isize != -1 && rx as isize != -1 {
                        *st = (rx as u64, rw as u64);
                        ok = true;
                    } else {
                        if rw as isize != -1 { unsafe { munmap(rw, sz) }; }
                        if rx as isize != -1 { unsafe { munmap(rx, sz) }; }
                    }
                }
                unsafe { close(fd) };
            }
            if !ok {
                let rx = unsafe { mmap(std::ptr::null_mut(), sz, 1 | 4, 0x22, -1, 0) } as u64;
                *st = (rx, 0);
            }
        }
        let (rx_base, rw_base) = *st;
        if rw_base != 0 {
            unsafe {
                std::ptr::copy_nonoverlapping(code.as_ptr(), (rw_base + off) as *mut u8, code.len());
            }
            return rx_base + off;
        }
        let page = (rx_base + off) & !0xfff;
        let end = (rx_base + off + code.len() as u64 + 0xfff) & !0xfff;
        unsafe {
            mprotect(page as *mut u8, (end - page) as usize, 1 | 2);
            std::ptr::copy_nonoverlapping(code.as_ptr(), (rx_base + off) as *mut u8, code.len());
            mprotect(page as *mut u8, (end - page) as usize, 1 | 4);
        }
        rx_base + off
    }
}

/// Thread-safe W^X code chunk for JIT emission: never maps any page RWX.
/// Uses a dual-mapped memfd (one RW alias for writing, one RX alias for executing)
/// so live executing threads never see a page lose PROT_EXEC; falls back to
/// mprotect RW->RX toggling if memfd_create is unavailable.
pub struct WxChunk {
    rx_base: u64,
    rw_base: u64, // 0 if fallback mprotect mode
    size: usize,
    used: usize,
}

impl WxChunk {
    pub fn new(size: usize) -> Result<Self, String> {
        let size = (size + 0xfff) & !0xfff;
        let fd = unsafe { memfd_create(c"obuntu_rosetta_jit".as_ptr(), 1 /* MFD_CLOEXEC */) };
        if fd >= 0 {
            if unsafe { ftruncate(fd, size as i64) } == 0 {
                let rw = unsafe { mmap(std::ptr::null_mut(), size, 1 | 2, 0x01 /* MAP_SHARED */, fd, 0) };
                let rx = unsafe { mmap(std::ptr::null_mut(), size, 1 | 4, 0x01 /* MAP_SHARED */, fd, 0) };
                unsafe { close(fd) };
                if rw as isize != -1 && rx as isize != -1 {
                    return Ok(WxChunk { rx_base: rx as u64, rw_base: rw as u64, size, used: 0 });
                }
                if rw as isize != -1 {
                    unsafe { munmap(rw, size) };
                }
                if rx as isize != -1 {
                    unsafe { munmap(rx, size) };
                }
            } else {
                unsafe { close(fd) };
            }
        }
        // Fallback: single RX mapping toggled to RW strictly during copy
        let rx = unsafe { mmap(std::ptr::null_mut(), size, 1 | 4, 0x22, -1, 0) };
        if rx as isize == -1 {
            return Err("WxChunk mmap failed".into());
        }
        Ok(WxChunk { rx_base: rx as u64, rw_base: 0, size, used: 0 })
    }

    pub fn rx_base(&self) -> u64 {
        self.rx_base
    }
    pub fn size(&self) -> usize {
        self.size
    }
    pub fn remaining(&self) -> usize {
        self.size.saturating_sub(self.used)
    }
    pub fn contains_rx(&self, addr: u64) -> bool {
        addr >= self.rx_base && addr < self.rx_base + self.size as u64
    }

    /// Allocate `len` bytes aligned to `align` (power of 2) and return `(rx_addr, offset)`.
    pub fn reserve(&mut self, len: usize, align: usize) -> Option<(u64, usize)> {
        let a = align.max(1);
        let off = (self.used + a - 1) & !(a - 1);
        if off + len > self.size {
            return None;
        }
        self.used = off + len;
        Some((self.rx_base + off as u64, off))
    }

    /// Write `code` at `off` (previously reserved) without ever creating RWX memory.
    pub fn write_at(&self, off: usize, code: &[u8]) -> u64 {
        debug_assert!(off + code.len() <= self.size);
        if self.rw_base != 0 {
            unsafe {
                std::ptr::copy_nonoverlapping(code.as_ptr(), (self.rw_base + off as u64) as *mut u8, code.len());
            }
            std::sync::atomic::fence(std::sync::atomic::Ordering::Release);
        } else {
            let start = self.rx_base + off as u64;
            let page = start & !0xfff;
            let end = (start + code.len() as u64 + 0xfff) & !0xfff;
            unsafe {
                mprotect(page as *mut u8, (end - page) as usize, 1 | 2);
                std::ptr::copy_nonoverlapping(code.as_ptr(), start as *mut u8, code.len());
                mprotect(page as *mut u8, (end - page) as usize, 1 | 4);
            }
        }
        self.rx_base + off as u64
    }

    /// Reset the bump pointer (only safe after all live references are invalidated).
    pub fn reset(&mut self) {
        self.used = 0;
    }
}

impl Drop for WxChunk {
    fn drop(&mut self) {
        unsafe {
            if self.rx_base != 0 {
                munmap(self.rx_base as *mut u8, self.size);
            }
            if self.rw_base != 0 {
                munmap(self.rw_base as *mut u8, self.size);
            }
        }
    }
}
