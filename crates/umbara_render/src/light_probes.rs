//! Light probes: the light round a point as spherical harmonics (nine colours, to the second
//! band), projected from a baked probe's cubemap and convolved for matte surfaces. An object
//! among a scene's probes is lit by them instead of the sky's ambient light.

use glam::Vec3;

use crate::probes::ProbeImage;

/// The numbers a probe keeps: nine colours (RGB), coefficient by coefficient.
pub const SH: usize = 27;

/// The nine basis functions at the unit direction `d`.
fn basis(d: Vec3) -> [f32; 9] {
    let (x, y, z) = (d.x, d.y, d.z);
    [
        0.282_095,
        0.488_603 * y,
        0.488_603 * z,
        0.488_603 * x,
        1.092_548 * x * y,
        1.092_548 * y * z,
        0.315_392 * (3.0 * z * z - 1.0),
        1.092_548 * x * z,
        0.546_274 * (x * x - y * y),
    ]
}

/// The direction of texel (`x`, `y`) of face `f` (+X, -X, +Y, -Y, +Z, -Z; rows top to
/// bottom), as cubemaps lay them out.
pub(crate) fn texel_direction(f: usize, x: u32, y: u32, size: u32) -> Vec3 {
    let u = 2.0 * (x as f32 + 0.5) / size as f32 - 1.0;
    let v = 2.0 * (y as f32 + 0.5) / size as f32 - 1.0;
    match f {
        0 => Vec3::new(1.0, -v, -u),
        1 => Vec3::new(-1.0, -v, u),
        2 => Vec3::new(u, 1.0, v),
        3 => Vec3::new(u, -1.0, -v),
        4 => Vec3::new(u, -v, 1.0),
        _ => Vec3::new(-u, -v, -1.0),
    }
    .normalize()
}

/// A half float's value.
pub(crate) fn from_half(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exp = u32::from((h >> 10) & 0x1f);
    let mant = u32::from(h & 0x3ff);
    match exp {
        0 => sign * mant as f32 / 16_777_216.0,
        31 if mant == 0 => sign * f32::INFINITY,
        31 => f32::NAN,
        _ => {
            let bits = (u32::from(h & 0x8000) << 16) | ((exp + 112) << 23) | (mant << 13);
            f32::from_bits(bits)
        }
    }
}

/// The light round a probe from its image (the largest mip, every texel by the part of the
/// sphere it covers), convolved with a cosine and divided by π: [`evaluate`] then gives what a
/// matte white surface facing a direction shows (as the sky's irradiance map holds).
pub fn project(image: &ProbeImage) -> [f32; SH] {
    let size = image.size.max(1);
    let face = (size * size * 4) as usize;
    let mut sums = [0.0f64; SH];
    let mut total = 0.0f64;
    for f in 0..6 {
        for y in 0..size {
            for x in 0..size {
                let i = f * face + ((y * size + x) * 4) as usize;
                let Some(px) = image.data.get(i..i + 3) else {
                    continue;
                };
                let rgb = [px[0], px[1], px[2]].map(|h| {
                    let v = from_half(h);
                    if v.is_finite() { v.max(0.0) } else { 0.0 }
                });
                let u = 2.0 * (x as f32 + 0.5) / size as f32 - 1.0;
                let v = 2.0 * (y as f32 + 0.5) / size as f32 - 1.0;
                // The texel's solid angle (up to a constant, made up below).
                let w = f64::from(1.0 / (1.0 + u * u + v * v).powf(1.5));
                total += w;
                let b = basis(texel_direction(f, x, y, size));
                for (k, bk) in b.iter().enumerate() {
                    for c in 0..3 {
                        sums[k * 3 + c] += w * f64::from(bk * rgb[c]);
                    }
                }
            }
        }
    }
    // The sphere's 4π over what the texels covered; then the cosine's convolution over π, by
    // band (π, 2π/3, π/4).
    let norm = if total > 0.0 {
        4.0 * std::f64::consts::PI / total
    } else {
        0.0
    };
    let band = [
        1.0,
        2.0 / 3.0,
        2.0 / 3.0,
        2.0 / 3.0,
        0.25,
        0.25,
        0.25,
        0.25,
        0.25,
    ];
    let mut out = [0.0f32; SH];
    for (k, o) in out.iter_mut().enumerate() {
        *o = (sums[k] * norm * band[k / 3]) as f32;
    }
    out
}

/// What a matte white surface facing `n` shows, lit by `sh` (as the shaders work it out).
pub fn evaluate(sh: &[f32; SH], n: Vec3) -> Vec3 {
    let b = basis(n.normalize_or(Vec3::Y));
    let mut c = Vec3::ZERO;
    for (k, bk) in b.iter().enumerate() {
        c += Vec3::new(sh[k * 3], sh[k * 3 + 1], sh[k * 3 + 2]) * *bk;
    }
    c.max(Vec3::ZERO)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::post::half_bits;

    /// A probe image of one mip whose texels are `light(direction)`.
    fn image(size: u32, light: impl Fn(Vec3) -> [f32; 3]) -> ProbeImage {
        let mut data = Vec::new();
        for f in 0..6 {
            for y in 0..size {
                for x in 0..size {
                    let c = light(texel_direction(f, x, y, size));
                    data.extend([half_bits(c[0]), half_bits(c[1]), half_bits(c[2]), 0]);
                }
            }
        }
        ProbeImage {
            size,
            mips: 1,
            data,
        }
    }

    /// Faces point where cubemaps say: each face's centre along its axis.
    #[test]
    fn texels_look_where_cubemaps_say() {
        let axes = [
            Vec3::X,
            Vec3::NEG_X,
            Vec3::Y,
            Vec3::NEG_Y,
            Vec3::Z,
            Vec3::NEG_Z,
        ];
        for (f, axis) in axes.into_iter().enumerate() {
            let d = texel_direction(f, 31, 31, 63);
            assert!(d.distance(axis) < 1e-5, "{f}: {d}");
        }
        // +Y's top row is towards -Z; +Z's left column towards -X.
        assert!(texel_direction(2, 5, 0, 64).z < -0.6);
        assert!(texel_direction(4, 0, 5, 64).x < -0.6);
        assert_eq!(from_half(half_bits(1.5)), 1.5);
        assert_eq!(from_half(half_bits(-0.25)), -0.25);
    }

    /// Light the same from everywhere lights every surface the same (a white surface shows
    /// it as it is); light from above lights what faces up, not what faces down, and both
    /// sides alike.
    #[test]
    fn probes_keep_where_the_light_comes_from() {
        let even = project(&image(32, |_| [0.5, 1.0, 2.0]));
        for n in [Vec3::X, Vec3::NEG_Y, Vec3::new(0.3, 0.5, -0.8)] {
            let c = evaluate(&even, n);
            assert!(c.distance(Vec3::new(0.5, 1.0, 2.0)) < 0.01, "{n}: {c}");
        }
        let above = project(&image(32, |d| if d.y > 0.0 { [1.0; 3] } else { [0.0; 3] }));
        let up = evaluate(&above, Vec3::Y).x;
        let down = evaluate(&above, Vec3::NEG_Y).x;
        let side = evaluate(&above, Vec3::X).x;
        // A surface facing up sees the bright half all round: about 1 (the second band's
        // ringing aside); facing down, about none; sideways, half.
        assert!(up > 0.85 && down < 0.15, "{up} {down}");
        assert!((side - 0.5).abs() < 0.05, "{side}");
        assert!((evaluate(&above, Vec3::NEG_X).x - side).abs() < 1e-4);
        // A red light on the +X side.
        let red = project(&image(32, |d| {
            if d.x > 0.5 { [4.0, 0.0, 0.0] } else { [0.0; 3] }
        }));
        let towards = evaluate(&red, Vec3::X);
        assert!(towards.x > 0.5 && towards.y.abs() < 1e-4, "{towards}");
        assert!(evaluate(&red, Vec3::NEG_X).x < towards.x * 0.1);
    }
}
