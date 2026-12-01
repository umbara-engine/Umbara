//! The glyph atlas: every glyph text has drawn, as a distance field ([`super::msdf`]) in one
//! texture, made the first time it's wanted. Full, it starts again empty (what's still in
//! use is made again).

use std::collections::HashMap;

use super::fonts::{FaceId, Fonts};
use super::msdf;

/// The atlas' side (texels).
pub const SIZE: u32 = 2048;
/// Texels a glyph's em takes.
pub const EM: f32 = 48.0;
/// How far the field reaches out and in (texels): shadows, glows and outlines up to this
/// far from the outline (a quarter em).
pub const RANGE: f32 = 12.0;

/// Where a glyph is in the atlas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Entry {
    /// Its texels: x, y, width, height.
    pub texels: [u32; 4],
    /// What those cover around the pen position (ems): left, top (up from the baseline),
    /// right, bottom.
    pub plane: [f32; 4],
}

pub struct Atlas {
    pub pixels: Vec<u8>,
    /// Goes up whenever pixels change, and the rows changed since it last went to the GPU.
    pub version: u64,
    /// The rows each version changed (the latest few).
    changes: Vec<(u64, u32, u32)>,
    glyphs: HashMap<(FaceId, u16), Option<Entry>>,
    /// The shelf being filled: its top, height, and how far along.
    shelf: (u32, u32, u32),
}

impl Default for Atlas {
    fn default() -> Self {
        Atlas {
            pixels: vec![0; (SIZE * SIZE * 4) as usize],
            version: 1,
            changes: Vec::new(),
            glyphs: HashMap::new(),
            shelf: (0, 0, 0),
        }
    }
}

impl Atlas {
    fn changed(&mut self, y0: u32, y1: u32) {
        self.version += 1;
        self.changes.push((self.version, y0, y1));
        if self.changes.len() > 512 {
            self.changes.drain(..256);
        }
    }

    /// The rows changed after `version` (all of them if it's older than what's listed).
    pub fn changes_since(&self, version: u64) -> Vec<(u32, u32)> {
        match self.changes.first() {
            Some((oldest, ..)) if *oldest <= version + 1 => self
                .changes
                .iter()
                .filter(|c| c.0 > version)
                .map(|c| (c.1, c.2))
                .collect(),
            _ if version >= self.version => Vec::new(),
            _ => vec![(0, SIZE)],
        }
    }

    /// Room for `w` × `h` texels: x, y.
    fn place(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        let (top, height, x) = self.shelf;
        if x + w <= SIZE
            && h <= height.max(h)
            && top + h <= SIZE
            && (height == 0 || h <= height + 8)
        {
            self.shelf = (top, height.max(h), x + w);
            return Some((x, top));
        }
        let next = top + height;
        if next + h > SIZE || w > SIZE {
            return None;
        }
        self.shelf = (next, h, w);
        Some((0, next))
    }

    /// Glyph `glyph` of `face`: made if it wasn't (none: it draws nothing, a space).
    pub fn glyph(&mut self, fonts: &Fonts, face: FaceId, glyph: u16) -> Option<Entry> {
        if let Some(e) = self.glyphs.get(&(face, glyph)) {
            return *e;
        }
        let entry = self.make(fonts, face, glyph);
        if entry.is_none() && self.glyphs.len() > 32 && self.full_after(fonts, face, glyph) {
            // Full: started again.
            return self.glyphs.get(&(face, glyph)).copied().flatten();
        }
        self.glyphs.insert((face, glyph), entry);
        entry
    }

    /// Whether, emptied, there's room for it now (made then).
    fn full_after(&mut self, fonts: &Fonts, face: FaceId, glyph: u16) -> bool {
        let Some(f) = fonts.face(face) else {
            return false;
        };
        let Some(ttf) = f.ttf() else {
            return false;
        };
        if msdf::outline(&ttf, glyph).is_none() {
            return false;
        }
        self.glyphs.clear();
        self.shelf = (0, 0, 0);
        self.pixels.fill(0);
        self.changed(0, SIZE);
        let e = self.make(fonts, face, glyph);
        self.glyphs.insert((face, glyph), e);
        e.is_some()
    }

    fn make(&mut self, fonts: &Fonts, face: FaceId, glyph: u16) -> Option<Entry> {
        let f = fonts.face(face)?;
        let ttf = f.ttf()?;
        let shape = msdf::outline(&ttf, glyph)?;
        let [l, b, r, t] = shape.bounds();
        // Texels a font unit, and the glyph's cell with the field's reach around it.
        let scale = EM / f.upem;
        let w = ((r - l) * scale + 2.0 * RANGE).ceil().max(1.0) as u32 + 1;
        let h = ((t - b) * scale + 2.0 * RANGE).ceil().max(1.0) as u32 + 1;
        let (x, y) = self.place(w, h)?;
        let origin = [l - RANGE / scale, b - RANGE / scale];
        let field = msdf::generate(&shape, w, h, RANGE, scale, origin);
        for row in 0..h {
            let dst = (((y + row) * SIZE + x) * 4) as usize;
            let src = (row * w * 4) as usize;
            self.pixels[dst..dst + (w * 4) as usize]
                .copy_from_slice(&field[src..src + (w * 4) as usize]);
        }
        self.changed(y, y + h);
        let em = |v: f32| v / f.upem;
        Some(Entry {
            texels: [x, y, w, h],
            plane: [
                em(origin[0]),
                em(origin[1] + h as f32 / scale),
                em(origin[0] + w as f32 / scale),
                em(origin[1]),
            ],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Glyphs are made once, side by side, their planes around their outline; a space has
    /// none.
    #[test]
    fn the_atlas_makes_each_glyph_once() {
        let fonts = Fonts::new();
        let mut atlas = Atlas::default();
        let Some(ttf) = fonts.face(0).and_then(|f| f.ttf()) else {
            unreachable!()
        };
        let g = |c| ttf.glyph_index(c).map_or(0, |g| g.0);
        let a = atlas.glyph(&fonts, 0, g('A'));
        let v = atlas.version;
        assert_eq!(atlas.glyph(&fonts, 0, g('A')), a, "the same");
        assert_eq!(atlas.version, v, "not made again");
        let b = atlas.glyph(&fonts, 0, g('B'));
        let (Some(a), Some(b)) = (a, b) else {
            unreachable!("both made")
        };
        assert!(b.texels[0] >= a.texels[0] + a.texels[2], "side by side");
        assert!(a.plane[1] > 0.6 && a.plane[3] < 0.0, "{:?}", a.plane);
        assert_eq!(atlas.glyph(&fonts, 0, g(' ')), None);
        // Its corner outside; some of it inside (the median over a half).
        let px = |x: u32, y: u32| {
            let p = &atlas.pixels[((y * SIZE + x) * 4) as usize..][..4];
            p[0].max(p[1]).min(p[0].min(p[1]).max(p[2]))
        };
        let [x, y, w, h] = a.texels;
        assert!(px(x + 1, y + 1) < 100);
        let inside = (0..h)
            .flat_map(|yy| (0..w).map(move |xx| (xx, yy)))
            .filter(|&(xx, yy)| px(x + xx, y + yy) > 127)
            .count();
        let share = inside as f32 / (w * h) as f32;
        assert!(share > 0.05 && share < 0.5, "{share}");
    }
}
