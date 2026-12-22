//! Shared ABI between Metal shader compilers (MSL source & AIR metallib)
//! and the Vulkan pipeline / command encoder runtime.
//!
//! Layout:
//! - Descriptor Set 0 (`gpu::heap()`):
//!   - binding 0: `VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE` (bindless sampled textures)
//!   - binding 1: `VK_DESCRIPTOR_TYPE_STORAGE_IMAGE` (bindless storage textures)
//!   - binding 2: `VK_DESCRIPTOR_TYPE_SAMPLER`       (bindless samplers)
//!   - binding 3: `VK_DESCRIPTOR_TYPE_UNIFORM_TEXEL_BUFFER`
//!   - binding 4: `VK_DESCRIPTOR_TYPE_STORAGE_TEXEL_BUFFER`
//! - Push Constants (64 bytes, `STAGE_ALL`):
//!   - `stage0_args: u64` (offset 0)  — BDA of Vertex or Compute `ArgTable`
//!   - `stage1_args: u64` (offset 8)  — BDA of Fragment `ArgTable`
//!   - `grid_or_draw: [u32; 3]` (offset 16) — threads_per_grid (compute) or [base_vertex, base_instance, draw_id]
//!   - `local_size: [u32; 3]`   (offset 28) — threads_per_threadgroup (compute)
//!   - `rt_height: u32`         (offset 40)
//!   - `flags: u32`             (offset 44)
//!   - `tg_mem_bda: u64`        (offset 48)
//!   - `reserved: u64`          (offset 56)

#![allow(dead_code)]

use std::collections::HashMap;

pub const MAX_BUFFERS: usize = 32;
pub const MAX_TEXTURES: usize = 128;
pub const MAX_SAMPLERS: usize = 16;

/// Per-stage resource table uploaded into the command buffer's `Ring` and
/// addressed via 64-bit Vulkan Buffer Device Address (`PhysicalStorageBuffer`).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ArgTable {
    /// Byte offset 0..256: `bufs[i]` = GPU BDA of `[[buffer(i)]]` + offset (0 if unbound).
    pub bufs: [u64; MAX_BUFFERS],
    /// Byte offset 256..768: `texs[i]` = bindless `gpu::heap()` slot for `[[texture(i)]]`.
    pub texs: [u32; MAX_TEXTURES],
    /// Byte offset 768..832: `samps[i]` = bindless `gpu::heap()` slot for `[[sampler(i)]]`.
    pub samps: [u32; MAX_SAMPLERS],
}

impl Default for ArgTable {
    fn default() -> Self {
        Self {
            bufs: [0; MAX_BUFFERS],
            texs: [0; MAX_TEXTURES],
            samps: [0; MAX_SAMPLERS],
        }
    }
}

pub const ARG_TABLE_BUFS_OFF: u32 = 0;
pub const ARG_TABLE_TEXS_OFF: u32 = (MAX_BUFFERS * 8) as u32;
pub const ARG_TABLE_SAMPS_OFF: u32 = ARG_TABLE_TEXS_OFF + (MAX_TEXTURES * 4) as u32;

/// 64-byte push constant block passed to every Metal shader.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct PushData {
    pub stage0_args: u64,
    pub stage1_args: u64,
    pub grid_x: u32,
    pub grid_y: u32,
    pub grid_z: u32,
    pub local_x: u32,
    pub local_y: u32,
    pub local_z: u32,
    pub rt_height: u32,
    pub flags: u32,
    pub tg_mem_bda: u64,
    pub reserved: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Stage {
    Vertex,
    Fragment,
    Compute,
}

impl Stage {
    /// Metal `MTLFunctionType` enum value.
    pub fn mtl_function_type(self) -> u64 {
        match self {
            Stage::Vertex => 1,
            Stage::Fragment => 2,
            Stage::Compute => 3,
        }
    }
    /// SPIR-V `ExecutionModel`.
    pub fn spirv_exec_model(self) -> u32 {
        match self {
            Stage::Vertex => 0,
            Stage::Fragment => 4,
            Stage::Compute => 5,
        }
    }
    /// Vulkan `VkShaderStageFlagBits`.
    pub fn vk_stage_bit(self) -> u32 {
        match self {
            Stage::Vertex => 0x01,
            Stage::Fragment => 0x10,
            Stage::Compute => 0x20,
        }
    }
}

/// Reflected vertex input attribute (`[[attribute(n)]]` in `[[stage_in]]`).
#[derive(Clone, Debug)]
pub struct VertexAttr {
    pub name: String,
    pub index: u32,
    pub data_type: u64,
}

/// Reflected function constant (`[[function_constant(n)]]`).
#[derive(Clone, Debug)]
pub struct FuncConstDecl {
    pub name: String,
    pub index: u32,
    pub data_type: u64,
    pub required: bool,
}

/// Concrete value provided via `MTLFunctionConstantValues`.
#[derive(Clone, Debug, PartialEq)]
pub enum ConstVal {
    Bool(bool),
    I32(i32),
    U32(u32),
    I64(i64),
    U64(u64),
    F32(f32),
    VecF32(Vec<f32>),
    VecI32(Vec<i32>),
    VecU32(Vec<u32>),
    Bytes(Vec<u8>),
}

/// One compiled Metal shader function ready for `vkCreateShaderModule`.
#[derive(Clone, Debug)]
pub struct CompiledFunc {
    pub name: String,
    pub stage: Stage,
    pub spirv: Vec<u32>,
    /// Compute local workgroup size (0 means dynamic/default).
    pub local_size: [u32; 3],
    /// Whether this shader uses the bindless `gpu::heap()` + `PushData` ABI.
    /// (Legacy synthetic kernels use DescriptorSet 0 storage buffers directly.)
    pub bindless: bool,
    pub vertex_attrs: Vec<VertexAttr>,
    pub func_consts: Vec<FuncConstDecl>,
    pub buffers_used: Vec<u32>,
    pub textures_used: Vec<u32>,
    pub samplers_used: Vec<u32>,
}

/// Function constant table keyed by index or name.
#[derive(Clone, Debug, Default)]
pub struct ConstMap {
    pub by_index: HashMap<u32, ConstVal>,
    pub by_name: HashMap<String, ConstVal>,
}

impl ConstMap {
    pub fn get(&self, index: u32, name: &str) -> Option<&ConstVal> {
        self.by_index.get(&index).or_else(|| self.by_name.get(name))
    }
    pub fn fingerprint(&self) -> Vec<u8> {
        let mut out = Vec::new();
        let mut idx_keys: Vec<u32> = self.by_index.keys().copied().collect();
        idx_keys.sort();
        for k in idx_keys {
            out.extend_from_slice(&k.to_le_bytes());
            out.extend_from_slice(format!("{:?}", self.by_index[&k]).as_bytes());
        }
        let mut name_keys: Vec<&String> = self.by_name.keys().collect();
        name_keys.sort();
        for k in name_keys {
            out.extend_from_slice(k.as_bytes());
            out.push(0);
            out.extend_from_slice(format!("{:?}", self.by_name[k]).as_bytes());
        }
        out
    }
}
