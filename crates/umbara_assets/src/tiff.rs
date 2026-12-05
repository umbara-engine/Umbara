//! TIFF images' fourth channel: image editors often write RGBA with its extra sample's
//! meaning left "unspecified" (`ExtraSamples` 0), which the decoder then drops. Engines read
//! it as alpha (a cutout window's tracery, a leaf's outline), so it's told it is.

/// `ExtraSamples`: what the samples past the colour ones are.
const EXTRA_SAMPLES: u16 = 338;
/// A TIFF value's type: 16-bit unsigned.
const SHORT: u16 = 3;
/// `ExtraSamples` values: unspecified, and alpha not premultiplied.
const UNSPECIFIED: u16 = 0;
const UNASSOCIATED_ALPHA: u16 = 2;

/// A TIFF whose one extra sample is unspecified: a copy of it saying the sample's alpha.
/// `None` for anything else (no TIFF, no extra sample, one already said, several).
pub(crate) fn extra_sample_as_alpha(bytes: &[u8]) -> Option<Vec<u8>> {
    let (at, big) = unspecified_extra_sample(bytes)?;
    let value = if big {
        UNASSOCIATED_ALPHA.to_be_bytes()
    } else {
        UNASSOCIATED_ALPHA.to_le_bytes()
    };
    let mut out = bytes.to_vec();
    out.get_mut(at..at + 2)?.copy_from_slice(&value);
    Some(out)
}

/// Where the first image's `ExtraSamples` value is, if it's a single unspecified one held in
/// its entry, and whether the file is big-endian.
fn unspecified_extra_sample(bytes: &[u8]) -> Option<(usize, bool)> {
    let big = match bytes.get(0..4)? {
        b"II*\0" => false,
        b"MM\0*" => true,
        _ => return None,
    };
    let u16_at = |i: usize| -> Option<u16> {
        let b: [u8; 2] = bytes.get(i..i.checked_add(2)?)?.try_into().ok()?;
        Some(if big {
            u16::from_be_bytes(b)
        } else {
            u16::from_le_bytes(b)
        })
    };
    let u32_at = |i: usize| -> Option<u32> {
        let b: [u8; 4] = bytes.get(i..i.checked_add(4)?)?.try_into().ok()?;
        Some(if big {
            u32::from_be_bytes(b)
        } else {
            u32::from_le_bytes(b)
        })
    };
    let ifd = usize::try_from(u32_at(4)?).ok()?;
    for k in 0..usize::from(u16_at(ifd)?) {
        // Entries of 12 bytes: tag, type, count, then the value itself when it fits in 4.
        let entry = ifd.checked_add(2 + 12 * k)?;
        if u16_at(entry)? != EXTRA_SAMPLES {
            continue;
        }
        let one_short = u16_at(entry + 2)? == SHORT && u32_at(entry + 4)? == 1;
        return (one_short && u16_at(entry + 8)? == UNSPECIFIED).then_some((entry + 8, big));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An uncompressed RGBA TIFF of `pixels` (one row), its fourth sample's meaning
    /// `extra` (`None`: no `ExtraSamples` tag), little- or big-endian.
    fn rgba_tiff(pixels: &[[u8; 4]], extra: Option<u16>, big: bool) -> Vec<u8> {
        let w = u16::try_from(pixels.len()).unwrap_or(u16::MAX);
        let mut entries: Vec<(u16, u16, u32, u32)> = vec![
            (256, SHORT, 1, u32::from(w)),
            (257, SHORT, 1, 1),
            (258, SHORT, 4, 0), // bits per sample: at `bits`
            (259, SHORT, 1, 1),
            (262, SHORT, 1, 2),
            (273, 4, 1, 0), // the strip: at `data`
            (277, SHORT, 1, 4),
            (278, SHORT, 1, 1),
            (279, 4, 1, u32::from(w) * 4),
        ];
        if let Some(e) = extra {
            entries.push((EXTRA_SAMPLES, SHORT, 1, u32::from(e)));
        }
        let ifd_len = 2 + 12 * entries.len() + 4;
        let bits = 8 + ifd_len;
        let data = bits + 8;
        let u16b = |v: u16| {
            if big {
                v.to_be_bytes()
            } else {
                v.to_le_bytes()
            }
        };
        let u32b = |v: u32| {
            if big {
                v.to_be_bytes()
            } else {
                v.to_le_bytes()
            }
        };
        let mut out = Vec::new();
        out.extend_from_slice(if big { b"MM\0*" } else { b"II*\0" });
        out.extend_from_slice(&u32b(8));
        out.extend_from_slice(&u16b(u16::try_from(entries.len()).unwrap_or(0)));
        for (tag, ty, count, value) in entries {
            let value = match tag {
                258 => u32::try_from(bits).unwrap_or(0),
                273 => u32::try_from(data).unwrap_or(0),
                _ => value,
            };
            out.extend_from_slice(&u16b(tag));
            out.extend_from_slice(&u16b(ty));
            out.extend_from_slice(&u32b(count));
            if ty == SHORT && count == 1 {
                // A short sits in the value's first two bytes.
                out.extend_from_slice(&u16b(u16::try_from(value).unwrap_or(0)));
                out.extend_from_slice(&[0, 0]);
            } else {
                out.extend_from_slice(&u32b(value));
            }
        }
        out.extend_from_slice(&u32b(0));
        for _ in 0..4 {
            out.extend_from_slice(&u16b(8));
        }
        for p in pixels {
            out.extend_from_slice(p);
        }
        out
    }

    const PIXELS: [[u8; 4]; 3] = [[200, 10, 10, 0], [10, 200, 10, 128], [10, 10, 200, 255]];

    /// A TIFF's fourth channel, its meaning left unspecified, reads as alpha (the decoder
    /// alone drops it), in either byte order, from a project's file or a package; one
    /// already alpha stays as it was.
    #[test]
    fn an_unspecified_fourth_channel_is_alpha() {
        let dir = std::env::temp_dir().join(format!("umbara-tiff-{}", std::process::id()));
        assert!(std::fs::create_dir_all(&dir).is_ok());
        for big in [false, true] {
            let tiff = rgba_tiff(&PIXELS, Some(UNSPECIFIED), big);
            let plain = image::load_from_memory(&tiff).map(|i| i.color().has_alpha());
            assert!(matches!(plain, Ok(false)), "{plain:?}");
            let file = dir.join(format!("mask{big}.tif"));
            assert!(std::fs::write(&file, &tiff).is_ok());
            for img in [
                crate::pak::decode_image_as(&tiff, Some("tif")),
                crate::import::load_image(&file),
            ] {
                let alphas: Vec<u8> = img
                    .iter()
                    .flat_map(|i| i.rgba.chunks(4).filter_map(|p| p.get(3).copied()))
                    .collect();
                assert_eq!(alphas, vec![0, 128, 255], "big-endian {big}");
                let colour = img.iter().flat_map(|i| i.rgba.get(4..7)).flatten().copied();
                assert_eq!(colour.collect::<Vec<_>>(), vec![10, 200, 10]);
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
        for extra in [None, Some(UNASSOCIATED_ALPHA)] {
            assert!(extra_sample_as_alpha(&rgba_tiff(&PIXELS, extra, false)).is_none());
        }
        assert!(extra_sample_as_alpha(b"\x89PNG\r\n\x1a\n").is_none());
        assert!(extra_sample_as_alpha(b"II*\0\xff\xff\xff\xff").is_none());
    }
}
