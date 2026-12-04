//! Vertex caches: where a mesh's vertices are, sample by sample (a face's performance, a
//! cloth's fall, a melt: anything a modelling tool or a simulation baked). Read from and
//! written as Point Cache 2 files (`.pc2`), which most modelling tools export.

use std::collections::HashMap;

use glam::Vec3;

use crate::mesh::MeshData;

/// A vertex cache: `points` positions a sample, samples one after another.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VertexCacheData {
    pub points: usize,
    /// The first sample's frame, and the frames from one sample to the next.
    pub start: f32,
    pub step: f32,
    /// Every sample's positions, one sample after another.
    pub positions: Vec<[f32; 3]>,
}

const MAGIC: &[u8; 12] = b"POINTCACHE2\0";

impl VertexCacheData {
    /// A Point Cache 2 file: its header (points, first frame, frames a sample, samples), then
    /// each sample's points, little-endian floats.
    pub fn from_pc2(bytes: &[u8]) -> Result<VertexCacheData, String> {
        if bytes.len() < 32 || &bytes[..12] != MAGIC {
            return Err("not a Point Cache 2 file".to_owned());
        }
        let word = |at: usize| [bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]];
        let int = |at: usize| i32::from_le_bytes(word(at));
        let float = |at: usize| f32::from_le_bytes(word(at));
        let points = usize::try_from(int(16)).map_err(|_| "a negative point count")?;
        let samples = usize::try_from(int(28)).map_err(|_| "a negative sample count")?;
        let floats = points
            .checked_mul(samples)
            .and_then(|n| n.checked_mul(3))
            .ok_or("too many points")?;
        if bytes.len() < 32 + floats * 4 {
            return Err(format!(
                "{samples} samples of {points} points, cut short ({} bytes)",
                bytes.len()
            ));
        }
        let positions = bytes[32..32 + floats * 4]
            .as_chunks::<12>()
            .0
            .iter()
            .map(|c| {
                let f = |k: usize| f32::from_le_bytes([c[k], c[k + 1], c[k + 2], c[k + 3]]);
                [f(0), f(4), f(8)]
            })
            .collect();
        let step = float(24);
        Ok(VertexCacheData {
            points,
            start: float(20),
            step: if step > 0.0 { step } else { 1.0 },
            positions,
        })
    }

    /// As a Point Cache 2 file.
    pub fn to_pc2(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(32 + self.positions.len() * 12);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&1i32.to_le_bytes());
        out.extend_from_slice(&(self.points as i32).to_le_bytes());
        out.extend_from_slice(&self.start.to_le_bytes());
        out.extend_from_slice(&self.step.to_le_bytes());
        out.extend_from_slice(&(self.samples() as i32).to_le_bytes());
        for p in &self.positions {
            for v in p {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
        out
    }

    pub fn samples(&self) -> usize {
        self.positions.len().checked_div(self.points).unwrap_or(0)
    }

    /// Sample `i`'s positions.
    pub fn sample(&self, i: usize) -> &[[f32; 3]] {
        let i = i.min(self.samples().saturating_sub(1));
        self.positions
            .get(i * self.points..(i + 1) * self.points)
            .unwrap_or(&[])
    }

    /// How many frames it lasts (its first sample to its last).
    pub fn frames(&self) -> f32 {
        self.samples().saturating_sub(1) as f32 * self.step
    }

    /// At `frame` (counted from its first sample): the samples either side and how far from
    /// the first to the second. Past its end it holds the last, or starts over (`looping`).
    pub fn at(&self, frame: f32, looping: bool) -> (usize, usize, f32) {
        let n = self.samples();
        if n < 2 {
            return (0, 0, 0.0);
        }
        let mut s = (frame / self.step).max(0.0);
        if looping {
            s %= n as f32;
        } else {
            s = s.min((n - 1) as f32);
        }
        let a = (s.floor() as usize).min(n - 1);
        let b = if looping {
            (a + 1) % n
        } else {
            (a + 1).min(n - 1)
        };
        (a, b, s - a as f32)
    }

    /// Which of its points each of a mesh's vertices is (`rest`: the mesh's positions): the
    /// point at the same place in its first sample, so vertices a mesh split at its seams
    /// share their point. `None` where no point is there.
    pub fn map_to(&self, rest: &[[f32; 3]]) -> Vec<Option<u32>> {
        let first = self.sample(0);
        if first.len() == rest.len()
            && first
                .iter()
                .zip(rest)
                .all(|(a, b)| Vec3::from(*a).distance(Vec3::from(*b)) < 1e-4)
        {
            return (0..rest.len() as u32).map(Some).collect();
        }
        let (lo, hi) = first.iter().fold(
            (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)),
            |(lo, hi), p| (lo.min(Vec3::from(*p)), hi.max(Vec3::from(*p))),
        );
        let size = (hi - lo).max_element().max(1e-6);
        let tolerance = size * 1e-4;
        let cell = |p: Vec3| {
            let c = (p / (tolerance * 4.0)).floor();
            (c.x as i64, c.y as i64, c.z as i64)
        };
        let mut grid: HashMap<(i64, i64, i64), Vec<u32>> = HashMap::new();
        for (i, p) in first.iter().enumerate() {
            grid.entry(cell(Vec3::from(*p))).or_default().push(i as u32);
        }
        rest.iter()
            .map(|r| {
                let r = Vec3::from(*r);
                let (x, y, z) = cell(r);
                let mut best: Option<(f32, u32)> = None;
                for dx in -1..=1 {
                    for dy in -1..=1 {
                        for dz in -1..=1 {
                            for &i in grid.get(&(x + dx, y + dy, z + dz)).into_iter().flatten() {
                                let d = Vec3::from(first[i as usize]).distance(r);
                                if d <= tolerance && best.is_none_or(|(b, _)| d < b) {
                                    best = Some((d, i));
                                }
                            }
                        }
                    }
                }
                best.map(|(_, i)| i)
            })
            .collect()
    }

    /// `mesh` as the cache has it between samples `a` and `b` (`t` from one to the other),
    /// into `out`: each vertex at its point (vertices without one stay), normals made again
    /// smooth across the points (seams don't show). Its revision goes up.
    pub fn pose_into(
        &self,
        mesh: &MeshData,
        map: &[Option<u32>],
        (a, b, t): (usize, usize, f32),
        out: &mut MeshData,
    ) {
        if out.positions.len() != mesh.positions.len() || out.indices.len() != mesh.indices.len() {
            let revision = out.revision;
            *out = mesh.clone();
            out.morphs.clear();
            out.revision = revision;
        }
        let (sa, sb) = (self.sample(a), self.sample(b));
        let at = |i: u32| {
            let i = i as usize;
            match (sa.get(i), sb.get(i)) {
                (Some(p), Some(q)) => Some(Vec3::from(*p).lerp(Vec3::from(*q), t)),
                _ => None,
            }
        };
        for (v, (o, m)) in out.positions.iter_mut().zip(map).enumerate() {
            *o = m
                .and_then(at)
                .map_or(mesh.positions.get(v).copied().unwrap_or_default(), |p| {
                    p.to_array()
                });
        }
        // Normals: each point's faces summed (by area), every vertex at it taking the sum.
        let mut sums = vec![Vec3::ZERO; self.points.max(1)];
        let key = |v: u32| map.get(v as usize).copied().flatten();
        for tri in out.indices.as_chunks::<3>().0 {
            let p = |k: usize| Vec3::from(out.positions[tri[k] as usize]);
            let n = (p(1) - p(0)).cross(p(2) - p(0));
            for &v in tri {
                if let Some(s) = key(v).and_then(|k| sums.get_mut(k as usize)) {
                    *s += n;
                }
            }
        }
        for (v, n) in out.normals.iter_mut().enumerate() {
            if let Some(s) = key(v as u32).and_then(|k| sums.get(k as usize)) {
                *n = s.normalize_or(Vec3::from(*n)).to_array();
            }
        }
        let (lo, hi) = out.positions.iter().fold(
            (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)),
            |(lo, hi), p| (lo.min(Vec3::from(*p)), hi.max(Vec3::from(*p))),
        );
        if !out.positions.is_empty() {
            out.min = lo;
            out.max = hi;
        }
        out.revision += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cache() -> VertexCacheData {
        // Two points, three samples: the second point rising a meter a sample.
        VertexCacheData {
            points: 2,
            start: 1.0,
            step: 2.0,
            positions: vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 2.0, 0.0],
            ],
        }
    }

    /// A cache written as Point Cache 2 reads back the same; what isn't one says so.
    #[test]
    fn point_caches_read_back() {
        let c = cache();
        let bytes = c.to_pc2();
        assert_eq!(bytes.len(), 32 + 6 * 12);
        assert_eq!(VertexCacheData::from_pc2(&bytes), Ok(c));
        assert!(VertexCacheData::from_pc2(b"hello").is_err());
        let e = VertexCacheData::from_pc2(&bytes[..40])
            .err()
            .unwrap_or_default();
        assert!(e.contains("cut short"), "{e}");
    }

    /// Frames fall between samples (two frames each here); past the end it holds, or loops.
    #[test]
    fn frames_fall_between_samples() {
        let c = cache();
        assert_eq!(c.samples(), 3);
        assert_eq!(c.frames(), 4.0);
        assert_eq!(c.at(0.0, false), (0, 1, 0.0));
        assert_eq!(c.at(3.0, false), (1, 2, 0.5));
        assert_eq!(c.at(9.0, false), (2, 2, 0.0));
        assert_eq!(c.at(5.0, true), (2, 0, 0.5));
    }

    /// A mesh's vertices find their points by where they are, split ones sharing theirs, and
    /// follow them; normals come out the same either side of a seam.
    #[test]
    fn meshes_follow_their_points() {
        // A quad of two triangles, its diagonal's vertices split (a seam): 6 vertices, 4 points.
        let p = [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 0.0, 1.0],
            [0.0, 0.0, 1.0],
        ];
        let mesh = MeshData {
            positions: vec![p[0], p[1], p[2], p[0], p[2], p[3]],
            normals: vec![[0.0, 1.0, 0.0]; 6],
            indices: vec![0, 2, 1, 3, 5, 4],
            ..Default::default()
        };
        let mut lifted = p.to_vec();
        lifted[2][1] = 1.0;
        let c = VertexCacheData {
            points: 4,
            start: 0.0,
            step: 1.0,
            positions: [p.to_vec(), lifted].concat(),
        };
        let map = c.map_to(&mesh.positions);
        assert_eq!(map, [Some(0), Some(1), Some(2), Some(0), Some(2), Some(3)]);
        let mut out = MeshData::default();
        c.pose_into(&mesh, &map, c.at(0.5, false), &mut out);
        assert_eq!(out.positions[2], [1.0, 0.5, 1.0]);
        assert_eq!(out.positions[4], [1.0, 0.5, 1.0], "the split vertex too");
        assert_eq!(out.normals[0], out.normals[3], "the seam doesn't show");
        assert!(out.normals[0][1] > 0.5);
        assert_eq!(out.max.y, 0.5);
        // A mesh whose vertices are the points, in order: each its own.
        assert_eq!(c.map_to(&p), [Some(0), Some(1), Some(2), Some(3)]);
    }
}
