//! Baked occlusion culling: what can be seen from where (a `.uocc` file, beside its scene).
//!
//! The space the camera moves in is cut into cells; each cell has the set of occludees
//! (entities marked Static: Occludee) seen from somewhere in it. Many cells see the same
//! thing: each set is kept once, and cells point at theirs.

use glam::Vec3;

const MAGIC: &[u8; 4] = b"UOCC";
const VERSION: u32 = 1;
/// A cell outside what was baked: nothing is culled there.
pub const UNBAKED: u32 = u32::MAX;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct OcclusionData {
    /// The grid's lowest corner, in the world.
    pub origin: Vec3,
    /// Each cell's side, in meters.
    pub cell: f32,
    /// Cells along x, y and z.
    pub dims: [u32; 3],
    /// The occludees, by their entities' ids: bit `i` of a set is `occludees[i]`.
    pub occludees: Vec<u64>,
    /// The sets of occludees seen, each [`OcclusionData::words`] long.
    pub sets: Vec<Vec<u32>>,
    /// Each cell's set (x fastest, then y, then z), or [`UNBAKED`].
    pub cells: Vec<u32>,
}

/// Bit `i` of a set: whether occludee `i` is seen.
pub fn seen(set: &[u32], i: usize) -> bool {
    set.get(i / 32).is_some_and(|w| w & (1 << (i % 32)) != 0)
}

impl OcclusionData {
    /// Made from each cell's set (`None`: not baked), the same sets kept once.
    pub fn from_cells(
        origin: Vec3,
        cell: f32,
        dims: [u32; 3],
        occludees: Vec<u64>,
        cells: Vec<Option<Vec<u32>>>,
    ) -> OcclusionData {
        let mut sets: Vec<Vec<u32>> = Vec::new();
        let mut index: std::collections::HashMap<Vec<u32>, u32> = std::collections::HashMap::new();
        let cells = cells
            .into_iter()
            .map(|c| match c {
                None => UNBAKED,
                Some(set) => *index.entry(set.clone()).or_insert_with(|| {
                    sets.push(set);
                    (sets.len() - 1) as u32
                }),
            })
            .collect();
        OcclusionData {
            origin,
            cell,
            dims,
            occludees,
            sets,
            cells,
        }
    }

    /// The words of a set.
    pub fn words(&self) -> usize {
        self.occludees.len().div_ceil(32)
    }

    /// The cell `p` is in (its index), if it's in the grid.
    pub fn cell_at(&self, p: Vec3) -> Option<usize> {
        if self.cell <= 0.0 {
            return None;
        }
        let c = ((p - self.origin) / self.cell).floor();
        let [x, y, z] = c.to_array();
        let [nx, ny, nz] = self.dims.map(|d| d as f32);
        if x < 0.0 || y < 0.0 || z < 0.0 || x >= nx || y >= ny || z >= nz {
            return None;
        }
        let [nx, ny, _] = self.dims.map(|d| d as usize);
        Some(x as usize + nx * (y as usize + ny * z as usize))
    }

    /// What's seen from `p`: its cell's set. `None` outside what was baked (there, everything
    /// is).
    pub fn seen_from(&self, p: Vec3) -> Option<&[u32]> {
        let cell = self.cell_at(p)?;
        let set = *self.cells.get(cell)?;
        self.sets.get(set as usize).map(Vec::as_slice)
    }

    /// The cell's lowest corner.
    pub fn cell_origin(&self, cell: usize) -> Vec3 {
        let [nx, ny, _] = self.dims.map(|d| d.max(1) as usize);
        let (x, y, z) = (cell % nx, (cell / nx) % ny, cell / (nx * ny));
        self.origin + Vec3::new(x as f32, y as f32, z as f32) * self.cell
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        let u32s = |out: &mut Vec<u8>, v: &[u32]| {
            for x in v {
                out.extend_from_slice(&x.to_le_bytes());
            }
        };
        u32s(&mut out, &[VERSION]);
        for f in [self.origin.x, self.origin.y, self.origin.z, self.cell] {
            out.extend_from_slice(&f.to_le_bytes());
        }
        u32s(&mut out, &self.dims);
        u32s(&mut out, &[self.occludees.len() as u32]);
        for id in &self.occludees {
            out.extend_from_slice(&id.to_le_bytes());
        }
        u32s(&mut out, &[self.sets.len() as u32]);
        let words = self.words();
        for set in &self.sets {
            let mut s = set.clone();
            s.resize(words, 0);
            u32s(&mut out, &s);
        }
        u32s(&mut out, &[self.cells.len() as u32]);
        u32s(&mut out, &self.cells);
        out
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<OcclusionData, String> {
        struct Reader<'a>(&'a [u8]);
        impl Reader<'_> {
            fn take<const N: usize>(&mut self) -> Result<[u8; N], String> {
                let (head, rest) = self
                    .0
                    .split_first_chunk::<N>()
                    .ok_or("the occlusion data is cut short")?;
                self.0 = rest;
                Ok(*head)
            }
            fn u32(&mut self) -> Result<u32, String> {
                self.take::<4>().map(u32::from_le_bytes)
            }
            fn f32(&mut self) -> Result<f32, String> {
                self.take::<4>().map(f32::from_le_bytes)
            }
            fn u32s(&mut self, n: usize) -> Result<Vec<u32>, String> {
                (0..n).map(|_| self.u32()).collect()
            }
        }
        let mut r = Reader(bytes);
        if &r.take::<4>()? != MAGIC {
            return Err("not occlusion data".to_owned());
        }
        let version = r.u32()?;
        if version != VERSION {
            return Err(format!(
                "occlusion data of version {version}: bake it again"
            ));
        }
        let origin = Vec3::new(r.f32()?, r.f32()?, r.f32()?);
        let cell = r.f32()?;
        let dims = [r.u32()?, r.u32()?, r.u32()?];
        let n = r.u32()? as usize;
        let occludees = (0..n)
            .map(|_| r.take::<8>().map(u64::from_le_bytes))
            .collect::<Result<Vec<_>, _>>()?;
        let words = n.div_ceil(32);
        let sets = (0..r.u32()?)
            .map(|_| r.u32s(words))
            .collect::<Result<Vec<_>, _>>()?;
        let count = r.u32()? as usize;
        let cells = r.u32s(count)?;
        let expected = dims.iter().map(|&d| d as usize).product::<usize>();
        if count != expected {
            return Err("the occlusion data's cells don't fill its grid".to_owned());
        }
        Ok(OcclusionData {
            origin,
            cell,
            dims,
            occludees,
            sets,
            cells,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cells are found by where a point is; the same sets are kept once; what's written is
    /// read back as it was.
    #[test]
    fn occlusion_data_finds_cells_and_reads_back() {
        let d = OcclusionData::from_cells(
            Vec3::new(-10.0, 0.0, -10.0),
            10.0,
            [2, 1, 2],
            vec![7, 8, 9],
            vec![
                Some(vec![0b101]),
                Some(vec![0b011]),
                None,
                Some(vec![0b101]),
            ],
        );
        assert_eq!(d.sets.len(), 2, "the same set once");
        assert_eq!(d.cells, vec![0, 1, UNBAKED, 0]);
        assert_eq!(d.cell_at(Vec3::new(-5.0, 1.0, -5.0)), Some(0));
        assert_eq!(d.cell_at(Vec3::new(5.0, 1.0, 5.0)), Some(3));
        assert_eq!(d.cell_at(Vec3::new(5.0, 11.0, 5.0)), None, "above the grid");
        assert_eq!(d.cell_origin(3), Vec3::new(0.0, 0.0, 0.0));
        let seen_from = |p| d.seen_from(p).map(<[u32]>::to_vec);
        assert_eq!(seen_from(Vec3::new(5.0, 1.0, -5.0)), Some(vec![0b011]));
        assert_eq!(
            seen_from(Vec3::new(-5.0, 1.0, 5.0)),
            None,
            "unbaked: no culling"
        );
        assert!(seen(&[0b101], 2) && !seen(&[0b101], 1) && !seen(&[], 0));
        let back = OcclusionData::from_bytes(&d.to_bytes());
        assert_eq!(back.as_ref().ok(), Some(&d));
        assert!(OcclusionData::from_bytes(b"nope").is_err());
        assert!(OcclusionData::from_bytes(&d.to_bytes()[..30]).is_err());
    }
}
