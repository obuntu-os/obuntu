//! Lock-free single-producer / single-consumer f32 PCM ring buffer for real-time PipeWire audio callbacks.

use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Lock-free SPSC PCM f32 ring buffer with power-of-two masking.
pub struct AudioRingBuffer {
    buf: Box<[UnsafeCell<f32>]>,
    mask: usize,
    write_pos: AtomicUsize,
    read_pos: AtomicUsize,
}

unsafe impl Send for AudioRingBuffer {}
unsafe impl Sync for AudioRingBuffer {}

impl AudioRingBuffer {
    pub fn new(capacity_pow2: usize) -> Self {
        let cap = capacity_pow2.max(256).next_power_of_two();
        let buf: Vec<UnsafeCell<f32>> = (0..cap).map(|_| UnsafeCell::new(0.0f32)).collect();
        Self {
            buf: buf.into_boxed_slice(),
            mask: cap - 1,
            write_pos: AtomicUsize::new(0),
            read_pos: AtomicUsize::new(0),
        }
    }

    pub fn capacity(&self) -> usize {
        self.buf.len()
    }

    pub fn available_read(&self) -> usize {
        let w = self.write_pos.load(Ordering::Acquire);
        let r = self.read_pos.load(Ordering::Relaxed);
        w.wrapping_sub(r)
    }

    pub fn available_write(&self) -> usize {
        self.buf.len().saturating_sub(self.available_read())
    }

    pub fn push(&mut self, samples: &[f32]) -> usize {
        self.push_shared(samples)
    }

    /// Lock-free producer push usable across shared `Arc<AudioRingBuffer>` (single producer).
    pub fn push_shared(&self, samples: &[f32]) -> usize {
        let w = self.write_pos.load(Ordering::Relaxed);
        let r = self.read_pos.load(Ordering::Acquire);
        let free = self.buf.len() - w.wrapping_sub(r);
        let n = samples.len().min(free);
        for (i, &s) in samples[..n].iter().enumerate() {
            unsafe { *self.buf[(w + i) & self.mask].get() = s; }
        }
        self.write_pos.store(w.wrapping_add(n), Ordering::Release);
        n
    }

    /// Lock-free consumer pop usable across shared `Arc<AudioRingBuffer>` (single consumer).
    pub fn pop(&self, out: &mut [f32]) -> usize {
        let r = self.read_pos.load(Ordering::Relaxed);
        let w = self.write_pos.load(Ordering::Acquire);
        let avail = w.wrapping_sub(r);
        let n = out.len().min(avail);
        for (i, slot) in out[..n].iter_mut().enumerate() {
            *slot = unsafe { *self.buf[(r + i) & self.mask].get() };
        }
        self.read_pos.store(r.wrapping_add(n), Ordering::Release);
        n
    }

    pub fn clear(&self) {
        let w = self.write_pos.load(Ordering::Acquire);
        self.read_pos.store(w, Ordering::Release);
    }
}
