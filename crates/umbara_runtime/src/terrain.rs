//! Terrains drawn: each terrain's data (`.uterrain`) loaded into the shared registry
//! ([`umbara_scene::terrain`]), made into a mesh (`gen:terrain:<entity>`, its normals measured
//! across seams into the terrains beside it), a splat map (`gen:terrain-splat:<data>`) and a
//! material of the built-in Terrain shader (`gen:terrain-mat:<data>`), its layers' pictures
//! laid in the world's coordinates (the same across terrains). Made again when its data, or
//! a neighbour's, changes.

use std::collections::{BTreeMap, HashMap};

use umbara_assets::shader::PropertyValue;
use umbara_assets::{
    AssetCache, AssetSource, ImageData, MaterialData, MeshData, SurfaceMode, TextureFilter,
    TextureImport, TextureKind, generated,
};
use umbara_scene::Scene;
use umbara_scene::components::{EntityId, MaterialRef, MeshRef, MeshRenderer, Terrain};
use umbara_scene::terrain::{self, TerrainData, TerrainSet, Tile};

pub fn mesh_name(id: EntityId) -> String {
    format!("gen:terrain:{}", id.0)
}

pub fn material_name(guid: &str) -> String {
    format!("gen:terrain-mat:{guid}")
}

pub fn splat_name(guid: &str) -> String {
    format!("gen:terrain-splat:{guid}")
}

/// The data the scene's terrains name (and any other asked for), loaded from `src` where
/// it isn't there yet.
pub fn ensure(scene: &Scene, src: &dyn AssetSource) {
    let mut wanted = terrain::take_wanted();
    for e in scene.active_with::<Terrain>() {
        if let Some(t) = scene.get_ref::<Terrain>(e) {
            let g = t.data.guid();
            if !g.is_empty() && terrain::version(g) == 0 {
                wanted.push(g.to_owned());
            }
        }
    }
    wanted.sort();
    wanted.dedup();
    for g in wanted {
        let data = src
            .load_terrain(&g)
            .and_then(|b| TerrainData::from_bytes(&b))
            // Missing or unreadable: flat ground, so it's seen (and the error with it).
            .unwrap_or_default();
        terrain::provide(&g, data);
    }
}

/// How `e` is drawn if it's a terrain: its mesh and material, as a renderer.
pub fn renderer(scene: &Scene, e: umbara_scene::Entity) -> Option<MeshRenderer> {
    let t = scene.get_ref::<Terrain>(e).filter(|t| t.enabled)?;
    let guid = t.data.guid();
    if guid.is_empty() || terrain::version(guid) == 0 {
        return None;
    }
    Some(MeshRenderer {
        mesh: MeshRef::new(mesh_name(scene.id(e))),
        material: MaterialRef::new(material_name(guid)),
        cast_shadows: t.cast_shadows,
        receive_shadows: true,
        receive_decals: true,
        ..MeshRenderer::default()
    })
}

/// What each terrain's mesh and each data's material were last made from.
#[derive(Default)]
pub struct Terrains {
    meshes: HashMap<EntityId, u64>,
    materials: HashMap<String, u64>,
}

impl Drop for Terrains {
    fn drop(&mut self) {
        // Let go of (another view may still hold them).
        for id in self.meshes.keys() {
            generated::release(&mesh_name(*id));
        }
        for g in self.materials.keys() {
            generated::release(&material_name(g));
            generated::release(&splat_name(g));
        }
    }
}

/// A number for what a tile's mesh is made from: its data, where it is, and its
/// neighbours' data (its edges' normals look into them).
fn mesh_key(set: &TerrainSet, i: usize) -> u64 {
    use std::hash::{Hash, Hasher};
    let t = &set.tiles[i];
    let mut h = std::collections::hash_map::DefaultHasher::new();
    terrain::version(&t.guid).hash(&mut h);
    t.origin.to_array().map(f32::to_bits).hash(&mut h);
    for (j, o) in set.tiles.iter().enumerate() {
        let near = j != i
            && o.origin.x <= t.origin.x + t.size.x + 1e-3
            && o.origin.x + o.size.x >= t.origin.x - 1e-3
            && o.origin.z <= t.origin.z + t.size.z + 1e-3
            && o.origin.z + o.size.z >= t.origin.z - 1e-3;
        if near {
            terrain::version(&o.guid).hash(&mut h);
            o.origin.to_array().map(f32::to_bits).hash(&mut h);
        }
    }
    h.finish()
}

impl Terrains {
    /// Loads what's missing, and makes again the meshes and materials that changed.
    pub fn update(&mut self, scene: &Scene, src: &dyn AssetSource, _cache: &mut AssetCache) {
        let any = !scene.active_with::<Terrain>().is_empty();
        if !any && self.meshes.is_empty() {
            return;
        }
        ensure(scene, src);
        let set = TerrainSet::of(scene);
        let mut seen_meshes = Vec::new();
        let mut seen_data = Vec::new();
        for (i, t) in set.tiles.iter().enumerate() {
            let id = scene.id(t.entity);
            seen_meshes.push(id);
            let key = mesh_key(&set, i);
            if self.meshes.get(&id) != Some(&key) {
                generated::set_mesh(&mesh_name(id), make_mesh(&set, t));
                if self.meshes.insert(id, key).is_none() {
                    generated::hold(&mesh_name(id));
                }
            }
            if seen_data.contains(&t.guid) {
                continue;
            }
            seen_data.push(t.guid.clone());
            let v = terrain::version(&t.guid);
            if self.materials.get(&t.guid) != Some(&v) {
                if let Ok(d) = t.data.read() {
                    generated::set_image(&splat_name(&t.guid), splat_image(&d), splat_import());
                    generated::set_material(&material_name(&t.guid), material(&t.guid, &d));
                }
                if self.materials.insert(t.guid.clone(), v).is_none() {
                    generated::hold(&material_name(&t.guid));
                    generated::hold(&splat_name(&t.guid));
                }
            }
        }
        self.meshes.retain(|id, _| {
            let keep = seen_meshes.contains(id);
            if !keep {
                generated::release(&mesh_name(*id));
            }
            keep
        });
        self.materials.retain(|g, _| {
            let keep = seen_data.contains(g);
            if !keep {
                generated::release(&material_name(g));
                generated::release(&splat_name(g));
            }
            keep
        });
    }
}

/// A tile's mesh: a vertex at each height (meters from its corner), its normals measured
/// across its edges into the terrains beside it.
pub fn make_mesh(set: &TerrainSet, t: &Tile) -> MeshData {
    let Ok(d) = t.data.read() else {
        return MeshData::default();
    };
    let r = d.resolution as usize;
    let s = d.spacing();
    let mut positions = Vec::with_capacity(r * r);
    let mut uvs = Vec::with_capacity(r * r);
    for z in 0..r {
        for x in 0..r {
            positions.push([x as f32 * s.x, d.heights[z * r + x], z as f32 * s.y]);
            uvs.push([x as f32 / (r - 1) as f32, z as f32 / (r - 1) as f32]);
        }
    }
    // A height one step off the grid: from the ground there (a neighbour), or this edge's.
    let h = |x: isize, z: isize| -> f32 {
        if (0..r as isize).contains(&x) && (0..r as isize).contains(&z) {
            return d.heights[z as usize * r + x as usize];
        }
        let wx = t.origin.x + x as f32 * s.x;
        let wz = t.origin.z + z as f32 * s.y;
        let other = set.tiles.iter().find(|o| {
            !std::sync::Arc::ptr_eq(&o.data, &t.data) && {
                wx >= o.origin.x - 1e-4
                    && wx <= o.origin.x + o.size.x + 1e-4
                    && wz >= o.origin.z - 1e-4
                    && wz <= o.origin.z + o.size.z + 1e-4
            }
        });
        match other.and_then(|o| {
            o.data
                .read()
                .ok()
                .map(|od| o.origin.y + od.sample(glam::Vec2::new(wx - o.origin.x, wz - o.origin.z)))
        }) {
            Some(world) => world - t.origin.y,
            None => {
                d.heights
                    [z.clamp(0, r as isize - 1) as usize * r + x.clamp(0, r as isize - 1) as usize]
            }
        }
    };
    let mut normals = Vec::with_capacity(r * r);
    for z in 0..r as isize {
        for x in 0..r as isize {
            let n = glam::Vec3::new(
                (h(x - 1, z) - h(x + 1, z)) / (2.0 * s.x),
                1.0,
                (h(x, z - 1) - h(x, z + 1)) / (2.0 * s.y),
            )
            .normalize();
            normals.push(n.to_array());
        }
    }
    // In blocks of BLOCK × BLOCK squares, each a meshlet (64 vertices at most): the GPU
    // leaves out the blocks out of view or hidden.
    const BLOCK: usize = 7;
    let mut indices = Vec::with_capacity((r - 1) * (r - 1) * 6);
    let mut runs = Vec::new();
    for bz in (0..r - 1).step_by(BLOCK) {
        for bx in (0..r - 1).step_by(BLOCK) {
            let first = indices.len();
            for z in bz..(bz + BLOCK).min(r - 1) {
                for x in bx..(bx + BLOCK).min(r - 1) {
                    let i = (z * r + x) as u32;
                    let (right, up) = (i + 1, i + r as u32);
                    // Counter-clockwise seen from above.
                    indices.extend_from_slice(&[i, up, right, right, up, up + 1]);
                }
            }
            runs.push((indices.len() - first) as u32);
        }
    }
    let mut mesh = MeshData::new(positions, Some(normals), Some(uvs), indices);
    mesh.tangents = vec![[1.0, 0.0, 0.0, 1.0]; r * r];
    if mesh.indices.len() / 3 >= umbara_assets::mesh::MESHLET_MIN_TRIANGLES {
        mesh.set_meshlets(&runs);
    }
    mesh
}

/// The splat map as an image (its shares as they are).
fn splat_image(d: &TerrainData) -> ImageData {
    let s = d.splat_resolution;
    ImageData {
        width: s,
        height: s,
        rgba: d.splat.iter().flatten().copied().collect(),
        bc: None,
        hdr: Vec::new(),
    }
}

fn splat_import() -> TextureImport {
    TextureImport {
        kind: TextureKind::Data,
        filter: TextureFilter::Bilinear,
        // Clamped: its edge isn't blended with the far edge (a line at each seam).
        wrap: umbara_assets::TextureWrap::Clamp,
        mipmaps: true,
        max_size: 0,
        compression: umbara_assets::TextureCompression::None,
        ..Default::default()
    }
}

/// The material of the built-in Terrain shader for data `guid`: its layers' pictures,
/// colours, sizes (in the world) and smoothness, its splat map.
fn material(guid: &str, d: &TerrainData) -> MaterialData {
    let mut p = BTreeMap::new();
    p.insert(
        "splat_map".to_owned(),
        PropertyValue::Texture(splat_name(guid)),
    );
    p.insert(
        "source".to_owned(),
        PropertyValue::Choice("SplatMap".into()),
    );
    p.insert(
        "projection".to_owned(),
        PropertyValue::Choice("World".into()),
    );
    p.insert(
        "height_blend".to_owned(),
        PropertyValue::Float(d.height_blend),
    );
    p.insert("cliffs".to_owned(), PropertyValue::Float(d.cliffs));
    let mut tiling = [8.0f32; 4];
    let mut smoothness = [0.15f32; 4];
    for (i, l) in d.layers.iter().take(terrain::MAX_LAYERS).enumerate() {
        let n = i + 1;
        p.insert(
            format!("layer{n}_map"),
            PropertyValue::Texture(l.texture.0.clone()),
        );
        p.insert(
            format!("layer{n}_color"),
            PropertyValue::Color([l.color.r, l.color.g, l.color.b, 1.0]),
        );
        tiling[i] = l.tile_size.max(0.01);
        smoothness[i] = l.smoothness.clamp(0.0, 1.0);
    }
    p.insert("tiling".to_owned(), PropertyValue::Vector(tiling));
    p.insert("smoothness".to_owned(), PropertyValue::Vector(smoothness));
    MaterialData {
        shader: "builtin:terrain".to_owned(),
        surface: SurfaceMode::Opaque,
        properties: p,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use umbara_scene::components::{TerrainDataRef, Transform};

    /// Two terrains side by side: their meshes meet (the same heights and normals along the
    /// seam), and the renderer draws each with its mesh and its data's material.
    #[test]
    fn terrain_meshes_meet_at_their_seams() {
        let mut scene = Scene::new("t");
        let (a, b) = ("mesh-seam-a", "mesh-seam-b");
        for (g, x) in [(a, 0.0), (b, 16.0)] {
            let e = scene.spawn(g, None);
            scene.set_transform(e, Transform::from_position(glam::Vec3::new(x, 0.0, 0.0)));
            scene.insert(
                e,
                Terrain {
                    data: TerrainDataRef::new(g),
                    ..Default::default()
                },
            );
            let mut d = TerrainData::new(17, glam::Vec3::new(16.0, 10.0, 16.0), 8);
            // A slope rising along x across both.
            for z in 0..17 {
                for k in 0..17 {
                    d.heights[z * 17 + k] = (x + k as f32) * 0.5;
                }
            }
            terrain::provide(g, d);
        }
        let set = TerrainSet::of(&scene);
        let (ma, mb) = (
            make_mesh(&set, &set.tiles[0]),
            make_mesh(&set, &set.tiles[1]),
        );
        for z in 0..17 {
            let (ea, eb) = (z * 17 + 16, z * 17);
            assert_eq!(ma.positions[ea][1], mb.positions[eb][1]);
            let (na, nb) = (
                glam::Vec3::from_array(ma.normals[ea]),
                glam::Vec3::from_array(mb.normals[eb]),
            );
            assert!(na.dot(nb) > 0.9999, "row {z}: {na} {nb}");
        }
        let e = set.tiles[0].entity;
        let r = renderer(&scene, e);
        assert_eq!(
            r.map(|r| (r.mesh.0, r.material.0)),
            Some((mesh_name(scene.id(e)), material_name(a)))
        );
        let m = material(a, &TerrainData::default());
        assert_eq!(m.shader, "builtin:terrain");
        assert_eq!(
            m.properties.get("projection"),
            Some(&PropertyValue::Choice("World".into()))
        );
    }

    /// A big tile comes in meshlets: blocks of the grid side by side, each 64 vertices at
    /// most, together every triangle once, each block's sphere round its vertices.
    #[test]
    fn big_terrain_tiles_come_in_meshlets() {
        let mut scene = Scene::new("t");
        let g = "mesh-meshlets";
        let e = scene.spawn(g, None);
        scene.insert(
            e,
            Terrain {
                data: TerrainDataRef::new(g),
                ..Default::default()
            },
        );
        let mut d = TerrainData::new(65, glam::Vec3::new(64.0, 10.0, 64.0), 8);
        for (k, h) in d.heights.iter_mut().enumerate() {
            *h = (k as f32 * 0.37).sin();
        }
        terrain::provide(g, d);
        let set = TerrainSet::of(&scene);
        let mesh = make_mesh(&set, &set.tiles[0]);
        assert!(mesh.meshlets_fit() && !mesh.meshlets.is_empty());
        assert_eq!(mesh.meshlets.len(), 10 * 10, "blocks of 7 × 7 squares");
        for m in &mesh.meshlets {
            let ix = &mesh.indices[m.first as usize..(m.first + m.count) as usize];
            let mut vertices: Vec<u32> = ix.to_vec();
            vertices.sort_unstable();
            vertices.dedup();
            assert!(vertices.len() <= umbara_assets::mesh::MESHLET_VERTICES);
            for &v in &vertices {
                let p = glam::Vec3::from(mesh.positions[v as usize]);
                assert!(p.distance(glam::Vec3::from(m.center)) <= m.radius * 1.001 + 1e-4);
            }
        }
        // A small one is drawn whole.
        let mut small = Scene::new("s");
        let g = "mesh-meshlets-small";
        let e = small.spawn(g, None);
        small.insert(
            e,
            Terrain {
                data: TerrainDataRef::new(g),
                ..Default::default()
            },
        );
        terrain::provide(g, TerrainData::new(17, glam::Vec3::new(16.0, 1.0, 16.0), 8));
        let set = TerrainSet::of(&small);
        assert!(make_mesh(&set, &set.tiles[0]).meshlets.is_empty());
    }
}
