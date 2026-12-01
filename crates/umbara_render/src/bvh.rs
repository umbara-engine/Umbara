//! A bounding volume hierarchy over a scene's triangles, for rays traced on the GPU in compute
//! shaders (`shaders/rt.wgsl`): no ray-tracing hardware needed, so it runs wherever compute
//! does (the browser too). Built on the CPU with binned surface-area heuristics, flattened
//! into nodes the shaders walk with a small stack.
//!
//! Each triangle keeps a material: its surface's colour (the material's, its tint and the
//! average of its base map) and glow. What's traced is opaque and not skinned (characters
//! are left out); transparent surfaces let rays through.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use glam::{Vec3, Vec4};

use crate::types::DrawItem;

/// Triangles a leaf holds at most.
const LEAF: usize = 4;
/// Bins the split is chosen among, along the widest axis.
const BINS: usize = 12;

/// A built hierarchy, as the shaders read it.
#[derive(Clone, Debug, Default)]
pub struct SceneBvh {
    /// Each node: its box's corners and, as bits, its first child (or first triangle) and
    /// how many triangles it holds (0: an inner node, its children side by side).
    pub nodes: Vec<[f32; 8]>,
    /// Each triangle: a corner (w: its material, as bits) and its two edges from it.
    pub triangles: Vec<[f32; 12]>,
    /// Each material: linear colour (w unused) and glow (w unused).
    pub materials: Vec<[f32; 8]>,
    /// What it was built from (its items' meshes, places and materials): built again when
    /// that changes.
    pub signature: u64,
}

/// What a set of items traces as: changes when a mesh, a place or a material does.
pub fn signature(items: &[DrawItem]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for it in items.iter().filter(|i| traced(i)) {
        (Arc::as_ptr(&it.mesh) as usize).hash(&mut h);
        it.mesh.revision.hash(&mut h);
        (Arc::as_ptr(&it.material) as usize).hash(&mut h);
        for v in it.model.to_cols_array() {
            v.to_bits().hash(&mut h);
        }
        for v in it.tint {
            v.to_bits().hash(&mut h);
        }
    }
    h.finish()
}

/// Whether rays meet the item: opaque, not skinned, not only a shadow.
fn traced(it: &DrawItem) -> bool {
    !it.material.blended() && it.skin.is_none() && !it.shadow_only
}

/// The average colour of an sRGB image's pixels, linear. A block-compressed one (as built
/// games have them) from a small mip, decoded: they keep no pixels of their own.
fn average(image: &umbara_assets::ImageData) -> Vec3 {
    let small;
    let image = match &image.bc {
        Some(bc) if image.rgba.is_empty() => {
            // The level about 64 pixels across (at least a block's 4).
            let top = image.width.max(image.height).max(1);
            let level = (top / 64).max(1).ilog2() as usize;
            let level = level.min(bc.levels.len().saturating_sub(1));
            small = image.decoded_level(level);
            &small
        }
        _ => image,
    };
    let px = image.rgba.as_chunks::<4>().0;
    if px.is_empty() {
        return Vec3::ONE;
    }
    let step = (px.len() / 4096).max(1);
    let mut sum = Vec3::ZERO;
    let mut n = 0.0;
    for p in px.iter().step_by(step) {
        let lin = |c: u8| {
            let c = f32::from(c) / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        sum += Vec3::new(lin(p[0]), lin(p[1]), lin(p[2]));
        n += 1.0;
    }
    sum / n
}

struct Tri {
    v: [Vec3; 3],
    center: Vec3,
    material: u32,
}

#[derive(Clone, Copy)]
struct Aabb {
    lo: Vec3,
    hi: Vec3,
}

impl Aabb {
    const EMPTY: Aabb = Aabb {
        lo: Vec3::splat(f32::MAX),
        hi: Vec3::splat(f32::MIN),
    };

    fn grow(&mut self, p: Vec3) {
        self.lo = self.lo.min(p);
        self.hi = self.hi.max(p);
    }

    fn join(&mut self, o: &Aabb) {
        self.lo = self.lo.min(o.lo);
        self.hi = self.hi.max(o.hi);
    }

    fn area(&self) -> f32 {
        let d = (self.hi - self.lo).max(Vec3::ZERO);
        2.0 * (d.x * d.y + d.y * d.z + d.z * d.x)
    }
}

/// The hierarchy over `items`' triangles in the world.
pub fn build(items: &[DrawItem]) -> SceneBvh {
    let mut materials: Vec<[f32; 8]> = Vec::new();
    let mut by_material: HashMap<(usize, [u32; 4]), u32> = HashMap::new();
    let mut averages: HashMap<usize, Vec3> = HashMap::new();
    let mut tris: Vec<Tri> = Vec::new();
    for it in items.iter().filter(|i| traced(i)) {
        let m = &it.material;
        let key = (Arc::as_ptr(m) as usize, it.tint.map(f32::to_bits));
        let material = *by_material.entry(key).or_insert_with(|| {
            let map = m.base_map.as_ref().map_or(Vec3::ONE, |t| {
                *averages
                    .entry(Arc::as_ptr(&t.image) as usize)
                    .or_insert_with(|| average(&t.image))
            });
            let c = Vec3::from_slice(&m.base_color[..3]) * Vec3::from_slice(&it.tint[..3]) * map;
            materials.push([
                c.x,
                c.y,
                c.z,
                0.0,
                m.emission[0],
                m.emission[1],
                m.emission[2],
                0.0,
            ]);
            (materials.len() - 1) as u32
        });
        let world: Vec<Vec3> = it
            .mesh
            .positions
            .iter()
            .map(|p| it.model.transform_point3(Vec3::from(*p)))
            .collect();
        for t in it.mesh.indices.as_chunks::<3>().0 {
            let (Some(&a), Some(&b), Some(&c)) = (
                world.get(t[0] as usize),
                world.get(t[1] as usize),
                world.get(t[2] as usize),
            ) else {
                continue;
            };
            tris.push(Tri {
                v: [a, b, c],
                center: (a + b + c) / 3.0,
                material,
            });
        }
    }
    let mut nodes: Vec<(Aabb, u32, u32)> = Vec::new();
    let mut order: Vec<usize> = (0..tris.len()).collect();
    if !tris.is_empty() {
        nodes.push((Aabb::EMPTY, 0, 0));
        // (node, first, count) still to split.
        let mut todo = vec![(0usize, 0usize, tris.len())];
        while let Some((node, first, count)) = todo.pop() {
            let mut bounds = Aabb::EMPTY;
            let mut centers = Aabb::EMPTY;
            for &i in &order[first..first + count] {
                for v in tris[i].v {
                    bounds.grow(v);
                }
                centers.grow(tris[i].center);
            }
            nodes[node].0 = bounds;
            let leaf = |nodes: &mut Vec<(Aabb, u32, u32)>| {
                nodes[node].1 = first as u32;
                nodes[node].2 = count as u32;
            };
            if count <= LEAF {
                leaf(&mut nodes);
                continue;
            }
            let extent = centers.hi - centers.lo;
            let axis = if extent.x >= extent.y && extent.x >= extent.z {
                0
            } else if extent.y >= extent.z {
                1
            } else {
                2
            };
            if extent[axis] <= 1e-9 {
                leaf(&mut nodes);
                continue;
            }
            // The split among the bins' boundaries that costs least (surface areas).
            let bin_of = |c: Vec3| {
                (((c[axis] - centers.lo[axis]) / extent[axis] * BINS as f32) as usize).min(BINS - 1)
            };
            let mut bins = [(Aabb::EMPTY, 0usize); BINS];
            for &i in &order[first..first + count] {
                let b = &mut bins[bin_of(tris[i].center)];
                for v in tris[i].v {
                    b.0.grow(v);
                }
                b.1 += 1;
            }
            let mut best = (f32::MAX, 0usize);
            for split in 1..BINS {
                let (mut l, mut r) = (Aabb::EMPTY, Aabb::EMPTY);
                let (mut nl, mut nr) = (0, 0);
                for b in &bins[..split] {
                    if b.1 > 0 {
                        l.join(&b.0);
                        nl += b.1;
                    }
                }
                for b in &bins[split..] {
                    if b.1 > 0 {
                        r.join(&b.0);
                        nr += b.1;
                    }
                }
                if nl == 0 || nr == 0 {
                    continue;
                }
                let cost = l.area() * nl as f32 + r.area() * nr as f32;
                if cost < best.0 {
                    best = (cost, split);
                }
            }
            if best.0 >= bounds.area() * count as f32 {
                leaf(&mut nodes);
                continue;
            }
            let part = &mut order[first..first + count];
            let mut left = 0;
            for k in 0..part.len() {
                if bin_of(tris[part[k]].center) < best.1 {
                    part.swap(k, left);
                    left += 1;
                }
            }
            let child = nodes.len();
            nodes.push((Aabb::EMPTY, 0, 0));
            nodes.push((Aabb::EMPTY, 0, 0));
            nodes[node].1 = child as u32;
            nodes[node].2 = 0;
            todo.push((child, first, left));
            todo.push((child + 1, first + left, count - left));
        }
    }
    SceneBvh {
        nodes: nodes
            .iter()
            .map(|(b, a, n)| {
                [
                    b.lo.x,
                    b.lo.y,
                    b.lo.z,
                    f32::from_bits(*a),
                    b.hi.x,
                    b.hi.y,
                    b.hi.z,
                    f32::from_bits(*n),
                ]
            })
            .collect(),
        triangles: order
            .iter()
            .map(|&i| {
                let t = &tris[i];
                let (e1, e2) = (t.v[1] - t.v[0], t.v[2] - t.v[0]);
                [
                    t.v[0].x,
                    t.v[0].y,
                    t.v[0].z,
                    f32::from_bits(t.material),
                    e1.x,
                    e1.y,
                    e1.z,
                    0.0,
                    e2.x,
                    e2.y,
                    e2.z,
                    0.0,
                ]
            })
            .collect(),
        materials,
        signature: signature(items),
    }
}

/// A ray against one triangle (Möller and Trumbore): how far along it meets it.
fn hit_triangle(t: &[f32; 12], o: Vec3, d: Vec3) -> Option<f32> {
    let v0 = Vec3::new(t[0], t[1], t[2]);
    let e1 = Vec3::new(t[4], t[5], t[6]);
    let e2 = Vec3::new(t[8], t[9], t[10]);
    let p = d.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-12 {
        return None;
    }
    let inv = 1.0 / det;
    let s = o - v0;
    let u = s.dot(p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = s.cross(e1);
    let v = d.dot(q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let dist = e2.dot(q) * inv;
    (dist > 1e-5).then_some(dist)
}

fn hit_box(n: &[f32; 8], o: Vec3, inv: Vec3, tmax: f32) -> Option<f32> {
    let lo = (Vec3::new(n[0], n[1], n[2]) - o) * inv;
    let hi = (Vec3::new(n[4], n[5], n[6]) - o) * inv;
    let near = lo.min(hi).max_element().max(0.0);
    let far = lo.max(hi).min_element().min(tmax);
    (near <= far).then_some(near)
}

impl SceneBvh {
    /// The nearest triangle a ray meets (as the shaders find it): how far, and which.
    pub fn trace(&self, o: Vec3, d: Vec3, tmax: f32) -> Option<(f32, usize)> {
        if self.nodes.is_empty() {
            return None;
        }
        let inv = Vec4::from((d, 1.0)).truncate().recip();
        let mut best: Option<(f32, usize)> = None;
        let mut stack = vec![0usize];
        while let Some(i) = stack.pop() {
            let n = &self.nodes[i];
            let limit = best.map_or(tmax, |b| b.0);
            if hit_box(n, o, inv, limit).is_none() {
                continue;
            }
            let (a, count) = (n[3].to_bits() as usize, n[7].to_bits() as usize);
            if count == 0 {
                stack.push(a);
                stack.push(a + 1);
                continue;
            }
            for k in a..a + count {
                if let Some(t) = hit_triangle(&self.triangles[k], o, d)
                    && t < best.map_or(tmax, |b| b.0)
                {
                    best = Some((t, k));
                }
            }
        }
        best
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Material;
    use glam::Mat4;

    /// A compressed image (as built games have them: no pixels of their own) averages to its
    /// colour, as its pixels would, not to white.
    #[test]
    fn compressed_images_average_to_their_colour() {
        let green = umbara_assets::ImageData {
            width: 256,
            height: 128,
            rgba: [30, 160, 40, 255].repeat(256 * 128),
            bc: None,
            hdr: Vec::new(),
        };
        let Some(bc) = green.to_bc_with(
            umbara_assets::TextureKind::Color,
            umbara_assets::TextureCompression::Normal,
        ) else {
            unreachable!("it compresses");
        };
        let packed = umbara_assets::ImageData {
            rgba: Vec::new(),
            bc: Some(Arc::new(bc)),
            ..green.clone()
        };
        let (a, b) = (average(&green), average(&packed));
        assert!(a.distance(b) < 0.02, "{a} from its pixels, {b} compressed");
        assert!(b.x < 0.1 && b.y > 0.3, "green, not white: {b}");
    }

    fn cubes(n: usize) -> Vec<DrawItem> {
        let Some(cube) = umbara_assets::mesh::builtin("cube") else {
            unreachable!()
        };
        let material = Arc::new(Material::default());
        (0..n)
            .map(|i| {
                let f = i as f32;
                DrawItem {
                    mesh_key: "builtin:cube".into(),
                    mesh: cube.clone(),
                    material: material.clone(),
                    light: None,
                    lightmap: None,
                    model: Mat4::from_translation(Vec3::new(
                        (f * 1.7).sin() * 6.0,
                        (f * 0.9).cos() * 3.0,
                        (f * 2.3).sin() * 6.0,
                    )) * Mat4::from_rotation_y(f),
                    prev_model: Mat4::IDENTITY,
                    tint: [1.0; 4],
                    cast_shadows: true,
                    receive_shadows: true,
                    receive_decals: true,
                    id: i as u32 + 1,
                    skin: None,
                    shadow_only: false,
                    layer: 0,
                }
            })
            .collect()
    }

    /// Rays through the hierarchy meet what testing every triangle meets.
    #[test]
    fn the_hierarchy_finds_what_every_triangle_would() {
        let items = cubes(60);
        let bvh = build(&items);
        assert_eq!(bvh.triangles.len(), 60 * 12);
        assert_eq!(bvh.materials.len(), 1);
        let mut seed = 1u32;
        let mut rnd = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0
        };
        let mut hits = 0;
        for _ in 0..500 {
            let o = Vec3::new(rnd(), rnd(), rnd()) * 10.0;
            let d = Vec3::new(rnd(), rnd(), rnd()).normalize_or(Vec3::X);
            let brute = bvh
                .triangles
                .iter()
                .enumerate()
                .filter_map(|(k, t)| hit_triangle(t, o, d).map(|t| (t, k)))
                .min_by(|a, b| a.0.total_cmp(&b.0));
            let found = bvh.trace(o, d, 1e9);
            assert_eq!(found.map(|f| f.0.to_bits()), brute.map(|b| b.0.to_bits()));
            hits += usize::from(found.is_some());
        }
        assert!(hits > 20, "{hits}");
        // Changed when something moves, not otherwise.
        let mut moved = items.clone();
        assert_eq!(signature(&moved), bvh.signature);
        moved[3].model = Mat4::from_translation(Vec3::Y * 9.0);
        assert_ne!(signature(&moved), bvh.signature);
    }
}
