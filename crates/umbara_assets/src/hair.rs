//! Hair as strands: each a line of points from its root to its tip. Read from and written as
//! HAIR files (`.hair`, Cem Yuksel's format, which hair tools and the published hair models
//! use), and made into ribbons: a mesh the Hair shader widens to face the camera.

use glam::Vec3;

use crate::mesh::MeshData;

/// Strands of hair, each its points from its root to its tip.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Strands {
    pub strands: Vec<Vec<[f32; 3]>>,
    /// Each point's colour (linear), strand by strand; empty when they have none.
    pub colors: Vec<Vec<[f32; 3]>>,
}

const MAGIC: &[u8; 4] = b"HAIR";
const HEADER: usize = 128;
const HAS_SEGMENTS: u32 = 1;
const HAS_POINTS: u32 = 2;
const HAS_THICKNESS: u32 = 4;
const HAS_TRANSPARENCY: u32 = 8;
const HAS_COLORS: u32 = 16;

impl Strands {
    /// A HAIR file: its header (strands, points, which arrays follow, the segments a strand
    /// has when it doesn't say, defaults), then its arrays: each strand's segments, every
    /// point, their thickness, their transparency, their colours.
    pub fn from_hair(bytes: &[u8]) -> Result<Strands, String> {
        if bytes.len() < HEADER || &bytes[..4] != MAGIC {
            return Err("not a HAIR file".to_owned());
        }
        let word = |at: usize| [bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]];
        let int = |at: usize| u32::from_le_bytes(word(at)) as usize;
        let (count, points, flags) = (int(4), int(8), int(12) as u32);
        if flags & HAS_POINTS == 0 {
            return Err("a HAIR file without points".to_owned());
        }
        let short = || format!("{count} strands of {points} points, cut short");
        let mut at = HEADER;
        let mut take = |n: usize| -> Result<&[u8], String> {
            let end = at
                .checked_add(n)
                .filter(|&e| e <= bytes.len())
                .ok_or_else(short)?;
            let s = &bytes[at..end];
            at = end;
            Ok(s)
        };
        let segments: Vec<usize> = if flags & HAS_SEGMENTS != 0 {
            take(count.checked_mul(2).ok_or_else(short)?)?
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| u16::from_le_bytes(*b) as usize)
                .collect()
        } else {
            vec![int(16); count]
        };
        if segments.iter().map(|s| s + 1).sum::<usize>() != points {
            return Err(format!(
                "its strands' segments don't add up to its {points} points"
            ));
        }
        let floats = |b: &[u8]| -> Vec<f32> {
            b.as_chunks::<4>()
                .0
                .iter()
                .map(|c| f32::from_le_bytes(*c))
                .collect()
        };
        let xyz = |v: Vec<f32>| -> Vec<[f32; 3]> { v.as_chunks::<3>().0.to_vec() };
        let positions = xyz(floats(take(points * 12)?));
        if flags & HAS_THICKNESS != 0 {
            take(points * 4)?;
        }
        if flags & HAS_TRANSPARENCY != 0 {
            take(points * 4)?;
        }
        let colors = if flags & HAS_COLORS != 0 {
            xyz(floats(take(points * 12)?))
        } else {
            Vec::new()
        };
        let mut out = Strands::default();
        let mut first = 0;
        for s in segments {
            let range = first..first + s + 1;
            out.strands.push(positions[range.clone()].to_vec());
            if !colors.is_empty() {
                out.colors.push(colors[range].to_vec());
            }
            first += s + 1;
        }
        Ok(out)
    }

    /// As a HAIR file (each strand's segments, its points and, if it has them, its colours).
    pub fn to_hair(&self) -> Vec<u8> {
        let points = self.points();
        let colored = !self.colors.is_empty();
        let mut out = Vec::with_capacity(HEADER + self.strands.len() * 2 + points * 24);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&(self.strands.len() as u32).to_le_bytes());
        out.extend_from_slice(&(points as u32).to_le_bytes());
        let flags = HAS_SEGMENTS | HAS_POINTS | if colored { HAS_COLORS } else { 0 };
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&1.0f32.to_le_bytes());
        out.extend_from_slice(&0.0f32.to_le_bytes());
        for c in [1.0f32; 3] {
            out.extend_from_slice(&c.to_le_bytes());
        }
        out.resize(HEADER, 0);
        for s in &self.strands {
            out.extend_from_slice(&(s.len().saturating_sub(1) as u16).to_le_bytes());
        }
        for p in self.strands.iter().flatten().flatten() {
            out.extend_from_slice(&p.to_le_bytes());
        }
        if colored {
            for c in self.colors.iter().flatten().flatten() {
                out.extend_from_slice(&c.to_le_bytes());
            }
        }
        out
    }

    /// How many points its strands have, all together.
    pub fn points(&self) -> usize {
        self.strands.iter().map(Vec::len).sum()
    }

    /// As ribbons for the Hair shader: two vertices at each point (U 0 and 1: its sides; V
    /// from 0 at the root to 1 at the tip; its tangent along the strand), two triangles from
    /// each point to the next. Each strand's second texture coordinates hold a number of its
    /// own (U, 0 to 1). Strands of fewer than two points are left out.
    pub fn ribbons(&self) -> MeshData {
        let points = self.points();
        let mut positions = Vec::with_capacity(points * 2);
        let mut normals = Vec::with_capacity(points * 2);
        let mut tangents = Vec::with_capacity(points * 2);
        let mut uvs = Vec::with_capacity(points * 2);
        let mut uvs1 = Vec::with_capacity(points * 2);
        let mut colors = Vec::new();
        let mut indices = Vec::with_capacity(points * 6);
        for (k, strand) in self.strands.iter().enumerate() {
            if strand.len() < 2 {
                continue;
            }
            // A number of its own, the same each time it's made.
            let own = ((k as u32).wrapping_mul(2_654_435_761) >> 8) as f32 / (1u32 << 24) as f32;
            let last = strand.len() - 1;
            let base = positions.len() as u32;
            for (i, p) in strand.iter().enumerate() {
                let at = |j: usize| Vec3::from(strand[j.min(last)]);
                let along = (at(i + 1) - at(i.saturating_sub(1))).normalize_or(Vec3::Y);
                let side = along.any_orthonormal_vector();
                let t = i as f32 / last as f32;
                for u in [0.0, 1.0] {
                    positions.push(*p);
                    normals.push(side.to_array());
                    tangents.push([along.x, along.y, along.z, 1.0]);
                    uvs.push([u, t]);
                    uvs1.push([own, 0.0]);
                    if let Some(c) = self.colors.get(k).and_then(|c| c.get(i)) {
                        colors.push([c[0], c[1], c[2], 1.0]);
                    }
                }
            }
            for i in 0..last as u32 {
                let (a, b) = (base + i * 2, base + i * 2 + 2);
                indices.extend([a, a + 1, b, b, a + 1, b + 1]);
            }
        }
        let colored = colors.len() == positions.len() && !colors.is_empty();
        MeshData::with_tangents(positions, Some(normals), Some(uvs), Some(tangents), indices)
            .with_uv1(Some(uvs1))
            .with_colors(colored.then_some(colors))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two() -> Strands {
        Strands {
            strands: vec![
                vec![[0.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, -2.0, 0.0]],
                vec![[1.0, 0.0, 0.0], [1.0, 0.0, 1.0]],
            ],
            colors: vec![vec![[0.5, 0.25, 0.0]; 3], vec![[1.0, 1.0, 1.0]; 2]],
        }
    }

    /// Strands written as a HAIR file read back the same; what isn't one says so.
    #[test]
    fn hair_files_read_back() {
        let s = two();
        let bytes = s.to_hair();
        assert_eq!(bytes.len(), 128 + 2 * 2 + 5 * 12 * 2);
        assert_eq!(Strands::from_hair(&bytes), Ok(s));
        assert!(Strands::from_hair(b"HAIRless").is_err());
        let cut = Strands::from_hair(&bytes[..140]).err().unwrap_or_default();
        assert!(cut.contains("cut short"), "{cut}");
    }

    /// A file without a segments array gives every strand the default's; one with thickness
    /// and transparency arrays skips them.
    #[test]
    fn hair_files_with_defaults_and_more_arrays() {
        let mut b = Vec::new();
        b.extend_from_slice(b"HAIR");
        b.extend_from_slice(&2u32.to_le_bytes());
        b.extend_from_slice(&4u32.to_le_bytes());
        b.extend_from_slice(&(HAS_POINTS | HAS_THICKNESS | HAS_TRANSPARENCY).to_le_bytes());
        b.extend_from_slice(&1u32.to_le_bytes());
        b.resize(HEADER, 0);
        for v in [
            0.0f32, 0.0, 0.0, 0.0, 1.0, 0.0, 2.0, 0.0, 0.0, 2.0, 1.0, 0.0,
        ] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        b.extend_from_slice(&[0; 32]);
        let Ok(s) = Strands::from_hair(&b) else {
            unreachable!()
        };
        assert_eq!(s.strands.len(), 2);
        assert_eq!(s.strands[1], [[2.0, 0.0, 0.0], [2.0, 1.0, 0.0]]);
        assert!(s.colors.is_empty());
        assert!(Strands::from_hair(&b[..b.len() - 1]).is_err());
    }

    /// Ribbons: a pair of vertices a point, their tangent along the strand, V from root to
    /// tip, two triangles a segment, the strands' colours.
    #[test]
    fn strands_make_ribbons() {
        let mesh = two().ribbons();
        assert_eq!(mesh.positions.len(), 10);
        assert_eq!(mesh.indices.len(), 3 * 6);
        assert_eq!(mesh.positions[0], mesh.positions[1]);
        assert_eq!(mesh.uvs[0], [0.0, 0.0]);
        assert_eq!(mesh.uvs[5], [1.0, 1.0]);
        assert_eq!(mesh.tangents[2], [0.0, -1.0, 0.0, 1.0]);
        assert_eq!(mesh.tangents[7], [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(mesh.colors[0], [0.5, 0.25, 0.0, 1.0]);
        assert_eq!(mesh.uvs1[0], mesh.uvs1[5], "a strand's number");
        assert_ne!(mesh.uvs1[0], mesh.uvs1[6]);
        assert_eq!(mesh.min, Vec3::new(0.0, -2.0, 0.0));
        let n = Vec3::from(mesh.normals[0]);
        assert!(n.is_normalized() && n.dot(Vec3::NEG_Y).abs() < 1e-5);
    }
}
