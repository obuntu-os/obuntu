//! Antialiased polygon coverage: filled paths and stroke outlines, in device pixels.

type Point = (f64, f64);

/// One closed or open run of points of a flattened path.
#[derive(Debug, Clone, Default)]
pub struct Subpath {
    pub points: Vec<Point>,
    pub closed: bool,
}

/// How overlapping parts of a path combine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FillRule {
    NonZero,
    EvenOdd,
}

/// Lines sampled per pixel row; along a line, coverage is exact.
const LINES: usize = 8;

struct Edge {
    top: f64,
    bottom: f64,
    x_at_top: f64,
    slope: f64,
    direction: i32,
}

/// Calls `emit(x, y, coverage)` for each pixel of a `width` by `height` area that the
/// polygons touch.
pub fn fill(polygons: &[Subpath], rule: FillRule, width: u32, height: u32, mut emit: impl FnMut(i32, i32, f32)) {
    let mut edges = Vec::new();
    for p in polygons {
        let n = p.points.len();
        for i in 0..n {
            let ((x0, y0), (x1, y1)) = (p.points[i], p.points[(i + 1) % n]);
            if y0 == y1 || ![x0, y0, x1, y1].iter().all(|v| v.is_finite()) {
                continue;
            }
            let slope = (x1 - x0) / (y1 - y0);
            edges.push(if y0 < y1 {
                Edge { top: y0, bottom: y1, x_at_top: x0, slope, direction: 1 }
            } else {
                Edge { top: y1, bottom: y0, x_at_top: x1, slope, direction: -1 }
            });
        }
    }
    if edges.is_empty() || width == 0 {
        return;
    }
    edges.sort_by(|a, b| a.top.total_cmp(&b.top));
    let first = edges[0].top.floor().max(0.0) as i32;
    let last = edges.iter().map(|e| e.bottom).fold(f64::MIN, f64::max).ceil().min(height as f64) as i32;
    let mut row = vec![0f32; width as usize];
    let mut active: Vec<usize> = Vec::new();
    let mut next = 0;
    let mut crossings: Vec<(f64, i32)> = Vec::new();
    for y in first..last {
        while next < edges.len() && edges[next].top < (y + 1) as f64 {
            active.push(next);
            next += 1;
        }
        active.retain(|&i| edges[i].bottom > y as f64);
        let (mut left, mut right) = (usize::MAX, 0usize);
        for line in 0..LINES {
            let sy = y as f64 + (line as f64 + 0.5) / LINES as f64;
            crossings.clear();
            for &i in &active {
                let e = &edges[i];
                if e.top <= sy && sy < e.bottom {
                    crossings.push((e.x_at_top + (sy - e.top) * e.slope, e.direction));
                }
            }
            crossings.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut winding = 0;
            for pair in crossings.windows(2) {
                winding += pair[0].1;
                let inside = match rule {
                    FillRule::NonZero => winding != 0,
                    FillRule::EvenOdd => winding & 1 != 0,
                };
                let (a, b) = (pair[0].0.max(0.0), pair[1].0.min(width as f64));
                if inside && b > a {
                    let (ia, ib) = (a as usize, (b.ceil() as usize).min(width as usize));
                    left = left.min(ia);
                    right = right.max(ib);
                    for (x, c) in row[ia..ib].iter_mut().enumerate() {
                        let px = (ia + x) as f64;
                        *c += (b.min(px + 1.0) - a.max(px)) as f32 / LINES as f32;
                    }
                }
            }
        }
        if left < right {
            for (x, c) in row[left..right].iter_mut().enumerate() {
                if *c > 0.0 {
                    emit((left + x) as i32, y, c.min(1.0));
                }
                *c = 0.0;
            }
        }
    }
}

/// `CGLineCap` and `CGLineJoin`: butt/miter 0, round 1, square/bevel 2.
#[derive(Debug, Clone, Copy)]
pub struct StrokeStyle {
    pub width: f64,
    pub cap: i32,
    pub join: i32,
    pub miter_limit: f64,
}

/// A path cut into dashes: `lengths` are those of dashes and gaps in turn, `phase` how far into
/// them each part of the path begins.
pub fn dashed(path: &[Subpath], lengths: &[f64], phase: f64) -> Vec<Subpath> {
    let total: f64 = lengths.iter().sum();
    // An odd number of lengths swaps dashes and gaps each time round.
    let turn = if lengths.len() % 2 == 1 { total * 2.0 } else { total };
    if total <= 0.05 {
        return path.to_vec();
    }
    let mut out = Vec::new();
    for sub in path {
        let (mut i, mut left) = (0, phase.rem_euclid(turn));
        while left >= lengths[i % lengths.len()] {
            left -= lengths[i % lengths.len()];
            i += 1;
        }
        let mut left = lengths[i % lengths.len()] - left;
        let mut points = sub.points.clone();
        if sub.closed {
            points.extend(sub.points.first().copied());
        }
        let mut dash = if i % 2 == 0 { points.first().map(|&p| vec![p]).unwrap_or_default() } else { Vec::new() };
        for pair in points.windows(2) {
            let (mut a, b) = (pair[0], pair[1]);
            loop {
                let far = (b.0 - a.0).hypot(b.1 - a.1);
                if far <= left {
                    left -= far;
                    if i % 2 == 0 {
                        dash.push(b);
                    }
                    break;
                }
                a = (a.0 + (b.0 - a.0) * left / far, a.1 + (b.1 - a.1) * left / far);
                if i % 2 == 0 {
                    dash.push(a);
                    out.push(Subpath { points: std::mem::take(&mut dash), closed: false });
                } else {
                    dash = vec![a];
                }
                i += 1;
                left = lengths[i % lengths.len()];
            }
        }
        if dash.len() > 1 {
            out.push(Subpath { points: dash, closed: false });
        }
    }
    out
}

/// The outline of a stroked path, as polygons to fill with [`FillRule::NonZero`].
pub fn stroke_outline(path: &[Subpath], style: StrokeStyle) -> Vec<Subpath> {
    let half = style.width * 0.5;
    let mut out = Vec::new();
    // Every piece winds the same way, so where they overlap they add up instead of cancelling.
    let mut push = |mut points: Vec<Point>| {
        let n = points.len();
        let area: f64 = (0..n).map(|i| points[i].0 * points[(i + 1) % n].1 - points[(i + 1) % n].0 * points[i].1).sum();
        if area < 0.0 {
            points.reverse();
        }
        out.push(Subpath { points, closed: true });
    };
    let disc = |c: Point| -> Vec<Point> {
        let n = ((half * 4.0).ceil() as usize).clamp(16, 96);
        (0..n).map(|i| (i as f64 / n as f64 * std::f64::consts::TAU).sin_cos()).map(|(s, k)| (c.0 + half * k, c.1 + half * s)).collect()
    };
    for sub in path {
        let mut pts: Vec<Point> = Vec::with_capacity(sub.points.len());
        for &p in &sub.points {
            if pts.last().is_none_or(|l| (l.0 - p.0).hypot(l.1 - p.1) > 1e-6) {
                pts.push(p);
            }
        }
        let closed = sub.closed && pts.len() > 1;
        if closed && (pts[0].0 - pts[pts.len() - 1].0).hypot(pts[0].1 - pts[pts.len() - 1].1) <= 1e-6 {
            pts.pop();
        }
        let n = pts.len();
        if n < 2 {
            // A point shows only its caps.
            if let (Some(&(x, y)), 1 | 2) = (pts.first(), style.cap) {
                push(if style.cap == 1 { disc((x, y)) } else { vec![(x - half, y - half), (x + half, y - half), (x + half, y + half), (x - half, y + half)] });
            }
            continue;
        }
        let segments = if closed { n } else { n - 1 };
        let unit = |i: usize| {
            let (a, b) = (pts[i % n], pts[(i + 1) % n]);
            let len = (b.0 - a.0).hypot(b.1 - a.1);
            ((b.0 - a.0) / len, (b.1 - a.1) / len)
        };
        for i in 0..segments {
            let (mut a, mut b, d) = (pts[i], pts[(i + 1) % n], unit(i));
            if !closed && style.cap == 2 {
                if i == 0 {
                    a = (a.0 - d.0 * half, a.1 - d.1 * half);
                }
                if i + 1 == segments {
                    b = (b.0 + d.0 * half, b.1 + d.1 * half);
                }
            }
            let (nx, ny) = (-d.1 * half, d.0 * half);
            push(vec![(a.0 + nx, a.1 + ny), (b.0 + nx, b.1 + ny), (b.0 - nx, b.1 - ny), (a.0 - nx, a.1 - ny)]);
        }
        if !closed && style.cap == 1 {
            push(disc(pts[0]));
            push(disc(pts[n - 1]));
        }
        for i in if closed { 0..n } else { 1..n - 1 } {
            let (p, d0, d1) = (pts[i], unit((i + n - 1) % n), unit(i));
            let cross = d0.0 * d1.1 - d0.1 * d1.0;
            let dot = d0.0 * d1.0 + d0.1 * d1.1;
            if cross.abs() < 1e-9 && dot > 0.0 {
                continue;
            }
            if style.join == 1 {
                push(disc(p));
                continue;
            }
            // The gap is on the outside of the turn.
            let side = if cross > 0.0 { -half } else { half };
            let a = (p.0 - d0.1 * side, p.1 + d0.0 * side);
            let b = (p.0 - d1.1 * side, p.1 + d1.0 * side);
            let mut wedge = vec![p, a, b];
            // A miter is as long as 1 / sin(half the angle between the lines).
            let sin_half = ((1.0 + dot) * 0.5).max(0.0).sqrt();
            if style.join == 0 && sin_half > 1e-6 && 1.0 / sin_half <= style.miter_limit.max(1.0) {
                let (mx, my) = (a.0 + b.0 - 2.0 * p.0, a.1 + b.1 - 2.0 * p.1);
                let len = mx.hypot(my);
                if len > 1e-9 {
                    let reach = half / sin_half / len;
                    wedge.insert(2, (p.0 + mx * reach, p.1 + my * reach));
                }
            }
            push(wedge);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_cut_into_dashes() {
        let line = Subpath { points: vec![(0.0, 0.0), (6.0, 0.0), (6.0, 6.0)], closed: false };
        let of = |lengths: &[f64], phase| dashed(&[line.clone()], lengths, phase).into_iter().map(|s| s.points).collect::<Vec<_>>();
        assert_eq!(of(&[4.0, 1.0], 0.0), [vec![(0.0, 0.0), (4.0, 0.0)], vec![(5.0, 0.0), (6.0, 0.0), (6.0, 3.0)], vec![(6.0, 4.0), (6.0, 6.0)]]);
        assert_eq!(of(&[5.0], 5.0), [vec![(5.0, 0.0), (6.0, 0.0), (6.0, 4.0)]]);
    }

    fn area(polygons: &[Subpath], rule: FillRule) -> f64 {
        let mut total = 0.0;
        fill(polygons, rule, 100, 100, |_, _, c| total += c as f64);
        total
    }

    fn rect(x: f64, y: f64, w: f64, h: f64) -> Subpath {
        Subpath { points: vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h)], closed: true }
    }

    #[test]
    fn coverage_adds_up_to_the_area() {
        assert!((area(&[rect(10.25, 10.25, 20.5, 5.5)], FillRule::NonZero) - 112.75).abs() < 0.01);
        let circle = Subpath {
            points: (0..200).map(|i| (i as f64 / 200.0 * std::f64::consts::TAU).sin_cos()).map(|(s, c)| (50.0 + 20.0 * c, 50.0 + 20.0 * s)).collect(),
            closed: true,
        };
        assert!((area(&[circle], FillRule::NonZero) - 400.0 * std::f64::consts::PI).abs() < 2.0);
    }

    #[test]
    fn rules_differ_where_paths_overlap() {
        let two = [rect(10.0, 10.0, 20.0, 20.0), rect(15.0, 15.0, 10.0, 10.0)];
        assert!((area(&two, FillRule::NonZero) - 400.0).abs() < 0.01);
        assert!((area(&two, FillRule::EvenOdd) - 300.0).abs() < 0.01);
    }

    #[test]
    fn strokes_have_their_width_caps_and_joins() {
        let line = [Subpath { points: vec![(20.0, 50.0), (60.0, 50.0)], closed: false }];
        let style = |cap, join| StrokeStyle { width: 4.0, cap, join, miter_limit: 10.0 };
        let stroked = |p: &[Subpath], cap, join| area(&stroke_outline(p, style(cap, join)), FillRule::NonZero);
        assert!((stroked(&line, 0, 0) - 160.0).abs() < 0.1);
        assert!((stroked(&line, 2, 0) - 176.0).abs() < 0.1);
        assert!((stroked(&line, 1, 0) - (160.0 + 4.0 * std::f64::consts::PI)).abs() < 0.6);
        // A square's outer corners are filled by miter joins and cut off by bevels.
        let square = [rect(20.0, 20.0, 40.0, 40.0)];
        assert!((stroked(&square, 0, 0) - (44.0 * 44.0 - 36.0 * 36.0)).abs() < 0.1);
        assert!((stroked(&square, 0, 2) - (44.0 * 44.0 - 36.0 * 36.0 - 4.0 * 2.0)).abs() < 0.1);
    }
}
