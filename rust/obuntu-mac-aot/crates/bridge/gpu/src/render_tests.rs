//! Tests that draw through the Metal API on the real GPU and check the pixels.

use crate::{default_metal_device, latest_presented_frame, objc_metal};
use obuntu_abi_foundation::strings::nsstring_from_str;
use obuntu_abi_objc::dispatch::set_msg_fp_and_rect;
use obuntu_abi_objc::runtime::{objc_alloc_init, objc_getClass, objc_msgSend};
use obuntu_abi_objc::selector::intern_sel;
use std::ffi::{c_void, CString};

type Obj = *mut c_void;

const SIZE: usize = 64;

fn send(o: Obj, sel: &str, args: [usize; 4]) -> Obj {
    objc_msgSend(o, intern_sel(sel), args[0], args[1], args[2], args[3])
}
fn set(o: Obj, sel: &str, v: usize) {
    send(o, sel, [v, 0, 0, 0]);
}
fn new(class: &str) -> Obj {
    objc_alloc_init(objc_getClass(CString::new(class).unwrap().as_ptr()))
}
fn at(o: Obj, list: &str) -> Obj {
    send(send(o, list, [0; 4]), "objectAtIndexedSubscript:", [0; 4])
}

struct Scene {
    dev: Obj,
    lib: Obj,
}

impl Scene {
    fn new(source: &str) -> Scene {
        let dev = objc_metal::objc_system_default_metal_device();
        let lib = send(dev, "newLibraryWithSource:options:error:", [nsstring_from_str(source) as usize, 0, 0, 0]);
        assert!(!lib.is_null(), "shader source must compile");
        Scene { dev, lib }
    }

    /// `color` is the colour write mask; `depth_stencil` the format of a combined attachment.
    fn pipeline(&self, vertex: &str, fragment: &str, color: usize, depth_stencil: usize) -> Obj {
        let d = new("MTLRenderPipelineDescriptor");
        for (sel, name) in [("setVertexFunction:", vertex), ("setFragmentFunction:", fragment)] {
            let f = send(self.lib, "newFunctionWithName:", [nsstring_from_str(name) as usize, 0, 0, 0]);
            assert!(!f.is_null(), "{name}");
            set(d, sel, f as usize);
        }
        set(at(d, "colorAttachments"), "setPixelFormat:", 80);
        set(at(d, "colorAttachments"), "setWriteMask:", color);
        set(d, "setDepthAttachmentPixelFormat:", depth_stencil);
        set(d, "setStencilAttachmentPixelFormat:", depth_stencil);
        let p = send(self.dev, "newRenderPipelineStateWithDescriptor:error:", [d as usize, 0, 0, 0]);
        assert!(!p.is_null());
        p
    }

    /// Clears to black, runs `encode`, and returns the frame's RGBA pixels.
    fn render(&self, depth_stencil: Obj, encode: impl FnOnce(Obj)) -> Vec<u8> {
        let layer = new("CAMetalLayer");
        set(layer, "setPixelFormat:", 80);
        let side = SIZE as f64;
        set_msg_fp_and_rect([side, side, 0.0, 0.0], [side, side, 0.0, 0.0]);
        send(layer, "setDrawableSize:", [side.to_bits() as usize, side.to_bits() as usize, 0, 0]);
        set_msg_fp_and_rect([0.0; 4], [0.0; 4]);
        let drawable = send(layer, "nextDrawable", [0; 4]);
        let pass = send(objc_getClass(c"MTLRenderPassDescriptor".as_ptr()) as Obj, "renderPassDescriptor", [0; 4]);
        let color = at(pass, "colorAttachments");
        set(color, "setTexture:", send(drawable, "texture", [0; 4]) as usize);
        set(color, "setLoadAction:", 2);
        set(color, "setStoreAction:", 1);
        if !depth_stencil.is_null() {
            for att in ["depthAttachment", "stencilAttachment"] {
                let a = send(pass, att, [0; 4]);
                set(a, "setTexture:", depth_stencil as usize);
                set(a, "setLoadAction:", 2);
                set(a, "setStoreAction:", 1);
            }
        }
        let cmd = send(send(self.dev, "newCommandQueue", [0; 4]), "commandBuffer", [0; 4]);
        let enc = send(cmd, "renderCommandEncoderWithDescriptor:", [pass as usize, 0, 0, 0]);
        encode(enc);
        send(enc, "endEncoding", [0; 4]);
        set(cmd, "presentDrawable:", drawable as usize);
        send(cmd, "commit", [0; 4]);
        send(cmd, "waitUntilCompleted", [0; 4]);
        latest_presented_frame(layer as usize).expect("presented frame").2
    }
}

fn pixel(rgba: &[u8], x: usize, y: usize) -> [u8; 3] {
    let i = (y * SIZE + x) * 4;
    [rgba[i], rgba[i + 1], rgba[i + 2]]
}

/// Each corner of a triangle has weight 1 for its own vertex, and the weights sum to 1.
#[test]
fn fragment_shaders_read_barycentric_coordinates() {
    if !default_metal_device().vulkan.as_ref().is_some_and(|v| v.fragment_barycentric) {
        eprintln!("this GPU has no barycentric coordinates; nothing to check");
        return;
    }
    let s = Scene::new(
        r#"
        #include <metal_stdlib>
        using namespace metal;
        struct Out { float4 position [[position]]; };
        constant float2 corners[3] = { float2(-1.0, 1.0), float2(-1.0, -1.0), float2(1.0, 1.0) };
        vertex Out vs(uint vid [[vertex_id]]) {
            Out out;
            out.position = float4(corners[vid], 0.0, 1.0);
            return out;
        }
        fragment float4 fs(Out in [[stage_in]], float3 b [[barycentric_coord]]) {
            return float4(b, 1.0);
        }
        "#,
    );
    let pso = s.pipeline("vs", "fs", 15, 0);
    let px = s.render(std::ptr::null_mut(), |enc| {
        set(enc, "setRenderPipelineState:", pso as usize);
        send(enc, "drawPrimitives:vertexStart:vertexCount:", [3, 0, 3, 0]);
    });
    // Top left, bottom left, top right: the three vertices in order.
    for (vertex, (x, y)) in [(1, 1), (1, SIZE - 4), (SIZE - 4, 1)].into_iter().enumerate() {
        let p = pixel(&px, x, y);
        assert!(p[vertex] > 220, "vertex {vertex}: {p:?}");
        let sum: i32 = p.iter().map(|&c| c as i32).sum();
        assert!((sum - 255).abs() <= 3, "weights must sum to 1: {p:?}");
    }
}

/// Stencil then cover: a shape written only to the stencil limits what a full-size quad fills.
#[test]
fn stencil_test_limits_drawing() {
    let s = Scene::new(
        r#"
        #include <metal_stdlib>
        using namespace metal;
        struct Out { float4 position [[position]]; };
        constant float2 full[3] = { float2(-1.0, 3.0), float2(-1.0, -1.0), float2(3.0, -1.0) };
        vertex Out vs_shape(uint vid [[vertex_id]]) {
            Out out;
            out.position = float4(full[vid] * 0.5, 0.0, 1.0);
            return out;
        }
        vertex Out vs_cover(uint vid [[vertex_id]]) {
            Out out;
            out.position = float4(full[vid], 0.0, 1.0);
            return out;
        }
        fragment float4 fs(Out in [[stage_in]]) { return float4(1.0, 0.0, 0.0, 1.0); }
        "#,
    );
    const DEPTH32_STENCIL8: usize = 260;
    let (shape, cover) = (s.pipeline("vs_shape", "fs", 0, DEPTH32_STENCIL8), s.pipeline("vs_cover", "fs", 15, DEPTH32_STENCIL8));
    let state = |compare: usize, pass: usize| {
        let face = new("MTLStencilDescriptor");
        set(face, "setStencilCompareFunction:", compare);
        set(face, "setDepthStencilPassOperation:", pass);
        let d = new("MTLDepthStencilDescriptor");
        set(d, "setFrontFaceStencil:", face as usize);
        set(d, "setBackFaceStencil:", face as usize);
        send(s.dev, "newDepthStencilStateWithDescriptor:", [d as usize, 0, 0, 0])
    };
    // Always write the reference; then draw only where it was written.
    let (write, equal) = (state(7, 2), state(2, 0));
    let td = new("MTLTextureDescriptor");
    for (sel, v) in [("setPixelFormat:", DEPTH32_STENCIL8), ("setWidth:", SIZE), ("setHeight:", SIZE), ("setUsage:", 4)] {
        set(td, sel, v);
    }
    let texture = send(s.dev, "newTextureWithDescriptor:", [td as usize, 0, 0, 0]);
    let px = s.render(texture, |enc| {
        set(enc, "setStencilReferenceValue:", 1);
        for (pso, dss) in [(shape, write), (cover, equal)] {
            set(enc, "setRenderPipelineState:", pso as usize);
            set(enc, "setDepthStencilState:", dss as usize);
            send(enc, "drawPrimitives:vertexStart:vertexCount:", [3, 0, 3, 0]);
        }
    });
    // The shape covers x, y > -0.5: its inside is red and everything else stays clear.
    assert_eq!(pixel(&px, SIZE / 2, SIZE / 2), [255, 0, 0]);
    assert_eq!(pixel(&px, 4, SIZE / 2), [0, 0, 0]);
    assert_eq!(pixel(&px, SIZE / 2, SIZE - 4), [0, 0, 0]);
}

struct Compute {
    dev: Obj,
    cmd: Obj,
    enc: Obj,
}

impl Compute {
    fn new(s: &Scene, kernel: &str) -> Compute {
        let f = send(s.lib, "newFunctionWithName:", [nsstring_from_str(kernel) as usize, 0, 0, 0]);
        let pso = send(s.dev, "newComputePipelineStateWithFunction:error:", [f as usize, 0, 0, 0]);
        assert!(!pso.is_null());
        let cmd = send(send(s.dev, "newCommandQueue", [0; 4]), "commandBuffer", [0; 4]);
        let enc = send(cmd, "computeCommandEncoder", [0; 4]);
        set(enc, "setComputePipelineState:", pso as usize);
        Compute { dev: s.dev, cmd, enc }
    }

    fn buffer(&self, words: &[u32]) -> Obj {
        send(self.dev, "newBufferWithBytes:length:options:", [words.as_ptr() as usize, words.len() * 4, 0, 0])
    }

    fn run(&self) {
        send(self.enc, "endEncoding", [0; 4]);
        send(self.cmd, "commit", [0; 4]);
        send(self.cmd, "waitUntilCompleted", [0; 4]);
    }
}

fn words(buf: Obj, n: usize) -> Vec<u32> {
    unsafe { std::slice::from_raw_parts(send(buf, "contents", [0; 4]) as *const u32, n) }.to_vec()
}

const KERNELS: &str = r#"
    #include <metal_stdlib>
    using namespace metal;
    kernel void where(device uint* out [[buffer(0)]],
                      uint gid [[thread_position_in_grid]],
                      uint index [[thread_index_in_threadgroup]],
                      uint3 group [[threadgroup_position_in_grid]],
                      uint3 size [[threads_per_threadgroup]],
                      uint3 groups [[threadgroups_per_grid]]) {
        out[gid] = 1 + index + group.x * 10 + size.x * 100 + groups.x * 1000;
    }
    kernel void twice_plus_one(device uint* v [[buffer(0)]], uint gid [[thread_position_in_grid]]) {
        v[gid] = v[gid] * 2 + 1;
    }
"#;

/// A grid that is not a whole number of threadgroups runs exactly its own threads.
#[test]
fn dispatch_threads_stops_at_the_grid() {
    let s = Scene::new(KERNELS);
    let c = Compute::new(&s, "where");
    let buf = c.buffer(&[0; 8]);
    send(c.enc, "setBuffer:offset:atIndex:", [buf as usize, 0, 0, 0]);
    let (grid, per) = ([6usize, 1, 1], [4usize, 1, 1]);
    send(c.enc, "dispatchThreads:threadsPerThreadgroup:", [grid.as_ptr() as usize, per.as_ptr() as usize, 0, 0]);
    c.run();
    assert_eq!(words(buf, 8), [2401, 2402, 2403, 2404, 2411, 2412, 0, 0]);
}

/// The group count comes from a buffer.
#[test]
fn dispatch_reads_group_count_from_buffer() {
    let s = Scene::new(KERNELS);
    let c = Compute::new(&s, "where");
    let (buf, args) = (c.buffer(&[0; 8]), c.buffer(&[9, 3, 1, 1]));
    send(c.enc, "setBuffer:offset:atIndex:", [buf as usize, 0, 0, 0]);
    let per = [2usize, 1, 1];
    send(
        c.enc,
        "dispatchThreadgroupsWithIndirectBuffer:indirectBufferOffset:threadsPerThreadgroup:",
        [args as usize, 4, per.as_ptr() as usize, 0],
    );
    c.run();
    assert_eq!(words(buf, 8), [3201, 3202, 3211, 3212, 3221, 3222, 0, 0]);
}

/// Each dispatch sees what the one before it wrote.
#[test]
fn dispatches_run_in_order() {
    let s = Scene::new(KERNELS);
    let c = Compute::new(&s, "twice_plus_one");
    const N: usize = 4096;
    let buf = c.buffer(&[0; N]);
    send(c.enc, "setBuffer:offset:atIndex:", [buf as usize, 0, 0, 0]);
    let (groups, per) = ([N / 64, 1, 1], [64usize, 1, 1]);
    for _ in 0..10 {
        send(c.enc, "dispatchThreadgroups:threadsPerThreadgroup:", [groups.as_ptr() as usize, per.as_ptr() as usize, 0, 0]);
    }
    c.run();
    assert!(words(buf, N).iter().all(|&v| v == 1023));
}

/// Draws whose counts come from a buffer, and a direct draw of no instances.
#[test]
fn draws_read_their_counts_from_buffers() {
    let s = Scene::new(
        r#"
        #include <metal_stdlib>
        using namespace metal;
        struct Out { float4 position [[position]]; float4 color; };
        constant float2 full[3] = { float2(-1.0, 3.0), float2(-1.0, -1.0), float2(3.0, -1.0) };
        vertex Out vs(uint vid [[vertex_id]], constant float4& color [[buffer(0)]]) {
            Out out;
            out.position = float4(full[vid], 0.0, 1.0);
            out.color = color;
            return out;
        }
        fragment float4 fs(Out in [[stage_in]]) { return in.color; }
        "#,
    );
    let pso = s.pipeline("vs", "fs", 15, 0);
    let buffer = |w: &[u32]| send(s.dev, "newBufferWithBytes:length:options:", [w.as_ptr() as usize, w.len() * 4, 0, 0]) as usize;
    let direct = buffer(&[3, 1, 0, 0]);
    let indexed = buffer(&[3, 1, 0, 0, 0]);
    let index = buffer(&[0, 1, 2]);
    let draw = |mode: u32| {
        let px = s.render(std::ptr::null_mut(), |enc| {
            set(enc, "setRenderPipelineState:", pso as usize);
            let green = [0.0f32, 1.0, 0.0, 1.0];
            send(enc, "setVertexBytes:length:atIndex:", [green.as_ptr() as usize, 16, 0, 0]);
            match mode {
                0 => {
                    send(enc, "drawPrimitives:indirectBuffer:indirectBufferOffset:", [3, direct, 0, 0]);
                }
                1 => {
                    let sel = intern_sel("drawIndexedPrimitives:indexType:indexBuffer:indexBufferOffset:indirectBuffer:indirectBufferOffset:");
                    let imp = obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(enc), sel);
                    type Draw = extern "C" fn(Obj, *const std::ffi::c_char, usize, usize, usize, usize, usize, usize) -> Obj;
                    let imp: Draw = unsafe { std::mem::transmute(imp) };
                    imp(enc, sel, 3, 1, index, 0, indexed, 0);
                }
                _ => {
                    send(enc, "drawPrimitives:vertexStart:vertexCount:instanceCount:", [3, 0, 3, 0]);
                }
            }
        });
        pixel(&px, 9, 9)
    };
    assert_eq!(draw(0), [0, 255, 0]);
    assert_eq!(draw(1), [0, 255, 0]);
    assert_eq!(draw(2), [0, 0, 0], "no instances, no drawing");
}
