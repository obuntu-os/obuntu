//! Objective-C implementations for `MTLCommandBuffer`, `MTLRenderCommandEncoder`,
//! `MTLBlitCommandEncoder`, `MTLComputeCommandEncoder`, `MTLTexture`, `CAMetalLayer`, and
//! `CAMetalDrawable`, backed by Vulkan 1.3 dynamic rendering & transfer queues.

use crate::fmt::pixel_format_info;
use crate::metal::default_metal_device;
use crate::objc_state::*;
use crate::vk_exec::Groups;
use crate::vk_exec::{
    BufferBind, ColorAttachmentExec, ComputeDispatchExec, DepthAttachmentExec, DepthStencilExec,
    DrawCallExec, DrawKind, RenderPassExec, StageBindingsExec, MAX_STAGE_BUFFERS,
    MAX_STAGE_SAMPLERS, MAX_STAGE_TEXTURES,
};
use obuntu_abi_foundation::strings::nsstring_from_str;
use obuntu_abi_objc::blocks::block_copy;
use obuntu_abi_objc::dispatch::msg_rect_arg;
use obuntu_abi_objc::runtime::{
    class_addMethod, objc_alloc_init, objc_getClass, objc_msgSend, ObjcClass,
};
use obuntu_abi_objc::selector::intern_sel;
use std::ffi::{c_char, c_void};

// ---- Shared helpers ----

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct MtlOrigin {
    x: usize,
    y: usize,
    z: usize,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct MtlSize {
    width: usize,
    height: usize,
    depth: usize,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct MtlRegion {
    origin: MtlOrigin,
    size: MtlSize,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct MtlViewport {
    ox: f64,
    oy: f64,
    w: f64,
    h: f64,
    znear: f64,
    zfar: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct MtlScissorRect {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
}

fn valid_region(r: &MtlRegion, max_w: u32, max_h: u32) -> bool {
    r.size.width > 0
        && r.size.height > 0
        && r.size.width <= 16384
        && r.size.height <= 16384
        && r.origin.x <= max_w.max(16384) as usize
        && r.origin.y <= max_h.max(16384) as usize
}

extern "C" fn mtl_noop(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    std::ptr::null_mut()
}

extern "C" fn mtl_get_label(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let s = metal_store()
        .lock()
        .unwrap()
        .labels
        .get(&(obj as usize))
        .cloned()
        .unwrap_or_default();
    if s.is_empty() {
        std::ptr::null_mut()
    } else {
        nsstring_from_str(&s)
    }
}

extern "C" fn mtl_set_label(obj: *mut c_void, _: *const c_char, lbl: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let s = read_nsstring(lbl);
    metal_store().lock().unwrap().labels.insert(obj as usize, s);
    std::ptr::null_mut()
}

// ---- CommandBuffer ----

extern "C" fn cmd_render_encoder(obj: *mut c_void, _: *const c_char, desc_ptr: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let cls = objc_getClass(b"ObuntuMTLRenderCommandEncoder\0".as_ptr() as *const c_char);
    let enc = objc_alloc_init(cls);

    let mut st = metal_store().lock().unwrap();
    let mut color_atts = Vec::new();
    let mut depth_att = None;
    let mut width = 0u32;
    let mut height = 0u32;

    if let Some(rpd) = st.render_pass_descs.get(&desc_ptr).cloned() {
        width = rpd.render_target_width;
        height = rpd.render_target_height;
        for &c_obj in &rpd.color_att_objs {
            if c_obj == 0 {
                continue;
            }
            if let Some(ca) = st.render_pass_color_atts.get(&c_obj).cloned() {
                if ca.texture != 0 {
                    if let Some(tex) = st.textures.get(&ca.texture) {
                        if width == 0 { width = tex.desc.width; }
                        if height == 0 { height = tex.desc.height; }
                        if let Some(ref img) = tex.vk_image {
                            let resolve_image = if ca.resolve_texture != 0 {
                                st.textures.get(&ca.resolve_texture).and_then(|rt| rt.vk_image.clone())
                            } else {
                                None
                            };
                            color_atts.push(ColorAttachmentExec {
                                image: img.clone(),
                                resolve_image,
                                load_op: mtl_load_action_to_vk(ca.load_action),
                                store_op: mtl_store_action_to_vk(ca.store_action),
                                clear_color: [
                                    ca.clear_color[0] as f32,
                                    ca.clear_color[1] as f32,
                                    ca.clear_color[2] as f32,
                                    ca.clear_color[3] as f32,
                                ],
                            });
                        }
                    }
                }
            }
        }
        if rpd.depth_att_obj != 0 {
            if let Some(da) = st.render_pass_depth_atts.get(&rpd.depth_att_obj).cloned() {
                if let Some(tex) = st.textures.get(&da.texture) {
                    if width == 0 { width = tex.desc.width; }
                    if height == 0 { height = tex.desc.height; }
                    if let Some(ref img) = tex.vk_image {
                        depth_att = Some(DepthAttachmentExec {
                            image: img.clone(),
                            load_op: mtl_load_action_to_vk(da.load_action),
                            store_op: mtl_store_action_to_vk(da.store_action),
                            clear_depth: da.clear_depth as f32,
                            clear_stencil: 0,
                            // A combined image is attached whole, as the pipelines for this
                            // pass expect; without a stencil attachment its stencil is kept.
                            stencil: (img.aspect & 4 != 0).then_some((0, 0)),
                        });
                    }
                }
            }
        }
        if rpd.stencil_att_obj != 0 {
            if let Some(sa) = st.render_pass_stencil_atts.get(&rpd.stencil_att_obj).cloned() {
                if let Some(tex) = st.textures.get(&sa.texture) {
                    if width == 0 { width = tex.desc.width; }
                    if height == 0 { height = tex.desc.height; }
                    if let Some(ref img) = tex.vk_image {
                        let ops = (mtl_load_action_to_vk(sa.load_action), mtl_store_action_to_vk(sa.store_action));
                        let att = depth_att.get_or_insert_with(|| DepthAttachmentExec {
                            image: img.clone(),
                            load_op: 0,
                            store_op: 0,
                            clear_depth: 1.0,
                            clear_stencil: 0,
                            stencil: None,
                        });
                        att.stencil = Some(ops);
                        att.clear_stencil = sa.clear_stencil;
                    }
                }
            }
        }
    }

    let w = width.max(1);
    let h = height.max(1);
    st.render_encoders.insert(
        enc as usize,
        RenderEncoderObjState {
            cmd_buf_obj: obj as usize,
            ended: false,
            width: w,
            height: h,
            color_attachments: color_atts,
            depth_attachment: depth_att,
            draws: Vec::new(),
            pipeline_obj: 0,
            depth_stencil: DepthStencilExec::default(),
            viewport: [0.0, 0.0, w as f32, h as f32, 0.0, 1.0],
            scissor: [0, 0, w, h],
            cull_mode: 0,
            front_face: 1, // CW default in Metal
            blend_color: [0.0; 4],
            depth_bias: [0.0; 3],
            stencil_ref: [0; 2],
            vs: StageBindingsExec::default(),
            fs: StageBindingsExec::default(),
            label: String::new(),
        },
    );
    enc
}

extern "C" fn cmd_blit_encoder(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let cls = objc_getClass(b"ObuntuMTLBlitCommandEncoder\0".as_ptr() as *const c_char);
    let enc = objc_alloc_init(cls);
    metal_store().lock().unwrap().blit_encoders.insert(
        enc as usize,
        BlitEncoderObjState {
            cmd_buf_obj: obj as usize,
            ended: false,
            ops: Vec::new(),
            label: String::new(),
        },
    );
    enc
}

extern "C" fn cmd_compute_encoder(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let cls = objc_getClass(b"ObuntuMTLComputeCommandEncoder\0".as_ptr() as *const c_char);
    let enc = objc_alloc_init(cls);
    metal_store().lock().unwrap().compute_encoders.insert(
        enc as usize,
        ComputeEncoderObjState {
            cmd_buf_obj: obj as usize,
            ended: false,
            pipeline_obj: 0,
            bindings: StageBindingsExec::default(),
            dispatches: Vec::new(),
            label: String::new(),
        },
    );
    enc
}

extern "C" fn cmd_present_drawable(obj: *mut c_void, _: *const c_char, drawable: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if drawable != 0 {
        metal_store()
            .lock()
            .unwrap()
            .command_buffers
            .entry(obj as usize)
            .or_default()
            .present_drawables
            .push(drawable);
    }
    std::ptr::null_mut()
}

extern "C" fn cmd_enqueue(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = metal_store().lock().unwrap();
    let cb = st.command_buffers.entry(obj as usize).or_default();
    if cb.status == 0 {
        cb.status = 1;
    }
    std::ptr::null_mut()
}

extern "C" fn cmd_commit(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    commit_command_buffer(obj as usize);
    std::ptr::null_mut()
}

extern "C" fn cmd_wait_completed(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = metal_store().lock().unwrap();
    if let Some(cb) = st.command_buffers.get_mut(&(obj as usize)) {
        if cb.status < 4 {
            cb.status = 4;
        }
    }
    std::ptr::null_mut()
}

extern "C" fn cmd_add_scheduled_handler(obj: *mut c_void, _: *const c_char, blk: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if blk != 0 {
        let copied = block_copy(blk as *const c_void) as usize;
        metal_store()
            .lock()
            .unwrap()
            .command_buffers
            .entry(obj as usize)
            .or_default()
            .scheduled_handlers
            .push(if copied != 0 { copied } else { blk });
    }
    std::ptr::null_mut()
}

extern "C" fn cmd_add_completed_handler(obj: *mut c_void, _: *const c_char, blk: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if blk != 0 {
        let copied = block_copy(blk as *const c_void) as usize;
        metal_store()
            .lock()
            .unwrap()
            .command_buffers
            .entry(obj as usize)
            .or_default()
            .completed_handlers
            .push(if copied != 0 { copied } else { blk });
    }
    std::ptr::null_mut()
}

extern "C" fn cmd_status(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store()
        .lock()
        .unwrap()
        .command_buffers
        .get(&(obj as usize))
        .map(|cb| cb.status)
        .unwrap_or(4) as *mut c_void
}

extern "C" fn cmd_encode_signal_event(obj: *mut c_void, _: *const c_char, ev: usize, val: usize, _: usize, _: usize) -> *mut c_void {
    if ev >= 0x1000 {
        metal_store()
            .lock()
            .unwrap()
            .command_buffers
            .entry(obj as usize)
            .or_default()
            .signal_events
            .push((ev, val as u64));
    }
    std::ptr::null_mut()
}

extern "C" fn cmd_encode_wait_event(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    std::ptr::null_mut()
}

extern "C" fn cmd_queue(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store()
        .lock()
        .unwrap()
        .command_buffers
        .get(&(obj as usize))
        .map(|cb| cb.queue_obj)
        .unwrap_or(0) as *mut c_void
}

// ---- RenderCommandEncoder ----

extern "C" fn renc_set_pipeline(obj: *mut c_void, _: *const c_char, pso: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if let Some(enc) = metal_store().lock().unwrap().render_encoders.get_mut(&(obj as usize)) {
        enc.pipeline_obj = pso;
    }
    std::ptr::null_mut()
}

extern "C" fn renc_set_dss(obj: *mut c_void, _: *const c_char, dss: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = metal_store().lock().unwrap();
    let ds = st.depth_stencils.get(&dss).cloned().unwrap_or_default();
    if let Some(enc) = st.render_encoders.get_mut(&(obj as usize)) {
        enc.depth_stencil = ds;
    }
    std::ptr::null_mut()
}

extern "C" fn renc_set_viewport(
    obj: *mut c_void,
    _: *const c_char,
    a0: usize,
    _: usize,
    _: usize,
    _: usize,
    vp_stack: MtlViewport,
) -> *mut c_void {
    let mut st = metal_store().lock().unwrap();
    if let Some(enc) = st.render_encoders.get_mut(&(obj as usize)) {
        // On x86_64 SysV ABI, 48-byte MTLViewport is passed on the stack ([rsp+8..+56]).
        if vp_stack.ox.is_finite()
            && vp_stack.oy.is_finite()
            && vp_stack.w.is_finite()
            && vp_stack.h.is_finite()
            && vp_stack.znear.is_finite()
            && vp_stack.zfar.is_finite()
            && vp_stack.ox.abs() <= 16384.0
            && vp_stack.oy.abs() <= 16384.0
            && vp_stack.w >= 1.0
            && vp_stack.w <= 16384.0
            && vp_stack.h >= 1.0
            && vp_stack.h <= 16384.0
        {
            let znear = (vp_stack.znear as f32).clamp(0.0, 1.0);
            let zfar = if vp_stack.zfar == 0.0 { 1.0 } else { (vp_stack.zfar as f32).clamp(0.0, 1.0) };
            enc.viewport = [vp_stack.ox as f32, vp_stack.oy as f32, vp_stack.w as f32, vp_stack.h as f32, znear, zfar];
            return std::ptr::null_mut();
        }
        // Fallback for ARM64 / pointer-based test callers.
        if a0 >= 0x10000 {
            let v = unsafe { *(a0 as *const [f64; 6]) };
            if v.iter().all(|x| x.is_finite())
                && v[0].abs() <= 16384.0
                && v[1].abs() <= 16384.0
                && v[2] >= 1.0
                && v[2] <= 16384.0
                && v[3] >= 1.0
                && v[3] <= 16384.0
            {
                let znear = (v[4] as f32).clamp(0.0, 1.0);
                let zfar = if v[5] == 0.0 { 1.0 } else { (v[5] as f32).clamp(0.0, 1.0) };
                enc.viewport = [v[0] as f32, v[1] as f32, v[2] as f32, v[3] as f32, znear, zfar];
                return std::ptr::null_mut();
            }
        }
        let r = msg_rect_arg();
        if r[2] >= 1.0 && r[2] <= 16384.0 && r[3] >= 1.0 && r[3] <= 16384.0 && r.iter().all(|x| x.is_finite()) {
            enc.viewport = [r[0] as f32, r[1] as f32, r[2] as f32, r[3] as f32, 0.0, 1.0];
        }
    }
    std::ptr::null_mut()
}

extern "C" fn renc_set_viewports(obj: *mut c_void, _: *const c_char, ptr: usize, count: usize, _: usize, _: usize) -> *mut c_void {
    if ptr >= 0x10000 && count > 0 {
        let vp = unsafe { *(ptr as *const MtlViewport) };
        renc_set_viewport(obj, std::ptr::null(), 0, 0, 0, 0, vp);
    }
    std::ptr::null_mut()
}

extern "C" fn renc_set_scissor(
    obj: *mut c_void,
    _: *const c_char,
    a0: usize,
    a1: usize,
    a2: usize,
    a3: usize,
    sr_stack: MtlScissorRect,
) -> *mut c_void {
    let mut st = metal_store().lock().unwrap();
    if let Some(enc) = st.render_encoders.get_mut(&(obj as usize)) {
        // On x86_64 SysV ABI, 32-byte MTLScissorRect is passed on the stack ([rsp+8..+40]).
        if sr_stack.x < enc.width as usize
            && sr_stack.y < enc.height as usize
            && sr_stack.w > 0
            && sr_stack.w <= 16384
            && sr_stack.h > 0
            && sr_stack.h <= 16384
        {
            enc.scissor = [sr_stack.x as u32, sr_stack.y as u32, sr_stack.w as u32, sr_stack.h as u32];
            return std::ptr::null_mut();
        }
        // Fallback for ARM64 pointer-in-a0 or register-based unit tests.
        let (x, y, w, h) = if a0 >= 0x10000 {
            let raw = unsafe { *(a0 as *const [usize; 4]) };
            if raw[0] < enc.width as usize
                && raw[1] < enc.height as usize
                && raw[2] > 0
                && raw[2] <= 16384
                && raw[3] > 0
                && raw[3] <= 16384
            {
                (raw[0] as u32, raw[1] as u32, raw[2] as u32, raw[3] as u32)
            } else {
                return std::ptr::null_mut();
            }
        } else if a0 < enc.width as usize && a1 < enc.height as usize && a2 > 0 && a2 <= 16384 && a3 > 0 && a3 <= 16384 {
            (a0 as u32, a1 as u32, a2 as u32, a3 as u32)
        } else {
            return std::ptr::null_mut();
        };
        if w > 0 && h > 0 {
            enc.scissor = [x, y, w, h];
        }
    }
    std::ptr::null_mut()
}

extern "C" fn renc_set_scissors(obj: *mut c_void, _: *const c_char, ptr: usize, count: usize, _: usize, _: usize) -> *mut c_void {
    if ptr >= 0x10000 && count > 0 {
        let sr = unsafe { *(ptr as *const MtlScissorRect) };
        renc_set_scissor(obj, std::ptr::null(), 0, 0, 0, 0, sr);
    }
    std::ptr::null_mut()
}

extern "C" fn renc_set_cull(obj: *mut c_void, _: *const c_char, mode: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if let Some(enc) = metal_store().lock().unwrap().render_encoders.get_mut(&(obj as usize)) {
        enc.cull_mode = mtl_cull_and_front(mode as u32, 0).0;
    }
    std::ptr::null_mut()
}

extern "C" fn renc_set_winding(obj: *mut c_void, _: *const c_char, w: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if let Some(enc) = metal_store().lock().unwrap().render_encoders.get_mut(&(obj as usize)) {
        enc.front_face = mtl_cull_and_front(0, w as u32).1;
    }
    std::ptr::null_mut()
}

extern "C" fn renc_set_depth_bias(obj: *mut c_void, _: *const c_char, a0: usize, a1: usize, a2: usize, _: usize) -> *mut c_void {
    if let Some(enc) = metal_store().lock().unwrap().render_encoders.get_mut(&(obj as usize)) {
        enc.depth_bias = [read_f32(0, a0), read_f32(1, a1), read_f32(2, a2)];
    }
    std::ptr::null_mut()
}

extern "C" fn renc_set_stencil_ref(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if let Some(enc) = metal_store().lock().unwrap().render_encoders.get_mut(&(obj as usize)) {
        enc.stencil_ref = [v as u32; 2];
    }
    std::ptr::null_mut()
}

/// `setStencilFrontReferenceValue:backReferenceValue:`.
extern "C" fn renc_set_stencil_refs(obj: *mut c_void, _: *const c_char, front: usize, back: usize, _: usize, _: usize) -> *mut c_void {
    if let Some(enc) = metal_store().lock().unwrap().render_encoders.get_mut(&(obj as usize)) {
        enc.stencil_ref = [front as u32, back as u32];
    }
    std::ptr::null_mut()
}

extern "C" fn renc_set_blend_color(obj: *mut c_void, _: *const c_char, a0: usize, a1: usize, a2: usize, a3: usize) -> *mut c_void {
    if let Some(enc) = metal_store().lock().unwrap().render_encoders.get_mut(&(obj as usize)) {
        enc.blend_color = [read_f32(0, a0), read_f32(1, a1), read_f32(2, a2), read_f32(3, a3)];
    }
    std::ptr::null_mut()
}

extern "C" fn renc_set_vs_buf(obj: *mut c_void, _: *const c_char, buf: usize, off: usize, idx: usize, _: usize) -> *mut c_void {
    if idx >= MAX_STAGE_BUFFERS { return std::ptr::null_mut(); }
    let mut st = metal_store().lock().unwrap();
    let bind = make_buffer_bind(&st, buf, off);
    if let Some(enc) = st.render_encoders.get_mut(&(obj as usize)) {
        enc.vs.buffers[idx] = bind;
    }
    std::ptr::null_mut()
}

extern "C" fn renc_set_vs_buf_off(obj: *mut c_void, _: *const c_char, off: usize, idx: usize, _: usize, _: usize) -> *mut c_void {
    if idx >= MAX_STAGE_BUFFERS { return std::ptr::null_mut(); }
    if let Some(enc) = metal_store().lock().unwrap().render_encoders.get_mut(&(obj as usize)) {
        if let Some(BufferBind::Vk { offset, range, .. }) = enc.vs.buffers[idx].as_mut() {
            let total = offset.saturating_add(*range);
            let new_off = (off as u64).min(total);
            *offset = new_off;
            *range = total.saturating_sub(new_off);
        }
    }
    std::ptr::null_mut()
}

extern "C" fn renc_set_vs_bytes(obj: *mut c_void, _: *const c_char, bytes: usize, len: usize, idx: usize, _: usize) -> *mut c_void {
    if idx >= MAX_STAGE_BUFFERS || bytes == 0 || len == 0 { return std::ptr::null_mut(); }
    let data = unsafe { std::slice::from_raw_parts(bytes as *const u8, len.min(64 * 1024)).to_vec() };
    if let Some(enc) = metal_store().lock().unwrap().render_encoders.get_mut(&(obj as usize)) {
        enc.vs.buffers[idx] = Some(BufferBind::Inline(data));
    }
    std::ptr::null_mut()
}

extern "C" fn renc_set_vs_tex(obj: *mut c_void, _: *const c_char, tex: usize, idx: usize, _: usize, _: usize) -> *mut c_void {
    if idx >= MAX_STAGE_TEXTURES { return std::ptr::null_mut(); }
    let mut st = metal_store().lock().unwrap();
    let img = st.textures.get(&tex).and_then(|t| t.vk_image.clone());
    if let Some(enc) = st.render_encoders.get_mut(&(obj as usize)) {
        enc.vs.textures[idx] = img;
    }
    std::ptr::null_mut()
}

extern "C" fn renc_set_vs_samp(obj: *mut c_void, _: *const c_char, samp: usize, idx: usize, _: usize, _: usize) -> *mut c_void {
    if idx >= MAX_STAGE_SAMPLERS { return std::ptr::null_mut(); }
    let mut st = metal_store().lock().unwrap();
    let s = st.samplers.get(&samp).cloned();
    if let Some(enc) = st.render_encoders.get_mut(&(obj as usize)) {
        enc.vs.samplers[idx] = s;
    }
    std::ptr::null_mut()
}

extern "C" fn renc_set_fs_buf(obj: *mut c_void, _: *const c_char, buf: usize, off: usize, idx: usize, _: usize) -> *mut c_void {
    if idx >= MAX_STAGE_BUFFERS { return std::ptr::null_mut(); }
    let mut st = metal_store().lock().unwrap();
    let bind = make_buffer_bind(&st, buf, off);
    if let Some(enc) = st.render_encoders.get_mut(&(obj as usize)) {
        enc.fs.buffers[idx] = bind;
    }
    std::ptr::null_mut()
}

extern "C" fn renc_set_fs_buf_off(obj: *mut c_void, _: *const c_char, off: usize, idx: usize, _: usize, _: usize) -> *mut c_void {
    if idx >= MAX_STAGE_BUFFERS { return std::ptr::null_mut(); }
    if let Some(enc) = metal_store().lock().unwrap().render_encoders.get_mut(&(obj as usize)) {
        if let Some(BufferBind::Vk { offset, range, .. }) = enc.fs.buffers[idx].as_mut() {
            let total = offset.saturating_add(*range);
            let new_off = (off as u64).min(total);
            *offset = new_off;
            *range = total.saturating_sub(new_off);
        }
    }
    std::ptr::null_mut()
}

extern "C" fn renc_set_fs_bytes(obj: *mut c_void, _: *const c_char, bytes: usize, len: usize, idx: usize, _: usize) -> *mut c_void {
    if idx >= MAX_STAGE_BUFFERS || bytes == 0 || len == 0 { return std::ptr::null_mut(); }
    let data = unsafe { std::slice::from_raw_parts(bytes as *const u8, len.min(64 * 1024)).to_vec() };
    if let Some(enc) = metal_store().lock().unwrap().render_encoders.get_mut(&(obj as usize)) {
        enc.fs.buffers[idx] = Some(BufferBind::Inline(data));
    }
    std::ptr::null_mut()
}

extern "C" fn renc_set_fs_tex(obj: *mut c_void, _: *const c_char, tex: usize, idx: usize, _: usize, _: usize) -> *mut c_void {
    if idx >= MAX_STAGE_TEXTURES { return std::ptr::null_mut(); }
    let mut st = metal_store().lock().unwrap();
    let img = st.textures.get(&tex).and_then(|t| t.vk_image.clone());
    if let Some(enc) = st.render_encoders.get_mut(&(obj as usize)) {
        enc.fs.textures[idx] = img;
    }
    std::ptr::null_mut()
}

extern "C" fn renc_set_fs_samp(obj: *mut c_void, _: *const c_char, samp: usize, idx: usize, _: usize, _: usize) -> *mut c_void {
    if idx >= MAX_STAGE_SAMPLERS { return std::ptr::null_mut(); }
    let mut st = metal_store().lock().unwrap();
    let s = st.samplers.get(&samp).cloned();
    if let Some(enc) = st.render_encoders.get_mut(&(obj as usize)) {
        enc.fs.samplers[idx] = s;
    }
    std::ptr::null_mut()
}

extern "C" fn renc_set_vs_bufs_range(obj: *mut c_void, _: *const c_char, bufs: usize, offs: usize, loc: usize, len: usize) -> *mut c_void {
    if bufs < 0x1000 { return std::ptr::null_mut(); }
    let mut st = metal_store().lock().unwrap();
    let mut binds = Vec::new();
    for i in 0..len.min(MAX_STAGE_BUFFERS) {
        let b = unsafe { *((bufs as *const usize).add(i)) };
        let o = if offs >= 0x1000 { unsafe { *((offs as *const usize).add(i)) } } else { 0 };
        binds.push((loc + i, make_buffer_bind(&st, b, o)));
    }
    if let Some(enc) = st.render_encoders.get_mut(&(obj as usize)) {
        for (slot, bind) in binds {
            if slot < MAX_STAGE_BUFFERS {
                enc.vs.buffers[slot] = bind;
            }
        }
    }
    std::ptr::null_mut()
}

extern "C" fn renc_set_fs_bufs_range(obj: *mut c_void, _: *const c_char, bufs: usize, offs: usize, loc: usize, len: usize) -> *mut c_void {
    if bufs < 0x1000 { return std::ptr::null_mut(); }
    let mut st = metal_store().lock().unwrap();
    let mut binds = Vec::new();
    for i in 0..len.min(MAX_STAGE_BUFFERS) {
        let b = unsafe { *((bufs as *const usize).add(i)) };
        let o = if offs >= 0x1000 { unsafe { *((offs as *const usize).add(i)) } } else { 0 };
        binds.push((loc + i, make_buffer_bind(&st, b, o)));
    }
    if let Some(enc) = st.render_encoders.get_mut(&(obj as usize)) {
        for (slot, bind) in binds {
            if slot < MAX_STAGE_BUFFERS {
                enc.fs.buffers[slot] = bind;
            }
        }
    }
    std::ptr::null_mut()
}

extern "C" fn renc_set_vs_texs_range(obj: *mut c_void, _: *const c_char, texs: usize, loc: usize, len: usize, _: usize) -> *mut c_void {
    if texs < 0x1000 { return std::ptr::null_mut(); }
    let mut st = metal_store().lock().unwrap();
    let mut imgs = Vec::new();
    for i in 0..len.min(MAX_STAGE_TEXTURES) {
        let t = unsafe { *((texs as *const usize).add(i)) };
        imgs.push((loc + i, st.textures.get(&t).and_then(|tx| tx.vk_image.clone())));
    }
    if let Some(enc) = st.render_encoders.get_mut(&(obj as usize)) {
        for (slot, img) in imgs {
            if slot < MAX_STAGE_TEXTURES {
                enc.vs.textures[slot] = img;
            }
        }
    }
    std::ptr::null_mut()
}

extern "C" fn renc_set_fs_texs_range(obj: *mut c_void, _: *const c_char, texs: usize, loc: usize, len: usize, _: usize) -> *mut c_void {
    if texs < 0x1000 { return std::ptr::null_mut(); }
    let mut st = metal_store().lock().unwrap();
    let mut imgs = Vec::new();
    for i in 0..len.min(MAX_STAGE_TEXTURES) {
        let t = unsafe { *((texs as *const usize).add(i)) };
        imgs.push((loc + i, st.textures.get(&t).and_then(|tx| tx.vk_image.clone())));
    }
    if let Some(enc) = st.render_encoders.get_mut(&(obj as usize)) {
        for (slot, img) in imgs {
            if slot < MAX_STAGE_TEXTURES {
                enc.fs.textures[slot] = img;
            }
        }
    }
    std::ptr::null_mut()
}

extern "C" fn renc_set_vs_samps_range(obj: *mut c_void, _: *const c_char, samps: usize, loc: usize, len: usize, _: usize) -> *mut c_void {
    if samps < 0x1000 { return std::ptr::null_mut(); }
    let mut st = metal_store().lock().unwrap();
    let mut ss = Vec::new();
    for i in 0..len.min(MAX_STAGE_SAMPLERS) {
        let s = unsafe { *((samps as *const usize).add(i)) };
        ss.push((loc + i, st.samplers.get(&s).cloned()));
    }
    if let Some(enc) = st.render_encoders.get_mut(&(obj as usize)) {
        for (slot, s) in ss {
            if slot < MAX_STAGE_SAMPLERS {
                enc.vs.samplers[slot] = s;
            }
        }
    }
    std::ptr::null_mut()
}

extern "C" fn renc_set_fs_samps_range(obj: *mut c_void, _: *const c_char, samps: usize, loc: usize, len: usize, _: usize) -> *mut c_void {
    if samps < 0x1000 { return std::ptr::null_mut(); }
    let mut st = metal_store().lock().unwrap();
    let mut ss = Vec::new();
    for i in 0..len.min(MAX_STAGE_SAMPLERS) {
        let s = unsafe { *((samps as *const usize).add(i)) };
        ss.push((loc + i, st.samplers.get(&s).cloned()));
    }
    if let Some(enc) = st.render_encoders.get_mut(&(obj as usize)) {
        for (slot, s) in ss {
            if slot < MAX_STAGE_SAMPLERS {
                enc.fs.samplers[slot] = s;
            }
        }
    }
    std::ptr::null_mut()
}

fn record_draw_call(enc_obj: usize, prim: u32, kind: DrawKind) {
    let mut st = metal_store().lock().unwrap();
    let (pso_obj, color_fmts, depth_fmt, samples) = match st.render_encoders.get(&enc_obj) {
        Some(e) if !e.ended => (
            e.pipeline_obj,
            e.color_attachments.iter().map(|c| c.image.vk_format).collect::<Vec<u32>>(),
            e.depth_attachment.as_ref().map(|d| d.image.vk_format).unwrap_or(0),
            e.color_attachments
                .first()
                .map(|c| c.image.sample_count)
                .or_else(|| e.depth_attachment.as_ref().map(|d| d.image.sample_count))
                .unwrap_or(1),
        ),
        _ => return,
    };
    let vk_topo = mtl_prim_to_vk(prim);
    let (vk_pipe, vbinds) = match st.render_pipelines.get_mut(&pso_obj) {
        Some(pso) => (pso.pipeline_for_pass(vk_topo, &color_fmts, depth_fmt, samples), pso.vertex_bindings.clone()),
        None => (0, Vec::new()),
    };
    if let Some(enc) = st.render_encoders.get_mut(&enc_obj) {
        let call = DrawCallExec {
            pipeline: vk_pipe,
            topology: vk_topo,
            vertex_bindings: vbinds,
            viewport: enc.viewport,
            scissor: enc.scissor,
            cull_mode: enc.cull_mode,
            front_face: enc.front_face,
            blend_color: enc.blend_color,
            depth_bias: enc.depth_bias,
            stencil_ref: enc.stencil_ref,
            depth_stencil: enc.depth_stencil.clone(),
            vs: enc.vs.clone(),
            fs: enc.fs.clone(),
            kind,
        };
        enc.draws.push(call);
    }
}

extern "C" fn renc_draw_prim_3(obj: *mut c_void, _: *const c_char, prim: usize, vstart: usize, vcount: usize, _: usize) -> *mut c_void {
    record_draw_call(
        obj as usize,
        prim as u32,
        DrawKind::Direct {
            vertex_start: vstart as u32,
            vertex_count: vcount as u32,
            instance_count: 1,
            base_instance: 0,
        },
    );
    std::ptr::null_mut()
}

extern "C" fn renc_draw_prim_4(obj: *mut c_void, _: *const c_char, prim: usize, vstart: usize, vcount: usize, icount: usize) -> *mut c_void {
    let instances = icount as u32;
    record_draw_call(
        obj as usize,
        prim as u32,
        DrawKind::Direct {
            vertex_start: vstart as u32,
            vertex_count: vcount as u32,
            instance_count: instances,
            base_instance: 0,
        },
    );
    std::ptr::null_mut()
}

extern "C" fn renc_draw_prim_5(
    obj: *mut c_void,
    _: *const c_char,
    prim: usize,
    vstart: usize,
    vcount: usize,
    icount: usize,
    base_inst: usize,
) -> *mut c_void {
    let instances = icount as u32;
    let bi = if base_inst < 10_000_000 { base_inst as u32 } else { 0 };
    record_draw_call(
        obj as usize,
        prim as u32,
        DrawKind::Direct {
            vertex_start: vstart as u32,
            vertex_count: vcount as u32,
            instance_count: instances,
            base_instance: bi,
        },
    );
    std::ptr::null_mut()
}

fn record_indexed_inner(
    obj: *mut c_void,
    prim: usize,
    icount: usize,
    itype: usize,
    ibuf: usize,
    ibuf_off: usize,
    inst_count: usize,
    base_vertex: isize,
    base_instance: usize,
) -> *mut c_void {
    let (vk_ibuf, buf_len) = metal_store()
        .lock()
        .unwrap()
        .buffers
        .get(&ibuf)
        .map(|b| (b.vk_buffer(), b.length))
        .unwrap_or((0, 0));
    let safe_off = if ibuf_off < buf_len { ibuf_off as u64 } else { 0 };
    let safe_inst = inst_count as u32;
    let safe_bv = if (-10_000_000..=10_000_000).contains(&base_vertex) { base_vertex as i32 } else { 0 };
    let safe_bi = if base_instance < 10_000_000 { base_instance as u32 } else { 0 };
    record_draw_call(
        obj as usize,
        prim as u32,
        DrawKind::Indexed {
            index_buffer: vk_ibuf,
            index_offset: safe_off,
            index_type: if itype == 1 { 1 } else { 0 }, // 0=UInt16, 1=UInt32
            index_count: icount as u32,
            instance_count: safe_inst,
            base_vertex: safe_bv,
            base_instance: safe_bi,
        },
    );
    std::ptr::null_mut()
}

extern "C" fn renc_draw_indexed_5(
    obj: *mut c_void,
    _: *const c_char,
    prim: usize,
    icount: usize,
    itype: usize,
    ibuf: usize,
    ibuf_off: usize,
) -> *mut c_void {
    record_indexed_inner(obj, prim, icount, itype, ibuf, ibuf_off, 1, 0, 0)
}

extern "C" fn renc_draw_indexed_6(
    obj: *mut c_void,
    _: *const c_char,
    prim: usize,
    icount: usize,
    itype: usize,
    ibuf: usize,
    ibuf_off: usize,
    inst_count: usize,
) -> *mut c_void {
    record_indexed_inner(obj, prim, icount, itype, ibuf, ibuf_off, inst_count, 0, 0)
}

extern "C" fn renc_draw_indexed_8(
    obj: *mut c_void,
    _: *const c_char,
    prim: usize,
    icount: usize,
    itype: usize,
    ibuf: usize,
    ibuf_off: usize,
    inst_count: usize,
    base_vertex: isize,
    base_instance: usize,
) -> *mut c_void {
    record_indexed_inner(obj, prim, icount, itype, ibuf, ibuf_off, inst_count, base_vertex, base_instance)
}

fn trace_indirect(buf: usize, offset: usize, words: usize) {
    if std::env::var_os("OBUNTU_MAC_TRACE_METAL").is_some() {
        let ptr = metal_store().lock().unwrap().buffers.get(&buf).map(|b| b.mapped_ptr()).unwrap_or(0);
        if ptr != 0 {
            TRACED_INDIRECT.lock().unwrap().push((ptr + offset, words));
        }
    }
}

/// `drawPrimitives:indirectBuffer:indirectBufferOffset:`.
extern "C" fn renc_draw_indirect(obj: *mut c_void, _: *const c_char, prim: usize, buf: usize, offset: usize, _: usize) -> *mut c_void {
    let arguments = metal_store().lock().unwrap().buffers.get(&buf).map(|b| b.vk_buffer()).unwrap_or(0);
    trace_indirect(buf, offset, 4);
    if arguments != 0 {
        record_draw_call(obj as usize, prim as u32, DrawKind::Indirect { arguments, offset: offset as u64 });
    }
    std::ptr::null_mut()
}

/// `drawIndexedPrimitives:indexType:indexBuffer:indexBufferOffset:indirectBuffer:indirectBufferOffset:`.
extern "C" fn renc_draw_indexed_indirect(
    obj: *mut c_void,
    _: *const c_char,
    prim: usize,
    index_type: usize,
    index_buf: usize,
    index_offset: usize,
    buf: usize,
    offset: usize,
) -> *mut c_void {
    let (index_buffer, arguments) = {
        let st = metal_store().lock().unwrap();
        let vk = |b: usize| st.buffers.get(&b).map(|b| b.vk_buffer()).unwrap_or(0);
        (vk(index_buf), vk(buf))
    };
    trace_indirect(buf, offset, 5);
    if index_buffer != 0 && arguments != 0 {
        let kind = DrawKind::IndexedIndirect {
            index_buffer,
            index_offset: index_offset as u64,
            index_type: u32::from(index_type == 1),
            arguments,
            offset: offset as u64,
        };
        record_draw_call(obj as usize, prim as u32, kind);
    }
    std::ptr::null_mut()
}

extern "C" fn renc_end_encoding(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = metal_store().lock().unwrap();
    if let Some(enc) = st.render_encoders.get_mut(&(obj as usize)) {
        if enc.ended {
            return std::ptr::null_mut();
        }
        enc.ended = true;
        let cmd_obj = enc.cmd_buf_obj;
        let pass = RenderPassExec {
            width: enc.width,
            height: enc.height,
            color_attachments: std::mem::take(&mut enc.color_attachments),
            depth_attachment: enc.depth_attachment.take(),
            draws: std::mem::take(&mut enc.draws),
        };
        if !pass.color_attachments.is_empty() || pass.depth_attachment.is_some() {
            st.command_buffers
                .entry(cmd_obj)
                .or_default()
                .passes
                .push(RecordedPass::Render(pass));
        }
    }
    std::ptr::null_mut()
}

// ---- BlitCommandEncoder ----

extern "C" fn benc_copy_buf_to_buf(
    obj: *mut c_void,
    _: *const c_char,
    src: usize,
    src_off: usize,
    dst: usize,
    dst_off: usize,
    size_stack: usize,
) -> *mut c_void {
    let mut st = metal_store().lock().unwrap();
    let max_avail = match (st.buffers.get(&src), st.buffers.get(&dst)) {
        (Some(sb), Some(db)) => sb.length.saturating_sub(src_off).min(db.length.saturating_sub(dst_off)),
        _ => 0,
    };
    let copy_sz = if size_stack > 0 && size_stack <= max_avail {
        size_stack as u64
    } else {
        0
    };
    if let Some(enc) = st.blit_encoders.get_mut(&(obj as usize)) {
        enc.ops.push(BlitOp::CopyBufToBuf {
            src_buf_obj: src,
            src_off: src_off as u64,
            dst_buf_obj: dst,
            dst_off: dst_off as u64,
            size: copy_sz,
        });
    }
    std::ptr::null_mut()
}

extern "C" fn benc_copy_tex_to_tex_simple(obj: *mut c_void, _: *const c_char, src: usize, dst: usize, _: usize, _: usize) -> *mut c_void {
    if std::env::var_os("OBUNTU_MAC_TRACE_METAL").is_some() {
        eprintln!("[metal-blit] copyFromTexture:toTexture: src=0x{:x} dst=0x{:x}", src, dst);
    }
    if let Some(enc) = metal_store().lock().unwrap().blit_encoders.get_mut(&(obj as usize)) {
        enc.ops.push(BlitOp::CopyTexToTex {
            src_tex_obj: src,
            src_x: 0,
            src_y: 0,
            src_mip: 0,
            src_slice: 0,
            dst_tex_obj: dst,
            dst_x: 0,
            dst_y: 0,
            dst_mip: 0,
            dst_slice: 0,
            w: 0,
            h: 0,
        });
    }
    std::ptr::null_mut()
}

extern "C" fn benc_copy_tex_to_tex_sl(obj: *mut c_void, _: *const c_char, src: usize, src_slice: usize, src_level: usize, dst: usize) -> *mut c_void {
    if std::env::var_os("OBUNTU_MAC_TRACE_METAL").is_some() {
        eprintln!("[metal-blit] copyFromTexture:slice:level:toTexture: src=0x{:x} dst=0x{:x}", src, dst);
    }
    if let Some(enc) = metal_store().lock().unwrap().blit_encoders.get_mut(&(obj as usize)) {
        enc.ops.push(BlitOp::CopyTexToTex {
            src_tex_obj: src,
            src_x: 0,
            src_y: 0,
            src_mip: src_level as u32,
            src_slice: src_slice as u32,
            dst_tex_obj: dst,
            dst_x: 0,
            dst_y: 0,
            dst_mip: 0,
            dst_slice: 0,
            w: 0,
            h: 0,
        });
    }
    std::ptr::null_mut()
}

extern "C" fn benc_copy_tex_to_tex_9(
    obj: *mut c_void,
    _: *const c_char,
    src: usize,
    src_slice: usize,
    src_level: usize,
    a3: usize,
    src_origin: MtlOrigin,
    src_size: MtlSize,
    dst_slice: usize,
    dst_level: usize,
    dst_origin: MtlOrigin,
) -> *mut c_void {
    let mut st = metal_store().lock().unwrap();
    let dst_opt = if st.textures.contains_key(&a3) {
        Some(a3)
    } else if st.textures.contains_key(&src_slice) {
        Some(src_slice)
    } else {
        None
    };
    let (sx, sy, sw, sh, dx, dy, ds, dl) = if src_size.width > 0
        && src_size.width <= 16384
        && src_size.height > 0
        && src_size.height <= 16384
        && src_origin.x < 16384
        && src_origin.y < 16384
        && dst_origin.x < 16384
        && dst_origin.y < 16384
        && dst_slice < 2048
        && dst_level < 32
    {
        (
            src_origin.x as u32,
            src_origin.y as u32,
            src_size.width as u32,
            src_size.height as u32,
            dst_origin.x as u32,
            dst_origin.y as u32,
            dst_slice as u32,
            dst_level as u32,
        )
    } else {
        (0, 0, 0, 0, 0, 0, 0, 0)
    };
    if std::env::var_os("OBUNTU_MAC_TRACE_METAL").is_some() {
        static LOG_N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        if LOG_N.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 16 {
            eprintln!(
                "[metal-blit-9] src=0x{:x} ({},{} {}x{} sl={} lvl={}) -> dst={:?} ({},{} sl={} lvl={})",
                src, sx, sy, sw, sh, src_slice, src_level, dst_opt, dx, dy, ds, dl
            );
        }
    }
    if let Some(dst) = dst_opt {
        if let Some(enc) = st.blit_encoders.get_mut(&(obj as usize)) {
            enc.ops.push(BlitOp::CopyTexToTex {
                src_tex_obj: src,
                src_x: sx,
                src_y: sy,
                src_mip: (src_level as u32).min(31),
                src_slice: if src_slice < 2048 { src_slice as u32 } else { 0 },
                dst_tex_obj: dst,
                dst_x: dx,
                dst_y: dy,
                dst_mip: dl,
                dst_slice: ds,
                w: sw,
                h: sh,
            });
        }
    }
    std::ptr::null_mut()
}

extern "C" fn benc_copy_buf_to_tex(
    obj: *mut c_void,
    _: *const c_char,
    src_buf: usize,
    src_off: usize,
    src_bpr: usize,
    src_bpi_or_dst: usize,
    src_size: MtlSize,
    dst_tex_stack: usize,
    dst_slice: usize,
    dst_level: usize,
    dst_origin: MtlOrigin,
) -> *mut c_void {
    let mut st = metal_store().lock().unwrap();
    // Real x86_64 SysV ABI: dst_tex is on stack at [rsp+32]; fallback to 4-arg test shorthand in a3.
    let (dst_tex, bpi, dx, dy, w, h, mip, slice) = if st.textures.contains_key(&dst_tex_stack) {
        let valid_sz = src_size.width > 0
            && src_size.width <= 16384
            && src_size.height > 0
            && src_size.height <= 16384;
        let valid_orig = dst_origin.x < 16384 && dst_origin.y < 16384;
        (
            dst_tex_stack,
            src_bpi_or_dst as u32,
            if valid_orig { dst_origin.x as u32 } else { 0 },
            if valid_orig { dst_origin.y as u32 } else { 0 },
            if valid_sz { src_size.width as u32 } else { 0 },
            if valid_sz { src_size.height as u32 } else { 0 },
            if dst_level < 32 { dst_level as u32 } else { 0 },
            if dst_slice < 2048 { dst_slice as u32 } else { 0 },
        )
    } else if st.textures.contains_key(&src_bpi_or_dst) {
        (src_bpi_or_dst, 0, 0, 0, 0, 0, 0, 0)
    } else {
        (0, 0, 0, 0, 0, 0, 0, 0)
    };
    if std::env::var_os("OBUNTU_MAC_TRACE_METAL").is_some() {
        static LOG_N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        if LOG_N.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 16 {
            let tfmt = st.textures.get(&dst_tex).map(|t| (t.desc.pixel_format, t.desc.width, t.desc.height));
            eprintln!(
                "[metal-buf2tex] buf=0x{:x} off={} bpr={} bpi={} sz={}x{} -> tex=0x{:x} {:?} dst=({},{}) mip={} sl={}",
                src_buf, src_off, src_bpr, bpi, w, h, dst_tex, tfmt, dx, dy, mip, slice
            );
        }
    }
    if dst_tex != 0 {
        if let Some(enc) = st.blit_encoders.get_mut(&(obj as usize)) {
            enc.ops.push(BlitOp::CopyBufToTex {
                src_buf_obj: src_buf,
                src_off: src_off as u64,
                src_bpr: src_bpr as u32,
                src_bpi: bpi,
                dst_tex_obj: dst_tex,
                dst_x: dx,
                dst_y: dy,
                w,
                h,
                dst_mip: mip,
                dst_slice: slice,
            });
        }
    }
    std::ptr::null_mut()
}

extern "C" fn benc_copy_tex_to_buf(
    obj: *mut c_void,
    _: *const c_char,
    src_tex: usize,
    src_slice: usize,
    src_level: usize,
    dst_buf: usize,
    src_origin: MtlOrigin,
    src_size: MtlSize,
    dst_off: usize,
    dst_bpr: usize,
    dst_bpi: usize,
) -> *mut c_void {
    let mut st = metal_store().lock().unwrap();
    if st.textures.contains_key(&src_tex) && st.buffers.contains_key(&dst_buf) {
        let valid_sz = src_size.width > 0
            && src_size.width <= 16384
            && src_size.height > 0
            && src_size.height <= 16384
            && src_origin.x < 16384
            && src_origin.y < 16384;
        let dbuf_len = st.buffers.get(&dst_buf).map(|b| b.length).unwrap_or(0);
        if let Some(enc) = st.blit_encoders.get_mut(&(obj as usize)) {
            enc.ops.push(BlitOp::CopyTexToBuf {
                src_tex_obj: src_tex,
                src_x: if valid_sz { src_origin.x as u32 } else { 0 },
                src_y: if valid_sz { src_origin.y as u32 } else { 0 },
                w: if valid_sz { src_size.width as u32 } else { 0 },
                h: if valid_sz { src_size.height as u32 } else { 0 },
                src_mip: if src_level < 32 { src_level as u32 } else { 0 },
                src_slice: if src_slice < 2048 { src_slice as u32 } else { 0 },
                dst_buf_obj: dst_buf,
                dst_off: if valid_sz && dst_off < dbuf_len { dst_off as u64 } else { 0 },
                dst_bpr: if valid_sz && dst_bpr <= 1024 * 1024 { dst_bpr as u32 } else { 0 },
                dst_bpi: if valid_sz && dst_bpi <= 256 * 1024 * 1024 { dst_bpi as u32 } else { 0 },
            });
        }
    }
    std::ptr::null_mut()
}

extern "C" fn benc_fill_buffer(obj: *mut c_void, _: *const c_char, buf: usize, loc: usize, len: usize, val: usize) -> *mut c_void {
    if let Some(enc) = metal_store().lock().unwrap().blit_encoders.get_mut(&(obj as usize)) {
        enc.ops.push(BlitOp::FillBuf {
            dst_buf_obj: buf,
            offset: loc as u64,
            length: len as u64,
            value: (val & 0xff) as u8,
        });
    }
    std::ptr::null_mut()
}

extern "C" fn benc_gen_mipmaps(obj: *mut c_void, _: *const c_char, tex: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if let Some(enc) = metal_store().lock().unwrap().blit_encoders.get_mut(&(obj as usize)) {
        enc.ops.push(BlitOp::GenMipmaps { tex_obj: tex });
    }
    std::ptr::null_mut()
}

extern "C" fn benc_end_encoding(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = metal_store().lock().unwrap();
    if let Some(enc) = st.blit_encoders.get_mut(&(obj as usize)) {
        if enc.ended {
            return std::ptr::null_mut();
        }
        enc.ended = true;
        let cmd_obj = enc.cmd_buf_obj;
        let ops = std::mem::take(&mut enc.ops);
        if !ops.is_empty() {
            st.command_buffers
                .entry(cmd_obj)
                .or_default()
                .passes
                .push(RecordedPass::Blit(ops));
        }
    }
    std::ptr::null_mut()
}

// ---- ComputeCommandEncoder ----

extern "C" fn cenc_set_pipeline(obj: *mut c_void, _: *const c_char, pso: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if let Some(enc) = metal_store().lock().unwrap().compute_encoders.get_mut(&(obj as usize)) {
        enc.pipeline_obj = pso;
    }
    std::ptr::null_mut()
}

extern "C" fn cenc_set_buf(obj: *mut c_void, _: *const c_char, buf: usize, off: usize, idx: usize, _: usize) -> *mut c_void {
    if idx >= MAX_STAGE_BUFFERS { return std::ptr::null_mut(); }
    let mut st = metal_store().lock().unwrap();
    let bind = make_buffer_bind(&st, buf, off);
    if let Some(enc) = st.compute_encoders.get_mut(&(obj as usize)) {
        enc.bindings.buffers[idx] = bind;
    }
    std::ptr::null_mut()
}

extern "C" fn cenc_set_buf_off(obj: *mut c_void, _: *const c_char, off: usize, idx: usize, _: usize, _: usize) -> *mut c_void {
    if idx >= MAX_STAGE_BUFFERS { return std::ptr::null_mut(); }
    if let Some(enc) = metal_store().lock().unwrap().compute_encoders.get_mut(&(obj as usize)) {
        if let Some(BufferBind::Vk { offset, range, .. }) = enc.bindings.buffers[idx].as_mut() {
            let total = offset.saturating_add(*range);
            let new_off = (off as u64).min(total);
            *offset = new_off;
            *range = total.saturating_sub(new_off);
        }
    }
    std::ptr::null_mut()
}

extern "C" fn cenc_set_bytes(obj: *mut c_void, _: *const c_char, bytes: usize, len: usize, idx: usize, _: usize) -> *mut c_void {
    if idx >= MAX_STAGE_BUFFERS || bytes == 0 || len == 0 { return std::ptr::null_mut(); }
    let data = unsafe { std::slice::from_raw_parts(bytes as *const u8, len.min(64 * 1024)).to_vec() };
    if let Some(enc) = metal_store().lock().unwrap().compute_encoders.get_mut(&(obj as usize)) {
        enc.bindings.buffers[idx] = Some(BufferBind::Inline(data));
    }
    std::ptr::null_mut()
}

extern "C" fn cenc_set_tex(obj: *mut c_void, _: *const c_char, tex: usize, idx: usize, _: usize, _: usize) -> *mut c_void {
    if idx >= MAX_STAGE_TEXTURES { return std::ptr::null_mut(); }
    let mut st = metal_store().lock().unwrap();
    let img = st.textures.get(&tex).and_then(|t| t.vk_image.clone());
    if let Some(enc) = st.compute_encoders.get_mut(&(obj as usize)) {
        enc.bindings.textures[idx] = img;
    }
    std::ptr::null_mut()
}

extern "C" fn cenc_set_samp(obj: *mut c_void, _: *const c_char, samp: usize, idx: usize, _: usize, _: usize) -> *mut c_void {
    if idx >= MAX_STAGE_SAMPLERS { return std::ptr::null_mut(); }
    let mut st = metal_store().lock().unwrap();
    let s = st.samplers.get(&samp).cloned();
    if let Some(enc) = st.compute_encoders.get_mut(&(obj as usize)) {
        enc.bindings.samplers[idx] = s;
    }
    std::ptr::null_mut()
}

/// The `MTLSize` arguments of a dispatch: by value on the stack from x86_64 code, by
/// reference (`refs`) from arm64 code and the runtime itself.
fn dispatch_sizes(stack: [MtlSize; 2], refs: [usize; 2]) -> [[u32; 3]; 2] {
    let read = |i: usize| {
        let s = if obuntu_abi_objc::dispatch::msg_has_stack_args() {
            stack[i]
        } else if refs[i] >= 0x1000 {
            unsafe { *(refs[i] as *const MtlSize) }
        } else {
            MtlSize { width: 0, height: 0, depth: 0 }
        };
        [s.width as u32, s.height as u32, s.depth as u32]
    };
    [read(0), read(1)]
}

fn record_dispatch(obj: *mut c_void, groups: Groups, group: [u32; 3], grid: [u32; 3]) {
    if std::env::var_os("OBUNTU_MAC_TRACE_METAL").is_some() {
        eprintln!("[metal-dispatch] enc={obj:?} groups={groups:?} group={group:?} grid={grid:?} stack={}", obuntu_abi_objc::dispatch::msg_has_stack_args());
    }
    if group.contains(&0) || matches!(groups, Groups::Direct(g) if g.contains(&0)) {
        return;
    }
    let mut st = metal_store().lock().unwrap();
    let pso_obj = match st.compute_encoders.get(&(obj as usize)) {
        Some(e) if !e.ended => e.pipeline_obj,
        _ => return,
    };
    let pipeline = st.compute_pipelines.get_mut(&pso_obj).map(|p| p.pipeline_for(group, grid)).unwrap_or(0);
    if let Some(enc) = st.compute_encoders.get_mut(&(obj as usize)) {
        enc.dispatches.push(ComputeDispatchExec { pipeline, groups, bindings: enc.bindings.clone() });
    }
}

const WHOLE: [u32; 3] = [crate::msl_spirv::WHOLE_GROUPS; 3];

/// `dispatchThreadgroups:threadsPerThreadgroup:`.
extern "C" fn cenc_dispatch_groups(obj: *mut c_void, _: *const c_char, a0: usize, a1: usize, _: usize, _: usize, s0: MtlSize, s1: MtlSize) -> *mut c_void {
    let [groups, group] = dispatch_sizes([s0, s1], [a0, a1]);
    record_dispatch(obj, Groups::Direct(groups), group, WHOLE);
    std::ptr::null_mut()
}

/// `dispatchThreads:threadsPerThreadgroup:`: a grid of threads, not necessarily a whole
/// number of threadgroups.
extern "C" fn cenc_dispatch_threads(obj: *mut c_void, _: *const c_char, a0: usize, a1: usize, _: usize, _: usize, s0: MtlSize, s1: MtlSize) -> *mut c_void {
    let [grid, group] = dispatch_sizes([s0, s1], [a0, a1]);
    if group.contains(&0) {
        return std::ptr::null_mut();
    }
    let groups = std::array::from_fn(|i| grid[i].div_ceil(group[i]));
    let whole = (0..3).all(|i| grid[i].is_multiple_of(group[i]));
    record_dispatch(obj, Groups::Direct(groups), group, if whole { WHOLE } else { grid });
    std::ptr::null_mut()
}

/// `dispatchThreadgroupsWithIndirectBuffer:indirectBufferOffset:threadsPerThreadgroup:`.
extern "C" fn cenc_dispatch_indirect(obj: *mut c_void, _: *const c_char, buf: usize, offset: usize, a2: usize, _: usize, s0: MtlSize) -> *mut c_void {
    let [group, _] = dispatch_sizes([s0, s0], [a2, a2]);
    let arguments = metal_store().lock().unwrap().buffers.get(&buf).map(|b| b.vk_buffer()).unwrap_or(0);
    if arguments != 0 {
        record_dispatch(obj, Groups::Indirect { arguments, offset: offset as u64 }, group, WHOLE);
    }
    std::ptr::null_mut()
}

extern "C" fn cenc_end_encoding(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = metal_store().lock().unwrap();
    if let Some(enc) = st.compute_encoders.get_mut(&(obj as usize)) {
        if enc.ended {
            return std::ptr::null_mut();
        }
        enc.ended = true;
        let cmd_obj = enc.cmd_buf_obj;
        let dispatches = std::mem::take(&mut enc.dispatches);
        if !dispatches.is_empty() {
            st.command_buffers
                .entry(cmd_obj)
                .or_default()
                .passes
                .push(RecordedPass::Compute(dispatches));
        }
    }
    std::ptr::null_mut()
}

// ---- ObuntuMTLTexture ----

extern "C" fn tex_width(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().textures.get(&(obj as usize)).map(|t| t.desc.width as usize).unwrap_or(1) as *mut c_void
}
extern "C" fn tex_height(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().textures.get(&(obj as usize)).map(|t| t.desc.height as usize).unwrap_or(1) as *mut c_void
}
extern "C" fn tex_depth(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().textures.get(&(obj as usize)).map(|t| t.desc.depth as usize).unwrap_or(1) as *mut c_void
}
extern "C" fn tex_pixel_format(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().textures.get(&(obj as usize)).map(|t| t.desc.pixel_format as usize).unwrap_or(80) as *mut c_void
}
extern "C" fn tex_mip_count(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().textures.get(&(obj as usize)).map(|t| t.desc.mipmap_level_count as usize).unwrap_or(1) as *mut c_void
}
extern "C" fn tex_type(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().textures.get(&(obj as usize)).map(|t| t.desc.texture_type as usize).unwrap_or(2) as *mut c_void
}
extern "C" fn tex_sample_count(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().textures.get(&(obj as usize)).map(|t| t.desc.sample_count as usize).unwrap_or(1) as *mut c_void
}
extern "C" fn tex_array_len(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().textures.get(&(obj as usize)).map(|t| t.desc.array_length as usize).unwrap_or(1) as *mut c_void
}
extern "C" fn tex_usage(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().textures.get(&(obj as usize)).map(|t| t.desc.usage as usize).unwrap_or(5) as *mut c_void
}
extern "C" fn tex_storage_mode(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().textures.get(&(obj as usize)).map(|t| t.desc.storage_mode as usize).unwrap_or(0) as *mut c_void
}
extern "C" fn tex_parent(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().textures.get(&(obj as usize)).map(|t| t.parent_texture).unwrap_or(0) as *mut c_void
}
extern "C" fn tex_iosurface(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().textures.get(&(obj as usize)).map(|t| t.iosurface_ptr).unwrap_or(0) as *mut c_void
}
extern "C" fn tex_iosurface_plane(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store().lock().unwrap().textures.get(&(obj as usize)).map(|t| t.iosurface_plane).unwrap_or(0) as *mut c_void
}

fn upload_tex_region_common(
    obj: *mut c_void,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    mip: u32,
    slice: u32,
    bytes_ptr: usize,
    bpr: usize,
) {
    if bytes_ptr < 0x1000 || w == 0 || h == 0 {
        return;
    }
    let (vk_img, desc, iosurface_ptr) = {
        let st = metal_store().lock().unwrap();
        let Some(tex) = st.textures.get(&(obj as usize)) else {
            return;
        };
        (tex.vk_image.clone(), tex.desc.clone(), tex.iosurface_ptr)
    };
    let pinfo = pixel_format_info(desc.pixel_format);
    let bpp = pinfo.bytes_per_pixel.max(1) as usize;
    let stride = if bpr >= w as usize * bpp { bpr } else { w as usize * bpp };
    let total = stride * h as usize;
    if std::env::var_os("OBUNTU_MAC_TRACE_METAL").is_some() {
        static LOG_N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        if LOG_N.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 16 {
            eprintln!(
                "[metal-replaceRegion] tex=0x{:x} fmt={} ({}x{}) rect=({},{},{}x{}) mip={} sl={} bpr={} stride={}",
                obj as usize, desc.pixel_format, desc.width, desc.height, x, y, w, h, mip, slice, bpr, stride
            );
        }
    }
    let src_slice = unsafe { std::slice::from_raw_parts(bytes_ptr as *const u8, total) };

    if let (Some(vk), Some(img)) = (default_metal_device().vulkan.as_ref(), vk_img.as_ref()) {
        let _ = vk.upload_image_region(img, x, y, w, h, mip, slice, src_slice, stride);
    } else {
        let mut st = metal_store().lock().unwrap();
        if let Some(tex) = st.textures.get_mut(&(obj as usize)) {
            let dst_row_bytes = desc.width as usize * bpp;
            for row in 0..h as usize {
                let s_off = row * stride;
                let d_off = (y as usize + row) * dst_row_bytes + x as usize * bpp;
                let n = w as usize * bpp;
                if s_off + n <= src_slice.len() && d_off + n <= tex.cpu_fallback.len() {
                    tex.cpu_fallback[d_off..d_off + n].copy_from_slice(&src_slice[s_off..s_off + n]);
                }
            }
        }
    }
    if iosurface_ptr >= 0x1000 && mip == 0 && slice == 0 {
        crate::video::iosurface_write_raw_region(
            iosurface_ptr,
            x,
            y,
            w,
            h,
            src_slice,
            stride,
            bpp,
            pinfo.is_bgra,
        );
        if let Some(ref img) = vk_img {
            let gen = crate::video::iosurface_cpu_gen(iosurface_ptr);
            metal_store().lock().unwrap().vk_image_synced_gen.insert(img.image, gen);
        }
    }
}

extern "C" fn tex_replace_region(
    obj: *mut c_void,
    _: *const c_char,
    a0: usize,
    a1: usize,
    a2: usize,
    a3: usize,
    region_stack: MtlRegion,
) -> *mut c_void {
    let (def_w, def_h) = metal_store()
        .lock()
        .unwrap()
        .textures
        .get(&(obj as usize))
        .map(|t| (t.desc.width, t.desc.height))
        .unwrap_or((1, 1));
    // Disambiguate real x86_64 SysV ABI (`a0=mip<32, a1=bytes>=0x10000, a2=bpr, stack=region`)
    // vs 4-arg Rust test shorthand (`a0=&region>=0x10000, a1=mip<32, a2=bytes>=0x10000, a3=bpr`).
    if a0 >= 0x10000 && a1 < 32 && a2 >= 0x10000 {
        let (x, y, w, h) = read_mtl_region(a0, def_w, def_h);
        upload_tex_region_common(obj, x, y, w, h, a1 as u32, 0, a2, a3);
    } else if a0 < 32 && a1 >= 0x10000 {
        let (x, y, w, h) = if valid_region(&region_stack, def_w, def_h) {
            (
                region_stack.origin.x as u32,
                region_stack.origin.y as u32,
                region_stack.size.width as u32,
                region_stack.size.height as u32,
            )
        } else {
            (0, 0, def_w, def_h)
        };
        upload_tex_region_common(obj, x, y, w, h, a0 as u32, 0, a1, a2);
    }
    std::ptr::null_mut()
}

extern "C" fn tex_replace_region_slice(
    obj: *mut c_void,
    _: *const c_char,
    a0: usize,
    a1: usize,
    a2: usize,
    a3: usize,
    region_stack: MtlRegion,
    _bpi: usize,
) -> *mut c_void {
    let (def_w, def_h) = metal_store()
        .lock()
        .unwrap()
        .textures
        .get(&(obj as usize))
        .map(|t| (t.desc.width, t.desc.height))
        .unwrap_or((1, 1));
    // Real x86_64 SysV ABI: `a0=mip<32, a1=slice<2048, a2=bytes>=0x10000, a3=bpr, stack=region, bpi`.
    // 4-arg test shorthand: `a0=&region>=0x10000, a1=mip<32, a2=slice<2048, a3=bytes>=0x10000`.
    if a0 >= 0x10000 && a1 < 32 && a2 < 2048 && a3 >= 0x10000 {
        let (x, y, w, h) = read_mtl_region(a0, def_w, def_h);
        upload_tex_region_common(obj, x, y, w, h, a1 as u32, a2 as u32, a3, 0);
    } else if a0 < 32 && a1 < 2048 && a2 >= 0x10000 {
        let (x, y, w, h) = if valid_region(&region_stack, def_w, def_h) {
            (
                region_stack.origin.x as u32,
                region_stack.origin.y as u32,
                region_stack.size.width as u32,
                region_stack.size.height as u32,
            )
        } else {
            (0, 0, def_w, def_h)
        };
        upload_tex_region_common(obj, x, y, w, h, a0 as u32, a1 as u32, a2, a3);
    }
    std::ptr::null_mut()
}

fn download_tex_region_common(
    obj: *mut c_void,
    dst_ptr: usize,
    bpr: usize,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    mip: u32,
    slice: u32,
) {
    if dst_ptr < 0x1000 || w == 0 || h == 0 {
        return;
    }
    let (vk_img, desc, fallback) = {
        let st = metal_store().lock().unwrap();
        let Some(tex) = st.textures.get(&(obj as usize)) else {
            return;
        };
        (tex.vk_image.clone(), tex.desc.clone(), tex.cpu_fallback.clone())
    };
    let bpp = pixel_format_info(desc.pixel_format).bytes_per_pixel.max(1) as usize;
    let tight_row = w as usize * bpp;
    let dst_stride = if bpr >= tight_row { bpr } else { tight_row };

    let data = if let (Some(vk), Some(img)) = (default_metal_device().vulkan.as_ref(), vk_img.as_ref()) {
        sync_iosurface_to_vk_if_dirty(vk, img);
        vk.download_image_region(img, x, y, w, h, mip, slice).unwrap_or_default()
    } else {
        let mut out = vec![0u8; tight_row * h as usize];
        let src_stride = desc.width as usize * bpp;
        for row in 0..h as usize {
            let s_off = (y as usize + row) * src_stride + x as usize * bpp;
            let d_off = row * tight_row;
            if s_off + tight_row <= fallback.len() {
                out[d_off..d_off + tight_row].copy_from_slice(&fallback[s_off..s_off + tight_row]);
            }
        }
        out
    };

    unsafe {
        for row in 0..h as usize {
            let s_off = row * tight_row;
            let d_off = row * dst_stride;
            if s_off + tight_row <= data.len() {
                std::ptr::copy_nonoverlapping(
                    data.as_ptr().add(s_off),
                    (dst_ptr as *mut u8).add(d_off),
                    tight_row,
                );
            }
        }
    }
}

extern "C" fn tex_get_bytes(
    obj: *mut c_void,
    _: *const c_char,
    dst_ptr: usize,
    bpr: usize,
    a2: usize,
    a3: usize,
    region_stack: MtlRegion,
) -> *mut c_void {
    let (def_w, def_h) = metal_store()
        .lock()
        .unwrap()
        .textures
        .get(&(obj as usize))
        .map(|t| (t.desc.width, t.desc.height))
        .unwrap_or((1, 1));
    // 4-arg test shorthand: `a2 = &region >= 0x10000, a3 = mip`.
    // Real x86_64 SysV ABI: `a2 = mip < 32, stack = region`.
    if a2 >= 0x10000 {
        let (x, y, w, h) = read_mtl_region(a2, def_w, def_h);
        download_tex_region_common(obj, dst_ptr, bpr, x, y, w, h, a3 as u32, 0);
    } else {
        let (x, y, w, h) = if valid_region(&region_stack, def_w, def_h) {
            (
                region_stack.origin.x as u32,
                region_stack.origin.y as u32,
                region_stack.size.width as u32,
                region_stack.size.height as u32,
            )
        } else {
            (0, 0, def_w, def_h)
        };
        download_tex_region_common(obj, dst_ptr, bpr, x, y, w, h, a2 as u32, 0);
    }
    std::ptr::null_mut()
}

extern "C" fn tex_get_bytes_slice(
    obj: *mut c_void,
    _: *const c_char,
    dst_ptr: usize,
    bpr: usize,
    _bpi: usize,
    a3: usize,
    region_stack: MtlRegion,
    slice_stack: usize,
) -> *mut c_void {
    let (def_w, def_h) = metal_store()
        .lock()
        .unwrap()
        .textures
        .get(&(obj as usize))
        .map(|t| (t.desc.width, t.desc.height))
        .unwrap_or((1, 1));
    if a3 >= 0x10000 {
        let (x, y, w, h) = read_mtl_region(a3, def_w, def_h);
        download_tex_region_common(obj, dst_ptr, bpr, x, y, w, h, 0, 0);
    } else {
        let (x, y, w, h) = if valid_region(&region_stack, def_w, def_h) {
            (
                region_stack.origin.x as u32,
                region_stack.origin.y as u32,
                region_stack.size.width as u32,
                region_stack.size.height as u32,
            )
        } else {
            (0, 0, def_w, def_h)
        };
        let sl = if slice_stack < 2048 { slice_stack as u32 } else { 0 };
        download_tex_region_common(obj, dst_ptr, bpr, x, y, w, h, a3 as u32, sl);
    }
    std::ptr::null_mut()
}

extern "C" fn tex_new_view(obj: *mut c_void, _: *const c_char, pixel_fmt: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let cls = objc_getClass(b"ObuntuMTLTexture\0".as_ptr() as *const c_char);
    let view_obj = objc_alloc_init(cls);
    let mut st = metal_store().lock().unwrap();
    if let Some(parent) = st.textures.get(&(obj as usize)) {
        let mut desc = parent.desc.clone();
        if pixel_fmt != 0 {
            desc.pixel_format = pixel_fmt as u32;
        }
        let img = parent.vk_image.clone();
        let fb = parent.cpu_fallback.clone();
        let iosurface_ptr = parent.iosurface_ptr;
        let iosurface_plane = parent.iosurface_plane;
        st.textures.insert(
            view_obj as usize,
            TextureObjState {
                desc,
                vk_image: img,
                cpu_fallback: fb,
                label: String::new(),
                parent_texture: obj as usize,
                parent_level: 0,
                parent_slice: 0,
                iosurface_ptr,
                iosurface_plane,
            },
        );
    }
    view_obj
}

// ---- CAMetalLayer & ObuntuCAMetalDrawable ----

pub extern "C" fn mtl_layer_set_drawable_size(obj: *mut c_void, _: *const c_char, a0: usize, a1: usize, _: usize, _: usize) -> *mut c_void {
    let (w, h) = (read_f64(0, a0).round().max(1.0) as u32, read_f64(1, a1).round().max(1.0) as u32);
    metal_store().lock().unwrap().layer_sizes.insert(obj as usize, (w, h));
    std::ptr::null_mut()
}

pub extern "C" fn mtl_layer_set_pixel_format(obj: *mut c_void, _: *const c_char, fmt: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if fmt != 0 {
        metal_store().lock().unwrap().layer_formats.insert(obj as usize, fmt as u32);
    }
    std::ptr::null_mut()
}

pub extern "C" fn mtl_layer_pixel_format(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store()
        .lock()
        .unwrap()
        .layer_formats
        .get(&(obj as usize))
        .copied()
        .unwrap_or(80) as *mut c_void
}

pub extern "C" fn mtl_layer_next_drawable(layer: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let layer_ptr = layer as usize;
    let (w, h, fmt) = {
        let st = metal_store().lock().unwrap();
        let (w, h) = st.layer_sizes.get(&layer_ptr).copied().unwrap_or((1280, 720));
        let fmt = st.layer_formats.get(&layer_ptr).copied().unwrap_or_else(|| {
            let pf = objc_msgSend(layer, intern_sel("pixelFormat"), 0, 0, 0, 0) as u32;
            if pf != 0 { pf } else { 80 }
        });
        (w.max(1), h.max(1), fmt)
    };

    let tex_cls = objc_getClass(b"ObuntuMTLTexture\0".as_ptr() as *const c_char);
    let tex_obj = objc_alloc_init(tex_cls);
    let desc = TextureDescState {
        pixel_format: fmt,
        width: w,
        height: h,
        depth: 1,
        mipmap_level_count: 1,
        sample_count: 1,
        array_length: 1,
        texture_type: 2,
        usage: 0x05,
        storage_mode: 0,
        cpu_cache_mode: 0,
        hazard_tracking_mode: 0,
        allow_gpu_optimized: true,
    };
    let tex_state = TextureObjState::new(desc);

    let drw_cls = objc_getClass(b"ObuntuCAMetalDrawable\0".as_ptr() as *const c_char);
    let drw_obj = objc_alloc_init(drw_cls);
    let mut st = metal_store().lock().unwrap();
    st.textures.insert(tex_obj as usize, tex_state);
    st.drawables.insert(
        drw_obj as usize,
        DrawableObjState {
            layer_ptr,
            texture_obj: tex_obj as usize,
            drawable_id: next_drawable_id(),
            presented: false,
        },
    );
    drw_obj
}

extern "C" fn drawable_texture(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store()
        .lock()
        .unwrap()
        .drawables
        .get(&(obj as usize))
        .map(|d| d.texture_obj)
        .unwrap_or(0) as *mut c_void
}

extern "C" fn drawable_layer(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store()
        .lock()
        .unwrap()
        .drawables
        .get(&(obj as usize))
        .map(|d| d.layer_ptr)
        .unwrap_or(0) as *mut c_void
}

extern "C" fn drawable_id(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    metal_store()
        .lock()
        .unwrap()
        .drawables
        .get(&(obj as usize))
        .map(|d| d.drawable_id as usize)
        .unwrap_or(0) as *mut c_void
}

extern "C" fn drawable_present(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    present_drawable_obj(obj as usize);
    std::ptr::null_mut()
}

// ---- Method Registration ----

fn add_m(c: *mut ObjcClass, sel: &str, f: extern "C" fn(*mut c_void, *const c_char, usize, usize, usize, usize) -> *mut c_void) {
    class_addMethod(c, intern_sel(sel), f as *const c_void, std::ptr::null());
}

fn add_m_raw(c: *mut ObjcClass, sel: &str, imp: *const c_void) {
    class_addMethod(c, intern_sel(sel), imp, std::ptr::null());
}

pub fn register_command_buffer_methods(c: *mut ObjcClass, dev_fn: extern "C" fn(*mut c_void, *const c_char, usize, usize, usize, usize) -> *mut c_void) {
    add_m(c, "renderCommandEncoderWithDescriptor:", cmd_render_encoder);
    add_m(c, "computeCommandEncoder", cmd_compute_encoder);
    add_m(c, "computeCommandEncoderWithDescriptor:", cmd_compute_encoder);
    add_m(c, "computeCommandEncoderWithDispatchType:", cmd_compute_encoder);
    add_m(c, "blitCommandEncoder", cmd_blit_encoder);
    add_m(c, "blitCommandEncoderWithDescriptor:", cmd_blit_encoder);
    add_m(c, "presentDrawable:", cmd_present_drawable);
    add_m(c, "presentDrawable:atTime:", cmd_present_drawable);
    add_m(c, "presentDrawable:afterMinimumDuration:", cmd_present_drawable);
    add_m(c, "enqueue", cmd_enqueue);
    add_m(c, "commit", cmd_commit);
    add_m(c, "waitUntilScheduled", cmd_wait_completed);
    add_m(c, "waitUntilCompleted", cmd_wait_completed);
    add_m(c, "addScheduledHandler:", cmd_add_scheduled_handler);
    add_m(c, "addCompletedHandler:", cmd_add_completed_handler);
    add_m(c, "encodeSignalEvent:value:", cmd_encode_signal_event);
    add_m(c, "encodeWaitForEvent:value:", cmd_encode_wait_event);
    add_m(c, "status", cmd_status);
    add_m(c, "error", mtl_noop);
    add_m(c, "commandQueue", cmd_queue);
    add_m(c, "device", dev_fn);
    add_m(c, "label", mtl_get_label);
    add_m(c, "setLabel:", mtl_set_label);
    add_m(c, "pushDebugGroup:", mtl_noop);
    add_m(c, "popDebugGroup", mtl_noop);
}

pub fn register_render_encoder_methods(c: *mut ObjcClass) {
    add_m(c, "setRenderPipelineState:", renc_set_pipeline);
    add_m(c, "setDepthStencilState:", renc_set_dss);
    add_m_raw(c, "setViewport:", renc_set_viewport as *const c_void);
    add_m(c, "setViewports:count:", renc_set_viewports);
    add_m_raw(c, "setScissorRect:", renc_set_scissor as *const c_void);
    add_m(c, "setScissorRects:count:", renc_set_scissors);
    add_m(c, "setCullMode:", renc_set_cull);
    add_m(c, "setFrontFacingWinding:", renc_set_winding);
    add_m(c, "setTriangleFillMode:", mtl_noop);
    add_m(c, "setDepthBias:slopeScale:clamp:", renc_set_depth_bias);
    add_m(c, "setDepthClipMode:", mtl_noop);
    add_m(c, "setStencilReferenceValue:", renc_set_stencil_ref);
    add_m(c, "setStencilFrontReferenceValue:backReferenceValue:", renc_set_stencil_refs);
    add_m(c, "setBlendColorRed:green:blue:alpha:", renc_set_blend_color);
    add_m(c, "setVertexBuffer:offset:atIndex:", renc_set_vs_buf);
    add_m(c, "setVertexBufferOffset:atIndex:", renc_set_vs_buf_off);
    add_m(c, "setVertexBuffers:offsets:withRange:", renc_set_vs_bufs_range);
    add_m(c, "setVertexBytes:length:atIndex:", renc_set_vs_bytes);
    add_m(c, "setVertexTexture:atIndex:", renc_set_vs_tex);
    add_m(c, "setVertexTextures:withRange:", renc_set_vs_texs_range);
    add_m(c, "setVertexSamplerState:atIndex:", renc_set_vs_samp);
    add_m(c, "setVertexSamplerStates:withRange:", renc_set_vs_samps_range);
    add_m(c, "setFragmentBuffer:offset:atIndex:", renc_set_fs_buf);
    add_m(c, "setFragmentBufferOffset:atIndex:", renc_set_fs_buf_off);
    add_m(c, "setFragmentBuffers:offsets:withRange:", renc_set_fs_bufs_range);
    add_m(c, "setFragmentBytes:length:atIndex:", renc_set_fs_bytes);
    add_m(c, "setFragmentTexture:atIndex:", renc_set_fs_tex);
    add_m(c, "setFragmentTextures:withRange:", renc_set_fs_texs_range);
    add_m(c, "setFragmentSamplerState:atIndex:", renc_set_fs_samp);
    add_m(c, "setFragmentSamplerStates:withRange:", renc_set_fs_samps_range);
    add_m(c, "drawPrimitives:vertexStart:vertexCount:", renc_draw_prim_3);
    add_m(c, "drawPrimitives:vertexStart:vertexCount:instanceCount:", renc_draw_prim_4);
    add_m_raw(c, "drawPrimitives:vertexStart:vertexCount:instanceCount:baseInstance:", renc_draw_prim_5 as *const c_void);
    add_m(c, "drawPrimitives:indirectBuffer:indirectBufferOffset:", renc_draw_indirect);
    add_m_raw(
        c,
        "drawIndexedPrimitives:indexType:indexBuffer:indexBufferOffset:indirectBuffer:indirectBufferOffset:",
        renc_draw_indexed_indirect as *const c_void,
    );
    add_m_raw(c, "drawIndexedPrimitives:indexCount:indexType:indexBuffer:indexBufferOffset:", renc_draw_indexed_5 as *const c_void);
    add_m_raw(c, "drawIndexedPrimitives:indexCount:indexType:indexBuffer:indexBufferOffset:instanceCount:", renc_draw_indexed_6 as *const c_void);
    add_m_raw(c, "drawIndexedPrimitives:indexCount:indexType:indexBuffer:indexBufferOffset:instanceCount:baseVertex:baseInstance:", renc_draw_indexed_8 as *const c_void);
    add_m(c, "endEncoding", renc_end_encoding);
    add_m(c, "pushDebugGroup:", mtl_noop);
    add_m(c, "popDebugGroup", mtl_noop);
    add_m(c, "insertDebugSignpost:", mtl_noop);
    add_m(c, "label", mtl_get_label);
    add_m(c, "setLabel:", mtl_set_label);
}

pub fn register_blit_encoder_methods(c: *mut ObjcClass) {
    add_m_raw(c, "copyFromBuffer:sourceOffset:toBuffer:destinationOffset:size:", benc_copy_buf_to_buf as *const c_void);
    add_m_raw(c, "copyFromBuffer:sourceOffset:sourceBytesPerRow:sourceBytesPerImage:sourceSize:toTexture:destinationSlice:destinationLevel:destinationOrigin:", benc_copy_buf_to_tex as *const c_void);
    // `options:` only selects one plane of combined depth-stencil and PVRTC textures; it
    // follows the other arguments on the stack.
    add_m_raw(c, "copyFromBuffer:sourceOffset:sourceBytesPerRow:sourceBytesPerImage:sourceSize:toTexture:destinationSlice:destinationLevel:destinationOrigin:options:", benc_copy_buf_to_tex as *const c_void);
    add_m_raw(c, "copyFromTexture:sourceSlice:sourceLevel:sourceOrigin:sourceSize:toBuffer:destinationOffset:destinationBytesPerRow:destinationBytesPerImage:", benc_copy_tex_to_buf as *const c_void);
    add_m_raw(c, "copyFromTexture:sourceSlice:sourceLevel:sourceOrigin:sourceSize:toBuffer:destinationOffset:destinationBytesPerRow:destinationBytesPerImage:options:", benc_copy_tex_to_buf as *const c_void);
    add_m_raw(c, "copyFromTexture:sourceSlice:sourceLevel:sourceOrigin:sourceSize:toTexture:destinationSlice:destinationLevel:destinationOrigin:", benc_copy_tex_to_tex_9 as *const c_void);
    add_m(c, "copyFromTexture:sourceSlice:sourceLevel:toTexture:destinationSlice:destinationLevel:sliceCount:levelCount:", benc_copy_tex_to_tex_sl);
    add_m(c, "copyFromTexture:toTexture:", benc_copy_tex_to_tex_simple);
    add_m(c, "synchronizeResource:", mtl_noop);
    // Vulkan images are always in the GPU's own tiled layout; there is nothing to reorder.
    add_m(c, "optimizeContentsForGPUAccess:", mtl_noop);
    add_m(c, "optimizeContentsForGPUAccess:slice:level:", mtl_noop);
    add_m(c, "synchronizeTexture:slice:level:", mtl_noop);
    add_m(c, "generateMipmapsForTexture:", benc_gen_mipmaps);
    add_m(c, "fillBuffer:range:value:", benc_fill_buffer);
    add_m(c, "endEncoding", benc_end_encoding);
    add_m(c, "pushDebugGroup:", mtl_noop);
    add_m(c, "popDebugGroup", mtl_noop);
    add_m(c, "label", mtl_get_label);
    add_m(c, "setLabel:", mtl_set_label);
}

pub fn register_compute_encoder_methods(c: *mut ObjcClass) {
    add_m(c, "setComputePipelineState:", cenc_set_pipeline);
    add_m(c, "setBuffer:offset:atIndex:", cenc_set_buf);
    add_m(c, "setBufferOffset:atIndex:", cenc_set_buf_off);
    add_m(c, "setBytes:length:atIndex:", cenc_set_bytes);
    add_m(c, "setTexture:atIndex:", cenc_set_tex);
    add_m(c, "setSamplerState:atIndex:", cenc_set_samp);
    add_m(c, "setThreadgroupMemoryLength:atIndex:", mtl_noop);
    // Every dispatch already ends with a full memory barrier (see `vk_exec`), so the
    // writes these order are visible to the next dispatch.
    add_m(c, "memoryBarrierWithScope:", mtl_noop);
    add_m(c, "memoryBarrierWithResources:count:", mtl_noop);
    add_m_raw(c, "dispatchThreadgroups:threadsPerThreadgroup:", cenc_dispatch_groups as *const c_void);
    add_m_raw(c, "dispatchThreads:threadsPerThreadgroup:", cenc_dispatch_threads as *const c_void);
    add_m_raw(c, "dispatchThreadgroupsWithIndirectBuffer:indirectBufferOffset:threadsPerThreadgroup:", cenc_dispatch_indirect as *const c_void);
    add_m(c, "endEncoding", cenc_end_encoding);
    add_m(c, "pushDebugGroup:", mtl_noop);
    add_m(c, "popDebugGroup", mtl_noop);
    add_m(c, "label", mtl_get_label);
    add_m(c, "setLabel:", mtl_set_label);
}

pub fn register_texture_methods(c: *mut ObjcClass, dev_fn: extern "C" fn(*mut c_void, *const c_char, usize, usize, usize, usize) -> *mut c_void) {
    add_m(c, "width", tex_width);
    add_m(c, "height", tex_height);
    add_m(c, "depth", tex_depth);
    add_m(c, "pixelFormat", tex_pixel_format);
    add_m(c, "mipmapLevelCount", tex_mip_count);
    add_m(c, "textureType", tex_type);
    add_m(c, "sampleCount", tex_sample_count);
    add_m(c, "arrayLength", tex_array_len);
    add_m(c, "usage", tex_usage);
    add_m(c, "storageMode", tex_storage_mode);
    add_m(c, "cpuCacheMode", mtl_noop);
    add_m(c, "resourceOptions", mtl_noop);
    add_m(c, "isFramebufferOnly", mtl_noop);
    add_m(c, "framebufferOnly", mtl_noop);
    add_m(c, "parentTexture", tex_parent);
    add_m(c, "iosurface", tex_iosurface);
    add_m(c, "iosurfacePlane", tex_iosurface_plane);
    add_m(c, "parentRelativeLevel", mtl_noop);
    add_m(c, "parentRelativeSlice", mtl_noop);
    add_m_raw(c, "replaceRegion:mipmapLevel:withBytes:bytesPerRow:", tex_replace_region as *const c_void);
    add_m_raw(c, "replaceRegion:mipmapLevel:slice:withBytes:bytesPerRow:bytesPerImage:", tex_replace_region_slice as *const c_void);
    add_m_raw(c, "getBytes:bytesPerRow:fromRegion:mipmapLevel:", tex_get_bytes as *const c_void);
    add_m_raw(c, "getBytes:bytesPerRow:bytesPerImage:fromRegion:mipmapLevel:slice:", tex_get_bytes_slice as *const c_void);
    add_m(c, "newTextureViewWithPixelFormat:", tex_new_view);
    add_m(c, "newTextureViewWithPixelFormat:textureType:levels:slices:", tex_new_view);
    add_m(c, "device", dev_fn);
    add_m(c, "label", mtl_get_label);
    add_m(c, "setLabel:", mtl_set_label);
}

pub fn register_drawable_methods(c: *mut ObjcClass) {
    add_m(c, "texture", drawable_texture);
    add_m(c, "layer", drawable_layer);
    add_m(c, "drawableID", drawable_id);
    add_m(c, "present", drawable_present);
    add_m(c, "presentAtTime:", drawable_present);
    add_m(c, "presentAfterMinimumDuration:", drawable_present);
}
