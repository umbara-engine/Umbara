//! Colour lookup tables (LUTs): a cube of colours, what each colour in becomes. Kept as an
//! image `size²` wide and `size` tall: slice by slice along blue, red along each slice's width
//! and green down its height. `.cube` files (what grading tools export) are read into that
//! form, high dynamic range; an image laid out so (a "strip") works too.

use crate::mesh::ImageData;

/// The largest LUT read (a side): 65 is the most grading tools export.
pub const MOST: u32 = 128;

/// A `.cube` file's LUT, as a strip of high dynamic range: its 3D table (`LUT_3D_SIZE`), red
/// changing fastest, with values from its domain (`DOMAIN_MIN`, `DOMAIN_MAX`: 0 to 1 only).
pub fn parse_cube(text: &str) -> Result<ImageData, String> {
    let mut size = 0usize;
    let mut values: Vec<f32> = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut words = line.split_whitespace();
        let Some(first) = words.next() else {
            continue;
        };
        let at = || format!("line {}", n + 1);
        match first {
            "TITLE" => {}
            "LUT_1D_SIZE" => return Err("a 1D LUT: only 3D ones are read".to_owned()),
            "LUT_3D_SIZE" => {
                size = words
                    .next()
                    .and_then(|w| w.parse().ok())
                    .filter(|&s: &usize| (2..=MOST as usize).contains(&s))
                    .ok_or_else(|| format!("{}: a size from 2 to {MOST}", at()))?;
            }
            "DOMAIN_MIN" | "DOMAIN_MAX" => {
                let want = if first == "DOMAIN_MIN" { 0.0 } else { 1.0 };
                let v: Vec<f32> = words.filter_map(|w| w.parse().ok()).collect();
                if v.len() != 3 || v.iter().any(|&x| (x - want).abs() > 1e-6) {
                    return Err(format!("{}: only a domain from 0 to 1 is read", at()));
                }
            }
            _ if first.starts_with(|c: char| c.is_ascii_digit() || c == '-' || c == '.') => {
                let rgb: Vec<f32> = std::iter::once(first)
                    .chain(words)
                    .map(|w| w.parse::<f32>())
                    .collect::<Result<_, _>>()
                    .map_err(|_| format!("{}: not three numbers", at()))?;
                if rgb.len() != 3 {
                    return Err(format!("{}: not three numbers", at()));
                }
                values.extend(rgb);
            }
            // Other keywords (some tools write their own): not needed.
            _ => {}
        }
    }
    if size == 0 {
        return Err("no LUT_3D_SIZE".to_owned());
    }
    if values.len() != size * size * size * 3 {
        return Err(format!(
            "{} colours where a {size}³ LUT has {}",
            values.len() / 3,
            size * size * size
        ));
    }
    let width = size * size;
    let mut rgba = vec![1.0f32; width * size * 4];
    for b in 0..size {
        for g in 0..size {
            for r in 0..size {
                let from = (r + g * size + b * size * size) * 3;
                let to = (g * width + b * size + r) * 4;
                rgba[to..to + 3].copy_from_slice(&values[from..from + 3]);
            }
        }
    }
    Ok(ImageData::from_hdr(width as u32, size as u32, &rgba))
}

/// A LUT image's side: `size` when it's `size²` wide and `size` tall (2 to [`MOST`]).
pub fn side(width: u32, height: u32) -> Option<u32> {
    (2..=MOST)
        .contains(&height)
        .then_some(height)
        .filter(|&s| width == s * s)
}

/// A LUT that changes nothing, as an 8-bit strip: what a grading tool or an image editor
/// starts from (grade a screenshot with it beside, then grade the strip the same way).
pub fn neutral(size: u32) -> ImageData {
    let size = size.clamp(2, MOST);
    let width = size * size;
    let v = |i: u32| ((i as f32 / (size - 1) as f32) * 255.0).round() as u8;
    let mut rgba = Vec::with_capacity((width * size * 4) as usize);
    for g in 0..size {
        for x in 0..width {
            let (b, r) = (x / size, x % size);
            rgba.extend_from_slice(&[v(r), v(g), v(b), 255]);
        }
    }
    ImageData {
        width,
        height: size,
        rgba,
        ..Default::default()
    }
}

/// A LUT strip's colour `(r, g, b)` (each `0..size`), from 0 to 1: of an HDR strip, its half
/// floats; of an 8-bit one, its bytes as they are (no sRGB decoding: a LUT holds numbers).
pub fn at(img: &ImageData, size: u32, r: u32, g: u32, b: u32) -> [f32; 3] {
    let i = ((g * size * size + b * size + r) * 4) as usize;
    if !img.hdr.is_empty() {
        let h = |k: usize| half::f16::from_bits(img.hdr.get(i + k).copied().unwrap_or(0)).to_f32();
        [h(0), h(1), h(2)]
    } else {
        let c = |k: usize| f32::from(img.rgba.get(i + k).copied().unwrap_or(0)) / 255.0;
        [c(0), c(1), c(2)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `.cube` file's colours land in the strip by red, green and blue (red fastest in the
    /// file); its header's keywords are read, others skipped.
    #[test]
    fn cube_files_read_into_strips() {
        let mut text =
            String::from("TITLE \"test\"\n# a comment\nLUT_3D_SIZE 2\nDOMAIN_MIN 0 0 0\n");
        text.push_str("DOMAIN_MAX 1 1 1\nLUT_3D_INPUT_RANGE 0 1\n\n");
        for b in 0..2 {
            for g in 0..2 {
                for r in 0..2 {
                    // Each colour says where it was: r, g, b as 0.25 or 0.75.
                    let f = |i: i32| 0.25 + 0.5 * i as f32;
                    text.push_str(&format!("{} {} {}\n", f(r), f(g), f(b)));
                }
            }
        }
        let Ok(img) = parse_cube(&text) else {
            unreachable!("read")
        };
        assert_eq!((img.width, img.height), (4, 2));
        assert!(img.is_hdr());
        assert_eq!(side(img.width, img.height), Some(2));
        for b in 0..2 {
            for g in 0..2 {
                for r in 0..2 {
                    let f = |i: u32| 0.25 + 0.5 * i as f32;
                    assert_eq!(at(&img, 2, r, g, b), [f(r), f(g), f(b)], "{r} {g} {b}");
                }
            }
        }
    }

    /// What can't be read says why: 1D tables, other domains, missing or extra colours.
    #[test]
    fn cube_files_that_cant_be_read_say_why() {
        let err = |text: &str| parse_cube(text).err().unwrap_or_default();
        assert!(err("LUT_1D_SIZE 4\n").contains("1D"));
        assert!(err("0 0 0\n").contains("LUT_3D_SIZE"));
        let e = err("LUT_3D_SIZE 2\nDOMAIN_MAX 2 2 2\n");
        assert!(e.contains("domain"), "{e}");
        let e = err("LUT_3D_SIZE 2\n0 0 0\n");
        assert!(e.contains("1 colours"), "{e}");
        assert!(parse_cube("LUT_3D_SIZE 2\n0 zero 0\n").is_err());
        assert!(parse_cube("LUT_3D_SIZE 1\n").is_err());
    }

    /// The neutral strip gives back each colour as it is; only `size²` × `size` images are
    /// LUTs.
    #[test]
    fn neutral_luts_change_nothing() {
        let img = neutral(4);
        assert_eq!((img.width, img.height), (16, 4));
        for (r, g, b) in [(0, 0, 0), (3, 3, 3), (1, 2, 3), (3, 0, 2)] {
            let want = [r as f32 / 3.0, g as f32 / 3.0, b as f32 / 3.0];
            let got = at(&img, 4, r, g, b);
            for k in 0..3 {
                assert!((got[k] - want[k]).abs() < 0.003, "{got:?} {want:?}");
            }
        }
        assert_eq!(side(1024, 32), Some(32));
        assert_eq!(side(1024, 33), None);
        assert_eq!(side(256, 256), None);
    }
}
