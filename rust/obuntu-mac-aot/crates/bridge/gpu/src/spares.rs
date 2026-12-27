//! Buffers and textures kept for the next one of the same shape. Getting memory from a GPU driver
//! and giving it back are among the slowest things it does, and an app drawing a frame wants the
//! same few hundred pieces every time.

use crate::vk_sys::*;
use crate::vulkan::{VulkanBufferAlloc, VulkanContext};
use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::sync::Mutex;

/// Buffers bigger than this are few, and too much to hold on to.
pub(crate) const LARGEST_BUFFER: u64 = 8 << 20;
const MIN_IN_BUFFERS: u64 = 16 << 20;
const MAX_IN_BUFFERS: u64 = 64 << 20;
const MIN_IN_IMAGES: u64 = 64 << 20;
const MAX_IN_IMAGES: u64 = 512 << 20;

/// What makes two textures interchangeable: width, height, format, mip levels, layers, samples.
pub type Shape = [u32; 6];

pub struct SpareImage {
    pub image: u64,
    pub memory: u64,
    pub view: u64,
    pub sample_view: u64,
    pub bytes: u64,
}

pub struct Spares {
    buffers: Mutex<(HashMap<u64, Vec<VulkanBufferAlloc>>, u64)>,
    /// Oldest first.
    images: Mutex<(VecDeque<(Shape, SpareImage)>, u64)>,
    max_buffer_bytes: u64,
    max_image_bytes: u64,
}

impl Default for Spares {
    fn default() -> Self {
        Self::with_limits(MAX_IN_BUFFERS, MAX_IN_IMAGES)
    }
}

/// Compute adaptive GPU spare-pool limits `(max_buffer_bytes, max_image_bytes)` from
/// device-local VRAM and host RAM so low-spec machines stay lean while high-spec GPUs
/// retain the full reuse cache without losing speed.
pub fn adaptive_limits(device_local_bytes: u64, host_ram_bytes: u64, override_mb: Option<u64>) -> (u64, u64) {
    if let Some(mb) = override_mb {
        let img = (mb << 20).clamp(16 << 20, 1024 << 20);
        let buf = (img / 8).clamp(4 << 20, MAX_IN_BUFFERS);
        return (buf, img);
    }
    let basis = match (device_local_bytes > 0, host_ram_bytes > 0) {
        (true, true) => device_local_bytes.min(host_ram_bytes),
        (true, false) => device_local_bytes,
        (false, true) => host_ram_bytes,
        (false, false) => 8u64 << 30,
    };
    // 10% of the smaller of VRAM and host RAM for images (clamped 64..512 MiB),
    // and 1.5% for host-visible buffers (clamped 16..64 MiB).
    let max_images = (basis / 10).clamp(MIN_IN_IMAGES, MAX_IN_IMAGES);
    let max_buffers = (basis / 64).clamp(MIN_IN_BUFFERS, MAX_IN_BUFFERS);
    (max_buffers, max_images)
}

fn read_host_ram_bytes() -> u64 {
    let Ok(text) = std::fs::read_to_string("/proc/meminfo") else { return 0 };
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            if let Some(kb_str) = rest.split_whitespace().next() {
                if let Ok(kb) = kb_str.parse::<u64>() {
                    return kb.saturating_mul(1024);
                }
            }
        }
    }
    0
}

/// The room a buffer of `size` is given, so that ones of nearly the same size can stand in for
/// each other: at most an eighth more than was asked, or a power of two for small ones.
pub fn room(size: u64) -> u64 {
    match size {
        0..=256 => 256,
        257..=65536 => size.next_power_of_two(),
        _ if size > LARGEST_BUFFER => size,
        _ => size.next_multiple_of(size.next_power_of_two() / 16),
    }
}

impl Spares {
    pub fn with_limits(max_buffer_bytes: u64, max_image_bytes: u64) -> Self {
        Self {
            buffers: Mutex::new((HashMap::new(), 0)),
            images: Mutex::new((VecDeque::new(), 0)),
            max_buffer_bytes,
            max_image_bytes,
        }
    }

    pub fn for_hardware(device_local_bytes: u64) -> Self {
        let override_mb = std::env::var("OBUNTU_MAC_GPU_SPARES_MB").ok().and_then(|s| s.parse::<u64>().ok());
        let (buf, img) = adaptive_limits(device_local_bytes, read_host_ram_bytes(), override_mb);
        Self::with_limits(buf, img)
    }

    pub fn buffer(&self, room: u64) -> Option<VulkanBufferAlloc> {
        let mut held = self.buffers.lock().unwrap_or_else(|e| e.into_inner());
        let found = held.0.get_mut(&room)?.pop()?;
        held.1 -= room;
        Some(found)
    }

    /// Keeps a buffer, or gives it back when there is no room for it.
    pub fn keep_buffer(&self, b: VulkanBufferAlloc) -> Result<(), VulkanBufferAlloc> {
        let mut held = self.buffers.lock().unwrap_or_else(|e| e.into_inner());
        if b.lent || b.size > LARGEST_BUFFER || b.size != room(b.size) || held.1 + b.size > self.max_buffer_bytes {
            return Err(b);
        }
        held.1 += b.size;
        held.0.entry(b.size).or_default().push(b);
        Ok(())
    }

    pub fn image(&self, shape: &Shape) -> Option<SpareImage> {
        let mut held = self.images.lock().unwrap_or_else(|e| e.into_inner());
        let at = held.0.iter().rposition(|(s, _)| s == shape)?;
        let (_, found) = held.0.remove(at)?;
        held.1 -= found.bytes;
        Some(found)
    }

    /// Keeps a texture, and returns the ones there is no longer room for.
    pub fn keep_image(&self, shape: Shape, image: SpareImage) -> Vec<SpareImage> {
        let mut held = self.images.lock().unwrap_or_else(|e| e.into_inner());
        held.1 += image.bytes;
        held.0.push_back((shape, image));
        let mut out = Vec::new();
        while held.1 > self.max_image_bytes {
            let Some((_, old)) = held.0.pop_front() else { break };
            held.1 -= old.bytes;
            out.push(old);
        }
        out
    }

    fn take_all(&self) -> (Vec<VulkanBufferAlloc>, Vec<SpareImage>) {
        let buffers = std::mem::take(&mut *self.buffers.lock().unwrap_or_else(|e| e.into_inner()));
        let images = std::mem::take(&mut *self.images.lock().unwrap_or_else(|e| e.into_inner()));
        (buffers.0.into_values().flatten().collect(), images.0.into_iter().map(|(_, i)| i).collect())
    }
}

impl VulkanContext {
    pub(crate) fn free_spare_image(&self, i: &SpareImage) {
        if i.sample_view != 0 && i.sample_view != i.view {
            unsafe { (self.fns.destroy_image_view)(self.device, i.sample_view, std::ptr::null()) };
        }
        self.destroy_image_full_raw(i.image, i.view, i.memory);
    }

    /// Gives everything kept back to the driver; whether there was anything.
    pub(crate) fn free_spares(&self) -> bool {
        let (buffers, images) = self.spares.take_all();
        let any = !buffers.is_empty() || !images.is_empty();
        for b in &buffers {
            self.free_buffer(b);
        }
        for i in &images {
            self.free_spare_image(i);
        }
        any
    }

    /// Empties a texture that held another one's picture. It must be a transfer destination.
    pub(crate) fn cmd_wipe(&self, cmd: *mut c_void, image: u64, aspect: u32) {
        let all = VkImageSubresourceRange {
            aspect_mask: aspect,
            base_mip_level: 0,
            level_count: u32::MAX,
            base_array_layer: 0,
            layer_count: u32::MAX,
        };
        let zero = [0f32; 4];
        let at = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
        unsafe {
            if aspect & 1 != 0 {
                (self.fns.cmd_clear_color_image)(cmd, image, at, &zero, 1, &all);
            } else {
                (self.fns.cmd_clear_depth_stencil_image)(cmd, image, at, &VkClearDepthStencilValue { depth: 0.0, stencil: 0 }, 1, &all);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metal::default_metal_device;

    #[test]
    fn a_buffer_has_room_for_what_was_asked_and_little_more() {
        for size in [0, 1, 256, 257, 4096, 65536, 65537, 100_000, 1 << 20, (1 << 20) + 1, LARGEST_BUFFER, LARGEST_BUFFER + 1] {
            let r = room(size);
            assert!(r >= size && r == room(r), "{size} got {r}");
            assert!(size <= 65536 || r - size <= size / 8, "{size} got {r}");
        }
    }

    #[test]
    fn adaptive_limits_scale_for_low_and_high_spec_machines() {
        // Low-spec 4 GiB RAM / 1 GiB iGPU -> 100 MiB images, 16 MiB buffers
        let (buf_lo, img_lo) = adaptive_limits(1 << 30, 4 << 30, None);
        assert_eq!(buf_lo, 16 << 20);
        assert!(img_lo >= 64 << 20 && img_lo <= 128 << 20, "img_lo={img_lo}");
        // Very low 512 MiB VRAM -> clamped to 64 MiB floor
        let (buf_min, img_min) = adaptive_limits(512 << 20, 4 << 30, None);
        assert_eq!(buf_min, 16 << 20);
        assert_eq!(img_min, 64 << 20);
        // High-spec 16 GiB VRAM / 32 GiB RAM -> full 512 MiB images, 64 MiB buffers
        let (buf_hi, img_hi) = adaptive_limits(16 << 30, 32 << 30, None);
        assert_eq!(buf_hi, 64 << 20);
        assert_eq!(img_hi, 512 << 20);
        // Explicit override
        let (buf_ov, img_ov) = adaptive_limits(16 << 30, 32 << 30, Some(128));
        assert_eq!(img_ov, 128 << 20);
        assert_eq!(buf_ov, 16 << 20);
    }

    #[test]
    fn what_was_kept_is_handed_out_again_without_what_it_held() {
        let device = default_metal_device();
        let Some(vk) = device.vulkan.as_ref() else { return };
        // A size and shapes no other test uses.
        let length = (3 << 20) + 4242;
        let mut first = device.new_buffer(length);
        unsafe { std::ptr::write_bytes(first.contents(), 7, length) };
        drop(first);
        let mut again = device.new_buffer(length);
        assert!(unsafe { std::slice::from_raw_parts(again.contents(), length) }.iter().all(|&b| b == 0));

        for (format, bytes) in [(70, 4), (252, 4), (53, 4)] {
            let make = || vk.create_image_full(37, 41, 1, format, 1, 1, 1).unwrap();
            let one = make();
            let full = vec![0x3fu8; 37 * 41 * bytes];
            vk.upload_image_region(&one, 0, 0, 37, 41, 0, 0, &full, 37 * bytes).unwrap();
            assert!(vk.download_image_region(&one, 0, 0, 37, 41, 0, 0).unwrap() == full);
            let was = one.image;
            drop(one);
            let two = make();
            assert_eq!(two.image, was, "format {format} was not kept");
            assert!(vk.download_image_region(&two, 0, 0, 37, 41, 0, 0).unwrap().iter().all(|&b| b == 0), "format {format} kept its picture");
        }
    }
}
