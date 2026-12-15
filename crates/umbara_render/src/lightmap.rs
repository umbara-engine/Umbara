//! Baking lightmaps on the GPU (`shaders/lightmap_bake.wgsl`): each lightmapped object's
//! triangles drawn into the image where their lightmap coordinates put them (each texel's
//! place and normal in the world), then paths traced from every texel through the scene's
//! hierarchy, a few at a time, averaged; the texels no triangle covered take their
//! neighbours' light, so filtering at a chart's edge doesn't bring in black.
//!
//! What's baked is the light that reached the surface after bouncing off another (and the
//! sky's): lights' direct light stays in real time, with its shadows.

use crate::types::{DrawItem, View};
use crate::{Renderer, Target, cache, util};

/// An object to bake: its draw item (its mesh with lightmap coordinates, its second set) and
/// where its lightmap is in the image (scale xy, offset zw).
pub struct LightmapTarget {
    pub item: DrawItem,
    pub rect: [f32; 4],
}

/// Paths a texel each pass (so no single pass runs long enough for the GPU to give up).
const PER_PASS: u32 = 8;

impl Renderer {
    /// Bakes `targets`' lightmaps into one image `size` texels big: the scene as `template`
    /// lights it (its sky and lights), `items` all that light bounces off. Each texel: linear
    /// RGB, alpha 1 where a triangle covered it. `None` if the GPU couldn't read it back, or
    /// can't hold an image that big (a side beyond its textures', or texels beyond what it
    /// binds: 128 MB, 2896 a side, on the least of them).
    #[allow(clippy::too_many_arguments)]
    pub fn bake_lightmap(
        &mut self,
        template: &View,
        items: &[DrawItem],
        targets: &[LightmapTarget],
        size: [u32; 2],
        samples: u32,
        bounces: u32,
        progress: &mut dyn FnMut(f32),
    ) -> Option<Vec<[f32; 4]>> {
        let device = self.device.clone();
        let queue = self.queue.clone();
        let side = device.limits().max_texture_dimension_2d;
        if size.contains(&0)
            || size.iter().any(|&s| s > side)
            || !crate::pathtrace::accum_fits(&device, size)
        {
            return None;
        }
        // The template drawn once: its sky's maps made.
        let mut sky = Target::new(&device, [16, 16]);
        self.render(&mut sky, template, &[]);
        self.ensure_bvh(items);
        for t in targets {
            self.caches
                .mesh(&device, &queue, &t.item.mesh_key, &t.item.mesh);
        }
        // Each texel's place and normal.
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let world = util::texture(
            &device,
            "lightmap texels",
            size,
            1,
            1,
            wgpu::TextureFormat::Rgba32Float,
            usage,
        );
        let normal = util::texture(
            &device,
            "lightmap normals",
            size,
            1,
            1,
            wgpu::TextureFormat::Rgba16Float,
            usage,
        );
        let (world_v, normal_v) = (util::view(&world), util::view(&normal));
        let module = crate::hwrt::module(
            &device,
            "lightmap bake",
            &[
                include_str!("shaders/structs.wgsl"),
                include_str!("shaders/rt.wgsl"),
                include_str!("shaders/lightmap_bake.wgsl"),
            ],
        );
        let raster = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("lightmap texels"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_texels"),
                compilation_options: Default::default(),
                buffers: &[Some(cache::vertex_layout())],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_texels"),
                compilation_options: Default::default(),
                targets: &[
                    Some(wgpu::TextureFormat::Rgba32Float.into()),
                    Some(wgpu::TextureFormat::Rgba16Float.into()),
                ],
            }),
            multiview_mask: None,
            cache: None,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let clear = |view| {
                Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })
            };
            let groups: Vec<wgpu::BindGroup> = targets
                .iter()
                .map(|t| {
                    let m = t.item.model;
                    let mut data = m.to_cols_array().to_vec();
                    data.extend_from_slice(&m.inverse().transpose().to_cols_array());
                    data.extend_from_slice(&t.rect);
                    let b = util::uniform(&device, "lightmap object", (data.len() * 4) as u64);
                    queue.write_buffer(&b, 0, util::f32s(&data));
                    util::bind(
                        &device,
                        &raster.get_bind_group_layout(0),
                        &[b.as_entire_binding()],
                    )
                })
                .collect();
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("lightmap texels"),
                color_attachments: &[clear(&world_v), clear(&normal_v)],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&raster);
            for (t, g) in targets.iter().zip(&groups) {
                let Some(mesh) = self.caches.meshes.get(&*t.item.mesh_key) else {
                    continue;
                };
                pass.set_bind_group(0, g, &[]);
                self.caches.arena.bind(&mut pass, mesh.slot);
                pass.draw_indexed(mesh.slot.indices(), mesh.slot.base_vertex(), 0..1);
            }
        }
        queue.submit([encoder.finish()]);
        // The paths: explicit layouts (the texels' places aren't filterable).
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty,
            count: None,
        };
        let buffer = |read_only: bool| wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let plain = |dim| wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: false },
            view_dimension: dim,
            multisampled: false,
        };
        let layout0 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("lightmap bake"),
            entries: &[
                entry(
                    1,
                    wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                ),
                entry(2, plain(wgpu::TextureViewDimension::D2)),
                entry(3, plain(wgpu::TextureViewDimension::D2)),
                entry(4, buffer(false)),
                entry(5, buffer(true)),
                entry(
                    6,
                    wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::Cube,
                        multisampled: false,
                    },
                ),
                entry(
                    7,
                    wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                ),
            ],
        });
        // The scene as the device traces it (`hwrt::module`'s): the hardware's structure with
        // its triangles, materials and objects where it has ray queries (the bake failed
        // there, its layout the walked hierarchy's), the walked hierarchy elsewhere.
        let hierarchy = if crate::hwrt::enabled(&device) {
            vec![
                entry(1, buffer(true)),
                entry(2, buffer(true)),
                entry(
                    3,
                    wgpu::BindingType::AccelerationStructure {
                        vertex_return: false,
                    },
                ),
                entry(4, buffer(true)),
            ]
        } else {
            vec![
                entry(0, buffer(true)),
                entry(1, buffer(true)),
                entry(2, buffer(true)),
            ]
        };
        let layout1 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("lightmap bake hierarchy"),
            entries: &hierarchy,
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("lightmap bake"),
            bind_group_layouts: &[Some(&layout0), Some(&layout1)],
            immediate_size: 0,
        });
        let trace = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("lightmap bake"),
            layout: Some(&pl),
            module: &module,
            entry_point: Some("cs_bake"),
            compilation_options: Default::default(),
            cache: None,
        });
        let plan = crate::lighting::plan(template, &[], &[], None);
        let mut light_data = plan.data.clone();
        if light_data.is_empty() {
            light_data = vec![0.0; crate::lighting::LIGHT_SIZE];
        }
        let lights =
            util::storage_buffer(&device, "lightmap lights", (light_data.len() * 4) as u64);
        queue.write_buffer(&lights, 0, util::f32s(&light_data));
        let texels = u64::from(size[0]) * u64::from(size[1]);
        let accum = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("lightmap"),
            size: (texels * 16).max(16),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let params = util::uniform(&device, "lightmap bake", 48);
        let bvh = self.scene_bvh.as_ref().filter(|b| b.fits)?;
        let g1 = bvh.group(&device, &layout1);
        let g0 = util::bind_at(
            &device,
            &layout0,
            &[
                (1, params.as_entire_binding()),
                (2, util::tex(&world_v)),
                (3, util::tex(&normal_v)),
                (4, accum.as_entire_binding()),
                (5, lights.as_entire_binding()),
                (6, util::tex(&self.environment.specular_view)),
                (7, wgpu::BindingResource::Sampler(&self.linear_clamp)),
            ],
        );
        let samples = samples.max(1);
        let mut done = 0;
        let mut pass_index = 0u32;
        while done < samples {
            let n = PER_PASS.min(samples - done);
            queue.write_buffer(
                &params,
                0,
                util::f32s(&[
                    size[0] as f32,
                    size[1] as f32,
                    plan.count as f32,
                    bvh.nodes as f32,
                    pass_index as f32,
                    n as f32,
                    done as f32,
                    bounces as f32,
                    1.0,
                    0.0,
                    0.0,
                    0.0,
                ]),
            );
            let mut encoder = device.create_command_encoder(&Default::default());
            util::dispatch(
                &mut encoder,
                &trace,
                &[&g0, &g1],
                [util::groups(size[0], 8), util::groups(size[1], 8), 1],
            );
            queue.submit([encoder.finish()]);
            let _ = device.poll(wgpu::PollType::wait_indefinitely());
            done += n;
            pass_index += 1;
            progress(done as f32 / samples as f32);
        }
        // Read back.
        let read = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("lightmap read back"),
            size: (texels * 16).max(16),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(&accum, 0, &read, 0, (texels * 16).max(16));
        queue.submit([encoder.finish()]);
        let slice = read.slice(..);
        let ok = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = ok.clone();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            flag.store(r.is_ok(), std::sync::atomic::Ordering::Release);
        });
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        if !ok.load(std::sync::atomic::Ordering::Acquire) {
            return None;
        }
        let pixels: Vec<[f32; 4]> = {
            let data = slice.get_mapped_range().ok()?;
            data.as_chunks::<16>()
                .0
                .iter()
                .take(texels as usize)
                .map(|b| {
                    let f = |o: usize| f32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
                    [f(0), f(4), f(8), f(12)]
                })
                .collect()
        };
        read.unmap();
        Some(pixels)
    }
}

/// Texels no triangle covered (alpha 0) take the average of their covered neighbours',
/// `passes` times over: a chart's edge filters into its own light, not black.
pub fn dilate(pixels: &mut [[f32; 4]], size: [u32; 2], passes: u32) {
    let (w, h) = (size[0] as i64, size[1] as i64);
    for _ in 0..passes {
        let before = pixels.to_vec();
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) as usize;
                if before[i][3] > 0.0 {
                    continue;
                }
                let mut sum = [0.0f32; 3];
                let mut n = 0.0;
                for (dx, dy) in [
                    (-1, 0),
                    (1, 0),
                    (0, -1),
                    (0, 1),
                    (-1, -1),
                    (1, 1),
                    (-1, 1),
                    (1, -1),
                ] {
                    let (nx, ny) = (x + dx, y + dy);
                    if nx < 0 || ny < 0 || nx >= w || ny >= h {
                        continue;
                    }
                    let p = before[(ny * w + nx) as usize];
                    if p[3] > 0.0 {
                        for c in 0..3 {
                            sum[c] += p[c];
                        }
                        n += 1.0;
                    }
                }
                if n > 0.0 {
                    pixels[i] = [sum[0] / n, sum[1] / n, sum[2] / n, 0.5];
                }
            }
        }
    }
}

/// The image as half floats (RGBA, alpha 1), for a lightmap file.
pub fn to_half(pixels: &[[f32; 4]]) -> Vec<u16> {
    pixels
        .iter()
        .flat_map(|p| {
            [
                crate::post::half_bits(p[0].max(0.0)),
                crate::post::half_bits(p[1].max(0.0)),
                crate::post::half_bits(p[2].max(0.0)),
                crate::post::half_bits(1.0),
            ]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Empty texels take their covered neighbours' light; covered ones keep theirs.
    #[test]
    fn empty_texels_take_their_neighbours_light() {
        let mut p = vec![[0.0f32; 4]; 9];
        p[4] = [1.0, 0.5, 0.0, 1.0];
        dilate(&mut p, [3, 3], 1);
        assert!(p.iter().all(|t| t[3] > 0.0));
        assert_eq!(p[4], [1.0, 0.5, 0.0, 1.0]);
        assert_eq!(&p[0][..3], &[1.0, 0.5, 0.0]);
    }
}
