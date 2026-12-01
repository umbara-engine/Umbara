//! The interface's own drawing, inside egui's pass (paint callbacks, so it stays in order with
//! what egui draws): text from the glyph atlas' distance fields, shapes with effects
//! (shadows, glows, outlines, gradients) and the blurred game picture behind panels.
//!
//! [`install`] puts the pipelines in an egui renderer; [`set_backdrop`] says, each frame, what
//! picture is behind the interface and where.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use umbara_render::wgpu;

use crate::text::TextEngine;

/// A glyph to draw: its quad, its atlas texels, its colour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlyphInstance {
    /// Points: left, top, right, bottom.
    pub rect: [f32; 4],
    /// Atlas texels (0 to 1): left, top, right, bottom.
    pub uv: [f32; 4],
    /// Straight sRGB, 0 to 1.
    pub color: [f32; 4],
    /// The baseline (points), fake bold (1), fake italic (1).
    pub extra: [f32; 4],
}

/// A text's effects, from its UI Effects.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TextFx {
    /// Colours: straight sRGB and opacity, 0 to 1.
    pub outline: [f32; 4],
    pub shadow: [f32; 4],
    pub glow: [f32; 4],
    /// Of the field's reach (0 to 1).
    pub outline_width: f32,
    pub shadow_softness: f32,
    pub glow_size: f32,
    /// Points.
    pub shadow_offset: [f32; 2],
    /// Thickens every glyph (field units).
    pub dilate: f32,
    /// A gradient its colours are multiplied by: its ramp, the box it spans (points: left,
    /// top, right, bottom) and its direction (x, y) and kind (z: 1 linear, 2 radial).
    pub gradient: Option<(crate::ui::Ramp, [f32; 4], [f32; 4])>,
    /// The mask it's cut to ([`MaskUniform`]).
    pub mask: Option<MaskUniform>,
}

/// A mask's shape for the shaders: its rectangle (points: left, top, right, bottom), then its
/// corner radius and softness (points), 1, and pixels a point.
pub type MaskUniform = [f32; 8];

/// No mask.
const NO_MASK: MaskUniform = [0.0; 8];

/// A shape to draw with its effects (see `ui_shape.wgsl`'s instance).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ShapeInstance {
    pub rect: [f32; 4],
    pub quad: [f32; 4],
    pub shape: [f32; 4],
    pub fill0: [f32; 4],
    pub fill1: [f32; 4],
    pub gradient: [f32; 4],
    pub outline: [f32; 4],
    pub shadow: [f32; 4],
    pub sizes: [f32; 4],
    pub glow: [f32; 4],
    pub inner: [f32; 4],
    pub backdrop: [f32; 4],
    pub tint: [f32; 4],
    pub flags: [f32; 4],
    pub glass: [f32; 4],
}

const SHAPE_ATTRIBUTES: usize = 15;

impl ShapeInstance {
    fn floats(&self) -> [f32; SHAPE_ATTRIBUTES * 4] {
        let mut out = [0.0; SHAPE_ATTRIBUTES * 4];
        for (i, v) in [
            self.rect,
            self.quad,
            self.shape,
            self.fill0,
            self.fill1,
            self.gradient,
            self.outline,
            self.shadow,
            self.sizes,
            self.glow,
            self.inner,
            self.backdrop,
            self.tint,
            self.flags,
            self.glass,
        ]
        .iter()
        .enumerate()
        {
            out[i * 4..i * 4 + 4].copy_from_slice(v);
        }
        out
    }
}

/// The picture behind the interface: the game's image and where it shows (points).
#[derive(Clone)]
pub struct Backdrop {
    pub texture: wgpu::Texture,
    pub area: egui::Rect,
    /// Goes up each frame (it's blurred once a frame, when something wants it).
    pub frame: u64,
}

const BLUR_LEVELS: u32 = 6;

struct Blurred {
    size: [u32; 2],
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    levels: Vec<wgpu::TextureView>,
    done: u64,
}

/// What a callback made in `prepare` for `paint`, kept for the frame it's of.
struct Draw {
    frame: u64,
    instances: wgpu::Buffer,
    count: u32,
    groups: Vec<wgpu::BindGroup>,
    /// A text's: what it was made from (its glyphs, its passes' uniforms, its gradient and
    /// the atlas' version). The same text next frame keeps its groups (and its buffer, its
    /// glyphs written over it when they change: a counter's digits).
    made: Option<TextMade>,
}

#[derive(PartialEq)]
struct TextMade {
    glyphs: Vec<f32>,
    uniforms: Vec<Vec<f32>>,
    ramp: Vec<u8>,
    atlas: u64,
}

/// The pipelines and resources, in an egui renderer's callback resources.
pub struct UiGpu {
    srgb: bool,
    text: wgpu::RenderPipeline,
    text_layout: wgpu::BindGroupLayout,
    shape: wgpu::RenderPipeline,
    shape_layout: wgpu::BindGroupLayout,
    blur: wgpu::RenderPipeline,
    copy: wgpu::RenderPipeline,
    copy_srgb: wgpu::RenderPipeline,
    blur_layout: wgpu::BindGroupLayout,
    linear: wgpu::Sampler,
    atlas: wgpu::Texture,
    atlas_view: wgpu::TextureView,
    /// The atlas' version on the GPU, and which engine it's of.
    atlas_version: u64,
    engine: usize,
    backdrop: Option<Backdrop>,
    blurred: Option<Blurred>,
    blank: wgpu::TextureView,
    draws: HashMap<u64, Draw>,
    /// Gradients' ramps on the GPU, by their colours, and the frame each was last used: the
    /// same gradient drawn frame after frame isn't made into a texture again each time.
    ramp_textures: HashMap<Vec<u8>, (wgpu::TextureView, u64)>,
    /// The frame being drawn (as the latest draw said).
    frame: u64,
}

fn blend() -> wgpu::BlendState {
    let c = wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
        operation: wgpu::BlendOperation::Add,
    };
    wgpu::BlendState { color: c, alpha: c }
}

fn uniform_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn sampler_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }
}

fn texture(
    device: &wgpu::Device,
    label: &str,
    size: [u32; 2],
    mips: u32,
    format: wgpu::TextureFormat,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: size[0].max(1),
            height: size[1].max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: mips,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    })
}

impl UiGpu {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> UiGpu {
        let module = |label: &str, src: &str| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(src.into()),
            })
        };
        let text_module = module("ui text", include_str!("ui_text.wgsl"));
        let shape_module = module("ui shape", include_str!("ui_shape.wgsl"));
        let blur_module = module("ui blur", include_str!("ui_blur.wgsl"));
        let layout = |label: &str, entries: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries,
            })
        };
        let text_layout = layout(
            "ui text",
            &[
                uniform_entry(0),
                texture_entry(1),
                sampler_entry(2),
                texture_entry(3),
            ],
        );
        let shape_layout = layout(
            "ui shape",
            &[
                uniform_entry(0),
                texture_entry(1),
                sampler_entry(2),
                texture_entry(3),
            ],
        );
        let blur_layout = layout("ui blur", &[texture_entry(0), sampler_entry(1)]);
        let attrs = |n: u32| -> Vec<wgpu::VertexAttribute> {
            (0..n)
                .map(|i| wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x4,
                    offset: u64::from(i) * 16,
                    shader_location: i,
                })
                .collect()
        };
        let pipeline = |label: &str,
                        module: &wgpu::ShaderModule,
                        vs: &str,
                        fs: &str,
                        layout: &wgpu::BindGroupLayout,
                        attributes: &[wgpu::VertexAttribute],
                        target: wgpu::TextureFormat,
                        blend: Option<wgpu::BlendState>| {
            let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[Some(layout)],
                immediate_size: 0,
            });
            let buffers = [Some(wgpu::VertexBufferLayout {
                array_stride: attributes.len() as u64 * 16,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes,
            })];
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pl),
                vertex: wgpu::VertexState {
                    module,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers: if attributes.is_empty() { &[] } else { &buffers },
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: target,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let text = pipeline(
            "ui text",
            &text_module,
            "vs_text",
            "fs_text",
            &text_layout,
            &attrs(4),
            format,
            Some(blend()),
        );
        let shape = pipeline(
            "ui shape",
            &shape_module,
            "vs_shape",
            "fs_shape",
            &shape_layout,
            &attrs(SHAPE_ATTRIBUTES as u32),
            format,
            Some(blend()),
        );
        let blur = pipeline(
            "ui blur",
            &blur_module,
            "vs_blur",
            "fs_down",
            &blur_layout,
            &[],
            wgpu::TextureFormat::Rgba16Float,
            None,
        );
        let copy = pipeline(
            "ui backdrop copy",
            &blur_module,
            "vs_blur",
            "fs_copy",
            &blur_layout,
            &[],
            wgpu::TextureFormat::Rgba16Float,
            None,
        );
        let copy_srgb = pipeline(
            "ui backdrop copy (sRGB numbers)",
            &blur_module,
            "vs_blur",
            "fs_copy_srgb",
            &blur_layout,
            &[],
            wgpu::TextureFormat::Rgba16Float,
            None,
        );
        let linear = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ui linear"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let size = crate::text::atlas::SIZE;
        let atlas = texture(
            device,
            "ui glyph atlas",
            [size, size],
            1,
            wgpu::TextureFormat::Rgba8Unorm,
        );
        let blank_tex = texture(
            device,
            "ui blank",
            [1, 1],
            1,
            wgpu::TextureFormat::Rgba16Float,
        );
        UiGpu {
            srgb: format.is_srgb(),
            text,
            text_layout,
            shape,
            shape_layout,
            blur,
            copy,
            copy_srgb,
            blur_layout,
            linear,
            atlas_view: atlas.create_view(&Default::default()),
            atlas,
            atlas_version: 0,
            engine: 0,
            backdrop: None,
            blurred: None,
            blank: blank_tex.create_view(&Default::default()),
            draws: HashMap::new(),
            ramp_textures: HashMap::new(),
            frame: 0,
        }
    }

    /// The atlas' changes since it was last sent, sent.
    fn sync_atlas(&mut self, queue: &wgpu::Queue, engine: &SharedText) {
        let Ok(e) = engine.lock() else {
            return;
        };
        let id = Arc::as_ptr(engine) as usize;
        let a = &e.atlas;
        if self.engine == id && self.atlas_version == a.version {
            return;
        }
        let size = crate::text::atlas::SIZE;
        // Another engine, or changes it no longer lists: all of it.
        let rows = if self.engine != id {
            vec![(0, size)]
        } else {
            a.changes_since(self.atlas_version)
        };
        for (y0, y1) in rows {
            let (y0, y1) = (y0.min(size), y1.min(size));
            if y1 <= y0 {
                continue;
            }
            let start = (y0 * size * 4) as usize;
            let end = (y1 * size * 4) as usize;
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.atlas,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x: 0, y: y0, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                &a.pixels[start..end],
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(size * 4),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width: size,
                    height: y1 - y0,
                    depth_or_array_layers: 1,
                },
            );
        }
        self.engine = id;
        self.atlas_version = a.version;
    }

    /// A texture of `ramps` (a row each; a blank one without), for this draw.
    fn ramps(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        ramps: &[crate::ui::Ramp],
    ) -> Option<wgpu::TextureView> {
        if ramps.is_empty() {
            return None;
        }
        let data: Vec<u8> = ramps.iter().flatten().flatten().copied().collect();
        let frame = self.frame;
        if let Some((view, used)) = self.ramp_textures.get_mut(&data) {
            *used = frame;
            return Some(view.clone());
        }
        let w = crate::ui::RAMP as u32;
        let t = texture(
            device,
            "ui gradients",
            [w, ramps.len() as u32],
            1,
            wgpu::TextureFormat::Rgba8Unorm,
        );
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &t,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(w * 4),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: w,
                height: ramps.len() as u32,
                depth_or_array_layers: 1,
            },
        );
        let view = t.create_view(&Default::default());
        self.ramp_textures.insert(data, (view.clone(), frame));
        Some(view)
    }

    /// The backdrop copied (as it is) and blurred into its chain (once a frame).
    fn blur_backdrop(&mut self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder) {
        let Some(b) = &self.backdrop else {
            return;
        };
        let size = [b.texture.width().max(1), b.texture.height().max(1)];
        if self.blurred.as_ref().is_none_or(|x| x.size != size) {
            let levels = (BLUR_LEVELS + 1).min(32 - size[0].max(size[1]).leading_zeros());
            let t = texture(
                device,
                "ui backdrop",
                size,
                levels,
                wgpu::TextureFormat::Rgba16Float,
            );
            let views = (0..levels)
                .map(|m| {
                    t.create_view(&wgpu::TextureViewDescriptor {
                        base_mip_level: m,
                        mip_level_count: Some(1),
                        ..Default::default()
                    })
                })
                .collect();
            self.blurred = Some(Blurred {
                size,
                view: t.create_view(&Default::default()),
                texture: t,
                levels: views,
                done: 0,
            });
        }
        let Some(bl) = self.blurred.as_mut() else {
            return;
        };
        if bl.done == b.frame {
            return;
        }
        bl.done = b.frame;
        let src_view = b.texture.create_view(&Default::default());
        // A plain 8-bit picture holds sRGB numbers (what a screen shows): made linear.
        let first = if matches!(
            b.texture.format(),
            wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Bgra8Unorm
        ) {
            &self.copy_srgb
        } else {
            &self.copy
        };
        let mut src = &src_view;
        for (level, out) in bl.levels.iter().enumerate() {
            let g = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &self.blur_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(src),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.linear),
                    },
                ],
            });
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ui backdrop blur"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: out,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            // The first as it is (sharp glass reads it), each next one smaller and blurred.
            pass.set_pipeline(if level == 0 { first } else { &self.blur });
            pass.set_bind_group(0, &g, &[]);
            pass.draw(0..3, 0..1);
            drop(pass);
            src = out;
        }
        let _ = &bl.texture;
    }

    /// Once a frame (each draw asks): what wasn't drawn lately goes.
    fn forget_old(&mut self, frame: u64) {
        if frame <= self.frame {
            return;
        }
        self.frame = frame;
        self.draws.retain(|_, d| d.frame + 2 >= frame);
        self.ramp_textures.retain(|_, r| r.1 + 2 >= frame);
    }
}

/// The text engine, shared by layout (on the CPU) and drawing.
pub type SharedText = Arc<Mutex<TextEngine>>;

/// Puts the interface's pipelines in `renderer` (once; again for another format).
pub fn install(
    renderer: &mut egui_wgpu::Renderer,
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
) {
    if renderer.callback_resources.get::<UiGpu>().is_none() {
        renderer
            .callback_resources
            .insert(UiGpu::new(device, format));
    }
}

/// What picture is behind the interface this frame (none: no blur behind panels).
pub fn set_backdrop(renderer: &mut egui_wgpu::Renderer, backdrop: Option<Backdrop>) {
    if let Some(g) = renderer.callback_resources.get_mut::<UiGpu>() {
        g.backdrop = backdrop;
    }
}

fn buffer(
    device: &wgpu::Device,
    label: &str,
    bytes: &[u8],
    usage: wgpu::BufferUsages,
) -> wgpu::Buffer {
    use wgpu::util::DeviceExt;
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents: bytes,
        usage,
    })
}

/// `v`'s bytes, a float at a time (not a byte at a time: thousands of floats a frame).
fn bytes(v: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(v.len() * 4);
    for f in v {
        out.extend_from_slice(&f.to_le_bytes());
    }
    out
}

/// A text's glyphs, drawn in its area (the clip rectangle, points).
pub struct TextDraw {
    pub id: u64,
    pub frame: u64,
    pub engine: SharedText,
    pub glyphs: Vec<GlyphInstance>,
    pub fx: TextFx,
    pub area: egui::Rect,
}

impl egui_wgpu::CallbackTrait for TextDraw {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        _screen: &egui_wgpu::ScreenDescriptor,
        _encoder: &mut wgpu::CommandEncoder,
        resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let Some(gpu) = resources.get_mut::<UiGpu>() else {
            return Vec::new();
        };
        gpu.forget_old(self.frame);
        gpu.sync_atlas(queue, &self.engine);
        if self.glyphs.is_empty() {
            return Vec::new();
        }
        let mut data = Vec::with_capacity(self.glyphs.len() * 16);
        for g in &self.glyphs {
            data.extend_from_slice(&g.rect);
            data.extend_from_slice(&g.uv);
            data.extend_from_slice(&g.color);
            data.extend_from_slice(&g.extra);
        }
        let f = &self.fx;
        let a = self.area;
        let (gbox, gdir) = f.gradient.map_or(([0.0; 4], [0.0; 4]), |g| (g.1, g.2));
        let ramps: Vec<crate::ui::Ramp> = f.gradient.map(|g| g.0).into_iter().collect();
        // The passes: shadow, glow, then the text.
        let mut passes = Vec::new();
        if f.shadow[3] > 0.0 {
            passes.push(1.0);
        }
        if f.glow[3] > 0.0 && f.glow_size > 0.0 {
            passes.push(2.0);
        }
        passes.push(0.0);
        let uniforms: Vec<Vec<f32>> = passes
            .into_iter()
            .map(|mode| {
                let u = [
                    a.min.x,
                    a.min.y,
                    a.width().max(1.0),
                    a.height().max(1.0),
                    f.outline[0],
                    f.outline[1],
                    f.outline[2],
                    f.outline[3],
                    f.shadow[0],
                    f.shadow[1],
                    f.shadow[2],
                    f.shadow[3],
                    f.glow[0],
                    f.glow[1],
                    f.glow[2],
                    f.glow[3],
                    f.outline_width.clamp(0.0, 1.0),
                    f.shadow_softness.clamp(0.0, 1.0),
                    f.glow_size.clamp(0.0, 1.0),
                    mode,
                    f.shadow_offset[0],
                    f.shadow_offset[1],
                    if gpu.srgb { 1.0 } else { 0.0 },
                    f.dilate,
                    gbox[0],
                    gbox[1],
                    gbox[2],
                    gbox[3],
                    gdir[0],
                    gdir[1],
                    gdir[2],
                    0.0,
                ];
                let mut u = u.to_vec();
                u.extend_from_slice(&f.mask.unwrap_or(NO_MASK));
                u
            })
            .collect();
        let made = TextMade {
            glyphs: data,
            uniforms,
            ramp: ramps.iter().flatten().flatten().copied().collect(),
            atlas: gpu.atlas_version,
        };
        // Drawn last frame as it is now (but maybe for its glyphs): kept.
        if let Some(d) = gpu.draws.get_mut(&self.id)
            && let Some(was) = &mut d.made
            && was.uniforms == made.uniforms
            && was.ramp == made.ramp
            && was.atlas == made.atlas
        {
            if was.glyphs != made.glyphs {
                if was.glyphs.len() == made.glyphs.len() {
                    queue.write_buffer(&d.instances, 0, &bytes(&made.glyphs));
                } else {
                    d.instances = buffer(
                        device,
                        "ui glyphs",
                        &bytes(&made.glyphs),
                        wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    );
                }
                was.glyphs = made.glyphs;
            }
            d.frame = self.frame;
            d.count = self.glyphs.len() as u32;
            return Vec::new();
        }
        let instances = buffer(
            device,
            "ui glyphs",
            &bytes(&made.glyphs),
            wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        );
        let ramp = gpu.ramps(device, queue, &ramps);
        let ramp = ramp.as_ref().unwrap_or(&gpu.blank);
        let groups = made
            .uniforms
            .iter()
            .map(|u| {
                let ub = buffer(device, "ui text fx", &bytes(u), wgpu::BufferUsages::UNIFORM);
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: None,
                    layout: &gpu.text_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: ub.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(&gpu.atlas_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::Sampler(&gpu.linear),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: wgpu::BindingResource::TextureView(ramp),
                        },
                    ],
                })
            })
            .collect();
        gpu.draws.insert(
            self.id,
            Draw {
                frame: self.frame,
                instances,
                count: self.glyphs.len() as u32,
                groups,
                made: Some(made),
            },
        );
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        resources: &egui_wgpu::CallbackResources,
    ) {
        let Some(gpu) = resources.get::<UiGpu>() else {
            return;
        };
        let Some(d) = gpu.draws.get(&self.id) else {
            return;
        };
        pass.set_pipeline(&gpu.text);
        pass.set_vertex_buffer(0, d.instances.slice(..));
        for g in &d.groups {
            pass.set_bind_group(0, g, &[]);
            pass.draw(0..6, 0..d.count);
        }
    }
}

/// Shapes with their effects, drawn in an area (the clip rectangle, points).
pub struct ShapeDraw {
    pub id: u64,
    pub frame: u64,
    pub shapes: Vec<ShapeInstance>,
    /// The gradients the shapes name (their `gradient[3]`: the row).
    pub ramps: Vec<crate::ui::Ramp>,
    pub area: egui::Rect,
    /// Pixels a point.
    pub pixels_per_point: f32,
    /// The mask they're cut to.
    pub mask: Option<MaskUniform>,
}

impl egui_wgpu::CallbackTrait for ShapeDraw {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        _screen: &egui_wgpu::ScreenDescriptor,
        encoder: &mut wgpu::CommandEncoder,
        resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let Some(gpu) = resources.get_mut::<UiGpu>() else {
            return Vec::new();
        };
        gpu.forget_old(self.frame);
        if self.shapes.is_empty() {
            return Vec::new();
        }
        let wants_backdrop = self.shapes.iter().any(|s| s.backdrop[0] > 0.5);
        if wants_backdrop {
            gpu.blur_backdrop(device, encoder);
        }
        let data: Vec<f32> = self.shapes.iter().flat_map(|s| s.floats()).collect();
        let instances = buffer(
            device,
            "ui shapes",
            &bytes(&data),
            wgpu::BufferUsages::VERTEX,
        );
        let ramp = gpu.ramps(device, queue, &self.ramps);
        let a = self.area;
        let (blurred, levels, area) = match (&gpu.blurred, &gpu.backdrop) {
            (Some(bl), Some(b)) if wants_backdrop => (&bl.view, bl.levels.len() as f32, b.area),
            _ => (
                &gpu.blank,
                1.0,
                egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1.0, 1.0)),
            ),
        };
        let u = [
            a.min.x,
            a.min.y,
            a.width().max(1.0),
            a.height().max(1.0),
            area.min.x,
            area.min.y,
            area.width().max(1.0),
            area.height().max(1.0),
            if gpu.srgb { 1.0 } else { 0.0 },
            levels,
            if wants_backdrop && gpu.backdrop.is_some() {
                1.0
            } else {
                0.0
            },
            self.pixels_per_point,
        ];
        let mut u = u.to_vec();
        u.extend_from_slice(&self.mask.unwrap_or(NO_MASK));
        let ub = buffer(
            device,
            "ui shape globals",
            &bytes(&u),
            wgpu::BufferUsages::UNIFORM,
        );
        let ramp = ramp.as_ref().unwrap_or(&gpu.blank);
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &gpu.shape_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: ub.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(blurred),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&gpu.linear),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(ramp),
                },
            ],
        });
        gpu.draws.insert(
            self.id,
            Draw {
                frame: self.frame,
                instances,
                count: self.shapes.len() as u32,
                groups: vec![group],
                made: None,
            },
        );
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        resources: &egui_wgpu::CallbackResources,
    ) {
        let Some(gpu) = resources.get::<UiGpu>() else {
            return;
        };
        let Some(d) = gpu.draws.get(&self.id) else {
            return;
        };
        pass.set_pipeline(&gpu.shape);
        pass.set_vertex_buffer(0, d.instances.slice(..));
        for g in &d.groups {
            pass.set_bind_group(0, g, &[]);
            pass.draw(0..6, 0..d.count);
        }
    }
}
