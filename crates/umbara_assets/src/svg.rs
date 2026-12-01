//! SVG images: shapes, drawn into pixels at whatever size they're wanted, so they're sharp
//! wherever they show. As textures they're drawn once at import (`IMPORT_SIDE` pixels on
//! their longer side, then as the import settings allow); the interface draws them again at
//! the size each image takes on screen. Text in them isn't drawn: it's turned into paths in
//! the drawing tool.

use std::sync::Arc;

use crate::ImageData;

/// Pixels on the longer side an SVG texture is drawn at when imported.
pub const IMPORT_SIDE: u32 = 1024;

/// The most pixels a side may be drawn at.
const MAX_SIDE: u32 = 4096;

/// A parsed SVG image, ready to draw at any size.
#[derive(Clone)]
pub struct Svg {
    tree: Arc<resvg::usvg::Tree>,
}

impl std::fmt::Debug for Svg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [w, h] = self.size();
        write!(f, "Svg({w}×{h})")
    }
}

impl Svg {
    pub fn parse(bytes: &[u8]) -> Result<Svg, String> {
        let tree = resvg::usvg::Tree::from_data(bytes, &resvg::usvg::Options::default())
            .map_err(|e| format!("not an SVG image: {e}"))?;
        Ok(Svg {
            tree: Arc::new(tree),
        })
    }

    /// Its own size (its units: pixels at 1:1).
    pub fn size(&self) -> [f32; 2] {
        let s = self.tree.size();
        [s.width(), s.height()]
    }

    /// Drawn into `width` × `height` pixels (stretched to them; at most 4096 a side).
    pub fn draw(&self, width: u32, height: u32) -> ImageData {
        let (w, h) = (width.clamp(1, MAX_SIDE), height.clamp(1, MAX_SIDE));
        let mut pixmap = match resvg::tiny_skia::Pixmap::new(w, h) {
            Some(p) => p,
            None => return blank(),
        };
        let [sw, sh] = self.size();
        let scale = resvg::tiny_skia::Transform::from_scale(
            w as f32 / sw.max(1e-3),
            h as f32 / sh.max(1e-3),
        );
        resvg::render(&self.tree, scale, &mut pixmap.as_mut());
        // Its pixels are premultiplied; images aren't.
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for p in pixmap.pixels() {
            let c = p.demultiply();
            rgba.extend_from_slice(&[c.red(), c.green(), c.blue(), c.alpha()]);
        }
        let img = image::RgbaImage::from_raw(w, h, rgba).map(image::DynamicImage::ImageRgba8);
        img.map_or_else(blank, crate::import::from_dynamic)
    }

    /// Drawn at its own proportions, `side` pixels on its longer side.
    pub fn draw_fit(&self, side: u32) -> ImageData {
        let [w, h] = self.size();
        let k = side as f32 / w.max(h).max(1e-3);
        self.draw(
            (w * k).round().max(1.0) as u32,
            (h * k).round().max(1.0) as u32,
        )
    }
}

fn blank() -> ImageData {
    crate::import::from_dynamic(image::DynamicImage::ImageRgba8(image::RgbaImage::new(1, 1)))
}

/// Whether `bytes` look like an SVG file (XML whose first element is `<svg`).
pub fn is_svg(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(2048)];
    let text = String::from_utf8_lossy(head);
    let text = text.trim_start_matches('\u{feff}').trim_start();
    (text.starts_with("<svg") || text.starts_with("<?xml") || text.starts_with("<!--"))
        && text.contains("<svg")
}

/// An SVG file as a texture: drawn at `IMPORT_SIDE` pixels on its longer side.
pub fn decode(bytes: &[u8]) -> Result<ImageData, String> {
    Ok(Svg::parse(bytes)?.draw_fit(IMPORT_SIDE))
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED_BAR: &str = r##"<?xml version="1.0"?>
<svg xmlns="http://www.w3.org/2000/svg" width="10" height="20" viewBox="0 0 10 20">
  <rect x="0" y="0" width="10" height="10" fill="#ff0000"/>
</svg>"##;

    /// An SVG draws at any size, sharp: its shapes where they are, the rest see-through.
    #[test]
    fn svg_images_draw_at_any_size() {
        assert!(is_svg(RED_BAR.as_bytes()));
        assert!(!is_svg(b"\x89PNG\r\n"));
        let Ok(svg) = Svg::parse(RED_BAR.as_bytes()) else {
            unreachable!("parses")
        };
        assert_eq!(svg.size(), [10.0, 20.0]);
        let img = svg.draw(40, 80);
        assert_eq!((img.width, img.height), (40, 80));
        let px = |x: u32, y: u32| {
            let i = ((y * img.width + x) * 4) as usize;
            [
                img.rgba[i],
                img.rgba[i + 1],
                img.rgba[i + 2],
                img.rgba[i + 3],
            ]
        };
        assert_eq!(px(20, 20), [255, 0, 0, 255], "the red half");
        assert_eq!(px(20, 60)[3], 0, "see-through below");
        // Its edge as sharp at this size as at any: one pixel, then the other.
        assert_eq!(px(20, 39), [255, 0, 0, 255]);
        assert_eq!(px(20, 40)[3], 0);
        // As a texture: its longer side at the import's size, its proportions kept.
        let Ok(tex) = decode(RED_BAR.as_bytes()) else {
            unreachable!("decodes")
        };
        assert_eq!((tex.width, tex.height), (IMPORT_SIDE / 2, IMPORT_SIDE));
        assert!(Svg::parse(b"<svg").is_err());
    }
}
