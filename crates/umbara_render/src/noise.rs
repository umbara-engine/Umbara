//! Blue noise for the passes that take random samples (ambient occlusion, screen-space global
//! illumination, reflections, traced shadows and global illumination): a 128 × 128 texture of
//! four independent channels, each a void-and-cluster ranking (every value as often, and
//! neighbouring pixels as different as they can be). Its error is spread at high frequencies,
//! which blurs and temporal anti-aliasing take away, where white noise leaves blotches.
//!
//! Frame after frame the same pixel's value moves on by the golden ratio (`shaders/noise.wgsl`):
//! each pixel's values over time are evenly spread too, while every frame stays blue.

/// Pixels a side.
pub(crate) const SIZE: u32 = 128;

/// The texture's pixels, RGBA, row after row: made by [`generate`] (see the ignored test
/// `blue_noise_data_is_regenerated` to make them again).
const DATA: &[u8] = include_bytes!("blue_noise.bin");

/// The WGSL that reads it: `blue_noise(tex, pixel, frame, dimension)`.
pub(crate) const WGSL: &str = include_str!("shaders/noise.wgsl");

/// The blue noise texture, uploaded.
pub(crate) fn texture(device: &wgpu::Device, queue: &wgpu::Queue) -> wgpu::TextureView {
    let t = crate::util::texture(
        device,
        "blue noise",
        [SIZE, SIZE],
        1,
        1,
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
    );
    queue.write_texture(
        t.as_image_copy(),
        DATA,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(SIZE * 4),
            rows_per_image: Some(SIZE),
        },
        wgpu::Extent3d {
            width: SIZE,
            height: SIZE,
            depth_or_array_layers: 1,
        },
    );
    crate::util::view(&t)
}

/// One channel of blue noise `size` pixels a side (void and cluster, after Ulichney 1993):
/// each pixel's rank, 0 to size² - 1, in the order a growing pattern of dots fills them, each
/// new dot where the pattern so far leaves the biggest gap. `seed` places the first dots.
#[cfg(test)]
pub(crate) fn generate(size: usize, seed: u64) -> Vec<u32> {
    let n = size * size;
    // The energy one dot gives each pixel round it: a Gaussian of the distance, wrapping round
    // the edges (the texture tiles).
    let sigma = 1.9f32;
    let mut lut = vec![0.0f32; n];
    for y in 0..size {
        for x in 0..size {
            let dx = x.min(size - x) as f32;
            let dy = y.min(size - y) as f32;
            lut[y * size + x] = (-(dx * dx + dy * dy) / (2.0 * sigma * sigma)).exp();
        }
    }
    let toggle = |energy: &mut [f32], p: usize, sign: f32| {
        let (px, py) = (p % size, p / size);
        for y in 0..size {
            let ly = ((y + size - py) % size) * size;
            let row = y * size;
            for x in 0..size {
                energy[row + x] += sign * lut[ly + (x + size - px) % size];
            }
        }
    };
    // The densest dot (`on`: among the dots) or the emptiest gap (among the pixels without).
    let pick = |energy: &[f32], dots: &[bool], on: bool, densest: bool| -> usize {
        let mut best = usize::MAX;
        let mut value = if densest { f32::MIN } else { f32::MAX };
        for (i, (&e, &d)) in energy.iter().zip(dots).enumerate() {
            if d == on && ((densest && e > value) || (!densest && e < value)) {
                best = i;
                value = e;
            }
        }
        best
    };

    // A tenth of the pixels, at random, then evened out: the densest dot moved to the
    // emptiest gap until it would go back where it was.
    let mut state = seed | 1;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let mut dots = vec![false; n];
    let mut energy = vec![0.0f32; n];
    let first = n / 10;
    let mut placed = 0;
    while placed < first {
        let p = (next() % n as u64) as usize;
        if !dots[p] {
            dots[p] = true;
            toggle(&mut energy, p, 1.0);
            placed += 1;
        }
    }
    loop {
        let dense = pick(&energy, &dots, true, true);
        dots[dense] = false;
        toggle(&mut energy, dense, -1.0);
        let gap = pick(&energy, &dots, false, false);
        dots[gap] = true;
        toggle(&mut energy, gap, 1.0);
        if gap == dense {
            break;
        }
    }
    let start = (dots.clone(), energy.clone());

    let mut rank = vec![0u32; n];
    // Below the first dots: taken away densest first, each ranked below the last.
    let mut left = first;
    while left > 0 {
        let dense = pick(&energy, &dots, true, true);
        dots[dense] = false;
        toggle(&mut energy, dense, -1.0);
        left -= 1;
        rank[dense] = left as u32;
    }
    // Above them: each next dot in the emptiest gap, up to half the pixels; past half, the
    // gaps are the minority, so each next dot fills the densest cluster of gaps (the gaps'
    // own energy, the pattern turned inside out).
    let (mut dots, mut energy) = start;
    let mut count = first;
    while count < n / 2 {
        let gap = pick(&energy, &dots, false, false);
        dots[gap] = true;
        toggle(&mut energy, gap, 1.0);
        rank[gap] = count as u32;
        count += 1;
    }
    let mut gaps = vec![0.0f32; n];
    for (p, &d) in dots.iter().enumerate() {
        if !d {
            toggle(&mut gaps, p, 1.0);
        }
    }
    while count < n {
        let gap = pick(&gaps, &dots, false, true);
        dots[gap] = true;
        toggle(&mut gaps, gap, -1.0);
        rank[gap] = count as u32;
        count += 1;
    }
    rank
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A channel's values, 0 to 1, from the data.
    fn channel(c: usize) -> Vec<f32> {
        DATA.as_chunks::<4>()
            .0
            .iter()
            .map(|p| p[c] as f32 / 255.0)
            .collect()
    }

    /// The mean of each `b` × `b` block's average's square distance from one half: how much
    /// the noise is left at low frequencies, where blurs and anti-aliasing don't take it away.
    fn blotchiness(v: &[f32], b: usize) -> f32 {
        let s = SIZE as usize;
        let mut sum = 0.0;
        let mut blocks = 0;
        for by in (0..s).step_by(b) {
            for bx in (0..s).step_by(b) {
                let mut m = 0.0;
                for y in by..by + b {
                    for x in bx..bx + b {
                        m += v[y * s + x];
                    }
                }
                m /= (b * b) as f32;
                sum += (m - 0.5) * (m - 0.5);
                blocks += 1;
            }
        }
        sum / blocks as f32
    }

    /// Every value is as common in each channel, and blocks of 8 × 8 pixels average out far
    /// closer to grey than white noise's do (a uniform variable's variance over 64 samples is
    /// 1/768; blue noise has a small fraction of it).
    #[test]
    fn the_data_is_blue_noise() {
        assert_eq!(DATA.len(), (SIZE * SIZE * 4) as usize);
        for c in 0..4 {
            let mut counts = [0u32; 256];
            for p in DATA.as_chunks::<4>().0 {
                counts[p[c] as usize] += 1;
            }
            assert!(
                counts.iter().all(|&k| k == SIZE * SIZE / 256),
                "channel {c}: {counts:?}"
            );
            let b = blotchiness(&channel(c), 8);
            assert!(b < 1.0 / 768.0 / 4.0, "channel {c}: {b}");
        }
        // The channels aren't copies of each other.
        let (r, g) = (channel(0), channel(1));
        assert!(r.iter().zip(&g).filter(|(a, b)| a == b).count() < (SIZE * SIZE / 16) as usize);
    }

    /// White noise, for comparison: what the test above tells apart.
    #[test]
    fn white_noise_is_blotchy() {
        let mut state = 0x9E37_79B9_7F4A_7C15u64;
        let v: Vec<f32> = (0..SIZE * SIZE)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 40) as f32 / (1u64 << 24) as f32
            })
            .collect();
        assert!(blotchiness(&v, 8) > 1.0 / 768.0 / 2.0);
    }

    /// Writes `blue_noise.bin` again: `UMBARA_WRITE_BLUE_NOISE=1 cargo test -p umbara_render
    /// blue_noise_data_is_regenerated -- --ignored`. Without the variable it checks the data
    /// is what the generator makes.
    #[test]
    #[ignore = "slow: regenerates the blue noise (a few seconds a channel)"]
    fn blue_noise_data_is_regenerated() {
        let s = SIZE as usize;
        let channels: Vec<Vec<u32>> = (0..4u64).map(|c| generate(s, 0x5EED + c * 7919)).collect();
        let mut out = vec![0u8; s * s * 4];
        for (c, ranks) in channels.iter().enumerate() {
            for (p, &r) in ranks.iter().enumerate() {
                out[p * 4 + c] = (r as usize * 256 / (s * s)) as u8;
            }
        }
        if std::env::var_os("UMBARA_WRITE_BLUE_NOISE").is_some() {
            let path = concat!(env!("CARGO_MANIFEST_DIR"), "/src/blue_noise.bin");
            let Ok(()) = std::fs::write(path, &out) else {
                unreachable!("couldn't write {path}")
            };
        } else {
            assert!(
                out == DATA,
                "the generator makes other data than blue_noise.bin"
            );
        }
    }

    /// The generator ranks every pixel once.
    #[test]
    fn every_pixel_gets_a_rank() {
        let mut r = generate(16, 1);
        r.sort_unstable();
        assert_eq!(r, (0..256).collect::<Vec<u32>>());
    }
}
