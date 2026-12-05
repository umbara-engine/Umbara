//! Rays traced by the GPU's ray-tracing hardware, where the device has ray queries (see
//! [`crate::gpu::ask_ray_query`]): the scene's triangles (the same ones [`crate::bvh`] keeps, in
//! its order, with its materials and cut-outs) in an acceleration structure the GPU builds, and
//! `rt_trace` a ray query against it (`shaders/rt_query.wgsl`). Elsewhere (and in the browser)
//! the shaders walk [`crate::bvh`]'s hierarchy themselves (`shaders/rt_walk.wgsl`). The rest of
//! what traces rays (materials, lights, reflections, realtime GI, the path traced view, the
//! lightmap bake) is the same either way.

use crate::bvh::SceneBvh;
use crate::util;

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

/// The scene's triangles as the hardware takes them: two geometries, the opaque triangles and
/// the cut-out ones (which rays meet only where their pictures are: the shader is asked), each
/// a run of corners; and which of the hierarchy's triangles each is.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Layout {
    /// Three corners a triangle (x, y, z each), the opaque triangles' first.
    pub corners: Vec<f32>,
    /// How many triangles each geometry has, as the structure lists them (one left out when
    /// it has none).
    pub geometries: Vec<(u32, bool)>,
    /// `rt_order`: where each geometry starts among the triangles (two, then the triangles'
    /// places in the hierarchy's.
    pub order: Vec<u32>,
}

/// How many of the hierarchy's triangles there are (after them, the cut-out ones' texture
/// records): what its leaves hold.
fn triangle_count(bvh: &SceneBvh) -> usize {
    bvh.nodes
        .iter()
        .map(|n| n[7].to_bits() as usize)
        .sum::<usize>()
        .min(bvh.triangles.len())
}

pub(crate) fn layout(bvh: &SceneBvh) -> Layout {
    let n = triangle_count(bvh);
    let tris = bvh.triangles.get(..n).unwrap_or_default();
    let cut = |t: &[f32; 12]| t[7].to_bits() != 0;
    let (opaque, cutout): (Vec<usize>, Vec<usize>) = (0..n).partition(|&k| !cut(&tris[k]));
    let mut corners = Vec::with_capacity(n * 9);
    for &k in opaque.iter().chain(&cutout) {
        let t = &tris[k];
        let v0 = [t[0], t[1], t[2]];
        corners.extend_from_slice(&v0);
        corners.extend_from_slice(&[v0[0] + t[4], v0[1] + t[5], v0[2] + t[6]]);
        corners.extend_from_slice(&[v0[0] + t[8], v0[1] + t[9], v0[2] + t[10]]);
    }
    let geometries: Vec<(u32, bool)> = [(opaque.len() as u32, true), (cutout.len() as u32, false)]
        .into_iter()
        .filter(|g| g.0 > 0)
        .collect();
    let second = geometries.first().map_or(0, |g| g.0);
    let mut order = vec![0, if geometries.len() > 1 { second } else { 0 }];
    order.extend(opaque.iter().chain(&cutout).map(|&k| k as u32));
    Layout {
        corners,
        geometries,
        order,
    }
}

/// The acceleration structure on the GPU, and the triangles' places in the hierarchy's.
pub(crate) struct HwScene {
    tlas: wgpu::Tlas,
    /// What the instance points at (kept while it's traced).
    _blas: Option<wgpu::Blas>,
    order: wgpu::Buffer,
}

impl HwScene {
    /// Its bindings in a tracing pipeline's group 1 (after the hierarchy's triangles and
    /// materials).
    pub fn entries(&self) -> [(u32, wgpu::BindingResource<'_>); 2] {
        [
            (3, self.tlas.as_binding()),
            (4, self.order.as_entire_binding()),
        ]
    }
}

/// Builds `bvh`'s triangles into an acceleration structure (on the GPU, at once); `None` if
/// they're more than the device takes (then nothing is met, as a hierarchy too big for its
/// buffers).
pub(crate) fn build(device: &wgpu::Device, queue: &wgpu::Queue, bvh: &SceneBvh) -> Option<HwScene> {
    let l = layout(bvh);
    let limits = device.limits();
    let triangles: u64 = l.geometries.iter().map(|g| u64::from(g.0)).sum();
    let corner_bytes = (l.corners.len() * 4) as u64;
    if triangles > u64::from(limits.max_blas_primitive_count)
        || corner_bytes > limits.max_buffer_size
        || (l.order.len() * 4) as u64 > limits.max_storage_buffer_binding_size
    {
        return None;
    }
    let order = util::storage_buffer(device, "ray query order", (l.order.len() * 4) as u64);
    queue.write_buffer(&order, 0, bytemuck::cast_slice(&l.order));
    let tlas = device.create_tlas(&wgpu::CreateTlasDescriptor {
        label: Some("scene for ray queries"),
        max_instances: 1,
        flags: wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE,
        update_mode: wgpu::AccelerationStructureUpdateMode::Build,
    });
    let mut tlas = tlas;
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("ray query build"),
    });
    let sizes: Vec<wgpu::BlasTriangleGeometrySizeDescriptor> = l
        .geometries
        .iter()
        .map(
            |&(count, opaque)| wgpu::BlasTriangleGeometrySizeDescriptor {
                vertex_format: wgpu::VertexFormat::Float32x3,
                vertex_count: count * 3,
                index_format: None,
                index_count: None,
                flags: if opaque {
                    wgpu::AccelerationStructureGeometryFlags::OPAQUE
                } else {
                    wgpu::AccelerationStructureGeometryFlags::NO_DUPLICATE_ANY_HIT_INVOCATION
                },
            },
        )
        .collect();
    let blas = (!sizes.is_empty()).then(|| {
        device.create_blas(
            &wgpu::CreateBlasDescriptor {
                label: Some("scene triangles"),
                flags: wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE,
                update_mode: wgpu::AccelerationStructureUpdateMode::Build,
            },
            wgpu::BlasGeometrySizeDescriptors::Triangles {
                descriptors: sizes.clone(),
            },
        )
    });
    match &blas {
        Some(blas) => {
            let corners = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("scene triangles' corners"),
                size: corner_bytes.max(16).next_multiple_of(16),
                usage: wgpu::BufferUsages::BLAS_INPUT | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            queue.write_buffer(&corners, 0, util::f32s(&l.corners));
            if let Some(slot) = tlas.get_mut_single(0) {
                *slot = Some(wgpu::TlasInstance::new(
                    blas,
                    [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0],
                    0,
                    0xff,
                ));
            }
            let mut first = 0;
            let geometry = sizes
                .iter()
                .zip(&l.geometries)
                .map(|(size, &(count, _))| {
                    let g = wgpu::BlasTriangleGeometry {
                        size,
                        vertex_buffer: &corners,
                        first_vertex: first * 3,
                        vertex_stride: 12,
                        index_buffer: None,
                        first_index: None,
                        transform_buffer: None,
                        transform_buffer_offset: None,
                    };
                    first += count;
                    g
                })
                .collect();
            encoder.build_acceleration_structures(
                &[wgpu::BlasBuildEntry {
                    blas,
                    geometry: wgpu::BlasGeometries::TriangleGeometries(geometry),
                }],
                [&tlas],
            );
        }
        None => encoder.build_acceleration_structures(&[], [&tlas]),
    }
    queue.submit([encoder.finish()]);
    Some(HwScene {
        tlas,
        _blas: blas,
        order,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;

    /// Traces each ray (origin and the node count, direction and how far) twice: the nearest
    /// triangle (how far, -1 for none; which, as bits) and whether a shadow ray meets anything.
    const TRACE_TEST: &str = "
@group(0) @binding(0) var<storage, read> rays: array<vec4<f32>>;
@group(0) @binding(1) var<storage, read_write> met: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read> rt_lights: array<GpuLight>;

@compute @workgroup_size(64)
fn cs_test(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if (i >= arrayLength(&met)) {
        return;
    }
    let o = rays[2u * i];
    let d = rays[2u * i + 1u];
    let h = rt_trace(o.xyz, d.xyz, d.w, false, u32(o.w));
    let s = rt_trace(o.xyz, d.xyz, d.w, true, u32(o.w));
    met[i] = vec4<f32>(select(-1.0, h.t, h.found), bitcast<f32>(h.tri), select(0.0, 1.0, s.found), 0.0);
}
";

    /// What a ray met: the nearest triangle (how far, which), and whether a shadow ray met
    /// anything.
    type Met = (Option<(f32, usize)>, bool);

    /// `rays` traced against `bvh` on `device` as the renderer's shaders trace them: for each,
    /// the nearest triangle met (how far, which) and whether a shadow ray met anything.
    fn traced(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bvh: &SceneBvh,
        rays: &[(Vec3, Vec3)],
    ) -> Option<Vec<Met>> {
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
        let gpu_bvh = crate::pathtrace::upload_bvh(device, queue, bvh);
        let nodes = gpu_bvh.nodes as f32;
        let data: Vec<f32> = rays
            .iter()
            .flat_map(|(o, d)| [o.x, o.y, o.z, nodes, d.x, d.y, d.z, 1e9])
            .collect();
        let input = util::storage_buffer(device, "rays", (data.len() * 4) as u64);
        queue.write_buffer(&input, 0, util::f32s(&data));
        let size = (rays.len() * 16) as u64;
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
        let g1 = gpu_bvh.group(device, &pipeline.get_bind_group_layout(1));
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
                .as_chunks::<4>()
                .0
                .iter()
                .map(|m| {
                    let hit = (m[0] >= 0.0).then(|| (m[0], m[1].to_bits() as usize));
                    (hit, m[2] > 0.5)
                })
                .collect(),
        )
    }

    /// Rays traced on the GPU meet what the hierarchy says they meet ([`SceneBvh::trace`]):
    /// walked by the compute shaders, and by the ray-tracing hardware where the GPU has it,
    /// the same triangles at the same distances, a cut-out leaf met only on its opaque half;
    /// shadow rays meet something exactly where the nearest is found.
    #[test]
    fn the_hardware_and_the_shaders_meet_the_same_triangles() {
        let _gpu = crate::tests::gpu_lock();
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
            return;
        };
        let mut items = crate::bvh::tests::cubes(24);
        items.push(crate::bvh::tests::leaf(0.0, 100));
        let bvh = crate::bvh::build(&items);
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
            // Off the edges (the leaf's diagonal, the first cube's sides at ±0.5): there either
            // triangle, or neither, is as right.
            let (x, z) = ((i % 8) as f32 * 1.2 - 4.23, (i / 8) as f32 * 1.2 - 3.9);
            rays.push((Vec3::new(x, 5.0, z), Vec3::NEG_Y));
        }
        let expected: Vec<Option<(f32, usize)>> =
            rays.iter().map(|(o, d)| bvh.trace(*o, *d, 1e9)).collect();
        let met = expected.iter().filter(|e| e.is_some()).count();
        assert!(met > 64 && met < rays.len(), "{met} of {} met", rays.len());
        let leaf_tris: Vec<usize> = (0..bvh.triangles.len())
            .filter(|&k| bvh.triangles.get(k).is_some_and(|t| t[7].to_bits() != 0))
            .filter(|&k| k < triangle_count(&bvh))
            .collect();
        assert!(
            expected
                .iter()
                .any(|e| e.is_some_and(|(_, k)| leaf_tris.contains(&k))),
            "some rays meet the leaf"
        );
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
            let Some(got) = traced(&device, &queue, &bvh, &rays) else {
                return;
            };
            assert_eq!(got.len(), rays.len());
            for (i, ((hit, shadowed), want)) in got.iter().zip(&expected).enumerate() {
                match (hit, want) {
                    (None, None) => {}
                    (Some((t, k)), Some((wt, wk))) => {
                        assert!(
                            (t - wt).abs() <= 1e-3 * wt.max(1.0),
                            "ray {i} (hardware {hw}): {t} not {wt}"
                        );
                        // Where two triangles meet, either is the nearest.
                        assert!(
                            k == wk || (t - wt).abs() < 1e-5,
                            "ray {i} (hardware {hw}): triangle {k} not {wk}"
                        );
                    }
                    _ => unreachable!("ray {i} (hardware {hw}): met {hit:?}, not {want:?}"),
                }
                assert_eq!(*shadowed, want.is_some(), "ray {i} (hardware {hw})");
            }
        }
    }

    /// The hardware's triangles are the hierarchy's: the opaque ones first, then the cut-out
    /// ones, each with its three corners, and `rt_order` says which of the hierarchy's each is
    /// (where each geometry starts, then the places).
    #[test]
    fn the_hardwares_triangles_are_the_hierarchys() {
        let tri = |x: f32, record: u32| {
            [
                x,
                0.0,
                0.0,
                f32::from_bits(0),
                1.0,
                0.0,
                0.0,
                f32::from_bits(record),
                0.0,
                1.0,
                0.0,
                0.0,
            ]
        };
        let leaf = |first: u32, count: u32| {
            [
                0.0,
                0.0,
                0.0,
                f32::from_bits(first),
                1.0,
                1.0,
                1.0,
                f32::from_bits(count),
            ]
        };
        // Three triangles (the middle one cut out), then its texture record.
        let bvh = SceneBvh {
            nodes: vec![leaf(0, 3)],
            triangles: vec![tri(0.0, 0), tri(5.0, 3), tri(9.0, 0), [0.0; 12]],
            materials: vec![[0.0; 8]],
            signature: 1,
        };
        let l = layout(&bvh);
        assert_eq!(l.geometries, vec![(2, true), (1, false)]);
        assert_eq!(l.order, vec![0, 2, 0, 2, 1]);
        assert_eq!(l.corners.len(), 27);
        assert_eq!(
            l.corners.get(..9),
            Some(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0][..])
        );
        assert_eq!(l.corners.get(18..21), Some(&[5.0, 0.0, 0.0][..]));
        // Cut-outs alone: their geometry is the first.
        let only = SceneBvh {
            nodes: vec![leaf(0, 1)],
            triangles: vec![tri(5.0, 1), [0.0; 12]],
            ..bvh
        };
        let l = layout(&only);
        assert_eq!(l.geometries, vec![(1, false)]);
        assert_eq!(l.order, vec![0, 0, 0]);
        assert_eq!(
            layout(&SceneBvh::default()),
            Layout {
                order: vec![0, 0],
                ..Layout::default()
            }
        );
    }
}
