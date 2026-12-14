//! The sky and the light it gives: drawn behind everything, captured into a cubemap, and
//! filtered into the irradiance (ambient light, kept as nine spherical harmonics) and the
//! prefiltered specular cubemap (reflections, one mip per roughness). Made again only when
//! the sky changes.

use crate::util;

pub(crate) const ENV_SIZE: u32 = 128;
pub(crate) const ENV_MIPS: u32 = 8;
pub(crate) const IRRADIANCE_SIZE: u32 = 32;
pub(crate) const SPECULAR_SIZE: u32 = 128;
pub(crate) const SPECULAR_MIPS: u32 = 6;

pub(crate) struct Environment {
    env: wgpu::Texture,
    env_cube: wgpu::TextureView,
    irradiance: wgpu::Texture,
    /// The irradiance as nine spherical harmonics (`vec4`s, rgb each), the view's uniform.
    pub sky_sh: wgpu::Buffer,
    specular: wgpu::Texture,
    pub specular_view: wgpu::TextureView,
    key: String,
    /// The sky before, as captured (two views of other skies, a preview beside the scene,
    /// each captured and filtered again every frame without it): made when a second sky
    /// comes.
    spare: Option<IblSet>,
    /// Whether the sky chosen has to be captured.
    stale: bool,
    /// How many times a sky was captured and filtered.
    pub captures: u64,
    capture: wgpu::ComputePipeline,
    downsample: wgpu::ComputePipeline,
    irradiance_pass: wgpu::ComputePipeline,
    irradiance_sh: wgpu::ComputePipeline,
    prefilter: wgpu::ComputePipeline,
    probe_face: wgpu::ComputePipeline,
    params: Vec<wgpu::Buffer>,
    pub sky_pipeline: wgpu::RenderPipeline,
    pub grid_pipeline: wgpu::RenderPipeline,
    /// The sky and grid drawn into multisampled images (by sample count), made when needed.
    multisampled: std::collections::HashMap<u32, (wgpu::RenderPipeline, wgpu::RenderPipeline)>,
    /// The background's motion, written in the prepass (by sample count), made when needed.
    motion: std::collections::HashMap<u32, wgpu::RenderPipeline>,
    sky_module: wgpu::ShaderModule,
    sky_layout: wgpu::PipelineLayout,
    grid_layout: wgpu::PipelineLayout,
    pub hdri_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
}

/// A sky as the lighting takes it: what it looks like (its key), captured, and filtered.
struct IblSet {
    key: String,
    env: wgpu::Texture,
    env_cube: wgpu::TextureView,
    irradiance: wgpu::Texture,
    sky_sh: wgpu::Buffer,
    specular: wgpu::Texture,
    specular_view: wgpu::TextureView,
}

impl IblSet {
    fn new(device: &wgpu::Device) -> IblSet {
        let cube_usage =
            wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING;
        let env = util::texture(
            device,
            "environment",
            [ENV_SIZE; 2],
            6,
            ENV_MIPS,
            util::HDR_FORMAT,
            cube_usage,
        );
        let irradiance = util::texture(
            device,
            "irradiance",
            [IRRADIANCE_SIZE; 2],
            6,
            1,
            util::HDR_FORMAT,
            cube_usage,
        );
        let specular = util::texture(
            device,
            "specular",
            [SPECULAR_SIZE; 2],
            6,
            SPECULAR_MIPS,
            util::HDR_FORMAT,
            cube_usage,
        );
        IblSet {
            key: String::new(),
            env_cube: util::cube_view(&env),
            env,
            irradiance,
            sky_sh: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("sky harmonics"),
                size: 9 * 16,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            }),
            specular_view: util::cube_view(&specular),
            specular,
        }
    }
}

impl Environment {
    pub fn new(
        device: &wgpu::Device,
        view_layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
    ) -> Environment {
        let set = IblSet::new(device);
        let sky_module = util::module(
            device,
            "sky",
            &[
                util::STRUCTS,
                util::VIEW,
                include_str!("shaders/atmosphere.wgsl"),
                include_str!("shaders/sky.wgsl"),
            ],
        );
        let ibl = util::module(device, "ibl", &[include_str!("shaders/ibl.wgsl")]);
        let hdri_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("hdri"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT | wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT | wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                // The physical sky's settings, tables and the view's clouds.
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT | wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                texture_entry(3),
                texture_entry(4),
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT | wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                texture_entry(6),
            ],
        });
        let out_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("env out"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::StorageTexture {
                    access: wgpu::StorageTextureAccess::WriteOnly,
                    format: util::HDR_FORMAT,
                    view_dimension: wgpu::TextureViewDimension::D2Array,
                },
                count: None,
            }],
        });
        let capture_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("capture"),
            bind_group_layouts: &[Some(view_layout), Some(&hdri_layout), Some(&out_layout)],
            immediate_size: 0,
        });
        let capture = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("capture"),
            layout: Some(&capture_layout),
            module: &sky_module,
            entry_point: Some("cs_capture"),
            compilation_options: Default::default(),
            cache: None,
        });
        let sky_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sky"),
            bind_group_layouts: &[Some(view_layout), Some(&hdri_layout)],
            immediate_size: 0,
        });
        let grid_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("grid"),
            bind_group_layouts: &[Some(view_layout)],
            immediate_size: 0,
        });
        let (sky_pipeline, grid_pipeline) =
            sky_and_grid(device, &sky_module, &sky_layout, &grid_layout, 1);
        Environment {
            env_cube: set.env_cube,
            env: set.env,
            irradiance: set.irradiance,
            sky_sh: set.sky_sh,
            specular_view: set.specular_view,
            specular: set.specular,
            key: set.key,
            spare: None,
            stale: false,
            captures: 0,
            capture,
            downsample: util::compute(device, &ibl, "cs_downsample"),
            irradiance_pass: util::compute(device, &ibl, "cs_irradiance"),
            irradiance_sh: util::compute(device, &ibl, "cs_irradiance_sh"),
            prefilter: util::compute(device, &ibl, "cs_prefilter"),
            probe_face: util::compute(device, &ibl, "cs_probe_face"),
            params: (0..=SPECULAR_MIPS)
                .map(|_| util::uniform(device, "ibl params", 16))
                .collect(),
            sky_pipeline,
            grid_pipeline,
            multisampled: std::collections::HashMap::new(),
            motion: std::collections::HashMap::new(),
            sky_module,
            sky_layout,
            grid_layout,
            hdri_layout,
            sampler: sampler.clone(),
        }
    }

    /// The sky and grid pipelines for images of `samples` samples a pixel.
    pub fn sky_and_grid(
        &mut self,
        device: &wgpu::Device,
        samples: u32,
    ) -> (&wgpu::RenderPipeline, &wgpu::RenderPipeline) {
        if samples <= 1 {
            return (&self.sky_pipeline, &self.grid_pipeline);
        }
        let (sky, grid) = self.multisampled.entry(samples).or_insert_with(|| {
            sky_and_grid(
                device,
                &self.sky_module,
                &self.sky_layout,
                &self.grid_layout,
                samples,
            )
        });
        (sky, grid)
    }

    /// Makes the pipeline that writes the background's motion into the prepass' normals and
    /// motion (`samples` a pixel), if it isn't made yet.
    pub fn ensure_sky_motion(&mut self, device: &wgpu::Device, samples: u32) {
        let (module, layout) = (&self.sky_module, &self.grid_layout);
        self.motion.entry(samples).or_insert_with(|| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("sky motion"),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module,
                    entry_point: Some("vs_sky"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: util::DEPTH_FORMAT,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: samples,
                    ..Default::default()
                },
                fragment: Some(wgpu::FragmentState {
                    module,
                    entry_point: Some("fs_sky_motion"),
                    compilation_options: Default::default(),
                    targets: &[
                        // The normals left as cleared.
                        Some(wgpu::ColorTargetState {
                            format: util::HDR_FORMAT,
                            blend: None,
                            write_mask: wgpu::ColorWrites::empty(),
                        }),
                        Some(wgpu::ColorTargetState {
                            format: wgpu::TextureFormat::Rg16Float,
                            blend: None,
                            write_mask: wgpu::ColorWrites::ALL,
                        }),
                    ],
                }),
                multiview_mask: None,
                cache: None,
            })
        });
    }

    /// Its sky and `other` swapped.
    fn swap(&mut self, other: &mut IblSet) {
        std::mem::swap(&mut self.key, &mut other.key);
        std::mem::swap(&mut self.env, &mut other.env);
        std::mem::swap(&mut self.env_cube, &mut other.env_cube);
        std::mem::swap(&mut self.irradiance, &mut other.irradiance);
        std::mem::swap(&mut self.sky_sh, &mut other.sky_sh);
        std::mem::swap(&mut self.specular, &mut other.specular);
        std::mem::swap(&mut self.specular_view, &mut other.specular_view);
    }

    /// The pipeline [`ensure_sky_motion`](Environment::ensure_sky_motion) made.
    pub fn sky_motion(&self, samples: u32) -> Option<&wgpu::RenderPipeline> {
        self.motion.get(&samples)
    }

    /// The sky `key` (what it looks like) for the view about to be drawn, before its bindings
    /// are made: the one drawn, or the one kept aside (the views before drew another),
    /// else the one kept before that, to be captured again ([`update`](Self::update)).
    pub fn choose(&mut self, device: &wgpu::Device, key: &str) {
        if self.key == key {
            return;
        }
        if !self.key.is_empty() {
            let mut aside = self.spare.take().unwrap_or_else(|| IblSet::new(device));
            self.swap(&mut aside);
            self.spare = Some(aside);
            if self.key == key {
                return;
            }
        }
        self.key = key.to_owned();
        self.stale = true;
    }

    /// Captures and filters the sky [`choose`](Self::choose) chose, if it has to be.
    pub fn update(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        view_group: &wgpu::BindGroup,
        hdri_group: &wgpu::BindGroup,
    ) {
        if !self.stale {
            return;
        }
        self.stale = false;
        self.captures += 1;
        let out = |t: &wgpu::Texture, mip| {
            util::bind_at(
                device,
                &self.capture.get_bind_group_layout(2),
                &[(
                    0,
                    wgpu::BindingResource::TextureView(&util::mip_array_view(t, mip)),
                )],
            )
        };
        let g = out(&self.env, 0);
        util::dispatch(
            encoder,
            &self.capture,
            &[view_group, hdri_group, &g],
            [util::groups(ENV_SIZE, 8), util::groups(ENV_SIZE, 8), 6],
        );
        // The environment's mips.
        for mip in 1..ENV_MIPS {
            let size = (ENV_SIZE >> mip).max(1);
            let below = util::mip_array_view(&self.env, mip - 1);
            let dst = util::mip_array_view(&self.env, mip);
            let g = util::bind_at(
                device,
                &self.downsample.get_bind_group_layout(0),
                &[
                    (2, wgpu::BindingResource::TextureView(&dst)),
                    (4, wgpu::BindingResource::TextureView(&below)),
                ],
            );
            util::dispatch(
                encoder,
                &self.downsample,
                &[&g],
                [util::groups(size, 8), util::groups(size, 8), 6],
            );
        }
        let write = |buf: &wgpu::Buffer, p: [f32; 4]| queue.write_buffer(buf, 0, util::f32s(&p));
        write(
            &self.params[0],
            [0.0, ENV_SIZE as f32, 256.0, ENV_MIPS as f32],
        );
        let dst = util::mip_array_view(&self.irradiance, 0);
        let g = util::bind_at(
            device,
            &self.irradiance_pass.get_bind_group_layout(0),
            &[
                (0, wgpu::BindingResource::TextureView(&self.env_cube)),
                (1, wgpu::BindingResource::Sampler(&self.sampler)),
                (2, wgpu::BindingResource::TextureView(&dst)),
                (3, self.params[0].as_entire_binding()),
            ],
        );
        util::dispatch(
            encoder,
            &self.irradiance_pass,
            &[&g],
            [
                util::groups(IRRADIANCE_SIZE, 8),
                util::groups(IRRADIANCE_SIZE, 8),
                6,
            ],
        );
        // As harmonics, which the view reads.
        let g = util::bind_at(
            device,
            &self.irradiance_sh.get_bind_group_layout(0),
            &[
                (4, wgpu::BindingResource::TextureView(&dst)),
                (6, self.sky_sh.as_entire_binding()),
            ],
        );
        util::dispatch(encoder, &self.irradiance_sh, &[&g], [1, 1, 1]);
        for mip in 0..SPECULAR_MIPS {
            let size = (SPECULAR_SIZE >> mip).max(1);
            let roughness = (mip as f32 / (SPECULAR_MIPS - 1) as f32).max(0.02);
            let samples = if mip == 0 { 16.0 } else { 96.0 };
            write(
                &self.params[1 + mip as usize],
                [roughness, ENV_SIZE as f32, samples, ENV_MIPS as f32],
            );
            let dst = util::mip_array_view(&self.specular, mip);
            let g = util::bind_at(
                device,
                &self.prefilter.get_bind_group_layout(0),
                &[
                    (0, wgpu::BindingResource::TextureView(&self.env_cube)),
                    (1, wgpu::BindingResource::Sampler(&self.sampler)),
                    (2, wgpu::BindingResource::TextureView(&dst)),
                    (3, self.params[1 + mip as usize].as_entire_binding()),
                ],
            );
            util::dispatch(
                encoder,
                &self.prefilter,
                &[&g],
                [util::groups(size, 8), util::groups(size, 8), 6],
            );
        }
    }

    /// A reflection probe's cubemap (`ENV_SIZE`, `ENV_MIPS` mips, its faces drawn with
    /// [`Environment::probe_face`]) filtered as the sky is: its mips, then one specular mip
    /// per roughness. Returns the filtered cubemap (`SPECULAR_SIZE`, `SPECULAR_MIPS` mips).
    pub fn filter_probe(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        cube: &wgpu::Texture,
    ) -> wgpu::Texture {
        for mip in 1..ENV_MIPS {
            let size = (ENV_SIZE >> mip).max(1);
            let below = util::mip_array_view(cube, mip - 1);
            let dst = util::mip_array_view(cube, mip);
            let g = util::bind_at(
                device,
                &self.downsample.get_bind_group_layout(0),
                &[
                    (2, wgpu::BindingResource::TextureView(&dst)),
                    (4, wgpu::BindingResource::TextureView(&below)),
                ],
            );
            util::dispatch(
                encoder,
                &self.downsample,
                &[&g],
                [util::groups(size, 8), util::groups(size, 8), 6],
            );
        }
        let out = util::texture(
            device,
            "probe",
            [SPECULAR_SIZE; 2],
            6,
            SPECULAR_MIPS,
            util::HDR_FORMAT,
            wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
        );
        let src = util::cube_view(cube);
        for mip in 0..SPECULAR_MIPS {
            let size = (SPECULAR_SIZE >> mip).max(1);
            let roughness = (mip as f32 / (SPECULAR_MIPS - 1) as f32).max(0.02);
            // Baked once: more samples than the sky's, which is filtered as it changes.
            let samples = if mip == 0 { 32.0 } else { 256.0 };
            let params = util::uniform(device, "probe params", 16);
            queue.write_buffer(
                &params,
                0,
                util::f32s(&[roughness, ENV_SIZE as f32, samples, ENV_MIPS as f32]),
            );
            let dst = util::mip_array_view(&out, mip);
            let g = util::bind_at(
                device,
                &self.prefilter.get_bind_group_layout(0),
                &[
                    (0, wgpu::BindingResource::TextureView(&src)),
                    (1, wgpu::BindingResource::Sampler(&self.sampler)),
                    (2, wgpu::BindingResource::TextureView(&dst)),
                    (3, params.as_entire_binding()),
                ],
            );
            util::dispatch(
                encoder,
                &self.prefilter,
                &[&g],
                [util::groups(size, 8), util::groups(size, 8), 6],
            );
        }
        out
    }

    /// Copies a probe's face `face` (drawn by a camera, HDR, `ENV_SIZE` square) into `cube`.
    pub fn probe_face(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        cube: &wgpu::Texture,
        face: u32,
        image: &wgpu::TextureView,
    ) {
        let params = util::uniform(device, "probe face", 16);
        queue.write_buffer(&params, 0, util::f32s(&[face as f32, 0.0, 0.0, 0.0]));
        let dst = util::mip_array_view(cube, 0);
        let g = util::bind_at(
            device,
            &self.probe_face.get_bind_group_layout(0),
            &[
                (2, wgpu::BindingResource::TextureView(&dst)),
                (3, params.as_entire_binding()),
                (5, wgpu::BindingResource::TextureView(image)),
            ],
        );
        util::dispatch(
            encoder,
            &self.probe_face,
            &[&g],
            [util::groups(ENV_SIZE, 8), util::groups(ENV_SIZE, 8), 1],
        );
    }

    /// The sky's own bindings: an HDRI's picture, and the physical sky's air and the view's
    /// clouds.
    pub fn hdri_group(
        &self,
        device: &wgpu::Device,
        view: &wgpu::TextureView,
        atmosphere: &crate::atmosphere::Atmosphere,
        clouds: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        util::bind_at(
            device,
            &self.hdri_layout,
            &[
                (0, wgpu::BindingResource::TextureView(view)),
                (1, wgpu::BindingResource::Sampler(&self.sampler)),
                (2, atmosphere.params.as_entire_binding()),
                (
                    3,
                    wgpu::BindingResource::TextureView(atmosphere.transmittance_view()),
                ),
                (4, wgpu::BindingResource::TextureView(&atmosphere.sky_view)),
                (5, wgpu::BindingResource::Sampler(&atmosphere.lut_sampler)),
                (6, wgpu::BindingResource::TextureView(clouds)),
            ],
        )
    }
}

fn texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT | wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

/// The sky's and the editor grid's pipelines, drawing into images of `samples` samples.
fn sky_and_grid(
    device: &wgpu::Device,
    module: &wgpu::ShaderModule,
    sky_layout: &wgpu::PipelineLayout,
    grid_layout: &wgpu::PipelineLayout,
    samples: u32,
) -> (wgpu::RenderPipeline, wgpu::RenderPipeline) {
    let make = |entry_vs: &str, entry_fs: &str, blend, layout: &wgpu::PipelineLayout| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(entry_fs),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module,
                entry_point: Some(entry_vs),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: util::DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
            fragment: Some(wgpu::FragmentState {
                module,
                entry_point: Some(entry_fs),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: util::HDR_FORMAT,
                    blend,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        })
    };
    (
        make("vs_sky", "fs_sky", None, sky_layout),
        make(
            "vs_grid",
            "fs_grid",
            Some(wgpu::BlendState::ALPHA_BLENDING),
            grid_layout,
        ),
    )
}
