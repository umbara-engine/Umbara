//! Rays traced by the GPU's ray-tracing hardware, where the device has ray queries (see
//! [`crate::gpu::ask_ray_query`]). Each mesh's triangles are in an acceleration structure of
//! their own, in the mesh's space, built by the GPU the first time something draws it (and
//! kept a while after nothing does, while the mesh is still about: a deformed one, cloth or
//! morphed, is a new mesh each time it changes, its last let go at once); the scene's objects
//! are in one over those, each where it is, made again whenever anything moves, appears or
//! changes. What rays meet is where things
//! are now, and nothing is built on the CPU. `rt_trace` is a ray query against it
//! (`shaders/rt_query.wgsl`).
//!
//! Elsewhere (and in the browser) the shaders walk [`crate::bvh`]'s hierarchy themselves
//! (`shaders/rt_walk.wgsl`). What's traced (opaque, not skinned…), materials, cut-outs and
//! lights are the same either way, and so is the rest of what traces rays (reflections,
//! realtime GI, the path traced view, the lightmap bake).

use std::collections::HashMap;
use std::sync::Arc;

use glam::{Mat4, Vec3};
use umbara_assets::MeshData;

use crate::bvh::{self, CutKey, MASK_RECORDS};
use crate::types::DrawItem;
use crate::util;

/// Updates a mesh's structure (and a picture's coverage) is kept for after nothing draws it
/// (if anything else still has the mesh).
const KEEP: u64 = 600;
/// Floats a mesh's triangle takes ([`records`]).
const RECORD: usize = 12;
/// Floats an object takes (`RtObject`).
const OBJECT: usize = 8;

/// Whether `device` traces rays with ray queries.
pub(crate) fn enabled(device: &wgpu::Device) -> bool {
    device
        .features()
        .contains(wgpu::Features::EXPERIMENTAL_RAY_QUERY)
}

/// A module that traces rays: `parts` (`shaders/rt.wgsl` among them) and the device's own
/// `rt_trace`.
pub(crate) fn module(device: &wgpu::Device, label: &str, parts: &[&str]) -> wgpu::ShaderModule {
    let hw = enabled(device);
    let mut all: Vec<&str> = Vec::with_capacity(parts.len() + 2);
    if hw {
        all.push("enable wgpu_ray_query;\n");
    }
    all.extend_from_slice(parts);
    all.push(if hw {
        include_str!("shaders/rt_query.wgsl")
    } else {
        include_str!("shaders/rt_walk.wgsl")
    });
    util::module(device, label, &all)
}

/// The mesh's triangles whose corners it has, as its structure lists them.
fn triangles(mesh: &MeshData) -> impl Iterator<Item = [u32; 3]> + '_ {
    let n = mesh.positions.len();
    mesh.indices
        .as_chunks::<3>()
        .0
        .iter()
        .copied()
        .filter(move |t| t.iter().all(|&i| (i as usize) < n))
}

/// The mesh's triangles as the shaders read them, in its own space: each, the edges from its
/// first corner (`v0.xyz`, `e1.xyz`) and its corners' texture coordinates (`v0.w` and `e1.w`
/// the first's, `e2.xy`, `e2.zw`; none: 0).
fn records(mesh: &MeshData) -> Vec<f32> {
    let p = |i: u32| Vec3::from(mesh.positions[i as usize]);
    let uv = |i: u32| mesh.uvs.get(i as usize).copied().unwrap_or_default();
    let mut out = Vec::with_capacity(mesh.indices.len() / 3 * RECORD);
    for [a, b, c] in triangles(mesh) {
        let (e1, e2) = (p(b) - p(a), p(c) - p(a));
        let (ta, tb, tc) = (uv(a), uv(b), uv(c));
        out.extend_from_slice(&[
            e1.x, e1.y, e1.z, ta[0], e2.x, e2.y, e2.z, ta[1], tb[0], tb[1], tc[0], tc[1],
        ]);
    }
    out
}

/// The rows of `m`'s first three (as an object's place in the structure takes them).
fn rows(m: &Mat4) -> [f32; 12] {
    let c = m.to_cols_array_2d();
    [
        c[0][0], c[1][0], c[2][0], c[3][0], c[0][1], c[1][1], c[2][1], c[3][1], c[0][2], c[1][2],
        c[2][2], c[3][2],
    ]
}

/// A mesh's structure, by the mesh (its address and revision) and whether it's cut out (its
/// triangles then handed to the shader to ask where their pictures show).
type MeshKey = (usize, u64, bool);

struct MeshEntry {
    /// Kept, so no other mesh is made where it is (and let go with it when nothing else has
    /// it: it can't be drawn again).
    mesh: Arc<MeshData>,
    blas: wgpu::Blas,
    /// How many triangles it has.
    count: u32,
    /// Where they start among the records (none: not written there yet).
    first: Option<u32>,
    /// The update something last drew it in.
    last: u64,
    /// Not built yet.
    fresh: bool,
}

/// An object as `rt_query.wgsl` reads it.
struct Object {
    mesh: MeshKey,
    model: Mat4,
    material: u32,
    mask: Option<CutKey>,
    uv: [f32; 4],
}

/// The scene's objects for ray queries, kept up to date by [`HwScene::update`].
pub(crate) struct HwScene {
    tlas: wgpu::Tlas,
    meshes: HashMap<MeshKey, MeshEntry>,
    /// The meshes' triangles (`bvh_tris`): room for this many, used up to `tris_end`.
    tris: wgpu::Buffer,
    tris_room: u32,
    tris_end: u32,
    /// Room let go among them (where, how many), taken again first.
    free: Vec<(u32, u32)>,
    objects: wgpu::Buffer,
    /// The cut-out pictures' coverages (in `masks`' order), then the material records.
    materials: wgpu::Buffer,
    masks: Vec<CutKey>,
    surfaces: bvh::Surfaces,
    tick: u64,
    /// How many objects there are, and the box round them.
    pub count: u32,
    pub bounds: (Vec3, Vec3),
    /// How many meshes' structures it has built.
    pub built: usize,
}

impl HwScene {
    pub fn new(device: &wgpu::Device) -> HwScene {
        HwScene {
            tlas: tlas(device, 64),
            meshes: HashMap::new(),
            tris: util::storage_buffer(device, "ray query triangles", 64),
            tris_room: 0,
            tris_end: 0,
            free: Vec::new(),
            objects: util::storage_buffer(device, "ray query objects", 64),
            materials: util::storage_buffer(device, "ray query materials", 64),
            masks: Vec::new(),
            surfaces: bvh::Surfaces::default(),
            tick: 0,
            count: 0,
            bounds: (Vec3::ZERO, Vec3::ZERO),
            built: 0,
        }
    }

    /// Its bindings in a tracing pipeline's group 1.
    pub fn entries(&self) -> [(u32, wgpu::BindingResource<'_>); 4] {
        [
            (1, self.tris.as_entire_binding()),
            (2, self.materials.as_entire_binding()),
            (3, self.tlas.as_binding()),
            (4, self.objects.as_entire_binding()),
        ]
    }

    /// `items` where they are now: the structures of meshes not seen before built, the
    /// objects' made again (on the GPU, submitted at once). False (and nothing to meet) if
    /// the meshes' triangles, the materials or the objects are more than the GPU binds.
    pub fn update(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        items: &[DrawItem],
    ) -> bool {
        self.tick += 1;
        let tick = self.tick;
        let limits = device.limits();
        let most = limits
            .max_storage_buffer_binding_size
            .min(limits.max_buffer_size);
        let most_objects = limits.max_tlas_instance_count.min((1 << 24) - 1) as usize;
        let mut objects: Vec<Object> = Vec::new();
        let mut records: Vec<[f32; 8]> = Vec::new();
        let mut by_material: HashMap<bvh::MaterialKey, (u32, Option<CutKey>)> = HashMap::new();
        // The coverages drawn now, in the order they're first drawn.
        let mut coverages: Vec<(CutKey, bvh::Coverage)> = Vec::new();
        let (mut lo, mut hi) = (Vec3::MAX, Vec3::MIN);
        for it in items.iter().filter(|i| bvh::traced(i)) {
            if objects.len() >= most_objects {
                break;
            }
            if !it.model.is_finite() {
                continue;
            }
            let (material, cover) = match by_material.get(&bvh::material_key(it)) {
                Some(&m) => m,
                None => {
                    let s = self.surfaces.of(it, tick);
                    let cover = s.coverage.map(|(key, words)| {
                        if !coverages.iter().any(|c| c.0 == key) {
                            coverages.push((key, words));
                        }
                        key
                    });
                    records.push(s.record);
                    let m = ((records.len() - 1) as u32, cover);
                    by_material.insert(bvh::material_key(it), m);
                    m
                }
            };
            let mesh = &it.mesh;
            let cut = cover.filter(|_| mesh.uvs.len() >= mesh.positions.len());
            let key = (Arc::as_ptr(mesh) as usize, mesh.revision, cut.is_some());
            match self.meshes.get_mut(&key) {
                Some(e) => e.last = tick,
                None => {
                    let count = triangles(mesh).count();
                    if count == 0 || count > limits.max_blas_primitive_count as usize {
                        continue;
                    }
                    let blas = device.create_blas(
                        &wgpu::CreateBlasDescriptor {
                            label: Some("mesh for ray queries"),
                            flags: wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE,
                            update_mode: wgpu::AccelerationStructureUpdateMode::Build,
                        },
                        wgpu::BlasGeometrySizeDescriptors::Triangles {
                            descriptors: vec![size(mesh, count, cut.is_some())],
                        },
                    );
                    self.meshes.insert(
                        key,
                        MeshEntry {
                            mesh: mesh.clone(),
                            blas,
                            count: count as u32,
                            first: None,
                            last: tick,
                            fresh: true,
                        },
                    );
                }
            }
            for x in [mesh.min.x, mesh.max.x] {
                for y in [mesh.min.y, mesh.max.y] {
                    for z in [mesh.min.z, mesh.max.z] {
                        let p = it.model.transform_point3(Vec3::new(x, y, z));
                        lo = lo.min(p);
                        hi = hi.max(p);
                    }
                }
            }
            let m = &it.material;
            objects.push(Object {
                mesh: key,
                model: it.model,
                material,
                mask: cut,
                uv: [m.tiling[0], m.tiling[1], m.offset[0], m.offset[1]],
            });
        }
        // What's gone a while, or for good (nothing else has its mesh), is let go, its
        // triangles' room taken again.
        let free = &mut self.free;
        self.meshes.retain(|_, e| {
            let keep = e.last + KEEP >= tick && Arc::strong_count(&e.mesh) > 1;
            if let (false, Some(first)) = (keep, e.first) {
                free.push((first, e.count));
            }
            keep
        });
        self.surfaces.forget_before(tick.saturating_sub(KEEP));
        self.count = 0;
        self.bounds = if objects.is_empty() {
            (Vec3::ZERO, Vec3::ZERO)
        } else {
            (lo, hi)
        };
        if !self.place_triangles(device, queue, most) {
            return false;
        }
        // The coverages first, all written again (those drawn now) when one not there is
        // drawn or they no longer fit with the records.
        let bytes = |masks: usize| ((masks * MASK_RECORDS + records.len()) * 32) as u64;
        let rewrite = coverages.iter().any(|(k, _)| !self.masks.contains(k))
            || self.materials.size() < bytes(self.masks.len());
        if rewrite {
            self.masks = coverages.iter().map(|c| c.0).collect();
        }
        let need = bytes(self.masks.len());
        if need > most {
            self.masks.clear();
            return false;
        }
        if self.materials.size() < need {
            self.materials = util::storage_buffer(
                device,
                "ray query materials",
                (need + need / 2).min(most).max(64),
            );
        }
        if rewrite {
            for (i, (_, words)) in coverages.iter().enumerate() {
                queue.write_buffer(
                    &self.materials,
                    (i * MASK_RECORDS * 32) as u64,
                    util::f32s(words.as_flattened()),
                );
            }
        }
        let masks = self.masks.len() * MASK_RECORDS;
        if !records.is_empty() {
            queue.write_buffer(
                &self.materials,
                (masks * 32) as u64,
                util::f32s(records.as_flattened()),
            );
        }
        // The objects.
        let bytes = (objects.len() * OBJECT * 4) as u64;
        if bytes > most {
            return false;
        }
        if self.objects.size() < bytes {
            self.objects = util::storage_buffer(
                device,
                "ray query objects",
                (bytes + bytes / 2).min(most).max(64),
            );
        }
        let mut data: Vec<u32> = Vec::with_capacity(objects.len() * OBJECT);
        for o in &objects {
            let first = self.meshes.get(&o.mesh).and_then(|e| e.first).unwrap_or(0);
            let mask = o
                .mask
                .and_then(|k| self.masks.iter().position(|m| *m == k))
                .map(|i| (i * MASK_RECORDS) as u32);
            data.extend_from_slice(&[
                first,
                masks as u32 + o.material,
                mask.unwrap_or(0),
                u32::from(mask.is_some()),
            ]);
            data.extend(o.uv.map(f32::to_bits));
        }
        if !data.is_empty() {
            queue.write_buffer(&self.objects, 0, bytemuck::cast_slice(&data));
        }
        // The meshes not built yet, then the objects over them.
        let fresh: Vec<MeshKey> = self
            .meshes
            .iter()
            .filter(|(_, e)| e.fresh)
            .map(|(k, _)| *k)
            .collect();
        let inputs: Vec<Input> = fresh
            .iter()
            .filter_map(|k| {
                let e = self.meshes.get(k)?;
                let indices: Vec<u32> = triangles(&e.mesh).flatten().collect();
                Some(Input {
                    mesh: *k,
                    vertices: input(device, queue, bytemuck::cast_slice(&e.mesh.positions)),
                    indices: input(device, queue, bytemuck::cast_slice(&indices)),
                    size: size(&e.mesh, e.count as usize, k.2),
                })
            })
            .collect();
        if self.tlas_room() < objects.len() {
            self.tlas = tlas(device, objects.len().next_power_of_two().min(most_objects));
        }
        let before = self.tlas.get().iter().filter(|i| i.is_some()).count();
        for (i, o) in objects.iter().enumerate() {
            let Some(e) = self.meshes.get(&o.mesh) else {
                continue;
            };
            if let Some(slot) = self.tlas.get_mut_single(i) {
                *slot = Some(wgpu::TlasInstance::new(
                    &e.blas,
                    rows(&o.model),
                    i as u32,
                    0xff,
                ));
            }
        }
        if let Some(rest) = self
            .tlas
            .get_mut_slice(objects.len()..before.max(objects.len()))
        {
            rest.fill(None);
        }
        let entries: Vec<wgpu::BlasBuildEntry<'_>> = inputs
            .iter()
            .filter_map(|i| {
                let e = self.meshes.get(&i.mesh)?;
                Some(wgpu::BlasBuildEntry {
                    blas: &e.blas,
                    geometry: wgpu::BlasGeometries::TriangleGeometries(vec![
                        wgpu::BlasTriangleGeometry {
                            size: &i.size,
                            vertex_buffer: &i.vertices,
                            first_vertex: 0,
                            vertex_stride: 12,
                            index_buffer: Some(&i.indices),
                            first_index: Some(0),
                            transform_buffer: None,
                            transform_buffer_offset: None,
                        },
                    ]),
                })
            })
            .collect();
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("ray query build"),
        });
        encoder.build_acceleration_structures(&entries, [&self.tlas]);
        queue.submit([encoder.finish()]);
        self.built += entries.len();
        drop(entries);
        for k in &fresh {
            if let Some(e) = self.meshes.get_mut(k) {
                e.fresh = false;
            }
        }
        self.count = objects.len() as u32;
        true
    }

    /// How many objects its structure takes.
    fn tlas_room(&self) -> usize {
        self.tlas.get().len()
    }

    /// The meshes' triangles written where they aren't yet: in room let go, else after the
    /// others, or (no room left) all again in a bigger buffer. False if they're more than the
    /// GPU binds.
    fn place_triangles(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, most: u64) -> bool {
        let record = (RECORD * 4) as u64;
        let mut spots: Vec<(MeshKey, u32)> = Vec::new();
        let mut room = true;
        for (k, e) in self.meshes.iter().filter(|(_, e)| e.first.is_none()) {
            if let Some(i) = self.free.iter().position(|f| f.1 >= e.count) {
                let f = &mut self.free[i];
                spots.push((*k, f.0));
                f.0 += e.count;
                f.1 -= e.count;
                if f.1 == 0 {
                    self.free.swap_remove(i);
                }
            } else if u64::from(self.tris_end) + u64::from(e.count) <= u64::from(self.tris_room) {
                spots.push((*k, self.tris_end));
                self.tris_end += e.count;
            } else {
                room = false;
                break;
            }
        }
        if !room {
            let all: u64 = self.meshes.values().map(|e| u64::from(e.count)).sum();
            if all * record > most {
                return false;
            }
            let size = (all + all / 2).max(1024).min(most / record);
            self.tris = util::storage_buffer(device, "ray query triangles", size * record);
            self.tris_room = size as u32;
            self.tris_end = 0;
            self.free.clear();
            spots.clear();
            for (k, e) in &self.meshes {
                spots.push((*k, self.tris_end));
                self.tris_end += e.count;
            }
        }
        for (k, first) in spots {
            if let Some(e) = self.meshes.get_mut(&k) {
                queue.write_buffer(
                    &self.tris,
                    u64::from(first) * record,
                    util::f32s(&records(&e.mesh)),
                );
                e.first = Some(first);
            }
        }
        true
    }
}

/// A structure for `room` objects.
fn tlas(device: &wgpu::Device, room: usize) -> wgpu::Tlas {
    device.create_tlas(&wgpu::CreateTlasDescriptor {
        label: Some("scene for ray queries"),
        max_instances: room.max(1) as u32,
        flags: wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE,
        update_mode: wgpu::AccelerationStructureUpdateMode::Build,
    })
}

/// What a mesh's structure is built from: its corners and triangles, and what they hold.
struct Input {
    mesh: MeshKey,
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    size: wgpu::BlasTriangleGeometrySizeDescriptor,
}

/// A buffer a mesh's structure is built from, holding `data`.
fn input(device: &wgpu::Device, queue: &wgpu::Queue, data: &[u8]) -> wgpu::Buffer {
    let b = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("mesh for ray queries"),
        size: (data.len() as u64).max(16).next_multiple_of(16),
        usage: wgpu::BufferUsages::BLAS_INPUT | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    // Whole words: the corners' and the triangles' are.
    queue.write_buffer(&b, 0, data);
    b
}

/// What a mesh's structure holds: its corners, `count` triangles, opaque or (cut out) asked.
fn size(mesh: &MeshData, count: usize, cut: bool) -> wgpu::BlasTriangleGeometrySizeDescriptor {
    wgpu::BlasTriangleGeometrySizeDescriptor {
        vertex_format: wgpu::VertexFormat::Float32x3,
        vertex_count: mesh.positions.len() as u32,
        index_format: Some(wgpu::IndexFormat::Uint32),
        index_count: Some(count as u32 * 3),
        flags: if cut {
            wgpu::AccelerationStructureGeometryFlags::NO_DUPLICATE_ANY_HIT_INVOCATION
        } else {
            wgpu::AccelerationStructureGeometryFlags::OPAQUE
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pathtrace::GpuBvh;

    /// Traces each ray (origin and the node count, direction and how far) twice: the nearest
    /// triangle (how far, -1 for none; its normal) and whether a shadow ray meets anything
    /// (and the nearest's colour).
    const TRACE_TEST: &str = "
@group(0) @binding(0) var<storage, read> rays: array<vec4<f32>>;
@group(0) @binding(1) var<storage, read_write> met: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read> rt_lights: array<GpuLight>;

@compute @workgroup_size(64)
fn cs_test(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if (2u * i + 1u >= arrayLength(&met)) {
        return;
    }
    let o = rays[2u * i];
    let d = rays[2u * i + 1u];
    let h = rt_trace(o.xyz, d.xyz, d.w, false, u32(o.w));
    let s = rt_trace(o.xyz, d.xyz, d.w, true, u32(o.w));
    var n = vec3<f32>(0.0);
    var c = vec3<f32>(0.0);
    if (h.found) {
        n = normalize(h.n);
        c = rt_material(h).color.rgb;
    }
    met[2u * i] = vec4<f32>(select(-1.0, h.t, h.found), n);
    met[2u * i + 1u] = vec4<f32>(select(0.0, 1.0, s.found), c);
}
";

    /// The nearest triangle a ray met (how far, its normal either way round, its colour).
    type Hit = (f32, Vec3, Vec3);

    /// `rays` traced against `items` on `device` as the renderer's shaders trace them (`have`
    /// made from them first): for each, the nearest triangle met and whether a shadow ray met
    /// anything.
    fn traced(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        have: &mut Option<GpuBvh>,
        items: &[DrawItem],
        rays: &[(Vec3, Vec3)],
    ) -> Option<Vec<(Option<Hit>, bool)>> {
        let module = module(
            device,
            "trace test",
            &[
                include_str!("shaders/structs.wgsl"),
                include_str!("shaders/rt.wgsl"),
                TRACE_TEST,
            ],
        );
        let pipeline = util::compute(device, &module, "cs_test");
        crate::pathtrace::refresh(device, queue, have, items);
        let scene = have.as_ref()?;
        let nodes = scene.nodes as f32;
        let data: Vec<f32> = rays
            .iter()
            .flat_map(|(o, d)| [o.x, o.y, o.z, nodes, d.x, d.y, d.z, 1e9])
            .collect();
        let input = util::storage_buffer(device, "rays", (data.len() * 4) as u64);
        queue.write_buffer(&input, 0, util::f32s(&data));
        let size = (rays.len() * 32) as u64;
        let out = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("met"),
            size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let read = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("met read"),
            size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let g0 = util::bind_at(
            device,
            &pipeline.get_bind_group_layout(0),
            &[(0, input.as_entire_binding()), (1, out.as_entire_binding())],
        );
        let g1 = scene.group(device, &pipeline.get_bind_group_layout(1));
        let mut encoder = device.create_command_encoder(&Default::default());
        util::dispatch(
            &mut encoder,
            &pipeline,
            &[&g0, &g1],
            [util::groups(rays.len() as u32, 64), 1, 1],
        );
        encoder.copy_buffer_to_buffer(&out, 0, &read, 0, size);
        queue.submit([encoder.finish()]);
        read.map_async(wgpu::MapMode::Read, .., |_| {});
        device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(std::time::Duration::from_secs(10)),
            })
            .ok()?;
        let bytes = read.get_mapped_range(..).ok()?;
        let floats: &[f32] = bytemuck::cast_slice(&bytes);
        Some(
            floats
                .as_chunks::<8>()
                .0
                .iter()
                .map(|m| {
                    let hit = (m[0] >= 0.0).then(|| {
                        (
                            m[0],
                            Vec3::new(m[1], m[2], m[3]),
                            Vec3::new(m[5], m[6], m[7]),
                        )
                    });
                    (hit, m[4] > 0.5)
                })
                .collect(),
        )
    }

    /// What the hierarchy says a ray meets ([`bvh::SceneBvh::trace`]): how far, the
    /// triangle's normal and colour.
    fn expected(bvh: &bvh::SceneBvh, o: Vec3, d: Vec3) -> Option<Hit> {
        let (t, k) = bvh.trace(o, d, 1e9)?;
        let tri = bvh.triangles.get(k)?;
        let n = Vec3::new(tri[4], tri[5], tri[6])
            .cross(Vec3::new(tri[8], tri[9], tri[10]))
            .normalize();
        let m = bvh.materials.get(tri[3].to_bits() as usize)?;
        Some((t, n, Vec3::new(m[0], m[1], m[2])))
    }

    /// The scene the rays are traced through: cubes turned all round, one stretched and
    /// mirrored below, and a cut-out leaf (its opaque half met, its clear half not) over it;
    /// `moved`, all of them somewhere else.
    fn scene(moved: bool) -> Vec<DrawItem> {
        let mut items = crate::bvh::tests::cubes(24);
        let mut big = crate::bvh::tests::cubes(1).remove(0);
        big.model = Mat4::from_translation(Vec3::new(0.0, -6.0, 0.0))
            * Mat4::from_scale(Vec3::new(3.0, 0.5, -2.0));
        big.tint = [0.2, 0.6, 0.9, 1.0];
        items.push(big);
        items.push(crate::bvh::tests::leaf(0.0, 100));
        if moved {
            for (i, it) in items.iter_mut().enumerate() {
                let f = i as f32;
                it.model =
                    Mat4::from_translation(Vec3::new(0.3, 0.25 - (f * 0.4).sin() * 0.2, -0.2))
                        * Mat4::from_rotation_z(0.15)
                        * it.model;
            }
        }
        items
    }

    /// Rays traced on the GPU meet what the hierarchy says they meet ([`bvh::SceneBvh::trace`]):
    /// walked by the compute shaders, and by the ray-tracing hardware where the GPU has it,
    /// at the same distances, triangles facing the same way, of the same colour; a cut-out
    /// leaf met only on its opaque half; shadow rays meet something exactly where the nearest
    /// is found. And again once everything has moved: the hardware's meshes aren't built
    /// again, only where their objects are.
    #[test]
    fn the_hardware_and_the_shaders_meet_the_same_triangles() {
        let _gpu = crate::tests::gpu_lock();
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
            return;
        };
        // From all round towards the middle, and straight down through the leaf.
        let mut rays = Vec::new();
        for i in 0..256 {
            let f = i as f32;
            let y = 1.0 - 2.0 * (f + 0.5) / 256.0;
            let a = f * 2.399_963;
            let r = (1.0 - y * y).sqrt();
            let o = Vec3::new(r * a.cos(), y, r * a.sin()) * 14.0;
            let aim = Vec3::new(
                (f * 0.37).sin() * 4.0,
                (f * 0.53).cos(),
                (f * 0.71).sin() * 4.0,
            );
            rays.push((o, (aim - o).normalize()));
        }
        for i in 0..64 {
            // Off the edges (the leaf's diagonal, the cubes' sides at ±0.5): there either
            // triangle, or neither, is as right.
            let (x, z) = ((i % 8) as f32 * 1.2 - 4.23, (i / 8) as f32 * 1.2 - 3.9);
            rays.push((Vec3::new(x, 5.0, z), Vec3::NEG_Y));
        }
        let mut modes = vec![false];
        if adapter
            .features()
            .contains(wgpu::Features::EXPERIMENTAL_RAY_QUERY)
        {
            modes.push(true);
        } else {
            eprintln!("no ray queries on this GPU: the shaders' walk alone");
        }
        for hw in modes {
            let mut d = wgpu::DeviceDescriptor {
                required_limits: crate::gpu::limits(&adapter.limits()),
                ..Default::default()
            };
            if hw {
                crate::gpu::add_ray_query(&adapter, &mut d);
            }
            let Ok((device, queue)) = pollster::block_on(adapter.request_device(&d)) else {
                return;
            };
            assert_eq!(enabled(&device), hw);
            let mut have = None;
            for moved in [false, true] {
                let items = scene(moved);
                let bvh = bvh::build(&items);
                let want: Vec<Option<Hit>> =
                    rays.iter().map(|(o, d)| expected(&bvh, *o, *d)).collect();
                let met = want.iter().filter(|e| e.is_some()).count();
                assert!(met > 64 && met < rays.len(), "{met} of {} met", rays.len());
                let leaf = Vec3::ONE;
                let big = Vec3::new(0.2, 0.6, 0.9);
                for colour in [leaf, big] {
                    assert!(
                        want.iter()
                            .any(|e| e.is_some_and(|h| h.2.distance(colour) < 0.05)),
                        "some rays meet {colour}"
                    );
                }
                let Some(got) = traced(&device, &queue, &mut have, &items, &rays) else {
                    return;
                };
                assert_eq!(got.len(), rays.len());
                let at = format!("(hardware {hw}, moved {moved})");
                for (i, ((hit, shadowed), want)) in got.iter().zip(&want).enumerate() {
                    match (hit, want) {
                        (None, None) => {}
                        (Some((t, n, c)), Some((wt, wn, wc))) => {
                            assert!(
                                (t - wt).abs() <= 1e-3 * wt.max(1.0),
                                "ray {i} {at}: {t} not {wt}"
                            );
                            // Where two triangles meet, either is the nearest.
                            if (t - wt).abs() > 1e-4 {
                                assert!(n.dot(*wn).abs() > 0.999, "ray {i} {at}: {n} not {wn}");
                                assert!(c.distance(*wc) < 1e-4, "ray {i} {at}: {c} not {wc}");
                            }
                        }
                        _ => unreachable!("ray {i} {at}: met {hit:?}, not {want:?}"),
                    }
                    assert_eq!(*shadowed, want.is_some(), "ray {i} {at}");
                }
                // The cube's mesh and the leaf's (cut out), built once.
                if let Some(scene) = have.as_ref().and_then(GpuBvh::hardware) {
                    assert_eq!(scene.built, 2, "{at}");
                    assert_eq!(scene.count, items.len() as u32, "{at}");
                }
                assert_eq!(have.as_ref().map(|b| b.hardware().is_some()), Some(hw));
            }
        }
    }

    /// A mesh no longer drawn keeps its structure a while (things come and go), then lets
    /// it go; drawn again, it's built again. A mesh's triangles are written once, wherever
    /// its objects are.
    #[test]
    fn meshes_no_longer_drawn_are_let_go_after_a_while() {
        let _gpu = crate::tests::gpu_lock();
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
            return;
        };
        if !adapter
            .features()
            .contains(wgpu::Features::EXPERIMENTAL_RAY_QUERY)
        {
            return;
        }
        let mut d = wgpu::DeviceDescriptor {
            required_limits: crate::gpu::limits(&adapter.limits()),
            ..Default::default()
        };
        crate::gpu::add_ray_query(&adapter, &mut d);
        let Ok((device, queue)) = pollster::block_on(adapter.request_device(&d)) else {
            return;
        };
        let all = scene(false);
        let Some(leaf) = all.last().cloned() else {
            unreachable!()
        };
        let mut s = HwScene::new(&device);
        assert!(s.update(&device, &queue, &all));
        assert_eq!((s.built, s.meshes.len(), s.count), (2, 2, all.len() as u32));
        // Written once each, however many objects draw them.
        let tris = |i: usize| all.get(i).map_or(0, |it| it.mesh.indices.len() / 3);
        assert_eq!(s.tris_end as usize, tris(0) + tris(all.len() - 1));
        for i in 0..KEEP {
            assert!(s.update(&device, &queue, std::slice::from_ref(&leaf)));
            assert_eq!(s.meshes.len(), 2, "kept after {i}");
            assert_eq!(s.count, 1);
        }
        assert!(s.update(&device, &queue, std::slice::from_ref(&leaf)));
        assert_eq!(s.meshes.len(), 1);
        assert!(s.update(&device, &queue, &all));
        assert_eq!((s.built, s.meshes.len()), (3, 2));
        let (lo, hi) = s.bounds;
        assert!(lo.y < -6.0 && hi.y > 2.0 && lo.x <= -5.0, "{lo} {hi}");
        // Cloth: a new mesh each time it moves, the last let go at once (nothing else has
        // it), its room taken by the next.
        let (end, built) = (s.tris_end, s.built);
        let mut cloth = all.clone();
        for i in 0..8 {
            if let Some(it) = cloth.first_mut() {
                let mut mesh = (*it.mesh).clone();
                mesh.revision += 1;
                if let Some(p) = mesh.positions.first_mut() {
                    p[1] += 0.1 * i as f32;
                }
                it.mesh = Arc::new(mesh);
            }
            assert!(s.update(&device, &queue, &cloth));
            assert!(s.meshes.len() <= 3, "{} meshes after {i}", s.meshes.len());
        }
        drop(cloth);
        assert!(s.update(&device, &queue, &all));
        assert_eq!(s.meshes.len(), 2);
        assert_eq!(s.built, built + 8);
        assert!(
            s.tris_end <= end + tris(0) as u32,
            "{} from {end}",
            s.tris_end
        );
        assert!(s.update(&device, &queue, &[]));
        assert_eq!(s.count, 0);
    }

    /// A mesh's triangles are kept in its own space: each, its edges from its first corner
    /// and its corners' texture coordinates (none: 0); one with a corner it hasn't is left
    /// out. An object's place is its matrix's first three rows.
    #[test]
    fn a_meshs_triangles_are_kept_in_its_own_space() {
        let mesh = MeshData {
            positions: vec![[1.0, 0.0, 0.0], [3.0, 0.0, 0.0], [1.0, 2.0, 5.0]],
            uvs: vec![[0.1, 0.2], [0.3, 0.4]],
            indices: vec![0, 1, 2, 0, 1, 7],
            ..Default::default()
        };
        assert_eq!(triangles(&mesh).collect::<Vec<_>>(), vec![[0, 1, 2]]);
        assert_eq!(
            records(&mesh),
            vec![2.0, 0.0, 0.0, 0.1, 0.0, 2.0, 5.0, 0.2, 0.3, 0.4, 0.0, 0.0]
        );
        let m =
            Mat4::from_translation(Vec3::new(4.0, 5.0, 6.0)) * Mat4::from_scale(Vec3::splat(2.0));
        assert_eq!(
            rows(&m),
            [2.0, 0.0, 0.0, 4.0, 0.0, 2.0, 0.0, 5.0, 0.0, 0.0, 2.0, 6.0]
        );
    }
}
