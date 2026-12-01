//! Lightmaps: light that bounced round a scene, baked into images its static surfaces show.
//!
//! - [`unwrap`]: a mesh's surface laid flat for its lightmap (its second set of texture
//!   coordinates): the mesh's own when it has them, made otherwise. Charts of triangles facing
//!   about the same way, each projected flat and packed into the unit square. The same mesh
//!   always unwraps the same, so a bake and the game agree without storing the result.
//! - [`LightmapData`]: a bake (`.ulmap`): one image (half floats, RGBA) and where in it each
//!   object's lightmap is.

use std::collections::HashMap;

use glam::{Vec2, Vec3};

use crate::MeshData;

const MAGIC: &[u8; 4] = b"ULMP";

/// Whether a mesh has texture coordinates of its own for its lightmap (a second set).
pub fn has_lightmap_uvs(mesh: &MeshData) -> bool {
    mesh.uvs1.len() == mesh.positions.len() && !mesh.positions.is_empty()
}

/// The mesh with lightmap coordinates (its second set): itself when it has them; otherwise
/// a copy whose vertices are split where charts meet, each with its place in the unit square.
pub fn unwrap(mesh: &MeshData) -> MeshData {
    if has_lightmap_uvs(mesh) {
        return mesh.clone();
    }
    let tris: Vec<[u32; 3]> = mesh
        .indices
        .as_chunks::<3>()
        .0
        .iter()
        .copied()
        .filter(|t| t.iter().all(|&i| (i as usize) < mesh.positions.len()))
        .collect();
    let pos = |i: u32| Vec3::from(mesh.positions[i as usize]);
    let normal = |t: &[u32; 3]| {
        (pos(t[1]) - pos(t[0]))
            .cross(pos(t[2]) - pos(t[0]))
            .normalize_or(Vec3::Y)
    };
    let normals: Vec<Vec3> = tris.iter().map(normal).collect();
    // Triangles sharing an edge, by the edge.
    let mut edges: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
    for (k, t) in tris.iter().enumerate() {
        for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            edges.entry((a.min(b), a.max(b))).or_default().push(k);
        }
    }
    // Charts: grown from a triangle over shared edges while they face about its way.
    let mut chart_of = vec![usize::MAX; tris.len()];
    let mut charts: Vec<(Vec3, Vec<usize>)> = Vec::new();
    for seed in 0..tris.len() {
        if chart_of[seed] != usize::MAX {
            continue;
        }
        let c = charts.len();
        let n = normals[seed];
        let mut members = vec![seed];
        chart_of[seed] = c;
        let mut k = 0;
        while k < members.len() {
            let t = tris[members[k]];
            k += 1;
            for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                for &o in edges
                    .get(&(a.min(b), a.max(b)))
                    .map_or(&[][..], Vec::as_slice)
                {
                    if chart_of[o] == usize::MAX && normals[o].dot(n) > 0.75 {
                        chart_of[o] = c;
                        members.push(o);
                    }
                }
            }
        }
        charts.push((n, members));
    }
    // Each chart flat on its plane, in the mesh's units.
    struct Flat {
        corners: Vec<(usize, u32, Vec2)>,
        lo: Vec2,
        size: Vec2,
    }
    let mut flats: Vec<Flat> = Vec::new();
    for (n, members) in &charts {
        let up = if n.y.abs() > 0.9 { Vec3::X } else { Vec3::Y };
        let t = up.cross(*n).normalize_or(Vec3::X);
        let b = n.cross(t);
        let mut corners = Vec::new();
        let (mut lo, mut hi) = (Vec2::splat(f32::MAX), Vec2::splat(f32::MIN));
        for &k in members {
            for &i in &tris[k] {
                let p = pos(i);
                let uv = Vec2::new(p.dot(t), p.dot(b));
                lo = lo.min(uv);
                hi = hi.max(uv);
                corners.push((k, i, uv));
            }
        }
        flats.push(Flat {
            corners,
            lo,
            size: (hi - lo).max(Vec2::splat(1e-6)),
        });
    }
    // Packed in rows, tallest first, a gap round each (1/32 of the square).
    let area: f32 = flats.iter().map(|f| f.size.x * f.size.y).sum();
    let tallest = flats
        .iter()
        .map(|f| f.size.x.max(f.size.y))
        .fold(0.0, f32::max);
    let width = (area.sqrt() * 1.15).max(tallest);
    let gap = width / 32.0;
    let mut order: Vec<usize> = (0..flats.len()).collect();
    order.sort_by(|&a, &b| flats[b].size.y.total_cmp(&flats[a].size.y));
    let mut at = vec![Vec2::ZERO; flats.len()];
    let (mut x, mut y, mut row) = (gap, gap, 0.0f32);
    for &c in &order {
        let s = flats[c].size;
        if x + s.x + gap > width + gap && x > gap {
            x = gap;
            y += row + gap;
            row = 0.0;
        }
        at[c] = Vec2::new(x, y);
        x += s.x + gap;
        row = row.max(s.y);
    }
    let extent = (width + gap).max(y + row + gap);
    // The vertices again, one for each place a vertex has in a chart.
    let mut out = MeshData {
        min: mesh.min,
        max: mesh.max,
        revision: mesh.revision,
        ..Default::default()
    };
    let mut made: HashMap<(u32, usize), u32> = HashMap::new();
    let mut corner_index = vec![[0u32; 3]; tris.len()];
    let mut seen = vec![0usize; tris.len()];
    for (c, f) in flats.iter().enumerate() {
        for &(k, i, uv) in &f.corners {
            let v = *made.entry((i, c)).or_insert_with(|| {
                let src = i as usize;
                out.positions.push(mesh.positions[src]);
                if let Some(n) = mesh.normals.get(src) {
                    out.normals.push(*n);
                }
                if let Some(u) = mesh.uvs.get(src) {
                    out.uvs.push(*u);
                }
                if let Some(t) = mesh.tangents.get(src) {
                    out.tangents.push(*t);
                }
                if let Some(col) = mesh.colors.get(src) {
                    out.colors.push(*col);
                }
                let p = (uv - f.lo + at[c]) / extent;
                out.uvs1.push([p.x, p.y]);
                (out.positions.len() - 1) as u32
            });
            corner_index[k][seen[k]] = v;
            seen[k] += 1;
        }
    }
    out.indices = corner_index.iter().flatten().copied().collect();
    out
}

/// A lightmap bake: its image and each object's place in it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LightmapData {
    pub width: u32,
    pub height: u32,
    /// Each object's entity id and its lightmap's place: scale (xy) and offset (zw) of its
    /// lightmap coordinates in the image.
    pub objects: Vec<(u64, [f32; 4])>,
    /// RGBA half floats, rows top to bottom: the light a matte white surface shows there.
    pub pixels: Vec<u16>,
}

impl LightmapData {
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(16 + self.objects.len() * 24 + self.pixels.len() * 2);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&self.width.to_le_bytes());
        out.extend_from_slice(&self.height.to_le_bytes());
        out.extend_from_slice(&(self.objects.len() as u32).to_le_bytes());
        for (id, r) in &self.objects {
            out.extend_from_slice(&id.to_le_bytes());
            for v in r {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
        for p in &self.pixels {
            out.extend_from_slice(&p.to_le_bytes());
        }
        out
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<LightmapData, String> {
        let bad = || "the lightmap's data is damaged".to_owned();
        if bytes.len() < 16 || &bytes[..4] != MAGIC {
            return Err("not a lightmap".to_owned());
        }
        let u32_at = |i: usize| -> Result<u32, String> {
            let b = bytes.get(i..i + 4).ok_or_else(bad)?;
            Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        };
        let (width, height, count) = (u32_at(4)?, u32_at(8)?, u32_at(12)? as usize);
        let mut at = 16;
        let mut objects = Vec::with_capacity(count);
        for _ in 0..count {
            let b = bytes.get(at..at + 24).ok_or_else(bad)?;
            let id = u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]);
            let f = |o: usize| f32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
            objects.push((id, [f(8), f(12), f(16), f(20)]));
            at += 24;
        }
        let body = &bytes[at..];
        if body.len() != width as usize * height as usize * 8 {
            return Err(bad());
        }
        let pixels = body
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        Ok(LightmapData {
            width,
            height,
            objects,
            pixels,
        })
    }

    /// The image, as the renderer takes HDR images.
    pub fn image(&self) -> crate::ImageData {
        crate::ImageData {
            width: self.width,
            height: self.height,
            rgba: Vec::new(),
            bc: None,
            hdr: self.pixels.clone(),
        }
    }
}

/// Places for `sizes` (each a square's side, in texels) in an image `max` texels a side at
/// most, `gap` texels apart: each square's top left, and the image's size; `None` if they
/// don't fit.
pub fn pack(sizes: &[u32], max: u32, gap: u32) -> Option<(Vec<[u32; 2]>, [u32; 2])> {
    let mut order: Vec<usize> = (0..sizes.len()).collect();
    order.sort_by(|&a, &b| sizes[b].cmp(&sizes[a]));
    let mut at = vec![[0u32; 2]; sizes.len()];
    let (mut x, mut y, mut row, mut wide) = (gap, gap, 0u32, 0u32);
    for &k in &order {
        let s = sizes[k];
        if x + s + gap > max {
            x = gap;
            y += row + gap;
            row = 0;
        }
        if x + s + gap > max || y + s + gap > max {
            return None;
        }
        at[k] = [x, y];
        x += s + gap;
        row = row.max(s);
        wide = wide.max(x);
    }
    let height = (y + row + gap).max(1);
    Some((at, [wide.max(1), height]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube() -> MeshData {
        let Some(c) = crate::mesh::builtin("cube") else {
            unreachable!()
        };
        (*c).clone()
    }

    /// A cube unwraps into six charts, each face flat and none on top of another, all in
    /// the unit square; the same mesh, the same unwrap.
    #[test]
    fn meshes_unwrap_into_charts_that_dont_overlap() {
        let mut m = cube();
        m.uvs1.clear();
        let u = unwrap(&m);
        assert_eq!(u.indices.len(), m.indices.len());
        assert_eq!(u.uvs1.len(), u.positions.len());
        assert!(
            u.uvs1
                .iter()
                .all(|p| p.iter().all(|v| (0.0..=1.0).contains(v)))
        );
        // Each triangle's box in the square: no two of different faces overlap.
        let boxes: Vec<(Vec2, Vec2, Vec3)> = u
            .indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|t| {
                let p: Vec<Vec2> = t.iter().map(|&i| Vec2::from(u.uvs1[i as usize])).collect();
                let n = (Vec3::from(u.positions[t[1] as usize])
                    - Vec3::from(u.positions[t[0] as usize]))
                .cross(
                    Vec3::from(u.positions[t[2] as usize]) - Vec3::from(u.positions[t[0] as usize]),
                )
                .normalize();
                (p[0].min(p[1]).min(p[2]), p[0].max(p[1]).max(p[2]), n)
            })
            .collect();
        for (i, a) in boxes.iter().enumerate() {
            for b in &boxes[i + 1..] {
                if a.2.dot(b.2) > 0.99 {
                    continue;
                }
                let apart = a.1.x <= b.0.x + 1e-5
                    || b.1.x <= a.0.x + 1e-5
                    || a.1.y <= b.0.y + 1e-5
                    || b.1.y <= a.0.y + 1e-5;
                assert!(apart, "{a:?} {b:?}");
            }
        }
        assert_eq!(unwrap(&m), u, "the same every time");
        // A mesh with its own: kept.
        let mut own = cube();
        own.uvs1 = vec![[0.25, 0.5]; own.positions.len()];
        assert_eq!(unwrap(&own), own);
    }

    /// A bake's file reads back as written; squares pack apart, or not at all if too many.
    #[test]
    fn lightmaps_read_back_and_pack() {
        let d = LightmapData {
            width: 2,
            height: 1,
            objects: vec![(7, [0.5, 1.0, 0.0, 0.0]), (9, [0.5, 1.0, 0.5, 0.0])],
            pixels: (0..8).collect(),
        };
        assert_eq!(LightmapData::from_bytes(&d.to_bytes()), Ok(d.clone()));
        assert!(LightmapData::from_bytes(&d.to_bytes()[..30]).is_err());
        let Some((at, size)) = pack(&[64, 32, 32, 16], 128, 2) else {
            unreachable!("they fit")
        };
        assert!(size[0] <= 128 && size[1] <= 128);
        for i in 0..4 {
            for j in i + 1..4 {
                let (s, t) = ([64, 32, 32, 16][i], [64, 32, 32, 16][j]);
                let apart = at[i][0] + s <= at[j][0]
                    || at[j][0] + t <= at[i][0]
                    || at[i][1] + s <= at[j][1]
                    || at[j][1] + t <= at[i][1];
                assert!(apart, "{at:?}");
            }
        }
        assert!(pack(&[100, 100, 100, 100], 128, 2).is_none());
    }
}
