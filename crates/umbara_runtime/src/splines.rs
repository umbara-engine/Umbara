//! What's laid along splines ([`SplineMesh`]): a road's flat strip, or a mesh repeated and
//! bent along the curve (a fence, a barrier). Made into [`umbara_assets::generated`] under
//! the entity's name ([`umbara_scene::spline::mesh_name`]), again only when the spline, the
//! settings or the source mesh change; renderers and colliders find it there.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};

use glam::Vec3;
use umbara_assets::{AssetCache, AssetSource, MeshData, generated};
use umbara_scene::Scene;
use umbara_scene::components::EntityId;
use umbara_scene::spline::{Sampled, Spline, SplineMesh, SplineShape, mesh_name};

/// What each entity's spline mesh was last made from.
#[derive(Default)]
pub struct SplineMeshes {
    /// The spline and settings each was made from, and its source mesh's number (compared
    /// as they are, not printed and hashed each frame: a track's spline has thousands of
    /// points).
    made: HashMap<EntityId, (Spline, SplineMesh, u64)>,
}

impl Drop for SplineMeshes {
    fn drop(&mut self) {
        // Let go of (another view may still hold them).
        for id in self.made.keys() {
            generated::release(&mesh_name(*id));
        }
    }
}

impl SplineMeshes {
    /// Makes again the meshes of `scene`'s spline meshes whose spline, settings or source
    /// changed; forgets those of entities gone.
    pub fn update(&mut self, scene: &Scene, src: &dyn AssetSource, cache: &mut AssetCache) {
        let mut seen = Vec::new();
        for e in scene.active_with::<SplineMesh>() {
            let (Some(sm), Some(spline)) =
                (scene.get_ref::<SplineMesh>(e), scene.get_ref::<Spline>(e))
            else {
                continue;
            };
            if !sm.enabled {
                continue;
            }
            let id = scene.id(e);
            seen.push(id);
            let source = match sm.shape {
                SplineShape::Mesh if !sm.mesh.is_none() => cache.mesh(src, &sm.mesh.0),
                _ => None,
            };
            let mut h = std::collections::hash_map::DefaultHasher::new();
            if let Some(m) = &source {
                (
                    m.positions.len(),
                    m.indices.len(),
                    m.min.to_array().map(f32::to_bits),
                )
                    .hash(&mut h);
                (m.max.to_array().map(f32::to_bits), m.revision).hash(&mut h);
            }
            let key = h.finish();
            if self
                .made
                .get(&id)
                .is_some_and(|(s, m, k)| *s == *spline && *m == *sm && *k == key)
            {
                continue;
            }
            // A mesh shape without its mesh yet: nothing to make (it may still be importing).
            if sm.shape == SplineShape::Mesh && source.is_none() {
                continue;
            }
            generated::set_mesh(&mesh_name(id), build(&spline, &sm, source.as_deref()));
            if self
                .made
                .insert(id, ((*spline).clone(), (*sm).clone(), key))
                .is_none()
            {
                generated::hold(&mesh_name(id));
            }
        }
        self.made.retain(|id, _| {
            let keep = seen.contains(id);
            if !keep {
                generated::release(&mesh_name(*id));
            }
            keep
        });
    }
}

/// The mesh `sm` lays along `spline` (`source`: the mesh a [`SplineShape::Mesh`] repeats).
pub fn build(spline: &Spline, sm: &SplineMesh, source: Option<&MeshData>) -> MeshData {
    let sampled = spline.sample();
    match (sm.shape, source) {
        (SplineShape::Mesh, Some(m)) => bend(&sampled, sm, m),
        _ => road(&sampled, sm),
    }
}

/// A flat strip along the spline, `width` across (each point's width scaling it), its
/// texture across once and along every `uv_length` meters.
fn road(s: &Sampled, sm: &SplineMesh) -> MeshData {
    let step = sm.resolution.max(0.05);
    let rows = ((s.length / step).ceil() as usize).clamp(1, 100_000);
    let uv_length = sm.uv_length.max(0.01);
    let mut positions = Vec::with_capacity((rows + 1) * 2);
    let mut normals = Vec::with_capacity((rows + 1) * 2);
    let mut uvs = Vec::with_capacity((rows + 1) * 2);
    for r in 0..=rows {
        let d = s.length * r as f32 / rows as f32;
        let f = s.frame(d);
        let half = sm.width * f.width * 0.5;
        // Its left (the mesh's +X, seen going along it) first.
        for (side, u) in [(-half, 0.0), (half, 1.0)] {
            positions.push((f.position + f.right * side).to_array());
            normals.push(f.up.to_array());
            uvs.push([u, d / uv_length]);
        }
    }
    let mut indices = Vec::with_capacity(rows * 6);
    for r in 0..rows as u32 {
        let (l, rt, l2, r2) = (r * 2, r * 2 + 1, r * 2 + 2, r * 2 + 3);
        indices.extend_from_slice(&[l, rt, l2, rt, r2, l2]);
    }
    MeshData::new(positions, Some(normals), Some(uvs), indices)
}

/// `m` repeated along the spline, each copy bent to follow it: its Z axis along, its X
/// across (scaled by the points' width), its Y up.
fn bend(s: &Sampled, sm: &SplineMesh, m: &MeshData) -> MeshData {
    let length = (m.max.z - m.min.z).max(0.01);
    let gap = sm.spacing.max(0.0);
    let fits = (s.length + gap) / (length + gap);
    let count = if sm.stretch {
        fits.round().max(1.0)
    } else {
        fits.floor().max(1.0)
    } as usize;
    let count = count.min(10_000);
    let scale = if sm.stretch {
        ((s.length - gap * (count - 1) as f32) / (count as f32 * length)).max(0.01)
    } else {
        1.0
    };
    let n = m.positions.len();
    let mut positions = Vec::with_capacity(n * count);
    let mut normals = Vec::with_capacity(n * count);
    let mut uvs = Vec::with_capacity(n * count);
    let mut colors = Vec::with_capacity(if m.colors.is_empty() { 0 } else { n * count });
    let mut indices = Vec::with_capacity(m.indices.len() * count);
    for k in 0..count {
        let start = k as f32 * (length * scale + gap);
        let base = positions.len() as u32;
        for (i, p) in m.positions.iter().enumerate() {
            let f = s.frame(start + (p[2] - m.min.z) * scale);
            // The mesh's +X is its left going along +Z: across the spline, unmirrored.
            let across = -f.right;
            positions.push((f.position + across * p[0] * f.width + f.up * p[1]).to_array());
            let nn = m.normals.get(i).copied().unwrap_or([0.0, 1.0, 0.0]);
            let normal = (across * nn[0] + f.up * nn[1] + f.forward * nn[2]).normalize_or(Vec3::Y);
            normals.push(normal.to_array());
            uvs.push(m.uvs.get(i).copied().unwrap_or_default());
            if let Some(c) = m.colors.get(i) {
                colors.push(*c);
            }
        }
        indices.extend(m.indices.iter().map(|i| base + i));
    }
    let mut out = MeshData::new(positions, Some(normals), Some(uvs), indices);
    if colors.len() == out.positions.len() {
        out.colors = colors;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use umbara_scene::spline::SplinePoint;

    fn straight(length: f32) -> Spline {
        Spline {
            points: [0.0, length * 0.5, length]
                .iter()
                .map(|&z| SplinePoint {
                    position: Vec3::new(0.0, 0.0, z),
                    ..SplinePoint::default()
                })
                .collect(),
            ..Spline::default()
        }
    }

    /// A road: as long and wide as asked, facing up, its texture along it by the meter.
    #[test]
    fn roads_lie_flat_along_their_spline() {
        let sm = SplineMesh {
            width: 6.0,
            resolution: 2.0,
            uv_length: 5.0,
            ..SplineMesh::default()
        };
        let m = build(&straight(20.0), &sm, None);
        assert!((m.max.z - m.min.z - 20.0).abs() < 1e-3);
        assert!((m.max.x - m.min.x - 6.0).abs() < 1e-3);
        assert_eq!(m.positions.len(), 22, "11 rows of 2");
        assert!(m.normals.iter().all(|n| (n[1] - 1.0).abs() < 1e-4));
        assert!((m.uvs.last().map_or(0.0, |u| u[1]) - 4.0).abs() < 1e-3);
        // Its triangles face up (counter-clockwise from above).
        let t = &m.indices[..3];
        let p = |i: u32| Vec3::from(m.positions[i as usize]);
        let n = (p(t[1]) - p(t[0])).cross(p(t[2]) - p(t[0]));
        assert!(n.y > 0.0, "{n}");
    }

    /// A mesh repeated: a whole number of copies stretched to fill the spline, each as wide
    /// as it was, with spacing between them when asked.
    #[test]
    fn meshes_repeat_along_their_spline() {
        let Some(cube) = umbara_assets::mesh::builtin("cube") else {
            unreachable!("a cube");
        };
        let sm = SplineMesh {
            shape: SplineShape::Mesh,
            stretch: true,
            ..SplineMesh::default()
        };
        let m = build(&straight(10.2), &sm, Some(&cube));
        assert_eq!(m.positions.len(), cube.positions.len() * 10);
        assert!((m.max.z - m.min.z - 10.2).abs() < 1e-3);
        assert!((m.max.x - m.min.x - 1.0).abs() < 1e-3);
        let spaced = SplineMesh {
            spacing: 1.0,
            stretch: false,
            ..sm
        };
        let m = build(&straight(10.0), &spaced, Some(&cube));
        assert_eq!(
            m.positions.len(),
            cube.positions.len() * 5,
            "1 m each, 1 m apart"
        );
    }

    /// Made once, and again only when the spline changes; gone with its entity.
    #[test]
    fn spline_meshes_are_made_again_when_they_change() {
        struct None_;
        impl AssetSource for None_ {
            fn load_model(&self, g: &str) -> Result<umbara_assets::ModelData, String> {
                Err(g.to_owned())
            }
            fn load_image(&self, g: &str) -> Result<umbara_assets::ImageData, String> {
                Err(g.to_owned())
            }
            fn load_material(&self, g: &str) -> Result<umbara_assets::MaterialData, String> {
                Err(g.to_owned())
            }
            fn texture_import(&self, _: &str) -> umbara_assets::TextureImport {
                Default::default()
            }
            fn load_render_texture(
                &self,
                g: &str,
            ) -> Result<umbara_assets::RenderTextureData, String> {
                Err(g.to_owned())
            }
            fn load_probe(&self, g: &str) -> Result<Vec<u8>, String> {
                Err(g.to_owned())
            }
            fn load_text(&self, g: &str) -> Result<String, String> {
                Err(g.to_owned())
            }
        }
        let mut scene = Scene::new("t");
        let e = scene.spawn("Road", None);
        scene.insert(e, straight(10.0));
        scene.insert(e, SplineMesh::default());
        let name = mesh_name(scene.id(e));
        let mut cache = AssetCache::default();
        let mut meshes = SplineMeshes::default();
        meshes.update(&scene, &None_, &mut cache);
        let first = generated::mesh(&name);
        assert!(
            first
                .as_ref()
                .is_some_and(|m| (m.max.z - 10.0).abs() < 1e-3)
        );
        meshes.update(&scene, &None_, &mut cache);
        assert!(
            generated::mesh(&name)
                .is_some_and(|m| first.is_some_and(|f| std::sync::Arc::ptr_eq(&m, &f))),
            "the same, unchanged"
        );
        scene.insert(e, straight(30.0));
        meshes.update(&scene, &None_, &mut cache);
        assert!(generated::mesh(&name).is_some_and(|m| (m.max.z - 30.0).abs() < 1e-3));
        // Another view's (a capture's, a bake's) made and gone: this one's still drawn.
        {
            let mut other = SplineMeshes::default();
            other.update(&scene, &None_, &mut cache);
        }
        assert!(
            generated::mesh(&name).is_some(),
            "kept while this view holds it"
        );
        scene.despawn(e);
        meshes.update(&scene, &None_, &mut cache);
        assert!(generated::mesh(&name).is_none(), "gone with it");
    }
}
