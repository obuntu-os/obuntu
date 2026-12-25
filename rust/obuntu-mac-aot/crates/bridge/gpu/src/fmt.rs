//! Metal pixel/vertex format and state enum conversions to Vulkan 1.3 equivalents.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelKind {
    Float,
    Unorm,
    Snorm,
    Uint,
    Sint,
    Srgb,
    Depth,
    Stencil,
    DepthStencil,
}

#[derive(Clone, Copy, Debug)]
pub struct PixelFormatInfo {
    pub mtl: u32,
    pub vk: u32,
    pub bytes_per_pixel: u32,
    pub kind: PixelKind,
    pub is_bgra: bool,
}

impl PixelFormatInfo {
    pub fn is_depth(&self) -> bool {
        matches!(self.kind, PixelKind::Depth | PixelKind::DepthStencil)
    }

    pub fn has_stencil(&self) -> bool {
        matches!(self.kind, PixelKind::Stencil | PixelKind::DepthStencil)
    }

    /// `VkImageAspectFlags`: 1=COLOR, 2=DEPTH, 4=STENCIL, 6=DEPTH|STENCIL.
    pub fn aspect(&self) -> u32 {
        match self.kind {
            PixelKind::Depth => 2,
            PixelKind::Stencil => 4,
            PixelKind::DepthStencil => 6,
            _ => 1,
        }
    }
}

pub fn pixel_format_info(mtl: u32) -> PixelFormatInfo {
    use PixelKind::*;
    match mtl {
        // 8-bit single channel
        1 | 10 => PixelFormatInfo { mtl, vk: 9, bytes_per_pixel: 1, kind: Unorm, is_bgra: false },   // A8Unorm / R8Unorm
        11 => PixelFormatInfo { mtl, vk: 15, bytes_per_pixel: 1, kind: Srgb, is_bgra: false },      // R8Unorm_sRGB
        12 => PixelFormatInfo { mtl, vk: 10, bytes_per_pixel: 1, kind: Snorm, is_bgra: false },     // R8Snorm
        13 => PixelFormatInfo { mtl, vk: 13, bytes_per_pixel: 1, kind: Uint, is_bgra: false },      // R8Uint
        14 => PixelFormatInfo { mtl, vk: 14, bytes_per_pixel: 1, kind: Sint, is_bgra: false },      // R8Sint
        // 16-bit single / dual channel
        20 => PixelFormatInfo { mtl, vk: 70, bytes_per_pixel: 2, kind: Unorm, is_bgra: false },     // R16Unorm
        22 => PixelFormatInfo { mtl, vk: 71, bytes_per_pixel: 2, kind: Snorm, is_bgra: false },     // R16Snorm
        23 => PixelFormatInfo { mtl, vk: 74, bytes_per_pixel: 2, kind: Uint, is_bgra: false },      // R16Uint
        24 => PixelFormatInfo { mtl, vk: 75, bytes_per_pixel: 2, kind: Sint, is_bgra: false },      // R16Sint
        25 => PixelFormatInfo { mtl, vk: 76, bytes_per_pixel: 2, kind: Float, is_bgra: false },     // R16Float
        30 => PixelFormatInfo { mtl, vk: 16, bytes_per_pixel: 2, kind: Unorm, is_bgra: false },     // RG8Unorm
        31 => PixelFormatInfo { mtl, vk: 22, bytes_per_pixel: 2, kind: Srgb, is_bgra: false },      // RG8Unorm_sRGB
        32 => PixelFormatInfo { mtl, vk: 17, bytes_per_pixel: 2, kind: Snorm, is_bgra: false },     // RG8Snorm
        33 => PixelFormatInfo { mtl, vk: 20, bytes_per_pixel: 2, kind: Uint, is_bgra: false },      // RG8Uint
        34 => PixelFormatInfo { mtl, vk: 21, bytes_per_pixel: 2, kind: Sint, is_bgra: false },      // RG8Sint
        // 32-bit
        53 => PixelFormatInfo { mtl, vk: 98, bytes_per_pixel: 4, kind: Uint, is_bgra: false },      // R32Uint
        54 => PixelFormatInfo { mtl, vk: 99, bytes_per_pixel: 4, kind: Sint, is_bgra: false },      // R32Sint
        55 => PixelFormatInfo { mtl, vk: 100, bytes_per_pixel: 4, kind: Float, is_bgra: false },    // R32Float
        60 => PixelFormatInfo { mtl, vk: 77, bytes_per_pixel: 4, kind: Unorm, is_bgra: false },     // RG16Unorm
        62 => PixelFormatInfo { mtl, vk: 78, bytes_per_pixel: 4, kind: Snorm, is_bgra: false },     // RG16Snorm
        63 => PixelFormatInfo { mtl, vk: 81, bytes_per_pixel: 4, kind: Uint, is_bgra: false },      // RG16Uint
        64 => PixelFormatInfo { mtl, vk: 82, bytes_per_pixel: 4, kind: Sint, is_bgra: false },      // RG16Sint
        65 => PixelFormatInfo { mtl, vk: 83, bytes_per_pixel: 4, kind: Float, is_bgra: false },     // RG16Float
        70 => PixelFormatInfo { mtl, vk: 37, bytes_per_pixel: 4, kind: Unorm, is_bgra: false },     // RGBA8Unorm
        71 => PixelFormatInfo { mtl, vk: 43, bytes_per_pixel: 4, kind: Srgb, is_bgra: false },      // RGBA8Unorm_sRGB
        72 => PixelFormatInfo { mtl, vk: 38, bytes_per_pixel: 4, kind: Snorm, is_bgra: false },     // RGBA8Snorm
        73 => PixelFormatInfo { mtl, vk: 41, bytes_per_pixel: 4, kind: Uint, is_bgra: false },      // RGBA8Uint
        74 => PixelFormatInfo { mtl, vk: 42, bytes_per_pixel: 4, kind: Sint, is_bgra: false },      // RGBA8Sint
        80 => PixelFormatInfo { mtl, vk: 44, bytes_per_pixel: 4, kind: Unorm, is_bgra: true },      // BGRA8Unorm
        81 => PixelFormatInfo { mtl, vk: 50, bytes_per_pixel: 4, kind: Srgb, is_bgra: true },       // BGRA8Unorm_sRGB
        90 => PixelFormatInfo { mtl, vk: 64, bytes_per_pixel: 4, kind: Unorm, is_bgra: false },     // RGB10A2Unorm
        91 => PixelFormatInfo { mtl, vk: 68, bytes_per_pixel: 4, kind: Uint, is_bgra: false },      // RGB10A2Uint
        92 => PixelFormatInfo { mtl, vk: 122, bytes_per_pixel: 4, kind: Float, is_bgra: false },    // RG11B10Float
        94 => PixelFormatInfo { mtl, vk: 58, bytes_per_pixel: 4, kind: Unorm, is_bgra: true },      // BGR10A2Unorm
        // 64-bit
        103 => PixelFormatInfo { mtl, vk: 101, bytes_per_pixel: 8, kind: Uint, is_bgra: false },    // RG32Uint
        104 => PixelFormatInfo { mtl, vk: 102, bytes_per_pixel: 8, kind: Sint, is_bgra: false },    // RG32Sint
        105 => PixelFormatInfo { mtl, vk: 103, bytes_per_pixel: 8, kind: Float, is_bgra: false },   // RG32Float
        110 => PixelFormatInfo { mtl, vk: 91, bytes_per_pixel: 8, kind: Unorm, is_bgra: false },    // RGBA16Unorm
        112 => PixelFormatInfo { mtl, vk: 92, bytes_per_pixel: 8, kind: Snorm, is_bgra: false },    // RGBA16Snorm
        113 => PixelFormatInfo { mtl, vk: 95, bytes_per_pixel: 8, kind: Uint, is_bgra: false },     // RGBA16Uint
        114 => PixelFormatInfo { mtl, vk: 96, bytes_per_pixel: 8, kind: Sint, is_bgra: false },     // RGBA16Sint
        115 => PixelFormatInfo { mtl, vk: 97, bytes_per_pixel: 8, kind: Float, is_bgra: false },    // RGBA16Float
        // 128-bit
        123 => PixelFormatInfo { mtl, vk: 107, bytes_per_pixel: 16, kind: Uint, is_bgra: false },   // RGBA32Uint
        124 => PixelFormatInfo { mtl, vk: 108, bytes_per_pixel: 16, kind: Sint, is_bgra: false },   // RGBA32Sint
        125 => PixelFormatInfo { mtl, vk: 109, bytes_per_pixel: 16, kind: Float, is_bgra: false },  // RGBA32Float
        // Depth / Stencil
        250 => PixelFormatInfo { mtl, vk: 124, bytes_per_pixel: 2, kind: Depth, is_bgra: false },   // Depth16Unorm
        252 => PixelFormatInfo { mtl, vk: 126, bytes_per_pixel: 4, kind: Depth, is_bgra: false },   // Depth32Float
        253 => PixelFormatInfo { mtl, vk: 127, bytes_per_pixel: 1, kind: Stencil, is_bgra: false }, // Stencil8
        255 => PixelFormatInfo { mtl, vk: 129, bytes_per_pixel: 4, kind: DepthStencil, is_bgra: false }, // Depth24Unorm_Stencil8
        260 => PixelFormatInfo { mtl, vk: 130, bytes_per_pixel: 8, kind: DepthStencil, is_bgra: false }, // Depth32Float_Stencil8
        _ => PixelFormatInfo { mtl: 70, vk: 37, bytes_per_pixel: 4, kind: Unorm, is_bgra: false },  // Default RGBA8Unorm
    }
}

/// Convert `MTLVertexFormat` to `(VkFormat, size_in_bytes)`.
pub fn vertex_format(f: u32) -> Option<(u32, u32)> {
    Some(match f {
        1 => (20, 2),    // uchar2
        2 => (27, 3),    // uchar3
        3 => (41, 4),    // uchar4
        4 => (21, 2),    // char2
        5 => (28, 3),    // char3
        6 => (42, 4),    // char4
        7 => (16, 2),    // uchar2normalized
        8 => (23, 3),    // uchar3normalized
        9 => (37, 4),    // uchar4normalized
        10 => (17, 2),   // char2normalized
        11 => (24, 3),   // char3normalized
        12 => (38, 4),   // char4normalized
        13 => (81, 4),   // ushort2
        14 => (88, 6),   // ushort3
        15 => (95, 8),   // ushort4
        16 => (82, 4),   // short2
        17 => (89, 6),   // short3
        18 => (96, 8),   // short4
        19 => (77, 4),   // ushort2normalized
        20 => (84, 6),   // ushort3normalized
        21 => (91, 8),   // ushort4normalized
        22 => (78, 4),   // short2normalized
        23 => (85, 6),   // short3normalized
        24 => (92, 8),   // short4normalized
        25 => (83, 4),   // half2
        26 => (90, 6),   // half3
        27 => (97, 8),   // half4
        28 => (100, 4),  // float
        29 => (103, 8),  // float2
        30 => (106, 12), // float3
        31 => (109, 16), // float4
        32 => (99, 4),   // int
        33 => (102, 8),  // int2
        34 => (105, 12), // int3
        35 => (108, 16), // int4
        36 => (98, 4),   // uint
        37 => (101, 8),  // uint2
        38 => (104, 12), // uint3
        39 => (107, 16), // uint4
        40 => (65, 4),   // int1010102normalized
        41 => (64, 4),   // uint1010102normalized
        42 => (44, 4),   // uchar4normalized_bgra
        45 => (13, 1),   // uchar
        46 => (14, 1),   // char
        47 => (9, 1),    // ucharnormalized
        48 => (10, 1),   // charnormalized
        49 => (74, 2),   // ushort
        50 => (75, 2),   // short
        51 => (70, 2),   // ushortnormalized
        52 => (71, 2),   // shortnormalized
        53 => (76, 2),   // half
        _ => return None,
    })
}

pub fn mtl_blend_factor(f: u32) -> u32 {
    match f {
        0 => 0,   // Zero
        1 => 1,   // One
        2 => 2,   // SourceColor
        3 => 3,   // OneMinusSourceColor
        4 => 6,   // SourceAlpha
        5 => 7,   // OneMinusSourceAlpha
        6 => 4,   // DestinationColor
        7 => 5,   // OneMinusDestinationColor
        8 => 8,   // DestinationAlpha
        9 => 9,   // OneMinusDestinationAlpha
        10 => 14, // SourceAlphaSaturated
        11 => 10, // BlendColor
        12 => 11, // OneMinusBlendColor
        13 => 12, // BlendAlpha
        14 => 13, // OneMinusBlendAlpha
        _ => 1,
    }
}

pub fn mtl_blend_op(o: u32) -> u32 {
    match o {
        0 => 0, // Add
        1 => 1, // Subtract
        2 => 2, // ReverseSubtract
        3 => 3, // Min
        4 => 4, // Max
        _ => 0,
    }
}

pub fn mtl_write_mask(m: u32) -> u32 {
    // Metal: Alpha=1, Blue=2, Green=4, Red=8, All=15 -> Vulkan: R=1, G=2, B=4, A=8
    let mut out = 0u32;
    if m & 8 != 0 { out |= 1; }
    if m & 4 != 0 { out |= 2; }
    if m & 2 != 0 { out |= 4; }
    if m & 1 != 0 { out |= 8; }
    out
}

pub fn mtl_compare_func(f: u32) -> u32 {
    match f {
        0..=7 => f,
        _ => 7, // Always
    }
}

pub fn mtl_stencil_op(o: u32) -> u32 {
    if o <= 7 { o } else { 0 }
}

pub fn mtl_primitive_type(p: u32) -> u32 {
    match p {
        0 => 0, // Point -> VK_PRIMITIVE_TOPOLOGY_POINT_LIST
        1 => 1, // Line -> LINE_LIST
        2 => 2, // LineStrip -> LINE_STRIP
        3 => 3, // Triangle -> TRIANGLE_LIST
        4 => 4, // TriangleStrip -> TRIANGLE_STRIP
        _ => 3,
    }
}

pub fn mtl_cull_mode(c: u32) -> u32 {
    match c {
        0 => 0, // None
        1 => 1, // Front
        2 => 2, // Back
        _ => 0,
    }
}

pub fn mtl_winding(w: u32) -> u32 {
    // Metal: 0=Clockwise, 1=CounterClockwise -> Vulkan: 0=CCW, 1=CW
    if w == 0 { 1 } else { 0 }
}

pub fn mtl_sampler_address_mode(m: u32) -> u32 {
    match m {
        0 => 2, // ClampToEdge -> VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE
        1 => 4, // MirrorClampToEdge
        2 => 0, // Repeat -> REPEAT
        3 => 1, // MirrorRepeat -> MIRRORED_REPEAT
        4 | 5 => 3, // ClampToZero / ClampToBorderColor -> CLAMP_TO_BORDER
        _ => 2,
    }
}

pub fn mtl_sampler_filter(f: u32) -> u32 {
    if f == 1 { 1 } else { 0 } // Linear=1, Nearest=0
}

/// Whether a Vulkan format has depth and stencil parts.
pub struct PixelAspects {
    pub depth: bool,
    pub stencil: bool,
}

impl PixelAspects {
    /// `VK_FORMAT_D16_UNORM` (124) to `VK_FORMAT_D32_SFLOAT_S8_UINT` (130).
    pub fn of_vk(format: u32) -> PixelAspects {
        PixelAspects { depth: matches!(format, 124..=126 | 128..=130), stencil: matches!(format, 127..=130) }
    }
}
