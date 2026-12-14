//! A bounding volume hierarchy over a scene's triangles, for rays traced on the GPU in compute
//! shaders (`shaders/rt.wgsl`): no ray-tracing hardware needed, so it runs wherever compute
//! does (the browser too). Built on the CPU with binned surface-area heuristics, flattened
//! into nodes the shaders walk with a small stack.
//!
//! Each triangle keeps a material: its surface's colour (the material's, its tint and the
//! average of its base map; a project shader's, its main colour and texture) and glow. What's
//! traced is opaque and not skinned (characters are left out); transparent surfaces let rays
//! through. A cut-out surface (leaves, grass cards) is met only where its picture is: its
//! triangles keep their texture coordinates and its picture's coverage ([`MASK_SIDE`] square),
//! as the shaders read them ([`SceneBvh`]). Impostors are left out: their cards turn to face
//! the camera as they're drawn, so where they'd be met depends on who looks. A project
//! shader's outline is its alpha map's red ([`ShaderDecl::alpha_texture`]), else its main
//! texture's alpha.
//!
//! [`ShaderDecl::alpha_texture`]: umbara_assets::shader::ShaderDecl::alpha_texture

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use glam::{Vec3, Vec4};

use crate::types::DrawItem;
use umbara_assets::ImageData;

/// Triangles a leaf holds at most.
const LEAF: usize = 4;
/// Bins the split is chosen among, along the widest axis.
const BINS: usize = 12;
/// A cut-out picture's coverage: this many cells a side, each met or not.
pub const MASK_SIDE: usize = 512;
/// Coverage bits a float holds (as a whole number: exact, whatever the GPU does with
/// unusual bit patterns).
const MASK_BITS: usize = 16;
/// Material records ([f32; 8]) one coverage takes.
pub(crate) const MASK_RECORDS: usize = MASK_SIDE * MASK_SIDE / MASK_BITS / 8;

/// A built hierarchy, as the shaders read it.
#[derive(Clone, Debug, Default)]
pub struct SceneBvh {
    /// Each node: its box's corners and, as bits, its first child (or first triangle) and
    /// how many triangles it holds (0: an inner node, its children side by side).
    pub nodes: Vec<[f32; 8]>,
    /// Each triangle: a corner (w: its material, as bits) and its two edges from it (the
    /// first's w: a cut-out triangle's texture record, as bits; 0: none). After the triangles
    /// the leaves point at, the cut-out ones' texture records: the corners' texture
    /// coordinates (xy, zw of the first four, xy of the next) and, as bits, where its
    /// coverage starts among the materials (the sixth).
    pub triangles: Vec<[f32; 12]>,
    /// Each material: linear colour and glow, and the light probes' light round its item
    /// (their first band: red and green as two halves in the colour's w, as bits, blue in the
    /// glow's w; that w below 0: none). After them, the cut-out
    /// pictures' coverages: [`MASK_SIDE`] rows of as many cells, [`MASK_BITS`] cells a float
    /// (its whole number's bits, the first cell the lowest), row after row.
    pub materials: Vec<[f32; 8]>,
    /// What it was built from (its items' meshes, places and materials): built again when
    /// that changes.
    pub signature: u64,
}

/// What a set of items traces as: changes when a mesh, a place or a material does.
pub fn signature(items: &[DrawItem]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for it in items.iter().filter(|i| traced(i)) {
        // By address, and by what tells one apart from another made where a freed one was
        // (an edited material, a mesh imported again).
        (Arc::as_ptr(&it.mesh) as usize).hash(&mut h);
        it.mesh.revision.hash(&mut h);
        (it.mesh.positions.len(), it.mesh.indices.len()).hash(&mut h);
        [it.mesh.min.to_array(), it.mesh.max.to_array()]
            .map(|v| v.map(f32::to_bits))
            .hash(&mut h);
        (Arc::as_ptr(&it.material) as usize).hash(&mut h);
        it.material.key.hash(&mut h);
        for v in it.model.to_cols_array() {
            v.to_bits().hash(&mut h);
        }
        for v in it.tint {
            v.to_bits().hash(&mut h);
        }
    }
    h.finish()
}

/// Whether rays meet the item: opaque, not skinned, not only a shadow, not an impostor's card.
pub(crate) fn traced(it: &DrawItem) -> bool {
    !it.material.blended()
        && it.skin.is_none()
        && !it.shadow_only
        && *it.mesh_key != *"builtin:impostor"
}

/// What an item's surface traces as: its colour (its picture's left to [`average`]), its glow,
/// its picture, and where it's cut out (`None`: it all shows).
struct Look {
    color: Vec3,
    glow: Vec3,
    map: Option<Arc<ImageData>>,
    cut: Option<Cut>,
}

/// A [`Cut`]'s picture, channel and alpha, as a key.
pub(crate) type CutKey = (usize, usize, u32);

/// Where a cut-out surface shows: where a picture's channel (alpha, or an outline's red)
/// reaches `at` (from 0 to 1).
#[derive(Clone)]
struct Cut {
    image: Arc<ImageData>,
    channel: usize,
    at: f32,
}

impl Cut {
    /// What its coverage is kept by.
    fn key(&self) -> CutKey {
        (
            Arc::as_ptr(&self.image) as usize,
            self.channel,
            self.at.to_bits(),
        )
    }
}

fn look(it: &DrawItem) -> Look {
    let m = &it.material;
    let tint = Vec4::from(it.tint);
    let texture = |c: &crate::custom::CustomMaterial, name: &str| {
        let i = c.shader.textures().position(|p| p.name == name)?;
        c.textures.get(i)?.as_ref().map(|t| t.image.clone())
    };
    // A project shader's: its main colour and texture (as an impostor's capture takes them),
    // its outline its alpha map's red (a texture of that role), else its main texture's alpha.
    let (color, map, outline) = match &m.custom {
        Some(c) => {
            let decl = &c.shader;
            let color = decl
                .main_color()
                .and_then(|name| decl.packed_vec4(&c.props, name))
                .map_or(Vec4::ONE, Vec4::from);
            let map = decl.main_texture().and_then(|name| texture(c, name));
            let outline = match decl.alpha_texture() {
                Some(name) => texture(c, name).map(|img| (img, 0)),
                None => map.clone().map(|img| (img, 3)),
            };
            (color, map, outline)
        }
        None => {
            let map = m.base_map.as_ref().map(|t| t.image.clone());
            (
                Vec4::from(m.base_color),
                map.clone(),
                map.map(|img| (img, 3)),
            )
        }
    };
    let color = color * tint;
    // Shown where the outline times the colour's alpha reaches the cutoff.
    let cut = outline
        .filter(|_| m.surface == crate::types::Surface::Cutout)
        .map(|(image, channel)| Cut {
            image,
            channel,
            at: m.cutoff / color.w.max(1e-4),
        })
        .filter(|c| c.at > 0.0);
    Look {
        color: color.truncate(),
        glow: Vec3::from(m.emission),
        map,
        cut,
    }
}

/// The image's pixels, or (block-compressed, as built games have them: no pixels of their
/// own) those of its level about `side` pixels across, decoded.
fn pixels(image: &ImageData, side: u32) -> std::borrow::Cow<'_, ImageData> {
    match &image.bc {
        Some(bc) if image.rgba.is_empty() => {
            // The level about `side` pixels across (at least a block's 4).
            let top = image.width.max(image.height).max(1);
            let level = (top / side).max(1).ilog2() as usize;
            let level = level.min(bc.levels.len().saturating_sub(1));
            std::borrow::Cow::Owned(image.decoded_level(level))
        }
        _ => std::borrow::Cow::Borrowed(image),
    }
}

/// A cut-out surface's coverage: [`MASK_SIDE`] square, a cell met where its picture's
/// channel, over the pixels in it, averages to `cut.at` or more; packed as
/// [`SceneBvh::materials`] keeps it.
fn coverage(cut: &Cut) -> Vec<[f32; 8]> {
    let image = pixels(&cut.image, MASK_SIDE as u32 * 2);
    let (w, h) = (image.width as usize, image.height as usize);
    let px = image.rgba.as_chunks::<4>().0;
    let mut words = vec![0u32; MASK_SIDE * MASK_SIDE / MASK_BITS];
    if w == 0 || h == 0 || px.len() < w * h {
        words.fill((1 << MASK_BITS) - 1);
    } else {
        let span = |c: usize, n: usize| {
            let lo = c * n / MASK_SIDE;
            (lo, ((c + 1) * n / MASK_SIDE).max(lo + 1))
        };
        for cy in 0..MASK_SIDE {
            let (y0, y1) = span(cy, h);
            for cx in 0..MASK_SIDE {
                let (x0, x1) = span(cx, w);
                // At most 4 x 4 of the pixels in the cell.
                let (sx, sy) = ((x1 - x0).div_ceil(4), (y1 - y0).div_ceil(4));
                let (mut sum, mut n) = (0.0, 0.0);
                for y in (y0..y1.min(h)).step_by(sy.max(1)) {
                    for x in (x0..x1.min(w)).step_by(sx.max(1)) {
                        sum += f32::from(px[y * w + x][cut.channel]) / 255.0;
                        n += 1.0;
                    }
                }
                if n > 0.0 && sum / n >= cut.at {
                    let bit = cy * MASK_SIDE + cx;
                    words[bit / MASK_BITS] |= 1 << (bit % MASK_BITS);
                }
            }
        }
    }
    words
        .as_chunks::<8>()
        .0
        .iter()
        .map(|c| c.map(|w| w as f32))
        .collect()
}

/// Cut out, of the pixels that show (where `cut`'s picture, laid over this one, says so).
fn average(image: &ImageData, cut: Option<&Cut>) -> Vec3 {
    let image = pixels(image, 64);
    let px = image.rgba.as_chunks::<4>().0;
    if px.is_empty() {
        return Vec3::ONE;
    }
    let outline = cut.map(|c| (pixels(&c.image, 64), c.channel, c.at));
    let shows = |i: usize| {
        let Some((o, channel, at)) = &outline else {
            return true;
        };
        let (w, h) = (image.width.max(1) as usize, image.height.max(1) as usize);
        let (ow, oh) = (o.width as usize, o.height as usize);
        let (x, y) = ((i % w) * ow / w, (i / w) * oh / h);
        o.rgba
            .as_chunks::<4>()
            .0
            .get(y * ow + x)
            .is_none_or(|p| f32::from(p[*channel]) / 255.0 >= *at)
    };
    let step = (px.len() / 4096).max(1);
    let mut sum = Vec3::ZERO;
    let mut n = 0.0;
    for (i, p) in px.iter().enumerate().step_by(step) {
        if !shows(i) {
            continue;
        }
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
    if n == 0.0 {
        // Nothing shows: what's there, all the same.
        return average(&image, None);
    }
    sum / n
}

struct Tri {
    v: [Vec3; 3],
    center: Vec3,
    material: u32,
    /// Cut out: its corners' texture coordinates and its picture's coverage (which).
    cut: Option<([glam::Vec2; 3], u32)>,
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

/// An item's material record, by its material, tint and light probes (as pointers and bits).
pub(crate) type MaterialKey = (usize, [u32; 4], usize);

/// What tells `it`'s material record apart: its material, tint and light probes.
pub(crate) fn material_key(it: &DrawItem) -> MaterialKey {
    let light = it.light.as_ref().map_or(0, |l| Arc::as_ptr(l) as usize);
    (
        Arc::as_ptr(&it.material) as usize,
        it.tint.map(f32::to_bits),
        light,
    )
}

/// A cut-out picture's coverage, as [`SceneBvh::materials`] keeps it ([`MASK_RECORDS`]
/// records).
pub(crate) type Coverage = Arc<[[f32; 8]]>;

/// A picture's average, by the picture and where it's cut out.
type AverageKey = (usize, Option<CutKey>);

/// What items' surfaces trace as, each picture's worked out once (its average, a cut-out one's
/// coverage: slow over a big picture) and kept, with the picture (so no other is made where it
/// was), until [`Surfaces::forget_before`].
#[derive(Default)]
pub(crate) struct Surfaces {
    /// By picture and where it's cut out: the average, the picture, when it was last asked for.
    averages: HashMap<AverageKey, (Vec3, Arc<ImageData>, u64)>,
    coverages: HashMap<CutKey, (Coverage, Arc<ImageData>, u64)>,
}

/// An item's surface as rays read it: its material record, and where it's cut out its
/// picture's coverage (and what tells that apart).
pub(crate) struct Surface {
    pub record: [f32; 8],
    pub coverage: Option<(CutKey, Coverage)>,
}

impl Surfaces {
    /// `it`'s surface (`tick`: now, for [`Surfaces::forget_before`]).
    pub(crate) fn of(&mut self, it: &DrawItem, tick: u64) -> Surface {
        let look = look(it);
        let map = look.map.as_ref().map_or(Vec3::ONE, |img| {
            let e = self
                .averages
                .entry((Arc::as_ptr(img) as usize, look.cut.as_ref().map(Cut::key)))
                .or_insert_with(|| (average(img, look.cut.as_ref()), img.clone(), tick));
            e.2 = tick;
            e.0
        });
        let coverage = look.cut.as_ref().map(|cut| {
            let e = self
                .coverages
                .entry(cut.key())
                .or_insert_with(|| (coverage(cut).into(), cut.image.clone(), tick));
            e.2 = tick;
            (cut.key(), e.0.clone())
        });
        let c = look.color * map;
        let (rg, b) = probe_ambient(it);
        Surface {
            record: [c.x, c.y, c.z, rg, look.glow.x, look.glow.y, look.glow.z, b],
            coverage,
        }
    }

    /// Forgets the pictures not asked for since `tick`.
    pub(crate) fn forget_before(&mut self, tick: u64) {
        self.averages.retain(|_, e| e.2 >= tick);
        self.coverages.retain(|_, e| e.2 >= tick);
    }
}

/// The hierarchy over `items`' triangles in the world.
pub fn build(items: &[DrawItem]) -> SceneBvh {
    let mut materials: Vec<[f32; 8]> = Vec::new();
    // Each material (by its item's material, tint and light probes): its record and its
    // coverage.
    let mut by_material: HashMap<MaterialKey, (u32, Option<u32>)> = HashMap::new();
    let mut surfaces = Surfaces::default();
    // Each coverage's place among the masks.
    let mut coverages: HashMap<CutKey, u32> = HashMap::new();
    let mut masks: Vec<[f32; 8]> = Vec::new();
    let mut tris: Vec<Tri> = Vec::new();
    for it in items.iter().filter(|i| traced(i)) {
        let m = &it.material;
        let (material, mask) = *by_material.entry(material_key(it)).or_insert_with(|| {
            let surface = surfaces.of(it, 0);
            let mask = surface.coverage.map(|(key, words)| {
                *coverages.entry(key).or_insert_with(|| {
                    masks.extend_from_slice(&words);
                    (masks.len() / MASK_RECORDS - 1) as u32
                })
            });
            materials.push(surface.record);
            ((materials.len() - 1) as u32, mask)
        });
        // Cut out: its texture coordinates, as the material lays its picture.
        let uvs = &it.mesh.uvs;
        let mask = mask.filter(|_| uvs.len() >= it.mesh.positions.len());
        let (tiling, offset) = (glam::Vec2::from(m.tiling), glam::Vec2::from(m.offset));
        let uv = |i: u32| glam::Vec2::from(uvs[i as usize]) * tiling + offset;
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
            // A NaN or infinite corner (a script's bad value) splits nowhere: left out.
            if !(a.is_finite() && b.is_finite() && c.is_finite()) {
                continue;
            }
            tris.push(Tri {
                v: [a, b, c],
                center: (a + b + c) / 3.0,
                material,
                cut: mask.map(|k| ([uv(t[0]), uv(t[1]), uv(t[2])], k)),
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
            // No split found, or none cheaper than a leaf.
            if best.1 == 0 || best.0 >= bounds.area() * count as f32 {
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
            // A side left empty would be split again as it is, forever.
            if left == 0 || left == count {
                leaf(&mut nodes);
                continue;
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
        triangles: {
            // The cut-out triangles' texture records after the triangles, in their order.
            let masks_at = materials.len();
            let mut records = Vec::new();
            let mut out: Vec<[f32; 12]> = order
                .iter()
                .map(|&i| {
                    let t = &tris[i];
                    let (e1, e2) = (t.v[1] - t.v[0], t.v[2] - t.v[0]);
                    let record = t.cut.map_or(0, |(uv, k)| {
                        records.push([
                            uv[0].x,
                            uv[0].y,
                            uv[1].x,
                            uv[1].y,
                            uv[2].x,
                            uv[2].y,
                            f32::from_bits((masks_at + k as usize * MASK_RECORDS) as u32),
                            0.0,
                            0.0,
                            0.0,
                            0.0,
                            0.0,
                        ]);
                        (tris.len() + records.len() - 1) as u32
                    });
                    [
                        t.v[0].x,
                        t.v[0].y,
                        t.v[0].z,
                        f32::from_bits(t.material),
                        e1.x,
                        e1.y,
                        e1.z,
                        f32::from_bits(record),
                        e2.x,
                        e2.y,
                        e2.z,
                        0.0,
                    ]
                })
                .collect();
            out.extend(records);
            out
        },
        materials: {
            let mut all = materials;
            all.extend(masks);
            all
        },
        signature: signature(items),
    }
}

/// The light probes' light round `it` as traced reflections light it where they meet it (the
/// first band of their harmonics, the same from every side), packed for its material record:
/// red and green as halves (bits), blue; blue -1 if it has none.
fn probe_ambient(it: &DrawItem) -> (f32, f32) {
    let Some(sh) = &it.light else {
        return (0.0, -1.0);
    };
    let c = Vec3::new(sh[0], sh[1], sh[2]).max(Vec3::ZERO) * 0.282_095;
    let rg = u32::from(half::f16::from_f32(c.x).to_bits())
        | u32::from(half::f16::from_f32(c.y).to_bits()) << 16;
    (f32::from_bits(rg), c.z)
}

/// The light probes' light a material record keeps ([`probe_ambient`]), if any.
#[cfg(test)]
fn record_ambient(m: &[f32; 8]) -> Option<Vec3> {
    (m[7] >= 0.0).then(|| {
        let bits = m[3].to_bits();
        Vec3::new(
            half::f16::from_bits(bits as u16).to_f32(),
            half::f16::from_bits((bits >> 16) as u16).to_f32(),
            m[7],
        )
    })
}

/// A ray against one triangle (Möller and Trumbore): how far along it meets it, and where
/// (its weights of the second and third corners).
fn hit_triangle(t: &[f32; 12], o: Vec3, d: Vec3) -> Option<(f32, f32, f32)> {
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
    (dist > 1e-5).then_some((dist, u, v))
}

fn hit_box(n: &[f32; 8], o: Vec3, inv: Vec3, tmax: f32) -> Option<f32> {
    let lo = (Vec3::new(n[0], n[1], n[2]) - o) * inv;
    let hi = (Vec3::new(n[4], n[5], n[6]) - o) * inv;
    let near = lo.min(hi).max_element().max(0.0);
    let far = lo.max(hi).min_element().min(tmax);
    (near <= far).then_some(near)
}

impl SceneBvh {
    /// Whether triangle `k` shows where a ray meets it (`u`, `v`: the weights of its second
    /// and third corners): its picture's coverage there, if it's cut out (as `rt_shows`).
    pub fn shows(&self, k: usize, u: f32, v: f32) -> bool {
        let record = self.triangles[k][7].to_bits() as usize;
        let Some(r) = self.triangles.get(record).filter(|_| record > 0) else {
            return true;
        };
        let uv = glam::Vec2::new(r[0], r[1]) * (1.0 - u - v)
            + glam::Vec2::new(r[2], r[3]) * u
            + glam::Vec2::new(r[4], r[5]) * v;
        let cell = (uv - uv.floor()) * MASK_SIDE as f32;
        let (x, y) = (
            (cell.x as usize).min(MASK_SIDE - 1),
            (cell.y as usize).min(MASK_SIDE - 1),
        );
        let bit = y * MASK_SIDE + x;
        let word = bit / MASK_BITS;
        let start = r[6].to_bits() as usize;
        self.materials
            .get(start + word / 8)
            .is_some_and(|m| (m[word % 8] as u32 >> (bit % MASK_BITS)) & 1 == 1)
    }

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
                if let Some((t, u, v)) = hit_triangle(&self.triangles[k], o, d)
                    && t < best.map_or(tmax, |b| b.0)
                    && self.shows(k, u, v)
                {
                    best = Some((t, k));
                }
            }
        }
        best
    }
}

#[cfg(test)]
pub(crate) mod tests {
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
        let (a, b) = (average(&green, None), average(&packed, None));
        assert!(a.distance(b) < 0.02, "{a} from its pixels, {b} compressed");
        assert!(b.x < 0.1 && b.y > 0.3, "green, not white: {b}");
    }

    pub(crate) fn cubes(n: usize) -> Vec<DrawItem> {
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
                    light_layers: u8::MAX,
                    probe_anchor: None,
                }
            })
            .collect()
    }

    /// A plane of `material` at height `y` (10 m square, its texture across it once).
    fn plane_of(material: Material, y: f32, id: u32) -> DrawItem {
        let Some(plane) = umbara_assets::mesh::builtin("plane") else {
            unreachable!()
        };
        let mut it = cubes(1).remove(0);
        it.mesh_key = "builtin:plane".into();
        it.mesh = plane;
        it.material = Arc::new(material);
        it.model = Mat4::from_translation(Vec3::Y * y);
        it.id = id;
        it
    }

    /// An object with a NaN or infinite corner (a script's bad value) is left out, not split
    /// forever: the rest is built and traced as without it.
    #[test]
    fn non_finite_objects_are_left_out() {
        let mut bad = cubes(1).remove(0);
        bad.model = Mat4::from_translation(Vec3::new(f32::INFINITY, 0.0, 0.0));
        let mut nan = cubes(1).remove(0);
        nan.model = Mat4::from_scale(Vec3::splat(f32::NAN));
        let mut items = cubes(40);
        let good = build(&items).triangles.len();
        items.push(bad);
        items.push(nan);
        assert_eq!(build(&items).triangles.len(), good);
    }

    /// A project shader's material, its properties as they start.
    fn custom(shader: &str) -> crate::custom::CustomMaterial {
        let Some(decl) = umbara_assets::shader::ShaderDecl::builtin(shader) else {
            unreachable!("{shader}")
        };
        let props = decl.pack(&umbara_assets::shader::defaults(&decl));
        let n = decl.textures().count();
        crate::custom::CustomMaterial::new(Arc::new(decl), props, vec![None; n], Vec::new())
    }

    /// A 10 m leaf at height `y`: cut out, its left half (x below 0) see-through red, its right
    /// half green.
    pub(crate) fn leaf(y: f32, id: u32) -> DrawItem {
        let image = umbara_assets::ImageData {
            width: 4,
            height: 2,
            rgba: [
                [255, 0, 0, 0],
                [255, 0, 0, 0],
                [0, 255, 0, 255],
                [0, 255, 0, 255],
            ]
            .repeat(2)
            .concat(),
            bc: None,
            hdr: Vec::new(),
        };
        let leaf = Material {
            key: "leaf".into(),
            surface: crate::types::Surface::Cutout,
            cutoff: 0.5,
            base_map: Some(crate::types::Texture {
                key: "leaf".into(),
                image: Arc::new(image),
                import: Default::default(),
            }),
            ..Default::default()
        };
        plane_of(leaf, y, id)
    }

    /// A cut-out surface (a leaf, a grass card) is met only where its picture shows: rays
    /// pass its transparent half and meet its opaque one, and it's the colour of what shows.
    /// An impostor's card isn't met at all; a project shader's surface is its main colour, and
    /// its outline its alpha map's red when it has one.
    #[test]
    fn cut_out_surfaces_are_met_where_they_show() {
        let card = Material {
            key: "card".into(),
            custom: Some(custom(umbara_assets::shader::IMPOSTOR)),
            surface: crate::types::Surface::Cutout,
            ..Default::default()
        };
        let ground = Material {
            key: "ground".into(),
            custom: Some(custom("builtin:terrain")),
            ..Default::default()
        };
        let mut card = plane_of(card, -1.0, 2);
        card.mesh_key = "builtin:impostor".into();
        let items = [leaf(0.0, 1), card, plane_of(ground, -2.0, 3)];
        let bvh = build(&items);
        let down = |x: f32| {
            bvh.trace(Vec3::new(x, 1.0, 0.3), Vec3::NEG_Y, 1e9)
                .map(|(t, k)| (t, bvh.triangles[k][3].to_bits() as usize))
        };
        // The opaque half (u above a half: x above 0) is met; the other lets the ray down past
        // the card to the ground.
        for x in [0.5, 2.0, 4.5] {
            assert_eq!(down(x).map(|h| h.1), Some(0), "x {x}");
            assert_eq!(
                down(-x).map(|h| (h.0.round(), h.1)),
                Some((3.0, 1)),
                "x {}",
                -x
            );
        }
        // The leaf the colour of what shows (green, not half red); the ground its first
        // layer's colour, linear.
        let leaf = Vec3::from_slice(&bvh.materials[0][..3]);
        assert!(leaf.distance(Vec3::Y) < 1e-3, "{leaf}");
        let ground = Vec3::from_slice(&bvh.materials[1][..3]);
        let layer = Vec3::new(0.45, 0.62, 0.3).map(umbara_assets::shader::srgb_to_linear);
        assert!(ground.distance(layer) < 1e-3, "{ground} {layer}");
        // Opaque, nothing to look up: no texture records.
        assert_eq!(build(&items[2..]).triangles.len(), 200);

        // A project shader with its outline in an alpha map of its own (its base map opaque,
        // as a JPEG's is): cut out where the map's red is dark, the colour of what shows.
        let decl = umbara_assets::shader::ShaderDecl::parse(
            r#"shader "Outlined" {
    lighting: lit,
    surface: cutout,
}

properties {
    base_map: Texture2D = white,
    alpha_map: Texture2D = white,
    base_color: Color = (1, 1, 1, 1),
}

fn surface(in: SurfaceInput) -> Surface {
    var s = surface_of(in);
    s.color = sample(base_map, in.uv).rgb;
    s.alpha = sample(alpha_map, in.uv).r;
    return s;
}
"#,
        );
        let Ok(decl) = decl else {
            unreachable!("{decl:?}")
        };
        let picture = |rgba: [[u8; 4]; 4]| crate::types::Texture {
            key: "p".into(),
            image: Arc::new(umbara_assets::ImageData {
                width: 4,
                height: 1,
                rgba: rgba.concat(),
                bc: None,
                hdr: Vec::new(),
            }),
            import: Default::default(),
        };
        let red_green = picture([
            [255, 0, 0, 255],
            [255, 0, 0, 255],
            [0, 255, 0, 255],
            [0, 255, 0, 255],
        ]);
        let outline = picture([
            [0, 0, 0, 255],
            [0, 0, 0, 255],
            [255, 255, 255, 255],
            [255, 255, 255, 255],
        ]);
        let props = decl.pack(&umbara_assets::shader::defaults(&decl));
        let outlined = Material {
            key: "outlined".into(),
            surface: crate::types::Surface::Cutout,
            cutoff: 0.5,
            custom: Some(crate::custom::CustomMaterial::new(
                Arc::new(decl),
                props,
                vec![Some(red_green), Some(outline)],
                Vec::new(),
            )),
            ..Default::default()
        };
        let items = [plane_of(outlined, 0.0, 1), items[2].clone()];
        let bvh = build(&items);
        let down = |x: f32| {
            bvh.trace(Vec3::new(x, 1.0, 0.3), Vec3::NEG_Y, 1e9)
                .map(|(_, k)| bvh.triangles[k][3].to_bits())
        };
        assert_eq!((down(2.0), down(-2.0)), (Some(0), Some(1)));
        let shown = Vec3::from_slice(&bvh.materials[0][..3]);
        assert!(shown.distance(Vec3::Y) < 1e-3, "{shown}");
    }

    /// What's lit by light probes keeps their light in its material record, for traced
    /// reflections to light it by; what isn't, none. The same material lit otherwise is
    /// another record.
    #[test]
    fn materials_keep_their_light_probes_light() {
        let mut items = cubes(3);
        let mut sh = [0.0f32; crate::light_probes::SH];
        sh[..3].copy_from_slice(&[2.0, 1.0, 0.5]);
        items[1].light = Some(Arc::new(sh));
        let bvh = build(&items);
        // The two unlit cubes share one; the lit one has its own.
        assert_eq!(bvh.materials.len(), 2);
        let kept: Vec<Option<Vec3>> = bvh.materials.iter().map(record_ambient).collect();
        assert!(kept.contains(&None), "{kept:?}");
        let expected = Vec3::new(2.0, 1.0, 0.5) * 0.282_095;
        assert!(
            kept.iter()
                .flatten()
                .any(|lit| lit.distance(expected) < 2e-3),
            "{kept:?} {expected}"
        );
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
                .filter_map(|(k, t)| hit_triangle(t, o, d).map(|t| (t.0, k)))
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

    /// A mesh or material made where a freed one was (the same address, the same revision)
    /// still builds again when it isn't the same.
    #[test]
    fn signatures_tell_a_mesh_made_in_a_freed_ones_place() {
        let mut items = cubes(1);
        items[0].mesh = Arc::new((*items[0].mesh).clone());
        let before = signature(&items);
        let Some(mesh) = Arc::get_mut(&mut items[0].mesh) else {
            unreachable!("its own")
        };
        mesh.indices.truncate(mesh.indices.len() - 3);
        assert_ne!(signature(&items), before, "fewer triangles");
        let Some(mesh) = Arc::get_mut(&mut items[0].mesh) else {
            unreachable!("its own")
        };
        mesh.max += Vec3::X;
        let grown = signature(&items);
        assert_ne!(grown, before, "bigger");
        let mut material = (*items[0].material).clone();
        material.key = "another".into();
        items[0].material = Arc::new(material);
        assert_ne!(signature(&items), grown, "another material");
    }
}
