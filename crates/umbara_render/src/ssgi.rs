//! Screen-space global illumination (`shaders/ssgi.wgsl`): light bouncing off what's on
//! screen, traced at a fraction of the resolution, smoothed, optionally accumulated over
//! frames, and added to the lit image after the opaque pass.

use glam::{Mat4, Vec3};

use crate::types::{Ssgi, View};
use crate::util;

pub(crate) struct SsgiPipelines {
    params_layout: wgpu::BindGroupLayout,
    trace: wgpu::RenderPipeline,
    blur_h: wgpu::RenderPipeline,
    blur_v: wgpu::RenderPipeline,
    temporal: wgpu::RenderPipeline,
    /// Added to the lit image.
    add: wgpu::RenderPipeline,
    /// In its place (debugging).
    replace: wgpu::RenderPipeline,
    /// The ambient light's estimate taken out and the GI put in, kept under what's there in
    /// shadows (into a copy).
    ambient: wgpu::RenderPipeline,
    /// What's bound where a pass reads nothing.
    blank: wgpu::TextureView,
}

/// A view's GI textures (at its fraction of the view's internal size) and history.
pub(crate) struct SsgiTextures {
    full: [u32; 2],
    divisor: u32,
    low: [u32; 2],
    a: wgpu::TextureView,
    b: wgpu::TextureView,
    history: [wgpu::TextureView; 2],
    index: usize,
    /// What the history was made with: none until there's one to use.
    made: Option<(u64, Mat4, Mat4, Vec3, Vec3)>,
    sequence: u32,
    /// The lit image with the ambient light replaced (made when asked for).
    replaced: Option<wgpu::Texture>,
    params: wgpu::Buffer,
}

fn low_size(full: [u32; 2], divisor: u32) -> [u32; 2] {
    [
        full[0].div_ceil(divisor).max(1),
        full[1].div_ceil(divisor).max(1),
    ]
}

impl SsgiTextures {
    pub fn new(device: &wgpu::Device, full: [u32; 2], divisor: u32) -> SsgiTextures {
        let low = low_size(full, divisor);
        let t = |label| util::view(&util::target(device, label, low, util::HDR_FORMAT));
        SsgiTextures {
            full,
            divisor,
            low,
            a: t("gi"),
            b: t("gi scratch"),
            history: [t("gi history"), t("gi history")],
            index: 0,
            made: None,
            sequence: 0,
            replaced: None,
            params: util::uniform(device, "gi params", 256),
        }
    }

    /// Made for a view of `full` size at this fraction of it.
    pub fn fits(&self, full: [u32; 2], divisor: u32) -> bool {
        self.full == full && self.divisor == divisor
    }
}

/// What the history depends on besides the camera: settings that change what's traced.
fn settings_key(g: &Ssgi) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (g.divisor, g.rays, g.steps, g.refine).hash(&mut h);
    for v in [
        g.radius,
        g.thickness,
        g.radiance_clamp,
        g.max_distance,
        g.hit_rejection,
        g.spatial_radius,
    ] {
        v.to_bits().hash(&mut h);
    }
    h.finish()
}

impl SsgiPipelines {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        view_layout: &wgpu::BindGroupLayout,
    ) -> Self {
        let module = util::module(
            device,
            "gi",
            &[
                util::STRUCTS,
                util::VIEW,
                include_str!("shaders/ssgi.wgsl"),
                crate::noise::WGSL,
            ],
        );
        let tex = |binding, sample_type| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let float = wgpu::TextureSampleType::Float { filterable: false };
        let params_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("gi params"),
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
                tex(1, wgpu::TextureSampleType::Depth),
                tex(2, float),
                tex(3, float),
                tex(4, float),
                tex(5, float),
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("gi"),
            bind_group_layouts: &[Some(view_layout), Some(&params_layout)],
            immediate_size: 0,
        });
        let pipeline = |entry: &str, blend: Option<wgpu::BlendState>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_gi"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(entry),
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
        // Added to the colour; its alpha kept.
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
        let blank_tex = util::texture(
            device,
            "gi blank",
            [1, 1],
            1,
            1,
            util::HDR_FORMAT,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        );
        queue.write_texture(
            blank_tex.as_image_copy(),
            &[0u8; 8],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(8),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        SsgiPipelines {
            trace: pipeline("fs_trace", None),
            blur_h: pipeline("fs_blur_h", None),
            blur_v: pipeline("fs_blur_v", None),
            temporal: pipeline("fs_temporal", None),
            add: pipeline("fs_composite", Some(add)),
            replace: pipeline("fs_composite", None),
            ambient: pipeline("fs_ambient", None),
            blank: util::view(&blank_tex),
            params_layout,
        }
    }

    /// Traces, smooths and adds the GI into `color` (the lit opaque image, HDR, single
    /// sampled): `depth` and `normals` are the prepass's.
    #[allow(clippy::too_many_arguments)]
    pub fn run(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        t: &mut SsgiTextures,
        view_group: &wgpu::BindGroup,
        view: &View,
        g: &Ssgi,
        depth: &wgpu::TextureView,
        normals: &wgpu::TextureView,
        color: &wgpu::TextureView,
        noise: &wgpu::TextureView,
    ) {
        // The history: kept while the settings, the projection and the camera stay (a cut,
        // 1.5 m or 35° in a frame, starts it again).
        let key = settings_key(g);
        let view_proj = view.view_proj();
        let eye = view.eye;
        let forward = view
            .view
            .inverse()
            .transform_vector3(Vec3::NEG_Z)
            .normalize_or_zero();
        let usable = g.temporal.is_some()
            && t.made.as_ref().is_some_and(|(k, _, _, e, f)| {
                *k == key && e.distance(eye) < 1.5 && f.dot(forward) > 35f32.to_radians().cos()
            });
        let (prev_view_proj, prev_view) = match &t.made {
            Some((_, vp, v, _, _)) if usable => (*vp, *v),
            _ => (view_proj, view.view),
        };
        let weight = if usable {
            g.temporal.unwrap_or(0.0)
        } else {
            0.0
        };
        if g.temporal.is_some() {
            t.sequence = t.sequence.wrapping_add(1);
        }
        // The blue noise's frame: the same pattern every frame without frames to add up.
        let phase = if g.temporal.is_some() {
            (t.sequence % 4096) as f32
        } else {
            0.0
        };
        let [lw, lh] = t.low;
        let [fw, fh] = t.full;
        let (removal, reflectance) = g.ambient.unwrap_or((0.0, 0.0));
        let mut p: Vec<f32> = vec![
            lw as f32,
            lh as f32,
            1.0 / lw as f32,
            1.0 / lh as f32,
            fw as f32,
            fh as f32,
            1.0 / fw as f32,
            1.0 / fh as f32,
            g.radius.max(0.1),
            g.thickness.max(0.01),
            0.03,
            g.intensity.max(0.0),
            g.radiance_clamp.max(0.1),
            g.max_distance.clamp(1.0, 60000.0),
            if g.refine { 1.0 } else { 0.0 },
            g.hit_rejection.clamp(0.0, 1.0),
            g.rays.clamp(1, 8) as f32,
            g.steps.clamp(4, 32) as f32,
            phase,
            g.spatial_radius.clamp(1.0, 2.0),
            weight.clamp(0.0, 0.95),
            removal.clamp(0.0, 1.0),
            reflectance.clamp(0.0, 1.0),
            g.keep_shadows.clamp(0.0, 1.0),
        ];
        p.extend_from_slice(&prev_view_proj.to_cols_array());
        p.extend_from_slice(&prev_view.to_cols_array());
        queue.write_buffer(&t.params, 0, util::f32s(&p));
        let group = |src: &wgpu::TextureView, other: &wgpu::TextureView| {
            util::bind(
                device,
                &self.params_layout,
                &[
                    t.params.as_entire_binding(),
                    util::tex(depth),
                    util::tex(normals),
                    util::tex(src),
                    util::tex(other),
                    util::tex(noise),
                ],
            )
        };
        let clear = wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT);
        let pass = |encoder: &mut wgpu::CommandEncoder,
                    pipeline: &wgpu::RenderPipeline,
                    g: &wgpu::BindGroup,
                    out: &wgpu::TextureView,
                    load| {
            util::draw_fullscreen(encoder, pipeline, &[view_group, g], out, load, None);
        };
        // Trace into a, blur a → b → a.
        pass(
            encoder,
            &self.trace,
            &group(color, &self.blank),
            &t.a,
            clear,
        );
        pass(
            encoder,
            &self.blur_h,
            &group(&t.a, &self.blank),
            &t.b,
            clear,
        );
        pass(
            encoder,
            &self.blur_v,
            &group(&t.b, &self.blank),
            &t.a,
            clear,
        );
        // Over frames: this frame's with last frame's, into the history's other half.
        let gi = if g.temporal.is_some() {
            let last = t.index;
            let next = 1 - last;
            pass(
                encoder,
                &self.temporal,
                &group(&t.a, &t.history[last]),
                &t.history[next],
                clear,
            );
            t.index = next;
            t.made = Some((key, view_proj, view.view, eye, forward));
            &t.history[next]
        } else {
            t.made = None;
            &t.a
        };
        if g.debug {
            pass(
                encoder,
                &self.replace,
                &group(gi, &self.blank),
                color,
                wgpu::LoadOp::Load,
            );
        } else if removal > 0.0 || g.keep_shadows > 0.0 {
            // What's there matters (taken out, or limiting the bounce): read the image and
            // write a new one (never sampled while drawn into), then back.
            let fits = t
                .replaced
                .as_ref()
                .is_some_and(|r| [r.width(), r.height()] == t.full);
            if !fits {
                t.replaced = Some(util::target(
                    device,
                    "gi replaced",
                    t.full,
                    util::HDR_FORMAT,
                ));
            }
            let Some(replaced) = &t.replaced else {
                return;
            };
            let out = util::view(replaced);
            pass(encoder, &self.ambient, &group(gi, color), &out, clear);
            encoder.copy_texture_to_texture(
                replaced.as_image_copy(),
                color.texture().as_image_copy(),
                wgpu::Extent3d {
                    width: fw,
                    height: fh,
                    depth_or_array_layers: 1,
                },
            );
        } else {
            pass(
                encoder,
                &self.add,
                &group(gi, &self.blank),
                color,
                wgpu::LoadOp::Load,
            );
        }
    }
}
