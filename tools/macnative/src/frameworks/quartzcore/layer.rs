//! CALayer and the layer subclasses QuartzCore clients actually message.

#![allow(non_snake_case, dead_code)]

use std::collections::HashMap;
use super::anim::{self, actions_disabled, note_anim};
use crate::frameworks::coregraphics::cg::color::rgba_of;
use crate::frameworks::coregraphics::cg::geom::{CGPoint, CGRect, CGSize};
use crate::frameworks::coregraphics::cg::image;
use crate::frameworks::objc;
use std::sync::Mutex;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CATransform3D {
    pub m11: f64, pub m12: f64, pub m13: f64, pub m14: f64,
    pub m21: f64, pub m22: f64, pub m23: f64, pub m24: f64,
    pub m31: f64, pub m32: f64, pub m33: f64, pub m34: f64,
    pub m41: f64, pub m42: f64, pub m43: f64, pub m44: f64,
}

impl CATransform3D {
    pub fn identity() -> Self {
        Self {
            m11: 1.0, m12: 0.0, m13: 0.0, m14: 0.0,
            m21: 0.0, m22: 1.0, m23: 0.0, m24: 0.0,
            m31: 0.0, m32: 0.0, m33: 1.0, m34: 0.0,
            m41: 0.0, m42: 0.0, m43: 0.0, m44: 1.0,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Layer, Shape, Gradient, Text, Metal, Host, Transform, OpenGL,
}

#[derive(Clone)]
pub struct Anim {
    pub key: String,
    pub from: f64,
    pub to: f64,
    pub begin: f64,
    pub duration: f64,
    pub spring: bool,
    pub mass: f64,
    pub stiffness: f64,
    pub damping: f64,
}

#[derive(Clone)]
pub struct Layer {
    pub kind: Kind,
    pub bounds: CGRect,
    pub position: CGPoint,
    pub anchor: CGPoint,
    pub opacity: f64,
    pub z: f64,
    pub hidden: bool,
    pub masks: bool,
    pub corner: f64,
    pub border_w: f64,
    pub border: [f64; 4],
    pub bg: [f64; 4],
    pub contents: u64,
    pub scale: f64,
    pub transform: CATransform3D,
    pub parent: u64,
    pub kids: Vec<u64>,
    pub name: String,
    pub gravity: String,
    pub fill: [f64; 4],
    pub stroke: [f64; 4],
    pub line_w: f64,
    pub colors: Vec<[f64; 4]>,
    pub locations: Vec<f64>,
    pub mask: u64,
    pub text: String,
    pub font_size: f64,
    pub fg: [f64; 4],
    pub device: u64,
    pub pixelformat: u64,
    pub drawable_w: f64,
    pub drawable_h: f64,
    pub drawable: u64,
    pub drawable_gen: u64,
    pub anims: Vec<Anim>,
    pub geometry_flipped: bool,
    pub opaque: bool,
    pub autoresizing_mask: u32,
    pub actions: u64,
    pub delegate: u64,
    pub context_id: u32,
    pub preserves_flip: bool,
    pub sublayer_transform: CATransform3D,
    pub contents_rect: CGRect,
    pub masked_corners: u64,
    pub draws_async: bool,
    pub needs_display_on_bounds: bool,
}

impl Layer {
    fn new(kind: Kind) -> Self {
        Self {
            kind,
            bounds: CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 0.0, height: 0.0 } },
            position: CGPoint { x: 0.0, y: 0.0 },
            anchor: CGPoint { x: 0.5, y: 0.5 },
            opacity: 1.0,
            z: 0.0,
            hidden: false,
            masks: false,
            corner: 0.0,
            border_w: 0.0,
            border: [0.0, 0.0, 0.0, 1.0],
            bg: [0.0, 0.0, 0.0, 0.0],
            contents: 0,
            scale: 1.0,
            transform: CATransform3D::identity(),
            parent: 0,
            kids: Vec::new(),
            name: String::new(),
            gravity: "resize".into(),
            fill: [0.0, 0.0, 0.0, 0.0],
            stroke: [0.0, 0.0, 0.0, 1.0],
            line_w: 1.0,
            colors: Vec::new(),
            locations: Vec::new(),
            mask: 0,
            text: String::new(),
            font_size: 12.0,
            fg: [0.0, 0.0, 0.0, 1.0],
            device: 0,
            pixelformat: 80,
            drawable_w: 0.0,
            drawable_h: 0.0,
            drawable: 0,
            drawable_gen: 0,
            anims: Vec::new(),
            geometry_flipped: false,
            opaque: false,
            autoresizing_mask: 0,
            actions: 0,
            delegate: 0,
            context_id: 0,
            preserves_flip: false,
            sublayer_transform: CATransform3D::identity(),
            contents_rect: CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 1.0, height: 1.0 } },
            masked_corners: 0xf,
            draws_async: false,
            needs_display_on_bounds: false,
        }
    }
    pub fn frame(&self) -> CGRect {
        CGRect {
            origin: CGPoint {
                x: self.position.x - self.anchor.x * self.bounds.size.width,
                y: self.position.y - self.anchor.y * self.bounds.size.height,
            },
            size: self.bounds.size,
        }
    }
}

/// State of every living layer. `layer_dealloc` takes it out: a new layer often gets the
/// address of one that has gone, and must not start with its state.
static LAYERS: std::sync::LazyLock<Mutex<HashMap<u64, Layer>>> = std::sync::LazyLock::new(Default::default);

fn guard() -> std::sync::MutexGuard<'static, HashMap<u64, Layer>> {
    LAYERS.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn ids() -> Vec<u64> {
    guard().keys().copied().collect()
}

pub fn get(id: u64) -> Option<Layer> {
    guard().get(&id).cloned()
}

pub fn with_mut<R>(id: u64, f: impl FnOnce(&mut Layer) -> R) -> Option<R> {
    guard().get_mut(&id).map(f)
}

fn add(c: u64, name: &str, imp: *const (), types: &str, meta: bool) {
    objc::add_method(c, name, imp as u64, types, meta);
}

pub fn register() {
    let c = objc::define_class("CALayer", 0, 0);
    add(c, "layer", class_new as *const (), "@@:", true);
    add(c, "init", layer_init as *const (), "@@:", false);
    add(c, "dealloc", layer_dealloc as *const (), "v@:", false);
    add(c, "setFrame:", set_frame as *const (), "v@:{CGRect=dddd}", false);
    add(c, "frame", get_frame as *const (), "{CGRect=dddd}@:", false);
    add(c, "setBounds:", set_bounds as *const (), "v@:{CGRect=dddd}", false);
    add(c, "bounds", get_bounds as *const (), "{CGRect=dddd}@:", false);
    add(c, "setPosition:", set_pos as *const (), "v@:{CGPoint=dd}", false);
    add(c, "position", get_pos as *const (), "{CGPoint=dd}@:", false);
    add(c, "setAnchorPoint:", set_anchor as *const (), "v@:{CGPoint=dd}", false);
    add(c, "anchorPoint", get_anchor as *const (), "{CGPoint=dd}@:", false);
    add(c, "setTransform:", set_xform as *const (), "v@:{CATransform3D=dddddddddddddddd}", false);
    add(c, "transform", get_xform as *const (), "{CATransform3D=dddddddddddddddd}@:", false);
    add(c, "setOpacity:", set_opacity as *const (), "v@:f", false);
    add(c, "opacity", get_opacity as *const (), "f@:", false);
    add(c, "setZPosition:", set_z as *const (), "v@:d", false);
    add(c, "zPosition", get_z as *const (), "d@:", false);
    add(c, "setHidden:", set_hidden as *const (), "v@:c", false);
    add(c, "isHidden", get_hidden as *const (), "c@:", false);
    add(c, "hidden", get_hidden as *const (), "c@:", false);
    add(c, "setMasksToBounds:", set_masks as *const (), "v@:c", false);
    add(c, "masksToBounds", get_masks as *const (), "c@:", false);
    add(c, "setCornerRadius:", set_corner as *const (), "v@:d", false);
    add(c, "cornerRadius", get_corner as *const (), "d@:", false);
    add(c, "setBorderWidth:", set_bw as *const (), "v@:d", false);
    add(c, "borderWidth", get_bw as *const (), "d@:", false);
    add(c, "setBorderColor:", set_bcolor as *const (), "v@:@", false);
    add(c, "setBackgroundColor:", set_bg as *const (), "v@:@", false);
    add(c, "backgroundColor", get_bg as *const (), "@@:", false);
    add(c, "setContents:", set_contents as *const (), "v@:@", false);
    add(c, "contents", get_contents as *const (), "@@:", false);
    add(c, "setContentsScale:", set_scale as *const (), "v@:d", false);
    add(c, "contentsScale", get_scale as *const (), "d@:", false);
    add(c, "setContentsGravity:", set_grav as *const (), "v@:@", false);
    add(c, "contentsGravity", get_grav as *const (), "@@:", false);
    add(c, "addSublayer:", add_sub as *const (), "v@:@", false);
    add(c, "insertSublayer:atIndex:", insert_sub as *const (), "v@:@Q", false);
    add(c, "setSublayers:", set_subs as *const (), "v@:@", false);
    add(c, "sublayers", get_subs as *const (), "@@:", false);
    add(c, "superlayer", get_super as *const (), "@@:", false);
    add(c, "removeFromSuperlayer", remove_super as *const (), "v@:", false);
    add(c, "setName:", set_name as *const (), "v@:@", false);
    add(c, "name", get_name as *const (), "@@:", false);
    add(c, "setGeometryFlipped:", set_geom_flipped as *const (), "v@:B", false);
    add(c, "isGeometryFlipped", get_geom_flipped as *const (), "B@:", false);
    add(c, "geometryFlipped", get_geom_flipped as *const (), "B@:", false);
    add(c, "contentsAreFlipped", get_geom_flipped as *const (), "B@:", false);
    add(c, "setOpaque:", set_opaque as *const (), "v@:B", false);
    add(c, "isOpaque", get_opaque as *const (), "B@:", false);
    add(c, "opaque", get_opaque as *const (), "B@:", false);
    add(c, "setAutoresizingMask:", set_autoresize as *const (), "v@:I", false);
    add(c, "autoresizingMask", get_autoresize as *const (), "I@:", false);
    add(c, "setActions:", set_actions as *const (), "v@:@", false);
    add(c, "actions", get_actions as *const (), "@@:", false);
    add(c, "setDelegate:", set_delegate as *const (), "v@:@", false);
    add(c, "delegate", get_delegate as *const (), "@@:", false);
    add(c, "setSublayerTransform:", set_sub_xform as *const (), "v@:{CATransform3D=dddddddddddddddd}", false);
    add(c, "sublayerTransform", get_sub_xform as *const (), "{CATransform3D=dddddddddddddddd}@:", false);
    add(c, "setContentsRect:", set_contents_rect as *const (), "v@:{CGRect=dddd}", false);
    add(c, "contentsRect", get_contents_rect as *const (), "{CGRect=dddd}@:", false);
    add(c, "setMaskedCorners:", set_masked_corners as *const (), "v@:Q", false);
    add(c, "maskedCorners", get_masked_corners as *const (), "Q@:", false);
    add(c, "setMask:", set_mask as *const (), "v@:@", false);
    add(c, "mask", get_mask as *const (), "@@:", false);
    add(c, "setMagnificationFilter:", noop1 as *const (), "v@:@", false);
    add(c, "magnificationFilter", get_filter_linear as *const (), "@@:", false);
    add(c, "setMinificationFilter:", noop1 as *const (), "v@:@", false);
    add(c, "minificationFilter", get_filter_linear as *const (), "@@:", false);
    add(c, "setPreventsCapture:", noop1 as *const (), "v@:B", false);
    add(c, "preventsCapture", ret_no_u8 as *const (), "B@:", false);
    add(c, "setContentsHeadroom:", noop1 as *const (), "v@:d", false);
    add(c, "contentsHeadroom", ret_one_f64 as *const (), "d@:", false);
    add(c, "setPreferredDynamicRange:", noop1 as *const (), "v@:@", false);
    add(c, "preferredDynamicRange", ret_zero_u64 as *const (), "@@:", false);
    add(c, "setDrawsAsynchronously:", set_draws_async as *const (), "v@:B", false);
    add(c, "drawsAsynchronously", get_draws_async as *const (), "B@:", false);
    add(c, "setNeedsDisplayOnBoundsChange:", set_ndobc as *const (), "v@:B", false);
    add(c, "needsDisplayOnBoundsChange", get_ndobc as *const (), "B@:", false);
    add(c, "setShouldRasterize:", noop1 as *const (), "v@:B", false);
    add(c, "shouldRasterize", ret_no_u8 as *const (), "B@:", false);
    add(c, "setRasterizationScale:", noop1 as *const (), "v@:d", false);
    add(c, "rasterizationScale", get_scale as *const (), "d@:", false);
    add(c, "setEdgeAntialiasingMask:", noop1 as *const (), "v@:I", false);
    add(c, "edgeAntialiasingMask", ret_zero_u32 as *const (), "I@:", false);
    add(c, "setAllowsEdgeAntialiasing:", noop1 as *const (), "v@:B", false);
    add(c, "allowsEdgeAntialiasing", ret_no_u8 as *const (), "B@:", false);
    add(c, "setAllowsGroupOpacity:", noop1 as *const (), "v@:B", false);
    add(c, "allowsGroupOpacity", ret_no_u8 as *const (), "B@:", false);
    add(c, "setContentsFormat:", noop1 as *const (), "v@:@", false);
    add(c, "contentsFormat", ret_zero_u64 as *const (), "@@:", false);
    add(c, "setWantsExtendedDynamicRangeContent:", noop1 as *const (), "v@:B", false);
    add(c, "wantsExtendedDynamicRangeContent", ret_no_u8 as *const (), "B@:", false);
    add(c, "insertSublayer:below:", insert_sub_below as *const (), "v@:@@", false);
    add(c, "insertSublayer:above:", insert_sub_above as *const (), "v@:@@", false);
    add(c, "replaceSublayer:with:", replace_sub as *const (), "v@:@@", false);
    add(c, "addAnimation:forKey:", noop2 as *const (), "v@:@@", false);
    add(c, "removeAnimationForKey:", noop1 as *const (), "v@:@", false);
    add(c, "removeAllAnimations", noop as *const (), "v@:", false);
    add(c, "presentationLayer", init_keep as *const (), "@@:", false);
    add(c, "modelLayer", init_keep as *const (), "@@:", false);
    add(c, "setNeedsDisplay", set_contents_changed as *const (), "v@:", false);
    add(c, "setNeedsDisplayInRect:", set_contents_changed1 as *const (), "v@:{CGRect=dddd}", false);
    add(c, "setContentsChanged", set_contents_changed as *const (), "v@:", false);
    add(c, "invalidateContents", set_contents_changed as *const (), "v@:", false);
    add(c, "reloadValueForKeyPath:", noop1 as *const (), "v@:@", false);
    add(c, "displayIfNeeded", noop as *const (), "v@:", false);
    add(c, "setNeedsLayout", noop as *const (), "v@:", false);
    add(c, "layoutIfNeeded", noop as *const (), "v@:", false);
    add(c, "layoutSublayers", noop as *const (), "v@:", false);
    add(c, "display", noop as *const (), "v@:", false);
    add(c, "renderInContext:", noop as *const (), "v@:@", false);
    subclass("CAShapeLayer", Kind::Shape, shape_extra);
    subclass("CAGradientLayer", Kind::Gradient, grad_extra);
    subclass("CATextLayer", Kind::Text, text_extra);
    subclass("CAMetalLayer", Kind::Metal, metal_extra);
    subclass("CALayerHost", Kind::Host, host_extra);
    subclass("CATransformLayer", Kind::Transform, |_| {});
    subclass("CAOpenGLLayer", Kind::OpenGL, |_| {});
    register_drawable_class();
    register_ca_context();
    thin("CAEDRMetadata");
    thin("CATapDescription");
    register_constraints();
    let link = objc::define_class("CAMetalDisplayLink", 0, 0);
    add(link, "initWithDevice:", metal_link_init as *const (), "@@:@", false);
    add(link, "setDelegate:", anim::link_set_target as *const (), "v@:@", false);
    add(link, "addToRunLoop:forMode:", anim::link_add as *const (), "v@:@@", false);
    add(link, "invalidate", anim::link_invalidate as *const (), "v@:", false);
    add(link, "setPaused:", anim::link_pause as *const (), "v@:c", false);
}

fn thin(name: &str) {
    let c = objc::define_class(name, 0, 0);
    add(c, "init", init_keep as *const (), "@@:", false);
}
fn subclass(name: &str, kind: Kind, extra: fn(u64)) {
    let c = objc::define_class(name, objc::class_by_name("CALayer"), 0);
    add(c, "layer", class_new_kind as *const (), "@@:", true);
    add(c, "init", init_kind as *const (), "@@:", false);
    // Stash the kind by class name inside init_kind.
    let _ = (kind, extra);
    extra(c);
}

unsafe extern "C" fn init_keep(this: u64, _: u64) -> u64 { this }
unsafe extern "C" fn noop(_: u64, _: u64) {}
unsafe extern "C" fn noop1(_: u64, _: u64, _: u64) {}
unsafe extern "C" fn noop2(_: u64, _: u64, _: u64, _: u64) {}
unsafe extern "C" fn ret_no_u8(_: u64, _: u64) -> u8 { 0 }
unsafe extern "C" fn ret_zero_u32(_: u64, _: u64) -> u32 { 0 }
unsafe extern "C" fn ret_zero_u64(_: u64, _: u64) -> u64 { 0 }

unsafe extern "C" fn set_geom_flipped(this: u64, _: u64, v: u8) { with_mut(this, |l| l.geometry_flipped = v != 0); }
unsafe extern "C" fn get_geom_flipped(this: u64, _: u64) -> u8 { u8::from(get(this).map(|l| l.geometry_flipped).unwrap_or(false)) }
unsafe extern "C" fn set_opaque(this: u64, _: u64, v: u8) { with_mut(this, |l| l.opaque = v != 0); }
unsafe extern "C" fn get_opaque(this: u64, _: u64) -> u8 { u8::from(get(this).map(|l| l.opaque).unwrap_or(false)) }
unsafe extern "C" fn set_autoresize(this: u64, _: u64, m: u32) { with_mut(this, |l| l.autoresizing_mask = m); }
unsafe extern "C" fn get_autoresize(this: u64, _: u64) -> u32 { get(this).map(|l| l.autoresizing_mask).unwrap_or(0) }
unsafe extern "C" fn set_actions(this: u64, _: u64, d: u64) {
    if d != 0 { objc::retain_object(d); }
    let old = get(this).map(|l| l.actions).unwrap_or(0);
    with_mut(this, |l| l.actions = d);
    if old != 0 { objc::release_object(old); }
}
unsafe extern "C" fn get_actions(this: u64, _: u64) -> u64 { get(this).map(|l| l.actions).unwrap_or(0) }
unsafe extern "C" fn set_delegate(this: u64, _: u64, d: u64) { with_mut(this, |l| l.delegate = d); }
unsafe extern "C" fn get_delegate(this: u64, _: u64) -> u64 { get(this).map(|l| l.delegate).unwrap_or(0) }
unsafe extern "C" fn set_sub_xform(this: u64, _: u64, t: CATransform3D) { with_mut(this, |l| l.sublayer_transform = t); }
unsafe extern "C" fn get_sub_xform(this: u64, _: u64) -> CATransform3D {
    get(this).map(|l| l.sublayer_transform).unwrap_or_else(CATransform3D::identity)
}
unsafe extern "C" fn set_contents_rect(this: u64, _: u64, r: CGRect) { with_mut(this, |l| l.contents_rect = r); }
unsafe extern "C" fn get_contents_rect(this: u64, _: u64) -> CGRect {
    get(this).map(|l| l.contents_rect).unwrap_or(CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 1.0, height: 1.0 } })
}
unsafe extern "C" fn set_masked_corners(this: u64, _: u64, m: u64) { with_mut(this, |l| l.masked_corners = m); }
unsafe extern "C" fn get_masked_corners(this: u64, _: u64) -> u64 { get(this).map(|l| l.masked_corners).unwrap_or(0xf) }
unsafe extern "C" fn set_mask(this: u64, _: u64, m: u64) {
    if m != 0 { objc::retain_object(m); }
    let old = get(this).map(|l| l.mask).unwrap_or(0);
    with_mut(this, |l| l.mask = m);
    if old != 0 { objc::release_object(old); }
}
unsafe extern "C" fn get_mask(this: u64, _: u64) -> u64 { get(this).map(|l| l.mask).unwrap_or(0) }
unsafe extern "C" fn get_filter_linear(_: u64, _: u64) -> u64 {
    objc::push_autorelease(crate::frameworks::corefoundation::cf::bridge::str_new("linear", false) as u64)
}
unsafe extern "C" fn ret_one_f64(_: u64, _: u64) -> f64 { 1.0 }
unsafe extern "C" fn set_draws_async(this: u64, _: u64, v: u8) { with_mut(this, |l| l.draws_async = v != 0); }
unsafe extern "C" fn get_draws_async(this: u64, _: u64) -> u8 { u8::from(get(this).map(|l| l.draws_async).unwrap_or(false)) }
unsafe extern "C" fn set_ndobc(this: u64, _: u64, v: u8) { with_mut(this, |l| l.needs_display_on_bounds = v != 0); }
unsafe extern "C" fn get_ndobc(this: u64, _: u64) -> u8 { u8::from(get(this).map(|l| l.needs_display_on_bounds).unwrap_or(false)) }
unsafe extern "C" fn insert_sub_below(this: u64, _: u64, sub: u64, sib: u64) {
    if sub == 0 || sub == this { return; }
    detach(sub);
    with_mut(this, |l| {
        if let Some(pos) = l.kids.iter().position(|&k| k == sib) {
            l.kids.insert(pos, sub);
        } else {
            l.kids.push(sub);
        }
    });
    with_mut(sub, |l| l.parent = this);
    objc::retain_object(sub);
}
unsafe extern "C" fn insert_sub_above(this: u64, _: u64, sub: u64, sib: u64) {
    if sub == 0 || sub == this { return; }
    detach(sub);
    with_mut(this, |l| {
        if let Some(pos) = l.kids.iter().position(|&k| k == sib) {
            l.kids.insert(pos + 1, sub);
        } else {
            l.kids.push(sub);
        }
    });
    with_mut(sub, |l| l.parent = this);
    objc::retain_object(sub);
}
unsafe extern "C" fn replace_sub(this: u64, _: u64, old: u64, new_l: u64) {
    if new_l == 0 || new_l == this { return; }
    detach(new_l);
    with_mut(this, |l| {
        if let Some(pos) = l.kids.iter().position(|&k| k == old) {
            l.kids[pos] = new_l;
        } else {
            l.kids.push(new_l);
        }
    });
    if old != 0 {
        with_mut(old, |l| l.parent = 0);
        objc::release_object(old);
    }
    with_mut(new_l, |l| l.parent = this);
    objc::retain_object(new_l);
}
fn host_extra(c: u64) {
    add(c, "setContextId:", host_set_cid as *const (), "v@:I", false);
    add(c, "contextId", host_get_cid as *const (), "I@:", false);
    add(c, "setPreservesFlip:", host_set_pflip as *const (), "v@:B", false);
    add(c, "preservesFlip", host_get_pflip as *const (), "B@:", false);
    objc::add_property(c, "contextId", "TI");
    objc::add_property(c, "preservesFlip", "TB");
}
unsafe extern "C" fn host_set_cid(this: u64, _: u64, cid: u32) {
    if std::env::var_os("OBUNTU_MAC_CA").is_some() {
        eprintln!("CALayerHost({this:#x}) setContextId:{cid}");
    }
    with_mut(this, |l| l.context_id = cid);
    if cid != 0 {
        crate::frameworks::appkit::invalidate_all_visible();
    }
}
unsafe extern "C" fn host_get_cid(this: u64, _: u64) -> u32 { get(this).map(|l| l.context_id).unwrap_or(0) }
unsafe extern "C" fn host_set_pflip(this: u64, _: u64, v: u8) { with_mut(this, |l| l.preserves_flip = v != 0); }
unsafe extern "C" fn host_get_pflip(this: u64, _: u64) -> u8 { u8::from(get(this).map(|l| l.preserves_flip).unwrap_or(false)) }

static NEXT_CTX_ID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
static CA_CTXS: std::sync::LazyLock<Mutex<Vec<(u64, u32, u64)>>> = std::sync::LazyLock::new(|| Mutex::new(Vec::new()));
static CA_SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
static HOSTED_SEQS: std::sync::LazyLock<Mutex<Vec<(u32, u32)>>> = std::sync::LazyLock::new(|| Mutex::new(Vec::new()));

/// The layers under `id`, one line each, for `window::log_layers`.
pub fn log_tree(id: u64, depth: usize) {
    let Some(l) = get(id).filter(|_| depth < 24) else { return };
    let host = if l.context_id != 0 { format!(" context {}", l.context_id) } else { String::new() };
    eprintln!(
        "obuntu-mac: [layers] {}{} {:.0}x{:.0} at {:.0},{:.0} z {} opacity {} background {:?}{}{}{host}",
        "  ".repeat(depth),
        crate::frameworks::appkit::class_name_of(id),
        l.bounds.size.width, l.bounds.size.height, l.position.x, l.position.y, l.z, l.opacity, l.bg,
        if l.hidden { " hidden" } else { "" },
        if l.contents != 0 || l.drawable != 0 { " has contents" } else { "" },
    );
    for k in l.kids {
        log_tree(k, depth + 1);
    }
}

fn alloc_context_id() -> u32 {
    let pid = std::process::id() & 0x000F_FFFF;
    let seq = NEXT_CTX_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed) & 0x0FFF;
    let cid = (pid << 12) | seq.max(1);
    if cid == 0 { 1 } else { cid }
}

fn ca_dir() -> std::path::PathBuf {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(format!("/tmp/obuntu-mac-{}", unsafe { libc_getuid() })));
    base.join("obuntu-mac").join("ca")
}

extern "C" {
    #[link_name = "getuid"]
    fn libc_getuid() -> u32;
}

fn ca_frame_path(cid: u32) -> std::path::PathBuf {
    ca_dir().join(format!("ctx-{cid}.shm"))
}

const CA_SHM_HDR_LEN: usize = 128;
const CA_SHM_MAX_W: u32 = 3840;
const CA_SHM_MAX_H: u32 = 2160;
const CA_SHM_SLOTS: usize = 4;
const CA_SHM_SLOT_CAP: usize = (CA_SHM_MAX_W as usize) * (CA_SHM_MAX_H as usize) * 4;
const CA_SHM_TOTAL: usize = CA_SHM_HDR_LEN + CA_SHM_SLOT_CAP * CA_SHM_SLOTS;

#[repr(C)]
struct CaShmHeader {
    magic: [u8; 4],
    seq: std::sync::atomic::AtomicU32,
    active_slot: std::sync::atomic::AtomicU32,
    slot_w: [std::sync::atomic::AtomicU32; CA_SHM_SLOTS],
    slot_h: [std::sync::atomic::AtomicU32; CA_SHM_SLOTS],
    host_w: std::sync::atomic::AtomicU32,
    host_h: std::sync::atomic::AtomicU32,
    slot_dirty: [[std::sync::atomic::AtomicU32; 4]; CA_SHM_SLOTS],
}

struct MappedShm {
    ptr: *mut u8,
    len: usize,
    writable: bool,
    /// Kept open by the writer: its lock says the file is in use.
    file: Option<std::fs::File>,
}
unsafe impl Send for MappedShm {}
unsafe impl Sync for MappedShm {}

impl MappedShm {
    fn header(&self) -> &CaShmHeader {
        unsafe { &*(self.ptr as *const CaShmHeader) }
    }
    fn slot_mut(&self, slot: usize) -> &mut [u8] {
        let off = CA_SHM_HDR_LEN + (slot & (CA_SHM_SLOTS - 1)) * CA_SHM_SLOT_CAP;
        unsafe { std::slice::from_raw_parts_mut(self.ptr.add(off), CA_SHM_SLOT_CAP) }
    }
    fn slot_ref(&self, slot: usize) -> &[u8] {
        let off = CA_SHM_HDR_LEN + (slot & (CA_SHM_SLOTS - 1)) * CA_SHM_SLOT_CAP;
        unsafe { std::slice::from_raw_parts(self.ptr.add(off), CA_SHM_SLOT_CAP) }
    }
    fn slot_pair(&self, prev_slot: usize, next_slot: usize) -> (&[u8], &mut [u8]) {
        let p = prev_slot & (CA_SHM_SLOTS - 1);
        let n = next_slot & (CA_SHM_SLOTS - 1);
        debug_assert_ne!(p, n);
        let poff = CA_SHM_HDR_LEN + p * CA_SHM_SLOT_CAP;
        let noff = CA_SHM_HDR_LEN + n * CA_SHM_SLOT_CAP;
        unsafe {
            (
                std::slice::from_raw_parts(self.ptr.add(poff), CA_SHM_SLOT_CAP),
                std::slice::from_raw_parts_mut(self.ptr.add(noff), CA_SHM_SLOT_CAP),
            )
        }
    }
}

extern "C" {
    #[link_name = "mmap"]
    fn libc_mmap(addr: *mut std::ffi::c_void, len: usize, prot: i32, flags: i32, fd: i32, off: i64) -> *mut std::ffi::c_void;
    #[link_name = "munmap"]
    fn libc_munmap(addr: *mut std::ffi::c_void, len: usize) -> i32;
    #[link_name = "flock"]
    fn libc_flock(fd: i32, op: i32) -> i32;
}

static SHM_WRITERS: std::sync::LazyLock<Mutex<std::collections::HashMap<u32, MappedShm>>> =
    std::sync::LazyLock::new(|| Mutex::new(std::collections::HashMap::new()));
static SHM_READERS: std::sync::LazyLock<Mutex<std::collections::HashMap<u32, MappedShm>>> =
    std::sync::LazyLock::new(|| Mutex::new(std::collections::HashMap::new()));

fn open_writer_shm(cid: u32) -> Option<(*mut u8, usize)> {
    use std::os::unix::io::AsRawFd;
    let mut map = SHM_WRITERS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(m) = map.get(&cid) {
        return Some((m.ptr, m.len));
    }
    let dir = ca_dir();
    let _ = std::fs::create_dir_all(&dir);
    // Remove files whose process ended without doing so, or tmpfs fills up.
    if let Ok(entries) = std::fs::read_dir(&dir) {
        let now = std::time::SystemTime::now();
        for ent in entries.flatten() {
            if let Ok(md) = ent.metadata() {
                if let Ok(age) = md.modified().and_then(|t| now.duration_since(t).map_err(|_| std::io::Error::other("clock"))) {
                    // Drawing does not change a file's age, so an old one may well be in use.
                    if age.as_secs() > 1800 && std::fs::File::open(ent.path()).is_ok_and(|f| unsafe { libc_flock(f.as_raw_fd(), 2 | 4) } == 0) {
                        let _ = std::fs::remove_file(ent.path());
                    }
                }
            }
        }
    }
    let path = ca_frame_path(cid);
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .ok()?;
    file.set_len(CA_SHM_TOTAL as u64).ok()?;
    unsafe { libc_flock(file.as_raw_fd(), 1) }; // LOCK_SH, until it is closed
    let ptr = unsafe { libc_mmap(std::ptr::null_mut(), CA_SHM_TOTAL, 3 /* PROT_READ|PROT_WRITE */, 1 /* MAP_SHARED */, file.as_raw_fd(), 0) };
    if ptr.is_null() || ptr == (-1isize as *mut std::ffi::c_void) {
        return None;
    }
    let mapped = MappedShm { ptr: ptr as *mut u8, len: CA_SHM_TOTAL, writable: true, file: Some(file) };
    unsafe {
        let h = &mut *(mapped.ptr as *mut CaShmHeader);
        h.magic = *b"OCA5";
    }
    let out = (mapped.ptr, mapped.len);
    map.insert(cid, mapped);
    Some(out)
}

fn open_reader_shm(cid: u32) -> Option<(*mut u8, usize, bool)> {
    use std::os::unix::io::AsRawFd;
    let mut map = SHM_READERS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(m) = map.get(&cid) {
        return Some((m.ptr, m.len, m.writable));
    }
    let path = ca_frame_path(cid);
    let (file, prot, writable) = match std::fs::OpenOptions::new().read(true).write(true).open(&path) {
        Ok(f) => (f, 3 /* PROT_READ | PROT_WRITE */, true),
        Err(_) => (std::fs::File::open(&path).ok()?, 1 /* PROT_READ */, false),
    };
    let meta = file.metadata().ok()?;
    if (meta.len() as usize) < CA_SHM_TOTAL {
        return None;
    }
    let ptr = unsafe { libc_mmap(std::ptr::null_mut(), CA_SHM_TOTAL, prot, 1 /* MAP_SHARED */, file.as_raw_fd(), 0) };
    if ptr.is_null() || ptr == (-1isize as *mut std::ffi::c_void) {
        return None;
    }
    let mapped = MappedShm { ptr: ptr as *mut u8, len: CA_SHM_TOTAL, writable, file: None };
    if mapped.header().magic != *b"OCA5" {
        unsafe { libc_munmap(ptr, CA_SHM_TOTAL) };
        return None;
    }
    let out = (mapped.ptr, mapped.len, mapped.writable);
    map.insert(cid, mapped);
    Some(out)
}

/// The last `CALayerHost` showing `cid` has gone. Both the drawing and this happen on the
/// main thread; elsewhere the mapping is left alone.
fn close_reader_shm(cid: u32) {
    if cid == 0 || !crate::frameworks::dispatch::on_main_thread() || guard().values().any(|l| l.context_id == cid) {
        return;
    }
    if let Some(m) = SHM_READERS.lock().unwrap_or_else(|e| e.into_inner()).remove(&cid) {
        unsafe { libc_munmap(m.ptr as *mut std::ffi::c_void, m.len) };
    }
    HOSTED_SEQS.lock().unwrap_or_else(|e| e.into_inner()).retain(|(c, _)| *c != cid);
}

pub fn set_remote_host_size(cid: u32, w: u32, h: u32) {
    if cid == 0 || w == 0 || h == 0 {
        return;
    }
    if let Some((ptr, len, writable)) = open_reader_shm(cid) {
        if writable {
            let mapped = MappedShm { ptr, len, writable, file: None };
            let hdr = mapped.header();
            hdr.host_w.store(w.min(CA_SHM_MAX_W), std::sync::atomic::Ordering::Release);
            hdr.host_h.store(h.min(CA_SHM_MAX_H), std::sync::atomic::Ordering::Release);
        }
    }
}

pub fn set_hosted_sizes_for_roots(roots: &[u64], w: u32, h: u32) {
    if roots.is_empty() || w == 0 || h == 0 {
        return;
    }
    let mut cids = Vec::new();
    {
        let g = guard();
        let mut stack: Vec<u64> = roots.to_vec();
        let mut visited = 0usize;
        while let Some(id) = stack.pop() {
            if visited >= 1024 {
                break;
            }
            visited += 1;
            if let Some(l) = g.get(&id) {
                if l.kind == Kind::Host && l.context_id != 0 && !cids.contains(&l.context_id) {
                    cids.push(l.context_id);
                }
                for &kid in &l.kids {
                    stack.push(kid);
                }
            }
        }
    }
    for cid in cids {
        set_remote_host_size(cid, w, h);
    }
}

pub fn set_all_hosted_sizes(w: u32, h: u32) {
    if w == 0 || h == 0 {
        return;
    }
    let cids: Vec<u32> = guard()
        .iter()
        .filter(|(_, l)| l.kind == Kind::Host && l.context_id != 0)
        .map(|(_, l)| l.context_id)
        .collect();
    for cid in cids {
        set_remote_host_size(cid, w, h);
    }
}

pub fn superlayer_of(id: u64) -> u64 {
    get(id).map(|l| l.parent).unwrap_or(0)
}

pub fn is_attached_iosurface(surf: u64) -> bool {
    if surf == 0 {
        return false;
    }
    guard().iter().any(|(_, l)| l.contents == surf)
}

fn layer_tree_size(root: u64) -> (u32, u32) {
    let (cw, ch) = super::compose::tree_bounds(root);
    if cw > 0 && ch > 0 {
        return (cw.min(CA_SHM_MAX_W), ch.min(CA_SHM_MAX_H));
    }
    let mut best_w = 0u32;
    let mut best_h = 0u32;
    let mut stack = vec![root];
    let mut seen = 0usize;
    while let Some(id) = stack.pop() {
        if seen >= 256 { break; }
        seen += 1;
        let Some(l) = get(id) else { continue };
        let scale = l.scale.max(1.0);
        let fw = (l.bounds.size.width * scale).round().max(0.0) as u32;
        let fh = (l.bounds.size.height * scale).round().max(0.0) as u32;
        if fw > best_w { best_w = fw; }
        if fh > best_h { best_h = fh; }
        if l.contents != 0 {
            if let Some(s) = crate::frameworks::iokit::bytes_of(l.contents as _) {
                best_w = best_w.max(s.width as u32);
                best_h = best_h.max(s.height as u32);
            } else if let Some(im) = image::image_body(l.contents as _) {
                best_w = best_w.max(im.w);
                best_h = best_h.max(im.h);
            }
        }
        for &k in &l.kids {
            stack.push(k);
        }
    }
    (best_w.min(CA_SHM_MAX_W), best_h.min(CA_SHM_MAX_H))
}

static FLUSH_LOCK: Mutex<()> = Mutex::new(());
static LOCAL_LAYER_DIRTY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn notify_local_layer_update() {
    LOCAL_LAYER_DIRTY.store(true, std::sync::atomic::Ordering::Release);
    crate::frameworks::appkit::wake_app();
}

/// Publish all active remote CAContext root layers directly into quad-buffered
/// shared memory (`mmap`) so another process's `CALayerHost` can composite them
/// with zero file I/O and zero Vulkan roundtrips.
/// For single-process Metal/CALayer apps (no remote CAContexts), wakes AppKit so
/// the newly rendered `CAMetalDrawable` is presented to the live Wayland window.
fn collect_visible_contents(root: u64, out: &mut Vec<u64>) {
    let mut stack = vec![root];
    let mut seen = 0usize;
    while let Some(id) = stack.pop() {
        if seen >= 512 {
            break;
        }
        seen += 1;
        let Some(l) = get(id) else { continue };
        if l.hidden || l.opacity <= 0.001 {
            continue;
        }
        if l.contents != 0 && !out.contains(&l.contents) {
            out.push(l.contents);
        }
        for &k in &l.kids {
            stack.push(k);
        }
    }
}

pub fn flush_ca_contexts() {
    let _flush_guard = FLUSH_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let list: Vec<(u32, u64)> = {
        let g = CA_CTXS.lock().unwrap_or_else(|e| e.into_inner());
        if g.is_empty() {
            Vec::new()
        } else {
            g.iter().filter(|(_, _, l)| *l != 0).map(|(_, cid, l)| (*cid, *l)).collect()
        }
    };
    if list.is_empty() {
        let has_local = !DRAWABLES.lock().unwrap_or_else(|e| e.into_inner()).is_empty();
        if has_local {
            notify_local_layer_update();
        }
        return;
    }
    let mut visible_surfs: Vec<u64> = Vec::new();
    for &(_, root) in &list {
        collect_visible_contents(root, &mut visible_surfs);
    }
    if !visible_surfs.is_empty() {
        crate::frameworks::metal::obj::flush_dirty_iosurfaces_batch(&visible_surfs);
    }
    for (cid, root) in list {
        let (mut w, mut h) = layer_tree_size(root);
        if w == 0 || h == 0 {
            if std::env::var_os("OBUNTU_MAC_CA").is_some() {
                eprintln!("CAContext flush cid={cid} root={root:#x} empty size");
            }
            continue;
        }
        let Some((ptr, len)) = open_writer_shm(cid) else { continue };
        let mapped = MappedShm { ptr, len, writable: true, file: None };
        let hdr = mapped.header();
        let hw = hdr.host_w.load(std::sync::atomic::Ordering::Acquire);
        let hh = hdr.host_h.load(std::sync::atomic::Ordering::Acquire);
        // The tree is in points; the host window wants pixels at its backing scale.
        // Render at host/points so a 2x window gets a 2x image (not a 1x image in its
        // top-left corner).
        let mut scale = 1.0f64;
        if hw > 0 && hh > 0 {
            let s = (hw as f64 / w as f64).min(hh as f64 / h as f64);
            if s.is_finite() && s > 0.0 {
                scale = s;
            }
            w = ((w as f64 * scale).round() as u32).clamp(1, hw);
            h = ((h as f64 * scale).round() as u32).clamp(1, hh);
        }
        let need = (w as usize) * (h as usize) * 4;
        if need > CA_SHM_SLOT_CAP {
            continue;
        }
        let cur_slot = (hdr.active_slot.load(std::sync::atomic::Ordering::Relaxed) as usize) & (CA_SHM_SLOTS - 1);
        let cur_seq = hdr.seq.load(std::sync::atomic::Ordering::Relaxed);
        let next_slot = (cur_slot + 1) & (CA_SHM_SLOTS - 1);
        let (prev_full, next_full) = mapped.slot_pair(cur_slot, next_slot);
        let prev_px = if cur_seq > 0
            && hdr.slot_w[cur_slot].load(std::sync::atomic::Ordering::Relaxed) == w
            && hdr.slot_h[cur_slot].load(std::sync::atomic::Ordering::Relaxed) == h
        {
            Some(&prev_full[..need])
        } else {
            None
        };
        let dst = &mut next_full[..need];
        let cache_key = (cid as u64) | (1u64 << 63);
        let dirty = match super::compose::composite_incremental_scaled(cache_key, root, w, h, scale, prev_px, dst, (w as usize) * 4, false) {
            super::compose::CompositeOutcome::Unchanged => {
                continue;
            }
            super::compose::CompositeOutcome::Updated(d) => d,
        };
        hdr.slot_w[next_slot].store(w, std::sync::atomic::Ordering::Release);
        hdr.slot_h[next_slot].store(h, std::sync::atomic::Ordering::Release);
        for i in 0..4 {
            hdr.slot_dirty[next_slot][i].store(dirty[i], std::sync::atomic::Ordering::Release);
        }
        hdr.active_slot.store(next_slot as u32, std::sync::atomic::Ordering::Release);
        let seq = cur_seq.wrapping_add(1).max(1);
        hdr.seq.store(seq, std::sync::atomic::Ordering::Release);
        crate::telemetry::inc_ca_flush();
        if std::env::var_os("OBUNTU_MAC_CA").is_some() {
            eprintln!("CAContext flush cid={cid} seq={seq} {w}x{h} slot={next_slot} dirty={dirty:?}");
        }
    }
}

pub fn with_remote_context_slot<R>(cid: u32, f: impl FnOnce(u32, usize, u32, u32, [u32; 4], &[u8]) -> R) -> Option<R> {
    if cid == 0 { return None; }
    let (ptr, len, writable) = open_reader_shm(cid)?;
    let mapped = MappedShm { ptr, len, writable, file: None };
    let hdr = mapped.header();
    let seq = hdr.seq.load(std::sync::atomic::Ordering::Acquire);
    if seq == 0 { return None; }
    let slot = (hdr.active_slot.load(std::sync::atomic::Ordering::Acquire) as usize) & (CA_SHM_SLOTS - 1);
    let w = hdr.slot_w[slot].load(std::sync::atomic::Ordering::Acquire);
    let h = hdr.slot_h[slot].load(std::sync::atomic::Ordering::Acquire);
    let need = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
    if w == 0 || h == 0 || need > CA_SHM_SLOT_CAP {
        return None;
    }
    let dirty = [
        hdr.slot_dirty[slot][0].load(std::sync::atomic::Ordering::Acquire),
        hdr.slot_dirty[slot][1].load(std::sync::atomic::Ordering::Acquire),
        hdr.slot_dirty[slot][2].load(std::sync::atomic::Ordering::Acquire),
        hdr.slot_dirty[slot][3].load(std::sync::atomic::Ordering::Acquire),
    ];
    let px = &mapped.slot_ref(slot)[..need];
    Some(f(seq, slot, w, h, dirty, px))
}

pub fn with_remote_context_exact_slot<R>(cid: u32, slot: usize, f: impl FnOnce(u32, u32, &[u8]) -> R) -> Option<R> {
    if cid == 0 { return None; }
    let (ptr, len, writable) = open_reader_shm(cid)?;
    let mapped = MappedShm { ptr, len, writable, file: None };
    let hdr = mapped.header();
    let s = slot & (CA_SHM_SLOTS - 1);
    let w = hdr.slot_w[s].load(std::sync::atomic::Ordering::Acquire);
    let h = hdr.slot_h[s].load(std::sync::atomic::Ordering::Acquire);
    let need = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
    if w == 0 || h == 0 || need > CA_SHM_SLOT_CAP {
        return None;
    }
    let px = &mapped.slot_ref(s)[..need];
    Some(f(w, h, px))
}

pub fn with_remote_context_dirty<R>(cid: u32, f: impl FnOnce(u32, u32, u32, [u32; 4], &[u8]) -> R) -> Option<R> {
    with_remote_context_slot(cid, |seq, _, w, h, dirty, px| f(seq, w, h, dirty, px))
}

pub fn with_remote_context<R>(cid: u32, f: impl FnOnce(u32, u32, u32, &[u8]) -> R) -> Option<R> {
    with_remote_context_dirty(cid, |seq, w, h, _, px| f(seq, w, h, px))
}

pub fn read_remote_context(cid: u32) -> Option<(u32, u32, u32, Vec<u8>)> {
    with_remote_context(cid, |seq, w, h, px| (seq, w, h, px.to_vec()))
}

fn remote_context_seq(cid: u32) -> u32 {
    let Some((ptr, len, writable)) = open_reader_shm(cid) else { return 0 };
    let mapped = MappedShm { ptr, len, writable, file: None };
    mapped.header().seq.load(std::sync::atomic::Ordering::Acquire)
}

pub fn has_hosted_layers() -> bool {
    guard().iter().any(|(_, l)| l.kind == Kind::Host && l.context_id != 0)
}

/// Returns true if any `CALayerHost` in this process has a newer remote frame,
/// or if a local `CAMetalLayer` presented a new drawable.
pub fn poll_hosted_updates() -> bool {
    let mut changed = LOCAL_LAYER_DIRTY.swap(false, std::sync::atomic::Ordering::AcqRel);
    let cids: Vec<u32> = guard()
        .iter()
        .filter(|(_, l)| l.kind == Kind::Host && l.context_id != 0)
        .map(|(_, l)| l.context_id)
        .collect();
    if cids.is_empty() {
        return changed;
    }
    let mut seen = HOSTED_SEQS.lock().unwrap_or_else(|e| e.into_inner());
    for cid in cids {
        let seq = remote_context_seq(cid);
        if seq == 0 { continue; }
        if let Some(entry) = seen.iter_mut().find(|(c, _)| *c == cid) {
            if entry.1 != seq {
                entry.1 = seq;
                changed = true;
            }
        } else {
            seen.push((cid, seq));
            changed = true;
        }
    }
    changed
}

pub fn has_renderable_content(root: u64) -> bool {
    let mut stack = vec![root];
    let mut visited = 0usize;
    while let Some(id) = stack.pop() {
        if visited >= 256 { break; }
        visited += 1;
        let Some(l) = get(id) else { continue };
        if l.hidden { continue; }
        if l.contents != 0
            || l.drawable != 0
            || (l.kind == Kind::Host && l.context_id != 0)
            || l.bg[3] > 0.004
            || (l.kind == Kind::Shape && l.fill[3] > 0.004)
            || (l.kind == Kind::Gradient && l.colors.len() >= 2)
            || (l.kind == Kind::Text && !l.text.is_empty())
        {
            return true;
        }
        for &k in &l.kids {
            stack.push(k);
        }
    }
    false
}

fn register_ca_context() {
    let c = objc::define_class("CAContext", 0, 0);
    add(c, "contextWithCGSConnection:options:", ca_ctx_cgs as *const (), "@@:I@", true);
    add(c, "remoteContextWithOptions:", ca_ctx_remote as *const (), "@@:@", true);
    add(c, "localContextWithOptions:", ca_ctx_remote as *const (), "@@:@", true);
    add(c, "contextId", ca_ctx_id as *const (), "I@:", false);
    add(c, "layer", ca_ctx_layer as *const (), "@@:", false);
    add(c, "setLayer:", ca_ctx_set_layer as *const (), "v@:@", false);
    add(c, "colorSpace", ca_ctx_color_space as *const (), "^{CGColorSpace=}@:", false);
    add(c, "setColorSpace:", ca_ctx_set_color_space as *const (), "v@:^{CGColorSpace=}", false);
    add(c, "createFencePort", ca_ctx_create_fence_port as *const (), "I@:", false);
    add(c, "setFencePort:", ca_ctx_set_fence_port as *const (), "v@:I", false);
    add(c, "setFencePort:commitHandler:", ca_ctx_set_fence_port_cb as *const (), "v@:I@?", false);
    add(c, "setFence:count:", noop2 as *const (), "v@:II", false);
    add(c, "orderAbove:", noop1 as *const (), "v@:I", false);
    add(c, "orderBelow:", noop1 as *const (), "v@:I", false);
    objc::add_property(c, "contextId", "TI,R");
    objc::add_property(c, "layer", "T@\"CALayer\",&");
    objc::add_property(c, "colorSpace", "T^{CGColorSpace=}");
    objc::add_property(c, "level", "Tf");
    objc::add_property(c, "options", "T@\"NSDictionary\",R");
    objc::add_property(c, "valid", "TB,R");
    add(c, "setLevel:", noop1 as *const (), "v@:f", false);
    add(c, "level", ret_zero_f32 as *const (), "f@:", false);
    add(c, "options", ret_zero_u64 as *const (), "@@:", false);
    add(c, "createSlot", ca_ctx_create_slot as *const (), "I@:", false);
    add(c, "deleteSlot:", noop1 as *const (), "v@:I", false);
    add(c, "setObject:forSlot:", noop2 as *const (), "v@:@I", false);
    add(c, "invalidate", ca_ctx_inv as *const (), "v@:", false);
    add(c, "dealloc", ca_ctx_dealloc as *const (), "v@:", false);
}
static CA_CTX_CS: std::sync::LazyLock<Mutex<Vec<(u64, u64)>>> = std::sync::LazyLock::new(|| Mutex::new(Vec::new()));
static NEXT_SLOT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
unsafe extern "C" fn ret_zero_f32(_: u64, _: u64) -> f32 { 0.0 }
unsafe extern "C" fn ca_ctx_color_space(this: u64, _: u64) -> u64 {
    CA_CTX_CS.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(o, _)| *o == this).map(|t| t.1).unwrap_or(0)
}
unsafe extern "C" fn ca_ctx_set_color_space(this: u64, _: u64, cs: u64) {
    let mut g = CA_CTX_CS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(e) = g.iter_mut().find(|(o, _)| *o == this) { e.1 = cs; } else { g.push((this, cs)); }
}
unsafe extern "C" fn ca_ctx_create_fence_port(_this: u64, _: u64) -> u32 {
    if crate::frameworks::ipc::ensure() {
        if let Ok(p) = crate::frameworks::ipc::allocate(1 /* MACH_PORT_RIGHT_RECEIVE */) {
            let _ = crate::frameworks::ipc::insert_right(p, p, 20 /* MAKE_SEND */);
            return p;
        }
    }
    0
}
unsafe extern "C" fn ca_ctx_set_fence_port(_this: u64, _: u64, _port: u32) {
    if !super::anim::in_transaction() {
        flush_ca_contexts();
    }
}
unsafe extern "C" fn ca_ctx_set_fence_port_cb(_this: u64, _: u64, _port: u32, block: u64) {
    if !super::anim::in_transaction() {
        flush_ca_contexts();
    }
    if block != 0 {
        crate::frameworks::blocks::invoke(block as *mut u8);
    }
}
unsafe extern "C" fn ca_ctx_create_slot(_this: u64, _: u64) -> u32 {
    NEXT_SLOT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}
unsafe extern "C" fn ca_ctx_remote(cls: u64, _: u64, _opts: u64) -> u64 {
    let o = objc::msg_send(cls, "new", &[]);
    let cid = alloc_context_id();
    if std::env::var_os("OBUNTU_MAC_CA").is_some() {
        eprintln!("CAContext({o:#x}) created cid={cid} pid={}", std::process::id());
    }
    let mut g = CA_CTXS.lock().unwrap_or_else(|e| e.into_inner());
    g.retain(|(old, _, _)| *old != o);
    g.push((o, cid, 0));
    drop(g);
    objc::autorelease_object(o)
}
unsafe extern "C" fn ca_ctx_cgs(cls: u64, _: u64, _conn: u32, opts: u64) -> u64 {
    ca_ctx_remote(cls, 0, opts)
}
unsafe extern "C" fn ca_ctx_id(this: u64, _: u64) -> u32 {
    CA_CTXS.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(o, _, _)| *o == this).map(|t| t.1).unwrap_or(0)
}
unsafe extern "C" fn ca_ctx_layer(this: u64, _: u64) -> u64 {
    CA_CTXS.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(o, _, _)| *o == this).map(|t| t.2).unwrap_or(0)
}
unsafe extern "C" fn ca_ctx_set_layer(this: u64, _: u64, layer: u64) {
    if layer != 0 { objc::retain_object(layer); }
    {
        let mut g = CA_CTXS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(e) = g.iter_mut().find(|(o, _, _)| *o == this) {
            if e.2 != 0 { objc::release_object(e.2); }
            e.2 = layer;
        } else {
            let cid = alloc_context_id();
            g.push((this, cid, layer));
        }
    }
    flush_ca_contexts();
}
unsafe extern "C" fn ca_ctx_inv(this: u64, _: u64) {
    // Not while a frame is being written.
    let _flush_guard = FLUSH_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let gone = {
        let mut g = CA_CTXS.lock().unwrap_or_else(|e| e.into_inner());
        g.iter().position(|(o, _, _)| *o == this).map(|pos| g.remove(pos))
    };
    let Some((_, cid, l)) = gone else { return };
    if let Some(m) = SHM_WRITERS.lock().unwrap_or_else(|e| e.into_inner()).remove(&cid) {
        unsafe { libc_munmap(m.ptr as *mut std::ffi::c_void, m.len) };
        let _ = std::fs::remove_file(ca_frame_path(cid));
    }
    drop(_flush_guard);
    if l != 0 { objc::release_object(l); }
}
unsafe extern "C" fn ca_ctx_dealloc(this: u64, sel: u64) {
    unsafe { ca_ctx_inv(this, 0) };
    CA_CTX_CS.lock().unwrap_or_else(|e| e.into_inner()).retain(|(o, _)| *o != this);
    unsafe { free_object(this, sel) };
}
pub fn hosted_layer(context_id: u32) -> Option<u64> {
    if context_id == 0 { return None; }
    CA_CTXS.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(_, cid, _)| *cid == context_id).map(|t| t.2).filter(|&l| l != 0)
}

unsafe extern "C" fn class_new(cls: u64, _: u64) -> u64 {
    let id = unsafe { objc::msg_send(cls, "new", &[]) };
    if get(id).is_none() {
        guard().insert(id, Layer::new(Kind::Layer));
    }
    objc::push_autorelease(id)
}
unsafe extern "C" fn class_new_kind(cls: u64, sel: u64) -> u64 {
    class_new(cls, sel)
}
unsafe extern "C" fn layer_init(this: u64, _: u64) -> u64 {
    if get(this).is_none() {
        guard().insert(this, Layer::new(Kind::Layer));
    }
    this
}
/// NSObject's `dealloc`, which frees the object itself.
unsafe fn free_object(this: u64, sel: u64) {
    let imp = unsafe { objc::obuntu_objc_lookup(objc::nsobject(), sel) };
    if imp != 0 {
        let f: extern "C" fn(u64, u64) = unsafe { std::mem::transmute(imp) };
        f(this, sel);
    }
}
unsafe extern "C" fn layer_dealloc(this: u64, sel: u64) {
    let gone = guard().remove(&this);
    if let Some(l) = gone {
        for k in l.kids {
            with_mut(k, |k| k.parent = 0);
            objc::release_object(k);
        }
        if l.contents != 0 {
            crate::frameworks::corefoundation::cf::release(l.contents as _);
        }
        for o in [l.mask, l.actions].into_iter().filter(|o| *o != 0) {
            objc::release_object(o);
        }
        if l.kind == Kind::Host {
            close_reader_shm(l.context_id);
        }
    }
    PATHS.lock().unwrap_or_else(|e| e.into_inner()).retain(|(i, _)| *i != this);
    GSTART.lock().unwrap_or_else(|e| e.into_inner()).retain(|(i, _, _)| *i != this);
    let frames: Vec<u64> = {
        let mut ds = DRAWABLES.lock().unwrap_or_else(|e| e.into_inner());
        let frames = ds.iter().filter(|(_, l, _)| *l == this).map(|(_, _, t)| *t).collect();
        ds.retain(|(_, l, _)| *l != this);
        frames
    };
    frames.into_iter().for_each(drop_frame);
    unsafe { free_object(this, sel) };
}
fn drop_frame(tex: u64) {
    // The window has moved on, so this frame no longer needs copying back; the note that
    // it did would keep the texture and its surface alive for good.
    crate::frameworks::metal::obj::forget_pending_copy(tex);
    objc::release_object(tex);
}
unsafe extern "C" fn init_kind(this: u64, _: u64) -> u64 {
    if get(this).is_none() {
        let name = class_name(this);
        let kind = match name.as_str() {
            "CAShapeLayer" => Kind::Shape,
            "CAGradientLayer" => Kind::Gradient,
            "CATextLayer" => Kind::Text,
            "CAMetalLayer" => Kind::Metal,
            "CALayerHost" => Kind::Host,
            "CATransformLayer" => Kind::Transform,
            "CAOpenGLLayer" => Kind::OpenGL,
            _ => Kind::Layer,
        };
        guard().insert(this, Layer::new(kind));
    }
    this
}
fn class_name(obj: u64) -> String {
    let cls = objc::object_get_class(obj);
    for n in ["CAShapeLayer", "CAGradientLayer", "CATextLayer", "CAMetalLayer", "CALayerHost", "CATransformLayer", "CAOpenGLLayer"] {
        if cls == objc::class_by_name(n) {
            return n.into();
        }
    }
    String::new()
}

fn shape_extra(c: u64) {
    add(c, "setFillColor:", set_fill as *const (), "v@:@", false);
    add(c, "setStrokeColor:", set_stroke as *const (), "v@:@", false);
    add(c, "setLineWidth:", set_line as *const (), "v@:d", false);
    add(c, "setPath:", set_path as *const (), "v@:@", false);
}
fn grad_extra(c: u64) {
    add(c, "setColors:", set_colors as *const (), "v@:@", false);
    add(c, "setLocations:", set_locs as *const (), "v@:@", false);
    add(c, "setStartPoint:", set_g0 as *const (), "v@:{CGPoint=dd}", false);
    add(c, "startPoint", get_g0 as *const (), "{CGPoint=dd}@:", false);
    add(c, "setEndPoint:", set_g1 as *const (), "v@:{CGPoint=dd}", false);
    add(c, "endPoint", get_g1 as *const (), "{CGPoint=dd}@:", false);
}
fn text_extra(c: u64) {
    add(c, "setString:", set_string as *const (), "v@:@", false);
    add(c, "setFontSize:", set_font as *const (), "v@:d", false);
    add(c, "setForegroundColor:", set_fg as *const (), "v@:@", false);
}
fn metal_extra(c: u64) {
    add(c, "setDevice:", set_dev as *const (), "v@:@", false);
    add(c, "device", get_dev as *const (), "@@:", false);
    add(c, "preferredDevice", get_pref_dev as *const (), "@@:", false);
    add(c, "setPixelFormat:", set_pf as *const (), "v@:Q", false);
    add(c, "pixelFormat", get_pf as *const (), "Q@:", false);
    add(c, "setDrawableSize:", set_ds as *const (), "v@:{CGSize=dd}", false);
    add(c, "drawableSize", get_ds as *const (), "{CGSize=dd}@:", false);
    add(c, "nextDrawable", next_drawable as *const (), "@@:", false);
    add(c, "setFramebufferOnly:", noop as *const (), "v@:c", false);
    add(c, "framebufferOnly", ret_no as *const (), "B@:", false);
    add(c, "setPresentsWithTransaction:", noop as *const (), "v@:c", false);
    add(c, "presentsWithTransaction", ret_no as *const (), "B@:", false);
    add(c, "maximumDrawableCount", ret_three as *const (), "Q@:", false);
    add(c, "setMaximumDrawableCount:", noop as *const (), "v@:Q", false);
    add(c, "displaySyncEnabled", ret_yes as *const (), "B@:", false);
    add(c, "setDisplaySyncEnabled:", noop as *const (), "v@:c", false);
    add(c, "allowsNextDrawableTimeout", ret_yes as *const (), "B@:", false);
    add(c, "setAllowsNextDrawableTimeout:", noop as *const (), "v@:c", false);
    add(c, "wantsExtendedDynamicRangeContent", ret_no as *const (), "B@:", false);
    add(c, "setWantsExtendedDynamicRangeContent:", noop as *const (), "v@:c", false);
    add(c, "colorspace", ret_zero as *const (), "^{CGColorSpace=}@:", false);
    add(c, "setColorspace:", noop as *const (), "v@:^{CGColorSpace=}", false);
}

static PATHS: Mutex<Vec<(u64, u64)>> = Mutex::new(Vec::new());
static GSTART: Mutex<Vec<(u64, CGPoint, CGPoint)>> = Mutex::new(Vec::new());

fn resize_sublayers(parent: u64, old_w: f64, old_h: f64, new_w: f64, new_h: f64) {
    if (old_w - new_w).abs() < 1e-6 && (old_h - new_h).abs() < 1e-6 {
        return;
    }
    let kids = get(parent).map(|l| l.kids).unwrap_or_default();
    let dx = new_w - old_w;
    let dy = new_h - old_h;
    for k in kids {
        let Some(kl) = get(k) else { continue };
        let mask = kl.autoresizing_mask;
        if mask == 0 {
            continue;
        }
        let mut f = kl.frame();
        if dx != 0.0 {
            let right = (old_w - f.origin.x - f.size.width).max(0.0);
            let flex = [mask & 1 != 0, mask & 2 != 0, mask & 4 != 0];
            let vals = [f.origin.x.max(0.0), f.size.width.max(0.0), right];
            let total: f64 = (0..3).filter(|&i| flex[i]).map(|i| vals[i]).sum();
            let cnt = flex.iter().filter(|&&b| b).count() as f64;
            if cnt > 0.0 {
                let d0 = if flex[0] { if total > 0.0 { dx * vals[0] / total } else { dx / cnt } } else { 0.0 };
                let d1 = if flex[1] { if total > 0.0 { dx * vals[1] / total } else { dx / cnt } } else { 0.0 };
                f.origin.x += d0;
                f.size.width = (f.size.width + d1).max(0.0);
            }
        }
        if dy != 0.0 {
            let top = (old_h - f.origin.y - f.size.height).max(0.0);
            let flex = [mask & 8 != 0, mask & 16 != 0, mask & 32 != 0];
            let vals = [f.origin.y.max(0.0), f.size.height.max(0.0), top];
            let total: f64 = (0..3).filter(|&i| flex[i]).map(|i| vals[i]).sum();
            let cnt = flex.iter().filter(|&&b| b).count() as f64;
            if cnt > 0.0 {
                let d0 = if flex[0] { if total > 0.0 { dy * vals[0] / total } else { dy / cnt } } else { 0.0 };
                let d1 = if flex[1] { if total > 0.0 { dy * vals[1] / total } else { dy / cnt } } else { 0.0 };
                f.origin.y += d0;
                f.size.height = (f.size.height + d1).max(0.0);
            }
        }
        unsafe { set_frame(k, 0, f) };
    }
}

unsafe extern "C" fn set_frame(this: u64, _: u64, f: CGRect) {
    let old = get(this).map(|l| (l.bounds.size.width, l.bounds.size.height));
    with_mut(this, |l| {
        let ax = l.anchor.x;
        let ay = l.anchor.y;
        l.bounds.size = f.size;
        l.position.x = f.origin.x + ax * f.size.width;
        l.position.y = f.origin.y + ay * f.size.height;
    });
    if let Some((ow, oh)) = old {
        resize_sublayers(this, ow, oh, f.size.width, f.size.height);
    }
}
unsafe extern "C" fn get_frame(this: u64, _: u64) -> CGRect {
    get(this).map(|l| l.frame()).unwrap_or(CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 0.0, height: 0.0 } })
}
unsafe extern "C" fn set_bounds(this: u64, _: u64, b: CGRect) {
    let old = get(this).map(|l| (l.bounds.size.width, l.bounds.size.height));
    with_mut(this, |l| l.bounds = b);
    if let Some((ow, oh)) = old {
        resize_sublayers(this, ow, oh, b.size.width, b.size.height);
    }
}
unsafe extern "C" fn get_bounds(this: u64, _: u64) -> CGRect {
    get(this).map(|l| l.bounds).unwrap_or(CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 0.0, height: 0.0 } })
}
unsafe extern "C" fn set_pos(this: u64, _: u64, p: CGPoint) {
    with_mut(this, |l| l.position = p);
}
unsafe extern "C" fn get_pos(this: u64, _: u64) -> CGPoint {
    get(this).map(|l| l.position).unwrap_or(CGPoint { x: 0.0, y: 0.0 })
}
unsafe extern "C" fn set_anchor(this: u64, _: u64, p: CGPoint) {
    with_mut(this, |l| l.anchor = p);
}
unsafe extern "C" fn get_anchor(this: u64, _: u64) -> CGPoint {
    get(this).map(|l| l.anchor).unwrap_or(CGPoint { x: 0.5, y: 0.5 })
}
unsafe extern "C" fn set_xform(this: u64, _: u64, t: CATransform3D) {
    with_mut(this, |l| l.transform = t);
}
unsafe extern "C" fn get_xform(this: u64, _: u64) -> CATransform3D {
    get(this).map(|l| l.transform).unwrap_or_else(CATransform3D::identity)
}
unsafe extern "C" fn set_opacity(this: u64, _: u64, v: f32) {
    let v = v as f64;
    let old = get(this).map(|l| l.opacity).unwrap_or(1.0);
    if !actions_disabled() && (old - v).abs() > 1e-6 {
        note_anim(this, "opacity", old, v);
    }
    with_mut(this, |l| l.opacity = v);
}
unsafe extern "C" fn get_opacity(this: u64, _: u64) -> f32 {
    get(this).map(|l| l.opacity).unwrap_or(1.0) as f32
}
unsafe extern "C" fn set_z(this: u64, _: u64, v: f64) {
    let old = get(this).map(|l| l.z).unwrap_or(0.0);
    if !actions_disabled() { note_anim(this, "zPosition", old, v); }
    with_mut(this, |l| l.z = v);
}
unsafe extern "C" fn get_z(this: u64, _: u64) -> f64 { get(this).map(|l| l.z).unwrap_or(0.0) }
unsafe extern "C" fn set_hidden(this: u64, _: u64, v: u8) { with_mut(this, |l| l.hidden = v != 0); }
unsafe extern "C" fn get_hidden(this: u64, _: u64) -> u8 { u8::from(get(this).map(|l| l.hidden).unwrap_or(false)) }
unsafe extern "C" fn set_masks(this: u64, _: u64, v: u8) { with_mut(this, |l| l.masks = v != 0); }
unsafe extern "C" fn get_masks(this: u64, _: u64) -> u8 { u8::from(get(this).map(|l| l.masks).unwrap_or(false)) }
unsafe extern "C" fn set_corner(this: u64, _: u64, v: f64) {
    let old = get(this).map(|l| l.corner).unwrap_or(0.0);
    if !actions_disabled() { note_anim(this, "cornerRadius", old, v); }
    with_mut(this, |l| l.corner = v);
}
unsafe extern "C" fn get_corner(this: u64, _: u64) -> f64 { get(this).map(|l| l.corner).unwrap_or(0.0) }
unsafe extern "C" fn set_bw(this: u64, _: u64, v: f64) { with_mut(this, |l| l.border_w = v); }
unsafe extern "C" fn get_bw(this: u64, _: u64) -> f64 { get(this).map(|l| l.border_w).unwrap_or(0.0) }
unsafe extern "C" fn set_bcolor(this: u64, _: u64, c: u64) {
    let rgba = rgba_of(c as *mut std::ffi::c_void);
    with_mut(this, |l| l.border = rgba);
}
unsafe extern "C" fn set_bg(this: u64, _: u64, c: u64) {
    let rgba = rgba_of(c as *mut std::ffi::c_void);
    with_mut(this, |l| l.bg = rgba);
}
unsafe extern "C" fn get_bg(_: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn set_contents(this: u64, _: u64, c: u64) {
    let old = get(this).map(|l| l.contents).unwrap_or(0);
    if old != c {
        if c != 0 {
            // Use CF retain/release because CALayer.contents is usually an IOSurfaceRef
            // or CGImageRef (CoreFoundation objects), and cf::retain/release also
            // delegates pure ObjC objects to objc::retain_object/release_object.
            crate::frameworks::corefoundation::cf::retain(c as _);
        }
        with_mut(this, |l| l.contents = c);
        if old != 0 {
            crate::frameworks::corefoundation::cf::release(old as _);
        }
    }
    if c != 0 {
        if std::env::var_os("OBUNTU_MAC_CA").is_some() {
            let surf = crate::frameworks::iokit::bytes_of(c as _).map(|s| format!("IOSurface({}x{})", s.width, s.height));
            eprintln!("CALayer({this:#x}) setContents:{c:#x} pid={} surf={surf:?}", std::process::id());
        }
        if !super::anim::in_transaction()
            && !super::anim::has_seen_transaction_commit()
            && !CA_CTXS.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
        {
            flush_ca_contexts();
        }
        crate::frameworks::appkit::invalidate_all_visible();
    }
}
unsafe extern "C" fn set_contents_changed(this: u64, _: u64) {
    let contents = with_mut(this, |l| {
        l.drawable_gen = l.drawable_gen.wrapping_add(1);
        l.contents
    })
    .unwrap_or(0);
    if contents != 0 {
        crate::frameworks::iokit::bump_surface_seed(contents as _);
    }
    if !super::anim::in_transaction() && !CA_CTXS.lock().unwrap_or_else(|e| e.into_inner()).is_empty() {
        flush_ca_contexts();
    }
    crate::frameworks::appkit::invalidate_all_visible();
}
unsafe extern "C" fn set_contents_changed1(this: u64, sel: u64, _r: CGRect) {
    set_contents_changed(this, sel);
}
unsafe extern "C" fn get_contents(this: u64, _: u64) -> u64 { get(this).map(|l| l.contents).unwrap_or(0) }
unsafe extern "C" fn set_scale(this: u64, _: u64, v: f64) { with_mut(this, |l| l.scale = if v == 0.0 { 1.0 } else { v }); }
unsafe extern "C" fn get_scale(this: u64, _: u64) -> f64 { get(this).map(|l| l.scale).unwrap_or(1.0) }
unsafe extern "C" fn set_grav(this: u64, _: u64, s: u64) {
    let t = crate::frameworks::corefoundation::cf::bridge::str_text(s as _).unwrap_or_else(|| "resize".into());
    with_mut(this, |l| l.gravity = t);
}
unsafe extern "C" fn get_grav(this: u64, _: u64) -> u64 {
    let t = get(this).map(|l| l.gravity).unwrap_or_else(|| "resize".into());
    objc::push_autorelease(crate::frameworks::corefoundation::cf::bridge::str_new(&t, false) as u64)
}
unsafe extern "C" fn add_sub(this: u64, _: u64, sub: u64) {
    if sub == 0 || sub == this { return; }
    detach(sub);
    with_mut(this, |l| l.kids.push(sub));
    with_mut(sub, |l| l.parent = this);
    unsafe { objc::msg_send(sub, "retain", &[]) };
}
unsafe extern "C" fn insert_sub(this: u64, _: u64, sub: u64, index: u64) {
    if sub == 0 || sub == this { return; }
    detach(sub);
    with_mut(this, |l| {
        let i = (index as usize).min(l.kids.len());
        l.kids.insert(i, sub);
    });
    with_mut(sub, |l| l.parent = this);
    unsafe { objc::msg_send(sub, "retain", &[]) };
}
unsafe extern "C" fn set_subs(this: u64, _: u64, arr: u64) {
    let vals = crate::frameworks::corefoundation::cf::bridge::arr_values(arr as _);
    let old = get(this).map(|l| l.kids.clone()).unwrap_or_default();
    for k in &old { detach(*k); }
    for v in &vals {
        let id = *v as u64;
        with_mut(this, |l| l.kids.push(id));
        with_mut(id, |l| l.parent = this);
        unsafe { objc::msg_send(id, "retain", &[]) };
    }
}
unsafe extern "C" fn get_subs(this: u64, _: u64) -> u64 {
    let kids = get(this).map(|l| l.kids).unwrap_or_default();
    let refs: Vec<*const std::ffi::c_void> = kids.iter().map(|k| *k as *const std::ffi::c_void).collect();
    objc::push_autorelease(crate::frameworks::corefoundation::cf::bridge::arr_new(&refs, false) as u64)
}
unsafe extern "C" fn get_super(this: u64, _: u64) -> u64 { get(this).map(|l| l.parent).unwrap_or(0) }
unsafe extern "C" fn remove_super(this: u64, _: u64) { detach(this); }
fn detach(id: u64) {
    let parent = get(id).map(|l| l.parent).unwrap_or(0);
    if parent != 0 {
        with_mut(parent, |l| l.kids.retain(|k| *k != id));
        with_mut(id, |l| l.parent = 0);
        unsafe { objc::msg_send(id, "release", &[]) };
    }
}
unsafe extern "C" fn set_name(this: u64, _: u64, s: u64) {
    let t = crate::frameworks::corefoundation::cf::bridge::str_text(s as _).unwrap_or_default();
    with_mut(this, |l| l.name = t);
}
unsafe extern "C" fn get_name(this: u64, _: u64) -> u64 {
    let t = get(this).map(|l| l.name).unwrap_or_default();
    objc::push_autorelease(crate::frameworks::corefoundation::cf::bridge::str_new(&t, false) as u64)
}

unsafe extern "C" fn set_fill(this: u64, _: u64, c: u64) {
    let rgba = rgba_of(c as _);
    with_mut(this, |l| l.fill = rgba);
}
unsafe extern "C" fn set_stroke(this: u64, _: u64, c: u64) {
    let rgba = rgba_of(c as _);
    with_mut(this, |l| l.stroke = rgba);
}
unsafe extern "C" fn set_line(this: u64, _: u64, v: f64) { with_mut(this, |l| l.line_w = v); }
unsafe extern "C" fn set_path(this: u64, _: u64, p: u64) {
    PATHS.lock().unwrap_or_else(|e| e.into_inner()).push((this, p));
}
unsafe extern "C" fn set_colors(this: u64, _: u64, arr: u64) {
    let vals = crate::frameworks::corefoundation::cf::bridge::arr_values(arr as _);
    let colors: Vec<[f64; 4]> = vals.iter().map(|v| rgba_of(*v)).collect();
    with_mut(this, |l| l.colors = colors);
}
unsafe extern "C" fn set_locs(this: u64, _: u64, arr: u64) {
    let vals = crate::frameworks::corefoundation::cf::bridge::arr_values(arr as _);
    let locs: Vec<f64> = vals.iter().filter_map(|v| crate::frameworks::corefoundation::cf::bridge::num_as_f64(*v)).collect();
    with_mut(this, |l| l.locations = locs);
}
unsafe extern "C" fn set_g0(this: u64, _: u64, p: CGPoint) {
    let mut g = GSTART.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(e) = g.iter_mut().find(|(i, _, _)| *i == this) { e.1 = p; } else { g.push((this, p, CGPoint { x: 0.5, y: 1.0 })); }
}
unsafe extern "C" fn get_g0(this: u64, _: u64) -> CGPoint { gradient_points(this).0 }
unsafe extern "C" fn set_g1(this: u64, _: u64, p: CGPoint) {
    let mut g = GSTART.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(e) = g.iter_mut().find(|(i, _, _)| *i == this) { e.2 = p; } else { g.push((this, CGPoint { x: 0.5, y: 0.0 }, p)); }
}
unsafe extern "C" fn get_g1(this: u64, _: u64) -> CGPoint { gradient_points(this).1 }
pub fn gradient_points(id: u64) -> (CGPoint, CGPoint) {
    GSTART.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(i, _, _)| *i == id).map(|(_, a, b)| (*a, *b)).unwrap_or((CGPoint { x: 0.5, y: 0.0 }, CGPoint { x: 0.5, y: 1.0 }))
}

fn register_constraints() {
    let c = objc::define_class("CAConstraint", 0, 0);
    add(c, "constraintWithAttribute:relativeTo:attribute:scale:offset:", constraint_new as *const (), "@@:i@idd", true);
    add(c, "constraintWithAttribute:relativeTo:attribute:offset:", constraint_new_off as *const (), "@@:i@id", true);
    add(c, "constraintWithAttribute:relativeTo:attribute:", constraint_new_basic as *const (), "@@:i@i", true);
    add(c, "initWithAttribute:relativeTo:attribute:scale:offset:", init_keep as *const (), "@@:i@idd", false);
    let mgr = objc::define_class("CAConstraintLayoutManager", 0, 0);
    add(mgr, "layoutManager", layout_mgr_shared as *const (), "@@:", true);
    add(mgr, "layoutSublayersOfLayer:", noop1 as *const (), "v@:@", false);
}
unsafe extern "C" fn constraint_new(cls: u64, _: u64, _: i32, _: u64, _: i32, _: f64, _: f64) -> u64 {
    objc::push_autorelease(objc::msg_send(cls, "alloc", &[]))
}
unsafe extern "C" fn constraint_new_off(cls: u64, _: u64, _: i32, _: u64, _: i32, _: f64) -> u64 {
    objc::push_autorelease(objc::msg_send(cls, "alloc", &[]))
}
unsafe extern "C" fn constraint_new_basic(cls: u64, _: u64, _: i32, _: u64, _: i32) -> u64 {
    objc::push_autorelease(objc::msg_send(cls, "alloc", &[]))
}
unsafe extern "C" fn layout_mgr_shared(cls: u64, _: u64) -> u64 {
    static SHARED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let cur = SHARED.load(std::sync::atomic::Ordering::Relaxed);
    if cur != 0 { return cur; }
    let inst = objc::msg_send(cls, "alloc", &[]);
    SHARED.store(inst, std::sync::atomic::Ordering::Relaxed);
    inst
}
unsafe extern "C" fn set_string(this: u64, _: u64, s: u64) {
    let t = crate::frameworks::corefoundation::cf::bridge::str_text(s as _).unwrap_or_default();
    with_mut(this, |l| l.text = t);
}
unsafe extern "C" fn set_font(this: u64, _: u64, v: f64) { with_mut(this, |l| l.font_size = v); }
unsafe extern "C" fn set_fg(this: u64, _: u64, c: u64) {
    let rgba = rgba_of(c as _);
    with_mut(this, |l| l.fg = rgba);
}
unsafe extern "C" fn set_dev(this: u64, _: u64, d: u64) { with_mut(this, |l| l.device = d); }
unsafe extern "C" fn get_dev(this: u64, _: u64) -> u64 {
    let d = get(this).map(|l| l.device).unwrap_or(0);
    if d != 0 { d } else { crate::frameworks::metal::system_device() }
}
unsafe extern "C" fn get_pref_dev(_: u64, _: u64) -> u64 { crate::frameworks::metal::system_device() }
unsafe extern "C" fn ret_no(_: u64, _: u64) -> u8 { 0 }
unsafe extern "C" fn ret_yes(_: u64, _: u64) -> u8 { 1 }
unsafe extern "C" fn ret_three(_: u64, _: u64) -> u64 { 3 }
unsafe extern "C" fn ret_zero(_: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn set_pf(this: u64, _: u64, v: u64) { with_mut(this, |l| l.pixelformat = v); }
unsafe extern "C" fn get_pf(this: u64, _: u64) -> u64 {
    let f = get(this).map(|l| l.pixelformat).unwrap_or(0);
    if f == 0 { 80 } else { f }
}
unsafe extern "C" fn set_ds(this: u64, _: u64, s: CGSize) { with_mut(this, |l| { l.drawable_w = s.width; l.drawable_h = s.height; }); }
unsafe extern "C" fn get_ds(this: u64, _: u64) -> CGSize {
    get(this).map(|l| CGSize { width: l.drawable_w, height: l.drawable_h }).unwrap_or(CGSize { width: 0.0, height: 0.0 })
}
unsafe extern "C" fn next_drawable(this: u64, _: u64) -> u64 {
    let (w, h, pf, dev) = get(this).map(|l| {
        let w = if l.drawable_w > 0.0 { l.drawable_w } else { l.bounds.size.width.max(1.0) };
        let h = if l.drawable_h > 0.0 { l.drawable_h } else { l.bounds.size.height.max(1.0) };
        let pf = if l.pixelformat == 0 { 80 } else { l.pixelformat };
        (w.max(1.0) as u32, h.max(1.0) as u32, pf, l.device)
    }).unwrap_or((1, 1, 80, 0));
    let fourcc = if matches!(pf, 70 | 71) { 0x52474241 } else { 0x42475241 };
    let surf = crate::frameworks::iokit::create_surface(w as usize, h as usize, 4, (w as usize) * 4, fourcc);
    let tex = crate::frameworks::metal::obj::make_tex_iosurface(w, h, pf, surf as u64);
    crate::frameworks::corefoundation::cf::release(surf);
    if tex == 0 {
        return 0;
    }
    let id = unsafe { objc::msg_send(objc::class_by_name("CAMetalDrawable"), "new", &[]) };
    let evicted: Vec<u64> = {
        let mut ds = DRAWABLES.lock().unwrap_or_else(|e| e.into_inner());
        // An older drawable that was at this address.
        let mut drop_texs: Vec<u64> = ds.iter().filter(|(i, _, _)| *i == id).map(|(_, _, t)| *t).collect();
        ds.retain(|(i, _, _)| *i != id);
        ds.push((id, this, tex));
        // Keep at most 4 in-flight drawables per layer so Vulkan images and
        // IOSurfaces are released promptly instead of leaking gigabytes of RAM.
        let mut count = ds.iter().filter(|(_, l, _)| *l == this).count();
        while count > 4 {
            if let Some(pos) = ds.iter().position(|(_, l, _)| *l == this) {
                let (_, _, old_tex) = ds.remove(pos);
                drop_texs.push(old_tex);
                count -= 1;
            } else {
                break;
            }
        }
        drop_texs
    };
    evicted.into_iter().for_each(drop_frame);
    with_mut(this, |l| { l.drawable = id; l.device = if l.device == 0 { dev } else { l.device }; });
    objc::push_autorelease(id)
}

static DRAWABLES: Mutex<Vec<(u64, u64, u64)>> = Mutex::new(Vec::new());

pub fn drawable_texture(id: u64) -> Option<u64> {
    DRAWABLES.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(i, _, _)| *i == id).map(|(_, _, t)| *t)
}

unsafe extern "C" fn metal_link_init(this: u64, _: u64, _dev: u64) -> u64 { this }

pub fn contents_rgba(id: u64) -> Option<(u32, u32, Vec<u8>)> {
    let l = get(id)?;
    if l.contents != 0 {
        crate::frameworks::metal::obj::ensure_iosurface_synced(l.contents);
        if let Some(im) = image::image_body(l.contents as _) {
            return Some((im.w, im.h, im.rgba.clone()));
        }
        if let Some(s) = crate::frameworks::iokit::bytes_of(l.contents as _) {
            let mut px = vec![0u8; s.width * s.height * 4];
            if !s.ptr.is_null() {
                let is_bgra = s.format == 0x42475241; // 'BGRA'
                for y in 0..s.height {
                    let n = (s.width * 4).min(s.bpr);
                    let dst_row = &mut px[y * s.width * 4..y * s.width * 4 + n];
                    unsafe { std::ptr::copy_nonoverlapping(s.ptr.add(y * s.bpr), dst_row.as_mut_ptr(), n) };
                    if is_bgra {
                        for chunk in dst_row.chunks_exact_mut(4) {
                            chunk.swap(0, 2);
                        }
                    }
                }
            }
            return Some((s.width as u32, s.height as u32, px));
        }
    }
    if l.drawable != 0 {
        if let Some(tex) = drawable_texture(l.drawable) {
            return crate::frameworks::metal::obj::texture_rgba(tex);
        }
    }
    None
}

pub fn lookup(n: &str) -> Option<u64> {
    Some(match n {
        "CATransform3DIdentity" => identity_addr(),
        "CATransform3DMakeTranslation" => CATransform3DMakeTranslation as u64,
        "CATransform3DMakeScale" => CATransform3DMakeScale as u64,
        "CATransform3DMakeRotation" => CATransform3DMakeRotation as u64,
        "CATransform3DTranslate" => CATransform3DTranslate as u64,
        "CATransform3DScale" => CATransform3DScale as u64,
        "CATransform3DRotate" => CATransform3DRotate as u64,
        "CATransform3DConcat" => CATransform3DConcat as u64,
        "CATransform3DIsIdentity" => CATransform3DIsIdentity as u64,
        "CATransform3DEqualToTransform" => CATransform3DEqualToTransform as u64,
        "CATransform3DMakeAffineTransform" => CATransform3DMakeAffineTransform as u64,
        "CATransform3DGetAffineTransform" => CATransform3DGetAffineTransform as u64,
        "kCAGradientLayerAxial" => cell("axial"),
        "kCAGradientLayerRadial" => cell("radial"),
        "kCAGradientLayerConic" => cell("conic"),
        "kCAGravityResize" => cell("resize"),
        "kCAGravityResizeAspect" => cell("resizeAspect"),
        "kCAGravityResizeAspectFill" => cell("resizeAspectFill"),
        "kCAGravityCenter" => cell("center"),
        "kCAGravityTop" => cell("top"),
        "kCAGravityBottom" => cell("bottom"),
        "kCAGravityLeft" => cell("left"),
        "kCAGravityRight" => cell("right"),
        "kCAGravityTopLeft" => cell("topLeft"),
        "kCAGravityTopRight" => cell("topRight"),
        "kCAGravityBottomLeft" => cell("bottomLeft"),
        "kCAGravityBottomRight" => cell("bottomRight"),
        "kCAFilterLinear" => cell("linear"),
        "kCAFilterNearest" => cell("nearest"),
        "kCATransactionDisableActions" => cell("kCATransactionDisableActions"),
        "CADynamicRangeStandard" => cell("CADynamicRangeStandard"),
        "CADynamicRangeHigh" => cell("CADynamicRangeHigh"),
        "kCAContextCGSConnection" => cell("kCAContextCGSConnection"),
        "kCAContextDisplayName" => cell("kCAContextDisplayName"),
        "kCAContextIgnoresHitTest" => cell("kCAContextIgnoresHitTest"),
        "kCAContextClientPortNumber" => cell("kCAContextClientPortNumber"),
        "kCAContextEnablePixelFormat" => cell("kCAContextEnablePixelFormat"),
        "kCAContextCIFilterBehavior" => cell("kCAContextCIFilterBehavior"),
        _ => return None,
    })
}

fn identity_addr() -> u64 {
    static I: std::sync::OnceLock<CATransform3D> = std::sync::OnceLock::new();
    I.get_or_init(CATransform3D::identity) as *const CATransform3D as u64
}
fn cell(text: &'static str) -> u64 {
    use std::sync::atomic::AtomicU64;
    static MAP: Mutex<Vec<(&'static str, u64)>> = Mutex::new(Vec::new());
    let mut g = MAP.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, a)) = g.iter().find(|(s, _)| *s == text) { return *a; }
    let cell: &'static AtomicU64 = Box::leak(Box::new(AtomicU64::new(crate::frameworks::corefoundation::cf::bridge::str_immortal(text) as u64)));
    let addr = cell as *const AtomicU64 as u64;
    g.push((text, addr));
    addr
}

unsafe extern "C" fn CATransform3DMakeTranslation(x: f64, y: f64, z: f64) -> CATransform3D {
    let mut t = CATransform3D::identity();
    t.m41 = x;
    t.m42 = y;
    t.m43 = z;
    t
}
unsafe extern "C" fn CATransform3DMakeScale(x: f64, y: f64, z: f64) -> CATransform3D {
    let mut t = CATransform3D::identity();
    t.m11 = x;
    t.m22 = y;
    t.m33 = z;
    t
}
unsafe extern "C" fn CATransform3DMakeRotation(angle: f64, x: f64, y: f64, z: f64) -> CATransform3D {
    let len = (x * x + y * y + z * z).sqrt();
    if len == 0.0 {
        return CATransform3D::identity();
    }
    let (ux, uy, uz) = (x / len, y / len, z / len);
    let (s, c) = angle.sin_cos();
    let ic = 1.0 - c;
    CATransform3D {
        m11: c + ux * ux * ic,      m12: ux * uy * ic + uz * s, m13: ux * uz * ic - uy * s, m14: 0.0,
        m21: uy * ux * ic - uz * s, m22: c + uy * uy * ic,      m23: uy * uz * ic + ux * s, m24: 0.0,
        m31: uz * ux * ic + uy * s, m32: uz * uy * ic - ux * s, m33: c + uz * uz * ic,      m34: 0.0,
        m41: 0.0,                   m42: 0.0,                   m43: 0.0,                   m44: 1.0,
    }
}
fn mul3d(a: &CATransform3D, b: &CATransform3D) -> CATransform3D {
    let av = [
        [a.m11, a.m12, a.m13, a.m14],
        [a.m21, a.m22, a.m23, a.m24],
        [a.m31, a.m32, a.m33, a.m34],
        [a.m41, a.m42, a.m43, a.m44],
    ];
    let bv = [
        [b.m11, b.m12, b.m13, b.m14],
        [b.m21, b.m22, b.m23, b.m24],
        [b.m31, b.m32, b.m33, b.m34],
        [b.m41, b.m42, b.m43, b.m44],
    ];
    let mut r = [[0.0f64; 4]; 4];
    for i in 0..4 {
        for j in 0..4 {
            r[i][j] = av[i][0] * bv[0][j] + av[i][1] * bv[1][j] + av[i][2] * bv[2][j] + av[i][3] * bv[3][j];
        }
    }
    CATransform3D {
        m11: r[0][0], m12: r[0][1], m13: r[0][2], m14: r[0][3],
        m21: r[1][0], m22: r[1][1], m23: r[1][2], m24: r[1][3],
        m31: r[2][0], m32: r[2][1], m33: r[2][2], m34: r[2][3],
        m41: r[3][0], m42: r[3][1], m43: r[3][2], m44: r[3][3],
    }
}
unsafe extern "C" fn CATransform3DConcat(a: CATransform3D, b: CATransform3D) -> CATransform3D {
    mul3d(&a, &b)
}
unsafe extern "C" fn CATransform3DTranslate(t: CATransform3D, tx: f64, ty: f64, tz: f64) -> CATransform3D {
    mul3d(&CATransform3DMakeTranslation(tx, ty, tz), &t)
}
unsafe extern "C" fn CATransform3DScale(t: CATransform3D, sx: f64, sy: f64, sz: f64) -> CATransform3D {
    mul3d(&CATransform3DMakeScale(sx, sy, sz), &t)
}
unsafe extern "C" fn CATransform3DRotate(t: CATransform3D, angle: f64, x: f64, y: f64, z: f64) -> CATransform3D {
    mul3d(&CATransform3DMakeRotation(angle, x, y, z), &t)
}
unsafe extern "C" fn CATransform3DEqualToTransform(a: CATransform3D, b: CATransform3D) -> u8 {
    let eq = a.m11 == b.m11 && a.m12 == b.m12 && a.m13 == b.m13 && a.m14 == b.m14
        && a.m21 == b.m21 && a.m22 == b.m22 && a.m23 == b.m23 && a.m24 == b.m24
        && a.m31 == b.m31 && a.m32 == b.m32 && a.m33 == b.m33 && a.m34 == b.m34
        && a.m41 == b.m41 && a.m42 == b.m42 && a.m43 == b.m43 && a.m44 == b.m44;
    u8::from(eq)
}
unsafe extern "C" fn CATransform3DIsIdentity(t: CATransform3D) -> u8 {
    CATransform3DEqualToTransform(t, CATransform3D::identity())
}
unsafe extern "C" fn CATransform3DMakeAffineTransform(m: crate::frameworks::coregraphics::cg::geom::CGAffineTransform) -> CATransform3D {
    let mut t = CATransform3D::identity();
    t.m11 = m.a;
    t.m12 = m.b;
    t.m21 = m.c;
    t.m22 = m.d;
    t.m41 = m.tx;
    t.m42 = m.ty;
    t
}
unsafe extern "C" fn CATransform3DGetAffineTransform(t: CATransform3D) -> crate::frameworks::coregraphics::cg::geom::CGAffineTransform {
    crate::frameworks::coregraphics::cg::geom::CGAffineTransform {
        a: t.m11,
        b: t.m12,
        c: t.m21,
        d: t.m22,
        tx: t.m41,
        ty: t.m42,
    }
}

pub fn register_drawable_class() {
    let c = objc::define_class("CAMetalDrawable", 0, 0);
    add(c, "texture", drawable_tex as *const (), "@@:", false);
    add(c, "layer", drawable_layer as *const (), "@@:", false);
    add(c, "present", drawable_present as *const (), "v@:", false);
    add(c, "presentAtTime:", drawable_present_t as *const (), "v@:d", false);
    add(c, "presentAfterMinimumDuration:", drawable_present_t as *const (), "v@:d", false);
    add(c, "drawableID", drawable_id as *const (), "Q@:", false);
}
unsafe extern "C" fn drawable_present(this: u64, _: u64) {
    if let Some(tex) = drawable_texture(this) {
        crate::frameworks::metal::obj::sync_texture_to_iosurface(tex);
    }
    if let Some(layer) = DRAWABLES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(i, _, _)| *i == this)
        .map(|(_, l, _)| *l)
    {
        with_mut(layer, |l| {
            l.drawable = this;
            l.drawable_gen = l.drawable_gen.wrapping_add(1);
        });
    }
    notify_local_layer_update();
    flush_ca_contexts();
}
unsafe extern "C" fn drawable_present_t(this: u64, sel: u64, _t: f64) {
    drawable_present(this, sel);
}
unsafe extern "C" fn drawable_tex(this: u64, _: u64) -> u64 { drawable_texture(this).unwrap_or(0) }
unsafe extern "C" fn drawable_layer(this: u64, _: u64) -> u64 {
    DRAWABLES.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(i, _, _)| *i == this).map(|(_, l, _)| *l).unwrap_or(0)
}
unsafe extern "C" fn drawable_id(this: u64, _: u64) -> u64 { this }

#[cfg(test)]
mod lifetime_tests {
    use super::*;

    #[test]
    fn a_new_layer_never_starts_with_the_state_of_one_that_has_gone() {
        super::super::ensure();
        let new = |name: &str| unsafe { objc::msg_send(objc::class_by_name(name), "new", &[]) };
        let before = guard().len();
        let mut reused = 0;
        for _ in 0..200 {
            let a = new("CALayer");
            with_mut(a, |l| { l.hidden = true; l.opacity = 0.0; });
            objc::release_object(a);
            assert!(get(a).is_none());
            let b = new("CALayerHost");
            reused += usize::from(a == b);
            let l = get(b).expect("state");
            assert!(l.kind == Kind::Host && !l.hidden && l.opacity == 1.0);
            objc::release_object(b);
        }
        assert!(reused > 0, "the allocator is expected to hand the address out again");
        assert_eq!(guard().len(), before);
    }

    #[test]
    fn a_layer_lets_go_of_its_sublayers_and_contents() {
        super::super::ensure();
        let new = || unsafe { objc::msg_send(objc::class_by_name("CALayer"), "new", &[]) };
        let (top, kept, dropped) = (new(), new(), new());
        unsafe {
            add_sub(top, 0, kept);
            add_sub(top, 0, dropped);
            objc::release_object(dropped);
            let s = crate::frameworks::iokit::create_surface(4, 4, 4, 16, 0x42475241);
            set_contents(top, 0, s as u64);
            let count = || crate::frameworks::corefoundation::cf::retain_count(s);
            assert_eq!(count(), 2);
            objc::release_object(top);
            assert_eq!(count(), 1);
            crate::frameworks::corefoundation::cf::release(s);
        }
        assert!(get(top).is_none() && get(dropped).is_none());
        assert_eq!(get(kept).map(|l| l.parent), Some(0));
        objc::release_object(kept);
        assert!(get(kept).is_none());
    }
}
