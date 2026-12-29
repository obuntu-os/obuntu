#include <metal_stdlib>
using namespace metal;

struct FrameUniforms {
    float phase;
    float aspect;
    float pad0;
    float pad1;
};

struct VertexOut {
    float4 position [[position]];
    float4 color;
    float2 uv;
};

vertex VertexOut vs_main(uint vid [[vertex_id]],
                         constant FrameUniforms &u [[buffer(0)]]) {
    // 18 vertices = 6 radial prism triangles around the center + background quad (6 verts) = 24 verts
    VertexOut out;
    if (vid < 6) {
        constant float2 quad[6] = {
            float2(-1.0, -1.0), float2( 1.0, -1.0), float2( 1.0,  1.0),
            float2(-1.0, -1.0), float2( 1.0,  1.0), float2(-1.0,  1.0)
        };
        float2 p = quad[vid];
        out.position = float4(p, 0.0, 1.0);
        out.uv = p * 0.5 + 0.5;
        out.color = float4(0.06 + 0.14 * out.uv.x, 0.08 + 0.18 * out.uv.y, 0.22 + 0.20 * out.uv.y, 1.0);
        return out;
    }

    uint idx = vid - 6;
    uint tri = idx / 3;
    uint corner = idx % 3;
    float step = 6.2831853 / 6.0;
    float a0 = u.phase + float(tri) * step;
    float a1 = a0 + step * 0.86;
    float r = 0.72;

    float2 pos = float2(0.0, 0.0);
    float4 col = float4(1.0, 0.96, 0.88, 1.0);
    if (corner == 1) {
        pos = float2(cos(a0) * r / u.aspect, sin(a0) * r);
        col = float4(0.15 + 0.80 * (0.5 + 0.5 * sin(a0)),
                     0.35 + 0.60 * (0.5 + 0.5 * cos(a0 + 2.0)),
                     0.92,
                     1.0);
    } else if (corner == 2) {
        pos = float2(cos(a1) * r / u.aspect, sin(a1) * r);
        col = float4(0.95,
                     0.32 + 0.60 * (0.5 + 0.5 * sin(a1 + 1.0)),
                     0.28 + 0.65 * (0.5 + 0.5 * cos(a1)),
                     1.0);
    }

    out.position = float4(pos, 0.0, 1.0);
    out.uv = pos * 0.5 + 0.5;
    out.color = col;
    return out;
}

fragment float4 fs_main(VertexOut in [[stage_in]]) {
    return in.color;
}
