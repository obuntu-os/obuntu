//! Comprehensive unit tests for QuartzCore 3D transforms, CoreAnimation physics/timing,
//! ObjC layer/animation hierarchy, CoreVideo (`CVDisplayLink`, `CVPixelBuffer`, `CADisplayLink`),
//! and CoreGraphics paths/CTM/color spaces/displays.

use crate::ca_animation::{
    AnimValue, CABasicAnimation, CACurrentMediaTime, CAKeyframeAnimation, CAMediaTimingFunction,
    CASpringAnimation, CATransaction,
};
use crate::ca_layers::{
    animation_state_snapshot, composite_objc_layer, init_quartzcore_classes, layer_state_snapshot,
    timing_function_snapshot, ObjCAnimKind,
};
use crate::ca_transform::{
    CATransform3D, CATransform3DConcat, CATransform3DEqualToTransform,
    CATransform3DGetAffineTransform, CATransform3DIdentity, CATransform3DInvert,
    CATransform3DIsAffine, CATransform3DIsIdentity, CATransform3DMakeAffineTransform,
    CATransform3DMakeRotation, CATransform3DMakeScale, CATransform3DMakeTranslation,
    CATransform3DRotate, CATransform3DScale, CATransform3DTranslate,
};
use crate::cg_path::{
    cg_associate_mouse_and_mouse_cursor_position, cg_color_space_create_device_gray,
    cg_color_space_create_with_name, cg_color_space_get_number_of_components,
    cg_context_add_path, cg_context_concat_ctm, cg_context_get_ctm, cg_context_rotate_ctm,
    cg_display_create_uuid_from_display_id, cg_display_move_cursor_to_point,
    cg_display_unit_number, cg_path_add_curve_to_point,
    cg_path_add_ellipse_in_rect, cg_path_add_line_to_point, cg_path_add_rect,
    cg_path_close_subpath, cg_path_create_mutable, cg_path_get_bounding_box,
    cg_path_move_to_point, cg_path_release, current_cursor_position, is_mouse_cursor_associated,
    CGDisplayUUID,
};
use crate::cv_display::{
    cadisplaylink_fire_frame, init_cadisplaylink_class, CVDisplayLinkCreateWithActiveCGDisplays,
    CVDisplayLinkIsRunning, CVDisplayLinkRelease, CVDisplayLinkSetOutputCallback,
    CVDisplayLinkStart, CVDisplayLinkStop, CVPixelBufferCreate, CVPixelBufferGetBaseAddress,
    CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight, CVPixelBufferGetIOSurface,
    CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress, CVPixelBufferRelease,
    CVPixelBufferUnlockBaseAddress, CVReturn, CVTimeStamp, K_CV_RETURN_SUCCESS,
};
use crate::{
    cg_bitmap_context_create, cg_color_create_generic_rgb, cg_color_release,
    cg_color_space_release, cg_context_fill_path, cg_context_release, cg_context_restore_gstate,
    cg_context_save_gstate, cg_context_set_rgb_fill_color, cg_display_bounds,
    cg_display_pixels_high, cg_display_pixels_wide, register_symbols, CGAffineTransform, CGContext,
    CGPoint, CGRect,
};
use obuntu_abi_objc::runtime::{
    class_addMethod, objc_alloc_init, objc_allocateClassPair, objc_msgSend,
    objc_opt_isKindOfClass, objc_registerClassPair, objc_release,
};
use obuntu_abi_objc::selector::intern_sel;
use std::collections::HashMap;
use std::f64::consts::{FRAC_PI_2, FRAC_PI_4};
use std::ffi::{c_char, c_void, CString};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

/// The string object an app reads for a constant.
fn named_space(symbol: &str) -> *const c_void {
    let mut syms = std::collections::HashMap::new();
    crate::cg_path::register_symbols(&mut syms);
    unsafe { *(syms[symbol] as *const *const c_void) }
}

#[test]
fn catransform3d_concat_invert_rotation_perspective_and_affine_roundtrip() {
    assert_eq!(std::mem::size_of::<CATransform3D>(), 16 * std::mem::size_of::<f64>());
    assert!(CATransform3DIsIdentity(CATransform3DIdentity));
    assert!(CATransform3DEqualToTransform(CATransform3DIdentity, CATransform3D::IDENTITY));

    // Build a full 3D transform with translation, non-uniform scale, arbitrary-axis rotation, and perspective.
    let mut t = CATransform3DMakeTranslation(12.0, -7.5, 4.0);
    t = CATransform3DScale(t, 2.0, 0.5, 1.5);
    t = CATransform3DRotate(t, FRAC_PI_4, 1.0, 2.0, 3.0);
    t.m34 = -1.0 / 500.0; // standard CoreAnimation perspective

    assert!(!CATransform3DIsIdentity(t));
    assert!(!CATransform3DIsAffine(t));

    let inv = CATransform3DInvert(t);
    let prod_r = CATransform3DConcat(t, inv);
    let prod_l = CATransform3DConcat(inv, t);
    assert!(prod_r.approx_eq(&CATransform3DIdentity, 1e-10), "t * inv(t) != I: {prod_r:?}");
    assert!(prod_l.approx_eq(&CATransform3DIdentity, 1e-10), "inv(t) * t != I: {prod_l:?}");

    // Verify point roundtrip through t and inv
    let (px, py, pz) = t.transform_point3(10.0, 20.0, 5.0);
    let (rx, ry, rz) = inv.transform_point3(px, py, pz);
    assert!((rx - 10.0).abs() < 1e-9 && (ry - 20.0).abs() < 1e-9 && (rz - 5.0).abs() < 1e-9);

    // Singular matrix must return itself unmodified (Apple spec).
    let singular = CATransform3DMakeScale(0.0, 1.0, 1.0);
    assert!(CATransform3DEqualToTransform(CATransform3DInvert(singular), singular));

    // Affine roundtrip & 2D Z-rotation match
    let aff = CGAffineTransform::rotation(FRAC_PI_2).concat(CGAffineTransform::translation(30.0, -10.0));
    let t3 = CATransform3DMakeAffineTransform(aff);
    assert!(CATransform3DIsAffine(t3));
    let aff_back = CATransform3DGetAffineTransform(t3);
    assert_eq!(aff, aff_back);

    let rot_z = CATransform3DMakeRotation(FRAC_PI_2, 0.0, 0.0, 1.0);
    let rot_aff = CATransform3DMakeAffineTransform(CGAffineTransform::rotation(FRAC_PI_2));
    assert!(rot_z.approx_eq(&rot_aff, 1e-12));

    // Verify CATransform3DTranslate matches translate * t
    let t_tr = CATransform3DTranslate(CATransform3DMakeScale(2.0, 3.0, 4.0), 5.0, 6.0, 7.0);
    let (tx, ty, tz) = t_tr.transform_point3(0.0, 0.0, 0.0);
    assert!((tx - 10.0).abs() < 1e-12 && (ty - 18.0).abs() < 1e-12 && (tz - 28.0).abs() < 1e-12);
}

#[test]
fn camediatimingfunction_cubic_bezier_solver_is_spec_accurate() {
    let lin = CAMediaTimingFunction::linear();
    for i in 0..=10 {
        let x = i as f64 / 10.0;
        assert!((lin.evaluate(x) - x).abs() < 1e-9);
    }

    let ease_in = CAMediaTimingFunction::ease_in();
    let ease_out = CAMediaTimingFunction::ease_out();
    let ease_io = CAMediaTimingFunction::ease_in_ease_out();
    assert_eq!(ease_in.evaluate(0.0), 0.0);
    assert_eq!(ease_in.evaluate(1.0), 1.0);
    assert!(ease_in.evaluate(0.25) < 0.15, "easeIn must start slowly");
    assert!(ease_out.evaluate(0.25) > 0.35, "easeOut must start quickly");
    assert!((ease_io.evaluate(0.5) - 0.5).abs() < 1e-6, "easeInEaseOut must be symmetric at 0.5");
    assert!(
        ((ease_io.evaluate(0.2) + ease_io.evaluate(0.8)) - 1.0).abs() < 1e-5,
        "easeInEaseOut symmetry check failed"
    );

    // Monotonicity on standard ease-in-ease-out
    let mut prev = 0.0;
    for i in 1..=20 {
        let y = ease_io.evaluate(i as f64 / 20.0);
        assert!(y >= prev, "easeInEaseOut must be monotonic: {prev} -> {y}");
        prev = y;
    }

    // Custom spring-like overshoot Bezier (y > 1.0 in middle)
    let overshoot = CAMediaTimingFunction::new(0.34, 1.56, 0.64, 1.0);
    assert!(overshoot.evaluate(0.75) > 1.0, "overshoot Bezier must exceed 1.0");
    assert_eq!(overshoot.evaluate(1.0), 1.0);
}

#[test]
fn caspringanimation_damped_harmonic_oscillator_physics() {
    // 1. Underdamped spring (zeta = 0.5)
    let mut under = CASpringAnimation::with_key_path("position.x");
    under.mass = 1.0;
    under.stiffness = 100.0;
    under.damping = 10.0;
    under.initial_velocity = 0.0;
    under.basic.from_value = Some(AnimValue::Scalar(0.0));
    under.basic.to_value = Some(AnimValue::Scalar(200.0));

    assert!((under.evaluate_progress(0.0) - 0.0).abs() < 1e-12);
    // Peak overshoot near t = pi / omega_d ≈ 0.3628s
    let peak = under.evaluate_progress(0.3628);
    assert!(peak > 1.15 && peak < 1.18, "expected ~1.163 overshoot, got {peak}");

    let settle = under.settling_duration();
    assert!(settle > 1.0 && settle < 2.0, "expected ~1.41s settlingDuration, got {settle}");
    assert!((under.evaluate_progress(settle) - 1.0).abs() < 0.002);
    let val_settled = under.evaluate_at(settle).unwrap().as_scalar().unwrap();
    assert!((val_settled - 200.0).abs() < 0.5);

    // 2. Critically damped spring (zeta = 1.0 -> c = 2*sqrt(k*m) = 20.0)
    let mut crit = CASpringAnimation::with_key_path("opacity");
    crit.mass = 1.0;
    crit.stiffness = 100.0;
    crit.damping = 20.0;
    let mut prev = 0.0;
    for step in 1..=100 {
        let p = crit.evaluate_progress(step as f64 * 0.015);
        assert!(p >= prev - 1e-9 && p <= 1.0 + 1e-9, "critically damped must not overshoot: {p}");
        prev = p;
    }
    assert!((crit.evaluate_progress(crit.settling_duration()) - 1.0).abs() < 0.002);

    // 3. Overdamped spring (zeta = 1.5 -> c = 30.0)
    let mut over = CASpringAnimation::with_key_path("scale");
    over.mass = 1.0;
    over.stiffness = 100.0;
    over.damping = 30.0;
    assert!(over.settling_duration() > crit.settling_duration(), "overdamped settles slower than critical");
    assert!(over.evaluate_progress(0.3) < crit.evaluate_progress(0.3));

    // 4. Positive initial velocity accelerates launch
    let mut fast = under.clone();
    fast.initial_velocity = 15.0;
    assert!(fast.evaluate_progress(0.02) > under.evaluate_progress(0.02));
}

#[test]
fn cabasicanimation_keyframe_and_catransaction_nesting() {
    let _publish = crate::ca_animation::PUBLISH_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let t0 = CACurrentMediaTime();
    let t1 = CACurrentMediaTime();
    assert!(t0 > 0.0 && t1 >= t0);

    // CABasicAnimation linear interpolation
    let mut basic = CABasicAnimation::with_key_path("opacity");
    basic.base.duration = 2.0;
    basic.base.timing_function = CAMediaTimingFunction::linear();
    basic.from_value = Some(AnimValue::Scalar(10.0));
    basic.to_value = Some(AnimValue::Scalar(50.0));
    assert!((basic.evaluate_at(1.0).unwrap().as_scalar().unwrap() - 30.0).abs() < 1e-9);

    // CAKeyframeAnimation with custom keyTimes
    let mut kf = CAKeyframeAnimation::with_key_path("position.y");
    kf.base.duration = 1.0;
    kf.base.timing_function = CAMediaTimingFunction::linear();
    kf.values = vec![AnimValue::Scalar(0.0), AnimValue::Scalar(100.0), AnimValue::Scalar(20.0)];
    kf.key_times = vec![0.0, 0.25, 1.0];
    assert!((kf.evaluate_at(0.125).unwrap().as_scalar().unwrap() - 50.0).abs() < 1e-9);
    assert!((kf.evaluate_at(0.25).unwrap().as_scalar().unwrap() - 100.0).abs() < 1e-9);
    assert!((kf.evaluate_at(0.625).unwrap().as_scalar().unwrap() - 60.0).abs() < 1e-9);

    // CATransaction nested stack
    let base_depth = CATransaction::depth();
    CATransaction::begin();
    assert_eq!(CATransaction::depth(), base_depth + 1);
    assert!((CATransaction::animation_duration() - 0.25).abs() < 1e-9);
    assert!(!CATransaction::disable_actions());

    CATransaction::set_animation_duration(0.8);
    CATransaction::set_disable_actions(true);
    assert!((CATransaction::animation_duration() - 0.8).abs() < 1e-9);
    assert!(CATransaction::disable_actions());

    // One inside it reads what the outer one was told, and what it is told itself ends with it
    CATransaction::begin();
    assert_eq!(CATransaction::depth(), base_depth + 2);
    assert!((CATransaction::animation_duration() - 0.8).abs() < 1e-9);
    assert!(CATransaction::disable_actions());
    CATransaction::set_animation_duration(1.5);
    assert!((CATransaction::animation_duration() - 1.5).abs() < 1e-9);
    let _ = CATransaction::commit();

    assert_eq!(CATransaction::depth(), base_depth + 1);
    assert!((CATransaction::animation_duration() - 0.8).abs() < 1e-9);
    assert!(CATransaction::disable_actions());
    let _ = CATransaction::commit();
    assert_eq!(CATransaction::depth(), base_depth);
}

#[test]
fn quartzcore_objc_layer_hierarchy_and_animations_work() {
    let mut syms = HashMap::new();
    register_symbols(&mut syms);
    for required in [
        "_OBJC_CLASS_$_CALayer",
        "_OBJC_METACLASS_$_CALayer",
        "_OBJC_CLASS_$_CAMetalLayer",
        "_OBJC_CLASS_$_CAShapeLayer",
        "_OBJC_CLASS_$_CAGradientLayer",
        "_OBJC_CLASS_$_CATextLayer",
        "_OBJC_CLASS_$_CATransformLayer",
        "_OBJC_CLASS_$_CAAnimation",
        "_OBJC_CLASS_$_CABasicAnimation",
        "_OBJC_CLASS_$_CASpringAnimation",
        "_OBJC_CLASS_$_CAKeyframeAnimation",
        "_OBJC_CLASS_$_CAAnimationGroup",
        "_OBJC_CLASS_$_CATransaction",
        "_OBJC_CLASS_$_CAMediaTimingFunction",
        "_OBJC_CLASS_$_CADisplayLink",
    ] {
        assert!(syms.contains_key(required), "missing required symbol {required}");
    }

    let qc = init_quartzcore_classes();
    let root = objc_msgSend(qc.ca_layer as *mut c_void, intern_sel("layer"), 0, 0, 0, 0);
    let shape = objc_msgSend(qc.ca_shape_layer as *mut c_void, intern_sel("layer"), 0, 0, 0, 0);
    let text = objc_msgSend(qc.ca_text_layer as *mut c_void, intern_sel("layer"), 0, 0, 0, 0);
    let grad = objc_msgSend(qc.ca_gradient_layer as *mut c_void, intern_sel("layer"), 0, 0, 0, 0);
    let metal = objc_msgSend(qc.ca_metal_layer as *mut c_void, intern_sel("layer"), 0, 0, 0, 0);
    let xform_layer = objc_msgSend(qc.ca_transform_layer as *mut c_void, intern_sel("layer"), 0, 0, 0, 0);

    // Inheritance checks
    assert!(objc_opt_isKindOfClass(shape, qc.ca_layer));
    assert!(objc_opt_isKindOfClass(text, qc.ca_layer));
    assert!(objc_opt_isKindOfClass(grad, qc.ca_layer));
    assert!(objc_opt_isKindOfClass(metal, qc.ca_layer));
    assert!(objc_opt_isKindOfClass(xform_layer, qc.ca_layer));

    // Sublayer tree
    objc_msgSend(root, intern_sel("addSublayer:"), shape as usize, 0, 0, 0);
    objc_msgSend(root, intern_sel("addSublayer:"), text as usize, 0, 0, 0);
    assert_eq!(objc_msgSend(shape, intern_sel("superlayer"), 0, 0, 0, 0), root);

    // Configure CAShapeLayer with a real CGPath ellipse & fill color
    let ellipse = cg_path_create_mutable();
    cg_path_add_ellipse_in_rect(ellipse, std::ptr::null(), CGRect::new(10.0, 10.0, 60.0, 60.0));
    let green = cg_color_create_generic_rgb(0.1, 0.9, 0.2, 1.0);
    objc_msgSend(shape, intern_sel("setPath:"), ellipse as usize, 0, 0, 0);
    objc_msgSend(shape, intern_sel("setFillColor:"), green as usize, 0, 0, 0);
    objc_msgSend(shape, intern_sel("setLineWidth:"), 3.0f64.to_bits() as usize, 0, 0, 0);

    // Configure CATextLayer
    let label = CString::new("Origami").unwrap();
    let white = cg_color_create_generic_rgb(1.0, 1.0, 1.0, 1.0);
    objc_msgSend(text, intern_sel("setString:"), label.as_ptr() as usize, 0, 0, 0);
    objc_msgSend(text, intern_sel("setFontSize:"), 20.0f64.to_bits() as usize, 0, 0, 0);
    objc_msgSend(text, intern_sel("setForegroundColor:"), white as usize, 0, 0, 0);

    // Configure CAGradientLayer start/end points
    objc_msgSend(grad, intern_sel("setStartPoint:"), 0.0f64.to_bits() as usize, 0.0f64.to_bits() as usize, 0, 0);
    objc_msgSend(grad, intern_sel("setEndPoint:"), 1.0f64.to_bits() as usize, 1.0f64.to_bits() as usize, 0, 0);
    let grad_st = layer_state_snapshot(grad).unwrap();
    assert_eq!(grad_st.end_point, CGPoint { x: 1.0, y: 1.0 });

    // Composite ObjC root layer -> renders both CAShapeLayer ellipse & CATextLayer glyphs
    let mut ctx = CGContext::new(160, 100);
    composite_objc_layer(root, &mut ctx);
    let green_px = ctx.pixels().chunks_exact(4).filter(|p| p[1] > 200 && p[0] < 60).count();
    let white_px = ctx.pixels().chunks_exact(4).filter(|p| p[0] > 200 && p[1] > 200 && p[2] > 200).count();
    assert!(green_px > 1500, "CAShapeLayer ellipse must rasterize green pixels, got {green_px}");
    assert!(white_px > 40, "CATextLayer must rasterize white glyph pixels, got {white_px}");

    // CASpringAnimation via ObjC
    let kp = CString::new("transform.scale").unwrap();
    let spring = objc_msgSend(
        qc.ca_spring_animation as *mut c_void,
        intern_sel("animationWithKeyPath:"),
        kp.as_ptr() as usize, 0, 0, 0,
    );
    assert!(objc_opt_isKindOfClass(spring, qc.ca_basic_animation));
    assert!(objc_opt_isKindOfClass(spring, qc.ca_animation));
    objc_msgSend(spring, intern_sel("setStiffness:"), 250.0f64.to_bits() as usize, 0, 0, 0);
    objc_msgSend(spring, intern_sel("setDamping:"), 18.0f64.to_bits() as usize, 0, 0, 0);
    // A `CFTimeInterval` result comes back in a floating-point register.
    let settling_duration: extern "C" fn(*mut c_void, *const c_char) -> f64 = unsafe {
        std::mem::transmute(obuntu_abi_objc::runtime::class_getMethodImplementation(
            obuntu_abi_objc::runtime::object_getClass(spring),
            intern_sel("settlingDuration"),
        ))
    };
    let settle = settling_duration(spring, intern_sel("settlingDuration"));
    assert!(settle > 0.3 && settle < 2.0, "ObjC settlingDuration out of range: {settle}");
    assert!(matches!(animation_state_snapshot(spring), Some(ObjCAnimKind::Spring(_))));

    let anim_key = CString::new("bounce").unwrap();
    objc_msgSend(root, intern_sel("addAnimation:forKey:"), spring as usize, anim_key.as_ptr() as usize, 0, 0);
    assert_eq!(
        objc_msgSend(root, intern_sel("animationForKey:"), anim_key.as_ptr() as usize, 0, 0, 0),
        spring
    );

    // CAMediaTimingFunction via ObjC
    let tf = objc_msgSend(
        qc.ca_media_timing_function as *mut c_void,
        intern_sel("functionWithControlPoints::::"),
        0.42f32.to_bits() as usize,
        0.0f32.to_bits() as usize,
        0.58f32.to_bits() as usize,
        1.0f32.to_bits() as usize,
    );
    let tf_val = timing_function_snapshot(tf).unwrap();
    assert!((tf_val.c1x - 0.42).abs() < 1e-6 && (tf_val.c2x - 0.58).abs() < 1e-6);

    // CATransaction via ObjC
    objc_msgSend(qc.ca_transaction as *mut c_void, intern_sel("begin"), 0, 0, 0, 0);
    objc_msgSend(qc.ca_transaction as *mut c_void, intern_sel("setDisableActions:"), 1, 0, 0, 0);
    let dis = objc_msgSend(qc.ca_transaction as *mut c_void, intern_sel("disableActions"), 0, 0, 0, 0) as usize;
    assert_eq!(dis, 1);
    objc_msgSend(qc.ca_transaction as *mut c_void, intern_sel("commit"), 0, 0, 0, 0);

    for o in [root, shape, text, grad, metal, xform_layer, spring, tf] {
        objc_release(o);
    }
    cg_path_release(ellipse);
    cg_color_release(green);
    cg_color_release(white);
}

#[test]
fn corevideo_display_link_pixel_buffer_and_cadisplaylink_work() {
    static CV_TICKS: AtomicUsize = AtomicUsize::new(0);
    extern "C" fn on_cv_frame(
        _dl: *mut c_void,
        in_now: *const CVTimeStamp,
        in_out: *const CVTimeStamp,
        _flags_in: u64,
        _flags_out: *mut u64,
        _user_info: *mut c_void,
    ) -> CVReturn {
        if !in_now.is_null() && !in_out.is_null() {
            let now = unsafe { *in_now };
            let out = unsafe { *in_out };
            if out.video_time > now.video_time && now.host_time > 0 {
                CV_TICKS.fetch_add(1, Ordering::SeqCst);
            }
        }
        K_CV_RETURN_SUCCESS
    }

    let mut dl: *mut c_void = std::ptr::null_mut();
    assert_eq!(CVDisplayLinkCreateWithActiveCGDisplays(&mut dl), K_CV_RETURN_SUCCESS);
    assert!(!dl.is_null());
    assert!(!CVDisplayLinkIsRunning(dl));
    assert_eq!(CVDisplayLinkSetOutputCallback(dl, Some(on_cv_frame), std::ptr::null_mut()), K_CV_RETURN_SUCCESS);
    assert_eq!(CVDisplayLinkStart(dl), K_CV_RETURN_SUCCESS);
    assert!(CVDisplayLinkIsRunning(dl));
    std::thread::sleep(Duration::from_millis(40));
    assert_eq!(CVDisplayLinkStop(dl), K_CV_RETURN_SUCCESS);
    assert!(!CVDisplayLinkIsRunning(dl));
    assert!(CV_TICKS.load(Ordering::SeqCst) >= 1, "CVDisplayLink callback must fire");
    CVDisplayLinkRelease(dl);

    // CVPixelBuffer + IOSurface
    let mut pb: *mut c_void = std::ptr::null_mut();
    assert_eq!(
        CVPixelBufferCreate(std::ptr::null(), 100, 64, 0x4247_5241, std::ptr::null(), &mut pb),
        K_CV_RETURN_SUCCESS
    );
    assert_eq!(CVPixelBufferGetWidth(pb), 100);
    assert_eq!(CVPixelBufferGetHeight(pb), 64);
    let bpr = CVPixelBufferGetBytesPerRow(pb);
    assert!(bpr >= 400 && bpr % 16 == 0, "bytesPerRow must be 16-byte aligned: {bpr}");
    assert_eq!(CVPixelBufferLockBaseAddress(pb, 0), K_CV_RETURN_SUCCESS);
    let base = CVPixelBufferGetBaseAddress(pb) as *mut u8;
    assert!(!base.is_null());
    unsafe { *base = 0xAB };
    assert_eq!(unsafe { *base }, 0xAB);
    assert!(!CVPixelBufferGetIOSurface(pb).is_null());
    assert_eq!(CVPixelBufferUnlockBaseAddress(pb, 0), K_CV_RETURN_SUCCESS);
    CVPixelBufferRelease(pb);

    // CADisplayLink ObjC target/selector dispatch
    static CADL_TICKS: AtomicUsize = AtomicUsize::new(0);
    extern "C" fn on_cadl(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
        CADL_TICKS.fetch_add(1, Ordering::SeqCst);
        std::ptr::null_mut()
    }
    let tname = CString::new("ObuntuCADLTarget").unwrap();
    let tcls = objc_allocateClassPair(std::ptr::null(), tname.as_ptr(), 0);
    let tick_sel = intern_sel("onTick:");
    class_addMethod(tcls, tick_sel, on_cadl as *const c_void, std::ptr::null());
    objc_registerClassPair(tcls);
    let target = objc_alloc_init(tcls);

    let cadl_cls = init_cadisplaylink_class();
    let link = objc_msgSend(
        cadl_cls as *mut c_void,
        intern_sel("displayLinkWithTarget:selector:"),
        target as usize,
        tick_sel as usize,
        0, 0,
    );
    objc_msgSend(link, intern_sel("addToRunLoop:forMode:"), 0, 0, 0, 0);
    assert!(cadisplaylink_fire_frame(link));
    assert_eq!(CADL_TICKS.load(Ordering::SeqCst), 1);

    objc_msgSend(link, intern_sel("setPaused:"), 1, 0, 0, 0);
    assert!(!cadisplaylink_fire_frame(link));
    assert_eq!(CADL_TICKS.load(Ordering::SeqCst), 1);

    objc_msgSend(link, intern_sel("setPaused:"), 0, 0, 0, 0);
    objc_msgSend(link, intern_sel("invalidate"), 0, 0, 0, 0);
    assert!(!cadisplaylink_fire_frame(link));

    objc_release(link);
    objc_release(target);
}

#[test]
fn coregraphics_paths_ctm_colorspaces_and_displays_work() {
    // Color spaces
    let srgb = cg_color_space_create_with_name(named_space("_kCGColorSpaceSRGB"));
    let p3 = cg_color_space_create_with_name(named_space("_kCGColorSpaceDisplayP3"));
    let gray_named = cg_color_space_create_with_name(named_space("_kCGColorSpaceGenericGray"));
    let gray_dev = cg_color_space_create_device_gray();
    assert_eq!(cg_color_space_get_number_of_components(srgb), 3);
    assert_eq!(cg_color_space_get_number_of_components(p3), 3);
    assert_eq!(cg_color_space_get_number_of_components(gray_named), 1);
    assert_eq!(cg_color_space_get_number_of_components(gray_dev), 1);
    for cs in [srgb, p3, gray_named, gray_dev] {
        cg_color_space_release(cs);
    }

    // CGPath curve + rect + ellipse + bounding box + CGContext rasterization
    let path = cg_path_create_mutable();
    cg_path_move_to_point(path, std::ptr::null(), 4.0, 4.0);
    cg_path_add_line_to_point(path, std::ptr::null(), 20.0, 4.0);
    cg_path_add_curve_to_point(path, std::ptr::null(), 28.0, 4.0, 28.0, 28.0, 20.0, 28.0);
    cg_path_close_subpath(path);
    let bb = cg_path_get_bounding_box(path);
    assert!(bb.origin.x == 4.0 && bb.size.width >= 20.0 && bb.size.height >= 24.0);

    let rect_path = cg_path_create_mutable();
    cg_path_add_rect(rect_path, std::ptr::null(), CGRect::new(8.0, 8.0, 32.0, 32.0));
    let ctx_ptr = cg_bitmap_context_create(std::ptr::null_mut(), 64, 64, 8, 64 * 4, crate::cg_color_space_create_device_rgb(), 1);

    // GState + ConcatCTM + RotateCTM
    cg_context_save_gstate(ctx_ptr);
    cg_context_concat_ctm(ctx_ptr, CGAffineTransform::translation(4.0, 6.0));
    cg_context_rotate_ctm(ctx_ptr, FRAC_PI_2);
    let ctm = cg_context_get_ctm(ctx_ptr);
    assert!(ctm.a.abs() < 1e-12 && (ctm.b - 1.0).abs() < 1e-12);
    cg_context_restore_gstate(ctx_ptr);
    assert!(cg_context_get_ctm(ctx_ptr).is_identity());

    cg_context_set_rgb_fill_color(ctx_ptr, 0.2, 0.4, 1.0, 1.0);
    cg_context_add_path(ctx_ptr, rect_path);
    cg_context_fill_path(ctx_ptr);
    let ctx = unsafe { &*(ctx_ptr as *const CGContext) };
    let blue_px = ctx.pixels().chunks_exact(4).filter(|p| p[2] > 200 && p[3] == 255).count();
    assert!(blue_px >= 900, "CGPath rect fill must produce blue pixels, got {blue_px}");

    cg_path_release(path);
    cg_path_release(rect_path);
    cg_context_release(ctx_ptr);

    // Displays & Cursor
    let mut displays = [0u32; 4];
    let mut count = 0u32;
    assert_eq!(crate::cg_get_online_display_list(4, displays.as_mut_ptr(), &mut count), 0);
    assert_eq!(count, 1);
    assert_eq!(displays[0], 1);
    assert_eq!(cg_display_unit_number(displays[0]), 0);
    assert_eq!(cg_display_pixels_wide(displays[0]), 1920);
    assert_eq!(cg_display_pixels_high(displays[0]), 1080);
    assert_eq!(cg_display_bounds(displays[0]), CGRect::new(0.0, 0.0, 1920.0, 1080.0));

    let uuid_ptr = cg_display_create_uuid_from_display_id(displays[0]);
    assert!(!uuid_ptr.is_null());
    let uuid = unsafe { Box::from_raw(uuid_ptr as *mut CGDisplayUUID) };
    assert_eq!(uuid.bytes[15], 1);

    assert_eq!(cg_display_move_cursor_to_point(1, CGPoint { x: 320.0, y: 240.0 }), 0);
    assert_eq!(current_cursor_position(), CGPoint { x: 320.0, y: 240.0 });
    assert_eq!(cg_associate_mouse_and_mouse_cursor_position(false), 0);
    assert!(!is_mouse_cursor_associated());
    assert_eq!(cg_associate_mouse_and_mouse_cursor_position(true), 0);
    assert!(is_mouse_cursor_associated());
}

#[test]
fn cg_extra_geometry_color_imageio_events_and_coreimage_work() {
    use crate::cg_extra::*;
    use crate::cg_path::cg_path_is_empty;
    use crate::{
        cg_bitmap_context_create_image, cg_context_add_line_to_point, cg_context_move_to_point,
        cg_image_get_height, cg_image_get_width, cg_image_release, CGSize,
    };

    let mut syms = std::collections::HashMap::new();
    crate::register_symbols(&mut syms);
    for required in [
        "_CGRectEqualToRect", "_CGRectGetWidth", "_CGRectGetHeight", "_CGRectGetMinX",
        "_CGRectGetMinY", "_CGRectGetMaxX", "_CGRectGetMaxY", "_CGRectGetMidX", "_CGRectGetMidY",
        "_CGRectIsEmpty", "_CGRectIsNull", "_CGRectIntersection", "_CGRectUnion",
        "_CGRectContainsPoint", "_CGRectContainsRect", "_CGRectOffset", "_CGRectInset",
        "_CGRectIntegral", "_CGRectStandardize",
        "_CGAffineTransformIdentity", "_CGAffineTransformMake", "_CGAffineTransformMakeTranslation",
        "_CGAffineTransformMakeScale", "_CGAffineTransformMakeRotation", "_CGAffineTransformTranslate",
        "_CGAffineTransformScale", "_CGAffineTransformRotate", "_CGAffineTransformConcat",
        "_CGAffineTransformInvert", "_CGAffineTransformIsIdentity",
        "_CGAffineTransformEqualToTransform", "_CGPointApplyAffineTransform",
        "_CGSizeApplyAffineTransform", "_CGRectApplyAffineTransform",
        "_CGColorCreate", "_CGColorCreateCopy", "_CGColorCreateCopyWithAlpha",
        "_CGColorGetColorSpace", "_CGColorEqualToColor", "_CGColorSpaceCopyName",
        "_CGColorSpaceGetNumberOfComponents",
        "_CGContextSetFillColorWithColor", "_CGContextSetStrokeColorWithColor",
        "_CGContextSetBlendMode", "_CGContextSetInterpolationQuality",
        "_CGContextSetAllowsAntialiasing", "_CGContextSetShouldAntialias",
        "_CGContextSetAllowsFontSmoothing", "_CGContextSetShouldSmoothFonts",
        "_CGContextSetAllowsFontSubpixelPositioning", "_CGContextSetAllowsFontSubpixelQuantization",
        "_CGContextGetClipBoundingBox", "_CGContextCopyPath",
        "_CGContextReplacePathWithStrokedPath", "_CGContextClipToMask",
        "_CGContextDrawLinearGradient", "_CGContextDrawRadialGradient",
        "_CGImageGetColorSpace", "_CGImageGetBytesPerRow", "_CGImageGetBitsPerComponent",
        "_CGImageGetBitsPerPixel", "_CGImageGetBitmapInfo", "_CGImageGetAlphaInfo",
        "_CGImageCreateWithImageInRect", "_CGImageSourceCreateWithData",
        "_CGImageSourceCreateWithURL", "_CGImageSourceGetCount",
        "_CGImageSourceCreateImageAtIndex", "_CGImageSourceCopyPropertiesAtIndex",
        "_CGPreflightScreenCaptureAccess", "_CGRequestScreenCaptureAccess",
        "_CGEventCreate", "_CGEventGetFlags", "_CGEventGetIntegerValueField",
        "_CGEventGetLocation", "_CGEventTapCreate", "_CGEventTapEnable", "_CGEventPost",
        "_CGRegionCreateWithRect", "_CGSSetWindowCaptureExcludeShape",
        "_OBJC_CLASS_$_CIImage", "_OBJC_METACLASS_$_CIImage",
        "_OBJC_CLASS_$_CIContext", "_OBJC_METACLASS_$_CIContext",
    ] {
        assert!(syms.contains_key(required), "missing CG/ImageIO/CI symbol {required}");
    }

    // CGRect math
    let r1 = CGRect::new(10.0, 20.0, 100.0, 50.0);
    let r_neg = CGRect::new(110.0, 70.0, -100.0, -50.0);
    assert!(cg_rect_equal_to_rect(r1, r_neg));
    assert_eq!(cg_rect_standardize(r_neg), r1);
    assert_eq!(cg_rect_get_min_x(r1), 10.0);
    assert_eq!(cg_rect_get_max_x(r1), 110.0);
    assert_eq!(cg_rect_get_mid_x(r1), 60.0);
    assert_eq!(cg_rect_get_mid_y(r1), 45.0);
    assert!(!cg_rect_is_empty(r1));
    assert!(cg_rect_is_null(CG_RECT_NULL));
    assert!(cg_rect_is_empty(CG_RECT_NULL));
    assert_eq!(cg_rect_intersection(r1, CGRect::new(50.0, 30.0, 100.0, 100.0)), CGRect::new(50.0, 30.0, 60.0, 40.0));
    assert!(cg_rect_is_null(cg_rect_intersection(r1, CGRect::new(500.0, 500.0, 10.0, 10.0))));
    assert_eq!(cg_rect_union(r1, CGRect::new(0.0, 0.0, 20.0, 20.0)), CGRect::new(0.0, 0.0, 110.0, 70.0));
    assert!(cg_rect_contains_point(r1, CGPoint { x: 50.0, y: 40.0 }));
    assert!(cg_rect_contains_rect(r1, CGRect::new(20.0, 25.0, 10.0, 10.0)));
    assert_eq!(cg_rect_offset(r1, 5.0, -5.0), CGRect::new(15.0, 15.0, 100.0, 50.0));
    assert_eq!(cg_rect_inset(r1, 10.0, 5.0), CGRect::new(20.0, 25.0, 80.0, 40.0));
    assert_eq!(cg_rect_integral(CGRect::new(1.3, 2.7, 10.2, 5.4)), CGRect::new(1.0, 2.0, 11.0, 7.0));

    // CGAffineTransform
    let t = cg_affine_transform_scale(cg_affine_transform_translate(CGAffineTransform::IDENTITY, 10.0, 20.0), 2.0, 3.0);
    assert!(cg_affine_transform_equal_to_transform(t, cg_affine_transform_make(2.0, 0.0, 0.0, 3.0, 10.0, 20.0)));
    assert_eq!(cg_point_apply_affine_transform(CGPoint { x: 3.0, y: 4.0 }, t), CGPoint { x: 16.0, y: 32.0 });
    assert_eq!(cg_size_apply_affine_transform(CGSize { width: 5.0, height: 6.0 }, t), CGSize { width: 10.0, height: 18.0 });
    let rt = cg_rect_apply_affine_transform(CGRect::new(1.0, 2.0, 3.0, 4.0), t);
    assert_eq!(rt, CGRect::new(12.0, 26.0, 6.0, 12.0));

    // CGColor + CGColorSpace
    let srgb = cg_color_space_create_with_name(named_space("_kCGColorSpaceSRGB"));
    let cs_name = cg_color_space_copy_name(srgb);
    assert!(!cs_name.is_null());
    let comps = [0.25f64, 0.5, 0.75, 1.0];
    let c1 = cg_color_create(srgb, comps.as_ptr());
    let c2 = cg_color_create_copy(c1);
    let c3 = cg_color_create_copy_with_alpha(c1, 0.5);
    assert!(cg_color_equal_to_color(c1, c2));
    assert!(!cg_color_equal_to_color(c1, c3));
    assert!(!cg_color_get_color_space(c1).is_null());

    // CGContext extended + gradient + copyPath + crop
    let ctx_ptr = cg_bitmap_context_create(std::ptr::null_mut(), 32, 32, 8, 32 * 4, srgb, 1);
    cg_context_set_fill_color_with_color(ctx_ptr, c1);
    cg_context_set_stroke_color_with_color(ctx_ptr, c3);
    cg_context_set_blend_mode(ctx_ptr, 0);
    cg_context_set_interpolation_quality(ctx_ptr, 3);
    cg_context_set_allows_antialiasing(ctx_ptr, true);
    cg_context_set_should_antialias(ctx_ptr, true);
    cg_context_set_allows_font_smoothing(ctx_ptr, true);
    cg_context_set_should_smooth_fonts(ctx_ptr, true);
    cg_context_set_allows_font_subpixel_positioning(ctx_ptr, true);
    cg_context_set_allows_font_subpixel_quantization(ctx_ptr, true);
    cg_context_clip_to_mask(ctx_ptr, CGRect::new(4.0, 4.0, 24.0, 24.0), std::ptr::null());
    assert_eq!(cg_context_get_clip_bounding_box(ctx_ptr), CGRect::new(4.0, 4.0, 24.0, 24.0));
    cg_context_move_to_point(ctx_ptr, 4.0, 4.0);
    cg_context_add_line_to_point(ctx_ptr, 20.0, 4.0);
    let copied_path = cg_context_copy_path(ctx_ptr);
    assert!(!copied_path.is_null() && !cg_path_is_empty(copied_path));
    cg_context_replace_path_with_stroked_path(ctx_ptr);
    cg_context_draw_linear_gradient(ctx_ptr, std::ptr::null(), CGPoint { x: 4.0, y: 4.0 }, CGPoint { x: 28.0, y: 4.0 }, 3);
    cg_context_draw_radial_gradient(ctx_ptr, std::ptr::null(), CGPoint { x: 16.0, y: 16.0 }, 1.0, CGPoint { x: 16.0, y: 16.0 }, 10.0, 3);
    let full_img = cg_bitmap_context_create_image(ctx_ptr);
    assert_eq!(cg_image_get_bytes_per_row(full_img), 32 * 4);
    assert_eq!(cg_image_get_bits_per_component(full_img), 8);
    assert_eq!(cg_image_get_bits_per_pixel(full_img), 32);
    assert_eq!(cg_image_get_alpha_info(full_img), 1);
    let cropped = cg_image_create_with_image_in_rect(full_img, CGRect::new(4.0, 4.0, 12.0, 10.0));
    assert!(!cropped.is_null());
    assert_eq!(cg_image_get_width(cropped), 12);
    assert_eq!(cg_image_get_height(cropped), 10);

    // ImageIO decodes a real 64x48 PNG
    let png = crate::image_decode::encode_png(64, 48, &vec![200u8; 64 * 48 * 4]);
    let cf_data = obuntu_abi_darwin::sysctl::cf_data_create(std::ptr::null(), png.as_ptr(), png.len() as isize);
    let isrc = cg_image_source_create_with_data(cf_data, std::ptr::null());
    assert_eq!(cg_image_source_get_count(isrc), 1);
    let img_from_src = cg_image_source_create_image_at_index(isrc, 0, std::ptr::null());
    assert_eq!(cg_image_get_width(img_from_src), 64);
    assert_eq!(cg_image_get_height(img_from_src), 48);
    let props = cg_image_source_copy_properties_at_index(isrc, 0, std::ptr::null());
    assert!(!props.is_null());

    // Screen capture + CGEvent + CGRegion + CGS
    assert!(cg_preflight_screen_capture_access());
    assert!(cg_request_screen_capture_access());
    let ev = cg_event_create(std::ptr::null());
    assert!(!ev.is_null());
    assert_eq!(cg_event_get_flags(ev), 0);
    assert_eq!(cg_event_get_integer_value_field(ev, 9), 0);
    let _loc = cg_event_get_location(ev);
    cg_event_post(0, ev);
    let tap = cg_event_tap_create(0, 0, 0, 1, std::ptr::null(), std::ptr::null_mut());
    assert!(!tap.is_null());
    cg_event_tap_enable(tap, false);
    let region = cg_region_create_with_rect(r1);
    assert_eq!(cgs_set_window_capture_exclude_shape(0, 1, region), 0);

    // CoreImage CIImage & CIContext ObjC classes
    let (ci_img_cls, ci_ctx_cls) = init_coreimage_classes();
    let ci_img = objc_msgSend(ci_img_cls as *mut c_void, intern_sel("imageWithCGImage:"), cropped as usize, 0, 0, 0);
    assert!(!ci_img.is_null());
    assert_eq!(ci_image_state_snapshot(ci_img).unwrap().extent, CGRect::new(0.0, 0.0, 12.0, 10.0));
    let ci_ctx = objc_msgSend(ci_ctx_cls as *mut c_void, intern_sel("context"), 0, 0, 0, 0);
    assert!(!ci_ctx.is_null());
    let rendered = objc_msgSend(ci_ctx, intern_sel("createCGImage:fromRect:"), ci_img as usize, 0, 0, 0);
    assert!(!rendered.is_null());
    assert_eq!(cg_image_get_width(rendered), 12);
    assert_eq!(cg_image_get_height(rendered), 10);

    objc_release(ci_img);
    objc_release(ci_ctx);
    cg_image_release(rendered);
    cg_image_release(img_from_src);
    cg_image_release(cropped);
    cg_image_release(full_img);
    cg_path_release(copied_path);
    cg_context_release(ctx_ptr);
    cg_color_release(c1);
    cg_color_release(c2);
    cg_color_release(c3);
    cg_color_space_release(srgb);
    drop(unsafe { Box::from_raw(isrc as *mut CGImageSource) });
    drop(unsafe { Box::from_raw(ev as *mut CGEvent) });
    drop(unsafe { Box::from_raw(tap as *mut CGEventTap) });
    drop(unsafe { Box::from_raw(region as *mut CGRegion) });
}

#[test]
fn coretext_cgfont_sfnt_tables_metrics_glyphs_and_toll_free_objc_font_work() {
    use crate::ct_font::*;
    use crate::text::{CFAttributedString, CTFont};
    use crate::{ct_font_create_with_name, ct_line_create_with_attributed_string, CGSize};
    use obuntu_abi_darwin::cf::cf_array_get_count;
    use obuntu_abi_darwin::cf_extra::CfRange;
    use obuntu_abi_darwin::sysctl::{cf_data_create, cf_data_get_length, cf_string_get_cstr_ptr};

    let mut syms = std::collections::HashMap::new();
    crate::register_symbols(&mut syms);
    for required in [
        "_CGDataProviderCreateWithData", "_CGDataProviderCreateWithCFData",
        "_CGDataProviderCopyData", "_CGDataProviderRelease",
        "_CGFontCreateWithDataProvider", "_CGFontCopyTableForTag", "_CGFontCopyTableTags",
        "_CGFontCopyPostScriptName", "_CGFontCopyFullName", "_CGFontGetUnitsPerEm",
        "_CGFontGetNumberOfGlyphs", "_CGFontGetAscent", "_CGFontGetDescent",
        "_CGFontGetLeading", "_CGFontGetCapHeight", "_CGFontGetXHeight",
        "_CGFontGetFontBBox", "_CGFontGetGlyphAdvances", "_CGFontGetGlyphBBoxes",
        "_CGFontGetGlyphWithGlyphName", "_CGFontRetain", "_CGFontRelease", "_CGFontGetTypeID",
        "_CGFontRenderingGetFontSmoothingDisabled",
        "_CTFontCopyGraphicsFont", "_CTFontCopyTable", "_CTFontCopyAvailableTables",
        "_CTFontHasTable", "_CTFontGetUnitsPerEm", "_CTFontGetGlyphCount",
        "_CTFontGetGlyphsForCharacters", "_CTFontGetAdvancesForGlyphs",
        "_CTFontGetBoundingRectsForGlyphs", "_CTFontGetBoundingBox",
        "_CTFontCopyVariationAxes", "_CTFontCopyVariationAxesInternal", "_CTFontCopyVariation",
        "_CTFontCopyPostScriptName", "_CTFontCopyFamilyName", "_CTFontCopyFullName",
        "_CTFontCopyName", "_CTFontCopyLocalizedName", "_CTFontCopyAttribute",
        "_CTFontCopyFontDescriptor", "_CTFontCopyDescriptor",
        "_CTFontCreateWithFontDescriptor", "_CTFontCreateCopyWithAttributes",
        "_CTFontCreateCopyWithSymbolicTraits", "_CTFontCreateForString",
        "_CTFontCreateForStringWithLanguage", "_CTFontCreatePathForGlyph", "_CTFontDrawGlyphs",
        "_CTFontGetSymbolicTraits", "_CTFontCopyTraits", "_CTFontGetMatrix",
        "_CTFontGetXHeight", "_CTFontGetCapHeight", "_CTFontGetAscent", "_CTFontGetDescent",
        "_CTFontGetLeading", "_CTFontGetUnderlinePosition", "_CTFontGetUnderlineThickness",
        "_CTFontGetSlantAngle", "_CTFontCopyCharacterSet",
        "_CTFontCopyDefaultCascadeListForLanguages",
        "_CTFontDescriptorCreateWithAttributes", "_CTFontDescriptorCreateWithNameAndSize",
        "_CTFontDescriptorCopyAttribute", "_CTFontDescriptorCopyLocalizedAttribute",
        "_CTFontDescriptorCopyAttributes", "_CTFontDescriptorCreateMatchingFontDescriptor",
        "_CTFontDescriptorCreateMatchingFontDescriptors", "_CTFontDescriptorGetTypeID",
        "_CTFontDescriptorIsSystemUIFont",
        "_CTFontCollectionCreateMatchingFontDescriptorsForFamily",
        "_CTFontManagerCreateFontDescriptorFromData", "_CTFontManagerCreateFontDescriptorsFromURL",
        "_CTLineCreateTruncatedLine", "_CTLineGetGlyphRuns", "_CTLineGetStringRange",
        "_CTLineGetBoundsWithOptions", "_CTRunGetGlyphCount", "_CTRunGetAttributes",
        "_CTRunGetStringRange", "_CTRunGetGlyphs", "_CTRunGetGlyphsPtr",
        "_CTRunGetPositions", "_CTRunGetPositionsPtr", "_CTRunGetAdvances",
        "_CTRunGetAdvancesPtr", "_CTRunGetStringIndices", "_CTRunGetStringIndicesPtr",
        "_CTRunDraw", "_CTFramesetterCreateWithAttributedString",
        "_CTFramesetterCreateFrame", "_CTFramesetterSuggestFrameSizeWithConstraints",
        "_CTFrameGetLines", "_CTFrameGetLineOrigins",
        "_kCTFontCascadeListAttribute", "_kCTFontFamilyNameKey", "_kCTFontFormatAttribute",
        "_kCTFontManagerRegisteredFontsChangedNotification", "_kCTFontStyleNameAttribute",
        "_kCTFontVariationAttribute", "_kCTFontVariationAxesAttribute",
        "_kCTFontVariationAxisDefaultValueKey", "_kCTFontVariationAxisIdentifierKey",
        "_kCTFontVariationAxisMaximumValueKey", "_kCTFontVariationAxisMinimumValueKey",
    ] {
        assert!(syms.contains_key(required), "missing CoreText/CGFont symbol {required}");
    }

    // 1. Real CTFont -> CTFontCopyGraphicsFont -> real SFNT tables & metrics
    let ct_font = ct_font_create_with_name(b"Helvetica\0".as_ptr() as *const c_char, 16.0, std::ptr::null());
    assert!(!ct_font.is_null());
    let mut desc_out: *mut c_void = std::ptr::null_mut();
    let cg_font = ct_font_copy_graphics_font(ct_font, &mut desc_out);
    assert!(!cg_font.is_null());
    assert!(!desc_out.is_null());

    let upem = cg_font_get_units_per_em(cg_font);
    assert!(upem >= 1000, "real TTF unitsPerEm expected >= 1000, got {upem}");
    assert_eq!(ct_font_get_units_per_em(ct_font), upem as u32);
    let nglyphs = cg_font_get_number_of_glyphs(cg_font);
    assert!(nglyphs >= 100, "real TTF glyph count expected >= 100, got {nglyphs}");
    assert_eq!(ct_font_get_glyph_count(ct_font), nglyphs as isize);
    assert!(cg_font_get_ascent(cg_font) > 0);
    assert!(cg_font_get_descent(cg_font) < 0);
    assert!(ct_font_get_ascent(ct_font) > 8.0);
    assert!(ct_font_get_descent(ct_font) > 1.0);
    assert!(ct_font_get_cap_height(ct_font) > 6.0);
    assert!(ct_font_get_x_height(ct_font) > 4.0);
    assert!(ct_font_get_underline_thickness(ct_font) > 0.0);

    // Real SFNT tables via both CGFontCopyTableForTag and CTFontCopyTable
    for tag_bytes in [b"head", b"hhea", b"maxp", b"cmap", b"hmtx", b"name", b"post"] {
        let tag = fourcc(tag_bytes);
        assert!(ct_font_has_table(ct_font, tag), "missing table {:?}", std::str::from_utf8(tag_bytes));
        let d_cg = cg_font_copy_table_for_tag(cg_font, tag);
        let d_ct = ct_font_copy_table(ct_font, tag, 0);
        assert!(!d_cg.is_null() && cf_data_get_length(d_cg) > 0);
        assert_eq!(cf_data_get_length(d_cg), cf_data_get_length(d_ct));
    }
    assert!(cg_font_copy_table_for_tag(cg_font, fourcc(b"ZZZZ")).is_null());
    let tags = cg_font_copy_table_tags(cg_font);
    assert!(cf_array_get_count(tags) >= 8);
    let ct_tags = ct_font_copy_available_tables(ct_font, 0);
    assert_eq!(cf_array_get_count(ct_tags), cf_array_get_count(tags));

    // Real cmap glyph lookup + advances + bboxes
    let chars: [u16; 5] = [b'H' as u16, b'e' as u16, b'l' as u16, b'l' as u16, b'o' as u16];
    let mut glyphs = [0u16; 5];
    assert!(ct_font_get_glyphs_for_characters(ct_font, chars.as_ptr(), glyphs.as_mut_ptr(), 5));
    assert!(glyphs.iter().all(|&g| g != 0), "ASCII chars must map to real non-zero glyph IDs: {glyphs:?}");

    let mut adv_pt = [CGSize::default(); 5];
    let total_adv = ct_font_get_advances_for_glyphs(ct_font, 0, glyphs.as_ptr(), adv_pt.as_mut_ptr(), 5);
    assert!(total_adv > 20.0, "expected real advance width for 'Hello' at 16pt, got {total_adv}");
    let mut adv_fu = [0i32; 5];
    assert!(cg_font_get_glyph_advances(cg_font, glyphs.as_ptr(), 5, adv_fu.as_mut_ptr()));
    assert!(adv_fu.iter().all(|&a| a > 0));

    let mut rects_pt = [CGRect::default(); 5];
    let union_r = ct_font_get_bounding_rects_for_glyphs(ct_font, 0, glyphs.as_ptr(), rects_pt.as_mut_ptr(), 5);
    assert!(union_r.size.width > 0.0 && union_r.size.height > 0.0);
    let mut rects_fu = [CGRect::default(); 5];
    assert!(cg_font_get_glyph_bboxes(cg_font, glyphs.as_ptr(), 5, rects_fu.as_mut_ptr()));
    assert!(rects_fu[0].size.width > 0.0 && rects_fu[0].size.height > 0.0);

    // 2. Webfont round-trip via CGDataProvider -> CGFont & CTFontManagerCreateFontDescriptorFromData
    let raw_sfnt = default_sfnt_font();
    assert!(!raw_sfnt.raw.is_empty(), "host must have a real TTF file");
    let prov = cg_data_provider_create_with_data(
        std::ptr::null_mut(),
        raw_sfnt.raw.as_ptr() as *const c_void,
        raw_sfnt.raw.len(),
        None,
    );
    let prov_data = cg_data_provider_copy_data(prov);
    assert_eq!(cf_data_get_length(prov_data) as usize, raw_sfnt.raw.len());
    let web_cg = cg_font_create_with_data_provider(prov);
    assert!(!web_cg.is_null());
    assert_eq!(cg_font_get_units_per_em(web_cg), raw_sfnt.units_per_em as i32);
    let ps_cf = cg_font_copy_postscript_name(web_cg);
    assert!(!cf_string_get_cstr_ptr(ps_cf, 0x0800_0100).is_null());

    let web_cfdata = cf_data_create(std::ptr::null(), raw_sfnt.raw.as_ptr(), raw_sfnt.raw.len() as isize);
    let web_desc = ct_font_manager_create_font_descriptor_from_data(web_cfdata);
    assert!(!web_desc.is_null());
    let web_ct = ct_font_create_with_font_descriptor(web_desc, 20.0, std::ptr::null());
    assert_eq!(ct_font_get_units_per_em(web_ct), raw_sfnt.units_per_em as u32);
    cg_font_release(web_cg);
    cg_data_provider_release(prov);

    // 3. Toll-free bridged ObjC NSFont* passed into CTFontCopyGraphicsFont & CTFontGetGlyphsForCharacters
    extern "C" fn mock_font_size(_: *mut c_void, _: *const c_char) -> f64 { 18.0 }
    let mock_cls_name = CString::new("ObuntuMockNSFontForCT").unwrap();
    let mock_cls = objc_allocateClassPair(std::ptr::null(), mock_cls_name.as_ptr(), 0);
    class_addMethod(mock_cls, intern_sel("pointSize"), mock_font_size as *const c_void, std::ptr::null());
    objc_registerClassPair(mock_cls);
    let mock_nsfont = objc_alloc_init(mock_cls);
    let bridged_cg = ct_font_copy_graphics_font(mock_nsfont, std::ptr::null_mut());
    assert!(!bridged_cg.is_null());
    assert_eq!(cg_font_get_units_per_em(bridged_cg), upem);
    assert!(ct_font_get_ascent(mock_nsfont) > 10.0);
    let mut bridged_glyphs = [0u16; 5];
    assert!(ct_font_get_glyphs_for_characters(mock_nsfont, chars.as_ptr(), bridged_glyphs.as_mut_ptr(), 5));
    assert_eq!(bridged_glyphs, glyphs);
    cg_font_release(bridged_cg);
    objc_release(mock_nsfont);

    // 4. CTLine / CTRun / CTFramesetter / CTFrame
    let attr = CFAttributedString::new("Hello", CTFont::new("Helvetica", 16.0), None);
    let line = ct_line_create_with_attributed_string(&attr as *const _ as *const c_void);
    let runs = ct_line_get_glyph_runs(line);
    assert_eq!(cf_array_get_count(runs), 1);
    let run = obuntu_abi_darwin::cf::cf_array_get_value_at_index(runs, 0);
    assert_eq!(ct_run_get_glyph_count(run), 5);
    assert!(!ct_run_get_glyphs_ptr(run).is_null());
    assert!(!ct_run_get_advances_ptr(run).is_null());

    let fs = ct_framesetter_create_with_attributed_string(&attr as *const _ as *const c_void);
    let frame = ct_framesetter_create_frame(fs, CfRange { location: 0, length: 0 }, std::ptr::null(), std::ptr::null());
    let lines = ct_frame_get_lines(frame);
    assert_eq!(cf_array_get_count(lines), 1);

    cg_font_release(cg_font);
}

#[test]
fn cg_drawing_text_rasterization_bitmap_path_pdf_and_iosurface_work() {
    use crate::cg_drawing::*;
    use crate::cg_pdf::*;
    use crate::ct_font::*;
    use crate::{
        cg_color_release, cg_context_set_text_position, cg_image_release,
        ct_font_create_with_name,
    };

    let mut syms = std::collections::HashMap::new();
    crate::register_symbols(&mut syms);
    for required in [
        "_CGContextSetTextDrawingMode", "_CGContextSetShouldSmoothFonts",
        "_CGContextSetShouldAntialias", "_CGContextSetAllowsFontSmoothing",
        "_CGContextSetAllowsAntialiasing", "_CGContextSetShouldSubpixelPositionFonts",
        "_CGContextSetAllowsFontSubpixelPositioning", "_CGContextSetShouldSubpixelQuantizeFonts",
        "_CGContextSetAllowsFontSubpixelQuantization", "_CGContextSetGrayFillColor",
        "_CGContextSetGrayStrokeColor", "_CGContextSetTextMatrix", "_CGContextSetTextPosition",
        "_CGContextGetTextPosition", "_CGContextSetFont", "_CGContextSetFontSize",
        "_CGContextShowGlyphsAtPositions", "_CGContextGetCTM", "_CGContextConcatCTM",
        "_CGContextClipToRect", "_CGContextGetClipBoundingBox", "_CGContextSetBlendMode",
        "_CGContextSetAlpha", "_CGContextSetInterpolationQuality", "_CGContextSetLineWidth",
        "_CGContextSetLineCap", "_CGContextSetLineJoin", "_CGContextSetMiterLimit",
        "_CGContextSetLineDash", "_CGContextDrawImage", "_CGContextDrawLinearGradient",
        "_CGContextDrawRadialGradient", "_CGBitmapContextGetData", "_CGBitmapContextGetWidth",
        "_CGBitmapContextGetHeight", "_CGBitmapContextGetBytesPerRow",
        "_CGBitmapContextGetBitsPerComponent", "_CGBitmapContextGetBitsPerPixel",
        "_CGBitmapContextGetColorSpace", "_CGBitmapContextGetAlphaInfo",
        "_CGBitmapContextGetBitmapInfo", "_CGBitmapContextCreateImage",
        "_CGColorGetComponents", "_CGColorCreateGenericGray", "_CGColorGetConstantColor",
        "_CGPathCreateWithRoundedRect", "_CGPathContainsPoint", "_CGPathApply",
        "_CGRectCreateDictionaryRepresentation", "_CGRectMakeWithDictionaryRepresentation",
        "_CGPDFDocumentCreateWithProvider", "_CGPDFDocumentGetNumberOfPages",
        "_IOSurfaceAlignProperty", "_IOSurfaceGetAllocSize", "_kCGColorBlack", "_kIOSurfaceWidth",
    ] {
        assert!(syms.contains_key(required), "missing CG/PDF/IOSurface symbol {required}");
    }

    // CGContext text rasterization via CGFont + CGContextShowGlyphsAtPositions
    let ctx_ptr = cg_bitmap_context_create_with_data(
        std::ptr::null_mut(), 64, 32, 8, 64 * 4, std::ptr::null(), 1, std::ptr::null(), std::ptr::null_mut(),
    );
    assert_eq!(cg_bitmap_context_get_bits_per_component(ctx_ptr), 8);
    assert_eq!(cg_bitmap_context_get_bits_per_pixel(ctx_ptr), 32);
    assert_eq!(cg_bitmap_context_get_alpha_info(ctx_ptr), 1);
    assert_eq!(cg_bitmap_context_get_bitmap_info(ctx_ptr), 1);
    assert!(!cg_bitmap_context_get_color_space(ctx_ptr).is_null());

    let ct_font = ct_font_create_with_name(b"Helvetica\0".as_ptr() as *const c_char, 16.0, std::ptr::null());
    let cg_font = ct_font_copy_graphics_font(ct_font, std::ptr::null_mut());
    cg_context_set_text_drawing_mode(ctx_ptr, 0);
    cg_context_set_should_subpixel_position_fonts(ctx_ptr, true);
    cg_context_set_should_subpixel_quantize_fonts(ctx_ptr, true);
    cg_context_set_gray_fill_color(ctx_ptr, 1.0, 1.0);
    cg_context_set_text_matrix(ctx_ptr, CGAffineTransform::IDENTITY);
    cg_context_set_text_position(ctx_ptr, 4.0, 10.0);
    assert_eq!(cg_context_get_text_position(ctx_ptr), CGPoint { x: 4.0, y: 10.0 });
    cg_context_set_font(ctx_ptr, cg_font);
    cg_context_set_font_size(ctx_ptr, 16.0);
    let chars = [b'H' as u16, b'i' as u16];
    let mut glyphs = [0u16; 2];
    assert!(ct_font_get_glyphs_for_characters(ct_font, chars.as_ptr(), glyphs.as_mut_ptr(), 2));
    let positions = [CGPoint { x: 4.0, y: 8.0 }, CGPoint { x: 18.0, y: 8.0 }];
    cg_context_show_glyphs_at_positions(ctx_ptr, glyphs.as_ptr(), positions.as_ptr(), 2);
    let ctx = unsafe { &*(ctx_ptr as *const CGContext) };
    let lit = ctx.pixels().chunks_exact(4).filter(|p| p[0] > 200 && p[3] == 255).count();
    assert!(lit > 10, "CGContextShowGlyphsAtPositions must draw pixels, got {lit}");

    // CGColorGetComponents + retain/release refcount safety
    let gray = cg_color_create_generic_gray(0.5, 0.75);
    cg_color_retain(gray);
    let comps = cg_color_get_components(gray);
    assert!(!comps.is_null());
    let slice = unsafe { std::slice::from_raw_parts(comps, 4) };
    assert!((slice[0] - 0.5).abs() < 1e-5 && (slice[3] - 0.75).abs() < 1e-5);
    cg_color_release(gray);
    cg_color_release(gray);

    // CGPath rounded rect + contains point
    let rr = cg_path_create_with_rounded_rect(CGRect::new(0.0, 0.0, 40.0, 40.0), 6.0, 6.0, std::ptr::null());
    assert!(cg_path_contains_point(rr, std::ptr::null(), CGPoint { x: 20.0, y: 20.0 }, false));
    assert!(!cg_path_contains_point(rr, std::ptr::null(), CGPoint { x: 50.0, y: 50.0 }, false));
    cg_path_release(rr);

    // CGRect dictionary representation round-trip
    let r = CGRect::new(12.0, 24.0, 320.0, 180.0);
    let dict = cg_rect_create_dict_rep(r);
    let mut parsed = CGRect::default();
    assert!(cg_rect_make_with_dict_rep(dict, &mut parsed));
    assert_eq!(parsed, r);

    // CGPDFDocument
    let pdf_bytes = b"%PDF-1.4\n1 0 obj << /Type /Page >> endobj\n";
    let prov = cg_data_provider_create_with_data(
        std::ptr::null_mut(),
        pdf_bytes.as_ptr() as *const c_void,
        pdf_bytes.len(),
        None,
    );
    let doc = cg_pdf_document_create_with_provider(prov);
    assert_eq!(cg_pdf_document_get_number_of_pages(doc), 1);
    let page = cg_pdf_document_get_page(doc, 1);
    assert!(!page.is_null());
    assert_eq!(cg_pdf_page_get_page_number(page), 1);
    cg_pdf_document_release(doc);
    cg_data_provider_release(prov);

    // CGImageDestination BMP output
    let img = crate::cg_bitmap_context_create_image(ctx_ptr);
    let mut_data = obuntu_abi_darwin::sysctl::cf_data_create_mutable(std::ptr::null(), 0);
    let dest = cg_image_destination_create_with_data(mut_data, std::ptr::null(), 1, std::ptr::null());
    cg_image_destination_add_image(dest, img, std::ptr::null());
    assert!(cg_image_destination_finalize(dest));
    assert!(obuntu_abi_darwin::sysctl::cf_data_get_length(mut_data) > 54);
    cg_image_release(img);

    cg_font_release(cg_font);
    cg_context_release(ctx_ptr);
}

/// `float` and `CGRect` arguments of an app's message are read exactly, including zeros
/// (`setOpacity: 1` was once taken for a tiny double, which hid every such layer).
#[test]
fn layer_setters_read_app_float_arguments() {
    use obuntu_abi_objc::dispatch::set_app_msg_fp_and_rect;
    let _publish = crate::ca_animation::PUBLISH_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let qc = crate::ca_layers::init_quartzcore_classes();
    let layer = objc_msgSend(qc.ca_layer as *mut c_void, intern_sel("layer"), 0, 0, 0, 0);
    let junk = 0x4400_0000usize;
    let send = |sel: &str, fp: [f64; 4], rect: [f64; 4]| {
        set_app_msg_fp_and_rect(fp, rect);
        objc_msgSend(layer, intern_sel(sel), junk, junk, junk, junk);
    };
    let float = |v: f32| [f64::from_bits(v.to_bits() as u64), 0.0, 0.0, 0.0];
    let state = || crate::ca_layers::layer_state_snapshot(layer).unwrap();
    send("setOpacity:", float(0.5), [0.0; 4]);
    assert_eq!(state().opacity, 0.5);
    send("setOpacity:", float(1.0), [0.0; 4]);
    assert_eq!(state().opacity, 1.0);
    send("setPosition:", [0.0; 4], [0.0; 4]);
    assert_eq!((state().position.x, state().position.y), (0.0, 0.0));
    send("setContentsRect:", [0.0; 4], [0.0, 0.25, 0.5, 0.75]);
    let r = state().contents_rect;
    assert_eq!((r.origin.x, r.origin.y, r.size.width, r.size.height), (0.0, 0.25, 0.5, 0.75));
}
