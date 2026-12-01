//! Volumetric fog and the sun's light shafts: a march along each pixel's ray at half
//! resolution (`volumetric.wgsl`), then laid over the image (`fog_composite.wgsl`) after
//! transparent objects, before post-processing.

use crate::types::Post;
use crate::util;

pub(crate) struct VolumetricPipelines {
    march: wgpu::RenderPipeline,
    params_layout: wgpu::BindGroupLayout,
    composite: wgpu::RenderPipeline,
}

/// A view's fog image (half its internal size) and parameters.
pub(crate) struct VolumetricTextures {
    size: [u32; 2],
    image: wgpu::TextureView,
    params: wgpu::Buffer,
}

impl VolumetricTextures {
    pub fn new(device: &wgpu::Device, internal: [u32; 2]) -> VolumetricTextures {
        let size = [
            internal[0].div_ceil(2).max(1),
            internal[1].div_ceil(2).max(1),
        ];
        VolumetricTextures {
            size,
            image: util::view(&util::target(
                device,
                "volumetric fog",
                size,
                util::HDR_FORMAT,
            )),
            params: util::uniform(device, "volumetric params", 64),
        }
    }

    /// Made for a view of `internal` size.
    pub fn fits(&self, internal: [u32; 2]) -> bool {
        self.size
            == [
                internal[0].div_ceil(2).max(1),
                internal[1].div_ceil(2).max(1),
            ]
    }
}

/// Whether `post` asks for volumetric fog.
pub(crate) fn wanted(post: &Post) -> bool {
    post.fog_density > 0.0 && post.fog_distance > 0.0
}

impl VolumetricPipelines {
    pub fn new(device: &wgpu::Device, view_layout: &wgpu::BindGroupLayout) -> Self {
        let march_module = util::module(
            device,
            "volumetric fog",
            &[
                util::STRUCTS,
                util::VIEW,
                include_str!("shaders/volumetric.wgsl"),
            ],
        );
        let params_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("volumetric params"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("volumetric fog"),
            bind_group_layouts: &[Some(view_layout), Some(&params_layout)],
            immediate_size: 0,
        });
        let march = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("volumetric fog"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &march_module,
                entry_point: Some("vs_fog"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &march_module,
                entry_point: Some("fs_fog"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: util::HDR_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let composite_module = util::module(
            device,
            "fog composite",
            &[include_str!("shaders/fog_composite.wgsl")],
        );
        // What's there × the fog's alpha (what gets through), plus its colour (scattered light);
        // the image's own alpha kept.
        let blend = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::SrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Zero,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
        };
        let composite = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("fog composite"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &composite_module,
                entry_point: Some("vs_composite"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &composite_module,
                entry_point: Some("fs_composite"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: util::HDR_FORMAT,
                    blend: Some(blend),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        VolumetricPipelines {
            march,
            params_layout,
            composite,
        }
    }

    /// Marches the fog into `t`'s image, then lays it over `color` (the scene, HDR).
    #[allow(clippy::too_many_arguments)]
    pub fn run(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        t: &VolumetricTextures,
        view_group: &wgpu::BindGroup,
        depth: &wgpu::TextureView,
        color: &wgpu::TextureView,
        sampler: &wgpu::Sampler,
        post: &Post,
        frame: u64,
        jitter: bool,
    ) {
        let [w, h] = t.size;
        let tint = post.fog_tint;
        let params = [
            w as f32,
            h as f32,
            1.0 / w as f32,
            1.0 / h as f32,
            post.fog_density.max(0.0),
            post.fog_height,
            post.fog_falloff.max(0.0),
            post.fog_anisotropy.clamp(-0.95, 0.95),
            tint.x,
            tint.y,
            tint.z,
            post.fog_ambient.max(0.0),
            post.fog_steps.clamp(4, 128) as f32,
            post.fog_distance.max(1.0),
            if jitter { 1.0 } else { 0.0 },
            (frame % 64) as f32,
        ];
        queue.write_buffer(&t.params, 0, util::f32s(&params));
        let params_group = util::bind(
            device,
            &self.params_layout,
            &[t.params.as_entire_binding(), util::tex(depth)],
        );
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("volumetric fog"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &t.image,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.march);
            pass.set_bind_group(0, view_group, &[]);
            pass.set_bind_group(1, &params_group, &[]);
            pass.draw(0..3, 0..1);
        }
        let group = util::bind(
            device,
            &self.composite.get_bind_group_layout(0),
            &[util::tex(&t.image), wgpu::BindingResource::Sampler(sampler)],
        );
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("fog composite"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: color,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.composite);
        pass.set_bind_group(0, &group, &[]);
        pass.draw(0..3, 0..1);
    }
}
