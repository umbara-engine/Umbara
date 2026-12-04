//! Colour-mapped TGA images (a palette and each pixel's index into it), raw or run-length
//! encoded: what the `image` crate's TGA reader doesn't take (character and vehicle packs
//! often save their albedos so). Palettes of 15, 16, 24 or 32 bits an entry, indices of 8 or
//! 16 bits; the image's corner of origin as its header says. Other TGAs go to `image`.

use image::{DynamicImage, RgbaImage};

/// Whether `bytes` are a colour-mapped TGA: type 1 (raw) or 9 (run-length encoded), with a
/// palette.
pub fn is_color_mapped(bytes: &[u8]) -> bool {
    bytes.len() >= 18 && bytes[1] == 1 && matches!(bytes[2], 1 | 9)
}

fn u16_at(b: &[u8], i: usize) -> usize {
    usize::from(b[i]) | (usize::from(b[i + 1]) << 8)
}

/// A colour-mapped TGA's image, as RGBA.
pub fn decode(bytes: &[u8]) -> Result<DynamicImage, String> {
    if !is_color_mapped(bytes) {
        return Err("not a colour-mapped TGA".to_owned());
    }
    let id_len = usize::from(bytes[0]);
    let rle = bytes[2] == 9;
    let first = u16_at(bytes, 3);
    let entries = u16_at(bytes, 5);
    let entry_bits = bytes[7];
    let width = u16_at(bytes, 12);
    let height = u16_at(bytes, 14);
    let index_bits = bytes[16];
    let descriptor = bytes[17];
    let alpha_bits = descriptor & 0x0f;
    let right_to_left = descriptor & 0x10 != 0;
    let top_down = descriptor & 0x20 != 0;
    if width == 0 || height == 0 {
        return Err("the image is empty".to_owned());
    }
    if !matches!(index_bits, 8 | 16) {
        return Err(format!("{index_bits}-bit palette indices aren't supported"));
    }
    let entry_bytes = match entry_bits {
        15 | 16 => 2,
        24 => 3,
        32 => 4,
        b => return Err(format!("{b}-bit palette entries aren't supported")),
    };
    // The palette, as RGBA.
    let start = 18 + id_len;
    let end = start + entries * entry_bytes;
    let raw = bytes
        .get(start..end)
        .ok_or("the file ends in its palette")?;
    let palette: Vec<[u8; 4]> = raw
        .chunks_exact(entry_bytes)
        .map(|e| match entry_bytes {
            2 => {
                let v = u16::from(e[0]) | (u16::from(e[1]) << 8);
                let five = |s: u16| (((v >> s) & 0x1f) * 255 / 31) as u8;
                let a = if entry_bits == 16 && alpha_bits > 0 && v & 0x8000 == 0 {
                    0
                } else {
                    255
                };
                [five(10), five(5), five(0), a]
            }
            3 => [e[2], e[1], e[0], 255],
            _ => [e[2], e[1], e[0], if alpha_bits > 0 { e[3] } else { 255 }],
        })
        .collect();
    // Each pixel's index, unpacked.
    let count = width * height;
    let step = usize::from(index_bits / 8);
    let data = &bytes[end.min(bytes.len())..];
    let index = |b: &[u8]| -> usize {
        if step == 1 {
            usize::from(b[0])
        } else {
            u16_at(b, 0)
        }
    };
    let mut indices = Vec::with_capacity(count);
    if rle {
        let mut at = 0;
        while indices.len() < count {
            let header = *data.get(at).ok_or("the file ends in its pixels")?;
            at += 1;
            let n = usize::from(header & 0x7f) + 1;
            if header & 0x80 != 0 {
                let v = data
                    .get(at..at + step)
                    .ok_or("the file ends in its pixels")?;
                at += step;
                indices.extend(std::iter::repeat_n(index(v), n));
            } else {
                for _ in 0..n {
                    let v = data
                        .get(at..at + step)
                        .ok_or("the file ends in its pixels")?;
                    at += step;
                    indices.push(index(v));
                }
            }
        }
        indices.truncate(count);
    } else {
        let raw = data
            .get(..count * step)
            .ok_or("the file ends in its pixels")?;
        indices.extend(raw.chunks_exact(step).map(index));
    }
    // Into rows from the top, left to right.
    let mut out = RgbaImage::new(width as u32, height as u32);
    for (i, &k) in indices.iter().enumerate() {
        let (x, y) = (i % width, i / width);
        let x = if right_to_left { width - 1 - x } else { x };
        let y = if top_down { y } else { height - 1 - y };
        let colour = k
            .checked_sub(first)
            .and_then(|k| palette.get(k))
            .copied()
            .unwrap_or([0, 0, 0, 255]);
        out.put_pixel(x as u32, y as u32, image::Rgba(colour));
    }
    Ok(DynamicImage::ImageRgba8(out))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A colour-mapped TGA of (width, height): `palette` entries of `entry_bits`, pixel `indices` (8-bit),
    /// run-length encoded or not, from the bottom left unless `top_down`.
    pub(crate) fn tga(
        (width, height): (u16, u16),
        entry_bits: u8,
        palette: &[Vec<u8>],
        indices: &[u8],
        rle: bool,
        top_down: bool,
        alpha_bits: u8,
    ) -> Vec<u8> {
        let mut b = vec![0u8, 1, if rle { 9 } else { 1 }];
        b.extend(0u16.to_le_bytes());
        b.extend((palette.len() as u16).to_le_bytes());
        b.push(entry_bits);
        b.extend([0, 0, 0, 0]);
        b.extend(width.to_le_bytes());
        b.extend(height.to_le_bytes());
        b.push(8);
        b.push(alpha_bits | if top_down { 0x20 } else { 0 });
        for e in palette {
            b.extend(e);
        }
        if rle {
            // Runs of equal indices as run packets, the rest one raw packet each.
            let mut i = 0;
            while i < indices.len() {
                let mut n = 1;
                while i + n < indices.len() && indices[i + n] == indices[i] && n < 128 {
                    n += 1;
                }
                if n > 1 {
                    b.push(0x80 | (n as u8 - 1));
                    b.push(indices[i]);
                } else {
                    b.push(0);
                    b.push(indices[i]);
                }
                i += n;
            }
        } else {
            b.extend(indices);
        }
        b
    }

    fn pixels(img: &DynamicImage) -> Vec<[u8; 4]> {
        img.to_rgba8().pixels().map(|p| p.0).collect()
    }

    #[test]
    fn palette_images_are_read_from_their_corner() {
        // 32-bit entries (BGRA): red half see-through, green, blue.
        let palette = vec![
            vec![0, 0, 255, 128],
            vec![0, 255, 0, 255],
            vec![255, 0, 0, 255],
        ];
        // Bottom row first (the default origin): [blue, green], then the top: [red, red].
        let bottom_up = tga((2, 2), 32, &palette, &[2, 1, 0, 0], false, false, 8);
        assert!(is_color_mapped(&bottom_up));
        let img = decode(&bottom_up).unwrap_or_default();
        assert_eq!(
            pixels(&img),
            [
                [255, 0, 0, 128],
                [255, 0, 0, 128],
                [0, 0, 255, 255],
                [0, 255, 0, 255]
            ]
        );
        // The same, run-length encoded and top-down: the rows as written.
        let rle = tga((2, 2), 32, &palette, &[0, 0, 2, 1], true, true, 8);
        assert_eq!(pixels(&decode(&rle).unwrap_or_default()), pixels(&img));
        // Without alpha bits, the palette's fourth byte isn't opacity.
        let opaque = tga((1, 1), 32, &[vec![10, 20, 30, 0]], &[0], false, true, 0);
        assert_eq!(
            pixels(&decode(&opaque).unwrap_or_default()),
            [[30, 20, 10, 255]]
        );
    }

    /// Imported as a texture is: a file on disk, and bytes told their extension.
    #[test]
    fn palette_tgas_import_as_textures() {
        let bytes = tga(
            (1, 2),
            24,
            &[vec![0, 0, 255], vec![255, 0, 0]],
            &[0, 1],
            true,
            false,
            0,
        );
        let dir = std::env::temp_dir().join(format!("umbara-tga-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("Albedo.tga");
        assert!(std::fs::write(&path, &bytes).is_ok());
        let img = crate::import::load_image(&path);
        assert!(
            img.as_ref().is_ok_and(|i| (i.width, i.height) == (1, 2)),
            "{:?}",
            img.err()
        );
        // Bottom-up: the first row written (red) is the bottom one.
        let rgba = img.map(|i| i.rgba).unwrap_or_default();
        assert_eq!(rgba, [0, 0, 255, 255, 255, 0, 0, 255]);
        let from_bytes = crate::pak::decode_image_as(&bytes, Some("TGA"));
        assert!(from_bytes.is_ok_and(|i| i.rgba == [0, 0, 255, 255, 255, 0, 0, 255]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn palettes_of_other_sizes_are_read() {
        // 24-bit (BGR).
        let img =
            decode(&tga((1, 1), 24, &[vec![1, 2, 3]], &[0], false, true, 0)).unwrap_or_default();
        assert_eq!(pixels(&img), [[3, 2, 1, 255]]);
        // 16-bit (ARRRRRGG GGGBBBBB, little-endian): pure red, its alpha bit clear.
        let red: u16 = 0x1f << 10;
        let img = decode(&tga(
            (1, 1),
            16,
            &[red.to_le_bytes().to_vec()],
            &[0],
            false,
            true,
            1,
        ))
        .unwrap_or_default();
        assert_eq!(pixels(&img), [[255, 0, 0, 0]]);
        // Truncated pixels: an error, not a panic.
        let mut cut = tga((4, 4), 24, &[vec![0, 0, 0]], &[0; 16], false, true, 0);
        cut.truncate(cut.len() - 3);
        assert!(decode(&cut).is_err());
        // Not colour-mapped: left to `image`.
        assert!(!is_color_mapped(&[
            0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 1, 0, 32, 8
        ]));
    }
}
