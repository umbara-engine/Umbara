//! After lighting: temporal anti-aliasing, bloom, automatic exposure, the composite (colour
//! grading and tonemapping, at the output's size), FXAA or SMAA, and contrast adaptive
//! sharpening.

use crate::types::{AntiAliasing, Post, Tonemapper};
use crate::util;

pub(crate) const LDR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
pub(crate) const LDR_SRGB: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
const BLOOM_LEVELS: usize = 6;

pub(crate) struct PostPipelines {
    bloom_down: wgpu::RenderPipeline,
    bloom_up: wgpu::RenderPipeline,
    histogram: wgpu::ComputePipeline,
    average: wgpu::ComputePipeline,
    composite: wgpu::RenderPipeline,
    composite_over: wgpu::RenderPipeline,
    /// Over another view, drawn for HDR output: what it covers loses that view's gain (its
    /// alpha), shown as SDR.
    composite_over_hdr: wgpu::RenderPipeline,
    fxaa: wgpu::RenderPipeline,
    cas: wgpu::RenderPipeline,
    smaa_edges: wgpu::RenderPipeline,
    smaa_weights: wgpu::RenderPipeline,
    smaa_blend: wgpu::RenderPipeline,
    taa: wgpu::RenderPipeline,
    local_down: wgpu::RenderPipeline,
    local_blur: wgpu::RenderPipeline,
    area: wgpu::TextureView,
    search: wgpu::TextureView,
    linear: wgpu::Sampler,
    point: wgpu::Sampler,
    black: wgpu::TextureView,
    /// A lookup table that's none (1 × 1 × 1), bound when a view has none.
    no_lut: wgpu::TextureView,
}

fn lut(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    size: [u32; 2],
    format: wgpu::TextureFormat,
    data: &[u8],
    bpp: u32,
) -> wgpu::TextureView {
    let t = util::texture(
        device,
        "smaa lut",
        size,
        1,
        1,
        format,
        wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
    );
    queue.write_texture(
        t.as_image_copy(),
        data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(size[0] * bpp),
            rows_per_image: Some(size[1]),
        },
        wgpu::Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: 1,
        },
    );
    util::view(&t)
}

impl PostPipelines {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> PostPipelines {
        let fs = util::FULLSCREEN_VS;
        let bloom = util::module(device, "bloom", &[fs, include_str!("shaders/bloom.wgsl")]);
        let exposure = util::module(device, "exposure", &[include_str!("shaders/exposure.wgsl")]);
        let composite = util::module(
            device,
            "composite",
            &[fs, include_str!("shaders/composite.wgsl")],
        );
        let fxaa = util::module(device, "fxaa", &[fs, include_str!("shaders/fxaa.wgsl")]);
        let cas = util::module(device, "cas", &[fs, include_str!("shaders/cas.wgsl")]);
        let taa = util::module(device, "taa", &[fs, include_str!("shaders/taa.wgsl")]);
        let local = util::module(
            device,
            "local exposure",
            &[fs, include_str!("shaders/local_exposure.wgsl")],
        );
        let smaa_src = include_str!("shaders/smaa.wgsl");
        let part = |name: &str| -> String {
            let head = smaa_src.split("//@@EDGES").next().unwrap_or_default();
            let start = smaa_src.find(&format!("//@@{name}")).unwrap_or(0);
            let rest = &smaa_src[start..];
            let end = rest[3..].find("//@@").map_or(rest.len(), |e| e + 3);
            format!("{fs}{head}{}", &rest[..end])
        };
        let smaa_e = util::module(device, "smaa edges", &[&part("EDGES")]);
        let smaa_w = util::module(device, "smaa weights", &[&part("WEIGHTS")]);
        let smaa_b = util::module(device, "smaa blend", &[&part("BLEND")]);
        let over = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::SrcAlpha,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent::OVER,
        };
        let sampler = |filter| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("post"),
                mag_filter: filter,
                min_filter: filter,
                ..Default::default()
            })
        };
        PostPipelines {
            bloom_down: util::fullscreen(device, &bloom, "fs_down", util::HDR_FORMAT, None),
            bloom_up: util::fullscreen(device, &bloom, "fs_up", util::HDR_FORMAT, None),
            histogram: util::compute(device, &exposure, "cs_histogram"),
            average: util::compute(device, &exposure, "cs_average"),
            composite: util::fullscreen(device, &composite, "fs_composite", LDR_SRGB, None),
            composite_over: util::fullscreen(
                device,
                &composite,
                "fs_composite",
                LDR_SRGB,
                Some(over),
            ),
            composite_over_hdr: util::fullscreen(
                device,
                &composite,
                "fs_composite",
                LDR_SRGB,
                Some(wgpu::BlendState {
                    color: over.color,
                    alpha: wgpu::BlendComponent {
                        src_factor: wgpu::BlendFactor::Zero,
                        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                        operation: wgpu::BlendOperation::Add,
                    },
                }),
            ),
            fxaa: util::fullscreen(device, &fxaa, "fs_fxaa", LDR_FORMAT, None),
            cas: util::fullscreen(device, &cas, "fs_cas", LDR_FORMAT, None),
            smaa_edges: util::fullscreen(
                device,
                &smaa_e,
                "fs_edges",
                wgpu::TextureFormat::Rg8Unorm,
                None,
            ),
            smaa_weights: util::fullscreen(device, &smaa_w, "fs_weights", LDR_FORMAT, None),
            smaa_blend: util::fullscreen(device, &smaa_b, "fs_blend", LDR_SRGB, None),
            taa: util::fullscreen(device, &taa, "fs_taa", util::HDR_FORMAT, None),
            local_down: util::fullscreen(device, &local, "fs_down", util::HDR_FORMAT, None),
            local_blur: util::fullscreen(device, &local, "fs_blur", util::HDR_FORMAT, None),
            area: lut(
                device,
                queue,
                [80, 80],
                wgpu::TextureFormat::Rg8Unorm,
                &crate::smaa::area_texture(),
                2,
            ),
            search: lut(
                device,
                queue,
                [64, 16],
                wgpu::TextureFormat::R8Unorm,
                &crate::smaa::search_texture(),
                1,
            ),
            linear: sampler(wgpu::FilterMode::Linear),
            point: sampler(wgpu::FilterMode::Nearest),
            black: util::view(&util::target(device, "black", [1, 1], util::HDR_FORMAT)),
            no_lut: lut_texture(device, queue, &[0; 4], 1),
        }
    }
}

/// Frames a texture of the post passes is kept unused (a setting turned off, an effect
/// faded to nothing) before it's let go.
const KEEP_UNUSED: u32 = 120;

/// What's made on first use and let go after [`KEEP_UNUSED`] frames without one.
struct OnUse<T> {
    made: Option<T>,
    unused: u32,
}

impl<T> Default for OnUse<T> {
    fn default() -> Self {
        OnUse {
            made: None,
            unused: 0,
        }
    }
}

impl<T> OnUse<T> {
    /// It, made now if it isn't.
    fn get(&mut self, make: impl FnOnce() -> T) -> &T {
        self.unused = 0;
        self.made.get_or_insert_with(make)
    }

    /// Made if `on` (used this frame), otherwise not used this frame.
    fn want(&mut self, on: bool, make: impl FnOnce() -> T) {
        if on {
            self.get(make);
        } else {
            self.skip();
        }
    }

    /// Not used this frame.
    fn skip(&mut self) {
        self.unused = self.unused.saturating_add(1);
        if self.unused > KEEP_UNUSED {
            self.made = None;
        }
    }

    #[cfg(test)]
    fn is_made(&self) -> bool {
        self.made.is_some()
    }
}

#[cfg(test)]
impl PostTextures {
    /// Which of its passes' textures are made: bloom's, local exposure's, the LDR image,
    /// the sharpened one's, SMAA's.
    pub(crate) fn made(&self) -> [bool; 5] {
        [
            self.bloom.is_made(),
            self.local.is_made(),
            self.ldr.is_made(),
            self.sharp.is_made(),
            self.smaa.is_made(),
        ]
    }
}

/// Bloom's chain: each level down (and its size), then each up.
type BloomChain = (Vec<(wgpu::TextureView, [u32; 2])>, Vec<wgpu::TextureView>);

/// A view's post-processing textures, at its output size, kept between frames. Those of
/// passes that may be off (bloom, local exposure, the anti-aliasing and sharpening passes'
/// images) are made when they're used: four full-size images and bloom's chain, otherwise
/// kept for every view.
pub(crate) struct PostTextures {
    pub size: [u32; 2],
    scene_size: [u32; 2],
    bloom: OnUse<BloomChain>,
    /// The composite's result when an AA pass follows: as sRGB (to blend) and as plain bytes
    /// (gamma-encoded, for edges).
    ldr: OnUse<(wgpu::TextureView, wgpu::TextureView)>,
    /// The anti-aliased image when sharpening follows it.
    sharp: OnUse<(wgpu::TextureView, wgpu::TextureView)>,
    /// SMAA's edges and blend weights.
    smaa: OnUse<(wgpu::TextureView, wgpu::TextureView)>,
    cas_params: wgpu::Buffer,
    histogram: wgpu::Buffer,
    pub exposure: wgpu::Buffer,
    exposure_params: wgpu::Buffer,
    composite_params: wgpu::Buffer,
    /// Colour grading's curves (two rows), and what they were made from (to write them
    /// again when they change).
    curves: wgpu::Texture,
    curves_view: wgpu::TextureView,
    curves_of: Option<std::sync::Arc<Vec<[f32; 4]>>>,
    bloom_params: Vec<wgpu::Buffer>,
    texel: wgpu::Buffer,
    pub exposure_ready: bool,
    /// Local exposure: its areas' brightness (an eighth of the scene's size), then smoothed.
    local: OnUse<[wgpu::TextureView; 2]>,
    /// The lookup tables on the GPU (tonemapping's, colour grading's): what each was made
    /// from, the texture, its side.
    luts: [Option<(
        std::sync::Arc<umbara_assets::mesh::ImageData>,
        wgpu::TextureView,
        u32,
    )>; 2],
}

/// Bloom's levels for a scene of `scene_size`.
fn bloom_chain(device: &wgpu::Device, scene_size: [u32; 2]) -> BloomChain {
    let mut down = Vec::new();
    let mut up = Vec::new();
    let mut s = [(scene_size[0] / 2).max(1), (scene_size[1] / 2).max(1)];
    for i in 0..BLOOM_LEVELS {
        down.push((
            util::view(&util::target(device, "bloom", s, util::HDR_FORMAT)),
            s,
        ));
        if i + 1 < BLOOM_LEVELS {
            up.push(util::view(&util::target(
                device,
                "bloom up",
                s,
                util::HDR_FORMAT,
            )));
        }
        s = [(s[0] / 2).max(1), (s[1] / 2).max(1)];
    }
    (down, up)
}

/// Local exposure's two images, an eighth of the scene's size.
fn local_images(device: &wgpu::Device, scene_size: [u32; 2]) -> [wgpu::TextureView; 2] {
    let eighth = [
        scene_size[0].div_ceil(8).max(1),
        scene_size[1].div_ceil(8).max(1),
    ];
    [
        util::view(&util::target(
            device,
            "local exposure",
            eighth,
            util::HDR_FORMAT,
        )),
        util::view(&util::target(
            device,
            "local exposure smoothed",
            eighth,
            util::HDR_FORMAT,
        )),
    ]
}

/// An LDR image of `size`: as sRGB and as plain bytes.
fn ldr_image(
    device: &wgpu::Device,
    label: &str,
    size: [u32; 2],
) -> (wgpu::TextureView, wgpu::TextureView) {
    let t = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: size[0].max(1),
            height: size[1].max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: LDR_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[LDR_SRGB],
    });
    let srgb = t.create_view(&wgpu::TextureViewDescriptor {
        format: Some(LDR_SRGB),
        ..Default::default()
    });
    (srgb, util::view(&t))
}

impl PostTextures {
    pub fn new(device: &wgpu::Device, size: [u32; 2], scene_size: [u32; 2]) -> PostTextures {
        let curves = util::texture(
            device,
            "grading curves",
            [CURVE_SAMPLES as u32, 2],
            1,
            1,
            wgpu::TextureFormat::Rgba16Float,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        );
        PostTextures {
            size,
            scene_size,
            local: OnUse::default(),
            luts: [None, None],
            bloom: OnUse::default(),
            ldr: OnUse::default(),
            sharp: OnUse::default(),
            smaa: OnUse::default(),
            cas_params: util::uniform(device, "cas params", 16),
            histogram: util::storage_buffer(device, "histogram", 256 * 4),
            exposure: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("exposure"),
                size: 16,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            exposure_params: util::uniform(device, "exposure params", 32),
            composite_params: util::uniform(device, "composite params", 240),
            curves_view: util::view(&curves),
            curves,
            curves_of: None,
            bloom_params: (0..BLOOM_LEVELS * 2)
                .map(|_| util::uniform(device, "bloom params", 32))
                .collect(),
            texel: util::uniform(device, "texel", 16),
            exposure_ready: false,
        }
    }
}

/// What the post passes start from.
pub(crate) struct PostInput<'a> {
    /// The lit scene (HDR), and the part of it in use (uv scale) and its pixel size.
    pub scene: &'a wgpu::TextureView,
    pub uv_scale: [f32; 2],
    pub scene_size: [u32; 2],
    pub post: &'a Post,
    pub bloom: bool,
    pub aa: AntiAliasing,
    pub dt: f32,
    /// Where on the output this view goes (pixels), and whether it's drawn over what's there.
    pub viewport: [f32; 4],
    pub overlay: bool,
    /// The output's first view this frame: it clears the output (a clear takes the whole of
    /// it, whatever the viewport); the next ones (split screen, picture in picture) draw
    /// into their part, the rest kept.
    pub first: bool,
    /// The scene stretched to the output by its nearest pixel (square blocks), not smoothly.
    pub point: bool,
    /// HDR output: the display's peak over paper white (1 or less: SDR). The output's alpha
    /// then holds how much brighter than the SDR picture each pixel shows (see
    /// `composite.wgsl`'s `hdr_gain`).
    pub headroom: f32,
}

/// Points along each colour grading curve (the curves texture's width).
const CURVE_SAMPLES: usize = 256;

/// A half float's bits (rounded towards zero; tiny values flushed to zero).
pub(crate) fn half_bits(x: f32) -> u16 {
    let b = x.to_bits();
    let sign = ((b >> 16) & 0x8000) as u16;
    let exp = ((b >> 23) & 0xff) as i32 - 127 + 15;
    let mant = b & 0x7f_ffff;
    if x.is_nan() {
        sign | 0x7e00
    } else if exp >= 31 {
        sign | 0x7c00
    } else if exp <= 0 {
        if exp < -10 {
            sign
        } else {
            sign | ((mant | 0x80_0000) >> (14 - exp)) as u16
        }
    } else {
        sign | ((exp as u16) << 10) | (mant >> 13) as u16
    }
}

/// Colour grading's curves into their texture: two rows of [`CURVE_SAMPLES`], as half floats.
/// A lookup table's 3D texture, `side` a side: half floats, red changing fastest, then green,
/// then blue.
fn lut_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    data: &[u16],
    side: u32,
) -> wgpu::TextureView {
    let size = wgpu::Extent3d {
        width: side,
        height: side,
        depth_or_array_layers: side,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("lookup table"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        texture.as_image_copy(),
        bytemuck::cast_slice(data),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(side * 8),
            rows_per_image: Some(side),
        },
        size,
    );
    util::view(&texture)
}

fn write_curves(queue: &wgpu::Queue, texture: &wgpu::Texture, curves: &[[f32; 4]]) {
    let mut data: Vec<u16> = Vec::with_capacity(CURVE_SAMPLES * 2 * 4);
    for i in 0..CURVE_SAMPLES * 2 {
        let v = curves.get(i).copied().unwrap_or([0.0; 4]);
        data.extend(v.map(half_bits));
    }
    queue.write_texture(
        texture.as_image_copy(),
        bytemuck::cast_slice(&data),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(CURVE_SAMPLES as u32 * 8),
            rows_per_image: Some(2),
        },
        wgpu::Extent3d {
            width: CURVE_SAMPLES as u32,
            height: 2,
            depth_or_array_layers: 1,
        },
    );
}

fn white_balance(temperature: f32, tint: f32) -> [f32; 3] {
    // Warmer: more red, less blue; tint: green against magenta. Normalized to keep
    // brightness.
    let r = 1.0 + 0.25 * temperature;
    let b = 1.0 - 0.25 * temperature;
    let g = 1.0 - 0.15 * tint;
    let l = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    [r / l, g / l, b / l]
}

impl PostPipelines {
    #[allow(clippy::too_many_arguments)]
    pub fn run(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        t: &mut PostTextures,
        input: &PostInput<'_>,
        out_srgb: &wgpu::TextureView,
        out_plain: &wgpu::TextureView,
    ) {
        let p = input.post;
        let bloom_on = input.bloom && p.bloom_intensity > 0.0;
        let local_on = p.local_exposure > 0.0;
        let aa_pass = matches!(input.aa, AntiAliasing::Fxaa | AntiAliasing::Smaa) && !input.overlay;
        let sharpen = p.sharpening > 0.0 && !input.overlay;
        // What this frame's passes draw into, made if it isn't (the rest let go a while
        // after it's last used).
        let (size, scene_size) = (t.size, t.scene_size);
        t.bloom.want(bloom_on, || bloom_chain(device, scene_size));
        t.local.want(local_on, || local_images(device, scene_size));
        t.ldr
            .want(aa_pass || sharpen, || ldr_image(device, "ldr", size));
        t.sharp.want(aa_pass && sharpen, || {
            ldr_image(device, "ldr anti-aliased", size)
        });
        let smaa = aa_pass && input.aa == AntiAliasing::Smaa;
        t.smaa.want(smaa, || {
            (
                util::view(&util::target(
                    device,
                    "smaa edges",
                    size,
                    wgpu::TextureFormat::Rg8Unorm,
                )),
                util::view(&util::target(device, "smaa weights", size, LDR_FORMAT)),
            )
        });
        // Bloom.
        if let Some((bloom_down, bloom_up)) = t.bloom.made.as_ref().filter(|_| bloom_on) {
            let n = bloom_down.len();
            for i in 0..n {
                let (src, src_size) = if i == 0 {
                    (input.scene, input.scene_size)
                } else {
                    (&bloom_down[i - 1].0, bloom_down[i - 1].1)
                };
                let params: [f32; 8] = [
                    p.bloom_threshold,
                    0.5,
                    0.0,
                    if i == 0 { 1.0 } else { 0.0 },
                    1.0 / src_size[0] as f32,
                    1.0 / src_size[1] as f32,
                    0.0,
                    0.0,
                ];
                queue.write_buffer(&t.bloom_params[i], 0, util::f32s(&params));
                let g = util::bind_at(
                    device,
                    &self.bloom_down.get_bind_group_layout(0),
                    &[
                        (0, wgpu::BindingResource::TextureView(src)),
                        (1, wgpu::BindingResource::Sampler(&self.linear)),
                        (2, t.bloom_params[i].as_entire_binding()),
                    ],
                );
                util::draw_fullscreen(
                    encoder,
                    &self.bloom_down,
                    &[&g],
                    &bloom_down[i].0,
                    wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    None,
                );
            }
            // Up: each level mixes in the one below.
            for i in (0..n - 1).rev() {
                let below = if i + 1 == n - 1 {
                    &bloom_down[n - 1].0
                } else {
                    &bloom_up[i + 1]
                };
                let below_size = bloom_down[i + 1].1;
                let params: [f32; 8] = [
                    0.0,
                    0.0,
                    p.bloom_scatter.clamp(0.0, 1.0),
                    0.0,
                    1.0 / below_size[0] as f32,
                    1.0 / below_size[1] as f32,
                    0.0,
                    0.0,
                ];
                let buf = &t.bloom_params[BLOOM_LEVELS + i];
                queue.write_buffer(buf, 0, util::f32s(&params));
                let g = util::bind_at(
                    device,
                    &self.bloom_up.get_bind_group_layout(0),
                    &[
                        (0, wgpu::BindingResource::TextureView(below)),
                        (1, wgpu::BindingResource::Sampler(&self.linear)),
                        (2, buf.as_entire_binding()),
                        (3, wgpu::BindingResource::TextureView(&bloom_down[i].0)),
                    ],
                );
                util::draw_fullscreen(
                    encoder,
                    &self.bloom_up,
                    &[&g],
                    &bloom_up[i],
                    wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    None,
                );
            }
        }
        // Automatic exposure.
        if p.auto_exposure {
            let params: [f32; 8] = [
                -10.0,
                20.0,
                input.dt.max(0.0) * p.adaptation_speed.max(0.0),
                p.exposure,
                p.auto_min,
                p.auto_max,
                if t.exposure_ready { 0.0 } else { 1.0 },
                0.0,
            ];
            queue.write_buffer(&t.exposure_params, 0, util::f32s(&params));
            let g = util::bind_at(
                device,
                &self.histogram.get_bind_group_layout(0),
                &[
                    (0, wgpu::BindingResource::TextureView(input.scene)),
                    (1, t.histogram.as_entire_binding()),
                    (2, t.exposure_params.as_entire_binding()),
                ],
            );
            let [w, h] = input.scene_size;
            util::dispatch(
                encoder,
                &self.histogram,
                &[&g],
                [
                    util::groups(w.div_ceil(2), 16),
                    util::groups(h.div_ceil(2), 16),
                    1,
                ],
            );
            let g = util::bind_at(
                device,
                &self.average.get_bind_group_layout(0),
                &[
                    (1, t.histogram.as_entire_binding()),
                    (2, t.exposure_params.as_entire_binding()),
                    (3, t.exposure.as_entire_binding()),
                ],
            );
            util::dispatch(encoder, &self.average, &[&g], [1, 1, 1]);
            t.exposure_ready = true;
        } else {
            t.exposure_ready = false;
        }
        // Local exposure: the areas' brightness, then smoothed among those alike.
        if let Some(local) = t.local.made.as_ref().filter(|_| local_on) {
            let down = util::bind_at(
                device,
                &self.local_down.get_bind_group_layout(0),
                &[
                    (0, wgpu::BindingResource::TextureView(input.scene)),
                    (1, wgpu::BindingResource::Sampler(&self.linear)),
                ],
            );
            util::draw_fullscreen(
                encoder,
                &self.local_down,
                &[&down],
                &local[0],
                wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                None,
            );
            let blur = util::bind_at(
                device,
                &self.local_blur.get_bind_group_layout(0),
                &[(0, wgpu::BindingResource::TextureView(&local[0]))],
            );
            util::draw_fullscreen(
                encoder,
                &self.local_blur,
                &[&blur],
                &local[1],
                wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                None,
            );
        }
        // Composite.
        let tonemapper = match p.tonemapper {
            Tonemapper::None => 0.0,
            Tonemapper::Neutral => 1.0,
            Tonemapper::Agx => 2.0,
            Tonemapper::Aces => 3.0,
            Tonemapper::Lookup => 4.0,
        };
        // The lookup tables: each made again when what it's made from changes.
        let mut lut_sides = [0.0f32; 2];
        for (i, l) in [&p.tonemap_lookup, &p.grading_lookup]
            .into_iter()
            .enumerate()
        {
            let Some(l) = l else {
                t.luts[i] = None;
                continue;
            };
            let img = &l.texture.image;
            let fresh = t.luts[i]
                .as_ref()
                .is_none_or(|(of, _, _)| !std::sync::Arc::ptr_eq(of, img));
            if fresh {
                t.luts[i] = umbara_assets::lut::side(img.width, img.height).map(|side| {
                    let n = side as usize;
                    let mut data: Vec<u16> = Vec::with_capacity(n * n * n * 4);
                    for b in 0..side {
                        for g in 0..side {
                            for r in 0..side {
                                let c = umbara_assets::lut::at(img, side, r, g, b);
                                data.extend([c[0], c[1], c[2], 1.0].map(half_bits));
                            }
                        }
                    }
                    (img.clone(), lut_texture(device, queue, &data, side), side)
                });
            }
            if let Some((_, _, side)) = &t.luts[i] {
                lut_sides[i] = *side as f32;
            }
        }
        let contribution = |l: &Option<crate::types::Lookup>| {
            l.as_ref().map_or(0.0, |l| l.contribution.clamp(0.0, 1.0))
        };
        let wb = white_balance(p.temperature, p.tint);
        let [_, _, vw, vh] = input.viewport;
        let grading = p.grading.clone().unwrap_or_default();
        let curves = p.grading.as_ref().and_then(|g| g.curves.clone());
        if let Some(c) = &curves
            && t.curves_of
                .as_ref()
                .is_none_or(|o| !std::sync::Arc::ptr_eq(o, c))
        {
            write_curves(queue, &t.curves, c);
            t.curves_of = Some(c.clone());
        }
        let on = if p.grading.is_some() { 1.0 } else { 0.0 };
        let m = grading.mixer;
        let params: [f32; 60] = [
            p.exposure,
            if p.auto_exposure { 1.0 } else { 0.0 },
            tonemapper,
            if bloom_on { p.bloom_intensity } else { 0.0 },
            wb[0],
            wb[1],
            wb[2],
            p.contrast,
            p.shadows_tint.x,
            p.shadows_tint.y,
            p.shadows_tint.z,
            p.saturation,
            p.highlights_tint.x,
            p.highlights_tint.y,
            p.highlights_tint.z,
            p.vignette_intensity,
            p.vignette_color.x,
            p.vignette_color.y,
            p.vignette_color.z,
            p.vignette_smoothness,
            p.bloom_tint.x,
            p.bloom_tint.y,
            p.bloom_tint.z,
            if input.overlay { 1.0 } else { 0.0 },
            input.uv_scale[0],
            input.uv_scale[1],
            // A round vignette measures across by the height; one that follows the screen
            // measures each axis by its own size.
            if p.vignette_rounded {
                vw / vh.max(1.0)
            } else {
                1.0
            },
            p.chromatic_aberration.clamp(0.0, 1.0),
            m[0].x,
            m[0].y,
            m[0].z,
            on,
            m[1].x,
            m[1].y,
            m[1].z,
            grading.hue_shift / 360.0,
            m[2].x,
            m[2].y,
            m[2].z,
            if curves.is_some() { 1.0 } else { 0.0 },
            grading.lift.x,
            grading.lift.y,
            grading.lift.z,
            0.0,
            grading.gamma.x.max(0.01),
            grading.gamma.y.max(0.01),
            grading.gamma.z.max(0.01),
            0.0,
            grading.gain.x,
            grading.gain.y,
            grading.gain.z,
            0.0,
            if local_on {
                p.local_exposure.clamp(0.0, 1.0)
            } else {
                0.0
            },
            p.local_exposure_limit.clamp(0.5, 4.0),
            if input.headroom > 1.0 {
                input.headroom
            } else {
                0.0
            },
            0.0,
            lut_sides[0],
            contribution(&p.tonemap_lookup),
            lut_sides[1],
            contribution(&p.grading_lookup),
        ];
        queue.write_buffer(&t.composite_params, 0, util::f32s(&params));
        let bloom_view = match t.bloom.made.as_ref() {
            Some((_, up)) if bloom_on => &up[0],
            _ => &self.black,
        };
        let pipeline = if input.overlay && input.headroom > 1.0 {
            &self.composite_over_hdr
        } else if input.overlay {
            &self.composite_over
        } else {
            &self.composite
        };
        let g = util::bind_at(
            device,
            &pipeline.get_bind_group_layout(0),
            &[
                (0, wgpu::BindingResource::TextureView(input.scene)),
                (1, wgpu::BindingResource::TextureView(bloom_view)),
                (2, wgpu::BindingResource::Sampler(&self.linear)),
                (3, t.composite_params.as_entire_binding()),
                (4, t.exposure.as_entire_binding()),
                (5, wgpu::BindingResource::TextureView(&t.curves_view)),
                (
                    8,
                    wgpu::BindingResource::TextureView(
                        t.luts[0].as_ref().map_or(&self.no_lut, |l| &l.1),
                    ),
                ),
                (
                    9,
                    wgpu::BindingResource::TextureView(
                        t.luts[1].as_ref().map_or(&self.no_lut, |l| &l.1),
                    ),
                ),
                (
                    7,
                    wgpu::BindingResource::TextureView(match t.local.made.as_ref() {
                        Some(l) if local_on => &l[1],
                        _ => &self.black,
                    }),
                ),
                (
                    6,
                    wgpu::BindingResource::Sampler(if input.point {
                        &self.point
                    } else {
                        &self.linear
                    }),
                ),
            ],
        );
        let out_load = if input.overlay || !input.first {
            wgpu::LoadOp::Load
        } else {
            wgpu::LoadOp::Clear(wgpu::Color::BLACK)
        };
        if !aa_pass && !sharpen {
            util::draw_fullscreen(
                encoder,
                pipeline,
                &[&g],
                out_srgb,
                out_load,
                Some(input.viewport),
            );
            return;
        }
        // Into the LDR texture, then anti-aliased into the output (whole: one view).
        let Some((ldr_srgb, ldr_plain)) = t.ldr.made.as_ref() else {
            return;
        };
        util::draw_fullscreen(
            encoder,
            pipeline,
            &[&g],
            ldr_srgb,
            wgpu::LoadOp::Clear(wgpu::Color::BLACK),
            None,
        );
        let [w, h] = t.size;
        let rt = [1.0 / w as f32, 1.0 / h as f32, w as f32, h as f32];
        queue.write_buffer(&t.texel, 0, util::f32s(&rt));
        // Anti-aliased into the output, or (sharpening after it) into a texture of its own.
        let sharp = t.sharp.made.as_ref().filter(|_| aa_pass && sharpen);
        let (aa_plain, aa_srgb, aa_viewport, aa_load) = if let Some((srgb, plain)) = sharp {
            (plain, srgb, None, wgpu::LoadOp::Clear(wgpu::Color::BLACK))
        } else {
            (out_plain, out_srgb, Some(input.viewport), out_load)
        };
        match input.aa {
            _ if !aa_pass => {}
            AntiAliasing::Fxaa => {
                let g = util::bind_at(
                    device,
                    &self.fxaa.get_bind_group_layout(0),
                    &[
                        (0, wgpu::BindingResource::TextureView(ldr_plain)),
                        (1, wgpu::BindingResource::Sampler(&self.linear)),
                        (2, t.texel.as_entire_binding()),
                    ],
                );
                util::draw_fullscreen(encoder, &self.fxaa, &[&g], aa_plain, aa_load, aa_viewport);
            }
            _ => {
                let Some((edges, weights)) = t.smaa.made.as_ref() else {
                    return;
                };
                let g = util::bind_at(
                    device,
                    &self.smaa_edges.get_bind_group_layout(0),
                    &[
                        (0, wgpu::BindingResource::TextureView(ldr_plain)),
                        (1, wgpu::BindingResource::Sampler(&self.linear)),
                        (2, t.texel.as_entire_binding()),
                    ],
                );
                util::draw_fullscreen(
                    encoder,
                    &self.smaa_edges,
                    &[&g],
                    edges,
                    wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    None,
                );
                let g = util::bind_at(
                    device,
                    &self.smaa_weights.get_bind_group_layout(0),
                    &[
                        (0, wgpu::BindingResource::TextureView(edges)),
                        (1, wgpu::BindingResource::TextureView(&self.area)),
                        (2, wgpu::BindingResource::TextureView(&self.search)),
                        (3, wgpu::BindingResource::Sampler(&self.linear)),
                        (4, wgpu::BindingResource::Sampler(&self.point)),
                        (5, t.texel.as_entire_binding()),
                    ],
                );
                util::draw_fullscreen(
                    encoder,
                    &self.smaa_weights,
                    &[&g],
                    weights,
                    wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    None,
                );
                let g = util::bind_at(
                    device,
                    &self.smaa_blend.get_bind_group_layout(0),
                    &[
                        (0, wgpu::BindingResource::TextureView(ldr_srgb)),
                        (1, wgpu::BindingResource::TextureView(weights)),
                        (2, wgpu::BindingResource::Sampler(&self.linear)),
                        (3, t.texel.as_entire_binding()),
                    ],
                );
                util::draw_fullscreen(
                    encoder,
                    &self.smaa_blend,
                    &[&g],
                    aa_srgb,
                    aa_load,
                    aa_viewport,
                );
            }
        }
        // Sharpened into the output.
        if sharpen {
            let src = match sharp {
                Some((_, plain)) => plain,
                None => ldr_plain,
            };
            let params = [
                1.0 / w as f32,
                1.0 / h as f32,
                p.sharpening.clamp(0.0, 1.0),
                0.0,
            ];
            queue.write_buffer(&t.cas_params, 0, util::f32s(&params));
            let g = util::bind_at(
                device,
                &self.cas.get_bind_group_layout(0),
                &[
                    (0, wgpu::BindingResource::TextureView(src)),
                    (1, wgpu::BindingResource::Sampler(&self.point)),
                    (2, t.cas_params.as_entire_binding()),
                ],
            );
            util::draw_fullscreen(
                encoder,
                &self.cas,
                &[&g],
                out_plain,
                out_load,
                Some(input.viewport),
            );
        }
    }

    /// Temporal anti-aliasing: `current` and the history into `out` (the next history).
    #[allow(clippy::too_many_arguments)]
    pub fn taa(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        params: &wgpu::Buffer,
        current: &wgpu::TextureView,
        history: &wgpu::TextureView,
        velocity: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        out: &wgpu::TextureView,
        size: [u32; 2],
        first: bool,
        (history_share, clip): (f32, f32),
    ) {
        let p = [
            1.0 / size[0] as f32,
            1.0 / size[1] as f32,
            if first { 1.0 } else { 0.0 },
            1.0 - history_share.clamp(0.5, 0.97),
            clip.clamp(0.5, 2.0),
            0.0,
            0.0,
            0.0,
        ];
        queue.write_buffer(params, 0, util::f32s(&p));
        let g = util::bind_at(
            device,
            &self.taa.get_bind_group_layout(0),
            &[
                (0, wgpu::BindingResource::TextureView(current)),
                (1, wgpu::BindingResource::TextureView(history)),
                (2, wgpu::BindingResource::TextureView(velocity)),
                (3, wgpu::BindingResource::TextureView(depth)),
                (4, wgpu::BindingResource::Sampler(&self.linear)),
                (5, params.as_entire_binding()),
            ],
        );
        util::draw_fullscreen(
            encoder,
            &self.taa,
            &[&g],
            out,
            wgpu::LoadOp::Clear(wgpu::Color::BLACK),
            None,
        );
    }
}
