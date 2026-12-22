//! MTLPixelFormat <-> VkFormat, with block sizes and aspects, and
//! MTLVertexFormat / MTLAttributeFormat -> VkFormat.
#![allow(dead_code)]

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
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
pub struct Pf {
    pub mtl: u64,
    pub vk: u32,
    /// Bytes per block (per pixel for uncompressed formats).
    pub bytes: u32,
    pub bw: u32,
    pub bh: u32,
    pub kind: Kind,
    pub comps: u32,
    /// Alpha-only format implemented through a component swizzle.
    pub alpha_only: bool,
}

impl Pf {
    pub fn compressed(&self) -> bool {
        self.bw > 1 || self.bh > 1
    }
    pub fn is_depth(&self) -> bool {
        matches!(self.kind, Kind::Depth | Kind::DepthStencil)
    }
    pub fn has_stencil(&self) -> bool {
        matches!(self.kind, Kind::Stencil | Kind::DepthStencil)
    }
    pub fn is_int(&self) -> bool {
        matches!(self.kind, Kind::Uint | Kind::Sint)
    }
    /// VkImageAspectFlags.
    pub fn aspect(&self) -> u32 {
        match self.kind {
            Kind::Depth => 2,
            Kind::Stencil => 4,
            Kind::DepthStencil => 6,
            _ => 1,
        }
    }
    /// Row of `width` texels in bytes.
    pub fn row_bytes(&self, width: u32) -> u64 {
        ((width + self.bw - 1) / self.bw) as u64 * self.bytes as u64
    }
    pub fn rows(&self, height: u32) -> u32 {
        (height + self.bh - 1) / self.bh
    }
}

const fn p(mtl: u64, vk: u32, bytes: u32, kind: Kind, comps: u32) -> Pf {
    Pf { mtl, vk, bytes, bw: 1, bh: 1, kind, comps, alpha_only: false }
}
const fn c(mtl: u64, vk: u32, bytes: u32, bw: u32, bh: u32, kind: Kind) -> Pf {
    Pf { mtl, vk, bytes, bw, bh, kind, comps: 4, alpha_only: false }
}

use Kind::*;

pub static TABLE: &[Pf] = &[
    Pf { mtl: 1, vk: 9, bytes: 1, bw: 1, bh: 1, kind: Unorm, comps: 1, alpha_only: true },
    p(10, 9, 1, Unorm, 1),
    p(11, 15, 1, Srgb, 1),
    p(12, 10, 1, Snorm, 1),
    p(13, 13, 1, Uint, 1),
    p(14, 14, 1, Sint, 1),
    p(20, 70, 2, Unorm, 1),
    p(22, 71, 2, Snorm, 1),
    p(23, 74, 2, Uint, 1),
    p(24, 75, 2, Sint, 1),
    p(25, 76, 2, Float, 1),
    p(30, 16, 2, Unorm, 2),
    p(31, 22, 2, Srgb, 2),
    p(32, 17, 2, Snorm, 2),
    p(33, 20, 2, Uint, 2),
    p(34, 21, 2, Sint, 2),
    p(40, 4, 2, Unorm, 3),
    p(41, 6, 2, Unorm, 4),
    p(42, 2, 2, Unorm, 4),
    p(43, 8, 2, Unorm, 4),
    p(53, 98, 4, Uint, 1),
    p(54, 99, 4, Sint, 1),
    p(55, 100, 4, Float, 1),
    p(60, 77, 4, Unorm, 2),
    p(62, 78, 4, Snorm, 2),
    p(63, 81, 4, Uint, 2),
    p(64, 82, 4, Sint, 2),
    p(65, 83, 4, Float, 2),
    p(70, 37, 4, Unorm, 4),
    p(71, 43, 4, Srgb, 4),
    p(72, 38, 4, Snorm, 4),
    p(73, 41, 4, Uint, 4),
    p(74, 42, 4, Sint, 4),
    p(80, 44, 4, Unorm, 4),
    p(81, 50, 4, Srgb, 4),
    p(90, 64, 4, Unorm, 4),
    p(91, 68, 4, Uint, 4),
    p(92, 122, 4, Float, 3),
    p(93, 123, 4, Float, 3),
    p(94, 58, 4, Unorm, 4),
    p(103, 101, 8, Uint, 2),
    p(104, 102, 8, Sint, 2),
    p(105, 103, 8, Float, 2),
    p(110, 91, 8, Unorm, 4),
    p(112, 92, 8, Snorm, 4),
    p(113, 95, 8, Uint, 4),
    p(114, 96, 8, Sint, 4),
    p(115, 97, 8, Float, 4),
    p(123, 107, 16, Uint, 4),
    p(124, 108, 16, Sint, 4),
    p(125, 109, 16, Float, 4),
    c(130, 133, 8, 4, 4, Unorm),
    c(131, 134, 8, 4, 4, Srgb),
    c(132, 135, 16, 4, 4, Unorm),
    c(133, 136, 16, 4, 4, Srgb),
    c(134, 137, 16, 4, 4, Unorm),
    c(135, 138, 16, 4, 4, Srgb),
    c(140, 139, 8, 4, 4, Unorm),
    c(141, 140, 8, 4, 4, Snorm),
    c(142, 141, 16, 4, 4, Unorm),
    c(143, 142, 16, 4, 4, Snorm),
    c(150, 144, 16, 4, 4, Float),
    c(151, 143, 16, 4, 4, Float),
    c(152, 145, 16, 4, 4, Unorm),
    c(153, 146, 16, 4, 4, Srgb),
    c(170, 153, 8, 4, 4, Unorm),
    c(172, 154, 8, 4, 4, Snorm),
    c(174, 155, 16, 4, 4, Unorm),
    c(176, 156, 16, 4, 4, Snorm),
    c(178, 151, 16, 4, 4, Unorm),
    c(179, 152, 16, 4, 4, Srgb),
    c(180, 147, 8, 4, 4, Unorm),
    c(181, 148, 8, 4, 4, Srgb),
    c(182, 149, 8, 4, 4, Unorm),
    c(183, 150, 8, 4, 4, Srgb),
    c(186, 158, 16, 4, 4, Srgb),
    c(187, 160, 16, 5, 4, Srgb),
    c(188, 162, 16, 5, 5, Srgb),
    c(189, 164, 16, 6, 5, Srgb),
    c(190, 166, 16, 6, 6, Srgb),
    c(192, 168, 16, 8, 5, Srgb),
    c(193, 170, 16, 8, 6, Srgb),
    c(194, 172, 16, 8, 8, Srgb),
    c(195, 174, 16, 10, 5, Srgb),
    c(196, 176, 16, 10, 6, Srgb),
    c(197, 178, 16, 10, 8, Srgb),
    c(198, 180, 16, 10, 10, Srgb),
    c(199, 182, 16, 12, 10, Srgb),
    c(200, 184, 16, 12, 12, Srgb),
    c(204, 157, 16, 4, 4, Unorm),
    c(205, 159, 16, 5, 4, Unorm),
    c(206, 161, 16, 5, 5, Unorm),
    c(207, 163, 16, 6, 5, Unorm),
    c(208, 165, 16, 6, 6, Unorm),
    c(210, 167, 16, 8, 5, Unorm),
    c(211, 169, 16, 8, 6, Unorm),
    c(212, 171, 16, 8, 8, Unorm),
    c(213, 173, 16, 10, 5, Unorm),
    c(214, 175, 16, 10, 6, Unorm),
    c(215, 177, 16, 10, 8, Unorm),
    c(216, 179, 16, 10, 10, Unorm),
    c(217, 181, 16, 12, 10, Unorm),
    c(218, 183, 16, 12, 12, Unorm),
    Pf { mtl: 240, vk: 1000156000, bytes: 4, bw: 2, bh: 1, kind: Unorm, comps: 3, alpha_only: false },
    Pf { mtl: 241, vk: 1000156001, bytes: 4, bw: 2, bh: 1, kind: Unorm, comps: 3, alpha_only: false },
    p(250, 124, 2, Depth, 1),
    p(252, 126, 4, Depth, 1),
    p(253, 127, 1, Stencil, 1),
    p(255, 129, 4, DepthStencil, 2),
    p(260, 130, 8, DepthStencil, 2),
    p(261, 130, 8, Stencil, 1),
    p(262, 129, 4, Stencil, 1),
];

pub fn by_mtl(f: u64) -> Option<&'static Pf> {
    TABLE.iter().find(|e| e.mtl == f)
}

pub fn by_vk(f: u32) -> Option<&'static Pf> {
    TABLE.iter().find(|e| e.vk == f && !e.alpha_only && !matches!(e.mtl, 261 | 262))
}

/// Format used for views of a depth/stencil texture's stencil plane.
pub fn is_stencil_view(f: u64) -> bool {
    matches!(f, 253 | 261 | 262)
}

/// MTLVertexFormat -> (VkFormat, bytes). MTLAttributeFormat shares the numbering.
pub fn vertex_format(f: u64) -> Option<(u32, u32)> {
    Some(match f {
        1 => (20, 2),   // uchar2
        2 => (27, 3),   // uchar3
        3 => (41, 4),   // uchar4
        4 => (21, 2),   // char2
        5 => (28, 3),
        6 => (42, 4),   // char4
        7 => (16, 2),   // uchar2normalized
        8 => (23, 3),
        9 => (37, 4),   // uchar4normalized
        10 => (17, 2),  // char2normalized
        11 => (24, 3),
        12 => (38, 4),  // char4normalized
        13 => (81, 4),  // ushort2
        14 => (88, 6),  // ushort3
        15 => (95, 8),  // ushort4
        16 => (82, 4),  // short2
        17 => (89, 6),  // short3
        18 => (96, 8),  // short4
        19 => (77, 4),  // ushort2normalized
        20 => (84, 6),  // ushort3normalized
        21 => (91, 8),  // ushort4normalized
        22 => (78, 4),  // short2normalized
        23 => (85, 6),  // short3normalized
        24 => (92, 8),  // short4normalized
        25 => (83, 4),  // half2
        26 => (90, 6),  // half3
        27 => (97, 8),  // half4
        28 => (100, 4), // float
        29 => (103, 8), // float2
        30 => (106, 12), // float3
        31 => (109, 16), // float4
        32 => (99, 4),  // int
        33 => (102, 8), // int2
        34 => (105, 12), // int3
        35 => (108, 16), // int4
        36 => (98, 4),  // uint
        37 => (101, 8), // uint2
        38 => (104, 12), // uint3
        39 => (107, 16), // uint4
        40 => (65, 4),  // int1010102normalized
        41 => (64, 4),  // uint1010102normalized
        42 => (44, 4),  // uchar4normalized_bgra
        45 => (13, 1),  // uchar
        46 => (14, 1),  // char
        47 => (9, 1),   // ucharnormalized
        48 => (10, 1),  // charnormalized
        49 => (74, 2),  // ushort
        50 => (75, 2),  // short
        51 => (70, 2),  // ushortnormalized
        52 => (71, 2),  // shortnormalized
        53 => (76, 2),  // half
        54 => (122, 4), // floatRG11B10
        55 => (123, 4), // floatRGB9E5
        _ => return None,
    })
}

