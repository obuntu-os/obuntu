//! Metal command queues, command buffers, and render / compute / blit encoders
//! backed by real Vulkan 1.3 command buffers, dynamic rendering, and timeline
//! semaphores (`gpu::timeline()`).

#![allow(non_snake_case, dead_code, unused_variables)]

use super::abi::{ArgTable, PushData, MAX_BUFFERS, MAX_SAMPLERS, MAX_TEXTURES};
use super::gpu::{self, SemOp};
use super::obj::{self, BufferState, DepthStencilState, EventState, MtlClearColor, MtlOrigin, MtlSize, SamplerState, TextureState};
use super::pipeline::{self, ComputePipeline, RenderPipeline};
use super::rt::{self, lock, Block};
use std::sync::{Arc, Mutex};

// ---- ABI structs matching macOS x86_64 Metal headers ----

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct MtlViewport {
    pub origin_x: f64,
    pub origin_y: f64,
    pub width: f64,
    pub height: f64,
    pub znear: f64,
    pub zfar: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct MtlScissorRect {
    pub x: u64,
    pub y: u64,
    pub width: u64,
    pub height: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct NsRange {
    pub location: u64,
    pub length: u64,
}

// ---- Command Queue ----

pub struct QueueState {
    pub label: Mutex<u64>,
}

// ---- Command Buffer ----

pub struct CmdBatch {
    pub cmd: u64,
    pub waits: Vec<SemOp>,
    pub signals: Vec<SemOp>,
}

pub struct CmdInner {
    pub pool: u64,
    pub cur_cmd: u64,
    pub batches: Vec<CmdBatch>,
    pub pending_waits: Vec<SemOp>,
    pub ring: gpu::Ring,
    /// Resources retained until GPU completion (keeps buffers/textures/pipelines alive).
    pub keep_objs: Vec<u64>,
    /// Textures actually written by render passes or blit destinations in this command buffer.
    pub written_textures: Vec<u64>,
    pub present_drawables: Vec<u64>,
    pub scheduled_handlers: Vec<Block>,
    pub completed_handlers: Vec<Block>,
    /// Status: 0=NotEnqueued, 1=Enqueued, 2=Committed, 3=Scheduled, 4=Completed, 5=Error
    pub status: u64,
    pub timeline_val: u64,
    pub error_msg: String,
    pub gpu_start_ns: u64,
    pub gpu_end_ns: u64,
    pub label: u64,
}

pub struct CmdState {
    pub inner: Mutex<CmdInner>,
}

impl CmdInner {
    pub fn ensure_cmd(&mut self) -> Result<u64, String> {
        if self.cur_cmd != 0 {
            return Ok(self.cur_cmd);
        }
        if self.pool == 0 {
            self.pool = gpu::take_pool()?;
        }
        let cmd = gpu::begin_cmd(self.pool)?;
        gpu::barrier_all(cmd);
        self.cur_cmd = cmd;
        Ok(cmd)
    }

    pub fn flush_batch(&mut self, signals: Vec<SemOp>) -> Result<(), String> {
        let mut cmds = Vec::new();
        if self.cur_cmd != 0 {
            gpu::end_cmd(self.cur_cmd)?;
            cmds.push(self.cur_cmd);
            self.cur_cmd = 0;
        }
        let waits = std::mem::take(&mut self.pending_waits);
        if !cmds.is_empty() || !waits.is_empty() || !signals.is_empty() {
            self.batches.push(CmdBatch {
                cmd: cmds.first().copied().unwrap_or(0),
                waits,
                signals,
            });
        }
        Ok(())
    }

    pub fn keep(&mut self, id: u64) {
        if id != 0 {
            rt::retain(id);
            self.keep_objs.push(id);
        }
    }

    /// The GPU will have written to texture `id`. A view's pixels are its parent's, and the
    /// parent is what knows the IOSurface they must reach.
    pub fn mark_written(&mut self, id: u64) {
        let id = obj::root_texture(id);
        if id != 0 && !self.written_textures.contains(&id) {
            self.keep(id);
            self.written_textures.push(id);
        }
    }
}

impl Drop for CmdState {
    fn drop(&mut self) {
        let mut g = lock(&self.inner);
        if g.label != 0 {
            rt::release(g.label);
            g.label = 0;
        }
        if g.pool != 0 {
            // Only recycle if not handed off to completion thread.
            let pool = std::mem::replace(&mut g.pool, 0);
            if super::vk::gpu().is_some() {
                gpu::give_pool(pool);
            }
        }
        let ring = std::mem::replace(&mut g.ring, gpu::Ring::new());
        if super::vk::gpu().is_some() {
            ring.recycle();
        }
        for id in g.keep_objs.drain(..) {
            rt::release(id);
        }
    }
}

// ---- Render Encoder ----

pub struct StageBindings {
    table: ArgTable,
    /// Raw VkBuffer + offset per vertex buffer slot (for `vkCmdBindVertexBuffers`).
    vk_bufs: [(u64, u64); MAX_BUFFERS],
}

impl Default for StageBindings {
    fn default() -> Self {
        Self {
            table: ArgTable::default(),
            vk_bufs: [(0, 0); MAX_BUFFERS],
        }
    }
}

pub struct RenderEncState {
    pub cmd_id: u64,
    pub inner: Mutex<RenderEncInner>,
}

pub struct RenderEncInner {
    pub ended: bool,
    pub width: u32,
    pub height: u32,
    pub pipe: Option<Arc<RenderPipeline>>,
    pub bound_vk_pipe: u64,
    pub vs: StageBindings,
    pub fs: StageBindings,
    pub viewport: MtlViewport,
    pub scissor: MtlScissorRect,
    pub cull_mode: u32,
    pub front_face: u32,
    pub depth_bias: (f32, f32, f32),
    pub blend_color: [f32; 4],
    pub stencil_ref_front: u32,
    pub stencil_ref_back: u32,
    pub ds: Option<Arc<DepthStencilState>>,
    pub label: u64,
}

// ---- Compute Encoder ----

pub struct ComputeEncState {
    pub cmd_id: u64,
    pub inner: Mutex<ComputeEncInner>,
}

pub struct ComputeEncInner {
    pub ended: bool,
    pub pipe: Option<Arc<ComputePipeline>>,
    pub binds: StageBindings,
    pub tg_mem_bytes: [u64; 32],
    pub label: u64,
}

// ---- Blit Encoder ----

pub struct BlitEncState {
    pub cmd_id: u64,
    pub inner: Mutex<BlitEncInner>,
}

pub struct BlitEncInner {
    pub ended: bool,
    pub label: u64,
}

// ---- Registration ----

pub fn register() {
    reg_queue();
    reg_cmd();
    reg_render_enc();
    reg_compute_enc();
    reg_blit_enc();
}

fn reg_queue() {
    let c = rt::class("MTLCommandQueue");
    rt::m(c, "device", obj::ret_dev as *const (), "@@:");
    rt::m(c, "label", queue_label as *const (), "@@:");
    rt::m(c, "setLabel:", queue_set_label as *const (), "v@:@");
    rt::m(c, "commandBuffer", queue_cmd as *const (), "@@:");
    rt::m(c, "commandBufferWithUnretainedReferences", queue_cmd as *const (), "@@:");
    rt::m(c, "commandBufferWithDescriptor:", queue_cmd_desc as *const (), "@@:@");
    rt::m(c, "insertDebugCaptureBoundary", noop0 as *const (), "v@:");
    rt::m(c, "addResidencySet:", noop1 as *const (), "v@:@");
    rt::m(c, "removeResidencySet:", noop1 as *const (), "v@:@");
}

fn reg_cmd() {
    let c = rt::class("MTLCommandBuffer");
    rt::m(c, "device", obj::ret_dev as *const (), "@@:");
    rt::m(c, "commandQueue", cmd_queue as *const (), "@@:");
    rt::m(c, "label", cmd_label as *const (), "@@:");
    rt::m(c, "setLabel:", cmd_set_label as *const (), "v@:@");
    rt::m(c, "status", cmd_status as *const (), "Q@:");
    rt::m(c, "error", cmd_error as *const (), "@@:");
    rt::m(c, "retainedReferences", ret_yes as *const (), "B@:");
    rt::m(c, "GPUStartTime", cmd_gpu_start as *const (), "d@:");
    rt::m(c, "GPUEndTime", cmd_gpu_end as *const (), "d@:");
    rt::m(c, "kernelStartTime", cmd_gpu_start as *const (), "d@:");
    rt::m(c, "kernelEndTime", cmd_gpu_end as *const (), "d@:");
    rt::m(c, "enqueue", cmd_enqueue as *const (), "v@:");
    rt::m(c, "commit", cmd_commit as *const (), "v@:");
    rt::m(c, "waitUntilScheduled", cmd_wait_scheduled as *const (), "v@:");
    rt::m(c, "waitUntilCompleted", cmd_wait_completed as *const (), "v@:");
    rt::m(c, "addScheduledHandler:", cmd_add_sched as *const (), "v@:@?");
    rt::m(c, "addCompletedHandler:", cmd_add_comp as *const (), "v@:@?");
    rt::m(c, "presentDrawable:", cmd_present as *const (), "v@:@");
    rt::m(c, "presentDrawable:atTime:", cmd_present_time as *const (), "v@:@d");
    rt::m(c, "presentDrawable:afterMinimumDuration:", cmd_present_time as *const (), "v@:@d");
    rt::m(c, "encodeSignalEvent:value:", cmd_signal_event as *const (), "v@:@Q");
    rt::m(c, "encodeWaitForEvent:value:", cmd_wait_event as *const (), "v@:@Q");
    rt::m(c, "renderCommandEncoderWithDescriptor:", cmd_render_enc as *const (), "@@:@");
    rt::m(c, "computeCommandEncoder", cmd_compute_enc as *const (), "@@:");
    rt::m(c, "computeCommandEncoderWithDispatchType:", cmd_compute_enc_arg as *const (), "@@:Q");
    rt::m(c, "computeCommandEncoderWithDescriptor:", cmd_compute_enc_arg as *const (), "@@:@");
    rt::m(c, "blitCommandEncoder", cmd_blit_enc as *const (), "@@:");
    rt::m(c, "blitCommandEncoderWithDescriptor:", cmd_blit_enc_arg as *const (), "@@:@");
    rt::m(c, "pushDebugGroup:", noop1 as *const (), "v@:@");
    rt::m(c, "popDebugGroup", noop0 as *const (), "v@:");
    rt::m(c, "useResidencySet:", noop1 as *const (), "v@:@");
}

fn reg_render_enc() {
    let c = rt::class("MTLRenderCommandEncoder");
    rt::m(c, "device", obj::ret_dev as *const (), "@@:");
    rt::m(c, "label", renc_label as *const (), "@@:");
    rt::m(c, "setLabel:", renc_set_label as *const (), "v@:@");
    rt::m(c, "setRenderPipelineState:", renc_set_pipe as *const (), "v@:@");
    rt::m(c, "setViewport:", renc_set_vp as *const (), "v@:{MTLViewport=dddddd}");
    rt::m(c, "setViewports:count:", renc_set_vps as *const (), "v@:^{MTLViewport=dddddd}Q");
    rt::m(c, "setScissorRect:", renc_set_scissor as *const (), "v@:{MTLScissorRect=QQQQ}");
    rt::m(c, "setScissorRects:count:", renc_set_scissors as *const (), "v@:^{MTLScissorRect=QQQQ}Q");
    rt::m(c, "setCullMode:", renc_set_cull as *const (), "v@:Q");
    rt::m(c, "setFrontFacingWinding:", renc_set_winding as *const (), "v@:Q");
    rt::m(c, "setTriangleFillMode:", noop1 as *const (), "v@:Q");
    rt::m(c, "setDepthClipMode:", noop1 as *const (), "v@:Q");
    rt::m(c, "setDepthStencilState:", renc_set_ds as *const (), "v@:@");
    rt::m(c, "setDepthBias:slopeScale:clamp:", renc_set_depth_bias as *const (), "v@:fff");
    rt::m(c, "setStencilReferenceValue:", renc_set_stencil_ref as *const (), "v@:I");
    rt::m(c, "setStencilFrontReferenceValue:backReferenceValue:", renc_set_stencil_ref2 as *const (), "v@:II");
    rt::m(c, "setBlendColorRed:green:blue:alpha:", renc_set_blend_color as *const (), "v@:ffff");
    rt::m(c, "setVisibilityResultMode:offset:", noop2 as *const (), "v@:QQ");
    rt::m(c, "setVertexBuffer:offset:atIndex:", renc_vbuf as *const (), "v@:@QQ");
    rt::m(c, "setVertexBufferOffset:atIndex:", renc_vbuf_off as *const (), "v@:QQ");
    rt::m(c, "setVertexBuffers:offsets:withRange:", renc_vbufs as *const (), "v@:^@^Q{_NSRange=QQ}");
    rt::m(c, "setVertexBytes:length:atIndex:", renc_vbytes as *const (), "v@:^vQQ");
    rt::m(c, "setVertexTexture:atIndex:", renc_vtex as *const (), "v@:@Q");
    rt::m(c, "setVertexTextures:withRange:", renc_vtexs as *const (), "v@:^@{_NSRange=QQ}");
    rt::m(c, "setVertexSamplerState:atIndex:", renc_vsamp as *const (), "v@:@Q");
    rt::m(c, "setVertexSamplerStates:withRange:", renc_vsamps as *const (), "v@:^@{_NSRange=QQ}");
    rt::m(c, "setVertexSamplerState:lodMinClamp:lodMaxClamp:atIndex:", renc_vsamp_lod as *const (), "v@:@ffQ");
    rt::m(c, "setFragmentBuffer:offset:atIndex:", renc_fbuf as *const (), "v@:@QQ");
    rt::m(c, "setFragmentBufferOffset:atIndex:", renc_fbuf_off as *const (), "v@:QQ");
    rt::m(c, "setFragmentBuffers:offsets:withRange:", renc_fbufs as *const (), "v@:^@^Q{_NSRange=QQ}");
    rt::m(c, "setFragmentBytes:length:atIndex:", renc_fbytes as *const (), "v@:^vQQ");
    rt::m(c, "setFragmentTexture:atIndex:", renc_ftex as *const (), "v@:@Q");
    rt::m(c, "setFragmentTextures:withRange:", renc_ftexs as *const (), "v@:^@{_NSRange=QQ}");
    rt::m(c, "setFragmentSamplerState:atIndex:", renc_fsamp as *const (), "v@:@Q");
    rt::m(c, "setFragmentSamplerStates:withRange:", renc_fsamps as *const (), "v@:^@{_NSRange=QQ}");
    rt::m(c, "setFragmentSamplerState:lodMinClamp:lodMaxClamp:atIndex:", renc_fsamp_lod as *const (), "v@:@ffQ");
    rt::m(c, "drawPrimitives:vertexStart:vertexCount:", renc_draw as *const (), "v@:QQQ");
    rt::m(c, "drawPrimitives:vertexStart:vertexCount:instanceCount:", renc_draw_inst as *const (), "v@:QQQQ");
    rt::m(c, "drawPrimitives:vertexStart:vertexCount:instanceCount:baseInstance:", renc_draw_inst_base as *const (), "v@:QQQQQ");
    rt::m(c, "drawPrimitives:indirectBuffer:indirectBufferOffset:", renc_draw_indirect as *const (), "v@:Q@Q");
    rt::m(c, "drawIndexedPrimitives:indexCount:indexType:indexBuffer:indexBufferOffset:", renc_draw_idx as *const (), "v@:QQQ@Q");
    rt::m(c, "drawIndexedPrimitives:indexCount:indexType:indexBuffer:indexBufferOffset:instanceCount:", renc_draw_idx_inst as *const (), "v@:QQQ@QQ");
    rt::m(c, "drawIndexedPrimitives:indexCount:indexType:indexBuffer:indexBufferOffset:instanceCount:baseVertex:baseInstance:", renc_draw_idx_base as *const (), "v@:QQQ@QQqQ");
    rt::m(c, "drawIndexedPrimitives:indexType:indexBuffer:indexBufferOffset:indirectBuffer:indirectBufferOffset:", renc_draw_idx_indirect as *const (), "v@:QQ@Q@Q");
    rt::m(c, "updateFence:afterStages:", renc_barrier as *const (), "v@:@Q");
    rt::m(c, "waitForFence:beforeStages:", renc_barrier as *const (), "v@:@Q");
    rt::m(c, "memoryBarrierWithScope:afterStages:beforeStages:", renc_barrier3 as *const (), "v@:QQQ");
    rt::m(c, "memoryBarrierWithResources:count:afterStages:beforeStages:", renc_barrier4 as *const (), "v@:^@QQQ");
    rt::m(c, "useResource:usage:", noop2 as *const (), "v@:@Q");
    rt::m(c, "useResource:usage:stages:", noop3 as *const (), "v@:@QQ");
    rt::m(c, "useResources:count:usage:", noop3 as *const (), "v@:^@QQ");
    rt::m(c, "useResources:count:usage:stages:", noop4 as *const (), "v@:^@QQQ");
    rt::m(c, "useHeap:", noop1 as *const (), "v@:@");
    rt::m(c, "useHeap:stages:", noop2 as *const (), "v@:@Q");
    rt::m(c, "pushDebugGroup:", noop1 as *const (), "v@:@");
    rt::m(c, "popDebugGroup", noop0 as *const (), "v@:");
    rt::m(c, "insertDebugSignpost:", noop1 as *const (), "v@:@");
    rt::m(c, "endEncoding", renc_end as *const (), "v@:");
}

fn reg_compute_enc() {
    let c = rt::class("MTLComputeCommandEncoder");
    rt::m(c, "device", obj::ret_dev as *const (), "@@:");
    rt::m(c, "label", cenc_label as *const (), "@@:");
    rt::m(c, "setLabel:", cenc_set_label as *const (), "v@:@");
    rt::m(c, "setComputePipelineState:", cenc_set_pipe as *const (), "v@:@");
    rt::m(c, "setBuffer:offset:atIndex:", cenc_buf as *const (), "v@:@QQ");
    rt::m(c, "setBufferOffset:atIndex:", cenc_buf_off as *const (), "v@:QQ");
    rt::m(c, "setBuffers:offsets:withRange:", cenc_bufs as *const (), "v@:^@^Q{_NSRange=QQ}");
    rt::m(c, "setBytes:length:atIndex:", cenc_bytes as *const (), "v@:^vQQ");
    rt::m(c, "setTexture:atIndex:", cenc_tex as *const (), "v@:@Q");
    rt::m(c, "setTextures:withRange:", cenc_texs as *const (), "v@:^@{_NSRange=QQ}");
    rt::m(c, "setSamplerState:atIndex:", cenc_samp as *const (), "v@:@Q");
    rt::m(c, "setSamplerStates:withRange:", cenc_samps as *const (), "v@:^@{_NSRange=QQ}");
    rt::m(c, "setSamplerState:lodMinClamp:lodMaxClamp:atIndex:", cenc_samp_lod as *const (), "v@:@ffQ");
    rt::m(c, "setThreadgroupMemoryLength:atIndex:", cenc_tg_mem as *const (), "v@:QQ");
    rt::m(c, "dispatchThreadgroups:threadsPerThreadgroup:", cenc_dispatch_groups as *const (), "v@:{MTLSize=QQQ}{MTLSize=QQQ}");
    rt::m(c, "dispatchThreads:threadsPerThreadgroup:", cenc_dispatch_threads as *const (), "v@:{MTLSize=QQQ}{MTLSize=QQQ}");
    rt::m(c, "dispatchThreadgroupsWithIndirectBuffer:indirectBufferOffset:threadsPerThreadgroup:", cenc_dispatch_indirect as *const (), "v@:@Q{MTLSize=QQQ}");
    rt::m(c, "memoryBarrierWithScope:", cenc_barrier as *const (), "v@:Q");
    rt::m(c, "memoryBarrierWithResources:count:", cenc_barrier2 as *const (), "v@:^@Q");
    rt::m(c, "updateFence:", cenc_barrier as *const (), "v@:@");
    rt::m(c, "waitForFence:", cenc_barrier as *const (), "v@:@");
    rt::m(c, "useResource:usage:", noop2 as *const (), "v@:@Q");
    rt::m(c, "useResources:count:usage:", noop3 as *const (), "v@:^@QQ");
    rt::m(c, "useHeap:", noop1 as *const (), "v@:@");
    rt::m(c, "pushDebugGroup:", noop1 as *const (), "v@:@");
    rt::m(c, "popDebugGroup", noop0 as *const (), "v@:");
    rt::m(c, "insertDebugSignpost:", noop1 as *const (), "v@:@");
    rt::m(c, "endEncoding", cenc_end as *const (), "v@:");
}

fn reg_blit_enc() {
    let c = rt::class("MTLBlitCommandEncoder");
    rt::m(c, "device", obj::ret_dev as *const (), "@@:");
    rt::m(c, "label", benc_label as *const (), "@@:");
    rt::m(c, "setLabel:", benc_set_label as *const (), "v@:@");
    rt::m(c, "copyFromBuffer:sourceOffset:toBuffer:destinationOffset:size:", benc_copy_buf as *const (), "v@:@Q@QQ");
    rt::m(c, "fillBuffer:range:value:", benc_fill_buf as *const (), "v@:@{_NSRange=QQ}C");
    rt::m(c, "copyFromBuffer:sourceOffset:sourceBytesPerRow:sourceBytesPerImage:sourceSize:toTexture:destinationSlice:destinationLevel:destinationOrigin:", benc_copy_b2t as *const (), "v@:@QQQ{MTLSize=QQQ}@QQ{MTLOrigin=QQQ}");
    rt::m(c, "copyFromBuffer:sourceOffset:sourceBytesPerRow:sourceBytesPerImage:sourceSize:toTexture:destinationSlice:destinationLevel:destinationOrigin:options:", benc_copy_b2t_opt as *const (), "v@:@QQQ{MTLSize=QQQ}@QQ{MTLOrigin=QQQ}Q");
    rt::m(c, "copyFromTexture:sourceSlice:sourceLevel:sourceOrigin:sourceSize:toBuffer:destinationOffset:destinationBytesPerRow:destinationBytesPerImage:", benc_copy_t2b as *const (), "v@:@QQ{MTLOrigin=QQQ}{MTLSize=QQQ}@QQQ");
    rt::m(c, "copyFromTexture:sourceSlice:sourceLevel:sourceOrigin:sourceSize:toBuffer:destinationOffset:destinationBytesPerRow:destinationBytesPerImage:options:", benc_copy_t2b_opt as *const (), "v@:@QQ{MTLOrigin=QQQ}{MTLSize=QQQ}@QQQQ");
    rt::m(c, "copyFromTexture:sourceSlice:sourceLevel:sourceOrigin:sourceSize:toTexture:destinationSlice:destinationLevel:destinationOrigin:", benc_copy_t2t as *const (), "v@:@QQ{MTLOrigin=QQQ}{MTLSize=QQQ}@QQ{MTLOrigin=QQQ}");
    rt::m(c, "copyFromTexture:sourceSlice:sourceLevel:toTexture:destinationSlice:destinationLevel:sliceCount:levelCount:", benc_copy_t2t_sl as *const (), "v@:@QQ@QQQQ");
    rt::m(c, "copyFromTexture:toTexture:", benc_copy_t2t_whole as *const (), "v@:@@");
    rt::m(c, "generateMipmapsForTexture:", benc_gen_mips as *const (), "v@:@");
    rt::m(c, "synchronizeResource:", benc_sync as *const (), "v@:@");
    rt::m(c, "synchronizeTexture:slice:level:", benc_sync3 as *const (), "v@:@QQ");
    rt::m(c, "optimizeContentsForGPUAccess:", benc_sync as *const (), "v@:@");
    rt::m(c, "optimizeContentsForGPUAccess:slice:level:", benc_sync3 as *const (), "v@:@QQ");
    rt::m(c, "optimizeContentsForCPUAccess:", benc_sync as *const (), "v@:@");
    rt::m(c, "optimizeContentsForCPUAccess:slice:level:", benc_sync3 as *const (), "v@:@QQ");
    rt::m(c, "updateFence:", benc_sync as *const (), "v@:@");
    rt::m(c, "waitForFence:", benc_sync as *const (), "v@:@");
    rt::m(c, "pushDebugGroup:", noop1 as *const (), "v@:@");
    rt::m(c, "popDebugGroup", noop0 as *const (), "v@:");
    rt::m(c, "endEncoding", benc_end as *const (), "v@:");
}

unsafe extern "C" fn noop0(_: u64, _: u64) {}
unsafe extern "C" fn noop1(_: u64, _: u64, _: u64) {}
unsafe extern "C" fn noop2(_: u64, _: u64, _: u64, _: u64) {}
unsafe extern "C" fn noop3(_: u64, _: u64, _: u64, _: u64, _: u64) {}
unsafe extern "C" fn noop4(_: u64, _: u64, _: u64, _: u64, _: u64, _: u64) {}
unsafe extern "C" fn ret_yes(_: u64, _: u64) -> u8 { 1 }

// ---- Queue IMPs ----

pub fn make_queue() -> u64 {
    let id = rt::fresh("MTLCommandQueue");
    rt::put(id, QueueState { label: Mutex::new(0) });
    id
}

unsafe extern "C" fn queue_label(this: u64, _: u64) -> u64 {
    rt::get::<QueueState>(this).map(|q| *lock(&q.label)).unwrap_or(0)
}
unsafe extern "C" fn queue_set_label(this: u64, _: u64, l: u64) {
    if let Some(q) = rt::get::<QueueState>(this) {
        let mut g = lock(&q.label);
        let old = *g;
        *g = rt::copy_obj(l);
        rt::release(old);
    }
}
unsafe extern "C" fn queue_cmd(this: u64, _: u64) -> u64 {
    let id = rt::fresh("MTLCommandBuffer");
    rt::put(id, CmdState {
        inner: Mutex::new(CmdInner {
            pool: 0,
            cur_cmd: 0,
            batches: Vec::new(),
            pending_waits: Vec::new(),
            ring: gpu::Ring::new(),
            keep_objs: vec![rt::retain(this)],
            written_textures: Vec::new(),
            present_drawables: Vec::new(),
            scheduled_handlers: Vec::new(),
            completed_handlers: Vec::new(),
            status: 0,
            timeline_val: 0,
            error_msg: String::new(),
            gpu_start_ns: 0,
            gpu_end_ns: 0,
            label: 0,
        }),
    });
    rt::autorelease(id)
}
unsafe extern "C" fn queue_cmd_desc(this: u64, sel: u64, _desc: u64) -> u64 {
    queue_cmd(this, sel)
}

// ---- CommandBuffer IMPs ----

unsafe extern "C" fn cmd_queue(this: u64, _: u64) -> u64 {
    rt::get::<CmdState>(this).and_then(|c| lock(&c.inner).keep_objs.first().copied()).unwrap_or(0)
}
unsafe extern "C" fn cmd_label(this: u64, _: u64) -> u64 {
    rt::get::<CmdState>(this).map(|c| lock(&c.inner).label).unwrap_or(0)
}
unsafe extern "C" fn cmd_set_label(this: u64, _: u64, l: u64) {
    if let Some(c) = rt::get::<CmdState>(this) {
        let mut g = lock(&c.inner);
        let old = g.label;
        g.label = rt::copy_obj(l);
        rt::release(old);
    }
}
unsafe extern "C" fn cmd_status(this: u64, _: u64) -> u64 {
    let Some(c) = rt::get::<CmdState>(this) else { return 0 };
    let mut g = lock(&c.inner);
    if g.status == 3 && g.timeline_val > 0 && super::vk::gpu().is_some() {
        if gpu::timeline().completed() >= g.timeline_val {
            g.status = 4;
            if g.gpu_end_ns == 0 {
                g.gpu_end_ns = gpu::now_ns();
            }
        }
    }
    g.status
}
unsafe extern "C" fn cmd_error(this: u64, _: u64) -> u64 {
    let Some(c) = rt::get::<CmdState>(this) else { return 0 };
    let msg = lock(&c.inner).error_msg.clone();
    if msg.is_empty() { 0 } else { rt::make_error("MTLCommandBufferErrorDomain", 1, &msg) }
}
unsafe extern "C" fn cmd_gpu_start(this: u64, _: u64) -> f64 {
    rt::get::<CmdState>(this).map(|c| lock(&c.inner).gpu_start_ns as f64 / 1e9).unwrap_or(0.0)
}
unsafe extern "C" fn cmd_gpu_end(this: u64, _: u64) -> f64 {
    rt::get::<CmdState>(this).map(|c| lock(&c.inner).gpu_end_ns as f64 / 1e9).unwrap_or(0.0)
}
unsafe extern "C" fn cmd_enqueue(this: u64, _: u64) {
    if let Some(c) = rt::get::<CmdState>(this) {
        let mut g = lock(&c.inner);
        if g.status == 0 {
            g.status = 1;
        }
    }
}
unsafe extern "C" fn cmd_add_sched(this: u64, _: u64, blk: u64) {
    if let (Some(c), Some(b)) = (rt::get::<CmdState>(this), Block::new(blk)) {
        lock(&c.inner).scheduled_handlers.push(b);
    }
}
unsafe extern "C" fn cmd_add_comp(this: u64, _: u64, blk: u64) {
    if let (Some(c), Some(b)) = (rt::get::<CmdState>(this), Block::new(blk)) {
        lock(&c.inner).completed_handlers.push(b);
    }
}
unsafe extern "C" fn cmd_present(this: u64, _: u64, drawable: u64) {
    if drawable == 0 {
        return;
    }
    if let Some(c) = rt::get::<CmdState>(this) {
        let mut g = lock(&c.inner);
        g.keep(drawable);
        g.present_drawables.push(drawable);
    }
}
unsafe extern "C" fn cmd_present_time(this: u64, sel: u64, drawable: u64, _t: f64) {
    cmd_present(this, sel, drawable);
}
unsafe extern "C" fn cmd_signal_event(this: u64, _: u64, ev: u64, val: u64) {
    let Some(c) = rt::get::<CmdState>(this) else { return };
    let Some(e) = rt::get::<EventState>(ev) else { return };
    let mut g = lock(&c.inner);
    g.keep(ev);
    if e.sem != 0 {
        let _ = g.flush_batch(vec![SemOp { sem: e.sem, value: val }]);
    }
}
unsafe extern "C" fn cmd_wait_event(this: u64, _: u64, ev: u64, val: u64) {
    let Some(c) = rt::get::<CmdState>(this) else { return };
    let Some(e) = rt::get::<EventState>(ev) else { return };
    let mut g = lock(&c.inner);
    g.keep(ev);
    if e.sem != 0 {
        let _ = g.flush_batch(Vec::new());
        g.pending_waits.push(SemOp { sem: e.sem, value: val });
    }
}

unsafe extern "C" fn cmd_commit(this: u64, _: u64) {
    let Some(c) = rt::get::<CmdState>(this) else { return };
    let (batches, sched, comp, drawables, pool, ring, keep_objs, written_texs) = {
        let mut g = lock(&c.inner);
        if g.status >= 2 {
            return;
        }
        g.status = 2;
        g.gpu_start_ns = gpu::now_ns();
        if super::vk::gpu().is_some() {
            if g.cur_cmd != 0 {
                gpu::memory_barrier(g.cur_cmd, gpu::ST_ALL, gpu::AC_WRITE, gpu::ST_HOST | gpu::ST_ALL, gpu::AC_READ | gpu::AC_WRITE | 0x2000);
            }
            if let Err(e) = g.flush_batch(Vec::new()) {
                g.error_msg = e;
                g.status = 5;
                return;
            }
        }
        let b = std::mem::take(&mut g.batches);
        let s = std::mem::take(&mut g.scheduled_handlers);
        let co = std::mem::take(&mut g.completed_handlers);
        let d = std::mem::take(&mut g.present_drawables);
        let p = std::mem::replace(&mut g.pool, 0);
        let r = std::mem::replace(&mut g.ring, gpu::Ring::new());
        let k = std::mem::take(&mut g.keep_objs);
        let wt = std::mem::take(&mut g.written_textures);
        (b, s, co, d, p, r, k, wt)
    };

    if super::vk::gpu().is_none() {
        {
            let mut g = lock(&c.inner);
            g.status = 4;
            g.gpu_end_ns = gpu::now_ns();
        }
        for h in sched { h.call(&[this]); }
        for h in comp { h.call(&[this]); }
        for id in keep_objs { rt::release(id); }
        return;
    }

    let vk_batches: Vec<(Vec<u64>, Vec<SemOp>, Vec<SemOp>)> = batches
        .into_iter()
        .map(|b| (if b.cmd != 0 { vec![b.cmd] } else { Vec::new() }, b.waits, b.signals))
        .collect();

    let trace_mtl = std::env::var_os("OBUNTU_MAC_MTL").is_some();
    let n_batches = vk_batches.len();
    crate::telemetry::inc_mtl_commit();
    let submit_res = gpu::submit_timeline(vk_batches);
    if trace_mtl {
        eprintln!("obuntu-mac mtl: cb_commit batches={n_batches} drawables={} keep={} res={submit_res:?}", drawables.len(), keep_objs.len());
    }
    match submit_res {
        Ok(val) => {
            // Mark every IOSurface written by this command buffer dirty immediately
            // upon GPU submission (not delayed until on_complete!). Because Vulkan
            // executes readback on the same FIFO queue, an immediate [CATransaction commit]
            // sees dirty==true and reads back the exact newly rendered frame instead of
            // flashing stale/zeroed IOSurface bytes before on_complete fires.
            for &id in &written_texs {
                if let Some(ts) = rt::get::<TextureState>(id) {
                    if ts.iosurface != 0 {
                        obj::mark_iosurface_dirty(ts.iosurface, id);
                    }
                }
            }
            {
                let mut g = lock(&c.inner);
                g.timeline_val = val;
                g.status = 3; // Scheduled
            }
            for h in sched {
                h.call(&[this]);
            }
            let c_arc = c.clone();
            let this_ret = rt::retain(this);
            gpu::timeline().on_complete(val, Box::new(move || {
                // Sync presented CAMetalDrawables; tile IOSurfaces are already marked
                // dirty on submit and synced atomically on [CATransaction commit].
                let mut synced_any = false;
                let mut flush_needed = false;
                let mut synced_tex = Vec::new();
                for d in &drawables {
                    if let Some(tex) = crate::frameworks::quartzcore::drawable_texture(*d) {
                        if !synced_tex.contains(&tex) {
                            obj::sync_texture_to_iosurface(tex);
                            crate::telemetry::inc_iosurface_sync();
                            synced_tex.push(tex);
                            synced_any = true;
                            flush_needed = true;
                        }
                    }
                }
                if !crate::frameworks::quartzcore::has_seen_transaction_commit() {
                    for &id in &written_texs {
                        if !synced_tex.contains(&id) {
                            if let Some(ts) = rt::get::<TextureState>(id) {
                                if ts.iosurface != 0 && crate::frameworks::quartzcore::is_attached_iosurface(ts.iosurface) {
                                    synced_tex.push(id);
                                    synced_any = true;
                                    flush_needed = true;
                                }
                            }
                        }
                    }
                }
                // Another process may read a shared surface as soon as it hears that this is done
                // (an encoder taking camera frames), so its memory has to be up to date by then.
                let shared: Vec<u64> = written_texs
                    .iter()
                    .filter_map(|id| rt::get::<TextureState>(*id).map(|t| t.iosurface))
                    .filter(|s| *s != 0 && crate::frameworks::iokit::is_shared_surface(*s as _))
                    .collect();
                obj::flush_dirty_iosurfaces_batch(&shared);
                if trace_mtl {
                    eprintln!("obuntu-mac mtl: cb_complete val={val} synced_any={synced_any} flush={flush_needed} synced_tex={}", synced_tex.len());
                }
                {
                    let mut g = lock(&c_arc.inner);
                    g.status = 4;
                    g.gpu_end_ns = gpu::now_ns();
                }
                if pool != 0 {
                    gpu::give_pool(pool);
                }
                ring.recycle();
                for h in comp {
                    h.call(&[this_ret]);
                }
                if flush_needed {
                    crate::frameworks::quartzcore::flush_ca_contexts();
                }
                for id in keep_objs {
                    rt::release(id);
                }
                rt::release(this_ret);
            }));
        }
        Err(e) => {
            {
                let mut g = lock(&c.inner);
                g.error_msg = e;
                g.status = 5;
                g.gpu_end_ns = gpu::now_ns();
            }
            if pool != 0 {
                gpu::give_pool(pool);
            }
            ring.recycle();
            for h in sched { h.call(&[this]); }
            for h in comp { h.call(&[this]); }
            for id in keep_objs { rt::release(id); }
        }
    }
}

unsafe extern "C" fn cmd_wait_scheduled(this: u64, sel: u64) {
    let Some(c) = rt::get::<CmdState>(this) else { return };
    if lock(&c.inner).status < 2 {
        cmd_commit(this, sel);
    }
}

unsafe extern "C" fn cmd_wait_completed(this: u64, sel: u64) {
    let Some(c) = rt::get::<CmdState>(this) else { return };
    if lock(&c.inner).status < 2 {
        cmd_commit(this, sel);
    }
    let val = lock(&c.inner).timeline_val;
    if val > 0 && super::vk::gpu().is_some() {
        gpu::semaphore_wait(gpu::timeline().sem, val, u64::MAX);
        // Wait briefly for completion callbacks & drawable sync if needed.
        let mut spins = 0;
        while lock(&c.inner).status == 3 && spins < 200 {
            std::thread::sleep(std::time::Duration::from_millis(1));
            spins += 1;
        }
        let mut g = lock(&c.inner);
        if g.status == 3 {
            g.status = 4;
            g.gpu_end_ns = gpu::now_ns();
        }
    }
}

// ---- Encoder creation ----

fn mtl_load_op(op: u64) -> u32 {
    match op {
        0 => 2, // DontCare
        1 => 0, // Load
        2 => 1, // Clear
        _ => 0,
    }
}
fn mtl_store_op(op: u64) -> u32 {
    match op {
        0 => 1, // DontCare
        1 => 0, // Store
        2 => 1, // MultisampleResolve (resolve handled via resolveMode)
        3 => 0, // StoreAndMultisampleResolve
        _ => 0,
    }
}

unsafe extern "C" fn cmd_render_enc(this: u64, _: u64, desc: u64) -> u64 {
    let id = rt::fresh("MTLRenderCommandEncoder");
    let mut width = 1u32;
    let mut height = 1u32;
    if let (Some(c), Some(gpu_dev)) = (rt::get::<CmdState>(this), super::vk::gpu()) {
        let mut g = lock(&c.inner);
        if let Ok(cmd) = g.ensure_cmd() {
            #[repr(C)]
            #[derive(Clone, Copy)]
            struct Att {
                st: u32, pad: u32, next: u64,
                view: u64, layout: u32, res_mode: u32,
                res_view: u64, res_layout: u32, load: u32, store: u32,
                clear: [u32; 4], pad2: u32,
            }
            let mut color_atts: Vec<Att> = Vec::new();
            let colors_arr = rt::obj(desc, "colorAttachments");
            let nc = rt::elem_count(colors_arr).min(8);
            for i in 0..nc {
                let a = rt::elem_if(colors_arr, i);
                if a == 0 {
                    continue;
                }
                let tex_id = rt::obj(a, "texture");
                if tex_id == 0 {
                    color_atts.push(Att {
                        st: 1000044001, pad: 0, next: 0, view: 0, layout: 0, res_mode: 0,
                        res_view: 0, res_layout: 0, load: 2, store: 1, clear: [0; 4], pad2: 0,
                    });
                    continue;
                }
                let Some(ts) = rt::get::<TextureState>(tex_id) else { continue };
                g.keep(tex_id);
                g.mark_written(tex_id);
                ts.ensure_general(cmd);
                let mip = rt::u(a, "level") as u32;
                let w = (ts.width >> mip).max(1);
                let h = (ts.height >> mip).max(1);
                if width == 1 && height == 1 {
                    width = w;
                    height = h;
                }
                let res_id = rt::obj(a, "resolveTexture");
                let (res_mode, res_view) = if let Some(rs) = rt::get::<TextureState>(res_id) {
                    g.keep(res_id);
                    g.mark_written(res_id);
                    rs.ensure_general(cmd);
                    (1u32, rs.view_sampled) // AVERAGE
                } else {
                    (0u32, 0u64)
                };
                let tex_id2 = rt::obj(a, "texture");
                let cc = obj::get_clear_color(a, tex_id2);
                let clear = [
                    (cc.r as f32).to_bits(),
                    (cc.g as f32).to_bits(),
                    (cc.b as f32).to_bits(),
                    (cc.a as f32).to_bits(),
                ];
                let load_act = rt::u(a, "loadAction");
                let store_act = rt::u(a, "storeAction");
                let view = ts.attachment_view(mip, rt::u(a, "slice") as u32);
                color_atts.push(Att {
                    st: 1000044001, pad: 0, next: 0,
                    view, layout: 1, // GENERAL
                    res_mode, res_view, res_layout: if res_view != 0 { 1 } else { 0 },
                    load: mtl_load_op(load_act),
                    store: mtl_store_op(store_act),
                    clear, pad2: 0,
                });
            }
            // Depth attachment
            let mut depth_att: Option<Att> = None;
            let da = rt::obj(desc, "depthAttachment");
            if da != 0 {
                let dtex = rt::obj(da, "texture");
                if let Some(ts) = rt::get::<TextureState>(dtex) {
                    g.keep(dtex);
                    ts.ensure_general(cmd);
                    if width == 1 && height == 1 {
                        width = ts.width.max(1);
                        height = ts.height.max(1);
                    }
                    let cd = rt::f64v(da, "clearDepth") as f32;
                    let view = ts.attachment_view(rt::u(da, "level") as u32, rt::u(da, "slice") as u32);
                    depth_att = Some(Att {
                        st: 1000044001, pad: 0, next: 0,
                        view, layout: 1, res_mode: 0, res_view: 0, res_layout: 0,
                        load: mtl_load_op(rt::u(da, "loadAction")),
                        store: mtl_store_op(rt::u(da, "storeAction")),
                        clear: [cd.to_bits(), 0, 0, 0], pad2: 0,
                    });
                }
            }
            // Stencil attachment
            let mut stencil_att: Option<Att> = None;
            let sa = rt::obj(desc, "stencilAttachment");
            if sa != 0 {
                let stex = rt::obj(sa, "texture");
                if let Some(ts) = rt::get::<TextureState>(stex) {
                    g.keep(stex);
                    ts.ensure_general(cmd);
                    let cs = rt::u(sa, "clearStencil") as u32;
                    let view = ts.attachment_view(rt::u(sa, "level") as u32, rt::u(sa, "slice") as u32);
                    stencil_att = Some(Att {
                        st: 1000044001, pad: 0, next: 0,
                        view, layout: 1, res_mode: 0, res_view: 0, res_layout: 0,
                        load: mtl_load_op(rt::u(sa, "loadAction")),
                        store: mtl_store_op(rt::u(sa, "storeAction")),
                        clear: [0, cs, 0, 0], pad2: 0,
                    });
                }
            }

            let rw = (rt::u(desc, "renderTargetWidth") as u32).max(width);
            let rh = (rt::u(desc, "renderTargetHeight") as u32).max(height);
            width = rw;
            height = rh;

            #[repr(C)]
            struct RenderingInfo {
                st: u32, pad: u32, next: u64, flags: u32,
                rx: i32, ry: i32, rw: u32, rh: u32,
                layers: u32, view_mask: u32,
                nc: u32, colors: u64, depth: u64, stencil: u64,
            }
            let ri = RenderingInfo {
                st: 1000044000, pad: 0, next: 0, flags: 0,
                rx: 0, ry: 0, rw: width, rh: height,
                layers: (rt::u(desc, "renderTargetArrayLength") as u32).max(1),
                view_mask: 0,
                nc: color_atts.len() as u32,
                colors: if color_atts.is_empty() { 0 } else { color_atts.as_ptr() as u64 },
                depth: depth_att.as_ref().map(|a| a as *const Att as u64).unwrap_or(0),
                stencil: stencil_att.as_ref().map(|a| a as *const Att as u64).unwrap_or(0),
            };
            let begin: unsafe extern "C" fn(u64, *const RenderingInfo) = gpu_dev.f("vkCmdBeginRendering");
            unsafe { begin(cmd, &ri) };

            // Bind the single global bindless descriptor heap for graphics.
            let h = gpu::heap();
            let bind_sets: unsafe extern "C" fn(u64, u32, u64, u32, u32, *const u64, u32, *const u32) = gpu_dev.f("vkCmdBindDescriptorSets");
            unsafe { bind_sets(cmd, 0, h.layout, 0, 1, &h.set, 0, std::ptr::null()) };

            // Set default viewport, scissor & dynamic states matching Metal defaults.
            set_vk_viewport(cmd, MtlViewport { origin_x: 0.0, origin_y: 0.0, width: width as f64, height: height as f64, znear: 0.0, zfar: 1.0 });
            set_vk_scissor(cmd, MtlScissorRect { x: 0, y: 0, width: width as u64, height: height as u64 });
            set_vk_default_dyn_states(cmd);
        }
    }
    rt::put(id, RenderEncState {
        cmd_id: rt::retain(this),
        inner: Mutex::new(RenderEncInner {
            ended: false,
            width,
            height,
            pipe: None,
            bound_vk_pipe: 0,
            vs: StageBindings::default(),
            fs: StageBindings::default(),
            viewport: MtlViewport { origin_x: 0.0, origin_y: 0.0, width: width as f64, height: height as f64, znear: 0.0, zfar: 1.0 },
            scissor: MtlScissorRect { x: 0, y: 0, width: width as u64, height: height as u64 },
            cull_mode: 0,
            front_face: 1,
            depth_bias: (0.0, 0.0, 0.0),
            blend_color: [0.0; 4],
            stencil_ref_front: 0,
            stencil_ref_back: 0,
            ds: None,
            label: 0,
        }),
    });
    rt::autorelease(id)
}

unsafe extern "C" fn cmd_compute_enc(this: u64, _: u64) -> u64 {
    let id = rt::fresh("MTLComputeCommandEncoder");
    rt::put(id, ComputeEncState {
        cmd_id: rt::retain(this),
        inner: Mutex::new(ComputeEncInner {
            ended: false,
            pipe: None,
            binds: StageBindings::default(),
            tg_mem_bytes: [0; 32],
            label: 0,
        }),
    });
    rt::autorelease(id)
}
unsafe extern "C" fn cmd_compute_enc_arg(this: u64, sel: u64, _a: u64) -> u64 {
    cmd_compute_enc(this, sel)
}

unsafe extern "C" fn cmd_blit_enc(this: u64, _: u64) -> u64 {
    let id = rt::fresh("MTLBlitCommandEncoder");
    rt::put(id, BlitEncState {
        cmd_id: rt::retain(this),
        inner: Mutex::new(BlitEncInner { ended: false, label: 0 }),
    });
    rt::autorelease(id)
}
unsafe extern "C" fn cmd_blit_enc_arg(this: u64, sel: u64, _a: u64) -> u64 {
    cmd_blit_enc(this, sel)
}

// ---- Dynamic state helpers ----

fn set_vk_viewport(cmd: u64, vp: MtlViewport) {
    let Some(g) = super::vk::gpu() else { return };
    #[repr(C)]
    struct VkVp { x: f32, y: f32, w: f32, h: f32, min_d: f32, max_d: f32 }
    // Negative height flips Vulkan NDC Y-down to Metal NDC Y-up!
    let v = VkVp {
        x: vp.origin_x as f32,
        y: (vp.origin_y + vp.height) as f32,
        w: vp.width as f32,
        h: -(vp.height as f32),
        min_d: vp.znear as f32,
        max_d: vp.zfar as f32,
    };
    let f: unsafe extern "C" fn(u64, u32, u32, *const VkVp) = g.f("vkCmdSetViewport");
    unsafe { f(cmd, 0, 1, &v) };
}

fn set_vk_scissor(cmd: u64, sc: MtlScissorRect) {
    let Some(g) = super::vk::gpu() else { return };
    #[repr(C)]
    struct VkSc { x: i32, y: i32, w: u32, h: u32 }
    let s = VkSc { x: sc.x as i32, y: sc.y as i32, w: sc.width as u32, h: sc.height as u32 };
    let f: unsafe extern "C" fn(u64, u32, u32, *const VkSc) = g.f("vkCmdSetScissor");
    unsafe { f(cmd, 0, 1, &s) };
}

fn set_vk_default_dyn_states(cmd: u64) {
    let Some(g) = super::vk::gpu() else { return };
    let cull: unsafe extern "C" fn(u64, u32) = g.f("vkCmdSetCullMode");
    let ff: unsafe extern "C" fn(u64, u32) = g.f("vkCmdSetFrontFace");
    let bias: unsafe extern "C" fn(u64, f32, f32, f32) = g.f("vkCmdSetDepthBias");
    let bc: unsafe extern "C" fn(u64, *const [f32; 4]) = g.f("vkCmdSetBlendConstants");
    let dtest: unsafe extern "C" fn(u64, u32) = g.f("vkCmdSetDepthTestEnable");
    let dwrite: unsafe extern "C" fn(u64, u32) = g.f("vkCmdSetDepthWriteEnable");
    let dop: unsafe extern "C" fn(u64, u32) = g.f("vkCmdSetDepthCompareOp");
    let stest: unsafe extern "C" fn(u64, u32) = g.f("vkCmdSetStencilTestEnable");
    let sop: unsafe extern "C" fn(u64, u32, u32, u32, u32, u32) = g.f("vkCmdSetStencilOp");
    let smask: unsafe extern "C" fn(u64, u32, u32) = g.f("vkCmdSetStencilCompareMask");
    let swmask: unsafe extern "C" fn(u64, u32, u32) = g.f("vkCmdSetStencilWriteMask");
    let sref: unsafe extern "C" fn(u64, u32, u32) = g.f("vkCmdSetStencilReference");
    let zeros = [0.0f32; 4];
    unsafe {
        cull(cmd, 0);
        ff(cmd, 1); // Metal default clockwise
        bias(cmd, 0.0, 0.0, 0.0);
        bc(cmd, &zeros);
        dtest(cmd, 0);
        dwrite(cmd, 0);
        dop(cmd, 7); // ALWAYS
        stest(cmd, 0);
        sop(cmd, 3, 0, 0, 0, 7);
        smask(cmd, 3, 0xff);
        swmask(cmd, 3, 0xff);
        sref(cmd, 3, 0);
    }
}

// ---- Render Encoder IMPs ----

fn with_renc_cmd(this: u64, f: impl FnOnce(&mut RenderEncInner, &mut CmdInner, u64)) {
    let Some(re) = rt::get::<RenderEncState>(this) else { return };
    let Some(cs) = rt::get::<CmdState>(re.cmd_id) else { return };
    let mut r = lock(&re.inner);
    if r.ended {
        return;
    }
    let mut c = lock(&cs.inner);
    let cmd = c.cur_cmd;
    if cmd != 0 {
        f(&mut r, &mut c, cmd);
    }
}

unsafe extern "C" fn renc_label(this: u64, _: u64) -> u64 {
    rt::get::<RenderEncState>(this).map(|r| lock(&r.inner).label).unwrap_or(0)
}
unsafe extern "C" fn renc_set_label(this: u64, _: u64, l: u64) {
    if let Some(r) = rt::get::<RenderEncState>(this) {
        let mut g = lock(&r.inner);
        let old = g.label;
        g.label = rt::copy_obj(l);
        rt::release(old);
    }
}
unsafe extern "C" fn renc_set_pipe(this: u64, _: u64, pipe_id: u64) {
    let Some(rp) = rt::get::<RenderPipeline>(pipe_id) else { return };
    with_renc_cmd(this, |r, c, _cmd| {
        c.keep(pipe_id);
        r.pipe = Some(rp);
        r.bound_vk_pipe = 0;
    });
}
unsafe extern "C" fn renc_set_vp(this: u64, _: u64, vp: MtlViewport) {
    with_renc_cmd(this, |r, _, cmd| {
        r.viewport = vp;
        set_vk_viewport(cmd, vp);
    });
}
unsafe extern "C" fn renc_set_vps(this: u64, _: u64, vps: *const MtlViewport, count: u64) {
    if vps.is_null() || count == 0 {
        return;
    }
    let vp = unsafe { *vps };
    with_renc_cmd(this, |r, _, cmd| {
        r.viewport = vp;
        set_vk_viewport(cmd, vp);
    });
}
unsafe extern "C" fn renc_set_scissor(this: u64, _: u64, sc: MtlScissorRect) {
    with_renc_cmd(this, |r, _, cmd| {
        r.scissor = sc;
        set_vk_scissor(cmd, sc);
    });
}
unsafe extern "C" fn renc_set_scissors(this: u64, _: u64, scs: *const MtlScissorRect, count: u64) {
    if scs.is_null() || count == 0 {
        return;
    }
    let sc = unsafe { *scs };
    with_renc_cmd(this, |r, _, cmd| {
        r.scissor = sc;
        set_vk_scissor(cmd, sc);
    });
}
unsafe extern "C" fn renc_set_cull(this: u64, _: u64, mode: u64) {
    // Metal: None=0, Front=1, Back=2 -> Vulkan: None=0, Front=1, Back=2
    let vk_mode = match mode { 1 => 1, 2 => 2, _ => 0 };
    with_renc_cmd(this, |r, _, cmd| {
        r.cull_mode = vk_mode;
        if let Some(g) = super::vk::gpu() {
            let f: unsafe extern "C" fn(u64, u32) = g.f("vkCmdSetCullMode");
            unsafe { f(cmd, vk_mode) };
        }
    });
}
unsafe extern "C" fn renc_set_winding(this: u64, _: u64, w: u64) {
    // Metal: Clockwise=0, CounterClockwise=1 -> Vulkan: CCW=0, CW=1
    let vk_ff = if w == 1 { 0 } else { 1 };
    with_renc_cmd(this, |r, _, cmd| {
        r.front_face = vk_ff;
        if let Some(g) = super::vk::gpu() {
            let f: unsafe extern "C" fn(u64, u32) = g.f("vkCmdSetFrontFace");
            unsafe { f(cmd, vk_ff) };
        }
    });
}
unsafe extern "C" fn renc_set_ds(this: u64, _: u64, ds_id: u64) {
    let ds = rt::get::<DepthStencilState>(ds_id);
    with_renc_cmd(this, |r, c, cmd| {
        c.keep(ds_id);
        let Some(g) = super::vk::gpu() else { return };
        let dtest: unsafe extern "C" fn(u64, u32) = g.f("vkCmdSetDepthTestEnable");
        let dwrite: unsafe extern "C" fn(u64, u32) = g.f("vkCmdSetDepthWriteEnable");
        let dop: unsafe extern "C" fn(u64, u32) = g.f("vkCmdSetDepthCompareOp");
        let stest: unsafe extern "C" fn(u64, u32) = g.f("vkCmdSetStencilTestEnable");
        let sop: unsafe extern "C" fn(u64, u32, u32, u32, u32, u32) = g.f("vkCmdSetStencilOp");
        let smask: unsafe extern "C" fn(u64, u32, u32) = g.f("vkCmdSetStencilCompareMask");
        let swmask: unsafe extern "C" fn(u64, u32, u32) = g.f("vkCmdSetStencilWriteMask");
        if let Some(d) = &ds {
            unsafe {
                dtest(cmd, d.depth_test as u32);
                dwrite(cmd, d.depth_write as u32);
                dop(cmd, d.depth_compare);
                stest(cmd, d.stencil_test as u32);
                sop(cmd, 1, d.front.fail, d.front.pass, d.front.depth_fail, d.front.compare);
                sop(cmd, 2, d.back.fail, d.back.pass, d.back.depth_fail, d.back.compare);
                smask(cmd, 1, d.front.read_mask);
                smask(cmd, 2, d.back.read_mask);
                swmask(cmd, 1, d.front.write_mask);
                swmask(cmd, 2, d.back.write_mask);
            }
        } else {
            unsafe {
                dtest(cmd, 0);
                dwrite(cmd, 0);
                dop(cmd, 7);
                stest(cmd, 0);
            }
        }
        r.ds = ds;
    });
}
unsafe extern "C" fn renc_set_depth_bias(this: u64, _: u64, constant: f32, slope: f32, clamp: f32) {
    with_renc_cmd(this, |r, _, cmd| {
        r.depth_bias = (constant, slope, clamp);
        if let Some(g) = super::vk::gpu() {
            let f: unsafe extern "C" fn(u64, f32, f32, f32) = g.f("vkCmdSetDepthBias");
            unsafe { f(cmd, constant, clamp, slope) };
        }
    });
}
unsafe extern "C" fn renc_set_stencil_ref(this: u64, _: u64, v: u32) {
    with_renc_cmd(this, |r, _, cmd| {
        r.stencil_ref_front = v;
        r.stencil_ref_back = v;
        if let Some(g) = super::vk::gpu() {
            let f: unsafe extern "C" fn(u64, u32, u32) = g.f("vkCmdSetStencilReference");
            unsafe { f(cmd, 3, v) };
        }
    });
}
unsafe extern "C" fn renc_set_stencil_ref2(this: u64, _: u64, front: u32, back: u32) {
    with_renc_cmd(this, |r, _, cmd| {
        r.stencil_ref_front = front;
        r.stencil_ref_back = back;
        if let Some(g) = super::vk::gpu() {
            let f: unsafe extern "C" fn(u64, u32, u32) = g.f("vkCmdSetStencilReference");
            unsafe {
                f(cmd, 1, front);
                f(cmd, 2, back);
            }
        }
    });
}
unsafe extern "C" fn renc_set_blend_color(this: u64, _: u64, r_: f32, g_: f32, b_: f32, a_: f32) {
    with_renc_cmd(this, |r, _, cmd| {
        r.blend_color = [r_, g_, b_, a_];
        if let Some(g) = super::vk::gpu() {
            let f: unsafe extern "C" fn(u64, *const [f32; 4]) = g.f("vkCmdSetBlendConstants");
            unsafe { f(cmd, &r.blend_color) };
        }
    });
}

fn bind_buf(b: &mut StageBindings, c: &mut CmdInner, buf_id: u64, off: u64, idx: u64) {
    let i = idx as usize;
    if i >= MAX_BUFFERS {
        return;
    }
    if let Some(bs) = rt::get::<BufferState>(buf_id) {
        c.keep(buf_id);
        b.table.bufs[i] = bs.addr.wrapping_add(off);
        b.vk_bufs[i] = (bs.buffer, off);
    } else {
        b.table.bufs[i] = 0;
        b.vk_bufs[i] = (0, 0);
    }
}

fn bind_buf_off(b: &mut StageBindings, off: u64, idx: u64) {
    let i = idx as usize;
    if i >= MAX_BUFFERS {
        return;
    }
    let old_off = b.vk_bufs[i].1;
    b.table.bufs[i] = b.table.bufs[i].wrapping_sub(old_off).wrapping_add(off);
    b.vk_bufs[i].1 = off;
}

fn bind_bytes(b: &mut StageBindings, c: &mut CmdInner, ptr: *const u8, len: u64, idx: u64) {
    let i = idx as usize;
    if i >= MAX_BUFFERS || ptr.is_null() || len == 0 {
        return;
    }
    let slice = unsafe { std::slice::from_raw_parts(ptr, len as usize) };
    if let Ok((addr, vkbuf, off)) = c.ring.upload(slice, 16) {
        b.table.bufs[i] = addr;
        b.vk_bufs[i] = (vkbuf, off);
    }
}

fn bind_tex(b: &mut StageBindings, c: &mut CmdInner, cmd: u64, tex_id: u64, idx: u64) {
    let i = idx as usize;
    if i >= MAX_TEXTURES {
        return;
    }
    obj::refresh_from_other_processes(tex_id);
    if let Some(ts) = rt::get::<TextureState>(tex_id) {
        c.keep(tex_id);
        ts.ensure_general(cmd);
        b.table.texs[i] = if ts.sampled_slot != 0 { ts.sampled_slot } else { ts.storage_slot };
    } else {
        b.table.texs[i] = 0;
    }
}

fn bind_samp(b: &mut StageBindings, c: &mut CmdInner, samp_id: u64, idx: u64) {
    let i = idx as usize;
    if i >= MAX_SAMPLERS {
        return;
    }
    if let Some(ss) = rt::get::<SamplerState>(samp_id) {
        c.keep(samp_id);
        b.table.samps[i] = ss.slot;
    } else {
        b.table.samps[i] = 0;
    }
}

unsafe extern "C" fn renc_vbuf(this: u64, _: u64, buf: u64, off: u64, idx: u64) {
    with_renc_cmd(this, |r, c, _| bind_buf(&mut r.vs, c, buf, off, idx));
}
unsafe extern "C" fn renc_vbuf_off(this: u64, _: u64, off: u64, idx: u64) {
    with_renc_cmd(this, |r, _, _| bind_buf_off(&mut r.vs, off, idx));
}
unsafe extern "C" fn renc_vbufs(this: u64, _: u64, bufs: *const u64, offs: *const u64, rng: NsRange) {
    if bufs.is_null() { return; }
    with_renc_cmd(this, |r, c, _| {
        for k in 0..rng.length {
            let b = unsafe { *bufs.add(k as usize) };
            let o = if offs.is_null() { 0 } else { unsafe { *offs.add(k as usize) } };
            bind_buf(&mut r.vs, c, b, o, rng.location + k);
        }
    });
}
unsafe extern "C" fn renc_vbytes(this: u64, _: u64, ptr: *const u8, len: u64, idx: u64) {
    with_renc_cmd(this, |r, c, _| bind_bytes(&mut r.vs, c, ptr, len, idx));
}
unsafe extern "C" fn renc_vtex(this: u64, _: u64, tex: u64, idx: u64) {
    with_renc_cmd(this, |r, c, cmd| bind_tex(&mut r.vs, c, cmd, tex, idx));
}
unsafe extern "C" fn renc_vtexs(this: u64, _: u64, texs: *const u64, rng: NsRange) {
    if texs.is_null() { return; }
    with_renc_cmd(this, |r, c, cmd| {
        for k in 0..rng.length {
            bind_tex(&mut r.vs, c, cmd, unsafe { *texs.add(k as usize) }, rng.location + k);
        }
    });
}
unsafe extern "C" fn renc_vsamp(this: u64, _: u64, samp: u64, idx: u64) {
    with_renc_cmd(this, |r, c, _| bind_samp(&mut r.vs, c, samp, idx));
}
unsafe extern "C" fn renc_vsamps(this: u64, _: u64, samps: *const u64, rng: NsRange) {
    if samps.is_null() { return; }
    with_renc_cmd(this, |r, c, _| {
        for k in 0..rng.length {
            bind_samp(&mut r.vs, c, unsafe { *samps.add(k as usize) }, rng.location + k);
        }
    });
}
unsafe extern "C" fn renc_vsamp_lod(this: u64, _: u64, samp: u64, _lo: f32, _hi: f32, idx: u64) {
    with_renc_cmd(this, |r, c, _| bind_samp(&mut r.vs, c, samp, idx));
}

unsafe extern "C" fn renc_fbuf(this: u64, _: u64, buf: u64, off: u64, idx: u64) {
    with_renc_cmd(this, |r, c, _| bind_buf(&mut r.fs, c, buf, off, idx));
}
unsafe extern "C" fn renc_fbuf_off(this: u64, _: u64, off: u64, idx: u64) {
    with_renc_cmd(this, |r, _, _| bind_buf_off(&mut r.fs, off, idx));
}
unsafe extern "C" fn renc_fbufs(this: u64, _: u64, bufs: *const u64, offs: *const u64, rng: NsRange) {
    if bufs.is_null() { return; }
    with_renc_cmd(this, |r, c, _| {
        for k in 0..rng.length {
            let b = unsafe { *bufs.add(k as usize) };
            let o = if offs.is_null() { 0 } else { unsafe { *offs.add(k as usize) } };
            bind_buf(&mut r.fs, c, b, o, rng.location + k);
        }
    });
}
unsafe extern "C" fn renc_fbytes(this: u64, _: u64, ptr: *const u8, len: u64, idx: u64) {
    with_renc_cmd(this, |r, c, _| bind_bytes(&mut r.fs, c, ptr, len, idx));
}
unsafe extern "C" fn renc_ftex(this: u64, _: u64, tex: u64, idx: u64) {
    with_renc_cmd(this, |r, c, cmd| bind_tex(&mut r.fs, c, cmd, tex, idx));
}
unsafe extern "C" fn renc_ftexs(this: u64, _: u64, texs: *const u64, rng: NsRange) {
    if texs.is_null() { return; }
    with_renc_cmd(this, |r, c, cmd| {
        for k in 0..rng.length {
            bind_tex(&mut r.fs, c, cmd, unsafe { *texs.add(k as usize) }, rng.location + k);
        }
    });
}
unsafe extern "C" fn renc_fsamp(this: u64, _: u64, samp: u64, idx: u64) {
    with_renc_cmd(this, |r, c, _| bind_samp(&mut r.fs, c, samp, idx));
}
unsafe extern "C" fn renc_fsamps(this: u64, _: u64, samps: *const u64, rng: NsRange) {
    if samps.is_null() { return; }
    with_renc_cmd(this, |r, c, _| {
        for k in 0..rng.length {
            bind_samp(&mut r.fs, c, unsafe { *samps.add(k as usize) }, rng.location + k);
        }
    });
}
unsafe extern "C" fn renc_fsamp_lod(this: u64, _: u64, samp: u64, _lo: f32, _hi: f32, idx: u64) {
    with_renc_cmd(this, |r, c, _| bind_samp(&mut r.fs, c, samp, idx));
}

fn prepare_draw(r: &mut RenderEncInner, c: &mut CmdInner, cmd: u64, prim_type: u64, base_v: u32, base_i: u32) -> bool {
    let Some(g) = super::vk::gpu() else { return false };
    let Some(rp) = &r.pipe else { return false };
    let topo = pipeline::mtl_primitive_type(prim_type);
    let Ok(vk_pipe) = rp.pipeline_for_topology(topo) else { return false };
    if r.bound_vk_pipe != vk_pipe {
        let bp: unsafe extern "C" fn(u64, u32, u64) = g.f("vkCmdBindPipeline");
        unsafe { bp(cmd, 0, vk_pipe) };
        r.bound_vk_pipe = vk_pipe;
    }
    let set_topo: unsafe extern "C" fn(u64, u32) = g.f("vkCmdSetPrimitiveTopology");
    unsafe { set_topo(cmd, topo) };

    // Bind vertex input buffers required by MTLVertexDescriptor.
    let bind_vb: unsafe extern "C" fn(u64, u32, u32, *const u64, *const u64) = g.f("vkCmdBindVertexBuffers");
    for vb in &rp.desc.vertex_bindings {
        let b = vb.binding as usize;
        if b < MAX_BUFFERS && r.vs.vk_bufs[b].0 != 0 {
            let (buf, off) = r.vs.vk_bufs[b];
            unsafe { bind_vb(cmd, vb.binding, 1, &buf, &off) };
        }
    }

    // Upload ArgTables into Ring and push 64-byte PushData.
    let vs_bytes = unsafe { std::slice::from_raw_parts(&r.vs.table as *const ArgTable as *const u8, std::mem::size_of::<ArgTable>()) };
    let fs_bytes = unsafe { std::slice::from_raw_parts(&r.fs.table as *const ArgTable as *const u8, std::mem::size_of::<ArgTable>()) };
    let Ok((vs_addr, _, _)) = c.ring.upload(vs_bytes, 16) else { return false };
    let Ok((fs_addr, _, _)) = c.ring.upload(fs_bytes, 16) else { return false };
    let push = PushData {
        stage0_args: vs_addr,
        stage1_args: fs_addr,
        grid_x: base_v,
        grid_y: base_i,
        rt_height: r.height,
        ..PushData::default()
    };
    let f_push: unsafe extern "C" fn(u64, u64, u32, u32, u32, *const u8) = g.f("vkCmdPushConstants");
    unsafe { f_push(cmd, rp.layout, gpu::STAGE_ALL, 0, gpu::PUSH_SIZE, &push as *const PushData as *const u8) };
    true
}

unsafe extern "C" fn renc_draw(this: u64, _: u64, prim: u64, vstart: u64, vcount: u64) {
    with_renc_cmd(this, |r, c, cmd| {
        if prepare_draw(r, c, cmd, prim, vstart as u32, 0) {
            let f: unsafe extern "C" fn(u64, u32, u32, u32, u32) = gpu::g().f("vkCmdDraw");
            unsafe { f(cmd, vcount as u32, 1, vstart as u32, 0) };
        }
    });
}
unsafe extern "C" fn renc_draw_inst(this: u64, _: u64, prim: u64, vstart: u64, vcount: u64, icount: u64) {
    with_renc_cmd(this, |r, c, cmd| {
        if prepare_draw(r, c, cmd, prim, vstart as u32, 0) {
            let f: unsafe extern "C" fn(u64, u32, u32, u32, u32) = gpu::g().f("vkCmdDraw");
            unsafe { f(cmd, vcount as u32, icount as u32, vstart as u32, 0) };
        }
    });
}
unsafe extern "C" fn renc_draw_inst_base(this: u64, _: u64, prim: u64, vstart: u64, vcount: u64, icount: u64, base_inst: u64) {
    with_renc_cmd(this, |r, c, cmd| {
        if prepare_draw(r, c, cmd, prim, vstart as u32, base_inst as u32) {
            let f: unsafe extern "C" fn(u64, u32, u32, u32, u32) = gpu::g().f("vkCmdDraw");
            unsafe { f(cmd, vcount as u32, icount as u32, vstart as u32, base_inst as u32) };
        }
    });
}
unsafe extern "C" fn renc_draw_indirect(this: u64, _: u64, prim: u64, ind_buf: u64, ind_off: u64) {
    let Some(bs) = rt::get::<BufferState>(ind_buf) else { return };
    with_renc_cmd(this, |r, c, cmd| {
        c.keep(ind_buf);
        if prepare_draw(r, c, cmd, prim, 0, 0) {
            let f: unsafe extern "C" fn(u64, u64, u64, u32, u32) = gpu::g().f("vkCmdDrawIndirect");
            unsafe { f(cmd, bs.buffer, ind_off, 1, 16) };
        }
    });
}
unsafe extern "C" fn renc_draw_idx(this: u64, _: u64, prim: u64, icount: u64, itype: u64, ibuf: u64, ioff: u64) {
    renc_draw_idx_base(this, 0, prim, icount, itype, ibuf, ioff, 1, 0, 0);
}
unsafe extern "C" fn renc_draw_idx_inst(this: u64, _: u64, prim: u64, icount: u64, itype: u64, ibuf: u64, ioff: u64, insts: u64) {
    renc_draw_idx_base(this, 0, prim, icount, itype, ibuf, ioff, insts, 0, 0);
}
unsafe extern "C" fn renc_draw_idx_base(this: u64, _: u64, prim: u64, icount: u64, itype: u64, ibuf: u64, ioff: u64, insts: u64, base_v: i64, base_i: u64) {
    let Some(bs) = rt::get::<BufferState>(ibuf) else { return };
    with_renc_cmd(this, |r, c, cmd| {
        c.keep(ibuf);
        if prepare_draw(r, c, cmd, prim, base_v as u32, base_i as u32) {
            let g = gpu::g();
            let bi: unsafe extern "C" fn(u64, u64, u64, u32) = g.f("vkCmdBindIndexBuffer");
            // Metal MTLIndexType: UInt16=0, UInt32=1 -> Vulkan: UINT16=0, UINT32=1
            unsafe { bi(cmd, bs.buffer, ioff, itype as u32) };
            let di: unsafe extern "C" fn(u64, u32, u32, u32, i32, u32) = g.f("vkCmdDrawIndexed");
            unsafe { di(cmd, icount as u32, insts as u32, 0, base_v as i32, base_i as u32) };
        }
    });
}
unsafe extern "C" fn renc_draw_idx_indirect(this: u64, _: u64, prim: u64, itype: u64, ibuf: u64, ioff: u64, ind_buf: u64, ind_off: u64) {
    let Some(ibs) = rt::get::<BufferState>(ibuf) else { return };
    let Some(ind) = rt::get::<BufferState>(ind_buf) else { return };
    with_renc_cmd(this, |r, c, cmd| {
        c.keep(ibuf);
        c.keep(ind_buf);
        if prepare_draw(r, c, cmd, prim, 0, 0) {
            let g = gpu::g();
            let bi: unsafe extern "C" fn(u64, u64, u64, u32) = g.f("vkCmdBindIndexBuffer");
            unsafe { bi(cmd, ibs.buffer, ioff, itype as u32) };
            let f: unsafe extern "C" fn(u64, u64, u64, u32, u32) = g.f("vkCmdDrawIndexedIndirect");
            unsafe { f(cmd, ind.buffer, ind_off, 1, 20) };
        }
    });
}
unsafe extern "C" fn renc_barrier(_: u64, _: u64, _: u64, _: u64) {}
unsafe extern "C" fn renc_barrier3(_: u64, _: u64, _: u64, _: u64, _: u64) {}
unsafe extern "C" fn renc_barrier4(_: u64, _: u64, _: u64, _: u64, _: u64, _: u64) {}

unsafe extern "C" fn renc_end(this: u64, _: u64) {
    let Some(re) = rt::get::<RenderEncState>(this) else { return };
    let mut r = lock(&re.inner);
    if r.ended {
        return;
    }
    r.ended = true;
    if let (Some(cs), Some(g)) = (rt::get::<CmdState>(re.cmd_id), super::vk::gpu()) {
        let c = lock(&cs.inner);
        if c.cur_cmd != 0 {
            let end_r: unsafe extern "C" fn(u64) = g.f("vkCmdEndRendering");
            unsafe { end_r(c.cur_cmd) };
            gpu::barrier_all(c.cur_cmd);
        }
    }
}

// ---- Compute Encoder IMPs ----

fn with_cenc_cmd(this: u64, f: impl FnOnce(&mut ComputeEncInner, &mut CmdInner, u64)) {
    let Some(ce) = rt::get::<ComputeEncState>(this) else { return };
    let Some(cs) = rt::get::<CmdState>(ce.cmd_id) else { return };
    let mut r = lock(&ce.inner);
    if r.ended {
        return;
    }
    let mut c = lock(&cs.inner);
    if let Ok(cmd) = c.ensure_cmd() {
        f(&mut r, &mut c, cmd);
    }
}

unsafe extern "C" fn cenc_label(this: u64, _: u64) -> u64 {
    rt::get::<ComputeEncState>(this).map(|r| lock(&r.inner).label).unwrap_or(0)
}
unsafe extern "C" fn cenc_set_label(this: u64, _: u64, l: u64) {
    if let Some(r) = rt::get::<ComputeEncState>(this) {
        let mut g = lock(&r.inner);
        let old = g.label;
        g.label = rt::copy_obj(l);
        rt::release(old);
    }
}
unsafe extern "C" fn cenc_set_pipe(this: u64, _: u64, pipe_id: u64) {
    let Some(cp) = rt::get::<ComputePipeline>(pipe_id) else { return };
    with_cenc_cmd(this, |r, c, _| {
        c.keep(pipe_id);
        r.pipe = Some(cp);
    });
}
unsafe extern "C" fn cenc_buf(this: u64, _: u64, buf: u64, off: u64, idx: u64) {
    with_cenc_cmd(this, |r, c, _| bind_buf(&mut r.binds, c, buf, off, idx));
}
unsafe extern "C" fn cenc_buf_off(this: u64, _: u64, off: u64, idx: u64) {
    with_cenc_cmd(this, |r, _, _| bind_buf_off(&mut r.binds, off, idx));
}
unsafe extern "C" fn cenc_bufs(this: u64, _: u64, bufs: *const u64, offs: *const u64, rng: NsRange) {
    if bufs.is_null() { return; }
    with_cenc_cmd(this, |r, c, _| {
        for k in 0..rng.length {
            let b = unsafe { *bufs.add(k as usize) };
            let o = if offs.is_null() { 0 } else { unsafe { *offs.add(k as usize) } };
            bind_buf(&mut r.binds, c, b, o, rng.location + k);
        }
    });
}
unsafe extern "C" fn cenc_bytes(this: u64, _: u64, ptr: *const u8, len: u64, idx: u64) {
    with_cenc_cmd(this, |r, c, _| bind_bytes(&mut r.binds, c, ptr, len, idx));
}
unsafe extern "C" fn cenc_tex(this: u64, _: u64, tex: u64, idx: u64) {
    with_cenc_cmd(this, |r, c, cmd| {
        kernel_may_write(c, tex);
        bind_tex(&mut r.binds, c, cmd, tex, idx);
    });
}
/// A kernel can write to a texture made for shader writes; if that is an IOSurface's, the
/// surface has to get the result.
fn kernel_may_write(c: &mut CmdInner, tex: u64) {
    const SHADER_WRITE: u64 = 2;
    let on_surface = rt::get::<TextureState>(obj::root_texture(tex)).is_some_and(|t| t.iosurface != 0 && t.usage & SHADER_WRITE != 0);
    if on_surface {
        c.mark_written(tex);
    }
}
unsafe extern "C" fn cenc_texs(this: u64, _: u64, texs: *const u64, rng: NsRange) {
    if texs.is_null() { return; }
    with_cenc_cmd(this, |r, c, cmd| {
        for k in 0..rng.length {
            let tex = unsafe { *texs.add(k as usize) };
            kernel_may_write(c, tex);
            bind_tex(&mut r.binds, c, cmd, tex, rng.location + k);
        }
    });
}
unsafe extern "C" fn cenc_samp(this: u64, _: u64, samp: u64, idx: u64) {
    with_cenc_cmd(this, |r, c, _| bind_samp(&mut r.binds, c, samp, idx));
}
unsafe extern "C" fn cenc_samps(this: u64, _: u64, samps: *const u64, rng: NsRange) {
    if samps.is_null() { return; }
    with_cenc_cmd(this, |r, c, _| {
        for k in 0..rng.length {
            bind_samp(&mut r.binds, c, unsafe { *samps.add(k as usize) }, rng.location + k);
        }
    });
}
unsafe extern "C" fn cenc_samp_lod(this: u64, _: u64, samp: u64, _lo: f32, _hi: f32, idx: u64) {
    with_cenc_cmd(this, |r, c, _| bind_samp(&mut r.binds, c, samp, idx));
}
unsafe extern "C" fn cenc_tg_mem(this: u64, _: u64, len: u64, idx: u64) {
    if idx < 32 {
        with_cenc_cmd(this, |r, _, _| r.tg_mem_bytes[idx as usize] = len);
    }
}

fn prepare_compute(r: &mut ComputeEncInner, c: &mut CmdInner, cmd: u64, grid: [u32; 3], local: [u32; 3]) -> Option<Arc<ComputePipeline>> {
    let g = super::vk::gpu()?;
    let cp = r.pipe.clone()?;
    let vk_pipe = cp.pipeline_for_local(local).ok()?;
    let bp: unsafe extern "C" fn(u64, u32, u64) = g.f("vkCmdBindPipeline");
    unsafe { bp(cmd, 1, vk_pipe) };
    if cp.func.bindless {
        let h = gpu::heap();
        let bs: unsafe extern "C" fn(u64, u32, u64, u32, u32, *const u64, u32, *const u32) = g.f("vkCmdBindDescriptorSets");
        unsafe { bs(cmd, 1, h.layout, 0, 1, &h.set, 0, std::ptr::null()) };
        let bytes = unsafe { std::slice::from_raw_parts(&r.binds.table as *const ArgTable as *const u8, std::mem::size_of::<ArgTable>()) };
        let (addr, _, _) = c.ring.upload(bytes, 16).ok()?;
        let push = PushData {
            stage0_args: addr,
            grid_x: grid[0],
            grid_y: grid[1],
            grid_z: grid[2],
            local_x: local[0],
            local_y: local[1],
            local_z: local[2],
            ..PushData::default()
        };
        let fp: unsafe extern "C" fn(u64, u64, u32, u32, u32, *const u8) = g.f("vkCmdPushConstants");
        unsafe { fp(cmd, h.layout, gpu::STAGE_ALL, 0, gpu::PUSH_SIZE, &push as *const PushData as *const u8) };
    }
    Some(cp)
}

unsafe extern "C" fn cenc_dispatch_groups(this: u64, _: u64, groups: MtlSize, threads: MtlSize) {
    with_cenc_cmd(this, |r, c, cmd| {
        let gx = groups.w.max(1) as u32;
        let gy = groups.h.max(1) as u32;
        let gz = groups.d.max(1) as u32;
        let lx = threads.w.max(1) as u32;
        let ly = threads.h.max(1) as u32;
        let lz = threads.d.max(1) as u32;
        if let Some(cp) = prepare_compute(r, c, cmd, [gx * lx, gy * ly, gz * lz], [lx, ly, lz]) {
            if cp.func.bindless {
                let d: unsafe extern "C" fn(u64, u32, u32, u32) = gpu::g().f("vkCmdDispatch");
                unsafe { d(cmd, gx, gy, gz) };
                gpu::barrier_all(cmd);
            } else {
                // Legacy non-bindless shader path: dispatch via vk::Gpu directly.
                let handles: Vec<u64> = r.binds.vk_bufs.iter().take_while(|(b, _)| *b != 0).map(|(b, _)| *b).collect();
                let _ = gpu::g().dispatch(&cp.func.spirv, &handles, &[], [gx, gy, gz]);
            }
        }
    });
}

unsafe extern "C" fn cenc_dispatch_threads(this: u64, _: u64, threads: MtlSize, tg: MtlSize) {
    with_cenc_cmd(this, |r, c, cmd| {
        let pipe_local = r.pipe.as_ref().map(|p| p.func.local_size).unwrap_or([1, 1, 1]);
        let lx = if pipe_local[0] > 0 { pipe_local[0] } else { tg.w.max(1) as u32 };
        let ly = if pipe_local[1] > 0 { pipe_local[1] } else { tg.h.max(1) as u32 };
        let lz = if pipe_local[2] > 0 { pipe_local[2] } else { tg.d.max(1) as u32 };
        let tx = threads.w.max(1) as u32;
        let ty = threads.h.max(1) as u32;
        let tz = threads.d.max(1) as u32;
        let gx = (tx + lx - 1) / lx;
        let gy = (ty + ly - 1) / ly;
        let gz = (tz + lz - 1) / lz;
        if let Some(cp) = prepare_compute(r, c, cmd, [tx, ty, tz], [lx, ly, lz]) {
            if cp.func.bindless {
                let d: unsafe extern "C" fn(u64, u32, u32, u32) = gpu::g().f("vkCmdDispatch");
                unsafe { d(cmd, gx, gy, gz) };
                gpu::barrier_all(cmd);
            }
        }
    });
}

unsafe extern "C" fn cenc_dispatch_indirect(this: u64, _: u64, ind_buf: u64, ind_off: u64, tg: MtlSize) {
    let Some(bs) = rt::get::<BufferState>(ind_buf) else { return };
    with_cenc_cmd(this, |r, c, cmd| {
        c.keep(ind_buf);
        let lx = tg.w.max(1) as u32;
        let ly = tg.h.max(1) as u32;
        let lz = tg.d.max(1) as u32;
        if let Some(cp) = prepare_compute(r, c, cmd, [0, 0, 0], [lx, ly, lz]) {
            if cp.func.bindless {
                let d: unsafe extern "C" fn(u64, u64, u64) = gpu::g().f("vkCmdDispatchIndirect");
                unsafe { d(cmd, bs.buffer, ind_off) };
                gpu::barrier_all(cmd);
            }
        }
    });
}

unsafe extern "C" fn cenc_barrier(this: u64, _: u64, _: u64) {
    with_cenc_cmd(this, |_, _, cmd| gpu::barrier_all(cmd));
}
unsafe extern "C" fn cenc_barrier2(this: u64, _: u64, _: u64, _: u64) {
    with_cenc_cmd(this, |_, _, cmd| gpu::barrier_all(cmd));
}
unsafe extern "C" fn cenc_end(this: u64, _: u64) {
    if let Some(ce) = rt::get::<ComputeEncState>(this) {
        lock(&ce.inner).ended = true;
    }
}

// ---- Blit Encoder IMPs ----

fn with_benc_cmd(this: u64, f: impl FnOnce(&mut CmdInner, u64)) {
    let Some(be) = rt::get::<BlitEncState>(this) else { return };
    let Some(cs) = rt::get::<CmdState>(be.cmd_id) else { return };
    if lock(&be.inner).ended {
        return;
    }
    let mut c = lock(&cs.inner);
    if let Ok(cmd) = c.ensure_cmd() {
        f(&mut c, cmd);
    }
}

unsafe extern "C" fn benc_label(this: u64, _: u64) -> u64 {
    rt::get::<BlitEncState>(this).map(|r| lock(&r.inner).label).unwrap_or(0)
}
unsafe extern "C" fn benc_set_label(this: u64, _: u64, l: u64) {
    if let Some(r) = rt::get::<BlitEncState>(this) {
        let mut g = lock(&r.inner);
        let old = g.label;
        g.label = rt::copy_obj(l);
        rt::release(old);
    }
}

unsafe extern "C" fn benc_copy_buf(this: u64, _: u64, src: u64, soff: u64, dst: u64, doff: u64, size: u64) {
    if size == 0 { return; }
    let Some(sb) = rt::get::<BufferState>(src) else { return };
    let Some(db) = rt::get::<BufferState>(dst) else { return };
    with_benc_cmd(this, |c, cmd| {
        c.keep(src);
        c.keep(dst);
        if sb.buffer != 0 && db.buffer != 0 {
            #[repr(C)]
            struct Copy { src: u64, dst: u64, size: u64 }
            let reg = Copy { src: soff, dst: doff, size };
            let f: unsafe extern "C" fn(u64, u64, u64, u32, *const Copy) = gpu::g().f("vkCmdCopyBuffer");
            unsafe { f(cmd, sb.buffer, db.buffer, 1, &reg) };
            gpu::barrier_all(cmd);
        }
    });
}

unsafe extern "C" fn benc_fill_buf(this: u64, _: u64, buf: u64, rng: NsRange, val: u8) {
    if rng.length == 0 { return; }
    let Some(b) = rt::get::<BufferState>(buf) else { return };
    with_benc_cmd(this, |c, cmd| {
        c.keep(buf);
        if b.buffer != 0 {
            if rng.location % 4 == 0 && rng.length % 4 == 0 {
                let word = u32::from_ne_bytes([val, val, val, val]);
                let f: unsafe extern "C" fn(u64, u64, u64, u64, u32) = gpu::g().f("vkCmdFillBuffer");
                unsafe { f(cmd, b.buffer, rng.location, rng.length, word) };
                gpu::barrier_all(cmd);
            } else {
                // Unaligned byte-granular fill via staging upload.
                let data = vec![val; rng.length as usize];
                if let Ok((_, sbuf, soff)) = c.ring.upload(&data, 4) {
                    #[repr(C)]
                    struct Copy { src: u64, dst: u64, size: u64 }
                    let reg = Copy { src: soff, dst: rng.location, size: rng.length };
                    let f: unsafe extern "C" fn(u64, u64, u64, u32, *const Copy) = gpu::g().f("vkCmdCopyBuffer");
                    unsafe { f(cmd, sbuf, b.buffer, 1, &reg) };
                    gpu::barrier_all(cmd);
                }
            }
        }
    });
}

unsafe extern "C" fn benc_copy_b2t(
    this: u64, _: u64, src: u64, soff: u64, bpr: u64, bpi: u64, sz: MtlSize,
    dst: u64, dslice: u64, dlevel: u64, dorig: MtlOrigin,
) {
    benc_copy_b2t_opt(this, 0, src, soff, bpr, bpi, sz, dst, dslice, dlevel, dorig, 0);
}

unsafe extern "C" fn benc_copy_b2t_opt(
    this: u64, _: u64, src: u64, soff: u64, bpr: u64, bpi: u64, sz: MtlSize,
    dst: u64, dslice: u64, dlevel: u64, dorig: MtlOrigin, _opts: u64,
) {
    let Some(sb) = rt::get::<BufferState>(src) else { return };
    let Some(dt) = rt::get::<TextureState>(dst) else { return };
    with_benc_cmd(this, |c, cmd| {
        c.keep(src);
        c.keep(dst);
        c.mark_written(dst);
        if sb.buffer == 0 || dt.image == 0 { return; }
        dt.ensure_general(cmd);
        let row_texels = if bpr > 0 { ((bpr as u32) / dt.pf.bytes.max(1)) * dt.pf.bw } else { 0 };
        let img_rows = if bpr > 0 && bpi > 0 { ((bpi / bpr) as u32) * dt.pf.bh } else { 0 };
        #[repr(C)]
        struct BIC {
            off: u64, row: u32, img_h: u32,
            aspect: u32, mip: u32, layer: u32, layers: u32,
            ox: i32, oy: i32, oz: i32, w: u32, h: u32, d: u32,
        }
        let reg = BIC {
            off: soff, row: row_texels, img_h: img_rows,
            aspect: dt.pf.aspect(), mip: dlevel as u32 + dt.base_mip, layer: dslice as u32 + dt.base_layer, layers: 1,
            ox: dorig.x as i32, oy: dorig.y as i32, oz: dorig.z as i32,
            w: sz.w.max(1) as u32, h: sz.h.max(1) as u32, d: sz.d.max(1) as u32,
        };
        let f: unsafe extern "C" fn(u64, u64, u64, u32, u32, *const BIC) = gpu::g().f("vkCmdCopyBufferToImage");
        unsafe { f(cmd, sb.buffer, dt.image, 1, 1, &reg) };
        gpu::barrier_all(cmd);
    });
}

unsafe extern "C" fn benc_copy_t2b(
    this: u64, _: u64, src: u64, sslice: u64, slevel: u64, sorig: MtlOrigin, sz: MtlSize,
    dst: u64, doff: u64, bpr: u64, bpi: u64,
) {
    benc_copy_t2b_opt(this, 0, src, sslice, slevel, sorig, sz, dst, doff, bpr, bpi, 0);
}

unsafe extern "C" fn benc_copy_t2b_opt(
    this: u64, _: u64, src: u64, sslice: u64, slevel: u64, sorig: MtlOrigin, sz: MtlSize,
    dst: u64, doff: u64, bpr: u64, bpi: u64, _opts: u64,
) {
    obj::refresh_from_other_processes(src);
    let Some(st) = rt::get::<TextureState>(src) else { return };
    let Some(db) = rt::get::<BufferState>(dst) else { return };
    with_benc_cmd(this, |c, cmd| {
        c.keep(src);
        c.keep(dst);
        if st.image == 0 || db.buffer == 0 { return; }
        st.ensure_general(cmd);
        let row_texels = if bpr > 0 { ((bpr as u32) / st.pf.bytes.max(1)) * st.pf.bw } else { 0 };
        let img_rows = if bpr > 0 && bpi > 0 { ((bpi / bpr) as u32) * st.pf.bh } else { 0 };
        #[repr(C)]
        struct BIC {
            off: u64, row: u32, img_h: u32,
            aspect: u32, mip: u32, layer: u32, layers: u32,
            ox: i32, oy: i32, oz: i32, w: u32, h: u32, d: u32,
        }
        let reg = BIC {
            off: doff, row: row_texels, img_h: img_rows,
            aspect: st.pf.aspect(), mip: slevel as u32 + st.base_mip, layer: sslice as u32 + st.base_layer, layers: 1,
            ox: sorig.x as i32, oy: sorig.y as i32, oz: sorig.z as i32,
            w: sz.w.max(1) as u32, h: sz.h.max(1) as u32, d: sz.d.max(1) as u32,
        };
        let f: unsafe extern "C" fn(u64, u64, u32, u64, u32, *const BIC) = gpu::g().f("vkCmdCopyImageToBuffer");
        unsafe { f(cmd, st.image, 1, db.buffer, 1, &reg) };
        gpu::barrier_all(cmd);
    });
}

unsafe extern "C" fn benc_copy_t2t(
    this: u64, _: u64, src: u64, sslice: u64, slevel: u64, sorig: MtlOrigin, sz: MtlSize,
    dst: u64, dslice: u64, dlevel: u64, dorig: MtlOrigin,
) {
    obj::refresh_from_other_processes(src);
    let Some(st) = rt::get::<TextureState>(src) else { return };
    let Some(dt) = rt::get::<TextureState>(dst) else { return };
    with_benc_cmd(this, |c, cmd| {
        c.keep(src);
        c.keep(dst);
        c.mark_written(dst);
        if st.image == 0 || dt.image == 0 { return; }
        st.ensure_general(cmd);
        dt.ensure_general(cmd);
        #[repr(C)]
        struct IC {
            sa: u32, sm: u32, sl: u32, sn: u32, sx: i32, sy: i32, sz_: i32,
            da: u32, dm: u32, dl: u32, dn: u32, dx: i32, dy: i32, dz: i32,
            w: u32, h: u32, d: u32,
        }
        let reg = IC {
            sa: st.pf.aspect(), sm: slevel as u32 + st.base_mip, sl: sslice as u32 + st.base_layer, sn: 1,
            sx: sorig.x as i32, sy: sorig.y as i32, sz_: sorig.z as i32,
            da: dt.pf.aspect(), dm: dlevel as u32 + dt.base_mip, dl: dslice as u32 + dt.base_layer, dn: 1,
            dx: dorig.x as i32, dy: dorig.y as i32, dz: dorig.z as i32,
            w: sz.w.max(1) as u32, h: sz.h.max(1) as u32, d: sz.d.max(1) as u32,
        };
        let f: unsafe extern "C" fn(u64, u64, u32, u64, u32, u32, *const IC) = gpu::g().f("vkCmdCopyImage");
        unsafe { f(cmd, st.image, 1, dt.image, 1, 1, &reg) };
        gpu::barrier_all(cmd);
    });
}

unsafe extern "C" fn benc_copy_t2t_sl(
    this: u64, _: u64, src: u64, sslice: u64, slevel: u64,
    dst: u64, dslice: u64, dlevel: u64, scount: u64, lcount: u64,
) {
    obj::refresh_from_other_processes(src);
    let Some(st) = rt::get::<TextureState>(src) else { return };
    for l in 0..lcount {
        let w = (st.width >> (slevel + l)).max(1) as u64;
        let h = (st.height >> (slevel + l)).max(1) as u64;
        let d = (st.depth >> (slevel + l)).max(1) as u64;
        for s in 0..scount {
            benc_copy_t2t(
                this, 0, src, sslice + s, slevel + l, MtlOrigin { x: 0, y: 0, z: 0 }, MtlSize { w, h, d },
                dst, dslice + s, dlevel + l, MtlOrigin { x: 0, y: 0, z: 0 },
            );
        }
    }
}

unsafe extern "C" fn benc_copy_t2t_whole(this: u64, _: u64, src: u64, dst: u64) {
    let Some(st) = rt::get::<TextureState>(src) else { return };
    benc_copy_t2t_sl(this, 0, src, 0, 0, dst, 0, 0, st.array_length as u64, st.mip_levels as u64);
}

unsafe extern "C" fn benc_gen_mips(this: u64, _: u64, tex: u64) {
    let Some(t) = rt::get::<TextureState>(tex) else { return };
    if t.mip_levels <= 1 || t.image == 0 {
        return;
    }
    with_benc_cmd(this, |c, cmd| {
        c.keep(tex);
        c.mark_written(tex);
        t.ensure_general(cmd);
        #[repr(C)]
        struct Blit {
            sa: u32, sm: u32, sl: u32, sn: u32, s0: [i32; 3], s1: [i32; 3],
            da: u32, dm: u32, dl: u32, dn: u32, d0: [i32; 3], d1: [i32; 3],
        }
        let blit_fn: unsafe extern "C" fn(u64, u64, u32, u64, u32, u32, *const Blit, u32) = gpu::g().f("vkCmdBlitImage");
        let mut mw = t.width as i32;
        let mut mh = t.height as i32;
        let mut md = t.depth as i32;
        for mip in 1..t.mip_levels {
            let nw = (mw / 2).max(1);
            let nh = (mh / 2).max(1);
            let nd = (md / 2).max(1);
            let reg = Blit {
                sa: t.pf.aspect(), sm: t.base_mip + mip - 1, sl: t.base_layer, sn: t.array_length,
                s0: [0, 0, 0], s1: [mw, mh, md],
                da: t.pf.aspect(), dm: t.base_mip + mip, dl: t.base_layer, dn: t.array_length,
                d0: [0, 0, 0], d1: [nw, nh, nd],
            };
            unsafe { blit_fn(cmd, t.image, 1, t.image, 1, 1, &reg, 1) }; // LINEAR filter
            gpu::barrier_all(cmd);
            mw = nw;
            mh = nh;
            md = nd;
        }
    });
}

unsafe extern "C" fn benc_sync(this: u64, _: u64, _: u64) {
    with_benc_cmd(this, |_, cmd| gpu::barrier_all(cmd));
}
unsafe extern "C" fn benc_sync3(this: u64, _: u64, _: u64, _: u64, _: u64) {
    with_benc_cmd(this, |_, cmd| gpu::barrier_all(cmd));
}
unsafe extern "C" fn benc_end(this: u64, _: u64) {
    if let Some(be) = rt::get::<BlitEncState>(this) {
        lock(&be.inner).ended = true;
    }
}
