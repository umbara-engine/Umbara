//! Photoshop files (`.psd`, and `.psb` for large ones), read as a texture: the image saved in
//! them with every layer merged, which Photoshop writes when "Maximize Compatibility" is on
//! (its default). Layers themselves aren't read.
//!
//! RGB, grayscale, bitmap, indexed and CMYK documents at 1, 8, 16 or 32 bits a channel, raw or
//! run-length encoded; the merged transparency, when the document has one.

use image::DynamicImage;

/// Whether `bytes` are a Photoshop file.
pub fn is_psd(bytes: &[u8]) -> bool {
    bytes.starts_with(b"8BPS")
}

/// Reads big-endian numbers off a byte slice.
struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self.at.checked_add(n).filter(|&e| e <= self.bytes.len());
        let end = end.ok_or("the file ends too soon")?;
        let out = &self.bytes[self.at..end];
        self.at = end;
        Ok(out)
    }

    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, String> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }

    fn u32(&mut self) -> Result<u32, String> {
        let b = self.take(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn u64(&mut self) -> Result<u64, String> {
        let b = self.take(8)?;
        let mut a = [0; 8];
        a.copy_from_slice(b);
        Ok(u64::from_be_bytes(a))
    }

    /// A length: 4 bytes, or 8 in a large document's (`.psb`) longer sections.
    fn len(&mut self, long: bool) -> Result<usize, String> {
        let n = if long {
            self.u64()?
        } else {
            u64::from(self.u32()?)
        };
        usize::try_from(n).map_err(|_| "a section is too long".to_owned())
    }

    /// A section: its length, then that many bytes.
    fn section(&mut self, long: bool) -> Result<&'a [u8], String> {
        let n = self.len(long)?;
        self.take(n)
    }
}

/// Colour modes, as the header numbers them.
const BITMAP: u16 = 0;
const GRAYSCALE: u16 = 1;
const INDEXED: u16 = 2;
const RGB: u16 = 3;
const CMYK: u16 = 4;

/// The widest or tallest a large document (PSB) may be.
const MAX_SIDE: usize = 300_000;

/// The merged image of a Photoshop file.
pub fn decode(bytes: &[u8]) -> Result<DynamicImage, String> {
    let mut r = Reader { bytes, at: 0 };
    if r.take(4)? != b"8BPS" {
        return Err("not a Photoshop file".into());
    }
    let large = match r.u16()? {
        1 => false,
        2 => true,
        v => return Err(format!("Photoshop file version {v} isn't known")),
    };
    r.take(6)?;
    let channels = usize::from(r.u16()?);
    let height = r.u32()? as usize;
    let width = r.u32()? as usize;
    let depth = r.u16()?;
    let mode = r.u16()?;
    if width == 0 || height == 0 || channels == 0 {
        return Err("the image is empty".into());
    }
    // The largest either format allows (a large document's): bigger is a damaged header.
    if width > MAX_SIDE || height > MAX_SIDE {
        return Err(format!(
            "{width} x {height} is larger than Photoshop allows"
        ));
    }
    if !matches!(depth, 1 | 8 | 16 | 32) {
        return Err(format!("{depth} bits a channel isn't supported"));
    }
    let palette = r.section(false)?;
    let resources = r.section(false)?;
    if !has_merged_image(resources) {
        return Err(
            "saved without its merged image: save it again with \"Maximize \
                    Compatibility\" on (Photoshop's File Handling preferences)"
                .into(),
        );
    }
    let layers = r.section(large)?;
    let alpha = merged_alpha(layers, large);

    // The merged image: each channel in turn, a row at a time.
    let compression = r.u16()?;
    // Sizes worked out with their overflow caught (a 32-bit build's usize is small).
    let too_large = || "the image is too large to read".to_owned();
    let row_bytes = width
        .checked_mul(usize::from(depth))
        .ok_or_else(too_large)?
        .div_ceil(8);
    let plane_bytes = row_bytes.checked_mul(height).ok_or_else(too_large)?;
    let rows = channels.checked_mul(height).ok_or_else(too_large)?;
    width
        .checked_mul(height)
        .and_then(|n| n.checked_mul(16))
        .ok_or_else(too_large)?;
    // Room set aside no larger than the file could fill: a header can claim anything.
    let room = |n: usize| n.min(bytes.len().saturating_mul(4));
    let planes: Vec<Vec<u8>> = match compression {
        0 => (0..channels)
            .map(|_| r.take(plane_bytes).map(<[u8]>::to_vec))
            .collect::<Result<_, _>>()?,
        1 => {
            let mut counts = Vec::with_capacity(room(rows));
            for _ in 0..rows {
                counts.push(if large {
                    r.u32()? as usize
                } else {
                    usize::from(r.u16()?)
                });
            }
            let mut planes = Vec::with_capacity(channels);
            for c in 0..channels {
                let mut plane = Vec::with_capacity(room(plane_bytes));
                for y in 0..height {
                    unpack_bits(r.take(counts[c * height + y])?, row_bytes, &mut plane)?;
                }
                planes.push(plane);
            }
            planes
        }
        2 | 3 => return Err("its merged image is ZIP-compressed, which isn't supported".into()),
        c => return Err(format!("compression {c} isn't known")),
    };

    // Each channel's value at a pixel, from 0 to 1.
    let value = |c: usize, i: usize| -> f32 {
        let p = &planes[c];
        match depth {
            1 => {
                let (x, y) = (i % width, i / width);
                let byte = p[y * row_bytes + x / 8];
                // A set bit is black.
                if byte & (0x80 >> (x % 8)) != 0 {
                    0.0
                } else {
                    1.0
                }
            }
            8 => f32::from(p[i]) / 255.0,
            16 => f32::from(u16::from_be_bytes([p[2 * i], p[2 * i + 1]])) / 65535.0,
            _ => f32::from_be_bytes([p[4 * i], p[4 * i + 1], p[4 * i + 2], p[4 * i + 3]]),
        }
    };
    let needs = |n: usize| {
        if channels < n {
            Err(format!(
                "{channels} channels are too few for its colour mode"
            ))
        } else {
            Ok(())
        }
    };
    // The colour channels, and where the merged transparency is, if it has one.
    let (colour, alpha_at): (usize, usize) = match mode {
        BITMAP | GRAYSCALE | INDEXED => (1, 1),
        RGB => (3, 3),
        CMYK => (4, 4),
        m => {
            return Err(format!(
                "its colour mode ({}) isn't supported: save it as RGB",
                match m {
                    7 => "multichannel",
                    8 => "duotone",
                    9 => "Lab",
                    _ => "unknown",
                }
            ));
        }
    };
    needs(colour)?;
    let alpha = (alpha && channels > alpha_at).then_some(alpha_at);
    let pixel = |i: usize| -> [f32; 4] {
        let a = alpha.map_or(1.0, |c| value(c, i));
        match mode {
            RGB => [value(0, i), value(1, i), value(2, i), a],
            CMYK => {
                // Stored as 1 minus the ink.
                let k = value(3, i);
                [value(0, i) * k, value(1, i) * k, value(2, i) * k, a]
            }
            INDEXED => {
                let n = planes[0][i] as usize;
                let at = |c: usize| {
                    palette
                        .get(c * 256 + n)
                        .map_or(0.0, |&v| f32::from(v) / 255.0)
                };
                [at(0), at(1), at(2), a]
            }
            _ => {
                let g = value(0, i);
                [g, g, g, a]
            }
        }
    };
    let (w, h) = (width as u32, height as u32);
    let count = width * height;
    Ok(match depth {
        32 => {
            let mut out = Vec::with_capacity(count * 4);
            for i in 0..count {
                out.extend(pixel(i));
            }
            DynamicImage::ImageRgba32F(
                image::Rgba32FImage::from_raw(w, h, out).ok_or("the image's size is wrong")?,
            )
        }
        16 => {
            let mut out = Vec::with_capacity(count * 4);
            for i in 0..count {
                out.extend(pixel(i).map(|v| (v.clamp(0.0, 1.0) * 65535.0).round() as u16));
            }
            DynamicImage::ImageRgba16(
                image::ImageBuffer::from_raw(w, h, out).ok_or("the image's size is wrong")?,
            )
        }
        _ => {
            let mut out = Vec::with_capacity(count * 4);
            for i in 0..count {
                out.extend(pixel(i).map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8));
            }
            DynamicImage::ImageRgba8(
                image::RgbaImage::from_raw(w, h, out).ok_or("the image's size is wrong")?,
            )
        }
    })
}

/// Whether the file holds a real merged image: its version resource (1057) says so. Without
/// one, it's assumed to.
fn has_merged_image(resources: &[u8]) -> bool {
    let mut r = Reader {
        bytes: resources,
        at: 0,
    };
    while r.at + 12 <= resources.len() {
        let Ok(sig) = r.take(4) else { break };
        if sig != b"8BIM" {
            break;
        }
        let (Ok(id), Ok(name_len)) = (r.u16(), r.u8()) else {
            break;
        };
        // The name: a length and its bytes, padded to an even count.
        let pad = (usize::from(name_len) + 1) % 2;
        if r.take(usize::from(name_len) + pad).is_err() {
            break;
        }
        let Ok(data) = r.section(false) else { break };
        if data.len() % 2 == 1 {
            let _ = r.take(1);
        }
        if id == 1057 {
            // A version, then whether it has real merged data.
            return data.get(4).is_none_or(|&b| b != 0);
        }
    }
    true
}

/// Whether the merged image's first extra channel is its transparency: so when the layer
/// count (in the layer section, or for 16- and 32-bit documents in its `Lr16`/`Lr32` block)
/// is negative.
fn merged_alpha(section: &[u8], large: bool) -> bool {
    let negative = |count: &[u8]| count.len() >= 2 && i16::from_be_bytes([count[0], count[1]]) < 0;
    let mut r = Reader {
        bytes: section,
        at: 0,
    };
    let Ok(layers) = r.section(large) else {
        return false;
    };
    if !layers.is_empty() {
        return negative(layers);
    }
    // The global layer mask, then tagged blocks.
    if r.section(false).is_err() {
        return false;
    }
    while r.at + 12 <= section.len() {
        let (Ok(sig), Ok(key)) = (r.take(4), r.take(4)) else {
            break;
        };
        if sig != b"8BIM" && sig != b"8B64" {
            break;
        }
        // Some blocks' lengths are 8 bytes in large documents.
        let long = large
            && matches!(
                key,
                b"LMsk"
                    | b"Lr16"
                    | b"Lr32"
                    | b"Layr"
                    | b"Mt16"
                    | b"Mt32"
                    | b"Mtrn"
                    | b"Alph"
                    | b"FMsk"
                    | b"lnk2"
                    | b"FEid"
                    | b"FXid"
                    | b"PxSD"
            );
        let Ok(data) = r.section(long) else { break };
        if matches!(key, b"Lr16" | b"Lr32" | b"Layr") {
            return negative(data);
        }
        // Blocks are padded to 4 bytes.
        let pad = (4 - data.len() % 4) % 4;
        if r.take(pad).is_err() {
            break;
        }
    }
    false
}

/// One row of PackBits run-length data, `len` bytes once unpacked, onto `out`.
fn unpack_bits(mut data: &[u8], len: usize, out: &mut Vec<u8>) -> Result<(), String> {
    let start = out.len();
    while out.len() - start < len {
        let (&n, rest) = data.split_first().ok_or("a row ends too soon")?;
        data = rest;
        let n = n as i8;
        if n >= 0 {
            // n + 1 bytes as they are.
            let k = n as usize + 1;
            let (bytes, rest) = data.split_at_checked(k).ok_or("a row ends too soon")?;
            out.extend_from_slice(bytes);
            data = rest;
        } else if n != -128 {
            // The next byte, 1 - n times.
            let (&b, rest) = data.split_first().ok_or("a row ends too soon")?;
            out.extend(std::iter::repeat_n(b, (1 - n as isize) as usize));
            data = rest;
        }
    }
    out.truncate(start + len);
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A Photoshop file: `planes` (each channel's bytes, rows in turn), raw or run-length
    /// encoded; `layers` is the layer count written (negative: the first extra channel is the
    /// merged transparency); `merged`: whether its version resource says it has the merged
    /// image.
    pub fn psd(
        size: [u32; 2],
        depth: u16,
        mode: u16,
        planes: &[Vec<u8>],
        rle: bool,
        layers: i16,
        merged: bool,
    ) -> Vec<u8> {
        let mut f = Vec::new();
        f.extend(b"8BPS");
        f.extend(1u16.to_be_bytes());
        f.extend([0; 6]);
        f.extend((planes.len() as u16).to_be_bytes());
        f.extend(size[1].to_be_bytes());
        f.extend(size[0].to_be_bytes());
        f.extend(depth.to_be_bytes());
        f.extend(mode.to_be_bytes());
        f.extend(0u32.to_be_bytes());
        // Resources: the version (1057).
        let mut res = Vec::new();
        res.extend(b"8BIM");
        res.extend(1057u16.to_be_bytes());
        res.extend([0, 0]);
        let data = [0, 0, 0, 1, u8::from(merged), 0];
        res.extend((data.len() as u32).to_be_bytes());
        res.extend(data);
        f.extend((res.len() as u32).to_be_bytes());
        f.extend(res);
        // Layers: just the count.
        let info = layers.to_be_bytes();
        let mut section = Vec::new();
        section.extend((info.len() as u32).to_be_bytes());
        section.extend(info);
        section.extend(0u32.to_be_bytes());
        f.extend((section.len() as u32).to_be_bytes());
        f.extend(section);
        let row = (size[0] as usize * usize::from(depth)).div_ceil(8);
        if rle {
            f.extend(1u16.to_be_bytes());
            let rows: Vec<Vec<u8>> = planes
                .iter()
                .flat_map(|p| p.chunks(row).map(pack_bits))
                .collect();
            for r in &rows {
                f.extend((r.len() as u16).to_be_bytes());
            }
            for r in rows {
                f.extend(r);
            }
        } else {
            f.extend(0u16.to_be_bytes());
            for p in planes {
                f.extend(p);
            }
        }
        f
    }

    /// PackBits: runs of a repeated byte, the rest as they are.
    fn pack_bits(row: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < row.len() {
            let run = row[i..]
                .iter()
                .take(128)
                .take_while(|&&b| b == row[i])
                .count();
            if run >= 3 {
                out.push((1 - run as i32) as i8 as u8);
                out.push(row[i]);
                i += run;
            } else {
                let n = (row.len() - i).min(128).min(2.max(run));
                out.push((n - 1) as u8);
                out.extend(&row[i..i + n]);
                i += n;
            }
        }
        out
    }

    fn rgba8(img: &DynamicImage) -> Vec<u8> {
        img.to_rgba8().into_raw()
    }

    /// A damaged header claiming a huge image: an error, not a crash (sizes that overflow,
    /// or room set aside for data the file can't hold).
    #[test]
    fn huge_claimed_sizes_are_errors() {
        for (size, rle) in [
            ([u32::MAX, u32::MAX], false),
            ([300_000, 300_000], false),
            ([300_000, 300_000], true),
        ] {
            let mut f = psd(
                size,
                32,
                RGB,
                &[vec![0; 8], vec![0; 8], vec![0; 8]],
                false,
                0,
                true,
            );
            if rle {
                // Run-length encoded, every row's count said, the rows themselves missing.
                let at = f.len() - 24 - 2;
                f.truncate(at);
                f.extend(1u16.to_be_bytes());
                f.extend(std::iter::repeat_n([0u8, 2], 3 * size[1] as usize).flatten());
            }
            assert!(decode(&f).is_err(), "{size:?}");
        }
    }

    #[test]
    fn rgb_files_read_with_their_transparency() {
        // 3 x 2: red, green, blue / white, black, grey; the last pixel half see-through.
        let r = vec![255, 0, 0, 255, 0, 128];
        let g = vec![0, 255, 0, 255, 0, 128];
        let b = vec![0, 0, 255, 255, 0, 128];
        let a = vec![255, 255, 255, 255, 255, 128];
        for rle in [false, true] {
            let file = psd(
                [3, 2],
                8,
                RGB,
                &[r.clone(), g.clone(), b.clone(), a.clone()],
                rle,
                -1,
                true,
            );
            assert!(is_psd(&file));
            let img = decode(&file);
            assert!(img.is_ok(), "{img:?}");
            let Ok(img) = img else { return };
            assert_eq!((img.width(), img.height()), (3, 2));
            let px = rgba8(&img);
            assert_eq!(&px[0..4], &[255, 0, 0, 255], "red");
            assert_eq!(&px[8..12], &[0, 0, 255, 255], "blue");
            assert_eq!(&px[20..24], &[128, 128, 128, 128], "half see-through");
        }
        // A positive layer count: the extra channel is someone's mask, not transparency.
        let Ok(img) = decode(&psd([3, 2], 8, RGB, &[r, g, b, a], false, 2, true)) else {
            unreachable!()
        };
        assert_eq!(rgba8(&img)[23], 255);
    }

    #[test]
    fn long_runs_and_every_mode_read() {
        // A 200-pixel row (runs longer than PackBits' 128), grayscale.
        let row: Vec<u8> = (0..200u32)
            .map(|x| if x < 150 { 40 } else { x as u8 })
            .collect();
        let Ok(img) = decode(&psd([200, 1], 8, GRAYSCALE, &[row], true, 0, true)) else {
            unreachable!()
        };
        let px = rgba8(&img);
        assert_eq!(&px[0..4], &[40, 40, 40, 255]);
        assert_eq!(px[199 * 4], 199);

        // 16 bits: big-endian.
        let wide = |v: u16| v.to_be_bytes().to_vec();
        let planes = [wide(65535), wide(0), wide(32768)];
        let Ok(img) = decode(&psd([1, 1], 16, RGB, &planes, false, 0, true)) else {
            unreachable!()
        };
        assert_eq!(&rgba8(&img)[0..3], &[255, 0, 128]);

        // Bitmap: a set bit is black.
        let Ok(img) = decode(&psd(
            [8, 1],
            1,
            BITMAP,
            &[vec![0b1000_0000]],
            false,
            0,
            true,
        )) else {
            unreachable!()
        };
        assert_eq!(&rgba8(&img)[0..8], &[0, 0, 0, 255, 255, 255, 255, 255]);

        // CMYK: no ink is white, all the black ink black.
        let planes = [vec![255, 255], vec![255, 255], vec![255, 255], vec![255, 0]];
        let Ok(img) = decode(&psd([2, 1], 8, CMYK, &planes, false, 0, true)) else {
            unreachable!()
        };
        assert_eq!(rgba8(&img), [255, 255, 255, 255, 0, 0, 0, 255]);
    }

    #[test]
    fn files_without_a_merged_image_say_how_to_fix_it() {
        let file = psd(
            [1, 1],
            8,
            RGB,
            &[vec![1], vec![2], vec![3]],
            false,
            0,
            false,
        );
        assert!(decode(&file).is_err_and(|e| e.contains("Maximize Compatibility")));
        // Cut short: an error, not a panic.
        let full = psd(
            [4, 4],
            8,
            RGB,
            &[vec![9; 16], vec![9; 16], vec![9; 16]],
            true,
            0,
            true,
        );
        for n in [0, 10, 30, full.len() - 1] {
            assert!(decode(&full[..n]).is_err(), "{n} bytes");
        }
        assert!(!is_psd(b"\x89PNG"));
    }
}
