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

/// Runs a one-thread kernel `k` reading `input` (buffer 1) and writing `n` words to buffer 2.
fn run_kernel(source: &str, input: &[u32], n: usize) -> Vec<u32> {
    let s = Scene::new(source);
    let c = Compute::new(&s, "k");
    let (input, out) = (c.buffer(input), c.buffer(&vec![0xdead; n]));
    send(c.enc, "setBuffer:offset:atIndex:", [input as usize, 0, 1, 0]);
    send(c.enc, "setBuffer:offset:atIndex:", [out as usize, 0, 2, 0]);
    let one = [1usize, 1, 1];
    send(c.enc, "dispatchThreadgroups:threadsPerThreadgroup:", [one.as_ptr() as usize, one.as_ptr() as usize, 0, 0]);
    c.run();
    words(out, n)
}

/// Structs declared in a class (as Metal shaders generated by Blender do) copy whole between
/// buffers, locals and parameters, whatever they are called.
#[test]
fn class_structs_copy_whole() {
    let out = run_kernel(
        r#"
        #include <metal_stdlib>
        using namespace metal;
        class Impl {
        public:
          struct G { uint a; int b; uint c; uint pad; };
          device G* in;
          device G* out;
          void put(G g, uint at) { G copy = g; copy.c = in[0].c + 1u; out[at] = copy; }
          void main() { G g = in[0]; put(g, 1); out[0] = g; }
        };
        kernel void k(device Impl::G* g [[buffer(1)]], device Impl::G* o [[buffer(2)]]) {
          Impl i; i.in = g; i.out = o; i.main();
        }
        "#,
        &[5, 6, 7, 0],
        8,
    );
    assert_eq!(out, [5, 6, 7, 0, 5, 6, 8, 0]);
}

/// `break`, `continue`, `do`/`while`, `switch` fall-through, and `return` from inside a loop
/// of an inlined function.
#[test]
fn control_flow_runs_as_written() {
    let out = run_kernel(
        r#"
        #include <metal_stdlib>
        using namespace metal;
        uint first_over(device uint* v, uint limit) {
          for (uint i = 0; i < 8u; i++) {
            for (uint j = 0; j < 2u; j++) {
              if (v[i] > limit) { return i; }
            }
          }
          return 99u;
        }
        kernel void k(device uint* v [[buffer(1)]], device uint* o [[buffer(2)]]) {
          uint sum = 0;
          for (uint i = 0; i < 8u; i++) {
            if (i == 2u) { continue; }
            if (i == 5u) { break; }
            sum += v[i];
          }
          o[0] = sum;
          uint n = 0;
          do { n += 3u; } while (n < 10u);
          o[1] = n;
          uint w = 0;
          while (true) { w++; if (w == 4u) { break; } }
          o[2] = w;
          uint f = 0;
          switch (int(v[0])) {
            case 0: f += 100u;
            case 1: f += 10u;
            case 2: f += 1u; break;
            default: f = 7u;
          }
          o[3] = f;
          switch (int(v[1])) { case 3: o[4] = 1u; break; default: o[4] = 2u; }
          o[5] = first_over(v, 4u);
        }
        "#,
        &[1, 9, 100, 1000, 10000, 3, 6, 2],
        6,
    );
    assert_eq!(out, [1 + 9 + 1000 + 10000, 12, 4, 11, 2, 1]);
}

/// Structures are laid out as Metal lays them out: one-byte `bool`, 16-byte `float3`, 12-byte
/// `packed_float3`, and 8- and 16-bit scalars, read and written in place.
#[test]
fn buffers_have_metals_memory_layout() {
    let mut input = [0u8; 80];
    input[0] = 1; // bool a
    input[1] = 0; // bool b
    input[2..4].copy_from_slice(&500u16.to_le_bytes()); // ushort c
    input[4] = (-3i8) as u8; // char d
    input[6..8].copy_from_slice(&0x3c00u16.to_le_bytes()); // half e = 1.0
    for (i, v) in [2.0f32, 3.0, 4.0].iter().enumerate() {
        input[8 + i * 4..][..4].copy_from_slice(&v.to_le_bytes()); // packed_float3 f
    }
    input[20..24].copy_from_slice(&7u32.to_le_bytes()); // uint g
    input[32..36].copy_from_slice(&5.0f32.to_le_bytes()); // float3 h
    input[48..52].copy_from_slice(&9u32.to_le_bytes()); // uint i, after h's padding
    for i in 0..4u16 {
        input[52 + i as usize * 2..][..2].copy_from_slice(&(i + 10).to_le_bytes()); // ushort j[4]
    }
    let words: Vec<u32> = input.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
    let out = run_kernel(
        r#"
        #include <metal_stdlib>
        using namespace metal;
        struct S {
          bool a; bool b; ushort c; char d; half e; packed_float3 f; uint g; float3 h; uint i; ushort j[4];
        };
        kernel void k(device S* s [[buffer(1)]], device uint* o [[buffer(2)]]) {
          S v = s[0];
          o[0] = (v.a ? 1u : 0u) + (v.b ? 2u : 0u) + (s->a ? 4u : 0u) + (s->b ? 8u : 0u);
          o[1] = v.c;
          o[2] = uint(int(s->d) + 10);
          o[3] = uint(s->e * 8.0);
          o[4] = uint(v.f.x + v.f.y * 10.0 + s->f.z * 100.0);
          o[5] = s->g;
          o[6] = uint(s->h.x);
          o[7] = s->i;
          o[8] = uint(s->j[1]) * 100u + v.j[3];
        }
        "#,
        &words,
        10,
    );
    assert_eq!(out[..9], [5, 500, 7, 8, 432, 7, 5, 9, 1113]);
}

/// Arrays of small types in buffers, both ways.
#[test]
fn small_types_are_stored_at_their_own_size() {
    let out = run_kernel(
        r#"
        #include <metal_stdlib>
        using namespace metal;
        struct T { bool yes; uchar small; ushort2 pair; packed_float3 p; uint end; };
        kernel void k(const device ushort* s [[buffer(1)]], device T* o [[buffer(2)]]) {
          for (uint i = 0; i < 2u; i++) {
            o[i].yes = s[i] > 1;
            o[i].small = 300u;
            o[i].pair = ushort2(s[i], s[i + 1]);
            o[i].pair.y = 9;
            o[i].p = float3(1.0, 2.0, 3.0);
            o[i].p.xy = float2(s[i + 2], 5.0);
            o[i].end = 77u;
          }
        }
        "#,
        &[0x0002_0001, 0x0004_0003],
        12,
    );
    let f = |v: f32| v.to_bits();
    // yes, small, then pair at 4..8 (aligned to 4), p at 8, end at 20.
    assert_eq!(out[0] & 0xffff, 44 << 8);
    assert_eq!(out[6] & 0xffff, 1 | 44 << 8);
    assert_eq!(out[1], 1 | 9 << 16);
    assert_eq!(out[2..6], [f(3.0), f(5.0), f(3.0), 77]);
    assert_eq!(out[7..12], [2 | 9 << 16, f(4.0), f(5.0), f(3.0), 77]);
}
