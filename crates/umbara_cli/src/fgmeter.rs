//! How close generated frames come to the frames drawn at their time: what `frames --fg`
//! measures. Each generated image against the frame drawn at its moment (RGB, 0 to 255),
//! over the whole image and over the contours (where the motion jumps: an object's outline
//! against what's behind it), next to what blending the frames around it would give and what
//! showing the frame before again would.

/// The images measured, in the order they're reported.
pub const KINDS: [&str; 3] = ["generated", "blend", "hold"];
/// The parts of the image measured apart.
pub const REGIONS: [&str; 2] = ["all", "contours"];

#[derive(Clone, Copy, Debug, Default)]
struct Sums {
    pixels: f64,
    error: f64,
    error2: f64,
}

/// A region's mean error (RGB steps of 0 to 255) and its PSNR.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Measure {
    pub error: f64,
    pub psnr: f64,
}

pub struct FgMeter {
    width: usize,
    height: usize,
    frames: u32,
    /// [kind][region].
    sums: [[Sums; 2]; 3],
    /// The contours' share of the pixels measured.
    contour_pixels: f64,
    /// Each pixel's error in the generated images, summed.
    errors: Vec<f32>,
}

/// Where the motion jumps: pixels (of an image `size`) within `grow` pixels of a motion
/// (uv a frame, `field` pixels) that differs from a neighbour's by more than `jump` pixels.
pub fn contours(
    motion: &[[f32; 2]],
    field: [u32; 2],
    size: [u32; 2],
    jump: f32,
    grow: u32,
) -> Vec<bool> {
    let (fw, fh) = (field[0] as usize, field[1] as usize);
    let (w, h) = (size[0] as usize, size[1] as usize);
    let px = [w as f32, h as f32];
    let mut seed = vec![false; fw * fh];
    for y in 0..fh {
        for x in 0..fw {
            let m = motion[y * fw + x];
            for (nx, ny) in [(x + 1, y), (x, y + 1)] {
                if nx >= fw || ny >= fh {
                    continue;
                }
                let n = motion[ny * fw + nx];
                let d = [(m[0] - n[0]) * px[0], (m[1] - n[1]) * px[1]];
                if d[0] * d[0] + d[1] * d[1] > jump * jump {
                    seed[y * fw + x] = true;
                    seed[ny * fw + nx] = true;
                }
            }
        }
    }
    // At the image's size, then grown (a square, rows then columns).
    let mut out: Vec<bool> = (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            seed[(y * fh / h).min(fh - 1) * fw + (x * fw / w).min(fw - 1)]
        })
        .collect();
    let g = grow as usize;
    let mut rows = out.clone();
    for y in 0..h {
        let mut last: Option<usize> = None;
        for x in 0..w {
            if out[y * w + x] {
                last = Some(x);
            }
            if last.is_some_and(|l| x - l <= g) {
                rows[y * w + x] = true;
            }
        }
        last = None;
        for x in (0..w).rev() {
            if out[y * w + x] {
                last = Some(x);
            }
            if last.is_some_and(|l| l - x <= g) {
                rows[y * w + x] = true;
            }
        }
    }
    out.clone_from(&rows);
    for x in 0..w {
        let mut last: Option<usize> = None;
        for y in 0..h {
            if rows[y * w + x] {
                last = Some(y);
            }
            if last.is_some_and(|l| y - l <= g) {
                out[y * w + x] = true;
            }
        }
        last = None;
        for y in (0..h).rev() {
            if rows[y * w + x] {
                last = Some(y);
            }
            if last.is_some_and(|l| l - y <= g) {
                out[y * w + x] = true;
            }
        }
    }
    out
}

impl FgMeter {
    pub fn new(width: u32, height: u32) -> FgMeter {
        FgMeter {
            width: width as usize,
            height: height as usize,
            frames: 0,
            sums: Default::default(),
            contour_pixels: 0.0,
            errors: vec![0.0; (width * height) as usize],
        }
    }

    /// A generated image `made` against `truth`, drawn at its moment, with the frames drawn
    /// `before` and `after` it (the ones it was made from); `contour` marks the contours.
    pub fn add(
        &mut self,
        made: &[u8],
        truth: &[u8],
        before: &[u8],
        after: &[u8],
        contour: &[bool],
    ) {
        self.frames += 1;
        let n = self.width * self.height;
        for i in 0..n {
            let c = contour.get(i).copied().unwrap_or(false);
            self.contour_pixels += f64::from(u8::from(c));
            let mut e = [[0.0f64; 2]; 3];
            for ch in 0..3 {
                let k = i * 4 + ch;
                let t = f64::from(truth[k]);
                let blend = (f64::from(before[k]) + f64::from(after[k])) * 0.5;
                for (j, v) in [f64::from(made[k]), blend, f64::from(before[k])]
                    .into_iter()
                    .enumerate()
                {
                    let d = v - t;
                    e[j][0] += d.abs();
                    e[j][1] += d * d;
                }
            }
            self.errors[i] += (e[0][0] / 3.0) as f32;
            for (j, ej) in e.iter().enumerate() {
                for r in 0..2 {
                    if r == 1 && !c {
                        continue;
                    }
                    let s = &mut self.sums[j][r];
                    s.pixels += 3.0;
                    s.error += ej[0];
                    s.error2 += ej[1];
                }
            }
        }
    }

    /// The measures, by kind then region.
    pub fn measures(&self) -> [[Measure; 2]; 3] {
        self.sums.map(|k| {
            k.map(|s| {
                let p = s.pixels.max(1.0);
                let mse = s.error2 / p;
                Measure {
                    error: s.error / p,
                    psnr: if mse > 0.0 {
                        10.0 * (255.0 * 255.0 / mse).log10()
                    } else {
                        f64::INFINITY
                    },
                }
            })
        })
    }

    /// The contours' share of the image.
    pub fn contour_share(&self) -> f64 {
        self.contour_pixels / (self.width * self.height * self.frames.max(1) as usize) as f64
    }

    /// Each pixel's mean error in the generated images as a heat map (black, through red and
    /// yellow, to white at `full`).
    pub fn heat_map(&self, full: f32) -> Vec<u8> {
        let frames = self.frames.max(1) as f32;
        let mut out = Vec::with_capacity(self.errors.len() * 4);
        for e in &self.errors {
            let v = (e / frames / full).clamp(0.0, 1.0);
            let r = (v * 3.0).min(1.0);
            let g = (v * 3.0 - 1.0).clamp(0.0, 1.0);
            let b = (v * 3.0 - 2.0).clamp(0.0, 1.0);
            out.extend([(r * 255.0) as u8, (g * 255.0) as u8, (b * 255.0) as u8, 255]);
        }
        out
    }

    pub fn json(&self) -> String {
        let num = |v: f64| {
            if v.is_finite() {
                format!("{v:.4}")
            } else {
                "null".to_owned()
            }
        };
        let kinds: Vec<String> = KINDS
            .iter()
            .zip(self.measures())
            .map(|(kind, m)| {
                let regions: Vec<String> = REGIONS
                    .iter()
                    .zip(m)
                    .map(|(r, m)| {
                        format!(
                            "\"{r}\": {{ \"error\": {}, \"psnr\": {} }}",
                            num(m.error),
                            num(m.psnr)
                        )
                    })
                    .collect();
                format!("    \"{kind}\": {{ {} }}", regions.join(", "))
            })
            .collect();
        format!(
            "{{\n  \"generated_frames\": {},\n  \"contour_share\": {},\n  \"images\": {{\n{}\n  }}\n}}\n",
            self.frames,
            num(self.contour_share()),
            kinds.join(",\n")
        )
    }

    pub fn table(&self) -> String {
        let mut out = format!(
            "{:<10} {:>9} {:>8} {:>13} {:>8}\n",
            "image", "error", "psnr", "contour error", "psnr"
        );
        for (kind, m) in KINDS.iter().zip(self.measures()) {
            out += &format!(
                "{:<10} {:>9.3} {:>8.2} {:>13.3} {:>8.2}\n",
                kind, m[0].error, m[0].psnr, m[1].error, m[1].psnr
            );
        }
        out += &format!(
            "{} generated frames; contours {:.1}% of the image\n",
            self.frames,
            self.contour_share() * 100.0
        );
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grey(w: usize, h: usize, f: impl Fn(usize, usize) -> u8) -> Vec<u8> {
        let mut v = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            for x in 0..w {
                let g = f(x, y);
                v.extend([g, g, g, 255]);
            }
        }
        v
    }

    #[test]
    fn contours_are_where_the_motion_jumps() {
        // A 4 x 4 field: the left half still, the right half moving a pixel of 8.
        let motion: Vec<[f32; 2]> = (0..16)
            .map(|i| {
                if i % 4 < 2 {
                    [0.0, 0.0]
                } else {
                    [1.0 / 8.0, 0.0]
                }
            })
            .collect();
        let c = contours(&motion, [4, 4], [8, 8], 0.5, 0);
        let row: Vec<bool> = c[0..8].to_vec();
        assert_eq!(
            row,
            [false, false, true, true, true, true, false, false],
            "the two field pixels either side of the jump"
        );
        let grown = contours(&motion, [4, 4], [8, 8], 0.5, 1);
        assert!(grown[1] && grown[6] && !grown[0]);
        let still = contours(&[[0.0, 0.0]; 16], [4, 4], [8, 8], 0.5, 2);
        assert!(still.iter().all(|c| !c));
    }

    #[test]
    fn generated_frames_are_measured_against_the_truth_and_the_easy_ways() {
        let (w, h) = (8, 4);
        // An edge moving from x = 2 to x = 6: halfway at 4.
        let edge = |at: usize| grey(w, h, move |x, _| if x < at { 200 } else { 20 });
        let (before, truth, after) = (edge(2), edge(4), edge(6));
        let mut m = FgMeter::new(w as u32, h as u32);
        let contour: Vec<bool> = (0..w * h).map(|i| (2..6).contains(&(i % w))).collect();
        m.add(&truth, &truth, &before, &after, &contour);
        let [made, blend, hold] = m.measures();
        assert!(made[0].psnr.is_infinite() && made[0].error == 0.0);
        assert!(blend[0].error > 0.0 && hold[0].error > 0.0);
        assert!(
            (blend[1].error - 90.0).abs() < 1e-9,
            "in the contours: blend off by 90 everywhere"
        );
        assert!((m.contour_share() - 0.5).abs() < 1e-9);
        assert!(m.json().contains("\"generated\""));
        assert!(m.table().contains("hold"));
    }
}
