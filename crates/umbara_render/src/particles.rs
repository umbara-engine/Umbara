//! Particle systems on the GPU. Each view keeps its own particles: the CPU's emitter says how
//! many were born (and how much time went on), and here they're born (`cs_emit`, from the
//! emitter's shape or where a parent's particles asked: sub-emitters), moved (`cs_update`:
//! gravity, drag, noise, collisions with what the view's depth shows, trails, deaths), sorted
//! far to near when they blend (`particle_sort.wgsl`) and drawn in the transparent pass.

use std::collections::HashMap;

use glam::{Mat4, Vec3};

use crate::types::{ParticleDraw, ParticleLook};
use crate::util;

/// A mesh's vertices, indices and index count, as the renderer's cache has them.
/// A mesh's place in the mesh arena.
pub(crate) type MeshBuffers<'a> = Option<(&'a crate::arena::MeshArena, crate::arena::Slot)>;

/// Requests a system takes from its parents a frame (as `particles.wgsl`'s `MAX_REQUESTS`).
const MAX_REQUESTS: u64 = 256;
/// Bytes of a particle (as `Particle` in `particle_common.wgsl`).
const PARTICLE_SIZE: u64 = 64;
/// Bytes of `Params`.
const PARAMS_SIZE: u64 = 784 + 16 * 80;
/// Bytes between a sort's steps' uniforms (dynamic offsets' alignment).
const STEP_STRIDE: u64 = 256;
/// The most slots a system has.
const MAX_SLOTS: u32 = 65_536;

pub(crate) struct ParticlePipelines {
    sim_layout: wgpu::BindGroupLayout,
    emit: wgpu::ComputePipeline,
    update: wgpu::ComputePipeline,
    sort_layout: wgpu::BindGroupLayout,
    step_layout: wgpu::BindGroupLayout,
    keys: wgpu::ComputePipeline,
    sort: wgpu::ComputePipeline,
    draw_layout: wgpu::BindGroupLayout,
    billboard: [wgpu::RenderPipeline; 2],
    trail: [wgpu::RenderPipeline; 2],
    mesh: [wgpu::RenderPipeline; 2],
    /// A soft white dot: particles' picture when they have none.
    dot: wgpu::TextureView,
    sampler: wgpu::Sampler,
    /// Stand in for buffers a system doesn't have (a child's requests and state, trails): one
    /// each, as WebGPU won't have one buffer bound twice where it's written.
    dummy: wgpu::Buffer,
    dummy_state: wgpu::Buffer,
    dummy_trails: wgpu::Buffer,
}

/// A system's particles in a view.
pub(crate) struct GpuSystem {
    slots: u32,
    max: u32,
    particles: wgpu::Buffer,
    state: wgpu::Buffer,
    requests: wgpu::Buffer,
    trails: Option<(wgpu::Buffer, u32)>,
    keys: wgpu::Buffer,
    order: wgpu::Buffer,
    params: wgpu::Buffer,
    key_params: wgpu::Buffer,
    steps: wgpu::Buffer,
    step_count: u32,
    /// Sorted billboards' and trails' draws, with as many instances as are alive (counted
    /// when sorted): two sets of [`wgpu::util::DrawIndirectArgs`].
    draw_args: wgpu::Buffer,
    /// What the view has had of its emitter: births, seconds, generation.
    born: u64,
    time: f64,
    generation: u32,
    /// This frame: born by the emitter, and whether it's drawn sorted.
    spawn: u32,
    /// The frame it was last drawn (systems no longer drawn go).
    seen: u64,
    /// When it last had particles born (its emitter's seconds).
    last_birth: f64,
    /// Nothing can be alive: nothing born for longer than the longest life. Not moved,
    /// sorted nor drawn (a tyre's smoke between skids: 66 sort steps for nothing).
    idle: bool,
}

/// A view's particle systems, by id, and its camera for drawing them.
#[derive(Default)]
pub(crate) struct ViewParticles {
    systems: HashMap<u64, GpuSystem>,
    camera: Option<wgpu::Buffer>,
    frame: u64,
}

/// What drawing needs from the view.
pub(crate) struct ParticleView<'a> {
    pub view_proj: Mat4,
    /// Unjittered, for collisions.
    pub clean_view_proj: Mat4,
    pub eye: Vec3,
    pub sun_dir: Vec3,
    pub sun_color: Vec3,
    pub ambient: Vec3,
    pub depth: &'a wgpu::TextureView,
    pub depth_size: [u32; 2],
}

fn storage_entry(
    binding: u32,
    read_only: bool,
    stages: wgpu::ShaderStages,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: stages,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn uniform_entry(
    binding: u32,
    stages: wgpu::ShaderStages,
    dynamic: bool,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: stages,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: dynamic,
            min_binding_size: if dynamic {
                std::num::NonZeroU64::new(16)
            } else {
                None
            },
        },
        count: None,
    }
}

fn buffer(
    device: &wgpu::Device,
    label: &str,
    size: u64,
    usage: wgpu::BufferUsages,
) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size.max(16),
        usage,
        mapped_at_creation: false,
    })
}

const STORAGE: wgpu::BufferUsages = wgpu::BufferUsages::STORAGE
    .union(wgpu::BufferUsages::COPY_DST)
    .union(wgpu::BufferUsages::COPY_SRC);

impl ParticlePipelines {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> ParticlePipelines {
        let common = include_str!("shaders/particle_common.wgsl");
        let c = wgpu::ShaderStages::COMPUTE;
        let sim_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("particle simulation"),
            entries: &[
                uniform_entry(0, c, false),
                storage_entry(1, false, c),
                storage_entry(2, false, c),
                storage_entry(3, false, c),
                storage_entry(4, false, c),
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: c,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                storage_entry(6, false, c),
                storage_entry(7, false, c),
            ],
        });
        let sim_module = util::module(
            device,
            "particles",
            &[common, include_str!("shaders/particles.wgsl")],
        );
        let compute = |module: &wgpu::ShaderModule,
                       entry: &str,
                       layouts: &[Option<&wgpu::BindGroupLayout>]| {
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(entry),
                bind_group_layouts: layouts,
                immediate_size: 0,
            });
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&layout),
                module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let emit = compute(&sim_module, "cs_emit", &[Some(&sim_layout)]);
        let update = compute(&sim_module, "cs_update", &[Some(&sim_layout)]);

        let sort_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("particle sort"),
            entries: &[
                storage_entry(0, true, c),
                storage_entry(1, false, c),
                storage_entry(2, false, c),
                uniform_entry(3, c, false),
                storage_entry(4, false, c),
            ],
        });
        let step_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("particle sort step"),
            entries: &[uniform_entry(0, c, true)],
        });
        let sort_module = util::module(
            device,
            "particle sort",
            &[include_str!("shaders/particle_sort.wgsl")],
        );
        let keys = compute(&sort_module, "cs_keys", &[Some(&sort_layout)]);
        let sort = compute(
            &sort_module,
            "cs_sort",
            &[Some(&sort_layout), Some(&step_layout)],
        );

        let vf = wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT;
        let v = wgpu::ShaderStages::VERTEX;
        let draw_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("particle draw"),
            entries: &[
                uniform_entry(0, vf, false),
                storage_entry(1, true, v),
                storage_entry(2, true, v),
                storage_entry(3, true, v),
                uniform_entry(4, vf, false),
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let draw_module = util::module(
            device,
            "particle draw",
            &[common, include_str!("shaders/particle_draw.wgsl")],
        );
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("particle draw"),
            bind_group_layouts: &[Some(&draw_layout)],
            immediate_size: 0,
        });
        let alpha = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent::OVER,
        };
        let add = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Zero,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
        };
        let mesh_layout = Some(crate::cache::vertex_layout());
        let pipeline = |vs: &str, fs: &str, blend: wgpu::BlendState, mesh: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(vs),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &draw_module,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers: if mesh {
                        std::slice::from_ref(&mesh_layout)
                    } else {
                        &[]
                    },
                },
                primitive: wgpu::PrimitiveState {
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: util::DEPTH_FORMAT,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &draw_module,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: util::HDR_FORMAT,
                        blend: Some(blend),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let billboard = [
            pipeline("vs_billboard", "fs_particle", alpha, false),
            pipeline("vs_billboard", "fs_additive", add, false),
        ];
        let trail = [
            pipeline("vs_trail", "fs_particle", alpha, false),
            pipeline("vs_trail", "fs_additive", add, false),
        ];
        let mesh = [
            pipeline("vs_mesh", "fs_mesh", alpha, true),
            pipeline("vs_mesh", "fs_additive", add, true),
        ];
        ParticlePipelines {
            sim_layout,
            emit,
            update,
            sort_layout,
            step_layout,
            keys,
            sort,
            draw_layout,
            billboard,
            trail,
            mesh,
            dot: soft_dot(device, queue),
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("particles"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                ..Default::default()
            }),
            dummy: buffer(device, "particles: none", 64, STORAGE),
            dummy_state: buffer(device, "particles: no child", 16, STORAGE),
            dummy_trails: buffer(device, "particles: no trails", 64, STORAGE),
        }
    }

    /// Readies `draws`' systems in `vp` and moves them on (born, moved, sorted), in `encoder`.
    pub fn simulate(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        vp: &mut ViewParticles,
        draws: &[ParticleDraw],
        view: &ParticleView<'_>,
    ) {
        vp.frame += 1;
        let frame = vp.frame;
        // Made, remade (more slots, trails changed) and forgotten (cleared by a script).
        for d in draws {
            let slots = d.max.clamp(1, MAX_SLOTS).next_power_of_two();
            let trail_points = d.trail.map_or(0, |t| t.0.clamp(2, 32));
            let fits = vp.systems.get(&d.id).is_some_and(|s| {
                s.slots == slots && s.trails.as_ref().map_or(0, |t| t.1) == trail_points
            });
            if !fits {
                let s = GpuSystem::new(device, slots, trail_points, d);
                encoder.clear_buffer(&s.particles, 0, None);
                encoder.clear_buffer(&s.state, 0, None);
                vp.systems.insert(d.id, s);
            }
            let Some(s) = vp.systems.get_mut(&d.id) else {
                continue;
            };
            if s.generation != d.generation {
                s.generation = d.generation;
                encoder.clear_buffer(&s.particles, 0, None);
                encoder.clear_buffer(&s.state, 0, None);
                s.born = d.born;
            }
            s.max = d.max.clamp(1, slots);
            // Births the view hasn't had (not more than it can hold), and the time since.
            s.spawn = d.born.saturating_sub(s.born).min(u64::from(s.max)) as u32;
            s.born = d.born;
            s.seen = frame;
            if s.spawn > 0 || !d.emissions.is_empty() || d.time < s.last_birth {
                s.last_birth = d.time;
            }
            // (A sub-emitter's particles are asked for by its parent's, on the GPU: never
            // taken for idle.)
            let child = draws
                .iter()
                .any(|p| p.sub_emitter.as_ref().is_some_and(|c| c.target == d.id));
            s.idle = !child
                && d.time - s.last_birth > f64::from(d.lifetime[1].max(d.lifetime[0])) + 0.25;
        }
        vp.systems.retain(|_, s| s.seen == frame);

        let dts: HashMap<u64, f32> = draws
            .iter()
            .filter_map(|d| {
                let s = vp.systems.get_mut(&d.id)?;
                let dt = (d.time - s.time).clamp(0.0, 0.25) as f32;
                s.time = d.time;
                Some((d.id, dt))
            })
            .collect();
        let active: Vec<&ParticleDraw> = draws
            .iter()
            .filter(|d| vp.systems.get(&d.id).is_some_and(|s| !s.idle))
            .collect();
        let draws = active.as_slice();
        for d in draws {
            let Some(s) = vp.systems.get(&d.id) else {
                continue;
            };
            let child = d.sub_emitter.and_then(|c| vp.systems.get(&c.target));
            let words = params(
                d,
                s,
                dts.get(&d.id).copied().unwrap_or(0.0),
                child.is_some(),
                view,
                frame,
            );
            queue.write_buffer(&s.params, 0, bytemuck::cast_slice(&words));
        }
        let groups: Vec<(u64, wgpu::BindGroup)> = draws
            .iter()
            .filter_map(|d| {
                let s = vp.systems.get(&d.id)?;
                let child = d.sub_emitter.and_then(|c| vp.systems.get(&c.target));
                let (child_requests, child_state) = match child {
                    Some(c) => (&c.requests, &c.state),
                    None => (&self.dummy, &self.dummy_state),
                };
                let trails = s.trails.as_ref().map_or(&self.dummy_trails, |t| &t.0);
                let g = util::bind(
                    device,
                    &self.sim_layout,
                    &[
                        s.params.as_entire_binding(),
                        s.particles.as_entire_binding(),
                        s.state.as_entire_binding(),
                        s.requests.as_entire_binding(),
                        trails.as_entire_binding(),
                        util::tex(view.depth),
                        child_requests.as_entire_binding(),
                        child_state.as_entire_binding(),
                    ],
                );
                Some((d.id, g))
            })
            .collect();
        // Born: what the emitters made and what parents asked for last frame; then the asking
        // starts again.
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.emit);
            for (id, g) in &groups {
                let Some(s) = vp.systems.get(id) else {
                    continue;
                };
                pass.set_bind_group(0, g, &[]);
                let n = u64::from(s.spawn) + MAX_REQUESTS;
                pass.dispatch_workgroups(n.div_ceil(64) as u32, 1, 1);
            }
        }
        for (id, _) in &groups {
            if let Some(s) = vp.systems.get(id) {
                encoder.clear_buffer(&s.state, 4, Some(4));
            }
        }
        // Moved (and asking their children for more).
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.update);
            for (id, g) in &groups {
                let Some(s) = vp.systems.get(id) else {
                    continue;
                };
                pass.set_bind_group(0, g, &[]);
                pass.dispatch_workgroups(s.slots.div_ceil(64), 1, 1);
            }
        }
        // Their order: far to near for those blended over what's behind, as they are for the
        // rest.
        let mut pass = encoder.begin_compute_pass(&Default::default());
        for d in draws {
            let Some(s) = vp.systems.get(&d.id) else {
                continue;
            };
            let mut kp: Vec<f32> = d.world.to_cols_array().to_vec();
            kp.extend([
                view.eye.x,
                view.eye.y,
                view.eye.z,
                if d.world_space { 1.0 } else { 0.0 },
            ]);
            queue.write_buffer(&s.key_params, 0, util::f32s(&kp));
            let trail_vertices = s.trails.as_ref().map_or(0, |t| (t.1 - 1) * 6);
            queue.write_buffer(
                &s.draw_args,
                0,
                bytemuck::cast_slice(&[6u32, 0, 0, 0, trail_vertices, 0, 0, 0]),
            );
            let g = util::bind(
                device,
                &self.sort_layout,
                &[
                    s.particles.as_entire_binding(),
                    s.keys.as_entire_binding(),
                    s.order.as_entire_binding(),
                    s.key_params.as_entire_binding(),
                    s.draw_args.as_entire_binding(),
                ],
            );
            pass.set_pipeline(&self.keys);
            pass.set_bind_group(0, &g, &[]);
            pass.dispatch_workgroups(s.slots.div_ceil(64), 1, 1);
            if d.additive {
                continue;
            }
            let steps = util::bind(
                device,
                &self.step_layout,
                &[wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &s.steps,
                    offset: 0,
                    size: std::num::NonZeroU64::new(16),
                })],
            );
            pass.set_pipeline(&self.sort);
            pass.set_bind_group(0, &g, &[]);
            for k in 0..s.step_count {
                pass.set_bind_group(1, &steps, &[(u64::from(k) * STEP_STRIDE) as u32]);
                pass.dispatch_workgroups(s.slots.div_ceil(64), 1, 1);
            }
        }
    }

    /// The camera drawing goes through: made the first time.
    pub fn camera(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        vp: &mut ViewParticles,
        view: &ParticleView<'_>,
    ) {
        let buffer = vp
            .camera
            .get_or_insert_with(|| util::uniform(device, "particle camera", 128));
        let mut data: Vec<f32> = view.view_proj.to_cols_array().to_vec();
        data.extend([view.eye.x, view.eye.y, view.eye.z, 1.0]);
        data.extend([view.sun_dir.x, view.sun_dir.y, view.sun_dir.z, 0.0]);
        data.extend([view.sun_color.x, view.sun_color.y, view.sun_color.z, 0.0]);
        data.extend([view.ambient.x, view.ambient.y, view.ambient.z, 0.0]);
        queue.write_buffer(buffer, 0, util::f32s(&data));
    }

    /// The bind groups drawing `draws` needs (their pictures by id, or the soft dot).
    pub fn draw_groups(
        &self,
        device: &wgpu::Device,
        vp: &ViewParticles,
        draws: &[ParticleDraw],
        textures: &HashMap<u64, (wgpu::TextureView, wgpu::Sampler)>,
    ) -> Vec<(usize, wgpu::BindGroup)> {
        let Some(camera) = &vp.camera else {
            return Vec::new();
        };
        draws
            .iter()
            .enumerate()
            .filter_map(|(i, d)| {
                let s = vp.systems.get(&d.id).filter(|s| !s.idle)?;
                let trails = s.trails.as_ref().map_or(&self.dummy_trails, |t| &t.0);
                // Their picture, sampled as its import says (pixel art's point filtering).
                let (tex, sampler) = textures
                    .get(&d.id)
                    .map_or((&self.dot, &self.sampler), |(t, s)| (t, s));
                let g = util::bind(
                    device,
                    &self.draw_layout,
                    &[
                        s.params.as_entire_binding(),
                        s.particles.as_entire_binding(),
                        s.order.as_entire_binding(),
                        trails.as_entire_binding(),
                        camera.as_entire_binding(),
                        util::tex(tex),
                        wgpu::BindingResource::Sampler(sampler),
                    ],
                );
                Some((i, g))
            })
            .collect()
    }

    /// Draws `draws` (with their `groups`) into `pass`: quads, meshes (`mesh` finds a mesh's
    /// buffers by key) and trails.
    pub fn draw<'a>(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        vp: &ViewParticles,
        draws: &[ParticleDraw],
        groups: &[(usize, wgpu::BindGroup)],
        mesh: &dyn Fn(&str) -> MeshBuffers<'a>,
    ) {
        for (i, g) in groups {
            let d = &draws[*i];
            let Some(s) = vp.systems.get(&d.id) else {
                continue;
            };
            let blend = usize::from(d.additive);
            pass.set_bind_group(0, g, &[]);
            match &d.look {
                ParticleLook::Mesh(key, _) => {
                    if let Some((arena, slot)) = mesh(key) {
                        pass.set_pipeline(&self.mesh[blend]);
                        arena.bind(pass, slot);
                        pass.draw_indexed(slot.indices(), slot.base_vertex(), 0..s.slots);
                    }
                }
                _ => {
                    pass.set_pipeline(&self.billboard[blend]);
                    if d.additive {
                        pass.draw(0..6, 0..s.slots);
                    } else {
                        // Sorted: those alive first, as many as were counted.
                        pass.draw_indirect(&s.draw_args, 0);
                    }
                }
            }
            if let Some((_, points)) = &s.trails {
                pass.set_pipeline(&self.trail[blend]);
                if d.additive {
                    pass.draw(0..(points - 1) * 6, 0..s.slots);
                } else {
                    pass.draw_indirect(&s.draw_args, 16);
                }
            }
        }
    }
}

impl GpuSystem {
    fn new(device: &wgpu::Device, slots: u32, trail_points: u32, d: &ParticleDraw) -> GpuSystem {
        let n = u64::from(slots);
        // The bitonic sort's steps for `slots` elements: (j, k) pairs, each at its own offset.
        let mut steps: Vec<[u32; 4]> = Vec::new();
        let mut k = 2;
        while k <= slots {
            let mut j = k / 2;
            while j > 0 {
                steps.push([j, k, slots, 0]);
                j /= 2;
            }
            k *= 2;
        }
        let mut step_bytes = vec![0u8; steps.len().max(1) * STEP_STRIDE as usize];
        for (i, s) in steps.iter().enumerate() {
            let at = i * STEP_STRIDE as usize;
            step_bytes[at..at + 16].copy_from_slice(bytemuck::cast_slice(s));
        }
        use wgpu::util::DeviceExt;
        GpuSystem {
            slots,
            max: d.max.clamp(1, slots),
            particles: buffer(device, "particles", n * PARTICLE_SIZE, STORAGE),
            state: buffer(device, "particle state", 16, STORAGE),
            requests: buffer(device, "particle requests", MAX_REQUESTS * 16, STORAGE),
            trails: (trail_points > 0).then(|| {
                (
                    buffer(
                        device,
                        "particle trails",
                        n * u64::from(trail_points) * 16,
                        STORAGE,
                    ),
                    trail_points,
                )
            }),
            keys: buffer(device, "particle keys", n * 4, STORAGE),
            order: buffer(device, "particle order", n * 4, STORAGE),
            params: util::uniform(device, "particle params", PARAMS_SIZE),
            key_params: util::uniform(device, "particle key params", 80),
            steps: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("particle sort steps"),
                contents: &step_bytes,
                usage: wgpu::BufferUsages::UNIFORM,
            }),
            step_count: steps.len() as u32,
            draw_args: buffer(
                device,
                "particle draw arguments",
                32,
                wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::INDIRECT
                    | wgpu::BufferUsages::COPY_DST
                    | wgpu::BufferUsages::COPY_SRC,
            ),
            born: d.born,
            time: d.time,
            generation: d.generation,
            spawn: 0,
            seen: 0,
            last_birth: d.time,
            idle: false,
        }
    }
}

/// `Params` (see `particle_common.wgsl`) as words.
fn params(
    d: &ParticleDraw,
    s: &GpuSystem,
    dt: f32,
    has_child: bool,
    view: &ParticleView<'_>,
    frame: u64,
) -> Vec<u32> {
    let f = |v: f32| v.to_bits();
    let mut w: Vec<u32> = Vec::with_capacity((PARAMS_SIZE / 4) as usize);
    let mat = |w: &mut Vec<u32>, m: Mat4| w.extend(m.to_cols_array().map(f));
    mat(&mut w, d.world);
    mat(&mut w, d.world.inverse());
    mat(&mut w, view.clean_view_proj);
    mat(&mut w, view.clean_view_proj.inverse());
    let first = (d.born.wrapping_sub(u64::from(s.spawn))) as u32;
    w.extend([s.spawn, first, s.max, d.seed]);
    let mut flags = 0u32;
    if d.world_space {
        flags |= 1;
    }
    if d.noise.is_some() {
        flags |= 2;
    }
    if let Some(c) = &d.collision {
        flags |= 4;
        if c.kill {
            flags |= 64;
        }
    }
    if s.trails.is_some() {
        flags |= 8;
    }
    if let Some(sub) = &d.sub_emitter {
        flags |= if sub.on_collision { 32 } else { 16 };
    }
    if let Some(sh) = &d.sheet {
        flags |= 1024;
        if sh.random_start {
            flags |= 128;
        }
        if sh.fps.is_some() {
            flags |= 256;
        }
    }
    if has_child {
        flags |= 512;
    }
    let render = match d.look {
        ParticleLook::Billboard => 0,
        ParticleLook::Stretched(_) => 1,
        ParticleLook::Mesh(..) => 2,
    };
    w.extend([
        flags,
        d.shape,
        render,
        d.sub_emitter.map_or(0, |c| c.count.min(32)),
    ]);
    let stretch = match d.look {
        ParticleLook::Stretched(k) => k,
        _ => 0.0,
    };
    let v4 = |w: &mut Vec<u32>, a: [f32; 4]| w.extend(a.map(f));
    v4(&mut w, [dt, d.time as f32, (frame % 100_000) as f32, 0.0]);
    v4(&mut w, [d.radius, d.angle, stretch, 0.0]);
    v4(&mut w, [d.box_size.x, d.box_size.y, d.box_size.z, 0.0]);
    v4(
        &mut w,
        [d.lifetime[0], d.lifetime[1], d.speed[0], d.speed[1]],
    );
    v4(&mut w, [d.size[0], d.size[1], d.spin[0], d.spin[1]]);
    v4(&mut w, [d.gravity.x, d.gravity.y, d.gravity.z, d.drag]);
    let noise = d.noise.unwrap_or([0.0; 3]);
    v4(&mut w, [noise[0], noise[1], noise[2], 0.0]);
    let c = d.collision.unwrap_or(crate::types::ParticleCollision {
        bounce: 0.0,
        keep: 1.0,
        lifetime_loss: 0.0,
        kill: false,
    });
    v4(&mut w, [c.bounce, c.keep, c.lifetime_loss, 0.5]);
    let sheet = d.sheet.map_or([1.0, 1.0, 0.0, 0.0], |s| {
        [
            s.columns.max(1) as f32,
            s.rows.max(1) as f32,
            s.fps.unwrap_or(0.0),
            0.0,
        ]
    });
    v4(&mut w, sheet);
    let trail = d.trail.map_or([0.0; 4], |(p, secs, width)| {
        [p.clamp(2, 32) as f32, secs.max(0.01), width, 0.0]
    });
    v4(&mut w, trail);
    let [dw, dh] = view.depth_size;
    v4(
        &mut w,
        [
            dw as f32,
            dh as f32,
            1.0 / dw.max(1) as f32,
            1.0 / dh.max(1) as f32,
        ],
    );
    for c in d.colors {
        v4(&mut w, c);
    }
    for k in 0..4 {
        v4(
            &mut w,
            [
                d.sizes[k * 4],
                d.sizes[k * 4 + 1],
                d.sizes[k * 4 + 2],
                d.sizes[k * 4 + 3],
            ],
        );
    }
    // Scripts' emissions with parameters: which (the first's number, how many, what's
    // set), where they start, how they go, their colour, size and life.
    for k in 0..16 {
        let e = d.emissions.get(k).copied().unwrap_or_default();
        let flags = u32::from(e.position.is_some())
            | u32::from(e.velocity.is_some()) << 1
            | u32::from(e.color.is_some()) << 2
            | u32::from(e.size.is_some()) << 3
            | u32::from(e.lifetime.is_some()) << 4;
        w.extend([e.first as u32, e.count, flags, 0]);
        let p = e.position.unwrap_or_default();
        let v = e.velocity.unwrap_or_default();
        v4(&mut w, [p.x, p.y, p.z, 0.0]);
        v4(&mut w, [v.x, v.y, v.z, 0.0]);
        v4(&mut w, e.color.unwrap_or([1.0; 4]));
        v4(
            &mut w,
            [e.size.unwrap_or(0.0), e.lifetime.unwrap_or(0.0), 0.0, 0.0],
        );
    }
    debug_assert_eq!(w.len() as u64 * 4, PARAMS_SIZE);
    w
}

/// A white dot fading to nothing at its edge.
fn soft_dot(device: &wgpu::Device, queue: &wgpu::Queue) -> wgpu::TextureView {
    let n = 64u32;
    let mut rgba = Vec::with_capacity((n * n * 4) as usize);
    for y in 0..n {
        for x in 0..n {
            let dx = (x as f32 + 0.5) / n as f32 * 2.0 - 1.0;
            let dy = (y as f32 + 0.5) / n as f32 * 2.0 - 1.0;
            let r = (dx * dx + dy * dy).sqrt();
            let a = (1.0 - r).clamp(0.0, 1.0);
            let a = a * a * (3.0 - 2.0 * a);
            rgba.extend([255, 255, 255, (a * 255.0).round() as u8]);
        }
    }
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("particle dot"),
        size: wgpu::Extent3d {
            width: n,
            height: n,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        texture.as_image_copy(),
        &rgba,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(n * 4),
            rows_per_image: Some(n),
        },
        wgpu::Extent3d {
            width: n,
            height: n,
            depth_or_array_layers: 1,
        },
    );
    util::view(&texture)
}

/// The CPU's twin of the shaders' random numbers (`pcg` and `rand` in
/// `particle_common.wgsl`): a particle's lifetime as the GPU gives it, to count those alive.
pub fn particle_lifetime(seed: u32, number: u32, min: f32, max: f32) -> f32 {
    let h = pcg(seed ^ pcg(number));
    let r = (pcg(h.wrapping_add(0x9e37_79b9)) >> 8) as f32 / 16_777_216.0;
    (min + (max - min) * r).max(1e-3)
}

fn pcg(v: u32) -> u32 {
    let s = v.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
    let w = ((s >> ((s >> 28) + 4)) ^ s).wrapping_mul(277_803_737);
    (w >> 22) ^ w
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draw() -> ParticleDraw {
        ParticleDraw {
            emissions: Vec::new(),
            id: 42,
            world: Mat4::IDENTITY,
            max: 64,
            born: 0,
            time: 0.0,
            generation: 0,
            seed: 7,
            world_space: true,
            shape: 0,
            radius: 0.0,
            angle: 0.0,
            box_size: Vec3::ONE,
            lifetime: [1.0, 3.0],
            speed: [0.0, 0.0],
            size: [0.6, 0.6],
            spin: [0.0, 0.0],
            gravity: Vec3::ZERO,
            drag: 0.0,
            colors: [[1.0, 1.0, 1.0, 1.0]; 16],
            sizes: [1.0; 16],
            noise: None,
            collision: None,
            sheet: None,
            trail: None,
            sub_emitter: None,
            look: ParticleLook::Billboard,
            additive: true,
            texture: None,
        }
    }

    /// The lifetimes of a system's live particles, read back from the GPU.
    fn lifetimes(device: &wgpu::Device, queue: &wgpu::Queue, s: &GpuSystem) -> Vec<f32> {
        let words: Vec<f32> = bytemuck::cast_slice(&read(
            device,
            queue,
            &s.particles,
            u64::from(s.slots) * PARTICLE_SIZE,
        ))
        .to_vec();
        words
            .as_chunks::<16>()
            .0
            .iter()
            .map(|p| p[7])
            .filter(|&life| life > 0.0)
            .collect()
    }

    /// `size` bytes of `buffer`, read back from the GPU (as words).
    fn read(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        buffer: &wgpu::Buffer,
        size: u64,
    ) -> Vec<u32> {
        let read = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut e = device.create_command_encoder(&Default::default());
        e.copy_buffer_to_buffer(buffer, 0, &read, 0, size);
        queue.submit([e.finish()]);
        read.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        let _ = device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(std::time::Duration::from_secs(5)),
        });
        let Ok(data) = read.slice(..).get_mapped_range() else {
            return Vec::new();
        };
        bytemuck::cast_slice(&data).to_vec()
    }

    /// Sorted billboards and trails are drawn as many times as particles are alive (counted
    /// on the GPU), not once a slot.
    #[test]
    fn sorted_particles_draw_only_those_alive() {
        let Some((device, queue, _gpu)) = crate::tests::device() else {
            return;
        };
        let mut renderer = crate::Renderer::new(&device, &queue);
        let mut target = crate::Target::new(&device, [64, 64]);
        let (mut view, _) = crate::tests::red_cube_view();
        let mut d = draw();
        d.additive = false;
        d.trail = Some((4, 0.5, 0.5));
        view.particles = vec![d.clone()];
        renderer.render(&mut target, &view, &[]);
        d.born = 20;
        d.time = 0.1;
        view.particles = vec![d.clone()];
        renderer.render(&mut target, &view, &[]);
        let Some(img) = renderer.read_pixels(&target) else {
            unreachable!()
        };
        let at = |x: usize, y: usize| u32::from(img.rgba[(y * 64 + x) * 4]);
        assert!(at(32, 32) > at(2, 2) + 40, "drawn");
        let Some(s) = target.views[0]
            .as_ref()
            .and_then(|v| v.particles.systems.get(&42))
        else {
            unreachable!()
        };
        assert_eq!(s.slots, 64);
        assert_eq!(
            read(&device, &queue, &s.draw_args, 32),
            vec![6, 20, 0, 0, 3 * 6, 20, 0, 0],
            "20 of 64 slots"
        );
    }

    /// What every slot holds, as words (position, age, velocity, life, size, …).
    fn slots(device: &wgpu::Device, queue: &wgpu::Queue, s: &GpuSystem) -> Vec<[f32; 16]> {
        let size = u64::from(s.slots) * PARTICLE_SIZE;
        let read = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut e = device.create_command_encoder(&Default::default());
        e.copy_buffer_to_buffer(&s.particles, 0, &read, 0, size);
        queue.submit([e.finish()]);
        read.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        let _ = device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(std::time::Duration::from_secs(5)),
        });
        let Ok(data) = read.slice(..).get_mapped_range() else {
            return Vec::new();
        };
        let words: &[f32] = bytemuck::cast_slice(&data);
        words.as_chunks::<16>().0.to_vec()
    }

    /// Particles a script emitted with parameters start where it said, as it said.
    #[test]
    fn emissions_with_parameters_set_what_their_particles_start_with() {
        let Some((device, queue, _gpu)) = crate::tests::device() else {
            return;
        };
        let mut renderer = crate::Renderer::new(&device, &queue);
        let mut target = crate::Target::new(&device, [64, 64]);
        let (mut view, _) = crate::tests::red_cube_view();
        let mut d = draw();
        view.particles = vec![d.clone()];
        renderer.render(&mut target, &view, &[]);
        d.born = 5;
        d.time = 0.001;
        d.emissions = vec![crate::types::ParticleEmission {
            time: 0.0,
            first: 0,
            count: 5,
            position: Some(glam::Vec3::new(3.0, 4.0, 5.0)),
            velocity: Some(glam::Vec3::ZERO),
            color: Some([1.0, 0.0, 0.0, 1.0]),
            size: Some(0.25),
            lifetime: Some(7.0),
        }];
        view.particles = vec![d.clone()];
        renderer.render(&mut target, &view, &[]);
        let Some(s) = target.views[0]
            .as_ref()
            .and_then(|v| v.particles.systems.get(&42))
        else {
            unreachable!()
        };
        let alive: Vec<[f32; 16]> = slots(&device, &queue, s)
            .into_iter()
            .filter(|p| p[7] > 0.0)
            .collect();
        assert_eq!(alive.len(), 5);
        for p in alive {
            assert!(
                (glam::Vec3::new(p[0], p[1], p[2]) - glam::Vec3::new(3.0, 4.0, 5.0)).length()
                    < 0.05,
                "{p:?}"
            );
            assert_eq!(p[7], 7.0);
            assert_eq!(p[8], 0.25);
            assert_eq!(p[14].to_bits(), 0xff00_00ff, "red, as four bytes");
        }
    }

    #[test]
    fn every_module_runs_and_sub_emitters_get_their_parents_deaths() {
        let Some((device, queue, _gpu)) = crate::tests::device() else {
            return;
        };
        let mut renderer = crate::Renderer::new(&device, &queue);
        let mut target = crate::Target::new(&device, [64, 64]);
        let (mut view, items) = crate::tests::red_cube_view();
        // A parent dying fast, blended (sorted), with trails, a texture sheet, noise and
        // collisions; its child meshes, getting 3 where each dies.
        let mut parent = draw();
        parent.lifetime = [0.05, 0.05];
        parent.speed = [1.0, 2.0];
        parent.additive = false;
        parent.trail = Some((8, 0.3, 1.0));
        parent.sheet = Some(crate::types::ParticleSheet {
            columns: 2,
            rows: 2,
            fps: None,
            random_start: true,
        });
        parent.noise = Some([1.0, 0.5, 0.5]);
        parent.collision = Some(crate::types::ParticleCollision {
            bounce: 0.5,
            keep: 0.8,
            lifetime_loss: 0.0,
            kill: false,
        });
        parent.sub_emitter = Some(crate::types::ParticleSubEmitter {
            target: 43,
            count: 3,
            on_collision: false,
        });
        let mut child = draw();
        child.id = 43;
        child.lifetime = [5.0, 5.0];
        child.additive = false;
        let Some(cube) = umbara_assets::mesh::builtin("cube") else {
            unreachable!()
        };
        child.look = ParticleLook::Mesh("builtin:cube".into(), cube);
        for frame in 1..=4u64 {
            // A view makes the births since it first saw the system: none on its first frame.
            parent.born = if frame >= 2 { 10 } else { 0 };
            parent.time = frame as f64 * 0.1;
            child.time = parent.time;
            view.particles = vec![parent.clone(), child.clone()];
            renderer.render(&mut target, &view, &items);
        }
        let Some(vt) = target.views[0].as_ref() else {
            unreachable!()
        };
        let (Some(p), Some(c)) = (vt.particles.systems.get(&42), vt.particles.systems.get(&43))
        else {
            unreachable!()
        };
        assert!(
            lifetimes(&device, &queue, p).is_empty(),
            "the parent's died"
        );
        assert_eq!(
            lifetimes(&device, &queue, c).len(),
            30,
            "and its child got 3 for each of the 10"
        );
    }

    #[test]
    fn gpu_particles_live_as_the_cpu_counts_them_and_draw() {
        let Some((device, queue, _gpu)) = crate::tests::device() else {
            return;
        };
        let mut renderer = crate::Renderer::new(&device, &queue);
        let mut target = crate::Target::new(&device, [64, 64]);
        let (mut view, _) = crate::tests::red_cube_view();
        let mut d = draw();
        view.particles = vec![d.clone()];
        renderer.render(&mut target, &view, &[]);
        // 20 born since: the view makes them.
        d.born = 20;
        d.time = 0.1;
        view.particles = vec![d.clone()];
        renderer.render(&mut target, &view, &[]);
        let Some(img) = renderer.read_pixels(&target) else {
            unreachable!()
        };
        let at = |x: usize, y: usize| u32::from(img.rgba[(y * 64 + x) * 4]);
        assert!(
            at(32, 32) > at(2, 2) + 40,
            "drawn: {} vs {}",
            at(32, 32),
            at(2, 2)
        );
        let Some(vt) = target.views[0].as_ref() else {
            unreachable!()
        };
        let Some(s) = vt.particles.systems.get(&42) else {
            unreachable!()
        };
        let mut gpu = lifetimes(&device, &queue, s);
        let mut cpu: Vec<f32> = (0..20).map(|n| particle_lifetime(7, n, 1.0, 3.0)).collect();
        gpu.sort_by(f32::total_cmp);
        cpu.sort_by(f32::total_cmp);
        assert_eq!(gpu, cpu, "the same lifetimes as the CPU counts with");
        // Cleared (a new generation): none.
        d.generation = 1;
        d.time = 0.2;
        view.particles = vec![d.clone()];
        renderer.render(&mut target, &view, &[]);
        let Some(s) = target.views[0]
            .as_ref()
            .and_then(|v| v.particles.systems.get(&42))
        else {
            unreachable!()
        };
        assert!(lifetimes(&device, &queue, s).is_empty());
    }

    /// A system that has had nothing born for longer than its particles live is idle: not
    /// moved, sorted nor drawn. Born again, it's back.
    #[test]
    fn idle_systems_are_left_until_something_is_born() {
        let Some((device, queue, _gpu)) = crate::tests::device() else {
            return;
        };
        let mut renderer = crate::Renderer::new(&device, &queue);
        let mut target = crate::Target::new(&device, [64, 64]);
        let (mut view, _) = crate::tests::red_cube_view();
        let mut d = draw();
        let mut shade = |d: &ParticleDraw| {
            view.particles = vec![d.clone()];
            renderer.render(&mut target, &view, &[]);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            let idle = target.views[0]
                .as_ref()
                .and_then(|v| v.particles.systems.get(&42))
                .is_some_and(|s| s.idle);
            (u32::from(img.rgba[(32 * 64 + 32) * 4]), idle)
        };
        let (dark, _) = shade(&d);
        d.born = 20;
        d.time = 0.1;
        let (lit, idle) = shade(&d);
        assert!(lit > dark + 40 && !idle, "born: drawn ({dark} -> {lit})");
        // Longer than the longest life (3 s) since: idle, nothing drawn.
        d.time = 0.1 + f64::from(d.lifetime[1]) + 0.5;
        let (gone, idle) = shade(&d);
        assert!(idle, "idle");
        assert!(gone + 20 < lit, "nothing drawn: {gone}");
        d.time += 0.1;
        assert!(shade(&d).1, "still idle");
        // Born again: moved and drawn.
        d.born = 40;
        d.time += 0.1;
        let (again, idle) = shade(&d);
        assert!(!idle, "awake");
        assert!(again > gone + 40, "drawn again: {gone} -> {again}");
    }

    #[test]
    fn the_cpu_draws_the_same_lifetimes_as_the_gpu() {
        // Spread out, and the same for the same inputs.
        let spread: std::collections::HashSet<u32> = (0..1000).map(pcg).collect();
        assert_eq!(spread.len(), 1000);
        let a = particle_lifetime(7, 3, 1.0, 2.0);
        assert!((1.0..=2.0).contains(&a));
        assert_eq!(a, particle_lifetime(7, 3, 1.0, 2.0));
        assert_ne!(a, particle_lifetime(7, 4, 1.0, 2.0));
    }
}
