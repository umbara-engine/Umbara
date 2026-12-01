//! Decals projected on the screen (`decal.wgsl`): each decal's box is drawn over the image
//! after opaque objects; what's inside it (by the depth image) takes its picture, lit.

use std::collections::HashMap;

use crate::types::DecalDraw;
use crate::util;

pub(crate) struct DecalPipeline {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
}

impl DecalPipeline {
    pub fn new(device: &wgpu::Device, view_layout: &wgpu::BindGroupLayout) -> DecalPipeline {
        let module = util::module(
            device,
            "decals",
            &[
                util::STRUCTS,
                util::VIEW,
                include_str!("shaders/decal.wgsl"),
            ],
        );
        let f = wgpu::ShaderStages::FRAGMENT;
        let tex = |binding, sample_type| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: f,
            ty: wgpu::BindingType::Texture {
                sample_type,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("decal"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX | f,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                tex(1, wgpu::TextureSampleType::Depth),
                tex(2, wgpu::TextureSampleType::Float { filterable: false }),
                tex(3, wgpu::TextureSampleType::Float { filterable: true }),
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: f,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("decals"),
            bind_group_layouts: &[Some(view_layout), Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("decals"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_decal"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            // The box's inside faces: drawn with the camera inside it too.
            primitive: wgpu::PrimitiveState {
                cull_mode: Some(wgpu::Face::Front),
                ..Default::default()
            },
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_decal"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: util::HDR_FORMAT,
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::Zero,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        DecalPipeline { pipeline, layout }
    }

    /// Draws `decals` over `color` (by `depth` and `normals`), each with its picture
    /// (`textures`, by its index) or none.
    #[allow(clippy::too_many_arguments)]
    pub fn run(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        decals: &[DecalDraw],
        textures: &HashMap<usize, wgpu::TextureView>,
        white: &wgpu::TextureView,
        sampler: &wgpu::Sampler,
        view_group: &wgpu::BindGroup,
        depth: &wgpu::TextureView,
        normals: &wgpu::TextureView,
        color: &wgpu::TextureView,
    ) {
        let groups: Vec<wgpu::BindGroup> = decals
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let mut p: Vec<f32> = d.world.to_cols_array().to_vec();
                p.extend(d.world.inverse().to_cols_array());
                p.extend(d.color);
                let has = textures.contains_key(&i);
                p.extend([if has { 1.0 } else { 0.0 }, 0.1, 0.0, 0.0]);
                let buffer = util::uniform(device, "decal", (p.len() * 4) as u64);
                queue.write_buffer(&buffer, 0, util::f32s(&p));
                util::bind(
                    device,
                    &self.layout,
                    &[
                        buffer.as_entire_binding(),
                        util::tex(depth),
                        util::tex(normals),
                        util::tex(textures.get(&i).unwrap_or(white)),
                        wgpu::BindingResource::Sampler(sampler),
                    ],
                )
            })
            .collect();
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("decals"),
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
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, view_group, &[]);
        for g in &groups {
            pass.set_bind_group(1, g, &[]);
            pass.draw(0..36, 0..1);
        }
    }
}
