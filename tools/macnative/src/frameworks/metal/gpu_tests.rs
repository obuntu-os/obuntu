//! Comprehensive off-screen GPU tests for Metal-on-Vulkan:
//! - MSL source -> SPIR-V -> Vulkan compute (with function constants & cache)
//! - MSL source -> SPIR-V -> Vulkan dynamic rendering triangle + texture + CAMetalLayer readback
//! - Real Blender 4.5 MaterialX MSL + Skia / ANGLE / Dawn MSL -> SPIR-V -> VkPipeline validation
//! - Typed AIR bitcode with loops, branches, phi, floats, textures -> GPU execution & readback
//! - Real Apple `.metallib` files from Sketch.app -> AIR -> SPIR-V -> VkShaderModule & VkPipeline validation
//! - Heaps, timeline-semaphore SharedEvents, Blit mipmap generation, ArgumentEncoder, Device limits

use super::*;
use crate::frameworks::iokit;
use crate::frameworks::objc;
use crate::frameworks::quartzcore;

fn msg_send_ptr() -> u64 {
    objc::resolve("_objc_msgSend").expect("_objc_msgSend")
}

fn send_replace_region(tex: u64, r: obj::MtlRegion, level: u64, bytes: *const u8, bpr: u64) {
    let sel = objc::selector("replaceRegion:mipmapLevel:withBytes:bytesPerRow:");
    let f: unsafe extern "C" fn(u64, u64, obj::MtlRegion, u64, *const u8, u64) =
        unsafe { std::mem::transmute(msg_send_ptr()) };
    unsafe { f(tex, sel, r, level, bytes, bpr) };
}

fn send_get_bytes(tex: u64, dst: *mut u8, bpr: u64, r: obj::MtlRegion, level: u64) {
    let sel = objc::selector("getBytes:bytesPerRow:fromRegion:mipmapLevel:");
    let f: unsafe extern "C" fn(u64, u64, *mut u8, u64, obj::MtlRegion, u64) =
        unsafe { std::mem::transmute(msg_send_ptr()) };
    unsafe { f(tex, sel, dst, bpr, r, level) };
}

fn send_dispatch_groups(enc: u64, groups: obj::MtlSize, threads: obj::MtlSize) {
    let sel = objc::selector("dispatchThreadgroups:threadsPerThreadgroup:");
    let f: unsafe extern "C" fn(u64, u64, obj::MtlSize, obj::MtlSize) =
        unsafe { std::mem::transmute(msg_send_ptr()) };
    unsafe { f(enc, sel, groups, threads) };
}

fn send_set_clear_color(att: u64, c: obj::MtlClearColor) {
    let sel = objc::selector("setClearColor:");
    let f: unsafe extern "C" fn(u64, u64, obj::MtlClearColor) =
        unsafe { std::mem::transmute(msg_send_ptr()) };
    unsafe { f(att, sel, c) };
}

fn send_set_drawable_size(layer: u64, w: f64, h: f64) {
    #[repr(C)]
    struct CGSize { w: f64, h: f64 }
    let sel = objc::selector("setDrawableSize:");
    let f: unsafe extern "C" fn(u64, u64, CGSize) =
        unsafe { std::mem::transmute(msg_send_ptr()) };
    unsafe { f(layer, sel, CGSize { w, h }) };
}

fn send_fill_buffer(enc: u64, buf: u64, loc: u64, len: u64, val: u8) {
    let sel = objc::selector("fillBuffer:range:value:");
    let f: unsafe extern "C" fn(u64, u64, u64, cmd::NsRange, u8) =
        unsafe { std::mem::transmute(msg_send_ptr()) };
    unsafe { f(enc, sel, buf, cmd::NsRange { location: loc, length: len }, val) };
}

fn nserr_text(err: u64) -> String {
    if err == 0 {
        return "<null NSError>".to_string();
    }
    let desc = unsafe { objc::msg_send(err, "localizedDescription", &[]) };
    let s = rt::text(desc);
    if !s.is_empty() { s } else { rt::text(err) }
}

#[test]
fn msl_compute_dispatch_function_constants_and_cache() {
    ensure();
    let Some(_) = vk::gpu() else {
        eprintln!("no vulkan device; skipping msl_compute_dispatch_function_constants_and_cache");
        return;
    };
    let dev = obj::system_device();
    let src = r#"
        #include <metal_stdlib>
        using namespace metal;

        constant float kScale [[function_constant(0)]];
        constant bool kHasScale = is_function_constant_defined(kScale);

        struct Params {
            float bias;
            uint iters;
        };

        float helper_step(float x, float bias) {
            return fma(x, 0.5f, bias);
        }

        kernel void saxpy_loop(
            device const float* inp [[buffer(0)]],
            device float* outp [[buffer(1)]],
            constant Params& p [[buffer(2)]],
            uint gid [[thread_position_in_grid]])
        {
            float s = kHasScale ? kScale : 1.0f;
            float acc = inp[gid] * s;
            for (uint i = 0; i < p.iters; ++i) {
                acc = helper_step(acc, p.bias);
            }
            outp[gid] = clamp(acc, 0.0f, 1000.0f);
        }
    "#;
    let src_ns = rt::nsstr(src);
    let mut err = 0u64;
    let lib = unsafe { objc::msg_send(dev, "newLibraryWithSource:options:error:", &[src_ns, 0, &mut err as *mut u64 as u64]) };
    assert_ne!(lib, 0, "newLibraryWithSource failed: {}", nserr_text(err));

    // Specialize with kScale = 4.0f
    let fcv = rt::fresh("MTLFunctionConstantValues");
    let scale = 4.0f32;
    unsafe { objc::msg_send(fcv, "setConstantValue:type:atIndex:", &[&scale as *const f32 as u64, 3, 0]) };
    let fname = rt::nsstr("saxpy_loop");
    let func = unsafe { objc::msg_send(lib, "newFunctionWithName:constantValues:error:", &[fname, fcv, &mut err as *mut u64 as u64]) };
    assert_ne!(func, 0, "newFunctionWithName:constantValues: failed: {}", nserr_text(err));

    let cps = unsafe { objc::msg_send(dev, "newComputePipelineStateWithFunction:error:", &[func, &mut err as *mut u64 as u64]) };
    assert_ne!(cps, 0, "newComputePipelineStateWithFunction failed: {}", nserr_text(err));

    let n = 64usize;
    let in_buf = unsafe { objc::msg_send(dev, "newBufferWithLength:options:", &[(n * 4) as u64, 0]) };
    let out_buf = unsafe { objc::msg_send(dev, "newBufferWithLength:options:", &[(n * 4) as u64, 0]) };
    let in_ptr = unsafe { objc::msg_send(in_buf, "contents", &[]) } as *mut f32;
    for i in 0..n {
        unsafe { *in_ptr.add(i) = (i + 1) as f32 };
    }
    #[repr(C)]
    struct Params { bias: f32, iters: u32 }
    let params = Params { bias: 2.0, iters: 2 };

    let q = unsafe { objc::msg_send(dev, "newCommandQueue", &[]) };
    let cb = unsafe { objc::msg_send(q, "commandBuffer", &[]) };
    let enc = unsafe { objc::msg_send(cb, "computeCommandEncoder", &[]) };
    unsafe {
        objc::msg_send(enc, "setComputePipelineState:", &[cps]);
        objc::msg_send(enc, "setBuffer:offset:atIndex:", &[in_buf, 0, 0]);
        objc::msg_send(enc, "setBuffer:offset:atIndex:", &[out_buf, 0, 1]);
        objc::msg_send(enc, "setBytes:length:atIndex:", &[&params as *const Params as u64, 8, 2]);
    }
    send_dispatch_groups(enc, obj::MtlSize { w: 4, h: 1, d: 1 }, obj::MtlSize { w: 16, h: 1, d: 1 });
    unsafe {
        objc::msg_send(enc, "endEncoding", &[]);
        objc::msg_send(cb, "commit", &[]);
        objc::msg_send(cb, "waitUntilCompleted", &[]);
    }

    let out_ptr = unsafe { objc::msg_send(out_buf, "contents", &[]) } as *const f32;
    for i in 0..n {
        let got = unsafe { *out_ptr.add(i) };
        // acc0 = (i+1)*4; iter1: acc0*0.5 + 2; iter2: acc1*0.5 + 2 = (i+1) + 3
        let expected = (i + 1) as f32 + 3.0;
        assert!((got - expected).abs() < 1e-4, "elem {i}: got {got}, expected {expected}");
    }

    // The compiled library is on disk for the next launch
    let stored = std::fs::read_dir(gpu::cache_dir().join(format!("c-{}", env!("OBUNTU_MAC_SHADER_COMPILER")))).unwrap().count();
    assert!(stored > 0, "expected a stored shader");

    // Verify async `newLibraryWithSource:options:completionHandler:` delivers a valid MTLLibrary
    static ASYNC_LIB: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    #[repr(C)]
    struct BlockDesc { reserved: u64, size: u64 }
    #[repr(C)]
    struct BlockLit { isa: u64, flags: i32, reserved: i32, invoke: u64, desc: *const BlockDesc }
    unsafe extern "C" fn on_lib(_block: u64, lib_id: u64, _err: u64) {
        ASYNC_LIB.store(lib_id, std::sync::atomic::Ordering::SeqCst);
    }
    static BDESC: BlockDesc = BlockDesc { reserved: 0, size: std::mem::size_of::<BlockLit>() as u64 };
    let global_isa = crate::frameworks::blocks::resolve("__NSConcreteGlobalBlock").unwrap_or(0);
    let blk = BlockLit { isa: global_isa, flags: 1 << 28, reserved: 0, invoke: on_lib as *const () as u64, desc: &BDESC };
    ASYNC_LIB.store(0, std::sync::atomic::Ordering::SeqCst);
    unsafe {
        objc::msg_send(dev, "newLibraryWithSource:options:completionHandler:", &[src_ns, 0, &blk as *const BlockLit as u64]);
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut async_lib = 0u64;
    while std::time::Instant::now() < deadline {
        async_lib = ASYNC_LIB.load(std::sync::atomic::Ordering::SeqCst);
        if async_lib != 0 { break; }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_ne!(async_lib, 0, "async newLibraryWithSource completionHandler should deliver a valid MTLLibrary");
}

#[test]
fn msl_render_triangle_textured_and_cametallayer_readback() {
    ensure();
    quartzcore::ensure();
    let Some(_) = vk::gpu() else {
        eprintln!("no vulkan device; skipping msl_render_triangle_textured_and_cametallayer_readback");
        return;
    };
    let dev = obj::system_device();
    let src = r#"
        #include <metal_stdlib>
        using namespace metal;

        struct VertexIn {
            float2 pos [[attribute(0)]];
            float2 uv  [[attribute(1)]];
            float4 col [[attribute(2)]];
        };
        struct VertexOut {
            float4 pos [[position]];
            float2 uv;
            float4 col;
        };
        struct Uniforms {
            float4x4 mvp;
        };

        vertex VertexOut vs_main(VertexIn in [[stage_in]], constant Uniforms& u [[buffer(1)]]) {
            VertexOut o;
            o.pos = u.mvp * float4(in.pos, 0.0f, 1.0f);
            o.uv = in.uv;
            o.col = in.col;
            return o;
        }

        fragment float4 fs_main(
            VertexOut in [[stage_in]],
            texture2d<float> tex [[texture(0)]],
            sampler samp [[sampler(0)]])
        {
            float4 t = tex.sample(samp, in.uv);
            return t * in.col;
        }
    "#;
    let mut err = 0u64;
    let lib = unsafe { objc::msg_send(dev, "newLibraryWithSource:options:error:", &[rt::nsstr(src), 0, &mut err as *mut u64 as u64]) };
    assert_ne!(lib, 0, "MSL render lib compile failed: {}", nserr_text(err));
    let vs = unsafe { objc::msg_send(lib, "newFunctionWithName:", &[rt::nsstr("vs_main")]) };
    let fs = unsafe { objc::msg_send(lib, "newFunctionWithName:", &[rt::nsstr("fs_main")]) };
    assert_ne!(vs, 0);
    assert_ne!(fs, 0);

    // Vertex descriptor: pos (float2 @0), uv (float2 @8), col (float4 @16), stride 32 at buffer 0
    let vd = rt::fresh("MTLVertexDescriptor");
    let attrs = unsafe { objc::msg_send(vd, "attributes", &[]) };
    let a0 = unsafe { objc::msg_send(attrs, "objectAtIndexedSubscript:", &[0]) };
    let a1 = unsafe { objc::msg_send(attrs, "objectAtIndexedSubscript:", &[1]) };
    let a2 = unsafe { objc::msg_send(attrs, "objectAtIndexedSubscript:", &[2]) };
    unsafe {
        objc::msg_send(a0, "setFormat:", &[29]); // float2
        objc::msg_send(a0, "setOffset:", &[0]);
        objc::msg_send(a0, "setBufferIndex:", &[0]);
        objc::msg_send(a1, "setFormat:", &[29]); // float2
        objc::msg_send(a1, "setOffset:", &[8]);
        objc::msg_send(a1, "setBufferIndex:", &[0]);
        objc::msg_send(a2, "setFormat:", &[31]); // float4
        objc::msg_send(a2, "setOffset:", &[16]);
        objc::msg_send(a2, "setBufferIndex:", &[0]);
        let layouts = objc::msg_send(vd, "layouts", &[]);
        let l0 = objc::msg_send(layouts, "objectAtIndexedSubscript:", &[0]);
        objc::msg_send(l0, "setStride:", &[32]);
    }

    let rpd = rt::fresh("MTLRenderPipelineDescriptor");
    unsafe {
        objc::msg_send(rpd, "setVertexFunction:", &[vs]);
        objc::msg_send(rpd, "setFragmentFunction:", &[fs]);
        objc::msg_send(rpd, "setVertexDescriptor:", &[vd]);
        let cas = objc::msg_send(rpd, "colorAttachments", &[]);
        let ca0 = objc::msg_send(cas, "objectAtIndexedSubscript:", &[0]);
        objc::msg_send(ca0, "setPixelFormat:", &[80]); // BGRA8Unorm
    }
    let rps = unsafe { objc::msg_send(dev, "newRenderPipelineStateWithDescriptor:error:", &[rpd, &mut err as *mut u64 as u64]) };
    assert_ne!(rps, 0, "newRenderPipelineStateWithDescriptor failed: {}", nserr_text(err));

    // Create 4x4 pure green RGBA8 texture + sampler
    let tdesc = unsafe {
        objc::msg_send(objc::class_by_name("MTLTextureDescriptor"), "texture2DDescriptorWithPixelFormat:width:height:mipmapped:", &[70, 4, 4, 0])
    };
    let src_tex = unsafe { objc::msg_send(dev, "newTextureWithDescriptor:", &[tdesc]) };
    let mut green = [0u8; 64];
    for px in green.chunks_exact_mut(4) {
        px.copy_from_slice(&[0, 255, 0, 255]);
    }
    send_replace_region(src_tex, obj::MtlRegion { origin: obj::MtlOrigin::default(), size: obj::MtlSize { w: 4, h: 4, d: 1 } }, 0, green.as_ptr(), 16);
    let sdesc = rt::fresh("MTLSamplerDescriptor");
    let samp = unsafe { objc::msg_send(dev, "newSamplerStateWithDescriptor:", &[sdesc]) };

    // Create CAMetalLayer (64x64 BGRA8Unorm) -> nextDrawable (backed by IOSurface + VkImage)
    let layer = unsafe { objc::msg_send(objc::class_by_name("CAMetalLayer"), "new", &[]) };
    unsafe {
        objc::msg_send(layer, "setDevice:", &[dev]);
        objc::msg_send(layer, "setPixelFormat:", &[80]);
    }
    send_set_drawable_size(layer, 64.0, 64.0);
    let drawable = unsafe { objc::msg_send(layer, "nextDrawable", &[]) };
    assert_ne!(drawable, 0);
    let rt_tex = unsafe { objc::msg_send(drawable, "texture", &[]) };
    assert_ne!(rt_tex, 0);

    // Vertex buffer: large centered triangle with white color (so result = pure green from texture!)
    #[repr(C)]
    struct V { x: f32, y: f32, u: f32, v: f32, r: f32, g: f32, b: f32, a: f32 }
    let verts = [
        V { x: 0.0, y: 0.8, u: 0.5, v: 0.5, r: 1.0, g: 1.0, b: 1.0, a: 1.0 },
        V { x: 0.8, y: -0.8, u: 0.5, v: 0.5, r: 1.0, g: 1.0, b: 1.0, a: 1.0 },
        V { x: -0.8, y: -0.8, u: 0.5, v: 0.5, r: 1.0, g: 1.0, b: 1.0, a: 1.0 },
    ];
    let vbuf = unsafe {
        objc::msg_send(dev, "newBufferWithBytes:length:options:", &[verts.as_ptr() as u64, std::mem::size_of_val(&verts) as u64, 0])
    };
    let identity: [f32; 16] = [
        1.0, 0.0, 0.0, 0.0,
        0.0, 1.0, 0.0, 0.0,
        0.0, 0.0, 1.0, 0.0,
        0.0, 0.0, 0.0, 1.0,
    ];

    let pass = rt::fresh("MTLRenderPassDescriptor");
    let pcas = unsafe { objc::msg_send(pass, "colorAttachments", &[]) };
    let pca0 = unsafe { objc::msg_send(pcas, "objectAtIndexedSubscript:", &[0]) };
    unsafe {
        objc::msg_send(pca0, "setTexture:", &[rt_tex]);
        objc::msg_send(pca0, "setLoadAction:", &[2]); // Clear
        objc::msg_send(pca0, "setStoreAction:", &[1]); // Store
    }
    send_set_clear_color(pca0, obj::MtlClearColor { r: 0.0, g: 0.0, b: 0.5, a: 1.0 });

    let q = unsafe { objc::msg_send(dev, "newCommandQueue", &[]) };
    let cb = unsafe { objc::msg_send(q, "commandBuffer", &[]) };
    let enc = unsafe { objc::msg_send(cb, "renderCommandEncoderWithDescriptor:", &[pass]) };
    unsafe {
        objc::msg_send(enc, "setRenderPipelineState:", &[rps]);
        objc::msg_send(enc, "setVertexBuffer:offset:atIndex:", &[vbuf, 0, 0]);
        objc::msg_send(enc, "setVertexBytes:length:atIndex:", &[identity.as_ptr() as u64, 64, 1]);
        objc::msg_send(enc, "setFragmentTexture:atIndex:", &[src_tex, 0]);
        objc::msg_send(enc, "setFragmentSamplerState:atIndex:", &[samp, 0]);
        objc::msg_send(enc, "drawPrimitives:vertexStart:vertexCount:", &[3, 0, 3]);
        objc::msg_send(enc, "endEncoding", &[]);
        objc::msg_send(cb, "presentDrawable:", &[drawable]);
        objc::msg_send(cb, "commit", &[]);
        objc::msg_send(cb, "waitUntilCompleted", &[]);
    }

    // Readback via texture_rgba (BGRA->RGBA converted) AND verify IOSurface synced for AppKit!
    let (w, h, rgba) = obj::texture_rgba(rt_tex).expect("texture_rgba");
    assert_eq!((w, h), (64, 64));
    let px = |x: usize, y: usize| -> [u8; 4] {
        let i = (y * 64 + x) * 4;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    };
    let corner = px(2, 2);
    let center = px(32, 32);
    eprintln!("triangle render readback: corner={corner:?} center={center:?}");
    assert!(corner[2] >= 110 && corner[1] < 20 && corner[0] < 20, "corner should be clear blue: {corner:?}");
    assert!(center[1] >= 240 && center[0] < 20 && center[2] < 20, "center should be textured green: {center:?}");

    // Verify CAMetalDrawable's backing IOSurface received the rendered BGRA pixels!
    let surf = unsafe { objc::msg_send(rt_tex, "iosurface", &[]) };
    assert_ne!(surf, 0, "CAMetalDrawable texture should be IOSurface-backed");
    let sb = iokit::bytes_of(surf as _).expect("IOSurface bytes");
    let center_bgra = unsafe { std::slice::from_raw_parts(sb.ptr.add(32 * sb.bpr + 32 * 4), 4) };
    assert!(center_bgra[1] >= 240, "IOSurface center green channel should be synced: {center_bgra:?}");
}

#[test]
fn msl_blender_materialx_skia_angle_dawn_shaders() {
    ensure();
    let Some(_) = vk::gpu() else { return };

    // 1) Real Blender 4.5 MaterialX MSL library sources!
    let mx_root = "/home/jordan/obuntu-mac-work/apps/blender/Blender.app/Contents/Resources/lib/materialx/libraries";
    let mut blender_src = String::from("#include <metal_stdlib>\nusing namespace metal;\n");
    blender_src.push_str("struct LightData { float3 position; float3 color; float intensity; float decay_rate; };\n");
    blender_src.push_str("struct lightshader { float3 intensity; float3 direction; };\n");
    for rel in [
        "stdlib/genmsl/lib/mx_math.metal",
        "stdlib/genmsl/lib/mx_texture.metal",
        "stdlib/genmsl/lib/mx_sampling.metal",
        "lights/genmsl/mx_point_light.metal",
    ] {
        let p = format!("{mx_root}/{rel}");
        if let Ok(text) = std::fs::read_to_string(&p) {
            blender_src.push_str(&text);
            blender_src.push('\n');
        }
    }
    blender_src.push_str(r#"
        struct FSIn { float4 pos [[position]]; float2 uv; float3 world_pos; };
        fragment float4 blender_mx_frag(
            FSIn in [[stage_in]],
            texture2d<float> albedo [[texture(0)]],
            sampler s [[sampler(0)]],
            constant LightData& light [[buffer(0)]])
        {
            MetalTexture mt = { albedo, s };
            float4 base = texture(mt, in.uv);
            float2 ss = mx_compute_sample_size_uv(in.uv, 1.0f, 0.0f);
            float m = mx_mod(ss.x + mx_square(in.uv.x), 1.0f);
            float inv = mx_inversesqrt(m + 0.01f);
            lightshader ls;
            mx_point_light(light, in.world_pos, ls);
            float3x3 mat = float3x3(1.0f);
            float3x3 im = mx_inverse(mat);
            float3 lit = (im * (base.rgb * ls.intensity)) * saturate(inv);
            return float4(lit, base.a);
        }
    "#);

    // 2) Representative Skia MSL (analytic rounded-rect + color matrix)
    let skia_src = r#"
        #include <metal_stdlib>
        using namespace metal;
        struct SkVSOut { float4 pos [[position]]; float2 local; float4 color; };
        struct SkUniforms { float4x4 matrix; float4 rect; float radius; };
        vertex SkVSOut skia_vs(uint vid [[vertex_id]], constant SkUniforms& u [[buffer(0)]]) {
            float2 p = float2((vid & 1) ? 1.0f : -1.0f, (vid & 2) ? 1.0f : -1.0f);
            SkVSOut o;
            o.pos = u.matrix * float4(p, 0.0f, 1.0f);
            o.local = p * u.rect.zw;
            o.color = float4(0.2f, 0.6f, 0.9f, 1.0f);
            return o;
        }
        fragment float4 skia_fs(SkVSOut in [[stage_in]], constant SkUniforms& u [[buffer(0)]]) {
            float2 d = abs(in.local) - (u.rect.zw - float2(u.radius));
            float dist = length(max(d, float2(0.0f))) + min(max(d.x, d.y), 0.0f) - u.radius;
            float cov = saturate(0.5f - dist);
            if (cov <= 0.0f) { discard_fragment(); }
            return float4(in.color.rgb * cov, in.color.a * cov);
        }
    "#;

    // 3) Representative ANGLE MSL (uniform buffer, flat varyings, switch)
    let angle_src = r#"
        #include <metal_stdlib>
        using namespace metal;
        struct AngleOut { float4 pos [[position]]; int mode [[flat]]; float2 uv; };
        fragment float4 angle_fs(AngleOut in [[stage_in]], texture2d<float> t [[texture(0)]], sampler s [[sampler(0)]]) {
            float4 c = t.sample(s, in.uv);
            switch (in.mode) {
                case 0: return c;
                case 1: return float4(c.bgr, c.a);
                default: return float4(1.0f - c.rgb, c.a);
            }
        }
    "#;

    // 4) Representative Dawn / WebGPU MSL (threadgroup shared memory, barrier, atomics, simd_sum, bitcast)
    let dawn_src = r#"
        #include <metal_stdlib>
        using namespace metal;
        kernel void dawn_reduce(
            device const float* src [[buffer(0)]],
            device atomic_uint* out_bits [[buffer(1)]],
            uint gid [[thread_position_in_grid]],
            uint lid [[thread_index_in_threadgroup]])
        {
            threadgroup float shared_data[64];
            shared_data[lid & 63u] = src[gid];
            threadgroup_barrier(mem_flags::mem_threadgroup);
            float total = simd_sum(shared_data[lid & 63u]);
            if ((lid & 31u) == 0u) {
                uint bits = as_type<uint>(total);
                atomic_fetch_add_explicit(out_bits, bits & 1u, memory_order_relaxed);
            }
        }
    "#;

    let mut validated = 0usize;
    for (tag, src) in [
        ("Blender MaterialX", blender_src.as_str()),
        ("Skia", skia_src),
        ("ANGLE", angle_src),
        ("Dawn/WebGPU", dawn_src),
    ] {
        let funcs = msl::compile_library(src, &[], &abi::ConstMap::default())
            .unwrap_or_else(|e| panic!("{tag} MSL compile failed: {e}"));
        assert!(!funcs.is_empty(), "{tag} produced no entry points");
        for cf in funcs {
            let m = gpu::shader_module(&cf.spirv)
                .unwrap_or_else(|e| panic!("{tag} '{}' VkShaderModule failed: {e}", cf.name));
            gpu::destroy_module(m);
            if cf.stage == abi::Stage::Compute {
                let cp = pipeline::create_compute_pipeline(cf.clone())
                    .unwrap_or_else(|e| panic!("{tag} '{}' compute pipeline failed: {e}", cf.name));
                drop(cp);
            }
            validated += 1;
        }
    }
    eprintln!("MSL real-world suite: {validated} shader modules compiled & validated on RTX 2000 Ada (Blender MaterialX + Skia + ANGLE + Dawn)");
    assert!(validated >= 5);
}

/// Build a typed LLVM bitcode compute kernel with a loop, phi nodes, float ALU, and `air.fast_sqrt.f32`:
/// `out[tid] = sqrt(sum_{k=0..4} (inp[tid] + float(k)))`
fn encode_air_float_loop_kernel() -> Vec<u8> {
    let mut w = air::Bits::new();
    w.prefix.extend_from_slice(&[b'B', b'C', 0xC0, 0xDE]);
    w.enter_vbr8(8, |w| {
        w.record(1, &[1]); // version 1 (uses VALUE_SYMTAB)
        // TYPE_BLOCK_ID_NEW (17)
        // 0: void
        // 1: float
        // 2: i32
        // 3: i1
        // 4: float* (as 1)
        // 5: fn void(float*, float*, i32)
        // 6: fn float(float)  [air.fast_sqrt.f32]
        w.enter_vbr8(17, |w| {
            w.record(1, &[7]);       // NUMENTRY
            w.record(2, &[]);        // 0: void
            w.record(3, &[]);        // 1: float
            w.record(7, &[32]);      // 2: i32
            w.record(7, &[1]);       // 3: i1
            w.record(8, &[1, 1]);    // 4: float* addrspace(1)
            w.record(21, &[0, 0, 4, 4, 2]); // 5: void(float*, float*, i32)
            w.record(21, &[0, 1, 1]);       // 6: float(float)
        });
        // MODULE declarations:
        // val 0: func @air_loop (ty 5, def)
        // val 1: func @air.fast_sqrt.f32 (ty 6, proto)
        w.record(8, &[5, 0, 0]);
        w.record(8, &[6, 0, 1]);
        // CONSTANTS_BLOCK (11):
        // val 2: float 0.0
        // val 3: i32 0
        // val 4: i32 1
        // val 5: i32 4
        w.enter_vbr8(11, |w| {
            w.record(1, &[1]); // SETTYPE float
            w.record(2, &[]);  // val 2: 0.0f
            w.record(1, &[2]); // SETTYPE i32
            w.record(2, &[]);  // val 3: 0
            w.record(4, &[2]); // val 4: +1 (svbr 2)
            w.record(4, &[8]); // val 5: +4 (svbr 8)
        });
        // METADATA_BLOCK (15) -> air.kernel with buffer(0), buffer(1), thread_position_in_grid
        w.enter_vbr8(15, |w| {
            let mstr = |w: &mut air::Bits, s: &str| {
                let ops: Vec<u32> = s.bytes().map(|b| b as u32).collect();
                w.record(1, &ops);
            };
            mstr(w, "air.buffer");                  // md 0
            mstr(w, "air.location_index");          // md 1
            mstr(w, "air.thread_position_in_grid"); // md 2
            w.record(2, &[5, 0]);                   // md 3: func val 0
            w.record(2, &[2, 3]);                   // md 4: i32 0
            w.record(2, &[2, 4]);                   // md 5: i32 1
            w.record(2, &[2, 4]);                   // md 6: i32 1 (placeholder -> arg 2 below uses md 8)
            // Build i32 2 constant? Actually arg 2 has metadata value: let's add i32 2 at md 7? Wait: use val 5 (=4) not needed;
            // Let's keep md indices crystal clear:
            w.record(3, &[5, 1, 2, 5]);             // md 7: [arg 0, "air.buffer", "air.location_index", 0]
            w.record(3, &[6, 1, 2, 6]);             // md 8: [arg 1, "air.buffer", "air.location_index", 1]
            // md 9: empty outputs []
            w.record(3, &[]);
            // md 10: inputs [md 7, md 8]  (arg 2 falls back or we add air.thread_position_in_grid)
            // Actually add i32 2 via constant val 6? Easier: let's put arg 2 in metadata by emitting 2 as a constant in block 11 above!
            w.record(3, &[8, 9]);                   // md 10: [md 7, md 8]
            w.record(3, &[4, 10, 11]);              // md 11: [func, outs, ins]
            let kn: Vec<u32> = b"air.kernel".iter().map(|&b| b as u32).collect();
            w.record(4, &kn);
            w.record(10, &[11]);
        });
        // VALUE_SYMTAB_BLOCK (14)
        w.enter_vbr8(14, |w| {
            let mut r0 = vec![0u32];
            r0.extend(b"air_loop".iter().map(|&b| b as u32));
            w.record(1, &r0);
            let mut r1 = vec![1u32];
            r1.extend(b"air.fast_sqrt.f32".iter().map(|&b| b as u32));
            w.record(1, &r1);
        });
        // FUNCTION_BLOCK (12):
        // mod values = 0..6 (6 values). Params:
        // val 6: inp (float*)
        // val 7: outp (float*)
        // val 8: tid (i32) -> wait: let's bind arg 2 via air.thread_position_in_grid!
        // Let's make tid = param 2 (val 8):
        // bb0:
        //   val 9:  gep float, inp(6), tid(8)
        //   val 10: load float, val 9
        //   br bb1
        // bb1:
        //   val 11: phi i32 [0(3), bb0], [i_next(15), bb1]
        //   val 12: phi float [0.0(2), bb0], [acc_next(14), bb1]
        //   val 13: sitofp i32 val 11 -> float
        //   val 14: fadd val 12, val 10  (acc + inp[tid]) -> plus val 13? Let's do:
        //           val 14 = fadd val 10, val 13  (inp[tid] + float(i))
        //           val 15 = fadd val 12, val 14  (acc + inp[tid] + float(i))
        //           val 16 = add i32 val 11, 1(4)
        //           val 17 = icmp ult(36) val 16, 4(5)
        //           condbr bb1, bb2, val 17
        // bb2:
        //   val 18: call air.fast_sqrt.f32(1)(val 15)
        //   val 19: gep float, outp(7), tid(8)
        //   store ptr=19, val=18
        //   ret
        w.enter_vbr8(12, |w| {
            w.record(1, &[3]); // 3 basic blocks
            // bb0:
            // next=9: gep [inbounds=1, elem_ty=1(float), ptr=9-6=3, idx=9-8=1] -> val 9
            w.record(43, &[1, 1, 3, 1]);
            // next=10: load [ptr=10-9=1, ty=1, align=4, vol=0] -> val 10
            w.record(20, &[1, 1, 3, 0]);
            // br bb1
            w.record(11, &[1]);
            // bb1:
            // next=11: phi i32(2): [val=3 -> delta=11-3=8 -> svbr=16, bb=0], [val=16 -> delta=11-16=-5 -> svbr=11, bb=1] -> val 11
            w.record(16, &[2, 16, 0, 11, 1]);
            // next=12: phi float(1): [val=2 -> delta=12-2=10 -> svbr=20, bb=0], [val=15 -> delta=12-15=-3 -> svbr=7, bb=1] -> val 12
            w.record(16, &[1, 20, 0, 7, 1]);
            // next=13: cast sitofp(6): [val=13-11=2, dst_ty=1, op=6] -> val 13
            w.record(3, &[2, 1, 6]);
            // next=14: fadd(0): [lhs=14-10=4, rhs=14-13=1, op=0] -> val 14
            w.record(2, &[4, 1, 0]);
            // next=15: fadd(0): [lhs=15-12=3, rhs=15-14=1, op=0] -> val 15
            w.record(2, &[3, 1, 0]);
            // next=16: add(0): [lhs=16-11=5, rhs=16-4=12, op=0] -> val 16
            w.record(2, &[5, 12, 0]);
            // next=17: icmp ult(36): [lhs=17-16=1, rhs=17-5=12, pred=36] -> val 17
            w.record(28, &[1, 12, 36]);
            // condbr [t=1, f=2, cond=18-17=1]
            w.record(11, &[1, 2, 1]);
            // bb2:
            // next=18: call air.fast_sqrt.f32 (val 1): [attr=0, ccinfo=0, callee=18-1=17, arg=18-15=3] -> val 18
            w.record(34, &[0, 0, 17, 3]);
            // next=19: gep [inbounds=1, elem_ty=1, ptr=19-7=12, idx=19-8=11] -> val 19
            w.record(43, &[1, 1, 12, 11]);
            // next=20: store [ptr=20-19=1, val=20-18=2, align=3, vol=0]
            w.record(44, &[1, 2, 3, 0]);
            // ret void
            w.record(10, &[]);
        });
    });
    w.finish()
}

#[test]
fn air_loops_phi_floats_and_real_sketch_metallibs_on_gpu() {
    ensure();
    let Some(_) = vk::gpu() else {
        eprintln!("no vulkan device; skipping air GPU validation");
        return;
    };

    // 1) Test typed AIR with loops + branches + phi + floats + air.fast_sqrt.f32 on GPU!
    // Patch parameter 2 to be thread_position_in_grid by setting metadata on a parsed AirModule directly
    // AND testing the full bitcode round-trip!
    let bc = encode_air_float_loop_kernel();
    let mut parsed = air::bitcode::parse_bitcode(&bc).expect("parse typed AIR bitcode");
    // Attach air.thread_position_in_grid to param 2 (so tid = GlobalInvocationId.x)
    let md_tid_str = parsed.metadata.len();
    parsed.metadata.push(air::bitcode::MdItem::Str("air.thread_position_in_grid".into()));
    let c2_val = parsed.values.len();
    parsed.values.push(air::bitcode::ModValue::Const(air::bitcode::LlvmConst::Int(2, 2)));
    let md_c2 = parsed.metadata.len();
    parsed.metadata.push(air::bitcode::MdItem::Value(2, c2_val));
    let md_arg2 = parsed.metadata.len();
    parsed.metadata.push(air::bitcode::MdItem::Node(vec![Some(md_c2), Some(md_tid_str)]));
    if let Some(air::bitcode::MdItem::Node(ins)) = parsed.metadata.get_mut(10) {
        ins.push(Some(md_arg2));
    }
    let cf = air::lower::lower_module(&parsed, "air_loop", 2, [1, 1, 1]).expect("lower AIR loop/phi/float");
    assert_eq!(cf.spirv[0], 0x0723_0203);

    // Run the translated AIR loop/phi/float kernel on the real NVIDIA GPU!
    let dev = obj::system_device();
    let func_id = rt::fresh("MTLFunction");
    rt::put(func_id, obj::FunctionState { func: cf, label: std::sync::Mutex::new(0) });
    let mut err = 0u64;
    let cps = unsafe { objc::msg_send(dev, "newComputePipelineStateWithFunction:error:", &[func_id, &mut err as *mut u64 as u64]) };
    assert_ne!(cps, 0, "AIR loop/phi compute pipeline failed: {}", rt::text(err));

    let n = 32usize;
    let in_buf = unsafe { objc::msg_send(dev, "newBufferWithLength:options:", &[(n * 4) as u64, 0]) };
    let out_buf = unsafe { objc::msg_send(dev, "newBufferWithLength:options:", &[(n * 4) as u64, 0]) };
    let ip = unsafe { objc::msg_send(in_buf, "contents", &[]) } as *mut f32;
    for i in 0..n {
        unsafe { *ip.add(i) = (i as f32) * 2.0 + 1.0 };
    }
    let q = unsafe { objc::msg_send(dev, "newCommandQueue", &[]) };
    let cb = unsafe { objc::msg_send(q, "commandBuffer", &[]) };
    let enc = unsafe { objc::msg_send(cb, "computeCommandEncoder", &[]) };
    unsafe {
        objc::msg_send(enc, "setComputePipelineState:", &[cps]);
        objc::msg_send(enc, "setBuffer:offset:atIndex:", &[in_buf, 0, 0]);
        objc::msg_send(enc, "setBuffer:offset:atIndex:", &[out_buf, 0, 1]);
    }
    send_dispatch_groups(enc, obj::MtlSize { w: n as u64, h: 1, d: 1 }, obj::MtlSize { w: 1, h: 1, d: 1 });
    unsafe {
        objc::msg_send(enc, "endEncoding", &[]);
        objc::msg_send(cb, "commit", &[]);
        objc::msg_send(cb, "waitUntilCompleted", &[]);
    }
    let op = unsafe { objc::msg_send(out_buf, "contents", &[]) } as *const f32;
    for i in 0..n {
        let x = (i as f32) * 2.0 + 1.0;
        // sum_{k=0..4} (x + k) = 4*x + 6
        let expected = (4.0 * x + 6.0).sqrt();
        let got = unsafe { *op.add(i) };
        assert!((got - expected).abs() < 1e-3, "AIR loop elem {i}: got {got}, expected {expected}");
    }
    eprintln!("AIR compute loop+phi+float+sqrt GPU readback PASSED ({n}/{n} elements exact)");

    // 2) Extract & translate ALL real Apple .metallib files from Sketch.app and validate on NVIDIA GPU!
    let metallibs = [
        "/home/jordan/obuntu-mac-work/apps/sketch/Sketch.app/Contents/Resources/default.metallib",
        "/home/jordan/obuntu-mac-work/apps/sketch/Sketch.app/Contents/Frameworks/SketchRendering.framework/Versions/A/Resources/default.metallib",
        "/home/jordan/obuntu-mac-work/apps/sketch/Sketch.app/Contents/Frameworks/SketchRendering.framework/Versions/A/Resources/GlassLegacy.ci.metallib",
    ];
    let mut total_funcs = 0usize;
    let mut translated_ok = 0usize;
    let mut vk_modules_ok = 0usize;
    let mut vk_pipelines_ok = 0usize;

    let mut sketch_tex_pair: Option<(abi::CompiledFunc, abi::CompiledFunc)> = None;

    for path in metallibs {
        let Ok(bytes) = std::fs::read(path) else { continue };
        let funcs = air::read_metallib(&bytes);
        let mut by_name = std::collections::HashMap::new();
        for f in &funcs {
            total_funcs += 1;
            match air::translate_to_compiled(f) {
                Ok(cf) => {
                    translated_ok += 1;
                    match gpu::shader_module(&cf.spirv) {
                        Ok(m) => {
                            gpu::destroy_module(m);
                            vk_modules_ok += 1;
                            by_name.insert(f.name.clone(), cf);
                        }
                        Err(e) => eprintln!("  VkShaderModule FAIL {path}::{}: {e}", f.name),
                    }
                }
                Err(e) => eprintln!("  AIR translate FAIL {path}::{}: {e}", f.name),
            }
        }
        // Pair real Sketch Vertex + Fragment functions into real Vulkan graphics pipelines!
        for (vname, fname) in [
            ("ConstantColorVertexFunction", "ConstantColorFragmentFunction"),
            ("ColorQuadVertexFunction", "ColorQuadFragmentFunction"),
            ("TextureVertexFunction", "TextureFragmentFunction"),
            ("TextureVertexFunction", "TextureFragmentFunctionNearest"),
            ("ArcVertexFunction", "ArcFragmentFunction"),
        ] {
            if let (Some(vs), Some(fs)) = (by_name.get(vname), by_name.get(fname)) {
                if vname == "TextureVertexFunction" && fname == "TextureFragmentFunction" && sketch_tex_pair.is_none() {
                    sketch_tex_pair = Some((vs.clone(), fs.clone()));
                }
                let rdesc = pipeline::RenderPipeDesc {
                    vs: vs.clone(),
                    fs: Some(fs.clone()),
                    color_attachments: vec![pipeline::ColorBlendDesc {
                        vk_format: 44, // BGRA8Unorm
                        blend_enable: false,
                        src_color: 1, dst_color: 0, color_op: 0,
                        src_alpha: 1, dst_alpha: 0, alpha_op: 0,
                        write_mask: 0xf,
                    }],
                    depth_vk_format: 0,
                    stencil_vk_format: 0,
                    sample_count: 1,
                    rasterization_enabled: true,
                    alpha_to_coverage: false,
                    alpha_to_one: false,
                    vertex_attrs: Vec::new(),
                    vertex_bindings: Vec::new(),
                    label: format!("{vname}+{fname}"),
                };
                match pipeline::RenderPipeline::create(rdesc) {
                    Ok(_) => vk_pipelines_ok += 1,
                    Err(e) => eprintln!("  VkGraphicsPipeline FAIL {vname}+{fname}: {e}"),
                }
            }
        }
    }
    eprintln!("Real Sketch .metallib stats: total={total_funcs}, translated={translated_ok}, vkShaderModules={vk_modules_ok}, vkGraphicsPipelines={vk_pipelines_ok}");
    if total_funcs > 0 {
        assert_eq!(translated_ok, total_funcs, "all real metallib functions should translate");
        assert_eq!(vk_modules_ok, total_funcs, "all translated metallib SPIR-V should create VkShaderModules");
        assert!(vk_pipelines_ok >= 5, "real Sketch graphics pipelines should build on RTX 2000 Ada");
    }

    // 3) Real AIR Vertex + Fragment + Texture sampling render & pixel readback using Sketch.app's
    //    real `TextureVertexFunction` + `TextureFragmentFunction` from `default.metallib`!
    if let Some((vs_cf, fs_cf)) = sketch_tex_pair {
        let vs_buf_idx = vs_cf.buffers_used.first().copied().unwrap_or(0) as u64;
        let fs_tex_idx = fs_cf.textures_used.first().copied().unwrap_or(0) as u64;
        let vs_obj = rt::fresh("MTLFunction");
        let fs_obj = rt::fresh("MTLFunction");
        rt::put(vs_obj, obj::FunctionState { func: vs_cf, label: std::sync::Mutex::new(0) });
        rt::put(fs_obj, obj::FunctionState { func: fs_cf, label: std::sync::Mutex::new(0) });

        // Vertex descriptor: attr 0 (float2 pos @0), attr 1 (float2 offset @8), attr 2 (float2 uv @16), stride 24 at buffer 1
        let vbuf_slot = if vs_buf_idx == 0 { 1u64 } else { 0u64 };
        let vd = rt::fresh("MTLVertexDescriptor");
        unsafe {
            let attrs = objc::msg_send(vd, "attributes", &[]);
            for i in 0..3u64 {
                let a = objc::msg_send(attrs, "objectAtIndexedSubscript:", &[i]);
                objc::msg_send(a, "setFormat:", &[29]); // float2
                objc::msg_send(a, "setOffset:", &[i * 8]);
                objc::msg_send(a, "setBufferIndex:", &[vbuf_slot]);
            }
            let layouts = objc::msg_send(vd, "layouts", &[]);
            let l = objc::msg_send(layouts, "objectAtIndexedSubscript:", &[vbuf_slot]);
            objc::msg_send(l, "setStride:", &[24]);
        }
        let rpd = rt::fresh("MTLRenderPipelineDescriptor");
        unsafe {
            objc::msg_send(rpd, "setVertexFunction:", &[vs_obj]);
            objc::msg_send(rpd, "setFragmentFunction:", &[fs_obj]);
            objc::msg_send(rpd, "setVertexDescriptor:", &[vd]);
            let cas = objc::msg_send(rpd, "colorAttachments", &[]);
            let ca0 = objc::msg_send(cas, "objectAtIndexedSubscript:", &[0]);
            objc::msg_send(ca0, "setPixelFormat:", &[70]); // RGBA8Unorm
        }
        let mut rerr = 0u64;
        let rps = unsafe { objc::msg_send(dev, "newRenderPipelineStateWithDescriptor:error:", &[rpd, &mut rerr as *mut u64 as u64]) };
        assert_ne!(rps, 0, "Sketch AIR Texture render pipeline failed: {}", nserr_text(rerr));

        // 4x4 pure cyan (R=0, G=200, B=255, A=255) source texture + 16x16 render target
        let src_td = unsafe {
            objc::msg_send(objc::class_by_name("MTLTextureDescriptor"), "texture2DDescriptorWithPixelFormat:width:height:mipmapped:", &[70, 4, 4, 0])
        };
        let src_tex = unsafe { objc::msg_send(dev, "newTextureWithDescriptor:", &[src_td]) };
        let mut cyan = [0u8; 4 * 4 * 4];
        for px in cyan.chunks_exact_mut(4) {
            px.copy_from_slice(&[0, 200, 255, 255]);
        }
        send_replace_region(src_tex, obj::MtlRegion { origin: obj::MtlOrigin::default(), size: obj::MtlSize { w: 4, h: 4, d: 1 } }, 0, cyan.as_ptr(), 16);

        let rt_td = unsafe {
            objc::msg_send(objc::class_by_name("MTLTextureDescriptor"), "texture2DDescriptorWithPixelFormat:width:height:mipmapped:", &[70, 16, 16, 0])
        };
        unsafe { objc::msg_send(rt_td, "setUsage:", &[4 | 1]) }; // RenderTarget | ShaderRead
        let rt_tex = unsafe { objc::msg_send(dev, "newTextureWithDescriptor:", &[rt_td]) };

        let sd = rt::fresh("MTLSamplerDescriptor");
        unsafe {
            objc::msg_send(sd, "setMinFilter:", &[1]);
            objc::msg_send(sd, "setMagFilter:", &[1]);
        }
        let samp = unsafe { objc::msg_send(dev, "newSamplerStateWithDescriptor:", &[sd]) };

        // Fullscreen triangle covering [-1, 1]^2
        let verts: [[f32; 6]; 3] = [
            [-1.0, -1.0, 0.0, 0.0, 0.0, 0.0],
            [ 3.0, -1.0, 0.0, 0.0, 2.0, 0.0],
            [-1.0,  3.0, 0.0, 0.0, 0.0, 2.0],
        ];
        let vbuf = unsafe { objc::msg_send(dev, "newBufferWithBytes:length:options:", &[verts.as_ptr() as u64, std::mem::size_of_val(&verts) as u64, 0]) };
        // Two 4x4 identity matrices for MatrixUniforms
        let id4: [f32; 16] = [
            1.0, 0.0, 0.0, 0.0,
            0.0, 1.0, 0.0, 0.0,
            0.0, 0.0, 1.0, 0.0,
            0.0, 0.0, 0.0, 1.0,
        ];
        let mut mat_uniforms = [0f32; 32];
        mat_uniforms[0..16].copy_from_slice(&id4);
        mat_uniforms[16..32].copy_from_slice(&id4);

        let pass = rt::fresh("MTLRenderPassDescriptor");
        unsafe {
            let cas = objc::msg_send(pass, "colorAttachments", &[]);
            let ca0 = objc::msg_send(cas, "objectAtIndexedSubscript:", &[0]);
            objc::msg_send(ca0, "setTexture:", &[rt_tex]);
            objc::msg_send(ca0, "setLoadAction:", &[2]); // Clear
            objc::msg_send(ca0, "setStoreAction:", &[1]); // Store
            send_set_clear_color(ca0, obj::MtlClearColor { r: 1.0, g: 0.0, b: 0.0, a: 1.0 });
        }
        let cb2 = unsafe { objc::msg_send(q, "commandBuffer", &[]) };
        let renc = unsafe { objc::msg_send(cb2, "renderCommandEncoderWithDescriptor:", &[pass]) };
        unsafe {
            objc::msg_send(renc, "setRenderPipelineState:", &[rps]);
            objc::msg_send(renc, "setVertexBuffer:offset:atIndex:", &[vbuf, 0, vbuf_slot]);
            objc::msg_send(renc, "setVertexBytes:length:atIndex:", &[mat_uniforms.as_ptr() as u64, std::mem::size_of_val(&mat_uniforms) as u64, vs_buf_idx]);
            objc::msg_send(renc, "setFragmentTexture:atIndex:", &[src_tex, fs_tex_idx]);
            objc::msg_send(renc, "setFragmentSamplerState:atIndex:", &[samp, 0]);
            objc::msg_send(renc, "drawPrimitives:vertexStart:vertexCount:", &[3, 0, 3]);
            objc::msg_send(renc, "endEncoding", &[]);
            objc::msg_send(cb2, "commit", &[]);
            objc::msg_send(cb2, "waitUntilCompleted", &[]);
        }
        let mut pixels = vec![0u8; 16 * 16 * 4];
        send_get_bytes(rt_tex, pixels.as_mut_ptr(), 16 * 4, obj::MtlRegion { origin: obj::MtlOrigin::default(), size: obj::MtlSize { w: 16, h: 16, d: 1 } }, 0);
        let center = &pixels[(8 * 16 + 8) * 4..(8 * 16 + 8) * 4 + 4];
        eprintln!("Real Sketch AIR TextureVertex+TextureFragment GPU render readback: center={center:?}");
        assert!(center[0] < 10 && center[1] > 190 && center[2] > 245 && center[3] == 255, "expected sampled cyan [0,200,255,255], got {center:?}");
    }
}

#[test]
fn heaps_shared_events_blits_mipmaps_and_device_limits() {
    ensure();
    let Some(_) = vk::gpu() else { return };
    let dev = obj::system_device();

    // 1) MTLDevice properties & limits
    let ws = unsafe { objc::msg_send(dev, "recommendedMaxWorkingSetSize", &[]) };
    let max_buf = unsafe { objc::msg_send(dev, "maxBufferLength", &[]) };
    let mac2 = unsafe { objc::msg_send(dev, "supportsFamily:", &[2002]) };
    let metal3 = unsafe { objc::msg_send(dev, "supportsFamily:", &[5001]) };
    let msaa4 = unsafe { objc::msg_send(dev, "supportsTextureSampleCount:", &[4]) };
    let align = unsafe { objc::msg_send(dev, "minimumLinearTextureAlignmentForPixelFormat:", &[70]) };
    assert!(ws > 0, "working set should be > 0");
    assert!(max_buf >= (256 << 20));
    assert_eq!(mac2 & 0xff, 1);
    assert_eq!(metal3 & 0xff, 1);
    assert_eq!(msaa4 & 0xff, 1);
    assert!(align >= 16);

    // 2) MTLHeap sub-allocation
    let hdesc = rt::fresh("MTLHeapDescriptor");
    unsafe {
        objc::msg_send(hdesc, "setSize:", &[1 << 20]);
        objc::msg_send(hdesc, "setStorageMode:", &[0]); // Shared
    }
    let heap = unsafe { objc::msg_send(dev, "newHeapWithDescriptor:", &[hdesc]) };
    assert_ne!(heap, 0);
    let hbuf = unsafe { objc::msg_send(heap, "newBufferWithLength:options:", &[4096, 0]) };
    assert_ne!(hbuf, 0);
    let used = unsafe { objc::msg_send(heap, "usedSize", &[]) };
    assert!(used >= 4096, "heap usedSize={used}");

    // 3) MTLSharedEvent (timeline semaphore) + Blit fill + copy + mipmap generation
    let ev = unsafe { objc::msg_send(dev, "newSharedEvent", &[]) };
    assert_eq!(unsafe { objc::msg_send(ev, "signaledValue", &[]) }, 0);

    let b1 = unsafe { objc::msg_send(dev, "newBufferWithLength:options:", &[64, 0]) };
    let b2 = unsafe { objc::msg_send(dev, "newBufferWithLength:options:", &[64, 0]) };

    // 8x8 mipmapped RGBA8 texture (4 mip levels: 8x8, 4x4, 2x2, 1x1)
    let td = unsafe {
        objc::msg_send(objc::class_by_name("MTLTextureDescriptor"), "texture2DDescriptorWithPixelFormat:width:height:mipmapped:", &[70, 8, 8, 1])
    };
    let tex = unsafe { objc::msg_send(dev, "newTextureWithDescriptor:", &[td]) };
    assert_eq!(unsafe { objc::msg_send(tex, "mipmapLevelCount", &[]) }, 4);
    let mut checker = [0u8; 8 * 8 * 4];
    for y in 0..8usize {
        for x in 0..8usize {
            let v = if (x + y) % 2 == 0 { 200u8 } else { 40u8 };
            let i = (y * 8 + x) * 4;
            checker[i..i + 4].copy_from_slice(&[v, v, v, 255]);
        }
    }
    send_replace_region(tex, obj::MtlRegion { origin: obj::MtlOrigin::default(), size: obj::MtlSize { w: 8, h: 8, d: 1 } }, 0, checker.as_ptr(), 32);

    let q = unsafe { objc::msg_send(dev, "newCommandQueue", &[]) };
    let cb = unsafe { objc::msg_send(q, "commandBuffer", &[]) };
    let blit = unsafe { objc::msg_send(cb, "blitCommandEncoder", &[]) };
    send_fill_buffer(blit, b1, 0, 64, 0x3c);
    unsafe {
        objc::msg_send(blit, "copyFromBuffer:sourceOffset:toBuffer:destinationOffset:size:", &[b1, 0, b2, 0, 64]);
        objc::msg_send(blit, "generateMipmapsForTexture:", &[tex]);
        objc::msg_send(blit, "endEncoding", &[]);
        objc::msg_send(cb, "encodeSignalEvent:value:", &[ev, 7]);
        objc::msg_send(cb, "commit", &[]);
    }
    let ok = unsafe { objc::msg_send(ev, "waitUntilSignaledValue:timeoutMS:", &[7, 5000]) };
    assert_eq!(ok & 0xff, 1, "timeline semaphore wait should succeed");
    assert!(unsafe { objc::msg_send(ev, "signaledValue", &[]) } >= 7);

    let b2p = unsafe { objc::msg_send(b2, "contents", &[]) } as *const u8;
    assert_eq!(unsafe { *b2p }, 0x3c);
    assert_eq!(unsafe { *b2p.add(63) }, 0x3c);

    // Readback mip level 3 (1x1): average of 200 and 40 is ~120!
    let mut mip3 = [0u8; 4];
    send_get_bytes(tex, mip3.as_mut_ptr(), 4, obj::MtlRegion { origin: obj::MtlOrigin::default(), size: obj::MtlSize { w: 1, h: 1, d: 1 } }, 3);
    eprintln!("mipmap level 3 (1x1) readback: {mip3:?}");
    assert!((105..=135).contains(&mip3[0]), "expected ~120 average in mip 3, got {mip3:?}");
}

/// Blender's Workbench TAA shader pattern: macro-aliased push-constant array through a class
/// member pointer, `y++, i++;` comma statements, `clamp(.., 1e10f)` and `log2`.
#[test]
fn msl_blender_taa_pattern_compute() {
    ensure();
    let Some(_) = vk::gpu() else {
        eprintln!("no vulkan device; skipping msl_blender_taa_pattern_compute");
        return;
    };
    let dev = obj::system_device();
    let src = r#"
        #include <metal_stdlib>
        using namespace metal;
        class Impl {
        public:
          typedef struct { float w[9]; } PC;
          const constant PC *global_uniforms;
        #define w global_uniforms->w
          float4 acc;
          void run(device float* o, float4 base) {
            acc = float4(0.0f);
            int i = 0;
            { int x = -1;
              { int y = -1;
                { float4 c = clamp(base, float4(0.0f), float4(1e10f)); c = log2(c + 1.0f); acc += c * w[i]; }
                y++, i++;
                { float4 c = clamp(base, float4(0.0f), float4(1e10f)); c = log2(c + 1.0f); acc += c * w[i]; }
                y++, i++;
                { float4 c = clamp(base, float4(0.0f), float4(1e10f)); c = log2(c + 1.0f); acc += c * w[i]; }
                y++, i++;
              }
              x++;
            }
            o[0] = clamp(base, float4(0.0f), float4(1e10f)).x;
            o[1] = log2(base.x + 1.0f);
            o[2] = (float)i;
            o[3] = w[4];
            o[4] = acc.x;
          }
        #undef w
        };
        kernel void taa_like(device float* o [[buffer(0)]], constant Impl::PC* uniforms [[buffer(1)]], uint gid [[thread_position_in_grid]]) {
          Impl inst;
          inst.global_uniforms = uniforms;
          if (gid == 0) inst.run(o, float4(0.25f));
        }
    "#;
    let src_ns = rt::nsstr(src);
    let mut err = 0u64;
    let lib = unsafe { objc::msg_send(dev, "newLibraryWithSource:options:error:", &[src_ns, 0, &mut err as *mut u64 as u64]) };
    assert_ne!(lib, 0, "newLibraryWithSource failed: {}", nserr_text(err));
    let fname = rt::nsstr("taa_like");
    let func = unsafe { objc::msg_send(lib, "newFunctionWithName:", &[fname]) };
    assert_ne!(func, 0);
    let cps = unsafe { objc::msg_send(dev, "newComputePipelineStateWithFunction:error:", &[func, &mut err as *mut u64 as u64]) };
    assert_ne!(cps, 0, "pipeline failed: {}", nserr_text(err));
    let out_buf = unsafe { objc::msg_send(dev, "newBufferWithLength:options:", &[64, 0]) };
    let weights: [f32; 9] = [0.0, 0.1, 0.0, 0.1, 0.6, 0.1, 0.0, 0.1, 0.0];
    let q = unsafe { objc::msg_send(dev, "newCommandQueue", &[]) };
    let cb = unsafe { objc::msg_send(q, "commandBuffer", &[]) };
    let enc = unsafe { objc::msg_send(cb, "computeCommandEncoder", &[]) };
    unsafe {
        objc::msg_send(enc, "setComputePipelineState:", &[cps]);
        objc::msg_send(enc, "setBuffer:offset:atIndex:", &[out_buf, 0, 0]);
        objc::msg_send(enc, "setBytes:length:atIndex:", &[weights.as_ptr() as u64, 36, 1]);
    }
    send_dispatch_groups(enc, obj::MtlSize { w: 1, h: 1, d: 1 }, obj::MtlSize { w: 1, h: 1, d: 1 });
    unsafe {
        objc::msg_send(enc, "endEncoding", &[]);
        objc::msg_send(cb, "commit", &[]);
        objc::msg_send(cb, "waitUntilCompleted", &[]);
    }
    let o = unsafe { std::slice::from_raw_parts(objc::msg_send(out_buf, "contents", &[]) as *const f32, 5) };
    eprintln!("taa pattern out: {o:?}");
    assert!((o[0] - 0.25).abs() < 1e-5, "clamp(1e10f) broke: {o:?}");
    assert!((o[1] - 1.25f32.log2()).abs() < 1e-4, "log2: {o:?}");
    assert_eq!(o[2], 3.0, "comma i++ broke: {o:?}");
    assert!((o[3] - 0.6).abs() < 1e-5, "member ptr weights: {o:?}");
    assert!((o[4] - 1.25f32.log2() * 0.1).abs() < 1e-4, "acc: {o:?}");
}

#[test]
fn msl_texture_get_size_with_lod_arg() {
    ensure();
    let Some(_) = vk::gpu() else { return };
    let dev = obj::system_device();
    let src = r#"
        #include <metal_stdlib>
        using namespace metal;
        kernel void sz(device float* o [[buffer(0)]], texture2d<float, access::sample> t [[texture(0)]],
                       sampler s [[sampler(0)]], uint gid [[thread_position_in_grid]]) {
          if (gid != 0) return;
          o[0] = (float)t.get_width();
          o[1] = (float)t.get_height();
          o[2] = (float)t.get_width(0);
          o[3] = (float)t.get_height(0);
          int lod = 0;
          float2 sz = float2(int2(t.get_width(lod), t.get_height(lod)));
          o[4] = sz.x;
          o[5] = t.sample(s, float2(0.5f, 0.5f), level(0.0f)).x;
        }
    "#;
    let mut err = 0u64;
    let lib = unsafe { objc::msg_send(dev, "newLibraryWithSource:options:error:", &[rt::nsstr(src), 0, &mut err as *mut u64 as u64]) };
    assert_ne!(lib, 0, "{}", nserr_text(err));
    let func = unsafe { objc::msg_send(lib, "newFunctionWithName:", &[rt::nsstr("sz")]) };
    let cps = unsafe { objc::msg_send(dev, "newComputePipelineStateWithFunction:error:", &[func, &mut err as *mut u64 as u64]) };
    assert_ne!(cps, 0, "{}", nserr_text(err));
    let td = unsafe { objc::msg_send(objc::class_by_name("MTLTextureDescriptor"), "texture2DDescriptorWithPixelFormat:width:height:mipmapped:", &[115, 8, 4, 0]) };
    let tex = unsafe { objc::msg_send(dev, "newTextureWithDescriptor:", &[td]) };
    let px: Vec<u16> = (0..8 * 4 * 4).map(|_| 0x3400u16).collect(); // 0.25 half
    send_replace_region(tex, obj::MtlRegion { origin: obj::MtlOrigin { x: 0, y: 0, z: 0 }, size: obj::MtlSize { w: 8, h: 4, d: 1 } }, 0, px.as_ptr() as *const u8, 64);
    let sdesc = rt::fresh("MTLSamplerDescriptor");
    let samp = unsafe { objc::msg_send(dev, "newSamplerStateWithDescriptor:", &[sdesc]) };
    let out_buf = unsafe { objc::msg_send(dev, "newBufferWithLength:options:", &[64, 0]) };
    let q = unsafe { objc::msg_send(dev, "newCommandQueue", &[]) };
    let cb = unsafe { objc::msg_send(q, "commandBuffer", &[]) };
    let enc = unsafe { objc::msg_send(cb, "computeCommandEncoder", &[]) };
    unsafe {
        objc::msg_send(enc, "setComputePipelineState:", &[cps]);
        objc::msg_send(enc, "setBuffer:offset:atIndex:", &[out_buf, 0, 0]);
        objc::msg_send(enc, "setTexture:atIndex:", &[tex, 0]);
        objc::msg_send(enc, "setSamplerState:atIndex:", &[samp, 0]);
    }
    send_dispatch_groups(enc, obj::MtlSize { w: 1, h: 1, d: 1 }, obj::MtlSize { w: 1, h: 1, d: 1 });
    unsafe {
        objc::msg_send(enc, "endEncoding", &[]);
        objc::msg_send(cb, "commit", &[]);
        objc::msg_send(cb, "waitUntilCompleted", &[]);
    }
    let o = unsafe { std::slice::from_raw_parts(objc::msg_send(out_buf, "contents", &[]) as *const f32, 6) };
    eprintln!("size test: {o:?}");
    assert_eq!(&o[..5], &[8.0, 4.0, 8.0, 4.0, 8.0], "{o:?}");
    assert!((o[5] - 0.25).abs() < 1e-3, "{o:?}");
}

/// Explicit template method specializations (`template<> SizeVec size_impl<2, 0>(uint lod)`
/// with a trailing defaulted template parameter `bool At = false`) inside a template wrapper
/// struct matching Blender's `_mtl_sampler` / `textureSize()`.
#[test]
fn msl_template_method_specialization_texture_size() {
    ensure();
    let Some(_) = vk::gpu() else { return };
    let dev = obj::system_device();
    let src = r#"
        #include <metal_stdlib>
        using namespace metal;
        template<typename T, typename TextureT, int Dim, int Array, bool Atomic = false>
        struct Wrapper {
            template<typename U, int S>
            using vec_or_scalar = typename metal::conditional<S == 1, U, vec<U, S>>::type;
            using SizeVec = vec_or_scalar<int, Dim + Array>;
            thread TextureT *texture;
            thread sampler *samp;
            template<int dim, int array, bool At = false> SizeVec size_impl(uint lod) const {}
            template<> SizeVec size_impl<1, 0>(uint lod) const { return SizeVec(texture->get_width()); }
            template<> SizeVec size_impl<2, 0>(uint lod) const { return SizeVec(texture->get_width(lod), texture->get_height(lod)); }
            template<> SizeVec size_impl<2, 1>(uint lod) const { return SizeVec(texture->get_width(lod), texture->get_height(lod), texture->get_array_size()); }
            SizeVec size(int lod = 0) const { return size_impl<Dim, Array, Atomic>(uint(lod)); }
            float4 sample_at(float2 uv) const { return texture->sample(*samp, uv); }
        };
        template<typename SamplerT, typename SizeVec = typename SamplerT::SizeVec>
        SizeVec myTextureSize(SamplerT s, int lod) { return s.size(lod); }
        struct VOut { float4 pos [[position]]; };
        vertex VOut vs(uint vid [[vertex_id]]) {
            float2 p = float2((vid << 1) & 2, vid & 2);
            VOut o; o.pos = float4(p * 2.0 - 1.0, 0.0, 1.0); return o;
        }
        fragment float4 fs(VOut v [[stage_in]],
                           texture2d<float, access::sample> t [[texture(0)]],
                           sampler s [[sampler(0)]]) {
            Wrapper<float, texture2d<float, access::sample>, 2, 0> w;
            w.texture = &t;
            w.samp = &s;
            float2 texel_size = 1.0f / float2(myTextureSize(w, 0));
            float2 uv = v.pos.xy * texel_size;
            return w.sample_at(uv);
        }
    "#;
    let mut err = 0u64;
    let lib = unsafe { objc::msg_send(dev, "newLibraryWithSource:options:error:", &[rt::nsstr(src), 0, &mut err as *mut u64 as u64]) };
    assert_ne!(lib, 0, "newLibraryWithSource failed: {}", nserr_text(err));
    let vs = unsafe { objc::msg_send(lib, "newFunctionWithName:", &[rt::nsstr("vs")]) };
    let fs = unsafe { objc::msg_send(lib, "newFunctionWithName:", &[rt::nsstr("fs")]) };
    assert_ne!(vs, 0);
    assert_ne!(fs, 0);
    let rpd = rt::fresh("MTLRenderPipelineDescriptor");
    unsafe {
        objc::msg_send(rpd, "setVertexFunction:", &[vs]);
        objc::msg_send(rpd, "setFragmentFunction:", &[fs]);
        let cas = objc::msg_send(rpd, "colorAttachments", &[]);
        let ca0 = objc::msg_send(cas, "objectAtIndexedSubscript:", &[0]);
        objc::msg_send(ca0, "setPixelFormat:", &[115]); // RGBA16Float
    }
    let rps = unsafe { objc::msg_send(dev, "newRenderPipelineStateWithDescriptor:error:", &[rpd, &mut err as *mut u64 as u64]) };
    assert_ne!(rps, 0, "PSO failed: {}", nserr_text(err));

    let mk = || unsafe {
        let td = objc::msg_send(objc::class_by_name("MTLTextureDescriptor"), "texture2DDescriptorWithPixelFormat:width:height:mipmapped:", &[115, 8, 4, 0]);
        objc::msg_send(td, "setUsage:", &[0x17]);
        objc::msg_send(dev, "newTextureWithDescriptor:", &[td])
    };
    let src_tex = mk();
    let rt_tex = mk();
    // Only pixel (4, 2) is non-zero (0.5 = 0x3800); if textureSize returned (0,0), sampling would hit the corner (0.0).
    let mut px = vec![0u16; 8 * 4 * 4];
    for c in 0..4 { px[(2 * 8 + 4) * 4 + c] = 0x3800; }
    send_replace_region(src_tex, obj::MtlRegion { origin: obj::MtlOrigin { x: 0, y: 0, z: 0 }, size: obj::MtlSize { w: 8, h: 4, d: 1 } }, 0, px.as_ptr() as *const u8, 64);

    let sdesc = rt::fresh("MTLSamplerDescriptor");
    let samp = unsafe { objc::msg_send(dev, "newSamplerStateWithDescriptor:", &[sdesc]) };
    let pass = rt::fresh("MTLRenderPassDescriptor");
    let pcas = unsafe { objc::msg_send(pass, "colorAttachments", &[]) };
    let pca0 = unsafe { objc::msg_send(pcas, "objectAtIndexedSubscript:", &[0]) };
    unsafe {
        objc::msg_send(pca0, "setTexture:", &[rt_tex]);
        objc::msg_send(pca0, "setLoadAction:", &[2]);
        objc::msg_send(pca0, "setStoreAction:", &[1]);
    }
    send_set_clear_color(pca0, obj::MtlClearColor { r: 0.0, g: 0.0, b: 0.0, a: 0.0 });

    let q = unsafe { objc::msg_send(dev, "newCommandQueue", &[]) };
    let cb = unsafe { objc::msg_send(q, "commandBuffer", &[]) };
    let enc = unsafe { objc::msg_send(cb, "renderCommandEncoderWithDescriptor:", &[pass]) };
    unsafe {
        objc::msg_send(enc, "setRenderPipelineState:", &[rps]);
        objc::msg_send(enc, "setFragmentTexture:atIndex:", &[src_tex, 0]);
        objc::msg_send(enc, "setFragmentSamplerState:atIndex:", &[samp, 0]);
        objc::msg_send(enc, "drawPrimitives:vertexStart:vertexCount:", &[3, 0, 3]);
        objc::msg_send(enc, "endEncoding", &[]);
        objc::msg_send(cb, "commit", &[]);
        objc::msg_send(cb, "waitUntilCompleted", &[]);
    }
    let mut out = vec![0u16; 8 * 4 * 4];
    send_get_bytes(rt_tex, out.as_mut_ptr() as *mut u8, 64, obj::MtlRegion { origin: obj::MtlOrigin { x: 0, y: 0, z: 0 }, size: obj::MtlSize { w: 8, h: 4, d: 1 } }, 0);
    assert_eq!(out[(2 * 8 + 4) * 4], 0x3800, "center pixel (4,2) should sample 0.5 via specialized size_impl<2,0>");
    assert_eq!(out[0], 0x0000, "corner pixel (0,0) should remain 0.0");
}

/// Copying an `MTLRenderPassDescriptor` must preserve `clearColor` (including `alpha == 0.0`,
/// which Blender's `overlay_background` blend depends on).
#[test]
fn render_pass_descriptor_copy_preserves_clear_color() {
    ensure();
    let Some(_) = vk::gpu() else { return };
    let dev = obj::system_device();
    let td = unsafe {
        objc::msg_send(objc::class_by_name("MTLTextureDescriptor"), "texture2DDescriptorWithPixelFormat:width:height:mipmapped:", &[70, 4, 4, 0])
    };
    unsafe { objc::msg_send(td, "setUsage:", &[0x17]); }
    let tex = unsafe { objc::msg_send(dev, "newTextureWithDescriptor:", &[td]) };
    // Pre-fill with opaque white (255, 255, 255, 255).
    let white = [255u8; 4 * 4 * 4];
    send_replace_region(tex, obj::MtlRegion { origin: obj::MtlOrigin::default(), size: obj::MtlSize { w: 4, h: 4, d: 1 } }, 0, white.as_ptr(), 16);

    let pass = rt::fresh("MTLRenderPassDescriptor");
    let ca0 = unsafe {
        let cas = objc::msg_send(pass, "colorAttachments", &[]);
        objc::msg_send(cas, "objectAtIndexedSubscript:", &[0])
    };
    unsafe {
        objc::msg_send(ca0, "setTexture:", &[tex]);
        objc::msg_send(ca0, "setLoadAction:", &[2]); // Clear
        objc::msg_send(ca0, "setStoreAction:", &[1]); // Store
    }
    send_set_clear_color(ca0, obj::MtlClearColor { r: 0.25, g: 0.5, b: 0.75, a: 0.0 });

    // Deep copy via -[MTLRenderPassDescriptor copy] (exactly what Blender's MTLFrameBuffer does).
    let pass_copy = unsafe { objc::msg_send(pass, "copy", &[]) };
    assert_ne!(pass_copy, 0);
    assert_ne!(pass_copy, pass);
    let ca0_copy = unsafe {
        let cas = objc::msg_send(pass_copy, "colorAttachments", &[]);
        objc::msg_send(cas, "objectAtIndexedSubscript:", &[0])
    };
    let cc = obj::get_clear_color(ca0_copy, tex);
    assert!((cc.r - 0.25).abs() < 1e-6 && (cc.g - 0.5).abs() < 1e-6 && (cc.b - 0.75).abs() < 1e-6 && cc.a == 0.0,
        "copied attachment lost clearColor: {cc:?}");

    let q = unsafe { objc::msg_send(dev, "newCommandQueue", &[]) };
    let cb = unsafe { objc::msg_send(q, "commandBuffer", &[]) };
    let enc = unsafe { objc::msg_send(cb, "renderCommandEncoderWithDescriptor:", &[pass_copy]) };
    unsafe {
        objc::msg_send(enc, "endEncoding", &[]);
        objc::msg_send(cb, "commit", &[]);
        objc::msg_send(cb, "waitUntilCompleted", &[]);
    }
    let mut px = [0u8; 4 * 4 * 4];
    send_get_bytes(tex, px.as_mut_ptr(), 16, obj::MtlRegion { origin: obj::MtlOrigin::default(), size: obj::MtlSize { w: 4, h: 4, d: 1 } }, 0);
    assert!((px[0] as i32 - 64).abs() <= 2 && (px[1] as i32 - 128).abs() <= 2 && (px[2] as i32 - 191).abs() <= 2 && px[3] == 0,
        "GPU clear from copied render pass descriptor gave wrong pixel: {:?}", &px[..4]);
    rt::release(pass_copy);
}

/// Blender 5.3.1 MSL shader class pattern:
/// - `constant static constexpr` members inside `struct mtl_Vert`
/// - `thread T &` and `const constant T (&)[N]` / `const constant T (&)[]` reference member fields
/// - C++ constructor initializer lists (`mtl_Vert(...) : gl_Position(mtl_vert_out.gl_Position), ...`)
/// - Unsized array reference entry param with inner attribute `const constant float (&pos [[buffer(0)]])[]`
/// - `const_cast<constant float (&)[]>(pos)` in member initializer
/// - Implicit `this` member helper calls, lvalue writes to thread reference fields, BDA array indexing & swizzles
#[test]
fn msl_blender5_shader_class_refs_ctor_and_const_cast() {
    ensure();
    let Some(_) = vk::gpu() else { return };
    let dev = obj::system_device();
    let vert_src = r#"
        using namespace metal;

        struct mtl_Vert {
            constant static constexpr uint32_t FLAG_A = (1u << 1u);
            constant static constexpr uint32_t FLAG_B = (1u << 2u);
            constant static constexpr uint32_t FLAG_AB = (FLAG_A | FLAG_B);

            const int gl_VertexID;
            thread float4 (&gl_Position);
            thread float4 &vert_out_color;

            struct mtl_VertOut {
                float4 gl_Position [[position]] [[invariant]];
                float4 __vert_out_color [[flat]];
            };

            constant float (&pos)[];
            struct PushConstantBlock {
                float4 rect;
                float4 parameters[4];
            };
            const constant float4 (&rect);
            const constant float4 (&parameters)[4];

            void helper_vert() {
                float2 p = float2((gl_VertexID << 1) & 2, gl_VertexID & 2) * 2.0f - 1.0f;
                gl_Position = float4(p, 0.0f, 1.0f);
                float flag_scale = (FLAG_AB == 6u) ? 1.0f : 0.0f;
                float2 r = rect.xw;
                float4 c = parameters[2];
                vert_out_color = float4(r.x * flag_scale, r.y, c.z + pos[1], c.w);
            }

            void main() { helper_vert(); }

            mtl_Vert(
                const thread int &gl_VertexID,
                thread mtl_VertOut &mtl_vert_out,
                const constant float (&pos)[],
                const constant PushConstantBlock &mtl_pc
            ) :
                gl_VertexID(gl_VertexID),
                gl_Position(mtl_vert_out.gl_Position),
                vert_out_color(mtl_vert_out.__vert_out_color),
                pos(const_cast<constant float (&)[]>(pos)),
                rect(mtl_pc.rect),
                parameters(mtl_pc.parameters) {}
        };

        vertex mtl_Vert::mtl_VertOut bl5_vert(
            uint gl_VertexID [[vertex_id]],
            const constant float (&pos [[buffer(0)]])[],
            constant mtl_Vert::PushConstantBlock *mtl_pc [[buffer(29)]]
        ) {
            mtl_Vert::mtl_VertOut mtl_vert_out;
            mtl_Vert vert_inst { int(gl_VertexID), mtl_vert_out, pos, *mtl_pc };
            vert_inst.main();
            return mtl_vert_out;
        }
    "#;
    let frag_src = r#"
        using namespace metal;

        struct mtl_Frag {
            const thread float4 &vert_out_color;
            struct mtl_VertOut {
                float4 __vert_out_color [[flat]];
            };
            thread float4 &frag_out_color;
            struct mtl_FragOut {
                float4 frag_out_color [[color(0)]];
            };
            struct PushConstantBlock {
                float4 tint;
            };
            const constant float4 (&tint);

            void helper_frag() {
                frag_out_color = float4(vert_out_color.xy, vert_out_color.z * tint.w, 1.0f);
            }
            void main() { helper_frag(); }

            mtl_Frag(
                const thread mtl_VertOut &mtl_vert_out,
                thread mtl_FragOut &mtl_frag_out,
                const constant PushConstantBlock &mtl_pc
            ) :
                vert_out_color(mtl_vert_out.__vert_out_color),
                frag_out_color(mtl_frag_out.frag_out_color),
                tint(mtl_pc.tint) {}
        };

        fragment mtl_Frag::mtl_FragOut bl5_frag(
            const mtl_Frag::mtl_VertOut mtl_frag_in [[stage_in]],
            constant mtl_Frag::PushConstantBlock *mtl_pc [[buffer(29)]]
        ) {
            mtl_Frag::mtl_FragOut mtl_frag_out;
            mtl_Frag frag_inst { mtl_frag_in, mtl_frag_out, *mtl_pc };
            frag_inst.main();
            return mtl_frag_out;
        }
    "#;

    let mut err = 0u64;
    let vlib = unsafe { objc::msg_send(dev, "newLibraryWithSource:options:error:", &[rt::nsstr(vert_src), 0, &mut err as *mut u64 as u64]) };
    assert_ne!(vlib, 0, "bl5 vert lib failed: {}", nserr_text(err));
    let flib = unsafe { objc::msg_send(dev, "newLibraryWithSource:options:error:", &[rt::nsstr(frag_src), 0, &mut err as *mut u64 as u64]) };
    assert_ne!(flib, 0, "bl5 frag lib failed: {}", nserr_text(err));
    let vs = unsafe { objc::msg_send(vlib, "newFunctionWithName:", &[rt::nsstr("bl5_vert")]) };
    let fs = unsafe { objc::msg_send(flib, "newFunctionWithName:", &[rt::nsstr("bl5_frag")]) };
    assert_ne!(vs, 0);
    assert_ne!(fs, 0);

    let rpd = rt::fresh("MTLRenderPipelineDescriptor");
    unsafe {
        objc::msg_send(rpd, "setVertexFunction:", &[vs]);
        objc::msg_send(rpd, "setFragmentFunction:", &[fs]);
        let cas = objc::msg_send(rpd, "colorAttachments", &[]);
        let ca0 = objc::msg_send(cas, "objectAtIndexedSubscript:", &[0]);
        objc::msg_send(ca0, "setPixelFormat:", &[70]); // RGBA8Unorm
    }
    let rps = unsafe { objc::msg_send(dev, "newRenderPipelineStateWithDescriptor:error:", &[rpd, &mut err as *mut u64 as u64]) };
    assert_ne!(rps, 0, "bl5 PSO failed: {}", nserr_text(err));

    let td = unsafe {
        objc::msg_send(objc::class_by_name("MTLTextureDescriptor"), "texture2DDescriptorWithPixelFormat:width:height:mipmapped:", &[70, 4, 4, 0])
    };
    unsafe { objc::msg_send(td, "setUsage:", &[0x17]); }
    let rt_tex = unsafe { objc::msg_send(dev, "newTextureWithDescriptor:", &[td]) };

    // pos = [0.0, 0.25], rect = [0.25, 0.0, 0.0, 0.50] -> rect.xw = (0.25, 0.50),
    // parameters[2] = [0.0, 0.0, 0.25, 1.0] -> c.z + pos[1] = 0.50, tint.w = 1.5 -> b = 0.75.
    let pos_data: [f32; 4] = [0.0, 0.25, 0.0, 0.0];
    let pc_vert: [f32; 20] = [
        0.25, 0.0, 0.0, 0.50, // rect
        0.0, 0.0, 0.0, 0.0,   // parameters[0]
        0.0, 0.0, 0.0, 0.0,   // parameters[1]
        0.0, 0.0, 0.25, 1.0,  // parameters[2]
        0.0, 0.0, 0.0, 0.0,   // parameters[3]
    ];
    let pc_frag: [f32; 4] = [0.0, 0.0, 0.0, 1.5];

    let pos_buf = unsafe { objc::msg_send(dev, "newBufferWithBytes:length:options:", &[pos_data.as_ptr() as u64, 16, 0]) };
    let v_pc_buf = unsafe { objc::msg_send(dev, "newBufferWithBytes:length:options:", &[pc_vert.as_ptr() as u64, 80, 0]) };
    let f_pc_buf = unsafe { objc::msg_send(dev, "newBufferWithBytes:length:options:", &[pc_frag.as_ptr() as u64, 16, 0]) };

    let pass = rt::fresh("MTLRenderPassDescriptor");
    let ca0 = unsafe {
        let cas = objc::msg_send(pass, "colorAttachments", &[]);
        objc::msg_send(cas, "objectAtIndexedSubscript:", &[0])
    };
    unsafe {
        objc::msg_send(ca0, "setTexture:", &[rt_tex]);
        objc::msg_send(ca0, "setLoadAction:", &[2]);
        objc::msg_send(ca0, "setStoreAction:", &[1]);
    }
    send_set_clear_color(ca0, obj::MtlClearColor { r: 0.0, g: 0.0, b: 0.0, a: 0.0 });

    let q = unsafe { objc::msg_send(dev, "newCommandQueue", &[]) };
    let cb = unsafe { objc::msg_send(q, "commandBuffer", &[]) };
    let enc = unsafe { objc::msg_send(cb, "renderCommandEncoderWithDescriptor:", &[pass]) };
    unsafe {
        objc::msg_send(enc, "setRenderPipelineState:", &[rps]);
        objc::msg_send(enc, "setVertexBuffer:offset:atIndex:", &[pos_buf, 0, 0]);
        objc::msg_send(enc, "setVertexBuffer:offset:atIndex:", &[v_pc_buf, 0, 29]);
        objc::msg_send(enc, "setFragmentBuffer:offset:atIndex:", &[f_pc_buf, 0, 29]);
        objc::msg_send(enc, "drawPrimitives:vertexStart:vertexCount:", &[3, 0, 3]);
        objc::msg_send(enc, "endEncoding", &[]);
        objc::msg_send(cb, "commit", &[]);
        objc::msg_send(cb, "waitUntilCompleted", &[]);
    }

    let mut px = [0u8; 4 * 4 * 4];
    send_get_bytes(rt_tex, px.as_mut_ptr(), 16, obj::MtlRegion { origin: obj::MtlOrigin::default(), size: obj::MtlSize { w: 4, h: 4, d: 1 } }, 0);
    // Expected RGBA = (0.25, 0.50, 0.75, 1.0) -> (64, 128, 191, 255)
    assert!((px[0] as i32 - 64).abs() <= 2 && (px[1] as i32 - 128).abs() <= 2 && (px[2] as i32 - 191).abs() <= 2 && px[3] == 255,
        "Blender 5 shader class GPU output mismatch: {:?}", &px[..4]);
}

/// If real Blender 5.3.1 dumped shaders exist in `/tmp/bl5-shaders2`, compile and Vulkan-validate
/// every single shader module AND build graphics pipelines for every matched vertex+fragment pair.
#[test]
fn msl_blender5_dumped_shaders_vk_validate() {
    let dir = std::path::Path::new("/tmp/bl5-shaders2");
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    ensure();
    let Some(_) = vk::gpu() else { return };
    let mut paths: Vec<std::path::PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("metal"))
        .collect();
    paths.sort();
    let mut verts: std::collections::HashMap<String, abi::CompiledFunc> = std::collections::HashMap::new();
    let mut frags: std::collections::HashMap<String, abi::CompiledFunc> = std::collections::HashMap::new();
    let mut modules = 0usize;
    for p in &paths {
        let src = std::fs::read_to_string(p).unwrap();
        let funcs = msl::compile_library(&src, &[], &abi::ConstMap::default())
            .unwrap_or_else(|e| panic!("Blender 5 shader {} failed MSL compile: {e}", p.display()));
        for cf in funcs {
            let m = gpu::shader_module(&cf.spirv)
                .unwrap_or_else(|e| panic!("Blender 5 shader {}::{} VkShaderModule failed: {e}", p.display(), cf.name));
            gpu::destroy_module(m);
            modules += 1;
            if let Some(stem) = cf.name.strip_suffix("_vert") {
                verts.insert(stem.to_string(), cf);
            } else if let Some(stem) = cf.name.strip_suffix("_frag") {
                frags.insert(stem.to_string(), cf);
            }
        }
    }
    let mut pipes = 0usize;
    for (stem, vs) in &verts {
        if let Some(fs) = frags.get(stem) {
            let rdesc = pipeline::RenderPipeDesc {
                vs: vs.clone(),
                fs: Some(fs.clone()),
                color_attachments: vec![pipeline::ColorBlendDesc {
                    vk_format: 37, // R8G8B8A8_UNORM
                    blend_enable: false,
                    src_color: 1,
                    dst_color: 0,
                    color_op: 0,
                    src_alpha: 1,
                    dst_alpha: 0,
                    alpha_op: 0,
                    write_mask: 0xf,
                }],
                depth_vk_format: 0,
                stencil_vk_format: 0,
                sample_count: 1,
                rasterization_enabled: true,
                alpha_to_coverage: false,
                alpha_to_one: false,
                vertex_attrs: Vec::new(),
                vertex_bindings: Vec::new(),
                label: stem.clone(),
            };
            let _rp = pipeline::RenderPipeline::create(rdesc)
                .unwrap_or_else(|e| panic!("Blender 5 pipeline '{stem}' failed Vulkan creation: {e}"));
            pipes += 1;
        }
    }
    eprintln!("Blender 5.3.1 real shaders validated: {modules} VkShaderModules, {pipes} VkPipelines");
    assert!(modules > 0);
}

#[test]
fn msl_eevee_type_traits_dim_workgroup_constexpr_and_quad_user_fn() {
    ensure();
    let Some(_) = vk::gpu() else { return };

    // 1. C++17 `metal::is_integral_v<U>` + SFINAE `ENABLE_IF` + struct template value params (`Dim`, `Cube`)
    //    used as expression values inside methods (`coord[Dim + Cube]`), plus `modf(x, out)`.
    let src_traits_dim = r#"
        #include <metal_stdlib>
        using namespace metal;
        #define ENABLE_IF(cond) thread metal::enable_if_t<(cond)> * = nullptr

        template<typename T, int Dim, int Cube, int Array>
        struct Wrapper {
            template<typename U, int S>
            using vec_or_scalar = typename metal::conditional<S == 1, U, vec<U, S>>::type;
            using IntCoord = vec_or_scalar<int, Dim + Cube + Array>;

            template<typename U = T, int Ar = Array,
                     ENABLE_IF(metal::is_integral_v<U> == true),
                     ENABLE_IF(sizeof(U) == 4),
                     ENABLE_IF(Ar == 0)>
            T tag() const { return T(10); }

            template<typename U = T, int Ar = Array,
                     ENABLE_IF(metal::is_integral_v<U> == true),
                     ENABLE_IF(sizeof(U) == 4),
                     ENABLE_IF(Ar == 1)>
            T tag() const { return T(20); }

            uint layer_idx(IntCoord coord) const {
                return uint(coord[Dim + Cube]);
            }
        };

        kernel void k_traits_dim(device float *out [[buffer(0)]],
                                 uint tid [[thread_position_in_grid]]) {
            Wrapper<uint, 2, 0, 1> w_arr;
            Wrapper<uint, 2, 0, 0> w_non;
            uint l = w_arr.layer_idx(int3(3, 4, 7));
            float whole = 0.0f;
            float frac = modf(3.75f, whole);
            out[0] = float(w_arr.tag());
            out[1] = float(w_non.tag());
            out[2] = float(l);
            out[3] = whole;
            out[4] = frac;
        }
    "#;
    let funcs = msl::compile_library(src_traits_dim, &[], &abi::ConstMap::default())
        .expect("traits/Dim/modf shader must compile");
    let cf = funcs.into_iter().next().unwrap();
    let _cp = pipeline::create_compute_pipeline(cf)
        .expect("traits/Dim/modf compute pipeline must validate on Vulkan");

    // 2. Unspecialized function constant inside [[buffer(base + N)]] with `constant SStruct&` lvalue.
    let src_argbuf_ref = r#"
        #include <metal_stdlib>
        using namespace metal;
        constant int BASE_IDX [[function_constant(0)]];
        struct SStruct {
            array<sampler, 16> sampler_args [[id(0)]];
        };
        struct Holder {
            constant sampler *samp;
        };
        vertex float4 v_samplers(
            constant SStruct& samplers [[buffer(BASE_IDX + 13)]],
            uint vid [[vertex_id]])
        {
            Holder h;
            h.samp = &samplers.sampler_args[6];
            return float4(float(vid), 0.0f, 0.0f, 1.0f);
        }
    "#;
    let vfuncs = msl::compile_library(src_argbuf_ref, &[], &abi::ConstMap::default())
        .expect("unspecialized buffer ref lvalue must compile");
    let vcf = vfuncs.into_iter().next().unwrap();
    let vm = gpu::shader_module(&vcf.spirv).expect("v_samplers VkShaderModule");
    gpu::destroy_module(vm);

    // 3. Workgroup (`threadgroup`) array access chains (via constructor ref field) + user function
    //    named `quad_solid_angle` (must not be hijacked by `quad_*` SIMD/quad builtin dispatch).
    let src_wg_quad = r#"
        #include <metal_stdlib>
        using namespace metal;
        float quad_solid_angle(float3 a, float3 b, float3 c, float3 d) {
            return dot(a, b) + dot(c, d);
        }
        struct Impl {
            threadgroup float4 (&shared_sh)[64];
            uint lid;
            void run(device float4 *out) {
                float sa = quad_solid_angle(float3(1.0f), float3(2.0f), float3(3.0f), float3(4.0f));
                shared_sh[lid] = float4(sa, 1.0f, 2.0f, 3.0f);
                threadgroup_barrier(mem_flags::mem_threadgroup);
                if (lid < 32u) {
                    shared_sh[lid] = shared_sh[lid] + shared_sh[lid + 32u];
                }
                threadgroup_barrier(mem_flags::mem_threadgroup);
                if (lid == 0u) {
                    out[0] = shared_sh[0];
                }
            }
            Impl(threadgroup float4 (&s)[64]) : shared_sh(s) {}
        };
        kernel void k_workgroup_quad(device float4 *out [[buffer(0)]],
                                     uint lid [[thread_index_in_threadgroup]]) {
            threadgroup float4 tg_sh[64];
            Impl impl(tg_sh);
            impl.lid = lid;
            impl.run(out);
        }
    "#;
    let wg_funcs = msl::compile_library(src_wg_quad, &[], &abi::ConstMap::default())
        .expect("workgroup + quad_solid_angle shader must compile");
    let wg_cf = wg_funcs.into_iter().next().unwrap();
    let _wg_cp = pipeline::create_compute_pipeline(wg_cf)
        .expect("workgroup + quad_solid_angle compute pipeline must validate on Vulkan");

    // 4. Local `constexpr uint` sizing a local struct array passed to a fixed-size array parameter
    //    (matching Blender's emulated geometry shader `VertOut vert_out[input_primitive_vertex_count]`).
    let src_constexpr_arr = r#"
        #include <metal_stdlib>
        using namespace metal;
        struct VertOut {
            float4 pos;
            float4 col;
        };
        struct VsImpl {
            float4 gl_Position;
            void geometry_main(VertOut geom_in[4]) {
                gl_Position = geom_in[0].pos + geom_in[3].pos;
            }
            void main() {
                constexpr uint input_primitive_vertex_count = 4u;
                VertOut vert_out[input_primitive_vertex_count];
                vert_out[0].pos = float4(1.0f, 0.0f, 0.0f, 1.0f);
                vert_out[3].pos = float4(0.0f, 1.0f, 0.0f, 1.0f);
                geometry_main(vert_out);
            }
        };
        vertex float4 v_constexpr_arr(uint vid [[vertex_id]]) {
            VsImpl impl;
            impl.main();
            return impl.gl_Position;
        }
    "#;
    let ca_funcs = msl::compile_library(src_constexpr_arr, &[], &abi::ConstMap::default())
        .expect("local constexpr array shader must compile");
    let ca_cf = ca_funcs.into_iter().next().unwrap();
    let rdesc = pipeline::RenderPipeDesc {
        vs: ca_cf,
        fs: None,
        color_attachments: Vec::new(),
        depth_vk_format: 0,
        stencil_vk_format: 0,
        sample_count: 1,
        rasterization_enabled: false,
        alpha_to_coverage: false,
        alpha_to_one: false,
        vertex_attrs: Vec::new(),
        vertex_bindings: Vec::new(),
        label: "v_constexpr_arr".into(),
    };
    let _rp = pipeline::RenderPipeline::create(rdesc)
        .expect("local constexpr array vertex pipeline must validate on Vulkan");

    // 5. EEVEE shadow-atlas pattern: VS writes `[[viewport_array_index]]` + `[[render_target_array_index]]`
    //    (coerced to i32 with MultiViewport/ShaderViewportIndex/ShaderLayer caps), FS reads
    //    `[[viewport_array_index]]` and performs `texture2d_array::atomic_fetch_min` with no color attachments.
    let src_vp_atomic = r#"
        #include <metal_stdlib>
        using namespace metal;
        struct VOut {
            float4 pos [[position]];
            uint vp [[viewport_array_index]];
            uint layer [[render_target_array_index]];
        };
        vertex VOut v_shadow_vp(uint vid [[vertex_id]]) {
            VOut o;
            o.pos = float4(0.0f, 0.0f, 0.5f, 1.0f);
            o.vp = vid & 3u;
            o.layer = 0u;
            return o;
        }
        fragment void f_shadow_atomic(
            VOut in [[stage_in]],
            texture2d_array<uint, access::read_write> atlas [[texture(0)]])
        {
            uint2 uv = uint2(in.pos.xy);
            atlas.atomic_fetch_min(uv, in.vp, 123u);
        }
    "#;
    let vp_funcs = msl::compile_library(src_vp_atomic, &[], &abi::ConstMap::default())
        .expect("viewport_array_index + atomic_fetch_min shaders must compile");
    let vs = vp_funcs.iter().find(|f| f.name == "v_shadow_vp").unwrap().clone();
    let fs = vp_funcs.iter().find(|f| f.name == "f_shadow_atomic").unwrap().clone();
    let rdesc2 = pipeline::RenderPipeDesc {
        vs,
        fs: Some(fs),
        color_attachments: Vec::new(),
        depth_vk_format: 0,
        stencil_vk_format: 0,
        sample_count: 1,
        rasterization_enabled: true,
        alpha_to_coverage: false,
        alpha_to_one: false,
        vertex_attrs: Vec::new(),
        vertex_bindings: Vec::new(),
        label: "shadow_vp_atomic".into(),
    };
    let _rp2 = pipeline::RenderPipeline::create(rdesc2)
        .expect("viewport_array_index + shadow atomic pipeline must validate on Vulkan");

    // 6. MTLArgumentEncoder batched range setters (`setSamplerStates:withRange:`, etc.).
    let dev = obj::system_device();
    let arg_desc = rt::fresh("MTLArgumentDescriptor");
    rt::set_raw(arg_desc, "index", 0);
    rt::set_raw(arg_desc, "arrayLength", 4);
    let arr = rt::ns_array(&[arg_desc]);
    let ae = unsafe { objc::msg_send(dev, "newArgumentEncoderWithArguments:", &[arr]) };
    assert_ne!(ae, 0);
    let ab = unsafe { objc::msg_send(dev, "newBufferWithLength:options:", &[64, 0]) };
    assert_ne!(ab, 0);
    unsafe { objc::msg_send(ae, "setArgumentBuffer:offset:", &[ab, 0]) };
    let sdesc1 = rt::fresh("MTLSamplerDescriptor");
    let sdesc2 = rt::fresh("MTLSamplerDescriptor");
    rt::set_raw(sdesc2, "minFilter", 1);
    let samp1 = unsafe { objc::msg_send(dev, "newSamplerStateWithDescriptor:", &[sdesc1]) };
    let samp2 = unsafe { objc::msg_send(dev, "newSamplerStateWithDescriptor:", &[sdesc2]) };
    assert_ne!(samp1, 0);
    assert_ne!(samp2, 0);
    let samps = [samp1, samp2];
    unsafe {
        objc::msg_send(ae, "setSamplerStates:withRange:", &[samps.as_ptr() as u64, 1, 2]);
    }
    let ptr = unsafe { objc::msg_send(ab, "contents", &[]) } as *const u64;
    let slot0 = unsafe { *ptr.add(0) };
    let slot1 = unsafe { *ptr.add(1) };
    let slot2 = unsafe { *ptr.add(2) };
    assert_eq!(slot0, 0);
    assert!(slot1 != 0 && slot2 != 0 && slot1 != slot2, "expected distinct encoded sampler slots, got {slot1} and {slot2}");
    rt::release(samp1);
    rt::release(samp2);
    rt::release(ab);
    rt::release(ae);
}

/// A window drawing frame after frame reuses its memory: old frames are let go.
#[test]
fn presented_drawables_are_freed() {
    super::ensure();
    crate::frameworks::quartzcore::ensure();
    if super::vk::gpu().is_none() {
        eprintln!("no Vulkan device; skipping");
        return;
    }
    let surfaces = || std::fs::read_to_string("/proc/self/maps").unwrap().matches("memfd:iosurface").count();
    let dev = crate::frameworks::metal::obj::system_device();
    let layer = rt::fresh("CAMetalLayer");
    unsafe {
        let queue = objc::msg_send(dev, "newCommandQueue", &[]);
        objc::msg_send(layer, "setDevice:", &[dev]);
        let before = surfaces();
        for _ in 0..30 {
            let pool = objc::pool_push_token();
            let drawable = objc::msg_send(layer, "nextDrawable", &[]);
            let pass = objc::msg_send(objc::class_by_name("MTLRenderPassDescriptor"), "renderPassDescriptor", &[]);
            let color = objc::msg_send(objc::msg_send(pass, "colorAttachments", &[]), "objectAtIndexedSubscript:", &[0]);
            objc::msg_send(color, "setTexture:", &[objc::msg_send(drawable, "texture", &[])]);
            objc::msg_send(color, "setLoadAction:", &[2]);
            objc::msg_send(color, "setStoreAction:", &[1]);
            let cmd = objc::msg_send(queue, "commandBuffer", &[]);
            let enc = objc::msg_send(cmd, "renderCommandEncoderWithDescriptor:", &[pass]);
            objc::msg_send(enc, "endEncoding", &[]);
            objc::msg_send(cmd, "presentDrawable:", &[drawable]);
            objc::msg_send(cmd, "commit", &[]);
            objc::msg_send(cmd, "waitUntilCompleted", &[]);
            objc::pool_pop_token(pool);
        }
        let held = surfaces().saturating_sub(before);
        assert!(held <= 5, "{held} frames still held after 30");
    }
}

/// `MTLSharedEvent` inherits from `MTLEvent`, and both free their state the same way.
#[test]
fn a_metal_subclass_can_be_freed() {
    super::ensure();
    let e = rt::fresh("MTLSharedEvent");
    rt::put(e, 7u32);
    rt::release(e);
    assert!(rt::get::<u32>(e).is_none());
}

/// Chromium draws call video into the two planes of an NV12 surface through texture views.
/// What it draws, and what is uploaded with replaceRegion, must reach the surface.
#[test]
fn pixels_put_into_a_video_surface_reach_it() {
    super::ensure();
    if super::vk::gpu().is_none() {
        eprintln!("no Vulkan device; skipping");
        return;
    }
    let (w, h) = (64usize, 32usize);
    let surf = iokit::create_surface(w, h, 1, w, 0x34323076) as u64; // '420v'
    let dev = obj::system_device();
    let plane = |fmt: u64, w: usize, h: usize, index: u64| unsafe {
        let d = objc::msg_send(objc::class_by_name("MTLTextureDescriptor"), "texture2DDescriptorWithPixelFormat:width:height:mipmapped:", &[fmt, w as u64, h as u64, 0]);
        objc::msg_send(d, "setUsage:", &[1 | 4]);
        objc::msg_send(dev, "newTextureWithDescriptor:iosurface:plane:", &[d, surf, index])
    };
    let (luma, chroma) = (plane(10, w, h, 0), plane(30, w / 2, h / 2, 1)); // R8, RG8
    let bytes = || {
        obj::ensure_iosurface_synced(surf);
        let s = iokit::bytes_of(surf as crate::frameworks::corefoundation::cf::CFTypeRef).unwrap();
        let at = |p: usize| unsafe { *s.ptr.add(s.plane_offsets[p] + s.plane_bprs[p] * 3 + 6) };
        (at(0), at(1))
    };
    unsafe {
        let queue = objc::msg_send(dev, "newCommandQueue", &[]);
        let cmd = objc::msg_send(queue, "commandBuffer", &[]);
        for (tex, fmt, value) in [(luma, 10u64, 0.5f64), (chroma, 30, 0.25)] {
            let view = objc::msg_send(tex, "newTextureViewWithPixelFormat:", &[fmt]);
            let pass = objc::msg_send(objc::class_by_name("MTLRenderPassDescriptor"), "renderPassDescriptor", &[]);
            let color = objc::msg_send(objc::msg_send(pass, "colorAttachments", &[]), "objectAtIndexedSubscript:", &[0]);
            objc::msg_send(color, "setTexture:", &[view]);
            objc::msg_send(color, "setLoadAction:", &[2]);
            objc::msg_send(color, "setStoreAction:", &[1]);
            let set: unsafe extern "C" fn(u64, u64, abi_clear::Color) = std::mem::transmute(msg_send_ptr());
            set(color, objc::selector("setClearColor:"), abi_clear::Color([value; 4]));
            let enc = objc::msg_send(cmd, "renderCommandEncoderWithDescriptor:", &[pass]);
            objc::msg_send(enc, "endEncoding", &[]);
        }
        objc::msg_send(cmd, "commit", &[]);
        objc::msg_send(cmd, "waitUntilCompleted", &[]);
    }
    let (y, uv) = bytes();
    assert!((y as i32 - 128).abs() <= 1 && (uv as i32 - 64).abs() <= 1, "drawn: y {y}, uv {uv}");

    let white = vec![235u8; w * h];
    let all = obj::MtlRegion { origin: obj::MtlOrigin::default(), size: obj::MtlSize { w: w as u64, h: h as u64, d: 1 } };
    send_replace_region(luma, all, 0, white.as_ptr(), w as u64);
    assert_eq!(bytes(), (235, uv), "uploaded");
}

mod abi_clear {
    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct Color(pub [f64; 4]);
}

/// The structure Skia keeps its paint settings in, padded with bytes: members after the
/// padding must be read where the app wrote them.
#[test]
fn byte_padding_in_a_struct_keeps_its_size() {
    super::ensure();
    if super::vk::gpu().is_none() {
        eprintln!("no Vulkan device; skipping");
        return;
    }
    let src = r#"
#include <metal_stdlib>
using namespace metal;
struct Paint {
  float4 a; float2 b; float2 c; float d;
  array<int8_t, 12> pad;
  float4 e; float4 f; float4x4 m; float4 g; float2 h;
  array<int8_t, 8> pad_1;
};
struct Paints { array<Paint, 1> p; };
struct In { const device Paints* all; thread uint* index; };
float4 colour(In in, float4 c) {
  float4 r = ((*in.all).p[(*in.index)].m * c) + (*in.all).p[(*in.index)].g;
  float2 const range = (*in.all).p[(*in.index)].h;
  return min(max(r, float4(range.xxx, 0.0f)), float4(range.yyy, 1.0f));
}
kernel void go(const device Paints* all [[buffer(0)]], device float4* out [[buffer(1)]], uint n [[thread_position_in_grid]]) {
  thread uint index = 0u;
  In const in = In{.all=all, .index=(&index)};
  out[0] = float4((*in.all).p[index].d, (*in.all).p[index].e.x, (*in.all).p[index].f.y, (*in.all).p[index].h.y);
  out[1] = colour(in, float4(0.5f, 0.25f, 1.0f, 1.0f));
}
"#;
    let mut v = [0f32; 44]; // 0xb0 bytes
    v[8] = 3.0; // d at 0x20
    v[12] = 4.0; // e.x at 0x30
    v[17] = 5.0; // f.y at 0x44
    v[20] = 0.5; // m[0].x at 0x50: red counts half
    v[24] = 1.0; // m[1].x at 0x60: and green in full
    v[35] = 1.0; // m[3].w
    v[36] = 0.125; // g.x at 0x90
    v[41] = 1.0; // h.y at 0xa4
    let dev = obj::system_device();
    unsafe {
        let mut err = 0u64;
        let lib = objc::msg_send(dev, "newLibraryWithSource:options:error:", &[rt::nsstr(src), 0, &mut err as *mut u64 as u64]);
        assert_ne!(lib, 0, "{}", nserr_text(err));
        let func = objc::msg_send(lib, "newFunctionWithName:", &[rt::nsstr("go")]);
        let cps = objc::msg_send(dev, "newComputePipelineStateWithFunction:error:", &[func, &mut err as *mut u64 as u64]);
        assert_ne!(cps, 0, "{}", nserr_text(err));
        let input = objc::msg_send(dev, "newBufferWithBytes:length:options:", &[v.as_ptr() as u64, 176, 0]);
        let output = objc::msg_send(dev, "newBufferWithLength:options:", &[32, 0]);
        let queue = objc::msg_send(dev, "newCommandQueue", &[]);
        let cmd = objc::msg_send(queue, "commandBuffer", &[]);
        let enc = objc::msg_send(cmd, "computeCommandEncoder", &[]);
        objc::msg_send(enc, "setComputePipelineState:", &[cps]);
        objc::msg_send(enc, "setBuffer:offset:atIndex:", &[input, 0, 0]);
        objc::msg_send(enc, "setBuffer:offset:atIndex:", &[output, 0, 1]);
        let one = obj::MtlSize { w: 1, h: 1, d: 1 };
        let f: unsafe extern "C" fn(u64, u64, obj::MtlSize, obj::MtlSize) = std::mem::transmute(msg_send_ptr());
        f(enc, objc::selector("dispatchThreadgroups:threadsPerThreadgroup:"), one, one);
        objc::msg_send(enc, "endEncoding", &[]);
        objc::msg_send(cmd, "commit", &[]);
        objc::msg_send(cmd, "waitUntilCompleted", &[]);
        let out = std::slice::from_raw_parts(objc::msg_send(output, "contents", &[]) as *const f32, 8);
        assert_eq!(&out[..4], &[3.0, 4.0, 5.0, 1.0], "members");
        assert_eq!(out[4], 0.625, "matrix, offset and range: {:?}", &out[4..]);
    }
}

/// A surface another process has too: what the GPU draws must be in its memory when the work
/// is done, and what the other process writes must be what the GPU reads next. Writing to the
/// memory and moving the seed, without this process's IOSurface calls, is what another does.
#[test]
fn a_surface_shared_with_another_process_stays_in_step() {
    super::ensure();
    if super::vk::gpu().is_none() {
        eprintln!("no Vulkan device; skipping");
        return;
    }
    let (w, h) = (32usize, 32usize);
    let surf = iokit::create_surface(w, h, 1, w, 0x34323076) as u64;
    let share: extern "C" fn(u64) -> u32 = unsafe { std::mem::transmute(crate::frameworks::iokit::resolve("_IOSurfaceCreateMachPort").unwrap()) };
    share(surf);
    let dev = obj::system_device();
    let s = iokit::bytes_of(surf as crate::frameworks::corefoundation::cf::CFTypeRef).unwrap();
    unsafe {
        let d = objc::msg_send(objc::class_by_name("MTLTextureDescriptor"), "texture2DDescriptorWithPixelFormat:width:height:mipmapped:", &[10, w as u64, h as u64, 0]);
        objc::msg_send(d, "setUsage:", &[1 | 4]);
        let luma = objc::msg_send(dev, "newTextureWithDescriptor:iosurface:plane:", &[d, surf, 0]);
        let queue = objc::msg_send(dev, "newCommandQueue", &[]);
        let cmd = objc::msg_send(queue, "commandBuffer", &[]);
        let pass = objc::msg_send(objc::class_by_name("MTLRenderPassDescriptor"), "renderPassDescriptor", &[]);
        let color = objc::msg_send(objc::msg_send(pass, "colorAttachments", &[]), "objectAtIndexedSubscript:", &[0]);
        objc::msg_send(color, "setTexture:", &[luma]);
        objc::msg_send(color, "setLoadAction:", &[2]);
        objc::msg_send(color, "setStoreAction:", &[1]);
        let set: unsafe extern "C" fn(u64, u64, abi_clear::Color) = std::mem::transmute(msg_send_ptr());
        set(color, objc::selector("setClearColor:"), abi_clear::Color([0.5; 4]));
        objc::msg_send(objc::msg_send(cmd, "renderCommandEncoderWithDescriptor:", &[pass]), "endEncoding", &[]);
        objc::msg_send(cmd, "commit", &[]);
        objc::msg_send(cmd, "waitUntilCompleted", &[]);
        assert!((*s.ptr.add(5) as i32 - 128).abs() <= 1, "the other process sees {}", *s.ptr.add(5));

        std::ptr::write_bytes(s.ptr, 200, w * h);
        iokit::bump_surface_seed(surf as crate::frameworks::corefoundation::cf::CFTypeRef);
        let out = objc::msg_send(dev, "newBufferWithLength:options:", &[(w * h) as u64, 0]);
        let cmd = objc::msg_send(queue, "commandBuffer", &[]);
        let blit = objc::msg_send(cmd, "blitCommandEncoder", &[]);
        let copy: unsafe extern "C" fn(u64, u64, u64, u64, u64, obj::MtlOrigin, obj::MtlSize, u64, u64, u64, u64) = std::mem::transmute(msg_send_ptr());
        let sel = objc::selector("copyFromTexture:sourceSlice:sourceLevel:sourceOrigin:sourceSize:toBuffer:destinationOffset:destinationBytesPerRow:destinationBytesPerImage:");
        copy(blit, sel, luma, 0, 0, obj::MtlOrigin::default(), obj::MtlSize { w: w as u64, h: h as u64, d: 1 }, out, 0, w as u64, (w * h) as u64);
        objc::msg_send(blit, "endEncoding", &[]);
        objc::msg_send(cmd, "commit", &[]);
        objc::msg_send(cmd, "waitUntilCompleted", &[]);
        assert_eq!(*(objc::msg_send(out, "contents", &[]) as *const u8).add(5), 200, "the GPU reads the other process's frame");
    }
}
