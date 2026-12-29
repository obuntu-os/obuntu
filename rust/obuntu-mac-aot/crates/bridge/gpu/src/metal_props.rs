//! Metal descriptor properties beyond the ones the renderer consumes directly: stencil
//! descriptors, attachment slice/level/plane selection, and pipeline topology flags.
//! Values are stored with Metal's defaults so descriptors round-trip through apps; the
//! Vulkan translation does not consume slice/plane selection yet.

use obuntu_abi_foundation::props::{property, Kind};
use obuntu_abi_objc::runtime::{objc_getClass, ObjcClass};

fn class(name: &str) -> *mut ObjcClass {
    let c = std::ffi::CString::new(name).unwrap();
    objc_getClass(c.as_ptr()) as *mut ObjcClass
}

/// `MTLCompareFunctionAlways`.
const COMPARE_ALWAYS: u64 = 7;

pub fn register() {
    let stencil = class("MTLStencilDescriptor");
    if !stencil.is_null() {
        property(stencil, "stencilCompareFunction", Kind::Int, None, COMPARE_ALWAYS);
        property(stencil, "stencilFailureOperation", Kind::Int, None, 0);
        property(stencil, "depthFailureOperation", Kind::Int, None, 0);
        property(stencil, "depthStencilPassOperation", Kind::Int, None, 0);
        property(stencil, "readMask", Kind::Int, None, 0xFFFF_FFFF);
        property(stencil, "writeMask", Kind::Int, None, 0xFFFF_FFFF);
    }
    for name in [
        "MTLRenderPassColorAttachmentDescriptor",
        "MTLRenderPassDepthAttachmentDescriptor",
        "MTLRenderPassStencilAttachmentDescriptor",
    ] {
        let c = class(name);
        if c.is_null() {
            continue;
        }
        for key in ["depthPlane", "resolveLevel", "resolveSlice", "resolveDepthPlane", "storeActionOptions"] {
            property(c, key, Kind::Int, None, 0);
        }
    }
    let stencil_att = class("MTLRenderPassStencilAttachmentDescriptor");
    if !stencil_att.is_null() {
        property(stencil_att, "level", Kind::Int, None, 0);
        property(stencil_att, "slice", Kind::Int, None, 0);
        property(stencil_att, "stencilResolveFilter", Kind::Int, None, 0);
    }
    // A hint to compile on more threads; compilation here is already synchronous.
    let dev = class("ObuntuMTLDevice");
    if !dev.is_null() {
        property(dev, "shouldMaximizeConcurrentCompilation", Kind::Int, None, 0);
    }
    let rpd = class("MTLRenderPipelineDescriptor");
    if !rpd.is_null() {
        property(rpd, "inputPrimitiveTopology", Kind::Int, None, 0);
        property(rpd, "maxVertexAmplificationCount", Kind::Int, None, 1);
        property(rpd, "supportIndirectCommandBuffers", Kind::Int, None, 0);
    }
}
