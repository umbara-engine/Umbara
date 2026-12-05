//! How steady an image sequence is: what `frames` measures as it records. Each frame's luma
//! (0 to 255, from the image as shown) against the frame before, and against a reference
//! drawn at more samples a pixel when there's one, over the whole image and over parts of it.

/// The parts of the image measured apart.
pub const REGIONS: [&str; 4] = ["all", "edges", "far", "far edges"];

/// A region's sums over the sequence.
#[derive(Clone, Copy, Debug, Default)]
struct Sums {
    /// Pixels of frames after the first (frame-to-frame measures).
    pairs: f64,
    /// |L - L'| summed: how much a pixel changes from frame to frame.
    flicker: f64,
    /// |(L - L') - (R - R')|: the changes the reference doesn't have.
    excess: f64,
    /// Pixels of frames between two others (measures over three frames).
    triples: f64,
    /// |L' - (L + L'') / 2|: what goes back and forth from frame to frame, not what moves
    /// on steadily; and the same of the reference.
    shimmer: f64,
    ref_shimmer: f64,
    /// Pixels of every frame (measures against the reference).
    pixels: f64,
    /// |L - R| and (L - R)², summed.
    error: f64,
    error2: f64,
    /// The image's squared gradients and the reference's, summed.
    detail: f64,
    ref_detail: f64,
}

/// What a region measured, averaged (luma steps of 0 to 255).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Measure {
    /// The mean change from one frame to the next.
    pub flicker: f64,
    /// The mean change from one frame to the next that the reference doesn't have (equal
    /// to `flicker` without a reference).
    pub excess: f64,
    /// The mean of how far each frame is from the mean of the frames before and after it:
    /// flicker that goes back and forth (shimmer), without the steady changes of things
    /// moving on (an edge gliding across a pixel changes it steadily). It needs no
    /// reference, which, drawn without anti-aliasing, shimmers too in motion.
    pub shimmer: f64,
    /// The reference's own shimmer (0 without one). Drawn without anti-aliasing, it
    /// shimmers in motion too: a smooth image measures below it.
    pub ref_shimmer: f64,
    /// The mean difference from the reference (0 without one).
    pub error: f64,
    /// Against the reference, in decibels (infinite when equal, 0 without one).
    pub psnr: f64,
    /// How steep the image is against the reference (the root of its mean squared gradient
    /// over the reference's): below 1 blurrier, above 1 sharper or noisier (0 without one).
    pub sharpness: f64,
    /// The mean of each pixel's standard deviation over the frames (of its difference from
    /// the reference, with one).
    pub spread: f64,
    /// How much of the image the region is.
    pub share: f64,
}

/// A sequence measured frame by frame, keeping only the last frame.
pub struct Meter {
    width: usize,
    height: usize,
    /// The far part: x, y, width, height in pixels (where the distance is, in a view).
    far: [usize; 4],
    frames: u32,
    referenced: bool,
    /// The last two frames' luma and their reference's, the last last.
    history: Vec<(Vec<f32>, Option<Vec<f32>>)>,
    /// Per pixel: the sum and the sum of squares of its value (against the reference), and
    /// its shimmer (the heat map).
    sum: Vec<f64>,
    sum2: Vec<f64>,
    changes: Vec<f64>,
    /// Per pixel: how often it was on an edge.
    edge_frames: Vec<u32>,
    sums: [Sums; 4],
}

/// The luma of an sRGB image's pixels (Rec. 709 weights on the encoded values).
pub fn luma(rgba: &[u8]) -> Vec<f32> {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .map(|p| 0.2126 * f32::from(p[0]) + 0.7152 * f32::from(p[1]) + 0.0722 * f32::from(p[2]))
        .collect()
}

/// How steep a luma image is at each pixel: its Sobel gradient, in luma steps a pixel.
pub fn gradients(l: &[f32], width: usize, height: usize) -> Vec<f32> {
    let at = |x: isize, y: isize| {
        let x = x.clamp(0, width as isize - 1) as usize;
        let y = y.clamp(0, height as isize - 1) as usize;
        l[y * width + x]
    };
    let mut out = Vec::with_capacity(width * height);
    for y in 0..height as isize {
        for x in 0..width as isize {
            let gx = at(x + 1, y - 1) + 2.0 * at(x + 1, y) + at(x + 1, y + 1)
                - at(x - 1, y - 1)
                - 2.0 * at(x - 1, y)
                - at(x - 1, y + 1);
            let gy = at(x - 1, y + 1) + 2.0 * at(x, y + 1) + at(x + 1, y + 1)
                - at(x - 1, y - 1)
                - 2.0 * at(x, y - 1)
                - at(x + 1, y - 1);
            // The Sobel kernel sums to 4 times a step.
            out.push((gx * gx + gy * gy).sqrt() * 0.25);
        }
    }
    out
}

/// Where a luma image has edges: a Sobel gradient of at least `threshold` (luma steps),
/// grown by a pixel.
pub fn edges(l: &[f32], width: usize, height: usize, threshold: f32) -> Vec<bool> {
    let strong: Vec<bool> = gradients(l, width, height)
        .iter()
        .map(|g| *g >= threshold)
        .collect();
    let mut out = strong.clone();
    for y in 0..height {
        for x in 0..width {
            if strong[y * width + x] {
                for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
                    let (nx, ny) = (x as isize + dx, y as isize + dy);
                    if nx >= 0 && ny >= 0 && (nx as usize) < width && (ny as usize) < height {
                        out[ny as usize * width + nx as usize] = true;
                    }
                }
            }
        }
    }
    out
}

/// Whether pixel `i` of an image `width` wide is in `rect` (x, y, width, height).
fn in_rect(i: usize, width: usize, rect: [usize; 4]) -> bool {
    let (x, y) = (i % width, i / width);
    let [rx, ry, rw, rh] = rect;
    x >= rx && x < rx + rw && y >= ry && y < ry + rh
}

/// How strong an edge must be to count as one (luma steps across a pixel).
pub const EDGE_THRESHOLD: f32 = 12.0;

impl Meter {
    /// A meter for `width` x `height` frames whose far part is `far` (x, y, width, height in
    /// pixels).
    pub fn new(width: u32, height: u32, far: [u32; 4]) -> Meter {
        let n = (width * height) as usize;
        Meter {
            width: width as usize,
            height: height as usize,
            far: far.map(|v| v as usize),
            frames: 0,
            referenced: false,
            history: Vec::new(),
            sum: vec![0.0; n],
            sum2: vec![0.0; n],
            changes: vec![0.0; n],
            edge_frames: vec![0; n],
            sums: [Sums::default(); 4],
        }
    }

    /// Adds a frame (sRGB RGBA) and, if there's one, the reference's (the same size).
    pub fn add(&mut self, rgba: &[u8], reference: Option<&[u8]>) {
        let l = luma(rgba);
        let r = reference.map(luma);
        self.referenced |= r.is_some();
        // Edges of the reference (the true image) if there's one, of the frame otherwise.
        let e = edges(
            r.as_ref().unwrap_or(&l),
            self.width,
            self.height,
            EDGE_THRESHOLD,
        );
        for (i, on) in e.iter().enumerate() {
            self.edge_frames[i] += u32::from(*on);
        }
        let (width, far) = (self.width, self.far);
        let region = |i: usize| {
            let up = in_rect(i, width, far);
            [true, e[i], up, up && e[i]]
        };
        // How far the middle one of three is from the mean of the other two.
        let bent = |a: &[f32], b: &[f32], c: &[f32], i: usize| {
            f64::from((b[i] - 0.5 * (a[i] + c[i])).abs())
        };
        if let [(l0, r0), (l1, r1)] = &self.history[..] {
            for i in 0..l.len() {
                let sh = bent(l0, l1, &l, i);
                let rs = match (r0, r1, &r) {
                    (Some(r0), Some(r1), Some(r)) => bent(r0, r1, r, i),
                    _ => 0.0,
                };
                self.changes[i] += sh;
                let into = region(i);
                for (k, s) in self.sums.iter_mut().enumerate() {
                    if into[k] {
                        s.triples += 1.0;
                        s.shimmer += sh;
                        s.ref_shimmer += rs;
                    }
                }
            }
        }
        let detail = r.as_ref().map(|r| {
            (
                gradients(&l, self.width, self.height),
                gradients(r, self.width, self.height),
            )
        });
        for i in 0..l.len() {
            let d = f64::from(l[i] - r.as_ref().map_or(0.0, |r| r[i]));
            self.sum[i] += d;
            self.sum2[i] += d * d;
            let into = region(i);
            for (k, s) in self.sums.iter_mut().enumerate() {
                if into[k] {
                    s.pixels += 1.0;
                    if let Some((gl, gr)) = &detail {
                        s.error += d.abs();
                        s.error2 += d * d;
                        s.detail += f64::from(gl[i] * gl[i]);
                        s.ref_detail += f64::from(gr[i] * gr[i]);
                    }
                }
            }
        }
        if let Some((pl, pr)) = self.history.last() {
            for i in 0..l.len() {
                let dl = f64::from(l[i] - pl[i]);
                let dr = match (&r, pr) {
                    (Some(r), Some(pr)) => f64::from(r[i] - pr[i]),
                    _ => 0.0,
                };
                let ex = (dl - dr).abs();
                let into = region(i);
                for (k, s) in self.sums.iter_mut().enumerate() {
                    if into[k] {
                        s.pairs += 1.0;
                        s.flicker += dl.abs();
                        s.excess += ex;
                    }
                }
            }
        }
        self.frames += 1;
        if self.history.len() == 2 {
            self.history.remove(0);
        }
        self.history.push((l, r));
    }

    pub fn frames(&self) -> u32 {
        self.frames
    }

    /// The measures of each of [`REGIONS`].
    pub fn measures(&self) -> [Measure; 4] {
        let n = f64::from(self.frames.max(1));
        let all = (self.width * self.height) as f64;
        std::array::from_fn(|k| {
            let s = self.sums[k];
            let per = |v: f64, by: f64| if by > 0.0 { v / by } else { 0.0 };
            let mse = per(s.error2, s.pixels);
            // Each pixel's spread over the frames, averaged over the region's pixels (a pixel
            // counted as many times as it was in the region, for the edges).
            let mut spread = 0.0;
            let mut weight = 0.0;
            for i in 0..self.sum.len() {
                let up = in_rect(i, self.width, self.far);
                let w = match k {
                    0 => n,
                    1 => f64::from(self.edge_frames[i]),
                    2 => {
                        if up {
                            n
                        } else {
                            0.0
                        }
                    }
                    _ => {
                        if up {
                            f64::from(self.edge_frames[i])
                        } else {
                            0.0
                        }
                    }
                };
                if w > 0.0 {
                    let m = self.sum[i] / n;
                    spread += w * (self.sum2[i] / n - m * m).max(0.0).sqrt();
                    weight += w;
                }
            }
            Measure {
                flicker: per(s.flicker, s.pairs),
                excess: per(s.excess, s.pairs),
                shimmer: per(s.shimmer, s.triples),
                ref_shimmer: per(s.ref_shimmer, s.triples),
                error: per(s.error, s.pixels),
                psnr: if !self.referenced {
                    0.0
                } else if mse > 0.0 {
                    10.0 * (255.0 * 255.0 / mse).log10()
                } else {
                    f64::INFINITY
                },
                sharpness: per(s.detail, s.ref_detail).sqrt(),
                spread: per(spread, weight),
                share: per(s.pixels, all * n),
            }
        })
    }

    /// Where the image shimmers: each pixel's mean shimmer (see [`Measure::shimmer`]), black
    /// for none to white for `full` luma steps or more.
    pub fn heat_map(&self, full: f64) -> Vec<u8> {
        let pairs = f64::from(self.frames.saturating_sub(2).max(1));
        let mut out = Vec::with_capacity(self.changes.len() * 4);
        for c in &self.changes {
            let v = (c / pairs / full).clamp(0.0, 1.0);
            // Black, through red and yellow, to white.
            let r = (v * 3.0).min(1.0);
            let g = (v * 3.0 - 1.0).clamp(0.0, 1.0);
            let b = (v * 3.0 - 2.0).clamp(0.0, 1.0);
            out.extend([(r * 255.0) as u8, (g * 255.0) as u8, (b * 255.0) as u8, 255]);
        }
        out
    }

    /// The measures as JSON (an object by region).
    pub fn json(&self) -> String {
        let num = |v: f64| {
            if v.is_finite() {
                format!("{v:.4}")
            } else {
                "null".to_owned()
            }
        };
        let parts: Vec<String> = REGIONS
            .iter()
            .zip(self.measures())
            .map(|(name, m)| {
                format!(
                    "    \"{name}\": {{ \"flicker\": {}, \"excess\": {}, \"shimmer\": {}, \"ref_shimmer\": {}, \"error\": {}, \"psnr\": {}, \"sharpness\": {}, \"spread\": {}, \"share\": {} }}",
                    num(m.flicker),
                    num(m.excess),
                    num(m.shimmer),
                    num(m.ref_shimmer),
                    num(m.error),
                    num(m.psnr),
                    num(m.sharpness),
                    num(m.spread),
                    num(m.share)
                )
            })
            .collect();
        format!(
            "{{\n  \"frames\": {},\n  \"reference\": {},\n  \"regions\": {{\n{}\n  }}\n}}\n",
            self.frames,
            self.referenced,
            parts.join(",\n")
        )
    }

    /// The measures as a table.
    pub fn table(&self) -> String {
        let mut out = format!(
            "{:<12} {:>8} {:>8} {:>8} {:>8} {:>8} {:>7} {:>6} {:>8} {:>6}\n",
            "region",
            "flicker",
            "excess",
            "shimmer",
            "(ref)",
            "error",
            "psnr",
            "sharp",
            "spread",
            "share"
        );
        for (name, m) in REGIONS.iter().zip(self.measures()) {
            out += &format!(
                "{:<12} {:>8.3} {:>8.3} {:>8.3} {:>8.3} {:>8.3} {:>7.2} {:>6.3} {:>8.3} {:>5.1}%\n",
                name,
                m.flicker,
                m.excess,
                m.shimmer,
                m.ref_shimmer,
                m.error,
                m.psnr,
                m.sharpness,
                m.spread,
                m.share * 100.0
            );
        }
        out
    }
}

/// A reference drawn `k` times as wide and high, averaged down to `width` x `height` in
/// linear light (sRGB RGBA in and out).
pub fn downsample(rgba: &[u8], width: u32, height: u32, k: u32) -> Vec<u8> {
    let to_lin = |c: u8| {
        let c = f32::from(c) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let lut: Vec<f32> = (0..=255u8).map(to_lin).collect();
    let to_srgb = |l: f32| {
        let c = if l <= 0.003_130_8 {
            l * 12.92
        } else {
            1.055 * l.powf(1.0 / 2.4) - 0.055
        };
        (c * 255.0).round().clamp(0.0, 255.0) as u8
    };
    let (w, h, k) = (width as usize, height as usize, k.max(1) as usize);
    let big_w = w * k;
    let mut out = Vec::with_capacity(w * h * 4);
    let n = (k * k) as f32;
    for y in 0..h {
        for x in 0..w {
            let mut acc = [0.0f32; 4];
            for j in 0..k {
                for i in 0..k {
                    let p = ((y * k + j) * big_w + x * k + i) * 4;
                    for (c, a) in acc.iter_mut().enumerate().take(3) {
                        *a += lut[rgba[p + c] as usize];
                    }
                    acc[3] += f32::from(rgba[p + 3]);
                }
            }
            out.extend([
                to_srgb(acc[0] / n),
                to_srgb(acc[1] / n),
                to_srgb(acc[2] / n),
                (acc[3] / n).round() as u8,
            ]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grey(w: usize, h: usize, f: impl Fn(usize, usize) -> u8) -> Vec<u8> {
        let mut out = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let v = f(x, y);
                out.extend([v, v, v, 255]);
            }
        }
        out
    }

    /// A still image doesn't flicker; one whose edge pixel alternates does, there only.
    #[test]
    fn flicker_is_the_change_from_frame_to_frame() {
        let (w, h) = (16, 8);
        let mut still = Meter::new(w as u32, h as u32, [0, 0, w as u32, h as u32 / 2]);
        let mut shimmer = Meter::new(w as u32, h as u32, [0, 0, w as u32, h as u32 / 2]);
        for f in 0..6 {
            still.add(&grey(w, h, |x, _| if x < 8 { 40 } else { 200 }), None);
            // The edge's column takes the dark or the light side in turn (in the far rows).
            shimmer.add(
                &grey(w, h, |x, y| {
                    if x < 8 || (x == 8 && y < 4 && f % 2 == 0) {
                        40
                    } else {
                        200
                    }
                }),
                None,
            );
        }
        let s = still.measures();
        assert!(
            s.iter()
                .all(|m| m.flicker == 0.0 && m.shimmer == 0.0 && m.spread == 0.0),
            "{s:?}"
        );
        let m = shimmer.measures();
        let step = 160.0;
        // 4 of 128 pixels change by a full step each frame.
        assert!((m[0].flicker - step * 4.0 / 128.0).abs() < 1e-3, "{m:?}");
        assert!(
            (m[0].shimmer - step * 4.0 / 128.0).abs() < 1e-3,
            "back and forth: all of it shimmer {m:?}"
        );
        assert!(m[1].flicker > m[0].flicker * 2.5, "edges hold it: {m:?}");
        assert!(m[3].flicker > m[1].flicker, "the far edges more: {m:?}");
        assert!(m[0].spread > 0.0 && m[0].psnr == 0.0, "{m:?}");
        assert!(shimmer.json().contains("\"far edges\""));
        let heat = shimmer.heat_map(step);
        assert_eq!(
            &heat[8 * 4..8 * 4 + 3],
            &[255, 255, 255],
            "white where it flickers"
        );
        assert_eq!(&heat[0..3], &[0, 0, 0]);
    }

    /// Against a reference, a frame moving as the reference moves has no excess flicker,
    /// only its own error.
    #[test]
    fn the_reference_takes_out_the_motion() {
        let (w, h) = (12, 6);
        let mut m = Meter::new(w as u32, h as u32, [0, 0, w as u32, h as u32 / 2]);
        for f in 0..5 {
            let r = grey(w, h, |x, _| if x < 3 + f { 30 } else { 220 });
            // The same edge, a little softer.
            let l = grey(w, h, |x, _| {
                if x + 1 == 3 + f {
                    50
                } else if x < 3 + f {
                    30
                } else {
                    220
                }
            });
            m.add(&l, Some(&r));
        }
        let all = m.measures()[0];
        assert!(all.flicker > 1.0, "the edge moves: {all:?}");
        assert!(
            all.excess < all.flicker * 0.5,
            "mostly as the reference: {all:?}"
        );
        assert!(all.error > 0.0 && all.psnr.is_finite(), "{all:?}");
        assert!(
            all.sharpness > 0.5 && all.sharpness < 0.99,
            "a softer edge: {all:?}"
        );
        let mut same = Meter::new(w as u32, h as u32, [0, 0, w as u32, h as u32 / 2]);
        let r = grey(w, h, |x, _| (x * 20) as u8);
        same.add(&r, Some(&r));
        same.add(&r, Some(&r));
        assert!(same.measures()[0].psnr.is_infinite());
    }

    /// An edge gliding a quarter of a pixel a frame barely shimmers drawn smooth (each pixel
    /// covered a little more each frame), and does drawn aliased (pixels jumping whole).
    #[test]
    fn shimmer_is_what_steady_motion_doesnt_explain() {
        let (w, h) = (24, 4);
        let mut smooth = Meter::new(w as u32, h as u32, [0, 0, w as u32, h as u32]);
        let mut aliased = Meter::new(w as u32, h as u32, [0, 0, w as u32, h as u32]);
        for f in 0..12 {
            let edge = 6.0 + 0.25 * f as f32;
            let cover = |x: usize| (edge - x as f32).clamp(0.0, 1.0);
            smooth.add(&grey(w, h, |x, _| (40.0 + 160.0 * cover(x)) as u8), None);
            aliased.add(
                &grey(w, h, |x, _| if cover(x) >= 0.5 { 200 } else { 40 }),
                None,
            );
        }
        let (s, a) = (smooth.measures()[0], aliased.measures()[0]);
        assert!(
            s.flicker > 0.0 && (s.flicker - a.flicker).abs() < 0.5,
            "{s:?} {a:?}"
        );
        assert!(a.shimmer > 4.0 * s.shimmer, "{s:?} {a:?}");
        assert_eq!(s.ref_shimmer, 0.0, "no reference");
    }

    #[test]
    fn references_are_averaged_in_linear_light() {
        // 2 x 2 black and white pixels: half the light, not half the code.
        let big = [
            0u8, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255, 0, 0, 0, 255,
        ];
        let small = downsample(&big, 1, 1, 2);
        assert_eq!(small, vec![188, 188, 188, 255]);
        let e = edges(
            &luma(&grey(8, 1, |x, _| if x < 4 { 0 } else { 255 })),
            8,
            1,
            12.0,
        );
        assert_eq!(e, [false, false, true, true, true, true, false, false]);
    }
}
