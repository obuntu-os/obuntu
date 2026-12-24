//! A picture as the steps that make it, and drawing a part of it. Nothing is worked out before a
//! part is asked for, and then only what that part needs.
//!
//! y counts up, a pixel's middle is at a half, and colours are linear with their cover in them,
//! unless the context works without colour spaces.

use std::sync::Arc;

pub type Rgba = [f32; 4];

/// A part of the plane, in whole pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}
impl Part {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Part {
        Part { x, y, w: w.max(0), h: h.max(0) }
    }
    fn wider(self, by: (i32, i32)) -> Part {
        Part::new(self.x - by.0, self.y - by.1, self.w + 2 * by.0, self.h + 2 * by.1)
    }
    fn both(self, o: Part) -> Part {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        Part::new(x, y, (self.x + self.w).min(o.x + o.w) - x, (self.y + self.h).min(o.y + o.h) - y)
    }
    pub fn is_empty(&self) -> bool {
        self.w == 0 || self.h == 0
    }
}
/// Where a picture has something: x, y, width and height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}
/// As far as Core Image's infinite pictures go.
const FAR: f64 = 8.988_465_674_311_579e307;
impl Area {
    pub const NOTHING: Area = Area { x: 0.0, y: 0.0, w: 0.0, h: 0.0 };
    pub const EVERYWHERE: Area = Area { x: -FAR, y: -FAR, w: f64::MAX, h: f64::MAX };
    pub fn new(x: f64, y: f64, w: f64, h: f64) -> Area {
        // From the other corner is the same place.
        Area { x: if w < 0.0 { x + w } else { x }, y: if h < 0.0 { y + h } else { y }, w: w.abs(), h: h.abs() }
    }
    pub fn is_everywhere(&self) -> bool {
        self.w >= FAR || self.h >= FAR
    }
    pub fn is_empty(&self) -> bool {
        !(self.w > 0.0 && self.h > 0.0)
    }
    pub fn both(self, o: Area) -> Area {
        if self.is_everywhere() {
            return o;
        }
        if o.is_everywhere() {
            return self;
        }
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        let (w, h) = ((self.x + self.w).min(o.x + o.w) - x, (self.y + self.h).min(o.y + o.h) - y);
        if w > 0.0 && h > 0.0 { Area { x, y, w, h } } else { Area::NOTHING }
    }
    pub fn either(self, o: Area) -> Area {
        if self.is_empty() || o.is_everywhere() {
            return o;
        }
        if o.is_empty() || self.is_everywhere() {
            return self;
        }
        let (x, y) = (self.x.min(o.x), self.y.min(o.y));
        Area { x, y, w: (self.x + self.w).max(o.x + o.w) - x, h: (self.y + self.h).max(o.y + o.h) - y }
    }
    fn wider(self, by: (f64, f64)) -> Area {
        if self.is_everywhere() || self.is_empty() { self } else { Area { x: self.x - by.0, y: self.y - by.1, w: self.w + 2.0 * by.0, h: self.h + 2.0 * by.1 } }
    }
    /// The whole pixels it touches.
    pub fn part(&self) -> Part {
        let c = |v: f64| v.clamp(-1e9, 1e9);
        let (x0, y0) = (c(self.x).floor(), c(self.y).floor());
        let (x1, y1) = (c(self.x + self.w).ceil(), c(self.y + self.h).ceil());
        Part::new(x0 as i32, y0 as i32, (x1 - x0).min(i32::MAX as f64) as i32, (y1 - y0).min(i32::MAX as f64) as i32)
    }
    fn around(points: [(f64, f64); 4]) -> Area {
        let least = |f: fn(&(f64, f64)) -> f64| points.iter().map(f).fold(f64::INFINITY, f64::min);
        let most = |f: fn(&(f64, f64)) -> f64| points.iter().map(f).fold(f64::NEG_INFINITY, f64::max);
        let (x, y) = (least(|p| p.0), least(|p| p.1));
        Area { x, y, w: most(|p| p.0) - x, h: most(|p| p.1) - y }
    }
    fn corners(&self) -> [(f64, f64); 4] {
        [(self.x, self.y), (self.x + self.w, self.y), (self.x + self.w, self.y + self.h), (self.x, self.y + self.h)]
    }
}

/// Pixels of a part, the lowest row first.
#[derive(Clone, Debug)]
pub struct Pixels {
    pub part: Part,
    pub all: Vec<Rgba>,
}
impl Pixels {
    pub fn clear(part: Part) -> Pixels {
        Pixels { part, all: vec![[0.0; 4]; part.w as usize * part.h as usize] }
    }
    /// The pixel at a place, clear outside.
    fn at(&self, x: i32, y: i32) -> Rgba {
        let (i, j) = (x - self.part.x, y - self.part.y);
        if i < 0 || j < 0 || i >= self.part.w || j >= self.part.h { [0.0; 4] } else { self.all[j as usize * self.part.w as usize + i as usize] }
    }
    /// Between the four around a point.
    fn between(&self, x: f64, y: f64) -> Rgba {
        let (x, y) = (x - 0.5, y - 0.5);
        let (i, j) = (x.floor(), y.floor());
        let (a, b) = ((x - i) as f32, (y - j) as f32);
        let (i, j) = (i as i32, j as i32);
        let row = |j| mix(self.at(i, j), self.at(i + 1, j), a);
        mix(row(j), row(j + 1), b)
    }
    fn fill(part: Part, f: impl Fn(i32, i32) -> Rgba + Sync) -> Pixels {
        let mut p = Pixels::clear(part);
        by_rows(&mut p.all, part.w as usize, |j, row| {
            for (i, to) in row.iter_mut().enumerate() {
                *to = f(part.x + i as i32, part.y + j as i32);
            }
        });
        p
    }
}
/// Works on rows on as many processors as it is worth.
fn by_rows(all: &mut [Rgba], w: usize, f: impl Fn(usize, &mut [Rgba]) + Sync) {
    if all.is_empty() || w == 0 {
        return;
    }
    const WORTH: usize = 16_384;
    let most = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8);
    let n = (all.len() / WORTH).clamp(1, most);
    let rows = (all.len() / w).div_ceil(n);
    if n == 1 {
        all.chunks_mut(w).enumerate().for_each(|(j, r)| f(j, r));
        return;
    }
    std::thread::scope(|s| {
        for (k, some) in all.chunks_mut(rows * w).enumerate() {
            let f = &f;
            s.spawn(move || some.chunks_mut(w).enumerate().for_each(|(j, r)| f(k * rows + j, r)));
        }
    });
}
pub fn mix(a: Rgba, b: Rgba, t: f32) -> Rgba {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

/// How a context has colours while it works.
#[derive(Clone, Copy, Debug)]
pub struct Work {
    pub linear: bool,
}
pub fn to_linear(c: f32) -> f32 {
    let a = c.abs();
    let v = if a <= 0.040_45 { a / 12.92 } else { ((a + 0.055) / 1.055).powf(2.4) };
    v.copysign(c)
}
pub fn from_linear(c: f32) -> f32 {
    let a = c.abs();
    let v = if a <= 0.003_130_8 { a * 12.92 } else { 1.055 * a.powf(1.0 / 2.4) - 0.055 };
    v.copysign(c)
}
/// Without its cover in it, for what looks at the colour itself.
pub fn plain(c: Rgba) -> Rgba {
    if c[3].abs() < 1e-6 { [0.0; 4] } else { [c[0] / c[3], c[1] / c[3], c[2] / c[3], c[3]] }
}
pub fn covered(c: Rgba) -> Rgba {
    [c[0] * c[3], c[1] * c[3], c[2] * c[3], c[3]]
}
impl Work {
    /// A colour as people write it, without its cover in it, as this works with it.
    pub fn colour(&self, c: Rgba) -> Rgba {
        let f = |v| if self.linear { to_linear(v) } else { v };
        covered([f(c[0]), f(c[1]), f(c[2]), c[3]])
    }
}

/// What a picture is read from: eight bits each, without the cover in them, the top row first.
pub struct Source {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
    /// Numbers that are no colours stay as they are.
    pub is_colour: bool,
}
type OfColour = dyn Fn(Rgba, Work) -> Rgba + Send + Sync;
type OfPlace = dyn Fn(f64, f64, Work) -> Rgba + Send + Sync;
type OfTwo = fn(Rgba, Rgba) -> Rgba;

pub enum Step {
    Nothing,
    Picture(Source),
    /// Every pixel by its place.
    Made(Area, Box<OfPlace>),
    /// Places are turned back to where they were before: `x = a x + c y + tx`, and the area after.
    Moved { of: Image, back: [f64; 6], forth: [f64; 6], nearest: bool },
    /// The same for a picture seen from the side.
    Tilted { of: Image, back: [f64; 9], area: Area },
    Cut(Image, Area),
    /// The edge goes on for ever.
    Held(Image, Area),
    Colours(Image, Box<OfColour>),
    /// One over another.
    Two(Image, Image, OfTwo),
    /// The first where the third has something, and the second elsewhere.
    Masked { over: Image, under: Image, mask: Image, of: fn(Rgba) -> f32 },
    Blurred(Image, f64, f64),
    /// Each pixel is the mean of those around it.
    Boxed(Image, i32),
    /// The most or the least of those around.
    Spread(Image, i32, bool),
    /// What is finer than a blur, made stronger.
    Sharper { of: Image, blurred: Image, amount: f32, only_light: bool },
    /// One pixel for a whole area.
    Summed(Image, Area, Sum),
    Blocks { of: Image, size: f64, centre: (f64, f64) },
    /// Each pixel from nine or more around it.
    Woven { of: Image, w: i32, h: i32, by: Vec<f32>, bias: f32 },
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Sum {
    Mean,
    Most,
    Least,
}
pub type Image = Arc<Step>;

/// Row by row, as a matrix takes a point: a, b, c, d, tx, ty.
pub fn turn(m: [f64; 6], x: f64, y: f64) -> (f64, f64) {
    (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
}
pub fn turned_back(m: [f64; 6]) -> Option<[f64; 6]> {
    let d = m[0] * m[3] - m[1] * m[2];
    (d.abs() > 1e-12).then(|| [m[3] / d, -m[1] / d, -m[2] / d, m[0] / d, (m[2] * m[5] - m[3] * m[4]) / d, (m[1] * m[4] - m[0] * m[5]) / d])
}
pub fn moved(of: Image, forth: [f64; 6], nearest: bool) -> Image {
    match turned_back(forth) {
        Some(back) => Arc::new(Step::Moved { of, back, forth, nearest }),
        None => Arc::new(Step::Nothing),
    }
}
pub fn cut(of: Image, a: Area) -> Image {
    Arc::new(Step::Cut(of, a))
}

impl Step {
    pub fn area(&self) -> Area {
        match self {
            Step::Nothing => Area::NOTHING,
            Step::Picture(s) => Area::new(0.0, 0.0, s.w as f64, s.h as f64),
            Step::Made(a, _) => *a,
            Step::Tilted { area, .. } => *area,
            Step::Moved { of, forth, .. } => {
                let a = of.area();
                if a.is_everywhere() || a.is_empty() { a } else { Area::around(a.corners().map(|p| turn(*forth, p.0, p.1))) }
            }
            Step::Cut(of, a) => of.area().both(*a),
            Step::Held(..) => Area::EVERYWHERE,
            Step::Colours(of, _) | Step::Blocks { of, .. } => of.area(),
            Step::Two(a, b, _) => a.area().either(b.area()),
            Step::Masked { over, under, .. } => over.area().either(under.area()),
            Step::Blurred(of, x, y) => of.area().wider((reach(*x) as f64, reach(*y) as f64)),
            Step::Boxed(of, r) | Step::Spread(of, r, _) => of.area().wider((*r as f64, *r as f64)),
            Step::Sharper { of, .. } => of.area(),
            Step::Summed(..) => Area::new(0.0, 0.0, 1.0, 1.0),
            Step::Woven { of, w, h, .. } => of.area().wider(((w / 2) as f64, (h / 2) as f64)),
        }
    }
    /// The pixels of a part, all of which there are.
    pub fn draw(&self, part: Part, work: Work) -> Pixels {
        let there = self.area();
        let asked = part;
        // What is outside needs no work.
        let part = if there.is_everywhere() { part } else { part.both(there.part()) };
        if part.is_empty() {
            return Pixels::clear(asked);
        }
        let p = self.pixels(part, work);
        if part == asked {
            return p;
        }
        Pixels::fill(asked, |x, y| p.at(x, y))
    }
    fn pixels(&self, part: Part, work: Work) -> Pixels {
        match self {
            Step::Nothing => Pixels::clear(part),
            Step::Picture(s) => {
                let table: Vec<f32> = (0..256).map(|v| if work.linear && s.is_colour { to_linear(v as f32 / 255.0) } else { v as f32 / 255.0 }).collect();
                Pixels::fill(part, |x, y| {
                    let i = ((s.h as i32 - 1 - y) as usize * s.w as usize + x as usize) * 4;
                    let p = &s.rgba[i..i + 4];
                    covered([table[p[0] as usize], table[p[1] as usize], table[p[2] as usize], p[3] as f32 / 255.0])
                })
            }
            Step::Made(_, f) => Pixels::fill(part, |x, y| f(x as f64 + 0.5, y as f64 + 0.5, work)),
            Step::Moved { of, back, forth, nearest } => {
                // Whole pixels to whole pixels are not mixed.
                if let [1.0, 0.0, 0.0, 1.0, tx, ty] = *forth {
                    if tx.fract() == 0.0 && ty.fract() == 0.0 {
                        let mut p = of.draw(Part::new(part.x - tx as i32, part.y - ty as i32, part.w, part.h), work);
                        p.part = part;
                        return p;
                    }
                }
                let from = Area::new(part.x as f64, part.y as f64, part.w as f64, part.h as f64);
                let needs = Area::around(from.corners().map(|p| turn(*back, p.0, p.1))).wider((1.0, 1.0));
                // Much smaller than it was: means of its pixels, or it would be some of them only.
                let step = |a: f64, b: f64| a.hypot(b);
                let (sx, sy) = (step(back[0], back[1]), step(back[2], back[3]));
                let p = of.draw(needs.part(), work);
                if *nearest {
                    return Pixels::fill(part, |x, y| {
                        let (u, v) = turn(*back, x as f64 + 0.5, y as f64 + 0.5);
                        p.at(u.floor() as i32, v.floor() as i32)
                    });
                }
                let (nx, ny) = ((sx.ceil() as i32).clamp(1, 64), (sy.ceil() as i32).clamp(1, 64));
                Pixels::fill(part, |x, y| {
                    let mut sum = [0f32; 4];
                    for j in 0..ny {
                        for i in 0..nx {
                            let (u, v) = turn(*back, x as f64 + (i as f64 + 0.5) / nx as f64, y as f64 + (j as f64 + 0.5) / ny as f64);
                            let c = p.between(u, v);
                            sum.iter_mut().zip(c).for_each(|(s, c)| *s += c);
                        }
                    }
                    sum.map(|s| s / (nx * ny) as f32)
                })
            }
            Step::Tilted { of, back, .. } => {
                let p = of.draw(of.area().part(), work);
                let b = back;
                Pixels::fill(part, |x, y| {
                    let mut sum = [0f32; 4];
                    // Four points of each pixel, for smooth edges.
                    for (i, j) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
                        let (x, y) = (x as f64 + i, y as f64 + j);
                        let w = b[6] * x + b[7] * y + b[8];
                        if w <= 0.0 {
                            continue;
                        }
                        let c = p.between((b[0] * x + b[1] * y + b[2]) / w, (b[3] * x + b[4] * y + b[5]) / w);
                        sum.iter_mut().zip(c).for_each(|(s, c)| *s += c * 0.25);
                    }
                    sum
                })
            }
            Step::Cut(of, a) => {
                let whole = [a.x, a.y, a.w, a.h].iter().all(|v| v.fract() == 0.0) || a.is_everywhere();
                let p = of.draw(part, work);
                if whole {
                    return p;
                }
                // A pixel that is cut has as much as is left of it.
                let left = |at: i32, from: f64, long: f64| ((at as f64 + 1.0).min(from + long) - (at as f64).max(from)).clamp(0.0, 1.0) as f32;
                Pixels::fill(part, |x, y| p.at(x, y).map(|c| c * left(x, a.x, a.w) * left(y, a.y, a.h)))
            }
            Step::Held(of, a) => {
                let e = a.part();
                if e.is_empty() {
                    return Pixels::clear(part);
                }
                let inside = |x: i32, y: i32| (x.clamp(e.x, e.x + e.w - 1), y.clamp(e.y, e.y + e.h - 1));
                let ((x0, y0), (x1, y1)) = (inside(part.x, part.y), inside(part.x + part.w - 1, part.y + part.h - 1));
                let p = of.draw(Part::new(x0, y0, x1 - x0 + 1, y1 - y0 + 1), work);
                Pixels::fill(part, |x, y| {
                    let (x, y) = inside(x, y);
                    p.at(x, y)
                })
            }
            Step::Colours(of, f) => {
                let mut p = of.draw(part, work);
                by_rows(&mut p.all, part.w as usize, |_, row| row.iter_mut().for_each(|c| *c = f(*c, work)));
                p
            }
            Step::Two(a, b, f) => {
                let (mut a, b) = (a.draw(part, work), b.draw(part, work));
                a.all.iter_mut().zip(&b.all).for_each(|(a, b)| *a = f(*a, *b));
                a
            }
            Step::Masked { over, under, mask, of } => {
                let (mut a, b, m) = (over.draw(part, work), under.draw(part, work), mask.draw(part, work));
                a.all.iter_mut().zip(b.all.iter().zip(&m.all)).for_each(|(a, (b, m))| *a = mix(*b, *a, of(*m).clamp(0.0, 1.0)));
                a
            }
            Step::Blurred(of, x, y) => {
                let p = of.draw(part.wider((reach(*x), reach(*y))), work);
                along_x(along_y(p, *y), *x, part)
            }
            Step::Boxed(of, r) => {
                let p = of.draw(part.wider((*r, *r)), work);
                let k = vec![1.0 / (2 * r + 1) as f32; (2 * r + 1) as usize];
                let half = weave_y(&p, &k, Part::new(p.part.x, part.y, p.part.w, part.h));
                weave_x(&half, &k, part)
            }
            Step::Spread(of, r, most) => {
                let p = of.draw(part.wider((*r, *r)), work);
                let pick = |a: Rgba, b: Rgba| std::array::from_fn(|i| if *most { a[i].max(b[i]) } else { a[i].min(b[i]) });
                Pixels::fill(part, |x, y| {
                    let mut c = p.at(x, y);
                    for j in -r..=*r {
                        let w = ((r * r - j * j) as f64).sqrt() as i32;
                        for i in -w..=w {
                            c = pick(c, p.at(x + i, y + j));
                        }
                    }
                    c
                })
            }
            Step::Sharper { of, blurred, amount, only_light } => {
                let (mut a, b) = (of.draw(part, work), blurred.draw(part, work));
                a.all.iter_mut().zip(&b.all).for_each(|(a, b)| {
                    let more: [f32; 3] = if *only_light { [light(*a) - light(*b); 3] } else { [a[0] - b[0], a[1] - b[1], a[2] - b[2]] };
                    (0..3).for_each(|i| a[i] = (a[i] + more[i] * amount).max(0.0));
                });
                a
            }
            Step::Summed(of, a, how) => {
                let a = if of.area().is_everywhere() { *a } else { a.both(of.area()) };
                let p = of.draw(a.part(), work);
                let first = p.all.first().copied().unwrap_or_default();
                let c = match how {
                    Sum::Mean => {
                        let sum = p.all.iter().fold([0f64; 4], |s, c| std::array::from_fn(|i| s[i] + c[i] as f64));
                        sum.map(|s| (s / p.all.len().max(1) as f64) as f32)
                    }
                    Sum::Most => p.all.iter().fold(first, |m, c| std::array::from_fn(|i| m[i].max(c[i]))),
                    Sum::Least => p.all.iter().fold(first, |m, c| std::array::from_fn(|i| m[i].min(c[i]))),
                };
                Pixels::fill(part, |_, _| c)
            }
            Step::Blocks { of, size, centre } => {
                let size = size.max(1.0);
                let block = |v: f64, c: f64| (((v - c) / size + 0.5).floor() * size + c, size);
                let all = Area::new(part.x as f64, part.y as f64, part.w as f64, part.h as f64).wider((size, size));
                let p = of.draw(all.part(), work);
                Pixels::fill(part, |x, y| {
                    let ((bx, _), (by, _)) = (block(x as f64 + 0.5, centre.0), block(y as f64 + 0.5, centre.1));
                    p.at(bx.floor() as i32, by.floor() as i32)
                })
            }
            Step::Woven { of, w, h, by, bias } => {
                let p = of.draw(part.wider((w / 2, h / 2)), work);
                Pixels::fill(part, |x, y| {
                    let mut c = [*bias; 4];
                    for j in 0..*h {
                        for i in 0..*w {
                            let k = by[(j * w + i) as usize];
                            let q = p.at(x - w / 2 + i, y - h / 2 + j);
                            c.iter_mut().zip(q).for_each(|(c, q)| *c += q * k);
                        }
                    }
                    c
                })
            }
        }
    }
}
/// How bright a colour is to the eye.
pub fn light(c: Rgba) -> f32 {
    0.2125 * c[0] + 0.7154 * c[1] + 0.0721 * c[2]
}

// ---------------------------------------------------------------- Blurs

/// How far from a pixel a blur still takes something.
fn reach(sigma: f64) -> i32 {
    if sigma <= 0.0 { 0 } else { (sigma * 3.0).ceil().min(3000.0) as i32 }
}
fn bell(sigma: f64) -> Vec<f32> {
    let r = reach(sigma);
    let all: Vec<f64> = (-r..=r).map(|i| (-(i * i) as f64 / (2.0 * sigma * sigma)).exp()).collect();
    let sum: f64 = all.iter().sum();
    all.iter().map(|v| (v / sum) as f32).collect()
}
fn along_x(p: Pixels, sigma: f64, part: Part) -> Pixels {
    if sigma <= 0.0 { Pixels::fill(part, |x, y| p.at(x, y)) } else { weave_x(&p, &bell(sigma), part) }
}
fn along_y(p: Pixels, sigma: f64) -> Pixels {
    if sigma <= 0.0 {
        return p;
    }
    let r = reach(sigma);
    let part = Part::new(p.part.x, p.part.y + r, p.part.w, p.part.h - 2 * r);
    weave_y(&p, &bell(sigma), part)
}
fn weave_x(p: &Pixels, k: &[f32], part: Part) -> Pixels {
    let mut out = Pixels::clear(part);
    let r = k.len() as i32 / 2;
    let w = p.part.w as usize;
    by_rows(&mut out.all, part.w as usize, |j, row| {
        let from = ((part.y - p.part.y) as usize + j) * w;
        let line = &p.all[from..from + w];
        let left = (part.x - r - p.part.x) as usize;
        for (i, to) in row.iter_mut().enumerate() {
            let mut c = [0f32; 4];
            for (q, k) in line[left + i..].iter().zip(k) {
                (0..4).for_each(|n| c[n] += q[n] * k);
            }
            *to = c;
        }
    });
    out
}
fn weave_y(p: &Pixels, k: &[f32], part: Part) -> Pixels {
    let mut out = Pixels::clear(part);
    let r = k.len() as i32 / 2;
    let w = p.part.w as usize;
    by_rows(&mut out.all, part.w as usize, |j, row| {
        let first = (part.y - r - p.part.y) as usize + j;
        for (n, k) in k.iter().enumerate() {
            let from = (first + n) * w;
            for (to, q) in row.iter_mut().zip(&p.all[from..from + w]) {
                (0..4).for_each(|i| to[i] += q[i] * k);
            }
        }
    });
    out
}

/// Eight bits each and the top row first, as pictures are kept: without their cover in them,
/// unless that is asked for.
pub fn bytes(p: &Pixels, work: Work, with_cover: bool) -> Vec<u8> {
    let w = p.part.w as usize;
    let mut out = vec![0u8; p.all.len() * 4];
    if w == 0 {
        return out;
    }
    let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    for (row, to) in p.all.chunks(w).rev().zip(out.chunks_mut(w * 4)) {
        for (c, to) in row.iter().zip(to.chunks_mut(4)) {
            let a = c[3].clamp(0.0, 1.0);
            let c = plain([c[0], c[1], c[2], a]);
            let f = |v: f32| if work.linear { from_linear(v) } else { v }.clamp(0.0, 1.0) * if with_cover { a } else { 1.0 };
            to.copy_from_slice(&[b(f(c[0])), b(f(c[1])), b(f(c[2])), b(a)]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: Work = Work { linear: false };
    fn picture(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4]) -> Image {
        Arc::new(Step::Picture(Source { w, h, rgba: (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).flat_map(|(x, y)| f(x, y)).collect(), is_colour: true }))
    }
    #[test]
    fn a_picture_comes_out_as_it_went_in() {
        let of = |x: u32, y: u32| [(x * 60) as u8, (y * 50) as u8, 7, 255];
        let i = picture(4, 5, of);
        for linear in [false, true] {
            let work = Work { linear };
            let b = bytes(&i.draw(i.area().part(), work), work, false);
            assert_eq!(b, (0..5).flat_map(|y| (0..4).flat_map(move |x| of(x, y))).collect::<Vec<_>>());
        }
        // One pixel around it is clear, and the lowest row is the last one.
        let p = i.draw(Part::new(-1, 0, 2, 1), PLAIN);
        assert_eq!((p.all[0], bytes(&p, PLAIN, false)[4..8].to_vec()), ([0.0; 4], vec![0, 200, 7, 255]));
    }
    #[test]
    fn moving_cutting_and_holding_say_where_they_are() {
        let i = picture(10, 10, |_, _| [255; 4]);
        let m = moved(i.clone(), [2.0, 0.0, 0.0, 3.0, 5.0, -5.0], false);
        assert_eq!(m.area(), Area::new(5.0, -5.0, 20.0, 30.0));
        let p = m.draw(Part::new(4, 0, 3, 1), PLAIN);
        assert!(p.all[0][0] == 0.0 && p.all[1][0] > 0.7 && p.all[2][0] > 0.99, "{p:?}");
        let c = cut(i.clone(), Area::new(8.0, 8.0, 50.0, 50.0));
        assert_eq!(c.area(), Area::new(8.0, 8.0, 2.0, 2.0));
        let h = Step::Held(i.clone(), i.area());
        assert!(h.area().is_everywhere());
        assert_eq!(h.draw(Part::new(-100, 500, 1, 1), PLAIN).all[0], [1.0; 4]);
        // A tenth of the size is the mean of what was there.
        let half = picture(100, 100, |x, _| if x % 2 == 0 { [255; 4] } else { [0, 0, 0, 255] });
        let small = moved(half, [0.1, 0.0, 0.0, 0.1, 0.0, 0.0], false);
        assert!((small.draw(Part::new(4, 4, 1, 1), PLAIN).all[0][0] - 0.5).abs() < 0.02);
    }
    #[test]
    fn a_blur_keeps_all_there_is_and_spreads_it() {
        let i = picture(1, 1, |_, _| [255; 4]);
        let b = Step::Blurred(i, 4.0, 4.0);
        let p = b.draw(b.area().part(), PLAIN);
        let sum: f32 = p.all.iter().map(|c| c[3]).sum();
        assert!((sum - 1.0).abs() < 0.01, "{sum}");
        let (mid, off) = (p.at(0, 0)[3], p.at(4, 0)[3]);
        assert!((off / mid - (-0.5f32).exp()).abs() < 0.01, "{}", off / mid);
        // A part of it is the same as the whole there.
        assert_eq!(b.draw(Part::new(3, 2, 1, 1), PLAIN).all[0], p.at(3, 2));
    }
}
