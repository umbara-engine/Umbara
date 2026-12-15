//! HDR output: a window surface that shows brighter than paper white, as wgpu and the system
//! offer one (scRGB, extended sRGB or HDR10's PQ), and a target drawn for it (see
//! [`Target::set_hdr_headroom`]) shown on it with the game's interface over it.
//!
//! The target holds the SDR picture as always, its alpha how much brighter each pixel shows;
//! presenting multiplies that in, lays the interface (drawn apart, at paper white) over it and
//! encodes the result as the surface wants it.

use crate::{Renderer, Target};

/// How a surface wants its values.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Encoding {
    /// Linear, `white` the value of paper white: scRGB, where 1 is 80 nits (Windows), or 1 is
    /// the system's SDR white (Apple's EDR).
    Linear { white: f32 },
    /// The sRGB curve carried on past 1 (the browser's HDR canvas), `white` as for `Linear`.
    ExtendedSrgb { white: f32 },
    /// HDR10: BT.2020 colours, PQ-encoded absolute luminance; paper white at `paper_white`
    /// nits.
    Pq { paper_white: f32 },
}

impl Encoding {
    fn uniform(self, headroom: f32) -> [f32; 4] {
        match self {
            Encoding::Linear { white } => [headroom, white, 0.0, 0.0],
            Encoding::ExtendedSrgb { white } => [headroom, white, 1.0, 0.0],
            Encoding::Pq { paper_white } => [headroom, paper_white / 10000.0, 2.0, 0.0],
        }
    }

    /// `c` (linear, 1 paper white) as the surface wants it: what the GPU writes (see `SHADER`).
    pub fn encode(self, c: [f32; 3]) -> [f32; 3] {
        match self {
            Encoding::Linear { white } => c.map(|x| x * white),
            Encoding::ExtendedSrgb { white } => c.map(|x| {
                let v = (x * white).abs();
                let e = if v <= 0.003_130_8 {
                    v * 12.92
                } else {
                    1.055 * v.powf(1.0 / 2.4) - 0.055
                };
                e.copysign(x)
            }),
            Encoding::Pq { paper_white } => {
                let [r, g, b] = c.map(|x| x.max(0.0));
                let wide = [
                    0.627_404 * r + 0.329_283 * g + 0.043_313 * b,
                    0.069_097 * r + 0.919_540 * g + 0.011_362 * b,
                    0.016_391 * r + 0.088_013 * g + 0.895_595 * b,
                ];
                wide.map(|x| pq((x * paper_white / 10000.0).clamp(0.0, 1.0)))
            }
        }
    }
}

/// SMPTE ST 2084's encoding of `y` (absolute luminance over 10,000 nits).
fn pq(y: f32) -> f32 {
    let (m1, m2) = (0.159_301_76, 78.84375);
    let (c1, c2, c3) = (0.835_937_5, 18.851_562, 18.6875);
    let p = y.powf(m1);
    ((c1 + c2 * p) / (1.0 + c3 * p)).powf(m2)
}

/// A surface configured for HDR output, and what's drawn for it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HdrSurface {
    pub format: wgpu::TextureFormat,
    pub color_space: wgpu::SurfaceColorSpace,
    pub encoding: Encoding,
    /// The peak over paper white (more than 1): what targets are drawn for
    /// ([`Target::set_hdr_headroom`]).
    pub headroom: f32,
}

/// What HDR output the game asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HdrRequest {
    /// Only when the display says it's showing HDR (otherwise also where it doesn't say).
    pub auto: bool,
    /// Nits of paper white: what SDR white (the interface's, the scene's 1) shows at.
    pub paper_white: f32,
    /// Nits of the brightest highlights; 0: the display's own (1000 where it doesn't say).
    pub peak: f32,
}

/// Where the peak is unknown and none is asked for.
const DEFAULT_PEAK: f32 = 1000.0;

/// The HDR surface `request` gets on a surface of `formats` (wgpu's
/// `SurfaceCapabilities::format_capabilities`) showing on `display`: scRGB first, then
/// extended sRGB, then PQ. `None` (SDR) where the surface has none of them, the peak isn't
/// above paper white, the display says it isn't in HDR, or for Auto it doesn't say it is.
pub fn choose(
    formats: &[wgpu::SurfaceFormatCapabilities],
    display: &wgpu::DisplayHdrInfo,
    request: HdrRequest,
) -> Option<HdrSurface> {
    use wgpu::{SurfaceColorSpace as Space, SurfaceColorSpaces as Spaces, TextureFormat as F};
    let showing_hdr = display
        .coarse
        .and_then(|c| c.high_dynamic_range)
        .or_else(|| display.tone_map_headroom().map(|h| h > 1.0));
    if showing_hdr == Some(false) || (request.auto && showing_hdr.is_none()) {
        return None;
    }
    let offers = |format: F, space: Spaces| {
        formats
            .iter()
            .any(|f| f.format == format && f.color_spaces.contains(space))
    };
    let paper = request.paper_white.clamp(10.0, 10000.0);
    let nits = display.luminance;
    let max_nits = nits.and_then(|l| l.max_nits).filter(|n| *n > 0.0);
    let mut peak = if request.peak > 0.0 {
        request.peak
    } else {
        max_nits.unwrap_or(DEFAULT_PEAK)
    };
    if let Some(m) = max_nits {
        peak = peak.min(m);
    }
    let mut headroom = peak / paper;
    // Apple's EDR: no nits, a multiplier over the system's SDR white (paper white there).
    let edr = display.headroom.and_then(|h| h.current.or(h.potential));
    if let Some(h) = edr.filter(|_| nits.is_none()) {
        headroom = headroom.min(h);
    }
    if headroom.is_nan() || headroom <= 1.0 {
        return None;
    }
    // scRGB's 1 is 80 nits where the system counts nits; elsewhere its SDR white.
    let white = if nits.is_some() { paper / 80.0 } else { 1.0 };
    let (format, color_space, encoding) = if offers(F::Rgba16Float, Spaces::EXTENDED_SRGB_LINEAR) {
        (
            F::Rgba16Float,
            Space::ExtendedSrgbLinear,
            Encoding::Linear { white },
        )
    } else if offers(F::Rgba16Float, Spaces::EXTENDED_SRGB) {
        (
            F::Rgba16Float,
            Space::ExtendedSrgb,
            Encoding::ExtendedSrgb { white },
        )
    } else if offers(F::Rgb10a2Unorm, Spaces::BT2100_PQ) {
        (
            F::Rgb10a2Unorm,
            Space::Bt2100Pq,
            Encoding::Pq { paper_white: paper },
        )
    } else {
        return None;
    };
    Some(HdrSurface {
        format,
        color_space,
        encoding,
        headroom,
    })
}

/// The format the interface is drawn in, apart, for HDR output ([`Overlay`]).
pub const OVERLAY_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// The game's interface drawn apart for HDR output: premultiplied, over transparent black, laid
/// over the picture as it's presented.
pub struct Overlay {
    size: [u32; 2],
    view: wgpu::TextureView,
}

impl Overlay {
    pub fn new(device: &wgpu::Device, size: [u32; 2]) -> Overlay {
        let t = crate::util::target(device, "interface overlay", size, OVERLAY_FORMAT);
        Overlay {
            size: [size[0].max(1), size[1].max(1)],
            view: crate::util::view(&t),
        }
    }

    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    /// What to draw the interface into (`OVERLAY_FORMAT`).
    pub fn view(&self) -> &wgpu::TextureView {
        &self.view
    }
}

const SHADER: &str = r"
struct Params {
    // x: the image's headroom (its alpha's: it shows headroom^a times brighter; 1 or less:
    // shown as it is), y: paper white's value (or, for PQ, its nits over 10,000), z: the
    // encoding (0 linear, 1 extended sRGB, 2 PQ).
    p: vec4<f32>,
};

@group(0) @binding(0) var image: texture_2d<f32>;
@group(0) @binding(1) var smp: sampler;
@group(0) @binding(2) var overlay: texture_2d<f32>;
@group(0) @binding(3) var<uniform> params: Params;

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

fn pq(y: vec3<f32>) -> vec3<f32> {
    let p = pow(clamp(y, vec3<f32>(0.0), vec3<f32>(1.0)), vec3<f32>(0.15930176));
    return pow((0.8359375 + 18.851562 * p) / (1.0 + 18.6875 * p), vec3<f32>(78.84375));
}

@fragment
fn fs(v: Out) -> @location(0) vec4<f32> {
    // The picture (linear: sampled through its sRGB view), brightened by its gain.
    let s = textureSample(image, smp, v.uv);
    var c = s.rgb;
    if (params.p.x > 1.0) {
        c = c * exp2(s.a * log2(params.p.x));
    }
    // The interface over it, at paper white.
    let u = textureSample(overlay, smp, v.uv);
    c = c * (1.0 - u.a) + u.rgb;
    let mode = u32(params.p.z);
    if (mode == 0u) {
        return vec4<f32>(c * params.p.y, 1.0);
    }
    if (mode == 1u) {
        let x = abs(c * params.p.y);
        let e = select(1.055 * pow(x, vec3<f32>(1.0 / 2.4)) - 0.055, x * 12.92, x <= vec3<f32>(0.0031308));
        return vec4<f32>(e * sign(c), 1.0);
    }
    let r = max(c, vec3<f32>(0.0));
    let wide = vec3<f32>(
        dot(r, vec3<f32>(0.627404, 0.329283, 0.043313)),
        dot(r, vec3<f32>(0.069097, 0.919540, 0.011362)),
        dot(r, vec3<f32>(0.016391, 0.088013, 0.895595)),
    );
    return vec4<f32>(pq(wide * params.p.y), 1.0);
}
";

/// The pipelines that present to HDR surfaces, one per surface format.
#[derive(Default)]
pub(crate) struct HdrPresent {
    parts: Option<Parts>,
    pipelines: std::collections::HashMap<wgpu::TextureFormat, wgpu::RenderPipeline>,
}

struct Parts {
    shader: wgpu::ShaderModule,
    bind_layout: wgpu::BindGroupLayout,
    layout: wgpu::PipelineLayout,
    sampler: wgpu::Sampler,
    params: wgpu::Buffer,
    /// What's shown where there's no picture (the splash): black.
    black: wgpu::TextureView,
}

impl HdrPresent {
    fn parts(&mut self, device: &wgpu::Device) -> &Parts {
        self.parts.get_or_insert_with(|| {
            let shader = crate::util::module(device, "present hdr", &[SHADER]);
            let texture = |binding| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            };
            let bind_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("present hdr"),
                entries: &[
                    texture(0),
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                    texture(2),
                    wgpu::BindGroupLayoutEntry {
                        binding: 3,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                ],
            });
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("present hdr"),
                bind_group_layouts: &[Some(&bind_layout)],
                immediate_size: 0,
            });
            let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("present hdr"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            });
            let black = crate::util::view(&crate::util::target(
                device,
                "present hdr black",
                [1, 1],
                crate::COLOR_FORMAT,
            ));
            Parts {
                shader,
                bind_layout,
                layout,
                sampler,
                params: crate::util::uniform(device, "present hdr", 16),
                black,
            }
        })
    }

    fn pipeline(&mut self, device: &wgpu::Device, format: wgpu::TextureFormat) {
        if self.pipelines.contains_key(&format) {
            return;
        }
        let parts = self.parts(device);
        let p = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("present hdr"),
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
        });
        self.pipelines.insert(format, p);
    }
}

impl Renderer {
    /// Clears `overlay` to transparent, for this frame's interface.
    pub fn clear_overlay(&self, overlay: &Overlay) {
        let mut encoder = self.device.create_command_encoder(&Default::default());
        drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("clear overlay"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &overlay.view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        }));
        self.queue.submit([encoder.finish()]);
    }

    /// Draws `image` (a target drawn for HDR output, and which of its generated frames: `None`
    /// its own; nothing: black) with `overlay` over it onto an HDR `surface` (a window's
    /// texture of format `format`), encoded as `encoding` says. Returns whether there was the
    /// generated frame asked for.
    pub fn present_hdr(
        &mut self,
        image: Option<(&Target, Option<usize>)>,
        overlay: &Overlay,
        surface: &wgpu::TextureView,
        format: wgpu::TextureFormat,
        encoding: Encoding,
    ) -> bool {
        let device = self.device.clone();
        self.hdr_present.pipeline(&device, format);
        let parts = self.hdr_present.parts(&device);
        let (picture, headroom) = match image {
            Some((t, None)) => (&t.color_view, t.hdr.unwrap_or(0.0)),
            Some((t, Some(i))) => {
                let Some((_, _, srgb)) = t.fg.as_ref().and_then(|f| f.output(i)) else {
                    return false;
                };
                (srgb, t.hdr.unwrap_or(0.0))
            }
            None => (&parts.black, 0.0),
        };
        self.queue.write_buffer(
            &parts.params,
            0,
            crate::util::f32s(&encoding.uniform(headroom)),
        );
        let bind = crate::util::bind(
            &device,
            &parts.bind_layout,
            &[
                crate::util::tex(picture),
                wgpu::BindingResource::Sampler(&parts.sampler),
                crate::util::tex(&overlay.view),
                parts.params.as_entire_binding(),
            ],
        );
        let Some(pipeline) = self.hdr_present.pipelines.get(&format) else {
            return false;
        };
        let mut encoder = device.create_command_encoder(&Default::default());
        crate::util::draw_fullscreen(
            &mut encoder,
            pipeline,
            &[&bind],
            surface,
            wgpu::LoadOp::Clear(wgpu::Color::BLACK),
            None,
        );
        self.queue.submit([encoder.finish()]);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{device, red_cube_view};
    use crate::types::Tonemapper;

    fn caps(
        list: &[(wgpu::TextureFormat, wgpu::SurfaceColorSpaces)],
    ) -> Vec<wgpu::SurfaceFormatCapabilities> {
        list.iter()
            .map(|&(format, color_spaces)| wgpu::SurfaceFormatCapabilities {
                format,
                color_spaces,
            })
            .collect()
    }

    fn windows_display(max_nits: f32) -> wgpu::DisplayHdrInfo {
        wgpu::DisplayHdrInfo {
            luminance: Some(wgpu::DisplayLuminance {
                max_nits: Some(max_nits),
                max_full_frame_nits: None,
                min_nits: None,
                sdr_white_nits: Some(200.0),
            }),
            coarse: Some(wgpu::DisplayCoarseRange {
                high_dynamic_range: Some(true),
                gamut: None,
            }),
            ..Default::default()
        }
    }

    /// scRGB where the surface has it (paper white in 80-nit units, the peak the display's
    /// when it's lower than asked); PQ where only that; SDR where neither, or for Auto on a
    /// display that isn't in HDR.
    #[test]
    fn hdr_surfaces_are_chosen_from_what_the_surface_offers() {
        use wgpu::{SurfaceColorSpaces as S, TextureFormat as F};
        let request = HdrRequest {
            auto: false,
            paper_white: 200.0,
            peak: 1000.0,
        };
        let sdr = caps(&[(F::Bgra8UnormSrgb, S::SRGB)]);
        let all = caps(&[
            (F::Bgra8UnormSrgb, S::SRGB),
            (F::Rgb10a2Unorm, S::BT2100_PQ),
            (F::Rgba16Float, S::EXTENDED_SRGB_LINEAR),
        ]);
        let pq = caps(&[
            (F::Bgra8UnormSrgb, S::SRGB),
            (F::Rgb10a2Unorm, S::BT2100_PQ),
        ]);
        let display = windows_display(600.0);
        assert_eq!(choose(&sdr, &display, request), None);
        let Some(s) = choose(&all, &display, request) else {
            unreachable!("scRGB offered")
        };
        assert_eq!(s.format, F::Rgba16Float);
        assert_eq!(s.color_space, wgpu::SurfaceColorSpace::ExtendedSrgbLinear);
        assert_eq!(s.encoding, Encoding::Linear { white: 2.5 });
        assert!((s.headroom - 3.0).abs() < 1e-4, "{}", s.headroom);
        let Some(s) = choose(&pq, &display, request) else {
            unreachable!("PQ offered")
        };
        assert_eq!(s.encoding, Encoding::Pq { paper_white: 200.0 });
        // The display's own peak.
        let own = HdrRequest {
            peak: 0.0,
            ..request
        };
        let Some(s) = choose(&all, &windows_display(1600.0), own) else {
            unreachable!()
        };
        assert!((s.headroom - 8.0).abs() < 1e-4, "{}", s.headroom);
        // Auto: only on a display that says it's showing HDR; On also where it doesn't say,
        // but not where it says it isn't.
        let auto = HdrRequest {
            auto: true,
            ..request
        };
        let unknown = wgpu::DisplayHdrInfo::default();
        assert!(choose(&all, &display, auto).is_some());
        assert_eq!(choose(&all, &unknown, auto), None);
        assert!(choose(&all, &unknown, request).is_some());
        let mut sdr_display = display.clone();
        sdr_display.coarse = Some(wgpu::DisplayCoarseRange {
            high_dynamic_range: Some(false),
            gamut: None,
        });
        assert_eq!(choose(&all, &sdr_display, request), None);
        // Apple's EDR: no nits, the headroom the system gives (here less than asked).
        let edr = wgpu::DisplayHdrInfo {
            headroom: Some(wgpu::DisplayHeadroom {
                current: Some(2.0),
                potential: Some(16.0),
                reference: None,
            }),
            ..Default::default()
        };
        let Some(s) = choose(&all, &edr, auto) else {
            unreachable!("EDR")
        };
        assert_eq!(s.encoding, Encoding::Linear { white: 1.0 });
        assert!((s.headroom - 2.0).abs() < 1e-4, "{}", s.headroom);
        // A peak no brighter than paper white: nothing to show above it.
        let dim = HdrRequest {
            peak: 150.0,
            ..request
        };
        assert_eq!(choose(&all, &display, dim), None);
    }

    #[test]
    fn encodings_follow_their_curves() {
        let lin = Encoding::Linear { white: 2.5 };
        assert_eq!(lin.encode([1.0, 4.0, 0.0]), [2.5, 10.0, 0.0]);
        let ext = Encoding::ExtendedSrgb { white: 1.0 };
        let e = ext.encode([1.0, 0.214_041, 4.0]);
        assert!(
            (e[0] - 1.0).abs() < 1e-4 && (e[1] - 0.5).abs() < 1e-3,
            "{e:?}"
        );
        assert!(e[2] > 1.5, "past 1: {e:?}");
        // PQ: 100 nits is about 0.508, 1000 about 0.752, 10,000 is 1.
        // Greys stay grey through BT.2020's primaries.
        let pq = Encoding::Pq { paper_white: 100.0 };
        let grey = |x: f32| pq.encode([x, x, x]);
        for (x, code) in [(1.0, 0.508), (10.0, 0.752), (100.0, 1.0)] {
            let g = grey(x);
            assert!(g.iter().all(|c| (c - code).abs() < 0.002), "{x}: {g:?}");
        }
        // Pure sRGB red is inside BT.2020: less red there, some green.
        let red = pq.encode([1.0, 0.0, 0.0]);
        assert!(red[0] > red[1] && red[1] > red[2], "{red:?}");
    }

    /// The pixels of a `size` texture of `format` drawn by `present_hdr`, as floats (rgba).
    fn presented(
        renderer: &mut Renderer,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        image: Option<(&Target, Option<usize>)>,
        overlay: &Overlay,
        format: wgpu::TextureFormat,
        encoding: Encoding,
    ) -> Vec<[f32; 4]> {
        let size = overlay.size();
        let out = crate::util::target(device, "hdr surface", size, format);
        renderer.present_hdr(image, overlay, &crate::util::view(&out), format, encoding);
        let texel = format.block_copy_size(None).unwrap_or(4);
        let row = (size[0] * texel).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("hdr readback"),
            size: u64::from(row * size[1]),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            out.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(size[1]),
                },
            },
            wgpu::Extent3d {
                width: size[0],
                height: size[1],
                depth_or_array_layers: 1,
            },
        );
        queue.submit([encoder.finish()]);
        let bytes = crate::tests::read_buffer(device, queue, &buffer, 0, u64::from(row * size[1]));
        let mut px = Vec::new();
        for y in 0..size[1] {
            for x in 0..size[0] {
                let i = (y * row + x * texel) as usize;
                let b = &bytes[i..i + texel as usize];
                px.push(if format == wgpu::TextureFormat::Rgba16Float {
                    let h = |k: usize| half::f16::from_le_bytes([b[k], b[k + 1]]).to_f32();
                    [h(0), h(2), h(4), h(6)]
                } else {
                    let v = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
                    let c = |s: u32| ((v >> s) & 1023) as f32 / 1023.0;
                    [c(0), c(10), c(20), (v >> 30) as f32 / 3.0]
                });
            }
        }
        px
    }

    /// Drawn for HDR output, a bright light's highlight keeps going past paper white on an
    /// scRGB surface (and is SDR's white on the target, which keeps the SDR picture); the
    /// interface lies over it at paper white; PQ encodes it as HDR10 has it.
    #[test]
    fn hdr_output_keeps_highlights_above_paper_white() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let size = [64, 64];
        let mut target = Target::new(&device, size);
        let (mut view, items) = red_cube_view();
        view.quality.anti_aliasing = crate::types::AntiAliasing::None;
        view.post.tonemapper = Tonemapper::Aces;
        // A white cube lit far brighter than white, on black.
        let mut items = items;
        items[0].material = std::sync::Arc::new(crate::Material {
            key: "white".into(),
            base_color: [1.0; 4],
            ..Default::default()
        });
        view.lights[0].color = glam::Vec3::splat(40.0);
        // A dim grey behind: below the highlights, shown as SDR has it.
        view.clear = crate::types::Clear::Color(glam::Vec3::splat(0.05));
        view.lights[0].direction = glam::Vec3::new(0.3, -0.3, -1.0).normalize();
        let headroom = 5.0;
        target.set_hdr_headroom(Some(headroom));
        renderer.render(&mut target, &view, &items);
        let Some(sdr) = renderer.read_pixels(&target) else {
            unreachable!()
        };
        let mid = (32 * 64 + 32) * 4;
        assert!(
            sdr.rgba[mid] > 240,
            "SDR white: {:?}",
            &sdr.rgba[mid..mid + 4]
        );
        assert_eq!(sdr.rgba[mid + 3], 255, "read opaque");
        let overlay = Overlay::new(&device, size);
        renderer.clear_overlay(&overlay);
        let white = 2.5;
        let scrgb = presented(
            &mut renderer,
            &device,
            &queue,
            Some((&target, None)),
            &overlay,
            wgpu::TextureFormat::Rgba16Float,
            Encoding::Linear { white },
        );
        let lit = scrgb[32 * 64 + 32];
        assert!(lit[0] > white * 1.5, "past paper white: {lit:?}");
        assert!(
            lit[0] <= white * headroom * 1.01,
            "within the peak: {lit:?}"
        );
        // The background as the SDR picture has it (its gain 1), in paper white's units.
        let decode = |b: u8| {
            let x = f32::from(b) / 255.0;
            if x <= 0.04045 {
                x / 12.92
            } else {
                ((x + 0.055) / 1.055).powf(2.4)
            }
        };
        let grey = decode(sdr.rgba[(2 * 64 + 2) * 4]) * white;
        assert!(
            grey > 0.01 && grey < 0.5 * white,
            "a dim background: {grey}"
        );
        let as_sdr = |px: &[[f32; 4]], what: &str| {
            let c = px[2 * 64 + 2][0];
            assert!((c - grey).abs() < grey * 0.05, "{what}: {c} against {grey}");
        };
        as_sdr(&scrgb, "the background");
        // Through every anti-aliasing, and into the frames generated between two.
        for aa in [
            crate::types::AntiAliasing::Fxaa,
            crate::types::AntiAliasing::Smaa,
            crate::types::AntiAliasing::Taa,
        ] {
            let mut t = Target::new(&device, size);
            t.set_hdr_headroom(Some(headroom));
            view.quality.anti_aliasing = aa;
            let mut made = 0;
            for _ in 0..3 {
                renderer.render(&mut t, &view, &items);
                made = renderer.generate_frames_at(&mut t, &[0.5]);
            }
            assert_eq!(made, 1);
            for generated in [None, Some(0)] {
                let px = presented(
                    &mut renderer,
                    &device,
                    &queue,
                    Some((&t, generated)),
                    &overlay,
                    wgpu::TextureFormat::Rgba16Float,
                    Encoding::Linear { white },
                );
                let lit = px[32 * 64 + 32];
                assert!(lit[0] > white * 1.5, "{aa:?} {generated:?}: {lit:?}");
                as_sdr(&px, &format!("{aa:?} {generated:?}"));
            }
        }
        view.quality.anti_aliasing = crate::types::AntiAliasing::None;
        // SDR output of the same: the cube no brighter than white.
        target.set_hdr_headroom(None);
        renderer.render(&mut target, &view, &items);
        let flat = presented(
            &mut renderer,
            &device,
            &queue,
            Some((&target, None)),
            &overlay,
            wgpu::TextureFormat::Rgba16Float,
            Encoding::Linear { white },
        );
        assert!(
            flat[32 * 64 + 32][0] <= white * 1.01,
            "{:?}",
            flat[32 * 64 + 32]
        );
        // The interface: a white overlay shows at paper white over it.
        let mut encoder = device.create_command_encoder(&Default::default());
        drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: overlay.view(),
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
        }));
        queue.submit([encoder.finish()]);
        target.set_hdr_headroom(Some(headroom));
        renderer.render(&mut target, &view, &items);
        let ui = presented(
            &mut renderer,
            &device,
            &queue,
            Some((&target, None)),
            &overlay,
            wgpu::TextureFormat::Rgba16Float,
            Encoding::Linear { white },
        );
        assert!(
            (ui[32 * 64 + 32][0] - white).abs() < 0.02,
            "{:?}",
            ui[32 * 64 + 32]
        );
        // HDR10: the same highlight, PQ-encoded above paper white's code.
        renderer.clear_overlay(&overlay);
        let pq = Encoding::Pq { paper_white: 200.0 };
        let hdr10 = presented(
            &mut renderer,
            &device,
            &queue,
            Some((&target, None)),
            &overlay,
            wgpu::TextureFormat::Rgb10a2Unorm,
            pq,
        );
        let paper = pq.encode([1.0; 3]);
        let p = hdr10[32 * 64 + 32];
        assert!(p[1] > paper[1] + 0.05, "{p:?} over paper white {paper:?}");
        // The splash: nothing behind the interface, black.
        let none = presented(
            &mut renderer,
            &device,
            &queue,
            None,
            &overlay,
            wgpu::TextureFormat::Rgba16Float,
            Encoding::Linear { white },
        );
        assert!(none[32 * 64 + 32][0] < 0.01, "{:?}", none[32 * 64 + 32]);
    }
}
