//! Vulkan loader for Metal and Core Animation.
//!
//! The device is the strongest GPU the loader exposes: a discrete NVIDIA or AMD
//! adapter outranks an integrated one, matching `obuntu-gpu-run`. Rendering stays
//! off-screen. Queues are used from one mutex; no window and no swapchain.

#![allow(dead_code, non_camel_case_types)]

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

const ST_APP: u32 = 0;
const ST_INST: u32 = 1;
const ST_Q: u32 = 2;
const ST_DEV: u32 = 3;
const ST_SUBMIT: u32 = 4;
const ST_ALLOC: u32 = 5;
const ST_FENCE: u32 = 8;
const ST_BUF: u32 = 12;
const ST_IMG: u32 = 14;
const ST_SHADER: u32 = 16;
const ST_STAGE: u32 = 18;
const ST_COMPUTE: u32 = 29;
const ST_LAYOUT: u32 = 30;
const ST_SET_LAYOUT: u32 = 32;
const ST_POOL: u32 = 33;
const ST_SET_ALLOC: u32 = 34;
const ST_WRITE: u32 = 35;
const ST_CMD_POOL: u32 = 39;
const ST_CMD_ALLOC: u32 = 40;
const ST_CMD_BEGIN: u32 = 42;
const ST_BUF_BARRIER: u32 = 44;
const ST_IMG_BARRIER: u32 = 45;

const Q_GRAPHICS: u32 = 1;
const Q_COMPUTE: u32 = 2;
const MEM_DEVICE: u32 = 1;
const MEM_VISIBLE: u32 = 2;
const MEM_COHERENT: u32 = 4;
const BUF_TRANSFER_SRC: u32 = 1;
const BUF_TRANSFER_DST: u32 = 2;
const BUF_STORAGE: u32 = 0x20;
const IMG_TRANSFER_SRC: u32 = 1;
const IMG_TRANSFER_DST: u32 = 2;
const IMG_STORAGE: u32 = 8;
const IMG_COLOR: u32 = 0x10;
const STAGE_TOP: u32 = 1;
const STAGE_COMPUTE: u32 = 0x800;
const STAGE_TRANSFER: u32 = 0x1000;
const STAGE_HOST: u32 = 0x4000;
const STAGE_ALL: u32 = 0x10000;
const ACCESS_SHADER_READ: u32 = 0x20;
const ACCESS_SHADER_WRITE: u32 = 0x40;
const ACCESS_TRANSFER_READ: u32 = 0x800;
const ACCESS_TRANSFER_WRITE: u32 = 0x1000;
const ACCESS_HOST_READ: u32 = 0x2000;
const ACCESS_HOST_WRITE: u32 = 0x4000;
const LAYOUT_UNDEFINED: u32 = 0;
const LAYOUT_GENERAL: u32 = 1;
const LAYOUT_TRANSFER_DST: u32 = 7;
const WHOLE: u64 = u64::MAX;
const Q_IGNORED: u32 = u32::MAX;
const DESC_STORAGE: u32 = 7;
const BIND_COMPUTE: u32 = 1;
const SHADER_COMPUTE: u32 = 0x20;

type Pfn = *const u8;

pub struct GpuInfo {
    pub name: String,
    pub vendor_id: u32,
    pub device_id: u32,
    pub discrete: bool,
    pub api: u32,
}

struct Fns {
    destroy_instance: unsafe extern "C" fn(u64, *const u8),
    enum_phys: unsafe extern "C" fn(u64, *mut u32, *mut u64) -> i32,
    props: unsafe extern "C" fn(u64, *mut u8),
    qprops: unsafe extern "C" fn(u64, *mut u32, *mut u8),
    memprops: unsafe extern "C" fn(u64, *mut u8),
    create_dev: unsafe extern "C" fn(u64, *const u8, *const u8, *mut u64) -> i32,
    get_queue: unsafe extern "C" fn(u64, u32, u32, *mut u64),
    create_buf: unsafe extern "C" fn(u64, *const u8, *const u8, *mut u64) -> i32,
    buf_req: unsafe extern "C" fn(u64, u64, *mut u8),
    alloc: unsafe extern "C" fn(u64, *const u8, *const u8, *mut u64) -> i32,
    bind_buf: unsafe extern "C" fn(u64, u64, u64, u64) -> i32,
    map: unsafe extern "C" fn(u64, u64, u64, u64, u32, *mut *mut u8) -> i32,
    unmap: unsafe extern "C" fn(u64, u64),
    free_mem: unsafe extern "C" fn(u64, u64, *const u8),
    destroy_buf: unsafe extern "C" fn(u64, u64, *const u8),
    create_img: unsafe extern "C" fn(u64, *const u8, *const u8, *mut u64) -> i32,
    img_req: unsafe extern "C" fn(u64, u64, *mut u8),
    bind_img: unsafe extern "C" fn(u64, u64, u64, u64) -> i32,
    destroy_img: unsafe extern "C" fn(u64, u64, *const u8),
    shader: unsafe extern "C" fn(u64, *const u8, *const u8, *mut u64) -> i32,
    destroy_shader: unsafe extern "C" fn(u64, u64, *const u8),
    set_layout: unsafe extern "C" fn(u64, *const u8, *const u8, *mut u64) -> i32,
    pipe_layout: unsafe extern "C" fn(u64, *const u8, *const u8, *mut u64) -> i32,
    compute_pipe: unsafe extern "C" fn(u64, u64, u32, *const u8, *const u8, *mut u64) -> i32,
    desc_pool: unsafe extern "C" fn(u64, *const u8, *const u8, *mut u64) -> i32,
    alloc_sets: unsafe extern "C" fn(u64, *const u8, *mut u64) -> i32,
    update_sets: unsafe extern "C" fn(u64, u32, *const u8, u32, *const u8),
    reset_pool: unsafe extern "C" fn(u64, u64, u32) -> i32,
    cmd_pool: unsafe extern "C" fn(u64, *const u8, *const u8, *mut u64) -> i32,
    alloc_cmd: unsafe extern "C" fn(u64, *const u8, *mut u64) -> i32,
    begin_cmd: unsafe extern "C" fn(u64, *const u8) -> i32,
    end_cmd: unsafe extern "C" fn(u64) -> i32,
    reset_cpool: unsafe extern "C" fn(u64, u64, u32) -> i32,
    bind_pipe: unsafe extern "C" fn(u64, u32, u64),
    bind_sets: unsafe extern "C" fn(u64, u32, u64, u32, u32, *const u64, u32, *const u32),
    push: unsafe extern "C" fn(u64, u64, u32, u32, u32, *const u8),
    dispatch: unsafe extern "C" fn(u64, u32, u32, u32),
    barrier: unsafe extern "C" fn(u64, u32, u32, u32, u32, *const u8, u32, *const u8, u32, *const u8),
    copy_buf: unsafe extern "C" fn(u64, u64, u64, u32, *const u8),
    copy_buf_img: unsafe extern "C" fn(u64, u64, u64, u32, u32, *const u8),
    fence: unsafe extern "C" fn(u64, *const u8, *const u8, *mut u64) -> i32,
    submit: unsafe extern "C" fn(u64, u32, *const u8, u64) -> i32,
    wait: unsafe extern "C" fn(u64, u32, *const u64, u8, u64) -> i32,
    idle: unsafe extern "C" fn(u64) -> i32,
    destroy_fence: unsafe extern "C" fn(u64, u64, *const u8),
}

struct Pipe {
    shader: u64,
    layout: u64,
    set_layout: u64,
    pipeline: u64,
    push_size: u32,
    bindings: u32,
}

pub struct Gpu {
    pub info: GpuInfo,
    dev: u64,
    queue: u64,
    qfam: u32,
    fns: Fns,
    pool: u64,
    cmd_pool: u64,
    desc_pool: u64,
    mem_flags: Vec<u32>,
    lock: Mutex<()>,
    pipes: Mutex<HashMap<u64, Pipe>>,
    sets_used: Mutex<u32>,
    pub instance: u64,
    pub phys: u64,
    pub caps: Caps,
    dfns: Mutex<HashMap<&'static str, usize>>,
}

pub struct Buf {
    pub buffer: u64,
    pub memory: u64,
    pub ptr: *mut u8,
    pub size: usize,
    gpu: &'static Gpu,
}
unsafe impl Send for Buf {}
unsafe impl Sync for Buf {}

impl Drop for Buf {
    fn drop(&mut self) {
        unsafe {
            if !self.ptr.is_null() {
                (self.gpu.fns.unmap)(self.gpu.dev, self.memory);
            }
            (self.gpu.fns.destroy_buf)(self.gpu.dev, self.buffer, std::ptr::null());
            (self.gpu.fns.free_mem)(self.gpu.dev, self.memory, std::ptr::null());
        }
    }
}

pub struct Image {
    pub image: u64,
    pub memory: u64,
    pub width: u32,
    pub height: u32,
    gpu: &'static Gpu,
}

impl Drop for Image {
    fn drop(&mut self) {
        unsafe {
            (self.gpu.fns.destroy_img)(self.gpu.dev, self.image, std::ptr::null());
            (self.gpu.fns.free_mem)(self.gpu.dev, self.memory, std::ptr::null());
        }
    }
}

static GPU: OnceLock<Option<Gpu>> = OnceLock::new();

pub fn gpu() -> Option<&'static Gpu> {
    GPU.get_or_init(init).as_ref()
}

pub fn info() -> Option<&'static GpuInfo> {
    gpu().map(|g| &g.info)
}

fn init() -> Option<Gpu> {
    try_init().map_err(|e| eprintln!("obuntu-mac vulkan: {e}")).ok()
}

fn try_init() -> Result<Gpu, String> {
    #[link(name = "vulkan")]
    extern "C" {
        fn vkGetInstanceProcAddr(instance: u64, name: *const i8) -> Pfn;
    }
    unsafe fn proc<T>(inst: u64, name: &str) -> Result<T, String> {
        let mut c = name.as_bytes().to_vec();
        c.push(0);
        let p = vkGetInstanceProcAddr(inst, c.as_ptr() as *const i8);
        if p.is_null() {
            return Err(format!("missing {name}"));
        }
        Ok(std::mem::transmute_copy(&p))
    }
    let create_inst: unsafe extern "C" fn(*const u8, *const u8, *mut u64) -> i32 = unsafe { proc(0, "vkCreateInstance")? };
    let enum_ver: Option<unsafe extern "C" fn(*mut u32) -> i32> = unsafe { proc(0, "vkEnumerateInstanceVersion").ok() };
    let mut api = 0x00400000u32;
    if let Some(f) = enum_ver {
        let mut v = 0u32;
        if unsafe { f(&mut v) } == 0 && v > api {
            api = v;
        }
    }
    // Ask for 1.2 when the loader has it so SPIR-V 1.5 is legal; 1.0 still works.
    let request = if api >= 0x0040_3000 { 0x0040_3000 } else if api >= 0x0040_2000 { 0x0040_2000 } else if api >= 0x0040_1000 { 0x0040_1000 } else { 0x0040_0000 };
    let app_name = b"obuntu-mac\0";
    #[repr(C)]
    struct App {
        st: u32, pad: u32, next: u64, name: u64, ver: u32, pad2: u32, eng: u64, ever: u32, api: u32,
    }
    let app = App { st: ST_APP, pad: 0, next: 0, name: app_name.as_ptr() as u64, ver: 1, pad2: 0, eng: app_name.as_ptr() as u64, ever: 1, api: request };
    #[repr(C)]
    struct Inst {
        st: u32, pad: u32, next: u64, flags: u32, pad2: u32, app: u64, lc: u32, pad3: u32, layers: u64, ec: u32, pad4: u32, exts: u64,
    }
    let inst_exts = instance_extensions();
    let inst_ptrs: Vec<u64> = inst_exts.iter().map(|e| e.as_ptr() as u64).collect();
    let info = Inst { st: ST_INST, pad: 0, next: 0, flags: 0, pad2: 0, app: &app as *const App as u64, lc: 0, pad3: 0, layers: 0, ec: inst_ptrs.len() as u32, pad4: 0, exts: inst_ptrs.as_ptr() as u64 };
    let mut instance = 0u64;
    let rc = unsafe { create_inst(&info as *const Inst as *const u8, std::ptr::null(), &mut instance) };
    if rc != 0 || instance == 0 {
        return Err(format!("vkCreateInstance {rc}"));
    }
    let enum_phys: unsafe extern "C" fn(u64, *mut u32, *mut u64) -> i32 = unsafe { proc(instance, "vkEnumeratePhysicalDevices")? };
    let mut n = 0u32;
    let rc = unsafe { enum_phys(instance, &mut n, std::ptr::null_mut()) };
    if rc != 0 || n == 0 {
        return Err(format!("no physical device ({rc}, {n})"));
    }
    let mut phys = vec![0u64; n as usize];
    let rc = unsafe { enum_phys(instance, &mut n, phys.as_mut_ptr()) };
    if rc != 0 {
        return Err(format!("enumerate devices {rc}"));
    }
    let get_props: unsafe extern "C" fn(u64, *mut u8) = unsafe { proc(instance, "vkGetPhysicalDeviceProperties")? };
    let get_mem2: Option<unsafe extern "C" fn(u64, *mut u8)> = unsafe {
        proc(instance, "vkGetPhysicalDeviceMemoryProperties2")
            .or_else(|_| proc(instance, "vkGetPhysicalDeviceMemoryProperties2KHR"))
            .ok()
    };
    let mut ranked: Vec<(i32, usize, GpuInfo)> = Vec::new();
    for (i, p) in phys.iter().copied().enumerate() {
        let mut buf = vec![0u8; 2048];
        unsafe { get_props(p, buf.as_mut_ptr()) };
        let vendor = u32::from_le_bytes(buf[8..12].try_into().unwrap());
        let device = u32::from_le_bytes(buf[12..16].try_into().unwrap());
        let ty = u32::from_le_bytes(buf[16..20].try_into().unwrap());
        let api_dev = u32::from_le_bytes(buf[0..4].try_into().unwrap());
        let name_bytes = &buf[20..276];
        let end = name_bytes.iter().position(|b| *b == 0).unwrap_or(name_bytes.len());
        let name = String::from_utf8_lossy(&name_bytes[..end]).into_owned();
        let discrete = ty == 2;
        let mut score = match ty {
            2 => 1000,
            1 => 200,
            3 => 20,
            4 => 1,
            _ => 0,
        };
        if vendor == 0x10de {
            score += 80;
        } else if vendor == 0x1002 {
            score += 60;
        }
        if name.to_ascii_lowercase().contains("nvidia") || name.contains("RTX") || name.contains("Ada") {
            score += 25;
        }
        // Check available device-local VRAM via VK_EXT_memory_budget so a discrete GPU
        // exhausted by a background workload falls back cleanly to an integrated GPU
        // instead of failing with VK_ERROR_OUT_OF_DEVICE_MEMORY.
        if discrete && api_dev >= 0x0040_1000 {
            if let Some(mem2) = get_mem2 {
                #[repr(C)]
                struct MemBudget {
                    st: u32,
                    pad: u32,
                    next: u64,
                    budget: [u64; 16],
                    usage: [u64; 16],
                }
                #[repr(C)]
                struct MemProps2 {
                    st: u32,
                    pad: u32,
                    next: u64,
                    type_count: u32,
                    types: [[u32; 2]; 32],
                    heap_count: u32,
                    pad2: u32,
                    heaps: [[u64; 2]; 16],
                }
                let mut budget = MemBudget { st: 1000237000, pad: 0, next: 0, budget: [0; 16], usage: [0; 16] };
                let mut mp2 = MemProps2 {
                    st: 1000059006,
                    pad: 0,
                    next: &mut budget as *mut MemBudget as u64,
                    type_count: 0,
                    types: [[0; 2]; 32],
                    heap_count: 0,
                    pad2: 0,
                    heaps: [[0; 2]; 16],
                };
                unsafe { mem2(p, &mut mp2 as *mut MemProps2 as *mut u8) };
                let mut avail: u64 = 0;
                let mut saw_budget = false;
                let hc = (mp2.heap_count as usize).min(16);
                for h in 0..hc {
                    let hflags = mp2.heaps[h][1] as u32;
                    if hflags & 1 != 0 && budget.budget[h] > 0 {
                        saw_budget = true;
                        avail = avail.saturating_add(budget.budget[h].saturating_sub(budget.usage[h]));
                    }
                }
                if saw_budget && avail < 512 * 1024 * 1024 {
                    eprintln!("obuntu-mac gpu: {} low free VRAM ({} MiB), preferring fallback", name, avail / (1024 * 1024));
                    score -= 950;
                }
            }
        }
        ranked.push((score, i, GpuInfo { name, vendor_id: vendor, device_id: device, discrete, api: api_dev }));
    }
    ranked.sort_by(|a, b| b.0.cmp(&a.0));
    let qprops: unsafe extern "C" fn(u64, *mut u32, *mut u8) = unsafe { proc(instance, "vkGetPhysicalDeviceQueueFamilyProperties")? };
    let memprops: unsafe extern "C" fn(u64, *mut u8) = unsafe { proc(instance, "vkGetPhysicalDeviceMemoryProperties")? };
    let create_dev: unsafe extern "C" fn(u64, *const u8, *const u8, *mut u64) -> i32 = unsafe { proc(instance, "vkCreateDevice")? };
    let mut last = String::from("no queue");
    for (_, idx, info) in &ranked {
        let p = phys[*idx];
        let mut nq = 0u32;
        unsafe { qprops(p, &mut nq, std::ptr::null_mut()) };
        if nq == 0 {
            continue;
        }
        let mut raw = vec![0u8; nq as usize * 24];
        unsafe { qprops(p, &mut nq, raw.as_mut_ptr()) };
        let mut qfam = None;
        for i in 0..nq as usize {
            let flags = u32::from_le_bytes(raw[i * 24..i * 24 + 4].try_into().unwrap());
            if flags & Q_COMPUTE != 0 {
                qfam = Some(i as u32);
                if flags & Q_GRAPHICS != 0 {
                    break;
                }
            }
        }
        let Some(qfam) = qfam else { continue };
        let prio = 1.0f32;
        #[repr(C)]
        struct QInfo {
            st: u32, pad: u32, next: u64, flags: u32, fam: u32, count: u32, pad2: u32, prios: u64,
        }
        let qinfo = QInfo { st: ST_Q, pad: 0, next: 0, flags: 0, fam: qfam, count: 1, pad2: 0, prios: &prio as *const f32 as u64 };
        let api_dev = info.api;
        let (exts, feats) = device_setup(instance, p, api_dev);
        let ext_ptrs: Vec<u64> = exts.iter().map(|e| e.as_ptr() as u64).collect();
        #[repr(C)]
        struct DInfo {
            st: u32, pad: u32, next: u64, flags: u32, qc: u32, qs: u64, lc: u32, pad2: u32, layers: u64, ec: u32, pad3: u32, exts: u64, feats: u64,
        }
        let dinfo = DInfo {
            st: ST_DEV, pad: 0, next: feats.head(), flags: 0, qc: 1, qs: &qinfo as *const QInfo as u64, lc: 0, pad2: 0, layers: 0, ec: ext_ptrs.len() as u32, pad3: 0, exts: ext_ptrs.as_ptr() as u64, feats: 0,
        };
        let mut dev = 0u64;
        let rc = unsafe { create_dev(p, &dinfo as *const DInfo as *const u8, std::ptr::null(), &mut dev) };
        if rc != 0 || dev == 0 {
            last = format!("vkCreateDevice {} -> {rc}", info.name);
            continue;
        }
        let enabled_exts: Vec<String> = exts.iter().map(|e| String::from_utf8_lossy(&e[..e.len() - 1]).into_owned()).collect();
        let caps = Caps::query(instance, p, api_dev, enabled_exts, &feats);
        let get_queue: unsafe extern "C" fn(u64, u32, u32, *mut u64) = unsafe { proc(instance, "vkGetDeviceQueue")? };
        let mut queue = 0u64;
        unsafe { get_queue(dev, qfam, 0, &mut queue) };
        let mut mem = vec![0u8; 1024];
        unsafe { memprops(p, mem.as_mut_ptr()) };
        let nt = u32::from_le_bytes(mem[0..4].try_into().unwrap()) as usize;
        let mut flags = Vec::new();
        for i in 0..nt.min(32) {
            let off = 4 + i * 8;
            flags.push(u32::from_le_bytes(mem[off..off + 4].try_into().unwrap()));
        }
        let fns = load_fns(instance)?;
        #[repr(C)]
        struct PoolInfo {
            st: u32, pad: u32, next: u64, flags: u32, fam: u32,
        }
        let pi = PoolInfo { st: ST_CMD_POOL, pad: 0, next: 0, flags: 0x2, fam: qfam };
        let mut cmd_pool = 0u64;
        let rc = unsafe { (fns.cmd_pool)(dev, &pi as *const PoolInfo as *const u8, std::ptr::null(), &mut cmd_pool) };
        if rc != 0 {
            return Err(format!("command pool {rc}"));
        }
        #[repr(C)]
        struct PoolSize { ty: u32, n: u32 }
        #[repr(C)]
        struct DPool { st: u32, pad: u32, next: u64, flags: u32, max: u32, sc: u32, pad2: u32, sizes: u64 }
        let ps = PoolSize { ty: DESC_STORAGE, n: 256 };
        let dp = DPool { st: ST_POOL, pad: 0, next: 0, flags: 0, max: 64, sc: 1, pad2: 0, sizes: &ps as *const PoolSize as u64 };
        let mut desc_pool = 0u64;
        let rc = unsafe { (fns.desc_pool)(dev, &dp as *const DPool as *const u8, std::ptr::null(), &mut desc_pool) };
        if rc != 0 {
            return Err(format!("descriptor pool {rc}"));
        }
        if std::env::var_os("OBUNTU_MAC_MTL").is_some() {
            eprintln!("obuntu-mac gpu: {} vendor {:#x} discrete {}", info.name, info.vendor_id, info.discrete);
        }
        return Ok(Gpu {
            info: info.clone(),
            dev,
            queue,
            qfam,
            fns,
            pool: cmd_pool,
            cmd_pool,
            desc_pool,
            mem_flags: flags,
            lock: Mutex::new(()),
            pipes: Mutex::new(HashMap::new()),
            sets_used: Mutex::new(0),
            instance,
            phys: p,
            caps,
            dfns: Mutex::new(HashMap::new()),
        });
    }
    Err(last)
}

fn load_fns(instance: u64) -> Result<Fns, String> {
    #[link(name = "vulkan")]
    extern "C" {
        fn vkGetInstanceProcAddr(instance: u64, name: *const i8) -> Pfn;
    }
    unsafe fn one<T>(inst: u64, name: &str) -> Result<T, String> {
        let mut c = name.as_bytes().to_vec();
        c.push(0);
        let p = vkGetInstanceProcAddr(inst, c.as_ptr() as *const i8);
        if p.is_null() {
            return Err(format!("missing {name}"));
        }
        Ok(std::mem::transmute_copy(&p))
    }
    unsafe {
        Ok(Fns {
            destroy_instance: one(instance, "vkDestroyInstance")?,
            enum_phys: one(instance, "vkEnumeratePhysicalDevices")?,
            props: one(instance, "vkGetPhysicalDeviceProperties")?,
            qprops: one(instance, "vkGetPhysicalDeviceQueueFamilyProperties")?,
            memprops: one(instance, "vkGetPhysicalDeviceMemoryProperties")?,
            create_dev: one(instance, "vkCreateDevice")?,
            get_queue: one(instance, "vkGetDeviceQueue")?,
            create_buf: one(instance, "vkCreateBuffer")?,
            buf_req: one(instance, "vkGetBufferMemoryRequirements")?,
            alloc: one(instance, "vkAllocateMemory")?,
            bind_buf: one(instance, "vkBindBufferMemory")?,
            map: one(instance, "vkMapMemory")?,
            unmap: one(instance, "vkUnmapMemory")?,
            free_mem: one(instance, "vkFreeMemory")?,
            destroy_buf: one(instance, "vkDestroyBuffer")?,
            create_img: one(instance, "vkCreateImage")?,
            img_req: one(instance, "vkGetImageMemoryRequirements")?,
            bind_img: one(instance, "vkBindImageMemory")?,
            destroy_img: one(instance, "vkDestroyImage")?,
            shader: one(instance, "vkCreateShaderModule")?,
            destroy_shader: one(instance, "vkDestroyShaderModule")?,
            set_layout: one(instance, "vkCreateDescriptorSetLayout")?,
            pipe_layout: one(instance, "vkCreatePipelineLayout")?,
            compute_pipe: one(instance, "vkCreateComputePipelines")?,
            desc_pool: one(instance, "vkCreateDescriptorPool")?,
            alloc_sets: one(instance, "vkAllocateDescriptorSets")?,
            update_sets: one(instance, "vkUpdateDescriptorSets")?,
            reset_pool: one(instance, "vkResetDescriptorPool")?,
            cmd_pool: one(instance, "vkCreateCommandPool")?,
            alloc_cmd: one(instance, "vkAllocateCommandBuffers")?,
            begin_cmd: one(instance, "vkBeginCommandBuffer")?,
            end_cmd: one(instance, "vkEndCommandBuffer")?,
            reset_cpool: one(instance, "vkResetCommandPool")?,
            bind_pipe: one(instance, "vkCmdBindPipeline")?,
            bind_sets: one(instance, "vkCmdBindDescriptorSets")?,
            push: one(instance, "vkCmdPushConstants")?,
            dispatch: one(instance, "vkCmdDispatch")?,
            barrier: one(instance, "vkCmdPipelineBarrier")?,
            copy_buf: one(instance, "vkCmdCopyBuffer")?,
            copy_buf_img: one(instance, "vkCmdCopyBufferToImage")?,
            fence: one(instance, "vkCreateFence")?,
            submit: one(instance, "vkQueueSubmit")?,
            wait: one(instance, "vkWaitForFences")?,
            idle: one(instance, "vkQueueWaitIdle")?,
            destroy_fence: one(instance, "vkDestroyFence")?,
        })
    }
}

impl GpuInfo {
    fn clone(&self) -> Self {
        Self { name: self.name.clone(), vendor_id: self.vendor_id, device_id: self.device_id, discrete: self.discrete, api: self.api }
    }
}

impl Gpu {
    fn mem_index(&self, bits: u32, want_visible: bool) -> Result<u32, String> {
        let mut fallback = None;
        for (i, flags) in self.mem_flags.iter().copied().enumerate() {
            if bits & (1 << i) == 0 {
                continue;
            }
            if want_visible {
                if flags & MEM_VISIBLE != 0 && flags & MEM_COHERENT != 0 {
                    if flags & MEM_DEVICE != 0 {
                        return Ok(i as u32);
                    }
                    fallback = Some(i as u32);
                }
            } else if flags & MEM_DEVICE != 0 {
                return Ok(i as u32);
            }
        }
        fallback.or_else(|| {
            self.mem_flags.iter().enumerate().find(|(i, _)| bits & (1 << i) != 0).map(|(i, _)| i as u32)
        }).ok_or_else(|| "no memory type".into())
    }

    pub fn buffer(&self, size: usize, usage: u32) -> Result<Buf, String> {
        let size = size.max(4);
        #[repr(C)]
        struct B {
            st: u32, pad: u32, next: u64, flags: u32, pad2: u32, size: u64, usage: u32, share: u32, qc: u32, pad3: u32, q: u64,
        }
        let b = B { st: ST_BUF, pad: 0, next: 0, flags: 0, pad2: 0, size: size as u64, usage: usage | BUF_STORAGE | BUF_TRANSFER_SRC | BUF_TRANSFER_DST, share: 0, qc: 0, pad3: 0, q: 0 };
        let mut buffer = 0u64;
        let rc = unsafe { (self.fns.create_buf)(self.dev, &b as *const B as *const u8, std::ptr::null(), &mut buffer) };
        if rc != 0 {
            return Err(format!("buffer {rc}"));
        }
        let mut req = [0u8; 24];
        unsafe { (self.fns.buf_req)(self.dev, buffer, req.as_mut_ptr()) };
        let req_size = u64::from_le_bytes(req[0..8].try_into().unwrap());
        let bits = u32::from_le_bytes(req[16..20].try_into().unwrap());
        let idx = self.mem_index(bits, true)?;
        #[repr(C)]
        struct A { st: u32, pad: u32, next: u64, size: u64, idx: u32, pad2: u32 }
        let a = A { st: ST_ALLOC, pad: 0, next: 0, size: req_size, idx, pad2: 0 };
        let mut memory = 0u64;
        let rc = unsafe { (self.fns.alloc)(self.dev, &a as *const A as *const u8, std::ptr::null(), &mut memory) };
        if rc != 0 {
            unsafe { (self.fns.destroy_buf)(self.dev, buffer, std::ptr::null()) };
            return Err(format!("alloc {rc}"));
        }
        let rc = unsafe { (self.fns.bind_buf)(self.dev, buffer, memory, 0) };
        if rc != 0 {
            return Err(format!("bind {rc}"));
        }
        let mut ptr = std::ptr::null_mut();
        let rc = unsafe { (self.fns.map)(self.dev, memory, 0, WHOLE, 0, &mut ptr) };
        if rc != 0 || ptr.is_null() {
            return Err(format!("map {rc}"));
        }
        unsafe { std::ptr::write_bytes(ptr, 0, size) };
        Ok(Buf { buffer, memory, ptr, size, gpu: unsafe { &*(self as *const Gpu) } })
    }

    pub fn image(&self, width: u32, height: u32) -> Result<Image, String> {
        #[repr(C)]
        struct Img {
            st: u32, pad: u32, next: u64, flags: u32, ty: u32, fmt: u32, w: u32, h: u32, d: u32, mips: u32, layers: u32, samples: u32, tiling: u32, usage: u32, share: u32, qc: u32, pad2: u32, q: u64, initial: u32, pad3: u32,
        }
        let img = Img {
            st: ST_IMG, pad: 0, next: 0, flags: 0, ty: 1, fmt: 37, w: width.max(1), h: height.max(1), d: 1, mips: 1, layers: 1, samples: 1, tiling: 0, usage: IMG_TRANSFER_SRC | IMG_TRANSFER_DST | IMG_STORAGE | IMG_COLOR, share: 0, qc: 0, pad2: 0, q: 0, initial: 0, pad3: 0,
        };
        let mut image = 0u64;
        let rc = unsafe { (self.fns.create_img)(self.dev, &img as *const Img as *const u8, std::ptr::null(), &mut image) };
        if rc != 0 {
            return Err(format!("image {rc}"));
        }
        let mut req = [0u8; 24];
        unsafe { (self.fns.img_req)(self.dev, image, req.as_mut_ptr()) };
        let req_size = u64::from_le_bytes(req[0..8].try_into().unwrap());
        let bits = u32::from_le_bytes(req[16..20].try_into().unwrap());
        let idx = self.mem_index(bits, false).or_else(|_| self.mem_index(bits, true))?;
        #[repr(C)]
        struct A { st: u32, pad: u32, next: u64, size: u64, idx: u32, pad2: u32 }
        let a = A { st: ST_ALLOC, pad: 0, next: 0, size: req_size, idx, pad2: 0 };
        let mut memory = 0u64;
        let rc = unsafe { (self.fns.alloc)(self.dev, &a as *const A as *const u8, std::ptr::null(), &mut memory) };
        if rc != 0 {
            return Err(format!("image alloc {rc}"));
        }
        let rc = unsafe { (self.fns.bind_img)(self.dev, image, memory, 0) };
        if rc != 0 {
            return Err(format!("image bind {rc}"));
        }
        Ok(Image { image, memory, width, height, gpu: unsafe { &*(self as *const Gpu) } })
    }

    fn pipe(&self, spirv: &[u32], bindings: u32, push_size: u32) -> Result<Pipe, String> {
        let key = hash_words(spirv) ^ ((bindings as u64) << 8) ^ (push_size as u64);
        if let Some(p) = self.pipes.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
            return Ok(Pipe { shader: p.shader, layout: p.layout, set_layout: p.set_layout, pipeline: p.pipeline, push_size: p.push_size, bindings: p.bindings });
        }
        #[repr(C)]
        struct Sh { st: u32, pad: u32, next: u64, flags: u32, pad2: u32, size: u64, code: u64 }
        let sh = Sh { st: ST_SHADER, pad: 0, next: 0, flags: 0, pad2: 0, size: (spirv.len() * 4) as u64, code: spirv.as_ptr() as u64 };
        let mut shader = 0u64;
        let rc = unsafe { (self.fns.shader)(self.dev, &sh as *const Sh as *const u8, std::ptr::null(), &mut shader) };
        if rc != 0 {
            return Err(format!("shader module {rc}"));
        }
        #[repr(C)]
        struct Bind { binding: u32, ty: u32, count: u32, stages: u32, samplers: u64 }
        let binds: Vec<Bind> = (0..bindings).map(|i| Bind { binding: i, ty: DESC_STORAGE, count: 1, stages: SHADER_COMPUTE, samplers: 0 }).collect();
        #[repr(C)]
        struct SL { st: u32, pad: u32, next: u64, flags: u32, n: u32, binds: u64 }
        let sl = SL { st: ST_SET_LAYOUT, pad: 0, next: 0, flags: 0, n: bindings, binds: binds.as_ptr() as u64 };
        let mut set_layout = 0u64;
        let rc = unsafe { (self.fns.set_layout)(self.dev, &sl as *const SL as *const u8, std::ptr::null(), &mut set_layout) };
        if rc != 0 {
            return Err(format!("set layout {rc}"));
        }
        #[repr(C)]
        struct Range { stages: u32, off: u32, size: u32 }
        let range = Range { stages: SHADER_COMPUTE, off: 0, size: push_size.max(4) };
        #[repr(C)]
        struct PL { st: u32, pad: u32, next: u64, flags: u32, nset: u32, sets: u64, np: u32, pad2: u32, ranges: u64 }
        let np = u32::from(push_size > 0);
        let pl = PL { st: ST_LAYOUT, pad: 0, next: 0, flags: 0, nset: 1, sets: &set_layout as *const u64 as u64, np, pad2: 0, ranges: if np == 1 { &range as *const Range as u64 } else { 0 } };
        let mut layout = 0u64;
        let rc = unsafe { (self.fns.pipe_layout)(self.dev, &pl as *const PL as *const u8, std::ptr::null(), &mut layout) };
        if rc != 0 {
            return Err(format!("pipeline layout {rc}"));
        }
        let name = b"main\0";
        #[repr(C)]
        struct Stage { st: u32, pad: u32, next: u64, flags: u32, stage: u32, module: u64, name: u64, spec: u64 }
        let stage = Stage { st: ST_STAGE, pad: 0, next: 0, flags: 0, stage: SHADER_COMPUTE, module: shader, name: name.as_ptr() as u64, spec: 0 };
        #[repr(C)]
        struct CP { st: u32, pad: u32, next: u64, flags: u32, pad2: u32, stage: Stage, layout: u64, base: u64, index: i32, pad3: u32 }
        let cp = CP { st: ST_COMPUTE, pad: 0, next: 0, flags: 0, pad2: 0, stage, layout, base: 0, index: -1, pad3: 0 };
        let mut pipeline = 0u64;
        let rc = unsafe { (self.fns.compute_pipe)(self.dev, 0, 1, &cp as *const CP as *const u8, std::ptr::null(), &mut pipeline) };
        if rc != 0 {
            return Err(format!("compute pipeline {rc}"));
        }
        let pipe = Pipe { shader, layout, set_layout, pipeline, push_size, bindings };
        self.pipes.lock().unwrap_or_else(|e| e.into_inner()).insert(key, Pipe { shader, layout, set_layout, pipeline, push_size, bindings });
        Ok(pipe)
    }

    /// Run one compute dispatch. `bufs` are VkBuffer handles, binding order.
    pub fn dispatch(&self, spirv: &[u32], bufs: &[u64], push: &[u8], groups: [u32; 3]) -> Result<(), String> {
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let bindings = bufs.len() as u32;
        let push_size = (push.len() as u32 + 3) & !3;
        let pipe = self.pipe(spirv, bindings, push_size)?;
        self.with_set(pipe.set_layout, bufs, |set, cmd| {
            unsafe {
                (self.fns.bind_pipe)(cmd, BIND_COMPUTE, pipe.pipeline);
                (self.fns.bind_sets)(cmd, BIND_COMPUTE, pipe.layout, 0, 1, &set, 0, std::ptr::null());
                if !push.is_empty() {
                    (self.fns.push)(cmd, pipe.layout, SHADER_COMPUTE, 0, push_size, push.as_ptr());
                }
                (self.fns.dispatch)(cmd, groups[0].max(1), groups[1].max(1), groups[2].max(1));
            }
            Ok(())
        })
    }

    pub fn copy_buffers(&self, src: u64, dst: u64, size: u64) -> Result<(), String> {
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        self.record(|cmd| {
            #[repr(C)]
            struct Cpy { src: u64, dst: u64, size: u64 }
            let c = Cpy { src: 0, dst: 0, size };
            unsafe { (self.fns.copy_buf)(cmd, src, dst, 1, &c as *const Cpy as *const u8) };
            #[repr(C)]
            struct M { st: u32, pad: u32, next: u64, src: u32, dst: u32 }
            let mem = M { st: 46, pad: 0, next: 0, src: ACCESS_TRANSFER_WRITE, dst: ACCESS_HOST_READ };
            unsafe { (self.fns.barrier)(cmd, STAGE_TRANSFER, STAGE_HOST, 0, 1, &mem as *const M as *const u8, 0, std::ptr::null(), 0, std::ptr::null()) };
            Ok(())
        })
    }

    /// Copy a tightly packed RGBA8 buffer into an image left in TRANSFER_DST layout.
    /// `old` is the image's current layout (`0` means undefined).
    pub fn copy_buffer_to_image(&self, src: u64, image: u64, width: u32, height: u32, old: u32) -> Result<(), String> {
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        self.record(|cmd| {
            self.image_barrier(cmd, image, old, LAYOUT_TRANSFER_DST, 0, ACCESS_TRANSFER_WRITE);
            #[repr(C)]
            struct Region { off: u64, row: u32, h: u32, aspect: u32, mip: u32, base: u32, layers: u32, x: i32, y: i32, z: i32, w: u32, ht: u32, d: u32 }
            let r = Region { off: 0, row: 0, h: 0, aspect: 1, mip: 0, base: 0, layers: 1, x: 0, y: 0, z: 0, w: width, ht: height, d: 1 };
            unsafe { (self.fns.copy_buf_img)(cmd, src, image, LAYOUT_TRANSFER_DST, 1, &r as *const Region as *const u8) };
            Ok(())
        })
    }

    fn image_barrier(&self, cmd: u64, image: u64, old: u32, new: u32, src_a: u32, dst_a: u32) {
        #[repr(C)]
        struct Range { aspect: u32, mip: u32, levels: u32, base: u32, layers: u32 }
        #[repr(C)]
        struct Bar {
            st: u32, pad: u32, next: u64, src: u32, dst: u32, old: u32, new: u32, sq: u32, dq: u32, image: u64, range: Range,
        }
        let b = Bar {
            st: ST_IMG_BARRIER, pad: 0, next: 0, src: src_a, dst: dst_a, old, new, sq: Q_IGNORED, dq: Q_IGNORED, image, range: Range { aspect: 1, mip: 0, levels: 1, base: 0, layers: 1 },
        };
        unsafe {
            (self.fns.barrier)(cmd, STAGE_ALL, STAGE_ALL, 0, 0, std::ptr::null(), 0, std::ptr::null(), 1, &b as *const Bar as *const u8);
        }
    }

    fn with_set(&self, layout: u64, bufs: &[u64], body: impl FnOnce(u64, u64) -> Result<(), String>) -> Result<(), String> {
        let mut used = self.sets_used.lock().unwrap_or_else(|e| e.into_inner());
        if *used > 48 {
            unsafe { (self.fns.idle)(self.queue) };
            unsafe { (self.fns.reset_pool)(self.dev, self.desc_pool, 0) };
            *used = 0;
        }
        *used += 1;
        drop(used);
        #[repr(C)]
        struct Alloc { st: u32, pad: u32, next: u64, pool: u64, n: u32, pad2: u32, layouts: u64 }
        let a = Alloc { st: ST_SET_ALLOC, pad: 0, next: 0, pool: self.desc_pool, n: 1, pad2: 0, layouts: &layout as *const u64 as u64 };
        let mut set = 0u64;
        let rc = unsafe { (self.fns.alloc_sets)(self.dev, &a as *const Alloc as *const u8, &mut set) };
        if rc != 0 {
            return Err(format!("alloc set {rc}"));
        }
        #[repr(C)]
        struct Info { buf: u64, off: u64, range: u64 }
        #[repr(C)]
        struct Write {
            st: u32, pad: u32, next: u64, set: u64, binding: u32, elem: u32, count: u32, ty: u32, img: u64, buf: u64, texel: u64,
        }
        let infos: Vec<Info> = bufs.iter().copied().map(|b| Info { buf: b, off: 0, range: WHOLE }).collect();
        let writes: Vec<Write> = infos.iter().enumerate().map(|(i, inf)| Write {
            st: ST_WRITE, pad: 0, next: 0, set, binding: i as u32, elem: 0, count: 1, ty: DESC_STORAGE, img: 0, buf: inf as *const Info as u64, texel: 0,
        }).collect();
        unsafe { (self.fns.update_sets)(self.dev, writes.len() as u32, writes.as_ptr() as *const u8, 0, std::ptr::null()) };
        self.record(|cmd| {
            // Host writes to the mapped buffers must be visible to the shader.
            #[repr(C)]
            struct M { st: u32, pad: u32, next: u64, src: u32, dst: u32 }
            let mem = M { st: 46, pad: 0, next: 0, src: ACCESS_HOST_WRITE, dst: ACCESS_SHADER_READ | ACCESS_SHADER_WRITE };
            unsafe {
                (self.fns.barrier)(cmd, STAGE_HOST, STAGE_COMPUTE, 0, 1, &mem as *const M as *const u8, 0, std::ptr::null(), 0, std::ptr::null());
            }
            body(set, cmd)?;
            let mem2 = M { st: 46, pad: 0, next: 0, src: ACCESS_SHADER_WRITE, dst: ACCESS_HOST_READ };
            unsafe {
                (self.fns.barrier)(cmd, STAGE_COMPUTE, STAGE_HOST, 0, 1, &mem2 as *const M as *const u8, 0, std::ptr::null(), 0, std::ptr::null());
            }
            Ok(())
        })
    }

    fn record(&self, body: impl FnOnce(u64) -> Result<(), String>) -> Result<(), String> {
        unsafe { (self.fns.reset_cpool)(self.dev, self.cmd_pool, 0) };
        #[repr(C)]
        struct CA { st: u32, pad: u32, next: u64, pool: u64, level: u32, n: u32 }
        let ca = CA { st: ST_CMD_ALLOC, pad: 0, next: 0, pool: self.cmd_pool, level: 0, n: 1 };
        let mut cmd = 0u64;
        let rc = unsafe { (self.fns.alloc_cmd)(self.dev, &ca as *const CA as *const u8, &mut cmd) };
        if rc != 0 {
            return Err(format!("alloc cmd {rc}"));
        }
        #[repr(C)]
        struct Begin { st: u32, pad: u32, next: u64, flags: u32, pad2: u32, inh: u64 }
        let b = Begin { st: ST_CMD_BEGIN, pad: 0, next: 0, flags: 1, pad2: 0, inh: 0 };
        let rc = unsafe { (self.fns.begin_cmd)(cmd, &b as *const Begin as *const u8) };
        if rc != 0 {
            return Err(format!("begin {rc}"));
        }
        body(cmd)?;
        let rc = unsafe { (self.fns.end_cmd)(cmd) };
        if rc != 0 {
            return Err(format!("end {rc}"));
        }
        #[repr(C)]
        struct Fence { st: u32, pad: u32, next: u64, flags: u32, pad2: u32 }
        let f = Fence { st: ST_FENCE, pad: 0, next: 0, flags: 0, pad2: 0 };
        let mut fence = 0u64;
        let rc = unsafe { (self.fns.fence)(self.dev, &f as *const Fence as *const u8, std::ptr::null(), &mut fence) };
        if rc != 0 {
            return Err(format!("fence {rc}"));
        }
        #[repr(C)]
        struct Sub { st: u32, pad: u32, next: u64, wc: u32, pad2: u32, waits: u64, masks: u64, cc: u32, pad3: u32, cmds: u64, sc: u32, pad4: u32, sigs: u64 }
        let sub = Sub { st: ST_SUBMIT, pad: 0, next: 0, wc: 0, pad2: 0, waits: 0, masks: 0, cc: 1, pad3: 0, cmds: &cmd as *const u64 as u64, sc: 0, pad4: 0, sigs: 0 };
        let rc = unsafe { (self.fns.submit)(self.queue, 1, &sub as *const Sub as *const u8, fence) };
        if rc != 0 {
            unsafe { (self.fns.destroy_fence)(self.dev, fence, std::ptr::null()) };
            return Err(format!("submit {rc}"));
        }
        let rc = unsafe { (self.fns.wait)(self.dev, 1, &fence, 1, 5_000_000_000) };
        unsafe { (self.fns.destroy_fence)(self.dev, fence, std::ptr::null()) };
        if rc != 0 {
            return Err(format!("wait {rc}"));
        }
        Ok(())
    }
}

fn hash_words(w: &[u32]) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for x in w {
        h ^= *x as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// Host-visible buffer used by tests and by the compositor.
pub fn storage_buffer(bytes: usize) -> Result<Buf, String> {
    gpu().ok_or_else(|| "no vulkan device".to_string())?.buffer(bytes, BUF_STORAGE)
}

// ---------------------------------------------------------------------------
// Device capabilities: extensions, the feature chain enabled at creation, and
// the properties Metal reports (limits, memory heaps, PCI location, LUID).

const ST_FEATURES2: u32 = 1000059000;
const ST_PROPS2: u32 = 1000059001;
const ST_MEMPROPS2: u32 = 1000059006;
const ST_V11_FEAT: u32 = 49;
const ST_V11_PROP: u32 = 50;
const ST_V12_FEAT: u32 = 51;
const ST_V12_PROP: u32 = 52;
const ST_V13_FEAT: u32 = 53;
const ST_V13_PROP: u32 = 54;
const ST_BUDGET: u32 = 1000237000;
const ST_PCI: u32 = 1000212000;
const ST_ROBUST2: u32 = 1000286000;
const ST_BORDER: u32 = 1000287002;
const ST_ATOMIC_FLOAT: u32 = 1000260000;
const ST_INTERLOCK: u32 = 1000251000;
const ST_BARY: u32 = 1000203000;
const ST_DEPTH_CLIP: u32 = 1000102000;

/// Device extensions Metal maps onto, enabled when the driver offers them.
const WANT_DEVICE_EXTS: &[&str] = &[
    "VK_KHR_swapchain",
    "VK_EXT_memory_budget",
    "VK_EXT_pci_bus_info",
    "VK_EXT_robustness2",
    "VK_EXT_custom_border_color",
    "VK_EXT_shader_atomic_float",
    "VK_EXT_fragment_shader_interlock",
    "VK_KHR_fragment_shader_barycentric",
    "VK_EXT_depth_clip_enable",
    "VK_EXT_shader_stencil_export",
    "VK_KHR_push_descriptor",
    "VK_EXT_conservative_rasterization",
    "VK_EXT_calibrated_timestamps",
    "VK_KHR_calibrated_timestamps",
    "VK_KHR_external_memory_fd",
    "VK_KHR_external_semaphore_fd",
    "VK_EXT_external_memory_host",
    "VK_EXT_image_view_min_lod",
    "VK_EXT_sampler_filter_minmax",
    "VK_EXT_shader_viewport_index_layer",
    "VK_KHR_deferred_host_operations",
    "VK_KHR_acceleration_structure",
    "VK_KHR_ray_query",
];

const WANT_INSTANCE_EXTS: &[&str] = &["VK_KHR_surface", "VK_KHR_wayland_surface", "VK_EXT_headless_surface"];

fn cstrings(list: &[u8], stride: usize, count: usize) -> Vec<String> {
    let mut out = Vec::new();
    for i in 0..count {
        let raw = &list[i * stride..i * stride + 256];
        let end = raw.iter().position(|b| *b == 0).unwrap_or(256);
        out.push(String::from_utf8_lossy(&raw[..end]).into_owned());
    }
    out
}

fn instance_extensions() -> Vec<Vec<u8>> {
    #[link(name = "vulkan")]
    extern "C" {
        fn vkEnumerateInstanceExtensionProperties(layer: *const i8, n: *mut u32, props: *mut u8) -> i32;
    }
    let mut n = 0u32;
    if unsafe { vkEnumerateInstanceExtensionProperties(std::ptr::null(), &mut n, std::ptr::null_mut()) } != 0 {
        return Vec::new();
    }
    let mut raw = vec![0u8; n as usize * 260];
    unsafe { vkEnumerateInstanceExtensionProperties(std::ptr::null(), &mut n, raw.as_mut_ptr()) };
    let have = cstrings(&raw, 260, n as usize);
    WANT_INSTANCE_EXTS.iter().filter(|w| have.iter().any(|h| h == *w)).map(|w| {
        let mut v = w.as_bytes().to_vec();
        v.push(0);
        v
    }).collect()
}

unsafe fn iproc<T>(inst: u64, name: &str) -> Option<T> {
    #[link(name = "vulkan")]
    extern "C" {
        fn vkGetInstanceProcAddr(instance: u64, name: *const i8) -> Pfn;
    }
    let mut c = name.as_bytes().to_vec();
    c.push(0);
    let p = vkGetInstanceProcAddr(inst, c.as_ptr() as *const i8);
    if p.is_null() {
        None
    } else {
        Some(std::mem::transmute_copy(&p))
    }
}

/// A pNext chain of feature structs in stable heap storage.
pub struct FeatChain {
    nodes: Vec<Box<[u64; 128]>>,
}

impl FeatChain {
    fn new() -> Self {
        Self { nodes: Vec::new() }
    }
    fn push(&mut self, st: u32) -> usize {
        let mut b = Box::new([0u64; 128]);
        b[0] = st as u64;
        let ptr = b.as_ptr() as u64;
        if let Some(prev) = self.nodes.last_mut() {
            prev[1] = ptr;
        }
        self.nodes.push(b);
        self.nodes.len() - 1
    }
    pub fn head(&self) -> u64 {
        self.nodes.first().map(|b| b.as_ptr() as u64).unwrap_or(0)
    }
    fn find(&self, st: u32) -> Option<&[u64; 128]> {
        self.nodes.iter().find(|b| b[0] as u32 == st).map(|b| &**b)
    }
    fn find_mut(&mut self, st: u32) -> Option<&mut [u64; 128]> {
        self.nodes.iter_mut().find(|b| b[0] as u32 == st).map(|b| &mut **b)
    }
    /// VkBool32 at byte offset `off` (offsets count from the struct start).
    pub fn flag(&self, st: u32, off: usize) -> bool {
        self.find(st).map(|b| {
            let bytes = unsafe { std::slice::from_raw_parts(b.as_ptr() as *const u8, 1024) };
            u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap()) != 0
        }).unwrap_or(false)
    }
    fn set_flag(&mut self, st: u32, off: usize, v: bool) {
        if let Some(b) = self.find_mut(st) {
            let bytes = unsafe { std::slice::from_raw_parts_mut(b.as_mut_ptr() as *mut u8, 1024) };
            bytes[off..off + 4].copy_from_slice(&(v as u32).to_le_bytes());
        }
    }
}

/// Choose extensions and the feature chain for `phys`. Every feature the driver
/// reports is enabled except robust buffer/image access (Metal has no such checks).
fn device_setup(instance: u64, phys: u64, api: u32) -> (Vec<Vec<u8>>, FeatChain) {
    let mut exts = Vec::new();
    let mut have = Vec::new();
    if let Some(f) = unsafe { iproc::<unsafe extern "C" fn(u64, *const i8, *mut u32, *mut u8) -> i32>(instance, "vkEnumerateDeviceExtensionProperties") } {
        let mut n = 0u32;
        unsafe { f(phys, std::ptr::null(), &mut n, std::ptr::null_mut()) };
        let mut raw = vec![0u8; n as usize * 260];
        unsafe { f(phys, std::ptr::null(), &mut n, raw.as_mut_ptr()) };
        have = cstrings(&raw, 260, n as usize);
    }
    let mut calibrated = false;
    for w in WANT_DEVICE_EXTS {
        if have.iter().any(|h| h == w) {
            if w.contains("calibrated_timestamps") {
                if calibrated {
                    continue;
                }
                calibrated = true;
            }
            let mut v = w.as_bytes().to_vec();
            v.push(0);
            exts.push(v);
        }
    }
    let has = |n: &str| exts.iter().any(|e| &e[..e.len() - 1] == n.as_bytes());
    let mut chain = FeatChain::new();
    chain.push(ST_FEATURES2);
    if api >= 0x0040_2000 {
        chain.push(ST_V11_FEAT);
        chain.push(ST_V12_FEAT);
    }
    if api >= 0x0040_3000 {
        chain.push(ST_V13_FEAT);
    }
    if has("VK_EXT_robustness2") {
        chain.push(ST_ROBUST2);
    }
    if has("VK_EXT_custom_border_color") {
        chain.push(ST_BORDER);
    }
    if has("VK_EXT_shader_atomic_float") {
        chain.push(ST_ATOMIC_FLOAT);
    }
    if has("VK_EXT_fragment_shader_interlock") {
        chain.push(ST_INTERLOCK);
    }
    if has("VK_KHR_fragment_shader_barycentric") {
        chain.push(ST_BARY);
    }
    if has("VK_EXT_depth_clip_enable") {
        chain.push(ST_DEPTH_CLIP);
    }
    if let Some(f) = unsafe { iproc::<unsafe extern "C" fn(u64, u64)>(instance, "vkGetPhysicalDeviceFeatures2") } {
        unsafe { f(phys, chain.head()) };
    }
    // robustBufferAccess (VkPhysicalDeviceFeatures[0]) and robustImageAccess (1.3).
    chain.set_flag(ST_FEATURES2, 16, false);
    chain.set_flag(ST_V13_FEAT, 16, false);
    chain.set_flag(ST_ROBUST2, 16, false);
    chain.set_flag(ST_ROBUST2, 20, false);
    (exts, chain)
}

/// Memory heap as Metal sees it.
#[derive(Clone, Copy, Debug)]
pub struct Heap {
    pub size: u64,
    pub device_local: bool,
    pub budget: u64,
    pub usage: u64,
}

/// Everything MTLDevice reports, read once from the physical device.
pub struct Caps {
    pub api: u32,
    pub driver_version: u32,
    pub device_type: u32,
    pub limits: Vec<u8>,
    pub uuid: [u8; 16],
    pub luid: [u8; 8],
    pub luid_valid: bool,
    pub subgroup_size: u32,
    pub subgroup_stages: u32,
    pub subgroup_ops: u32,
    pub max_alloc: u64,
    pub driver_id: u32,
    pub driver_name: String,
    pub uab_sampled_images: u32,
    pub uab_storage_images: u32,
    pub uab_samplers: u32,
    pub uab_storage_buffers: u32,
    pub max_buffer_size: u64,
    pub max_inline_uniform: u32,
    pub pci: Option<(u32, u32, u32, u32)>,
    pub mem_types: Vec<(u32, u32)>,
    pub heaps: Vec<Heap>,
    pub exts: Vec<String>,
    pub float16: bool,
    pub int8: bool,
    pub int16: bool,
    pub int64: bool,
    pub float64: bool,
    pub bda: bool,
    pub desc_indexing: bool,
    pub timeline: bool,
    pub dynamic_rendering: bool,
    pub sync2: bool,
    pub demote: bool,
    pub storage16: bool,
    pub storage8: bool,
    pub scalar_layout: bool,
    pub null_descriptor: bool,
    pub atomic_float: bool,
    pub interlock: bool,
    pub barycentric: bool,
    pub custom_border: bool,
    pub depth_clip: bool,
    pub read_without_format: bool,
    pub write_without_format: bool,
    pub image_cube_array: bool,
    pub geometry: bool,
    pub tessellation: bool,
    pub sample_rate_shading: bool,
    pub dual_src: bool,
    pub multi_viewport: bool,
    pub bc: bool,
    pub etc2: bool,
    pub astc: bool,
    pub shader_output_layer: bool,
    pub draw_indirect_count: bool,
    pub multi_draw_indirect: bool,
    pub float_controls_rte16: bool,
    pub image_atomic64: bool,
    pub int64_atomics: bool,
    pub subgroup_extended: bool,
    pub stencil_export: bool,
    pub ray_tracing: bool,
}

impl Caps {
    fn query(instance: u64, phys: u64, api: u32, exts: Vec<String>, feats: &FeatChain) -> Caps {
        let has = |n: &str| exts.iter().any(|e| e == n);
        let mut props = FeatChain::new();
        props.push(ST_PROPS2);
        if api >= 0x0040_2000 {
            props.push(ST_V11_PROP);
            props.push(ST_V12_PROP);
        }
        if api >= 0x0040_3000 {
            props.push(ST_V13_PROP);
        }
        if has("VK_EXT_pci_bus_info") {
            props.push(ST_PCI);
        }
        // VkPhysicalDeviceProperties2 is 840 bytes; give it its own large buffer.
        let mut big = vec![0u64; 160];
        big[0] = ST_PROPS2 as u64;
        big[1] = props.nodes.get(1).map(|b| b.as_ptr() as u64).unwrap_or(0);
        if let Some(f) = unsafe { iproc::<unsafe extern "C" fn(u64, u64)>(instance, "vkGetPhysicalDeviceProperties2") } {
            unsafe { f(phys, big.as_mut_ptr() as u64) };
        }
        let pb = unsafe { std::slice::from_raw_parts(big.as_ptr() as *const u8, 1280) };
        let rd32 = |b: &[u8], o: usize| u32::from_le_bytes(b[o..o + 4].try_into().unwrap());
        let rd64 = |b: &[u8], o: usize| u64::from_le_bytes(b[o..o + 8].try_into().unwrap());
        let node = |st: u32| props.find(st).map(|b| unsafe { std::slice::from_raw_parts(b.as_ptr() as *const u8, 1024) }.to_vec());
        // VkPhysicalDeviceProperties starts at byte 16; limits at 16 + 296.
        let base = 16;
        let limits = pb[base + 296..base + 296 + 504].to_vec();
        let mut c = Caps {
            api: rd32(pb, base),
            driver_version: rd32(pb, base + 4),
            device_type: rd32(pb, base + 16),
            limits,
            uuid: [0; 16],
            luid: [0; 8],
            luid_valid: false,
            subgroup_size: 32,
            subgroup_stages: 0,
            subgroup_ops: 0,
            max_alloc: 1 << 32,
            driver_id: 0,
            driver_name: String::new(),
            uab_sampled_images: 0,
            uab_storage_images: 0,
            uab_samplers: 0,
            uab_storage_buffers: 0,
            max_buffer_size: 1 << 32,
            max_inline_uniform: 0,
            pci: None,
            mem_types: Vec::new(),
            heaps: Vec::new(),
            exts: exts.clone(),
            float16: feats.flag(ST_V12_FEAT, 16 + 4 * 7),
            int8: feats.flag(ST_V12_FEAT, 16 + 4 * 8),
            int16: feats.flag(ST_FEATURES2, 16 + 4 * 41),
            int64: feats.flag(ST_FEATURES2, 16 + 4 * 40),
            float64: feats.flag(ST_FEATURES2, 16 + 4 * 39),
            bda: feats.flag(ST_V12_FEAT, 16 + 4 * 38),
            desc_indexing: feats.flag(ST_V12_FEAT, 16 + 4 * 9),
            timeline: feats.flag(ST_V12_FEAT, 16 + 4 * 37),
            dynamic_rendering: feats.flag(ST_V13_FEAT, 16 + 4 * 12),
            sync2: feats.flag(ST_V13_FEAT, 16 + 4 * 9),
            demote: feats.flag(ST_V13_FEAT, 16 + 4 * 5),
            storage16: feats.flag(ST_V11_FEAT, 16),
            storage8: feats.flag(ST_V12_FEAT, 16 + 4 * 2),
            scalar_layout: feats.flag(ST_V12_FEAT, 16 + 4 * 31),
            null_descriptor: feats.flag(ST_ROBUST2, 24),
            atomic_float: feats.flag(ST_ATOMIC_FLOAT, 16 + 4 * 1),
            interlock: feats.flag(ST_INTERLOCK, 20),
            barycentric: feats.flag(ST_BARY, 16),
            custom_border: feats.flag(ST_BORDER, 16),
            depth_clip: feats.flag(ST_DEPTH_CLIP, 16),
            read_without_format: feats.flag(ST_FEATURES2, 16 + 4 * 31),
            write_without_format: feats.flag(ST_FEATURES2, 16 + 4 * 32),
            image_cube_array: feats.flag(ST_FEATURES2, 16 + 4 * 2),
            geometry: feats.flag(ST_FEATURES2, 16 + 4 * 4),
            tessellation: feats.flag(ST_FEATURES2, 16 + 4 * 5),
            sample_rate_shading: feats.flag(ST_FEATURES2, 16 + 4 * 6),
            dual_src: feats.flag(ST_FEATURES2, 16 + 4 * 7),
            multi_viewport: feats.flag(ST_FEATURES2, 16 + 4 * 18),
            bc: feats.flag(ST_FEATURES2, 16 + 4 * 22),
            etc2: feats.flag(ST_FEATURES2, 16 + 4 * 20),
            astc: feats.flag(ST_FEATURES2, 16 + 4 * 21),
            shader_output_layer: feats.flag(ST_V12_FEAT, 16 + 4 * 45),
            draw_indirect_count: feats.flag(ST_V12_FEAT, 16 + 4 * 1),
            multi_draw_indirect: feats.flag(ST_FEATURES2, 16 + 4 * 9),
            float_controls_rte16: false,
            image_atomic64: false,
            int64_atomics: feats.flag(ST_V12_FEAT, 16 + 4 * 5),
            subgroup_extended: feats.flag(ST_V12_FEAT, 16 + 4 * 34),
            stencil_export: has("VK_EXT_shader_stencil_export"),
            ray_tracing: has("VK_KHR_acceleration_structure") && has("VK_KHR_ray_query"),
        };
        if let Some(v11) = node(ST_V11_PROP) {
            c.uuid.copy_from_slice(&v11[16..32]);
            c.luid.copy_from_slice(&v11[48..56]);
            c.luid_valid = rd32(&v11, 60) != 0;
            c.subgroup_size = rd32(&v11, 64);
            c.subgroup_stages = rd32(&v11, 68);
            c.subgroup_ops = rd32(&v11, 72);
            c.max_alloc = rd64(&v11, 104);
        }
        if let Some(v12) = node(ST_V12_PROP) {
            c.driver_id = rd32(&v12, 16);
            let n = &v12[20..276];
            let end = n.iter().position(|b| *b == 0).unwrap_or(256);
            c.driver_name = String::from_utf8_lossy(&n[..end]).into_owned();
            c.float_controls_rte16 = rd32(&v12, 544 + 4 * 9) != 0;
            c.uab_samplers = rd32(&v12, 636);
            c.uab_storage_buffers = rd32(&v12, 644);
            c.uab_sampled_images = rd32(&v12, 648);
            c.uab_storage_images = rd32(&v12, 652);
        }
        if let Some(v13) = node(ST_V13_PROP) {
            c.max_buffer_size = rd64(&v13, 208).max(c.max_alloc);
            c.max_inline_uniform = rd32(&v13, 32);
        }
        if let Some(pci) = node(ST_PCI) {
            c.pci = Some((rd32(&pci, 16), rd32(&pci, 20), rd32(&pci, 24), rd32(&pci, 28)));
        }
        let mut mem = vec![0u64; 128];
        let mut budget = vec![0u64; 64];
        mem[0] = ST_MEMPROPS2 as u64;
        if has("VK_EXT_memory_budget") {
            budget[0] = ST_BUDGET as u64;
            mem[1] = budget.as_ptr() as u64;
        }
        if let Some(f) = unsafe { iproc::<unsafe extern "C" fn(u64, u64)>(instance, "vkGetPhysicalDeviceMemoryProperties2") } {
            unsafe { f(phys, mem.as_mut_ptr() as u64) };
        }
        let mb = unsafe { std::slice::from_raw_parts(mem.as_ptr() as *const u8, 1024) };
        let bb = unsafe { std::slice::from_raw_parts(budget.as_ptr() as *const u8, 512) };
        let nt = rd32(mb, 16) as usize;
        for i in 0..nt.min(32) {
            c.mem_types.push((rd32(mb, 20 + i * 8), rd32(mb, 24 + i * 8)));
        }
        let nh = rd32(mb, 16 + 260) as usize;
        for i in 0..nh.min(16) {
            let size = rd64(mb, 16 + 264 + i * 16);
            let flags = rd32(mb, 16 + 272 + i * 16);
            let (b, u) = if budget[0] != 0 { (rd64(bb, 16 + i * 8), rd64(bb, 144 + i * 8)) } else { (size, 0) };
            c.heaps.push(Heap { size, device_local: flags & 1 != 0, budget: b, usage: u });
        }
        c
    }

    pub fn lim32(&self, off: usize) -> u32 {
        u32::from_le_bytes(self.limits[off..off + 4].try_into().unwrap())
    }
    pub fn lim64(&self, off: usize) -> u64 {
        u64::from_le_bytes(self.limits[off..off + 8].try_into().unwrap())
    }
    pub fn limf(&self, off: usize) -> f32 {
        f32::from_le_bytes(self.limits[off..off + 4].try_into().unwrap())
    }
    pub fn has_ext(&self, n: &str) -> bool {
        self.exts.iter().any(|e| e == n)
    }
}

/// Byte offsets inside VkPhysicalDeviceLimits.
pub mod lim {
    pub const IMAGE_1D: usize = 0;
    pub const IMAGE_2D: usize = 4;
    pub const IMAGE_3D: usize = 8;
    pub const IMAGE_CUBE: usize = 12;
    pub const ARRAY_LAYERS: usize = 16;
    pub const TEXEL_BUFFER: usize = 20;
    pub const UNIFORM_RANGE: usize = 24;
    pub const STORAGE_RANGE: usize = 28;
    pub const PUSH_CONSTANTS: usize = 32;
    pub const MAX_ALLOCATIONS: usize = 36;
    pub const MAX_SAMPLERS: usize = 40;
    pub const BUFFER_IMAGE_GRANULARITY: usize = 48;
    pub const PER_STAGE_SAMPLERS: usize = 68;
    pub const PER_STAGE_SAMPLED: usize = 80;
    pub const PER_STAGE_STORAGE_IMAGES: usize = 84;
    pub const VERTEX_ATTRIBUTES: usize = 128;
    pub const VERTEX_BINDINGS: usize = 132;
    pub const VERTEX_ATTRIBUTE_OFFSET: usize = 136;
    pub const VERTEX_STRIDE: usize = 140;
    pub const VERTEX_OUTPUT_COMPONENTS: usize = 144;
    pub const FRAGMENT_INPUT_COMPONENTS: usize = 200;
    pub const FRAGMENT_OUTPUTS: usize = 204;
    pub const SHARED_MEMORY: usize = 216;
    pub const WORKGROUP_COUNT: usize = 220;
    pub const WORKGROUP_INVOCATIONS: usize = 232;
    pub const WORKGROUP_SIZE: usize = 236;
    pub const SUBTEXEL_BITS: usize = 252;
    pub const DRAW_INDEXED_MAX: usize = 260;
    pub const DRAW_INDIRECT_COUNT: usize = 264;
    pub const SAMPLER_LOD_BIAS: usize = 268;
    pub const ANISOTROPY: usize = 272;
    pub const VIEWPORTS: usize = 276;
    pub const MIN_TEXEL_BUFFER_ALIGN: usize = 312;
    pub const MIN_UNIFORM_ALIGN: usize = 320;
    pub const MIN_STORAGE_ALIGN: usize = 328;
    pub const MIN_TEXEL_OFFSET: usize = 336;
    pub const MAX_TEXEL_OFFSET: usize = 340;
    pub const FRAMEBUFFER_WIDTH: usize = 364;
    pub const FRAMEBUFFER_HEIGHT: usize = 368;
    pub const FRAMEBUFFER_LAYERS: usize = 372;
    pub const COLOR_SAMPLES: usize = 376;
    pub const DEPTH_SAMPLES: usize = 380;
    pub const STENCIL_SAMPLES: usize = 384;
    pub const COLOR_ATTACHMENTS: usize = 392;
    pub const SAMPLED_COLOR_COUNTS: usize = 396;
    pub const SAMPLED_INTEGER_COUNTS: usize = 400;
    pub const STORAGE_SAMPLE_COUNTS: usize = 412;
    pub const TIMESTAMP_COMPUTE_GRAPHICS: usize = 420;
    pub const TIMESTAMP_PERIOD: usize = 424;
    pub const CLIP_DISTANCES: usize = 428;
    pub const POINT_SIZE_RANGE: usize = 444;
    pub const COPY_OFFSET_ALIGN: usize = 480;
    pub const COPY_ROW_PITCH_ALIGN: usize = 488;
    pub const NON_COHERENT_ATOM: usize = 496;
}

impl Gpu {
    /// Device-level entry point, looked up once through vkGetDeviceProcAddr.
    pub fn f<T: Copy>(&self, name: &'static str) -> T {
        assert_eq!(std::mem::size_of::<T>(), std::mem::size_of::<usize>());
        let mut g = self.dfns.lock().unwrap_or_else(|e| e.into_inner());
        let p = *g.entry(name).or_insert_with(|| {
            let gdpa: unsafe extern "C" fn(u64, *const i8) -> Pfn = unsafe { iproc(self.instance, "vkGetDeviceProcAddr").expect("vkGetDeviceProcAddr") };
            let mut c = name.as_bytes().to_vec();
            c.push(0);
            let mut p = unsafe { gdpa(self.dev, c.as_ptr() as *const i8) };
            if p.is_null() {
                p = unsafe { iproc::<Pfn>(self.instance, name).unwrap_or(std::ptr::null()) };
            }
            if p.is_null() {
                panic!("obuntu-mac vulkan: driver has no {name}");
            }
            p as usize
        });
        unsafe { std::mem::transmute_copy(&p) }
    }
    /// Optional entry point.
    pub fn try_f<T: Copy>(&self, name: &'static str) -> Option<T> {
        let gdpa: unsafe extern "C" fn(u64, *const i8) -> Pfn = unsafe { iproc(self.instance, "vkGetDeviceProcAddr")? };
        let mut c = name.as_bytes().to_vec();
        c.push(0);
        let p = unsafe { gdpa(self.dev, c.as_ptr() as *const i8) };
        if p.is_null() {
            return None;
        }
        Some(self.f(name))
    }
    pub fn instance_fn<T: Copy>(&self, name: &str) -> Option<T> {
        unsafe { iproc(self.instance, name) }
    }
    pub fn device(&self) -> u64 {
        self.dev
    }
    pub fn queue(&self) -> u64 {
        self.queue
    }
    pub fn queue_family(&self) -> u32 {
        self.qfam
    }
    pub fn submit_lock(&self) -> std::sync::MutexGuard<'_, ()> {
        self.lock.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn memory_type_flags(&self) -> &[u32] {
        &self.mem_flags
    }
    /// Live heap budget/usage (VK_EXT_memory_budget), re-read on each call.
    pub fn heaps_now(&self) -> Vec<Heap> {
        let mut mem = vec![0u64; 128];
        let mut budget = vec![0u64; 64];
        mem[0] = ST_MEMPROPS2 as u64;
        let has_budget = self.caps.has_ext("VK_EXT_memory_budget");
        if has_budget {
            budget[0] = ST_BUDGET as u64;
            mem[1] = budget.as_ptr() as u64;
        }
        if let Some(f) = self.instance_fn::<unsafe extern "C" fn(u64, u64)>("vkGetPhysicalDeviceMemoryProperties2") {
            unsafe { f(self.phys, mem.as_mut_ptr() as u64) };
        }
        let mb = unsafe { std::slice::from_raw_parts(mem.as_ptr() as *const u8, 1024) };
        let bb = unsafe { std::slice::from_raw_parts(budget.as_ptr() as *const u8, 512) };
        let rd32 = |b: &[u8], o: usize| u32::from_le_bytes(b[o..o + 4].try_into().unwrap());
        let rd64 = |b: &[u8], o: usize| u64::from_le_bytes(b[o..o + 8].try_into().unwrap());
        let nh = rd32(mb, 16 + 260) as usize;
        (0..nh.min(16)).map(|i| {
            let size = rd64(mb, 16 + 264 + i * 16);
            let flags = rd32(mb, 16 + 272 + i * 16);
            let (b, u) = if has_budget { (rd64(bb, 16 + i * 8), rd64(bb, 144 + i * 8)) } else { (size, 0) };
            Heap { size, device_local: flags & 1 != 0, budget: b, usage: u }
        }).collect()
    }
}
