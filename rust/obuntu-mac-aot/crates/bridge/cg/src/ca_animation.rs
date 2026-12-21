//! QuartzCore CoreAnimation timing, cubic-Bezier curves, basic/spring/keyframe/group
//! animations, and thread-local `CATransaction` stack.

use crate::ca_transform::CATransform3D;
use crate::types::{CGPoint, CGRect, CGSize};
use std::cell::RefCell;
use std::collections::HashMap;

// --- Monotonic media time (`CLOCK_MONOTONIC`) ---

#[repr(C)]
struct Timespec {
    tv_sec: i64,
    tv_nsec: i64,
}

const CLOCK_MONOTONIC: i32 = 1;

extern "C" {
    fn clock_gettime(clk_id: i32, tp: *mut Timespec) -> i32;
}

/// Returns current monotonic media time in seconds (`CLOCK_MONOTONIC`), matching QuartzCore's
/// `CACurrentMediaTime()`.
#[allow(non_snake_case)]
pub extern "C" fn CACurrentMediaTime() -> f64 {
    let mut ts = Timespec { tv_sec: 0, tv_nsec: 0 };
    let rc = unsafe { clock_gettime(CLOCK_MONOTONIC, &mut ts) };
    if rc == 0 {
        ts.tv_sec as f64 + (ts.tv_nsec as f64) * 1e-9
    } else {
        0.0
    }
}

// --- Timing Function (cubic-Bezier solver) ---

/// QuartzCore `CAMediaTimingFunction` cubic Bezier easing curve from `(0, 0)` to `(1, 1)`
/// with control points `P1 = (c1x, c1y)` and `P2 = (c2x, c2y)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CAMediaTimingFunction {
    pub c1x: f64,
    pub c1y: f64,
    pub c2x: f64,
    pub c2y: f64,
}

impl Default for CAMediaTimingFunction {
    fn default() -> Self {
        Self::default_curve()
    }
}

impl CAMediaTimingFunction {
    pub const fn new(c1x: f64, c1y: f64, c2x: f64, c2y: f64) -> Self {
        Self { c1x, c1y, c2x, c2y }
    }

    pub const fn linear() -> Self {
        Self::new(0.0, 0.0, 1.0, 1.0)
    }

    pub const fn default_curve() -> Self {
        Self::new(0.25, 0.1, 0.25, 1.0)
    }

    pub const fn ease_in() -> Self {
        Self::new(0.42, 0.0, 1.0, 1.0)
    }

    pub const fn ease_out() -> Self {
        Self::new(0.0, 0.0, 0.58, 1.0)
    }

    pub const fn ease_in_ease_out() -> Self {
        Self::new(0.42, 0.0, 0.58, 1.0)
    }

    pub fn from_name(name: &str) -> Self {
        match name {
            "linear" | "kCAMediaTimingFunctionLinear" => Self::linear(),
            "easeIn" | "kCAMediaTimingFunctionEaseIn" => Self::ease_in(),
            "easeOut" | "kCAMediaTimingFunctionEaseOut" => Self::ease_out(),
            "easeInEaseOut" | "kCAMediaTimingFunctionEaseInEaseOut" => Self::ease_in_ease_out(),
            _ => Self::default_curve(),
        }
    }

    pub fn control_point(&self, index: usize) -> (f32, f32) {
        match index {
            0 => (0.0, 0.0),
            1 => (self.c1x as f32, self.c1y as f32),
            2 => (self.c2x as f32, self.c2y as f32),
            _ => (1.0, 1.0),
        }
    }

    #[inline]
    fn sample_x(&self, t: f64) -> f64 {
        let ax = 3.0 * self.c1x - 3.0 * self.c2x + 1.0;
        let bx = 3.0 * self.c2x - 6.0 * self.c1x;
        let cx = 3.0 * self.c1x;
        ((ax * t + bx) * t + cx) * t
    }

    #[inline]
    fn sample_dx(&self, t: f64) -> f64 {
        let ax = 3.0 * self.c1x - 3.0 * self.c2x + 1.0;
        let bx = 3.0 * self.c2x - 6.0 * self.c1x;
        let cx = 3.0 * self.c1x;
        (3.0 * ax * t + 2.0 * bx) * t + cx
    }

    #[inline]
    fn sample_y(&self, t: f64) -> f64 {
        let ay = 3.0 * self.c1y - 3.0 * self.c2y + 1.0;
        let by = 3.0 * self.c2y - 6.0 * self.c1y;
        let cy = 3.0 * self.c1y;
        ((ay * t + by) * t + cy) * t
    }

    /// Solve `B_x(t) = x` for `t in [0, 1]` via Newton-Raphson with bisection fallback,
    /// then evaluate `B_y(t)`.
    pub fn evaluate(&self, x: f64) -> f64 {
        if x <= 0.0 {
            return 0.0;
        }
        if x >= 1.0 {
            return 1.0;
        }
        if (self.c1x - self.c1y).abs() < 1e-12 && (self.c2x - self.c2y).abs() < 1e-12 {
            return x;
        }

        // Newton-Raphson refinement
        let mut t = x;
        for _ in 0..8 {
            let err = self.sample_x(t) - x;
            if err.abs() < 1e-9 {
                return self.sample_y(t);
            }
            let d = self.sample_dx(t);
            if d.abs() < 1e-9 {
                break;
            }
            let next = t - err / d;
            if !(0.0..=1.0).contains(&next) {
                break;
            }
            t = next;
        }

        // Guaranteed-convergent bisection fallback
        let (mut lo, mut hi) = (0.0, 1.0);
        t = x;
        for _ in 0..48 {
            let sx = self.sample_x(t);
            if (sx - x).abs() < 1e-9 || (hi - lo) < 1e-10 {
                break;
            }
            if sx < x {
                lo = t;
            } else {
                hi = t;
            }
            t = 0.5 * (lo + hi);
        }
        self.sample_y(t)
    }
}

// --- Animatable Value Representation ---

#[derive(Debug, Clone, PartialEq)]
pub enum AnimValue {
    Scalar(f64),
    Point(CGPoint),
    Size(CGSize),
    Rect(CGRect),
    Color([f32; 4]),
    Transform3D(CATransform3D),
    RawObj(usize),
}

impl AnimValue {
    pub fn lerp(&self, other: &Self, t: f64) -> Self {
        match (self, other) {
            (AnimValue::Scalar(a), AnimValue::Scalar(b)) => AnimValue::Scalar(a + (b - a) * t),
            (AnimValue::Point(a), AnimValue::Point(b)) => AnimValue::Point(CGPoint {
                x: a.x + (b.x - a.x) * t,
                y: a.y + (b.y - a.y) * t,
            }),
            (AnimValue::Size(a), AnimValue::Size(b)) => AnimValue::Size(CGSize {
                width: a.width + (b.width - a.width) * t,
                height: a.height + (b.height - a.height) * t,
            }),
            (AnimValue::Rect(a), AnimValue::Rect(b)) => AnimValue::Rect(CGRect::new(
                a.origin.x + (b.origin.x - a.origin.x) * t,
                a.origin.y + (b.origin.y - a.origin.y) * t,
                a.size.width + (b.size.width - a.size.width) * t,
                a.size.height + (b.size.height - a.size.height) * t,
            )),
            (AnimValue::Color(a), AnimValue::Color(b)) => {
                let tf = t as f32;
                AnimValue::Color([
                    a[0] + (b[0] - a[0]) * tf,
                    a[1] + (b[1] - a[1]) * tf,
                    a[2] + (b[2] - a[2]) * tf,
                    a[3] + (b[3] - a[3]) * tf,
                ])
            }
            (AnimValue::Transform3D(a), AnimValue::Transform3D(b)) => {
                AnimValue::Transform3D(a.lerp(b, t))
            }
            (_, dst) if t >= 0.5 => dst.clone(),
            (src, _) => src.clone(),
        }
    }

    pub fn add_delta(&self, delta: &Self) -> Self {
        match (self, delta) {
            (AnimValue::Scalar(a), AnimValue::Scalar(d)) => AnimValue::Scalar(a + d),
            (AnimValue::Point(a), AnimValue::Point(d)) => {
                AnimValue::Point(CGPoint { x: a.x + d.x, y: a.y + d.y })
            }
            (AnimValue::Size(a), AnimValue::Size(d)) => {
                AnimValue::Size(CGSize { width: a.width + d.width, height: a.height + d.height })
            }
            (AnimValue::Rect(a), AnimValue::Rect(d)) => AnimValue::Rect(CGRect::new(
                a.origin.x + d.origin.x,
                a.origin.y + d.origin.y,
                a.size.width + d.size.width,
                a.size.height + d.size.height,
            )),
            _ => delta.clone(),
        }
    }

    pub fn as_scalar(&self) -> Option<f64> {
        match self {
            AnimValue::Scalar(v) => Some(*v),
            _ => None,
        }
    }
}

// --- CoreAnimation Model Structs ---

#[derive(Debug, Clone)]
pub struct CAAnimation {
    pub duration: f64,
    pub begin_time: f64,
    pub speed: f32,
    pub time_offset: f64,
    pub repeat_count: f32,
    pub repeat_duration: f64,
    pub autoreverses: bool,
    pub fill_mode: String,
    pub removed_on_completion: bool,
    pub timing_function: CAMediaTimingFunction,
    pub delegate: usize,
}

impl Default for CAAnimation {
    fn default() -> Self {
        Self {
            duration: 0.25,
            begin_time: 0.0,
            speed: 1.0,
            time_offset: 0.0,
            repeat_count: 0.0,
            repeat_duration: 0.0,
            autoreverses: false,
            fill_mode: "removed".into(),
            removed_on_completion: true,
            timing_function: CAMediaTimingFunction::default_curve(),
            delegate: 0,
        }
    }
}

impl CAAnimation {
    /// Compute eased progress in `[0, 1]` at `elapsed` seconds since animation start.
    pub fn normalized_progress(&self, elapsed: f64) -> f64 {
        let dur = if self.duration > 1e-9 { self.duration } else { 0.25 };
        let active = (elapsed - self.begin_time) * (self.speed as f64) + self.time_offset;
        if active <= 0.0 {
            return 0.0;
        }
        let repeats = if self.repeat_count > 0.0 { self.repeat_count as f64 } else { 1.0 };
        let cycle_dur = if self.autoreverses { dur * 2.0 } else { dur };
        let total = if self.repeat_duration > 0.0 {
            self.repeat_duration
        } else {
            dur * repeats * if self.autoreverses { 2.0 } else { 1.0 }
        };
        let clamped = active.min(total);
        let raw_t = if clamped >= total && !self.autoreverses {
            1.0
        } else {
            let phase = clamped % cycle_dur;
            if self.autoreverses && phase > dur {
                1.0 - ((phase - dur) / dur).clamp(0.0, 1.0)
            } else {
                (phase / dur).clamp(0.0, 1.0)
            }
        };
        self.timing_function.evaluate(raw_t)
    }
}

#[derive(Debug, Clone)]
pub struct CABasicAnimation {
    pub base: CAAnimation,
    pub key_path: String,
    pub from_value: Option<AnimValue>,
    pub to_value: Option<AnimValue>,
    pub by_value: Option<AnimValue>,
    pub additive: bool,
    pub cumulative: bool,
}

impl Default for CABasicAnimation {
    fn default() -> Self {
        Self {
            base: CAAnimation::default(),
            key_path: String::new(),
            from_value: None,
            to_value: None,
            by_value: None,
            additive: false,
            cumulative: false,
        }
    }
}

impl CABasicAnimation {
    pub fn with_key_path(key_path: impl Into<String>) -> Self {
        Self { key_path: key_path.into(), ..Self::default() }
    }

    pub fn evaluate_at(&self, elapsed: f64) -> Option<AnimValue> {
        let p = self.base.normalized_progress(elapsed);
        match (&self.from_value, &self.to_value, &self.by_value) {
            (Some(from), Some(to), _) => Some(from.lerp(to, p)),
            (Some(from), None, Some(by)) => {
                let to = from.add_delta(by);
                Some(from.lerp(&to, p))
            }
            (None, Some(to), _) => Some(to.clone()),
            (Some(from), None, None) => Some(from.clone()),
            _ => None,
        }
    }
}

/// QuartzCore `CASpringAnimation` backed by exact analytical damped harmonic oscillator physics:
/// `m * u'' + c * u' + k * u = 0`, where `u(t) = progress(t) - 1`, `u(0) = -1`, `u'(0) = v0`.
#[derive(Debug, Clone)]
pub struct CASpringAnimation {
    pub basic: CABasicAnimation,
    pub mass: f64,
    pub stiffness: f64,
    pub damping: f64,
    pub initial_velocity: f64,
}

impl Default for CASpringAnimation {
    fn default() -> Self {
        Self {
            basic: CABasicAnimation::default(),
            mass: 1.0,
            stiffness: 100.0,
            damping: 10.0,
            initial_velocity: 0.0,
        }
    }
}

impl CASpringAnimation {
    pub fn with_key_path(key_path: impl Into<String>) -> Self {
        Self { basic: CABasicAnimation::with_key_path(key_path), ..Self::default() }
    }

    /// Evaluate spring displacement `u(t) = progress(t) - 1` at time `t >= 0`.
    pub fn displacement(&self, t: f64) -> f64 {
        if t <= 0.0 {
            return -1.0;
        }
        let m = self.mass.max(1e-6);
        let k = self.stiffness.max(1e-6);
        let c = self.damping.max(0.0);
        let v0 = self.initial_velocity;

        let omega0 = (k / m).sqrt();
        let zeta = c / (2.0 * (k * m).sqrt());

        if (zeta - 1.0).abs() < 1e-7 {
            // Critically damped: u(t) = e^(-w0*t) * (A + B*t)
            let a = -1.0;
            let b = v0 - omega0;
            (-omega0 * t).exp() * (a + b * t)
        } else if zeta < 1.0 {
            // Underdamped: u(t) = e^(-zeta*w0*t) * (A*cos(wd*t) + B*sin(wd*t))
            let wd = omega0 * (1.0 - zeta * zeta).sqrt();
            let a = -1.0;
            let b = (v0 - zeta * omega0) / wd;
            (-zeta * omega0 * t).exp() * (a * (wd * t).cos() + b * (wd * t).sin())
        } else {
            // Overdamped: u(t) = c1*e^(r1*t) + c2*e^(r2*t)
            let s = omega0 * (zeta * zeta - 1.0).sqrt();
            let r1 = -zeta * omega0 + s;
            let r2 = -zeta * omega0 - s;
            let c2 = (-r1 - v0) / (2.0 * s);
            let c1 = -1.0 - c2;
            c1 * (r1 * t).exp() + c2 * (r2 * t).exp()
        }
    }

    /// Normalized spring progress: `0.0` at `t = 0`, converging to `1.0` as `t -> infinity`
    /// (with physical overshoot when underdamped or given high initial velocity).
    pub fn evaluate_progress(&self, t: f64) -> f64 {
        1.0 + self.displacement(t)
    }

    /// Interpolate between `from_value` and `to_value` at `elapsed` seconds using spring physics.
    pub fn evaluate_at(&self, elapsed: f64) -> Option<AnimValue> {
        let p = self.evaluate_progress(elapsed);
        match (&self.basic.from_value, &self.basic.to_value, &self.basic.by_value) {
            (Some(from), Some(to), _) => Some(from.lerp(to, p)),
            (Some(from), None, Some(by)) => {
                let to = from.add_delta(by);
                Some(from.lerp(&to, p))
            }
            (None, Some(to), _) => Some(to.clone()),
            _ => None,
        }
    }

    /// Compute estimated settling duration in seconds (when envelope decays within `0.001`),
    /// matching Apple's `CASpringAnimation.settlingDuration`.
    pub fn settling_duration(&self) -> f64 {
        const EPS: f64 = 0.001;
        let m = self.mass.max(1e-6);
        let k = self.stiffness.max(1e-6);
        let c = self.damping;
        if c <= 1e-9 {
            // Undamped harmonic oscillator never settles; return bounded duration.
            return 10.0;
        }
        let omega0 = (k / m).sqrt();
        let zeta = c / (2.0 * (k * m).sqrt());
        let v0 = self.initial_velocity;

        if zeta < 1.0 - 1e-7 {
            let wd = omega0 * (1.0 - zeta * zeta).sqrt();
            let b = (v0 - zeta * omega0) / wd;
            let amp = (1.0 + b * b).sqrt();
            ((amp / EPS).ln() / (zeta * omega0)).max(0.01)
        } else if (zeta - 1.0).abs() <= 1e-7 {
            let b = (v0 - omega0).abs();
            let env = |t: f64| (-omega0 * t).exp() * (1.0 + b * t);
            solve_decay_time(env, EPS, 1.0 / omega0)
        } else {
            let s = omega0 * (zeta * zeta - 1.0).sqrt();
            let r1 = -zeta * omega0 + s;
            let r2 = -zeta * omega0 - s;
            let c2 = ((-r1 - v0) / (2.0 * s)).abs();
            let c1 = (-1.0 - (-r1 - v0) / (2.0 * s)).abs();
            let env = |t: f64| c1 * (r1 * t).exp() + c2 * (r2 * t).exp();
            solve_decay_time(env, EPS, (-1.0 / r1).max(0.01))
        }
    }
}

fn solve_decay_time<F: Fn(f64) -> f64>(envelope: F, eps: f64, initial_step: f64) -> f64 {
    let mut hi = initial_step.max(0.05);
    while envelope(hi) > eps && hi < 60.0 {
        hi *= 2.0;
    }
    let mut lo = 0.0;
    for _ in 0..48 {
        let mid = 0.5 * (lo + hi);
        if envelope(mid) > eps {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    hi.max(0.01)
}

#[derive(Debug, Clone)]
pub struct CAKeyframeAnimation {
    pub base: CAAnimation,
    pub key_path: String,
    pub values: Vec<AnimValue>,
    pub key_times: Vec<f64>,
    pub timing_functions: Vec<CAMediaTimingFunction>,
    pub calculation_mode: String,
    pub path: usize,
}

impl Default for CAKeyframeAnimation {
    fn default() -> Self {
        Self {
            base: CAAnimation::default(),
            key_path: String::new(),
            values: Vec::new(),
            key_times: Vec::new(),
            timing_functions: Vec::new(),
            calculation_mode: "linear".into(),
            path: 0,
        }
    }
}

impl CAKeyframeAnimation {
    pub fn with_key_path(key_path: impl Into<String>) -> Self {
        Self { key_path: key_path.into(), ..Self::default() }
    }

    pub fn evaluate_at(&self, elapsed: f64) -> Option<AnimValue> {
        let n = self.values.len();
        if n == 0 {
            return None;
        }
        if n == 1 {
            return Some(self.values[0].clone());
        }
        let dur = if self.base.duration > 1e-9 { self.base.duration } else { 0.25 };
        let t = (((elapsed - self.base.begin_time) * self.base.speed as f64 + self.base.time_offset) / dur)
            .clamp(0.0, 1.0);

        // Build effective key times (evenly spaced if omitted or mismatched).
        let times: Vec<f64> = if self.key_times.len() == n {
            self.key_times.clone()
        } else {
            (0..n).map(|i| i as f64 / (n - 1) as f64).collect()
        };

        if t <= times[0] {
            return Some(self.values[0].clone());
        }
        if t >= times[n - 1] {
            return Some(self.values[n - 1].clone());
        }
        for i in 0..(n - 1) {
            if t >= times[i] && t <= times[i + 1] {
                let span = (times[i + 1] - times[i]).max(1e-12);
                let local_t = ((t - times[i]) / span).clamp(0.0, 1.0);
                let eased = if let Some(tf) = self.timing_functions.get(i) {
                    tf.evaluate(local_t)
                } else {
                    self.base.timing_function.evaluate(local_t)
                };
                if self.calculation_mode == "discrete" {
                    return Some(self.values[i].clone());
                }
                return Some(self.values[i].lerp(&self.values[i + 1], eased));
            }
        }
        Some(self.values[n - 1].clone())
    }
}

#[derive(Debug, Clone, Default)]
pub struct CAAnimationGroup {
    pub base: CAAnimation,
    pub animations: Vec<usize>,
}

// --- Thread-Local CATransaction Stack ---

#[derive(Debug, Clone)]
pub struct TransactionFrame {
    pub animation_duration: f64,
    pub disable_actions: bool,
    pub timing_function: Option<CAMediaTimingFunction>,
    pub completion_block: usize,
    /// `(block, CATransactionPhase)` registered with `+addCommitHandler:forPhase:`.
    pub commit_handlers: Vec<(usize, i64)>,
}

impl Default for TransactionFrame {
    fn default() -> Self {
        Self {
            animation_duration: 0.25,
            disable_actions: false,
            timing_function: None,
            completion_block: 0,
            commit_handlers: Vec::new(),
        }
    }
}

thread_local! {
    static TX_STACK: RefCell<Vec<TransactionFrame>> = const { RefCell::new(Vec::new()) };
    /// Handlers for the thread's implicit transaction, run at its next flush.
    static IMPLICIT_HANDLERS: RefCell<Vec<(usize, i64)>> = const { RefCell::new(Vec::new()) };
}

/// Serialises tests that commit transactions: publishing is process-wide, so a commit in
/// one test is visible to another test's "nothing new was published" check.
#[cfg(test)]
pub(crate) static PUBLISH_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// `kCATransactionPhasePostCommit`.
const PHASE_POST_COMMIT: i64 = 2;

fn run_block(blk: usize) {
    if blk < 0x1000 {
        return;
    }
    let invoke = unsafe { *((blk as *const usize).add(2)) };
    if invoke >= 0x1000 {
        obuntu_abi_darwin::guest_call::call_c(invoke, &[blk as u64]);
    }
    obuntu_abi_objc::blocks::block_release(blk as *mut std::ffi::c_void);
}

/// Publishes the layer trees with the transaction's commit handlers around it: pre-layout
/// and pre-commit handlers first, post-commit handlers after.
fn commit_with_handlers(handlers: Vec<(usize, i64)>) {
    let (post, pre): (Vec<_>, Vec<_>) = handlers.into_iter().partition(|&(_, p)| p >= PHASE_POST_COMMIT);
    let mut pre = pre;
    pre.sort_by_key(|&(_, p)| p);
    for (b, _) in pre {
        run_block(b);
    }
    crate::ca_context::publish_all_ca_contexts();
    for (b, _) in post {
        run_block(b);
    }
}

/// Thread-local `CATransaction` state machine supporting arbitrarily nested
/// `begin()` / `commit()` transactions.
pub struct CATransaction;

impl CATransaction {
    pub fn begin() {
        TX_STACK.with(|s| s.borrow_mut().push(TransactionFrame::default()));
    }

    /// Pop the top transaction frame, publish active `CAContext` trees, and return its completion block pointer (if any).
    pub fn commit() -> usize {
        let frame = TX_STACK.with(|s| s.borrow_mut().pop());
        let (blk, handlers) = frame.map(|f| (f.completion_block, f.commit_handlers)).unwrap_or_default();
        commit_with_handlers(handlers);
        blk
    }

    pub fn flush() {
        // Explicit flush barrier for implicit animation commits & cross-process CAContext publishing.
        let handlers = IMPLICIT_HANDLERS.with(|h| std::mem::take(&mut *h.borrow_mut()));
        commit_with_handlers(handlers);
    }

    /// `+addCommitHandler:forPhase:`: `blk` must already be a heap copy; it runs once when
    /// the current (or implicit) transaction commits.
    pub fn add_commit_handler(blk: usize, phase: i64) {
        TX_STACK.with(|s| {
            let mut st = s.borrow_mut();
            match st.last_mut() {
                Some(top) => top.commit_handlers.push((blk, phase)),
                None => IMPLICIT_HANDLERS.with(|h| h.borrow_mut().push((blk, phase))),
            }
        });
    }

    pub fn depth() -> usize {
        TX_STACK.with(|s| s.borrow().len())
    }

    pub fn animation_duration() -> f64 {
        TX_STACK.with(|s| {
            s.borrow()
                .last()
                .map(|f| f.animation_duration)
                .unwrap_or(0.25)
        })
    }

    pub fn set_animation_duration(dur: f64) {
        let dur = if dur.is_finite() && dur >= 0.0 { dur } else { 0.25 };
        TX_STACK.with(|s| {
            let mut st = s.borrow_mut();
            if st.is_empty() {
                st.push(TransactionFrame::default());
            }
            if let Some(top) = st.last_mut() {
                top.animation_duration = dur;
            }
        });
    }

    pub fn disable_actions() -> bool {
        TX_STACK.with(|s| s.borrow().last().map(|f| f.disable_actions).unwrap_or(false))
    }

    pub fn set_disable_actions(flag: bool) {
        TX_STACK.with(|s| {
            let mut st = s.borrow_mut();
            if st.is_empty() {
                st.push(TransactionFrame::default());
            }
            if let Some(top) = st.last_mut() {
                top.disable_actions = flag;
            }
        });
    }

    pub fn animation_timing_function() -> Option<CAMediaTimingFunction> {
        TX_STACK.with(|s| s.borrow().last().and_then(|f| f.timing_function))
    }

    pub fn set_animation_timing_function(tf: Option<CAMediaTimingFunction>) {
        TX_STACK.with(|s| {
            let mut st = s.borrow_mut();
            if st.is_empty() {
                st.push(TransactionFrame::default());
            }
            if let Some(top) = st.last_mut() {
                top.timing_function = tf;
            }
        });
    }

    pub fn completion_block() -> usize {
        TX_STACK.with(|s| s.borrow().last().map(|f| f.completion_block).unwrap_or(0))
    }

    pub fn set_completion_block(blk: usize) {
        TX_STACK.with(|s| {
            let mut st = s.borrow_mut();
            if st.is_empty() {
                st.push(TransactionFrame::default());
            }
            if let Some(top) = st.last_mut() {
                top.completion_block = blk;
            }
        });
    }
}

// --- Static QuartzCore String Constants ---

#[repr(transparent)]
pub struct SyncCStrPtr(pub *const u8);
unsafe impl Sync for SyncCStrPtr {}

static K_TF_LINEAR: &[u8] = b"linear\0";
static K_TF_EASE_IN: &[u8] = b"easeIn\0";
static K_TF_EASE_OUT: &[u8] = b"easeOut\0";
static K_TF_EASE_IN_OUT: &[u8] = b"easeInEaseOut\0";
static K_TF_DEFAULT: &[u8] = b"default\0";
static K_FILL_FORWARDS: &[u8] = b"forwards\0";
static K_FILL_BACKWARDS: &[u8] = b"backwards\0";
static K_FILL_BOTH: &[u8] = b"both\0";
static K_FILL_REMOVED: &[u8] = b"removed\0";
static K_TX_DURATION: &[u8] = b"animationDuration\0";
static K_TX_DISABLE_ACTIONS: &[u8] = b"disableActions\0";
static K_TX_TIMING_FN: &[u8] = b"animationTimingFunction\0";
static K_TX_COMPLETION: &[u8] = b"completionBlock\0";

#[allow(non_upper_case_globals)]
pub static kCAMediaTimingFunctionLinear: SyncCStrPtr = SyncCStrPtr(K_TF_LINEAR.as_ptr());
#[allow(non_upper_case_globals)]
pub static kCAMediaTimingFunctionEaseIn: SyncCStrPtr = SyncCStrPtr(K_TF_EASE_IN.as_ptr());
#[allow(non_upper_case_globals)]
pub static kCAMediaTimingFunctionEaseOut: SyncCStrPtr = SyncCStrPtr(K_TF_EASE_OUT.as_ptr());
#[allow(non_upper_case_globals)]
pub static kCAMediaTimingFunctionEaseInEaseOut: SyncCStrPtr = SyncCStrPtr(K_TF_EASE_IN_OUT.as_ptr());
#[allow(non_upper_case_globals)]
pub static kCAMediaTimingFunctionDefault: SyncCStrPtr = SyncCStrPtr(K_TF_DEFAULT.as_ptr());
#[allow(non_upper_case_globals)]
pub static kCAFillModeForwards: SyncCStrPtr = SyncCStrPtr(K_FILL_FORWARDS.as_ptr());
#[allow(non_upper_case_globals)]
pub static kCAFillModeBackwards: SyncCStrPtr = SyncCStrPtr(K_FILL_BACKWARDS.as_ptr());
#[allow(non_upper_case_globals)]
pub static kCAFillModeBoth: SyncCStrPtr = SyncCStrPtr(K_FILL_BOTH.as_ptr());
#[allow(non_upper_case_globals)]
pub static kCAFillModeRemoved: SyncCStrPtr = SyncCStrPtr(K_FILL_REMOVED.as_ptr());
#[allow(non_upper_case_globals)]
pub static kCATransactionAnimationDuration: SyncCStrPtr = SyncCStrPtr(K_TX_DURATION.as_ptr());
#[allow(non_upper_case_globals)]
pub static kCATransactionDisableActions: SyncCStrPtr = SyncCStrPtr(K_TX_DISABLE_ACTIONS.as_ptr());
#[allow(non_upper_case_globals)]
pub static kCATransactionAnimationTimingFunction: SyncCStrPtr = SyncCStrPtr(K_TX_TIMING_FN.as_ptr());
#[allow(non_upper_case_globals)]
pub static kCATransactionCompletionBlock: SyncCStrPtr = SyncCStrPtr(K_TX_COMPLETION.as_ptr());

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let entries: &[(&'static str, usize)] = &[
        ("_CACurrentMediaTime", CACurrentMediaTime as *const () as usize),
        ("_kCAMediaTimingFunctionLinear", &kCAMediaTimingFunctionLinear as *const _ as usize),
        ("_kCAMediaTimingFunctionEaseIn", &kCAMediaTimingFunctionEaseIn as *const _ as usize),
        ("_kCAMediaTimingFunctionEaseOut", &kCAMediaTimingFunctionEaseOut as *const _ as usize),
        ("_kCAMediaTimingFunctionEaseInEaseOut", &kCAMediaTimingFunctionEaseInEaseOut as *const _ as usize),
        ("_kCAMediaTimingFunctionDefault", &kCAMediaTimingFunctionDefault as *const _ as usize),
        ("_kCAFillModeForwards", &kCAFillModeForwards as *const _ as usize),
        ("_kCAFillModeBackwards", &kCAFillModeBackwards as *const _ as usize),
        ("_kCAFillModeBoth", &kCAFillModeBoth as *const _ as usize),
        ("_kCAFillModeRemoved", &kCAFillModeRemoved as *const _ as usize),
        ("_kCATransactionAnimationDuration", &kCATransactionAnimationDuration as *const _ as usize),
        ("_kCATransactionDisableActions", &kCATransactionDisableActions as *const _ as usize),
        ("_kCATransactionAnimationTimingFunction", &kCATransactionAnimationTimingFunction as *const _ as usize),
        ("_kCATransactionCompletionBlock", &kCATransactionCompletionBlock as *const _ as usize),
    ];
    for &(k, v) in entries {
        syms.insert(k, v);
    }
}
