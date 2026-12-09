//! Occlusion culling, baked (as Window > Occlusion Culling and `umbara-cli occlusion` do it):
//! from each cell of the space cameras move in, which occludees can be seen past the
//! occluders. Drawing then leaves out what its camera's cell doesn't see ([`crate::frame`]).
//!
//! Occluders: active entities marked Static (Occluder) whose Mesh Renderer is opaque (not
//! cutout or blended: leaves and glass hide nothing), outside LOD Groups. Occludees: active
//! entities marked Static (Occludee) with a Mesh Renderer, by their mesh's box in the world.
//! The cells: those inside the scene's Occlusion Areas, or, without any, round everything
//! static. Each cell sees what its corners see, looking every way.

use glam::{Mat4, Vec3};
use umbara_assets::occlusion::OcclusionData;
use umbara_assets::{AssetCache, AssetSource, SurfaceMode};
use umbara_render::occlusion_bake::{self, BakeInput};
use umbara_scene::Scene;
use umbara_scene::components::{LodGroup, MeshRenderer, OcclusionArea};

/// How to bake.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BakeSettings {
    /// Each cell's side, in meters: smaller, closer to what's really seen (more cells, longer).
    pub cell: f32,
    /// What each corner sees in each direction, in pixels: occluders thinner than a pixel
    /// there (far away) don't hide anything.
    pub resolution: u32,
}

impl Default for BakeSettings {
    fn default() -> Self {
        BakeSettings {
            cell: 8.0,
            resolution: 128,
        }
    }
}

/// What a scene gives a bake: gathered on the thread that has the scene, baked on any.
pub struct Prepared {
    pub settings: BakeSettings,
    positions: Vec<[f32; 3]>,
    indices: Vec<u32>,
    boxes: Vec<(Vec3, Vec3)>,
    ids: Vec<u64>,
    origin: Vec3,
    dims: [u32; 3],
    /// Each cell, baked or not.
    baked: Vec<bool>,
    /// What's seen past the farthest occludee.
    far: f32,
}

impl Prepared {
    pub fn occluders(&self) -> usize {
        self.indices.len() / 3
    }

    pub fn occludees(&self) -> usize {
        self.boxes.len()
    }

    /// The grid's lowest corner and its cells along x, y and z.
    pub fn grid(&self) -> (Vec3, [u32; 3]) {
        (self.origin, self.dims)
    }

    /// Cells baked, of the grid's.
    pub fn cells(&self) -> (usize, usize) {
        (self.baked.iter().filter(|b| **b).count(), self.baked.len())
    }

    /// What's seen from each cell. `progress` is told the corners done and the whole (and
    /// stops the bake when it returns false).
    pub fn bake(
        &self,
        device: &umbara_render::wgpu::Device,
        queue: &umbara_render::wgpu::Queue,
        progress: &mut dyn FnMut(usize, usize) -> bool,
    ) -> Result<OcclusionData, String> {
        let [nx, ny, _] = self.dims.map(|d| d as usize);
        let corner_of = |x: usize, y: usize, z: usize| x + (nx + 1) * (y + (ny + 1) * z);
        // The corners of the cells baked, each once.
        let mut corner_index = std::collections::HashMap::new();
        let mut points = Vec::new();
        let cell_of = |i: usize| (i % nx, (i / nx) % ny, i / (nx * ny));
        for (i, baked) in self.baked.iter().enumerate() {
            if !baked {
                continue;
            }
            let (x, y, z) = cell_of(i);
            for c in 0..8 {
                let (cx, cy, cz) = (x + (c & 1), y + ((c >> 1) & 1), z + ((c >> 2) & 1));
                corner_index
                    .entry(corner_of(cx, cy, cz))
                    .or_insert_with(|| {
                        // A little inside the grid, off the cells' faces.
                        let p = self.origin
                            + Vec3::new(cx as f32, cy as f32, cz as f32) * self.settings.cell;
                        points.push(p + Vec3::splat(0.01));
                        points.len() - 1
                    });
            }
        }
        let input = BakeInput {
            positions: &self.positions,
            indices: &self.indices,
            boxes: &self.boxes,
            points: &points,
            near: 0.05,
            far: self.far,
            resolution: self.settings.resolution,
        };
        let seen = occlusion_bake::bake(device, queue, &input, progress)?;
        let words = self.boxes.len().div_ceil(32);
        let cells = self
            .baked
            .iter()
            .enumerate()
            .map(|(i, baked)| {
                if !baked {
                    return None;
                }
                let (x, y, z) = cell_of(i);
                let mut set = vec![0u32; words];
                for c in 0..8 {
                    let k = corner_of(x + (c & 1), y + ((c >> 1) & 1), z + ((c >> 2) & 1));
                    if let Some(s) = corner_index.get(&k).and_then(|&p| seen.get(p)) {
                        for (w, v) in set.iter_mut().zip(s) {
                            *w |= v;
                        }
                    }
                }
                Some(set)
            })
            .collect();
        Ok(OcclusionData::from_cells(
            self.origin,
            self.settings.cell,
            self.dims,
            self.ids.clone(),
            cells,
        ))
    }
}

/// What `scene` gives a bake (see the module's notes). Errors when there's nothing to bake.
pub fn prepare(
    scene: &Scene,
    src: &dyn AssetSource,
    cache: &mut AssetCache,
    settings: BakeSettings,
) -> Result<Prepared, String> {
    if settings.cell.is_nan() || settings.cell <= 0.0 {
        return Err("the cells' size is more than 0".to_owned());
    }
    let pass = scene.world_pass();
    let in_lods: umbara_scene::EntitySet = scene
        .world()
        .query::<(umbara_scene::Entity, &LodGroup)>()
        .iter()
        .flat_map(|(e, _)| scene.subtree(e))
        .collect();
    let (mut positions, mut indices, mut boxes, mut ids) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
    for e in pass.active_entities() {
        let flags = scene.statics(e);
        if !flags.occluder && !flags.occludee {
            continue;
        }
        let Some(mr) = scene.get::<MeshRenderer>(e) else {
            continue;
        };
        let Some(mesh) = cache.mesh(src, &mr.mesh.0) else {
            continue;
        };
        if mesh.positions.is_empty() {
            continue;
        }
        let model = pass.matrix(e);
        let (blo, bhi) = world_box(model, mesh.min, mesh.max);
        lo = lo.min(blo);
        hi = hi.max(bhi);
        if flags.occludee {
            boxes.push((blo, bhi));
            ids.push(scene.id(e).0);
        }
        let opaque = mr.material.0.is_empty()
            || cache
                .material(src, &mr.material.0)
                .is_none_or(|m| m.surface == SurfaceMode::Opaque);
        if flags.occluder && mr.enabled && opaque && !in_lods.contains(&e) && !mesh.is_skinned() {
            let base = positions.len() as u32;
            positions.extend(
                mesh.positions
                    .iter()
                    .map(|p| model.transform_point3(Vec3::from_array(*p)).to_array()),
            );
            indices.extend(mesh.indices.iter().map(|i| base + i));
        }
    }
    if boxes.is_empty() {
        return Err("nothing is marked Static (Occludee): there's nothing to cull".to_owned());
    }
    // Where cameras go: the Occlusion Areas, or round everything static.
    let areas: Vec<(Vec3, Vec3)> = pass
        .active_entities()
        .filter_map(|e| {
            let a = scene.get::<OcclusionArea>(e)?;
            Some(world_box(pass.matrix(e), a.size * -0.5, a.size * 0.5))
        })
        .collect();
    let (vlo, vhi) = if areas.is_empty() {
        (lo, hi)
    } else {
        areas.iter().fold(
            (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)),
            |(a, b), (l, h)| (a.min(*l), b.max(*h)),
        )
    };
    let dims = ((vhi - vlo) / settings.cell)
        .ceil()
        .max(Vec3::ONE)
        .to_array()
        .map(|d| d as u32);
    let count = dims.iter().map(|&d| d as u64).product::<u64>();
    if count > 4_000_000 {
        return Err(format!(
            "{count} cells: make them bigger, or the Occlusion Areas smaller"
        ));
    }
    let [nx, ny, _] = dims.map(|d| d as usize);
    let baked = (0..count as usize)
        .map(|i| {
            if areas.is_empty() {
                return true;
            }
            let c = Vec3::new(
                (i % nx) as f32,
                ((i / nx) % ny) as f32,
                (i / (nx * ny)) as f32,
            );
            let center = vlo + (c + 0.5) * settings.cell;
            areas
                .iter()
                .any(|(l, h)| center.cmpge(*l).all() && center.cmple(*h).all())
        })
        .collect();
    let far = (hi.max(vhi) - lo.min(vlo)).length() * 1.5 + 1.0;
    Ok(Prepared {
        settings,
        positions,
        indices,
        boxes,
        ids,
        origin: vlo,
        dims,
        baked,
        far,
    })
}

/// A box (in `model`'s space) as the world sees it: the box round its eight corners.
fn world_box(model: Mat4, lo: Vec3, hi: Vec3) -> (Vec3, Vec3) {
    let mut a = Vec3::splat(f32::MAX);
    let mut b = Vec3::splat(f32::MIN);
    for c in 0..8 {
        let p = Vec3::new(
            if c & 1 == 0 { lo.x } else { hi.x },
            if c & 2 == 0 { lo.y } else { hi.y },
            if c & 4 == 0 { lo.z } else { hi.z },
        );
        let w = model.transform_point3(p);
        a = a.min(w);
        b = b.max(w);
    }
    (a, b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{self, FrameInput, FrameState};
    use umbara_assets::{ImageData, MaterialData, ModelData};
    use umbara_scene::components::{OcclusionRef, StaticFlags, Transform};
    use umbara_scene::settings::GraphicsSettings;

    /// The engine's meshes, and the occlusion data `occ` as baked.
    struct Baked(Vec<u8>);

    impl AssetSource for Baked {
        fn load_model(&self, g: &str) -> Result<ModelData, String> {
            Err(g.to_owned())
        }
        fn load_image(&self, g: &str) -> Result<ImageData, String> {
            Err(g.to_owned())
        }
        fn load_material(&self, g: &str) -> Result<MaterialData, String> {
            Err(g.to_owned())
        }
        fn texture_import(&self, _: &str) -> umbara_assets::TextureImport {
            Default::default()
        }
        fn load_render_texture(&self, g: &str) -> Result<umbara_assets::RenderTextureData, String> {
            Err(g.to_owned())
        }
        fn load_probe(&self, g: &str) -> Result<Vec<u8>, String> {
            Err(g.to_owned())
        }
        fn load_text(&self, g: &str) -> Result<String, String> {
            Err(g.to_owned())
        }
        fn load_occlusion(&self, g: &str) -> Result<Vec<u8>, String> {
            if g == "occ" {
                Ok(self.0.clone())
            } else {
                Err(g.to_owned())
            }
        }
    }

    /// A wall between the camera and a cube: baked, the cube behind isn't seen from the
    /// camera's cell, the wall and a cube beside it are; drawn, the hidden cube only casts its
    /// shadow, unless the camera doesn't cull.
    #[test]
    fn a_wall_hides_what_is_behind_it() {
        let instance = umbara_render::wgpu::Instance::new(
            umbara_render::wgpu::InstanceDescriptor::new_without_display_handle(),
        );
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
            return;
        };
        let Ok((device, queue)) = pollster::block_on(adapter.request_device(&Default::default()))
        else {
            return;
        };
        let mut scene = Scene::default_3d("t");
        for name in ["Cube", "Ground"] {
            if let Some(e) = scene.find(name) {
                scene.despawn(e);
            }
        }
        let Some(camera) = scene.find("Main Camera") else {
            unreachable!("the default scene has a camera")
        };
        scene.set_transform(camera, Transform::from_position(Vec3::new(0.0, 1.0, 10.0)));
        let cube = |scene: &mut Scene, name: &str, at: Vec3, scale: Vec3, flags: StaticFlags| {
            let e = scene.spawn(name, None);
            scene.insert(e, MeshRenderer::with_mesh("builtin:cube"));
            let mut t = Transform::from_position(at);
            t.scale = scale;
            scene.set_transform(e, t);
            scene.set_statics(e, flags);
            e
        };
        let occludee = StaticFlags {
            occludee: true,
            ..StaticFlags::default()
        };
        let wall = cube(
            &mut scene,
            "Wall",
            Vec3::new(0.0, 1.0, 5.0),
            Vec3::new(8.0, 8.0, 0.2),
            StaticFlags::ALL,
        );
        let behind = cube(
            &mut scene,
            "Behind",
            Vec3::new(0.0, 1.0, -5.0),
            Vec3::ONE,
            occludee,
        );
        let beside = cube(
            &mut scene,
            "Beside",
            Vec3::new(30.0, 1.0, -5.0),
            Vec3::ONE,
            occludee,
        );
        let area = scene.spawn("Area", None);
        scene.set_transform(area, Transform::from_position(Vec3::new(0.0, 1.0, 10.0)));
        scene.insert(
            area,
            OcclusionArea {
                size: Vec3::new(4.0, 2.0, 4.0),
            },
        );
        let mut cache = AssetCache::default();
        let settings = BakeSettings {
            cell: 2.0,
            resolution: 64,
        };
        let prepared = prepare(&scene, &Baked(Vec::new()), &mut cache, settings);
        let Ok(prepared) = prepared else {
            unreachable!("{:?}", prepared.err());
        };
        assert_eq!(prepared.occludees(), 3);
        assert_eq!(prepared.occluders(), 12, "the wall's triangles");
        assert_eq!(prepared.cells(), (4, 4), "the area's: 2 by 1 by 2");
        let data = prepared.bake(&device, &queue, &mut |_, _| true);
        let Ok(data) = data else {
            unreachable!("{:?}", data.err());
        };
        let bit = |e| {
            data.occludees
                .iter()
                .position(|&id| id == scene.id(e).0)
                .unwrap_or(usize::MAX)
        };
        let Some(set) = data.seen_from(Vec3::new(0.0, 1.0, 10.0)) else {
            unreachable!("the camera's cell is baked")
        };
        let seen = |e| umbara_assets::occlusion::seen(set, bit(e));
        assert!(seen(wall) && seen(beside) && !seen(behind));
        assert!(
            data.seen_from(Vec3::new(0.0, 1.0, -20.0)).is_none(),
            "outside the area"
        );
        // Drawn through the camera.
        scene.settings.occlusion.data = OcclusionRef::new("occ");
        let src = Baked(data.to_bytes());
        let mut state = FrameState::default();
        let mut draw = |scene: &Scene, state: &mut FrameState| {
            let cams = frame::cameras(
                scene,
                &src,
                &mut cache,
                state,
                &GraphicsSettings::default(),
                FrameInput {
                    size: [64, 64],
                    dt: 0.1,
                },
                &|_| false,
            );
            // What's out of view (Beside, off to the side) too: kept ready, not drawn.
            cams.into_iter()
                .flat_map(|c| c.items.into_iter().chain(c.resident))
                .collect::<Vec<_>>()
        };
        let shadow_only = |items: &[umbara_render::DrawItem], e| {
            items
                .iter()
                .find(|i| i.id == frame::entity_id(e))
                .map(|i| i.shadow_only)
        };
        let items = draw(&scene, &mut state);
        assert_eq!(shadow_only(&items, behind), Some(true), "only its shadow");
        assert_eq!(shadow_only(&items, beside), Some(false));
        assert_eq!(shadow_only(&items, wall), Some(false));
        assert_eq!(state.occlusion_culled(), 1);
        // A camera that doesn't cull sees it.
        if let Some(mut c) = scene.get::<umbara_scene::components::Camera>(camera) {
            c.occlusion_culling = false;
            scene.insert(camera, c);
        }
        let items = draw(&scene, &mut state);
        assert_eq!(shadow_only(&items, behind), Some(false));
    }
}
