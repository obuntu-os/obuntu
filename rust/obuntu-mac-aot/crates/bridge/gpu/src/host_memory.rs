//! `newBufferWithBytesNoCopy:`: buffers that are the app's own memory.

use crate::metal::default_metal_device;
use crate::objc_state::metal_store;
use crate::vk_sys::*;
use crate::vulkan::{find_mem_type, VulkanBufferAlloc, VulkanContext};
use obuntu_abi_foundation::support::{keep_block, Held};
use obuntu_abi_objc::runtime::{objc_alloc_init, objc_getClass};
use std::ffi::{c_char, c_void};

/// Every GPU driver here takes whole pages of this size.
pub const PAGE: usize = 4096;
const HOST_ALLOCATION: u32 = 0x80;

#[repr(C)]
struct ImportHostPointer {
    s_type: u32,
    p_next: *const c_void,
    handle_type: u32,
    host: *mut c_void,
}
#[repr(C)]
struct ExternalMemoryBuffer {
    s_type: u32,
    p_next: *const c_void,
    handle_types: u32,
}
#[repr(C)]
pub struct HostPointerProperties {
    s_type: u32,
    p_next: *mut c_void,
    memory_type_bits: u32,
}
pub type HostPointerPropertiesFn = unsafe extern "C" fn(*mut c_void, u32, *const c_void, *mut HostPointerProperties) -> i32;

/// A large buffer's memory, which the GPU has only once it is to use it. A driver takes real memory
/// for all of a buffer at once, and apps make large ones that they may never need: on a Mac, what
/// was not touched costs nothing.
pub struct Later {
    pub at: *mut u8,
    size: usize,
    made: std::sync::OnceLock<Option<VulkanBufferAlloc>>,
}
unsafe impl Send for Later {}
unsafe impl Sync for Later {}
unsafe extern "C" {
    fn mmap(at: *mut c_void, size: usize, rights: i32, flags: i32, fd: i32, from: i64) -> *mut c_void;
    fn munmap(at: *mut c_void, size: usize) -> i32;
}
impl Later {
    /// `None` if the GPU cannot use such memory, or this is too little to be worth it.
    pub fn new(vk: &VulkanContext, size: u64) -> Option<Later> {
        if size <= crate::spares::LARGEST_BUFFER || !vk.takes_host_memory() {
            return None;
        }
        Self::room(size.next_multiple_of(PAGE as u64) as usize)
    }
    fn room(size: usize) -> Option<Later> {
        const READ_WRITE: i32 = 3;
        const PRIVATE_ANONYMOUS: i32 = 0x22;
        // SAFETY: new memory of its own.
        let at = unsafe { mmap(std::ptr::null_mut(), size, READ_WRITE, PRIVATE_ANONYMOUS, -1, 0) };
        (at as isize != -1).then(|| Later { at: at.cast(), size, made: Default::default() })
    }
    /// The GPU's side of it, made when this is first asked for.
    pub fn buffer(&self, vk: &VulkanContext) -> u64 {
        let made = self.made.get_or_init(|| {
            let made = vk.buffer_over(self.at.cast(), self.size as u64);
            made.inspect_err(|e| eprintln!("[obuntu-mac-aot] a buffer of {} MB: {e}", self.size >> 20)).ok()
        });
        made.as_ref().map_or(0, |b| b.buffer)
    }
    pub fn let_go(&mut self, vk: Option<&VulkanContext>) {
        if let (Some(vk), Some(Some(b))) = (vk, self.made.take()) {
            vk.free_buffer(&b);
        }
    }
}
impl Drop for Later {
    fn drop(&mut self) {
        // SAFETY: made above; the GPU has let go of it.
        unsafe { munmap(self.at.cast(), self.size) };
    }
}

/// Memory an app lent to a buffer, given back when the buffer is gone.
pub struct Lent {
    pub at: *mut u8,
    length: usize,
    deallocator: Held,
}
unsafe impl Send for Lent {}
unsafe impl Sync for Lent {}
impl Drop for Lent {
    fn drop(&mut self) {
        let block = self.deallocator.get();
        if !block.is_null() {
            let invoke = unsafe { *(block as *const usize).add(2) };
            obuntu_abi_darwin::guest_call::call_c(invoke, &[block as u64, self.at as u64, self.length as u64]);
        }
    }
}

impl VulkanContext {
    /// Whether the GPU can use ordinary memory; tried once.
    fn takes_host_memory(&self) -> bool {
        *self.host_memory.get_or_init(|| {
            let Some(mut a_bit) = Later::room(16 * PAGE) else { return false };
            let made = self.buffer_over(a_bit.at.cast(), a_bit.size as u64);
            let can = made.is_ok();
            a_bit.made = std::sync::OnceLock::from(made.ok());
            a_bit.let_go(Some(self));
            can
        })
    }
    /// A buffer over `size` bytes at `host`, both whole pages, which stay the app's.
    pub fn buffer_over(&self, host: *mut c_void, size: u64) -> Result<VulkanBufferAlloc, String> {
        let ask = self.host_pointer_properties.ok_or("the GPU driver cannot use an app's memory")?;
        let mut about = HostPointerProperties { s_type: 1_000_178_001, p_next: std::ptr::null_mut(), memory_type_bits: 0 };
        let external = ExternalMemoryBuffer { s_type: 1_000_072_000, p_next: std::ptr::null(), handle_types: HOST_ALLOCATION };
        let info = VkBufferCreateInfo { p_next: &external as *const _ as *const c_void, ..VkBufferCreateInfo::of(size) };
        unsafe {
            let rc = ask(self.device, HOST_ALLOCATION, host, &mut about);
            if rc != 0 {
                return Err(format!("vkGetMemoryHostPointerPropertiesEXT failed: {rc}"));
            }
            let mut buffer = 0u64;
            let rc = (self.fns.create_buffer)(self.device, &info, std::ptr::null(), &mut buffer);
            if rc != 0 {
                return Err(format!("vkCreateBuffer failed: {rc}"));
            }
            let mut reqs: VkMemoryRequirements = std::mem::zeroed();
            (self.fns.get_buffer_mem_reqs)(self.device, buffer, &mut reqs);
            let kind = find_mem_type(&self.mem_props, reqs.memory_type_bits & about.memory_type_bits, VK_MEMORY_HOST_VISIBLE_COHERENT);
            let mut memory = 0u64;
            let bound = match kind {
                Some(kind) if reqs.size <= size => {
                    let import = ImportHostPointer { s_type: 1_000_178_000, p_next: std::ptr::null(), handle_type: HOST_ALLOCATION, host };
                    let ai = VkMemoryAllocateInfo {
                        s_type: VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
                        p_next: &import as *const _ as *const c_void,
                        allocation_size: size,
                        memory_type_index: kind,
                    };
                    match (self.fns.alloc_mem)(self.device, &ai, std::ptr::null(), &mut memory) {
                        0 => (self.fns.bind_buffer_mem)(self.device, buffer, memory, 0),
                        rc => rc,
                    }
                }
                _ => {
                    (self.fns.destroy_buffer)(self.device, buffer, std::ptr::null());
                    return Err("no kind of GPU memory fits the app's".into());
                }
            };
            if bound != 0 {
                (self.fns.destroy_buffer)(self.device, buffer, std::ptr::null());
                if memory != 0 {
                    (self.fns.free_mem)(self.device, memory, std::ptr::null());
                }
                return Err(format!("the app's memory could not be used: {bound}"));
            }
            Ok(VulkanBufferAlloc { buffer, memory, size, mapped: host as *mut u8, lent: true, used: false })
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Rights {
    Write,
    ReadOnly,
    /// Not the same all over, or not there, or a file others see being written to: the kernel has
    /// no GPU hold on to those.
    Other,
}

/// What may be done with memory. A driver takes what the GPU cannot use all the same, and loses
/// the GPU over it later.
fn rights(at: usize, length: usize) -> Rights {
    let maps = std::fs::read_to_string("/proc/self/maps").unwrap_or_default();
    let (mut next, mut found) = (at, None);
    for line in maps.lines() {
        let mut words = line.split_ascii_whitespace();
        let (Some(range), Some(flags)) = (words.next(), words.next()) else { continue };
        let Some((from, to)) = range.split_once('-') else { continue };
        let (Ok(from), Ok(to)) = (usize::from_str_radix(from, 16), usize::from_str_radix(to, 16)) else { continue };
        if from <= next && next < to {
            let name = words.nth(3).unwrap_or("");
            let in_memory = name.is_empty() || ["/memfd:", "/dev/zero", "/dev/shm/", "/SYSV"].iter().any(|m| name.starts_with(m));
            let on_disk = flags.ends_with('s') && !in_memory;
            let here = match flags.get(..2) {
                Some("r-") => Rights::ReadOnly,
                Some("rw") if !on_disk => Rights::Write,
                _ => return Rights::Other,
            };
            if found.is_some_and(|f| f != here) {
                return Rights::Other;
            }
            found = Some(here);
            next = to;
        }
        if next >= at + length {
            return found.unwrap_or(Rights::Other);
        }
    }
    Rights::Other
}

/// `-newBufferWithBytesNoCopy:length:options:deallocator:`. As on a Mac the memory must start on a
/// page; nil when it does not or cannot be used, and then it stays the caller's to free.
pub extern "C-unwind" fn new_buffer_no_copy(_: *mut c_void, _: *const c_char, bytes: usize, length: usize, _options: usize, deallocator: usize) -> *mut c_void {
    let (bytes, deallocator) = (bytes as *mut c_void, deallocator as *mut c_void);
    if bytes.is_null() || length == 0 || !(bytes as usize).is_multiple_of(PAGE) {
        return std::ptr::null_mut();
    }
    let device = default_metal_device();
    let made = match rights(bytes as usize, length) {
        Rights::Write => device.buffer_over(bytes, length),
        // Nobody writes to this memory, so the GPU can read it from a copy just as well. The app
        // is still shown its own.
        Rights::ReadOnly => {
            let mut b = device.new_buffer(length);
            unsafe { std::ptr::copy_nonoverlapping(bytes as *const u8, b.contents(), length) };
            Ok(b)
        }
        Rights::Other => Err("it is not memory a GPU can hold on to".into()),
    };
    let mut buffer = match made {
        Ok(b) => b,
        Err(e) => {
            eprintln!("[obuntu-mac-aot] Metal: no buffer over an app's memory: {e}");
            return std::ptr::null_mut();
        }
    };
    buffer.lent = Some(Lent { at: bytes as *mut u8, length, deallocator: keep_block(deallocator) });
    let obj = objc_alloc_init(objc_getClass(c"ObuntuMTLBuffer".as_ptr()));
    metal_store().lock().unwrap_or_else(|e| e.into_inner()).buffers.insert(obj as usize, buffer);
    obj
}
