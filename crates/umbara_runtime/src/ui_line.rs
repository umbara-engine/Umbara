//! UI Lines: a [`UiLine`]'s points placed in its element's rectangle (shares of it, reference
//! pixels or data in a range), smoothed into a curve if it asks, trimmed, cut into dashes, its
//! fill made into triangles and its markers placed ([`shape`]); then drawn ([`paint`]).

use std::sync::Arc;

use egui::{Color32, Pos2, Rect, Shape, pos2};
use umbara_scene::components::{Rgba, UiLine, UiLineFill, UiLineSpace};

/// A UI Line as it's drawn, in the layout's pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct LineShape {
    /// Each stroke (the line, or each dash): its points, and how far along the whole line
    /// (0 to 1) each is.
    pub strokes: Vec<Vec<(Pos2, f32)>>,
    /// The one stroke closes round (a closed line, whole and solid).
    pub closed: bool,
    pub width: f32,
    pub color: Color32,
    /// Its colour along its length, sampled evenly from 0 to 1 (empty: `color`).
    pub gradient: Vec<Color32>,
    pub round_caps: bool,
    /// The fill's triangles, three points each.
    pub fill: Vec<Pos2>,
    pub fill_color: Color32,
    pub markers: Vec<Pos2>,
    pub marker_radius: f32,
    pub marker_color: Color32,
    /// Drawn only inside this rectangle: a chart's (Data space), whose points past its range
    /// would otherwise be drawn past its edges as it scrolls.
    pub clip: Option<Rect>,
}

/// How many colours a gradient is sampled into.
const GRADIENT_SAMPLES: usize = 48;

/// Where a line's point is in `rect` (layout pixels; `scale` pixels per reference pixel).
pub fn place(line: &UiLine, p: glam::Vec2, rect: Rect, scale: f32) -> Pos2 {
    match line.space {
        UiLineSpace::Normalized => rect.lerp_inside(egui::vec2(p.x, p.y)),
        UiLineSpace::Pixels => rect.min + egui::vec2(p.x, p.y) * scale,
        UiLineSpace::Data => {
            let span = line.data_max - line.data_min;
            let u = if span.x.abs() > 1e-9 {
                (p.x - line.data_min.x) / span.x
            } else {
                0.5
            };
            let v = if span.y.abs() > 1e-9 {
                (p.y - line.data_min.y) / span.y
            } else {
                0.5
            };
            pos2(
                rect.left() + u * rect.width(),
                rect.bottom() - v * rect.height(),
            )
        }
    }
}

/// The line as it's drawn in `rect`. `color32` turns its colours (and the element's
/// opacity) into the painter's.
pub fn shape(
    line: &UiLine,
    rect: Rect,
    scale: f32,
    color32: impl Fn(Rgba) -> Color32,
) -> LineShape {
    let finite = |p: &glam::Vec2| p.x.is_finite() && p.y.is_finite();
    let given: Vec<Pos2> = line
        .points
        .iter()
        .filter(|p| finite(p))
        .map(|&p| place(line, p, rect, scale))
        .collect();
    let closed = line.closed && given.len() > 2;
    let mut curve = if line.smooth && given.len() > 2 {
        catmull_rom(&given, closed, scale)
    } else {
        given.clone()
    };
    if closed && let Some(&first) = curve.first() {
        curve.push(first);
    }
    let along = lengths(&curve);
    let total = along.last().copied().unwrap_or(0.0);
    let (a, b) = (
        line.trim_start.clamp(0.0, 1.0) * total,
        line.trim_end.clamp(0.0, 1.0) * total,
    );
    let whole = a <= 0.0 && b >= total;
    let drawn = if b > a {
        cut(&curve, &along, a, b)
    } else {
        Vec::new()
    };
    let dash = line.dash_length * scale;
    let mut strokes = Vec::new();
    if dash > 0.0 && b > a {
        let gap = (line.dash_gap * scale).max(0.5);
        let mut s = a;
        while s < b {
            let piece = cut(&curve, &along, s, (s + dash).min(b));
            if piece.len() > 1 {
                strokes.push(piece);
            }
            s += dash + gap;
        }
    } else if drawn.len() > 1 {
        strokes.push(drawn.clone());
    }
    let one_closed = closed && whole && dash <= 0.0;
    if one_closed && let Some(s) = strokes.first_mut() {
        // The closing point is the first again: the stroke joins round instead.
        s.pop();
    }
    let to_t = |d: f32| if total > 0.0 { d / total } else { 0.0 };
    let strokes = strokes
        .into_iter()
        .map(|s| s.into_iter().map(|(p, d)| (p, to_t(d))).collect())
        .collect();
    let base = color32(line.color);
    let gradient = if line.use_gradient {
        (0..=GRADIENT_SAMPLES)
            .map(|i| {
                let (c, opacity) = line.gradient.evaluate(i as f32 / GRADIENT_SAMPLES as f32);
                color32(Rgba::new(c.r, c.g, c.b, opacity * line.color.a))
            })
            .collect()
    } else {
        Vec::new()
    };
    let path: Vec<Pos2> = drawn.iter().map(|(p, _)| *p).collect();
    let fill = match line.fill {
        UiLineFill::None => Vec::new(),
        UiLineFill::Below => area(&path, rect.bottom()),
        UiLineFill::Baseline => {
            let y = place(line, glam::Vec2::new(0.0, line.baseline), rect, scale).y;
            area(&path, y)
        }
        UiLineFill::Inside => {
            let mut ring = curve.clone();
            if closed {
                ring.pop();
            }
            triangulate(&ring)
        }
    };
    LineShape {
        strokes,
        closed: one_closed,
        width: (line.width * scale).max(0.0),
        color: base,
        gradient,
        round_caps: line.round_caps,
        fill,
        fill_color: color32(line.fill_color),
        markers: if line.markers { given } else { Vec::new() },
        marker_radius: (line.marker_size * scale * 0.5).max(0.0),
        marker_color: color32(line.marker_color),
        clip: (line.space == UiLineSpace::Data).then_some(rect),
    }
}

/// A smooth curve through `pts` (Catmull-Rom), a few pixels a step.
fn catmull_rom(pts: &[Pos2], closed: bool, scale: f32) -> Vec<Pos2> {
    let n = pts.len();
    let get = |i: isize| -> Pos2 {
        if closed {
            pts[i.rem_euclid(n as isize) as usize]
        } else {
            pts[i.clamp(0, n as isize - 1) as usize]
        }
    };
    let segments = if closed { n } else { n - 1 };
    let mut out = Vec::with_capacity(segments * 8 + 1);
    for i in 0..segments as isize {
        let (p0, p1, p2, p3) = (get(i - 1), get(i), get(i + 1), get(i + 2));
        let steps = (((p2 - p1).length() / (4.0 * scale.max(0.1))).ceil() as usize).clamp(2, 32);
        for s in 0..steps {
            let t = s as f32 / steps as f32;
            let (t2, t3) = (t * t, t * t * t);
            let f = |a: f32, b: f32, c: f32, d: f32| {
                0.5 * (2.0 * b
                    + (-a + c) * t
                    + (2.0 * a - 5.0 * b + 4.0 * c - d) * t2
                    + (-a + 3.0 * b - 3.0 * c + d) * t3)
            };
            out.push(pos2(f(p0.x, p1.x, p2.x, p3.x), f(p0.y, p1.y, p2.y, p3.y)));
        }
    }
    if !closed {
        out.push(pts[n - 1]);
    }
    out
}

/// How far along `pts` each point is.
fn lengths(pts: &[Pos2]) -> Vec<f32> {
    let mut out = Vec::with_capacity(pts.len());
    let mut d = 0.0;
    for (i, p) in pts.iter().enumerate() {
        if i > 0 {
            d += (*p - pts[i - 1]).length();
        }
        out.push(d);
    }
    out
}

/// The part of `pts` from `a` to `b` along it, with how far along each point is.
fn cut(pts: &[Pos2], along: &[f32], a: f32, b: f32) -> Vec<(Pos2, f32)> {
    let mut out = Vec::new();
    let at = |d: f32| -> Pos2 {
        let i = along.partition_point(|&x| x < d).clamp(1, pts.len() - 1);
        let (d0, d1) = (along[i - 1], along[i]);
        let t = if d1 > d0 { (d - d0) / (d1 - d0) } else { 0.0 };
        pts[i - 1] + (pts[i] - pts[i - 1]) * t.clamp(0.0, 1.0)
    };
    if pts.len() < 2 {
        return out;
    }
    out.push((at(a), a));
    for (p, &d) in pts.iter().zip(along) {
        if d > a && d < b {
            out.push((*p, d));
        }
    }
    out.push((at(b), b));
    out
}

/// The area between `path` and the level `y`: a strip of triangles, split where the path
/// crosses the level.
fn area(path: &[Pos2], y: f32) -> Vec<Pos2> {
    let mut out = Vec::new();
    for w in path.windows(2) {
        let (p, q) = (w[0], w[1]);
        let (dp, dq) = (p.y - y, q.y - y);
        if dp * dq < 0.0 {
            // It crosses: a triangle each side.
            let t = dp / (dp - dq);
            let x = pos2(p.x + (q.x - p.x) * t, y);
            out.extend([p, x, pos2(p.x, y)]);
            out.extend([x, q, pos2(q.x, y)]);
        } else {
            let (bp, bq) = (pos2(p.x, y), pos2(q.x, y));
            out.extend([p, q, bq]);
            out.extend([p, bq, bp]);
        }
    }
    out
}

/// A simple polygon's inside as triangles (ear clipping); a fan where that fails (it
/// crosses itself).
fn triangulate(ring: &[Pos2]) -> Vec<Pos2> {
    let n = ring.len();
    if n < 3 {
        return Vec::new();
    }
    let signed: f32 = (0..n)
        .map(|i| {
            let (a, b) = (ring[i], ring[(i + 1) % n]);
            a.x * b.y - b.x * a.y
        })
        .sum();
    let mut idx: Vec<usize> = (0..n).collect();
    if signed < 0.0 {
        idx.reverse();
    }
    let cross = |a: Pos2, b: Pos2, c: Pos2| (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
    let inside = |p: Pos2, a: Pos2, b: Pos2, c: Pos2| {
        cross(a, b, p) >= 0.0 && cross(b, c, p) >= 0.0 && cross(c, a, p) >= 0.0
    };
    let mut out = Vec::with_capacity((n - 2) * 3);
    let mut guard = 0;
    while idx.len() > 3 && guard < n * n {
        guard += 1;
        let m = idx.len();
        let mut clipped = false;
        for i in 0..m {
            let (ia, ib, ic) = (idx[(i + m - 1) % m], idx[i], idx[(i + 1) % m]);
            let (a, b, c) = (ring[ia], ring[ib], ring[ic]);
            if cross(a, b, c) <= 0.0 {
                continue;
            }
            let blocked = idx
                .iter()
                .any(|&j| j != ia && j != ib && j != ic && inside(ring[j], a, b, c));
            if !blocked {
                out.extend([a, b, c]);
                idx.remove(i);
                clipped = true;
                break;
            }
        }
        if !clipped {
            // Not a simple polygon: the rest as a fan.
            for w in idx[1..].windows(2) {
                out.extend([ring[idx[0]], ring[w[0]], ring[w[1]]]);
            }
            return out;
        }
    }
    if idx.len() == 3 {
        out.extend([ring[idx[0]], ring[idx[1]], ring[idx[2]]]);
    }
    out
}

/// The gradient's colour `t` (0 to 1) along.
fn sample(colors: &[Color32], t: f32) -> Color32 {
    let Some(last) = colors.len().checked_sub(1) else {
        return Color32::WHITE;
    };
    let x = t.clamp(0.0, 1.0) * last as f32;
    let i = (x.floor() as usize).min(last);
    let j = (i + 1).min(last);
    let f = x - i as f32;
    let (a, b) = (colors[i], colors[j]);
    let mix = |p: u8, q: u8| (p as f32 + (q as f32 - p as f32) * f).round() as u8;
    Color32::from_rgba_premultiplied(
        mix(a.r(), b.r()),
        mix(a.g(), b.g()),
        mix(a.b(), b.b()),
        mix(a.a(), b.a()),
    )
}

/// How far along a stroke the point nearest `p` is.
fn along_nearest(stroke: &[(Pos2, f32)], p: Pos2) -> f32 {
    let mut best = (f32::MAX, 0.0);
    for w in stroke.windows(2) {
        let ((a, ta), (b, tb)) = (w[0], w[1]);
        let ab = b - a;
        let len2 = ab.length_sq();
        let t = if len2 > 0.0 {
            ((p - a).dot(ab) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let d = (a + ab * t - p).length_sq();
        if d < best.0 {
            best = (d, ta + (tb - ta) * t);
        }
    }
    best.1
}

/// Draws `line` with `painter`, `map` taking its points to the painter's and `to_points`
/// its sizes.
pub fn paint(
    painter: &egui::Painter,
    line: &LineShape,
    map: impl Fn(Pos2) -> Pos2,
    to_points: f32,
) {
    let clipped;
    let painter = match line.clip {
        Some(r) => {
            let r = Rect::from_two_pos(map(r.min), map(r.max));
            clipped = painter.with_clip_rect(painter.clip_rect().intersect(r));
            &clipped
        }
        None => painter,
    };
    if !line.fill.is_empty() && line.fill_color.a() > 0 {
        let mut mesh = egui::epaint::Mesh::default();
        for (i, p) in line.fill.iter().enumerate() {
            mesh.colored_vertex(map(*p), line.fill_color);
            if i % 3 == 2 {
                let k = i as u32;
                mesh.add_triangle(k - 2, k - 1, k);
            }
        }
        painter.add(Shape::mesh(mesh));
    }
    let width = line.width * to_points;
    if width > 0.0 {
        for stroke in &line.strokes {
            let pts: Vec<(Pos2, f32)> = stroke.iter().map(|(p, t)| (map(*p), *t)).collect();
            let points: Vec<Pos2> = pts.iter().map(|(p, _)| *p).collect();
            let color_at = |t: f32| {
                if line.gradient.is_empty() {
                    line.color
                } else {
                    sample(&line.gradient, t)
                }
            };
            let path_stroke = if line.gradient.is_empty() {
                egui::epaint::PathStroke::new(width, line.color)
            } else {
                let colors = Arc::new(line.gradient.clone());
                let along = Arc::new(pts.clone());
                egui::epaint::PathStroke::new_uv(width, move |_, p| {
                    sample(&colors, along_nearest(&along, p))
                })
            };
            let shape = if line.closed {
                egui::epaint::PathShape::closed_line(points.clone(), path_stroke)
            } else {
                egui::epaint::PathShape::line(points.clone(), path_stroke)
            };
            painter.add(Shape::Path(shape));
            if line.round_caps
                && !line.closed
                && let (Some(&(a, ta)), Some(&(b, tb))) = (pts.first(), pts.last())
            {
                painter.circle_filled(a, width * 0.5, color_at(ta));
                painter.circle_filled(b, width * 0.5, color_at(tb));
            }
        }
    }
    let r = line.marker_radius * to_points;
    if r > 0.0 {
        for p in &line.markers {
            painter.circle_filled(map(*p), r, line.marker_color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec2;

    fn white(c: Rgba) -> Color32 {
        Color32::from_rgba_unmultiplied(
            (c.r * 255.0) as u8,
            (c.g * 255.0) as u8,
            (c.b * 255.0) as u8,
            (c.a * 255.0) as u8,
        )
    }

    fn rect() -> Rect {
        Rect::from_min_size(pos2(100.0, 50.0), egui::vec2(200.0, 100.0))
    }

    /// Points as shares of the rectangle, as reference pixels (times the canvas's scale),
    /// and as data in a range (y up).
    #[test]
    fn points_are_placed_as_their_space_says() {
        let mut l = UiLine::default();
        let r = rect();
        assert_eq!(place(&l, Vec2::new(0.5, 1.0), r, 2.0), pos2(200.0, 150.0));
        l.space = UiLineSpace::Pixels;
        assert_eq!(place(&l, Vec2::new(10.0, 5.0), r, 2.0), pos2(120.0, 60.0));
        l.space = UiLineSpace::Data;
        l.data_min = Vec2::new(0.0, -10.0);
        l.data_max = Vec2::new(100.0, 10.0);
        assert_eq!(place(&l, Vec2::new(50.0, 0.0), r, 2.0), pos2(200.0, 100.0));
        assert_eq!(
            place(&l, Vec2::new(100.0, 10.0), r, 2.0),
            pos2(300.0, 50.0),
            "top right"
        );
        assert_eq!(
            place(&l, Vec2::new(0.0, -10.0), r, 2.0),
            pos2(100.0, 150.0),
            "bottom left"
        );
    }

    /// A chart (Data space) is drawn only inside its rectangle: its points past its range
    /// (a scrolling chart's oldest) are cut at its edges. Other lines aren't cut.
    #[test]
    fn charts_are_cut_at_their_rectangle() {
        let r = rect();
        let mut l = UiLine {
            space: UiLineSpace::Data,
            data_min: Vec2::new(10.0, 0.0),
            data_max: Vec2::new(20.0, 1.0),
            points: vec![
                Vec2::new(0.0, 0.5),
                Vec2::new(15.0, 1.0),
                Vec2::new(30.0, 0.0),
            ],
            ..UiLine::default()
        };
        let chart = shape(&l, r, 1.0, white);
        assert_eq!(chart.clip, Some(r));
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            paint(ui.painter(), &chart, |q| q, 1.0);
        });
        out.textures_delta.clear();
        assert!(!out.shapes.is_empty());
        for s in &out.shapes {
            assert!(r.contains_rect(s.clip_rect), "{:?} past {r:?}", s.clip_rect);
        }
        l.space = UiLineSpace::Normalized;
        assert_eq!(shape(&l, r, 1.0, white).clip, None);
    }

    /// Trimmed, half of it is drawn; dashed, it's in pieces with gaps; closed and whole, one
    /// stroke round; smooth, a curve through the points (passing through them).
    #[test]
    fn lines_trim_dash_close_and_curve() {
        let mut l = UiLine {
            points: vec![Vec2::new(0.0, 0.5), Vec2::new(1.0, 0.5)],
            round_caps: false,
            ..Default::default()
        };
        let r = rect();
        let s = shape(&l, r, 1.0, white);
        assert_eq!(s.strokes.len(), 1);
        assert_eq!(s.strokes[0].first().map(|p| p.0), Some(pos2(100.0, 100.0)));
        assert_eq!(s.strokes[0].last().map(|p| p.0), Some(pos2(300.0, 100.0)));
        l.trim_end = 0.5;
        let s = shape(&l, r, 1.0, white);
        assert_eq!(
            s.strokes[0].last().map(|p| p.0),
            Some(pos2(200.0, 100.0)),
            "half"
        );
        l.trim_end = 1.0;
        l.dash_length = 10.0;
        l.dash_gap = 10.0;
        let s = shape(&l, r, 1.0, white);
        assert_eq!(
            s.strokes.len(),
            10,
            "200 px: ten dashes of 10 with gaps of 10"
        );
        assert!(
            s.strokes
                .iter()
                .all(|d| (d[d.len() - 1].0.x - d[0].0.x - 10.0).abs() < 1e-3)
        );
        // A closed square, whole: one stroke round, its corners only.
        let square = UiLine {
            points: vec![
                Vec2::new(0.0, 0.0),
                Vec2::new(1.0, 0.0),
                Vec2::new(1.0, 1.0),
                Vec2::new(0.0, 1.0),
            ],
            closed: true,
            ..Default::default()
        };
        let s = shape(&square, r, 1.0, white);
        assert!(s.closed && s.strokes.len() == 1 && s.strokes[0].len() == 4);
        // Smooth: many points, through the given ones.
        let wave = UiLine {
            points: vec![
                Vec2::new(0.0, 1.0),
                Vec2::new(0.5, 0.0),
                Vec2::new(1.0, 1.0),
            ],
            smooth: true,
            ..Default::default()
        };
        let s = shape(&wave, r, 1.0, white);
        let pts: Vec<Pos2> = s.strokes[0].iter().map(|p| p.0).collect();
        assert!(pts.len() > 10);
        assert!(
            pts.iter().any(|p| (*p - pos2(200.0, 50.0)).length() < 1e-3),
            "through the top"
        );
        // Along: 0 at the start, 1 at the end.
        assert_eq!(s.strokes[0].first().map(|p| p.1), Some(0.0));
        assert!((s.strokes[0].last().map(|p| p.1).unwrap_or(0.0) - 1.0).abs() < 1e-5);
    }

    /// Below fills down to the bottom edge, Baseline to the level (split where it crosses),
    /// Inside the shape (a concave one too); markers at the given points.
    #[test]
    fn lines_fill_and_mark() {
        let r = rect();
        let area_of = |tris: &[Pos2]| -> f32 {
            tris.as_chunks::<3>()
                .0
                .iter()
                .map(|t| {
                    ((t[1] - t[0]).x * (t[2] - t[0]).y - (t[1] - t[0]).y * (t[2] - t[0]).x).abs()
                        * 0.5
                })
                .sum()
        };
        let mut l = UiLine {
            points: vec![Vec2::new(0.0, 0.5), Vec2::new(1.0, 0.5)],
            fill: UiLineFill::Below,
            markers: true,
            ..Default::default()
        };
        let s = shape(&l, r, 1.0, white);
        assert!(
            (area_of(&s.fill) - 200.0 * 50.0).abs() < 1.0,
            "the lower half"
        );
        assert_eq!(s.markers.len(), 2);
        // Data from -1 to 1, a line from -1 to 1 across the zero line: two triangles.
        l.space = UiLineSpace::Data;
        l.data_min = Vec2::new(0.0, -1.0);
        l.data_max = Vec2::new(1.0, 1.0);
        l.points = vec![Vec2::new(0.0, -1.0), Vec2::new(1.0, 1.0)];
        l.fill = UiLineFill::Baseline;
        l.baseline = 0.0;
        let s = shape(&l, r, 1.0, white);
        assert!((area_of(&s.fill) - 2.0 * (100.0 * 50.0 / 2.0)).abs() < 1.0);
        // An L shape (concave): its area exactly.
        let ell = UiLine {
            points: vec![
                Vec2::new(0.0, 0.0),
                Vec2::new(0.5, 0.0),
                Vec2::new(0.5, 0.5),
                Vec2::new(1.0, 0.5),
                Vec2::new(1.0, 1.0),
                Vec2::new(0.0, 1.0),
            ],
            closed: true,
            fill: UiLineFill::Inside,
            ..Default::default()
        };
        let s = shape(&ell, r, 1.0, white);
        assert!((area_of(&s.fill) - 0.75 * 200.0 * 100.0).abs() < 1.0);
    }

    /// A gradient along the line: its first colour at the start, its last at the end.
    #[test]
    fn gradients_run_along_the_line() {
        let l = UiLine {
            points: vec![Vec2::new(0.0, 0.5), Vec2::new(1.0, 0.5)],
            use_gradient: true,
            gradient: umbara_scene::curves::Gradient::between(
                umbara_scene::components::Color::rgb(1.0, 0.0, 0.0),
                umbara_scene::components::Color::rgb(0.0, 0.0, 1.0),
            ),
            ..Default::default()
        };
        let s = shape(&l, rect(), 1.0, white);
        let stroke = &s.strokes[0];
        let start = sample(&s.gradient, along_nearest(stroke, pos2(100.0, 100.0)));
        let end = sample(&s.gradient, along_nearest(stroke, pos2(300.0, 100.0)));
        assert!(start.r() > 200 && start.b() < 50, "{start:?}");
        assert!(end.b() > 200 && end.r() < 50, "{end:?}");
    }
}
