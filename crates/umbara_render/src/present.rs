//! Showing a [`Target`] in a window: a full-screen triangle samples it into the surface's
//! texture. Sampled through its sRGB view, the image comes back to linear light, which an sRGB
//! surface encodes again; a plain surface gets the encoded bytes as they are.

use std::collections::HashMap;

use crate::{Renderer, Target};

const SHADER: &str = r"
@group(0) @binding(0) var image: texture_2d<f32>;
@group(0) @binding(1) var smp: sampler;

struct Out {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs(@builtin(vertex_index) i: u32) -> Out {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    var o: Out;
    o.pos = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    o.uv = uv;
    return o;
}

@fragment
fn fs(v: Out) -> @location(0) vec4<f32> {
    return textureSample(image, smp, v.uv);
}
";

/// The pipelines that copy a target to a surface, one per surface format.
#[derive(Default)]
pub(crate) struct Blits {
    parts: Option<Parts>,
    pipelines: HashMap<wgpu::TextureFormat, wgpu::RenderPipeline>,
}

struct Parts {
    shader: wgpu::ShaderModule,
    bind_layout: wgpu::BindGroupLayout,
    layout: wgpu::PipelineLayout,
    sampler: wgpu::Sampler,
}

impl Renderer {
    /// Draws `target` over the whole of `surface` (a window's texture of format `format`).
    pub fn present(
        &mut self,
        target: &Target,
        surface: &wgpu::TextureView,
        format: wgpu::TextureFormat,
    ) {
        self.blit(&target.color_view, &target.display_view, surface, format);
    }

    /// Draws the `i`th image (0 the earliest) [`Renderer::generate_frames_at`] made last for
    /// `target` over the whole of `surface`, as [`Renderer::present`] draws the target's own.
    /// Returns whether there was one.
    pub fn present_generated(
        &mut self,
        target: &Target,
        i: usize,
        surface: &wgpu::TextureView,
        format: wgpu::TextureFormat,
    ) -> bool {
        let Some((_, plain, srgb)) = target.fg.as_ref().and_then(|f| f.output(i)) else {
            return false;
        };
        self.blit(srgb, plain, surface, format);
        true
    }

    /// Draws an image (seen as sRGB, and as its plain bytes) over the whole of `surface`.
    fn blit(
        &mut self,
        srgb: &wgpu::TextureView,
        plain: &wgpu::TextureView,
        surface: &wgpu::TextureView,
        format: wgpu::TextureFormat,
    ) {
        let device = &self.device;
        let parts = self.blits.parts.get_or_insert_with(|| {
            let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("present"),
                source: wgpu::ShaderSource::Wgsl(SHADER.into()),
            });
            let bind_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("present"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
            });
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("present"),
                bind_group_layouts: &[Some(&bind_layout)],
                immediate_size: 0,
            });
            let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("present"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            });
            Parts {
                shader,
                bind_layout,
                layout,
                sampler,
            }
        });
        let pipeline = self.blits.pipelines.entry(format).or_insert_with(|| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("present"),
                layout: Some(&parts.layout),
                vertex: wgpu::VertexState {
                    module: &parts.shader,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &parts.shader,
                    entry_point: Some("fs"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        });
        let source = if format.is_srgb() { srgb } else { plain };
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("present"),
            layout: &parts.bind_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(source),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&parts.sampler),
                },
            ],
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("present"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: surface,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.draw(0..3, 0..1);
        }
        self.queue.submit([encoder.finish()]);
    }
}
