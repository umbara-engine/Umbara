//! Multi-channel signed distance fields of glyphs: a glyph drawn into a small image whose red,
//! green and blue hold distances to differently coloured edges of its outline (their median
//! is the distance to the shape, with its corners kept sharp at any size) and whose alpha
//! holds the true distance (soft effects: shadows, glows). Read from the font's outline.

/// A point.
type P = [f32; 2];

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1]]
}

fn dot(a: P, b: P) -> f32 {
    a[0] * b[0] + a[1] * b[1]
}

fn cross(a: P, b: P) -> f32 {
    a[0] * b[1] - a[1] * b[0]
}

fn len(a: P) -> f32 {
    dot(a, a).sqrt()
}

fn lerp(a: P, b: P, t: f32) -> P {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

/// Red, green and blue as bits.
const RED: u8 = 1;
const GREEN: u8 = 2;
const BLUE: u8 = 4;
const WHITE: u8 = 7;

/// One edge of a contour (a line or curve in the font), flattened, with its colour.
#[derive(Clone, Debug)]
struct Edge {
    points: Vec<P>,
    color: u8,
}

impl Edge {
    fn start_dir(&self) -> P {
        sub(self.points[1], self.points[0])
    }

    fn end_dir(&self) -> P {
        let n = self.points.len();
        sub(self.points[n - 1], self.points[n - 2])
    }
}

/// A glyph's outline: closed contours of edges.
#[derive(Clone, Debug, Default)]
pub struct Shape {
    contours: Vec<Vec<Edge>>,
    current: Vec<Edge>,
    pen: P,
    start: P,
}

impl Shape {
    fn push(&mut self, points: Vec<P>) {
        if len(sub(points[points.len() - 1], points[0])) > 1e-6 || points.len() > 2 {
            self.current.push(Edge {
                points,
                color: WHITE,
            });
        }
    }

    fn finish(&mut self) {
        if !self.current.is_empty() {
            self.contours.push(std::mem::take(&mut self.current));
        }
    }

    pub fn is_empty(&self) -> bool {
        self.contours.is_empty()
    }

    /// Its bounds: left, bottom, right, top.
    pub fn bounds(&self) -> [f32; 4] {
        let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for e in self.contours.iter().flatten() {
            for p in &e.points {
                b[0] = b[0].min(p[0]);
                b[1] = b[1].min(p[1]);
                b[2] = b[2].max(p[0]);
                b[3] = b[3].max(p[1]);
            }
        }
        b
    }
}

impl ttf_parser::OutlineBuilder for Shape {
    fn move_to(&mut self, x: f32, y: f32) {
        self.finish();
        self.pen = [x, y];
        self.start = [x, y];
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let p = [x, y];
        if len(sub(p, self.pen)) > 1e-6 {
            self.push(vec![self.pen, p]);
        }
        self.pen = p;
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (a, b, c) = (self.pen, [x1, y1], [x, y]);
        let n = 8;
        let pts = (0..=n)
            .map(|i| {
                let t = i as f32 / n as f32;
                lerp(lerp(a, b, t), lerp(b, c, t), t)
            })
            .collect();
        self.push(pts);
        self.pen = c;
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (a, b, c, d) = (self.pen, [x1, y1], [x2, y2], [x, y]);
        let n = 12;
        let pts = (0..=n)
            .map(|i| {
                let t = i as f32 / n as f32;
                let ab = lerp(a, b, t);
                let bc = lerp(b, c, t);
                let cd = lerp(c, d, t);
                lerp(lerp(ab, bc, t), lerp(bc, cd, t), t)
            })
            .collect();
        self.push(pts);
        self.pen = d;
    }

    fn close(&mut self) {
        if len(sub(self.pen, self.start)) > 1e-6 {
            let (a, b) = (self.pen, self.start);
            self.push(vec![a, b]);
        }
        self.pen = self.start;
        self.finish();
    }
}

/// Edges coloured so that two meeting at a corner share only one channel (the corner stays
/// sharp in the median); smooth joins keep the colour.
fn color_edges(shape: &mut Shape) {
    let threshold = 3.0f32.sin();
    for contour in &mut shape.contours {
        let n = contour.len();
        let corners: Vec<usize> = (0..n)
            .filter(|&i| {
                let a = contour[(i + n - 1) % n].end_dir();
                let b = contour[i].start_dir();
                let (la, lb) = (len(a).max(1e-9), len(b).max(1e-9));
                let (a, b) = ([a[0] / la, a[1] / la], [b[0] / lb, b[1] / lb]);
                dot(a, b) <= 0.0 || cross(a, b).abs() > threshold
            })
            .collect();
        match corners.len() {
            0 => {
                for e in contour.iter_mut() {
                    e.color = WHITE;
                }
            }
            1 => {
                // A teardrop: three colours round it from its one corner.
                let start = corners[0];
                let colors = [RED | BLUE, WHITE, GREEN | BLUE];
                for k in 0..n {
                    let i = (start + k) % n;
                    let third = (k * 3 / n.max(1)).min(2);
                    contour[i].color = if n >= 3 { colors[third] } else { WHITE };
                }
            }
            m => {
                let cycle = [GREEN | BLUE, RED | BLUE, RED | GREEN];
                let start = corners[0];
                let mut spline = 0;
                for k in 0..n {
                    let i = (start + k) % n;
                    if k > 0 && corners.contains(&i) {
                        spline += 1;
                    }
                    // The last run mustn't take the first one's colour.
                    let mut c = cycle[spline % 3];
                    if spline == m - 1 && m % 3 == 1 {
                        c = cycle[1];
                    }
                    contour[i].color = c;
                }
            }
        }
    }
}

/// The nearest point on a polyline edge to `p`: (squared distance, signed side, pseudo
/// distance beyond its ends).
fn edge_distance(e: &Edge, p: P) -> (f32, f32, f32) {
    let mut best = (f32::MAX, 0.0f32, 0.0f32);
    let n = e.points.len();
    for k in 0..n - 1 {
        let (a, b) = (e.points[k], e.points[k + 1]);
        let ab = sub(b, a);
        let l2 = dot(ab, ab).max(1e-12);
        let t = dot(sub(p, a), ab) / l2;
        let tc = t.clamp(0.0, 1.0);
        let q = lerp(a, b, tc);
        let d2 = dot(sub(p, q), sub(p, q));
        if d2 < best.0 {
            let side = cross(ab, sub(p, a));
            let mut pseudo = d2.sqrt();
            // Past the edge's ends, the distance to its extended line (keeps corners sharp).
            if (k == 0 && t < 0.0) || (k == n - 2 && t > 1.0) {
                let perp = side.abs() / l2.sqrt();
                if perp <= pseudo {
                    pseudo = perp;
                }
            }
            best = (d2, side, pseudo);
        }
    }
    best
}

/// Whether `p` is inside the shape (non-zero winding).
fn inside(shape: &Shape, p: P) -> bool {
    let mut winding = 0i32;
    for e in shape.contours.iter().flatten() {
        for w in e.points.windows(2) {
            let (a, b) = (w[0], w[1]);
            if a[1] <= p[1] {
                if b[1] > p[1] && cross(sub(b, a), sub(p, a)) > 0.0 {
                    winding += 1;
                }
            } else if b[1] <= p[1] && cross(sub(b, a), sub(p, a)) < 0.0 {
                winding -= 1;
            }
        }
    }
    winding != 0
}

/// A glyph's field: `width` × `height` texels, RGBA (multi-channel distance, then true
/// distance), 0.5 on the outline, ±0.5 at `range` texels out or in. A texel's centre maps
/// to the shape's units by `scale` (texels per unit) and `offset` (units at texel 0, its
/// bottom-left; rows go top to bottom).
pub fn generate(
    shape: &Shape,
    width: u32,
    height: u32,
    range: f32,
    scale: f32,
    offset: P,
) -> Vec<u8> {
    let mut shape = shape.clone();
    color_edges(&mut shape);
    // Which side is inside: the outer contours' winding (fonts differ).
    let mut area = 0.0;
    for e in shape.contours.iter().flatten() {
        for w in e.points.windows(2) {
            area += cross(w[0], w[1]);
        }
    }
    let inside_sign = if area < 0.0 { 1.0 } else { -1.0 };
    let edges: Vec<&Edge> = shape.contours.iter().flatten().collect();
    let (w, h) = (width as usize, height as usize);
    // Each texel's three distances and its true one (shape units).
    let mut field = vec![([0.0f32; 3], 0.0f32); w * h];
    for y in 0..height {
        for x in 0..width {
            // The texel's centre, in the shape's units (rows from the top).
            let p = [
                offset[0] + (x as f32 + 0.5) / scale,
                offset[1] + ((height - 1 - y) as f32 + 0.5) / scale,
            ];
            let mut channel = [(f32::MAX, 0.0f32); 3];
            let mut nearest = f32::MAX;
            for e in &edges {
                let (d2, side, pseudo) = edge_distance(e, p);
                nearest = nearest.min(d2);
                let signed = if side * inside_sign > 0.0 {
                    pseudo
                } else {
                    -pseudo
                };
                for (c, bit) in [RED, GREEN, BLUE].into_iter().enumerate() {
                    if e.color & bit != 0 && d2 < channel[c].0 {
                        channel[c] = (d2, signed);
                    }
                }
            }
            let true_d = nearest.sqrt() * if inside(&shape, p) { 1.0 } else { -1.0 };
            let mut d = channel.map(|c| if c.0 == f32::MAX { true_d } else { c.1 });
            // Away from the outline the true distance (from 0.75 texels out to 1.75, more and
            // more): the channels' sharp corners only matter on it, and past an edge's end its
            // extended line's distance (near nothing along it) would draw a faint line out
            // from the corner.
            let away = ((true_d.abs() * scale - 0.75).clamp(0.0, 1.0)).powi(2);
            if away > 0.0 {
                d = d.map(|c| c + (true_d - c) * away);
            }
            // Where the median's side is wrong, the true distance in every channel.
            let median = median3(d);
            if (median > 0.0) != (true_d > 0.0) {
                d = [true_d; 3];
            }
            field[y as usize * w + x as usize] = (d, true_d);
        }
    }
    let to_byte = |d: f32| ((0.5 + d / (2.0 * range)).clamp(0.0, 1.0) * 255.0).round() as u8;
    let mut out = vec![0u8; w * h * 4];
    for (i, (d, true_d)) in field.iter().enumerate() {
        out[i * 4] = to_byte(d[0] * scale);
        out[i * 4 + 1] = to_byte(d[1] * scale);
        out[i * 4 + 2] = to_byte(d[2] * scale);
        out[i * 4 + 3] = to_byte(true_d * scale);
    }
    correct(&mut out, w, h, range);
    out
}

/// Error correction, as msdfgen does it: where the GPU, mixing four texels, would find the
/// median near or across the outline although the true distance says it's well away (a
/// channel's edge, or its extension past a corner, nearer than the outline: a line inside a
/// stroke, a notch, a speck beside it), those texels' channels are made the true distance.
/// There the field is a plain distance field, which can't draw an edge that isn't there;
/// elsewhere the channels keep the corners sharp.
/// On the bytes, as the GPU reads them (`range` texels each way from 0.5).
fn correct(out: &mut [u8], w: usize, h: usize, range: f32) {
    if w < 2 || h < 2 {
        return;
    }
    // A texel of distance, in bytes.
    let texel = 255.0 / (2.0 * range);
    for _ in 0..4 {
        let mut marked = vec![false; w * h];
        let mut any = false;
        for y in 0..h - 1 {
            for x in 0..w - 1 {
                let quad = [
                    y * w + x,
                    y * w + x + 1,
                    (y + 1) * w + x,
                    (y + 1) * w + x + 1,
                ];
                if clashes(out, quad, texel) {
                    for i in quad {
                        marked[i] = true;
                    }
                    any = true;
                }
            }
        }
        if !any {
            return;
        }
        for (i, m) in marked.into_iter().enumerate() {
            if m {
                let truth = out[i * 4 + 3];
                out[i * 4..i * 4 + 3].fill(truth);
            }
        }
    }
}

/// Whether, mixed between the four texels of `quad` as the GPU mixes them, the median comes
/// within 0.4 texels of the outline (or crosses it) where the true distance is over 0.9
/// texels away. (Outside a convex corner the median is nearer than the true distance, which
/// keeps the corner sharp, but not that near.)
fn clashes(out: &[u8], quad: [usize; 4], texel: f32) -> bool {
    let at = |i: usize, k: usize| f32::from(out[i * 4 + k]) - 127.5;
    for fy in [0.0, 0.25, 0.5, 0.75] {
        for fx in [0.0, 0.25, 0.5, 0.75] {
            let wt = [
                (1.0 - fx) * (1.0 - fy),
                fx * (1.0 - fy),
                (1.0 - fx) * fy,
                fx * fy,
            ];
            let mix = |k: usize| (0..4).map(|j| at(quad[j], k) * wt[j]).sum::<f32>();
            let truth = mix(3);
            let m = median3([mix(0), mix(1), mix(2)]);
            if truth.abs() > 0.9 * texel && m * truth.signum() < 0.4 * texel {
                return true;
            }
        }
    }
    false
}

fn median3(d: [f32; 3]) -> f32 {
    d[0].max(d[1]).min(d[0].min(d[1]).max(d[2]))
}

/// The outline of `glyph` in `face` (font units), if it has one.
pub fn outline(face: &ttf_parser::Face<'_>, glyph: u16) -> Option<Shape> {
    let mut shape = Shape::default();
    face.outline_glyph(ttf_parser::GlyphId(glyph), &mut shape)?;
    shape.finish();
    (!shape.is_empty()).then_some(shape)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A square: inside above 0.5, outside below, sharp at its corners (the median), and the
    /// alpha the true distance.
    #[test]
    fn distance_fields_know_inside_from_outside() {
        use ttf_parser::OutlineBuilder;
        let mut s = Shape::default();
        s.move_to(0.0, 0.0);
        s.line_to(0.0, 10.0);
        s.line_to(10.0, 10.0);
        s.line_to(10.0, 0.0);
        s.close();
        // 20 texels over -5..15: 1 texel a unit.
        let f = generate(&s, 20, 20, 4.0, 1.0, [-5.0, -5.0]);
        let at = |x: u32, y: u32| {
            let i = ((y * 20 + x) * 4) as usize;
            let m = |k: usize| f[i + k] as i32;
            (m(0).max(m(1)).min(m(0).min(m(1)).max(m(2))), m(3))
        };
        assert!(
            at(10, 10).0 > 128 && at(10, 10).1 > 128,
            "the middle is inside"
        );
        assert!(
            at(1, 1).0 < 128 && at(1, 1).1 < 128,
            "a corner's outside is out"
        );
        assert!(at(10, 2).0 < 128, "above the top edge is out");
        // Just inside the corner, the median stays inside: a sharp corner.
        assert!(at(5, 14).0 >= 128, "{:?}", at(5, 14));
        // From a font: Inter's "A".
        let Ok(face) = ttf_parser::Face::parse(crate::ui::INTER, 0) else {
            unreachable!()
        };
        let Some(g) = face.glyph_index('A') else {
            unreachable!()
        };
        assert!(outline(&face, g.0).is_some_and(|s| s.bounds()[2] > s.bounds()[0]));
    }

    /// The median and the true distance mixed between four texels as the GPU mixes them
    /// (bilinearly), `fx`, `fy` (0 to 1) into the cell they make.
    fn mixed(c: [&([f32; 3], f32); 4], fx: f32, fy: f32) -> (f32, f32) {
        let w = [
            (1.0 - fx) * (1.0 - fy),
            fx * (1.0 - fy),
            (1.0 - fx) * fy,
            fx * fy,
        ];
        let d = [0, 1, 2].map(|k| (0..4).map(|i| c[i].0[k] * w[i]).sum::<f32>());
        let truth = (0..4).map(|i| c[i].1 * w[i]).sum::<f32>();
        (median3(d), truth)
    }

    /// Between texels, as the GPU mixes them, the median never comes near an edge where the
    /// true distance says it's well away: Inter's "1" (whose flag left a faint line along its
    /// edge's extension), "4", "7", "A", "V" and "W", at the atlas's scale (48 texels an em).
    #[test]
    fn glyphs_have_no_false_edges_between_texels() {
        let Ok(face) = ttf_parser::Face::parse(crate::ui::INTER, 0) else {
            unreachable!()
        };
        let range = 12.0;
        let scale = 48.0 / f32::from(face.units_per_em());
        for ch in ['1', '4', '7', 'A', 'V', 'W'] {
            let Some(g) = face.glyph_index(ch) else {
                unreachable!()
            };
            let Some(shape) = outline(&face, g.0) else {
                unreachable!()
            };
            let [l, b, r, t] = shape.bounds();
            let w = ((r - l) * scale + 2.0 * range).ceil() as u32 + 1;
            let h = ((t - b) * scale + 2.0 * range).ceil() as u32 + 1;
            let field = generate(
                &shape,
                w,
                h,
                range,
                scale,
                [l - range / scale, b - range / scale],
            );
            // As the GPU reads them: bytes, 0.5 on the outline.
            let at = |x: u32, y: u32| {
                let i = ((y * w + x) * 4) as usize;
                let c = |k: usize| f32::from(field[i + k]) / 255.0 - 0.5;
                ([c(0), c(1), c(2)], c(3))
            };
            let mut wrong = 0;
            let texel = 1.0 / (2.0 * range);
            for y in 0..h - 1 {
                for x in 0..w - 1 {
                    let cell = [at(x, y), at(x + 1, y), at(x, y + 1), at(x + 1, y + 1)];
                    for fy in [0.2, 0.4, 0.6, 0.8] {
                        for fx in [0.2, 0.4, 0.6, 0.8] {
                            let (m, truth) =
                                mixed([&cell[0], &cell[1], &cell[2], &cell[3]], fx, fy);
                            // Well outside (two texels), yet the median says inside or near
                            // the edge (a faint line where the shader's antialiasing reaches).
                            if truth < -2.0 * texel && m > -texel {
                                wrong += 1;
                            }
                        }
                    }
                }
            }
            assert_eq!(wrong, 0, "{ch}: {wrong} false edges");
        }
    }

    /// Samples between texels (as the GPU mixes them) where the median is at the outline or
    /// across it although the true distance is over a texel away.
    fn edges_where_none(field: &[u8], w: u32, h: u32, range: f32) -> usize {
        let texel = 1.0 / (2.0 * range);
        let at = |x: u32, y: u32| {
            let i = ((y * w + x) * 4) as usize;
            let c = |k: usize| f32::from(field[i + k]) / 255.0 - 0.5;
            ([c(0), c(1), c(2)], c(3))
        };
        let mut found = 0;
        for y in 0..h - 1 {
            for x in 0..w - 1 {
                let cell = [at(x, y), at(x + 1, y), at(x, y + 1), at(x + 1, y + 1)];
                for fy in [0.1, 0.3, 0.5, 0.7, 0.9] {
                    for fx in [0.1, 0.3, 0.5, 0.7, 0.9] {
                        let (m, truth) = mixed([&cell[0], &cell[1], &cell[2], &cell[3]], fx, fy);
                        if truth.abs() > texel && m * truth.signum() < 0.3 * texel {
                            found += 1;
                        }
                    }
                }
            }
        }
        found
    }

    /// Error correction: no edge is drawn where there's none (a line inside a stroke, a notch,
    /// a speck beside it): in Inter's printable characters, nor in a bar with a step under it
    /// whose short edges point into it (as Manrope ExtraBold's "3" has where its diagonal
    /// leaves its top bar, which drew a line along the bar).
    #[test]
    fn glyphs_show_no_edge_where_there_is_none() {
        use ttf_parser::OutlineBuilder;
        let range = 12.0;
        let field_of = |shape: &Shape, scale: f32| {
            let [l, b, r, t] = shape.bounds();
            let w = ((r - l) * scale + 2.0 * range).ceil() as u32 + 1;
            let h = ((t - b) * scale + 2.0 * range).ceil() as u32 + 1;
            let f = generate(
                shape,
                w,
                h,
                range,
                scale,
                [l - range / scale, b - range / scale],
            );
            (f, w, h)
        };
        let mut step = Shape::default();
        step.move_to(0.0, 0.0);
        step.line_to(0.0, 5.0);
        step.line_to(30.0, 5.0);
        step.line_to(30.0, 0.0);
        step.line_to(17.0, 0.0);
        step.line_to(16.4, -0.6);
        step.line_to(15.6, 0.3);
        step.close();
        let (f, w, h) = field_of(&step, 1.6);
        assert_eq!(edges_where_none(&f, w, h, range), 0, "the step");
        let Ok(face) = ttf_parser::Face::parse(crate::ui::INTER, 0) else {
            unreachable!()
        };
        let scale = 48.0 / f32::from(face.units_per_em());
        for ch in (33u8..127).map(char::from) {
            let Some(shape) = face.glyph_index(ch).and_then(|g| outline(&face, g.0)) else {
                continue;
            };
            let (f, w, h) = field_of(&shape, scale);
            assert_eq!(edges_where_none(&f, w, h, range), 0, "{ch}");
        }
    }
}
